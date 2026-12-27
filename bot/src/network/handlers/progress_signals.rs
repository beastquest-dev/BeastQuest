//! Counts, read from what the game server sends, that show whether a run is getting anywhere.
//!
//! The progress watch (`engine::progress`) compares these counts from one check to the next.
//! Only counts are kept here: no packet text, no message text, no player names. A server
//! message is matched against [`SERVER_TEXTS`] and then forgotten.
//!
//! Two interceptors share one [`ProgressSignals`]: one runs just before the game state reads a
//! packet and one just after. The one before sees each monster's last known HP and the goal
//! item count before a drop lands; the one after sees the count once it landed.
//!
//! A kill counts only when it is the player's: the player's own hit on that monster landed
//! within [`KILL_HIT_WINDOW`] before it died, or the monster was in the player's cell and
//! targeted. Another player's kill counts for nothing.
//!
//! Packet shapes live in one place, [`shape`], so the test account's packet log can correct
//! them there; the names the game state's own readers do not use are unconfirmed against the
//! live game (listed in [`shape`]). Server messages are matched only against [`SERVER_TEXTS`],
//! which holds exact text from that packet log and ships empty until it is read.

use crate::capture::{CaptureProxy, Interceptor, MessageInfo};
use crate::state::{GameState, SimpleItem};
use parking_lot::{Mutex, RwLock};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Packet commands and field names the counts are read from: correct a name here and every
/// reader follows. The game state's own readers already read `ct`, `tInf`, `intHP`, `intGold`,
/// `acceptQuest`, `ccqr`, `QuestID`, `bSuccess`, `getDrop`, `addItems`, `ItemID`, `uotls` and
/// `unm`. UNCONFIRMED AGAINST THE LIVE GAME, read only here: `sarsa`, `sars`, `cInf`, `iRes`,
/// `addGoldExp`, `intExp`, the refusal message fields `msg` and `strMessage`, the `buyItem`
/// answer with its `bitSuccess` (and the shape of a refused buy), and the `warning`, `server` and
/// `notify` text lines; confirm each in the test account's packet log.
pub mod shape {
    /// A combat tick: `sarsa` (actions), `p` (players by lower-case name), `m` (monsters by
    /// room monster id).
    pub const COMBAT_TICK: &str = "ct";
    /// One action on its own, shaped like one entry of `sarsa`.
    pub const SINGLE_ACTION: &str = "sars";
    pub const ACTIONS: &str = "sarsa";
    /// Who acted: `p:<user id>` for a player, `m:<id>` for a monster.
    pub const ACTOR: &str = "cInf";
    /// 1 when the action went through.
    pub const RESULT: &str = "iRes";
    pub const TARGETS: &str = "a";
    /// Who was hit: `m:<room monster id>` for a monster.
    pub const TARGET: &str = "tInf";
    /// Damage done; a heal or a miss carries 0 or less.
    pub const DAMAGE: &str = "hp";
    pub const PLAYER_PREFIX: &str = "p:";
    pub const MONSTER_PREFIX: &str = "m:";
    pub const PLAYERS: &str = "p";
    pub const MONSTERS: &str = "m";
    pub const HP: &str = "intHP";
    /// Gold and XP paid out (a kill or a quest reward; a sale is paid another way).
    pub const GOLD_XP: &str = "addGoldExp";
    pub const GOLD: &str = "intGold";
    pub const XP: &str = "intExp";
    pub const ACCEPT_QUEST: &str = "acceptQuest";
    /// The answer to a quest turn-in.
    pub const TURN_IN: &str = "ccqr";
    pub const QUEST_ID: &str = "QuestID";
    pub const SUCCESS: &str = "bSuccess";
    /// Where a refusal's message sits in a JSON answer.
    pub const MESSAGE_FIELDS: [&str; 2] = ["msg", "strMessage"];
    /// Answers that put items in the bag or the bank from a drop or a reward.
    pub const LOOT: [&str; 2] = ["getDrop", "addItems"];
    pub const ADD_ITEMS: &str = "addItems";
    pub const BUY: &str = "buyItem";
    /// 1 when the buy went through. A refused buy is taken to answer with its `ItemID` and
    /// another value here; when it does not, the buy is forgotten after `BUY_ANSWER_WINDOW`.
    pub const BUY_SUCCESS: &str = "bitSuccess";
    pub const ITEM_ID: &str = "ItemID";
    pub const ITEMS: &str = "items";
    /// `uotls` names a player (`unm`) and carries its new values (`o`).
    pub const PLAYER_UPDATE: &str = "uotls";
    pub const PLAYER_NAME: &str = "unm";
    pub const PLAYER_VALUES: &str = "o";
    /// `%xt%<cmd>%<room>%<text>%` lines that carry a server message.
    pub const TEXT_LINES: [&str; 3] = ["warning", "server", "notify"];
    /// Outgoing `%xt%zm%buyItem%<room>%<item id>%...`: the field index of the command and of
    /// the item id once the line is split on `%` (empty first field included).
    pub const BUY_REQUEST_CMD_FIELD: usize = 3;
    pub const BUY_REQUEST_ITEM_FIELD: usize = 5;
}

/// A server message the progress watch reacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerText {
    /// The server refuses a quest that can be done only once.
    OneTimeQuest,
    /// The server refuses a turn-in for missing quest progress (a game fault a relog clears).
    MissingQuestProgress,
}

/// The server messages the watch reacts to: the kind, the lower-case text the message
/// contains, and the date (YYYYMMDD) of the test account's packet log it was copied from.
/// Matching ignores case and reads at most [`MAX_TEXT`] characters. Login-screen and
/// connection-lost texts are not here: the login gate owns them.
///
/// Ships empty, like the login refusal table: an entry is added only with the exact text from
/// the test account's packet log (a test refuses an entry without its log date). Until then the
/// two text causes never fire from live messages; a refused accept or turn-in is still caught by
/// its answer's success flag ("the same quest refused again and again").
pub const SERVER_TEXTS: &[(ServerText, &str, &str)] = &[];

/// The most characters of a message that are read.
pub const MAX_TEXT: usize = 256;

/// How long before a monster's death the player's own hit still makes the kill the player's.
pub const KILL_HIT_WINDOW: Duration = Duration::from_secs(5);

/// How long after a buy request an `addItems` of that item is taken for the purchase
/// (BeastQuest's choice: the answer comes within a second or two). After this, or once the game
/// refuses the buy, the same item arriving is a drop or a reward again.
pub const BUY_ANSWER_WINDOW: Duration = Duration::from_secs(10);

/// Which phrase of `table` (lower case, as [`SERVER_TEXTS`] keeps them) a message contains, if
/// any. The text is data: it is only compared.
pub fn classify_in<'a>(
    table: impl IntoIterator<Item = (ServerText, &'a str)>,
    text: &str,
) -> Option<ServerText> {
    let capped: String = text
        .chars()
        .take(MAX_TEXT)
        .collect::<String>()
        .to_lowercase();
    table
        .into_iter()
        .find(|(_, phrase)| !phrase.is_empty() && capped.contains(phrase))
        .map(|(kind, _)| kind)
}

/// A refusal the server sent, kept until the progress watch reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The server refused accepting (`turn_in` false) or turning in this quest.
    Quest { quest: i32, turn_in: bool },
    /// A server message from [`SERVER_TEXTS`].
    Text(ServerText),
}

/// The counts at one moment. Each only goes up; the watch compares two readings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SignalCounts {
    /// Packets in which the own player hit a monster for damage.
    pub own_hits: u64,
    /// Monster deaths that were the player's (see the module notes).
    pub kills: u64,
    /// Times the own player died.
    pub deaths: u64,
    /// Gold or XP paid out.
    pub gold_xp: u64,
    /// Quests accepted or turned in.
    pub quest_changes: u64,
    /// The turn-ins among them.
    pub turn_ins: u64,
    /// Drops and rewards that raised the goal item count (a purchase does not).
    pub goal_gains: u64,
}

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

const MAX_REFUSALS: usize = 256;
/// The most goal items one run keeps (a quest chain has at most 200 lines). The watch and these
/// counts keep the same list: `engine::progress::normalize_goals`.
pub const MAX_GOALS: usize = 1024;
pub const MAX_GOAL_NAME: usize = 128;
const MAX_RECENT_BUYS: usize = 16;
const MAX_HITS_KEPT: usize = 64;

/// The goal names, kept in order and as a set for lookups.
#[derive(Default)]
struct GoalNames {
    list: Vec<String>,
    set: HashSet<String>,
}

impl GoalNames {
    fn contains(&self, item_name: &str) -> bool {
        !self.set.is_empty() && self.set.contains(&goal_name(item_name))
    }
}

/// The counters one tab's packets feed.
pub struct ProgressSignals {
    own_hits: AtomicU64,
    kills: AtomicU64,
    deaths: AtomicU64,
    gold_xp: AtomicU64,
    quest_changes: AtomicU64,
    turn_ins: AtomicU64,
    goal_gains: AtomicU64,
    own_dead: AtomicBool,
    refusals: Mutex<VecDeque<Refusal>>,
    /// Goal item names as [`goal_name`] makes them, in the order given.
    goals: RwLock<GoalNames>,
    /// The goal item count just before the loot answer being read now.
    before: Mutex<Option<i64>>,
    /// Item ids just asked for in a buy, with when: an `addItems` for one of them within
    /// [`BUY_ANSWER_WINDOW`] is a purchase, not a drop.
    recent_buys: Mutex<VecDeque<(i32, Instant)>>,
    /// How many buys of each item id the game confirmed.
    confirmed_buys: Mutex<HashMap<i32, u64>>,
    /// When the player last hit each room monster.
    last_hit: Mutex<HashMap<i32, Instant>>,
    clock: RwLock<Clock>,
    /// The message table in force: [`SERVER_TEXTS`] (tests put their own phrases here).
    texts: RwLock<Vec<(ServerText, String)>>,
}

impl Default for ProgressSignals {
    fn default() -> Self {
        Self {
            own_hits: AtomicU64::new(0),
            kills: AtomicU64::new(0),
            deaths: AtomicU64::new(0),
            gold_xp: AtomicU64::new(0),
            quest_changes: AtomicU64::new(0),
            turn_ins: AtomicU64::new(0),
            goal_gains: AtomicU64::new(0),
            own_dead: AtomicBool::new(false),
            refusals: Mutex::new(VecDeque::new()),
            goals: RwLock::new(GoalNames::default()),
            before: Mutex::new(None),
            recent_buys: Mutex::new(VecDeque::new()),
            confirmed_buys: Mutex::new(HashMap::new()),
            last_hit: Mutex::new(HashMap::new()),
            clock: RwLock::new(Arc::new(crate::clock::now)),
            texts: RwLock::new(
                SERVER_TEXTS
                    .iter()
                    .map(|(kind, phrase, _)| (*kind, phrase.to_string()))
                    .collect(),
            ),
        }
    }
}

impl ProgressSignals {
    pub fn counts(&self) -> SignalCounts {
        SignalCounts {
            own_hits: self.own_hits.load(Ordering::Acquire),
            kills: self.kills.load(Ordering::Acquire),
            deaths: self.deaths.load(Ordering::Acquire),
            gold_xp: self.gold_xp.load(Ordering::Acquire),
            quest_changes: self.quest_changes.load(Ordering::Acquire),
            turn_ins: self.turn_ins.load(Ordering::Acquire),
            goal_gains: self.goal_gains.load(Ordering::Acquire),
        }
    }

    /// The refusals seen since the last call, oldest first.
    pub fn drain_refusals(&self) -> Vec<Refusal> {
        self.refusals.lock().drain(..).collect()
    }

    /// A new run starts. Refusals queued while no run was watching (between runs, or after a
    /// stall stopped the last one) belong to no run and are dropped. The counts are not reset:
    /// the watch only compares one reading with the next.
    pub fn begin_run(&self) {
        self.refusals.lock().clear();
    }

    /// The items the run is collecting. Names are kept in memory only: each as [`goal_name`]
    /// makes it, once, at most [`MAX_GOALS`] in the order given.
    pub fn set_goals<I: IntoIterator<Item = String>>(&self, names: I) {
        let mut out = GoalNames::default();
        for name in names {
            if out.list.len() >= MAX_GOALS {
                break;
            }
            let n = goal_name(&name);
            if n.is_empty() || !out.set.insert(n.clone()) {
                continue;
            }
            out.list.push(n);
        }
        *self.goals.write() = out;
    }

    pub fn goals(&self) -> Vec<String> {
        self.goals.read().list.clone()
    }

    /// Which message of the table in force `text` is, if any.
    fn classify(&self, text: &str) -> Option<ServerText> {
        let table = self.texts.read();
        classify_in(table.iter().map(|(kind, phrase)| (*kind, phrase.as_str())), text)
    }

    /// Tests match their own phrases: the shipped table holds only packet-log text.
    #[cfg(test)]
    pub(crate) fn set_server_texts_for_tests(&self, table: &[(ServerText, &str)]) {
        *self.texts.write() = table.iter().map(|(k, p)| (*k, p.to_lowercase())).collect();
    }

    /// The clock kill attribution reads (tests pass a fake one).
    pub fn set_clock(&self, clock: Clock) {
        *self.clock.write() = clock;
    }

    fn now(&self) -> Instant {
        let clock = self.clock.read().clone();
        clock()
    }

    fn push_refusal(&self, r: Refusal) {
        let mut q = self.refusals.lock();
        if q.len() >= MAX_REFUSALS {
            q.pop_front();
        }
        q.push_back(r);
    }

    /// The goal items held across the bag, the temporary bag and the bank. The game state reads
    /// no house flag: a house item dropped or rewarded is filed with the bag, so it counts here
    /// (`a_goal_item_that_goes_to_the_house_is_goal_progress`). If the state gets a house list,
    /// add it to this sum; that test fails until then.
    fn goal_total(&self, state: &GameState) -> Option<i64> {
        let goals = self.goals.read();
        if goals.list.is_empty() {
            return None;
        }
        let sum = |items: &[SimpleItem]| -> i64 {
            items
                .iter()
                .filter(|i| goals.contains(&i.name))
                .map(|i| i64::from(i.qty.max(0)))
                .sum()
        };
        Some(
            sum(&state.inventory.read())
                + sum(&state.temp_inventory.read())
                + sum(&state.bank.read()),
        )
    }

    /// How many buys of this item id the game has confirmed so far. Compare two readings.
    pub fn confirmed_buys(&self, item: i32) -> u64 {
        self.confirmed_buys.lock().get(&item).copied().unwrap_or(0)
    }

    fn note_buy(&self, item: i32) {
        if item <= 0 {
            return;
        }
        let now = self.now();
        let mut q = self.recent_buys.lock();
        forget_old_buys(&mut q, now);
        q.retain(|(id, _)| *id != item);
        if q.len() >= MAX_RECENT_BUYS {
            q.pop_front();
        }
        q.push_back((item, now));
    }

    /// The game refused the buy: the item is not on its way.
    fn forget_buy(&self, item: i32) {
        self.recent_buys.lock().retain(|(id, _)| *id != item);
    }

    /// True when every item in this `addItems` answer was just bought (each is then forgotten).
    fn was_bought(&self, o: &Value) -> bool {
        let Some(items) = o.get(shape::ITEMS).and_then(Value::as_object) else {
            return false;
        };
        let now = self.now();
        let mut q = self.recent_buys.lock();
        forget_old_buys(&mut q, now);
        if q.is_empty() || items.is_empty() {
            return false;
        }
        let ids: Vec<i32> = items
            .iter()
            .filter_map(|(k, v)| {
                int(v.get(shape::ITEM_ID))
                    .or_else(|| k.trim().parse().ok())
                    .map(|n| n as i32)
            })
            .collect();
        if ids.is_empty() || !ids.iter().all(|id| q.iter().any(|(b, _)| b == id)) {
            return false;
        }
        q.retain(|(b, _)| !ids.contains(b));
        true
    }

    fn note_hit(&self, monster: i32, at: Instant) {
        let mut hits = self.last_hit.lock();
        if hits.len() >= MAX_HITS_KEPT && !hits.contains_key(&monster) {
            hits.retain(|_, t| at.saturating_duration_since(*t) <= KILL_HIT_WINDOW);
            if hits.len() >= MAX_HITS_KEPT {
                hits.clear();
            }
        }
        hits.insert(monster, at);
    }

    fn hit_recently(&self, monster: i32, at: Instant) -> bool {
        self.last_hit
            .lock()
            .get(&monster)
            .is_some_and(|t| at.saturating_duration_since(*t) <= KILL_HIT_WINDOW)
    }
}

/// Drops the buys whose answer window has passed: a buy the game never answered, or answered
/// in a way not read here, is not on its way any more.
fn forget_old_buys(q: &mut VecDeque<(i32, Instant)>, now: Instant) {
    q.retain(|(_, at)| now.saturating_duration_since(*at) <= BUY_ANSWER_WINDOW);
}

/// How a goal item name is compared: trimmed, lower case, length-capped.
pub fn goal_name(name: &str) -> String {
    name.trim()
        .chars()
        .take(MAX_GOAL_NAME)
        .collect::<String>()
        .to_lowercase()
}

/// Which half of the pair an interceptor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Before the game state reads the packet.
    Before,
    /// Right after the game state read it.
    After,
}

/// One half of the pair that feeds [`ProgressSignals`]. Add both with [`attach`].
pub struct ProgressSignalsInterceptor {
    signals: Arc<ProgressSignals>,
    state: Arc<GameState>,
    stage: Stage,
}

/// Adds the pair that feeds `signals` from this tab's packets.
pub fn attach(capture: &CaptureProxy, signals: &Arc<ProgressSignals>, state: &Arc<GameState>) {
    for stage in [Stage::Before, Stage::After] {
        capture.add_interceptor(Arc::new(ProgressSignalsInterceptor {
            signals: signals.clone(),
            state: state.clone(),
            stage,
        }));
    }
}

/// The game state reads packets at priority -100.
const BEFORE_STATE: i32 = -110;
const AFTER_STATE: i32 = -95;

impl Interceptor for ProgressSignalsInterceptor {
    fn priority(&self) -> i32 {
        match self.stage {
            Stage::Before => BEFORE_STATE,
            Stage::After => AFTER_STATE,
        }
    }

    fn intercept(&self, message: &mut MessageInfo, outbound: bool) {
        if !message.send {
            return;
        }
        if outbound {
            if self.stage == Stage::After {
                self.read_outbound(&message.content);
            }
            return;
        }
        let text = message.content.trim_start();
        if text.starts_with('{') {
            let Some(o) = message.parsed_json().and_then(|v| v.pointer("/b/o")) else {
                return;
            };
            let cmd = o.get("cmd").and_then(Value::as_str).unwrap_or("");
            match self.stage {
                Stage::Before => self.before_state(cmd, o),
                Stage::After => self.after_state(cmd, o),
            }
        } else if text.starts_with("%xt%") && self.stage == Stage::After {
            self.read_text_line(text);
        }
    }
}

impl ProgressSignalsInterceptor {
    fn before_state(&self, cmd: &str, o: &Value) {
        let s = &self.signals;
        if shape::LOOT.contains(&cmd) {
            *s.before.lock() = s.goal_total(&self.state);
        } else if cmd == shape::COMBAT_TICK {
            let now = s.now();
            if let Some(actions) = o.get(shape::ACTIONS).and_then(Value::as_array) {
                self.read_actions(actions.iter(), now);
            }
            self.read_deaths(o, now);
            self.read_own_hp(o);
        } else if cmd == shape::SINGLE_ACTION {
            self.read_actions(std::iter::once(o), s.now());
        }
    }

    fn after_state(&self, cmd: &str, o: &Value) {
        let s = &self.signals;
        match cmd {
            c if c == shape::GOLD_XP => {
                if int(o.get(shape::GOLD)).unwrap_or(0) > 0
                    || int(o.get(shape::XP)).unwrap_or(0) > 0
                {
                    s.gold_xp.fetch_add(1, Ordering::AcqRel);
                }
            }
            c if c == shape::ACCEPT_QUEST || c == shape::TURN_IN => {
                // The game state counts a missing success flag as a success; so does this.
                let ok = int(o.get(shape::SUCCESS)).unwrap_or(1);
                let turn_in = c == shape::TURN_IN;
                if (turn_in && ok != 0) || (!turn_in && ok == 1) {
                    s.quest_changes.fetch_add(1, Ordering::AcqRel);
                    if turn_in {
                        s.turn_ins.fetch_add(1, Ordering::AcqRel);
                    }
                } else {
                    let quest = int(o.get(shape::QUEST_ID)).unwrap_or(0) as i32;
                    s.push_refusal(Refusal::Quest { quest, turn_in });
                    self.read_message(o);
                }
            }
            c if c == shape::BUY => {
                if let Some(item) = int(o.get(shape::ITEM_ID)) {
                    if int(o.get(shape::BUY_SUCCESS)).unwrap_or(0) == 1 {
                        s.note_buy(item as i32);
                        *s.confirmed_buys.lock().entry(item as i32).or_default() += 1;
                    } else {
                        s.forget_buy(item as i32);
                    }
                }
            }
            c if shape::LOOT.contains(&c) => {
                let before = s.before.lock().take();
                let after = s.goal_total(&self.state);
                if let (Some(b), Some(a)) = (before, after)
                    && a > b
                    && !(c == shape::ADD_ITEMS && s.was_bought(o))
                {
                    s.goal_gains.fetch_add(1, Ordering::AcqRel);
                }
            }
            c if c == shape::PLAYER_UPDATE => {
                // A respawn shows here: the own player back above 0 HP.
                let me = self.state.username_lower();
                let mine = o
                    .get(shape::PLAYER_NAME)
                    .and_then(Value::as_str)
                    .is_some_and(|n| !me.is_empty() && n.eq_ignore_ascii_case(&me));
                if mine
                    && int(o.get(shape::PLAYER_VALUES).and_then(|x| x.get(shape::HP)))
                        .is_some_and(|hp| hp > 0)
                {
                    s.own_dead.store(false, Ordering::Release);
                }
            }
            _ => {}
        }
    }

    /// `p:<own user id>`, or `None` before the login answer gave the id.
    fn own_actor(&self) -> Option<String> {
        let mut uid = self.state.user_id();
        if uid <= 0 {
            uid = self.state.player.read().uid;
        }
        (uid > 0).then(|| format!("{}{uid}", shape::PLAYER_PREFIX))
    }

    /// Counts the packet as a hit when one of `actions` is the own player hitting a monster,
    /// and notes when each monster was hit.
    fn read_actions<'a>(&self, actions: impl Iterator<Item = &'a Value>, now: Instant) {
        let Some(me) = self.own_actor() else {
            return;
        };
        let mut hit = false;
        for action in actions {
            for monster in own_monster_hits(action, &me) {
                self.signals.note_hit(monster, now);
                hit = true;
            }
        }
        if hit {
            self.signals.own_hits.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// A monster that goes to 0 HP in this tick (the game state still holds its last HP) is a
    /// kill when it is the player's.
    fn read_deaths(&self, o: &Value, now: Instant) {
        let Some(m) = o.get(shape::MONSTERS).and_then(Value::as_object) else {
            return;
        };
        let (target, cell) = {
            let p = self.state.player.read();
            (p.target_mon_map_id, p.cell.clone())
        };
        let monsters = self.state.monsters.read();
        for (id, v) in m {
            let Ok(id) = id.trim().parse::<i32>() else {
                continue;
            };
            if !int(v.get(shape::HP)).is_some_and(|hp| hp <= 0) {
                continue;
            }
            let Some(mon) = monsters.iter().find(|x| x.mon_map_id == id && x.hp > 0) else {
                continue;
            };
            let in_my_cell = !cell.is_empty() && mon.cell.eq_ignore_ascii_case(&cell);
            if self.signals.hit_recently(id, now) || (in_my_cell && target == id) {
                self.signals.kills.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    /// Counts a death when the own player goes to 0 HP, and notes coming back.
    fn read_own_hp(&self, o: &Value) {
        let name = self.state.username_lower();
        if name.is_empty() {
            return;
        }
        let Some(hp) = o
            .get(shape::PLAYERS)
            .and_then(|p| p.get(&name))
            .and_then(|me| int(me.get(shape::HP)))
        else {
            return;
        };
        if hp <= 0 {
            if !self.signals.own_dead.swap(true, Ordering::AcqRel) {
                self.signals.deaths.fetch_add(1, Ordering::AcqRel);
            }
        } else {
            self.signals.own_dead.store(false, Ordering::Release);
        }
    }

    fn read_message(&self, o: &Value) {
        for field in shape::MESSAGE_FIELDS {
            if let Some(text) = o.get(field).and_then(Value::as_str)
                && let Some(kind) = self.signals.classify(text)
            {
                self.signals.push_refusal(Refusal::Text(kind));
                return;
            }
        }
    }

    /// `%xt%warning%-1%<text>%`: a server message line. Chat lines are never read.
    fn read_text_line(&self, line: &str) {
        let mut fields = line.split('%').skip(2);
        let Some(cmd) = fields.next() else {
            return;
        };
        if !shape::TEXT_LINES.contains(&cmd) {
            return;
        }
        if let Some(text) = fields.nth(1)
            && let Some(kind) = self.signals.classify(text)
        {
            self.signals.push_refusal(Refusal::Text(kind));
        }
    }

    fn read_outbound(&self, line: &str) {
        let parts: Vec<&str> = line.trim().split('%').collect();
        if parts.get(shape::BUY_REQUEST_CMD_FIELD) == Some(&shape::BUY)
            && let Some(item) = parts
                .get(shape::BUY_REQUEST_ITEM_FIELD)
                .and_then(|p| p.trim().parse::<i32>().ok())
        {
            self.signals.note_buy(item);
        }
    }
}

/// The room monsters `action` hit for damage when the own player made it and it went through.
/// Another player's hits, heals and misses give none.
fn own_monster_hits(action: &Value, me: &str) -> Vec<i32> {
    if action.get(shape::ACTOR).and_then(Value::as_str) != Some(me)
        || int(action.get(shape::RESULT)) != Some(1)
    {
        return Vec::new();
    }
    action
        .get(shape::TARGETS)
        .and_then(Value::as_array)
        .map(|targets| {
            targets
                .iter()
                .filter(|t| {
                    t.get(shape::DAMAGE)
                        .and_then(Value::as_f64)
                        .is_some_and(|d| d > 0.0)
                })
                .filter_map(|t| {
                    t.get(shape::TARGET)
                        .and_then(Value::as_str)
                        .and_then(|who| who.strip_prefix(shape::MONSTER_PREFIX))
                        .and_then(|id| id.trim().parse::<i32>().ok())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log::LogBuffer;
    use crate::state::StatePacketInterceptor;

    /// A capture pipe with the game state and the pair, as one tab has them, on a fake clock.
    struct Pipe {
        capture: CaptureProxy,
        signals: Arc<ProgressSignals>,
        state: Arc<GameState>,
        at: Arc<Mutex<Instant>>,
    }

    impl Pipe {
        fn new() -> Self {
            let capture = CaptureProxy::default();
            let state = Arc::new(GameState::default());
            let signals = Arc::new(ProgressSignals::default());
            let at = Arc::new(Mutex::new(Instant::now()));
            let clock = at.clone();
            signals.set_clock(Arc::new(move || *clock.lock()));
            capture.add_interceptor(Arc::new(StatePacketInterceptor::new(
                state.clone(),
                Arc::new(LogBuffer::default()),
            )));
            attach(&capture, &signals, &state);
            capture.start();
            let pipe = Self {
                capture,
                signals,
                state,
                at,
            };
            pipe.feed("%xt%loginResponse%-1%true%42%Hero%");
            pipe
        }

        fn feed(&self, packet: &str) {
            let _ = self.capture.process(packet.as_bytes(), false);
        }

        fn json(&self, o: &str) {
            self.feed(&format!(r#"{{"t":"xt","b":{{"r":-1,"o":{o}}}}}"#));
        }

        fn wait(&self, secs: u64) {
            *self.at.lock() += Duration::from_secs(secs);
        }

        /// Two monsters in the room: 5 in `Enter`, 6 in `r2`, both at full HP.
        fn room(&self) {
            self.json(
                r#"{"cmd":"moveToArea","areaId":1,"areaName":"field-1","strMapName":"field","monmap":[{"MonMapID":5,"strFrame":"Enter"},{"MonMapID":6,"strFrame":"r2"}],"monBranch":[{"MonMapID":5,"MonID":1,"intHP":100},{"MonMapID":6,"MonID":1,"intHP":100}]}"#,
            );
            let mut p = self.state.player.write();
            p.cell = "Enter".into();
            p.logged_in = true;
        }

        fn hit(&self, actor: &str, monster: i32) {
            self.json(&format!(
                r#"{{"cmd":"ct","sarsa":[{{"cInf":"{actor}","iRes":1,"a":[{{"tInf":"m:{monster}","type":"hit","hp":40}}]}}]}}"#
            ));
        }

        fn dies(&self, monster: i32) {
            self.json(&format!(
                r#"{{"cmd":"ct","m":{{"{monster}":{{"intHP":0}}}}}}"#
            ));
        }
    }

    #[test]
    fn the_pair_sits_on_both_sides_of_the_game_state() {
        let pipe = Pipe::new();
        assert_eq!(pipe.capture.interceptor_count(), 3);
        const { assert!(BEFORE_STATE < -100 && AFTER_STATE > -100) };
    }

    #[test]
    fn only_the_own_players_damaging_hits_on_monsters_count() {
        let pipe = Pipe::new();
        let hit = |actor: &str, res: i32, target: &str, hp: i32| {
            pipe.json(&format!(
                r#"{{"cmd":"ct","sarsa":[{{"cInf":"{actor}","iRes":{res},"a":[{{"tInf":"{target}","type":"hit","hp":{hp}}}]}}]}}"#
            ))
        };
        hit("p:7", 1, "m:1", 50); // another player
        hit("p:42", 1, "p:42", -30); // a heal on itself
        hit("p:42", 0, "m:1", 50); // refused
        hit("p:42", 1, "m:1", 0); // a miss
        assert_eq!(pipe.signals.counts().own_hits, 0);
        hit("p:42", 1, "m:1", 50);
        assert_eq!(pipe.signals.counts().own_hits, 1);
        pipe.json(r#"{"cmd":"sars","cInf":"p:42","iRes":1,"a":[{"tInf":"m:2","hp":9}]}"#);
        assert_eq!(pipe.signals.counts().own_hits, 2);
    }

    /// Outcome 4: a kill is the player's only after the player's own hit on that monster within
    /// 5 seconds, or when the monster was in the player's cell and targeted.
    #[test]
    fn kill_attribution_table() {
        struct Case {
            name: &'static str,
            /// Who hit which monster, and how many seconds before the death.
            hit: Option<(&'static str, i32, u64)>,
            target: i32,
            dies: i32,
            counts: bool,
        }
        let cases = [
            Case {
                name: "own hit 2 s before, other cell",
                hit: Some(("p:42", 6, 2)),
                target: 0,
                dies: 6,
                counts: true,
            },
            Case {
                name: "own hit 5 s before",
                hit: Some(("p:42", 6, 5)),
                target: 0,
                dies: 6,
                counts: true,
            },
            Case {
                name: "own hit 6 s before",
                hit: Some(("p:42", 6, 6)),
                target: 0,
                dies: 6,
                counts: false,
            },
            Case {
                name: "own hit on another monster",
                hit: Some(("p:42", 5, 1)),
                target: 0,
                dies: 6,
                counts: false,
            },
            Case {
                name: "targeted in own cell, no hit",
                hit: None,
                target: 5,
                dies: 5,
                counts: true,
            },
            Case {
                name: "in own cell, not targeted",
                hit: None,
                target: 0,
                dies: 5,
                counts: false,
            },
            Case {
                name: "another player kills the target in another cell",
                hit: Some(("p:7", 6, 1)),
                target: 6,
                dies: 6,
                counts: false,
            },
        ];
        for case in &cases {
            let pipe = Pipe::new();
            pipe.room();
            pipe.state.player.write().target_mon_map_id = case.target;
            if let Some((actor, monster, before)) = case.hit {
                pipe.hit(actor, monster);
                pipe.wait(before);
            }
            let before = pipe.signals.counts();
            pipe.dies(case.dies);
            let after = pipe.signals.counts();
            assert_eq!(
                after.kills - before.kills,
                u64::from(case.counts),
                "{}",
                case.name
            );
            assert_eq!(
                after.own_hits, before.own_hits,
                "{}: a death is not a hit",
                case.name
            );
        }
    }

    #[test]
    fn a_hit_and_the_death_in_one_tick_is_a_kill_and_a_monster_dies_once() {
        let pipe = Pipe::new();
        pipe.room();
        pipe.json(r#"{"cmd":"ct","sarsa":[{"cInf":"p:42","iRes":1,"a":[{"tInf":"m:6","hp":100}]}],"m":{"6":{"intHP":0}}}"#);
        assert_eq!(pipe.signals.counts().kills, 1);
        pipe.dies(6);
        assert_eq!(pipe.signals.counts().kills, 1);
    }

    #[test]
    fn deaths_count_once_until_the_player_is_back() {
        let pipe = Pipe::new();
        let me = |hp: i32| {
            pipe.json(&format!(
                r#"{{"cmd":"ct","p":{{"hero":{{"intHP":{hp}}}}}}}"#
            ))
        };
        me(100);
        me(0);
        me(0);
        assert_eq!(pipe.signals.counts().deaths, 1);
        pipe.json(r#"{"cmd":"uotls","unm":"Hero","o":{"intHP":500}}"#);
        me(0);
        assert_eq!(pipe.signals.counts().deaths, 2);
    }

    #[test]
    fn gold_and_xp_count_when_paid() {
        let pipe = Pipe::new();
        pipe.json(r#"{"cmd":"addGoldExp","typ":"m","id":3,"intGold":0,"intExp":0}"#);
        assert_eq!(
            pipe.signals.counts().gold_xp,
            0,
            "a payout of nothing is not gold or XP"
        );
        assert_eq!(
            pipe.signals.counts().kills,
            0,
            "a payout alone is not the player's kill"
        );
        pipe.json(r#"{"cmd":"addGoldExp","typ":"m","id":3,"intGold":12,"intExp":30}"#);
        assert_eq!(pipe.signals.counts().gold_xp, 1);
    }

    /// Made-up phrases for the message tests: the shipped table holds only packet-log text.
    const TEST_TEXTS: [(ServerText, &str); 2] = [
        (ServerText::OneTimeQuest, "test phrase: done once already"),
        (ServerText::MissingQuestProgress, "test phrase: progress went missing"),
    ];

    #[test]
    fn quest_answers_and_refusals() {
        let pipe = Pipe::new();
        pipe.signals.set_server_texts_for_tests(&TEST_TEXTS);
        pipe.json(r#"{"cmd":"acceptQuest","QuestID":9,"bSuccess":1}"#);
        pipe.json(r#"{"cmd":"ccqr","QuestID":9,"bSuccess":1}"#);
        assert_eq!(pipe.signals.counts().quest_changes, 2);
        assert_eq!(pipe.signals.counts().turn_ins, 1);
        pipe.json(r#"{"cmd":"ccqr","QuestID":9,"bSuccess":0,"msg":"Test Phrase: Progress Went Missing"}"#);
        pipe.json(r#"{"cmd":"acceptQuest","QuestID":4,"bSuccess":0,"msg":"TEST PHRASE: DONE ONCE ALREADY"}"#);
        pipe.feed("%xt%warning%-1%Test phrase: done once already!%");
        assert_eq!(pipe.signals.counts().quest_changes, 2);
        assert_eq!(pipe.signals.counts().turn_ins, 1);
        assert_eq!(
            pipe.signals.drain_refusals(),
            vec![
                Refusal::Quest {
                    quest: 9,
                    turn_in: true
                },
                Refusal::Text(ServerText::MissingQuestProgress),
                Refusal::Quest {
                    quest: 4,
                    turn_in: false
                },
                Refusal::Text(ServerText::OneTimeQuest),
                Refusal::Text(ServerText::OneTimeQuest),
            ]
        );
        assert!(pipe.signals.drain_refusals().is_empty());
    }

    #[test]
    fn another_players_chat_is_never_read_as_a_server_refusal() {
        let pipe = Pipe::new();
        pipe.signals.set_server_texts_for_tests(&TEST_TEXTS);
        pipe.feed("%xt%chatm%1%zone~Test phrase: done once already%Griefer%");
        pipe.feed("%xt%whisper%1%Test phrase: progress went missing%Griefer%Hero%");
        assert!(pipe.signals.drain_refusals().is_empty());
    }

    #[test]
    fn goal_items_count_from_drops_in_every_bag_but_not_from_buys_or_bank_moves() {
        let pipe = Pipe::new();
        let s = &pipe.signals;
        s.set_goals(["Fang".to_string()]);
        // A drop picked up into the bag.
        pipe.json(r#"{"cmd":"getDrop","ItemID":11,"bSuccess":1,"iQty":1,"sName":"Fang"}"#);
        assert_eq!(s.counts().goal_gains, 1);
        // Into the bank.
        pipe.json(
            r#"{"cmd":"getDrop","ItemID":11,"bSuccess":1,"iQty":1,"bBank":1,"sName":"Fang"}"#,
        );
        assert_eq!(s.counts().goal_gains, 2);
        // A temporary item.
        pipe.json(
            r#"{"cmd":"addItems","items":{"12":{"ItemID":12,"sName":"fang","iQty":1,"bTemp":1}}}"#,
        );
        assert_eq!(s.counts().goal_gains, 3);
        // Other items are not the goal.
        pipe.json(r#"{"cmd":"getDrop","ItemID":13,"bSuccess":1,"iQty":1,"sName":"Bone"}"#);
        assert_eq!(s.counts().goal_gains, 3);
        // Bank moves and a bank load move the same items around.
        pipe.json(r#"{"cmd":"bankFromInv","ItemID":11}"#);
        pipe.json(r#"{"cmd":"bankToInv","ItemID":11}"#);
        pipe.json(r#"{"cmd":"loadBank","items":[{"ItemID":11,"sName":"Fang","iQty":40}]}"#);
        assert_eq!(s.counts().goal_gains, 3);
        // A purchase, even one that also arrives as an addItems.
        let _ = pipe.capture.process(b"%xt%zm%buyItem%1%14%55%900%", true);
        pipe.json(r#"{"cmd":"buyItem","bitSuccess":1,"ItemID":14,"CharItemID":77}"#);
        pipe.json(r#"{"cmd":"addItems","items":{"14":{"ItemID":14,"sName":"Fang","iQty":5}}}"#);
        pipe.json(r#"{"cmd":"sellItem","CharItemID":77,"iQty":5,"intAmount":10}"#);
        assert_eq!(s.counts().goal_gains, 3);
        assert_eq!(s.counts().gold_xp, 0, "a sale is not gold earned");
    }

    #[test]
    fn server_texts_are_one_table_and_matched_without_case() {
        assert_eq!(
            classify_in(TEST_TEXTS, "Failed: TEST PHRASE: PROGRESS WENT MISSING"),
            Some(ServerText::MissingQuestProgress)
        );
        assert_eq!(
            classify_in(TEST_TEXTS, "test phrase: done once already"),
            Some(ServerText::OneTimeQuest)
        );
        assert_eq!(classify_in(TEST_TEXTS, "Welcome to the town"), None);
        // Only the first MAX_TEXT characters are read.
        let long = format!("{}test phrase: progress went missing", "x".repeat(MAX_TEXT));
        assert_eq!(classify_in(TEST_TEXTS, &long), None);
        // An empty phrase matches nothing.
        assert_eq!(classify_in([(ServerText::OneTimeQuest, "")], "anything"), None);
    }

    #[test]
    fn every_shipped_server_text_names_its_packet_log() {
        // The table holds only exact text from the test account's packet log, each entry with
        // the log's date. It ships empty until that log is read.
        for (kind, phrase, log) in SERVER_TEXTS {
            assert!(!phrase.trim().is_empty(), "{kind:?} has no text");
            assert_eq!(*phrase, phrase.to_lowercase(), "{kind:?} is stored lower case");
            assert!(
                log.len() == 8 && log.chars().all(|c| c.is_ascii_digit()),
                "{kind:?} names no packet log date (YYYYMMDD): {log:?}"
            );
        }
        // A shipped table is what the counts use.
        let s = ProgressSignals::default();
        assert_eq!(s.texts.read().len(), SERVER_TEXTS.len());
    }

    #[test]
    fn a_buy_that_never_went_through_does_not_hide_a_later_drop() {
        let pipe = Pipe::new();
        let s = &pipe.signals;
        s.set_goals(["Fang".to_string()]);
        // A buy request that got no answer: the same item as a reward later is a gain.
        let _ = pipe.capture.process(b"%xt%zm%buyItem%1%14%55%900%", true);
        pipe.wait(BUY_ANSWER_WINDOW.as_secs() + 1);
        pipe.json(r#"{"cmd":"addItems","items":{"14":{"ItemID":14,"sName":"Fang","iQty":1}}}"#);
        assert_eq!(s.counts().goal_gains, 1, "a reward after an unanswered buy");
        // A refused buy is forgotten at once.
        let _ = pipe.capture.process(b"%xt%zm%buyItem%1%14%55%900%", true);
        pipe.json(r#"{"cmd":"buyItem","bitSuccess":0,"ItemID":14}"#);
        pipe.json(r#"{"cmd":"addItems","items":{"14":{"ItemID":14,"sName":"Fang","iQty":1}}}"#);
        assert_eq!(s.counts().goal_gains, 2, "a reward right after a refused buy");
        // A buy that goes through and arrives within the window is still a purchase.
        let _ = pipe.capture.process(b"%xt%zm%buyItem%1%14%55%900%", true);
        pipe.wait(BUY_ANSWER_WINDOW.as_secs() - 1);
        pipe.json(r#"{"cmd":"buyItem","bitSuccess":1,"ItemID":14}"#);
        pipe.json(r#"{"cmd":"addItems","items":{"14":{"ItemID":14,"sName":"Fang","iQty":1}}}"#);
        assert_eq!(s.counts().goal_gains, 2, "a purchase is not a gain");
    }

    #[test]
    fn a_goal_item_that_goes_to_the_house_is_goal_progress() {
        let pipe = Pipe::new();
        let s = &pipe.signals;
        s.set_goals(["Frost Statue".to_string()]);
        pipe.json(r#"{"cmd":"dropItem","items":{"31":{"ItemID":31,"sName":"Frost Statue","iQty":1,"sType":"Floor Item","bHouse":1}}}"#);
        pipe.json(r#"{"cmd":"getDrop","ItemID":31,"bSuccess":1,"iQty":1,"bHouse":1}"#);
        assert_eq!(s.counts().goal_gains, 1, "a house item drop");
        pipe.json(r#"{"cmd":"addItems","items":{"32":{"ItemID":32,"sName":"Frost Statue","iQty":1,"bHouse":1}}}"#);
        assert_eq!(s.counts().goal_gains, 2, "a house item reward");
    }

    #[test]
    fn goals_are_capped_and_kept_lower_case() {
        let s = ProgressSignals::default();
        s.set_goals(
            ["  ITEM 0 ".to_string(), String::new(), "x".repeat(MAX_GOAL_NAME + 50)]
                .into_iter()
                .chain((0..MAX_GOALS + 100).map(|i| format!("Item {i}"))),
        );
        let g = s.goals();
        assert_eq!(g.len(), MAX_GOALS);
        assert_eq!(g[0], "item 0");
        assert_eq!(g[1], "x".repeat(MAX_GOAL_NAME));
        assert_eq!(g[2], "item 1", "a name given twice is kept once");
    }
}
