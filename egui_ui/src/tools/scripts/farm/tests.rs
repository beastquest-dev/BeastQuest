use super::*;
use crate::tools::templates::TemplatesWindow;
use grimlite_bot::script_library::sha256_hex;
use std::time::{Duration, Instant};

/// A made-up library of gold scripts, one helper file among them.
pub(crate) fn library(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bq-farm-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut rows = Vec::new();
    for (path, format, title, keywords) in [
        ("skua-cs/auqw__Scripts/Farm/GoldOne.cs", "skua-cs", "Gold One", "gold"),
        ("skua-cs/auqw__Scripts/Farm/GoldTwo.cs", "skua-cs", "Gold Two", "gold"),
        ("skua-cs/auqw__Scripts/Farm/GoldBroken.cs", "skua-cs", "Gold Broken", "gold"),
        ("skua-cs/auqw__Scripts/CoreBots.cs", "skua-cs", "CoreBots", ""),
        ("gbot/pack/GoldBot.gbot", "gbot", "Gold Bot", "gold"),
    ] {
        let body = if format == "gbot" {
            r#"{"Author":"t","Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, x","Delay":5}]}}"#.to_owned()
        } else {
            // Shared code has an entry point that does nothing, which is how it is told apart.
            let work = if title == "CoreBots" { "" } else { "Bot.Kill.Monster(1);" };
            format!("//cs_include Scripts/CoreBots.cs\npublic class A {{ public void ScriptMain(IScriptInterface bot) {{ {work} }} }}\n// {title}")
        };
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &body).unwrap();
        rows.push(serde_json::json!({
            "id": path, "title": title, "format": format, "category": if keywords == "gold" { "Gold" } else { "Other" },
            "keywords": [keywords], "path": path, "original_path": path.split('/').skip(2).collect::<Vec<_>>().join("/"),
            "sha256": sha256_hex(body.as_bytes()), "size": body.len(), "source_repo": "auqw/Scripts", "runnable": true,
        }));
    }
    std::fs::write(dir.join("index.json"), serde_json::json!({"version": 1, "sources": [], "entries": rows}).to_string()).unwrap();
    dir
}

/// UTC as a run record writes it (days to a civil date, Howard Hinnant's method).
fn stamp(secs: u64) -> String {
    let (days, day) = (secs / 86_400 + 719_468, secs % 86_400);
    let (era, doe) = (days / 146_097, days % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", day / 3_600, day / 60 % 60, day % 60)
}

/// `n` orders the runs, newest highest. The id carries the time, and old runs are cleared away.
pub(crate) fn record_for(account: Option<&str>, n: u64, name: &str, outcome: &str, reason: &str) -> RunRecord {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    // Half a minute off the full minute, so the pictures always say 12 min ago.
    let ended = ms / 1_000 - 750;
    let hash = account.and_then(grimlite_bot::engine::run_record::account_hash);
    serde_json::from_value(serde_json::json!({
        "version": 1, "run_id": format!("{:013}-{n:08x}", ms - 60_000 + n * 1_000), "origin": "owner",
        "account": hash, "name": name,
        "kind": "skua_cs", "approval": null, "started_at": stamp(ended - 478), "ended_at": stamp(ended),
        "duration_s": 478, "outcome": outcome, "reason": reason,
        "totals": {"kills": 0, "drops": 0, "deaths": 0, "relogs": 0, "recoveries": 0, "goal_have": null, "goal_need": null},
    })).unwrap()
}

/// `n` orders the runs, newest highest. The id carries the time, and old runs are cleared away.
pub(crate) fn record(n: u64, name: &str, outcome: &str, reason: &str) -> RunRecord {
    record_for(Some("Hero"), n, name, outcome, reason)
}

/// The Farm window on its own, over a made-up library and run history.
struct Window {
    ctx: Context,
    bot: Arc<Bot>,
    scripts: ScriptsWindow,
    editor: BotManagerWindow,
    dir: PathBuf,
    texts: Vec<(String, egui::Rect)>,
    copied: Option<String>,
}

impl Window {
    fn new(tag: &str, runs: &[RunRecord]) -> Self {
        let dir = library(tag);
        let store = dir.join("runs");
        for run in runs {
            RunStore::new(store.clone()).save(run, std::time::SystemTime::now()).unwrap();
        }
        let bot = Bot::new();
        bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            username: "Hero".into(),
            ..Default::default()
        });
        let mut scripts = ScriptsWindow::with_paths(bot.clone(), dir.clone(), dir.join("state.json"));
        scripts.farm.test_store = Some(store);
        scripts.templates = TemplatesWindow::with_data_dir(dir.clone(), dir.join("no-data"));
        let editor = BotManagerWindow::new(bot.clone(), None, None);
        let mut w = Self { ctx: Context::default(), bot, scripts, editor, dir, texts: Vec::new(), copied: None };
        let start = Instant::now();
        while w.scripts.farm.stale || !matches!(w.scripts.farm.reading, Reading::Done) {
            assert!(start.elapsed() < Duration::from_secs(20), "the library did not load");
            w.frame(Vec::new());
            std::thread::sleep(Duration::from_millis(5));
        }
        w.frames(3);
        w
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 900.0))),
            events,
            ..Default::default()
        };
        crate::theme::reset_primary_counts(&self.ctx);
        let (scripts, editor) = (&mut self.scripts, &mut self.editor);
        let mut out = self.ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            scripts.background(&ctx);
            scripts.show_farm(&ctx, editor, &mut true);
        });
        out.textures_delta.clear();
        assert!(crate::theme::primary_counts(&self.ctx).values().all(|n| *n <= 1), "two gold buttons");
        self.texts = out.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => {
                // Text aligned to the right starts at its right edge, so its own rect is needed.
                let rect = t.visual_bounding_rect().intersect(c.clip_rect);
                rect.is_positive().then(|| (t.galley.text().to_owned(), rect))
            }
            _ => None,
        }).collect();
        for command in out.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                self.copied = Some(text);
            }
        }
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(Vec::new());
        }
    }

    fn click(&mut self, label: &str) {
        let at = self.texts.iter().find(|(t, _)| t == label).or_else(|| self.texts.iter().find(|(t, _)| t.starts_with(label)))
            .unwrap_or_else(|| panic!("no {label} in {:?}", self.texts)).1.center();
        let press = |pressed| egui::Event::PointerButton {
            pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.frame(vec![press(true)]);
        self.frame(vec![press(false)]);
        self.frame(vec![egui::Event::PointerGone]);
        self.frames(3);
    }

    fn top_of(&self, label: &str) -> Option<f32> {
        self.texts.iter().find(|(t, _)| t.starts_with(label)).map(|(_, r)| r.top())
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t.contains(text))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_goal_offers_one_script_two_others_and_the_rest_behind_a_link() {
    let mut w = Window::new("goal", &[
        record(3, "GoldBroken.cs", "error", "boom"),
        record(2, "GoldBot.gbot", "finished", ""),
        record(1, "CoreBots.cs", "error", "helper"),
    ]);
    w.click("Gold");
    // The proven one is the card. Two others follow, and the failed one is not among them.
    assert!(w.shows("Recommended") && w.shows("Worked here") && w.shows("Run Gold Bot"), "{:?}", w.texts);
    let y = |label: &str| w.top_of(label).unwrap_or_else(|| panic!("no {label}: {:?}", w.texts));
    assert!(y("Gold Bot") < y("Gold One") && y("Gold Bot") < y("Gold Two"));
    assert!(!w.shows("Gold Broken") && !w.shows("CoreBots"));
    // No file names, no kinds and no filler. Why Run is off is said once.
    for noise in [".cs", ".gbot", "Bot file", "Script  ·", "no description"] {
        assert!(!w.shows(noise), "{noise}: {:?}", w.texts);
    }
    assert_eq!(w.texts.iter().filter(|(t, _)| t.contains(crate::system::this_computer!("can't run on ", " yet"))).count(), 1);
    w.click("See all 4");
    // The failed one is last and says so. A file name still finds its script.
    let y = |label: &str| w.top_of(label).unwrap_or_else(|| panic!("no {label}: {:?}", w.texts));
    assert!(w.shows("Failed last time here"));
    assert!(y("Gold Broken") > y("Gold One") && y("Gold Broken") > y("Gold Two"));
    w.scripts.filter.query = "GoldOne.cs".into();
    w.frames(3);
    assert!(w.shows("Gold One") && !w.shows("Gold Two"), "{:?}", w.texts);
    // Its details have the file name, and Back returns to the same search.
    w.click("Gold One");
    assert_eq!(w.scripts.farm.page(), Page::Details);
    assert!(w.shows("GoldOne.cs"));
    w.click("Back");
    assert_eq!(w.scripts.farm.page(), Page::List(Scope::Goal(TILES[1])));
    assert_eq!(w.scripts.filter.query, "GoldOne.cs");
    w.click("Back");
    assert_eq!(w.scripts.farm.page(), Page::Goal(TILES[1]));
}

#[test]
fn nothing_is_recommended_without_evidence() {
    let mut w = Window::new("plain", &[]);
    assert!(!w.shows("Run again"), "no made-up history");
    w.click("Gold");
    assert!(w.shows("Gold Bot") && w.shows("See all 4"));
    assert!(!w.shows("Recommended") && !w.shows("Worked here"), "{:?}", w.texts);
}

#[test]
fn home_asks_one_question_and_offers_the_last_run() {
    let mut w = Window::new("home", &[record(2, "GoldBot.gbot", "finished", ""), record(1, "CoreBots.cs", "error", "x")]);
    // Logged out: neither player stats nor account run history are shown.
    w.bot.state.update_player(grimlite_bot::state::PlayerSnapshot::default());
    w.frames(3);
    assert!(!w.shows("Run again"), "{:?}", w.texts);
    for row in ["Levels", "Gold", "Class points", "Reputation", "An item", "Quests and story", "More", "Bot Maker", "Search all"] {
        assert!(w.top_of(row).is_some(), "no {row}: {:?}", w.texts);
    }
    for gone in ["Your setup", "My files", "Step editor", "Seasonal", "You are", "You have", "CoreBots"] {
        assert!(!w.texts.iter().any(|(t, _)| t.starts_with(gone)), "{gone}: {:?}", w.texts);
    }
    w.click("More");
    for row in ["Dailies", "Ultras and army", "Seasonal", "Everything else"] {
        assert!(w.top_of(row).is_some(), "no {row}: {:?}", w.texts);
    }
    w.click("Back");
    {
        let mut p = w.bot.state.player.write();
        p.logged_in = true;
        p.username = "Hero".into();
        p.level = 13;
        p.gold = 41_200;
        p.class_name = "Warrior".into();
        p.class_rank = 4;
    }
    w.frames(3);
    assert!(w.shows("Ran 12 min ago") && w.shows("Gold Bot") && w.shows("Run again"), "{:?}", w.texts);
    assert!(w.shows("You are 13") && w.shows("You have 41,200") && w.shows("Warrior, rank 4"), "{:?}", w.texts);
}

#[test]
fn search_all_starts_with_recent_and_pinned_and_leads_to_every_tool() {
    let mut w = Window::new("all", &[record(1, "GoldTwo.cs", "finished", "")]);
    w.scripts.state.toggle_favorite("skua-cs/auqw__Scripts/CoreBots.cs");
    w.scripts.state.toggle_favorite("gbot/pack/GoldBot.gbot");
    w.click("Search all");
    let y = |label: &str| w.top_of(label).unwrap_or_else(|| panic!("no {label}: {:?}", w.texts));
    assert!(y("Gold Two") < y("Gold Bot") && y("Gold Bot") < y("Gold One"), "{:?}", w.texts);
    assert!(w.shows("Pinned") && !w.shows("CoreBots"));
    assert_eq!(w.texts.iter().filter(|(t, _)| t == "Gold Two").count(), 1, "listed once");
    for (link, page) in [
        ("My files", Page::List(Scope::Mine)),
        ("Step editor", Page::Steps),
        ("Library tools", Page::Library),
    ] {
        w.click(link);
        assert_eq!(w.scripts.farm.page(), page);
        w.click("Back");
        assert_eq!(w.scripts.farm.page(), Page::List(Scope::All));
    }
    w.click("Get new scripts");
    assert!(w.scripts.updates.open || w.shows("Download the script library"), "{:?}", w.texts);
}

#[test]
fn make_my_own_asks_one_question_at_a_time() {
    let mut w = Window::new("make", &[]);
    w.scripts.templates.fixture_drop();
    w.click("Bot Maker");
    w.click("Templates");
    assert!(w.shows("Step 1 of 3") && w.shows("What should it do?") && !w.shows("When should it stop?"));
    w.click("Farm a drop");
    assert!(w.shows("Step 2 of 3") && w.shows("Drops from Bunny in battleon"), "{:?}", w.texts);
    // Picking the drop goes straight to the last question.
    w.click("Drops from Bunny");
    assert!(w.shows("Step 3 of 3") && w.shows("Stop when I have") && w.shows("Edit the steps"), "{:?}", w.texts);
    w.click("Save for later");
    w.click("Save");
    let saved = std::fs::read_dir(w.dir.join(MY_SCRIPTS_DIR)).unwrap().count();
    assert_eq!(saved, 1, "{:?}", w.scripts.status);
    // Back walks the questions, then leaves the page.
    for step in ["Step 2 of 3", "Step 1 of 3"] {
        w.click("Back");
        assert!(w.shows(step), "{:?}", w.texts);
    }
    w.click("Back");
    assert_eq!(w.scripts.farm.page(), Page::Home);
    // Saving read the library again; on a busy computer that can still be going on.
    let start = std::time::Instant::now();
    while w.shows("Loading the script library") && start.elapsed().as_secs() < 20 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        w.frame(Vec::new());
    }
    // From a goal the first question is already answered.
    w.click("Gold");
    w.click("Bot Maker");
    w.click("Templates");
    assert!(w.shows("Step 2 of 3") && w.shows("Which monsters?"), "{:?}", w.texts);
}

#[test]
fn a_failed_run_shows_its_own_error_and_what_to_do() {
    let mut w = Window::new("failed", &[]);
    let reason = "Stopped by an error in the script: token=abcdef1234567890 The shop did not open.";
    w.scripts.run_ended(record(9, "GoldOne.cs", "error", reason));
    w.frames(3);
    assert!(w.shows("GoldOne.cs stopped after 7 min 58 s") && w.shows("The shop did not open."), "{:?}", w.texts);
    assert!(!w.shows("abcdef1234567890"));
    for button in ["Run again", "Show full log", "Copy"] {
        assert!(w.top_of(button).is_some(), "no {button}: {:?}", w.texts);
    }
    w.click("Copy");
    let copied = w.copied.clone().expect("Copy put text on the clipboard");
    assert!(copied.contains("The shop did not open.") && !copied.contains("abcdef1234567890"));
    // Run again goes through the same review as a first run: nothing starts by itself.
    w.click("Run again");
    assert!(w.scripts.pending.is_some() || w.scripts.status.as_ref().is_some_and(|(ok, _)| !ok), "{:?}", w.scripts.status);
    assert!(!w.bot.runner.is_running() && w.scripts.take_requests().is_empty());
    // It stays on every page until it is dismissed or a run starts.
    w.scripts.pending = None;
    w.scripts.farm.go(Page::Library);
    w.frames(3);
    assert!(w.shows("The shop did not open."));
    w.click("Dismiss");
    assert!(!w.shows("The shop did not open."));
}

#[test]
fn a_stop_the_owner_pressed_is_not_a_failure() {
    let mut w = Window::new("stopped", &[]);
    w.scripts.run_ended(record(9, "GoldOne.cs", "stopped_by_owner", "Stop was pressed"));
    w.frames(3);
    assert!(!w.shows("Run again"));
}

#[test]
fn farm_is_one_sidebar_row_and_the_old_scripts_window_is_a_page_of_it() {
    let labels: Vec<_> = crate::shell::TOOLS.iter().map(|t| t.label).collect();
    assert_eq!(labels.iter().filter(|l| **l == "Farm").count(), 1);
    assert!(!labels.contains(&"Bot") && !labels.contains(&"Scripts"), "{labels:?}");
}

#[test]
fn times_and_amounts_read_plainly() {
    assert_eq!(stamp(1_709_210_096), "2024-02-29T12:34:56Z");
    assert_eq!((thousands(1_250_000).as_str(), thousands(-900).as_str()), ("1,250,000", "-900"));
    assert_eq!((run::clock(65).as_str(), run::clock(3_725).as_str()), ("1:05", "1:02:05"));
}

#[test]
fn run_in_farm_on_gbot_with_settings_opens_options_first_then_starts_at_once_once_saved() {
    let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
    let mut w = Window::new("gbot-opts", &[]);
    // The gold-button check adds up every pass of a frame, so a page that lays out twice would
    // count its one button twice.
    w.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    // Write a `.gbot` with settings and re-index it into the temp library.
    let gbot_path = w.dir.join("gbot/pack/ConfiguredBot.gbot");
    let raw = r#"{
        "Author":"t",
        "Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, x","Delay":5}]},
        "Server":{"sName":"Twilly"},
        "AutoRelogin":true,
        "BotDelay":1000
    }"#;
    std::fs::write(&gbot_path, raw).unwrap();
    let index = serde_json::json!({
        "version": 1,
        "sources": [],
        "entries": [{
            "id": "gbot/pack/ConfiguredBot.gbot",
            "title": "Configured Bot",
            "format": "gbot",
            "category": "Gold",
            "keywords": ["gold"],
            "path": "gbot/pack/ConfiguredBot.gbot",
            "original_path": "ConfiguredBot.gbot",
            "sha256": sha256_hex(raw.as_bytes()),
            "size": raw.len(),
            "source_repo": "auqw/Scripts",
            "runnable": true,
        }]
    });
    std::fs::write(w.dir.join("index.json"), index.to_string()).unwrap();
    w.scripts.reload(&w.ctx);
    let start = Instant::now();
    while !matches!(w.scripts.load, LoadState::Ready(_)) {
        assert!(start.elapsed() < Duration::from_secs(10));
        w.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }

    w.click("Gold");
    w.click("Run");
    // Unapproved first: approval dialog opens, nothing starts, no options modal yet.
    assert!(w.shows("Check before running"), "{:?}", w.texts);
    assert!(w.scripts.take_requests().is_empty());
    w.click("Approve and run");

    // Now approved, options modal opens with Save and run + Run with defaults; nothing started yet!
    assert!(w.shows("Save and run") && w.shows("Run with defaults"), "{:?}", w.texts);
    assert!(w.shows("Bot delay (ms)") && w.shows("Number · Default: 1000"), "{:?}", w.texts);
    assert!(w.scripts.take_requests().is_empty(), "nothing starts until Save and run or Run with defaults");

    w.click("Save and run");
    let reqs = w.scripts.take_requests();
    assert!(matches!(&reqs[..], [ScriptsRequest::Run { path, options: Some(_), .. }] if *path == gbot_path));

    // Once saved, pressing Run starts at once without opening options again.
    w.click("Run");
    let reqs = w.scripts.take_requests();
    assert!(matches!(&reqs[..], [ScriptsRequest::Run { path, options: Some(_), .. }] if *path == gbot_path));

    // "Options" link stays in Details to change them.
    w.click("Configured Bot");
    assert_eq!(w.scripts.farm.page(), Page::Details);
    assert!(w.shows("Options"), "{:?}", w.texts);
}

#[test]
fn changed_gbot_file_is_refused_and_asks_approval_again_even_with_saved_options() {
    let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
    let mut w = Window::new("gbot-changed", &[]);
    let gbot_path = w.dir.join("gbot/pack/ConfiguredBot.gbot");
    let raw_v1 = r#"{
        "Author":"t",
        "Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, x","Delay":5}]},
        "BotDelay":1000
    }"#;
    std::fs::write(&gbot_path, raw_v1).unwrap();
    let index = serde_json::json!({
        "version": 1,
        "sources": [],
        "entries": [{
            "id": "gbot/pack/ConfiguredBot.gbot",
            "title": "Configured Bot",
            "format": "gbot",
            "category": "Gold",
            "keywords": ["gold"],
            "path": "gbot/pack/ConfiguredBot.gbot",
            "original_path": "ConfiguredBot.gbot",
            "sha256": sha256_hex(raw_v1.as_bytes()),
            "size": raw_v1.len(),
            "source_repo": "auqw/Scripts",
            "runnable": true,
        }]
    });
    std::fs::write(w.dir.join("index.json"), index.to_string()).unwrap();
    w.scripts.reload(&w.ctx);
    let start = Instant::now();
    while !matches!(w.scripts.load, LoadState::Ready(_)) {
        assert!(start.elapsed() < Duration::from_secs(10));
        w.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }

    w.click("Gold");
    w.click("Run");
    w.click("Approve and run");
    w.click("Save and run");
    let reqs = w.scripts.take_requests();
    assert_eq!(reqs.len(), 1);

    // Mutate the file on disk: old approval and old saved options must NOT allow running without review.
    let raw_v2 = raw_v1.replace("\"Delay\":5", "\"Delay\":9");
    std::fs::write(&gbot_path, &raw_v2).unwrap();
    w.click("Run");
    assert!(w.shows("Check before running"), "changed file must ask approval again");
    assert!(w.scripts.take_requests().is_empty(), "changed file must not run on old approval");

    // And the runner's own gate refuses the modified bytes under the old approval state.
    w.bot.load_gbot_adjusted("ConfiguredBot.gbot", &raw_v2, |_| {}).unwrap();
    assert!(w.bot.runner.check_gate(&w.dir.join("state.json")).is_err());
}

#[test]
fn run_in_farm_on_make_my_own_chain_offers_options_and_applies_edits() {
    let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
    use grimlite_bot::script_library::chain::{ChainStep, FarmSection, QuestChain};
    let mut w = Window::new("chain-opts", &[]);
    let mut chain = QuestChain::new("Slime chain");
    let mut step = ChainStep::new(0, "battleon");
    step.monsters = vec!["Slime".into()];
    step.item = "Slime Goo".into();
    step.count = 10;
    chain.farm = Some(FarmSection { steps: vec![step], passes: 2 });
    let raw = chain.to_json();
    let chain_path = Library::at(&w.dir).write_new_my_script("Slime chain", "bqchain", raw.as_bytes()).unwrap();
    w.scripts.reload(&w.ctx);
    let start = Instant::now();
    while !matches!(w.scripts.load, LoadState::Ready(_)) {
        assert!(start.elapsed() < Duration::from_secs(10));
        w.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }

    // Without saved options yet, running this .bqchain approves first, then opens options before starting.
    w.scripts.begin("Slime chain".into(), chain_path.clone(), ScriptFormat::Chain);
    w.frames(2);
    assert!(w.shows("Check before running"));
    w.click("Approve and run");
    assert!(w.shows("Repeat passes") && w.shows("Target count: Slime Goo") && w.shows("Save and run"), "{:?}", w.texts);
    assert!(w.scripts.take_requests().is_empty());
    w.click("Save and run");
    let reqs = w.scripts.take_requests();
    assert!(matches!(&reqs[..], [ScriptsRequest::Run { path, options: Some(_), .. }] if *path == chain_path));
}

#[test]
fn run_bar_in_slim_panel_shows_full_status_without_stacked_tooltips() {
    let mut w = Window::new("slim-run-bar", &[]);
    let mut cfg = grimlite_bot::gbot::BotConfig::default();
    cfg.commands.push(grimlite_bot::gbot::BotCommand::Delay { ms: 5_000 });
    cfg.commands.push(grimlite_bot::gbot::BotCommand::Stop);
    w.bot.runner.load_config("VeryLongBotScriptNameForSlimPanelTesting.gbot".into(), cfg);
    w.bot.runner.set_provenance(grimlite_bot::script_library::gate::Provenance::Owner);
    w.bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        ..Default::default()
    });
    w.bot.try_start_bot().unwrap();

    let mut run_slim = |events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 400.0))),
            events,
            ..Default::default()
        };
        let mut out = w.ctx.run_ui(input, |ui| {
            crate::theme::comfortable(ui);
            ui.set_max_width(332.0);
            w.scripts.watch_run(ui.ctx());
            w.scripts.run_bar(ui);
        });
        out.textures_delta.clear();
        out.shapes
            .into_iter()
            .filter_map(|c| match c.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.galley.elided,
                    t.visual_bounding_rect(),
                    c.clip_rect,
                )),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let drawn = run_slim(Vec::new());
    let status_row = drawn
        .iter()
        .find(|(text, ..)| text.contains("Waiting 5000 ms"))
        .unwrap_or_else(|| panic!("missing run_bar status line in {drawn:?}"));
    assert!(!status_row.1, "status line must not be truncated: {:?}", status_row.0);
    assert!(
        status_row.3.contains_rect(status_row.2),
        "status line {:?} clipped by {:?}",
        status_row.2,
        status_row.3
    );

    // Hovering the truncated script title must show at most one tooltip (never two stacked).
    let title_pos = drawn
        .iter()
        .find(|(text, ..)| text.starts_with("Running VeryLong"))
        .expect("missing running title")
        .2
        .center();
    let hovered = run_slim(vec![egui::Event::PointerMoved(title_pos)]);
    let title_tips = hovered
        .iter()
        .filter(|(text, ..)| text.contains("VeryLongBotScriptNameForSlimPanelTesting"))
        .count();
    // 1 for the label itself, plus at most 1 tooltip when elided.
    assert!(title_tips <= 2, "stacked tooltips on title: {hovered:?}");

    w.bot.stop_bot();
}

/// While nothing is asked before a script runs, Farm goes from a goal to the script's own options
/// or straight to its start, with no question in between.
#[test]
fn run_in_farm_starts_an_unapproved_script_without_a_question() {
    let mut w = Window::new("unasked", &[]);
    // One pass a frame, so the gold-button check counts each button once.
    w.ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    let raw = r#"{"Author":"t","Commands":{"$values":[
        {"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":1234,"ItemName":"Dragon Scale","Qty":1}]},
        "BotDelay":1000}"#;
    let path = w.dir.join("gbot/pack/BuyerBot.gbot");
    std::fs::write(&path, raw).unwrap();
    let index = serde_json::json!({"version": 1, "sources": [], "entries": [{
        "id": "gbot/pack/BuyerBot.gbot", "title": "Buyer Bot", "format": "gbot", "category": "Gold",
        "keywords": ["gold"], "path": "gbot/pack/BuyerBot.gbot", "original_path": "BuyerBot.gbot",
        "sha256": sha256_hex(raw.as_bytes()), "size": raw.len(), "source_repo": "auqw/Scripts",
        "runnable": true,
    }]});
    std::fs::write(w.dir.join("index.json"), index.to_string()).unwrap();
    w.scripts.reload(&w.ctx);
    let start = Instant::now();
    while !matches!(w.scripts.load, LoadState::Ready(_)) {
        assert!(start.elapsed() < Duration::from_secs(10));
        w.frame(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    let asks = |w: &Window| {
        ["Check before running", "Approve and run", "Approve only", "Run without trading", "Allow trading", "Don't ask again"].into_iter().find(|text| w.shows(text))
    };

    w.click("Gold");
    w.click("Run");
    assert_eq!(asks(&w), None, "{:?}", w.texts);
    // Its settings are the owner's to set, so they still open before the first run.
    assert!(w.shows("Save and run"), "{:?}", w.texts);
    w.click("Save and run");
    let reqs = w.scripts.take_requests();
    assert!(matches!(&reqs[..], [ScriptsRequest::Run { path: ran, .. }] if *ran == path));
    w.click("Run");
    assert_eq!(asks(&w), None, "{:?}", w.texts);
    assert_eq!(w.scripts.take_requests().len(), 1);
    w.click("Buyer Bot");
    assert_eq!(asks(&w), None, "{:?}", w.texts);
}

#[test]
fn maker_checks_before_play_and_requires_the_listed_gold_buy() {
    use grimlite_bot::script_library::chain::QuestChain;
    let mut w = Window::new("maker-buy", &[]);
    w.ctx
        .options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    w.click("Bot Maker");
    for (_, title, _, _) in grimlite_bot::maker::TILES {
        assert!(w.shows(title), "no {title}");
    }
    w.click("A merge item");
    w.click("Assault Pack");
    assert!(w.shows("Before it starts"));
    let at = w
        .texts
        .iter()
        .find(|(t, _)| t == "Before it starts")
        .unwrap()
        .1
        .center();
    w.frame(vec![
        egui::Event::PointerMoved(at),
        egui::Event::MouseWheel {
            phase: egui::TouchPhase::Move,
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -500.),
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    w.frames(25);
    assert!(w.shows("Total gold") && w.shows("Up to 5000"));
    w.click("Check");
    assert!(w.scripts.take_requests().is_empty());
    w.click("Start");
    assert!(w.scripts.take_requests().is_empty());
    w.click("Allow these buys for this bot");
    w.click("Start");
    let requests = w.scripts.take_requests();
    let [
        ScriptsRequest::Run {
            path,
            raw,
            options: None,
        },
    ] = &requests[..]
    else {
        panic!("one reviewed run")
    };
    assert_eq!(
        path.parent().unwrap(),
        w.dir.join(MY_SCRIPTS_DIR).join("Merges")
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), *raw);
    assert!(QuestChain::parse(raw).unwrap().compile().is_ok());
}

#[test]
fn maker_shared_preview_is_consumed_once_and_cancel_does_nothing() {
    let mut w = Window::new("maker-shared", &[]);
    w.ctx
        .options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
    w.scripts.fixture_maker("files");
    w.frames(4);
    assert!(w.shows("Allow once") && w.scripts.take_requests().is_empty());
    w.click("Don't run");
    assert!(w.scripts.take_requests().is_empty() && !w.shows("Allow once"));
    w.scripts.fixture_maker("files");
    w.frames(4);
    w.click("Allow once");
    assert_eq!(w.scripts.take_requests().len(), 1);
    w.click("Back");
    assert!(!w.shows("Allow once"));
    assert!(w.scripts.take_requests().is_empty());
}

#[test]
fn maker_copies_the_complete_long_code() {
    let mut w = Window::new("maker-code", &[]);
    w.scripts.fixture_maker("share");
    w.frames(30);
    w.click("Copy code");
    let code = w.copied.take().unwrap();
    assert!(code.len() > 200);
    let c = grimlite_bot::maker::decode(&code).unwrap();
    assert_eq!(c.name, "Assault Pack");
    assert_eq!(c.farm.unwrap().steps.len(), 2);
}

#[test]
fn maker_clicking_a_sentence_opens_its_editor_before_the_next_step() {
    let mut w = Window::new("maker-row", &[]);
    w.scripts.fixture_maker("plan");
    w.frames(5);
    w.click("Fight Undead Mage");
    assert!(w.top_of("Change this step").unwrap() < w.top_of("Merge Assault Pack").unwrap());
    w.click("Done");
    assert!(!w.shows("Change this step"));
}

#[test]
fn recent_scripts_and_run_again_are_isolated_per_account_and_hide_legacy_runs() {
    let runs = [
        record_for(Some("Alice"), 3, "GoldOne.cs", "finished", ""),
        record_for(Some("Bob"), 2, "GoldTwo.cs", "finished", ""),
        record_for(None, 1, "GoldBot.gbot", "finished", ""),
    ];
    let mut w = Window::new("per-account", &runs);
    // "Hero" has no runs of its own and must NOT see Alice's, Bob's, or legacy untagged runs.
    assert!(!w.shows("Run again"), "untagged/other-account runs leaked: {:?}", w.texts);

    // Log in as Alice: sees only GoldOne.cs.
    w.bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
        logged_in: true,
        username: "Alice".into(),
        ..Default::default()
    });
    w.frames(4);
    assert!(w.shows("Run again") && w.shows("Gold One"), "{:?}", w.texts);
    assert!(!w.shows("Gold Two") && !w.shows("Gold Bot"), "{:?}", w.texts);

    // Switch to Bob: sees only GoldTwo.cs.
    w.bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
        logged_in: true,
        username: "Bob".into(),
        ..Default::default()
    });
    w.frames(4);
    assert!(w.shows("Run again") && w.shows("Gold Two"), "{:?}", w.texts);
    assert!(!w.shows("Gold One") && !w.shows("Gold Bot"), "{:?}", w.texts);

    // Log out: nothing shown.
    w.bot.state.update_player(grimlite_bot::state::PlayerSnapshot::default());
    w.frames(4);
    assert!(!w.shows("Run again"), "logged-out tab must not show recent runs: {:?}", w.texts);
}
