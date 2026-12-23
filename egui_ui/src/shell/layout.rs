//! The saved window layout: sidebar width mode, which tools float, each docked tool's width,
//! and whether the first-run setup screen and tour have been seen.
//!
//! One small JSON file, `<Application Support>/BeastQuest/layout.json`, written only when
//! something in it changes (never per frame). The format carries a version number; files
//! from older versions, files with missing or unknown fields and unreadable files all load
//! into a working layout (see [`LayoutState::from_json`]).

use grimlite_bot::home_path::HomeDisplay;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// File name inside the settings folder.
pub const LAYOUT_FILE: &str = "layout.json";
/// Version written by this build. Version 0 means "no file yet": the old top-bar layout, where
/// every tool was a floating window and nothing about the layout was saved.
///
/// Version 2 added the setup screen (`setup_seen`) and "show the tour next time"
/// (`tour_next_start`). Version 3 added the tour choices (`tour_style`, `tour_audience`) and
/// the hands-on course progress (`course`).
pub const LAYOUT_VERSION: u32 = 3;
/// Bumped when the tour changes enough that everyone should see it again. Version 2: the
/// tour asks how to learn (look around or hands-on) and who it is for.
pub const TOUR_VERSION: u32 = 2;
/// Bumped when the setup screen asks something new that everyone should answer.
pub const SETUP_VERSION: u32 = 1;

/// Narrowest a docked tool can be dragged, in points.
pub const DOCK_MIN_WIDTH: f32 = 300.0;
/// Widest a docked tool can be, as a share of the window width (the game keeps the rest).
pub const DOCK_MAX_SHARE: f32 = 0.6;

/// Everything the layout file holds.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutState {
    /// Sidebar shows icons only.
    pub sidebar_collapsed: bool,
    /// The owner turned on the advanced tools (packets and plugins) in the sidebar.
    pub show_advanced: bool,
    /// Window ids the owner popped out to float; every other tool opens docked.
    pub floating: BTreeSet<String>,
    /// Width the owner chose for each docked tool (window id to points).
    pub dock_widths: BTreeMap<String, f32>,
    /// Highest tour version finished or skipped (0: never).
    pub tour_seen: u32,
    /// This install had the old top-bar layout before (the tour then says what moved).
    pub upgraded_from_top_bar: bool,
    /// Highest setup screen version saved or cancelled (0: never).
    pub setup_seen: u32,
    /// Start the tour on the next launch even though it was seen ("Show the tour next time
    /// BeastQuest starts"). Cleared once that launch's tour ends.
    pub tour_next_start: bool,
    /// How the owner last chose to learn (the tour's first screen starts on it).
    pub tour_style: TourStyle,
    /// Who the tour last spoke to.
    pub tour_audience: Audience,
    /// The hands-on course: chapters done or skipped, items ticked, the chapter in progress.
    pub course: CourseProgress,
}

/// How the tour teaches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TourStyle {
    /// A short look at each part of the window (about two minutes).
    #[default]
    Look,
    /// Chapters done in the real app, with checklists that tick themselves.
    Course,
}

/// Who the tour speaks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Audience {
    /// Never used a bot before.
    #[default]
    New,
    /// Used another bot client and wants to know where things are here.
    Switching,
}

impl TourStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Look => "look",
            Self::Course => "course",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "look" => Some(Self::Look),
            "course" => Some(Self::Course),
            _ => None,
        }
    }
}

impl Audience {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Switching => "switching",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "new" => Some(Self::New),
            "switching" => Some(Self::Switching),
            _ => None,
        }
    }
}

/// Saved progress through the hands-on course. Chapter and item ids are the ones in
/// `shell::course::CHAPTERS`; ids this build does not know are kept but ignored, so a newer
/// or older course never loses what was done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CourseProgress {
    /// The chapter in progress, if any (the course resumes here from Help).
    pub current: Option<String>,
    pub done: BTreeSet<String>,
    pub skipped: BTreeSet<String>,
    /// Checklist items ticked, as `chapter/item`.
    pub ticked: BTreeSet<String>,
}

impl CourseProgress {
    fn from_json(val: &serde_json::Value) -> Self {
        let set = |key: &str| -> BTreeSet<String> {
            val.get(key)
                .and_then(serde_json::Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(serde_json::Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        Self {
            current: val
                .get("current")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            done: set("done"),
            skipped: set("skipped"),
            ticked: set("ticked"),
        }
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "current": self.current,
            "done": self.done,
            "skipped": self.skipped,
            "ticked": self.ticked,
        })
    }
}

impl Default for LayoutState {
    fn default() -> Self {
        Self {
            sidebar_collapsed: false,
            show_advanced: false,
            floating: BTreeSet::new(),
            dock_widths: BTreeMap::new(),
            tour_seen: 0,
            upgraded_from_top_bar: false,
            setup_seen: 0,
            tour_next_start: false,
            tour_style: TourStyle::default(),
            tour_audience: Audience::default(),
            course: CourseProgress::default(),
        }
    }
}

/// How a load went, for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadOutcome {
    /// Read a current file.
    Current,
    /// No file: first run, or an install from before the sidebar (`existing_install`).
    Fresh { existing_install: bool },
    /// Read an older or partial file and filled in the rest.
    Migrated { from_version: u32 },
    /// The file could not be read as JSON; it was kept as `layout.json.bad` and defaults used.
    Unreadable,
}

impl LayoutState {
    /// Whether the tour should start at launch: never seen, a newer tour, or asked for.
    pub fn tour_due(&self) -> bool {
        self.tour_seen < TOUR_VERSION || self.tour_next_start
    }

    /// Whether the setup screen should open at launch (a new install, or a newer setup).
    pub fn setup_due(&self) -> bool {
        self.setup_seen < SETUP_VERSION
    }

    /// Whether `id` opens docked (the default) or as a floating window.
    pub fn is_docked(&self, id: &str) -> bool {
        !self.floating.contains(id)
    }

    /// Saved dock width for `id`, or the tool's own default, kept within limits for a window
    /// `window_width` points wide.
    pub fn dock_width(&self, id: &str, default: f32, window_width: f32) -> f32 {
        let want = self.dock_widths.get(id).copied().unwrap_or(default);
        clamp_dock_width(want, window_width)
    }

    /// Parses a layout file of any version. Unknown fields are ignored and missing or
    /// malformed fields take their default, so an older file always loads.
    pub fn from_json(raw: &str) -> Result<(Self, u32), serde_json::Error> {
        let val: serde_json::Value = serde_json::from_str(raw)?;
        let mut s = Self::default();
        let version = val
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .map_or(0, |v| u32::try_from(v).unwrap_or(u32::MAX));
        if let Some(v) = val
            .get("sidebar_collapsed")
            .and_then(serde_json::Value::as_bool)
        {
            s.sidebar_collapsed = v;
        }
        if let Some(v) = val
            .get("show_advanced")
            .and_then(serde_json::Value::as_bool)
        {
            s.show_advanced = v;
        }
        if let Some(list) = val.get("floating").and_then(serde_json::Value::as_array) {
            s.floating = list
                .iter()
                .filter_map(serde_json::Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect();
        }
        if let Some(map) = val
            .get("dock_widths")
            .and_then(serde_json::Value::as_object)
        {
            s.dock_widths = map
                .iter()
                .filter_map(|(k, v)| {
                    let w = v.as_f64()? as f32;
                    (w.is_finite() && w > 0.0).then(|| (k.clone(), w))
                })
                .collect();
        }
        if let Some(v) = val.get("tour_seen").and_then(serde_json::Value::as_u64) {
            s.tour_seen = u32::try_from(v).unwrap_or(u32::MAX);
        }
        if let Some(v) = val
            .get("upgraded_from_top_bar")
            .and_then(serde_json::Value::as_bool)
        {
            s.upgraded_from_top_bar = v;
        }
        match val.get("setup_seen").and_then(serde_json::Value::as_u64) {
            Some(v) => s.setup_seen = u32::try_from(v).unwrap_or(u32::MAX),
            // A file from before the setup screen: BeastQuest already ran here, so the owner
            // set it up the old way. Setup stays in Help instead of opening by itself.
            None if version >= 1 => s.setup_seen = SETUP_VERSION,
            None => {}
        }
        if let Some(v) = val
            .get("tour_next_start")
            .and_then(serde_json::Value::as_bool)
        {
            s.tour_next_start = v;
        }
        if let Some(v) = val.get("tour_style").and_then(serde_json::Value::as_str).and_then(TourStyle::parse) {
            s.tour_style = v;
        }
        if let Some(v) = val
            .get("tour_audience")
            .and_then(serde_json::Value::as_str)
            .and_then(Audience::parse)
        {
            s.tour_audience = v;
        }
        if let Some(c) = val.get("course").filter(|c| c.is_object()) {
            s.course = CourseProgress::from_json(c);
        }
        Ok((s, version))
    }

    /// The file contents for this layout, at [`LAYOUT_VERSION`].
    pub fn to_json(&self) -> String {
        let widths: serde_json::Map<String, serde_json::Value> = self
            .dock_widths
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::json!((*v * 10.0).round() / 10.0)))
            .collect();
        serde_json::to_string_pretty(&serde_json::json!({
            "version": LAYOUT_VERSION,
            "sidebar_collapsed": self.sidebar_collapsed,
            "show_advanced": self.show_advanced,
            "floating": self.floating.iter().collect::<Vec<_>>(),
            "dock_widths": widths,
            "tour_seen": self.tour_seen,
            "upgraded_from_top_bar": self.upgraded_from_top_bar,
            "setup_seen": self.setup_seen,
            "tour_next_start": self.tour_next_start,
            "tour_style": self.tour_style.as_str(),
            "tour_audience": self.tour_audience.as_str(),
            "course": self.course.to_json(),
        }))
        .unwrap_or_default()
    }
}

/// Keeps a dock width between [`DOCK_MIN_WIDTH`] and [`DOCK_MAX_SHARE`] of the window.
pub fn clamp_dock_width(want: f32, window_width: f32) -> f32 {
    let max = (window_width * DOCK_MAX_SHARE).max(DOCK_MIN_WIDTH);
    if want.is_finite() {
        want.clamp(DOCK_MIN_WIDTH, max)
    } else {
        DOCK_MIN_WIDTH
    }
}

/// The layout plus where it is saved.
#[derive(Debug)]
pub struct LayoutStore {
    path: Option<PathBuf>,
    state: LayoutState,
}

impl LayoutStore {
    /// A store that never touches the disk (tests, headless use).
    pub fn in_memory(state: LayoutState) -> Self {
        Self { path: None, state }
    }

    /// Loads `dir/layout.json`. `existing_install` says whether this folder already held
    /// BeastQuest settings, i.e. the owner used the old top-bar layout.
    pub fn load(dir: &Path, existing_install: bool) -> (Self, LoadOutcome) {
        let path = dir.join(LAYOUT_FILE);
        let (state, outcome) = match std::fs::read_to_string(&path) {
            Err(_) => {
                let state = LayoutState {
                    upgraded_from_top_bar: existing_install,
                    // Someone who used the old build already set it up; only a new install
                    // gets the setup screen by itself.
                    setup_seen: if existing_install { SETUP_VERSION } else { 0 },
                    ..LayoutState::default()
                };
                (state, LoadOutcome::Fresh { existing_install })
            }
            Ok(raw) => match LayoutState::from_json(&raw) {
                Ok((state, v)) if v == LAYOUT_VERSION => (state, LoadOutcome::Current),
                Ok((state, v)) => (state, LoadOutcome::Migrated { from_version: v }),
                Err(_) => {
                    // Keep what was there for a person to look at; never silently destroy it.
                    let _ = std::fs::rename(&path, dir.join(format!("{LAYOUT_FILE}.bad")));
                    (LayoutState::default(), LoadOutcome::Unreadable)
                }
            },
        };
        let store = Self {
            path: Some(path),
            state,
        };
        if outcome != LoadOutcome::Current {
            store.save();
        }
        (store, outcome)
    }

    pub fn state(&self) -> &LayoutState {
        &self.state
    }

    /// Changes the layout and saves it if anything changed. Returns whether it changed.
    pub fn update(&mut self, f: impl FnOnce(&mut LayoutState)) -> bool {
        let before = self.state.clone();
        f(&mut self.state);
        let changed = self.state != before;
        if changed {
            self.save();
        }
        changed
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Write then rename, so a crash mid-write never leaves half a file.
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, self.state.to_json()).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// Files that show BeastQuest ran here before (anything but the host SWF, which the app writes
/// on every launch, and the layout file itself).
pub fn folder_has_old_settings(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name != "grimlite.swf" && !name.starts_with(LAYOUT_FILE) && !name.starts_with('.')
        })
    })
}

/// Whether the settings folder held files from an earlier BeastQuest when this process
/// started. Read once, before this run writes anything there (the host SWF, the privacy
/// settings, the AI Control folder): read later, a brand-new install looks like an old one and
/// its welcome talks about menus that moved.
static FOLDER_AT_START: OnceLock<bool> = OnceLock::new();

/// Looks at the settings folder before this run writes to it (see [`FOLDER_AT_START`]). The
/// app calls this first thing in `main`.
pub fn note_settings_folder_at_start() {
    let _ = FOLDER_AT_START
        .get_or_init(|| folder_has_old_settings(&grimlite_bot::privacy::data_dir()));
}

static STORE: OnceLock<Mutex<LayoutStore>> = OnceLock::new();

/// The app's layout, loaded from the settings folder on first use.
pub fn store() -> MutexGuard<'static, LayoutStore> {
    STORE
        .get_or_init(|| {
            // Unit tests never touch the real settings folder.
            if cfg!(test) {
                return Mutex::new(LayoutStore::in_memory(LayoutState::default()));
            }
            let dir = grimlite_bot::privacy::data_dir();
            let existing = *FOLDER_AT_START.get_or_init(|| folder_has_old_settings(&dir));
            let (store, outcome) = LayoutStore::load(&dir, existing);
            if outcome != LoadOutcome::Current {
                eprintln!("layout: {outcome:?} ({})", dir.join(LAYOUT_FILE).shown());
            }
            Mutex::new(store)
        })
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bq-layout-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sidebar_and_dock_choices_are_saved_and_restored() {
        let dir = temp_dir("roundtrip");
        let (mut store, outcome) = LayoutStore::load(&dir, false);
        assert_eq!(
            outcome,
            LoadOutcome::Fresh {
                existing_install: false
            }
        );
        assert!(
            store.state().is_docked("grimlite_fast_travel"),
            "tools dock by default"
        );

        assert!(store.update(|s| {
            s.sidebar_collapsed = true;
            s.floating.insert("grimlite_fast_travel".into());
            s.dock_widths.insert("grimlite_bot_manager".into(), 612.0);
        }));
        // An unchanged update writes nothing and says so.
        assert!(!store.update(|s| s.sidebar_collapsed = true));

        let (again, outcome) = LayoutStore::load(&dir, true);
        assert_eq!(outcome, LoadOutcome::Current);
        assert!(again.state().sidebar_collapsed);
        assert!(!again.state().is_docked("grimlite_fast_travel"));
        assert!(again.state().is_docked("grimlite_bot_manager"));
        assert_eq!(
            again
                .state()
                .dock_width("grimlite_bot_manager", 400.0, 1600.0),
            612.0
        );
        // A tool with no saved width uses its own default.
        assert_eq!(
            again.state().dock_width("grimlite_loaders", 420.0, 1600.0),
            420.0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tour_choices_and_course_progress_survive_a_restart() {
        let dir = temp_dir("course");
        let (mut store, _) = LayoutStore::load(&dir, false);
        assert!(store.update(|s| {
            s.tour_style = TourStyle::Course;
            s.tour_audience = Audience::Switching;
            s.course.current = Some("find-script".into());
            s.course.done.insert("connect-safely".into());
            s.course.skipped.insert("log-in".into());
            s.course.ticked.insert("find-script/open".into());
        }));
        let (again, outcome) = LayoutStore::load(&dir, true);
        assert_eq!(outcome, LoadOutcome::Current);
        assert_eq!(again.state().tour_style, TourStyle::Course);
        assert_eq!(again.state().tour_audience, Audience::Switching);
        assert_eq!(again.state().course, store.state().course);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_version_2_file_loads_with_a_fresh_course_and_shows_the_new_tour() {
        let raw = r#"{"version": 2, "tour_seen": 1, "setup_seen": 1, "tour_style": "sideways", "course": [1, 2]}"#;
        let (s, v) = LayoutState::from_json(raw).unwrap();
        assert_eq!(v, 2);
        assert_eq!(s.tour_style, TourStyle::Look, "unknown values take the default");
        assert_eq!(s.course, CourseProgress::default(), "a malformed course is ignored");
        assert!(s.tour_due(), "the new tour is offered once");
        assert!(!s.setup_due());
    }

    #[test]
    fn dock_width_stays_within_limits() {
        let s = LayoutState::default();
        assert_eq!(s.dock_width("x", 100.0, 1600.0), DOCK_MIN_WIDTH);
        assert_eq!(s.dock_width("x", 5000.0, 1000.0), 600.0);
        // A tiny window still leaves the minimum.
        assert_eq!(s.dock_width("x", 500.0, 300.0), DOCK_MIN_WIDTH);
        assert_eq!(clamp_dock_width(f32::NAN, 1000.0), DOCK_MIN_WIDTH);
    }

    #[test]
    fn tour_shows_once_and_skipping_counts_as_seen() {
        let dir = temp_dir("tour");
        let (mut store, _) = LayoutStore::load(&dir, false);
        assert!(store.state().tour_due());
        // Skip and finish both record the current tour version.
        store.update(|s| s.tour_seen = TOUR_VERSION);
        let (again, _) = LayoutStore::load(&dir, false);
        assert!(!again.state().tour_due());
        // A newer tour (version bump) shows again.
        let older = LayoutState {
            tour_seen: TOUR_VERSION - 1,
            ..LayoutState::default()
        };
        assert!(older.tour_due());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_install_without_a_layout_file_migrates_to_docked_layout_and_tour() {
        let dir = temp_dir("migrate");
        // What the old build left: settings, no layout file.
        std::fs::write(dir.join("proxy.txt"), "socks5h://127.0.0.1:25345\n").unwrap();
        std::fs::write(dir.join("grimlite.swf"), b"swf").unwrap();
        assert!(folder_has_old_settings(&dir));
        let (store, outcome) = LayoutStore::load(&dir, folder_has_old_settings(&dir));
        assert_eq!(
            outcome,
            LoadOutcome::Fresh {
                existing_install: true
            }
        );
        let s = store.state();
        assert!(s.upgraded_from_top_bar, "the tour says what moved");
        assert!(s.tour_due());
        assert!(!s.setup_due(), "an upgrade keeps its settings and skips the setup screen");
        assert!(s.floating.is_empty(), "every tool opens docked");
        // The migration was written, so the next start reads a current file.
        let (_, outcome) = LayoutStore::load(&dir, true);
        assert_eq!(outcome, LoadOutcome::Current);
        // Nothing else in the folder was touched.
        assert_eq!(
            std::fs::read_to_string(dir.join("proxy.txt")).unwrap(),
            "socks5h://127.0.0.1:25345\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_1_file_gets_the_new_fields_without_the_setup_screen() {
        let dir = temp_dir("v1");
        // Exactly what a version 1 build wrote.
        std::fs::write(
            dir.join(LAYOUT_FILE),
            r#"{"dock_widths":{},"floating":[],"sidebar_collapsed":false,"tour_seen":1,"upgraded_from_top_bar":true,"version":1}"#,
        )
        .unwrap();
        let (store, outcome) = LayoutStore::load(&dir, true);
        assert_eq!(outcome, LoadOutcome::Migrated { from_version: 1 });
        let s = store.state();
        // No setup screen; the tour changed since (version 2 asks how to learn), so it is
        // offered once.
        assert!(!s.setup_due() && s.tour_due() && !s.tour_next_start);
        assert_eq!(s.tour_seen, 1);
        let (again, outcome) = LayoutStore::load(&dir, true);
        assert_eq!(outcome, LoadOutcome::Current);
        assert_eq!(again.state(), s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_install_gets_setup_then_the_tour_and_both_stay_seen_after_a_restart() {
        let dir = temp_dir("seen");
        let (mut store, _) = LayoutStore::load(&dir, false);
        assert!(store.state().setup_due() && store.state().tour_due());
        store.update(|s| s.setup_seen = SETUP_VERSION);
        store.update(|s| s.tour_seen = TOUR_VERSION);
        // Restart.
        let (mut store, outcome) = LayoutStore::load(&dir, true);
        assert_eq!(outcome, LoadOutcome::Current);
        assert!(!store.state().setup_due() && !store.state().tour_due());
        // "Show the tour next time BeastQuest starts" survives a restart and makes it due.
        store.update(|s| s.tour_next_start = true);
        let (mut store, _) = LayoutStore::load(&dir, true);
        assert!(store.state().tour_due() && !store.state().setup_due());
        // That launch's tour clears it, and the next restart has nothing due.
        store.update(|s| s.tour_next_start = false);
        let (store, _) = LayoutStore::load(&dir, true);
        assert!(!store.state().tour_due() && !store.state().setup_due());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A first launch writes its own files (privacy settings, the AI Control folder, the
    /// control note) before the layout loads; looked at only then, the folder would pass for an
    /// old install. Looked at when the process starts, it does not.
    #[test]
    fn files_this_run_writes_do_not_make_a_fresh_install_an_upgrade() {
        let dir = temp_dir("first-run");
        let at_start = folder_has_old_settings(&dir);
        std::fs::write(dir.join("grimlite.swf"), b"swf").unwrap();
        std::fs::write(dir.join("privacy.json"), b"{}").unwrap();
        std::fs::write(dir.join("beastquest-control.txt"), b"").unwrap();
        std::fs::create_dir_all(dir.join("control")).unwrap();
        assert!(folder_has_old_settings(&dir), "read late, the folder looks used");
        let (store, outcome) = LayoutStore::load(&dir, at_start);
        assert_eq!(outcome, LoadOutcome::Fresh { existing_install: false });
        assert!(!store.state().upgraded_from_top_bar, "a new user is not told menus moved");
        assert!(store.state().setup_due(), "a new user gets the setup screen");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_folder_without_a_layout_is_an_upgrade() {
        let dir = temp_dir("old-install");
        std::fs::write(dir.join("privacy.json"), b"{}").unwrap();
        let at_start = folder_has_old_settings(&dir);
        let (store, outcome) = LayoutStore::load(&dir, at_start);
        assert_eq!(outcome, LoadOutcome::Fresh { existing_install: true });
        assert!(store.state().upgraded_from_top_bar, "someone from the top-bar layout is told");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fresh_folder_is_not_an_upgrade() {
        let dir = temp_dir("fresh");
        std::fs::write(dir.join("grimlite.swf"), b"swf").unwrap();
        assert!(!folder_has_old_settings(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn older_and_partial_files_load_and_are_rewritten_current() {
        let dir = temp_dir("partial");
        // Version 0 file with a field of the wrong type and an unknown field.
        std::fs::write(
            dir.join(LAYOUT_FILE),
            r#"{"floating":["grimlite_logs", 7, ""],"dock_widths":{"grimlite_logs":-3,"scripts_window":700},"sidebar_collapsed":"yes","future":1}"#,
        )
        .unwrap();
        let (store, outcome) = LayoutStore::load(&dir, true);
        assert_eq!(outcome, LoadOutcome::Migrated { from_version: 0 });
        let s = store.state();
        assert_eq!(s.floating.iter().collect::<Vec<_>>(), ["grimlite_logs"]);
        assert_eq!(s.dock_widths.get("scripts_window"), Some(&700.0));
        assert!(
            !s.dock_widths.contains_key("grimlite_logs"),
            "bad widths dropped"
        );
        assert!(!s.sidebar_collapsed, "malformed field takes its default");
        let raw = std::fs::read_to_string(dir.join(LAYOUT_FILE)).unwrap();
        assert!(raw.contains(&format!("\"version\": {LAYOUT_VERSION}")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_file_is_kept_aside_and_defaults_used() {
        let dir = temp_dir("bad");
        std::fs::write(dir.join(LAYOUT_FILE), "{not json").unwrap();
        let (store, outcome) = LayoutStore::load(&dir, true);
        assert_eq!(outcome, LoadOutcome::Unreadable);
        assert_eq!(store.state(), &LayoutState::default());
        assert_eq!(
            std::fs::read_to_string(dir.join(format!("{LAYOUT_FILE}.bad"))).unwrap(),
            "{not json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
