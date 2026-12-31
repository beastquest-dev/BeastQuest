//! Playing a story: the story's own chain or its scripts, one run at a time, until the game's own
//! record says the story reached the step. After every run the way is worked out again from the step
//! the story is on, because one script often does the work of several.

use std::path::Path;

use super::super::Reading;
use super::super::stories::{
    LibraryShelf, Progress, Shelf, StoryScript, StoryWay, name_of, note, quests_left, scripts_in,
    story_ways,
};
use super::reputation::held_back;
use super::*;
use crate::script_library::data::RefData;
use crate::script_library::gate::{CsCheck, check_cs};
use crate::script_library::item_index::{self, SKUA_SCRIPTS_DIR};
use crate::script_library::skua;
use crate::script_library::state::ScriptsState;

/// The game is asked for a whole story at a time, so it is read less often than the run.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// A run that kills nothing, turns nothing in and moves no story for this long hangs.
const QUIET_FOR: Duration = Duration::from_secs(10 * 60);

/// Where a story stands now.
#[derive(Clone, Debug)]
pub struct StoryNow {
    pub name: String,
    pub step: Reading<i32>,
    /// Quests done, of the quests in the story.
    pub done: usize,
    pub total: usize,
    /// Turn-ins and kills this tab counted so far.
    pub turn_ins: u64,
    pub kills: u64,
}

/// Why a script did not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotStarted {
    /// This story has to wait, and why.
    Skip(String),
    /// The plan has to stop, and why.
    Stop(String),
}

/// One run for a story.
struct Part<'t> {
    title: &'t str,
    slot: i32,
    goal: i32,
    from: i32,
    /// The script or the chain that plays it.
    with: String,
    since: Duration,
    try_no: u32,
}

impl<W: World> Player<'_, W> {
    pub(super) fn play_story(
        &mut self,
        title: &str,
        slot: i32,
        goal: i32,
    ) -> Result<Option<String>, Halt> {
        let since = self.world.now();
        let mut try_no = 1;
        loop {
            self.present()?;
            let story = self.wait_for(|world| world.story(slot))?;
            let from = story.step.known().copied();
            if from.is_some_and(|step| step >= goal) {
                return Ok(None);
            }
            let way = self.wait_for(|world| world.story_way(slot))?;
            let Some(from) = from else {
                return Ok(Some(match way {
                    StoryWay::Nothing(why) => why,
                    _ => "where this story stands is unknown".into(),
                }));
            };
            let mut made_chain = None;
            let with = match way {
                StoryWay::Done => {
                    return Ok(Some("no quest is left that this version knows".into()));
                }
                StoryWay::Nothing(why) => return Ok(Some(why)),
                StoryWay::Chain(made) => {
                    let mut chain = made.chain;
                    chain.name = format!("AIO Beast: {}", story.name);
                    if let Some(why) = held_back(&chain) {
                        return Ok(Some(why));
                    }
                    let me = self.present()?;
                    let mut known = None;
                    self.world.sight(&me.login, &mut |room, memory| {
                        let own_hp = room.map_or(0, |room| room.max_hp);
                        known = memory.beyond(&chain, me.level, own_hp, None);
                        false
                    });
                    if let Some(why) = known {
                        return Ok(Some(self.wait_for_level(title, &me, Some(&chain), &why)));
                    }
                    made_chain = Some(chain.clone());
                    self.world.start_chain(&chain).map_err(Halt::stopped)?;
                    "its own quest chain".to_owned()
                }
                // Only the first: what is left after it is worked out from where the story is then.
                StoryWay::Scripts(starts) => {
                    let Some(first) = starts.into_iter().next() else {
                        return Ok(Some("no script plays this story".into()));
                    };
                    if let Some(why) = first.skip {
                        return Ok(Some(why));
                    }
                    match self.world.start_script(&first.file) {
                        Ok(()) => first.file,
                        Err(NotStarted::Skip(why)) => return Ok(Some(why)),
                        Err(NotStarted::Stop(why)) => return Err(Halt::stopped(why)),
                    }
                }
            };
            let part = Part { title, slot, goal, from, with, since, try_no };
            let leg = self.watch_story(&part, story, made_chain.as_ref());
            // Whatever ended the watching, the run must not go on.
            let left = self.leave();
            let leg = leg?;
            left?;
            match leg {
                Leg::Reached => return Ok(None),
                Leg::Move => try_no = 1,
                Leg::Beyond(why) => {
                    let me = self.present()?;
                    return Ok(Some(self.wait_for_level(title, &me, made_chain.as_ref(), &why)));
                }
                Leg::Stuck(why) if try_no >= TRIES => return Ok(Some(why)),
                Leg::Stuck(_) => try_no += 1,
            }
        }
    }

    fn watch_story(
        &mut self,
        part: &Part<'_>,
        mut story: StoryNow,
        chain: Option<&QuestChain>,
    ) -> Result<Leg, Halt> {
        // A script's places are not known: only its deaths can tell that it is too much.
        let (name, places) = chain.map_or(("", Vec::new()), |c| (c.name.as_str(), places(c)));
        let mut fight = Fight::default();
        let mut deaths_looked = 0;
        let mut seen_at = self.world.now();
        // Time in which the run could work: not paused, not logged out.
        let mut active = Duration::ZERO;
        let mut looked = Duration::ZERO;
        let mut busy = Duration::ZERO;
        let mut progress = Progress::new(part.from);
        let mut step = part.from;
        let mut body: Option<Me> = None;
        let mut deaths_before = 0;
        loop {
            self.world.rest(TICK);
            self.check_stop()?;
            let now = self.world.now();
            let passed = now.saturating_sub(seen_at);
            seen_at = now;
            let (deaths, paused) = match self.world.run() {
                RunNow::Going { deaths, paused, .. } => (deaths, paused),
                RunNow::Ended { outcome, reason, step_failed } => {
                    let finished = outcome == RunOutcome::Finished;
                    let leg = self.ended(outcome, reason, step_failed)?;
                    return self.after_the_run(part, leg, finished);
                }
            };
            let Some(me) = self.world.me() else {
                self.wait_shown(
                    PauseCause::LoggedOut,
                    "The game is logged out. The run is logging in again.",
                );
                continue;
            };
            self.same(&me)?;
            if paused {
                self.wait_shown(PauseCause::Player, "The bot is paused.");
                continue;
            }
            active += passed;

            if active.saturating_sub(looked) >= LOOK_EVERY {
                looked = active;
                // A reading that fails while the map changes says nothing about the story.
                if let Some(read) = self.world.story(part.slot)
                    && let Some(at) = read.step.known().copied()
                {
                    if read.turn_ins > story.turn_ins {
                        progress.turned_in(active);
                    }
                    if read.turn_ins != story.turn_ins || read.kills != story.kills || at > step {
                        busy = active;
                    }
                    if at > step {
                        step = at;
                        deaths_before = deaths;
                    }
                    story = read;
                    if at >= part.goal {
                        return Ok(Leg::Reached);
                    }
                    if progress.stuck(at, active) {
                        return Ok(Leg::Stuck(format!(
                            "the story did not move for 5 minutes after a turn-in with {}",
                            part.with
                        )));
                    }
                }
            }
            if active.saturating_sub(busy) >= QUIET_FOR {
                return Ok(Leg::Stuck(format!(
                    "nothing happened for 10 minutes with {}",
                    part.with
                )));
            }

            let gained = body.as_ref().is_some_and(|b| me.level != b.level || me.xp > b.xp || me.gold > b.gold);
            if gained || body.is_none() {
                deaths_before = deaths;
            }
            let round = Round { level: me.level, gained, died: u64::from(deaths.saturating_sub(deaths_looked)) };
            deaths_looked = deaths;
            if let Some(why) = self.look_at_fight(&me.login, &mut fight, round, name, &places) {
                return Ok(Leg::Beyond(why));
            }
            let in_a_row = deaths.saturating_sub(deaths_before);
            if in_a_row >= DEATHS_IN_A_ROW {
                return Ok(Leg::Stuck(format!("died {in_a_row} times in a row with {}", part.with)));
            }
            self.show_story(part, &story, &me, now);
            body = Some(me);
        }
    }

    /// The run ended by itself. The game's record can be a moment behind the last turn-in.
    fn after_the_run(&self, part: &Part<'_>, leg: Leg, finished: bool) -> Result<Leg, Halt> {
        let until = self.world.now() + LOOK_EVERY;
        let mut moved = false;
        loop {
            if let Some(read) = self.world.story(part.slot)
                && let Some(at) = read.step.known().copied()
            {
                if at >= part.goal {
                    return Ok(Leg::Reached);
                }
                moved |= at > part.from;
            }
            if self.world.now() >= until {
                break;
            }
            self.world.rest(TICK);
            self.check_stop()?;
        }
        Ok(match leg {
            _ if moved => Leg::Move,
            Leg::Stuck(_) if finished => {
                Leg::Stuck(format!("{} ended, but the story did not move", part.with))
            }
            leg => leg,
        })
    }

    fn show_story(&mut self, part: &Part<'_>, story: &StoryNow, me: &Me, now: Duration) {
        let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        self.shown.time_left_secs = None;
        self.shown.state = AioState::Running;
        self.shown.pause_cause = None;
        self.shown.why = format!("Playing {} with {}", story.name, part.with);
        self.shown.rate_per_min = None;
        self.shown.step = Some(StepNow {
            title: part.title.to_owned(),
            unit: Unit::Story,
            now: count(story.done),
            target: count(story.total),
            xp_now: me.xp,
            xp_needed: me.xp_needed,
            points_now: None,
            points_needed: None,
            spot: part.with.clone(),
            spot_measured: true,
            try_no: part.try_no,
            running_secs: now.saturating_sub(part.since).as_secs(),
        });
        self.show();
    }
}

/// What playing stories needs from the disk, read once per run.
pub(super) struct StoryBook {
    data: RefData,
    root: PathBuf,
    scripts: Vec<StoryScript>,
}

impl StoryBook {
    pub(super) fn load(data_dir: &Path, root: PathBuf) -> Result<Self, String> {
        let data = RefData::load(data_dir)?;
        let scripts = item_index::with_story_quests(&root, data_dir)?.map(|index| scripts_in(&index)).unwrap_or_default();
        Ok(Self { data, root, scripts })
    }

    fn path(&self, file: &str) -> PathBuf {
        self.root.join(SKUA_SCRIPTS_DIR).join(file)
    }
}

/// The script library, with what the player still has to allow.
struct Gated<'a> {
    book: &'a StoryBook,
    shelf: LibraryShelf<'a>,
    refused: Option<&'static str>,
    allowed: Result<ScriptsState, String>,
}

impl Shelf for Gated<'_> {
    fn scripts(&self) -> &[StoryScript] {
        &self.book.scripts
    }

    fn skip(&self, file: &str) -> Option<String> {
        if let Some(why) = self.refused {
            return Some(why.to_owned());
        }
        self.shelf.skip(file).or_else(|| {
            approved(self.book, self.allowed.as_ref(), file).err()
        })
    }
}

/// The key of a script the player approved as it is on the disk now.
fn approved(
    book: &StoryBook,
    allowed: Result<&ScriptsState, &String>,
    file: &str,
) -> Result<String, String> {
    let approval = skua::cs_approval(&book.path(file), &book.root)?;
    match allowed.map(|state| check_cs(state, &approval.record())) {
        Ok(CsCheck::Approved { .. }) => Ok(approval.key),
        // The list of approved scripts could not be read, which approving again won't fix.
        Err(why) => Err(format!("cannot check {file}: {why}")),
        Ok(_) => Err(format!("approve {file} in the Scripts window first")),
    }
}

/// Every script of the plan starts without the rights in [`HELD_BACK`] and rests between fights
/// like the plan's own fights.
fn start_of(path: PathBuf, sha256: String) -> SkuaStart {
    SkuaStart { path, sha256, may_trade: false, relogin: true, hold_back: HELD_BACK, rest_below: Some(REST_BELOW) }
}

/// How long the game gets to load a quest's details.
const QUEST_LOADS: Duration = Duration::from_secs(3);

/// Whether the game takes no more turn-ins of this quest for now: it counts the ones for once a
/// day, week or month, and then refuses without a word. The count is only known once the quest's
/// details are loaded. Without an answer the quest is tried.
fn used_up(flash: &crate::flash::Flash, id: i32, go_on: impl Fn() -> bool) -> bool {
    let ask = || {
        let all: serde_json::Value =
            flash.call_json("getQuestValues", &[crate::host::FlashArg::from(id.to_string())]).ok()?;
        let quest = all.get(id.to_string())?;
        let is = |key: &str| quest.get(key).and_then(serde_json::Value::as_bool) == Some(true);
        is("loaded").then(|| is("daily_done"))
    };
    if let Some(done) = ask() {
        return done;
    }
    let _ = flash.call_bool("loadQuest", &[crate::host::FlashArg::from(id)]);
    let since = std::time::Instant::now();
    while since.elapsed() < QUEST_LOADS && go_on() {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(done) = ask() {
            return done;
        }
    }
    false
}

fn limit_reached(quest: &str) -> String {
    format!("the next quest, {quest}, was done already and the game opens it again later (daily, weekly or monthly)")
}

impl BotWorld {
    fn story_book(&self) -> &Result<StoryBook, String> {
        let (data, library) = &self.story_dirs;
        self.stories.get_or_init(|| StoryBook::load(data, library.clone()))
    }

    pub(super) fn story_now(&self, slot: i32) -> Option<StoryNow> {
        let (_, seen) = self.seen()?;
        let step = seen.story_step(slot);
        let total = quests_left(slot, 0, &self.facts).len();
        let left = step.known().map_or(total, |at| quests_left(slot, *at, &self.facts).len());
        let counts = self.bot.upgrade()?.progress.signals().counts();
        Some(StoryNow {
            name: name_of(slot, note(slot), &self.facts),
            step,
            done: total.saturating_sub(left),
            total,
            turn_ins: counts.turn_ins,
            kills: counts.kills,
        })
    }

    pub(super) fn way_for_story(&self, slot: i32) -> Option<StoryWay> {
        let bot = self.bot.upgrade()?;
        let (_, seen) = self.seen()?;
        let book = match self.story_book() {
            Ok(book) => book,
            Err(why) => return Some(StoryWay::Nothing(why.clone())),
        };
        let left = seen.story_step(slot).known().map(|at| quests_left(slot, *at, &self.facts));
        if let Some(next) = left.as_ref().and_then(|left| left.first())
            && let Some(flash) = bot.flash()
            && used_up(&flash, next.id, || self.stop_asked().is_none())
        {
            return Some(StoryWay::Nothing(limit_reached(&next.name)));
        }
        let options = |path: &Path, key: &str| skua::script_options(&bot, path, key, None);
        let shelf = Gated {
            book,
            shelf: LibraryShelf {
                root: &book.root,
                scripts: Vec::new(),
                cs_off: skua::skua_runner_missing(),
                options: &options,
            },
            refused: self.caller.no_scripts(),
            allowed: ScriptsState::load(&bot.scripts_state_path()),
        };
        Some(story_ways(slot, &seen.story_step(slot), &seen, &self.facts, &book.data, &shelf))
    }

    pub(super) fn play_script(&self, file: &str) -> Result<(), NotStarted> {
        let stop = |why: &str| NotStarted::Stop(why.to_owned());
        let bot = self.bot.upgrade().ok_or_else(|| stop("The tab was closed."))?;
        let book = self.story_book().as_ref().map_err(|why| NotStarted::Skip(why.clone()))?;
        if self.busy(&bot) {
            return Err(stop(OTHER_SCRIPT));
        }
        let allowed = ScriptsState::load(&bot.scripts_state_path());
        let sha256 = approved(book, allowed.as_ref(), file).map_err(NotStarted::Skip)?;
        let start = start_of(book.path(file), sha256);
        let before = last_run(&bot);
        let still = || self.stop_asked().is_none();
        if let Err(why) = self.caller.script(&bot, &start, &still) {
            return Err(match self.stop_asked() {
                Some(stopped) => NotStarted::Stop(stopped),
                None if self.busy(&bot) => stop(OTHER_SCRIPT),
                None => NotStarted::Skip(why),
            });
        }
        if self.keep_run(&bot, before) { Ok(()) } else { Err(stop(OTHER_SCRIPT)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game that knows a quest only after it was asked to load it.
    struct Quests {
        loaded: std::sync::atomic::AtomicBool,
        done: bool,
    }

    impl crate::host::FlashHost for Quests {
        fn call(&self, name: &str, args: &[crate::host::FlashArg]) -> Result<String, crate::host::BotError> {
            use std::sync::atomic::Ordering;
            match name {
                "loadQuest" => self.loaded.store(true, Ordering::Release),
                "getQuestValues" => {
                    let Some(crate::host::FlashArg::String(id)) = args.first() else {
                        return Ok("{}".into());
                    };
                    let loaded = self.loaded.load(Ordering::Acquire);
                    return Ok(serde_json::json!({ &**id: { "loaded": loaded, "daily_done": loaded && self.done } }).to_string());
                }
                _ => {}
            }
            Ok("true".into())
        }
    }

    /// Live, 20261224: quest 2817 can be turned in once a day. The game refused a second turn-in
    /// without a word, and the plan tried three times before it went on.
    #[test]
    fn a_quest_the_game_counts_as_done_for_today_is_not_played() {
        for done in [true, false] {
            let game = crate::flash::Flash::new(std::sync::Arc::new(Quests { loaded: false.into(), done }));
            assert_eq!(used_up(&game, 2817, || true), done);
        }
        assert!(limit_reached("Slimes!").contains("Slimes!"));
    }

    #[test]
    fn a_story_script_starts_without_the_risky_rights() {
        let start = start_of(PathBuf::from("a.cs"), "k".into());
        assert!(!start.may_trade && start.relogin);
        assert_eq!(start.hold_back, HELD_BACK);
        assert_eq!(start.rest_below, Some(REST_BELOW));
        for right in [Right::Trade, Right::Bank, Right::Shop, Right::Packets] {
            assert!(start.hold_back.has(right), "{}", right.words());
        }
    }
}
