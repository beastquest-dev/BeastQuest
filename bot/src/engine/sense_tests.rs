use super::*;
use crate::host::{BotError, FlashArg, FlashHost};
use crate::state::{PlayerSnapshot, SimpleItem};
use std::sync::atomic::AtomicUsize;

#[derive(Default)]
struct Counting(AtomicUsize);

impl FlashHost for Counting {
    fn call(&self, _: &str, _: &[FlashArg]) -> Result<String, BotError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(String::new())
    }
}

fn tab() -> (Arc<Bot>, Arc<Counting>, Arc<Sense>) {
    let bot = Bot::new();
    let host = Arc::new(Counting::default());
    bot.set_host(host.clone());
    bot.state.update_player(PlayerSnapshot {
        logged_in: true,
        username: "Testhero".into(),
        uid: 7,
        xp: 100,
        ..PlayerSnapshot::default()
    });
    let sense = Sense::attach(&bot);
    (bot, host, sense)
}

const RUN: &str = "1700000000000-0000abcd";

fn start(bot: &Bot) {
    bot.events.publish(EventKind::BotStarted, || json!({"run_id": RUN, "name": "FrogFarm.gbot"}));
}

fn stop(bot: &Bot) {
    bot.events.publish(
        EventKind::BotStopped,
        || json!({"run_id": RUN, "reason": "Stop was pressed.", "totals": {"kills": 3, "drops": 2}}),
    );
}

fn packet(bot: &Bot, o: &str) {
    let text = format!(r#"{{"t":"xt","b":{{"r":-1,"o":{o}}}}}"#);
    bot.events.publish(EventKind::PacketIn, || json!({"text": text}));
}

fn texts(sense: &Sense) -> Vec<(String, u64)> {
    sense.timeline().0.into_iter().map(|e| (e.text, e.count)).collect()
}

fn later(secs: u64) -> Instant {
    Instant::now() + Duration::from_secs(secs)
}

#[test]
fn payouts_add_up_and_only_confirmed_replies_count() {
    let (bot, _, sense) = tab();
    start(&bot);
    packet(&bot, r#"{"cmd":"initUserData","uid":7,"data":{"intExpToLevel":"1100","strEmail":"a@b.c"}}"#);
    packet(&bot, r#"{"cmd":"addGoldExp","intGold":3,"intExp":20,"iCP":355,"typ":"m"}"#);
    packet(&bot, r#"{"cmd":"addGoldExp","intGold":7,"intExp":30,"typ":"q"}"#);
    packet(&bot, r#"{"cmd":"buyItem","ItemID":5,"bitSuccess":0}"#);
    packet(&bot, r#"{"cmd":"buyItem","ItemID":5}"#);
    packet(&bot, r#"{"cmd":"sellItem","CharItemID":9,"iQty":1}"#);
    packet(&bot, r#"{"cmd":"ccqr","QuestID":4,"bSuccess":0}"#);
    packet(&bot, r#"{"cmd":"buyItem","ItemID":5,"bitSuccess":1}"#);
    packet(&bot, r#"{"cmd":"sellItem","CharItemID":9,"iQty":2,"bSuccess":1}"#);
    packet(&bot, r#"{"cmd":"acceptQuest","QuestID":4,"bSuccess":1}"#);
    packet(&bot, r#"{"cmd":"ccqr","QuestID":4,"bSuccess":1}"#);
    let view = sense.run_view(&bot, later(100)).unwrap();
    assert_eq!((view.gold.total, view.xp.total, view.class_points.total), (Some(10), Some(50), Some(355)));
    // 10 gold in about 100 s is about 360 an hour.
    assert!((350..=365).contains(&view.gold.per_hour.unwrap()), "{:?}", view.gold);
    // 1000 XP to go at about 1800 an hour.
    assert!((1900..=2100).contains(&view.to_level.unwrap().as_secs()), "{:?}", view.to_level);
    let got: Vec<String> = texts(&sense).into_iter().map(|t| t.0).collect();
    assert_eq!(got, ["Run started", "Bought an item", "Sold an item", "Quest taken: #4", "Quest turned in: #4"]);
}

#[test]
fn repeats_fold_and_the_timeline_is_kept_with_the_run_without_names() {
    let (bot, _, sense) = tab();
    let dir = std::env::temp_dir().join(format!("bq-sense-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    bot.runner.runs().set_dir(Some(dir.clone()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("1600000000000-0000abcd.sense.json"), "{}").unwrap();
    start(&bot);
    for _ in 0..40 {
        bot.events.publish(EventKind::MonsterKilled, || json!({"name": "Frogzard"}));
        bot.events.publish(EventKind::Drop, || json!({"items": [{"name": "Testhero's Tongue", "qty": 1}]}));
    }
    bot.events.publish(EventKind::PlayerDied, || json!({}));
    stop(&bot);
    let lines = texts(&sense);
    assert_eq!(lines[1], ("Killed Frogzard".into(), 40));
    assert_eq!(lines[2], ("Drop: [name]'s Tongue".into(), 40));
    assert_eq!(lines[4], ("Run ended. Stop was pressed.".into(), 1));
    let view = sense.run_view(&bot, later(500)).unwrap();
    assert_eq!((view.running, view.kills.total, view.drops.total), (false, Some(3), Some(2)));
    assert!(view.elapsed < Duration::from_secs(5), "the time stops with the run");
    let out = sense.export(&bot, later(500)).unwrap();
    assert!(out.contains("Killed Frogzard") && !out.contains("Testhero"), "{out}");
    let path = dir.join(format!("{RUN}.sense.json"));
    let t0 = Instant::now();
    while !path.exists() && t0.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(20));
    let saved: SavedRun = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!((saved.deaths, saved.kills), (1, 3));
    assert!(!dir.join("1600000000000-0000abcd.sense.json").exists(), "a timeline with no record is removed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_the_game_did_not_say_is_unknown_and_values_go_old_at_logout() {
    let (bot, _, sense) = tab();
    assert!(sense.run_view(&bot, Instant::now()).is_none());
    *bot.state.inventory.write() = vec![SimpleItem { id: 1, name: "Tongue".into(), qty: 7, ..Default::default() }];
    start(&bot);
    let view = sense.run_view(&bot, later(100)).unwrap();
    assert_eq!((view.gold, view.class_points, view.to_level, view.to_goal), (Tally::default(), Tally::default(), None, None));
    packet(&bot, r#"{"cmd":"addGoldExp","intGold":1,"intExp":1}"#);
    bot.events.publish(EventKind::Logout, || json!({}));
    let view = sense.run_view(&bot, later(480)).unwrap();
    assert!(view.old_for.unwrap() >= Duration::from_secs(479), "{:?}", view.old_for);
    assert_eq!((view.gold.total, view.class_points.total, view.to_level), (Some(1), None, None));
    bot.events.publish(EventKind::Login, || json!({"username": "Testhero"}));
    assert!(sense.run_view(&bot, Instant::now()).unwrap().old_for.is_none());
    assert!(texts(&sense).iter().any(|t| t.0 == "Logged in again"));
}

#[test]
fn a_busy_map_is_skipped_by_its_command_name() {
    let (bot, _, sense) = tab();
    start(&bot);
    let monsters: String = (0..100).map(|i| format!(r#""{i}":{{"intHP":100}},"#)).collect();
    let tick = format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"ct","m":{{{monsters}"x":0}}}}}}}}"#);
    let before = sense.revision();
    let t0 = Instant::now();
    for _ in 0..20_000 {
        sense.on_packet(&bot, &tick, t0);
        sense.on_packet(&bot, "%xt%loginResponse%-1%true%7%Testhero%", t0);
        sense.on_packet(&bot, r#"{"b":{"o":{"cmd":"uotls","m":"\"cmd\":\"addGoldExp\""}}}"#, t0);
    }
    assert!(t0.elapsed() < Duration::from_secs(2), "{:?}", t0.elapsed());
    assert_eq!(sense.parsed.load(Ordering::SeqCst), 0);
    assert_eq!(sense.revision(), before);
}

#[test]
fn looking_sends_nothing_to_the_game() {
    let (bot, host, sense) = tab();
    start(&bot);
    packet(&bot, r#"{"cmd":"addGoldExp","intGold":1,"intExp":1}"#);
    bot.events.publish(EventKind::MonsterKilled, || json!({"name": "Frogzard"}));
    let calls = host.0.load(Ordering::SeqCst);
    let _ = (sense.run_view(&bot, later(60)), sense.timeline(), sense.quests(&bot, None), sense.export(&bot, later(60)));
    stop(&bot);
    let _ = sense.run_view(&bot, later(90));
    assert_eq!(host.0.load(Ordering::SeqCst), calls);
    assert_eq!(calls, 0);
}

#[test]
fn the_timeline_has_a_size_limit() {
    let (bot, _, sense) = tab();
    start(&bot);
    for i in 0..MAX_ENTRIES + 20 {
        bot.events.publish(EventKind::MonsterKilled, || json!({"name": format!("Monster {i}")}));
    }
    let (lines, dropped) = sense.timeline();
    assert_eq!((lines.len(), dropped), (MAX_ENTRIES, 21));
}

#[test]
fn a_cs_run_does_not_show_the_last_scripts_wanted_drops() {
    let (bot, _, sense) = tab();
    let kind = |id: &str, kind: &str| {
        bot.events.publish(EventKind::BotStarted, || json!({"run_id": id, "name": "Run", "kind": kind}));
    };
    bot.progress.start("FrogFarm.gbot", 1, None, Instant::now());
    bot.progress.set_goals(vec![crate::progress::GoalTarget { name: "frog leg".into(), qty: 50 }]);
    kind(RUN, "gbot");
    assert_eq!(sense.run_view(&bot, Instant::now()).unwrap().wanted.len(), 1);
    stop(&bot);
    kind("1700000000001-0000abcd", "skua_cs");
    let view = sense.run_view(&bot, later(60)).unwrap();
    assert!(view.wanted.is_empty() && view.to_goal.is_none(), "{:?}", view.wanted);
}
