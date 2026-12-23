//! Skua skill rules in BeastQuest: the rule text and JSON forms read the way Skua reads them, the
//! evaluator, the four rotation loops, the combat state the rules read, and which rotation a tab
//! uses (RF 4.4, 5.2 to 5.8).
//!
//! - [`parse`]: Skua's rule text, quirks included, with every dropped character listed.
//! - [`text`]: rules back to text, and Skua's one-line form.
//! - [`skua_json`]: Skua's JSON files, in and out, with Skua's drop rules listed.
//! - [`state`]: the one [`RuleState`] the evaluator reads, and the host's combat state.
//! - [`eval`]: one step, as Skua's `ShouldUse`.
//! - [`loops`]: Use if Available and Wait for Cooldown as non-blocking state machines.
//! - [`community`]: the approved community file in the script library.
//! - [`setups`]: built-in class setups written from public wiki pages.
//! - [`suggest`]: the one setup suggested for the worn class, and the owner's own setups file.
//!
//! Imported rules can only use skill slots 0 to 5: nothing in a rule buys, moves or sends a
//! message, and rule text is data, never a command.

pub mod community;
pub mod eval;
pub mod loops;
pub mod model;
pub mod parse;
pub mod setups;
pub mod skua_json;
pub mod state;
pub mod suggest;
pub mod text;

use std::sync::Arc;

pub use community::{CommunitySkills, CommunityStatus, RULES_FILE, find_rules_file};
pub use eval::{Verdict, evaluate};
pub use loops::{Choice, Clock, LoopState, MonotonicClock, RotationKey, Switches, Tick};
pub use model::{
    AuraCheck, AuraMatch, ClassMode, Join, Loop, Note, Op, Rotation, Rule, Step, Unit, Who,
};
pub use parse::{meant, parse_steps};
pub use skua_json::{MergeKind, RuleFile, merge_preview, parse_json, to_json};
pub use state::{HostCombatState, RuleState};
pub use text::{parse_line, parse_lines};

use crate::engine::smart_combat::{
    SmartClassProfile, SmartCombatState, find_matching_profile, is_unchanged_preset,
};

/// Where a tab's rotation came from (RF 4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Set by the running script, until the run ends.
    Run,
    /// The person's own class setup (today: an edited Smart Combat profile, mode Base).
    User,
    /// The approved community file in the script library.
    Community,
    /// BeastQuest's built-in profiles (mode Base).
    BuiltIn,
    /// Skua's generic `0 | 1 | 2 | 3 | 4`.
    Generic,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Run => "the running script",
            Self::User => "your class setup",
            Self::Community => "the community file",
            Self::BuiltIn => "BeastQuest's built-in setup",
            Self::Generic => "the generic rotation",
        }
    }
}

/// What a tab runs.
#[derive(Clone, Copy, Debug)]
pub enum Plan<'a> {
    Skua(&'a Rotation),
    Profile(&'a SmartClassProfile),
    Generic,
}

/// Which rotation answered a lookup, and why.
#[derive(Clone, Copy, Debug)]
pub struct Answer<'a> {
    pub source: Source,
    /// The mode that answered; `None` for the run rotation and the generic one.
    pub mode: Option<ClassMode>,
    /// The requested mode was not found anywhere, so another mode answered.
    pub fallback: bool,
    pub plan: Plan<'a>,
}

impl Answer<'_> {
    /// "Solo from the community file, because yours has Base only".
    pub fn explain(&self, requested: ClassMode) -> String {
        let mode = self.mode.map_or("", ClassMode::name);
        match (self.source, self.fallback) {
            (Source::Run | Source::Generic, _) => format!("From {}", self.source.label()),
            (_, false) => format!("{mode} from {}", self.source.label()),
            (_, true) => format!(
                "{mode} from {}, because no setup has {}",
                self.source.label(),
                requested.name()
            ),
        }
    }

    /// The identity the loop state follows.
    pub fn key(&self, class_name: &str) -> RotationKey {
        RotationKey {
            source: self.source.label().to_string(),
            class: class_name.trim().to_lowercase(),
            mode: self.mode,
        }
    }
}

/// The rotation a tab uses for `class_name` in `mode` (RF 4.4): the run rotation; the person's
/// entry with that mode; the community file with that mode; the built-in profile (Base only);
/// then any mode, in the same order (the person's Base, the community file's first entry, the
/// built-in profile); then the generic rotation.
///
/// `profiles` is the person's Smart Combat list. A profile there equal to a built-in preset counts
/// as the built-in; any other matching profile is the person's own, mode Base. With no community
/// rotation for the class, the answer is the same profile Smart Combat used before.
pub fn lookup<'a>(
    run: Option<&'a Rotation>,
    profiles: &'a [SmartClassProfile],
    community: &'a CommunitySkills,
    class_name: &str,
    mode: ClassMode,
) -> Answer<'a> {
    let answer = |source, mode, fallback, plan| Answer {
        source,
        mode,
        fallback,
        plan,
    };
    if let Some(r) = run {
        return answer(Source::Run, None, false, Plan::Skua(r));
    }
    let profile = find_matching_profile(profiles, class_name);
    let user = profile.filter(|p| !is_unchanged_preset(p));
    let built_in = profile.filter(|p| is_unchanged_preset(p));
    if mode == ClassMode::Base
        && let Some(p) = user
    {
        return answer(Source::User, Some(ClassMode::Base), false, Plan::Profile(p));
    }
    if let Some(r) = community.rotation(class_name, mode) {
        return answer(Source::Community, Some(mode), false, Plan::Skua(r));
    }
    if mode == ClassMode::Base
        && let Some(p) = built_in
    {
        return answer(Source::BuiltIn, Some(ClassMode::Base), false, Plan::Profile(p));
    }
    if let Some(p) = user {
        return answer(Source::User, Some(ClassMode::Base), true, Plan::Profile(p));
    }
    if let Some(r) = community.first(class_name) {
        return answer(Source::Community, Some(r.mode), true, Plan::Skua(r));
    }
    if let Some(p) = built_in {
        return answer(Source::BuiltIn, Some(ClassMode::Base), true, Plan::Profile(p));
    }
    answer(Source::Generic, None, false, Plan::Generic)
}

/// One tab's rule state beside its Smart Combat state.
#[derive(Clone, Debug, Default)]
pub struct TabRules {
    pub loops: LoopState,
    /// Set by a running script (`skills.use_rotation`); cleared when the run ends.
    pub run_rotation: Option<Arc<Rotation>>,
    /// The mode Auto Attack and the Follower ask for (the class setup's default mode).
    pub mode: ClassMode,
    /// The last rotation read party HP, so the next combat state asks the host for the players in
    /// the cell (an argument of `getCombatState`).
    pub wants_party: bool,
}

/// One choice for a tab: looks up the rotation (RF 4.4), applies the shared rules and ticks the
/// loop it belongs to. BeastQuest's Rotating and Priority profiles choose exactly as before,
/// with switched-off slots treated as not ready and the shared counter attack read.
#[allow(clippy::too_many_arguments)]
pub fn choose(
    smart: &mut SmartCombatState,
    profiles: &[SmartClassProfile],
    community: &CommunitySkills,
    host: &HostCombatState,
    counter_attack: bool,
    switches: &Switches,
    clock: &dyn Clock,
) -> (Tick, Source) {
    let rule_state = host.rule_state(counter_attack);
    let run = smart.rules.run_rotation.clone();
    let mode = smart.rules.mode;
    let answer = lookup(run.as_deref(), profiles, community, &rule_state.class_name, mode);
    let key = answer.key(&rule_state.class_name);
    let source = answer.source;
    smart.rules.wants_party = matches!(answer.plan, Plan::Skua(r) if r.reads_party());
    if !rule_state.class_name.trim().is_empty() {
        smart.last_class_raw = rule_state.class_name.trim().to_string();
    }
    match answer.plan {
        Plan::Skua(rotation) => {
            let tick = smart
                .rules
                .loops
                .tick(rotation, &key, &rule_state, switches, clock);
            (tick, source)
        }
        Plan::Profile(_) | Plan::Generic => {
            let (early, cancel) = smart.rules.loops.shared_before(&key, &rule_state, switches);
            let tick = |choice| Tick {
                choice,
                cancel_auto_attack: cancel,
            };
            if let Some(c) = early {
                return (tick(c), source);
            }
            let mut legacy = host.legacy();
            legacy.counter_attack |= counter_attack;
            for (slot, ready) in legacy.ready.iter_mut().enumerate() {
                if !switches.on(slot) {
                    *ready = false;
                }
            }
            let profile = match answer.plan {
                Plan::Profile(p) => Some(p),
                _ => None,
            };
            let chosen = smart.choose_skill_with(&legacy, profile);
            (tick(chosen.map_or(Choice::Nothing, Choice::Use)), source)
        }
    }
}

#[cfg(test)]
mod tests;
