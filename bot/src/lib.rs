//! BeastQuest core bot engine (no Ruffle or UI dependencies).

pub mod aio;
pub mod alerts;
pub mod clock;
pub mod commands;
pub mod control;
pub mod engine;
pub mod game;
pub mod guide;
pub mod home_path;
pub mod keys;
pub mod log;
pub mod lookup;
pub mod maker;
pub mod network;
#[cfg(not(target_os = "android"))]
pub mod openh264;
pub mod plugins;
pub mod privacy;
pub mod report;
pub mod script_library;
pub mod updater;

// Convenience re-exports for clean crate-root imports
pub use engine::{auto_attack, drop_filter, gbot, maid, options, progress, runner, smart_combat};
pub use game::{bank, flash, grabber, host, state};
pub use network::{capture, handlers, spammer, tamper};

use crate::auto_attack::AutoAttack;
use crate::capture::CaptureProxy;
use crate::commands::quest::QuestCoordinator;
use crate::flash::Flash;
use crate::gbot::BotConfig;
use crate::handlers::{AntiCounterHandler, AntiModHandler, MaidPacketRouter, SpecialHandlerManager, StaffAlert};
use crate::host::{FlashArg, FlashHost};
use crate::log::LogBuffer;
use crate::maid::MaidEngine;
use crate::options::{BotOptions, OptionsStore};
use crate::plugins::PluginManager;
use crate::runner::BotRunner;
use crate::spammer::PacketSpammer;
use crate::state::{GameState, PlayerSnapshot, StatePacketInterceptor};
use crate::tamper::TamperEngine;
use parking_lot::{Mutex, RwLock};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Embedded host SWF compiled from `host/as3/` via `cargo run -p grimlite_host`.
pub const HOST_SWF: &[u8] = include_bytes!("../assets/grimlite.swf");

/// Shared handle to a single BeastQuest bot instance.
pub struct Bot {
    host: RwLock<Option<Arc<dyn FlashHost>>>,
    pub capture: Arc<CaptureProxy>,
    pub logs: Arc<LogBuffer>,
    pub state: Arc<GameState>,
    pub options: Arc<OptionsStore>,
    pub tamper: Arc<TamperEngine>,
    pub spammer: Arc<PacketSpammer>,
    pub runner: Arc<BotRunner>,
    pub quest_coordinator: Arc<QuestCoordinator>,
    pub auto_attack: Arc<AutoAttack>,
    pub maid: Arc<MaidEngine>,
    pub plugins: Arc<PluginManager>,
    /// Events for control clients (`control::events`).
    pub events: Arc<crate::control::events::EventHub>,
    /// Named phases and plain-words failures for the running script (`engine::progress`).
    pub progress: Arc<crate::progress::ProgressTracker>,
    /// Keep and reject rules for drops, acted on one at a time (`engine::drop_filter`).
    pub drop_governor: Arc<crate::drop_filter::DropGovernor>,
    /// The gap after a raw packet, shared by `.gbot` steps and script helpers (`engine::pace`).
    pub pace: crate::engine::pace::Pace,
    /// Where the owner's script approvals live (`script_library::state`); `None` means the
    /// default file.
    scripts_state_path: RwLock<Option<std::path::PathBuf>>,
    /// A script the owner tried to start from this app's own buttons that still needs approval,
    /// for the Scripts window to show its preview.
    review_request: Mutex<Option<ReviewRequest>>,
    pub anti_counter: Arc<AntiCounterHandler>,
    pub anti_mod: Arc<AntiModHandler>,
    pub special_handler: Arc<SpecialHandlerManager>,
    pub smart_combat: Mutex<smart_combat::SmartCombatState>,
    pub smart_combat_store: Arc<smart_combat::SmartCombatStore>,
    game_loaded: AtomicBool,
    auto_login_active: AtomicBool,
    /// Logging in again: the count every run shares, and the stop after a ban.
    pub relogin: crate::engine::relogin::Relogin,
    /// The owner's options while a script has its own in force.
    pub script_options: Arc<crate::engine::script_options::ScriptOptions>,
    /// The game still has to be told the owner's Hide Players after a crash (it keeps that
    /// setting itself, so it has the script's).
    hide_players_owed: AtomicBool,
    worker_started: AtomicBool,
    /// Set by `shutdown`: the tab is closed and the background worker ends.
    shut_down: AtomicBool,
    inv_syncing: AtomicBool,
    hide_players_from_game: AtomicBool,
    /// Jumps in this tab: newest wins, one in flight, paced (`engine::movement`).
    pub movement: crate::engine::movement::Movement,
    /// AIO Beast: plays the plan on this tab.
    pub aio: aio::run::AioRunner,
    /// Single persistent worker executing fire-and-forget Flash actions in order.
    action_tx: Sender<(&'static str, Vec<FlashArg>)>,
}

impl Bot {
    pub fn new() -> Arc<Self> {
        let capture = Arc::new(CaptureProxy::default());
        let logs = Arc::new(LogBuffer::default());
        let state = Arc::new(GameState::default());
        let tamper = Arc::new(TamperEngine::default());
        let anti_counter = Arc::new(AntiCounterHandler::new(logs.clone()));
        let anti_mod = Arc::new(AntiModHandler::new(logs.clone()));
        let special_handler = Arc::new(SpecialHandlerManager::new(logs.clone()));
        let maid_router = Arc::new(MaidPacketRouter::default());
        let plugins = Arc::new(PluginManager::default());
        let events = Arc::new(crate::control::events::EventHub::default());
        let drop_governor = Arc::new(crate::drop_filter::DropGovernor::default());
        let progress = Arc::new(crate::progress::ProgressTracker::default());

        capture.add_interceptor(Arc::new(StatePacketInterceptor::new(
            state.clone(),
            logs.clone(),
        )));
        crate::handlers::progress_signals::attach(&capture, progress.signals(), &state);
        capture.add_interceptor(anti_counter.clone());
        capture.add_interceptor(anti_mod.clone());
        capture.add_interceptor(special_handler.clone());
        capture.add_interceptor(maid_router.clone());
        capture.add_interceptor(plugins.clone());
        capture.add_interceptor(tamper.clone());
        capture.add_interceptor(Arc::new(crate::drop_filter::SlowDownWatcher::new(
            drop_governor.clone(),
        )));
        capture.add_interceptor(Arc::new(crate::control::events::EventInterceptor::new(
            events.clone(),
            state.clone(),
        )));
        capture.set_guard_log(logs.clone());
        capture.start();

        let (action_tx, action_rx) = mpsc::channel::<(&'static str, Vec<FlashArg>)>();

        let bot = Arc::new(Self {
            host: RwLock::new(None),
            capture,
            logs,
            state,
            options: Arc::new(OptionsStore::default()),
            tamper,
            spammer: Arc::new(PacketSpammer::default()),
            runner: Arc::new(BotRunner::default()),
            quest_coordinator: Arc::new(QuestCoordinator::default()),
            auto_attack: Arc::new(AutoAttack::default()),
            maid: Arc::new(MaidEngine::default()),
            plugins,
            events,
            progress,
            drop_governor,
            pace: Default::default(),
            scripts_state_path: RwLock::new(None),
            review_request: Mutex::new(None),
            anti_counter: anti_counter.clone(),
            anti_mod: anti_mod.clone(),
            special_handler: special_handler.clone(),
            smart_combat: Mutex::new(smart_combat::SmartCombatState::default()),
            smart_combat_store: Arc::new(smart_combat::SmartCombatStore::default()),
            game_loaded: AtomicBool::new(false),
            auto_login_active: AtomicBool::new(false),
            relogin: crate::engine::relogin::Relogin::default(),
            script_options: Arc::default(),
            hide_players_owed: AtomicBool::new(false),
            worker_started: AtomicBool::new(false),
            shut_down: AtomicBool::new(false),
            inv_syncing: AtomicBool::new(false),
            hide_players_from_game: AtomicBool::new(false),
            movement: crate::engine::movement::Movement::default(),
            aio: aio::run::AioRunner::default(),
            action_tx,
        });

        let weak_bot = Arc::downgrade(&bot);
        {
            let worker_bot: Weak<Bot> = weak_bot.clone();
            let _ = crate::clock::Builder::new()
                .name("grimlite-action".into())
                .spawn(move || {
                    while let Ok((name, args)) = crate::clock::recv(&action_rx) {
                        let Some(bot) = worker_bot.upgrade() else {
                            break;
                        };
                        if let Some(flash) = bot.flash()
                            && let Err(e) = flash.call_str(name, &args)
                        {
                            bot.logs.push_debug(format!("[Action {name}] {e}"));
                        }
                    }
                });
        }
        special_handler.attach_bot(weak_bot.clone());
        maid_router.attach_bot(weak_bot.clone());
        {
            let weak = weak_bot.clone();
            bot.capture.add_interceptor(Arc::new(crate::handlers::login_watch::LoginWatch(move |news| {
                if let Some(bot) = weak.upgrade() {
                    bot.on_login_news(news);
                }
            })));
        }
        {
            let weak_counter = weak_bot.clone();
            anti_counter.set_on_counter_active(Arc::new(move || {
                if let Some(b) = weak_counter.upgrade() {
                    let enabled = b.auto_attack.is_running()
                        || b.options.get().anti_counter
                        || (b.runner.is_running() && b.runner.config().anti_counter);
                    if enabled {
                        b.spawn_flash_action("cancelTarget", vec![]);
                    }
                }
            }));
        }
        {
            let weak_mod = weak_bot;
            anti_mod.set_on_staff_detected(Arc::new(move |username, access_level, color| {
                let Some(b) = weak_mod.upgrade() else {
                    return;
                };
                let bot_running = b.runner.is_running()
                    || b.auto_attack.is_running()
                    || b.maid.is_running();
                if !bot_running {
                    return;
                }
                let (is_self, map) = b.read_player(|snap| {
                    let self_match = !snap.username.trim().is_empty()
                        && snap.username.trim().eq_ignore_ascii_case(username);
                    (self_match, snap.map.clone())
                });
                if is_self {
                    return;
                }

                b.logs.push_debug(format!(
                    "[AntiMod] Game Staff detected ({username}, Access {access_level}/{color}) while botting — stopping bot, disabling auto-relogin & logging out!"
                ));
                b.runner.disable_auto_relogin();
                b.stop_bot_because(
                    crate::engine::run_record::RunOutcome::StoppedByRule,
                    "Game staff came into the map: the run stopped, auto relogin was turned off and the game was asked to log out.",
                );
                b.auto_attack.stop(b.clone());
                b.maid.stop(&b);
                b.plugins.unload_all();
                b.anti_mod.set_alert(StaffAlert {
                    username: username.to_string(),
                    access_level,
                    color,
                    map: map.clone(),
                    timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
                });
                // The alert says what the game answered, so the logout is asked off this
                // (packet) thread and the alert follows the answer.
                let username = username.to_string();
                let bot = b.clone();
                let asked = crate::clock::Builder::new().name("staff logout".into()).spawn(move || {
                    use crate::control::relogin_cmd::{LogoutAnswer, ask_logout};
                    let outcome = match bot.flash().map(|flash| ask_logout(&flash)) {
                        None => Some("could not log out: the game is not there".to_string()),
                        Some(LogoutAnswer::Taken) => None,
                        Some(LogoutAnswer::Refused(why)) => Some(format!("could not log out: {why}")),
                        Some(LogoutAnswer::Threw(why)) => Some(format!("the logout may have failed: {why}")),
                    };
                    let body = match &outcome {
                        None => format!("{username} (Access {access_level}) in {map}: bots stopped and logged out"),
                        Some(what) => {
                            bot.logs.push_debug(format!("[AntiMod] Bots stopped, but {what}. Log out by hand."));
                            format!("{username} (Access {access_level}) in {map}: bots stopped, but {what}. Log out by hand.")
                        }
                    };
                    bot.state.push_alert(crate::game::state::BotAlert {
                        kind: crate::game::state::BotAlertKind::StaffDetected,
                        title: "Game Staff Detected".to_string(),
                        body,
                    });
                });
                if let Err(err) = asked {
                    b.logs.push_debug(format!("[AntiMod] Could not ask the game to log out: {err}"));
                }
            }));
        }

        #[cfg(not(test))]
        bot.plugins.load_all_installed(bot.clone());

        bot
    }

    /// Queues a one-off Flash call on the persistent action worker so the UI thread never
    /// blocks and no OS thread is spawned per action.
    pub fn spawn_flash_action(self: &Arc<Self>, name: &'static str, args: Vec<FlashArg>) {
        if let Err(e) = self.action_tx.send((name, args)) {
            self.logs
                .push_debug(format!("[Action {name}] worker stopped: {e}"));
        }
    }

    /// What the game server said about the login.
    fn on_login_news(self: &Arc<Self>, news: crate::handlers::login_watch::LoginNews) {
        use crate::handlers::login_watch::LoginNews;
        match news {
            LoginNews::Entered => self.relogin.allow(),
            LoginNews::Refused(texts) => {
                self.relogin.note_refused();
                self.look_for_a_ban(&texts);
            }
            LoginNews::Unclear(texts) => self.look_for_a_ban(&texts),
            LoginNews::LogoutWarning(text) => {
                let mut why = "The game warned that it will log you out, so the run stopped.".to_string();
                if let Some(text) = text {
                    why.push_str(&format!(" It said: \"{}\"", crate::engine::relogin::plain(&text, &self.relogin.names(self))));
                }
                self.logs.push_debug(format!("[Bot] {why}"));
                if self.runner.is_running() || crate::script_library::skua::cs_running(self) {
                    self.logs.push_script(&why);
                    self.stop_bot_because(crate::engine::run_record::RunOutcome::StoppedByRule, &why);
                }
            }
        }
    }

    fn look_for_a_ban(&self, texts: &[String]) {
        let names = self.relogin.names(self);
        if let Some(words) = texts.iter().find_map(|t| crate::engine::relogin::ban_words(t, &names)) {
            self.account_refused(&words);
        }
    }

    /// The game said the account is banned or disabled: every run stops, auto relogin is off, and
    /// nothing logs in again until the owner does. `words` are the game's own, made plain.
    pub(crate) fn account_refused(&self, words: &str) {
        self.relogin.block(words);
        self.runner.disable_auto_relogin();
        let why = crate::engine::relogin::blocked_reason(words);
        self.logs.push_debug(format!("[AutoRelogin] {why}"));
        self.logs.push_script(format!("Stopped: {why}"));
        self.stop_bot_because(crate::engine::run_record::RunOutcome::StoppedByRule, &why);
    }

    /// Spawns a background auto-login sequence for this tab's Flash player:
    /// waits for `Game.swf` to load (if newly created), fills the login form, calls `login(user, pass)`,
    /// then waits for the server list and clicks `server_name`.
    pub fn spawn_auto_login(
        self: &Arc<Self>,
        username: String,
        password: String,
        server_name: String,
    ) {
        struct AutoLoginGuard(Arc<Bot>);
        impl Drop for AutoLoginGuard {
            fn drop(&mut self) {
                self.0.auto_login_active.store(false, Ordering::Release);
            }
        }

        // The owner asked for this login.
        self.relogin.allow();
        self.auto_login_active.store(true, Ordering::Release);
        let bot = Arc::clone(self);
        let _ = crate::clock::Builder::new()
            .name("grimlite-auto-login".into())
            .spawn(move || {
                let _guard = AutoLoginGuard(Arc::clone(&bot));
                let start = crate::clock::now();
                while !bot.is_game_loaded() {
                    if crate::clock::since(start) > Duration::from_secs(45) {
                        bot.logs
                            .push_debug("[MultiLaunch] Timeout waiting for Game.swf to load");
                        return;
                    }
                    crate::clock::sleep(Duration::from_millis(200));
                }
                crate::clock::sleep(Duration::from_millis(600));

                let Some(flash) = bot.flash() else {
                    return;
                };

                let _ = flash.call_str(
                    "setGameObject",
                    &[
                        FlashArg::from("mcLogin.ni.text"),
                        FlashArg::from(username.as_str()),
                    ],
                );
                let _ = flash.call_str(
                    "setGameObject",
                    &[
                        FlashArg::from("mcLogin.pi.text"),
                        FlashArg::from(password.as_str()),
                    ],
                );

                bot.logs
                    .push_debug("[MultiLaunch] Logging in...");
                let _ = flash.call_bool(
                    "login",
                    &[
                        FlashArg::from(username.as_str()),
                        FlashArg::from(password.as_str()),
                    ],
                );

                let srv_target = server_name.trim();
                if srv_target.is_empty() {
                    return;
                }

                let srv_start = crate::clock::now();
                let mut clicked = false;
                while crate::clock::since(srv_start) < Duration::from_secs(30) {
                    if bot.is_logged_in() || flash.call_bool("isLoggedIn", &[]).unwrap_or(false) {
                        return;
                    }
                    if !clicked
                        && flash
                            .call_bool("clickServer", &[FlashArg::from(srv_target)])
                            .unwrap_or(false)
                    {
                        clicked = true;
                        bot.logs.push_debug(format!(
                            "[MultiLaunch] Connecting to `{srv_target}`..."
                        ));
                    }
                    crate::clock::sleep(Duration::from_millis(400));
                }
            });
    }

    /// Queries `world.myAvatar.items` and `world.myAvatar.tempitems` from Flash in the background
    /// so Headless Inventory and Quest progress bars always stay 100% synced with real game state.
    pub fn refresh_inventory_from_flash(self: &Arc<Self>) {
        if self.inv_syncing.swap(true, Ordering::AcqRel) {
            return;
        }
        let bot = Arc::clone(self);
        let _ = crate::clock::Builder::new()
            .name("grimlite-inv-sync".into())
            .spawn(move || {
                if let Some(flash) = bot.flash() {
                    if let Ok(items) = flash.call_json::<Vec<serde_json::Value>>(
                        "getGameObject",
                        &[FlashArg::from("world.myAvatar.items")],
                    ) {
                        let eq_set = bot.state.equipped_ids.read();
                        let parsed: Vec<state::SimpleItem> = items
                            .iter()
                            .filter_map(state::parse_simple_item)
                            .map(|mut it| {
                                if eq_set.contains(&it.id) {
                                    it.equipped = true;
                                }
                                it
                            })
                            .collect();
                        if !parsed.is_empty() {
                            *bot.state.inventory.write() = parsed;
                        }
                    }
                    if let Ok(temps) = flash.call_json::<Vec<serde_json::Value>>(
                        "getGameObject",
                        &[FlashArg::from("world.myAvatar.tempitems")],
                    ) {
                        let parsed: Vec<state::SimpleItem> = temps
                            .iter()
                            .filter_map(state::parse_simple_item)
                            .collect();
                        *bot.state.temp_inventory.write() = parsed;
                    }
                }
                bot.inv_syncing.store(false, Ordering::Release);
            });
    }

    /// Queries the current map's frame labels from Flash (`getCells`) and stores them in `GameState`.
    pub fn refresh_map_cells(self: &Arc<Self>) {
        let bot = Arc::clone(self);
        let _ = crate::clock::Builder::new()
            .name("grimlite-cells".into())
            .spawn(move || {
                if let Some(flash) = bot.flash()
                    && let Ok(raw) = flash.call_str("getCells", &[])
                    && let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw)
                    && !parsed.is_empty()
                {
                    *bot.state.map_cells.write() = parsed;
                }
            });
        self.refresh_available_pads();
    }

    /// Queries which standard pads (`Center`, `Spawn`, `Left`, `Right`, `Top`, `Bottom`, `Up`, `Down`)
    /// exist as children on `world.map` in the current cell (mirrors `MapCommands.as::getAvailablePads`).
    pub fn refresh_available_pads(self: &Arc<Self>) {
        let bot = Arc::clone(self);
        let _ = crate::clock::Builder::new()
            .name("grimlite-pads".into())
            .spawn(move || {
                let Some(flash) = bot.flash() else {
                    return;
                };
                let found = query_available_pads(&flash);
                *bot.state.available_pads.write() = found;
            });
    }

    /// Jumps to `cell` using `pad`, then verifies whether `pad` is available/safe in the target cell.
    /// If not, automatically re-jumps to the highest-priority safe pad (mirrors `MapCommands.as::smartJump`).
    pub fn smart_jump_to_cell(self: &Arc<Self>, cell: &str, pad: &str) {
        let target_cell = cell.trim().to_string();
        if target_cell.is_empty() {
            return;
        }
        let initial_pad = if pad.trim().is_empty() || pad.trim() == "*" {
            "Spawn".to_string()
        } else {
            pad.trim().to_string()
        };

        let jump_id = self.movement.begin();
        let bot = Arc::clone(self);
        let _ = crate::clock::Builder::new()
            .name("grimlite-smart-jump".into())
            .spawn(move || {
                let Some(flash) = bot.flash() else {
                    return;
                };

                // 1. Perform initial jump
                let _ = flash.call_str(
                    "moveToCell",
                    &[
                        FlashArg::from(target_cell.as_str()),
                        FlashArg::from(initial_pad.as_str()),
                    ],
                );

                // 2. Poll up to 10 x 150ms for cell arrival and available pads (MapCommands.as::onPadCorrectionTick)
                for _ in 0..10 {
                    crate::clock::sleep(Duration::from_millis(150));
                    if !bot.movement.is_current(jump_id) {
                        return;
                    }
                    let (cell_now, pad_now) =
                        bot.read_player(|p| (p.cell.clone(), p.pad.clone()));
                    if !cell_now.is_empty() && !cell_now.eq_ignore_ascii_case(&target_cell) {
                        continue;
                    }
                    let avail = query_available_pads(&flash);
                    if avail.is_empty() {
                        continue;
                    }
                    *bot.state.available_pads.write() = avail.clone();

                    let cur_pad = if pad_now.is_empty() {
                        initial_pad.as_str()
                    } else {
                        pad_now.as_str()
                    };
                    if let Some(safe_pad) = crate::engine::world::corrected_pad(&avail, cur_pad) {
                        let _ = flash.call_str(
                            "moveToCell",
                            &[
                                FlashArg::from(target_cell.as_str()),
                                FlashArg::from(safe_pad),
                            ],
                        );
                    }
                    return;
                }
            });
    }

    /// Where the approvals this tab checks before a run are read from.
    pub fn scripts_state_path(&self) -> std::path::PathBuf {
        if let Some(p) = self.scripts_state_path.read().clone() {
            return p;
        }
        #[cfg(test)]
        {
            // Unit tests never read the owner's real approvals.
            std::env::temp_dir().join(format!("bq-test-scripts-state-{}.json", std::process::id()))
        }
        #[cfg(not(test))]
        {
            crate::script_library::state::default_state_path()
        }
    }

    pub fn set_scripts_state_path(&self, path: Option<std::path::PathBuf>) {
        *self.scripts_state_path.write() = path;
    }

    /// Starts the loaded steps if the approval gate allows it, as the owner's own start.
    pub fn try_start_bot(self: &Arc<Self>) -> Result<(), String> {
        self.try_start_bot_from(crate::engine::run_record::RunOrigin::Owner)
    }

    /// Starts the loaded steps if the approval gate allows it. Every way of starting a run ends
    /// here; the reason comes back in plain words when it does not start, and a refused start
    /// is recorded (`bot.stopped`, outcome `refused`). `origin` is decided by the calling path.
    pub fn try_start_bot_from(self: &Arc<Self>, origin: crate::engine::run_record::RunOrigin) -> Result<(), String> {
        self.start_bot_as(crate::engine::runner::Starter::owner(origin))
    }

    /// Starts the loaded script for `starter`, through the owner's approval gate.
    pub fn start_bot_as(self: &Arc<Self>, starter: crate::engine::runner::Starter<'_>) -> Result<(), String> {
        let origin = starter.origin;
        if !self.is_logged_in() {
            return Err(self.runner.refuse(self, origin, None, "Not started: the game is not logged in.".into()));
        }
        if self.runner.is_running() {
            return Ok(());
        }
        // One script per tab: a C# script started from the Scripts window owns it until it ends.
        if crate::script_library::skua::cs_running(self) {
            let why = format!("Not started: {}", crate::script_library::skua::CS_RUNNING_REFUSAL);
            self.logs.push_script(&why);
            return Err(self.runner.refuse(self, origin, None, why));
        }
        match self.runner.checked(&self.scripts_state_path()) {
            Ok(checked) => self.runner.start(Arc::clone(self), checked, starter),
            Err(refusal) => {
                let why = refusal.to_string();
                self.logs.push_script(&why);
                self.logs.push_debug(format!("[Bot] {why}"));
                let key = match &refusal {
                    crate::script_library::gate::Refusal::NeedsApproval { key, .. } => Some(key.as_str()),
                    _ => None,
                };
                Err(self.runner.refuse(self, origin, key, why))
            }
        }
    }

    /// The app's own Start buttons: like [`Self::try_start_bot`], and a script that still needs
    /// the owner's approval is handed to the Scripts window to preview.
    pub fn start_bot(self: &Arc<Self>) {
        if !self.is_logged_in() || self.runner.is_running() {
            return;
        }
        if let Err(crate::script_library::gate::Refusal::NeedsApproval { .. }) =
            self.runner.check_gate(&self.scripts_state_path())
            && let crate::script_library::gate::Provenance::Gbot { raw, path } = self.runner.provenance()
        {
            *self.review_request.lock() = Some(ReviewRequest {
                name: self.runner.loaded_name(),
                raw: raw.to_string(),
                path,
            });
        }
        let _ = self.try_start_bot();
    }

    /// A script the owner tried to start that needs approval first (taken once).
    pub fn take_review_request(&self) -> Option<ReviewRequest> {
        self.review_request.lock().take()
    }

    pub fn load_gbot_str(&self, name: &str, raw: &str) -> Result<(), String> {
        self.load_gbot_adjusted(name, raw, |_| {})
    }

    /// `load_gbot_str` with a last change to the options and steps before any of them apply.
    /// The approval still goes by `raw`, the file itself.
    pub fn load_gbot_adjusted(
        &self,
        name: &str,
        raw: &str,
        adjust: impl FnOnce(&mut BotConfig),
    ) -> Result<(), String> {
        self.load_gbot_at(name, raw, None, adjust)
    }

    /// The same, for a script read from `path`.
    pub fn load_gbot_at(
        &self,
        name: &str,
        raw: &str,
        path: Option<&std::path::Path>,
        adjust: impl FnOnce(&mut BotConfig),
    ) -> Result<(), String> {
        let mut cfg = BotConfig::from_gbot_json(raw).map_err(|e| format!("parse error: {e}"))?;
        adjust(&mut cfg);
        if let Some(filter) = &cfg.drop_filter {
            filter
                .compile()
                .map_err(|e| format!("drop filter: {e}"))?;
        }
        let display_name = if name.trim().is_empty() {
            "bot.gbot".to_string()
        } else {
            name.to_string()
        };
        self.logs.push_debug(format!(
            "[Bot] Loaded `{display_name}` ({} commands, {} drops)",
            cfg.commands.len(),
            cfg.drops.len()
        ));
        self.script_options.before_load(&self.options, true);
        let prev_hide = self.options.get().hide_players;
        let applied = self.options.sync_from_bot_config(&cfg);
        if applied.hide_players != prev_hide
            && let Some(flash) = self.flash()
        {
            let hide = applied.hide_players;
            let _ = crate::clock::Builder::new()
                .name("grimlite-load-hide-players".into())
                .spawn(move || {
                    let _ = flash.call_bool("setHidePlayers", &[FlashArg::Bool(hide)]);
                });
        }
        self.runner.load_script(
            display_name,
            cfg,
            None,
            path,
            crate::script_library::gate::Provenance::Gbot {
                raw: Arc::from(raw),
                path: path.map(std::path::Path::to_path_buf),
            },
        );
        Ok(())
    }

    /// Loads a compiled quest chain: its steps run like a `.gbot`, and its plan turns on chain
    /// progress (line and pass numbers) and the stop-on-timeout rule.
    pub fn load_quest_chain(
        &self,
        name: &str,
        compiled: crate::script_library::chain::CompiledChain,
    ) -> Result<(), String> {
        if let Some(filter) = &compiled.config.drop_filter {
            filter
                .compile()
                .map_err(|e| format!("drop filter: {e}"))?;
        }
        self.logs.push_debug(format!(
            "[Bot] Loaded quest chain `{name}` ({} steps)",
            compiled.config.commands.len()
        ));
        self.script_options.before_load(&self.options, false);
        self.runner.load_script(
            name.to_string(),
            compiled.config,
            Some(Arc::new(compiled.plan)),
            None,
            crate::script_library::gate::Provenance::Chain {
                source_sha256: compiled.source_sha256,
            },
        );
        Ok(())
    }

    /// Sends a progress change to control clients.
    pub fn publish_progress(&self, snap: &crate::progress::ProgressSnapshot) {
        self.events
            .publish(crate::control::events::EventKind::BotProgress, || {
                serde_json::to_value(snap).unwrap_or_default()
            });
    }

    /// Sets or clears the owner's drop filter (Drop filter window, control clients). A filter
    /// that would throw away every drop is refused and the old one stays.
    pub fn set_drop_filter(
        self: &Arc<Self>,
        filter: Option<&crate::drop_filter::DropFilter>,
    ) -> Result<(), String> {
        self.drop_governor.set_owner_filter(filter)?;
        if self.drop_governor.is_active() {
            self.drop_governor.ensure_worker(self);
        }
        Ok(())
    }

    pub fn load_gbot_file(&self, path: &std::path::Path) -> Result<(), String> {
        // Read once: these bytes are what the gate checks and what runs.
        let raw = crate::script_library::gate::read_script(path).map_err(|e| format!("read error: {e}"))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("bot.gbot");
        self.load_gbot_at(name, &raw, Some(path), |_| {})?;
        Ok(())
    }

    pub fn save_gbot_file(&self, path: &std::path::Path) -> Result<(), String> {
        let cfg = self.runner.config();
        let json = cfg
            .to_gbot_json()
            .map_err(|e| format!("serialize error: {e}"))?;
        std::fs::write(path, json).map_err(|e| format!("write error: {e}"))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("bot.gbot")
            .to_string();
        self.logs.push_debug(format!("[Bot] Saved `{name}`"));
        Ok(())
    }

    pub fn set_bot_paused(&self, paused: bool) {
        if !self.runner.is_running() {
            return;
        }
        if self.runner.is_paused() == paused {
            return;
        }
        self.runner.set_paused(paused);
        if paused {
            self.logs.push_debug("[Bot] Paused");
            if self.is_logged_in()
                && let Some(flash) = self.flash()
            {
                let _ = crate::clock::Builder::new()
                    .name("grimlite-pause-cancel".into())
                    .spawn(move || {
                        let _ = flash.call_bool("cancelTarget", &[]);
                    });
            }
        } else {
            self.logs.push_debug("[Bot] Resumed");
        }
    }

    pub fn toggle_bot_pause(&self) -> bool {
        let next = !self.runner.is_paused();
        self.set_bot_paused(next);
        self.runner.is_paused()
    }

    /// Stops the run going on now and records why (the first reason given for a run is kept).
    pub fn stop_bot_because(&self, outcome: crate::engine::run_record::RunOutcome, reason: &str) {
        use crate::engine::run_record::RunOutcome;
        // AIO Beast may be between two runs, where there is no run to stop. It ends its own runs as
        // finished, and that must not end the plan.
        match outcome {
            RunOutcome::StoppedByOwner => self.aio.ask_stop(aio::run::STOPPED),
            RunOutcome::StoppedByRule => self.aio.ask_stop(reason),
            _ => {}
        }
        self.runner.note_stop(outcome, reason);
        self.stop_run();
    }

    /// The owner's Stop: the app's buttons, hotkeys and windows.
    pub fn stop_bot(&self) {
        self.stop_bot_because(crate::engine::run_record::RunOutcome::StoppedByOwner, "Stop was pressed.");
    }

    fn stop_run(&self) {
        let was_running = self.runner.is_running();
        self.runner.stop();
        self.script_options.stop_idle(&self.options);
        self.request_script_stop("Stop was pressed");
        if was_running && self.is_logged_in() {
            let snap = self.state.snapshot();
            let cell = snap.cell;
            let pad = if snap.pad.is_empty() {
                "Left".to_string()
            } else {
                snap.pad
            };
            if let Some(flash) = self.flash() {
                let _ = crate::clock::Builder::new()
                    .name("grimlite-stop-disengage".into())
                    .spawn(move || {
                        let _ = flash.call_bool("cancelTarget", &[]);
                        if !cell.is_empty() {
                            let _ = flash.call_bool(
                                "moveToCell",
                                &[FlashArg::from(cell.as_str()), FlashArg::from(pad.as_str())],
                            );
                        }
                    });
            }
        }
    }

    /// Asks a C# script helper working on this tab to stop: its control connection gets a `stop`
    /// frame and its blocking calls end. Never blocks.
    pub fn request_script_stop(&self, reason: &str) {
        self.events
            .publish(crate::control::events::EventKind::ScriptStopRequested, || {
                serde_json::json!({"reason": reason})
            });
    }

    /// Runs `UnBankItems` on a background thread so the UI thread never blocks.
    pub fn spawn_unbank_items(self: &Arc<Self>, items: Vec<String>) {
        if items.is_empty() || !self.is_logged_in() {
            return;
        }
        let bot = Arc::clone(self);
        let _ = crate::clock::Builder::new()
            .name("grimlite-unbank-items".into())
            .spawn(move || {
                crate::commands::item::unbank_items(&bot, &items, None);
            });
    }

    /// Runs `BankingItems` on a background thread so the UI thread never blocks.
    pub fn spawn_banking_items(self: &Arc<Self>, items: Vec<String>) {
        if items.is_empty() || !self.is_logged_in() {
            return;
        }
        let bot = Arc::clone(self);
        let _ = crate::clock::Builder::new()
            .name("grimlite-banking-items".into())
            .spawn(move || {
                crate::commands::item::banking_items(&bot, &items);
            });
    }

    pub fn is_logged_in(&self) -> bool {
        self.state.is_logged_in()
    }

    /// Drains queued alert events, resolving dropped items against the live drop whitelist.
    pub fn drain_alerts(&self) -> Vec<crate::game::state::BotAlert> {
        let raw = self.state.drain_alerts();
        if raw.is_empty() {
            return raw;
        }
        let mut out = Vec::with_capacity(raw.len());
        self.runner.with_config(|cfg| {
            for alert in raw {
                if alert.kind == crate::game::state::BotAlertKind::ItemDropped {
                    let whitelisted = cfg
                        .drops
                        .iter()
                        .any(|d| d.trim().eq_ignore_ascii_case(alert.title.trim()));
                    if whitelisted {
                        out.push(crate::game::state::BotAlert {
                            kind: crate::game::state::BotAlertKind::WhitelistDrop,
                            title: "Whitelisted Drop".to_string(),
                            body: alert.body,
                        });
                    }
                } else {
                    out.push(alert);
                }
            }
        });
        out
    }

    /// Ends everything this bot runs, for a tab that is closed or a game that is reloaded: the
    /// bot, Auto Attack, Follower, the packet spammer and every Lua plugin stop, the
    /// background worker ends at its next turn, and Flash calls are no longer made. After this
    /// and once the tab drops its handles, nothing keeps the `Bot` alive. Safe to call twice.
    pub fn shutdown(self: &Arc<Self>) {
        if self.shut_down.swap(true, Ordering::AcqRel) {
            return;
        }
        self.stop_bot_because(crate::engine::run_record::RunOutcome::StoppedByOwner, "The tab was closed or its game was reloaded.");
        self.auto_attack.stop(self.clone());
        self.maid.stop(self);
        self.spammer.stop();
        self.plugins.unload_all();
        self.script_options.close(&self.options);
        self.relogin.set_game(None);
        *self.host.write() = None;
        // The tab's game connection may still deliver a packet or two before it closes: none
        // reaches the interceptors (game state, anti-mod, Follower, party invites, plugins,
        // tamperer), nothing can be injected, and they are let go with what they hold.
        self.capture.detach();
    }

    /// Whether `shutdown` was called.
    pub fn is_shut_down(&self) -> bool {
        self.shut_down.load(Ordering::Acquire)
    }

    pub fn set_host(self: &Arc<Self>, host: Arc<dyn FlashHost>) {
        if self.is_shut_down() {
            return;
        }
        self.relogin.set_game(Some(host.clone()));
        let host: Arc<dyn FlashHost> = Arc::new(self.relogin.guard(host));
        // Every game call goes through the guard (blocked shop IDs), whoever makes it.
        let guarded: Arc<dyn FlashHost> =
            Arc::new(crate::control::guard::GuardedHost::new(host, self.logs.clone(), self.options.clone()));
        *self.host.write() = Some(guarded);
        self.state.inventory_favorites.write().clear();
        if !self.worker_started.swap(true, Ordering::AcqRel) {
            self.start_background_worker();
        }
    }

    pub fn flash(&self) -> Option<Flash> {
        self.host.read().clone().map(Flash::new)
    }

    pub fn is_game_loaded(&self) -> bool {
        self.game_loaded.load(Ordering::Acquire)
    }

    pub fn is_auto_login_active(&self) -> bool {
        self.auto_login_active.load(Ordering::Acquire)
    }

    pub fn set_game_loaded(&self, loaded: bool) {
        self.game_loaded.store(loaded, Ordering::Release);
    }

    pub fn player_snapshot(&self) -> PlayerSnapshot {
        self.state.snapshot()
    }

    /// Borrows the current `PlayerSnapshot` under a short read lock without cloning its strings.
    pub fn read_player<R>(&self, f: impl FnOnce(&PlayerSnapshot) -> R) -> R {
        let guard = self.state.player.read();
        f(&guard)
    }

    pub fn apply_options(&self, opts: BotOptions) {
        self.options.set(opts);
    }

    /// Updates the unified `OptionsStore` and mirrors gameplay toggles into `BotRunner`'s config
    /// so the standalone Game Options window and Bot Manager's Options tab stay in sync.
    pub fn apply_live_options(&self, opts: BotOptions) {
        self.changed_by_hand(|| self.options.set(opts));
    }

    /// Runs a change the owner makes by hand (or a plugin of theirs): it stays when the run ends,
    /// and it is mirrored into the loaded script. While that script's own options are put away
    /// only what changed is mirrored, so the next start still brings the others.
    fn changed_by_hand(&self, change: impl FnOnce()) {
        let before = (self.options.get(), self.options.own());
        change();
        let after = (self.options.get(), self.options.own());
        self.note_by_hand(
            &crate::engine::script_options::Touched::between((&before.0, &before.1), (&after.0, &after.1)),
            &after.1,
        );
    }

    fn note_by_hand(&self, touched: &crate::engine::script_options::Touched, own: &BotOptions) {
        self.script_options.owner_changed(touched, own);
        self.mirror_by_hand(touched, own);
    }

    /// Copies a change by hand into the loaded script.
    fn mirror_by_hand(&self, touched: &crate::engine::script_options::Touched, own: &BotOptions) {
        if self.script_options.put_away() {
            let mut script = own.clone();
            script.apply_config(&self.runner.config());
            touched.copy(own, &mut script);
            self.runner.sync_game_options_from_live(&script);
        } else {
            self.runner.sync_game_options_from_live(own);
        }
    }

    /// Changes only what `change` touches of the tab's own options, whatever else is written
    /// meanwhile, and mirrors them as `apply_live_options` does.
    pub fn change_options(&self, change: impl FnOnce(&mut BotOptions)) {
        if self.script_options.between_runs() {
            // No run is going on: only what changed goes into the loaded script.
            self.changed_by_hand(|| {
                self.options.update(change);
            });
            return;
        }
        self.options.update(change);
        if self.script_options.put_away() {
            // Another kind of run is going on: its options are not the loaded script's.
            return;
        }
        self.runner.sync_game_options_from_live(&self.options.own());
    }

    /// `apply_live_options` for a change the owner made by hand: it ends an agent's hold on what
    /// was changed (`OptionsStore::set_by_owner`).
    pub fn apply_owner_options(&self, opts: BotOptions) {
        self.changed_by_hand(|| self.options.set_by_owner(opts));
    }

    /// Applies only what the owner changed between `before`, the options as a window or a hotkey
    /// read them, and `after`. Whatever a run set or gave back since then stays as it is.
    pub fn apply_owner_change(&self, before: &BotOptions, after: &BotOptions) {
        let touched = crate::engine::script_options::Touched::between((before, before), (after, after));
        // Kept as the owner's first: a run that ends in between gives the new value back.
        self.script_options.owner_changed(&touched, after);
        self.options.owner_picks(&touched.values(after));
        self.options.update(|own| {
            touched.copy_follow(after, own);
            if (&before.lag_killer_image, before.lag_killer_image_rev)
                != (&after.lag_killer_image, after.lag_killer_image_rev)
            {
                own.lag_killer_image.clone_from(&after.lag_killer_image);
                own.lag_killer_image_rev = after.lag_killer_image_rev;
            }
        });
        self.mirror_by_hand(&touched, &self.options.own());
    }

    /// Sets options the owner picked for this tab elsewhere (Settings > Performance).
    pub fn owner_picks(&self, values: &[(options::OptionField, i32)]) {
        self.options.owner_picks(values);
        let fields = values.iter().map(|(field, _)| *field).collect();
        self.note_by_hand(&crate::engine::script_options::Touched::fields(fields), &self.options.own());
    }

    /// Toggles Low Resource Mode (pauses Flash GPU rendering) and immediately syncs Flash's
    /// Lag Killer and throttled stage FPS so hidden tabs burn minimal AVM2 CPU and restore
    /// immediately when disabled.
    pub fn set_low_resource_mode(&self, enabled: bool) {
        self.options.set_low_resource_mode(enabled);
        let logged_in = self.is_logged_in();
        let effective_lk = self.options.effective_lag_killer(logged_in);
        let effective_fps = self.options.effective_fps(logged_in);
        if let Some(flash) = self.flash() {
            let _ = crate::clock::Builder::new()
                .name("grimlite-low-res-sync".into())
                .spawn(move || {
                    let _ = flash.call_bool("setLagKiller", &[FlashArg::Bool(effective_lk)]);
                    let _ = flash.call_bool("setFPS", &[FlashArg::from(effective_fps)]);
                });
        }
    }

    /// Marks this tab as unfocused behind another tab so Flash Lag Killer and throttled stage FPS
    /// automatically engage once logged in without modifying the user's persisted preferences.
    pub fn set_inactive_tab(self: &Arc<Self>, inactive: bool) {
        self.options.set_inactive_tab(inactive);
        let logged_in = self.is_logged_in();
        let effective_lk = self.options.effective_lag_killer(logged_in);
        let effective_fps = self.options.effective_fps(logged_in);
        self.spawn_flash_action("setLagKiller", vec![FlashArg::Bool(effective_lk)]);
        self.spawn_flash_action("setFPS", vec![FlashArg::from(effective_fps)]);
    }

    pub fn start_spammer(&self, packets: Vec<String>, delay_ms: u64) {
        self.spammer.set_packets(packets);
        self.spammer.set_delay_ms(delay_ms);
        self.spammer.start(self.capture.clone(), self.logs.clone());
    }

    pub fn start_spammer_queue(&self, packets: Vec<crate::spammer::QueuedPacket>, delay_ms: u64) {
        self.spammer.set_queued_packets(packets);
        self.spammer.set_delay_ms(delay_ms);
        self.spammer.start(self.capture.clone(), self.logs.clone());
    }

    pub fn stop_spammer(&self) {
        self.spammer.stop();
    }

    /// Called by Ruffle's `ExternalInterfaceProvider` while the Player is locked.
    /// Must NEVER block or call back into Flash.
    pub fn on_flash_call(&self, name: &str, args: &[String]) -> Option<String> {
        match name {
            "requestLoadGame" => {
                self.logs.push_debug("Host SWF ready (requestLoadGame)");
                None
            }
            "pre-load" => {
                self.logs.push_debug("Fetching AQW game client...");
                None
            }
            "loaded" => {
                self.game_loaded.store(true, Ordering::Release);
                self.logs.push_debug("AQW Game.swf loaded");
                None
            }
            "inventoryFavorites" => {
                // Replace, never merge. An unreadable snapshot invalidates old negatives.
                let flags = args.first().and_then(|s| serde_json::from_str(s).ok());
                *self.state.inventory_favorites.write() = flags.unwrap_or_default();
                None
            }
            "playerState" => {
                if let Some(raw) = args.first()
                    && let Ok(snap) = serde_json::from_str::<PlayerSnapshot>(raw)
                {
                    let logged_in = snap.logged_in;
                    let (was_logged_in, old_map, old_cell) = self.read_player(|p| {
                        (p.logged_in, p.map.clone(), p.cell.clone())
                    });
                    let cell_moved = logged_in
                        && was_logged_in
                        && snap.map.eq_ignore_ascii_case(&old_map)
                        && !snap.cell.eq_ignore_ascii_case(&old_cell);
                    let (map, cell, pad) = (snap.map.clone(), snap.cell.clone(), snap.pad.clone());
                    self.state.update_player(snap);
                    self.relogin.see_server(self);
                    if cell_moved {
                        self.events
                            .publish(crate::control::events::EventKind::CellChanged, || {
                                serde_json::json!({"map": map, "cell": cell, "pad": pad})
                            });
                    }
                    if was_logged_in && !logged_in {
                        self.events
                            .publish(crate::control::events::EventKind::Logout, || {
                                serde_json::json!({})
                            });
                    }
                    if !logged_in {
                        self.auto_attack.stop_on_logout(self);
                        if self.runner.is_running() && !self.runner.config().auto_relogin {
                            self.logs.push_debug(
                                "[Bot] Stopped (logged out, auto-relogin disabled)",
                            );
                            self.stop_bot_because(
                                crate::engine::run_record::RunOutcome::Disconnected,
                                crate::runner::LOGGED_OUT_NO_RELOG,
                            );
                        }
                    }
                }
                None
            }
            "hidePlayersChanged" => {
                if let Some(raw) = args.first() {
                    let enabled = raw.eq_ignore_ascii_case("true");
                    let shown = self.options.get();
                    let mut opts = shown.clone();
                    // (Until the game was told the owner's setting, it has the crashed script's.)
                    if opts.hide_players != enabled && !self.hide_players_owed.load(Ordering::Acquire) {
                        opts.hide_players = enabled;
                        self.hide_players_from_game.store(true, Ordering::Release);
                        self.apply_owner_change(&shown, &opts);
                    }
                }
                None
            }
            "debug" => {
                if let Some(msg) = args.first() {
                    self.logs.push_debug(msg.clone());
                }
                None
            }
            _ => None,
        }
    }

    fn start_background_worker(self: &Arc<Self>) {
        // A weak handle, upgraded once per turn: a strong one kept every closed tab's `Bot`
        // (its packet log, state and plugins) alive for the rest of the session.
        let weak = Arc::downgrade(self);
        let _ = crate::clock::Builder::new()
            .name("grimlite-worker".into())
            .spawn(move || {
                let mut applied: Option<BotOptions> = None;
                let mut applied_lag_killer: Option<bool> = None;
                let mut applied_fps: Option<i32> = None;
                let mut was_logged_in = false;
                let mut tick: u64 = 0;
                loop {
                    crate::clock::sleep(Duration::from_millis(500));
                    let Some(bot) = weak.upgrade() else {
                        break;
                    };
                    if bot.is_shut_down() {
                        break;
                    }
                    tick = tick.wrapping_add(1);
                    if !bot.is_game_loaded() {
                        continue;
                    }
                    if bot.script_options.game_loaded(&bot.options) {
                        bot.hide_players_owed.store(true, Ordering::Release);
                    }
                    let logged_in = bot.state.is_logged_in();
                    let just_logged_in = logged_in && !was_logged_in;
                    was_logged_in = logged_in;

                    let desired = bot.options.get();
                    let effective_lag_killer = bot.options.effective_lag_killer(logged_in);
                    let effective_fps = bot.options.effective_fps(logged_in);
                    let options_changed = applied.as_ref() != Some(&desired)
                        || applied_lag_killer != Some(effective_lag_killer)
                        || applied_fps != Some(effective_fps)
                        || just_logged_in;
                    let need_provoke =
                        desired.provoke_monsters && tick.is_multiple_of(2) && logged_in;
                    let need_follow =
                        desired.follow_enabled && tick.is_multiple_of(4) && logged_in;

                    // Fast path: player state and walk speed are maintained inside AS3 `onFrame`
                    // (`playerState` push-on-change + `optWalkSpeedEnabled`), so when no options
                    // changed and neither provoke nor follow is active, zero main-thread Flash
                    // calls or event-loop wakeups occur!
                    if !options_changed && !need_provoke && !need_follow {
                        continue;
                    }

                    let Some(flash) = bot.flash() else {
                        continue;
                    };

                    // Enforce changed options
                    if options_changed {
                        let image_changed = applied.as_ref().is_none_or(|a| {
                            a.lag_killer_image != desired.lag_killer_image
                                || a.lag_killer_image_rev != desired.lag_killer_image_rev
                        });
                        if image_changed {
                            match &desired.lag_killer_image {
                                Some(path) if !path.trim().is_empty() => {
                                    // Only a PNG, JPEG or GIF by content is sent.
                                    match options::read_lag_killer_picture(std::path::Path::new(path)) {
                                        Ok(bytes) => {
                                            let b64 = encode_base64(&bytes);
                                            let _ = flash.call_bool(
                                                "setLagKillerImage",
                                                &[FlashArg::from(b64)],
                                            );
                                        }
                                        Err(why) => {
                                            bot.logs.push_debug(format!("[LagKiller] {why}"));
                                        }
                                    }
                                }
                                _ => {
                                    let _ = flash
                                        .call_bool("setLagKillerImage", &[FlashArg::from("")]);
                                }
                            }
                        }
                        if let Some(on) = infinite_range_call(applied.as_ref(), &desired) {
                            let _ = flash.call_bool("setInfiniteRange", &[FlashArg::Bool(on)]);
                        }
                        let _ = flash
                            .call_bool("setEnemyMagnet", &[FlashArg::Bool(desired.enemy_magnet)]);
                        let _ = flash.call_bool(
                            "setLagKiller",
                            &[FlashArg::Bool(effective_lag_killer)],
                        );
                        applied_lag_killer = Some(effective_lag_killer);
                        let hide_from_game =
                            bot.hide_players_from_game.swap(false, Ordering::AcqRel);
                        let hide_changed = applied.as_ref().map_or(
                            desired.hide_players,
                            |a| a.hide_players != desired.hide_players,
                        ) || (just_logged_in && (desired.hide_players || bot.hide_players_owed.load(Ordering::Acquire)));
                        if hide_changed && !hide_from_game {
                            let _ = flash.call_bool(
                                "setHidePlayers",
                                &[FlashArg::Bool(desired.hide_players)],
                            );
                            if just_logged_in {
                                bot.hide_players_owed.store(false, Ordering::Release);
                            }
                        }
                        let _ = flash.call_bool(
                            "setDisableAnimations",
                            &[FlashArg::Bool(desired.disable_animations)],
                        );
                        let _ = flash.call_bool(
                            "setSkipCutscenes",
                            &[FlashArg::Bool(desired.skip_cutscenes)],
                        );
                        let _ = flash.call_bool(
                            "setWalkSpeedOpt",
                            &[
                                FlashArg::Bool(desired.walk_speed_enabled),
                                FlashArg::from(desired.walk_speed.clamp(1, 99)),
                            ],
                        );
                        let _ = flash.call_bool("setFPS", &[FlashArg::from(effective_fps)]);
                        applied_fps = Some(effective_fps);
                        applied = Some(desired.clone());
                    }

                    // Periodic provoke monsters (every ~1s while logged in)
                    if need_provoke {
                        let _ = flash.call_bool("aggroMonsters", &[]);
                    }

                    // Periodic Follow Player check (every ~2s while logged in, mirrors BotManager.cs setFollowHandler)
                    if need_follow {
                        let target = desired.follow_player.trim().to_ascii_lowercase();
                        if !target.is_empty() && target != "player name" {
                            let in_map = flash
                                .call_str("playersInMap", &[])
                                .ok()
                                .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                                .map(|list| {
                                    list.iter().any(|p| p.trim().eq_ignore_ascii_case(&target))
                                })
                                .unwrap_or(true);
                            if !in_map {
                                let _ = flash.call_bool("cancelTarget", &[]);
                                let _ = flash.call_bool(
                                    "moveToCell",
                                    &[FlashArg::from(crate::commands::way_out(&bot).as_str()), FlashArg::from("Spawn")],
                                );
                                crate::clock::sleep(Duration::from_millis(600));
                                let _ = flash.call_bool("goTo", &[FlashArg::from(target.as_str())]);
                            }
                        }
                    }
                }
            });
    }
}

/// What to tell the game about Infinite Range when an option changed. Off is sent only when this
/// option was on: Auto Attack and Maid turn the longer range on themselves, and changing some
/// other option must not take it from them.
fn infinite_range_call(applied: Option<&BotOptions>, desired: &BotOptions) -> Option<bool> {
    let was_on = applied.is_some_and(|a| a.infinite_range);
    (desired.infinite_range || was_on).then_some(desired.infinite_range)
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub(crate) fn query_available_pads(flash: &Flash) -> std::collections::HashSet<String> {
    query_cell_pads(flash, "").0
}

/// Keep failed probes distinct from a confirmed absence without changing the fallback set.
pub(crate) fn query_cell_pads(
    flash: &Flash,
    wanted: &str,
) -> (std::collections::HashSet<String>, Option<bool>) {
    const STANDARD_PADS: &[&str] = &[
        "Center", "Spawn", "Left", "Right", "Top", "Bottom", "Up", "Down",
    ];
    let probe = |pad: &str| {
        let path = format!("world.map.{pad}");
        let raw = flash.call_str("isNull", &[FlashArg::from(path)]).ok()?;
        match raw.trim().to_ascii_lowercase().as_str() {
            "false" => Some(true),
            "true" => Some(false),
            _ => None,
        }
    };
    let mut found = std::collections::HashSet::new();
    let mut requested = Some(false);
    for &pad in STANDARD_PADS {
        let lower = pad.to_ascii_lowercase();
        let exists = match probe(pad) {
            Some(true) => Some(true),
            Some(false) => probe(&lower),
            None => probe(&lower).filter(|&present| present),
        };
        if pad.eq_ignore_ascii_case(wanted) {
            requested = exists;
        }
        if exists == Some(true) {
            found.insert(lower);
        }
    }
    if found.is_empty() {
        requested = None;
    }
    (found, requested)
}

/// Priority-ordered safe pad fallback (mirrors `MapCommands.as::chooseFallbackPad`).
pub fn choose_fallback_pad(available: &std::collections::HashSet<String>) -> &'static str {
    crate::engine::world::fallback_pad(available)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Flash host that answers every call with an empty string, as a loaded game would.
    struct SilentHost;

    impl FlashHost for SilentHost {
        fn call(&self, _name: &str, _args: &[FlashArg]) -> Result<String, crate::host::BotError> {
            Ok(String::new())
        }
    }

    /// A game with nothing to log out from (the host's `no-game`, as while the movie reloads).
    struct NoGame;

    impl FlashHost for NoGame {
        fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, crate::host::BotError> {
            Ok(if name == "logout" { "no-game" } else { "" }.to_string())
        }
    }

    /// Staff came in and the game would not log out: the alert and the log say so, and never
    /// that the character logged out.
    #[test]
    fn a_staff_logout_the_game_refuses_is_said_in_the_alert_and_the_log() {
        let bot = Bot::new();
        bot.set_host(Arc::new(NoGame));
        bot.state.update_player(crate::state::PlayerSnapshot { logged_in: true, username: "Hero".into(), ..Default::default() });
        bot.auto_attack.start(bot.clone());
        assert!(bot.auto_attack.is_running());
        bot.anti_mod.check_player("Staffer", 60);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let alert = loop {
            if let Some(alert) = bot.drain_alerts().into_iter().find(|a| a.kind == crate::game::state::BotAlertKind::StaffDetected) {
                break alert;
            }
            assert!(std::time::Instant::now() < end, "no staff alert");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(alert.body.contains("could not log out: the game is not loaded"), "{}", alert.body);
        assert!(!alert.body.contains("logged out"), "{}", alert.body);
        let debug = bot.logs.debug_lines().join("\n");
        assert!(debug.contains("could not log out: the game is not loaded"), "{debug}");
    }

    /// A Flash host that keeps every `setInfiniteRange` argument.
    #[derive(Default)]
    struct RangeHost(parking_lot::Mutex<Vec<bool>>);

    impl FlashHost for RangeHost {
        fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, crate::host::BotError> {
            if let ("setInfiniteRange", [FlashArg::Bool(on)]) = (name, args) {
                self.0.lock().push(*on);
            }
            Ok(String::new())
        }
    }

    #[test]
    fn infinite_range_off_is_sent_once_and_only_after_it_was_on() {
        let bot = Bot::new();
        let host = Arc::new(RangeHost::default());
        bot.set_host(host.clone());
        bot.set_game_loaded(true);
        // Each change, and every range call the game has seen a few worker turns later.
        // The type is written out once, where it is used; an alias would only move it.
        #[allow(clippy::type_complexity)]
        let steps: [(fn(&mut BotOptions), &[bool]); 5] = [
            (|o| o.hide_players = true, &[]),
            (|o| o.infinite_range = true, &[true]),
            (|o| o.infinite_range = false, &[true, false]),
            (|o| o.hide_players = false, &[true, false]),
            (|o| o.infinite_range = true, &[true, false, true]),
        ];
        for (n, (change, expected)) in steps.into_iter().enumerate() {
            bot.options.update(change);
            std::thread::sleep(Duration::from_millis(1300));
            assert_eq!(*host.0.lock(), expected, "after step {n}");
        }
        // A hold that ends takes the range back too.
        bot.options.update(|o| o.infinite_range = false);
        std::thread::sleep(Duration::from_millis(1300));
        bot.options.hold(1, &[(options::OptionField::InfiniteRange, 1)]).unwrap();
        std::thread::sleep(Duration::from_millis(1300));
        bot.options.release_all();
        std::thread::sleep(Duration::from_millis(1300));
        assert_eq!(*host.0.lock(), [true, false, true, false, true, false]);
    }

    /// Waits up to `limit` for `weak` to lose its last strong handle.
    fn dropped_within(weak: &Weak<Bot>, limit: Duration) -> bool {
        let start = std::time::Instant::now();
        while start.elapsed() < limit {
            if weak.upgrade().is_none() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        weak.upgrade().is_none()
    }

    #[test]
    fn a_shut_down_bot_is_freed_with_its_worker_running() {
        let bot = Bot::new();
        bot.set_host(Arc::new(SilentHost));
        bot.set_game_loaded(true);
        // Let the background worker take a turn or two with the game "loaded".
        std::thread::sleep(Duration::from_millis(1100));
        bot.shutdown();
        assert!(bot.is_shut_down());
        assert!(bot.flash().is_none(), "no Flash calls after shutdown");
        let weak = Arc::downgrade(&bot);
        drop(bot);
        assert!(
            dropped_within(&weak, Duration::from_secs(3)),
            "something still holds the closed tab's Bot"
        );
    }

    #[test]
    fn a_bot_is_freed_when_dropped_even_without_shutdown() {
        // The worker holds only a weak handle, so a forgotten `shutdown` no longer leaks.
        let bot = Bot::new();
        bot.set_host(Arc::new(SilentHost));
        let weak = Arc::downgrade(&bot);
        drop(bot);
        assert!(dropped_within(&weak, Duration::from_secs(3)));
    }

    #[test]
    fn shutdown_detaches_the_packet_path_and_frees_the_bot() {
        let bot = Bot::new();
        bot.set_host(Arc::new(SilentHost));
        assert!(bot.capture.interceptor_count() > 0);
        let capture = bot.capture.clone();
        bot.shutdown();
        // A late packet of the closed tab's connection: no interceptor sees it (no game state
        // update, no party auto-accept), and it passes as it came.
        assert_eq!(capture.interceptor_count(), 0);
        let login = b"%xt%loginResponse%-1%true%42%Hero%";
        assert_eq!(capture.process(login, false).as_deref(), Some(&login[..]));
        assert!(!bot.state.is_logged_in());
        assert!(capture.send_to_server("%xt%zm%hi%1%").is_err());
        // The navigator may hold the capture a little longer: it no longer holds the Bot.
        let weak = Arc::downgrade(&bot);
        drop(bot);
        assert!(dropped_within(&weak, Duration::from_secs(3)));
        drop(capture);
    }

    /// Answers `hasTarget` with true after a delay, noting which thread asked.
    struct SlowCombatHost {
        callers: Arc<Mutex<Vec<(std::thread::ThreadId, std::time::Instant)>>>,
    }

    impl FlashHost for SlowCombatHost {
        fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, crate::host::BotError> {
            if name == "hasTarget" {
                self.callers
                    .lock()
                    .push((std::thread::current().id(), std::time::Instant::now()));
                std::thread::sleep(Duration::from_millis(150));
                return Ok("true".into());
            }
            Ok(String::new())
        }
    }

    #[test]
    fn auto_attack_stopped_and_started_again_quickly_runs_one_loop() {
        let bot = Bot::new();
        let callers = Arc::new(Mutex::new(Vec::new()));
        bot.set_host(Arc::new(SlowCombatHost {
            callers: callers.clone(),
        }));
        bot.state.update_player(PlayerSnapshot {
            logged_in: true,
            ..PlayerSnapshot::default()
        });
        bot.auto_attack.start(bot.clone());
        // Let the first loop get into a (slow) Flash call, then stop and start again before
        // it can see the stop.
        std::thread::sleep(Duration::from_millis(50));
        bot.auto_attack.stop(bot.clone());
        bot.auto_attack.start(bot.clone());
        std::thread::sleep(Duration::from_millis(1500));
        let since = std::time::Instant::now() - Duration::from_millis(900);
        let loops: std::collections::HashSet<_> = callers
            .lock()
            .iter()
            .filter(|(_, at)| *at >= since)
            .map(|(thread, _)| *thread)
            .collect();
        bot.auto_attack.stop(bot.clone());
        bot.shutdown();
        assert_eq!(loops.len(), 1, "loops attacking at once: {}", loops.len());
    }

    #[test]
    fn shutdown_twice_is_harmless_and_blocks_a_new_host() {
        let bot = Bot::new();
        bot.shutdown();
        bot.shutdown();
        bot.set_host(Arc::new(SilentHost));
        assert!(bot.flash().is_none());
    }

    #[test]
    fn choose_fallback_pad_follows_map_commands_priority() {
        let mut pads = std::collections::HashSet::new();
        assert_eq!(choose_fallback_pad(&pads), "Spawn");

        pads.insert("right".into());
        pads.insert("left".into());
        assert_eq!(choose_fallback_pad(&pads), "Left");

        pads.insert("center".into());
        assert_eq!(choose_fallback_pad(&pads), "Center");

        pads.insert("spawn".into());
        assert_eq!(choose_fallback_pad(&pads), "Spawn");
    }

    #[test]
    fn stop_gives_the_owners_options_back_and_keeps_what_the_owner_changed() {
        let bot = Bot::new();
        bot.options.update(|o| {
            o.anti_counter = false;
            o.walk_speed = 11;
        });
        let sample = r#"{
            "InfiniteAttackRange": true,
            "ProvokeMonsters": true,
            "LagKiller": true,
            "HidePlayers": true,
            "DisableAnimations": true,
            "SkipCutscenes": true,
            "WalkSpeedEnabled": true,
            "WalkSpeed": 18
        }"#;

        bot.load_gbot_str("farm.gbot", sample).expect("load sample gbot");
        let after_load = bot.options.get();
        assert!(after_load.infinite_range);
        assert!(after_load.provoke_monsters);
        assert!(after_load.lag_killer);
        assert!(after_load.hide_players);
        assert!(after_load.disable_animations);
        assert!(after_load.skip_cutscenes);
        assert!(after_load.walk_speed_enabled);
        assert_eq!(after_load.walk_speed, 18);

        // User manually toggles an option after loading.
        let mut edited = after_load;
        edited.lag_killer = false;
        edited.fps = 17;
        bot.apply_owner_options(edited);

        // What the script changed goes back to what the owner had (owner's choice, 20261222).
        bot.stop_bot();
        let after_stop = bot.options.get();
        assert!(!after_stop.infinite_range);
        assert!(!after_stop.provoke_monsters);
        assert!(!after_stop.hide_players);
        assert!(!after_stop.disable_animations);
        assert!(!after_stop.skip_cutscenes);
        assert!(!after_stop.walk_speed_enabled);
        assert!(!after_stop.anti_counter);
        assert_eq!(after_stop.walk_speed, 11);
        // What the owner changed stays.
        assert!(!after_stop.lag_killer);
        assert_eq!(after_stop.fps, 17);
        // The loaded script keeps its own for the next start.
        let script = bot.runner.config();
        assert!(script.infinite_attack_range && script.hide_players && !script.lag_killer);
    }
}

/// A script the owner tried to start from the app that needs approval first.
#[derive(Clone, Debug)]
pub struct ReviewRequest {
    pub name: String,
    pub raw: String,
    pub path: Option<std::path::PathBuf>,
}
