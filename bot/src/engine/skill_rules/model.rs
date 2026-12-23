//! The rule model: what one rotation is, step by step, in the shape Skua's runtime parser makes.
//!
//! A rotation is a list of steps; a step is a skill slot, an all-or-any join, a skip flag and its
//! rules. Every rule kind of the class setup (`hp`, `mp`, `party_hp`, `aura`, `aura_group`,
//! `wait`, `counter`, `skill_ready`, `aura_secs_left`) is here, with the serde names the class
//! setup file uses. Skua's text and JSON forms make only `hp`, `mp`, `party_hp`, `aura`,
//! `aura_group` and `wait`, with the comparisons `le` (Skua's `<`) and `ge` (Skua's `>`).

use serde::{Deserialize, Serialize};
use std::fmt;

/// Highest skill slot: 0 is the auto attack, 5 the potion slot.
pub const MAX_SLOT: usize = 5;
/// Longest wait one rule may hold the rotation for; a longer wait is cut to this and warned.
pub const MAX_WAIT_MS: u32 = 60_000;
/// Longest a Wait for Cooldown step waits for its skill's cooldown, whatever the rotation says
/// (Skua's 0, "no limit", included).
pub const MAX_COOLDOWN_WAIT_MS: u32 = 30_000;
/// Skua's timeout unit: a tick is 100 ms.
pub const TICK_MS: u32 = 100;
/// Skua's timeout when a mode gives none: 100 ticks.
pub const DEFAULT_TIMEOUT_MS: u32 = 100 * TICK_MS;
/// Longest class or aura name kept from a rule; a longer one is cut and warned.
pub const MAX_NAME_CHARS: usize = 64;

/// Skua's class modes, in the order Skua lists them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ClassMode {
    #[default]
    Base,
    Atk,
    Def,
    Farm,
    Solo,
    Supp,
    Dodge,
    Ultra,
}

impl ClassMode {
    pub const ALL: [Self; 8] = [
        Self::Base,
        Self::Atk,
        Self::Def,
        Self::Farm,
        Self::Solo,
        Self::Supp,
        Self::Dodge,
        Self::Ultra,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Base => "Base",
            Self::Atk => "Atk",
            Self::Def => "Def",
            Self::Farm => "Farm",
            Self::Solo => "Solo",
            Self::Supp => "Supp",
            Self::Dodge => "Dodge",
            Self::Ultra => "Ultra",
        }
    }

    /// The mode a name means, ignoring case and surrounding space (as Skua's `Enum.Parse`).
    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(name))
    }
}

/// How a rotation takes its turns (RF 5.6). The first two are Skua's; the last two keep
/// BeastQuest's own profiles behaving exactly as before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Loop {
    /// Skua's "Use if Available": one round from the cursor, the first usable step that says use.
    #[default]
    UseIfAvailable,
    /// Skua's "Wait for Cooldown": one step per turn; a step that says use waits for its cooldown.
    WaitForCooldown,
    /// BeastQuest's Rotating profiles (`smart_combat`).
    Rotating,
    /// BeastQuest's Priority profiles (`smart_combat`).
    Priority,
}

impl Loop {
    /// Whether this is one of Skua's two loops, which this module runs itself.
    pub fn is_skua(self) -> bool {
        matches!(self, Self::UseIfAvailable | Self::WaitForCooldown)
    }
}

/// A comparison. Skua's `<` is [`Op::Le`] (at most) and `>` is [`Op::Ge`] (at least).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Lt,
    Le,
    Eq,
    Ge,
    Gt,
}

impl Op {
    pub fn holds(self, lhs: f64, rhs: f64) -> bool {
        match self {
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
            Self::Eq => lhs == rhs,
            Self::Ge => lhs >= rhs,
            Self::Gt => lhs > rhs,
        }
    }

    /// Single-precision comparison, as Skua compares aura values (`float`).
    pub fn holds_f32(self, lhs: f64, rhs: f64) -> bool {
        self.holds(f64::from(lhs as f32), f64::from(rhs as f32))
    }

    /// Skua's character for this comparison, when it has one.
    pub fn skua_char(self) -> Option<char> {
        match self {
            Self::Le => Some('<'),
            Self::Ge => Some('>'),
            _ => None,
        }
    }

    pub fn from_skua_greater(greater: bool) -> Self {
        if greater { Self::Ge } else { Self::Le }
    }
}

/// Percent of the maximum, or the plain number (Skua's `%` and `#`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Pct,
    Abs,
}

/// Whose auras a check reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Who {
    #[default]
    #[serde(rename = "self")]
    Me,
    #[serde(rename = "target")]
    Target,
}

/// How an aura name is matched: `exact` is the full name in any case (Skua's rule); `loose`
/// also ignores spaces, `-` and `_` and reads the older single-entry number (BeastQuest's
/// migrated conditions).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuraMatch {
    #[default]
    Exact,
    Loose,
}

/// How the checks of an aura group join: Skua's `&` (all) and `:` (any).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Join {
    #[default]
    And,
    Or,
}

/// One aura comparison.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuraCheck {
    #[serde(default)]
    pub who: Who,
    pub op: Op,
    /// Lowercase, as Skua's parser leaves it (the whole rule text is lowercased first).
    pub name: String,
    #[serde(default)]
    pub value: f64,
    #[serde(default, rename = "match")]
    pub matching: AuraMatch,
}

/// One rule of a step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Rule {
    /// The player's own HP. Holds only while the player is alive.
    Hp { op: Op, value: f64, #[serde(default)] unit: Unit },
    /// The player's own MP.
    Mp { op: Op, value: f64, #[serde(default)] unit: Unit },
    /// Any player in the player's cell, the player included, alive.
    PartyHp { op: Op, value: f64, #[serde(default)] unit: Unit },
    Aura(AuraCheck),
    AuraGroup { join: Join, checks: Vec<AuraCheck> },
    /// Wait this many milliseconds before the step's next rule (Skua's `W` or `WW`).
    Wait { ms: u32 },
    /// A counter the rotation keeps (BeastQuest only; no Skua form).
    Counter { name: String, op: Op, value: f64 },
    /// Whether a slot can be used now (BeastQuest only; no Skua form).
    SkillReady { slot: usize },
    /// Seconds left on an aura; an aura with no end counts 9999, an absent one 0 (BeastQuest
    /// only; no Skua form).
    AuraSecsLeft { who: Who, name: String, op: Op, value: f64 },
}

impl Rule {
    pub fn is_wait(&self) -> bool {
        matches!(self, Self::Wait { .. })
    }

    pub fn is_aura(&self) -> bool {
        matches!(self, Self::Aura(_) | Self::AuraGroup { .. })
    }
}

/// One step: a skill slot and when to use it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// 0 to 5.
    pub slot: usize,
    /// The step holds when any rule holds (Skua's `or` word), not only all of them.
    #[serde(default)]
    pub any: bool,
    /// "Skip if not available": the step's skill is passed over at once when it cannot be used,
    /// and a rule that fails moves on to the next step (Skua's trailing `S`).
    #[serde(default)]
    pub skip: bool,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

/// Something in a rotation's source that BeastQuest read differently from the way it is written,
/// or could not read: always listed, never dropped quietly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub class: String,
    pub mode: String,
    /// The step it belongs to, counted from 1 over the `|` pieces; `None` for the class or mode.
    pub step: Option<usize>,
    pub text: String,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.class.is_empty() {
            f.write_str("(no class name)")?;
        } else {
            f.write_str(&self.class)?;
        }
        if !self.mode.is_empty() {
            write!(f, " ({})", self.mode)?;
        }
        if let Some(n) = self.step {
            write!(f, ", step {n}")?;
        }
        write!(f, ": {}", self.text)
    }
}

/// One class mode's rotation.
#[derive(Clone, Debug, PartialEq)]
pub struct Rotation {
    pub class_name: String,
    pub mode: ClassMode,
    pub loop_kind: Loop,
    /// Wait for Cooldown: how long one step waits for its skill's cooldown. 0 is Skua's "no
    /// limit", which BeastQuest caps at [`MAX_COOLDOWN_WAIT_MS`].
    pub timeout_ms: u32,
    /// Start again at step 1 when the target changes.
    pub reset_on_target: bool,
    pub steps: Vec<Step>,
    pub notes: Vec<Note>,
}

impl Rotation {
    /// Skua's generic rotation, used when nothing else answers for a class.
    pub fn generic(class_name: &str) -> Self {
        Self {
            class_name: class_name.to_string(),
            mode: ClassMode::Base,
            loop_kind: Loop::UseIfAvailable,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            reset_on_target: false,
            steps: (0..5)
                .map(|slot| Step {
                    slot,
                    ..Step::default()
                })
                .collect(),
            notes: Vec::new(),
        }
    }

    /// The longest Wait for Cooldown waits for one cooldown.
    pub fn cooldown_wait_ms(&self) -> u32 {
        if self.timeout_ms == 0 {
            MAX_COOLDOWN_WAIT_MS
        } else {
            self.timeout_ms.min(MAX_COOLDOWN_WAIT_MS)
        }
    }

    /// Whether any step reads party HP (the host then reads the cell's players).
    pub fn reads_party(&self) -> bool {
        self.steps
            .iter()
            .any(|s| s.rules.iter().any(|r| matches!(r, Rule::PartyHp { .. })))
    }
}

/// Cuts `s` to `max` characters, marking the cut.
pub(crate) fn cap_text(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push_str("...");
        out
    }
}
