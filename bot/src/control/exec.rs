//! Runs one catalogue command for one connection. Called on a control worker thread, never on
//! the app's main thread or a game thread; app-side work goes through `AppExecutor`.

use crate::home_path::HomeDisplay;
use super::caps::{Cap, Caps, Role};
use super::catalogue::{self, CommandSpec, Reach, RunsOn};
use super::events::{BotEvent, EventKind};
use super::flash_allow;
use super::permit::{self, Denied, IssuedBy, Permit, Right, Rights, SwitchId};
use super::perf::{PerfBefore, PerfField, PerfLog};
use super::protocol::{ControlError, ErrorCode, Params};
use super::registry::TabRegistry;
use super::{actions, aio_cmd, guard, redact, relogin_cmd, script_cmds, state_view};
use super::server::NoteBudget;
use crate::Bot;
use crate::drop_filter::{DropFilter, FilterSource};
use crate::commands::{self, CommandContext};
use crate::gbot::{BotCommand, BotConfig};
use crate::host::FlashArg;
use crate::options::{BotOptions, HoldRefusal, OptionField};
use crate::runner::{BotCallFrame, BotVars, Starter, Starting};
use crate::script_library::risk::{self, RiskKind, RiskLevel, ScriptReport};
use crate::script_library::state::ScriptsState;
use crate::script_library::{self, Category, Filter, Library, ScriptFormat};
use parking_lot::{Mutex, RwLock};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// What the app's main thread does for the control server. Each call waits at most `timeout`
/// and answers `app_unavailable` when the window thread does not answer in time.
pub trait AppExecutor: Send + Sync {
    fn select_tab(&self, tab: u64, timeout: Duration) -> Result<(), ControlError>;
    /// A PNG of one tab's game alone, drawn now whether that tab is shown or not (no window,
    /// menu or other tab in it). Refused while that tab shows the game's login or server screen.
    /// A host with no window (tests, headless) answers `app_unavailable`.
    fn tab_picture(&self, tab: u64, timeout: Duration) -> Result<Vec<u8>, ControlError> {
        let _ = (tab, timeout);
        Err(ControlError::new(
            ErrorCode::AppUnavailable,
            "no screenshot: this host cannot draw a tab's game",
        ))
    }

    /// A PNG of the app window as it last drew.
    fn screenshot(&self, timeout: Duration) -> Result<Vec<u8>, ControlError>;
    /// Opens the tour, the look-around, the hands-on course (or one of its chapters) or the setup
    /// screen, as Help in the sidebar does. Answered once the window has the request. A host
    /// with no window to show it on (tests, headless) answers `app_unavailable`.
    fn show_help(&self, what: HelpFlow, timeout: Duration) -> Result<(), ControlError> {
        let _ = (what, timeout);
        Err(ControlError::new(ErrorCode::AppUnavailable, "this host has no tour to show"))
    }
    /// The app's drawing log, for `perf.read` and `perf.measure`.
    fn perf_log(&self) -> Option<Arc<PerfLog>> {
        None
    }
    /// Every performance setting: the value in force, and the owner's own when it is held.
    fn perf_settings(&self) -> Result<Vec<PerfSetting>, ControlError> {
        Err(no_window("performance settings"))
    }
    /// Keeps performance settings at `values` for `session`, in memory only. The answer
    /// takes it back (`undo_perf`).
    fn hold_perf(&self, session: u64, values: &[(PerfField, i64)]) -> Result<PerfBefore, ControlError> {
        let _ = (session, values);
        Err(no_window("performance settings"))
    }
    /// Takes one `hold_perf` back.
    fn undo_perf(&self, before: &PerfBefore) {
        let _ = before;
    }
    /// Ends `session`'s holds on `fields` (`None`: all of them); returns which ended.
    fn release_perf(&self, session: u64, fields: Option<&[PerfField]>) -> Vec<PerfField> {
        let _ = (session, fields);
        Vec::new()
    }
    /// Brings the window back from the Dock or from behind other windows.
    fn show_window(&self, timeout: Duration) -> Result<(), ControlError> {
        let _ = timeout;
        Err(no_window("window to show"))
    }
    /// Opens one of the app's panels on the shown tab, as the sidebar does.
    fn open_panel(&self, panel: &str, timeout: Duration) -> Result<(), ControlError> {
        let _ = (panel, timeout);
        Err(no_window("panels"))
    }
}

/// One performance setting (`perf.settings.get`).
#[derive(Clone, Copy, Debug)]
pub struct PerfSetting {
    pub field: PerfField,
    pub value: i64,
    /// The owner's own value, while a hold shows another over it.
    pub own: Option<i64>,
}

fn no_window(what: &str) -> ControlError {
    ControlError::new(ErrorCode::AppUnavailable, format!("this host has no {what}"))
}

pub fn hold_refused(refusal: HoldRefusal) -> ControlError {
    ControlError::new(
        ErrorCode::Refused,
        match refusal {
            HoldRefusal::Taken(name) => format!("`{name}` is held by another connection; nothing was held"),
            HoldRefusal::OwnersChoice(name) => format!(
                "the owner changed `{name}` by hand while you held it, so it stays as they set it; nothing was held"
            ),
        },
    )
}

/// What `help.show` opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelpFlow {
    Tour,
    Look,
    Course,
    /// A hands-on course chapter by id (the app checks the id).
    Chapter(String),
    Setup,
}

/// One connection's identity, fixed at `hello`.
#[derive(Clone, Debug)]
pub struct Session {
    pub id: u64,
    pub role: Role,
    pub caps: Caps,
    /// The rights of the launched run this helper works for, asked again at every request.
    pub permit: Option<Arc<Permit>>,
    /// The tab requests go to when they name none (the launch tab of a helper).
    pub default_tab: Option<u64>,
    pub client: String,
}

/// The run right behind a risky capability.
fn right_of(cap: Cap) -> Option<Right> {
    match cap {
        Cap::Shop => Some(Right::Shop),
        Cap::Trade => Some(Right::Trade),
        Cap::Bank => Some(Right::Bank),
        Cap::PacketSend => Some(Right::Packets),
        Cap::Plugins => Some(Right::Plugins),
        _ => None,
    }
}

impl ControlHost {
    /// Ends everything connection `session` holds, on every tab and in the app.
    pub fn release_holds(&self, session: u64) {
        for (_, bot) in self.registry.all() {
            bot.options.release(session, None);
        }
        if let Some(app) = self.app.read().clone() {
            app.release_perf(session, None);
        }
    }

    /// `perf.settings.hold`. The FPS cap and a preset's animation and player options are each
    /// tab's own options, so those are held on every open tab.
    fn hold_perf(&self, app: &dyn AppExecutor, session: u64, p: &Params<'_>, run: &AtomicBool) -> Result<(), ControlError> {
        let mut settings: Vec<(PerfField, i64)> = Vec::new();
        for field in PerfField::ALL {
            if let Some(v) = p.get(field.name()) {
                settings.push((field, field.parse(v)?));
            }
        }
        let asked = |field| settings.iter().find(|(f, _)| *f == field).map(|(_, v)| *v);
        let mut options: Vec<(OptionField, i32)> = Vec::new();
        if let Some(fps) = asked(PerfField::FpsCap) {
            options.push((OptionField::Fps, fps as i32));
        }
        if let Some(preset) = asked(PerfField::LagPreset) {
            // (As `LagPreset::effect` in the app: best, balanced, low.)
            options.push((OptionField::DisableAnimations, i32::from(preset >= 1)));
            options.push((OptionField::HidePlayers, i32::from(preset == 2)));
            if asked(PerfField::RenderScale).is_none() {
                settings.push((PerfField::RenderScale, preset));
            }
        }
        if settings.is_empty() {
            return Err(ControlError::bad_request("name at least one setting to hold"));
        }
        let _one = self.hold_gate.lock();
        // Everything or nothing: what was held so far is taken back when a later part fails.
        let mut tabs = Vec::new();
        let mut held = Ok(());
        for (_, bot) in self.registry.all() {
            match bot.options.hold(session, &options) {
                Ok(before) => tabs.push((bot, before)),
                Err(why) => {
                    held = Err(hold_refused(why));
                    break;
                }
            }
        }
        let held = held.and_then(|()| {
            let before = app.hold_perf(session, &settings)?;
            if run.load(Ordering::Acquire) {
                return Ok(());
            }
            app.undo_perf(&before);
            Err(ControlError::new(ErrorCode::Cancelled, "the request was cancelled; nothing new is held"))
        });
        if held.is_err() {
            for (bot, before) in tabs {
                bot.options.undo_hold(&before);
            }
        }
        held
    }

    /// `options.release`: options of `bot`, and performance settings by name; all without names.
    fn release_named(&self, session: u64, bot: &Bot, names: Option<Vec<String>>) -> Result<Vec<&'static str>, ControlError> {
        let app = self.app.read().clone();
        let release_perf = |fields| app.as_ref().map(|a| a.release_perf(session, fields)).unwrap_or_default();
        let mut ended: Vec<&'static str> = Vec::new();
        let Some(names) = names else {
            let shared = release_perf(None);
            for (_, other) in self.registry.all() {
                if !shared.is_empty() || std::ptr::eq(&*other, bot) {
                    ended.extend(other.options.release(session, None).iter().map(|f| f.name()));
                }
            }
            ended.extend(shared.iter().map(|f| f.name()));
            ended.sort_unstable();
            ended.dedup();
            return Ok(ended);
        };
        let mut options = Vec::new();
        let mut settings = Vec::new();
        // Held on every tab along with the setting they belong to.
        let mut with_settings = Vec::new();
        for name in &names {
            if let Some(f) = OptionField::from_name(name) {
                options.push(f);
            } else if let Some(f) = PerfField::from_name(name) {
                settings.push(f);
                match f {
                    PerfField::FpsCap => with_settings.push(OptionField::Fps),
                    PerfField::LagPreset => {
                        settings.push(PerfField::RenderScale);
                        with_settings.extend([OptionField::DisableAnimations, OptionField::HidePlayers]);
                    }
                    _ => {}
                }
            } else {
                return Err(ControlError::bad_request(format!("`{name}` is not an option or performance setting")));
            }
        }
        ended.extend(bot.options.release(session, Some(&options)).iter().map(|f| f.name()));
        ended.extend(release_perf(Some(&settings)).iter().map(|f| f.name()));
        for (_, other) in self.registry.all() {
            ended.extend(other.options.release(session, Some(&with_settings)).iter().map(|f| f.name()));
        }
        ended.sort_unstable();
        ended.dedup();
        Ok(ended)
    }
}

/// How many runs [`ControlHost::note_unsent`] remembers, and how many names it logs for each.
const UNSENT_RUNS: usize = 16;
const UNSENT_NAMES: usize = 20;

/// The name of a game message (`%xt%zm%<name>%...`), and nothing else of it. The text comes from a
/// script, so a name that does not look like one is not repeated.
fn message_name(packet: &str) -> String {
    let name = packet.strip_prefix("%xt%zm%").and_then(|rest| rest.split('%').next()).unwrap_or("");
    let plain = (1..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric());
    if plain { name.to_owned() } else { "a message without a clear name".to_owned() }
}

/// Everything the control server shares with the app.
pub struct ControlHost {
    pub registry: Arc<TabRegistry>,
    app: RwLock<Option<Arc<dyn AppExecutor>>>,
    /// Options > AI Control > Allow risky actions for AI agents. Off at every launch.
    risky_for_agents: AtomicBool,
    /// AI Control was turned off: no agent starts anything until it opens again.
    agents_off: AtomicBool,
    /// Marks the permits of the runs agents started here, so they can be taken back together.
    switch: SwitchId,
    library_root: PathBuf,
    scripts_state_path: PathBuf,
    library_cache: Mutex<Option<CachedLibrary>>,
    /// What agents started with the risky switch on, taken back when it goes off.
    grants: Mutex<RiskyGrants>,
    /// Each connection's line allowance for the Script log, by session id.
    note_budgets: Mutex<HashMap<u64, Weak<Mutex<NoteBudget>>>>,
    /// The names of the game messages a script run asked to send without the right to, by run.
    unsent: Mutex<VecDeque<(String, Vec<String>)>>,
    /// One hold or release at a time, from its first change to its answer's last check, so a
    /// cancelled one is taken back before the next begins.
    pub(super) hold_gate: Mutex<()>,
    /// Events that belong to no tab (`control::app_events`); the control server subscribes.
    app_events: Arc<super::events::EventHub>,
    /// This host, for work that goes on after the command that started it was answered.
    me: OnceLock<Weak<ControlHost>>,
}

/// Lasting things an agent started that only the owner's risky switch allowed.
#[derive(Default)]
struct RiskyGrants {
    /// Lua plugins loaded through `plugins.load` (tab, plugin id).
    plugins: Vec<(std::sync::Weak<Bot>, String)>,
    /// Runs started by an agent whose steps needed a risky capability (tab, run id, so a run
    /// the owner started later is left alone).
    scripts: Vec<(std::sync::Weak<Bot>, String)>,
}

impl ControlHost {
    pub fn new(registry: Arc<TabRegistry>, library_root: PathBuf, scripts_state_path: PathBuf) -> Self {
        Self {
            registry,
            app: RwLock::new(None),
            risky_for_agents: AtomicBool::new(false),
            agents_off: AtomicBool::new(false),
            switch: SwitchId::new(),
            library_root,
            scripts_state_path,
            library_cache: Mutex::new(None),
            grants: Mutex::new(RiskyGrants::default()),
            note_budgets: Mutex::new(HashMap::new()),
            unsent: Mutex::default(),
            hold_gate: Mutex::new(()),
            app_events: Arc::new(super::events::EventHub::default()),
            me: OnceLock::new(),
        }
    }

    /// Tells the host the handle that owns it. `aio.start` needs it.
    pub fn owned_by(&self, me: &Arc<Self>) {
        let _ = self.me.set(Arc::downgrade(me));
    }

    pub(super) fn handle(&self) -> Option<Weak<Self>> {
        self.me.get().cloned()
    }

    /// AI Control is off, so an agent starts nothing.
    pub(super) fn agents_are_off(&self) -> bool {
        self.agents_off.load(Ordering::Acquire)
    }

    /// The app's own paths: the Scripts library and its state file, and the app's event hub
    /// (`app_events::hub`), which the proxy gate, the scheduler and the queue publish on.
    pub fn with_default_paths(registry: Arc<TabRegistry>) -> Self {
        Self::new(
            registry,
            script_library::default_library_root(),
            script_library::state::default_state_path(),
        )
        .with_app_events(super::app_events::hub())
    }

    /// Uses `hub` for events that belong to no tab (`new` gives a hub of its own, so tests
    /// never share one).
    pub fn with_app_events(mut self, hub: Arc<super::events::EventHub>) -> Self {
        self.app_events = hub;
        self
    }

    /// The hub of events that belong to no tab.
    pub fn app_events(&self) -> &Arc<super::events::EventHub> {
        &self.app_events
    }

    pub fn set_app(&self, app: Option<Arc<dyn AppExecutor>>) {
        *self.app.write() = app;
    }

    /// The one call for a picture of tab `tab`'s game alone (stall evidence, alerts, the
    /// phone): a PNG, or why not in one line (`no screenshot: <reason>`). See
    /// `AppExecutor::tab_picture`.
    pub fn tab_picture(&self, tab: u64, timeout: Duration) -> Result<Vec<u8>, ControlError> {
        if self.registry.get(tab).is_none() {
            return Err(ControlError::new(
                ErrorCode::NoTab,
                format!("no screenshot: there is no tab {tab}"),
            ));
        }
        let app = self.app.read().clone().ok_or_else(|| {
            ControlError::new(
                ErrorCode::AppUnavailable,
                "no screenshot: the app window is not ready",
            )
        })?;
        let png = app.tab_picture(tab, timeout)?;
        if png.is_empty() {
            return Err(ControlError::new(
                ErrorCode::Internal,
                "no screenshot: the picture came out empty",
            ));
        }
        Ok(png)
    }

    /// The owner's switch. Turning it off also takes back what agents started under it: their
    /// plugins are unloaded and a running script that needed it is stopped. (Risky requests
    /// still in flight are ended by the server, `ControlServer::set_risky_for_agents`.)
    pub fn set_risky_for_agents(&self, allowed: bool) {
        self.risky_for_agents.store(allowed, Ordering::Release);
        if !allowed {
            self.revoke_risky_grants("Risky actions for AI agents were turned off");
        }
    }

    pub(super) fn share_note_budget(&self, session: u64, budget: &Arc<Mutex<NoteBudget>>) {
        let mut all = self.note_budgets.lock();
        all.retain(|_, b| b.strong_count() > 0);
        all.insert(session, Arc::downgrade(budget));
    }

    /// One line a helper's question puts in the Script log, counted with its notes: a script
    /// that asks in a loop cannot flood the log.
    fn log_question(&self, session: u64, bot: &Bot, line: String) {
        let budget = self.note_budgets.lock().get(&session).and_then(Weak::upgrade);
        let Some(dropped) = budget.map_or(Some(0), |b| b.lock().take()) else { return };
        if dropped > 0 {
            bot.logs.push_script(format!("{dropped} script lines were dropped (too many at once)"));
        }
        bot.logs.push_script(line);
    }

    /// Says in the Script log which game message a run could not send: its name only, once per run.
    pub(super) fn note_unsent(&self, session: &Session, params: &Value) {
        let Some(permit) = &session.permit else { return };
        let Ok((_, bot)) = self.registry.resolve(None, session.default_tab) else { return };
        let name = message_name(params.get("packet").and_then(Value::as_str).unwrap_or(""));
        let mut unsent = self.unsent.lock();
        let at = match unsent.iter().position(|(run, _)| run == permit.run_id()) {
            Some(at) => at,
            None => {
                if unsent.len() >= UNSENT_RUNS {
                    unsent.pop_front();
                }
                unsent.push_back((permit.run_id().to_owned(), Vec::new()));
                unsent.len() - 1
            }
        };
        let names = &mut unsent[at].1;
        if names.len() >= UNSENT_NAMES || names.contains(&name) {
            return;
        }
        names.push(name.clone());
        drop(unsent);
        bot.logs.push_script(format!("Not sent in this run: {name}"));
    }

    fn revoke_risky_grants(&self, why: &str) {
        let grants = std::mem::take(&mut *self.grants.lock());
        permit::take_back_agents(
            self.switch,
            Rights::of(&[Right::Trade, Right::Bank, Right::Shop, Right::Packets, Right::Plugins, Right::Login]),
        );
        for (bot, id) in grants.plugins {
            let Some(bot) = bot.upgrade() else { continue };
            if bot.plugins.list_entries().iter().any(|e| e.id == id && e.loaded) {
                bot.plugins.unload_plugin(&id);
                bot.logs.push_debug(format!("[Control] {why}: plugin {id} unloaded"));
            }
        }
        for (bot, run_id) in grants.scripts {
            let Some(bot) = bot.upgrade() else { continue };
            if is_current_run(&bot, &run_id) {
                bot.stop_bot_because(
                    crate::engine::run_record::RunOutcome::StoppedByRule,
                    &format!("{why}, so the script an agent started was stopped."),
                );
                bot.logs.push_debug(format!("[Control] {why}: the script an agent started was stopped"));
            }
        }
    }

    /// AI Control opened (`true`) or was turned off. Off, no agent start still on its way goes
    /// through, the plugins an agent loaded are unloaded and the risky runs it started are
    /// stopped; any other run it started goes on but may not log in again.
    pub(super) fn set_agents_on(&self, on: bool) {
        self.agents_off.store(!on, Ordering::Release);
        if !on {
            // A start being admitted finishes first, so its permit is there to take back.
            self.revoke_risky_grants("AI Control was turned off");
        }
    }

    /// The last check of a run a session starts, made on the steps that will run. The switches
    /// are read under the lock that turning them off takes, so a start either sees them off or
    /// is noted here for them to stop.
    fn admit_run(&self, bot: &Arc<Bot>, session: &Session, run: &Starting<'_>) -> Result<(), ControlError> {
        let report = run_report(run.config, run.path)?;
        let mut grants = self.grants.lock();
        if session.role == Role::Agent && self.agents_off.load(Ordering::Acquire) {
            return Err(ControlError::new(ErrorCode::Refused, "AI Control was turned off"));
        }
        check_script_caps(&report, self.effective_caps(session))?;
        if session.role == Role::Agent && check_script_caps(&report, session.caps).is_err() {
            grants.scripts.retain(|(bot, id)| bot.upgrade().is_some_and(|b| is_current_run(&b, id)));
            grants.scripts.push((Arc::downgrade(bot), run.run_id.to_string()));
        }
        Ok(())
    }

    /// Notes a plugin a session loaded. `false`: the switch went off meanwhile, so it must go.
    fn admit_plugin(&self, bot: &Arc<Bot>, session: &Session, id: &str) -> bool {
        let mut grants = self.grants.lock();
        let off = session.role == Role::Agent && self.agents_off.load(Ordering::Acquire);
        if off || !self.effective_caps(session).has(Cap::Plugins) {
            return false;
        }
        grants.plugins.retain(|(b, other)| b.strong_count() > 0 && !(other == id && std::ptr::eq(b.as_ptr(), Arc::as_ptr(bot))));
        grants.plugins.push((Arc::downgrade(bot), id.to_string()));
        true
    }

    pub fn risky_for_agents(&self) -> bool {
        self.risky_for_agents.load(Ordering::Acquire)
    }

    /// What `session` may do right now: its own caps, plus the risky ones for an agent while
    /// the owner's switch is on (read at the moment each request runs).
    pub fn effective_caps(&self, session: &Session) -> Caps {
        if session.role == Role::Agent && self.risky_for_agents() {
            Cap::RISKY.iter().fold(session.caps, |caps, c| caps.with(*c))
        } else {
            session.permit.as_ref().map_or(session.caps, |permit| self.caps_of_run(session, permit))
        }
    }

    /// What the run behind a helper may still do. A right taken back is gone at the next
    /// request; a run that is over, or whose character changed, has nothing left.
    fn caps_of_run(&self, session: &Session, permit: &Permit) -> Caps {
        let account = self.account_of(session);
        if matches!(permit.alive(&account), Err(Denied::Ended | Denied::OtherAccount)) {
            return Caps::empty();
        }
        Cap::RISKY.iter().fold(session.caps, |caps, cap| match right_of(*cap) {
            Some(right) if permit.ask(right, &account).is_err() => caps.without(*cap),
            _ => caps,
        })
    }

    /// The character logged in on a helper's own tab ("" when there is none).
    fn account_of(&self, session: &Session) -> String {
        let bot = session.default_tab.and_then(|tab| self.registry.get(tab));
        bot.map(|bot| bot.state.username_lower()).unwrap_or_default()
    }

    /// Why a launched run lost a capability it started with.
    fn why_lost(&self, session: &Session, cap: Cap) -> Option<Denied> {
        let permit = session.permit.as_ref().filter(|_| session.caps.has(cap))?;
        let account = self.account_of(session);
        match right_of(cap) {
            Some(right) => permit.ask(right, &account).err(),
            None => permit.alive(&account).err(),
        }
    }

    fn library(&self) -> Result<Arc<Library>, ControlError> {
        // A change to any one input invalidates the cache, even if another is newer.
        let stamp = |name: &str| {
            let file = std::fs::metadata(self.library_root.join(name)).ok()?;
            Some((file.modified().ok()?, file.len()))
        };
        let mtime = [stamp("index.json"), stamp(script_library::MY_SCRIPTS_DIR),
            stamp(script_library::item_index::ITEM_INDEX_FILE)];
        let mut cache = self.library_cache.lock();
        if let Some((when, lib)) = cache.as_ref()
            && *when == mtime
            && mtime[0].is_some()
        {
            return Ok(lib.clone());
        }
        let lib = Arc::new(Library::load(&self.library_root).map_err(|e| {
            ControlError::new(ErrorCode::NotFound, format!("the script library could not be read: {e}"))
        })?);
        *cache = Some((mtime, lib.clone()));
        Ok(lib)
    }

    /// The owner's saved drop filter, beside the scripts state file.
    pub fn drop_filter_path(&self) -> PathBuf {
        self.scripts_state_path
            .parent()
            .map(|d| d.join("drop-filter.json"))
            .unwrap_or_else(crate::drop_filter::saved_path)
    }

    fn scripts_state(&self) -> ScriptsState {
        ScriptsState::load(&self.scripts_state_path).unwrap_or_else(|_| ScriptsState::new_empty())
    }
}

/// One request on its way to a command.
pub struct Call<'a> {
    pub spec: &'static CommandSpec,
    pub params: &'a Value,
    pub tab: Option<u64>,
    /// Cleared by a cancel, a timeout or a stop; blocking commands check it between game calls.
    pub run: &'a AtomicBool,
    pub timeout: Duration,
}

/// Refuses a command the session may not run. Done before any work.
///
/// A launched script helper (role `script`) works only inside its own tab's game: it may send
/// only commands whose reach is `tab` or `session`, whatever its capabilities. Starting,
/// loading, pausing, stopping or approving a run, and anything that sees past its tab (the
/// window, other tabs, the owner's settings, the script library), is refused.
pub fn authorize(host: &ControlHost, session: &Session, spec: &CommandSpec) -> Result<(), ControlError> {
    if session.role == Role::Script && !spec.reach.helper_allowed() {
        let why = match spec.reach {
            Reach::Run => "a launched script may not start, load, pause, stop or approve a run, load code or log in",
            Reach::Outside => "a launched script works only inside its own tab's game",
            _ => "this command is not open to launched scripts",
        };
        return Err(ControlError::new(ErrorCode::Forbidden, format!("{} is refused: {why}.", spec.id)));
    }
    let caps = host.effective_caps(session);
    if caps.has(spec.capability) {
        return Ok(());
    }
    if let Some(denied) = host.why_lost(session, spec.capability) {
        return Err(ControlError::new(ErrorCode::Forbidden, format!("{} is refused: {denied}", spec.id)));
    }
    let how = match (session.role, spec.capability.is_risky()) {
        (Role::Agent, true) => {
            " The owner can allow it under Settings > AI Control > Allow risky actions for AI agents."
        }
        _ => "",
    };
    Err(ControlError::new(
        ErrorCode::Forbidden,
        format!("{} needs the `{}` capability.{how}", spec.id, spec.capability),
    ))
}

/// Holds a launched script helper to its own tab: a request may name no tab but its own, and
/// `events.subscribe` may name no other tab's events. A helper without a tab reaches nothing.
/// Other roles are not pinned. Done before any work, here and in the server for the commands it
/// answers itself.
pub fn check_pinned(session: &Session, spec: &CommandSpec, tab: Option<u64>, params: &Value) -> Result<(), ControlError> {
    if session.role != Role::Script {
        return Ok(());
    }
    let refuse = |what: String| Err(ControlError::new(ErrorCode::Forbidden, format!("{what}: a launched script works only on its own tab")));
    let Some(own) = session.default_tab else {
        return refuse(format!("{} is refused", spec.id));
    };
    if let Some(t) = tab
        && t != own
    {
        return refuse(format!("tab {t} is not this script's tab ({own})"));
    }
    if spec.id == "events.subscribe"
        && let Some(tabs) = params.get("tabs").filter(|v| !v.is_null())
        && !tabs.as_array().is_some_and(|ts| ts.iter().all(|t| t.as_u64() == Some(own)))
    {
        return refuse("events of other tabs".into());
    }
    Ok(())
}

/// Runs an engine command (`RunsOn::Engine` or `RunsOn::App`). Server commands (`commands`,
/// `tabs.list`, `events.*`, `script.stop`) are answered by the server itself.
pub fn run_command(host: &ControlHost, session: &Session, call: &Call<'_>) -> Result<Value, ControlError> {
    authorize(host, session, call.spec)?;
    check_pinned(session, call.spec, call.tab, call.params)?;
    let p = Params::new(call.params)?;
    p.only(&call.spec.param_names())?;
    check_game_names(call.params)?;
    match call.spec.runs_on {
        RunsOn::Engine if call.spec.id == "wiki.look" => super::wiki_cmd::look(&p.str("query")?),
        RunsOn::Server => Err(ControlError::new(
            ErrorCode::Internal,
            format!("{} is answered by the server", call.spec.id),
        )),
        RunsOn::App => run_app(host, session.id, call, &p),
        RunsOn::Engine => {
            let (tab, bot) = host.registry.resolve(call.tab, session.default_tab)?;
            if bot.is_shut_down() {
                return Err(ControlError::new(ErrorCode::NoGame, "the tab is closing"));
            }
            run_engine(host, session, call, &p, tab, &bot)
        }
    }
}

/// Map, cell and pad names: letters, digits, `-` and `_` (a private room is `map-12345`).
fn is_place_name(s: &str, max: usize) -> bool {
    s.len() <= max && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Monster, item and drop names: letters, digits, spaces and the punctuation real names use.
/// Never `%` (the game message separator), `<`, `>`, quotes, backslashes or control characters.
fn is_thing_name(s: &str) -> bool {
    s.chars().count() <= 100 && s.chars().all(|c| c.is_alphanumeric() || " '-_.,:()!?&+*/#[]~".contains(c))
}

/// Every parameter whose text can reach the game is checked against a strict character set
/// before a command runs, so no client text can add a second game message.
fn check_game_names(params: &Value) -> Result<(), ControlError> {
    let Value::Object(map) = params else { return Ok(()) };
    for (key, value) in map {
        let ok = |s: &str| match key.as_str() {
            "map" => !s.is_empty() && is_place_name(s, 64),
            "cell" | "pad" => is_place_name(s, 32),
            "monster" | "item" | "items" | "name" | "keep" | "reject" | "server" => is_thing_name(s),
            _ => true,
        };
        let bad = match value {
            Value::String(s) => !ok(s),
            Value::Array(list) => list.iter().any(|v| v.as_str().is_some_and(|s| !ok(s))),
            _ => false,
        };
        if bad {
            let allowed = match key.as_str() {
                "map" | "cell" | "pad" => "letters, digits, - and _",
                _ => "letters, digits, spaces and ' - _ . , : ( ) ! ? & + * / # [ ] ~",
            };
            return Err(ControlError::bad_request(format!("`{key}` may hold only {allowed}")));
        }
    }
    Ok(())
}

fn run_app(host: &ControlHost, session: u64, call: &Call<'_>, p: &Params<'_>) -> Result<Value, ControlError> {
    let app = host
        .app
        .read()
        .clone()
        .ok_or_else(|| ControlError::new(ErrorCode::AppUnavailable, "the app window is not ready"))?;
    match call.spec.id {
        "tabs.select" => {
            let tab = p.i64("tab")?;
            let tab = u64::try_from(tab).map_err(|_| ControlError::bad_request("`tab` must be positive"))?;
            host.registry.resolve(Some(tab), None)?;
            app.select_tab(tab, call.timeout)?;
            Ok(json!({"tab": tab}))
        }
        "help.show" => {
            let what = p.str("what")?;
            let flow = match what.trim().to_ascii_lowercase().as_str() {
                "tour" => HelpFlow::Tour,
                "look" => HelpFlow::Look,
                "course" => HelpFlow::Course,
                "setup" => HelpFlow::Setup,
                "" => {
                    return Err(ControlError::bad_request(
                        "`what` must be tour, look, course, setup or a course chapter id",
                    ));
                }
                chapter => HelpFlow::Chapter(chapter.to_owned()),
            };
            app.show_help(flow, call.timeout)?;
            Ok(json!({"shown": what.trim().to_ascii_lowercase()}))
        }
        "screenshot" => {
            let png = app.screenshot(call.timeout)?;
            Ok(screenshot_json(super::shot::fit(png, super::shot::MAX_PNG_BYTES)?))
        }
        "perf.read" => {
            let seconds = p.opt_i64("seconds")?.unwrap_or(10);
            if !(1..=120).contains(&seconds) {
                return Err(ControlError::bad_request("`seconds` must be 1 to 120"));
            }
            let log = app.perf_log().ok_or_else(|| no_window("drawing log"))?;
            Ok(log.read(seconds as u64, std::time::Instant::now()))
        }
        "perf.measure" => {
            let seconds = p.opt_i64("seconds")?.unwrap_or(10);
            if !(1..=super::perf::MEASURE_MAX_SECS).contains(&seconds) {
                return Err(ControlError::bad_request("`seconds` must be 1 to 60"));
            }
            let log = app.perf_log().ok_or_else(|| no_window("drawing log"))?;
            log.measure(Duration::from_secs(seconds as u64), call.run)
        }
        "perf.settings.get" => perf_settings_json(&*app),
        "perf.settings.hold" => {
            host.hold_perf(&*app, session, p, call.run)?;
            perf_settings_json(&*app)
        }
        "window.show" => {
            app.show_window(call.timeout)?;
            Ok(json!({"shown": true}))
        }
        "ui.open" => {
            let panel = p.str("panel")?.trim().to_ascii_lowercase();
            app.open_panel(&panel, call.timeout)?;
            Ok(json!({"opened": panel}))
        }
        other => Err(ControlError::new(ErrorCode::Internal, format!("no app handler for {other}"))),
    }
}

fn perf_settings_json(app: &dyn AppExecutor) -> Result<Value, ControlError> {
    let mut out = Map::new();
    let mut held = Map::new();
    for s in app.perf_settings()? {
        out.insert(s.field.name().into(), s.field.json(s.value));
        if let Some(own) = s.own {
            held.insert(s.field.name().into(), s.field.json(own));
        }
    }
    // The owner's own value of each setting a hold shows another for.
    out.insert("held_over".into(), Value::Object(held));
    Ok(Value::Object(out))
}

/// The `screenshot` result. `scaled` is true when the window was larger than one answer allows
/// and the image was shrunk to fit; `window_width`/`window_height` then give the real size.
pub(crate) fn screenshot_json(shot: super::shot::Shot) -> Value {
    let mut out = json!({
        "format": "png",
        "bytes": shot.png.len(),
        "width": shot.width,
        "height": shot.height,
        "scaled": shot.scaled_from.is_some(),
        "data": super::protocol::base64_encode(&shot.png),
    });
    if let Some((w, h)) = shot.scaled_from {
        out["window_width"] = json!(w);
        out["window_height"] = json!(h);
        out["note"] = json!(format!(
            "scaled down from {w}x{h} to {}x{} to fit the 16 MiB answer limit",
            shot.width, shot.height
        ));
    }
    out
}

/// No text, fractions, booleans or values the game would wrap.
fn positive_number(v: &Value, name: &str) -> Result<i32, ControlError> {
    v.as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| *n >= 1)
        .ok_or_else(|| ControlError::bad_request(format!("`{name}` must be a plain whole number from 1 to 2147483647")))
}

fn sell_exact(ctx: &CommandContext<'_>, item: &str, qty: i32) -> Result<(), ControlError> {
    ctx.exit_combat_in_place(500);
    if !ctx.is_running() {
        return Err(ControlError::new(ErrorCode::Cancelled, "cancelled before selling"));
    }
    let before = ctx.bot.state.last_sale.read().0;
    let args = [FlashArg::from(item), FlashArg::from(qty)];
    let reply = ctx.flash.call_str("sellItemQty", &args)?;
    let cid = match reply.as_str() {
        "not found" => return Err(ControlError::new(ErrorCode::NotFound, "item not found in inventory")),
        "not enough" => return Err(ControlError::new(ErrorCode::Refused, "not enough items in this stack")),
        "ambiguous name" => return Err(ControlError::new(ErrorCode::Refused, "more than one stack has that name")),
        "busy" => return Err(ControlError::new(ErrorCode::Busy, "another sale is pending or cooling down")),
        _ => reply.strip_prefix("sent:")
            .and_then(|id| id.parse::<i64>().ok())
            .filter(|id| *id > 0)
            .ok_or_else(|| ControlError::new(ErrorCode::Unsupported, "selling an exact quantity is unsupported by this host"))?,
    };
    // A dispatch is not a receipt. Never retry an unconfirmed sale.
    if !ctx.wait_until(5_000, 50, || {
        let (seq, sold_id, sold_qty) = *ctx.bot.state.last_sale.read();
        seq != before && sold_id == cid && sold_qty == qty
    }) {
        let code = if ctx.is_running() { ErrorCode::Timeout } else { ErrorCode::Cancelled };
        return Err(ControlError::new(code, "sale sent but unconfirmed, check inventory before retrying"));
    }
    Ok(())
}

/// A C# script running on the tab owns it: nothing else starts there until it ends.
pub(crate) fn refuse_while_cs_runs(bot: &Arc<Bot>) -> Result<(), ControlError> {
    if crate::script_library::skua::cs_running(bot) {
        return Err(ControlError::new(ErrorCode::Refused, crate::script_library::skua::CS_RUNNING_REFUSAL));
    }
    Ok(())
}

pub(super) fn need_login(bot: &Bot) -> Result<(), ControlError> {
    if !bot.is_game_loaded() && bot.flash().is_none() {
        return Err(ControlError::new(ErrorCode::NoGame, "the game is not loaded in this tab"));
    }
    if !bot.is_logged_in() {
        return Err(ControlError::new(ErrorCode::NotLoggedIn, "log in first (in the app)"));
    }
    Ok(())
}

fn game_flash(bot: &Bot) -> Result<crate::game::flash::Flash, ControlError> {
    bot.flash()
        .ok_or_else(|| ControlError::new(ErrorCode::NoGame, "the game is not loaded in this tab"))
}

/// The player's id in the room (`world.myAvatar.uid`), or the login id before the host has
/// reported one.
fn player_uid(bot: &Bot) -> i32 {
    let uid = bot.read_player(|s| s.uid);
    if uid > 0 { uid } else { bot.state.user_id() }
}

/// Sends one message `script_cmds` built, through the same outbound guard as everything else.
fn send_fixed(bot: &Bot, session: &Session, packet: &str, to_server: bool) -> Result<Value, ControlError> {
    let sent = if to_server {
        bot.capture.send_to_server(packet)
    } else {
        bot.capture.send_to_client(packet)
    };
    sent.map_err(|e| {
        let code = if e.starts_with(guard::BLOCKED_PREFIX) { ErrorCode::Blocked } else { ErrorCode::GameError };
        ControlError::new(code, e)
    })?;
    let to = if to_server { "server" } else { "game window" };
    bot.logs.push_debug(format!("[Control] {} sent a fixed game message to the {to}", session.client));
    Ok(json!({"sent": true}))
}

/// Runs `f` with a command context like the `.gbot` runner's, whose `running` flag is the
/// request's own: a cancel, timeout or stop ends the command at its next check.
pub(crate) fn with_ctx<R>(
    bot: &Bot,
    run: &AtomicBool,
    config: BotConfig,
    f: impl FnOnce(&mut CommandContext<'_>) -> R,
) -> Result<R, ControlError> {
    let flash = bot
        .flash()
        .ok_or_else(|| ControlError::new(ErrorCode::NoGame, "the game is not loaded in this tab"))?;
    let mut config = config;
    let mut vars = BotVars::default();
    let mut skill_cursor = 0usize;
    let mut active_skill_set = String::new();
    let mut call_stack: Vec<BotCallFrame> = Vec::new();
    let mut current_bot_dir: Option<PathBuf> = None;
    let mut ctx = CommandContext {
        bot,
        flash: &flash,
        config: &mut config,
        idx: 0,
        vars: &mut vars,
        skill_cursor: &mut skill_cursor,
        active_skill_set: &mut active_skill_set,
        call_stack: &mut call_stack,
        grant: None,
        current_bot_dir: &mut current_bot_dir,
        running: run,
        username: bot.read_player(|p| p.username.clone()),
    };
    Ok(f(&mut ctx))
}

/// The loaded bot's combat settings (its skills and delays) with drop handling turned off,
/// so a control fight takes only what it was asked for.
fn fight_config(bot: &Bot, keep: Option<&str>) -> BotConfig {
    let mut cfg = bot.runner.config();
    cfg.enable_pickup_all = false;
    cfg.enable_pickup_ac_tagged = false;
    cfg.enable_rejection = false;
    cfg.drops = keep.map(|k| vec![k.to_string()]).unwrap_or_default();
    cfg.enable_pickup = keep.is_some();
    cfg
}

/// Whether a monster name from a fight command picks this monster, by the rules the game's
/// own attack uses: `*` or nothing is any, `id:N` is the map id, else part of the name.
fn monster_matches(wanted: &str, mon_map_id: i64, name: &str) -> bool {
    let wanted = wanted.trim().to_lowercase();
    if let Some(id) = ["id'", "id.", "id:", "id-"].iter().find_map(|p| wanted.strip_prefix(p)) {
        return id.trim().parse() == Ok(mon_map_id);
    }
    wanted.is_empty() || wanted == "*" || name.to_lowercase().contains(&wanted)
}

/// The script library with the size and time of each file it was read from.
type CachedLibrary = ([Option<(SystemTime, u64)>; 3], Arc<Library>);

/// Removes the fight's event listener, also when the fight panics.
struct Listening<'a>(&'a Bot, u64);

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        self.0.events.unsubscribe(self.1);
    }
}

/// Runs a control fight and tells why it did not happen: `None` once a matching monster died in
/// the player's cell during it. It only watches; the fighting is the script command's own.
fn fight(
    bot: &Bot,
    run: &AtomicBool,
    limit: Duration,
    config: BotConfig,
    cmd: BotCommand,
    monster: &str,
    hunt: bool,
) -> Result<Option<&'static str>, ControlError> {
    let started = Instant::now();
    let dead = || bot.read_player(|p| p.max_hp > 0 && (!p.alive || p.hp <= 0));
    // Answer before the call's own time limit does, so the caller learns why.
    let wait = limit.saturating_sub(Duration::from_secs(2).min(limit / 4));
    while dead() && run.load(Ordering::Acquire) {
        if started.elapsed() >= wait {
            return Ok(Some("the character is dead and did not respawn in time"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let wanted = with_ctx(bot, run, config.clone(), |ctx| ctx.resolve_name(monster))?;
    let absent = if hunt { "no such monster on this map" } else { "no such monster in this cell" };
    let cell = bot.read_player(|p| p.cell.clone());
    let present = {
        let monsters = bot.state.monsters.read();
        // A list without names (or none yet) proves nothing: let the fight try.
        monsters.is_empty()
            || monsters.iter().any(|m| m.name.is_empty())
            || monsters.iter().any(|m| {
                (hunt || m.cell.eq_ignore_ascii_case(&cell)) && monster_matches(&wanted, i64::from(m.mon_map_id), &m.name)
            })
    };
    if !present {
        return Ok(Some(absent));
    }

    let killed = Arc::new(AtomicBool::new(false));
    let died = Arc::new(AtomicBool::new(false));
    let sink = {
        let (killed, died, wanted) = (killed.clone(), died.clone(), wanted);
        let player = bot.state.clone();
        move |event: &BotEvent| match event.kind {
            EventKind::PlayerDied => died.store(true, Ordering::Release),
            EventKind::MonsterKilled => {
                let text = |key: &str| event.data.get(key).and_then(Value::as_str).unwrap_or("");
                let id = event.data.get("mon_map_id").and_then(Value::as_i64).unwrap_or(0);
                if monster_matches(&wanted, id, text("name"))
                    && player.player.read().cell.eq_ignore_ascii_case(text("cell"))
                {
                    killed.store(true, Ordering::Release);
                }
            }
            _ => {}
        }
    };
    let mask = EventKind::MonsterKilled.bit() | EventKind::PlayerDied.bit();
    let _listening = Listening(bot, bot.events.subscribe(mask, Arc::new(sink)));
    run_one(bot, run, config, cmd)?;

    Ok(if killed.load(Ordering::Acquire) {
        None
    } else if !run.load(Ordering::Acquire) {
        Some("stopped")
    } else if died.load(Ordering::Acquire) || dead() {
        Some("the character died")
    } else if !bot.is_logged_in() {
        Some("the character logged out")
    } else {
        Some("no matching monster died")
    })
}

pub(crate) fn run_one(bot: &Bot, run: &AtomicBool, config: BotConfig, cmd: BotCommand) -> Result<(), ControlError> {
    with_ctx(bot, run, config, |ctx| {
        commands::execute_command(ctx, &cmd);
    })
}

/// The one analysis of a run that every capability check reads, on every route that loads or
/// starts one (`bot.load`, `scripts.run`, `bot.start`): the steps exactly as they will run (the
/// parsed `.gbot` or the compiled quest chain), read with the folder of the file they came from
/// so the steps of the scripts their `LoadBot` steps start count too. The owner's approval gate
/// reads the same children; this decides which capabilities the session needs.
fn run_report(config: &BotConfig, path: Option<&Path>) -> Result<ScriptReport, ControlError> {
    risk::analyze_config(config, path).map_err(|e| {
        ControlError::new(ErrorCode::Internal, format!("could not read the steps back: {e}"))
    })
}

/// [`run_report`] of a file before it loads (`is_chain`: a `.bqchain` quest chain).
pub(crate) fn file_run_report(raw: &str, path: &Path, is_chain: bool) -> Result<ScriptReport, ControlError> {
    if is_chain {
        let compiled = script_library::chain::QuestChain::parse(raw)
            .and_then(|c| c.compile())
            .map_err(|e| ControlError::bad_request(format!("not a quest chain: {e}")))?;
        run_report(&compiled.config, None)
    } else {
        let config = BotConfig::from_gbot_json(raw).map_err(|e| ControlError::bad_request(format!("parse error: {e}")))?;
        run_report(&config, Some(path))
    }
}

/// [`run_report`] of the steps loaded now (Bot window edits included).
pub(crate) fn loaded_run_report(bot: &Bot) -> Result<ScriptReport, ControlError> {
    let path = match bot.runner.provenance() {
        script_library::gate::Provenance::Gbot { path, .. } => path,
        _ => None,
    };
    run_report(&bot.runner.config(), path.as_deref())
}

/// The risky steps of a `.gbot` this session may not run.
fn check_script_caps(report: &ScriptReport, caps: Caps) -> Result<(), ControlError> {
    if let Some(reason) = report.blocked_reason() {
        return Err(ControlError::new(ErrorCode::Blocked, format!("Not run. {reason}")));
    }
    for flag in &report.flags {
        let need = match flag.kind {
            RiskKind::RawPacket => Some(Cap::PacketSend),
            RiskKind::ShopLoad => Some(Cap::Shop),
            RiskKind::Buy | RiskKind::Sell => Some(Cap::Trade),
            RiskKind::Bank => Some(Cap::Bank),
            _ => None,
        };
        if let Some(cap) = need
            && flag.level >= RiskLevel::Medium
            && !caps.has(cap)
        {
            let step = flag.step.map_or(String::new(), |s| format!(" (step {s})"));
            return Err(ControlError::new(
                ErrorCode::Forbidden,
                format!("the script{step} needs the `{cap}` capability: {}", flag.reason),
            ));
        }
    }
    Ok(())
}

/// Every control route that starts a run goes through here: the session's capabilities are
/// checked against [`loaded_run_report`] of what is loaded at that moment, then the owner's
/// approval gate runs.
fn start_checked(host: &ControlHost, session: &Session, bot: &Arc<Bot>) -> Result<(), ControlError> {
    start_checked_without(host, session, bot, Rights::NONE, None)
}

/// [`start_checked`] for a run that never holds the rights in `held_back`, whatever the session
/// may do.
pub(super) fn start_checked_without(
    host: &ControlHost,
    session: &Session,
    bot: &Arc<Bot>,
    held_back: Rights,
    class: Option<&crate::aio::classes::ClassStart>,
) -> Result<(), ControlError> {
    check_script_caps(&loaded_run_report(bot)?, host.effective_caps(session))?;
    // Asked again on the very steps that run, once the run has its permit.
    let still = |run: &Starting<'_>| host.admit_run(bot, session, run).map_err(|e| e.message);
    let by = match session.role {
        Role::Agent => IssuedBy::Agent(host.switch),
        Role::Script => IssuedBy::Owner,
    };
    // An agent's run never holds a risky right the agent did not have when it started it.
    let caps = host.effective_caps(session);
    let withheld = if session.role == Role::Agent {
        Cap::RISKY
            .iter()
            .filter(|cap| !caps.has(**cap))
            .filter_map(|cap| right_of(*cap))
            .filter(|right| *right != Right::Plugins)
            .fold(held_back, Rights::with)
    } else {
        held_back
    };
    start_gated(bot, Starter { class, origin: crate::engine::run_record::RunOrigin::Agent, by, withheld, still: Some(&still) })
}

/// Whether `run_id` is the run going on in the tab now.
fn is_current_run(bot: &Bot, run_id: &str) -> bool {
    bot.runner.is_running() && bot.runner.runs().current().is_some_and(|run| run.run_id == run_id)
}

/// Starts the loaded steps through the owner's approval gate (the same one every Start button
/// uses). A refusal comes back with the gate's own words and the file; a run that ends at once
/// (its drop filter refused, say) comes back with the reason it gave. Never a silent no-op.
fn start_gated(bot: &Arc<Bot>, starter: Starter<'_>) -> Result<(), ControlError> {
    let file = || {
        let name = bot.runner.loaded_name();
        match bot.runner.provenance() {
            script_library::gate::Provenance::Gbot { path: Some(p), .. } => format!(" File: {}", p.shown()),
            _ if name.trim().is_empty() => String::new(),
            _ => format!(" Loaded: {name}"),
        }
    };
    if let Err(why) = bot.start_bot_as(starter) {
        let code = match bot.runner.check_gate(&bot.scripts_state_path()) {
            Err(script_library::gate::Refusal::NeedsApproval { .. }) => ErrorCode::NeedsApproval,
            Err(script_library::gate::Refusal::Blocked(_)) => ErrorCode::Blocked,
            _ if !bot.is_logged_in() => ErrorCode::NotLoggedIn,
            _ => ErrorCode::Refused,
        };
        return Err(ControlError::new(code, format!("{why}{}", file())));
    }
    if !bot.runner.is_running()
        && let Some(why) = bot.progress.snapshot().failure
    {
        return Err(ControlError::new(ErrorCode::Refused, format!("Not run. {why}{}", file())));
    }
    Ok(())
}

fn report_json(report: &ScriptReport) -> Value {
    json!({
        "steps": report.steps,
        "flags": report.flags.iter().map(|f| json!({
            "step": f.step,
            "level": f.level.label(),
            "reason": f.reason,
        })).collect::<Vec<_>>(),
        "highest": report.highest_level().map(RiskLevel::label),
        "blocked": report.blocked_reason(),
        "trades": report.trades.iter().map(|t| t.line()).collect::<Vec<_>>(),
        "unsupported": report.unsupported,
    })
}

fn load_checked(bot: &Bot, path: &Path, raw: &str) -> Result<String, ControlError> {
    load_adjusted(bot, path, raw, |_| {})
}

/// What a file asked for that an agent's load did not switch on.
#[derive(Default)]
struct LeftOff {
    provoke: bool,
    follow: bool,
}

/// `load_checked` for an agent's `bot.load`: a file's options apply as it loads, before the
/// owner has approved it. One that turns Provoke Monsters on is loaded with that left off (unless
/// it is on already), and a file the owner has not approved leaves who to follow as it was.
/// Returns the name and what was left off.
fn load_for_agent(bot: &Bot, path: &Path, raw: &str, approved: bool) -> Result<(String, LeftOff), ControlError> {
    let mut left_off = LeftOff::default();
    let name = load_adjusted(bot, path, raw, |cfg| {
        let own = bot.options.own();
        left_off.provoke = cfg.provoke_monsters && !own.provoke_monsters;
        cfg.provoke_monsters &= !left_off.provoke;
        if !approved {
            let same = own.follow_enabled && own.follow_player.eq_ignore_ascii_case(cfg.follow_name.trim());
            left_off.follow = cfg.follow_check && !cfg.follow_name.trim().is_empty() && !same;
            cfg.follow_check = own.follow_enabled;
            if own.follow_enabled {
                cfg.follow_name = own.follow_player;
            }
        }
    })?;
    Ok((name, left_off))
}

fn load_adjusted(
    bot: &Bot,
    path: &Path,
    raw: &str,
    adjust: impl FnOnce(&mut crate::engine::gbot::BotConfig),
) -> Result<String, ControlError> {
    let name = path
        .file_name()
        .map_or_else(|| path.shown().to_string(), |n| n.to_string_lossy().into_owned());
    bot.load_gbot_at(&name, raw, Some(path), adjust)
        .map_err(|e| ControlError::bad_request(format!("could not load {name}: {e}")))?;
    Ok(name)
}

/// Parses, compiles and loads a quest chain; returns its name.
fn load_chain(bot: &Bot, raw: &str) -> Result<String, ControlError> {
    let chain = script_library::chain::QuestChain::parse(raw)
        .map_err(|e| ControlError::bad_request(format!("not a quest chain: {e}")))?;
    let compiled = chain
        .compile()
        .map_err(|e| ControlError::bad_request(format!("could not load {}: {e}", chain.name)))?;
    bot.load_quest_chain(&chain.name, compiled)
        .map_err(|e| ControlError::bad_request(format!("could not load {}: {e}", chain.name)))?;
    Ok(chain.name)
}

/// The drop filter state for `drops.filter.get` and `set`.
fn drop_filter_json(bot: &Bot) -> Value {
    let g = &bot.drop_governor;
    let current = g.current();
    json!({
        "owner": g.owner_filter(),
        "in_force": current.as_ref().map(|(f, _)| f),
        "set_by": current.as_ref().map(|(_, s)| s),
        "actions_sent": g.actions_sent(),
        "slow_down_warnings": g.warnings_seen(),
        "untrusted_paths": ["/owner/keep/*", "/owner/reject/*", "/in_force/keep/*", "/in_force/reject/*"],
    })
}

/// What a script is told after setting its list: that list only, never the owner's filter.
fn script_drops_json(bot: &Bot) -> Value {
    let g = &bot.drop_governor;
    let own = g.current().filter(|(_, by)| matches!(by, FilterSource::Script)).map(|(f, _)| f);
    json!({
        "script": own,
        "actions_sent": g.actions_sent(),
        "slow_down_warnings": g.warnings_seen(),
        "untrusted_paths": ["/script/keep/*", "/script/reject/*"],
    })
}

/// The options in force, with the tab's own value of each one a hold shows another for.
fn options_answer(bot: &Bot) -> Value {
    let own = options_json(&bot.options.own());
    let mut out = options_json(&bot.options.get());
    let held: Map<String, Value> = bot
        .options
        .holds()
        .iter()
        .map(|h| (h.field.name().to_owned(), own[h.field.name()].clone()))
        .collect();
    if !held.is_empty() {
        out["held_over"] = Value::Object(held);
    }
    out
}

/// The options a request names, checked.
fn option_values(p: &Params<'_>) -> Result<Vec<(OptionField, i32)>, ControlError> {
    let mut out = Vec::new();
    for field in OptionField::ALL {
        let name = field.name();
        if !field.is_number() {
            if let Some(v) = p.opt_bool(name)? {
                out.push((*field, i32::from(v)));
            }
        } else if let Some(v) = p.opt_i32(name)? {
            let (range, rule) = match field {
                OptionField::Fps => (10..=60, "10 to 60"),
                _ => (1..=99, "1 to 99"),
            };
            if !range.contains(&v) {
                return Err(ControlError::bad_request(format!("`{name}` must be {rule}")));
            }
            out.push((*field, v));
        }
    }
    Ok(out)
}

/// An agent may turn Provoke Monsters off but never on: it sends attacks to the server every
/// second, so turning it on is the owner's choice. A script the owner approved may.
fn refuse_agent_provoke(session: &Session, values: &[(OptionField, i32)]) -> Result<(), ControlError> {
    if session.role == Role::Agent && values.iter().any(|(f, v)| *f == OptionField::ProvokeMonsters && *v != 0) {
        return Err(ControlError::new(
            ErrorCode::Forbidden,
            "an agent can only turn `provoke_monsters` off: it sends attacks to the server every second, so the owner turns it on in Game Options",
        ));
    }
    Ok(())
}

pub(crate) fn options_json(o: &crate::options::BotOptions) -> Value {
    json!({
        "infinite_range": o.infinite_range,
        "provoke_monsters": o.provoke_monsters,
        "enemy_magnet": o.enemy_magnet,
        "lag_killer": o.lag_killer,
        "hide_players": o.hide_players,
        "disable_animations": o.disable_animations,
        "skip_cutscenes": o.skip_cutscenes,
        "walk_speed_enabled": o.walk_speed_enabled,
        "walk_speed": o.walk_speed,
        "anti_counter": o.anti_counter,
        "fps": o.fps,
    })
}

fn find_drop(bot: &Bot, p: &Params<'_>) -> Result<Vec<crate::state::DropItem>, ControlError> {
    let name = p.opt_str("name")?;
    let id = p.opt_i32("id")?;
    if name.is_none() && id.is_none() {
        return Err(ControlError::bad_request("give `name` or `id`"));
    }
    let found: Vec<_> = bot
        .state
        .drop_list()
        .into_iter()
        .filter(|d| {
            id.is_some_and(|i| d.id == i)
                || name.as_deref().is_some_and(|n| d.name.eq_ignore_ascii_case(n.trim()))
        })
        .collect();
    if found.is_empty() {
        return Err(ControlError::new(ErrorCode::NotFound, "no waiting drop matches"));
    }
    Ok(found)
}

/// How long a question to the owner waits (`timeout_ms`; the prompt raises or lowers it to its limits).
fn question_timeout(p: &Params<'_>) -> Result<Duration, ControlError> {
    Ok(p.opt_i64("timeout_ms")?
        .map_or(super::prompt::DEFAULT_TIMEOUT, |ms| Duration::from_millis(ms.max(0) as u64)))
}

fn pseudo_room() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(42_424);
    10_000 + nanos % 89_999
}

/// Chat goes out only from the game's own chat box: `packet.send` refuses chat messages. A
/// packet can carry several messages (separated by NUL or a line break); each one is checked.
fn is_chat_packet(packet: &str) -> bool {
    packet.split(['\0', '\n', '\r']).any(|message| {
        let lower = message.trim().to_ascii_lowercase();
        lower.starts_with("%xt%")
            && lower
                .split('%')
                .nth(3)
                .is_some_and(|op| matches!(op.trim(), "message" | "whisper" | "chatm"))
    })
}

/// Whether a raw message names the game's provoke command, in any shape the server reads:
/// `%xt%zm%aggroMon%...` or JSON, where a name can be written with `\u` escapes.
fn is_provoke_packet(packet: &str) -> bool {
    guard::packet_messages(packet).iter().any(|m| m.to_ascii_lowercase().contains("aggromon"))
}

/// One log line for a question: addresses hidden, line breaks and control characters as spaces.
fn question_line(tag: &str, text: &str) -> String {
    let one: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("{tag} {}", redact::redact(&one))
}

#[allow(clippy::too_many_lines)]
fn run_engine(
    host: &ControlHost,
    session: &Session,
    call: &Call<'_>,
    p: &Params<'_>,
    tab: u64,
    bot: &Arc<Bot>,
) -> Result<Value, ControlError> {
    let run = call.run;
    match call.spec.id {
        "state" => {
            let sections = p.opt_str_list("sections")?.unwrap_or_default();
            let opts = state_view::StateOptions {
                raw_items: p.bool_or("raw", false)?,
            };
            state_view::state_json_while(bot, tab, &sections, opts, &|| run.load(Ordering::Acquire))
        }
        "logs.tail" => {
            let channel = p.opt_str("channel")?.unwrap_or_else(|| "all".into());
            let n = p.opt_i64("lines")?.unwrap_or(50).clamp(1, 500) as usize;
            let chans: &[&str] = match channel.as_str() {
                "all" => &["debug", "script", "chat"],
                "debug" => &["debug"],
                "script" => &["script"],
                "chat" => &["chat"],
                other => return Err(ControlError::bad_request(format!("unknown channel `{other}`"))),
            };
            let mut out = Vec::new();
            for ch in chans {
                let lines = match *ch {
                    "debug" => bot.logs.debug_lines(),
                    "script" => bot.logs.script_lines(),
                    _ => bot.logs.chat_lines(),
                };
                let start = lines.len().saturating_sub(n);
                for line in &lines[start..] {
                    out.push(json!({
                        "channel": ch,
                        "text": redact::redact(line),
                        // Every channel: the Script log holds helper and script text too.
                        "untrusted": true,
                    }));
                }
            }
            Ok(json!({"tab": tab, "lines": out, "untrusted_paths": ["/lines/*/text"]}))
        }
        "options.get" => Ok(options_answer(bot)),
        "options.set" => {
            let values = option_values(p)?;
            refuse_agent_provoke(session, &values)?;
            write_options(bot, session, &values);
            Ok(options_answer(bot))
        }
        "options.hold" => {
            let values = option_values(p)?;
            if values.is_empty() {
                return Err(ControlError::bad_request("name at least one option to hold"));
            }
            refuse_agent_provoke(session, &values)?;
            let _one = host.hold_gate.lock();
            let before = bot.options.hold(session.id, &values).map_err(hold_refused)?;
            if !call.run.load(Ordering::Acquire) {
                bot.options.undo_hold(&before);
                return Err(ControlError::new(ErrorCode::Cancelled, "the request was cancelled; nothing new is held"));
            }
            Ok(options_answer(bot))
        }
        "options.release" => {
            let _one = host.hold_gate.lock();
            if !call.run.load(Ordering::Acquire) {
                return Err(ControlError::new(ErrorCode::Cancelled, "the request was cancelled; nothing was released"));
            }
            let released = host.release_named(session.id, bot, p.opt_str_list("names")?)?;
            Ok(json!({"released": released, "options": options_answer(bot)}))
        }
        "scripts.search" => {
            let lib = host.library()?;
            let category = match p.opt_str("category")? {
                Some(c) => Some(
                    Category::from_label(&c)
                        .ok_or_else(|| ControlError::bad_request(format!("unknown category `{c}`")))?,
                ),
                None => None,
            };
            let format = match p.opt_str("format")?.as_deref() {
                None => None,
                Some("gbot") => Some(ScriptFormat::Gbot),
                Some("chain") | Some("bqchain") => Some(ScriptFormat::Chain),
                Some("skua") | Some("skua-cs") => Some(ScriptFormat::SkuaCs),
                Some("lua") => Some(ScriptFormat::Lua),
                Some(other) => return Err(ControlError::bad_request(format!("unknown format `{other}`"))),
            };
            let limit = p.opt_i64("limit")?.unwrap_or(20).clamp(1, 200) as usize;
            let state = host.scripts_state();
            let filter = Filter {
                query: p.opt_str("query")?.unwrap_or_default(),
                category,
                format,
                favorites_only: false,
            };
            let hits = lib.filter_indices(&filter, &state.favorites);
            let entries: Vec<Value> = hits
                .iter()
                .take(limit)
                .map(|i| {
                    let e = &lib.entries[*i];
                    json!({
                        "id": e.entry.id,
                        "title": e.entry.title,
                        "format": e.entry.format.label(),
                        "category": e.category.label(),
                        "author": e.entry.author,
                        "source": e.entry.source_repo,
                        "description": e.entry.description,
                        "runnable": e.entry.format.runs_here(),
                        "approved": script_library::gate::may_run(&state, &e.entry.format.approval_key(&e.entry.sha256)),
                    })
                })
                .collect();
            Ok(json!({
                "total": hits.len(),
                "entries": entries,
                "untrusted_paths": ["/entries/*/title", "/entries/*/author", "/entries/*/source", "/entries/*/description"],
            }))
        }
        "scripts.preview" | "scripts.run" => {
            let id = p.str("id")?;
            let lib = host.library()?;
            let entry = lib
                .entries
                .iter()
                .find(|e| e.entry.id == id)
                .ok_or_else(|| ControlError::new(ErrorCode::NotFound, format!("no library script `{id}`")))?;
            let path = lib.file_path(&entry.entry);
            let raw = script_library::gate::read_script(&path)
                .map_err(|e| ControlError::new(ErrorCode::NotFound, format!("could not read the script: {e}")))?;
            let sha = script_library::sha256_hex(raw.as_bytes());
            let state = host.scripts_state();
            // The file's own hash until the report is read; then the gate's key, which also
            // covers the scripts it starts.
            let approved = script_library::gate::may_run(&state, &entry.entry.format.approval_key(&sha));
            if !entry.entry.format.runs_here() {
                if call.spec.id == "scripts.run" {
                    return Err(ControlError::new(
                        ErrorCode::Unsupported,
                        format!("only .gbot scripts and quest chains run from here; this is a {}", entry.entry.format.label()),
                    ));
                }
                return Ok(json!({
                    "id": id, "title": entry.entry.title, "format": entry.entry.format.label(),
                    "sha256": sha, "approved": approved, "runnable": false,
                    "untrusted_paths": ["/title"],
                }));
            }
            let is_chain = entry.entry.format == ScriptFormat::Chain;
            let report = if is_chain {
                script_library::chain::analyze_chain_text(&raw)
            } else {
                risk::analyze_gbot_from(&raw, &path)
            };
            let approved = script_library::gate::may_run(&state, &report.approval_key);
            if call.spec.id == "scripts.preview" {
                let mut v = report_json(&report);
                if let Value::Object(m) = &mut v {
                    m.insert("id".into(), json!(id));
                    m.insert("title".into(), json!(entry.entry.title));
                    m.insert("format".into(), json!(entry.entry.format.label()));
                    m.insert("sha256".into(), json!(sha));
                    m.insert("approved".into(), json!(approved));
                    m.insert("approval_key".into(), json!(report.approval_key));
                    m.insert("may_trade".into(), json!(script_library::gate::may_trade(&state, &report.approval_key)));
                    m.insert("runnable".into(), json!(report.blocked_reason().is_none()));
                    m.insert(
                        "untrusted_paths".into(),
                        json!(["/title", "/steps/*", "/flags/*/reason", "/trades/*", "/unsupported/*"]),
                    );
                }
                return Ok(v);
            }
            let run = file_run_report(&raw, &path, is_chain)?;
            check_script_caps(&run, host.effective_caps(session))?;
            if !approved {
                return Err(ControlError::new(
                    ErrorCode::NeedsApproval,
                    "the owner has not approved this exact file: open it in Farm and press Run once",
                ));
            }
            if bot.runner.is_running() {
                return Err(ControlError::new(ErrorCode::Refused, "a bot is already running; stop it first"));
            }
            refuse_while_cs_runs(bot)?;
            let name = if is_chain {
                load_chain(bot, &raw)?
            } else {
                load_checked(bot, &path, &raw)?
            };
            if !bot.is_logged_in() {
                return Ok(json!({"loaded": name, "started": false, "reason": "the game is not logged in; bot.start runs it after login"}));
            }
            start_checked(host, session, bot)?;
            Ok(json!({"loaded": name, "started": true}))
        }
        "plugins.list" => {
            let entries: Vec<Value> = bot
                .plugins
                .list_entries()
                .into_iter()
                .map(|e| {
                    json!({
                        "id": e.id,
                        "name": e.meta.name,
                        "author": e.meta.author,
                        "version": e.meta.version,
                        "loaded": e.loaded,
                        "path": e.path.display().to_string(),
                        "error": e.last_error,
                    })
                })
                .collect();
            Ok(json!({"plugins": entries, "untrusted_paths": ["/plugins/*/name", "/plugins/*/author"]}))
        }
        "plugins.load" => {
            let path = PathBuf::from(p.str("path")?);
            if !path.is_absolute() || path.extension().and_then(|e| e.to_str()) != Some("lua") {
                return Err(ControlError::bad_request("`path` must be an absolute path to a .lua file"));
            }
            // A plugin runs with the app's full power, so the owner must have approved this
            // exact file. The file is read once and those bytes are what run (and rerun on a
            // reload); the file is never read again, so a swap after the check changes nothing.
            let bytes = script_library::files::read_limited(&path, script_library::files::MAX_SCRIPT_BYTES)
                .map_err(|e| ControlError::new(ErrorCode::NotFound, format!("could not read {}: {e}", path.shown())))?;
            let ticket = permit::ticket();
            let key = script_library::ScriptFormat::Lua.approval_key(&script_library::sha256_hex(&bytes));
            if host.scripts_state().needs_preview(&key) {
                return Err(ControlError::new(
                    ErrorCode::NeedsApproval,
                    "the owner has not approved this exact plugin file in BeastQuest",
                ));
            }
            let id = bot
                .plugins
                .load_approved_since(bot.clone(), path, &bytes, ticket)
                .map_err(|e| ControlError::new(ErrorCode::GameError, e))?;
            if !host.admit_plugin(bot, session, &id) {
                bot.plugins.unload_plugin(&id);
                return Err(ControlError::new(ErrorCode::Cancelled, "the owner turned plugins for AI agents off, so it was unloaded"));
            }
            bot.logs.push_debug(format!("[Control] Plugin {id} loaded by {}", session.client));
            Ok(json!({"id": id}))
        }
        "plugins.unload" => {
            let id = p.str("id")?;
            if !bot.plugins.list_entries().iter().any(|e| e.id == id && e.loaded) {
                return Err(ControlError::new(ErrorCode::NotFound, format!("no loaded plugin `{id}`")));
            }
            bot.plugins.unload_plugin(&id);
            Ok(json!({"id": id}))
        }
        "wait.for" => wait_for(bot, p, run),
        "bot.load" => {
            let path = PathBuf::from(p.str("path")?);
            let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
            let is_chain = ext.as_deref() == Some(script_library::chain::CHAIN_EXTENSION);
            if !path.is_absolute() || !(is_chain || ext.as_deref() == Some("gbot")) {
                return Err(ControlError::bad_request("`path` must be an absolute path to a .gbot or .bqchain file"));
            }
            if bot.runner.is_running() {
                return Err(ControlError::new(ErrorCode::Refused, "a bot is running; stop it first"));
            }
            let raw = script_library::gate::read_script(&path)
                .map_err(|e| ControlError::new(ErrorCode::NotFound, format!("could not read {}: {e}", path.shown())))?;
            let report = file_run_report(&raw, &path, is_chain)?;
            check_script_caps(&report, host.effective_caps(session))?;
            let (name, left_off) = if is_chain {
                (load_chain(bot, &raw)?, LeftOff::default())
            } else if session.role == Role::Agent {
                // The approval is for the file's own bytes; `report` read a rebuilt copy.
                let key = risk::analyze_gbot_from(&raw, &path).approval_key;
                // While nobody is asked, no file counts as approved for this: an agent's load
                // never changes who is followed.
                let approved = script_library::gate::asks() && !host.scripts_state().needs_preview(&key);
                load_for_agent(bot, &path, &raw, approved)?
            } else {
                (load_checked(bot, &path, &raw)?, LeftOff::default())
            };
            let mut out = json!({"loaded": name, "steps": bot.runner.command_count()});
            if left_off.provoke {
                out["provoke_monsters_left_off"] = json!(true);
            }
            if left_off.follow {
                out["follow_left_off"] = json!(true);
            }
            Ok(out)
        }
        "bot.start" => {
            need_login(bot)?;
            if bot.runner.is_running() {
                return Ok(json!({"running": true}));
            }
            refuse_while_cs_runs(bot)?;
            if bot.runner.command_count() == 0 {
                return Err(ControlError::bad_request("no bot is loaded (bot.load or scripts.run first)"));
            }
            start_checked(host, session, bot)?;
            Ok(json!({"running": bot.runner.is_running()}))
        }
        "bot.pause" => {
            let paused = p.opt_bool("paused")?.ok_or_else(|| ControlError::bad_request("missing `paused`"))?;
            if !bot.runner.is_running() {
                return Err(ControlError::new(ErrorCode::Refused, "no bot is running"));
            }
            bot.set_bot_paused(paused);
            Ok(json!({"paused": bot.runner.is_paused()}))
        }
        "aio.state" => aio_cmd::state(bot),
        "aio.goals.set" => aio_cmd::set_goals(bot, p),
        "aio.start" => aio_cmd::start(host, session, bot),
        "aio.stop" => aio_cmd::stop(bot),
        "bot.stop" => {
            bot.aio.stop(bot);
            bot.stop_bot_because(crate::engine::run_record::RunOutcome::StoppedByOwner, "Stopped by a control client.");
            Ok(json!({"running": false}))
        }
        "session.relogin" => {
            // Taken before the switch is read, so turning AI Control off in between still ends it.
            let ticket = permit::ticket();
            let by = match session.role {
                Role::Agent if host.agents_off.load(Ordering::Acquire) => {
                    return Err(ControlError::new(ErrorCode::Refused, "AI Control was turned off"));
                }
                Role::Agent => IssuedBy::Agent(host.switch),
                Role::Script => IssuedBy::Owner,
            };
            let server = p.opt_str("server")?;
            let server =
                relogin_cmd::relog(bot, by, ticket, server.as_deref(), &|| run.load(Ordering::Acquire))?;
            Ok(json!({"logged_in": true, "server": server, "untrusted_paths": ["/server"]}))
        }
        "map.join" => {
            need_login(bot)?;
            let map = p.str("map")?;
            let private = p.bool_or("private", true)?;
            let current = bot.read_player(|s| s.map.clone());
            let target = actions::travel_target(
                &map,
                &p.opt_str("cell")?.unwrap_or_default(),
                &p.opt_str("pad")?.unwrap_or_default(),
                private.then(pseudo_room),
                &current,
            )
            .ok_or_else(|| ControlError::bad_request("`map` is empty"))?;
            with_ctx(bot, run, BotConfig::default(), |ctx| {
                if target.tercess_jump {
                    let _ = ctx
                        .flash
                        .call_bool("moveToCell", &[FlashArg::from("m22"), FlashArg::from("Left")]);
                    ctx.sleep(250);
                }
                commands::map::ensure_in_map_and_cell(ctx, &target.map, &target.cell, &target.pad);
            })?;
            let s = bot.player_snapshot();
            let base = target.map.split('-').next().unwrap_or(&target.map);
            Ok(json!({
                "arrived": s.map.eq_ignore_ascii_case(base),
                "map": s.map, "room": bot.state.room_number(), "cell": s.cell, "pad": s.pad,
                "untrusted_paths": ["/map", "/cell", "/pad"],
            }))
        }
        "map.jump" => {
            need_login(bot)?;
            let cell = p.str("cell")?;
            let pad = p.opt_str("pad")?.unwrap_or_else(|| "Spawn".into());
            // Off unless asked (the merged default), so a .gbot-style jump is unchanged.
            let auto_correct = p.bool_or("auto_correct", false)?;
            if bot.flash().is_none() {
                return Err(ControlError::new(ErrorCode::NoGame, "the game is not loaded in this tab"));
            }
            let opts = crate::engine::movement::JumpOpts {
                auto_correct,
                report_pad: true,
                ..Default::default()
            };
            let r = crate::engine::movement::jump_while(bot, &cell, &pad, &opts, &|| run.load(Ordering::Acquire));
            Ok(json!({
                "arrived": r.arrived(), "cell": r.cell, "pad": r.pad,
                "corrected": r.corrected, "pad_exists": r.pad_exists
            }))
        }
        "map.walk" => {
            need_login(bot)?;
            let (x, y) = (p.i32("x")?, p.i32("y")?);
            run_one(bot, run, BotConfig::default(), BotCommand::Walk { x, y })?;
            Ok(json!({"x": x, "y": y}))
        }
        "combat.attack" => {
            need_login(bot)?;
            let monster = p.str("monster")?;
            run_one(bot, run, BotConfig::default(), BotCommand::Attack { monster })?;
            Ok(json!({"target": bot.read_player(|s| s.target_name.clone()), "untrusted_paths": ["/target"]}))
        }
        "combat.kill" | "combat.hunt" => {
            need_login(bot)?;
            let hunt = call.spec.id == "combat.hunt";
            let monster = p.str("monster")?;
            let item = p.opt_str("item")?;
            let qty = p.opt_i64("qty")?.unwrap_or(1).max(1);
            let temp = p.bool_or("temp", false)?;
            let cmd = match &item {
                Some(item) => BotCommand::KillFor { monster: monster.clone(), item_name: item.clone(), quantity: qty.to_string(), is_temp: temp, hunt, quest_id: 0 },
                None => BotCommand::Kill { monster: monster.clone(), hunt },
            };
            let keep = item.as_deref().filter(|_| !temp);
            let held = || item.as_deref().is_some_and(|item| i64::from(bot.state.item_qty(0, item, temp)) >= qty);
            // Already holding the item: the command does not fight, so nothing to wait for.
            let why = if held() {
                run_one(bot, run, fight_config(bot, keep), cmd)?;
                None
            } else {
                fight(bot, run, call.timeout, fight_config(bot, keep), cmd, &monster, hunt)?
            };
            let (done, mut answer) = match &item {
                Some(item) => {
                    let have = bot.state.item_qty(0, item, temp);
                    (i64::from(have) >= qty, json!({"item": item, "item_qty": have}))
                }
                None => (why.is_none(), json!({})),
            };
            answer["done"] = json!(done);
            if !done {
                answer["reason"] = json!(why.unwrap_or("the fight ended before the item was collected"));
            }
            Ok(answer)
        }
        "combat.skill" => {
            need_login(bot)?;
            let index = p.i32("index")?;
            if !(0..=5).contains(&index) {
                return Err(ControlError::bad_request("`index` must be 0 to 5"));
            }
            let cmd = BotCommand::UseSkill {
                monster: "*".into(),
                index: index.to_string(),
                wait: p.bool_or("wait", false)?,
                force: p.bool_or("force", false)?,
            };
            run_one(bot, run, BotConfig::default(), cmd)?;
            Ok(json!({"index": index}))
        }
        "combat.rest" => {
            need_login(bot)?;
            let full = p.bool_or("full", false)?;
            run_one(bot, run, BotConfig::default(), BotCommand::Rest { full })?;
            let s = bot.player_snapshot();
            Ok(json!({"hp": s.hp, "max_hp": s.max_hp, "mp": s.mp, "max_mp": s.max_mp}))
        }
        "combat.cancel_target" => {
            need_login(bot)?;
            run_one(bot, run, BotConfig::default(), BotCommand::CancelTarget)?;
            Ok(json!({}))
        }
        "quest.load" => {
            need_login(bot)?;
            let ids = p
                .opt_i64_list("ids")?
                .ok_or_else(|| ControlError::bad_request("missing `ids`"))?;
            if ids.is_empty() || ids.len() > 30 {
                return Err(ControlError::bad_request("`ids` must hold 1 to 30 quest IDs"));
            }
            let ids: Vec<i32> = ids
                .into_iter()
                .map(|i| i32::try_from(i).map_err(|_| ControlError::bad_request("quest ID out of range")))
                .collect::<Result<_, _>>()?;
            // Skua also loads registered quests one at a time across successive calls.
            actions::load_quest_requests(bot, &ids, Some(run), session.role == Role::Script);
            // loadQuest acknowledges opening the window even if the server drops the request.
            let flash = bot.flash();
            let (loaded, missing): (Vec<_>, Vec<_>) = ids.iter().copied().partition(|&id| {
                run.load(Ordering::Acquire)
                    && flash.as_ref().is_some_and(|f| {
                        f.call_bool("isQuestLoaded", &[FlashArg::from(id)])
                            .unwrap_or(false)
                    })
            });
            Ok(json!({"ids": ids, "loaded": loaded, "missing": missing}))
        }
        "quest.accept" => {
            need_login(bot)?;
            let id = p.i32("id")?;
            run_one(bot, run, BotConfig::default(), BotCommand::AcceptQuest { quest_id: id })?;
            // The server's answer arrives a moment after the game takes the request.
            let start = Instant::now();
            let accepted = loop {
                let accepted = bot.state.quests.read().get(&id).is_some_and(|q| q.accepted);
                if accepted || !run.load(Ordering::Acquire) || start.elapsed() >= ACCEPT_ANSWER {
                    break accepted;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            Ok(json!({"id": id, "accepted": accepted}))
        }
        "quest.complete" => {
            need_login(bot)?;
            let id = p.i32("id")?;
            let item_id = p.opt_i32("item_id")?.unwrap_or(0);
            let qty = p.opt_i32("qty")?.unwrap_or(1).max(1);
            let special = p.bool_or("special", false)?;
            if special {
                let flash = bot
                    .flash()
                    .ok_or_else(|| ControlError::new(ErrorCode::NoGame, "the game is not loaded in this tab"))?;
                actions::complete_quest_special(bot, &flash, run, id, item_id, qty);
            } else {
                run_one(
                    bot,
                    run,
                    BotConfig::default(),
                    BotCommand::CompleteQuest { quest_id: id, item_id, qty },
                )?;
            }
            let still = bot.state.quests.read().get(&id).is_some_and(|q| q.accepted);
            Ok(json!({"id": id, "special": special, "still_accepted": still}))
        }
        "drops.filter.get" => Ok(drop_filter_json(bot)),
        "drops.filter.set" => {
            let filter = if p.bool_or("clear", false)? {
                None
            } else {
                Some(DropFilter {
                    keep: p.opt_str_list("keep")?.unwrap_or_default(),
                    reject: p.opt_str_list("reject")?.unwrap_or_default(),
                    reject_others: p.bool_or("reject_others", false)?,
                })
            };
            // Refused here, before anything changes, with the reason.
            if let Some(f) = &filter {
                f.compile().map_err(|why| ControlError::new(ErrorCode::Refused, why))?;
            }
            crate::drop_filter::save(&host.drop_filter_path(), filter.as_ref())
                .map_err(|e| ControlError::new(ErrorCode::Internal, e))?;
            bot.set_drop_filter(filter.as_ref()).map_err(|why| ControlError::new(ErrorCode::Refused, why))?;
            for (_, t) in host.registry.all() {
                t.set_drop_filter(filter.as_ref()).map_err(|why| ControlError::new(ErrorCode::Refused, why))?;
            }
            bot.logs.push_debug(format!(
                "[Control] Drop filter {} by {}",
                if filter.is_some() { "set" } else { "cleared" },
                session.client
            ));
            Ok(drop_filter_json(bot))
        }
        "drops.script_filter" => {
            // A script's own session proves its run is on by its permit.
            let running = bot.runner.is_running()
                || session.permit.as_ref().is_some_and(|permit| !permit.is_over())
                || script_library::skua::cs_running(bot);
            let filter = if p.bool_or("clear", false)? {
                None
            } else if !running {
                // Its end is what takes the list away, so without a script it would never go.
                return Err(ControlError::new(
                    ErrorCode::Refused,
                    "no script is running on this tab, and this list lasts only while one runs",
                ));
            } else {
                Some(DropFilter {
                    keep: p.opt_str_list("keep")?.unwrap_or_default(),
                    reject: p.opt_str_list("reject")?.unwrap_or_default(),
                    reject_others: p.bool_or("reject_others", false)?,
                })
            };
            keep_script_drops(bot, session.permit.as_deref(), filter.as_ref())?;
            Ok(match session.role {
                Role::Script => script_drops_json(bot),
                Role::Agent => drop_filter_json(bot),
            })
        }
        "drops.pickup" => {
            need_login(bot)?;
            let found = find_drop(bot, p)?;
            let room = bot.state.room_id();
            let mut taken = Vec::new();
            for d in found {
                bot.capture
                    .send_to_server(&format!("%xt%zm%getDrop%{room}%{}%", d.id))
                    .map_err(|e| ControlError::new(ErrorCode::GameError, e))?;
                taken.push(json!({"id": d.id, "name": d.name}));
            }
            Ok(json!({"taken": taken, "untrusted_paths": ["/taken/*/name"]}))
        }
        "drops.reject" => {
            need_login(bot)?;
            let found = find_drop(bot, p)?;
            let flash = bot
                .flash()
                .ok_or_else(|| ControlError::new(ErrorCode::NoGame, "the game is not loaded"))?;
            let mut rejected = Vec::new();
            for d in found {
                if !run.load(Ordering::Acquire) {
                    break;
                }
                bot.state.remove_drop(d.id);
                let _ = flash.call_bool("rejectDrop", &[FlashArg::from(d.name.as_str()), FlashArg::from(d.id.to_string())]);
                rejected.push(json!({"id": d.id, "name": d.name}));
            }
            Ok(json!({"rejected": rejected, "untrusted_paths": ["/rejected/*/name"]}))
        }
        "shop.load" => {
            need_login(bot)?;
            let id = p.i32("id")?;
            guard::check_flash_call("loadShop", &[FlashArg::from(id)]).map_err(|why| {
                guard::report_refusal(&bot.logs, &why);
                ControlError::new(ErrorCode::Blocked, why)
            })?;
            run_one(bot, run, BotConfig::default(), BotCommand::LoadShop { shop_id: id })?;
            let loaded = bot
                .flash()
                .and_then(|f| f.call_bool("isShopLoaded", &[FlashArg::from(id)]).ok())
                .unwrap_or(false);
            Ok(json!({"id": id, "loaded": loaded}))
        }
        "shop.buy" => {
            need_login(bot)?;
            let qty = p.opt_i32("qty")?.unwrap_or(1).max(1);
            let shop_id = p.opt_i32("shop_id")?.unwrap_or(0);
            if shop_id > 0 {
                guard::check_flash_call("loadShop", &[FlashArg::from(shop_id)]).map_err(|why| {
                    guard::report_refusal(&bot.logs, &why);
                    ControlError::new(ErrorCode::Blocked, why)
                })?;
            }
            // The exact listing, when named: same plain whole-number rule as the shop guard.
            let item_id = p.get("item_id").map(|v| positive_number(v, "item_id")).transpose()?;
            let shop_item_id = p.get("shop_item_id").map(|v| positive_number(v, "shop_item_id")).transpose()?;
            if shop_item_id.is_some() && item_id.is_none() {
                return Err(ControlError::bad_request("`shop_item_id` needs `item_id`"));
            }
            let item = p.opt_str("item")?.unwrap_or_default();
            let item = if item.trim().is_empty() {
                if let Some(id) = item_id {
                    crate::engine::world::shop_item(&bot.state, "", Some(id), shop_item_id)
                        .map(|listing| listing.name)
                        .unwrap_or_default()
                } else {
                    return Err(ControlError::bad_request("item or item_id is required"));
                }
            } else {
                item
            };
            if let Some(id) = item_id {
                let args = [FlashArg::from(qty), FlashArg::from(id), FlashArg::from(shop_item_id.unwrap_or(0))];
                guard::check_flash_call("buyItemQtyById", &args).map_err(|why| {
                    guard::report_refusal(&bot.logs, &why);
                    ControlError::new(ErrorCode::Blocked, why)
                })?;
            }
            if let Some(why) = crate::engine::world::buy_blocker(&bot.state, shop_id, &item, item_id, shop_item_id, qty) {
                return Err(ControlError::new(ErrorCode::Refused, format!("not bought: {why}")));
            }
            let before = bot.state.item_qty(item_id.unwrap_or(0), &item, false);
            let cmd = BotCommand::Buy {
                shop_id,
                item_name: item.clone(),
                qty,
                by_id: item_id.is_some(),
                item_id: item_id.unwrap_or(0),
                shop_item_id: shop_item_id.unwrap_or(0),
            };
            run_one(bot, run, BotConfig::default(), cmd)?;
            Ok(json!({"item": item, "qty_before": before, "qty_after": bot.state.item_qty(item_id.unwrap_or(0), &item, false)}))
        }
        "shop.sell" => {
            need_login(bot)?;
            let item = p.str("item")?;
            // Params::get treats null as absent. Only a genuinely omitted qty
            // may reach the legacy whole-stack command.
            if let Some(value) = call.params.get("qty") {
                let qty = positive_number(value, "qty")?;
                with_ctx(bot, run, BotConfig::default(), |ctx| sell_exact(ctx, &item, qty))??;
                return Ok(json!({"item": item, "qty": qty, "qty_after": bot.state.item_qty(0, &item, false)}));
            }
            run_one(bot, run, BotConfig::default(), BotCommand::Sell { item_name: item.clone() })?;
            Ok(json!({"item": item, "qty_after": bot.state.item_qty(0, &item, false)}))
        }
        "bank.deposit" | "bank.withdraw" => {
            need_login(bot)?;
            let items = p
                .opt_str_list("items")?
                .ok_or_else(|| ControlError::bad_request("missing `items`"))?;
            if items.is_empty() || items.len() > 50 {
                return Err(ControlError::bad_request("`items` must hold 1 to 50 names"));
            }
            if call.spec.id == "bank.deposit" {
                actions::bank_items(bot, &items, run);
            } else {
                commands::item::unbank_items(bot, &items, Some(run));
            }
            Ok(json!({"items": items}))
        }
        "packet.send" => {
            need_login(bot)?;
            let packet = p.str("packet")?;
            if is_chat_packet(&packet) {
                return Err(ControlError::new(
                    ErrorCode::Forbidden,
                    "chat messages are not sent through the control server",
                ));
            }
            if session.role == Role::Agent && is_provoke_packet(&packet) {
                return Err(ControlError::new(
                    ErrorCode::Forbidden,
                    "an agent may not send `aggroMon`: provoking monsters is the owner's choice, also with risky actions allowed",
                ));
            }
            // One message per call: no NUL, line break or other control character inside.
            if packet.trim_end_matches(['\0', '\n', '\r']).chars().any(char::is_control) {
                return Err(ControlError::bad_request(
                    "`packet` must be one message with no control characters (send several messages as several calls)",
                ));
            }
            let to = p.opt_str("to")?.unwrap_or_else(|| "server".into());
            let sent = match to.as_str() {
                "server" => {
                    // One gap with `.gbot` steps on this tab; Stop or a timeout sends nothing.
                    if !bot.pace.wait_turn(&packet, run) || !run.load(Ordering::Acquire) {
                        bot.logs.push_script("A packet was not sent: the call ended while it waited its turn.");
                        return Err(ControlError::new(ErrorCode::Cancelled, "not sent: the call ended while it waited"));
                    }
                    bot.capture.send_to_server_and_refresh(&packet)
                }
                "client" => bot.capture.send_to_client(&packet),
                other => return Err(ControlError::bad_request(format!("`to` must be server or client, not `{other}`"))),
            };
            sent.map_err(|e| {
                let code = if e.starts_with(guard::BLOCKED_PREFIX) { ErrorCode::Blocked } else { ErrorCode::GameError };
                ControlError::new(code, e)
            })?;
            bot.logs.push_debug(format!("[Control] {} sent a game message to the {to}", session.client));
            Ok(json!({"sent": true}))
        }
        "player.cooldowns" => {
            let out = game_flash(bot)?.call_str("getCooldowns", &[])?;
            let v: Value = serde_json::from_str(&out)
                .map_err(|e| ControlError::new(ErrorCode::GameError, format!("unreadable cooldowns: {e}")))?;
            Ok(json!({
                "gcd_ms": v.get("gcdMs").cloned().unwrap_or(json!(0)),
                "skills_ms": v.get("skills").cloned().unwrap_or(json!([])),
                "locks_ms": v.get("locks").cloned().unwrap_or(json!({})),
            }))
        }
        "quest.values" => {
            let ids = p.opt_i64_list("ids")?.unwrap_or_default();
            if ids.is_empty() || ids.len() > 50 || ids.iter().any(|id| !(1..=i64::from(i32::MAX)).contains(id)) {
                return Err(ControlError::bad_request("`ids` must hold 1 to 50 quest IDs above 0"));
            }
            let csv = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            let out = game_flash(bot)?.call_str("getQuestValues", &[FlashArg::String(csv)])?;
            let v: Value = serde_json::from_str(&out)
                .map_err(|e| ControlError::new(ErrorCode::GameError, format!("unreadable quest values: {e}")))?;
            Ok(json!({"quests": v}))
        }
        "player.afk_clear" => {
            need_login(bot)?;
            send_fixed(bot, session, &script_cmds::afk_clear(), true)
        }
        "map.house" => {
            need_login(bot)?;
            let name = bot.read_player(|s| s.username.clone());
            send_fixed(bot, session, &script_cmds::own_house(&name)?, true)
        }
        "player.pref" => {
            need_login(bot)?;
            let value = p.opt_bool("value")?.ok_or_else(|| ControlError::bad_request("missing `value`"))?;
            let packet = script_cmds::uopref(&p.str("key")?, value)?;
            send_fixed(bot, session, &packet, true)
        }
        "mail.list" => {
            need_login(bot)?;
            let packet = script_cmds::mail_list(player_uid(bot), p.opt_i64("cursor")?.unwrap_or(0))?;
            send_fixed(bot, session, &packet, true)
        }
        "mail.claim" => {
            need_login(bot)?;
            let packet = script_cmds::mail_claim(player_uid(bot), p.i64("id")?)?;
            send_fixed(bot, session, &packet, true)
        }
        "quest.update_client" => {
            let packet = script_cmds::update_quest_client(p.i64("slot")?, p.i64("value")?)?;
            send_fixed(bot, session, &packet, false)
        }
        "chat.local" => {
            let from = p.opt_str("from")?.unwrap_or_else(|| "BeastQuest".into());
            let packet = script_cmds::local_chat(&p.str("channel")?, &p.str("text")?, &from)?;
            send_fixed(bot, session, &packet, false)
        }
        "ui.message_box" => {
            // Only a helper the app launched may ask the owner; never an agent.
            if session.role != Role::Script {
                return Err(ControlError::new(ErrorCode::Forbidden, "only a script helper may show a message box"));
            }
            let text = super::prompt::clean_text(&p.str("text")?)?;
            let labels = p.opt_str_list("labels")?;
            if labels.is_some() && p.get("buttons").is_some() {
                return Err(ControlError::bad_request("give `buttons` or `labels`, not both"));
            }
            let timeout = question_timeout(p)?;
            if let Some(labels) = labels {
                let labels = super::prompt::clean_labels(&labels)?;
                let line = question_line("[Script message]", &text);
                let a = super::prompt::ask_labels_then(bot, text, labels.clone(), timeout, run, || {
                    host.log_question(session.id, bot, line)
                })?;
                let clicked = a.index.and_then(|i| labels.get(i));
                return Ok(json!({"button": clicked, "index": a.index, "timed_out": a.timed_out}));
            }
            let buttons = match p.opt_str("buttons")? {
                None => super::prompt::Buttons::Ok,
                Some(b) => super::prompt::Buttons::parse(&b).ok_or_else(|| {
                    ControlError::bad_request("`buttons` must be ok, ok_cancel, yes_no or yes_no_cancel")
                })?,
            };
            let line = question_line("[Script message]", &text);
            let a = super::prompt::ask_then(bot, text, buttons, timeout, run, || host.log_question(session.id, bot, line))?;
            Ok(json!({"button": a.button.as_str(), "timed_out": a.timed_out}))
        }
        "ui.input" => {
            // Same rule as the message box: only a helper the app launched may ask the owner.
            if session.role != Role::Script {
                return Err(ControlError::new(ErrorCode::Forbidden, "only a script helper may ask for text"));
            }
            let text = super::prompt::clean_text(&p.str("text")?)?;
            let numeric = p.bool_or("numeric", false)?;
            let default = super::prompt::clean_default(p.opt_str("default")?.as_deref(), numeric)?;
            let timeout = question_timeout(p)?;
            // The question goes to the log with addresses hidden; the typed answer never does.
            let line = question_line("[Script question]", &text);
            let spec = super::prompt::InputSpec { numeric, default };
            let a = super::prompt::ask_input_then(bot, text, spec, timeout, run, || {
                host.log_question(session.id, bot, line)
            })?;
            Ok(json!({"text": a.text, "timed_out": a.timed_out}))
        }
        "options.lite" => {
            let mut writes: Vec<(String, bool)> = Vec::new();
            if let Some(flags) = p.get("flags") {
                let Value::Object(flags) = flags else {
                    return Err(ControlError::bad_request("`flags` must be an object of name to true or false"));
                };
                for (name, value) in flags {
                    let path = script_cmds::lite_path(name).ok_or_else(|| {
                        ControlError::bad_request(format!("`{name}` is not a Lite setting BeastQuest offers"))
                    })?;
                    let Value::Bool(on) = value else {
                        return Err(ControlError::bad_request(format!("`{name}` must be true or false")));
                    };
                    writes.push((path, *on));
                }
            }
            let hide = p.opt_bool("hide_monsters")?;
            if writes.is_empty() && hide.is_none() {
                return Err(ControlError::bad_request("give `flags`, `hide_monsters` or both"));
            }
            let flash = game_flash(bot)?;
            for (path, on) in &writes {
                if path.ends_with(".bHidePlayers") {
                    // An option of BeastQuest's own: written past it, the change would be taken
                    // for the owner's and would outlive the script.
                    write_options(bot, session, &[(OptionField::HidePlayers, i32::from(*on))]);
                    continue;
                }
                flash.call_str("setGameObject", &[FlashArg::String(path.clone()), FlashArg::Bool(*on)])?;
            }
            let mut hidden = Value::Null;
            if let Some(hide) = hide {
                // The red X on the monster icon shows while monsters are hidden; the game
                // function only toggles, so it is called only when the state differs.
                let shown_x = flash.call_str("getGameObject", &[FlashArg::String("ui.monsterIcon.redX.visible".into())])?;
                if (shown_x.trim() == "true") != hide {
                    flash.call_str("callGameFunction", &[FlashArg::String("world.toggleMonsters".into())])?;
                }
                hidden = json!(hide);
            }
            Ok(json!({"set": writes.len(), "hide_monsters": hidden}))
        }
        "flash.call" => {
            let name = p.str("fn")?;
            let cap = flash_allow::required_cap(&name).ok_or_else(|| {
                ControlError::new(ErrorCode::Unsupported, format!("`{name}` is not offered to clients"))
            })?;
            if !host.effective_caps(session).has(cap) {
                return Err(ControlError::new(
                    ErrorCode::Forbidden,
                    format!("`{name}` needs the `{cap}` capability"),
                ));
            }
            // An agent does not hold `script` today, so it never gets here; if that changes,
            // the direct call stays the owner's as the option does (`refuse_agent_provoke`).
            if session.role == Role::Agent && name == "aggroMonsters" {
                return Err(ControlError::new(
                    ErrorCode::Forbidden,
                    "an agent may not call `aggroMonsters`: provoking monsters is the owner's choice",
                ));
            }
            let args = flash_allow::to_flash_args(p.get("args"))?;
            // The same checks a Lua plugin's game calls pass (`flash_allow`, one allowlist).
            flash_allow::check_args(&name, &args)?;
            // The account email is never read, under any role (owner's rule 20261220).
            if flash_allow::is_email_read(&name, &args) {
                return Ok(Value::String(String::new()));
            }
            let flash = bot
                .flash()
                .ok_or_else(|| ControlError::new(ErrorCode::NoGame, "the game is not loaded in this tab"))?;
            // A parent object (`world.myAvatar.objData`) would carry the email: emptied there.
            match super::guard::option_set_by(&name, &args) {
                // Sent to the game only when BeastQuest's own value changes, so that has to know
                // of a direct call too, or the owner's setting does not come back afterwards.
                Some(set) if GAME_KEEPS.contains(&set.0) => write_options(bot, session, &[set]),
                _ => super::guard::note_option_call(&bot.options, &name, &args),
            }
            Ok(Value::String(flash_allow::call_scrubbed(&flash, &name, &args)?))
        }
        other => Err(ControlError::new(ErrorCode::Internal, format!("no engine handler for {other}"))),
    }
}

/// Options the game keeps by itself once they are set.
const GAME_KEEPS: [OptionField; 3] =
    [OptionField::HidePlayers, OptionField::LagKiller, OptionField::DisableAnimations];

/// Changes the tab's own options for a client. A C# script's changes last as long as its run and
/// are never written into the .gbot that happens to be loaded in the tab.
fn write_options(bot: &Bot, session: &Session, values: &[(OptionField, i32)]) {
    let change = |own: &mut BotOptions| {
        for (field, value) in values {
            field.write(own, *value);
        }
    };
    if session.role == Role::Script {
        bot.options.update(change);
    } else {
        bot.change_options(change);
    }
}

/// Puts a script's drop list on the tab. A run's end takes its list away, and that end can fall
/// between the check above and this change, so the run is asked about again afterwards.
pub(super) fn keep_script_drops(
    bot: &Arc<Bot>,
    permit: Option<&Permit>,
    filter: Option<&DropFilter>,
) -> Result<(), ControlError> {
    crate::drop_filter::set_script_drops(bot, filter).map_err(|why| ControlError::new(ErrorCode::Refused, why))?;
    if filter.is_some() && permit.is_some_and(Permit::is_over) {
        let _ = bot.drop_governor.set_script_filter(None);
        return Err(ControlError::new(ErrorCode::Cancelled, "the script has ended"));
    }
    Ok(())
}

/// `wait.for`: every given condition must hold. Reads only `GameState`.
/// The longest `quest.accept` waits for the server to confirm.
const ACCEPT_ANSWER: Duration = Duration::from_secs(2);

fn wait_for(bot: &Bot, p: &Params<'_>, run: &AtomicBool) -> Result<Value, ControlError> {
    let until = p.get("until").ok_or_else(|| ControlError::bad_request("missing `until`"))?;
    let up = Params::new(until)?;
    up.only(&[
        "map", "cell", "logged_in", "alive", "in_combat", "item", "temp_item", "bank_item", "qty", "drop",
        "monster", "no_monster",
    ])?;
    let map = up.opt_str("map")?;
    let cell = up.opt_str("cell")?;
    let logged_in = up.opt_bool("logged_in")?;
    let alive = up.opt_bool("alive")?;
    let in_combat = up.opt_bool("in_combat")?;
    let item = up.opt_str("item")?;
    let temp_item = up.opt_str("temp_item")?;
    let bank_item = up.opt_str("bank_item")?;
    let qty = up.opt_i64("qty")?.unwrap_or(1).max(1);
    let drop = up.opt_str("drop")?;
    let monster = up.opt_str("monster")?;
    let no_monster = up.opt_str("no_monster")?;
    let st = &bot.state;
    let has_qty = |list: &[crate::state::SimpleItem], name: &str| {
        list.iter()
            .find(|i| i.name.eq_ignore_ascii_case(name.trim()))
            .is_some_and(|i| i64::from(i.qty) >= qty)
    };
    let monster_alive = |name: &str| {
        let cell = bot.read_player(|s| s.cell.clone());
        st.monsters
            .read()
            .iter()
            .any(|m| m.hp > 0 && m.name.eq_ignore_ascii_case(name.trim()) && m.cell.eq_ignore_ascii_case(&cell))
    };
    let met = || {
        let s = st.player.read();
        map.as_deref().is_none_or(|m| s.map.eq_ignore_ascii_case(m.split('-').next().unwrap_or(m)))
            && cell.as_deref().is_none_or(|c| s.cell.eq_ignore_ascii_case(c))
            && logged_in.is_none_or(|v| s.logged_in == v)
            && alive.is_none_or(|v| (s.alive && s.hp > 0) == v)
            && in_combat.is_none_or(|v| (s.state == 2) == v)
    };
    let items_met = || {
        item.as_deref().is_none_or(|n| has_qty(&st.inventory.read(), n))
            && temp_item.as_deref().is_none_or(|n| has_qty(&st.temp_inventory.read(), n))
            && bank_item.as_deref().is_none_or(|n| has_qty(&st.bank.read(), n))
            && drop
                .as_deref()
                .is_none_or(|n| st.drops.read().values().any(|d| d.name.eq_ignore_ascii_case(n.trim())))
            && monster.as_deref().is_none_or(monster_alive)
            && no_monster.as_deref().is_none_or(|n| !monster_alive(n))
    };
    let start = Instant::now();
    while run.load(Ordering::Acquire) {
        if met() && items_met() {
            return Ok(json!({"met": true, "waited_ms": start.elapsed().as_millis() as u64}));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(ControlError::new(ErrorCode::Cancelled, "ended before the condition held"))
}

/// The catalogue entry for `op`, or `unknown_command`.
pub fn lookup(op: &str) -> Result<&'static CommandSpec, ControlError> {
    catalogue::find(op).ok_or_else(|| ControlError::new(ErrorCode::UnknownCommand, format!("no command `{op}`")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_only_the_item_index_refreshes_search() {
        let root = std::env::temp_dir().join(format!("item-cache-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("index.json"), r#"{"version":1,"entries":[]}"#).unwrap();
        let host = ControlHost::new(Arc::new(TabRegistry::default()), root.clone(), root.join("state.json"));
        let items = root.join(script_library::item_index::ITEM_INDEX_FILE);
        std::fs::write(&items, b"invalid").unwrap();
        let first = host.library().unwrap();
        assert!(Arc::ptr_eq(&first, &host.library().unwrap()));
        std::fs::write(&items, b"changed index").unwrap();
        let refreshed = host.library().unwrap();
        assert!(!Arc::ptr_eq(&first, &refreshed));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn chat_messages_are_recognized() {
        assert!(is_chat_packet("%xt%zm%message%1%hello%zone%"));
        assert!(is_chat_packet("%xt%zm%Whisper%1%hi%bob%"));
        assert!(!is_chat_packet("%xt%zm%moveToCell%1%Enter%Spawn%"));
    }
}
