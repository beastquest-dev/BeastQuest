//! Events a control client can subscribe to (`docs/CONTROL-PROTOCOL.md` section 8).
//!
//! Each `Bot` owns an `EventHub`. Publishers (packet interceptors, the runner, Flash callbacks
//! that run under the Player lock) call `publish`, which never blocks: the hub hands the event
//! to each subscriber's sink, and the control server's sinks only `try_send`. When nobody
//! listens to a kind, `publish` returns before building the event's data.

use crate::capture::{Interceptor, MessageInfo};
use super::redact::field;
use crate::state::GameState;
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    MapChanged,
    CellChanged,
    MonsterKilled,
    PlayerDied,
    Drop,
    Login,
    Logout,
    PacketIn,
    PacketOut,
    BotStarted,
    BotStopped,
    ScriptStopRequested,
    /// The running script or quest chain changed phase, line or pass, or failed.
    BotProgress,
    BotStalled,
    BotRecovery,
    BotRecovered,
    BotGoal,
    CombatMessage,
    GameBuildChanged,
    HealthResult,
    ScheduleTask,
    QueueMember,
    /// The proxy route changed state (app event: no tab).
    RouteState,
}

impl EventKind {
    pub const ALL: [EventKind; 23] = [
        EventKind::MapChanged,
        EventKind::CellChanged,
        EventKind::MonsterKilled,
        EventKind::PlayerDied,
        EventKind::Drop,
        EventKind::Login,
        EventKind::Logout,
        EventKind::PacketIn,
        EventKind::PacketOut,
        EventKind::BotStarted,
        EventKind::BotStopped,
        EventKind::ScriptStopRequested,
        EventKind::BotProgress,
        EventKind::BotStalled,
        EventKind::BotRecovery,
        EventKind::BotRecovered,
        EventKind::BotGoal,
        EventKind::CombatMessage,
        EventKind::GameBuildChanged,
        EventKind::HealthResult,
        EventKind::ScheduleTask,
        EventKind::QueueMember,
        EventKind::RouteState,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::MapChanged => "map.changed",
            EventKind::CellChanged => "cell.changed",
            EventKind::MonsterKilled => "monster.killed",
            EventKind::PlayerDied => "player.died",
            EventKind::Drop => "drop",
            EventKind::Login => "login",
            EventKind::Logout => "logout",
            EventKind::PacketIn => "packet.in",
            EventKind::PacketOut => "packet.out",
            EventKind::BotStarted => "bot.started",
            EventKind::BotStopped => "bot.stopped",
            EventKind::ScriptStopRequested => "script.stop_requested",
            EventKind::BotProgress => "bot.progress",
            EventKind::BotStalled => "bot.stalled",
            EventKind::BotRecovery => "bot.recovery",
            EventKind::BotRecovered => "bot.recovered",
            EventKind::BotGoal => "bot.goal",
            EventKind::CombatMessage => "combat.message",
            EventKind::GameBuildChanged => "game.build_changed",
            EventKind::HealthResult => "health.result",
            EventKind::ScheduleTask => "schedule.task",
            EventKind::QueueMember => "queue.member",
            EventKind::RouteState => "route.state",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        EventKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// What the event's data holds (section 8 of the protocol document).
    pub fn data_doc(self) -> &'static str {
        match self {
            EventKind::MapChanged => "`map`, `room` (the room number after the dash), `cell`, `pad`",
            EventKind::CellChanged => "`map`, `cell`, `pad`",
            EventKind::MonsterKilled => "`mon_map_id`, `name`, `cell`",
            EventKind::PlayerDied => "`{}`",
            EventKind::Drop => "`items`: `[{id, name, qty, ac, temp}]`, `untrusted: true`",
            EventKind::Login => "`username`",
            EventKind::Logout => "`{}`",
            EventKind::PacketIn => "`text` (redacted), `untrusted: true`",
            EventKind::PacketOut => "`text` (redacted), `untrusted: true`",
            EventKind::BotStarted => "Every run: a .gbot, a quest chain or a C# script. `run_id`, `origin` (owner, agent, scheduler, queue, remote or watchdog: set by the path the start came through, never by a client), `name` (the script's file or chain name, no folder), `kind` (gbot, quest_chain or skua_cs), `approval` (the first 12 hex digits of the approval key the run was checked under, null for steps built in the Bot window; with the name it identifies the script), `steps` (null for a C# script), `untrusted_paths`. `name` may hold text from the script.",
            EventKind::BotStopped => "The run record, for every run kind: `version`, `run_id`, `origin`, `name`, `kind` and `approval` as in bot.started, `started_at` and `ended_at` (UTC), `duration_s`, `outcome` (finished, stopped_by_owner, stopped_by_rule, stall_gave_up, data_problem, disconnected, route_down, login_failed, needs_you, refused or error; data_problem, route_down, login_failed and needs_you come from recovery, the login gate and script questions, not yet in this build; a start waiting for approval is refused), `reason` (plain words), `totals`: `{kills, drops, deaths, relogs, recoveries, goal_have, goal_need}` (kills and drops count every monster death and drop message the tab saw during the run; the goal is the item count and target of the last hunt step the run did, null when not known; a C# run counts deaths but no relogs or goal), `untrusted_paths`. Sent once for every run, and for a start that was refused (outcome refused, with no bot.started before it; the same refusal again within a minute, or more than 6 refusals in a minute on one tab, are answered but not sent or saved again). The same record is saved in the app's data folder under runs/ (the last 500 runs, and apart from them the last 50 refused starts, each for at most 30 days). No login name, password, IP address or file path: they read [name], [redacted], [ip] and [path]. `name` and `reason` may hold text from the script.",
            EventKind::ScriptStopRequested => "`reason`, `by`",
            EventKind::BotProgress => "The progress snapshot, the same as `state` `bot.progress`: `running`, `script`, `kind` (gbot or quest_chain), `phase` (idle, starting, travelling, accepting_quest, hunting, turning_in, respawning, working, finished, stopped, failed), `phase_label` (plain words, e.g. \"farming pass 3 of 10: hunting\"), `detail`, `step`, `steps`, `section`, `line`, `lines`, `pass`, `passes`, `timeout_secs`, `deaths`, `failure` (what was tried and the likely cause, or null), `warning`, `stall` (while the whole-run watch sees the run stalled: `{cause, kind, window_secs, skipped_rungs}`, cause and kind as in bot.stalled; absent otherwise), `seq`. Sent on each phase change, warning, failure and stall. `script`, `detail`, `failure` and `warning` may hold text from the script.",
            EventKind::BotStalled => "Sent when the run's progress watch reports a stall, once per cause until that cause starts over; a quest chain stops on it (its bot.stopped outcome is stall_gave_up), a .gbot keeps going. Sent with the bot.progress snapshot that carries the same stall. `run_id`, `cause` (no_activity, kills_without_goal, deaths_without_kill, death_streak, monster_not_in_map, one_time_quest, quest_refused, missing_quest_progress or goal_above_max_stack), `kind` (transient: recovery may clear it; data: it comes back until the script or the game changes), `window_s` (the activity window in force, in seconds), `reason` (plain words), `untrusted_paths`. `reason` may hold text from the script.",
            EventKind::BotRecovery => "Published by recovery (not yet in this build). `run_id`, `rung` (unstick, rejoin, relog, restart_game or restart_script), `attempt` (recoveries in this run so far, this one included), `reason`, `untrusted_paths`.",
            EventKind::BotRecovered => "Published by recovery (not yet in this build). `run_id`, `rung` (as in bot.recovery), `after_s` (seconds from the stall until progress was seen again).",
            EventKind::BotGoal => "A .gbot run reached one of its goals: the item count of a hunt step that names one item, or the faction rank a script step checks. Sent once per goal and run, and only if the run saw the goal not reached first. Not for C# scripts, or hunt steps with several items. `run_id`, `what` (the item, or the faction followed by rank), `have`, `need`, `untrusted_paths`. `what` may hold text from the script.",
            EventKind::CombatMessage => "Published by triggers (not yet in this build). `source` (warning, animation, zone or server: where BeastQuest read it), `text` (the game's words, plain, at most 300 characters, credentials, addresses and paths cut), `untrusted: true`.",
            EventKind::GameBuildChanged => "App event (no tab: the frame's tab is null). Published by the health check (not yet in this build). `old`, `new` (the game's build names as its version answer gave them, at most 64 characters each), `untrusted_paths`.",
            EventKind::HealthResult => "App event (no tab: the frame's tab is null). Published by the health check (not yet in this build). `build`, `passed`, `checks` (how many ran), `failures`: `[{check, reason}]` (at most 20), `untrusted_paths`.",
            EventKind::ScheduleTask => "App event (no tab: the frame's tab is null). Published by the scheduler (not yet in this build). `task` (the owner's name for it), `state` (due, started, skipped, missed, needs_login, finished or failed), `run_id` (null until a run started), `reason`, `untrusted_paths`.",
            EventKind::QueueMember => "App event (no tab: the frame's tab is null). Published by the army queue (not yet in this build). `queue`, `member` (place in the queue, from 1), `account` (the nickname the owner gave the account, never its login name), `state` (waiting, logging_in, running, done, failed or skipped), `run_id` (null until a run started), `reason`, `untrusted_paths`.",
            EventKind::RouteState => "App event (no tab: the frame's tab is null). Published by the proxy gate (not yet in this build). `state` (direct, checking, safe or blocked), `reason` (why it blocks, in plain words with addresses cut; null when nothing is wrong), `untrusted_paths`.",
        }
    }

    pub fn bit(self) -> u32 {
        1 << (self as u32)
    }

    /// Kinds that belong to no tab. They are published on the app hub
    /// (`control::app_events`), never on a tab's, and their frames carry `"tab": null`.
    pub fn is_app_level(self) -> bool {
        matches!(
            self,
            EventKind::RouteState
                | EventKind::GameBuildChanged
                | EventKind::HealthResult
                | EventKind::ScheduleTask
                | EventKind::QueueMember
        )
    }

    /// The mask of every app-level kind.
    pub fn app_mask() -> u32 {
        EventKind::ALL.into_iter().filter(|k| k.is_app_level()).fold(0, |m, k| m | k.bit())
    }

    /// Packet events come only when named, never with `*`.
    pub fn is_packet(self) -> bool {
        matches!(self, EventKind::PacketIn | EventKind::PacketOut)
    }

    /// The mask `*` stands for.
    pub fn star_mask() -> u32 {
        EventKind::ALL
            .into_iter()
            .filter(|k| !k.is_packet())
            .fold(0, |m, k| m | k.bit())
    }
}

#[derive(Clone, Debug)]
pub struct BotEvent {
    pub kind: EventKind,
    pub data: Value,
}

/// Receives events. Must return at once (no blocking sends, no locks held for long).
pub type EventSink = Arc<dyn Fn(&BotEvent) + Send + Sync>;

struct Subscriber {
    id: u64,
    mask: u32,
    sink: EventSink,
}

#[derive(Default)]
pub struct EventHub {
    /// Union of every subscriber's mask, read without a lock on every publish.
    wanted: AtomicU32,
    subs: RwLock<Vec<Subscriber>>,
    next_id: AtomicU64,
}

impl EventHub {
    pub fn wants(&self, kind: EventKind) -> bool {
        self.wanted.load(Ordering::Acquire) & kind.bit() != 0
    }

    fn recompute(&self, subs: &[Subscriber]) {
        let mask = subs.iter().fold(0, |m, s| m | s.mask);
        self.wanted.store(mask, Ordering::Release);
    }

    pub fn subscribe(&self, mask: u32, sink: EventSink) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut subs = self.subs.write();
        subs.push(Subscriber { id, mask, sink });
        self.recompute(&subs);
        id
    }

    pub fn set_mask(&self, id: u64, mask: u32) {
        let mut subs = self.subs.write();
        if let Some(s) = subs.iter_mut().find(|s| s.id == id) {
            s.mask = mask;
        }
        self.recompute(&subs);
    }

    pub fn unsubscribe(&self, id: u64) {
        let mut subs = self.subs.write();
        subs.retain(|s| s.id != id);
        self.recompute(&subs);
    }

    pub fn subscriber_count(&self) -> usize {
        self.subs.read().len()
    }

    /// Hands the event to every subscriber that wants it. `data` runs only if one does.
    pub fn publish(&self, kind: EventKind, data: impl FnOnce() -> Value) {
        if !self.wants(kind) {
            return;
        }
        let event = BotEvent { kind, data: data() };
        let subs = self.subs.read();
        for s in subs.iter().filter(|s| s.mask & kind.bit() != 0) {
            (s.sink)(&event);
        }
    }
}

/// Turns game messages into events. Runs after `StatePacketInterceptor`, so `GameState`
/// already holds what the message changed.
pub struct EventInterceptor {
    hub: Arc<EventHub>,
    state: Arc<GameState>,
    dead_monsters: Mutex<HashSet<i32>>,
    player_dead: Mutex<bool>,
}

impl EventInterceptor {
    pub fn new(hub: Arc<EventHub>, state: Arc<GameState>) -> Self {
        Self {
            hub,
            state,
            dead_monsters: Mutex::new(HashSet::new()),
            player_dead: Mutex::new(false),
        }
    }

    fn any_game_event_wanted(&self) -> bool {
        [
            EventKind::MapChanged,
            EventKind::MonsterKilled,
            EventKind::PlayerDied,
            EventKind::Drop,
            EventKind::Login,
        ]
        .into_iter()
        .any(|k| self.hub.wants(k))
    }

    fn on_json(&self, root: &Value) {
        let Some(o) = root.get("b").and_then(|b| b.get("o")) else {
            return;
        };
        match o.get("cmd").and_then(Value::as_str).unwrap_or("") {
            "moveToArea" => {
                self.dead_monsters.lock().clear();
                self.hub.publish(EventKind::MapChanged, || {
                    let p = self.state.player.read();
                    json!({
                        "map": field(&p.map),
                        "room": self.state.room_number(),
                        "cell": field(&p.cell),
                        "pad": field(&p.pad),
                    })
                });
            }
            // A monster's new stats. Only one shown alive is a respawn: one sent during the
            // death itself must not report it twice.
            "mtls" => {
                let stat = |key: &str| o.get("o").and_then(|x| x.get(key)).and_then(Value::as_i64);
                let alive = match stat("intHP") {
                    Some(hp) => hp > 0,
                    None => stat("intState").is_some_and(|s| s > 0),
                };
                if alive
                    && let Some(id) = o.get("id").and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                    && let Ok(id) = i32::try_from(id)
                {
                    self.dead_monsters.lock().remove(&id);
                }
            }
            "ct" => {
                if let Some(mons) = o.get("m").and_then(Value::as_object) {
                    for (id, m) in mons {
                        let (Ok(id), Some(hp)) =
                            (id.parse::<i32>(), m.get("intHP").and_then(Value::as_i64))
                        else {
                            continue;
                        };
                        if hp > 0 {
                            self.dead_monsters.lock().remove(&id);
                            continue;
                        }
                        // Only a monster of this map can die, so the set stays as small as the
                        // map's own list.
                        let found = {
                            let mons = self.state.monsters.read();
                            mons.iter().find(|x| x.mon_map_id == id).map(|x| (field(&x.name), field(&x.cell)))
                        };
                        let Some((name, cell)) = found else { continue };
                        if self.dead_monsters.lock().insert(id) {
                            self.hub.publish(EventKind::MonsterKilled, || {
                                json!({ "mon_map_id": id, "name": name, "cell": cell })
                            });
                        }
                    }
                }
                let me = self.state.username_lower();
                if !me.is_empty()
                    && let Some(hp) = o
                        .get("p")
                        .and_then(|p| p.get(&me))
                        .and_then(|p| p.get("intHP"))
                        .and_then(Value::as_i64)
                {
                    let died = {
                        let mut dead = self.player_dead.lock();
                        let was = *dead;
                        *dead = hp <= 0;
                        hp <= 0 && !was
                    };
                    if died {
                        self.hub.publish(EventKind::PlayerDied, || json!({}));
                    }
                }
            }
            "dropItem" => {
                self.hub.publish(EventKind::Drop, || {
                    let items: Vec<Value> = o
                        .get("items")
                        .and_then(Value::as_object)
                        .map(|items| {
                            // The same entries the game state takes: a real id and a name.
                            items
                                .values()
                                .filter_map(|it| {
                                    let id = packet_i64(it.get("ItemID")).filter(|id| *id > 0)?;
                                    let name = it.get("sName")?.as_str().filter(|n| !n.is_empty())?;
                                    Some(json!({
                                        "id": id,
                                        "name": field(name),
                                        "qty": packet_i64(it.get("iQty")).unwrap_or(1),
                                        "ac": crate::game::state::json_bool(it.get("bCoins")),
                                        "temp": packet_bool(it.get("bTemp")),
                                    }))
                                })
                                .take(MAX_DROP_ITEMS)
                                .collect()
                        })
                        .unwrap_or_default();
                    json!({"items": items, "untrusted": true})
                });
            }
            _ => {}
        }
    }

    fn on_xt(&self, text: &str) {
        // %xt%loginResponse%-1%true%<userId>%<username>%
        let mut parts = text.split('%').skip(2);
        if parts.next() == Some("loginResponse") {
            let mut fields = parts.skip(1);
            if fields.next().is_some_and(|ok| ok.eq_ignore_ascii_case("true")) {
                let name = fields.nth(1).unwrap_or("").to_string();
                *self.player_dead.lock() = false;
                self.hub
                    .publish(EventKind::Login, || json!({"username": field(&name)}));
            }
        }
    }
}

impl Interceptor for EventInterceptor {
    fn priority(&self) -> i32 {
        // After the state (-100), the plugins (50) and the tamperer (0): what is reported is
        // what goes through.
        100
    }

    fn intercept(&self, message: &mut MessageInfo, outbound: bool) {
        if !message.send {
            return;
        }
        let packet_kind = if outbound {
            EventKind::PacketOut
        } else {
            EventKind::PacketIn
        };
        self.hub.publish(packet_kind, || {
            json!({
                "text": super::redact::redact(&message.content),
                "untrusted": true,
            })
        });
        if outbound || !self.any_game_event_wanted() {
            return;
        }
        let text = message.content.trim();
        // `%xt%respawnMon%<room>%<id>%`: it can die again, so its next death is news.
        if let ["", "xt", "respawnMon", _, id, ""] = text.split('%').collect::<Vec<_>>()[..]
            && let Ok(id) = id.parse::<i32>()
        {
            self.dead_monsters.lock().remove(&id);
        }
        if text.starts_with('{') {
            if let Some(root) = message.parsed_json() {
                self.on_json(root);
            }
        } else if text.starts_with("%xt%") {
            self.on_xt(text);
        }
    }
}

/// The most items one `drop` event lists.
const MAX_DROP_ITEMS: usize = 64;

/// A game number sent as a number or as its text.
fn packet_i64(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// A game flag sent as `1`/`0`, `true`/`false` or their text; anything else is false.
fn packet_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn drop_items_carry_the_temp_flag() {
        let hub = Arc::new(EventHub::default());
        let got = collect(&hub, EventKind::Drop.bit());
        let state = Arc::new(GameState::default());
        let ic = EventInterceptor::new(hub, state.clone());
        let text = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"dropItem","items":{"7":{"ItemID":7,"sName":"Quest Gem","iQty":1,"bTemp":1},"8":{"ItemID":8,"sName":"Sword","iQty":1}}}}}"#;
        let mut m = MessageInfo::new(text);
        ic.intercept(&mut m, false);
        let items = got.lock()[0].data["items"].as_array().unwrap().clone();
        let temp_of = |name: &str| items.iter().find(|i| i["name"] == name).unwrap()["temp"].clone();
        assert_eq!(temp_of("Quest Gem"), true);
        assert_eq!(temp_of("Sword"), false);
        // The same flag on the game state's drop list.
        let si = crate::state::StatePacketInterceptor::new(state.clone(), Arc::new(crate::log::LogBuffer::default()));
        let mut m = MessageInfo::new(text);
        si.intercept(&mut m, false);
        let drops = state.drop_list();
        assert!(drops.iter().any(|d| d.name == "Quest Gem" && d.temp));
        assert!(drops.iter().any(|d| d.name == "Sword" && !d.temp));
    }

    use super::*;

    fn collect(hub: &Arc<EventHub>, mask: u32) -> Arc<Mutex<Vec<BotEvent>>> {
        let got = Arc::new(Mutex::new(Vec::new()));
        let sink_got = got.clone();
        hub.subscribe(mask, Arc::new(move |e: &BotEvent| sink_got.lock().push(e.clone())));
        got
    }

    #[test]
    fn nothing_is_built_without_a_subscriber() {
        let hub = EventHub::default();
        hub.publish(EventKind::Drop, || panic!("built an event nobody wanted"));
        assert!(!hub.wants(EventKind::Drop));
    }

    /// What a sign-in answer carries besides its yes or no never reaches a subscriber.
    #[test]
    fn a_login_answer_reaches_nobody_with_its_details() {
        let hub = Arc::new(EventHub::default());
        let got = collect(&hub, EventKind::PacketIn.bit() | EventKind::PacketOut.bit());
        let ic = EventInterceptor::new(hub, Arc::new(GameState::default()));
        for text in [
            "%xt%loginResponse%-1%true%998877%TOPSECRET%hello%",
            "%xt%LoginResponse%-1%true%998877%TOPSECRET%hello%",
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loginResponse","bSuccess":1,"userID":998877,"x":"TOPSECRET"}}}"#,
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"login\u0052esponse","bSuccess":1,"userID":998877,"x":"TOPSECRET"}}}"#,
        ] {
            let mut m = MessageInfo::new(text);
            ic.intercept(&mut m, false);
            assert_eq!(m.content, text, "the game itself still gets the whole answer");
            let seen = got.lock().pop().expect("a packet event").data.to_string();
            assert!(!seen.contains("998877") && !seen.contains("TOPSECRET"), "{seen}");
        }
        let mut m = MessageInfo::new("<msg t='sys'><body action='login' r='0'><login z='z'><nick>a</nick><pword>TOPSECRET</pword></login></body></msg>");
        ic.intercept(&mut m, true);
        assert!(!got.lock().pop().unwrap().data.to_string().contains("TOPSECRET"));
    }

    #[test]
    fn a_kill_of_a_monster_that_is_not_here_is_ignored() {
        let hub = Arc::new(EventHub::default());
        let got = collect(&hub, EventKind::star_mask());
        let ic = EventInterceptor::new(hub, Arc::new(GameState::default()));
        for id in 0..500 {
            let text = format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"ct","m":{{"{id}":{{"intHP":0}}}}}}}}}}"#);
            ic.intercept(&mut MessageInfo::new(&text), false);
        }
        assert!(got.lock().is_empty());
        assert!(ic.dead_monsters.lock().is_empty(), "unknown ids piled up");
    }

    #[test]
    fn a_drop_event_lists_only_real_items_and_is_limited() {
        let hub = Arc::new(EventHub::default());
        let got = collect(&hub, EventKind::Drop.bit());
        let ic = EventInterceptor::new(hub, Arc::new(GameState::default()));
        let drop = |items: Value| {
            let text = json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "dropItem", "items": items}}}).to_string();
            ic.intercept(&mut MessageInfo::new(&text), false);
            got.lock().pop().unwrap().data["items"].as_array().unwrap().clone()
        };
        let items = drop(json!({
            "a": {"sName": "No id"},
            "b": {"ItemID": 5},
            "c": {"ItemID": 0, "sName": "Zero"},
            "d": {"ItemID": "12", "sName": "Text id", "iQty": "3"},
            "e": {"ItemID": 6, "sName": "x".repeat(5000)},
        }));
        assert_eq!(items.len(), 2, "{items:?}");
        let text_id = items.iter().find(|i| i["name"] == "Text id").expect("an id sent as text counts");
        assert_eq!((text_id["id"].clone(), text_id["qty"].clone()), (json!(12), json!(3)));
        assert!(items.iter().all(|i| i["name"].as_str().unwrap().chars().count() <= 128));
        let many: serde_json::Map<String, Value> =
            (1..=1000).map(|i| (i.to_string(), json!({"ItemID": i, "sName": "Gem"}))).collect();
        assert_eq!(drop(Value::Object(many)).len(), MAX_DROP_ITEMS);
    }

    /// A respawned monster's death is reported again; stats sent while it is dead are not a respawn.
    #[test]
    fn a_respawned_monster_dies_again() {
        let hub = Arc::new(EventHub::default());
        let state = Arc::new(GameState::default());
        state.monsters.write().push(crate::game::state::RoomMonster { mon_map_id: 3, name: "Slime".into(), ..Default::default() });
        let got = collect(&hub, EventKind::MonsterKilled.bit());
        let ic = EventInterceptor::new(hub, state);
        let feed = |text: &str| {
            ic.intercept(&mut MessageInfo::new(text), false);
        };
        let die = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"3":{"intHP":0}}}}}"#;
        feed(die);
        // Stats of the dead monster: no second death.
        feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"mtls","id":3,"o":{"intHP":0,"intState":0}}}}"#);
        feed(die);
        assert_eq!(got.lock().len(), 1);
        // Either respawn notice, then one hit that kills it.
        feed("%xt%respawnMon%-1%3%");
        feed(die);
        assert_eq!(got.lock().len(), 2);
        feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"mtls","id":3,"o":{"intHP":100,"intState":1}}}}"#);
        feed(die);
        assert_eq!(got.lock().len(), 3);
        feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea"}}}"#);
        feed(die);
        assert_eq!(got.lock().len(), 4);
    }

    /// Names in the game's own events pass the same cleaning as whole packets.
    #[test]
    fn names_in_events_are_cleaned() {
        let hub = Arc::new(EventHub::default());
        let state = Arc::new(GameState::default());
        state.player.write().map = "password=hunter22".into();
        state.monsters.write().push(crate::game::state::RoomMonster {
            mon_map_id: 3,
            name: "token=hunter22".into(),
            ..Default::default()
        });
        let got = collect(&hub, EventKind::star_mask());
        let ic = EventInterceptor::new(hub, state);
        for text in [
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea"}}}"#,
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"3":{"intHP":0}}}}}"#,
            r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"dropItem","items":{"7":{"ItemID":7,"sName":"password=hunter22"}}}}}"#,
        ] {
            ic.intercept(&mut MessageInfo::new(text), false);
            let seen = got.lock().pop().expect("an event").data.to_string();
            assert!(!seen.contains("hunter22"), "{seen}");
        }
    }

    #[test]
    fn kills_deaths_drops_and_logins_become_events_once() {
        let hub = Arc::new(EventHub::default());
        let state = Arc::new(GameState::default());
        state.player.write().username = "Hero".into();
        state.monsters.write().push(crate::game::state::RoomMonster {
            mon_map_id: 3,
            name: "Slime".into(),
            ..Default::default()
        });
        let got = collect(&hub, EventKind::star_mask());
        let ic = EventInterceptor::new(hub, state);
        let feed = |text: &str| {
            let mut m = MessageInfo::new(text);
            ic.intercept(&mut m, false);
        };
        let kill = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"3":{"intHP":0}}}}}"#;
        feed(kill);
        feed(kill);
        feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","p":{"hero":{"intHP":0}}}}}"#);
        feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"dropItem","items":{"7":{"ItemID":7,"sName":"Gem","iQty":2}}}}}"#);
        feed("%xt%loginResponse%-1%true%42%Hero%");
        let kinds: Vec<_> = got.lock().iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            [EventKind::MonsterKilled, EventKind::PlayerDied, EventKind::Drop, EventKind::Login]
        );
        assert_eq!(got.lock()[2].data["items"][0]["name"], "Gem");
        assert_eq!(got.lock()[2].data["items"][0]["temp"], false, "no bTemp means not temporary");
        assert_eq!(got.lock()[3].data["username"], "Hero");
    }

    #[test]
    fn packet_events_are_redacted_and_only_sent_when_named() {
        let hub = Arc::new(EventHub::default());
        let star = collect(&hub, EventKind::star_mask());
        let packets = collect(&hub, EventKind::PacketOut.bit());
        let ic = EventInterceptor::new(hub, Arc::new(GameState::default()));
        let mut m = MessageInfo::new("<pword><![CDATA[hunter2]]></pword>");
        ic.intercept(&mut m, true);
        assert!(star.lock().is_empty());
        let text = packets.lock()[0].data["text"].as_str().unwrap().to_string();
        assert!(!text.contains("hunter2"), "{text}");
    }
}

/// The events as a Markdown table (section 8 of the protocol document).
pub fn events_markdown() -> String {
    let mut out = String::from("| event | data |\n|---|---|\n");
    for k in EventKind::ALL {
        out.push_str(&format!("| `{}` | {} |\n", k.as_str(), k.data_doc().replace('|', "/")));
    }
    out
}

#[cfg(test)]
mod doc_tests {
    use super::*;

    const BEGIN: &str = "<!-- EVENTS:BEGIN -->\n";
    const END: &str = "<!-- EVENTS:END -->";

    /// `docs/CONTROL-PROTOCOL.md` section 8 lists the events. Run with
    /// `BEASTQUEST_WRITE_PROTOCOL_DOC=1` to rewrite it after changing them.
    #[test]
    fn protocol_doc_lists_the_events() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/CONTROL-PROTOCOL.md");
        let doc = std::fs::read_to_string(&path).expect("protocol doc");
        let start = doc.find(BEGIN).expect("begin marker") + BEGIN.len();
        let end = doc.find(END).expect("end marker");
        let table = events_markdown();
        if std::env::var_os("BEASTQUEST_WRITE_PROTOCOL_DOC").is_some() {
            let new = format!("{}{}{}", &doc[..start], table, &doc[end..]);
            std::fs::write(&path, new).expect("write doc");
            return;
        }
        assert_eq!(&doc[start..end], table, "run with BEASTQUEST_WRITE_PROTOCOL_DOC=1 to refresh the doc");
        for k in EventKind::ALL {
            assert!(!k.data_doc().contains('\u{2014}'), "{}", k.as_str());
        }
    }
}
