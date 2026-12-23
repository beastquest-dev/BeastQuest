//! One step evaluated the way Skua's `ShouldUse` does it (RF 5.5): **use**, **no** (the step is
//! done for this turn) or **skip** (look at the next step now). A wait rule never sleeps here: it
//! hands back how long to wait and where to go on, and the loop resumes the step when it ends.

use std::collections::HashMap;

use super::model::{AuraCheck, Join, MAX_WAIT_MS, Rule, Step, Unit};
use super::state::RuleState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Use,
    No,
    Skip,
}

/// Where the evaluation of one step stands, so a wait can pause it and the loop resume it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// The next rule to read.
    pub next_rule: usize,
    /// Or steps: a rule other than a wait was read.
    pub any_condition: bool,
    /// Or steps: one of them held.
    pub any_held: bool,
    /// Or steps: a rule read carries the skip flag.
    pub skip_if_none: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepResult {
    Done(Verdict),
    /// Wait this long, then evaluate on from `progress`.
    Wait { ms: u32, progress: Progress },
}

/// Evaluates `step` from the start. `usable`: the step's skill can be used now.
pub fn evaluate(
    step: &Step,
    state: &RuleState,
    usable: bool,
    counters: &HashMap<String, i32>,
) -> StepResult {
    resume(step, state, usable, counters, Progress::default())
}

/// Evaluates `step` on from `progress` (after a wait).
pub fn resume(
    step: &Step,
    state: &RuleState,
    usable: bool,
    counters: &HashMap<String, i32>,
    mut progress: Progress,
) -> StepResult {
    if progress.next_rule == 0 {
        // "Skip if not available": passed over at once when the skill cannot be used now.
        if !usable && step.skip {
            return StepResult::Done(Verdict::Skip);
        }
        // A step with no rule (Skua's None) is used whenever it is reached.
        if step.rules.is_empty() {
            return StepResult::Done(Verdict::Use);
        }
    }
    while let Some(rule) = step.rules.get(progress.next_rule) {
        progress.next_rule += 1;
        if !state.alive {
            return StepResult::Done(Verdict::No);
        }
        if let Rule::Wait { ms } = rule {
            let ms = (*ms).min(MAX_WAIT_MS);
            if ms > 0 {
                return StepResult::Wait { ms, progress };
            }
            continue;
        }
        if step.any {
            progress.any_condition = true;
            progress.skip_if_none |= step.skip;
            if !progress.any_held {
                progress.any_held = holds(rule, state, counters);
            }
            continue;
        }
        if !holds(rule, state, counters) {
            return StepResult::Done(if step.skip { Verdict::Skip } else { Verdict::No });
        }
    }
    if step.any {
        return StepResult::Done(if !progress.any_condition || progress.any_held {
            Verdict::Use
        } else if progress.skip_if_none {
            Verdict::Skip
        } else {
            Verdict::No
        });
    }
    StepResult::Done(Verdict::Use)
}

/// Skua's percent: the whole part of `value / max × 100`.
fn percent(value: i64, max: i64) -> f64 {
    ((value as f64 / max as f64) * 100.0).trunc()
}

fn check_holds(c: &AuraCheck, state: &RuleState) -> bool {
    c.op
        .holds_f32(state.aura_value(c.who, &c.name, c.matching), c.value)
}

/// Whether one rule holds now. Waits always hold (they are handled by the caller).
pub fn holds(rule: &Rule, state: &RuleState, counters: &HashMap<String, i32>) -> bool {
    match rule {
        Rule::Hp { op, value, unit } => {
            if state.hp == 0 {
                return false;
            }
            match unit {
                Unit::Pct => state.max_hp != 0 && op.holds(percent(state.hp, state.max_hp), *value),
                Unit::Abs => op.holds(state.hp as f64, *value),
            }
        }
        Rule::Mp { op, value, unit } => match unit {
            Unit::Pct => state.max_mp != 0 && op.holds(percent(state.mp, state.max_mp), *value),
            Unit::Abs => op.holds(state.mp as f64, *value),
        },
        Rule::PartyHp { op, value, unit } => state.party.iter().any(|m| {
            if m.hp == 0 {
                return false;
            }
            match unit {
                Unit::Pct => m.max_hp != 0 && op.holds(percent(m.hp, m.max_hp), *value),
                Unit::Abs => op.holds(m.hp as f64, *value),
            }
        }),
        Rule::Aura(c) => check_holds(c, state),
        Rule::AuraGroup { join, checks } => match join {
            Join::And => checks.iter().all(|c| check_holds(c, state)),
            Join::Or => checks.is_empty() || checks.iter().any(|c| check_holds(c, state)),
        },
        Rule::Wait { .. } => true,
        Rule::Counter { name, op, value } => {
            let n = counters
                .get(&name.trim().to_lowercase())
                .copied()
                .unwrap_or(0);
            op.holds(f64::from(n), *value)
        }
        Rule::SkillReady { slot } => state.usable(*slot),
        Rule::AuraSecsLeft {
            who,
            name,
            op,
            value,
        } => op.holds(state.aura_secs_left(*who, name), *value),
    }
}
