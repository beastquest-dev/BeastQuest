//! Tests on a made-up game: no test here needs the client or a login.

use super::facts::{ClassFact, CsvFacts, Facts, Limits, QuestFact, Time, Way};
use super::goals::{BigChoice, GoalBook, GoalKind, Goals};
use super::plan::{Plan, State, Step, Target, plan};
use super::scan::{OwnedClass, OwnedReputation, Scan, Stories, load_bank, scan};
use super::wiki::WikiFacts;
use super::{Reading, TOP_RANK, rank_for_needed_points, rank_of_points, rank_starts_at};
use crate::engine::spend::{AccountKey, SpendBook, SystemClock};
use crate::engine::world::Space;
use crate::flash::Flash;
use crate::host::{BotError, FlashArg, FlashHost};
use crate::script_library::data::ItemCount;
use crate::state::{GameState, PlayerSnapshot, SimpleItem};
use parking_lot::Mutex;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

// ---- A made-up game ----

/// Answers only the reads a scan may make, and keeps a list of them.
struct FakeGame {
    fields: [Option<String>; 7],
    factions: String,
    /// Slots where the game's own answer is different from the text.
    wrong: Vec<usize>,
    /// The game does not answer `getQuestValue`.
    silent: bool,
    calls: Mutex<Vec<String>>,
}

impl FakeGame {
    fn new() -> Self {
        Self {
            fields: std::array::from_fn(|_| Some("0".repeat(100))),
            factions: r#"[{"FactionID":"2","sName":"Good","iRank":4},{"FactionID":3,"sName":"Evil","iRank":10}]"#.into(),
            wrong: Vec::new(),
            silent: false,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn with_steps(steps: &[(usize, char)]) -> Self {
        let mut game = Self::new();
        for (slot, digit) in steps {
            let field = game.fields[slot / 100].as_mut().unwrap();
            field.replace_range(slot % 100..=slot % 100, &digit.to_string());
        }
        game
    }

    fn quest_value(&self, slot: usize) -> i64 {
        let digit = self.fields[slot / 100]
            .as_ref()
            .and_then(|f| f.chars().nth(slot % 100));
        let value = digit.and_then(|c| c.to_digit(36)).map_or(-1, i64::from);
        if self.wrong.contains(&slot) {
            value + 1
        } else {
            value
        }
    }
}

impl FlashHost for FakeGame {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let Some(FlashArg::String(path)) = args.first() else {
            panic!("no path in {name}")
        };
        self.calls.lock().push(format!("{name} {path}"));
        match (name, path.as_str()) {
            ("getGameObject", "world.myAvatar.factions") => Ok(self.factions.clone()),
            ("getGameObject", path) => {
                let n = path
                    .strip_prefix("world.myAvatar.objData.strQuests")
                    .expect("only story fields");
                let at = if n.is_empty() {
                    0
                } else {
                    n.parse::<usize>().unwrap() - 1
                };
                Ok(serde_json::to_string(&self.fields[at]).unwrap())
            }
            ("callGameFunction", "world.getQuestValue") => {
                let Some(FlashArg::Number(slot)) = args.get(1) else {
                    panic!("no slot")
                };
                if self.silent {
                    Ok("null".into())
                } else {
                    Ok(self.quest_value(*slot as usize).to_string())
                }
            }
            _ => panic!("a scan must not call {name} {path}"),
        }
    }
}

fn class_item(name: &str, points: i32) -> SimpleItem {
    SimpleItem {
        name: name.into(),
        qty: points,
        category: "Class".into(),
        ..SimpleItem::default()
    }
}

fn player() -> PlayerSnapshot {
    PlayerSnapshot {
        logged_in: true,
        username: "Testhero".into(),
        uid: 7,
        level: 14,
        gold: 5000,
        class_name: "Healer".into(),
        class_rank: 3,
        ..PlayerSnapshot::default()
    }
}

fn state(player: PlayerSnapshot) -> GameState {
    let state = GameState::default();
    state.update_player(player);
    *state.inventory.write() = vec![class_item("Healer", 4000), class_item("Mage", 302_500)];
    state
}

fn bank_arrives(state: &Arc<GameState>, items: serde_json::Value) {
    use crate::capture::{Interceptor, MessageInfo};
    use crate::log::LogBuffer;
    use crate::state::StatePacketInterceptor;
    let packet = serde_json::json!({"b":{"o":{"cmd":"loadBank","items":items}}});
    StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()))
        .intercept(&mut MessageInfo::new(packet.to_string()), false);
}

fn read(state: &GameState, game: FakeGame) -> (Scan, Vec<String>) {
    let game = Arc::new(game);
    let out = scan(state, &Flash::new(game.clone()));
    let calls = game.calls.lock().clone();
    (out, calls)
}

fn stories_of(game: FakeGame) -> Scan {
    read(&state(player()), game).0
}

// ---- Ranks ----

#[test]
fn ranks_follow_the_points() {
    for rank in 1..=TOP_RANK {
        let start = rank_starts_at(rank);
        assert_eq!(rank_of_points(start), rank);
        assert_eq!(rank_for_needed_points(start), rank);
        if rank < TOP_RANK {
            assert_eq!(rank_of_points(rank_starts_at(rank + 1) - 1), rank);
            assert_eq!(
                rank_for_needed_points(start + 1),
                rank + 1,
                "one point more needs the next rank"
            );
        }
    }
}

// ---- Scan ----

#[test]
fn a_scan_reads_the_character() {
    let mut who = player();
    (who.bag_slots, who.coins) = (40, 12);
    let state = Arc::new(state(who));
    let (before, _) = read(&state, FakeGame::new());
    assert_eq!(
        before.owns_class("Archfiend"),
        Reading::unknown("the bank is not read yet")
    );
    assert_eq!(before.owns_class("healer"), Reading::Known(true));
    bank_arrives(
        &state,
        serde_json::json!([{"ItemID":9,"sName":"Rogue","sType":"Class","iQty":900}]),
    );
    let (got, _) = read(&state, FakeGame::with_steps(&[(5, '3')]));
    assert_eq!(
        (got.level.known(), got.gold.known(), got.acs.known()),
        (Some(&14), Some(&5000), Some(&12))
    );
    assert_eq!(got.member, Reading::Known(false));
    assert_eq!(got.class("Healer").unwrap().rank, Reading::Known(3));
    assert_eq!(got.class("Mage").unwrap().rank, Reading::Known(10));
    let rogue = got.class("Rogue").unwrap();
    assert!(rogue.in_bank && rogue.rank == Reading::Known(2));
    assert_eq!(got.owns_class("Archfiend"), Reading::Known(false));
    assert_eq!(
        (got.reputation_rank(2), got.reputation_rank(3)),
        (Reading::Known(4), Reading::Known(10))
    );
    assert_eq!(got.reputation_rank(99), Reading::Known(1), "never started");
    assert_eq!(got.points_in(99), Some(0));
    assert_eq!(got.story_step_done(5, 3), Reading::Known(true));
    assert_eq!(got.story_step_done(5, 4), Reading::Known(false));
}

#[test]
fn values_not_sent_are_unknown() {
    let (out, calls) = read(&GameState::default(), FakeGame::new());
    assert_eq!(out.level.why(), Some("log in first"));
    assert!(calls.is_empty());
    // Logged in, but the bag has not arrived: the zeros prove nothing.
    let loading = GameState::default();
    loading.update_player(player());
    let (out, _) = read(&loading, FakeGame::new());
    for why in [
        out.gold.why(),
        out.acs.why(),
        out.member.why(),
        out.level.why(),
    ] {
        assert!(why.unwrap().contains("still loading"));
    }
    // The slot counts still read 0.
    let (out, _) = read(&state(player()), FakeGame::new());
    assert!(out.bag.known().is_none() && out.bank.known().is_none());
    let mut game = FakeGame::new();
    game.factions = "[]".into();
    assert!(stories_of(game).reputations.known().is_none());
    let mut game = FakeGame::new();
    game.factions = "null".into();
    assert!(stories_of(game).reputations.known().is_none());
}

#[test]
fn class_ranks_need_the_worn_class_to_agree() {
    let mut who = player();
    who.class_rank = 5;
    let (out, _) = read(&state(who), FakeGame::new());
    assert_eq!(
        out.class("Healer").unwrap().rank,
        Reading::Known(5),
        "the game shows this one"
    );
    assert!(out.class("Mage").unwrap().rank.known().is_none());
}

#[test]
fn story_slots_are_read_on_both_sides_of_a_field_end() {
    let steps = [
        (99, '1'),
        (100, '2'),
        (199, '9'),
        (200, 'A'),
        (350, 'Y'),
        (699, 'Z'),
    ];
    let out = stories_of(FakeGame::with_steps(&steps));
    for (slot, digit) in steps {
        let step = digit.to_digit(36).unwrap() as i32;
        assert_eq!(
            out.story_step(slot as i32),
            Reading::Known(step),
            "slot {slot}"
        );
        assert_eq!(out.story_step_done(slot as i32, step), Reading::Known(true));
    }
    assert_eq!(out.story_step(98), Reading::Known(0));
    assert_eq!(out.story_step(101), Reading::Known(0));
    for slot in [-1, 0, 700, i32::MAX] {
        assert!(out.story_step(slot).known().is_none(), "slot {slot}");
    }
    for value in [-1, 0, 36] {
        assert!(
            out.story_step_done(99, value).known().is_none(),
            "value {value}"
        );
    }
}

#[test]
fn any_disagreement_makes_every_story_unknown() {
    for slot in [0, 99, 100, 150, 199, 200, 600, 699] {
        let mut game = FakeGame::with_steps(&[(150, '7')]);
        game.wrong.push(slot);
        let out = stories_of(game);
        assert_eq!(
            out.stories.why(),
            Some("the story record does not match the game's own answer"),
            "slot {slot}"
        );
        assert!(out.story_step_done(350, 1).known().is_none());
    }
    let mut game = FakeGame::new();
    game.silent = true;
    assert_eq!(
        stories_of(game).stories.why(),
        Some("the game did not answer for a story")
    );
}

#[test]
fn a_field_that_does_not_read_is_unknown_and_the_others_stay() {
    let bad = [
        None,
        Some(String::new()),
        Some("Z".repeat(100)),
        Some("0".repeat(101)),
        Some("0-1".into()),
    ];
    for field in bad {
        let mut game = FakeGame::with_steps(&[(150, '7')]);
        game.fields[0].clone_from(&field);
        let out = stories_of(game);
        assert!(out.story_step(50).known().is_none(), "{field:?}");
        assert_eq!(out.story_step(150), Reading::Known(7), "{field:?}");
    }
    // A short field says nothing about the slots after its end.
    let mut game = FakeGame::new();
    game.fields[6] = Some("01".into());
    let out = stories_of(game);
    assert_eq!(out.story_step(601), Reading::Known(1));
    assert!(out.story_step(602).known().is_none());
    // Fast Travel filled in every field.
    let mut game = FakeGame::new();
    game.fields = std::array::from_fn(|_| Some("Z".repeat(100)));
    assert!(
        stories_of(game)
            .stories
            .why()
            .unwrap()
            .contains("Fast Travel")
    );
}

#[test]
fn a_scan_only_reads_and_reads_little() {
    let started: Vec<(usize, char)> = (0..7).map(|n| (n * 100 + 50, '5')).collect();
    let (out, calls) = read(&state(player()), FakeGame::with_steps(&started));
    assert!(out.stories.known().is_some());
    // The made-up game panics on any other call, so none of these can reach the server.
    let count = |what: &str| calls.iter().filter(|c| c.contains(what)).count();
    assert_eq!(
        (
            count("strQuests"),
            count("factions"),
            count("getQuestValue")
        ),
        (7, 1, 21)
    );
    assert_eq!(calls.len(), 29);
}

#[test]
fn the_bank_is_asked_for_one_time_at_most() {
    let state = Arc::new(state(player()));
    let asked = Cell::new(0);
    let wait = Duration::from_millis(60);
    let read = || state.bank_loaded();
    let ask = || asked.set(asked.get() + 1);
    assert!(
        !load_bank(&state, &read, ask, &|| false, wait),
        "stopped: nothing is asked"
    );
    assert_eq!(asked.get(), 0);
    assert!(
        !load_bank(&state, &read, ask, &|| true, wait),
        "no answer is not an empty bank"
    );
    assert_eq!(asked.get(), 1);
    let open = || {
        asked.set(asked.get() + 1);
        bank_arrives(&state, serde_json::json!([]));
    };
    assert!(load_bank(&state, &read, open, &|| true, wait));
    assert_eq!(asked.get(), 2);
    let never = || panic!("the bank is read already");
    assert!(load_bank(&state, &read, never, &|| true, wait));
    let out = GameState::default();
    let never = || panic!("not logged in");
    assert!(!load_bank(&out, &|| out.bank_loaded(), never, &|| true, wait));
}

/// The game client's own bank: `null` until its download ended.
struct ClientBank {
    items: Mutex<Option<serde_json::Value>>,
    asked: std::sync::atomic::AtomicU32,
}

impl FlashHost for ClientBank {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let Some(FlashArg::String(path)) = args.first() else {
            panic!("no path in {name}")
        };
        let items = self.items.lock();
        Ok(match (name, path.as_str()) {
            ("getGameObject", "world.myAvatar.bank") if items.is_some() => "[]".into(),
            ("getGameObject", "world.myAvatar.bank") => "null".into(),
            ("getGameObject", "world.bankinfo.BankArray") => {
                items.as_ref().map_or("[]".into(), ToString::to_string)
            }
            ("callGameFunction0", "getBank") => {
                self.asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                "null".into()
            }
            other => panic!("not a bank read: {other:?}"),
        })
    }
}

#[test]
fn the_bank_is_read_from_the_game_client() {
    let asked = |c: &ClientBank| c.asked.load(std::sync::atomic::Ordering::Relaxed);
    let client = Arc::new(ClientBank { items: Mutex::new(None), asked: 0.into() });
    let flash = Flash::new(client.clone());
    let state = state(player());
    assert!(!crate::bank::read(&state, &flash), "an unfinished download is not an empty bank");
    crate::bank::ask(&flash);
    assert_eq!(asked(&client), 1);

    *client.items.lock() = Some(serde_json::json!([]));
    crate::bank::ask(&flash);
    assert_eq!(asked(&client), 1, "a bank the client has is not asked for again");
    *state.inventory.write() = Vec::new();
    assert!(!crate::bank::read(&state, &flash), "the character is not there yet");
    *state.inventory.write() = vec![class_item("Mage", 0)];
    assert!(crate::bank::read(&state, &flash), "an empty bank is a known bank");
    assert!(state.bank_loaded() && state.bank_list().is_empty());

    state.reset_session();
    state.update_player(player());
    state.inventory.write().push(class_item("Mage", 0));
    *client.items.lock() = Some(serde_json::json!([
        {"ItemID": 7, "sName": "Paint", "iQty": 15, "iStk": 99, "CharItemID": 9}
    ]));
    assert!(crate::bank::read(&state, &flash));
    let bank = state.bank_list();
    assert_eq!((bank.len(), bank[0].name.as_str(), bank[0].qty), (1, "Paint", 15));
}

#[test]
fn a_computer_without_lists_plays_from_the_ones_in_the_app() {
    let none = std::env::temp_dir().join("beastquest-no-such-lists");
    let (facts, why) = WikiFacts::load_or_wiki(&none).unwrap();
    assert_eq!(why, None);
    assert!(facts.stories().len() > 400 && facts.reputations().len() > 50, "{} {}", facts.stories().len(), facts.reputations().len());
    assert!(facts.classes().iter().any(|c| c.name == "Rogue"));
    let data = crate::script_library::data::RefData::load(&none).unwrap();
    assert!(data.dir.as_os_str().is_empty(), "they are not from a folder");
    assert!(data.quests.len() > 9000 && data.items.len() > 15000 && data.drops.len() > 20000 && data.shops.len() > 100);
    let core = &data.quest(618).unwrap().requirements;
    assert!(core.iter().any(|r| r.name == "Chaotic Wind Core"), "the game's spelling, not the wiki's: {core:?}");
    assert!(data.shops.iter().all(|s| s.example_source.is_empty()), "no script is named");
}

#[test]
fn a_damaged_list_of_the_owners_is_said_and_the_wikis_facts_stay() {
    let dir = std::env::temp_dir().join(format!("beastquest-half-lists-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("items.csv"), "item_id,name,type,member,ac,temp\n").unwrap();
    let read = WikiFacts::load_or_wiki(&dir);
    let whole = crate::script_library::data::RefData::load(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    let (facts, why) = read.unwrap();
    assert!(why.unwrap().contains("quests.csv"));
    assert!(facts.classes().iter().any(|c| c.name == "Rogue"));
    assert!(whole.unwrap_err().contains("quests.csv is missing"));
}

// ---- Facts ----

const QUESTS: &str = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n";
const ITEMS: &str = "name,type,member,ac\n";

#[test]
fn facts_come_from_the_csv_files() {
    let quests = format!(
        "{QUESTS}1,First,false,5,true,20,1,1,0,0,0,,\n2,Second,true,10,true,20,2,1,0,0,0,,\n\
         3,Repeat,false,1,false,-1,0,4,900,0,0,,\n4,No record,false,1,true,,,1,0,0,0,,\n"
    );
    let facts = CsvFacts::from_text(
        &quests,
        &format!("{ITEMS}Mage,Class,false,false\nmage,Class,true,true\nSword,Sword,false,false\n"),
    )
    .unwrap();
    assert_eq!(facts.stories().get(&20), Some(&vec![1, 2]));
    assert_eq!(
        facts.stories().len(),
        1,
        "a quest with no record is not a story"
    );
    let quests = format!(
        "{QUESTS}1,Repeatable step,false,1,false,20,1,,0,0,0,,\n2,End,false,1,true,20,2,,0,0,0,,\n\
         3,After the story,false,1,false,20,3,,0,0,0,,\n4,No story,false,1,false,21,1,,0,0,0,,\n"
    );
    let facts2 = CsvFacts::from_text(&quests, ITEMS).unwrap();
    assert_eq!(facts2.stories(), &std::collections::BTreeMap::from([(20, vec![1, 2])]));
    assert_eq!(facts.reputations(), [4]);
    assert_eq!(facts.classes().len(), 1);
    let mage = facts.class("MAGE").unwrap();
    assert!(mage.member == Some(false) && mage.ac == Some(false), "one free version is enough");
    let target = Target::Class {
        name: "Mage".into(),
    };
    assert_eq!(
        (facts.limits(&target), facts.time(&target)),
        (Limits::default(), Time::default()),
        "nothing is guessed"
    );
    assert!(
        CsvFacts::from_text("", ITEMS)
            .unwrap_err()
            .contains("quests.csv")
    );
    assert!(
        CsvFacts::from_text("quest_id,name\n1,x\n", ITEMS)
            .unwrap_err()
            .contains("no column")
    );
}

// ---- Plan ----

#[derive(Default)]
struct FakeFacts {
    quests: Vec<QuestFact>,
    classes: Vec<ClassFact>,
    reputations: Vec<i32>,
    stories: BTreeMap<i32, Vec<i32>>,
    needs: Vec<(Target, Target)>,
    limits: Vec<(Target, Limits)>,
    times: Vec<(Target, u32)>,
    ways: BTreeMap<String, Vec<Way>>,
    month: u32,
}

impl Facts for FakeFacts {
    fn quests(&self) -> &[QuestFact] {
        &self.quests
    }
    fn quest(&self, id: i32) -> Option<&QuestFact> {
        self.quests.iter().find(|q| q.id == id)
    }
    fn classes(&self) -> &[ClassFact] {
        &self.classes
    }
    fn class(&self, name: &str) -> Option<&ClassFact> {
        self.classes
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }
    fn reputations(&self) -> &[i32] {
        &self.reputations
    }
    fn stories(&self) -> &BTreeMap<i32, Vec<i32>> {
        &self.stories
    }
    fn gold_cap(&self) -> i64 {
        100_000_000
    }
    fn needs(&self, target: &Target) -> Vec<Target> {
        self.needs
            .iter()
            .filter(|(t, _)| t == target)
            .map(|(_, n)| n.clone())
            .collect()
    }
    fn limits(&self, target: &Target) -> Limits {
        self.limits
            .iter()
            .find(|(t, _)| t == target)
            .map(|(_, l)| l.clone())
            .unwrap_or_default()
    }
    fn ways(&self, class: &str) -> &[Way] {
        self.ways.get(class).map_or(&[], Vec::as_slice)
    }
    fn month(&self) -> u32 {
        self.month
    }
    fn time(&self, target: &Target) -> Time {
        Time {
            takes: None,
            saves: self
                .times
                .iter()
                .find(|(t, _)| t == target)
                .map(|(_, s)| *s),
        }
    }
}

/// Story 20 has a free step 1 and a members-only step 2. Story 30 is free. Quest 5 gives the
/// Archer class and needs reputation 4 at rank 3, level 30 and the Mage class.
fn facts() -> FakeFacts {
    let quest = |id: i32, slot: i32, value: i32| QuestFact {
        id,
        name: format!("Quest {id}"),
        level: 1,
        once: slot > 0,
        slot,
        value,
        ..QuestFact::default()
    };
    let class = |name: &str, quests: Vec<i32>| ClassFact {
        name: name.into(),
        quests,
        ..ClassFact::default()
    };
    FakeFacts {
        quests: vec![
            quest(1, 20, 1),
            QuestFact {
                member: true,
                ..quest(2, 20, 2)
            },
            quest(3, 30, 1),
            QuestFact {
                faction: Some(4),
                ..quest(4, -1, 0)
            },
            QuestFact {
                level: 30,
                faction: Some(4),
                faction_points: 3600,
                requirements: vec![ItemCount {
                    name: "Mage".into(),
                    count: 1,
                }],
                ..quest(5, -1, 0)
            },
            quest(6, -1, 0),
        ],
        classes: vec![
            class("Archer", vec![5]),
            class("Mage", vec![6]),
            ClassFact {
                member: Some(true),
                ..class("Knight", vec![6])
            },
        ],
        reputations: vec![4],
        stories: BTreeMap::from([(20, vec![1, 2]), (30, vec![3])]),
        ..FakeFacts::default()
    }
}

fn character(level: u32, member: bool, story: u8) -> Scan {
    let mut out = Scan::nothing("");
    out.level = Reading::Known(level);
    (out.xp, out.gold, out.acs) = (Reading::Known(0), Reading::Known(0), Reading::Known(0));
    out.member = Reading::Known(member);
    out.all_classes = Reading::Known(());
    out.bag = Reading::Known(Space {
        used: 30,
        slots: 40,
    });
    out.reputations = Reading::Known(vec![OwnedReputation {
        id: Some(4),
        name: "Elves".into(),
        rank: 1,
    }]);
    out.stories = Reading::Known(Stories {
        fields: vec![Reading::Known(vec![story; 100])],
    });
    out
}

fn goals(kinds: &[GoalKind]) -> Goals {
    let mut goals = Goals::default();
    for kind in kinds {
        goals.add(kind.clone()).unwrap();
    }
    goals
}

fn class_goal(name: &str) -> GoalKind {
    GoalKind::Class { name: name.into() }
}

fn everything() -> Goals {
    goals(&[
        GoalKind::MaxGold,
        GoalKind::AllReputations,
        GoalKind::AllStories,
        GoalKind::Classes {
            names: vec!["Archer".into(), "Mage".into()],
        },
        GoalKind::Level { level: 100 },
    ])
}

fn titles(plan: &Plan) -> Vec<&str> {
    plan.steps.iter().map(|s| s.title.as_str()).collect()
}

fn step<'a>(plan: &'a Plan, title: &str) -> &'a Step {
    plan.steps
        .iter()
        .find(|s| s.title == title)
        .unwrap_or_else(|| panic!("no {title} in {:?}", titles(plan)))
}

fn blocked(plan: &Plan, title: &str) -> String {
    match &step(plan, title).state {
        State::Blocked(why) => why.join("; "),
        other => panic!("{title} is {other:?}"),
    }
}

fn unsure(plan: &Plan, title: &str) -> String {
    match &step(plan, title).state {
        State::Unsure(why) => why.join("; "),
        other => panic!("{title} is {other:?}"),
    }
}

fn place(plan: &Plan, title: &str) -> usize {
    titles(plan)
        .iter()
        .position(|t| *t == title)
        .unwrap_or_else(|| panic!("no {title} in {:?}", titles(plan)))
}

#[test]
fn a_new_character_gets_every_step_with_a_reason() {
    let out = plan(&character(1, false, 0), &everything(), &facts());
    assert!(out.done.is_empty());
    for step in &out.steps {
        assert!(!step.why.is_empty(), "{}", step.title);
        assert!(
            step.not_known.contains(&"the time it takes"),
            "{}",
            step.title
        );
    }
    let archer = place(&out, "Get the class Archer");
    assert!(place(&out, "Get the class Mage") < archer);
    assert!(place(&out, "Rank Archer to 10") > archer);
    assert!(blocked(&out, "Finish Frostval: Talk to the Knights up to Quest 2").contains("members only"));
    let mut seen = titles(&out);
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), out.steps.len(), "no step comes twice");
}

#[test]
fn a_character_with_everything_has_nothing_left() {
    let mut who = character(100, true, 35);
    who.gold = Reading::Known(100_000_000);
    who.reputations = Reading::Known(vec![OwnedReputation {
        id: Some(4),
        name: "Elves".into(),
        rank: 10,
    }]);
    who.classes = ["Archer", "Mage"]
        .map(|name| OwnedClass {
            name: name.into(),
            rank: Reading::Known(10),
            in_bank: false,
        })
        .to_vec();
    let out = plan(&who, &everything(), &facts());
    assert!(out.steps.is_empty(), "{:?}", titles(&out));
    assert_eq!(out.done.len(), 9);
}

#[test]
fn members_only_depends_on_the_account() {
    let wanted = goals(&[class_goal("Knight"), GoalKind::Story { slot: 20 }]);
    let free = plan(&character(50, false, 1), &wanted, &facts());
    assert!(blocked(&free, "Get the class Knight").contains("members only"));
    assert!(
        blocked(&free, "Rank Knight to 10").contains("which can't be done: Get the class Knight")
    );
    assert!(blocked(&free, "Finish Frostval: Talk to the Knights up to Quest 2").contains("members only"));
    let member = plan(&character(50, true, 1), &wanted, &facts());
    assert!(
        member.steps.iter().all(|s| s.state == State::Ready),
        "{:?}",
        member.steps
    );
    let mut who = character(50, false, 1);
    who.member = Reading::unknown("x");
    let maybe = plan(&who, &wanted, &facts());
    assert!(unsure(&maybe, "Get the class Knight").contains("is not known"));
}

#[test]
fn a_reason_that_repeats_is_said_once() {
    let mut facts = facts();
    for id in 11..=17 {
        facts.quests.push(QuestFact { member: true, ..facts.quests[1].clone() });
        let quest = facts.quests.last_mut().unwrap();
        (quest.id, quest.value, quest.name) = (id, id - 8, format!("Quest {id}"));
        facts.stories.get_mut(&20).unwrap().push(id);
    }
    let wanted = goals(&[GoalKind::Story { slot: 20 }]);
    let out = plan(&character(50, false, 1), &wanted, &facts);
    let story = out.steps.iter().find(|s| matches!(s.state, State::Blocked(_))).unwrap();
    assert_eq!(story.state, State::Blocked(vec!["members only: 8 of its quests".into()]));

    let mut who = character(50, false, 1);
    who.member = Reading::unknown("x");
    let out = plan(&who, &wanted, &facts);
    let story = out.steps.iter().find(|s| matches!(s.state, State::Unsure(_))).unwrap();
    let State::Unsure(why) = &story.state else { unreachable!() };
    assert_eq!(why.len(), 1, "{why:?}");
}

#[test]
fn needs_that_are_not_met_are_one_reason() {
    let names = |n: usize| (1..=n).map(|i| format!("Reach rank {i}")).collect::<Vec<_>>();
    let said = |n| super::plan::needed_first("which can't be done", &names(n));
    assert_eq!(said(0), None);
    assert_eq!(said(1).unwrap(), "it needs this first, which can't be done: Reach rank 1");
    assert_eq!(
        said(2).unwrap(),
        "it needs these first, which can't be done: Reach rank 1, Reach rank 2"
    );
    assert_eq!(
        said(5).unwrap(),
        "it needs these first, which can't be done: Reach rank 1, Reach rank 2 and 3 more"
    );
}

#[test]
fn a_story_of_a_season_is_only_played_in_that_season() {
    let wanted = goals(&[GoalKind::Story { slot: 35 }]);
    let state = |month: u32| {
        let mut facts = facts();
        facts.stories = BTreeMap::from([(35, vec![3])]);
        facts.month = month;
        let out = plan(&character(50, true, 0), &wanted, &facts);
        assert_eq!(out.steps.len(), 1, "{:?}", out.steps);
        out.steps[0].state.clone()
    };
    let State::Blocked(why) = state(6) else { panic!("played in June") };
    assert!(why.join("; ").contains("Newyear is out of season"), "{why:?}");
    for month in [12, 1] {
        assert_eq!(state(month), State::Ready);
    }
}

#[test]
fn unknown_values_are_never_done_and_never_ready() {
    let out = plan(&Scan::nothing("log in first"), &everything(), &facts());
    assert!(out.done.is_empty() && !out.steps.is_empty());
    for step in &out.steps {
        assert_eq!(
            step.state,
            State::Unsure(vec!["log in first".into()]),
            "{}",
            step.title
        );
    }
}

#[test]
fn an_unsure_need_makes_the_step_unsure() {
    let mut who = character(50, true, 0);
    who.reputations = Reading::unknown("not sent");
    let out = plan(&who, &goals(&[class_goal("Archer")]), &facts());
    let why = unsure(&out, "Get the class Archer");
    assert!(
        why.contains("it needs this first, which is not certain: Reach rank 3"),
        "{why}"
    );
    assert!(unsure(&out, "Rank Archer to 10").contains("Get the class Archer"));
    assert_eq!(step(&out, "Get the class Mage").state, State::Ready);
}

#[test]
fn a_need_met_by_a_step_that_can_be_done_is_not_unsure() {
    let mut facts = facts();
    facts.needs.push((
        Target::Level { level: 80 },
        Target::Story { slot: 30, step: 1 },
    ));
    let mut who = character(1, false, 0);
    who.stories = Reading::unknown("Fast Travel is on");
    let mut wanted = goals(&[
        GoalKind::Level { level: 60 },
        GoalKind::Level { level: 80 },
        class_goal("Archer"),
    ]);
    wanted.options.rank_classes = false;
    let out = plan(&who, &wanted, &facts);
    unsure(&out, "Reach level 80");
    let archer = &step(&out, "Get the class Archer").state;
    assert!(
        !format!("{archer:?}").contains("level 30"),
        "level 60 covers level 30: {archer:?}"
    );
}

#[test]
fn needs_come_first_through_the_whole_chain() {
    let mut facts = facts();
    let mage = Target::Class {
        name: "Mage".into(),
    };
    facts
        .needs
        .push((mage, Target::Story { slot: 30, step: 1 }));
    let mut wanted = goals(&[class_goal("Archer")]);
    wanted.options.rank_classes = false;
    let out = plan(&character(1, false, 0), &wanted, &facts);
    let story = place(&out, "Finish the story up to Quest 3");
    let (mage, archer) = (
        place(&out, "Get the class Mage"),
        place(&out, "Get the class Archer"),
    );
    assert!(story < mage && mage < archer);
    assert!(place(&out, "Reach level 30") < archer);
    let first = step(&out, "Finish the story up to Quest 3");
    assert!(!first.wanted);
    assert_eq!(first.why, ["This needs it first: Get the class Mage"]);
    // Facts that go in a circle are reported, and do not hang.
    facts.needs.push((
        Target::Story { slot: 30, step: 1 },
        Target::Class {
            name: "Archer".into(),
        },
    ));
    let out = plan(&character(1, false, 0), &wanted, &facts);
    assert!(blocked(&out, "Get the class Archer").contains("can't be done"));
}

#[test]
fn the_players_order_wins_except_over_a_need() {
    let mut facts = facts();
    facts.times.push((Target::Gold { amount: 500 }, 90));
    let mut wanted = goals(&[
        class_goal("Archer"),
        GoalKind::Story { slot: 30 },
        class_goal("Mage"),
        GoalKind::Gold { amount: 500 },
    ]);
    wanted.options.rank_classes = false;
    let planned = plan(&character(50, false, 0), &wanted, &facts);
    assert_eq!(
        titles(&planned)[0],
        "Hold 500 gold",
        "the known time saving goes first"
    );
    assert_eq!(
        planned.steps[0].why,
        ["Doing it now saves about 90 minutes on the rest"]
    );
    assert!(step(&planned, "Finish the story up to Quest 3").why[0].contains("is not known"));
    assert!(wanted.move_to(1, 0));
    let own = plan(&character(50, false, 0), &wanted, &facts);
    let order: Vec<&str> = own
        .steps
        .iter()
        .filter(|s| s.wanted)
        .map(|s| s.title.as_str())
        .collect();
    assert_eq!(
        order,
        [
            "Finish the story up to Quest 3",
            "Get the class Mage",
            "Get the class Archer",
            "Hold 500 gold"
        ]
    );
    assert_eq!(own.steps[0].why, ["Your own order"]);
    assert_eq!(
        step(&own, "Get the class Mage").why,
        ["Moved ahead of your own order, because this needs it first: Get the class Archer"]
    );
    wanted.use_planned_order();
    assert_eq!(
        titles(&plan(&character(50, false, 0), &wanted, &facts))[0],
        "Hold 500 gold"
    );
}

#[test]
fn limits_block_with_the_reason() {
    let mage = Target::Class {
        name: "Mage".into(),
    };
    let run = |limits: Limits, options: &dyn Fn(&mut Goals), acs: Reading<i64>| {
        let mut facts = facts();
        facts.limits.push((mage.clone(), limits));
        let mut wanted = goals(&[class_goal("Mage")]);
        options(&mut wanted);
        let mut who = character(50, false, 0);
        who.acs = acs;
        plan(&who, &wanted, &facts)
    };
    let title = "Get the class Mage";
    let price = Limits {
        ac_price: Some(2000),
        ..Limits::default()
    };
    let none = |_: &mut Goals| {};
    let high = |g: &mut Goals| g.options.ac_limit = 2000;
    let out = run(price.clone(), &none, Reading::Known(9000));
    assert_eq!(
        blocked(&out, title),
        "it costs 2,000 ACs and your limit is 0"
    );
    assert_eq!(
        blocked(&run(price.clone(), &high, Reading::Known(5)), title),
        "it costs 2,000 ACs and you have 5"
    );
    assert_eq!(
        step(&run(price.clone(), &high, Reading::Known(2000)), title).state,
        State::Ready
    );
    assert!(unsure(&run(price, &high, Reading::unknown("x")), title).contains("not known"));
    let late = Limits {
        in_season: Some(false),
        needs_group: Some(true),
        ..Limits::default()
    };
    assert_eq!(
        blocked(&run(late, &none, Reading::Known(0)), title),
        "it is out of season; it needs a group"
    );
    let legion = Limits {
        choice: Some(BigChoice::JoinLegion),
        ..Limits::default()
    };
    assert!(
        blocked(&run(legion.clone(), &none, Reading::Known(0)), title).ends_with("join the Legion")
    );
    let joins = |g: &mut Goals| {
        g.options.choices.insert(BigChoice::JoinLegion);
    };
    assert_eq!(
        step(&run(legion, &joins, Reading::Known(0)), title).state,
        State::Ready
    );
    let much = goals(&[GoalKind::Gold {
        amount: 100_000_001,
    }]);
    let out = plan(&character(1, false, 0), &much, &facts());
    assert_eq!(
        blocked(&out, "Hold 100,000,001 gold"),
        "a character can hold 100,000,000 gold at most"
    );
}

#[test]
fn the_same_input_gives_the_same_plan() {
    let run = || plan(&character(20, false, 0), &everything(), &facts());
    assert_eq!(run(), run());
}

// ---- Goals ----

#[test]
fn goals_can_be_added_moved_paused_and_removed() {
    let defaults = Goals::default().options;
    assert!(
        defaults.ac_limit == 0
            && defaults.rank_classes
            && defaults.use_boosts.is_none()
            && defaults.choices.is_empty()
    );
    let mut list = goals(&[class_goal("Mage"), GoalKind::Level { level: 60 }]);
    assert!(
        list.add(class_goal("mage")).is_err(),
        "the same goal is not added twice"
    );
    assert!(list.add(class_goal("  ")).is_err());
    assert!(!list.move_to(0, 2) && !list.pause(2, true) && list.remove(2).is_none());
    assert!(!list.own_order());
    assert!(list.pause(0, true));
    assert_eq!(
        titles(&plan(&character(1, false, 0), &list, &facts())),
        ["Reach level 60"]
    );
    assert!(list.move_to(1, 0) && list.own_order());
    assert_eq!(list.remove(0).unwrap().kind, GoalKind::Level { level: 60 });
    assert_eq!(list.list().len(), 1);
}

const LOGIN: &str = "SecretLoginName";

fn folder(tag: &str) -> (PathBuf, AccountKey) {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bq-aio-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = SpendBook::open(&dir, Arc::new(SystemClock))
        .account_key(LOGIN)
        .unwrap();
    (dir, key)
}

#[test]
fn goals_save_and_load_without_the_login_name() {
    let (dir, key) = folder("save");
    let mut book = GoalBook::open(&dir, &key, "a");
    assert!(book.goals == Goals::default() && book.note.is_none() && !book.path().exists());
    book.goals = everything();
    book.goals.move_to(0, 3);
    book.goals.pause(1, true);
    book.goals.options.ac_limit = 500;
    book.goals.options.use_boosts = Some(false);
    book.goals.options.choices.insert(BigChoice::JoinLegion);
    book.save().unwrap();
    let again = GoalBook::open(&dir, &key, "a");
    assert!(again.goals == book.goals && again.note.is_none());
    let text = std::fs::read_to_string(book.path()).unwrap().to_lowercase();
    assert!(text.contains("\"version\": 1"));
    let login = LOGIN.to_lowercase();
    assert!(!text.contains(&login) && !text.contains("password"));
    assert!(
        !book
            .path()
            .to_string_lossy()
            .to_lowercase()
            .contains(&login)
    );
    let other = SpendBook::open(&dir, Arc::new(SystemClock))
        .account_key("someone else")
        .unwrap();
    assert!(
        GoalBook::open(&dir, &other, "a").goals.list().is_empty(),
        "goals belong to one character"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_old_or_damaged_file_is_kept_as_a_copy() {
    let good =
        r#"{"format":"beastquest-aio-goals","version":1,"list":[{"goal":"level","level":5}]}"#;
    let cases = [
        good.replace(":1,", ":0,"),
        good[..40].to_string(),
        good.replace("aio-goals", "other"),
        good.replace("\"level\":5", "\"level\":\"x\""),
        good.replace("\"goal\":\"level\"", "\"goal\":\"fly\""),
    ];
    for text in cases {
        let (dir, key) = folder("bad");
        let path = GoalBook::open(&dir, &key, "a").path().to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
        let mut book = GoalBook::open(&dir, &key, "20261223-1200");
        assert!(book.goals.list().is_empty() && !book.read_only, "{text}");
        assert!(
            book.note
                .as_ref()
                .unwrap()
                .contains(".bad-20261223-1200-1.json"),
            "{text}"
        );
        book.goals = goals(&[GoalKind::MaxGold]);
        book.save().unwrap();
        let copies: Vec<PathBuf> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|p| p.to_string_lossy().contains(".bad-"))
            .collect();
        assert_eq!(copies.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&copies[0]).unwrap(),
            text,
            "the copy is the old file"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// 1.2.2 listed slot 0 as a story, so a goals file may hold one. It still loads with every other
/// goal, and only a new slot 0 goal is refused.
#[test]
fn a_saved_slot_0_story_goal_does_not_set_the_goals_aside() {
    let (dir, key) = folder("slot0");
    let path = GoalBook::open(&dir, &key, "a").path().to_path_buf();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = r#"{"format":"beastquest-aio-goals","version":1,"list":[{"goal":"level","level":5},{"goal":"story","slot":0}]}"#;
    std::fs::write(&path, text).unwrap();
    let book = GoalBook::open(&dir, &key, "a");
    assert_eq!(book.goals.list().len(), 2, "{:?}", book.note);
    assert!(book.note.is_none() && !book.read_only);
    book.save().unwrap();
    assert!(Goals::default().add(GoalKind::Story { slot: 0 }).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_newer_file_is_read_but_never_changed() {
    let (dir, key) = folder("new");
    let path = GoalBook::open(&dir, &key, "a").path().to_path_buf();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = r#"{"format":"beastquest-aio-goals","version":2,"list":[{"goal":"level","level":5}],"new":1}"#;
    std::fs::write(&path, text).unwrap();
    let book = GoalBook::open(&dir, &key, "a");
    assert_eq!(book.goals.list().len(), 1);
    assert!(book.read_only && book.save().is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let _ = std::fs::remove_dir_all(dir);
}

/// Run by hand with `BQ_DATA` set to the Data folder: how long a scan and a plan take.
#[test]
#[ignore = "needs the real CSV files"]
fn timing_on_the_real_files() {
    let facts = CsvFacts::load(std::path::Path::new(&std::env::var("BQ_DATA").unwrap())).unwrap();
    let state = state(player());
    let time = |what: &str, run: &mut dyn FnMut()| {
        let start = std::time::Instant::now();
        run();
        println!("{what}: {:?}", start.elapsed());
    };
    let mut who = None;
    time("scan", &mut || who = Some(read(&state, FakeGame::new())));
    let (who, calls) = who.unwrap();
    println!("reads inside the client: {}", calls.len());
    let once = facts.quests().iter().filter(|q| q.once);
    time("every one-time quest", &mut || {
        let known = once
            .clone()
            .filter(|q| who.story_step_done(q.slot, q.value).known().is_some())
            .count();
        println!("{known} of {} have a known answer", once.clone().count());
    });
    let mut wanted = goals(&[
        GoalKind::MaxGold,
        GoalKind::AllReputations,
        GoalKind::AllStories,
        GoalKind::Level { level: 100 },
    ]);
    wanted
        .add(GoalKind::Classes {
            names: facts.classes().iter().map(|c| c.name.clone()).collect(),
        })
        .unwrap();
    time("plan", &mut || {
        println!("{} steps", plan(&who, &wanted, &facts).steps.len())
    });
}

// ---- Ways to get a class ----

fn way(how: &str) -> Way {
    Way {
        how: how.into(),
        ac_price: Some(0),
        member: Some(false),
        seasonal: Some(false),
        ..Way::default()
    }
}

/// The plan for a class only the ways know about.
fn plan_ways(scan: &Scan, ways: Vec<Way>, month: u32) -> Plan {
    let mut facts = facts();
    facts.classes.push(ClassFact {
        name: "Bard".into(),
        member: None,
        ..ClassFact::default()
    });
    facts.ways.insert("Bard".into(), ways);
    facts.month = month;
    let mut goals = goals(&[class_goal("Bard")]);
    goals.options.ac_limit = 1_000_000;
    plan(scan, &goals, &facts)
}

fn picked(plan: &Plan) -> String {
    step(plan, "Get the class Bard")
        .why
        .iter()
        .find(|w| w.starts_with("Picked: "))
        .unwrap_or_else(|| panic!("nothing picked in {:?}", plan.steps))
        .clone()
}

fn rich(member: bool) -> Scan {
    let mut scan = character(50, member, 0);
    scan.acs = Reading::Known(5000);
    scan
}

#[test]
fn a_way_without_acs_comes_first() {
    let paid = Way {
        ac_price: Some(500),
        ..way("buy it at A")
    };
    let out = plan_ways(&rich(false), vec![paid.clone(), way("a drop at B")], 1);
    assert_eq!(
        picked(&out),
        "Picked: a drop at B, because it costs no ACs"
    );
    assert_eq!(step(&out, "Get the class Bard").state, State::Ready);
    // It is still the pick when it needs more first.
    let long = Way {
        needs: vec![Target::Level { level: 60 }],
        ..way("a drop at B")
    };
    let out = plan_ways(&rich(false), vec![paid, long], 1);
    assert!(picked(&out).contains("a drop at B"));
    assert!(place(&out, "Reach level 60") < place(&out, "Get the class Bard"));
}

#[test]
fn members_and_others_get_the_way_open_to_them() {
    let ways = || {
        vec![
            Way {
                member: Some(true),
                ..way("a drop at Members Hall")
            },
            Way {
                ac_price: Some(500),
                ..way("buy it at A")
            },
        ]
    };
    assert!(picked(&plan_ways(&rich(true), ways(), 1)).contains("Members Hall"));
    assert_eq!(
        picked(&plan_ways(&rich(false), ways(), 1)),
        "Picked: buy it at A, the only one of 2 ways this character can do now"
    );
}

#[test]
fn the_pick_brings_only_its_own_needs() {
    let ranked = Way {
        needs: vec![Target::Reputation { id: 4, rank: 5 }],
        ..way("buy it at A")
    };
    let out = plan_ways(&rich(false), vec![ranked.clone(), way("a drop at B")], 1);
    assert_eq!(
        picked(&out),
        "Picked: a drop at B, because it needs the fewest things first"
    );
    assert_eq!(out.steps.len(), 2, "{:?}", titles(&out));
    let out = plan_ways(&rich(false), vec![ranked], 1);
    assert!(out.steps.len() > 2, "{:?}", titles(&out));
    assert!(picked(&out).ends_with("the only way known"));
}

#[test]
fn a_named_month_opens_and_closes_a_way() {
    let ways = || {
        vec![Way {
            seasonal: Some(true),
            months: vec![6, 7],
            ..way("buy it at Hub")
        }]
    };
    let shut = plan_ways(&rich(false), ways(), 12);
    assert_eq!(blocked(&shut, "Get the class Bard"), "only in June and July");
    let open = plan_ways(&rich(false), ways(), 7);
    assert_eq!(step(&open, "Get the class Bard").state, State::Ready);
}

#[test]
fn what_no_page_says_stays_not_known() {
    let season = Way {
        seasonal: Some(true),
        event: Some("Frostval".into()),
        ..way("buy it at Hub")
    };
    let out = plan_ways(&rich(false), vec![season], 1);
    assert!(unsure(&out, "Get the class Bard").contains("seasonal (Frostval)"));
    let nothing = Way {
        ac_price: None,
        ..way("buy it at Hub")
    };
    let out = plan_ways(&rich(false), vec![nothing], 1);
    assert_eq!(unsure(&out, "Get the class Bard"), "its price is not known");
    assert!(
        step(&out, "Get the class Bard")
            .not_known
            .contains(&"whether it is members only")
    );
    let gone = Way {
        rare: true,
        ..way("buy it at Hub")
    };
    let out = plan_ways(&rich(false), vec![gone], 1);
    assert!(blocked(&out, "Get the class Bard").contains("no longer offered"));
}

#[test]
fn a_wiki_quest_way_with_no_quest_number_is_never_ready() {
    let quest = Way {
        kind: "quest".into(),
        by_quest: true,
        ..way("a quest at Hall")
    };
    let out = plan_ways(&rich(false), vec![quest], 1);
    assert!(unsure(&out, "Get the class Bard").contains("can't be run"));
}

/// Mage's quest with the wiki rows given: a rare and a live one, as for Dark Caster.
fn plan_quest_rows(scan: &Scan, rows: Vec<Way>) -> Plan {
    let mut facts = facts();
    facts.ways.insert("Mage".into(), rows);
    plan(scan, &goals(&[class_goal("Mage")]), &facts)
}

#[test]
fn one_rare_or_members_quest_row_does_not_close_a_live_class_quest() {
    let row = |how: &str| Way { kind: "quest".into(), by_quest: true, ..way(how) };
    let gone = Way { rare: true, member: Some(true), ..row("a quest at Dage's House") };
    let legion = Way { choice: Some(BigChoice::JoinLegion), ..row("a quest at Legion Camp") };
    let live = row("a quest at Shadowfall");
    let out = plan_quest_rows(&rich(false), vec![gone.clone(), legion.clone(), live]);
    assert_eq!(step(&out, "Get the class Mage").state, State::Ready);
    let out = plan_quest_rows(&rich(false), vec![gone.clone(), Way { rare: true, ..legion }]);
    let why = blocked(&out, "Get the class Mage");
    assert!(why.contains("no longer offered") && !why.contains("members only"), "{why}");
    let out = plan_quest_rows(&rich(false), vec![gone]);
    assert!(blocked(&out, "Get the class Mage").contains("members only"));
}

#[test]
fn a_known_free_account_is_blocked_from_a_members_only_class_quest() {
    let mut facts = facts();
    facts.quests.push(QuestFact {
        id: 40,
        name: "Quest 40".into(),
        level: 1,
        member: true,
        slot: -1,
        ..QuestFact::default()
    });
    facts.classes.push(ClassFact {
        name: "Rogue".into(),
        member: Some(false),
        quests: vec![40],
        ..ClassFact::default()
    });
    let wanted = goals(&[class_goal("Rogue")]);
    let free = plan(&character(50, false, 1), &wanted, &facts);
    assert!(blocked(&free, "Get the class Rogue").contains("the only quest known for it is members only"));
    let mut who = character(50, false, 1);
    who.member = Reading::unknown("x");
    assert!(unsure(&plan(&who, &wanted, &facts), "Get the class Rogue").contains("is not known"));
    assert_eq!(step(&plan(&character(50, true, 1), &wanted, &facts), "Get the class Rogue").state, State::Ready);
}

#[test]
fn slot_0_is_no_story() {
    let quests = format!("{QUESTS}1,Zero,false,1,true,0,1,,0,0,0,,\n2,One,false,1,true,5,1,,0,0,0,,\n");
    let facts = CsvFacts::from_text(&quests, ITEMS).unwrap();
    assert_eq!(facts.stories().keys().copied().collect::<Vec<_>>(), [5]);
    assert!(Goals::default().add(GoalKind::Story { slot: 0 }).is_err());
}

#[test]
fn every_class_the_wiki_lists_can_be_planned_quickly() {
    let facts = WikiFacts::new(CsvFacts::default()).unwrap();
    let names: Vec<String> = facts.classes().iter().map(|c| c.name.clone()).collect();
    let count = names.len();
    let started = std::time::Instant::now();
    let out = plan(&rich(false), &goals(&[GoalKind::Classes { names }]), &facts);
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    let classes = out
        .steps
        .iter()
        .filter(|s| matches!(s.target, Target::Class { .. }))
        .count();
    assert_eq!(classes, count);
}

#[test]
fn a_leveling_step_names_the_goal_it_is_for() {
    use super::plan::leveling_title;
    let named = "Finish Alina's Quests: Hard Water up to Stop! Potion Time.";
    assert_eq!(leveling_title(20, named), "Reach level 20 first, for Alina's Quests: Hard Water");
    assert_eq!(leveling_title(20, "Finish the story up to Stone Will"), "Reach level 20 first, for Stone Will");
    assert_eq!(leveling_title(20, "Reach rank 5 with Sandsea"), "Reach level 20 first, for rank 5 with Sandsea");
}

pub(super) fn story_scan(slot: usize, step: u32) -> Scan {
    stories_of(FakeGame::with_steps(&[(slot, char::from_digit(step, 10).unwrap())]))
}
