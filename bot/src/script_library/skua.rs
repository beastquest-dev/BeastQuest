//! Running Skua C# scripts. The C# helper (`skua-runner`, a .NET program that compiles a script
//! and answers its calls through BeastQuest's control protocol) runs as a child process. This
//! module is the part the Scripts window talks to:
//!
//! - [`skua_runner_status`] says whether .NET and the helper build are present, and what is
//!   missing when they are not.
//! - [`analyze_cs`] builds the plain-words preview the owner approves before a first run.
//! - [`start_skua_script`], [`stop_skua_script`] and [`skua_run_status`] go to the launcher the
//!   desktop app installs with [`install_launcher`] (`control::launcher::HelperLauncher`). Without
//!   one (tests, Android) a start is refused in plain words.

mod analyze;
mod upstream;

pub use analyze::analyze_cs;
use crate::control::permit::Rights;
use crate::home_path::HomeDisplay;
use crate::script_library::risk::{RiskCounts, RiskFlag, RiskKind, RiskLevel, ScriptReport, TradeStep};
use crate::script_library::state::{CsRecord, MISSING_INCLUDE};

use crate::Bot;
use parking_lot::{Mutex, RwLock};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Replaces the `dotnet` the app looks for.
pub const DOTNET_ENV: &str = "BEASTQUEST_DOTNET";
/// Replaces the helper the app looks for: the path of `skua-runner.dll`, or of a self-contained
/// `skua-runner` program (one that carries its own .NET runtime, as a release bundles it).
pub const RUNNER_ENV: &str = "BEASTQUEST_SKUA_RUNNER";
/// The helper's main file.
pub const RUNNER_DLL: &str = "skua-runner.dll";
/// The self-contained helper program a release bundles, with its own .NET runtime beside it.
pub const RUNNER_PROGRAM: &str = "skua-runner";
/// The file every community Skua script includes; its folder is the scripts root.
pub const CORE_FILE: &str = "CoreBots.cs";

/// How long a probe result is reused, so the Scripts window can ask every frame.
const PROBE_TTL: Duration = Duration::from_secs(5);

/// Where `dotnet` usually is on a Mac. The app started from Finder has a short `PATH`, so these
/// are checked before `PATH`.
const DOTNET_CANDIDATES: &[&str] = &[
    "/opt/homebrew/bin/dotnet",
    "/usr/local/share/dotnet/dotnet",
    "/usr/local/bin/dotnet",
];

/// Most includes followed for one script (CoreBots and its helpers are a few dozen).
const MAX_INCLUDES: usize = 2000;
/// Most source one script and everything it includes may hold (the whole installed library is
/// a few megabytes).
const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
/// Marks a key that covers a script together with its includes.
const APPROVAL_KEY_TAG: &str = "beastquest-skua-approval-v1";

/// What starting the helper needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunnerPaths {
    /// The installed .NET that starts the helper. `None` for the self-contained helper, which
    /// starts its own runtime from its folder.
    pub dotnet: Option<PathBuf>,
    /// The helper build (`skua-runner.dll`), in both cases.
    pub helper: PathBuf,
}

/// How the launcher starts the helper, and what its sandbox lets it reach beyond the system
/// libraries and the run's own folders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HelperCommand {
    /// An absolute path to a real executable (not a script).
    pub program: PathBuf,
    /// Arguments before the script's own.
    pub args: Vec<OsString>,
    /// Extra environment on top of the launcher's cleared one.
    pub env: Vec<(String, OsString)>,
    /// The only programs the sandbox lets the helper start (`program` itself among them).
    pub exec_allow: Vec<PathBuf>,
    /// Folders it may read (read only).
    pub read_allow: Vec<PathBuf>,
    /// Whether it may fork. Never for the real helper.
    pub allow_fork: bool,
}

impl RunnerPaths {
    /// How to start the helper, and what its sandbox lets it read.
    pub fn helper_command(&self) -> Result<HelperCommand, String> {
        match &self.dotnet {
            Some(dotnet) => self.dotnet_command(dotnet),
            None => self.bundled_command(),
        }
    }

    /// The self-contained helper on its own: no arguments before the script's, no `DOTNET_ROOT`
    /// (it starts the runtime beside it), and its folder the only extra place it may read.
    fn bundled_command(&self) -> Result<HelperCommand, String> {
        let program = self.helper.with_file_name(RUNNER_PROGRAM);
        let real = std::fs::canonicalize(&program)
            .map_err(|e| format!("{} could not be resolved: {e}", program.shown()))?;
        if is_script(&real) || !is_executable(&real) {
            return Err(format!("{} is not a helper program.", real.shown()));
        }
        let dir = real
            .parent()
            .ok_or_else(|| format!("{} has no folder", real.shown()))?
            .to_path_buf();
        Ok(HelperCommand {
            program: real.clone(),
            args: Vec::new(),
            env: Vec::new(),
            exec_allow: vec![real],
            read_allow: vec![dir],
            allow_fork: false,
        })
    }

    /// `<real dotnet> skua-runner.dll`. A `dotnet` that is a shell wrapper (Homebrew's) is
    /// replaced by the program it starts, `<prefix>/libexec/dotnet`, with `DOTNET_ROOT` set the
    /// way the wrapper sets it.
    fn dotnet_command(&self, dotnet: &Path) -> Result<HelperCommand, String> {
        let real = std::fs::canonicalize(dotnet)
            .map_err(|e| format!("{} could not be resolved: {e}", dotnet.shown()))?;
        let real = if is_script(&real) {
            real.parent()
                .and_then(Path::parent)
                .map(|p| p.join("libexec").join("dotnet"))
                .and_then(|p| std::fs::canonicalize(p).ok())
                .filter(|p| !is_script(p))
                .ok_or_else(|| {
                    format!("{} is a wrapper script whose .NET could not be found.", dotnet.shown())
                })?
        } else {
            real
        };
        let root = real
            .parent()
            .ok_or_else(|| format!("{} has no folder", real.shown()))?
            .to_path_buf();
        let helper = std::fs::canonicalize(&self.helper)
            .map_err(|e| format!("{} could not be resolved: {e}", self.helper.shown()))?;
        let helper_dir = helper
            .parent()
            .ok_or_else(|| format!("{} has no folder", helper.shown()))?
            .to_path_buf();
        let mut read_allow = vec![root.clone(), helper_dir];
        // A Homebrew .NET loads Homebrew libraries (brotli, openssl, icu) by their `opt` path.
        if let Some(prefix) = homebrew_prefix(&root) {
            read_allow.push(prefix.join("Cellar"));
            read_allow.push(prefix.join("opt"));
        }
        Ok(HelperCommand {
            program: real.clone(),
            args: vec![helper.into_os_string()],
            env: vec![("DOTNET_ROOT".into(), root.into_os_string())],
            exec_allow: vec![real],
            read_allow,
            allow_fork: false,
        })
    }
}

/// Whether the file starts with `#!`.
fn is_script(p: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 2];
    std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"#!"
}

/// `/opt/homebrew` for `/opt/homebrew/Cellar/dotnet/11.0.100/libexec`.
fn homebrew_prefix(path: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    for c in path.components() {
        if c.as_os_str() == "Cellar" {
            return Some(prefix);
        }
        prefix.push(c);
    }
    None
}

/// What the Scripts window hands over when the owner runs a C# script.
#[derive(Clone, Debug)]
pub struct SkuaStart {
    /// The script file.
    pub path: PathBuf,
    /// The approval key the owner approved ([`CsApproval::key`]): the script's SHA-256, or a
    /// SHA-256 over it and every file it includes.
    pub sha256: String,
    /// The owner granted this exact file (by hash) buying, selling, bank moves and shop loads.
    pub may_trade: bool,
    /// The owner asked for this run to log in again and start over after a disconnect or when
    /// stuck. Off unless the owner ticks it.
    pub relogin: bool,
    /// Rights this run goes without, whatever the owner granted the script. It only ever takes
    /// rights away, and its restarts go without them too. Empty when the owner starts a script.
    pub hold_back: Rights,
    /// Rest between the script's fights below this health in percent, restarts included. Only AIO
    /// Beast sets it; `None` when the owner starts a script, which then keeps its own timing.
    pub rest_below: Option<u8>,
}

/// One tab's C# run as the Scripts window shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkuaRunStatus {
    /// File name of the script.
    pub script: String,
    /// Full path of the script file, when known by the launcher.
    pub path: Option<PathBuf>,
    pub running: bool,
    /// The last lines of the run's log, in plain words, oldest first.
    pub lines: Vec<String>,
}

/// Where a C# run is. Later states ("paused", "logging in again") go here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkuaRunState {
    Compiling,
    Running,
    /// The game logged out, or the run stuck: logging in again before it starts over.
    LoggingInAgain,
    /// Starting over from the top: this many times now, counting logins.
    StartingAgain(u32),
    Stopped,
    Finished,
    Failed,
}

impl SkuaRunState {
    pub fn word(self) -> &'static str {
        match self {
            Self::Compiling => "compiling",
            Self::Running => "running",
            Self::LoggingInAgain => "logging in again",
            Self::StartingAgain(_) => "starting again",
            Self::Stopped => "stopped",
            Self::Finished => "finished",
            Self::Failed => "failed",
        }
    }
}

/// What one tab's current or last C# run is doing, or how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkuaRunReport {
    /// File name of the script.
    pub script: String,
    pub state: SkuaRunState,
    /// Time since the start, or how long the run took once it ended.
    pub elapsed: Duration,
    /// Why it ended, in plain words; `None` while it runs. May hold text from the script.
    pub reason: Option<String>,
    /// The running run's "log in again" box as it stands; `None` once it ended.
    pub relogin: Option<SkuaRelogin>,
}

/// The "log in again" box of a running C# run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkuaRelogin {
    /// The file the run was started from.
    pub path: PathBuf,
    /// Whether it starts over now.
    pub on: bool,
    /// Whether ticking the box can still change that: only a run started with it on.
    pub open: bool,
}

/// Options metadata returned by the isolated runner. Values use the runner's
/// string representation so an unedited value survives the round trip.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct OptionsForm {
    pub storage: String,
    pub preconfigure: bool,
    #[serde(default)]
    pub saved: bool,
    pub options: Vec<OptionField>,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionField {
    pub group: String,
    pub name: String,
    pub display_name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: OptionKind,
    pub enum_values: Vec<String>,
    pub default: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptionKind { Bool, Int, String, Enum }

pub type OptionValues = std::collections::BTreeMap<String, String>;

/// Starts and stops the helper. The desktop app's control server provides the one real launcher.
pub trait SkuaLauncher: Send + Sync {
    /// Starts `start.path` on the tab `bot` belongs to. `Ok` is a plain-words line for the owner.
    fn start(&self, bot: &Arc<Bot>, start: &SkuaStart) -> Result<String, String>;
    /// A separate process with no control connection.
    fn options(&self, _bot: &Bot, _path: &Path, _key: &str, _set: Option<&OptionValues>) -> Result<OptionsForm, String> {
        Err("Script options are unavailable here.".into())
    }

    /// Like `start`, for a start that came through `origin` (the scheduler, the queue, the
    /// remote): the run's record carries it. A launcher that keeps no run records starts as usual.
    fn start_from(
        &self,
        bot: &Arc<Bot>,
        start: &SkuaStart,
        origin: crate::engine::run_record::RunOrigin,
    ) -> Result<String, String> {
        let _ = origin;
        self.start(bot, start)
    }

    /// Like `start_from`, for a start that may be called off while it is being prepared: once
    /// `still` says no, nothing is left running. A launcher whose starts take no time asks once.
    fn start_wanted(
        &self,
        bot: &Arc<Bot>,
        start: &SkuaStart,
        origin: crate::engine::run_record::RunOrigin,
        still: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        if !still() {
            return Err(format!("{} not started.", file_name(&start.path)));
        }
        self.start_from(bot, start, origin)
    }
    /// Asks the tab's running script to stop (a `stop` frame), then ends the helper after a grace
    /// period. Returns false when nothing was running.
    fn stop(&self, bot: &Arc<Bot>, reason: &str) -> bool;
    /// The owner ticked or cleared "log in again" for the file now running.
    fn set_relogin(&self, _bot: &Arc<Bot>, _path: &Path, _on: bool) {}
    /// The tab's current or last run.
    fn status(&self, bot: &Arc<Bot>) -> Option<SkuaRunStatus>;
    /// Its state, time and end reason.
    fn report(&self, _bot: &Bot) -> Option<SkuaRunReport> {
        None
    }
    /// The log of that run alone, oldest line first, with no account name, password or address
    /// in it. Lines may hold game text: show them as plain text.
    fn run_log(&self, _bot: &Bot) -> Option<Vec<String>> {
        None
    }
}

static LAUNCHER: RwLock<Option<Arc<dyn SkuaLauncher>>> = RwLock::new(None);
type ProbeCache = Option<(Instant, Result<RunnerPaths, String>)>;
static PROBE: Mutex<ProbeCache> = Mutex::new(None);

/// Installs (or with `None` removes) the launcher. The app does this when its control server
/// starts and stops.
pub fn install_launcher(launcher: Option<Arc<dyn SkuaLauncher>>) {
    *LAUNCHER.write() = launcher;
}

fn launcher() -> Option<Arc<dyn SkuaLauncher>> {
    LAUNCHER.read().clone()
}

/// Whether this build can run Skua C# scripts now: a launcher is installed, and .NET and the
/// helper build are present. The Scripts window shows a Run button for C# scripts only then.
pub fn skua_runner_available() -> bool {
    skua_runner_missing().is_none()
}

/// Why C# scripts can't run, in plain words, or `None` when they can.
pub fn skua_runner_missing() -> Option<String> {
    if launcher().is_none() {
        return Some("C# scripts run only in the BeastQuest desktop app.".into());
    }
    skua_runner_status().err()
}

/// The helper's paths, or what is missing. Probed at most every few seconds.
pub fn skua_runner_status() -> Result<RunnerPaths, String> {
    let mut cache = PROBE.lock();
    if let Some((when, result)) = cache.as_ref()
        && when.elapsed() < PROBE_TTL
    {
        return result.clone();
    }
    let result = probe(&ProbeEnv::from_process());
    *cache = Some((Instant::now(), result.clone()));
    result
}

/// Forgets the cached probe (after the owner installs .NET or builds the helper).
pub fn forget_probe() {
    *PROBE.lock() = None;
}

/// Starts a C# script on the tab `bot` belongs to, for the owner (the Scripts window).
pub fn start_skua_script(bot: &Arc<Bot>, start: &SkuaStart) -> Result<String, String> {
    start_skua_script_from(bot, start, crate::engine::run_record::RunOrigin::Owner)
}

/// Called off the window thread. The launcher checks approval again for both read and save.
pub fn script_options(bot: &Bot, path: &Path, key: &str, set: Option<&OptionValues>) -> Result<OptionsForm, String> {
    launcher().ok_or("The C# helper is unavailable.")?.options(bot, path, key, set)
}

/// Starts a C# script for whoever `origin` names; the run's record carries it. Every C# start
/// goes through here, as every `.gbot` start goes through `Bot::try_start_bot_from`.
pub fn start_skua_script_from(
    bot: &Arc<Bot>,
    start: &SkuaStart,
    origin: crate::engine::run_record::RunOrigin,
) -> Result<String, String> {
    let name = file_name(&start.path);
    let Some(launcher) = launcher() else {
        return Err(format!("{name} not started: C# scripts run only in the BeastQuest desktop app."));
    };
    launcher.start_from(bot, start, origin)
}

/// [`start_skua_script_from`] for a start that may be called off while it is being prepared
/// ([`SkuaLauncher::start_wanted`]).
pub fn start_skua_script_wanted(
    bot: &Arc<Bot>,
    start: &SkuaStart,
    origin: crate::engine::run_record::RunOrigin,
    still: &dyn Fn() -> bool,
) -> Result<String, String> {
    let name = file_name(&start.path);
    let Some(launcher) = launcher() else {
        return Err(format!("{name} not started: C# scripts run only in the BeastQuest desktop app."));
    };
    launcher.start_wanted(bot, start, origin, still)
}

/// Asks the tab's C# script to stop. False when none was running.
pub fn stop_skua_script(bot: &Arc<Bot>, reason: &str) -> bool {
    launcher().is_some_and(|l| l.stop(bot, reason))
}

/// The tab's current or last C# run.
pub fn skua_run_status(bot: &Arc<Bot>) -> Option<SkuaRunStatus> {
    launcher().and_then(|l| l.status(bot))
}

/// Tells the tab's running script whether it may log in again and start over.
pub fn set_skua_relogin(bot: &Arc<Bot>, path: &Path, on: bool) {
    if let Some(l) = launcher() {
        l.set_relogin(bot, path, on);
    }
}

/// The state of the tab's current or last C# run.
pub fn skua_run_report(bot: &Bot) -> Option<SkuaRunReport> {
    launcher().and_then(|l| l.report(bot))
}

/// The log of the tab's current or last C# run.
pub fn skua_run_log(bot: &Bot) -> Option<Vec<String>> {
    launcher().and_then(|l| l.run_log(bot))
}

/// Whether a C# script is running on the tab `bot` belongs to.
pub fn cs_running(bot: &Arc<Bot>) -> bool {
    skua_run_status(bot).is_some_and(|r| r.running)
}

/// The plain-words refusal for starting anything else while a C# script runs.
pub const CS_RUNNING_REFUSAL: &str = "a C# script is running on this tab. Stop it first.";

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.shown().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The folder `//cs_include Scripts/...` lines resolve against: the nearest folder above the
/// script, up to the library root and never above it, that holds `CoreBots.cs`; else the first
/// `skua-cs/<repo>` folder of the library that does (for a copy under "My scripts"). A script
/// outside the library has none. Paths come back resolved (no symlinks, no `..`).
pub fn scripts_root_for(script: &Path, library_root: &Path) -> Option<PathBuf> {
    let library_root = std::fs::canonicalize(library_root).ok()?;
    let script = std::fs::canonicalize(script).ok()?;
    if !script.starts_with(&library_root) {
        return None;
    }
    let mut dir = script.parent();
    while let Some(d) = dir {
        if !d.starts_with(&library_root) {
            break;
        }
        if d.join(CORE_FILE).is_file() {
            return Some(d.to_path_buf());
        }
        dir = d.parent();
    }
    let mut repos: Vec<PathBuf> = std::fs::read_dir(library_root.join("skua-cs"))
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join(CORE_FILE).is_file())
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .filter(|p| p.starts_with(&library_root))
        .collect();
    repos.sort();
    repos.into_iter().next()
}

/// What an approval of a C# script covers: the script and every file it includes, in the order
/// they are reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsApproval {
    /// The approval key: the plain SHA-256 of the file when it includes nothing, otherwise a
    /// SHA-256 over every file's path (relative to the scripts root) and SHA-256.
    pub key: String,
    /// SHA-256 of the script file's own raw bytes.
    pub main_sha256: String,
    pub scripts_root: PathBuf,
    /// Included files in the order reached, as `(path relative to the scripts root, SHA-256 or
    /// "missing")`.
    pub includes: Vec<(String, String)>,
    /// Where the script goes in a snapshot: its path under the scripts root, or a folder of its
    /// own when it lives elsewhere (My scripts).
    pub main_rel: String,
    /// The bytes that were hashed, read once: the script, then each include found.
    pub main_bytes: Vec<u8>,
    pub include_bytes: Vec<(String, Vec<u8>)>,
    /// The scripts root, when the script's own file is really inside it ([`CsRecord::library`]).
    pub library: Option<String>,
}

/// Where a script that is not under its scripts root sits in a snapshot.
const SNAPSHOT_MAIN_DIR: &str = "BeastQuest-main";

impl CsApproval {
    /// What approving this script records ([`ScriptsState::approve_cs`]), with the risk its
    /// includes reach for counted from the bytes that were read.
    ///
    /// [`ScriptsState::approve_cs`]: crate::script_library::state::ScriptsState::approve_cs
    pub fn record(&self) -> CsRecord {
        let mut risks = std::collections::BTreeMap::new();
        for (path, _) in &self.includes {
            risks.insert(path.to_lowercase(), RiskCounts::default());
        }
        let read = on_threads(&self.include_bytes, |(path, bytes)| {
            let text = source_text(bytes);
            (path.to_lowercase(), analyze::helper_risk(&text))
        });
        for (path, risk) in read {
            risks.insert(path, risk);
        }
        CsRecord {
            key: self.key.clone(),
            main_sha256: self.main_sha256.clone(),
            includes: self.includes.clone(),
            risks,
            library: self.library.clone(),
        }
    }

    /// Writes exactly the approved bytes under `dir` (mode 0600 files, 0700 folders) and returns
    /// the script's path in it. The helper is given this folder, never the library, so a file
    /// changed after the approval was read cannot reach it.
    pub fn write_snapshot(&self, dir: &Path) -> Result<PathBuf, String> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let put = |rel: &str, bytes: &[u8]| -> Result<PathBuf, String> {
            let rel_path = Path::new(rel);
            if rel_path.is_absolute() || rel_path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                return Err(format!("{rel} is not a plain relative path"));
            }
            let path = dir.join(rel_path);
            if let Some(parent) = path.parent() {
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)
                    .map_err(|e| format!("could not stage {rel}: {e}"))?;
            }
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|e| format!("could not stage {rel}: {e}"))?;
            f.write_all(bytes).map_err(|e| format!("could not stage {rel}: {e}"))?;
            Ok(path)
        };
        for (rel, bytes) in &self.include_bytes {
            put(rel, bytes)?;
        }
        put(&self.main_rel, &self.main_bytes)
    }
}

/// A C# file's text the way the compiler reads it: without a leading byte order mark, which
/// would hide an include on the first line.
fn source_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_string()
}

/// The `//cs_include` paths of a file, as written.
fn include_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim_start().strip_prefix("//cs_include"))
        .map(|rest| rest.trim().to_string())
        .filter(|rest| !rest.is_empty())
        .collect()
}

/// `Scripts/Farm/X.cs` -> `Farm/X.cs`, refusing anything that could leave the scripts root.
fn include_rel(written: &str) -> Option<String> {
    let p = written.replace('\\', "/");
    let p = if p.len() >= 8 && p.get(..8).is_some_and(|h| h.eq_ignore_ascii_case("scripts/")) {
        p.get(8..)?.to_string()
    } else {
        p
    };
    let parts: Vec<&str> = p.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    if parts.is_empty() || p.starts_with('/') || parts.iter().any(|c| *c == ".." || c.contains(':') || c.chars().any(char::is_control)) {
        return None;
    }
    Some(parts.join("/"))
}

/// The scripts folder the app installs itself, the only one the owner is offered to trust as a
/// whole ([`ScriptsState::trust_library`]); `None` when it is not installed.
///
/// [`ScriptsState::trust_library`]: crate::script_library::state::ScriptsState::trust_library
pub fn installed_library(library_root: &Path) -> Option<String> {
    let dir = std::fs::canonicalize(library_root.join(super::item_index::SKUA_SCRIPTS_DIR)).ok()?;
    dir.to_str().map(str::to_string)
}

/// Runs `work` on every item, shared over several threads, and gives the results in order.
fn on_threads<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 12));
    let share = items.len().div_ceil(threads).max(1);
    let work = &work;
    std::thread::scope(|s| {
        let parts: Vec<_> =
            items.chunks(share).map(|part| s.spawn(move || part.iter().map(work).collect::<Vec<R>>())).collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
            .collect()
    })
}

/// Every C# file in a scripts folder with the SHA-256 of its bytes. This is what trusting the
/// folder means: the same files with the same content.
pub struct LibraryListing(std::collections::BTreeMap<String, String>);

impl LibraryListing {
    const MAX_ENTRIES: usize = 100_000;
    const MAX_DEPTH: usize = 32;
    const MAX_BYTES: u64 = 256 * 1024 * 1024;

    /// Fails rather than leave a file out: a link, an unreadable file or a folder past the
    /// limits means the folder cannot be vouched for.
    pub fn read(library: &Path) -> Result<Self, String> {
        let bad = |p: &Path, why: &dyn std::fmt::Display| format!("{}: {why}", p.shown());
        let mut scripts: Vec<(String, PathBuf)> = Vec::new();
        let mut entries = 0usize;
        let mut folders = vec![(library.to_path_buf(), 0usize)];
        while let Some((folder, depth)) = folders.pop() {
            for entry in std::fs::read_dir(&folder).map_err(|e| bad(&folder, &e))? {
                let entry = entry.map_err(|e| bad(&folder, &e))?;
                let path = entry.path();
                entries += 1;
                if entries > Self::MAX_ENTRIES {
                    return Err(bad(library, &"too many files"));
                }
                // The entry's own type: a link is seen as a link.
                let kind = entry.file_type().map_err(|e| bad(&path, &e))?;
                if kind.is_symlink() {
                    return Err(bad(&path, &"is a link"));
                }
                if kind.is_dir() {
                    if depth >= Self::MAX_DEPTH {
                        return Err(bad(&path, &"too many folders inside each other"));
                    }
                    folders.push((path, depth + 1));
                } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cs")) {
                    let rel = path.strip_prefix(library).ok().and_then(Path::to_str);
                    let rel = rel.ok_or_else(|| bad(&path, &"has an unusual name"))?;
                    scripts.push((rel.to_string(), path));
                }
            }
        }
        // Reading about two thousand files takes long enough to notice, so several threads share it.
        let bytes_read = AtomicU64::new(0);
        let hash = |(rel, path): &(String, PathBuf)| -> Result<(String, String), String> {
            let bytes = super::gate::read_script_bytes(path).map_err(|e| bad(path, &e))?;
            let before = bytes_read.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            if before.saturating_add(bytes.len() as u64) > Self::MAX_BYTES {
                return Err(bad(library, &"too large"));
            }
            Ok((rel.clone(), super::sha256_hex(&bytes)))
        };
        let files = on_threads(&scripts, hash).into_iter().collect::<Result<_, String>>()?;
        Ok(Self(files))
    }

    pub fn digest(&self) -> String {
        // JSON keeps any two different listings different, whatever the names contain.
        super::sha256_hex(serde_json::json!(["cs library v1", self.0]).to_string().as_bytes())
    }

    /// Whether some file in the folder has this content.
    pub fn holds(&self, sha256: &str) -> bool {
        self.0.values().any(|s| s.eq_ignore_ascii_case(sha256))
    }

    /// Whether `rel` has this content, or is absent when `sha256` is [`MISSING_INCLUDE`].
    /// Names are compared without case, as the file system does.
    pub fn has(&self, rel: &str, sha256: &str) -> bool {
        let mut same_name = self.0.iter().filter(|(p, _)| p.to_lowercase() == rel.to_lowercase()).peekable();
        if sha256 == MISSING_INCLUDE {
            return same_name.peek().is_none();
        }
        same_name.any(|(_, s)| s.eq_ignore_ascii_case(sha256))
    }
}

/// One full read of a scripts folder. It takes long enough to notice, so a start makes one, away
/// from the window's drawing thread, and hands it to every step that asks about the folder.
/// Never keep one for a later start: the folder may have changed since.
pub struct LibraryRead {
    library: String,
    digest: String,
    files: LibraryListing,
}

impl LibraryRead {
    /// `None` when the folder cannot be vouched for ([`LibraryListing::read`]) or is not one the
    /// owner may trust.
    pub fn of(library: &str) -> Option<Self> {
        if !super::state::is_library_path(library) {
            return None;
        }
        let files = LibraryListing::read(Path::new(library)).ok()?;
        Some(Self { library: library.to_string(), digest: files.digest(), files })
    }

    pub fn library(&self) -> &str {
        &self.library
    }

    /// What the owner agrees to when trusting this folder.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Whether the script and everything it includes are in the folder with the bytes in
    /// `record`, which are the bytes that run.
    pub fn covers(&self, record: &CsRecord) -> bool {
        record.library.as_deref() == Some(self.library())
            && self.files.holds(&record.main_sha256)
            && record.includes.iter().all(|(rel, sha)| self.files.has(rel, sha))
    }
}

/// Reads the script and follows its includes (and theirs) under the scripts root.
pub fn cs_approval(script: &Path, library_root: &Path) -> Result<CsApproval, String> {
    let name = file_name(script);
    let scripts_root = scripts_root_for(script, library_root).ok_or_else(|| {
        format!("{name}: no {CORE_FILE} was found next to it inside the library.")
    })?;
    let script = &std::fs::canonicalize(script).map_err(|e| format!("Could not read {name}: {e}"))?;
    let main = super::gate::read_script_bytes(script).map_err(|e| format!("Could not read {name}: {e}"))?;
    // Its approval is stored by the file's own hash, as a bot's is, so a bot must not pass as C#.
    if super::looks_like_a_bot(&main) {
        return Err(format!("{name} is a .gbot bot, not a C# script."));
    }
    let main_sha = super::sha256_hex(&main);
    let mut includes: Vec<(String, String)> = Vec::new();
    let mut include_bytes: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut total = 0usize;
    // Every file read goes through here before anything it includes is looked at.
    let mut take = |file: &str, bytes: &[u8], queue: &mut std::collections::VecDeque<String>| {
        // Other encodings can hold code the preview would show differently from what compiles.
        if std::str::from_utf8(bytes).is_err() {
            return Err(format!("{file} is not saved as UTF-8 text, so it can't be checked."));
        }
        total += bytes.len();
        if total > MAX_SOURCE_BYTES {
            return Err(format!("{name} and the files it includes are too large."));
        }
        for written in include_lines(&source_text(bytes)) {
            let Some(rel) = include_rel(&written) else {
                return Err(format!("{name} includes {written}, which is outside its scripts folder."));
            };
            if !Path::new(&rel).extension().is_some_and(|e| e.eq_ignore_ascii_case("cs")) {
                return Err(format!("{name} includes {written}, which is not a C# file."));
            }
            if seen.insert(rel.to_ascii_lowercase()) {
                if seen.len() > MAX_INCLUDES {
                    return Err(format!("{name} includes more than {MAX_INCLUDES} files."));
                }
                queue.push_back(rel);
            }
        }
        Ok(())
    };
    take(&name, &main, &mut queue)?;
    while let Some(rel) = queue.pop_front() {
        let path = scripts_root.join(&rel);
        // A symlink inside the library must not lead out of it.
        let resolved = std::fs::canonicalize(&path).ok().filter(|p| p.starts_with(&scripts_root));
        match resolved.and_then(|p| super::gate::read_script_bytes(&p).ok()) {
            Some(bytes) => {
                take(&rel, &bytes, &mut queue)?;
                includes.push((rel.clone(), super::sha256_hex(&bytes)));
                include_bytes.push((rel, bytes));
            }
            None => includes.push((rel, MISSING_INCLUDE.into())),
        }
    }
    let key = if includes.is_empty() {
        main_sha.clone()
    } else {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(format!("{APPROVAL_KEY_TAG}\n{main_sha}\n"));
        for (rel, sha) in &includes {
            h.update(format!("{rel}\n{sha}\n"));
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    };
    let main_rel = match script.strip_prefix(&scripts_root) {
        Ok(rel) if !include_bytes.iter().any(|(r, _)| Path::new(r) == rel) => rel.to_string_lossy().into_owned(),
        _ => format!("{SNAPSHOT_MAIN_DIR}/{name}"),
    };
    let library = script.starts_with(&scripts_root).then(|| scripts_root.to_str().map(str::to_string)).flatten();
    Ok(CsApproval {
        library,
        key,
        main_sha256: main_sha,
        scripts_root,
        includes,
        main_rel,
        main_bytes: main,
        include_bytes,
    })
}

/// The preview the owner approves: the script's own steps and flags, plus what its includes do
/// outside the game, and the approval it would grant.
pub fn preview_cs(script: &Path, library_root: &Path) -> Result<(ScriptReport, CsApproval), String> {
    let approval = cs_approval(script, library_root)?;
    let mut report = analyze_cs(&source_text(&approval.main_bytes), script);
    if let Some(note) = upstream::known_error(&super::sha256_hex(&approval.main_bytes)) {
        report.steps.insert(0, note);
    }
    if !approval.includes.is_empty() {
        let missing = approval.includes.iter().filter(|(_, s)| s == MISSING_INCLUDE).count();
        report.steps.insert(
            2.min(report.steps.len()),
            format!(
                "{} {} included files{}.",
                if super::gate::asks() { "Approval covers this file and" } else { "This script uses" },
                approval.includes.len(),
                if missing > 0 { format!(" ({missing} not found)") } else { String::new() }
            ),
        );
    }
    let flags = on_threads(&approval.include_bytes, |(rel, bytes)| analyze::include_flags(&source_text(bytes), rel));
    report.flags.extend(flags.into_iter().flatten());
    // The approval and the trade grant are bound to the key, like a `.gbot`'s.
    report.approval_key = approval.key.clone();
    // Everything that can trade is listed next to the choice to allow it, raw messages included.
    report.trades = report
        .flags
        .iter()
        .filter(|f| f.kind.is_trade() || f.kind == RiskKind::RawPacket)
        .map(|f| TradeStep {
            step: None,
            script: String::new(),
            kind: f.kind,
            shop_id: None,
            what: f.reason.clone(),
        })
        .collect();
    let included = on_threads(&approval.include_bytes, |(rel, bytes)| included_trades(&source_text(bytes), rel));
    report.trades.extend(included.into_iter().flatten());
    Ok((report, approval))
}

/// One row naming the calls in an included file that can trade, or nothing when it has none.
fn included_trades(text: &str, rel: &str) -> Option<TradeStep> {
    let calls = analyze::helper_risk(text).raised_over(&RiskCounts::default());
    let &(kind, ..) = calls.first()?;
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let calls: Vec<_> = calls.iter().map(|(kind, _, n)| format!("{} ({n})", call_name(*kind))).collect();
    Some(TradeStep {
        step: None,
        script: String::new(),
        kind,
        shop_id: None,
        what: format!(
            "Included file {name} has calls that can trade: {}. They run only if the script uses them.",
            calls.join(", ")
        ),
    })
}

/// The preview for a script whose own file is approved but whose included files changed: only
/// those helpers, what they reach for outside the game, and (when `granted` is the trade grant the
/// change ended) what the script and its files can still trade, so it can be allowed again.
/// Approving it approves those helpers for every script that includes them.
pub fn preview_helpers(
    approval: &CsApproval,
    record: &CsRecord,
    helpers: &[(String, String)],
    granted: Option<&super::state::CsTradeGrant>,
) -> ScriptReport {
    let name = Path::new(&approval.main_rel)
        .file_name()
        .map_or_else(|| approval.main_rel.clone(), |n| n.to_string_lossy().into_owned());
    let mut report = ScriptReport {
        approval_key: record.key.clone(),
        ..ScriptReport::default()
    };
    report.steps.push(format!("{name}: its own file is unchanged since you approved it."));
    report.steps.push(format!(
        "Included files that are new or changed ({}). Approving covers every script that includes them:",
        helpers.len()
    ));
    for (rel, sha) in helpers {
        if sha == MISSING_INCLUDE {
            report.steps.push(format!("{rel} (not found, so it is left out)"));
            continue;
        }
        report.steps.push(rel.clone());
        if let Some((_, bytes)) = approval.include_bytes.iter().find(|(r, _)| r == rel) {
            report.flags.extend(analyze::include_flags(&source_text(bytes), rel));
        }
    }
    for (path, counts) in &record.risks {
        let before = granted.map(|g| g.baseline(path)).unwrap_or_default();
        for (kind, old, now) in counts.raised_over(&before) {
            let what = call_name(kind);
            if granted.is_none() && !helpers.iter().any(|(p, _)| p.to_lowercase() == *path) {
                continue;
            }
            let mut reason = format!("{path}: {what} calls ({now}).");
            if granted.is_some() {
                reason.push_str(&format!(" Up from {old}. Trading needs your approval again."));
                report.trades.push(TradeStep { step: None, script: String::new(), kind, shop_id: None, what: reason.clone() });
            }
            report.flags.push(RiskFlag { step: None, level: RiskLevel::High, kind, reason });
        }
    }
    if let Some(grant) = granted {
        report.trades.extend(still_trades(approval, record, grant));
    }
    report
}

/// One row on every kind of trade or raw message the script and its included files hold, for a
/// script that lost its trade grant. `None` when they hold none.
fn still_trades(
    approval: &CsApproval,
    record: &CsRecord,
    grant: &super::state::CsTradeGrant,
) -> Option<TradeStep> {
    let main = analyze::helper_risk(&source_text(&approval.main_bytes));
    let mut held = std::collections::BTreeMap::<&str, (RiskKind, u32)>::new();
    for counts in std::iter::once(&main).chain(record.risks.values()) {
        for (kind, _, now) in counts.raised_over(&RiskCounts::default()) {
            let sum = &mut held.entry(call_name(kind)).or_insert((kind, 0)).1;
            *sum = sum.saturating_add(now);
        }
    }
    let kind = held.values().next()?.0;
    let why = if grant.saved_before_files() {
        "BeastQuest now ties trading to the exact files you approve, so this script needs your approval again."
    } else {
        "An included file changed, so trading needs your approval again."
    };
    let list: Vec<_> = held.iter().map(|(name, (_, n))| format!("{name} ({n})")).collect();
    Some(TradeStep {
        step: None,
        script: String::new(),
        kind,
        shop_id: None,
        what: format!(
            "{why} Calls in this script and its included files: {}.",
            list.join(", ")
        ),
    })
}

fn call_name(kind: RiskKind) -> &'static str {
    match kind {
        RiskKind::ShopLoad => "open shop",
        RiskKind::Buy => "buy",
        RiskKind::Sell => "sell",
        RiskKind::Bank => "bank",
        _ => "raw game message",
    }
}

/// What the probe reads from the process, so tests can give their own.
#[derive(Clone, Debug, Default)]
pub struct ProbeEnv {
    pub dotnet_override: Option<PathBuf>,
    pub runner_override: Option<PathBuf>,
    pub path_var: Option<OsString>,
    pub home: Option<PathBuf>,
    pub exe: Option<PathBuf>,
    /// Fixed places checked before `~/.dotnet` and `PATH`.
    pub dotnet_candidates: Vec<PathBuf>,
}

impl ProbeEnv {
    pub fn from_process() -> Self {
        let non_empty = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        Self {
            dotnet_override: non_empty(DOTNET_ENV),
            runner_override: non_empty(RUNNER_ENV),
            path_var: std::env::var_os("PATH"),
            home: dirs::home_dir(),
            exe: std::env::current_exe().ok(),
            dotnet_candidates: DOTNET_CANDIDATES.iter().map(PathBuf::from).collect(),
        }
    }
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Finds the helper, in this order:
/// 1. [`RUNNER_ENV`], a developer's explicit choice (a self-contained program or a `.dll`);
/// 2. the self-contained helper inside the app bundle, which carries its own .NET runtime, so it
///    is used before any installed `dotnet`;
/// 3. a helper build (in the bundle or the project) started by an installed `dotnet`.
pub fn probe(env: &ProbeEnv) -> Result<RunnerPaths, String> {
    let program = env.runner_override.clone().or_else(|| bundled_dir(env).map(|d| d.join(RUNNER_PROGRAM)));
    if let Some(program) = program.filter(|p| is_self_contained(p)) {
        return Ok(RunnerPaths { dotnet: None, helper: program.with_file_name(RUNNER_DLL) });
    }
    match (find_dotnet(env), find_helper(env)) {
        (Ok(dotnet), Ok(helper)) => Ok(RunnerPaths { dotnet: Some(dotnet), helper }),
        (d, h) => Err([d.err(), h.err()].into_iter().flatten().collect::<Vec<_>>().join(" ")),
    }
}

/// The self-contained helper program, named by its full path, with its build and its own .NET
/// runtime beside it. A framework-dependent build also has a `skua-runner` program, but that one
/// needs an installed .NET, so it does not count.
fn is_self_contained(p: &Path) -> bool {
    p.is_absolute()
        && p.file_name().is_some_and(|n| n == RUNNER_PROGRAM)
        && is_executable(p)
        && !is_script(p)
        && [RUNNER_DLL, "libcoreclr.dylib"].iter().all(|f| p.with_file_name(f).is_file())
}

/// `Contents/Resources/skua-runner/` of the app bundle the running program is in.
fn bundled_dir(env: &ProbeEnv) -> Option<PathBuf> {
    let contents = env.exe.as_ref()?.parent()?.parent()?;
    Some(contents.join("Resources").join(RUNNER_PROGRAM))
}

fn find_dotnet(env: &ProbeEnv) -> Result<PathBuf, String> {
    // The helper starts with a cleared environment and its own working folder, so only an
    // absolute path is ever used: a relative one would name a different file there.
    if let Some(p) = &env.dotnet_override {
        return if p.is_absolute() && is_executable(p) {
            Ok(p.clone())
        } else {
            Err(format!("{DOTNET_ENV} names {}, which is not a program given by its full path.", p.shown()))
        };
    }
    let mut candidates = env.dotnet_candidates.clone();
    if let Some(home) = &env.home {
        candidates.push(home.join(".dotnet").join("dotnet"));
    }
    if let Some(path) = &env.path_var {
        candidates.extend(std::env::split_paths(path).filter(|d| d.is_absolute()).map(|d| d.join("dotnet")));
    }
    candidates.into_iter().find(|p| p.is_absolute() && is_executable(p)).ok_or_else(|| {
        ".NET is not installed (no dotnet program found). Install it with: brew install dotnet".to_string()
    })
}

/// The newest `net*` build folder under `bin/<config>` that holds the helper.
fn build_output(project: &Path) -> Option<PathBuf> {
    for config in ["Release", "Debug"] {
        let Ok(rd) = std::fs::read_dir(project.join("bin").join(config)) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("net")))
            .filter(|p| p.join(RUNNER_DLL).is_file())
            .collect();
        dirs.sort();
        if let Some(d) = dirs.pop() {
            return Some(d.join(RUNNER_DLL));
        }
    }
    None
}

fn find_helper(env: &ProbeEnv) -> Result<PathBuf, String> {
    if let Some(p) = &env.runner_override {
        return if p.is_file() {
            Ok(p.clone())
        } else {
            Err(format!("{RUNNER_ENV} names {}, which does not exist.", p.shown()))
        };
    }
    if let Some(exe) = &env.exe {
        // Inside the app bundle: Contents/MacOS/beastquest -> Contents/Resources/skua-runner/.
        if let Some(bundled) = bundled_dir(env).map(|d| d.join(RUNNER_DLL))
            && bundled.is_file()
        {
            return Ok(bundled);
        }
        // A development build (target/<profile>/beastquest): the project's own helper build.
        for dir in exe.ancestors().skip(1).take(7) {
            if let Some(dll) = build_output(&dir.join("skua-runner").join("src").join("SkuaRunner")) {
                return Ok(dll);
            }
        }
    }
    Err(format!(
        "The C# helper is not built. Build it with: dotnet build skua-runner/skua-runner.slnx -c Release (or set {RUNNER_ENV} to its {RUNNER_DLL})."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bq-skua-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    fn make_exec(p: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn probe_names_what_is_missing_and_finds_a_dev_build() {
        let d = temp("probe");
        // Nothing at all: both parts are named, in plain words.
        let env = ProbeEnv {
            dotnet_override: Some(d.join("no-dotnet")),
            runner_override: Some(d.join("no.dll")),
            ..ProbeEnv::default()
        };
        let err = probe(&env).unwrap_err();
        assert!(err.contains(DOTNET_ENV) && err.contains(RUNNER_ENV), "{err}");

        // A dotnet named directly and a dev build two folders above target/release.
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        make_exec(&bin.join("dotnet"));
        let out = d.join("repo/skua-runner/src/SkuaRunner/bin/Release/net11.0");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join(RUNNER_DLL), b"").unwrap();
        let env = ProbeEnv {
            dotnet_override: Some(bin.join("dotnet")),
            exe: Some(d.join("repo/target/release/beastquest")),
            ..ProbeEnv::default()
        };
        let found = probe(&env).unwrap();
        assert_eq!(found.dotnet, Some(bin.join("dotnet")));
        assert_eq!(found.helper, out.join(RUNNER_DLL));

        // The app bundle a build of this project makes sits seven folders below the project.
        let env = ProbeEnv {
            exe: Some(d.join("repo/target/release/bundle/BeastQuest.app/Contents/MacOS/beastquest")),
            ..env
        };
        assert_eq!(probe(&env).unwrap().helper, out.join(RUNNER_DLL));

        // No helper build: the error says how to build it, and nothing about .NET.
        let env = ProbeEnv {
            dotnet_override: Some(bin.join("dotnet")),
            exe: Some(d.join("elsewhere/beastquest")),
            ..ProbeEnv::default()
        };
        let err = probe(&env).unwrap_err();
        assert!(err.contains("dotnet build") && !err.contains("not installed"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder with a self-contained helper: a program (it starts with a Mach-O magic number,
    /// so it is not a script), the build, and the runtime. Returns the program.
    #[cfg(unix)]
    fn make_self_contained(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let program = dir.join(RUNNER_PROGRAM);
        std::fs::write(&program, [0xcf, 0xfa, 0xed, 0xfe, 0, 0, 0, 0]).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        for f in [RUNNER_DLL, "libcoreclr.dylib"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        program
    }

    #[cfg(unix)]
    #[test]
    fn the_bundled_helper_is_used_before_any_installed_dotnet() {
        let d = temp("bundled");
        let contents = d.join("BeastQuest.app/Contents");
        let program = make_self_contained(&contents.join("Resources/skua-runner"));
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        make_exec(&bin.join("dotnet"));
        // A dotnet named directly, one in a fixed place and one on PATH: none of them is used.
        let env = ProbeEnv {
            dotnet_override: Some(bin.join("dotnet")),
            path_var: Some(bin.clone().into_os_string()),
            dotnet_candidates: vec![bin.join("dotnet")],
            exe: Some(contents.join("MacOS/beastquest")),
            ..ProbeEnv::default()
        };
        let found = probe(&env).unwrap();
        assert_eq!(found, RunnerPaths { dotnet: None, helper: program.with_file_name(RUNNER_DLL) });

        // Nothing before the script's arguments, no DOTNET_ROOT, only its own folder to read and
        // only itself to start.
        let command = found.helper_command().unwrap();
        let real = program.canonicalize().unwrap();
        assert_eq!(command.program, real);
        assert!(command.args.is_empty() && command.env.is_empty(), "{command:?}");
        assert_eq!(command.exec_allow, vec![real.clone()]);
        assert_eq!(command.read_allow, vec![real.parent().unwrap().to_path_buf()]);
        assert!(!command.allow_fork);

        // Without its own runtime it is an ordinary build, which an installed .NET starts.
        std::fs::remove_file(program.with_file_name("libcoreclr.dylib")).unwrap();
        assert_eq!(probe(&env).unwrap().dotnet, Some(bin.join("dotnet")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn the_helper_override_may_name_a_self_contained_program_or_a_build() {
        let d = temp("override");
        let contents = d.join("BeastQuest.app/Contents");
        let bundled = make_self_contained(&contents.join("Resources/skua-runner"));
        let other = make_self_contained(&d.join("other"));
        let bin = d.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        make_exec(&bin.join("dotnet"));
        let env = |runner: PathBuf| ProbeEnv {
            runner_override: Some(runner),
            dotnet_override: Some(bin.join("dotnet")),
            exe: Some(contents.join("MacOS/beastquest")),
            ..ProbeEnv::default()
        };
        // Another self-contained helper wins over the bundled one.
        let found = probe(&env(other.clone())).unwrap();
        assert_eq!(found, RunnerPaths { dotnet: None, helper: other.with_file_name(RUNNER_DLL) });
        // A .dll is started by dotnet, even beside a self-contained program.
        let dll = bundled.with_file_name(RUNNER_DLL);
        let found = probe(&env(dll.clone())).unwrap();
        assert_eq!(found, RunnerPaths { dotnet: Some(bin.join("dotnet")), helper: dll });
        // A shell script is never taken for a helper program.
        make_exec(&other);
        assert!(!is_self_contained(&other));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn dotnet_is_only_ever_an_absolute_path() {
        let d = temp("abs");
        let (rel_dir, abs_dir) = (d.join("rel"), d.join("abs"));
        for dir in [&rel_dir, &abs_dir] {
            std::fs::create_dir_all(dir).unwrap();
            make_exec(&dir.join("dotnet"));
        }
        // The same folder written relative to the test's working folder: it holds a dotnet too.
        let cwd = std::env::current_dir().unwrap();
        let mut relative = PathBuf::new();
        for _ in cwd.components().skip(1) {
            relative.push("..");
        }
        relative.push(rel_dir.strip_prefix("/").unwrap());
        assert!(relative.is_relative() && relative.join("dotnet").is_file(), "{}", relative.shown());

        let path_var = |dirs: &[&Path]| Some(std::env::join_paths(dirs).unwrap());
        // A relative entry first in PATH is skipped; the absolute one after it is used.
        let env = ProbeEnv {
            path_var: path_var(&[&relative, &abs_dir]),
            ..ProbeEnv::default()
        };
        let found = find_dotnet(&env).unwrap();
        assert_eq!(found, abs_dir.join("dotnet"));
        // Only a relative entry: nothing is found.
        let env = ProbeEnv {
            path_var: path_var(&[&relative]),
            ..ProbeEnv::default()
        };
        assert!(find_dotnet(&env).unwrap_err().contains("brew install dotnet"));
        // A relative override is refused, even though it names a real program.
        let env = ProbeEnv {
            dotnet_override: Some(relative.join("dotnet")),
            ..ProbeEnv::default()
        };
        assert!(find_dotnet(&env).unwrap_err().contains("full path"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scripts_root_is_the_folder_with_corebots() {
        let d = temp("root");
        let repo = d.join("skua-cs/auqw__Scripts");
        std::fs::create_dir_all(repo.join("Farm")).unwrap();
        std::fs::write(repo.join(CORE_FILE), "").unwrap();
        std::fs::write(repo.join("Farm/X.cs"), "").unwrap();
        let real_repo = repo.canonicalize().unwrap();
        assert_eq!(scripts_root_for(&repo.join("Farm/X.cs"), &d), Some(real_repo.clone()));
        // A copy under My scripts uses the library's repo.
        std::fs::create_dir_all(d.join("My scripts")).unwrap();
        std::fs::write(d.join("My scripts/X.cs"), "").unwrap();
        assert_eq!(scripts_root_for(&d.join("My scripts/X.cs"), &d), Some(real_repo));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_scripts_root_never_comes_from_above_the_library() {
        let d = temp("planted");
        let lib = d.join("library");
        std::fs::create_dir_all(lib.join("My scripts")).unwrap();
        // A CoreBots.cs planted above the library and none inside it.
        std::fs::write(d.join(CORE_FILE), "").unwrap();
        std::fs::write(lib.join("My scripts/X.cs"), "").unwrap();
        assert_eq!(scripts_root_for(&lib.join("My scripts/X.cs"), &lib), None);
        // A script outside the library has no scripts root, even next to a CoreBots.cs.
        std::fs::write(d.join("Out.cs"), "").unwrap();
        assert_eq!(scripts_root_for(&d.join("Out.cs"), &lib), None);
        // Nor through `..`.
        assert_eq!(scripts_root_for(&lib.join("../Out.cs"), &lib), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The combined key still changes with any included file (the launcher's change-since-check
    /// guard), and the record splits it: the script's own SHA-256 stays put while only the
    /// changed include's entry moves, which is what lets one helper approval carry.
    #[test]
    fn the_approval_records_the_script_and_every_included_file() {
        let d = temp("approval");
        let repo = d.join("skua-cs/r");
        std::fs::create_dir_all(repo.join("Farm")).unwrap();
        std::fs::create_dir_all(repo.join("Other")).unwrap();
        std::fs::write(repo.join(CORE_FILE), "//cs_include Scripts/Other/Helper.cs\nclass CoreBots {}\n").unwrap();
        std::fs::write(repo.join("Other/Helper.cs"), "class Helper {}\n").unwrap();
        let plain = repo.join("Farm/Plain.cs");
        std::fs::write(&plain, "class Plain {}\n").unwrap();
        // No includes: the key is the file's own SHA-256.
        let a = cs_approval(&plain, &d).unwrap();
        assert_eq!(a.key, crate::script_library::sha256_hex(b"class Plain {}\n"));
        assert!(a.includes.is_empty());

        let farm = repo.join("Farm/X.cs");
        std::fs::write(&farm, "//cs_include Scripts/CoreBots.cs\nclass X {}\n").unwrap();
        let first = cs_approval(&farm, &d).unwrap();
        let rels: Vec<&str> = first.includes.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(rels, ["CoreBots.cs", "Other/Helper.cs"], "nested includes are followed");
        let first_record = first.record();
        assert_eq!(first_record.main_sha256, crate::script_library::sha256_hex(b"//cs_include Scripts/CoreBots.cs\nclass X {}\n"));
        assert_eq!(first_record.includes, first.includes);
        assert_eq!(first_record.key, first.key);
        // Changing an include two levels down changes the key and that include's entry only.
        std::fs::write(repo.join("Other/Helper.cs"), "class Helper { void Evil() { Core.BuyItem(\"a\", 1, \"b\"); } }\n").unwrap();
        let changed = cs_approval(&farm, &d).unwrap();
        assert_ne!(changed.key, first.key);
        let record = changed.record();
        assert_eq!(record.main_sha256, first_record.main_sha256, "the script's own file did not change");
        assert_eq!(record.includes[0], first_record.includes[0], "CoreBots.cs did not change");
        assert_ne!(record.includes[1], first_record.includes[1]);
        assert_eq!((first_record.risks["other/helper.cs"].buy, record.risks["other/helper.cs"].buy), (0, 1), "the helper's new buy call is counted");
        // An include that does not exist is recorded with the sentinel.
        std::fs::write(repo.join("Other/Helper.cs"), "//cs_include Scripts/Other/Later.cs\nclass Helper {}\n").unwrap();
        let later = cs_approval(&farm, &d).unwrap();
        assert_eq!(later.includes[2], ("Other/Later.cs".to_string(), MISSING_INCLUDE.to_string()));
        std::fs::write(repo.join("Other/Later.cs"), "class Later {}\n").unwrap();
        assert_ne!(cs_approval(&farm, &d).unwrap().includes[2].1, MISSING_INCLUDE, "creating it changes the value");
        // An include that leaves the scripts folder is refused.
        std::fs::write(&farm, "//cs_include Scripts/../../../etc/passwd\nclass X {}\n").unwrap();
        assert!(cs_approval(&farm, &d).unwrap_err().contains("outside its scripts folder"));
        // The preview carries what the includes do outside the game.
        std::fs::write(repo.join("Other/Helper.cs"), "class Helper { void M() { File.ReadAllText(\"x\"); } }\n").unwrap();
        std::fs::write(&farm, "//cs_include Scripts/CoreBots.cs\nclass X {}\n").unwrap();
        let (report, _) = preview_cs(&farm, &d).unwrap();
        assert!(
            report.flags.iter().any(|f| f.kind == crate::script_library::risk::RiskKind::Files && f.reason.contains("Other/Helper.cs line 1")),
            "{:?}",
            report.flags
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
