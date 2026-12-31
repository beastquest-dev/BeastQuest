//! Readable progress for a running script or quest chain.
//!
//! The runner reports each step it starts. Steps map to named phases (travelling, accepting
//! quest, hunting, turning in, respawning), each with its own timeout. A quest chain also carries
//! a [`RunPlan`] that ties every compiled step back to the chain line it came from, so progress
//! can say "story line 2 of 5" or "farming pass 3 of 10".
//!
//! For a quest chain a timeout stops the run with a plain-words reason: what was being tried and
//! the likely cause. For a plain `.gbot` the same text is kept as a warning and the script keeps
//! going, since the owner wrote its loops and may mean them.
//!
//! Besides the phase limits, one watch covers the whole run ([`ProgressTracker::watch`]): it
//! keeps two clocks: activity (hits, kills, gold, XP, travel) and goal progress (the goal item's
//! count, the run's quests, a new map). It reports a stall for no activity at all (8 minutes by
//! default), for activity that never moves the goal, or for a named cause such as 10 deaths
//! without a kill. Each stall is tagged transient (recovery may clear it) or data (it comes back
//! until the script or the game changes). Everything is read from counts the packets feed
//! (`handlers::progress_signals`) and from the game state, never from a game call, so a blocked
//! game cannot hold the watch up. Paused, logged out, relogging, loading a map, a route that is
//! not Safe and the owner's own actions hold both clocks.
//!
//! With recovery on ([`ProgressTracker::set_recovery`]), a run where nothing happens, that keeps
//! dying or whose monster is missing is first helped along: back into the room, join the map
//! again, log in again, each once per stall and inside fixed limits. Only then does it stop.
//! This module decides the step; the runner takes it.

use crate::engine::run_record::RecoveryRung;
use crate::gbot::{BotCommand, BotConfig};
use crate::handlers::progress_signals::{ProgressSignals, Refusal, ServerText, SignalCounts};
use crate::state::{GameState, RoomMonster, SimpleItem};
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    Starting,
    Travelling,
    AcceptingQuest,
    Hunting,
    TurningIn,
    Respawning,
    /// Any other step (buffs, waits, settings).
    Working,
    Finished,
    Stopped,
    Failed,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Starting => "starting",
            Self::Travelling => "travelling",
            Self::AcceptingQuest => "accepting quest",
            Self::Hunting => "hunting",
            Self::TurningIn => "turning in",
            Self::Respawning => "respawning",
            Self::Working => "running a step",
            Self::Finished => "finished",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }

    /// Phase a step belongs to; `None` for steps that only steer (conditions, labels, jumps).
    pub fn of_command(cmd: &BotCommand) -> Option<Self> {
        Some(match cmd {
            BotCommand::Join { .. } | BotCommand::MoveToCell { .. } => Self::Travelling,
            BotCommand::AcceptQuest { .. } | BotCommand::AddQuestList { .. } => {
                Self::AcceptingQuest
            }
            BotCommand::Kill { .. }
            | BotCommand::KillFor { .. }
            | BotCommand::ShortHunt { .. }
            | BotCommand::QuestHunt { .. } => Self::Hunting,
            BotCommand::CompleteQuest { .. } => Self::TurningIn,
            _ if cmd.is_statement() => return None,
            BotCommand::Label { .. }
            | BotCommand::GotoLabel { .. }
            | BotCommand::Index { .. }
            | BotCommand::Int { .. }
            | BotCommand::SetVar { .. }
            | BotCommand::Blank { .. }
            | BotCommand::Log { .. }
            | BotCommand::Stop
            | BotCommand::Restart => return None,
            _ => Self::Working,
        })
    }
}

/// How long each phase may take. Hunting counts time since the last kill or item gained.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PhaseTimeouts {
    pub travelling: Duration,
    pub accepting_quest: Duration,
    pub hunting_no_progress: Duration,
    pub turning_in: Duration,
    pub respawning: Duration,
}

impl Default for PhaseTimeouts {
    fn default() -> Self {
        Self {
            travelling: Duration::from_secs(60),
            accepting_quest: Duration::from_secs(15),
            hunting_no_progress: Duration::from_secs(120),
            turning_in: Duration::from_secs(15),
            respawning: Duration::from_secs(45),
        }
    }
}

impl PhaseTimeouts {
    /// The same short limit for every phase (tests).
    pub fn all(d: Duration) -> Self {
        Self {
            travelling: d,
            accepting_quest: d,
            hunting_no_progress: d,
            turning_in: d,
            respawning: d,
        }
    }

    pub fn for_phase(&self, phase: Phase) -> Option<Duration> {
        match phase {
            Phase::Travelling => Some(self.travelling),
            Phase::AcceptingQuest => Some(self.accepting_quest),
            Phase::Hunting => Some(self.hunting_no_progress),
            Phase::TurningIn => Some(self.turning_in),
            Phase::Respawning => Some(self.respawning),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Story,
    Farm,
}

/// What to check right after a chain step, before moving on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verify {
    /// The quest shows as in progress.
    Accepted(i32),
    /// The quest is no longer in progress (the turn-in went through).
    TurnedIn(i32),
    /// The player is in this map (base name, no room number).
    Arrived(String),
}

/// Ties one compiled step back to its chain line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanEntry {
    pub section: Section,
    /// 1-based line number inside its section.
    pub line: usize,
    pub quest: i32,
    pub map: String,
    pub cell: String,
    pub pad: String,
    pub monster: String,
    pub item: String,
    pub count: u32,
    pub temp: bool,
    pub verify: Option<Verify>,
}

/// Extra facts about a compiled quest chain, one slot per compiled step.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunPlan {
    pub name: String,
    pub story_lines: usize,
    pub farm_lines: usize,
    /// `None` without a farm section; `Some(0)` farms until stopped.
    pub passes: Option<u32>,
    /// ACs the caller lets this run spend. Nothing hands out more than 0 unless the owner did.
    pub ac_allowance: u64,
    pub entries: Vec<Option<PlanEntry>>,
    /// Step index of the farm loop's start label; reaching it starts a new pass.
    pub pass_start: Option<usize>,
}

impl RunPlan {
    pub fn entry(&self, idx: usize) -> Option<&PlanEntry> {
        self.entries.get(idx).and_then(Option::as_ref)
    }
}

/// What the `state` read and the `bot.progress` event carry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ProgressSnapshot {
    pub running: bool,
    pub script: String,
    /// `quest_chain` or `gbot`.
    pub kind: &'static str,
    pub phase: Phase,
    /// The phase in plain words with its place in the chain, e.g.
    /// `farming pass 3 of 10: hunting`.
    pub phase_label: String,
    /// What the step is doing, e.g. `Hunting Frogzard for Frogzard Tooth x5`.
    pub detail: String,
    /// 1-based step number in the compiled script.
    pub step: usize,
    pub steps: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<Section>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass: Option<u32>,
    /// 0 means until stopped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passes: Option<u32>,
    /// The current phase's limit in seconds, if it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    pub deaths: u32,
    /// Why the run stopped early, in plain words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The failure is a refusal (a right taken back, a use not allowed), not a failed step.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub denied: bool,
    /// A timeout seen in a plain `.gbot` run, which keeps going.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Set when the whole run stopped moving forward; cleared when progress is seen again. The
    /// plain-words reason is in `failure` (a quest chain, which stops) or `warning`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stall: Option<StallInfo>,
    /// Counts up with every change, so a reader can tell updates apart.
    pub seq: u64,
}

/// What the watchdog should measure to see hunting progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    None,
    Item { name: String, temp: bool },
    Kills,
}

/// Result of one watchdog check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tick {
    Nothing,
    /// A plain `.gbot` passed a phase limit; keep running, show the warning.
    Warned(ProgressSnapshot),
    /// A quest chain passed a phase limit; stop the run.
    TimedOut(ProgressSnapshot),
    /// A quest chain passed a phase limit and recovery has a step left to try first.
    Recover { climb: Climb, reason: String },
}

struct Inner {
    snap: ProgressSnapshot,
    clock: Instant,
    plan: Option<Arc<RunPlan>>,
    probe: Probe,
    probe_value: i64,
    warned_seq: Option<u64>,
    watch: RunWatch,
}

pub struct ProgressTracker {
    inner: Mutex<Inner>,
    timeouts: RwLock<PhaseTimeouts>,
    signals: Arc<ProgressSignals>,
    /// Open [`HoldGuard`]s.
    holds: AtomicU32,
}

impl Default for ProgressTracker {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                snap: ProgressSnapshot {
                    kind: "gbot",
                    phase_label: Phase::Idle.label().into(),
                    ..ProgressSnapshot::default()
                },
                clock: crate::clock::now(),
                plan: None,
                probe: Probe::None,
                probe_value: 0,
                warned_seq: None,
                watch: RunWatch::default(),
            }),
            timeouts: RwLock::new(PhaseTimeouts::default()),
            signals: Arc::new(ProgressSignals::default()),
            holds: AtomicU32::new(0),
        }
    }
}

impl ProgressTracker {
    pub fn timeouts(&self) -> PhaseTimeouts {
        *self.timeouts.read()
    }

    pub fn set_timeouts(&self, t: PhaseTimeouts) {
        *self.timeouts.write() = t;
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        self.inner.lock().snap.clone()
    }

    /// Whether the current run is a quest chain (timeouts stop it).
    pub fn is_strict(&self) -> bool {
        self.inner.lock().plan.is_some()
    }

    pub fn probe(&self) -> Probe {
        self.inner.lock().probe.clone()
    }

    pub fn start(
        &self,
        script: &str,
        steps: usize,
        plan: Option<Arc<RunPlan>>,
        now: Instant,
    ) -> ProgressSnapshot {
        let mut g = self.inner.lock();
        let seq = g.snap.seq + 1;
        let kind = if plan.is_some() { "quest_chain" } else { "gbot" };
        g.snap = ProgressSnapshot {
            running: true,
            script: script.to_string(),
            kind,
            phase: Phase::Starting,
            phase_label: Phase::Starting.label().into(),
            detail: format!("Starting {script}"),
            step: 0,
            steps,
            passes: plan.as_ref().and_then(|p| p.passes),
            seq,
            ..ProgressSnapshot::default()
        };
        g.plan = plan;
        g.clock = now;
        g.probe = Probe::None;
        g.warned_seq = None;
        g.watch = RunWatch {
            last_tick: Some(now),
            ..RunWatch::default()
        };
        self.signals.set_goals(std::iter::empty::<String>());
        self.signals.begin_run();
        g.snap.clone()
    }

    /// Records the step about to run. Returns a snapshot to publish when something changed.
    pub fn enter(&self, idx: usize, cmd: &BotCommand, now: Instant) -> Option<ProgressSnapshot> {
        let mut g = self.inner.lock();
        // A Delay step waits on purpose: its own time is not time without activity, up to
        // DECLARED_WAIT_CAP. Any other step ends it.
        g.watch.step_wait = match cmd {
            BotCommand::Delay { ms } => Some((
                g.watch.active,
                Duration::from_millis(*ms).min(DECLARED_WAIT_CAP),
            )),
            _ => None,
        };
        let plan = g.plan.clone();
        let mut changed = false;
        if plan.as_ref().and_then(|p| p.pass_start) == Some(idx) {
            g.snap.pass = Some(g.snap.pass.unwrap_or(0) + 1);
            changed = true;
        }
        let Some(phase) = Phase::of_command(cmd) else {
            if changed {
                refresh_label(&mut g.snap);
                bump(&mut g.snap);
                return Some(g.snap.clone());
            }
            return None;
        };
        let entry = plan.as_ref().and_then(|p| p.entry(idx));
        let (section, line, lines) = match (entry, plan.as_ref()) {
            (Some(e), Some(p)) => (
                Some(e.section),
                Some(e.line),
                Some(match e.section {
                    Section::Story => p.story_lines,
                    Section::Farm => p.farm_lines,
                }),
            ),
            _ => (None, None, None),
        };
        let detail = describe(cmd, entry);
        g.watch.hunt = if phase == Phase::Hunting { hunt_spec(cmd) } else { None };
        let same_place = g.snap.phase == phase && g.snap.section == section && g.snap.line == line;
        // A plain script that loops on one kill step is still the same phase; the clock only
        // restarts when the phase or the chain line changes, or progress is seen.
        if !same_place {
            g.clock = now;
            g.warned_seq = None;
        }
        g.snap.step = idx + 1;
        if !same_place || g.snap.detail != detail || changed {
            g.snap.phase = phase;
            g.snap.section = section;
            g.snap.line = line;
            g.snap.lines = lines;
            g.snap.detail = detail;
            g.snap.timeout_secs = self.timeouts.read().for_phase(phase).map(|d| d.as_secs());
            g.probe = probe_for(cmd);
            refresh_label(&mut g.snap);
            bump(&mut g.snap);
            return Some(g.snap.clone());
        }
        None
    }

    /// Marks the start of a respawn wait.
    pub fn respawning(&self, now: Instant) -> ProgressSnapshot {
        let mut g = self.inner.lock();
        g.snap.deaths += 1;
        g.snap.phase = Phase::Respawning;
        g.snap.detail = "Waiting to respawn".into();
        g.snap.timeout_secs = Some(self.timeouts.read().respawning.as_secs());
        g.clock = now;
        g.warned_seq = None;
        refresh_label(&mut g.snap);
        bump(&mut g.snap);
        g.snap.clone()
    }

    /// Restarts the phase clock without a new event (resume after pause, progress seen).
    pub fn touch(&self, now: Instant) {
        self.inner.lock().clock = now;
    }

    /// Checks the current phase against its limit. `probe_value` reads the hunting measure
    /// (item count or kills); a change counts as progress. It is called with no lock held.
    pub fn tick(&self, now: Instant, probe_value: impl FnOnce(&Probe) -> i64) -> Tick {
        let probe = {
            let g = self.inner.lock();
            (g.snap.running && g.snap.phase == Phase::Hunting && g.probe != Probe::None)
                .then(|| g.probe.clone())
        };
        let value = probe.as_ref().map(probe_value);
        let mut g = self.inner.lock();
        if !g.snap.running {
            return Tick::Nothing;
        }
        if g.watch.ladder.busy() {
            g.clock = now;
            return Tick::Nothing;
        }
        let phase = g.snap.phase;
        let Some(limit) = self.timeouts.read().for_phase(phase) else {
            return Tick::Nothing;
        };
        if let (Some(read_for), Some(v)) = (probe, value)
            && phase == Phase::Hunting
            && g.probe == read_for
            && v != g.probe_value
        {
            g.probe_value = v;
            g.clock = now;
            return Tick::Nothing;
        }
        if now.saturating_duration_since(g.clock) < limit {
            return Tick::Nothing;
        }
        let mut reason = timeout_reason(&g.snap, limit);
        if g.plan.is_some() {
            // Hunting and travelling can be freed by going back in. A quest the game does not
            // accept or turn in is the chain's own problem and still stops at once.
            if g.watch.ladder.rules.is_some() && matches!(phase, Phase::Hunting | Phase::Travelling) {
                let needs = if matches!(g.probe, Probe::Item { .. }) { Needs::Goal } else { Needs::Kill };
                match g.watch.climb(now, needs, None) {
                    Ok(climb) => return Tick::Recover { climb, reason },
                    Err(why) => reason = give_up_reason(&reason, &g.watch.ladder.used(), &why),
                }
            }
            g.snap.failure = Some(reason);
            g.snap.phase = Phase::Failed;
            g.snap.running = false;
            refresh_label(&mut g.snap);
            bump(&mut g.snap);
            Tick::TimedOut(g.snap.clone())
        } else {
            if g.warned_seq.is_some() {
                return Tick::Nothing;
            }
            g.snap.warning = Some(reason);
            bump(&mut g.snap);
            g.warned_seq = Some(g.snap.seq);
            Tick::Warned(g.snap.clone())
        }
    }

    /// Ends the run because something it needed was refused. Shown as a failure, but no step of
    /// the run failed.
    pub fn deny(&self, reason: String) -> ProgressSnapshot {
        self.fail(reason);
        let mut g = self.inner.lock();
        g.snap.denied = true;
        bump(&mut g.snap);
        g.snap.clone()
    }

    /// Ends the run with a failure found by a check after a step.
    pub fn fail(&self, reason: String) -> ProgressSnapshot {
        let mut g = self.inner.lock();
        g.snap.failure = Some(reason);
        g.snap.phase = Phase::Failed;
        g.snap.running = false;
        refresh_label(&mut g.snap);
        bump(&mut g.snap);
        g.snap.clone()
    }

    /// Ends the run. `reached_stop` is true when the script ended on its own Stop step. Returns
    /// `None` when the run already failed (that snapshot was published).
    pub fn finish(&self, reached_stop: bool) -> Option<ProgressSnapshot> {
        let mut g = self.inner.lock();
        if g.snap.phase == Phase::Failed {
            g.snap.running = false;
            return None;
        }
        g.snap.running = false;
        g.snap.phase = if reached_stop {
            Phase::Finished
        } else {
            Phase::Stopped
        };
        g.snap.detail = if reached_stop {
            "The script reached its end".into()
        } else {
            "Stopped before the end".into()
        };
        g.snap.timeout_secs = None;
        refresh_label(&mut g.snap);
        bump(&mut g.snap);
        Some(g.snap.clone())
    }
}

fn bump(s: &mut ProgressSnapshot) {
    s.seq += 1;
}

fn refresh_label(s: &mut ProgressSnapshot) {
    let phase = s.phase.label();
    s.phase_label = match (s.section, s.line, s.lines) {
        _ if matches!(s.phase, Phase::Finished | Phase::Stopped | Phase::Failed) => {
            phase.to_string()
        }
        (Some(Section::Farm), _, _) => match (s.pass, s.passes) {
            (Some(p), Some(0)) => format!("farming pass {p} (until stopped): {phase}"),
            (Some(p), Some(n)) => format!("farming pass {p} of {n}: {phase}"),
            _ => format!("farming: {phase}"),
        },
        (Some(Section::Story), Some(l), Some(n)) => format!("story line {l} of {n}: {phase}"),
        _ => phase.to_string(),
    };
}

fn probe_for(cmd: &BotCommand) -> Probe {
    match cmd {
        BotCommand::KillFor {
            item_name, is_temp, ..
        }
        | BotCommand::ShortHunt {
            item_name, is_temp, ..
        } if !item_name.trim().is_empty() && !item_name.contains(',') => Probe::Item {
            name: item_name.trim().to_string(),
            temp: *is_temp,
        },
        BotCommand::Kill { .. }
        | BotCommand::KillFor { .. }
        | BotCommand::ShortHunt { .. }
        | BotCommand::QuestHunt { .. } => Probe::Kills,
        _ => Probe::None,
    }
}

fn describe(cmd: &BotCommand, entry: Option<&PlanEntry>) -> String {
    match cmd {
        BotCommand::Join { map, cell, pad } => format!("Travelling to {map}, {cell}, {pad}"),
        BotCommand::MoveToCell { cell, pad } => format!("Moving to {cell}, {pad}"),
        BotCommand::AcceptQuest { quest_id } | BotCommand::AddQuestList { quest_id, .. } => {
            format!("Accepting quest {quest_id}")
        }
        BotCommand::KillFor { monster, quest_id, .. } if *quest_id > 0 => {
            format!("Hunting {monster} until quest {quest_id} is ready to turn in")
        }
        BotCommand::KillFor {
            monster,
            item_name,
            quantity,
            ..
        } => format!("Hunting {monster} for {item_name} x{quantity}"),
        BotCommand::Kill { monster, .. } => match entry {
            Some(e) if e.quest > 0 => {
                format!("Hunting {monster} until quest {} is ready to turn in", e.quest)
            }
            _ => format!("Hunting {monster}"),
        },
        BotCommand::QuestHunt {
            monster, quest_id, ..
        } => format!("Hunting {monster} for quest {quest_id}"),
        BotCommand::CompleteQuest { quest_id, .. } => format!("Turning in quest {quest_id}"),
        other => other.to_string(),
    }
}

/// The plain-words reason for a phase that ran past its limit: what was tried and the likely
/// cause.
pub fn timeout_reason(s: &ProgressSnapshot, limit: Duration) -> String {
    let secs = limit.as_secs().max(1);
    let place = match (s.section, s.line) {
        (Some(Section::Story), Some(l)) => format!(" (story line {l})"),
        (Some(Section::Farm), Some(l)) => format!(" (farm line {l})"),
        _ => String::new(),
    };
    match s.phase {
        Phase::Travelling => format!(
            "{}{place} did not finish within {secs} seconds. Likely cause: the map name or cell is wrong, the map needs membership or a story unlock, or the server is slow to load it.",
            s.detail
        ),
        Phase::AcceptingQuest => format!(
            "{}{place} did not finish within {secs} seconds. Likely cause: the quest is locked (an earlier quest, a level or membership is needed) or the quest ID is wrong.",
            s.detail
        ),
        Phase::Hunting => format!(
            "{}{place} made no progress for {secs} seconds. Likely cause: the monster is not in this map or cell, the item does not drop from it, or the quest was not accepted so its items do not drop.",
            s.detail
        ),
        Phase::TurningIn => format!(
            "{}{place} did not finish within {secs} seconds. Likely cause: an item the quest needs is missing, or the quest was never accepted.",
            s.detail
        ),
        Phase::Respawning => format!(
            "Waiting to respawn{place} took longer than {secs} seconds. Likely cause: the game did not bring the character back; check the game window."
        ),
        _ => format!("{}{place} took longer than {secs} seconds.", s.detail),
    }
}

/// Plain-words reason for a failed check right after a chain step.
pub fn verify_reason(v: &Verify, entry: &PlanEntry, waited: Duration) -> String {
    let secs = waited.as_secs().max(1);
    let place = match entry.section {
        Section::Story => format!("story line {}", entry.line),
        Section::Farm => format!("farm line {}", entry.line),
    };
    match v {
        Verify::Accepted(q) => format!(
            "Accepting quest {q} ({place}) did not work within {secs} seconds. Likely cause: the quest is locked (an earlier quest, a level or membership is needed), the quest ID is wrong, or it can only be done once and is already done."
        ),
        Verify::TurnedIn(q) => format!(
            "Turning in quest {q} ({place}) did not work within {secs} seconds. Likely cause: an item the quest needs is missing or not picked up, or the quest was not accepted."
        ),
        Verify::Arrived(map) => format!(
            "Travelling to {map} ({place}) did not work within {secs} seconds. Likely cause: the map name is wrong, the map needs membership or a story unlock, or the server refused the move."
        ),
    }
}

// ---------------------------------------------------------------- the whole-run watch

/// No activity at all for this long: the run is stalled.
pub const ACTIVITY_WINDOW: Duration = Duration::from_secs(8 * 60);
/// The activity window for a script the owner marked "this script waits on purpose".
pub const WAITS_ON_PURPOSE_WINDOW: Duration = Duration::from_secs(20 * 60);
/// The longest window a declared helper wait can ask for.
pub const DECLARED_WAIT_CAP: Duration = Duration::from_secs(30 * 60);
/// Fighting with no goal change for this long is "kills without goal progress".
pub const GOAL_WINDOW: Duration = Duration::from_secs(20 * 60);
/// A hit or a kill keeps the run "fighting" this long after it (BeastQuest's choice). Only
/// fighting time counts toward [`GOAL_WINDOW`]: a script walking a town map with no hunt step
/// is not killing without goal progress, however long the goal stays where it is.
pub const FIGHT_GAP: Duration = Duration::from_secs(60);
/// Kills of the run's monsters with no goal change before "kills without goal progress".
pub const KILLS_WITHOUT_GOAL: u64 = 150;
/// The same with the owner's "rare drop" switch on.
pub const RARE_DROP_KILLS: u64 = 600;
/// With a known drop rate the kill limit is at least this many drops' worth of kills
/// (BeastQuest's choice), and at most [`MAX_KILL_LIMIT`].
pub const DROPS_WORTH_OF_KILLS: f64 = 3.0;
pub const MAX_KILL_LIMIT: u64 = 10_000;
/// Recovery rungs a script that waits on purpose skips (rung 1 resets the target).
pub const WAITING_SKIPS_RUNGS: [u8; 1] = [1];
/// A gap between two checks counts at most this long (the Mac slept, or a check was held up),
/// so waking up never makes a stall at once. The runner checks every 200 ms.
pub const MAX_CHECK_GAP: Duration = Duration::from_secs(60);
/// A map load holds the clocks for at most this long (BeastQuest's choice); a load that never
/// ends counts after it.
pub const MAP_LOAD_HOLD: Duration = Duration::from_secs(120);
/// A recovery move that has not arrived after this much run time is given up, and moves count
/// as progress again (BeastQuest's choice: a jump or a join takes seconds; held time, such as a
/// map load, does not count toward it).
pub const RECOVERY_MOVE_LIMIT: Duration = Duration::from_secs(180);
/// Deaths without a kill.
pub const DEATHS_WITHOUT_KILL: u32 = 10;
/// This long without a kill, from the first death on, with at least [`DEATH_STREAK_DEATHS`].
pub const DEATH_STREAK: Duration = Duration::from_secs(15 * 60);
pub const DEATH_STREAK_DEATHS: u32 = 2;
/// The same quest refused (accept or turn-in) this many times within this long.
pub const QUEST_REFUSALS: (usize, Duration) = (10, Duration::from_secs(120));
/// The server's one-time-quest refusal this many times within this long.
pub const ONE_TIME_REFUSALS: (usize, Duration) = (8, Duration::from_secs(60));
/// The server's missing-quest-progress refusal this many times within this long.
pub const MISSING_PROGRESS_REFUSALS: (usize, Duration) = (5, Duration::from_secs(120));
/// The hunt step's monster missing from the loaded map this long.
pub const MONSTER_MISSING: Duration = Duration::from_secs(90);

const MAX_QUESTS_TRACKED: usize = 64;
const MAX_WINDOW_ENTRIES: usize = 64;
const MAX_NAMES_IN_REASON: usize = 80;
/// How many missing quest items a stall's reason names.
const LACKING_NAMED: usize = 3;

/// Why a run counts as stalled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StallCause {
    /// No activity at all for the activity window.
    NoActivity,
    /// Kills (or activity) go on and the goal does not move.
    KillsWithoutGoal,
    /// [`DEATHS_WITHOUT_KILL`] deaths without a kill.
    DeathsWithoutKill,
    /// [`DEATH_STREAK`] without a kill, with deaths in it.
    DeathStreak,
    /// The hunt step's monster is not in the loaded map.
    MonsterNotInMap,
    /// The server's one-time-quest refusal again and again.
    OneTimeQuest,
    /// One quest's accept or turn-in refused again and again.
    QuestRefused,
    /// The server's missing-quest-progress refusal again and again.
    MissingQuestProgress,
    /// A goal asks for more than one stack holds, and a full stack is held.
    GoalAboveMaxStack,
}

/// Whether a stall may clear by itself (recovery is worth trying) or comes from the script's
/// data or the game's rules (it will happen again until something changes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CauseKind {
    Transient,
    Data,
}

/// The tag table. `repeat`: the same cause was reported before in this run. `rejoined`: the
/// map was rejoined by recovery and that was confirmed. `coded`: the goal checks gave the
/// refused quest a reason code.
pub fn cause_kind(cause: StallCause, repeat: bool, rejoined: bool, coded: bool) -> CauseKind {
    use CauseKind::{Data, Transient};
    match cause {
        StallCause::NoActivity | StallCause::DeathsWithoutKill | StallCause::DeathStreak => Transient,
        StallCause::KillsWithoutGoal => {
            if repeat {
                Data
            } else {
                Transient
            }
        }
        StallCause::MonsterNotInMap => {
            if rejoined {
                Data
            } else {
                Transient
            }
        }
        StallCause::QuestRefused => {
            if coded {
                Data
            } else {
                Transient
            }
        }
        StallCause::OneTimeQuest | StallCause::MissingQuestProgress | StallCause::GoalAboveMaxStack => Data,
    }
}

/// What a stall report carries besides its plain-words reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StallInfo {
    pub cause: StallCause,
    pub kind: CauseKind,
    /// The activity window in force, in seconds.
    pub window_secs: u64,
    /// Recovery rungs to skip: rung 1 for a script that waits on purpose.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped_rungs: Vec<u8>,
}

/// One stall report from [`ProgressTracker::watch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stall {
    pub info: StallInfo,
    /// What was seen and the likely cause, in plain words. May hold text from the script.
    pub reason: String,
    /// The snapshot to publish.
    pub snapshot: ProgressSnapshot,
    /// A quest chain stops; a plain `.gbot` keeps going with the reason as its warning. With
    /// recovery on ([`ProgressTracker::set_recovery`]) either one stops when recovery gave up.
    pub stops_run: bool,
    /// The recovery step to try now. The run goes on.
    pub recover: Option<Climb>,
}

/// What the watch reads at one check. [`Observation::read`] fills it from one tab without a
/// game call; tests build it by hand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Observation {
    pub counts: SignalCounts,
    /// Refusals the server sent since the last read.
    pub refusals: Vec<Refusal>,
    pub paused: bool,
    pub logged_in: bool,
    pub map_loading: bool,
    pub map: String,
    pub cell: String,
    pub xp: i64,
    pub gold: i64,
    /// Changes when a quest is accepted or dropped, or becomes ready to turn in.
    pub quests: u64,
    /// For a hunt step: whether its monster is in the loaded map. `None` without a hunt step,
    /// for a monster that cannot be checked by name, while the map is not loaded, or before any
    /// map's monsters were read.
    pub hunt_monster_listed: Option<bool>,
    /// A goal item that asks for more than one stack holds while a full stack is held.
    pub stack_blocked: Option<String>,
    /// What the accepted quests still lack, the quests closest to done first.
    pub lacking: Vec<Lacking>,
}

/// An item an accepted quest still lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lacking {
    pub quest: i32,
    pub item: String,
    pub have: i32,
    pub need: i32,
}

impl Observation {
    /// Reads this tab's counts and game state. Makes no game call and holds no lock across one.
    pub fn read(bot: &crate::Bot, paused: bool) -> Self {
        let signals = bot.progress.signals();
        let counts = signals.counts();
        let refusals = signals.drain_refusals();
        let (hunt, targets) = bot.progress.hunt_and_targets();
        let logged_in = bot.state.is_logged_in();
        let (map_loading, map, cell, xp, gold) = {
            let p = bot.state.player.read();
            (p.map_loading, p.map.clone(), p.cell.clone(), p.xp, p.gold)
        };
        let quests = quest_marks(&bot.state);
        let hunt_monster_listed = match hunt {
            Some(names) if logged_in && !map_loading => {
                let monsters = bot.state.monsters.read();
                (!monsters.is_empty()).then(|| monster_listed(&names, &monsters))
            }
            _ => None,
        };
        let stack_blocked = if logged_in {
            let inv = bot.state.inventory.read();
            let temp = bot.state.temp_inventory.read();
            stack_blocked(&targets, inv.iter().chain(temp.iter()))
        } else {
            None
        };
        Self {
            counts,
            refusals,
            paused,
            logged_in,
            map_loading,
            map,
            cell,
            xp,
            gold,
            quests,
            hunt_monster_listed,
            stack_blocked,
            lacking: if logged_in { lacking(&bot.state) } else { Vec::new() },
        }
    }
}

/// What the accepted quests still lack: the quests with the fewest missing items first.
fn lacking(state: &GameState) -> Vec<Lacking> {
    let mut quests: Vec<Vec<Lacking>> = state
        .quest_list()
        .into_iter()
        .filter(|q| q.accepted)
        .map(|q| {
            q.reqs
                .iter()
                .filter(|r| !r.name.trim().is_empty())
                .map(|r| Lacking {
                    quest: q.id,
                    item: r.name.trim().to_owned(),
                    have: state.item_qty(r.item_id, &r.name, r.is_temp),
                    need: r.required,
                })
                .filter(|l| l.have < l.need)
                .collect()
        })
        .collect();
    quests.sort_by_key(Vec::len);
    quests.into_iter().flatten().collect()
}

/// The sentence that names what the accepted quests still lack, or nothing. A refused quest
/// (`quest` above 0) names only its own items.
fn lacking_words(lacking: &[Lacking], quest: i32) -> String {
    let of: Vec<&Lacking> = lacking.iter().filter(|l| quest <= 0 || l.quest == quest).collect();
    if of.is_empty() {
        return String::new();
    }
    let named: Vec<String> = of
        .iter()
        .take(LACKING_NAMED)
        .map(|l| {
            let item: String = l.item.chars().take(MAX_NAMES_IN_REASON).collect();
            format!("{item} {}/{} (quest {})", l.have, l.need, l.quest)
        })
        .collect();
    let more = match of.len().saturating_sub(LACKING_NAMED) {
        0 => String::new(),
        n => format!(", and {n} more"),
    };
    format!(" Still needed: {}{more}.", named.join(", "))
}

/// A fingerprint of the accepted quests and which of them are ready to turn in.
pub(crate) fn quest_marks(state: &GameState) -> u64 {
    let accepted: Vec<(i32, Vec<crate::state::QuestReq>)> = state
        .quests
        .read()
        .values()
        .filter(|q| q.accepted)
        .map(|q| (q.id, q.reqs.clone()))
        .collect();
    let mut marks: Vec<(i32, bool)> = accepted
        .iter()
        .map(|(id, reqs)| {
            let ready = !reqs.is_empty()
                && reqs
                    .iter()
                    .all(|r| state.item_qty(r.item_id, &r.name, r.is_temp) >= r.required);
            (*id, ready)
        })
        .collect();
    marks.sort_unstable();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    marks.hash(&mut h);
    h.finish()
}

/// The live max stack of an item: `iStk` as the game sent it. `None` when the game did not send
/// one (the parsed default of 1 is not trusted). The field name is unconfirmed against the
/// live game.
fn live_max_stack(item: &SimpleItem) -> Option<i64> {
    if let Some(raw) = &item.raw {
        return raw.get("iStk").and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()));
    }
    (item.max_stack > 1).then_some(i64::from(item.max_stack))
}

/// The first goal whose quantity is above its item's live max stack while a full stack is held.
fn stack_blocked<'a>(targets: &[GoalTarget], items: impl Iterator<Item = &'a SimpleItem> + Clone) -> Option<String> {
    targets.iter().find_map(|t| {
        let item = items.clone().find(|i| i.name.trim().eq_ignore_ascii_case(&t.name))?;
        let max = live_max_stack(item)?;
        (max > 0 && t.qty > max && i64::from(item.qty) >= max).then(|| t.name.clone())
    })
}

/// Whether any of `names` (lower case, from a hunt step) is a monster of the loaded map. A name
/// matches like the game's own lookup: contained in the monster's name, or `id.<n>` (also
/// `id'`, `id:`, `id-`) for a room monster id.
pub fn monster_listed(names: &[String], monsters: &[RoomMonster]) -> bool {
    names.iter().any(|n| match monster_id(n) {
        Some(Some(id)) => monsters.iter().any(|m| m.mon_map_id == id),
        Some(None) => true,
        None => monsters.iter().any(|m| m.name.to_lowercase().contains(n.as_str())),
    })
}

/// `Some(Some(id))` for `id.<n>`, `Some(None)` for an id that does not read as a number.
fn monster_id(name: &str) -> Option<Option<i32>> {
    ["id'", "id.", "id:", "id-"]
        .iter()
        .find_map(|p| name.strip_prefix(p))
        .map(|rest| rest.trim().parse().ok())
}

/// The monster names a hunt step looks for, lower case; `None` when the step hunts any monster
/// or names one only through a variable.
fn hunt_spec(cmd: &BotCommand) -> Option<Vec<String>> {
    let monster = match cmd {
        BotCommand::Kill { monster, .. }
        | BotCommand::KillFor { monster, .. }
        | BotCommand::ShortHunt { monster, .. }
        | BotCommand::QuestHunt { monster, .. } => monster,
        _ => return None,
    };
    let names: Vec<String> = monster
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let unknown = |n: &String| n == "*" || n.contains(['[', '{']) || monster_id(n) == Some(None);
    (!names.is_empty() && !names.iter().any(unknown)).then_some(names)
}

/// One goal item and, when the script names a number, how many it wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalTarget {
    /// Lower case.
    pub name: String,
    /// 0 when the script names no number.
    pub qty: i64,
}

/// The run's goal: every hunt step's item and every quest chain line's item, with the largest
/// quantity asked for each. Names and numbers that come from a variable are left out. The
/// pickup list is not a goal.
pub fn goal_items(config: &BotConfig, plan: Option<&RunPlan>) -> Vec<GoalTarget> {
    let mut out: Vec<GoalTarget> = Vec::new();
    let mut add = |names: &str, qty: i64| {
        for part in names.split(',') {
            let p = part.trim();
            if p.is_empty() || p.contains(['[', '{']) {
                continue;
            }
            let name = crate::handlers::progress_signals::goal_name(p);
            match out.iter_mut().find(|t| t.name == name) {
                Some(t) => t.qty = t.qty.max(qty),
                None => out.push(GoalTarget { name, qty }),
            }
        }
    };
    let number = |s: &str| s.trim().parse::<i64>().unwrap_or(0).max(0);
    for cmd in &config.commands {
        if let BotCommand::KillFor { item_name, quantity, .. }
        | BotCommand::ShortHunt { item_name, quantity, .. }
        | BotCommand::QuestHunt { item_name, quantity, .. } = cmd
        {
            add(item_name, number(quantity));
        }
    }
    if let Some(plan) = plan {
        for e in plan.entries.iter().flatten() {
            add(&e.item, i64::from(e.count));
        }
    }
    normalize_goals(out)
}

/// One goal list for the watch and the packet counts: each name as
/// [`progress_signals::goal_name`](crate::handlers::progress_signals::goal_name) makes it
/// (trimmed, lower case, length-capped), empty names left out, a name given twice kept once
/// with the larger quantity, at most
/// [`MAX_GOALS`](crate::handlers::progress_signals::MAX_GOALS) in the order given.
pub fn normalize_goals(goals: Vec<GoalTarget>) -> Vec<GoalTarget> {
    use crate::handlers::progress_signals::{MAX_GOALS, goal_name};
    let mut out: Vec<GoalTarget> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for g in goals {
        let name = goal_name(&g.name);
        if name.is_empty() {
            continue;
        }
        let qty = g.qty.max(0);
        if let Some(&i) = at.get(&name) {
            out[i].qty = out[i].qty.max(qty);
            continue;
        }
        if out.len() >= MAX_GOALS {
            continue;
        }
        at.insert(name.clone(), out.len());
        out.push(GoalTarget { name, qty });
    }
    out
}

/// A move a recovery step makes. Until the game confirms it, a map or cell change is the
/// recovery's own and not progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryMove {
    /// A jump to this cell of the current map.
    Cell(String),
    /// A join of this map (a room number after `-` is ignored).
    Map(String),
}

impl RecoveryMove {
    fn reached(&self, obs: &Observation) -> bool {
        match self {
            Self::Cell(c) => obs.cell.eq_ignore_ascii_case(c.trim()),
            Self::Map(m) => base_map(&obs.map).eq_ignore_ascii_case(base_map(m)),
        }
    }
}

fn base_map(m: &str) -> &str {
    m.trim().split('-').next().unwrap_or("")
}

// ---------------------------------------------------------------- the recovery ladder

/// Recovery steps in any one hour, and in one run (owner's limits, 20261221).
pub const RECOVERIES_PER_HOUR: usize = 3;
pub const RECOVERIES_PER_RUN: u32 = 10;
/// At most one recovery relog in this long (owner's limit, 20261221).
pub const RELOG_SPACING: Duration = Duration::from_secs(20 * 60);
/// This much run time after a recovery step without a new stall ends that stall's climb, and
/// the next stall starts at the first step again (never less than two activity windows).
pub const STEADY_AFTER: Duration = Duration::from_secs(30 * 60);
/// The runner has this long to leave its step and start a recovery step.
pub const STEP_LETS_GO: Duration = Duration::from_secs(120);
/// The longest an in-game recovery step, and a recovery relog, may take. Past it the runner is
/// stuck inside the game and the run stops.
pub const IN_GAME_RUNG_LIMIT: Duration = Duration::from_secs(120);
pub const RELOG_RUNG_LIMIT: Duration = Duration::from_secs(12 * 60);

const HOUR: Duration = Duration::from_secs(60 * 60);
const RUNGS: [RecoveryRung; 3] = [RecoveryRung::Unstick, RecoveryRung::Rejoin, RecoveryRung::Relog];

/// How recovery may act in this run right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecoveryRules {
    /// Why a relog is not allowed, in plain words; `None` allows it.
    pub no_relog: Option<&'static str>,
}

/// One recovery step to take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Climb {
    pub rung: RecoveryRung,
    /// Recovery steps in this run so far, this one included.
    pub attempt: u32,
}

/// What proves a stall is over. Travel never does: a recovery step, and a script started over,
/// both travel without getting anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Needs {
    /// A hit, a kill, pay or a goal item.
    Fight,
    /// A kill or a goal item.
    Kill,
    /// A goal item.
    Goal,
}

/// What the last check showed the player get done.
#[derive(Clone, Copy, Debug, Default)]
struct Done {
    fight: bool,
    kill: bool,
    goal: bool,
}

impl Done {
    fn meets(self, needs: Needs) -> bool {
        match needs {
            Needs::Fight => self.fight || self.kill || self.goal,
            Needs::Kill => self.kill || self.goal,
            Needs::Goal => self.goal,
        }
    }
}

/// One stall being climbed out of.
struct Episode {
    needs: Needs,
    since: Instant,
    used: Vec<RecoveryRung>,
    /// Run time at the end of the last step.
    done_at: Duration,
}

/// Which recovery steps were taken and what is next. Each step is tried once per stall, in
/// order, inside the hourly, per-run and relog limits.
#[derive(Default)]
struct Ladder {
    /// `None`: recovery is off and the watch only reports.
    rules: Option<RecoveryRules>,
    episode: Option<Episode>,
    asked: Option<(RecoveryRung, Instant)>,
    doing: Option<(RecoveryRung, Instant)>,
    /// When the steps of the last hour started.
    taken: VecDeque<Instant>,
    total: u32,
    last_relog: Option<Instant>,
    recovered: Option<(RecoveryRung, u64)>,
}

impl Ladder {
    /// A step was asked for or is being done.
    fn busy(&self) -> bool {
        self.asked.is_some() || self.doing.is_some()
    }

    fn used(&self) -> Vec<RecoveryRung> {
        self.episode.as_ref().map(|e| e.used.clone()).unwrap_or_default()
    }

    /// The next step, or why there is none (empty when every step was tried).
    fn next(
        &mut self,
        now: Instant,
        needs: Needs,
        skipped: &[RecoveryRung],
        no_relog: Option<&'static str>,
    ) -> Result<Climb, String> {
        let rules = self.rules.unwrap_or_default();
        let episode = self.episode.get_or_insert_with(|| Episode {
            needs,
            since: now,
            used: Vec::new(),
            done_at: Duration::ZERO,
        });
        episode.needs = needs;
        let Some(rung) = RUNGS.into_iter().find(|r| !episode.used.contains(r) && !skipped.contains(r)) else {
            return Err(String::new());
        };
        if rung == RecoveryRung::Relog {
            if let Some(why) = no_relog.or(rules.no_relog) {
                return Err(format!("It did not log in again: {why}."));
            }
            if self.last_relog.is_some_and(|t| now.saturating_duration_since(t) < RELOG_SPACING) {
                return Err(format!(
                    "It did not log in again: it already did in the last {} minutes.",
                    RELOG_SPACING.as_secs() / 60
                ));
            }
        }
        if self.total >= RECOVERIES_PER_RUN {
            return Err(format!("The limit of {RECOVERIES_PER_RUN} recovery steps in one run is reached."));
        }
        while self.taken.front().is_some_and(|t| now.saturating_duration_since(*t) >= HOUR) {
            self.taken.pop_front();
        }
        if self.taken.len() >= RECOVERIES_PER_HOUR {
            return Err(format!("The limit of {RECOVERIES_PER_HOUR} recovery steps in an hour is reached."));
        }
        self.asked = Some((rung, now));
        Ok(Climb { rung, attempt: self.total + 1 })
    }

    /// Takes in what a check showed: progress ends the climb, and a step that was asked for
    /// and not started is dropped.
    fn see(&mut self, done: Done, now: Instant, active: Duration, window: Duration) {
        if self.doing.is_some() {
            return;
        }
        let Some(e) = &self.episode else { return };
        let steady = self.asked.is_none()
            && !e.used.is_empty()
            && active.saturating_sub(e.done_at) >= STEADY_AFTER.max(window * 2);
        if !(steady || done.meets(e.needs)) {
            return;
        }
        if let Some(rung) = e.used.last() {
            self.recovered = Some((*rung, now.saturating_duration_since(e.since).as_secs()));
        }
        self.asked = None;
        self.episode = None;
    }
}

/// A recovery step in the Script log's words.
pub fn rung_words(rung: RecoveryRung) -> &'static str {
    match rung {
        RecoveryRung::Unstick => "going back into the room",
        RecoveryRung::Rejoin => "joining the map again",
        RecoveryRung::Relog => "logging out and back in",
        RecoveryRung::RestartGame => "restarting the game",
        RecoveryRung::RestartScript => "starting the script over",
    }
}

/// The reason of a run that recovery could not save: the stall, what was tried, and why it
/// went no further.
fn give_up_reason(stall: &str, used: &[RecoveryRung], why: &str) -> String {
    let tried = if used.is_empty() {
        "Recovery tried nothing.".to_string()
    } else {
        let words: Vec<&str> = used.iter().map(|r| rung_words(*r)).collect();
        format!("Recovery tried {}, and it did not help.", words.join(", then "))
    };
    format!("{stall} {tried} {why}").trim_end().to_string()
}

/// What holds the watch's clocks besides pause, log-out and map loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// The runner is logging back in.
    Relogging,
    /// The owner is doing something by hand.
    OwnerAction,
    /// The connection route is not Safe.
    RouteNotSafe,
}

/// Holds the watch's clocks until dropped.
#[must_use = "the hold ends when this is dropped"]
pub struct HoldGuard<'a> {
    tracker: &'a ProgressTracker,
}

impl Drop for HoldGuard<'_> {
    fn drop(&mut self) {
        self.tracker.holds.fetch_sub(1, Ordering::AcqRel);
    }
}

struct PendingMove {
    target: RecoveryMove,
    /// A move or a map load was seen since the recovery asked for it.
    moved: bool,
    /// Where the character was and when (run time) at the first check after the ask.
    from: Option<(String, String, Duration)>,
}

/// How a pending recovery move ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoveEnd {
    /// Still on its way.
    Pending,
    /// It arrived.
    Arrived,
    /// It ended somewhere else, or never happened within [`RECOVERY_MOVE_LIMIT`].
    GaveUp,
}

impl PendingMove {
    fn check(&mut self, base: &Base, obs: &Observation, new_place: bool, active: Duration) -> MoveEnd {
        let (from_map, from_cell, since) = self
            .from
            .get_or_insert_with(|| (base.map.clone(), base.cell.clone(), active))
            .clone();
        self.moved |= new_place || obs.map_loading;
        if active.saturating_sub(since) >= RECOVERY_MOVE_LIMIT {
            return MoveEnd::GaveUp;
        }
        if obs.map_loading {
            return MoveEnd::Pending;
        }
        let left_map = !base_map(&obs.map).eq_ignore_ascii_case(base_map(&from_map));
        match &self.target {
            // A jump to the cell it is already in changes nothing on screen: it is over.
            RecoveryMove::Cell(_) if self.target.reached(obs) => MoveEnd::Arrived,
            RecoveryMove::Cell(_)
                if self.moved && (left_map || !obs.cell.eq_ignore_ascii_case(&from_cell)) =>
            {
                MoveEnd::GaveUp
            }
            // A rejoin of the map it is in shows a load first.
            RecoveryMove::Map(_) if self.moved && self.target.reached(obs) => MoveEnd::Arrived,
            RecoveryMove::Map(_) if self.moved && left_map && !self.target.reached(obs) => {
                MoveEnd::GaveUp
            }
            _ => MoveEnd::Pending,
        }
    }
}

/// What the game showed at the last check, to tell a change.
struct Base {
    counts: SignalCounts,
    logged_in: bool,
    map: String,
    cell: String,
    xp: i64,
    gold: i64,
    quests: u64,
}

/// The whole-run watch. Every time here is on the run's own clock (`active`), which stands
/// still while the run is held.
#[derive(Default)]
struct RunWatch {
    active: Duration,
    last_tick: Option<Instant>,
    held: bool,
    map_loading_since: Option<Instant>,
    base: Option<Base>,
    /// The activity clock and the goal clock.
    last_activity: Duration,
    last_goal: Duration,
    kills_since_goal: u64,
    /// Run time spent fighting since the last goal change: a hunt step was current, or the
    /// player hit or killed something within [`FIGHT_GAP`].
    fight_time: Duration,
    /// When the player last hit or killed something (run time).
    last_fight: Option<Duration>,
    activity_reported: bool,
    goal_reports: u32,
    deaths_since_kill: u32,
    streak_since: Option<Duration>,
    deaths_reported: bool,
    quest_refusals: HashMap<i32, VecDeque<Duration>>,
    coded_quests: Vec<i32>,
    one_time: VecDeque<Duration>,
    missing: VecDeque<Duration>,
    hunt: Option<Vec<String>>,
    monster_missing_since: Option<Duration>,
    monster_reported: bool,
    rejoined: bool,
    stack_reported: Option<String>,
    recovery: Option<PendingMove>,
    goals: Vec<GoalTarget>,
    waits_on_purpose: bool,
    rare_drop: bool,
    drop_rate: Option<f64>,
    declared_wait: Option<Duration>,
    /// The current step is a Delay: from this run time, for this long (capped).
    step_wait: Option<(Duration, Duration)>,
    /// What the last check showed the player get done.
    done: Done,
    ladder: Ladder,
}

/// A cause that is due, with the quest for a refused quest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Due {
    cause: StallCause,
    quest: i32,
}

impl RunWatch {
    fn window(&self) -> Duration {
        let base = if self.waits_on_purpose {
            WAITS_ON_PURPOSE_WINDOW
        } else {
            ACTIVITY_WINDOW
        };
        let asked = self
            .declared_wait
            .map_or(base, |d| base.max(d.min(DECLARED_WAIT_CAP)));
        asked.min(DECLARED_WAIT_CAP)
    }

    /// The goal window never ends before the activity window.
    fn goal_window(&self) -> Duration {
        GOAL_WINDOW.max(self.window())
    }

    fn kill_limit(&self) -> u64 {
        let base = if self.rare_drop {
            RARE_DROP_KILLS
        } else {
            KILLS_WITHOUT_GOAL
        };
        let by_rate = self
            .drop_rate
            .filter(|r| r.is_finite() && *r > 0.0)
            .map_or(0, |r| (DROPS_WORTH_OF_KILLS / r.min(1.0)).ceil() as u64);
        base.max(by_rate).min(MAX_KILL_LIMIT)
    }

    fn goal_known(&self) -> bool {
        !self.goals.is_empty()
    }

    /// Moves the run's own clock to `now`. The time since the last check counts only when the
    /// run was not held at that check, and a gap counts at most [`MAX_CHECK_GAP`].
    fn advance(&mut self, now: Instant) {
        if let Some(last) = self.last_tick {
            let gap = now.saturating_duration_since(last).min(MAX_CHECK_GAP);
            if !self.held {
                self.active += gap;
            }
        }
        self.last_tick = Some(now);
    }

    /// Both clocks start over from now.
    fn restart_clocks(&mut self) {
        self.last_activity = self.active;
        self.activity_reported = false;
        self.last_goal = self.active;
        self.kills_since_goal = 0;
        self.fight_time = Duration::ZERO;
    }

    /// Every cause starts over from now, after a recovery step.
    fn start_over(&mut self) {
        self.restart_clocks();
        self.deaths_since_kill = 0;
        self.streak_since = None;
        self.deaths_reported = false;
        self.monster_missing_since = None;
        self.monster_reported = false;
        self.recovery = None;
    }

    /// The next recovery step for a stall, or why there is none.
    fn climb(&mut self, now: Instant, needs: Needs, no_relog: Option<&'static str>) -> Result<Climb, String> {
        // Rung 1 resets the target; a script that waits on purpose skips it.
        let skipped: &[RecoveryRung] = if self.waits_on_purpose { &[RecoveryRung::Unstick] } else { &[] };
        self.ladder.next(now, needs, skipped, no_relog)
    }

    /// Takes in one check.
    fn apply(&mut self, obs: &Observation, now: Instant, held_elsewhere: bool) {
        let before = self.active;
        self.advance(now);
        let step = self.active.saturating_sub(before);
        // The part of this step spent inside a Delay step's own time does not count toward
        // "no activity": the activity clock moves with it.
        if let Some((start, len)) = self.step_wait {
            let waited = self
                .active
                .min(start + len)
                .saturating_sub(before.max(start));
            self.last_activity = (self.last_activity + waited).min(self.active);
        }
        let loading = if obs.logged_in && obs.map_loading {
            let since = *self.map_loading_since.get_or_insert(now);
            now.saturating_duration_since(since) < MAP_LOAD_HOLD
        } else {
            self.map_loading_since = None;
            false
        };
        self.held = obs.paused || !obs.logged_in || loading || held_elsewhere;

        let (activity, goal) = self.compare(obs);
        for r in &obs.refusals {
            self.record(*r);
        }
        if obs.hunt_monster_listed == Some(false) {
            self.monster_missing_since.get_or_insert(self.active);
        } else {
            self.monster_missing_since = None;
            self.monster_reported = false;
            if obs.hunt_monster_listed == Some(true) {
                self.rejoined = false;
            }
        }
        if obs.stack_blocked.is_none() {
            self.stack_reported = None;
        }
        let fighting = self.hunt.is_some()
            || self
                .last_fight
                .is_some_and(|t| self.active.saturating_sub(t) <= FIGHT_GAP);
        if fighting {
            self.fight_time += step;
        }
        if goal {
            self.restart_clocks();
        } else if activity {
            self.last_activity = self.active;
            self.activity_reported = false;
        }
        let window = self.window();
        self.ladder.see(self.done, now, self.active, window);
    }

    /// Returns (activity seen, goal progress seen).
    fn compare(&mut self, obs: &Observation) -> (bool, bool) {
        self.done = Done::default();
        let Some(base) = self.base.as_ref() else {
            self.base = Some(Base::of(obs));
            return (false, false);
        };
        let (c, p) = (&obs.counts, &base.counts);
        let mut activity = c.own_hits != p.own_hits || c.gold_xp != p.gold_xp;
        let mut goal = c.goal_gains != p.goal_gains || c.quest_changes != p.quest_changes;
        let kills = c.kills.saturating_sub(p.kills);
        self.done = Done {
            fight: activity,
            kill: kills > 0,
            goal: c.goal_gains != p.goal_gains,
        };
        if kills > 0 || c.own_hits != p.own_hits {
            self.last_fight = Some(self.active);
        }
        if kills > 0 {
            activity = true;
            self.kills_since_goal = self.kills_since_goal.saturating_add(kills);
            self.deaths_since_kill = 0;
            self.streak_since = None;
            self.deaths_reported = false;
        }
        let died = u32::try_from(c.deaths.saturating_sub(p.deaths)).unwrap_or(u32::MAX);
        if died > 0 {
            if self.deaths_since_kill == 0 {
                self.streak_since = Some(self.active);
            }
            self.deaths_since_kill = self.deaths_since_kill.saturating_add(died);
        }
        // Changes across a log-in are the log-in's own, not progress.
        let in_game = obs.logged_in && base.logged_in;
        if in_game && (obs.xp > base.xp || obs.gold != base.gold) {
            activity = true;
        }
        if in_game && obs.quests != base.quests {
            goal = true;
        }
        let new_map = in_game && !obs.map.is_empty() && !obs.map.eq_ignore_ascii_case(&base.map);
        let new_cell = in_game && !obs.cell.is_empty() && !obs.cell.eq_ignore_ascii_case(&base.cell);
        match self.recovery.as_mut() {
            // A move the recovery made is its own, not progress, until it arrives or ends.
            Some(pending) => match pending.check(base, obs, new_map || new_cell, self.active) {
                MoveEnd::Pending => {}
                MoveEnd::Arrived => {
                    if matches!(pending.target, RecoveryMove::Map(_)) {
                        self.rejoined = true;
                    }
                    self.recovery = None;
                }
                MoveEnd::GaveUp => self.recovery = None,
            },
            None => {
                activity |= new_map || new_cell;
                goal |= new_map;
            }
        }
        self.base = Some(Base::of(obs));
        (activity || goal, goal)
    }

    fn record(&mut self, r: Refusal) {
        let now = self.active;
        match r {
            Refusal::Quest { quest, .. } => {
                if self.quest_refusals.len() >= MAX_QUESTS_TRACKED && !self.quest_refusals.contains_key(&quest) {
                    self.quest_refusals.clear();
                }
                push_within(self.quest_refusals.entry(quest).or_default(), now, QUEST_REFUSALS.1);
            }
            Refusal::Text(ServerText::OneTimeQuest) => {
                push_within(&mut self.one_time, now, ONE_TIME_REFUSALS.1);
            }
            Refusal::Text(ServerText::MissingQuestProgress) => {
                push_within(&mut self.missing, now, MISSING_PROGRESS_REFUSALS.1);
            }
        }
    }

    fn count_within(&self, q: &VecDeque<Duration>, span: Duration) -> usize {
        q.iter().filter(|t| self.active.saturating_sub(**t) <= span).count()
    }

    fn due(&self, obs: &Observation) -> Option<Due> {
        let due = |cause| Some(Due { cause, quest: 0 });
        let (n, span) = QUEST_REFUSALS;
        if let Some(quest) = self
            .quest_refusals
            .iter()
            .filter(|(_, q)| self.count_within(q, span) >= n)
            .map(|(id, _)| *id)
            .min()
        {
            return Some(Due {
                cause: StallCause::QuestRefused,
                quest,
            });
        }
        if self.count_within(&self.one_time, ONE_TIME_REFUSALS.1) >= ONE_TIME_REFUSALS.0 {
            return due(StallCause::OneTimeQuest);
        }
        if self.count_within(&self.missing, MISSING_PROGRESS_REFUSALS.1) >= MISSING_PROGRESS_REFUSALS.0 {
            return due(StallCause::MissingQuestProgress);
        }
        if let Some(name) = &obs.stack_blocked
            && self.stack_reported.as_ref() != Some(name)
        {
            return due(StallCause::GoalAboveMaxStack);
        }
        if !self.deaths_reported {
            if self.deaths_since_kill >= DEATHS_WITHOUT_KILL {
                return due(StallCause::DeathsWithoutKill);
            }
            if self.deaths_since_kill >= DEATH_STREAK_DEATHS
                && self
                    .streak_since
                    .is_some_and(|s| self.active.saturating_sub(s) >= DEATH_STREAK)
            {
                return due(StallCause::DeathStreak);
            }
        }
        if !self.monster_reported
            && self.hunt.is_some()
            && self
                .monster_missing_since
                .is_some_and(|s| self.active.saturating_sub(s) >= MONSTER_MISSING)
        {
            return due(StallCause::MonsterNotInMap);
        }
        if !self.activity_reported && self.active.saturating_sub(self.last_activity) >= self.window() {
            return due(StallCause::NoActivity);
        }
        // The time arm counts fighting time only (a hunt step, or a hit or kill within
        // FIGHT_GAP): walking a town map with no hunt step is never "kills without goal
        // progress", however long the goal stays where it is.
        if self.goal_known()
            && (self.kills_since_goal >= self.kill_limit()
                || (self.last_activity > self.last_goal && self.fight_time >= self.goal_window()))
        {
            return due(StallCause::KillsWithoutGoal);
        }
        None
    }

    /// The tag for a cause about to be reported.
    fn kind(&self, d: Due) -> CauseKind {
        cause_kind(
            d.cause,
            self.goal_reports > 0,
            self.rejoined,
            self.coded_quests.contains(&d.quest),
        )
    }

    /// Marks a reported cause so it does not report again until its condition starts over.
    fn reported(&mut self, d: Due, obs: &Observation) {
        match d.cause {
            StallCause::QuestRefused => {
                self.quest_refusals.remove(&d.quest);
            }
            StallCause::OneTimeQuest => self.one_time.clear(),
            StallCause::MissingQuestProgress => self.missing.clear(),
            StallCause::GoalAboveMaxStack => self.stack_reported = obs.stack_blocked.clone(),
            StallCause::DeathsWithoutKill | StallCause::DeathStreak => self.deaths_reported = true,
            StallCause::MonsterNotInMap => self.monster_reported = true,
            StallCause::NoActivity => self.activity_reported = true,
            StallCause::KillsWithoutGoal => {
                self.goal_reports += 1;
                self.kills_since_goal = 0;
                self.fight_time = Duration::ZERO;
                self.last_goal = self.active;
            }
        }
    }
}

impl Base {
    fn of(obs: &Observation) -> Self {
        Self {
            counts: obs.counts,
            logged_in: obs.logged_in,
            map: obs.map.clone(),
            cell: obs.cell.clone(),
            xp: obs.xp,
            gold: obs.gold,
            quests: obs.quests,
        }
    }
}

fn push_within(q: &mut VecDeque<Duration>, now: Duration, span: Duration) {
    q.push_back(now);
    while q.front().is_some_and(|t| now.saturating_sub(*t) > span) || q.len() > MAX_WINDOW_ENTRIES {
        q.pop_front();
    }
}

impl ProgressTracker {
    /// The counts this tab's packets feed; `Bot::new` attaches them to the packet capture.
    pub fn signals(&self) -> &Arc<ProgressSignals> {
        &self.signals
    }

    /// The run's goal (see [`goal_items`]; a C# goal hint or a goal ledger entry adds to it).
    /// With a goal, only goal changes reset the goal clock. Set after [`Self::start`]. The watch
    /// and the packet counts get the same list ([`normalize_goals`]).
    pub fn set_goals(&self, goals: Vec<GoalTarget>) {
        let goals = normalize_goals(goals);
        self.signals.set_goals(goals.iter().map(|g| g.name.clone()));
        self.inner.lock().watch.goals = goals;
    }

    /// The owner's "this script waits on purpose" switch for the run: a 20-minute activity
    /// window, and recovery skips rung 1. Set after [`Self::start`], which turns it off.
    pub fn set_waits_on_purpose(&self, on: bool) {
        self.inner.lock().watch.waits_on_purpose = on;
    }

    /// The owner's "rare drop" switch for the run: the kill limit goes to 600.
    pub fn set_rare_drop(&self, on: bool) {
        self.inner.lock().watch.rare_drop = on;
    }

    /// The goal item's drop rate (0 to 1) where a drops table knows it; it raises the kill
    /// limit to [`DROPS_WORTH_OF_KILLS`] drops' worth of kills.
    pub fn set_drop_rate(&self, rate: Option<f64>) {
        self.inner.lock().watch.drop_rate = rate;
    }

    /// A script helper says it will wait up to `timeout` on purpose: the activity window grows
    /// to that, at most [`DECLARED_WAIT_CAP`]. Declaring is not progress, so a helper that keeps
    /// declaring while stuck still stalls once the window runs out.
    pub fn declare_wait(&self, timeout: Duration) {
        self.inner.lock().watch.declared_wait = Some(timeout);
    }

    /// The declared wait is over.
    pub fn end_wait(&self) {
        self.inner.lock().watch.declared_wait = None;
    }

    /// The activity window in force now.
    pub fn window(&self) -> Duration {
        self.inner.lock().watch.window()
    }

    /// The kill limit in force now.
    pub fn kill_limit(&self) -> u64 {
        self.inner.lock().watch.kill_limit()
    }

    /// The goal checks gave this quest's refusal a reason code: its refusals are a data cause.
    pub fn quest_reason_code(&self, quest: i32) {
        let mut g = self.inner.lock();
        let coded = &mut g.watch.coded_quests;
        if !coded.contains(&quest) {
            if coded.len() >= MAX_QUESTS_TRACKED {
                coded.remove(0);
            }
            coded.push(quest);
        }
    }

    /// Holds the watch's clocks until the guard drops (relogging, the owner acting by hand, a
    /// route that is not Safe).
    pub fn hold(&self, _why: Hold) -> HoldGuard<'_> {
        self.holds.fetch_add(1, Ordering::AcqRel);
        HoldGuard { tracker: self }
    }

    /// The owner did something by hand: both clocks, and the phase clock, start over from here.
    /// Nothing happens when no run is going: a stopped run keeps its last report.
    pub fn owner_acted(&self, now: Instant) {
        let mut g = self.inner.lock();
        if !g.snap.running {
            return;
        }
        g.clock = now;
        g.warned_seq = None;
        g.watch.advance(now);
        g.watch.restart_clocks();
        g.watch.monster_missing_since = None;
        if g.snap.stall.take().is_some() {
            bump(&mut g.snap);
        }
    }

    /// A recovery step is about to move the character: map and cell changes are its own until
    /// the game shows it arrived (the cell changed or the map finished loading).
    pub fn recovery_move(&self, target: RecoveryMove) {
        self.inner.lock().watch.recovery = Some(PendingMove {
            target,
            moved: false,
            from: None,
        });
    }

    /// Turns recovery on for the run, or changes what it may do. Set after [`Self::start`],
    /// which turns it off. While it is off the watch only reports.
    pub fn set_recovery(&self, rules: RecoveryRules) {
        self.inner.lock().watch.ladder.rules = Some(rules);
    }

    /// The runner is between steps and takes the recovery step that was asked for. `None`
    /// when none was, or progress came first. The clocks stand still until
    /// [`Self::end_recovery`].
    pub fn begin_recovery(&self, now: Instant) -> Option<Climb> {
        let mut g = self.inner.lock();
        let ladder = &mut g.watch.ladder;
        let (rung, _) = ladder.asked.take()?;
        ladder.doing = Some((rung, now));
        ladder.taken.push_back(now);
        ladder.total += 1;
        if rung == RecoveryRung::Relog {
            ladder.last_relog = Some(now);
        }
        let attempt = ladder.total;
        if let Some(e) = &mut ladder.episode {
            e.used.push(rung);
        }
        Some(Climb { rung, attempt })
    }

    /// The recovery step is over: every clock starts over, and only a new stall leads to the
    /// next step.
    pub fn end_recovery(&self, now: Instant) {
        let mut g = self.inner.lock();
        g.clock = now;
        g.warned_seq = None;
        g.watch.advance(now);
        g.watch.start_over();
        let active = g.watch.active;
        g.watch.ladder.doing = None;
        if let Some(e) = &mut g.watch.ladder.episode {
            e.done_at = active;
        }
        if g.snap.stall.take().is_some() {
            bump(&mut g.snap);
        }
    }

    /// The run is starting over some other way (a disconnect): a step that was asked for and
    /// not started is dropped.
    pub fn drop_recovery(&self) {
        self.inner.lock().watch.ladder.asked = None;
    }

    /// The step after which progress came back, and the seconds since the stall (once each).
    pub fn take_recovered(&self) -> Option<(RecoveryRung, u64)> {
        self.inner.lock().watch.ladder.recovered.take()
    }

    /// Why the run has to stop: a recovery step never started, or never ended, because the
    /// runner is stuck in a step or in a game call. A pause or a hold does not count against
    /// a step that waits to start.
    pub fn recovery_overdue(&self, now: Instant, paused: bool) -> Option<String> {
        let held = paused || self.holds.load(Ordering::Acquire) > 0;
        let mut g = self.inner.lock();
        let ladder = &mut g.watch.ladder;
        if let Some((rung, since)) = &mut ladder.asked {
            if held {
                *since = now;
            } else if now.saturating_duration_since(*since) >= STEP_LETS_GO {
                return Some(format!(
                    "The run made no progress, and recovery by {} could not start: the step it was on did not end within {} seconds.",
                    rung_words(*rung),
                    STEP_LETS_GO.as_secs()
                ));
            }
        }
        let (rung, since) = ladder.doing?;
        let limit = if rung == RecoveryRung::Relog { RELOG_RUNG_LIMIT } else { IN_GAME_RUNG_LIMIT };
        (now.saturating_duration_since(since) >= limit).then(|| {
            format!(
                "The run made no progress, and recovery by {} did not end within {} minutes: the game is not answering.",
                rung_words(rung),
                limit.as_secs() / 60
            )
        })
    }

    /// Whether a recovery join of the map was confirmed in this run (tests only).
    #[cfg(test)]
    pub(crate) fn watch_rejoined_for_tests(&self) -> bool {
        self.inner.lock().watch.rejoined
    }

    /// The recovery step is over (it gave up, or arrived some other way).
    pub fn recovery_move_done(&self) {
        self.inner.lock().watch.recovery = None;
    }

    /// The monster names the current hunt step looks for (lower case), and the goal items.
    pub fn hunt_and_targets(&self) -> (Option<Vec<String>>, Vec<GoalTarget>) {
        let g = self.inner.lock();
        (g.watch.hunt.clone(), g.watch.goals.clone())
    }

    /// The whole-run check: reports a stall once per cause until its condition starts over.
    /// `clock` and `observe` are called with no lock held; when something is due, both are read
    /// once more just before reporting, so progress that landed in between cancels it.
    pub fn watch(&self, clock: &dyn Fn() -> Instant, observe: &dyn Fn() -> Observation) -> Option<Stall> {
        let now = clock();
        let first = observe();
        {
            let mut g = self.inner.lock();
            if !g.snap.running {
                return None;
            }
            self.take_in(&mut g, &first, now);
            if g.watch.ladder.busy() {
                return None;
            }
            g.watch.due(&first)?;
        }
        let again = observe();
        let now = clock();
        let mut g = self.inner.lock();
        if !g.snap.running {
            return None;
        }
        self.take_in(&mut g, &again, now);
        if g.watch.ladder.busy() {
            return None;
        }
        let due = g.watch.due(&again)?;
        Some(self.report(&mut g, due, &again, now))
    }

    fn take_in(&self, g: &mut Inner, obs: &Observation, now: Instant) {
        let held_elsewhere = self.holds.load(Ordering::Acquire) > 0 || g.watch.ladder.busy();
        let before = (g.watch.last_activity, g.watch.last_goal);
        g.watch.apply(obs, now, held_elsewhere);
        if (g.watch.last_activity, g.watch.last_goal) != before && g.snap.stall.take().is_some() {
            bump(&mut g.snap);
        }
    }

    fn report(&self, g: &mut Inner, due: Due, obs: &Observation, now: Instant) -> Stall {
        let mut kind = g.watch.kind(due);
        let window = g.watch.window();
        let limit = g.watch.kill_limit();
        let goal_window = g.watch.goal_window();
        g.watch.reported(due, obs);
        let hunt = g.watch.hunt.clone().unwrap_or_default().join(", ");
        let item = obs.stack_blocked.clone().unwrap_or_default();
        let mut reason = stall_reason(due, window, limit, goal_window, &hunt, &item);
        if matches!(
            due.cause,
            StallCause::NoActivity | StallCause::KillsWithoutGoal | StallCause::QuestRefused
        ) {
            let quest = if due.cause == StallCause::QuestRefused { due.quest } else { 0 };
            reason.push_str(&lacking_words(&obs.lacking, quest));
        }
        let mut stops_run = g.plan.is_some();
        let mut recover = None;
        if g.watch.ladder.rules.is_some() {
            // The other causes keep fighting, or come from the script's data or the game's
            // rules, so going back in does not help: they stay a warning or a stop.
            let climbed = match due.cause {
                StallCause::NoActivity => {
                    let gone = g.watch.monster_missing_since.is_some()
                        && g.watch.ladder.used().contains(&RecoveryRung::Rejoin);
                    if gone {
                        kind = CauseKind::Data;
                    }
                    let no_relog = gone.then_some("the hunted monster was still missing after the map was joined again");
                    Some(g.watch.climb(now, Needs::Fight, no_relog))
                }
                StallCause::DeathsWithoutKill => {
                    Some(g.watch.climb(now, Needs::Kill, Some("a relog does not help against a monster that is too strong")))
                }
                StallCause::MonsterNotInMap if kind == CauseKind::Transient => {
                    let next = g.watch.ladder.next(
                        now,
                        Needs::Kill,
                        &[RecoveryRung::Unstick, RecoveryRung::Relog],
                        None,
                    );
                    // The map was joined again already: reported like before.
                    next.ok().map(Ok)
                }
                _ => None,
            };
            match climbed {
                Some(Ok(climb)) => {
                    recover = Some(climb);
                    stops_run = false;
                }
                Some(Err(why)) => {
                    reason = give_up_reason(&reason, &g.watch.ladder.used(), &why);
                    stops_run = true;
                }
                None => {}
            }
        }
        let info = StallInfo {
            cause: due.cause,
            kind,
            window_secs: window.as_secs(),
            skipped_rungs: if g.watch.waits_on_purpose {
                WAITING_SKIPS_RUNGS.to_vec()
            } else {
                Vec::new()
            },
        };
        g.snap.stall = Some(info.clone());
        if stops_run {
            g.snap.failure = Some(reason.clone());
            g.snap.phase = Phase::Failed;
            g.snap.running = false;
            refresh_label(&mut g.snap);
        } else {
            g.snap.warning = Some(reason.clone());
        }
        bump(&mut g.snap);
        Stall {
            info,
            reason,
            snapshot: g.snap.clone(),
            stops_run,
            recover,
        }
    }
}

/// The plain-words reason for a stall: what was seen and the likely cause. Names from the
/// script are capped.
fn stall_reason(due: Due, window: Duration, kill_limit: u64, goal_window: Duration, hunt: &str, item: &str) -> String {
    let mins = |d: Duration| (d.as_secs() / 60).max(1);
    let cap = |s: &str| s.chars().take(MAX_NAMES_IN_REASON).collect::<String>();
    match due.cause {
        StallCause::NoActivity => format!(
            "Nothing happened for {} minutes: no hits, kills, travel, gold, XP, drops or quest changes. Likely cause: the script waits for something that does not happen, or its data no longer matches the game.",
            mins(window)
        ),
        StallCause::KillsWithoutGoal => format!(
            "The character keeps fighting but the goal does not move ({kill_limit} kills, or {} minutes, without a goal item or a quest change). Likely cause: the wrong monster, map or item name, or a drop that needs a quest accepted first.",
            mins(goal_window)
        ),
        StallCause::DeathsWithoutKill => format!(
            "The character died {DEATHS_WITHOUT_KILL} times without a kill. Likely cause: the monster is too strong for this class and gear, or the script fights in the wrong place."
        ),
        StallCause::DeathStreak => format!(
            "{} minutes without a kill, with deaths in that time. Likely cause: the monster is too strong for this class and gear.",
            mins(DEATH_STREAK)
        ),
        StallCause::MonsterNotInMap => format!(
            "The monster this step hunts ({}) was not in the loaded map for {} seconds. Likely cause: the map or room is wrong, the monster name is wrong, or it only appears after an event.",
            cap(hunt),
            MONSTER_MISSING.as_secs()
        ),
        StallCause::OneTimeQuest => format!(
            "The server said a quest can be done only once, {} times within {} seconds. Likely cause: the script keeps asking for a one-time quest that is already done.",
            ONE_TIME_REFUSALS.0,
            ONE_TIME_REFUSALS.1.as_secs()
        ),
        StallCause::QuestRefused => format!(
            "The server refused quest {} {} times within {} minutes. Likely cause: an item the quest needs is missing, a requirement is not met, or the quest was not accepted.",
            due.quest,
            QUEST_REFUSALS.0,
            mins(QUEST_REFUSALS.1)
        ),
        StallCause::MissingQuestProgress => format!(
            "The server refused a turn-in for missing quest progress {} times within {} minutes. Likely cause: a game fault that logging out and back in usually clears.",
            MISSING_PROGRESS_REFUSALS.0,
            mins(MISSING_PROGRESS_REFUSALS.1)
        ),
        StallCause::GoalAboveMaxStack => format!(
            "The script wants more {} than one stack holds, and a full stack is held. Likely cause: the goal quantity is above the item's max stack; it can never be reached.",
            cap(item)
        ),
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod stall_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn chain_plan() -> Arc<RunPlan> {
        let line = |section, line, quest| {
            Some(PlanEntry {
                section,
                line,
                quest,
                map: "battleon".into(),
                cell: "Enter".into(),
                pad: "Spawn".into(),
                monster: "Frogzard".into(),
                item: "Tooth".into(),
                count: 2,
                temp: false,
                verify: None,
            })
        };
        Arc::new(RunPlan {
            name: "t".into(),
            story_lines: 1,
            farm_lines: 1,
            passes: Some(3),
            ac_allowance: 0,
            entries: vec![line(Section::Story, 1, 5), None, line(Section::Farm, 1, 6)],
            pass_start: Some(1),
        })
    }

    #[test]
    fn labels_carry_the_place_in_the_chain() {
        let t = ProgressTracker::default();
        let now = Instant::now();
        t.start("chain", 3, Some(chain_plan()), now);
        let s = t
            .enter(0, &BotCommand::AcceptQuest { quest_id: 5 }, now)
            .unwrap();
        assert_eq!(s.phase_label, "story line 1 of 1: accepting quest");
        let s = t
            .enter(1, &BotCommand::Label { name: "bq-farm".into() }, now)
            .unwrap();
        assert_eq!(s.pass, Some(1));
        let s = t
            .enter(
                2,
                &BotCommand::Kill {
                    monster: "Frogzard".into(),
                    hunt: true,
                },
                now,
            )
            .unwrap();
        assert_eq!(s.phase_label, "farming pass 1 of 3: hunting");
        assert_eq!(s.detail, "Hunting Frogzard until quest 6 is ready to turn in");
    }

    #[test]
    fn chain_timeout_fails_and_gbot_timeout_only_warns() {
        let t = ProgressTracker::default();
        t.set_timeouts(PhaseTimeouts::all(Duration::from_secs(5)));
        let now = Instant::now();
        t.start("chain", 3, Some(chain_plan()), now);
        t.enter(0, &BotCommand::CompleteQuest { quest_id: 5, item_id: 0, qty: 1 }, now);
        assert_eq!(t.tick(now + Duration::from_secs(4), |_| 0), Tick::Nothing);
        let Tick::TimedOut(s) = t.tick(now + Duration::from_secs(5), |_| 0) else {
            panic!("expected a timeout");
        };
        let why = s.failure.unwrap();
        assert!(why.starts_with("Turning in quest 5 (story line 1) did not finish within 5 seconds. Likely cause:"), "{why}");
        assert!(t.finish(false).is_none(), "a failed run keeps its failure");

        let g = ProgressTracker::default();
        g.set_timeouts(PhaseTimeouts::all(Duration::from_secs(5)));
        g.start("x.gbot", 1, None, now);
        g.enter(0, &BotCommand::Join { map: "a".into(), cell: "b".into(), pad: "c".into() }, now);
        let Tick::Warned(s) = g.tick(now + Duration::from_secs(6), |_| 0) else {
            panic!("expected a warning");
        };
        assert!(s.warning.unwrap().contains("Travelling to a, b, c"));
        assert_eq!(g.tick(now + Duration::from_secs(7), |_| 0), Tick::Nothing, "warned once");
        assert_eq!(g.finish(true).unwrap().phase, Phase::Finished);
    }

    #[test]
    fn hunting_clock_restarts_on_progress() {
        let t = ProgressTracker::default();
        t.set_timeouts(PhaseTimeouts::all(Duration::from_secs(10)));
        let now = Instant::now();
        t.start("chain", 3, Some(chain_plan()), now);
        t.enter(
            0,
            &BotCommand::KillFor {
                monster: "Frogzard".into(),
                item_name: "Tooth".into(),
                quantity: "2".into(),
                is_temp: false,
                hunt: true,
                quest_id: 0,
            },
            now,
        );
        assert_eq!(t.tick(now + Duration::from_secs(8), |_| 1), Tick::Nothing);
        // Progress at 8 s, so 17 s is only 9 s without progress.
        assert_eq!(t.tick(now + Duration::from_secs(17), |_| 1), Tick::Nothing);
        assert!(matches!(t.tick(now + Duration::from_secs(18), |_| 1), Tick::TimedOut(_)));
    }
}
