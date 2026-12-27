//! What Beast Sense knows about the run in progress: what it earned, what happened, and what the
//! quests still need.
//!
//! It only listens. Everything comes from events the app already publishes and from the game
//! state it already holds; nothing here calls the game or sends a packet.
//!
//! Each number has one source. Kills and drops are the run record's own counters. Deaths,
//! relogins and the timeline come from events. Gold, experience and class points are summed from
//! the game's payout message. A purchase, a sale or a quest step counts only when the server's
//! reply says it worked. Of an incoming packet, only the command names in [`field`] are read;
//! the rest is skipped before parsing, the login answer included, and no packet is kept.

use crate::Bot;
use crate::control::events::{BotEvent, EventKind};
use crate::engine::run_record::Scrubber;
use crate::script_library::data::RefData;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Packet commands and fields read here.
///
/// UNCONFIRMED AGAINST THE LIVE GAME: [`CLASS_POINTS`] as the points one payout gave (seen once
/// in a capture, its meaning is inferred), [`XP_TO_LEVEL`] in [`LEVEL_UP`] and
/// [`USER_DATA`], and the buy reply's [`BUY_SUCCESS`]. When a field is absent the number stays
/// unknown; nothing is estimated in its place.
pub mod field {
    pub const PAYOUT: &str = "addGoldExp";
    pub const GOLD: &str = "intGold";
    pub const XP: &str = "intExp";
    pub const CLASS_POINTS: &str = "iCP";
    pub const LEVEL_UP: &str = "levelUp";
    pub const USER_DATA: &str = "initUserData";
    pub const XP_TO_LEVEL: &str = "intExpToLevel";
    pub const ACCEPT_QUEST: &str = "acceptQuest";
    pub const TURN_IN: &str = "ccqr";
    pub const BUY: &str = "buyItem";
    pub const BUY_SUCCESS: &str = "bitSuccess";
    pub const SELL: &str = "sellItem";
    pub const SUCCESS: &str = "bSuccess";

    pub const READ: [&str; 7] = [PAYOUT, LEVEL_UP, USER_DATA, ACCEPT_QUEST, TURN_IN, BUY, SELL];
}

/// Lines kept in one run's timeline; the oldest go first.
pub const MAX_ENTRIES: usize = 1000;
/// A repeat folds into one of this many latest lines.
const FOLD_BACK: usize = 6;
const MAX_TEXT: usize = 200;
/// Saved next to the run record, as `<run id>.sense.json`.
const SAVED_SUFFIX: &str = ".sense.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Drop,
    Kill,
    Death,
    Quest,
    Shop,
    /// The run itself: start, relogin, recovery, why it stopped.
    Run,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Seconds since the run started, of the latest repeat.
    pub at_s: u64,
    pub kind: Kind,
    /// Plain words; may hold text from the game.
    pub text: String,
    pub count: u64,
}

/// A run's timeline and totals, as kept on disk and as the owner saves it. It holds no account,
/// server or player name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedRun {
    pub run_id: String,
    pub name: String,
    pub duration_s: u64,
    pub gold: Option<i64>,
    pub xp: Option<i64>,
    pub class_points: Option<i64>,
    pub kills: u64,
    pub drops: u64,
    pub deaths: u64,
    /// Older lines that did not fit.
    pub lines_dropped: u64,
    pub timeline: Vec<Entry>,
}

/// An amount this run, and the same per hour. Both unknown until the game said it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub total: Option<i64>,
    pub per_hour: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub name: String,
    pub have: i64,
    /// `None` when the script names no number.
    pub need: Option<i64>,
    pub per_hour: Option<i64>,
}

/// "How is my run going?"
#[derive(Clone, Debug)]
pub struct RunView {
    pub name: String,
    pub running: bool,
    /// How it ended: the record's outcome and its reason in plain words.
    pub ended: Option<(String, String)>,
    pub elapsed: Duration,
    pub gold: Tally,
    pub xp: Tally,
    pub class_points: Tally,
    pub kills: Tally,
    pub drops: Tally,
    pub wanted: Vec<Wanted>,
    pub to_goal: Option<Duration>,
    pub to_level: Option<Duration>,
    /// Set after a logout: how old these values are.
    pub old_for: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Need {
    pub item: String,
    pub have: i64,
    pub need: i64,
    /// Map and monster, when the tables on this computer name one.
    pub source: Option<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestNeeds {
    pub name: String,
    pub needs: Vec<Need>,
}

struct Run {
    saved: SavedRun,
    started: Instant,
    /// When it ended; `None` while it runs.
    ended: Option<Instant>,
    end: Option<(String, String)>,
    kills0: u64,
    drops0: u64,
    wanted: Vec<Wanted>,
    wanted0: Vec<i64>,
    entries: VecDeque<Entry>,
}

#[derive(Default)]
struct State {
    run: Option<Run>,
    xp_to_level: Option<i64>,
    logged_out: Option<Instant>,
    quests_at_logout: Vec<QuestNeeds>,
}

/// One tab's recorder.
pub struct Sense {
    state: Mutex<State>,
    revision: AtomicU64,
    parsed: AtomicU64,
}

impl Sense {
    /// Starts listening to `bot`. Keep the returned handle; call once per tab.
    pub fn attach(bot: &Arc<Bot>) -> Arc<Self> {
        let sense = Arc::new(Self { state: Mutex::default(), revision: AtomicU64::new(0), parsed: AtomicU64::new(0) });
        let mask = [
            EventKind::PacketIn,
            EventKind::MonsterKilled,
            EventKind::PlayerDied,
            EventKind::Drop,
            EventKind::Login,
            EventKind::Logout,
            EventKind::BotStarted,
            EventKind::BotStopped,
            EventKind::BotRecovered,
        ]
        .into_iter()
        .fold(0, |m, k| m | k.bit());
        let (me, tab) = (Arc::downgrade(&sense), Arc::downgrade(bot));
        bot.events.subscribe(
            mask,
            Arc::new(move |event: &BotEvent| {
                if let (Some(sense), Some(bot)) = (me.upgrade(), tab.upgrade()) {
                    sense.on_event(&bot, event, crate::clock::now());
                }
            }),
        );
        if let Some(run) = bot.runner.runs().current() {
            sense.on_event(bot, &BotEvent { kind: EventKind::BotStarted, data: run.started_payload() }, crate::clock::now());
        }
        sense
    }

    /// Changes whenever something was recorded: a page redraws from this, not from a timer.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    fn on_event(&self, bot: &Arc<Bot>, event: &BotEvent, now: Instant) {
        let data = &event.data;
        let text = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or("");
        match event.kind {
            EventKind::PacketIn => self.on_packet(bot, text("text"), now),
            EventKind::BotStarted => self.start(bot, text("run_id"), text("name"), text("kind"), now),
            EventKind::BotStopped => self.stop(bot, data, now),
            EventKind::MonsterKilled => {
                let name = text("name");
                let name = if name.is_empty() { "a monster" } else { name };
                self.add(bot, Kind::Kill, &format!("Killed {name}"), 1, now);
            }
            EventKind::PlayerDied => {
                if let Some(run) = self.state.lock().run.as_mut().filter(|r| r.ended.is_none()) {
                    run.saved.deaths += 1;
                }
                self.add(bot, Kind::Death, "Died", 1, now);
            }
            EventKind::Drop => {
                for item in data.get("items").and_then(Value::as_array).into_iter().flatten() {
                    let name = item.get("name").and_then(Value::as_str).unwrap_or("an item");
                    let qty = item.get("qty").and_then(Value::as_u64).unwrap_or(1);
                    self.add(bot, Kind::Drop, &format!("Drop: {name}"), qty, now);
                }
            }
            EventKind::Login => {
                let was_out = self.state.lock().logged_out.take().is_some();
                if was_out {
                    self.add(bot, Kind::Run, "Logged in again", 1, now);
                    self.changed();
                }
            }
            EventKind::Logout => {
                let quests = quests_now(bot, None);
                {
                    let mut state = self.state.lock();
                    state.logged_out = Some(now);
                    state.quests_at_logout = quests;
                    state.xp_to_level = None;
                }
                self.add(bot, Kind::Run, "Logged out", 1, now);
                self.changed();
            }
            EventKind::BotRecovered => self.add(bot, Kind::Run, "Recovered", 1, now),
            _ => {}
        }
    }

    /// Reads the few commands in [`field::READ`]; everything else is left after finding its name.
    fn on_packet(&self, bot: &Arc<Bot>, packet: &str, now: Instant) {
        if !packet.starts_with('{') {
            return;
        }
        let Some(name) = packet.split_once("\"cmd\":\"").and_then(|(_, rest)| rest.split('"').next()) else {
            return;
        };
        if !field::READ.contains(&name) {
            return;
        }
        self.parsed.fetch_add(1, Ordering::Relaxed);
        let Ok(root) = serde_json::from_str::<Value>(packet) else { return };
        let Some(o) = root.pointer("/b/o") else { return };
        let int = |v: Option<&Value>| v.and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
        let get = |key: &str| int(o.get(key));
        let item_name = |id: i64| {
            bot.state
                .shop
                .read()
                .as_ref()
                .and_then(|s| s.items.iter().find(|i| i64::from(i.item_id) == id).map(|i| i.name.clone()))
        };
        match o.get("cmd").and_then(Value::as_str).unwrap_or("") {
            field::PAYOUT => {
                if let Some(run) = self.state.lock().run.as_mut().filter(|r| r.ended.is_none()) {
                    for (sum, key) in [
                        (&mut run.saved.gold, field::GOLD),
                        (&mut run.saved.xp, field::XP),
                        (&mut run.saved.class_points, field::CLASS_POINTS),
                    ] {
                        if let Some(n) = get(key) {
                            *sum = Some(sum.unwrap_or(0).saturating_add(n));
                        }
                    }
                }
                self.changed();
            }
            field::LEVEL_UP => {
                self.state.lock().xp_to_level = get(field::XP_TO_LEVEL);
                self.add(bot, Kind::Run, "Level up", 1, now);
                self.changed();
            }
            field::USER_DATA => {
                let me = i64::from(bot.state.snapshot().uid);
                if me > 0 && get("uid").is_some_and(|uid| uid != me) {
                    return;
                }
                if let Some(to) = int(o.get("data").and_then(|d| d.get(field::XP_TO_LEVEL))) {
                    self.state.lock().xp_to_level = Some(to);
                    self.changed();
                }
            }
            cmd @ (field::ACCEPT_QUEST | field::TURN_IN) => {
                if get(field::SUCCESS) != Some(1) {
                    return;
                }
                let Some(id) = get("QuestID") else { return };
                let name = bot
                    .state
                    .quest_list()
                    .iter()
                    .find(|q| i64::from(q.id) == id)
                    .map_or_else(|| format!("#{id}"), |q| q.name.clone());
                let what = if cmd == field::TURN_IN { "turned in" } else { "taken" };
                self.add(bot, Kind::Quest, &format!("Quest {what}: {name}"), 1, now);
            }
            field::BUY => {
                if get(field::BUY_SUCCESS) != Some(1) {
                    return;
                }
                let name = get("ItemID").and_then(item_name).unwrap_or_else(|| "an item".into());
                self.add(bot, Kind::Shop, &format!("Bought {name}"), 1, now);
            }
            field::SELL => {
                if get(field::SUCCESS) != Some(1) {
                    return;
                }
                let stack = get("CharItemID");
                let name = bot
                    .state
                    .inventory
                    .read()
                    .iter()
                    .find(|i| Some(i64::from(i.char_item_id)) == stack)
                    .map_or_else(|| "an item".into(), |i| i.name.clone());
                let qty = get("iQty").and_then(|n| u64::try_from(n).ok()).unwrap_or(1);
                self.add(bot, Kind::Shop, &format!("Sold {name}"), qty, now);
            }
            _ => {}
        }
    }

    fn start(&self, bot: &Arc<Bot>, run_id: &str, name: &str, kind: &str, now: Instant) {
        // Progress keeps the last runner's goals after it ends, so only a run the runner itself
        // started has any; a C# script has none.
        let goals = match kind {
            "gbot" | "quest_chain" => bot.progress.hunt_and_targets().1,
            _ => Vec::new(),
        };
        let wanted: Vec<Wanted> = goals
            .iter()
            .map(|g| Wanted {
                name: g.name.clone(),
                have: owned(bot, &g.name),
                need: (g.qty > 0).then_some(g.qty),
                per_hour: None,
            })
            .collect();
        self.state.lock().run = Some(Run {
            saved: SavedRun { run_id: run_id.into(), name: name.into(), ..SavedRun::default() },
            started: now,
            ended: None,
            end: None,
            kills0: bot.state.kill_count(),
            drops0: bot.state.drop_count(),
            wanted0: wanted.iter().map(|w| w.have).collect(),
            wanted,
            entries: VecDeque::new(),
        });
        self.add(bot, Kind::Run, "Run started", 1, now);
    }

    fn stop(&self, bot: &Arc<Bot>, record: &Value, now: Instant) {
        let id = record.get("run_id").and_then(Value::as_str).unwrap_or("");
        let reason = record.get("reason").and_then(Value::as_str).unwrap_or("");
        if self.state.lock().run.as_ref().is_none_or(|r| r.ended.is_some() || r.saved.run_id != id) {
            return;
        }
        self.add(bot, Kind::Run, &format!("Run ended. {reason}"), 1, now);
        let saved = {
            let mut state = self.state.lock();
            let Some(run) = state.run.as_mut() else { return };
            refresh(run, bot);
            // The record's own totals, so the two never disagree.
            let total = |key: &str| record.get("totals").and_then(|t| t.get(key)).and_then(Value::as_u64);
            run.saved.kills = total("kills").unwrap_or(run.saved.kills);
            run.saved.drops = total("drops").unwrap_or(run.saved.drops);
            run.ended = Some(now);
            let outcome = record.get("outcome").and_then(Value::as_str).unwrap_or("error");
            run.end = Some((outcome.into(), Scrubber::for_bot(bot).clean(reason, MAX_TEXT)));
            run.saved.duration_s = now.saturating_duration_since(run.started).as_secs();
            run.saved.timeline = run.entries.iter().cloned().collect();
            run.saved.clone()
        };
        self.changed();
        let runs = bot.runner.runs();
        if runs.store().is_some() {
            let dir = runs.resolved_dir();
            let _ = crate::clock::Builder::new().name("beast-sense-save".into()).spawn(move || {
                if let Err(e) = keep(&dir, &saved) {
                    tracing::warn!("[Beast Sense] the run's timeline was not saved: {e}");
                }
            });
        }
    }

    /// Adds a timeline line to the running run, folding a repeat into a recent one.
    fn add(&self, bot: &Arc<Bot>, kind: Kind, text: &str, count: u64, now: Instant) {
        let mut state = self.state.lock();
        let Some(run) = state.run.as_mut().filter(|r| r.ended.is_none()) else { return };
        let text = Scrubber::for_bot(bot).clean(text, MAX_TEXT);
        let at_s = now.saturating_duration_since(run.started).as_secs();
        let recent = run.entries.iter().rev().take(FOLD_BACK).position(|e| e.kind == kind && e.text == text);
        let entry = match recent.and_then(|back| run.entries.remove(run.entries.len() - 1 - back)) {
            Some(e) => Entry { at_s, count: e.count.saturating_add(count), ..e },
            None => Entry { at_s, kind, text, count },
        };
        if run.entries.len() >= MAX_ENTRIES {
            run.entries.pop_front();
            run.saved.lines_dropped += 1;
        }
        run.entries.push_back(entry);
        drop(state);
        self.changed();
    }

    /// The current or last run; `None` before the first one. Reads only.
    pub fn run_view(&self, bot: &Bot, now: Instant) -> Option<RunView> {
        let mut state = self.state.lock();
        let xp_to_level = state.xp_to_level;
        let old_for = state.logged_out.map(|at| now.saturating_duration_since(at));
        let run = state.run.as_mut()?;
        if run.ended.is_none() && old_for.is_none() {
            refresh(run, bot);
        }
        let elapsed = run.ended.unwrap_or(now).saturating_duration_since(run.started);
        let secs = elapsed.as_secs_f64();
        // No rate in the first ten seconds: one payout would read as thousands an hour.
        let rate = |n: i64| (secs >= 10.0).then(|| (n as f64 * 3600.0 / secs).round() as i64);
        let tally = |total: Option<i64>| Tally { total, per_hour: total.and_then(rate) };
        let count = |n: u64| tally(Some(i64::try_from(n).unwrap_or(i64::MAX)));
        let mut wanted = run.wanted.clone();
        for (w, start) in wanted.iter_mut().zip(&run.wanted0) {
            w.per_hour = rate((w.have - start).max(0));
        }
        let time_for = |left: i64, per_hour: Option<i64>| {
            let per_hour = per_hour.filter(|r| *r > 0)?;
            Some(Duration::from_secs((left.max(0) as f64 * 3600.0 / per_hour as f64).round() as u64))
        };
        let live = run.ended.is_none() && old_for.is_none();
        // The goal is reached when its slowest item is.
        let to_goal = wanted
            .iter()
            .filter(|w| w.need.is_some_and(|n| w.have < n))
            .map(|w| time_for(w.need.unwrap_or(0) - w.have, w.per_hour))
            .collect::<Option<Vec<_>>>()
            .and_then(|times| times.into_iter().max())
            .filter(|_| live);
        let xp = tally(run.saved.xp);
        let to_level = xp_to_level
            .filter(|_| live)
            .and_then(|to| time_for(to - bot.state.snapshot().xp, xp.per_hour));
        Some(RunView {
            name: run.saved.name.clone(),
            running: run.ended.is_none(),
            ended: run.end.clone(),
            elapsed,
            gold: tally(run.saved.gold),
            xp,
            class_points: tally(run.saved.class_points),
            kills: count(run.saved.kills),
            drops: count(run.saved.drops),
            wanted,
            to_goal,
            to_level,
            old_for,
        })
    }

    /// The timeline, oldest first, and how many older lines did not fit.
    pub fn timeline(&self) -> (Vec<Entry>, u64) {
        self.state.lock().run.as_ref().map_or_else(Default::default, |r| {
            (r.entries.iter().cloned().collect(), r.saved.lines_dropped)
        })
    }

    /// "What does this quest still need?" After a logout, what was true at the logout.
    pub fn quests(&self, bot: &Bot, data: Option<&RefData>) -> Vec<QuestNeeds> {
        let state = self.state.lock();
        if state.logged_out.is_some() {
            return state.quests_at_logout.clone();
        }
        drop(state);
        quests_now(bot, data)
    }

    /// The run as a file the owner saves. It holds no account, server or player name.
    pub fn export(&self, bot: &Bot, now: Instant) -> Option<String> {
        let view = self.run_view(bot, now)?;
        let state = self.state.lock();
        let run = state.run.as_ref()?;
        let mut saved = run.saved.clone();
        saved.duration_s = view.elapsed.as_secs();
        saved.timeline = run.entries.iter().cloned().collect();
        serde_json::to_string_pretty(&json!(saved)).ok()
    }
}

/// Brings the counters read from the game state up to date.
fn refresh(run: &mut Run, bot: &Bot) {
    run.saved.kills = bot.state.kill_count().saturating_sub(run.kills0);
    run.saved.drops = bot.state.drop_count().saturating_sub(run.drops0);
    for w in &mut run.wanted {
        w.have = owned(bot, &w.name);
    }
}

fn owned(bot: &Bot, item: &str) -> i64 {
    i64::from(bot.state.item_qty(0, item, false).max(bot.state.item_qty(0, item, true)))
}

fn quests_now(bot: &Bot, data: Option<&RefData>) -> Vec<QuestNeeds> {
    bot.state
        .quest_list()
        .into_iter()
        .filter(|q| q.accepted)
        .map(|q| QuestNeeds {
            needs: q
                .reqs
                .iter()
                .map(|r| Need {
                    item: r.name.clone(),
                    have: i64::from(bot.state.item_qty(r.item_id, &r.name, r.is_temp)),
                    need: i64::from(r.required),
                    source: data
                        .and_then(|d| d.drop_sources(&r.name).first().map(|s| (s.map.clone(), s.monster.clone()))),
                })
                .collect(),
            name: q.name,
        })
        .collect()
}

/// Writes the run's timeline beside its record, and removes the timelines whose record is gone.
fn keep(dir: &Path, run: &SavedRun) -> std::io::Result<()> {
    if !crate::engine::run_record::is_run_id(&run.run_id) {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    for entry in std::fs::read_dir(dir)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(id) = name.strip_suffix(SAVED_SUFFIX)
            && id != run.run_id
            && !dir.join(format!("{id}.json")).exists()
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let path = dir.join(format!("{}{SAVED_SUFFIX}", run.run_id));
    std::fs::write(path, serde_json::to_vec(run)?)
}

#[cfg(test)]
#[path = "sense_tests.rs"]
mod tests;
