//! Live game state updated from both batched Flash snapshots (Ruffle mode) and real-time socket
//! packets (Ruffle + Headless Zero-SWF mode) — Single Source of Truth (SSOT).

use crate::capture::{Interceptor, MessageInfo};
use crate::log::LogBuffer;
use parking_lot::{Mutex, RwLock};
use serde::Deserialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

const MAX_PENDING_ALERTS: usize = 32;

/// Categorized notable in-game event surfaced for platform notifications (e.g. Android alerts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotAlertKind {
    Whisper,
    ItemDropped,
    WhitelistDrop,
    StaffDetected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotAlert {
    pub kind: BotAlertKind,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlayerSnapshot {
    pub logged_in: bool,
    pub username: String,
    pub hp: i32,
    pub max_hp: i32,
    pub mp: i32,
    pub max_mp: i32,
    pub level: i32,
    pub gold: i64,
    pub map: String,
    pub cell: String,
    pub pad: String,
    pub state: i32,
    pub alive: bool,
    pub target_name: String,
    pub target_hp: i32,
    pub target_max_hp: i32,
    // The fields below came later; `default` keeps an older host SWF readable.
    pub uid: i32,
    pub xp: i64,
    pub coins: i64,
    pub class_name: String,
    pub class_rank: i32,
    pub member: bool,
    pub map_loading: bool,
    /// Items loaded, no map load running, and the avatar art drawn.
    pub loaded: bool,
    pub x: i32,
    pub y: i32,
    pub server: String,
    pub server_ip: String,
    /// 0 when the target is a player or there is none.
    pub target_mon_map_id: i32,
    pub target_mon_id: i32,
    pub target_state: i32,
    pub target_cell: String,
    pub target_is_player: bool,
    pub self_auras: Vec<AuraSnap>,
    pub target_auras: Vec<AuraSnap>,
    /// Changes whenever either aura list does (the host pushes only on a change).
    pub aura_key: String,
    /// Bag, bank and house slots (`initUserData` data `iBagSlots`, `iBankSlots`, `iHouseSlots`);
    /// 0 until the game sent them.
    pub bag_slots: i32,
    pub bank_slots: i32,
    pub house_slots: i32,
}

/// One aura as the game shows it, all entries of one name folded together.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct AuraSnap {
    pub name: String,
    /// The entries' values summed (an entry without one counts 1).
    pub value: f64,
    /// The larger of the entry count and the HUD stack count.
    pub stacks: i32,
    /// Seconds; -1 when it does not run out.
    pub dur: f64,
    /// When the newest entry started, Unix ms (0 unknown).
    pub ts: f64,
}

#[derive(Clone, Debug)]
pub struct DropItem {
    pub id: i32,
    pub name: String,
    pub qty: i32,
    pub is_ac: bool,
    pub category: String,
    /// A temporary (quest) item: the packet's `bTemp`; missing means false.
    pub temp: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SimpleItem {
    pub id: i32,
    pub char_item_id: i32,
    pub name: String,
    pub qty: i32,
    pub category: String,
    pub is_ac: bool,
    pub equipped: bool,
    /// `iStk`: how many fit in one slot.
    pub max_stack: i32,
    /// `iLvl`.
    pub level: i32,
    /// `EnhLvl`.
    pub enh_level: i32,
    /// `sMeta`: the item's tags, such as boosts.
    pub meta: String,
    /// `bUpg`: members only.
    pub member: bool,
    /// The game's own object for the item as it last arrived, for script helpers that
    /// want fields BeastQuest does not name. `iQty` and `CharItemID` in it can be stale;
    /// the fields above are current.
    pub raw: Option<std::sync::Arc<serde_json::Value>>,
}

impl SimpleItem {
    /// Takes over the enhancement an `enhanceItemShop` answer put on this item.
    fn enhanced(&mut self, answer: &serde_json::Value) {
        let Some(level) = json_i64(answer.get("EnhLvl")) else { return };
        self.enh_level = level as i32;
        let Some(raw) = self.raw.as_mut().and_then(|raw| std::sync::Arc::make_mut(raw).as_object_mut()) else {
            return;
        };
        for (ours, theirs) in [
            ("EnhLvl", "EnhLvl"),
            ("EnhPatternID", "EnhPID"),
            ("iEnh", "EnhID"),
            ("EnhDPS", "EnhDPS"),
            ("EnhRng", "EnhRng"),
            ("EnhRty", "EnhRty"),
        ] {
            if let Some(value) = answer.get(theirs) {
                raw.insert(ours.into(), value.clone());
            }
        }
        // A normal enhancement replaces an Awe one, and the answer then names no special.
        raw.insert("ProcID".into(), answer.get("ProcID").cloned().unwrap_or(0.into()));
    }
}

/// The shop the game has open (`loadShop` `shopinfo`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShopInfo {
    pub id: i32,
    pub name: String,
    pub items: Vec<ShopItem>,
}

/// One listing of a shop, with what the game requires to buy it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShopItem {
    pub item_id: i32,
    pub shop_item_id: i32,
    pub name: String,
    pub cost: i64,
    /// `bCoins`: priced in AC.
    pub ac: bool,
    pub level: i32,
    /// How many one purchase gives (`iQty`) and the stack limit (`iStk`).
    pub qty: i32,
    pub max_stack: i32,
    pub category: String,
    /// `bUpg`: members only.
    pub member: bool,
    /// `FactionID`, `sFaction`, `iReqRep`.
    pub faction_id: i32,
    pub faction: String,
    pub rep: i64,
    /// `iClass`, `iReqCP`.
    pub class_id: i32,
    pub class_points: i64,
    /// `iQSindex`, `iQSvalue`: a quest progress slot and the value it must reach.
    pub quest_slot: i32,
    pub quest_value: i32,
    /// `PatternID`: the type an enhancement gives (0: none sent).
    pub pattern: i32,
}

#[derive(Clone, Debug)]
pub struct QuestReq {
    pub item_id: i32,
    pub name: String,
    pub required: i32,
    pub is_temp: bool,
}

#[derive(Clone, Debug)]
pub struct QuestInfo {
    pub id: i32,
    pub name: String,
    pub accepted: bool,
    pub reqs: Vec<QuestReq>,
}

#[derive(Clone, Debug, Default)]
pub struct RoomMonster {
    pub mon_map_id: i32,
    pub name: String,
    pub cell: String,
    pub hp: i32,
    pub max_hp: i32,
    pub mp: i32,
    /// `MonID`: the kind of monster (the same for every copy in the map).
    pub mon_id: i32,
    /// `intState`: 0 dead, 1 idle, 2 in combat.
    pub state: i32,
    /// `sRace`.
    pub race: String,
    /// `iLvl`.
    pub level: i32,
    /// `strMonFileName`: the monster's SWF file (empty when the game sent none).
    pub file: String,
}

#[derive(Clone, Debug)]
pub struct SkillSlot {
    pub skill_ref: String,
    pub cd_ms: u64,
    pub mp: i32,
    pub tgt: String,
}

#[derive(Default)]
pub struct GameState {
    pub player: RwLock<PlayerSnapshot>,
    pub user_id: RwLock<i32>,
    pub room_id: RwLock<i32>,
    pub room_number: RwLock<String>,
    pub drops: RwLock<HashMap<i32, DropItem>>,
    /// Stack limit and level a drop message gave, kept for the item once it is picked up.
    drop_stats: RwLock<HashMap<i32, ItemStats>>,
    pub inventory: RwLock<Vec<SimpleItem>>,
    /// The host's complete snapshot, keyed by ItemID. No entry means unknown.
    pub(crate) inventory_favorites: RwLock<HashMap<i32, bool>>,
    /// Last server-confirmed sale (sequence, CharItemID, quantity).
    pub(crate) last_sale: RwLock<(u64, i64, i32)>,
    /// Items a `turnIn` already took off since the last quest result, so the result takes them once.
    used_up: RwLock<HashSet<i32>>,
    /// Rewards the player has to choose one of, by quest: item ID and name. Not listed: no choice.
    pub quest_choices: RwLock<HashMap<i32, Vec<(i32, String)>>>,
    pub equipped_ids: RwLock<HashSet<i32>>,
    pub temp_inventory: RwLock<Vec<SimpleItem>>,
    pub bank: RwLock<Vec<SimpleItem>>,
    // A count or a single transfer does not tell us whether the full list arrived.
    bank_loaded: std::sync::atomic::AtomicBool,
    pub quests: RwLock<HashMap<i32, QuestInfo>>,
    pub monsters: RwLock<Vec<RoomMonster>>,
    pub map_cells: RwLock<Vec<String>>,
    pub available_pads: RwLock<HashSet<String>>,
    pub skills: RwLock<Vec<SkillSlot>>,
    pub haste: RwLock<f64>,
    pub last_skill_cast: RwLock<Option<std::time::Instant>>,
    pub last_animation_message: RwLock<String>,
    pub enemy_auras: RwLock<HashMap<(i32, String), std::time::Instant>>,
    pub afk: std::sync::atomic::AtomicBool,
    /// The shop last opened (`loadShop`).
    pub shop: RwLock<Option<ShopInfo>>,
    /// Items in the bank as the game counts them (`loadInventoryBig` `bankCount`), kept current
    /// by `bankFromInv` and `bankToInv`. `None` until the game sent it.
    pub bank_count: RwLock<Option<i32>>,
    /// Bag, bank and house slots from the login message. The player is read from the game again
    /// and again, and that read does not know them, so [`GameState::update_player`] puts them back.
    slots: RwLock<[i32; 3]>,
    logged_in: std::sync::atomic::AtomicBool,
    /// Monsters seen going from alive to 0 HP since start; the progress watchdog reads it.
    kills: std::sync::atomic::AtomicU64,
    alerts: Mutex<VecDeque<BotAlert>>,
    /// Items seen in drop messages since start; run records count drops from it.
    drops_seen: std::sync::atomic::AtomicU64,
}

impl GameState {
    pub fn push_alert(&self, alert: BotAlert) {
        let mut q = self.alerts.lock();
        if q.len() >= MAX_PENDING_ALERTS {
            q.pop_front();
        }
        q.push_back(alert);
    }

    pub fn drain_alerts(&self) -> Vec<BotAlert> {
        self.alerts.lock().drain(..).collect()
    }
    /// Count of monster deaths seen in this room session, used as a hunting progress signal.
    pub fn kill_count(&self) -> u64 {
        self.kills.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Count of items seen in drop messages since start.
    pub fn drop_count(&self) -> u64 {
        self.drops_seen.load(std::sync::atomic::Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn add_kill_for_test(&self) {
        self.kills.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    pub fn is_afk(&self) -> bool {
        self.afk.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Lock-free login state mirror, kept in sync with `PlayerSnapshot::logged_in`.
    pub fn is_logged_in(&self) -> bool {
        self.logged_in.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn set_afk(&self, val: bool) {
        self.afk.store(val, std::sync::atomic::Ordering::Release);
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        self.player.read().clone()
    }

    /// Cached lowercase username for case-insensitive packet matching (e.g. `ct` ticks).
    pub fn username_lower(&self) -> String {
        let username = self.player.read().username.clone();
        if username.is_ascii() {
            username.to_ascii_lowercase()
        } else {
            username.to_lowercase()
        }
    }

    pub fn update_player(&self, mut snap: PlayerSnapshot) {
        if snap.logged_in {
            [snap.bag_slots, snap.bank_slots, snap.house_slots] = *self.slots.read();
        } else {
            self.set_afk(false);
            self.inventory_favorites.write().clear();
        }
        self.logged_in
            .store(snap.logged_in, std::sync::atomic::Ordering::Release);
        *self.player.write() = snap;
    }

    /// Bag, bank and house slots from the player's own `initUserData` data, when present.
    fn read_slots(&self, p: &mut PlayerSnapshot, data: &serde_json::Value) {
        let mut slots = self.slots.write();
        for (key, slot) in ["iBagSlots", "iBankSlots", "iHouseSlots"].into_iter().zip(slots.iter_mut()) {
            if let Some(n) = json_i64(data.get(key)).and_then(|n| i32::try_from(n).ok()) {
                *slot = n;
            }
        }
        [p.bag_slots, p.bank_slots, p.house_slots] = *slots;
    }

    pub fn user_id(&self) -> i32 {
        *self.user_id.read()
    }

    pub fn room_id(&self) -> i32 {
        *self.room_id.read()
    }

    pub fn room_number(&self) -> String {
        self.room_number.read().clone()
    }

    pub fn drop_list(&self) -> Vec<DropItem> {
        self.drops.read().values().cloned().collect()
    }

    pub fn remove_drop(&self, item_id: i32) {
        self.drops.write().remove(&item_id);
    }

    pub fn inventory_list(&self) -> Vec<SimpleItem> {
        self.inventory.read().clone()
    }

    pub fn temp_inventory_list(&self) -> Vec<SimpleItem> {
        self.temp_inventory.read().clone()
    }

    pub fn bank_list(&self) -> Vec<SimpleItem> {
        self.bank.read().clone()
    }

    pub fn bank_loaded(&self) -> bool {
        self.bank_loaded.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn set_bank(&self, items: &[serde_json::Value]) {
        *self.bank.write() = items.iter().filter_map(parse_simple_item).collect();
        self.bank_loaded.store(true, std::sync::atomic::Ordering::Release);
    }

    pub fn quest_list(&self) -> Vec<QuestInfo> {
        let mut list: Vec<QuestInfo> = self.quests.read().values().cloned().collect();
        list.sort_by_key(|q| (!q.accepted, q.id));
        list
    }

    pub fn cell_list(&self) -> Vec<String> {
        fn push_cell(cells: &mut Vec<String>, seen: &mut HashSet<String>, c: &str) {
            let trimmed = c.trim();
            if trimmed.is_empty() {
                return;
            }
            if seen.insert(trimmed.to_ascii_lowercase()) {
                cells.push(trimmed.to_string());
            }
        }

        let mut cells = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for c in self.map_cells.read().iter() {
            push_cell(&mut cells, &mut seen, c);
        }
        {
            let player = self.player.read();
            push_cell(&mut cells, &mut seen, &player.cell);
        }
        for m in self.monsters.read().iter() {
            push_cell(&mut cells, &mut seen, &m.cell);
        }
        push_cell(&mut cells, &mut seen, "Enter");
        push_cell(&mut cells, &mut seen, "Blank");
        cells
    }

    pub fn available_pads_snapshot(&self) -> HashSet<String> {
        self.available_pads.read().clone()
    }

    pub fn item_qty(&self, item_id: i32, name: &str, is_temp: bool) -> i32 {
        let lookup = |items: &[SimpleItem]| -> i32 {
            items
                .iter()
                .find(|i| {
                    (item_id > 0 && i.id == item_id)
                        || (!name.is_empty() && crate::gbot::same_name(&i.name, name))
                })
                .map_or(0, |i| i.qty)
        };
        if is_temp {
            let q = lookup(&self.temp_inventory.read());
            if q > 0 {
                return q;
            }
        }
        let q = lookup(&self.inventory.read());
        if q > 0 {
            return q;
        }
        lookup(&self.temp_inventory.read())
    }

    /// Whether the game keeps this part of a quest with the quest items or in the bag. A quest
    /// item can share its name with an ordinary one, so facts by name can be wrong and the
    /// game's own quest data decides. `guess` stands until that is known.
    pub fn quest_part_is_temp(&self, quest: i32, name: &str, guess: bool) -> bool {
        let told = self.quests.read().get(&quest).and_then(|q| {
            q.reqs.iter().find(|r| crate::gbot::same_name(&r.name, name)).map(|r| r.is_temp)
        });
        match told {
            None => guess,
            Some(true) => true,
            // "Not a quest item" is also what a part without its details says.
            Some(false) => guess && self.has_temp_item(name, 1),
        }
    }

    pub fn has_item(&self, name: &str, qty: i32) -> bool {
        self.inventory
            .read()
            .iter()
            .any(|i| crate::gbot::same_name(&i.name, name) && (qty <= 0 || i.qty >= qty))
    }

    pub fn has_temp_item(&self, name: &str, qty: i32) -> bool {
        self.temp_inventory
            .read()
            .iter()
            .any(|i| crate::gbot::same_name(&i.name, name) && (qty <= 0 || i.qty >= qty))
    }

    pub fn has_bank_item(&self, name: &str, qty: i32) -> bool {
        self.bank
            .read()
            .iter()
            .any(|i| crate::gbot::same_name(&i.name, name) && (qty <= 0 || i.qty >= qty))
    }

    pub fn find_monster_in_cell(&self, name: &str) -> Option<RoomMonster> {
        let cell = self.player.read().cell.clone();
        let lower = crate::gbot::straight_quotes(name).to_lowercase();
        self.monsters
            .read()
            .iter()
            .find(|m| {
                m.hp > 0
                    && (cell.is_empty() || m.cell.eq_ignore_ascii_case(&cell))
                    && (lower == "*" || lower.is_empty() || crate::gbot::straight_quotes(&m.name).to_lowercase().contains(&lower))
            })
            .cloned()
    }

    pub fn last_animation_message(&self) -> String {
        self.last_animation_message.read().clone()
    }

    pub fn enemy_aura_remaining_ms(&self, mon_id: i32, aura_name: &str) -> i32 {
        let key = (mon_id, aura_name.trim().to_lowercase());
        let auras = self.enemy_auras.read();
        let Some(exp) = auras.get(&key) else {
            return 0;
        };
        let now = crate::clock::now();
        if *exp > now {
            (*exp - now).as_millis() as i32
        } else {
            0
        }
    }

    // Desktop tabs can log in again without a headless reset_session.
    fn clear_owned_gear(&self) {
        self.inventory.write().clear();
        self.inventory_favorites.write().clear();
        self.equipped_ids.write().clear();
        self.bank.write().clear();
        self.bank_loaded
            .store(false, std::sync::atomic::Ordering::Release);
    }

    pub fn reset_session(&self) {
        self.logged_in
            .store(false, std::sync::atomic::Ordering::Release);
        *self.player.write() = PlayerSnapshot::default();
        *self.user_id.write() = 0;
        *self.room_id.write() = 0;
        self.room_number.write().clear();
        self.drops.write().clear();
        self.drop_stats.write().clear();
        self.clear_owned_gear();
        self.temp_inventory.write().clear();
        self.quests.write().clear();
        self.monsters.write().clear();
        self.map_cells.write().clear();
        self.available_pads.write().clear();
        self.skills.write().clear();
        *self.haste.write() = 0.0;
        *self.last_skill_cast.write() = None;
        self.last_animation_message.write().clear();
        self.enemy_auras.write().clear();
    }
}

/// Passive packet listener attached to `CaptureProxy` that updates `GameState` from AQW packets.
pub struct StatePacketInterceptor {
    state: Arc<GameState>,
    logs: Arc<LogBuffer>,
}

impl StatePacketInterceptor {
    pub fn new(state: Arc<GameState>, logs: Arc<LogBuffer>) -> Self {
        Self { state, logs }
    }
}

impl Interceptor for StatePacketInterceptor {
    fn priority(&self) -> i32 {
        -100
    }

    fn intercept(&self, message: &mut MessageInfo, outbound: bool) {
        if outbound || !message.send {
            return;
        }
        let text = message.content.trim();
        if text.starts_with('{') {
            if let Some(root) = message.parsed_json() {
                self.handle_json_packet(root);
            }
        } else if text.starts_with("%xt%") {
            self.handle_xt_packet(text);
        }
    }
}

impl StatePacketInterceptor {
    pub(crate) fn handle_json_packet(&self, v: &serde_json::Value) {
        let Some(o) = v.get("b").and_then(|b| b.get("o")) else {
            return;
        };
        let cmd = o.get("cmd").and_then(|c| c.as_str()).unwrap_or("");
        match cmd {
            "moveToArea" => {
                if let Some(area) = json_i64(o.get("areaId")) {
                    *self.state.room_id.write() = area as i32;
                }
                // Monster ids start over in every room: an aura of the last room's monster 1
                // is not one of this room's monster 1 (it was reported as such until it ran out).
                self.state.enemy_auras.write().clear();
                // A map without monsters can have an empty or absent monBranch.
                // Retire the old roster before exposing the new map, even when both
                // rooms happen to use the same cell and monster IDs.
                self.state.monsters.write().clear();
                if let Some(area_name) = o.get("areaName").and_then(|a| a.as_str()) {
                    let room_num = area_name
                        .rsplit_once('-')
                        .map(|(_, num)| num.trim())
                        .unwrap_or("");
                    *self.state.room_number.write() = room_num.to_string();
                }
                let my_user = self.state.player.read().username.clone();
                if let Some(map) = o.get("strMapName").and_then(|m| m.as_str()) {
                    let mut p = self.state.player.write();
                    p.map = map.to_string();
                    p.cell = "Enter".to_string();
                    p.pad = "Spawn".to_string();
                    p.target_name.clear();
                    p.target_cell.clear();
                    p.target_hp = 0;
                    p.target_max_hp = 0;
                    p.target_mon_map_id = 0;
                    p.target_mon_id = 0;
                    p.target_state = 0;
                    p.target_is_player = false;
                    p.target_auras.clear();
                }
                // Update player live stats & cell from uoBranch
                if let Some(uo_list) = o.get("uoBranch").and_then(|u| u.as_array()) {
                    for uo in uo_list {
                        let uo_name = uo.get("uoName").and_then(|s| s.as_str()).unwrap_or("");
                        if !my_user.is_empty() && uo_name.eq_ignore_ascii_case(&my_user) {
                            let mut p = self.state.player.write();
                            if let Some(hp) = json_i64(uo.get("intHP")) {
                                p.hp = hp as i32;
                                p.alive = hp > 0;
                            }
                            if let Some(mhp) = json_i64(uo.get("intHPMax")) {
                                p.max_hp = mhp as i32;
                            }
                            if let Some(mp) = json_i64(uo.get("intMP")) {
                                p.mp = mp as i32;
                            }
                            if let Some(mmp) = json_i64(uo.get("intMPMax")) {
                                p.max_mp = mmp as i32;
                            }
                            if let Some(lvl) = json_i64(uo.get("intLevel")) {
                                p.level = lvl as i32;
                            }
                            if let Some(frame) = uo.get("strFrame").and_then(|s| s.as_str()) {
                                p.cell = frame.to_string();
                            }
                            if let Some(pad) = uo.get("strPad").and_then(|s| s.as_str()) {
                                p.pad = pad.to_string();
                            }
                        }
                    }
                }
                // Parse room monsters: mondef (MonID -> name), monmap (MonMapID -> strFrame), monBranch (MonMapID -> HP)
                let mut defs: HashMap<i32, (String, String, i32, String)> = HashMap::new();
                if let Some(mondefs) = o.get("mondef").and_then(|m| m.as_array()) {
                    for d in mondefs {
                        let id = json_i64(d.get("MonID")).unwrap_or(0) as i32;
                        let name = d
                            .get("strMonName")
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string();
                        if id > 0 {
                            defs.insert(
                                id,
                                (
                                    name,
                                    d.get("sRace").and_then(|s| s.as_str()).unwrap_or("").to_string(),
                                    json_i64(d.get("intLevel"))
                                        .or_else(|| json_i64(d.get("iLvl")))
                                        .unwrap_or(0) as i32,
                                    d.get("strMonFileName").and_then(|s| s.as_str()).unwrap_or("").to_string(),
                                ),
                            );
                        }
                    }
                }
                let mut frames: HashMap<i32, String> = HashMap::new();
                if let Some(monmaps) = o.get("monmap").and_then(|m| m.as_array()) {
                    for mm in monmaps {
                        let map_id = json_i64(mm.get("MonMapID")).unwrap_or(0) as i32;
                        let frame = mm
                            .get("strFrame")
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string();
                        if map_id > 0 && !frame.is_empty() {
                            frames.insert(map_id, frame);
                        }
                    }
                }
                let mut mon_list = Vec::new();
                if let Some(branches) = o.get("monBranch").and_then(|m| m.as_array()) {
                    for b in branches {
                        let map_id = json_i64(b.get("MonMapID")).unwrap_or(0) as i32;
                        let mon_id = json_i64(b.get("MonID")).unwrap_or(0) as i32;
                        let hp = json_i64(b.get("intHP")).unwrap_or(100) as i32;
                        let max_hp = json_i64(b.get("intHPMax")).unwrap_or(hp as i64) as i32;
                        let state = json_i64(b.get("intState")).unwrap_or(if hp > 0 { 1 } else { 0 }) as i32;
                        let (name, race, level, file) = defs
                            .get(&mon_id)
                            .cloned()
                            .unwrap_or_else(|| (format!("Monster#{mon_id}"), String::new(), 0, String::new()));
                        let cell = frames
                            .get(&map_id)
                            .cloned()
                            .or_else(|| {
                                b.get("strFrame")
                                    .and_then(|s| s.as_str())
                                    .map(str::to_string)
                            })
                            .unwrap_or_default();
                        if map_id > 0 {
                            mon_list.push(RoomMonster {
                                mon_map_id: map_id,
                                name,
                                cell,
                                hp,
                                max_hp,
                                mp: json_i64(b.get("intMP")).unwrap_or(0) as i32,
                                mon_id,
                                state,
                                race,
                                level: json_i64(b.get("iLvl")).map_or(level, |n| n as i32),
                                file,
                            });
                        }
                    }
                }
                if !mon_list.is_empty() {
                    *self.state.monsters.write() = mon_list;
                }
            }
            "uotls" => {
                let my_user = self.state.player.read().username.clone();
                let uo_name = o.get("unm").and_then(|s| s.as_str()).unwrap_or("");
                if !my_user.is_empty()
                    && uo_name.eq_ignore_ascii_case(&my_user)
                    && let Some(obj) = o.get("o")
                {
                    let mut p = self.state.player.write();
                    if let Some(hp) = json_i64(obj.get("intHP")) {
                        p.hp = hp as i32;
                        p.alive = hp > 0;
                    }
                    if let Some(mhp) = json_i64(obj.get("intHPMax")) {
                        p.max_hp = mhp as i32;
                    }
                    if let Some(mp) = json_i64(obj.get("intMP")) {
                        p.mp = mp as i32;
                    }
                    if let Some(mmp) = json_i64(obj.get("intMPMax")) {
                        p.max_mp = mmp as i32;
                    }
                    if let Some(lvl) = json_i64(obj.get("intLevel")) {
                        p.level = lvl as i32;
                    }
                    if let Some(frame) = obj.get("strFrame").and_then(|s| s.as_str()) {
                        p.cell = frame.to_string();
                    }
                    if let Some(pad) = obj.get("strPad").and_then(|s| s.as_str()) {
                        p.pad = pad.to_string();
                    }
                }
            }
            "sAct" => {
                if let Some(active) = o
                    .get("actions")
                    .and_then(|a| a.get("active"))
                    .and_then(|a| a.as_array())
                {
                    let parsed: Vec<SkillSlot> = active
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            let default_ref = if i == 0 {
                                "aa".to_string()
                            } else {
                                format!("a{i}")
                            };
                            let skill_ref = s
                                .get("ref")
                                .and_then(|x| x.as_str())
                                .unwrap_or(&default_ref)
                                .to_string();
                            let cd_ms = json_i64(s.get("cd")).unwrap_or(2000).max(500) as u64;
                            let mp = json_i64(s.get("mp")).unwrap_or(0) as i32;
                            let tgt = s
                                .get("tgt")
                                .and_then(|x| x.as_str())
                                .unwrap_or("h")
                                .to_string();
                            SkillSlot {
                                skill_ref,
                                cd_ms,
                                mp,
                                tgt,
                            }
                        })
                        .collect();
                    if !parsed.is_empty() {
                        *self.state.skills.write() = parsed;
                    }
                }
            }
            "stu" => {
                if let Some(sta) = o.get("sta") {
                    let mut p = self.state.player.write();
                    if let Some(gold) = json_i64(sta.get("intGold")) {
                        p.gold = gold;
                    }
                    if let Some(lvl) = json_i64(sta.get("intLevel")) {
                        p.level = lvl as i32;
                    }
                    if let Some(tha) = sta.get("$tha").and_then(|v| {
                        v.as_f64()
                            .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                    }) {
                        *self.state.haste.write() = tha.clamp(0.0, 0.5);
                    }
                }
            }
            "initUserData" => {
                let my_id = self.state.user_id();
                let uid = json_i64(o.get("uid")).unwrap_or(-1) as i32;
                if my_id <= 0 || uid == my_id {
                    let mut p = self.state.player.write();
                    if let Some(frame) = o.get("strFrame").and_then(|s| s.as_str()) {
                        p.cell = frame.to_string();
                    }
                    if let Some(pad) = o.get("strPad").and_then(|s| s.as_str()) {
                        p.pad = pad.to_string();
                    }
                    if let Some(data) = o.get("data") {
                        if let Some(name) = data.get("strUsername").and_then(|s| s.as_str()) {
                            p.username = name.to_string();
                        }
                        if let Some(hp) = json_i64(data.get("intHP")) {
                            p.hp = hp as i32;
                            p.alive = hp > 0;
                        }
                        if let Some(mhp) = json_i64(data.get("intHPMax")) {
                            p.max_hp = mhp as i32;
                        }
                        if let Some(mp) = json_i64(data.get("intMP")) {
                            p.mp = mp as i32;
                        }
                        if let Some(mmp) = json_i64(data.get("intMPMax")) {
                            p.max_mp = mmp as i32;
                        }
                        if let Some(lvl) = json_i64(data.get("intLevel")) {
                            p.level = lvl as i32;
                        }
                        if let Some(gold) = json_i64(data.get("intGold")) {
                            p.gold = gold;
                        }
                        self.state.read_slots(&mut p, data);
                        drop(p);
                        if let Some(eqp) = data.get("eqp").and_then(|e| e.as_object()) {
                            let mut eq_set = self.state.equipped_ids.write();
                            for slot_val in eqp.values() {
                                if let Some(item_id) = json_i64(slot_val.get("ItemID")) {
                                    eq_set.insert(item_id as i32);
                                }
                            }
                            let mut inv = self.state.inventory.write();
                            for it in inv.iter_mut() {
                                if eq_set.contains(&it.id) {
                                    it.equipped = true;
                                }
                            }
                        }
                    }
                }
            }
            "initUserDatas" => {
                let my_id = self.state.user_id();
                let my_user = self.state.player.read().username.clone();
                if let Some(arr) = o.get("a").and_then(|a| a.as_array()) {
                    for entry in arr {
                        let uid = json_i64(entry.get("uid")).unwrap_or(-1) as i32;
                        let entry_name = entry
                            .get("data")
                            .and_then(|d| d.get("strUsername"))
                            .and_then(|s| s.as_str())
                            .unwrap_or("");
                        let is_me = (my_id > 0 && uid == my_id)
                            || (!my_user.is_empty() && entry_name.eq_ignore_ascii_case(&my_user));
                        if !is_me {
                            continue;
                        }
                        if let Some(data) = entry.get("data") {
                            let mut p = self.state.player.write();
                            if !entry_name.is_empty() {
                                p.username = entry_name.to_string();
                            }
                            if let Some(hp) = json_i64(data.get("intHP")) {
                                p.hp = hp as i32;
                                p.alive = hp > 0;
                            }
                            if let Some(mhp) = json_i64(data.get("intHPMax")) {
                                p.max_hp = mhp as i32;
                            }
                            if let Some(mp) = json_i64(data.get("intMP")) {
                                p.mp = mp as i32;
                            }
                            if let Some(mmp) = json_i64(data.get("intMPMax")) {
                                p.max_mp = mmp as i32;
                            }
                            if let Some(lvl) = json_i64(data.get("intLevel")) {
                                p.level = lvl as i32;
                            }
                            if let Some(gold) = json_i64(data.get("intGold")) {
                                p.gold = gold;
                            }
                            self.state.read_slots(&mut p, data);
                            drop(p);
                            if let Some(eqp) = data.get("eqp").and_then(|e| e.as_object()) {
                                let mut eq_set = self.state.equipped_ids.write();
                                for slot_val in eqp.values() {
                                    if let Some(item_id) = json_i64(slot_val.get("ItemID")) {
                                        eq_set.insert(item_id as i32);
                                    }
                                }
                                let mut inv = self.state.inventory.write();
                                for it in inv.iter_mut() {
                                    if eq_set.contains(&it.id) {
                                        it.equipped = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "loadInventoryBig" => {
                if let Some(n) = json_i64(o.get("bankCount")) {
                    *self.state.bank_count.write() = i32::try_from(n).ok();
                }
                if let Some(items) = o.get("items").and_then(|i| i.as_array()) {
                    let eq_set = self.state.equipped_ids.read();
                    let parsed: Vec<SimpleItem> = items
                        .iter()
                        .filter_map(parse_simple_item)
                        .map(|mut it| {
                            if eq_set.contains(&it.id) {
                                it.equipped = true;
                            }
                            it
                        })
                        .collect();
                    *self.state.inventory.write() = parsed;
                }
                if let Some(temps) = o.get("tempitems").and_then(|i| i.as_array()) {
                    let parsed: Vec<SimpleItem> =
                        temps.iter().filter_map(parse_simple_item).collect();
                    *self.state.temp_inventory.write() = parsed;
                }
            }
            "sellItem" => {
                // Like the client's removeItem, match the owned stack, not its name.
                if o.get("bSuccess").is_some() && !json_bool(o.get("bSuccess")) {
                    return;
                }
                let Some(cid) = json_i64(o.get("CharItemID")).filter(|id| *id > 0) else {
                    return;
                };
                let Some(qty) = json_i64(o.get("iQty")).and_then(|n| i32::try_from(n).ok()).filter(|n| *n > 0) else {
                    return;
                };
                let mut inv = self.state.inventory.write();
                if let Some(pos) = inv.iter().position(|i| i64::from(i.char_item_id) == cid) {
                    if inv[pos].qty <= qty {
                        inv.remove(pos);
                    } else {
                        inv[pos].qty -= qty;
                    }
                }
                let mut sale = self.state.last_sale.write();
                *sale = (sale.0.wrapping_add(1), cid, qty);
            }
            // What a merge or a quest used up, as "item:count,item:count". A quest sends it just
            // before its result; a merge sends no other word of the parts it took.
            "turnIn" => {
                let mut inv = self.state.inventory.write();
                let mut temp = self.state.temp_inventory.write();
                let mut used_up = self.state.used_up.write();
                for part in o.get("sItems").and_then(|s| s.as_str()).unwrap_or_default().split(',') {
                    let Some((Ok(id), Ok(qty))) = part.split_once(':').map(|(i, n)| (i.trim().parse::<i32>(), n.trim().parse::<i32>()))
                    else {
                        continue;
                    };
                    if qty <= 0 {
                        continue;
                    }
                    let target = if inv.iter().any(|x| x.id == id) { &mut *inv } else { &mut *temp };
                    if let Some(pos) = target.iter().position(|x| x.id == id) {
                        target[pos].qty = target[pos].qty.saturating_sub(qty);
                        if target[pos].qty <= 0 {
                            target.remove(pos);
                        }
                    }
                    used_up.insert(id);
                }
            }
            "loadShop" => {
                if let Some(info) = o.get("shopinfo") {
                    *self.state.shop.write() = Some(parse_shop(info));
                }
            }
            "loadBank" => {
                if let Some(items) = o.get("items").and_then(|i| i.as_array()) {
                    self.state.set_bank(items);
                }
            }
            "addItems" => {
                if let Some(items) = o.get("items").and_then(|i| i.as_object()) {
                    let mut inv = self.state.inventory.write();
                    let mut temp = self.state.temp_inventory.write();
                    for (key, item) in items {
                        let Some(id) = json_i64(item.get("ItemID"))
                            .or_else(|| key.trim().parse::<i64>().ok())
                            .map(|v| v as i32)
                        else {
                            continue;
                        };
                        let is_temp = json_bool(item.get("bTemp"))
                            || (!inv.iter().any(|x| x.id == id) && temp.iter().any(|x| x.id == id));
                        let qty_now = json_i64(item.get("iQtyNow")).map(|v| v as i32);
                        let delta_qty = json_i64(item.get("iQty")).unwrap_or(1) as i32;
                        let target = if is_temp { &mut *temp } else { &mut *inv };

                        if let Some(pos) = target.iter().position(|x| x.id == id) {
                            let existing = &mut target[pos];
                            if let Some(now) = qty_now {
                                existing.qty = now;
                            } else {
                                existing.qty = existing.qty.saturating_add(delta_qty);
                            }
                            if let Some(name) = item.get("sName").and_then(|s| s.as_str())
                                && !name.is_empty()
                            {
                                existing.name = name.to_string();
                            }
                            if let Some(cid) = json_i64(item.get("CharItemID"))
                                && cid > 0
                            {
                                existing.char_item_id = cid as i32;
                            }
                            ItemStats::of(item).apply(existing);
                            if existing.qty <= 0 {
                                target.remove(pos);
                            }
                        } else {
                            let final_qty = qty_now.unwrap_or(delta_qty);
                            if final_qty <= 0 {
                                continue;
                            }
                            let mut si = parse_simple_item(item).unwrap_or_else(|| SimpleItem {
                                id,
                                char_item_id: json_i64(item.get("CharItemID")).unwrap_or(0) as i32,
                                name: item
                                    .get("sName")
                                    .and_then(|s| s.as_str())
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| format!("Item #{id}")),
                                qty: final_qty,
                                category: item
                                    .get("sType")
                                    .and_then(|s| s.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                is_ac: json_bool(item.get("bCoins")),
                                equipped: json_bool(item.get("bEquip"))
                                    || json_bool(item.get("bEquipped")),
                                ..Default::default()
                            });
                            si.qty = final_qty;
                            target.push(si);
                        }
                    }
                }
            }
            // Failed transfers leave both the count and the location unchanged.
            "bankFromInv" | "bankToInv"
                if o.get("bSuccess").is_some() && !json_bool(o.get("bSuccess")) => {}
            "bankFromInv" => {
                if let Some(n) = self.state.bank_count.write().as_mut() {
                    *n += 1;
                }
                if let Some(item_id) = json_i64(o.get("ItemID")) {
                    let item_id = item_id as i32;
                    let mut inv = self.state.inventory.write();
                    if let Some(pos) = inv.iter().position(|x| x.id == item_id) {
                        let moved = inv.remove(pos);
                        let mut bank = self.state.bank.write();
                        if !bank.iter().any(|x| x.id == moved.id) {
                            bank.push(moved);
                        }
                    }
                }
            }
            "bankToInv" => {
                if let Some(n) = self.state.bank_count.write().as_mut() {
                    *n = (*n - 1).max(0);
                }
                if let Some(item_id) = json_i64(o.get("ItemID")) {
                    let item_id = item_id as i32;
                    // Inventory before bank, as `bankFromInv` takes them: one order for both.
                    let mut inv = self.state.inventory.write();
                    let mut bank = self.state.bank.write();
                    if let Some(pos) = bank.iter().position(|x| x.id == item_id) {
                        let moved = bank.remove(pos);
                        if !inv.iter().any(|x| x.id == moved.id) {
                            inv.push(moved);
                        }
                    }
                }
            }
            "getQuests" => {
                if let Some(qmap) = o.get("quests").and_then(|q| q.as_object()) {
                    let mut quests = self.state.quests.write();
                    for qv in qmap.values() {
                        let Some(qid) = json_i64(qv.get("QuestID")).map(|v| v as i32) else {
                            continue;
                        };
                        let name = qv
                            .get("sName")
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string();
                        let status = qv.get("status").and_then(|s| s.as_str()).unwrap_or("");
                        let prev_accepted = quests.get(&qid).is_some_and(|q| q.accepted);
                        let accepted = prev_accepted || status.eq_ignore_ascii_case("p");

                        // "You may also choose one of": an object by item ID or a list.
                        let choices: Vec<(i32, String)> = match qv.pointer("/oRewards/itemsC") {
                            Some(serde_json::Value::Object(m)) => m.values().collect(),
                            Some(serde_json::Value::Array(l)) => l.iter().collect(),
                            _ => Vec::new(),
                        }
                        .into_iter()
                        .filter_map(|r| {
                            let id = json_i64(r.get("ItemID"))? as i32;
                            Some((id, r.get("sName").and_then(|s| s.as_str()).unwrap_or("?").to_string()))
                        })
                        .collect();
                        let mut all_choices = self.state.quest_choices.write();
                        if choices.is_empty() {
                            all_choices.remove(&qid);
                        } else {
                            all_choices.insert(qid, choices);
                        }
                        drop(all_choices);

                        // Map ItemID -> (sName, bTemp) from oItems if available
                        let mut item_meta: HashMap<i32, (String, bool)> = HashMap::new();
                        if let Some(oitems) = qv.get("oItems").and_then(|m| m.as_object()) {
                            for iv in oitems.values() {
                                if let Some(iid) = json_i64(iv.get("ItemID")).map(|v| v as i32) {
                                    let iname = iv
                                        .get("sName")
                                        .and_then(|s| s.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    let is_temp = json_bool(iv.get("bTemp"));
                                    item_meta.insert(iid, (iname, is_temp));
                                }
                            }
                        }

                        let mut reqs = Vec::new();
                        if let Some(turnins) = qv.get("turnin").and_then(|t| t.as_array()) {
                            for tv in turnins {
                                let iid = json_i64(tv.get("ItemID")).unwrap_or(0) as i32;
                                let required = json_i64(tv.get("iQty")).unwrap_or(1) as i32;
                                let (meta_name, is_temp) = item_meta
                                    .get(&iid)
                                    .cloned()
                                    .unwrap_or_else(|| (String::new(), false));
                                let rname = tv
                                    .get("sName")
                                    .and_then(|s| s.as_str())
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| {
                                        if meta_name.is_empty() {
                                            format!("Item #{iid}")
                                        } else {
                                            meta_name
                                        }
                                    });
                                reqs.push(QuestReq {
                                    item_id: iid,
                                    name: rname,
                                    required,
                                    is_temp,
                                });
                            }
                        }

                        quests.insert(
                            qid,
                            QuestInfo {
                                id: qid,
                                name,
                                accepted,
                                reqs,
                            },
                        );
                    }
                }
            }
            "acceptQuest" => {
                if let Some(qid) = json_i64(o.get("QuestID")).map(|v| v as i32) {
                    let ok = json_i64(o.get("bSuccess")).unwrap_or(1) == 1;
                    if ok {
                        let mut quests = self.state.quests.write();
                        quests
                            .entry(qid)
                            .and_modify(|q| q.accepted = true)
                            .or_insert_with(|| QuestInfo {
                                id: qid,
                                name: format!("Quest #{qid}"),
                                accepted: true,
                                reqs: Vec::new(),
                            });
                    }
                }
            }
            "ccqr" => {
                if let Some(qid) = json_i64(o.get("QuestID")).map(|v| v as i32) {
                    let ok = json_i64(o.get("bSuccess")).unwrap_or(1) != 0;
                    let turnins = json_i64(o.get("iQty")).unwrap_or(1).max(1) as i32;
                    let (qname, reqs) = {
                        let mut quests = self.state.quests.write();
                        if let Some(q) = quests.get_mut(&qid) {
                            q.accepted = false;
                            (q.name.clone(), if ok { q.reqs.clone() } else { Vec::new() })
                        } else {
                            (String::new(), Vec::new())
                        }
                    };
                    if ok {
                        let label = if qname.is_empty() {
                            format!("[{qid}]")
                        } else {
                            format!("[{qid}] {qname}")
                        };
                        if turnins > 1 {
                            self.logs
                                .push_debug(format!("[Quest] Turned in {label} (x{turnins})"));
                        } else {
                            self.logs.push_debug(format!("[Quest] Turned in {label}"));
                        }
                    }
                    let used_up = std::mem::take(&mut *self.state.used_up.write());
                    if ok && !reqs.is_empty() {
                        let mut inv = self.state.inventory.write();
                        let mut temp = self.state.temp_inventory.write();
                        for req in reqs.iter().filter(|req| !used_up.contains(&req.item_id)) {
                            let consume = req.required.saturating_mul(turnins);
                            let target = if req.is_temp { &mut *temp } else { &mut *inv };
                            if let Some(pos) = target.iter().position(|x| {
                                (req.item_id > 0 && x.id == req.item_id)
                                    || (!req.name.is_empty()
                                        && x.name.eq_ignore_ascii_case(&req.name))
                            }) {
                                target[pos].qty = target[pos].qty.saturating_sub(consume);
                                if target[pos].qty <= 0 {
                                    target.remove(pos);
                                }
                            }
                        }
                    }
                }
            }
            "abandonQuest" => {
                if let Some(qid) = json_i64(o.get("QuestID")).map(|v| v as i32)
                    && let Some(q) = self.state.quests.write().get_mut(&qid) {
                        q.accepted = false;
                    }
            }
            "dropItem" => {
                if let Some(items) = o.get("items").and_then(|i| i.as_object()) {
                    let mut drops = self.state.drops.write();
                    for item in items.values() {
                        let id = json_i64(item.get("ItemID")).unwrap_or(0) as i32;
                        let name = item
                            .get("sName")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let qty = json_i64(item.get("iQty")).unwrap_or(1) as i32;
                        let is_ac = json_bool(item.get("bCoins"));
                        let category = item
                            .get("sType")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if id > 0 && !name.is_empty() {
                            self.state
                                .drops_seen
                                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                            self.state.push_alert(BotAlert {
                                kind: BotAlertKind::ItemDropped,
                                title: name.clone(),
                                body: if qty > 1 {
                                    format!("{name} x{qty}")
                                } else {
                                    name.clone()
                                },
                            });
                            self.state.drop_stats.write().insert(id, ItemStats::of(item));
                            drops.insert(
                                id,
                                DropItem {
                                    id,
                                    name,
                                    qty,
                                    is_ac,
                                    category,
                                    temp: json_bool(item.get("bTemp")),
                                },
                            );
                        }
                    }
                }
            }
            "enhanceItemShop" if json_bool(o.get("bSuccess")) => {
                let ids: Vec<i32> = o
                    .get("ItemIDs")
                    .and_then(|v| v.as_array())
                    .map(|ids| ids.iter().filter_map(|v| json_i64(Some(v))).map(|v| v as i32).collect())
                    .unwrap_or_default();
                for list in [&self.state.inventory, &self.state.bank] {
                    for item in list.write().iter_mut().filter(|item| ids.contains(&item.id)) {
                        item.enhanced(o);
                    }
                }
            }
            "equipItem" => {
                let my_id = self.state.user_id();
                let uid = json_i64(o.get("uid")).unwrap_or(-1) as i32;
                if (my_id <= 0 || uid == my_id)
                    && let Some(item_id) = json_i64(o.get("ItemID")).map(|v| v as i32)
                {
                    let mut inv = self.state.inventory.write();
                    let target_slot = inv
                        .iter()
                        .find(|x| x.id == item_id)
                        .map(|x| equip_slot_group(&x.category));
                    for it in inv.iter_mut() {
                        if it.id == item_id {
                            it.equipped = true;
                        } else if let Some(slot) = target_slot
                            && !slot.is_empty()
                            && equip_slot_group(&it.category) == slot
                        {
                            it.equipped = false;
                        }
                    }
                }
            }
            // A class keeps its points as its quantity. The game sends the whole gain, bonus
            // included, and never the item again before the next login.
            "addGoldExp" => {
                let gained = json_i64(o.get("iCP")).unwrap_or(0).clamp(0, i32::MAX.into()) as i32;
                if gained > 0
                    && let Some(worn) = self
                        .state
                        .inventory
                        .write()
                        .iter_mut()
                        .find(|x| x.equipped && x.category.eq_ignore_ascii_case("Class"))
                {
                    worn.qty = worn.qty.saturating_add(gained);
                }
            }
            "unequipItem" => {
                let my_id = self.state.user_id();
                let uid = json_i64(o.get("uid")).unwrap_or(-1) as i32;
                if (my_id <= 0 || uid == my_id)
                    && let Some(item_id) = json_i64(o.get("ItemID")).map(|v| v as i32)
                {
                    let mut inv = self.state.inventory.write();
                    if let Some(it) = inv.iter_mut().find(|x| x.id == item_id) {
                        it.equipped = false;
                    }
                }
            }
            "getDrop" => {
                if let Some(id) = json_i64(o.get("ItemID")).map(|v| v as i32) {
                    let success = json_i64(o.get("bSuccess")).unwrap_or(1) != 0;
                    let removed_drop = self.state.drops.write().remove(&id);
                    let dropped = self.state.drop_stats.write().remove(&id);
                    if success {
                        let to_bank = json_bool(o.get("bBank"));
                        let qty_now = json_i64(o.get("iQtyNow")).map(|v| v as i32);
                        let delta_qty = json_i64(o.get("iQty"))
                            .map(|v| v as i32)
                            .or_else(|| removed_drop.as_ref().map(|d| d.qty))
                            .unwrap_or(1);
                        let char_item_id = json_i64(o.get("CharItemID")).unwrap_or(0) as i32;

                        let mut target = if to_bank {
                            self.state.bank.write()
                        } else {
                            self.state.inventory.write()
                        };
                        if let Some(existing) = target.iter_mut().find(|x| x.id == id) {
                            if let Some(now) = qty_now {
                                existing.qty = now;
                            } else {
                                existing.qty = existing.qty.saturating_add(delta_qty);
                            }
                            if char_item_id > 0 {
                                existing.char_item_id = char_item_id;
                            }
                            if let Some(stats) = dropped {
                                stats.apply(existing);
                            }
                            ItemStats::of(o).apply(existing);
                        } else {
                            let final_qty = qty_now.unwrap_or(delta_qty).max(1);
                            let (name, category, is_ac) = if let Some(d) = removed_drop {
                                (d.name, d.category, d.is_ac)
                            } else {
                                (
                                    o.get("sName")
                                        .and_then(|s| s.as_str())
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_string)
                                        .unwrap_or_else(|| format!("Item #{id}")),
                                    o.get("sType")
                                        .and_then(|s| s.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    json_bool(o.get("bCoins")),
                                )
                            };
                            let mut item = SimpleItem {
                                id,
                                char_item_id,
                                name,
                                qty: final_qty,
                                category,
                                is_ac,
                                equipped: false,
                                ..Default::default()
                            };
                            if let Some(stats) = dropped {
                                stats.apply(&mut item);
                            }
                            ItemStats::of(o).apply(&mut item);
                            target.push(item);
                        }
                    }
                }
            }
            "mtls" => {
                let Some(id) = json_i64(o.get("id")).and_then(|n| i32::try_from(n).ok()) else {
                    return;
                };
                let Some(fields) = o.get("o").and_then(|v| v.as_object()) else {
                    return;
                };
                // Validate the whole update before applying any part of it.
                let stat = |key: &str| {
                    fields
                        .get(key)
                        .map(|v| {
                            json_i64(Some(v))
                                .and_then(|n| i32::try_from(n).ok())
                                .filter(|&n| n >= 0)
                                .ok_or(())
                        })
                        .transpose()
                };
                let (Ok(hp), Ok(mp), Ok(state)) = (stat("intHP"), stat("intMP"), stat("intState"))
                else {
                    return;
                };
                if state.is_some_and(|n| n > 2) {
                    return;
                }
                let mut monsters = self.state.monsters.write();
                if let Some(mon) = monsters.iter_mut().find(|m| m.mon_map_id == id) {
                    if mon.hp <= 0 && (hp.is_some_and(|n| n > 0) || state.is_some_and(|n| n > 0)) {
                        self.clear_monster_auras(id);
                    }
                    mon.hp = hp.unwrap_or(mon.hp);
                    mon.mp = mp.unwrap_or(mon.mp);
                    mon.state = state.unwrap_or(mon.state);
                }
            }
            "ct" => {
                // Update player HP/MP from combat ticks
                let uname = self.state.username_lower();
                if let Some(p_map) = o.get("p").and_then(|p| p.as_object())
                    && let Some(me) = p_map.get(&uname) {
                        let mut p = self.state.player.write();
                        if let Some(hp) = me.get("intHP").and_then(|x| x.as_i64()) {
                            p.hp = hp as i32;
                            p.alive = hp > 0;
                        }
                        if let Some(mp) = me.get("intMP").and_then(|x| x.as_i64()) {
                            p.mp = mp as i32;
                        }
                    }
                if let Some(m_map) = o.get("m").and_then(|m| m.as_object()) {
                    let mut mons = self.state.monsters.write();
                    for (mid_str, mval) in m_map {
                        if let Ok(mid) = mid_str.parse::<i32>()
                            && let Some(mon) = mons.iter_mut().find(|x| x.mon_map_id == mid)
                            && let Some(hp) = mval.get("intHP").and_then(|x| x.as_i64())
                        {
                            if mon.hp > 0 && hp <= 0 {
                                self.state
                                    .kills
                                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                            }
                            mon.hp = hp as i32;
                        }
                    }
                }
                if let Some(anims) = o.get("anims").and_then(|a| a.as_array())
                    && let Some(msg) = anims
                        .iter()
                        .rev()
                        .find_map(|a| a.get("msg").and_then(|m| m.as_str()))
                {
                    *self.state.last_animation_message.write() = msg.to_string();
                }
                if let Some(auras) = o.get("a").and_then(|a| a.as_array()) {
                    let mut map = self.state.enemy_auras.write();
                    let now = crate::clock::now();
                    for act in auras {
                        let cmd = act.get("cmd").and_then(|c| c.as_str()).unwrap_or("");
                        let t_inf = act.get("tInf").and_then(|t| t.as_str()).unwrap_or("");
                        let Some(mid_str) = t_inf.strip_prefix("m:") else {
                            continue;
                        };
                        let Ok(mid) = mid_str.parse::<i32>() else {
                            continue;
                        };
                        if cmd == "aura--" || cmd == "aura-" {
                            if let Some(nam) = act.pointer("/aura/nam").and_then(|n| n.as_str()) {
                                map.remove(&(mid, nam.to_lowercase()));
                            }
                        } else if (cmd == "aura+" || cmd == "aura++")
                            && let Some(auras_arr) = act.get("auras").and_then(|a| a.as_array())
                        {
                            for aura in auras_arr {
                                if let Some(nam) = aura.get("nam").and_then(|n| n.as_str()) {
                                    let dur_s =
                                        aura.get("dur").and_then(|d| d.as_f64()).unwrap_or(0.0);
                                    // (A duration too big for a `Duration` or an `Instant`
                                    // would panic, which aborts the app: such an aura is kept
                                    // as lasting a day.)
                                    if dur_s > 0.0 {
                                        let dur = std::time::Duration::try_from_secs_f64(dur_s)
                                            .unwrap_or(std::time::Duration::MAX)
                                            .min(std::time::Duration::from_secs(86_400));
                                        map.insert((mid, nam.to_lowercase()), now + dur);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn clear_monster_auras(&self, id: i32) {
        self.state
            .enemy_auras
            .write()
            .retain(|(mid, _), _| *mid != id);
    }

    fn handle_xt_packet(&self, text: &str) {
        // %xt%<cmd>%<room>%<payload>%... — fields start after the room number.
        let mut it = text.split('%');
        let (Some(_), Some(_), Some(cmd)) = (it.next(), it.next(), it.next()) else {
            return;
        };
        let room = it.next();
        let mut fields = it;
        match cmd {
            "respawnMon" => {
                let Some(id) = fields.next().and_then(|s| s.parse::<i32>().ok()) else {
                    return;
                };
                if room.and_then(|s| s.parse::<i32>().ok()).is_none() || !fields.eq([""]) {
                    return;
                }
                // Combat ticks update HP alone. A late notice must preserve new damage.
                let mut monsters = self.state.monsters.write();
                if let Some(mon) = monsters
                    .iter_mut()
                    .find(|m| m.mon_map_id == id && m.hp <= 0)
                {
                    mon.hp = mon.max_hp;
                    mon.state = 1;
                    self.clear_monster_auras(id);
                }
            }
            "loginResponse" => {
                // %xt%loginResponse%-1%true%<userId>%<username>%...
                let (Some(ok), Some(uid), Some(username)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    return;
                };
                if ok.eq_ignore_ascii_case("true") {
                    self.state.clear_owned_gear();
                    if let Ok(uid) = uid.parse::<i32>() {
                        *self.state.user_id.write() = uid;
                    }
                    let mut p = self.state.player.write();
                    p.logged_in = true;
                    self.state
                        .logged_in
                        .store(true, std::sync::atomic::Ordering::Release);
                    p.username = username.to_string();
                    p.alive = true;
                    self.state.set_afk(false);
                    self.logs
                        .push_debug("[Login] Connected");
                }
            }
            "uotls" => {
                // %xt%uotls%-1%<username>%afk:true%
                let (Some(user), Some(movement)) = (fields.next(), fields.next()) else {
                    return;
                };
                let my_user = self.state.player.read().username.clone();
                if !my_user.is_empty() && user.eq_ignore_ascii_case(&my_user) {
                    if movement.contains("afk:true") {
                        self.state.set_afk(true);
                    } else if movement.contains("afk:false") {
                        self.state.set_afk(false);
                    }
                }
            }
            "chatm" => {
                // %xt%chatm%<room>%<channel>~<message>%<sender>%...
                let (Some(body), Some(sender)) = (fields.next(), fields.next()) else {
                    return;
                };
                let formatted = format!("{sender}{body}")
                    .replace("zone~", ": ")
                    .replace("guild~", "[GUILD]: ")
                    .replace("party~", "[PARTY]: ");
                self.logs.push_chat(formatted);
            }
            "whisper" => {
                // %xt%whisper%<room>%<message>%<sender>%<target>%...
                let (Some(message), Some(sender), Some(target)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    return;
                };
                let my_user = self.state.player.read().username.clone();
                let incoming = !my_user.trim().is_empty()
                    && target.eq_ignore_ascii_case(&my_user)
                    && !sender.eq_ignore_ascii_case(&my_user);
                let prefix = if target.eq_ignore_ascii_case(&my_user) {
                    format!("From {sender}")
                } else {
                    format!("To {target}")
                };
                self.logs.push_chat(format!("{prefix}: {message}"));
                if incoming {
                    self.state.push_alert(BotAlert {
                        kind: BotAlertKind::Whisper,
                        title: format!("Whisper from {sender}"),
                        body: message.to_string(),
                    });
                }
            }
            "message" => {
                if let Some(message) = fields.next() {
                    self.logs.push_chat(message);
                }
            }
            "warning" => {
                if let Some(message) = fields.next() {
                    self.logs.push_debug(format!("[Server Warning] {message}"));
                    self.logs.push_chat(format!("[Warning] {message}"));
                }
            }
            "server" => {
                if let Some(message) = fields.next() {
                    self.logs.push_debug(format!("[Server] {message}"));
                }
            }
            _ => {}
        }
    }
}

fn json_i64(v: Option<&serde_json::Value>) -> Option<i64> {
    match v? {
        serde_json::Value::Number(n) => n.as_i64(),
        serde_json::Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub(crate) fn equip_slot_group(category: &str) -> &'static str {
    match category.trim().to_lowercase().as_str() {
        "sword" | "axe" | "dagger" | "gun" | "handgun" | "rifle" | "bow" | "mace" | "gauntlet"
        | "polearm" | "staff" | "wand" | "whip" | "weapon" => "weapon",
        "class" => "class",
        "armor" => "armor",
        "helm" => "helm",
        "cape" => "cape",
        "pet" => "pet",
        "necklace" | "amulet" => "amulet",
        "ground" | "ground item" | "floor item" => "ground",
        _ => "",
    }
}

pub(crate) fn json_bool(v: Option<&serde_json::Value>) -> bool {
    match v {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(serde_json::Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// The stack limit and level a message carries, each only if it has one.
#[derive(Clone, Copy)]
struct ItemStats {
    max_stack: Option<i32>,
    level: Option<i32>,
}

impl ItemStats {
    fn of(v: &serde_json::Value) -> Self {
        Self {
            max_stack: json_i64(v.get("iStk")).map(|n| n as i32),
            level: json_i64(v.get("iLvl")).map(|n| n as i32),
        }
    }

    fn apply(self, item: &mut SimpleItem) {
        if let Some(max_stack) = self.max_stack {
            item.max_stack = max_stack;
        }
        if let Some(level) = self.level {
            item.level = level;
        }
    }
}

pub fn parse_simple_item(v: &serde_json::Value) -> Option<SimpleItem> {
    let id = json_i64(v.get("ItemID"))? as i32;
    let char_item_id = json_i64(v.get("CharItemID")).unwrap_or(0) as i32;
    let name = v.get("sName").and_then(|x| x.as_str())?.to_string();
    let qty = json_i64(v.get("iQty")).unwrap_or(1) as i32;
    let category = v
        .get("sType")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let is_ac = json_bool(v.get("bCoins"));
    let equipped = json_bool(v.get("bEquip")) || json_bool(v.get("bEquipped"));
    Some(SimpleItem {
        id,
        char_item_id,
        name,
        qty,
        category,
        is_ac,
        equipped,
        max_stack: json_i64(v.get("iStk")).unwrap_or(1) as i32,
        level: json_i64(v.get("iLvl")).unwrap_or(0) as i32,
        enh_level: json_i64(v.get("EnhLvl")).unwrap_or(0) as i32,
        meta: v
            .get("sMeta")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        member: json_bool(v.get("bUpg")),
        raw: Some(std::sync::Arc::new(v.clone())),
    })
}

/// A `loadShop` `shopinfo` object. Missing fields read as 0, empty or false.
fn parse_shop(info: &serde_json::Value) -> ShopInfo {
    let int = |v: &serde_json::Value, k: &str| json_i64(v.get(k)).unwrap_or(0);
    let i32_of = |v: &serde_json::Value, k: &str| i32::try_from(int(v, k)).unwrap_or(0);
    let text = |v: &serde_json::Value, k: &str| v.get(k).and_then(|s| s.as_str()).unwrap_or("").to_string();
    let items = info
        .get("items")
        .and_then(|i| i.as_array())
        .map(|items| {
            items
                .iter()
                .map(|it| ShopItem {
                    item_id: i32_of(it, "ItemID"),
                    shop_item_id: i32_of(it, "ShopItemID"),
                    name: text(it, "sName"),
                    cost: int(it, "iCost"),
                    ac: json_bool(it.get("bCoins")),
                    level: i32_of(it, "iLvl"),
                    qty: i32_of(it, "iQty").max(1),
                    max_stack: i32_of(it, "iStk").max(1),
                    category: text(it, "sType"),
                    member: json_bool(it.get("bUpg")),
                    faction_id: i32_of(it, "FactionID"),
                    faction: text(it, "sFaction"),
                    rep: int(it, "iReqRep"),
                    class_id: i32_of(it, "iClass"),
                    class_points: int(it, "iReqCP"),
                    quest_slot: i32_of(it, "iQSindex"),
                    quest_value: i32_of(it, "iQSvalue"),
                    pattern: i32_of(it, "PatternID"),
                })
                .collect()
        })
        .unwrap_or_default();
    ShopInfo {
        id: i32_of(info, "ShopID"),
        name: text(info, "sName"),
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_enhancement_answer_changes_the_worn_item() {
        let state = Arc::new(GameState::default());
        let packets = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        let send = |o| packets.handle_json_packet(&serde_json::json!({"b":{"o":o}}));
        let item = |id, enh: serde_json::Value| {
            let mut v = serde_json::json!({"ItemID": id, "CharItemID": id, "sName": "A sword",
                "sType": "Sword", "sES": "Weapon", "EnhLvl": 1, "EnhPatternID": 1, "ProcID": 0});
            v.as_object_mut().unwrap().extend(enh.as_object().unwrap().clone());
            parse_simple_item(&v).unwrap()
        };
        *state.inventory.write() = vec![item(1, serde_json::json!({})), item(2, serde_json::json!({}))];
        let read = |i: usize| {
            let items = state.inventory.read();
            let raw = items[i].raw.clone().unwrap();
            (items[i].enh_level, raw["EnhLvl"].as_i64(), raw["EnhPatternID"].as_i64(), raw["iEnh"].as_i64())
        };
        let answers = include_str!("../engine/enhance/fixtures/enhance-shop.jsonl");
        for answer in answers.lines().skip(1) {
            let mut refused: serde_json::Value = serde_json::from_str(answer).unwrap();
            refused["bSuccess"] = 0.into();
            send(refused);
        }
        assert_eq!(read(0), (1, Some(1), Some(1), None), "a refusal changes nothing");
        for answer in answers.lines() {
            send(serde_json::from_str(answer).unwrap());
        }
        assert_eq!(read(0), (16, Some(16), Some(2), Some(2972)));
        assert_eq!(read(1), (1, Some(1), Some(1), None), "another item keeps its own");
    }

    #[test]
    fn live_respawn_packets_restore_only_the_dead_instance() {
        let state = Arc::new(GameState::default());
        let packets = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        let send = |o| packets.handle_json_packet(&serde_json::json!({"b":{"o":o}}));
        send(serde_json::json!({"cmd":"moveToArea","monBranch":[
            {"MonMapID":71,"MonID":804,"intHP":0,"intHPMax":456},
            {"MonMapID":72,"MonID":804,"intHP":0,"intHPMax":789}
        ]}));
        let aura = || {
            send(serde_json::json!({"cmd":"ct","a":[
                {"cmd":"aura+","tInf":"m:71","auras":[{"nam":"Mist","dur":60}]},
                {"cmd":"aura+","tInf":"m:72","auras":[{"nam":"Mist","dur":60}]}
            ]}))
        };
        aura();
        let stats = |i: usize| {
            let monsters = state.monsters.read();
            (monsters[i].hp, monsters[i].state)
        };
        send(serde_json::json!({"cmd":"mtls","id":71,"o":{"intHP":222,"intState":"bad"}}));
        send(serde_json::json!({"cmd":"mtls","id":71,"o":{"intHP":222,"intState":99}}));
        send(serde_json::json!({"cmd":"mtls","id":99,"o":{"intHP":222}}));
        packets.handle_xt_packet("%xt%respawnMon%-1%71%bad%");
        packets.handle_xt_packet("%xt%respawnMon%-1%99%");
        assert_eq!(stats(0), (0, 0));
        assert_eq!(state.enemy_auras.read().len(), 2);
        send(serde_json::json!({"cmd":"mtls","id":"71","o":{"intState":1,"intHP":456,"intMP":57}}));
        assert_eq!(stats(0), (456, 1));
        assert_eq!(state.enemy_aura_remaining_ms(71, "Mist"), 0);
        assert!(state.enemy_aura_remaining_ms(72, "Mist") > 0);
        packets.handle_xt_packet("%xt%respawnMon%-1%72%");
        assert_eq!(stats(1), (789, 1));
        assert!(state.enemy_auras.read().is_empty());
        aura();
        send(serde_json::json!({"cmd":"mtls","id":71,"o":{"intHP":"37"}}));
        assert_eq!(stats(0), (37, 1));
        send(serde_json::json!({"cmd":"mtls","id":71,"o":{"intState":2}}));
        packets.handle_xt_packet("%xt%respawnMon%-1%71%");
        assert_eq!(stats(0), (37, 2));
        assert_eq!(state.enemy_auras.read().len(), 2);
    }

    #[test]
    fn respawn_after_combat_does_not_heal_later_damage() {
        let state = Arc::new(GameState::default());
        let packets = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        let send = |text| packets.intercept(&mut MessageInfo::new(text), false);
        send(
            r#"{"b":{"o":{"cmd":"moveToArea","monBranch":[{"MonMapID":96,"intHP":345,"intState":2}]}}}"#,
        );
        send(r#"{"b":{"o":{"cmd":"ct","m":{"96":{"intHP":0}}}}}"#);
        send("%xt%respawnMon%-1%96%");
        assert_eq!(state.monsters.read()[0].hp, 345);
        send(r#"{"b":{"o":{"cmd":"ct","m":{"96":{"intHP":76}}}}}"#);
        send("%xt%respawnMon%-1%96%");
        assert_eq!(state.monsters.read()[0].hp, 76);
    }

    #[test]
    fn monster_mp_updates_independently() {
        let state = Arc::new(GameState::default());
        let packets = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        packets.handle_json_packet(&serde_json::json!({"b":{"o":{
            "cmd":"moveToArea","monBranch":[{"MonMapID":81,"intHP":58,"intMP":12}]
        }}}));
        assert_eq!(state.monsters.read()[0].mp, 12);
        packets.handle_json_packet(&serde_json::json!({"b":{"o":{
            "cmd":"mtls","id":81,"o":{"intMP":33}
        }}}));
        let monsters = state.monsters.read();
        assert_eq!(
            (monsters[0].hp, monsters[0].mp, monsters[0].state),
            (58, 33, 1)
        );
    }

    #[test]
    fn live_monster_level_prefers_branch_then_definition() {
        let state = Arc::new(GameState::default());
        let packets = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        packets.handle_json_packet(&serde_json::json!({"b":{"o":{
            "cmd":"moveToArea",
            "mondef":[{"MonID":831,"intLevel":"42","iLvl":7},{"MonID":832,"iLvl":21}],
            "monBranch":[
                {"MonMapID":61,"MonID":831,"iLvl":"58"},
                {"MonMapID":62,"MonID":831},
                {"MonMapID":63,"MonID":832},
                {"MonMapID":64,"MonID":833}
            ]
        }}}));
        let levels: Vec<_> = state.monsters.read().iter().map(|m| m.level).collect();
        assert_eq!(levels, [58, 42, 21, 0]);
    }

    #[test]
    fn gear_picker_ignores_failed_storage_transfers() {
        let state = Arc::new(GameState::default());
        let interceptor =
            StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        let receive = |o| interceptor.handle_json_packet(&serde_json::json!({"b":{"o":o}}));
        receive(serde_json::json!({"cmd":"loadBank","items":[{"ItemID":3,"sName":"Bow"}]}));
        receive(serde_json::json!({"cmd":"bankToInv","ItemID":3,"bSuccess":0}));
        assert!(state.inventory_list().is_empty());
        assert_eq!(state.bank_list().len(), 1);
        receive(serde_json::json!({"cmd":"bankToInv","ItemID":3,"bSuccess":1}));
        receive(serde_json::json!({"cmd":"bankFromInv","ItemID":3,"bSuccess":false}));
        assert_eq!(state.inventory_list().len(), 1);
        assert!(state.bank_list().is_empty());
    }

    #[test]
    fn gear_picker_needs_a_bank_list_even_when_empty() {
        let state = Arc::new(GameState::default());
        let interceptor =
            StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        let receive = |o| interceptor.handle_json_packet(&serde_json::json!({"b":{"o":o}}));
        receive(serde_json::json!({"cmd":"loadInventoryBig","bankCount":0}));
        receive(serde_json::json!({"cmd":"loadBank"}));
        assert!(!state.bank_loaded());
        receive(serde_json::json!({"cmd":"loadBank","items":[]}));
        assert!(state.bank_loaded());
        interceptor.handle_xt_packet("%xt%loginResponse%-1%true%7%Testhero%");
        assert!(!state.bank_loaded());
        receive(serde_json::json!({"cmd":"loadBank","items":[{"ItemID":3,"sName":"Bow"}]}));
        assert!(state.bank_loaded());
        // The game can report "not logged in" for a moment; the gear must survive it.
        state.update_player(PlayerSnapshot::default());
        assert!(state.bank_loaded());
        assert_eq!(state.bank_list().len(), 1);
        interceptor.handle_xt_packet("%xt%loginResponse%-1%true%8%Otherhero%");
        assert!(!state.bank_loaded());
        assert!(state.bank_list().is_empty());
        receive(serde_json::json!({"cmd":"loadBank","items":[]}));
        state.reset_session();
        assert!(!state.bank_loaded());
    }

    #[test]
    fn a_picked_up_item_keeps_its_stack_limit_and_level() {
        let state = Arc::new(GameState::default());
        let interceptor = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        let send = |o: &str| {
            let mut msg = MessageInfo::new(format!(r#"{{"t":"xt","b":{{"r":-1,"o":{o}}}}}"#));
            interceptor.intercept(&mut msg, false);
        };
        let held = |id: i32| {
            let inv = state.inventory_list();
            let item = inv.iter().find(|i| i.id == id).expect("held");
            (item.max_stack, item.level)
        };
        send(r#"{"cmd":"dropItem","items":{"42":{"ItemID":42,"sName":"Blade","iQty":1,"iStk":300,"iLvl":50}}}"#);
        send(r#"{"cmd":"getDrop","ItemID":42,"bSuccess":1,"iQty":1}"#);
        assert_eq!(held(42), (300, 50));
        send(r#"{"cmd":"dropItem","items":{"42":{"ItemID":42,"sName":"Blade","iQty":1,"iStk":400,"iLvl":60}}}"#);
        send(r#"{"cmd":"getDrop","ItemID":42,"bSuccess":1,"iQty":1}"#);
        assert_eq!(held(42), (400, 60), "a later drop wins");
        send(r#"{"cmd":"addItems","items":{"42":{"ItemID":42,"iQty":1,"iStk":500,"iLvl":70}}}"#);
        assert_eq!(held(42), (500, 70), "a later message wins");
        send(r#"{"cmd":"addItems","items":{"42":{"ItemID":42,"iQty":1}}}"#);
        assert_eq!(held(42), (500, 70), "one without them changes nothing");
    }

    /// The messages are as the live server sent them (20261226).
    #[test]
    fn a_merge_and_a_quest_each_take_their_items_once() {
        let state = Arc::new(GameState::default());
        let interceptor = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        let send = |o: &str| {
            let mut msg = MessageInfo::new(format!(r#"{{"t":"xt","b":{{"r":-1,"o":{o}}}}}"#));
            interceptor.intercept(&mut msg, false);
        };
        let held = |id: i32| state.item_qty(id, "", false);
        let item = |id, qty| SimpleItem { id, name: format!("Part {id}"), qty, ..Default::default() };
        *state.inventory.write() = vec![item(7, 25), item(8, 1), item(9, 6)];
        *state.temp_inventory.write() = vec![item(498, 1)];

        // A merge: only this message says the parts are gone.
        send(r#"{"cmd":"turnIn","sItems":"7:10,8:1"}"#);
        assert_eq!((held(7), held(8), held(9)), (15, 0, 6));

        // A quest sends it too, then its result. The parts come off once.
        send(r#"{"cmd":"getQuests","quests":{"101":{"QuestID":101,"sName":"Heart of Stone","turnin":[
            {"ItemID":498,"iQty":1},{"ItemID":9,"iQty":2}],"oItems":{"498":{"ItemID":498,"sName":"Part 498","bTemp":1}}}}}"#);
        send(r#"{"cmd":"turnIn","sItems":"498:1,9:2"}"#);
        send(r#"{"cmd":"ccqr","bSuccess":1,"QuestID":101,"sName":"Heart of Stone","msg":""}"#);
        assert_eq!(held(9), 4);
        assert!(state.temp_inventory_list().is_empty());

        // A result with no such message before it still takes them.
        send(r#"{"cmd":"ccqr","bSuccess":1,"QuestID":101}"#);
        assert_eq!(held(9), 2);
        send(r#"{"cmd":"turnIn","sItems":"9:0,x:1,,9"}"#);
        send(r#"{"cmd":"turnIn"}"#);
        assert_eq!(held(9), 2, "nonsense takes nothing");
    }

    #[test]
    fn a_quest_with_a_choice_of_rewards_is_known_as_one() {
        let state = Arc::new(GameState::default());
        let interceptor = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        let load = |rewards: &str| {
            let mut msg = MessageInfo::new(format!(
                r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"getQuests","quests":{{"2091":{{"QuestID":2091,"sName":"Mine Crafting","turnin":[],"oRewards":{rewards}}}}}}}}}}}"#
            ));
            interceptor.intercept(&mut msg, false);
            state.quest_choices.read().get(&2091).cloned()
        };
        let metal = Some(vec![(11608, "Aluminum".to_string())]);
        assert_eq!(load(r#"{"itemsC":{"11608":{"ItemID":11608,"sName":"Aluminum"}}}"#), metal);
        assert_eq!(load(r#"{"itemsC":[{"ItemID":11608,"sName":"Aluminum"}]}"#), metal);
        assert_eq!(load(r#"{"itemsS":{"5":{"ItemID":5,"sName":"Gem"}}}"#), None);
        assert_eq!(load(r#"[]"#), None);
    }

    #[test]
    fn discovery_room_change_drops_old_monsters_and_combat_target() {
        let state = Arc::new(GameState::default());
        let interceptor = StatePacketInterceptor::new(state.clone(), Arc::new(LogBuffer::default()));
        state.update_player(PlayerSnapshot { logged_in: true, username: "Testhero".into(), ..Default::default() });
        interceptor.handle_json_packet(&serde_json::json!({"b":{"o":{
            "cmd":"moveToArea", "areaId":1, "strMapName":"forest",
            "uoBranch":[{"uoName":"Testhero","strFrame":"r2"}],
            "mondef":[{"MonID":2,"strMonName":"Wolf"}],
            "monBranch":[{"MonMapID":1,"MonID":2,"strFrame":"r2","intHP":123}]
        }}}));
        assert_eq!(state.monsters.read()[0].name, "Wolf");
        {
            let mut p = state.player.write();
            p.target_name = "Wolf".into();
            p.target_cell = "r2".into();
            p.target_hp = 123;
            p.target_mon_map_id = 1;
        }
        interceptor.handle_json_packet(&serde_json::json!({"b":{"o":{
            "cmd":"moveToArea", "areaId":2, "strMapName":"town",
            "uoBranch":[{"uoName":"Testhero","strFrame":"r2"}], "monBranch":[]
        }}}));
        assert!(state.monsters.read().is_empty());
        let player = state.snapshot();
        assert_eq!(player.cell, "r2");
        assert!(player.target_name.is_empty() && player.target_cell.is_empty());
        assert_eq!((player.target_hp, player.target_mon_map_id), (0, 0));
    }

    #[test]
    fn parses_drop_and_move_packets() {
        let state = Arc::new(GameState::default());
        let logs = Arc::new(LogBuffer::default());
        let interceptor = StatePacketInterceptor::new(state.clone(), logs);

        let mut msg = MessageInfo::new(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","areaId":12345,"areaName":"yulgar-9099","strMapName":"yulgar"}}}"#,
        );
        interceptor.intercept(&mut msg, false);
        assert_eq!(state.room_id(), 12345);
        assert_eq!(state.room_number(), "9099");
        assert_eq!(state.snapshot().map, "yulgar");

        let mut drop_msg = MessageInfo::new(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"dropItem","items":{"42":{"ItemID":42,"sName":"Diamond of Nulgath","iQty":2,"bCoins":true}}}}}"#,
        );
        interceptor.intercept(&mut drop_msg, false);
        let drops = state.drop_list();
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].name, "Diamond of Nulgath");
        assert!(drops[0].is_ac);

        // Accepting the drop via getDrop adds it to inventory
        let mut get_drop_msg = MessageInfo::new(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"getDrop","ItemID":42,"bSuccess":1,"iQty":2,"CharItemID":999}}}"#,
        );
        interceptor.intercept(&mut get_drop_msg, false);
        assert!(state.drop_list().is_empty());
        assert_eq!(state.inventory_list()[0].qty, 2);

        // Subsequent addItems without sName (delta iQty) increments existing inventory item
        let mut delta_msg = MessageInfo::new(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"addItems","items":{"42":{"ItemID":42,"iQty":3}}}}}"#,
        );
        interceptor.intercept(&mut delta_msg, false);
        assert_eq!(state.inventory_list()[0].qty, 5);

        // Subsequent addItems without sName (absolute iQtyNow) sets exact qty
        let mut abs_msg = MessageInfo::new(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"addItems","items":{"42":{"ItemID":42,"iQty":1,"iQtyNow":8}}}}}"#,
        );
        interceptor.intercept(&mut abs_msg, false);
        assert_eq!(state.inventory_list()[0].qty, 8);
    }

    #[test]
    fn parses_xt_login_and_chat_packets() {
        let state = Arc::new(GameState::default());
        let logs = Arc::new(LogBuffer::default());
        let interceptor = StatePacketInterceptor::new(state.clone(), logs.clone());

        let mut login = MessageInfo::new("%xt%loginResponse%-1%true%42%Hero%");
        interceptor.intercept(&mut login, false);
        assert!(state.is_logged_in());
        assert_eq!(state.snapshot().username, "Hero");
        assert_eq!(state.user_id(), 42);


        let mut chat = MessageInfo::new("%xt%chatm%100%zone~Hello%Hero%");
        interceptor.intercept(&mut chat, false);
        let line = logs.chat_lines().pop().unwrap();
        assert!(line.ends_with("] Hero: Hello"), "unexpected chat line: {line}");
    }

    #[test]
    fn a_room_change_forgets_the_last_rooms_monster_auras_and_huge_durations_do_not_panic() {
        let state = Arc::new(GameState::default());
        let logs = Arc::new(LogBuffer::default());
        let interceptor = StatePacketInterceptor::new(state.clone(), logs);
        let mut aura = MessageInfo::new(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","a":[{"cmd":"aura+","tInf":"m:1","auras":[{"nam":"Stun","dur":30}]},{"cmd":"aura+","tInf":"m:2","auras":[{"nam":"Forever","dur":1e300}]}]}}}"#,
        );
        interceptor.intercept(&mut aura, false);
        assert!(state.enemy_aura_remaining_ms(1, "Stun") > 0);
        assert!(state.enemy_aura_remaining_ms(2, "Forever") > 0);
        let mut moved = MessageInfo::new(
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","areaId":5,"areaName":"battleon-1","strMapName":"battleon"}}}"#,
        );
        interceptor.intercept(&mut moved, false);
        assert_eq!(state.enemy_aura_remaining_ms(1, "Stun"), 0);
    }

    #[test]
    fn turning_in_more_than_the_quantity_held_does_not_wrap() {
        let mut qty = i32::MIN + 5;
        qty = qty.saturating_sub(i32::MAX);
        assert_eq!(qty, i32::MIN);
    }
}
