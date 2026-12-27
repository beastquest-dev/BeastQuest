//! Quest chain tests: parsing, compiling, the preview matching a hand-written `.gbot`, and
//! whole runs on a fake game (no network, no Flash).

use super::*;
use crate::Bot;
use crate::control::events::EventKind;
use crate::host::{BotError, FlashArg, FlashHost};
use crate::progress::{Phase, PhaseTimeouts};
use crate::state::PlayerSnapshot;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

fn step(quest: i32, map: &str, monster: &str, item: &str, count: u32) -> ChainStep {
    ChainStep {
        monsters: if monster.is_empty() { vec![] } else { vec![monster.into()] },
        item: item.into(),
        count,
        ..ChainStep::new(quest, map)
    }
}

// ---------------------------------------------------------------- parsing and checks

#[test]
fn parsing_limits_text_and_lists_before_compilation() {
    let mut c = QuestChain::new("A");
    assert!(QuestChain::parse(&(c.to_json() + &" ".repeat(MAX_CHAIN_BYTES))).is_err());
    let line = step(1, "farm", "Bat", "", 1);
    c.steps = vec![line.clone(); MAX_LINES + 1];
    assert!(QuestChain::parse(&c.to_json()).is_err());
    c.farm = Some(FarmSection {
        steps: std::mem::take(&mut c.steps),
        passes: 1,
    });
    assert!(QuestChain::parse(&c.to_json()).is_err());
    c.farm = None;
    c.steps.push(line);
    c.steps[0].monsters = vec!["Bat".into(); MAX_MONSTERS + 1];
    assert!(QuestChain::parse(&c.to_json()).is_err());
    assert!(c.compile().is_err());
    c.steps.clear();
    c.drops = Some(DropFilter {
        keep: vec!["Tooth".into(); crate::drop_filter::MAX_RULES + 1],
        ..DropFilter::default()
    });
    assert!(QuestChain::parse(&c.to_json()).is_err());
}

#[test]
fn both_sections_share_command_and_memory_limits() {
    let mut c = QuestChain::new("A");
    let mut line = step(0, "farm", "Bat", "", 1);
    line.monsters = vec!["Bat".into(); MAX_MONSTERS];
    let count = MAX_COMMANDS / MAX_MONSTERS / 2;
    c.steps = vec![line.clone(); count];
    c.farm = Some(FarmSection {
        steps: vec![line.clone(); count],
        passes: 1,
    });
    assert!(c.compile().unwrap_err().contains("commands"));
    c.farm = None;
    line.monsters[0] = "x".repeat(MAX_FIELD_BYTES);
    c.steps = vec![line; count];
    let raw = c.to_json();
    assert!(
        QuestChain::parse(&raw)
            .unwrap()
            .compile()
            .unwrap_err()
            .contains("memory")
    );
    c.steps.truncate(1);
    assert!(c.compile().is_ok());
    c.steps[0].map = "a".repeat(MAX_FIELD_BYTES + 1);
    assert!(c.compile().is_err());
}

#[test]
fn completion_cannot_interpret_the_chain_name() {
    let mut c = QuestChain::new("Before {CLEAR} after");
    c.steps.push(step(1, "farm", "", "", 1));
    let compiled = c.compile().unwrap();
    assert_eq!(compiled.plan.name, c.name);
    assert!(compiled.config.commands.iter().any(|cmd| matches!(
        cmd, BotCommand::Log { text, debug: false } if text == "Quest chain finished."
    )));
}

#[test]
fn parse_checks_format_and_version() {
    let ok = r#"{"format":"beastquest-chain","version":1,"name":"x","steps":[{"quest":1,"map":"a","monsters":["m"],"item":"i"}]}"#;
    let c = QuestChain::parse(ok).unwrap();
    assert_eq!(c.steps[0].cell, "Enter");
    assert_eq!(c.steps[0].pad, "Spawn");
    assert_eq!(c.steps[0].count, 1);
    let e = QuestChain::parse(r#"{"format":"beastquest-chain","version":4,"name":"x"}"#).unwrap_err();
    assert!(e.contains("version 4") && e.contains("reads versions 1 to 3"), "{e}");
    let e = QuestChain::parse(r#"{"format":"other","version":1,"name":"x"}"#).unwrap_err();
    assert!(e.contains("not a quest chain"), "{e}");
    let e = QuestChain::parse(
        r#"{"format":"beastquest-chain","version":1,"name":"x","stepz":[]}"#,
    )
    .unwrap_err();
    assert!(e.contains("mistake"), "{e}");
}

#[test]
fn round_trip_keeps_the_chain() {
    let mut c = QuestChain::new("Round trip");
    c.steps.push(step(5, "battleon", "Frogzard", "Tooth", 3));
    c.farm = Some(FarmSection {
        steps: vec![step(0, "farm", "Slime", "", 1)],
        passes: 4,
    });
    let mut again = QuestChain::parse(&c.to_json()).unwrap();
    assert!(again.source_sha256.is_some());
    again.source_sha256 = None;
    assert_eq!(again, c);
}

#[test]
fn compile_refuses_bad_lines_in_plain_words() {
    let mut c = QuestChain::new("bad");
    assert!(c.compile().unwrap_err().contains("no lines"));
    c.steps.push(step(1, "", "m", "i", 1));
    assert!(c.compile().unwrap_err().contains("Story line 1: the map is missing"));
    c.steps[0] = step(1, "map", "", "Tooth", 1);
    assert!(c.compile().unwrap_err().contains("name the monster that drops Tooth"));
    c.steps[0] = step(1, "map", "m", "i", 0);
    assert!(c.compile().unwrap_err().contains("count"));
    c.steps[0] = step(0, "map", "", "", 1);
    assert!(c.compile().unwrap_err().contains("needs a monster"));
    // A hunt-only line in the middle of its quest would block the lines after it.
    c.steps = vec![step(7, "map", "a", "", 1), step(7, "map", "b", "Gem", 1)];
    assert!(c.compile().unwrap_err().contains("must be the last line of that quest"));
}

fn click(quest: i32, map: &str, id: i32, item: &str, count: u32) -> ChainStep {
    ChainStep {
        click: id,
        temp: true,
        ..step(quest, map, "", item, count)
    }
}

fn click_chain(steps: Vec<ChainStep>) -> QuestChain {
    let mut c = QuestChain::new("Clicks");
    c.version = CHAIN_CLICKS_VERSION;
    c.steps = steps;
    c
}

#[test]
fn click_lines_need_version_three_and_survive_a_round_trip() {
    let mut c = click_chain(vec![click(9, "crypt", 77, "Old Key", 2)]);
    let mut again = QuestChain::parse(&c.to_json()).unwrap();
    again.source_sha256 = None;
    assert_eq!(again, c);
    for old in [CHAIN_VERSION, CHAIN_STEPS_VERSION] {
        c.version = old;
        let e = c.compile().unwrap_err();
        assert!(e.contains("\"version\": 3"), "{e}");
    }
    // A chain without a click never mentions the field.
    assert!(!click_chain(vec![step(1, "a", "m", "i", 1)]).to_json().contains("click"));
}

#[test]
fn bad_click_lines_are_refused_in_plain_words() {
    let good = click(9, "crypt", 77, "Old Key", 2);
    let refused = |s: ChainStep, words: &str| {
        let e = click_chain(vec![s]).compile().unwrap_err();
        assert!(e.starts_with("Story line 1:") && e.contains(words), "{e}");
    };
    refused(ChainStep { click: -1, ..good.clone() }, "positive number");
    refused(ChainStep { item: " ".into(), ..good.clone() }, "name the item that click 77 gives");
    refused(ChainStep { item: "Key, Rope".into(), ..good.clone() }, "one item per line");
    refused(ChainStep { count: 0, ..good.clone() }, "between 1 and 100");
    refused(ChainStep { count: 101, ..good.clone() }, "between 1 and 100");
    refused(ChainStep { map: String::new(), ..good.clone() }, "the map is missing");
    refused(ChainStep { monsters: vec!["Bat".into()], ..good.clone() }, "on its own line");
    refused(ChainStep { quest: 0, reward: 5, ..good.clone() }, "a reward needs a quest");
    refused(ChainStep { rank: 4, ..good }, "a rank goes on a hunt line");
    let action = Some(ChainAction::Wear { item: "Old Class".into() });
    refused(
        ChainStep { click: 77, action, ..ChainStep::new(0, "crypt") },
        "only the action and the map",
    );
}

#[test]
fn a_click_line_looks_before_it_clicks_and_has_a_last_try() {
    let compiled = click_chain(vec![click(9, "crypt", 77, "Old Key", 2)]).compile().unwrap();
    let cmds = &compiled.config.commands;
    assert_eq!(compiled.plan.entries.len(), cmds.len());
    let at = |want: &dyn Fn(&BotCommand) -> bool| cmds.iter().position(want).unwrap();
    let look = at(&|c| {
        matches!(c, BotCommand::Statement { kind: StatementKind::InTemp, value1, value2 }
            if value1 == "Old Key" && value2 == "2")
    });
    let clicked = at(&|c| {
        matches!(c, BotCommand::ChainAct { action: ChainAction::Click { id: 77, item, temp: true } }
            if item == "Old Key")
    });
    let joined = at(&|c| matches!(c, BotCommand::Join { .. }));
    let stood = at(&|c| {
        matches!(c, BotCommand::ChainAct { action: ChainAction::Stand { cell, pad } }
            if cell == "Enter" && pad == "Spawn")
    });
    let limit = at(&|c| {
        matches!(c, BotCommand::Statement { kind: StatementKind::IntLessThan, value1, value2 }
            if value1 == CLICK_VAR && value2 == "6")
    });
    let turn_in = at(&|c| matches!(c, BotCommand::CompleteQuest { quest_id: 9, .. }));
    let arrived = at(&|c| {
        matches!(c, BotCommand::ChainAct { action: ChainAction::Need { item, count: 2, temp: true, map } }
            if item == "Old Key" && map == "crypt")
    });
    assert!(joined < stood && stood < look && look < clicked && clicked < limit && limit < arrived && arrived < turn_in);
    // From the pad to the last check: what the size limit counts for one line.
    assert_eq!(arrived + 1 - stood, super::CLICK_COMMANDS);
    let clicks = cmds.iter().filter(|c| {
        matches!(c, BotCommand::ChainAct { action: ChainAction::Click { .. } } | BotCommand::MapItem { .. })
    });
    assert_eq!(clicks.count(), 1);
    // A quest item is not a drop; a bag item is looked for in the bag and picked up.
    assert!(compiled.config.drops.is_empty());
    let bag = ChainStep { temp: false, ..click(0, "crypt", 78, "Lantern", 1) };
    let compiled = click_chain(vec![bag]).compile().unwrap();
    assert_eq!(compiled.config.drops, vec!["Lantern".to_string()]);
    assert!(compiled.config.commands.iter().any(|c| matches!(
        c,
        BotCommand::Statement { kind: StatementKind::InInventory, .. }
    )));
}

#[test]
fn click_lines_count_toward_the_command_limit() {
    let lines = vec![click(0, "crypt", 77, "Old Key", 1); MAX_LINES];
    let mut c = click_chain(lines.clone());
    c.farm = Some(FarmSection { steps: lines, passes: 1 });
    match c.compile() {
        Ok(compiled) => assert!(compiled.config.commands.len() <= MAX_COMMANDS),
        Err(e) => assert!(e.contains("exceed") || e.contains("too much memory"), "{e}"),
    }
}

#[test]
fn the_preview_lists_the_map_click() {
    let c = click_chain(vec![click(9, "crypt", 77, "Old Key", 2)]);
    let report = analyze_chain_text(&c.to_json());
    assert!(report.blocked_reason().is_none(), "{:?}", report.blocked_reason());
    let listed = c.compile().unwrap().config.commands.iter().map(ToString::to_string).collect::<Vec<_>>();
    for line in ["Stand in Enter, Spawn", "Click map item 77 for Old Key"] {
        assert!(listed.iter().any(|l| l == line), "{line}: {listed:?}");
    }
}

#[test]
fn compiled_steps_have_no_shop_steps_and_a_plan_slot_each() {
    let mut c = QuestChain::new("plan");
    c.steps = vec![step(1, "a", "m", "i", 2), step(2, "b", "n", "", 1)];
    c.farm = Some(FarmSection {
        steps: vec![step(3, "c", "o", "j", 1)],
        passes: 2,
    });
    let compiled = c.compile().unwrap();
    assert_eq!(compiled.plan.entries.len(), compiled.config.commands.len());
    assert_eq!(compiled.plan.story_lines, 2);
    assert_eq!(compiled.plan.farm_lines, 1);
    assert_eq!(compiled.plan.passes, Some(2));
    assert!(compiled.config.commands.iter().all(|cmd| !matches!(
        cmd,
        BotCommand::LoadShop { .. } | BotCommand::Buy { .. } | BotCommand::Sell { .. } | BotCommand::Packet { .. }
    )));
    // Non-temporary items are picked up.
    assert_eq!(compiled.config.drops, vec!["i".to_string(), "j".to_string()]);
    assert!(compiled.config.enable_pickup);
}

/// The chain's preview and flags must be exactly those of the same steps written as a `.gbot`.
#[test]
fn chain_preview_and_flags_match_the_equivalent_gbot() {
    let raw = r#"{
      "format": "beastquest-chain", "version": 1, "name": "Teeth",
      "steps": [
        {"quest": 4, "map": "battleon", "cell": "r2", "pad": "Left", "monsters": ["Frogzard"], "item": "Frogzard Tooth", "count": 5}
      ],
      "farm": {"steps": [{"map": "farm", "monsters": ["Slime"]}], "passes": 3}
    }"#;
    let t = |name: &str| format!("Grimoire.Botting.Commands.{name}, Grimoire");
    let gbot = serde_json::json!({
        "$type": "Grimoire.Botting.Configuration, Grimoire",
        "Commands": {"$values": [
            {"$type": t("Misc.Statements.CmdQuestCompletedOnce"), "Value1": "4", "Value2": ""},
            {"$type": t("Misc.CmdGotoLabel"), "Label": "bq-story-1-done"},
            {"$type": t("Map.CmdJoin"), "Map": "battleon", "Cell": "r2", "Pad": "Left"},
            {"$type": t("Quest.CmdAcceptQuest"), "Quest": {"QuestID": 4}},
            {"$type": t("Combat.CmdKillFor"), "Monster": "Frogzard", "ItemName": "Frogzard Tooth", "Quantity": "5", "ItemType": 0, "Hunt": true},
            {"$type": t("Quest.CmdCompleteQuest"), "Quest": {"QuestID": 4, "ItemID": 0}},
            {"$type": t("Misc.CmdLabel"), "Name": "bq-story-1-done"},
            {"$type": t("Misc.CmdInt"), "Int": "bq-pass", "Value": 0, "type": 0},
            {"$type": t("Misc.CmdLabel"), "Name": "bq-farm"},
            {"$type": t("Map.CmdJoin"), "Map": "farm", "Cell": "Enter", "Pad": "Spawn"},
            {"$type": t("Combat.CmdKill"), "Monster": "Slime", "Hunt": true},
            {"$type": t("Misc.CmdInt"), "Int": "bq-pass", "Value": 1, "type": 1},
            {"$type": t("Misc.Statements.CmdIntLessThan"), "Value1": "bq-pass", "Value2": "3"},
            {"$type": t("Misc.CmdGotoLabel"), "Label": "bq-farm"},
            {"$type": t("Misc.CmdLog"), "Text": "Quest chain Teeth finished.", "Debug": false},
            {"$type": t("Misc.CmdStop")}
        ]}
    })
    .to_string();
    let from_chain = analyze_chain_text(raw);
    let from_gbot = risk::analyze_gbot_text(&gbot);
    assert_eq!(from_chain.parse_error, None);
    assert_eq!(from_gbot.parse_error, None);
    assert_eq!(from_chain.steps, from_gbot.steps, "same plain-words preview");
    assert_eq!(from_chain.flags, from_gbot.flags, "same risk flags");
    assert_eq!(from_chain.steps.len(), 16);
    assert!(from_chain.steps[0].to_lowercase().contains("quest completed once: 4"), "{}", from_chain.steps[0]);
}

#[test]
fn a_bad_chain_reports_a_parse_error_and_cannot_run() {
    let r = analyze_chain_text("{\"format\":\"beastquest-chain\",\"version\":1,\"name\":\"x\"}");
    assert!(r.blocked_reason().unwrap().contains("no lines"));
}

// ---------------------------------------------------------------- runs on a fake game

#[derive(Default)]
struct World {
    bot: Option<Weak<Bot>>,
    completed_once: HashSet<i32>,
    /// One-time quests: the game marks these completed once after a turn-in.
    once: HashSet<i32>,
    in_progress: HashSet<i32>,
    /// What the game says of a quest it would not take back: "unlocked" or "daily_done".
    values: HashMap<i32, serde_json::Value>,
    /// Quest -> items it needs.
    needs: HashMap<i32, Vec<(String, i32)>>,
    /// Map item ID -> what a click gives, and how many clicks do nothing first.
    clicks: HashMap<i32, (String, u32)>,
    /// How long the game takes to answer a click.
    slow: Duration,
    /// Cell -> the pads it has. A cell that is not here tells nothing about its pads.
    pads: HashMap<String, Vec<String>>,
    /// Each move inside a map: cell and pad.
    moves: Vec<(String, String)>,
    /// Monster -> item it drops (one per kill).
    drops: HashMap<String, String>,
    inventory: HashMap<String, i32>,
    events: Vec<String>,
}

struct GameHost {
    w: Arc<Mutex<World>>,
}

impl GameHost {
    fn new(w: World) -> Arc<Self> {
        Arc::new(Self { w: Arc::new(Mutex::new(w)) })
    }

    fn events(&self) -> Vec<String> {
        self.w.lock().events.clone()
    }
}

fn s(args: &[FlashArg], i: usize) -> String {
    match args.get(i) {
        Some(FlashArg::String(s)) => s.clone(),
        Some(FlashArg::Number(n)) => (*n as i64).to_string(),
        _ => String::new(),
    }
}

fn n(args: &[FlashArg], i: usize) -> i32 {
    s(args, i).parse().unwrap_or(0)
}

fn b(v: bool) -> Result<String, BotError> {
    Ok(if v { "true" } else { "false" }.into())
}

impl World {
    /// Tells the bot what is in the bag, as the server's item messages do in the game.
    fn tell_bag(&self) {
        let Some(bot) = self.bot.as_ref().and_then(Weak::upgrade) else { return };
        *bot.state.inventory.write() = (1..)
            .zip(self.inventory.iter().filter(|(_, qty)| **qty > 0))
            .map(|(id, (name, qty))| crate::game::state::SimpleItem {
                id,
                name: name.clone(),
                qty: *qty,
                ..Default::default()
            })
            .collect();
    }
}

impl FlashHost for GameHost {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let mut w = self.w.lock();
        match name {
            "joinMap" => {
                let map = s(args, 0);
                let base = map.split('-').next().unwrap_or("").to_string();
                w.events.push(format!("join:{base}"));
                if let Some(bot) = w.bot.as_ref().and_then(Weak::upgrade) {
                    let mut p = bot.state.player.write();
                    p.map = base;
                    p.cell = s(args, 1);
                    p.pad = s(args, 2);
                }
                b(true)
            }
            "moveToCell" => {
                w.moves.push((s(args, 0), s(args, 1)));
                if let Some(bot) = w.bot.as_ref().and_then(Weak::upgrade) {
                    let mut p = bot.state.player.write();
                    p.cell = s(args, 0);
                    p.pad = s(args, 1);
                }
                b(true)
            }
            "isNull" => {
                let cell = w.bot.as_ref().and_then(Weak::upgrade).map(|b| b.state.player.read().cell.clone());
                let asked = s(args, 0);
                match (cell.and_then(|c| w.pads.get(&c)), asked.strip_prefix("world.map.")) {
                    (Some(pads), Some(pad)) => b(!pads.iter().any(|p| p == pad)),
                    _ => Ok(String::new()),
                }
            }
            "isQuestLoaded" | "isMapLoading" | "hasTarget" => b(name == "isQuestLoaded"),
            "isQuestCompletedOnce" => b(w.completed_once.contains(&n(args, 0))),
            "isQuestInProgress" => b(w.in_progress.contains(&n(args, 0))),
            "getQuestValues" => {
                let q = n(args, 0);
                Ok(serde_json::json!({ q.to_string(): w.values.get(&q).cloned().unwrap_or_default() }).to_string())
            }
            "acceptQuest" => {
                let q = n(args, 0);
                w.events.push(format!("accept:{q}"));
                w.in_progress.insert(q);
                b(true)
            }
            "canCompleteQuest" => {
                let q = n(args, 0);
                let ready = w.in_progress.contains(&q)
                    && w.needs.get(&q).is_none_or(|needs| {
                        needs
                            .iter()
                            .all(|(item, c)| w.inventory.get(item).copied().unwrap_or(0) >= *c)
                    });
                b(ready)
            }
            "completeQuest" => {
                let q = n(args, 0);
                w.events.push(format!("complete:{q}"));
                w.in_progress.remove(&q);
                if w.once.contains(&q) {
                    w.completed_once.insert(q);
                }
                for (item, c) in w.needs.get(&q).cloned().unwrap_or_default() {
                    *w.inventory.entry(item).or_insert(0) -= c;
                }
                b(true)
            }
            "getMapItem" => {
                let id = n(args, 0);
                w.events.push(format!("click:{id}"));
                let given = match w.clicks.get_mut(&id) {
                    Some((item, 0)) => Some(item.clone()),
                    Some((_, wait)) => {
                        *wait -= 1;
                        None
                    }
                    None => None,
                };
                if let Some(item) = given {
                    let (world, slow) = (self.w.clone(), w.slow);
                    let give = move |w: &mut World| {
                        *w.inventory.entry(item).or_insert(0) += 1;
                        w.tell_bag();
                    };
                    if slow.is_zero() {
                        give(&mut w);
                    } else {
                        std::thread::spawn(move || {
                            std::thread::sleep(slow);
                            give(&mut world.lock());
                        });
                    }
                }
                b(true)
            }
            "isMonsterAvailable" => b(true),
            "attackMonster" => {
                let m = s(args, 0);
                w.events.push(format!("kill:{m}"));
                if let Some(item) = w.drops.get(&m).cloned() {
                    *w.inventory.entry(item).or_insert(0) += 1;
                }
                if let Some(bot) = w.bot.as_ref().and_then(Weak::upgrade) {
                    bot.state.add_kill_for_test();
                }
                b(true)
            }
            "hasItem" | "hasTempItem" => {
                let have = w.inventory.get(&s(args, 0)).copied().unwrap_or(0);
                b(have >= n(args, 1).max(1))
            }
            _ => Ok(String::new()),
        }
    }
}

fn game(w: World) -> (Arc<Bot>, Arc<GameHost>) {
    let host = GameHost::new(w);
    let bot = Bot::new();
    host.w.lock().bot = Some(Arc::downgrade(&bot));
    bot.state.update_player(PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        alive: true,
        hp: 1000,
        max_hp: 1000,
        state: 1,
        map: "battleon".into(),
        cell: "Enter".into(),
        pad: "Spawn".into(),
        ..Default::default()
    });
    host.w.lock().tell_bag();
    bot.set_host(host.clone());
    (bot, host)
}

/// Saves the chain's text as approved in a state file of this bot's own (the gate reads it).
fn approve(bot: &Arc<Bot>, chain: &QuestChain) -> QuestChain {
    let raw = chain.to_json();
    let parsed = QuestChain::parse(&raw).expect("chain parses");
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("bq-chain-state-{}-{n}.json", std::process::id()));
    let mut st = crate::script_library::state::ScriptsState::new_empty();
    st.approve(parsed.source_sha256.as_deref().unwrap());
    st.save(&path).unwrap();
    bot.set_scripts_state_path(Some(path));
    parsed
}

fn run(bot: &Arc<Bot>, chain: &QuestChain, limit: Duration) {
    let parsed = approve(bot, chain);
    let mut compiled = parsed.compile().expect("chain compiles");
    compiled.config.bot_delay = 50;
    bot.load_quest_chain(&chain.name, compiled).unwrap();
    bot.try_start_bot().expect("the approved chain starts");
    let deadline = Instant::now() + limit;
    while bot.runner.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!bot.runner.is_running(), "the chain did not end in time");
    // The runner thread publishes its last progress after the flag drops.
    let until = Instant::now() + Duration::from_secs(3);
    while bot.progress.snapshot().running && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn world_with_quests() -> World {
    let mut w = World::default();
    w.needs.insert(1, vec![("Fang".into(), 1)]);
    w.needs.insert(2, vec![("Gem".into(), 2), ("Horn".into(), 1)]);
    w.needs.insert(3, vec![("Scale".into(), 1)]);
    w.drops.insert("Wolf".into(), "Fang".into());
    w.drops.insert("Golem".into(), "Gem".into());
    w.drops.insert("Ram".into(), "Horn".into());
    w.drops.insert("Snake".into(), "Scale".into());
    w.once.extend([1, 2, 3]);
    w
}

#[test]
fn chain_skips_completed_quests_without_travelling_and_runs_the_rest_in_order() {
    let mut w = world_with_quests();
    w.completed_once.insert(1);
    let (bot, host) = game(w);
    let mut chain = QuestChain::new("Order");
    chain.steps = vec![
        step(1, "wolfden", "Wolf", "Fang", 1),
        step(2, "quarry", "Golem", "Gem", 2),
        step(2, "pasture", "Ram", "Horn", 1),
        step(3, "swamp", "Snake", "Scale", 1),
    ];
    run(&bot, &chain, Duration::from_secs(20));
    let ev = host.events();
    assert!(!ev.iter().any(|e| e == "join:wolfden" || e == "accept:1" || e == "complete:1"), "{ev:?}");
    let pos = |name: &str| ev.iter().position(|e| e == name).unwrap_or_else(|| panic!("{name} missing: {ev:?}"));
    assert!(pos("join:quarry") < pos("accept:2"));
    assert!(pos("accept:2") < pos("kill:Golem"));
    assert!(pos("kill:Golem") < pos("join:pasture"));
    assert!(pos("join:pasture") < pos("kill:Ram"));
    assert!(pos("kill:Ram") < pos("complete:2"));
    assert!(pos("complete:2") < pos("join:swamp"));
    assert!(pos("accept:3") < pos("complete:3"));
    assert_eq!(ev.iter().filter(|e| *e == "accept:2").count(), 1, "one accept per quest");
    assert_eq!(ev.iter().filter(|e| *e == "complete:2").count(), 1, "one turn-in per quest");
    let p = bot.progress.snapshot();
    assert_eq!(p.phase, Phase::Finished, "{p:?}");
    assert_eq!(p.failure, None);
}

#[test]
fn a_click_line_clicks_until_the_items_are_there_then_turns_in() {
    let mut w = World::default();
    w.needs.insert(9, vec![("Old Key".into(), 2)]);
    w.clicks.insert(77, ("Old Key".into(), 1));
    let (bot, host) = game(w);
    run(&bot, &click_chain(vec![click(9, "crypt", 77, "Old Key", 2)]), Duration::from_secs(40));
    let ev = host.events();
    assert_eq!(ev.iter().filter(|e| *e == "click:77").count(), 3, "{ev:?}");
    let pos = |name: &str| ev.iter().position(|e| e == name).unwrap_or_else(|| panic!("{name} missing: {ev:?}"));
    assert!(pos("join:crypt") < pos("accept:9") && pos("accept:9") < pos("click:77"));
    assert!(ev.iter().rposition(|e| e == "click:77").unwrap() < pos("complete:9"));
    let p = bot.progress.snapshot();
    assert_eq!(p.phase, Phase::Finished, "{p:?}");
}

#[test]
fn a_slow_answer_costs_one_click_only() {
    let mut w = World::default();
    w.needs.insert(9, vec![("Old Key".into(), 2)]);
    w.clicks.insert(77, ("Old Key".into(), 0));
    // Later than the pause after a map click.
    w.slow = Duration::from_millis(2_500);
    let (bot, host) = game(w);
    run(&bot, &click_chain(vec![click(9, "crypt", 77, "Old Key", 2)]), Duration::from_secs(40));
    let ev = host.events();
    assert_eq!(ev.iter().filter(|e| *e == "click:77").count(), 2, "{ev:?}");
    let p = bot.progress.snapshot();
    assert_eq!(p.phase, Phase::Finished, "{p:?}");
}

#[test]
fn a_click_line_stands_on_a_pad_the_room_has() {
    let mut w = World::default();
    w.needs.insert(9, vec![("Old Key".into(), 1)]);
    w.clicks.insert(77, ("Old Key".into(), 0));
    w.pads.insert("Enter".into(), vec!["Left".into()]);
    let (bot, host) = game(w);
    run(&bot, &click_chain(vec![click(9, "crypt", 77, "Old Key", 1)]), Duration::from_secs(40));
    let moves = host.w.lock().moves.clone();
    assert_eq!(moves, vec![("Enter".to_string(), "Left".to_string())]);
    assert_eq!(host.events().iter().filter(|e| *e == "click:77").count(), 1);
    assert_eq!(bot.progress.snapshot().phase, Phase::Finished);
}

#[test]
fn a_click_that_never_gives_the_item_stops_the_run_and_says_why() {
    let mut w = World::default();
    w.needs.insert(9, vec![("Old Key".into(), 2)]);
    let (bot, host) = game(w);
    run(&bot, &click_chain(vec![click(9, "crypt", 77, "Old Key", 2)]), Duration::from_secs(60));
    let ev = host.events();
    // The wanted count and four spare tries, then nothing more.
    assert_eq!(ev.iter().filter(|e| *e == "click:77").count(), 6, "{ev:?}");
    assert!(!ev.iter().any(|e| e == "complete:9"), "{ev:?}");
    let p = bot.progress.snapshot();
    assert_eq!(p.phase, Phase::Failed, "{p:?}");
    let why = p.failure.unwrap_or_default();
    assert!(why.contains("Old Key") && why.contains("crypt"), "{why}");
}

#[test]
fn a_click_line_that_is_already_done_clicks_nothing() {
    let mut w = World::default();
    w.needs.insert(9, vec![("Old Key".into(), 1)]);
    w.inventory.insert("Old Key".into(), 1);
    let (bot, host) = game(w);
    run(&bot, &click_chain(vec![click(9, "crypt", 77, "Old Key", 1)]), Duration::from_secs(20));
    let ev = host.events();
    assert!(!ev.iter().any(|e| e.starts_with("click:")), "{ev:?}");
    assert!(ev.iter().any(|e| e == "complete:9"), "{ev:?}");
}

#[test]
fn farm_passes_stop_at_the_count() {
    let mut w = World::default();
    w.needs.insert(10, vec![("Slime".into(), 1)]);
    w.drops.insert("Blob".into(), "Slime".into());
    let (bot, host) = game(w);
    let mut chain = QuestChain::new("Farm");
    chain.farm = Some(FarmSection {
        steps: vec![step(10, "bog", "Blob", "Slime", 1)],
        passes: 3,
    });
    run(&bot, &chain, Duration::from_secs(30));
    let ev = host.events();
    assert_eq!(ev.iter().filter(|e| *e == "complete:10").count(), 3, "{ev:?}");
    assert_eq!(ev.iter().filter(|e| *e == "accept:10").count(), 3, "{ev:?}");
    let p = bot.progress.snapshot();
    assert_eq!(p.phase, Phase::Finished);
    assert_eq!(p.pass, Some(3));
    assert_eq!(p.passes, Some(3));
}

fn collect_progress(bot: &Arc<Bot>) -> Arc<Mutex<Vec<serde_json::Value>>> {
    let got = Arc::new(Mutex::new(Vec::new()));
    let sink = got.clone();
    bot.events.subscribe(
        EventKind::BotProgress.bit(),
        Arc::new(move |e: &crate::control::events::BotEvent| sink.lock().push(e.data.clone())),
    );
    got
}

#[test]
fn progress_events_arrive_in_order() {
    let (bot, _host) = game(world_with_quests());
    let got = collect_progress(&bot);
    let mut chain = QuestChain::new("Events");
    chain.steps = vec![step(1, "wolfden", "Wolf", "Fang", 1)];
    run(&bot, &chain, Duration::from_secs(15));
    let events = got.lock().clone();
    let mut phases: Vec<String> = Vec::new();
    for e in &events {
        let p = e["phase"].as_str().unwrap().to_string();
        if phases.last() != Some(&p) {
            phases.push(p);
        }
    }
    assert_eq!(
        phases,
        ["starting", "travelling", "accepting_quest", "hunting", "turning_in", "finished"],
        "{events:#?}"
    );
    let seqs: Vec<u64> = events.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "seq counts up: {seqs:?}");
    let hunting = events.iter().find(|e| e["phase"] == "hunting").unwrap();
    assert_eq!(hunting["phase_label"], "story line 1 of 1: hunting");
    assert_eq!(hunting["detail"], "Hunting Wolf for Fang x1");
    assert_eq!(hunting["kind"], "quest_chain");
}

#[test]
fn a_hunt_that_never_progresses_times_out_with_a_plain_reason() {
    // The wolf drops nothing, so the hunt never moves forward.
    let mut w = world_with_quests();
    w.drops.clear();
    let (bot, _host) = game(w);
    bot.progress.set_timeouts(PhaseTimeouts::all(Duration::from_millis(800)));
    let got = collect_progress(&bot);
    let mut chain = QuestChain::new("Stuck");
    chain.steps = vec![step(1, "wolfden", "Wolf", "Fang", 1)];
    let started = Instant::now();
    run(&bot, &chain, Duration::from_secs(15));
    assert!(started.elapsed() < Duration::from_secs(10));
    let p = bot.progress.snapshot();
    assert_eq!(p.phase, Phase::Failed);
    let why = p.failure.expect("a failure reason");
    assert!(
        why.starts_with("Hunting Wolf for Fang x1 (story line 1) made no progress for"),
        "{why}"
    );
    assert!(why.contains("Likely cause:"), "{why}");
    let last = got.lock().last().cloned().unwrap();
    assert_eq!(last["phase"], "failed");
    assert_eq!(last["failure"].as_str(), Some(why.as_str()));
}

#[test]
fn a_turn_in_that_does_not_take_fails_with_a_plain_reason() {
    // The quest never becomes ready, so the turn-in is refused by the game.
    let mut w = world_with_quests();
    w.needs.insert(1, vec![("Fang".into(), 1), ("Unobtainium".into(), 1)]);
    let (bot, host) = game(w);
    bot.progress.set_timeouts(PhaseTimeouts::all(Duration::from_millis(2000)));
    let mut chain = QuestChain::new("No turn-in");
    chain.steps = vec![step(1, "wolfden", "Wolf", "Fang", 1), step(3, "swamp", "Snake", "Scale", 1)];
    run(&bot, &chain, Duration::from_secs(15));
    let p = bot.progress.snapshot();
    let why = p.failure.expect("a failure reason");
    assert!(why.starts_with("Turning in quest 1 (story line 1) did not"), "{why}");
    assert!(why.contains("Likely cause: an item the quest needs is missing"), "{why}");
    assert!(!host.events().iter().any(|e| e == "join:swamp"), "the chain stopped there");
}

/// Live, 20261227: the game let the character take Mine Crafting, whose earlier quests were not
/// done. The bot farmed 30 ore and then said an item was missing.
#[test]
fn a_quest_the_game_would_not_take_back_ends_the_run_before_the_hunt() {
    for (values, said) in [
        (serde_json::json!({"loaded": true, "unlocked": false, "daily_done": false}), "is still locked for this character"),
        (serde_json::json!({"loaded": true, "unlocked": true, "daily_done": true}), "was done already"),
    ] {
        let mut w = world_with_quests();
        w.values.insert(1, values);
        let (bot, host) = game(w);
        bot.progress.set_timeouts(PhaseTimeouts::all(Duration::from_millis(2000)));
        let mut chain = QuestChain::new("Locked");
        chain.steps = vec![step(1, "wolfden", "Wolf", "Fang", 1)];
        run(&bot, &chain, Duration::from_secs(15));
        let why = bot.progress.snapshot().failure.expect("a failure reason");
        assert!(why.contains(said), "{why}");
        assert!(!host.events().iter().any(|e| e.starts_with("kill:")), "{:?}", host.events());
    }
}

/// The worked examples in `docs/QUEST-CHAINS.md` parse, compile and carry no shop steps.
#[test]
fn doc_examples_parse_and_compile() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/QUEST-CHAINS.md");
    let doc = std::fs::read_to_string(&path).expect("quest chain doc");
    let mut found = 0;
    for block in doc.split("```json\n").skip(1) {
        let json = block.split("```").next().unwrap();
        let chain = QuestChain::parse(json).unwrap_or_else(|e| panic!("doc example does not parse: {e}"));
        chain.compile().unwrap_or_else(|e| panic!("doc example does not compile: {e}"));
        let report = analyze_chain_text(json);
        assert!(report.blocked_reason().is_none());
        assert!(report.flags.is_empty(), "{:?}", report.flags);
        found += 1;
    }
    assert_eq!(found, 3, "the doc has three worked examples");
}

/// A chain file swapped on disk after it was read: the bytes that were read, hashed and approved
/// are the ones that run.
#[test]
fn a_chain_swapped_after_its_read_runs_the_approved_bytes() {
    let (bot, host) = game(world_with_quests());
    let mut approved = QuestChain::new("Approved");
    approved.steps = vec![step(1, "wolfden", "Wolf", "Fang", 1)];
    let mut swapped = QuestChain::new("Swapped");
    swapped.steps = vec![step(3, "swamp", "Snake", "Scale", 1)];
    let dir = std::env::temp_dir().join(format!("bq-chain-swap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Swap.bqchain");
    std::fs::write(&path, approved.to_json()).unwrap();
    let (p, s) = (path.clone(), swapped.to_json());
    crate::script_library::gate::read_hook::on_next_read(&path, move || std::fs::write(&p, s).unwrap());

    let raw = crate::script_library::gate::read_script(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), swapped.to_json(), "swapped after the read");
    let chain = QuestChain::parse(&raw).unwrap();
    let state_path = dir.join("state.json");
    let mut st = crate::script_library::state::ScriptsState::new_empty();
    st.approve(&analyze_chain_text(&raw).approval_key);
    st.save(&state_path).unwrap();
    bot.set_scripts_state_path(Some(state_path));
    let mut compiled = chain.compile().unwrap();
    compiled.config.bot_delay = 50;
    bot.load_quest_chain(&chain.name, compiled).unwrap();
    bot.try_start_bot().expect("the approved chain starts");
    let deadline = Instant::now() + Duration::from_secs(20);
    while bot.runner.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let ev = host.events();
    assert!(ev.iter().any(|e| e == "join:wolfden"), "{ev:?}");
    assert!(!ev.iter().any(|e| e == "join:swamp"), "{ev:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
