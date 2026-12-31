//! The script library inside the Farm window: search, preview and run community scripts from
//! `~/Documents/BeastQuest/Scripts/`. The window itself and its other pages are in [`farm`].
//!
//! - The library index loads once on a background thread; filtering runs only when the search or
//!   a filter changes, and the list draws only the rows on screen.
//! - A `.gbot` shows its steps in plain words with risk flags. Running shows that preview with a
//!   confirm the first time a file's exact content (SHA-256) is run, and again after any change.
//! - A quest chain (`.bqchain`) shows the same preview as the `.gbot` it compiles to, and runs
//!   through the same approval by hash. New chains are made in the editor or from a template
//!   and saved under `My scripts`.
//! - Skua C# scripts use the private runner. Discovery reads verified source on the
//!   loader thread and never starts a script.

mod discovery;
pub(crate) mod farm;
pub(crate) mod last_script;
mod relogin_store;
mod options;
mod question;
pub use options::{apply_chain_options, apply_gbot_options};
#[cfg(test)]
pub(crate) use discovery::location;
use discovery::Browser;
use question::{prompt_view, show as show_prompt};
use grimlite_bot::script_library::discovery::{Catalog, Goal, Story};

use grimlite_bot::home_path::HomeDisplay;
use super::chain_editor::ChainEditor;
use super::drop_filter::DropFilterWindow;
use super::library_updates::{self, UpdatesWindow};
use super::templates::TemplatesWindow;
use crate::system::THIS_COMPUTER;
use crate::theme;
use egui::{Color32, Context, RichText, ScrollArea, Sense, Ui};
use grimlite_bot::Bot;
use grimlite_bot::script_library::chain::analyze_chain_text;
use grimlite_bot::script_library::risk::{self, RiskLevel, ScriptReport};
use grimlite_bot::script_library::state::{self as lib_state, CsRecord, ScriptsState};
use grimlite_bot::script_library::gate::{self, CsCheck, check_cs_with};
use grimlite_bot::script_library::{
    Category, Filter, IMPORT_COMMAND, Library, LoadError, MY_SCRIPTS_DIR, MY_SCRIPTS_SOURCE, ScriptFormat, default_library_root,
    sha256_hex, skua::{self, LibraryRead},
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::sync::{Arc, Mutex};

const ROW_H: f32 = 38.0;
const STEP_ROW_H: f32 = 18.0;
/// Code views stop here so a giant file cannot make the window crawl.
const MAX_CODE_LINES: usize = 20_000;

/// What the library asks the main UI to do (it owns the runner's step editor).
pub enum ScriptsRequest {
    /// Load this exact, already checked text into the runner and start it.
    /// `options` holds any user-configured settings to apply in memory without altering `raw`.
    Run {
        path: PathBuf,
        raw: String,
        options: Option<skua::OptionValues>,
    },
    /// Open this file (a copy in My scripts) in the step editor.
    Edit { path: PathBuf },
}

type LoadSlot = Arc<Mutex<Option<Result<(Library, Catalog), LoadError>>>>;

enum LoadState {
    NotStarted,
    Loading(LoadSlot),
    Ready(Box<Library>),
    /// Why the library could not be read, and whether it is simply not on this Mac yet.
    Failed(String, bool),
}

enum DetailBody {
    Gbot(ScriptReport),
    Code { lines: Vec<String>, truncated: bool },
    Error(String),
}

struct Detail {
    entry_idx: usize,
    changed: bool,
    body: DetailBody,
}

const TRUST_LABEL: &str = "Don't ask again for scripts in the installed library";

/// The offer to trust the installed library, with the digest of what it held when he was asked.
#[derive(Clone)]
struct LibraryTrust {
    ticked: bool,
    digest: String,
}

/// What waits for a read of the scripts folder. The read takes long enough to notice, so it is
/// made on its own thread, and one start hands the same read to every step.
enum AfterRead {
    Review {
        title: String,
        path: PathBuf,
        report: ScriptReport,
        approval: skua::CsApproval,
        run: bool,
        open_options: bool,
        skip_options: bool,
    },
    /// The owner approved with the trust box ticked.
    Trust { pending: PendingRun, answer: Answer },
    /// `defaults`: started with Run with defaults, so not with its options profile.
    Start { path: PathBuf, record: CsRecord, permit_trade: bool, defaults: bool },
    Trade { path: PathBuf, record: CsRecord, allow: bool },
    /// Unattended start from "Launch + last script": never opens a review window.
    UnattendedStart { title: String, path: PathBuf, record: CsRecord },
}

struct FolderRead {
    began: Instant,
    then: AfterRead,
    /// `None` when the folder cannot be read or may not be trusted.
    done: mpsc::Receiver<Option<LibraryRead>>,
}

/// A read this old no longer says what is in the folder. The window only looks for it while it
/// is shown, so closing the window can leave one waiting.
const FOLDER_READ_MAX_AGE: Duration = Duration::from_secs(10);

/// The buttons pressed on the first-run preview.
#[derive(Clone, Copy)]
struct Answer {
    approve_only: bool,
    allow_trading: bool,
}

/// A run waiting for the owner's confirm, holding the exact bytes that were checked.
struct PendingRun {
    title: String,
    action: AfterApproval,
    raw: String,
    sha256: String,
    /// What the approval (and a trade grant) is bound to: the file and every script it starts.
    key: String,
    report: ScriptReport,
    /// For a Lua plugin: its source, shown instead of steps.
    code: Option<Vec<String>>,
    /// The "don't ask again" box, only offered for a C# script in the installed library.
    trust: Option<LibraryTrust>,
    /// True when the owner clicked "Options" on an unapproved entry: open options after approving.
    open_options: bool,
    /// The script is approved already and lost only its trading: it may run without it.
    run_untraded: bool,
}

/// A C# script restart requested by "Save and restart", waiting for the old run to stop.
struct PendingCsRestart {
    path: PathBuf,
    record: CsRecord,
    permit_trade: bool,
    requested_at: Instant,
}

const CS_RESTART_TIMEOUT: Duration = Duration::from_secs(15);
const ARMED_START_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug)]
struct ArmedStart {
    account: String,
    since: Instant,
}

/// What happens once the owner approves.
enum AfterApproval {
    /// Load this file's checked bytes and run them.
    Run(PathBuf),
    /// The steps are already loaded (a Start button asked for this check): start them.
    StartLoaded,
    /// Load this Lua plugin (the approved bytes).
    LoadPlugin(PathBuf),
    /// Answer the Plugins window, which installs or loads the file itself.
    ForPlugins,
    /// Start this Skua C# script in the C# helper (the key covers it and every file it includes).
    RunCs(PathBuf, CsRecord),
}

/// The options form open in Details.
struct LocalDetail {
    path: PathBuf,
    format: ScriptFormat,
    target: options::ProfileTarget,
    /// The profile the form holds; Save writes to it.
    profile: String,
    form: skua::OptionsForm,
    /// The last save result.
    msg: Option<Result<String, String>>,
}

pub struct ScriptsWindow {
    bot: Arc<Bot>,
    /// Whether the Farm window is on screen, so a script may ask its questions there.
    pub open: bool,
    pub(crate) farm: farm::Farm,
    /// The search text of the open C# run log; `None` while it is closed.
    run_log: Option<String>,
    /// A saved or typed password is on screen: a running script's message waits, unshown.
    pub hold_prompts: bool,
    /// What the owner has typed into a running script's text question.
    question: question::Draft,
    root: PathBuf,
    load: LoadState,
    /// The bots that ship inside the app (`None` outside an app bundle, as in tests).
    bundled: Option<PathBuf>,
    state: ScriptsState,
    saved: ScriptsState,
    state_path: PathBuf,
    browser: Browser,
    filter: Filter,
    applied: Option<Filter>,
    filtered: Vec<usize>,
    selected: Option<usize>,
    detail: Option<Detail>,
    options: options::Panel,
    /// The C# file whose "log in again" box is ticked. Off for every other file.
    relogin_for: HashSet<PathBuf>,
    relogin_path: PathBuf,
    options_modal: Option<options::Modal>,
    local_options_path: PathBuf,
    local_options: options::SavedOptionsStore,
    last_scripts_path: PathBuf,
    last_scripts: last_script::LastScriptStore,
    last_script_account: Option<String>,
    tab_last_script: Option<last_script::TabLastScript>,
    armed: Option<ArmedStart>,
    pending_restart: Option<PendingCsRestart>,
    /// The file whose newest run started with its defaults (Run with defaults), not its profile.
    /// Any other run start clears it.
    defaults_run: Option<PathBuf>,
    local_has_options_cache: std::cell::RefCell<std::collections::BTreeMap<PathBuf, bool>>,
    cs_options_cache: std::collections::BTreeMap<(PathBuf, String), (bool, bool)>,
    local_detail: Option<LocalDetail>,
    last_ctx: Option<Context>,
    pending: Option<PendingRun>,
    folder_read: Option<FolderRead>,
    /// The dialog's answer for the Plugins window: the file's SHA-256, and `None` for Cancel or
    /// whether to load it.
    plugin_answer: Option<(String, Option<bool>)>,
    status: Option<(bool, String)>,
    requests: Vec<ScriptsRequest>,
    pub chain_editor: ChainEditor,
    pub templates: TemplatesWindow,
    pub drop_filter: DropFilterWindow,
    pub updates: UpdatesWindow,
    /// A path to select once the library has reloaded (a chain just saved).
    select_after_load: Option<PathBuf>,
}

impl ScriptsWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self::with_paths(bot, default_library_root(), lib_state::default_state_path())
    }

    /// Same as [`Self::new`] with the library folder and the saved-state file chosen by the caller.
    pub fn with_paths(bot: Arc<Bot>, root: PathBuf, state_path: PathBuf) -> Self {
        // Runs started anywhere in the app check the approvals this window keeps.
        bot.set_scripts_state_path(Some(state_path.clone()));
        let (state, status) = match ScriptsState::load(&state_path) {
            Ok(s) => (s, None),
            Err(e) => (
                ScriptsState::new_empty(),
                Some((
                    false,
                    if gate::asks() {
                        format!("Saved favorites and approvals could not be read, so every script will ask again: {e}")
                    } else {
                        format!("Saved favorites could not be read, and Lua plugins will ask again: {e}")
                    },
                )),
            ),
        };
        let local_options_path = options::SavedOptionsStore::path_for(&state_path);
        let local_options = options::SavedOptionsStore::load(&local_options_path);
        let last_scripts_path = last_script::LastScriptStore::path_for(&state_path);
        let last_scripts = last_script::LastScriptStore::load(&last_scripts_path);
        let relogin_path = relogin_store::path_for(&state_path);
        let relogin_for = relogin_store::load(&relogin_path);
        let last_script_account = grimlite_bot::engine::run_record::bot_account_hash(&bot);
        let tab_last_script = last_script_account
            .as_deref()
            .and_then(|h| last_scripts.get(h))
            .map(last_script::TabLastScript::File);
        Self {
            chain_editor: ChainEditor::new(root.clone()),
            templates: TemplatesWindow::new(root.clone()),
            drop_filter: DropFilterWindow::new(bot.clone()),
            updates: UpdatesWindow::new(root.clone(), state_path.clone()),
            select_after_load: None,
            bot,
            open: false,
            farm: farm::Farm::default(),
            hold_prompts: false,
            question: question::Draft::default(),
            run_log: None,
            root,
            bundled: grimlite_bot::script_library::bundled_bots_dir(),
            load: LoadState::NotStarted,
            saved: state.clone(),
            state,
            state_path,
            browser: Browser::default(),
            filter: Filter::default(),
            applied: None,
            filtered: Vec::new(),
            selected: None,
            detail: None,
            options: options::Panel::default(),
            relogin_for,
            relogin_path,
            options_modal: None,
            local_options_path,
            local_options,
            last_scripts_path,
            last_scripts,
            last_script_account,
            tab_last_script,
            armed: None,
            pending_restart: None,
            defaults_run: None,
            local_has_options_cache: Default::default(),
            cs_options_cache: std::collections::BTreeMap::new(),
            local_detail: None,
            last_ctx: None,
            pending: None,
            folder_read: None,
            plugin_answer: None,
            status,
            requests: Vec::new(),
        }
    }

    /// Whether this window or its run preview is on screen.
    pub fn has_open_window(&self) -> bool {
        self.open
            || self.pending.is_some()
            || self.options_modal.is_some()
            || self.chain_editor.open
            || self.drop_filter.open
            || self.updates.open
    }

    pub fn take_requests(&mut self) -> Vec<ScriptsRequest> {
        std::mem::take(&mut self.requests)
    }

    /// The main UI reports how a requested run or edit went.
    pub fn set_status(&mut self, ok: bool, message: String) {
        self.status = Some((ok, message));
    }

    fn start_load(&mut self, ctx: &Context) {
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        let root = self.root.clone();
        let bundled = self.bundled.clone();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("scripts-library-load".into())
            .spawn(move || {
                let result = Library::load_from(&root, bundled.as_deref()).map(|mut lib| {
                    let catalog = Catalog::attach(&mut lib);
                    (lib, catalog)
                });
                if let Ok(mut g) = out.lock() {
                    *g = Some(result);
                }
                ctx.request_repaint();
            });
        self.load = match spawned {
            Ok(_) => LoadState::Loading(slot),
            Err(e) => LoadState::Failed(format!("Could not start loading the library: {e}"), false),
        };
    }

    /// Reads the library again from disk (after an import or a new copy). Clears the selection.
    fn reload(&mut self, ctx: &Context) {
        self.applied = None;
        self.selected = None;
        self.detail = None;
        self.local_detail = None;
        self.local_has_options_cache.get_mut().clear();
        self.start_load(ctx);
    }

    /// Selects the entry for `select_after_load` once the library is ready.
    fn select_pending(&mut self) {
        let Some(path) = self.select_after_load.as_ref() else {
            return;
        };
        let LoadState::Ready(lib) = &self.load else {
            return;
        };
        let found = lib.entries.iter().position(|e| &lib.file_path(&e.entry) == path);
        self.select_after_load = None;
        if let Some(idx) = found {
            self.filter = Filter::default();
            self.browser.browse = Default::default();
            self.select(idx);
        }
    }

    fn poll_load(&mut self) {
        let LoadState::Loading(slot) = &self.load else {
            return;
        };
        let done = slot.lock().ok().and_then(|mut g| g.take());
        if let Some(result) = done {
            self.load = match result {
                Ok((lib, catalog)) => {
                    self.browser.catalog = catalog;
                    self.farm.library_changed();
                    self.browser.compare = false;
                    LoadState::Ready(Box::new(lib))
                }
                Err(e) => {
                    let missing = matches!(e, LoadError::Missing { .. });
                    LoadState::Failed(e.to_string(), missing)
                }
            };
            self.applied = None;
        }
    }

    fn refilter_if_needed(&mut self) {
        let LoadState::Ready(lib) = &self.load else {
            return;
        };
        let changed = self.applied.as_ref() != Some(&self.filter);
        if changed {
            self.filtered = lib.filter_indices(&self.filter, &self.state.favorites);
            self.applied = Some(self.filter.clone());
        }
        if self.browser.refresh(lib, &self.filtered, &self.state, changed, &self.bot)
            && self.selected.is_some_and(|i| self.browser.variants(i).is_empty()) {
            // A manual filter can remove the run target. Never leave an unrelated
            // Run button in the space where a matching preview belongs.
            self.selected = None;
            self.detail = None;
            self.browser.compare = false;
            self.browser.narrow_details = false;
        }
    }

    fn adopt_state(&mut self, state: ScriptsState) {
        if state != self.saved { self.applied = None; }
        self.saved = state.clone();
        self.state = state;
    }

    fn refresh_permissions(&mut self) {
        // Check the current tab's choices against disk at the point of use.
        // A missing or unreadable file always requires a fresh review.
        let state = ScriptsState::load(&self.state_path).unwrap_or_else(|_| ScriptsState::new_empty());
        self.adopt_state(state);
    }

    fn save_state(&mut self) -> bool {
        match self.state.save_edits(&self.saved, &self.state_path) {
            Ok(st) => {
                self.adopt_state(st);
                true
            }
            Err(e) => {
                self.refresh_permissions();
                self.status = Some((false, format!("Could not save script settings. {e}")));
                false
            }
        }
    }

    /// What goes on whichever page is showing, and with the window closed: approvals, the
    /// editors, and following the tab's run.
    pub fn background(&mut self, ctx: &Context) {
        self.last_ctx = Some(ctx.clone());
        self.sync_last_script_account();
        self.poll_armed_start(ctx);
        self.poll_folder_read();
        self.poll_pending_restart(ctx);
        self.take_review_request();
        self.show_pending(ctx);
        self.show_options_modal(ctx);
        self.show_run_log(ctx);
        self.chain_editor.show(ctx);
        self.drop_filter.show(ctx);
        if self.updates.open {
            match &self.load {
                LoadState::Ready(lib) if self.updates.installed.len() != lib.sources.len()
                    || self.updates.installed.iter().zip(&lib.sources).any(|(a, b)| a.repo != b.repo || a.commit != b.commit) =>
                {
                    self.updates.installed = lib.sources.clone();
                }
                LoadState::Failed(..) => self.updates.installed.clear(),
                _ => {}
            }
        }
        self.updates.show(ctx);
        self.watch_run(ctx);
        if let Some(saved) = self.chain_editor.take_saved() {
            self.record_chain_saved_file(&saved);
            self.select_after_load = Some(saved);
            self.farm.go(farm::Page::Library);
            self.reload(ctx);
        }
        // Reload once an update the owner started has finished.
        if self.updates.changed && library_updates::update_finished() {
            self.updates.changed = false;
            // New or changed C# scripts end "Don't ask again".
            self.refresh_permissions();
            self.reload(ctx);
        }
    }

    /// Reads the library when it is first needed and keeps the list up to date.
    fn tick(&mut self, ctx: &Context) {
        self.last_ctx = Some(ctx.clone());
        if matches!(self.load, LoadState::NotStarted) {
            self.start_load(ctx);
        }
        self.poll_load();
        self.poll_folder_read();
        self.select_pending();
        self.poll_evidence(ctx);
        self.refilter_if_needed();
    }

    /// A running script's question, above whichever page is showing.
    fn question(&mut self, ui: &mut Ui) {
        let run = skua::skua_run_status(&self.bot);
        let script = run.as_ref().map(|r| r.script.as_str());
        if let Some(view) = prompt_view(&self.bot, script, self.hold_prompts) {
            show_prompt(ui, &self.bot, &view, &mut self.question);
            // The countdown, and the question going away when the script gives up.
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        } else {
            self.question.clear();
            if run.as_ref().is_some_and(|r| r.running) {
                // A running C# script may ask at any time: look again soon.
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
        }
    }

    /// The log of this tab's current or last C# run, in a window of its own. Its lines may hold
    /// game text and are drawn as plain text.
    fn show_run_log(&mut self, ctx: &Context) {
        let Some(query) = &mut self.run_log else { return };
        let (Some(run), Some(lines)) = (skua::skua_run_status(&self.bot), skua::skua_run_log(&self.bot)) else {
            self.run_log = None;
            return;
        };
        let mut close = false;
        egui::Window::new("C# run log")
            .id(egui::Id::new("scripts_cs_run_log"))
            .title_bar(false)
            .collapsible(false)
            .default_size([520.0, 360.0])
            .order(egui::Order::Foreground)
            .frame(theme::window_frame(ctx))
            .show(ctx, |ui| {
                close |= theme::consume_esc_if_focused(ui);
                theme::window_header(ui, &format!("Log: {}", run.script), None, None, None);
                egui::Frame::NONE.inner_margin(crate::theme::Pad::ROW).show(ui, |ui| {
                    theme::text_input(ui, query, "Search this log", ui.available_width());
                    let shown = matching_lines(&lines, query);
                    let count = if query.is_empty() {
                        format!("{} lines", lines.len())
                    } else {
                        format!("{} of {} lines match", shown.len(), lines.len())
                    };
                    ui.label(RichText::new(count).small().color(theme::Palette::TEXT_MUTED));
                    let row = ui.text_style_height(&egui::TextStyle::Monospace);
                    ScrollArea::both()
                        .id_salt("cs_run_log_lines")
                        .max_height(240.0)
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show_rows(ui, row, shown.len(), |ui, rows| {
                            for line in &shown[rows] {
                                ui.add(egui::Label::new(RichText::new(*line).monospace()).extend());
                            }
                        });
                    ui.label(
                        RichText::new("Keeps the last 2,000 lines of this run.").small().color(theme::Palette::TEXT_MUTED),
                    );
                    ui.horizontal(|ui| {
                        let size = [80.0, crate::theme::Space::CONTROL_H_COMPACT];
                        if theme::secondary_button(ui, "Copy", size).on_hover_text("Copy the shown lines").clicked() {
                            ui.ctx().copy_text(shown.join("\n"));
                        }
                        close |= theme::secondary_button(ui, "Close", size).clicked();
                    });
                });
            });
        if close {
            self.run_log = None;
        } else if run.running {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    /// The last thing that happened, until the owner dismisses it.
    fn status_line(&mut self, ui: &mut Ui) {
        let Some((ok, msg)) = &self.status else { return };
        let color = if *ok { theme::Palette::SUCCESS } else { theme::Palette::DANGER };
        let mut dismiss = false;
        ui.horizontal(|ui| {
            dismiss = ui.small_button("Dismiss").clicked();
            ui.add(egui::Label::new(RichText::new(msg).small().color(color)).truncate());
        });
        if dismiss { self.status = None; }
    }

    fn library_page(&mut self, ui: &mut Ui) {
        // The run belongs to this tab, even if the selection changes or the
        // library is reloading. Its log must be reachable from the results too.
        let run = skua::skua_run_status(&self.bot);
        let active = self.bot.runner.is_running() || run.as_ref().is_some_and(|r| r.running);
        if let Some(run) = &run {
            let report = skua::skua_run_report(&self.bot);
            let mut click = None;
            egui::CollapsingHeader::new("Skua activity").default_open(true).show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("skua_activity")
                    .max_height((ui.available_height() * 0.3).clamp(64.0, 160.0))
                    .show(ui, |ui| click = show_cs_run(ui, run, report.as_ref()));
            });
            match click {
                Some(RunClick::OpenLog) => self.run_log = Some(String::new()),
                Some(RunClick::Stop) => {
                    skua::stop_skua_script(&self.bot, "Stop was pressed on this tab");
                }
                None => {}
            }
            ui.add_space(crate::theme::Space::SM);
        }
        match &self.load {
            LoadState::NotStarted | LoadState::Loading(_) => {
                loading(ui);
                return;
            }
            LoadState::Failed(..) if active => {
                ui.label("The library is unavailable. You can still follow or stop this run here.");
                if ui.button("Retry library").clicked() {
                    self.reload(ui.ctx());
                }
                return;
            }
            LoadState::Failed(msg, missing) => {
                let (msg, missing) = (msg.clone(), *missing);
                self.show_load_failure(ui, &msg, missing);
                return;
            }
            LoadState::Ready(_) => {}
        }
        self.blocked_note(ui);
        let narrow = ui.available_width() < 575.0;
        let show_details = narrow && self.browser.narrow_details && self.selected.is_some();
        if show_details {
            ui.horizontal(|ui| {
                if ui.button("Back to results").clicked() { self.browser.narrow_details = false; }
                let text = self.browser.here.as_ref()
                    .map(|h| format!("Near you  ·  {}  ·  {}", h.map, h.cell))
                    .unwrap_or_else(|| "Waiting for a map".into());
                ui.add(egui::Label::new(RichText::new(text).small().color(theme::Palette::ACCENT_BRAND)).truncate());
            });
        } else {
            self.toolbar(ui);
            if self.only_bundled() {
                if ui.available_height() < 500.0 {
                    ui.collapsing("Download the script library", |ui| self.download_banner(ui));
                } else {
                    self.download_banner(ui);
                }
            }
        }
        ui.add_space(crate::theme::Space::SM);

        let avail = ui.available_size();
        if narrow {
            if show_details {
                self.preview_scroll(ui);
            } else {
                self.list(ui);
            }
            return;
        }
        let list_w = (avail.x * 0.43).clamp(225.0, 420.0);
        let height = avail.y.max(80.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(list_w, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(egui::vec2(list_w, height));
                    self.list(ui);
                },
            );
            ui.separator();
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| self.preview_scroll(ui),
            );
        });
    }

    /// Whether no source has been downloaded or generated: the list is local files only.
    fn only_bundled(&self) -> bool {
        matches!(&self.load, LoadState::Ready(lib) if lib.sources.is_empty() && lib.generated.is_empty())
    }

    /// The empty state: no library on this Mac yet (`missing`), or one that could not be read.
    /// Plain words for the owner; the import command stays in the developer docs.
    fn show_load_failure(&mut self, ui: &mut Ui, msg: &str, missing: bool) {
        theme::card(ui, "Script library", |ui| {
            let (headline, body) = if missing {
                (
                    format!("No scripts on {THIS_COMPUTER} yet"),
                    "Scripts are written by other players and kept in public repositories. You \
                     choose which to download, and see each one's link and license first.",
                )
            } else {
                (
                    format!("The script library on {THIS_COMPUTER} could not be read"),
                    "Downloading a source again makes a new list. The list that could not be read \
                     is kept beside it, and so are your own scripts and any you edited.",
                )
            };
            ui.label(RichText::new(headline).strong().color(theme::Palette::TEXT_TITLE));
            ui.add_space(crate::theme::Space::XS);
            theme::empty_state(ui, body);
            if !missing {
                // The reason, without the developer's rebuild command that follows it.
                let reason = msg.split(" Rebuild").next().unwrap_or(msg);
                ui.add_space(crate::theme::Space::XS);
                ui.label(RichText::new(reason).small().color(theme::Palette::TEXT_MUTED));
            }
            ui.add_space(crate::theme::Space::MD);
            let size = [210.0, crate::theme::Space::CONTROL_H];
            if theme::primary_button(ui, "Download the script library", size)
                .on_hover_text("Shows the sources to choose from. Nothing downloads yet")
                .clicked()
            {
                self.updates.open = true;
            }
            ui.add_space(crate::theme::Space::SM);
            if theme::secondary_button(ui, "Check again", [110.0, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text(format!("Look for the library on {THIS_COMPUTER} again"))
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.reload(&ctx);
            }
        });
    }

    /// Above the list when nothing has been downloaded (My scripts only): the community
    /// library is offered as a download. Run stays the window's main action, so
    /// the download is a gray button here.
    fn download_banner(&mut self, ui: &mut Ui) {
        egui::Frame::new()
            .fill(theme::Palette::BG_SURFACE)
            .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
            .corner_radius(crate::theme::Radius::CARD)
            .inner_margin(crate::theme::Pad::BANNER)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::empty_state(
                    ui,
                    "No scripts have been downloaded yet. Other players write them and keep them in \
                     public repositories; download the script library to add them here.",
                );
                ui.add_space(crate::theme::Space::XS);
                let size = [200.0, crate::theme::Space::CONTROL_H_COMPACT];
                if theme::secondary_button(ui, "Download the script library", size)
                    .on_hover_text("Shows the sources to choose from. Nothing downloads yet")
                    .clicked()
                {
                    self.updates.open = true;
                }
            });
        ui.add_space(crate::theme::Space::SM);
    }

    fn list(&mut self, ui: &mut Ui) {
        let LoadState::Ready(lib) = &self.load else {
            return;
        };
        if self.browser.rows.is_empty() {
            ui.label(RichText::new("No matches in this view.").color(theme::Palette::TEXT_MUTED));
            if self.browser.browse.source.as_deref() == Some(MY_SCRIPTS_SOURCE) {
                ui.label(RichText::new("What you save from Bot Maker, or with Edit a copy, is listed here.")
                    .small().color(theme::Palette::TEXT_MUTED));
            }
            if ui.button("See all scripts").clicked() {
                self.clear_filters();
                self.browser.browse = Default::default();
            }
            return;
        }
        let count = self.browser.groups.len();
        ui.label(RichText::new(format!("{}  ·  {count} {}", self.browser.browse.goal.label(),
            if count == 1 { "result" } else { "results" })).small().color(theme::Palette::TEXT_MUTED));
        let mut clicked: Option<usize> = None;
        let mut fav_toggled: Option<String> = None;
        ScrollArea::vertical()
            .id_salt("scripts_list")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, self.browser.rows.len(), |ui, range| {
                for row in range {
                    let slot = match &self.browser.rows[row] {
                        discovery::Row::Section(label, n) => {
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ROW_H),
                                egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    let text = format!("{label}  ·  {n}");
                                    ui.add(egui::Label::new(RichText::new(&text)
                                        .strong().color(theme::Palette::ACCENT_BRAND)).truncate()).on_hover_text(text);
                                });
                            continue;
                        }
                        discovery::Row::Item(slot) => *slot,
                    };
                    let versions = &self.browser.groups[slot].versions;
                    let selected = self.selected.is_some_and(|s| versions.contains(&s));
                    let idx = self.selected.filter(|_| selected).unwrap_or(versions[0]);
                    let e = &lib.entries[idx];
                    let guide = &self.browser.catalog.guides[idx];
                    let w = ui.available_width();
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, ROW_H), Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &e.entry.title));
                    let bg = if selected {
                        theme::Palette::ACCENT_SELECT
                    } else if resp.hovered() {
                        theme::Palette::BG_BUTTON_HOVER
                    } else if row % 2 == 1 {
                        theme::Palette::BG_ROW_ALT
                    } else {
                        Color32::TRANSPARENT
                    };
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect.shrink(1.0), theme::Radius::SMALL, bg);
                    if selected {
                        theme::paint_row_accent_bar(ui, rect, theme::Palette::ACCENT_BRAND);
                    }

                    let fav = self.state.is_favorite(&e.entry.id);
                    let dot_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 14.0, rect.center().y),
                        egui::vec2(18.0, 18.0),
                    );
                    let dot = ui
                        .interact(dot_rect, ui.id().with(("fav", idx)), Sense::click())
                        .on_hover_text(if fav { "Remove from favorites" } else { "Add to favorites" });
                    let c = dot_rect.center();
                    if fav {
                        painter.circle_filled(c, 5.0, theme::Palette::ACCENT_BRAND);
                    } else {
                        let stroke_color = if dot.hovered() {
                            theme::Palette::ACCENT_BRAND
                        } else {
                            theme::Palette::BORDER_HOVER
                        };
                        painter.circle_stroke(c, 5.0, egui::Stroke::new(crate::theme::Line::ICON, stroke_color));
                    }
                    if dot.clicked() {
                        fav_toggled = Some(e.entry.id.clone());
                    } else if resp.clicked() {
                        clicked = Some(idx);
                    }

                    let text_x = rect.left() + 28.0;
                    let title_color = if selected {
                        theme::Palette::TEXT_TITLE
                    } else {
                        theme::Palette::TEXT_PRIMARY
                    };
                    let line = |text: String, y, size, color| {
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            text, egui::FontId::proportional(size), color,
                        );
                        job.wrap.max_width = (rect.right() - text_x - 6.0).max(1.0);
                        job.wrap.max_rows = 1;
                        job.wrap.break_anywhere = true;
                        painter.galley(egui::pos2(text_x, rect.top() + y), painter.layout_job(job), color);
                    };
                    let title = guide.title.clone();
                    let mut meta = if versions.len() > 1 { format!("{} versions  ·  ", versions.len()) }
                        else if let Some(reason) = self.browser.standings.of(idx).reason() { format!("{reason}  ·  ") }
                        else if guide.warning.is_some() { "Check first  ·  ".to_owned() }
                        else { String::new() };
                    if guide.what.is_empty() { meta.truncate(meta.trim_end_matches("  ·  ").len()); }
                    meta.push_str(&guide.what);
                    let mut from = vec![discovery::file_name(&e.entry), e.entry.format.label(), guide.source()];
                    from.extend(guide.author.as_deref());
                    resp.on_hover_text(format!("{title}\n{}\n{}", guide.what, from.join("  ·  ")));
                    line(title, 6.0, crate::theme::Type::NOTE, title_color);
                    line(meta, 22.0, crate::theme::Type::CAPTION, theme::Palette::TEXT_MUTED);
                }
            });
        if let Some(id) = fav_toggled {
            self.state.toggle_favorite(&id);
            self.save_state();
            if self.filter.favorites_only {
                self.applied = None;
            }
        }
        if let Some(idx) = clicked {
            self.select(idx);
        }
    }

    /// Reads the selected file once and builds its preview.
    fn select(&mut self, idx: usize) {
        let LoadState::Ready(lib) = &self.load else {
            return;
        };
        let Some(e) = lib.entries.get(idx) else {
            return;
        };
        self.browser.narrow_details = true;
        self.browser.compare = false;
        self.selected = Some(idx);
        let path = lib.file_path(&e.entry);
        let mut changed = false;
        let body = match grimlite_bot::script_library::read_script(&path) {
            Err(err) => DetailBody::Error(format!(
                "Could not read {}: {err}. Rebuild the library with: {IMPORT_COMMAND}",
                path.shown()
            )),
            Ok(bytes) => {
                changed = !sha256_hex(&bytes).eq_ignore_ascii_case(&e.entry.sha256);
                let text = String::from_utf8_lossy(&bytes);
                match e.entry.format {
                    ScriptFormat::Gbot => DetailBody::Gbot(risk::analyze_gbot_from(&text, &path)),
                    ScriptFormat::Chain => DetailBody::Gbot(analyze_chain_text(&text)),
                    ScriptFormat::SkuaCs | ScriptFormat::Lua => {
                        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
                        let truncated = lines.len() > MAX_CODE_LINES;
                        lines.truncate(MAX_CODE_LINES);
                        DetailBody::Code { lines, truncated }
                    }
                }
            }
        };
        self.options = options::Panel::default();
        self.local_detail = None;
        self.detail = Some(Detail {
            entry_idx: idx,
            changed,
            body,
        });
    }

    fn details(&mut self, ui: &mut Ui) {
        let LoadState::Ready(lib) = &self.load else {
            return;
        };
        let Some(detail) = self.detail.as_ref().filter(|d| Some(d.entry_idx) == self.selected)
        else {
            ui.label(
                RichText::new("Pick a script on the left to see what it does.")
                    .color(theme::Palette::TEXT_MUTED),
            );
            return;
        };
        let e = &lib.entries[detail.entry_idx];
        let entry = &e.entry;
        let path = lib.file_path(entry);

        let Some(guide) = self.browser.catalog.guides.get(detail.entry_idx) else { return };
        ui.label(RichText::new(&guide.title)
            .size(theme::Type::SUBHEADING).strong().color(theme::Palette::TEXT_TITLE));
        let mut meta = vec![guide.source().to_owned()];
        if let Some(author) = &guide.author { meta.push(format!("by {author}")); }
        meta.push(entry.format.label().to_string());
        meta.push(discovery::file_name(entry).to_owned());
        meta.push(guide.story.map_or(e.category.label(), Story::label).to_string());
        ui.label(RichText::new(meta.join("  ·  ")).small().color(theme::Palette::TEXT_MUTED));
        let mut other = None;
        let count = self.browser.variants(detail.entry_idx).len();
        if count > 1 {
            if ui.button(if self.browser.compare { "Hide versions".into() } else { format!("Compare versions ({count})") }).clicked() {
                self.browser.compare = !self.browser.compare;
            }
            if self.browser.compare {
                for (rank, &idx) in self.browser.variants(detail.entry_idx).iter().enumerate() {
                    let candidate = &lib.entries[idx].entry;
                    let g = &self.browser.catalog.guides[idx];
                    let version = format!("{}  ·  {}  ·  {}", g.source(), g.author.as_deref().unwrap_or("Creator unlisted"), candidate.format.label());
                    theme::card(ui, "", |ui| {
                        if rank == 0 && g.recommendable() {
                            let reason = if g.preferred(&self.state) { "Recommended · Preferred source or creator" }
                                else if candidate.format == ScriptFormat::SkuaCs { "Recommended · Skua" }
                                else { "First match" };
                            ui.label(RichText::new(reason).small().color(theme::Palette::ACCENT_BRAND));
                        }
                        let file = candidate.original_path.rsplit('/').next().unwrap_or(&candidate.path);
                        if ui.add(egui::Button::selectable(idx == detail.entry_idx, file).wrap())
                            .on_hover_text(&candidate.path).clicked() {
                            other = Some(idx);
                        }
                        ui.label(RichText::new(version).small().color(theme::Palette::TEXT_MUTED));
                        if g.needs_runner {
                            ui.label(RichText::new("Needs the Skua helper").small().color(theme::Palette::WARNING));
                        }
                        if let Some(warning) = g.warning {
                            ui.label(RichText::new(warning).small().color(theme::Palette::WARNING));
                        } else if !g.description.is_empty() { ui.label(RichText::new(&g.description).small()); }
                        let travel = if g.maps.is_empty() { "Route unknown".to_owned() } else { g.maps.join(", ") };
                        ui.add(egui::Label::new(RichText::new(&travel).small().color(theme::Palette::TEXT_MUTED)).truncate());
                    });
                }
            }
        }
        if let Some(warning) = guide.warning.filter(|_| !detail.changed) {
            ui.label(RichText::new(warning).small().color(theme::Palette::WARNING));
        }
        discovery::summary(ui, guide, detail.changed);
        if let Some(idx) = other {
            self.select(idx);
            return;
        }
        let mut run_clicked = false;
        let cs_missing = (entry.format == ScriptFormat::SkuaCs)
            .then(cs_missing)
            .flatten();
        let cs_running = skua::cs_running(&self.bot);
        let mut copy_clicked = false;
        let mut fav_clicked = false;
        let fav = self.state.is_favorite(&entry.id);
        ui.horizontal_wrapped(|ui| {
            match (&detail.body, entry.format) {
                (DetailBody::Error(_), _) => {}
                (_, ScriptFormat::SkuaCs) if guide.helper && !detail.changed => {}
                (DetailBody::Gbot(report), ScriptFormat::Gbot | ScriptFormat::Chain) => {
                    let blocked = report.blocked_reason().is_some();
                    run_clicked = theme::primary_button_enabled(ui, !blocked && !cs_running, "Run", [72.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text(if cs_running {
                            "Stop the current Skua script first."
                        } else if blocked {
                            "This script is blocked; see the reason below"
                        } else if gate::asks() {
                            "Start it. New or changed scripts ask first."
                        } else {
                            "Start it"
                        })
                        .clicked();
                    copy_clicked = ui
                        .button("Edit a copy")
                        .on_hover_text(format!(
                            "Copy it into {MY_SCRIPTS_DIR} and open the copy in the step editor. The original is never changed. Stops a running bot."
                        ))
                        .clicked();
                }
                (_, ScriptFormat::SkuaCs) if cs_running => {}
                (_, ScriptFormat::SkuaCs) if cs_missing.is_none() => {
                    run_clicked = theme::primary_button(ui, "Run", [72.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text(if gate::asks() {
                            "Run it with the C# helper on this tab. New or changed scripts ask first. Trading requires a separate grant."
                        } else {
                            "Run it with the C# helper on this tab"
                        })
                        .clicked();
                }
                (_, ScriptFormat::Lua) => {
                    run_clicked = theme::primary_button(ui, "Load", [72.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Load this plugin. New or changed files show their code and ask first.")
                        .clicked();
                }
                _ => {}
            }
            fav_clicked = ui
                .button(if fav { "Unfavorite" } else { "Favorite" })
                .clicked();
        });
        if entry.format == ScriptFormat::SkuaCs && cs_missing.is_none() && (!guide.helper || detail.changed) {
            let running = skua::skua_run_report(&self.bot).and_then(|r| r.relogin);
            let (mut on, open) = relogin_box(&self.relogin_for, &path, running.as_ref());
            let changed = ui
                .add_enabled_ui(open, |ui| theme::checkbox(ui, &mut on, RELOGIN_LABEL).changed())
                .inner;
            if changed {
                // Saved against the latest file, so another window's ticks are kept.
                match relogin_store::toggle(&self.relogin_path, &path, on) {
                    Ok(saved) => self.relogin_for = saved,
                    Err(err) => {
                        set_relogin_box(&mut self.relogin_for, &path, on);
                        eprintln!("Couldn't save log in again settings: {err}");
                    }
                }
                skua::set_skua_relogin(&self.bot, &path, on);
            }
        }
        match entry.format {
            ScriptFormat::SkuaCs if cs_missing.is_some() => {
                ui.label(
                    RichText::new(format!(
                        "C# scripts can't run here yet. {}",
                        cs_missing.as_deref().unwrap_or_default()
                    ))
                    .small()
                    .color(theme::Palette::WARNING),
                );
            }
            ScriptFormat::Lua => {
                ui.label(
                    RichText::new("Lua plugin. Each exact file is approved once before it loads, here or from a control client.")
                        .small()
                        .color(theme::Palette::TEXT_MUTED),
                );
            }
            _ => {}
        }
        let id = entry.id.clone();
        let format = entry.format;
        let title = entry.title.clone();
        let entry_clone = entry.clone();
        let mut cs_action = options::Action::None;
        let show_cs_options = format == ScriptFormat::SkuaCs
            && cs_missing.is_none()
            && !cs_running
            && (!guide.helper || detail.changed);
        if show_cs_options {
            cs_action = self.options.show(ui, &self.bot, &path, &self.root);
        } else if matches!(format, ScriptFormat::Gbot | ScriptFormat::Chain)
            && !matches!(detail.body, DetailBody::Error(_))
            && let DetailBody::Gbot(report) = &detail.body
            && report.blocked_reason().is_none()
        {
            let key = report.approval_key.clone();
            let needs_review = !gate::may_run(&self.state, &key);
            if needs_review {
                if options::local_has_options(&path, format)
                    && ui.button("Review before setting options").clicked()
                {
                    self.open_options_for(title, path.clone(), format);
                    return;
                }
            } else {
                show_local_detail_options(
                    ui,
                    &path,
                    format,
                    &mut self.local_detail,
                    &mut self.local_options,
                    &mut self.status,
                    &self.root,
                    &self.local_options_path,
                );
            }
        }
        ui.collapsing("Source details", |ui| {
            ui.label(RichText::new(&entry.path).small().monospace());
            ui.label(RichText::new(format!("Index SHA-256  ·  {}", entry.sha256.get(..12)
                .unwrap_or(&entry.sha256))).small().color(theme::Palette::TEXT_MUTED));
            if !entry.also_in.is_empty() {
                let repos: Vec<_> = entry.also_in.iter().map(|l| l.repo.as_str()).collect();
                ui.label(RichText::new(format!("Same file in {}", dedup(&repos).join(", "))).small());
            }
        });
        ui.add_space(crate::theme::Space::SM);

        let mut trade_toggle: Option<(String, bool)> = None;
        match &detail.body {
            DetailBody::Error(msg) => {
                ui.label(RichText::new(msg).color(theme::Palette::DANGER));
            }
            DetailBody::Gbot(report) => {
                if gate::asks() && report.trades() && report.blocked_reason().is_none() {
                    let key = report.approval_key.clone();
                    let allowed = self.state.may_trade(&key);
                    ui.horizontal_wrapped(|ui| {
                        if allowed {
                            ui.label(RichText::new("Trading allowed for this exact file.").small().color(theme::Palette::WARNING));
                            if ui.small_button("Take back").clicked() {
                                trade_toggle = Some((key.clone(), false));
                            }
                        } else {
                            ui.label(RichText::new("Not allowed to trade: its shop, buy, sell and bank steps stop the run. Raw game messages still go out.").small().color(theme::Palette::TEXT_MUTED));
                            if ui.small_button("Allow trading").clicked() {
                                trade_toggle = Some((key.clone(), true));
                            }
                        }
                    });
                    ui.add_space(crate::theme::Space::XS);
                }
                ui.allocate_ui(egui::vec2(ui.available_width(), 340.0), |ui| {
                    show_report(ui, report, "scripts_detail");
                });
            }
            DetailBody::Code { lines, truncated } => {
                if *truncated {
                    ui.label(
                        RichText::new(format!("Showing the first {MAX_CODE_LINES} lines."))
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                    );
                }
                ui.collapsing("View source code", |ui| {
                    ui.allocate_ui(egui::vec2(ui.available_width(), 340.0), |ui| code_view(ui, lines));
                });
            }
        }

        match cs_action {
            options::Action::Review => {
                self.review_cs_for(title, path.clone(), false, true);
                return;
            }
            options::Action::Trade(record, allow) => {
                self.refresh_permissions();
                let library = self.library_to_read(&record);
                self.with_folder(library, AfterRead::Trade { path: path.clone(), record, allow });
            }
            options::Action::Distrust(library) => {
                self.refresh_permissions();
                self.state.distrust_library(&library);
                self.save_state();
            }
            options::Action::SavedCs(saved_path, saved_key) => {
                self.cs_options_cache.insert((saved_path, saved_key), (true, true));
            }
            options::Action::None => {}
        }
        if let Some((key, allow)) = trade_toggle {
            if allow {
                self.state.grant_trade(&key);
            } else {
                self.state.revoke_trade(&key);
            }
            self.save_state();
        }
        if fav_clicked {
            self.state.toggle_favorite(&id);
            self.save_state();
            if self.filter.favorites_only {
                self.applied = None;
            }
        }
        if run_clicked {
            self.begin(title, path.clone(), format);
        }
        if copy_clicked {
            let LoadState::Ready(lib) = &self.load else {
                return;
            };
            let mine = path.starts_with(self.root.join(MY_SCRIPTS_DIR));
            if format == ScriptFormat::Chain {
                let target = if mine { Ok(path) } else { lib.copy_to_my_scripts(&entry_clone) };
                match target.and_then(|p| self.chain_editor.open_file(&p)) {
                    Ok(()) => {
                        self.status = Some((true, "Opened in the quest chain editor.".into()));
                        if !mine {
                            let ctx = ui.ctx().clone();
                            self.reload(&ctx);
                        }
                    }
                    Err(e) => self.status = Some((false, e)),
                }
                return;
            }
            match lib.copy_to_my_scripts(&entry_clone) {
                Ok(copy) => {
                    self.status = Some((
                        true,
                        format!("Copied to {MY_SCRIPTS_DIR}. Opened the copy in the step editor."),
                    ));
                    self.requests.push(ScriptsRequest::Edit { path: copy });
                    let ctx = ui.ctx().clone();
                    self.reload(&ctx);
                }
                Err(e) => self.status = Some((false, e)),
            }
        }
    }

    /// A Start pressed elsewhere (the step editor, hotkey, top bar) on a script that still needs the
    /// owner's approval: show the same check before running it.
    fn take_review_request(&mut self) {
        let Some(req) = self.bot.take_review_request() else {
            return;
        };
        // Nothing asks while the prompts are off, so there is no check to show.
        if self.pending.is_some() || !gate::asks() {
            return;
        }
        // The approvals may have changed on disk (another window, the control socket).
        self.refresh_permissions();
        let report = review_report(&req.raw, req.path.as_deref());
        if let Some(reason) = report.blocked_reason() {
            self.status = Some((false, format!("Not run. {reason}")));
            return;
        }
        self.pending = Some(PendingRun {
            title: req.name,
            action: AfterApproval::StartLoaded,
            sha256: sha256_hex(req.raw.as_bytes()),
            key: report.approval_key.clone(),
            raw: req.raw,
            report,
            code: None,
            trust: None,
            open_options: false,
            run_untraded: false,
        });
    }

    pub(super) fn entry_has_options_cached(&self, lib: &Library, idx: usize) -> bool {
        let Some(e) = lib.entries.get(idx) else {
            return false;
        };
        let guide = &self.browser.catalog.guides[idx];
        match e.entry.format {
            ScriptFormat::SkuaCs => {
                if guide.needs_runner || guide.helper {
                    return false;
                }
                let path = lib.file_path(&e.entry);
                !self
                    .cs_options_cache
                    .iter()
                    .any(|((p, _), (has_opts, _))| *p == path && !*has_opts)
            }
            ScriptFormat::Gbot | ScriptFormat::Chain => {
                let path = lib.file_path(&e.entry);
                if let Some(&has) = self.local_has_options_cache.borrow().get(&path) {
                    return has;
                }
                let has = options::local_has_options(&path, e.entry.format);
                self.local_has_options_cache.borrow_mut().insert(path, has);
                has
            }
            ScriptFormat::Lua => false,
        }
    }

    pub(super) fn open_options_entry(&mut self, idx: usize) {
        let LoadState::Ready(lib) = &self.load else {
            return;
        };
        let Some(e) = lib.entries.get(idx) else {
            return;
        };
        let (path, format) = (lib.file_path(&e.entry), e.entry.format);
        let title = self.browser.catalog.guides[idx].title.clone();
        self.open_options_for(title, path, format);
    }

    fn open_options_for(&mut self, title: String, path: PathBuf, format: ScriptFormat) {
        match format {
            ScriptFormat::SkuaCs => self.review_cs_for(title, path, false, true),
            ScriptFormat::Gbot | ScriptFormat::Chain => self.open_local_options(title, path, format),
            ScriptFormat::Lua => {}
        }
    }

    fn open_local_options(&mut self, title: String, path: PathBuf, format: ScriptFormat) {
        let raw = match grimlite_bot::script_library::read_script(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => {
                self.status = Some((false, format!("Could not read {}: {e}", path.shown())));
                return;
            }
        };
        let sha256 = sha256_hex(raw.as_bytes());
        let is_chain = format == ScriptFormat::Chain
            || path.extension().and_then(|e| e.to_str()) == Some("bqchain");
        let report = if is_chain {
            analyze_chain_text(&raw)
        } else {
            risk::analyze_gbot_from(&raw, &path)
        };
        if let Some(reason) = report.blocked_reason() {
            self.status = Some((false, format!("Blocked. {reason}")));
            return;
        }
        self.refresh_permissions();
        if !gate::may_run(&self.state, &report.approval_key) {
            self.pending = Some(PendingRun {
                title,
                action: AfterApproval::Run(path),
                raw,
                sha256,
                key: report.approval_key.clone(),
                report,
                code: None,
                trust: None,
                open_options: true,
                run_untraded: false,
            });
            return;
        }
        let saved = self.local_options.get_for(&self.root, &path, &sha256).cloned();
        match options::local_form_for(&path, format, &raw, saved.as_ref()) {
            Ok(form) => {
                let edit_action = self.cs_edit_action(&path);
                self.options_modal = Some(options::Modal::open_local(
                    title,
                    path,
                    raw,
                    sha256,
                    form,
                    options::ModalMode::Edit(if edit_action == options::EditAction::Run {
                        options::EditAction::Run
                    } else {
                        options::EditAction::None
                    }),
                ));
            }
            Err(e) => self.status = Some((false, e)),
        }
    }

    pub(super) fn record_chain_saved(&mut self, path: &std::path::Path, raw: &str) {
        let sha256 = sha256_hex(raw.as_bytes());
        if let Ok(form) = options::local_form_for(path, ScriptFormat::Chain, raw, None) {
            let vals = options::changes(&form);
            let _ = self.local_options.set_for(
                &self.root,
                path,
                &sha256,
                vals,
                &self.local_options_path,
            );
            self.local_has_options_cache
                .get_mut()
                .insert(path.to_path_buf(), !form.options.is_empty());
        }
    }

    fn record_chain_saved_file(&mut self, path: &std::path::Path) {
        if let Ok(raw) = grimlite_bot::script_library::read_script_text(path) {
            self.record_chain_saved(path, &raw);
        }
    }

    fn sync_last_script_account(&mut self) {
        let current = grimlite_bot::engine::run_record::bot_account_hash(&self.bot);
        if current != self.last_script_account {
            self.last_script_account.clone_from(&current);
            self.tab_last_script = current
                .as_deref()
                .and_then(|h| self.last_scripts.get(h))
                .map(last_script::TabLastScript::File);
        }
    }

    fn remember_last_script(&mut self, title: String, path: PathBuf, format: ScriptFormat) {
        if !last_script::LastScript::is_runnable(format) {
            return;
        }
        let entry = last_script::LastScript { title, path, format };
        self.tab_last_script = Some(last_script::TabLastScript::File(entry.clone()));
        if let Some(account) = grimlite_bot::engine::run_record::bot_account_hash(&self.bot) {
            self.last_script_account = Some(account.clone());
            let _ = self.last_scripts.set(&account, entry, &self.last_scripts_path);
        }
    }

    /// Whether the script running now is `path` started with its defaults, so no profile names
    /// what it runs with.
    pub(super) fn running_with_defaults(&self, path: &std::path::Path) -> bool {
        defaults_running(self.defaults_run.as_deref(), path, self.bot.runner.is_running() || skua::cs_running(&self.bot))
    }

    pub(crate) fn has_last_script(&self) -> bool {
        match &self.tab_last_script {
            Some(last_script::TabLastScript::File(f)) => f.path.is_file(),
            Some(last_script::TabLastScript::LoadedGbot) => self.bot.runner.has_commands(),
            None => false,
        }
    }

    pub(crate) fn last_script_label(&self) -> Option<String> {
        match &self.tab_last_script {
            Some(last_script::TabLastScript::File(f)) if f.path.is_file() => {
                Some(f.display_name())
            }
            Some(last_script::TabLastScript::LoadedGbot) if self.bot.runner.has_commands() => {
                let name = self.bot.runner.loaded_name();
                (!name.is_empty()).then_some(name)
            }
            _ => None,
        }
    }

    /// Arms this tab to start `account_hash`'s last script once login and map load finish.
    pub(crate) fn arm_last_script(&mut self, account_hash: String, since: Instant) {
        self.armed = Some(ArmedStart { account: account_hash, since });
    }

    pub(crate) fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

    pub(crate) fn has_pending_folder_read(&self) -> bool {
        self.folder_read.is_some()
    }

    fn refuse_armed(&mut self, msg: String) {
        self.armed = None;
        self.bot.logs.push_script(msg.clone());
        self.status = Some((false, msg));
    }

    /// Polls a pending "Launch + last script" start on this tab (active or background).
    pub(crate) fn poll_armed_start(&mut self, ctx: &Context) {
        self.sync_last_script_account();
        let Some(armed) = self.armed.clone() else {
            return;
        };
        if let Some(why) = self.bot.relogin.blocked() {
            self.refuse_armed(format!("Not started: {why}"));
            return;
        }
        if self.bot.runner.is_running() || skua::cs_running(&self.bot) {
            self.armed = None;
            return;
        }
        if armed.since.elapsed() >= ARMED_START_TIMEOUT {
            self.refuse_armed("Not started: login timed out after 120 s.".into());
            return;
        }
        let snap = self.bot.state.snapshot();
        if !(snap.logged_in && !snap.map.trim().is_empty() && !snap.map_loading) {
            ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        let current = grimlite_bot::engine::run_record::bot_account_hash(&self.bot);
        if current.as_deref() != Some(armed.account.as_str()) {
            self.refuse_armed("Not started: logged into a different account.".into());
            return;
        }
        self.armed = None;
        self.run_last_script_unattended(&armed.account);
    }

    fn run_last_script_unattended(&mut self, account_hash: &str) {
        self.last_scripts = last_script::LastScriptStore::load(&self.last_scripts_path);
        let Some(last) = self.last_scripts.get(account_hash) else {
            self.refuse_armed("Not started: no saved last script for this account.".into());
            return;
        };
        if !last.path.is_file() {
            self.refuse_armed(format!(
                "Not started: last script \"{}\" could not be found.",
                last.display_name()
            ));
            return;
        }
        match last.format {
            ScriptFormat::SkuaCs => {
                let (report, approval) = match skua::preview_cs(&last.path, &self.root) {
                    Ok(v) => v,
                    Err(e) => {
                        self.refuse_armed(format!("Not started: {e}"));
                        return;
                    }
                };
                if let Some(reason) = report.blocked_reason() {
                    self.refuse_armed(format!("Not started: {reason}"));
                    return;
                }
                self.refresh_permissions();
                let record = approval.record();
                match check_cs_with(&self.state, &record, None) {
                    CsCheck::Approved { .. } => {
                        self.start_cs(last.path, &record, true, None, false);
                    }
                    _ => {
                        if let Some(library) = self.library_to_read(&record) {
                            self.with_folder(
                                Some(library),
                                AfterRead::UnattendedStart {
                                    title: last.display_name(),
                                    path: last.path,
                                    record,
                                },
                            );
                        } else {
                            self.refuse_armed(format!(
                                "Not started: {} changed since you approved it. Open Scripts to review.",
                                last.display_name()
                            ));
                        }
                    }
                }
            }
            ScriptFormat::Gbot | ScriptFormat::Chain => {
                let raw = match grimlite_bot::script_library::read_script(&last.path) {
                    Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Err(e) => {
                        self.refuse_armed(format!("Not started: could not read {}: {e}", last.path.shown()));
                        return;
                    }
                };
                let sha256 = sha256_hex(raw.as_bytes());
                let is_chain = ScriptFormat::of_my_file(&last.path) == Some(ScriptFormat::Chain)
                    || last.path.extension().and_then(|e| e.to_str()) == Some("bqchain");
                let report = if is_chain {
                    analyze_chain_text(&raw)
                } else {
                    risk::analyze_gbot_from(&raw, &last.path)
                };
                if let Some(reason) = report.blocked_reason() {
                    self.refuse_armed(format!("Not started: {reason}"));
                    return;
                }
                self.refresh_permissions();
                if !gate::may_run(&self.state, &report.approval_key) {
                    self.refuse_armed(format!(
                        "Not started: {} changed since you approved it. Open Scripts to review.",
                        last.display_name()
                    ));
                    return;
                }
                let saved = self.local_options.get_for(&self.root, &last.path, &sha256).cloned();
                self.defaults_run = None;
                self.requests.push(ScriptsRequest::Run {
                    path: last.path,
                    raw,
                    options: saved,
                });
            }
            ScriptFormat::Lua => {
                self.refuse_armed("Not started: Lua plugins cannot be auto-started.".into());
            }
        }
    }

    /// Starts the tab's last used script (`.cs`, `.gbot`, or `.bqchain`) directly using saved
    /// options, or falls back to the loaded `.gbot` commands.
    pub(crate) fn run_last_script(&mut self) {
        self.armed = None;
        self.sync_last_script_account();
        match self.tab_last_script.clone() {
            Some(last_script::TabLastScript::File(last)) => {
                if !last.path.is_file() {
                    self.tab_last_script = None;
                    if self.bot.runner.has_commands() {
                        self.bot.start_bot();
                    } else {
                        self.status = Some((
                            false,
                            format!("Last script \"{}\" could not be found.", last.display_name()),
                        ));
                    }
                    return;
                }
                match last.format {
                    ScriptFormat::SkuaCs => self.review_cs_inner(last.title, last.path, true, false, true),
                    ScriptFormat::Gbot | ScriptFormat::Chain => {
                        let loaded = self.bot.runner.loaded_name();
                        let matches_loaded = self.bot.runner.has_commands()
                            && (loaded == last.title
                                || last
                                    .path
                                    .file_name()
                                    .is_some_and(|n| n.to_string_lossy() == loaded));
                        if matches_loaded {
                            self.bot.start_bot();
                        } else {
                            self.begin_run_direct(last.title, last.path);
                        }
                    }
                    ScriptFormat::Lua => {
                        if self.bot.runner.has_commands() {
                            self.bot.start_bot();
                        }
                    }
                }
            }
            Some(last_script::TabLastScript::LoadedGbot) | None => {
                if self.bot.runner.has_commands() {
                    self.bot.start_bot();
                }
            }
        }
    }

    fn begin_run_direct(&mut self, title: String, path: PathBuf) {
        self.armed = None;
        let raw = match grimlite_bot::script_library::read_script(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => {
                self.status = Some((false, format!("Could not read {}: {e}", path.shown())));
                return;
            }
        };
        if skua::skua_run_status(&self.bot).is_some_and(|r| r.running) {
            self.status = Some((false, "Not run: a C# script is running on this tab. Stop it first.".into()));
            return;
        }
        let sha256 = sha256_hex(raw.as_bytes());
        let is_chain = ScriptFormat::of_my_file(&path) == Some(ScriptFormat::Chain)
            || path.extension().and_then(|e| e.to_str()) == Some("bqchain");
        let report = if is_chain {
            analyze_chain_text(&raw)
        } else {
            risk::analyze_gbot_from(&raw, &path)
        };
        if let Some(reason) = report.blocked_reason() {
            self.status = Some((false, format!("Not run. {reason}")));
            return;
        }
        self.refresh_permissions();
        if !gate::may_run(&self.state, &report.approval_key) {
            self.pending = Some(PendingRun {
                title,
                action: AfterApproval::Run(path),
                raw,
                sha256,
                key: report.approval_key.clone(),
                report,
                code: None,
                trust: None,
                open_options: false,
                run_untraded: false,
            });
            return;
        }
        let saved = self.local_options.get_for(&self.root, &path, &sha256).cloned();
        self.defaults_run = None;
        self.requests.push(ScriptsRequest::Run {
            path,
            raw,
            options: saved,
        });
    }

    fn is_running_cs_script(&self, path: &std::path::Path) -> bool {
        let Some(status) = skua::skua_run_status(&self.bot).filter(|s| s.running) else {
            return false;
        };
        if let Some(running_path) = status.path.as_deref() {
            if running_path == path {
                return true;
            }
            if let (Ok(a), Ok(b)) = (std::fs::canonicalize(running_path), std::fs::canonicalize(path)) {
                return a == b;
            }
            return false;
        }
        path.file_name().is_some_and(|n| n.to_string_lossy() == status.script)
    }

    fn cs_edit_action(&self, path: &std::path::Path) -> options::EditAction {
        if !skua::cs_running(&self.bot) {
            options::EditAction::Run
        } else if self.is_running_cs_script(path) {
            options::EditAction::Restart
        } else {
            options::EditAction::None
        }
    }

    fn poll_pending_restart(&mut self, ctx: &Context) {
        let Some(waiting) = &self.pending_restart else {
            return;
        };
        if !skua::cs_running(&self.bot) {
            let Some(waiting) = self.pending_restart.take() else {
                return;
            };
            self.refresh_permissions();
            let library = self.library_to_read(&waiting.record);
            self.with_folder(
                library,
                AfterRead::Start {
                    path: waiting.path,
                    record: waiting.record,
                    permit_trade: waiting.permit_trade,
                    defaults: false,
                },
            );
            return;
        }
        if waiting.requested_at.elapsed() > CS_RESTART_TIMEOUT {
            self.pending_restart = None;
            self.status = Some((
                false,
                "Saved options, but the running script did not stop in time to restart.".into(),
            ));
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    /// The one way any page starts a script: through the review for its format.
    fn begin(&mut self, title: String, path: PathBuf, format: ScriptFormat) {
        self.farm.started = Some((title.clone(), path.clone(), format));
        self.remember_last_script(title.clone(), path.clone(), format);
        match format {
            ScriptFormat::Gbot | ScriptFormat::Chain => self.begin_run(title, path),
            ScriptFormat::SkuaCs => self.begin_run_cs(title, path),
            ScriptFormat::Lua => self.begin_plugin(title, path),
        }
    }

    /// Reads the file now, checks the exact bytes, and either runs, asks first, or refuses.
    fn begin_run(&mut self, title: String, path: PathBuf) {
        let raw = match grimlite_bot::script_library::read_script(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => {
                self.status = Some((false, format!("Could not read {}: {e}", path.shown())));
                return;
            }
        };
        self.begin_checked_text(title, path, raw, false);
    }

    fn begin_checked_text(&mut self, title: String, path: PathBuf, raw: String, maker_reviewed: bool) {
        if skua::skua_run_status(&self.bot).is_some_and(|r| r.running) {
            self.status = Some((false, "Not run: a C# script is running on this tab. Stop it first.".into()));
            return;
        }
        let sha256 = sha256_hex(raw.as_bytes());
        let is_chain = ScriptFormat::of_my_file(&path) == Some(ScriptFormat::Chain)
            || path.extension().and_then(|e| e.to_str()) == Some("bqchain");
        let report = if is_chain {
            analyze_chain_text(&raw)
        } else {
            risk::analyze_gbot_from(&raw, &path)
        };
        if let Some(reason) = report.blocked_reason() {
            self.status = Some((false, format!("Not run. {reason}")));
            return;
        }
        self.refresh_permissions();
        if !gate::may_run(&self.state, &report.approval_key) {
            self.pending = Some(PendingRun {
                title,
                action: AfterApproval::Run(path),
                raw,
                sha256,
                key: report.approval_key.clone(),
                report,
                code: None,
                trust: None,
                open_options: false,
                run_untraded: false,
            });
        } else if maker_reviewed && is_chain {
            // Maker already showed the effective settings. A saved override would
            // change the steps after review (including the one-round limit).
            self.defaults_run = None;
            self.requests.push(ScriptsRequest::Run { path, raw, options: None });
        } else {
            let format = if is_chain { ScriptFormat::Chain } else { ScriptFormat::Gbot };
            self.start_local_or_prompt_options(title, path, raw, sha256, format);
        }
    }

    fn start_local_or_prompt_options(
        &mut self,
        title: String,
        path: PathBuf,
        raw: String,
        sha256: String,
        format: ScriptFormat,
    ) {
        let saved = self.local_options.get_for(&self.root, &path, &sha256).cloned();
        match options::local_form_for(&path, format, &raw, saved.as_ref()) {
            Ok(form) if !form.options.is_empty() && !form.saved => {
                self.local_has_options_cache.get_mut().insert(path.clone(), true);
                self.options_modal = Some(options::Modal::open_local(
                    title,
                    path,
                    raw,
                    sha256,
                    form,
                    options::ModalMode::BeforeRun,
                ));
            }
            Ok(form) => {
                self.local_has_options_cache
                    .get_mut()
                    .insert(path.clone(), !form.options.is_empty());
                self.defaults_run = None;
                self.requests.push(ScriptsRequest::Run {
                    path,
                    raw,
                    options: saved,
                });
            }
            Err(e) => self.status = Some((false, e)),
        }
    }

    /// A Lua plugin runs with the app's full power: the first load of each exact file (by
    /// SHA-256) shows its source and asks first. The approval is stored with the other script
    /// approvals, which is also what lets a control client load that same file.
    fn begin_plugin(&mut self, title: String, path: PathBuf) {
        let bytes = match grimlite_bot::script_library::read_script(&path) {
            Ok(b) => b,
            Err(e) => {
                self.status = Some((false, format!("Could not read {}: {e}", path.shown())));
                return;
            }
        };
        let sha256 = sha256_hex(&bytes);
        let Ok(raw) = String::from_utf8(bytes) else {
            self.status = Some((false, format!("{} is not UTF-8 text, so it cannot be a plugin.", path.shown())));
            return;
        };
        self.refresh_permissions();
        if !self.state.needs_preview(&ScriptFormat::Lua.approval_key(&sha256)) {
            self.load_plugin(&path, &raw);
            return;
        }
        self.preview_plugin(title, raw, sha256, AfterApproval::LoadPlugin(path));
    }

    /// The same check for a file the Plugins window holds: `source` is shown, `path` is not read.
    pub(crate) fn review_plugin(&mut self, title: String, source: Vec<u8>) {
        let sha256 = sha256_hex(&source);
        let Ok(raw) = String::from_utf8(source) else { return };
        self.refresh_permissions();
        self.preview_plugin(title, raw, sha256, AfterApproval::ForPlugins);
    }

    pub(crate) fn take_plugin_answer(&mut self) -> Option<(String, Option<bool>)> {
        self.plugin_answer.take()
    }

    fn preview_plugin(&mut self, title: String, raw: String, sha256: String, action: AfterApproval) {
        let mut lines: Vec<String> = raw.lines().map(str::to_owned).collect();
        let hidden = lines.len().saturating_sub(MAX_CODE_LINES);
        if hidden > 0 {
            lines.truncate(MAX_CODE_LINES);
            // First line, so it is read before the code: the whole file runs.
            lines.insert(0, format!("-- NOT ALL SHOWN: the last {hidden} lines of this file are not shown here, and they run too."));
        }
        self.pending = Some(PendingRun {
            title,
            action,
            raw,
            key: ScriptFormat::Lua.approval_key(&sha256),
            sha256,
            report: ScriptReport::default(),
            code: Some(lines),
            trust: None,
            open_options: false,
            run_untraded: false,
        });
    }

    /// Loads the plugin from the bytes that were read and approved, held in memory: the file is
    /// not read again, so one changed after approval never runs (reloads rerun these bytes too).
    fn load_plugin(&mut self, path: &std::path::Path, source: &str) {
        match self
            .bot
            .plugins
            .load_approved_plugin(self.bot.clone(), path.to_path_buf(), source.as_bytes())
        {
            Ok(id) => self.status = Some((true, format!("Loaded plugin {id}."))),
            Err(e) => self.status = Some((false, format!("The plugin did not load: {e}"))),
        }
    }

    /// The C# version of [`Self::begin_run`]: the same first-run preview, keyed by what will
    /// actually run. The key is the SHA-256 of the file's raw bytes, or, when it includes other
    /// files, a SHA-256 over all of them; the launcher checks the same key before it starts.
    fn begin_run_cs(&mut self, title: String, path: PathBuf) {
        self.armed = None;
        self.review_cs(title, path, true);
    }

    fn review_cs(&mut self, title: String, path: PathBuf, run: bool) {
        self.review_cs_for(title, path, run, false);
    }

    fn review_cs_for(&mut self, title: String, path: PathBuf, run: bool, open_options: bool) {
        self.review_cs_inner(title, path, run, open_options, false);
    }

    fn review_cs_inner(
        &mut self,
        title: String,
        path: PathBuf,
        run: bool,
        open_options: bool,
        skip_options: bool,
    ) {
        self.armed = None;
        let (report, approval) = match skua::preview_cs(&path, &self.root) {
            Ok(v) => v,
            Err(e) => {
                self.status = Some((false, format!("Not run. {e}")));
                return;
            }
        };
        if let Some(reason) = report.blocked_reason() {
            self.status = Some((false, format!("Not run. {reason}")));
            return;
        }
        self.refresh_permissions();
        let record = approval.record();
        // The installed library is also read for the offer to trust it.
        let offered = || record.library.clone().filter(|l| Some(l) == skua::installed_library(&self.root).as_ref());
        let library = match check_cs_with(&self.state, &record, None) {
            CsCheck::Approved { .. } => None,
            _ => self.library_to_read(&record).or_else(offered),
        };
        self.with_folder(
            library,
            AfterRead::Review { title, path, report, approval, run, open_options, skip_options },
        );
    }

    /// The folder to read before starting this script: the one the owner trusted, when nothing
    /// but that trust lets the script run.
    fn library_to_read(&self, record: &CsRecord) -> Option<String> {
        if matches!(check_cs_with(&self.state, record, None), CsCheck::Approved { .. }) {
            return None;
        }
        self.state.trusted_library_of(record).map(str::to_string)
    }

    /// Carries on with `then`, at once when no folder has to be read. The last request wins.
    fn with_folder(&mut self, library: Option<String>, then: AfterRead) {
        self.folder_read = None;
        let Some(library) = library else {
            self.after_read(then, None);
            return;
        };
        let (send, done) = mpsc::channel();
        let ctx = self.last_ctx.clone();
        // A thread that could not start drops `send`, which counts as a folder that can't be read.
        let _ = std::thread::Builder::new().name("scripts-folder".into()).spawn(move || {
            let _ = send.send(LibraryRead::of(&library));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        self.folder_read = Some(FolderRead { began: Instant::now(), then, done });
        self.status = Some((true, "Checking...".into()));
    }

    pub(crate) fn poll_folder_read(&mut self) {
        let Some(waiting) = &self.folder_read else { return };
        let read = match waiting.done.try_recv() {
            Ok(read) => read,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let Some(waiting) = self.folder_read.take() else { return };
        if waiting.began.elapsed() > FOLDER_READ_MAX_AGE {
            self.status = Some((false, "Not run. Start it again.".into()));
            return;
        }
        self.status = None;
        self.after_read(waiting.then, read);
    }

    fn after_read(&mut self, then: AfterRead, read: Option<LibraryRead>) {
        let read = read.as_ref();
        match then {
            AfterRead::Review { title, path, report, approval, run, open_options, skip_options } => {
                self.show_review(title, path, report, approval, run, open_options, skip_options, read);
            }
            AfterRead::Trust { pending, answer } => self.approved(pending, answer, read),
            AfterRead::Start { path, record, permit_trade, defaults } => {
                self.start_cs(path, &record, permit_trade, read, defaults);
            }
            AfterRead::Trade { path, record, allow } => {
                self.refresh_permissions();
                if gate::asks()
                    && skua::cs_approval(&path, &self.root).is_ok_and(|current| current.key == record.key)
                    && matches!(check_cs_with(&self.state, &record, read), CsCheck::Approved { .. })
                {
                    if allow { self.state.grant_trade_cs(&record); }
                    else { self.state.revoke_trade_cs(&record); }
                    self.save_state();
                }
            }
            AfterRead::UnattendedStart { title, path, record } => {
                self.refresh_permissions();
                if matches!(check_cs_with(&self.state, &record, read), CsCheck::Approved { .. }) {
                    self.start_cs(path, &record, true, read, false);
                } else {
                    self.refuse_armed(format!(
                        "Not started: {title} changed since you approved it. Open Scripts to review."
                    ));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn show_review(
        &mut self,
        title: String,
        path: PathBuf,
        report: ScriptReport,
        approval: skua::CsApproval,
        run: bool,
        open_options: bool,
        skip_options: bool,
        read: Option<&LibraryRead>,
    ) {
        self.refresh_permissions();
        let record = approval.record();
        let mut run_untraded = false;
        let grant = self.state.cs_trade_grants.get(&record.main_sha256);
        let check = check_cs_with(&self.state, &record, read);
        // Trading ended by itself: ask before a start from this window, not after.
        let lost = matches!(check, CsCheck::Approved { trade_dropped: true, .. })
            .then(|| skua::preview_helpers(&approval, &record, &[], grant))
            .filter(|report| run && report.trades());
        let report = match check {
            CsCheck::Approved { .. } if lost.is_some() => {
                run_untraded = true;
                lost.unwrap_or(report)
            }
            CsCheck::Approved { legacy, may_trade, .. } => {
                if legacy {
                    if may_trade {
                        self.state.grant_trade_cs(&record);
                    } else {
                        self.state.approve_cs(&record);
                    }
                    if !self.save_state() { return; }
                }
                if run {
                    if skip_options {
                        self.start_cs(path, &record, true, read, false);
                    } else {
                        self.start_cs_or_prompt_options(title, path, record, true, read);
                    }
                } else if open_options {
                    self.open_cs_options_modal(title, path, record);
                } else {
                    self.options = options::Panel::default();
                }
                return;
            }
            CsCheck::HelpersChanged { helpers, .. } => skua::preview_helpers(
                &approval, &record, &helpers, grant,
            ),
            CsCheck::NeedsPreview => report,
        };
        let trust = read
            .filter(|_| !run_untraded)
            .filter(|read| skua::installed_library(&self.root).as_deref() == Some(read.library()))
            .map(|read| LibraryTrust { ticked: false, digest: read.digest().to_string() });
        self.pending = Some(PendingRun {
            title,
            action: AfterApproval::RunCs(path, record),
            raw: String::new(),
            sha256: approval.main_sha256,
            key: approval.key,
            report,
            code: None,
            trust,
            open_options,
            run_untraded,
        });
    }

    fn start_cs_or_prompt_options(
        &mut self,
        title: String,
        path: PathBuf,
        record: CsRecord,
        permit_trade: bool,
        read: Option<&LibraryRead>,
    ) {
        if cs_missing().is_some() {
            self.start_cs(path, &record, permit_trade, read, false);
            return;
        }
        if let Some(&(has_options, saved)) = self.cs_options_cache.get(&(path.clone(), record.key.clone()))
            && (!has_options || saved)
        {
            self.start_cs(path, &record, permit_trade, read, false);
            return;
        }
        let ctx = self.last_ctx.clone().unwrap_or_default();
        self.options_modal = Some(options::Modal::start_cs(
            &ctx,
            &self.bot,
            title,
            path,
            record,
            permit_trade,
            options::ModalMode::BeforeRun,
        ));
    }

    fn open_cs_options_modal(&mut self, title: String, path: PathBuf, record: CsRecord) {
        if let Some(msg) = cs_missing() {
            self.status = Some((false, msg));
            return;
        }
        let ctx = self.last_ctx.clone().unwrap_or_default();
        let action = self.cs_edit_action(&path);
        self.options_modal = Some(options::Modal::start_cs(
            &ctx,
            &self.bot,
            title,
            path,
            record,
            true,
            options::ModalMode::Edit(action),
        ));
    }

    fn show_options_modal(&mut self, ctx: &Context) {
        let updated_mode = match self.options_modal.as_ref() {
            Some(modal) if matches!(modal.mode, options::ModalMode::Edit(_)) => {
                let new_action = match &modal.target {
                    options::ModalTarget::Cs { path, .. } => self.cs_edit_action(path),
                    options::ModalTarget::Local { .. } => {
                        if !skua::cs_running(&self.bot) {
                            options::EditAction::Run
                        } else {
                            options::EditAction::None
                        }
                    }
                };
                Some(options::ModalMode::Edit(new_action))
            }
            Some(_) => None,
            None => return,
        };
        let Some(ref mut modal) = self.options_modal else {
            return;
        };
        if let Some(m) = updated_mode {
            modal.mode = m;
        }
        let mode = modal.mode;
        let outcome = modal.show(
            ctx,
            &self.bot,
            &self.root,
            &mut self.local_options,
            &self.local_options_path,
        );
        self.on_modal_outcome(outcome, mode);
    }

    fn on_modal_outcome(&mut self, outcome: options::ModalOutcome, mode: options::ModalMode) {
        match outcome {
            options::ModalOutcome::Open => {}
            options::ModalOutcome::Close => {
                self.options_modal = None;
                if mode == options::ModalMode::BeforeRun {
                    self.status = Some((true, "Run cancelled.".into()));
                }
            }
            options::ModalOutcome::Error(e) => {
                self.options_modal = None;
                self.status = Some((false, e));
            }
            options::ModalOutcome::RunCs {
                path,
                record,
                permit_trade,
                saved_now,
                has_options,
            } => {
                self.options_modal = None;
                self.cs_options_cache
                    .insert((path.clone(), record.key.clone()), (has_options, saved_now || !has_options));
                self.options.clear_form();
                // The folder may have changed while the options were open.
                self.refresh_permissions();
                let library = self.library_to_read(&record);
                // Not saved now, with options to save: Run with defaults.
                let defaults = !saved_now && has_options;
                self.with_folder(library, AfterRead::Start { path, record, permit_trade, defaults });
            }
            options::ModalOutcome::RestartCs {
                path,
                record,
                permit_trade,
                has_options,
            } => {
                self.options_modal = None;
                self.cs_options_cache
                    .insert((path.clone(), record.key.clone()), (has_options, true));
                self.options.clear_form();
                let stopped = skua::stop_skua_script(&self.bot, "Restarting with saved options");
                if stopped {
                    self.status = Some((true, "Restarting script with saved options...".into()));
                    self.pending_restart = Some(PendingCsRestart {
                        path,
                        record,
                        permit_trade,
                        requested_at: Instant::now(),
                    });
                } else {
                    self.refresh_permissions();
                    let library = self.library_to_read(&record);
                    self.with_folder(library, AfterRead::Start { path, record, permit_trade, defaults: false });
                }
            }
            options::ModalOutcome::SavedCs {
                path,
                key,
                has_options,
            } => {
                self.cs_options_cache.insert((path, key), (has_options, true));
                self.options.clear_form();
            }
            options::ModalOutcome::RunLocal { path, raw, options } => {
                self.options_modal = None;
                self.local_detail = None;
                // No options from the window: Run with defaults.
                self.defaults_run = options.is_none().then(|| path.clone());
                self.requests.push(ScriptsRequest::Run { path, raw, options });
            }
            options::ModalOutcome::SavedLocal => {
                self.local_detail = None;
            }
        }
    }

    /// Saves the owner's answer. `trust` is the script's folder as it is now, and its digest when
    /// they were asked to trust it; if the folder changed since, nothing is saved.
    fn confirm_cs(&mut self, record: &CsRecord, trade: Option<bool>, trust: Option<(Option<&LibraryRead>, &str)>) -> bool {
        // Another tab may have granted or revoked trading while this preview was open.
        self.refresh_permissions();
        if let Some((now, asked)) = trust
            && !now.is_some_and(|now| self.state.trust_library(now, asked)) {
                self.status = Some((false, "Not run. A script in the library changed while you were being asked. Start it again to review it.".into()));
                return false;
            }
        if trade == Some(true) {
            self.state.grant_trade_cs(record);
        } else {
            self.state.approve_cs(record);
            if trade == Some(false) { self.state.revoke_trade_cs(record); }
        }
        self.save_state()
    }

    fn start_cs(&mut self, path: PathBuf, record: &CsRecord, permit_trade: bool, read: Option<&LibraryRead>, defaults: bool) {
        self.refresh_permissions();
        let Some(start) = self.cs_start(path.clone(), record, permit_trade, read) else {
            self.status = Some((false, "Approval changed. Review this script again.".into()));
            return;
        };
        self.defaults_run = defaults.then(|| path.clone());
        let title = self
            .tab_last_script
            .as_ref()
            .and_then(|last| match last {
                last_script::TabLastScript::File(f) if f.path == path => Some(f.title.clone()),
                _ => None,
            })
            .unwrap_or_else(|| {
                path.file_stem()
                    .or_else(|| path.file_name())
                    .map_or_else(|| path.shown().to_string(), |s| s.to_string_lossy().into_owned())
            });
        self.remember_last_script(title, path, ScriptFormat::SkuaCs);
        self.status = Some(match skua::start_skua_script(&self.bot, &start) {
            Ok(msg) => (true, msg),
            Err(e) => (false, e),
        });
    }

    fn cs_start(
        &self,
        path: PathBuf,
        record: &CsRecord,
        permit_trade: bool,
        read: Option<&LibraryRead>,
    ) -> Option<skua::SkuaStart> {
        let CsCheck::Approved { may_trade, .. } = check_cs_with(&self.state, record, read) else { return None };
        let relogin = self.relogin_for.contains(&path);
        Some(skua::SkuaStart { path, may_trade: may_trade && permit_trade, sha256: record.key.clone(), relogin, hold_back: grimlite_bot::control::permit::Rights::NONE, rest_below: None })
    }

    /// The first-run preview with a confirm.
    fn show_pending(&mut self, ctx: &Context) {
        let Some(p) = &self.pending else {
            return;
        };
        let mut approve = false;
        let mut approve_only = false;
        let mut allow_trading = false;
        let plugin = matches!(p.action, AfterApproval::LoadPlugin(_) | AfterApproval::ForPlugins);
        let skua = matches!(p.action, AfterApproval::RunCs(..));
        let mut cancel = false;
        let trades = p.report.trades();
        let run_untraded = p.run_untraded;
        let mut trust = p.trust.clone();
        egui::Window::new("Check before running")
            .id(egui::Id::new("scripts_run_preview"))
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .frame(theme::window_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(520.0);
                cancel |= theme::consume_esc_if_focused(ui);
                theme::window_header(ui, "Check before running", None, None, None);
                egui::Frame::NONE
                    .inner_margin(crate::theme::Pad::CARD)
                    .show(ui, |ui| {
                        // Never let a long title, trade list or risk report push
                        // the permission choices out of reach on a small screen.
                        let reserved = if trades || skua { 204.0 } else { 168.0 } + if trust.is_some() { 60.0 } else { 0.0 };
                        let body_height = (ctx.content_rect().height() - reserved).clamp(128.0, 420.0);
                        ui.set_width(520.0);
                        ScrollArea::vertical()
                            .id_salt(("script_review_body", &p.sha256))
                            .max_height(body_height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(&p.title).strong().color(theme::Palette::TEXT_TITLE));
                                ui.label(
                                    RichText::new("Review what changed before you approve it.")
                                        .small()
                                        .color(theme::Palette::TEXT_MUTED),
                                );
                                ui.add_space(crate::theme::Space::SM);
                                let report_height = (body_height - 58.0).clamp(80.0, 320.0);
                                ui.allocate_ui(egui::vec2(ui.available_width(), report_height), |ui| match &p.code {
                                    Some(lines) => {
                                        ui.label(
                                            RichText::new("A plugin runs with the app's full power: it can read the game, send to the server and save files. Approve only code you trust.")
                                                .small()
                                                .color(theme::Palette::WARNING),
                                        );
                                        code_view(ui, lines);
                                    }
                                    None => show_report(ui, &p.report, "scripts_preview"),
                                });
                            });
                        ui.add_space(crate::theme::Space::SM);
                        ui.label(
                            RichText::new(format!("SHA-256 {}", p.sha256))
                                .small()
                                .monospace()
                                .color(theme::Palette::TEXT_MUTED),
                        );
                        let warning = match (skua, trades) {
                            (true, true) => Some(concat!(
                                "Approve and run lets this exact file do the shop, buy, sell and bank steps listed above. ",
                                "Any script may also send raw game messages, which can buy, sell or move items."
                            )),
                            (true, false) => Some("Any script may also send raw game messages, which can buy, sell or move items."),
                            (false, true) => Some("Approve and run lets this exact file do the shop, buy, sell and bank steps listed above. Any script may also send raw game messages, which can do the same."),
                            (false, false) => None,
                        };
                        if let Some(warning) = warning {
                            ui.add_space(crate::theme::Space::XS);
                            ui.label(
                                RichText::new(warning)
                                    .small()
                                    .color(theme::Palette::WARNING),
                            );
                        }
                        if let Some(trust) = &mut trust {
                            ui.add_space(crate::theme::Space::XS);
                            ui.checkbox(&mut trust.ticked, TRUST_LABEL);
                            ui.label(
                                RichText::new("The scripts there now can then act on your game account without a prompt. If any C# script in that folder is added, changed or removed, even by you, this turns off and they ask again. Trading still needs its own yes for each script.")
                                    .small()
                                    .color(theme::Palette::TEXT_MUTED),
                            );
                        }
                        ui.add_space(crate::theme::Space::SM);
                        ui.horizontal_wrapped(|ui| {
                            if skua && ui.button("Approve only").on_hover_text("Review options before running").clicked() {
                                approve = true;
                                approve_only = true;
                            }
                            if plugin {
                                if theme::primary_button(ui, "Approve and load", [130.0, crate::theme::Space::CONTROL_H_COMPACT]).clicked() {
                                    approve = true;
                                }
                                if ui
                                    .add_sized([110.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Approve only"))
                                    .on_hover_text("Approve this exact file without loading it now, so a control client may load it")
                                    .clicked()
                                {
                                    approve = true;
                                    approve_only = true;
                                }
                            } else if theme::primary_button(ui, "Approve and run", [130.0, crate::theme::Space::CONTROL_H_COMPACT]).clicked() {
                                approve = true;
                                // The dialog listed every buy, sell and bank step: approving the
                                // run approves them too.
                                allow_trading = trades;
                            }
                            if run_untraded && ui.button("Run without trading").clicked() {
                                approve = true;
                            }
                            if ui.add_sized([80.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Cancel")).clicked() {
                                cancel = true;
                            }
                        });
                    });
            });
        if let Some(p) = &mut self.pending {
            p.trust = trust;
        }
        if approve {
            if let Some(pending) = self.pending.take() {
                let answer = Answer { approve_only, allow_trading };
                match &pending.action {
                    AfterApproval::RunCs(_, record) if pending.trust.as_ref().is_some_and(|t| t.ticked) => {
                        let library = record.library.clone();
                        self.with_folder(library, AfterRead::Trust { pending, answer });
                    }
                    _ => self.approved(pending, answer, None),
                }
            }
        } else if cancel {
            if let Some(PendingRun { action: AfterApproval::ForPlugins, sha256, .. }) = self.pending.take() {
                self.plugin_answer = Some((sha256, None));
            }
            self.status = Some((true, "Run cancelled.".into()));
        }
    }

    /// Saves the owner's yes and carries on. `read` is the script's folder, read after they
    /// ticked the box to trust it.
    fn approved(&mut self, p: PendingRun, answer: Answer, read: Option<&LibraryRead>) {
        let Answer { approve_only, allow_trading } = answer;
        let trade = (p.report.trades() && !approve_only).then_some(allow_trading);
        if let AfterApproval::RunCs(_, record) = &p.action {
            let trust = p.trust.as_ref().filter(|t| t.ticked).map(|t| (read, t.digest.as_str()));
            if !self.confirm_cs(record, trade, trust) { return; }
        } else {
            if allow_trading { self.state.grant_trade(&p.key); }
            else { self.state.approve(&p.key); }
            if !self.save_state() { return; }
        }
        match p.action {
            AfterApproval::Run(path) => {
                let is_chain = ScriptFormat::of_my_file(&path) == Some(ScriptFormat::Chain)
                    || path.extension().and_then(|e| e.to_str()) == Some("bqchain");
                let format = if is_chain { ScriptFormat::Chain } else { ScriptFormat::Gbot };
                if p.open_options {
                    self.open_local_options(p.title, path, format);
                } else {
                    self.start_local_or_prompt_options(p.title, path, p.raw, p.sha256, format);
                }
            }
            AfterApproval::RunCs(path, record) => {
                self.options = options::Panel::default();
                if p.open_options {
                    self.open_cs_options_modal(p.title, path, record);
                } else if approve_only {
                    self.status = Some((true, "Approved. Open Options to check the settings before running.".into()));
                } else {
                    self.start_cs_or_prompt_options(p.title, path, record, trade != Some(false), read);
                }
            }
            AfterApproval::StartLoaded => match self.bot.try_start_bot() {
                Ok(()) => self.status = Some((true, format!("Running {}.", p.title))),
                Err(e) => self.status = Some((false, e)),
            },
            AfterApproval::LoadPlugin(_) if approve_only => {
                self.status = Some((true, format!("Approved {}. It loads without asking until the file changes.", p.title)));
            }
            AfterApproval::LoadPlugin(path) => self.load_plugin(&path, &p.raw),
            AfterApproval::ForPlugins => self.plugin_answer = Some((p.sha256, Some(!approve_only))),
        }
    }
}

fn loading(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label("Loading the script library...");
    });
}

const RELOGIN_LABEL: &str = "Log in again and start over after a disconnect or when stuck";

/// Why C# scripts can't run here, or `None` when they can. A system they are off on says so,
/// not which parts to install.
fn cs_missing() -> Option<String> {
    // The launcher (and its CS_OFF) is built only where C# helpers can be started.
    #[cfg(all(unix, not(target_os = "android")))]
    let off = grimlite_bot::control::launcher::CS_OFF;
    #[cfg(not(all(unix, not(target_os = "android"))))]
    let off = Some("C# scripts require macOS or x86-64 Linux.");
    off.map(Into::into).or_else(skua::skua_runner_missing)
}

/// What the owner clicked on the C# run card.
#[derive(Clone, Copy)]
enum RunClick {
    OpenLog,
    Stop,
}

/// A run's time in words: "12 s", "4 min 12 s", "1 h 02 min".
fn run_time(elapsed: std::time::Duration) -> String {
    let s = elapsed.as_secs();
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s / 60 % 60),
    }
}

/// The tab's C# run: the script, its state and time, why it ended, and while it runs its last
/// lines.
/// What the box of `path` shows, and whether it can be clicked. A running file shows its run's
/// own state; any other file shows what was last ticked for it.
fn relogin_box(ticked: &HashSet<PathBuf>, path: &std::path::Path, running: Option<&skua::SkuaRelogin>) -> (bool, bool) {
    match running.filter(|r| r.path == path) {
        Some(r) => (r.on, r.open),
        None => (ticked.contains(path), true),
    }
}

fn set_relogin_box(ticked: &mut HashSet<PathBuf>, path: &std::path::Path, on: bool) {
    if on {
        ticked.insert(path.to_path_buf());
    } else {
        ticked.remove(path);
    }
}

fn show_cs_run(ui: &mut Ui, run: &skua::SkuaRunStatus, report: Option<&skua::SkuaRunReport>) -> Option<RunClick> {
    const SHOWN: usize = 3;
    let mut click = None;
    egui::Frame::new()
        .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::TEXT_MUTED))
        .corner_radius(crate::theme::Radius::SMALL)
        .inner_margin(crate::theme::Pad::ROW)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (state, color) = match report.map(|r| r.state) {
                Some(skua::SkuaRunState::Compiling) => ("Compiling", theme::Palette::WARNING),
                Some(skua::SkuaRunState::Running) => ("Running", theme::Palette::SUCCESS),
                Some(skua::SkuaRunState::LoggingInAgain) => ("Logging in again", theme::Palette::WARNING),
                Some(skua::SkuaRunState::StartingAgain(_)) => ("Starting again", theme::Palette::WARNING),
                Some(skua::SkuaRunState::Stopped) => ("Stopped", theme::Palette::TEXT_MUTED),
                Some(skua::SkuaRunState::Finished) => ("Finished", theme::Palette::SUCCESS),
                Some(skua::SkuaRunState::Failed) => ("Failed", theme::Palette::DANGER),
                _ if run.running => ("Running", theme::Palette::SUCCESS),
                _ => ("Ended", theme::Palette::TEXT_MUTED),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(&run.script).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(r) = report {
                        let time = run_time(r.elapsed);
                        let time = if run.running { time } else { format!("ran {time}") };
                        ui.label(RichText::new(time).small().color(theme::Palette::TEXT_MUTED));
                    }
                    let state = match report.map(|r| r.state) {
                        Some(skua::SkuaRunState::StartingAgain(n)) => {
                            format!("{state} {n} of {}", grimlite_bot::progress::RECOVERIES_PER_RUN)
                        }
                        _ => state.to_string(),
                    };
                    ui.label(RichText::new(state).small().strong().color(color));
                });
            });
            if let Some(why) = report.and_then(|r| r.reason.as_deref()) {
                ui.label(RichText::new(why).small());
            }
            if run.running {
                let skip = run.lines.len().saturating_sub(SHOWN);
                for line in &run.lines[skip..] {
                    ui.label(RichText::new(line).small().monospace());
                }
            }
            ui.horizontal(|ui| {
                let size = |w| [w, crate::theme::Space::CONTROL_H_COMPACT];
                if theme::secondary_button(ui, "Open log", size(100.0)).clicked() {
                    click = Some(RunClick::OpenLog);
                }
                if run.running && theme::secondary_button(ui, "Stop", size(70.0)).clicked() {
                    click = Some(RunClick::Stop);
                }
            });
        });
    if run.running {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
    click
}

/// The log lines holding `query`, ignoring case. An empty query keeps them all.
fn matching_lines<'a>(lines: &'a [String], query: &str) -> Vec<&'a str> {
    let query = query.to_lowercase();
    lines.iter().filter(|l| l.to_lowercase().contains(&query)).map(String::as_str).collect()
}

fn dedup<'a>(items: &[&'a str]) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for i in items {
        if !out.contains(i) {
            out.push(i);
        }
    }
    out
}

fn level_color(level: RiskLevel) -> Color32 {
    match level {
        RiskLevel::Low => theme::Palette::TEXT_MUTED,
        RiskLevel::Medium => theme::Palette::WARNING,
        RiskLevel::High | RiskLevel::Blocked => theme::Palette::DANGER,
    }
}

/// Wrap short previews in full. Large lists keep bounded rendering and expose
/// the entire step on hover instead of laying out thousands of steps per frame.
pub(crate) fn show_report(ui: &mut Ui, report: &ScriptReport, id: &str) {
    let compact_trades = !report.trades.is_empty() && ui.available_height() < 360.0;
    if let Some(reason) = report.blocked_reason() {
        egui::Frame::new()
            .fill(theme::Palette::DANGER_BG)
            .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::DANGER_BORDER))
            .corner_radius(crate::theme::Radius::SMALL)
            .inner_margin(crate::theme::Pad::ROW)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("Blocked. {reason}")).color(theme::Palette::DANGER));
            });
        ui.add_space(crate::theme::Space::SM);
    }
    if report.parse_error.is_some() {
        return;
    }
    let cannot_run: Vec<String> = report
        .unsupported
        .iter()
        .filter(|(name, _)| risk::skipped_on_purpose(name).is_none())
        .map(|(name, n)| if *n == 1 { name.clone() } else { format!("{name} ({n} steps)") })
        .collect();
    if !cannot_run.is_empty() {
        ui.label(
            RichText::new(format!(
                "Has steps BeastQuest cannot run, which are skipped: {}. The script may not work as written.",
                cannot_run.join(", ")
            ))
            .small()
            .color(theme::Palette::WARNING),
        );
        ui.add_space(crate::theme::Space::XS);
    }
    if !report.trades.is_empty() {
        ui.label(
            RichText::new(format!("What this will buy, sell or move ({})", report.trades.len()))
                .strong()
                .color(theme::Palette::TEXT_TITLE),
        );
        ScrollArea::vertical()
            .id_salt((id, "trades"))
            .max_height(if compact_trades { 62.0 } else { 90.0 })
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for t in &report.trades {
                    ui.label(RichText::new(t.line()).small());
                }
            });
        ui.add_space(crate::theme::Space::XS);
    }
    if report.flags.is_empty() && report.trades.is_empty() {
        ui.label(
            RichText::new("No risk flags: no raw game messages, shop loads, buying, selling or bank moves.")
                .small()
                .color(theme::Palette::SUCCESS),
        );
    } else if !report.flags.is_empty() {
        ui.label(
            RichText::new(format!("Risk flags ({})", report.flags.len()))
                .strong()
                .color(theme::Palette::TEXT_TITLE),
        );
        ScrollArea::vertical()
            .id_salt((id, "flags"))
            .max_height(if compact_trades { 72.0 } else { 130.0 })
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for f in &report.flags {
                    let step = f.step.map(|s| format!("Step {s}: ")).unwrap_or_default();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(f.level.label())
                                .small()
                                .strong()
                                .color(level_color(f.level)),
                        );
                        ui.label(RichText::new(format!("{step}{}", f.reason)).small());
                    });
                }
            });
    }
    ui.add_space(crate::theme::Space::SM);
    ui.label(
        RichText::new(format!("Steps ({})", report.steps.len()))
            .strong()
            .color(theme::Palette::TEXT_TITLE),
    );
    let steps = ScrollArea::vertical()
        .id_salt((id, "steps"))
        .auto_shrink([false, false]);
    if report.steps.len() <= 64 && report.steps.iter().map(String::len).sum::<usize>() <= 24 * 1024 {
        steps.show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, line) in report.steps.iter().enumerate() {
                ui.add(egui::Label::new(RichText::new(format!("{}.  {line}", i + 1)).small()).wrap());
            }
        });
    } else {
        steps.show_rows(ui, STEP_ROW_H, report.steps.len(), |ui, range| {
            for i in range {
                let line = format!("{}.  {}", i + 1, report.steps[i]);
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), STEP_ROW_H),
                    egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&line).small()).truncate());
                    });
            }
        });
    }
}

/// Read-only source view: left-aligned monospace text with line numbers in a fixed gutter.
/// Draws only the visible lines.
fn code_view(ui: &mut Ui, lines: &[String]) {
    let font = egui::FontId::monospace(crate::theme::Type::MONO);
    let char_w = ui.ctx().fonts_mut(|f| f.glyph_width(&font, '0')).max(1.0);
    let digits = lines.len().max(1).to_string().len().max(3);
    let gutter_w = char_w * digits as f32 + 10.0;
    let longest = lines.iter().map(|l| expand_tabs(l).chars().count()).max().unwrap_or(0);
    let content_w = gutter_w + 8.0 + char_w * longest as f32 + 8.0;
    egui::Frame::new()
        .fill(theme::Palette::BG_INPUT)
        .corner_radius(crate::theme::Radius::SMALL)
        .inner_margin(crate::theme::Pad::MENU)
        .show(ui, |ui| {
            ScrollArea::both()
                .id_salt("scripts_code")
                .auto_shrink([false, false])
                .show_rows(ui, STEP_ROW_H, lines.len(), |ui, range| {
                    for i in range {
                        let width = content_w.max(ui.available_width());
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, STEP_ROW_H), Sense::hover());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        let painter = ui.painter();
                        let y = rect.center().y;
                        painter.text(
                            egui::pos2(rect.left() + gutter_w, y),
                            egui::Align2::RIGHT_CENTER,
                            (i + 1).to_string(),
                            font.clone(),
                            theme::Palette::TEXT_MUTED,
                        );
                        painter.vline(
                            rect.left() + gutter_w + 4.0,
                            rect.y_range(),
                            egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE),
                        );
                        painter.text(
                            egui::pos2(rect.left() + gutter_w + 10.0, y),
                            egui::Align2::LEFT_CENTER,
                            expand_tabs(&lines[i]),
                            font.clone(),
                            theme::Palette::TEXT_PRIMARY,
                        );
                    }
                });
        });
}

/// Tabs as four spaces, so columns line up in the code view.
fn expand_tabs(line: &str) -> std::borrow::Cow<'_, str> {
    if line.contains('\t') {
        std::borrow::Cow::Owned(line.replace('\t', "    "))
    } else {
        std::borrow::Cow::Borrowed(line)
    }
}

// Each argument is a separate input; a struct would only rename them.
#[allow(clippy::too_many_arguments)]
fn show_local_detail_options(
    ui: &mut Ui,
    path: &PathBuf,
    format: ScriptFormat,
    local_detail: &mut Option<LocalDetail>,
    local_options: &mut options::SavedOptionsStore,
    status: &mut Option<(bool, String)>,
    root: &std::path::Path,
    local_options_path: &std::path::Path,
) {
    if local_detail.as_ref().is_some_and(|d| &d.path != path) {
        *local_detail = None;
    }
    if local_detail.is_none() {
        if options::local_has_options(path, format) && ui.button("Options").clicked() {
            match open_local_detail(path, format, local_options, root) {
                Ok(detail) => *local_detail = Some(detail),
                Err(e) => *status = Some((false, e)),
            }
        }
        return;
    }
    // The options window (or another tab) may have picked another profile. A form with no edits
    // follows it; one with edits keeps them for the profile they were made in.
    let in_use = local_detail
        .as_ref()
        .map(|d| local_options.active_profile(&d.target))
        .unwrap_or_default();
    if let Some(d) = local_detail.as_ref()
        && d.profile != in_use
        && options::changes(&d.form) == local_options.profile_values(&d.target, &d.profile).unwrap_or_default()
    {
        *local_detail = open_local_detail(path, d.format, local_options, root).ok();
    }
    let Some(d) = local_detail.as_mut() else { return };
    if d.form.options.is_empty() {
        ui.label("This script has no saved settings to edit.");
        return;
    }
    ui.strong("Options");
    if d.profile != in_use {
        ui.label(format!("Editing the {} profile; {in_use} is in use.", d.profile));
    } else if !options::is_default(&d.profile) {
        ui.label(format!("Profile: {}", d.profile));
    }
    let mut saved_clicked = false;
    ui.push_id(("local_detail", d.path.as_path()), |ui| {
        saved_clicked = options::draw_form(ui, &mut d.form, false, d.msg.as_ref());
    });
    if saved_clicked {
        let vals = options::changes(&d.form);
        match local_options.set_profile_values(&d.target, &d.profile, vals, local_options_path) {
            Ok(()) => {
                d.form.saved = true;
                d.msg = Some(Ok("Options saved.".into()));
            }
            Err(e) => d.msg = Some(Err(e)),
        }
    }
}

/// The Details options form for the script at `path`, holding the profile in use.
fn open_local_detail(
    path: &PathBuf,
    format: ScriptFormat,
    local_options: &options::SavedOptionsStore,
    root: &std::path::Path,
) -> Result<LocalDetail, String> {
    let raw = grimlite_bot::script_library::read_script_text(path).map_err(|e| e.to_string())?;
    let target = options::ProfileTarget::local(root, path, &sha256_hex(raw.as_bytes()));
    let profile = local_options.active_profile(&target);
    let saved = local_options.profile_values(&target, &profile);
    let form = options::local_form_for(path, format, &raw, saved.as_ref())?;
    Ok(LocalDetail { path: path.clone(), format, target, profile, form, msg: None })
}

/// The check for a loaded script. A quest chain is read as a chain, not as `.gbot` text.
fn review_report(raw: &str, path: Option<&std::path::Path>) -> risk::ScriptReport {
    match path {
        Some(p) if ScriptFormat::of_my_file(p) == Some(ScriptFormat::Chain) => {
            analyze_chain_text(raw)
        }
        Some(p) => risk::analyze_gbot_from(raw, p),
        None => risk::analyze_gbot_text(raw),
    }
}

/// Whether a run of `path` that started with its defaults is the one going now.
fn defaults_running(defaults_run: Option<&std::path::Path>, path: &std::path::Path, running: bool) -> bool {
    running && defaults_run == Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A defaults run hides the profile label while it runs; the next run of any kind, or the
    /// run ending, brings it back.
    #[test]
    fn a_defaults_run_is_remembered_until_the_next_run_starts() {
        let dir = temp_dir("defaults-run");
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        let path = dir.join("Bot.gbot");
        let raw = r#"{"Author":"t","Commands":{"$values":[]},"BotDelay":1000}"#.to_owned();
        let run = |options| options::ModalOutcome::RunLocal { path: path.clone(), raw: raw.clone(), options };
        w.on_modal_outcome(run(None), options::ModalMode::BeforeRun);
        assert_eq!(w.defaults_run.as_deref(), Some(path.as_path()));
        assert!(defaults_running(w.defaults_run.as_deref(), &path, true), "hidden while it runs");
        assert!(!defaults_running(w.defaults_run.as_deref(), &path, false), "back once it ends");
        assert!(!defaults_running(w.defaults_run.as_deref(), &dir.join("Other.gbot"), true), "only that file");
        assert!(!w.running_with_defaults(&path), "nothing runs in this test");
        // Save and run (or any run with options) is a normal run.
        w.on_modal_outcome(run(Some(skua::OptionValues::new())), options::ModalMode::BeforeRun);
        assert_eq!(w.defaults_run, None);
        // A direct Run (here of a file with nothing to set) is one too.
        w.on_modal_outcome(run(None), options::ModalMode::BeforeRun);
        let plain = r#"{"Author":"t","Commands":{"$values":[]}}"#.to_owned();
        w.start_local_or_prompt_options("Bot".into(), path.clone(), plain, "0".repeat(64), ScriptFormat::Gbot);
        assert!(w.options_modal.is_none(), "it ran without asking");
        assert_eq!(w.defaults_run, None);
        assert_eq!(w.take_requests().len(), 4, "every one of them ran");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_chain_waiting_for_approval_is_checked_as_a_chain() {
        let chain = r#"{"format":"beastquest-chain","version":2,"name":"Potions",
            "steps":[{"map":"battleon","action":{"kind":"buy","shop":5,"item":"Potion","price":100}}]}"#;
        let report = review_report(chain, Some(std::path::Path::new("potions.bqchain")));
        assert_eq!(report.blocked_reason(), None);
        assert!(
            report.trades.iter().any(|t| t.what.contains("Potion")),
            "{:?}",
            report.trades
        );
    }

    /// Waits for the folder read, then carries on the way the window's next frame would.
    fn settle(w: &mut ScriptsWindow) {
        let began = Instant::now();
        while w.folder_read.is_some() {
            assert!(began.elapsed() < Duration::from_secs(5), "the folder read never finished");
            std::thread::sleep(Duration::from_millis(1));
            w.poll_folder_read();
        }
    }

    fn run_cs(w: &mut ScriptsWindow, title: &str, path: PathBuf) {
        w.begin_run_cs(title.into(), path);
        settle(w);
    }

    fn frame(ctx: &Context, w: &mut ScriptsWindow) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut frame = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            w.show(&ctx);
        });
        // This input-only harness has no GPU renderer to consume the output.
        frame.textures_delta.clear();
    }

    fn wait_loaded(ctx: &Context, w: &mut ScriptsWindow) {
        let start = Instant::now();
        while !matches!(w.load, LoadState::Ready(_) | LoadState::Failed(..)) {
            assert!(start.elapsed() < Duration::from_secs(20), "library load timed out");
            frame(ctx, w);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn gbot(cmds: &str) -> String {
        format!(r#"{{"Author":"t","Commands":{{"$values":[{cmds}]}}}}"#)
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bq-scripts-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovery_preferences_in_an_older_tab_never_restore_revoked_grants() {
        let dir = temp_dir("discovery-state");
        let path = dir.join("state.json");
        let old = "a".repeat(64);
        let new = "b".repeat(64);
        let mut initial = ScriptsState::new_empty();
        initial.grant_trade(&old);
        initial.save(&path).unwrap();
        let mut a = ScriptsWindow::with_paths(Bot::new(), dir.clone(), path.clone());
        let mut b = ScriptsWindow::with_paths(Bot::new(), dir.clone(), path.clone());
        a.state.revoke_trade(&old);
        a.state.grant_trade(&new);
        a.state.toggle_favorite("first");
        a.state.preferred_creators.insert("Nova".into());
        a.save_state();
        b.state.preferred_sources.insert("Second".into());
        b.save_state();
        let stored = ScriptsState::load(&path).unwrap();
        assert!(!stored.may_trade(&old) && stored.may_trade(&new));
        assert!(stored.is_favorite("first") && stored.preferred_creators.contains("Nova"));
        assert!(stored.preferred_sources.contains("Second"));
        assert_eq!(b.state, stored);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A three-script library on disk: a clean bot, one that opens blocked shop 399, and a
    /// Skua C# script.
    fn fixture_library(dir: &std::path::Path) {
        let clean = gbot(r#"{"$type":"Grimoire.Botting.Commands.Map.CmdJoin, Grimoire","Map":"battleon","Cell":"Enter","Pad":"Spawn"}"#);
        let blocked = gbot(r#"{"$type":"Grimoire.Botting.Commands.Item.CmdLoad, Grimoire","ShopId":399}"#);
        let cs = "/*\nname: Test Skua\ntags: gold\n*/\npublic class T {}\n";
        std::fs::create_dir_all(dir.join("gbot/r")).unwrap();
        std::fs::create_dir_all(dir.join("skua-cs/r")).unwrap();
        std::fs::write(dir.join("gbot/r/Clean.gbot"), &clean).unwrap();
        std::fs::write(dir.join("gbot/r/Blocked.gbot"), &blocked).unwrap();
        std::fs::write(dir.join("skua-cs/r/T.cs"), cs).unwrap();
        std::fs::write(dir.join("skua-cs/r/CoreBots.cs"), "public class CoreBots {}\n").unwrap();
        let entry = |id: &str, title: &str, fmt: &str, path: &str, body: &[u8]| {
            format!(
                r#"{{"id":"{id}","title":"{title}","format":"{fmt}","category":"Other","path":"{path}","original_path":"{path}","sha256":"{}","runnable":{}}}"#,
                sha256_hex(body),
                fmt == "gbot"
            )
        };
        let index = format!(
            r#"{{"version":1,"entries":[{},{},{}]}}"#,
            entry("gbot:clean", "Clean", "gbot", "gbot/r/Clean.gbot", clean.as_bytes()),
            entry("gbot:blocked", "Blocked", "gbot", "gbot/r/Blocked.gbot", blocked.as_bytes()),
            entry("skua-cs:t", "Test Skua", "skua-cs", "skua-cs/r/T.cs", cs.as_bytes()),
        );
        std::fs::write(dir.join("index.json"), index).unwrap();
    }

    fn index_of(w: &ScriptsWindow, title: &str) -> usize {
        let LoadState::Ready(lib) = &w.load else {
            panic!("library not loaded");
        };
        lib.entries
            .iter()
            .position(|e| e.entry.title == title)
            .unwrap()
    }

    /// Asks on `bot` from another thread, as a running script's `ui.message_box` does.
    fn ask_in_background(
        bot: &Arc<Bot>,
        text: &str,
        buttons: grimlite_bot::control::prompt::Buttons,
    ) -> std::thread::JoinHandle<grimlite_bot::control::prompt::Answer> {
        use grimlite_bot::control::prompt;
        let (bot, text) = (bot.clone(), text.to_string());
        std::thread::spawn(move || {
            let run = std::sync::atomic::AtomicBool::new(true);
            prompt::ask(&bot, text, buttons, Duration::from_secs(30), &run).unwrap()
        })
    }

    /// Every text one frame of the window draws.
    fn texts_drawn(ctx: &Context, w: &mut ScriptsWindow) -> Vec<String> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            w.show(&ctx);
        });
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect()
    }

    fn wait_pending(bot: &Bot) -> grimlite_bot::control::prompt::Pending {
        let t0 = Instant::now();
        loop {
            if let Some(p) = grimlite_bot::control::prompt::pending(bot) {
                return p;
            }
            assert!(t0.elapsed() < Duration::from_secs(5), "no question arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_script_message_shows_with_the_launchers_name_and_its_own_buttons() {
        use grimlite_bot::control::prompt::{Button, Buttons};
        let bot = Bot::new();
        assert_eq!(prompt_view(&bot, Some("FrogFarm.cs"), false), None);
        let h = ask_in_background(&bot, "Farm 50 more?", Buttons::YesNoCancel);
        let p = wait_pending(&bot);
        let Some(question::PromptView::Ask { id, title, text, controls, seconds_left }) = prompt_view(&bot, Some("FrogFarm.cs"), false) else {
            panic!("no question shown");
        };
        assert_eq!(id, p.id);
        assert_eq!(title, "Message from the running script (FrogFarm.cs)");
        assert_eq!(text, "Farm 50 more?");
        assert_eq!(controls, question::Controls::Buttons(vec![("Yes", Button::Yes), ("No", Button::No), ("Cancel", Button::Cancel)]));
        assert!((28..=30).contains(&seconds_left), "{seconds_left}");
        // A password on screen: the question waits, its text and buttons hidden.
        assert_eq!(prompt_view(&bot, Some("FrogFarm.cs"), true), Some(question::PromptView::Held));
        // The owner's button reaches the script.
        assert!(question::answer_prompt(&bot, id, Button::No));
        assert_eq!(h.join().unwrap().button, Button::No);
        assert_eq!(prompt_view(&bot, Some("FrogFarm.cs"), false), None);
        // Its text never goes to a log.
        assert!(!bot.logs.script_lines().join("\n").contains("Farm 50 more"));
        assert!(!bot.logs.debug_lines().join("\n").contains("Farm 50 more"));
    }

    #[test]
    fn closing_the_scripts_window_cancels_the_displayed_input() {
        use grimlite_bot::control::prompt::{self, InputSpec};
        let dir = temp_dir("input");
        fixture_library(&dir);
        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), dir.join("state.json"));
        w.open = true;
        let ctx = Context::default();
        let asker = {
            let bot = bot.clone();
            std::thread::spawn(move || {
                let run = std::sync::atomic::AtomicBool::new(true);
                let spec = InputSpec { numeric: false, default: "Bot name".into() };
                prompt::ask_input(&bot, "Name?".into(), spec, Duration::from_secs(5), &run).unwrap()
            })
        };
        wait_pending(&bot);
        wait_loaded(&ctx, &mut w);
        let texts = texts_drawn(&ctx, &mut w);
        assert!(texts.iter().any(|s| s == "Bot name"), "{texts:?}");
        w.open = false;
        frame(&ctx, &mut w);
        assert_eq!(asker.join().unwrap(), prompt::InputAnswer { text: None, timed_out: false });
    }

    #[test]
    fn the_message_box_draws_in_the_scripts_window_without_a_selection() {
        use grimlite_bot::control::prompt::{Button, Buttons};
        let dir = temp_dir("prompt");
        fixture_library(&dir);
        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), dir.join("state.json"));
        w.open = true;
        let h = ask_in_background(&bot, "Ready?", Buttons::Ok);
        let p = wait_pending(&bot);
        let ctx = Context::default();
        let mut texts = Vec::new();
        for _ in 0..40 {
            texts = texts_drawn(&ctx, &mut w);
            if texts.iter().any(|t| t.contains("Ready?")) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(texts.iter().any(|t| t.starts_with("Message from the running script")), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Ready?"), "{texts:?}");
        // Held while a password is on screen.
        w.hold_prompts = true;
        let held = texts_drawn(&ctx, &mut w);
        assert!(!held.iter().any(|t| t.contains("Ready?")), "{held:?}");
        assert!(question::answer_prompt(&bot, p.id, Button::Ok));
        assert_eq!(h.join().unwrap().button, Button::Ok);
    }

    #[test]
    fn run_flow_previews_once_per_hash_and_refuses_blocked_shops() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let dir = temp_dir("flow");
        fixture_library(&dir);
        let state_path = dir.join("state.json");
        let ctx = Context::default();
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), state_path.clone());
        w.open = true;
        wait_loaded(&ctx, &mut w);
        frame(&ctx, &mut w);
        assert_eq!(w.filtered.len(), 3);

        // Blocked shop: no preview, no run, reason shown.
        w.begin_run("Blocked".into(), dir.join("gbot/r/Blocked.gbot"));
        assert!(w.pending.is_none());
        assert!(w.take_requests().is_empty());
        let (ok, msg) = w.status.clone().unwrap();
        assert!(!ok && msg.contains("399"), "{msg}");

        // First run of the clean script: preview first, nothing runs yet.
        let clean = dir.join("gbot/r/Clean.gbot");
        w.begin_run("Clean".into(), clean.clone());
        assert!(w.pending.is_some());
        assert!(w.take_requests().is_empty());
        // Approve: the exact checked bytes are handed to the runner and the hash is saved.
        let p = w.pending.take().unwrap();
        w.state.approve(&p.sha256);
        w.save_state();
        assert!(!ScriptsState::load(&state_path).unwrap().needs_preview(&p.sha256));

        // Same bytes again: runs straight away.
        w.begin_run("Clean".into(), clean.clone());
        assert!(w.pending.is_none());
        let reqs = w.take_requests();
        assert!(matches!(&reqs[..], [ScriptsRequest::Run { raw, .. }] if *raw == p.raw));

        // File changed: preview again.
        std::fs::write(&clean, p.raw.replace("battleon", "yulgar")).unwrap();
        w.begin_run("Clean".into(), clean);
        assert!(w.pending.is_some(), "a changed file must preview again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A script that buys previews its shop and item, and the owner's choice decides whether it
    /// may trade; a Start pressed in the step editor on an unapproved file opens the same check.
    #[test]
    fn trading_scripts_preview_their_trades_and_the_grant_is_per_hash() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let dir = temp_dir("trade");
        fixture_library(&dir);
        let state_path = dir.join("state.json");
        let ctx = Context::default();
        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), state_path.clone());
        assert_eq!(bot.scripts_state_path(), state_path, "runs check this window's approvals");
        w.open = true;
        wait_loaded(&ctx, &mut w);

        let buyer = dir.join("gbot/r/Buyer.gbot");
        std::fs::write(
            &buyer,
            gbot(r#"{"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":1234,"ItemName":"Dragon Scale","Qty":1},{"$type":"Grimoire.Botting.Commands.Misc.CmdMadeUp, Grimoire"}"#),
        )
        .unwrap();
        w.begin_run("Buyer".into(), buyer.clone());
        let p = w.pending.as_ref().expect("first run previews");
        assert_eq!(p.report.trades.len(), 1);
        assert_eq!(p.report.trades[0].line(), "Step 1: buys Dragon Scale x1 (shop 1234)");
        assert_eq!(p.report.unsupported.get("CmdMadeUp"), Some(&1));
        frame(&ctx, &mut w); // the dialog with its trade list draws

        // "Approve and run" saves both the approval and the grant for this exact file.
        let p = w.pending.take().unwrap();
        w.state.grant_trade(&p.key);
        w.save_state();
        let st = ScriptsState::load(&state_path).unwrap();
        assert!(st.may_trade(&p.key));
        // An edit loses both.
        std::fs::write(&buyer, p.raw.replace("1234", "1235")).unwrap();
        w.begin_run("Buyer".into(), buyer);
        let edited = w.pending.take().expect("an edited file previews again");
        assert!(!st.may_trade(&edited.key));

        // Start pressed in the step editor on an unapproved file: the check opens here.
        let other = dir.join("gbot/r/Other.gbot");
        std::fs::write(&other, gbot(r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdStop, Grimoire"}"#)).unwrap();
        bot.load_gbot_file(&other).unwrap();
        bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            ..Default::default()
        });
        bot.start_bot();
        assert!(!bot.runner.is_running());
        frame(&ctx, &mut w);
        let p = w.pending.as_ref().expect("the step editor's Start opened the check");
        assert!(matches!(p.action, AfterApproval::StartLoaded));
        assert_eq!(p.title, "Other.gbot");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While nothing is asked before a script runs, Run starts a trading script at once, the
    /// window offers nothing to approve or allow, and saved approvals stay as they were.
    #[test]
    fn run_starts_at_once_while_nothing_is_asked() {
        let dir = temp_dir("unasked");
        fixture_library(&dir);
        let state_path = dir.join("state.json");
        let mut saved = ScriptsState::new_empty();
        saved.approve(&"a".repeat(64));
        saved.grant_trade(&"b".repeat(64));
        saved.save(&state_path).unwrap();
        let before = std::fs::read(&state_path).unwrap();
        let buy = r#"{"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":1234,"ItemName":"Dragon Scale","Qty":1}"#;
        let ctx = Context::default();
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), state_path.clone());
        w.open = true;
        wait_loaded(&ctx, &mut w);
        let LoadState::Ready(lib) = &w.load else { panic!("loaded") };
        let i = lib.entries.iter().position(|e| e.entry.format == ScriptFormat::Gbot).expect("a .gbot entry");
        let path = dir.join(&lib.entries[i].entry.path);
        std::fs::write(&path, gbot(buy)).unwrap();
        w.select(i);
        let no_question = |w: &mut ScriptsWindow| {
            let texts = texts_drawn(&ctx, w);
            for gone in ["Check before running", "Approve and run", "Approve only", "Run without trading", "Allow trading", "Don't ask again"] {
                assert!(!texts.iter().any(|t| t.contains(gone)), "{gone}: {texts:?}");
            }
        };
        no_question(&mut w);

        w.begin_run("Buyer".into(), path.clone());
        assert!(w.pending.is_none());
        no_question(&mut w);
        let reqs = w.take_requests();
        assert!(matches!(&reqs[..], [ScriptsRequest::Run { path: ran, .. }] if *ran == path), "{:?}", w.status);

        // C# goes straight to the launcher; tests have none installed, which is what it reports.
        w.begin_run_cs("Test Skua".into(), dir.join("skua-cs/r/T.cs"));
        assert!(w.pending.is_none());
        let (_, said) = w.status.clone().unwrap();
        assert!(said.contains("desktop app"), "{said}");
        assert_eq!(std::fs::read(&state_path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Lua plugin shows its code and is approved once by hash, in the same store the control
    /// layer's `plugins.load` reads; an edited file asks again.
    #[test]
    fn lua_plugins_load_only_after_approval_of_the_exact_file() {
        let dir = temp_dir("lua");
        let state_path = dir.join("state.json");
        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), state_path.clone());
        let plugin = dir.join("bqhello.lua");
        std::fs::write(&plugin, "plugin = { name = \"hello one\" }\n").unwrap();

        // Not approved: its code is shown and nothing loads.
        w.begin_plugin("bqhello".into(), plugin.clone());
        let p = w.pending.as_ref().expect("an unapproved plugin asks first");
        assert!(matches!(p.action, AfterApproval::LoadPlugin(_)));
        assert_eq!(p.code.as_deref(), Some(&["plugin = { name = \"hello one\" }".to_string()][..]));
        assert!(bot.plugins.loaded_meta("bqhello").is_none());
        let ctx = Context::default();
        frame(&ctx, &mut w); // the code preview draws

        // The same bytes approved as a bot or C# script are not an approved plugin.
        let p = w.pending.take().unwrap();
        w.state.approve(&p.sha256);
        w.save_state();
        w.begin_plugin("bqhello".into(), plugin.clone());
        assert!(w.pending.is_some(), "another kind of approval does not cover a plugin");
        assert!(bot.plugins.loaded_meta("bqhello").is_none());

        // Approved: stored by the plugin key where the control layer checks it, and it loads.
        w.pending = None;
        assert_eq!(p.key, ScriptFormat::Lua.approval_key(&sha256_hex(&std::fs::read(&plugin).unwrap())));
        w.state.approve(&p.key);
        w.save_state();
        assert!(!ScriptsState::load(&state_path).unwrap().needs_preview(&p.key));
        w.begin_plugin("bqhello".into(), plugin.clone());
        assert!(w.pending.is_none());
        let (ok, msg) = w.status.clone().unwrap();
        assert!(ok && msg.contains("Loaded plugin bqhello"), "{msg}");
        assert_eq!(bot.plugins.loaded_meta("bqhello").unwrap().name, "hello one");
        bot.plugins.unload_plugin("bqhello");

        // Edited: the approval does not follow, so it asks again and does not load.
        std::fs::write(&plugin, "plugin = { name = \"hello two\" }\n").unwrap();
        w.begin_plugin("bqhello".into(), plugin);
        assert!(w.pending.is_some(), "an edited plugin asks again");
        assert!(bot.plugins.loaded_meta("bqhello").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plugin_too_long_to_show_says_how_much_is_hidden() {
        let dir = temp_dir("lua-long");
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        let plugin = dir.join("bqlong.lua");
        std::fs::write(&plugin, "x = 1\n".repeat(MAX_CODE_LINES + 7)).unwrap();
        w.begin_plugin("bqlong".into(), plugin);
        let code = w.pending.as_ref().unwrap().code.as_ref().unwrap();
        assert!(code[0].contains("the last 7 lines"), "{}", code[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bytes shown and approved are the ones that load: a plugin swapped on disk while its
    /// check is open still loads the approved bytes, and a reload reruns them.
    #[test]
    fn a_plugin_swapped_after_its_read_loads_the_approved_bytes() {
        let dir = temp_dir("lua-swap");
        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), dir.join("state.json"));
        let plugin = dir.join("bqswapui.lua");
        std::fs::write(&plugin, "plugin = { name = \"approved\" }\n").unwrap();
        w.begin_plugin("bqswapui".into(), plugin.clone());
        assert!(w.pending.is_some());
        std::fs::write(&plugin, "plugin = { name = \"swapped\" }\n").unwrap();
        // Approve and load, as the dialog's button does.
        let p = w.pending.take().unwrap();
        w.state.approve(&p.key);
        w.save_state();
        let AfterApproval::LoadPlugin(path) = &p.action else { panic!("not a plugin") };
        w.load_plugin(path, &p.raw);
        assert_eq!(bot.plugins.loaded_meta("bqswapui").unwrap().name, "approved");
        bot.plugins.reload_plugin(bot.clone(), "bqswapui").unwrap();
        assert_eq!(bot.plugins.loaded_meta("bqswapui").unwrap().name, "approved");
        bot.plugins.unload_plugin("bqswapui");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that grew past its limit after the list was made is never read whole.
    #[test]
    fn a_file_over_its_size_limit_is_not_opened() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        use grimlite_bot::script_library::chain::{ChainStep, MAX_CHAIN_BYTES, QuestChain};
        use grimlite_bot::script_library::files::MAX_SCRIPT_BYTES;
        let dir = temp_dir("too-large");
        fixture_library(&dir);
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        let mine = dir.join("My scripts");
        std::fs::create_dir_all(&mine).unwrap();
        let sized = |name: &str, len: u64| {
            let path = mine.join(name);
            std::fs::File::create(&path).unwrap().set_len(len).unwrap();
            path
        };
        let refused = |w: &mut ScriptsWindow| {
            let (ok, text) = w.status.take().expect("says why");
            assert!(!ok && text.contains("too large"), "{text}");
            assert!(w.pending.is_none() && w.local_detail.is_none());
        };

        let chain = sized("Large.bqchain", MAX_CHAIN_BYTES as u64 + 1);
        w.begin_run("Large".into(), chain.clone());
        refused(&mut w);
        w.open_local_options("Large".into(), chain, ScriptFormat::Chain);
        refused(&mut w);
        let plugin = sized("large.lua", MAX_SCRIPT_BYTES + 1);
        w.begin_plugin("Large".into(), plugin);
        refused(&mut w);

        // A normal chain still opens.
        let small = mine.join("Small.bqchain");
        let mut chain = QuestChain::new("Small");
        chain.steps.push(ChainStep { monsters: vec!["Slime".into()], ..ChainStep::new(0, "farm") });
        std::fs::write(&small, chain.to_json()).unwrap();
        w.begin_run("Small".into(), small);
        assert!(w.pending.is_some(), "{:?}", w.status);
    }

    /// A `.gbot` and a quest chain swapped on disk while their check is open: what is handed to
    /// the runner, and what runs, are the bytes that were read and approved.
    #[test]
    fn scripts_swapped_after_their_read_run_the_approved_bytes() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        use grimlite_bot::script_library::chain::{ChainStep, QuestChain};
        let dir = temp_dir("swap-run");
        fixture_library(&dir);
        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), dir.join("state.json"));
        let log = |text: &str| format!(r#"{{"$type":"Grimoire.Botting.Commands.Misc.CmdLog, Grimoire","Text":"{text}","Debug":false}},{{"$type":"Grimoire.Botting.Commands.Misc.CmdStop, Grimoire"}}"#);

        let path = dir.join("gbot/r/Swap.gbot");
        let approved = gbot(&log("approved ran"));
        std::fs::write(&path, &approved).unwrap();
        w.begin_run("Swap".into(), path.clone());
        std::fs::write(&path, gbot(&log("swapped ran"))).unwrap();
        let p = w.pending.take().expect("first run asks");
        w.state.approve(&p.key);
        w.save_state();
        assert_eq!(p.raw, approved, "the check holds the bytes it read");
        // What the app does with the Run request: load those bytes; the gate passes them and the
        // runner holds them (the run itself is shown in the bot crate's swap tests).
        bot.load_gbot_str("Swap.gbot", &p.raw).unwrap();
        bot.runner.set_loaded_path(Some(&path));
        assert!(bot.runner.check_gate(&dir.join("state.json")).is_ok());
        assert!(matches!(
            &bot.runner.config().commands[0],
            grimlite_bot::gbot::BotCommand::Log { text, .. } if text == "approved ran"
        ));

        // A quest chain: the approved text is what loads.
        let mut chain = QuestChain::new("Approved chain");
        chain.steps.push(ChainStep { monsters: vec!["Slime".into()], ..ChainStep::new(0, "farm") });
        let cpath = dir.join("My scripts/Swap.bqchain");
        std::fs::create_dir_all(cpath.parent().unwrap()).unwrap();
        std::fs::write(&cpath, chain.to_json()).unwrap();
        w.begin_run("Swap chain".into(), cpath.clone());
        let mut other = chain.clone();
        other.name = "Swapped chain".into();
        std::fs::write(&cpath, other.to_json()).unwrap();
        let p = w.pending.take().expect("first run asks");
        assert_eq!(p.raw, chain.to_json());
        assert_eq!(QuestChain::parse(&p.raw).unwrap().name, "Approved chain");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_quest_chain_shows_in_the_list_previews_and_runs_by_hash() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        use grimlite_bot::script_library::chain::{ChainStep, QuestChain};
        let dir = temp_dir("chain");
        fixture_library(&dir);
        let ctx = Context::default();
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        w.open = true;
        wait_loaded(&ctx, &mut w);
        // Make a chain in the editor and save it: it lands in My scripts and gets selected.
        let mut chain = QuestChain::new("Frog chain");
        let mut line = ChainStep::new(4, "farm");
        line.monsters = vec!["Frogzard".into()];
        line.item = "Frog Leg".into();
        chain.steps.push(line);
        w.chain_editor.open_chain(&chain, None, Vec::new());
        let saved = w.chain_editor.save().unwrap();
        frame(&ctx, &mut w);
        wait_loaded(&ctx, &mut w);
        frame(&ctx, &mut w);
        let idx = index_of(&w, "Frog chain");
        assert_eq!(w.selected, Some(idx), "the saved chain is selected after reload");
        let Some(Detail { body: DetailBody::Gbot(report), .. }) = &w.detail else {
            panic!("chain preview missing");
        };
        assert!(report.steps.iter().any(|s| s.contains("Frogzard")), "{:?}", report.steps);
        // First run previews, approved bytes run straight away after.
        w.begin_run("Frog chain".into(), saved.clone());
        let p = w.pending.take().expect("first run previews");
        w.state.approve(&p.key);
        assert!(w.save_state());
        w.begin_run("Frog chain".into(), saved.clone());
        let reqs = w.take_requests();
        assert!(matches!(&reqs[..], [ScriptsRequest::Run { path, .. }] if *path == saved));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Plugins window and this dialog joined as `tools` joins them, with real button presses.
    fn answer_plugin_dialog(
        plugins: &mut crate::tools::plugins::PluginsWindow,
        scripts: ScriptsWindow,
        button: &str,
    ) -> ScriptsWindow {
        use egui_kittest::kittest::Queryable;
        let mut scripts = scripts;
        let (title, source) = plugins.take_approval_request().expect("asks first");
        scripts.review_plugin(title, source);
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(820.0, 560.0))
            .build_ui_state(|ui, w: &mut ScriptsWindow| w.show_pending(ui.ctx()), scripts);
        harness.run_steps(3);
        harness.get_by_label(button).click();
        harness.run_steps(2);
        if let Some((sha, load)) = harness.state_mut().take_plugin_answer() {
            plugins.approval_answered(&sha, load);
        }
        let state = harness.state().state_path.clone();
        ScriptsWindow::with_paths(harness.state().bot.clone(), state.parent().unwrap().into(), state)
    }

    /// An installed, running "old" plugin and a picked "new" file of the same name.
    fn replacement(tag: &str) -> (PathBuf, PathBuf, PathBuf, Arc<Bot>, ScriptsWindow, crate::tools::plugins::PluginsWindow) {
        let dir = temp_dir(tag);
        let (installed, picked) = (dir.join("installed"), dir.join("picked"));
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::create_dir_all(&picked).unwrap();
        let (old, new) = (installed.join("bqrep.lua"), picked.join("bqrep.lua"));
        std::fs::write(&old, "plugin = { name = \"old\" }\n").unwrap();
        std::fs::write(&new, "plugin = { name = \"new\" }\n").unwrap();
        let bot = Bot::new();
        let scripts = ScriptsWindow::with_paths(bot.clone(), dir.clone(), dir.join("state.json"));
        bot.plugins.load_approved_plugin(bot.clone(), old.clone(), &std::fs::read(&old).unwrap()).unwrap();
        let mut plugins = crate::tools::plugins::PluginsWindow::new(bot.clone());
        plugins.dir = Some(installed);
        (dir, old, new, bot, scripts, plugins)
    }

    #[test]
    fn a_cancelled_plugin_install_stays_cancelled() {
        let (dir, old, new, bot, scripts, mut plugins) = replacement("lua-cancel");
        plugins.install_plugin_from_path(&new);
        let mut scripts = answer_plugin_dialog(&mut plugins, scripts, "Cancel");
        // Approved later from somewhere else: the cancelled install does not come back.
        scripts.begin_plugin("bqrep".into(), new.clone());
        let sha = scripts.pending.take().unwrap().sha256;
        scripts.state.approve(&sha);
        scripts.save_state();
        plugins.approval_answered(&sha, Some(true));
        assert!(std::fs::read_to_string(&old).unwrap().contains("old"));
        assert_eq!(bot.plugins.loaded_meta("bqrep").unwrap().name, "old");
        bot.plugins.unload_plugin("bqrep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The picked file is swapped and then deleted while the dialog is open (Android deletes its
    /// temporary copy at once): the bytes that were shown are installed, and load once.
    #[test]
    fn an_approved_install_loads_once_from_the_installed_copy() {
        for delete in [false, true] {
            let (dir, old, new, bot, scripts, mut plugins) = replacement("lua-once");
            plugins.install_plugin_from_path(&new);
            if delete {
                std::fs::remove_file(&new).unwrap();
            } else {
                std::fs::write(&new, "plugin = { name = \"swapped\" }\n").unwrap();
            }
            let loads = || bot.logs.debug_lines().iter().filter(|l| l.contains("[Plugins] Loaded")).count();
            let before = loads();
            answer_plugin_dialog(&mut plugins, scripts, "Approve and load");
            assert_eq!(loads(), before + 1, "it starts once");
            assert_eq!(bot.plugins.loaded_meta("bqrep").unwrap().name, "new");
            assert_eq!(bot.plugins.loaded_path("bqrep"), Some(old.clone()), "runs from the installed copy");
            assert!(std::fs::read_to_string(&old).unwrap().contains("new"));
            bot.plugins.unload_plugin("bqrep");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn approving_only_the_helper_in_one_tab_skips_preview_in_another() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        use egui_kittest::kittest::Queryable;
        let dir = temp_dir("cs-two-tabs");
        fixture_library(&dir);
        let repo = dir.join("skua-cs/r");
        let state = dir.join("state.json");
        let tab = || ScriptsWindow::with_paths(Bot::new(), dir.clone(), state.clone());
        let (mut first, mut second) = (tab(), tab());
        let mut saved = ScriptsState::new_empty();
        for name in ["First", "Second"] {
            let path = repo.join(format!("{name}.cs"));
            std::fs::write(&path, format!("//cs_include Scripts/CoreBots.cs\nclass {name} {{}}")).unwrap();
            saved.approve_cs(&skua::cs_approval(&path, &dir).unwrap().record());
        }
        saved.save(&state).unwrap();
        std::fs::write(repo.join("CoreBots.cs"), "class Changed {}").unwrap();
        first.review_cs("First".into(), repo.join("First.cs"), false);
        let review = &first.pending.as_ref().unwrap().report;
        assert!(review.steps.iter().any(|line| line == "CoreBots.cs"));
        assert!(!review.steps.iter().any(|line| line.contains("Skua C# script")));
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(820.0, 560.0))
            .build_ui_state(|ui, w: &mut ScriptsWindow| w.show_pending(ui.ctx()), first);
        harness.run_steps(3);
        harness.get_by_label("Approve only").click();
        harness.run_steps(2);
        assert!(harness.state().pending.is_none());
        assert!(harness.state().status.as_ref().unwrap().0);
        second.begin_run_cs("Second".into(), repo.join("Second.cs"));
        assert!(second.pending.is_none());
        assert!(second.status.is_some(), "the second script reached the launcher");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn trusting_the_installed_library_once_stops_the_questions_for_its_scripts() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        use egui_kittest::kittest::Queryable;
        let dir = temp_dir("cs-trust");
        fixture_library(&dir);
        let installed = dir.join("skua-cs/auqw__Scripts");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("CoreBots.cs"), "class CoreBots {}").unwrap();
        for name in ["One", "Two"] {
            let text = format!("//cs_include Scripts/CoreBots.cs\nclass {name} {{ void M() {{ Bot.Shops.Load(12); }} }}");
            std::fs::write(installed.join(format!("{name}.cs")), text).unwrap();
        }
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        // Another folder's script never gets the offer.
        run_cs(&mut w, "T", dir.join("skua-cs/r/T.cs"));
        assert!(w.pending.take().unwrap().trust.is_none());
        run_cs(&mut w, "One", installed.join("One.cs"));
        assert!(!w.pending.as_ref().unwrap().trust.as_ref().unwrap().ticked, "offered, never ticked for the owner");
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(820.0, 560.0))
            .build_ui_state(|ui, w: &mut ScriptsWindow| w.show_pending(ui.ctx()), w);
        harness.run_steps(3);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(820.0, 560.0));
        for label in [TRUST_LABEL, "Approve only", "Approve and run", "Cancel"] {
            let rect = harness.get_by_label(label).rect();
            assert!(screen.contains_rect(rect), "{label} is off the window: {rect:?}");
        }
        harness.get_by_label(TRUST_LABEL).click();
        harness.run_steps(2);
        assert!(harness.state().pending.as_ref().unwrap().trust.as_ref().unwrap().ticked);
        harness.get_by_label("Approve only").click();
        harness.run_steps(2);
        settle(harness.state_mut());
        assert!(harness.state().pending.is_none());
        let saved = ScriptsState::load(&dir.join("state.json")).unwrap();
        assert_eq!(saved.trusted_libraries.len(), 1);
        // A script never reviewed goes straight to the launcher, without trading.
        let w = harness.state_mut();
        let two = installed.join("Two.cs");
        w.status = None;
        run_cs(w, "Two", two.clone());
        assert!(w.pending.is_none() && w.status.is_some());
        let record = skua::cs_approval(&two, &dir).unwrap().record();
        let library = record.library.clone().unwrap();
        assert!(!w.cs_start(two.clone(), &record, true, LibraryRead::of(&library).as_ref()).unwrap().may_trade);
        // A changed, an added and a removed file each bring the approval screen back.
        let one = installed.join("One.cs");
        let original = std::fs::read_to_string(&one).unwrap();
        let mut asks_until_put_back = |change: &dyn Fn(), undo: &dyn Fn()| {
            change();
            run_cs(w, "Two", two.clone());
            assert!(w.pending.take().is_some());
            assert!(w.cs_start(two.clone(), &record, true, LibraryRead::of(&library).as_ref()).is_none());
            undo();
            run_cs(w, "Two", two.clone());
            assert!(w.pending.is_none(), "the trusted bytes are back");
        };
        let put_back = || std::fs::write(&one, &original).unwrap();
        let added = installed.join("Three.cs");
        asks_until_put_back(&|| std::fs::write(&one, "class One {}").unwrap(), &put_back);
        asks_until_put_back(&|| std::fs::write(&added, "class Three {}").unwrap(), &|| std::fs::remove_file(&added).unwrap());
        asks_until_put_back(&|| std::fs::remove_file(&one).unwrap(), &put_back);
        let w = harness.state_mut();
        run_cs(w, "T", dir.join("skua-cs/r/T.cs"));
        assert!(w.pending.is_some(), "a script from elsewhere still asks");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_library_changed_while_the_owner_is_asked_is_not_trusted() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        use egui_kittest::kittest::Queryable;
        let dir = temp_dir("cs-trust-race");
        let installed = dir.join("skua-cs/auqw__Scripts");
        std::fs::create_dir_all(&installed).unwrap();
        for name in ["CoreBots", "One", "Two"] {
            std::fs::write(installed.join(format!("{name}.cs")), format!("class {name} {{}}")).unwrap();
        }
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        run_cs(&mut w, "One", installed.join("One.cs"));
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(820.0, 560.0))
            .build_ui_state(|ui, w: &mut ScriptsWindow| w.show_pending(ui.ctx()), w);
        harness.run_steps(3);
        harness.get_by_label(TRUST_LABEL).click();
        harness.run_steps(2);
        std::fs::write(installed.join("Two.cs"), "class Two { int changed; }").unwrap();
        harness.get_by_label("Approve and run").click();
        harness.run_steps(2);
        settle(harness.state_mut());
        let w = harness.state_mut();
        assert!(w.pending.is_none() && w.status.as_ref().is_some_and(|(ok, why)| !ok && why.contains("changed")));
        let saved = ScriptsState::load(&dir.join("state.json")).unwrap_or_default();
        assert!(saved.trusted_libraries.is_empty());
        run_cs(w, "One", installed.join("One.cs"));
        assert!(w.pending.is_some(), "the refused answer approved nothing");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A window over an installed library with scripts One and Two.
    fn installed_window(tag: &str) -> (PathBuf, PathBuf, ScriptsWindow) {
        let dir = temp_dir(tag);
        let installed = dir.join("skua-cs/auqw__Scripts");
        std::fs::create_dir_all(&installed).unwrap();
        for name in ["CoreBots", "One", "Two"] {
            std::fs::write(installed.join(format!("{name}.cs")), format!("class {name} {{}}")).unwrap();
        }
        let w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        (dir, installed, w)
    }

    /// One.cs was allowed to trade, then an included file changed and was approved again.
    fn window_with_a_lost_trade_grant(tag: &str) -> (PathBuf, PathBuf, ScriptsWindow) {
        let (dir, installed, mut w) = installed_window(tag);
        let one = installed.join("One.cs");
        std::fs::write(&one, "//cs_include Scripts/CoreBots.cs\nclass One {}").unwrap();
        std::fs::write(installed.join("CoreBots.cs"), "class CoreBots { void Go() { Core.BuyItem(1); } }").unwrap();
        run_cs(&mut w, "One", one.clone());
        let pending = w.pending.take().unwrap();
        w.approved(pending, Answer { approve_only: true, allow_trading: false }, None);
        let record = |path: &std::path::Path| skua::preview_cs(path, &installed).unwrap().1.record();
        w.state.grant_trade_cs(&record(&one));
        std::fs::write(installed.join("CoreBots.cs"), "class CoreBots { void Go() { Core.BuyItem(2); } }").unwrap();
        w.state.approve_cs(&record(&one));
        assert!(w.save_state());
        w.status = None;
        (dir, one, w)
    }

    /// The window after a click on one of the preview's buttons.
    fn press(w: ScriptsWindow, button: &str) -> ScriptsWindow {
        use egui_kittest::kittest::Queryable as _;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 700.0))
            .build_ui_state(|ui, w: &mut ScriptsWindow| w.show_pending(&ui.ctx().clone()), w);
        harness.run();
        harness.get_by_label(button).click();
        harness.run();
        harness.into_state()
    }

    #[test]
    fn every_c_sharp_approval_says_what_raw_messages_can_do() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        use egui_kittest::kittest::Queryable as _;
        let raw = "Any script may also send raw game messages, which can buy, sell or move items.";
        for (tag, helper, trades) in [
            ("raw-warning", "class CoreBots {}", false),
            ("raw-warning-trades", "class CoreBots { void N() { Bot.Shops.BuyItem(1, \"a\"); } }", true),
        ] {
            let (dir, installed, mut w) = installed_window(tag);
            std::fs::write(installed.join("CoreBots.cs"), helper).unwrap();
            let one = installed.join("One.cs");
            std::fs::write(&one, "//cs_include Scripts/CoreBots.cs\nclass One {}\n").unwrap();
            run_cs(&mut w, "One", one);
            assert_eq!(w.pending.as_ref().unwrap().report.trades(), trades);
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1000.0, 700.0))
                .build_ui_state(|ui, w: &mut ScriptsWindow| w.show_pending(&ui.ctx().clone()), w);
            harness.run();
            assert_eq!(harness.query_all_by_label_contains(raw).count(), 1, "{tag}");
            assert_eq!(harness.query_all_by_label_contains("No risk flags").count(), usize::from(!trades), "{tag}");
            assert_eq!(harness.query_all_by_label_contains("Risk flags (").count(), 0, "{tag}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    fn may_trade_now(w: &ScriptsWindow, one: &std::path::Path) -> bool {
        let record = skua::preview_cs(one, one.parent().unwrap()).unwrap().1.record();
        matches!(check_cs_with(&w.state, &record, None), CsCheck::Approved { may_trade: true, .. })
    }

    #[test]
    fn a_start_from_the_window_asks_when_trading_ended_by_itself() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let (dir, one, mut w) = window_with_a_lost_trade_grant("cs-lost-trade");
        run_cs(&mut w, "One", one.clone());
        let pending = w.pending.as_ref().expect("the window asks first");
        assert!(pending.run_untraded && pending.trust.is_none() && w.status.is_none(), "nothing has started");
        assert!(pending.report.trades.iter().any(|t| t.what.starts_with("An included file changed, so trading needs your approval again.")));

        // Closed: nothing starts, and the next start asks again.
        let mut w = press(w, "Cancel");
        assert!(w.pending.is_none() && !may_trade_now(&w, &one));
        assert_eq!(w.status, Some((true, "Run cancelled.".into())));
        run_cs(&mut w, "One", one.clone());

        // Run without trading: it starts, stays without trading, and is not asked about again.
        let mut w = press(w, "Run without trading");
        let started = w.status.as_ref().is_some_and(|(_, text)| text != "Run cancelled.");
        assert!(started && !may_trade_now(&w, &one), "{:?}", w.status);
        run_cs(&mut w, "One", one.clone());
        assert!(w.pending.is_none() && !may_trade_now(&w, &one));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn approving_a_lost_trade_grant_gives_trading_back() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let (dir, one, mut w) = window_with_a_lost_trade_grant("cs-lost-trade-yes");
        run_cs(&mut w, "One", one.clone());
        let w = press(w, "Approve and run");
        assert!(may_trade_now(&w, &one));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_library_is_read_off_the_windows_thread() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let (dir, installed, mut w) = installed_window("cs-read-thread");
        w.begin_run_cs("One".into(), installed.join("One.cs"));
        assert!(w.folder_read.is_some() && w.pending.is_none(), "nothing is decided before the read is back");
        // Without an answer the window carries on, and still decides nothing.
        let (send, done) = mpsc::channel();
        w.folder_read.as_mut().unwrap().done = done;
        w.poll_folder_read();
        assert!(w.folder_read.is_some() && w.pending.is_none());
        // A read that failed offers no trust, and the script still has to be approved.
        drop(send);
        w.poll_folder_read();
        assert!(w.pending.as_ref().is_some_and(|p| p.trust.is_none()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_old_library_read_starts_nothing() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let (dir, installed, mut w) = installed_window("cs-read-old");
        w.begin_run_cs("One".into(), installed.join("One.cs"));
        let waiting = w.folder_read.as_mut().unwrap();
        waiting.began = Instant::now().checked_sub(FOLDER_READ_MAX_AGE + Duration::from_secs(1)).unwrap();
        settle(&mut w);
        assert!(w.pending.is_none());
        assert_eq!(w.status, Some((false, "Not run. Start it again.".into())));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_newer_request_replaces_one_still_waiting_for_the_library() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let (dir, installed, mut w) = installed_window("cs-read-newer");
        w.begin_run_cs("One".into(), installed.join("One.cs"));
        w.begin_run_cs("Two".into(), installed.join("Two.cs"));
        settle(&mut w);
        assert_eq!(w.pending.as_ref().unwrap().title, "Two");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn approving_without_ticking_the_box_trusts_nothing_else() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        use egui_kittest::kittest::Queryable;
        let dir = temp_dir("cs-no-trust");
        let installed = dir.join("skua-cs/auqw__Scripts");
        std::fs::create_dir_all(&installed).unwrap();
        for name in ["CoreBots", "One", "Two"] {
            std::fs::write(installed.join(format!("{name}.cs")), format!("class {name} {{}}")).unwrap();
        }
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        run_cs(&mut w, "One", installed.join("One.cs"));
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(820.0, 560.0))
            .build_ui_state(|ui, w: &mut ScriptsWindow| w.show_pending(ui.ctx()), w);
        harness.run_steps(3);
        harness.get_by_label("Approve only").click();
        harness.run_steps(2);
        settle(harness.state_mut());
        let w = harness.state_mut();
        assert!(w.pending.is_none() && w.state.trusted_libraries.is_empty());
        run_cs(w, "Two", installed.join("Two.cs"));
        assert!(w.pending.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn run_without_trading_wins_over_another_tabs_grant_during_preview() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let dir = temp_dir("cs-stale");
        fixture_library(&dir);
        let path = dir.join("skua-cs/r/T.cs");
        std::fs::write(&path, "class T { void M() { Bot.Shops.Load(12); } }").unwrap();
        let tab = || ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        let (mut a, mut b) = (tab(), tab());
        a.begin_run_cs("Test".into(), path.clone());
        b.begin_run_cs("Test".into(), path.clone());
        let AfterApproval::RunCs(_, record) = a.pending.take().unwrap().action else { panic!() };
        assert!(b.pending.take().unwrap().report.trades());
        assert!(a.confirm_cs(&record, Some(true), None));
        assert!(b.confirm_cs(&record, Some(false), None));
        a.refresh_permissions();
        assert!(!a.cs_start(path.clone(), &record, true, None).unwrap().may_trade);
        assert!(a.confirm_cs(&record, Some(true), None));
        b.refresh_permissions();
        assert!(!b.cs_start(path, &record, false, None).unwrap().may_trade);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cs_script_gets_the_same_preview_and_its_start_is_reported() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let dir = temp_dir("cs-flow");
        fixture_library(&dir);
        let ctx = Context::default();
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        w.open = true;
        wait_loaded(&ctx, &mut w);
        // No launcher in tests: the C# entry says why it can't run, and draws without a Run.
        let i = index_of(&w, "Test Skua");
        w.select(i);
        frame(&ctx, &mut w);
        assert!(skua::skua_runner_missing().is_some_and(|m| m.contains("desktop app")));

        // First run: the C# preview, built from the file, waits for approval.
        let cs = dir.join("skua-cs/r/T.cs");
        w.begin_run_cs("Test Skua".into(), cs.clone());
        let p = w.pending.as_ref().expect("a preview");
        assert!(matches!(&p.action, AfterApproval::RunCs(path, _) if *path == cs));
        assert!(p.report.steps.iter().any(|s| s.contains("Skua C# script")), "{:?}", p.report.steps);
        frame(&ctx, &mut w);
        // Approving hands the exact hash to the launcher; with none installed it says so.
        let p = w.pending.take().unwrap();
        w.state.approve(&p.key);
        assert!(w.save_state());
        let AfterApproval::RunCs(_, record) = p.action else { panic!() };
        w.start_cs(cs.clone(), &record, true, None, false);
        assert!(w.take_requests().is_empty(), "a C# run never goes to the step editor");
        let (ok, msg) = w.status.clone().unwrap();
        assert!(!ok && msg.contains("desktop app"), "{msg}");
        // Approved bytes run straight away next time (no second preview).
        w.begin_run_cs("Test Skua".into(), cs.clone());
        assert!(w.pending.is_none());

        // The compiler reads bytes that are not UTF-8 in its own way, so what was reviewed would
        // not be what runs. Such a file is refused.
        std::fs::write(&cs, b"// caf\xe9\npublic class T {}\n").unwrap();
        w.begin_run_cs("Test Skua".into(), cs.clone());
        assert!(w.pending.is_none());
        let (ok, msg) = w.status.clone().unwrap();
        assert!(!ok && msg.contains("UTF-8"), "{msg}");
        // A changed file is keyed by its raw bytes (what the launcher checks).
        let changed = "// café\npublic class T {}\n".as_bytes();
        std::fs::write(&cs, changed).unwrap();
        w.begin_run_cs("Test Skua".into(), cs.clone());
        let p = w.pending.take().expect("a preview for the changed file");
        assert_eq!(p.sha256, sha256_hex(changed));

        // Shops, buying, selling and the bank: the preview offers the trade grant, and only a
        // grant for this exact key lets the helper trade.
        std::fs::write(&cs, "public class T { void M() { Bot.Shops.BuyItem(\"Scroll\"); } }\n").unwrap();
        w.begin_run_cs("Test Skua".into(), cs.clone());
        let p = w.pending.take().expect("a preview");
        assert!(p.report.trades(), "{:?}", p.report.flags);
        w.state.approve(&p.key);
        let AfterApproval::RunCs(_, record) = p.action else { panic!() };
        assert!(!w.cs_start(cs.clone(), &record, true, None).unwrap().may_trade, "approval alone never trades");
        w.state.grant_trade(&p.key);
        assert!(w.cs_start(cs.clone(), &record, true, None).unwrap().may_trade);
        let mut changed = record;
        changed.key = "0".repeat(64);
        assert!(w.cs_start(cs.clone(), &changed, true, None).is_none(), "the legacy grant is for one key");

        // Shop 399 anywhere in a C# file: refused, no preview.
        std::fs::write(&cs, "public class T { void M() { Bot.Shops.Load(399); } }\n").unwrap();
        w.begin_run_cs("Test Skua".into(), cs);
        assert!(w.pending.is_none());
        let (ok, msg) = w.status.clone().unwrap();
        assert!(!ok && msg.contains("399"), "{msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn details_render_for_each_format_and_search_filters() {
        let dir = temp_dir("details");
        fixture_library(&dir);
        let ctx = Context::default();
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        w.open = true;
        wait_loaded(&ctx, &mut w);
        for title in ["Clean", "Blocked", "Test Skua"] {
            let i = index_of(&w, title);
            w.select(i);
            frame(&ctx, &mut w);
            assert!(w.detail.as_ref().is_some_and(|d| d.entry_idx == i));
        }
        let i = index_of(&w, "Blocked");
        w.select(i);
        assert!(matches!(&w.detail.as_ref().unwrap().body, DetailBody::Gbot(r) if r.blocked_reason().is_some()));
        let i = index_of(&w, "Test Skua");
        w.select(i);
        assert!(matches!(&w.detail.as_ref().unwrap().body, DetailBody::Code { lines, .. } if lines.len() == 5));

        w.filter.query = "skua".into();
        frame(&ctx, &mut w);
        assert_eq!(w.filtered.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_library_shows_a_message_instead_of_failing() {
        let dir = temp_dir("missing");
        let ctx = Context::default();
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.join("nope"), dir.join("state.json"));
        w.open = true;
        wait_loaded(&ctx, &mut w);
        frame(&ctx, &mut w);
        assert!(matches!(&w.load, LoadState::Failed(m, true) if m.contains(IMPORT_COMMAND)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The empty state offers the library download in plain words: no developer path or command, and a press that opens the source list.
    #[test]
    fn missing_library_offers_the_download_and_opens_the_source_list() {
        use egui_kittest::kittest::Queryable;
        let dir = temp_dir("download-hook");
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.join("nope"), dir.join("state.json"));
        w.open = true;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1280.0, 800.0))
            .build_ui_state(|ui, w: &mut ScriptsWindow| w.show(&ui.ctx().clone()), w);
        let start = Instant::now();
        while !matches!(harness.state().load, LoadState::Failed(..)) {
            assert!(start.elapsed() < Duration::from_secs(20), "library load timed out");
            std::thread::sleep(Duration::from_millis(5));
            harness.run_steps(1);
        }
        harness.run_steps(2);
        harness.get_by_label(&format!("No scripts on {THIS_COMPUTER} yet"));
        assert!(harness.query_by_label_contains("bun ").is_none(), "no developer command");
        assert!(harness.query_by_label_contains("design-home").is_none(), "no folder path");
        assert!(harness.query_by_label("Coming in this build").is_none());
        assert!(!harness.state().updates.open);
        harness.get_by_label("Download the script library").click();
        harness.run_steps(2);
        assert!(harness.state().updates.open, "the press opens the source list");
        assert!(!harness.state().updates.changed, "and downloads nothing by itself");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_run_log_search_keeps_every_matching_line_and_times_read_in_words() {
        let lines: Vec<String> = ["00:00:02  Joining FrogZard", "00:00:03  Resting", "00:00:41  Killing Frogzard"]
            .map(String::from)
            .to_vec();
        assert_eq!(matching_lines(&lines, "frog"), vec![lines[0].as_str(), lines[2].as_str()]);
        assert_eq!(matching_lines(&lines, "").len(), 3);
        let secs = |s| run_time(std::time::Duration::from_secs(s));
        assert_eq!((secs(12), secs(252), secs(3723)), ("12 s".into(), "4 min 12 s".into(), "1 h 02 min".into()));
    }

    /// With no downloaded source, the list shows local scripts and the banner offers the community
    /// library: a gray button, so Run stays the one gold action, that opens the source list.
    #[test]
    fn bundled_bots_list_with_the_download_offer_above_them() {
        use crate::shell::snapshots;
        use egui_kittest::kittest::Queryable;
        if snapshots::left_out("bundled_bots_list_with_the_download_offer_above_them", &snapshots::bots_dir(), "bots folder") {
            return;
        }
        let dir = temp_dir("bundled-banner");
        let bots = snapshots::bots_dir();
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.join("nope"), dir.join("state.json"));
        w.use_bundled(bots);
        w.open = true;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1280.0, 800.0))
            .build_ui_state(|ui, w: &mut ScriptsWindow| w.show(&ui.ctx().clone()), w);
        let start = Instant::now();
        while harness.state().is_loading() {
            assert!(start.elapsed() < Duration::from_secs(20), "library load timed out");
            std::thread::sleep(Duration::from_millis(5));
            harness.run_steps(1);
        }
        harness.run_steps(2);
        assert!(matches!(&harness.state().load, LoadState::Ready(lib) if !lib.entries.is_empty()));
        harness.get_by_label_contains("No scripts have been downloaded yet");
        assert!(harness.query_by_label("Coming in this build").is_none());
        assert!(!harness.state().updates.open);
        harness.get_by_label("Download the script library").click();
        harness.run_steps(2);
        assert!(harness.state().updates.open, "the press opens the source list");
        assert!(!harness.state().updates.changed, "and downloads nothing by itself");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Frame cost with the real library (skipped when it is not imported). Prints the numbers.
    #[test]
    fn real_library_frames_stay_fast() {
        let root = default_library_root();
        if !root.join("index.json").is_file() {
            println!("real library frame test skipped: no library at {}", root.shown());
            return;
        }
        let dir = temp_dir("real");
        let ctx = Context::default();
        let mut w = ScriptsWindow::with_paths(Bot::new(), root, dir.join("state.json"));
        w.open = true;
        wait_loaded(&ctx, &mut w);
        frame(&ctx, &mut w);
        let total = w.filtered.len();
        assert!(total > 1000, "expected the imported library, got {total}");
        let start = Instant::now();
        for _ in 0..30 {
            frame(&ctx, &mut w);
        }
        let per_frame = start.elapsed() / 30;
        w.filter.query = "farm".into();
        let start = Instant::now();
        frame(&ctx, &mut w);
        let filter_frame = start.elapsed();
        println!(
            "real library: {total} entries, {per_frame:?} per idle frame, {filter_frame:?} for a frame that refilters ({} match \"farm\")",
            w.filtered.len()
        );
        assert!(per_frame < Duration::from_millis(16), "list frame too slow: {per_frame:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod local_detail_tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;

    type State = (Option<LocalDetail>, options::SavedOptionsStore, Option<(bool, String)>);

    fn harness<'a>(root: &'a std::path::Path, path: &'a PathBuf, store_path: &'a std::path::Path) -> egui_kittest::Harness<'a, State> {
        egui_kittest::Harness::builder()
            .with_size(egui::vec2(640.0, 480.0))
            .build_ui_state(
                move |ui, (detail, store, status): &mut State| {
                    show_local_detail_options(ui, path, ScriptFormat::Gbot, detail, store, status, root, store_path);
                },
                (None, options::SavedOptionsStore::load(store_path), None),
            )
    }

    fn shown(h: &egui_kittest::Harness<'_, State>) -> String {
        h.get_by_role(Role::SpinButton).value().unwrap_or_default()
    }

    /// The Details form follows a profile picked in the options window, and a Save there goes
    /// to the profile it shows.
    #[test]
    fn details_options_follow_the_profile_in_use() {
        let dir = std::env::temp_dir().join(format!("bq-detail-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store_path = dir.join("script-options.json");
        let path = dir.join("Bot.gbot");
        let raw = r#"{"Author":"t","Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, x","Delay":5}]},"BotDelay":1000}"#;
        std::fs::write(&path, raw).unwrap();
        let target = options::ProfileTarget::local(&dir, &path, &sha256_hex(raw.as_bytes()));
        let delay = |v: &str| [("Bot Behavior:bot_delay".to_owned(), v.to_owned())].into_iter().collect::<skua::OptionValues>();
        let mut store = options::SavedOptionsStore::default();
        store.add_profile(&target, "Boss", delay("200"), &store_path).unwrap();
        store.pick_profile(&target, "Default", &store_path).unwrap();
        store.set_profile_values(&target, "Default", delay("450"), &store_path).unwrap();

        let mut h = harness(&dir, &path, &store_path);
        h.run_steps(2);
        h.get_by_label("Options").click();
        h.run_steps(2);
        assert_eq!(shown(&h), "450");

        // The options window picks Boss (it shares the window's store).
        h.state_mut().1.pick_profile(&target, "Boss", &store_path).unwrap();
        h.run_steps(2);
        assert_eq!(shown(&h), "200", "Details shows the profile now in use");

        // An edit here, then the options window goes back to Default: the edit stays Boss's.
        h.get_by_role(Role::SpinButton).click();
        h.run_steps(2);
        h.get_by_role(Role::SpinButton).type_text("7");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.state_mut().1.pick_profile(&target, "Default", &store_path).unwrap();
        h.run_steps(2);
        h.get_by_label("Save").click();
        h.run_steps(2);
        let disk = options::SavedOptionsStore::load(&store_path);
        assert_eq!(disk.profile_values(&target, "Boss"), Some(delay("7")));
        assert_eq!(disk.profile_values(&target, "Default"), Some(delay("450")), "Default untouched");
        assert_eq!(disk.active_profile(&target), "Default", "saving Boss's options does not pick it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod code_view_tests {
    use super::*;

    /// Draws the code view and returns each painted text with its left and right edge.
    fn painted(lines: &[String]) -> Vec<(String, f32, f32)> {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| code_view(ui, lines));
        out.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in out.shapes {
            if let egui::epaint::Shape::Text(t) = clipped.shape {
                let left = t.pos.x;
                texts.push((t.galley.text().to_string(), left, left + t.galley.rect.width()));
            }
        }
        texts
    }

    #[test]
    fn code_is_left_aligned_with_numbers_in_a_fixed_gutter() {
        let lines: Vec<String> = vec![
            "short".into(),
            "a much longer line of code that goes on".into(),
            "\tindented".into(),
            "x".into(),
        ];
        let texts = painted(&lines);
        let code: Vec<&(String, f32, f32)> = texts
            .iter()
            .filter(|(t, ..)| lines.iter().any(|l| expand_tabs(l) == t.as_str()))
            .collect();
        assert_eq!(code.len(), 4, "{texts:?}");
        // Every code line starts at the same x, whatever its length (no centering).
        let first_left = code[0].1;
        assert!(code.iter().all(|(_, l, _)| (l - first_left).abs() < 0.5), "{code:?}");
        // Numbers end at the same x (right-aligned in the gutter), left of the code.
        let nums: Vec<&(String, f32, f32)> =
            texts.iter().filter(|(t, ..)| ["1", "2", "3", "4"].contains(&t.as_str())).collect();
        assert_eq!(nums.len(), 4, "{texts:?}");
        let right = nums[0].2;
        assert!(nums.iter().all(|(_, _, r)| (r - right).abs() < 0.5), "{nums:?}");
        assert!(right < first_left);
    }
}

impl ScriptsWindow {
    /// What the hands-on course reads (`shell::course`): a search typed or a category picked,
    /// and a script opened for its preview.
    pub fn course_view(&self) -> (bool, bool) {
        let searched = !self.filter.query.trim().is_empty() || self.filter.category.is_some()
            || self.browser.browse.goal != Goal::All || self.browser.browse.source.is_some()
            || self.browser.browse.creator.is_some();
        (searched, self.selected.is_some())
    }
}

#[cfg(test)]
impl ScriptsWindow {
    /// The library page in a window of its own, for tests of the library and its approvals.
    pub(crate) fn show(&mut self, ctx: &Context) {
        self.background(ctx);
        if !self.open {
            self.question.close(&self.bot);
            return;
        }
        self.tick(ctx);
        let mut open = self.open;
        crate::show_detached_window_sized(ctx, "library_page", "Farm", [860.0, 580.0], Some([600.0, 380.0]), &mut open, |ui| {
            self.run_bar(ui);
            self.question(ui);
            self.status_line(ui);
            self.library_page(ui);
        });
        self.open = open;
        if !open {
            self.question.close(&self.bot);
        }
    }

    pub(crate) fn fixture_search(&mut self, query: &str) {
        self.filter.query = query.into();
        self.refilter_if_needed();
    }

    pub(crate) fn fixture_browse_position(&self) -> (String, Goal, Option<Story>, Option<usize>) {
        (self.filter.query.clone(), self.browser.browse.goal, self.browser.browse.story, self.selected)
    }

    pub(crate) fn fixture_catalog(&mut self) {
        let mut lib = Library::read_only_from(&self.root, self.bundled.as_deref()).unwrap();
        self.browser.catalog = Catalog::attach(&mut lib);
        self.load = LoadState::Ready(Box::new(lib));
        self.refilter_if_needed();
    }

    pub(crate) fn fixture_editions(&mut self) -> (usize, String, String) {
        self.browser.browse = Default::default();
        self.filter = Default::default();
        self.refilter_if_needed();
        let group = self.browser.groups.iter().filter(|g| g.versions.len() > 1)
            .max_by_key(|g| g.versions.len()).expect("a comparable version");
        let [first, other, ..] = group.versions.as_slice() else { unreachable!() };
        let LoadState::Ready(lib) = &self.load else { unreachable!() };
        let entry = &lib.entries[*other].entry;
        let result = (*other, entry.original_path.rsplit('/').next().unwrap().to_owned(), entry.path.clone());
        self.select(*first);
        result
    }

    pub(crate) fn preview_local_skua(&mut self, path: &std::path::Path) {
        let mut lib = Library::read_only(&self.root).unwrap();
        let i = lib.entries.iter().position(|item| lib.file_path(&item.entry) == path).unwrap();
        self.filter.format = Some(ScriptFormat::SkuaCs);
        self.filter.query = lib.entries[i].entry.title.clone();
        self.browser.catalog = Catalog::attach(&mut lib);
        self.load = LoadState::Ready(Box::new(lib));
        self.refilter_if_needed();
        self.select(i);
    }

    /// Reads the bundled bots from `dir`, as the app reads its own (pictures and tests run
    /// outside an app bundle). Takes effect at the next load.
    pub(crate) fn use_bundled(&mut self, dir: PathBuf) {
        self.bundled = Some(dir);
        self.load = LoadState::NotStarted;
    }
}

#[cfg(test)]
impl ScriptsWindow {
    /// True while the library is still being read on its thread (pictures wait for it).
    pub(crate) fn is_loading(&self) -> bool {
        self.open && matches!(self.load, LoadState::NotStarted | LoadState::Loading(_))
    }

    pub(crate) fn remember_test_script(&mut self, title: String, path: PathBuf, format: ScriptFormat) {
        self.remember_last_script(title, path, format);
    }

    pub(crate) fn queue_test_restart(&mut self, path: PathBuf, record: CsRecord) {
        let stopped = skua::stop_skua_script(&self.bot, "Restarting with saved options");
        if stopped {
            self.pending_restart = Some(PendingCsRestart {
                path,
                record,
                permit_trade: true,
                requested_at: Instant::now(),
            });
        }
    }

    pub(crate) fn has_pending_restart(&self) -> bool {
        self.pending_restart.is_some()
    }

    pub(crate) fn test_status(&self) -> Option<&(bool, String)> {
        self.status.as_ref()
    }
}

#[cfg(test)]
mod relogin_box_tests {
    use super::*;

    #[test]
    fn each_file_keeps_its_box_and_a_running_one_shows_its_run() {
        let (a, b) = (PathBuf::from("a.cs"), PathBuf::from("b.cs"));
        let mut ticked = HashSet::new();
        set_relogin_box(&mut ticked, &a, true);
        set_relogin_box(&mut ticked, &b, true);
        assert_eq!(relogin_box(&ticked, &a, None), (true, true));
        set_relogin_box(&mut ticked, &b, false);
        assert_eq!(relogin_box(&ticked, &a, None), (true, true));
        let run = skua::SkuaRelogin { path: a.clone(), on: false, open: false };
        assert_eq!(relogin_box(&ticked, &a, Some(&run)), (false, false));
        assert_eq!(relogin_box(&ticked, &b, Some(&run)), (false, true));
    }

    #[test]
    fn last_script_persists_per_account_across_windows() {
        let dir = std::env::temp_dir().join(format!("bq-scripts-last-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("scripts.json");
        let cs_path = dir.join("Farm.cs");
        let gbot_path = dir.join("Gold.gbot");
        std::fs::write(&cs_path, "// cs").unwrap();
        std::fs::write(&gbot_path, "{}").unwrap();

        let bot_a = Bot::new();
        bot_a.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            username: "Alice".into(),
            ..Default::default()
        });
        let mut w_a = ScriptsWindow::with_paths(bot_a.clone(), dir.clone(), state_path.clone());
        w_a.remember_last_script("Farm One".into(), cs_path.clone(), ScriptFormat::SkuaCs);
        assert!(w_a.has_last_script());
        assert_eq!(w_a.last_script_label().as_deref(), Some("Farm One"));

        // Different account on a second window must NOT see Alice's last script.
        let bot_b = Bot::new();
        bot_b.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            username: "Bob".into(),
            ..Default::default()
        });
        let mut w_b = ScriptsWindow::with_paths(bot_b.clone(), dir.clone(), state_path.clone());
        assert!(!w_b.has_last_script());
        w_b.remember_last_script("Gold Bot".into(), gbot_path.clone(), ScriptFormat::Gbot);

        // Fresh window logged in as Alice restores Farm One.
        let w_a2 = ScriptsWindow::with_paths(bot_a, dir.clone(), state_path.clone());
        assert!(w_a2.has_last_script());
        assert_eq!(w_a2.last_script_label().as_deref(), Some("Farm One"));

        // Fresh window logged in as Bob restores Gold Bot.
        let w_b2 = ScriptsWindow::with_paths(bot_b, dir.clone(), state_path);
        assert!(w_b2.has_last_script());
        assert_eq!(w_b2.last_script_label().as_deref(), Some("Gold Bot"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn armed_start_fires_once_after_login_for_matching_account() {
        let dir = std::env::temp_dir().join(format!("bq-armed-fire-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("scripts.json");
        let gbot_path = dir.join("Gold.gbot");
        let gbot_raw = r#"{"Commands":{"$values":[]}}"#;
        std::fs::write(&gbot_path, gbot_raw).unwrap();

        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), state_path.clone());
        // Pre-approve this exact gbot so unattended start runs without a review dialog.
        let report = risk::analyze_gbot_from(gbot_raw, &gbot_path);
        w.state.approve(&report.approval_key);
        assert!(w.save_state());

        let alice_hash = grimlite_bot::engine::run_record::account_hash("Alice").unwrap();
        w.last_scripts
            .set(
                &alice_hash,
                last_script::LastScript {
                    title: "Gold Bot".into(),
                    path: gbot_path,
                    format: ScriptFormat::Gbot,
                },
                &w.last_scripts_path,
            )
            .unwrap();

        let ctx = Context::default();
        w.arm_last_script(alice_hash, Instant::now());
        // Before login it stays armed and emits no requests.
        w.poll_armed_start(&ctx);
        assert!(w.is_armed());
        assert!(w.requests.is_empty());

        // Login with map still loading stays armed.
        bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            username: "Alice".into(),
            map: "battleon".into(),
            map_loading: true,
            ..Default::default()
        });
        w.poll_armed_start(&ctx);
        assert!(w.is_armed());
        assert!(w.requests.is_empty());

        // Once map is loaded it fires exactly once and disarms.
        bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            username: "Alice".into(),
            map: "battleon".into(),
            map_loading: false,
            ..Default::default()
        });
        w.poll_armed_start(&ctx);
        assert!(!w.is_armed());
        assert_eq!(w.requests.len(), 1);
        assert!(w.pending.is_none());

        // Subsequent poll does not fire again.
        w.poll_armed_start(&ctx);
        assert_eq!(w.requests.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn armed_start_never_fires_for_another_account() {
        let dir = std::env::temp_dir().join(format!("bq-armed-wrong-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("scripts.json");
        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), state_path);
        let alice_hash = grimlite_bot::engine::run_record::account_hash("Alice").unwrap();
        w.arm_last_script(alice_hash, Instant::now());

        bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            username: "Bob".into(),
            map: "battleon".into(),
            map_loading: false,
            ..Default::default()
        });
        w.poll_armed_start(&Context::default());
        assert!(!w.is_armed());
        assert!(w.requests.is_empty());
        assert!(w.status.as_ref().is_some_and(|(ok, m)| !ok && m.contains("different account")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn armed_cs_start_refuses_changed_approval_without_review() {
        let dir = std::env::temp_dir().join(format!("bq-armed-cs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("scripts.json");
        let cs_path = dir.join("Farm.cs");
        std::fs::write(&cs_path, "// unapproved skua script\npublic class Farm {}\n").unwrap();

        let bot = Bot::new();
        bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            username: "Alice".into(),
            map: "battleon".into(),
            map_loading: false,
            ..Default::default()
        });
        let mut w = ScriptsWindow::with_paths(bot, dir.clone(), state_path);
        let alice_hash = grimlite_bot::engine::run_record::account_hash("Alice").unwrap();
        w.last_scripts
            .set(
                &alice_hash,
                last_script::LastScript {
                    title: "Farm".into(),
                    path: cs_path,
                    format: ScriptFormat::SkuaCs,
                },
                &w.last_scripts_path,
            )
            .unwrap();
        w.arm_last_script(alice_hash, Instant::now());
        w.poll_armed_start(&Context::default());

        assert!(!w.is_armed());
        assert!(w.pending.is_none(), "unattended start must never open a review window");
        assert!(w.requests.is_empty());
        assert!(w.status.as_ref().is_some_and(|(ok, m)| !ok && m.contains("Not started:")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn armed_start_expires_after_deadline() {
        let dir = std::env::temp_dir().join(format!("bq-armed-exp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("scripts.json"));
        let alice_hash = grimlite_bot::engine::run_record::account_hash("Alice").unwrap();
        w.arm_last_script(alice_hash, Instant::now() - ARMED_START_TIMEOUT - Duration::from_secs(1));
        w.poll_armed_start(&Context::default());
        assert!(!w.is_armed());
        assert!(w.status.as_ref().is_some_and(|(ok, m)| !ok && m.contains("timed out")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn armed_start_skips_when_bot_running() {
        let dir = std::env::temp_dir().join(format!("bq-armed-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bot = Bot::new();
        let mut w = ScriptsWindow::with_paths(bot.clone(), dir.clone(), dir.join("scripts.json"));
        let alice_hash = grimlite_bot::engine::run_record::account_hash("Alice").unwrap();
        w.arm_last_script(alice_hash, Instant::now());
        bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            username: "Alice".into(),
            map: "battleon".into(),
            map_loading: false,
            ..Default::default()
        });
        let mut cfg = grimlite_bot::gbot::BotConfig::default();
        cfg.commands.push(grimlite_bot::gbot::BotCommand::Delay { ms: 5_000 });
        bot.runner.load_script(
            "Busy".into(),
            cfg,
            None,
            None,
            grimlite_bot::script_library::gate::Provenance::Owner,
        );
        bot.try_start_bot().expect("starts busy bot");
        w.poll_armed_start(&Context::default());
        assert!(!w.is_armed());
        assert!(w.requests.is_empty());
        bot.runner.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn armed_start_disarms_when_account_refused() {
        let dir = std::env::temp_dir().join(format!("bq-armed-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bot = Bot::new();
        bot.relogin.block("account disabled");
        let mut w = ScriptsWindow::with_paths(bot, dir.clone(), dir.join("scripts.json"));
        let alice_hash = grimlite_bot::engine::run_record::account_hash("Alice").unwrap();
        w.arm_last_script(alice_hash, Instant::now());
        w.poll_armed_start(&Context::default());
        assert!(!w.is_armed());
        assert!(w.requests.is_empty());
        assert!(w.status.as_ref().is_some_and(|(ok, m)| !ok && m.contains("Not started:")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
