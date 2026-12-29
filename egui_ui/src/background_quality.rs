//! "Lower quality in background" (Options > Performance, under "Slow down in background"):
//! while the window can't be seen (minimized, occluded, on another Space), the shown tab is
//! drawn at a low render scale, and under MSAA on wgpu at stage quality Low. Both come back the moment
//! it is shown again. A window that is only unfocused is left alone: people watch a bot run on a second
//! monitor while they work elsewhere. Only drawing changes: the game's state and its
//! packets, which the bot reads, are the same either way.
//!
//! The setting is saved in its own file (`SETTINGS_FILE`, next to the other performance
//! settings), on by default. The app reads it on every turn of its event loop through
//! [`enabled`] and keeps the drawing state with [`Lowering`].

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// The settings file, in the same folder as `perf::SETTINGS_FILE`.
pub const SETTINGS_FILE: &str = "background-quality.txt";

/// The share of the window's width and height a lowered tab is drawn at: half, a quarter of
/// the pixels. A user's own scale below it is kept.
pub const BACKGROUND_SCALE: f64 = 0.5;

static ENABLED: AtomicBool = AtomicBool::new(true);
static PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Whether a slowed-down tab is also drawn at lower quality.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Reads the saved setting from `path` (on without a file) and saves there from now on.
pub fn load(path: &Path) {
    ENABLED.store(read(path), Ordering::Relaxed);
    *PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.to_path_buf());
}

/// Sets it and saves it where [`load`] read it (in force either way; an unsaved change is lost
/// at the next start).
pub fn set_enabled(on: bool) -> std::io::Result<()> {
    ENABLED.store(on, Ordering::Relaxed);
    let path = PATH.lock().unwrap_or_else(|e| e.into_inner()).clone();
    path.map_or(Ok(()), |path| write(&path, on))
}

/// `lower_in_background=true|false`; anything else is the default, on.
fn parse(text: &str) -> bool {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "lower_in_background")
        .is_none_or(|(_, value)| value.trim() != "false")
}

fn read(path: &Path) -> bool {
    std::fs::read_to_string(path).map_or(true, |text| parse(&text))
}

/// Writes the setting to a temporary file in the same folder, flushes it to disk, then renames
/// it over `path`, so a crash or a full disk leaves the old file or the new one, never half of
/// one. The temporary file is gone afterwards whether that worked or not.
fn write(path: &Path, on: bool) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = temp_path(path);
    let saved = std::fs::File::create(&temp)
        .and_then(|mut file| {
            file.write_all(format!("lower_in_background={on}\n").as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temp, path));
    if saved.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    saved
}

/// Where [`write`] writes before the rename: the same folder (a rename only replaces a file
/// atomically within one file system), named per process so two copies of the app never write
/// the same temporary file.
fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| SETTINGS_FILE.into(), |name| name.to_string_lossy());
    path.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

/// The checkbox, drawn under "Slow down in background".
pub fn checkbox(ui: &mut egui::Ui) {
    let mut on = enabled();
    if crate::theme::checkbox(ui, &mut on, "Lower quality in background")
        .on_hover_text(
            "While BeastQuest is minimized or covered the game is drawn smaller (and, with MSAA \
             edges on the graphics card, at Quality Low). It comes back as soon as you can see \
             it. The bot is not affected.",
        )
        .changed()
    {
        let _ = set_enabled(on);
    }
}

/// Whether the shown tab is lowered now: only while the window can't be seen. Being unfocused
/// does not count (it may be in plain sight on another monitor).
pub fn lower_now(hidden: bool, _focused: bool, enabled: bool) -> bool {
    hidden && enabled
}

/// The render scale to draw at: the user's own, or [`BACKGROUND_SCALE`] while lowered.
pub fn drawn_scale(own: f64, lowered: bool) -> f64 {
    if lowered { own.min(BACKGROUND_SCALE) } else { own }
}

/// The shown tab's stage quality while it is lowered. `Q` is the player's quality type; `tab`
/// names the tab it was taken from, so it goes back to that tab even if another tab is shown
/// by then.
#[derive(Debug, Default)]
pub struct Lowering<Q, T> {
    saved: Option<(T, Q)>,
}

impl<Q: Copy + PartialEq, T: Copy + PartialEq> Lowering<Q, T> {
    pub fn new() -> Self {
        Self { saved: None }
    }

    /// Whether a tab is lowered now.
    pub fn is_lowered(&self) -> bool {
        self.saved.is_some()
    }

    /// The tab lowered now.
    pub fn tab(&self) -> Option<T> {
        self.saved.map(|(tab, _)| tab)
    }

    /// Lowers `tab`, which is at `current`: returns the quality to set (`low`), or `None` when
    /// it is lowered already or at `low` anyway (nothing to give back then).
    pub fn lower(&mut self, tab: T, current: Q, low: Q) -> Option<Q> {
        if self.saved.is_some() || current == low {
            return None;
        }
        self.saved = Some((tab, current));
        Some(low)
    }

    /// Ends the lowering: returns the tab and the quality to give it back, given what it is at
    /// now (`current`, `None` if that tab is gone). A tab whose quality was changed while it
    /// was lowered (by the game or the user) keeps that change.
    pub fn restore(&mut self, current: impl FnOnce(T) -> Option<Q>, low: Q) -> Option<(T, Q)> {
        let (tab, own) = self.saved.take()?;
        (current(tab)? == low).then_some((tab, own))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Q {
        Low,
        Medium,
        High,
    }

    #[test]
    fn only_a_window_that_cant_be_seen_is_lowered() {
        // Hidden (minimized, occluded, another Space): lowered, focused or not.
        assert!(lower_now(true, false, true));
        assert!(lower_now(true, true, true));
        // Unfocused but visible: left alone.
        assert!(!lower_now(false, false, true));
        assert!(!lower_now(false, true, true));
        // The setting off: never.
        assert!(!lower_now(true, false, false));
    }

    #[test]
    fn a_hidden_tab_drops_to_the_low_scale_and_returns_to_the_users_own() {
        assert_eq!(drawn_scale(1.0, true), BACKGROUND_SCALE);
        assert_eq!(drawn_scale(1.0, false), 1.0);
        // The scale is worked out from the user's choice each time, so one changed while hidden
        // is the one that comes back.
        assert_eq!(drawn_scale(0.85, true), BACKGROUND_SCALE);
        assert_eq!(drawn_scale(0.85, false), 0.85);
        // A choice below the background scale stays as it is.
        assert_eq!(drawn_scale(0.4, true), 0.4);
    }

    #[test]
    fn quality_goes_low_while_hidden_and_back_when_shown() {
        let mut l = Lowering::new();
        assert_eq!(l.lower(1u64, Q::High, Q::Low), Some(Q::Low));
        assert!(l.is_lowered());
        // A second turn of the loop changes nothing.
        assert_eq!(l.lower(1, Q::Low, Q::Low), None);
        assert_eq!(l.restore(|_| Some(Q::Low), Q::Low), Some((1, Q::High)));
        assert!(!l.is_lowered());
        assert_eq!(l.restore(|_| Some(Q::Low), Q::Low), None);
    }

    #[test]
    fn a_tab_at_low_already_is_left_alone() {
        let mut l = Lowering::new();
        assert_eq!(l.lower(1u64, Q::Low, Q::Low), None);
        assert!(!l.is_lowered());
    }

    #[test]
    fn a_quality_changed_while_hidden_is_kept() {
        let mut l = Lowering::new();
        l.lower(1u64, Q::High, Q::Low);
        assert_eq!(l.restore(|_| Some(Q::Medium), Q::Low), None);
        assert!(!l.is_lowered());
    }

    #[test]
    fn the_quality_goes_back_to_the_tab_it_came_from() {
        let mut l = Lowering::new();
        l.lower(7u64, Q::Medium, Q::Low);
        assert_eq!(l.tab(), Some(7));
        let mut asked = None;
        let back = l.restore(|tab| { asked = Some(tab); Some(Q::Low) }, Q::Low);
        assert_eq!((asked, back), (Some(7), Some((7, Q::Medium))));
        // A tab closed meanwhile has nothing to give back to.
        l.lower(8, Q::High, Q::Low);
        assert_eq!(l.restore(|_| None, Q::Low), None);
    }

    #[test]
    fn the_setting_is_on_by_default_and_saved() {
        assert!(parse(""));
        assert!(parse("lower_in_background=maybe\n"));
        assert!(!parse("other=1\nlower_in_background = false\n"));
        let dir = std::env::temp_dir().join(format!("bq-bgq-{}", std::process::id()));
        let path = dir.join(SETTINGS_FILE);
        assert!(read(&path), "no file: on");
        write(&path, false).unwrap();
        assert!(!read(&path));
        write(&path, true).unwrap();
        assert!(read(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each process writes its own temporary file, and a failed save leaves none behind.
    #[test]
    fn a_save_uses_its_own_temporary_file_and_leaves_none_behind() {
        let dir = std::env::temp_dir().join(format!("bq-bgq-temp-{}", std::process::id()));
        let path = dir.join(SETTINGS_FILE);
        let temp = temp_path(&path);
        assert_eq!(temp.parent(), path.parent(), "renamed within one folder");
        let name = temp.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.contains(&std::process::id().to_string()), "{name}");
        write(&path, false).unwrap();
        assert!(!temp.exists(), "renamed away");
        // A folder in the way of the rename: the save fails and its temporary file is removed.
        let blocked = dir.join("blocked.txt");
        std::fs::create_dir_all(blocked.join("inside")).unwrap();
        assert!(write(&blocked, true).is_err());
        assert!(!temp_path(&blocked).exists(), "the failed save's temporary file is left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
