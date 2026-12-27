//! Grimlite-Li `.gbot` JSON parser, serializer, and command model.
//! Supports both Newtonsoft.Json `{ "$type": "...", "$values": [...] }` and plain JSON arrays.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::fmt;
use std::path::{Path, PathBuf};

/// Deserializes either a plain JSON array `[...]` or Newtonsoft.Json `{ "$values": [...] }`.
fn deserialize_net_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let val = Option::<Value>::deserialize(deserializer)?;
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    let arr = match val {
        Value::Array(a) => a,
        Value::Object(mut map) => match map.remove("$values") {
            Some(Value::Array(a)) => a,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    arr.into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<T>, _>>()
        .map_err(serde::de::Error::custom)
}

/// Deserializes Grimlite-Li's `"Server": { "sName": "Artix", ... }` or a plain string `"Artix"`.
/// No name is an empty one: a relogin then goes back to the server joined last.
fn deserialize_server_name<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Option::<Value>::deserialize(deserializer)?;
    let name = match val {
        Some(Value::String(s)) if !s.trim().is_empty() => s,
        Some(Value::Object(map)) => map
            .get("sName")
            .or_else(|| map.get("Name"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_default()
            .to_string(),
        _ => String::new(),
    };
    Ok(name)
}

fn default_walk_speed() -> i32 {
    8
}

fn default_relog_delay() -> u64 {
    5000
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct BotConfig {
    pub author: String,
    pub description: String,
    #[serde(deserialize_with = "deserialize_net_list")]
    pub commands: Vec<BotCommand>,
    #[serde(deserialize_with = "deserialize_net_list")]
    pub skills: Vec<SkillEntry>,
    #[serde(deserialize_with = "deserialize_net_list")]
    pub quests: Vec<QuestEntry>,
    #[serde(deserialize_with = "deserialize_net_list")]
    pub boosts: Vec<BoostEntry>,
    #[serde(deserialize_with = "deserialize_net_list")]
    pub drops: Vec<String>,
    #[serde(deserialize_with = "deserialize_net_list")]
    pub items: Vec<String>,
    pub skill_delay: u64,
    pub bot_delay: u64,
    pub enable_pickup: bool,
    pub enable_rejection: bool,
    pub enable_pickup_all: bool,
    pub enable_pickup_ac_tagged: bool,
    pub auto_relogin: bool,
    pub auto_relogin_any: bool,
    #[serde(
        rename = "Server",
        deserialize_with = "deserialize_server_name",
        default
    )]
    pub server: String,
    #[serde(default = "default_relog_delay")]
    pub relog_delay: u64,
    pub relog_retry_upon_failure: bool,
    pub infinite_attack_range: bool,
    pub provoke_monsters: bool,
    pub enemy_magnet: bool,
    pub lag_killer: bool,
    pub hide_players: bool,
    pub skip_cutscenes: bool,
    pub disable_animations: bool,
    #[serde(default = "default_walk_speed")]
    pub walk_speed: i32,
    #[serde(default)]
    pub walk_speed_enabled: bool,
    #[serde(default = "default_true")]
    pub anti_counter: bool,
    pub follow_check: bool,
    pub follow_name: String,
    pub restart_upon_death: bool,
    #[serde(rename = "RestartOnAFK", alias = "RestartOnAfk")]
    pub restart_on_afk: bool,
    #[serde(default = "default_true")]
    pub invent_on_start: bool,
    pub bank_on_stop: bool,
    #[serde(default = "default_true")]
    pub exit_combat_before_rest: bool,
    pub exit_combat_before_quest: bool,
    #[serde(default = "default_true")]
    pub skip_delay_index_if: bool,
    /// BeastQuest drop filter (keep, reject, reject everything not kept). Written only when set,
    /// so files without it stay byte-compatible with other `.gbot` readers.
    #[serde(rename = "DropFilter", skip_serializing_if = "Option::is_none")]
    pub drop_filter: Option<crate::drop_filter::DropFilter>,
    /// Rest before the next kill when HP is under this percentage and nothing attacks. 0 is off.
    /// Set by the app for its own chains and never saved.
    #[serde(skip)]
    pub rest_below: u8,
    /// No rest before this time, because the last one did not help. Never saved.
    #[serde(skip)]
    pub no_rest_until: Option<std::time::Instant>,
    /// Settings this app does not know (another client's), written back as they were read.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

impl Default for BotConfig {
    fn default() -> Self {
        Self {
            rest_below: 0,
            no_rest_until: None,
            author: String::new(),
            description: String::new(),
            commands: Vec::new(),
            skills: Vec::new(),
            quests: Vec::new(),
            boosts: Vec::new(),
            drops: Vec::new(),
            items: Vec::new(),
            skill_delay: 0,
            bot_delay: 800,
            enable_pickup: true,
            enable_rejection: false,
            enable_pickup_all: false,
            enable_pickup_ac_tagged: false,
            auto_relogin: false,
            auto_relogin_any: false,
            server: String::new(),
            relog_delay: default_relog_delay(),
            relog_retry_upon_failure: false,
            infinite_attack_range: false,
            provoke_monsters: false,
            enemy_magnet: false,
            lag_killer: false,
            hide_players: false,
            skip_cutscenes: false,
            disable_animations: false,
            walk_speed: default_walk_speed(),
            walk_speed_enabled: false,
            anti_counter: true,
            follow_check: false,
            follow_name: String::new(),
            restart_upon_death: false,
            restart_on_afk: false,
            invent_on_start: true,
            bank_on_stop: false,
            exit_combat_before_rest: true,
            exit_combat_before_quest: false,
            skip_delay_index_if: true,
            drop_filter: None,
            extra: serde_json::Map::new(),
        }
    }
}

impl BotConfig {
    /// The file's Drop Delay: extra time a drop waits before it is asked for.
    pub fn drop_delay_ms(&self) -> u64 {
        let value = self.extra.get("DropDelay");
        value
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())))
            .unwrap_or(0)
    }

    pub fn from_gbot_json(json: &str) -> Result<Self, serde_json::Error> {
        let trimmed = json.trim_start_matches('\u{feff}');
        if let Some(why) = not_a_bot(trimmed) {
            return Err(serde::de::Error::custom(why));
        }
        match serde_json::from_str(trimmed) {
            Ok(cfg) => Ok(cfg),
            // The clients that write `.gbot` files read JSON with trailing commas (`[1, 2,]`),
            // and some library files have them. Strip those and try once more; any other
            // mistake keeps its first error.
            Err(first) => {
                let fixed = strip_trailing_commas(trimmed);
                if fixed.len() == trimmed.len() {
                    return Err(first);
                }
                serde_json::from_str(&fixed).map_err(|_| first)
            }
        }
    }

    pub fn has_chain_steps(&self) -> bool {
        self.commands
            .iter()
            .any(|c| matches!(c, BotCommand::ChainAct { .. }))
    }

    /// Serializes into Grimlite-Li compatible `.gbot` JSON (`$type` + `$values`).
    /// Refuses quest chain steps, which no `.gbot` file can hold.
    pub fn to_gbot_json(&self) -> Result<String, serde_json::Error> {
        if self.has_chain_steps() {
            return Err(serde::ser::Error::custom(
                "These steps come from a quest chain (buy, merge, bank or wear) and cannot be saved as a .gbot file.",
            ));
        }
        self.to_hash_json()
    }

    /// [`Self::to_gbot_json`] with quest chain steps written as markers, for the approval hash
    /// and the risk report only. Loading the result back does not restore those steps.
    pub(crate) fn to_hash_json(&self) -> Result<String, serde_json::Error> {
        let commands: Vec<Value> = self
            .commands
            .iter()
            .map(BotCommand::to_gbot_value)
            .collect();
        let skills: Vec<Value> = self
            .skills
            .iter()
            .map(|s| {
                serde_json::json!({
                    "$type": "Grimoire.Game.Data.Skill, Grimoire",
                    "Text": s.text,
                    "Index": s.index,
                    "Type": s.skill_type,
                    "SType": s.safe_type,
                    "IsSafeMp": s.is_safe_mp || s.safe_mana,
                    "SafeValue": s.safe_value,
                    "SafeHealth": s.safe_health,
                    "SafeMana": s.safe_mana,
                })
            })
            .collect();
        let quests: Vec<Value> = self
            .quests
            .iter()
            .map(|q| {
                serde_json::json!({
                    "$type": "Grimoire.Game.Data.Quest, Grimoire",
                    "QuestID": q.id,
                    "ItemId": q.item_id,
                    "SafeRelogin": q.safe_relogin,
                })
            })
            .collect();
        let boosts: Vec<Value> = self
            .boosts
            .iter()
            .map(|b| {
                serde_json::json!({
                    "$type": "Grimoire.Game.Data.InventoryItem, Grimoire",
                    "ItemID": b.id,
                    "sName": b.name,
                })
            })
            .collect();

        let root = serde_json::json!({
            "$type": "Grimoire.Botting.Configuration, Grimoire",
            "Author": self.author,
            "Description": self.description,
            "Commands": {
                "$type": "System.Collections.Generic.List`1[[Grimoire.Botting.IBotCommand, Grimoire]], mscorlib",
                "$values": commands,
            },
            "Skills": {
                "$type": "System.Collections.Generic.List`1[[Grimoire.Game.Data.Skill, Grimoire]], mscorlib",
                "$values": skills,
            },
            "Quests": {
                "$type": "System.Collections.Generic.List`1[[Grimoire.Game.Data.Quest, Grimoire]], mscorlib",
                "$values": quests,
            },
            "Boosts": {
                "$type": "System.Collections.Generic.List`1[[Grimoire.Game.Data.InventoryItem, Grimoire]], mscorlib",
                "$values": boosts,
            },
            "Drops": {
                "$type": "System.Collections.Generic.List`1[[System.String, mscorlib]], mscorlib",
                "$values": self.drops,
            },
            "Items": {
                "$type": "System.Collections.Generic.List`1[[System.String, mscorlib]], mscorlib",
                "$values": self.items,
            },
            "SkillDelay": self.skill_delay,
            "BotDelay": self.bot_delay,
            "EnablePickup": self.enable_pickup,
            "EnableRejection": self.enable_rejection,
            "EnablePickupAll": self.enable_pickup_all,
            "EnablePickupAcTagged": self.enable_pickup_ac_tagged,
            "AutoRelogin": self.auto_relogin,
            "AutoReloginAny": self.auto_relogin_any,
            "Server": {
                "$type": "Grimoire.Game.Data.Server, Grimoire",
                "sName": self.server,
            },
            "RelogDelay": self.relog_delay,
            "RelogRetryUponFailure": self.relog_retry_upon_failure,
            "InfiniteAttackRange": self.infinite_attack_range,
            "ProvokeMonsters": self.provoke_monsters,
            "EnemyMagnet": self.enemy_magnet,
            "LagKiller": self.lag_killer,
            "HidePlayers": self.hide_players,
            "SkipCutscenes": self.skip_cutscenes,
            "DisableAnimations": self.disable_animations,
            "WalkSpeed": self.walk_speed,
            "WalkSpeedEnabled": self.walk_speed_enabled,
            "AntiCounter": self.anti_counter,
            "FollowCheck": self.follow_check,
            "FollowName": self.follow_name,
            "RestartUponDeath": self.restart_upon_death,
            "RestartOnAFK": self.restart_on_afk,
            "InventOnStart": self.invent_on_start,
            "BankOnStop": self.bank_on_stop,
            "ExitCombatBeforeRest": self.exit_combat_before_rest,
            "ExitCombatBeforeQuest": self.exit_combat_before_quest,
            "SkipDelayIndexIf": self.skip_delay_index_if,
        });
        let mut root = root;
        if let Some(filter) = &self.drop_filter
            && let Some(obj) = root.as_object_mut()
        {
            obj.insert("DropFilter".into(), serde_json::to_value(filter)?);
        }
        if let Some(obj) = root.as_object_mut() {
            for (key, value) in &self.extra {
                obj.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        serde_json::to_string_pretty(&root)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default, from = "SkillEntryRaw")]
pub struct SkillEntry {
    pub text: String,
    pub index: String,
    #[serde(rename = "Type")]
    pub skill_type: i32,
    #[serde(rename = "SType")]
    pub safe_type: i32,
    #[serde(rename = "IsSafeMp")]
    pub is_safe_mp: bool,
    pub safe_value: i32,
    pub safe_health: bool,
    pub safe_mana: bool,
}

/// A skill entry as files write it. Older files store `SafeHealth` as the percent (with `SafeMp`
/// choosing mana instead of health); newer ones store it as a switch next to `SafeValue`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct SkillEntryRaw {
    text: String,
    index: String,
    #[serde(rename = "Type")]
    skill_type: i32,
    #[serde(rename = "SType")]
    safe_type: i32,
    #[serde(rename = "IsSafeMp")]
    is_safe_mp: Value,
    #[serde(rename = "SafeMp")]
    safe_mp: Value,
    safe_value: Option<i32>,
    safe_health: Value,
    safe_mana: Value,
    /// Rev 1.4.1's gate: `SafePercentage`, with `SafeHp`/`SafeMp` picking the bar and
    /// `ComparisonType` true for "at or above", false for "at or under".
    safe_percentage: Option<Value>,
    safe_hp: Value,
    comparison_type: Value,
}

/// Curly quotes and primes as the straight ones the game uses.
pub fn straight_quotes(text: &str) -> std::borrow::Cow<'_, str> {
    let straight = |c: char| match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}' => Some('\''),
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}' => Some('"'),
        _ => None,
    };
    if text.chars().any(|c| straight(c).is_some()) {
        text.chars().map(|c| straight(c).unwrap_or(c)).collect::<String>().into()
    } else {
        text.into()
    }
}

/// Whether two item, monster, player or set names match: case and quote style are ignored.
pub fn same_name(a: &str, b: &str) -> bool {
    straight_quotes(a).eq_ignore_ascii_case(&straight_quotes(b))
}

/// Equal for two names exactly when [`same_name`] holds, to look names up by.
pub fn name_key(name: &str) -> String {
    straight_quotes(name).to_ascii_lowercase()
}

/// A switch written as `true`/`false`, `1`/`0` or their text; anything else is off.
fn loose_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

impl From<SkillEntryRaw> for SkillEntry {
    fn from(r: SkillEntryRaw) -> Self {
        // A number in `SafeHealth` is the older file's percent; it fills `SafeValue` when the
        // file has none, and the check stays "at or under" (`SType` 0).
        let (safe_health, old_percent) = match &r.safe_health {
            Value::Number(n) => (false, n.as_i64().map(|x| x.clamp(0, 100) as i32)),
            other => (loose_bool(other), None),
        };
        // A file with `SafePercentage` is Rev 1.4.1's; its fields win over the older names.
        let new_percent = r.safe_percentage.as_ref().and_then(|v| {
            v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
        });
        if let Some(percent) = new_percent {
            return Self {
                text: r.text,
                index: r.index,
                skill_type: r.skill_type,
                safe_type: i32::from(loose_bool(&r.comparison_type)),
                is_safe_mp: loose_bool(&r.safe_mp) && !loose_bool(&r.safe_hp),
                safe_value: percent.clamp(0.0, 100.0) as i32,
                safe_health,
                safe_mana: false,
            };
        }
        Self {
            text: r.text,
            index: r.index,
            skill_type: r.skill_type,
            safe_type: r.safe_type,
            is_safe_mp: loose_bool(&r.is_safe_mp) || loose_bool(&r.safe_mp),
            safe_value: r.safe_value.or(old_percent).unwrap_or(0),
            safe_health,
            safe_mana: loose_bool(&r.safe_mana),
        }
    }
}

/// Removes commas that come right before `}` or `]` (outside strings), which strict JSON
/// refuses.
fn strip_trailing_commas(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    for (i, ch) in text.char_indices() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            ',' => {
                let next = bytes[i + 1..].iter().find(|b| !b.is_ascii_whitespace());
                if !matches!(next, Some(b'}') | Some(b']')) {
                    out.push(ch);
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct QuestEntry {
    #[serde(alias = "QuestID")]
    pub id: i32,
    pub item_id: Option<String>,
    pub safe_relogin: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoostEntry {
    #[serde(rename = "ItemID", alias = "Id", alias = "id")]
    pub id: i32,
    #[serde(rename = "sName", alias = "Name", alias = "name")]
    pub name: String,
}

/// What a `CmdWhitelist` step does, in the order files number them (0 to 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WhitelistAction {
    /// Turn pickup of listed drops on.
    On,
    Off,
    /// Empty the list.
    Clear,
    Add,
    Remove,
}

impl WhitelistAction {
    pub const ALL: [Self; 5] = [Self::On, Self::Off, Self::Clear, Self::Add, Self::Remove];

    pub fn label(self) -> &'static str {
        match self {
            Self::On => "Turn pickup on",
            Self::Off => "Turn pickup off",
            Self::Clear => "Clear the list",
            Self::Add => "Add item",
            Self::Remove => "Remove item",
        }
    }

    /// Reads `State` (Rev 1.4.1), or the older lowercase `state`, where 0 or 3 meant "add" and
    /// anything else "remove", and a step with no item turned pickup on or off.
    fn parse(v: &Value, item_name: &str) -> Self {
        if v.get("State").is_some() {
            let state = int_field(v, &["State"], -1);
            // A number outside the five does the one thing that cannot turn pickup on.
            return usize::try_from(state)
                .ok()
                .and_then(|i| Self::ALL.get(i).copied())
                .unwrap_or(Self::Remove);
        }
        let add = matches!(int_field(v, &["state"], 3), 0 | 3);
        match (item_name.trim().is_empty(), add) {
            (true, true) => Self::On,
            (true, false) => Self::Off,
            (false, true) => Self::Add,
            (false, false) => Self::Remove,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatementKind {
    InInventory,
    NotInInventory,
    InTemp,
    NotInTemp,
    InBank,
    NotInBank,
    InBankOrInvent,
    NotInBankAndInvent,
    InHouse,
    NotInHouse,
    Equipped,
    NotEquipped,
    IsMaxStack,
    IsNotMaxStack,
    ItemPickupable,
    ItemNotPickupable,
    ListInInv,
    MapIs,
    MapIsNot,
    CellIs,
    CellIsNot,
    QuestInProgress,
    QuestNotInProgress,
    QuestCompleted,
    QuestNotCompleted,
    /// The quest has been turned in at least once on this character (`isQuestCompletedOnce`).
    QuestCompletedOnce,
    QuestNotCompletedOnce,
    QuestAvailable,
    QuestNotAvailable,
    MonsterInRoom,
    MonsterNotInRoom,
    MonsterHealthGreaterThan,
    MonsterHealthLessThan,
    MonstersGreaterThan,
    MonstersLessThan,
    SpecialAnims,
    HasTarget,
    NotHasTarget,
    InCombat,
    NotInCombat,
    IsMember,
    IsNotMember,
    HealthLessThan,
    HealthGreaterThan,
    HealthPercentageGreaterThan,
    HealthPercentageLessThan,
    TargetHealthGreaterThan,
    TargetHealthLessThan,
    TargetHealthBetween,
    TargetHealthNotBetween,
    TargetAuraIsNotActive,
    AvailableMonstersGreaterThan,
    AvailableMonstersLessThan,
    PlayersInCellGreaterThan,
    PlayersInCellLessThan,
    ManaLessThan,
    ManaGreaterThan,
    GoldGreaterThan,
    GoldLessThan,
    LevelGreaterThan,
    LevelLessThan,
    LevelIs,
    FactionRankGreaterThan,
    FactionRankLessThan,
    NameEquals,
    PlayerInRoom,
    PlayerNotInRoom,
    PlayerIsInCell,
    PlayerIsNotInCell,
    PlayerIsInMyCell,
    PlayerIsNotInMyCell,
    PlayersGreaterThan,
    PlayersLessThan,
    PlayerInMyCellGreaterThan,
    PlayerInMyCellLessThan,
    PlayerHPGreaterThan,
    PlayerHPLessThan,
    PlayerAuraEquals,
    PlayerAuraGreaterThan,
    PlayerAuraLessThan,
    TargetAuraEquals,
    TargetAuraGreaterThan,
    TargetAuraLessThan,
    TargetAuraDuration,
    IntIs,
    IntIsNot,
    IntGreaterThan,
    IntLessThan,
    IntEqualInt,
    IntNotEqualInt,
    VarEqualVar,
    VarNotEqualVar,
    UpdateVar,
}

#[derive(Clone, Debug, Serialize)]
pub enum BotCommand {
    // Combat
    Kill {
        monster: String,
        hunt: bool,
    },
    KillFor {
        monster: String,
        item_name: String,
        quantity: String,
        is_temp: bool,
        hunt: bool,
        /// Over 0: kill until this quest can be turned in. The item is then not looked at.
        quest_id: i32,
    },
    ShortHunt {
        map: String,
        cell: String,
        pad: String,
        monster: String,
        item_name: String,
        quantity: String,
        is_temp: bool,
        delay_after_kill: u64,
    },
    QuestHunt {
        map: String,
        cell: String,
        pad: String,
        monster: String,
        item_name: String,
        quantity: String,
        quest_id: i32,
    },
    Attack {
        monster: String,
    },
    UseSkill {
        monster: String,
        index: String,
        wait: bool,
        force: bool,
    },
    SkillSet {
        name: String,
    },
    Rest {
        full: bool,
    },
    CancelTarget,
    /// `CmdCancelAutoAttack`: stops auto attack without leaving the cell.
    CancelAutoAttack,
    /// `CmdUseSkill2`: a skill with an optional HP or MP gate (100 means no gate).
    UseSkillSafe {
        monster: String,
        index: String,
        skill: String,
        wait: bool,
        safe_hp: i32,
        safe_mp: i32,
    },

    // Map
    Join {
        map: String,
        cell: String,
        pad: String,
    },
    /// `CmdJoin2`: join with a separate room field (`1e99` means a random room), each field
    /// may name a variable.
    JoinRoom {
        map: String,
        room: String,
        cell: String,
        pad: String,
    },
    MoveToCell {
        cell: String,
        pad: String,
    },
    Walk {
        x: i32,
        y: i32,
    },
    SetSpawn,
    Yulgar,

    // Item
    GetDrop {
        item_name: String,
    },
    /// A quest chain's buy, merge, bank, wear or rank step. Only the chain compiler makes it.
    ChainAct {
        action: super::chain_act::ChainAction,
    },
    LoadShop {
        shop_id: i32,
    },
    Buy {
        shop_id: i32,
        item_name: String,
        qty: i32,
        #[serde(default)]
        by_id: bool,
        #[serde(default)]
        item_id: i32,
        #[serde(default)]
        shop_item_id: i32,
    },
    Sell {
        item_name: String,
    },
    Equip {
        item_name: String,
    },
    BankTransfer {
        item_name: String,
        to_bank: bool,
    },
    MapItem {
        item_id: i32,
    },
    Whitelist {
        item_name: String,
        action: WhitelistAction,
    },

    // Quest
    AcceptQuest {
        quest_id: i32,
    },
    CompleteQuest {
        quest_id: i32,
        item_id: i32,
        qty: i32,
    },
    AddQuestList {
        quest_id: i32,
        item_id: i32,
    },
    RemoveQuestList {
        quest_id: i32,
    },
    /// `CmdAcceptQuest2`: the quest ID may name a variable.
    AcceptQuestVar {
        quest_id: String,
    },
    /// `CmdCompleteQuest2`: quest and reward IDs may name variables.
    CompleteQuestVar {
        quest_id: String,
        item_id: String,
    },

    // Misc
    Delay {
        ms: u64,
    },
    Label {
        name: String,
    },
    GotoLabel {
        name: String,
    },
    Index {
        index: i32,
        op: IndexOp,
    },
    Packet {
        packet: String,
        to_client: bool,
        spam_times: i32,
        delay_ms: u64,
    },
    Int {
        name: String,
        value: i32,
        op: IntOp,
    },
    SetVar {
        name: String,
        value: String,
    },
    Log {
        text: String,
        debug: bool,
    },
    Provoke {
        enabled: bool,
    },
    SetFPS {
        fps: i32,
    },
    Logout,
    Beep {
        times: i32,
    },
    GotoPlayer {
        player_name: String,
    },
    ClearTemp,
    ClientMessage {
        message: String,
        is_warning: bool,
    },
    LoadMap {
        swf: String,
    },
    LoadBot {
        bot_file_name: String,
        bot_file_path: String,
        pass_drop_list: bool,
        pass_skill_preset: bool,
    },
    Return,
    SpecialHandler {
        zone: String,
        mode: SpecialMode,
    },
    Stop,
    /// `CmdStopBotWithMessage`: stops the bot and logs the script's message.
    StopWithMessage {
        message: String,
    },
    /// `CmdBotDelay` (a number) and `CmdBotDelay2` (text that may name a variable): sets the
    /// delay between steps for the rest of the run.
    SetBotDelay {
        delay: String,
        from_text: bool,
    },
    Restart,
    Blank {
        text: String,
    },

    // Conditional Statement (skips next command if FALSE)
    Statement {
        kind: StatementKind,
        value1: String,
        value2: String,
    },

    /// Unknown to the structured editor. The engine recognizes additional steps via
    /// `imported()`. Only `unsupported_type()` means a step cannot execute.
    Unknown {
        type_name: String,
        raw: Value,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntOp {
    Set,
    Add,
    Sub,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IndexOp {
    Up,
    Down,
    Goto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpecialMode {
    Start,
    Stop,
    Switch,
}

impl BotCommand {
    pub fn to_gbot_value(&self) -> Value {
        use serde_json::json;
        match self {
            Self::ChainAct { action } => json!({
                "$type": "BeastQuest.ChainStep, BeastQuest",
                "Action": action,
            }),
            Self::Kill { monster, hunt } => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdKill, Grimoire",
                "Monster": monster,
                "Hunt": hunt,
            }),
            Self::KillFor {
                monster,
                item_name,
                quantity,
                is_temp,
                hunt,
                quest_id,
            } => {
                let mut step = json!({
                    "$type": "Grimoire.Botting.Commands.Combat.CmdKillFor, Grimoire",
                    "Monster": monster,
                    "ItemName": item_name,
                    "Quantity": quantity,
                    "ItemType": if *is_temp { 1 } else { 0 },
                    "Hunt": hunt,
                });
                if *quest_id > 0 {
                    step["QuestId"] = json!(quest_id.to_string());
                }
                step
            }
            Self::ShortHunt {
                map,
                cell,
                pad,
                monster,
                item_name,
                quantity,
                is_temp,
                delay_after_kill,
            } => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdShortHunt, Grimoire",
                "Map": map,
                "Cell": cell,
                "Pad": pad,
                "Monster": monster,
                "ItemName": item_name,
                "Quantity": quantity,
                "ItemType": if *is_temp { 1 } else { 0 },
                "DelayAfterKill": delay_after_kill,
            }),
            Self::QuestHunt {
                map,
                cell,
                pad,
                monster,
                item_name,
                quantity,
                quest_id,
            } => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdQuestHunt, Grimoire",
                "Map": map,
                "Cell": cell,
                "Pad": pad,
                "Monster": monster,
                "ItemName": item_name,
                "Quantity": quantity,
                "QID": quest_id,
            }),
            Self::Attack { monster } => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdAttack, Grimoire",
                "Monster": monster,
            }),
            Self::UseSkill {
                monster,
                index,
                wait,
                force,
            } => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdUseSkill, Grimoire",
                "Monster": monster,
                "Index": index,
                "Skill": index,
                "Wait": wait,
                "Force": force,
            }),
            Self::SkillSet { name } => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdSkillSet, Grimoire",
                "Name": name,
            }),
            Self::Rest { full } => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdRest, Grimoire",
                "Full": full,
            }),
            Self::CancelTarget => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdCancelTarget, Grimoire",
            }),
            Self::Join { map, cell, pad } => json!({
                "$type": "Grimoire.Botting.Commands.Map.CmdJoin, Grimoire",
                "Map": map,
                "Cell": cell,
                "Pad": pad,
            }),
            Self::MoveToCell { cell, pad } => json!({
                "$type": "Grimoire.Botting.Commands.Map.CmdMoveToCell, Grimoire",
                "Cell": cell,
                "Pad": pad,
            }),
            Self::Walk { x, y } => json!({
                "$type": "Grimoire.Botting.Commands.Map.CmdWalk, Grimoire",
                "X": x,
                "Y": y,
            }),
            Self::SetSpawn => json!({
                "$type": "Grimoire.Botting.Commands.Map.CmdSetSpawn, Grimoire",
            }),
            Self::Yulgar => json!({
                "$type": "Grimoire.Botting.Commands.Map.CmdYulgar, Grimoire",
            }),
            Self::GetDrop { item_name } => json!({
                "$type": "Grimoire.Botting.Commands.Item.CmdGetDrop, Grimoire",
                "ItemName": item_name,
            }),
            Self::LoadShop { shop_id } => json!({
                "$type": "Grimoire.Botting.Commands.Item.CmdLoad, Grimoire",
                "ShopId": shop_id,
            }),
            Self::Buy {
                shop_id,
                item_name,
                qty,
                by_id,
                item_id,
                shop_item_id,
            } => json!({
                "$type": "Grimoire.Botting.Commands.Item.CmdBuy, Grimoire",
                "ShopId": shop_id,
                "ItemName": item_name,
                "ItemId": item_id,
                "ShopItemId": shop_item_id,
                "Qty": qty,
                "ByID": by_id,
            }),
            Self::Sell { item_name } => json!({
                "$type": "Grimoire.Botting.Commands.Item.CmdSell, Grimoire",
                "ItemName": item_name,
            }),
            Self::Equip { item_name } => json!({
                "$type": "Grimoire.Botting.Commands.Item.CmdEquip, Grimoire",
                "ItemName": item_name,
            }),
            Self::BankTransfer { item_name, to_bank } => json!({
                "$type": "Grimoire.Botting.Commands.Item.CmdBankTransfer, Grimoire",
                "ItemName": item_name,
                "TransferFromBank": !*to_bank,
            }),
            Self::MapItem { item_id } => json!({
                "$type": "Grimoire.Botting.Commands.Item.CmdMapItem, Grimoire",
                "ItemId": item_id,
            }),
            Self::Whitelist { item_name, action } => json!({
                "$type": "Grimoire.Botting.Commands.Item.CmdWhitelist, Grimoire",
                "Item": item_name,
                "State": *action as i32,
            }),
            Self::AcceptQuest { quest_id } => json!({
                "$type": "Grimoire.Botting.Commands.Quest.CmdAcceptQuest, Grimoire",
                "Quest": {
                    "$type": "Grimoire.Game.Data.Quest, Grimoire",
                    "QuestID": quest_id,
                },
            }),
            Self::CompleteQuest {
                quest_id,
                item_id,
                qty,
            } => json!({
                "$type": "Grimoire.Botting.Commands.Quest.CmdCompleteQuest, Grimoire",
                "Quest": {
                    "$type": "Grimoire.Game.Data.Quest, Grimoire",
                    "QuestID": quest_id,
                    "ItemId": item_id,
                },
                "CompleteTry": qty,
            }),
            Self::AddQuestList { quest_id, item_id } => json!({
                "$type": "Grimoire.Botting.Commands.Quest.CmdAddQuestList, Grimoire",
                "Id": quest_id,
                "ItemId": if *item_id > 0 { Value::String(item_id.to_string()) } else { Value::Null },
            }),
            Self::RemoveQuestList { quest_id } => json!({
                "$type": "Grimoire.Botting.Commands.Quest.CmdRemoveQuestList, Grimoire",
                "Id": quest_id,
            }),
            Self::Delay { ms } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire",
                "Delay": ms,
            }),
            Self::Label { name } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdLabel, Grimoire",
                "Name": name,
            }),
            Self::GotoLabel { name } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdGotoLabel, Grimoire",
                "Label": name,
            }),
            Self::Index { index, op } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdIndex, Grimoire",
                "Index": index,
                "Type": match op { IndexOp::Up => 0, IndexOp::Down => 1, IndexOp::Goto => 2 },
            }),
            Self::Packet {
                packet,
                to_client,
                spam_times,
                delay_ms,
            } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdPacket, Grimoire",
                "Packet": packet,
                "Client": to_client,
                "SpamTimes": spam_times,
                "Delay": delay_ms,
            }),
            Self::Int { name, value, op } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdInt, Grimoire",
                "Int": name,
                "Value": value,
                "type": match op { IntOp::Set => 0, IntOp::Add => 1, IntOp::Sub => 2 },
            }),
            Self::SetVar { name, value } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.Statements.CmdSetVar, Grimoire",
                "Value1": name,
                "Value2": value,
            }),
            Self::Log { text, debug } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdLog, Grimoire",
                "Text": text,
                "Debug": debug,
            }),
            Self::Provoke { enabled } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdProvoke, Grimoire",
                "Set": enabled,
            }),
            Self::SetFPS { fps } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdSetFPS, Grimoire",
                "FPS": fps,
            }),
            Self::Logout => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdLogout, Grimoire",
            }),
            Self::Beep { times } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdBeep, Grimoire",
                "Times": times,
            }),
            Self::GotoPlayer { player_name } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdGotoPlayer, Grimoire",
                "PlayerName": player_name,
            }),
            Self::ClearTemp => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdClearTemp, Grimoire",
            }),
            Self::ClientMessage {
                message,
                is_warning,
            } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdClientMessage, Grimoire",
                "Messages": message,
                "IsWarning": is_warning,
            }),
            Self::LoadMap { swf } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdLoadMap, Grimoire",
                "Swf": swf,
            }),
            Self::LoadBot {
                bot_file_name,
                bot_file_path,
                pass_drop_list,
                pass_skill_preset,
            } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdLoadBot, Grimoire",
                "BotFileName": bot_file_name,
                "BotFilePath": bot_file_path,
                "PassDropList": pass_drop_list,
                "PassSkillPreset": pass_skill_preset,
            }),
            Self::Return => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdReturn, Grimoire",
            }),
            Self::SpecialHandler { zone, mode } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdSpecialHandler, Grimoire",
                "Zone": zone,
                "Mode": match mode { SpecialMode::Start => 0, SpecialMode::Stop => 1, SpecialMode::Switch => 2 },
            }),
            Self::Stop => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdStop, Grimoire",
            }),
            Self::StopWithMessage { message } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdStopBotWithMessage, Grimoire",
                "Message": message,
            }),
            Self::SetBotDelay { delay, from_text } => {
                if *from_text {
                    json!({
                        "$type": "Grimoire.Botting.Commands.Misc.CmdBotDelay2, Grimoire",
                        "Delay": delay,
                    })
                } else {
                    json!({
                        "$type": "Grimoire.Botting.Commands.Misc.CmdBotDelay, Grimoire",
                        "Delay": delay.trim().parse::<i64>().unwrap_or(0),
                    })
                }
            }
            Self::CancelAutoAttack => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdCancelAutoAttack, Grimoire",
            }),
            Self::UseSkillSafe { monster, index, skill, wait, safe_hp, safe_mp } => json!({
                "$type": "Grimoire.Botting.Commands.Combat.CmdUseSkill2, Grimoire",
                "Monster": monster,
                "Skill": skill,
                "Index": index,
                "SafeHp": safe_hp,
                "SafeMp": safe_mp,
                "Wait": wait,
            }),
            Self::JoinRoom { map, room, cell, pad } => json!({
                "$type": "Grimoire.Botting.Commands.Map.CmdJoin2, Grimoire",
                "Map": map,
                "Room": room,
                "Cell": cell,
                "Pad": pad,
            }),
            Self::AcceptQuestVar { quest_id } => json!({
                "$type": "Grimoire.Botting.Commands.Quest.CmdAcceptQuest2, Grimoire",
                "QuestID": quest_id,
            }),
            Self::CompleteQuestVar { quest_id, item_id } => json!({
                "$type": "Grimoire.Botting.Commands.Quest.CmdCompleteQuest2, Grimoire",
                "QuestID": quest_id,
                "ItemID": item_id,
            }),
            Self::Restart => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdRestart, Grimoire",
            }),
            Self::Blank { text } => json!({
                "$type": "Grimoire.Botting.Commands.Misc.CmdBlank3, Grimoire",
                "Text": text,
            }),
            Self::Statement {
                kind,
                value1,
                value2,
            } => json!({
                "$type": format!("Grimoire.Botting.Commands.Misc.Statements.Cmd{kind:?}, Grimoire"),
                "Value1": value1,
                "Value2": value2,
            }),
            Self::Unknown { raw, .. } => raw.clone(),
        }
    }
}

/// Typed interpretation of a step the editor stores as raw JSON. Read the fields from
/// the current object so editing the JSON cannot leave a stale command or trade check.
#[derive(Clone, Debug)]
pub enum ImportedCommand {
    /// `CmdPacket2`: a game message to the server or the game with `{ROOM_ID}`-style
    /// placeholders and `1e<digits>` made a random room number, then waits `Delay`.
    Packet2 {
        packet: String,
        delay_ms: u64,
        to_client: bool,
    },
    /// `CmdPacketlist2`: `mode` 0 stops the repeating message, 1 starts it, anything else
    /// switches it. The message goes to the server every `delay_ms` (never faster than the
    /// engine's floor) until the script stops.
    PacketSpam {
        mode: i32,
        packet: String,
        delay_ms: u64,
    },
    /// A conditional step with client-specific fields such as Tag and Text.
    TargetAuraIsActive {
        aura: String,
    },
    /// `CmdBankSwap`: trades the named inventory item for the named bank item.
    BankSwap {
        bank_item: String,
        inventory_item: String,
    },
    /// A step the original client's own code does nothing for (`CmdBackgroundPacket`,
    /// `CmdToggleProvokeInMap`); `original` is its type name.
    NoOp {
        original: String,
    },
    /// `CmdLoadMapSwf`: loads a map file by path (what `LoadMap` does).
    LoadMapSwf {
        name: String,
    },
    /// `CmdBuy2`: `Buy` with the shop ID as text, which may name a variable.
    Buy2 {
        shop_id: String,
        item_name: String,
        qty: i32,
        by_id: bool,
        item_id: i32,
        shop_item_id: i32,
    },
    /// `CmdLoad2`: `LoadShop` with the shop ID as text, which may name a variable.
    Load2 {
        shop_id: String,
    },
}

impl ImportedCommand {
    fn parse(v: &Value) -> Option<Self> {
        let short = command_name(v);
        Some(match short {
            "CmdPacket2" => Self::Packet2 {
                packet: str_field(v, &["Packet"]),
                delay_ms: int_field(v, &["Delay"], 0).max(0) as u64,
                to_client: bool_field(v, &["Client"], false),
            },
            "CmdPacketlist2" => Self::PacketSpam {
                mode: int_field(v, &["Type"], 0),
                packet: str_field(v, &["Packet"]),
                delay_ms: int_field(v, &["Delay"], 0).max(0) as u64,
            },
            "CmdTargetAuraIsActive" => Self::TargetAuraIsActive {
                aura: str_field(v, &["Value1"]),
            },
            "CmdBankSwap" => Self::BankSwap {
                bank_item: str_field(v, &["BankItemName"]),
                inventory_item: str_field(v, &["InventoryItemName"]),
            },
            "CmdBackgroundPacket" | "CmdToggleProvokeInMap" => Self::NoOp {
                original: short.to_string(),
            },
            "CmdLoadMapSwf" => Self::LoadMapSwf { name: str_field(v, &["Name", "Swf"]) },
            "CmdBuy2" | "CmdBuy" | "CmdBuyFast" => Self::Buy2 {
                shop_id: str_field(v, &["ShopId"]),
                item_name: str_field(v, &["ItemName"]),
                qty: if short == "CmdBuy2" { 1 } else { int_field(v, &["Qty"], 1).max(1) },
                by_id: short != "CmdBuy2" && bool_field(v, &["ByID"], false),
                item_id: int_field(v, &["ItemId"], 0),
                shop_item_id: int_field(v, &["ShopItemId"], 0),
            },
            "CmdLoad2" | "CmdLoad" => Self::Load2 { shop_id: str_field(v, &["ShopId"]) },
            _ => return None,
        })
    }
}

impl fmt::Display for ImportedCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Packet2 { packet, to_client, .. } => {
                let dir = if *to_client { "client" } else { "server" };
                write!(f, "Send {dir} packet: {packet}")
            }
            Self::PacketSpam { mode, packet, delay_ms } => match mode {
                0 => write!(f, "Stop the repeating packet"),
                1 => write!(f, "Repeat packet every {} ms: {packet}", spam_gap_ms(*delay_ms)),
                _ => write!(f, "Switch the repeating packet ({} ms): {packet}", spam_gap_ms(*delay_ms)),
            },
            Self::TargetAuraIsActive { aura } => {
                write!(f, "If the target has the {aura} aura, do the next step")
            }
            Self::BankSwap { bank_item, inventory_item } => {
                write!(f, "Swap inventory item {inventory_item} for bank item {bank_item}")
            }
            Self::NoOp { original } => {
                let name = match original.as_str() {
                    "CmdBackgroundPacket" => "Background packet",
                    "CmdToggleProvokeInMap" => "Toggle provoke in map",
                    _ => original,
                };
                write!(f, "{name} (does nothing)")
            }
            Self::LoadMapSwf { name } => write!(f, "Load map: {name}"),
            Self::Buy2 { shop_id, item_name, qty, .. } => write!(f, "Buy {item_name} x{qty} (shop {shop_id})"),
            Self::Load2 { shop_id } => write!(f, "Load shop {shop_id}"),
        }
    }
}

impl BotCommand {
    pub fn imported(&self) -> Option<ImportedCommand> {
        match self {
            Self::Unknown { raw, .. } => ImportedCommand::parse(raw),
            _ => None,
        }
    }

    pub fn unsupported_type(&self) -> Option<&str> {
        match self {
            Self::Unknown { raw, .. } if self.imported().is_none() => Some(command_name(raw)),
            _ => None,
        }
    }

    pub(crate) fn is_statement(&self) -> bool {
        matches!(self, Self::Statement { .. })
            || matches!(self.imported(), Some(ImportedCommand::TargetAuraIsActive { .. }))
    }
}

fn command_name(v: &Value) -> &str {
    let full = v.get("$type").and_then(Value::as_str).unwrap_or("");
    full.split(',').next().unwrap_or("").rsplit('.').next().unwrap_or("")
}

impl fmt::Display for BotCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kill { monster, hunt } => {
                let verb = if *hunt { "Hunt" } else { "Kill" };
                write!(f, "{verb} {monster}")
            }
            Self::KillFor {
                monster,
                item_name,
                quantity,
                is_temp,
                hunt,
                quest_id,
            } => {
                let verb = if *hunt { "Hunt" } else { "Kill" };
                if *quest_id > 0 {
                    return write!(f, "{verb} {monster} until quest {quest_id} is done");
                }
                let kind = if *is_temp { "temp" } else { "item" };
                write!(f, "{verb} for {kind}: {monster} -> {item_name} x{quantity}")
            }
            Self::ShortHunt {
                map,
                monster,
                item_name,
                quantity,
                ..
            } => {
                write!(
                    f,
                    "Short hunt [{map}]: {monster} -> {item_name} x{quantity}"
                )
            }
            Self::QuestHunt {
                map,
                monster,
                item_name,
                quantity,
                quest_id,
                ..
            } => {
                write!(
                    f,
                    "Quest hunt [{map}] (Q:{quest_id}): {monster} -> {item_name} x{quantity}"
                )
            }
            Self::Attack { monster } => write!(f, "Attack {monster}"),
            Self::UseSkill {
                monster,
                index,
                wait,
                force,
            } => {
                let w = if *wait { " [Wait]" } else { "" };
                let fc = if *force { " [Force]" } else { "" };
                write!(f, "Skill [{monster}]{w}{fc} {index}")
            }
            Self::SkillSet { name } => write!(f, "Skill set: [{name}]"),
            Self::Rest { full } => write!(f, "Rest{}", if *full { " (full)" } else { "" }),
            Self::CancelTarget => write!(f, "Leave combat"),
            Self::Join { map, cell, pad } => write!(f, "Join {map}, {cell}, {pad}"),
            Self::MoveToCell { cell, pad } => write!(f, "Move to cell {cell}, {pad}"),
            Self::Walk { x, y } => write!(f, "Walk to ({x}, {y})"),
            Self::SetSpawn => write!(f, "Set spawn point"),
            Self::Yulgar => write!(f, "Join Yulgar"),
            Self::GetDrop { item_name } => write!(f, "Get drop: {item_name}"),
            Self::ChainAct { action } => match action.shop() {
                Some(shop) => write!(f, "{} at shop {shop}", action.describe()),
                None => f.write_str(&action.describe()),
            },
            Self::LoadShop { shop_id } => write!(f, "Load shop {shop_id}"),
            Self::Buy {
                shop_id,
                item_name,
                qty,
                by_id,
                item_id,
                shop_item_id,
            } => {
                if *by_id {
                    if *qty > 1 {
                        write!(f, "Buy {item_id}:{shop_item_id} x{qty} (shop {shop_id})")
                    } else {
                        write!(f, "Buy {item_id}:{shop_item_id} (shop {shop_id})")
                    }
                } else if *qty > 1 {
                    write!(f, "Buy {item_name} x{qty} (shop {shop_id})")
                } else {
                    write!(f, "Buy {item_name} (shop {shop_id})")
                }
            }
            Self::Sell { item_name } => write!(f, "Sell {item_name}"),
            Self::Equip { item_name } => write!(f, "Equip/Use {item_name}"),
            Self::BankTransfer { item_name, to_bank } => {
                if *to_bank {
                    write!(f, "Transfer to bank: {item_name}")
                } else {
                    write!(f, "Transfer from bank: {item_name}")
                }
            }
            Self::MapItem { item_id } => write!(f, "Get map item {item_id}"),
            Self::Whitelist { item_name, action } => match action {
                WhitelistAction::Add => write!(f, "Add whitelist: {item_name}"),
                WhitelistAction::Remove => write!(f, "Remove whitelist: {item_name}"),
                other => write!(f, "Whitelist: {}", other.label()),
            },
            Self::AcceptQuest { quest_id } => write!(f, "Accept quest {quest_id}"),
            Self::CompleteQuest {
                quest_id,
                item_id,
                qty,
            } => {
                let q_str = if *qty < 0 {
                    "Max".to_string()
                } else {
                    format!("{qty}x")
                };
                if *item_id > 0 {
                    write!(f, "Complete quest [{q_str}]: {quest_id} (item {item_id})")
                } else {
                    write!(f, "Complete quest [{q_str}]: {quest_id}")
                }
            }
            Self::AddQuestList { quest_id, item_id } => {
                if *item_id > 0 {
                    write!(f, "Add quest list: {quest_id} (item {item_id})")
                } else {
                    write!(f, "Add quest list: {quest_id}")
                }
            }
            Self::RemoveQuestList { quest_id } => {
                write!(f, "Remove quest list: {quest_id}")
            }
            Self::Delay { ms } => write!(f, "Delay {ms} ms"),
            Self::Label { name } => write!(f, "[{name}]"),
            Self::GotoLabel { name } => write!(f, "Goto label [{name}]"),
            Self::Index { index, op } => match op {
                IndexOp::Up => write!(f, "Index up: {index}"),
                IndexOp::Down => write!(f, "Index down: {index}"),
                IndexOp::Goto => write!(f, "Goto index: {index}"),
            },
            Self::Packet {
                packet,
                to_client,
                spam_times,
                ..
            } => {
                let dir = if *to_client { "client" } else { "server" };
                if *spam_times > 1 {
                    write!(f, "Send {dir} packet (x{spam_times}): {packet}")
                } else {
                    write!(f, "Send {dir} packet: {packet}")
                }
            }
            Self::Int { name, value, op } => match op {
                IntOp::Set => write!(f, "Int {name} = {value}"),
                IntOp::Add => write!(f, "Int {name} += {value}"),
                IntOp::Sub => write!(f, "Int {name} -= {value}"),
            },
            Self::SetVar { name, value } => write!(f, "Set var [{name}] = {value}"),
            Self::Log { text, debug } => {
                let kind = if *debug { "Debug" } else { "Script" };
                let action = if text.contains("{CLEAR}") {
                    "Clear"
                } else {
                    "Log"
                };
                write!(f, "{action} {kind}: {text}")
            }
            Self::Provoke { enabled } => {
                write!(f, "Provoke {}", if *enabled { "ON" } else { "OFF" })
            }
            Self::SetFPS { fps } => write!(f, "Set FPS: {fps}"),
            Self::Logout => write!(f, "Logout"),
            Self::Beep { times } => write!(f, "Play sound ({times}x)"),
            Self::GotoPlayer { player_name } => write!(f, "Goto player: {player_name}"),
            Self::ClearTemp => write!(f, "Clear TempVar"),
            Self::ClientMessage {
                message,
                is_warning,
            } => {
                let kind = if *is_warning { "warning" } else { "info" };
                write!(f, "Send {kind}: {message}")
            }
            Self::LoadMap { swf } => write!(f, "Load map: {swf}"),
            Self::LoadBot {
                bot_file_name,
                bot_file_path,
                ..
            } => {
                let label = if !bot_file_name.trim().is_empty() {
                    bot_file_name.trim()
                } else {
                    bot_file_path.trim()
                };
                write!(f, "Load bot: {label}")
            }
            Self::Return => write!(f, "Return"),
            Self::SpecialHandler { zone, mode } => {
                let prefix = match mode {
                    SpecialMode::Start => "Special Start",
                    SpecialMode::Stop => "Special Stop",
                    SpecialMode::Switch => "Special Switch",
                };
                write!(f, "{prefix}: {zone}")
            }
            Self::Stop => write!(f, "Stop bot"),
            Self::StopWithMessage { .. } => write!(f, "Stop bot with a message"),
            Self::SetBotDelay { delay, .. } => write!(f, "Set the delay between steps to {delay} ms"),
            Self::CancelAutoAttack => write!(f, "Stop auto attack"),
            Self::UseSkillSafe { monster, index, safe_hp, safe_mp, .. } => {
                let gates: Vec<String> = [("HP", *safe_hp), ("MP", *safe_mp)]
                    .iter()
                    .filter(|(_, gate)| *gate != 100)
                    .map(|(bar, gate)| format!("{bar} is at or under {gate}%"))
                    .collect();
                let gate = if gates.is_empty() {
                    String::new()
                } else {
                    format!(" when {}", gates.join(" and "))
                };
                write!(f, "Use skill {index} on {monster}{gate}")
            }
            Self::JoinRoom { map, room, cell, pad } => {
                let room = if room.trim() == "1e99" { "a random room".to_string() } else { format!("room {room}") };
                write!(f, "Join {map}, {room}, {cell}, {pad}")
            }
            Self::AcceptQuestVar { quest_id } => write!(f, "Accept quest {quest_id}"),
            Self::CompleteQuestVar { quest_id, item_id } => {
                if item_id.trim().is_empty() || item_id.trim() == "0" {
                    write!(f, "Turn in quest {quest_id}")
                } else {
                    write!(f, "Turn in quest {quest_id}, reward {item_id}")
                }
            }
            Self::Restart => write!(f, "Restart bot"),
            Self::Blank { text } => write!(f, "{text}"),
            Self::Statement {
                kind,
                value1,
                value2,
            } => {
                if value2.is_empty() {
                    write!(f, "If {kind:?}: {value1}")
                } else {
                    write!(f, "If {kind:?}: {value1}, {value2}")
                }
            }
            Self::Unknown { raw, .. } => match self.imported() {
                Some(step) => step.fmt(f),
                None => {
                    let name = command_name(raw);
                    match crate::script_library::risk::skipped_on_purpose(name) {
                        Some(what) => write!(f, "Skipped on purpose: {what} ({name})"),
                        None => write!(f, "[Unsupported: {name}]"),
                    }
                }
            },
        }
    }
}

fn str_field(v: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(val) = v.get(*k) {
            if let Some(s) = val.as_str() {
                return s.to_string();
            }
            if let Some(n) = val.as_i64() {
                return n.to_string();
            }
        }
    }
    String::new()
}

fn int_field(v: &Value, keys: &[&str], default: i32) -> i32 {
    for k in keys {
        if let Some(val) = v.get(*k) {
            if let Some(n) = val.as_i64() {
                return n as i32;
            }
            if let Some(s) = val.as_str()
                && let Ok(n) = s.trim().parse::<i32>()
            {
                return n;
            }
        }
    }
    default
}

fn bool_field(v: &Value, keys: &[&str], default: bool) -> bool {
    for k in keys {
        if let Some(val) = v.get(*k)
            && let Some(b) = val.as_bool()
        {
            return b;
        }
    }
    default
}

impl<'de> Deserialize<'de> for BotCommand {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        let short = command_name(&v);

        let cmd = match short {
            "CmdKill" => Self::Kill {
                monster: str_field(&v, &["Monster"]),
                hunt: bool_field(&v, &["Hunt"], false),
            },
            "CmdKillFor" => Self::KillFor {
                monster: str_field(&v, &["Monster"]),
                item_name: str_field(&v, &["ItemName"]),
                quantity: str_field(&v, &["Quantity"]),
                is_temp: int_field(&v, &["ItemType"], 0) == 1,
                hunt: bool_field(&v, &["Hunt"], false),
                quest_id: int_field(&v, &["QuestId", "QID"], 0),
            },
            "CmdShortHunt" => Self::ShortHunt {
                map: str_field(&v, &["Map"]),
                cell: {
                    let c = str_field(&v, &["Cell"]);
                    if c.is_empty() { "Enter".to_string() } else { c }
                },
                pad: {
                    let p = str_field(&v, &["Pad"]);
                    if p.is_empty() { "Spawn".to_string() } else { p }
                },
                monster: str_field(&v, &["Monster"]),
                item_name: str_field(&v, &["ItemName"]),
                quantity: str_field(&v, &["Quantity"]),
                is_temp: int_field(&v, &["ItemType"], 0) == 1,
                delay_after_kill: int_field(&v, &["DelayAfterKill"], 50).max(0) as u64,
            },
            "CmdQuestHunt" => Self::QuestHunt {
                map: str_field(&v, &["Map"]),
                cell: {
                    let c = str_field(&v, &["Cell"]);
                    if c.is_empty() { "Enter".to_string() } else { c }
                },
                pad: {
                    let p = str_field(&v, &["Pad"]);
                    if p.is_empty() { "Spawn".to_string() } else { p }
                },
                monster: str_field(&v, &["Monster"]),
                item_name: str_field(&v, &["ItemName"]),
                quantity: str_field(&v, &["Quantity"]),
                quest_id: int_field(&v, &["QID", "QuestId"], 0),
            },
            "CmdAttack" => Self::Attack {
                monster: str_field(&v, &["Monster"]),
            },
            // A plain skill step can carry the same HP or MP gate as `CmdUseSkill2`; 100 on both
            // means no gate. `Force` has no gated form, so such a step keeps its force.
            "CmdUseSkill"
                if !bool_field(&v, &["Force"], false)
                    && (int_field(&v, &["SafeHp"], 100) != 100
                        || int_field(&v, &["SafeMp"], 100) != 100) =>
            {
                Self::UseSkillSafe {
                    monster: {
                        let m = str_field(&v, &["Monster"]);
                        if m.is_empty() { "*".to_string() } else { m }
                    },
                    index: str_field(&v, &["Index", "Skill"]),
                    skill: str_field(&v, &["Skill"]),
                    wait: bool_field(&v, &["Wait"], false),
                    safe_hp: int_field(&v, &["SafeHp"], 100),
                    safe_mp: int_field(&v, &["SafeMp"], 100),
                }
            }
            "CmdUseSkill" => Self::UseSkill {
                monster: {
                    let m = str_field(&v, &["Monster"]);
                    if m.is_empty() { "*".to_string() } else { m }
                },
                index: str_field(&v, &["Index", "Skill"]),
                wait: bool_field(&v, &["Wait"], false),
                force: bool_field(&v, &["Force"], false),
            },
            "CmdSkillSet" => Self::SkillSet {
                name: str_field(&v, &["Name"]),
            },
            "CmdRest" => Self::Rest {
                full: bool_field(&v, &["Full"], false),
            },
            "CmdCancelTarget" => Self::CancelTarget,
            "CmdCancelAutoAttack" => Self::CancelAutoAttack,
            "CmdUseSkill2" => Self::UseSkillSafe {
                monster: {
                    let m = str_field(&v, &["Monster"]);
                    if m.is_empty() { "*".to_string() } else { m }
                },
                index: str_field(&v, &["Index"]),
                skill: str_field(&v, &["Skill"]),
                wait: bool_field(&v, &["Wait"], false),
                safe_hp: int_field(&v, &["SafeHp"], 100),
                safe_mp: int_field(&v, &["SafeMp"], 100),
            },
            "CmdJoin2" => Self::JoinRoom {
                map: str_field(&v, &["Map"]),
                room: str_field(&v, &["Room"]),
                cell: str_field(&v, &["Cell"]),
                pad: str_field(&v, &["Pad"]),
            },
            "CmdAcceptQuest2" => Self::AcceptQuestVar {
                quest_id: str_field(&v, &["QuestID", "QuestId"]),
            },
            "CmdCompleteQuest2" => Self::CompleteQuestVar {
                quest_id: str_field(&v, &["QuestID", "QuestId"]),
                item_id: str_field(&v, &["ItemID", "ItemId"]),
            },
            "CmdStopBotWithMessage" => Self::StopWithMessage {
                message: str_field(&v, &["Message"]),
            },
            "CmdBotDelay" => Self::SetBotDelay {
                delay: int_field(&v, &["Delay"], 0).to_string(),
                from_text: false,
            },
            "CmdBotDelay2" => Self::SetBotDelay {
                delay: str_field(&v, &["Delay"]),
                from_text: true,
            },
            "CmdPing" => Self::Beep {
                times: int_field(&v, &["Count"], 10).max(1),
            },
            "CmdJoin" => Self::Join {
                map: str_field(&v, &["Map"]),
                cell: {
                    let c = str_field(&v, &["Cell"]);
                    if c.is_empty() { "Enter".to_string() } else { c }
                },
                pad: {
                    let p = str_field(&v, &["Pad"]);
                    if p.is_empty() { "Spawn".to_string() } else { p }
                },
            },
            "CmdMoveToCell" => Self::MoveToCell {
                cell: str_field(&v, &["Cell"]),
                pad: {
                    let p = str_field(&v, &["Pad"]);
                    if p.is_empty() { "Spawn".to_string() } else { p }
                },
            },
            "CmdWalk" => Self::Walk {
                x: int_field(&v, &["X"], 0),
                y: int_field(&v, &["Y"], 0),
            },
            "CmdSetSpawn" => Self::SetSpawn,
            "CmdYulgar" => Self::Yulgar,
            "CmdGetDrop" => Self::GetDrop {
                item_name: str_field(&v, &["ItemName"]),
            },
            // Some files use the old command name with a variable for the shop.
            // Preserve it as text instead of silently falling back to shop zero.
            "CmdLoad" | "CmdBuy" | "CmdBuyFast"
                if v.get("ShopId").and_then(Value::as_str)
                    .is_some_and(|id| id.trim().parse::<i32>().is_err()) =>
            {
                Self::Unknown { type_name: short.to_string(), raw: v }
            }
            "CmdLoad" => Self::LoadShop {
                shop_id: int_field(&v, &["ShopId"], 0),
            },
            "CmdBuy" | "CmdBuyFast" => Self::Buy {
                shop_id: int_field(&v, &["ShopId"], 0),
                item_name: str_field(&v, &["ItemName"]),
                qty: int_field(&v, &["Qty"], 1).max(1),
                by_id: bool_field(&v, &["ByID"], false),
                item_id: int_field(&v, &["ItemId"], 0),
                shop_item_id: int_field(&v, &["ShopItemId"], 0),
            },
            "CmdSell" => Self::Sell {
                item_name: str_field(&v, &["ItemName"]),
            },
            "CmdEquip" => Self::Equip {
                item_name: str_field(&v, &["ItemName"]),
            },
            "CmdBankTransfer" => Self::BankTransfer {
                item_name: str_field(&v, &["ItemName"]),
                to_bank: !bool_field(&v, &["TransferFromBank"], false),
            },
            "CmdMapItem" => Self::MapItem {
                item_id: int_field(&v, &["ItemId"], 0),
            },
            "CmdWhitelist" => {
                let item_name = str_field(&v, &["Item", "ItemName"]);
                let action = WhitelistAction::parse(&v, &item_name);
                Self::Whitelist { item_name, action }
            }
            "CmdAcceptQuest" => {
                let id = v
                    .get("Quest")
                    .map(|q| int_field(q, &["QuestID", "Id"], 0))
                    .unwrap_or_else(|| int_field(&v, &["QuestID", "QuestId", "Id"], 0));
                Self::AcceptQuest { quest_id: id }
            }
            "CmdCompleteQuest" => {
                let id = v
                    .get("Quest")
                    .map(|q| int_field(q, &["QuestID", "Id"], 0))
                    .unwrap_or_else(|| int_field(&v, &["QuestID", "QuestId", "Id"], 0));
                let item_id = v
                    .get("Quest")
                    .map(|q| int_field(q, &["ItemId", "ItemID"], -1))
                    .unwrap_or(-1);
                let qty = int_field(&v, &["CompleteTry"], 1);
                Self::CompleteQuest {
                    quest_id: id,
                    item_id,
                    qty: if qty == 0 { 1 } else { qty },
                }
            }
            "CmdAddQuestList" => Self::AddQuestList {
                quest_id: int_field(&v, &["Id", "QuestID", "QuestId"], 0),
                item_id: int_field(&v, &["ItemId", "ItemID"], -1),
            },
            "CmdRemoveQuestList" => Self::RemoveQuestList {
                quest_id: int_field(&v, &["Id", "QuestID", "QuestId"], 0),
            },
            "CmdDelay" => Self::Delay {
                ms: int_field(&v, &["Delay"], 1000).max(0) as u64,
            },
            "CmdLabel" => Self::Label {
                name: str_field(&v, &["Name"]),
            },
            "CmdGotoLabel" => Self::GotoLabel {
                name: str_field(&v, &["Label"]),
            },
            "CmdIndex" => Self::Index {
                index: int_field(&v, &["Index"], 1),
                op: match int_field(&v, &["Type"], 0) {
                    1 => IndexOp::Down,
                    2 => IndexOp::Goto,
                    _ => IndexOp::Up,
                },
            },
            "CmdPacket" => Self::Packet {
                packet: str_field(&v, &["Packet"]),
                // Some clients write the direction as `ForClient`.
                to_client: bool_field(&v, &["Client"], false)
                    || bool_field(&v, &["ForClient"], false),
                spam_times: int_field(&v, &["SpamTimes"], 1).max(1),
                delay_ms: int_field(&v, &["Delay"], 0).max(0) as u64,
            },
            "CmdInt" => {
                let op = match int_field(&v, &["type"], 0) {
                    1 => IntOp::Add,
                    2 => IntOp::Sub,
                    _ => IntOp::Set,
                };
                let raw_val = int_field(&v, &["Value"], 0);
                let value = if matches!(op, IntOp::Add | IntOp::Sub) && raw_val == 0 {
                    1
                } else {
                    raw_val
                };
                Self::Int {
                    name: str_field(&v, &["Int"]),
                    value,
                    op,
                }
            }
            "CmdSetVar" => Self::SetVar {
                name: str_field(&v, &["Value1"]),
                value: str_field(&v, &["Value2"]),
            },
            "CmdLog" => Self::Log {
                text: str_field(&v, &["Text"]),
                debug: bool_field(&v, &["Debug"], false),
            },
            // `Type` is 1 for on and 0 for off, and a file leaves it out when it is 0.
            "CmdToggleProvoke" if v.get("Set").is_none() => {
                match int_field(&v, &["Type"], 0) {
                    0 => Self::Provoke { enabled: false },
                    1 => Self::Provoke { enabled: true },
                    // Not seen in any script, so its meaning is unknown: named as unsupported.
                    _ => Self::Unknown { type_name: short.to_string(), raw: v },
                }
            }
            "CmdProvoke" | "CmdToggleProvoke" => Self::Provoke {
                enabled: bool_field(&v, &["Set"], true),
            },
            "CmdSetFPS" => Self::SetFPS {
                fps: int_field(&v, &["FPS"], 30),
            },
            "CmdLogout" => Self::Logout,
            "CmdBeep" => Self::Beep {
                times: int_field(&v, &["Times"], 10).max(1),
            },
            "CmdGotoPlayer" => Self::GotoPlayer {
                player_name: str_field(&v, &["PlayerName", "Name"]),
            },
            "CmdClearTemp" => Self::ClearTemp,
            "CmdClientMessage" => Self::ClientMessage {
                message: str_field(&v, &["Messages", "Message"]),
                is_warning: bool_field(&v, &["IsWarning"], false),
            },
            "CmdLoadMap" => Self::LoadMap {
                swf: str_field(&v, &["Swf", "Map", "File"]),
            },
            "CmdLoadBot" => Self::LoadBot {
                bot_file_name: str_field(&v, &["BotFileName", "FileName"]),
                bot_file_path: str_field(&v, &["BotFilePath", "FilePath"]),
                pass_drop_list: bool_field(&v, &["PassDropList"], true),
                pass_skill_preset: bool_field(&v, &["PassSkillPreset"], false),
            },
            "CmdReturn" => Self::Return,
            "CmdSpecialHandler" => Self::SpecialHandler {
                zone: str_field(&v, &["Zone"]),
                mode: match int_field(&v, &["Mode"], 0) {
                    1 => SpecialMode::Stop,
                    2 => SpecialMode::Switch,
                    _ => SpecialMode::Start,
                },
            },
            "CmdStop" => Self::Stop,
            "CmdRestart" => Self::Restart,
            "CmdBlank" | "CmdBlank2" | "CmdBlank3" => Self::Blank {
                text: str_field(&v, &["Text"]),
            },
            other => {
                if let Some(kind) = parse_statement_kind(other) {
                    Self::Statement {
                        kind,
                        value1: str_field(&v, &["Value1"]),
                        value2: str_field(&v, &["Value2"]),
                    }
                } else {
                    Self::Unknown {
                        type_name: other.to_string(),
                        raw: v,
                    }
                }
            }
        };
        Ok(cmd)
    }
}

/// Why text that was picked as a bot is something else, in plain words. `None` when it may be a
/// bot, which then reads (or fails) as one.
fn not_a_bot(text: &str) -> Option<&'static str> {
    let start = text.trim_start();
    if start.is_empty() {
        return Some("the file is empty. Download it again.");
    }
    if start.starts_with('<') {
        return Some(
            "this is a web page saved under a bot's name, so the download did not work. Download the bot again.",
        );
    }
    // A follower preset is JSON too, and would load as a bot with no steps.
    if start.contains("\"SkillList\"")
        && let Ok(Value::Object(o)) = serde_json::from_str::<Value>(start)
        && o.contains_key("SkillList")
        && o.contains_key("Target")
        && !o.contains_key("Commands")
    {
        return Some("this is a Follower (Maid) preset, not a bot. Load it in the Follower window.");
    }
    None
}

/// The time between two sends of a repeating packet: what the step asks for, never under the
/// floor (a game server treats a faster stream as flooding).
pub const MIN_PACKET_SPAM_GAP_MS: u64 = 500;

pub fn spam_gap_ms(asked: u64) -> u64 {
    asked.max(MIN_PACKET_SPAM_GAP_MS)
}

fn parse_statement_kind(name: &str) -> Option<StatementKind> {
    use StatementKind as S;
    Some(match name {
        "CmdInInventory" => S::InInventory,
        "CmdNotInInventory" => S::NotInInventory,
        "CmdInTemp" => S::InTemp,
        "CmdNotInTemp" => S::NotInTemp,
        "CmdInBank" => S::InBank,
        "CmdNotInBank" => S::NotInBank,
        "CmdInBankOrInvent" => S::InBankOrInvent,
        "CmdNotInBankAndInvent" => S::NotInBankAndInvent,
        "CmdInHouse" => S::InHouse,
        "CmdNotInHouse" => S::NotInHouse,
        "CmdEquipped" => S::Equipped,
        "CmdNotEquipped" => S::NotEquipped,
        "CmdIsMaxStack" => S::IsMaxStack,
        "CmdIsNotMaxStack" => S::IsNotMaxStack,
        "CmdItemPickupable" => S::ItemPickupable,
        "CmdItemNotPickupable" => S::ItemNotPickupable,
        "CmdListInInv" => S::ListInInv,
        "CmdMapIs" => S::MapIs,
        "CmdMapIsNot" => S::MapIsNot,
        "CmdCellIs" => S::CellIs,
        "CmdCellIsNot" => S::CellIsNot,
        "CmdQuestInProgress" => S::QuestInProgress,
        "CmdQuestNotInProgress" => S::QuestNotInProgress,
        "CmdQuestCompleted" => S::QuestCompleted,
        "CmdQuestNotCompleted" => S::QuestNotCompleted,
        "CmdQuestCompletedOnce" => S::QuestCompletedOnce,
        "CmdQuestNotCompletedOnce" => S::QuestNotCompletedOnce,
        "CmdQuestAvailable" => S::QuestAvailable,
        "CmdQuestNotAvailable" => S::QuestNotAvailable,
        "CmdMonsterInRoom" => S::MonsterInRoom,
        "CmdMonsterNotInRoom" => S::MonsterNotInRoom,
        "CmdMonsterHealthGreaterThan" => S::MonsterHealthGreaterThan,
        "CmdMonsterHealthLessThan" => S::MonsterHealthLessThan,
        "CmdMonstersGreaterThan" => S::MonstersGreaterThan,
        "CmdMonstersLessThan" => S::MonstersLessThan,
        "CmdSpecialAnims" => S::SpecialAnims,
        "CmdHasTarget" => S::HasTarget,
        "CmdNotHasTarget" => S::NotHasTarget,
        "CmdInCombat" => S::InCombat,
        "CmdNotInCombat" => S::NotInCombat,
        "CmdIsMember" => S::IsMember,
        "CmdIsNotMember" => S::IsNotMember,
        "CmdHealthLessThan" => S::HealthLessThan,
        "CmdHealthGreaterThan" => S::HealthGreaterThan,
        "CmdHealthPercentageGreaterThan" => S::HealthPercentageGreaterThan,
        "CmdHealthPercentageLessThan" => S::HealthPercentageLessThan,
        "CmdTargetHealthGreaterThan" => S::TargetHealthGreaterThan,
        "CmdTargetHealthLessThan" => S::TargetHealthLessThan,
        "CmdTargetHealthBetween" => S::TargetHealthBetween,
        "CmdManaLessThan" => S::ManaLessThan,
        "CmdManaGreaterThan" => S::ManaGreaterThan,
        "CmdGoldGreaterThan" => S::GoldGreaterThan,
        "CmdGoldLessThan" => S::GoldLessThan,
        "CmdLevelGreaterThan" => S::LevelGreaterThan,
        "CmdLevelLessThan" => S::LevelLessThan,
        "CmdLevelIs" => S::LevelIs,
        "CmdFactionRankGreaterThan" => S::FactionRankGreaterThan,
        "CmdFactionRankLessThan" => S::FactionRankLessThan,
        "CmdNameEquals" => S::NameEquals,
        "CmdPlayerInRoom" => S::PlayerInRoom,
        "CmdPlayerNotInRoom" => S::PlayerNotInRoom,
        "CmdPlayerIsInCell" => S::PlayerIsInCell,
        "CmdPlayerIsNotInCell" => S::PlayerIsNotInCell,
        "CmdPlayerIsInMyCell" => S::PlayerIsInMyCell,
        "CmdPlayerIsNotInMyCell" => S::PlayerIsNotInMyCell,
        "CmdPlayersGreaterThan" => S::PlayersGreaterThan,
        "CmdPlayersLessThan" => S::PlayersLessThan,
        "CmdPlayerInMyCellGreaterThan" => S::PlayerInMyCellGreaterThan,
        "CmdPlayerInMyCellLessThan" => S::PlayerInMyCellLessThan,
        "CmdPlayerHPGreaterThan" | "CmdPlayersHPGreaterThan" => S::PlayerHPGreaterThan,
        "CmdPlayerHPLessThan" | "CmdPlayersHPLessThan" => S::PlayerHPLessThan,
        "CmdPlayerAuraEquals" => S::PlayerAuraEquals,
        "CmdPlayerAuraGreaterThan" => S::PlayerAuraGreaterThan,
        "CmdPlayerAuraLessThan" => S::PlayerAuraLessThan,
        "CmdTargetAuraEquals" => S::TargetAuraEquals,
        "CmdTargetAuraGreaterThan" => S::TargetAuraGreaterThan,
        "CmdTargetAuraLessThan" => S::TargetAuraLessThan,
        "CmdTargetAuraDuration" => S::TargetAuraDuration,
        "CmdIntIs" => S::IntIs,
        "CmdIntIsNot" => S::IntIsNot,
        "CmdIntGreaterThan" => S::IntGreaterThan,
        "CmdIntLessThan" => S::IntLessThan,
        "CmdIntEqualInt" => S::IntEqualInt,
        "CmdIntNotEqualInt" => S::IntNotEqualInt,
        "CmdVarEqualVar" => S::VarEqualVar,
        "CmdVarNotEqualVar" => S::VarNotEqualVar,
        "CmdUpdateVar" => S::UpdateVar,
        "CmdTargetHealthNotBetween" => S::TargetHealthNotBetween,
        "CmdTargetAuraIsNotActive" => S::TargetAuraIsNotActive,
        "CmdAvailableMonstersGreaterThan" => S::AvailableMonstersGreaterThan,
        "CmdAvailableMonstersLessThan" => S::AvailableMonstersLessThan,
        "CmdPlayersInCellGreaterThan" => S::PlayersInCellGreaterThan,
        "CmdPlayersInCellLessThan" => S::PlayersInCellLessThan,
        "CmdVisibleMonstersLessThan" => S::MonstersLessThan,
        "CmdVisibleMonstersGreaterThan" => S::MonstersGreaterThan,
        "CmdPlayersInMyCellLessThan" => S::PlayerInMyCellLessThan,
        "CmdPlayersInMyCellGreaterThan" => S::PlayerInMyCellGreaterThan,
        "CmdHasNoTarget" => S::NotHasTarget,
        "CmdNotInBankOrInventory" => S::NotInBankAndInvent,
        "CmdInBankOrInventory" => S::InBankOrInvent,
        _ => return None,
    })
}

/// Path to the persisted custom Bots folder location (shared across Desktop and Android).
pub fn bots_folder_config_path() -> PathBuf {
    crate::options::app_data_dir().join("bots_folder.txt")
}

/// Persistent sandboxed mirror of a user-picked Bots folder (`app_data_dir/custom_bots`),
/// used on Android SAF and macOS App Sandbox where direct picker URIs/paths expire.
pub fn custom_bots_mirror_dir() -> PathBuf {
    crate::options::app_data_dir().join("custom_bots")
}

/// Loads the user-configured Bots folder if it still exists on disk.
pub fn load_saved_bots_folder() -> Option<PathBuf> {
    let raw = std::fs::read_to_string(bots_folder_config_path()).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = PathBuf::from(trimmed);
    path.is_dir().then_some(path)
}

/// Detects bundled/adjacent `bots/` folders across Windows, macOS (`.app`), Linux, and Android.
pub fn detect_default_bots_folder() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        // Windows / Linux release archive: bots/ next to executable
        candidates.push(exe_dir.join("bots"));
        if let Some(parent_dir) = exe_dir.parent() {
            // Linux FHS / AppImage / `~/.local` layout: `<prefix>/share/grimlite-ri/bots`
            candidates.push(parent_dir.join("share").join("grimlite-ri").join("bots"));
            // macOS .app bundle: Contents/Resources/bots and bots/ next to BeastQuest.app
            candidates.push(parent_dir.join("Resources").join("bots"));
            if let Some(app_dir) = parent_dir.parent()
                && let Some(bundle_parent) = app_dir.parent()
            {
                candidates.push(bundle_parent.join("bots"));
            }
        }
    }
    candidates.push(PathBuf::from("bots"));
    candidates.push(crate::options::app_data_dir().join("bots"));

    candidates.into_iter().find(|p| p.is_dir())
}

/// Normalizes a `.gbot` relative path across OS conventions (`\` -> `/`, trims `./` & `../`).
pub fn normalize_gbot_rel_path(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        let s = seg.trim();
        if s.is_empty() || s == "." {
            continue;
        }
        if s == ".." {
            parts.pop();
            continue;
        }
        // Strip Windows drive prefix (e.g. `C:`) when trying relative lookup on non-Windows OS
        if parts.is_empty() && s.len() == 2 && s.as_bytes()[1] == b':' {
            continue;
        }
        parts.push(s);
    }
    parts.join("/")
}

/// Generates candidate relative paths by stripping Grimlite-Li `Bots/` root prefixes.
pub fn gbot_relative_candidates(raw: &str) -> Vec<String> {
    let norm = normalize_gbot_rel_path(raw);
    if norm.is_empty() {
        return Vec::new();
    }
    let mut out = vec![norm.clone()];
    let lower = norm.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("bots/") {
        let idx = norm.len() - rest.len();
        out.push(norm[idx..].to_string());
    } else if let Some(pos) = lower.find("/bots/") {
        out.push(norm[pos + "/bots/".len()..].to_string());
    }
    out
}

/// How many folders deep, and how many files and folders, a search by name looks in each
/// bot folder.
const MAX_SEARCH_DEPTH: usize = 8;
const MAX_SEARCH_ENTRIES: usize = 20_000;

/// Resolves a sub-bot path for `CmdLoadBot` across Windows, macOS, and Android. The path
/// comes from a script, so only a file really inside a known bot folder is ever returned,
/// as its real path.
pub fn resolve_gbot_path(
    file_path: &str,
    file_name: &str,
    current_bot_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(dir) = current_bot_dir {
        roots.push(dir.to_path_buf());
        if let Some(parent) = dir.parent() {
            roots.push(parent.to_path_buf());
        }
    }
    if let Some(saved) = load_saved_bots_folder() {
        roots.push(saved);
    }
    let mirror = custom_bots_mirror_dir();
    if mirror.is_dir() {
        roots.push(mirror);
    }
    if let Some(default_dir) = detect_default_bots_folder() {
        roots.push(default_dir);
    }
    resolve_in(&roots, file_path, file_name)
}

fn resolve_in(roots: &[PathBuf], file_path: &str, file_name: &str) -> Option<PathBuf> {
    use crate::script_library::files::real_path_inside;

    let trimmed = file_path.trim();
    if !trimmed.is_empty() {
        for direct in [PathBuf::from(trimmed), PathBuf::from(trimmed.replace('\\', "/"))] {
            if direct.is_file()
                && let Some(path) = roots.iter().find_map(|root| real_path_inside(root, &direct))
            {
                return Some(path);
            }
        }
    }

    let rel_candidates = gbot_relative_candidates(trimmed);
    for root in roots {
        for rel in &rel_candidates {
            let candidate = root.join(rel);
            if candidate.is_file()
                && let Some(path) = real_path_inside(root, &candidate)
            {
                return Some(path);
            }
        }
    }

    // Fallback: match by filename anywhere inside known bot roots (handles foreign PC paths).
    let target_name = if !file_name.trim().is_empty() {
        Path::new(file_name.trim())
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(file_name.trim())
            .to_string()
    } else {
        let norm = trimmed.replace('\\', "/");
        norm.rsplit('/').next().unwrap_or("").trim().to_string()
    };
    if target_name.is_empty() {
        return None;
    }
    roots.iter().find_map(|root| {
        let mut entries_left = MAX_SEARCH_ENTRIES;
        let found =
            find_file_case_insensitive(root, &target_name, MAX_SEARCH_DEPTH, &mut entries_left)?;
        real_path_inside(root, &found)
    })
}

/// The first file with this name in `dir` or up to `depth` folders below it. Links are
/// skipped, and the search ends once `entries_left` is used up.
fn find_file_case_insensitive(
    dir: &Path,
    target_name: &str,
    depth: usize,
    entries_left: &mut usize,
) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.filter_map(Result::ok) {
        *entries_left = entries_left.checked_sub(1)?;
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            dirs.push(entry.path());
        } else if kind.is_file()
            && entry.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case(target_name))
        {
            return Some(entry.path());
        }
    }
    let depth = depth.checked_sub(1)?;
    dirs.iter().find_map(|sub| find_file_case_insensitive(sub, target_name, depth, entries_left))
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_this_app_does_not_know_survive_a_save() {
        let raw = r#"{"DropDelay":900,"RestIfHp":true,"ExitCombatBeforeRest":false,
            "ExitCombatBeforeQuest":true,"SkipDelayIndexIf":false}"#;
        let saved: Value =
            serde_json::from_str(&BotConfig::from_gbot_json(raw).unwrap().to_gbot_json().unwrap())
                .unwrap();
        assert_eq!(saved["DropDelay"], 900);
        assert_eq!(saved["RestIfHp"], true);
        assert_eq!(saved["ExitCombatBeforeRest"], false);
        assert_eq!(saved["ExitCombatBeforeQuest"], true);
        assert_eq!(saved["SkipDelayIndexIf"], false);
    }

    #[test]
    fn second_names_of_known_conditions_are_conditions() {
        use StatementKind as S;
        for (name, kind) in [
            ("CmdInBankOrInventory", S::InBankOrInvent),
            ("CmdNotInBankOrInventory", S::NotInBankAndInvent),
            ("CmdHasNoTarget", S::NotHasTarget),
            ("CmdPlayersInMyCellGreaterThan", S::PlayerInMyCellGreaterThan),
            ("CmdPlayersInMyCellLessThan", S::PlayerInMyCellLessThan),
            ("CmdVisibleMonstersGreaterThan", S::MonstersGreaterThan),
            ("CmdVisibleMonstersLessThan", S::MonstersLessThan),
            ("CmdTargetHealthNotBetween", S::TargetHealthNotBetween),
            ("CmdTargetAuraIsNotActive", S::TargetAuraIsNotActive),
            ("CmdAvailableMonstersGreaterThan", S::AvailableMonstersGreaterThan),
            ("CmdAvailableMonstersLessThan", S::AvailableMonstersLessThan),
            ("CmdPlayersInCellGreaterThan", S::PlayersInCellGreaterThan),
            ("CmdPlayersInCellLessThan", S::PlayersInCellLessThan),
        ] {
            assert_eq!(parse_statement_kind(name), Some(kind), "{name}");
        }
    }

    #[test]
    fn curly_quotes_match_straight_ones() {
        assert!(same_name("Hero\u{2019}s \u{201C}Blade\u{201D}", "hero's \"blade\""));
        assert!(!same_name("Heros", "Hero's"));
    }

    use super::*;

    #[test]
    fn parses_grimlite_li_gbot_json() {
        let sample = r#"{
            "$type": "Grimoire.Botting.Configuration, Grimoire",
            "Author": "Questwalker",
            "Description": "Sample farm",
            "Commands": {
                "$type": "System.Collections.Generic.List`1[[Grimoire.Botting.IBotCommand, Grimoire]], mscorlib",
                "$values": [
                    { "$type": "Grimoire.Botting.Commands.Map.CmdJoin, Grimoire", "Map": "greenguardwest-9999", "Cell": "West4", "Pad": "Left" },
                    { "$type": "Grimoire.Botting.Commands.Misc.CmdLabel, Grimoire", "Name": "LOOP" },
                    { "$type": "Grimoire.Botting.Commands.Combat.CmdKill, Grimoire", "Monster": "Frogzard" },
                    { "$type": "Grimoire.Botting.Commands.Misc.Statements.CmdNotInInventory, Grimoire", "Value1": "Frogzard Tooth", "Value2": "10" },
                    { "$type": "Grimoire.Botting.Commands.Misc.CmdGotoLabel, Grimoire", "Label": "LOOP" }
                ]
            },
            "Drops": {
                "$values": ["Frogzard Tooth"]
            }
        }"#;
        let cfg = BotConfig::from_gbot_json(sample).expect("parse .gbot");
        assert_eq!(cfg.author, "Questwalker");
        assert_eq!(cfg.commands.len(), 5);
        assert_eq!(cfg.drops, vec!["Frogzard Tooth"]);
        assert!(matches!(cfg.commands[0], BotCommand::Join { .. }));
        assert!(matches!(
            cfg.commands[3],
            BotCommand::Statement {
                kind: StatementKind::NotInInventory,
                ..
            }
        ));

        // Round-trip serialize -> deserialize
        let exported = cfg.to_gbot_json().expect("serialize .gbot");
        let reparsed = BotConfig::from_gbot_json(&exported).expect("reparse .gbot");
        assert_eq!(reparsed.commands.len(), 5);
        assert_eq!(reparsed.drops, vec!["Frogzard Tooth"]);
    }

    #[test]
    fn parses_equipped_statements() {
        let sample = r#"{
            "$type": "Grimoire.Botting.Configuration, Grimoire",
            "Commands": {
                "$type": "System.Collections.Generic.List`1[[Grimoire.Botting.IBotCommand, Grimoire]], mscorlib",
                "$values": [
                    { "$type": "Grimoire.Botting.Commands.Misc.Statements.CmdEquipped, Grimoire", "Value1": "Chaos Avenger", "Value2": "" },
                    { "$type": "Grimoire.Botting.Commands.Misc.Statements.CmdNotEquipped, Grimoire", "Value1": "Scroll of Life Steal", "Value2": "" }
                ]
            }
        }"#;
        let cfg = BotConfig::from_gbot_json(sample).expect("parse equipped statements");
        assert_eq!(cfg.commands.len(), 2);
        assert!(matches!(
            &cfg.commands[0],
            BotCommand::Statement {
                kind: StatementKind::Equipped,
                value1,
                ..
            } if value1 == "Chaos Avenger"
        ));
        assert!(matches!(
            &cfg.commands[1],
            BotCommand::Statement {
                kind: StatementKind::NotEquipped,
                value1,
                ..
            } if value1 == "Scroll of Life Steal"
        ));
    }

    #[test]
    fn parses_all_extended_statements() {
        let names = [
            "CmdInHouse",
            "CmdNotInHouse",
            "CmdIsMaxStack",
            "CmdIsNotMaxStack",
            "CmdItemPickupable",
            "CmdItemNotPickupable",
            "CmdListInInv",
            "CmdQuestAvailable",
            "CmdQuestNotAvailable",
            "CmdMonsterHealthGreaterThan",
            "CmdMonsterHealthLessThan",
            "CmdMonstersGreaterThan",
            "CmdMonstersLessThan",
            "CmdSpecialAnims",
            "CmdInCombat",
            "CmdNotInCombat",
            "CmdIsMember",
            "CmdIsNotMember",
            "CmdTargetHealthGreaterThan",
            "CmdTargetHealthLessThan",
            "CmdTargetHealthBetween",
            "CmdLevelIs",
            "CmdFactionRankGreaterThan",
            "CmdFactionRankLessThan",
            "CmdPlayerInRoom",
            "CmdPlayerNotInRoom",
            "CmdPlayerIsInCell",
            "CmdPlayerIsNotInCell",
            "CmdPlayerIsInMyCell",
            "CmdPlayerIsNotInMyCell",
            "CmdPlayersGreaterThan",
            "CmdPlayersLessThan",
            "CmdPlayerInMyCellGreaterThan",
            "CmdPlayerInMyCellLessThan",
            "CmdPlayerHPGreaterThan",
            "CmdPlayerHPLessThan",
            "CmdPlayerAuraEquals",
            "CmdPlayerAuraGreaterThan",
            "CmdPlayerAuraLessThan",
            "CmdTargetAuraEquals",
            "CmdTargetAuraGreaterThan",
            "CmdTargetAuraLessThan",
            "CmdTargetAuraDuration",
            "CmdUpdateVar",
        ];
        for name in names {
            assert!(
                parse_statement_kind(name).is_some(),
                "missing parser mapping for {name}"
            );
        }
    }

    #[test]
    fn parses_and_serializes_boosts() {
        let sample = r#"{
            "$type": "Grimoire.Botting.Configuration, Grimoire",
            "Boosts": {
                "$type": "System.Collections.Generic.List`1[[Grimoire.Game.Data.InventoryItem, Grimoire]], mscorlib",
                "$values": [
                    {
                        "$type": "Grimoire.Game.Data.InventoryItem, Grimoire",
                        "ItemID": 27555,
                        "sName": "DAILY XP Boost! (1 hr)",
                        "sType": "ServerUse"
                    },
                    {
                        "$type": "Grimoire.Game.Data.InventoryItem, Grimoire",
                        "ItemID": 27556,
                        "sName": "Class Points Boost! (1 hr)"
                    }
                ]
            }
        }"#;
        let cfg = BotConfig::from_gbot_json(sample).expect("parse boosts");
        assert_eq!(
            cfg.boosts,
            vec![
                BoostEntry {
                    id: 27555,
                    name: "DAILY XP Boost! (1 hr)".to_string(),
                },
                BoostEntry {
                    id: 27556,
                    name: "Class Points Boost! (1 hr)".to_string(),
                },
            ]
        );

        let serialized = cfg.to_gbot_json().expect("serialize boosts");
        let reparsed = BotConfig::from_gbot_json(&serialized).expect("reparse boosts");
        assert_eq!(reparsed.boosts, cfg.boosts);
    }

    #[test]
    fn parses_and_serializes_load_bot_and_return() {
        let sample = r#"{
            "$type": "Grimoire.Botting.Configuration, Grimoire",
            "Commands": {
                "$type": "System.Collections.Generic.List`1[[Grimoire.Botting.IBotCommand, Grimoire]], mscorlib",
                "$values": [
                    {
                        "$type": "Grimoire.Botting.Commands.Misc.CmdLoadBot, Grimoire",
                        "BotFileName": "06 - The lovers embrace.gbot",
                        "BotFilePath": "Bots\\Arcana\\06 - The lovers embrace.gbot",
                        "PassDropList": true,
                        "PassSkillPreset": true
                    },
                    {
                        "$type": "Grimoire.Botting.Commands.Misc.CmdReturn, Grimoire"
                    }
                ]
            }
        }"#;
        let cfg = BotConfig::from_gbot_json(sample).expect("parse load bot and return");
        assert_eq!(cfg.commands.len(), 2);
        assert!(matches!(
            &cfg.commands[0],
            BotCommand::LoadBot {
                bot_file_name,
                bot_file_path,
                pass_drop_list: true,
                pass_skill_preset: true,
            } if bot_file_name == "06 - The lovers embrace.gbot"
                && bot_file_path == "Bots\\Arcana\\06 - The lovers embrace.gbot"
        ));
        assert!(matches!(cfg.commands[1], BotCommand::Return));

        let serialized = cfg.to_gbot_json().expect("serialize load bot and return");
        let reparsed = BotConfig::from_gbot_json(&serialized).expect("reparse load bot");
        assert_eq!(reparsed.commands.len(), 2);
        assert!(matches!(reparsed.commands[1], BotCommand::Return));
    }

    #[test]
    fn resolves_windows_style_gbot_paths_cross_platform() {
        let cands = gbot_relative_candidates(r"..\Bots\Arcana\06 - Sub.gbot");
        assert_eq!(
            cands,
            vec![
                "Bots/Arcana/06 - Sub.gbot".to_string(),
                "Arcana/06 - Sub.gbot".to_string(),
            ]
        );
    }

    #[test]
    fn older_skill_entries_with_a_percent_in_safe_health_read() {
        let raw = r#"{"Skills":{"$values":[
            {"Text":"2: S","Index":"2","Type":1,"SafeHealth":80,"SafeMp":true},
            {"Text":"3: S","Index":"3","Type":1,"SType":0,"SafeHealth":true,"SafeValue":40,"IsSafeMp":false},
            {"Text":"4: S","Index":"4","Type":2,"SafeHealth":0,"SafeMp":false}
        ]}}"#;
        let cfg = BotConfig::from_gbot_json(raw).unwrap();
        let s = &cfg.skills;
        assert_eq!((s[0].safe_value, s[0].is_safe_mp, s[0].safe_health), (80, true, false));
        assert_eq!((s[1].safe_value, s[1].is_safe_mp, s[1].safe_health), (40, false, true));
        assert_eq!((s[2].safe_value, s[2].is_safe_mp), (0, false));
    }

    #[test]
    fn trailing_commas_are_read_and_text_inside_strings_is_kept() {
        let raw = "{\"Commands\":{\"$values\":[\n {\"$type\":\"Grimoire.Botting.Commands.Misc.CmdLog, Grimoire\",\"Text\":\"a,}b,]\",},\n]},}";
        let cfg = BotConfig::from_gbot_json(raw).unwrap();
        assert!(matches!(&cfg.commands[0], BotCommand::Log { text, .. } if text == "a,}b,]"));
        assert!(BotConfig::from_gbot_json("{\"Commands\": [1 2]}").is_err());
    }

    /// A fresh folder with a `bots` folder in it.
    fn search_dir(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("bq-gbot-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bots")).unwrap();
        let dir = dir.canonicalize().unwrap();
        let bots = dir.join("bots");
        (dir, bots)
    }

    #[test]
    fn a_full_path_outside_the_bot_folders_is_not_opened() {
        let (dir, bots) = search_dir("outside");
        let outside = dir.join("child.gbot");
        std::fs::write(&outside, "{}").unwrap();
        let roots = [bots.clone()];
        let full = outside.to_str().unwrap();
        assert_eq!(resolve_in(&roots, full, "child.gbot"), None);
        assert_eq!(resolve_in(&roots, "../child.gbot", ""), None);

        // The same name inside the bot folder is what the script gets, by either kind of path.
        std::fs::create_dir(bots.join("sub")).unwrap();
        let inside = bots.join("sub/child.gbot");
        std::fs::write(&inside, "{}").unwrap();
        assert_eq!(resolve_in(&roots, full, "child.gbot"), Some(inside.clone()));
        assert_eq!(resolve_in(&roots, inside.to_str().unwrap(), ""), Some(inside));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_does_not_lead_out_of_the_bot_folders() {
        use std::os::unix::fs::symlink;
        let (dir, bots) = search_dir("link");
        std::fs::create_dir(dir.join("private")).unwrap();
        let outside = dir.join("private/child.gbot");
        std::fs::write(&outside, "{}").unwrap();
        symlink(dir.join("private"), bots.join("linked")).unwrap();
        symlink(&outside, bots.join("other.gbot")).unwrap();
        let roots = [bots.clone()];
        assert_eq!(resolve_in(&roots, "linked/child.gbot", ""), None);
        assert_eq!(resolve_in(&roots, bots.join("other.gbot").to_str().unwrap(), ""), None);
        let mut left = 100;
        assert_eq!(find_file_case_insensitive(&bots, "child.gbot", 8, &mut left), None);
        assert_eq!(find_file_case_insensitive(&bots, "other.gbot", 8, &mut left), None);

        // A bot folder that is itself a link still works.
        symlink(dir.join("private"), dir.join("my-bots")).unwrap();
        assert_eq!(resolve_in(&[dir.join("my-bots")], "child.gbot", ""), Some(outside));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_search_by_name_ends_at_its_depth_and_entry_limits() {
        let (dir, bots) = search_dir("limits");
        let mut deep = bots.clone();
        for level in 1..=MAX_SEARCH_DEPTH + 1 {
            deep.push("d");
            std::fs::create_dir(&deep).unwrap();
            std::fs::write(deep.join(format!("at{level}.gbot")), "{}").unwrap();
        }
        let roots = [bots.clone()];
        let last = format!("AT{MAX_SEARCH_DEPTH}.gbot");
        assert!(resolve_in(&roots, "", &last).is_some());
        assert_eq!(resolve_in(&roots, "", &format!("at{}.gbot", MAX_SEARCH_DEPTH + 1)), None);

        // `at2.gbot` is the last of four entries: d, then at1 and d, then at2 (with a third d).
        let find = |mut left: usize| find_file_case_insensitive(&bots, "at2.gbot", 8, &mut left);
        assert!(find(5).is_some());
        assert_eq!(find(3), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
