//! AIO Beast runs the character's plan one step at a time.
//!
//! Each chain goes through the bot's own start, so
//! the approval gate, the run record, pacing, logging in again and Stop work as for any script.
//! This file only decides which spot runs next and when a step is over. It fights nothing itself,
//! and never gives a run trade or packet rights. Only a listed class move can use a shop or bank.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Serialize;

use super::gear::{self, Choice, Oops, Order, Want, Worn};
use super::goals::{GoalBook, Goals};
use super::plan::{Plan, State, Step, Target, leveling_title, plan};
use super::scan::{Scan, scan};
use super::spots::{Fighter, Need, Spot, SpotBook};
use super::stories::StoryWay;
use super::strength::{Fight, Memory, Monster, Place, Room, Round, Strength, TRY_AGAIN, places};
use super::times::{Counted, Kept, TimeBook};
use super::ways::{LeftOut, chains_for, left_out};
use super::wiki::WikiFacts;
use crate::Bot;
use crate::engine::enhance::{Facts, Slot};
use crate::game::state::ShopItem;
use crate::control::permit::{IssuedBy, Right, Rights};
use crate::engine::run_record::{ActiveRun, RunOrigin, RunOutcome};
use crate::engine::runner::Starter;
use crate::script_library::chain::{CompiledChain, QuestChain};
use crate::script_library::skua::{SkuaStart, cs_running, start_skua_script_wanted};

pub(super) mod class;
mod reputation;
mod shopping;
mod story;
pub(super) use reputation::Standing;
use story::StoryBook;
pub(super) use story::{NotStarted, StoryNow};

/// How often the loop looks at the run.
const TICK: Duration = Duration::from_secs(1);
/// No XP, gold or quest progress for this long is stuck.
const STUCK_AFTER: Duration = Duration::from_secs(180);
const DEATHS_IN_A_ROW: u32 = 3;
const TRIES: u32 = 2;
/// Failed tries to level up for a waiting goal, at one level, before the run ends.
const LEVELING_TRIES: u32 = 2;
/// How often the plan is looked at while the character levels up for a waiting goal.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
/// The rate is measured over this long.
const RATE_WINDOW: Duration = Duration::from_secs(300);
/// Less data than this gives no rate.
const RATE_NEEDS: Duration = Duration::from_secs(120);
/// How long a character may take to load, and a run to end.
const LOADING_LIMIT: Duration = Duration::from_secs(60);
/// A live rate this many levels old no longer counts.
const LIVE_RATE_LEVELS: u32 = 3;
const MAX_SKIPPED: usize = 50;
const MAX_NEXT: usize = 5;

pub const NOT_YET: &str = "not in this version yet";

/// Withheld unless a listed class action specifically needs Shop or Bank.
pub const HELD_BACK: Rights = Rights::of(&[Right::Trade, Right::Bank, Right::Shop, Right::Packets]);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AioState {
    #[default]
    Idle,
    Scanning,
    Running,
    Paused,
    Stopped,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseCause {
    ServerDown,
    LoggedOut,
    Player,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Level,
    Gold,
    Reputation,
    Class,
    /// Quests of one story.
    Story,
}

/// The step being played.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StepNow {
    pub title: String,
    pub unit: Unit,
    pub now: i64,
    pub target: i64,
    /// XP in the current level, and what the level needs when the game says so.
    pub xp_now: i64,
    pub xp_needed: Option<i64>,
    /// Points in the current rank, and what the rank takes. `None` when the game doesn't say.
    pub points_now: Option<i64>,
    pub points_needed: Option<i64>,
    pub spot: String,
    pub spot_measured: bool,
    pub try_no: u32,
    pub running_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub title: String,
    pub reason: String,
    /// It is tried once more after the other steps.
    pub again: bool,
}

/// What AIO Beast does now. The window and `aio.state` show the same one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AioSnapshot {
    pub state: AioState,
    /// The loop is on: Start does nothing and the goals can't change. A pause with this off
    /// needs Start to go on.
    pub active: bool,
    pub pause_cause: Option<PauseCause>,
    pub why: String,
    pub step: Option<StepNow>,
    pub next: Vec<String>,
    pub skipped: Vec<Skipped>,
    /// How many more were skipped than `skipped` lists.
    pub skipped_more: usize,
    pub done: Vec<String>,
    /// XP or gold a minute, as the step counts. `None` until there are two minutes of data.
    pub rate_per_min: Option<i64>,
    pub time_left_secs: Option<u64>,
    /// Grows with every change.
    pub seq: u64,
}

/// The character as the game shows it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Me {
    pub login: String,
    pub level: u32,
    pub member: bool,
    pub xp: i64,
    pub xp_needed: Option<i64>,
    pub gold: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RunNow {
    Going {
        deaths: u32,
        /// How often the chain went round.
        passes: u64,
        /// The line of the chain it is at.
        line: Option<usize>,
        paused: bool,
    },
    Ended {
        outcome: RunOutcome,
        reason: String,
        /// A check of the chain's own step failed, so another spot can still work.
        step_failed: bool,
    },
}

/// The game and the bot, as far as the loop needs them.
pub(super) trait World {
    fn now(&self) -> Duration;
    fn rest(&self, time: Duration);
    /// `None` while logged out or loading.
    fn me(&self) -> Option<Me>;
    /// The map the character stands in and what `login`'s file says about monsters. The file
    /// is saved when `with` says it changed it.
    fn sight(&self, login: &str, with: &mut dyn FnMut(Option<&Room>, &mut Memory) -> bool);
    /// Scans and plans. `None` while the character is loading, `Err` when its goals can't be read.
    fn look(&self) -> Option<Result<Plan, String>>;
    fn start(&self, spot: &Spot) -> Result<(), String>;
    /// `None` until the game has sent the reputations.
    fn standing(&self, reputation: i32) -> Option<Standing>;
    /// The farms for a reputation, best first, or why there is none. `None` while the game loads.
    fn chains(&self, target: &Target) -> Option<Result<Vec<QuestChain>, String>>;
    /// The farms `chains` leaves out, for the log.
    fn left_out(&self, _: &Target) -> Vec<LeftOut> {
        Vec::new()
    }
    /// A line for the Debug log.
    fn note(&self, _: &str) {}
    fn class_skip(&self, why: &str) { self.note(why); }
    /// What the character wears, once the game has loaded it.
    fn gear(&self) -> Option<Worn> {
        None
    }
    /// Whether this plan may buy enhancements right now.
    fn may_enhance(&self) -> bool {
        true
    }
    /// Goes to `map` and opens the enhancement shop there. Only with no run going.
    fn open_shop(&self, _shop: i32, _map: &str) -> Result<Vec<ShopItem>, String> {
        Err("shops can't be opened here".into())
    }
    /// Buys one enhancement for a worn item and waits for the game's answer.
    fn enhance(&self, _: &Order) -> Result<(), Oops> {
        Err(Oops::Skip("nothing can be enhanced here".into()))
    }
    fn start_chain(&self, chain: &QuestChain) -> Result<(), String>;
    fn class_state(&self, name: &str) -> Result<class::StateNow, String>;
    fn class_progress(&self, name: &str, chain: &QuestChain) -> Option<class::Progress> {
        let state = self.class_state(name).ok()?;
        Some(class::Progress { rank: state.rank, points: state.points, items: chain.steps.iter()
            .filter(|s| !s.item.is_empty()).map(|s| state.bags.bag.iter()
                .find(|i| crate::gbot::same_name(&i.name, &s.item)).map_or(0, |i| i.qty)).collect() })
    }
    fn class_routes(&self, step: &Step, state: &class::StateNow) -> Result<Vec<QuestChain>, String>;
    fn start_class(&self, chain: &QuestChain, ac: u64) -> Result<(), String>;
    fn restore(&self, login: &str, items: &[String], training: &str) -> Result<(), String>;
    /// Remembers the outfit a rank run takes off, until it is back on.
    fn lend_outfit(&self, _login: &str, _items: &[String], _training: &str) {}
    /// Puts back an outfit an earlier plan left pending for this character. `Err` while it still is.
    fn finish_outfit(&self) -> Result<(), String> {
        Ok(())
    }
    /// ACs the last class run sent to the game. `None` when that is not known.
    fn class_acs_spent(&self) -> Option<u64>;
    /// Where a story stands. None while the game can't be read.
    fn story(&self, slot: i32) -> Option<StoryNow>;
    /// What plays the rest of a story from where it stands. None while the game can't be read.
    fn story_way(&self, slot: i32) -> Option<StoryWay>;
    /// Starts one script of the library, by its path there.
    fn start_script(&self, file: &str) -> Result<(), NotStarted>;
    fn run(&self) -> RunNow;
    fn end(&self, why: &str);
    /// A farm that `login` played is over: what it gave, in the time really played.
    fn took(&self, login: &str, what: Counted, gained: i64, played: Duration);
    /// Why the loop has to stop, if it has to.
    fn stop_asked(&self) -> Option<String>;
    fn show(&self, snapshot: AioSnapshot);
}

/// The loop is over.
#[derive(Debug)]
struct Halt {
    state: AioState,
    cause: Option<PauseCause>,
    why: String,
}

impl Halt {
    fn stopped(why: impl Into<String>) -> Self {
        Self { state: AioState::Stopped, cause: None, why: why.into() }
    }

    fn paused(cause: PauseCause, why: impl Into<String>) -> Self {
        Self { state: AioState::Paused, cause: Some(cause), why: why.into() }
    }
}

/// The rounds that are over. The run counts the round under way, so its first one is not one yet.
pub(super) fn finished_passes(under_way: Option<u32>) -> u64 {
    under_way.unwrap_or(0).saturating_sub(1).into()
}

/// How the time at one spot ended.
enum Leg {
    Reached,
    /// Another spot is the better pick now.
    Move,
    Stuck(String),
    /// The monsters there are too strong for the character. The reason.
    Beyond(String),
}

/// XP and gold counted over the time the bot really played.
#[derive(Default)]
struct Meter {
    played: Duration,
    xp: i64,
    gold: i64,
    samples: VecDeque<(Duration, i64, i64)>,
}

impl Meter {
    fn add(&mut self, played: Duration, before: &Me, now: &Me) {
        self.played += played;
        let xp = if now.level == before.level {
            Some(now.xp - before.xp)
        } else {
            before.xp_needed.map(|needed| needed - before.xp + now.xp)
        };
        // A level-up with an unknown size would make the rate wrong, so counting starts again.
        let Some(xp) = xp else {
            self.samples.clear();
            self.mark();
            return;
        };
        self.xp += xp.max(0);
        self.gold += (now.gold - before.gold).max(0);
        self.mark();
    }

    fn mark(&mut self) {
        self.samples.push_back((self.played, self.xp, self.gold));
        while self.samples.get(1).is_some_and(|s| self.played - s.0 >= RATE_WINDOW) {
            self.samples.pop_front();
        }
    }

    fn measured(&self) -> Duration {
        self.samples.front().map_or(Duration::ZERO, |s| self.played - s.0)
    }

    fn rate(&self, need: Need) -> Option<i64> {
        let time = self.measured();
        if time < RATE_NEEDS {
            return None;
        }
        let first = self.samples.front()?;
        let gained = match need {
            Need::Xp => self.xp - first.1,
            Need::Gold => self.gold - first.2,
        };
        Some(gained * 60 / i64::try_from(time.as_secs()).ok()?.max(1))
    }
}

/// What was measured at a spot in this session.
#[derive(Clone, Copy)]
struct Live {
    xp: i64,
    gold: i64,
    level: u32,
}

/// Trying another spot because the first pays under half of what the table says happens once per
/// level.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Compare {
    Open,
    Trying,
    Settled,
}

/// The step being played, with what was tried for it.
struct Playing<'a> {
    title: &'a str,
    need: Need,
    target: i64,
    since: Duration,
    try_no: u32,
    avoid: HashSet<String>,
    /// Spots that turned out too strong, and why the last one.
    beyond: HashSet<String>,
    too_strong: Option<String>,
    compare: Compare,
}

impl Playing<'_> {
    fn reached(&self, me: &Me) -> bool {
        self.count(me) >= self.target
    }

    fn count(&self, me: &Me) -> i64 {
        match self.need {
            Need::Xp => i64::from(me.level),
            Need::Gold => me.gold,
        }
    }
}

pub(super) struct Player<'a, W: World> {
    world: &'a W,
    book: &'a SpotBook,
    login: String,
    reserved: u64,
    live: HashMap<String, Live>,
    /// Steps given up on. `true` while the second chance is still open.
    gave_up: Vec<(String, String, bool)>,
    /// Steps given up on with a farm too strong.
    too_weak: HashMap<String, TooWeak>,
    /// The step the character levels up for now, and when the plan was last looked at for it.
    leveling_for: Option<(String, Duration)>,
    /// The level at which leveling up for a step failed, how often, and why.
    no_leveling: Option<(u32, u32, String)>,
    /// Enhancement shops visited, with the character's level then: one visit a level.
    gear_visited: HashSet<(i32, u32)>,
    /// A piece its shop had nothing for, with the level at which the shop has the next one.
    gear_next: HashMap<(i32, Slot), i32>,
    /// A piece its shop was short for waits until the character has this much gold.
    gear_waits_for: HashMap<(i32, Slot), i64>,
    /// Enhancement types without a proven shop, already named in the log.
    gear_unproven: HashSet<i32>,
    /// The log already says that this plan may not buy enhancements.
    gear_refused: bool,
    /// An answer was wrong, so nothing more is bought in this run.
    no_buying: bool,
    shown: AioSnapshot,
}

/// How long a step waits for a stronger character.
#[derive(Clone, Copy)]
struct TooWeak {
    /// The level at which it is tried again.
    again_at: u32,
    /// Whether leveling up is worth it for this step alone.
    level_for: bool,
}

/// What leveling up between the goals is for.
struct Leveling {
    title: String,
    until: u32,
    /// The title of the step that waits.
    waiting: String,
}

enum Play {
    Class,
    Farm(Need, i64),
    Reputation { id: i32, rank: u32 },
    Story { slot: i32, step: i32 },
}

fn playable(step: &Step) -> Option<Play> {
    if step.state != State::Ready {
        return None;
    }
    match step.target {
        Target::Level { level } => Some(Play::Farm(Need::Xp, i64::from(level))),
        Target::Gold { amount } => Some(Play::Farm(Need::Gold, amount)),
        Target::Reputation { id, rank } => Some(Play::Reputation { id, rank }),
        Target::Story { slot, step } => Some(Play::Story { slot, step }),
        Target::Class { .. } | Target::ClassRank { .. } => Some(Play::Class),
    }
}

impl<'a, W: World> Player<'a, W> {
    pub fn new(world: &'a W, book: &'a SpotBook, login: String) -> Self {
        Self {
            world,
            book,
            login,
            reserved: 0,
            live: HashMap::new(),
            gave_up: Vec::new(),
            too_weak: HashMap::new(),
            leveling_for: None,
            no_leveling: None,
            gear_visited: HashSet::new(),
            gear_next: HashMap::new(),
            gear_waits_for: HashMap::new(),
            gear_unproven: HashSet::new(),
            gear_refused: false,
            no_buying: false,
            shown: AioSnapshot { active: true, ..AioSnapshot::default() },
        }
    }

    /// Plays the plan until nothing is left, or something ends it.
    pub fn play(mut self) {
        let halt = loop {
            if let Err(halt) = self.next_step() {
                break halt;
            }
        };
        self.shown.active = false;
        self.shown.state = halt.state;
        self.shown.pause_cause = halt.cause;
        self.shown.why = halt.why;
        self.shown.step = None;
        self.shown.rate_per_min = None;
        self.shown.time_left_secs = None;
        self.show();
    }

    fn show(&self) {
        self.world.show(self.shown.clone());
    }

    fn next_step(&mut self) -> Result<(), Halt> {
        self.shown.state = AioState::Scanning;
        self.shown.pause_cause = None;
        self.shown.why = "Reading the character".into();
        self.shown.step = None;
        self.shown.rate_per_min = None;
        self.shown.time_left_secs = None;
        self.show();

        self.present()?;
        let plan = self.wait_for(|world| world.look())?.map_err(Halt::stopped)?;
        // The character can change while it is read.
        let me = self.present()?;
        let level = me.level;
        // A level gained since opens a step that waited for one.
        let grown: Vec<String> = self
            .too_weak
            .iter()
            .filter(|(_, weak)| weak.again_at <= level)
            .map(|(title, _)| title.clone())
            .collect();
        for title in grown {
            self.too_weak.remove(&title);
            self.gave_up.retain(|g| g.0 != title);
        }
        if self.no_leveling.as_ref().is_some_and(|(at, ..)| *at != level) {
            self.no_leveling = None;
        }
        self.notice_strength(&me);
        self.remembered_waits(&plan, &me);

        let open = |title: &str| !self.gave_up.iter().any(|(t, ..)| t == title);
        let ready: Vec<&Step> = plan.steps.iter().filter(|s| playable(s).is_some()).collect();
        // A story waiting for levels makes the level goal go first.
        let story_waits = ready.iter().any(|s| {
            matches!(playable(s), Some(Play::Story { .. })) && self.too_weak.contains_key(&s.title)
        });
        let levels = ready
            .iter()
            .filter(|s| story_waits && matches!(playable(s), Some(Play::Farm(Need::Xp, _))));
        let step = match levels.chain(&ready).find(|s| open(&s.title)) {
            Some(step) => *step,
            None => {
                // What is too strong now is as strong at the end of the plan.
                let second = ready.iter().find(|s| {
                    !self.too_weak.contains_key(&s.title)
                        && self.gave_up.iter().any(|(t, _, again)| *again && *t == s.title)
                });
                let Some(step) = second.copied() else {
                    if let Some(leveling) = self.leveling(&plan) {
                        return self.level_up_for(&plan, &leveling, level);
                    }
                    self.list(&plan, None);
                    // With one thing left and it too strong, that is why the run ends.
                    let only = match ready.as_slice() {
                        [step] if self.too_weak.contains_key(&step.title) => {
                            self.gave_up.iter().find(|g| g.0 == step.title).map(|g| format!("{}: {}.", g.0, g.1))
                        }
                        _ => None,
                    };
                    let mut why = only.unwrap_or_else(|| {
                        if self.shown.skipped.is_empty() {
                            "Nothing is left to do.".into()
                        } else {
                            "Nothing is left that this version can do. See Skipped for now.".into()
                        }
                    });
                    if let Some((_, _, failed)) = &self.no_leveling {
                        why.push_str(&format!(" Leveling up did not work: {failed}."));
                    }
                    return Err(Halt { state: AioState::Finished, cause: None, why });
                };
                for gave_up in &mut self.gave_up {
                    if gave_up.0 == step.title {
                        gave_up.2 = false;
                    }
                }
                step
            }
        };
        self.list(&plan, Some(&step.title));
        // Gold is left alone while it is what the step collects, or what a class may cost.
        if !matches!(playable(step), Some(Play::Farm(Need::Gold, _) | Play::Class)) && self.gear_trip(&me)? {
            // Stronger now, so the plan is looked at again.
            return Ok(());
        }
        self.shown.why = step.why.join(". ");
        let gave_up = match playable(step) {
            None => return Ok(()),
            Some(Play::Class) => self.play_class(step)?,
            Some(Play::Farm(need, target)) => self.play_step(&step.title, need, target)?,
            Some(Play::Reputation { id, rank }) => self.play_reputation(&step.title, id, rank)?,
            Some(Play::Story { slot, step: goal }) => self.play_story(&step.title, slot, goal)?,
        };
        if let Some(reason) = gave_up {
            match self.gave_up.iter_mut().find(|g| g.0 == step.title) {
                Some(known) => known.1 = reason,
                None => self.gave_up.push((step.title.clone(), reason, true)),
            }
        } else {
            self.gave_up.retain(|g| g.0 != step.title);
        }
        // The game needs a moment to show what changed.
        self.world.rest(TICK);
        Ok(())
    }

    /// Clears what was put off as too strong once the character is clearly stronger. True when so.
    fn notice_strength(&mut self, me: &Me) -> bool {
        let Some(worn) = self.world.gear() else { return false };
        let now = Strength { level: me.level, max_hp: worn.max_hp, gear: worn.gear() };
        let mut gained = false;
        self.world.sight(&me.login, &mut |_, memory| {
            let (changed, stronger) = memory.stronger(now);
            gained |= stronger;
            changed
        });
        if gained {
            self.world.note("The character is clearly stronger, so what was too strong is tried again.");
            let weak: HashSet<String> = self.too_weak.drain().map(|(title, _)| title).collect();
            self.gave_up.retain(|g| !weak.contains(&g.0));
            self.no_leveling = None;
        }
        gained
    }

    /// The worn pieces that can be brought up now, when one of them is worth a trip.
    fn gear_wants(&mut self, me: &Me) -> Vec<Want> {
        if self.no_buying || me.gold / gear::SHARE <= 0 {
            return Vec::new();
        }
        let Some(worn) = self.world.gear() else { return Vec::new() };
        let level = i32::try_from(me.level).unwrap_or(i32::MAX);
        let (mut wants, missing) = gear::wanted(Facts::shipped(), &worn, level);
        for none in missing {
            if self.gear_unproven.insert(none.pattern) {
                self.world.note(&format!("The gear is not enhanced: {}.", none.why));
            }
        }
        wants.retain(|want| {
            let early = self.gear_next.get(&(want.shop, want.slot)).is_some_and(|next| level < *next);
            // A piece that waited for gold goes back once there is enough, whatever else waits.
            let open = match self.gear_waits_for.get(&(want.shop, want.slot)) {
                Some(enough) => me.gold >= *enough,
                None => !self.gear_visited.contains(&(want.shop, me.level)),
            };
            !early && open
        });
        if !wants.iter().any(|want| want.due) || !self.may_enhance() {
            return Vec::new();
        }
        wants
    }

    /// Asked again before each shop and each purchase. The log says no once.
    fn may_enhance(&mut self) -> bool {
        let may = self.world.may_enhance();
        if !may && !self.gear_refused {
            self.gear_refused = true;
            self.world.note(NOT_ENHANCED);
        }
        may
    }

    /// Brings the worn gear up between two runs. True when the character went to a shop.
    fn gear_trip(&mut self, me: &Me) -> Result<bool, Halt> {
        let wants = self.gear_wants(me);
        if wants.is_empty() {
            return Ok(false);
        }
        let mut left = me.gold / gear::SHARE;
        let mut shops: Vec<(i32, String)> = Vec::new();
        for want in &wants {
            if !shops.iter().any(|(shop, _)| *shop == want.shop) {
                shops.push((want.shop, want.map.clone()));
            }
        }
        for (shop, map) in shops {
            self.check_stop()?;
            if !self.may_enhance() {
                return Ok(true);
            }
            self.gear_visited.insert((shop, me.level));
            // Only this visit's shortfalls wait for gold.
            self.gear_waits_for.retain(|(at, _), _| *at != shop);
            self.tell(format!("Going to the enhancement shop in {map}"));
            let items = match self.world.open_shop(shop, &map) {
                Ok(items) => items,
                Err(why) => {
                    self.check_stop()?;
                    self.world.note(&format!("Skipped the enhancement shop in {map}: {why}."));
                    continue;
                }
            };
            for want in wants.iter().filter(|want| want.shop == shop) {
                self.check_stop()?;
                self.present()?;
                let player = crate::engine::enhance::Player {
                    level: i32::try_from(me.level).unwrap_or(i32::MAX),
                    member: me.member,
                };
                let order = match gear::choose(Facts::shipped(), want, &items, player, left) {
                    Choice::Buy(order) => order,
                    Choice::Nothing(why) => {
                        match gear::next_level(Facts::shipped(), want, &items, player) {
                            Some(next) => {
                                self.gear_next.insert((shop, want.slot), next);
                                self.world.note(&format!("Not enhanced: {why} before level {next}."));
                            }
                            None => self.world.note(&format!("Not enhanced: {why}.")),
                        }
                        continue;
                    }
                    Choice::Short(price) => {
                        self.world.note(&format!(
                            "The {} waits: {price} gold is more than a quarter of the gold in hand.",
                            want.word
                        ));
                        // At least what there was, so the next look can't go straight back.
                        self.gear_waits_for.insert((shop, want.slot), price.saturating_mul(gear::SHARE).max(me.gold));
                        continue;
                    }
                };
                if !self.may_enhance() {
                    return Ok(true);
                }
                self.tell(order.line());
                match self.world.enhance(&order) {
                    Ok(()) => left -= order.listing.cost,
                    Err(Oops::Skip(why)) => {
                        self.check_stop()?;
                        self.world.note(&format!("Skipped the enhancement shop in {map}: {why}."));
                        // One failure per shop and level, whatever waited for gold before it.
                        self.gear_visited.insert((shop, me.level));
                        break;
                    }
                    Err(Oops::Stop(why)) => {
                        self.no_buying = true;
                        self.world.note(&format!("No more enhancements are bought in this run: {why}."));
                        return Ok(true);
                    }
                }
            }
        }
        Ok(true)
    }

    /// Says what is being done, in the panel and in the log.
    fn tell(&mut self, line: String) {
        self.world.note(&line);
        self.shown.state = AioState::Running;
        self.shown.pause_cause = None;
        self.shown.why = line;
        self.show();
    }

    /// Goals an earlier run found too strong wait for the same level in this one.
    fn remembered_waits(&mut self, plan: &Plan, me: &Me) {
        let mut waits = Vec::new();
        self.world.sight(&me.login, &mut |_, memory| {
            for step in plan.steps.iter().filter(|s| playable(s).is_some()) {
                if let Some((until, why)) = memory.waiting(&step.title, me.level) {
                    waits.push((step.title.clone(), until, why.to_owned()));
                }
            }
            false
        });
        for (title, again_at, why) in waits {
            if !self.too_weak.contains_key(&title) && !self.gave_up.iter().any(|g| g.0 == title) {
                self.too_weak.insert(title.clone(), TooWeak { again_at, level_for: true });
                self.gave_up.push((title, why, true));
            }
        }
    }

    /// The leveling that opens the next step that only waits for a stronger character.
    fn leveling(&self, plan: &Plan) -> Option<Leveling> {
        // The player's own level goal uses the same spots and already failed there.
        let failed = self.no_leveling.as_ref().is_some_and(|(_, times, _)| *times >= LEVELING_TRIES)
            || plan.steps.iter().any(|s| {
                matches!(playable(s), Some(Play::Farm(Need::Xp, _))) && self.gave_up.iter().any(|g| g.0 == s.title)
            });
        if failed {
            return None;
        }
        plan.steps
            .iter()
            .filter(|s| playable(s).is_some())
            .filter_map(|s| self.too_weak.get(&s.title).filter(|w| w.level_for).map(|w| (w.again_at, s)))
            .min_by_key(|(until, _)| *until)
            .map(|(until, step)| Leveling {
                title: leveling_title(until, &step.title),
                until,
                waiting: step.title.clone(),
            })
    }

    fn level_up_for(&mut self, plan: &Plan, leveling: &Leveling, level: u32) -> Result<(), Halt> {
        self.list(plan, Some(&leveling.title));
        self.shown.next.insert(0, leveling.waiting.clone());
        self.shown.next.truncate(MAX_NEXT);
        let why = self.gave_up.iter().find(|g| g.0 == leveling.waiting).map(|g| g.1.clone());
        self.shown.why = why.unwrap_or_default();
        self.leveling_for = Some((leveling.waiting.clone(), self.world.now()));
        let failed = self.play_step(&leveling.title, Need::Xp, i64::from(leveling.until));
        self.leveling_for = None;
        if let Some(why) = failed? {
            let times = self.no_leveling.as_ref().map_or(0, |(_, times, _)| *times);
            self.no_leveling = Some((level, times + 1, why));
        }
        self.world.rest(TICK);
        Ok(())
    }

    /// Whether the leveling between the goals has lost its point: the goal it is for is gone or
    /// paused, or another one can go on.
    fn leveling_is_over(&mut self) -> bool {
        let now = self.world.now();
        let Some((waiting, looked)) = &mut self.leveling_for else { return false };
        if now.saturating_sub(*looked) < LOOK_AGAIN {
            return false;
        }
        *looked = now;
        let waiting = waiting.clone();
        let Some(Ok(plan)) = self.world.look() else { return false };
        let mut ready = plan.steps.iter().filter(|s| playable(s).is_some());
        let still = ready.clone().any(|s| s.title == waiting);
        !still || ready.any(|s| !self.gave_up.iter().any(|g| g.0 == s.title))
    }

    /// Writes what comes next, what is done and what is skipped, with the reasons.
    fn list(&mut self, plan: &Plan, current: Option<&str>) {
        let mut skipped = Vec::new();
        let mut next = Vec::new();
        for step in &plan.steps {
            if Some(step.title.as_str()) == current {
                continue;
            }
            let skip = |reason: String, again| Skipped { title: step.title.clone(), reason, again };
            if let Some((_, reason, again)) = self.gave_up.iter().find(|g| g.0 == step.title) {
                skipped.push(skip(reason.clone(), *again));
                continue;
            }
            match &step.state {
                State::Unsure(why) | State::Blocked(why) => skipped.push(skip(why.join(". "), false)),
                State::Ready if playable(step).is_none() => skipped.push(skip(NOT_YET.into(), false)),
                State::Ready => next.push(step.title.clone()),
            }
        }
        // What was tried and failed comes first, so the end of a long list never hides it.
        skipped.sort_by_key(|s| !self.gave_up.iter().any(|g| g.0 == s.title));
        self.shown.skipped_more = skipped.len().saturating_sub(MAX_SKIPPED);
        skipped.truncate(MAX_SKIPPED);
        if next.is_empty()
            && let Some(leveling) = self.leveling(plan).filter(|l| Some(l.title.as_str()) != current)
        {
            next.push(leveling.title);
        }
        next.truncate(MAX_NEXT);
        self.shown.skipped = skipped;
        self.shown.next = next;
        self.shown.done = plan.done.clone();
    }

    fn check_stop(&self) -> Result<(), Halt> {
        self.world.stop_asked().map_or(Ok(()), |why| Err(Halt::stopped(why)))
    }

    /// Waits for something the game loads.
    fn wait_for<T>(&self, get: impl Fn(&W) -> Option<T>) -> Result<T, Halt> {
        let from = self.world.now();
        loop {
            self.check_stop()?;
            if let Some(found) = get(self.world) {
                return Ok(found);
            }
            if self.world.now() - from >= LOADING_LIMIT {
                return Err(if self.world.me().is_none() {
                    Halt::paused(PauseCause::LoggedOut, "The game is logged out. Log in, then press Start.")
                } else {
                    Halt::stopped("The game did not finish loading the character. Press Start to try again.")
                });
            }
            self.world.rest(TICK);
        }
    }

    /// The character, once it is in the game and still the same one.
    fn present(&self) -> Result<Me, Halt> {
        let me = self.wait_for(|world| world.me())?;
        self.same(&me)?;
        Ok(me)
    }

    fn same(&self, me: &Me) -> Result<(), Halt> {
        if me.login == self.login {
            Ok(())
        } else {
            Err(Halt::stopped("Another character logged in. Press Start to go on with it."))
        }
    }

    /// The best spot now. Rates seen in this session count more than the table.
    fn pick(&self, playing: &Playing<'_>, me: &Me, refused: &HashSet<String>) -> Option<&'a Spot> {
        let who = Fighter { level: me.level, member: me.member };
        let mut spots = self.book.ranked(playing.need, who);
        // A stable sort, so spots without a rate keep the table's order.
        spots.sort_by_key(|s| std::cmp::Reverse(self.pays(s, playing.need, me.level)));
        spots.retain(|s| !refused.contains(&s.id));
        spots
            .iter()
            .find(|s| !playing.avoid.contains(&s.id))
            .or_else(|| spots.first())
            .copied()
    }

    /// The spot to go to, past those the character is too weak for. `Err` says why all of them
    /// are too strong, `Ok(None)` that no spot is known.
    fn pick_winnable(&self, playing: &Playing<'_>, me: &Me) -> Result<Option<&'a Spot>, String> {
        let mut refused = playing.beyond.clone();
        let mut why = playing.too_strong.clone();
        let who = Fighter { level: me.level, member: me.member };
        let spots = self.book.ranked(playing.need, who);
        self.world.sight(&me.login, &mut |room, memory| {
            let own_hp = room.map_or(0, |room| room.max_hp);
            for spot in &spots {
                let places = [(spot.map.as_str(), spot.monsters.as_slice())];
                if let Some(reason) = memory.beyond_at(&spot.name(), &places, me.level, own_hp, None) {
                    refused.insert(spot.id.clone());
                    why.get_or_insert(reason);
                }
            }
            false
        });
        let open: HashSet<&str> =
            spots.iter().map(|s| s.id.as_str()).filter(|id| !refused.contains(*id)).collect();
        match why {
            Some(why) if open.is_empty() && !spots.is_empty() => Err(why),
            _ => Ok(self.pick(playing, me, &refused)),
        }
    }

    /// One look at the fight, and why it can't be won.
    fn look_at_fight(
        &self,
        login: &str,
        fight: &mut Fight,
        round: Round,
        name: &str,
        places: &[Place<'_>],
    ) -> Option<String> {
        let mut why = None;
        self.world.sight(login, &mut |room, memory| {
            let (changed, found) = fight.look(memory, room, round, name, places);
            why = found;
            changed
        });
        why
    }

    fn live(&self, id: &str, need: Need, level: u32) -> Option<i64> {
        self.live
            .get(id)
            .filter(|l| level.abs_diff(l.level) <= LIVE_RATE_LEVELS)
            .map(|l| match need {
                Need::Xp => l.xp,
                Need::Gold => l.gold,
            })
    }

    /// `None` sorts below every rate: an unmeasured spot is used only when no measured one fits.
    fn pays(&self, spot: &Spot, need: Need, level: u32) -> Option<i64> {
        self.live(&spot.id, need, level).or_else(|| spot.rate(need).map(i64::from))
    }

    /// Puts a step off until the character has level `until`, and gives the reason to show.
    /// Without one, leveling up is not worth it for this step.
    fn put_off(&mut self, title: &str, me: &Me, until: Option<u32>, why: &str) -> String {
        let again_at = until.unwrap_or(me.level + TRY_AGAIN);
        self.too_weak.insert(title.to_owned(), TooWeak { again_at, level_for: until.is_some() });
        let Some(until) = until else {
            return format!("{why}. Leveling up does not change that");
        };
        let why = format!("{why}. It waits for level {until}");
        self.world.sight(&me.login, &mut |_, memory| {
            memory.wait(title, me.level, until, &why);
            true
        });
        why
    }

    /// Puts a step off until the character can do `chain`, or with none, a few levels up.
    fn wait_for_level(&mut self, title: &str, me: &Me, chain: Option<&QuestChain>, why: &str) -> String {
        let (name, places) = chain.map_or((title, Vec::new()), |c| (c.name.as_str(), places(c)));
        let mut until = None;
        self.world.sight(&me.login, &mut |room, memory| {
            until = memory.opens_at(name, &places, me.level, room.map_or(0, |room| room.max_hp));
            false
        });
        self.put_off(title, me, until, why)
    }

    /// Plays one step. `Some` is why it was given up.
    fn play_step(&mut self, title: &str, need: Need, target: i64) -> Result<Option<String>, Halt> {
        let mut playing = Playing {
            title,
            need,
            target,
            since: self.world.now(),
            try_no: 1,
            avoid: HashSet::new(),
            compare: Compare::Open,
            beyond: HashSet::new(),
            too_strong: None,
        };
        loop {
            let me = self.present()?;
            if playing.reached(&me) {
                return Ok(None);
            }
            if need == Need::Xp && self.gear_trip(&me)? {
                let me = self.present()?;
                if self.notice_strength(&me) {
                    playing.beyond.clear();
                    playing.too_strong = None;
                    if self.leveling_for.is_some() {
                        // What it levels up for may be open now.
                        return Ok(None);
                    }
                }
                continue;
            }
            let spot = match self.pick_winnable(&playing, &me) {
                Ok(Some(spot)) => spot,
                Ok(None) => return Ok(Some(format!("no farm spot is known for level {}", me.level))),
                Err(why) if need == Need::Xp => {
                    // Leveling up is what it can't do. A level gained elsewhere opens it.
                    let weak = TooWeak { again_at: me.level + 1, level_for: false };
                    self.too_weak.insert(title.to_owned(), weak);
                    return Ok(Some(format!("{why}. It comes back at a higher level")));
                }
                Err(why) => return Ok(Some(self.wait_for_level(title, &me, None, &why))),
            };
            self.world.start(spot).map_err(Halt::stopped)?;
            let login = me.login.clone();
            let mut meter = Meter::default();
            let level = me.level;
            let leg = self.farm(&mut playing, spot, me, &mut meter);
            // Whatever ended the time here, the run must not go on without the loop.
            let left = self.leave();
            if need == Need::Gold {
                self.world.took(&login, Counted::Gold, meter.gold, meter.played);
            }
            // A spot that paid is never refused at this level again.
            let paid = meter.xp.saturating_add(meter.gold);
            if paid > 0 {
                let (name, played) = (spot.name(), meter.played);
                self.world.sight(&login, &mut |_, memory| {
                    memory.farm_paid(&name, level, played, paid);
                    true
                });
            }
            match leg? {
                Leg::Reached => {
                    left?;
                    return Ok(None);
                }
                Leg::Move => {}
                // Not a try: nothing was wrong with the way there.
                Leg::Beyond(why) => {
                    playing.beyond.insert(spot.id.clone());
                    playing.too_strong = Some(why);
                }
                Leg::Stuck(reason) => {
                    playing.avoid.insert(spot.id.clone());
                    if playing.try_no >= TRIES {
                        left?;
                        return Ok(Some(reason));
                    }
                    playing.try_no += 1;
                }
            }
            left?;
        }
    }

    /// Ends the run and waits until it is over.
    fn leave(&self) -> Result<(), Halt> {
        if matches!(self.world.run(), RunNow::Ended { .. }) {
            return Ok(());
        }
        self.world.end("AIO Beast is done here.");
        let from = self.world.now();
        while !matches!(self.world.run(), RunNow::Ended { .. }) {
            if self.world.now() - from >= LOADING_LIMIT {
                return Err(Halt::stopped("The last run did not end. Press Stop, then Start."));
            }
            self.world.rest(TICK);
        }
        Ok(())
    }

    fn farm(
        &mut self,
        playing: &mut Playing<'_>,
        spot: &Spot,
        start: Me,
        meter: &mut Meter,
    ) -> Result<Leg, Halt> {
        meter.mark();
        let mut last = start;
        let mut seen_at = self.world.now();
        let mut quiet = Duration::ZERO;
        let (mut deaths_seen, mut deaths_in_a_row, mut passes_seen) = (0, 0, 0);
        let (name, mut fight) = (spot.name(), Fight::default());
        let places = [(spot.map.as_str(), spot.monsters.as_slice())];
        self.publish(playing, spot, &last, meter);
        loop {
            self.world.rest(TICK);
            self.check_stop()?;
            let now = self.world.now();
            let passed = now.saturating_sub(seen_at);
            seen_at = now;

            let (deaths, passes, paused) = match self.world.run() {
                RunNow::Going { deaths, passes, paused, .. } => (deaths, passes, paused),
                RunNow::Ended { outcome, reason, step_failed } => {
                    return self.ended(outcome, reason, step_failed);
                }
            };
            let Some(me) = self.world.me() else {
                // The run logs in again by itself, and ends if it can't.
                self.wait_shown(PauseCause::LoggedOut, "The game is logged out. The run is logging in again.");
                continue;
            };
            self.same(&me)?;
            if paused {
                self.wait_shown(PauseCause::Player, "The bot is paused.");
                last = me;
                continue;
            }

            let level_up = me.level != last.level;
            let gained = level_up || me.xp > last.xp || me.gold > last.gold;
            meter.add(passed, &last, &me);
            last = me;
            if gained || passes != passes_seen {
                quiet = Duration::ZERO;
            } else {
                quiet += passed;
            }
            passes_seen = passes;
            deaths_in_a_row = if gained { 0 } else { deaths_in_a_row };
            deaths_in_a_row += deaths.saturating_sub(deaths_seen);
            let round = Round { level: last.level, gained, died: u64::from(deaths.saturating_sub(deaths_seen)) };
            deaths_seen = deaths;
            self.publish(playing, spot, &last, meter);

            if playing.reached(&last) || self.leveling_is_over() {
                return Ok(Leg::Reached);
            }
            if level_up && playing.need == Need::Xp && !self.gear_wants(&last).is_empty() {
                return Ok(Leg::Move);
            }
            if let Some(why) = self.look_at_fight(&last.login, &mut fight, round, &name, &places) {
                return Ok(Leg::Beyond(why));
            }
            if deaths_in_a_row >= DEATHS_IN_A_ROW {
                return Ok(Leg::Stuck(format!("died {deaths_in_a_row} times in a row at {}", spot.label())));
            }
            if quiet >= STUCK_AFTER {
                return Ok(Leg::Stuck(format!(
                    "no XP, gold or quest progress for {} minutes at {}",
                    STUCK_AFTER.as_secs() / 60,
                    spot.label()
                )));
            }
            // Gold alone never finishes a level step, nor XP a gold step.
            if meter.measured() >= RATE_WINDOW && meter.rate(playing.need) == Some(0) {
                return Ok(Leg::Stuck(format!(
                    "no {} for {} minutes at {}",
                    if playing.need == Need::Xp { "XP" } else { "gold" },
                    RATE_WINDOW.as_secs() / 60,
                    spot.label()
                )));
            }
            if self.better_elsewhere(playing, spot, &last, meter, level_up) {
                return Ok(Leg::Move);
            }
        }
    }

    /// Whether to leave for another spot: at a level-up, or when this one pays under half of
    /// what the table says.
    fn better_elsewhere(
        &mut self,
        playing: &mut Playing<'_>,
        spot: &Spot,
        me: &Me,
        meter: &Meter,
        level_up: bool,
    ) -> bool {
        let full = meter.measured() >= RATE_WINDOW;
        if full && let (Some(xp), Some(gold)) = (meter.rate(Need::Xp), meter.rate(Need::Gold)) {
            self.live.insert(spot.id.clone(), Live { xp, gold, level: me.level });
        }
        let other = |player: &Self, playing: &Playing<'_>| {
            matches!(player.pick_winnable(playing, me), Ok(Some(best)) if best.id != spot.id)
        };
        if level_up {
            playing.compare = Compare::Open;
            return other(self, playing);
        }
        if !full {
            return false;
        }
        match playing.compare {
            Compare::Settled => false,
            Compare::Trying => {
                playing.compare = Compare::Settled;
                other(self, playing) && self.seen_better(playing, spot, me)
            }
            Compare::Open => {
                let slow = match (self.live(&spot.id, playing.need, me.level), spot.rate(playing.need)) {
                    (Some(live), Some(table)) => live * 2 < i64::from(table),
                    _ => false,
                };
                let go = slow && other(self, playing);
                if go {
                    playing.compare = Compare::Trying;
                }
                go
            }
        }
    }

    /// Whether the best pick was measured in this session, so going there is going back.
    fn seen_better(&self, playing: &Playing<'_>, spot: &Spot, me: &Me) -> bool {
        matches!(self.pick_winnable(playing, me), Ok(Some(best))
            if best.id != spot.id && self.live(&best.id, playing.need, me.level).is_some())
    }

    fn ended(&self, outcome: RunOutcome, reason: String, step_failed: bool) -> Result<Leg, Halt> {
        use RunOutcome as O;
        let logged_out = || {
            // Our own login check words it so (`engine::relogin`).
            let cause = if reason.contains("is offline") { PauseCause::ServerDown } else { PauseCause::LoggedOut };
            Halt::paused(cause, format!("{reason} Press Start to go on."))
        };
        match outcome {
            O::StoppedByOwner | O::NeedsYou | O::Refused => Err(Halt::stopped(reason)),
            O::StoppedByRule if !step_failed => Err(Halt::stopped(reason)),
            O::Disconnected | O::RouteDown | O::LoginFailed => Err(logged_out()),
            // A lost connection makes every wait run out, which is not the step's fault.
            _ if self.world.me().is_none() => Err(logged_out()),
            _ => Ok(Leg::Stuck(reason)),
        }
    }

    fn wait_shown(&mut self, cause: PauseCause, why: &str) {
        if self.shown.pause_cause != Some(cause) {
            self.shown.state = AioState::Paused;
            self.shown.pause_cause = Some(cause);
            self.shown.why = why.into();
            self.shown.time_left_secs = None;
            self.show();
        }
    }

    fn publish(&mut self, playing: &Playing<'_>, spot: &Spot, me: &Me, meter: &Meter) {
        let rate = meter.rate(playing.need);
        let left = match playing.need {
            Need::Gold => Some(playing.target - me.gold),
            // What later levels need is not known.
            Need::Xp if playing.target == i64::from(me.level) + 1 => me.xp_needed.map(|n| n - me.xp),
            Need::Xp => None,
        };
        self.shown.time_left_secs = match (rate, left) {
            (Some(rate), Some(left)) if rate > 0 => u64::try_from(left.max(0) * 60 / rate).ok(),
            _ => None,
        };
        self.shown.state = AioState::Running;
        self.shown.pause_cause = None;
        self.shown.why = format!("Farming at {}", spot.label());
        self.shown.rate_per_min = rate;
        self.shown.step = Some(StepNow {
            title: playing.title.into(),
            unit: match playing.need {
                Need::Xp => Unit::Level,
                Need::Gold => Unit::Gold,
            },
            now: playing.count(me),
            target: playing.target,
            xp_now: me.xp,
            xp_needed: me.xp_needed,
            points_now: None,
            points_needed: None,
            spot: spot.label(),
            spot_measured: spot.measured.is_some(),
            try_no: playing.try_no,
            running_secs: self.world.now().saturating_sub(playing.since).as_secs(),
        });
        self.show();
    }
}

/// Starts the loaded chain the way whoever pressed Start is allowed to. It is asked again for
/// every run, so a right taken away in the middle ends the plan at the next start.
pub trait Caller: Send + Sync {
    fn start(&self, bot: &Arc<Bot>, hold_back: Rights) -> Result<(), String>;

    fn start_class(&self, bot: &Arc<Bot>, hold_back: Rights, class: Option<&super::classes::ClassStart>) -> Result<(), String>;

    /// Starts one library script the same way, if `still` says so when it is ready to run.
    fn script(
        &self,
        bot: &Arc<Bot>,
        start: &SkuaStart,
        still: &dyn Fn() -> bool,
    ) -> Result<(), String>;

    /// Why this caller may not start library scripts at all.
    fn no_scripts(&self) -> Option<&'static str>;

    /// Whether this caller's plan may buy enhancements right now.
    fn may_enhance(&self) -> bool;
}

/// The player, from the window.
pub struct OwnerCaller;

impl Caller for OwnerCaller {
    fn start(&self, bot: &Arc<Bot>, hold_back: Rights) -> Result<(), String> {
        self.start_class(bot, hold_back, None)
    }

    fn start_class(&self, bot: &Arc<Bot>, hold_back: Rights, class: Option<&super::classes::ClassStart>) -> Result<(), String> {
        bot.start_bot_as(Starter {
            class,
            origin: RunOrigin::Owner,
            by: IssuedBy::Owner,
            withheld: hold_back,
            still: None,
        })
    }

    fn script(
        &self,
        bot: &Arc<Bot>,
        start: &SkuaStart,
        still: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        start_skua_script_wanted(bot, start, RunOrigin::Owner, still).map(drop)
    }

    fn no_scripts(&self) -> Option<&'static str> {
        None
    }

    fn may_enhance(&self) -> bool {
        true
    }
}

/// Logged once when an agent's plan may not buy enhancements.
pub(crate) const NOT_ENHANCED: &str = "An assistant started this plan, so gear is not enhanced.";

/// Shown after the owner's own Stop.
pub(crate) const STOPPED: &str = "You pressed Stop. Press Start to go on from a fresh scan.";

#[derive(Default)]
struct Shared {
    snapshot: Mutex<AioSnapshot>,
    /// Why the plan has to end, once something asked it to.
    stop: Mutex<Option<String>>,
    active: AtomicBool,
    starts: std::sync::atomic::AtomicU64,
    /// On while the character is on a gear trip and may go on with it.
    trip: AtomicBool,
    /// The outfit a rank run took off, until it is back on. A later Start on the same character
    /// puts it back before any class step.
    outfit: Mutex<Option<class::Outfit>>,
    /// On while a pending outfit is being put on, so a new plan waits for it.
    restoring: AtomicBool,
    /// Threads waiting to put a pending outfit back on.
    outfit_threads: std::sync::atomic::AtomicU32,
}

impl Shared {
    fn show(&self, mut next: AioSnapshot) {
        let mut now = self.snapshot.lock();
        next.seq = now.seq;
        if *now != next {
            next.seq += 1;
            *now = next;
        }
    }
}

/// Frees the runner however its thread ends.
struct Busy(Arc<Shared>);

impl Drop for Busy {
    fn drop(&mut self) {
        let mut last = self.0.snapshot.lock().clone();
        if last.active {
            last.active = false;
            last.state = AioState::Stopped;
            last.why = "AIO Beast stopped because of an error. Press Start to go on.".into();
            last.step = None;
            self.0.show(last);
        }
        self.0.active.store(false, Ordering::Release);
    }
}

/// AIO Beast on one tab.
#[derive(Default)]
pub struct AioRunner {
    shared: Arc<Shared>,
}

impl AioRunner {
    pub fn snapshot(&self) -> AioSnapshot {
        self.shared.snapshot.lock().clone()
    }

    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Acquire)
    }

    /// Plays the plan of the character that is logged in, from a fresh scan.
    pub fn start(&self, bot: &Arc<Bot>, caller: Box<dyn Caller>) -> Result<(), String> {
        let book = SpotBook::shipped()?;
        let login = login_of(bot).ok_or("Log in first, then press Start.")?;
        if bot.runner.is_running() || crate::script_library::skua::cs_running(bot) {
            return Err("A script is running. Stop it first, then press Start.".into());
        }
        if self.shared.active.swap(true, Ordering::AcqRel) {
            return Err("AIO Beast is already running.".into());
        }
        self.shared.starts.fetch_add(1, Ordering::AcqRel);
        let busy = Busy(self.shared.clone());
        *self.shared.stop.lock() = None;
        self.shared.show(AioSnapshot {
            state: AioState::Scanning,
            active: true,
            why: "Reading the character".into(),
            ..AioSnapshot::default()
        });
        let (bot, shared) = (Arc::downgrade(bot), self.shared.clone());
        std::thread::Builder::new()
            .name("grimlite-aio".into())
            .spawn(move || {
                let _busy = busy;
                let library = crate::script_library::default_library_root();
                let dir = crate::script_library::item_index::data_dir_for(&library);
                // The window says which goals need the lists; the others play without them.
                let facts = match WikiFacts::load_or_wiki(&dir) {
                    Ok((facts, _)) => facts,
                    Err(why) => {
                        shared.show(AioSnapshot { state: AioState::Stopped, why, ..AioSnapshot::default() });
                        return;
                    }
                };
                let world = BotWorld {
                    login: login.clone(),
                    data: OnceLock::new(),
                    bot,
                    shared,
                    caller,
                    facts,
                    story_dirs: (dir, library),
                    stories: OnceLock::new(),
                    began: Instant::now(),
                    run_id: Mutex::new(None),
                    times: Kept::default(),
                    class_coins: Mutex::new(None),
                };
                world.wait_for_restore();
                let played = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    Player::new(&world, book, login).play();
                }));
                if played.is_err() {
                    world.after_panic();
                }
            })
            .map(drop)
            .map_err(|e| format!("AIO Beast could not start: {e}"))
    }

    /// Tells the plan to end, whether or not one of its runs is going. The first reason is kept.
    pub(crate) fn ask_stop(&self, why: &str) {
        if self.is_active() {
            self.shared.stop.lock().get_or_insert_with(|| why.into());
            self.shared.trip.store(false, Ordering::Release);
        }
    }

    /// As if a plan were being played, between two of its runs.
    #[cfg(test)]
    pub(crate) fn between_runs(&self) {
        self.shared.active.store(true, Ordering::Release);
        *self.shared.stop.lock() = None;
    }

    #[cfg(test)]
    pub(crate) fn asked_to_stop(&self) -> Option<String> {
        self.shared.stop.lock().clone()
    }

    /// Ends the plan and the run it started.
    pub fn stop(&self, bot: &Bot) {
        if self.is_active() {
            bot.stop_bot_because(RunOutcome::StoppedByOwner, "AIO Beast was stopped.");
        }
    }
}

/// The login of the character the tab is logged in as.
pub(crate) fn login_of(bot: &Bot) -> Option<String> {
    bot.read_player(|p| {
        let login = p.username.trim().to_lowercase();
        (p.logged_in && !login.is_empty()).then_some(login)
    })
}

/// The game sends some numbers as text.
fn whole(value: &serde_json::Value) -> Option<i64> {
    match value {
        serde_json::Value::String(text) => text.trim().parse().ok(),
        other => other.as_i64().or_else(|| other.as_f64().map(|n| n as i64)),
    }
}

/// Whether a run ended on a failed step of its own, which another spot or route can get past. A
/// refusal (a right taken back, a consumption not allowed) is not one: it stops the plan.
fn step_failed(progress: &crate::engine::progress::ProgressSnapshot) -> bool {
    progress.failure.is_some() && !progress.denied
}

/// A run that ended, as the loop needs to know it.
fn ended(outcome: RunOutcome, reason: String, step_failed: bool) -> RunNow {
    RunNow::Ended { outcome, reason, step_failed: step_failed && outcome == RunOutcome::StoppedByRule }
}

const OTHER_SCRIPT: &str = "Another script was started, so AIO Beast stopped.";

fn last_run(bot: &Arc<Bot>) -> Option<String> {
    bot.runner.runs().last().map(|run| run.run_id)
}

/// The run as it is now. Its deaths come from its own record, which counts them for a script
/// too: the progress only knows the steps of our own runner.
fn going(bot: &Bot, run: &ActiveRun) -> RunNow {
    let progress = bot.progress.snapshot();
    RunNow::Going {
        deaths: run.deaths(),
        passes: finished_passes(progress.pass),
        line: progress.line,
        paused: bot.runner.is_paused(),
    }
}

/// The deaths a plan sees in the run going on now.
#[cfg(test)]
pub(crate) fn deaths_seen(bot: &Bot) -> Option<u32> {
    match going(bot, &*bot.runner.runs().current()?) {
        RunNow::Going { deaths, .. } => Some(deaths),
        _ => None,
    }
}

struct BotWorld {
    login: String,
    data: OnceLock<Result<crate::script_library::data::RefData, String>>,
    bot: Weak<Bot>,
    shared: Arc<Shared>,
    caller: Box<dyn Caller>,
    facts: WikiFacts,
    /// Where the story book is read from: the data folder and the script library.
    story_dirs: (PathBuf, PathBuf),
    /// Read when the first story is played: it goes through the whole library, and a plan without
    /// stories needs none of it. Without it only the story steps are left out, with this reason.
    stories: OnceLock<Result<StoryBook, String>>,
    began: Instant,
    /// The run this plan started last.
    run_id: Mutex<Option<String>>,
    /// The character's time book, read once.
    times: Kept,
    /// The ACs in hand when the last class run started.
    class_coins: Mutex<Option<i64>>,
}

impl BotWorld {
    /// The character once it is loaded, with its login.
    fn seen(&self) -> Option<(String, Scan)> {
        let bot = self.bot.upgrade()?;
        // A map change unloads the character for a moment, which is no logout, so only here.
        let login = login_of(&bot).filter(|_| bot.read_player(|p| p.loaded))?;
        let seen = scan(&bot.state, &bot.flash()?);
        seen.level.known()?;
        Some((login, seen))
    }

    fn goals(login: &str) -> Result<Goals, String> {
        GoalBook::of_login(login).map(|book| book.goals).map_err(|why| format!("Cannot read the goals: {why}"))
    }

    /// Waits while an outfit left pending by an earlier plan is being put on.
    fn wait_for_restore(&self) {
        let from = Instant::now();
        while self.shared.restoring.load(Ordering::Acquire) && from.elapsed() < LOADING_LIMIT {
            if self.stop_asked().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The loop panicked: its run must not go on alone, and a rank run's outfit goes back on.
    fn after_panic(&self) {
        tracing::error!("AIO Beast: the plan stopped on an internal error");
        self.end("AIO Beast stopped because of an error.");
        let outfit = self.shared.outfit.lock().clone().filter(|o| o.login == self.login);
        if let Some(o) = outfit
            && let Err(why) = self.put_back(&o.login, &o.items, &o.training)
        {
            tracing::warn!("AIO Beast: {why}");
        }
    }
}

/// AIO Beast rests before the next fight when HP is under this percentage.
const REST_BELOW: u8 = 50;

impl BotWorld {
    fn start_compiled(&self, name: &str, chain: CompiledChain) -> Result<(), String> {
        self.launch(name, chain, None)
    }

    fn launch(&self, name: &str, mut chain: CompiledChain, class: Option<(&QuestChain, u64)>) -> Result<(), String> {
        let bot = self.bot.upgrade().ok_or("The tab was closed.")?;
        if self.busy(&bot) {
            return Err(OTHER_SCRIPT.into());
        }
        let before = last_run(&bot);
        chain.config.rest_below = REST_BELOW;
        // Every run of the plan logs in again after a disconnect, as the plan's own waits expect.
        chain.config.auto_relogin = true;
        let start = if let Some((source, ac)) = class {
            let mut start = super::classes::ClassStart::new(&chain.config, &self.login, ac)?;
            let options = Self::goals(&self.login)?.options;
            start.consumption = super::classes::Consumption::from_chain(source, &options);
            Some(start)
        } else { None };
        if let Some(why) = self.stop_asked() { return Err(why); }
        bot.load_quest_chain(name, chain)?;
        match start {
            Some(start) => self.caller.start_class(&bot, start.held, Some(&start))?,
            None => self.caller.start(&bot, HELD_BACK)?,
        }
        if !self.keep_run(&bot, before) || bot.runner.loaded_name() != name {
            return Err(OTHER_SCRIPT.into());
        }
        Ok(())
    }

    /// Starting while something runs answers Ok without starting anything, so look first.
    fn busy(&self, bot: &Arc<Bot>) -> bool {
        bot.runner.is_running() || cs_running(bot)
    }

    /// Remembers the run that just started as this plan's own. False when none did.
    fn keep_run(&self, bot: &Arc<Bot>, before: Option<String>) -> bool {
        let runs = bot.runner.runs();
        let id = runs
            .current()
            .map(|run| run.run_id.clone())
            .or_else(|| runs.last().map(|run| run.run_id).filter(|id| Some(id) != before.as_ref()));
        let started = id.is_some();
        if started {
            *self.run_id.lock() = id;
        }
        started
    }
}

impl World for BotWorld {
    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    fn rest(&self, time: Duration) {
        let until = Instant::now() + time;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() { break; }
            std::thread::sleep(left.min(Duration::from_millis(100)));
            if self.stop_asked().is_some() { break; }
        }
    }

    fn me(&self) -> Option<Me> {
        let bot = self.bot.upgrade()?;
        let login = login_of(&bot)?;
        let mut me = bot.read_player(|p| {
            let level = u32::try_from(p.level).ok().filter(|level| *level > 0)?;
            Some(Me { login, level, member: p.member, xp: p.xp, xp_needed: None, gold: p.gold })
        })?;
        me.xp_needed = bot
            .flash()
            .and_then(|flash| flash.get::<serde_json::Value>("world.myAvatar.objData.intExpToLevel").ok())
            .and_then(|value| whole(&value))
            .filter(|needed| *needed > 0);
        Some(me)
    }

    fn look(&self) -> Option<Result<Plan, String>> {
        let (login, seen) = self.seen()?;
        let goals = match Self::goals(&login) {
            Ok(goals) => goals,
            Err(why) => return Some(Err(why)),
        };
        let seen = if seen.all_classes.known().is_none() && self.read_bank_for_classes(&login, &goals) {
            self.seen()?.1
        } else {
            seen
        };
        let mut plan = plan(&seen, &goals, &self.facts);
        // A book that cannot be opened only means no measured times.
        let _ = self.times.with(&login, || TimeBook::of_login(&login), |times| times.fill(&mut plan, &seen));
        Some(Ok(plan))
    }

    fn sight(&self, login: &str, with: &mut dyn FnMut(Option<&Room>, &mut Memory) -> bool) {
        let room = self.bot.upgrade().and_then(|bot| {
            let mut room = bot.read_player(|p| {
                (!p.map_loading).then(|| Room {
                    map: p.map.clone(),
                    max_hp: p.max_hp,
                    target: p.target_mon_map_id,
                    monsters: Vec::new(),
                })
            })?;
            room.monsters = bot
                .state
                .monsters
                .read()
                .iter()
                .map(|m| Monster {
                    id: m.mon_map_id,
                    name: m.name.clone(),
                    level: m.level,
                    hp: m.hp,
                    max_hp: m.max_hp,
                })
                .collect();
            Some(room)
        });
        let saved = self.times.with(login, || TimeBook::of_login(login), |times| {
            if with(room.as_ref(), &mut times.memory) { times.save() } else { Ok(()) }
        });
        if let Err(why) = saved.flatten() {
            tracing::warn!("AIO Beast: {why}");
        }
    }

    fn took(&self, login: &str, what: Counted, gained: i64, played: Duration) {
        let saved = self.times.with(login, || TimeBook::of_login(login), |book| book.add(what, gained, played));
        if let Err(why) = saved.flatten() {
            tracing::warn!("AIO Beast: {why}");
        }
    }

    fn start(&self, spot: &Spot) -> Result<(), String> {
        self.start_compiled(&format!("AIO Beast: {}", spot.label()), spot.chain()?)
    }

    fn standing(&self, reputation: i32) -> Option<Standing> {
        let rows = self
            .bot
            .upgrade()?
            .flash()?
            .get::<Option<Vec<serde_json::Value>>>("world.myAvatar.factions")
            .ok()??;
        Standing::read(&rows, reputation)
    }

    fn chains(&self, target: &Target) -> Option<Result<Vec<QuestChain>, String>> {
        let (_, seen) = self.seen()?;
        seen.reputations.known()?;
        Some(chains_for(target, &seen, &self.facts))
    }

    fn class_skip(&self, why: &str) {
        if let Some(bot) = self.bot.upgrade() {
            bot.logs.push_script(format!("Skipped a class route. {why}"));
        }
    }

    fn note(&self, line: &str) {
        if let Some(bot) = self.bot.upgrade() {
            bot.logs.push_debug(format!("[AIO Beast] {line}"));
        }
    }

    fn left_out(&self, target: &Target) -> Vec<LeftOut> {
        self.seen().map_or_else(Vec::new, |(_, seen)| left_out(target, &seen, &self.facts))
    }

    fn start_chain(&self, chain: &QuestChain) -> Result<(), String> {
        self.start_compiled(&chain.name, chain.compile()?)
    }

    fn class_state(&self, name: &str) -> Result<class::StateNow, String> { self.read_class(name) }
    fn class_routes(&self, step: &Step, state: &class::StateNow) -> Result<Vec<QuestChain>, String> {
        self.routes_for(step, state)
    }
    fn class_progress(&self, name: &str, chain: &QuestChain) -> Option<class::Progress> {
        let bot = self.bot.upgrade()?;
        if login_of(&bot).as_ref() != Some(&self.login) { return None; }
        let points = bot.state.item_qty(0, name, false);
        let rank = bot.read_player(|p| crate::gbot::same_name(&p.class_name, name).then_some(p.class_rank.max(1) as u32));
        let items = chain.steps.iter().chain(chain.farm.iter().flat_map(|f| &f.steps))
            .filter(|s| !s.item.is_empty()).map(|s| bot.state.item_qty(0, &s.item, s.temp)).collect();
        Some(class::Progress { rank, points, items })
    }
    fn start_class(&self, chain: &QuestChain, ac: u64) -> Result<(), String> {
        let mut compiled = chain.compile()?;
        *self.class_coins.lock() = self.coins();
        for cmd in &mut compiled.config.commands {
            if let crate::gbot::BotCommand::Kill { hunt, .. } = cmd { *hunt = false; }
        }
        self.launch(&chain.name, compiled, Some((chain, ac)))
    }
    fn restore(&self, login: &str, items: &[String], training: &str) -> Result<(), String> { self.put_back(login, items, training) }
    fn lend_outfit(&self, login: &str, items: &[String], training: &str) {
        *self.shared.outfit.lock() =
            Some(class::Outfit { login: login.into(), items: items.to_vec(), training: training.into() });
    }
    fn finish_outfit(&self) -> Result<(), String> { self.pending_outfit() }
    fn class_acs_spent(&self) -> Option<u64> { self.acs_spent() }

    fn story(&self, slot: i32) -> Option<StoryNow> {
        self.story_now(slot)
    }

    fn story_way(&self, slot: i32) -> Option<StoryWay> {
        self.way_for_story(slot)
    }

    fn start_script(&self, file: &str) -> Result<(), NotStarted> {
        self.play_script(file)
    }

    fn run(&self) -> RunNow {
        let Some(bot) = self.bot.upgrade() else {
            return ended(RunOutcome::StoppedByOwner, "The tab was closed.".into(), false);
        };
        let Some(id) = self.run_id.lock().clone() else {
            return ended(RunOutcome::Finished, String::new(), false);
        };
        let runs = bot.runner.runs();
        let current = runs.current();
        if let Some(run) = current.as_ref().filter(|run| run.run_id == id) {
            return going(&bot, run);
        }
        match runs.last().filter(|run| run.run_id == id) {
            Some(run) => ended(run.outcome, run.reason, step_failed(&bot.progress.snapshot())),
            None if current.is_some() => {
                ended(RunOutcome::StoppedByOwner, "Another script was started.".into(), false)
            }
            None => ended(RunOutcome::Error, "The run ended without a recorded reason.".into(), false),
        }
    }

    fn end(&self, why: &str) {
        // Only our own run: a script the player started since is not ours to stop.
        if let Some(bot) = self.bot.upgrade()
            && matches!(self.run(), RunNow::Going { .. })
        {
            bot.stop_bot_because(RunOutcome::Finished, why);
        }
    }

    fn stop_asked(&self) -> Option<String> {
        if let Some(why) = self.shared.stop.lock().clone() {
            return Some(why);
        }
        self.bot.upgrade().is_none_or(|bot| bot.is_shut_down()).then(|| "The tab was closed.".into())
    }

    fn gear(&self) -> Option<Worn> {
        self.worn()
    }

    fn may_enhance(&self) -> bool {
        self.caller.may_enhance()
    }

    fn open_shop(&self, shop: i32, map: &str) -> Result<Vec<ShopItem>, String> {
        self.go_to_shop(shop, map)
    }

    fn enhance(&self, order: &Order) -> Result<(), Oops> {
        self.buy_enhancement(order)
    }

    fn show(&self, snapshot: AioSnapshot) {
        self.shared.show(snapshot);
    }
}
