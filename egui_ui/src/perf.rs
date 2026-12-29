//! BeastQuest performance settings (Options > Performance): what is saved, the Lag Killer
//! presets, the memory warning's threshold decision, and the bridge between the Performance
//! window and the app, which owns the player and applies each change.
//!
//! Everything here is plain logic without the game, so it is unit tested. The app reads the
//! file at startup (`PerfSettings::load`), shares one `PerfBridge` with every tab's window, and
//! drains `PerfBridge::take_actions` once a frame.

use grimlite_bot::options::{DEFAULT_FPS, FPS_RANGE};
use std::path::Path;
use std::sync::Mutex;

/// The file the settings are saved in, next to the client's other settings files.
pub const SETTINGS_FILE: &str = "beastquest-performance.txt";

/// The memory warning's level when none was saved, in MB (below the default 2 GB limit).
pub const DEFAULT_WARN_MB: u32 = 1536;

/// The warning levels and memory limits the window offers, in MB (0 is Off).
pub const MEMORY_CHOICES_MB: [u32; 7] = [0, 1024, 1536, 2048, 3072, 4096, 6144];

/// How much of the window's resolution the game is drawn at (the app's
/// `mugetsu::Performance`, which this crate cannot name).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderScale {
    #[default]
    Full,
    /// 85 % of the window's width and height.
    Balanced,
    /// 70 %.
    Fast,
    /// One pixel per point: a quarter of the pixels on a Retina screen.
    Logical,
}

impl RenderScale {
    pub const ALL: [RenderScale; 4] = [
        RenderScale::Full,
        RenderScale::Balanced,
        RenderScale::Fast,
        RenderScale::Logical,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RenderScale::Full => "Full",
            RenderScale::Balanced => "85%",
            RenderScale::Fast => "70%",
            RenderScale::Logical => "1x Retina",
        }
    }
}

/// One-click Lag Killer: a preset over options that already exist (render scale, the game's
/// animations, other players). It never turns on AQW's own Lag Killer, which hides the game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LagPreset {
    /// Everything shown, every pixel drawn.
    #[default]
    Best,
    /// Animations off, 85 % render scale.
    Balanced,
    /// Animations and other players off, 70 % render scale.
    Low,
}

/// What a `LagPreset` sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresetEffect {
    pub render: RenderScale,
    pub disable_animations: bool,
    pub hide_players: bool,
}

impl LagPreset {
    /// Left to right as the window shows them: the lightest first.
    pub const ALL: [LagPreset; 3] = [LagPreset::Low, LagPreset::Balanced, LagPreset::Best];

    pub fn label(self) -> &'static str {
        match self {
            LagPreset::Low => "Low",
            LagPreset::Balanced => "Balanced",
            LagPreset::Best => "Best",
        }
    }

    fn key(self) -> &'static str {
        match self {
            LagPreset::Low => "low",
            LagPreset::Balanced => "balanced",
            LagPreset::Best => "best",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.key() == key)
    }

    /// The preset the game is set to now, or `None` (shown as Custom) when the current options
    /// match no preset. The last preset picked does not count: the render scale, animations or
    /// players may have changed since (the right-click menu, Game Options, a software GPU's
    /// default). `game` is the tab's animations and players, when the window can read them; without
    /// it the render scale decides, which no two presets share.
    pub fn matching(render: RenderScale, game: Option<GameLook>) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| {
            let effect = preset.effect();
            effect.render == render
                && game.is_none_or(|game| {
                    game.disable_animations == effect.disable_animations
                        && game.hide_players == effect.hide_players
                })
        })
    }

    pub fn effect(self) -> PresetEffect {
        match self {
            LagPreset::Best => PresetEffect {
                render: RenderScale::Full,
                disable_animations: false,
                hide_players: false,
            },
            LagPreset::Balanced => PresetEffect {
                render: RenderScale::Balanced,
                disable_animations: true,
                hide_players: false,
            },
            LagPreset::Low => PresetEffect {
                render: RenderScale::Fast,
                disable_animations: true,
                hide_players: true,
            },
        }
    }
}

/// The game options a preset sets besides the render scale, as a tab has them now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameLook {
    pub disable_animations: bool,
    pub hide_players: bool,
}

/// The performance settings saved in `SETTINGS_FILE`. (The memory limit and the render scale
/// keep their own files, which the right-click menu also writes.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerfSettings {
    /// Memory warning level in MB; 0 is off.
    pub warn_mb: u32,
    /// The game slows down while the window is unfocused, not only while hidden.
    pub slow_in_background: bool,
    /// The frame rate every tab starts with (24, 30 or another within `FPS_RANGE`).
    pub fps_cap: i32,
    /// The last Lag Killer preset picked.
    pub lag_preset: LagPreset,
}

impl Default for PerfSettings {
    fn default() -> Self {
        Self {
            warn_mb: DEFAULT_WARN_MB,
            slow_in_background: true,
            fps_cap: DEFAULT_FPS,
            lag_preset: LagPreset::Best,
        }
    }
}

impl PerfSettings {
    /// Reads `key=value` lines. A missing, unknown or unreadable value keeps its default, so a
    /// file from an older or newer version still loads.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "warn_mb" => {
                    if let Ok(mb) = value.parse::<u32>() {
                        settings.warn_mb = clamp_warn_mb(mb);
                    }
                }
                "slow_in_background" => match value {
                    "true" => settings.slow_in_background = true,
                    "false" => settings.slow_in_background = false,
                    _ => {}
                },
                "fps_cap" => {
                    if let Ok(fps) = value.parse::<i32>() {
                        settings.fps_cap = fps.clamp(*FPS_RANGE.start(), *FPS_RANGE.end());
                    }
                }
                "lag_preset" => {
                    if let Some(preset) = LagPreset::from_key(value) {
                        settings.lag_preset = preset;
                    }
                }
                _ => {}
            }
        }
        settings
    }

    pub fn to_text(&self) -> String {
        format!(
            "warn_mb={}\nslow_in_background={}\nfps_cap={}\nlag_preset={}\n",
            self.warn_mb,
            self.slow_in_background,
            self.fps_cap,
            self.lag_preset.key()
        )
    }

    /// The saved settings, or the defaults when there is no file or it cannot be read.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Writes a temporary file next to `path` and renames it over `path`, so a crash or a full
    /// disk mid-write leaves the old file whole instead of a torn one that loads as defaults.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_whole(path, &self.to_text())
    }
}

/// Writes `text` to a temporary file next to `path` and renames it over `path` (see
/// `PerfSettings::save`).
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = temp_path(path);
    let written = (|| {
        use std::io::Write;
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })()
    .and_then(|()| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// The file the hardware settings are saved in, next to `SETTINGS_FILE`.
pub const HARDWARE_FILE: &str = "beastquest-hardware.txt";

/// A choice that is Auto (what BeastQuest picks without being told, as before these settings
/// existed) unless the player turned it on or off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Toggle {
    #[default]
    Auto,
    On,
    Off,
}

impl Toggle {
    pub const ALL: [Toggle; 3] = [Toggle::Auto, Toggle::On, Toggle::Off];

    /// On or off, with `auto` deciding Auto.
    pub fn resolve(self, auto: bool) -> bool {
        match self {
            Toggle::Auto => auto,
            Toggle::On => true,
            Toggle::Off => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Toggle::Auto => "Auto",
            Toggle::On => "On",
            Toggle::Off => "Off",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Toggle::Auto => "auto",
            Toggle::On => "on",
            Toggle::Off => "off",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|toggle| toggle.key() == key)
    }
}

/// How shape edges are smoothed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AntiAliasing {
    /// Flash-style edge smoothing, drawn with the shapes (light on laptops; what AQW is drawn
    /// with since 2.0.0).
    #[default]
    FlashStyle,
    /// Multisampling at the game's Quality (Low 1x, Medium 2x, High 4x): heavier, for a strong
    /// graphics card (the `msaa` switch).
    Msaa,
    /// The CPU renderer (`vello_cpu`) works out each edge's coverage exactly. Only ever what a
    /// run uses (`HardwareInUse`), never a choice: it is not in `ALL` and is never saved.
    Analytic,
}

impl AntiAliasing {
    pub const ALL: [AntiAliasing; 2] = [AntiAliasing::FlashStyle, AntiAliasing::Msaa];

    pub fn label(self) -> &'static str {
        match self {
            AntiAliasing::FlashStyle => "Flash-style",
            AntiAliasing::Msaa => "MSAA",
            AntiAliasing::Analytic => "analytic (CPU renderer)",
        }
    }

    fn key(self) -> &'static str {
        match self {
            AntiAliasing::FlashStyle => "flash",
            AntiAliasing::Msaa => "msaa",
            // Never saved: a setting that somehow holds it is saved as the default.
            AntiAliasing::Analytic => AntiAliasing::FlashStyle.key(),
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|aa| aa.key() == key)
    }
}

/// The hardware settings saved in `HARDWARE_FILE`. Every one takes effect when BeastQuest next
/// starts (`HardwareView::needs_restart`). The defaults are what BeastQuest did before they
/// existed, so an install that never changes them runs exactly as before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HardwareSettings {
    /// The graphics adapter to use, by its name (`GpuInfo::name`); `None` is Auto, the
    /// power-preference pick. A name no longer there falls back to Auto.
    pub gpu: Option<String>,
    /// Pictures recorded on their own thread. Auto: on with frame interpolation on Windows.
    pub render_thread: Toggle,
    /// Frames submitted and shown from their own thread. Auto: on on Windows.
    pub present_thread: Toggle,
    /// Worker threads; 0 is one per core. `BEASTQUEST_WORKER_THREADS` still wins when set.
    pub worker_threads: u32,
    pub anti_aliasing: AntiAliasing,
}

impl HardwareSettings {
    /// Reads `key=value` lines; a missing, unknown or unreadable value keeps its default.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "gpu" => settings.gpu = (!value.is_empty() && value != "auto").then(|| value.to_owned()),
                "render_thread" => {
                    if let Some(toggle) = Toggle::from_key(value) {
                        settings.render_thread = toggle;
                    }
                }
                "present_thread" => {
                    if let Some(toggle) = Toggle::from_key(value) {
                        settings.present_thread = toggle;
                    }
                }
                "worker_threads" => {
                    if let Ok(count) = value.parse::<u32>() {
                        settings.worker_threads = count.min(MAX_WORKER_THREADS);
                    }
                }
                "anti_aliasing" => {
                    if let Some(aa) = AntiAliasing::from_key(value) {
                        settings.anti_aliasing = aa;
                    }
                }
                _ => {}
            }
        }
        settings
    }

    pub fn to_text(&self) -> String {
        // (A name is one line: a line break in one could not be read back.)
        let gpu = self.gpu.as_deref().map_or("auto".to_owned(), |name| name.replace(['\n', '\r'], " "));
        format!(
            "gpu={gpu}\nrender_thread={}\npresent_thread={}\nworker_threads={}\nanti_aliasing={}\n",
            self.render_thread.key(),
            self.present_thread.key(),
            self.worker_threads,
            self.anti_aliasing.key()
        )
    }

    /// The saved settings, or the defaults when there is no file or it cannot be read.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Saved whole (see `PerfSettings::save`).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_whole(path, &self.to_text())
    }
}

/// The most worker threads that can be saved (a typo cannot start thousands).
pub const MAX_WORKER_THREADS: u32 = 256;

/// What kind of graphics adapter it is (wgpu's device type, which this crate cannot name).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GpuKind {
    /// Its own graphics card.
    Discrete,
    /// Built into the processor, sharing its memory.
    Integrated,
    /// A virtual machine's.
    Virtual,
    /// Drawn by the processor (Microsoft Basic Render Driver, llvmpipe): slowest.
    Software,
    #[default]
    Other,
}

impl GpuKind {
    pub fn label(self) -> &'static str {
        match self {
            GpuKind::Discrete => "Graphics card",
            GpuKind::Integrated => "Built-in graphics",
            GpuKind::Virtual => "Virtual",
            GpuKind::Software => "Software",
            GpuKind::Other => "Other",
        }
    }
}

/// One graphics adapter this computer has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuInfo {
    pub name: String,
    pub kind: GpuKind,
    /// The graphics API it was found through ("Vulkan", "Metal", "DX12").
    pub backend: String,
}

/// What this run really uses, as the app started it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HardwareInUse {
    pub gpu: String,
    pub render_thread: bool,
    pub present_thread: bool,
    pub worker_threads: usize,
    pub anti_aliasing: AntiAliasing,
}

/// The hardware facts and settings the Performance window shows (see `PerfView::hardware`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HardwareView {
    /// As saved now: what the next start uses.
    pub saved: HardwareSettings,
    /// As saved when this run started.
    pub started: HardwareSettings,
    pub in_use: HardwareInUse,
    /// Every adapter found, for the GPU choice.
    pub gpus: Vec<GpuInfo>,
    /// Processor cores (logical).
    pub cores: usize,
    /// The computer's memory, in MB (0 when unknown).
    pub total_memory_mb: u64,
}

impl HardwareView {
    /// A saved change waits for the next start (every hardware setting does).
    pub fn needs_restart(&self) -> bool {
        self.saved != self.started
    }

    /// What this run really uses, in one line.
    pub fn in_use_text(&self) -> String {
        let on = |yes: bool| if yes { "on" } else { "off" };
        let used = &self.in_use;
        format!(
            "In use now: {}; render thread {}, present thread {}; {} worker threads; {} edges.",
            used.gpu,
            on(used.render_thread),
            on(used.present_thread),
            used.worker_threads,
            used.anti_aliasing.label(),
        )
    }

    /// Each choice this run started with that it does not use (the app fell back from it: a
    /// card that could not start, a thread a switch turned off), one line each. A restart does
    /// not change these, so they are said rather than offered a restart.
    pub fn not_as_picked(&self) -> Vec<String> {
        let started = &self.started;
        let used = &self.in_use;
        let on = |yes: bool| if yes { "on" } else { "off" };
        let mut lines = Vec::new();
        if let Some(name) = &started.gpu
            && *name != used.gpu
        {
            lines.push(format!("{name} was picked, but this run uses {}.", used.gpu));
        }
        for (what, picked, running) in [
            ("Render thread", started.render_thread, used.render_thread),
            ("Present thread", started.present_thread, used.present_thread),
        ] {
            if picked != Toggle::Auto && picked.resolve(false) != running {
                lines.push(format!("{what} {} was picked, but it is {} in this run.", picked.label(), on(running)));
            }
        }
        if started.worker_threads != 0 && started.worker_threads as usize != used.worker_threads {
            lines.push(format!(
                "{} worker threads were picked, but this run uses {}.",
                started.worker_threads, used.worker_threads
            ));
        }
        // Analytic edges (the CPU renderer) are never a choice, so no pick was overruled.
        if started.anti_aliasing != used.anti_aliasing && used.anti_aliasing != AntiAliasing::Analytic {
            lines.push(format!(
                "{} edges were picked, but this run uses {}.",
                started.anti_aliasing.label(),
                used.anti_aliasing.label()
            ));
        }
        lines
    }
}

/// Where `PerfSettings::save` writes before the rename: the same folder (a rename only replaces
/// a file atomically within one file system), named per process so two copies of the app never
/// write the same temporary file.
fn temp_path(path: &Path) -> std::path::PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| SETTINGS_FILE.into(), |name| name.to_string_lossy());
    path.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

/// A warning level is off (0) or at least 256 MB: anything lower would warn at startup.
fn clamp_warn_mb(mb: u32) -> u32 {
    if mb == 0 { 0 } else { mb.clamp(256, 65_536) }
}

/// The level the warning really uses (0 when it is off):
///
/// - At a limit of 1 GB or more, a level at or above the limit drops to 90 % of it, so the
///   player hears about it before the limit has to free things.
/// - A limit under 1 GB (the 640 MB free-memory target on a computer without a graphics chip)
///   is a target nearly every session passes, not a ceiling: the level is used as it is, as
///   with no limit, so the default 1.5 GB still tells the player about a runaway session.
pub fn effective_warn_mb(warn_mb: u32, limit_mb: u32) -> u32 {
    if warn_mb == 0 || limit_mb < SMALL_LIMIT_BELOW_MB || warn_mb < limit_mb {
        warn_mb
    } else {
        limit_mb * 9 / 10
    }
}

/// Limits below this (the smallest limit offered, 1 GB) are free-memory targets, which the
/// warning level does not follow (see `effective_warn_mb`).
const SMALL_LIMIT_BELOW_MB: u32 = MEMORY_CHOICES_MB[1];

/// The warning levels the window offers under `limit_mb`, Off (0) first: the fixed choices
/// below a limit of 1 GB or more (three quarters and 90 % of it when none is below it), every
/// one with no limit or a free-memory target under 1 GB; and the level in use, so the
/// dropdown always shows it.
pub fn warn_choices_mb(warn_mb: u32, limit_mb: u32) -> Vec<u32> {
    let mut choices: Vec<u32> = MEMORY_CHOICES_MB
        .into_iter()
        .filter(|&mb| mb == 0 || limit_mb < SMALL_LIMIT_BELOW_MB || mb < limit_mb)
        .collect();
    if limit_mb >= SMALL_LIMIT_BELOW_MB && choices.len() == 1 {
        choices.extend(
            [limit_mb * 3 / 4, limit_mb * 9 / 10]
                .map(clamp_warn_mb)
                .into_iter()
                .filter(|&mb| mb < limit_mb),
        );
    }
    choices.push(effective_warn_mb(warn_mb, limit_mb));
    choices.sort_unstable();
    choices.dedup();
    choices
}

/// Decides when to show the memory warning: once when memory passes the level, and again only
/// after it went back under 90 % of it (a restart, or the limit freeing enough). It never
/// restarts anything itself.
#[derive(Debug)]
pub struct MemoryWarning {
    armed: bool,
}

impl Default for MemoryWarning {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryWarning {
    /// Armed: the first crossing warns.
    pub const fn new() -> Self {
        Self { armed: true }
    }

    /// Called with each new reading; returns whether to show the warning now.
    pub fn update(&mut self, now_mb: u64, warn_mb: u32) -> bool {
        if warn_mb == 0 {
            self.armed = true;
            return false;
        }
        let warn = u64::from(warn_mb);
        if self.armed && now_mb >= warn {
            self.armed = false;
            return true;
        }
        if !self.armed && now_mb < warn * 9 / 10 {
            self.armed = true;
        }
        false
    }
}

/// Whether the game should run at its background pace: hidden (minimized, or covered by other
/// windows) always; unfocused too while "Slow down in background" is on.
pub fn should_slow_down(hidden: bool, focused: bool, slow_in_background: bool) -> bool {
    hidden || (slow_in_background && !focused)
}

/// A change of the saved settings by hand. Only what differs was picked: another setting may
/// have shown an AI agent's held value, which ends on its own and is never the player's pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsChange {
    /// What the window showed.
    pub shown: PerfSettings,
    pub picked: PerfSettings,
}

/// What the Performance window asked for; the app applies it.
#[derive(Clone, Debug, PartialEq)]
pub enum PerfAction {
    /// 0 is off.
    SetMemoryLimit(u32),
    SetRenderScale(RenderScale),
    /// The saved settings changed (warning level, background, FPS cap or preset).
    SetSettings(SettingsChange),
    /// The hardware settings were changed: saved, used from the next start.
    SetHardware(HardwareSettings),
    /// Apply a Lag Killer preset now: its render scale and options on every tab.
    ApplyPreset(LagPreset),
    FreeMemoryNow,
    /// Rebuild the game in place (the login screen), freeing what the old one held.
    RestartGame,
    /// "Smooth to screen": frame interpolation, the same saved setting as the game's right-click
    /// menu item "Interpolation".
    SetSmooth(bool),
    /// Close BeastQuest and start it again, so saved hardware settings take effect.
    RestartApp,
}

/// What a restart of BeastQuest would interrupt, counted by the app every frame (the
/// Advanced section asks before it restarts while either is above 0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestartBusy {
    pub logged_in_tabs: usize,
    pub running_bots: usize,
}

/// What the window shows that only the app knows.
#[derive(Clone, Debug, Default)]
pub struct PerfView {
    pub memory_limit_mb: u32,
    pub render: RenderScale,
    pub settings: PerfSettings,
    /// The window's points-to-pixels factor is above 1 (Retina).
    pub retina: bool,
    /// What the last "Free memory now" did, for the window.
    pub last_freed: Option<String>,
    /// GPU, threads and anti-aliasing (Options > Performance > Advanced).
    pub hardware: HardwareView,
    /// "Smooth to screen" (frame interpolation) is on, however it was turned on.
    pub smooth: bool,
    /// The game is drawn by the processor (a software adapter or the CPU renderer), where
    /// smoothing costs processor time.
    pub software_drawing: bool,
    /// Logged-in tabs and running bots, for the restart confirmation.
    pub busy: RestartBusy,
}

/// Shared by every tab's Performance window and the app.
#[derive(Default)]
pub struct PerfBridge {
    view: Mutex<PerfView>,
    actions: Mutex<Vec<PerfAction>>,
}

impl PerfBridge {
    pub fn new(view: PerfView) -> Self {
        Self {
            view: Mutex::new(view),
            actions: Mutex::new(Vec::new()),
        }
    }

    pub fn view(&self) -> PerfView {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn update_view(&self, change: impl FnOnce(&mut PerfView)) {
        change(&mut self.view.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// Queues `action` and shows its result in the view at once (the app applies it on its
    /// next frame).
    pub fn request(&self, action: PerfAction) {
        self.update_view(|view| match &action {
            PerfAction::SetMemoryLimit(mb) => view.memory_limit_mb = *mb,
            PerfAction::SetRenderScale(render) => view.render = *render,
            PerfAction::SetSettings(change) => view.settings = change.picked,
            PerfAction::SetHardware(settings) => view.hardware.saved = settings.clone(),
            PerfAction::ApplyPreset(preset) => {
                view.settings.lag_preset = *preset;
                view.render = preset.effect().render;
            }
            PerfAction::SetSmooth(on) => view.smooth = *on,
            PerfAction::FreeMemoryNow | PerfAction::RestartGame | PerfAction::RestartApp => {}
        });
        self.actions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(action);
    }

    pub fn take_actions(&self) -> Vec<PerfAction> {
        std::mem::take(&mut *self.actions.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// "1.5 GB" or "Off", for the window's choices.
pub fn memory_label(mb: u32) -> String {
    match mb {
        0 => "Off".to_owned(),
        mb if mb % 1024 == 0 => format!("{} GB", mb / 1024),
        mb if mb % 512 == 0 => format!("{:.1} GB", f64::from(mb) / 1024.0),
        mb => format!("{mb} MB"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_the_file_text() {
        let settings = PerfSettings {
            warn_mb: 3072,
            slow_in_background: false,
            fps_cap: 30,
            lag_preset: LagPreset::Low,
        };
        assert_eq!(PerfSettings::parse(&settings.to_text()), settings);
        assert_eq!(
            PerfSettings::parse(&PerfSettings::default().to_text()),
            PerfSettings::default()
        );
    }

    #[test]
    fn defaults_are_24_fps_slow_in_background_and_a_warning_under_the_limit() {
        let settings = PerfSettings::default();
        assert_eq!(settings.fps_cap, 24);
        assert!(settings.slow_in_background);
        assert_eq!(settings.warn_mb, 1536);
        assert_eq!(settings.lag_preset, LagPreset::Best);
        assert_eq!(PerfSettings::parse(""), settings);
    }

    #[test]
    fn bad_or_unknown_values_keep_their_defaults_and_numbers_are_clamped() {
        let parsed = PerfSettings::parse(
            "warn_mb=lots\nslow_in_background=maybe\nfps_cap=500\nlag_preset=turbo\nnew_key=1\nno equals sign\n",
        );
        assert_eq!(parsed.warn_mb, DEFAULT_WARN_MB);
        assert!(parsed.slow_in_background);
        assert_eq!(parsed.fps_cap, 60);
        assert_eq!(parsed.lag_preset, LagPreset::Best);
        assert_eq!(PerfSettings::parse("fps_cap=1").fps_cap, 10);
        assert_eq!(PerfSettings::parse("warn_mb=0").warn_mb, 0);
        assert_eq!(PerfSettings::parse("warn_mb=5").warn_mb, 256);
        assert_eq!(PerfSettings::parse(" fps_cap = 45 ").fps_cap, 45);
    }

    #[test]
    fn hardware_defaults_are_what_beastquest_did_before() {
        let settings = HardwareSettings::default();
        assert_eq!(settings.gpu, None);
        assert_eq!((settings.render_thread, settings.present_thread), (Toggle::Auto, Toggle::Auto));
        assert_eq!(settings.worker_threads, 0);
        assert_eq!(settings.anti_aliasing, AntiAliasing::FlashStyle);
        assert_eq!(HardwareSettings::parse(""), settings);
        assert_eq!(HardwareSettings::parse(&settings.to_text()), settings);
        // Auto follows today's rule, whatever it says.
        assert!(Toggle::Auto.resolve(true) && !Toggle::Auto.resolve(false));
        assert!(Toggle::On.resolve(false) && !Toggle::Off.resolve(true));
    }

    #[test]
    fn analytic_edges_are_never_offered_saved_or_loaded() {
        assert!(!AntiAliasing::ALL.contains(&AntiAliasing::Analytic));
        let held = HardwareSettings { anti_aliasing: AntiAliasing::Analytic, ..HardwareSettings::default() };
        let text = held.to_text();
        assert!(!text.contains("analytic"), "{text}");
        assert_eq!(HardwareSettings::parse(&text).anti_aliasing, AntiAliasing::FlashStyle);
        let hand_edited = HardwareSettings::parse("anti_aliasing=analytic\n");
        assert_eq!(hand_edited.anti_aliasing, AntiAliasing::FlashStyle);
        let msaa = HardwareSettings::parse("anti_aliasing=msaa\nanti_aliasing=analytic\n");
        assert_eq!(msaa.anti_aliasing, AntiAliasing::Msaa, "an unknown key keeps what was read");
    }

    #[test]
    fn hardware_settings_round_trip_and_bad_values_keep_defaults() {
        let settings = HardwareSettings {
            gpu: Some("NVIDIA GeForce RTX 4070 = fast".into()),
            render_thread: Toggle::On,
            present_thread: Toggle::Off,
            worker_threads: 6,
            anti_aliasing: AntiAliasing::Msaa,
        };
        assert_eq!(HardwareSettings::parse(&settings.to_text()), settings);
        let parsed = HardwareSettings::parse(
            "gpu=\nrender_thread=maybe\npresent_thread=\nworker_threads=-2\nanti_aliasing=16x\nnew=1\n",
        );
        assert_eq!(parsed, HardwareSettings::default());
        assert_eq!(HardwareSettings::parse("worker_threads=99999").worker_threads, MAX_WORKER_THREADS);
        assert_eq!(HardwareSettings::parse("gpu=auto").gpu, None);
        // A name with a line break is saved on one line.
        let odd = HardwareSettings { gpu: Some("A\nB".into()), ..HardwareSettings::default() };
        assert_eq!(HardwareSettings::parse(&odd.to_text()).gpu.as_deref(), Some("A B"));
    }

    #[test]
    fn hardware_settings_save_and_load_and_a_change_waits_for_the_next_start() {
        let dir = std::env::temp_dir().join(format!("beastquest_hw_test_{}", std::process::id()));
        let path = dir.join(HARDWARE_FILE);
        assert_eq!(HardwareSettings::load(&path), HardwareSettings::default());
        let settings = HardwareSettings { worker_threads: 4, present_thread: Toggle::On, ..HardwareSettings::default() };
        settings.save(&path).unwrap();
        assert_eq!(HardwareSettings::load(&path), settings);
        assert!(!temp_path(&path).exists());
        std::fs::remove_dir_all(&dir).unwrap();

        let bridge = PerfBridge::new(PerfView::default());
        assert!(!bridge.view().hardware.needs_restart());
        bridge.request(PerfAction::SetHardware(settings.clone()));
        let view = bridge.view();
        assert_eq!(view.hardware.saved, settings);
        assert!(view.hardware.needs_restart());
        assert_eq!(bridge.take_actions(), vec![PerfAction::SetHardware(settings)]);
        // Set back as it started: nothing waits.
        bridge.request(PerfAction::SetHardware(HardwareSettings::default()));
        assert!(!bridge.view().hardware.needs_restart());
    }

    #[test]
    fn settings_save_and_load_from_a_file() {
        let dir = std::env::temp_dir().join(format!("beastquest_perf_test_{}", std::process::id()));
        let path = dir.join(SETTINGS_FILE);
        assert_eq!(PerfSettings::load(&path), PerfSettings::default());
        let settings = PerfSettings {
            warn_mb: 1024,
            slow_in_background: false,
            fps_cap: 40,
            lag_preset: LagPreset::Balanced,
        };
        settings.save(&path).unwrap();
        assert_eq!(PerfSettings::load(&path), settings);
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn the_preset_shown_is_the_one_the_options_match_now() {
        let look = |disable_animations, hide_players| {
            Some(GameLook { disable_animations, hide_players })
        };
        // The reported case: render scale 70 % (a software GPU's default) with everything shown
        // matches no preset, whatever was picked last.
        assert_eq!(LagPreset::matching(RenderScale::Fast, look(false, false)), None);
        assert_eq!(LagPreset::matching(RenderScale::Fast, None), Some(LagPreset::Low));
        for preset in LagPreset::ALL {
            let effect = preset.effect();
            assert_eq!(
                LagPreset::matching(
                    effect.render,
                    look(effect.disable_animations, effect.hide_players)
                ),
                Some(preset)
            );
            assert_eq!(LagPreset::matching(effect.render, None), Some(preset));
        }
        // One option off its preset is Custom.
        assert_eq!(LagPreset::matching(RenderScale::Full, look(true, false)), None);
        assert_eq!(LagPreset::matching(RenderScale::Balanced, look(true, true)), None);
        // 1x Retina belongs to no preset.
        assert_eq!(LagPreset::matching(RenderScale::Logical, None), None);
        assert_eq!(LagPreset::matching(RenderScale::Logical, look(false, false)), None);
    }

    #[test]
    fn saving_replaces_the_file_whole_and_leaves_no_temporary_file() {
        let dir = std::env::temp_dir()
            .join(format!("beastquest_perf_atomic_test_{}", std::process::id()));
        let path = dir.join(SETTINGS_FILE);
        let first = PerfSettings { fps_cap: 30, ..PerfSettings::default() };
        first.save(&path).unwrap();
        // A crash mid-write leaves only a torn temporary file; the saved one still loads.
        std::fs::write(temp_path(&path), "warn_mb=10").unwrap();
        assert_eq!(PerfSettings::load(&path), first);
        // The next save writes over the stale temporary file and renames it into place.
        let second = PerfSettings { fps_cap: 45, lag_preset: LagPreset::Low, ..first };
        second.save(&path).unwrap();
        assert_eq!(PerfSettings::load(&path), second);
        assert!(!temp_path(&path).exists());
        assert_eq!(temp_path(&path).parent(), path.parent());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [std::ffi::OsString::from(SETTINGS_FILE)]);
        // A save that cannot rename (the target is a folder) fails and cleans up after itself.
        let blocked = dir.join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        assert!(second.save(&blocked).is_err());
        assert!(!temp_path(&blocked).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn presets_map_onto_existing_options_lightest_first() {
        assert_eq!(
            LagPreset::Best.effect(),
            PresetEffect {
                render: RenderScale::Full,
                disable_animations: false,
                hide_players: false
            }
        );
        assert_eq!(
            LagPreset::Balanced.effect(),
            PresetEffect {
                render: RenderScale::Balanced,
                disable_animations: true,
                hide_players: false
            }
        );
        assert_eq!(
            LagPreset::Low.effect(),
            PresetEffect {
                render: RenderScale::Fast,
                disable_animations: true,
                hide_players: true
            }
        );
        let labels: Vec<_> = LagPreset::ALL.iter().map(|p| p.label()).collect();
        assert_eq!(labels, ["Low", "Balanced", "Best"]);
        for preset in LagPreset::ALL {
            assert_eq!(LagPreset::from_key(preset.key()), Some(preset));
        }
    }

    #[test]
    fn the_warning_level_stays_under_the_limit() {
        assert_eq!(effective_warn_mb(1536, 2048), 1536);
        assert_eq!(effective_warn_mb(2048, 2048), 1843);
        assert_eq!(effective_warn_mb(4096, 2048), 1843);
        assert_eq!(effective_warn_mb(4096, 0), 4096);
        assert_eq!(effective_warn_mb(1536, 1024), 921);
        assert_eq!(effective_warn_mb(0, 2048), 0);
    }

    /// Each picked choice the run fell back from is named; Auto ones never are.
    #[test]
    fn what_the_run_does_not_use_as_picked_is_named() {
        let in_use = HardwareInUse {
            gpu: "Intel UHD 630".into(),
            render_thread: false,
            present_thread: true,
            worker_threads: 8,
            anti_aliasing: AntiAliasing::FlashStyle,
        };
        let auto = HardwareView { in_use: in_use.clone(), ..HardwareView::default() };
        assert!(auto.not_as_picked().is_empty());
        assert_eq!(
            auto.in_use_text(),
            "In use now: Intel UHD 630; render thread off, present thread on; 8 worker threads; Flash-style edges."
        );
        let picked = HardwareView {
            started: HardwareSettings {
                gpu: Some("RTX 3060".into()),
                render_thread: Toggle::On,
                present_thread: Toggle::Off,
                worker_threads: 4,
                anti_aliasing: AntiAliasing::Msaa,
            },
            in_use,
            ..HardwareView::default()
        };
        assert_eq!(
            picked.not_as_picked(),
            [
                "RTX 3060 was picked, but this run uses Intel UHD 630.",
                "Render thread On was picked, but it is off in this run.",
                "Present thread Off was picked, but it is on in this run.",
                "4 worker threads were picked, but this run uses 8.",
                "MSAA edges were picked, but this run uses Flash-style.",
            ]
        );
    }

    /// The CPU renderer's analytic edges can't be picked: a run on it says nothing about the
    /// edges picked (the in-use line already names what it draws with).
    #[test]
    fn analytic_edges_are_never_reported_as_not_as_picked() {
        let in_use = HardwareInUse {
            gpu: "llvmpipe".into(),
            render_thread: false,
            present_thread: false,
            worker_threads: 4,
            anti_aliasing: AntiAliasing::Analytic,
        };
        for picked in AntiAliasing::ALL {
            let view = HardwareView {
                started: HardwareSettings { anti_aliasing: picked, ..HardwareSettings::default() },
                in_use: in_use.clone(),
                ..HardwareView::default()
            };
            assert!(view.not_as_picked().is_empty(), "{picked:?}: {:?}", view.not_as_picked());
        }
    }

    /// A 640 MB limit (software drawing) is a free-memory target nearly every session passes:
    /// the warning keeps its level there, so a runaway session is still caught, and the levels
    /// that would catch one stay on offer (review perf-ui#3; before, the default went Off and
    /// only 480 and 576 MB, which nag every session, were offered).
    #[test]
    fn under_a_640_mb_limit_the_warning_keeps_its_level() {
        assert_eq!(effective_warn_mb(DEFAULT_WARN_MB, 640), DEFAULT_WARN_MB);
        assert_eq!(effective_warn_mb(4096, 640), 4096);
        assert_eq!(effective_warn_mb(0, 640), 0);
        assert_eq!(warn_choices_mb(DEFAULT_WARN_MB, 640), MEMORY_CHOICES_MB);
        assert_eq!(warn_choices_mb(DEFAULT_WARN_MB, 640), warn_choices_mb(DEFAULT_WARN_MB, 0));
        // The default fires when memory climbs past it, not in an ordinary session.
        let mut warning = MemoryWarning::default();
        let warn = effective_warn_mb(DEFAULT_WARN_MB, 640);
        assert!(!warning.update(900, warn));
        assert!(warning.update(3000, warn));
    }

    #[test]
    fn under_a_2_gb_limit_the_choices_sit_below_it_and_high_levels_drop_to_90_percent() {
        assert_eq!(warn_choices_mb(DEFAULT_WARN_MB, 2048), [0, 1024, 1536]);
        // A saved level at or above the limit shows (and is offered) as 90 % of it.
        assert_eq!(effective_warn_mb(3072, 2048), 1843);
        assert_eq!(warn_choices_mb(3072, 2048), [0, 1024, 1536, 1843]);
        assert!(warn_choices_mb(3072, 2048).iter().all(|&mb| mb < 2048));
        // A 1 GB limit has no fixed choice under it: three quarters and 90 %.
        assert_eq!(warn_choices_mb(0, 1024), [0, 768, 921]);
        // No limit: every fixed choice.
        assert_eq!(warn_choices_mb(DEFAULT_WARN_MB, 0), MEMORY_CHOICES_MB);
    }

    #[test]
    fn the_warning_shows_once_per_crossing_and_rearms_below_90_percent() {
        let mut warning = MemoryWarning::default();
        assert!(!warning.update(1000, 1536));
        assert!(warning.update(1600, 1536));
        // Still high, or a little under: not again.
        assert!(!warning.update(1700, 1536));
        assert!(!warning.update(1500, 1536));
        assert!(!warning.update(1600, 1536));
        // Well under (a restart): armed again, then shown on the next crossing.
        assert!(!warning.update(900, 1536));
        assert!(warning.update(1536, 1536));
        // Off never warns, and turning it back on starts armed.
        assert!(!warning.update(5000, 0));
        assert!(warning.update(5000, 1536));
    }

    #[test]
    fn hidden_windows_always_slow_down_unfocused_ones_only_when_asked() {
        assert!(should_slow_down(true, true, false));
        assert!(should_slow_down(true, false, false));
        assert!(should_slow_down(false, false, true));
        assert!(!should_slow_down(false, false, false));
        assert!(!should_slow_down(false, true, true));
    }

    #[test]
    fn the_bridge_queues_actions_and_shows_them_at_once() {
        let bridge = PerfBridge::new(PerfView {
            memory_limit_mb: 2048,
            ..PerfView::default()
        });
        bridge.request(PerfAction::SetMemoryLimit(3072));
        bridge.request(PerfAction::ApplyPreset(LagPreset::Low));
        bridge.request(PerfAction::FreeMemoryNow);
        let view = bridge.view();
        assert_eq!(view.memory_limit_mb, 3072);
        assert_eq!(view.settings.lag_preset, LagPreset::Low);
        assert_eq!(view.render, RenderScale::Fast);
        assert_eq!(
            bridge.take_actions(),
            vec![
                PerfAction::SetMemoryLimit(3072),
                PerfAction::ApplyPreset(LagPreset::Low),
                PerfAction::FreeMemoryNow,
            ]
        );
        assert!(bridge.take_actions().is_empty());
    }

    #[test]
    fn memory_labels_read_naturally() {
        assert_eq!(memory_label(0), "Off");
        assert_eq!(memory_label(2048), "2 GB");
        assert_eq!(memory_label(1536), "1.5 GB");
        assert_eq!(memory_label(700), "700 MB");
    }
}
