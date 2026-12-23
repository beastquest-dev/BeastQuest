//! Automatic potions and buffs: the per-tab engine and the verified-use registry.
//!
//! - [`ConsumableEngine`] decides, once per tick, whether one picked bag item should be used or
//!   put in the potion slot. It reads the game only through [`ConsumableView`] and acts only
//!   through [`ConsumableSends`], so it runs against fakes in tests; wiring it to a tab, to the
//!   Follower and to C# runs is a later package (RF-CONS-WIRE). At most one send per tick.
//! - [`Registry`] (`bot/assets/verified-actions.json`) says how each kind of action BeastQuest
//!   would otherwise build by hand may be used: tonic and elixir use, and the enhancement
//!   message. Every kind ships `unverified`, because nobody has recorded how the game uses a
//!   tonic or an elixir since its change of 20261126, so the engine never sends one. Potions
//!   and scrolls need no entry: they go through the game's own `equipPotion` and potion-slot
//!   skill, and the game builds every message itself.
//! - After a game build change, a kind recorded as a message (`bag_use`) stays off until this
//!   install sees the game itself send a matching one ([`compare_with_template`],
//!   [`VerifiedBuilds`], `learned/verified-builds.json`). Nothing is sent to find out; telling
//!   the game's sends from BeastQuest's is the capture's job (RF-CONS-WIRE).
//! - Which aura an item gives comes from what this install saw after a confirmed use
//!   ([`LearnedAuras`]), else from the shipped seed table of cited pairs ([`SeedAuras`]), else
//!   a timer. Nothing is guessed from the item name.
//!
//! Nothing here buys, and every item is matched by its exact ItemID.

use crate::game::state::AuraSnap;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};

/// How often the tab's loop is meant to call [`ConsumableEngine::tick`].
pub const TICK_MS: u64 = 700;
/// Two uses (any items) are at least this far apart.
pub const ACTION_GAP_MS: u64 = 1_500;
/// Any two sends of the engine (a use or an equip) are at least this far apart.
pub const SEND_GAP_MS: u64 = 700;
/// One item is not tried again within this time of its last attempt.
pub const SAME_ITEM_GAP_MS: u64 = 6_000;
/// A use must show its aura or a lower count within this time, or it failed.
pub const CONFIRM_WINDOW_MS: u64 = 3_000;
/// An equip must put the item in the potion slot within this time, or it failed.
pub const EQUIP_LAND_MS: u64 = 3_000;
/// A slot claimed for a use is released after this long without the use.
pub const CLAIM_MS: u64 = 10_000;
/// After a respawn nothing is used for this long.
pub const RESPAWN_WAIT_MS: u64 = 2_000;
/// Failed attempts of one item in one session that switch its entry off for the session.
pub const FAILURES_TO_STOP: u8 = 2;
pub const DEFAULT_RESERVE: u32 = 1;
pub const DEFAULT_REFRESH_SECS_LEFT: u32 = 5;
pub const DEFAULT_BOSS_MIN_HP: i64 = 100_000;
/// Game text (item and aura names) is cut to this many characters.
pub const NAME_CAP: usize = 64;
/// Use lines kept for the window.
pub const RECENT_LINES: usize = 20;
/// Confirmed uses that must each show the same one new aura before it is learned for the item.
pub const LEARN_AFTER_USES: u8 = 2;
/// Aura names remembered as coming on by themselves (with no use waiting). Once this many are
/// held, nothing more is learned this session.
pub const BACKGROUND_CAP: usize = 1_024;

// ---- the class setup entry -----------------------------------------------------------------

/// What a picked item is. The owner chooses it when picking; for tonics and elixirs the name
/// and the game's `sLink` field can only make it stricter ([`gated_kind`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsumableKind {
    Tonic,
    Elixir,
    Potion,
    Scroll,
}

impl ConsumableKind {
    pub const ALL: [ConsumableKind; 4] = [Self::Tonic, Self::Elixir, Self::Potion, Self::Scroll];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tonic => "tonic",
            Self::Elixir => "elixir",
            Self::Potion => "potion",
            Self::Scroll => "scroll",
        }
    }

    /// Tonics and elixirs: the kinds the game stopped letting players equip on 20261126. They
    /// are used only through a [`Registry`] path verified for the loaded game build.
    pub fn needs_registry(self) -> bool {
        matches!(self, Self::Tonic | Self::Elixir)
    }

    /// The timer used when no aura is known for an item of this kind: 900 s for tonics and
    /// elixirs, 30 s for potions, 15 s for scrolls. These three numbers are the defaults of the
    /// MIT-licensed Tw1st3r plugin (REF `tw1st3rr__Plugin/Tw1st3r.cs:384-389`), whose 700 ms
    /// pace the design also takes (requested-features design 6.3). Only the numbers are used;
    /// none of the plugin's code, name guessing or class table is.
    pub fn default_timer_secs(self) -> u32 {
        match self {
            Self::Tonic | Self::Elixir => 900,
            Self::Potion => 30,
            Self::Scroll => 15,
        }
    }
}

/// When an entry may fire, before its refresh rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// In or out of combat.
    Always,
    /// Only while the player is in combat (the default).
    #[default]
    InCombat,
    /// Only in combat with a target whose max HP is at least `boss_min_hp`.
    Boss,
}

/// How an entry knows its buff needs using again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refresh {
    /// When its aura is gone or about to end; a timer when no aura is known for the item.
    #[default]
    Aura,
    /// Every `timer_secs` (or the kind's default), whatever the auras show.
    Timer,
}

/// One consumable pick of a class (the `consumables` list of a class in `class-setups.json`,
/// requested-features design 4.2). The class setup store owns the file; this is the shape the
/// engine reads, so the store can reuse it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsumableEntry {
    pub kind: ConsumableKind,
    /// The game's ItemID. 0 means not bound yet ("waiting for this item"); see [`bind_exact_name`].
    #[serde(default)]
    pub item_id: i32,
    /// The item's name as picked, for the window and for binding.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub when: When,
    /// For [`When::Boss`]; `None` means [`DEFAULT_BOSS_MIN_HP`].
    #[serde(default)]
    pub boss_min_hp: Option<i64>,
    /// Also only while the player's HP is at or below this percent.
    #[serde(default)]
    pub hp_below_pct: Option<f64>,
    #[serde(default)]
    pub refresh: Refresh,
    /// The aura counts as gone once it has this many seconds or fewer left.
    #[serde(default = "default_refresh_secs_left")]
    pub refresh_secs_left: u32,
    /// An aura name the owner typed for this item; it comes before learned and seed pairs.
    #[serde(default)]
    pub aura: Option<String>,
    /// How many are kept back: a use needs a live count above this. Absent or unreadable is
    /// [`DEFAULT_RESERVE`]; 0 only when the owner typed it.
    #[serde(default = "default_reserve", deserialize_with = "de_reserve")]
    pub reserve: u32,
    /// A scroll kept in the potion slot (equipped, never used by this engine).
    #[serde(default)]
    pub keep_in_slot: bool,
    /// The restock settings (RF-RESTOCK's), kept as they are.
    #[serde(default)]
    pub restock: Option<serde_json::Value>,
    /// The timer for this item when no aura is known; `None` is the kind's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer_secs: Option<u32>,
}

fn default_refresh_secs_left() -> u32 {
    DEFAULT_REFRESH_SECS_LEFT
}

fn default_reserve() -> u32 {
    DEFAULT_RESERVE
}

/// A reserve that is not a whole number of 0 or more reads as [`DEFAULT_RESERVE`].
fn de_reserve<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_u64().map_or(DEFAULT_RESERVE, |n| u32::try_from(n).unwrap_or(u32::MAX)))
}

impl ConsumableEntry {
    /// A new entry as the window would make it: on, in combat, reserve 1.
    pub fn new(kind: ConsumableKind, item_id: i32, name: &str) -> Self {
        Self {
            kind,
            item_id,
            name: name.to_string(),
            on: true,
            when: When::InCombat,
            boss_min_hp: None,
            hp_below_pct: None,
            refresh: Refresh::Aura,
            refresh_secs_left: DEFAULT_REFRESH_SECS_LEFT,
            aura: None,
            reserve: DEFAULT_RESERVE,
            keep_in_slot: false,
            restock: None,
            timer_secs: None,
        }
    }

    fn timer_secs(&self) -> u32 {
        self.timer_secs.unwrap_or_else(|| self.kind.default_timer_secs()).max(1)
    }

    fn is_keep_scroll(&self) -> bool {
        self.kind == ConsumableKind::Scroll && self.keep_in_slot
    }
}

/// The entries a class uses: its own when it has any, else the fallback list for all classes.
pub fn entries_for_class<'a>(
    class_entries: &'a [ConsumableEntry],
    fallback: &'a [ConsumableEntry],
) -> &'a [ConsumableEntry] {
    if class_entries.is_empty() { fallback } else { class_entries }
}

// ---- what the engine reads and how it acts -------------------------------------------------

/// A bag item as the engine needs it, read live.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BagItem {
    pub item_id: i32,
    pub char_item_id: i32,
    pub name: String,
    /// `None` when the count cannot be read: then the item is never used.
    pub qty: Option<i32>,
    /// The game's `sType`.
    pub category: String,
    /// `bTemp`, or the item sits in the temporary inventory.
    pub temp: bool,
    /// The game's `sLink` (the reference data shows "tonic", "elixir", "potion", "scroll" for
    /// consumables; unconfirmed against the live game since 20261126). Empty when unknown.
    pub link: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BagRead {
    Held(BagItem),
    NotHeld,
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotRead {
    /// The potion slot holds this ItemID.
    Holds(i32),
    Empty,
    Unreadable,
}

/// The game state the engine reads. Every method reads live.
pub trait ConsumableView {
    fn logged_in(&self) -> bool;
    fn alive(&self) -> bool;
    fn map_loading(&self) -> bool;
    fn in_combat(&self) -> bool;
    /// The player's HP in percent; `None` when it cannot be read.
    fn hp_pct(&self) -> Option<f64>;
    /// Max HP of the targeted monster; `None` without a monster target.
    fn target_max_hp(&self) -> Option<i64>;
    fn self_auras(&self) -> Vec<AuraSnap>;
    /// The bag item with exactly this ItemID (bag only, never the bank).
    fn bag_item(&self, item_id: i32) -> BagRead;
    fn potion_slot(&self) -> SlotRead;
    /// The potion slot may be used now: not cooling down, not inside the game's 5-second
    /// potion lockdown, not empty.
    fn potion_slot_ready(&self) -> bool;
    /// The game's 5-second potion lockdown is on, whatever the slot holds. Skua's own check
    /// reads `world.lockdownPots` with `world.lockdownPotsTS` under 5000 ms ago (SKUA
    /// `Skua.AS3/skua/src/skua/api/Skills.as:55`). Nothing is equipped into the potion slot while
    /// it is on. Which game actions start it (a use, an equip, or both) is unconfirmed against
    /// the live game (O-1 step 5).
    fn potion_lockdown(&self) -> bool;
    /// The game's equip lock is on.
    fn equip_locked(&self) -> bool;
    /// The room id, for a verified `bag_use` template.
    fn room_id(&self) -> Option<i64> {
        None
    }
    /// The potion slot must not be changed now (the Follower's taunt window).
    fn potion_slot_reserved(&self) -> bool {
        false
    }
}

/// How the engine acts. Each returns whether the call was made.
pub trait ConsumableSends {
    /// The game's own `equipPotion` for this item.
    fn equip_potion(&mut self, item: &BagItem) -> bool;
    /// The game's own use of the potion slot (skill 5).
    fn use_potion_slot(&mut self) -> bool;
    /// A verified game function that uses a bag item.
    fn game_call(&mut self, function: &str, item: &BagItem) -> bool;
    /// A verified message: `command` and fields already rendered from checked integers and the
    /// registry's constants ([`render_bag_use`]).
    fn bag_use(&mut self, command: &str, fields: &[String]) -> bool;
}

/// A clock reading. `ms` is monotonic; `unix_ms` is wall time, which aura start times use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Now {
    pub ms: u64,
    pub unix_ms: f64,
}

// ---- item rules ----------------------------------------------------------------------------

/// Bag categories the engine may use (`sType`). Everything else is refused, quest items and
/// `ServerUse` items among them. The value is the one the existing Equip command and the
/// reference data use; unconfirmed against the live game since 20261126.
pub const USABLE_CATEGORIES: &[&str] = &["Item"];

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Why a bag item may never be used by the engine, or `None` when it may.
pub fn refusal(item: &BagItem) -> Option<String> {
    let cat = squash(&item.category);
    if item.temp {
        return Some("a temporary item".into());
    }
    if cat == "questitem" || cat == "quest" {
        return Some("a quest item".into());
    }
    if cat == "serveruse" {
        return Some("a ServerUse item".into());
    }
    if !USABLE_CATEGORIES.iter().any(|c| squash(c) == cat) {
        return Some(format!("its category \"{}\" is not a usable bag item", plain_name(&item.category)));
    }
    None
}

/// The kind the engine and the bridge must treat an item as: tonic or elixir when the entry,
/// the game's `sLink` or any of its names says so, else the entry's kind. It only ever makes
/// an item stricter (a mislabelled potion is gated, never a tonic let through).
pub fn gated_kind(entry_kind: Option<ConsumableKind>, names: &[&str], link: &str) -> Option<ConsumableKind> {
    if let Some(k) = entry_kind.filter(|k| k.needs_registry()) {
        return Some(k);
    }
    let says = |word: &str| {
        link.trim().eq_ignore_ascii_case(word) || names.iter().any(|n| n.to_ascii_lowercase().contains(word))
    };
    if says("tonic") {
        Some(ConsumableKind::Tonic)
    } else if says("elixir") {
        Some(ConsumableKind::Elixir)
    } else {
        entry_kind
    }
}

/// The bridge's kind check (design 6.3) for `equipPotion` and `equipItem` of one ItemID:
/// refused while the item is a tonic or elixir whose kind is not verified for the loaded build.
pub fn bridge_check_equip(
    item_id: i32,
    name: &str,
    link: &str,
    entries: &[ConsumableEntry],
    registry: &Registry,
    build: &BuildFacts<'_>,
) -> Result<(), String> {
    let entry = entries.iter().find(|e| e.item_id == item_id && item_id > 0);
    let names: Vec<&str> = std::iter::once(name).chain(entry.map(|e| e.name.as_str())).collect();
    match gated_kind(entry.map(|e| e.kind), &names, link) {
        Some(k) if k.needs_registry() => match registry.path_for(k.as_str(), build) {
            Ok(_) => Ok(()),
            Err(why) => Err(format!("{} is a {}: {why}", plain_name(name), k.as_str())),
        },
        _ => Ok(()),
    }
}

/// The ItemID an unbound entry binds to: the one usable bag item whose full name is exactly
/// the entry's name (any case). Never part of a name; `None` when two different ItemIDs carry
/// that name, so the owner picks one.
pub fn bind_exact_name(entry_name: &str, bag: &[BagItem]) -> Option<i32> {
    let want = entry_name.trim();
    if want.is_empty() {
        return None;
    }
    let ids: BTreeSet<i32> = bag
        .iter()
        .filter(|b| b.item_id > 0 && b.name.trim().eq_ignore_ascii_case(want) && refusal(b).is_none())
        .map(|b| b.item_id)
        .collect();
    if ids.len() == 1 { ids.first().copied() } else { None }
}

/// Game text made plain: control characters dropped, spaces trimmed, at most [`NAME_CAP`]
/// characters.
pub fn plain_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().chars().take(NAME_CAP).collect::<String>().trim_end().to_string()
}

// ---- the verified-use registry -------------------------------------------------------------

const REGISTRY_JSON: &str = include_str!("../../assets/verified-actions.json");
const REGISTRY_FORMAT: &str = "beastquest-verified-actions";

/// One field of a verified `bag_use` message: an integer read from the game, or a constant the
/// recorded message carried.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BagField {
    Room,
    ItemId,
    CharItemId,
    Qty,
    Const(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifiedPath {
    /// The game function the game's own bag UI calls to use an item.
    GameCall { function: String },
    /// A message built only from checked integers and the recorded constants.
    BagUse { command: String, fields: Vec<BagField> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryEntry {
    /// `None`: unverified, never used.
    pub path: Option<VerifiedPath>,
    pub observed_build: String,
    pub fixture_sha256: String,
    pub why: String,
}

/// What is known about the loaded game build.
#[derive(Clone, Copy, Debug, Default)]
pub struct BuildFacts<'a> {
    /// The loaded game build (HEALTH supplies it); `None` means unknown, so nothing is verified.
    pub build: Option<&'a str>,
    /// `(kind, build)` pairs this install re-verified by watching the game do it once
    /// (`learned/verified-builds.json`).
    pub reverified: &'a [(String, String)],
    /// Game functions found answering on the loaded build.
    pub answering: &'a [String],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registry {
    kinds: BTreeMap<String, RegistryEntry>,
    /// Entries that were downgraded to unverified while reading, and why.
    pub problems: Vec<String>,
}

#[derive(Deserialize)]
struct RawRegistry {
    format: String,
    version: u32,
    #[serde(default)]
    kinds: BTreeMap<String, RawKind>,
}

#[derive(Deserialize)]
struct RawKind {
    #[serde(default)]
    path: String,
    #[serde(default)]
    function: String,
    #[serde(default)]
    command: String,
    #[serde(default)]
    fields: Vec<String>,
    #[serde(default)]
    observed_build: String,
    #[serde(default)]
    fixture_sha256: String,
    #[serde(default)]
    why: String,
}

fn is_ident(s: &str, extra: &[char], max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || extra.contains(&c))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn parse_field(s: &str) -> Option<BagField> {
    match s {
        "room" => Some(BagField::Room),
        "item_id" => Some(BagField::ItemId),
        "char_item_id" => Some(BagField::CharItemId),
        "qty" => Some(BagField::Qty),
        _ => {
            let v = s.strip_prefix("const:")?;
            let ok = !v.is_empty() && v.len() <= 32 && v.chars().all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c));
            ok.then(|| BagField::Const(v.to_string()))
        }
    }
}

fn read_kind(kind: &str, raw: &RawKind) -> Result<Option<VerifiedPath>, String> {
    let path = match raw.path.as_str() {
        "unverified" => return Ok(None),
        "game_call" => {
            if !is_ident(&raw.function, &['.'], 64) {
                return Err(format!("{kind}: game_call needs a plain function name"));
            }
            VerifiedPath::GameCall { function: raw.function.clone() }
        }
        "bag_use" => {
            if !is_ident(&raw.command, &[], 64) {
                return Err(format!("{kind}: bag_use needs a plain command name"));
            }
            let fields: Option<Vec<BagField>> = raw.fields.iter().map(|f| parse_field(f)).collect();
            let Some(fields) = fields else {
                return Err(format!("{kind}: bag_use has a field that is not room, item_id, char_item_id, qty or a plain const"));
            };
            if !fields.contains(&BagField::ItemId) {
                return Err(format!("{kind}: bag_use has no item_id field"));
            }
            VerifiedPath::BagUse { command: raw.command.clone(), fields }
        }
        other => return Err(format!("{kind}: unknown path \"{}\"", plain_name(other))),
    };
    if raw.observed_build.trim().is_empty() {
        return Err(format!("{kind}: a verified path needs the game build it was observed on"));
    }
    if !is_sha256(&raw.fixture_sha256) {
        return Err(format!("{kind}: a verified path needs its fixture's SHA-256"));
    }
    Ok(Some(path))
}

impl Registry {
    /// The registry shipped with the app. A file that does not read leaves every kind off.
    pub fn shipped() -> Self {
        Self::parse(REGISTRY_JSON).unwrap_or_default()
    }

    /// Reads a registry file. A whole file in the wrong format is an error; one entry that is
    /// incomplete is kept as unverified and listed in [`Registry::problems`].
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: RawRegistry = serde_json::from_str(text).map_err(|e| format!("verified actions: {e}"))?;
        if raw.format != REGISTRY_FORMAT || raw.version != 1 {
            return Err(format!("verified actions: format {} version {} is not {REGISTRY_FORMAT} 1", plain_name(&raw.format), raw.version));
        }
        let mut reg = Self::default();
        for (kind, k) in &raw.kinds {
            let (path, why) = match read_kind(kind, k) {
                Ok(p) => (p, k.why.clone()),
                Err(problem) => {
                    reg.problems.push(problem.clone());
                    (None, problem)
                }
            };
            reg.kinds.insert(
                kind.clone(),
                RegistryEntry {
                    path,
                    observed_build: k.observed_build.trim().to_string(),
                    fixture_sha256: k.fixture_sha256.clone(),
                    why,
                },
            );
        }
        Ok(reg)
    }

    pub fn kinds(&self) -> impl Iterator<Item = (&str, &RegistryEntry)> {
        self.kinds.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn entry(&self, kind: &str) -> Option<&RegistryEntry> {
        self.kinds.get(kind)
    }

    /// The path a kind may be used through on the loaded build, or why it may not.
    ///
    /// On the build it was observed on, a verified path is on. On another build a `game_call`
    /// is on once its function is found answering there, and a `bag_use` once this install saw
    /// the game itself send a matching message on that build. An unknown build turns all off.
    pub fn path_for(&self, kind: &str, build: &BuildFacts<'_>) -> Result<&VerifiedPath, String> {
        let entry = self.kinds.get(kind).ok_or_else(|| "not confirmed for this game version".to_string())?;
        let Some(path) = &entry.path else {
            return Err("not confirmed for this game version".into());
        };
        let Some(now) = build.build.map(str::trim).filter(|b| !b.is_empty()) else {
            return Err("the game version is not known yet".into());
        };
        if now == entry.observed_build {
            return Ok(path);
        }
        let on = match path {
            VerifiedPath::GameCall { function } => build.answering.iter().any(|f| f == function),
            VerifiedPath::BagUse { .. } => build.reverified.iter().any(|(k, b)| k == kind && b == now),
        };
        if on {
            Ok(path)
        } else {
            Err(format!(
                "the game updated to build {}; paused until BeastQuest sees the game do it once",
                plain_name(now)
            ))
        }
    }

    /// The recorded message of a kind whose verified path is a `bag_use`: what the passive
    /// check compares the game's own messages with after a build change.
    pub fn template(&self, kind: &str) -> Option<(&str, &[BagField])> {
        match self.kinds.get(kind)?.path.as_ref()? {
            VerifiedPath::BagUse { command, fields } => Some((command.as_str(), fields.as_slice())),
            VerifiedPath::GameCall { .. } => None,
        }
    }
}

/// The integers a `bag_use` message may carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BagUseIds {
    pub room: i64,
    pub item_id: i64,
    pub char_item_id: i64,
    pub qty: i64,
}

/// The fields of a verified `bag_use` message, or `None` when an id it needs is not a positive
/// number.
pub fn render_bag_use(fields: &[BagField], ids: &BagUseIds) -> Option<Vec<String>> {
    let num = |n: i64| (n > 0).then(|| n.to_string());
    fields
        .iter()
        .map(|f| match f {
            BagField::Room => num(ids.room),
            BagField::ItemId => num(ids.item_id),
            BagField::CharItemId => num(ids.char_item_id),
            BagField::Qty => num(ids.qty),
            BagField::Const(c) => Some(c.clone()),
        })
        .collect()
}

// ---- the passive build check ---------------------------------------------------------------

/// The zone of every extension message BeastQuest sends (`%xt%zm%...`, as in
/// `bot/src/commands/item.rs`). That the game's own item and enhancement messages use the same
/// framing and zone is unconfirmed against the live game (O-1, O-2); a recorded fixture settles
/// it, and this is the one place to correct.
pub const XT_ZONE: &str = "zm";
/// The longest outgoing message the passive check reads.
const PASSIVE_MAX_LEN: usize = 2_048;

/// The message a verified `bag_use` sends: `%xt%zm%<command>%<field>%...%`. The send path
/// sends exactly this, so the passive check compares the game's message with what BeastQuest
/// would send.
pub fn bag_use_message(command: &str, fields: &[String]) -> String {
    let mut text = format!("%xt%{XT_ZONE}%{command}%");
    for f in fields {
        text.push_str(f);
        text.push('%');
    }
    text
}

/// Where an outgoing message seen by the capture came from. Telling the two apart is the
/// capture's job (RF-CONS-WIRE); this module only refuses to count BeastQuest's own sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOrigin {
    /// The game client sent it itself: the player used the item, or enhanced, by hand.
    GameClient,
    /// BeastQuest sent it through its own send path. Never evidence: sending is never used to
    /// test a message.
    BeastQuest,
}

fn whole_number(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.len() <= 12 && digits.chars().all(|c| c.is_ascii_digit())
}

/// Compares one outgoing message with a kind's recorded `bag_use` template (requested-features
/// design 6.4). The command name, the number of fields and every constant field must match.
/// Room, ItemID, CharItemID and quantity are ignored, because they differ per player, room and
/// bag, though each must be a whole number, as BeastQuest would send there. `Err` says what
/// differs.
pub fn compare_with_template(command: &str, fields: &[BagField], raw: &str) -> Result<(), String> {
    if raw.len() > PASSIVE_MAX_LEN {
        return Err("it is too long".into());
    }
    let Some(body) = raw.strip_prefix('%').and_then(|r| r.strip_suffix('%')) else {
        return Err("it is not an extension message".into());
    };
    let parts: Vec<&str> = body.split('%').collect();
    let [xt, zone, cmd, rest @ ..] = parts.as_slice() else {
        return Err("it is not an extension message".into());
    };
    if *xt != "xt" || *zone != XT_ZONE {
        return Err("it is not an extension message".into());
    }
    if *cmd != command {
        return Err(format!("its command is {} where the recorded one is {command}", plain_name(cmd)));
    }
    if rest.len() != fields.len() {
        return Err(format!("it has {} fields where the recorded one has {}", rest.len(), fields.len()));
    }
    for (i, (got, want)) in rest.iter().zip(fields).enumerate() {
        match want {
            BagField::Const(c) if *got != c.as_str() => {
                return Err(format!("field {} is {} where the recorded one is {c}", i + 1, plain_name(got)));
            }
            BagField::Const(_) => {}
            BagField::Room | BagField::ItemId | BagField::CharItemId | BagField::Qty if !whole_number(got) => {
                return Err(format!("field {} is not a number", i + 1));
            }
            BagField::Room | BagField::ItemId | BagField::CharItemId | BagField::Qty => {}
        }
    }
    Ok(())
}

/// What one passive check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassiveOutcome {
    /// Not evidence either way: BeastQuest sent it, the game build is not known, or the kind
    /// has no recorded message to compare with.
    Ignored(String),
    /// The game's own message matched the recorded one: the kind is on for this build on this
    /// install.
    Matched { message: String, changed: bool },
    /// It differed: the kind stays off on this build, and a match recorded earlier for this
    /// build is withdrawn.
    Mismatched { message: String, changed: bool },
}

impl PassiveOutcome {
    /// The store changed and should be saved.
    pub fn changed(&self) -> bool {
        matches!(self, Self::Matched { changed: true, .. } | Self::Mismatched { changed: true, .. })
    }
}

const VERIFIED_FORMAT: &str = "beastquest-verified-builds";
const VERIFIED_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct VerifiedPair {
    kind: String,
    build: String,
}

#[derive(Default, Serialize, Deserialize)]
struct VerifiedFile {
    format: String,
    version: u32,
    #[serde(default)]
    builds: Vec<VerifiedPair>,
}

/// The registry kinds this install re-verified on a game build by watching the game send the
/// recorded message itself (`learned/verified-builds.json` under the app's data folder,
/// design 6.4). [`VerifiedBuilds::pairs`] is what [`BuildFacts::reverified`] reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifiedBuilds {
    pairs: BTreeSet<(String, String)>,
    /// Made by a newer BeastQuest, or not readable: read, never written.
    pub read_only: bool,
}

/// What [`VerifiedBuilds::load`] found.
pub type LoadedVerified = Loaded<VerifiedBuilds>;

/// A kind or build name as it may be stored: plain text, unchanged by [`plain_name`].
fn plain_token(s: &str) -> bool {
    !s.is_empty() && plain_name(s) == s
}

impl VerifiedBuilds {
    pub const FILE: &'static str = "verified-builds.json";

    /// The file under the app's data folder (`privacy::data_dir()`).
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("learned").join(Self::FILE)
    }

    /// Reads the file under the same rules as [`LearnedAuras::load`].
    pub fn load(data_dir: &Path, stamp: &str) -> LoadedVerified {
        let read: LearnedRead<VerifiedFile> =
            read_learned(&Self::path(data_dir), VERIFIED_FORMAT, VERIFIED_VERSION, stamp, "verified game versions");
        let pairs = read
            .value
            .builds
            .into_iter()
            .filter(|p| plain_token(&p.kind) && plain_token(&p.build))
            .map(|p| (p.kind, p.build))
            .collect();
        Loaded { store: Self { pairs, read_only: read.read_only }, note: read.note }
    }

    /// Writes the file atomically.
    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        if self.read_only {
            return Err("verified game versions are read only here".into());
        }
        let builds = self.pairs.iter().map(|(kind, build)| VerifiedPair { kind: kind.clone(), build: build.clone() }).collect();
        let file = VerifiedFile { format: VERIFIED_FORMAT.into(), version: VERIFIED_VERSION, builds };
        let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
        write_learned(&Self::path(data_dir), &text, "verified game versions")
    }

    /// The `(kind, build)` pairs, for [`BuildFacts::reverified`].
    pub fn pairs(&self) -> Vec<(String, String)> {
        self.pairs.iter().cloned().collect()
    }

    pub fn contains(&self, kind: &str, build: &str) -> bool {
        self.pairs.contains(&(kind.to_string(), build.to_string()))
    }

    /// The passive check (design 6.4) of one outgoing message the capture saw and the wiring
    /// tied to `kind` (the player used a tonic or an elixir by hand, or enhanced by hand). Only
    /// a message the game client sent itself counts. A match turns the kind on for `build` on
    /// this install; a mismatch keeps it off and withdraws an earlier match for that build.
    /// Nothing is ever sent to find out.
    pub fn observe(
        &mut self,
        registry: &Registry,
        kind: &str,
        build: Option<&str>,
        origin: SendOrigin,
        raw: &str,
    ) -> PassiveOutcome {
        if origin != SendOrigin::GameClient {
            return PassiveOutcome::Ignored("BeastQuest sent it; only the game's own messages count".into());
        }
        let Some(build) = build.map(str::trim).filter(|b| !b.is_empty()) else {
            return PassiveOutcome::Ignored("the game version is not known yet".into());
        };
        if !plain_token(build) {
            return PassiveOutcome::Ignored("the game version is not plain text".into());
        }
        let Some((command, fields)) = registry.template(kind) else {
            return PassiveOutcome::Ignored(format!("{} has no recorded message to compare with", plain_name(kind)));
        };
        let key = (kind.to_string(), build.to_string());
        match compare_with_template(command, fields, raw) {
            Ok(()) => PassiveOutcome::Matched {
                message: format!("the game's own {kind} message on build {build} matches the recorded one; {kind} is on again"),
                changed: self.pairs.insert(key),
            },
            Err(why) => PassiveOutcome::Mismatched {
                message: format!(
                    "the game's own {kind} message on build {build} differs from the recorded one ({why}); {kind} stays paused"
                ),
                changed: self.pairs.remove(&key),
            },
        }
    }
}

// ---- aura sources --------------------------------------------------------------------------

const SEED_JSON: &str = include_str!("../../assets/consumable-auras-seed.json");
const SEED_FORMAT: &str = "beastquest-consumable-auras-seed";

/// One cited item-to-aura pair of the shipped seed table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SeedPair {
    /// The ItemID when the source gives one; 0 otherwise.
    #[serde(default)]
    pub item_id: i32,
    pub item: String,
    pub aura: String,
    /// Where the fact comes from: `script: <repository> <file>:<line>` or `observed: <note>`.
    pub source: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeedAuras {
    pairs: Vec<SeedPair>,
}

#[derive(Deserialize)]
struct RawSeed {
    format: String,
    version: u32,
    #[serde(default)]
    pairs: Vec<SeedPair>,
}

impl SeedAuras {
    pub fn shipped() -> Self {
        Self::parse(SEED_JSON).unwrap_or_default()
    }

    /// Reads a seed table; a pair without a source is an error.
    pub fn parse(text: &str) -> Result<Self, String> {
        let raw: RawSeed = serde_json::from_str(text).map_err(|e| format!("aura seed: {e}"))?;
        if raw.format != SEED_FORMAT || raw.version != 1 {
            return Err(format!("aura seed: format {} version {} is not {SEED_FORMAT} 1", plain_name(&raw.format), raw.version));
        }
        for p in &raw.pairs {
            if p.item.trim().is_empty() || p.aura.trim().is_empty() {
                return Err("aura seed: a pair has no item or no aura".into());
            }
            if !(p.source.starts_with("script: ") || p.source.starts_with("observed: ")) || p.source.len() < 12 {
                return Err(format!("aura seed: the pair for {} cites no source", plain_name(&p.item)));
            }
        }
        Ok(Self { pairs: raw.pairs })
    }

    pub fn pairs(&self) -> &[SeedPair] {
        &self.pairs
    }

    /// The aura of an item: by ItemID when the pair has one, else by the full name, any case.
    pub fn aura_for(&self, item_id: i32, item_name: &str) -> Option<&str> {
        let name = item_name.trim();
        self.pairs
            .iter()
            .find(|p| {
                if p.item_id > 0 {
                    p.item_id == item_id
                } else {
                    !name.is_empty() && p.item.trim().eq_ignore_ascii_case(name)
                }
            })
            .map(|p| p.aura.as_str())
    }
}

// ---- learned files -------------------------------------------------------------------------

/// Copies of one unreadable learned file kept under one stamp before giving up.
const BAD_COPIES: u32 = 20;
/// A learned file larger than this is not read (it is treated as unreadable and left alone).
const LEARNED_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// What a learned file held, and how it may be used.
#[derive(Debug, Default)]
pub struct Loaded<S> {
    pub store: S,
    /// Set when the file did not read as it is: what was done about it.
    pub note: Option<String>,
}

struct LearnedRead<T> {
    value: T,
    read_only: bool,
    note: Option<String>,
}

/// Reads one learned file under the rules of requested-features design 4.3. Missing is empty
/// and writable. A file that is there but cannot be read (permissions, a folder in its place,
/// too large) is left as it is and never written. A newer version is read as far as it goes
/// and never written, whatever its shape. Anything else that does not read (bad bytes, bad
/// JSON, another format, an older or missing version, a v1 file of the wrong shape) is first
/// copied beside it ([`keep_bad_copy`]); only once that copy exists may the file be replaced.
fn read_learned<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
    format: &str,
    version: u32,
    stamp: &str,
    what: &str,
) -> LearnedRead<T> {
    let unreadable = |why: String| LearnedRead {
        value: T::default(),
        read_only: true,
        note: Some(format!("{what} could not be read ({why}); the file is left as it is and not written")),
    };
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LearnedRead { value: T::default(), read_only: false, note: None };
        }
        Err(e) => return unreadable(e.kind().to_string()),
        Ok(m) if !m.is_file() => return unreadable("it is not a file".into()),
        Ok(m) if m.len() > LEARNED_MAX_BYTES => return unreadable("it is too large".into()),
        Ok(_) => {}
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return unreadable(e.kind().to_string()),
    };
    let why = match serde_json::from_slice::<serde_json::Value>(&bytes) {
        Err(e) => e.to_string(),
        Ok(v) => {
            let file_format = v.get("format").and_then(serde_json::Value::as_str).unwrap_or("");
            let file_version = v.get("version").and_then(serde_json::Value::as_u64);
            match file_version {
                Some(n) if file_format == format && n == u64::from(version) => match serde_json::from_value::<T>(v) {
                    Ok(value) => return LearnedRead { value, read_only: false, note: None },
                    Err(e) => e.to_string(),
                },
                Some(n) if file_format == format && n > u64::from(version) => {
                    return LearnedRead {
                        value: serde_json::from_value::<T>(v).unwrap_or_default(),
                        read_only: true,
                        note: Some(format!("{what} were saved by a newer BeastQuest; they are read and not changed")),
                    };
                }
                _ => format!(
                    "format {} version {}",
                    plain_name(file_format),
                    file_version.map_or_else(|| "none".to_string(), |n| n.to_string())
                ),
            }
        }
    };
    match keep_bad_copy(path, &bytes, stamp) {
        Some(copy) => LearnedRead {
            value: T::default(),
            read_only: false,
            note: Some(format!("{what} did not read ({why}); kept a copy as {copy}")),
        },
        None => LearnedRead {
            value: T::default(),
            read_only: true,
            note: Some(format!("{what} did not read ({why}) and could not be copied; the file is left as it is")),
        },
    }
}

/// Copies a learned file that did not read to `<name>.bad-<stamp>.json` beside it, or to
/// `<name>.bad-<stamp>-<n>.json` when that name already holds a different file. It never
/// writes over a file. Returns the copy's file name, or `None` when no copy was made.
fn keep_bad_copy(path: &Path, bytes: &[u8], stamp: &str) -> Option<String> {
    use std::io::Write;
    let stem = path.file_stem()?.to_str()?;
    let safe: String = stamp.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(32).collect();
    for n in 1..=BAD_COPIES {
        let name = if n == 1 { format!("{stem}.bad-{safe}.json") } else { format!("{stem}.bad-{safe}-{n}.json") };
        let bad = path.with_file_name(&name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&bad) {
            Ok(mut f) => return f.write_all(bytes).and_then(|()| f.sync_all()).is_ok().then_some(name),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if std::fs::read(&bad).is_ok_and(|kept| kept == bytes) {
                    return Some(name);
                }
            }
            Err(_) => return None,
        }
    }
    None
}

/// Writes a learned file atomically: a temporary file in the same folder, flushed, then renamed.
fn write_learned(path: &Path, text: &str, what: &str) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or_else(|| format!("no folder for {what}"))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("could not make the folder for {what}: {e}"))?;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| format!("no file name for {what}"))?;
    let tmp = dir.join(format!(".{name}.tmp"));
    let written = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, path));
    written.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not save {what}: {e}")
    })
}

const LEARNED_FORMAT: &str = "beastquest-learned-consumable-auras";
const LEARNED_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LearnedAura {
    pub aura: String,
    /// The aura's `potionType`, when the game sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub potion_type: Option<String>,
    #[serde(default)]
    pub learned_unix_ms: f64,
}

#[derive(Default, Serialize, Deserialize)]
struct LearnedFile {
    format: String,
    version: u32,
    #[serde(default)]
    items: BTreeMap<i32, LearnedAura>,
}

/// Item-to-aura pairs this install saw after confirmed uses (`learned/consumable-auras.json`
/// under the app's data folder).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LearnedAuras {
    items: BTreeMap<i32, LearnedAura>,
    /// Made by a newer BeastQuest: read, never written.
    pub read_only: bool,
}

/// What [`LearnedAuras::load`] found.
pub type LoadedLearned = Loaded<LearnedAuras>;

impl LearnedAuras {
    pub const FILE: &'static str = "consumable-auras.json";

    /// The file under the app's data folder (`privacy::data_dir()`).
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("learned").join(Self::FILE)
    }

    /// Reads the file under the rules of [`read_learned`]: missing is empty; unreadable or newer
    /// is read only; a file that does not read is copied as `consumable-auras.bad-<stamp>.json`
    /// before it can ever be replaced.
    pub fn load(data_dir: &Path, stamp: &str) -> LoadedLearned {
        let read: LearnedRead<LearnedFile> =
            read_learned(&Self::path(data_dir), LEARNED_FORMAT, LEARNED_VERSION, stamp, "learned auras");
        Loaded { store: Self { items: clean_learned(read.value.items), read_only: read.read_only }, note: read.note }
    }

    /// Writes the file atomically (temporary file in the same folder, flushed, then renamed).
    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        if self.read_only {
            return Err("learned auras are read only here".into());
        }
        let file = LearnedFile { format: LEARNED_FORMAT.into(), version: LEARNED_VERSION, items: self.items.clone() };
        let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
        write_learned(&Self::path(data_dir), &text, "learned auras")
    }

    pub fn get(&self, item_id: i32) -> Option<&LearnedAura> {
        self.items.get(&item_id)
    }

    /// Drops the pair of an item. Returns whether there was one.
    pub fn remove(&mut self, item_id: i32) -> bool {
        self.items.remove(&item_id).is_some()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Records the aura seen after a confirmed use. Returns whether anything changed.
    pub fn insert(&mut self, item_id: i32, aura: &str, potion_type: Option<&str>, unix_ms: f64) -> bool {
        let aura = plain_name(aura);
        if item_id <= 0 || aura.is_empty() || self.get(item_id).is_some_and(|l| l.aura == aura) {
            return false;
        }
        self.items.insert(
            item_id,
            LearnedAura { aura, potion_type: potion_type.map(plain_name).filter(|p| !p.is_empty()), learned_unix_ms: unix_ms },
        );
        true
    }
}

fn clean_learned(items: BTreeMap<i32, LearnedAura>) -> BTreeMap<i32, LearnedAura> {
    items
        .into_iter()
        .filter(|(id, l)| *id > 0 && !plain_name(&l.aura).is_empty())
        .map(|(id, mut l)| {
            l.aura = plain_name(&l.aura);
            (id, l)
        })
        .collect()
}

// ---- the engine ----------------------------------------------------------------------------

/// Everything one tick needs besides the game state.
pub struct TickInput<'a> {
    pub now: Now,
    /// The "Use potions and buffs" switch.
    pub on: bool,
    /// The class's entries ([`entries_for_class`]).
    pub entries: &'a [ConsumableEntry],
    pub registry: &'a Registry,
    pub build: BuildFacts<'a>,
}

/// What a tick sent, if anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    Equip { item_id: i32 },
    UseSlot { item_id: i32 },
    GameCall { item_id: i32, function: String },
    BagUse { item_id: i32, command: String },
}

/// One use, as the log and the window show it.
#[derive(Clone, Debug, PartialEq)]
pub struct UseLine {
    pub at_ms: u64,
    pub item_id: i32,
    /// Plain and capped.
    pub name: String,
    pub kind: ConsumableKind,
    pub reason: String,
    /// The count left after this use (the count read just before it, less one).
    pub left: i32,
}

impl UseLine {
    pub fn text(&self) -> String {
        format!("Used {} ({}), {} left", self.name, self.reason, self.left)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConsumableEvent {
    Used(UseLine),
    /// The item is down to its reserve (once until its count rises again).
    Low { item_id: i32, name: String, left: i32, reserve: u32 },
    /// One attempt failed.
    Failed { item_id: i32, name: String, why: String },
    /// Two attempts failed: the entry is off for this session.
    OffForSession { item_id: i32, name: String, message: String },
    /// No aura is known for the item, so a timer decides (once per item per session).
    TimerFallback { item_id: i32, name: String, timer_secs: u32, message: String },
    /// The aura an item gives was seen after confirmed uses.
    Learned { item_id: i32, name: String, aura: String },
    /// A learned aura did not show after a confirmed use, so the pair was dropped.
    Forgot { item_id: i32, name: String, aura: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TickReport {
    pub sent: Option<Sent>,
    pub events: Vec<ConsumableEvent>,
    /// The learned auras changed: save them ([`ConsumableEngine::learned`]).
    pub learned_changed: bool,
}

/// What the window shows for one entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryStatus {
    Off,
    Ready,
    WaitingForItem,
    NotConfirmed(String),
    ReserveReached,
    CountUnreadable,
    Refused(String),
    OffAfterFailures,
}

impl EntryStatus {
    pub fn text(&self) -> String {
        match self {
            Self::Off => "off".into(),
            Self::Ready => "ready".into(),
            Self::WaitingForItem => "waiting for this item".into(),
            Self::NotConfirmed(why) => why.clone(),
            Self::ReserveReached => "reserve reached".into(),
            Self::CountUnreadable => "count cannot be read".into(),
            Self::Refused(why) => format!("not usable: {why}"),
            Self::OffAfterFailures => "off after two failed uses".into(),
        }
    }
}

/// Where the aura expected for an item came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuraSource {
    /// Typed by the owner on the entry.
    Owner,
    /// Learned by this install.
    Learned,
    /// The shipped table of cited pairs.
    Seed,
}

#[derive(Clone, Debug)]
struct Pending {
    sent_ms: u64,
    name: String,
    count_before: Option<i32>,
    /// The aura expected to appear (entry, learned or seed), if any.
    aura: Option<(String, AuraSource)>,
    /// Its start time before the use, when it was on.
    aura_ts_before: Option<f64>,
    /// Every aura on before the use: its key ([`aura_key`]) and start time.
    before: BTreeMap<String, f64>,
    count_dropped: bool,
    /// Auras that came on, or started again, inside the window: key to plain name.
    appeared: BTreeMap<String, String>,
    /// Another item's use was waiting for confirmation at some point in this window, so an
    /// aura that came on may be that item's: the window teaches nothing about this item.
    overlapped: bool,
}

#[derive(Clone, Debug, Default)]
struct ItemRun {
    /// Last use or equip sent for this item.
    last_attempt_ms: Option<u64>,
    /// Last use confirmed (its send time): the timer runs from here.
    last_confirmed_ms: Option<u64>,
    failures: u8,
    off: bool,
    pending: Option<Pending>,
    /// The expected aura did not show after a confirmed use: a timer decides this session.
    timer_only: bool,
    timer_noted: bool,
    low_noted: bool,
    /// The one new aura the last confirmed use showed (key, plain name) and how many confirmed
    /// uses in a row showed it; learned at [`LEARN_AFTER_USES`].
    candidate: Option<(String, String, u8)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    KeepScroll,
    Potion,
    Scroll,
    Tonic,
    Elixir,
}

fn group_of(e: &ConsumableEntry) -> Group {
    match e.kind {
        _ if e.is_keep_scroll() => Group::KeepScroll,
        ConsumableKind::Potion => Group::Potion,
        ConsumableKind::Scroll => Group::Scroll,
        ConsumableKind::Tonic => Group::Tonic,
        ConsumableKind::Elixir => Group::Elixir,
    }
}

enum Due {
    Missing,
    Ending(f64),
    Timer(u32),
}

fn gap_over(since: Option<u64>, now: u64, gap: u64) -> bool {
    since.is_none_or(|t| now.saturating_sub(t) >= gap)
}

fn aura_named<'a>(auras: &'a [AuraSnap], name: &str) -> Option<&'a AuraSnap> {
    auras.iter().find(|a| a.name.trim().eq_ignore_ascii_case(name.trim()))
}

/// How an aura is compared across reads: its plain name in lower case.
fn aura_key(name: &str) -> String {
    plain_name(name).to_lowercase()
}

/// Every aura on now, by key, with its start time.
fn aura_starts(auras: &[AuraSnap]) -> BTreeMap<String, f64> {
    auras.iter().map(|a| (aura_key(&a.name), a.ts)).filter(|(k, _)| !k.is_empty()).collect()
}

/// The auras in `now` that were not on in `before`, or that started again since (a later start
/// time): key to plain name.
fn came_on(before: &BTreeMap<String, f64>, now: &[AuraSnap]) -> BTreeMap<String, String> {
    now.iter()
        .filter_map(|a| {
            let key = aura_key(&a.name);
            let fresh = !key.is_empty() && before.get(&key).is_none_or(|was| a.ts > *was);
            fresh.then(|| (key, plain_name(&a.name)))
        })
        .collect()
}

/// Seconds the aura has left: `None` when it does not run out, or its length or start is unknown.
fn secs_left(a: &AuraSnap, unix_ms: f64) -> Option<f64> {
    (a.dur > 0.0 && a.ts > 0.0).then(|| a.dur - (unix_ms - a.ts) / 1000.0)
}

/// The per-tab consumables engine. Keep one per tab for the whole session: what it remembers
/// (last uses, failures, entries switched off) is keyed by ItemID, so it carries across class
/// changes and deaths.
#[derive(Debug, Default)]
pub struct ConsumableEngine {
    learned: LearnedAuras,
    seed: SeedAuras,
    items: HashMap<i32, ItemRun>,
    last_use_ms: Option<u64>,
    last_send_ms: Option<u64>,
    /// The potion slot is being changed for a use of this item, since then.
    claim: Option<(i32, u64)>,
    /// An equip was sent for this item and has not reached the slot yet.
    equip_wait: Option<(i32, u64)>,
    dead: bool,
    respawned_ms: Option<u64>,
    session_uses: u64,
    recent: VecDeque<UseLine>,
    /// The player's auras at the last tick: key to start time.
    last_auras: Option<BTreeMap<String, f64>>,
    /// Auras seen coming on (or starting again) while no use was waiting for confirmation: they
    /// come from something else (a monster, the class), so they are never learned for an item.
    background: BTreeSet<String>,
    /// [`BACKGROUND_CAP`] was reached: nothing more is learned this session.
    learning_closed: bool,
}

impl ConsumableEngine {
    pub fn new(learned: LearnedAuras, seed: SeedAuras) -> Self {
        Self { learned, seed, ..Self::default() }
    }

    pub fn learned(&self) -> &LearnedAuras {
        &self.learned
    }

    /// Uses sent this session.
    pub fn session_uses(&self) -> u64 {
        self.session_uses
    }

    /// The last [`RECENT_LINES`] uses, oldest first.
    pub fn recent(&self) -> impl Iterator<Item = &UseLine> {
        self.recent.iter()
    }

    /// The aura that tells whether an entry's buff is on, and where that pair comes from, or
    /// `None` when a timer decides.
    fn aura_for(&self, e: &ConsumableEntry, item: &BagItem) -> Option<(String, AuraSource)> {
        if e.refresh == Refresh::Timer || self.items.get(&item.item_id).is_some_and(|r| r.timer_only) {
            return None;
        }
        let owner = e.aura.as_deref().map(plain_name).filter(|a| !a.is_empty());
        owner
            .map(|a| (a, AuraSource::Owner))
            .or_else(|| self.learned.get(item.item_id).map(|l| (l.aura.clone(), AuraSource::Learned)))
            .or_else(|| self.seed.aura_for(item.item_id, &item.name).map(|a| (plain_name(a), AuraSource::Seed)))
    }

    /// Remembers every aura that comes on, or starts again, while no use of any item is waiting
    /// for confirmation: such an aura is not caused by an item, so it is never learned for one.
    fn watch_background(&mut self, auras: &[AuraSnap]) {
        if let Some(prev) = &self.last_auras
            && !self.items.values().any(|r| r.pending.is_some())
        {
            for key in came_on(prev, auras).into_keys() {
                if self.background.contains(&key) {
                    continue;
                }
                if self.background.len() >= BACKGROUND_CAP {
                    self.learning_closed = true;
                    break;
                }
                self.background.insert(key);
            }
        }
        self.last_auras = Some(aura_starts(auras));
    }

    /// The window's status line for one entry.
    pub fn status(&self, e: &ConsumableEntry, input: &TickInput<'_>, view: &dyn ConsumableView) -> EntryStatus {
        if !e.on || !input.on {
            return EntryStatus::Off;
        }
        if self.items.get(&e.item_id).is_some_and(|r| r.off) {
            return EntryStatus::OffAfterFailures;
        }
        if e.item_id <= 0 {
            return EntryStatus::WaitingForItem;
        }
        let item = match view.bag_item(e.item_id) {
            BagRead::Held(i) => i,
            BagRead::NotHeld => return EntryStatus::WaitingForItem,
            BagRead::Unreadable => return EntryStatus::CountUnreadable,
        };
        if let Some(why) = refusal(&item) {
            return EntryStatus::Refused(why);
        }
        let kind = gated_kind(Some(e.kind), &[&item.name, &e.name], &item.link).unwrap_or(e.kind);
        if kind.needs_registry()
            && let Err(why) = input.registry.path_for(kind.as_str(), &input.build)
        {
            return EntryStatus::NotConfirmed(why);
        }
        match item.qty {
            None => EntryStatus::CountUnreadable,
            Some(q) if i64::from(q) <= i64::from(e.reserve) => EntryStatus::ReserveReached,
            Some(_) => EntryStatus::Ready,
        }
    }

    /// One step: confirm earlier uses, then at most one send.
    pub fn tick(&mut self, input: &TickInput<'_>, view: &dyn ConsumableView, sends: &mut dyn ConsumableSends) -> TickReport {
        let now = input.now;
        let mut report = TickReport::default();
        let auras = view.self_auras();
        self.watch_background(&auras);
        self.confirm(now, &auras, view, &mut report);
        self.watch_equip(now, view, &mut report);

        if !input.on || !view.logged_in() || view.map_loading() {
            self.claim = None;
            return report;
        }
        if !view.alive() {
            self.dead = true;
            self.claim = None;
            return report;
        }
        if self.dead {
            self.dead = false;
            self.respawned_ms = Some(now.ms);
        }
        if !gap_over(self.respawned_ms, now.ms, RESPAWN_WAIT_MS) {
            return report;
        }
        if let Some((_, since)) = self.claim
            && now.ms.saturating_sub(since) >= CLAIM_MS
        {
            self.claim = None;
        }

        let active = self.active_entries(input, view, &mut report);
        if let Some((claimed, _)) = self.claim
            && !active.iter().any(|(e, _)| e.item_id == claimed)
        {
            self.claim = None;
        }
        if !gap_over(self.last_send_ms, now.ms, SEND_GAP_MS) {
            return report;
        }
        for (e, item) in active {
            if let Some(sent) = self.step(e, &item, input, view, sends, &mut report) {
                self.last_send_ms = Some(now.ms);
                report.sent = Some(sent);
                break;
            }
        }
        report
    }

    /// Per group, the first entry in list order that could be used at all: on, bound, held,
    /// usable, allowed on this game build (a tonic or elixir, by its entry or its name, needs a
    /// verified path), with a readable count above its reserve. Later entries of a group are
    /// fallbacks: an entry that cannot be used at all never holds its group.
    fn active_entries<'e>(
        &mut self,
        input: &TickInput<'e>,
        view: &dyn ConsumableView,
        report: &mut TickReport,
    ) -> Vec<(&'e ConsumableEntry, BagItem)> {
        let mut by_group: BTreeMap<Group, (&'e ConsumableEntry, BagItem)> = BTreeMap::new();
        for e in input.entries {
            let group = group_of(e);
            if by_group.contains_key(&group) || !e.on || e.item_id <= 0 {
                continue;
            }
            if self.items.get(&e.item_id).is_some_and(|r| r.off) {
                continue;
            }
            let BagRead::Held(item) = view.bag_item(e.item_id) else { continue };
            if item.item_id != e.item_id || refusal(&item).is_some() {
                continue;
            }
            let kind = gated_kind(Some(e.kind), &[&item.name, &e.name], &item.link).unwrap_or(e.kind);
            if kind.needs_registry() && input.registry.path_for(kind.as_str(), &input.build).is_err() {
                continue;
            }
            let Some(qty) = item.qty else { continue };
            let run = self.items.entry(e.item_id).or_default();
            if i64::from(qty) <= i64::from(e.reserve) {
                if !run.low_noted {
                    run.low_noted = true;
                    report.events.push(ConsumableEvent::Low {
                        item_id: e.item_id,
                        name: plain_name(&item.name),
                        left: qty,
                        reserve: e.reserve,
                    });
                }
                continue;
            }
            run.low_noted = false;
            by_group.insert(group, (e, item));
        }
        by_group.into_values().collect()
    }

    /// One entry's turn: `Some` when a call reached the game.
    fn step(
        &mut self,
        e: &ConsumableEntry,
        item: &BagItem,
        input: &TickInput<'_>,
        view: &dyn ConsumableView,
        sends: &mut dyn ConsumableSends,
        report: &mut TickReport,
    ) -> Option<Sent> {
        let now = input.now;
        let kind = gated_kind(Some(e.kind), &[&item.name, &e.name], &item.link).unwrap_or(e.kind);
        if group_of(e) == Group::KeepScroll {
            // Equip only; a gated item is never put in the slot.
            return if kind.needs_registry() { None } else { self.keep_in_slot(item, now, view, sends) };
        }
        if kind.needs_registry() {
            // Never through the potion slot, and only through a path verified for this build.
            let path = input.registry.path_for(kind.as_str(), &input.build).ok()?.clone();
            let reason = self.wanted(e, item, now, view, report)?;
            if !gap_over(self.last_use_ms, now.ms, ACTION_GAP_MS) {
                return None;
            }
            let (made, sent) = match &path {
                VerifiedPath::GameCall { function } => (
                    sends.game_call(function, item),
                    Sent::GameCall { item_id: item.item_id, function: function.clone() },
                ),
                VerifiedPath::BagUse { command, fields } => {
                    let ids = BagUseIds {
                        room: view.room_id().unwrap_or(0),
                        item_id: i64::from(item.item_id),
                        char_item_id: i64::from(item.char_item_id),
                        qty: 1,
                    };
                    let rendered = render_bag_use(fields, &ids)?;
                    (sends.bag_use(command, &rendered), Sent::BagUse { item_id: item.item_id, command: command.clone() })
                }
            };
            return self.after_use(e, item, kind, reason, made, now, view, report).then_some(sent);
        }

        let reason = self.wanted(e, item, now, view, report)?;
        match view.potion_slot() {
            SlotRead::Holds(id) if id == item.item_id => {
                if !view.potion_slot_ready() || !gap_over(self.last_use_ms, now.ms, ACTION_GAP_MS) {
                    return None;
                }
                let made = sends.use_potion_slot();
                if made {
                    self.claim = None;
                }
                self.after_use(e, item, kind, reason, made, now, view, report)
                    .then_some(Sent::UseSlot { item_id: item.item_id })
            }
            SlotRead::Unreadable => None,
            SlotRead::Holds(_) | SlotRead::Empty => {
                if view.potion_slot_reserved() || view.equip_locked() || view.potion_lockdown() || self.equip_wait.is_some() {
                    return None;
                }
                if self.claim.is_some_and(|(id, _)| id != item.item_id) {
                    return None;
                }
                let made = sends.equip_potion(item);
                self.items.entry(item.item_id).or_default().last_attempt_ms = Some(now.ms);
                if !made {
                    return None;
                }
                self.claim = Some((item.item_id, now.ms));
                self.equip_wait = Some((item.item_id, now.ms));
                Some(Sent::Equip { item_id: item.item_id })
            }
        }
    }

    /// Whether an entry should be used now, and why (its log reason): its trigger holds, its
    /// buff needs using (aura gone or ending, or its timer ran out), it was not tried in the
    /// last [`SAME_ITEM_GAP_MS`] and no earlier use of it is waiting for confirmation.
    fn wanted(
        &mut self,
        e: &ConsumableEntry,
        item: &BagItem,
        now: Now,
        view: &dyn ConsumableView,
        report: &mut TickReport,
    ) -> Option<String> {
        let mut parts = Vec::new();
        match e.when {
            When::Always => {}
            When::InCombat => {
                if !view.in_combat() {
                    return None;
                }
                parts.push("in combat".to_string());
            }
            When::Boss => {
                let min = e.boss_min_hp.unwrap_or(DEFAULT_BOSS_MIN_HP);
                let max = view.target_max_hp()?;
                if !view.in_combat() || max < min {
                    return None;
                }
                parts.push(format!("boss with {max} max HP"));
            }
        }
        if let Some(limit) = e.hp_below_pct {
            let hp = view.hp_pct()?;
            if hp > limit {
                return None;
            }
            parts.push(format!("HP {hp:.0}% at or below {limit:.0}%"));
        }
        let run = self.items.get(&item.item_id).cloned().unwrap_or_default();
        if run.pending.is_some() {
            return None;
        }
        let claimed = self.claim.is_some_and(|(id, _)| id == item.item_id);
        if !claimed && !gap_over(run.last_attempt_ms, now.ms, SAME_ITEM_GAP_MS) {
            return None;
        }
        let due = match self.aura_for(e, item) {
            Some((aura, _)) => {
                let auras = view.self_auras();
                match aura_named(&auras, &aura) {
                    None => Due::Missing,
                    Some(a) => match secs_left(a, now.unix_ms) {
                        Some(left) if left <= f64::from(e.refresh_secs_left) => Due::Ending(left.max(0.0)),
                        _ => return None,
                    },
                }
            }
            None => {
                let secs = e.timer_secs();
                if !gap_over(run.last_confirmed_ms, now.ms, u64::from(secs) * 1000) {
                    return None;
                }
                let r = self.items.entry(item.item_id).or_default();
                if !r.timer_noted {
                    r.timer_noted = true;
                    let name = plain_name(&item.name);
                    let message = if run.timer_only {
                        format!("the aura for {name} did not show after a use, using a {secs} s timer")
                    } else {
                        format!("no aura known for {name}, using a {secs} s timer")
                    };
                    report.events.push(ConsumableEvent::TimerFallback { item_id: item.item_id, name, timer_secs: secs, message });
                }
                Due::Timer(secs)
            }
        };
        parts.push(match due {
            Due::Missing => "buff missing".into(),
            Due::Ending(left) => format!("buff has {left:.0} s left"),
            Due::Timer(secs) => format!("{secs} s timer"),
        });
        Some(parts.join(", "))
    }

    /// Puts a keep-in-slot scroll back in the potion slot when it is not there and no use of
    /// another item is changing the slot. Like every equip it waits for the equip lock and the
    /// potion lockdown (PO10).
    fn keep_in_slot(&mut self, item: &BagItem, now: Now, view: &dyn ConsumableView, sends: &mut dyn ConsumableSends) -> Option<Sent> {
        match view.potion_slot() {
            SlotRead::Holds(id) if id == item.item_id => return None,
            SlotRead::Unreadable => return None,
            SlotRead::Holds(_) | SlotRead::Empty => {}
        }
        if self.claim.is_some() || self.equip_wait.is_some() || view.equip_locked() || view.potion_lockdown() {
            return None;
        }
        let run = self.items.entry(item.item_id).or_default();
        if !gap_over(run.last_attempt_ms, now.ms, SEND_GAP_MS) {
            return None;
        }
        run.last_attempt_ms = Some(now.ms);
        if !sends.equip_potion(item) {
            return None;
        }
        self.equip_wait = Some((item.item_id, now.ms));
        Some(Sent::Equip { item_id: item.item_id })
    }

    /// Records a use that was sent (one log line, the session counter, the confirmation it
    /// waits for). Returns `made`; a call that did not reach the game is only retried later.
    #[allow(clippy::too_many_arguments)]
    fn after_use(
        &mut self,
        e: &ConsumableEntry,
        item: &BagItem,
        kind: ConsumableKind,
        reason: String,
        made: bool,
        now: Now,
        view: &dyn ConsumableView,
        report: &mut TickReport,
    ) -> bool {
        self.items.entry(item.item_id).or_default().last_attempt_ms = Some(now.ms);
        if !made {
            return false;
        }
        self.last_use_ms = Some(now.ms);
        let name = plain_name(&item.name);
        let aura = self.aura_for(e, item);
        let auras = view.self_auras();
        let mut overlapped = false;
        for other in self.items.values_mut().filter_map(|r| r.pending.as_mut()) {
            other.overlapped = true;
            overlapped = true;
        }
        let pending = Pending {
            sent_ms: now.ms,
            name: name.clone(),
            count_before: item.qty,
            aura_ts_before: aura.as_ref().and_then(|(a, _)| aura_named(&auras, a)).map(|a| a.ts),
            aura,
            before: aura_starts(&auras),
            count_dropped: false,
            appeared: BTreeMap::new(),
            overlapped,
        };
        self.items.entry(item.item_id).or_default().pending = Some(pending);
        let line = UseLine {
            at_ms: now.ms,
            item_id: item.item_id,
            name,
            kind,
            reason,
            left: item.qty.unwrap_or(0).saturating_sub(1),
        };
        self.session_uses += 1;
        self.recent.push_back(line.clone());
        while self.recent.len() > RECENT_LINES {
            self.recent.pop_front();
        }
        report.events.push(ConsumableEvent::Used(line));
        true
    }

    /// One failed attempt; the second switches the entry off for the session.
    fn fail(&mut self, item_id: i32, name: &str, why: &str, report: &mut TickReport) {
        let name = plain_name(name);
        let run = self.items.entry(item_id).or_default();
        run.pending = None;
        run.failures = run.failures.saturating_add(1);
        report.events.push(ConsumableEvent::Failed { item_id, name: name.clone(), why: why.to_string() });
        if run.failures >= FAILURES_TO_STOP && !run.off {
            run.off = true;
            let message = format!("{name} failed twice; it is off for this session");
            report.events.push(ConsumableEvent::OffForSession { item_id, name, message });
        }
        if self.claim.is_some_and(|(id, _)| id == item_id) {
            self.claim = None;
        }
    }

    /// An equip that has not reached the slot within [`EQUIP_LAND_MS`] counts as failed.
    fn watch_equip(&mut self, now: Now, view: &dyn ConsumableView, report: &mut TickReport) {
        let Some((id, since)) = self.equip_wait else { return };
        if view.potion_slot() == SlotRead::Holds(id) {
            self.equip_wait = None;
        } else if now.ms.saturating_sub(since) >= EQUIP_LAND_MS {
            self.equip_wait = None;
            let name = match view.bag_item(id) {
                BagRead::Held(i) => i.name,
                _ => format!("item {id}"),
            };
            self.fail(id, &name, "it did not reach the potion slot", report);
        }
    }

    /// Resolves pending uses. The expected aura, newly on or restarted, confirms at once. A
    /// lower count confirms at the end of [`CONFIRM_WINDOW_MS`]; neither within the window is a
    /// failure. After a use confirmed by its count alone:
    /// - an expected aura that never showed means a timer decides for the rest of the session,
    ///   and when that aura was learned by this install, the pair is dropped;
    /// - an aura is learned for the item only when exactly one aura came on (or started again)
    ///   in the window, it is not one seen coming on by itself this session, and the same one
    ///   did so after [`LEARN_AFTER_USES`] confirmed uses in a row. One coincidence (a monster's
    ///   debuff, a class proc) is never enough. A window shared with another item's use teaches
    ///   nothing (the aura may be that item's) and leaves the count where it was.
    fn confirm(&mut self, now: Now, auras: &[AuraSnap], view: &dyn ConsumableView, report: &mut TickReport) {
        let waiting: Vec<i32> = self.items.iter().filter(|(_, r)| r.pending.is_some()).map(|(id, _)| *id).collect();
        for id in waiting {
            let count_now = match view.bag_item(id) {
                BagRead::Held(i) => i.qty,
                BagRead::NotHeld => Some(0),
                BagRead::Unreadable => None,
            };
            let Some(run) = self.items.get_mut(&id) else { continue };
            let Some(mut p) = run.pending.take() else { continue };
            if let (Some(before), Some(after)) = (p.count_before, count_now)
                && after < before
            {
                p.count_dropped = true;
            }
            p.appeared.extend(came_on(&p.before, auras));
            let aura_seen =
                p.aura.as_ref().and_then(|(name, _)| aura_named(auras, name)).is_some_and(|a| match p.aura_ts_before {
                    None => true,
                    Some(before) => a.ts > before,
                });
            let window_over = now.ms.saturating_sub(p.sent_ms) >= CONFIRM_WINDOW_MS;
            if aura_seen {
                run.last_confirmed_ms = Some(p.sent_ms);
                run.candidate = None;
            } else if window_over && p.count_dropped {
                run.last_confirmed_ms = Some(p.sent_ms);
                let mut forget = None;
                if let Some((aura, source)) = &p.aura {
                    run.timer_only = true;
                    run.timer_noted = false;
                    if *source == AuraSource::Learned {
                        forget = Some(aura.clone());
                    }
                }
                let mut fresh = p.appeared.iter().filter(|(key, _)| !self.background.contains(*key));
                let learn = match (fresh.next(), fresh.next()) {
                    // Another item's use shared the window: no evidence either way.
                    _ if p.overlapped => None,
                    (Some((key, shown)), None) if !self.learning_closed => {
                        let seen = match &run.candidate {
                            Some((k, _, n)) if k == key => n.saturating_add(1),
                            _ => 1,
                        };
                        if seen >= LEARN_AFTER_USES {
                            run.candidate = None;
                            Some(shown.clone())
                        } else {
                            run.candidate = Some((key.clone(), shown.clone(), seen));
                            None
                        }
                    }
                    _ => {
                        run.candidate = None;
                        None
                    }
                };
                if let Some(aura) = forget
                    && self.learned.remove(id)
                {
                    report.learned_changed = true;
                    report.events.push(ConsumableEvent::Forgot { item_id: id, name: p.name.clone(), aura });
                }
                if let Some(aura) = learn {
                    run.timer_only = false;
                    if self.learned.insert(id, &aura, None, now.unix_ms) {
                        report.learned_changed = true;
                        report.events.push(ConsumableEvent::Learned { item_id: id, name: p.name.clone(), aura });
                    }
                }
            } else if window_over {
                self.fail(id, &p.name, "neither its aura nor a lower count showed within 3 s", report);
            } else {
                run.pending = Some(p);
            }
        }
    }
}

#[cfg(test)]
#[path = "consumables_tests.rs"]
mod tests;
