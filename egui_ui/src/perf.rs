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

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_text())
    }
}

/// A warning level is off (0) or at least 256 MB: anything lower would warn at startup.
fn clamp_warn_mb(mb: u32) -> u32 {
    if mb == 0 { 0 } else { mb.clamp(256, 65_536) }
}

/// The level the warning really uses: below the memory limit, so the player hears about it
/// before the limit has to free things (0 when the warning is off).
///
/// A limit under the smallest one offered is a target to free memory at (640 MB on a computer
/// without a graphics chip), and every session passes it: it leaves the level alone.
pub fn effective_warn_mb(warn_mb: u32, limit_mb: u32) -> u32 {
    if warn_mb == 0 {
        0
    } else if limit_mb >= MEMORY_CHOICES_MB[1] && warn_mb >= limit_mb {
        limit_mb * 9 / 10
    } else {
        warn_mb
    }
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
    /// Apply a Lag Killer preset now: its render scale and options on every tab.
    ApplyPreset(LagPreset),
    FreeMemoryNow,
    /// Rebuild the game in place (the login screen), freeing what the old one held.
    RestartGame,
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
            PerfAction::ApplyPreset(preset) => {
                view.settings.lag_preset = *preset;
                view.render = preset.effect().render;
            }
            PerfAction::FreeMemoryNow | PerfAction::RestartGame => {}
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
        assert_eq!(effective_warn_mb(1536, 640), 1536);
        assert_eq!(effective_warn_mb(1536, 1024), 921);
        assert_eq!(effective_warn_mb(0, 2048), 0);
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
