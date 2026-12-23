//! One suggested setup for the worn class, and the owner's own file of setups.
//!
//! A suggestion never runs by itself: it is used only after the person picks it
//! ([`SmartCombatStore::pick`]). The order is the person's saved setup, then the owner file, then
//! the built-in setups ([`super::setups`] and the first class list).
//!
//! # The owner file: `class_setups.json` in the BeastQuest data folder
//!
//! Optional, read only, never written by the app, and never part of a published build. Only the
//! suggestion reads it.
//!
//! ```json
//! {
//!   "version": 1,
//!   "setups": [
//!     {
//!       "class": "Test Lancer",
//!       "aliases": ["Lancer"],
//!       "fights": ["solo", "boss"],
//!       "min_rank": 5,
//!       "tip": "brace first, heal under 60% health",
//!       "mode": "Rotating",
//!       "rules": [
//!         {"skill_idx": 3, "conditions": [{"kind": "HpPct", "op": "Lt", "value": 60}]}
//!       ],
//!       "guards": [
//!         {"skill_idx": 2, "conditions": [{"kind": "SelfAura", "key": "Focus", "op": "Gt", "value": 0}]}
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! - Only `class` and one rule or guard are required. No `fights` means all three (`solo`, `boss`,
//!   `farm`); no `min_rank` means any rank.
//! - `mode`, `rules` and `guards` are written exactly as in `smart_combat.json`. `skill_idx` is
//!   0 (auto attack) to 5 (potion), so Skill 2 in the window is `1` here.
//! - `kind`: `HpPct`, `Mp`, `SelfAura`, `TargetAura`, `Counter`, `SkillReady`. `op`: `Lt`, `Le`,
//!   `Eq`, `Ge`, `Gt`.
//! - An entry that cannot be used is skipped and named in the window; the others still work.
//!
//! [`SmartCombatStore::pick`]: crate::engine::smart_combat::SmartCombatStore::pick

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::setups;
use crate::engine::smart_combat::{
    MAX_SKILL_IDX, RotationMode, SmartClassProfile, SmartGuard, SmartRule, default_class_profiles,
    find_matching_profile, is_unchanged_preset,
};

pub const OWNER_FILE: &str = "class_setups.json";
const MAX_OWNER_FILE_BYTES: u64 = 1024 * 1024;
/// Longest text shown from the owner file.
const MAX_TIP_CHARS: usize = 120;

/// What the person is fighting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fight {
    #[default]
    Solo,
    Boss,
    Farm,
}

impl Fight {
    pub const ALL: [Self; 3] = [Self::Solo, Self::Boss, Self::Farm];

    pub fn name(self) -> &'static str {
        match self {
            Self::Solo => "Solo",
            Self::Boss => "Boss",
            Self::Farm => "Farm",
        }
    }
}

/// Where a suggested setup comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    OwnerFile,
    BuiltIn,
}

/// One setup that could be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setup {
    pub profile: SmartClassProfile,
    /// The fights it is for; empty for all three.
    pub fights: Vec<Fight>,
    pub min_rank: i32,
    pub tip: String,
    pub origin: Origin,
}

/// The setups of the owner file, and what was wrong with it.
#[derive(Clone, Debug, Default)]
pub struct OwnerSetups {
    pub setups: Vec<Setup>,
    /// Plain sentences: the file or the entries that could not be used.
    pub problems: Vec<String>,
}

#[derive(Deserialize)]
struct OwnerFile {
    version: u32,
    #[serde(default)]
    setups: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct OwnerEntry {
    class: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    fights: Vec<Fight>,
    #[serde(default)]
    min_rank: i32,
    #[serde(default)]
    tip: String,
    #[serde(default)]
    mode: RotationMode,
    #[serde(default)]
    rules: Vec<SmartRule>,
    #[serde(default)]
    guards: Vec<SmartGuard>,
}

impl OwnerSetups {
    pub fn path() -> PathBuf {
        crate::options::app_data_dir().join(OWNER_FILE)
    }

    /// Reads the file; a missing one is an empty list with no problem.
    pub fn load(path: &Path) -> Self {
        let failed = |why: String| Self {
            problems: vec![format!("{OWNER_FILE} was not used: {why}")],
            ..Self::default()
        };
        match std::fs::metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => return failed(e.to_string()),
            Ok(m) if m.len() > MAX_OWNER_FILE_BYTES => return failed("it is larger than 1 MB".into()),
            Ok(_) => {}
        }
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) => failed(e.to_string()),
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        let file: OwnerFile = match serde_json::from_str(text) {
            Ok(f) => f,
            Err(e) => {
                out.problems.push(format!("{OWNER_FILE} was not used: {e}"));
                return out;
            }
        };
        if file.version != 1 {
            out.problems.push(format!(
                "{OWNER_FILE} was not used: version {} is not known",
                file.version
            ));
            return out;
        }
        for (i, value) in file.setups.into_iter().enumerate() {
            match serde_json::from_value::<OwnerEntry>(value)
                .map_err(|e| e.to_string())
                .and_then(OwnerEntry::into_setup)
            {
                Ok(s) => out.setups.push(s),
                Err(why) => out
                    .problems
                    .push(format!("{OWNER_FILE}: setup {} was skipped: {why}", i + 1)),
            }
        }
        out
    }
}

impl OwnerEntry {
    fn into_setup(self) -> Result<Setup, String> {
        let name = self.class.trim();
        if name.is_empty() {
            return Err("it names no class".into());
        }
        if self.rules.is_empty() && self.guards.is_empty() {
            return Err("it has no rules and no guards".into());
        }
        let mut slots = self
            .rules
            .iter()
            .map(|r| r.skill_idx)
            .chain(self.guards.iter().map(|g| g.skill_idx));
        if let Some(bad) = slots.find(|s| *s > MAX_SKILL_IDX) {
            return Err(format!("skill_idx {bad} is over {MAX_SKILL_IDX}"));
        }
        if self.mode == RotationMode::Priority && self.rules.is_empty() {
            return Err("a Priority setup needs a rule".into());
        }
        // An empty condition list fits always, so such a guard would switch the skill off.
        if self.guards.iter().any(|g| g.conditions.is_empty()) {
            return Err("a guard has no conditions".into());
        }
        Ok(Setup {
            profile: SmartClassProfile {
                name: name.to_string(),
                aliases: self.aliases,
                mode: self.mode,
                rules: self.rules,
                guards: self.guards,
                ..Default::default()
            },
            fights: self.fights,
            min_rank: self.min_rank,
            tip: self.tip.trim().chars().take(MAX_TIP_CHARS).collect(),
            origin: Origin::OwnerFile,
        })
    }
}

/// What the window shows for the worn class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Suggestion {
    /// No class is known yet.
    NoClass,
    /// The person has their own setup for the class; `other` can be added as a copy.
    Own { other: Option<Setup> },
    /// This setup fits. `in_use` when the person already picked exactly this one.
    Use { setup: Setup, in_use: bool },
    /// Nothing is known for the class.
    Nothing,
}

/// The one suggestion for `class_name` at `rank` (0 when unknown) in `fight`.
pub fn suggest(
    saved: &[SmartClassProfile],
    owner: &OwnerSetups,
    class_name: &str,
    rank: i32,
    fight: Fight,
) -> Suggestion {
    if class_name.trim().is_empty() {
        return Suggestion::NoClass;
    }
    let best = best_setup(owner, class_name, rank, fight);
    let mine = find_matching_profile(saved, class_name);
    match (mine, best) {
        (Some(p), other) if !is_replaceable(p) => Suggestion::Own { other },
        (_, None) => Suggestion::Nothing,
        (mine, Some(setup)) => {
            let in_use = mine.is_some_and(|p| p.picked.is_some() && p.same_setup(&setup.profile));
            Suggestion::Use { setup, in_use }
        }
    }
}

/// Whether picking a suggestion may take this saved entry's place: an untouched built-in, or an
/// earlier pick the person never edited.
pub fn is_replaceable(profile: &SmartClassProfile) -> bool {
    is_unchanged_preset(profile) || profile.is_unedited_pick()
}

/// What picking a suggestion did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickOutcome {
    /// The class uses it from now on.
    InUse,
    /// The person's own setup stays in use; the suggestion was added under this name.
    AddedCopy(String),
}

/// Puts a picked suggestion in the class list (see [`SmartCombatStore::pick`]).
///
/// [`SmartCombatStore::pick`]: crate::engine::smart_combat::SmartCombatStore::pick
pub fn apply_pick(
    list: &mut Vec<SmartClassProfile>,
    class_name: &str,
    setup: &Setup,
    fight: Fight,
) -> PickOutcome {
    let mut new = setup.profile.clone();
    let at = list.iter().position(|p| p.matches_class(class_name));
    if at.is_some_and(|i| !is_replaceable(&list[i])) {
        let base = format!("{} ({} suggestion)", new.name, fight.name());
        let taken = |n: &str| list.iter().any(|p| p.matches_class(n));
        new.name = std::iter::once(base.clone())
            .chain((2..).map(|i| format!("{base} {i}")))
            .find(|n| !taken(n))
            .unwrap_or(base);
        new.aliases.clear();
        let name = new.name.clone();
        list.push(new);
        return PickOutcome::AddedCopy(name);
    }
    // The suggestion never answers for another class the person set up themselves.
    let owned = |n: &str| list.iter().any(|p| !is_replaceable(p) && p.matches_class(n));
    new.aliases.retain(|a| !owned(a));
    if owned(&new.name) {
        new.name = class_name.trim().to_string();
    }
    new.mark_picked();
    match at {
        // Its place in the list, unless the old entry also covers a class the new one does not.
        Some(i) => {
            let old = &list[i];
            let covered = std::iter::once(&old.name)
                .chain(&old.aliases)
                .all(|n| new.matches_class(n));
            if covered {
                list[i] = new;
            } else {
                list.insert(i, new);
            }
        }
        None => list.push(new),
    }
    PickOutcome::InUse
}

fn best_setup(owner: &OwnerSetups, class_name: &str, rank: i32, fight: Fight) -> Option<Setup> {
    best_of(owner.setups.iter(), class_name, rank, fight)
        .cloned()
        .or_else(|| best_of(built_in().iter(), class_name, rank, fight).cloned())
}

/// Within one source: a setup for this fight before a general one, then the highest rank reached,
/// then the first listed.
fn best_of<'a>(
    setups: impl Iterator<Item = &'a Setup>,
    class_name: &str,
    rank: i32,
    fight: Fight,
) -> Option<&'a Setup> {
    let mut best: Option<((bool, i32), &Setup)> = None;
    for s in setups {
        let fits = s.profile.matches_class(class_name)
            && (s.fights.is_empty() || s.fights.contains(&fight))
            && (rank <= 0 || s.min_rank <= rank);
        if !fits {
            continue;
        }
        let score = (!s.fights.is_empty(), s.min_rank);
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, s));
        }
    }
    best.map(|(_, s)| s)
}

/// Every built-in setup: the first class list, the added classes and the fight-specific ones.
pub fn built_in() -> &'static [Setup] {
    static ALL: std::sync::OnceLock<Vec<Setup>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let added = setups::added().iter().chain(setups::fight_specific());
        let first = default_class_profiles()
            .iter()
            .filter(|p| !setups::added().iter().any(|a| a.profile.name == p.name));
        first
            .map(|p| Setup {
                profile: p.clone(),
                fights: vec![],
                min_rank: 0,
                tip: first_list_tip(&p.name).to_string(),
                origin: Origin::BuiltIn,
            })
            .chain(added.map(|b| Setup {
                profile: b.profile.clone(),
                fights: b.fights.to_vec(),
                min_rank: 0,
                tip: b.tip.to_string(),
                origin: Origin::BuiltIn,
            }))
            .collect()
    })
}

/// What each setup of the first class list does, read off its own rules.
fn first_list_tip(name: &str) -> &'static str {
    match name {
        "Chrono ShadowSlayer" => "reload when empty, keep the rift up, burst after four shots",
        "Arcana Invoker" => "follow the cards from The Fool to The World",
        "Void Highlord" => "hold two skills back under 60% health",
        "Scarlet Sorceress" | "Dragon of Time" => "hold two skills back under 50% health",
        "Lich" => "hold the costly skill back under 70% health",
        "ArchPaladin" => "save the heal for under 60% health",
        "Hollowborn Vindicator" => "switch skills with Safeguard and Decay",
        "King's Echo" => "hold one skill back while you wait for Corvak",
        "Master Ranger" => "spend the marks at six",
        "Kathool Adept" => "feed five times, then spend it",
        "TimeKeeper" => "keep Compress Time up and wait for four rifts",
        _ => "",
    }
}

/// The class skills still locked at `rank`, by the numbers the window shows (Skill 2 to Skill 5).
/// Skills unlock at ranks 1, 2, 3 and 5. An unknown rank (0) locks nothing.
pub fn locked_skills(rank: i32) -> &'static [u8] {
    match rank {
        1 => &[3, 4, 5],
        2 => &[4, 5],
        3 | 4 => &[5],
        _ => &[],
    }
}

impl Setup {
    /// One line saying why this setup: the class, the rank, the fight and the source.
    pub fn why(&self, class_name: &str, rank: i32, fight: Fight) -> String {
        let class = class_name.trim();
        let at_rank = if rank > 0 { format!(" at rank {rank}") } else { String::new() };
        let made_for = if self.fights.is_empty() { "It fits every fight" } else { "It is made for this" };
        let from = match self.origin {
            Origin::OwnerFile => "From your setups file",
            Origin::BuiltIn => "Built in",
        };
        let locked = match locked_skills(rank) {
            [] => String::new(),
            [one] => format!(" Skill {one} is still locked at this rank."),
            [firsts @ .., last] => {
                let firsts: Vec<String> = firsts.iter().map(u8::to_string).collect();
                format!(" Skills {} and {last} are still locked at this rank.", firsts.join(", "))
            }
        };
        format!(
            "Why: you wear {class}{at_rank} and picked {}. {made_for}. {from}.{locked}",
            fight.name()
        )
    }
}
