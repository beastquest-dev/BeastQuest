//! BeastQuest `.gbot` execution loop (`BotRunner`) and variable/math resolver (`BotVars`).
//! Individual command implementations live in `crate::commands::*`.

use crate::Bot;
use crate::commands::{CommandContext, execute_command, handle_drops, misc, sleep_interruptible};
use crate::control::relogin_cmd::{LogoutAnswer, ask_logout};
use crate::engine::relogin;
use crate::engine::run_record::{
    ActiveRun, RecoveryRung, RunEnd, RunKind, RunOrigin, RunOutcome, RunRecord, RunStart, RunTracker, Scrubber,
    recovered_payload, recovery_payload, stalled_payload,
};
use crate::gbot::{BotConfig, ImportedCommand};
use crate::control::permit::{Denied, IssuedBy, Permit, Right, Rights};
use crate::script_library::gate::{self, Provenance, RunGrant};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

#[derive(Default)]
pub struct BotVars {
    pub strings: HashMap<String, String>,
    pub ints: HashMap<String, i32>,
    /// The repeating packet a `CmdPacketlist2` step started. It belongs to the run: it is
    /// stopped when the run ends, and also when this is dropped.
    pub(crate) packet_spam: crate::commands::packet_spam::PacketSpam,
}

impl BotVars {
    /// Resolves `{PLAYERNAME}`, `[var]` (up to 5 levels deep), and simple arithmetic expressions.
    pub fn resolve(&self, input: &str, player_name: &str) -> String {
        let mut result = input.replace("{PLAYERNAME}", player_name);
        for _ in 0..5 {
            let prev = result.clone();
            let mut out = String::with_capacity(result.len());
            let mut rest = result.as_str();
            while let Some(start) = rest.find('[') {
                out.push_str(&rest[..start]);
                let after = &rest[start + 1..];
                if let Some(end) = after.find(']') {
                    let key = &after[..end];
                    if let Some(v) = self.strings.get(key) {
                        out.push_str(v);
                    } else if let Some(n) = self.ints.get(key) {
                        out.push_str(&n.to_string());
                    } else {
                        out.push('[');
                        out.push_str(key);
                        out.push(']');
                    }
                    rest = &after[end + 1..];
                } else {
                    out.push('[');
                    rest = after;
                }
            }
            out.push_str(rest);
            result = out;
            if result == prev {
                break;
            }
        }
        eval_simple_math(&result).unwrap_or(result)
    }
}

fn eval_simple_math(expr: &str) -> Option<String> {
    let s = expr.trim();
    if s.is_empty()
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'*' | b'/' | b' '))
    {
        return None;
    }
    if !s[1..]
        .bytes()
        .any(|b| matches!(b, b'+' | b'-' | b'*' | b'/'))
    {
        return None;
    }
    let tokens = tokenize_math(s)?;
    let val = eval_tokens(&tokens)?;
    Some(val.to_string())
}

#[derive(Clone, Copy)]
enum Tok {
    Num(i64),
    Op(u8),
}

fn tokenize_math(s: &str) -> Option<Vec<Tok>> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b' ' {
            i += 1;
            continue;
        }
        if matches!(bytes[i], b'+' | b'-' | b'*' | b'/') && !out.is_empty() {
            out.push(Tok::Op(bytes[i]));
            i += 1;
        } else {
            let start = i;
            if bytes[i] == b'-' {
                i += 1;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let num: i64 = std::str::from_utf8(&bytes[start..i]).ok()?.parse().ok()?;
            out.push(Tok::Num(num));
        }
    }
    Some(out)
}

fn eval_tokens(tokens: &[Tok]) -> Option<i64> {
    let mut reduced = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            Tok::Op(op @ (b'*' | b'/')) => {
                let Tok::Num(lhs) = reduced.pop()? else {
                    return None;
                };
                let Tok::Num(rhs) = *tokens.get(i + 1)? else {
                    return None;
                };
                let res = if op == b'*' {
                    lhs.checked_mul(rhs)?
                } else {
                    if rhs == 0 {
                        return None;
                    }
                    lhs / rhs
                };
                reduced.push(Tok::Num(res));
                i += 2;
            }
            t => {
                reduced.push(t);
                i += 1;
            }
        }
    }
    let mut iter = reduced.into_iter();
    let Tok::Num(mut acc) = iter.next()? else {
        return None;
    };
    while let Some(Tok::Op(op)) = iter.next() {
        let Tok::Num(rhs) = iter.next()? else {
            return None;
        };
        acc = match op {
            b'+' => acc.checked_add(rhs)?,
            b'-' => acc.checked_sub(rhs)?,
            _ => return None,
        };
    }
    Some(acc)
}

/// Saved caller state pushed onto the execution stack by `CmdLoadBot` and popped by `CmdReturn`.
#[derive(Clone, Debug)]
pub struct BotCallFrame {
    pub name: String,
    pub config: BotConfig,
    pub resume_idx: usize,
    pub bot_dir: Option<PathBuf>,
    /// What the calling script may do, put back when it goes on.
    pub grant: Option<Arc<RunGrant>>,
}

/// One loaded script as the gate checked it. The run uses exactly these steps, whatever is
/// loaded or edited between the check and the start.
pub struct Checked {
    pub grant: RunGrant,
    name: String,
    config: BotConfig,
    plan: Option<Arc<crate::progress::RunPlan>>,
    dir: Option<PathBuf>,
    path: Option<PathBuf>,
    generation: u64,
}

/// Who asked for a start.
pub struct Starter<'a> {
    /// One AIO class start only. Never stored with the loaded chain.
    pub class: Option<&'a crate::aio::classes::ClassStart>,
    pub origin: RunOrigin,
    pub by: IssuedBy,
    /// Risky rights the one starting does not have: the run never gets them.
    pub withheld: Rights,
    /// Asked once more after the run has its permission, for a switch that can go off meanwhile.
    // The type is written out once, where it is used; an alias would only move it.
    #[allow(clippy::type_complexity)]
    pub still: Option<&'a dyn Fn(&Starting<'_>) -> Result<(), String>>,
}

/// The run a [`Starter::still`] check is asked about: exactly the steps that will run.
pub struct Starting<'a> {
    pub run_id: &'a str,
    pub config: &'a BotConfig,
    /// The file the steps came from.
    pub path: Option<&'a Path>,
}

impl Starter<'_> {
    /// A start the owner stands behind: a button, a schedule, a remote.
    pub fn owner(origin: RunOrigin) -> Self {
        Self { class: None, origin, by: IssuedBy::Owner, withheld: Rights::NONE, still: None }
    }
}

pub struct BotRunner {
    /// Counts loads. Every load holds it, so a start sees one whole script or none.
    load: Mutex<u64>,
    /// The started script's name and settings while one it loaded is showing.
    root: Mutex<Option<(String, BotConfig)>>,
    config: RwLock<BotConfig>,
    loaded_name: RwLock<String>,
    loaded_dir: RwLock<Option<PathBuf>>,
    running: Arc<AtomicBool>,
    run_id: Arc<AtomicU64>,
    active_run: Mutex<Option<Arc<AtomicBool>>>,
    /// The step the run is on, so Stop ends it at once.
    active_step: Mutex<Option<Arc<StepGate>>>,
    pub(crate) last_repeating_packet: Mutex<Option<Instant>>,
    paused: Arc<AtomicBool>,
    index: Arc<AtomicUsize>,
    /// Set for a quest chain: ties steps to chain lines and makes timeouts stop the run.
    plan: RwLock<Option<Arc<crate::progress::RunPlan>>>,
    /// Where the loaded steps came from, for the approval gate.
    provenance: RwLock<Provenance>,
    /// The permission the current run was started with.
    grant: RwLock<Option<Arc<RunGrant>>>,
    /// Run ids, origins, how each run ended, and the saved run records.
    runs: Arc<RunTracker>,
    /// Told about every step before and after it runs.
    #[cfg(test)]
    pub(crate) probe: RwLock<Option<Arc<dyn StepProbe>>>,
}

/// Watches a run step by step. `depth` counts the scripts loaded on top of the first.
#[cfg(test)]
pub(crate) trait StepProbe: Send + Sync {
    fn before(&self, depth: usize, idx: usize, cmd: &crate::gbot::BotCommand);
    fn after(&self, depth: usize, idx: usize, cmd: &crate::gbot::BotCommand, next: usize);
}

impl Default for BotRunner {
    fn default() -> Self {
        Self {
            config: RwLock::new(BotConfig::default()),
            loaded_name: RwLock::new(String::new()),
            loaded_dir: RwLock::new(None),
            running: Arc::new(AtomicBool::new(false)),
            run_id: Arc::new(AtomicU64::new(0)),
            active_run: Mutex::new(None),
            active_step: Mutex::new(None),
            last_repeating_packet: Mutex::new(None),
            paused: Arc::new(AtomicBool::new(false)),
            index: Arc::new(AtomicUsize::new(0)),
            plan: RwLock::new(None),
            provenance: RwLock::new(Provenance::Owner),
            grant: RwLock::new(None),
            load: Mutex::new(0),
            root: Mutex::new(None),
            runs: Arc::new(RunTracker::default()),
            #[cfg(test)]
            probe: RwLock::new(None),
        }
    }
}

impl BotRunner {
    /// Loads steps. They cannot run until the loader says where they came from
    /// ([`Self::set_provenance`]); the `Bot` loaders do that.
    pub fn load_config(&self, name: String, config: BotConfig) {
        self.replace(name, config, None, None, Provenance::Unverified);
    }

    /// Loads a whole script in one piece: its steps, its plan, its file and where it came from.
    pub fn load_script(
        &self,
        name: String,
        config: BotConfig,
        plan: Option<Arc<crate::progress::RunPlan>>,
        path: Option<&Path>,
        provenance: Provenance,
    ) {
        self.replace(name, config, plan, Some(path), provenance);
    }

    /// `path` is `None` to leave the script folder as it is.
    fn replace(
        &self,
        name: String,
        config: BotConfig,
        plan: Option<Arc<crate::progress::RunPlan>>,
        path: Option<Option<&Path>>,
        provenance: Provenance,
    ) {
        let mut generation = self.load.lock();
        *generation += 1;
        *self.root.lock() = None;
        // Only the runner's own run is stopped here; a C# run on the tab goes on.
        if self.is_running() {
            self.note_stop(RunOutcome::StoppedByOwner, "Another script was loaded in its place.");
        }
        self.stop();
        *self.plan.write() = plan;
        *self.loaded_name.write() = name;
        *self.config.write() = config;
        if let Some(path) = path {
            *self.loaded_dir.write() = path.and_then(|p| p.parent()).map(PathBuf::from);
        }
        *self.provenance.write() = provenance;
        self.index.store(0, Ordering::Release);
    }

    pub fn set_provenance(&self, provenance: Provenance) {
        *self.provenance.write() = provenance;
    }

    pub fn provenance(&self) -> Provenance {
        self.provenance.read().clone()
    }

    /// The permission of the run in progress (`None` when no run is going).
    pub fn run_grant(&self) -> Option<Arc<RunGrant>> {
        self.grant.read().clone()
    }

    /// The risk report for the steps loaded now (Bot window edits included), following the
    /// scripts its `LoadBot` steps start from the folder the file was loaded from, so their raw
    /// messages, shops, buys, sells and bank moves count too.
    pub fn loaded_report(&self) -> Result<crate::script_library::risk::ScriptReport, String> {
        use crate::script_library::risk;
        let path = match self.provenance() {
            Provenance::Gbot { path, .. } => path,
            _ => None,
        };
        risk::analyze_config(&self.config(), path.as_deref()).map_err(|e| e.to_string())
    }

    /// Checks the loaded steps against the owner's approvals in `state_path`.
    pub fn check_gate(&self, state_path: &Path) -> Result<RunGrant, gate::Refusal> {
        self.checked(state_path).map(|c| c.grant)
    }

    /// Checks the loaded script and keeps what was checked, for [`Self::start`].
    pub fn checked(&self, state_path: &Path) -> Result<Checked, gate::Refusal> {
        let (provenance, name, config, plan, dir, generation) = {
            let generation = self.load.lock();
            let mut root = self.root.lock();
            if !self.is_running()
                && let Some((name, config)) = root.take()
            {
                *self.loaded_name.write() = name;
                *self.config.write() = config;
            }
            let (name, config) = root.clone().unwrap_or_else(|| (self.loaded_name(), self.config()));
            (self.provenance(), name, config, self.plan.read().clone(), self.loaded_dir(), *generation)
        };
        let grant = gate::check(&provenance, &name, state_path)?;
        let path = match provenance {
            Provenance::Gbot { path, .. } => path,
            _ => None,
        };
        Ok(Checked { grant, name, config, plan, dir, path, generation })
    }

    /// The settings a finished run ends with. Puts the started script back on show if one it
    /// loaded was still there. A script loaded since, or a newer run, is left alone.
    fn finish_config(&self, generation: u64, my_run_id: u64, started: &BotConfig) -> BotConfig {
        let current = self.load.lock();
        if *current != generation || self.run_id.load(Ordering::Acquire) != my_run_id {
            return started.clone();
        }
        if let Some((name, config)) = self.root.lock().take() {
            *self.loaded_name.write() = name;
            *self.config.write() = config;
        }
        self.config()
    }

    /// Frees the runner after a start that did not go through, unless a newer one has it.
    fn release(&self, my_run_id: u64) {
        let mut active = self.active_run.lock();
        if self.run_id.load(Ordering::Acquire) == my_run_id {
            *self.grant.write() = None;
            *active = None;
            self.running.store(false, Ordering::Release);
        }
    }

    /// Says the run is over, unless a newer one has the runner. Checked under the lock a start
    /// takes the runner with, so a run winding down can't mark the next one as stopped.
    fn free(&self, my_run_id: u64) {
        let _active = self.active_run.lock();
        if self.run_id.load(Ordering::Acquire) == my_run_id {
            self.running.store(false, Ordering::Release);
        }
    }

    /// Loads a compiled quest chain with its plan.
    pub fn load_plan(&self, name: String, config: BotConfig, plan: Arc<crate::progress::RunPlan>) {
        self.replace(name, config, Some(plan), None, Provenance::Unverified);
    }

    /// The loaded quest chain's plan, if a chain is loaded.
    pub fn plan(&self) -> Option<Arc<crate::progress::RunPlan>> {
        self.plan.read().clone()
    }

    /// Edits made in the Bot window. Edits keep the loaded script's approval; clearing every
    /// step makes what follows a script built by hand.
    pub fn update_config(&self, config: BotConfig) {
        let _load = self.load.lock();
        // Bank settings that came with an imported script stay the script's until they are gone.
        let own = config.commands.is_empty()
            && (config.items.is_empty() || matches!(*self.provenance.read(), Provenance::Owner));
        *self.config.write() = config;
        if own {
            *self.provenance.write() = Provenance::Owner;
        }
    }

    pub fn set_loaded_path(&self, path: Option<&Path>) {
        *self.loaded_dir.write() = path.and_then(|p| p.parent()).map(PathBuf::from);
        if let Provenance::Gbot { path: p, .. } = &mut *self.provenance.write() {
            *p = path.map(Path::to_path_buf);
        }
    }

    pub fn loaded_dir(&self) -> Option<PathBuf> {
        self.loaded_dir.read().clone()
    }

    /// Updates the live loaded bot name & config in-place during `CmdLoadBot` / `CmdReturn`
    /// without stopping execution.
    ///
    /// `nested` is false when the started script itself is back. Does nothing once `running` is
    /// off, so a run that is ending can't write over what was loaded after it.
    pub fn sync_active_sub_bot(
        &self,
        name: String,
        config: BotConfig,
        grant: Option<Arc<RunGrant>>,
        nested: bool,
        running: &AtomicBool,
    ) {
        let _load = self.load.lock();
        if !running.load(Ordering::Acquire) {
            return;
        }
        let mut root = self.root.lock();
        if !nested {
            *root = None;
        } else if root.is_none() {
            *root = Some((self.loaded_name(), self.config()));
        }
        drop(root);
        *self.grant.write() = grant;
        *self.loaded_name.write() = name;
        *self.config.write() = config;
    }

    pub fn set_quests(&self, quests: Vec<crate::gbot::QuestEntry>) {
        self.config.write().quests = quests;
    }

    pub fn set_boosts(&self, boosts: Vec<crate::gbot::BoostEntry>) {
        self.config.write().boosts = boosts;
    }

    /// Sets the delay between steps from a script step (`CmdBotDelay`).
    pub fn set_bot_delay(&self, ms: u64) {
        self.config.write().bot_delay = ms;
    }

    /// Mirrors live gameplay options edited in the standalone Game Options window into the
    /// runner's `BotConfig` so Bot Manager's Options tab stays in sync.
    pub fn sync_game_options_from_live(&self, opts: &crate::options::BotOptions) {
        let mut cfg = self.config.write();
        cfg.infinite_attack_range = opts.infinite_range;
        cfg.provoke_monsters = opts.provoke_monsters;
        cfg.enemy_magnet = opts.enemy_magnet;
        cfg.lag_killer = opts.lag_killer;
        cfg.hide_players = opts.hide_players;
        cfg.disable_animations = opts.disable_animations;
        cfg.skip_cutscenes = opts.skip_cutscenes;
        cfg.walk_speed_enabled = opts.walk_speed_enabled;
        cfg.walk_speed = opts.walk_speed.clamp(1, 99);
        cfg.anti_counter = opts.anti_counter;
        cfg.follow_check = opts.follow_enabled;
        if opts.follow_enabled {
            cfg.follow_name = opts.follow_player.clone();
        }
    }

    pub fn config(&self) -> BotConfig {
        self.config.read().clone()
    }

    /// Borrows the live config under a short read lock without cloning.
    pub fn with_config<R>(&self, f: impl FnOnce(&BotConfig) -> R) -> R {
        let guard = self.config.read();
        f(&guard)
    }

    /// Returns whether the loaded bot has any commands (cheap check for UI frames).
    pub fn has_commands(&self) -> bool {
        !self.config.read().commands.is_empty()
    }

    /// Returns the number of loaded commands (cheap check for UI frames).
    pub fn command_count(&self) -> usize {
        self.config.read().commands.len()
    }

    pub fn loaded_name(&self) -> String {
        self.loaded_name.read().clone()
    }

    /// The number of the newest run started on this tab.
    pub(crate) fn run_no(&self) -> u64 {
        self.run_id.load(Ordering::Acquire)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub fn current_index(&self) -> usize {
        self.index.load(Ordering::Acquire)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    pub fn stop(&self) {
        let step = {
            let mut active = self.active_run.lock();
            self.running.store(false, Ordering::Release);
            self.paused.store(false, Ordering::Release);
            if let Some(flag) = active.take() {
                flag.store(false, Ordering::SeqCst);
            }
            // Taken with the run it belongs to: a start right after this has a step of its own.
            self.active_step.lock().take()
        };
        // After the run flag: a step that starts in between sees one of the two.
        if let Some(step) = step {
            step.stop();
        }
    }

    /// The run records of this tab.
    pub fn runs(&self) -> &Arc<RunTracker> {
        &self.runs
    }

    /// Says how the run going on now ends, before it is stopped. The first reason given for a
    /// run is the one kept.
    pub fn note_stop(&self, outcome: RunOutcome, reason: &str) {
        self.runs.note_current(outcome, reason);
    }

    /// A start of the loaded steps that was refused: sends `bot.stopped` with the outcome
    /// `refused` and saves the record off the calling thread. Returns the reason.
    pub fn refuse(&self, bot: &crate::Bot, origin: RunOrigin, approval_key: Option<&str>, reason: String) -> String {
        let start = RunStart {
            origin,
            kind: if self.plan.read().is_some() { RunKind::QuestChain } else { RunKind::Gbot },
            account: crate::engine::run_record::bot_account_hash(bot),
            name: self.loaded_name(),
            approval_key: approval_key.map(str::to_string),
            steps: Some(self.command_count()),
            kills: bot.state.kill_count(),
            drops: bot.state.drop_count(),
            scrub: Scrubber::for_bot(bot),
        };
        self.refuse_start(bot, start, reason)
    }

    /// A start of any kind that was refused (a C# script's too): its `bot.stopped` and record,
    /// unless the same refusal was just recorded ([`crate::engine::run_record::RefusalGate`]).
    /// Returns the reason.
    pub fn refuse_start(&self, bot: &crate::Bot, start: RunStart, reason: String) -> String {
        if let Some(record) = self.runs.refused(start, &reason, &bot.events, crate::clock::now(), SystemTime::now()) {
            save_record(bot, record, true);
        }
        reason
    }

    /// Starts the record of a run on this tab (the runner's own, or a C# script's) and makes it
    /// the current one. A run still open from before (finishing its bank-on-stop, say) is ended
    /// first, so its `bot.stopped` always comes before the next `bot.started`.
    pub fn begin_run(&self, bot: &crate::Bot, start: RunStart) -> Arc<ActiveRun> {
        if let Some(prev) = self.runs.current().filter(|r| !r.is_closed()) {
            close_run(bot, &prev, (RunOutcome::Error, "The run ended without a recorded reason.".into()), true);
        }
        let run = self.runs.begin(start, crate::clock::now(), SystemTime::now());
        bot.script_options.begin_run(&run.run_id, &bot.options);
        run
    }

    /// Disables auto-relogin in the runner configuration (e.g. when Anti-Mod detects Game Staff).
    pub fn disable_auto_relogin(&self) {
        let mut cfg = self.config.write();
        cfg.auto_relogin = false;
        cfg.auto_relogin_any = false;
    }

    /// Starts a run of exactly what `checked` holds (`Bot::start_bot_as` gets it from the gate).
    /// Nothing runs without a permit for the character that is logged in now.
    pub fn start(&self, bot: Arc<Bot>, checked: Checked, starter: Starter<'_>) -> Result<(), String> {
        let run_flag = Arc::new(AtomicBool::new(true));
        let step = Arc::new(StepGate::default());
        // One step under the lock: whoever sees the runner taken also sees whose run it is.
        let my_run_id = {
            let mut active = self.active_run.lock();
            if self.running.swap(true, Ordering::AcqRel) {
                return Ok(());
            }
            *active = Some(run_flag.clone());
            *self.active_step.lock() = Some(step.clone());
            self.run_id.fetch_add(1, Ordering::AcqRel) + 1
        };
        let Checked { grant, name, mut config, plan, dir, path, generation } = checked;
        let Starter { origin, by, withheld, still, class } = starter;
        let class_run = class.is_some();
        let consumption = class.and_then(|start| start.consumption.clone());
        bot.relogin.begin_run(&bot);
        self.paused.store(false, Ordering::Release);
        self.index.store(0, Ordering::Release);

        let runner_run_id = self.run_id.clone();
        let paused = self.paused.clone();
        let index = self.index.clone();

        // A plan only fits the exact steps it was compiled with; an edited chain runs as a
        // plain script.
        let plan = plan.filter(|p| p.entries.len() == config.commands.len());
        let run = self.begin_run(
            &bot,
            RunStart {
                origin,
                kind: if plan.is_some() { RunKind::QuestChain } else { RunKind::Gbot },
                account: crate::engine::run_record::bot_account_hash(&bot),
                name: name.clone(),
                approval_key: grant.key().map(str::to_string),
                steps: Some(config.commands.len()),
                kills: bot.state.kill_count(),
                drops: bot.state.drop_count(),
                scrub: Scrubber::for_bot(&bot),
            },
        );

        // The owner may always turn relogin on during a run. An AI only gets it when the
        // approved script itself has it on.
        let login = matches!(by, IssuedBy::Owner) || config.auto_relogin;
        let extra = if login { Rights::of(&[Right::Login]) } else { Rights::NONE };
        let permitted = if *self.load.lock() == generation {
            grant
                .holding_back(withheld)
                .start(&run.run_id, &bot.state.username_lower(), by, extra)
                .map_err(|d| d.to_string())
                .and_then(|grant| {
                    let allowance = match class {
                        Some(start) => match start.check(&config, &bot.state.username_lower(), withheld) {
                            Ok(limit) => limit,
                            Err(why) => {
                                end_permit(&grant);
                                return Err(why);
                            }
                        },
                        None => plan.as_ref().map_or(0, |p| p.ac_allowance),
                    };
                    match grant.check_moves(
                        class_run,
                        &config.commands,
                        &bot.state.username_lower(),
                        allowance,
                    ) {
                        Ok(()) => Ok(grant),
                        Err(why) => {
                            end_permit(&grant);
                            Err(why)
                        }
                    }
                })
        } else {
            Err("The script changed while it was starting. Start it again.".to_string())
        };
        let permitted = permitted.and_then(|grant| match still.map_or(Ok(()), |still| {
            still(&Starting { run_id: &run.run_id, config: &config, path: path.as_deref() })
        }) {
            Ok(()) => Ok(grant),
            Err(why) => {
                end_permit(&grant);
                Err(why)
            }
        });
        let grant = match permitted {
            Ok(grant) => grant,
            Err(why) => {
                bot.logs.push_script(format!("Not started: {why}"));
                bot.logs.push_debug(format!("[Bot] Not started: {why}"));
                let snap = bot.progress.start(&name, config.commands.len(), plan, crate::clock::now());
                bot.publish_progress(&snap);
                bot.publish_progress(&bot.progress.fail(why.clone()));
                close_run(&bot, &run, (RunOutcome::Refused, why.clone()), true);
                self.release(my_run_id);
                return Err(why);
            }
        };
        *self.grant.write() = Some(grant.clone());

        bot.script_options.bring_out(&config, &bot.options);

        // A drop filter in the script is in force while it runs.
        if let Err(e) = crate::drop_filter::set_script_drops(&bot, config.drop_filter.as_ref()) {
            bot.logs.push_debug(format!("[Bot] Not started: drop filter: {e}"));
            let snap = bot.progress.start(&name, config.commands.len(), plan, crate::clock::now());
            bot.publish_progress(&snap);
            let why = format!("The script was not started: its drop filter was refused. {e}");
            bot.publish_progress(&bot.progress.fail(why.clone()));
            // Recorded before the runner is free, so the next start's events come after it.
            close_run(&bot, &run, (RunOutcome::Refused, why), true);
            end_permit(&grant);
            self.release(my_run_id);
            return Ok(());
        }
        if bot.drop_governor.is_active() {
            bot.drop_governor.ensure_worker(&bot);
        }
        {
            let snap = bot.progress.start(
                &name,
                config.commands.len(),
                plan.clone(),
                crate::clock::now(),
            );
            bot.progress
                .set_goals(crate::progress::goal_items(&config, plan.as_deref()));
            // The owner's per-script switches, kept with the script's approval.
            let switches = grant.key().and_then(|key| {
                crate::script_library::state::ScriptsState::load(&bot.scripts_state_path())
                    .ok()
                    .map(|s| (s.waits_on_purpose(key), s.rare_drop(key)))
            });
            let (waits, rare) = switches.unwrap_or((false, false));
            bot.progress.set_waits_on_purpose(waits);
            bot.progress.set_rare_drop(rare);
            bot.progress.set_recovery(recovery_rules(&bot, &step));
            bot.publish_progress(&snap);
        }

        // Progress watchdog: phase limits, and for a quest chain a stop with a plain reason.
        {
            let w_bot = Arc::clone(&bot);
            let w_running = run_flag.clone();
            let w_paused = paused.clone();
            let w_run = run.clone();
            let w_step = step.clone();
            let _ = crate::clock::Builder::new()
                .name("beastquest-progress".into())
                .spawn(move || {
                    while w_running.load(Ordering::Acquire) {
                        sleep_interruptible(200, &w_running);
                        if !w_running.load(Ordering::Acquire) {
                            break;
                        }
                        let now = crate::clock::now();
                        let paused_now = w_paused.load(Ordering::Acquire);
                        w_bot.progress.set_recovery(recovery_rules(&w_bot, &w_step));
                        if let Some(why) = w_bot.progress.recovery_overdue(now, paused_now) {
                            w_run.note_end(RunOutcome::StallGaveUp, why.clone());
                            w_bot.logs.push_script(format!("Stopped: {why}"));
                            w_bot.logs.push_debug(format!("[Bot] Stopped: {why}"));
                            w_bot.publish_progress(&w_bot.progress.fail(why));
                            w_running.store(false, Ordering::SeqCst);
                            w_step.stop();
                            break;
                        }
                        if let Some((rung, after_s)) = w_bot.progress.take_recovered() {
                            w_bot.logs.push_script(format!(
                                "Recovered: the run makes progress again after {}.",
                                crate::progress::rung_words(rung)
                            ));
                            w_bot.events.publish(crate::control::events::EventKind::BotRecovered, || {
                                recovered_payload(&w_run.run_id, rung, after_s)
                            });
                        }
                        // The whole-run watch: a stall is recovered from where that can help;
                        // else it stops a quest chain and warns a script.
                        if let Some(stall) = w_bot.progress.watch(&crate::clock::now, &|| {
                            crate::progress::Observation::read(&w_bot, paused_now)
                        }) {
                            let why = &stall.reason;
                            if stall.stops_run {
                                // Noted before the run flag drops, so the stall is how it ended.
                                // Recovery that ended at missing data asks for a report instead.
                                let gave_up_on_data = stall.info.cause == crate::progress::StallCause::NoActivity
                                    && stall.info.kind == crate::progress::CauseKind::Data;
                                let outcome =
                                    if gave_up_on_data { RunOutcome::DataProblem } else { RunOutcome::StallGaveUp };
                                w_run.note_end(outcome, why.clone());
                            }
                            w_bot.publish_progress(&stall.snapshot);
                            w_bot.events.publish(crate::control::events::EventKind::BotStalled, || {
                                let mut scrub = w_run.scrubber();
                                scrub.merge(&Scrubber::for_bot(&w_bot));
                                stalled_payload(&w_run.run_id, &stall.info, why, &scrub)
                            });
                            if stall.stops_run {
                                w_bot.logs.push_script(format!("Stopped: {why}"));
                                w_bot.logs.push_debug(format!("[Bot] Stopped: {why}"));
                                w_running.store(false, Ordering::SeqCst);
                                w_step.stop();
                                break;
                            }
                            w_bot.logs.push_script(format!("No progress: {why}"));
                            w_bot.logs.push_debug(format!("[Bot] Stalled: {why}"));
                            if let Some(climb) = stall.recover {
                                ask_recovery(&w_bot, &w_run, &w_step, climb, why);
                            }
                        }
                        if paused_now {
                            w_bot.progress.touch(now);
                            continue;
                        }
                        let tick = w_bot.progress.tick(now, |probe| match probe {
                            crate::progress::Probe::Item { name, temp } => {
                                i64::from(w_bot.state.item_qty(0, name, *temp))
                            }
                            crate::progress::Probe::Kills => {
                                w_bot.state.kill_count() as i64
                            }
                            crate::progress::Probe::None => 0,
                        });
                        match tick {
                            crate::progress::Tick::Nothing => {}
                            crate::progress::Tick::Recover { climb, reason } => {
                                w_bot.logs.push_script(format!("No progress: {reason}"));
                                w_bot.logs.push_debug(format!("[Bot] Slow step: {reason}"));
                                ask_recovery(&w_bot, &w_run, &w_step, climb, &reason);
                            }
                            crate::progress::Tick::Warned(snap) => {
                                if let Some(w) = &snap.warning {
                                    w_bot.logs.push_debug(format!("[Bot] Slow step: {w}"));
                                }
                                w_bot.publish_progress(&snap);
                            }
                            crate::progress::Tick::TimedOut(snap) => {
                                if let Some(f) = &snap.failure {
                                    w_bot.logs.push_script(format!("Stopped: {f}"));
                                    w_bot.logs.push_debug(format!("[Bot] Stopped: {f}"));
                                }
                                w_run.note_end(
                                    RunOutcome::StallGaveUp,
                                    snap.failure.clone().unwrap_or_else(|| "The run made no progress within its phase limit.".into()),
                                );
                                w_bot.publish_progress(&snap);
                                w_running.store(false, Ordering::SeqCst);
                                w_step.stop();
                                break;
                            }
                        }
                    }
                });
        }

        // Spawn dedicated background Auto Pickup / Reject Drops thread so drops are collected
        // immediately even while the main runner is mid-fight inside `Kill for items` or `Delay`.
        {
            let d_bot = Arc::clone(&bot);
            let d_running = run_flag.clone();
            let d_paused = paused.clone();
            let _ = crate::clock::Builder::new()
                .name("grimlite-drops".into())
                .spawn(move || {
                    while d_running.load(Ordering::Acquire) {
                        if !d_paused.load(Ordering::Acquire) && d_bot.is_logged_in() {
                            crate::commands::handle_drops_with_runner(&d_bot);
                        }
                        sleep_interruptible(400, &d_running);
                    }
                });
        }

        // The side threads below act only for the character the run started with.
        let started_as = bot.state.username_lower();

        // Spawn dedicated background Boost checker (checks on start and every 10s, matching Grimlite-Li).
        {
            let b_as = started_as.clone();
            let b_bot = Arc::clone(&bot);
            let b_running = run_flag.clone();
            let b_paused = paused.clone();
            let _ = crate::clock::Builder::new()
                .name("grimlite-boosts".into())
                .spawn(move || {
                    while b_running.load(Ordering::Acquire) {
                        if !b_paused.load(Ordering::Acquire) && b_bot.is_logged_in() && run_may_act(&b_bot, &b_as) {
                            let boosts = b_bot.runner.with_config(|cfg| cfg.boosts.clone());
                            if !boosts.is_empty() {
                                crate::commands::item::check_and_use_boosts(&b_bot, &boosts);
                            }
                        }
                        sleep_interruptible(10_000, &b_running);
                    }
                });
        }

        let _ = crate::clock::Builder::new()
            .name("grimlite-runner".into())
            .spawn(move || {
                // Whatever ends this thread, the run gets its `bot.stopped` and record once.
                let _closer = RunCloser { bot: bot.clone(), run: run.clone(), grant: grant.clone() };
                bot.logs.push_debug(format!(
                    "[Bot] Started ({} commands)",
                    config.commands.len()
                ));
                bot.events
                    .publish(crate::control::events::EventKind::BotStarted, || run.started_payload());
                if !class_run && !config.items.is_empty() && config.invent_on_start {
                    if grant.ask(Right::Bank, &bot.state.username_lower()).is_ok() {
                        crate::commands::item::unbank_items(&bot, &config.items, Some(&run_flag));
                    } else {
                        bot.logs.push_script(if crate::script_library::gate::asks() {
                            "Did not take the listed items out of the bank: this script is not allowed to trade. To let it, open it in Farm and choose Allow trading."
                        } else {
                            "Did not take the listed items out of the bank: this run has ended or another character is logged in."
                        });
                    }
                }

                // Prioritize accepting all configured quests BEFORE spawning the background
                // auto-quest turn-in loop or executing the first bot command (mirrors Grimlite-Li
                // `initQuestList` startup barrier).
                if run_flag.load(Ordering::Acquire) && !config.quests.is_empty()
                    && let Some(flash) = bot.flash() {
                        crate::commands::quest::accept_all_quests_first(
                            &bot,
                            &flash,
                            &run_flag,
                            &config.quests,
                        );
                    }

                // Spawn dedicated background Auto Quest List thread (mirrors Grimlite-Li `StartQuestList`).
                // Uses `QuestCoordinator` so accepts always take priority over turn-ins and never
                // collide with bot commands or Maid party quest commands.
                if run_flag.load(Ordering::Acquire) {
                    let q_bot = Arc::clone(&bot);
                    let q_running = run_flag.clone();
                    let q_paused = paused.clone();
                    let q_run = run.clone();
                    let q_as = started_as.clone();
                    let _ = crate::clock::Builder::new()
                        .name("grimlite-quest-list".into())
                        .spawn(move || {
                            while q_running.load(Ordering::Acquire) {
                                if q_paused.load(Ordering::Acquire) || !q_bot.is_logged_in() || !run_may_act(&q_bot, &q_as) {
                                    sleep_interruptible(300, &q_running);
                                    continue;
                                }
                                let (quests, exit_combat, bot_delay) = q_bot.runner.with_config(|cfg| {
                                    (
                                        cfg.quests.clone(),
                                        cfg.exit_combat_before_quest,
                                        cfg.bot_delay,
                                    )
                                });
                                if quests.is_empty() {
                                    sleep_interruptible(800, &q_running);
                                    continue;
                                }
                                let Some(flash) = q_bot.flash() else {
                                    sleep_interruptible(400, &q_running);
                                    continue;
                                };

                                crate::commands::quest::run_auto_quest_cycle(
                                    &q_bot,
                                    &flash,
                                    &q_running,
                                    &q_paused,
                                    &quests,
                                    exit_combat,
                                    bot_delay,
                                    &|| run_may_act(&q_bot, &q_as),
                                );

                                sleep_interruptible(1000, &q_running);
                            }
                            q_bot.script_options.turn_ins_done(&q_run.run_id, &q_bot.options);
                        });
                }

                let mut vars = BotVars {
                    packet_spam: crate::commands::packet_spam::PacketSpam::for_run(run_flag.clone()),
                    ..BotVars::default()
                };
                let mut skill_cursor = 0usize;
                let mut active_skill_set = String::new();
                let mut call_stack: Vec<BotCallFrame> = Vec::new();
                // The rights of the script being run: a script it loads has its own.
                let mut current = grant.clone();
                let mut current_bot_dir = dir;
                let started = config.clone();
                let mut reached_stop = false;
                // Set when the script ended itself with a Stop step, at any depth.
                let mut self_stop: Option<String> = None;
                // What the AFK relogin last said about a logout that did not go through, once per
                // AFK spell: the game asked every 1.5 s gives the same answer each time.
                let mut afk_said: Option<String> = None;

                while run_flag.load(Ordering::Acquire) {
                    if config.commands.is_empty() {
                        break;
                    }
                    // Keep runtime behavior flags synced with live UI edits while running.
                    {
                        let live = bot.runner.config.read();
                        config.auto_relogin = live.auto_relogin;
                        config.auto_relogin_any = live.auto_relogin_any;
                        config.server.clone_from(&live.server);
                        config.relog_delay = live.relog_delay;
                        config.restart_upon_death = live.restart_upon_death;
                        config.restart_on_afk = live.restart_on_afk;
                        config.bot_delay = live.bot_delay;
                        config.skill_delay = live.skill_delay;
                        config.anti_counter = live.anti_counter;
                        config.skip_delay_index_if = live.skip_delay_index_if;
                    }
                    while paused.load(Ordering::Acquire) && run_flag.load(Ordering::Acquire) {
                        crate::clock::sleep(Duration::from_millis(100));
                    }
                    if !run_flag.load(Ordering::Acquire) {
                        break;
                    }

                    if !bot.is_logged_in() {
                        if !config.auto_relogin {
                            bot.logs
                                .push_debug("[Bot] Stopped (logged out, auto-relogin disabled)");
                            run.note_end(RunOutcome::Disconnected, LOGGED_OUT_NO_RELOG);
                            run_flag.store(false, Ordering::Release);
                            break;
                        }
                        let permit = match ask_login(&current) {
                            Ok(permit) => permit,
                            Err(denied) => {
                                stop_denied(&bot, &run, &run_flag, RunOutcome::Disconnected, &denied.to_string());
                                break;
                            }
                        };
                        // A lost connection has its own way back; a step asked for before it is void.
                        bot.progress.drop_recovery();
                        let go_on = || may_log_in(&bot, &run_flag);
                        let back =
                            relogin::bring_back(&bot, &config.server, settle_wait(&config), &go_on, permit);
                        match back {
                            relogin::Return::Back => resume_after_relogin(&bot, &run, &run_flag, &index),
                            // Stopped, paused, or auto relogin is off: the top of the loop decides.
                            relogin::Return::Stopped => {}
                            relogin::Return::GaveUp(why) => {
                                run.note_end(RunOutcome::LoginFailed, why.clone());
                                // (A ban has stopped the run and said so already.)
                                if run_flag.load(Ordering::Acquire) {
                                    bot.logs.push_script(format!("Stopped: {why}"));
                                    bot.logs.push_debug(format!("[Bot] Stopped: {why}"));
                                }
                                bot.publish_progress(&bot.progress.fail(why));
                                run_flag.store(false, Ordering::Release);
                            }
                        }
                        continue;
                    }

                    // The permission is for one character. Its name can be missing for a moment.
                    if let Some(permit) = current.permit()
                        && let Err(denied) = permit.alive(&bot.state.username_lower())
                        && denied != Denied::NoAccount
                    {
                        stop_denied(&bot, &run, &run_flag, RunOutcome::StoppedByRule, &denied.to_string());
                        break;
                    }

                    // A recovery step the watch asked for, taken here between two steps.
                    step.clear_ask();
                    if let Some(climb) = bot.progress.begin_recovery(crate::clock::now()) {
                        run.note_recovery();
                        match climb.rung {
                            RecoveryRung::Relog => match recover_by_relog(&bot, &run_flag, &current) {
                                Relog::Back => resume_after_relogin(&bot, &run, &run_flag, &index),
                                // The run is over, or the logged-out rule above ends it.
                                Relog::Ended => {}
                                Relog::Failed(outcome, why) => {
                                    run.note_end(outcome, why.clone());
                                    bot.logs.push_script(format!("Stopped: {why}"));
                                    bot.logs.push_debug(format!("[Bot] Stopped: {why}"));
                                    bot.publish_progress(&bot.progress.fail(why));
                                    run_flag.store(false, Ordering::Release);
                                }
                            },
                            RecoveryRung::Rejoin => rejoin_map(&bot, &run_flag),
                            _ => reenter_room(&bot, &run_flag),
                        }
                        bot.progress.end_recovery(crate::clock::now());
                        continue;
                    }

                    // Death handling (mirrors Grimlite-Li Bot.cs lines 223-232)
                    let is_dead = bot.read_player(|p| p.max_hp > 0 && (!p.alive || p.hp <= 0));
                    if is_dead {
                        bot.logs.push_debug("[Bot] Player died — waiting to respawn...");
                        bot.publish_progress(&bot.progress.respawning(crate::clock::now()));
                        run.note_death();
                        let mut paused_provoke = false;
                        bot.options.update(|o| {
                            if o.provoke_monsters {
                                o.provoke_monsters = false;
                                paused_provoke = true;
                            }
                        });
                        if let Some(flash) = bot.flash() {
                            let _ = flash.call_bool("setSpawnPoint", &[]);
                        }
                        for _ in 0..20 {
                            if !run_flag.load(Ordering::Acquire) || !bot.is_logged_in() {
                                break;
                            }
                            sleep_interruptible(500, &run_flag);
                            if bot.read_player(|p| p.alive && p.hp > 0) {
                                break;
                            }
                        }
                        sleep_interruptible(1000, &run_flag);
                        if paused_provoke {
                            bot.options.update(|o| o.provoke_monsters = true);
                        }
                        if config.restart_upon_death {
                            bot.logs.push_debug("[Bot] Respawned — restarting bot");
                            index.store(0, Ordering::Release);
                        } else {
                            let cur = index.load(Ordering::Acquire);
                            index.store(cur.saturating_sub(1), Ordering::Release);
                        }
                        continue;
                    }

                    let idx = index.load(Ordering::Acquire);
                    if idx >= config.commands.len() {
                        index.store(0, Ordering::Release);
                        continue;
                    }

                    let Some(flash) = bot.flash() else {
                        crate::clock::sleep(Duration::from_millis(200));
                        continue;
                    };

                    // Relogin or restart on AFK (mirrors Grimlite-Li chkAFK / chkRestartAFK)
                    if (config.auto_relogin && config.auto_relogin_any) || config.restart_on_afk {
                        let is_afk = bot.state.is_afk()
                            || flash.call_bool("IsAfk", &[]).unwrap_or(false);
                        if !is_afk {
                            afk_said = None;
                        }
                        if is_afk {
                            bot.state.set_afk(false);
                            if config.auto_relogin && config.auto_relogin_any {
                                bot.logs.push_debug("[Bot] Player AFK — logging out for auto-relogin");
                                let said = logout_line(&ask_logout(&flash));
                                if let Some(line) = &said
                                    && afk_said.as_ref() != Some(line)
                                {
                                    bot.logs.push_script(line.clone());
                                }
                                afk_said = said;
                                sleep_interruptible(1500, &run_flag);
                                continue;
                            } else if config.restart_on_afk {
                                bot.logs.push_debug("[Bot] Player AFK — restarting bot");
                                let (cell, pad) =
                                    bot.read_player(|p| (p.cell.clone(), p.pad.clone()));
                                if !cell.is_empty() && !pad.is_empty() {
                                    let _ = flash.call_bool(
                                        "moveToCell",
                                        &[
                                            crate::host::FlashArg::from(cell.as_str()),
                                            crate::host::FlashArg::from(pad.as_str()),
                                        ],
                                    );
                                }
                                index.store(0, Ordering::Release);
                                sleep_interruptible(600, &run_flag);
                                continue;
                            }
                        }
                    }

                    handle_drops(&bot, &config);

                    let cmd = config.commands[idx].clone();
                    let imported = misc::prepare_imported(&bot, &vars, &cmd);
                    let resolved = match (&cmd, &imported) {
                        (crate::gbot::BotCommand::Packet { packet, .. }, _) => {
                            Some(misc::resolve_packet_text(&bot, &vars, packet))
                        }
                        (_, Some(ImportedCommand::Packet2 { packet, .. })) => Some(packet.clone()),
                        (_, Some(ImportedCommand::PacketSpam { packet, mode, .. })) if *mode != 0 => {
                            Some(packet.clone())
                        }
                        _ => None,
                    };
                    // Recovery was asked for just now: it goes before this step.
                    if !step.enter(trade_kind(&cmd, resolved.as_deref())) {
                        continue;
                    }
                    // Stop was pressed while the step was being set up.
                    if !run_flag.load(Ordering::SeqCst) {
                        break;
                    }
                    // The gap after a raw packet, less whatever has passed since it went out.
                    bot.pace.wait(step.flag());
                    if !run_flag.load(Ordering::SeqCst) {
                        break;
                    }
                    // The plan only describes the chain's own steps, not a script it loads.
                    let plan_here = plan.as_ref().filter(|_| call_stack.is_empty());
                    if call_stack.is_empty()
                        && let Some(snap) = bot.progress.enter(idx, &cmd, crate::clock::now())
                    {
                        bot.publish_progress(&snap);
                    }
                    if matches!(cmd, crate::gbot::BotCommand::Stop) && call_stack.is_empty() {
                        reached_stop = true;
                    }
                    // Asked at every use, so taking a right back ends it at once.
                    if let Some(why) = gate::trade_refusal(&cmd, resolved.as_deref(), idx + 1) {
                        let right = match &cmd {
                            crate::gbot::BotCommand::ChainAct { action }
                                if class_run && call_stack.is_empty() && action.shop().is_some() => Right::Shop,
                            _ => right_for(&cmd, resolved.as_deref()),
                        };
                        match current.ask(right, &bot.state.username_lower()) {
                            Ok(()) => {}
                            Err(Denied::NoAccount) => {
                                crate::clock::sleep(Duration::from_millis(100));
                                continue;
                            }
                            Err(denied) => {
                                let why = match denied {
                                    Denied::NotGranted(right) if current.held_back(right) => format!(
                                        "Step {} needs {}, but an AI started this run without \"Allow risky actions\".",
                                        idx + 1,
                                        right.words()
                                    ),
                                    Denied::NotGranted(_) => why,
                                    other => other.to_string(),
                                };
                                stop_denied(&bot, &run, &run_flag, RunOutcome::StoppedByRule, &why);
                                break;
                            }
                        }
                    }
                    if let Some((item, have, need)) = hunt_goal(&bot, &cmd, &vars) {
                        run.see_goal(&bot, &item, have, need);
                    }
                    #[cfg(test)]
                    let depth = call_stack.len();
                    #[cfg(test)]
                    if let Some(probe) = bot.runner.probe.read().clone() {
                        probe.before(depth, idx, &cmd);
                    }
                    let next_idx = {
                        let mut ctx = CommandContext {
                            bot: &bot,
                            flash: &flash,
                            config: &mut config,
                            idx,
                            vars: &mut vars,
                            skill_cursor: &mut skill_cursor,
                            active_skill_set: &mut active_skill_set,
                            call_stack: &mut call_stack,
                            grant: Some(&mut current),
                            current_bot_dir: &mut current_bot_dir,
                            running: step.flag(),
                            username: bot.read_player(|p| p.username.clone()),
                        };
                        if let Some(use_up) = &consumption
                            && matches!(cmd, crate::gbot::BotCommand::CompleteQuest { .. }) {
                            if let Err(why) = use_up.turn_in(&ctx, &cmd) {
                                stop_denied(&bot, &run, &run_flag, RunOutcome::StoppedByRule, &why);
                                break;
                            }
                            idx + 1
                        } else {
                            if let Some(use_up) = &consumption
                                && let Err(why) = use_up.before(&ctx, &cmd) {
                                stop_denied(&bot, &run, &run_flag, RunOutcome::StoppedByRule, &why);
                                break;
                            }
                            match imported {
                                Some(step) => misc::execute_imported(&mut ctx, step),
                                None => execute_command(&mut ctx, &cmd),
                            }
                        }
                    };
                    #[cfg(test)]
                    if let Some(probe) = bot.runner.probe.read().clone() {
                        probe.after(depth, idx, &cmd, next_idx);
                    }
                    // A step cut short for recovery is not a stop: a hunt, a trip or a quest step
                    // is done again after it.
                    let cut = step.was_cut()
                        && !matches!(
                            cmd,
                            crate::gbot::BotCommand::Stop | crate::gbot::BotCommand::StopWithMessage { .. }
                        );
                    if !cut && !step.flag().load(Ordering::SeqCst) {
                        run_flag.store(false, Ordering::SeqCst);
                    }
                    let again = cut && crate::progress::Phase::of_command(&cmd).is_some_and(|p| {
                        use crate::progress::Phase;
                        matches!(p, Phase::Travelling | Phase::AcceptingQuest | Phase::Hunting | Phase::TurningIn)
                    });
                    index.store(if again { idx } else { next_idx }, Ordering::Release);
                    // The goal the record reports is the last hunt step done, whichever step
                    // the run ends on (a Stop after the hunt, say).
                    if let Some((item, have, need)) = hunt_goal(&bot, &cmd, &vars) {
                        run.set_goal(have, need);
                        run.see_goal(&bot, &item, have, need);
                    }
                    if !run_flag.load(Ordering::Acquire) {
                        match &cmd {
                            crate::gbot::BotCommand::Stop => {
                                self_stop = Some("The script reached its Stop step.".into());
                            }
                            crate::gbot::BotCommand::StopWithMessage { message } => {
                                let first = message.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                                self_stop = Some(if first.is_empty() {
                                    "The script stopped itself.".into()
                                } else {
                                    format!("The script stopped itself: {first}")
                                });
                            }
                            _ => {}
                        }
                    }

                    if let Some(entry) = plan_here.and_then(|p| p.entry(idx))
                        && let Some(check) = &entry.verify
                        && !cut
                        && run_flag.load(Ordering::Acquire)
                        && let Err(reason) = verify_step(&bot, &flash, &run_flag, entry, check)
                    {
                        if run_flag.load(Ordering::Acquire) {
                            bot.logs.push_script(format!("Stopped: {reason}"));
                            bot.logs.push_debug(format!("[Bot] Stopped: {reason}"));
                            run.note_end(RunOutcome::StoppedByRule, reason.clone());
                            bot.publish_progress(&bot.progress.fail(reason));
                            run_flag.store(false, Ordering::Release);
                        }
                        break;
                    }

                    let skip_delay = config.skip_delay_index_if
                        && (cmd.is_statement() || matches!(
                            cmd,
                            crate::gbot::BotCommand::Index { .. }
                                | crate::gbot::BotCommand::Label { .. }
                                | crate::gbot::BotCommand::GotoLabel { .. }
                                | crate::gbot::BotCommand::Blank { .. }
                                | crate::gbot::BotCommand::SkillSet { .. }
                        ));
                    if !skip_delay {
                        let delay = config.bot_delay.max(50);
                        sleep_interruptible(delay, &run_flag);
                    }
                }
                run_flag.store(false, Ordering::Release);
                // A repeating packet never outlives the run, however the run ended.
                vars.packet_spam.stop();
                // How the run ended is settled now, and recorded before the runner is free:
                // the next start's `bot.started` always comes after this `bot.stopped`, and a
                // Stop pressed during the bank-on-stop wait below belongs to whatever runs next.
                {
                    let mine = runner_run_id.load(Ordering::Acquire) == my_run_id;
                    let failure = if mine { bot.progress.snapshot().failure } else { None };
                    let fallback = if let Some(f) = failure {
                        (RunOutcome::StoppedByRule, f)
                    } else if let Some(s) = self_stop.take() {
                        (RunOutcome::Finished, s)
                    } else if config.commands.is_empty() {
                        (RunOutcome::Finished, "The script has no steps.".to_string())
                    } else {
                        (RunOutcome::Error, "The run ended without a recorded reason.".to_string())
                    };
                    run.note_end(fallback.0, fallback.1);
                }
                close_run(&bot, &run, (RunOutcome::Error, "The run ended without a recorded reason.".into()), false);
                // A script the run loaded ends with it, wherever the run stopped.
                if !Arc::ptr_eq(&current, &grant) {
                    end_permit(&current);
                }
                for loaded in call_stack.iter().filter_map(|f| f.grant.as_ref()) {
                    if !Arc::ptr_eq(loaded, &grant) {
                        end_permit(loaded);
                    }
                }
                // Before the runner is free, so the next start finds the started script again.
                let final_cfg = bot.runner.finish_config(generation, my_run_id, &started);
                if !call_stack.is_empty() && *bot.runner.load.lock() == generation {
                    bot.options.sync_from_bot_config(&final_cfg);
                }
                bot.runner.free(my_run_id);
                // Class grants cover explicit chain actions only, never a live edit to bank-on-stop.
                let may_bank = || !class_run && grant.ask(Right::Bank, &bot.state.username_lower()).is_ok();
                if !final_cfg.items.is_empty()
                    && final_cfg.bank_on_stop
                    && bot.is_logged_in()
                    && !may_bank()
                {
                    bot.logs.push_script(
                        "Did not put the listed items in the bank: this script is not allowed to trade.",
                    );
                }
                if !final_cfg.items.is_empty()
                    && final_cfg.bank_on_stop
                    && bot.is_logged_in()
                    && may_bank()
                {
                    if let Some(flash) = bot.flash() {
                        let (state, cell, pad) = bot.read_player(|p| {
                            (
                                p.state,
                                p.cell.clone(),
                                if p.pad.is_empty() {
                                    "Spawn".to_string()
                                } else {
                                    p.pad.clone()
                                },
                            )
                        });
                        if state == 2 {
                            let _ = flash.call_bool("cancelTarget", &[]);
                        }
                        if !cell.is_empty() {
                            let _ = flash.call_bool(
                                "moveToCell",
                                &[
                                    crate::host::FlashArg::from(cell.as_str()),
                                    crate::host::FlashArg::from(pad.as_str()),
                                ],
                            );
                        }
                    }
                    crate::clock::sleep(Duration::from_millis(2000));
                    if may_bank() {
                        crate::commands::item::bank_list(&bot, &final_cfg.items, my_run_id);
                    }
                }
                // A newer run may have started during the bank-on-stop wait; leave its state alone.
                if runner_run_id.load(Ordering::Acquire) == my_run_id {
                    let mut slot = bot.runner.grant.write();
                    let ours = slot.as_ref().and_then(|g| g.permit()).is_some_and(|p| p.run_id() == run.run_id);
                    if ours {
                        *slot = None;
                    }
                    drop(slot);
                    let _ = bot.drop_governor.set_script_filter(None);
                    if let Some(snap) = bot.progress.finish(reached_stop) {
                        bot.publish_progress(&snap);
                    }
                }
                bot.logs.push_debug("[Bot] Stopped");
            });
        Ok(())
    }
}

/// The flag the step being run watches, apart from the run's own flag: recovery can end a step
/// that never ends without ending the run. A step that trades is never cut short.
#[derive(Default)]
struct StepGate {
    /// Off: the step ends. Steps that stop the script turn it off too.
    going: AtomicBool,
    at: Mutex<StepAt>,
    /// The run bought or sold something, so it is not started over by a relog.
    traded: AtomicBool,
}

#[derive(Default)]
struct StepAt {
    /// Recovery waits for the runner.
    asked: bool,
    /// The step now running trades.
    trades: bool,
    /// Recovery turned the flag off.
    cut: bool,
}

impl StepGate {
    fn flag(&self) -> &AtomicBool {
        &self.going
    }

    /// Before a step. `false` when recovery waits: the step must not start.
    fn enter(&self, trade: Option<crate::script_library::risk::RiskKind>) -> bool {
        use crate::script_library::risk::RiskKind;
        let mut at = self.at.lock();
        if at.asked {
            return false;
        }
        at.trades = trade.is_some_and(RiskKind::is_trade);
        at.cut = false;
        if matches!(trade, Some(RiskKind::Buy | RiskKind::Sell)) {
            self.traded.store(true, Ordering::Release);
        }
        self.going.store(true, Ordering::SeqCst);
        true
    }

    /// Asks the runner to come out of its step. A step that trades ends by itself first.
    fn ask(&self) {
        let mut at = self.at.lock();
        at.asked = true;
        if !at.trades && self.going.swap(false, Ordering::SeqCst) {
            at.cut = true;
        }
    }

    fn clear_ask(&self) {
        self.at.lock().asked = false;
    }

    /// Whether recovery ended the step that just ran.
    fn was_cut(&self) -> bool {
        let mut at = self.at.lock();
        at.trades = false;
        std::mem::take(&mut at.cut)
    }

    fn stop(&self) {
        self.going.store(false, Ordering::SeqCst);
    }
}

/// How a step trades, by its kind or by the raw message it sends.
fn trade_kind(
    cmd: &crate::gbot::BotCommand,
    resolved_packet: Option<&str>,
) -> Option<crate::script_library::risk::RiskKind> {
    use crate::script_library::risk;
    risk::trade_of(cmd).map(|t| t.kind).or_else(|| resolved_packet.and_then(risk::packet_trade))
}

/// What recovery may do now. A relog needs the run's own auto relogin, which the owner sets and
/// the staff check turns off, and it starts the script over, so never after a buy or a sell.
fn recovery_rules(bot: &Bot, step: &StepGate) -> crate::progress::RecoveryRules {
    let no_relog = if !bot.runner.with_config(|c| c.auto_relogin) {
        Some("auto relogin is off")
    } else if step.traded.load(Ordering::Acquire) {
        Some("this run already bought or sold something, and logging in again starts the script over")
    } else {
        None
    };
    crate::progress::RecoveryRules { no_relog }
}

/// Says which recovery step comes next and gets the runner out of the step it is on.
fn ask_recovery(bot: &Bot, run: &ActiveRun, step: &StepGate, climb: crate::progress::Climb, why: &str) {
    let words = crate::progress::rung_words(climb.rung);
    bot.logs.push_script(format!("Recovery step {}: {words}.", climb.attempt));
    bot.logs.push_debug(format!("[Bot] Recovery step {}: {words}", climb.attempt));
    bot.events.publish(crate::control::events::EventKind::BotRecovery, || {
        let mut scrub = run.scrubber();
        scrub.merge(&Scrubber::for_bot(bot));
        recovery_payload(&run.run_id, climb.rung, climb.attempt, why, &scrub)
    });
    step.ask();
}

/// After a login: the configured quests are accepted again and the script starts over.
fn resume_after_relogin(bot: &Arc<Bot>, run: &ActiveRun, run_flag: &Arc<AtomicBool>, index: &AtomicUsize) {
    run.note_relog();
    let quests = bot.runner.with_config(|cfg| cfg.quests.clone());
    if !quests.is_empty()
        && let Some(flash) = bot.flash()
    {
        crate::commands::quest::accept_all_quests_first(bot, &flash, run_flag, &quests);
    }
    index.store(0, Ordering::Release);
}

/// Waits up to `ms` for `done`, ending early when the run stops.
fn wait_for(ms: u64, run_flag: &AtomicBool, done: impl Fn() -> bool) -> bool {
    let end = crate::clock::now() + Duration::from_millis(ms);
    while run_flag.load(Ordering::Acquire) {
        if done() {
            return true;
        }
        if crate::clock::now() >= end {
            break;
        }
        sleep_interruptible(100, run_flag);
    }
    false
}

/// Where recovery puts the character: the cell of the monster the step hunts, else the cell it
/// is in, else the map's entrance.
fn recovery_cell(bot: &Bot) -> (String, String) {
    let here = bot.player_snapshot();
    let hunted = bot.progress.hunt_and_targets().0.and_then(|names| {
        let monsters = bot.state.monsters.read();
        let listed: Vec<&crate::state::RoomMonster> = monsters
            .iter()
            .filter(|m| !m.cell.is_empty() && crate::progress::monster_listed(&names, std::slice::from_ref(m)))
            .collect();
        let already = listed.iter().any(|m| m.cell.eq_ignore_ascii_case(&here.cell));
        if already { None } else { listed.first().map(|m| m.cell.clone()) }
    });
    match hunted {
        Some(cell) => (cell, "Spawn".into()),
        None if here.cell.is_empty() || here.cell.eq_ignore_ascii_case("Blank") => ("Enter".into(), "Spawn".into()),
        None => (here.cell, if here.pad.is_empty() { "Spawn".into() } else { here.pad }),
    }
}

/// Recovery rung 1: drop the target and go back into the room.
fn reenter_room(bot: &Bot, run_flag: &AtomicBool) {
    use crate::host::FlashArg;
    let Some(flash) = bot.flash() else { return };
    let (cell, pad) = recovery_cell(bot);
    bot.progress.recovery_move(crate::progress::RecoveryMove::Cell(cell.clone()));
    let _ = flash.call_bool("cancelTarget", &[]);
    let _ = flash.call_bool("moveToCell", &[FlashArg::from(cell.as_str()), FlashArg::from(pad.as_str())]);
    wait_for(5000, run_flag, || bot.read_player(|p| p.cell.eq_ignore_ascii_case(&cell)));
    sleep_interruptible(500, run_flag);
}

/// Recovery rung 2: join the map again. The game does not join the room you are in, so this goes
/// through a new private room of the same map, and back into the room it was in when that one was
/// private. A join the game refuses leaves the character where it is.
fn rejoin_map(bot: &Bot, run_flag: &AtomicBool) {
    let Some(flash) = bot.flash() else { return };
    let (cell, pad) = recovery_cell(bot);
    let map = bot.read_player(|p| p.map.clone());
    let map = map.split('-').next().unwrap_or("").trim().to_string();
    if map.is_empty() {
        return;
    }
    let old_room = bot.state.room_number();
    bot.progress.recovery_move(crate::progress::RecoveryMove::Map(map.clone()));
    let _ = flash.call_bool("cancelTarget", &[]);
    if bot.read_player(|p| p.state == 2) {
        let _ = flash.call_bool(
            "moveToCell",
            &[crate::host::FlashArg::from(crate::commands::way_out(bot).as_str()), crate::host::FlashArg::from("Spawn")],
        );
        wait_for(3000, run_flag, || bot.read_player(|p| p.state != 2));
        sleep_interruptible(1500, run_flag);
    }
    // A room that is not a number becomes a random private one.
    let fresh = crate::commands::map::normalize_join_map(&format!("{map}-new"));
    if !join_room(bot, &flash, run_flag, &fresh, &cell, &pad) {
        bot.logs.push_debug(format!("[Bot] Recovery: the game did not confirm joining `{map}` again"));
        return;
    }
    if old_room.parse::<u32>().is_ok_and(|n| n >= FIRST_PRIVATE_ROOM) {
        sleep_interruptible(2000, run_flag);
        if !join_room(bot, &flash, run_flag, &format!("{map}-{old_room}"), &cell, &pad) {
            bot.logs.push_debug("[Bot] Recovery: the private room it was in could not be joined again");
        }
    }
}

/// Room numbers from here up are asked for by number; lower ones are the game's public rooms.
pub(crate) const FIRST_PRIVATE_ROOM: u32 = 1000;

/// Joins `target` (`map-room`) and waits for that room to load.
fn join_room(
    bot: &Bot,
    flash: &crate::flash::Flash,
    run_flag: &AtomicBool,
    target: &str,
    cell: &str,
    pad: &str,
) -> bool {
    use crate::host::FlashArg;
    if !run_flag.load(Ordering::Acquire) {
        return false;
    }
    let room = target.rsplit('-').next().unwrap_or("");
    let _ = flash.call_bool("joinMap", &[FlashArg::from(target), FlashArg::from(cell), FlashArg::from(pad)]);
    if !wait_for(4000, run_flag, || bot.state.room_number() == room) {
        return false;
    }
    wait_for(40_000, run_flag, || !flash.call_bool("isMapLoading", &[]).unwrap_or(false))
}

/// Whether the run's side threads may still act: the character logged in is the one the run
/// started with, and the permission of the script now running is alive. A name missing for a moment
/// is let through, as in the main loop.
fn run_may_act(bot: &Bot, started_as: &str) -> bool {
    let name = bot.state.username_lower();
    (name.is_empty() || name == started_as) && bot.runner
        .run_grant()
        .and_then(|grant| grant.permit().map(|permit| permit.alive(&name)))
        .is_none_or(|alive| matches!(alive, Ok(()) | Err(Denied::NoAccount)))
}

/// Asks the game to log out, as a bot step, the AFK relogin and recovery do. When the host says
/// it cannot, or the game threw, the script log says why; the answer is returned for the caller.
pub(crate) fn ask_logout_and_say_why(bot: &Bot, flash: &crate::flash::Flash) -> LogoutAnswer {
    let answer = ask_logout(flash);
    if let Some(line) = logout_line(&answer) {
        bot.logs.push_script(line);
    }
    answer
}

/// The script log's line for a logout the host did not take, `None` when it did.
fn logout_line(answer: &LogoutAnswer) -> Option<String> {
    match answer {
        LogoutAnswer::Refused(why) => Some(format!("Could not log out: {why}.")),
        LogoutAnswer::Threw(why) => Some(format!("Logging out: {why}.")),
        LogoutAnswer::Taken => None,
    }
}

enum Relog {
    Back,
    /// The run was stopped, or auto relogin was turned off meanwhile.
    Ended,
    Failed(RunOutcome, String),
}

/// Login tries of one recovery relog.
const RELOG_TRIES: u32 = 3;

/// Recovery rung 3: log out and back in with the login the game already holds, at most
/// [`RELOG_TRIES`] tries.
fn recover_by_relog(bot: &Arc<Bot>, run_flag: &Arc<AtomicBool>, grant: &RunGrant) -> Relog {
    let Some(flash) = bot.flash() else {
        return Relog::Failed(RunOutcome::StallGaveUp, "Recovery could not log out: the game is not there.".into());
    };
    let allowed = || {
        run_flag.load(Ordering::Acquire)
            && bot.runner.with_config(|c| c.auto_relogin)
            && bot.relogin.blocked().is_none()
    };
    if !allowed() {
        return Relog::Ended;
    }
    // Before the logout: a run that may not log back in is never logged out.
    if let Err(denied) = ask_login(grant) {
        return Relog::Failed(RunOutcome::StoppedByRule, denied.to_string());
    }
    // The route too: a character isn't logged out when no login may follow.
    let mut route_waits = 0;
    let route = loop {
        if !allowed() {
            return Relog::Ended;
        }
        if bot.runner.is_paused() {
            sleep_interruptible(100, run_flag);
            continue;
        }
        let permit = match ask_login(grant) {
            Ok(permit) => permit,
            Err(denied) => return Relog::Failed(RunOutcome::StoppedByRule, denied.to_string()),
        };
        match relogin::hold_route(bot, &|| may_log_in(bot, run_flag), permit, &mut route_waits) {
            Ok(route) => break route,
            Err(relogin::NoRoute::Refused(why)) => return Relog::Failed(RunOutcome::LoginFailed, why),
            Err(relogin::NoRoute::Stopped) => {}
        }
    };
    // Recovery says each outcome once, when it knows it: a refusal that ends the run is said by
    // the Stopped line, and an error is only worth a line once it is known whether the game left.
    let (threw, out_already) = match ask_logout(&flash) {
        LogoutAnswer::Refused(why) if bot.is_logged_in() => {
            return Relog::Failed(
                RunOutcome::StallGaveUp,
                format!("The run made no progress, and recovery could not log out: {why}."),
            );
        }
        // Nothing to log out from, and nobody is in (the movie reloads): log back in.
        LogoutAnswer::Refused(why) => (None, Some(why)),
        LogoutAnswer::Threw(why) => (Some(why), None),
        LogoutAnswer::Taken => (None, None),
    };
    drop(route);
    if let Some(why) = out_already {
        bot.logs.push_script(format!("Recovery found the game logged out already ({why}); logging back in."));
    }
    if !wait_for(10_000, run_flag, || !bot.is_logged_in()) {
        return if run_flag.load(Ordering::Acquire) {
            Relog::Failed(
                RunOutcome::StallGaveUp,
                format!(
                    "The run made no progress, and recovery could not log out: {}.",
                    threw.as_deref().unwrap_or("the game did not answer")
                ),
            )
        } else {
            Relog::Ended
        };
    }
    if let Some(why) = threw {
        bot.logs.push_script(format!("Recovery logged out, though {why}."));
    }
    for n in 1..=RELOG_TRIES {
        // Read all the time: the staff check may turn it off. A pause only holds the login back.
        loop {
            if !allowed() {
                return Relog::Ended;
            }
            if bot.runner.is_paused() {
                sleep_interruptible(100, run_flag);
                continue;
            }
            if !relogin::wait_for_recovery(bot, n, &|| may_log_in(bot, run_flag)) {
                continue;
            }
            let permit = match ask_login(grant) {
                Ok(permit) => permit,
                Err(denied) => return Relog::Failed(RunOutcome::StoppedByRule, denied.to_string()),
            };
            let route = match relogin::hold_route(bot, &|| may_log_in(bot, run_flag), permit, &mut route_waits) {
                Ok(route) => route,
                Err(relogin::NoRoute::Refused(why)) => return Relog::Failed(RunOutcome::LoginFailed, why),
                Err(relogin::NoRoute::Stopped) => continue,
            };
            match log_in_again(bot, &bot.runner.config(), run_flag, permit, &route) {
                relogin::Login::Back => return Relog::Back,
                relogin::Login::Stopped => {}
                // A login that was sent is a try, also when a pause cut it short.
                relogin::Login::CutShort | relogin::Login::Failed(_) => break,
            }
        }
    }
    if !allowed() {
        return Relog::Ended;
    }
    Relog::Failed(
        RunOutcome::LoginFailed,
        format!("The run made no progress, and recovery could not log in again after {RELOG_TRIES} tries."),
    )
}

/// Why a run ends when the game logged out and auto relogin is off.
pub const LOGGED_OUT_NO_RELOG: &str = "Logged out, and auto relogin is off.";

/// Ends a run's record once: `bot.stopped` and the saved record. `fallback` is the outcome
/// when none was noted. `background` saves off this thread (a caller that may be the window's).
pub fn close_run(bot: &Bot, run: &Arc<ActiveRun>, fallback: (RunOutcome, String), background: bool) {
    RunTab::of(bot).close(run, fallback, Scrubber::for_bot(bot), background);
}

fn save_record(bot: &Bot, record: RunRecord, background: bool) {
    RunTab::of(bot).save(record, background);
}

/// The parts of a tab a run's record needs, held apart from its `Bot`: a C# helper can end
/// after its tab closed, and its run is still recorded.
#[derive(Clone)]
pub struct RunTab {
    pub tracker: Arc<RunTracker>,
    pub events: Arc<crate::control::events::EventHub>,
    pub state: Arc<crate::state::GameState>,
    pub logs: Arc<crate::log::LogBuffer>,
    pub options: Arc<crate::options::OptionsStore>,
    pub script_options: Arc<crate::engine::script_options::ScriptOptions>,
}

impl RunTab {
    pub fn of(bot: &Bot) -> Self {
        Self {
            tracker: bot.runner.runs.clone(),
            events: bot.events.clone(),
            state: bot.state.clone(),
            logs: bot.logs.clone(),
            options: bot.options.clone(),
            script_options: bot.script_options.clone(),
        }
    }

    /// Ends `run` once (see [`close_run`]); `end_scrub` is the identity seen at the end.
    pub fn close(&self, run: &Arc<ActiveRun>, fallback: (RunOutcome, String), end_scrub: Scrubber, background: bool) {
        if run.is_closed() {
            return;
        }
        self.script_options.end_run(&run.run_id, &self.options);
        let end = RunEnd {
            fallback,
            kills: self.state.kill_count(),
            drops: self.state.drop_count(),
            scrub: end_scrub,
        };
        if let Some(record) = self.tracker.finish(run, &end, &self.events, crate::clock::now(), SystemTime::now()) {
            // An agent's option holds last until the run ends (a newer run keeps them).
            self.tracker.when_idle(|| {
                self.options.release_all();
            });
            self.save(record, background);
        }
    }

    fn save(&self, record: RunRecord, background: bool) {
        let Some(store) = self.tracker.store() else {
            return;
        };
        let logs = self.logs.clone();
        let save = move || {
        if let Err(e) = store.save(&record, SystemTime::now()) {
            logs.push_debug(format!("[Bot] The run record was not saved ({}).", e.kind()));
        }
    };
        if background {
            if crate::clock::Builder::new().name("beastquest-run-record".into()).spawn(save).is_err() {
                self.logs.push_debug("[Bot] The run record was not saved (no thread).");
            }
        } else {
            save();
        }
    }
}

/// Ends what a run was allowed to do.
pub(crate) fn end_permit(grant: &RunGrant) {
    if let Some(permit) = grant.permit() {
        permit.end();
    }
}

/// Asks whether this run may log in again, and gives the permit the login itself asks.
fn ask_login(grant: &RunGrant) -> Result<&Arc<Permit>, Denied> {
    let permit = grant.permit().ok_or(Denied::Ended)?;
    permit.ask_login()?;
    Ok(permit)
}

/// The right a trade step needs.
fn right_for(cmd: &crate::gbot::BotCommand, resolved: Option<&str>) -> Right {
    use crate::script_library::risk::RiskKind;
    match trade_kind(cmd, resolved) {
        Some(RiskKind::RawPacket) => Right::Packets,
        Some(RiskKind::ShopLoad | RiskKind::BlockedShop) => Right::Shop,
        Some(RiskKind::Bank) => Right::Bank,
        _ => Right::Trade,
    }
}

/// Stops a run that may not go on, saying why in the log, the record and the panel.
fn stop_denied(bot: &Arc<Bot>, run: &ActiveRun, running: &AtomicBool, outcome: RunOutcome, why: &str) {
    let line = if why.starts_with("Stopped:") { why.to_string() } else { format!("Stopped: {why}") };
    bot.logs.push_script(&line);
    bot.logs.push_debug(format!("[Bot] {line}"));
    run.note_end(outcome, why);
    bot.publish_progress(&bot.progress.deny(why.to_string()));
    running.store(false, Ordering::Release);
}

/// Ends the run if the runner thread ends some other way (a panic in a step).
struct RunCloser {
    grant: Arc<RunGrant>,
    bot: Arc<Bot>,
    run: Arc<ActiveRun>,
}

impl Drop for RunCloser {
    fn drop(&mut self) {
        close_run(&self.bot, &self.run, (RunOutcome::Error, "The run ended unexpectedly.".into()), false);
        end_permit(&self.grant);
        // And the scripts it loaded, if a panic left one running.
        crate::control::permit::take_back_run(&self.run.run_id);
    }
}

/// A hunt step's item, its count now and its target, when the step names one item and a number
/// (its variables resolved). `None` for any other step.
fn hunt_goal(bot: &Bot, cmd: &crate::gbot::BotCommand, vars: &BotVars) -> Option<(String, i64, i64)> {
    let (item, quantity, temp) = match cmd {
        crate::gbot::BotCommand::KillFor { item_name, quantity, is_temp, .. }
        | crate::gbot::BotCommand::ShortHunt { item_name, quantity, is_temp, .. } => (item_name, quantity, *is_temp),
        _ => return None,
    };
    let name = bot.read_player(|p| p.username.clone());
    let item = vars.resolve(item, &name);
    let item = item.trim();
    if item.is_empty() || item.contains(',') {
        return None;
    }
    let need: i64 = vars.resolve(quantity, &name).trim().parse().ok().filter(|n| *n > 0)?;
    Some((item.to_string(), i64::from(bot.state.item_qty(0, item, temp)), need))
}

/// The game refuses the turn-in of a quest with a choice of rewards until one is chosen. Said
/// when the quest is accepted, before any time goes into its parts.
fn reward_is_chosen(bot: &Bot, quest: i32) -> Result<(), String> {
    let choices = bot.state.quest_choices.read().get(&quest).cloned().unwrap_or_default();
    let open = bot.runner.config().commands.iter().any(|c| {
        matches!(c, crate::gbot::BotCommand::CompleteQuest { quest_id, item_id, .. }
            if *quest_id == quest && !choices.iter().any(|(id, _)| id == item_id))
    });
    if choices.is_empty() || !open {
        return Ok(());
    }
    let mut names: Vec<_> = choices.into_iter().map(|(_, name)| name).collect();
    names.sort();
    names.dedup();
    Err(format!(
        "This quest gives one reward of your choice, and none is chosen. In Bot Maker, use the reward as your goal: {}.",
        names.join(", ")
    ))
}

/// The game lets a player take a quest it will not let them turn in: one whose earlier quests are
/// not done, or one already done for today. Said when the quest is accepted, before any time goes
/// into its parts. The game can be a moment behind after a turn-in, so it is asked for up to
/// `patience`, well inside the time the whole step has: at the end of that the watchdog fails the
/// step with its own words. Without an answer the quest is tried.
fn quest_can_be_turned_in(
    bot: &Bot,
    flash: &crate::flash::Flash,
    run_flag: &Arc<AtomicBool>,
    quest: i32,
    patience: Duration,
) -> Result<(), String> {
    let started = crate::clock::now();
    loop {
        let all = flash
            .call_json::<serde_json::Value>("getQuestValues", &[crate::host::FlashArg::from(quest.to_string())])
            .unwrap_or_default();
        let is = |key: &str| all.get(quest.to_string()).and_then(|q| q.get(key)).and_then(serde_json::Value::as_bool);
        let locked = is("unlocked") == Some(false);
        if is("loaded") != Some(true) || !(locked || is("daily_done") == Some(true)) {
            return Ok(());
        }
        if !run_flag.load(Ordering::Acquire) {
            return Ok(());
        }
        if crate::clock::since(started) >= patience {
            let name = bot.state.quests.read().get(&quest).map(|q| q.name.clone()).filter(|n| !n.is_empty());
            let name = name.map_or(format!("Quest {quest}"), |n| format!("{n} (quest {quest})"));
            return Err(if locked {
                format!("{name} is still locked for this character: the quests before it in its story are not done. The game would not take the turn-in, so nothing was farmed for it.")
            } else {
                format!("{name} was done already, and the game opens it again later (daily, weekly or monthly). Nothing was farmed for it.")
            });
        }
        sleep_interruptible(150, run_flag);
    }
}

/// Checks that a quest chain step did what it was for, waiting up to that phase's limit.
/// Returns the plain-words reason when it did not.
fn verify_step(
    bot: &Arc<Bot>,
    flash: &crate::flash::Flash,
    run_flag: &Arc<AtomicBool>,
    entry: &crate::progress::PlanEntry,
    check: &crate::progress::Verify,
) -> Result<(), String> {
    use crate::host::FlashArg;
    use crate::progress::Verify;
    let limits = bot.progress.timeouts();
    let limit = match check {
        Verify::Accepted(_) => limits.accepting_quest,
        Verify::TurnedIn(_) => limits.turning_in,
        Verify::Arrived(_) => limits.travelling,
    };
    let holds = || match check {
        Verify::Accepted(q) => flash
            .call_bool("isQuestInProgress", &[FlashArg::from(*q)])
            .unwrap_or(false),
        Verify::TurnedIn(q) => !flash
            .call_bool("isQuestInProgress", &[FlashArg::from(*q)])
            .unwrap_or(true),
        Verify::Arrived(map) => bot.player_snapshot().map.eq_ignore_ascii_case(map),
    };
    let started = crate::clock::now();
    loop {
        if holds() {
            return match check {
                Verify::Accepted(q) => reward_is_chosen(bot, *q)
                    .and_then(|()| quest_can_be_turned_in(bot, flash, run_flag, *q, (limit / 4).min(Duration::from_secs(3)))),
                _ => Ok(()),
            };
        }
        if !run_flag.load(Ordering::Acquire) {
            // Stopped by the owner: not a failure.
            return Ok(());
        }
        if crate::clock::since(started) >= limit {
            return Err(crate::progress::verify_reason(check, entry, limit));
        }
        sleep_interruptible(150, run_flag);
    }
}

/// One login for the run, with its script's server and wait. Stop, a pause and auto relogin
/// turned off meanwhile (by the owner or the staff check) end it at once.
fn log_in_again(bot: &Arc<Bot>, config: &BotConfig, running: &AtomicBool, permit: &Permit, route: &relogin::HeldRoute) -> relogin::Login {
    relogin::log_in(bot, &config.server, settle_wait(config), &|| may_log_in(bot, running), permit, route)
}

fn may_log_in(bot: &Bot, running: &AtomicBool) -> bool {
    running.load(Ordering::Acquire) && !bot.runner.is_paused() && bot.runner.with_config(|c| c.auto_relogin)
}

/// The script's own wait between a login and its first step.
fn settle_wait(config: &BotConfig) -> Duration {
    Duration::from_millis(config.relog_delay.clamp(1000, 20_000))
}

#[cfg(test)]
#[path = "relogin_tests.rs"]
mod relogin_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_ends_a_hunt_but_never_a_step_that_trades() {
        use crate::script_library::risk::RiskKind;
        let on = |g: &StepGate| g.flag().load(Ordering::SeqCst);
        let g = StepGate::default();
        assert!(g.enter(None));
        g.ask();
        assert!(!on(&g) && g.was_cut(), "a hunt is cut short");
        assert!(!g.enter(None), "no step starts while recovery waits");
        g.clear_ask();
        for kind in [RiskKind::ShopLoad, RiskKind::Buy, RiskKind::Sell, RiskKind::Bank] {
            assert!(g.enter(Some(kind)));
            g.ask();
            assert!(on(&g) && !g.was_cut(), "{kind:?} ends by itself");
            g.clear_ask();
        }
        // A step that stops the script, or Stop itself, is not a cut.
        assert!(g.enter(None));
        g.stop();
        g.ask();
        assert!(!on(&g) && !g.was_cut());
    }

    #[test]
    fn only_a_buy_or_a_sell_rules_out_a_relog() {
        use crate::script_library::risk::RiskKind;
        let bot = Bot::new();
        let g = StepGate::default();
        assert_eq!(recovery_rules(&bot, &g).no_relog, Some("auto relogin is off"));
        bot.runner.update_config(BotConfig { auto_relogin: true, ..BotConfig::default() });
        for kind in [None, Some(RiskKind::Bank), Some(RiskKind::ShopLoad)] {
            assert!(g.enter(kind));
            assert_eq!(recovery_rules(&bot, &g).no_relog, None, "{kind:?}");
        }
        assert!(g.enter(Some(RiskKind::Buy)));
        assert!(recovery_rules(&bot, &g).no_relog.unwrap().contains("already bought or sold"));
        // The staff check turns auto relogin off in the middle of a run.
        bot.runner.disable_auto_relogin();
        assert_eq!(recovery_rules(&bot, &g).no_relog, Some("auto relogin is off"));
    }

    #[test]
    fn resolves_vars_and_math_expressions() {
        let mut vars = BotVars::default();
        vars.strings.insert("map".into(), "yulgar".into());
        vars.ints.insert("a".into(), 6);
        vars.ints.insert("b".into(), 4);

        assert_eq!(
            vars.resolve("Hello {PLAYERNAME}", "Questwalker"),
            "Hello Questwalker"
        );
        assert_eq!(vars.resolve("[map]-1", "Questwalker"), "yulgar-1");
        assert_eq!(vars.resolve("[a] + [b] * 2", "Questwalker"), "14");
    }
}
