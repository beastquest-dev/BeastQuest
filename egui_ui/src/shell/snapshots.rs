//! Offscreen pictures of the desktop UI, rendered on the GPU with egui's own test renderer
//! (`egui_kittest`, wgpu), with no window and no game. Every picture is also a snapshot test: a
//! later change that moves pixels past the threshold fails `cargo test` and leaves a
//! `.diff.png` beside the picture.
//!
//! Pictures live in `docs/screenshots/design/`. To accept a deliberate change, run
//! `UPDATE_SNAPSHOTS=1 cargo test -p grimlite_egui --lib --release snapshots` and read the new
//! pictures before committing them.
//!
//! The desktop UI is driven exactly as the app drives it (`Context::run_ui` with the root `Ui`
//! handed to `show_desktop`), not through the test kit's own wrapper, which adds a margin.
//!
//! The UI font is Arial from the system fonts folder, the font the app itself ends up with (it
//! asks fontdb for the default sans-serif, which is Arial on macOS). Without that file the
//! pictures fall back to egui's built-in font, so they are rendered but not compared.

use super::{layout, onboarding, tour};
use crate::{GrimliteUi, TabDescriptor};
use egui::{Context, Rect, Vec2};
use egui_kittest::TestRenderer as _;
use egui_kittest::{SnapshotOptions, wgpu::WgpuTestRenderer};
use grimlite_bot::Bot;
use grimlite_bot::state::PlayerSnapshot;
use std::path::PathBuf;
use std::sync::Arc;

mod discovery;

/// A common laptop window, a little larger than the size the app opens at (the game's 960 x 550
/// stage plus the sidebar and top bar).
pub const NORMAL: Vec2 = Vec2::new(1280.0, 800.0);
/// The smallest window the app allows ([`super::MIN_WINDOW_SIZE`]).
pub const MINIMUM: Vec2 = Vec2::new(super::MIN_WINDOW_SIZE.0, super::MIN_WINDOW_SIZE.1);

const ARIAL: &str = "/System/Library/Fonts/Supplemental/Arial.ttf";

fn output_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/screenshots/design")
}

/// The bundled bots, which the public copy of the source leaves out.
pub(crate) fn bots_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../bots")
}

/// True when `folder`, which the public copy of the source leaves out, is not there, so `test`
/// has nothing to check. Says so straight to stderr: the test runner hides what a passing test
/// prints.
pub(crate) fn left_out(test: &str, folder: &std::path::Path, what: &str) -> bool {
    use std::io::Write as _;
    if folder.exists() {
        return false;
    }
    let _ = writeln!(std::io::stderr(), "skipped {test}: this copy has no {what}");
    true
}

/// True when the pictures to compare with are not in this copy. `UPDATE_SNAPSHOTS` writes new
/// ones, so it never skips.
fn no_pictures(test: &str) -> bool {
    std::env::var_os("UPDATE_SNAPSHOTS").is_none() && left_out(test, &output_dir(), "docs/screenshots/design folder")
}

/// Stand-in state for one picture: the whole UI over a bot with no game attached.
pub struct Fixture {
    pub ui: GrimliteUi,
    pub tabs: Vec<TabDescriptor>,
    pub bot: Arc<Bot>,
}

impl Fixture {
    /// `logged_in`: a made-up level 100 character standing in Battleon.
    pub fn new(logged_in: bool) -> Self {
        let bot = Bot::new();
        if logged_in {
            bot.state.update_player(PlayerSnapshot {
                logged_in: true,
                username: "Testhero".into(),
                hp: 2450,
                max_hp: 3100,
                mp: 80,
                max_mp: 100,
                level: 100,
                gold: 1_250_000,
                map: "battleon".into(),
                cell: "Enter".into(),
                pad: "Spawn".into(),
                state: 1,
                alive: true,
                target_name: String::new(),
                target_hp: 0,
                target_max_hp: 0,
                ..Default::default()
            });
        }
        // AI Control as a fresh install shows it: the server off, no clients.
        let mut ui = GrimliteUi::new(bot.clone(), None, None)
            .with_perf_bridge(Arc::new(crate::perf::PerfBridge::new(crate::perf::PerfView::default())))
            .with_control_bridge(Arc::new(crate::ai_control::ControlBridge::new(
                crate::ai_control::ControlView::default(),
            )));
        ui.tools
            .performance
            .freeze_resources(crate::system::ResourceSnapshot {
                cpu_percent: 6.5,
                ram_mb: 412.0,
                peak_ram_mb: 455.0,
                uptime_secs: 2 * 3600 + 14 * 60,
            });
        Self {
            ui,
            tabs: vec![TabDescriptor {
                id: 1,
                label: if logged_in { "Testhero".into() } else { "Account #1".into() },
                logged_in,
                account_known: logged_in,
                bot_running: false,
                low_resource: false,
                low_memory: false,
            }],
            bot,
        }
    }
}

/// One UI being pictured: its egui context, renderer and stand-in state.
pub struct Shot {
    pub ctx: Context,
    pub fixture: Fixture,
    size: Vec2,
    renderer: WgpuTestRenderer,
    last: Option<egui::FullOutput>,
    /// The game area the last pass left free.
    pub game_rect: Rect,
    has_font: bool,
}

impl Shot {
    pub fn new(fixture: Fixture, size: Vec2) -> Self {
        let ctx = Context::default();
        let font = std::fs::read(ARIAL).ok();
        let has_font = font.is_some();
        if let Some(bytes) = font {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("system-ui".into(), Arc::new(egui::FontData::from_owned(bytes)));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "system-ui".into());
            ctx.set_fonts(fonts);
        }
        // No animation in pictures: every pass shows the settled state.
        ctx.all_styles_mut(|s| s.animation_time = 0.0);
        let mut shot = Self {
            ctx,
            fixture,
            size,
            renderer: WgpuTestRenderer::new(),
            last: None,
            game_rect: Rect::NOTHING,
            has_font,
        };
        shot.passes(1);
        // Plugins log a timestamped line as they load; pictures start from empty logs.
        shot.fixture.bot.logs.clear_debug();
        shot.fixture.bot.logs.clear_script();
        shot.fixture.bot.logs.clear_chat();
        shot.passes(3);
        shot
    }

    /// Runs `n` UI passes with no input but the window size.
    /// What the last pass drew.
    pub fn last_output(&self) -> &egui::FullOutput {
        self.last.as_ref().expect("a pass ran")
    }

    pub fn passes(&mut self, n: usize) {
        for _ in 0..n {
            self.pass(Vec::new());
        }
    }

    /// Runs one UI pass with `events` as input.
    pub fn pass(&mut self, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        crate::theme::reset_primary_counts(&self.ctx);
        let f = &mut self.fixture;
        let mut game = Rect::NOTHING;
        let mut out = self.ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            let tabs = f.tabs.clone();
            game = f.ui.show_desktop(&ctx, ui, &tabs, 1).game_rect;
            // Where the app draws the game: a plain stand-in so the shell is what reads.
            let p = ctx.layer_painter(egui::LayerId::background());
            p.rect_filled(game, 0.0, crate::theme::Palette::BG_INPUT);
            p.text(
                game.center(),
                egui::Align2::CENTER_CENTER,
                "Game",
                egui::FontId::proportional(crate::theme::Type::HEADING),
                crate::theme::Palette::BORDER_STRONG,
            );
        });
        self.renderer.handle_delta(&mut out.textures_delta);
        self.game_rect = game;
        self.last = Some(out);
    }

    /// Presses `key` with no modifiers (one pass).
    pub fn key(&mut self, key: egui::Key) {
        let ev = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        self.pass(vec![ev(true), ev(false)]);
    }

    /// Renders the last pass, compares it with `name.png` (or writes it, with
    /// `UPDATE_SNAPSHOTS=1`), and returns the failure text instead of panicking so one test can
    /// report every picture.
    pub fn snap(&mut self, name: &str) -> Option<String> {
        // A window that reads from disk on a thread (Scripts) is pictured once it has read.
        let started = std::time::Instant::now();
        while self.fixture.ui.tools.scripts.is_loading() && started.elapsed() < std::time::Duration::from_secs(10) {
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.passes(1);
        }
        // A third of a second at 60 frames a second, so a scroll the view asked for (the tour
        // bringing a sidebar section into view) has finished before the picture is taken.
        self.passes(20);
        // One primary action per view: no window draws two filled gold buttons.
        if let Some(n) = crate::theme::primary_counts(&self.ctx).values().copied().find(|n| *n > 1) {
            return Some(format!("{name}: {n} primary buttons in one view"));
        }
        let out = self.last.as_ref().expect("a pass ran");
        // No picture names a home folder, this checkout or the account (read from the text
        // egui laid out, before any pixels are compared).
        let leaked = leaks(out);
        if !leaked.is_empty() {
            return Some(format!("{name}: draws a home folder, the checkout or the account name: {leaked:?}"));
        }
        let image = match self.renderer.render(&self.ctx, out) {
            Ok(i) => i,
            Err(e) => return Some(format!("{name}: could not render: {e}")),
        };
        if !self.has_font {
            if name.starts_with("tools/bot-maker-") && std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
                let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/bot-maker-snapshots");
                let path = dir.join(format!("{}.png", name.trim_start_matches("tools/")));
                if let Err(e) = std::fs::create_dir_all(dir) { return Some(e.to_string()); }
                if let Err(e) = image.save(path) { return Some(e.to_string()); }
            }
            return None;
        }
        let opts = SnapshotOptions::new()
            .output_path(output_dir())
            .threshold(0.6)
            .max_failed_pixels(8);
        egui_kittest::try_image_snapshot_options(&image, name, &opts)
            .err()
            .map(|e| format!("{name}: {e}"))
    }
}

/// Puts the shared layout in a known state: setup and tour seen, every tool docked, labels on.
/// Also forgets the privacy settings, which other tests write as a side effect of saving a
/// proxy (`proxy_ever_configured`), so the Proxy window always draws from a fresh install.
pub fn reset_layout() {
    let _ = std::fs::remove_file(grimlite_bot::privacy::settings::GatePaths::standard().settings);
    layout::store().update(|s| {
        *s = layout::LayoutState {
            setup_seen: layout::SETUP_VERSION,
            tour_seen: layout::TOUR_VERSION,
            ..layout::LayoutState::default()
        };
    });
}

/// Size suffix for picture names.
pub fn size_tag(size: Vec2) -> &'static str {
    if size == NORMAL { "normal" } else { "min" }
}

/// File-name form of a label ("Shop & Quest Loader" to "shop-quest-loader").
pub fn slug(label: &str) -> String {
    let mut out = String::new();
    for c in label.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_owned()
}

/// The real home folder, before [`lock`] points `HOME` at the scratch folder.
static REAL_HOME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// What no picture may draw: the real home folder, the scratch home, this checkout's folder
/// (raw and resolved) and the account name. Pictures are committed and shared, so text that
/// names who built them or where would leak into tracked pixels, and goldens that hold it only
/// match in one folder for one person.
fn leak_needles() -> (Vec<String>, Option<String>) {
    let mut paths: Vec<String> = Vec::new();
    let mut push = |p: &std::path::Path| {
        let s = p.to_string_lossy().trim_end_matches('/').to_string();
        if s.len() > 1 && !paths.contains(&s) {
            paths.push(s);
        }
    };
    let real_home = REAL_HOME.get().cloned().flatten();
    if let Some(home) = &real_home {
        push(std::path::Path::new(home));
    }
    if let Some(home) = std::env::var_os("HOME") {
        push(std::path::Path::new(&home));
    }
    let checkout = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    push(&checkout);
    if let Ok(c) = checkout.canonicalize() {
        push(&c);
    }
    let account = std::env::var("USER")
        .ok()
        .or_else(|| real_home.as_deref().and_then(|h| std::path::Path::new(h).file_name().map(|n| n.to_string_lossy().into_owned())))
        .filter(|a| a.chars().count() >= 3);
    (paths, account)
}

/// Every piece of text in `out`, as egui laid it out (labels, buttons, fields, tooltips).
pub(crate) fn drawn_text(out: &egui::FullOutput) -> Vec<String> {
    fn walk(shape: &egui::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => texts.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, texts)),
            _ => {}
        }
    }
    let mut texts = Vec::new();
    for clipped in &out.shapes {
        walk(&clipped.shape, &mut texts);
    }
    texts
}

/// True when `word` stands alone in `text`, not inside a longer name such as `skua-runner`
/// or `Testhero`, so a short account name only matches where it is the name itself.
fn has_word(text: &str, word: &str) -> bool {
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !before.is_some_and(name_char) && !after.is_some_and(name_char)
    })
}

/// The drawn text that names a home folder, this checkout or the account (see [`leak_needles`]).
pub fn leaks(out: &egui::FullOutput) -> Vec<String> {
    let (paths, account) = leak_needles();
    let mut found = Vec::new();
    for text in drawn_text(out) {
        let hit = paths.iter().any(|p| text.contains(p.as_str()))
            || account.as_deref().is_some_and(|a| has_word(&text, a));
        if hit && !found.contains(&text) {
            found.push(text);
        }
    }
    found
}

/// Every test that changes the shared layout file locks this first.
pub static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Locks [`LOCK`]. The first call also points `HOME` at an empty folder of this test process
/// in the temp folder (never inside the source tree, which may be read-only), so no picture
/// reads the owner's real settings, proxy, accounts or script library (the app finds every one
/// of them from `HOME`).
pub fn lock() -> std::sync::MutexGuard<'static, ()> {
    static HOME: std::sync::Once = std::sync::Once::new();
    HOME.call_once(|| {
        let _ = REAL_HOME.set(std::env::var("HOME").ok());
        let home = std::env::temp_dir().join(format!("bq-design-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("scratch home for pictures");
        // SAFETY: set once, before any picture is built, while every picture test waits on the
        // lock below; the other tests in this crate read no environment variables.
        unsafe { std::env::set_var("HOME", &home) };
    });
    LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::TOOLS;

    fn report(failures: &[String]) {
        assert!(failures.is_empty(), "snapshots changed:\n{}", failures.join("\n"));
    }

    /// The leak check reads laid-out text: a label naming the home folder or the checkout fails,
    /// the same text written with `~` passes.
    #[test]
    fn the_leak_check_catches_a_drawn_home_folder_or_checkout() {
        let _g = lock();
        let draw = |text: String| {
            let ctx = egui::Context::default();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.label(text.clone());
            });
            out.textures_delta.clear();
            out
        };
        let home = std::env::var("HOME").expect("lock sets HOME");
        let real = REAL_HOME.get().cloned().flatten();
        let checkout = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        for leak in [
            format!("Folder: {home}/Library/Caches/BeastQuest/plugins"),
            format!("{}/target", checkout.display()),
        ]
        .into_iter()
        .chain(real.map(|r| format!("could not read {r}/Documents/x.lua")))
        {
            assert_eq!(leaks(&draw(leak.clone())), vec![leak.clone()], "missed: {leak}");
        }
        let shown = grimlite_bot::home_path::display_path(&PathBuf::from(&home).join("Library/Caches/BeastQuest/plugins"));
        assert_eq!(shown, "~/Library/Caches/BeastQuest/plugins");
        assert!(leaks(&draw(format!("Folder: {shown}"))).is_empty());
    }

    #[test]
    fn a_short_name_inside_a_longer_one_is_not_the_account() {
        assert!(has_word("by alex", "alex"));
        assert!(has_word("/Users/alex/x", "alex"));
        assert!(!has_word("alexandra", "alex"));
        assert!(!has_word("skua-runner", "runner"));
    }

    #[test]
    fn snapshots_shell() {
        if no_pictures("snapshots_shell") {
            return;
        }
        let _g = lock();
        let mut failures = Vec::new();
        for size in [NORMAL, MINIMUM] {
            for logged_in in [false, true] {
                reset_layout();
                let mut s = Shot::new(Fixture::new(logged_in), size);
                let state = if logged_in { "logged-in" } else { "logged-out" };
                failures.extend(s.snap(&format!("shell/{state}-{}", size_tag(size))));
            }
            reset_layout();
            layout::store().update(|s| s.sidebar_collapsed = true);
            let mut s = Shot::new(Fixture::new(false), size);
            failures.extend(s.snap(&format!("shell/icons-only-{}", size_tag(size))));
            // The Settings menu open: one icon column, one label edge.
            reset_layout();
            let mut s = Shot::new(Fixture::new(false), size);
            egui::Popup::open_id(&s.ctx, crate::shell::settings_menu_id());
            failures.extend(s.snap(&format!("shell/settings-menu-{}", size_tag(size))));
        }
        reset_layout();
        report(&failures);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "local desktop with a Skua library and BEASTQUEST_SKUA_RUNNER"]
    fn skua_desktop_preview() {
        use grimlite_bot::control::{exec::ControlHost, launcher::{HelperLauncher, LauncherConfig},
            registry::TabRegistry, server::ControlServer};
        use grimlite_bot::script_library::skua;
        use crate::tools::scripts::ScriptsWindow;

        let _guard = lock();
        reset_layout();
        let root = PathBuf::from(std::env::var_os("BQ_REAL_LIBRARY").unwrap());
        let path = PathBuf::from(std::env::var_os("BQ_REAL_CS").unwrap());
        let state = PathBuf::from(std::env::var_os("HOME").unwrap()).join("temp-state.json");
        let mut fixture = Fixture::new(true);
        let tabs = Arc::new(TabRegistry::default());
        tabs.register(1, &fixture.bot);
        let host = Arc::new(ControlHost::new(tabs, root.clone(), state.clone()));
        let server = ControlServer::new(host, "test");
        let launcher = HelperLauncher::new(&server, LauncherConfig::app_default());
        skua::install_launcher(Some(launcher));
        let mut scripts = ScriptsWindow::with_paths(fixture.bot.clone(), root, state);
        scripts.preview_local_skua(&path);
        fixture.ui.tools.scripts = scripts;
        fixture.ui.set_tool_open("scripts_window", true);
        let mut shot = Shot::new(fixture, Vec2::new(1261.0, 657.0));
        shot.passes(20);
        let out = shot.last.as_ref().unwrap();
        let text = drawn_text(out);
        assert!(leaks(out).is_empty());
        assert!(text.iter().any(|s| s == "Run"));
        assert!(!text.iter().any(|s| s.contains("can't run here")));
        if let Some(png) = std::env::var_os("BQ_PREVIEW_PNG") {
            shot.renderer.render(&shot.ctx, out).unwrap().save(png).unwrap();
        }
        skua::install_launcher(None);
        server.shutdown();
    }

    #[test]
    fn snapshots_bot_maker() {
        use crate::tools::scripts::{ScriptsWindow, farm};
        if no_pictures("snapshots_bot_maker") {
            return;
        }
        let _g = lock();
        let mut failures = Vec::new();
        for (size, mode) in [(NORMAL, "normal"), (MINIMUM, "min"), (NORMAL, "popped")] {
            for page in [
                "start",
                "ready",
                "folders",
                "question",
                "plan",
                "review",
                "edit",
                "options",
                "share",
                "running",
                "report",
                "files-passed",
                "files-refused",
                "files-shared",
            ] {
                reset_layout();
                let dir = farm::tests::library("maker-pictures");
                if mode == "popped" {
                    crate::shell::dock::set_floating(farm::WINDOW_ID, true);
                }
                if mode == "min" {
                    layout::store().update(|s| {
                        s.dock_widths.insert(farm::WINDOW_ID.into(), 360.);
                    });
                }
                let mine = dir
                    .join(grimlite_bot::script_library::MY_SCRIPTS_DIR)
                    .join("Items");
                std::fs::create_dir_all(&mine).unwrap();
                std::fs::write(mine.join("Bone Dust.gbot"), r#"{"Commands":[]}"#).unwrap();
                let mut f = Fixture::new(true);
                let mut scripts =
                    ScriptsWindow::with_paths(f.bot.clone(), dir.clone(), dir.join("state.json"));
                scripts.farm.test_store = Some(dir.join("runs"));
                scripts.fixture_farm(None, false);
                scripts.fixture_maker(page);
                f.ui.tools.scripts = scripts;
                f.ui.set_tool_open("grimlite_bot_manager", true);
                failures.extend(Shot::new(f, size).snap(&format!("tools/bot-maker-{page}-{mode}")));
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
        reset_layout();
        report(&failures);
    }

    #[test]
    fn snapshots_tool_windows() {
        if no_pictures("snapshots_tool_windows") {
            return;
        }
        let _g = lock();
        let mut failures = Vec::new();
        for size in [NORMAL, MINIMUM] {
            for tool in TOOLS {
                reset_layout();
                let mut f = Fixture::new(tool.window_id != "grimlite_account_manager");
                f.ui.set_tool_open(tool.window_id, true);
                let mut s = Shot::new(f, size);
                failures.extend(s.snap(&format!("tools/{}-{}", slug(tool.label), size_tag(size))));
            }
        }
        // Keyboard: Tab moves into the Proxy window and the gold focus ring shows where.
        reset_layout();
        let mut f = Fixture::new(true);
        f.ui.set_tool_open("beastquest_privacy", true);
        let mut s = Shot::new(f, NORMAL);
        for _ in 0..3 {
            s.key(egui::Key::Tab);
        }
        assert!(crate::theme::focus_ring(&s.ctx).is_some(), "Tab reached a control");
        failures.extend(s.snap("tools/proxy-keyboard-focus-normal"));
        reset_layout();
        // The library page as the app shows it on a first run: the bundled bots, and the library offer.
        let mut f = Fixture::new(true);
        f.ui.set_tool_open("scripts_window", true);
        f.ui.tools
            .scripts
            .use_bundled(bots_dir());
        let mut s = Shot::new(f, NORMAL);
        failures.extend(s.snap("tools/farm-library-bundled-normal"));
        reset_layout();
        // Farm's pages over a made-up library: home, a goal, a failed run, Bot Maker, the steps.
        for size in [NORMAL, MINIMUM] {
            use crate::tools::scripts::{ScriptsWindow, farm};
            for page in ["home", "more", "goal", "all", "failed", "make", "make2", "make3", "steps"] {
                reset_layout();
                let dir = farm::tests::library("pictures");
                let store = dir.join("runs");
                let runs = grimlite_bot::engine::run_record::RunStore::new(store.clone());
                for (n, name, outcome) in [(2, "GoldBot.gbot", "finished"), (1, "GoldBroken.cs", "error")] {
                    runs.save(&farm::tests::record_for(Some("Testhero"), n, name, outcome, "x"), std::time::SystemTime::now()).unwrap();
                }
                let mut f = Fixture::new(true);
                let mut scripts = ScriptsWindow::with_paths(f.bot.clone(), dir.clone(), dir.join("state.json"));
                scripts.farm.test_store = Some(store);
                scripts.templates.fixture_drop();
                scripts.fixture_farm((page == "goal").then_some(1), page == "failed");
                match page {
                    "more" => scripts.farm.go(farm::Page::More),
                    "all" => scripts.farm.go(farm::Page::List(farm::Scope::All)),
                    "make" | "make2" | "make3" => {
                        let step = ["make", "make2", "make3"].iter().position(|p| *p == page).unwrap();
                        scripts.templates.fixture_step(step);
                        scripts.farm.go(farm::Page::Make);
                    }
                    "steps" => scripts.farm.go(farm::Page::Steps),
                    _ => {}
                }
                f.ui.tools.scripts = scripts;
                f.ui.set_tool_open("grimlite_bot_manager", true);
                let mut s = Shot::new(f, size);
                failures.extend(s.snap(&format!("tools/farm-{page}-{}", size_tag(size))));
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
        reset_layout();
        // Restore built-in classes asks first.
        let mut f = Fixture::new(true);
        f.ui.set_tool_open("grimlite_smart_combat", true);
        f.ui.tools.smart_combat.ask_restore();
        let mut s = Shot::new(f, NORMAL);
        failures.extend(s.snap("tools/smart-combat-restore-confirm-normal"));
        reset_layout();
        report(&failures);
    }

    /// Report a problem: the question, then the report, over made-up facts.
    #[test]
    fn snapshots_report_problem() {
        use grimlite_bot::report::{Facts, game_options};
        if no_pictures("snapshots_report_problem") {
            return;
        }
        let _g = lock();
        let mut failures = Vec::new();
        for size in [NORMAL, MINIMUM] {
            reset_layout();
            let mut f = Fixture::new(true);
            f.ui.tools.report.fixture = Some(Facts {
                app_version: "1.0.0".into(),
                app_build: Some("1.0.0".into()),
                macos_version: Some("27.0".into()),
                chip: Some("Apple M1".into()),
                memory_bytes: Some(8 << 30),
                app_memory_bytes: Some(812 << 20),
                open_tabs: Some(1),
                game_options: game_options(&grimlite_bot::options::BotOptions::default()),
                performance: vec![("Render scale", "Full".into())],
                helper_ready: false,
                helper_running: false,
                ai_control: Some(false),
            });
            let mut s = Shot::new(f, size);
            crate::tools::report::request(&s.ctx);
            failures.extend(s.snap(&format!("tools/report-problem-ask-{}", size_tag(size))));
            s.fixture.ui.tools.report.collect_next_pass();
            failures.extend(s.snap(&format!("tools/report-problem-ready-{}", size_tag(size))));
        }
        reset_layout();
        report(&failures);
    }

    #[test]
    fn snapshots_setup_pages() {
        if no_pictures("snapshots_setup_pages") {
            return;
        }
        let _g = lock();
        let mut failures = Vec::new();
        for size in [NORMAL, MINIMUM] {
            for (i, page) in onboarding::PAGES.iter().enumerate() {
                reset_layout();
                let mut s = Shot::new(Fixture::new(false), size);
                onboarding::open_setup_at(&s.ctx, *page);
                let name = format!("setup/{}-{}-{}", i + 1, slug(&format!("{page:?}")), size_tag(size));
                failures.extend(s.snap(&name));
            }
        }
        reset_layout();
        report(&failures);
    }

    #[test]
    fn snapshots_tour() {
        if no_pictures("snapshots_tour") {
            return;
        }
        let _g = lock();
        let mut failures = Vec::new();
        for size in [NORMAL, MINIMUM] {
            use crate::shell::layout::{Audience, TourStyle};
            for (style, audience, tag) in [
                (TourStyle::Look, Audience::New, "look-new"),
                (TourStyle::Look, Audience::Switching, "look-switching"),
                (TourStyle::Course, Audience::New, "course-new"),
                (TourStyle::Course, Audience::Switching, "course-switching"),
            ] {
                reset_layout();
                let mut s = Shot::new(Fixture::new(false), size);
                tour::start_choosing(&s.ctx, style, audience);
                failures.extend(s.snap(&format!("tour/start-{tag}-{}", size_tag(size))));
            }
            for (audience, tag) in [(Audience::New, "new"), (Audience::Switching, "switching")] {
                for i in 0..tour::STEPS.len() {
                    reset_layout();
                    let mut s = Shot::new(Fixture::new(false), size);
                    tour::start_at(&s.ctx, i, audience);
                    failures.extend(s.snap(&format!("tour/step-{:02}-{tag}-{}", i + 1, size_tag(size))));
                }
            }
            for chapter in crate::shell::course::CHAPTERS {
                reset_layout();
                let mut s = Shot::new(Fixture::new(false), size);
                crate::shell::course::open_at(&s.ctx, chapter.id);
                failures.extend(s.snap(&format!("course/{}-{}", chapter.id, size_tag(size))));
                crate::shell::course::close(&s.ctx);
            }
            // Part way through: two chapters behind, two lines ticked, the chapter list open.
            reset_layout();
            layout::store().update(|p| {
                p.course.done.insert("connect-safely".into());
                p.course.skipped.insert("log-in".into());
                p.course.ticked.insert("find-script/open".into());
                p.course.ticked.insert("find-script/search".into());
            });
            let mut s = Shot::new(Fixture::new(false), size);
            crate::shell::course::open_at(&s.ctx, "find-script");
            s.ctx.data_mut(|d| d.insert_temp(egui::Id::new("beastquest_course_list_open"), true));
            failures.extend(s.snap(&format!("course/progress-{}", size_tag(size))));
            // "Show me where": the sidebar row for the chapter's tool gets a gold ring.
            reset_layout();
            let mut s = Shot::new(Fixture::new(false), size);
            crate::shell::course::open_at(&s.ctx, "class-combat");
            crate::shell::course::point_now(&s.ctx);
            failures.extend(s.snap(&format!("course/show-me-where-{}", size_tag(size))));
        }
        reset_layout();
        report(&failures);
    }
    /// The Settings menu's rect and where the first letter of every piece of text in it is drawn,
    /// from the menu's own left edge, in drawing order. Text the window already drew at the same
    /// spot with the menu closed (the tabs, the game stand-in) is under the menu, not in it.
    fn settings_menu_rows(s: &mut Shot) -> (Rect, Vec<(String, f32)>) {
        fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Text(t) => {
                    // Where the first letter is drawn, so a lead space before it counts.
                    let first = t.galley.rows.first().and_then(|r| r.glyphs.first().map(|g| r.pos.x + g.pos.x));
                    let x = t.pos.x + first.unwrap_or(t.galley.rect.min.x);
                    out.push((t.galley.text().to_owned(), egui::pos2(x, t.pos.y)));
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let texts = |s: &Shot| {
            let mut out = Vec::new();
            for clipped in &s.last_output().shapes {
                walk(&clipped.shape, &mut out);
            }
            out
        };
        let closed = texts(s);
        egui::Popup::open_id(&s.ctx, crate::shell::settings_menu_id());
        s.passes(4);
        let menu = s
            .ctx
            .memory(|m| m.area_rect(crate::shell::settings_menu_id()))
            .expect("the Settings menu is open");
        let rows = texts(s)
            .into_iter()
            .filter(|(text, pos)| menu.contains(*pos) && !closed.contains(&(text.clone(), *pos)))
            .map(|(text, pos)| (text, ((pos.x - menu.left()) * 10.0).round() / 10.0))
            .collect();
        (menu, rows)
    }

    /// Every Settings menu row's text starts at one left edge, past one shared icon column, and
    /// the menu stays inside the window. Prints the x positions (run with `--nocapture`).
    #[test]
    fn the_settings_menu_rows_share_one_left_edge() {
        let _g = lock();
        for (size, logged_in) in [
            (Vec2::new(1170.0, 600.0), false),
            (Vec2::new(1170.0, 600.0), true),
            (NORMAL, false),
            (MINIMUM, false),
            (MINIMUM, true),
        ] {
            reset_layout();
            let mut s = Shot::new(Fixture::new(logged_in), size);
            let (menu, rows) = settings_menu_rows(&mut s);
            println!("{size:?} logged_in={logged_in} menu={menu:?}");
            for (text, x) in &rows {
                println!("  x={x:>5}  {text}");
            }
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
            assert!(screen.contains_rect(menu), "{size:?}: the menu {menu:?} leaves the window");
            // Section captions ("Help", "Tools") sit at the icon column's left edge; every row
            // label, checkbox label, button and the hint line sit at the label edge.
            let captions = ["Help", "Tools"];
            let labels: Vec<&(String, f32)> = rows.iter().filter(|(t, _)| !captions.contains(&t.as_str())).collect();
            assert!(labels.len() >= 9, "too few rows found: {rows:?}");
            let edge = labels[0].1;
            for (text, x) in &labels {
                assert!((x - edge).abs() <= 0.5, "{text:?} starts at {x}, the rows at {edge}: {rows:?}");
            }
            for (text, x) in rows.iter().filter(|(t, _)| captions.contains(&t.as_str())) {
                assert!(*x < edge, "caption {text:?} at {x} is not left of the rows at {edge}");
            }
        }
        reset_layout();
    }
}
