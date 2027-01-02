//! Alerts to a Discord channel the owner chose, through a webhook they made and pasted.
//!
//! Off until it is turned on and has an address. One [`Alerts`] serves the whole app: every tab's
//! events go in ([`Alerts::attach`]), and one thread sends messages one at a time, by the privacy
//! gate's route. [`core`] holds the rules, [`send`] the request, [`address`] and [`text`] what may
//! be in them. [`saved`] writes the owner's choices to disk, never
//! the address. Nothing here goes to a log; a window reads [`Alerts::view`].

mod address;
mod community;
mod core;
mod home;
mod saved;
mod send;
#[cfg(test)]
mod tests;
mod text;
mod vault;

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

pub use address::{NOT_A_WEBHOOK, Webhook};
pub use community::{ScriptRequest, invite, requests_invite};
pub use home::{Home, Kept};
pub use saved::names_from;
pub use vault::accounts_key_vault;
pub use text::cut_webhooks;

use self::core::{Clock, Core, Input, Pace, Step};
use self::send::{Discord, Route, gate_route};
use crate::control::events::{BotEvent, EventHub, EventKind};
use crate::engine::run_record::Scrubber;

pub type TabId = u64;

const TIMEOUT: Duration = Duration::from_secs(15);
const INBOX_MAX: usize = 500;
/// The game's drop names longer than this can match no name the owner typed.
const DROP_BYTES_MAX: usize = 400;

/// The owner's choices. The webhook address is not one of them: it is a secret and is kept apart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertSettings {
    pub on: bool,
    pub stopped: bool,
    pub stalled: bool,
    pub relogin: bool,
    pub finished: bool,
    pub goals: bool,
    pub drops: bool,
    /// The only drops told, by name.
    pub drop_names: Vec<String>,
    pub live_status: bool,
    pub show_character: bool,
    pub show_account: bool,
    pub show_server: bool,
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self {
            on: false,
            stopped: true,
            stalled: true,
            relogin: true,
            finished: true,
            goals: true,
            drops: false,
            drop_names: Vec::new(),
            live_status: true,
            show_character: false,
            show_account: false,
            show_server: false,
        }
    }
}

/// Who a tab is logged in as. The names are cut from every message, and added back on a line of
/// their own only where the owner ticked the box.
#[derive(Clone, Default)]
pub struct Identity {
    pub character: String,
    /// The tab's number, as in "Account 2". Never the login name.
    pub account: String,
    pub server: String,
    pub scrub: Scrubber,
}

impl Identity {
    pub fn for_bot(bot: &crate::Bot, account: String) -> Self {
        let (character, server) = bot.read_player(|p| (p.username.clone(), p.server.clone()));
        Self { character, account, server, scrub: Scrubber::for_bot(bot) }
    }

    fn scrubber(&self) -> Scrubber {
        let mut s = self.scrub.clone();
        s.add_name(&self.character).add_word(&self.account).add_word(&self.server);
        s
    }
}

pub type IdentityFn = Arc<dyn Fn() -> Identity + Send + Sync>;

/// What a window shows. Holds no address and no name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// The address with its secret part hidden.
    pub webhook: Option<String>,
    /// Set when Discord said the webhook is gone; nothing is sent until there is a new address.
    pub stopped_by_discord: Option<String>,
    /// A test arrived since the address was set.
    pub tested: bool,
    pub testing: bool,
    pub waiting: usize,
    /// How much longer Discord asked us to wait.
    pub wait: Option<Duration>,
    pub route_down: bool,
    /// What was sent or not, oldest first.
    pub notes: Vec<String>,
}

/// Events on their way from the game's threads to the sending thread.
#[derive(Default)]
struct Inbox {
    items: Vec<(TabId, Input, Clock)>,
    /// Kills, drops and the newest phase, added up per tab.
    moved: HashMap<TabId, (u64, u64, Option<String>)>,
    /// The [`Core::era`] all of it belongs to.
    era: u64,
    poked: bool,
    /// The sending thread has taken something and is not done with it.
    working: bool,
    stop: bool,
}

struct Attached {
    hub: Weak<EventHub>,
    subscription: u64,
    identity: IdentityFn,
}

struct Shared {
    // Event sinks take this one from any thread, so `core` and `tabs` are never taken under it.
    // The other way round is fine.
    inbox: Mutex<Inbox>,
    wake: Condvar,
    core: Mutex<Core>,
    tabs: Mutex<HashMap<TabId, Attached>>,
    /// The drops asked for by name, in lower case; empty while drop alerts are off. Held only to
    /// read or replace it.
    drops: Mutex<Vec<String>>,
}

pub struct Alerts {
    shared: Arc<Shared>,
}

impl Alerts {
    /// Starts the sending thread, which sleeps until there is something to send.
    /// Every message leaves by the privacy gate's route; only tests give another one.
    fn start() -> Self {
        Self::by(Box::new(gate_route))
    }

    fn by(route: Route) -> Self {
        Self::start_with(route, Discord::new(TIMEOUT), Pace::default())
    }

    fn start_with(route: Route, discord: Discord, pace: Pace) -> Self {
        let shared = Arc::new(Shared {
            inbox: Mutex::default(),
            wake: Condvar::new(),
            core: Mutex::new(Core::new(pace)),
            tabs: Mutex::default(),
            drops: Mutex::default(),
        });
        let theirs = shared.clone();
        let started = std::thread::Builder::new()
            .name("beastquest-alerts".into())
            .spawn(move || work(&theirs, &route, discord));
        if started.is_err() {
            tracing::error!("The alerts thread could not start; no alerts will be sent");
        }
        Self { shared }
    }

    pub fn set_settings(&self, settings: AlertSettings) {
        self.change(|core| core.set_settings(settings));
    }

    pub fn settings(&self) -> AlertSettings {
        self.shared.core.lock().settings().clone()
    }

    pub fn set_webhook(&self, webhook: Option<Webhook>) {
        self.change(|core| core.set_webhook(webhook));
    }

    /// Sends one fixed message with nothing from the game in it. The result is in the notes.
    pub fn send_test(&self) -> Result<(), &'static str> {
        self.shared.core.lock().ask_test()?;
        self.shared.poke();
        Ok(())
    }

    pub fn view(&self) -> View {
        self.shared.core.lock().view(Instant::now())
    }

    /// Follows a tab. `identity` is asked on the sending thread each time something happens.
    pub fn attach(&self, tab: TabId, hub: &Arc<EventHub>, identity: IdentityFn) {
        self.detach(tab);
        let shared = Arc::downgrade(&self.shared);
        let subscription = hub.subscribe(
            0,
            Arc::new(move |event| {
                if let Some(shared) = shared.upgrade() {
                    shared.happened(tab, event);
                }
            }),
        );
        self.shared.tabs.lock().insert(tab, Attached { hub: Arc::downgrade(hub), subscription, identity });
        self.shared.follow();
    }

    /// The tab was closed.
    pub fn detach(&self, tab: TabId) {
        let Some(old) = self.shared.tabs.lock().remove(&tab) else { return };
        if let Some(hub) = old.hub.upgrade() {
            hub.unsubscribe(old.subscription);
        }
        self.shared.put(tab, Input::TabClosed);
    }

    fn detach_all(&self) {
        let tabs: Vec<TabId> = self.shared.tabs.lock().keys().copied().collect();
        tabs.into_iter().for_each(|tab| self.detach(tab));
    }

    /// Waits until everything is sent, at most `max` (when the app quits).
    pub fn finish(&self, max: Duration) -> bool {
        let end = Instant::now() + max;
        loop {
            let still = {
                let inbox = self.shared.inbox.lock();
                inbox.is_empty() && !inbox.poked && !inbox.working
            };
            if still && self.shared.core.lock().idle() {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn change(&self, how: impl FnOnce(&mut Core)) {
        {
            let mut core = self.shared.core.lock();
            how(&mut core);
            // Under the core's lock, so nothing from before can slip in between.
            self.shared.inbox.lock().begin(core.era());
        }
        self.shared.follow();
        self.shared.poke();
    }
}

impl Drop for Alerts {
    fn drop(&mut self) {
        for (_, tab) in self.shared.tabs.lock().drain() {
            if let Some(hub) = tab.hub.upgrade() {
                hub.unsubscribe(tab.subscription);
            }
        }
        self.shared.inbox.lock().stop = true;
        self.shared.wake.notify_all();
    }
}

impl Inbox {
    fn is_empty(&self) -> bool {
        self.items.is_empty() && self.moved.is_empty()
    }

    /// Another address, or alerts turned off: what happened before that is not told any more.
    fn begin(&mut self, era: u64) {
        if self.era != era {
            self.era = era;
            self.moved.clear();
            self.items.retain(|(_, input, _)| matches!(input, Input::TabClosed));
        }
    }
}

/// The events worth building while these settings are in force.
fn mask(s: &AlertSettings) -> u32 {
    let mut kinds = vec![EventKind::BotStarted, EventKind::BotStopped];
    if s.stalled || s.live_status {
        kinds.push(EventKind::BotStalled);
    }
    if s.relogin || s.live_status {
        kinds.extend([EventKind::Login, EventKind::Logout, EventKind::BotRecovered]);
    }
    if s.drops || s.live_status {
        kinds.push(EventKind::Drop);
    }
    if s.goals {
        kinds.push(EventKind::BotGoal);
    }
    if s.live_status {
        kinds.extend([EventKind::MonsterKilled, EventKind::BotProgress]);
    }
    kinds.into_iter().fold(0, |m, k| m | k.bit())
}

/// The dropped items the owner asked to hear about, each once. Everything else the game sends is
/// only counted, never copied, so one event costs no more than the names asked for.
fn picked(wanted: &[String], items: &serde_json::Value) -> Vec<String> {
    let mut left: Vec<&str> = wanted.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for name in items.as_array().into_iter().flatten().filter_map(|i| i["name"].as_str()) {
        if left.is_empty() {
            break;
        }
        if name.len() > DROP_BYTES_MAX {
            continue;
        }
        let key = name.trim().to_lowercase();
        if let Some(at) = left.iter().position(|w| *w == key) {
            left.swap_remove(at);
            out.push(name.to_owned());
        }
    }
    out
}

fn clock() -> Clock {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    Clock { at: Instant::now(), unix }
}

impl Shared {
    fn poke(&self) {
        self.inbox.lock().poked = true;
        self.wake.notify_all();
    }

    fn put(&self, tab: TabId, input: Input) {
        let mut inbox = self.inbox.lock();
        // What was counted before this belongs before it.
        if let Some((kills, drops, phase)) = inbox.moved.remove(&tab) {
            inbox.items.push((tab, Input::Moved { kills, drops, phase }, clock()));
        }
        inbox.items.push((tab, input, clock()));
        // One call can add two. The end of a run is kept longest.
        while inbox.items.len() > INBOX_MAX {
            let oldest = inbox.items.iter().position(|(_, i, _)| !matches!(i, Input::Stopped(_))).unwrap_or(0);
            inbox.items.remove(oldest);
        }
        drop(inbox);
        self.wake.notify_all();
    }

    /// An event sink: runs on the game's threads, so it only notes what happened.
    fn happened(&self, tab: TabId, event: &BotEvent) {
        let d = &event.data;
        let text = |key: &str| d[key].as_str().unwrap_or("").to_string();
        let count = |kills: u64, drops: u64, phase: Option<String>| {
            let mut inbox = self.inbox.lock();
            let m = inbox.moved.entry(tab).or_default();
            m.0 += kills;
            m.1 += drops;
            if phase.is_some() {
                m.2 = phase;
            }
            drop(inbox);
            self.wake.notify_all();
        };
        match event.kind {
            EventKind::BotStarted => self.put(tab, Input::Started { run: text("run_id"), name: text("name") }),
            EventKind::BotStopped => self.put(tab, Input::Stopped(d.clone())),
            EventKind::BotStalled => self.put(tab, Input::Stalled { reason: text("reason") }),
            EventKind::BotGoal => {
                let what = format!("{}, {} of {}", text("what"), d["have"], d["need"]);
                self.put(tab, Input::Goal { run: text("run_id"), what });
            }
            EventKind::BotRecovered => self.put(tab, Input::Recovered { relog: d["rung"] == "relog" }),
            EventKind::Logout => self.put(tab, Input::Logout),
            // Its data is the login name: not taken.
            EventKind::Login => self.put(tab, Input::Login),
            EventKind::MonsterKilled => count(1, 0, None),
            EventKind::BotProgress => count(0, 0, Some(text("phase_label"))),
            EventKind::Drop => {
                count(0, 1, None);
                let names = picked(&self.drops.lock(), &d["items"]);
                if !names.is_empty() {
                    self.put(tab, Input::Drops(names));
                }
            }
            _ => {}
        }
    }

    /// Asks each tab only for the events that could lead to a message; none while alerts are off.
    fn follow(&self) {
        let mask = {
            let core = self.core.lock();
            let s = core.settings();
            let listening = core.listening();
            *self.drops.lock() = if listening && s.drops {
                s.drop_names.iter().map(|n| n.trim().to_lowercase()).collect()
            } else {
                Vec::new()
            };
            if listening { mask(s) } else { 0 }
        };
        for tab in self.tabs.lock().values() {
            if let Some(hub) = tab.hub.upgrade() {
                hub.set_mask(tab.subscription, mask);
            }
        }
    }
}

fn work(shared: &Shared, route: &Route, mut discord: Discord) {
    let mut wait = Some(Duration::ZERO);
    loop {
        let (items, moved, era) = {
            let mut inbox = shared.inbox.lock();
            inbox.working = false;
            if inbox.is_empty() && !inbox.poked && !inbox.stop {
                match wait {
                    Some(d) => {
                        shared.wake.wait_for(&mut inbox, d);
                    }
                    None => shared.wake.wait(&mut inbox),
                }
            }
            if inbox.stop {
                return;
            }
            inbox.poked = false;
            inbox.working = true;
            (std::mem::take(&mut inbox.items), std::mem::take(&mut inbox.moved), inbox.era)
        };
        let moved = moved.into_iter().map(|(tab, (kills, drops, phase))| (tab, Input::Moved { kills, drops, phase }, clock()));
        for (tab, input, at) in items.into_iter().chain(moved) {
            let identity = shared.tabs.lock().get(&tab).map(|t| t.identity.clone());
            let who = identity.map(|ask| ask()).unwrap_or_default();
            let mut core = shared.core.lock();
            // The address may have changed since these were taken.
            if core.era() == era || matches!(input, Input::TabClosed) {
                core.input(tab, who, input, at);
            }
        }
        let step = shared.core.lock().next(clock());
        let job = match step {
            Step::Wait(d) => {
                wait = d;
                continue;
            }
            Step::Send(job) => job,
        };
        wait = Some(Duration::ZERO);
        match route() {
            // Getting the route takes time, in which the owner can change their mind.
            _ if !shared.core.lock().still_wanted(&job) => {}
            Err(why) => shared.core.lock().no_route(job, &why, Instant::now()),
            Ok(way) => {
                let outcome = discord.send(&job.hook, way, &job.target, job.body.clone());
                shared.core.lock().done(job, outcome, Instant::now());
                // A deleted webhook ends the listening too.
                if !shared.core.lock().listening() {
                    shared.follow();
                }
            }
        }
    }
}
