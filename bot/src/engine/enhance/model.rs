//! The enhancement data model: the per-class picks a class setup stores (`enhance`, RF design
//! 4.2), the game facts shipped in `bot/assets/enhance-facts.json` (7.2), and what an equipped
//! piece holds now (7.1 EN3). Pure data: nothing here reads the game or sends anything.

use crate::game::state::{PlayerSnapshot, SimpleItem};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::sync::OnceLock;

const FACTS_JSON: &str = include_str!("../../../assets/enhance-facts.json");

/// Longest item name kept from the game. Names are game text: shown as plain text only.
const NAME_CAP: usize = 100;

/// Longest piece of class setup text (a class, kind, type or special name) quoted in a reason
/// or a conflict note. The setup file is typed by hand or read from the person's own script
/// library, so what it holds is data of any length.
pub const QUOTE_CAP: usize = 60;

/// Text from the game or the class setup file made fit to keep and show as plain text: control
/// characters dropped, at most `cap` characters kept.
pub fn plain(text: &str, cap: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(cap).collect()
}

/// The four pieces an enhancement goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    /// The class (its armor item).
    Class,
    Weapon,
    Cape,
    Helm,
}

impl Slot {
    pub const ALL: [Self; 4] = [Self::Class, Self::Weapon, Self::Cape, Self::Helm];
    /// The pieces every class shares (RF design EN17): the class item belongs to one class.
    pub const SHARED: [Self; 3] = [Self::Weapon, Self::Cape, Self::Helm];

    /// The name used in the class setup file (`keep`, `replace_unlisted`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Weapon => "weapon",
            Self::Cape => "cape",
            Self::Helm => "helm",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Class => "Class",
            Self::Weapon => "Weapon",
            Self::Cape => "Cape",
            Self::Helm => "Helm",
        }
    }

    /// Reads a slot name as written in the class setup file, any case.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|s| s.key().eq_ignore_ascii_case(key.trim()))
    }

    /// Which piece an inventory item is, from its `sType` and `sES`: a class, helm or cape by
    /// its type, a weapon by its equip slot or one of the weapon types. `None` for anything an
    /// enhancement does not go on (armor costumes, pets, amulets, misc).
    pub fn of_item(category: &str, equip_slot: &str) -> Option<Self> {
        const WEAPON_TYPES: [&str; 13] = [
            "sword", "axe", "dagger", "gun", "handgun", "rifle", "bow", "mace", "gauntlet",
            "polearm", "staff", "wand", "whip",
        ];
        let category = category.trim().to_ascii_lowercase();
        match category.as_str() {
            "class" => return Some(Self::Class),
            "helm" => return Some(Self::Helm),
            "cape" => return Some(Self::Cape),
            _ => {}
        }
        (equip_slot.trim().eq_ignore_ascii_case("weapon")
            || WEAPON_TYPES.contains(&category.as_str()))
        .then_some(Self::Weapon)
    }
}

/// The three kinds of enhancement, lowest first: a piece holding a higher kind than a target is
/// never given that target unless the owner's list asks for it (RF design 7.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Normal,
    Awe,
    Forge,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Awe => "Awe",
            Self::Forge => "Forge",
        }
    }
}

/// One entry of a slot's priority list, as stored: `{"kind": "forge", "special": "valiance"}`,
/// `{"kind": "awe", "special": "spiral_carve"}`, `{"kind": "normal", "type": "lucky"}`.
/// Kept as written so a file round-trips unchanged: `kind`, `special` and `type` are read when
/// they are text, and everything else the entry holds (unknown fields, and those three when
/// they are not text) stays in `extra`; an entry that is not an object at all is kept in
/// `not_an_object`. Reading an entry never fails, so one bad entry (typed by hand, or read
/// from a script library) does not cost the class its other picks: the facts turn each entry
/// into a [`Pick`] when it is resolved, and one that is not a pick is passed over.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// `forge`, `awe` or `normal`; `None` when the entry has no kind written as text.
    pub kind: Option<String>,
    /// The special's name; for `forge`, `plain` (or nothing) means Forge without a special.
    pub special: Option<String>,
    /// The normal type; on an `awe` entry, the type whose Awe shop sells it (optional: the slot's
    /// own normal entry is used when it is missing).
    pub ty: Option<String>,
    pub extra: Map<String, Value>,
    /// The entry as written when it is not an object (a bare name, a number, null).
    pub not_an_object: Option<Value>,
}

impl Entry {
    pub fn normal(ty: &str) -> Self {
        Self {
            kind: Some("normal".into()),
            ty: Some(ty.into()),
            ..Self::default()
        }
    }

    pub fn forge(special: &str) -> Self {
        Self {
            kind: Some("forge".into()),
            special: Some(special.into()),
            ..Self::default()
        }
    }

    pub fn awe(special: &str, ty: Option<&str>) -> Self {
        Self {
            kind: Some("awe".into()),
            special: Some(special.into()),
            ty: ty.map(Into::into),
            ..Self::default()
        }
    }

    /// The text fields by their name in the file.
    fn text_fields(&self) -> [(&'static str, &Option<String>); 3] {
        [
            ("kind", &self.kind),
            ("special", &self.special),
            ("type", &self.ty),
        ]
    }

    /// The first of `kind`, `special` and `type` the entry holds, but not as text (null counts
    /// as not written).
    pub fn field_not_text(&self) -> Option<&'static str> {
        self.text_fields()
            .into_iter()
            .find(|(key, text)| {
                text.is_none() && self.extra.get(*key).is_some_and(|v| !v.is_null())
            })
            .map(|(key, _)| key)
    }
}

impl Serialize for Entry {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        if let Some(raw) = &self.not_an_object {
            return raw.serialize(out);
        }
        let mut map = self.extra.clone();
        for (key, text) in self.text_fields() {
            if let Some(text) = text {
                map.insert(key.into(), Value::String(text.clone()));
            }
        }
        map.serialize(out)
    }
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let mut extra = match Value::deserialize(input)? {
            Value::Object(map) => map,
            other => {
                return Ok(Self {
                    not_an_object: Some(other),
                    ..Self::default()
                });
            }
        };
        let mut text = |key: &str| match extra.remove(key) {
            Some(Value::String(s)) => Some(s),
            Some(other) => {
                extra.insert(key.into(), other);
                None
            }
            None => None,
        };
        let (kind, special, ty) = (text("kind"), text("special"), text("type"));
        Ok(Self {
            kind,
            special,
            ty,
            extra,
            not_an_object: None,
        })
    }
}

/// A class's enhancement picks (the `enhance` object of a class in `class-setups.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EnhancePicks {
    /// Picks the app proposed stay inactive for automatic triggers until the owner confirms.
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub class: Vec<Entry>,
    #[serde(default)]
    pub weapon: Vec<Entry>,
    #[serde(default)]
    pub cape: Vec<Entry>,
    #[serde(default)]
    pub helm: Vec<Entry>,
    /// Slots whose piece is left as it is.
    #[serde(default)]
    pub keep: Vec<String>,
    /// Slots where a Forge or Awe special the list does not name may be replaced by a lower kind.
    #[serde(default)]
    pub replace_unlisted: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl EnhancePicks {
    pub fn list(&self, slot: Slot) -> &[Entry] {
        match slot {
            Slot::Class => &self.class,
            Slot::Weapon => &self.weapon,
            Slot::Cape => &self.cape,
            Slot::Helm => &self.helm,
        }
    }

    pub fn list_mut(&mut self, slot: Slot) -> &mut Vec<Entry> {
        match slot {
            Slot::Class => &mut self.class,
            Slot::Weapon => &mut self.weapon,
            Slot::Cape => &mut self.cape,
            Slot::Helm => &mut self.helm,
        }
    }

    /// Whether every slot's list is empty ("no picks for this class").
    pub fn is_empty(&self) -> bool {
        Slot::ALL.into_iter().all(|s| self.list(s).is_empty())
    }

    pub fn keeps(&self, slot: Slot) -> bool {
        self.keep.iter().any(|k| Slot::from_key(k) == Some(slot))
    }

    pub fn replaces_unlisted(&self, slot: Slot) -> bool {
        self.replace_unlisted
            .iter()
            .any(|k| Slot::from_key(k) == Some(slot))
    }
}

/// One enhancement, resolved against the facts. Ids are the game's own numbers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Pick {
    /// A normal type, by its pattern id.
    Normal { pattern: i32 },
    /// An Awe special (weapon only): its proc id, and the normal type (pattern id) whose Awe shop
    /// sells it and that the piece carries with it.
    Awe { proc_id: i32, pattern: i32 },
    /// Forge with no special (pattern 10; proc 0 on a weapon).
    ForgePlain,
    /// A Forge special: the proc id on a weapon, the pattern id on a cape or helm.
    ForgeSpecial { id: i32 },
}

impl Pick {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Normal { .. } => Kind::Normal,
            Self::Awe { .. } => Kind::Awe,
            Self::ForgePlain | Self::ForgeSpecial { .. } => Kind::Forge,
        }
    }

    /// Whether `other` is the same special (Awe proc or Forge special), whatever its type.
    pub fn same_special(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Awe { proc_id: a, .. }, Self::Awe { proc_id: b, .. }) => a == b,
            (Self::ForgeSpecial { id: a }, Self::ForgeSpecial { id: b }) => a == b,
            _ => self == other,
        }
    }
}

/// What a piece holds now (RF design EN3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holds {
    /// No enhancement on it.
    Nothing,
    Pick(Pick),
    /// Ids the facts do not explain. Never replaced: the piece is left as it is.
    Unknown {
        pattern: i32,
        proc_id: i32,
    },
}

impl Holds {
    pub fn pick(&self) -> Option<&Pick> {
        match self {
            Self::Pick(p) => Some(p),
            _ => None,
        }
    }
}

/// The player values the resolver needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Player {
    pub level: i32,
    pub member: bool,
}

impl From<&PlayerSnapshot> for Player {
    fn from(p: &PlayerSnapshot) -> Self {
        Self {
            level: p.level,
            member: p.member,
        }
    }
}

/// An equipped piece, with its enhancement fields (`EnhLvl`, `EnhPatternID`, `ProcID`, `iEnh`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Piece {
    pub item_id: i32,
    pub char_item_id: i32,
    /// Game text, capped; shown as plain text only.
    pub name: String,
    /// `EnhLvl`.
    pub level: i32,
    /// `EnhPatternID`.
    pub pattern: i32,
    /// `ProcID`.
    pub proc_id: i32,
    /// `iEnh`: the enhancement item now on the piece.
    pub enh_id: i32,
}

impl Piece {
    /// The slot and enhancement fields of an inventory item, or `None` when an enhancement does
    /// not go on it. Fields the item lacks read as 0; numbers sent as text are read too.
    pub fn from_item(item: &SimpleItem) -> Option<(Slot, Self)> {
        let raw = item.raw.as_deref();
        let text = |k: &str| {
            raw.and_then(|v| v.get(k))
                .and_then(Value::as_str)
                .unwrap_or("")
        };
        let slot = Slot::of_item(&item.category, text("sES"))?;
        let int = |k: &str| raw.and_then(|v| json_int(v.get(k))).unwrap_or(0);
        let piece = Self {
            item_id: item.id,
            char_item_id: item.char_item_id,
            name: plain(&item.name, NAME_CAP),
            level: item.enh_level,
            pattern: int("EnhPatternID"),
            proc_id: int("ProcID"),
            enh_id: int("iEnh"),
        };
        Some((slot, piece))
    }
}

/// The equipped piece in each slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pieces {
    pub class: Option<Piece>,
    pub weapon: Option<Piece>,
    pub cape: Option<Piece>,
    pub helm: Option<Piece>,
}

impl Pieces {
    /// The first equipped item of each slot in the bag.
    pub fn equipped(items: &[SimpleItem]) -> Self {
        let mut out = Self::default();
        for item in items.iter().filter(|i| i.equipped) {
            if let Some((slot, piece)) = Piece::from_item(item) {
                let place = out.get_mut(slot);
                if place.is_none() {
                    *place = Some(piece);
                }
            }
        }
        out
    }

    pub fn get(&self, slot: Slot) -> Option<&Piece> {
        match slot {
            Slot::Class => self.class.as_ref(),
            Slot::Weapon => self.weapon.as_ref(),
            Slot::Cape => self.cape.as_ref(),
            Slot::Helm => self.helm.as_ref(),
        }
    }

    pub fn get_mut(&mut self, slot: Slot) -> &mut Option<Piece> {
        match slot {
            Slot::Class => &mut self.class,
            Slot::Weapon => &mut self.weapon,
            Slot::Cape => &mut self.cape,
            Slot::Helm => &mut self.helm,
        }
    }
}

fn json_int(v: Option<&Value>) -> Option<i32> {
    let n = match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }?;
    i32::try_from(n).ok()
}

/// Letters and digits only, lowercase: "Arcana's Concerto", "arcanas_concerto" and
/// "ArcanasConcerto" read the same.
pub fn norm(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// A normal type (`types` in the facts file).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TypeFact {
    pub name: String,
    pub label: String,
    pub pattern: i32,
    /// The normal shop below the level switch, and from it. `None`: no known shop sells it.
    pub shop: Option<i32>,
    pub shop_from_switch: Option<i32>,
    /// The Awe shop that sells Awe specials of this type.
    pub awe_shop: Option<i32>,
}

/// A named special (`specials` in the facts file).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SpecialFact {
    pub name: String,
    pub label: String,
    pub slot: Slot,
    pub kind: Kind,
    /// Cape and helm specials are pattern ids.
    #[serde(default)]
    pub pattern: Option<i32>,
    /// Weapon specials are proc ids.
    #[serde(default, rename = "proc")]
    pub proc_id: Option<i32>,
    /// The unlock it needs (`unlocks`); `None` when not known.
    pub unlock: Option<String>,
    /// False for a special the facts can read on a piece but do not know how to buy.
    #[serde(default = "yes")]
    pub buyable: bool,
}

fn yes() -> bool {
    true
}

impl SpecialFact {
    /// The id that names it on a piece: the proc id on a weapon, else the pattern id.
    pub fn id(&self) -> i32 {
        if self.slot == Slot::Weapon {
            self.proc_id.unwrap_or(0)
        } else {
            self.pattern.unwrap_or(0)
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ForgeSlotFact {
    pub shop: i32,
    pub unlock: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ForgeFacts {
    /// The map the Forge shops are opened in.
    pub map: String,
    pub weapon: ForgeSlotFact,
    pub cape: ForgeSlotFact,
    pub helm: ForgeSlotFact,
}

impl ForgeFacts {
    /// The Forge shop and unlock of a slot; `None` for the class, which takes normal types only.
    pub fn slot(&self, slot: Slot) -> Option<&ForgeSlotFact> {
        match slot {
            Slot::Class => None,
            Slot::Weapon => Some(&self.weapon),
            Slot::Cape => Some(&self.cape),
            Slot::Helm => Some(&self.helm),
        }
    }
}

/// An unlock quest (`unlocks` in the facts file).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct UnlockFact {
    pub name: String,
    pub label: String,
    pub quest: i32,
    /// The quest's progress slot and the value that means done; `None` until recorded.
    pub slot: Option<i32>,
    pub value: Option<i32>,
    /// A further requirement BeastQuest cannot read (a reputation rank).
    #[serde(default)]
    pub also: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SlotWords {
    pub class: String,
    pub weapon: String,
    pub cape: String,
    pub helm: String,
}

/// Where a normal enhancement shop is opened from.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct HomeFact {
    pub shop: i32,
    pub map: String,
    /// It was seen to open and sell there in the live game.
    pub proven: bool,
}

/// How a shop listing is matched to a pick (unconfirmed against the live game; see the file).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ListingFacts {
    pub category: String,
    pub slot_words: SlotWords,
    pub forge_word: String,
}

impl ListingFacts {
    pub fn slot_word(&self, slot: Slot) -> &str {
        match slot {
            Slot::Class => &self.slot_words.class,
            Slot::Weapon => &self.slot_words.weapon,
            Slot::Cape => &self.slot_words.cape,
            Slot::Helm => &self.slot_words.helm,
        }
    }
}

/// The enhancement facts (`bot/assets/enhance-facts.json`).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Facts {
    pub format: String,
    pub version: u32,
    pub forge_pattern: i32,
    pub level_switch: i32,
    pub types: Vec<TypeFact>,
    pub specials: Vec<SpecialFact>,
    pub forge: ForgeFacts,
    pub unlocks: Vec<UnlockFact>,
    pub listings: ListingFacts,
    #[serde(default)]
    pub homes: Vec<HomeFact>,
}

impl Facts {
    /// The facts shipped with the app. The file is part of the binary, so a bad one is a build
    /// defect: the unit tests parse and check it, and a bad file panics here with the reason.
    pub fn shipped() -> &'static Self {
        static FACTS: OnceLock<Facts> = OnceLock::new();
        FACTS.get_or_init(|| {
            Self::parse(FACTS_JSON)
                .unwrap_or_else(|e| panic!("enhance-facts.json is not valid: {e}"))
        })
    }

    /// Parses and checks a facts file.
    pub fn parse(text: &str) -> Result<Self, String> {
        let facts: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        facts.check()?;
        Ok(facts)
    }

    fn check(&self) -> Result<(), String> {
        if self.format != "beastquest-enhance-facts" || self.version != 1 {
            return Err(format!(
                "format {} version {} is not beastquest-enhance-facts 1",
                self.format, self.version
            ));
        }
        let mut names = BTreeSet::new();
        let mut patterns = BTreeSet::new();
        for t in &self.types {
            if !names.insert(norm(&t.name)) || !patterns.insert(t.pattern) {
                return Err(format!("type {} repeats a name or pattern", t.name));
            }
            if t.pattern <= 0 || t.pattern == self.forge_pattern {
                return Err(format!("type {} has pattern {}", t.name, t.pattern));
            }
            if t.shop.is_some() != t.shop_from_switch.is_some() {
                return Err(format!(
                    "type {} needs both normal shops or neither",
                    t.name
                ));
            }
        }
        let mut homes = BTreeSet::new();
        for h in &self.homes {
            let sells = |t: &TypeFact| t.shop == Some(h.shop) || t.shop_from_switch == Some(h.shop);
            if h.map.trim().is_empty() || !homes.insert(h.shop) || !self.types.iter().any(sells) {
                return Err(format!("the home of shop {} is wrong or repeats", h.shop));
            }
        }
        let unlocks: BTreeSet<&str> = self.unlocks.iter().map(|u| u.name.as_str()).collect();
        if unlocks.len() != self.unlocks.len() {
            return Err("an unlock name repeats".into());
        }
        for u in &self.unlocks {
            if u.slot.is_some() != u.value.is_some() {
                return Err(format!(
                    "unlock {} needs both slot and value or neither",
                    u.name
                ));
            }
        }
        let mut ids = BTreeSet::new();
        let mut special_names = BTreeSet::new();
        for s in &self.specials {
            if names.contains(&norm(&s.name)) {
                return Err(format!("special {} has a type's name", s.name));
            }
            if !ids.insert((s.slot, s.id())) || !special_names.insert((s.slot, norm(&s.name))) {
                return Err(format!(
                    "special {} repeats a name or id in its slot",
                    s.name
                ));
            }
            let ok = match (s.slot, s.kind) {
                (Slot::Weapon, Kind::Awe | Kind::Forge) => {
                    s.proc_id.is_some_and(|p| p > 0) && s.pattern.is_none()
                }
                (Slot::Cape | Slot::Helm, Kind::Forge) => {
                    s.pattern
                        .is_some_and(|p| p > 0 && p != self.forge_pattern && !patterns.contains(&p))
                        && s.proc_id.is_none()
                }
                _ => false,
            };
            if !ok {
                return Err(format!(
                    "special {} has the wrong slot, kind or ids",
                    s.name
                ));
            }
            if s.buyable && s.unlock.as_deref().is_none_or(|u| !unlocks.contains(u)) {
                return Err(format!("special {} names no known unlock", s.name));
            }
        }
        for slot in Slot::SHARED {
            let f = self
                .forge
                .slot(slot)
                .map(|f| f.unlock.as_str())
                .unwrap_or_default();
            if !unlocks.contains(f) {
                return Err(format!("the Forge {} unlock {f} is not listed", slot.key()));
            }
        }
        Ok(())
    }

    pub fn type_named(&self, name: &str) -> Option<&TypeFact> {
        let n = norm(name);
        self.types
            .iter()
            .find(|t| norm(&t.name) == n || norm(&t.label) == n)
    }

    pub fn type_by_pattern(&self, pattern: i32) -> Option<&TypeFact> {
        self.types.iter().find(|t| t.pattern == pattern)
    }

    /// A special of `slot` by name or label, any case.
    pub fn special_named(&self, slot: Slot, name: &str) -> Option<&SpecialFact> {
        let n = norm(name);
        self.specials
            .iter()
            .find(|s| s.slot == slot && (norm(&s.name) == n || norm(&s.label) == n))
    }

    /// A special of `slot` by the id that names it on a piece.
    pub fn special_by_id(&self, slot: Slot, id: i32) -> Option<&SpecialFact> {
        self.specials
            .iter()
            .find(|s| s.slot == slot && s.id() == id)
    }

    pub fn unlock(&self, name: &str) -> Option<&UnlockFact> {
        self.unlocks.iter().find(|u| u.name == name)
    }

    /// What a piece in `slot` holds, read from its pattern and proc ids (RF design EN3): a
    /// weapon's special is its proc id (Forge on pattern 10, Awe on a normal type's pattern),
    /// and proc 0 on pattern 10 is plain Forge. Ids the facts do not explain read as unknown.
    pub fn read_holds(&self, slot: Slot, pattern: i32, proc_id: i32) -> Holds {
        let unknown = Holds::Unknown { pattern, proc_id };
        if pattern <= 0 {
            return if proc_id == 0 {
                Holds::Nothing
            } else {
                unknown
            };
        }
        let is_type = self.type_by_pattern(pattern).is_some();
        let pick = match slot {
            Slot::Weapon if pattern == self.forge_pattern => match proc_id {
                0 => Some(Pick::ForgePlain),
                p => self
                    .special_by_id(slot, p)
                    .filter(|s| s.kind == Kind::Forge)
                    .map(|_| Pick::ForgeSpecial { id: p }),
            },
            Slot::Weapon if is_type => match proc_id {
                0 => Some(Pick::Normal { pattern }),
                p => self
                    .special_by_id(slot, p)
                    .filter(|s| s.kind == Kind::Awe)
                    .map(|_| Pick::Awe {
                        proc_id: p,
                        pattern,
                    }),
            },
            Slot::Weapon => None,
            _ if proc_id != 0 => None,
            Slot::Class => is_type.then_some(Pick::Normal { pattern }),
            Slot::Cape | Slot::Helm if pattern == self.forge_pattern => Some(Pick::ForgePlain),
            Slot::Cape | Slot::Helm if is_type => Some(Pick::Normal { pattern }),
            Slot::Cape | Slot::Helm => self
                .special_by_id(slot, pattern)
                .map(|_| Pick::ForgeSpecial { id: pattern }),
        };
        pick.map_or(unknown, Holds::Pick)
    }

    /// The name of a pick for plain-text display ("Lucky", "Valiance", "Awe Spiral Carve (Lucky)").
    pub fn describe(&self, slot: Slot, pick: &Pick) -> String {
        let type_label = |p: i32| {
            self.type_by_pattern(p)
                .map_or_else(|| format!("type {p}"), |t| t.label.clone())
        };
        match pick {
            Pick::Normal { pattern } => type_label(*pattern),
            Pick::Awe { proc_id, pattern } => {
                let name = self
                    .special_by_id(slot, *proc_id)
                    .map_or_else(|| format!("proc {proc_id}"), |s| s.label.clone());
                format!("Awe {name} ({})", type_label(*pattern))
            }
            Pick::ForgePlain => "Forge".into(),
            Pick::ForgeSpecial { id } => self
                .special_by_id(slot, *id)
                .map_or_else(|| format!("Forge special {id}"), |s| s.label.clone()),
        }
    }

    /// Turns a stored entry into a pick for `slot`, or says why it cannot be one. An Awe entry
    /// without a type takes the first normal type in `list` (the slot's own list). A reason
    /// quotes the entry's own text only through [`plain`], capped at [`QUOTE_CAP`].
    pub fn pick_of(&self, slot: Slot, entry: &Entry, list: &[Entry]) -> Result<Pick, String> {
        let quote = |text: &str| plain(text, QUOTE_CAP);
        if entry.not_an_object.is_some() {
            return Err("the entry is not written as an object".into());
        }
        // A special or type written as something other than text is never read as "none"
        // (which would make a Forge entry plain Forge).
        if let Some(key) = entry.field_not_text() {
            return Err(format!("the entry's {key} is not text"));
        }
        let Some(written_kind) = entry.kind.as_deref() else {
            return Err("the entry has no kind".into());
        };
        let kind = norm(written_kind);
        let ty = |name: &str| {
            self.type_named(name)
                .map(|t| t.pattern)
                .ok_or_else(|| format!("{} is not a normal type", quote(name)))
        };
        match kind.as_str() {
            "normal" => {
                ty(entry.ty.as_deref().unwrap_or_default()).map(|pattern| Pick::Normal { pattern })
            }
            "forge" => {
                if slot == Slot::Class {
                    return Err("the class takes normal types only".into());
                }
                match entry.special.as_deref().map(norm).as_deref() {
                    None | Some("" | "plain") => Ok(Pick::ForgePlain),
                    Some(_) => {
                        let name = entry.special.as_deref().unwrap_or_default();
                        let s = self
                            .special_named(slot, name)
                            .filter(|s| s.kind == Kind::Forge);
                        s.map(|s| Pick::ForgeSpecial { id: s.id() }).ok_or_else(|| {
                            format!(
                                "{} is not a Forge special for the {}",
                                quote(name),
                                slot.key()
                            )
                        })
                    }
                }
            }
            "awe" => {
                if slot != Slot::Weapon {
                    return Err("Awe specials go on weapons only".into());
                }
                let name = entry.special.as_deref().unwrap_or_default();
                let special = self
                    .special_named(slot, name)
                    .filter(|s| s.kind == Kind::Awe)
                    .ok_or_else(|| format!("{} is not an Awe special", quote(name)))?;
                let pattern = match entry.ty.as_deref() {
                    Some(t) => ty(t)?,
                    None => list
                        .iter()
                        .filter(|e| e.kind.as_deref().is_some_and(|k| norm(k) == "normal"))
                        .find_map(|e| self.type_named(e.ty.as_deref().unwrap_or_default()))
                        .map(|t| t.pattern)
                        .ok_or("an Awe pick needs a normal type to choose its shop")?,
                };
                Ok(Pick::Awe {
                    proc_id: special.id(),
                    pattern,
                })
            }
            _ => Err(format!("unknown kind {}", quote(written_kind))),
        }
    }
}
