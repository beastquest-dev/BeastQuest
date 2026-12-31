//! The whole loop against a made-up game with its own clock.

use std::cell::RefCell;
use std::time::Duration;

use super::facts::Time;
use super::gear::{Oops, Order, Worn, tests as wear};
use super::plan::{Plan, State, Step, Target};
use super::run::{
    AioSnapshot, AioState, Me, NOT_ENHANCED, NOT_YET, NotStarted, PauseCause, Player, RunNow, Standing,
    StoryNow, Unit, World,
};
use super::spots::{Spot, SpotBook};
use super::strength::{Memory, Monster, Room};
use super::scan::Scan;
use super::stories::{ScriptStart, StoryWay};
use super::times::{Counted, TimeBook};
use super::{Reading, rank_of_points};
use crate::engine::enhance::Slot;
use crate::engine::run_record::RunOutcome;
use crate::game::state::ShopItem;
use crate::script_library::chain::{ChainStep, FarmSection, QuestChain};
use crate::script_library::templates::TemplateResult;

const BOOK: &str = r#"{"version":1,"spots":[
  {"id":"low","map":"low","room":"r1","pad":"Left","monsters":["*"],"monster_levels":[5],"quest":null,
   "min_level":1,"max_level":10,"members":false,
   "measured":{"xp_per_min":600,"gold_per_min":300,"level":8,"with":"Any","minutes":5}},
  {"id":"low-b","map":"lowb","room":"r1","pad":"Left","monsters":["*"],"monster_levels":[5],"quest":null,
   "min_level":1,"max_level":10,"members":false,
   "measured":{"xp_per_min":400,"gold_per_min":200,"level":8,"with":"Any","minutes":5}},
  {"id":"low-c","map":"lowc","room":"r1","pad":"Left","monsters":["*"],"monster_levels":[5],"quest":null,
   "min_level":1,"max_level":10,"members":false,"measured":null},
  {"id":"high","map":"high","room":"r1","pad":"Left","monsters":["*"],"monster_levels":[12],"quest":null,
   "min_level":11,"max_level":20,"members":false,
   "measured":{"xp_per_min":900,"gold_per_min":500,"level":12,"with":"Any","minutes":5}}
]}"#;

const XP_PER_LEVEL: i64 = 6000;

/// A reputation farm: open from a rank on, and the points each turn-in pays.
#[derive(Clone, Copy)]
struct Farm {
    name: &'static str,
    from_rank: u32,
    points: i64,
    /// How long one turn-in takes.
    secs: u64,
    kills: u32,
    /// The chain says how many points a turn-in gives, as the shipped ones do.
    told: bool,
}

const SECS_PER_TURN_IN: u64 = 10;

#[derive(Default)]
struct Rep {
    points: i64,
    /// The game shows the rank but not the points.
    hidden: bool,
    /// The game lists other reputations, but never this one.
    no_row: bool,
    farms: Vec<Farm>,
    no_farm: Option<String>,
    /// Quests are never finished.
    no_turn_ins: bool,
}

/// A story of the made-up game. A script turns in one of its quests every ten seconds.
#[derive(Clone, Default)]
struct Tale {
    slot: i32,
    step: i32,
    last: i32,
    /// The game doesn't show where the story stands.
    unread: bool,
    chain: bool,
    scripts: Vec<&'static str>,
    skip: Option<&'static str>,
}

/// What a script of the made-up game does.
#[derive(Clone, Default)]
struct Script {
    file: &'static str,
    /// The stories it plays, all at the same time.
    plays: Vec<i32>,
    /// It ends by itself after so many seconds.
    ends_after: Option<u64>,
    /// It turns quests in, but no story moves.
    idle: bool,
    refused: Option<NotStarted>,
}

#[derive(Default)]
struct Tales {
    library: Option<Box<dyn Fn(i32) -> StoryWay>>,
    tales: Vec<Tale>,
    scripts: Vec<Script>,
    turn_ins: u64,
    /// Scripts run but never turn anything in.
    quiet: bool,
}

#[derive(Default)]
struct Classes {
    state: super::run::class::StateNow,
    chains: Vec<QuestChain>,
    actions: Vec<String>,
    fail: usize,
    stalled: bool,
    restores: usize,
    /// ACs each class run sent, as the ledger says. `None`: not known.
    acs_spent: Option<u64>,
    /// The outfit can't be put back yet.
    restore_fails: bool,
}

struct Game {
    classes: Option<Classes>,
    clock: Duration,
    me: Option<Me>,
    steps: Vec<(Target, State)>,
    /// XP and gold a second at a spot; nothing listed pays nothing.
    pays: Vec<(&'static str, i64, i64)>,
    deaths_every: Option<u64>,
    /// A kill worth one XP, halfway between the deaths when both have the same number.
    kills_every: Option<u64>,
    /// A place that kills every 20 seconds and gives nothing below this level.
    deadly: Option<(&'static str, u32)>,
    at: Option<String>,
    run_secs: u64,
    ended: Option<(RunOutcome, String, bool)>,
    paused: bool,
    rep: Rep,
    book: Tales,
    /// The monsters of each farm's map, which arrive `arrive_after` seconds into a run.
    monsters: Vec<(&'static str, Monster)>,
    arrive_after: u64,
    memory: Memory,
    stop: Option<String>,
    refuse: Option<String>,
    starts: Vec<String>,
    /// Each farm that ended and how long that run took.
    left: Vec<(String, u64)>,
    took: Vec<(Counted, i64, Duration)>,
    shown: Vec<AioSnapshot>,
    worn: Option<Worn>,
    /// From this much worn gear on, the deadly place kills nobody.
    gear_beats: Option<i32>,
    shop: Result<Vec<ShopItem>, String>,
    /// The shop answers a purchase with this, when it goes wrong.
    oops: Option<Oops>,
    /// Enhancements may be bought until there are this many.
    may_buy: usize,
    /// Someone presses Stop while the shop opens.
    stop_at_shop: bool,
    /// Each shop opened, with the character's level.
    trips: Vec<(i32, u32)>,
    bought: Vec<Order>,
    notes: Vec<String>,
}

type Event = Box<dyn Fn(&mut Game)>;

/// `events` happen at their second, once each.
struct Fake {
    game: RefCell<Game>,
    events: RefCell<Vec<(u64, Event)>>,
}

fn hero(level: u32) -> Me {
    Me { login: "hero".into(), level, member: false, xp: 0, xp_needed: Some(XP_PER_LEVEL), gold: 0 }
}

fn fake(level: u32, steps: &[Target], pays: &[(&'static str, i64, i64)]) -> Fake {
    Fake {
        game: RefCell::new(Game {
            classes: None,
            clock: Duration::ZERO,
            me: Some(hero(level)),
            steps: steps.iter().map(|t| (t.clone(), State::Ready)).collect(),
            pays: pays.to_vec(),
            deaths_every: None,
            kills_every: None,
            deadly: None,
            at: None,
            run_secs: 0,
            ended: None,
            paused: false,
            rep: Rep::default(),
            book: Tales::default(),
            monsters: Vec::new(),
            arrive_after: 2,
            memory: Memory::default(),
            stop: None,
            refuse: None,
            starts: Vec::new(),
            left: Vec::new(),
            took: Vec::new(),
            shown: Vec::new(),
            worn: None,
            gear_beats: None,
            shop: Err("it did not open".into()),
            oops: None,
            may_buy: usize::MAX,
            stop_at_shop: false,
            trips: Vec::new(),
            bought: Vec::new(),
            notes: Vec::new(),
        }),
        events: RefCell::new(Vec::new()),
    }
}

impl Fake {
    fn at(self, second: u64, event: impl Fn(&mut Game) + 'static) -> Self {
        self.events.borrow_mut().push((second, Box::new(event)));
        self
    }

    fn with(self, change: impl Fn(&mut Game)) -> Self {
        change(&mut self.game.borrow_mut());
        self
    }

    fn play(self) -> Game {
        let book = SpotBook::parse(BOOK).unwrap();
        let login = self.game.borrow().me.as_ref().map_or("hero".into(), |me| me.login.clone());
        Player::new(&self, &book, login).play();
        let game = self.game.into_inner();
        assert_eq!(game.at, None, "a run was left going");
        assert!(!game.last().active);
        game
    }
}

impl Game {
    fn kills_here(&self) -> bool {
        let level = self.me.as_ref().map_or(0, |me| me.level);
        let geared = self.gear_beats.zip(self.worn.as_ref()).is_some_and(|(enough, worn)| worn.gear() >= enough);
        !geared && self.deadly.is_some_and(|(place, until)| self.at.as_deref() == Some(place) && level < until)
    }

    fn last(&self) -> &AioSnapshot {
        self.shown.last().unwrap()
    }

    fn end_run(&mut self, outcome: RunOutcome, reason: &str, step_failed: bool) {
        if let Some(at) = self.at.take() {
            self.left.push((at, self.run_secs));
            self.ended = Some((outcome, reason.into(), step_failed));
        }
    }

    fn farm(&self) -> Option<&Farm> {
        self.rep.farms.iter().find(|f| Some(f.name) == self.at.as_deref())
    }

    fn passes(&self) -> u64 {
        self.farm().filter(|_| !self.rep.no_turn_ins).map_or(0, |farm| self.run_secs / farm.secs)
    }

    /// A slow quest still goes from line to line.
    fn line(&self) -> Option<usize> {
        self.farm().filter(|farm| farm.secs > 60).map(|_| usize::from(self.run_secs / 60 % 2 == 1))
    }

    fn second(&mut self) {
        self.clock += Duration::from_secs(1);
        let Some(at) = &self.at else { return };
        self.run_secs += 1;
        if self.kills_here() {
            return;
        }
        let Some(me) = &mut self.me else { return };
        if self.paused {
            return;
        }
        if let Some(c) = &mut self.classes && !c.stalled && self.run_secs >= 5 {
            if c.fail > 0 {
                c.fail -= 1;
                self.end_run(RunOutcome::Error, "Shop did not open", true);
            } else {
                c.state.rank = Some(if at.contains("rank ") { 10 } else { 1 });
                self.end_run(RunOutcome::Finished, "Finished", false);
            }
            return;
        }
        if let Some(script) = self.book.scripts.iter().find(|s| s.file == at) {
            if self.run_secs.is_multiple_of(SECS_PER_TURN_IN) && !self.book.quiet {
                self.book.turn_ins += 1;
                for tale in self.book.tales.iter_mut().filter(|t| script.plays.contains(&t.slot)) {
                    if !script.idle && tale.step < tale.last {
                        tale.step += 1;
                    }
                }
            }
            if script.ends_after.is_some_and(|secs| self.run_secs >= secs) {
                self.end_run(RunOutcome::Finished, "The script ended.", false);
                return;
            }
        }
        if let Some(farm) = self.rep.farms.iter().find(|f| f.name == at)
            && self.run_secs.is_multiple_of(farm.secs)
            && !self.rep.no_turn_ins
        {
            self.rep.points += farm.points;
        }
        if self.kills_every.is_some_and(|every| self.run_secs % every == every / 2) {
            me.xp += 1;
        }
        if let Some((_, xp, gold)) = self.pays.iter().find(|p| p.0 == at) {
            me.xp += xp;
            me.gold += gold;
            if me.xp >= XP_PER_LEVEL {
                me.xp -= XP_PER_LEVEL;
                me.level += 1;
            }
        }
    }
}

fn title(target: &Target) -> String {
    match target {
        Target::Level { level } => format!("Reach level {level}"),
        Target::Gold { amount } => format!("Collect {amount} gold"),
        Target::Reputation { rank, .. } => format!("Reach rank {rank}"),
        other => format!("{other:?}"),
    }
}

const REP: i32 = 7;

fn chain(name: &str) -> QuestChain {
    let mut line = ChainStep::new(100, "somewhere");
    line.monsters = vec!["*".into()];
    line.map = name.into();
    let mut chain = QuestChain::new(&format!("AIO Beast: {name}"));
    chain.farm = Some(FarmSection { steps: vec![line], passes: 0 });
    chain
}

fn farm_chain(farm: &Farm) -> QuestChain {
    let mut chain = chain(farm.name);
    if farm.told {
        chain.description = format!("{} Test points for each turn-in.", farm.points);
        chain.farm.as_mut().unwrap().steps[0].count = farm.kills;
    }
    chain
}

impl Fake {
    fn start_named(&self, name: &str) -> Result<(), String> {
        let mut game = self.game.borrow_mut();
        assert_eq!(game.at, None, "two runs at once");
        if let Some(why) = &game.refuse {
            return Err(why.clone());
        }
        game.at = Some(name.into());
        game.starts.push(name.into());
        game.run_secs = 0;
        game.ended = None;
        Ok(())
    }
}

impl World for Fake {
    fn sight(&self, _login: &str, with: &mut dyn FnMut(Option<&Room>, &mut Memory) -> bool) {
        let mut game = self.game.borrow_mut();
        // The character always stands somewhere; the monsters of a map take a moment to arrive.
        let at = game.at.clone().unwrap_or_default();
        // A story's own chain is named for the story; its one line is in the map "made".
        let at = if at.starts_with("Story ") { "made".into() } else { at };
        let here = game.run_secs >= game.arrive_after;
        let monsters: Vec<Monster> = game.monsters.iter().filter(|m| here && m.0 == at).map(|m| m.1.clone()).collect();
        let target = monsters.first().map_or(0, |m| m.id);
        let room = Room { monsters, map: at, max_hp: 2000, target };
        with(Some(&room), &mut game.memory);
    }

    fn now(&self) -> Duration {
        self.game.borrow().clock
    }

    fn rest(&self, time: Duration) {
        let mut game = self.game.borrow_mut();
        for _ in 0..time.as_secs().max(1) {
            game.second();
            let now = game.clock.as_secs();
            assert!(now < 100_000, "the loop never ends: {:?}", game.last());
            self.events.borrow_mut().retain(|(at, event)| {
                if *at <= now {
                    event(&mut game);
                }
                *at > now
            });
        }
    }

    fn me(&self) -> Option<Me> {
        self.game.borrow().me.clone()
    }

    fn look(&self) -> Option<Result<Plan, String>> {
        let game = self.game.borrow();
        let me = game.me.as_ref()?;
        let mut plan = Plan::default();
        for (target, state) in &game.steps {
            let done = match target {
                Target::Level { level } => me.level >= *level,
                Target::Gold { amount } => me.gold >= *amount,
                Target::Reputation { rank, .. } => rank_of_points(game.rep.points) >= *rank,
                Target::Story { slot, step } => {
                    game.book.tales.iter().any(|t| t.slot == *slot && !t.unread && t.step >= *step)
                }
                Target::Class { .. } => game.classes.as_ref().is_some_and(|c| c.state.rank.is_some()),
                Target::ClassRank { .. } => game.classes.as_ref().is_some_and(|c| c.state.rank == Some(10)),
            };
            if done {
                plan.done.push(title(target));
            } else {
                plan.steps.push(Step {
                    sources: Vec::new(),
                    target: target.clone(),
                    title: title(target),
                    wanted: true,
                    state: state.clone(),
                    why: vec!["You asked for it".into()],
                    time: Time::default(),
                    not_known: Vec::new(),
                });
            }
        }
        let mut scan = Scan::nothing("made up");
        scan.gold = Reading::Known(me.gold);
        if !game.rep.hidden {
            scan.reputation_points.insert(REP, game.rep.points);
        }
        TimeBook::of_login(&me.login).unwrap().fill(&mut plan, &scan);
        Some(Ok(plan))
    }

    fn standing(&self, reputation: i32) -> Option<Standing> {
        assert_eq!(reputation, REP);
        let game = self.game.borrow();
        game.me.as_ref()?;
        if game.rep.no_row {
            return Standing::read(&[serde_json::json!({"FactionID": REP + 1, "iRank": 4})], REP);
        }
        let points = game.rep.points;
        Some(Standing { rank: rank_of_points(points), points: (!game.rep.hidden).then_some(points) })
    }

    fn chains(&self, target: &Target) -> Option<Result<Vec<QuestChain>, String>> {
        assert!(matches!(target, Target::Reputation { id: REP, .. }));
        let game = self.game.borrow();
        if let Some(why) = &game.rep.no_farm {
            return Some(Err(why.clone()));
        }
        let rank = rank_of_points(game.rep.points);
        Some(Ok(game.rep.farms.iter().filter(|f| f.from_rank <= rank).map(farm_chain).collect()))
    }

    fn class_state(&self, _: &str) -> Result<super::run::class::StateNow, String> {
        self.game.borrow().classes.as_ref().map(|c| c.state.clone()).ok_or(NOT_YET.into())
    }

    fn class_routes(&self, _: &Step, _: &super::run::class::StateNow) -> Result<Vec<QuestChain>, String> {
        Ok(self.game.borrow().classes.as_ref().unwrap().chains.clone())
    }

    fn start_class(&self, chain: &QuestChain, ac: u64) -> Result<(), String> {
        use crate::engine::chain_act::ChainAction;
        self.start_chain(chain)?;
        let compiled = chain.compile().unwrap();
        let mut game = self.game.borrow_mut();
        let c = game.classes.as_mut().unwrap();
        for cmd in compiled.config.commands {
            if let crate::gbot::BotCommand::KillFor { item_name, quantity, .. } = &cmd {
                let mut drop = crate::state::SimpleItem::default();
                drop.name = item_name.clone();
                drop.qty = quantity.parse().unwrap();
                c.state.bags.bag.push(drop);
            }
            if let crate::gbot::BotCommand::ChainAct { action } = cmd {
                if let ChainAction::Merge { eats, .. } = &action {
                    for part in eats {
                        assert!(c.state.bags.bag.iter().any(|i| i.name == part.item && i.qty >= part.count as i32));
                    }
                }
                if let ChainAction::Wear { item } = &action {
                    c.state.worn = vec![item.clone(), "Other blade".into()];
                }
                if let Some(m) = action.listed() && m.ac { assert_eq!(m.price, Some(ac)); }
                c.actions.push(action.describe());
            }
        }
        Ok(())
    }

    fn class_acs_spent(&self) -> Option<u64> {
        self.game.borrow().classes.as_ref().and_then(|c| c.acs_spent)
    }

    fn restore(&self, login: &str, items: &[String], _: &str) -> Result<(), String> {
        let mut g = self.game.borrow_mut();
        if g.classes.as_ref().unwrap().restore_fails {
            return Err("Your outfit is pending.".into());
        }
        assert_eq!(g.me.as_ref().unwrap().login, login);
        assert!(g.at.is_none());
        let c = g.classes.as_mut().unwrap();
        c.restores += 1;
        c.state.worn = items.to_vec();
        Ok(())
    }

    fn start_chain(&self, chain: &QuestChain) -> Result<(), String> {
        self.start_named(chain.name.strip_prefix("AIO Beast: ").unwrap())
    }

    fn story(&self, slot: i32) -> Option<StoryNow> {
        let game = self.game.borrow();
        game.me.as_ref()?;
        let tale = game.book.tales.iter().find(|t| t.slot == slot).unwrap();
        Some(StoryNow {
            name: format!("Story {slot}"),
            step: if tale.unread {
                Reading::Unknown("the game does not show it".into())
            } else {
                Reading::Known(tale.step)
            },
            done: tale.step as usize,
            total: tale.last as usize,
            turn_ins: game.book.turn_ins,
            kills: 0,
        })
    }

    fn story_way(&self, slot: i32) -> Option<StoryWay> {
        let game = self.game.borrow();
        let tale = game.book.tales.iter().find(|t| t.slot == slot).unwrap();
        if let Some(library) = &game.book.library {
            return Some(library(tale.step));
        }
        Some(if tale.unread {
            StoryWay::Nothing("the game does not show it".into())
        } else if tale.step >= tale.last {
            StoryWay::Done
        } else if tale.chain {
            StoryWay::Chain(Box::new(TemplateResult { chain: chain("made"), gaps: Vec::new() }))
        } else {
            let start = |file: &&str| ScriptStart {
                file: (*file).into(),
                covers: Vec::new(),
                skip: tale.skip.map(Into::into),
            };
            StoryWay::Scripts(tale.scripts.iter().map(start).collect())
        })
    }

    fn start_script(&self, file: &str) -> Result<(), NotStarted> {
        let game = self.game.borrow();
        let script = game.book.scripts.iter().find(|s| s.file == file).unwrap();
        if let Some(why) = script.refused.clone() {
            return Err(why);
        }
        drop(game);
        self.start_named(file).map_err(NotStarted::Stop)
    }

    fn start(&self, spot: &Spot) -> Result<(), String> {
        self.start_named(&spot.id)
    }

    fn run(&self) -> RunNow {
        let game = self.game.borrow();
        if game.at.is_some() {
            return RunNow::Going {
                deaths: game
                    .deaths_every
                    .or(game.kills_here().then_some(20))
                    .map_or(0, |every| (game.run_secs / every) as u32),
                passes: game.passes(),
                line: game.line(),
                paused: game.paused,
            };
        }
        let (outcome, reason, step_failed) =
            game.ended.clone().unwrap_or((RunOutcome::Finished, String::new(), false));
        RunNow::Ended { outcome, reason, step_failed }
    }

    fn end(&self, why: &str) {
        self.game.borrow_mut().end_run(RunOutcome::Finished, why, false);
    }

    fn took(&self, login: &str, what: Counted, gained: i64, played: Duration) {
        self.game.borrow_mut().took.push((what, gained, played));
        TimeBook::of_login(login).unwrap().add(what, gained, played).unwrap();
    }

    fn stop_asked(&self) -> Option<String> {
        self.game.borrow().stop.clone()
    }

    fn show(&self, snapshot: AioSnapshot) {
        self.game.borrow_mut().shown.push(snapshot);
    }

    fn note(&self, line: &str) {
        self.game.borrow_mut().notes.push(line.into());
    }

    fn gear(&self) -> Option<Worn> {
        self.game.borrow().worn.clone()
    }

    fn may_enhance(&self) -> bool {
        let game = self.game.borrow();
        game.bought.len() < game.may_buy
    }

    fn open_shop(&self, shop: i32, map: &str) -> Result<Vec<ShopItem>, String> {
        let mut game = self.game.borrow_mut();
        assert_eq!(game.at, None, "a trip never starts in the middle of a run");
        assert_eq!(map, "trainers");
        let level = game.me.as_ref().unwrap().level;
        game.trips.push((shop, level));
        if game.stop_at_shop {
            game.stop = Some("Stopped by you.".into());
        }
        game.shop.clone()
    }

    fn enhance(&self, order: &Order) -> Result<(), Oops> {
        let mut game = self.game.borrow_mut();
        assert_eq!(game.at, None, "nothing is bought in the middle of a run");
        game.bought.push(order.clone());
        if let Some(oops) = &game.oops {
            return Err(oops.clone());
        }
        game.me.as_mut().unwrap().gold -= order.listing.cost;
        let pieces = &mut game.worn.as_mut().unwrap().pieces;
        let piece = match order.want.slot {
            Slot::Class => &mut pieces.class,
            Slot::Weapon => &mut pieces.weapon,
            Slot::Cape => &mut pieces.cape,
            Slot::Helm => &mut pieces.helm,
        };
        piece.as_mut().unwrap().level = order.listing.level;
        Ok(())
    }
}

fn level(level: u32) -> Target {
    Target::Level { level }
}

#[test]
fn a_level_goal_is_reached_and_the_plan_finishes() {
    let game = fake(5, &[level(6)], &[("low", 10, 5)]).play();
    assert_eq!(game.last().state, AioState::Finished);
    assert_eq!(game.last().why, "Nothing is left to do.");
    assert_eq!(game.last().done, ["Reach level 6"]);
    assert_eq!(game.starts, ["low"], "the best measured spot, once");
}

#[test]
fn the_next_step_starts_from_a_fresh_scan() {
    let game = fake(5, &[level(6), Target::Gold { amount: 9000 }], &[("low", 10, 5)]).play();
    assert_eq!(game.last().state, AioState::Finished);
    assert_eq!(game.last().done.len(), 2);
    assert_eq!(game.starts, ["low", "low"]);
    let gold = game.shown.iter().rev().find_map(|s| s.step.as_ref()).unwrap();
    assert_eq!((gold.unit, gold.target), (Unit::Gold, 9000));
}

#[test]
fn a_level_up_moves_on_to_the_spot_for_the_new_level() {
    let game = fake(10, &[level(12)], &[("low", 10, 5), ("high", 15, 8)]).play();
    assert_eq!(game.starts, ["low", "high"]);
    assert_eq!(game.last().state, AioState::Finished);
}

#[test]
fn stuck_twice_is_skipped_with_the_reason_and_tried_once_more_at_the_end() {
    // Level 5 has no paying spot; gold does once its own turn comes.
    let game = fake(5, &[level(6), Target::Gold { amount: 3000 }], &[])
        .at(400, |g| g.pays = vec![("low", 0, 5)])
        .play();
    let last = game.last();
    assert_eq!(last.state, AioState::Finished);
    assert_eq!(last.done, ["Collect 3000 gold"]);
    assert_eq!(last.skipped.len(), 1);
    assert_eq!(last.skipped[0].title, "Reach level 6");
    assert!(!last.skipped[0].again);
    assert_eq!(&game.starts[..2], ["low", "low-b"], "the second try is at another spot");
    let waiting = game.shown.iter().flat_map(|s| &s.skipped).find(|k| k.again);
    let first = &waiting.expect("the second chance is shown while gold is farmed").reason;
    assert!(first.starts_with("no XP, gold or quest progress for 3 minutes"), "{first}");
    // The spot still pays gold on the second chance, which is no help to a level.
    assert!(last.skipped[0].reason.starts_with("no XP for 5 minutes"), "{}", last.skipped[0].reason);
}

#[test]
fn three_deaths_in_a_row_are_stuck_and_a_gain_between_them_is_not() {
    let dying = fake(5, &[level(6)], &[]).with(|g| g.deaths_every = Some(20)).play();
    assert!(dying.last().skipped[0].reason.starts_with("died 3 times in a row at"));
    let winning =
        fake(5, &[level(6)], &[("low", 10, 5)]).with(|g| g.deaths_every = Some(20)).play();
    assert_eq!(winning.last().done, ["Reach level 6"]);
}

#[test]
fn a_map_that_refuses_the_character_is_stuck() {
    let mut world = fake(5, &[level(6)], &[]);
    for second in 1..60 {
        world = world.at(second * 5, |g| g.end_run(RunOutcome::StallGaveUp, "Could not get to the map.", false));
    }
    let game = world.play();
    assert_eq!(game.last().state, AioState::Finished);
    assert_eq!(game.last().skipped[0].reason, "Could not get to the map.");
}

#[test]
fn stop_halfway_ends_the_run_too() {
    let game = fake(5, &[level(9)], &[("low", 10, 5)]).at(50, |g| g.stop = Some("Stopped.".into())).play();
    assert_eq!(game.last().state, AioState::Stopped);
    assert_eq!(game.last().why, "Stopped.");
    assert_eq!(game.clock.as_secs(), 50, "at the next second");
}

#[test]
fn the_bots_own_stop_ends_the_plan() {
    let game = fake(5, &[level(9)], &[("low", 10, 5)])
        .at(50, |g| g.end_run(RunOutcome::StoppedByOwner, "Stopped by you.", false))
        .play();
    assert_eq!(game.last().state, AioState::Stopped);
    assert_eq!(game.starts.len(), 1);
}

#[test]
fn a_logout_that_comes_back_goes_on_and_the_wait_is_not_stuck() {
    let game = fake(5, &[level(6)], &[("low", 10, 5)])
        .at(50, |g| g.me = None)
        .at(900, |g| g.me = Some(hero(5)))
        .play();
    assert!(game.shown.iter().any(|s| s.pause_cause == Some(PauseCause::LoggedOut) && s.active));
    assert_eq!(game.last().state, AioState::Finished);
    assert!(game.last().skipped.is_empty());
    assert_eq!(game.starts.len(), 1);
}

#[test]
fn a_logout_that_stays_and_a_server_shutdown_pause_without_blaming_the_step() {
    for (reason, cause) in [
        ("The connection was lost.", PauseCause::LoggedOut),
        ("Artix is offline.", PauseCause::ServerDown),
    ] {
        let game = fake(5, &[level(6)], &[("low", 10, 5)])
            .at(50, move |g| {
                g.me = None;
                g.end_run(RunOutcome::Disconnected, reason, false);
            })
            .play();
        assert_eq!(game.last().state, AioState::Paused);
        assert_eq!(game.last().pause_cause, Some(cause));
        assert!(game.last().skipped.is_empty(), "not counted against the step");
    }
}

#[test]
fn another_character_stops_the_plan() {
    let game = fake(5, &[level(6)], &[("low", 10, 5)])
        .at(50, |g| g.me = Some(Me { login: "other".into(), ..hero(5) }))
        .play();
    assert_eq!(game.last().state, AioState::Stopped);
    assert!(game.last().why.starts_with("Another character logged in"));
}

#[test]
fn a_pause_is_shown_and_does_not_count_as_stuck() {
    let game = fake(5, &[level(6)], &[("low", 10, 5)])
        .at(50, |g| g.paused = true)
        .at(900, |g| g.paused = false)
        .play();
    assert!(game.shown.iter().any(|s| s.pause_cause == Some(PauseCause::Player)));
    assert_eq!(game.last().done, ["Reach level 6"]);
    assert_eq!(game.starts.len(), 1);
}

#[test]
fn an_empty_plan_finishes_at_once() {
    let game = fake(5, &[], &[]).play();
    assert_eq!(game.last().state, AioState::Finished);
    assert_eq!(game.last().why, "Nothing is left to do.");
    assert!(game.starts.is_empty());
}

#[test]
fn steps_this_version_cannot_play_are_listed_never_dropped() {
    let class = Target::Class { name: "Mage".into() };
    let game = fake(5, &[class, level(6)], &[("low", 10, 5)])
        .with(|g| g.steps.push((level(50), State::Blocked(vec!["Needs a key".into()]))))
        .play();
    let last = game.last();
    assert_eq!(last.done, ["Reach level 6"]);
    let reasons: Vec<&str> = last.skipped.iter().map(|s| s.reason.as_str()).collect();
    assert_eq!(reasons, [NOT_YET, "Needs a key"]);
    assert!(last.why.contains("See Skipped for now"));
}

#[test]
fn a_refused_start_stops_with_the_gates_reason() {
    let game = fake(5, &[level(6)], &[]).with(|g| g.refuse = Some("Approve it first.".into())).play();
    assert_eq!(game.last().state, AioState::Stopped);
    assert_eq!(game.last().why, "Approve it first.");
}

#[test]
fn the_rate_is_unknown_for_two_minutes_and_then_measured() {
    let game = fake(5, &[level(6)], &[("low", 10, 5)]).play();
    let steps = || game.shown.iter().filter_map(|s| Some((s, s.step.as_ref()?)));
    assert!(steps().filter(|(_, step)| step.running_secs < 120).all(|(s, _)| {
        s.rate_per_min.is_none() && s.time_left_secs.is_none()
    }));
    let (later, step) = steps().find(|(_, step)| step.running_secs == 300).unwrap();
    assert_eq!(later.rate_per_min, Some(600));
    assert_eq!(later.time_left_secs, Some(((XP_PER_LEVEL - step.xp_now) / 10) as u64));
}

#[test]
fn a_spot_that_pays_under_half_of_the_table_is_left_for_the_next_best_once() {
    // The table says 600 a minute. Here it pays 120, and the next one 60.
    let game = fake(5, &[level(6)], &[("low", 2, 1), ("low-b", 1, 1)]).play();
    assert_eq!(game.starts, ["low", "low-b", "low"], "there, and back to the better one");
    assert_eq!(game.last().done, ["Reach level 6"]);
}

#[test]
fn an_unmeasured_spot_is_only_used_when_nothing_measured_is_left() {
    let game = fake(5, &[level(6)], &[]).play();
    assert_eq!(game.starts, ["low", "low-b", "low", "low-b"], "two tries, and two more at the end");
}

fn rank(rank: u32) -> Target {
    Target::Reputation { id: REP, rank }
}

/// A character with some points in the one reputation, and its farms, best first.
fn climb(points: i64, to: u32, farms: &[(&'static str, u32, i64)]) -> Fake {
    fake(5, &[rank(to)], &[]).with(|g| {
        g.rep.points = points;
        g.rep.farms = farms
            .iter()
            .map(|&(name, from_rank, points)| Farm { name, from_rank, points, secs: SECS_PER_TURN_IN, kills: 1, told: false })
            .collect();
    })
}

fn reasons(game: &Game) -> Vec<&str> {
    game.last().skipped.iter().map(|s| s.reason.as_str()).collect()
}

#[test]
fn a_reputation_is_farmed_until_its_rank_is_reached() {
    let game = climb(0, 2, &[("slimes", 1, 100)]).play();
    assert_eq!(game.starts, ["slimes"]);
    assert_eq!(game.last().done, ["Reach rank 2"]);
}

#[test]
fn a_new_rank_asks_again_and_takes_the_better_quest_it_opens() {
    let game = climb(0, 3, &[("dragons", 2, 300), ("slimes", 1, 100)]).play();
    assert_eq!(game.starts, ["slimes", "dragons"]);
    assert_eq!(game.last().done, ["Reach rank 3"]);
}

#[test]
fn when_the_first_farm_fails_the_second_one_is_tried() {
    let game = climb(0, 2, &[("broken", 1, 0), ("slimes", 1, 100)]).play();
    assert_eq!(game.starts, ["broken", "slimes"]);
    assert_eq!(game.last().done, ["Reach rank 2"]);
}

#[test]
fn a_step_the_chain_cannot_do_is_a_failed_try() {
    let game = climb(0, 2, &[("shut", 1, 100), ("slimes", 1, 100)])
        .at(5, |g| g.end_run(RunOutcome::StoppedByRule, "The map is locked.", true))
        .play();
    assert_eq!(game.starts, ["shut", "slimes"]);
    assert_eq!(game.last().done, ["Reach rank 2"]);
}

#[test]
fn why_there_is_no_farm_is_shown_word_for_word() {
    for why in ["every Swordhaven farm left is for members only", "the first Swordhaven farm needs level 20"] {
        let game = climb(0, 2, &[]).with(|g| g.rep.no_farm = Some(why.into())).play();
        assert!(game.starts.is_empty());
        assert_eq!(reasons(&game), [why]);
        assert!(game.last().done.is_empty());
    }
}

#[test]
fn turn_ins_that_pay_no_points_are_stuck() {
    let game = climb(0, 2, &[("slimes", 1, 0)]).play();
    assert_eq!(game.starts, ["slimes"; 4], "two tries, and two more at the end");
    assert_eq!(
        reasons(&game),
        ["quests are turned in but the reputation did not rise for 5 minutes with slimes"]
    );
}

#[test]
fn turn_ins_for_a_reputation_that_never_gets_a_row_are_stuck_after_five_minutes() {
    let game = climb(0, 2, &[("slimes", 1, 0)]).with(|g| g.rep.no_row = true).play();
    assert_eq!(
        reasons(&game),
        ["quests are turned in but the reputation did not rise for 5 minutes with slimes"]
    );
    assert_eq!(game.clock.as_secs() / 60, 20, "four tries of five minutes");
}

#[test]
fn nothing_moving_at_all_is_stuck_after_three_minutes() {
    let game = climb(0, 2, &[("slimes", 1, 100)]).with(|g| g.rep.no_turn_ins = true).play();
    assert_eq!(reasons(&game), ["no quest or reputation progress for 3 minutes with slimes"]);
    assert_eq!(game.clock.as_secs() / 60, 12, "four tries of three minutes");
}

#[test]
fn dying_three_times_in_a_row_ends_a_try() {
    let game = climb(0, 2, &[("slimes", 1, 0)]).with(|g| g.deaths_every = Some(20)).play();
    assert_eq!(reasons(&game), ["died 3 times in a row with slimes"]);
}

#[test]
fn the_card_shows_the_rank_the_points_and_a_measured_rate() {
    let game = climb(900, 3, &[("slimes", 1, 100)]).play();
    let steps = || game.shown.iter().filter_map(|s| Some((s, s.step.as_ref()?)));
    let (first, step) = steps().next().unwrap();
    assert_eq!((step.unit, step.now, step.target), (Unit::Reputation, 2, 3));
    assert_eq!((step.points_now, step.points_needed), (Some(0), Some(2700)));
    assert_eq!((first.rate_per_min, first.time_left_secs), (None, None));
    assert!(steps().filter(|(_, s)| s.running_secs < 120).all(|(s, _)| s.rate_per_min.is_none()));
    let (later, step) = steps().find(|(_, s)| s.running_secs == 200).unwrap();
    assert_eq!(step.points_now, Some(2000));
    assert_eq!((later.rate_per_min, later.time_left_secs), (Some(600), Some(70)));
}

#[test]
fn points_the_game_does_not_show_stay_unknown_but_the_rank_still_counts() {
    let game = climb(0, 2, &[("slimes", 1, 20)]).with(|g| g.rep.hidden = true).play();
    assert_eq!(game.last().done, ["Reach rank 2"]);
    assert!(game.shown.iter().all(|s| s.rate_per_min.is_none() && s.time_left_secs.is_none()));
    assert!(game.shown.iter().filter_map(|s| s.step.as_ref()).all(|s| s.points_now.is_none()));
}

#[test]
fn stop_in_the_middle_of_a_reputation_ends_within_a_second() {
    let game = climb(0, 5, &[("slimes", 1, 100)]).at(30, |g| g.stop = Some("You pressed Stop.".into())).play();
    assert!(game.clock.as_secs() <= 31, "{:?}", game.clock);
    assert_eq!(game.last().state, AioState::Stopped);
}

#[test]
fn a_time_that_was_measured_is_used_the_next_time() {
    let start = |login: &'static str| {
        climb(900, 3, &[("slimes", 1, 100)]).with(|g| g.me.as_mut().unwrap().login = login.into())
    };
    let takes = |login| start(login).look().unwrap().unwrap().steps[0].time.takes;
    assert_eq!(takes("timed"), None);
    // Stop before the rank is reached: the time played still counts.
    let game = start("timed").at(180, |g| g.stop = Some("You pressed Stop.".into())).play();
    assert_eq!(game.last().state, AioState::Stopped);
    // 100 points every ten seconds, and 2700 points to go.
    assert_eq!(takes("timed"), Some(5), "{:?}", game.took);
    // Another character has its own times.
    assert_eq!(takes("other"), None);
}

/// The live case of 20261223: level 15 sent to a level 85 boss because it paid the most.
fn dwarfhold() -> Fake {
    climb(0, 2, &[("tunnel", 1, 300), ("slimes", 1, 100)]).with(|g| {
        g.me = Some(hero(15));
        g.monsters = vec![
            ("tunnel", monster("Ultra D'wain Jonsen", 85, 422_650)),
            ("slimes", monster("Slime", 3, 300)),
        ];
    })
}

fn monster(name: &str, level: i32, hp: i32) -> Monster {
    Monster { id: 1, name: name.into(), level, hp, max_hp: hp }
}

const TOO_STRONG: &str = "Ultra D'wain Jonsen is level 85 with 422,650 HP, too strong for level 15 with 2,000 HP";

#[test]
fn a_farm_too_strong_is_left_at_once_and_the_next_one_works() {
    let game = dwarfhold().play();
    assert_eq!(game.starts, ["tunnel", "slimes"]);
    assert!(game.clock < Duration::from_secs(400), "{:?}", game.clock);
}

#[test]
fn a_farm_known_to_be_too_strong_is_not_travelled_to() {
    let game = dwarfhold()
        .with(|g| {
            let room = Room { map: "tunnel".into(), monsters: vec![g.monsters[0].1.clone()], ..Room::default() };
            g.memory.saw(&room);
        })
        .play();
    assert_eq!(game.starts, ["slimes"]);
}

#[test]
fn when_no_level_opens_a_farm_the_step_ends_with_that_and_no_leveling() {
    let game = dwarfhold().with(|g| g.monsters[1].1 = monster("Ogre", 90, 900_000)).play();
    assert_eq!(game.starts, ["tunnel", "slimes"]);
    let skipped = reasons(&game).join(" ");
    assert!(skipped.contains("too strong for level 15 with 2,000 HP. Leveling up does not change that"), "{skipped}");
    assert!(skipped.contains("Ogre") || skipped.contains(TOO_STRONG), "{skipped}");
}

#[test]
fn a_step_too_strong_is_taken_up_as_soon_as_the_levels_are_there() {
    let mut world = dwarfhold().with(|g| g.monsters.truncate(1));
    world = world.with(|g| {
        g.monsters[0].1 = monster("Ogre", 36, 60_000);
        g.rep.farms.truncate(1);
        g.steps = vec![
            (rank(2), State::Ready),
            (level(17), State::Ready),
            (Target::Gold { amount: 5000 }, State::Ready),
        ];
        g.pays = vec![("low", 1000, 5), ("high", 1000, 5)];
    });
    let game = world.play();
    let tunnel: Vec<usize> = (0..game.starts.len()).filter(|&i| game.starts[i] == "tunnel").collect();
    assert_eq!(tunnel.len(), 2, "{:?}", game.starts);
    // Right after the level goal, not only once everything else is done.
    assert_eq!(tunnel, [0, 2], "{:?}", game.starts);
}

#[test]
fn a_death_does_not_end_a_farm_that_still_brings_something_in() {
    let mut world = climb(0, 2, &[("a", 1, 0)]).with(|g| g.deaths_every = Some(100));
    world = world.with(|g| g.pays = vec![("a", 10, 5)]);
    let game = world.play();
    let skipped = reasons(&game).join(" ");
    assert!(!skipped.contains("died"), "{skipped}");
    assert!(game.clock > Duration::from_secs(20 * 60), "{:?}", game.clock);
}

#[test]
fn the_weakest_monster_of_a_line_decides() {
    let game = dwarfhold()
        .with(|g| g.monsters.push(("tunnel", monster("Jonsen Whelp", 4, 400))))
        .play();
    assert_eq!(game.starts, ["tunnel"]);
}

#[test]
fn a_farm_refused_at_fifteen_is_taken_at_forty() {
    let strong = |g: &mut Game| g.monsters[0].1 = monster("Ogre", 55, 60_000);
    assert_eq!(dwarfhold().with(strong).play().starts, ["tunnel", "slimes"]);
    let game = dwarfhold().with(strong).with(|g| g.me = Some(hero(40))).play();
    assert_eq!(game.starts, ["tunnel"]);
}

#[test]
fn monsters_that_come_late_are_still_looked_at_and_none_at_all_refuses_nothing() {
    let late = dwarfhold().with(|g| g.arrive_after = 12).play();
    assert_eq!(late.starts, ["tunnel", "slimes"]);
    let never = dwarfhold().with(|g| g.arrive_after = u64::MAX).play();
    assert_eq!(never.starts, ["tunnel"]);
}

#[test]
fn every_farm_is_tried_before_any_is_tried_again() {
    let game = climb(0, 2, &[("a", 1, 0), ("b", 1, 0), ("c", 1, 0)]).play();
    assert_eq!(game.starts[..6], ["a", "b", "c", "a", "b", "c"]);
    assert!(game.starts.len() <= 12, "{:?}", game.starts);
}

/// Live, 20261223: a farm on its first round for five minutes was dropped with "quests are turned
/// in but the reputation did not rise".
#[test]
fn the_round_under_way_is_not_a_finished_one() {
    assert_eq!([None, Some(0), Some(1), Some(2), Some(7)].map(super::run::finished_passes), [0, 0, 0, 1, 6]);
}

/// Farms whose points are known, as (name, points, kills, seconds a turn-in really takes).
fn race(to: u32, farms: &[(&'static str, i64, u32, u64)]) -> Fake {
    climb(0, to, &[]).with(|g| {
        g.rep.farms = farms
            .iter()
            .map(|&(name, points, kills, secs)| Farm { name, from_rank: 1, points, secs, kills, told: true })
            .collect();
    })
}

/// The farms in the order they ran, a farm that was started again for a new rank once.
fn order(game: &Game) -> Vec<&str> {
    let mut order: Vec<_> = game.starts.iter().map(String::as_str).collect();
    order.dedup();
    order
}

#[test]
fn one_kill_for_500_beats_twenty_kills_for_1000() {
    let game = race(3, &[("twenty", 1000, 20, 630), ("one", 500, 1, 40)]).play();
    assert_eq!(order(&game), ["one"]);
    assert_eq!(game.last().done, ["Reach rank 3"]);
}

#[test]
fn a_guess_that_measures_slower_is_left_and_not_tried_again() {
    let game = race(5, &[("hoped", 1000, 1, 150), ("sure", 500, 1, 30)]).play();
    assert_eq!(order(&game), ["hoped", "sure"]);
    assert_eq!(game.last().done, ["Reach rank 5"]);
    assert!(reasons(&game).is_empty(), "leaving a slow farm is not a failure");
}

#[test]
fn two_farms_about_as_fast_do_not_take_turns() {
    let game = race(5, &[("a", 500, 1, 30), ("b", 500, 1, 25)]).play();
    assert!(order(&game).len() <= 2, "{:?}", game.starts);
    assert_eq!(game.last().done, ["Reach rank 5"]);
}

#[test]
fn a_farm_is_left_right_after_a_turn_in() {
    let game = race(4, &[("hoped", 1000, 1, 170), ("sure", 500, 1, 30)]).play();
    let (name, secs) = &game.left[0];
    assert_eq!((name.as_str(), secs % 170), ("hoped", 0), "{secs}");
}

#[test]
fn five_minutes_without_a_turn_in_lets_a_faster_looking_farm_take_over_once() {
    let game = race(3, &[("long", 1000, 1, 5000), ("short", 500, 1, 30)]).play();
    assert_eq!(order(&game), ["long", "short"]);
    assert_eq!(game.left[0], ("long".to_string(), 300));
    assert_eq!(game.last().done, ["Reach rank 3"]);
}

#[test]
fn the_time_left_needs_more_than_a_guess() {
    let early = |game: &Game| {
        let shown = game.shown.iter().filter(|s| s.step.as_ref().is_some_and(|s| s.running_secs == 20));
        shown.map(|s| (s.rate_per_min, s.time_left_secs)).next().unwrap()
    };
    let game = race(2, &[("one", 100, 1, 24)]).play();
    assert_eq!(early(&game), (None, None), "only a guess");

    // 300 HP at 25 a second is 12 seconds a kill, and 6 more for the turn-in: 333 points a minute.
    let game = race(2, &[("one", 100, 1, 24)])
        .with(|g| {
            let monsters = vec![monster("Slime", 3, 300)];
            g.memory.saw(&Room { map: "one".into(), monsters, ..Room::default() });
            g.memory.hit(5, 3, Duration::from_secs(120), 3000);
        })
        .play();
    let (rate, left) = early(&game);
    assert_eq!(rate, None, "an estimate is not shown as measured");
    assert_eq!(left, Some(900 * 60 / 333));

    // W4 P2-9: a farm measured at no points shows no time left beside that rate.
    let stalled = race(2, &[("one", 100, 1, 24)])
        .with(|g| {
            let monsters = vec![monster("Slime", 3, 300)];
            g.memory.saw(&Room { map: "one".into(), monsters, ..Room::default() });
            g.memory.hit(5, 3, Duration::from_secs(120), 3000);
            g.rep.no_turn_ins = true;
        })
        .play();
    let zero: Vec<_> = stalled.shown.iter().filter(|s| s.rate_per_min == Some(0)).collect();
    assert!(!zero.is_empty(), "the stall is measured");
    assert!(zero.iter().all(|s| s.time_left_secs.is_none()));
}

fn story(slot: i32, step: i32) -> Target {
    Target::Story { slot, step }
}

/// A story of three quests played by one script, `a.cs`.
fn tale(slot: i32) -> Tale {
    Tale { slot, last: 3, scripts: vec!["a.cs"], ..Tale::default() }
}

fn script(file: &'static str, plays: &[i32]) -> Script {
    Script { file, plays: plays.to_vec(), ..Script::default() }
}

fn told(steps: &[Target], tales: &[Tale], scripts: &[Script]) -> Fake {
    fake(5, steps, &[]).with(|g| {
        g.book.tales = tales.to_vec();
        g.book.scripts = scripts.to_vec();
    })
}

#[test]
fn a_story_with_its_own_chain_is_played_to_the_end() {
    let own = Tale { chain: true, scripts: Vec::new(), ..tale(7) };
    let game = told(&[story(7, 3)], &[own], &[script("Story 7", &[7])]).play();
    assert_eq!(game.starts, ["Story 7"]);
    assert_eq!(game.last().state, AioState::Finished);
    assert_eq!(game.last().done.len(), 1);
}

#[test]
fn a_story_script_is_stopped_once_the_game_says_the_story_is_done() {
    let game = told(&[story(7, 3)], &[tale(7)], &[script("a.cs", &[7])]).play();
    assert_eq!(game.starts, ["a.cs"]);
    assert_eq!(game.last().done.len(), 1);
    let steps: Vec<_> = game.shown.iter().filter_map(|s| s.step.as_ref()).collect();
    assert!(steps.iter().all(|s| s.unit == Unit::Story && s.target == 3 && s.spot == "a.cs"));
    assert!(steps.iter().any(|s| s.now == 1) && steps.iter().any(|s| s.now == 2));
}

#[test]
fn a_script_that_ends_early_is_started_again_while_the_story_moves() {
    let short = Script { ends_after: Some(10), ..script("a.cs", &[7]) };
    let game = told(&[story(7, 3)], &[tale(7)], &[short]).play();
    assert_eq!(game.starts, ["a.cs"; 3]);
    assert_eq!(game.last().done.len(), 1);
}

#[test]
fn a_script_that_ends_without_the_story_moving_gets_two_tries_and_a_second_chance() {
    let nothing = Script { ends_after: Some(4), ..script("a.cs", &[]) };
    let steps = [story(7, 3), story(8, 3)];
    let other = Tale { scripts: vec!["b.cs"], ..tale(8) };
    let game = told(&steps, &[tale(7), other], &[nothing, script("b.cs", &[8])]).play();
    assert_eq!(game.starts, ["a.cs", "a.cs", "b.cs", "a.cs", "a.cs"]);
    assert_eq!(reasons(&game), ["a.cs ended, but the story did not move"]);
    assert_eq!(game.last().done.len(), 1);
}

#[test]
fn turn_ins_that_never_move_the_story_are_stuck_after_five_minutes() {
    let idle = Script { idle: true, ..script("a.cs", &[7]) };
    let game = told(&[story(7, 3)], &[tale(7)], &[idle]).play();
    assert_eq!(game.starts.len(), 4);
    assert_eq!(
        reasons(&game),
        ["the story did not move for 5 minutes after a turn-in with a.cs"]
    );
    let secs = game.clock.as_secs();
    assert!((4 * 300..4 * 340).contains(&secs), "{secs}");
}

#[test]
fn a_script_that_does_nothing_at_all_is_stuck_after_ten_minutes() {
    let game = told(&[story(7, 3)], &[tale(7)], &[script("a.cs", &[])])
        .with(|g| g.book.quiet = true)
        .play();
    assert_eq!(reasons(&game), ["nothing happened for 10 minutes with a.cs"]);
}

#[test]
fn a_script_that_must_not_start_is_skipped_and_the_plan_goes_on() {
    let why = "approve it in the Scripts window first";
    let gate = Script { refused: Some(NotStarted::Skip(why.into())), ..script("a.cs", &[7]) };
    let unsaved = Tale { skip: Some("save its options first"), scripts: vec!["c.cs"], ..tale(8) };
    let last = Tale { scripts: vec!["b.cs"], ..tale(9) };
    let steps = [story(7, 3), story(8, 3), story(9, 3)];
    let scripts = [gate, script("b.cs", &[9]), script("c.cs", &[8])];
    let game = told(&steps, &[tale(7), unsaved, last], &scripts).play();
    assert_eq!(game.starts, ["b.cs"]);
    assert_eq!(reasons(&game), [why, "save its options first"]);
}

#[test]
fn a_story_the_game_does_not_show_is_never_started() {
    let unread = Tale { unread: true, ..tale(7) };
    let game = told(&[story(7, 3)], &[unread], &[script("a.cs", &[7])]).play();
    assert!(game.starts.is_empty());
    assert_eq!(reasons(&game), ["the game does not show it"]);
}

#[test]
fn a_story_finished_by_another_storys_script_is_not_played_again() {
    let steps = [story(7, 3), story(8, 3)];
    let game = told(&steps, &[tale(7), tale(8)], &[script("a.cs", &[7, 8])]).play();
    assert_eq!(game.starts, ["a.cs"]);
    assert_eq!(game.last().done.len(), 2);
}

#[test]
fn stop_in_the_middle_of_a_story_ends_its_script_at_once() {
    let game = told(&[story(7, 3)], &[tale(7)], &[script("a.cs", &[7])])
        .at(12, |g| g.stop = Some("Stopped by you.".into()))
        .play();
    assert_eq!(game.last().state, AioState::Stopped);
    assert!(game.clock.as_secs() <= 14, "{:?}", game.clock);
}

#[test]
fn another_script_in_the_way_stops_the_plan() {
    let busy = Script { refused: Some(NotStarted::Stop("busy".into())), ..script("a.cs", &[7]) };
    let game = told(&[story(7, 3)], &[tale(7)], &[busy]).play();
    assert_eq!(game.last().state, AioState::Stopped);
    assert_eq!(game.last().why, "busy");
}

/// A level 5 story of our own chain whose monster kills the character every 20 seconds.
fn deadly_story(steps: &[Target]) -> Fake {
    let own = Tale { chain: true, scripts: Vec::new(), ..tale(7) };
    told(steps, &[own], &[script("Story 7", &[])]).with(|g| {
        g.monsters = vec![("made", monster("Golem", 6, 900))];
        g.pays = vec![("low", 1000, 5), ("low-b", 1000, 5), ("low-c", 1000, 5)];
        g.deaths_every = Some(20);
    })
}

#[test]
fn a_story_that_kills_twice_is_put_off_and_ends_with_why_when_leveling_fails_too() {
    let game = deadly_story(&[story(7, 3)]).with(|g| g.pays.clear()).play();
    assert_eq!(game.starts.iter().filter(|s| *s == "Story 7").count(), 1, "{:?}", game.starts);
    assert!(game.left[0].1 < 60, "{:?}", game.left);
    assert!(game.clock < Duration::from_secs(1200), "{:?}", game.clock);
    assert_eq!(game.last().state, AioState::Finished);
    let why = &game.last().why;
    assert!(why.contains("Golem (level 6, 900 HP) killed the character twice"), "{why}");
    assert!(why.contains("level 5 with 2,000 HP. It waits for level 8"), "{why}");
    assert!(why.contains("Leveling up did not work: "), "{why}");
}

fn now(shown: &AioSnapshot) -> Option<&str> {
    shown.step.as_ref().map(|s| s.title.as_str())
}

/// A story whose monster kills the character below level 8, then lets it through.
fn growing_story(steps: &[Target]) -> Fake {
    let own = Tale { chain: true, scripts: Vec::new(), ..tale(7) };
    told(steps, &[own], &[script("Story 7", &[7])]).with(|g| {
        g.monsters = vec![("made", monster("Golem", 6, 900))];
        g.pays = vec![("low", 100, 5)];
        g.deadly = Some(("Story 7", 8));
    })
}

#[test]
fn a_story_too_strong_as_the_only_goal_levels_up_first_and_is_then_finished() {
    let game = growing_story(&[story(7, 3)]).play();
    assert_eq!(game.starts, ["Story 7", "low", "Story 7"]);
    assert_eq!(game.me.as_ref().unwrap().level, 8);
    assert_eq!(game.last().state, AioState::Finished);
    assert_eq!(game.last().done.len(), 1);
    assert!(reasons(&game).is_empty(), "{:?}", reasons(&game));
    let name = title(&story(7, 3));
    let leveling: Vec<_> =
        game.shown.iter().filter(|s| now(s) == Some(&*format!("Reach level 8 first, for {name}"))).collect();
    assert!(!leveling.is_empty());
    for shown in leveling {
        assert_eq!(shown.next, [name.as_str()]);
        assert!(shown.skipped.iter().any(|s| s.reason.contains("It waits for level 8")), "{:?}", shown.skipped);
    }
}

#[test]
fn a_story_still_too_strong_after_leveling_up_waits_for_three_more_levels() {
    let game = growing_story(&[story(7, 3)]).with(|g| g.deadly = Some(("Story 7", 10))).play();
    assert_eq!(game.starts, ["Story 7", "low", "Story 7", "low", "Story 7"]);
    assert_eq!(game.last().done.len(), 1);
}

#[test]
fn a_goal_that_can_go_on_goes_before_leveling_up_for_a_story() {
    let gold = Target::Gold { amount: 500 };
    let game = growing_story(&[story(7, 3), gold.clone()]).play();
    assert_eq!(game.starts, ["Story 7", "low", "low", "Story 7"]);
    assert_eq!(game.last().done.len(), 2);
    let first = |text: &str| game.shown.iter().position(|s| now(s).is_some_and(|t| t.starts_with(text)));
    assert!(first(&title(&gold)) < first("Reach level 8 first"));
}

#[test]
fn a_boss_for_a_group_is_not_leveled_up_for() {
    let game = growing_story(&[story(7, 3)])
        .with(|g| {
            g.monsters = vec![("made", monster("Ultra Golem", 95, 9_000_000))];
            g.deadly = Some(("Story 7", 101));
        })
        .play();
    assert_eq!(game.starts, ["Story 7"]);
    let why = &game.last().why;
    assert!(why.contains("Ultra Golem") && why.contains("Leveling up does not change that"), "{why}");
}

#[test]
fn stop_while_leveling_up_for_a_story_ends_it_at_once() {
    let game = growing_story(&[story(7, 3)]).at(90, |g| g.stop = Some("Stopped by you.".into())).play();
    assert_eq!(game.starts, ["Story 7", "low"]);
    assert_eq!(game.last().state, AioState::Stopped);
    assert!(game.clock.as_secs() <= 92, "{:?}", game.clock);
}

#[test]
fn a_story_removed_or_paused_while_it_is_leveled_up_for_ends_the_leveling() {
    let removed = growing_story(&[story(7, 3)]).at(90, |g| g.steps.clear()).play();
    let paused = growing_story(&[story(7, 3)])
        .at(90, |g| g.steps[0].1 = State::Blocked(vec!["You paused it".into()]))
        .play();
    for game in [removed, paused] {
        assert_eq!(game.starts, ["Story 7", "low"]);
        assert_eq!(game.last().state, AioState::Finished);
        assert!(game.clock.as_secs() <= 130, "{:?}", game.clock);
        assert!(game.me.unwrap().level < 8);
    }
}

#[test]
fn a_goal_added_while_leveling_up_for_a_story_goes_first() {
    let gold = Target::Gold { amount: 500 };
    let added = gold.clone();
    let game = growing_story(&[story(7, 3)]).at(90, move |g| g.steps.push((added.clone(), State::Ready))).play();
    assert_eq!(game.starts, ["Story 7", "low", "low", "low", "Story 7"]);
    let gold_at = game.shown.iter().position(|s| now(s) == Some(&*title(&gold)));
    assert!(gold_at.is_some());
    assert_eq!(game.last().done.len(), 2);
}

#[test]
fn a_story_that_waited_in_an_earlier_run_is_not_tried_before_its_level() {
    let before = growing_story(&[story(7, 3)]).at(90, |g| g.stop = Some("Stopped by you.".into())).play();
    let again = growing_story(&[story(7, 3)]).with(|g| g.memory = before.memory.clone()).play();
    assert_eq!(again.starts, ["low", "Story 7"]);
    assert_eq!(again.last().done.len(), 1);
}

#[test]
fn a_story_put_off_sends_the_level_goal_first_and_comes_back_after_it() {
    let game = deadly_story(&[story(7, 3), Target::Gold { amount: 50_000 }, level(6)]).play();
    assert_eq!(game.starts[0], "Story 7", "{:?}", game.starts);
    assert!(game.last().done[0].contains('6'), "{:?}", game.last().done);
    assert!(game.starts.iter().filter(|s| *s == "Story 7").count() >= 2, "{:?}", game.starts);
}

/// A story played by a script that never moves on, with a Golem to fight.
fn golem_story(steps: &[Target], deaths_every: u64, kills_every: u64) -> Fake {
    told(steps, &[tale(7)], &[script("a.cs", &[])]).with(|g| {
        g.monsters = vec![("a.cs", monster("Golem", 6, 2260))];
        (g.deaths_every, g.kills_every) = (Some(deaths_every), Some(kills_every));
    })
}

#[test]
fn a_script_story_that_kills_as_often_as_it_is_killed_is_put_off() {
    let game = golem_story(&[story(7, 3)], 40, 40).play();
    assert_eq!(game.starts.iter().filter(|s| *s == "a.cs").count(), 1, "{:?}", game.starts);
    assert!(game.left[0].1 < 300, "{:?}", game.left);
    assert_eq!(game.last().state, AioState::Finished);
    let why = &game.last().why;
    assert!(why.contains("died 5 times for 5 kills, the last time to Golem (level 6, 2,260 HP)"), "{why}");
    assert!(why.contains("level 5 with 2,000 HP. It waits for level 8"), "{why}");
}

#[test]
fn a_script_story_that_only_dies_is_put_off_at_the_second_death() {
    let game = golem_story(&[story(7, 3)], 20, 100_000).play();
    assert_eq!(game.starts.iter().filter(|s| *s == "a.cs").count(), 1, "{:?}", game.starts);
    assert!(game.left[0].1 < 60, "{:?}", game.left);
    let why = &game.last().why;
    assert!(why.contains("Golem (level 6, 2,260 HP) killed the character twice"), "{why}");
}

#[test]
fn a_script_story_with_a_rare_death_is_not_put_off() {
    let mut world = golem_story(&[story(7, 3)], 200, 20).with(|g| g.book.quiet = true);
    for step in 1..=3 {
        world = world.at(step * 500, |g| g.book.tales[0].step += 1);
    }
    let game = world.play();
    assert_eq!(game.starts, ["a.cs"]);
    assert_eq!(game.last().done.len(), 1, "{}", game.last().why);
}

#[test]
fn a_farm_that_kills_as_often_as_it_is_killed_gives_way_to_the_next_one() {
    let game = fake(5, &[level(6)], &[])
        .with(|g| {
            g.monsters = vec![("low", monster("Golem", 6, 2260))];
            (g.deaths_every, g.kills_every) = (Some(40), Some(40));
        })
        .at(300, |g| (g.deaths_every, g.pays) = (None, vec![("low-b", 1000, 5)]))
        .play();
    assert_eq!(game.starts[..2], ["low", "low-b"], "{:?}", game.starts);
    assert!(game.left[0].1 < 300, "{:?}", game.left);
    assert_eq!(game.last().done.len(), 1);
}

fn big_in_low(g: &mut Game) {
    let room = Room { map: "low".into(), monsters: vec![monster("Ogre", 90, 900_000)], ..Room::default() };
    g.memory.saw(&room);
    g.pays = vec![("low", 1000, 5), ("low-b", 1000, 5)];
}

#[test]
fn a_spot_the_memory_refuses_is_not_picked_and_one_that_paid_is() {
    let game = fake(5, &[level(6)], &[]).with(big_in_low).play();
    assert_eq!(game.starts, ["low-b"]);
    let paid = fake(5, &[level(6)], &[])
        .with(big_in_low)
        .with(|g| g.memory.farm_paid("AIO Beast: low r1", 5, Duration::from_secs(120), 100))
        .play();
    assert_eq!(paid.starts, ["low"]);
}

/// A level 18 Fighter in level 1 gear, with the shop as the game sent it.
fn geared(steps: &[Target], gold: i64) -> Fake {
    fake(18, steps, &[("high", 1000, 0)]).with(|g| {
        g.me.as_mut().unwrap().gold = gold;
        g.worn = Some(wear::worn(1));
        g.shop = Ok(wear::shop());
    })
}

fn noted(game: &Game, text: &str) -> usize {
    game.notes.iter().filter(|n| n.contains(text)).count()
}

#[test]
fn old_gear_is_enhanced_before_the_first_run_and_the_plan_goes_on() {
    let game = geared(&[level(20)], 100_000).play();
    assert_eq!(game.last().state, AioState::Finished);
    assert_eq!(game.trips, [(141, 18)], "the weapon is not four levels behind after that");
    let mut levels: Vec<_> = game.bought.iter().map(|o| (o.listing.item_id, o.listing.level)).collect();
    levels.sort_unstable();
    assert_eq!(levels, [(2972, 16), (2999, 15), (3029, 18), (3055, 17)]);
    assert_eq!(game.me.as_ref().unwrap().gold, 100_000 - 760 - 710 - 860 - 810);
    let line = "Enhancing the sword (level 16, 760 gold)";
    assert!(game.shown.iter().any(|s| s.why == line), "the panel says it");
    assert_eq!(noted(&game, line), 1, "and so does the log");
}

#[test]
fn a_level_up_that_leaves_the_gear_behind_ends_the_farm_for_a_trip() {
    let game = geared(&[level(20)], 100_000)
        .with(|g| {
            g.me = Some(Me { gold: 100_000, ..hero(17) });
            g.worn = Some(wear::worn(14));
        })
        .play();
    assert_eq!(game.trips, [(141, 18)]);
    assert_eq!(game.starts, ["high", "high"]);
    assert_eq!(game.last().state, AioState::Finished);
}

#[test]
fn gold_stays_untouched_while_gold_is_the_goal() {
    let gold = Target::Gold { amount: 200_000 };
    let game = geared(&[gold], 100_000).with(|g| g.pays = vec![("high", 0, 1000)]).play();
    assert_eq!(game.last().state, AioState::Finished);
    assert!(game.trips.is_empty() && game.bought.is_empty());
}

#[test]
fn without_gold_nobody_goes_to_the_shop() {
    for gold in [0, 3] {
        let game = geared(&[level(20)], gold).play();
        assert!(game.trips.is_empty(), "{gold}");
        assert_eq!(game.last().state, AioState::Finished);
    }
}

#[test]
fn a_trip_spends_at_most_a_quarter_of_the_gold() {
    // A quarter is 1,700: two of the four pieces.
    let game = geared(&[level(19)], 6_800).play();
    let spent: i64 = game.bought.iter().map(|o| o.listing.cost).sum();
    assert_eq!(game.bought.len(), 2, "{:?}", game.notes);
    assert!(spent <= 1_700, "{spent}");
    assert!(noted(&game, "more than a quarter of the gold in hand") >= 1);
    // One look is enough while the gold stays the same.
    let poor = geared(&[level(20)], 2_000).play();
    assert_eq!((poor.trips.len(), poor.bought.len()), (1, 0));
}

#[test]
fn a_type_without_a_proven_shop_is_said_once_and_not_bought() {
    let game = geared(&[level(20)], 100_000).with(|g| g.worn.as_mut().unwrap().class_type = Some(9)).play();
    assert!(game.trips.is_empty() && game.bought.is_empty());
    assert_eq!(noted(&game, "The gear is not enhanced: "), 1, "{:?}", game.notes);
    assert_eq!(game.last().state, AioState::Finished);
}

#[test]
fn a_plan_that_may_not_buy_says_so_once_and_goes_on() {
    let game = geared(&[level(20)], 100_000).with(|g| g.may_buy = 0).play();
    assert!(game.trips.is_empty() && game.bought.is_empty());
    assert_eq!(noted(&game, NOT_ENHANCED), 1, "{:?}", game.notes);
    assert_eq!(game.last().state, AioState::Finished);

    let halfway = geared(&[level(20)], 100_000).with(|g| g.may_buy = 2).play();
    assert_eq!(halfway.bought.len(), 2, "taken back in the middle of a trip");
    assert_eq!(noted(&halfway, NOT_ENHANCED), 1);
    assert_eq!(halfway.last().state, AioState::Finished);

    let free = geared(&[level(20)], 100_000).play();
    assert_eq!((free.bought.len(), noted(&free, NOT_ENHANCED)), (4, 0));
}

#[test]
fn a_shop_that_fails_is_tried_once_a_level_and_never_ends_the_run() {
    let shut = geared(&[level(20)], 100_000).with(|g| g.shop = Err("it did not open".into())).play();
    assert_eq!(shut.trips, [(141, 18), (141, 19)]);
    assert_eq!(noted(&shut, "Skipped the enhancement shop in trainers: it did not open."), 2);
    assert_eq!(shut.last().state, AioState::Finished);

    let left = geared(&[level(20)], 100_000).with(|g| g.oops = Some(Oops::Skip("the map changed".into()))).play();
    assert_eq!(left.trips, [(141, 18), (141, 19)]);
    assert_eq!(left.bought.len(), 2, "one failure ends a trip");
    assert_eq!(left.last().state, AioState::Finished);
}

#[test]
fn a_wrong_answer_ends_the_buying_and_not_the_run() {
    let game = geared(&[level(20)], 100_000).with(|g| g.oops = Some(Oops::Stop("the game said no".into()))).play();
    assert_eq!((game.trips.len(), game.bought.len()), (1, 1));
    assert_eq!(noted(&game, "No more enhancements are bought in this run: the game said no."), 1);
    assert_eq!(game.last().state, AioState::Finished);
}

#[test]
fn stop_ends_a_trip() {
    let game = geared(&[level(20)], 100_000).with(|g| g.stop_at_shop = true).play();
    assert!(game.bought.is_empty() && game.starts.is_empty());
    assert_eq!(game.last().why, "Stopped by you.");
}

#[test]
fn better_gear_reopens_a_story_that_was_too_strong() {
    let game = growing_story(&[story(7, 3)])
        .with(|g| {
            g.me = Some(hero(18));
            g.worn = Some(wear::worn(1));
            g.shop = Ok(wear::shop());
            g.pays = vec![("high", 1000, 20_000)];
            g.deadly = Some(("Story 7", 99));
            g.gear_beats = Some(50);
        })
        .play();
    assert_eq!(game.starts, ["Story 7", "high", "Story 7"]);
    assert_eq!(game.trips, [(141, 19)]);
    assert_eq!(game.last().state, AioState::Finished);
    assert!(reasons(&game).is_empty(), "{:?}", reasons(&game));
    assert_eq!(game.me.as_ref().unwrap().level, 19, "it did not wait for its level");
}

/// The sword is behind, but the shop has its next one two levels later.
#[test]
fn a_shop_without_the_next_sword_is_not_visited_again_before_it_has_one() {
    let game = geared(&[level(22)], 100_000)
        .with(|g| {
            g.me = Some(Me { gold: 100_000, ..hero(18) });
            g.worn = Some(wear::worn(18));
            g.worn.as_mut().unwrap().pieces.weapon.as_mut().unwrap().level = 14;
            let sword = wear::shop().into_iter().find(|i| i.item_id == 2972).unwrap();
            g.shop = Ok(vec![ShopItem { level: 20, ..sword }]);
        })
        .play();
    let swords: Vec<u32> = game.trips.iter().map(|t| t.1).collect();
    assert_eq!(swords[..2], [18, 20], "{:?}", game.notes);
    assert_eq!(noted(&game, "sells nothing for the sword before level 20."), 1, "{:?}", game.notes);
    assert_eq!(game.bought[0].listing.level, 20);
}

/// W2 P2-5: a piece too dear for now waits for its own gold, not the other pieces.
#[test]
fn a_piece_waiting_for_gold_does_not_hold_back_the_others() {
    let game = geared(&[level(20)], 100_000)
        .with(|g| {
            let mut shop = wear::shop();
            for item in shop.iter_mut().filter(|i| i.name.contains("Weapon")) {
                item.cost *= 1000;
            }
            g.shop = Ok(shop);
        })
        // A new helm, before the next level.
        .at(3, |g| g.worn.as_mut().unwrap().pieces.helm.as_mut().unwrap().level = 1)
        .play();
    assert!(game.bought.iter().all(|o| o.want.slot != Slot::Weapon));
    assert!(game.trips.iter().any(|t| t.1 > 18), "{:?} {:?}", game.trips, game.notes);
    assert!(game.bought.iter().filter(|o| o.want.slot == Slot::Helm).count() >= 2, "{:?}", game.notes);
    assert_eq!(game.last().state, AioState::Finished);
}

/// W1 P2-5: a refusal ends the plan; a failed step of the chain tries another spot.
#[test]
fn a_refused_run_stops_the_plan_and_a_failed_step_tries_another_spot() {
    let refused = fake(5, &[level(9)], &[("low", 10, 5)])
        .at(50, |g| g.end_run(RunOutcome::StoppedByRule, "Step 2 needs Shop.", false))
        .play();
    assert_eq!(refused.last().state, AioState::Stopped);
    assert_eq!(refused.last().why, "Step 2 needs Shop.");
    assert_eq!(refused.starts, ["low"]);
    let failed = fake(5, &[level(9)], &[("low", 10, 5)])
        .at(50, |g| g.end_run(RunOutcome::StoppedByRule, "Step 2: the map did not load.", true))
        .play();
    assert_eq!(failed.starts[..2], ["low", "low-b"]);
}

#[path = "class_tests.rs"]
mod class_tests;

#[test]
fn library_story_resumes_after_disconnect_and_stall_and_a_fresh_scan_finishes_it() {
    use super::facts::CsvFacts;
    use super::goals::{GoalKind, Goals};
    use super::stories::{Shelf, StoryScript, story_ways};
    use crate::script_library::data::RefData;
    struct Library(Vec<StoryScript>);
    impl Shelf for Library {
        fn scripts(&self) -> &[StoryScript] { &self.0 }
        fn skip(&self, _: &str) -> Option<String> { None }
    }
    let library = Library(vec![StoryScript { file: "Story/Open.cs".into(), quests: [502,503,504].into() }]);
    let facts = CsvFacts::from_text(
        "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n\
         501,First,false,1,true,81,1,,,0,0,,\n\
         502,Second,false,1,true,81,2,,,0,0,,\n\
         503,Third,false,1,true,81,3,,,0,0,,\n\
         504,Last,false,1,true,81,4,,,0,0,,\n",
        "item_id,name,type,member,ac,temp\n").unwrap();
    let read = |step| super::tests::story_scan(81, step);
    let mut goals = Goals::default();
    goals.add(GoalKind::Story { slot: 81 }).unwrap();
    let before = read(1);
    let planned = super::plan::plan(&before, &goals, &facts);
    assert_eq!(planned.steps[0].state, State::Ready);
    let way = story_ways(81, &before.story_step(81), &before, &facts, &RefData::default(), &library);
    let StoryWay::Scripts(scripts) = way else { panic!("expected library script") };
    assert_eq!(scripts[0].covers, [502,503,504]);
    let file = scripts[0].file.as_str();
    assert_eq!(file, "Story/Open.cs");
    let tale = Tale { slot: 81, step: 1, last: 4, ..Default::default() };
    let facts = std::sync::Arc::new(facts);
    let shelf = facts.clone();
    let game = told(&[planned.steps[0].target.clone()], &[tale], &[script("Story/Open.cs", &[81])])
        .with(|g| {
            let facts = shelf.clone();
            let library = Library(library.0.clone());
            g.book.library = Some(Box::new(move |step| {
                let seen = read(step as u32);
                let way = story_ways(81, &seen.story_step(81), &seen, facts.as_ref(), &RefData::default(), &library);
                let StoryWay::Scripts(starts) = &way else { panic!("expected a library story") };
                assert_eq!(starts[0].covers[0], 501 + step);
                way
            }));
        })
        .at(12, |g| { assert_eq!(g.book.tales[0].step, 2); g.me = None; })
        .at(32, |g| { g.me = Some(hero(5)); g.book.scripts[0].idle = true; })
        .at(347, |g| { assert_eq!(g.book.tales[0].step, 2); g.book.scripts[0].idle = false; })
        .play();
    assert!(game.shown.iter().any(|s| s.pause_cause == Some(PauseCause::LoggedOut)));
    assert_eq!(game.starts, [file, file]);
    assert!(game.left[0].1 >= 330);
    assert_eq!(game.last().state, AioState::Finished);
    let after = read(game.book.tales[0].step as u32);
    let plan = super::plan::plan(&after, &goals, facts.as_ref());
    assert!(plan.steps.is_empty());
    assert_eq!(plan.done, [planned.steps[0].title.clone()]);
}
