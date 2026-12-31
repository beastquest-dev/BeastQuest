//! What the AIO Beast window shows, worked out away from the window's thread: the goal file, the
//! scan and the plan. Every number here comes from the scan or the plan; what is not known says so.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use egui::Context;
use grimlite_bot::Bot;
use grimlite_bot::aio::facts::{CsvFacts, Facts};
use grimlite_bot::aio::wiki::WikiFacts;
use grimlite_bot::aio::goals::{GoalBook, GoalKind, Goals, changes_by_command};
use grimlite_bot::aio::plan::{Plan, State, Step, Target, plan};
use grimlite_bot::aio::scan::{Scan, TOP_STORY_VALUE, load_bank_in_game, scan};
use grimlite_bot::aio::TOP_RANK;
use grimlite_bot::aio::times::TimeBook;
use grimlite_bot::engine::spend::SpendBook;

/// The most reasons, and the most names under one reason, that are written out.
const MAX_GROUPS: usize = 12;
const MAX_NAMES: usize = 50;

/// 1234567 as "1,234,567".
pub(super) fn commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// How far one goal is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Progress {
    /// 0 to 1. `None` when nothing about it is known.
    pub share: Option<f32>,
    /// Part of it is not known, so the real share may be higher.
    pub at_least: bool,
    pub done: bool,
    pub detail: String,
    /// Measured minutes left, only when every part can be done now and has been measured.
    pub minutes: Option<u32>,
    /// Measured minutes that doing it early saves on the rest.
    pub saves: Option<u32>,
}

impl Progress {
    pub fn label(&self) -> String {
        match self.share {
            _ if self.done => "Done".into(),
            None => "Not known yet".into(),
            Some(s) if self.at_least => format!("At least {}%", percent(s)),
            Some(s) => format!("{}%", percent(s)),
        }
    }
}

/// Whole percent, rounded down. Work that is left never reads as 100.
pub(super) fn percent(share: f32) -> u32 {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "0 to 99")]
    let whole = (share.clamp(0.0, 1.0) * 100.0 + 0.001) as u32;
    whole.min(99)
}

/// Steps that share one reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Group {
    pub why: String,
    pub names: Vec<String>,
    /// How many more there are than `names` holds.
    pub more: usize,
}

impl Group {
    pub const fn count(&self) -> usize {
        self.names.len() + self.more
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct View {
    pub progress: Vec<(GoalKind, Progress)>,
    /// Measured minutes for the steps that can be done now, only when each of them has been
    /// measured. Level steps are left out of it, as nothing times leveling yet.
    pub minutes: Option<u32>,
    /// Level steps were left out of `minutes`, so the real time is longer.
    pub leveling: bool,
    /// Some wanted steps can't be done now, so `minutes` leaves them out.
    pub blocked: bool,
    pub steps: usize,
    /// The first step that is ready, with the reason it is first.
    pub first: Option<(String, String)>,
    pub skipped: Vec<Group>,
    pub unsure: Vec<Group>,
    /// How many groups were left out of the two lists.
    pub more_groups: usize,
    pub notes: Vec<String>,
}

impl View {
    /// The progress of a goal. `at` is where it was in the list, which is right nearly always.
    pub fn of(&self, at: usize, kind: &GoalKind) -> Option<&Progress> {
        self.progress
            .get(at)
            .filter(|(k, _)| k == kind)
            .or_else(|| self.progress.iter().find(|(k, _)| k == kind))
            .map(|(_, p)| p)
    }
}

/// How far a step is, 0 to 1, with words for it.
fn reach(target: &Target, scan: &Scan) -> Option<(f32, String)> {
    #[expect(clippy::cast_precision_loss, reason = "shown as a whole percent")]
    let part = |have: i64, want: i64| (have.max(0) as f32 / want.max(1) as f32).clamp(0.0, 1.0);
    // Every reputation and class starts at rank 1, so rank 1 is none of the way.
    let rank_of = |rank: u32, top: u32| {
        (part(i64::from(rank) - 1, i64::from(top) - 1), format!("Rank {rank} of {top}"))
    };
    match target {
        Target::Level { level } => scan
            .level
            .known()
            .map(|&have| (part(i64::from(have), i64::from(*level)), format!("Level {have} of {level}"))),
        Target::Gold { amount } => scan
            .gold
            .known()
            .map(|&have| (part(have, *amount), format!("{} of {} gold", commas(have), commas(*amount)))),
        Target::Reputation { id, rank } => {
            scan.reputation_rank(*id).known().map(|&have| rank_of(have, *rank))
        }
        Target::Class { name } => scan
            .owns_class(name)
            .known()
            .map(|&has| (f32::from(u8::from(has)), if has { "Owned" } else { "Not owned yet" }.into())),
        Target::ClassRank { name } => match scan.class(name) {
            Some(class) => class.rank.known().map(|&have| rank_of(have, TOP_RANK)),
            None => scan
                .owns_class(name)
                .known()
                .filter(|&&has| !has)
                .map(|_| (0.0, "Not owned yet".into())),
        },
        Target::Story { slot, step } => scan.story_step(*slot).known().map(|&have| {
            let have = have.clamp(0, *step);
            (part(i64::from(have), i64::from(*step)), format!("Step {have} of {step}"))
        }),
    }
}

/// Measured minutes for the steps that can be done now, and whether level steps without a time
/// were left out. `None` when any other step has no measured time.
fn total_minutes<'a>(steps: impl Iterator<Item = &'a Step>) -> (Option<u32>, bool) {
    let mut leveling = false;
    let mut sum = Some(0_u32);
    for s in steps.filter(|s| !matches!(s.state, State::Blocked(_))) {
        match (s.time.takes, &s.target) {
            (Some(m), _) => sum = sum.map(|t| t.saturating_add(m)),
            (None, Target::Level { .. }) => leveling = true,
            (None, _) => sum = None,
        }
    }
    (sum, leveling)
}

fn is_blocked(step: &Step) -> bool {
    matches!(step.state, State::Blocked(_))
}

/// The plan with this character's measured times in it.
fn timed_plan(scan: &Scan, goals: &Goals, facts: &dyn Facts, times: Option<&TimeBook>) -> Plan {
    let mut plan = plan(scan, goals, facts);
    if let Some(times) = times {
        times.fill(&mut plan, scan);
        times.add_leveling(&mut plan, scan);
    }
    plan
}

fn progress(kind: &GoalKind, scan: &Scan, goals: &Goals, facts: &dyn Facts, times: Option<&TimeBook>) -> Progress {
    let mut one = Goals::default();
    one.options = goals.options.clone();
    if let Err(why) = one.add(kind.clone()) {
        return Progress { detail: why, ..Progress::default() };
    }
    let plan = timed_plan(scan, &one, facts, times);
    let left: Vec<&Step> = plan.steps.iter().filter(|s| s.wanted).collect();
    let total = plan.done.len() + left.len();
    if total == 0 {
        return Progress { detail: "Nothing for this is in the game data".into(), ..Progress::default() };
    }
    // A goal with a part that can't be done now or isn't timed has no time of its own.
    let minutes = match total_minutes(plan.steps.iter()) {
        (Some(m), false) if !left.iter().any(|s| is_blocked(s)) => Some(m),
        _ => None,
    };
    let saves = left.iter().filter_map(|s| s.time.saves).reduce(u32::saturating_add);
    if left.is_empty() {
        return Progress {
            share: Some(1.0),
            done: true,
            detail: if total == 1 { String::new() } else { format!("{total} of {total} done") },
            minutes: Some(0),
            ..Progress::default()
        };
    }
    let reached: Vec<Option<(f32, String)>> = left.iter().map(|s| reach(&s.target, scan)).collect();
    let unknown = reached.iter().filter(|r| r.is_none()).count();
    let known: f32 = reached.iter().flatten().map(|(share, _)| share).sum();
    let detail = match reached.as_slice() {
        [one] if total == 1 => one.as_ref().map_or_else(|| "Not known yet".into(), |(_, d)| d.clone()),
        _ if unknown > 0 => format!("{} of {total} done, {unknown} not known", plan.done.len()),
        _ => format!("{} of {total} done", plan.done.len()),
    };
    #[expect(clippy::cast_precision_loss, reason = "shown as a whole percent")]
    let share = (plan.done.len() as f32 + known) / total as f32;
    Progress {
        share: (unknown < total).then_some(share),
        at_least: unknown > 0,
        done: false,
        detail,
        minutes,
        saves,
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// Steps under the reason they share, in plan order. The second value is how many reasons were
/// left out.
fn grouped<'a>(steps: impl Iterator<Item = (&'a str, &'a [String])>) -> (Vec<Group>, usize) {
    let mut order: Vec<String> = Vec::new();
    let mut by_why: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (title, reasons) in steps {
        let why = if reasons.is_empty() {
            "The reason is not known".into()
        } else {
            let mut said: Vec<&str> = Vec::new();
            for reason in reasons {
                if !said.contains(&reason.as_str()) {
                    said.push(reason);
                }
            }
            capital(&said.join("; "))
        };
        if !by_why.contains_key(&why) {
            order.push(why.clone());
        }
        by_why.entry(why).or_default().push(title.to_owned());
    }
    let left_out = order.len().saturating_sub(MAX_GROUPS);
    let groups = order
        .into_iter()
        .take(MAX_GROUPS)
        .filter_map(|why| {
            let mut names = by_why.remove(&why)?;
            let more = names.len().saturating_sub(MAX_NAMES);
            names.truncate(MAX_NAMES);
            Some(Group { why, names, more })
        })
        .collect();
    (groups, left_out)
}

pub(super) fn view(scan: &Scan, goals: &Goals, facts: &dyn Facts, times: Option<&TimeBook>) -> View {
    let Plan { steps, .. } = timed_plan(scan, goals, facts, times);
    let (skipped, a) = grouped(steps.iter().filter_map(|s| match &s.state {
        State::Blocked(why) => Some((s.title.as_str(), why.as_slice())),
        _ => None,
    }));
    let (unsure, b) = grouped(steps.iter().filter_map(|s| match &s.state {
        State::Unsure(why) => Some((s.title.as_str(), why.as_slice())),
        _ => None,
    }));
    let (minutes, leveling) = total_minutes(steps.iter());
    let mut notes = Vec::new();
    if let Some(why) = scan.all_classes.why() {
        notes.push(format!("Some classes may be missing: {why}."));
    }
    View {
        progress: goals
            .list()
            .iter()
            .map(|g| (g.kind.clone(), progress(&g.kind, scan, goals, facts, times)))
            .collect(),
        minutes,
        leveling,
        blocked: steps.iter().any(|s| s.wanted && is_blocked(s)),
        steps: steps.iter().filter(|s| !is_blocked(s)).count(),
        first: steps
            .iter()
            .find(|s| s.state == State::Ready)
            .map(|s| (s.title.clone(), s.why.first().cloned().unwrap_or_default())),
        skipped,
        unsure,
        more_groups: a + b,
        notes,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClassChoice {
    pub name: String,
    pub member: bool,
    pub ac: bool,
    pub owned: Option<bool>,
}

/// What can be picked as a goal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Choices {
    pub purchases: std::collections::BTreeSet<String>,
    pub classes: Vec<ClassChoice>,
    pub reputations: Vec<(i32, String)>,
    pub stories: Vec<(i32, String)>,
    pub gold_cap: i64,
}

impl Choices {
    pub fn new(scan: &Scan, facts: &dyn Facts) -> Self {
        let mut classes: Vec<ClassChoice> = facts
            .classes()
            .iter()
            .map(|c| ClassChoice {
                name: c.name.clone(),
                member: c.member == Some(true),
                ac: c.ac == Some(true),
                owned: scan.owns_class(&c.name).known().copied(),
            })
            .collect();
        classes.sort_by_cached_key(|c| c.name.to_lowercase());
        let seen = scan.reputations.known().map_or(&[][..], Vec::as_slice);
        let mut reputations: Vec<(i32, String)> = facts
            .reputations()
            .iter()
            .map(|&id| {
                let name = facts
                    .reputation_name(id)
                    .or_else(|| seen.iter().find(|r| r.id == Some(id)).map(|r| r.name.as_str()));
                (id, name.map_or_else(|| format!("Reputation {id} (name not known)"), str::to_owned))
            })
            .collect();
        // Named ones first, by name.
        reputations.sort_by_cached_key(|(id, n)| {
            let nameless = n.ends_with("(name not known)");
            (nameless, if nameless { String::new() } else { n.to_lowercase() }, *id)
        });
        let mut stories: Vec<(i32, String)> = facts
            .stories()
            .iter()
            .map(|(&slot, quests)| {
                let last = quests
                    .iter()
                    .filter_map(|&id| facts.quest(id))
                    .filter(|q| (1..=TOP_STORY_VALUE).contains(&q.value))
                    .max_by_key(|q| q.value);
                (slot, last.map_or_else(|| format!("Story {slot}"), |q| format!("Story up to {}", q.name)))
            })
            .collect();
        stories.sort_by_cached_key(|(slot, n)| (n.to_lowercase(), *slot));
        Self { purchases: Default::default(), classes, reputations, stories, gold_cap: facts.gold_cap() }
    }

    /// The name of a goal, as the player reads it.
    pub fn goal_name(&self, kind: &GoalKind) -> String {
        let find = |list: &[(i32, String)], id: i32| {
            list.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone())
        };
        match kind {
            GoalKind::MaxGold => "Max gold".into(),
            GoalKind::AllReputations => "All reputations".into(),
            GoalKind::AllStories => "All stories".into(),
            GoalKind::Classes { names } if self.is_every_class(names) => "All classes".into(),
            GoalKind::Classes { names } if names.len() == 1 => "1 class".into(),
            GoalKind::Classes { names } => format!("{} classes", names.len()),
            GoalKind::Class { name } => name.clone(),
            GoalKind::Reputation { id } => {
                find(&self.reputations, *id).unwrap_or_else(|| format!("Reputation {id}"))
            }
            GoalKind::Story { slot } => {
                find(&self.stories, *slot).unwrap_or_else(|| format!("Story {slot}"))
            }
            GoalKind::Level { level } => format!("Level {level}"),
            GoalKind::Gold { amount } => format!("{} gold", commas(*amount)),
        }
    }

    pub fn is_every_class(&self, names: &[String]) -> bool {
        !self.classes.is_empty() && self.classes.iter().all(|c| names.contains(&c.name))
    }
}

/// Where the worker reads and writes.
#[derive(Clone, Debug)]
pub(super) struct Folders {
    /// The settings folder, which holds the goal files.
    pub goals: PathBuf,
    /// Where the quest and item lists are.
    pub lists: PathBuf,
}

impl Folders {
    pub fn standard() -> Self {
        Self {
            goals: grimlite_bot::privacy::data_dir(),
            lists: grimlite_bot::script_library::item_index::data_dir_for(
                &grimlite_bot::script_library::default_library_root(),
            ),
        }
    }
}

/// Why a change made while a command changed the goals was not saved.
pub(super) const STALE: &str = "A command changed your goals while you were changing them here, so your change was not saved. These are the saved goals now. Press Scan again, then make your change again if you still want it.";

/// Which login the game has now. Case and spaces do not make another character.
pub(super) fn login_now(bot: &Bot) -> Option<String> {
    bot.read_player(|p| p.logged_in.then(|| p.username.trim().to_lowercase()))
        .filter(|l| !l.is_empty())
}

pub(super) enum Ask {
    /// Scan again. `open` also sends the saved goals back; `bank` also has the game open its bank.
    Look { login: String, seq: u64, bank: bool, open: bool },
    /// Save these goals and plan them. `by_command` is the count of command changes the goals
    /// were read after: when a command changed the file since, they are not saved.
    Edit { login: String, seq: u64, goals: Goals, by_command: u64 },
}

/// The saved goals of a character.
#[derive(Clone, Debug)]
pub(super) struct Opened {
    pub goals: Goals,
    pub read_only: bool,
    pub note: Option<String>,
}

pub(super) struct Answer {
    pub login: String,
    /// The last change the answer takes in.
    pub seq: u64,
    /// This answers a `Look`.
    pub looked: bool,
    pub opened: Option<Opened>,
    pub not_saved: Option<String>,
    /// `None` while the character is still loading.
    pub view: Option<(View, Arc<Choices>)>,
}

struct Worker {
    bot: Arc<Bot>,
    folders: Folders,
    alive: Arc<AtomicBool>,
    facts: Option<WikiFacts>,
    data: Option<grimlite_bot::script_library::data::RefData>,
    book: Option<(String, Result<GoalBook, String>)>,
    scan: Option<(String, Scan)>,
    /// The newest change taken in.
    seen: u64,
}

impl Worker {
    fn book(&mut self, login: &str) -> &mut Result<GoalBook, String> {
        if self.book.as_ref().is_none_or(|(l, _)| l != login) {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let book = SpendBook::shared()
                .account_key(login)
                .map(|key| GoalBook::open(&self.folders.goals, &key, &stamp.to_string()));
            self.book = Some((login.to_owned(), book));
        }
        &mut self.book.as_mut().expect("just set").1
    }

    /// Scans the character, or `None` while it is loading or when another one is in the game.
    fn look(&self, login: &str, bank: bool) -> Option<Scan> {
        let here = |bot: &Bot| login_now(bot).as_deref() == Some(login);
        if !here(&self.bot) {
            return None;
        }
        if bank {
            let alive = self.alive.clone();
            // When the bank does not load, the scan itself says that it is not known.
            let _ = load_bank_in_game(&self.bot, &|| alive.load(Ordering::Relaxed));
        }
        let flash = self.bot.flash()?;
        let found = scan(&self.bot.state, &flash);
        (here(&self.bot) && found.level.known().is_some()).then_some(found)
    }

    fn answer(&mut self, asks: Vec<Ask>) -> Vec<Answer> {
        // Only the newest change of a character counts, and one scan answers every wait for one.
        let mut edits: Vec<(String, u64, Goals, u64)> = Vec::new();
        let mut look: Option<(String, u64, bool, bool)> = None;
        for ask in asks {
            match ask {
                Ask::Edit { login, seq, goals, by_command } => {
                    edits.retain(|(l, ..)| *l != login);
                    edits.push((login, seq, goals, by_command));
                }
                Ask::Look { login, seq, bank, open } => {
                    let (b, o) = look
                        .as_ref()
                        .filter(|(l, ..)| *l == login)
                        .map_or((false, false), |&(_, _, b, o)| (b, o));
                    look = Some((login, seq, bank || b, open || o));
                }
            }
        }
        let mut out = Vec::new();
        for (login, seq, goals, by_command) in edits {
            self.seen = self.seen.max(seq);
            if by_command != changes_by_command() {
                // Saving would undo what the command changed, so the file is read again instead.
                self.book = None;
                let opened = Some(self.opened(&login));
                let not_saved = Some(STALE.into());
                let view = self.view(&login);
                out.push(Answer { login, seq: self.seen, looked: false, opened, not_saved, view });
                continue;
            }
            let not_saved = match self.book(&login) {
                Ok(book) => {
                    book.goals = goals;
                    book.save().err()
                }
                Err(why) => Some(why.clone()),
            };
            let view = self.view(&login);
            out.push(Answer { login, seq: self.seen, looked: false, opened: None, not_saved, view });
        }
        if let Some((login, seq, bank, open)) = look {
            self.seen = self.seen.max(seq);
            if open {
                // A command may have changed the file since it was read.
                self.book = None;
            }
            let opened = open.then(|| self.opened(&login));
            let found = self.look(&login, bank);
            self.scan = found.map(|s| (login.clone(), s));
            let view = self.view(&login);
            out.push(Answer { login, seq: self.seen, looked: true, opened, not_saved: None, view });
        }
        out
    }

    fn opened(&mut self, login: &str) -> Opened {
        match self.book(login) {
            Ok(b) => Opened { goals: b.goals.clone(), read_only: b.read_only, note: b.note.clone() },
            Err(why) => Opened {
                goals: Goals::default(),
                read_only: true,
                note: Some(format!("Your goals can't be opened: {why}")),
            },
        }
    }

    fn view(&mut self, login: &str) -> Option<(View, Arc<Choices>)> {
        // Read each time: a run adds to it.
        let times = SpendBook::shared()
            .account_key(login)
            .ok()
            .map(|key| TimeBook::open(&self.folders.goals, &key));
        let goals = self.book(login).as_ref().map_or_else(|_| Goals::default(), |b| b.goals.clone());
        let scan = self.scan.as_ref().filter(|(l, _)| l == login).map(|(_, s)| s)?;
        let mut problem = None;
        if self.facts.is_none() {
            match WikiFacts::load(&self.folders.lists) {
                Ok(facts) => self.facts = Some(facts),
                Err(why) => {
                    problem = Some(format!(
                        "The quest and item lists could not be read, so reputations, stories and some classes are missing ({why})."
                    ));
                }
            }
        }
        // Without the lists, the wiki still names the classes.
        let spare = match self.facts {
            Some(_) => None,
            None => WikiFacts::new(CsvFacts::default()).ok(),
        };
        let none = CsvFacts::default();
        let facts: &dyn Facts = match self.facts.as_ref().or(spare.as_ref()) {
            Some(facts) => facts,
            None => &none,
        };
        let mut view = view(scan, &goals, facts, times.as_ref());
        view.notes.extend(problem);
        let mut choices = Choices::new(scan, facts);
        choices.purchases.clone_from(&goals.options.approved_purchases);
        if goals.list().iter().any(|g| matches!(g.kind, GoalKind::Class { .. } | GoalKind::Classes { .. })) {
            let mut held = self.bot.state.inventory_list();
            held.extend(self.bot.state.bank_list());
            if self.data.is_none() {
                self.data = grimlite_bot::script_library::data::RefData::load(&self.folders.lists).ok();
            }
            if let Some(data) = &self.data {
                for step in plan(scan, &goals, facts).steps {
                    if let Target::Class { name } = step.target {
                        choices.purchases.extend(grimlite_bot::aio::classes::purchases(data, facts, &name, &held));
                    }
                }
            }
        }
        Some((view, Arc::new(choices)))
    }
}

/// The thread that does the reading, and the line to it. It ends when this is dropped.
pub(super) struct Looker {
    asks: mpsc::Sender<Ask>,
    answers: mpsc::Receiver<Answer>,
    alive: Arc<AtomicBool>,
}

impl Looker {
    pub fn start(bot: Arc<Bot>, folders: Folders, ctx: Context) -> Result<Self, String> {
        let (asks, waiting) = mpsc::channel::<Ask>();
        let (tell, answers) = mpsc::channel();
        let alive = Arc::new(AtomicBool::new(true));
        let mut worker = Worker {
            bot,
            folders,
            alive: alive.clone(),
            facts: None,
            data: None,
            book: None,
            scan: None,
            seen: 0,
        };
        std::thread::Builder::new()
            .name("beastquest-aio-look".into())
            .spawn(move || {
                while let Ok(first) = waiting.recv() {
                    let mut asks = vec![first];
                    asks.extend(waiting.try_iter());
                    for answer in worker.answer(asks) {
                        if tell.send(answer).is_err() {
                            return;
                        }
                    }
                    ctx.request_repaint();
                }
            })
            .map_err(|e| format!("The scan could not start: {e}"))?;
        Ok(Self { asks, answers, alive })
    }

    /// False when the thread is gone.
    pub fn ask(&self, ask: Ask) -> bool {
        self.asks.send(ask).is_ok()
    }

    /// The next answer, if one is ready. `Err` when the thread is gone.
    pub fn next(&self) -> Result<Option<Answer>, ()> {
        match self.answers.try_recv() {
            Ok(answer) => Ok(Some(answer)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(()),
        }
    }
}

impl Drop for Looker {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
    }
}
