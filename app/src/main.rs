#![deny(clippy::unwrap_used)]
// By default, Windows creates an additional console window for our program.
//
//
// This is silently ignored on non-windows systems.
// See https://docs.microsoft.com/en-us/cpp/build/reference/subsystem?view=msvc-160 for details.
#![windows_subsystem = "windows"]

mod app;
mod backends;
mod cli;
mod clipboard_gate;
mod custom_event;
mod dbus;
mod folders;
pub mod grimlite;
mod gui;
mod heap_cleanup;
mod heap_census;
mod instance;
mod log;
mod memory_split;
mod mugetsu;
mod player;
mod preferences;
mod screenshot;
mod session_log;
#[cfg(unix)]
mod control;
mod test_hooks;
#[cfg(feature = "tracy")]
mod tracy;
mod util;
#[cfg(windows)]
mod windows;

use crate::preferences::GlobalPreferences;
use anyhow::{Context, Error};
use app::App;
#[cfg(feature = "shell-completions")]
use clap::CommandFactory;
use clap::Parser;
use cli::Opt;
pub use mugetsu::window_title;
use ruffle_core::StaticCallstack;
use std::cell::RefCell;
use std::env;
use std::panic::PanicHookInfo;
use tracing_subscriber::fmt::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

thread_local! {
    /// AQW build: set by `mugetsu_args` when this start uses DirectX 12 because the Vulkan
    /// driver crashed before (the crashed file), to log it once logging is set up.
    static VULKAN_CRASHED: RefCell<Option<std::path::PathBuf>> = RefCell::default();
    /// AQW build: set by `mugetsu_args` when this start uses DirectX 12 because the graphics
    /// chip is Intel's (its name), to log it once logging is set up.
    static INTEL_DX12: RefCell<Option<String>> = RefCell::default();
    /// AQW build: set by `mugetsu_args` when this start uses Vulkan because DirectX 12
    /// crashed while starting before (the crashed file), to log it once logging is set up.
    static DX12_CRASHED: RefCell<Option<std::path::PathBuf>> = RefCell::default();
    static CALLSTACK: RefCell<Option<StaticCallstack>> = RefCell::default();
    static RENDER_INFO: RefCell<Option<String>> = RefCell::default();
    static SWF_INFO: RefCell<Option<String>> = RefCell::default();
}

#[cfg(feature = "tracy")]
#[global_allocator]
static GLOBAL: tracing_tracy::client::ProfiledAllocator<std::alloc::System> =
    tracing_tracy::client::ProfiledAllocator::new(std::alloc::System, 0);

// AQW build: since command encoding and wgpu cleanup moved to other threads, the main thread
// spent ~1/3 of its time in crowded scenes contending for the Windows process heap lock (its
// many small per-frame allocations racing the workers'). mimalloc gives every thread its own
// heap.
#[cfg(not(feature = "tracy"))]
#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

/// AQW build (macOS): mimalloc tags the memory it maps with tag 100 by default, which macOS
/// files under "IOAccelerator" (graphics memory): Activity Monitor and `vmmap` showed the whole
/// Rust heap as GPU memory. Tag 254 is one of the tags kept for applications. Set from a
/// load-time initializer, before the first allocation: mimalloc reserves its first arena
/// (1 GB of address space) with whatever tag is set then, and most of the heap comes from it.
/// (`MIMALLOC_OS_TAG=254` in the bundle's Info.plist does the same when launched from Finder.)
#[cfg(all(target_os = "macos", not(feature = "tracy")))]
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static SET_MIMALLOC_OS_TAG: extern "C" fn() = {
    extern "C" fn set_mimalloc_os_tag() {
        // SAFETY: sets a plain integer option; safe to call before mimalloc is initialized.
        unsafe { libmimalloc_sys::mi_option_set(libmimalloc_sys::mi_option_os_tag, 254) };
    }
    set_mimalloc_os_tag
};

/// AQW build: mimalloc, plus a count of live Rust heap bytes for the perf log (to tell a leak
/// in Ruffle/wgpu from one in the graphics driver). Counted per thread and published every
/// 1 MB of change, so it costs no shared atomics on the hot path.
#[cfg(not(feature = "tracy"))]
pub struct CountingAlloc;

#[cfg(not(feature = "tracy"))]
pub static HEAP_BYTES: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

#[cfg(not(feature = "tracy"))]
impl CountingAlloc {
    #[inline]
    fn record(delta: i64) {
        thread_local! {
            static PENDING: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
        }
        let _ = PENDING.try_with(|pending| {
            let value = pending.get() + delta;
            if value.abs() >= 1 << 20 {
                HEAP_BYTES.fetch_add(value, std::sync::atomic::Ordering::Relaxed);
                pending.set(0);
            } else {
                pending.set(value);
            }
        });
    }
}

#[cfg(not(feature = "tracy"))]
unsafe impl std::alloc::GlobalAlloc for CountingAlloc {
    #[inline]
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = unsafe { mimalloc::MiMalloc.alloc(layout) };
        if !ptr.is_null() {
            Self::record(layout.size() as i64);
        }
        heap_census::on_alloc(ptr, layout.size());
        ptr
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = unsafe { mimalloc::MiMalloc.alloc_zeroed(layout) };
        if !ptr.is_null() {
            Self::record(layout.size() as i64);
        }
        heap_census::on_alloc(ptr, layout.size());
        ptr
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // (Before freeing: once freed, another thread can be given the same address and
        // record it, and the census would then forget that allocation instead.)
        heap_census::on_dealloc(ptr, layout.size());
        unsafe { mimalloc::MiMalloc.dealloc(ptr, layout) };
        Self::record(-(layout.size() as i64));
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let stack = heap_census::before_realloc(ptr, layout.size(), new_size);
        let new = unsafe { mimalloc::MiMalloc.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            Self::record(new_size as i64 - layout.size() as i64);
        }
        heap_census::after_realloc(ptr, layout.size(), new, new_size, stack);
        new
    }
}

static RUFFLE_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "-",
    env!("CFG_RELEASE_CHANNEL"),
    " (",
    env!("VERGEN_GIT_SHA"),
    " ",
    env!("VERGEN_GIT_COMMIT_DATE"),
    ")"
);

fn panic_hook(info: &PanicHookInfo) {
    let mut script_stack = None;
    CALLSTACK.with(|callstack| {
        if let Some(callstack) = &*callstack.borrow() {
            callstack.avm2(|callstack| {
                println!("AVM2 stack trace: {callstack}");
                script_stack = Some(callstack.to_string());
            })
        }
    });

    let message = info.payload_as_str().unwrap_or("panic occurred");

    // AQW build: keep the crash and where it happened in the session log.
    tracing::error!(
        "fatal error: {info}\n{}",
        std::backtrace::Backtrace::force_capture()
    );

    // BeastQuest: and in a crash file of its own, written now (the session log is written on
    // another thread and may not get its last lines out before the process ends).
    let logs_dir = folders::logs_dir();
    let crash_file = session_log::record_panic(
        &logs_dir,
        chrono::Utc::now(),
        info,
        script_stack.as_deref(),
    )
    .ok();

    // AQW build (Mugetsu): no "report to the Ruffle developers" link (this is a modified build;
    // its crashes aren't theirs to triage). Say plainly what happened instead.
    const GPU_RESET_HINTS: [&str; 6] = [
        "lost",
        "suspended",
        "removed",
        "Acquiring a texture failed",
        "Out of Memory",
        "out of memory",
    ];
    let graphics_reset = GPU_RESET_HINTS.iter().any(|hint| message.contains(hint));
    let description = session_log::crash_dialog_text(
        message,
        graphics_reset,
        crash_file.as_deref(),
        &logs_dir,
    );
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("BeastQuest")
        .set_description(description)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

fn is_flag(arg: &std::ffi::OsString, flag: &str) -> bool {
    arg.to_str().is_some_and(|a| a.eq_ignore_ascii_case(flag))
}

/// Handle launcher-only flags before clap, while we are still single-threaded.
fn launch_args() -> (Vec<std::ffi::OsString>, bool) {
    let mut args: Vec<std::ffi::OsString> = env::args_os().collect();
    if args.iter().any(|a| is_flag(a, "--no-obs")) {
        args.retain(|a| !is_flag(a, "--no-obs"));
        // SAFETY: this runs first thing in `main`, before any other thread exists.
        unsafe { env::set_var("DISABLE_VULKAN_OBS_CAPTURE", "1") };
    }
    let gui = args.iter().any(|a| is_flag(a, "--gui"));
    args.retain(|a| !is_flag(a, "--gui"));
    (args, gui)
}

/// (option, short form, value)
type DefaultOption = (&'static str, Option<&'static str>, Option<&'static str>);

/// The options every start of the game has. They count for the whole session, so for a movie
/// opened later as well; what is meant for the game alone is decided in `player.rs` (its sockets).
const GAME_DEFAULTS: &[DefaultOption] = &[("--player-version", None, Some("9"))];

/// Without a movie, launch AQW through the embedded host SWF using the saved settings.
/// Only the process that owns the desktop session reaches here.
fn default_launch_args(
    args: Vec<std::ffi::OsString>,
    gui: bool,
    has_movie: bool,
) -> Vec<std::ffi::OsString> {
    if has_movie {
        // A movie was given: plain Ruffle.
        // (`RUFFLE_TEST_INTERPOLATION=1`, testing: with frame interpolation, as AQW can have.)
        if env::var_os("RUFFLE_TEST_INTERPOLATION").is_some() {
            ruffle_core::frame_interpolation::set_enabled(true);
        }
        // (`RUFFLE_TEST_SHAPE_WAIT=1`, testing: a frame waits for its new shapes only as long
        // as it does in AQW; a movie on the command line otherwise waits for them all.)
        if env::var_os("RUFFLE_TEST_SHAPE_WAIT").is_some() {
            ruffle_core::set_shape_wait(mugetsu::shape_wait());
        }
        // (`RUFFLE_TEST_FORGIVING_REMOVAL=1`, testing: a child removed again from inside its
        // own removal events is let through, as for AQW.)
        if env::var_os("RUFFLE_TEST_FORGIVING_REMOVAL").is_some() {
            ruffle_core::set_forgiving_removal(true);
        }
        // (`RUFFLE_TEST_UNCAPPED=1`, `RUFFLE_TEST_FPS_LIMIT=screen|N`, testing: uncapped
        // frame pacing, as AQW can have; see `mugetsu::load_pacing`.)
        if env::var_os("RUFFLE_TEST_UNCAPPED").is_some()
            || env::var_os("RUFFLE_TEST_FPS_LIMIT").is_some()
        {
            mugetsu::load_pacing();
        }
        // (`RUFFLE_TEST_PERFORMANCE=balanced|fast`, testing: Performance mode.)
        if env::var_os("RUFFLE_TEST_PERFORMANCE").is_some() {
            mugetsu::load_performance();
        }
        // (`RUFFLE_TEST_MEMORY_LIMIT_MB=<n>`, testing: the memory limit.)
        if env::var_os("RUFFLE_TEST_MEMORY_LIMIT_MB").is_some() {
            mugetsu::load_memory_limit();
        }
        return args;
    }
    mugetsu::set_plays_aqw();
    ruffle_core::frame_interpolation::set_enabled(mugetsu::saved_interpolation());
    ruffle_core::set_shape_wait(mugetsu::shape_wait());
    ruffle_core::set_forgiving_removal(true);
    // Flash-style edge smoothing (much lighter on laptops). MSAA was a choice in the menu
    // until 2.0.0 and is again in Options > Performance > Advanced, for strong graphics cards;
    // the `msaa` switch (see `mugetsu::exe_flag`) still draws with it, as the way back should
    // an item look wrong. What an earlier version saved (`mugetsu-edges.txt`) is not read.
    ruffle_render::tessellator::set_flash_aa(mugetsu::flash_aa_on());
    mugetsu::load_show_fps();
    mugetsu::load_pacing();
    mugetsu::load_performance();
    mugetsu::load_memory_limit();
    mugetsu::load_perf_settings();
    heap_census::enable_if_flagged();
    // AQW build: `layer-cache-check` switch = compare sampled cached layers with
    // fresh renders (see `ruffle_render_wgpu::layer_cache`).
    ruffle_render_wgpu::layer_cache::set_check_enabled(mugetsu::exe_flag("layer-cache-check"));
    let given = |flag: &str| {
        args.iter().skip(1).any(|a| {
            a.to_str()
                .is_some_and(|a| a == flag || a.starts_with(&format!("{flag}=")))
        })
    };
    // DirectX 12 is the default on Windows (since 2.0: as fast or faster than Vulkan in the
    // game, with far less memory held by the graphics driver). Vulkan is the default on Linux,
    // what the menu's other choice is, and what Windows uses where DirectX 12 crashed while
    // Mugetsu was starting (see `mugetsu::dx12_crashed_before`) or cannot be started at all
    // (see `GuiController::new`). The older rules stay for what they log and say in the
    // title: Intel/Qualcomm graphics (see `mugetsu::intel_graphics`), and a PC where the
    // Vulkan driver crashed while starting (see `mugetsu::vulkan_crashed_before`).
    let low_power = args
        .windows(2)
        .any(|pair| {
            (is_flag(&pair[0], "--power") || is_flag(&pair[0], "-p")) && is_flag(&pair[1], "low")
        })
        || args.iter().any(|a| is_flag(a, "--power=low"));
    mugetsu::apply_drawing_switches();
    let graphics = if given("--graphics") || given("-g") {
        "vulkan" // unused: the given option wins
    } else if let Some(chosen) = mugetsu::saved_graphics() {
        #[cfg(target_os = "linux")]
        mugetsu::add_title_note(chosen.name());
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        mugetsu::add_title_note(format!("{} · right-click here to change", chosen.name()));
        #[cfg(target_os = "macos")]
        mugetsu::add_title_note(chosen.name());
        chosen.cli_graphics_arg()
    } else if cfg!(target_os = "macos") {
        // Metal is the only graphics backend macOS offers (wgpu's Vulkan port needs MoltenVK).
        "metal"
    } else if let Some(module) = mugetsu::vulkan_crashed_before() {
        mugetsu::add_title_note("DirectX 12: Vulkan driver crashed on this PC");
        VULKAN_CRASHED.with(|crashed| *crashed.borrow_mut() = Some(module));
        "dx12"
    } else if let Some(module) = mugetsu::dx12_crashed_before() {
        // (Before the Intel rule: a DirectX 12 that crashes at start is no use there either.)
        mugetsu::add_title_note("Vulkan: DirectX 12 crashed on this PC");
        DX12_CRASHED.with(|crashed| *crashed.borrow_mut() = Some(module));
        "vulkan"
    } else if let Some(name) = mugetsu::intel_graphics(low_power) {
        INTEL_DX12.with(|intel| *intel.borrow_mut() = Some(name));
        "dx12"
    } else if cfg!(windows) {
        "dx12"
    } else {
        "vulkan"
    };
    let mut defaults = GAME_DEFAULTS.to_vec();
    // `--width`/`--height` are physical pixels. On Retina/HiDPI displays (macOS and scaled
    // Linux Wayland/X11 sessions) 960x580 would make the window a fraction of the 960x550 game,
    // so let the loader SWF's logical stage size decide there instead.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    defaults.extend([
        ("--width", None, Some("960")),
        ("--height", None, Some("580")),
    ]);
    defaults.extend([
        // Draw on the dedicated GPU when there is one.
        ("--power", Some("-p"), Some("high")),
        // No menu bar: the window is just the game.
        ("--no-gui", None, None),
        ("--graphics", Some("-g"), Some(graphics)),
    ]);
    let host_swf = crate::grimlite::ensure_host_swf();
    let mut full = vec![args[0].clone(), host_swf.into_os_string()];
    for (flag, short, value) in defaults {
        if (flag == "--no-gui" && gui) || given(flag) || short.is_some_and(given) {
            continue;
        }
        full.push(flag.into());
        if let Some(value) = value {
            full.push(value.into());
        }
    }
    full.extend(args.into_iter().skip(1));
    full
}

/// Lowers background Rayon worker threads below normal priority so vector tessellation and
/// segment encoding never starve the main frame, AVM2, or audio threads.
fn lower_worker_thread_priority() {
    #[cfg(windows)]
    windows::lower_worker_thread_priority();

    #[cfg(target_os = "macos")]
    {
        // `QOS_CLASS_UTILITY` steers background tessellation onto Apple Silicon efficiency
        // cores while keeping performance cores free for gameplay. The pool also encodes the
        // frame, so `BEASTQUEST_WORKER_QOS` can raise it for a comparison.
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
        }
        // SAFETY: standard macOS libSystem thread QoS hint for the calling thread.
        unsafe {
            let _ = pthread_set_qos_class_self_np(worker_qos().0, 0);
        }
    }

    #[cfg(target_os = "linux")]
    {
        // `PRIO_PROCESS` (0) with `who = 0` adjusts the calling thread's nice value on Linux.
        // Raising nice to +10 is always permitted for unprivileged processes; errors are ignored.
        const PRIO_PROCESS: i32 = 0;
        const WORKER_NICE: i32 = 10;
        unsafe extern "C" {
            fn setpriority(which: i32, who: u32, prio: i32) -> i32;
        }
        // SAFETY: standard libc `setpriority` hint for the calling thread.
        unsafe {
            let _ = setpriority(PRIO_PROCESS, 0, WORKER_NICE);
        }
    }
}

/// The macOS thread class of the worker pool (values from `<sys/qos.h>`) and its name.
/// `BEASTQUEST_WORKER_QOS=user-initiated` or `default` replaces utility.
#[cfg(target_os = "macos")]
fn worker_qos() -> (u32, &'static str) {
    parse_worker_qos(std::env::var("BEASTQUEST_WORKER_QOS").ok().as_deref())
}

#[cfg(any(target_os = "macos", test))]
fn parse_worker_qos(value: Option<&str>) -> (u32, &'static str) {
    match value {
        Some("user-initiated") => (0x19, "user-initiated"),
        Some("default") => (0x15, "default"),
        _ => (0x11, "utility"),
    }
}

/// How many worker threads to start: `BEASTQUEST_WORKER_THREADS` if it is between 1 and the
/// number of cores, else the count saved in Options > Performance (`saved`, 0 for none) if it
/// is in that range too, otherwise one per core (as before the setting existed).
fn worker_thread_count(value: Option<&str>, saved: u32, cores: usize) -> usize {
    let in_range = |n: &usize| (1..=cores).contains(n);
    value
        .and_then(|v| v.parse().ok())
        .filter(in_range)
        .or_else(|| usize::try_from(saved).ok().filter(in_range))
        .unwrap_or(cores)
}

/// The log's filter when `RUST_LOG` isn't set. By default the log keeps warnings, crash details
/// and the performance/memory summaries (`ruffle_aqw_perf`), but not AQW's own trace output (it
/// includes the login response with the account's email and username) or its script errors
/// (thousands per session). `verbose` (the `verbose-log` switch) restores Ruffle's usual logging.
fn default_log_filter(verbose: bool) -> &'static str {
    if verbose {
        "warn,ruffle=info,avm_trace=info"
    } else {
        "warn,ruffle_desktop=info,ruffle_aqw_perf=info,ruffle_core=warn,ruffle_core::avm2=off,ruffle_core::stub=off,avm_trace=off"
    }
}

/// BeastQuest: whether the game is drawn by the CPU renderer (`vello_cpu`, on a CPU adapter
/// such as llvmpipe or WARP) and not by wgpu. The perf summary shows the speed-ups of the
/// renderer actually in use only (see `App`'s perf line).
static CPU_RENDERER_IN_USE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) fn cpu_renderer_in_use() -> bool {
    CPU_RENDERER_IN_USE.load(std::sync::atomic::Ordering::Relaxed)
}

/// What the log calls the CPU renderer, with its partial redraw on or off.
pub(crate) fn cpu_renderer_note(partial_redraw: bool) -> String {
    format!(
        "vello_cpu (partial redraw {})",
        if partial_redraw { "on" } else { "off" }
    )
}

/// What the log calls wgpu on an adapter: its graphics API, adapter type and name.
pub(crate) fn gpu_renderer_note(backend: wgpu::Backend, device_type: wgpu::DeviceType, name: &str) -> String {
    format!("wgpu {} ({device_type:?}, {name})", backend.to_str())
}

/// BeastQuest: says in the log which renderer draws the game (`note`, see `cpu_renderer_note`
/// and `gpu_renderer_note`), once per player made, and remembers it for the perf summary. A log
/// without it can't tell a CPU-drawn session (whose GPU speed-ups never run) from a GPU one.
pub(crate) fn log_renderer_in_use(cpu: bool, note: &str) {
    CPU_RENDERER_IN_USE.store(cpu, std::sync::atomic::Ordering::Relaxed);
    tracing::info!(target: "ruffle_aqw_perf", "renderer in use: {note}");
}

fn main() -> Result<(), Error> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    grimlite_bot::control::helper_sandbox::dispatch();
    // AQW build: started again after a graphics change or a restart: the previous BeastQuest
    // ends first. (First thing, before any other thread exists: see the function.)
    mugetsu::wait_for_restarted_from();
    grimlite_bot::home_path::keep_new_files_private();
    #[cfg(windows)]
    let _console = windows::Console::attach();

    // Help, version, completions and invalid arguments can return without opening a game.
    let (args, gui) = launch_args();
    let requested = Opt::parse_from(&args);
    #[cfg(feature = "shell-completions")]
    if let Some(shell) = requested.completions {
        let mut cmd = Opt::command();
        clap_complete::generate(shell, &mut cmd, "ruffle", &mut std::io::stdout());
        return Ok(());
    }

    // Keep the lock through player shutdown, helper cleanup and the last log flush.
    let Some(instance) = instance::Instance::acquire().context("Checking the BeastQuest session")?
    else {
        return Ok(());
    };
    // Whether this is a new install is read before anything below writes to the settings
    // folder; read later, a first launch looks like an upgrade from the old top-bar layout.
    grimlite_egui::shell::layout::note_settings_folder_at_start();
    // BeastQuest: the one-time copy from the player's old folders into BeastQuest's own,
    // before anything reads them (the settings are read before the options are parsed).
    let folders_copy = folders::copy_at_launch();
    // AQW build: a last start that died before its first picture with hand-set hardware
    // choices puts them back on Auto, and a start with hand-set choices leaves its marker
    // until its first picture (see `mugetsu::settle_hardware_start`). Once the lock is held:
    // a second copy must not move the first one's files.
    mugetsu::settle_hardware_start();
    // AQW build: the start of the startup timeline (`app::startup_mark`), once the previous
    // BeastQuest is gone.
    let _ = app::PROCESS_START.set(std::time::Instant::now());
    // Configure global Rayon worker pool across all logical CPU cores (P + E cores on Apple Silicon,
    // all threads on x86_64/ARM64) so Ruffle's parallel segment encoding (`segments::finish_encoders`)
    // and background vector tessellation (`deferred_shapes`) spread evenly across every core.
    let worker_threads = worker_thread_count(
        std::env::var("BEASTQUEST_WORKER_THREADS").ok().as_deref(),
        mugetsu::hardware_at_start().worker_threads,
        std::thread::available_parallelism()
            .map(std::num::NonZero::get)
            .unwrap_or(4),
    );
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(worker_threads)
        .thread_name(|i| format!("grimlite-rayon-{i}"))
        .start_handler(|_| lower_worker_thread_priority())
        .build_global();

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        prev_hook(info);
        panic_hook(info);
    }));
    #[cfg(windows)]
    windows::install_crash_handler();

    // AQW (since its 2026-10-10 update) uses Flash APIs newer than its loader's SWF version;
    // show them to every movie.
    ruffle_core::set_show_all_apis(true);

    #[cfg(windows)]
    windows::aqw_tune_process();

    let opt = Opt::parse_from(default_launch_args(args, gui, requested.movie_url.is_some()));

    let preferences = GlobalPreferences::load(opt)?;

    // BeastQuest: one log per session in its own logs folder, the last few kept (see
    // `session_log`); every line passes through the redaction call point on its way in.
    let logs_path = folders::logs_dir();
    mugetsu::set_log_folder(logs_path.clone());
    let (log_path, log_file) = session_log::open_session(&logs_path, chrono::Utc::now())
        .with_context(|| format!("Couldn't start a log in {}", folders::shown(&logs_path)))?;

    // [NA] `_guard` cannot be `_` or it'll immediately drop
    // https://docs.rs/tracing-appender/latest/tracing_appender/non_blocking/index.html
    // The session log has a writer thread of its own, like stdout's, but one Save All Logs can
    // ask to write out every line so far before it copies the file.
    let (pipe_file, pipe_flush, _file_guard) = session_log::pipe(log_file);
    // (Save All Logs runs on the window's thread: the wait is short, and a copy made before the
    // writer caught up says so.)
    grimlite_egui::tools::report::save_logs::note_session_flush(move || pipe_flush.flush(session_log::SAVE_FLUSH_WAIT));
    let (non_blocking_stdout, _stdout_guard) = tracing_appender::non_blocking(std::io::stdout());

    // AQW build (Mugetsu): by default the log keeps warnings, crash details and Mugetsu's
    // performance/memory summaries, but not AQW's own trace output (it includes the login
    // response with the account's email and username) or its script errors (thousands per
    // session). The `verbose-log` switch (see `mugetsu::exe_flag`) restores Ruffle's usual
    // logging; RUST_LOG still overrides both.
    let verbose_log = mugetsu::exe_flag("verbose-log");
    let env_filter = tracing_subscriber::EnvFilter::builder().parse_lossy(
        env::var("RUST_LOG")
            .as_deref()
            .unwrap_or(default_log_filter(verbose_log)),
    );

    let subscriber = tracing_subscriber::registry()
        .with(env_filter)
        .with(Layer::new().with_writer(non_blocking_stdout))
        .with(Layer::new().with_writer(move || pipe_file.clone()).with_ansi(false));

    #[cfg(feature = "tracy")]
    let subscriber = {
        let tracy_subscriber = tracing_tracy::TracyLayer::new(tracy::RuffleTracyConfig::default());
        subscriber.with(tracy_subscriber)
    };

    subscriber.init();

    tracing::info!("BeastQuest {} (Ruffle {RUFFLE_VERSION})", mugetsu::VERSION);
    tracing::info!("Log: {}", folders::shown(&log_path));
    match folders_copy {
        Some(Ok(report)) if !report.already_done => tracing::info!(
            "Copied from the old folders once: {} setting files, {} saved game objects; left there: {} that can hold a login, {} already here, {} other",
            report.setting_files,
            report.saved_objects,
            report.left_login,
            report.left_existing,
            report.left_other
        ),
        Some(Err(err)) => tracing::warn!("Couldn't copy from the old folders: {err}"),
        _ => {}
    }
    // AQW build: the test switches this run was started with, so a log says which launcher
    // (or comparison) it is from.
    let mut switches: Vec<String> = env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.to_str()?.to_string();
            name.starts_with("RUFFLE_")
                .then(|| format!("{name}={}", value.to_string_lossy()))
        })
        .collect();
    if !switches.is_empty() {
        switches.sort();
        tracing::info!("Test switches: {}", switches.join(", "));
    }
    #[cfg(target_os = "macos")]
    tracing::info!("Worker pool: {} threads, {}", rayon::current_num_threads(), worker_qos().1);
    INTEL_DX12.with(|intel| {
        if let Some(name) = &*intel.borrow() {
            tracing::info!(
                "Using DirectX 12 on {name}: its Vulkan driver is less reliable (Intel, Qualcomm)"
            );
        }
    });
    VULKAN_CRASHED.with(|crashed| {
        if let Some(module) = &*crashed.borrow() {
            tracing::warn!(
                "Using DirectX 12: the Vulkan driver crashed on this PC before ({})",
                module.display()
            );
        }
    });
    DX12_CRASHED.with(|crashed| {
        if let Some(module) = &*crashed.borrow() {
            tracing::warn!(
                "Using Vulkan: DirectX 12 crashed on this PC while starting before ({})",
                module.display()
            );
        }
    });

    let result = App::new(preferences, &instance).and_then(|(mut app, event_loop)| {
        let result = event_loop.run_app(&mut app).context("Event loop failure");
        // AQW build: where a crash while closing happened (see `windows::crash_filter`).
        mugetsu::set_exit_phase(4);
        result
    });
    mugetsu::set_exit_phase(5);

    #[cfg(windows)]
    if let Err(error) = &result {
        eprintln!("{:?}", error)
    }

    // AQW build: returning normally runs every thread-local and static destructor while
    // Windows is already unloading DLLs; on a laptop (Intel, DirectX 12) that crashed inside
    // KERNELBASE (0x87A) after everything of ours had shut down and "closing: done" was logged.
    // Everything is dropped by now: flush the log and end the process here.
    if result.is_ok() {
        // A normal quit, even before the first picture: not a start that crashed.
        mugetsu::hardware_start_ended();
        drop(_file_guard);
        drop(_stdout_guard);
        mugetsu::set_exit_phase(6);
        // A crash on another thread right now gets its report written first.
        #[cfg(windows)]
        windows::wait_for_crash_report();
        std::process::exit(0);
    }

    result
}

#[cfg(all(test, target_os = "macos", not(feature = "tracy")))]
mod tests {
    /// `proc_regioninfo` (<sys/proc_info.h>).
    #[repr(C)]
    #[derive(Default)]
    struct RegionInfo {
        protection: u32,
        max_protection: u32,
        inheritance: u32,
        flags: u32,
        offset: u64,
        behavior: u32,
        user_wired_count: u32,
        user_tag: u32,
        pages_resident: u32,
        pages_shared_now_private: u32,
        pages_swapped_out: u32,
        pages_dirtied: u32,
        ref_count: u32,
        shadow_depth: u32,
        share_mode: u32,
        private_pages_resident: u32,
        shared_pages_resident: u32,
        obj_id: u32,
        depth: u32,
        address: u64,
        size: u64,
    }
    const PROC_PIDREGIONINFO: i32 = 7;

    unsafe extern "C" {
        fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut RegionInfo, size: i32)
        -> i32;
    }

    /// The tag macOS has for the memory region holding `address` (what `vmmap` files it under).
    fn region_tag(address: usize) -> u32 {
        let mut info = RegionInfo::default();
        let size = std::mem::size_of::<RegionInfo>() as i32;
        // SAFETY: `info` is a `proc_regioninfo` of `size` bytes; the call writes at most that.
        let written = unsafe {
            proc_pidinfo(
                std::process::id() as i32,
                PROC_PIDREGIONINFO,
                address as u64,
                &raw mut info,
                size,
            )
        };
        assert_eq!(written, size, "proc_pidinfo failed");
        info.user_tag
    }

    #[test]
    fn the_rust_heap_is_tagged_as_application_memory_not_graphics() {
        // SAFETY: reads a plain integer option.
        let tag = unsafe { libmimalloc_sys::mi_option_get(libmimalloc_sys::mi_option_os_tag) };
        assert_eq!(tag, 254);
        // Small and large blocks both come from memory mimalloc mapped with that tag.
        let small = Box::new([7u8; 64]);
        let large = vec![7u8; 8 << 20];
        assert_eq!(region_tag(small.as_ptr() as usize), 254);
        assert_eq!(region_tag(large.as_ptr() as usize), 254);
    }
}

#[cfg(test)]
mod worker_pool_tests {
    use super::{parse_worker_qos, worker_thread_count};

    #[test]
    fn workers_stay_at_utility_unless_asked() {
        assert_eq!(parse_worker_qos(None), (0x11, "utility"));
        assert_eq!(parse_worker_qos(Some("fast")), (0x11, "utility"));
        assert_eq!(parse_worker_qos(Some("default")), (0x15, "default"));
        assert_eq!(parse_worker_qos(Some("user-initiated")), (0x19, "user-initiated"));
    }

    #[test]
    fn a_bad_thread_count_means_one_per_core() {
        for bad in [None, Some(""), Some("0"), Some("-1"), Some("17"), Some("many")] {
            assert_eq!(worker_thread_count(bad, 0, 16), 16);
        }
        assert_eq!(worker_thread_count(Some("12"), 0, 16), 12);
    }

    #[test]
    fn the_saved_count_is_used_unless_the_variable_says_otherwise() {
        // Nothing saved: one per core, as before the setting.
        assert_eq!(worker_thread_count(None, 0, 8), 8);
        assert_eq!(worker_thread_count(None, 4, 8), 4);
        // More than there are cores (a profile from a bigger computer): one per core.
        assert_eq!(worker_thread_count(None, 32, 8), 8);
        // The variable wins; a bad one leaves the saved count.
        assert_eq!(worker_thread_count(Some("2"), 4, 8), 2);
        assert_eq!(worker_thread_count(Some("lots"), 4, 8), 4);
    }
}

#[cfg(test)]
mod start_order_tests {
    /// A new install is recognised only if the settings folder is read before this run writes to
    /// it, so the note comes before anything in `main` that saves, logs or starts a thread.
    #[test]
    fn the_settings_folder_is_read_before_main_writes_anything() {
        let src = include_str!("main.rs");
        let main_at = src.find("\nfn main()").expect("main");
        let main_src = &src[main_at..];
        let note = main_src
            .find("note_settings_folder_at_start()")
            .expect("main reads the settings folder at start");
        for later in [
            "rayon::ThreadPoolBuilder",
            "GlobalPreferences::load(",
            "create_dir_all",
            "File::create",
        ] {
            let at = main_src.find(later).unwrap_or_else(|| panic!("{later} is in main"));
            assert!(note < at, "the settings folder must be read before {later}");
        }
    }
}

/// The safe start after a hand-set hardware choice crashed (see
/// `mugetsu::settle_hardware_start`) runs once the single-instance lock is held, after the
/// settings folder was looked at, and a normal quit clears its marker.
#[cfg(test)]
mod safe_start_tests {
    #[test]
    fn the_hardware_start_is_settled_under_the_lock_and_a_normal_quit_clears_it() {
        let src = include_str!("main.rs");
        let main_src = &src[src.find("\nfn main()").expect("main")..];
        let at = |needle: &str| main_src.find(needle).unwrap_or_else(|| panic!("{needle} is in main"));
        let settle = at("mugetsu::settle_hardware_start();");
        assert!(at("instance::Instance::acquire()") < settle, "settled before the lock");
        assert!(at("note_settings_folder_at_start()") < settle, "settled before the folder was looked at");
        assert!(settle < at("rayon::ThreadPoolBuilder"), "settled after threads started");
        let quit = at("if result.is_ok() {");
        let ended = at("mugetsu::hardware_start_ended();");
        assert!(quit < ended && ended < at("std::process::exit(0);"), "a normal quit does not clear the marker");
    }
}

#[cfg(test)]
mod renderer_log_tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::layer::SubscriberExt;

    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What the release log keeps of `log`, under the default filter (no `verbose-log`).
    fn release_log(log: impl FnOnce()) -> String {
        let captured = Captured::default();
        let writer = captured.clone();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_subscriber::EnvFilter::builder().parse_lossy(super::default_log_filter(false)))
            .with(
                tracing_subscriber::fmt::Layer::new()
                    .with_writer(move || writer.clone())
                    .with_ansi(false),
            );
        tracing::subscriber::with_default(subscriber, log);
        String::from_utf8(captured.0.lock().unwrap().clone()).unwrap()
    }

    #[test]
    fn the_release_log_names_the_cpu_renderer() {
        let log = release_log(|| {
            super::log_renderer_in_use(true, &super::cpu_renderer_note(true));
        });
        assert!(log.contains("renderer in use: vello_cpu (partial redraw on)"), "{log:?}");
    }

    #[test]
    fn the_release_log_names_wgpu_and_its_adapter() {
        let log = release_log(|| {
            super::log_renderer_in_use(false, &super::gpu_renderer_note(wgpu::Backend::Vulkan, wgpu::DeviceType::Cpu, "llvmpipe"));
        });
        assert!(log.contains("renderer in use: wgpu vulkan (Cpu, llvmpipe)"), "{log:?}");
    }
}

#[cfg(test)]
mod launch_tests {
    use clap::Parser;

    #[test]
    fn a_start_of_the_game_leaves_the_socket_question_to_each_movie() {
        let defaults = super::GAME_DEFAULTS.iter().flat_map(|(flag, _, value)| [Some(*flag), *value]);
        let args = ["beastquest", "https://example.com/movie.swf"].into_iter().chain(defaults.flatten());
        let options = crate::cli::Opt::try_parse_from(args).unwrap();
        assert!(options.tcp_connections.is_none());
    }
}
