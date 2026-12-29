//! Low-memory mode for one tab: the game stays visible but is drawn at a low frame rate, with
//! the spare memory its renderer holds let go (and, with MSAA edges on the graphics card, at
//! the lowest quality), so many bot tabs use less memory. Off by default and marked
//! experimental.
//!
//! The choice is kept per account in `low-memory-tabs.json` beside `scripts.json`, keyed by the
//! opaque account hash from `run_record::account_hash`, so it comes back after a restart.
//! Low Resource Mode (`low_resource.rs`) is different: it hides the game behind a status card.

use crate::theme;
use egui::{RichText, Ui};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Frames per second a low-memory tab draws at.
pub const FPS: u32 = 12;
/// The menu entry's text.
pub const MENU_LABEL: &str = "Low-memory mode (experimental)";
/// What the entry does, shown on hover.
pub const MENU_HINT: &str = "Draws this tab at 12 FPS and frees the spare memory its renderer \
    holds. Lowers the game's quality only where that saves graphics memory (MSAA edges on the \
    graphics card); otherwise the game looks the same. The game stays visible and keeps running \
    at full speed; only drawing slows. Applies at once, without a reload.";

/// How long a low-memory tab waits between frames.
pub fn frame_interval() -> Duration {
    Duration::from_secs(1) / FPS
}

/// How a tab is drawn. Low-memory mode keeps the tab on the renderer every other tab uses, and
/// draws it at most [`FPS`] times a second, with its renderer's spare memory let go. With MSAA
/// edges on the graphics card it also drops to the lowest stage quality (no multisampled render
/// targets); the player decides that, because with Flash-style edges, or on the CPU renderer,
/// a lower quality saves nothing (and with Flash-style edges changes every tab's edges).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabDrawing {
    /// The tab's frame rate cap, when low-memory mode sets one.
    pub fps_cap: Option<u32>,
    /// Draw at the lowest stage quality where that saves memory and cannot change other tabs.
    pub lowest_quality: bool,
    /// Let go of textures and shapes the tab is not drawing now.
    pub trim_caches: bool,
}

impl TabDrawing {
    pub fn for_tab(low_memory: bool) -> Self {
        Self { fps_cap: low_memory.then_some(FPS), lowest_quality: low_memory, trim_caches: low_memory }
    }

    /// Whether the shown tab may draw a picture at `now`. When it may, a capped tab notes in `last`
    /// when that picture was due; a normal tab always may and keeps no record, so its
    /// pacing is exactly what it was without this mode.
    pub fn take_draw_slot(&self, last: &mut Option<Instant>, now: Instant) -> bool {
        if self.fps_cap.is_none() {
            return true;
        }
        let interval = frame_interval();
        *last = match *last {
            Some(at) if now.saturating_duration_since(at) < interval => return false,
            // Keep the rhythm, unless the tab fell more than a picture behind.
            Some(at) if now.saturating_duration_since(at) < interval * 2 => Some(at + interval),
            _ => Some(now),
        };
        true
    }

    /// When the shown tab may draw its next picture, if it must wait for it: a capped tab that
    /// drew at `last`. `None` for a normal tab, or a capped one that has not drawn yet.
    pub fn slot_opens(&self, last: Option<Instant>) -> Option<Instant> {
        self.fps_cap.and(last).map(|at| at + frame_interval())
    }
}

/// The accounts whose tabs run in low-memory mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LowMemoryStore {
    accounts: BTreeSet<String>,
}

impl LowMemoryStore {
    pub fn path_for(state_path: &Path) -> PathBuf {
        state_path.with_file_name("low-memory-tabs.json")
    }

    /// What is saved, or nothing on for anyone when the file is missing or unreadable.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|raw| Self::parse(&raw)).unwrap_or_default()
    }

    fn parse(raw: &str) -> Option<Self> {
        let json: Value = serde_json::from_str(raw).ok()?;
        let accounts = json
            .get("accounts")?
            .as_object()?
            .iter()
            .filter(|(hash, on)| !hash.is_empty() && on.as_bool() == Some(true))
            .map(|(hash, _)| hash.clone())
            .collect();
        Some(Self { accounts })
    }

    pub fn is_on(&self, account_hash: &str) -> bool {
        self.accounts.contains(account_hash)
    }

    /// Turns the mode on or off for one account and saves. Another tab's change made since this
    /// store was loaded is kept, because the change is applied to what is on disk now. On an
    /// error nothing changes, in memory or on disk.
    pub fn set(&mut self, account_hash: &str, on: bool, store_path: &Path) -> Result<(), String> {
        if account_hash.is_empty() {
            return Err("Log in first: low-memory mode is saved for each account.".into());
        }
        let mut next = match std::fs::read_to_string(store_path) {
            Ok(raw) => Self::parse(&raw).ok_or("The low-memory settings file is damaged; not overwriting it.")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(format!("Could not read low-memory settings: {e}")),
        };
        if on {
            next.accounts.insert(account_hash.to_owned());
        } else {
            next.accounts.remove(account_hash);
        }
        next.save(store_path)?;
        *self = next;
        Ok(())
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let accounts: Map<String, Value> = self.accounts.iter().map(|a| (a.clone(), Value::Bool(true))).collect();
        let json = serde_json::to_string_pretty(&serde_json::json!({ "accounts": accounts }))
            .map_err(|e| e.to_string())?;
        let dir = path.parent().ok_or("The low-memory settings path has no folder.")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create the settings folder: {e}"))?;
        // Whole or not at all: a crash leaves the old file or the new one.
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        write_private(&tmp, json.as_bytes()).map_err(|e| format!("Could not save low-memory settings: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Could not save low-memory settings: {e}")
        })
    }
}

/// Low-memory mode for each open tab: the saved choice for the account a tab is logged in to,
/// applied when it logs in. A tab with no account stays normal, and logging out turns it off.
#[derive(Debug, Default)]
pub struct LowMemoryTabs {
    store: LowMemoryStore,
    store_path: PathBuf,
    /// Each tab's account hash as last seen, and whether the mode is on for it.
    tabs: BTreeMap<u64, (Option<String>, bool)>,
    /// Changes the tabs' players still have to take: `(tab id, on)`.
    pending: Vec<(u64, bool)>,
}

impl LowMemoryTabs {
    pub fn new(store_path: PathBuf) -> Self {
        Self { store: LowMemoryStore::load(&store_path), store_path, ..Self::default() }
    }

    /// Notes which account `tab_id` is logged in to now (its username, or `None` logged out).
    /// A login applies that account's saved choice; a logout turns the mode off.
    pub fn seen(&mut self, tab_id: u64, username: Option<&str>) {
        let account = username.and_then(grimlite_bot::engine::run_record::account_hash);
        let (seen, on) = self.tabs.entry(tab_id).or_default();
        if *seen == account {
            return;
        }
        let want = account.as_deref().is_some_and(|a| self.store.is_on(a));
        *seen = account;
        if *on != want {
            *on = want;
            self.pending.push((tab_id, want));
        }
    }

    /// Turns the mode on or off for `tab_id` and saves it for its account.
    pub fn set(&mut self, tab_id: u64, on: bool) -> Result<(), String> {
        let (account, now) = self.tabs.entry(tab_id).or_default();
        let account = account.as_deref().ok_or("Log in first: low-memory mode is saved for each account.")?;
        self.store.set(account, on, &self.store_path)?;
        if *now != on {
            *now = on;
            self.pending.push((tab_id, on));
        }
        Ok(())
    }

    pub fn is_on(&self, tab_id: u64) -> bool {
        self.tabs.get(&tab_id).is_some_and(|(_, on)| *on)
    }

    /// Forgets every tab and every change not taken yet: the tabs are gone (the game was
    /// restarted or another movie opened), and their ids are never used again.
    pub fn clear(&mut self) {
        self.tabs.clear();
        self.pending.clear();
    }

    pub fn remove(&mut self, tab_id: u64) {
        self.tabs.remove(&tab_id);
        self.pending.retain(|(id, _)| *id != tab_id);
    }

    /// The changes for the players to take, oldest first.
    pub fn take_pending(&mut self) -> Vec<(u64, bool)> {
        std::mem::take(&mut self.pending)
    }

    /// Puts back a change a busy player could not take yet, unless a newer one replaced it.
    pub fn retry(&mut self, tab_id: u64, on: bool) {
        if self.tabs.contains_key(&tab_id) && !self.pending.iter().any(|(id, _)| *id == tab_id) {
            self.pending.push((tab_id, on));
        }
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Why the entry is greyed out on a tab that is not logged in.
pub const LOG_IN_FIRST: &str = "Log in first: low-memory mode is saved for each account.";

/// The tab context menu entry. Returns the new value when it was clicked. On a tab that is not
/// logged in (`available` false) it is shown greyed out, with the reason on hover.
pub fn menu_entry(ui: &mut Ui, on: bool, available: bool) -> Option<bool> {
    let mut value = on;
    let response = ui
        .add_enabled_ui(available, |ui| theme::checkbox(ui, &mut value, MENU_LABEL))
        .inner
        .on_hover_text(MENU_HINT)
        .on_disabled_hover_text(LOG_IN_FIRST);
    (available && response.clicked() && value != on).then_some(value)
}

/// One line under the entry while the mode is on, so the lower quality is never a surprise.
pub fn status_note(ui: &mut Ui) {
    ui.label(RichText::new(format!("Drawn at {FPS} FPS")).small().color(theme::Palette::TEXT_MUTED));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hover text says what the mode does: the frame cap, the memory it frees, and a lower
    /// quality only where that helps. It promises no CPU saving or renderer of its own.
    #[test]
    fn the_hint_says_what_the_mode_does() {
        let hint = MENU_HINT;
        assert!(hint.contains(&format!("{FPS} FPS")), "{hint}");
        assert!(hint.contains("frees the spare memory"), "{hint}");
        assert!(hint.contains("only where that saves graphics memory"), "{hint}");
        for claim in ["Saves CPU", "processor", "software", "CPU render"] {
            assert!(!hint.contains(claim), "{claim}: {hint}");
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bq-lowmem-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn off_by_default_and_saved_per_account_across_restarts() {
        let dir = temp_dir("persist");
        let path = LowMemoryStore::path_for(&dir.join("scripts.json"));
        assert_eq!(path, dir.join("low-memory-tabs.json"));
        let mut store = LowMemoryStore::load(&path);
        assert!(!store.is_on("aaa") && !store.is_on("bbb"));

        store.set("aaa", true, &path).unwrap();
        // A second tab loaded before the first change still keeps it.
        let mut other = LowMemoryStore::default();
        other.set("bbb", true, &path).unwrap();
        let restarted = LowMemoryStore::load(&path);
        assert!(restarted.is_on("aaa") && restarted.is_on("bbb"));

        store.set("aaa", false, &path).unwrap();
        let restarted = LowMemoryStore::load(&path);
        assert!(!restarted.is_on("aaa") && restarted.is_on("bbb"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saving_is_whole_private_and_never_replaces_a_damaged_file() {
        let dir = temp_dir("atomic");
        let path = dir.join("low-memory-tabs.json");
        let mut store = LowMemoryStore::default();
        assert!(store.set("", true, &path).is_err(), "a tab with no account saves nothing");
        store.set("aaa", true, &path).unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["low-memory-tabs.json"], "no temp file is left behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }

        std::fs::write(&path, "{ not json").unwrap();
        assert!(!LowMemoryStore::load(&path).is_on("aaa"), "an unreadable file turns nothing on");
        assert!(store.set("bbb", true, &path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
        assert!(store.is_on("aaa") && !store.is_on("bbb"), "a failed save changes nothing in memory");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_login_applies_the_saved_choice_and_a_logged_out_tab_stays_normal() {
        let dir = temp_dir("tabs");
        let path = dir.join("low-memory-tabs.json");
        let mut tabs = LowMemoryTabs::new(path.clone());
        // Logged out: nothing to save under, and the tab stays normal.
        tabs.seen(1, None);
        assert!(tabs.set(1, true).is_err());
        assert!(!tabs.is_on(1) && tabs.take_pending().is_empty());

        tabs.seen(1, Some("Hero"));
        tabs.set(1, true).unwrap();
        assert_eq!(tabs.take_pending(), [(1, true)]);
        // Logging out turns it off; logging back in turns it on again.
        tabs.seen(1, None);
        assert_eq!(tabs.take_pending(), [(1, false)]);
        tabs.seen(1, Some("hero "));
        assert_eq!(tabs.take_pending(), [(1, true)], "the same account, however it is typed");

        // After a restart a new tab logging in to that account starts in low-memory mode,
        // and another account's tab does not.
        let mut restarted = LowMemoryTabs::new(path);
        restarted.seen(7, Some("Hero"));
        restarted.seen(8, Some("Other"));
        assert_eq!(restarted.take_pending(), [(7, true)]);
        assert!(restarted.is_on(7) && !restarted.is_on(8));
        // Nothing new while the account stays the same.
        restarted.seen(7, Some("Hero"));
        assert!(restarted.take_pending().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_busy_player_gets_the_change_again_and_closed_tabs_are_forgotten() {
        let dir = temp_dir("retry");
        let mut tabs = LowMemoryTabs::new(dir.join("low-memory-tabs.json"));
        tabs.seen(1, Some("Hero"));
        tabs.set(1, true).unwrap();
        let taken = tabs.take_pending();
        tabs.retry(1, taken[0].1);
        assert_eq!(tabs.take_pending(), [(1, true)]);
        tabs.set(1, false).unwrap();
        tabs.retry(1, true);
        assert_eq!(tabs.take_pending(), [(1, false)], "a newer change wins");
        tabs.remove(1);
        tabs.retry(1, true);
        assert!(tabs.take_pending().is_empty() && !tabs.is_on(1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_true_entries_count() {
        let raw = r#"{"accounts":{"aaa":true,"bbb":false,"ccc":"yes","":true}}"#;
        let store = LowMemoryStore::parse(raw).unwrap();
        assert!(store.is_on("aaa"));
        assert!(!store.is_on("bbb") && !store.is_on("ccc") && !store.is_on(""));
    }

    #[test]
    fn the_mode_caps_drawing_at_12_fps_and_lowers_quality() {
        let normal = TabDrawing::for_tab(false);
        assert_eq!(normal, TabDrawing { fps_cap: None, lowest_quality: false, trim_caches: false });
        let low = TabDrawing::for_tab(true);
        assert_eq!(low, TabDrawing { fps_cap: Some(FPS), lowest_quality: true, trim_caches: true });
        assert!((10..=15).contains(&FPS));
        assert_eq!(frame_interval(), Duration::from_nanos(83_333_333));
    }

    #[test]
    fn only_a_shown_low_memory_tab_is_held_to_12_pictures_a_second() {
        let start = Instant::now();
        let ms = |n: u64| start + Duration::from_millis(n);
        // A normal tab draws every time it asks, 60 times a second, and keeps no record.
        let normal = TabDrawing::for_tab(false);
        let mut last = None;
        assert!((0..60).all(|i| normal.take_draw_slot(&mut last, ms(i * 16))));
        assert_eq!(last, None);
        // A low-memory tab asked 60 times a second over one second draws 12 pictures.
        let low = TabDrawing::for_tab(true);
        let mut last = None;
        let drawn = (0..60).filter(|i| low.take_draw_slot(&mut last, ms(i * 16 + 8))).count();
        assert_eq!(drawn, 12);
        // Turning the mode off on the shown tab lifts the cap at once.
        assert!(normal.take_draw_slot(&mut last, ms(1000)));
        assert!(normal.take_draw_slot(&mut last, ms(1001)));
    }

    #[test]
    fn the_menu_entry_reports_a_change_only_when_clicked() {
        // theme::checkbox exposes no accessibility node, so the test clicks where it was drawn.
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(360.0, 120.0)).build_ui_state(
            |ui, (on, changed, at): &mut (bool, Option<bool>, egui::Pos2)| {
                let before = ui.cursor().min;
                if let Some(v) = menu_entry(ui, *on, true) {
                    *on = v;
                    *changed = Some(v);
                }
                *at = before + egui::vec2(8.0, 9.0);
                if *on {
                    status_note(ui);
                }
            },
            (false, None, egui::Pos2::ZERO),
        );
        h.run_steps(2);
        assert_eq!(h.state().1, None);
        let at = h.state().2;
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
        }
        h.run_steps(2);
        assert_eq!((h.state().0, h.state().1), (true, Some(true)));
        use egui_kittest::kittest::Queryable;
        h.get_by_label("Drawn at 12 FPS");
    }

    #[test]
    fn on_a_logged_out_tab_the_entry_is_greyed_out_and_a_click_changes_nothing() {
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(360.0, 120.0)).build_ui_state(
            |ui, (changed, at): &mut (Option<bool>, egui::Pos2)| {
                let before = ui.cursor().min;
                if let Some(v) = menu_entry(ui, false, false) {
                    *changed = Some(v);
                }
                *at = before + egui::vec2(8.0, 9.0);
            },
            (None, egui::Pos2::ZERO),
        );
        h.run_steps(2);
        let at = h.state().1;
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.run_steps(1);
        }
        h.run_steps(2);
        assert_eq!(h.state().0, None, "a logged-out tab cannot turn the mode on");
    }

    #[test]
    fn a_capped_tab_knows_when_its_next_picture_may_be_drawn() {
        let start = Instant::now();
        assert_eq!(TabDrawing::for_tab(false).slot_opens(Some(start)), None, "a normal tab never waits");
        let low = TabDrawing::for_tab(true);
        assert_eq!(low.slot_opens(None), None, "nothing drawn yet: draw now");
        assert_eq!(low.slot_opens(Some(start)), Some(start + frame_interval()));
        // What take_draw_slot refuses before then, it gives at that time.
        let mut last = Some(start);
        let opens = low.slot_opens(last).unwrap();
        assert!(!low.take_draw_slot(&mut last, opens - Duration::from_millis(1)));
        assert!(low.take_draw_slot(&mut last, opens));
    }

    #[test]
    fn clearing_forgets_closed_tabs_and_their_waiting_changes() {
        let dir = temp_dir("clear");
        let mut tabs = LowMemoryTabs::new(dir.join("low-memory-tabs.json"));
        tabs.seen(1, Some("Hero"));
        tabs.set(1, true).unwrap();
        tabs.clear();
        assert!(tabs.take_pending().is_empty(), "a change for a tab that is gone is dropped");
        // A busy player handing back a change for a tab that is gone: never queued again.
        tabs.retry(1, true);
        assert!(tabs.take_pending().is_empty() && !tabs.is_on(1));
        // The saved choice stays: the account logging in again in a new tab gets it.
        tabs.seen(2, Some("Hero"));
        assert_eq!(tabs.take_pending(), [(2, true)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
