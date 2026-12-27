//! Drop filter: which item drops to take and which to throw away, acted on one at a time.
//!
//! A filter has three parts:
//! - `keep`: rules for drops to pick up.
//! - `reject`: rules for drops to throw away.
//! - `reject_others`: throw away every drop that no `keep` rule matches.
//!
//! A rule is one of:
//! - a plain item name, any case: `Frogzard Tooth`
//! - a name with `*` wildcards: `*Tooth`, `Diamond*`
//! - an item ID: `#12345`
//! - a category in brackets: `[Item]`, `[Quest Item]`, `[Sword]`, or `[AC]` for drops tagged as
//!   AdventureCoins items.
//!
//! `keep` wins over `reject`. A filter that would throw away every drop is refused with a reason.
//!
//! Actions go out one at a time with a gap ([`DropPacer`]). When the server says to slow down,
//! the pacer backs off hard and doubles the wait on each further warning.

use crate::home_path::HomeDisplay;
use crate::Bot;
use crate::engine::pace::{Bag, DropAsks};
use crate::host::FlashArg;
use crate::state::DropItem;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// Longest rule list accepted, so a pasted list cannot slow every drop check.
pub const MAX_RULES: usize = 500;
/// Longest single rule.
pub const MAX_RULE_LEN: usize = 120;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DropFilter {
    pub keep: Vec<String>,
    pub reject: Vec<String>,
    pub reject_others: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Rule {
    Name(String),
    Glob(Vec<String>, bool, bool),
    Id(i32),
    Category(String),
    Ac,
}

impl Rule {
    fn parse(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Err("a rule is empty".into());
        }
        if s.chars().count() > MAX_RULE_LEN {
            return Err(format!("the rule \"{}...\" is longer than {MAX_RULE_LEN} characters", s.chars().take(20).collect::<String>()));
        }
        if let Some(id) = s.strip_prefix('#') {
            let id: i32 = id
                .trim()
                .parse()
                .map_err(|_| format!("\"{s}\" starts with # but is not an item ID"))?;
            if id <= 0 {
                return Err(format!("\"{s}\" is not a valid item ID"));
            }
            return Ok(Self::Id(id));
        }
        if let Some(inner) = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            let inner = inner.trim();
            if inner.is_empty() {
                return Err("\"[]\" names no category".into());
            }
            if inner.eq_ignore_ascii_case("ac") {
                return Ok(Self::Ac);
            }
            return Ok(Self::Category(inner.to_lowercase()));
        }
        let lower = crate::gbot::straight_quotes(s).to_lowercase();
        if lower.contains('*') {
            let parts: Vec<String> = lower.split('*').map(str::to_string).collect();
            let starts = !lower.starts_with('*');
            let ends = !lower.ends_with('*');
            return Ok(Self::Glob(parts, starts, ends));
        }
        Ok(Self::Name(lower))
    }

    fn matches(&self, drop: &DropItem) -> bool {
        match self {
            Self::Name(n) => crate::gbot::straight_quotes(&drop.name).to_lowercase() == *n,
            Self::Glob(parts, anchored_start, anchored_end) => {
                let name = crate::gbot::straight_quotes(&drop.name).to_lowercase();
                glob_match(parts, *anchored_start, *anchored_end, &name)
            }
            Self::Id(id) => drop.id == *id,
            Self::Category(c) => drop.category.to_lowercase() == *c,
            Self::Ac => drop.is_ac,
        }
    }

    /// Whether this rule matches every possible drop.
    fn is_universal(&self) -> bool {
        matches!(self, Self::Glob(parts, _, _) if parts.iter().all(String::is_empty))
    }
}

/// `parts` is the pattern split on `*`. Anchors say whether the first and last parts must sit at
/// the start and end of the name.
fn glob_match(parts: &[String], anchored_start: bool, anchored_end: bool, name: &str) -> bool {
    let mut pos = 0usize;
    let last = parts.len().saturating_sub(1);
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 && anchored_start {
            if !name.starts_with(part.as_str()) {
                return false;
            }
            pos = part.len();
            continue;
        }
        if i == last && anchored_end {
            return name.len() >= pos + part.len() && name.ends_with(part.as_str());
        }
        match name[pos..].find(part.as_str()) {
            Some(at) => pos += at + part.len(),
            None => return false,
        }
    }
    true
}

/// What the filter says about one drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Keep,
    Reject,
    /// No rule speaks for it: leave it on the drop list for the owner.
    Leave,
}

/// A checked filter, ready to judge drops.
#[derive(Clone, Debug)]
pub struct CompiledFilter {
    source: DropFilter,
    keep: Vec<Rule>,
    reject: Vec<Rule>,
}

impl CompiledFilter {
    pub fn source(&self) -> &DropFilter {
        &self.source
    }

    pub fn decide(&self, drop: &DropItem) -> Decision {
        if self.keep.iter().any(|r| r.matches(drop)) {
            Decision::Keep
        } else if self.source.reject_others || self.reject.iter().any(|r| r.matches(drop)) {
            Decision::Reject
        } else {
            Decision::Leave
        }
    }
}

impl DropFilter {
    /// Checks the rules and refuses a filter that would throw away every drop.
    pub fn compile(&self) -> Result<CompiledFilter, String> {
        if self.keep.len() + self.reject.len() > MAX_RULES {
            return Err(format!("The filter has more than {MAX_RULES} rules."));
        }
        let keep = self
            .keep
            .iter()
            .map(|r| Rule::parse(r))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Keep list: {e}."))?;
        let reject = self
            .reject
            .iter()
            .map(|r| Rule::parse(r))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Reject list: {e}."))?;
        if keep.is_empty() && self.reject_others {
            return Err(
                "Refused: \"reject everything not kept\" is on but the keep list is empty, so every drop would be thrown away. Add at least one item to keep."
                    .into(),
            );
        }
        if keep.is_empty() && reject.iter().any(Rule::is_universal) {
            return Err(
                "Refused: the reject list has a rule that matches every item and nothing is kept, so every drop would be thrown away. Add at least one item to keep."
                    .into(),
            );
        }
        Ok(CompiledFilter {
            source: self.clone(),
            keep,
            reject,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.keep.is_empty() && self.reject.is_empty() && !self.reject_others
    }

    /// One rule per line, blank lines and `//` comments skipped. Used by the editor.
    pub fn rules_from_text(text: &str) -> Vec<String> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("//"))
            .map(str::to_string)
            .collect()
    }
}

/// Spacing for drop actions: one action per `gap`, and a hard back-off when the server says to
/// slow down. Pure: every method takes the current time, so tests drive it with fake instants.
#[derive(Clone, Debug)]
pub struct DropPacer {
    pub gap: Duration,
    pub backoff_start: Duration,
    pub backoff_max: Duration,
    /// How long without a slow-down warning before the back-off is forgotten.
    pub calm_after: Duration,
    backoff: Duration,
    next_at: Option<Instant>,
    last_warning: Option<Instant>,
}

impl Default for DropPacer {
    fn default() -> Self {
        Self::new(
            Duration::from_millis(1000),
            Duration::from_secs(8),
            Duration::from_secs(60),
        )
    }
}

impl DropPacer {
    pub fn new(gap: Duration, backoff_start: Duration, backoff_max: Duration) -> Self {
        Self {
            gap,
            backoff_start,
            backoff_max: backoff_max.max(backoff_start),
            calm_after: Duration::from_secs(30),
            backoff: Duration::ZERO,
            next_at: None,
            last_warning: None,
        }
    }

    pub fn ready(&self, now: Instant) -> bool {
        self.next_at.is_none_or(|t| now >= t)
    }

    /// When the next action may go out, if it has to wait.
    pub fn next_at(&self) -> Option<Instant> {
        self.next_at
    }

    /// The current back-off, zero when the server has not complained lately.
    pub fn backoff(&self) -> Duration {
        self.backoff
    }

    /// Call right after an action goes out.
    pub fn record_action(&mut self, now: Instant) {
        if self
            .last_warning
            .is_some_and(|w| now.saturating_duration_since(w) >= self.calm_after)
        {
            self.backoff = Duration::ZERO;
            self.last_warning = None;
        }
        self.next_at = Some(now + self.gap);
    }

    /// Call when the server says to slow down: wait the back-off, doubling it each time.
    pub fn slow_down(&mut self, now: Instant) {
        self.backoff = if self.backoff.is_zero() {
            self.backoff_start
        } else {
            (self.backoff * 2).min(self.backoff_max)
        };
        self.last_warning = Some(now);
        let until = now + self.backoff;
        self.next_at = Some(self.next_at.map_or(until, |t| t.max(until)));
    }
}

/// One thing to do about one drop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropAction {
    Pickup { id: i32, name: String },
    Reject { id: i32, name: String },
}

/// Sets or clears the tab's script filter: the drop rules of what is running on the tab (a
/// `.gbot`'s drop filter, or a C# script's keep list). It wins over the owner's filter while set,
/// and acts one paced action at a time like any filter. Refused, with the reason, when it would
/// throw every drop away.
pub fn set_script_drops(bot: &Arc<Bot>, filter: Option<&DropFilter>) -> Result<(), String> {
    bot.drop_governor.set_script_filter(filter)?;
    if filter.is_some() {
        bot.drop_governor.ensure_worker(bot);
    }
    Ok(())
}

/// Where the owner's drop filter is kept between launches, beside the other settings.
pub fn saved_path() -> std::path::PathBuf {
    crate::privacy::data_dir().join("drop-filter.json")
}

/// The saved owner filter. No file means none; a file that no longer passes the checks is
/// reported and not used.
pub fn load_saved(path: &std::path::Path) -> Result<Option<DropFilter>, String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("could not read {}: {e}", path.shown())),
    };
    let filter: DropFilter = serde_json::from_str(&raw)
        .map_err(|e| format!("{} is not a drop filter: {e}", path.shown()))?;
    if filter.is_empty() {
        return Ok(None);
    }
    filter.compile()?;
    Ok(Some(filter))
}

static SAVED_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Counts up on every save, so the app can hand a new owner filter to every open tab.
pub fn saved_generation() -> u64 {
    SAVED_GENERATION.load(Ordering::Acquire)
}

/// Saves (or with `None` removes) the owner filter. Refused filters are never written.
pub fn save(path: &std::path::Path, filter: Option<&DropFilter>) -> Result<(), String> {
    let result = write_saved(path, filter);
    if result.is_ok() {
        SAVED_GENERATION.fetch_add(1, Ordering::AcqRel);
    }
    result
}

fn write_saved(path: &std::path::Path, filter: Option<&DropFilter>) -> Result<(), String> {
    match filter.filter(|f| !f.is_empty()) {
        None => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("could not clear {}: {e}", path.shown())),
        },
        Some(f) => {
            f.compile()?;
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            let text = serde_json::to_string_pretty(f).map_err(|e| e.to_string())? + "\n";
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, text).map_err(|e| format!("could not save the drop filter: {e}"))?;
            std::fs::rename(&tmp, path).map_err(|e| format!("could not save the drop filter: {e}"))
        }
    }
}

/// Who set the filter that is in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterSource {
    /// The owner (Drop filter window) or a control client.
    Owner,
    /// The running script or quest chain; cleared when it stops.
    Script,
}

/// Per-bot drop filter state: the filters in force, the pacer and the worker thread.
pub struct DropGovernor {
    owner: RwLock<Option<CompiledFilter>>,
    script: RwLock<Option<CompiledFilter>>,
    pacer: Mutex<DropPacer>,
    /// Drops already turned down, so one in flight is not sent twice.
    acted: Mutex<HashMap<i32, Instant>>,
    /// Pickup requests, shared with the older pickup options.
    asks: Mutex<DropAsks>,
    born: Instant,
    /// The running file's Drop Delay, for the worker.
    file_delay: AtomicU64,
    worker_started: AtomicBool,
    actions_sent: std::sync::atomic::AtomicU64,
    warnings_seen: std::sync::atomic::AtomicU64,
}

impl Default for DropGovernor {
    fn default() -> Self {
        Self {
            owner: RwLock::new(None),
            script: RwLock::new(None),
            pacer: Mutex::new(DropPacer::default()),
            acted: Mutex::new(HashMap::new()),
            asks: Mutex::default(),
            born: crate::clock::now(),
            file_delay: AtomicU64::new(0),
            worker_started: AtomicBool::new(false),
            actions_sent: std::sync::atomic::AtomicU64::new(0),
            warnings_seen: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

/// How long a drop that was acted on is left alone before it may be tried again.
const RETRY_AFTER: Duration = Duration::from_secs(4);
/// Worker tick.
const TICK: Duration = Duration::from_millis(200);

impl DropGovernor {
    /// Whether any filter is in force (then the old pickup and reject options stand aside).
    pub fn is_active(&self) -> bool {
        self.script.read().is_some() || self.owner.read().is_some()
    }

    /// The filter in force and who set it. A script's filter wins while the script runs.
    pub fn current(&self) -> Option<(DropFilter, FilterSource)> {
        if let Some(f) = self.script.read().as_ref() {
            return Some((f.source().clone(), FilterSource::Script));
        }
        self.owner
            .read()
            .as_ref()
            .map(|f| (f.source().clone(), FilterSource::Owner))
    }

    /// The owner's filter, whether or not a script's filter is in force over it.
    pub fn owner_filter(&self) -> Option<DropFilter> {
        self.owner.read().as_ref().map(|f| f.source().clone())
    }

    pub fn set_owner_filter(&self, filter: Option<&DropFilter>) -> Result<(), String> {
        let compiled = filter.filter(|f| !f.is_empty()).map(DropFilter::compile).transpose()?;
        *self.owner.write() = compiled;
        Ok(())
    }

    pub fn set_script_filter(&self, filter: Option<&DropFilter>) -> Result<(), String> {
        let compiled = filter.filter(|f| !f.is_empty()).map(DropFilter::compile).transpose()?;
        *self.script.write() = compiled;
        Ok(())
    }

    pub fn pacer_snapshot(&self) -> DropPacer {
        self.pacer.lock().clone()
    }

    pub fn set_pacer(&self, pacer: DropPacer) {
        *self.pacer.lock() = pacer;
    }

    pub fn actions_sent(&self) -> u64 {
        self.actions_sent.load(Ordering::Acquire)
    }

    pub fn warnings_seen(&self) -> u64 {
        self.warnings_seen.load(Ordering::Acquire)
    }

    /// The server said "slow down".
    pub fn signal_slow_down(&self, now: Instant) {
        self.warnings_seen.fetch_add(1, Ordering::AcqRel);
        self.pacer.lock().slow_down(now);
    }

    /// Picks at most one action for `drops` at `now`, and books it with the pacer. Returns
    /// `None` when the pacer says wait, or nothing needs doing.
    pub fn next_action(&self, drops: &[DropItem], now: Instant) -> Option<DropAction> {
        self.next_action_with_room(drops, now, Bag::default(), |_| true)
    }

    /// [`Self::next_action`], leaving a kept drop waiting while `room` says it does not fit in
    /// the bag (the owner may make room; it is never turned down for that).
    pub fn next_action_with_room(
        &self,
        drops: &[DropItem],
        now: Instant,
        bag: Bag,
        room: impl Fn(&DropItem) -> bool,
    ) -> Option<DropAction> {
        let filter = {
            let script = self.script.read();
            match script.as_ref() {
                Some(f) => f.clone(),
                None => self.owner.read().as_ref()?.clone(),
            }
        };
        let mut pacer = self.pacer.lock();
        if !pacer.ready(now) {
            return None;
        }
        let mut acted = self.acted.lock();
        acted.retain(|_, at| now.saturating_duration_since(*at) < RETRY_AFTER);
        let mut sorted: Vec<&DropItem> = drops.iter().collect();
        sorted.sort_by_key(|d| d.id);
        let wanted: Vec<i32> = sorted
            .iter()
            .filter(|d| filter.decide(d) == Decision::Keep && room(d))
            .map(|d| d.id)
            .collect();
        let waiting: Vec<i32> = drops.iter().map(|d| d.id).collect();
        let name_of = |id: i32| drops.iter().find(|d| d.id == id).map_or_else(String::new, |d| d.name.clone());
        let action = if let Some(id) = self.ask(&wanted, &waiting, bag, self.file_delay.load(Ordering::Acquire), now) {
            DropAction::Pickup { id, name: name_of(id) }
        } else {
            let d = sorted
                .iter()
                .find(|d| !acted.contains_key(&d.id) && filter.decide(d) == Decision::Reject)?;
            acted.insert(d.id, now);
            DropAction::Reject { id: d.id, name: d.name.clone() }
        };
        pacer.record_action(now);
        self.actions_sent.fetch_add(1, Ordering::AcqRel);
        Some(action)
    }

    /// The drop to send a pickup for now, if any (see [`DropAsks`]).
    pub(crate) fn ask(&self, wanted: &[i32], waiting: &[i32], bag: Bag, delay_ms: u64, now: Instant) -> Option<i32> {
        let now = u64::try_from(now.saturating_duration_since(self.born).as_millis()).unwrap_or(u64::MAX);
        self.asks.lock().next(wanted, waiting, bag, delay_ms, now)
    }

    /// Hears that the game gave this drop.
    pub(crate) fn given(&self, id: i32) {
        self.asks.lock().given(id);
    }

    /// Whether the game did not give this drop and it now waits for the bag to change.
    pub(crate) fn is_held(&self, id: i32) -> bool {
        self.asks.lock().is_held(id)
    }

    /// Starts the worker thread once. It acts on drops while a filter is in force and the bot
    /// is logged in, and ends when the bot is dropped.
    pub fn ensure_worker(&self, bot: &Arc<Bot>) {
        if self.worker_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let weak: Weak<Bot> = Arc::downgrade(bot);
        let spawned = crate::clock::Builder::new()
            .name("beastquest-drop-filter".into())
            .spawn(move || {
                loop {
                    crate::clock::sleep(TICK);
                    let Some(bot) = weak.upgrade() else {
                        break;
                    };
                    if bot.is_shut_down() {
                        break;
                    }
                    if !bot.drop_governor.is_active() || !bot.is_logged_in() {
                        continue;
                    }
                    let drops = bot.state.drop_list();
                    if drops.is_empty() {
                        continue;
                    }
                    bot.drop_governor.file_delay.store(file_delay(&bot), Ordering::Release);
                    // A temp item takes no bag slot.
                    let room = |d: &DropItem| d.temp || crate::engine::world::has_room_for(&bot.state, &d.name);
                    if let Some(action) = bot.drop_governor.next_action_with_room(&drops, crate::clock::now(), bag(&bot), room) {
                        apply(&bot, &action);
                    }
                }
            });
        if spawned.is_err() {
            self.worker_started.store(false, Ordering::Release);
        }
    }
}

/// The running file's Drop Delay; 0 with no run.
pub(crate) fn file_delay(bot: &Bot) -> u64 {
    if bot.runner.is_running() { bot.runner.with_config(|c| c.drop_delay_ms()) } else { 0 }
}

/// The bag as drop requests remember it.
pub(crate) fn bag(bot: &Bot) -> Bag {
    (bot.state.inventory_list().len(), bot.read_player(|p| p.bag_slots))
}

fn apply(bot: &Bot, action: &DropAction) {
    match action {
        DropAction::Pickup { id, name } => {
            let room = bot.state.room_id();
            if let Err(e) = bot
                .capture
                .send_to_server(&format!("%xt%zm%getDrop%{room}%{id}%"))
            {
                bot.logs
                    .push_debug(format!("[Drop filter] Could not pick up {name}: {e}"));
            }
        }
        DropAction::Reject { id, name } => {
            bot.state.remove_drop(*id);
            if let Some(flash) = bot.flash() {
                let _ = flash.call_bool(
                    "rejectDrop",
                    &[FlashArg::from(name.as_str()), FlashArg::from(id.to_string())],
                );
            }
        }
    }
}

/// The text the game server sends when actions come too fast. Seen in community client code
/// (a `warning` message); not yet confirmed against the live server from this app.
pub const SLOW_DOWN_TEXT: &str = "slow down";

/// Whether an inbound message is the server's "slow down" warning.
pub fn is_slow_down_warning(text: &str) -> bool {
    let t = text.trim();
    let is_warning = t.starts_with("%xt%warning%")
        || (t.starts_with('{') && t.contains("\"warning\""));
    is_warning && t.to_ascii_lowercase().contains(SLOW_DOWN_TEXT)
}

/// The drop this message says the game gave, if it is that answer.
fn given_drop(message: &crate::capture::MessageInfo) -> Option<i32> {
    if !message.content.contains("getDrop") {
        return None;
    }
    let o = message.parsed_json()?.pointer("/b/o")?;
    let number = |key: &str| o.get(key).and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()));
    if o.get("cmd")?.as_str()? != "getDrop" || number("bSuccess") == Some(0) {
        return None;
    }
    i32::try_from(number("ItemID")?).ok()
}

/// Watches inbound messages for the server's slow-down warning and for the drops it gave, and
/// tells the governor.
pub struct SlowDownWatcher {
    governor: Arc<DropGovernor>,
}

impl SlowDownWatcher {
    pub fn new(governor: Arc<DropGovernor>) -> Self {
        Self { governor }
    }
}

impl crate::capture::Interceptor for SlowDownWatcher {
    fn priority(&self) -> i32 {
        -90
    }

    fn intercept(&self, message: &mut crate::capture::MessageInfo, outbound: bool) {
        if outbound {
            return;
        }
        if let Some(id) = given_drop(message) {
            self.governor.given(id);
        }
        if !message.content.contains("arning") {
            return;
        }
        if is_slow_down_warning(&message.content) {
            self.governor.signal_slow_down(crate::clock::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drop(id: i32, name: &str, category: &str, ac: bool) -> DropItem {
        DropItem {
            id,
            name: name.into(),
            qty: 1,
            is_ac: ac,
            category: category.into(),
            temp: false,
        }
    }

    fn filter(keep: &[&str], reject: &[&str], others: bool) -> DropFilter {
        DropFilter {
            keep: keep.iter().map(|s| s.to_string()).collect(),
            reject: reject.iter().map(|s| s.to_string()).collect(),
            reject_others: others,
        }
    }

    #[test]
    fn the_answer_to_a_pickup_is_read_from_the_game_message() {
        let id = |s: &str| given_drop(&crate::capture::MessageInfo::new(s));
        assert_eq!(id(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"getDrop","ItemID":77,"bSuccess":1,"iQty":4}}}"#), Some(77));
        assert_eq!(id(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"getDrop","ItemID":"77","bSuccess":"1"}}}"#), Some(77));
        assert_eq!(id(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"getDrop","ItemID":77,"bSuccess":0}}}"#), None);
        assert_eq!(id(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"dropItem","items":{"77":{}}}}}"#), None);
    }

    #[test]
    fn rules_match_names_globs_ids_categories_and_ac() {
        let f = filter(
            &["frogzard tooth", "Diamond*", "#77", "[Quest Item]", "[AC]"],
            &["*Junk*"],
            false,
        )
        .compile()
        .unwrap();
        assert_eq!(f.decide(&drop(1, "Frogzard Tooth", "Item", false)), Decision::Keep);
        assert_eq!(f.decide(&drop(2, "Diamond of Nulgath", "Item", false)), Decision::Keep);
        assert_eq!(f.decide(&drop(77, "Whatever", "Item", false)), Decision::Keep);
        assert_eq!(f.decide(&drop(3, "Scroll", "Quest Item", false)), Decision::Keep);
        assert_eq!(f.decide(&drop(4, "Shiny", "Item", true)), Decision::Keep);
        assert_eq!(f.decide(&drop(5, "Old Junk Pile", "Item", false)), Decision::Reject);
        assert_eq!(f.decide(&drop(6, "Feather", "Item", false)), Decision::Leave);
    }

    #[test]
    fn keep_wins_over_reject_and_reject_others_throws_the_rest() {
        let f = filter(&["Gem"], &["Gem", "Rock"], true).compile().unwrap();
        assert_eq!(f.decide(&drop(1, "Gem", "Item", false)), Decision::Keep);
        assert_eq!(f.decide(&drop(2, "Rock", "Item", false)), Decision::Reject);
        assert_eq!(f.decide(&drop(3, "Stick", "Item", false)), Decision::Reject);
    }

    #[test]
    fn filter_that_rejects_everything_is_refused_with_reason() {
        let e = filter(&[], &[], true).compile().unwrap_err();
        assert!(e.contains("every drop would be thrown away"), "{e}");
        let e = filter(&[], &["*"], false).compile().unwrap_err();
        assert!(e.contains("every drop would be thrown away"), "{e}");
        let e = filter(&[], &["**"], false).compile().unwrap_err();
        assert!(e.contains("matches every item"), "{e}");
        // With something kept it is allowed.
        assert!(filter(&["Gem"], &["*"], true).compile().is_ok());
        // The governor refuses it too and keeps what it had.
        let g = DropGovernor::default();
        g.set_owner_filter(Some(&filter(&["Gem"], &[], true))).unwrap();
        assert!(g.set_owner_filter(Some(&filter(&[], &[], true))).is_err());
        assert_eq!(g.current().unwrap().0.keep, vec!["Gem".to_string()]);
    }

    #[test]
    fn bad_rules_are_refused() {
        assert!(filter(&["#abc"], &[], false).compile().is_err());
        assert!(filter(&["[]"], &[], false).compile().is_err());
        assert!(filter(&["  "], &[], false).compile().is_err());
    }

    #[test]
    fn glob_anchors() {
        let f = filter(&["*tooth"], &["frog*"], false).compile().unwrap();
        assert_eq!(f.decide(&drop(1, "Big Tooth", "", false)), Decision::Keep);
        assert_eq!(f.decide(&drop(2, "Toothpick", "", false)), Decision::Leave);
        assert_eq!(f.decide(&drop(3, "Frog Leg", "", false)), Decision::Reject);
        assert_eq!(f.decide(&drop(4, "Leap Frog", "", false)), Decision::Leave);
    }

    #[test]
    fn actions_go_one_at_a_time_with_the_gap() {
        let g = DropGovernor::default();
        g.set_pacer(DropPacer::new(
            Duration::from_millis(1000),
            Duration::from_secs(8),
            Duration::from_secs(60),
        ));
        g.set_owner_filter(Some(&filter(&["Gem"], &[], true))).unwrap();
        let drops = vec![
            drop(1, "Gem", "Item", false),
            drop(2, "Rock", "Item", false),
            drop(3, "Stick", "Item", false),
        ];
        let t0 = Instant::now();
        assert_eq!(
            g.next_action(&drops, t0),
            Some(DropAction::Pickup { id: 1, name: "Gem".into() })
        );
        // Inside the gap nothing goes out, however many drops wait.
        assert_eq!(g.next_action(&drops, t0 + Duration::from_millis(10)), None);
        assert_eq!(g.next_action(&drops, t0 + Duration::from_millis(999)), None);
        // After the gap, the next drop (the one already acted on is skipped).
        assert_eq!(
            g.next_action(&drops, t0 + Duration::from_millis(1000)),
            Some(DropAction::Reject { id: 2, name: "Rock".into() })
        );
        assert_eq!(
            g.next_action(&drops, t0 + Duration::from_millis(2000)),
            Some(DropAction::Reject { id: 3, name: "Stick".into() })
        );
        assert_eq!(g.actions_sent(), 3);
    }

    #[test]
    fn slow_down_warning_backs_off_hard_and_doubles() {
        let g = DropGovernor::default();
        g.set_owner_filter(Some(&filter(&["Gem"], &[], true))).unwrap();
        let drops: Vec<DropItem> = (1..=10).map(|i| drop(i, "Rock", "Item", false)).collect();
        let t0 = Instant::now();
        assert!(g.next_action(&drops, t0).is_some());
        g.signal_slow_down(t0 + Duration::from_millis(100));
        // 8 s back-off from the warning, not the 1 s gap.
        assert_eq!(g.next_action(&drops, t0 + Duration::from_millis(1500)), None);
        assert_eq!(g.next_action(&drops, t0 + Duration::from_millis(8000)), None);
        assert!(g.next_action(&drops, t0 + Duration::from_millis(8100)).is_some());
        // A second warning doubles it.
        let t1 = t0 + Duration::from_millis(8200);
        g.signal_slow_down(t1);
        assert_eq!(g.pacer_snapshot().backoff(), Duration::from_secs(16));
        assert_eq!(g.next_action(&drops, t1 + Duration::from_millis(15_900)), None);
        assert!(g.next_action(&drops, t1 + Duration::from_millis(16_000)).is_some());
        // It never passes the cap.
        let mut p = DropPacer::default();
        let t = Instant::now();
        for _ in 0..10 {
            p.slow_down(t);
        }
        assert_eq!(p.backoff(), Duration::from_secs(60));
        // And it is forgotten after a calm spell.
        p.record_action(t + Duration::from_secs(31));
        assert_eq!(p.backoff(), Duration::ZERO);
        assert_eq!(g.warnings_seen(), 2);
    }

    #[test]
    fn script_filter_wins_while_set_and_leave_means_untouched() {
        let g = DropGovernor::default();
        assert!(!g.is_active());
        g.set_owner_filter(Some(&filter(&["Gem"], &[], false))).unwrap();
        g.set_script_filter(Some(&filter(&["Rock"], &[], false))).unwrap();
        assert_eq!(g.current().unwrap().1, FilterSource::Script);
        let t0 = Instant::now();
        let drops = vec![drop(1, "Gem", "", false), drop(2, "Rock", "", false)];
        assert_eq!(g.next_action(&drops, t0), Some(DropAction::Pickup { id: 2, name: "Rock".into() }));
        assert_eq!(g.next_action(&drops, t0 + Duration::from_secs(2)), None, "Gem is left alone by the script filter");
        g.set_script_filter(None).unwrap();
        assert_eq!(g.current().unwrap().1, FilterSource::Owner);
    }

    #[test]
    fn a_kept_drop_with_no_room_waits_and_a_rejected_one_still_goes() {
        let g = DropGovernor::default();
        g.set_owner_filter(Some(&filter(&["Gem"], &["Rock"], false))).unwrap();
        let t0 = Instant::now();
        let drops = vec![drop(1, "Gem", "", false), drop(2, "Rock", "", false)];
        let no_room = |d: &DropItem| d.name != "Gem";
        assert_eq!(
            g.next_action_with_room(&drops, t0, (0, 0), no_room),
            Some(DropAction::Reject { id: 2, name: "Rock".into() })
        );
        // Rock is gone once turned down; Gem waits while it has no room.
        let drops = vec![drop(1, "Gem", "", false)];
        assert_eq!(g.next_action_with_room(&drops, t0 + Duration::from_secs(5), (0, 0), no_room), None, "Gem waits for room");
        assert_eq!(
            g.next_action_with_room(&drops, t0 + Duration::from_secs(10), (0, 0), |_| true),
            Some(DropAction::Pickup { id: 1, name: "Gem".into() })
        );
    }

    #[test]
    fn slow_down_text_is_recognised() {
        assert!(is_slow_down_warning(
            "%xt%warning%-1%Please slow down. Last action was too soon!%"
        ));
        assert!(!is_slow_down_warning("%xt%warning%-1%You are out of mana%"));
        assert!(!is_slow_down_warning("%xt%chatm%-1%please slow down%"));
    }
}

#[cfg(test)]
mod saved_tests {
    use super::*;

    #[test]
    fn saved_filter_round_trips_and_a_reject_all_file_is_not_used() {
        let dir = std::env::temp_dir().join(format!("bq-drop-saved-{}", std::process::id()));
        let path = dir.join("drop-filter.json");
        let f = DropFilter {
            keep: vec!["Gem*".into()],
            reject: vec!["[Item]".into()],
            reject_others: false,
        };
        save(&path, Some(&f)).unwrap();
        assert_eq!(load_saved(&path).unwrap(), Some(f));
        // A refused filter is never written, and the old file stays.
        let all = DropFilter { reject_others: true, ..DropFilter::default() };
        assert!(save(&path, Some(&all)).is_err());
        assert!(load_saved(&path).unwrap().is_some());
        // A hand-edited file that throws everything away is reported, not used.
        std::fs::write(&path, r#"{"reject_others": true}"#).unwrap();
        assert!(load_saved(&path).unwrap_err().contains("every drop"));
        save(&path, None).unwrap();
        assert_eq!(load_saved(&path).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
