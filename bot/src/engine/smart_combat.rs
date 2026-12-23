//! Customizable class-aware Smart Combat configuration, presets, and rule evaluator.
//!
//! Replaces hardcoded class `match` blocks with a single JSON-serializable rule schema
//! (`SmartClassProfile`) persisted to `<app_data_dir>/smart_combat.json`, while preserving
//! full parity with the built-in class combos (CSH, Arcana Invoker, VHL, HBV, etc.).

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::engine::skill_rules::suggest::{Fight, OwnerSetups, PickOutcome, Setup, apply_pick};
use crate::engine::skill_rules::{CommunitySkills, Switches, setups};

/// Maximum 0-based skill slot index supported by Smart Combat (`0..=5` for Skills 1-6).
pub const MAX_SKILL_IDX: usize = 5;

/// Live combat snapshot returned in a single JSON call from Flash (`getCombatState`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CombatState {
    #[serde(default)]
    pub class_name: String,
    #[serde(default)]
    pub hp: i32,
    #[serde(default = "default_max_hp")]
    pub max_hp: i32,
    #[serde(default)]
    pub mp: i32,
    #[serde(default)]
    pub has_target: bool,
    #[serde(default)]
    pub counter_attack: bool,
    #[serde(default)]
    pub ready: Vec<bool>,
    #[serde(default)]
    pub self_auras: HashMap<String, i32>,
    #[serde(default)]
    pub target_auras: HashMap<String, i32>,
}

fn default_max_hp() -> i32 {
    1
}

pub fn normalize_aura_key(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    out.extend(
        name.chars()
            .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
            .map(|c| c.to_ascii_lowercase()),
    );
    out
}

/// Stack buffer used to normalize lookup keys without heap allocation in the common ASCII case.
struct KeyBuf {
    stack: [u8; 64],
    heap: String,
}

impl KeyBuf {
    fn new() -> Self {
        Self {
            stack: [0; 64],
            heap: String::new(),
        }
    }

    fn aura(&mut self, name: &str) -> &str {
        let mut len = 0usize;
        let mut ascii_fast = true;
        for b in name.bytes() {
            if b.is_ascii_whitespace() || b == b'-' || b == b'_' {
                continue;
            }
            if !b.is_ascii() || len >= self.stack.len() {
                ascii_fast = false;
                break;
            }
            self.stack[len] = b.to_ascii_lowercase();
            len += 1;
        }
        if ascii_fast {
            // SAFETY: every byte written is ASCII.
            return unsafe { std::str::from_utf8_unchecked(&self.stack[..len]) };
        }
        self.heap.clear();
        self.heap.push_str(&normalize_aura_key(name));
        &self.heap
    }

    fn counter(&mut self, name: &str) -> &str {
        let trimmed = name.trim();
        if trimmed.len() <= self.stack.len() && trimmed.is_ascii() {
            for (i, b) in trimmed.bytes().enumerate() {
                self.stack[i] = b.to_ascii_lowercase();
            }
            // SAFETY: every byte written is ASCII.
            return unsafe { std::str::from_utf8_unchecked(&self.stack[..trimmed.len()]) };
        }
        self.heap.clear();
        self.heap
            .extend(trimmed.chars().flat_map(char::to_lowercase));
        &self.heap
    }
}

impl CombatState {
    pub fn hp_pct(&self) -> i32 {
        let max_hp = self.max_hp.max(1) as f64;
        ((self.hp as f64 / max_hp) * 100.0) as i32
    }

    pub fn self_aura(&self, name: &str) -> i32 {
        if self.self_auras.is_empty() {
            return 0;
        }
        let mut key = KeyBuf::new();
        let norm = key.aura(name);
        self.self_auras
            .get(norm)
            .or_else(|| self.self_auras.get(name))
            .copied()
            .unwrap_or(0)
    }

    pub fn target_aura(&self, name: &str) -> i32 {
        if !self.has_target || self.target_auras.is_empty() {
            return 0;
        }
        let mut key = KeyBuf::new();
        let norm = key.aura(name);
        self.target_auras
            .get(norm)
            .or_else(|| self.target_auras.get(name))
            .copied()
            .unwrap_or(0)
    }

    pub fn normalized_class(&self) -> String {
        self.class_name.trim().to_ascii_lowercase()
    }

    pub fn is_skill_ready(&self, skill_idx: usize) -> bool {
        self.ready.get(skill_idx).copied().unwrap_or(false)
    }

    /// Normalizes all aura map keys in place once after deserialization so rule evaluation can
    /// do allocation-free lookups for the common already-normalized keys.
    pub fn normalize_auras(&mut self) {
        rekey_auras(&mut self.self_auras);
        rekey_auras(&mut self.target_auras);
    }

    /// Evaluates class-specific HP/MP/aura safety guards against the built-in default presets.
    pub fn can_use_skill(&self, skill_idx: usize) -> bool {
        let profile = find_matching_profile(default_class_profiles(), &self.class_name);
        is_skill_allowed_by_profile(self, &HashMap::new(), profile, skill_idx)
    }
}

fn rekey_auras(map: &mut HashMap<String, i32>) {
    if map.is_empty() {
        return;
    }
    let needs_rekey = map.keys().any(|k| normalize_aura_key(k) != *k);
    if !needs_rekey {
        return;
    }
    let old = std::mem::take(map);
    for (k, v) in old {
        *map.entry(normalize_aura_key(&k)).or_insert(0) += v;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompareOp {
    Lt,
    Le,
    Eq,
    #[default]
    Ge,
    Gt,
}

impl CompareOp {
    pub const ALL: &[Self] = &[Self::Lt, Self::Le, Self::Eq, Self::Ge, Self::Gt];

    pub fn label(self) -> &'static str {
        match self {
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Eq => "==",
            Self::Ge => ">=",
            Self::Gt => ">",
        }
    }

    pub fn eval(self, lhs: i32, rhs: i32) -> bool {
        match self {
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
            Self::Eq => lhs == rhs,
            Self::Ge => lhs >= rhs,
            Self::Gt => lhs > rhs,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConditionKind {
    #[default]
    HpPct,
    Mp,
    SelfAura,
    TargetAura,
    Counter,
    SkillReady,
}

impl ConditionKind {
    pub const ALL: &[Self] = &[
        Self::HpPct,
        Self::Mp,
        Self::SelfAura,
        Self::TargetAura,
        Self::Counter,
        Self::SkillReady,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::HpPct => "HP %",
            Self::Mp => "MP",
            Self::SelfAura => "Self Aura",
            Self::TargetAura => "Target Aura",
            Self::Counter => "Counter",
            Self::SkillReady => "Skill Ready (1-6)",
        }
    }

    pub fn uses_key(self) -> bool {
        matches!(self, Self::SelfAura | Self::TargetAura | Self::Counter)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartCondition {
    pub kind: ConditionKind,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub op: CompareOp,
    #[serde(default)]
    pub value: i32,
}

impl SmartCondition {
    pub fn hp(op: CompareOp, value: i32) -> Self {
        Self {
            kind: ConditionKind::HpPct,
            key: String::new(),
            op,
            value,
        }
    }

    pub fn mp(op: CompareOp, value: i32) -> Self {
        Self {
            kind: ConditionKind::Mp,
            key: String::new(),
            op,
            value,
        }
    }

    pub fn self_aura(name: &str, op: CompareOp, value: i32) -> Self {
        Self {
            kind: ConditionKind::SelfAura,
            key: name.to_string(),
            op,
            value,
        }
    }

    pub fn target_aura(name: &str, op: CompareOp, value: i32) -> Self {
        Self {
            kind: ConditionKind::TargetAura,
            key: name.to_string(),
            op,
            value,
        }
    }

    pub fn counter(name: &str, op: CompareOp, value: i32) -> Self {
        Self {
            kind: ConditionKind::Counter,
            key: name.to_string(),
            op,
            value,
        }
    }

    pub fn eval(&self, state: &CombatState, counters: &HashMap<String, i32>) -> bool {
        let mut key = KeyBuf::new();
        self.eval_with_buf(state, counters, &mut key)
    }

    fn eval_with_buf(
        &self,
        state: &CombatState,
        counters: &HashMap<String, i32>,
        key: &mut KeyBuf,
    ) -> bool {
        let lhs = match self.kind {
            ConditionKind::HpPct => state.hp_pct(),
            ConditionKind::Mp => state.mp,
            ConditionKind::SelfAura => {
                if state.self_auras.is_empty() {
                    0
                } else {
                    let norm = key.aura(&self.key);
                    state
                        .self_auras
                        .get(norm)
                        .or_else(|| state.self_auras.get(&self.key))
                        .copied()
                        .unwrap_or(0)
                }
            }
            ConditionKind::TargetAura => {
                if !state.has_target || state.target_auras.is_empty() {
                    0
                } else {
                    let norm = key.aura(&self.key);
                    state
                        .target_auras
                        .get(norm)
                        .or_else(|| state.target_auras.get(&self.key))
                        .copied()
                        .unwrap_or(0)
                }
            }
            ConditionKind::Counter => {
                let norm = key.counter(&self.key);
                counters
                    .get(norm)
                    .or_else(|| counters.get(&self.key))
                    .copied()
                    .unwrap_or(0)
            }
            ConditionKind::SkillReady => {
                let idx = self.value.saturating_sub(1) as usize;
                let ready = i32::from(state.is_skill_ready(idx));
                return self.op.eval(ready, 1);
            }
        };
        self.op.eval(lhs, self.value)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CounterAction {
    #[default]
    None,
    Increment {
        name: String,
        delta: i32,
    },
    Set {
        name: String,
        value: i32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RotationMode {
    #[default]
    Rotating,
    Priority,
}

impl RotationMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rotating => "Rotating",
            Self::Priority => "Priority",
        }
    }
}

/// Priority rule: when conditions match, attempt to cast `skill_idx` (`0..=5`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartRule {
    pub skill_idx: usize,
    #[serde(default)]
    pub match_any: bool,
    #[serde(default)]
    pub conditions: Vec<SmartCondition>,
    #[serde(default)]
    pub stop_if_unready: bool,
    #[serde(default)]
    pub counter_action: CounterAction,
}

/// Safety guard: blocks `skill_idx` (`0..=5`) whenever its conditions evaluate to `true`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartGuard {
    pub skill_idx: usize,
    #[serde(default)]
    pub match_any: bool,
    #[serde(default)]
    pub conditions: Vec<SmartCondition>,
}

/// Customizable combat profile for one class (and optional aliases).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartClassProfile {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub mode: RotationMode,
    #[serde(default)]
    pub rules: Vec<SmartRule>,
    #[serde(default)]
    pub guards: Vec<SmartGuard>,
    /// Set when the person picked a suggested setup: the fingerprint of the setup as picked, so a
    /// later edit shows. Files saved before this field load unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<String>,
}

impl SmartClassProfile {
    fn fingerprint(&self) -> String {
        let bare = Self {
            picked: None,
            ..self.clone()
        };
        crate::script_library::sha256_hex(&serde_json::to_vec(&bare).unwrap_or_default())
    }

    /// Marks this setup as picked, exactly as it is now.
    pub fn mark_picked(&mut self) {
        self.picked = Some(self.fingerprint());
    }

    /// A picked suggestion the person has not changed since.
    pub fn is_unedited_pick(&self) -> bool {
        self.picked.as_ref().is_some_and(|p| *p == self.fingerprint())
    }

    /// The same skills in the same order with the same rules, whatever the names.
    pub fn same_setup(&self, other: &Self) -> bool {
        (self.mode, &self.rules, &self.guards) == (other.mode, &other.rules, &other.guards)
    }

    pub fn matches_class(&self, class_name: &str) -> bool {
        let needle = class_name.trim();
        if needle.is_empty() {
            return false;
        }
        self.name.trim().eq_ignore_ascii_case(needle)
            || self
                .aliases
                .iter()
                .any(|a| a.trim().eq_ignore_ascii_case(needle))
    }
}

fn normalize_counter_key(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

fn eval_conditions(
    state: &CombatState,
    counters: &HashMap<String, i32>,
    match_any: bool,
    conditions: &[SmartCondition],
) -> bool {
    if conditions.is_empty() {
        return true;
    }
    let mut key = KeyBuf::new();
    if match_any {
        conditions
            .iter()
            .any(|c| c.eval_with_buf(state, counters, &mut key))
    } else {
        conditions
            .iter()
            .all(|c| c.eval_with_buf(state, counters, &mut key))
    }
}

fn is_skill_allowed_by_profile(
    state: &CombatState,
    counters: &HashMap<String, i32>,
    profile: Option<&SmartClassProfile>,
    skill_idx: usize,
) -> bool {
    let Some(prof) = profile else {
        return true;
    };
    !prof
        .guards
        .iter()
        .filter(|g| g.skill_idx == skill_idx)
        .any(|g| eval_conditions(state, counters, g.match_any, &g.conditions))
}

fn is_castable_with_profile(
    state: &CombatState,
    counters: &HashMap<String, i32>,
    profile: Option<&SmartClassProfile>,
    skill_idx: usize,
) -> bool {
    state.is_skill_ready(skill_idx)
        && is_skill_allowed_by_profile(state, counters, profile, skill_idx)
}

fn apply_counter_action(counters: &mut HashMap<String, i32>, action: &CounterAction) {
    match action {
        CounterAction::None => {}
        CounterAction::Increment { name, delta } => {
            let key = normalize_counter_key(name);
            if !key.is_empty() {
                let entry = counters.entry(key).or_insert(0);
                *entry = entry.saturating_add(*delta);
            }
        }
        CounterAction::Set { name, value } => {
            let key = normalize_counter_key(name);
            if !key.is_empty() {
                counters.insert(key, *value);
            }
        }
    }
}

pub fn find_matching_profile<'a>(
    profiles: &'a [SmartClassProfile],
    class_name: &str,
) -> Option<&'a SmartClassProfile> {
    profiles.iter().find(|p| p.matches_class(class_name))
}

/// Persistent per-bot smart class combo state.
#[derive(Clone, Debug, Default)]
pub struct SmartCombatState {
    pub skill_index: usize,
    pub counters: HashMap<String, i32>,
    pub last_class: String,
    pub last_class_raw: String,
    /// The Skua rule loops, the run rotation and the requested mode (`skill_rules`).
    pub rules: crate::engine::skill_rules::TabRules,
}

impl SmartCombatState {
    pub fn reset(&mut self) {
        self.skill_index = 0;
        self.counters.clear();
        self.last_class.clear();
        self.rules.loops.reset();
    }

    pub fn counter(&self, name: &str) -> i32 {
        let mut key = KeyBuf::new();
        let norm = key.counter(name);
        self.counters
            .get(norm)
            .or_else(|| self.counters.get(name.trim()))
            .copied()
            .unwrap_or(0)
    }

    /// Evaluates using the built-in default presets (convenient for tests/headless fallback).
    pub fn choose_skill(&mut self, state: &CombatState) -> Option<usize> {
        let profile = find_matching_profile(default_class_profiles(), &state.class_name);
        self.choose_skill_with(state, profile)
    }

    /// Picks the next skill index (`0..=5`) using an optional customizable `SmartClassProfile`.
    pub fn choose_skill_with(
        &mut self,
        state: &CombatState,
        profile: Option<&SmartClassProfile>,
    ) -> Option<usize> {
        if !state.has_target || state.counter_attack {
            return None;
        }

        if !state.class_name.trim().is_empty() {
            self.last_class_raw = state.class_name.trim().to_string();
        }
        let profile_key = profile
            .map(|p| p.name.trim().to_ascii_lowercase())
            .unwrap_or_else(|| state.normalized_class());
        if !profile_key.is_empty() && profile_key != self.last_class {
            self.last_class = profile_key;
            self.skill_index = 0;
            self.counters.clear();
        }

        match profile {
            Some(prof) if prof.mode == RotationMode::Priority => {
                for rule in &prof.rules {
                    if eval_conditions(state, &self.counters, rule.match_any, &rule.conditions) {
                        if is_castable_with_profile(state, &self.counters, profile, rule.skill_idx)
                        {
                            apply_counter_action(&mut self.counters, &rule.counter_action);
                            return Some(rule.skill_idx);
                        }
                        if rule.stop_if_unready {
                            return None;
                        }
                    }
                }
                None
            }
            Some(prof) => {
                for rule in &prof.rules {
                    if eval_conditions(state, &self.counters, rule.match_any, &rule.conditions)
                        && is_castable_with_profile(state, &self.counters, profile, rule.skill_idx)
                    {
                        apply_counter_action(&mut self.counters, &rule.counter_action);
                        return Some(rule.skill_idx);
                    }
                }
                self.choose_rotating(state, profile)
            }
            None => self.choose_rotating(state, None),
        }
    }

    fn choose_rotating(
        &mut self,
        state: &CombatState,
        profile: Option<&SmartClassProfile>,
    ) -> Option<usize> {
        for i in 0..5 {
            let idx = (self.skill_index + i) % 5;
            if is_castable_with_profile(state, &self.counters, profile, idx) {
                self.skill_index = (idx + 1) % 5;
                return Some(idx);
            }
        }
        None
    }
}

/// Persistent thread-safe store for user-customizable Smart Combat profiles.
pub struct SmartCombatStore {
    profiles: RwLock<Vec<SmartClassProfile>>,
    /// The approved community rule file (`skill_rules::community`), read on first use.
    community: RwLock<Option<Arc<CommunitySkills>>>,
    /// Where the community file and the approvals are read from; `None` reads nothing.
    community_from: Option<(PathBuf, PathBuf)>,
    /// Slots switched off per class (lowercase name); every slot is on by default.
    switches: RwLock<HashMap<String, Switches>>,
    /// Where the class list is saved; `None` is the BeastQuest data folder.
    dir: Option<PathBuf>,
}

/// Whether `profile` is one of the built-in presets, unchanged.
pub fn is_unchanged_preset(profile: &SmartClassProfile) -> bool {
    default_class_profiles()
        .iter()
        .any(|d| d.name == profile.name && d == profile)
}

impl Default for SmartCombatStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SmartCombatStore {
    pub fn new() -> Self {
        let loaded = load_profiles(&crate::options::app_data_dir());
        // Unit tests never read the person's script library or approvals.
        #[cfg(test)]
        let community_from = None;
        #[cfg(not(test))]
        let community_from = Some((
            crate::script_library::default_library_root(),
            crate::script_library::state::default_state_path(),
        ));
        Self {
            profiles: RwLock::new(loaded),
            community: RwLock::new(None),
            community_from,
            switches: RwLock::new(HashMap::new()),
            dir: None,
        }
    }

    pub fn from_profiles(profiles: Vec<SmartClassProfile>) -> Self {
        Self {
            profiles: RwLock::new(profiles),
            community: RwLock::new(None),
            community_from: None,
            switches: RwLock::new(HashMap::new()),
            dir: None,
        }
    }

    /// The class list saved in `dir`, which later saves go to as well (tests).
    pub fn in_dir(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir.clone()),
            ..Self::from_profiles(load_profiles(&dir))
        }
    }

    /// The community rotations: read from the script library on first use, and only when the
    /// person approved the file's exact bytes (or scripts run without asking, `gate::asks`).
    pub fn community(&self) -> Arc<CommunitySkills> {
        if let Some(c) = self.community.read().as_ref() {
            return c.clone();
        }
        self.reload_community()
    }

    /// Reads the community file again (after an approval or a library update).
    pub fn reload_community(&self) -> Arc<CommunitySkills> {
        let loaded = Arc::new(match &self.community_from {
            Some((library, state)) => {
                let approved = crate::script_library::state::ScriptsState::load(state)
                    .map(|s| s.approved_hashes)
                    .unwrap_or_default();
                CommunitySkills::load(library, &approved)
            }
            None => CommunitySkills::default(),
        });
        *self.community.write() = Some(loaded.clone());
        loaded
    }

    /// Uses these community rotations (tests, and a later setup store).
    pub fn set_community(&self, community: CommunitySkills) {
        *self.community.write() = Some(Arc::new(community));
    }

    /// Which slots automation may use for a class.
    pub fn switches_for(&self, class_name: &str) -> Switches {
        self.switches
            .read()
            .get(&class_name.trim().to_lowercase())
            .copied()
            .unwrap_or_default()
    }

    pub fn set_switches(&self, class_name: &str, switches: Switches) {
        self.switches
            .write()
            .insert(class_name.trim().to_lowercase(), switches);
    }

    /// Runs `f` with the person's profiles borrowed under the read lock.
    pub fn with_profiles<R>(&self, f: impl FnOnce(&[SmartClassProfile]) -> R) -> R {
        f(&self.profiles.read())
    }

    pub fn profiles(&self) -> Vec<SmartClassProfile> {
        self.profiles.read().clone()
    }

    pub fn find_profile(&self, class_name: &str) -> Option<SmartClassProfile> {
        let guard = self.profiles.read();
        find_matching_profile(&guard, class_name).cloned()
    }

    /// Runs `f` with the matching profile borrowed under the read lock (no clone).
    pub fn with_profile<R>(&self, class_name: &str, f: impl FnOnce(Option<&SmartClassProfile>) -> R) -> R {
        let guard = self.profiles.read();
        let profile = find_matching_profile(&guard, class_name);
        f(profile)
    }

    pub fn save_profiles(&self, profiles: Vec<SmartClassProfile>) -> Result<(), String> {
        let dir = self.dir.clone().unwrap_or_else(crate::options::app_data_dir);
        save_profiles_to(&dir, &profiles)?;
        *self.profiles.write() = profiles;
        save_known_classes(&dir)
    }

    /// Uses a suggested setup for `class_name` from now on and saves it. A setup the person wrote
    /// or edited is never replaced: the suggestion is then added as a copy that no class uses.
    pub fn pick(&self, class_name: &str, setup: &Setup, fight: Fight) -> Result<PickOutcome, String> {
        let mut profiles = self.profiles();
        let outcome = apply_pick(&mut profiles, class_name, setup, fight);
        self.save_profiles(profiles)?;
        Ok(outcome)
    }

    /// The owner's own file of setups, read now.
    pub fn owner_setups(&self) -> OwnerSetups {
        match &self.dir {
            Some(dir) => OwnerSetups::load(&dir.join(crate::engine::skill_rules::suggest::OWNER_FILE)),
            None => OwnerSetups::load(&OwnerSetups::path()),
        }
    }

    pub fn reset_defaults(&self) -> Result<Vec<SmartClassProfile>, String> {
        let defaults = default_class_profiles();
        self.save_profiles(defaults.to_vec())?;
        Ok(defaults.to_vec())
    }
}

const CONFIG_FILE: &str = "smart_combat.json";
/// The added built-in classes the saved list already had a chance to hold. One of them that is
/// missing from the list was deleted by the person and stays gone.
const KNOWN_FILE: &str = "smart_combat_known.json";

pub fn smart_combat_config_path() -> PathBuf {
    crate::options::app_data_dir().join(CONFIG_FILE)
}

/// The saved class list, with built-in classes added since it was saved. A first-list class
/// missing from it was deleted, and so was an added class it already knew: neither comes back.
fn load_profiles(dir: &Path) -> Vec<SmartClassProfile> {
    let Some(mut profiles) = read_profiles(dir) else {
        return default_class_profiles().to_vec();
    };
    let known = known_classes(dir);
    for new in setups::added() {
        let name = &new.profile.name;
        if !known.contains(name) && find_matching_profile(&profiles, name).is_none() {
            profiles.push(new.profile.clone());
        }
    }
    profiles
}

fn read_profiles(dir: &Path) -> Option<Vec<SmartClassProfile>> {
    let raw = std::fs::read_to_string(dir.join(CONFIG_FILE)).ok()?;
    let profiles: Vec<SmartClassProfile> = serde_json::from_str(&raw).ok()?;
    (!profiles.is_empty()).then_some(profiles)
}

fn known_classes(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(KNOWN_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_profiles_to(dir: &Path, profiles: &[SmartClassProfile]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create dir error: {e}"))?;
    let json =
        serde_json::to_string_pretty(profiles).map_err(|e| format!("serialize error: {e}"))?;
    std::fs::write(dir.join(CONFIG_FILE), json).map_err(|e| format!("write error: {e}"))
}

/// Records every added class as offered. Written after the list, so a failed save never hides one.
fn save_known_classes(dir: &Path) -> Result<(), String> {
    let mut known = known_classes(dir);
    for new in setups::added() {
        if !known.contains(&new.profile.name) {
            known.push(new.profile.name.clone());
        }
    }
    let json = serde_json::to_string_pretty(&known).map_err(|e| format!("serialize error: {e}"))?;
    std::fs::write(dir.join(KNOWN_FILE), json).map_err(|e| format!("write error: {e}"))
}

/// Canonical Single Source of Truth for all built-in Smart Combat class profiles.
/// Allocated once and shared for the lifetime of the process.
pub fn default_class_profiles() -> &'static [SmartClassProfile] {
    static DEFAULTS: OnceLock<Vec<SmartClassProfile>> = OnceLock::new();
    DEFAULTS
        .get_or_init(|| {
            let mut all = build_first_class_profiles();
            all.extend(setups::added().iter().map(|s| s.profile.clone()));
            all
        })
        .as_slice()
}

/// The first class list. Classes added later are in `skill_rules::setups`, so a saved list without
/// them can be told from one the person deleted them from.
fn build_first_class_profiles() -> Vec<SmartClassProfile> {
    vec![
        SmartClassProfile {
            name: "Chrono ShadowSlayer".into(),
            aliases: vec!["Chrono ShadowHunter".into()],
            mode: RotationMode::Priority,
            rules: vec![
                SmartRule {
                    skill_idx: 4,
                    match_any: false,
                    conditions: vec![SmartCondition::counter("rift", CompareOp::Ge, 4)],
                    stop_if_unready: true,
                    counter_action: CounterAction::Set {
                        name: "rift".into(),
                        value: 0,
                    },
                },
                SmartRule {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![SmartCondition::self_aura("Rounds Empty", CompareOp::Gt, 0)],
                    stop_if_unready: true,
                    counter_action: CounterAction::None,
                },
                SmartRule {
                    skill_idx: 2,
                    match_any: false,
                    conditions: vec![SmartCondition::self_aura("Temporal Rift", CompareOp::Lt, 1)],
                    stop_if_unready: true,
                    counter_action: CounterAction::None,
                },
                SmartRule {
                    skill_idx: 3,
                    match_any: false,
                    conditions: vec![],
                    stop_if_unready: false,
                    counter_action: CounterAction::Increment {
                        name: "rift".into(),
                        delta: 1,
                    },
                },
            ],
            guards: vec![],
            ..Default::default()
        },
        SmartClassProfile {
            name: "Arcana Invoker".into(),
            aliases: vec![],
            mode: RotationMode::Priority,
            rules: vec![
                SmartRule {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![
                        SmartCondition::self_aura("XXI - The World", CompareOp::Le, 0),
                        SmartCondition::self_aura("0 - The Fool", CompareOp::Le, 0),
                    ],
                    stop_if_unready: false,
                    counter_action: CounterAction::None,
                },
                SmartRule {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![
                        SmartCondition::self_aura("XXI - The World", CompareOp::Le, 0),
                        SmartCondition::self_aura("XX - Judgement", CompareOp::Gt, 0),
                    ],
                    stop_if_unready: false,
                    counter_action: CounterAction::None,
                },
                SmartRule {
                    skill_idx: 2,
                    match_any: false,
                    conditions: vec![],
                    stop_if_unready: false,
                    counter_action: CounterAction::None,
                },
                SmartRule {
                    skill_idx: 4,
                    match_any: false,
                    conditions: vec![],
                    stop_if_unready: false,
                    counter_action: CounterAction::None,
                },
                SmartRule {
                    skill_idx: 3,
                    match_any: true,
                    conditions: vec![
                        SmartCondition::self_aura("XX - Judgement", CompareOp::Gt, 0),
                        SmartCondition::mp(CompareOp::Gt, 50),
                    ],
                    stop_if_unready: false,
                    counter_action: CounterAction::None,
                },
                SmartRule {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![SmartCondition::self_aura(
                        "End of The World",
                        CompareOp::Gt,
                        10,
                    )],
                    stop_if_unready: false,
                    counter_action: CounterAction::None,
                },
            ],
            guards: vec![],
            ..Default::default()
        },
        SmartClassProfile {
            name: "Void Highlord".into(),
            aliases: vec![],
            mode: RotationMode::Rotating,
            rules: vec![],
            guards: vec![
                SmartGuard {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 60)],
                },
                SmartGuard {
                    skill_idx: 3,
                    match_any: false,
                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 60)],
                },
            ],
            ..Default::default()
        },
        SmartClassProfile {
            name: "Scarlet Sorceress".into(),
            aliases: vec![],
            mode: RotationMode::Rotating,
            rules: vec![],
            guards: vec![
                SmartGuard {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 50)],
                },
                SmartGuard {
                    skill_idx: 4,
                    match_any: false,
                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 50)],
                },
            ],
            ..Default::default()
        },
        SmartClassProfile {
            name: "Dragon of Time".into(),
            aliases: vec![],
            mode: RotationMode::Rotating,
            rules: vec![],
            guards: vec![
                SmartGuard {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 50)],
                },
                SmartGuard {
                    skill_idx: 3,
                    match_any: false,
                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 50)],
                },
            ],
            ..Default::default()
        },
        SmartClassProfile {
            name: "Lich".into(),
            aliases: vec![],
            mode: RotationMode::Rotating,
            rules: vec![],
            guards: vec![
                SmartGuard {
                    skill_idx: 4,
                    match_any: false,
                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 70)],
                },
                SmartGuard {
                    skill_idx: 3,
                    match_any: false,
                    conditions: vec![SmartCondition::mp(CompareOp::Gt, 40)],
                },
            ],
            ..Default::default()
        },
        SmartClassProfile {
            name: "ArchPaladin".into(),
            aliases: vec![],
            mode: RotationMode::Rotating,
            rules: vec![],
            guards: vec![SmartGuard {
                skill_idx: 2,
                match_any: false,
                conditions: vec![SmartCondition::hp(CompareOp::Gt, 60)],
            }],
            ..Default::default()
        },
        SmartClassProfile {
            name: "Hollowborn Vindicator".into(),
            aliases: vec![],
            mode: RotationMode::Rotating,
            rules: vec![],
            guards: vec![
                SmartGuard {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![SmartCondition::self_aura("Safeguard", CompareOp::Le, 0)],
                },
                SmartGuard {
                    skill_idx: 3,
                    match_any: false,
                    conditions: vec![SmartCondition::self_aura("Safeguard", CompareOp::Le, 0)],
                },
                SmartGuard {
                    skill_idx: 2,
                    match_any: true,
                    conditions: vec![
                        SmartCondition::self_aura("Safeguard", CompareOp::Gt, 0),
                        SmartCondition::self_aura("Decay", CompareOp::Le, 0),
                    ],
                },
                SmartGuard {
                    skill_idx: 4,
                    match_any: true,
                    conditions: vec![
                        SmartCondition::self_aura("Safeguard", CompareOp::Gt, 0),
                        SmartCondition::self_aura("Decay", CompareOp::Gt, 0),
                    ],
                },
            ],
            ..Default::default()
        },
        SmartClassProfile {
            name: "King's Echo".into(),
            aliases: vec!["Kings Echo".into()],
            mode: RotationMode::Rotating,
            rules: vec![],
            guards: vec![SmartGuard {
                skill_idx: 3,
                match_any: false,
                conditions: vec![SmartCondition::self_aura(
                    "Waiting For Corvak",
                    CompareOp::Gt,
                    0,
                )],
            }],
            ..Default::default()
        },
        SmartClassProfile {
            name: "Master Ranger".into(),
            aliases: vec!["Ranger".into()],
            mode: RotationMode::Rotating,
            rules: vec![SmartRule {
                skill_idx: 3,
                match_any: true,
                conditions: vec![
                    SmartCondition::self_aura("Marks", CompareOp::Ge, 6),
                    SmartCondition::target_aura("Marks", CompareOp::Ge, 6),
                ],
                stop_if_unready: false,
                counter_action: CounterAction::None,
            }],
            guards: vec![
                SmartGuard {
                    skill_idx: 3,
                    match_any: false,
                    conditions: vec![
                        SmartCondition::self_aura("Marks", CompareOp::Lt, 6),
                        SmartCondition::target_aura("Marks", CompareOp::Lt, 6),
                    ],
                },
                SmartGuard {
                    skill_idx: 4,
                    match_any: false,
                    conditions: vec![SmartCondition::self_aura("Vampiric Shot", CompareOp::Gt, 0)],
                },
            ],
            ..Default::default()
        },
        SmartClassProfile {
            name: "Kathool Adept".into(),
            aliases: vec![],
            mode: RotationMode::Rotating,
            rules: vec![SmartRule {
                skill_idx: 3,
                match_any: false,
                conditions: vec![SmartCondition::self_aura("Feeding", CompareOp::Ge, 5)],
                stop_if_unready: false,
                counter_action: CounterAction::None,
            }],
            guards: vec![SmartGuard {
                skill_idx: 3,
                match_any: false,
                conditions: vec![SmartCondition::self_aura("Feeding", CompareOp::Lt, 5)],
            }],
            ..Default::default()
        },
        SmartClassProfile {
            name: "TimeKeeper".into(),
            aliases: vec!["TimeKiller".into()],
            mode: RotationMode::Rotating,
            rules: vec![SmartRule {
                skill_idx: 2,
                match_any: false,
                conditions: vec![SmartCondition::self_aura("Compress Time", CompareOp::Le, 0)],
                stop_if_unready: false,
                counter_action: CounterAction::None,
            }],
            guards: vec![
                SmartGuard {
                    skill_idx: 3,
                    match_any: false,
                    conditions: vec![SmartCondition::self_aura("Temporal Rift", CompareOp::Lt, 4)],
                },
                SmartGuard {
                    skill_idx: 2,
                    match_any: false,
                    conditions: vec![SmartCondition::self_aura("Compress Time", CompareOp::Gt, 0)],
                },
            ],
            ..Default::default()
        },
    ]
}
