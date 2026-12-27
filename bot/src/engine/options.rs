//! Grimlite-Li game options (`OptionsManager`) enforced safely on a background worker thread.

use crate::gbot::BotConfig;
use parking_lot::RwLock;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

/// Target AQW stage dimensions for cached Lag Killer wallpapers.
pub const LAG_KILLER_WIDTH: u32 = 960;
pub const LAG_KILLER_HEIGHT: u32 = 550;

/// Stage FPS cap automatically enforced on logged-in background tabs and Low Resource Mode tabs
/// (4 FPS = 250 ms/frame: 6x-7.5x less AVM2 CPU while keeping bot/Maid/socket latency snappy).
pub const LOW_RESOURCE_FPS: i32 = 4;

/// The game frame rate a tab starts with unless the player saved another (Options >
/// Performance). 24 rather than 30: a fifth fewer frames for the same game, and less CPU.
pub const DEFAULT_FPS: i32 = 24;

/// The lowest and highest frame rates the FPS setting takes (the Game Options slider's range).
pub const FPS_RANGE: std::ops::RangeInclusive<i32> = 10..=60;

static NEW_TAB_FPS: AtomicI32 = AtomicI32::new(DEFAULT_FPS);

/// Sets the frame rate new tabs start with (the player's saved FPS cap), within `FPS_RANGE`.
pub fn set_new_tab_fps(fps: i32) {
    NEW_TAB_FPS.store(
        fps.clamp(*FPS_RANGE.start(), *FPS_RANGE.end()),
        Ordering::Release,
    );
}

/// The frame rate new tabs start with: `DEFAULT_FPS` until `set_new_tab_fps` is called.
pub fn new_tab_fps() -> i32 {
    NEW_TAB_FPS.load(Ordering::Acquire)
}

static CUSTOM_CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Overrides the base cache directory on platforms where `dirs::cache_dir()` is unavailable (Android).
pub fn set_cache_dir(dir: PathBuf) {
    let _ = CUSTOM_CACHE_DIR.set(dir);
}

/// Persistent app data directory (`BeastQuest`) across Desktop and Android. macOS keeps the cache
/// folder it always had. On Linux cleaners empty `~/.cache`, so saved accounts and hotkeys live
/// in the data folder there.
pub fn app_data_dir() -> PathBuf {
    let system = if cfg!(target_os = "linux") {
        dirs::data_dir().or_else(dirs::cache_dir)
    } else {
        dirs::cache_dir().or_else(dirs::data_dir)
    };
    CUSTOM_CACHE_DIR
        .get()
        .cloned()
        .or(system)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("BeastQuest")
}

/// Persistent cache path for the cropped & resized Lag Killer wallpaper.
pub fn lag_killer_cache_path() -> PathBuf {
    app_data_dir().join("lag_killer_wallpaper.jpg")
}

/// The kinds of picture a Lag Killer wallpaper may be. Anything else (a Flash movie, a
/// WebP, a text file renamed `.png`) never reaches the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureKind {
    Png,
    Jpeg,
    Gif,
}

impl PictureKind {
    pub fn name(self) -> &'static str {
        match self {
            PictureKind::Png => "PNG",
            PictureKind::Jpeg => "JPEG",
            PictureKind::Gif => "GIF",
        }
    }

    fn format(self) -> image::ImageFormat {
        match self {
            PictureKind::Png => image::ImageFormat::Png,
            PictureKind::Jpeg => image::ImageFormat::Jpeg,
            PictureKind::Gif => image::ImageFormat::Gif,
        }
    }
}

/// What a file is by its first bytes, never by its name: a PNG (`89 50 4E 47 0D 0A 1A 0A`),
/// a JPEG (`FF D8 FF`) or a GIF (`GIF87a`, `GIF89a`). The host SWF makes the same check
/// before it loads a wallpaper (`host/as3/grimoire/game/Settings.as`, `PictureKind`).
pub fn picture_kind(bytes: &[u8]) -> Option<PictureKind> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(PictureKind::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(PictureKind::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(PictureKind::Gif)
    } else {
        None
    }
}

/// Whether bytes are a Flash movie (`FWS`, `CWS` or `ZWS`), for a plainer refusal.
fn is_flash_movie(bytes: &[u8]) -> bool {
    [b"FWS", b"CWS", b"ZWS"].iter().any(|sig| bytes.starts_with(*sig))
}

/// The plain refusal for bytes that are not a picture this app shows.
pub fn not_a_picture(bytes: &[u8]) -> String {
    if is_flash_movie(bytes) {
        "That file is a Flash movie (SWF), not a picture, so it was not used. Pick a PNG, JPEG or GIF.".to_string()
    } else {
        "That file is not a PNG, JPEG or GIF picture, so it was not used.".to_string()
    }
}

/// The largest picture file the wallpaper picker reads (a photo straight off a camera fits).
pub const MAX_PICKED_PICTURE_BYTES: u64 = 64 * 1024 * 1024;
/// The largest wallpaper sent to the game. The cached wallpaper is a 960x550 JPEG, a few
/// hundred KB; the host refuses anything larger than this whoever sends it.
pub const MAX_WALLPAPER_BYTES: usize = 8 * 1024 * 1024;

/// Reads at most `limit` bytes of `path`, refusing a larger file with a plain message.
fn read_capped(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open the picture: {e}"))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read the picture: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "That picture is larger than {} MB, so it was not used.",
            limit / (1024 * 1024)
        ));
    }
    Ok(bytes)
}

/// The wallpaper file's bytes, ready to send to the game: only a PNG, JPEG or GIF by content,
/// at most [`MAX_WALLPAPER_BYTES`]. The worker calls this every time it sends the wallpaper, so
/// a cache file swapped for anything else is refused before it leaves Rust.
pub fn read_lag_killer_picture(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = read_capped(path, MAX_WALLPAPER_BYTES as u64)?;
    if picture_kind(&bytes).is_none() {
        return Err(not_a_picture(&bytes));
    }
    Ok(bytes)
}

/// Center-crops & resizes `src` to `960×550` (AQW stage aspect ratio) and saves it to the
/// persistent app cache so it loads instantly on subsequent launches and across tabs.
///
/// `src` is used only when its content is a PNG, JPEG or GIF (whatever its name says), and it
/// is decoded as that kind only. The cache holds a fresh JPEG of its pixels, so nothing else
/// from the picked file reaches the game.
pub fn prepare_lag_killer_wallpaper(src: &Path) -> Result<PathBuf, String> {
    prepare_lag_killer_wallpaper_to(src, lag_killer_cache_path())
}

/// [`prepare_lag_killer_wallpaper`] writing to `dest` (tests use a temporary folder).
pub fn prepare_lag_killer_wallpaper_to(src: &Path, dest: PathBuf) -> Result<PathBuf, String> {
    let bytes = read_capped(src, MAX_PICKED_PICTURE_BYTES)?;
    let kind = picture_kind(&bytes).ok_or_else(|| not_a_picture(&bytes))?;
    let img = image::load_from_memory_with_format(&bytes, kind.format())
        .map_err(|e| format!("That file starts like a {} picture but could not be read as one: {e}", kind.name()))?;
    let fitted = img.resize_to_fill(
        LAG_KILLER_WIDTH,
        LAG_KILLER_HEIGHT,
        image::imageops::FilterType::Lanczos3,
    );
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create cache dir: {e}"))?;
    }
    fitted
        .to_rgb8()
        .save_with_format(&dest, image::ImageFormat::Jpeg)
        .map_err(|e| format!("Failed to save cached wallpaper: {e}"))?;
    Ok(dest)
}

/// Deletes the cached Lag Killer wallpaper from disk if present.
pub fn clear_lag_killer_wallpaper_cache() {
    let _ = std::fs::remove_file(lag_killer_cache_path());
}

/// Canonical AQW server list (shared across Bot Manager Options & Headless login).
pub const AQW_SERVERS: &[&str] = &[
    "Artix",
    "Gravelyn",
    "Yorumi",
    "Espada",
    "Twilly",
    "Twig",
    "Sepulchure",
    "Safiria",
    "Galanoth",
    "Alteon",
    "Swordhaven (EU)",
    "Sir Ver",
    "Yokai (SEA)",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotOptions {
    pub infinite_range: bool,
    pub provoke_monsters: bool,
    pub enemy_magnet: bool,
    pub lag_killer: bool,
    pub lag_killer_image: Option<String>,
    pub lag_killer_image_rev: u64,
    pub hide_players: bool,
    pub disable_animations: bool,
    pub skip_cutscenes: bool,
    pub walk_speed_enabled: bool,
    pub walk_speed: i32,
    pub anti_counter: bool,
    pub follow_enabled: bool,
    pub follow_player: String,
    pub fps: i32,
    /// Where these options came from `OptionsStore::get`: the fields shown over the tab's own
    /// value, and with what. Handed back unchanged, they are not the tab's own setting.
    over: Vec<(OptionField, i32)>,
}

impl Default for BotOptions {
    fn default() -> Self {
        let cached_wallpaper = {
            let p = lag_killer_cache_path();
            p.is_file().then(|| p.to_string_lossy().to_string())
        };
        Self {
            infinite_range: false,
            provoke_monsters: false,
            enemy_magnet: false,
            lag_killer: false,
            lag_killer_image: cached_wallpaper,
            lag_killer_image_rev: 0,
            hide_players: false,
            disable_animations: false,
            skip_cutscenes: false,
            walk_speed_enabled: false,
            walk_speed: 8,
            anti_counter: true,
            follow_enabled: false,
            follow_player: String::new(),
            fps: new_tab_fps(),
            over: Vec::new(),
        }
    }
}

impl BotOptions {
    /// Sets the gameplay options as a `.gbot` names them (the FPS and the wallpaper stay).
    pub fn apply_config(&mut self, cfg: &BotConfig) {
        self.infinite_range = cfg.infinite_attack_range;
        self.provoke_monsters = cfg.provoke_monsters;
        self.enemy_magnet = cfg.enemy_magnet;
        self.lag_killer = cfg.lag_killer;
        self.hide_players = cfg.hide_players;
        self.skip_cutscenes = cfg.skip_cutscenes;
        self.disable_animations = cfg.disable_animations;
        self.walk_speed_enabled = cfg.walk_speed_enabled;
        self.walk_speed = if cfg.walk_speed_enabled {
            cfg.walk_speed.clamp(1, 99)
        } else {
            8
        };
        self.anti_counter = cfg.anti_counter;
        self.follow_enabled = cfg.follow_check && !cfg.follow_name.trim().is_empty();
        self.follow_player = cfg.follow_name.clone();
    }
}

macro_rules! option_fields {
    ($($variant:ident, $field:ident, $read:expr, $write:expr;)+) => {
        /// One option as a number (a switch is 0 or 1), for what shows over a tab's own value.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum OptionField { $($variant),+ }

        impl OptionField {
            pub const ALL: &'static [OptionField] = &[$(OptionField::$variant),+];

            /// Its name in `BotOptions` and in the control protocol.
            pub fn name(self) -> &'static str {
                match self { $(OptionField::$variant => stringify!($field)),+ }
            }

            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|f| f.name() == name)
            }

            /// Whether it is a number (walk speed, FPS), not a switch.
            pub fn is_number(self) -> bool {
                matches!(self, OptionField::WalkSpeed | OptionField::Fps)
            }

            pub fn read(self, options: &BotOptions) -> i32 {
                match self { $(OptionField::$variant => $read(options.$field)),+ }
            }

            pub fn write(self, options: &mut BotOptions, value: i32) {
                match self { $(OptionField::$variant => options.$field = $write(value)),+ }
            }
        }
    };
}

option_fields! {
    InfiniteRange, infinite_range, i32::from, is_on;
    ProvokeMonsters, provoke_monsters, i32::from, is_on;
    EnemyMagnet, enemy_magnet, i32::from, is_on;
    LagKiller, lag_killer, i32::from, is_on;
    HidePlayers, hide_players, i32::from, is_on;
    DisableAnimations, disable_animations, i32::from, is_on;
    SkipCutscenes, skip_cutscenes, i32::from, is_on;
    WalkSpeedEnabled, walk_speed_enabled, i32::from, is_on;
    WalkSpeed, walk_speed, i32::from, i32::from;
    AntiCounter, anti_counter, i32::from, is_on;
    Fps, fps, i32::from, i32::from;
}

fn is_on(value: i32) -> bool {
    value != 0
}

/// Off while a relogin goes on: the login screen needs the whole game drawn.
const PAUSED_VISUALS: [OptionField; 3] =
    [OptionField::LagKiller, OptionField::HidePlayers, OptionField::DisableAnimations];

/// The game's own walk speed.
pub const NORMAL_WALK_SPEED: i32 = 8;

/// An option a control connection keeps at a value (`options.hold`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hold {
    pub field: OptionField,
    pub value: i32,
    /// The control connection that holds it.
    pub session: u64,
    /// Tells this hold from a later one on the same option (`undo_hold`).
    serial: u64,
}

/// What one `OptionsStore::hold` put in place, and what was there before.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HoldUndo {
    serial: u64,
    before: Vec<(OptionField, Option<Hold>)>,
}

/// Why nothing was held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldRefusal {
    /// Another control connection holds it.
    Taken(&'static str),
    /// The owner changed it by hand while this connection held it: it stays the owner's.
    OwnersChoice(&'static str),
}

/// The tab's own options, and what shows over them for now.
#[derive(Default)]
struct Layers {
    own: BotOptions,
    holds: Vec<Hold>,
    last_serial: u64,
    /// What the owner took back by hand, and from which connection.
    taken_back: Vec<(OptionField, u64)>,
    /// How many `VisualsPause` are alive.
    pauses: u32,
}

impl Layers {
    fn shown(&self) -> BotOptions {
        let mut shown = self.own.clone();
        for hold in &self.holds {
            hold.field.write(&mut shown, hold.value);
            shown.over.push((hold.field, hold.value));
        }
        if self.pauses > 0 {
            for field in PAUSED_VISUALS {
                field.write(&mut shown, 0);
                shown.over.retain(|(f, _)| *f != field);
                shown.over.push((field, 0));
            }
        }
        shown
    }

    /// Takes `options` as the tab's own, except what was only showing over it when they were
    /// read and was not changed since.
    fn set(&mut self, mut options: BotOptions) {
        for (field, value) in std::mem::take(&mut options.over) {
            if field.read(&options) == value {
                field.write(&mut options, field.read(&self.own));
            }
        }
        self.own = options;
    }

    fn may_hold(&self, session: u64, field: OptionField) -> Result<(), HoldRefusal> {
        if self.holds.iter().any(|h| h.field == field && h.session != session) {
            return Err(HoldRefusal::Taken(field.name()));
        }
        if self.taken_back.contains(&(field, session)) {
            return Err(HoldRefusal::OwnersChoice(field.name()));
        }
        Ok(())
    }

    /// The owner changed `fields` by hand: nothing holds them any more.
    fn take_back(&mut self, fields: &[OptionField]) {
        let taken = &mut self.taken_back;
        self.holds.retain(|hold| {
            let keep = !fields.contains(&hold.field);
            if !keep {
                taken.push((hold.field, hold.session));
            }
            keep
        });
    }
}

/// Lag Killer, Hide Players and Disable Animations stay off until this is dropped
/// (`OptionsStore::pause_visuals`), whichever way that comes. The tab's own settings are kept,
/// and may change meanwhile.
pub struct VisualsPause(std::sync::Arc<OptionsStore>);

impl Drop for VisualsPause {
    fn drop(&mut self) {
        self.0.inner.write().pauses -= 1;
    }
}

/// Unified single-source-of-truth Game Options engine shared by the standalone Game Options
/// window, Bot Manager's Options tab, Hotkeys, and `BotRunner`.
///
/// Gameplay options are initialized once when a `.gbot` is loaded and remain live in whatever
/// state the user leaves them checked across bot start/stop cycles.
#[derive(Default)]
pub struct OptionsStore {
    inner: RwLock<Layers>,
    low_resource_mode: AtomicBool,
    inactive_tab: AtomicBool,
}

impl OptionsStore {
    /// The options in force.
    pub fn get(&self) -> BotOptions {
        self.inner.read().shown()
    }

    /// The tab's own options, without what only shows over them for now.
    pub fn own(&self) -> BotOptions {
        self.inner.read().own.clone()
    }

    pub fn set(&self, opts: BotOptions) {
        self.inner.write().set(opts);
    }

    /// Changes the tab's own options; returns the options in force.
    pub fn update(&self, f: impl FnOnce(&mut BotOptions)) -> BotOptions {
        let mut guard = self.inner.write();
        f(&mut guard.own);
        guard.shown()
    }

    /// `set` for a change the owner made by hand (a window, a hotkey, the game's own menu). It
    /// wins: an option the owner changed is held by nobody any more.
    pub fn set_by_owner(&self, opts: BotOptions) {
        let mut layers = self.inner.write();
        let changed: Vec<OptionField> = OptionField::ALL
            .iter()
            .copied()
            .filter(|field| {
                let before = opts.over.iter().find(|(f, _)| f == field).map_or_else(
                    || field.read(&layers.own),
                    |(_, value)| *value,
                );
                field.read(&opts) != before
            })
            .collect();
        layers.set(opts);
        layers.take_back(&changed);
    }

    /// Keeps options at `values` for control connection `session`, over whatever the tab's own
    /// setting is or becomes, until released. All of them or none.
    /// The answer takes it back (`undo_hold`).
    pub fn hold(
        &self,
        session: u64,
        values: &[(OptionField, i32)],
    ) -> Result<HoldUndo, HoldRefusal> {
        let mut layers = self.inner.write();
        for (field, _) in values {
            layers.may_hold(session, *field)?;
        }
        layers.last_serial += 1;
        let serial = layers.last_serial;
        let mut before = Vec::with_capacity(values.len());
        for (field, value) in values {
            before.push((*field, layers.holds.iter().find(|h| h.field == *field).copied()));
            layers.holds.retain(|h| h.field != *field);
            layers.holds.push(Hold { field: *field, value: *value, session, serial });
        }
        Ok(HoldUndo { serial, before })
    }

    /// Takes one `hold` back: what was held before it is held again. A hold that ended or was
    /// replaced since is left as it is.
    pub fn undo_hold(&self, undo: &HoldUndo) {
        let mut layers = self.inner.write();
        for (field, before) in &undo.before {
            let Some(at) = layers.holds.iter().position(|h| h.field == *field && h.serial == undo.serial) else {
                continue;
            };
            match before {
                Some(before) => layers.holds[at] = *before,
                None => {
                    layers.holds.remove(at);
                }
            }
        }
    }

    /// The value to send when a game call sets `field` directly to `wanted` while it is held;
    /// `None` when nothing holds it.
    pub fn held_for_call(&self, field: OptionField, wanted: i32) -> Option<i32> {
        // Low Resource Mode and the background pace turn Lag Killer on whatever it is set to.
        let paced = field == OptionField::LagKiller && (self.is_low_resource_mode() || self.is_inactive_tab());
        let layers = self.inner.read();
        let held = layers.holds.iter().find(|h| h.field == field)?.value;
        // A relogin's pause beats a hold.
        if layers.pauses > 0 && PAUSED_VISUALS.contains(&field) {
            return Some(0);
        }
        Some(if paced { held.max(wanted) } else { held })
    }

    /// The walk speed to send when a game call sets it directly while it, or whether it is
    /// changed at all, is held.
    pub fn held_walk_speed(&self, wanted: i32) -> Option<i32> {
        let layers = self.inner.read();
        let held = |field| layers.holds.iter().find(|h| h.field == field).map(|h| h.value);
        match (held(OptionField::WalkSpeedEnabled), held(OptionField::WalkSpeed)) {
            (None, None) => None,
            (Some(0), _) => Some(NORMAL_WALK_SPEED),
            (_, speed) => Some(speed.unwrap_or(wanted)),
        }
    }

    /// A script helper or plugin set `field` by a direct game call: while a hold shows over it,
    /// that becomes the tab's own value, which shows when the hold ends.
    pub fn note_call(&self, field: OptionField, wanted: i32) {
        let mut layers = self.inner.write();
        if layers.holds.iter().any(|h| h.field == field) {
            field.write(&mut layers.own, wanted);
        }
    }

    /// The owner picked `values` by hand: they become the tab's own and end any hold on them.
    pub fn owner_picks(&self, values: &[(OptionField, i32)]) {
        let mut layers = self.inner.write();
        for (field, value) in values {
            field.write(&mut layers.own, *value);
            layers.take_back(&[*field]);
        }
    }

    /// Ends `session`'s holds on `fields` (`None`: all of them); the tab's own settings show
    /// again. Returns what was released.
    pub fn release(&self, session: u64, fields: Option<&[OptionField]>) -> Vec<OptionField> {
        self.drop_holds(|h| h.session == session && fields.is_none_or(|f| f.contains(&h.field)))
    }

    /// Ends every hold (a run ended); an option the owner took back may be held again.
    pub fn release_all(&self) -> Vec<OptionField> {
        let mut layers = self.inner.write();
        layers.taken_back.clear();
        layers.holds.drain(..).map(|h| h.field).collect()
    }

    fn drop_holds(&self, ends: impl Fn(&Hold) -> bool) -> Vec<OptionField> {
        let mut layers = self.inner.write();
        let (ended, kept) = layers.holds.drain(..).partition(|h| ends(h));
        layers.holds = kept;
        let ended: Vec<Hold> = ended;
        ended.into_iter().map(|h| h.field).collect()
    }

    pub fn holds(&self) -> Vec<Hold> {
        self.inner.read().holds.clone()
    }

    /// Turns the options that hide parts of the game off until the answer is dropped.
    pub fn pause_visuals(self: &std::sync::Arc<Self>) -> VisualsPause {
        self.inner.write().pauses += 1;
        VisualsPause(self.clone())
    }

    /// Whether Flash rendering is suspended for this tab (headless-style low resource mode).
    pub fn is_low_resource_mode(&self) -> bool {
        self.low_resource_mode.load(Ordering::Acquire)
    }

    pub fn set_low_resource_mode(&self, enabled: bool) {
        self.low_resource_mode.store(enabled, Ordering::Release);
    }

    /// Whether this tab is currently unfocused/backgrounded behind another active tab.
    pub fn is_inactive_tab(&self) -> bool {
        self.inactive_tab.load(Ordering::Acquire)
    }

    pub fn set_inactive_tab(&self, inactive: bool) {
        self.inactive_tab.store(inactive, Ordering::Release);
    }

    /// Returns whether Lag Killer should be active in Flash: either explicitly toggled by the
    /// user or forced on while Low Resource Mode or inactive-tab suspension is active and the
    /// player is logged in.
    pub fn effective_lag_killer(&self, logged_in: bool) -> bool {
        self.get().lag_killer
            || ((self.is_low_resource_mode() || self.is_inactive_tab()) && logged_in)
    }

    /// Returns the stage FPS to enforce in Flash: automatically throttled to [`LOW_RESOURCE_FPS`]
    /// while Low Resource Mode or inactive-tab suspension is active and the player is logged in,
    /// restoring the user's configured FPS as soon as the tab is focused or exits Low Resource.
    pub fn effective_fps(&self, logged_in: bool) -> i32 {
        let user_fps = self.get().fps.clamp(1, 60);
        if (self.is_low_resource_mode() || self.is_inactive_tab()) && logged_in {
            user_fps.min(LOW_RESOURCE_FPS)
        } else {
            user_fps
        }
    }

    /// Returns `true` if any active runtime gameplay toggle is enabled (for UI badge dot).
    pub fn any_gameplay_active(&self) -> bool {
        let o = self.get();
        o.infinite_range
            || o.provoke_monsters
            || o.enemy_magnet
            || o.lag_killer
            || o.hide_players
            || o.disable_animations
            || o.skip_cutscenes
            || o.walk_speed_enabled
            || o.follow_enabled
    }

    /// Applies gameplay options from a `BotConfig` into the live runtime options (used once when
    /// a `.gbot` is loaded and on live edits from Bot Manager's Options tab).
    /// Preserves persistent preferences (`fps`, `lag_killer_image`, `lag_killer_image_rev`).
    pub fn sync_from_bot_config(&self, cfg: &BotConfig) -> BotOptions {
        let mut layers = self.inner.write();
        layers.own.apply_config(cfg);
        layers.shown()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_from_bot_config_applies_options_once_and_preserves_persistent_prefs() {
        let store = OptionsStore::default();
        store.update(|o| {
            o.fps = 45;
            o.lag_killer_image = Some("wallpaper.jpg".to_string());
            o.lag_killer_image_rev = 3;
        });

        let cfg = BotConfig {
            infinite_attack_range: true,
            provoke_monsters: true,
            enemy_magnet: true,
            lag_killer: true,
            hide_players: true,
            disable_animations: true,
            skip_cutscenes: true,
            walk_speed_enabled: true,
            walk_speed: 20,
            follow_check: true,
            follow_name: "Master".to_string(),
            anti_counter: false,
            ..Default::default()
        };

        let applied = store.sync_from_bot_config(&cfg);
        assert!(applied.infinite_range);
        assert!(applied.provoke_monsters);
        assert!(applied.enemy_magnet);
        assert!(applied.lag_killer);
        assert!(applied.hide_players);
        assert!(applied.disable_animations);
        assert!(applied.skip_cutscenes);
        assert!(applied.walk_speed_enabled);
        assert_eq!(applied.walk_speed, 20);
        assert!(applied.follow_enabled);
        assert_eq!(applied.follow_player, "Master");
        assert!(!applied.anti_counter);
        assert_eq!(applied.fps, 45);
        assert_eq!(applied.lag_killer_image.as_deref(), Some("wallpaper.jpg"));
        assert_eq!(applied.lag_killer_image_rev, 3);
        assert!(store.any_gameplay_active());
    }

    #[test]
    fn sync_from_bot_config_replaces_previous_bot_options_on_new_load() {
        let store = OptionsStore::default();

        let first = BotConfig {
            lag_killer: true,
            provoke_monsters: true,
            walk_speed_enabled: true,
            walk_speed: 24,
            ..Default::default()
        };
        store.sync_from_bot_config(&first);

        let second = BotConfig {
            infinite_attack_range: true,
            ..Default::default()
        };
        let updated = store.sync_from_bot_config(&second);

        assert!(updated.infinite_range);
        assert!(!updated.lag_killer);
        assert!(!updated.provoke_monsters);
        assert!(!updated.walk_speed_enabled);
        assert_eq!(updated.walk_speed, 8);
    }

    #[test]
    fn effective_lag_killer_enables_during_low_resource_and_restores_user_pref() {
        let store = OptionsStore::default();
        assert!(!store.effective_lag_killer(true));

        store.set_low_resource_mode(true);
        assert!(store.effective_lag_killer(true));
        // Keep login/relogin screens visible while logged out.
        assert!(!store.effective_lag_killer(false));

        // Disabling Low Resource restores the user's explicit Lag Killer toggle.
        store.set_low_resource_mode(false);
        assert!(!store.effective_lag_killer(true));

        // Explicit Lag Killer remains active even when Low Resource is off.
        store.update(|o| o.lag_killer = true);
        assert!(store.effective_lag_killer(true));
        assert!(store.effective_lag_killer(false));
    }

    #[test]
    fn effective_lag_killer_enables_for_inactive_tab_when_logged_in() {
        let store = OptionsStore::default();
        assert!(!store.effective_lag_killer(true));

        store.set_inactive_tab(true);
        assert!(store.effective_lag_killer(true));
        assert!(!store.effective_lag_killer(false));

        store.set_inactive_tab(false);
        assert!(!store.effective_lag_killer(true));
    }


    #[test]
    fn new_tabs_start_at_24_fps_or_the_saved_cap_within_the_slider_range() {
        assert_eq!(DEFAULT_FPS, 24);
        assert_eq!(new_tab_fps(), DEFAULT_FPS);
        assert_eq!(BotOptions::default().fps, DEFAULT_FPS);
        set_new_tab_fps(30);
        assert_eq!(BotOptions::default().fps, 30);
        set_new_tab_fps(5);
        assert_eq!(new_tab_fps(), 10);
        set_new_tab_fps(500);
        assert_eq!(new_tab_fps(), 60);
        set_new_tab_fps(DEFAULT_FPS);
        assert_eq!(new_tab_fps(), DEFAULT_FPS);
    }

    #[test]
    fn effective_fps_throttles_low_resource_and_inactive_tabs_when_logged_in() {
        let store = OptionsStore::default();
        store.update(|o| o.fps = 30);
        assert_eq!(store.effective_fps(true), 30);

        store.set_low_resource_mode(true);
        assert_eq!(store.effective_fps(true), LOW_RESOURCE_FPS);
        // Login/relogin screen stays responsive before logging in.
        assert_eq!(store.effective_fps(false), 30);

        store.set_low_resource_mode(false);
        assert_eq!(store.effective_fps(true), 30);

        store.set_inactive_tab(true);
        assert_eq!(store.effective_fps(true), LOW_RESOURCE_FPS);
        assert_eq!(store.effective_fps(false), 30);

        store.set_inactive_tab(false);
        assert_eq!(store.effective_fps(true), 30);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bq-wallpaper-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A small picture of the given kind, made here.
    fn picture(format: image::ImageFormat) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(8, 6, image::Rgb([200, 30, 30]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    #[test]
    fn picture_kind_reads_the_first_bytes_only() {
        assert_eq!(picture_kind(&picture(image::ImageFormat::Png)), Some(PictureKind::Png));
        assert_eq!(picture_kind(&picture(image::ImageFormat::Jpeg)), Some(PictureKind::Jpeg));
        assert_eq!(picture_kind(&picture(image::ImageFormat::Gif)), Some(PictureKind::Gif));
        for not in [&b"FWS\x0a"[..], b"CWS\x0a", b"ZWS\x0d", b"BM6\0\0\0", b"RIFF\0\0\0\0WEBPVP8L", b"GIF8", b"\x89PNG", b""] {
            assert_eq!(picture_kind(not), None, "{not:?}");
        }
    }

    /// The picker: only a PNG, JPEG or GIF by content is used, whatever the file is called, and a
    /// refusal says why in plain words and writes nothing.
    #[test]
    fn only_a_png_jpeg_or_gif_by_content_becomes_the_wallpaper() {
        let dir = temp_dir("pick");
        for (name, bytes, says) in [
            ("movie.png", b"FWS\x0a\x40\0\0\0 a small movie".to_vec(), "Flash movie (SWF)"),
            ("movie.jpg", b"CWS\x0a\x40\0\0\0 a packed movie".to_vec(), "Flash movie (SWF)"),
            ("movie.gif", b"ZWS\x0d\x40\0\0\0 a packed movie".to_vec(), "Flash movie (SWF)"),
            ("notes.png", b"just some text".to_vec(), "not a PNG, JPEG or GIF"),
            ("photo.webp", b"RIFF\x10\0\0\0WEBPVP8L rest".to_vec(), "not a PNG, JPEG or GIF"),
            ("photo.bmp", b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0".to_vec(), "not a PNG, JPEG or GIF"),
            ("empty.png", Vec::new(), "not a PNG, JPEG or GIF"),
        ] {
            let src = dir.join(name);
            std::fs::write(&src, &bytes).unwrap();
            let dest = dir.join(format!("{name}.out.jpg"));
            let err = prepare_lag_killer_wallpaper_to(&src, dest.clone()).unwrap_err();
            assert!(err.contains(says), "{name}: {err}");
            assert!(!dest.exists(), "{name} was written");
        }
        // A file that starts like a picture but is not one is refused too.
        let src = dir.join("broken.png");
        std::fs::write(&src, [&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A][..], b"not really"].concat()).unwrap();
        let err = prepare_lag_killer_wallpaper_to(&src, dir.join("broken.out.jpg")).unwrap_err();
        assert!(err.contains("could not be read as one"), "{err}");
        // Real pictures, under names that say otherwise, come out as a fresh JPEG at stage size.
        for (name, format) in [
            ("a.jpg", image::ImageFormat::Png),
            ("b.png", image::ImageFormat::Jpeg),
            ("c.png", image::ImageFormat::Gif),
        ] {
            let src = dir.join(name);
            std::fs::write(&src, picture(format)).unwrap();
            let dest = prepare_lag_killer_wallpaper_to(&src, dir.join(format!("{name}.out.jpg"))).unwrap();
            let out = std::fs::read(&dest).unwrap();
            assert_eq!(picture_kind(&out), Some(PictureKind::Jpeg), "{name}");
            let img = image::load_from_memory_with_format(&out, image::ImageFormat::Jpeg).unwrap();
            assert_eq!((img.width(), img.height()), (LAG_KILLER_WIDTH, LAG_KILLER_HEIGHT));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The worker reads the wallpaper through this every time it sends it, so a cache file
    /// swapped for something else is refused before it leaves Rust.
    #[test]
    fn the_wallpaper_file_is_checked_each_time_it_is_sent() {
        let dir = temp_dir("send");
        let path = dir.join("lag_killer_wallpaper.jpg");
        let jpeg = picture(image::ImageFormat::Jpeg);
        std::fs::write(&path, &jpeg).unwrap();
        assert_eq!(read_lag_killer_picture(&path).unwrap(), jpeg);
        std::fs::write(&path, b"FWS\x0a\x40\0\0\0 swapped in").unwrap();
        let err = read_lag_killer_picture(&path).unwrap_err();
        assert!(err.contains("Flash movie"), "{err}");
        let mut huge = jpeg;
        huge.resize(MAX_WALLPAPER_BYTES + 1, 0);
        std::fs::write(&path, &huge).unwrap();
        let err = read_lag_killer_picture(&path).unwrap_err();
        assert!(err.contains("larger than"), "{err}");
        assert!(read_lag_killer_picture(&dir.join("missing.jpg")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
