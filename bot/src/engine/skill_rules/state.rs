//! What the rules read: the one `RuleState` the evaluator and the loops take (RF 5.7), and the
//! combat state the host sends (`getCombatState`, version 2) that fills it.
//!
//! Every field says its unit and what it reads when the host is older than version 2. The host
//! fields marked "unconfirmed against the live game" are read the way Skua reads them, but nobody
//! has yet compared them with a live fight (RF O-4); each is named once, in
//! [`UNCONFIRMED_FIELDS`], so one place corrects them.

use crate::engine::smart_combat::{CombatState, normalize_aura_key};
use serde::Deserialize;
use std::collections::HashMap;

use super::model::{AuraMatch, MAX_SLOT, Who};

/// Slots 0 to 5.
pub const SLOTS: usize = MAX_SLOT + 1;
/// Seconds left reported for an aura with no end (RF 5.5).
pub const NO_END_SECS: f64 = 9999.0;
/// Longest aura or class name kept from the host; the rest is cut.
const MAX_HOST_NAME_CHARS: usize = 96;
/// Most auras kept per side, and most players kept for party rules.
const MAX_HOST_ENTRIES: usize = 256;

/// Host fields read the way Skua reads them that a live fight has not yet confirmed. The release
/// notes and the report list them; O-4 settles each.
pub const UNCONFIRMED_FIELDS: &[&str] = &[
    "skillNames: the name field of world.actions.active entries (nam)",
    "party: world.uoTree players whose strFrame equals mine, me included",
    "ready: the potion slot (ref i1) refused while sArg1 is empty or within 5 s of world.lockdownPotsTS",
    "ready: stun, stone, paralyze, disable and disabled aura categories (cat) refuse every skill",
    "selfAuras/targetAuras secsLeft: hudAuras[name].end against getTimer()",
    "targetKey: MonMapID:MonID:strFrame:strMonName of the target",
];

/// One aura as the rules see it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AuraValue {
    /// Skua's rule value: the larger of the HUD stack count and the sum of the live entries'
    /// values (an entry with no value counts 1).
    pub rule: f64,
    /// BeastQuest's older single-entry number: the largest `ceil(val)` of the entries (1 for an
    /// entry with no positive value). Read by `match: loose` checks.
    pub legacy: i32,
    /// Seconds left; `None` for an aura with no end.
    pub secs_left: Option<f64>,
}

/// One player in my cell, me included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartyMember {
    pub hp: i64,
    pub max_hp: i64,
}

/// One skill slot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlotState {
    /// The game would let the skill be used now (Skua's `canUseSkill`): ranked, not locked,
    /// cooled down, enough mana, a target when it needs one, no stun, potion slot filled and not
    /// in the 5 s lockdown. Old host: today's `ready`.
    pub usable: bool,
    /// Milliseconds until its cooldown (its own or the global one) ends. Old host: 0.
    pub cd_left_ms: u32,
    /// The class rank has unlocked it. Old host: true (`usable` already holds it).
    pub is_ok: bool,
    /// The game's name for the skill, empty when unknown.
    pub name: String,
}

/// Everything a rule reads, at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleState {
    pub class_name: String,
    /// HP above 0.
    pub alive: bool,
    pub hp: i64,
    /// Old host: as sent (at least 1).
    pub max_hp: i64,
    pub mp: i64,
    /// Old host: 0, so MP percent rules never hold.
    pub max_mp: i64,
    pub has_target: bool,
    /// `MonMapID:MonID:cell:name` of the target; `None` without one. Old host: `None`.
    pub target_key: Option<String>,
    pub slots: [SlotState; SLOTS],
    /// Milliseconds left on the global cooldown. Old host: 0.
    pub gcd_ms: u32,
    /// Keyed by the full aura name in lowercase.
    pub self_auras: HashMap<String, AuraValue>,
    pub target_auras: HashMap<String, AuraValue>,
    /// Players in my cell, me included; empty unless the rotation reads party HP. Old host: empty.
    pub party: Vec<PartyMember>,
    /// A monster's counter attack is being prepared: no loop uses a skill.
    pub counter_attack: bool,
    /// The host sent version 2 (aura names are full names).
    pub full_names: bool,
}

impl Default for RuleState {
    fn default() -> Self {
        Self {
            class_name: String::new(),
            alive: true,
            hp: 1,
            max_hp: 1,
            mp: 0,
            max_mp: 0,
            has_target: false,
            target_key: None,
            slots: Default::default(),
            gcd_ms: 0,
            self_auras: HashMap::new(),
            target_auras: HashMap::new(),
            party: Vec::new(),
            counter_attack: false,
            full_names: true,
        }
    }
}

impl RuleState {
    pub fn slot(&self, slot: usize) -> Option<&SlotState> {
        self.slots.get(slot)
    }

    pub fn usable(&self, slot: usize) -> bool {
        self.slot(slot).is_some_and(|s| s.usable)
    }

    fn side(&self, who: Who) -> Option<&HashMap<String, AuraValue>> {
        match who {
            Who::Me => Some(&self.self_auras),
            Who::Target if self.has_target => Some(&self.target_auras),
            Who::Target => None,
        }
    }

    /// The aura as the given match reads it. Exact: the full name in any case (an old host sent
    /// stripped names, which are tried next). Loose: names compared without case, spaces, `-` and
    /// `_`, the largest match.
    pub fn aura(&self, who: Who, name: &str, matching: AuraMatch) -> Option<AuraValue> {
        let side = self.side(who)?;
        match matching {
            AuraMatch::Exact => {
                let key = name.to_lowercase();
                side.get(&key).copied().or_else(|| {
                    (!self.full_names)
                        .then(|| side.get(&normalize_aura_key(name)).copied())
                        .flatten()
                })
            }
            AuraMatch::Loose => {
                let key = normalize_aura_key(name);
                side.iter()
                    .filter(|(k, _)| normalize_aura_key(k) == key)
                    .map(|(_, v)| *v)
                    .reduce(|a, b| AuraValue {
                        rule: a.rule.max(b.rule),
                        legacy: a.legacy.max(b.legacy),
                        secs_left: match (a.secs_left, b.secs_left) {
                            (Some(x), Some(y)) => Some(x.max(y)),
                            _ => None,
                        },
                    })
            }
        }
    }

    /// The number an aura check compares: Skua's rule value for exact names, the older number for
    /// loose ones; 0 when the aura is absent or a target check has no target.
    pub fn aura_value(&self, who: Who, name: &str, matching: AuraMatch) -> f64 {
        match self.aura(who, name, matching) {
            None => 0.0,
            Some(v) if matching == AuraMatch::Loose => f64::from(v.legacy),
            Some(v) => v.rule,
        }
    }

    /// Seconds left on an aura: 9999 for one with no end, 0 when absent.
    pub fn aura_secs_left(&self, who: Who, name: &str) -> f64 {
        match self.aura(who, name, AuraMatch::Exact) {
            None => 0.0,
            Some(v) => v.secs_left.unwrap_or(NO_END_SECS),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The host's combat state
// ---------------------------------------------------------------------------------------------

/// One aura as the host sends it: a plain number (older host, keyed by the stripped name) or
/// `{rule, legacy, secsLeft}` (version 2, keyed by the full name in lowercase).
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum WireAura {
    Number(f64),
    Full(WireAuraFull),
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireAuraFull {
    #[serde(default)]
    rule: f64,
    #[serde(default)]
    legacy: f64,
    /// Below 0: no end.
    #[serde(default = "no_end")]
    secs_left: f64,
}

fn no_end() -> f64 {
    -1.0
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireMember {
    #[serde(default)]
    hp: f64,
    #[serde(default)]
    max_hp: f64,
}

/// `getCombatState` as the host sends it, every field defaulted so an older host still parses.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCombatState {
    #[serde(default)]
    v: u32,
    #[serde(default)]
    class_name: String,
    #[serde(default)]
    hp: f64,
    #[serde(default)]
    max_hp: Option<f64>,
    #[serde(default)]
    mp: f64,
    #[serde(default)]
    max_mp: f64,
    #[serde(default)]
    has_target: bool,
    #[serde(default)]
    counter_attack: bool,
    #[serde(default)]
    ready: Vec<bool>,
    #[serde(default)]
    cd_left_ms: Vec<f64>,
    #[serde(default)]
    gcd_ms: f64,
    #[serde(default)]
    is_ok: Vec<bool>,
    #[serde(default)]
    skill_names: Vec<Option<String>>,
    #[serde(default)]
    self_auras: HashMap<String, WireAura>,
    #[serde(default)]
    target_auras: HashMap<String, WireAura>,
    #[serde(default)]
    target_key: Option<String>,
    #[serde(default)]
    party: Vec<WireMember>,
}

fn whole(v: f64) -> i64 {
    if v.is_finite() {
        v.trunc().clamp(i64::MIN as f64, i64::MAX as f64) as i64
    } else {
        0
    }
}

fn int32(v: f64) -> i32 {
    whole(v).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn host_name(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_HOST_NAME_CHARS)
        .collect()
}

impl HostCombatState {
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| format!("combat state: {e}"))
    }

    /// Version 2 or later: aura names are full names and every field above is sent.
    pub fn is_v2(&self) -> bool {
        self.v >= 2
    }

    fn max_hp_or_one(&self) -> f64 {
        self.max_hp.filter(|m| *m > 0.0).unwrap_or(1.0)
    }

    fn rule_auras(&self, raw: &HashMap<String, WireAura>) -> HashMap<String, AuraValue> {
        let mut out: HashMap<String, AuraValue> = HashMap::new();
        for (name, v) in raw.iter().take(MAX_HOST_ENTRIES) {
            let key = host_name(name).to_lowercase();
            if key.is_empty() {
                continue;
            }
            let value = match v {
                WireAura::Number(n) => AuraValue {
                    rule: if n.is_finite() { *n } else { 0.0 },
                    legacy: int32(*n),
                    secs_left: None,
                },
                WireAura::Full(f) => AuraValue {
                    rule: if f.rule.is_finite() { f.rule } else { 0.0 },
                    legacy: int32(f.legacy),
                    secs_left: (f.secs_left.is_finite() && f.secs_left >= 0.0)
                        .then_some(f.secs_left),
                },
            };
            let slot = out.entry(key).or_default();
            slot.rule = slot.rule.max(value.rule);
            slot.legacy = slot.legacy.max(value.legacy);
            slot.secs_left = value.secs_left.or(slot.secs_left);
        }
        out
    }

    /// Today's aura map: the stripped name to the largest older number, as the host made it before
    /// version 2 (BeastQuest's own profiles read only this, so they choose exactly as before).
    fn legacy_auras(&self, raw: &HashMap<String, WireAura>) -> HashMap<String, i32> {
        let mut out: HashMap<String, i32> = HashMap::new();
        for (name, v) in raw.iter().take(MAX_HOST_ENTRIES) {
            let n = match v {
                WireAura::Number(n) => int32(*n),
                WireAura::Full(f) => int32(f.legacy),
            };
            if self.is_v2() {
                let key = normalize_aura_key(&host_name(name));
                if key.is_empty() {
                    continue;
                }
                let e = out.entry(key).or_insert(n);
                *e = (*e).max(n);
            } else {
                out.insert(host_name(name), n);
            }
        }
        out
    }

    /// The combat state BeastQuest's own profiles read, the same as before version 2.
    pub fn legacy(&self) -> CombatState {
        let mut state = CombatState {
            class_name: host_name(&self.class_name),
            hp: int32(self.hp),
            max_hp: int32(self.max_hp_or_one()).max(1),
            mp: int32(self.mp),
            has_target: self.has_target,
            counter_attack: self.counter_attack,
            ready: self.ready.iter().copied().take(SLOTS).collect(),
            self_auras: self.legacy_auras(&self.self_auras),
            target_auras: self.legacy_auras(&self.target_auras),
        };
        state.normalize_auras();
        state
    }

    /// What the rules read. `counter_attack` is the shared reading (`world::counter_attack`); the
    /// host's own flag counts too.
    pub fn rule_state(&self, counter_attack: bool) -> RuleState {
        let v2 = self.is_v2();
        let mut slots: [SlotState; SLOTS] = Default::default();
        for (i, slot) in slots.iter_mut().enumerate() {
            let usable = self.ready.get(i).copied().unwrap_or(false);
            *slot = SlotState {
                usable,
                cd_left_ms: self
                    .cd_left_ms
                    .get(i)
                    .map_or(0, |ms| whole(*ms).clamp(0, i64::from(u32::MAX)) as u32),
                is_ok: self.is_ok.get(i).copied().unwrap_or(true),
                name: self
                    .skill_names
                    .get(i)
                    .and_then(|n| n.as_deref())
                    .map(host_name)
                    .unwrap_or_default(),
            };
        }
        let hp = whole(self.hp);
        RuleState {
            class_name: host_name(&self.class_name),
            alive: hp > 0,
            hp,
            max_hp: whole(self.max_hp_or_one()),
            mp: whole(self.mp),
            max_mp: whole(self.max_mp).max(0),
            has_target: self.has_target,
            target_key: self
                .target_key
                .as_deref()
                .filter(|k| self.has_target && !k.is_empty())
                .map(host_name),
            slots,
            gcd_ms: whole(self.gcd_ms).clamp(0, i64::from(u32::MAX)) as u32,
            self_auras: self.rule_auras(&self.self_auras),
            target_auras: self.rule_auras(&self.target_auras),
            party: self
                .party
                .iter()
                .take(MAX_HOST_ENTRIES)
                .map(|m| PartyMember {
                    hp: whole(m.hp),
                    max_hp: whole(m.max_hp),
                })
                .collect(),
            counter_attack: counter_attack || self.counter_attack,
            full_names: v2,
        }
    }
}
