//! Starts, watches and ends the Skua C# helper (`skua-runner`) for one tab at a time.
//!
//! - The helper is a child process with one end of a socket pair as descriptor 3 (see
//!   `ControlServer::launch_helper`), in the `script` role, pinned to its tab, with the
//!   capabilities set here: raw packets for every script (the owner's choice, 20261221), never
//!   plugins, and the shop, trade and bank commands only when the owner granted that exact file.
//!   A raw packet can still ask the server to buy, sell or bank without that grant.
//! - It runs inside a sandbox BeastQuest owns (`helper_sandbox`): it reads only the system, the
//!   .NET install, its own build and the scripts, writes only its own folders, and has no network
//!   and no other programs. Without the sandbox nothing is started.
//! - It gets a cleared environment (no secrets from the app's own), data, home and working folders
//!   of its own per script (by approval key), a temp folder per run, and its own process group.
//! - Stop (the owner's Stop, a tab closing, the app quitting) sends the `stop` frame first. When
//!   the grace period runs out its connection is closed, and the helper, its process group and
//!   every process it started that BeastQuest saw are killed, by process id as well as by group.
//! - Its output reaches the Scripts window in plain words; the Script log gets the helper's own
//!   log notes, plus its output only when its connection never came up. How it ended reaches both.
//! - Every run has a run record like a `.gbot`'s (`engine::run_record`): `bot.started` when the
//!   helper is up, `bot.stopped` with the outcome its exit says when it ends, and a refused start
//!   recorded as `refused`.

mod changes;
mod options;
mod restart;
pub use restart::RestartTimes;

use crate::home_path::HomeDisplay;
use super::caps::{Cap, Caps};
use super::helper_cache::{CompileCaches, CompileStep};
use super::helper_sandbox::{self, SandboxSpec};
use super::events::{BotEvent, EventKind};
use super::redact;
use super::permit::{self, Denied, Issue, IssuedBy, Permit, Right, Rights, Ticket};
use super::registry::{TabChange, TabRegistry};
use super::server::{ControlServer, HelperSignals};
use crate::script_library::{gate, state::CsRecord};
use crate::Bot;
use crate::engine::run_record::{ActiveRun, RunKind, RunOrigin, RunOutcome, RunStart, Scrubber};
use crate::engine::runner::RunTab;
use crate::script_library::skua::{
    self, HelperCommand, SkuaLauncher, SkuaRunReport, SkuaRunState, SkuaRunStatus, SkuaStart,
};
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// Why C# scripts don't run on this system, in words for the Scripts window. `None` on supported systems.
/// The helper runs only inside a sandbox, on supported desktop systems.
pub const CS_OFF: Option<&str> = if cfg!(any(target_os = "macos", all(target_os = "linux", target_arch = "x86_64"))) {
    None
} else {
    Some("C# scripts require macOS or x86-64 Linux.")
};

/// How long a stopped helper has to end on its own before it is killed. The helper needs up to
/// about 5 seconds for a script that ignores the stop (skua-runner PROTOCOL.md section 9).
pub const STOP_GRACE: Duration = Duration::from_secs(6);
/// The same when its tab closed: its calls already fail, so it gets less time.
pub const TAB_CLOSE_GRACE: Duration = Duration::from_secs(2);
/// The most a helper gets while it is still compiling: no script code runs yet, so there is
/// nothing to wind down.
const COMPILE_STOP_GRACE: Duration = Duration::from_secs(1);
/// How the reason of the app's own Stop buttons starts.
const OWNER_STOP: &str = "Stop was pressed";
/// The same when the app quits: the window waits this long at most.
pub const QUIT_GRACE: Duration = Duration::from_millis(1500);

/// Lines of a run kept for the Scripts window.
const MAX_RUN_LINES: usize = 60;
/// Lines kept in one run's own log; the oldest go first.
pub const MAX_RUN_LOG_LINES: usize = 2000;
/// Output lines of one run passed on to the log; the rest are counted.
const MAX_OUTPUT_LINES: usize = 400;
/// Output lines kept for the Script log until the helper's connection comes up.
const MAX_UNCONNECTED_LINES: usize = 100;
/// Compile errors listed one by one; the rest are counted.
const MAX_COMPILE_ERRORS: usize = 20;
/// Longest output line read; anything longer is cut.
const MAX_LINE_BYTES: u64 = 4096;
/// Longest output line shown.
const MAX_LINE_CHARS: usize = 400;
const POLL: Duration = Duration::from_millis(50);

/// Finds the program to start, the arguments before the script's own, and what its sandbox lets
/// it read and start.
pub type Resolver = Arc<dyn Fn() -> Result<HelperCommand, String> + Send + Sync>;

/// Where and how helpers run.
#[derive(Clone)]
pub struct LauncherConfig {
    pub resolve: Resolver,
    /// The helper's own folders live here: `scripts/<key>/{data,home,work}` and `tmp/<run>`.
    pub base_dir: PathBuf,
    /// The program that applies the sandbox. Missing means nothing is started.
    pub sandbox_exec: PathBuf,
    /// The Scripts library, for finding the scripts root of a copy under "My scripts".
    pub library_root: PathBuf,
    pub stop_grace: Duration,
    pub tab_close_grace: Duration,
    pub quit_grace: Duration,
    /// When a run counts as stuck, and how often it may start over.
    pub restart: RestartTimes,
}

impl LauncherConfig {
    /// The app's: `dotnet skua-runner.dll` as found by the probe, folders under
    /// `<Application Support>/BeastQuest/skua-runner/`.
    pub fn app_default() -> Self {
        Self {
            resolve: Arc::new(|| {
                if let Some(off) = CS_OFF {
                    return Err(format!("C# scripts can't run here yet. {off}"));
                }
                skua::forget_probe();
                skua::skua_runner_status().and_then(|p| p.helper_command())
            }),
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            base_dir: crate::privacy::data_dir().join("skua-runner"),
            // The box takes no path with a link in it, and people do link their data folder.
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            base_dir: helper_sandbox::resolved(&crate::privacy::data_dir().join("skua-runner")),
            sandbox_exec: PathBuf::from(helper_sandbox::SANDBOX_EXEC),
            library_root: crate::script_library::default_library_root(),
            stop_grace: STOP_GRACE,
            tab_close_grace: TAB_CLOSE_GRACE,
            quit_grace: QUIT_GRACE,
            restart: RestartTimes::default(),
        }
    }
}

/// One helper process of a run.
struct Proc {
    // Linux delivers PDEATHSIG when the spawning thread exits.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    _parent: std::sync::mpsc::Sender<()>,
    pid: i32,
    /// Processes the helper started, with their start times (so a reused id is never killed).
    descendants: Mutex<Vec<(i32, (u64, u64))>>,
    /// When the process group gets killed if it has not ended by then.
    kill_at: Mutex<Option<Instant>>,
    killed: AtomicBool,
    /// Whether the helper was reaped. Its id may be signalled only while this is held and false.
    reaped: Mutex<bool>,
    /// Set by the control server. Once the helper's `hello` was accepted its own log notes feed
    /// the Script log, so its output goes to the Scripts window only. Once it says the script
    /// runs, the run is no longer compiling.
    signals: Arc<HelperSignals>,
    /// Output read before the connection came up; written to the Script log only if it never
    /// does (a start-up failure has no other way to reach the owner).
    unconnected: Mutex<Vec<String>>,
    output_lines: AtomicUsize,
    compile_errors: AtomicUsize,
    /// Why it failed, read from every output line, the ones past the limits too.
    failure: Mutex<Failure>,
    /// The threads reading its stdout and stderr.
    readers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    tmp_dir: PathBuf,
    /// Fills the compile cache for this approval once the run has ended (if it is not filled).
    compile_step: Mutex<Option<CompileStep>>,
    /// Why the app itself brought this helper down.
    why: Mutex<Option<restart::Why>>,
    /// Long sleeps its script declared, in ms, not yet taken in.
    slept: Mutex<Vec<u64>>,
}

/// One run: one approved file, from Start to its end, whatever helpers it takes.
struct Run {
    script: String,
    tab: u64,
    server: Weak<ControlServer>,
    bot: Weak<Bot>,
    running: AtomicBool,
    /// Why it was asked to stop (first reason wins). Ends the whole run.
    stop_reason: Mutex<Option<String>>,
    /// Whether that first reason was the owner's own Stop.
    owner_stop: AtomicBool,
    lines: Mutex<VecDeque<String>>,
    started: Instant,
    /// How it ended: the state, the reason and how long it took.
    ended: Mutex<Option<(SkuaRunState, String, Duration)>>,
    log: Mutex<RunLog>,
    /// Who the player was at the start, to cut from the log and the end reason.
    scrub: Scrubber,
    event_sub: Mutex<Option<u64>>,
    caches: Arc<CompileCaches>,
    /// The run's record, and the tab parts that end it (they outlive a closed tab).
    record: Arc<ActiveRun>,
    run_tab: RunTab,
    proc: Mutex<Arc<Proc>>,
    /// What the owner started, and what was approved then.
    start: SkuaStart,
    approved: CsRecord,
    /// Whether scripts needed approval when it started (`gate::asks`). Its restarts follow that.
    asked: bool,
    /// The run's rights, for this character only. Every helper of the run shares it.
    permit: Arc<Permit>,
    /// The "log in again" box, which the owner can turn off while it runs.
    relogin: AtomicBool,
    waits_on_purpose: bool,
    restarts: AtomicU32,
    stuck_restarts: AtomicU32,
    /// Between helpers, what the run is doing.
    phase: Mutex<Option<SkuaRunState>>,
    /// What its outgoing messages may have done to the owner's items.
    items: Arc<changes::ItemWatch>,
}

impl Run {
    /// A line from BeastQuest itself: the Scripts window and the tab's Script log.
    fn log(&self, line: impl Into<String>) {
        let line = line.into();
        self.keep(&line);
        self.to_script_log(&line);
        self.panel(line);
    }

    /// Adds a line to this run's own log, stamped with the time since the start.
    fn keep(&self, line: &str) {
        let line = self.scrub.clean(line, MAX_LINE_CHARS);
        self.log.lock().push(self.started.elapsed(), &line);
    }

    /// For the Scripts window and the Script log, not the run's own log.
    fn brief(&self, line: String) {
        self.to_script_log(&line);
        self.panel(line);
    }

    fn to_script_log(&self, line: &str) {
        if let Some(bot) = self.bot.upgrade() {
            bot.logs.push_script(format!("[C# {}] {line}", self.script));
        }
    }

    /// A line of the helper's output: the Scripts window always, the Script log only if the
    /// connection never comes up (otherwise its log notes already carry it).
    fn output(&self, proc: &Proc, line: String) {
        if !proc.signals.connected.load(Ordering::Acquire) {
            let mut held = proc.unconnected.lock();
            if held.len() < MAX_UNCONNECTED_LINES {
                held.push(line.clone());
            }
        }
        self.panel(line);
    }

    /// Called once the helper ended.
    fn flush_unconnected(&self, proc: &Proc) {
        if proc.signals.connected.load(Ordering::Acquire) {
            return;
        }
        let held = std::mem::take(&mut *proc.unconnected.lock());
        if !held.is_empty() {
            self.to_script_log("The helper never connected to BeastQuest. Its output:");
        }
        for line in held {
            self.to_script_log(&line);
        }
    }

    /// A line for the Scripts window only.
    fn panel(&self, line: String) {
        let mut lines = self.lines.lock();
        if lines.len() >= MAX_RUN_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    fn current(&self) -> Arc<Proc> {
        self.proc.lock().clone()
    }

    /// Ends the whole run: the helper is killed `after` from now unless an earlier deadline is
    /// already set, and nothing logs in or starts over afterwards.
    ///
    /// `by_owner` is decided by the app, never read from a reason a client sent.
    fn arm_kill(&self, after: Duration, reason: &str, by_owner: bool) {
        if !self.running.load(Ordering::Acquire) {
            return;
        }
        {
            let mut r = self.stop_reason.lock();
            if r.is_none() {
                self.owner_stop.store(by_owner, Ordering::Release);
                *r = Some(self.scrub.clean(reason, MAX_LINE_CHARS));
            }
        }
        self.current().kill_within(after);
    }

    /// After a helper is reaped: its last output.
    fn drain(&self, proc: &Proc) {
        // Let the output readers finish so the last lines come before the summary.
        let readers = std::mem::take(&mut *proc.readers.lock());
        let until = Instant::now() + Duration::from_secs(1);
        while readers.iter().any(|h| !h.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.flush_unconnected(proc);
        let shown = proc.compile_errors.load(Ordering::Acquire);
        // These two are about the shorter views only: the run's own log has every line.
        if shown > MAX_COMPILE_ERRORS {
            self.brief(format!("... and {} more compile errors.", shown - MAX_COMPILE_ERRORS));
        }
        let out = proc.output_lines.load(Ordering::Acquire);
        if out > MAX_OUTPUT_LINES {
            self.brief(format!("... {} more output lines were not shown.", out - MAX_OUTPUT_LINES));
        }
    }

    /// The run folder holds the snapshot of the approved files, which the compile step reads;
    /// it removes the folder when it is done.
    fn clean_up(&self, proc: &Proc, status: Option<ExitStatus>) {
        match proc.compile_step.lock().take() {
            Some(step) if fills_cache_after(status) => self.caches.fill(step),
            _ => {
                let _ = std::fs::remove_dir_all(&proc.tmp_dir);
            }
        }
    }

    /// The run is over: how it ended and the clean-up. `own` is a reason the helper's exit does
    /// not say.
    fn finish(&self, proc: &Proc, status: Option<ExitStatus>, own: Option<(RunOutcome, String)>) {
        self.permit.end();
        let reason = self.stop_reason.lock().clone();
        let killed = proc.killed.load(Ordering::Acquire);
        // The script's own error, in the panel and in the run record. A stop noted earlier stays.
        let failure = status.and_then(|s| s.code()).and_then(|code| proc.failure.lock().reason(code));
        if let Some((outcome, why)) = &own {
            self.record.note_end(*outcome, why.clone());
        } else if let Some(why) = &failure {
            self.record.note_end(RunOutcome::Error, why.clone());
        }
        let (outcome, described) = cs_outcome(status, killed, reason.as_deref());
        let (state, why) = match own {
            Some((_, why)) => (SkuaRunState::Failed, why),
            None => (end_state(outcome, reason.is_some()), failure.unwrap_or(described)),
        };
        let by_owner = state == SkuaRunState::Stopped && self.owner_stop.load(Ordering::Acquire);
        let shown_why = if by_owner { "You pressed Stop.".to_string() } else { self.scrub.clean(&why, MAX_LINE_CHARS) };
        *self.ended.lock() = Some((state, shown_why, self.started.elapsed()));
        self.log(why);
        if let Some(bot) = self.bot.upgrade() {
            if let Some(id) = self.event_sub.lock().take() {
                bot.events.unsubscribe(id);
            }
            // The script's drop list ends with it (nothing else runs on the tab meanwhile).
            let _ = bot.drop_governor.set_script_filter(None);
            bot.capture.set_outgoing_watch(None);
        }
        self.items.disarm();
        // Recorded before the tab is free for the next start.
        end_cs_record(&self.run_tab, &self.record, &self.bot, status, killed, reason.as_deref());
        self.clean_up(proc, status);
        self.running.store(false, Ordering::Release);
    }

    fn report(&self) -> SkuaRunReport {
        let (state, reason, elapsed) = match self.ended.lock().as_ref() {
            Some((state, reason, took)) => (*state, Some(reason.clone()), *took),
            None => {
                let compiled = self.current().signals.running.load(Ordering::Acquire);
                let state = match *self.phase.lock() {
                    Some(SkuaRunState::LoggingInAgain) => SkuaRunState::LoggingInAgain,
                    Some(state) if !compiled => state,
                    _ if compiled => SkuaRunState::Running,
                    _ => SkuaRunState::Compiling,
                };
                (state, None, self.started.elapsed())
            }
        };
        let relogin = self.running.load(Ordering::Acquire).then(|| skua::SkuaRelogin {
            path: self.start.path.clone(),
            on: self.relogin.load(Ordering::Acquire),
            open: self.start.relogin,
        });
        SkuaRunReport { script: self.script.clone(), state, elapsed, reason, relogin }
    }

    fn status(&self) -> SkuaRunStatus {
        SkuaRunStatus {
            script: self.script.clone(),
            path: Some(self.start.path.clone()),
            running: self.running.load(Ordering::Acquire),
            lines: self.lines.lock().iter().cloned().collect(),
        }
    }
}

impl Proc {
    fn kill_within(&self, after: Duration) {
        let after = if self.signals.running.load(Ordering::Acquire) { after } else { after.min(COMPILE_STOP_GRACE) };
        let at = Instant::now() + after;
        let mut k = self.kill_at.lock();
        if k.is_none_or(|t| at < t) {
            *k = Some(at);
        }
    }

    /// Notes every process below the helper that is alive now.
    fn track_descendants(&self) {
        let mut known = self.descendants.lock();
        let mut queue = vec![self.pid];
        while let Some(parent) = queue.pop() {
            for child in proc::children(parent) {
                if known.len() >= 512 || known.iter().any(|(p, _)| *p == child) {
                    continue;
                }
                if let Some(start) = proc::start_time(child) {
                    known.push((child, start));
                    queue.push(child);
                }
            }
        }
    }

    /// Reaps the helper, which has ended or was just killed.
    fn reap(&self, child: &mut Child) -> Option<ExitStatus> {
        let mut reaped = self.reaped.lock();
        let status = child.wait().ok();
        *reaped = true;
        status
    }

    /// Kills the helper from outside its watcher thread, unless that already happened.
    fn end_now(&self) {
        let reaped = self.reaped.lock();
        if !*reaped && !self.killed.swap(true, Ordering::AcqRel) {
            self.kill_everything(true);
        }
    }

    /// Kills the helper by id (while it is not reaped yet), its process group, and every
    /// process below it that BeastQuest saw and that is still the same process.
    fn kill_everything(&self, leader_unreaped: bool) {
        if self.pid <= 0 {
            return;
        }
        // SAFETY: kill and killpg only send signals. The leader is unreaped, so its id (and the
        // group id, which is the same number) cannot belong to another process.
        unsafe {
            if leader_unreaped {
                libc::kill(self.pid, libc::SIGKILL);
            }
            libc::killpg(self.pid, libc::SIGKILL);
        }
        for (pid, start) in self.descendants.lock().iter() {
            if proc::start_time(*pid) == Some(*start) {
                // SAFETY: the start time matches, so this is the process that was seen.
                unsafe {
                    libc::kill(*pid, libc::SIGKILL);
                }
            }
        }
    }
}

/// One run's own log.
#[derive(Default)]
struct RunLog {
    lines: VecDeque<String>,
    dropped: usize,
}

impl RunLog {
    fn push(&mut self, at: Duration, line: &str) {
        if self.lines.len() >= MAX_RUN_LOG_LINES {
            self.lines.pop_front();
            self.dropped += 1;
        }
        let s = at.as_secs();
        self.lines.push_back(format!("{:02}:{:02}:{:02}  {line}", s / 3600, s / 60 % 60, s % 60));
    }

    fn lines(&self) -> Vec<String> {
        let dropped = (self.dropped > 0).then(|| format!("... {} earlier lines were dropped.", self.dropped));
        dropped.into_iter().chain(self.lines.iter().cloned()).collect()
    }
}

/// The state an ended run shows. Only a clean exit nobody asked for reads as finished.
fn end_state(outcome: RunOutcome, asked_to_stop: bool) -> SkuaRunState {
    match outcome {
        RunOutcome::StoppedByOwner => SkuaRunState::Stopped,
        RunOutcome::Finished if asked_to_stop => SkuaRunState::Stopped,
        RunOutcome::Finished => SkuaRunState::Finished,
        _ => SkuaRunState::Failed,
    }
}

// Save All Logs reads the tabs on every system; it lives where Windows builds it too.
pub use super::log_export::{LogSnapshot, TabLog, tab_logs};

/// The desktop app's launcher (installed with `skua::install_launcher`).
pub struct HelperLauncher {
    server: Weak<ControlServer>,
    registry: Arc<TabRegistry>,
    config: LauncherConfig,
    /// Per tab, the running or last finished run.
    runs: Mutex<HashMap<u64, Arc<Run>>>,
    watch_id: Mutex<Option<u64>>,
    caches: Arc<CompileCaches>,
    /// Per tab, its automatic starts over.
    history: Mutex<HashMap<u64, restart::TabHistory>>,
    /// Itself, for each run's thread.
    me: Weak<HelperLauncher>,
    /// One start at a time, from the sweep of old temp folders until the new run is registered.
    starting: Mutex<()>,
    /// The options readers now running. Closed when the app quits.
    readers: options::Readers,
    // The type is written out once, where it is used; an alias would only move it.
    #[allow(clippy::type_complexity)]
    #[cfg(test)]
    hook: Mutex<Option<Arc<dyn Fn(&HelperLauncher, &'static str) + Send + Sync>>>,
}

impl HelperLauncher {
    pub fn new(server: &Arc<ControlServer>, config: LauncherConfig) -> Arc<Self> {
        let registry = server.host().registry.clone();
        super::log_export::register_tabs(&registry);
        let launcher = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            starting: Default::default(),
            readers: Default::default(),
            #[cfg(test)]
            hook: Default::default(),
            history: Default::default(),
            server: Arc::downgrade(server),
            registry: registry.clone(),
            caches: CompileCaches::new(config.base_dir.join(HELPER_CACHE_ROOT)),
            config,
            runs: Mutex::new(HashMap::new()),
            watch_id: Mutex::new(None),
        });
        let weak = Arc::downgrade(&launcher);
        // Runs on the main thread when a tab closes: only arms a deadline.
        let id = registry.watch(Arc::new(move |change: &TabChange| {
            if let (TabChange::Removed(tab), Some(l)) = (change, weak.upgrade()) {
                l.on_tab_closed(*tab);
            }
        }));
        *launcher.watch_id.lock() = Some(id);
        launcher
    }

    fn tab_of(&self, bot: &Arc<Bot>) -> Option<u64> {
        self.registry
            .all()
            .into_iter()
            .find(|(_, b)| Arc::ptr_eq(b, bot))
            .map(|(t, _)| t)
    }

    /// The current or last run of the tab `bot` belongs to.
    fn run_of(&self, bot: &Bot) -> Option<Arc<Run>> {
        let (tab, _) = self.registry.all().into_iter().find(|(_, b)| std::ptr::eq(Arc::as_ptr(b), bot))?;
        self.runs.lock().get(&tab).cloned()
    }

    fn running_on(&self, tab: u64) -> Option<Arc<Run>> {
        self.runs
            .lock()
            .get(&tab)
            .filter(|r| r.running.load(Ordering::Acquire))
            .cloned()
    }

    fn on_tab_closed(&self, tab: u64) {
        if let Some(run) = self.running_on(tab) {
            run.record.note_end(RunOutcome::StoppedByOwner, "The tab was closed.");
            run.arm_kill(self.config.tab_close_grace, "its tab was closed", false);
        }
    }

    /// Whether any helper is still running.
    pub fn any_running(&self) -> bool {
        self.runs.lock().values().any(|r| r.running.load(Ordering::Acquire))
    }

    /// Ends every helper: each gets a `stop`, then the quit grace, then a kill. Waits until they
    /// have ended, at most the quit grace plus one second. Options readers have nothing to save, so
    /// they are killed at once, and nothing new starts from here on.
    pub fn shutdown(&self) {
        self.readers.close();
        // A start that is already past its check registers its run first, so it is stopped below.
        drop(self.starting.try_lock_for(Duration::from_secs(1)));
        let runs: Vec<Arc<Run>> = self.runs.lock().values().cloned().collect();
        for run in runs.iter().filter(|r| r.running.load(Ordering::Acquire)) {
            run.record.note_end(RunOutcome::StoppedByOwner, "BeastQuest was closed.");
            run.arm_kill(self.config.quit_grace, "BeastQuest is closing", false);
            if let Some(bot) = run.bot.upgrade() {
                bot.request_script_stop("BeastQuest is closing");
            }
        }
        let deadline = Instant::now() + self.config.quit_grace + Duration::from_secs(1);
        while self.any_running() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        // A watcher that hangs cannot end its helper, so what is left is ended from here.
        for run in runs.iter().filter(|r| r.running.load(Ordering::Acquire)) {
            let proc = run.current();
            if let Some(server) = run.server.upgrade() {
                server.close_helper_connections(run.tab);
            }
            proc.end_now();
        }
        self.readers.wait_ended(Duration::from_secs(1));
        self.caches.shutdown(Duration::from_secs(1));
        if let Some(id) = self.watch_id.lock().take() {
            self.registry.unwatch(id);
        }
    }

    /// Everything a start needs, checked: the tab, the approval of what will run, the scripts
    /// root, the helper command and the sandbox.
    fn checked_start(&self, bot: &Arc<Bot>, start: &SkuaStart) -> Result<Checked, String> {
        let name = skua::file_name(&start.path);
        let tab = self
            .tab_of(bot)
            .ok_or_else(|| format!("{name} not started: this tab is not ready yet."))?;
        if let Some(run) = self.running_on(tab) {
            return Err(format!(
                "{name} not started: {} is already running on this tab. Stop it first.",
                run.script
            ));
        }
        if bot.runner.is_running() {
            return Err(format!("{name} not started: a bot is running on this tab. Stop it first."));
        }
        if !bot.is_logged_in() {
            return Err(format!("{name} not started: log in first."));
        }
        let mut checked = self.verify(start)?;
        checked.tab = tab;
        Ok(checked)
    }

    /// The file is still what was approved, and the helper can be run.
    fn verify(&self, start: &SkuaStart) -> Result<Checked, String> {
        let name = skua::file_name(&start.path);
        let approval = skua::cs_approval(&start.path, &self.config.library_root)
            .map_err(|e| format!("{name} not started: {e}"))?;
        if !approval.key.eq_ignore_ascii_case(&start.sha256) {
            let since = if gate::asks() { "since you approved it" } else { "since it was read" };
            return Err(format!(
                "{name} not started: the file or one it includes changed {since}. Select it again to see the new version."
            ));
        }
        helper_sandbox::available(&self.config.sandbox_exec).map_err(|e| format!("{name} not started: {e}"))?;
        let command = (self.config.resolve)().map_err(|e| format!("{name} not started: {e}"))?;
        if !command.program.is_absolute() {
            return Err(format!("{name} not started: the C# helper's program is not a full path."));
        }
        Ok(Checked {
            tab: 0,
            key: approval.key.clone(),
            approval,
            command,
        })
    }

    /// Both launches enter the same deny-by-default sandbox. Only a run
    /// receives a control socket, from launch_helper_watched after this.
    fn sandboxed(&self, command: &HelperCommand, profile: &str, dirs: &HelperDirs) -> Result<Command, String> {
        let mut cmd = Command::new(&self.config.sandbox_exec);
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        cmd.arg("-p").arg(profile).arg(&command.program).args(&command.args);
        helper_env(&mut cmd, &dirs.home, &dirs.tmp, command);
        cmd.current_dir(&dirs.work).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        helper_sandbox::configure(&mut cmd, profile, command)?;
        Ok(cmd)
    }

    /// Starts one helper for `start` on `tab`.
    /// The caller holds `starting` until the helper is registered, or another tab's start would
    /// sweep its folder away. `still` is asked right before the process starts.
    // Each argument is a separate input; a struct would only rename them.
    #[allow(clippy::too_many_arguments)]
    fn spawn(
        &self,
        bot: &Arc<Bot>,
        checked: Checked,
        tab: u64,
        start: &SkuaStart,
        may_trade: bool,
        permit: &Arc<Permit>,
        still: &dyn Fn() -> bool,
    ) -> Result<(Arc<Proc>, Child), String> {
        let name = skua::file_name(&start.path);
        let server = self
            .server
            .upgrade()
            .ok_or_else(|| format!("{name} not started: BeastQuest's control server is not running."))?;
        let mut live: Vec<PathBuf> = self
            .runs
            .lock()
            .values()
            .filter(|r| r.running.load(Ordering::Acquire))
            .map(|r| r.current().tmp_dir.clone())
            .collect();
        live.extend(self.caches.held_run_dirs());
        self.caches.prepare().map_err(|e| format!("{name} not started: {e}"))?;
        let cache_dir = self.caches.dir_for(&checked.key);
        let relative = options::library_path(&self.config.library_root, &start.path)?;
        let dirs = HelperDirs::prepare(&self.config.base_dir, tab, &checked.key, &relative, Some(&live))
            .map_err(|e| format!("{name} not started: {e}"))?;
        // The helper compiles the bytes the approval hashed, from a folder it cannot write.
        let script_path = checked.approval.write_snapshot(&dirs.src).map_err(|e| {
            dirs.remove_tmp();
            format!("{name} not started: {e}")
        })?;
        let profile = dirs.profile(&checked.command, &cache_dir, true)
        .map_err(|e| {
            dirs.remove_tmp();
            format!("{name} not started: {e}")
        })?;

        let mut cmd = self.sandboxed(&checked.command, &profile, &dirs).inspect_err(|_| dirs.remove_tmp())?;
        cmd.arg(&script_path)
            .arg("--scripts-root")
            .arg(&dirs.src)
            .arg("--data-dir")
            .arg(&dirs.data)
            .arg("--options-dir")
            .arg(&dirs.options)
            // Always given: without it the helper reads a cache under its home, which the
            // script can write.
            .arg("--cache-dir")
            .arg(&cache_dir)
            .arg("--quiet");
        if let Some(percent) = start.rest_below {
            cmd.arg("--rest-below").arg(percent.to_string());
        }

        let caps = helper_caps(may_trade, start.hold_back);
        self.at("before_start");
        // Compiling takes a while: a bot may have started on this tab meanwhile.
        if bot.runner.is_running() {
            dirs.remove_tmp();
            return Err(format!("{name} not started: a bot is running on this tab. Stop it first."));
        }
        if !still() {
            dirs.remove_tmp();
            return Err(format!("{name} not started."));
        }
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let (parent, lifetime) = std::sync::mpsc::channel::<()>();
        let permit = permit.clone();
        let launch = move || server.launch_helper_watched(cmd, tab, caps, Some(permit));
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let launched = (|| {
            // A UI or control worker can return immediately after Start. Keep
            // the actual parent alive until this Proc is released.
            let (tx, rx) = std::sync::mpsc::sync_channel(0);
            std::thread::Builder::new().name("skua-parent".into()).spawn(move || {
                if tx.send(launch()).is_ok() { let _ = lifetime.recv(); }
            })?;
            rx.recv().map_err(|_| std::io::Error::other("the helper's parent ended"))?
        })();
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        let launched = launch();
        let (child, signals) = launched.map_err(|e| {
            dirs.remove_tmp();
            format!("{name} not started: the C# helper could not be launched ({e}).")
        })?;
        let proc = Arc::new(Proc {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            _parent: parent,
            pid: i32::try_from(child.id()).unwrap_or(0),
            descendants: Mutex::new(Vec::new()),
            kill_at: Mutex::new(None),
            killed: AtomicBool::new(false),
            reaped: Mutex::new(false),
            signals,
            unconnected: Mutex::new(Vec::new()),
            output_lines: AtomicUsize::new(0),
            compile_errors: AtomicUsize::new(0),
            failure: Mutex::new(Failure::default()),
            readers: Mutex::new(Vec::new()),
            compile_step: Mutex::new(Some(CompileStep {
                key: checked.key,
                sandbox_exec: self.config.sandbox_exec.clone(),
                command: checked.command,
                script: script_path,
                src: dirs.src.clone(),
                run_dir: dirs.run.clone(),
                bot: Arc::downgrade(bot),
            })),
            tmp_dir: dirs.run,
            why: Mutex::new(None),
            slept: Mutex::new(Vec::new()),
        });
        Ok((proc, child))
    }

    /// `still` is asked right before the helper starts, and again once a stop can reach it.
    fn launch(&self, bot: &Arc<Bot>, start: &SkuaStart, origin: RunOrigin, still: &dyn Fn() -> bool) -> Result<String, String> {
        let name = skua::file_name(&start.path);
        // Drawn before the approval is read: one taken back from here on refuses the start.
        let ticket = permit::ticket();
        let checked = self.checked_start(bot, start)?;
        let tab = checked.tab;
        let server = self
            .server
            .upgrade()
            .ok_or_else(|| format!("{name} not started: BeastQuest's control server is not running."))?;
        let approved = checked.approval.record();
        let asked = gate::asks();

        // The watcher exists before the helper does, so a helper is never left unwatched.
        let (child_tx, child_rx) = std::sync::mpsc::channel::<(Arc<Run>, Arc<Proc>, Child)>();
        let me = self.me.clone();
        std::thread::Builder::new()
            .name("skua-helper-watch".into())
            .spawn(move || {
                if let Ok((run, proc, child)) = child_rx.recv() {
                    restart::watch(me, run, proc, child);
                }
            })
            .map_err(|e| format!("{name} not started: no thread to watch it ({e})."))?;

        // Armed before the helper can send anything.
        let items = Arc::new(changes::ItemWatch::default());
        // Only a balance read while logged in and loaded counts (a logged-out game reports 0).
        items.arm(bot.read_player(|player| (player.logged_in && player.loaded).then_some(player.coins)));
        let noted = Arc::clone(&items);
        let noted_bot = Arc::downgrade(bot);
        bot.capture.set_outgoing_watch(Some(Arc::new(move |data: &[u8]| {
            if let Some(bot) = noted_bot.upgrade() {
                noted.note(data, &bot.state);
            }
        })));
        bot.relogin.begin_run(bot);
        let waits_on_purpose = crate::script_library::state::ScriptsState::load(&bot.scripts_state_path())
            .is_ok_and(|s| s.waits_on_purpose(&approved.key));
        let starting = self.starting.lock();
        if self.readers.is_closed() {
            return Err(format!("{name} not started: BeastQuest is closing."));
        }
        let permit = cs_permit(bot, ticket, tab, start, &approved).map_err(|e| format!("{name} not started: {e}"))?;
        let (proc, child) = self.spawn(bot, checked, tab, start, start.may_trade, &permit, still).inspect_err(|_| permit.end())?;
        let record = begin_cs_record(bot, cs_run_start(bot, origin, start, &self.config));
        let run = Arc::new(Run {
            script: name.clone(),
            tab,
            server: Arc::downgrade(&server),
            bot: Arc::downgrade(bot),
            running: AtomicBool::new(true),
            stop_reason: Mutex::new(None),
            owner_stop: AtomicBool::new(false),
            lines: Mutex::new(VecDeque::new()),
            started: Instant::now(),
            ended: Mutex::new(None),
            log: Mutex::new(RunLog::default()),
            scrub: record.scrubber(),
            event_sub: Mutex::new(None),
            caches: Arc::clone(&self.caches),
            record,
            run_tab: RunTab::of(bot),
            proc: Mutex::new(Arc::clone(&proc)),
            start: start.clone(),
            approved,
            asked,
            permit,
            relogin: AtomicBool::new(start.relogin),
            waits_on_purpose,
            restarts: AtomicU32::new(0),
            stuck_restarts: AtomicU32::new(0),
            phase: Mutex::new(None),
            items,
        });
        // The owner's Stop (top bar, Bot window, script.stop) arrives as this event; deaths are
        // counted for the run's record from the game's own death messages.
        let weak_run = Arc::downgrade(&run);
        let grace = self.config.stop_grace;
        let sub = bot.events.subscribe(
            EventKind::ScriptStopRequested.bit() | EventKind::PlayerDied.bit(),
            Arc::new(move |ev: &BotEvent| {
                let Some(r) = weak_run.upgrade() else { return };
                if ev.kind == EventKind::PlayerDied {
                    r.record.note_death();
                    return;
                }
                let why = ev.data.get("reason").and_then(|v| v.as_str()).unwrap_or("Stop was pressed");
                // Who asked is set by the app: a client can put any words in its reason.
                let by = ev.data.get("by").and_then(|v| v.as_str());
                if by != Some("restart") {
                    r.arm_kill(grace, why, by.is_none() && why.starts_with(OWNER_STOP));
                }
            }),
        );
        *run.event_sub.lock() = Some(sub);
        self.at("registering");
        self.runs.lock().insert(tab, run.clone());
        drop(starting);

        let trade = if start.hold_back != Rights::NONE {
            held_back_words(start)
        } else if start.may_trade {
            if asked {
                "It may buy, sell and use the bank (your grant)."
            } else {
                "It may buy, sell and use the bank."
            }
        } else {
            "Its buy, sell, shop and bank commands are off, but it may send raw game messages, which can do the same."
        };
        run.log("Starting the script.");
        run.log(trade);
        // A stop that came before the run was registered reached nothing.
        if !still() {
            self.stop(bot, OWNER_STOP);
        }
        read_from(&run, &proc, child, |child| {
            if let Err(std::sync::mpsc::SendError((run, proc, mut child))) = child_tx.send((run.clone(), proc.clone(), child)) {
                // The watcher is gone (it cannot be, it only waits for this): end and reap here.
                proc.kill_everything(true);
                let status = proc.reap(&mut child);
                run.finish(&proc, status, None);
                return Err(format!("{name} could not be watched and was ended."));
            }
            Ok(format!("Started {name}."))
        })
    }
}

/// What a helper may do: the capabilities every script gets, and the owner's trade grant, less
/// what this run goes without.
fn helper_caps(may_trade: bool, hold_back: Rights) -> Caps {
    let mut caps = Caps::helper_default();
    for (cap, right, granted) in [
        (Cap::PacketSend, Right::Packets, true),
        (Cap::Shop, Right::Shop, may_trade),
        (Cap::Trade, Right::Trade, may_trade),
        (Cap::Bank, Right::Bank, may_trade),
    ] {
        if granted && !hold_back.has(right) {
            caps = caps.with(cap);
        }
    }
    caps
}

/// The log line of a run that goes without some rights.
fn held_back_words(start: &SkuaStart) -> &'static str {
    let without = |right| start.hold_back.has(right);
    if [Right::Shop, Right::Trade, Right::Bank].into_iter().all(|r| without(r) || !start.may_trade) {
        if without(Right::Packets) {
            "It may not buy, sell, use the bank or send raw game messages in this run."
        } else {
            "It may not buy, sell or use the bank in this run, but it may send raw game messages, which can do the same."
        }
    } else {
        "Some of what you allowed this script is off in this run."
    }
}

/// Starts the threads that read a helper's output, then hands the child on.
fn read_from<T>(run: &Arc<Run>, proc: &Arc<Proc>, mut child: Child, then: impl FnOnce(Child) -> T) -> T {
    let readers: Vec<std::thread::JoinHandle<()>> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .filter_map(|stream| {
        let (r, p) = (run.clone(), proc.clone());
        std::thread::Builder::new()
            .name("skua-helper-output".into())
            .spawn(move || read_output(&r, &p, stream))
            .ok()
    })
    .collect();
    *proc.readers.lock() = readers;
    then(child)
}

/// What a C# run's record knows at its start. The name is the file's name; its folder, the
/// library and the helper's folders are cut from every text of the record.
pub(crate) fn cs_run_start(bot: &Bot, origin: RunOrigin, start: &SkuaStart, config: &LauncherConfig) -> RunStart {
    let mut scrub = Scrubber::for_bot(bot);
    scrub.add_path(&start.path);
    if let Some(dir) = start.path.parent() {
        scrub.add_path(dir);
    }
    scrub.add_path(&config.library_root);
    scrub.add_path(&config.base_dir);
    RunStart {
        origin,
        kind: RunKind::SkuaCs,
        account: crate::engine::run_record::bot_account_hash(bot),
        name: skua::file_name(&start.path),
        approval_key: Some(start.sha256.clone()),
        steps: None,
        kills: bot.state.kill_count(),
        drops: bot.state.drop_count(),
        scrub,
    }
}

/// The rights of one C# run: what the owner ticked, on the character logged in now.
fn cs_permit(bot: &Bot, ticket: Ticket, tab: u64, start: &SkuaStart, approved: &CsRecord) -> Result<Arc<Permit>, Denied> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut rights = Rights::of(&[Right::Packets, Right::Login]);
    if start.may_trade {
        rights = rights.with(Right::Shop).with(Right::Trade).with(Right::Bank);
    }
    for right in Right::ALL {
        if start.hold_back.has(right) {
            rights = rights.without(right);
        }
    }
    Permit::issue(Issue {
        ticket,
        run_id: &format!("cs:{tab}:{}", NEXT.fetch_add(1, Ordering::Relaxed)),
        keys: &[&approved.key, &approved.main_sha256],
        account: Some(&bot.state.username_lower()),
        by: IssuedBy::Owner,
        rights,
    })
}

/// Starts a C# run's record and sends its `bot.started` (built only when someone listens).
pub(crate) fn begin_cs_record(bot: &Bot, start: RunStart) -> Arc<ActiveRun> {
    let record = bot.runner.begin_run(bot, start);
    bot.events.publish(EventKind::BotStarted, || record.started_payload());
    record
}

/// Ends a C# run's record once with the outcome its exit says, unless a stop path noted one
/// first (the owner's Stop, the tab closing, the app quitting, game staff). The tab may be gone.
pub(crate) fn end_cs_record(
    run_tab: &RunTab,
    record: &Arc<ActiveRun>,
    bot: &Weak<Bot>,
    status: Option<ExitStatus>,
    killed: bool,
    stop_reason: Option<&str>,
) {
    let end_scrub = bot.upgrade().map(|b| Scrubber::for_bot(&b)).unwrap_or_default();
    run_tab.close(record, cs_outcome(status, killed, stop_reason), end_scrub, false);
}

/// How a C# run ended, from the helper's exit (codes from skua-runner's `--help`) and whether
/// it was asked to stop. The reason is the same plain words the Scripts window shows.
pub fn cs_outcome(status: Option<ExitStatus>, killed: bool, stop_reason: Option<&str>) -> (RunOutcome, String) {
    let reason = describe_exit(status, killed, stop_reason);
    let outcome = match status {
        None => RunOutcome::Error,
        Some(s) if s.signal().is_some() => {
            if killed {
                RunOutcome::StoppedByOwner
            } else {
                RunOutcome::Error
            }
        }
        Some(s) => match s.code() {
            Some(0) => RunOutcome::Finished,
            Some(3) if stop_reason.is_some() => RunOutcome::StoppedByOwner,
            Some(5 | 6) => RunOutcome::StoppedByOwner,
            // The helper's network guard or its sandbox check ended it: BeastQuest's rules.
            Some(7 | 8) => RunOutcome::StoppedByRule,
            // 1 (the script's own error), 2 (did not compile), 3 (lost its connection),
            // 4 (refused its options) and anything unknown.
            _ => RunOutcome::Error,
        },
    };
    (outcome, reason)
}

/// What `checked_start` hands to `launch`.
struct Checked {
    tab: u64,
    key: String,
    /// What was approved, with the bytes that were read and hashed.
    approval: skua::CsApproval,
    command: HelperCommand,
}

impl SkuaLauncher for HelperLauncher {
    fn options(&self, bot: &Bot, path: &Path, key: &str, set: Option<&skua::OptionValues>) -> Result<skua::OptionsForm, String> {
        self.script_options(bot, path, key, set)
    }

    fn start(&self, bot: &Arc<Bot>, start: &SkuaStart) -> Result<String, String> {
        self.start_from(bot, start, RunOrigin::Owner)
    }

    fn start_from(&self, bot: &Arc<Bot>, start: &SkuaStart, origin: RunOrigin) -> Result<String, String> {
        self.start_wanted(bot, start, origin, &|| true)
    }

    fn start_wanted(&self, bot: &Arc<Bot>, start: &SkuaStart, origin: RunOrigin, still: &dyn Fn() -> bool) -> Result<String, String> {
        let result = self.launch(bot, start, origin, still);
        if let Err(e) = &result {
            bot.logs.push_script(format!("[C#] {e}"));
            bot.runner.refuse_start(bot, cs_run_start(bot, origin, start, &self.config), e.clone());
        }
        result
    }

    fn stop(&self, bot: &Arc<Bot>, reason: &str) -> bool {
        let Some(tab) = self.tab_of(bot) else {
            return false;
        };
        let Some(run) = self.running_on(tab) else {
            return false;
        };
        run.record
            .note_end(RunOutcome::StoppedByOwner, format!("{}.", reason.trim().trim_end_matches('.')));
        run.arm_kill(self.config.stop_grace, reason, reason.starts_with(OWNER_STOP));
        // Sends the `stop` frame to the helper's connection (and ends its blocking calls).
        bot.request_script_stop(reason);
        true
    }

    fn set_relogin(&self, bot: &Arc<Bot>, path: &Path, on: bool) {
        let Some(run) = self.tab_of(bot).and_then(|tab| self.running_on(tab)) else { return };
        if run.start.path == path {
            // Only what the run was started with can come back on.
            run.relogin.store(on && run.start.relogin, Ordering::Release);
        }
    }

    fn status(&self, bot: &Arc<Bot>) -> Option<SkuaRunStatus> {
        let tab = self.tab_of(bot)?;
        self.runs.lock().get(&tab).map(|r| r.status())
    }

    fn report(&self, bot: &Bot) -> Option<SkuaRunReport> {
        self.run_of(bot).map(|r| r.report())
    }

    fn run_log(&self, bot: &Bot) -> Option<Vec<String>> {
        self.run_of(bot).map(|r| r.log.lock().lines())
    }
}

#[cfg(not(test))]
impl HelperLauncher {
    fn at(&self, _stage: &'static str) {}
}

#[cfg(test)]
impl HelperLauncher {
    /// Lets a test act at a named point of a start.
    fn at(&self, stage: &'static str) {
        let hook = self.hook.lock().clone();
        if let Some(hook) = hook {
            hook(self, stage);
        }
    }
}

impl Drop for HelperLauncher {
    fn drop(&mut self) {
        if let Some(id) = self.watch_id.lock().take() {
            self.registry.unwatch(id);
        }
    }
}

/// The folder in the data folder where the helper caches compiled scripts.
/// The app-owned compile caches, one folder per approval key, under the base folder.
const HELPER_CACHE_ROOT: &str = "cache";
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
const HELPER_CACHE_DIR: &str = "cache";

/// The helper's folders: `options` (by library path), `data`, `home` and `work` of its own per script
/// (by approval key), and per run a folder holding `tmp` (its temp folder) and `src` (the
/// approved bytes it compiles, read only to it). All mode 0700.
struct HelperDirs {
    options: PathBuf,
    data: PathBuf,
    home: PathBuf,
    work: PathBuf,
    run: PathBuf,
    tmp: PathBuf,
    src: PathBuf,
}

impl HelperDirs {
    /// Makes the folders, and removes temp folders left by runs that are not running (a crash
    /// or a force quit never reached their clean-up). `live` are the running runs' temp folders.
    fn prepare(base: &Path, tab: u64, key: &str, relative: &str, live: Option<&[PathBuf]>) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let short: String = key.chars().filter(char::is_ascii_hexdigit).take(16).collect();
        if short.len() < 16 {
            return Err("the approval key is not a hash".into());
        }
        let own = base.join("scripts").join(short);
        // Options jobs are independent of the run watcher and its stale-run sweep.
        let tmp_root = base.join(if live.is_some() { "tmp" } else { "option-jobs" });
        let run = tmp_root.join(format!("tab{tab}-{nanos}"));
        let dirs = Self {
            options: base.join("options").join(options::path_key(relative)),
            data: own.join("data"),
            home: own.join("home"),
            work: own.join("work"),
            tmp: run.join("tmp"),
            src: run.join("src"),
            run,
        };
        for d in [base, &base.join("scripts"), &own, &dirs.data, &dirs.home, &dirs.work, &tmp_root] {
            private_dir(d)?;
        }
        // The helper's own compile cache in its data folder: a script could have written it, so
        // it is never kept for the next run (and the sandbox stops writes to it during a run).
        // Linux keeps the cache elsewhere and never reads this folder, so there a script's own folder
        // of that name is left alone: one that cannot be deleted would stop every later start.
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        {
            let cache = dirs.data.join(HELPER_CACHE_DIR);
            match std::fs::symlink_metadata(&cache) {
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(&cache),
                Ok(_) => std::fs::remove_file(&cache),
                Err(_) => Ok(()),
            }
            .map_err(|e| format!("could not clear {}: {e}", cache.shown()))?;
        }
        private_dir(&base.join("options"))?;
        private_dir(&dirs.options)?;
        options::migrate(&dirs.data, &dirs.options)?;
        if let Some(live) = live { sweep_tmp(&tmp_root, live); }
        for d in [&dirs.run, &dirs.tmp, &dirs.src] {
            private_dir(d)?;
        }
        Ok(dirs)
    }

    fn remove_tmp(&self) {
        let _ = std::fs::remove_dir_all(&self.run);
    }
}

/// The environment every helper process gets: nothing of the app's, only what .NET needs.
/// `BEASTQUEST_HOST_SANDBOX` tells the helper the app sandboxed it, so it does not sandbox
/// itself again (it checks it really is confined, and refuses to run with exit 8 if not).
pub(crate) fn helper_env(cmd: &mut Command, home: &Path, tmp: &Path, command: &HelperCommand) {
    cmd.env_clear()
        .env("HOME", home)
        .env("TMPDIR", tmp)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("LANG", "en_US.UTF-8")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_NOLOGO", "1")
        .env("DOTNET_EnableDiagnostics", "0")
        .env("BEASTQUEST_HOST_SANDBOX", "1")
        .envs(command.env.iter().map(|(k, v)| (k, v)));
}

/// Whether a run's end leaves the compile step worth doing: not after a compile error (it would
/// fail again), a refused start or a missing sandbox.
fn fills_cache_after(status: Option<ExitStatus>) -> bool {
    !matches!(status.and_then(|s| s.code()), Some(2 | 4 | 8))
}

/// Removes every entry of `tmp_root` that is not a running run's temp folder.
fn sweep_tmp(tmp_root: &Path, live: &[PathBuf]) {
    let Ok(rd) = std::fs::read_dir(tmp_root) else {
        return;
    };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        if live.contains(&p) {
            continue;
        }
        let symlink = e.file_type().is_ok_and(|t| t.is_symlink());
        let _ = if symlink || e.file_type().is_ok_and(|t| t.is_file()) {
            std::fs::remove_file(&p)
        } else {
            std::fs::remove_dir_all(&p)
        };
    }
}

/// Creates `dir` (mode 0700) or makes an existing real folder 0700. A symlink is refused.
pub(crate) fn private_dir(dir: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
            return Err(format!("{} is not a folder", dir.shown()));
        }
        Ok(_) => {}
        Err(_) => std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.shown()))?,
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| format!("could not protect {}: {e}", dir.shown()))
}

/// Process listing (macOS `libproc`). Linux denies creating child processes.
mod proc {
    /// The ids of `parent`'s children.
    #[cfg(target_os = "macos")]
    pub fn children(parent: i32) -> Vec<i32> {
        let mut buf = vec![0i32; 256];
        let bytes = i32::try_from(buf.len() * std::mem::size_of::<i32>()).unwrap_or(i32::MAX);
        // SAFETY: the buffer is valid for `bytes` bytes; the call fills at most that.
        let n = unsafe { libc::proc_listchildpids(parent, buf.as_mut_ptr().cast(), bytes) };
        if n <= 0 {
            return Vec::new();
        }
        // It returns a count of ids on current macOS; never trust it past the buffer.
        buf.truncate((n as usize).min(256));
        buf.retain(|p| *p > 0);
        buf
    }

    /// When the process started, or `None` when it does not exist.
    #[cfg(target_os = "macos")]
    pub fn start_time(pid: i32) -> Option<(u64, u64)> {
        // SAFETY: proc_bsdinfo is plain data; the call fills at most its size.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
        let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
        (n == size).then_some((info.pbi_start_tvsec, info.pbi_start_tvusec))
    }

    /// Whether any process is still in the group `pgid`.
    #[cfg(target_os = "macos")]
    pub fn group_has_members(pgid: i32) -> bool {
        let mut buf = vec![0i32; 64];
        let bytes = i32::try_from(buf.len() * std::mem::size_of::<i32>()).unwrap_or(i32::MAX);
        // SAFETY: as in `children`.
        let n = unsafe { libc::proc_listpgrppids(pgid, buf.as_mut_ptr().cast(), bytes) };
        n > 0 && buf.iter().take((n as usize).min(64)).any(|p| *p > 0)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn children(_parent: i32) -> Vec<i32> {
        Vec::new()
    }

    #[cfg(not(target_os = "macos"))]
    pub fn start_time(_pid: i32) -> Option<(u64, u64)> {
        None
    }

    #[cfg(not(target_os = "macos"))]
    pub fn group_has_members(_pgid: i32) -> bool {
        false
    }
}

/// Whether the helper has exited, without reaping it: its id, and so its group id, stays
/// reserved until `wait`.
fn exited_unreaped(pid: i32) -> bool {
    // SAFETY: waitid only writes the siginfo it is given; WNOWAIT leaves the child waitable.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    // With WNOHANG a child still running leaves si_pid at 0. An error (no such child) counts as
    // ended so the caller's `wait` reports it.
    // On Linux libc exposes si_pid as an accessor over a union; on macOS it is a plain field.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let child = unsafe { info.si_pid() };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let child = info.si_pid;
    r != 0 || child == pid
}

/// Passes the helper's output on, in plain words, up to the limits.
fn read_output(run: &Arc<Run>, proc: &Proc, stream: Box<dyn Read + Send>) {
    read_bounded_lines(stream, |text| {
        if let Some(ms) = text.trim_end().strip_prefix(restart::SLEEP_MARKER) {
            if let Ok(ms) = ms.parse() {
                let mut slept = proc.slept.lock();
                if slept.len() < 100 {
                    slept.push(ms);
                }
            }
            return;
        }
        let Some(line) = plain_output_line(&text) else {
            return;
        };
        proc.failure.lock().note(&line);
        run.keep(&line);
        if line.starts_with("Compile error") {
            let n = proc.compile_errors.fetch_add(1, Ordering::AcqRel) + 1;
            if n <= MAX_COMPILE_ERRORS {
                run.output(proc, line);
            }
            return;
        }
        let n = proc.output_lines.fetch_add(1, Ordering::AcqRel) + 1;
        if n <= MAX_OUTPUT_LINES {
            run.output(proc, line);
        }
    });
}

/// Calls `on_line` with each line of `stream` (lossy text, at most `MAX_LINE_BYTES` of it).
fn read_bounded_lines(stream: impl Read, mut on_line: impl FnMut(String)) {
    let mut reader = BufReader::new(stream);
    loop {
        let mut buf = Vec::new();
        match reader.by_ref().take(MAX_LINE_BYTES).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        // A cut line: skip the rest of it a buffer at a time, keeping none of it.
        if buf.last() != Some(&b'\n') {
            while let Ok(chunk) = reader.fill_buf() {
                if chunk.is_empty() {
                    break;
                }
                match chunk.iter().position(|&b| b == b'\n') {
                    Some(end) => {
                        reader.consume(end + 1);
                        break;
                    }
                    None => {
                        let n = chunk.len();
                        reader.consume(n);
                    }
                }
            }
        }
        on_line(String::from_utf8_lossy(&buf).into_owned());
    }
}

/// One line of the helper's output in plain words, or `None` for a line not worth showing
/// (blank, or a compiler warning).
pub fn plain_output_line(raw: &str) -> Option<String> {
    // Credentials are cut first, so no line shape (a compile error included) gets around it.
    let redacted = redact::redact(raw.trim());
    let line: &str = &redacted;
    if line.is_empty() {
        return None;
    }
    // `<file>(<line>,<col>): error CSxxxx: <message>` (the helper's compile error format).
    if let Some((head, rest)) = line.split_once("): ") {
        if rest.starts_with("warning ") {
            return None;
        }
        if let Some(rest) = rest.strip_prefix("error ")
            && let Some((file, pos)) = head.rsplit_once('(')
        {
            let line_no = pos.split(',').next().unwrap_or("?");
            let (code, message) = rest.split_once(": ").unwrap_or(("", rest));
            let file = Path::new(file.trim())
                .file_name()
                .map_or_else(|| file.trim().to_string(), |n| n.to_string_lossy().into_owned());
            let code = if code.is_empty() { String::new() } else { format!(" ({code})") };
            return Some(clip(&format!("Compile error in {file} line {line_no}: {message}{code}")));
        }
    }
    Some(clip(&format!("Helper: {line}")))
}

fn clip(s: &str) -> String {
    if s.chars().count() <= MAX_LINE_CHARS {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(MAX_LINE_CHARS).collect::<String>())
    }
}

/// How an error the helper reported itself starts, after [`plain_output_line`].
const ERROR_LINE: &str = "Helper: [error] ";

/// Why a run failed, gathered line by line so neither the output limit nor the lines printed
/// after the error can lose it.
#[derive(Default)]
struct Failure {
    /// The helper's own line about the failure that ended the run (the last one).
    fatal: Option<String>,
    first_compile_error: Option<String>,
    compile_errors: usize,
    /// The last line marked as an error, for a failure without a line of its own.
    last_error: Option<String>,
}

impl Failure {
    /// Takes one line from [`plain_output_line`], which has already cut credentials.
    fn note(&mut self, line: &str) {
        if line.starts_with("Compile error") {
            self.compile_errors += 1;
            self.first_compile_error.get_or_insert_with(|| line.to_owned());
        } else if let Some(why) = script_failure(line) {
            self.fatal = Some(why);
        } else if let Some(text) = line.strip_prefix(ERROR_LINE)
            && !text.starts_with("not supported yet: ")
        {
            self.last_error = Some(text.to_owned());
        }
    }

    /// The reason for a run that ended with `code`, when its output said one.
    fn reason(&self, code: i32) -> Option<String> {
        let text = match code {
            1 => match (&self.fatal, &self.last_error) {
                (Some(why), _) => why.clone(),
                (None, Some(error)) => format!("The script stopped with an error. Its last error line: {error}"),
                (None, None) => return None,
            },
            2 => {
                let first = self.first_compile_error.as_ref().or(self.last_error.as_ref())?;
                let more = match self.compile_errors.saturating_sub(1) {
                    0 => String::new(),
                    1 => ". 1 more error is in the log.".into(),
                    n => format!(". {n} more errors are in the log."),
                };
                format!("Not run: the script did not compile. {first}{more}")
            }
            _ => return None,
        };
        Some(clip(&text))
    }
}

/// The helper's line about a failure that ended the run as one plain sentence, or `None` for
/// any other line.
fn script_failure(line: &str) -> Option<String> {
    let line = line.strip_prefix(ERROR_LINE)?;
    let find = |marker: &str| {
        let error = line.strip_prefix(marker)?;
        let (kind, message) = error.split_once(": ").unwrap_or(("", error));
        let kind = if kind.is_empty() { String::new() } else { format!(" ({kind})") };
        Some((message, kind))
    };
    let text = if let Some((message, kind)) = find("script failed: ") {
        match message.strip_prefix("not allowed by BeastQuest: ") {
            Some(call) => format!("Stopped: the script needs a game call BeastQuest does not offer yet ({call})."),
            None => format!("Stopped by an error in the script: {message}{kind}"),
        }
    } else if let Some((message, kind)) = find("could not create the script object: ") {
        format!("Not run: the script could not be set up: {message}{kind}")
    } else if let Some((message, kind)) = find("the runner failed: ") {
        format!("Stopped: the script helper itself failed: {message}{kind}")
    } else {
        return None;
    };
    Some(clip(&text))
}

/// How the helper ended, in plain words (exit codes from skua-runner's `--help`).
pub fn describe_exit(status: Option<ExitStatus>, killed: bool, stop_reason: Option<&str>) -> String {
    let Some(status) = status else {
        return "The helper ended; its exit status could not be read.".into();
    };
    let why = stop_reason.map(|r| format!(" ({r})")).unwrap_or_default();
    if let Some(sig) = status.signal() {
        return if killed {
            format!("Stopped: the helper did not end within the grace period and was ended{why}.")
        } else {
            format!("The helper crashed (signal {sig}). The script is no longer running.")
        };
    }
    match status.code() {
        Some(0) => "Finished.".into(),
        Some(1) => "The script stopped with an error and gave no message.".into(),
        Some(2) => "Not run: the script did not compile.".into(),
        Some(3) if stop_reason.is_some() => format!("Stopped{why}."),
        Some(3) => "The helper lost its connection to BeastQuest and stopped.".into(),
        Some(4) => "Not run: the helper refused its start options. This is a BeastQuest bug.".into(),
        Some(5) => format!("Stopped{why}."),
        Some(6) => format!("Stopped{why}: the script did not end on its own, so the helper ended it."),
        Some(7) => "Ended: the script tried to connect somewhere other than BeastQuest, and the helper's network guard stopped it.".into(),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        Some(8) => "The Linux safety checks failed, so the C# script did not start.".into(),
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        Some(8) => "Not run: the helper found itself outside the macOS sandbox, so it did not start the script.".into(),
        Some(c) => format!("The helper ended with an unknown exit code {c}."),
        None => "The helper ended; its exit status could not be read.".into(),
    }
}

// The helper is started through the macOS sandbox, so these tests only mean something on a Mac.
#[cfg(all(test, target_os = "macos"))]
#[path = "launcher_tests.rs"]
mod tests;
