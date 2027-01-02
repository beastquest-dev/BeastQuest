//! AQW build (Mugetsu): things the release player does on its own, without a launcher:
//! the window title, remembering that the Vulkan driver crashed on this PC (so the next start
//! uses DirectX 12), the "running on the built-in graphics" tip and the new-version notice.

use grimlite_bot::control::perf::{PerfField, PerfHolds};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use winit::window::Window;

/// BeastQuest desktop version (kept in sync with `Cargo.toml`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// --- Window title -------------------------------------------------------------------------

static TITLE_NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// "Mugetsu", plus notes such as "DirectX 12" or "update 1.0.2 available".
pub fn window_title() -> String {
    let notes = TITLE_NOTES.lock().unwrap_or_else(|e| e.into_inner());
    if notes.is_empty() {
        "BeastQuest".to_string()
    } else {
        format!("BeastQuest – {}", notes.join(" · "))
    }
}

pub fn add_title_note(note: impl Into<String>) {
    TITLE_NOTES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(note.into());
}

/// Mugetsu's own files (settings and markers) live in BeastQuest's settings folder, next to
/// Ruffle's settings (see `folders`). Always the default folder, as `mugetsu_args` needs it
/// before the options are parsed.
fn config_dir() -> Option<PathBuf> {
    Some(crate::folders::settings_dir())
}

// --- Switches -----------------------------------------------------------------------------
//
// Troubleshooting switches: each turns one drawing speed-up off, a check on, or the full log
// on. They used to be files put next to the program. A release build reads no file beside the
// app any more (a file someone else drops there could change how BeastQuest draws or what it
// logs): each switch is a toggle in BeastQuest's settings menu ("Troubleshooting switches"),
// saved in `switches.json` in the settings folder and used from the next start. A debug build
// still also reads a file beside the app, for development.

/// One switch: its name (the file it used to be) and what it does.
pub struct Switch {
    pub name: &'static str,
    pub hint: &'static str,
}

/// Every switch. `exe_flag` only ever answers for these names.
pub const SWITCHES: &[Switch] = &[
    Switch { name: "verbose-log", hint: "Full player log, game trace output included" },
    Switch { name: "safe-drawing", hint: "Every drawing speed-up off" },
    Switch { name: "no-lean-scripts", hint: "Frame scripts walk every branch" },
    Switch { name: "no-lean-frames", hint: "Frame building walks every branch" },
    Switch { name: "no-lean-render", hint: "Every picture drawn in full" },
    Switch { name: "no-page-blends", hint: "Blended layers drawn the plain way" },
    Switch { name: "no-shape-uploads", hint: "New shapes wait for the last picture" },
    Switch { name: "no-pick-bounds", hint: "The mouse pick walks every branch" },
    Switch { name: "no-sharp-snapshots", hint: "Skill and aura icons drawn as captured" },
    Switch { name: "no-early-scripts", hint: "New clips run their first scripts a frame later" },
    Switch { name: "lean-scripts", hint: "Brings lean frame scripts back under safe drawing" },
    Switch { name: "lean-frames", hint: "Brings lean frame building back under safe drawing" },
    Switch { name: "lean-render", hint: "Brings lean drawing back under safe drawing" },
    Switch { name: "page-blends", hint: "Brings page blends back under safe drawing" },
    Switch { name: "shape-uploads", hint: "Brings shape uploads back under safe drawing" },
    Switch { name: "pick-bounds", hint: "Brings the lean mouse pick back under safe drawing" },
    Switch { name: "sharp-snapshots", hint: "Brings sharp icons back under safe drawing" },
    Switch { name: "early-scripts", hint: "Brings early first scripts back under safe drawing" },
    Switch { name: "render-thread", hint: "Pictures recorded on their own thread" },
    Switch { name: "no-render-thread", hint: "No render thread, even with interpolation" },
    Switch { name: "no-entry-hold", hint: "Room entry does not wait for new shapes" },
    Switch { name: "shape-budget", hint: "New shapes upload a few each frame" },
    Switch { name: "no-shared-shapes", hint: "Shapes are not shared between clips" },
    Switch { name: "no-pass-merge", hint: "Drawing passes are not merged" },
    Switch { name: "slow-multiply", hint: "Multiply blends drawn the slow way" },
    Switch { name: "flash-aa", hint: "Flash-style edge smoothing (already on for the game)" },
    Switch { name: "msaa", hint: "Edges smoothed with MSAA instead of Flash-style" },
    Switch { name: "no-atlas", hint: "Cached layers not packed into atlas pages" },
    Switch { name: "no-cache-steps", hint: "Cached layers keep their exact size" },
    Switch { name: "no-glow-batch", hint: "Glows and shadows drawn one at a time" },
    Switch { name: "no-layer-cache", hint: "Layers are drawn again every frame" },
    Switch { name: "no-transient-memory", hint: "Graphics memory is not reused between frames" },
    Switch { name: "no-replay", hint: "Unchanged pictures are not replayed" },
    Switch { name: "no-shape-eviction", hint: "Unused shapes are kept, never let go" },
    Switch { name: "wait-for-shapes", hint: "Frames wait for all their new shapes" },
    Switch { name: "lean-verify", hint: "Check: lean walks compared with full walks (log)" },
    Switch { name: "lean-render-verify", hint: "Check: lean drawing compared with full (log)" },
    Switch { name: "pick-verify", hint: "Check: the lean mouse pick compared with full (log)" },
    Switch { name: "pick-stats", hint: "Check: mouse pick cost and counts (log)" },
    Switch { name: "layer-cache-check", hint: "Check: cached layers compared with fresh ones" },
    Switch { name: "memory-split", hint: "Check: where memory goes, in the log" },
    Switch { name: "no-heap-cleanup", hint: "Free memory is not given back every minute" },
    Switch { name: "heap-census", hint: "Check: what is in memory and what grew, in the log" },
];

/// Where the switches are saved (in the settings folder).
pub const SWITCHES_FILE: &str = "switches.json";

/// The switches this run started with.
static STARTUP_SWITCHES: OnceLock<Vec<String>> = OnceLock::new();

/// Whether switch `name` (one of `SWITCHES`) is on for this run: saved on when BeastQuest
/// started, or (in a debug build only) a file of that name next to the program.
pub fn exe_flag(name: &str) -> bool {
    let saved = STARTUP_SWITCHES.get_or_init(|| {
        // Tests never read the real settings folder.
        if cfg!(test) {
            return Vec::new();
        }
        config_dir()
            .map(|dir| read_switches(&dir.join(SWITCHES_FILE)).0)
            .unwrap_or_default()
    });
    let beside = || std::env::current_exe().is_ok_and(|exe| file_beside_program(&exe, name));
    switch_on(name, saved, beside, cfg!(debug_assertions))
}

/// `exe_flag`'s rule: a known switch is on when it is saved on, or, only when `read_beside` (a
/// debug build), when a file of its name is next to the program.
fn switch_on(name: &str, saved: &[String], beside: impl FnOnce() -> bool, read_beside: bool) -> bool {
    SWITCHES.iter().any(|switch| switch.name == name)
        && (saved.iter().any(|on| on == name) || (read_beside && beside()))
}

/// A file named `name` (or `name.txt`) next to the program `exe`, or next to the app bundle
/// that holds it. Read in debug builds only (see `exe_flag`).
fn file_beside_program(exe: &Path, name: &str) -> bool {
    let found = |dir: &Path| dir.join(name).exists() || dir.join(format!("{name}.txt")).exists();
    let Some(dir) = exe.parent() else {
        return false;
    };
    if found(dir) {
        return true;
    }
    // In BeastQuest.app the program is Contents/MacOS/beastquest, where nobody would put a
    // file: also look next to the app itself.
    dir.parent()
        .and_then(Path::parent)
        .filter(|bundle| bundle.extension().and_then(|ext| ext.to_str()) == Some("app"))
        .and_then(Path::parent)
        .is_some_and(found)
}

/// The saved switches in `path` (known names only), and whether the file was there but could
/// not be read as switches (then none are on, and the file is kept aside before a new save).
fn read_switches(path: &Path) -> (Vec<String>, bool) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (Vec::new(), false);
    };
    let parsed = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|value| {
        (value.get("version")?.as_u64()? == 1).then_some(())?;
        let names = value.get("on")?.as_array()?;
        Some(
            names
                .iter()
                .filter_map(|name| name.as_str())
                .filter(|name| SWITCHES.iter().any(|switch| switch.name == *name))
                .map(str::to_string)
                .collect::<Vec<_>>(),
        )
    });
    match parsed {
        Some(names) => (names, false),
        None => (Vec::new(), true),
    }
}

/// Saves switch `name` on or off in `path`, written whole to a new file and moved into place.
/// A file that could not be read is kept as `switches.json.bad` first, never emptied unseen.
fn write_switch(path: &Path, name: &str, on: bool) -> std::io::Result<()> {
    let (mut names, bad) = read_switches(path);
    if bad {
        let aside = path.with_extension("json.bad");
        if !aside.exists() {
            std::fs::copy(path, &aside)?;
        }
    }
    names.retain(|saved| saved != name);
    if on && SWITCHES.iter().any(|switch| switch.name == name) {
        names.push(name.to_string());
    }
    names.sort();
    names.dedup();
    let text = serde_json::json!({ "version": 1, "on": names }).to_string();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("json.new");
    std::fs::write(&temporary, format!("{text}\n"))?;
    std::fs::rename(&temporary, path)
}

/// The switches saved on now (what the next start uses), for the settings menu.
pub fn switches_saved() -> Vec<String> {
    config_dir().map(|dir| read_switches(&dir.join(SWITCHES_FILE)).0).unwrap_or_default()
}

/// Saves switch `name` on or off from the settings menu; used from the next start.
pub fn save_switch(name: &str, on: bool) {
    let Some(dir) = config_dir() else {
        return;
    };
    if let Err(err) = write_switch(&dir.join(SWITCHES_FILE), name, on) {
        tracing::warn!("Couldn't save the switch {name}: {err}");
    }
}

// --- Vulkan driver crashes ----------------------------------------------------------------
//
// Some graphics drivers crash inside their Vulkan driver while Mugetsu starts (e.g. Intel's
// igvk64.dll on 6th-10th gen laptop graphics), which used to make Mugetsu vanish without a
// word. `windows::install_crash_handler` catches that crash; if it happened in a driver
// while Vulkan was starting, it saves which file crashed, and from then on Mugetsu starts on
// DirectX 12 on this PC. Vulkan is tried again after a graphics driver update (the crashed
// file's path or date changes: drivers live in a new folder per version).

const VULKAN_CRASH_MARKER: &str = "mugetsu-vulkan-crashed.txt";

/// How long after the first frame a crash still counts as "while Vulkan was starting".
const VULKAN_STARTUP_WINDOW: Duration = Duration::from_secs(10);

static VULKAN_STARTING: AtomicBool = AtomicBool::new(false);
/// The same while DirectX 12 is starting (see `save_dx12_crash`).
static DX12_STARTING: AtomicBool = AtomicBool::new(false);
static FIRST_PRESENT: OnceLock<Instant> = OnceLock::new();

/// Called before the graphics API is started (again when another one is tried after it).
pub fn graphics_startup_begin(vulkan_wanted: bool, dx12_wanted: bool) {
    VULKAN_STARTING.store(vulkan_wanted, Ordering::SeqCst);
    DX12_STARTING.store(dx12_wanted, Ordering::SeqCst);
}

/// Called after every presented frame.
pub fn frame_presented() {
    // The first picture is shown: a start with hand-set hardware choices went well.
    if HARDWARE_STARTING.load(Ordering::Relaxed) {
        hardware_start_ended();
    }
    if (VULKAN_STARTING.load(Ordering::Relaxed) || DX12_STARTING.load(Ordering::Relaxed))
        && FIRST_PRESENT.get_or_init(Instant::now).elapsed() > VULKAN_STARTUP_WINDOW
    {
        VULKAN_STARTING.store(false, Ordering::Relaxed);
        DX12_STARTING.store(false, Ordering::Relaxed);
    }
}

#[cfg(windows)]
pub fn vulkan_starting() -> bool {
    VULKAN_STARTING.load(Ordering::SeqCst)
}

#[cfg(windows)]
pub fn dx12_starting() -> bool {
    DX12_STARTING.load(Ordering::SeqCst)
}

/// When the driver file was last changed (installed), as seconds since 1970.
fn modified_secs(file: &Path) -> Option<u64> {
    let modified = std::fs::metadata(file).ok()?.modified().ok()?;
    Some(
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
}

/// Remembers that the Vulkan driver crashed in `module` (full path of the crashed file).
/// Only Windows has the crash handler that calls this (see `windows::install_crash_handler`).
#[cfg(windows)]
pub fn save_vulkan_crash(module: &Path) {
    // A chosen "Vulkan" would bring the crash straight back on the restart.
    if saved_graphics() == Some(Graphics::Vulkan) {
        save_graphics(None);
    }
    write_crash_marker(VULKAN_CRASH_MARKER, module);
}

/// The record of a graphics API that crashed while starting: the crashed file and when it
/// was installed.
#[cfg(windows)]
fn write_crash_marker(marker: &str, module: &Path) {
    if let Some(dir) = config_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            dir.join(marker),
            format!(
                "{VERSION}\n{}\n{}\n",
                module.display(),
                modified_secs(module).unwrap_or(0)
            ),
        );
    }
}

// --- DirectX 12 crashes ---------------------------------------------------------------------
//
// DirectX 12 is the default on Windows since 2.0 (it runs as fast or faster than Vulkan and
// its drivers hold far less memory). The same safety net as for Vulkan, the other way round:
// a crash in the graphics driver or in Direct3D's own files while DirectX 12 is starting is
// remembered, and from then on Mugetsu starts on Vulkan on this PC, until the crashed file
// changes (a driver or Windows update).

const DX12_CRASH_MARKER: &str = "mugetsu-dx12-crashed.txt";

/// Remembers that DirectX 12 crashed in `module` (full path of the crashed file) while
/// Mugetsu was starting. Only Windows has the crash handler that calls this.
#[cfg(windows)]
pub fn save_dx12_crash(module: &Path) {
    // A chosen "DirectX 12" would bring the crash straight back on the restart.
    if saved_graphics() == Some(Graphics::Dx12) {
        save_graphics(None);
    }
    write_crash_marker(DX12_CRASH_MARKER, module);
}

/// The file DirectX 12 crashed in on this PC while starting, if that still applies (see
/// `vulkan_crashed_before`).
pub fn dx12_crashed_before() -> Option<PathBuf> {
    crash_marker(DX12_CRASH_MARKER)
}

/// The graphics API the player picked in the title-bar menu (`windows::add_graphics_menu`),
/// saved in this file as "vulkan" or "dx12"; no file means automatic. On macOS the file holds
/// "metal" (the only backend the AQW build offers there).
const GRAPHICS_CHOICE_FILE: &str = "mugetsu-graphics.txt";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Graphics {
    #[cfg(not(target_os = "macos"))]
    Vulkan,
    #[cfg(windows)]
    Dx12,
    #[cfg(not(target_os = "macos"))]
    Gl,
    #[cfg(not(target_os = "macos"))]
    SoftwareCpu,
    #[cfg(target_os = "macos")]
    Metal,
}

impl Graphics {
    /// Persisted tag in `mugetsu-graphics.txt`.
    pub fn arg(self) -> &'static str {
        match self {
            #[cfg(not(target_os = "macos"))]
            Graphics::Vulkan => "vulkan",
            #[cfg(windows)]
            Graphics::Dx12 => "dx12",
            #[cfg(not(target_os = "macos"))]
            Graphics::Gl => "gl",
            #[cfg(not(target_os = "macos"))]
            Graphics::SoftwareCpu => "cpu",
            #[cfg(target_os = "macos")]
            Graphics::Metal => "metal",
        }
    }

    /// CLI value passed to `--graphics` (Ruffle's presentation surface backend).
    /// `SoftwareCpu` uses `vello_cpu` for Flash rendering and `default` for the swapchain surface.
    pub fn cli_graphics_arg(self) -> &'static str {
        match self {
            #[cfg(not(target_os = "macos"))]
            Graphics::SoftwareCpu => "default",
            other => other.arg(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            #[cfg(not(target_os = "macos"))]
            Graphics::Vulkan => "Vulkan",
            #[cfg(windows)]
            Graphics::Dx12 => "DirectX 12",
            #[cfg(not(target_os = "macos"))]
            Graphics::Gl => "OpenGL",
            #[cfg(not(target_os = "macos"))]
            Graphics::SoftwareCpu => "CPU 2D",
            #[cfg(target_os = "macos")]
            Graphics::Metal => "Metal",
        }
    }
}

/// Whether Mugetsu runs with its own AQW settings (no movie given on the command line), where
/// its graphics choice applies (see `main::mugetsu_args`).
static PLAYS_AQW: AtomicBool = AtomicBool::new(false);

pub fn set_plays_aqw() {
    PLAYS_AQW.store(true, Ordering::Relaxed);
}

pub fn plays_aqw() -> bool {
    PLAYS_AQW.load(Ordering::Relaxed)
}

pub fn saved_graphics() -> Option<Graphics> {
    let text = std::fs::read_to_string(config_dir()?.join(GRAPHICS_CHOICE_FILE)).ok()?;
    match text.trim() {
        #[cfg(not(target_os = "macos"))]
        "vulkan" => Some(Graphics::Vulkan),
        #[cfg(windows)]
        "dx12" => Some(Graphics::Dx12),
        #[cfg(not(target_os = "macos"))]
        "gl" => Some(Graphics::Gl),
        #[cfg(not(target_os = "macos"))]
        "cpu" => Some(Graphics::SoftwareCpu),
        #[cfg(target_os = "macos")]
        "metal" => Some(Graphics::Metal),
        _ => None,
    }
}

/// Only Windows and Linux have a graphics choice in the title-bar menu; macOS always uses Metal.
#[cfg(any(windows, target_os = "linux"))]
pub fn save_graphics(choice: Option<Graphics>) {
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(GRAPHICS_CHOICE_FILE);
    match choice {
        Some(graphics) => {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, format!("{}\n", graphics.arg()));
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Frame interpolation (title-bar menu, off by default; see `ruffle_core::frame_interpolation`):
/// this file exists while it's on.
const INTERPOLATION_FILE: &str = "mugetsu-interpolation.txt";

pub fn saved_interpolation() -> bool {
    config_dir().is_some_and(|dir| dir.join(INTERPOLATION_FILE).exists())
}

pub fn save_interpolation(on: bool) {
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(INTERPOLATION_FILE);
    if on {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(path, "on\n");
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// A choice in Mugetsu's settings, in the game's right-click menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Interpolation(bool),
    /// A graphics API picked in a menu: asked about first (see `gui::prompt`).
    Graphics(Option<Graphics>),
    /// The same, confirmed: saved, and Mugetsu starts again after closing normally.
    RestartWithGraphics(Option<Graphics>),
    /// Mugetsu starts again after closing normally, with everything as it is saved (asked
    /// for after frame interpolation was turned on: see `render_thread_needs_restart`).
    Restart,
    ShowFps(bool),
    /// Uncapped frame pacing picked in a menu (see `uncapped`): set as picked. (It was asked
    /// about first; the user: no other game asks, and the menu's hint says what it is for.)
    Uncapped(bool),
    FpsLimit(FpsLimit),
    /// Performance mode (see `Performance`).
    Performance(Performance),
    /// The memory limit in MB, 0 for none (see `memory_limit_mb`).
    MemoryLimit(u32),
    /// Everything that can be freed is freed now (see `app::free_memory`).
    FreeMemory,
    /// Options > Performance's saved settings changed (see `grimlite_egui::perf`).
    PerfSettings(grimlite_egui::perf::SettingsChange),
    /// A Lag Killer preset picked in Options > Performance: applied to every tab.
    LagPreset(grimlite_egui::perf::LagPreset),
    /// The game is rebuilt in this process (every tab back at the login screen), freeing
    /// what the old one held (Options > Performance, or the memory warning's button).
    RestartGame,
}

/// Something Mugetsu tells the player in the game window (see `gui::prompt`). These were
/// message boxes from background threads, which could open behind the game.
pub enum Notice {
    /// Running on `chosen` (built-in graphics) although the PC has `dedicated`.
    BuiltInGraphics {
        chosen: String,
        dedicated: String,
    },
    /// Slow on the built-in graphics `chip` at AQW's Quality `quality` (High or Medium).
    QualityLow {
        chip: String,
        quality: &'static str,
    },
    /// Still slow on the built-in graphics `chip` at Quality Low: Performance mode at
    /// `level` is offered (see `performance_offer_tick`).
    PerformanceMode {
        chip: String,
        level: Performance,
    },
    /// Vulkan isn't available, so `name` is used; `slower` unless that's DirectX 12.
    VulkanUnavailable {
        name: &'static str,
        slower: bool,
    },
    /// BeastQuest's memory passed the warning level of Options > Performance.
    MemoryHigh { now_mb: u64, warn_mb: u32 },
    /// The last start ended before its first picture with hand-set hardware choices: these
    /// (`turned_off`, in plain words) are on Auto now, the old settings kept as `kept_as`
    /// (see `settle_hardware_start`).
    SafeStart { turned_off: Vec<String>, kept_as: String },
}

/// Opens Windows' per-program graphics settings (the built-in graphics notice's button).
pub fn open_graphics_settings() {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let explorer = std::path::PathBuf::from(root).join("explorer.exe");
        let _ = std::process::Command::new(explorer)
            .arg("ms-settings:display-advancedgraphics")
            .spawn();
    }
}

/// Set when Mugetsu should start again once it has closed (see `Setting::RestartWithGraphics`).
static START_AGAIN: AtomicBool = AtomicBool::new(false);

pub fn start_again_after_exit() {
    START_AGAIN.store(true, Ordering::Relaxed);
}

pub fn should_start_again() -> bool {
    START_AGAIN.load(Ordering::Relaxed)
}

/// Set once `start_again_now` has started the new Mugetsu.
static STARTED_AGAIN: AtomicBool = AtomicBool::new(false);

/// Whether the new Mugetsu was started already (a crash while closing starts it if not, see
/// `windows::crash_filter`).
#[cfg(windows)]
pub fn started_again() -> bool {
    STARTED_AGAIN.load(Ordering::Relaxed)
}

/// Environment variable carrying the previous process PID across an automatic restart.
const RESTARTED_FROM: &str = "GRIMLITE_RESTARTED_FROM";

/// Starts BeastQuest again (after `should_start_again`) as soon as this process has let go of the
/// player and the graphics device (the end of `App::exiting`), not at the very end: a switch
/// from DirectX 12 crashed in D3D12Core.dll in what's left of the shutdown, before the restart.
/// The new process waits for this one to end before it starts (see `wait_for_restarted_from`).
pub fn start_again_now() {
    #[cfg(target_os = "linux")]
    let appimage = grimlite_bot::home_path::appimage();
    #[cfg(not(target_os = "linux"))]
    let appimage = None;
    let Some(exe) = appimage.or_else(|| std::env::current_exe().ok()) else {
        return;
    };
    let mut command = std::process::Command::new(exe);
    command
        .args(std::env::args_os().skip(1))
        .env(RESTARTED_FROM, std::process::id().to_string());
    for var in SET_HERE.get().into_iter().flatten() {
        command.env_remove(var);
    }
    let started = command.spawn();
    STARTED_AGAIN.store(started.is_ok(), Ordering::Relaxed);
}

/// In a process started by `start_again_now`: waits (up to 10 s) for the previous one to end,
/// so its last log lines are written and its graphics device is gone before this one creates
/// its own. Called first thing in `main`.
pub fn wait_for_restarted_from() {
    let Some(pid) = std::env::var(RESTARTED_FROM)
        .ok()
        .and_then(|pid| pid.parse::<u32>().ok())
    else {
        return;
    };
    // SAFETY: called at the start of `main`, before any other thread exists. Removed so that a
    // later start from this process doesn't wait for a process id that may have been reused.
    unsafe { std::env::remove_var(RESTARTED_FROM) };
    let timeout = Duration::from_secs(10);
    #[cfg(windows)]
    crate::windows::wait_for_process(pid, timeout);
    #[cfg(unix)]
    {
        // (`/proc` was polled here, which macOS does not have: the new process started at
        // once, while the old one still held its window and graphics device.)
        let started = Instant::now();
        while process_exists(pid) && started.elapsed() < timeout {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Whether a process with this id exists: `kill(pid, 0)` sends nothing and only checks (it
/// fails with ESRCH once the process is gone; EPERM means it exists but is not ours).
#[cfg(unix)]
fn process_exists(pid: u32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 only checks that the process exists and may be signalled.
    if unsafe { kill(pid, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(1) // EPERM
}

/// The settings as they are now, for the menu.
#[derive(Clone, Copy, Debug)]
pub struct MenuSettings {
    pub interpolation: bool,
    pub graphics: Option<Graphics>,
    /// Whether the graphics choice applies (Windows and Linux, playing AQW).
    pub graphics_choice: bool,
    pub show_fps: bool,
    pub uncapped: bool,
    pub fps_limit: FpsLimit,
    pub performance: Performance,
    pub memory_limit_mb: u32,
}

impl MenuSettings {
    pub fn now() -> Self {
        Self {
            interpolation: ruffle_core::frame_interpolation::enabled(),
            graphics: saved_graphics(),
            graphics_choice: (cfg!(windows) || cfg!(target_os = "linux")) && plays_aqw(),
            show_fps: show_fps(),
            uncapped: uncapped(),
            fps_limit: fps_limit(),
            performance: performance(),
            memory_limit_mb: memory_limit_mb(),
        }
    }
}

// --- Memory limit -------------------------------------------------------------------------
//
// Mugetsu keeps things it may need again: the shapes of rooms and players seen in the last
// minutes, spare textures, and memory its allocator holds for the next request. On a PC with
// little RAM a player may want less of that than Mugetsu would keep by itself. With a limit
// set (the menu's "Memory limit"), `app::memory_watch` frees all of it whenever the process's
// committed memory is over the limit. It is a target, not a cap: what is on screen and the
// game's own data stay, and what was freed is made again when it is needed, which can show as
// a short stutter. On macOS on by default since 2026-12-20 (`DEFAULT_MEMORY_LIMIT_MB`), off
// elsewhere.

/// The limit when none was saved, in MB: on macOS 2 GB (the phase 1 memory work of
/// 2026-12-20: a long session's caches are trimmed without the player setting anything),
/// elsewhere none.
pub const DEFAULT_MEMORY_LIMIT_MB: u32 = if cfg!(target_os = "macos") { 2048 } else { 0 };

/// Holds the limit in MB while one is set; no file means none.
const MEMORY_LIMIT_FILE: &str = "mugetsu-memory-limit.txt";

/// Default memory limit (MB) applied in memory when running on a software graphics adapter
/// (`wgpu::DeviceType::Cpu`) and the user has not explicitly configured a limit.
const SOFTWARE_DEFAULT_MEMORY_LIMIT_MB: u32 = 640;

static MEMORY_LIMIT_MB: AtomicU32 = AtomicU32::new(0);
static MEMORY_LIMIT_USER_SET: AtomicBool = AtomicBool::new(false);

/// Reads the saved limit. (`RUFFLE_TEST_MEMORY_LIMIT_MB=<n>`, testing: instead of it.)
pub fn load_memory_limit() {
    let saved = std::env::var("RUFFLE_TEST_MEMORY_LIMIT_MB")
        .ok()
        .or_else(|| {
            config_dir().and_then(|dir| std::fs::read_to_string(dir.join(MEMORY_LIMIT_FILE)).ok())
        });
    let user_set = saved.is_some();
    let mb = saved
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(if user_set { 0 } else { DEFAULT_MEMORY_LIMIT_MB });
    MEMORY_LIMIT_MB.store(mb, Ordering::Relaxed);
    MEMORY_LIMIT_USER_SET.store(user_set, Ordering::Relaxed);
}

/// The memory limit in MB; 0 when there is none.
pub fn memory_limit_mb() -> u32 {
    PERF_HOLDS
        .value(PerfField::MemoryLimitMb)
        .map_or_else(|| MEMORY_LIMIT_MB.load(Ordering::Relaxed), |mb| mb as u32)
}

/// Performance settings an AI agent keeps at a value for a while (`perf.settings.hold`): they
/// show over the player's own, which stay saved as they are. A setting the player changes here
/// is held no more.
pub static PERF_HOLDS: PerfHolds = PerfHolds::new();

pub fn set_memory_limit_mb(mb: u32) {
    PERF_HOLDS.owner_set(PerfField::MemoryLimitMb);
    MEMORY_LIMIT_MB.store(mb, Ordering::Relaxed);
    MEMORY_LIMIT_USER_SET.store(true, Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(MEMORY_LIMIT_FILE);
    if mb == 0 {
        if is_software_adapter() || DEFAULT_MEMORY_LIMIT_MB != 0 {
            // Persist an explicit "Off" so a restart does not apply a default limit again
            // (the software adapter's, or `DEFAULT_MEMORY_LIMIT_MB`).
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, "0\n");
        } else {
            let _ = std::fs::remove_file(path);
        }
    } else {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(path, mb.to_string());
    }
}

/// The process's memory in MB: its working set (the RAM it holds right now; Task Manager's
/// "Memory" column is this without the pages shared with other processes) and its committed
/// memory (everything the system has promised it, which on Windows includes the backing of
/// its graphics memory: 2,500 MB against a working set of 1,100 in a town on DirectX 12).
///
/// The memory limit counted the committed memory at first (freeing moves it by 250-900 MB
/// and the working set by about 100, measured 2026-11-15). The user's decision of
/// 2026-11-16: it counts what Task Manager shows (`task_manager_mb`), so that the limit, the
/// menu's "Now:" line and the number people look at are the same one, with presets of 1, 2
/// and 3 GB. What brings that figure down in a long session is the freeing of unused movie
/// libraries (core's `Library::sweep_movie_libraries`), not this limit's own freeing.
pub fn process_memory_mb() -> (u64, u64) {
    let mut working_set = 0usize;
    let mut commit = 0usize;
    let mut zero = [0usize; 6];
    // SAFETY: plain out-pointers.
    unsafe {
        let [a, b, c, e, f, g] = &mut zero;
        libmimalloc_sys::mi_process_info(a, b, c, &mut working_set, e, &mut commit, f, g);
    }
    ((working_set as u64) >> 20, (commit as u64) >> 20)
}

/// The figure the system's task manager shows for the process, in MB: on Windows its
/// private working set (the RAM it holds that no other process shares), from the system; where
/// that cannot be read (Windows before 10 22H2, other systems) the whole working set, which
/// is a little more.
pub fn task_manager_mb() -> u64 {
    #[cfg(windows)]
    {
        // `PROCESS_MEMORY_COUNTERS_EX2` (psapi.h): the last two fields are what EX2 adds.
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
            private_usage: usize,
            private_working_set_size: usize,
            shared_commit_usage: u64,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(
                process: *mut std::ffi::c_void,
                counters: *mut Counters,
                cb: u32,
            ) -> i32;
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
        }
        let mut counters = Counters {
            cb: size_of::<Counters>() as u32,
            ..Default::default()
        };
        // SAFETY: `counters` is a valid, writable structure of the size given; the handle is
        // the pseudo-handle of this process.
        let read = unsafe {
            K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) != 0
        };
        if read && counters.private_working_set_size > 0 {
            return (counters.private_working_set_size as u64) >> 20;
        }
    }
    // macOS: the physical footprint, what Activity Monitor's Memory column shows (compressed
    // pages and the GPU buffers this process owns included). mimalloc's resident figure left
    // both out and read far below what the system charged BeastQuest.
    #[cfg(target_os = "macos")]
    if let Some(bytes) = grimlite_egui::system::phys_footprint_bytes() {
        return bytes >> 20;
    }
    process_memory_mb().0
}

/// What the memory limit is compared with right now, in MB, for the menu (which is drawn up
/// to a thousand times a second: read once a second at the most).
pub fn memory_now_mb() -> u64 {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, u64)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    match *last {
        Some((at, mb)) if at.elapsed() < std::time::Duration::from_secs(1) => mb,
        _ => {
            let mb = task_manager_mb();
            *last = Some((std::time::Instant::now(), mb));
            mb
        }
    }
}

// --- Performance mode ---------------------------------------------------------------------
//
// A weak graphics chip (a laptop's built-in one) spends its time filling pixels: the game is
// drawn with hundreds of blended layers over each other. In Performance mode the game is
// drawn at a share of the window's width and height and that picture is stretched over the
// window (the movie's picture is a texture drawn onto the window anyway, see `gui::movie`):
// at 70 % of each side the chip fills half the pixels, which was worth about 40 % more
// pictures a second on built-in graphics. The picture gets softer, the game's own text
// included; Mugetsu's menu and FPS counter stay sharp. Off by default: a graphics card that
// is not the limit gains nothing from it.

/// How much of the window's resolution the game is drawn at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Performance {
    #[default]
    Off,
    Balanced,
    Fast,
    /// One game pixel per point of the window: on a Retina screen (2 pixels a point) a quarter
    /// of the pixels, stretched over the window. Without Retina, the same as `Off`.
    Logical,
}

impl Performance {
    /// The share of the window's width and height the game is drawn at.
    pub fn scale(self) -> f64 {
        match self {
            Performance::Off => 1.0,
            Performance::Balanced => 0.85,
            Performance::Fast => 0.7,
            Performance::Logical => logical_scale(window_scale_factor()),
        }
    }

    fn from_saved(text: &str) -> Self {
        match text.trim() {
            "balanced" => Performance::Balanced,
            "fast" => Performance::Fast,
            "logical" => Performance::Logical,
            _ => Performance::Off,
        }
    }

    fn from_index(index: u8) -> Self {
        match index {
            1 => Performance::Balanced,
            2 => Performance::Fast,
            3 => Performance::Logical,
            _ => Performance::Off,
        }
    }
}

/// Holds "balanced", "fast" or "logical" while Performance mode is on; no file means off (or "off" when
/// explicitly disabled on a software graphics adapter).
const PERFORMANCE_FILE: &str = "mugetsu-performance.txt";

static PERFORMANCE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static PERFORMANCE_USER_SET: AtomicBool = AtomicBool::new(false);

/// Reads the saved choice. (`RUFFLE_TEST_PERFORMANCE=balanced|fast`, testing: instead of it.)
pub fn load_performance() {
    let saved = std::env::var("RUFFLE_TEST_PERFORMANCE").ok().or_else(|| {
        config_dir().and_then(|dir| std::fs::read_to_string(dir.join(PERFORMANCE_FILE)).ok())
    });
    let user_set = saved.is_some();
    let level = saved
        .as_deref()
        .map_or(Performance::Off, Performance::from_saved);
    PERFORMANCE.store(level as u8, Ordering::Relaxed);
    PERFORMANCE_USER_SET.store(user_set, Ordering::Relaxed);
}

pub fn performance() -> Performance {
    Performance::from_index(
        PERF_HOLDS
            .value(PerfField::RenderScale)
            .map_or_else(|| PERFORMANCE.load(Ordering::Relaxed), |level| level as u8),
    )
}

pub fn set_performance(level: Performance) {
    PERF_HOLDS.owner_set(PerfField::RenderScale);
    PERFORMANCE.store(level as u8, Ordering::Relaxed);
    PERFORMANCE_USER_SET.store(true, Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(PERFORMANCE_FILE);
    let text = match level {
        Performance::Off => {
            if is_software_adapter() {
                // Persist explicit "Off" choice on software adapters so restart does not
                // re-apply the automatic software default.
                "off\n"
            } else {
                let _ = std::fs::remove_file(path);
                return;
            }
        }
        Performance::Balanced => "balanced\n",
        Performance::Fast => "fast\n",
        Performance::Logical => "logical\n",
    };
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(path, text);
}

/// The window's points-to-pixels factor (2 on a Retina screen), kept up to date by the GUI
/// (`GuiController::sync_active_viewport_dimensions`) for `Performance::Logical`.
static WINDOW_SCALE_FACTOR_BITS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0x3FF0_0000_0000_0000); // 1.0

pub fn set_window_scale_factor(factor: f64) {
    if factor.is_finite() && factor > 0.0 {
        WINDOW_SCALE_FACTOR_BITS.store(factor.to_bits(), Ordering::Relaxed);
    }
}

pub fn window_scale_factor() -> f64 {
    f64::from_bits(WINDOW_SCALE_FACTOR_BITS.load(Ordering::Relaxed))
}

/// `Performance::Logical`'s share for a window with this scale factor: one pixel per point,
/// never more than the window has.
fn logical_scale(factor: f64) -> f64 {
    if factor > 1.0 { 1.0 / factor } else { 1.0 }
}

/// The share of the window's width and height the game is drawn at (1 without Performance
/// mode), lower while the shown tab is lowered in the background (see
/// `set_background_lowered`). The user's own choice is read each time, so one made while
/// lowered is the one that comes back.
pub fn render_scale() -> f64 {
    grimlite_egui::background_quality::drawn_scale(
        performance().scale(),
        BACKGROUND_LOWERED.load(Ordering::Relaxed),
    )
}

/// Whether the shown tab is drawn at the background scale ("Lower quality in background").
static BACKGROUND_LOWERED: AtomicBool = AtomicBool::new(false);

/// The tab whose stage quality goes to Low while lowered (`active`), or `None`: none while not
/// lowered, and none when the renderer draws its own smooth edges (`own_edges`, see
/// `smooth_edges_for`). There a lower quality saves nothing and only changes what the game
/// looks like (and, with Flash-style edges, swaps the process-wide edge mode, so a long hide
/// would cost a tessellation of every shape on screen when shown); only the render scale drops.
pub fn background_quality_tab(lower: bool, own_edges: bool, active: Option<u64>) -> Option<u64> {
    if lower && !own_edges { active } else { None }
}

/// Whether the renderer draws its own smooth edges, so a lower stage quality saves nothing:
/// Flash-style edges on wgpu (`flash_aa`), or the CPU renderer (`vello_cpu`, analytic edges at
/// any quality; it turns the Flash-style switch off, so that switch alone reads as MSAA there).
/// Only MSAA on wgpu draws less at Low.
pub fn smooth_edges_for(flash_aa: bool, cpu_renderer: bool) -> bool {
    flash_aa || cpu_renderer
}

/// `smooth_edges_for` the renderer this run draws with.
pub fn renderer_smooths_edges() -> bool {
    smooth_edges_for(ruffle_render::tessellator::flash_aa_switch(), crate::cpu_renderer_in_use())
}

/// Draws the shown tab at the background scale, or at the user's own again. -> whether it
/// changed (the movie's size then needs working out again, as after a resize).
pub fn set_background_lowered(on: bool) -> bool {
    BACKGROUND_LOWERED.swap(on, Ordering::Relaxed) != on
}

/// A length of the window in the pixels the game is drawn at: the same without Performance
/// mode; never 0 for a length that is not.
pub fn drawn_len(len: u32) -> u32 {
    let scale = render_scale();
    if scale == 1.0 || len == 0 {
        len
    } else {
        ((f64::from(len) * scale).round() as u32).max(1)
    }
}

// --- Options > Performance ----------------------------------------------------------------
//
// The warning level, slowing down in the background, the FPS cap and the Lag Killer preset,
// saved in `grimlite_egui::perf::SETTINGS_FILE` next to the files above. (The memory limit and
// the render scale keep their own files: the right-click menu sets those too.)

static PERF_SETTINGS: std::sync::Mutex<Option<grimlite_egui::perf::PerfSettings>> =
    std::sync::Mutex::new(None);

/// `PerfSettings::slow_in_background`, read on every turn of the event loop without a lock.
static SLOW_IN_BACKGROUND: AtomicBool = AtomicBool::new(true);

pub fn slow_in_background() -> bool {
    PERF_HOLDS
        .value(PerfField::SlowInBackground)
        .map_or_else(|| SLOW_IN_BACKGROUND.load(Ordering::Relaxed), |on| on != 0)
}

// --- Hardware settings (Options > Performance > Advanced) ----------------------------------
//
// GPU, render and present threads, worker threads and anti-aliasing, saved in their own file
// (`grimlite_egui::perf::HARDWARE_FILE`). They are read once, before any thread exists, and take
// effect at the next start; the defaults are what BeastQuest did before they existed.

fn hardware_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(grimlite_egui::perf::HARDWARE_FILE))
}

/// The hardware settings as saved when this run started (the defaults in tests), or Auto
/// when the last start died before its first picture with hand-set choices (see
/// `hardware_for_start`).
pub fn hardware_at_start() -> &'static grimlite_egui::perf::HardwareSettings {
    static AT_START: OnceLock<grimlite_egui::perf::HardwareSettings> = OnceLock::new();
    AT_START.get_or_init(|| {
        if cfg!(test) {
            return Default::default();
        }
        config_dir().map(|dir| hardware_for_start(&dir)).unwrap_or_default()
    })
}

// --- Safe start after a hand-set hardware choice ------------------------------------------
//
// A hardware choice made by hand in Options > Performance > Advanced (a graphics card, the
// render or present thread, worker threads, MSAA) is used from the next start. Should one of
// them crash BeastQuest before it shows anything (the present thread has never been run on
// Linux or macOS), every later start would crash the same way. So a start with hand-set
// choices leaves `HARDWARE_STARTING_FILE` until its first picture is shown (or it quits
// normally before that); finding it, the next start runs with every choice on Auto, keeps the
// saved file under a dated name and tells the player once. That start has no hand-set choices,
// so it leaves no marker: a second crash in a row is an ordinary crash, never a loop.
//
// Only read before the single-instance lock (`hardware_for_start`, from `launch_args`): a
// second copy started while the first is still starting must not move its files. The files
// are moved and the marker written once the lock is held (`settle_hardware_start`).

/// Left while a start with hand-set hardware choices has not shown its first picture.
const HARDWARE_STARTING_FILE: &str = "beastquest-hardware-starting.txt";

/// Whether this run left `HARDWARE_STARTING_FILE` (cleared at the first picture).
static HARDWARE_STARTING: AtomicBool = AtomicBool::new(false);

/// What the safe start turned off, for the player (see `Notice::SafeStart`).
static SAFE_START_NOTICE: Mutex<Option<SafeStart>> = Mutex::new(None);

/// A start that fell back to Auto: the hand-set `turned_off` choices, in plain words, and
/// the file name the old settings are kept under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafeStart {
    pub turned_off: Vec<String>,
    pub kept_as: String,
}

/// The hand-set choices in `settings`, in plain words; none when everything is on Auto.
fn hand_set_choices(settings: &grimlite_egui::perf::HardwareSettings) -> Vec<String> {
    use grimlite_egui::perf::{AntiAliasing, Toggle};
    let mut choices = Vec::new();
    if let Some(gpu) = &settings.gpu {
        choices.push(format!("graphics {gpu}"));
    }
    for (what, toggle) in [
        ("render thread", settings.render_thread),
        ("present thread", settings.present_thread),
    ] {
        if toggle != Toggle::Auto {
            choices.push(format!("{what} {}", toggle.label()));
        }
    }
    if settings.worker_threads != 0 {
        choices.push(format!("{} worker threads", settings.worker_threads));
    }
    if settings.anti_aliasing != AntiAliasing::default() {
        choices.push(format!("{} edges", settings.anti_aliasing.label()));
    }
    choices
}

/// The settings a start in `dir` uses: as saved, or the defaults (Auto) when the last start
/// died before its first picture with hand-set choices. Reads only.
fn hardware_for_start(dir: &Path) -> grimlite_egui::perf::HardwareSettings {
    if dir.join(HARDWARE_STARTING_FILE).exists() {
        grimlite_egui::perf::HardwareSettings::default()
    } else {
        grimlite_egui::perf::HardwareSettings::load(&dir.join(grimlite_egui::perf::HARDWARE_FILE))
    }
}

/// Once the single-instance lock is held, at `now`: when the last start in `dir` died
/// before its first picture, keeps the saved file under a dated name (never deleted) and
/// returns what was turned off; then leaves the marker if `started` (what this run uses) has
/// hand-set choices. Returns whether the marker was left.
fn settle_start(
    dir: &Path,
    started: &grimlite_egui::perf::HardwareSettings,
    now: chrono::DateTime<chrono::Local>,
) -> (Option<SafeStart>, bool) {
    let marker = dir.join(HARDWARE_STARTING_FILE);
    let mut safe = None;
    if marker.exists() {
        let saved = dir.join(grimlite_egui::perf::HARDWARE_FILE);
        let turned_off = hand_set_choices(&grimlite_egui::perf::HardwareSettings::load(&saved));
        let stamp = now.format("%Y%m%d-%H%M%S");
        let mut kept = dir.join(format!("beastquest-hardware-crashed-{stamp}.txt"));
        let mut n = 2;
        while kept.exists() {
            kept = dir.join(format!("beastquest-hardware-crashed-{stamp}-{n}.txt"));
            n += 1;
        }
        if saved.exists() {
            // A rename keeps the file whole; should it fail, a copy, and the saved file set
            // back to Auto (it must not hold the choices that crashed).
            if std::fs::rename(&saved, &kept).is_err()
                && std::fs::copy(&saved, &kept).is_ok()
            {
                let _ = std::fs::write(&saved, grimlite_egui::perf::HardwareSettings::default().to_text());
            }
        }
        let _ = std::fs::remove_file(&marker);
        if !turned_off.is_empty() {
            let kept_as = kept
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            safe = Some(SafeStart { turned_off, kept_as });
        }
    }
    let left = !hand_set_choices(started).is_empty()
        && std::fs::create_dir_all(dir).is_ok()
        && std::fs::write(&marker, started.to_text()).is_ok();
    (safe, left)
}

/// Clears the marker this run left in `dir`: its first picture is shown, or it quits
/// normally before that.
fn start_went_well(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(HARDWARE_STARTING_FILE));
}

/// Called in `main` once the single-instance lock is held (see the section above).
pub fn settle_hardware_start() {
    let Some(dir) = config_dir() else {
        return;
    };
    let (safe, left) = settle_start(&dir, hardware_at_start(), chrono::Local::now());
    HARDWARE_STARTING.store(left, Ordering::SeqCst);
    if let Some(safe) = safe {
        tracing::warn!(
            "The last start ended before its first picture with hand-set hardware choices ({}); they are on Auto for this start, the old settings kept as {}",
            safe.turned_off.join(", "),
            safe.kept_as
        );
        *SAFE_START_NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(safe);
    }
}

/// The safe start's notice, the first time it is asked for (see `settle_hardware_start`).
pub fn take_safe_start_notice() -> Option<Notice> {
    take_safe_start(&SAFE_START_NOTICE).map(|safe| Notice::SafeStart {
        turned_off: safe.turned_off,
        kept_as: safe.kept_as,
    })
}

fn take_safe_start(pending: &Mutex<Option<SafeStart>>) -> Option<SafeStart> {
    pending.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// The first picture was shown, or BeastQuest is quitting normally: this start went well.
pub fn hardware_start_ended() {
    if HARDWARE_STARTING.swap(false, Ordering::SeqCst)
        && let Some(dir) = config_dir()
    {
        start_went_well(&dir);
    }
}

/// What the next start uses: the last saved (`save_hardware`), else as this run started.
static HARDWARE_SAVED: Mutex<Option<grimlite_egui::perf::HardwareSettings>> = Mutex::new(None);

pub fn saved_hardware() -> grimlite_egui::perf::HardwareSettings {
    HARDWARE_SAVED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| hardware_at_start().clone())
}

/// Saves a change from Options > Performance; it takes effect at the next start.
pub fn save_hardware(settings: grimlite_egui::perf::HardwareSettings) {
    tracing::info!(
        target: "ruffle_aqw_perf",
        "hardware settings saved for the next start: {}",
        settings.to_text().trim().replace('\n', ", ")
    );
    if let Some(path) = hardware_path()
        && let Err(error) = settings.save(&path)
    {
        tracing::warn!(
            "Couldn't save the hardware settings to {}: {error}",
            grimlite_bot::home_path::display_path(&path)
        );
    }
    *HARDWARE_SAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings);
}

/// Flash-style edge smoothing (light on laptops) unless MSAA was picked in Options >
/// Performance or the `msaa` switch is on (the way back should an item look wrong).
pub fn flash_aa_on() -> bool {
    flash_aa_for(exe_flag("msaa"), hardware_at_start().anti_aliasing)
}

fn flash_aa_for(msaa_switch: bool, picked: grimlite_egui::perf::AntiAliasing) -> bool {
    !msaa_switch && picked == grimlite_egui::perf::AntiAliasing::FlashStyle
}

/// What the Performance window shows about the hardware: the settings (saved now and as this
/// run started), what this run uses (`cpu_renderer`: the game is drawn by `vello_cpu`, see
/// `hardware_in_use`), the adapters `gpus` found, cores and memory.
pub fn hardware_view(
    gpus: Vec<grimlite_egui::perf::GpuInfo>,
    gpu_in_use: String,
    cpu_renderer: bool,
) -> grimlite_egui::perf::HardwareView {
    use grimlite_egui::perf::HardwareView;
    HardwareView {
        saved: saved_hardware(),
        started: hardware_at_start().clone(),
        in_use: hardware_in_use(
            gpu_in_use,
            cpu_renderer,
            ruffle_render_wgpu::render_thread::enabled(),
            ruffle_render_wgpu::present::PresentThread::enabled(),
            ruffle_render::tessellator::flash_aa_switch(),
        ),
        gpus,
        cores: std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
        total_memory_mb: total_memory_mb(),
    }
}

/// What this run draws with. The render and present threads and both kinds of wgpu edges are
/// wgpu's: under the CPU renderer none of them runs, whatever their switches say, and its edges
/// are analytic.
fn hardware_in_use(
    gpu: String,
    cpu_renderer: bool,
    render_thread: bool,
    present_thread: bool,
    flash_aa: bool,
) -> grimlite_egui::perf::HardwareInUse {
    use grimlite_egui::perf::AntiAliasing;
    grimlite_egui::perf::HardwareInUse {
        gpu,
        render_thread: render_thread && !cpu_renderer,
        present_thread: present_thread && !cpu_renderer,
        worker_threads: rayon::current_num_threads(),
        anti_aliasing: if cpu_renderer {
            AntiAliasing::Analytic
        } else if flash_aa {
            AntiAliasing::FlashStyle
        } else {
            AntiAliasing::Msaa
        },
    }
}

/// The computer's memory in MB; 0 when it cannot be read.
pub fn total_memory_mb() -> u64 {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/meminfo").map_or(0, |text| meminfo_total_mb(&text))
    }
    #[cfg(target_os = "macos")]
    {
        let mut bytes: u64 = 0;
        let mut size = std::mem::size_of::<u64>();
        // SAFETY: `hw.memsize` is a 64-bit integer; `bytes` and `size` describe its buffer.
        let read = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&raw mut bytes).cast(),
                &raw mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read == 0 { bytes / (1024 * 1024) } else { 0 }
    }
    #[cfg(windows)]
    {
        // `MEMORYSTATUSEX` (sysinfoapi.h).
        #[repr(C)]
        #[derive(Default)]
        struct Status {
            length: u32,
            memory_load: u32,
            total_phys: u64,
            avail_phys: u64,
            total_page_file: u64,
            avail_page_file: u64,
            total_virtual: u64,
            avail_virtual: u64,
            avail_extended_virtual: u64,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
        }
        let mut status = Status { length: std::mem::size_of::<Status>() as u32, ..Default::default() };
        // SAFETY: `status` is a `MEMORYSTATUSEX` with its length set, as the call requires.
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 { status.total_phys / (1024 * 1024) } else { 0 }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        0
    }
}

/// `MemTotal` from `/proc/meminfo` (in kB there), in MB.
#[cfg(any(target_os = "linux", test))]
fn meminfo_total_mb(meminfo: &str) -> u64 {
    meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |kb| kb / 1024)
}

fn perf_settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(grimlite_egui::perf::SETTINGS_FILE))
}

/// Reads the saved settings (the defaults without a file) and gives new tabs the saved FPS cap.
pub fn load_perf_settings() {
    let settings = perf_settings_path()
        .map(|path| grimlite_egui::perf::PerfSettings::load(&path))
        .unwrap_or_default();
    grimlite_bot::options::set_new_tab_fps(settings.fps_cap);
    SLOW_IN_BACKGROUND.store(settings.slow_in_background, Ordering::Relaxed);
    *PERF_SETTINGS.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings);
    if let Some(dir) = config_dir() {
        grimlite_egui::background_quality::load(
            &dir.join(grimlite_egui::background_quality::SETTINGS_FILE),
        );
    }
}

/// The settings in force: the player's own, with what is held over them.
pub fn perf_settings() -> grimlite_egui::perf::PerfSettings {
    held_over(own_perf_settings(), &PERF_HOLDS)
}

fn own_perf_settings() -> grimlite_egui::perf::PerfSettings {
    PERF_SETTINGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .unwrap_or_default()
}

fn held_over(
    mut settings: grimlite_egui::perf::PerfSettings,
    holds: &PerfHolds,
) -> grimlite_egui::perf::PerfSettings {
    if let Some(mb) = holds.value(PerfField::WarnMb) {
        settings.warn_mb = mb as u32;
    }
    if let Some(on) = holds.value(PerfField::SlowInBackground) {
        settings.slow_in_background = on != 0;
    }
    if let Some(fps) = holds.value(PerfField::FpsCap) {
        settings.fps_cap = fps as i32;
    }
    if let Some(preset) = holds.value(PerfField::LagPreset) {
        settings.lag_preset = lag_preset_from(preset);
    }
    settings
}

/// The player's own settings after `change`: a setting left as the window showed it stays
/// what it was, even when a hold it showed has ended since; one that was changed is theirs,
/// and held no more.
fn owners_pick(
    mut own: grimlite_egui::perf::PerfSettings,
    change: grimlite_egui::perf::SettingsChange,
    holds: &PerfHolds,
) -> grimlite_egui::perf::PerfSettings {
    let grimlite_egui::perf::SettingsChange { shown, picked } = change;
    macro_rules! keep_or_take {
        ($($field:ident, $held:expr;)+) => {$(
            if picked.$field != shown.$field {
                own.$field = picked.$field;
                holds.owner_set($held);
            }
        )+};
    }
    keep_or_take! {
        warn_mb, PerfField::WarnMb;
        slow_in_background, PerfField::SlowInBackground;
        fps_cap, PerfField::FpsCap;
        lag_preset, PerfField::LagPreset;
    }
    own
}

/// `LagPreset` by its place in the control protocol's list (best, balanced, low).
fn lag_preset_from(index: i64) -> grimlite_egui::perf::LagPreset {
    use grimlite_egui::perf::LagPreset;
    match index {
        1 => LagPreset::Balanced,
        2 => LagPreset::Low,
        _ => LagPreset::Best,
    }
}

fn lag_preset_index(preset: grimlite_egui::perf::LagPreset) -> i64 {
    use grimlite_egui::perf::LagPreset;
    match preset {
        LagPreset::Best => 0,
        LagPreset::Balanced => 1,
        LagPreset::Low => 2,
    }
}

/// A performance setting's own value, whatever is held over it, as the number it is held as.
pub fn own_perf_value(field: PerfField) -> i64 {
    let settings = own_perf_settings();
    match field {
        PerfField::RenderScale => i64::from(PERFORMANCE.load(Ordering::Relaxed)),
        PerfField::MemoryLimitMb => i64::from(MEMORY_LIMIT_MB.load(Ordering::Relaxed)),
        PerfField::FpsCap => i64::from(settings.fps_cap),
        PerfField::SlowInBackground => i64::from(settings.slow_in_background),
        PerfField::WarnMb => i64::from(settings.warn_mb),
        PerfField::LagPreset => lag_preset_index(settings.lag_preset),
    }
}

/// Keeps and saves the Lag Killer preset the player picked.
pub fn set_lag_preset(preset: grimlite_egui::perf::LagPreset) {
    // (Picking the held preset by hand makes it theirs too.)
    PERF_HOLDS.owner_set(PerfField::LagPreset);
    save_perf_settings(grimlite_egui::perf::PerfSettings { lag_preset: preset, ..own_perf_settings() });
}

/// Keeps and saves what the player changed; new tabs start at its FPS cap.
pub fn change_perf_settings(change: grimlite_egui::perf::SettingsChange) {
    save_perf_settings(owners_pick(own_perf_settings(), change, &PERF_HOLDS));
}

fn save_perf_settings(settings: grimlite_egui::perf::PerfSettings) {
    *PERF_SETTINGS.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings);
    grimlite_bot::options::set_new_tab_fps(settings.fps_cap);
    SLOW_IN_BACKGROUND.store(settings.slow_in_background, Ordering::Relaxed);
    if let Some(path) = perf_settings_path()
        && let Err(error) = settings.save(&path)
    {
        tracing::warn!(
            "Couldn't save the performance settings to {}: {error}",
            grimlite_bot::home_path::display_path(&path)
        );
    }
}

/// Past the warning level of Options > Performance (kept under the memory limit, see
/// `perf::effective_warn_mb`): a notice with a Restart game button, once per crossing (see
/// `perf::MemoryWarning`). Called with each memory reading (every few seconds). Nothing is
/// restarted unless the player clicks.
pub fn memory_warning_tick(
    events: &winit::event_loop::EventLoopProxy<crate::custom_event::RuffleEvent>,
) {
    static WARNING: Mutex<grimlite_egui::perf::MemoryWarning> =
        Mutex::new(grimlite_egui::perf::MemoryWarning::new());
    let warn_mb =
        grimlite_egui::perf::effective_warn_mb(perf_settings().warn_mb, memory_limit_mb());
    let now_mb = task_manager_mb();
    let show = WARNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .update(now_mb, warn_mb);
    if show {
        tracing::info!("Memory warning: {now_mb} MB in use, the warning level is {warn_mb} MB");
        let _ = events.send_event(crate::custom_event::RuffleEvent::ClientNotice(
            Notice::MemoryHigh { now_mb, warn_mb },
        ));
    }
}

/// The Performance window's name for a render scale.
pub fn render_scale_choice(level: Performance) -> grimlite_egui::perf::RenderScale {
    use grimlite_egui::perf::RenderScale;
    match level {
        Performance::Off => RenderScale::Full,
        Performance::Balanced => RenderScale::Balanced,
        Performance::Fast => RenderScale::Fast,
        Performance::Logical => RenderScale::Logical,
    }
}

/// The render scale the Performance window picked.
pub fn performance_for(render: grimlite_egui::perf::RenderScale) -> Performance {
    use grimlite_egui::perf::RenderScale;
    match render {
        RenderScale::Full => Performance::Off,
        RenderScale::Balanced => Performance::Balanced,
        RenderScale::Fast => Performance::Fast,
        RenderScale::Logical => Performance::Logical,
    }
}

/// The FPS counter (Mugetsu's settings; off by default): this file exists while it's on.
const SHOW_FPS_FILE: &str = "mugetsu-show-fps.txt";

static SHOW_FPS: AtomicBool = AtomicBool::new(false);

/// Frames shown per second, for the counter (see `app::MainWindow::count_fps`), as f32 bits.
pub static SHOWN_FPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn load_show_fps() {
    let on = config_dir().is_some_and(|dir| dir.join(SHOW_FPS_FILE).exists());
    SHOW_FPS.store(on, Ordering::Relaxed);
}

pub fn show_fps() -> bool {
    SHOW_FPS.load(Ordering::Relaxed)
}

pub fn set_show_fps(on: bool) {
    SHOW_FPS.store(on, Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(SHOW_FPS_FILE);
    if on {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            path, "on
",
        );
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// Frame pacing (Mugetsu's settings). Normally pictures are sent in step with the monitor's
/// refreshes (v-sync): a new one on every refresh, or every second, third, ..., and the last
/// one again in between. "Uncapped" sends each new picture once, as soon as it is ready,
/// without waiting for a refresh: for monitors with a variable refresh rate (G-Sync,
/// FreeSync), which show every picture for as long as it took, at any rate. On a monitor
/// with a fixed rate that tears. Only with frame interpolation: without it there is one
/// picture per game frame either way. This file exists while it's on.
const UNCAPPED_FILE: &str = "mugetsu-uncapped.txt";

/// The most pictures a second while uncapped, if one was picked (the file holds `screen` or
/// a number).
const FPS_LIMIT_FILE: &str = "mugetsu-fps-limit.txt";

static UNCAPPED: AtomicBool = AtomicBool::new(false);

/// 0: no limit; 1: the screen's rate; else that many pictures a second.
static FPS_LIMIT: AtomicU32 = AtomicU32::new(0);

/// See `FPS_LIMIT_FILE`. `Screen`: a little under the monitor's refresh rate, where a
/// variable-refresh monitor still follows (at its top rate and above it stops, and tears).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpsLimit {
    Off,
    Screen,
    Fixed(u32),
}

impl FpsLimit {
    fn parse(text: &str) -> Self {
        match text.trim() {
            "screen" => FpsLimit::Screen,
            number => number
                .parse::<u32>()
                .ok()
                .filter(|fps| (30..=1000).contains(fps))
                .map_or(FpsLimit::Off, FpsLimit::Fixed),
        }
    }

    fn bits(self) -> u32 {
        match self {
            FpsLimit::Off => 0,
            FpsLimit::Screen => 1,
            FpsLimit::Fixed(fps) => fps,
        }
    }
}

/// Reads the saved pacing. `RUFFLE_TEST_UNCAPPED=1` and `RUFFLE_TEST_FPS_LIMIT=screen|N`
/// set it for one run (testing).
pub fn load_pacing() {
    let dir = config_dir();
    let test = std::env::var_os("RUFFLE_TEST_UNCAPPED").is_some();
    let on = test
        || dir
            .as_ref()
            .is_some_and(|dir| dir.join(UNCAPPED_FILE).exists());
    UNCAPPED.store(on, Ordering::Relaxed);
    let limit = std::env::var("RUFFLE_TEST_FPS_LIMIT")
        .ok()
        .or_else(|| dir.and_then(|dir| std::fs::read_to_string(dir.join(FPS_LIMIT_FILE)).ok()))
        .map_or(FpsLimit::Off, |text| FpsLimit::parse(&text));
    FPS_LIMIT.store(limit.bits(), Ordering::Relaxed);
    if on {
        tracing::info!("Frame pacing: uncapped (FPS limit: {limit:?})");
    }
}

/// Whether "uncapped" is picked in the settings.
pub fn uncapped() -> bool {
    UNCAPPED.load(Ordering::Relaxed)
}

/// Whether pictures are sent uncapped right now: picked, and frame interpolation is on.
pub fn uncapped_now() -> bool {
    uncapped() && ruffle_core::frame_interpolation::enabled()
}

pub fn set_uncapped(on: bool) {
    UNCAPPED.store(on, Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(UNCAPPED_FILE);
    if on {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(path, "on\n");
    } else {
        let _ = std::fs::remove_file(path);
    }
}

pub fn fps_limit() -> FpsLimit {
    match FPS_LIMIT.load(Ordering::Relaxed) {
        0 => FpsLimit::Off,
        1 => FpsLimit::Screen,
        fps => FpsLimit::Fixed(fps),
    }
}

pub fn set_fps_limit(limit: FpsLimit) {
    FPS_LIMIT.store(limit.bits(), Ordering::Relaxed);
    let Some(dir) = config_dir() else {
        return;
    };
    let path = dir.join(FPS_LIMIT_FILE);
    match limit {
        FpsLimit::Off => {
            let _ = std::fs::remove_file(path);
        }
        FpsLimit::Screen => {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, "screen\n");
        }
        FpsLimit::Fixed(fps) => {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(path, format!("{fps}\n"));
        }
    }
}

/// Where the log is written (set at start).
static LOG_FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_log_folder(path: PathBuf) {
    let _ = LOG_FOLDER.set(path);
}

/// Where the log is written, once set.
#[cfg(windows)]
pub fn log_folder() -> Option<&'static PathBuf> {
    LOG_FOLDER.get()
}

/// How far a normal exit has got (see `exit_phase`): the crash record says where a crash
/// during shutdown happened.
static EXIT_PHASE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(windows)]
const EXIT_PHASES: [&str; 7] = [
    "running",
    "closing: dropping the player and renderer",
    "closing: player and renderer dropped",
    "closing: done",
    "closing: event loop ended",
    "closing: window and app dropped",
    "closing: log closed",
];

pub fn set_exit_phase(phase: u8) {
    EXIT_PHASE.store(phase, Ordering::Relaxed);
}

/// What the program was doing, for the crash record: "running", or the last closing step
/// reached.
#[cfg(windows)]
pub fn exit_phase() -> &'static str {
    EXIT_PHASES[(EXIT_PHASE.load(Ordering::Relaxed) as usize).min(EXIT_PHASES.len() - 1)]
}

/// Whether a normal exit is under way.
#[cfg(windows)]
pub fn exiting() -> bool {
    EXIT_PHASE.load(Ordering::Relaxed) != 0
}

/// The file the Vulkan driver crashed in on this PC, if that still applies: the same driver
/// file (a driver update installs to a new folder, or at least replaces the file). A stale
/// record is deleted. Not retried for a new Mugetsu version: the crashes seen so far (Intel
/// UHD 620, also with the newest driver and in stock Ruffle) are driver bugs Mugetsu can't fix.
pub fn vulkan_crashed_before() -> Option<PathBuf> {
    crash_marker(VULKAN_CRASH_MARKER)
}

/// The crashed file a crash record names, if the record still applies; a stale record is
/// deleted.
fn crash_marker(marker: &str) -> Option<PathBuf> {
    let marker = config_dir()?.join(marker);
    let text = std::fs::read_to_string(&marker).ok()?;
    let mut lines = text.lines();
    let _version = lines.next()?;
    let module = PathBuf::from(lines.next()?);
    let modified = lines.next().and_then(|secs| secs.parse::<u64>().ok());
    if modified.is_some() && modified_secs(&module) == modified {
        Some(module)
    } else {
        let _ = std::fs::remove_file(&marker);
        None
    }
}

// --- Intel graphics -----------------------------------------------------------------------

/// The name of the graphics chip Mugetsu will draw with (the one Windows lists first for
/// high performance, or for low power with `--power low`), if it is Intel's. Intel's Vulkan
/// driver crashed in different ways on several of its chips (UHD 620 when creating the
/// device, Iris Xe with "out of memory" and a lost device while the first room loaded), while
/// its DirectX 12 driver ran fine, and since Mugetsu 1.1 DirectX 12 runs about as well as
/// Vulkan, so Intel graphics default to DirectX 12 (see `mugetsu_args`). Asks DXGI only; no
/// Vulkan or DirectX device is created.
///
/// Also Qualcomm graphics (Snapdragon laptops on Windows on ARM): a player's Adreno showed only
/// a black window with Vulkan and works with DirectX 12 (2026-10, IdeaPad 5 2-in-1).
pub fn intel_graphics(low_power: bool) -> Option<String> {
    let (vendor, name) = preferred_adapter(low_power)?;
    // Intel; Qualcomm reports its PCI id 0x5143 or "QCOM" (0x4D4F4351).
    matches!(vendor, 0x8086 | 0x5143 | 0x4D4F_4351).then_some(name)
}

/// The PCI vendor id and name of the graphics chip Windows lists first for high performance
/// (or low power), skipping software adapters.
#[cfg(windows)]
fn preferred_adapter(low_power: bool) -> Option<(u32, String)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1, IDXGIFactory6,
    };
    let preference = if low_power {
        DXGI_GPU_PREFERENCE_MINIMUM_POWER
    } else {
        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE
    };
    // SAFETY: plain DXGI queries; every returned interface is reference counted.
    unsafe {
        let factory: IDXGIFactory6 = CreateDXGIFactory1().ok()?;
        for index in 0.. {
            let adapter: IDXGIAdapter1 =
                factory.EnumAdapterByGpuPreference(index, preference).ok()?;
            let desc = adapter.GetDesc1().ok()?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let name = String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_string();
            return Some((desc.VendorId, name));
        }
        None
    }
}

#[cfg(not(windows))]
fn preferred_adapter(_low_power: bool) -> Option<(u32, String)> {
    None
}

// --- Drawing speed-up switches -----------------------------------------------------------
//
// On a Snapdragon laptop (Adreno X1-45, DirectX 12) parts of maps went missing (Yulgar's carpet
// and curtains, stars in the void maps) and lines of quest text flickered away, while the same
// maps drew fine on other graphics. Mugetsu's own drawing speed-ups are the likely cause, so
// each can be turned off with its switch (see `SWITCHES`), to find out which (not yet confirmed on
// Adreno, so nothing is turned off automatically).

/// The speed-ups' switches (environment variables read when they're first used).
const SAFE_DRAWING: [&str; 5] = [
    "RUFFLE_NO_SHARED_SHAPES",
    "RUFFLE_NO_ATLAS",
    "RUFFLE_NO_CACHE_BATCH",
    "RUFFLE_NO_PASS_MERGE",
    "RUFFLE_SLOW_MULTIPLY",
];

/// The speed-ups of 2.0.0 (file, variable, the file that turns it off): ON when AQW is played,
/// unless their `no-...` switch or `safe-drawing` is on (see `exe_flag`). The code that reads each
/// variable still has it off unless it is set, so a movie on the command line and the tests
/// run without them unless they ask.
const DEFAULT_ON: [(&str, &str, &str); 8] = [
    // The per-frame walks skip the branches with nothing to do: frame construction and frame
    // scripts, and `enter_frame`.
    ("lean-scripts", "RUFFLE_LEAN_SCRIPTS", "no-lean-scripts"),
    ("lean-frames", "RUFFLE_LEAN_FRAMES", "no-lean-frames"),
    // A recorded walk draws the branches that haven't changed from the last recording.
    ("lean-render", "RUFFLE_LEAN_RENDER", "no-lean-render"),
    // Overlay and hard light layers read straight from their atlas pages.
    ("page-blends", "RUFFLE_PAGE_BLENDS", "no-page-blends"),
    // New shapes are uploaded through an encoder of their own, without the wait for the last
    // picture's submit.
    ("shape-uploads", "RUFFLE_SHAPE_UPLOADS", "no-shape-uploads"),
    // The mouse pick skips plain branches the pointer is outside of.
    ("pick-bounds", "RUFFLE_PICK_BOUNDS", "no-pick-bounds"),
    // Not a speed-up: small snapshots the game takes of its own art (the darkened skill and
    // aura icons while they cool down) get a copy at the window's scale and are shown from
    // it (see core's `bitmap_data::Sharp`). About 4 small draws a second in a fight.
    (
        "sharp-snapshots",
        "RUFFLE_SHARP_SNAPSHOTS",
        "no-sharp-snapshots",
    ),
    // Not a speed-up either: clips the game puts on the stage between two frames run their
    // first frame scripts before the next picture, not in the next frame (see core's
    // `frame_lifecycle::early_scripts`). Without it colour-custom armour, hair, capes and
    // helms show in the colours they were drawn in for a moment.
    ("early-scripts", "RUFFLE_EARLY_SCRIPTS", "no-early-scripts"),
];

/// Pictures recorded on a render thread: ON with frame interpolation (as saved when Mugetsu
/// starts), which is where it pays: without interpolation the game's own 30 pictures a second
/// leave it nothing to gain. A `render-thread` file turns it on without interpolation, a
/// `no-render-thread` file (or `safe-drawing`) off.
const RENDER_THREAD: &str = "RUFFLE_RENDER_THREAD";

/// Switches that are only on when turned on (see `exe_flag`).
const BY_FILE: [(&str, &str); 11] = [
    // A room-entry picture is not held for its new cached objects' shapes (see core's
    // `deferred_shapes::entry_hold`): they are drawn blank until done, as from 2026-10-28.
    ("no-entry-hold", "RUFFLE_NO_ENTRY_HOLD"),
    // Finished shapes are uploaded within a few milliseconds per frame, the rest in the
    // next frames (see core's `deferred_shapes`): no hitch when a room's characters load.
    ("shape-budget", "RUFFLE_SHAPE_BUDGET"),
    ("no-shared-shapes", "RUFFLE_NO_SHARED_SHAPES"),
    ("no-pass-merge", "RUFFLE_NO_PASS_MERGE"),
    ("slow-multiply", "RUFFLE_SLOW_MULTIPLY"),
    // (No `lean-pools` file: replacing Vulkan's command pools lost the graphics device on
    // 2026-11-14. `RUFFLE_LEAN_POOLS` is still read by the renderer, for experiments only.)
    // Flash-style edge smoothing (from the days it was a prototype; it is what AQW is drawn
    // with now, see `main`).
    ("flash-aa", "RUFFLE_FLASH_AA"),
    // The lean walks' check: everything is still walked, and what the lean walks would have
    // skipped wrongly is reported in the log ("LEAN VERIFY", and the "lean walks" line).
    ("lean-verify", "RUFFLE_LEAN_VERIFY"),
    // Lean render's check: the unchanged branches are walked as well and compared.
    ("lean-render-verify", "RUFFLE_LEAN_RENDER_VERIFY"),
    ("render-thread", RENDER_THREAD),
    // The pick's check: every skipped branch is picked in full as well, and a difference is
    // reported in the log ("PICK MISMATCH", "PICK NOTE OUT OF DATE"); and its cost and counts
    // in the log.
    ("pick-verify", "RUFFLE_PICK_VERIFY"),
    ("pick-stats", "RUFFLE_PICK_STATS"),
];

/// The variables to set for the switches (`flag`, see `exe_flag`) and the saved frame
/// interpolation setting, with the render and present threads left on Auto: see
/// `apply_drawing_switches`.
fn drawing_variables(flag: impl Fn(&str) -> bool, interpolation: bool) -> Vec<&'static str> {
    use grimlite_egui::perf::Toggle;
    drawing_variables_with(flag, interpolation, Toggle::Auto, Toggle::Auto)
}

/// Frames are shown from their own thread (`ruffle_render_wgpu::present`: on by default on
/// Windows only); `SERIAL_PRESENT` keeps them on the main thread everywhere.
const PRESENT_THREAD: &str = "RUFFLE_PRESENT_THREAD";
const SERIAL_PRESENT: &str = "RUFFLE_SERIAL_PRESENT";

/// `drawing_variables`, with the render and present threads as Options > Performance saved
/// them. Auto keeps the rules from before the setting; On and Off set the thread, and the
/// troubleshooting switches still have the last word (`no-render-thread`, and never a render
/// thread without shape uploads).
///
/// The render thread needs the present thread: the window's frame goes to the present thread
/// after the movie's own submit (`ruffle_render_wgpu::render_thread::run_after_picture`);
/// without one the main thread shows it at once, before the render thread has submitted the
/// picture. So a render thread turned on by hand (the setting or the `render-thread` file)
/// brings the present thread with it where Auto leaves it off (off Windows), and a present
/// thread turned Off keeps the render thread off. Auto never turns either on off Windows,
/// where neither has been run.
fn drawing_variables_with(
    flag: impl Fn(&str) -> bool,
    interpolation: bool,
    render_thread: grimlite_egui::perf::Toggle,
    present_thread: grimlite_egui::perf::Toggle,
) -> Vec<&'static str> {
    drawing_variables_for(flag, interpolation, render_thread, present_thread, cfg!(windows))
}

/// `drawing_variables_with` on Windows (`windows`) or elsewhere, for the tests of both.
fn drawing_variables_for(
    flag: impl Fn(&str) -> bool,
    interpolation: bool,
    render_thread: grimlite_egui::perf::Toggle,
    present_thread: grimlite_egui::perf::Toggle,
    windows: bool,
) -> Vec<&'static str> {
    use grimlite_egui::perf::Toggle;
    let mut vars = Vec::new();
    let safe = flag("safe-drawing");
    if safe {
        vars.extend(SAFE_DRAWING);
    }
    for (file, var, off) in DEFAULT_ON {
        // Its own file brings one back under `safe-drawing` (to find the one at fault).
        if !flag(off) && (flag(file) || !safe) {
            vars.push(var);
        }
    }
    // Auto: only where it has been tried, on Windows, with Vulkan and DirectX 12.
    if render_thread.resolve(interpolation && !safe && windows) {
        vars.push(RENDER_THREAD);
    }
    match present_thread {
        Toggle::Auto => {}
        Toggle::On => vars.push(PRESENT_THREAD),
        Toggle::Off => vars.push(SERIAL_PRESENT),
    }
    for (file, var) in BY_FILE {
        if flag(file) && !vars.contains(&var) {
            vars.push(var);
        }
    }
    // The render thread counts on new shapes having their own uploads: never without them.
    if flag("no-render-thread")
        || !vars.contains(&"RUFFLE_SHAPE_UPLOADS")
        || (render_thread == Toggle::Off && !flag("render-thread"))
        || present_thread == Toggle::Off
    {
        vars.retain(|var| *var != RENDER_THREAD);
    }
    // A render thread on where the present thread is not on by default: bring it along.
    if vars.contains(&RENDER_THREAD) && !windows && !vars.contains(&PRESENT_THREAD) {
        vars.push(PRESENT_THREAD);
    }
    vars
}

/// Whether the render thread would be on after a restart with frame interpolation on, while
/// it is off now: then turning interpolation on only pays in full after that restart.
pub fn render_thread_needs_restart() -> bool {
    plays_aqw()
        && !ruffle_render_wgpu::render_thread::enabled()
        && {
            let saved = saved_hardware();
            drawing_variables_with(exe_flag, true, saved.render_thread, saved.present_thread)
                .contains(&RENDER_THREAD)
        }
}

/// Called in `main` before any other thread exists, when AQW is played. The speed-ups of
/// 2.0.0 (`DEFAULT_ON`) are turned on; the `safe-drawing` switch turns all the
/// speed-ups off (Ruffle's plain ways of drawing); `no-lean-scripts`, `no-lean-frames`,
/// `no-lean-render`, `no-page-blends`, `no-shape-uploads`, `no-pick-bounds`,
/// `no-shared-shapes`, `no-pass-merge` and `slow-multiply` turn single ones off (`no-atlas`,
/// `no-glow-batch` and `no-cache-steps` are checked while running).
pub fn apply_drawing_switches() {
    let mut set_here = Vec::new();
    let hardware = hardware_at_start();
    for var in drawing_variables_with(
        exe_flag,
        saved_interpolation(),
        hardware.render_thread,
        hardware.present_thread,
    ) {
        // A value given from outside stays (`RUFFLE_LEAN_RENDER=every`, for tests).
        if std::env::var_os(var).is_none() {
            // SAFETY: called in `main`, before any other thread exists.
            unsafe { std::env::set_var(var, "1") };
            set_here.push(var);
        }
    }
    let _ = SET_HERE.set(set_here);
}

/// The variables `apply_drawing_switches` set in this process. A Mugetsu started again from
/// this one (see `start_again_now`) must not inherit them: it decides them again from its
/// own files and settings (frame interpolation may just have been turned on).
static SET_HERE: OnceLock<Vec<&'static str>> = OnceLock::new();

/// Whether the active graphics adapter is a CPU software rasterizer (e.g. Microsoft Basic
/// Render Driver / WARP).
static SOFTWARE_ADAPTER: AtomicBool = AtomicBool::new(false);

/// Default shape-geometry soft thresholds (MB) before unused shapes are evicted earlier.
const SOFTWARE_SHAPE_STORE_MB: u64 = 64;
const BUILT_IN_SHAPE_STORE_MB: u64 = 128;
const DISCRETE_SHAPE_STORE_MB: u64 = 256;

/// Returns whether the active wgpu adapter is a software adapter (`wgpu::DeviceType::Cpu`).
pub fn is_software_adapter() -> bool {
    SOFTWARE_ADAPTER.load(Ordering::Relaxed)
}

/// Resolves whether the dedicated 2D CPU renderer (`ruffle_render_software` / `vello_cpu`)
/// should be used instead of `WgpuRenderBackend`.
///
/// Priority:
/// 1. Explicit `RUFFLE_SOFTWARE_RENDERER=cpu|1|wgpu|0` environment override
/// 2. Saved `Graphics::SoftwareCpu` preference in the Graphics API menu
/// 3. Automatic fallback on `wgpu::DeviceType::Cpu` adapters (WARP, llvmpipe, SwiftShader)
fn resolve_software_renderer_choice(
    is_cpu_adapter: bool,
    saved_cpu_choice: bool,
    env_override: Option<&str>,
) -> bool {
    match env_override.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("cpu") || v == "1" => true,
        Some(v) if v.eq_ignore_ascii_case("wgpu") || v == "0" => false,
        _ => saved_cpu_choice || is_cpu_adapter,
    }
}

/// Whether new players should use the multi-threaded 2D `vello_cpu` software backend.
pub fn use_software_renderer() -> bool {
    let env_val = std::env::var("RUFFLE_SOFTWARE_RENDERER").ok();
    #[cfg(not(target_os = "macos"))]
    let saved_cpu_choice = saved_graphics() == Some(Graphics::SoftwareCpu);
    #[cfg(target_os = "macos")]
    let saved_cpu_choice = false;
    resolve_software_renderer_choice(is_software_adapter(), saved_cpu_choice, env_val.as_deref())
}

/// Resolves the effective `(Performance, memory_limit_mb)` for a software adapter without
/// overriding explicit user preferences.
///
/// When using `vello_cpu` (`use_cpu_renderer == true`), resolution stays crisp (`Off` / 1.0x)
/// by default; when falling back to WARP wgpu (`use_cpu_renderer == false`), `Fast` (0.7x)
/// halves pixel fill work.
fn resolve_software_defaults(
    aqw: bool,
    use_cpu_renderer: bool,
    perf_user_set: bool,
    current_perf: Performance,
    mem_user_set: bool,
    current_mem_mb: u32,
) -> (Performance, u32) {
    if !aqw {
        return (current_perf, current_mem_mb);
    }
    let perf = if perf_user_set {
        current_perf
    } else if use_cpu_renderer {
        Performance::Off
    } else {
        Performance::Fast
    };
    let mem_mb = if mem_user_set {
        current_mem_mb
    } else {
        SOFTWARE_DEFAULT_MEMORY_LIMIT_MB
    };
    (perf, mem_mb)
}

/// Applies low-overhead defaults when running on a software graphics adapter
/// (`wgpu::DeviceType::Cpu`, such as Microsoft Basic Render Driver / WARP).
///
/// All overrides are applied in memory only so saved user configuration is preserved if the
/// same profile is later used on a system with a hardware GPU.
pub fn apply_software_adapter_defaults(adapter_name: &str) {
    SOFTWARE_ADAPTER.store(true, Ordering::Relaxed);
    // Treat software adapters as shared-RAM low-power graphics so the Quality Low tip and
    // Performance offer also activate when needed.
    let _ = BUILT_IN_GRAPHICS.set(adapter_name.to_owned());
    // Keep memory pressure enabled alongside ruffle_render_wgpu's native DeviceType::Cpu caps
    // (TexturePool <= 32 MB, LayerCache <= 32 MB, smaller BufferArena chunks, 1x MSAA).
    ruffle_render_wgpu::set_memory_pressure(true);

    let use_cpu_renderer = use_software_renderer();
    let (perf, mem_mb) = resolve_software_defaults(
        plays_aqw(),
        use_cpu_renderer,
        PERFORMANCE_USER_SET.load(Ordering::Relaxed),
        performance(),
        MEMORY_LIMIT_USER_SET.load(Ordering::Relaxed),
        memory_limit_mb(),
    );
    PERFORMANCE.store(perf as u8, Ordering::Relaxed);
    MEMORY_LIMIT_MB.store(mem_mb, Ordering::Relaxed);

    add_title_note(if use_cpu_renderer {
        "CPU renderer"
    } else {
        "software graphics"
    });
    tracing::info!(
        "Software graphics adapter detected ({adapter_name}); renderer={}, \
        shape store <= {} MB, performance {:?}, memory limit {} MB",
        if use_cpu_renderer {
            "vello_cpu (2D CPU)"
        } else {
            "wgpu (WARP fallback)"
        },
        shape_store_mb(),
        perf,
        mem_mb,
    );
}

/// Resolves the default initial `StageQuality` when none was passed on the command line.
///
/// The `vello_cpu` software renderer performs analytic anti-aliasing without MSAA overhead,
/// so it keeps crisp `High` quality (matching Artix's official client). Only the legacy
/// WARP `wgpu` fallback drops to `Low` to avoid heavy soft-edge tessellation and MSAA.
fn resolve_default_stage_quality(
    is_cpu_adapter: bool,
    use_cpu_renderer: bool,
) -> ruffle_render::quality::StageQuality {
    if is_cpu_adapter && !use_cpu_renderer {
        ruffle_render::quality::StageQuality::Low
    } else {
        ruffle_render::quality::StageQuality::High
    }
}

/// Default initial `StageQuality` when none was explicitly passed on the command line.
pub fn default_stage_quality() -> ruffle_render::quality::StageQuality {
    resolve_default_stage_quality(is_software_adapter(), use_software_renderer())
}

fn default_shape_store_mb(software: bool, built_in: bool) -> u64 {
    if software {
        SOFTWARE_SHAPE_STORE_MB
    } else if built_in {
        BUILT_IN_SHAPE_STORE_MB
    } else {
        DISCRETE_SHAPE_STORE_MB
    }
}

fn compute_shape_eviction_unused_secs(software: bool, store_mb: u64, soft_mb: u64) -> u32 {
    if soft_mb == 0 {
        return 600;
    }
    if software {
        if store_mb <= soft_mb {
            180
        } else if store_mb <= soft_mb * 2 {
            120
        } else {
            60
        }
    } else if store_mb <= soft_mb {
        600
    } else if store_mb <= soft_mb * 2 {
        180
    } else {
        120
    }
}

/// How often (`app::memory_watch`) sweeps unused tessellated shapes, in seconds.
pub fn shape_eviction_interval_secs() -> u64 {
    if is_software_adapter() { 30 } else { 60 }
}

/// How long a shape must remain undrawn before eviction, given current `store_mb` and `soft_mb`.
pub fn shape_eviction_unused_secs(store_mb: u64, soft_mb: u64) -> u32 {
    compute_shape_eviction_unused_secs(is_software_adapter(), store_mb, soft_mb)
}

/// Whether shapes not drawn for a while have their GPU geometry freed (see
/// `app::memory_watch`). The `no-shape-eviction` switch turns it off.
/// How much shape geometry (MB) is kept before unused shapes are freed sooner than after
/// 10 minutes (see `app::memory_watch`): 256 MB, 128 MB on built-in graphics, 64 MB on a
/// software adapter, whose memory is the system's RAM. `RUFFLE_SHAPE_STORE_MB` sets it
/// (0: always 10 minutes, as it was).
pub fn shape_store_mb() -> u64 {
    static OVERRIDE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    if let Some(mb) = OVERRIDE.get_or_init(|| {
        std::env::var("RUFFLE_SHAPE_STORE_MB")
            .ok()
            .and_then(|mb| mb.trim().parse().ok())
    }) {
        return *mb;
    }
    // (Known once the graphics chip is: this is asked at least 30-60 s into the session.)
    default_shape_store_mb(is_software_adapter(), BUILT_IN_GRAPHICS.get().is_some())
}

pub fn shape_eviction_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = !exe_flag("no-shape-eviction");
        if !enabled {
            tracing::info!(target: "ruffle_aqw_perf", "Shape eviction switched off");
        }
        enabled
    })
}

/// How long a frame waits for the shapes it draws for the first time before it's drawn
/// without those still being tessellated (see `deferred_shapes` in ruffle_core): one very
/// detailed armor shape took 60-85 ms, freezing the frame a room was entered in. A
/// `wait-for-shapes` switch waits for all of them (as before, for A/B);
/// `RUFFLE_SHAPE_WAIT_MS` sets another wait (testing).
pub fn shape_wait() -> Option<std::time::Duration> {
    if exe_flag("wait-for-shapes") {
        tracing::info!(target: "ruffle_aqw_perf", "Waiting for every new shape (wait-for-shapes)");
        return None;
    }
    let ms = std::env::var("RUFFLE_SHAPE_WAIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(12);
    Some(std::time::Duration::from_millis(ms))
}

/// The speed-ups that are switched off, for the log (for a movie on the command line that is
/// all of `DEFAULT_ON` the run did not ask for).
pub fn drawing_switches_off() -> Vec<&'static str> {
    let old = SAFE_DRAWING
        .into_iter()
        .filter(|var| std::env::var_os(var).is_some());
    let new = DEFAULT_ON
        .into_iter()
        .filter(|(_, var, _)| std::env::var_os(var).is_none())
        .map(|(_, _, off)| off);
    old.chain(new).collect()
}

// --- Graphics memory ------------------------------------------------------------------------

/// The graphics chip Mugetsu draws with (PCI vendor and device id, from wgpu), to find it in
/// DXGI for `video_memory`.
static ADAPTER_IDS: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

#[cfg(not(windows))]
static VIDEO_ADAPTER: std::sync::OnceLock<wgpu::Adapter> = std::sync::OnceLock::new();

pub fn set_adapter_ids(vendor: u32, device: u32) {
    let _ = ADAPTER_IDS.set((vendor, device));
}

#[cfg(not(windows))]
pub fn set_video_memory_adapter(adapter: wgpu::Adapter) {
    let _ = VIDEO_ADAPTER.set(adapter);
}

#[cfg(windows)]
thread_local! {
    /// The chip `video_memory` asks (every few seconds), found once. Let go of at shutdown
    /// (`release_video_memory_adapter`): this thread's storage is freed last of all, when
    /// the graphics driver is already gone.
    static VIDEO_MEMORY_ADAPTER: std::cell::RefCell<
        Option<windows::Win32::Graphics::Dxgi::IDXGIAdapter3>,
    > = const { std::cell::RefCell::new(None) };
}

/// Lets go of the DXGI adapter `video_memory` holds, while closing.
pub fn release_video_memory_adapter() {
    #[cfg(windows)]
    VIDEO_MEMORY_ADAPTER.with(|cell| drop(cell.borrow_mut().take()));
}

/// How much of the graphics chip's own memory Windows lets this process use, and how much it
/// uses (bytes), whichever graphics API draws. Windows counts every GPU memory block Mugetsu
/// holds, used or not; past the budget it moves memory to system RAM, which is very slow.
#[cfg(windows)]
pub fn video_memory() -> Option<(u64, u64)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
        IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory1,
    };
    use windows::core::Interface as _;
    if exiting() {
        return None;
    }
    let find = || -> Option<IDXGIAdapter3> {
        let (vendor, device) = *ADAPTER_IDS.get()?;
        // SAFETY: plain DXGI queries; every returned interface is reference counted.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            for index in 0.. {
                let adapter: IDXGIAdapter1 = factory.EnumAdapters1(index).ok()?;
                let desc = adapter.GetDesc1().ok()?;
                if desc.VendorId == vendor && desc.DeviceId == device {
                    return adapter.cast().ok();
                }
            }
            None
        }
    };
    VIDEO_MEMORY_ADAPTER.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            *cell = find();
        }
        let adapter = cell.as_ref()?;
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: a plain query on a live adapter.
        unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }
            .ok()?;
        Some((info.Budget, info.CurrentUsage))
    })
}

#[cfg(not(windows))]
pub fn video_memory() -> Option<(u64, u64)> {
    VIDEO_ADAPTER
        .get()
        .and_then(ruffle_render_wgpu::backend::adapter_memory)
}

// --- "Quality Low" tip on built-in graphics -----------------------------------------------
//
// Built-in graphics run AQW several times faster on Quality Low (no edge smoothing): an Intel
// UHD 620 went from ~8 to a locked 30 FPS in a crowded room, and Iris Xe also drew white boxes
// at Medium/High. Many players never open AQW's Options. So when the game runs on built-in
// graphics at Medium/High and stays well below its frame rate for 15 seconds, Mugetsu tells the
// player once (per PC) how to switch. It never changes the setting itself: AQW keeps its own
// copy of it and re-applies that on login and in its Options, so only AQW's Options can change
// it cleanly.

/// The built-in graphics chip Mugetsu draws with, if it is one.
static BUILT_IN_GRAPHICS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

static LOW_TIP_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SLOW_WINDOWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Perf windows seen (the test switch waits a while, so there's time to log in first).
static WINDOWS_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

const LOW_TIP_MARKER: &str = "mugetsu-low-quality-tip-shown";

/// Called on the main thread after each 5-second perf window, with that window's drawn FPS.
/// `RUFFLE_TEST_LOW_PROMPT=1` shows the tip on any graphics, ~30 s after starting (testing).
pub fn low_quality_tick(
    player: &mut ruffle_core::Player,
    drawn_fps: f64,
    events: &winit::event_loop::EventLoopProxy<crate::custom_event::RuffleEvent>,
) {
    use ruffle_render::quality::StageQuality;
    use std::sync::atomic::Ordering;
    if LOW_TIP_DONE.load(Ordering::Relaxed) {
        return;
    }
    let windows_seen = WINDOWS_SEEN.fetch_add(1, Ordering::Relaxed) + 1;
    let test = std::env::var_os("RUFFLE_TEST_LOW_PROMPT").is_some();
    if test && windows_seen < 6 {
        return;
    }
    let Some(chip) = BUILT_IN_GRAPHICS
        .get()
        .cloned()
        .or_else(|| test.then(|| "test".to_string()))
    else {
        return;
    };
    let quality = player.quality();
    // Below 1 FPS drawn: minimized or hidden, not slow.
    let slow = drawn_fps >= 1.0 && drawn_fps < 0.8 * player.frame_rate();
    if quality == StageQuality::Low || !(slow || test) {
        SLOW_WINDOWS.store(0, Ordering::Relaxed);
        return;
    }
    if SLOW_WINDOWS.fetch_add(1, Ordering::Relaxed) + 1 < 3 && !test {
        return;
    }
    LOW_TIP_DONE.store(true, Ordering::Relaxed);
    // (The test switch shows it every time: it doesn't use the marker.)
    if !test {
        let Some(dir) = config_dir() else { return };
        let marker = dir.join(LOW_TIP_MARKER);
        if marker.exists() {
            return;
        }
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&marker, &chip);
    }
    let quality_name = match quality {
        StageQuality::Medium => "Medium",
        _ => "High",
    };
    tracing::info!("Suggesting Quality Low: {drawn_fps:.1} FPS drawn on {chip} at {quality_name}");
    let _ = events.send_event(crate::custom_event::RuffleEvent::ClientNotice(
        Notice::QualityLow {
            chip,
            quality: quality_name,
        },
    ));
}

// --- Performance mode offer ---------------------------------------------------------------
//
// The Quality tip above is worth the most on built-in graphics. Where the game is at Quality
// Low already and still stays well below its frame rate for 15 seconds, Performance mode is
// offered, once per PC, with a button that turns it on: Fast when the game runs below 60 % of
// its frame rate, Balanced otherwise. The right-click menu has it either way.

static PERFORMANCE_OFFER_DONE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static PERFORMANCE_SLOW_WINDOWS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);
static PERFORMANCE_WINDOWS_SEEN: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);

const PERFORMANCE_OFFER_MARKER: &str = "mugetsu-performance-offered";

/// Called on the main thread after each 5-second perf window, with that window's drawn FPS.
/// `RUFFLE_TEST_PERFORMANCE_OFFER=1` makes the offer on any graphics, ~30 s after starting
/// (testing).
pub fn performance_offer_tick(
    player: &mut ruffle_core::Player,
    drawn_fps: f64,
    events: &winit::event_loop::EventLoopProxy<crate::custom_event::RuffleEvent>,
) {
    use ruffle_render::quality::StageQuality;
    use std::sync::atomic::Ordering;
    if PERFORMANCE_OFFER_DONE.load(Ordering::Relaxed) || performance() != Performance::Off {
        return;
    }
    let windows_seen = PERFORMANCE_WINDOWS_SEEN.fetch_add(1, Ordering::Relaxed) + 1;
    let test = std::env::var_os("RUFFLE_TEST_PERFORMANCE_OFFER").is_some();
    if test && windows_seen < 6 {
        return;
    }
    let Some(chip) = BUILT_IN_GRAPHICS
        .get()
        .cloned()
        .or_else(|| test.then(|| "test".to_string()))
    else {
        return;
    };
    let rate = player.frame_rate();
    // Below 1 FPS drawn: minimized or hidden, not slow.
    let slow = drawn_fps >= 1.0 && drawn_fps < 0.8 * rate;
    if !(test || (slow && player.quality() == StageQuality::Low)) {
        PERFORMANCE_SLOW_WINDOWS.store(0, Ordering::Relaxed);
        return;
    }
    if PERFORMANCE_SLOW_WINDOWS.fetch_add(1, Ordering::Relaxed) + 1 < 3 && !test {
        return;
    }
    PERFORMANCE_OFFER_DONE.store(true, Ordering::Relaxed);
    // (The test switch offers it every time: it doesn't use the marker.)
    if !test {
        let Some(dir) = config_dir() else { return };
        let marker = dir.join(PERFORMANCE_OFFER_MARKER);
        if marker.exists() {
            return;
        }
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&marker, &chip);
    }
    let level = if drawn_fps < 0.6 * rate {
        Performance::Fast
    } else {
        Performance::Balanced
    };
    tracing::info!(
        "Offering Performance mode ({level:?}): {drawn_fps:.1} FPS drawn on {chip} at Quality Low"
    );
    let _ = events.send_event(crate::custom_event::RuffleEvent::ClientNotice(
        Notice::PerformanceMode { chip, level },
    ));
}

// --- Built-in graphics tip ----------------------------------------------------------------

/// Mugetsu asks for the fast graphics card, but on laptops the graphics driver's or Windows'
/// per-program setting can still put it on the built-in graphics, which is many times slower.
/// If that happened and the PC has a dedicated card, says so (once) and how to switch.
pub fn check_gpu_choice(
    window: Arc<Window>,
    events: winit::event_loop::EventLoopProxy<crate::custom_event::RuffleEvent>,
    chosen: &wgpu::AdapterInfo,
    power: wgpu::PowerPreference,
) {
    if chosen.device_type == wgpu::DeviceType::IntegratedGpu {
        let _ = BUILT_IN_GRAPHICS.set(chosen.name.clone());
    }
    // The tip below is about Windows' per-program graphics setting, which macOS doesn't have.
    // (The Quality tip for built-in graphics still applies on macOS; it uses the chip above.)
    if cfg!(target_os = "macos") {
        return;
    }
    // `RUFFLE_TEST_GPU_TIP=1` shows the tip whenever the PC has a dedicated card (testing).
    let test = std::env::var_os("RUFFLE_TEST_GPU_TIP").is_some();
    if !test
        && (chosen.device_type != wgpu::DeviceType::IntegratedGpu
            || power != wgpu::PowerPreference::HighPerformance)
    {
        return;
    }
    let chosen_name = chosen.name.clone();
    let _ = std::thread::Builder::new()
        .name("gpu check".to_string())
        .spawn(move || {
            // DirectX lists every graphics card; Vulkan can hide one a per-program setting
            // turned off for Mugetsu.
            let backends = if cfg!(windows) {
                wgpu::Backends::DX12
            } else {
                wgpu::Backends::VULKAN
            };
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            let Some(dedicated) =
                futures::executor::block_on(instance.enumerate_adapters(backends))
                    .into_iter()
                    .map(|adapter| adapter.get_info())
                    .find(|info| info.device_type == wgpu::DeviceType::DiscreteGpu)
            else {
                return;
            };
            tracing::warn!(
                "Running on the built-in graphics ({chosen_name}) although this PC has {}",
                dedicated.name
            );
            add_title_note("built-in graphics, slower");
            window.set_title(&window_title());

            // (The test switch shows it every time: it doesn't use the marker.)
            if !test {
                let Some(dir) = config_dir() else { return };
                let marker = dir.join("mugetsu-gpu-tip-shown");
                if marker.exists() {
                    return;
                }
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(&marker, &dedicated.name);
            }
            let _ = events.send_event(crate::custom_event::RuffleEvent::ClientNotice(
                Notice::BuiltInGraphics {
                    chosen: chosen_name,
                    dedicated: dedicated.name,
                },
            ));
        });
}

#[cfg(test)]
mod tests {
    /// "Lower quality in background": a hidden tab is drawn at the background scale and gets
    /// the user's own back when shown, also one the user picked while it was hidden.
    #[test]
    fn a_hidden_tab_drops_to_the_low_scale_and_returns_to_the_users_own() {
        use super::*;
        use grimlite_egui::background_quality::BACKGROUND_SCALE;
        let before = PERFORMANCE.load(Ordering::Relaxed);
        PERFORMANCE.store(Performance::Off as u8, Ordering::Relaxed);
        assert_eq!(render_scale(), 1.0);
        assert!(set_background_lowered(true), "hidden");
        assert!(!set_background_lowered(true), "a second turn changes nothing");
        assert_eq!(render_scale(), BACKGROUND_SCALE);
        assert_eq!(drawn_len(1000), 500);
        // The user picks Balanced while it is hidden (as `set_performance` does, without the file).
        PERFORMANCE.store(Performance::Balanced as u8, Ordering::Relaxed);
        assert_eq!(render_scale(), BACKGROUND_SCALE);
        assert!(set_background_lowered(false), "shown");
        assert_eq!(render_scale(), Performance::Balanced.scale());
        PERFORMANCE.store(before, Ordering::Relaxed);
    }

    /// With Flash-style edges hiding drops only the scale: the edge switch and the process-wide
    /// edge mode stay as they were through hide and show. Under MSAA the quality drops too.
    #[test]
    fn hiding_with_flash_style_edges_leaves_the_edge_mode_alone() {
        use super::*;
        use ruffle_render::tessellator::{edge_mode, flash_aa_switch};
        let before = (flash_aa_switch(), edge_mode());
        // Hidden, Flash-style edges.
        set_background_lowered(true);
        assert_eq!(background_quality_tab(true, true, Some(3)), None, "no quality change");
        assert_eq!((flash_aa_switch(), edge_mode()), before);
        // Shown again.
        set_background_lowered(false);
        assert_eq!(background_quality_tab(false, true, Some(3)), None);
        assert_eq!((flash_aa_switch(), edge_mode()), before);
        // Under MSAA the shown tab goes to Low while hidden, and not once shown.
        assert_eq!(background_quality_tab(true, false, Some(3)), Some(3));
        assert_eq!(background_quality_tab(false, false, Some(3)), None);
    }

    /// Under the CPU renderer the panel and the log never claim a wgpu thread or wgpu edges.
    #[test]
    fn the_cpu_renderer_is_shown_as_what_it_uses() {
        use super::*;
        use grimlite_egui::perf::AntiAliasing;
        let cpu = hardware_in_use("llvmpipe".into(), true, true, true, false);
        assert!(!cpu.render_thread && !cpu.present_thread);
        assert_eq!(cpu.anti_aliasing, AntiAliasing::Analytic);
        assert_eq!(hardware_in_use("x".into(), true, false, false, true).anti_aliasing, AntiAliasing::Analytic);
        let gpu = hardware_in_use("RTX".into(), false, true, true, false);
        assert!(gpu.render_thread && gpu.present_thread);
        assert_eq!(gpu.anti_aliasing, AntiAliasing::Msaa);
        assert_eq!(hardware_in_use("RTX".into(), false, false, false, true).anti_aliasing, AntiAliasing::FlashStyle);
    }

    /// The CPU renderer turns the Flash-style switch off, yet draws exact smooth edges at any
    /// quality: hiding never drops its quality, as with Flash-style edges.
    #[test]
    fn hiding_under_the_cpu_renderer_keeps_the_quality() {
        use super::*;
        assert!(smooth_edges_for(false, true), "vello_cpu draws its own smooth edges");
        assert!(smooth_edges_for(true, false) && !smooth_edges_for(false, false));
        assert_eq!(background_quality_tab(true, smooth_edges_for(false, true), Some(3)), None);
        assert_eq!(background_quality_tab(true, smooth_edges_for(false, false), Some(3)), Some(3));
    }

    #[test]
    fn a_held_performance_setting_is_never_saved_as_the_players_own() {
        use super::*;
        use grimlite_egui::perf::{LagPreset, PerfSettings, SettingsChange};
        let holds = PerfHolds::new();
        let own = PerfSettings { warn_mb: 1536, slow_in_background: true, fps_cap: 24, lag_preset: LagPreset::Best };
        holds
            .hold(1, &[(PerfField::FpsCap, 60), (PerfField::SlowInBackground, 0), (PerfField::LagPreset, 2)])
            .unwrap();
        let shown = held_over(own, &holds);
        assert_eq!((shown.fps_cap, shown.slow_in_background, shown.lag_preset), (60, false, LagPreset::Low));
        // The window sends all of the settings back with one changed.
        let saved = owners_pick(own, SettingsChange { shown, picked: PerfSettings { warn_mb: 2048, ..shown } }, &holds);
        assert_eq!(saved, PerfSettings { warn_mb: 2048, ..own });
        assert_eq!(holds.value(PerfField::FpsCap), Some(60), "still held");
        // Changing a held one by hand ends its hold and no other.
        let saved = owners_pick(own, SettingsChange { shown, picked: PerfSettings { fps_cap: 30, ..shown } }, &holds);
        assert_eq!(saved, PerfSettings { fps_cap: 30, ..own });
        assert_eq!(holds.value(PerfField::FpsCap), None);
        assert_eq!(holds.value(PerfField::SlowInBackground), Some(0));
        // The holds end after the click and before it is applied: what they showed is not kept.
        let change = SettingsChange { shown, picked: PerfSettings { warn_mb: 2048, ..shown } };
        holds.release(1, None);
        assert_eq!(owners_pick(own, change, &holds), PerfSettings { warn_mb: 2048, ..own });
        for index in 0..3 {
            assert_eq!(lag_preset_index(lag_preset_from(index)), index);
            // A held preset draws at the render scale the same preset has in the window.
            let scale = performance_for(lag_preset_from(index).effect().render);
            assert_eq!(scale as i64, index);
        }
    }

    #[test]
    fn performance_mode_is_read_back_as_it_was_saved() {
        use super::Performance;
        assert_eq!(Performance::from_saved("fast\n"), Performance::Fast);
        assert_eq!(Performance::from_saved("balanced"), Performance::Balanced);
        // Anything else is off: an empty file, a level a later version might add.
        assert_eq!(Performance::from_saved(""), Performance::Off);
        assert_eq!(Performance::from_saved("fastest"), Performance::Off);
        assert_eq!(Performance::from_saved("logical\n"), Performance::Logical);
        for level in [
            Performance::Off,
            Performance::Balanced,
            Performance::Fast,
            Performance::Logical,
        ] {
            assert_eq!(Performance::from_index(level as u8), level);
        }
        // Off draws every pixel; each level draws fewer than the one before.
        assert_eq!(Performance::Off.scale(), 1.0);
        assert!(Performance::Balanced.scale() < 1.0);
        assert!(Performance::Fast.scale() < Performance::Balanced.scale());
    }

    #[cfg(unix)]
    #[test]
    fn a_running_process_is_seen_and_a_gone_one_is_not() {
        assert!(super::process_exists(std::process::id()));
        // A child that has ended and been waited for is gone.
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(!super::process_exists(pid));
        assert!(!super::process_exists(0));
    }

    #[test]
    fn the_logical_level_draws_one_pixel_per_point() {
        assert_eq!(super::logical_scale(2.0), 0.5);
        assert_eq!(super::logical_scale(1.5), 1.0 / 1.5);
        // A screen without Retina (or a bad factor) is drawn in full.
        assert_eq!(super::logical_scale(1.0), 1.0);
        assert_eq!(super::logical_scale(0.5), 1.0);
    }

    const NEW: [&str; 8] = [
        "RUFFLE_LEAN_SCRIPTS",
        "RUFFLE_LEAN_FRAMES",
        "RUFFLE_LEAN_RENDER",
        "RUFFLE_PAGE_BLENDS",
        "RUFFLE_SHAPE_UPLOADS",
        "RUFFLE_PICK_BOUNDS",
        "RUFFLE_SHARP_SNAPSHOTS",
        "RUFFLE_EARLY_SCRIPTS",
    ];

    const THREAD: &str = super::RENDER_THREAD;

    /// Without frame interpolation.
    fn variables(files: &[&str]) -> Vec<&'static str> {
        super::drawing_variables(|name| files.contains(&name), false)
    }

    fn interpolating(files: &[&str]) -> Vec<&'static str> {
        super::drawing_variables(|name| files.contains(&name), true)
    }

    #[test]
    fn speed_ups_are_on_without_any_file() {
        assert_eq!(variables(&[]), NEW);
    }

    #[test]
    fn a_no_file_turns_one_speed_up_off() {
        let vars = variables(&["no-lean-render"]);
        assert!(!vars.contains(&"RUFFLE_LEAN_RENDER"));
        assert_eq!(vars.len(), NEW.len() - 1);
        // Also against the file that used to turn it on (the dev install has those).
        let vars = variables(&["lean-render", "no-lean-render"]);
        assert!(!vars.contains(&"RUFFLE_LEAN_RENDER"));
    }

    #[test]
    fn safe_drawing_turns_them_all_off() {
        assert_eq!(variables(&["safe-drawing"]), super::SAFE_DRAWING);
        // One can be brought back, to find the one at fault.
        let vars = variables(&["safe-drawing", "page-blends"]);
        assert!(vars.contains(&"RUFFLE_PAGE_BLENDS"));
        assert_eq!(vars.len(), super::SAFE_DRAWING.len() + 1);
    }

    #[test]
    fn the_render_thread_follows_frame_interpolation() {
        assert!(!variables(&[]).contains(&THREAD));
        // (Only on Windows so far.)
        assert_eq!(interpolating(&[]).contains(&THREAD), cfg!(windows));
        assert_eq!(
            interpolating(&[]).len(),
            NEW.len() + usize::from(cfg!(windows))
        );
        // Its files: on without interpolation, off with it.
        assert!(variables(&["render-thread"]).contains(&THREAD));
        assert!(!interpolating(&["no-render-thread"]).contains(&THREAD));
        assert!(!interpolating(&["render-thread", "no-render-thread"]).contains(&THREAD));
        assert!(!interpolating(&["safe-drawing"]).contains(&THREAD));
        // Listed once with both the setting and the file.
        let vars = interpolating(&["render-thread"]);
        assert_eq!(vars.iter().filter(|var| **var == THREAD).count(), 1);
    }

    /// The drawing variables with the threads saved as `render` and `present`.
    fn with(files: &[&str], interpolation: bool, render: Toggle, present: Toggle) -> Vec<&'static str> {
        super::drawing_variables_with(|name| files.contains(&name), interpolation, render, present)
    }

    use grimlite_egui::perf::{AntiAliasing, HardwareSettings, Toggle};

    #[test]
    fn an_unchanged_install_starts_with_the_threads_and_edges_of_before() {
        let unchanged = HardwareSettings::default();
        let switch_sets: [&[&str]; 7] = [
            &[],
            &["safe-drawing"],
            &["render-thread"],
            &["no-render-thread"],
            &["no-shape-uploads"],
            &["render-thread", "no-shape-uploads"],
            &["safe-drawing", "render-thread", "shape-uploads"],
        ];
        for files in switch_sets {
            for interpolation in [false, true] {
                let vars = with(files, interpolation, unchanged.render_thread, unchanged.present_thread);
                // The rule from before the setting, written out.
                let has = |name: &str| files.contains(&name);
                let uploads = vars.contains(&"RUFFLE_SHAPE_UPLOADS");
                let render_before = ((interpolation && !has("safe-drawing") && cfg!(windows)) || has("render-thread"))
                    && !has("no-render-thread")
                    && uploads;
                assert_eq!(vars.contains(&THREAD), render_before, "{files:?} {interpolation}");
                // The present thread is left to the renderer's own default (on on Windows),
                // except that a render thread turned on by file brings it along elsewhere.
                assert!(!vars.contains(&super::SERIAL_PRESENT), "{files:?}");
                assert_eq!(vars.contains(&super::PRESENT_THREAD), render_before && !cfg!(windows), "{files:?}");
                assert_eq!(vars, super::drawing_variables(|name| files.contains(&name), interpolation));
            }
        }
        // Edges: Flash-style, MSAA only with its switch, as before.
        assert_eq!(unchanged.anti_aliasing, AntiAliasing::FlashStyle);
        assert!(super::flash_aa_for(false, unchanged.anti_aliasing));
        assert!(!super::flash_aa_for(true, unchanged.anti_aliasing));
    }

    #[test]
    fn the_saved_threads_and_edges_reach_the_renderer() {
        // Render thread on without interpolation, off with it.
        assert!(with(&[], false, Toggle::On, Toggle::Auto).contains(&THREAD));
        assert!(!with(&[], true, Toggle::Off, Toggle::Auto).contains(&THREAD));
        // The troubleshooting switches still have the last word, and never without uploads.
        assert!(!with(&["no-render-thread"], false, Toggle::On, Toggle::Auto).contains(&THREAD));
        assert!(!with(&["no-shape-uploads"], false, Toggle::On, Toggle::Auto).contains(&THREAD));
        assert!(with(&["render-thread"], false, Toggle::Off, Toggle::Auto).contains(&THREAD));
        // Present thread: on everywhere, or kept on the main thread (Windows too).
        let on = with(&[], false, Toggle::Auto, Toggle::On);
        assert!(on.contains(&super::PRESENT_THREAD) && !on.contains(&super::SERIAL_PRESENT));
        let off = with(&[], false, Toggle::Auto, Toggle::Off);
        assert!(off.contains(&super::SERIAL_PRESENT) && !off.contains(&super::PRESENT_THREAD));
        // MSAA picked: no Flash-style edges.
        assert!(!super::flash_aa_for(false, AntiAliasing::Msaa));
    }

    /// The drawing variables on Windows (`windows`) or elsewhere.
    fn on(windows: bool, files: &[&str], interpolation: bool, render: Toggle, present: Toggle) -> Vec<&'static str> {
        super::drawing_variables_for(|name| files.contains(&name), interpolation, render, present, windows)
    }

    /// The window's frame is sent through the present thread after the render thread's
    /// submit; without a present thread the main thread would show the picture before. So
    /// the render thread never runs without it (review perf-ui#0).
    #[test]
    fn the_render_thread_never_runs_without_the_present_thread() {
        // Linux or macOS, Render thread On, Present thread Auto (off there): it comes along.
        let vars = with(&[], false, Toggle::On, Toggle::Auto);
        assert!(vars.contains(&THREAD), "{vars:?}");
        assert_eq!(vars.contains(&super::PRESENT_THREAD), !cfg!(windows), "{vars:?}");
        let vars = on(false, &["render-thread"], false, Toggle::Auto, Toggle::Auto);
        assert!(vars.contains(&THREAD) && vars.contains(&super::PRESENT_THREAD), "{vars:?}");
        // On Windows it is on by default: nothing to add.
        let vars = on(true, &[], true, Toggle::Auto, Toggle::Auto);
        assert!(vars.contains(&THREAD) && !vars.contains(&super::PRESENT_THREAD), "{vars:?}");
        for windows in [false, true] {
            // Present thread Off: no render thread, whatever turned it on.
            for (files, render) in [
                (&[][..], Toggle::On),
                (&[][..], Toggle::Auto),
                (&["render-thread"][..], Toggle::Auto),
            ] {
                let vars = on(windows, files, true, render, Toggle::Off);
                assert!(!vars.contains(&THREAD), "windows {windows} {files:?} {render:?}: {vars:?}");
                assert!(vars.contains(&super::SERIAL_PRESENT) && !vars.contains(&super::PRESENT_THREAD));
            }
            // No render thread: the present thread is left alone.
            let vars = on(windows, &[], true, Toggle::Off, Toggle::Auto);
            assert!(!vars.contains(&THREAD) && !vars.contains(&super::PRESENT_THREAD), "{vars:?}");
        }
    }

    /// Off Windows, where neither thread has been run, Auto turns neither on (the lead's
    /// rule for review perf-ui#1 and app-core#0); only On by hand does.
    #[test]
    fn auto_never_turns_the_threads_on_off_windows() {
        for interpolation in [false, true] {
            let vars = on(false, &[], interpolation, Toggle::Auto, Toggle::Auto);
            assert!(!vars.contains(&THREAD) && !vars.contains(&super::PRESENT_THREAD), "{vars:?}");
        }
        let vars = on(false, &[], false, Toggle::Auto, Toggle::On);
        assert!(vars.contains(&super::PRESENT_THREAD) && !vars.contains(&THREAD), "{vars:?}");
    }

    #[test]
    fn total_memory_is_read_from_meminfo() {
        let meminfo = "MemTotal:       16303104 kB\nMemFree:         1000000 kB\n";
        assert_eq!(super::meminfo_total_mb(meminfo), 15921);
        assert_eq!(super::meminfo_total_mb("nothing here"), 0);
        #[cfg(target_os = "linux")]
        assert!(super::total_memory_mb() > 0);
    }

    #[test]
    fn the_render_thread_is_never_on_without_the_shape_uploads() {
        for files in [
            &["render-thread", "no-shape-uploads"][..],
            &["render-thread", "safe-drawing"][..],
            &["no-shape-uploads"][..],
        ] {
            for vars in [variables(files), interpolating(files)] {
                assert!(!vars.contains(&THREAD), "{files:?}");
                assert!(!vars.contains(&"RUFFLE_SHAPE_UPLOADS"), "{files:?}");
            }
        }
    }

    #[test]
    fn the_dev_install_keeps_what_it_has() {
        let vars = variables(&[
            "flash-aa",
            "page-blends",
            "pick-bounds",
            "pick-stats",
            "lean-scripts",
            "lean-frames",
            "lean-render",
            "shape-uploads",
            "render-thread",
            // (No longer a switch file: it lost the graphics device on 2026-11-14.)
            "lean-pools",
        ]);
        for var in NEW.into_iter().chain([
            "RUFFLE_FLASH_AA",
            "RUFFLE_PICK_STATS",
            "RUFFLE_RENDER_THREAD",
        ]) {
            assert_eq!(vars.iter().filter(|v| **v == var).count(), 1, "{var}");
        }
        assert!(!vars.contains(&"RUFFLE_LEAN_POOLS"));
        // The render thread brings the present thread along where it is not on by default.
        assert_eq!(vars.contains(&super::PRESENT_THREAD), !cfg!(windows));
        assert_eq!(vars.len(), NEW.len() + 3 + usize::from(!cfg!(windows)));
    }
}

#[cfg(test)]
mod software_adapter_tests {
    use super::{
        Performance, SOFTWARE_DEFAULT_MEMORY_LIMIT_MB, compute_shape_eviction_unused_secs,
        default_shape_store_mb, resolve_default_stage_quality, resolve_software_defaults,
        resolve_software_renderer_choice,
    };

    #[test]
    fn default_stage_quality_stays_high_on_vello_cpu_and_low_on_warp_fallback() {
        use ruffle_render::quality::StageQuality;
        assert_eq!(resolve_default_stage_quality(true, true), StageQuality::High);
        assert_eq!(resolve_default_stage_quality(true, false), StageQuality::Low);
        assert_eq!(resolve_default_stage_quality(false, false), StageQuality::High);
        assert_eq!(resolve_default_stage_quality(false, true), StageQuality::High);
    }

    #[test]
    fn software_renderer_selection_honors_adapter_and_env_override() {
        assert!(resolve_software_renderer_choice(true, false, None));
        assert!(!resolve_software_renderer_choice(false, false, None));
        assert!(resolve_software_renderer_choice(false, true, None));
        assert!(resolve_software_renderer_choice(false, false, Some("cpu")));
        assert!(resolve_software_renderer_choice(false, false, Some("1")));
        assert!(!resolve_software_renderer_choice(true, true, Some("wgpu")));
        assert!(!resolve_software_renderer_choice(true, true, Some("0")));
    }

    #[test]
    fn software_defaults_apply_when_unset_for_aqw() {
        // vello_cpu keeps crisp 1.0x scale; WARP wgpu fallback uses Fast (0.7x).
        let (perf_cpu, mem_cpu) =
            resolve_software_defaults(true, true, false, Performance::Off, false, 0);
        assert_eq!(perf_cpu, Performance::Off);
        assert_eq!(mem_cpu, SOFTWARE_DEFAULT_MEMORY_LIMIT_MB);

        let (perf_warp, mem_warp) =
            resolve_software_defaults(true, false, false, Performance::Off, false, 0);
        assert_eq!(perf_warp, Performance::Fast);
        assert_eq!(mem_warp, SOFTWARE_DEFAULT_MEMORY_LIMIT_MB);
    }

    #[test]
    fn software_defaults_respect_explicit_user_overrides() {
        assert_eq!(
            resolve_software_defaults(true, false, true, Performance::Off, true, 0),
            (Performance::Off, 0)
        );
        assert_eq!(
            resolve_software_defaults(true, false, true, Performance::Balanced, false, 0),
            (Performance::Balanced, SOFTWARE_DEFAULT_MEMORY_LIMIT_MB)
        );
        assert_eq!(
            resolve_software_defaults(true, false, false, Performance::Off, true, 1024),
            (Performance::Fast, 1024)
        );
        assert_eq!(
            resolve_software_defaults(false, false, false, Performance::Off, false, 0),
            (Performance::Off, 0)
        );
    }

    #[test]
    fn shape_store_budget_scales_by_adapter_tier() {
        assert_eq!(default_shape_store_mb(true, true), 64);
        assert_eq!(default_shape_store_mb(true, false), 64);
        assert_eq!(default_shape_store_mb(false, true), 128);
        assert_eq!(default_shape_store_mb(false, false), 256);
    }

    #[test]
    fn shape_eviction_unused_secs_tightens_on_software_adapter() {
        assert_eq!(compute_shape_eviction_unused_secs(true, 32, 64), 180);
        assert_eq!(compute_shape_eviction_unused_secs(true, 100, 64), 120);
        assert_eq!(compute_shape_eviction_unused_secs(true, 150, 64), 60);
        assert_eq!(compute_shape_eviction_unused_secs(true, 150, 0), 600);

        assert_eq!(compute_shape_eviction_unused_secs(false, 128, 128), 600);
        assert_eq!(compute_shape_eviction_unused_secs(false, 200, 128), 180);
        assert_eq!(compute_shape_eviction_unused_secs(false, 300, 128), 120);
    }

    #[test]
    fn performance_from_saved_parses_explicit_off() {
        assert_eq!(Performance::from_saved("off\n"), Performance::Off);
        assert_eq!(Performance::from_saved("balanced\n"), Performance::Balanced);
        assert_eq!(Performance::from_saved("fast\n"), Performance::Fast);
    }
}

#[cfg(all(test, windows))]
mod intel_tests {
    /// Prints what the Intel check sees on this PC (run with `--nocapture`).
    #[test]
    fn intel_graphics_on_this_pc() {
        for low_power in [false, true] {
            let start = std::time::Instant::now();
            let result = super::intel_graphics(low_power);
            println!(
                "low_power={low_power}: {result:?} ({:.1} ms)",
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}

#[cfg(test)]
mod switch_tests {
    use super::{
        BY_FILE, DEFAULT_ON, RENDER_THREAD, SWITCHES, drawing_variables, file_beside_program, read_switches,
        switch_on, write_switch,
    };
    use std::path::{Path, PathBuf};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "bq-switches-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The app's program inside `BeastQuest.app` in `dir`, with a `no-early-scripts` file put
    /// next to the app.
    fn app_with_a_switch_file(dir: &Path) -> PathBuf {
        let exe = dir.join("BeastQuest.app/Contents/MacOS/beastquest");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(dir.join("no-early-scripts"), b"").unwrap();
        exe
    }

    #[test]
    fn a_release_build_reads_no_switch_file_beside_the_app() {
        let dir = TempDir::new("beside");
        let exe = app_with_a_switch_file(&dir.0);
        assert!(file_beside_program(&exe, "no-early-scripts"), "the file is where a debug build looks");

        let release = |name: &str| switch_on(name, &[], || file_beside_program(&exe, name), false);
        assert!(!release("no-early-scripts"));
        assert!(drawing_variables(release, false).contains(&"RUFFLE_EARLY_SCRIPTS"));

        // A debug build still reads it.
        let debug = |name: &str| switch_on(name, &[], || file_beside_program(&exe, name), true);
        assert!(!drawing_variables(debug, false).contains(&"RUFFLE_EARLY_SCRIPTS"));

        // In a release build the switch is the saved toggle.
        let saved = vec!["no-early-scripts".to_string()];
        let toggled = |name: &str| switch_on(name, &saved, || false, false);
        assert!(!drawing_variables(toggled, false).contains(&"RUFFLE_EARLY_SCRIPTS"));

        // A name that is not a switch is never on, saved or not.
        let unknown = vec!["no-update-check".to_string()];
        assert!(!switch_on("no-update-check", &unknown, || true, true));
    }

    #[test]
    fn switches_are_saved_whole_and_a_bad_file_is_kept_aside() {
        let dir = TempDir::new("saved");
        let path = dir.0.join("Settings").join(super::SWITCHES_FILE);
        assert_eq!(read_switches(&path), (Vec::new(), false));

        write_switch(&path, "no-atlas", true).unwrap();
        write_switch(&path, "verbose-log", true).unwrap();
        write_switch(&path, "not-a-switch", true).unwrap();
        assert_eq!(read_switches(&path).0, ["no-atlas", "verbose-log"]);
        write_switch(&path, "no-atlas", false).unwrap();
        assert_eq!(read_switches(&path).0, ["verbose-log"]);
        assert!(!path.with_extension("json.new").exists());

        // A file that does not read as switches turns none on and is kept before a new save.
        std::fs::write(&path, b"{ broken").unwrap();
        assert_eq!(read_switches(&path), (Vec::new(), true));
        write_switch(&path, "no-replay", true).unwrap();
        assert_eq!(std::fs::read(path.with_extension("json.bad")).unwrap(), b"{ broken");
        assert_eq!(read_switches(&path).0, ["no-replay"]);
    }

    /// Every switch the app reads (each name given to `exe_flag` anywhere in the app, and every
    /// drawing switch) is one of `SWITCHES`, so each has its toggle.
    #[test]
    fn every_switch_the_app_reads_is_a_toggle() {
        let mut names: Vec<String> = Vec::new();
        for (on, _, off) in DEFAULT_ON {
            names.push(on.into());
            names.push(off.into());
        }
        for (file, _) in BY_FILE {
            names.push(file.into());
        }
        names.extend(["safe-drawing".into(), "render-thread".into(), "no-render-thread".into()]);
        let _ = RENDER_THREAD;

        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![src];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap().replace(['\n', ' '], "");
                for part in text.split("exe_flag(\"").skip(1) {
                    if let Some(name) = part.split('"').next() {
                        names.push(name.to_string());
                    }
                }
            }
        }
        assert!(names.len() > 40, "{names:?}");
        for name in &names {
            assert!(SWITCHES.iter().any(|s| s.name == name), "{name} has no toggle");
        }
        for (i, switch) in SWITCHES.iter().enumerate() {
            assert!(!switch.hint.is_empty() && !switch.hint.contains('\u{2014}'), "{}", switch.name);
            assert!(!SWITCHES[..i].iter().any(|s| s.name == switch.name), "{} twice", switch.name);
        }
    }
}

/// The safe start after a hand-set hardware choice crashed BeastQuest before its first
/// picture (job 19, review app-core#0), one test per rule, in a settings folder of its own.
#[cfg(test)]
mod safe_start_tests {
    use super::{
        HARDWARE_STARTING_FILE, SafeStart, hand_set_choices, hardware_for_start, settle_start,
        start_went_well, take_safe_start,
    };
    use chrono::TimeZone;
    use grimlite_egui::perf::{AntiAliasing, HARDWARE_FILE, HardwareSettings, Toggle};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("bq-safe-start-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn now() -> chrono::DateTime<chrono::Local> {
        chrono::Local.with_ymd_and_hms(2026, 12, 29, 11, 42, 0).unwrap()
    }

    fn threads_on() -> HardwareSettings {
        HardwareSettings {
            render_thread: Toggle::On,
            present_thread: Toggle::On,
            ..HardwareSettings::default()
        }
    }

    fn save(dir: &Path, settings: &HardwareSettings) {
        std::fs::write(dir.join(HARDWARE_FILE), settings.to_text()).unwrap();
    }

    /// One start: the settings it uses, what it said, whether it left the marker.
    fn start(dir: &Path) -> (HardwareSettings, Option<SafeStart>, bool) {
        let used = hardware_for_start(dir);
        let (safe, left) = settle_start(dir, &used, now());
        assert_eq!(left, dir.join(HARDWARE_STARTING_FILE).exists());
        (used, safe, left)
    }

    #[test]
    fn a_start_that_dies_before_its_first_picture_puts_hand_set_choices_back_on_auto() {
        let folder = Folder::new("crash");
        let dir = &folder.0;
        save(dir, &threads_on());
        let (used, safe, left) = start(dir);
        assert_eq!((used, safe, left), (threads_on(), None, true));
        // It crashes before its first picture: the marker stays. The next start is on Auto.
        let (used, safe, left) = start(dir);
        assert_eq!(used, HardwareSettings::default());
        let kept_as = "beastquest-hardware-crashed-20261229-114200.txt";
        assert_eq!(
            safe,
            Some(SafeStart {
                turned_off: vec!["render thread On".into(), "present thread On".into()],
                kept_as: kept_as.into(),
            })
        );
        assert!(!left, "an Auto start left the marker");
        // The old settings are kept whole under the dated name; nothing hand-set is left.
        assert_eq!(HardwareSettings::load(&dir.join(kept_as)), threads_on());
        assert_eq!(HardwareSettings::load(&dir.join(HARDWARE_FILE)), HardwareSettings::default());
        assert!(!dir.join(HARDWARE_STARTING_FILE).exists());
    }

    #[test]
    fn the_player_is_told_once() {
        let pending = Mutex::new(Some(SafeStart { turned_off: vec!["present thread On".into()], kept_as: "x.txt".into() }));
        assert!(take_safe_start(&pending).is_some());
        assert_eq!(take_safe_start(&pending), None);
        // And the start after the safe one has nothing to tell.
        let folder = Folder::new("once");
        let dir = &folder.0;
        save(dir, &threads_on());
        start(dir);
        assert!(start(dir).1.is_some());
        assert_eq!(start(dir).1, None);
    }

    /// A first picture shown (also a crash or a kill by the OS after it) or a normal quit
    /// before it clears the marker: the next start keeps the choices.
    #[test]
    fn a_start_that_went_well_or_quit_normally_keeps_the_choices() {
        let folder = Folder::new("well");
        let dir = &folder.0;
        save(dir, &threads_on());
        for _ in 0..3 {
            let (used, safe, left) = start(dir);
            assert_eq!((used, safe, left), (threads_on(), None, true));
            start_went_well(dir);
            assert!(!dir.join(HARDWARE_STARTING_FILE).exists());
        }
        assert_eq!(HardwareSettings::load(&dir.join(HARDWARE_FILE)), threads_on());
    }

    #[test]
    fn a_start_without_hand_set_choices_never_falls_back() {
        let folder = Folder::new("auto");
        let dir = &folder.0;
        // No settings file, then one with everything on Auto: no marker, so a crash before
        // the first picture changes nothing.
        for _ in 0..2 {
            assert_eq!(start(dir), (HardwareSettings::default(), None, false));
            save(dir, &HardwareSettings::default());
        }
        let names: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, [HARDWARE_FILE], "{names:?}");
    }

    #[test]
    fn two_crashed_starts_in_a_row_never_loop() {
        let folder = Folder::new("twice");
        let dir = &folder.0;
        let picked = HardwareSettings { gpu: Some("NVIDIA GeForce RTX 3060".into()), anti_aliasing: AntiAliasing::Msaa, ..HardwareSettings::default() };
        save(dir, &picked);
        assert!(start(dir).2);
        // Crash 1: the safe start, which leaves no marker.
        let (_, safe, left) = start(dir);
        assert!(safe.is_some() && !left);
        // Crash 2 (any cause): an ordinary Auto start, nothing said, nothing moved again.
        for _ in 0..3 {
            assert_eq!(start(dir), (HardwareSettings::default(), None, false));
        }
        let kept = dir.join("beastquest-hardware-crashed-20261229-114200.txt");
        assert_eq!(HardwareSettings::load(&kept), picked, "the kept settings were lost");
    }

    #[test]
    fn a_second_safe_start_the_same_second_keeps_both_files() {
        let folder = Folder::new("same-second");
        let dir = &folder.0;
        for workers in [4, 8] {
            save(dir, &HardwareSettings { worker_threads: workers, ..HardwareSettings::default() });
            start(dir);
            start(dir);
        }
        let first = HardwareSettings::load(&dir.join("beastquest-hardware-crashed-20261229-114200.txt"));
        let second = HardwareSettings::load(&dir.join("beastquest-hardware-crashed-20261229-114200-2.txt"));
        assert_eq!((first.worker_threads, second.worker_threads), (4, 8));
    }

    #[test]
    fn the_choices_are_named_in_plain_words() {
        assert!(hand_set_choices(&HardwareSettings::default()).is_empty());
        let all = HardwareSettings {
            gpu: Some("Radeon RX 6600".into()),
            render_thread: Toggle::Off,
            present_thread: Toggle::On,
            worker_threads: 6,
            anti_aliasing: AntiAliasing::Msaa,
        };
        assert_eq!(
            hand_set_choices(&all),
            ["graphics Radeon RX 6600", "render thread Off", "present thread On", "6 worker threads", "MSAA edges"]
        );
    }
}
