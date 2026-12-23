//! Cross-platform Lua 5.4 Plugin / Addons system (`mlua` vendored).
//!
//! Plugins are single `.lua` files placed in `BeastQuest/plugins/` and run identically
//! on macOS, Windows, Linux, and Android without recompiling.
//!
//! Each loaded plugin runs on its own dedicated worker thread so `sleep()`, Flash calls,
//! and packet hooks never block the egui UI thread.

mod api;
mod gate;
#[cfg(test)]
mod gate_tests;
mod limits;
mod option_changes;
#[cfg(test)]
mod limits_tests;
mod ui_tree;

use crate::home_path::HomeDisplay;
use crate::Bot;
use crate::control::permit::{self, Ticket};
use crate::control::redact;
use crate::network::capture::{Interceptor, MessageInfo};
use crate::script_library::files::{MAX_SCRIPT_BYTES, read_limited, read_text_limited};
use crate::script_library::{sha256_hex, ScriptFormat};
use crate::script_library::state::ScriptsState;
use gate::{Load, PluginGate};
use mlua::{ChunkMode, Function, Lua, LuaOptions, StdLib, Table, Value};
use parking_lot::RwLock;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// Metadata declared by a Lua plugin via global `plugin = { ... }`.
#[derive(Clone, Debug)]
pub struct PluginMeta {
    pub name: String,
    pub author: String,
    pub version: String,
    pub description: String,
    pub tick_ms: u64,
}

impl Default for PluginMeta {
    fn default() -> Self {
        Self {
            name: "Unnamed Plugin".to_string(),
            author: "Unknown".to_string(),
            version: "1.0.0".to_string(),
            description: String::new(),
            tick_ms: 500,
        }
    }
}

/// Dynamic widget value stored in a plugin's UI state.
#[derive(Clone, Debug, PartialEq)]
pub enum UiValue {
    Text(String),
    Bool(bool),
    Number(f64),
}

/// Declarative UI node returned by a plugin's `function ui()`.
#[derive(Clone, Debug)]
pub enum UiNode {
    Card {
        title: String,
        items: Vec<UiNode>,
    },
    Row {
        items: Vec<UiNode>,
    },
    List {
        id: String,
        height: Option<f32>,
        on_reorder: Option<String>,
        items: Vec<UiNode>,
    },
    Label {
        text: String,
        muted: bool,
        strong: bool,
        color: Option<[u8; 3]>,
    },
    Input {
        id: String,
        hint: String,
        width: Option<f32>,
    },
    Checkbox {
        id: String,
        label: String,
        on_change: Option<String>,
    },
    Toggle {
        id: String,
        label_off: String,
        label_on: String,
        on_change: Option<String>,
        full_width: bool,
    },
    Segmented {
        id: String,
        options: Vec<String>,
        bool_mode: bool,
        on_change: Option<String>,
        width: Option<f32>,
    },
    Button {
        label: String,
        primary: bool,
        danger: bool,
        on_click: String,
        width: Option<f32>,
    },
    Slider {
        id: String,
        label: String,
        min: f64,
        max: f64,
        on_change: Option<String>,
    },
    Separator,
}

/// Thread-safe UI state shared between a plugin's Lua worker thread and the egui renderer.
#[derive(Clone, Debug, Default)]
pub(super) struct PluginSharedState {
    pub meta: PluginMeta,
    pub nodes: Vec<UiNode>,
    pub values: HashMap<String, UiValue>,
    pub has_ui: bool,
    pub last_error: Option<String>,
}

/// Read-only snapshot rendered by `egui_ui` for each open plugin window.
#[derive(Clone, Debug)]
pub struct PluginUiSnapshot {
    pub meta: PluginMeta,
    pub nodes: Vec<UiNode>,
    pub values: HashMap<String, UiValue>,
    pub has_ui: bool,
    pub last_error: Option<String>,
}

/// Entry shown in the Plugin Manager list.
#[derive(Clone, Debug)]
pub struct PluginListEntry {
    pub id: String,
    pub path: PathBuf,
    pub meta: PluginMeta,
    pub loaded: bool,
    pub window_open: bool,
    pub has_ui: bool,
    pub last_error: Option<String>,
}

enum PluginMsg {
    Click {
        callback: String,
    },
    Reorder {
        callback: String,
        from_index: usize,
        to_index: usize,
    },
    Change {
        id: String,
        value: UiValue,
        callback: Option<String>,
    },
    Packet {
        direction: &'static str,
        /// Shared by every plugin that gets the packet.
        raw: Arc<str>,
    },
    Stop,
}

/// Packets a plugin's worker may have waiting. A plugin whose `on_packet` is slower than the
/// packets come in (a busy room is hundreds a second) skips the ones past this instead of
/// queueing them without end, which grew the app's memory for as long as it lagged.
const MAX_QUEUED_PACKETS: usize = 512;

/// A plugin's packets waiting for its worker, and those skipped since the worker last said so.
#[derive(Default)]
struct PacketQueue {
    queued: AtomicUsize,
    /// Bytes of the queued messages.
    bytes: AtomicUsize,
    skipped: AtomicUsize,
}

struct LoadedPlugin {
    path: PathBuf,
    /// Set when the plugin was loaded from approved bytes in memory: a reload runs these bytes
    /// again and never reads `path`, so a file changed after approval cannot slip in.
    approved_source: Option<Arc<str>>,
    /// When this load began. A reload under it is refused if the approval was taken back since.
    ticket: Ticket,
    tx: mpsc::Sender<PluginMsg>,
    gate: Arc<PluginGate>,
    has_packet_hook: Arc<AtomicBool>,
    packets: Arc<PacketQueue>,
    shared: Arc<RwLock<PluginSharedState>>,
    window_open: bool,
}

const DEFAULT_PLUGINS: &[(&str, &str)] = &[
    (
        "silencer.lua",
        include_str!("../../../plugins/examples/silencer.lua"),
    ),
    (
        "message_taunter.lua",
        include_str!("../../../plugins/examples/message_taunter.lua"),
    ),
];

/// The key a plugin with these exact bytes is approved under. Its permit carries the same one, so
/// taking the approval back ends the plugin.
fn plugin_key(source: &[u8]) -> String {
    ScriptFormat::Lua.approval_key(&sha256_hex(source))
}

/// Whether these exact bytes may run without asking: a plugin that ships inside the app, or one
/// the owner approved (the same store, by SHA-256, as every other script). A state file that
/// cannot be read counts as no approvals.
fn approved(bot: &Bot, source: &[u8]) -> bool {
    DEFAULT_PLUGINS.iter().any(|(_, shipped)| shipped.as_bytes() == source)
        || ScriptsState::load(&bot.scripts_state_path())
            .is_ok_and(|state| !state.needs_preview(&plugin_key(source)))
}

/// Manages all discovered & loaded Lua plugins for a single `Bot` tab.
#[derive(Default)]
pub struct PluginManager {
    loaded: RwLock<HashMap<String, LoadedPlugin>>,
}

impl PluginManager {
    /// Cross-platform directory where `.lua` plugin files live (`<app_data_dir>/plugins`).
    pub fn plugins_dir() -> PathBuf {
        let dir = crate::options::app_data_dir().join("plugins");
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// Persistent JSON storage path for a plugin (`<app_data_dir>/plugins/data/<id>.json`).
    pub fn plugin_storage_path(id: &str) -> PathBuf {
        let safe_id: String = id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let file_stem = if safe_id.is_empty() {
            "plugin"
        } else {
            safe_id.as_str()
        };
        Self::plugins_dir()
            .join("data")
            .join(format!("{file_stem}.json"))
    }

    /// Seeds built-in default plugins (`silencer.lua`, `message_taunter.lua`) once.
    /// Tracks seeded filenames in `.seeded_defaults` so user-removed plugins are not re-added.
    pub fn seed_default_plugins() {
        let dir = Self::plugins_dir();
        let sentinel = dir.join(".seeded_defaults");
        let existing = std::fs::read_to_string(&sentinel).unwrap_or_default();
        let mut seeded: Vec<String> = existing
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .map(|l| {
                if l == "1" {
                    "silencer.lua".to_string()
                } else {
                    l.to_string()
                }
            })
            .collect();

        let mut changed = false;
        for &(name, contents) in DEFAULT_PLUGINS {
            if seeded.iter().any(|s| s == name) {
                continue;
            }
            let path = dir.join(name);
            if !path.exists() {
                let _ = std::fs::write(&path, contents);
            }
            seeded.push(name.to_string());
            changed = true;
        }

        if changed {
            let _ = std::fs::write(&sentinel, format!("{}\n", seeded.join("\n")));
        }
    }

    /// Seeds defaults on first run and auto-loads every `.lua` plugin in `plugins/`
    /// (with their windows initially closed so they are ready under the `Plugins` menu).
    pub fn load_all_installed(&self, bot: Arc<Bot>) {
        Self::seed_default_plugins();
        let dir = Self::plugins_dir();
        let Ok(read) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = read
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                if let Some(why) = unsupported_plugin(p) {
                    bot.logs.push_debug(format!("[Plugins] Not loaded: {why}"));
                }
                is_lua(p)
            })
            .collect();
        paths.sort();

        for path in paths {
            match self.load_plugin_with_window(bot.clone(), path.clone(), false) {
                Ok(_) => {}
                Err(err) => {
                    bot.logs.push_debug(format!(
                        "[Plugins] Auto-load failed for {}: {err}",
                        path.shown()
                    ));
                }
            }
        }
    }

    /// Returns a sorted list of all `.lua` files in `plugins/` combined with live loaded state.
    /// A plugin made for another client is listed too, with the reason it cannot run here.
    pub fn list_entries(&self) -> Vec<PluginListEntry> {
        let dir = Self::plugins_dir();
        let mut by_id: HashMap<String, PluginListEntry> = HashMap::new();

        if let Ok(read) = std::fs::read_dir(&dir) {
            for entry in read.flatten() {
                let path = entry.path();
                let why = unsupported_plugin(&path);
                // An unsupported file keeps its extension in the ID, so `Maid.dll` never hides
                // `Maid.lua`.
                let name = if why.is_some() { path.file_name() } else { path.file_stem() };
                if (is_lua(&path) || why.is_some())
                    && let Some(name) = name.and_then(|s| s.to_str())
                {
                    let id = name.to_string();
                    let meta = if why.is_some() {
                        PluginMeta { name: id.clone(), ..PluginMeta::default() }
                    } else {
                        quick_probe_meta(&path, &id)
                    };
                    by_id.insert(
                        id.clone(),
                        PluginListEntry {
                            id,
                            path,
                            meta,
                            loaded: false,
                            window_open: false,
                            has_ui: false,
                            last_error: why,
                        },
                    );
                }
            }
        }

        let loaded = self.loaded.read();
        for (id, plug) in loaded.iter() {
            let st = plug.shared.read();
            by_id.insert(
                id.clone(),
                PluginListEntry {
                    id: id.clone(),
                    path: plug.path.clone(),
                    meta: st.meta.clone(),
                    loaded: true,
                    window_open: plug.window_open,
                    has_ui: st.has_ui,
                    last_error: st.last_error.clone(),
                },
            );
        }

        let mut list: Vec<PluginListEntry> = by_id.into_values().collect();
        list.sort_by(|a, b| a.id.to_lowercase().cmp(&b.id.to_lowercase()));
        list
    }

    /// Loads (or reloads) a `.lua` plugin file onto its own worker thread and opens its UI window.
    pub fn load_plugin(&self, bot: Arc<Bot>, path: PathBuf) -> Result<String, String> {
        self.load_plugin_with_window(bot, path, true)
    }

    /// Loads a plugin from bytes already read and checked (the owner approved their SHA-256).
    /// `path` names the plugin (its file stem is the id) and is never read: what runs is
    /// exactly `source`, now and on every reload.
    pub fn load_approved_plugin(
        &self,
        bot: Arc<Bot>,
        path: PathBuf,
        source: &[u8],
    ) -> Result<String, String> {
        self.load_approved_since(bot, path, source, permit::ticket())
    }

    /// Like [`Self::load_approved_plugin`]. `ticket` is from before the approval was checked, so
    /// one that was taken back since then refuses the load.
    pub fn load_approved_since(
        &self,
        bot: Arc<Bot>,
        path: PathBuf,
        source: &[u8],
        ticket: Ticket,
    ) -> Result<String, String> {
        let text = std::str::from_utf8(source)
            .map_err(|_| format!("{} is not UTF-8 text", path.shown()))?;
        let source: Arc<str> = Arc::from(text);
        self.start_plugin(bot, path, source.to_string(), true, Some(source), ticket)
    }

    /// Meta of a loaded plugin (name, author, version), or `None` when it is not loaded.
    pub fn loaded_meta(&self, id: &str) -> Option<PluginMeta> {
        self.loaded.read().get(id).map(|p| p.shared.read().meta.clone())
    }

    /// Whether the file at `path` is one [`Self::load_plugin`] would run as it is now.
    pub fn is_approved(&self, bot: &Bot, path: &Path) -> bool {
        read_limited(path, MAX_SCRIPT_BYTES).is_ok_and(|bytes| approved(bot, &bytes))
    }

    fn load_plugin_with_window(
        &self,
        bot: Arc<Bot>,
        path: PathBuf,
        open_window: bool,
    ) -> Result<String, String> {
        if let Some(why) = unsupported_plugin(&path) {
            return Err(why);
        }
        // Read once: the bytes checked are the bytes that run.
        let source = read_text_limited(&path, MAX_SCRIPT_BYTES)
            .map_err(|e| format!("Failed to read {}: {e}", path.shown()))?;
        let ticket = permit::ticket();
        if !approved(&bot, source.as_bytes()) {
            return Err(not_approved(&path));
        }
        self.start_plugin(bot, path, source, open_window, None, ticket)
    }

    fn start_plugin(
        &self,
        bot: Arc<Bot>,
        path: PathBuf,
        source: String,
        open_window: bool,
        approved_source: Option<Arc<str>>,
        ticket: Ticket,
    ) -> Result<String, String> {
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| "Invalid plugin filename".to_string())?
            .to_string();

        // Unload existing instance first if already loaded.
        self.unload_plugin(&id);

        let gate = PluginGate::open(&id, &plugin_key(source.as_bytes()), ticket)
            .ok_or_else(|| not_approved(&path))?;
        let (loading, loaded) = mpsc::channel();
        gate.begin_load(loading);
        let shared = Arc::new(RwLock::new(PluginSharedState {
            meta: PluginMeta { name: id.clone(), ..Default::default() },
            ..Default::default()
        }));
        let has_packet_hook = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<PluginMsg>();
        let packets = Arc::new(PacketQueue::default());

        let worker = PluginWorker {
            id: id.clone(),
            bot,
            gate: gate.clone(),
            shared: shared.clone(),
            has_packet_hook: has_packet_hook.clone(),
            packets: packets.clone(),
        };
        thread::Builder::new()
            .name(format!("lua-plugin-{id}"))
            .spawn(move || worker.run(source, rx))
            .map_err(|e| format!("Failed to spawn plugin worker: {e}"))?;

        // The file runs once, on the plugin's own thread, and has a limited time to get through:
        // one that never ends must not hold up the window. Errors still show at once.
        let refused = match loaded.recv_timeout(LOAD_LIMIT) {
            Ok(Load::Ready | Load::Acting) => None,
            Ok(Load::Failed(why)) => Some(why),
            Err(mpsc::RecvTimeoutError::Timeout) => Some(format!(
                "{id} took longer than {} seconds to load, so it was stopped.",
                LOAD_LIMIT.as_secs()
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Some(format!("{id} stopped while it was loading."))
            }
        };
        if let Some(why) = refused {
            gate.shut();
            return Err(why);
        }

        let earlier = self.loaded.write().insert(
            id.clone(),
            LoadedPlugin {
                path,
                approved_source,
                ticket,
                tx,
                gate,
                has_packet_hook,
                packets,
                shared,
                // Nothing is drawn for a plugin without a `ui` function.
                window_open: open_window,
            },
        );
        // Another load of the same plugin came first.
        if let Some(earlier) = earlier {
            earlier.retire();
        }

        Ok(id)
    }

    /// Whether this is a Lua plugin that compiles. Nothing in it runs.
    pub fn check_plugin(path: &Path, source: &[u8]) -> Result<(), String> {
        if let Some(why) = unsupported_plugin(path) {
            return Err(why);
        }
        if !is_lua(path) {
            return Err("Only .lua plugin files are supported".to_string());
        }
        let source = std::str::from_utf8(source)
            .map_err(|_| format!("{} is not UTF-8 text", path.shown()))?;
        let probe = plugin_lua()?;
        probe
            .load(source)
            .set_mode(ChunkMode::Text)
            .into_function()
            .map_err(|e| format!("Lua syntax error: {e}"))?;
        Ok(())
    }

    /// Whether these exact bytes may run without asking.
    pub fn is_approved_source(&self, bot: &Bot, source: &[u8]) -> bool {
        approved(bot, source)
    }

    /// Writes approved plugin bytes into `dir` (the plugins folder) under the picked file's name
    /// and returns where they went. `src_path` is only a name: it is not read, so a file changed
    /// or deleted since the owner saw it makes no difference.
    pub fn install_plugin(
        &self,
        bot: &Bot,
        src_path: &Path,
        source: &[u8],
        dir: &Path,
    ) -> Result<PathBuf, String> {
        Self::check_plugin(src_path, source)?;
        if !approved(bot, source) {
            return Err(format!("{} is not approved, so it was not installed.", src_path.shown()));
        }
        let file_name = src_path
            .file_name()
            .ok_or_else(|| "Invalid plugin file path".to_string())?;
        let dest = dir.join(file_name);
        std::fs::write(&dest, source)
            .map_err(|e| format!("Failed to copy plugin to {}: {e}", dest.shown()))?;
        Ok(dest)
    }

    /// The file a loaded plugin came from.
    pub fn loaded_path(&self, id: &str) -> Option<PathBuf> {
        self.loaded.read().get(id).map(|p| p.path.clone())
    }

    pub fn reload_plugin(&self, bot: Arc<Bot>, id: &str) -> Result<String, String> {
        let now = permit::ticket();
        let (path, approved_source) = self
            .loaded
            .read()
            .get(id)
            .map(|p| (p.path.clone(), p.approved_source.clone().map(|source| (source, p.ticket))))
            .unwrap_or_else(|| (Self::plugins_dir().join(format!("{id}.lua")), None));
        match approved_source {
            Some((source, loaded_at)) => {
                // Without a saved approval the reload runs under the load it repeats, so a
                // withdrawal since then still refuses it.
                let ticket = if approved(&bot, source.as_bytes()) { now } else { loaded_at };
                self.start_plugin(bot, path, source.to_string(), true, Some(source), ticket)
            }
            None => self.load_plugin(bot, path),
        }
    }

    pub fn unload_plugin(&self, id: &str) {
        let plugin = self.loaded.write().remove(id);
        if let Some(plugin) = plugin {
            plugin.retire();
        }
    }

    /// Unloads a plugin and deletes its `.lua` file from `<app_data_dir>/plugins/`.
    pub fn unload_and_remove_plugin(&self, id: &str) -> Result<(), String> {
        self.unload_and_remove_from(id, &Self::plugins_dir())
    }

    /// A plugin loaded from anywhere else (a library or a downloaded file) is only unloaded:
    /// nothing outside `dir` is ever deleted.
    fn unload_and_remove_from(&self, id: &str, dir: &Path) -> Result<(), String> {
        let loaded_path = self.loaded.read().get(id).map(|p| p.path.clone());
        self.unload_plugin(id);

        let target = loaded_path.unwrap_or_else(|| dir.join(format!("{id}.lua")));
        let inside = target
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .zip(dir.canonicalize().ok())
            .is_some_and(|(parent, dir)| parent == dir);
        if inside && target.exists() {
            std::fs::remove_file(&target)
                .map_err(|e| format!("Failed to remove {}: {e}", target.shown()))?;
        }
        Ok(())
    }

    pub fn unload_all(&self) {
        let keys: Vec<String> = self.loaded.read().keys().cloned().collect();
        for id in keys {
            self.unload_plugin(&id);
        }
    }

    pub fn set_window_open(&self, id: &str, open: bool) {
        if let Some(plug) = self.loaded.write().get_mut(id) {
            plug.window_open = open;
        }
    }

    pub fn any_loaded(&self) -> bool {
        !self.loaded.read().is_empty()
    }

    pub fn any_window_open(&self) -> bool {
        self.loaded
            .read()
            .values()
            .any(|p| p.window_open && p.shared.read().has_ui)
    }

    pub fn open_ui_snapshots(&self) -> Vec<(String, PluginUiSnapshot)> {
        let guard = self.loaded.read();
        let mut out = Vec::new();
        for (id, plug) in guard.iter() {
            if !plug.window_open {
                continue;
            }
            let st = plug.shared.read();
            if !st.has_ui {
                continue;
            }
            out.push((
                id.clone(),
                PluginUiSnapshot {
                    meta: st.meta.clone(),
                    nodes: st.nodes.clone(),
                    values: st.values.clone(),
                    has_ui: st.has_ui,
                    last_error: st.last_error.clone(),
                },
            ));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    pub fn send_click(&self, id: &str, callback: String) {
        if let Some(plug) = self.loaded.read().get(id) {
            let _ = plug.tx.send(PluginMsg::Click { callback });
        }
    }

    /// Dispatches a 1-based list reorder `(from_index, to_index)` callback to a Lua plugin.
    pub fn send_reorder(&self, id: &str, callback: String, from_index: usize, to_index: usize) {
        if let Some(plug) = self.loaded.read().get(id) {
            let _ = plug.tx.send(PluginMsg::Reorder {
                callback,
                from_index,
                to_index,
            });
        }
    }

    pub fn send_change(
        &self,
        id: &str,
        field_id: String,
        value: UiValue,
        callback: Option<String>,
    ) {
        if let Some(plug) = self.loaded.read().get(id) {
            // Update shared UI value immediately so typing/toggling feels 0ms responsive in egui.
            plug.shared
                .write()
                .values
                .insert(field_id.clone(), value.clone());
            let _ = plug.tx.send(PluginMsg::Change {
                id: field_id,
                value,
                callback,
            });
        }
    }
}

impl Interceptor for PluginManager {
    fn priority(&self) -> i32 {
        50
    }

    fn intercept(&self, message: &mut MessageInfo, outbound: bool) {
        let guard = self.loaded.read();
        if guard.is_empty() {
            return;
        }
        let dir = if outbound { "out" } else { "in" };
        let mut raw: Option<Arc<str>> = None;
        for plug in guard.values() {
            if plug.has_packet_hook.load(Ordering::Relaxed) {
                let waiting = plug.packets.bytes.load(Ordering::Acquire);
                if plug.packets.queued.load(Ordering::Acquire) >= MAX_QUEUED_PACKETS
                    || waiting + message.content.len() > limits::MAX_QUEUED_BYTES
                {
                    plug.packets.skipped.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                // A plugin sees the packet with only its credential fields cut (the login
                // message's `<pword>`, a text field named like a credential or the email);
                // every other byte is as the game sent it, and an ordinary packet costs no
                // copy beyond this one.
                let raw = raw
                    .get_or_insert_with(|| Arc::from(&*redact::cut_credential_fields(&message.content)))
                    .clone();
                let size = raw.len();
                plug.packets.queued.fetch_add(1, Ordering::AcqRel);
                plug.packets.bytes.fetch_add(size, Ordering::AcqRel);
                if plug
                    .tx
                    .send(PluginMsg::Packet {
                        direction: dir,
                        raw,
                    })
                    .is_err()
                {
                    plug.packets.queued.fetch_sub(1, Ordering::AcqRel);
                    plug.packets.bytes.fetch_sub(size, Ordering::AcqRel);
                }
            }
        }
    }
}

/// The `os` functions a plugin keeps: clocks and dates. `execute`, `exit`, `getenv`, `remove`,
/// `rename`, `tmpname` and `setlocale` are taken out.
const PLUGIN_OS_KEEP: &[&str] = &["clock", "date", "difftime", "time"];

/// Globals the base library always brings that read or run files from disk.
const PLUGIN_GLOBALS_REMOVED: &[&str] = &["dofile", "loadfile", "require", "package", "io", "debug"];

/// A Lua state for a plugin (its load check and its worker): the standard libraries a plugin
/// needs, without `io` (no `io.popen`), without `package` (no `require`, no native modules),
/// without `dofile` and `loadfile` (the base library's file readers), and with `os` cut down
/// to [`PLUGIN_OS_KEEP`]. A plugin can't read files outside its own storage, start a program
/// such as `curl` or load native code, so it has no network path around the proxy gate; its
/// only way out is the game, through the bot API.
pub(crate) fn plugin_lua() -> Result<Lua, String> {
    let libs = StdLib::COROUTINE | StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH | StdLib::OS;
    let lua = Lua::new_with(libs, LuaOptions::default()).map_err(|e| format!("Lua init error: {e}"))?;
    let trim = || -> mlua::Result<()> {
        for name in PLUGIN_GLOBALS_REMOVED {
            lua.globals().raw_set(*name, Value::Nil)?;
        }
        let os: Table = lua.globals().get("os")?;
        let names: Vec<String> = os.pairs::<String, Value>().map(|p| p.map(|(k, _)| k)).collect::<mlua::Result<_>>()?;
        for name in names {
            if !PLUGIN_OS_KEEP.contains(&name.as_str()) {
                os.set(name, Value::Nil)?;
            }
        }
        limits::apply(&lua)
    };
    trim().map_err(|e| format!("Lua init error: {e}"))?;
    Ok(lua)
}

impl LoadedPlugin {
    /// Ends the plugin's rights now, and its thread as soon as it notices.
    fn retire(self) {
        self.gate.shut();
        let _ = self.tx.send(PluginMsg::Stop);
    }
}

/// How long a plugin's file may take to load.
const LOAD_LIMIT: Duration = Duration::from_secs(5);

/// How often a plugin that only waits checks that it is still approved.
const APPROVAL_CHECK: Duration = Duration::from_secs(1);

fn not_approved(path: &Path) -> String {
    format!(
        "{} is not approved to run in this exact form. Press Load in Plugins to check it.",
        path.shown()
    )
}

/// What the thread of one plugin works with.
struct PluginWorker {
    id: String,
    bot: Arc<Bot>,
    gate: Arc<PluginGate>,
    shared: Arc<RwLock<PluginSharedState>>,
    has_packet_hook: Arc<AtomicBool>,
    packets: Arc<PacketQueue>,
}

impl PluginWorker {
    fn run(self, source: String, rx: mpsc::Receiver<PluginMsg>) {
        match self.load(&source) {
            Ok(lua) => {
                self.gate.tell(Load::Ready);
                run_plugin_worker(self, lua, rx);
            }
            Err(why) => {
                self.gate.shut();
                self.shared.write().last_error = Some(why.clone());
                self.gate.tell(Load::Failed(why));
            }
        }
    }

    /// Runs the plugin's file and reads what it says about itself.
    fn load(&self, source: &str) -> Result<Lua, String> {
        let lua = plugin_lua()?;
        api::register_api(
            &lua,
            self.bot.clone(),
            self.id.clone(),
            self.gate.clone(),
            self.shared.clone(),
            Some(PluginManager::plugin_storage_path(&self.id)),
        )
        .and_then(|()| self.gate.watch(&lua))
        .map_err(|e| format!("API init error: {e}"))?;
        lua.load(source)
            .set_name(&self.id)
            .set_mode(ChunkMode::Text)
            .exec()
            .map_err(|e| format!("Lua syntax/load error: {e}"))?;

        let meta = ui_tree::read_meta(&lua, &self.id);
        let has_ui = lua.globals().get::<Function>("ui").is_ok();
        let has_packet = lua.globals().get::<Function>("on_packet").is_ok();
        if self.gate.is_open() {
            self.bot.logs.push_debug(format!(
                "[Plugins] Loaded '{}' v{} by {}",
                meta.name, meta.version, meta.author
            ));
        }
        {
            let mut shared = self.shared.write();
            shared.meta = meta;
            shared.has_ui = has_ui;
        }
        self.has_packet_hook.store(has_packet, Ordering::Release);
        Ok(lua)
    }
}

fn run_plugin_worker(worker: PluginWorker, lua: Lua, rx: mpsc::Receiver<PluginMsg>) {
    let PluginWorker { id, bot, gate, shared, packets, .. } = worker;
    let tick_interval = Duration::from_millis(shared.read().meta.tick_ms.clamp(100, 10_000));

    // Call optional on_load()
    if let Ok(on_load) = lua.globals().get::<Function>("on_load")
        && let Err(e) = on_load.call::<()>(())
    {
        shared.write().last_error = Some(format!("on_load: {e}"));
    }

    refresh_ui_snapshot(&lua, &shared);

    let has_tick = lua.globals().get::<Function>("on_tick").is_ok();
    let mut next_tick = Instant::now() + tick_interval;
    let mut last_ui_refresh = Instant::now();
    let mut ui_dirty = false;
    let packet_ui_throttle = Duration::from_millis(120);

    while gate.is_open() {
        let mut wait = if has_tick {
            next_tick.saturating_duration_since(Instant::now())
        } else {
            Duration::from_millis(250)
        };
        if ui_dirty {
            wait = wait.min(packet_ui_throttle);
        }

        // A plugin without `on_tick` and with nothing to refresh only reacts to messages, so it
        // sleeps until one comes and only looks now and then whether it is still approved.
        // Unloading sends `Stop`, and dropping the sender ends the wait too.
        let received = if !has_tick && !ui_dirty {
            match rx.recv_timeout(APPROVAL_CHECK) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                received => received,
            }
        } else {
            rx.recv_timeout(wait)
        };
        // An approval taken back while this waited: what came in is not run any more.
        if !gate.is_open() {
            break;
        }
        match received {
            Ok(PluginMsg::Stop) => break,
            Ok(PluginMsg::Click { callback }) => {
                call_lua_fn(&lua, &callback, (), &shared);
                refresh_ui_snapshot(&lua, &shared);
                last_ui_refresh = Instant::now();
                ui_dirty = false;
            }
            Ok(PluginMsg::Reorder {
                callback,
                from_index,
                to_index,
            }) => {
                call_lua_fn(&lua, &callback, (from_index, to_index), &shared);
                refresh_ui_snapshot(&lua, &shared);
                last_ui_refresh = Instant::now();
                ui_dirty = false;
            }
            Ok(PluginMsg::Change {
                id: field_id,
                value,
                callback,
            }) => {
                if let Some(cb) = callback {
                    let arg = match value {
                        UiValue::Text(s) => lua.create_string(&s).map(Value::String),
                        UiValue::Bool(b) => Ok(Value::Boolean(b)),
                        UiValue::Number(n) => Ok(Value::Number(n)),
                    };
                    if let Ok(v) = arg {
                        call_lua_fn(&lua, &cb, (v, field_id), &shared);
                        refresh_ui_snapshot(&lua, &shared);
                        last_ui_refresh = Instant::now();
                        ui_dirty = false;
                    }
                }
            }
            Ok(PluginMsg::Packet { direction, raw }) => {
                packets.queued.fetch_sub(1, Ordering::AcqRel);
                packets.bytes.fetch_sub(raw.len(), Ordering::AcqRel);
                let skipped = packets.skipped.swap(0, Ordering::Relaxed);
                if skipped > 0 {
                    bot.logs.push_debug(format!(
                        "[Plugins] '{id}' fell behind the packets: skipped {skipped} (its on_packet is slower than they come in)"
                    ));
                }
                if let Ok(cb) = lua.globals().get::<Function>("on_packet") {
                    if let Err(e) = cb.call::<()>((direction, &*raw)) {
                        shared.write().last_error = Some(format!("on_packet: {e}"));
                    }
                    if last_ui_refresh.elapsed() >= packet_ui_throttle {
                        refresh_ui_snapshot(&lua, &shared);
                        last_ui_refresh = Instant::now();
                        ui_dirty = false;
                    } else {
                        ui_dirty = true;
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let mut refreshed = false;
                if has_tick && Instant::now() >= next_tick {
                    if let Ok(tick_fn) = lua.globals().get::<Function>("on_tick") {
                        if let Err(e) = tick_fn.call::<()>(()) {
                            shared.write().last_error = Some(format!("on_tick: {e}"));
                        } else {
                            shared.write().last_error = None;
                        }
                    }
                    refresh_ui_snapshot(&lua, &shared);
                    last_ui_refresh = Instant::now();
                    ui_dirty = false;
                    refreshed = true;
                    next_tick = Instant::now() + tick_interval;
                }
                if ui_dirty && !refreshed {
                    refresh_ui_snapshot(&lua, &shared);
                    last_ui_refresh = Instant::now();
                    ui_dirty = false;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    if gate.is_loaded() && !gate.is_open() {
        shared.write().last_error =
            Some("Stopped: this plugin's approval was taken back.".to_string());
    }
    gate.shut();
    gate.say_goodbye(&lua);
    bot.logs.push_debug(format!("[Plugins] Unloaded '{id}'"));
}

fn call_lua_fn<A: mlua::IntoLuaMulti>(
    lua: &Lua,
    name: &str,
    args: A,
    shared: &Arc<RwLock<PluginSharedState>>,
) {
    if name.is_empty() {
        return;
    }
    match lua.globals().get::<Function>(name) {
        Ok(f) => {
            if let Err(e) = f.call::<()>(args) {
                shared.write().last_error = Some(format!("{name}: {e}"));
            } else {
                shared.write().last_error = None;
            }
        }
        Err(e) => {
            shared.write().last_error = Some(format!("Missing callback '{name}': {e}"));
        }
    }
}

fn refresh_ui_snapshot(lua: &Lua, shared: &Arc<RwLock<PluginSharedState>>) {
    let Ok(ui_fn) = lua.globals().get::<Function>("ui") else {
        return;
    };
    match ui_fn.call::<Table>(()) {
        Ok(tbl) => {
            // Read before the lock is taken: the window draws from the same state.
            let tree = ui_tree::read(lua, &tbl);
            let mut st = shared.write();
            match tree {
                Ok(tree) => {
                    for (id, value) in tree.defaults {
                        if !st.values.contains_key(&id)
                            && let Err(e) = st.put_value(id, value)
                        {
                            st.last_error = Some(format!("ui(): {e}"));
                        }
                    }
                    st.nodes = tree.nodes;
                    st.has_ui = true;
                }
                Err(e) => st.last_error = Some(format!("ui(): {e}")),
            }
        }
        Err(e) => {
            shared.write().last_error = Some(format!("ui(): {e}"));
        }
    }
}

/// Lightweight text probe for unloaded `.lua` files (extracts `name`/`author`/`version` without running code).
fn has_extension(path: &Path, wanted: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| wanted.iter().any(|w| e.eq_ignore_ascii_case(w)))
}

fn is_lua(path: &Path) -> bool {
    has_extension(path, &["lua"])
}

/// Why a plugin made for another client cannot run here, in plain words, with the built-in tool
/// that does the same job where there is one. `None` for a file that is not such a plugin.
fn unsupported_plugin(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    if has_extension(path, &["dll", "exe"]) {
        let lower = name.to_ascii_lowercase();
        let instead = if lower.contains("maid") {
            " Use the built-in Follower window instead; it reads Maid preset files."
        } else if lower.contains("silencer") {
            " Use the silencer.lua plugin that comes with BeastQuest instead."
        } else {
            " Look for a .lua version of it."
        };
        return Some(format!(
            "{name} is a Windows program file made for another client, so it cannot run on a Mac.{instead}"
        ));
    }
    if has_extension(path, &["cs"]) {
        return Some(format!(
            "{name} is C# code made for another client's plugin system. BeastQuest plugins are .lua files."
        ));
    }
    if has_extension(path, &["zip", "rar", "7z"]) {
        return Some(format!(
            "{name} is a packed folder. Unpack it first, then add the .lua file inside it, if there is one."
        ));
    }
    None
}

fn quick_probe_meta(path: &Path, fallback_id: &str) -> PluginMeta {
    let mut meta = PluginMeta {
        name: fallback_id.to_string(),
        ..PluginMeta::default()
    };
    // The fields are near the top, so the start of the file is enough.
    if !std::fs::symlink_metadata(path).is_ok_and(|file| file.is_file()) {
        return meta;
    }
    let mut head = Vec::new();
    let Ok(_) = std::fs::File::open(path).and_then(|file| file.take(16 * 1024).read_to_end(&mut head))
    else {
        return meta;
    };
    let src = String::from_utf8_lossy(&head);
    for line in src.lines().take(30) {
        let trimmed = line.trim();
        if let Some(v) = extract_lua_str_field(trimmed, "name") {
            meta.name = v;
        } else if let Some(v) = extract_lua_str_field(trimmed, "author") {
            meta.author = v;
        } else if let Some(v) = extract_lua_str_field(trimmed, "version") {
            meta.version = v;
        } else if let Some(v) = extract_lua_str_field(trimmed, "description") {
            meta.description = v;
        }
    }
    meta
}

fn extract_lua_str_field(line: &str, key: &str) -> Option<String> {
    let rest = line
        .strip_prefix(key)?
        .trim_start()
        .strip_prefix('=')?
        .trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = &rest[1..];
    let end = inner.find(quote)?;
    Some(inner[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_for_another_client_says_why_it_cannot_run() {
        let why = |name: &str| unsupported_plugin(Path::new(name));
        let maid = why("Maid.dll").unwrap();
        assert!(maid.contains("cannot run on a Mac") && maid.contains("Follower"), "{maid}");
        assert!(why("ActionHost.DLL").unwrap().contains("cannot run on a Mac"));
        assert!(why("Silencer.dll").unwrap().contains("silencer.lua"));
        assert!(why("Cosmetics.cs").unwrap().contains("C#"));
        assert!(why("Pack.rar").unwrap().contains("Unpack"));
        for fine in ["mine.lua", "MINE.LUA", "notes.txt", "data.json", ".DS_Store"] {
            assert_eq!(why(fine), None, "{fine}");
        }
        assert!(is_lua(Path::new("MINE.LUA")));

        let dir = std::env::temp_dir().join(format!("bq-plugin-why-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dll = dir.join("Maid.dll");
        std::fs::write(&dll, b"MZ").unwrap();
        let bot = Bot::new();
        assert_eq!(bot.plugins.load_plugin(bot.clone(), dll.clone()).unwrap_err(), maid);
        assert_eq!(bot.plugins.install_plugin(&bot, &dll, b"MZ", &dir).unwrap_err(), maid);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plugin_lua_has_no_file_process_or_environment_access() {
        let lua = plugin_lua().expect("plugin lua");
        let absent: Vec<String> = lua
            .load(
                r#"
                local found = {}
                local function check(name, value) if value ~= nil then found[#found + 1] = name end end
                check("io", io) check("require", require) check("package", package)
                check("dofile", dofile) check("loadfile", loadfile) check("debug", debug)
                check("os.execute", os.execute) check("os.remove", os.remove)
                check("os.rename", os.rename) check("os.exit", os.exit)
                check("os.getenv", os.getenv) check("os.tmpname", os.tmpname)
                check("os.setlocale", os.setlocale)
                return found
                "#,
            )
            .eval()
            .expect("sandbox probe runs");
        assert!(absent.is_empty(), "plugins can still reach: {absent:?}");
        let (time, date): (i64, String) = lua
            .load(r#"return os.time(), os.date("%Y")"#)
            .eval()
            .expect("clock and date stay available");
        assert!(time > 0 && date.len() == 4);
    }

    #[test]
    fn example_plugins_load_in_the_sandbox() {
        for (name, source) in [
            ("welcomer", include_str!("../../../plugins/examples/welcomer.lua")),
            ("packet_watcher", include_str!("../../../plugins/examples/packet_watcher.lua")),
            ("silencer", include_str!("../../../plugins/examples/silencer.lua")),
        ] {
            let lua = plugin_lua().expect("plugin lua");
            let gate = PluginGate::for_test();
            let shared = Arc::new(RwLock::new(PluginSharedState::default()));
            api::register_api(&lua, Bot::new(), name.into(), gate, shared, None).expect("register lua api");
            lua.load(source).set_name(name).exec().unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    /// What a plugin with a packet hook receives for one message, in or out.
    fn packet_seen_by_a_plugin(content: &str, outbound: bool) -> String {
        let manager = PluginManager::default();
        let (tx, rx) = mpsc::channel();
        manager.loaded.write().insert(
            "watcher".into(),
            LoadedPlugin {
                path: PathBuf::from("watcher.lua"),
                approved_source: None,
                ticket: permit::ticket(),
                tx,
                gate: PluginGate::for_test(),
                has_packet_hook: Arc::new(AtomicBool::new(true)),
                packets: Arc::new(PacketQueue::default()),
                shared: Arc::new(RwLock::new(PluginSharedState::default())),
                window_open: false,
            },
        );
        let mut message = MessageInfo::new(content);
        manager.intercept(&mut message, outbound);
        assert_eq!(message.content, content, "the game still gets its own message");
        match rx.try_recv() {
            Ok(PluginMsg::Packet { direction, raw }) => {
                assert_eq!(direction, if outbound { "out" } else { "in" });
                raw.to_string()
            }
            _ => panic!("the plugin got no packet"),
        }
    }

    #[test]
    fn plugins_see_packets_with_the_login_credential_cut_out() {
        let login = "<msg t='sys'><body action='login' r='0'><login z='zone_master'><nick><![CDATA[SPIDER#0001~hero~3.0098]]></nick><pword><![CDATA[s3cr3t-token]]></pword></login></body></msg>";
        let seen = packet_seen_by_a_plugin(login, true);
        assert!(!seen.contains("s3cr3t-token"), "{seen}");
        // The name in `<nick>` is the login name, which is also the character name: other players
        // see it and `player.username()` returns it, so cutting it here would hide nothing from a
        // plugin.
        assert!(seen.contains("hero") && seen.contains("<pword>[redacted]</pword>"), "{seen}");

        // A text field whose key names a credential or the email loses its value; the rest of
        // the message keeps its text and its JSON shape.
        let json = r#"{"t":"xt","b":{"o":{"cmd":"serverMsg","strToken":"abc123","sMsg":"hi"}}}"#;
        let seen = packet_seen_by_a_plugin(json, false);
        assert!(!seen.contains("abc123") && seen.contains(r#""sMsg":"hi""#), "{seen}");
        // The answer to a login keeps its name and its yes or no, and nothing else.
        let json = r#"{"t":"xt","b":{"o":{"cmd":"loginResponse","bSuccess":1,"strToken":"abc123","sMsg":"hi"}}}"#;
        let seen: serde_json::Value = serde_json::from_str(&packet_seen_by_a_plugin(json, false)).unwrap();
        assert_eq!(seen["b"]["o"], serde_json::json!({"cmd": "loginResponse", "bSuccess": true}));
        assert_eq!(packet_seen_by_a_plugin("%xt%loginResponse%-1%true%42%Hero%", false), "%xt%loginResponse%-1%true%");
        let user = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"initUserData","data":{"strUsername":"Hero","strEmail":"someone@example.com","intLevel":50}}}}"#;
        let seen = packet_seen_by_a_plugin(user, false);
        assert!(!seen.contains("someone@example.com"), "{seen}");
        let v: serde_json::Value = serde_json::from_str(&seen).unwrap_or_else(|e| panic!("{e}: {seen}"));
        let data = &v["b"]["o"]["data"];
        assert_eq!((data["strUsername"].as_str(), data["intLevel"].as_i64()), (Some("Hero"), Some(50)));

        // Everything else arrives exactly as the game sent it: the messages the example plugins
        // read, chat that holds an address or a word such as "pass" or "session", text shaped
        // like key=value, and values that are not text under such a key (a list under `passive`
        // keeps its shape).
        for ordinary in [
            "%xt%zm%moveToCell%1%Enter%Spawn%",
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"initUserData","data":{"strUsername":"Hero","intLevel":50}}}}"#,
            "%xt%chatm%0%zone~hello there%Hero%",
            "%xt%chatm%0%zone~contact me name@site.com%Hero%",
            "%xt%chatm%0%zone~bypass=yes, my pass: later, session:tonight, auth=no%Hero%",
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","anims":[{"msg":"The boss will bypass: shields! Mail x@y.com","strFrame":"Pass"}]}}}"#,
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"sAct","actions":{"active":[{"nam":"Auto"}],"passive":[{"nam":"Grit","auras":[{"e":1}]}]},"sessionTime":120,"bAuth":true}}}"#,
        ] {
            assert_eq!(packet_seen_by_a_plugin(ordinary, false), ordinary);
        }
    }

    /// Points the bot at a state file in `dir` that approves `path` as it is now.
    fn approve_in(bot: &Bot, dir: &Path, path: &Path) {
        let state_path = dir.join("scripts-state.json");
        let mut state = ScriptsState::new_empty();
        state.approve(&ScriptFormat::Lua.approval_key(&sha256_hex(&std::fs::read(path).unwrap())));
        state.save(&state_path).unwrap();
        bot.set_scripts_state_path(Some(state_path));
    }

    #[test]
    fn a_plugin_approved_as_anything_but_a_plugin_does_not_run() {
        let dir = std::env::temp_dir().join(format!("grimlite-plugin-kind-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kind.lua");
        std::fs::write(&path, "plugin = { name = \"kind\" }\n").unwrap();
        let bot = Bot::new();
        let state_path = dir.join("scripts-state.json");
        bot.set_scripts_state_path(Some(state_path.clone()));
        let sha = sha256_hex(&std::fs::read(&path).unwrap());
        let mut state = ScriptsState::new_empty();
        state.approve(&sha);
        for other in [ScriptFormat::Gbot, ScriptFormat::SkuaCs, ScriptFormat::Chain] {
            state.approve(&other.approval_key(&sha));
        }
        state.save(&state_path).unwrap();
        let refused = bot.plugins.load_plugin(bot.clone(), path.clone()).unwrap_err();
        assert!(refused.contains("not approved"), "{refused}");
        assert!(bot.plugins.loaded_meta("kind").is_none());

        state.approve(&ScriptFormat::Lua.approval_key(&sha));
        state.save(&state_path).unwrap();
        bot.plugins.load_plugin(bot.clone(), path).expect("the plugin key covers it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unapproved_or_changed_plugin_does_not_run() {
        let dir = std::env::temp_dir().join(format!("bq-plugin-gate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gated.lua");
        std::fs::write(&path, "plugin = { name = \"one\" }\n").unwrap();
        let bot = Bot::new();
        bot.set_scripts_state_path(Some(dir.join("none.json")));
        let refused = bot.plugins.load_plugin(bot.clone(), path.clone()).unwrap_err();
        assert!(refused.contains("not approved"), "{refused}");
        assert!(bot.plugins.loaded_meta("gated").is_none());

        approve_in(&bot, &dir, &path);
        bot.plugins.load_plugin(bot.clone(), path.clone()).expect("approved bytes load");

        std::fs::write(&path, "plugin = { name = \"two\" }\n").unwrap();
        assert!(!bot.plugins.is_approved(&bot, &path));
        // Reload of the loaded plugin reads this changed file and refuses it.
        let refused = bot.plugins.reload_plugin(bot.clone(), "gated").unwrap_err();
        assert!(refused.contains("not approved") && refused.contains("gated.lua"), "{refused}");
        assert_eq!(bot.plugins.loaded_meta("gated").unwrap().name, "one", "the approved copy keeps running");
        bot.plugins.unload_plugin("gated");
        assert!(bot.plugins.load_plugin(bot.clone(), path.clone()).is_err(), "a changed file asks again");
        assert!(bot.plugins.loaded_meta("gated").is_none());

        for (name, shipped) in DEFAULT_PLUGINS {
            let path = dir.join(name);
            std::fs::write(&path, shipped).unwrap();
            assert!(bot.plugins.is_approved(&bot, &path), "{name} ships with the app");
            // Same name, same place, edited: it asks like any other file.
            std::fs::write(&path, format!("{shipped}\n-- edited")).unwrap();
            assert!(bot.plugins.load_plugin(bot.clone(), path).is_err(), "edited {name} must ask");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unload_never_deletes_a_file_outside_the_plugins_folder() {
        let dir = std::env::temp_dir().join(format!("bq-plugin-outside-{}", std::process::id()));
        let inside = dir.join("plugins");
        std::fs::create_dir_all(&inside).unwrap();
        let (outer, inner) = (dir.join("mine.lua"), inside.join("copy.lua"));
        let bot = Bot::new();
        for path in [&outer, &inner] {
            std::fs::write(path, "x = 1\n").unwrap();
            bot.plugins.load_approved_plugin(bot.clone(), path.clone(), b"x = 1\n").unwrap();
        }
        bot.plugins.unload_and_remove_from("mine", &inside).unwrap();
        bot.plugins.unload_and_remove_from("copy", &inside).unwrap();
        assert!(outer.exists() && !inner.exists());
        assert!(bot.plugins.loaded_meta("mine").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_slow_plugin_keeps_a_bounded_packet_queue() {
        let dir = std::env::temp_dir().join(format!("beastquest-plugin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("slowpackets.lua");
        // Each packet keeps the worker busy far longer than the loop below takes to send one.
        std::fs::write(
            &path,
            "function on_packet(dir, raw)\n  local x = 0\n  for i = 1, 3000000 do x = x + i end\nend\n",
        )
        .unwrap();
        let bot = Bot::new();
        approve_in(&bot, &dir, &path);
        bot.plugins.load_plugin(bot.clone(), path).expect("loads");
        for _ in 0..5_000 {
            let mut message = MessageInfo::new("%xt%zm%hi%1%");
            bot.plugins.intercept(&mut message, false);
            assert_eq!(message.content, "%xt%zm%hi%1%", "plugins only read packets");
        }
        let (queued, skipped) = {
            let loaded = bot.plugins.loaded.read();
            let plug = loaded.values().next().expect("loaded");
            (
                plug.packets.queued.load(Ordering::Acquire),
                plug.packets.skipped.load(Ordering::Acquire),
            )
        };
        assert!(queued <= MAX_QUEUED_PACKETS, "{queued} packets queued");
        assert!(skipped > 0, "a slow plugin skips packets instead of queueing them all");
        bot.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
