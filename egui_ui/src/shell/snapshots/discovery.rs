//! Keyboard, pointer and rendering contract on the real native desktop. The game is
//! absent. These inputs never touch a running instance, a real profile or a real tab.
use super::*;
use crate::tools::scripts::ScriptsWindow;
use crate::tools::scripts::farm::Page;
use grimlite_bot::script_library::skua;
use std::sync::atomic::{AtomicBool, Ordering};

fn contains(s: &Shot, label: &str) -> bool {
    drawn_text(s.last_output())
        .iter()
        .any(|text| text.contains(label))
}

/// Compare actual list row coordinates, not only the model's selection.
fn visible_rows(s: &Shot) -> Vec<(String, i32)> {
    let shapes = &s.last_output().shapes;
    let texts: Vec<_> = shapes
        .iter()
        .filter_map(|clipped| {
            let egui::Shape::Text(t) = &clipped.shape else {
                return None;
            };
            (t.pos.x < s.game_rect.right() + 320.0 && clipped.clip_rect.contains(t.pos))
                .then_some((t.galley.text(), t.pos))
        })
        .collect();
    // A row is a title with its line 16 points below. The place counts too: a whole-row
    // jump would otherwise leave the same labels.
    texts
        .iter()
        .filter_map(|(_, meta)| {
            let (name, title) = texts.iter().find(|(_, pos)| {
                (pos.x - meta.x).abs() < 1.0 && (meta.y - pos.y - 16.0).abs() < 1.1
            })?;
            Some((name.to_string(), title.y.round() as i32))
        })
        .collect()
}

fn summary_value(s: &Shot, label: &str, expected: &str) {
    let loc = |phrase: &str| {
        s.last_output()
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(t) = &shape.shape
                    && t.galley.text().starts_with(phrase)
                    && shape.clip_rect.contains(t.pos)
                {
                    return Some(t.pos);
                }
                None
            })
            .unwrap_or_else(|| panic!("Missing {phrase}. {:?}", drawn_text(s.last_output())))
    };
    let heading = loc(label);
    let value = loc(expected);
    assert!(
        value.x > heading.x && (value.y - heading.y).abs() < 5.0,
        "{expected} is not beside {label}"
    );
}
fn scroll_results(s: &mut Shot) {
    let pos = egui::pos2(s.game_rect.right() + 126.0, s.size.y - 92.0);
    s.pass(vec![egui::Event::PointerMoved(pos)]);
    s.pass(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -386.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    }]);
    s.pass(vec![egui::Event::PointerGone]);
    s.passes(60);
}

fn click(s: &mut Shot, label: &str) {
    let point = s
        .last_output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(t)
                if t.galley.text() == label || t.galley.text().starts_with(label) =>
            {
                let rect = t.visual_bounding_rect().intersect(clipped.clip_rect);
                let inside = matches!(
                    label,
                    "Cancel" | "Stop Skua" | "Use alpine" | "Glacier Mole  ·  in this room"
                ) || rect.left() > s.game_rect.right() - 1.0;
                (rect.is_positive() && inside).then(|| (t.galley.text() != label, rect.center()))
            }
            _ => None,
        })
        .min_by_key(|(prefix, _)| *prefix)
        .map(|(_, point)| point)
        .unwrap_or_else(|| {
            panic!(
                "no visible {label} in the tool. {:?}",
                drawn_text(s.last_output())
            )
        });
    let button = |pressed| egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    s.pass(vec![egui::Event::PointerMoved(point)]);
    s.pass(vec![button(true)]);
    s.pass(vec![button(false)]);
    s.pass(vec![egui::Event::PointerGone]);
    s.passes(8);
}

fn capture(s: &mut Shot, name: &str) {
    s.passes(6);
    let out = s.last_output();
    assert!(leaks(out).is_empty(), "{name} contains private data");
    assert!(
        crate::theme::primary_counts(&s.ctx)
            .values()
            .all(|n| *n <= 1),
        "{name} has two primary actions"
    );
    if let Some(target) = std::env::var_os("BQ_CAPTURE_DIR") {
        let file = PathBuf::from(target).join(format!("{name}.png"));
        s.renderer
            .render(&s.ctx, s.last.as_ref().unwrap())
            .unwrap()
            .save(file)
            .unwrap();
    }
}

#[test]
fn discovery_farm_home_make_and_editor() {
    let _guard = lock();
    for size in [NORMAL, MINIMUM] {
        reset_layout();
        let mut fixture = Fixture::new(true);
        fixture.ui.set_tool_open("grimlite_bot_manager", true);
        let mut s = Shot::new(fixture, size);
        capture(&mut s, &format!("bot-home-{}", size_tag(size)));
        for label in ["What do you want?", "Levels", "Quests and story"] {
            assert!(contains(&s, label), "{label} missing at {size:?}");
        }
        s.fixture.ui.tools.scripts.farm.go(Page::Steps);
        s.passes(4);
        assert!(contains(&s, "Combat") && contains(&s, "Commands"));
        capture(&mut s, &format!("steps-{}", size_tag(size)));
        click(&mut s, "Back");
        s.fixture.ui.tools.scripts.farm.go(Page::Make);
        s.passes(4);
        assert!(contains(&s, "Step 1 of 3"));
        capture(&mut s, &format!("make-{}", size_tag(size)));
        click(&mut s, "Back");
        assert_eq!(s.fixture.ui.tools.scripts.farm.page(), Page::Home);
        assert!(!s.fixture.bot.runner.is_running());
        assert!(s.fixture.bot.runner.config().commands.is_empty());
    }
    reset_layout();
}

#[test]
fn discovery_uses_only_loaded_characters_and_living_monsters_in_their_own_room() {
    use crate::tools::scripts::location;
    use grimlite_bot::state::RoomMonster;
    let _guard = lock();
    let a = Fixture::new(true);
    let b = Fixture::new(true);
    assert!(location(&a.bot).is_none());
    {
        let mut p = a.bot.state.player.write();
        p.loaded = true;
        p.map = "forest-3456".into();
        p.cell = "r2".into();
        p.target_name = "Other player".into();
        p.target_hp = 300;
        p.target_is_player = true;
    }
    let make = |name: &str, cell: &str, hp| RoomMonster {
        name: name.into(),
        cell: cell.into(),
        hp,
        state: i32::from(hp > 0),
        ..Default::default()
    };
    *a.bot.state.monsters.write() = vec![
        make("Wolf", "R2", 380),
        make("Wolf", "r2", 42),
        make("Ghost", "r2", 0),
        make("Dragon", "r4", 100),
    ];
    b.bot.state.player.write().loaded = true;
    let first = location(&a.bot).unwrap();
    assert_eq!(first.map, "forest");
    assert_eq!(first.monsters, ["Wolf"]);
    let second = location(&b.bot).unwrap();
    assert_eq!(second.map, "battleon");
    assert!(second.monsters.is_empty());
    {
        let mut p = a.bot.state.player.write();
        p.target_is_player = false;
        p.target_name = "Dragon".into();
        p.target_cell = "r4".into();
    }
    assert_eq!(location(&a.bot), Some(first));
    a.bot.state.player.write().logged_in = false;
    assert!(location(&a.bot).is_none());
    assert_eq!(location(&b.bot), Some(second));
}

#[test]
fn discovery_bundled_library_starts_with_goals() {
    if left_out("discovery_bundled_library_starts_with_goals", &bots_dir(), "bots folder") {
        return;
    }
    let _guard = lock();
    for size in [NORMAL, MINIMUM] {
        reset_layout();
        let mut f = Fixture::new(true);
        f.ui.set_tool_open("scripts_window", true);
        f.ui.tools
            .scripts
            .use_bundled(bots_dir());
        let mut s = Shot::new(f, size);
        let start = std::time::Instant::now();
        while s.fixture.ui.tools.scripts.is_loading() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            s.passes(2);
        }
        capture(&mut s, &format!("bundled-{}", size_tag(size)));
        let y = |start: &str| {
            s.last_output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with(start) => Some(t.pos.y),
                    _ => None,
                })
        };
        let offer = y("Bundled bots")
            .or_else(|| y("Download the script library"))
            .expect("library offer");
        assert!(y("Choose a goal").unwrap() < offer && y("Storylines").unwrap() < offer);
    }
    reset_layout();
}

#[test]
fn discovery_edit_copy_reopens_the_step_editor_on_the_existing_bot_tab() {
    if left_out("discovery_edit_copy_reopens_the_step_editor_on_the_existing_bot_tab", &bots_dir(), "bots folder") {
        return;
    }
    let _guard = lock();
    reset_layout();
    let mut f = Fixture::new(true);
    f.ui.set_tool_open("grimlite_bot_manager", true);
    let root = PathBuf::from(std::env::var_os("HOME").unwrap()).join("copy-test");
    f.ui.tools.scripts =
        ScriptsWindow::with_paths(f.bot.clone(), root.clone(), root.join("state.json"));
    f.ui.tools
        .scripts
        .use_bundled(bots_dir());
    f.ui.tools.scripts.farm.go(Page::Library);
    let mut s = Shot::new(f, NORMAL);
    let start = std::time::Instant::now();
    while s.fixture.ui.tools.scripts.is_loading() && start.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.passes(2);
    }
    s.passes(8);
    // The docked panel is slim: a row opens the details, which hold the preview.
    click(&mut s, "1 Heart of Servitude");
    click(&mut s, "Edit a copy");
    s.passes(6);
    assert!(
        contains(&s, "Step editor") && contains(&s, "Commands"),
        "{:?}",
        drawn_text(s.last_output())
    );
    assert!(!s.fixture.bot.runner.is_running());
    assert!(s.fixture.bot.runner.command_count() > 0);
    assert!(root.join("My scripts").read_dir().unwrap().next().is_some());
    reset_layout();
}

#[test]
fn discovery_imported_bot_start_goes_through_review_and_cancel() {
    let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
    use grimlite_bot::gbot::{BotCommand, BotConfig};
    let _guard = lock();
    reset_layout();
    let mut fixture = Fixture::new(true);
    fixture.ui.set_tool_open("grimlite_bot_manager", true);
    let mut imported = BotConfig::default();
    imported.commands.push(BotCommand::Delay { ms: 15_000 });
    fixture
        .bot
        .load_gbot_str("New import.gbot", &imported.to_gbot_json().unwrap())
        .unwrap();
    fixture.ui.tools.scripts.farm.go(Page::Steps);
    let mut s = Shot::new(fixture, MINIMUM);
    click(&mut s, "Start");
    assert!(contains(&s, "Check before running"));
    assert!(!s.fixture.bot.runner.is_running());
    click(&mut s, "Cancel");
    assert!(!contains(&s, "Check before running"));
    assert!(!s.fixture.bot.runner.is_running());
    reset_layout();
}

#[test]
fn discovery_trade_review_keeps_all_choices_on_screen_without_approving() {
    let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
    use grimlite_bot::gbot::{BotCommand, BotConfig};
    let _guard = lock();
    reset_layout();
    let mut fixture = Fixture::new(true);
    fixture.ui.set_tool_open("grimlite_bot_manager", true);
    let mut imported = BotConfig::default();
    for n in 1..=8 {
        imported.commands.push(BotCommand::BankTransfer {
            item_name: format!("Template item {n}"),
            to_bank: false,
        });
    }
    fixture
        .bot
        .load_gbot_str("Transfer preview.gbot", &imported.to_gbot_json().unwrap())
        .unwrap();
    fixture.ui.tools.scripts.farm.go(Page::Steps);
    let mut s = Shot::new(fixture, MINIMUM);
    click(&mut s, "Start");
    capture(&mut s, "bank-review-min");
    assert!(contains(&s, "Template item 1") && !s.fixture.bot.runner.is_running());
    for button in ["Approve and run", "Cancel"] {
        let visible = s.last_output().shapes.iter().any(|clip| {
            let egui::Shape::Text(t) = &clip.shape else {
                return false;
            };
            t.galley.text() == button
                && !t.galley.elided
                && t.pos.y + t.galley.size().y <= MINIMUM.y - 5.0
                && clip
                    .clip_rect
                    .contains_rect(Rect::from_min_size(t.pos, t.galley.size()))
        });
        assert!(visible, "{button} must fit in the compact approval window");
    }
    click(&mut s, "Cancel");
    assert!(!contains(&s, "Check before running") && !s.fixture.bot.runner.is_running());
    reset_layout();
}

#[test]
fn discovery_owner_delay_shows_step_and_stops() {
    use grimlite_bot::gbot::BotCommand;
    let _guard = lock();
    reset_layout();
    let mut fixture = Fixture::new(true);
    fixture.ui.set_tool_open("grimlite_bot_manager", true);
    let mut config = fixture.bot.runner.config();
    config.commands.push(BotCommand::Delay { ms: 15_000 });
    fixture.bot.runner.update_config(config);
    fixture.ui.tools.scripts.farm.go(Page::Steps);
    let mut shot = Shot::new(fixture, NORMAL);
    click(&mut shot, "Start");
    assert!(shot.fixture.bot.runner.is_running());
    // The run bar follows the run to every page.
    click(&mut shot, "Back");
    let start = std::time::Instant::now();
    while shot.fixture.bot.progress.snapshot().step == 0 && start.elapsed().as_millis() < 400 {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    capture(&mut shot, "running-bot");
    assert!(
        contains(&shot, "Step 1 of 1") && !contains(&shot, "step 0 of"),
        "{:?}",
        drawn_text(shot.last_output())
    );
    assert!(contains(&shot, "Waiting 15000 ms"));
    click(&mut shot, "Stop");
    assert!(!shot.fixture.bot.runner.is_running());
    reset_layout();
}

struct TestScript {
    running: AtomicBool,
    bot: std::sync::Weak<Bot>,
}

impl skua::SkuaLauncher for TestScript {
    fn start(&self, _: &Arc<Bot>, _: &skua::SkuaStart) -> Result<String, String> {
        panic!("preview must never run a script")
    }
    fn status(&self, bot: &Arc<Bot>) -> Option<skua::SkuaRunStatus> {
        (self.bot.ptr_eq(&Arc::downgrade(bot)) && self.running.load(Ordering::SeqCst)).then(|| {
            skua::SkuaRunStatus {
                script: "03Alpine.cs".into(),
                path: None,
                running: true,
                lines: vec!["Quest 1509 · Glacier Mole".into()],
            }
        })
    }
    fn stop(&self, _: &Arc<Bot>, _: &str) -> bool {
        self.running.swap(false, Ordering::SeqCst)
    }
}

#[test]
fn discovery_active_skua_run_stops_from_either_tool() {
    let _guard = lock();
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            skua::install_launcher(None);
        }
    }
    let _reset = Reset;
    for id in ["scripts_window", "grimlite_bot_manager", "toolbar"] {
        reset_layout();
        let mut fixture = Fixture::new(true);
        let script = Arc::new(TestScript {
            running: AtomicBool::new(true),
            bot: Arc::downgrade(&fixture.bot),
        });
        skua::install_launcher(Some(script.clone()));
        if id != "toolbar" {
            fixture.ui.set_tool_open(id, true);
        }
        let mut s = Shot::new(fixture, MINIMUM);
        s.passes(6);
        assert!(contains(&s, "Stop Skua") && !contains(&s, "Run Bot"));
        if id == "toolbar" {
            click(&mut s, "Stop Skua");
            assert!(!script.running.load(Ordering::SeqCst));
            assert!(contains(&s, "Run Bot"));
            continue;
        }
        assert!(contains(&s, "Quest 1509") && contains(&s, "03Alpine.cs"));
        capture(&mut s, &format!("active-{id}"));
        if id == "scripts_window" {
            assert!(contains(&s, "Skua activity"));
            assert!(
                !contains(&s, "No scripts on this Mac") && !contains(&s, "Coming in this build")
            );
        }
        click(&mut s, "Stop");
        assert!(!script.running.load(Ordering::SeqCst));
    }
    reset_layout();
}

#[test]
fn run_bot_and_hotkey_toggle_last_skua_script_instead_of_old_gbot() {
    let _guard = lock();
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            skua::install_launcher(None);
        }
    }
    let _reset = Reset;

    struct RecordingLauncher {
        running: AtomicBool,
        starts: std::sync::Mutex<Vec<PathBuf>>,
        stops: std::sync::Mutex<Vec<String>>,
        bot: std::sync::Weak<Bot>,
        path: PathBuf,
    }
    impl skua::SkuaLauncher for RecordingLauncher {
        fn start(&self, _: &Arc<Bot>, start: &skua::SkuaStart) -> Result<String, String> {
            self.starts.lock().unwrap().push(start.path.clone());
            self.running.store(true, Ordering::SeqCst);
            Ok("Started".into())
        }
        fn status(&self, bot: &Arc<Bot>) -> Option<skua::SkuaRunStatus> {
            self.bot.ptr_eq(&Arc::downgrade(bot)).then(|| skua::SkuaRunStatus {
                script: "Farm.cs".into(),
                path: Some(self.path.clone()),
                running: self.running.load(Ordering::SeqCst),
                lines: Vec::new(),
            })
        }
        fn stop(&self, _: &Arc<Bot>, reason: &str) -> bool {
            self.stops.lock().unwrap().push(reason.into());
            self.running.swap(false, Ordering::SeqCst)
        }
    }

    let dir = std::env::temp_dir().join(format!("bq-toggle-skua-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cs_dir = dir.join("skua-cs/test__Scripts");
    std::fs::create_dir_all(&cs_dir).unwrap();
    std::fs::write(cs_dir.join("CoreBots.cs"), "public class CoreBots {}").unwrap();
    let cs_path = cs_dir.join("Farm.cs");
    let body = "public class A { public void ScriptMain(IScriptInterface bot) { Bot.Kill.Monster(1); } }";
    std::fs::write(&cs_path, body).unwrap();
    let state_path = dir.join("scripts.json");

    reset_layout();
    let mut fixture = Fixture::new(true);
    let mut cfg = grimlite_bot::gbot::BotConfig::default();
    cfg.commands.push(grimlite_bot::gbot::BotCommand::Delay { ms: 5_000 });
    fixture.bot.runner.load_config("OldBot.gbot".into(), cfg);
    fixture.ui.tools.scripts = crate::tools::scripts::ScriptsWindow::with_paths(
        fixture.bot.clone(),
        dir.clone(),
        state_path,
    );
    let launcher = Arc::new(RecordingLauncher {
        running: AtomicBool::new(false),
        starts: std::sync::Mutex::new(Vec::new()),
        stops: std::sync::Mutex::new(Vec::new()),
        bot: Arc::downgrade(&fixture.bot),
        path: cs_path.clone(),
    });
    skua::install_launcher(Some(launcher.clone()));

    // Start the Skua script via Farm's ScriptsWindow so it becomes the remembered script.
    let mut s = Shot::new(fixture, MINIMUM);
    s.fixture.ui.tools.scripts.remember_test_script("Farm".into(), cs_path.clone(), grimlite_bot::script_library::ScriptFormat::SkuaCs);
    assert!(s.fixture.ui.tools.scripts.has_last_script());

    // Pressing Run Bot starts Farm.cs (NOT OldBot.gbot).
    s.fixture.ui.toggle_tab_bot(false);
    s.passes(4);
    assert_eq!(
        launcher.starts.lock().unwrap().len(),
        1,
        "expected Farm.cs start; status={:?}",
        s.fixture.ui.tools.scripts.test_status()
    );
    assert_eq!(launcher.starts.lock().unwrap()[0], cs_path);
    assert!(launcher.running.load(Ordering::SeqCst));
    assert!(!s.fixture.bot.runner.is_running());

    // Pressing the Start / Stop hotkey stops Farm.cs.
    s.fixture.ui.toggle_tab_bot(true);
    s.passes(2);
    assert!(!launcher.running.load(Ordering::SeqCst));
    assert!(launcher.stops.lock().unwrap().last().unwrap().contains("hotkey"));

    // Pressing the Start / Stop hotkey again restarts Farm.cs.
    s.fixture.ui.toggle_tab_bot(true);
    s.passes(4);
    assert_eq!(launcher.starts.lock().unwrap().len(), 2);
    assert!(launcher.running.load(Ordering::SeqCst));
    assert!(!s.fixture.bot.runner.is_running());

    // Simulate a delayed stop on "Save and restart": must wait until !cs_running before restarting.
    struct DelayedStopLauncher {
        running: AtomicBool,
        starts: std::sync::Mutex<Vec<PathBuf>>,
        stops: std::sync::Mutex<Vec<String>>,
        bot: std::sync::Weak<Bot>,
        path: PathBuf,
    }
    impl skua::SkuaLauncher for DelayedStopLauncher {
        fn start(&self, _: &Arc<Bot>, start: &skua::SkuaStart) -> Result<String, String> {
            assert!(!self.running.load(Ordering::SeqCst), "must wait for old run to stop");
            self.starts.lock().unwrap().push(start.path.clone());
            self.running.store(true, Ordering::SeqCst);
            Ok("Restarted".into())
        }
        fn status(&self, bot: &Arc<Bot>) -> Option<skua::SkuaRunStatus> {
            self.bot.ptr_eq(&Arc::downgrade(bot)).then(|| skua::SkuaRunStatus {
                script: "Farm.cs".into(),
                path: Some(self.path.clone()),
                running: self.running.load(Ordering::SeqCst),
                lines: Vec::new(),
            })
        }
        fn stop(&self, _: &Arc<Bot>, reason: &str) -> bool {
            // Deliberately keep running=true until the helper finishes stopping asynchronously.
            self.stops.lock().unwrap().push(reason.into());
            true
        }
    }
    let delayed = Arc::new(DelayedStopLauncher {
        running: AtomicBool::new(true),
        starts: std::sync::Mutex::new(Vec::new()),
        stops: std::sync::Mutex::new(Vec::new()),
        bot: Arc::downgrade(&s.fixture.bot),
        path: cs_path.clone(),
    });
    skua::install_launcher(Some(delayed.clone()));
    let approval = skua::cs_approval(&cs_path, &dir).unwrap();
    s.fixture.ui.tools.scripts.queue_test_restart(cs_path.clone(), approval.record());
    assert!(s.fixture.ui.tools.scripts.has_pending_restart());
    s.passes(2);
    // Still running: must NOT have started a second copy yet.
    assert_eq!(delayed.starts.lock().unwrap().len(), 0);
    // Now the old helper finishes exiting: next tick starts it again.
    delayed.running.store(false, Ordering::SeqCst);
    s.passes(2);
    assert!(!s.fixture.ui.tools.scripts.has_pending_restart());
    assert_eq!(delayed.starts.lock().unwrap().len(), 1);
    assert_eq!(delayed.starts.lock().unwrap()[0], cs_path);

    let _ = std::fs::remove_dir_all(&dir);
    reset_layout();
}

#[test]
#[ignore = "read-only preview of the installed community library with a fake character"]
fn discovery_installed_desktop() {
    let _guard = lock();
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            skua::install_launcher(None);
        }
    }
    let _reset = Reset;
    let root = PathBuf::from(std::env::var_os("BQ_REAL_LIBRARY").unwrap());
    for size in [NORMAL, MINIMUM] {
        let tag = size_tag(size);
        reset_layout();
        let mut fixture = Fixture::new(true);
        let script = Arc::new(TestScript {
            running: AtomicBool::new(false),
            bot: Arc::downgrade(&fixture.bot),
        });
        skua::install_launcher(Some(script.clone()));
        let p = &fixture.bot.state.player;
        {
            let mut p = p.write();
            p.map = "alpine-4321".into();
            p.cell = "r3".into();
            p.loaded = true;
            p.target_cell = "r3".into();
            p.target_name = "Glacier Mole".into();
            p.target_hp = 325;
        }
        let state = PathBuf::from(std::env::var_os("HOME").unwrap())
            .join(format!("discovery-test-{tag}.json"));
        let mut scripts =
            ScriptsWindow::with_paths(fixture.bot.clone(), root.clone(), state.clone());
        scripts.templates = crate::tools::templates::TemplatesWindow::with_data_dir(
            root.clone(),
            root.parent().unwrap().join("Data"),
        );
        if let Some(app) = std::env::var_os("BQ_REAL_APP") {
            scripts.use_bundled(PathBuf::from(app).join("Contents/Resources/bots"));
        }
        scripts.fixture_catalog();
        fixture.ui.tools.scripts = scripts;
        fixture.ui.set_tool_open("grimlite_bot_manager", true);
        let mut s = Shot::new(fixture, size);
        capture(&mut s, &format!("bot-map-{tag}"));
        for tile in ["Levels", "An item", "Quests and story", "Class points"] {
            click(&mut s, tile);
            assert!(contains(&s, "See all "), "{tile} is empty");
            capture(&mut s, &format!("goal-{tile}-{tag}"));
            click(&mut s, "See all ");
            capture(&mut s, &format!("list-{tile}-{tag}"));
            click(&mut s, "Back");
            click(&mut s, "Back");
        }
        s.fixture.ui.tools.scripts.farm.go(Page::Make);
        s.passes(4);
        let start = std::time::Instant::now();
        while !contains(&s, "Do quests") && start.elapsed().as_secs() < 30 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            s.passes(2);
        }
        for (button, text, name) in [
            ("Do quests", "Find a quest by name", "quest-template"),
            ("Farm a drop", "Search an item", "drop-template"),
        ] {
            click(&mut s, button);
            let start = std::time::Instant::now();
            while !contains(&s, text) && start.elapsed().as_secs() < 5 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                s.passes(2);
            }
            assert!(
                contains(&s, text),
                "missing {text} in {button}. {:?}",
                drawn_text(s.last_output())
            );
            if name == "drop-template" {
                click(&mut s, "Pick a map and monster");
                assert!(contains(&s, "Choose a map") && contains(&s, "Use alpine"));
                capture(&mut s, &format!("pick-map-{tag}"));
                click(&mut s, "Use alpine");
                assert!(contains(&s, "Glacier Mole  ·  in this room"));
                click(&mut s, "Glacier Mole  ·  in this room");
                assert!(contains(&s, "No known drops") || contains(&s, "+ "));
                assert!(!contains(&s, "Choose a map"));
                // If the character moves while a new template is open, the
                // checkboxes cannot silently lose a target absent from the wiki.
                s.fixture.bot.state.player.write().map = "battleon".into();
                s.fixture.bot.state.player.write().target_hp = 0;
                s.passes(4);
                assert!(contains(&s, "Use battleon"));
                assert!(!contains(&s, "in this room"));
                assert!(
                    drawn_text(s.last_output())
                        .iter()
                        .any(|line| line == "Glacier Mole")
                );
                assert!(!contains(&s, "Select a monster to see known drops"));
                s.fixture.bot.state.player.write().map = "alpine-4321".into();
                s.fixture.bot.state.player.write().target_hp = 325;
            }
            capture(&mut s, &format!("{name}-{tag}"));
            s.passes(10);
            click(&mut s, "Back");
        }
        click(&mut s, "Back");
        s.fixture.ui.tools.scripts.farm.go(Page::Library);
        s.passes(4);
        capture(&mut s, &format!("library-{tag}"));
        assert!(contains(&s, "Choose a goal"));
        assert!(contains(&s, "Glacier Mole") && contains(&s, "Near you"));
        // Exercise a real full-list refilter and a change of location on every frame.
        let timer = std::time::Instant::now();
        for i in 0..30 {
            let (cell, query) = if i % 2 == 0 {
                ("r1", "farm")
            } else {
                ("r3", "")
            };
            s.fixture.bot.state.player.write().cell = cell.into();
            s.fixture.ui.tools.scripts.fixture_search(query);
            s.passes(1);
        }
        let per_frame = timer.elapsed() / 30;
        println!("{tag} search + room changes: {per_frame:?} per frame");
        if !cfg!(debug_assertions) {
            assert!(
                per_frame < std::time::Duration::from_millis(16),
                "{tag} slow re-filter: {per_frame:?}"
            );
        }
        s.passes(4);
        click(&mut s, "Storylines");
        capture(&mut s, &format!("story-{tag}"));
        assert!(contains(&s, "Individual chapters") && contains(&s, "Full sagas"));
        click(&mut s, "Individual chapters");
        s.fixture.ui.tools.scripts.fixture_search("Story");
        s.passes(10);
        let top = visible_rows(&s);
        scroll_results(&mut s);
        let scrolled = visible_rows(&s);
        assert!(
            !scrolled.is_empty() && top != scrolled,
            "the list must actually scroll"
        );
        click(&mut s, "Glacier Mole  ·  Alpine Story");
        capture(&mut s, &format!("alpine-{tag}"));
        let pre = s.fixture.ui.tools.scripts.fixture_browse_position();
        assert_eq!(pre.0, "Story");
        assert!(pre.3.is_some());
        for text in ["Alpine Story", "Reward", "Requires", "Travel", "Run"] {
            assert!(contains(&s, text), "missing {text}");
        }
        summary_value(&s, "Reward", "Quest progress · 9 known quests");
        summary_value(&s, "Requires", "Seasonal event access");
        summary_value(&s, "Travel", "alpine, icevolcano");
        click(&mut s, "Run");
        assert!(
            contains(&s, "Check before running") && contains(&s, "Cancel"),
            "{:?}",
            drawn_text(s.last_output())
        );
        capture(&mut s, &format!("approval-{tag}"));
        let steps: Vec<_> = s
            .last_output()
            .shapes
            .iter()
            .filter_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                let line = t.galley.text();
                (line.contains("03Alpine.cs: a Skua")
                    || line.contains("Includes: Scripts/CoreBots.cs"))
                .then_some(t.galley.elided)
            })
            .collect();
        let mut complete_rows = usize::MAX;
        click(&mut s, "Cancel");
        assert!(!contains(&s, "Check before running"));
        assert!(!script.running.load(Ordering::SeqCst));
        assert!(contains(&s, "Run cancelled."));
        click(&mut s, "Dismiss");
        if size == NORMAL {
            assert_eq!(visible_rows(&s), scrolled, "preview moved the list");
        }
        s.fixture.bot.state.player.write().map_loading = true;
        s.passes(5);
        assert!(!contains(&s, "Near you"));
        assert!(contains(&s, "Waiting for a map"));
        {
            let mut p = s.fixture.bot.state.player.write();
            p.map_loading = false;
            p.map = "battleon".into();
            p.cell = "Enter".into();
            p.target_name.clear();
        }
        s.passes(8);
        assert!(contains(&s, "Alpine Story") && contains(&s, "Near you  ·  battleon"));
        capture(&mut s, &format!("travel-{tag}"));
        assert_eq!(
            pre,
            s.fixture.ui.tools.scripts.fixture_browse_position(),
            "map change replaced the selected script, search, goal or chapter"
        );
        if size == MINIMUM {
            click(&mut s, "Back to results");
        }
        assert_eq!(
            visible_rows(&s),
            scrolled,
            "map change moved the list at {size:?}"
        );
        // Change shelves while the same tab reports an ongoing run. No click on
        // approval, launcher start or game connection is involved.
        script.running.store(true, Ordering::SeqCst);
        s.passes(6);
        assert!(contains(&s, "Skua activity") && contains(&s, "Stop Skua"));
        for goal in ["Seasonal", "Storylines"] {
            if contains(&s, "Goal  ·  ") {
                click(&mut s, "Goal  ·  ");
                capture(&mut s, &format!("goal-picker-{tag}"));
            }
            click(&mut s, goal);
            let browsing = s.fixture.ui.tools.scripts.fixture_browse_position();
            assert_eq!(browsing.1.label(), goal);
            assert_eq!(browsing.3, pre.3);
            assert!(contains(&s, "03Alpine.cs") && contains(&s, "Quest 1509 · Glacier Mole"));
            capture(&mut s, &format!("active-{goal}-{tag}"));
            let rows = visible_rows(&s).len();
            eprintln!("{tag} {goal}: {rows} full script rows. Approval lines elided: {steps:?}");
            complete_rows = complete_rows.min(rows);
        }
        click(&mut s, "Stop");
        assert!(!script.running.load(Ordering::SeqCst));
        assert!(
            complete_rows >= 2,
            "only {complete_rows} complete rows at {tag}"
        );
        assert_eq!(steps, [false, false], "approval steps must wrap at {tag}");
        s.fixture
            .ui
            .tools
            .scripts
            .fixture_search("no matching script 4938");
        s.passes(5);
        assert!(
            s.fixture
                .ui
                .tools
                .scripts
                .fixture_browse_position()
                .3
                .is_none(),
            "a search with no results left the old Run target visible"
        );
        s.fixture.ui.tools.scripts.fixture_search("");
        s.passes(5);
        click(&mut s, "All scripts");
        click(&mut s, "Collections");
        capture(&mut s, &format!("collections-{tag}"));
        assert!(contains(&s, "All creators"));
        click(&mut s, "All collections");
        click(&mut s, "auqw/auqw.github.io");
        click(&mut s, "Prefer collection");
        click(&mut s, "All creators");
        click(&mut s, "Bloom");
        click(&mut s, "Prefer creator");
        let restored = grimlite_bot::script_library::state::ScriptsState::load(&state).unwrap();
        assert!(restored.preferred_creators.contains("Bloom"));
        assert!(restored.preferred_sources.contains("auqw/auqw.github.io"));
        assert!(restored.approved_hashes.is_empty() && restored.trade_hashes.is_empty());
        capture(&mut s, &format!("preferred-{tag}"));
        assert!(!contains(&s, "Write in RTF"));
        click(&mut s, "Done");
        let (alternate, name, path) = s.fixture.ui.tools.scripts.fixture_editions();
        s.passes(8);
        click(&mut s, "Compare versions");
        capture(&mut s, &format!("compare-{tag}"));
        assert!(contains(&s, "Hide versions"));
        click(&mut s, &name);
        assert_eq!(
            s.fixture.ui.tools.scripts.fixture_browse_position().3,
            Some(alternate)
        );
        click(&mut s, "Source details");
        if !contains(&s, &path) {
            let pos = egui::pos2(s.size.x - 60.0, s.size.y - 48.0);
            s.pass(vec![egui::Event::PointerMoved(pos)]);
            s.pass(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -240.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
            s.pass(vec![egui::Event::PointerGone]);
            s.passes(45);
        }
        capture(&mut s, &format!("alternate-{tag}"));
        assert!(
            contains(&s, &path),
            "the alternate file did not open. {:?}",
            drawn_text(s.last_output())
        );
        assert!(!script.running.load(Ordering::SeqCst));
        assert!(!s.fixture.bot.runner.is_running());
    }
    reset_layout();
}

/// A real script's settings through the real sandboxed helper, then both kinds of question, on
/// the native desktop. No game: the character is a fixture and nothing is sent anywhere.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "local desktop with a Skua library and BEASTQUEST_SKUA_RUNNER"]
fn discovery_options_and_questions() {
    use grimlite_bot::control::{
        exec::ControlHost,
        launcher::{HelperLauncher, LauncherConfig},
        prompt::{self, InputSpec},
        registry::TabRegistry,
        server::ControlServer,
    };
    use grimlite_bot::script_library::state::ScriptsState;
    use std::time::{Duration, Instant};

    fn wait(s: &mut Shot, text: &str) {
        let start = Instant::now();
        while !drawn_text(s.last_output()).iter().any(|t| t == text) {
            assert!(start.elapsed() < Duration::from_secs(30), "missing {text}. {:?}", drawn_text(s.last_output()));
            std::thread::sleep(Duration::from_millis(20));
            s.passes(2);
        }
    }

    fn scroll(s: &mut Shot, y: f32) {
        s.pass(vec![egui::Event::PointerMoved(egui::pos2(s.size.x - 70.0, s.size.y - 90.0))]);
        s.pass(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        }]);
        s.pass(vec![egui::Event::PointerGone]);
        s.passes(60);
    }

    let _guard = lock();
    let root = PathBuf::from(std::env::var_os("BQ_REAL_LIBRARY").unwrap());
    let path = PathBuf::from(std::env::var_os("BQ_REAL_CS").unwrap());
    for size in [NORMAL, MINIMUM] {
        let tag = size_tag(size);
        reset_layout();
        let mut fixture = Fixture::new(true);
        let bot = fixture.bot.clone();
        let state = PathBuf::from(std::env::var_os("HOME").unwrap()).join(format!("options-{tag}.json"));
        let mut saved = ScriptsState::new_empty();
        saved.approve_cs(&skua::cs_approval(&path, &root).unwrap().record());
        saved.save(&state).unwrap();
        bot.set_scripts_state_path(Some(state.clone()));
        let tabs = Arc::new(TabRegistry::default());
        tabs.register(1, &bot);
        let server = ControlServer::new(Arc::new(ControlHost::new(tabs, root.clone(), state.clone())), "test");
        let config = LauncherConfig { library_root: root.clone(), ..LauncherConfig::app_default() };
        skua::install_launcher(Some(HelperLauncher::new(&server, config)));
        let mut scripts = ScriptsWindow::with_paths(bot.clone(), root.clone(), state);
        scripts.preview_local_skua(&path);
        fixture.ui.tools.scripts = scripts;
        fixture.ui.set_tool_open("scripts_window", true);
        let mut s = Shot::new(fixture, size);
        s.passes(6);
        wait(&mut s, "Options");
        click(&mut s, "Options");
        wait(&mut s, "Skip this window next time");
        capture(&mut s, &format!("options-form-{tag}"));
        scroll(&mut s, -900.0);
        wait(&mut s, "Reset to defaults");
        capture(&mut s, &format!("options-end-{tag}"));
        click(&mut s, "Save");
        wait(&mut s, "Options saved.");
        capture(&mut s, &format!("options-saved-{tag}"));

        let ask = |numeric: bool, default: &str, text: &str| {
            let (bot, text, spec) = (bot.clone(), text.to_string(), InputSpec { numeric, default: default.into() });
            std::thread::spawn(move || {
                prompt::ask_input(&bot, text, spec, Duration::from_secs(60), &AtomicBool::new(true)).unwrap()
            })
        };
        let answer = ask(true, "50", "How many Treasure Chest keys do you want to spend?");
        wait(&mut s, "How many Treasure Chest keys do you want to spend?");
        capture(&mut s, &format!("question-text-{tag}"));
        click(&mut s, "OK");
        assert_eq!(answer.join().unwrap().text.as_deref(), Some("50"));

        let names: Vec<String> = ["Void Highlord", "Legion Revenant", "Both classes"].map(String::from).to_vec();
        let asker = bot.clone();
        let answer = std::thread::spawn(move || {
            prompt::ask_labels(&asker, "Which class should this farm?".into(), names, Duration::from_secs(60), &AtomicBool::new(true)).unwrap()
        });
        wait(&mut s, "Which class should this farm?");
        capture(&mut s, &format!("question-labels-{tag}"));
        click(&mut s, "Legion Revenant");
        assert_eq!(answer.join().unwrap().index, Some(1));
        s.passes(4);
        assert!(!contains(&s, "Which class should this farm?"));
        skua::install_launcher(None);
        server.shutdown();
    }
    reset_layout();
}
