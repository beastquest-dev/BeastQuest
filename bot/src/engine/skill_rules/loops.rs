//! The rotation loops as state machines (RF 5.6): each tick returns `Use(slot)`, `Wait(until)` or
//! `Nothing`, and nothing here ever sleeps. Skua's two loops run Skua rotations; BeastQuest's
//! Rotating and Priority profiles keep running through `smart_combat` exactly as before, behind
//! the same shared rules (counter attack, switched-off slots).
//!
//! Shared rules, in the order a tick applies them:
//! 1. A different rotation (class, mode or source) starts from step 1.
//! 2. Slot 0 switched off: a new target asks the caller to cancel the game's own auto attack.
//! 3. A counter attack: `Nothing`; the cursor stays and pending waits keep counting.
//! 4. Death: back to step 1, nothing pending.
//! 5. Restart on a new target (when set): a new target key, or losing the target, goes back to
//!    step 1 (Skua's `MapID:ID:Cell:Name`).
//! 6. No target: `Nothing`.
//! 7. A pending wait or cooldown hold is served before anything else; otherwise, while the global
//!    cooldown runs, `Wait` (Skua takes turns only when it is over).

use std::collections::HashMap;

use super::eval::{Progress, StepResult, Verdict, evaluate, resume};
use super::model::{ClassMode, Loop, Rotation};
use super::state::{RuleState, SLOTS};

/// Longest a Use if Available round waits before looking again (Skua's skill interval).
pub const ROUND_WAIT_MS: u64 = 100;

/// What a tick decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Use(usize),
    /// Nothing to use before this time (milliseconds on the clock the tick was given).
    Wait { until_ms: u64 },
    Nothing,
}

impl Choice {
    pub fn slot(self) -> Option<usize> {
        match self {
            Self::Use(s) => Some(s),
            _ => None,
        }
    }
}

/// The time source the loops read. They never call [`Clock::sleep_ms`]; it exists so a test can
/// hand in a counting fake and prove that (RF SK4).
pub trait Clock {
    fn now_ms(&self) -> u64;
    fn sleep_ms(&self, ms: u64);
}

/// The process's monotonic clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct MonotonicClock;

impl Clock for MonotonicClock {
    fn now_ms(&self) -> u64 {
        use std::sync::OnceLock;
        use std::time::Instant;
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    fn sleep_ms(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// Which slots automation may use: 0 is the auto attack, 5 the potion slot. All on by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches(pub [bool; SLOTS]);

impl Default for Switches {
    fn default() -> Self {
        Self([true; SLOTS])
    }
}

impl Switches {
    pub fn on(&self, slot: usize) -> bool {
        self.0.get(slot).copied().unwrap_or(false)
    }

    pub fn all_off(&self) -> bool {
        self.0.iter().all(|on| !on)
    }
}

/// Which rotation the loop state belongs to; a different one starts from step 1.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RotationKey {
    pub source: String,
    pub class: String,
    pub mode: Option<ClassMode>,
}

/// A step paused by a wait rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    step: usize,
    progress: Progress,
    until_ms: u64,
    walk: Walk,
}

/// Where a tick's walk over the steps stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Walk {
    /// Steps looked at so far this tick.
    done: usize,
    /// Steps this tick may look at.
    budget: usize,
    /// Soonest cooldown end seen (Use if Available).
    soonest_ms: Option<u32>,
}

/// Wait for Cooldown: a step that said use, waiting for its skill's cooldown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hold {
    slot: usize,
    deadline_ms: u64,
}

/// One tab's rotation state.
#[derive(Clone, Debug, Default)]
pub struct LoopState {
    cursor: usize,
    pending: Option<Pending>,
    hold: Option<Hold>,
    /// Restart on a new target: the last target key seen (`None` before the first).
    last_target: Option<String>,
    /// Slot 0 off: the target the game's auto attack was last cancelled for.
    cancelled_for: Option<String>,
    key: Option<RotationKey>,
    /// Counters a class setup's `counter` rules read.
    pub counters: HashMap<String, i32>,
}

/// One tick's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick {
    pub choice: Choice,
    /// Slot 0 is off and the target changed: the caller cancels the game's own auto attack.
    pub cancel_auto_attack: bool,
}

impl LoopState {
    /// The next step the rotation looks at (from 0).
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn has_pending_wait(&self) -> bool {
        self.pending.is_some()
    }

    pub fn is_holding(&self) -> bool {
        self.hold.is_some()
    }

    /// Back to step 1 with nothing pending.
    pub fn restart(&mut self) {
        self.cursor = 0;
        self.pending = None;
        self.hold = None;
    }

    /// Forgets everything, as when combat starts again.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Shared rules 1 to 3: the rotation identity, the slot 0 signal and the counter attack.
    /// Returns the tick to give back now, if any.
    pub fn shared_before(
        &mut self,
        key: &RotationKey,
        state: &RuleState,
        switches: &Switches,
    ) -> (Option<Choice>, bool) {
        if self.key.as_ref() != Some(key) {
            let cancelled_for = self.cancelled_for.take();
            self.reset();
            self.cancelled_for = cancelled_for;
            self.key = Some(key.clone());
        }
        let mut cancel = false;
        let target = state
            .has_target
            .then(|| state.target_key.clone().unwrap_or_default());
        if !switches.on(0) {
            if let Some(t) = &target
                && self.cancelled_for.as_ref() != Some(t)
            {
                cancel = true;
                self.cancelled_for = Some(t.clone());
            }
        } else {
            self.cancelled_for = None;
        }
        if target.is_none() {
            self.cancelled_for = None;
        }
        if state.counter_attack {
            return (Some(Choice::Nothing), cancel);
        }
        (None, cancel)
    }

    /// Ticks a Skua rotation (Use if Available or Wait for Cooldown).
    pub fn tick(
        &mut self,
        rotation: &Rotation,
        key: &RotationKey,
        state: &RuleState,
        switches: &Switches,
        clock: &dyn Clock,
    ) -> Tick {
        let (early, cancel) = self.shared_before(key, state, switches);
        let choice = match early {
            Some(c) => c,
            None => self.tick_inner(rotation, state, *switches, clock.now_ms()),
        };
        Tick {
            choice,
            cancel_auto_attack: cancel,
        }
    }

    fn tick_inner(
        &mut self,
        rotation: &Rotation,
        state: &RuleState,
        switches: Switches,
        now: u64,
    ) -> Choice {
        if !state.alive {
            self.restart();
            self.last_target = None;
            return Choice::Nothing;
        }
        if rotation.reset_on_target {
            let current = state.has_target.then(|| state.target_key.clone().unwrap_or_default());
            match (&self.last_target, current) {
                (Some(_), None) => {
                    self.last_target = None;
                    self.restart();
                }
                (None, Some(c)) => self.last_target = Some(c),
                (Some(last), Some(c)) if *last != c => {
                    self.last_target = Some(c);
                    self.restart();
                }
                _ => {}
            }
        }
        if !state.has_target {
            return Choice::Nothing;
        }
        let n = rotation.steps.len();
        if n == 0 || !rotation.loop_kind.is_skua() {
            return Choice::Nothing;
        }
        if self.cursor >= n {
            self.cursor = 0;
        }
        if let Some(p) = self.pending {
            if now < p.until_ms {
                return Choice::Wait {
                    until_ms: p.until_ms,
                };
            }
            self.pending = None;
            let Some(step) = rotation.steps.get(p.step) else {
                return Choice::Nothing;
            };
            let usable = state.usable(step.slot) && switches.on(step.slot);
            let result = resume(step, state, usable, &self.counters, p.progress);
            let mut walk = p.walk;
            if let Some(c) = self.settle(rotation, state, switches, now, p.step, result, &mut walk) {
                return c;
            }
            return self.walk(rotation, state, switches, now, walk);
        }
        if let Some(h) = self.hold {
            return self.serve_hold(h, state, switches, now);
        }
        if state.gcd_ms > 0 {
            return Choice::Wait {
                until_ms: now + u64::from(state.gcd_ms),
            };
        }
        let budget = match rotation.loop_kind {
            Loop::UseIfAvailable => n,
            _ => 1,
        };
        self.walk(
            rotation,
            state,
            switches,
            now,
            Walk {
                done: 0,
                budget,
                soonest_ms: None,
            },
        )
    }

    fn serve_hold(&mut self, h: Hold, state: &RuleState, switches: Switches, now: u64) -> Choice {
        if !switches.on(h.slot) {
            self.hold = None;
            return Choice::Nothing;
        }
        if state.usable(h.slot) {
            self.hold = None;
            return Choice::Use(h.slot);
        }
        let cd = state.slot(h.slot).map_or(0, |s| s.cd_left_ms);
        if cd == 0 || now >= h.deadline_ms {
            // Held up by something other than its cooldown, or waited long enough: move on.
            self.hold = None;
            return Choice::Nothing;
        }
        Choice::Wait {
            until_ms: (now + u64::from(cd)).min(h.deadline_ms),
        }
    }

    /// Walks steps from the cursor until the tick's budget is spent or a step decides.
    fn walk(
        &mut self,
        rotation: &Rotation,
        state: &RuleState,
        switches: Switches,
        now: u64,
        mut walk: Walk,
    ) -> Choice {
        let n = rotation.steps.len();
        let try_each = rotation.loop_kind == Loop::UseIfAvailable;
        while walk.done < walk.budget {
            walk.done += 1;
            let index = self.cursor % n;
            self.cursor = (index + 1) % n;
            let step = &rotation.steps[index];
            if !switches.on(step.slot) {
                // Switched off: never evaluated, as a step that cannot be used and is skipped.
                if !try_each && walk.budget < n {
                    walk.budget += 1;
                }
                continue;
            }
            let usable = state.usable(step.slot);
            if try_each && !usable {
                let cd = state.slot(step.slot).map_or(0, |s| s.cd_left_ms);
                if cd > 0 {
                    walk.soonest_ms = Some(walk.soonest_ms.map_or(cd, |s| s.min(cd)));
                }
                continue;
            }
            let result = evaluate(step, state, usable, &self.counters);
            if let Some(c) = self.settle(rotation, state, switches, now, index, result, &mut walk) {
                return c;
            }
        }
        if try_each {
            let wait = walk
                .soonest_ms
                .map_or(ROUND_WAIT_MS, |s| u64::from(s).min(ROUND_WAIT_MS));
            Choice::Wait {
                until_ms: now + wait,
            }
        } else {
            Choice::Nothing
        }
    }

    /// Acts on one step's result. `Some` ends the tick.
    #[allow(clippy::too_many_arguments)]
    fn settle(
        &mut self,
        rotation: &Rotation,
        state: &RuleState,
        switches: Switches,
        now: u64,
        index: usize,
        result: StepResult,
        walk: &mut Walk,
    ) -> Option<Choice> {
        let n = rotation.steps.len();
        let slot = rotation.steps[index].slot;
        match result {
            StepResult::Wait { ms, progress } => {
                let until_ms = now + u64::from(ms);
                self.pending = Some(Pending {
                    step: index,
                    progress,
                    until_ms,
                    walk: *walk,
                });
                Some(Choice::Wait { until_ms })
            }
            StepResult::Done(Verdict::Use) => {
                let ranked = state.slot(slot).is_some_and(|s| s.is_ok);
                if !ranked || !switches.on(slot) {
                    // A rank-locked skill is never used; the walk goes on.
                    return None;
                }
                if state.usable(slot) {
                    return Some(Choice::Use(slot));
                }
                if rotation.loop_kind == Loop::WaitForCooldown {
                    let cd = state.slot(slot).map_or(0, |s| s.cd_left_ms);
                    if cd == 0 {
                        return Some(Choice::Nothing);
                    }
                    let deadline_ms = now + u64::from(rotation.cooldown_wait_ms());
                    self.hold = Some(Hold { slot, deadline_ms });
                    return Some(Choice::Wait {
                        until_ms: (now + u64::from(cd)).min(deadline_ms),
                    });
                }
                // Use if Available: only after a wait can the skill have become unusable; Skua's
                // turn ends there without a skill.
                Some(Choice::Nothing)
            }
            StepResult::Done(Verdict::Skip) => {
                if walk.budget < n {
                    walk.budget += 1;
                }
                None
            }
            StepResult::Done(Verdict::No) => None,
        }
    }
}
