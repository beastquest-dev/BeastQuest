//! AQW build: parallel command encoding.
//!
//! wgpu records render passes cheaply and does the expensive work (validation, resource
//! tracking, and the driver's own command recording) in `CommandEncoder::finish`. Crowded AQW
//! scenes record 1000-2000+ passes per frame, all in one encoder, so `finish` ran on one core.
//!
//! Instead, the frame's single command stream is cut into consecutive segments between render
//! passes; at submit time all segments are finished in parallel and submitted, in recording
//! order, in the same `queue.submit`. The GPU receives exactly the same commands in the same
//! order, within the same frame.

use crate::descriptors::Descriptors;
use rayon::prelude::*;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

// Per thread, not in the shared `Descriptors`: one thread renders one player, and several
// players (on several threads) can share `Descriptors` (Ruffle's test runner does). A segment
// must only ever be submitted by the player that recorded it.
thread_local! {
    /// Recorded-but-unfinished segments of the current command stream, in order.
    static SEGMENTS: RefCell<Vec<wgpu::CommandEncoder>> = const { RefCell::new(Vec::new()) };
    /// Total render passes at the last cut.
    static CUT_AT: Cell<u64> = const { Cell::new(0) };
    /// Total draw commands at the last cut.
    static CUT_AT_DRAWS: Cell<u64> = const { Cell::new(0) };
}

/// Turu: segments finished and submitted together at most. On Metal, wgpu makes a command
/// buffer of every pass (and of the barriers before it) when an encoder is finished, and they
/// count against the queue's 4096 until submitted: a crowded frame with skill animations on
/// (2000+ passes) ran out in one submit, which wgpu treats as a lost device ("the graphics
/// driver stopped working"). A segment has about [`PASSES_PER_SEGMENT`] passes, so a batch
/// stays far below that. (Mugetsu's D3D12 merges a pass's command buffers; Metal doesn't.)
/// Only [`finish_in_batches`] batches: Mugetsu's present thread (Windows by default) finishes
/// a frame's segments all at once.
const SEGMENTS_PER_SUBMIT: usize = 16;

/// Render passes per segment: enough to amortize per-encoder overhead, few enough that a
/// heavy frame splits across all cores.
const PASSES_PER_SEGMENT: u64 = 48;
/// Or this many draw commands: an atlas page's passes hold the draws of dozens of layers, so a
/// segment of 48 of them would be far more work than one of 48 ordinary passes.
const DRAWS_PER_SEGMENT: u64 = 256;

fn cut_points() -> (u64, u64) {
    (
        crate::perf_counters::total_passes(),
        crate::perf_counters::total_draws(),
    )
}

fn set_cut(at: (u64, u64)) {
    CUT_AT.with(|c| c.set(at.0));
    CUT_AT_DRAWS.with(|c| c.set(at.1));
}

/// `RUFFLE_SERIAL_ENCODING` keeps the single-encoder behavior, for A/B comparisons.
fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("RUFFLE_SERIAL_ENCODING").is_none())
}

/// Called only where no render pass is open on `encoder` (between passes). If enough passes
/// were recorded since the last cut, moves them into a pending segment and continues
/// recording into a fresh encoder.
pub fn maybe_cut(descriptors: &Descriptors, encoder: &mut wgpu::CommandEncoder) {
    if !enabled() {
        return;
    }
    let now = cut_points();
    if now.0.saturating_sub(CUT_AT.with(Cell::get)) < PASSES_PER_SEGMENT
        && now.1.saturating_sub(CUT_AT_DRAWS.with(Cell::get)) < DRAWS_PER_SEGMENT
    {
        return;
    }
    set_cut(now);
    let recorded = std::mem::replace(
        encoder,
        descriptors
            .device
            .create_command_encoder(&Default::default()),
    );
    SEGMENTS.with(|s| s.borrow_mut().push(recorded));
    crate::perf_counters::inc(crate::perf_counters::SEGMENTS);
}

/// Cuts unconditionally (if enabled). For work that isn't counted in render passes, like the
/// cacheAsBitmap/filter phase of a frame. Only call where no render pass is open.
pub fn cut_now(descriptors: &Descriptors, encoder: &mut wgpu::CommandEncoder) {
    if !enabled() {
        return;
    }
    set_cut(cut_points());
    let recorded = std::mem::replace(
        encoder,
        descriptors
            .device
            .create_command_encoder(&Default::default()),
    );
    SEGMENTS.with(|s| s.borrow_mut().push(recorded));
    crate::perf_counters::inc(crate::perf_counters::SEGMENTS);
}

/// Finishes all pending segments followed by `tail` (the encoder still being recorded into),
/// in parallel, returning the command buffers in recording order for a single submit.
///
/// Turu: past [`SEGMENTS_PER_SUBMIT`], the earlier segments are finished and submitted here,
/// a batch at a time, in order; the last batch is returned. The staging belt must be finished
/// before this is called (as it always is), since the early batches reach the GPU first.
pub fn finish_all(
    descriptors: &Descriptors,
    tail: wgpu::CommandEncoder,
) -> Vec<wgpu::CommandBuffer> {
    finish_in_batches(descriptors, take_all(tail))
}

/// Turu: [`finish_encoders`], past [`SEGMENTS_PER_SUBMIT`] finishing and submitting the
/// earlier ones here, a batch at a time, in order; the last batch is returned (see
/// [`finish_all`]). Also for a frame whose new shapes' uploads go ahead of it
/// (`crate::shape_uploads`, on in Mugetsu's frontend).
pub fn finish_in_batches(
    descriptors: &Descriptors,
    mut encoders: Vec<wgpu::CommandEncoder>,
) -> Vec<wgpu::CommandBuffer> {
    while encoders.len() > SEGMENTS_PER_SUBMIT {
        let rest = encoders.split_off(SEGMENTS_PER_SUBMIT);
        descriptors.queue.submit(finish_encoders(encoders));
        encoders = rest;
    }
    finish_encoders(encoders)
}

/// Drops the segments recorded so far on this thread without submitting them: at shutdown
/// (they hold the device; this thread's storage is freed last of all, when the graphics
/// driver is already gone). Returns how many there were.
pub fn clear() -> usize {
    SEGMENTS.with(|s| std::mem::take(&mut *s.borrow_mut()).len())
}

/// Takes the segments recorded so far on this thread, in order, without finishing them: the
/// command stream goes on being recorded by another thread (see `crate::render_thread`),
/// which takes them over with `restore`.
pub fn take_pending() -> Vec<wgpu::CommandEncoder> {
    SEGMENTS.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

/// Puts segments another thread recorded (`take_pending`) before this thread's own.
pub fn restore(mut earlier: Vec<wgpu::CommandEncoder>) {
    if earlier.is_empty() {
        return;
    }
    SEGMENTS.with(|s| {
        let mut segments = s.borrow_mut();
        earlier.append(&mut segments);
        *segments = earlier;
    });
}

/// Takes the pending segments followed by `tail`, in recording order, to be finished
/// elsewhere (`finish_encoders`; on the present thread, see `crate::present`). Only on the
/// thread that recorded them.
pub fn take_all(tail: wgpu::CommandEncoder) -> Vec<wgpu::CommandEncoder> {
    let mut encoders = SEGMENTS.with(|s| std::mem::take(&mut *s.borrow_mut()));
    set_cut(cut_points());
    encoders.push(tail);
    encoders
}

/// Finishes `encoders` in parallel, returning their command buffers in the same order.
pub fn finish_encoders(encoders: Vec<wgpu::CommandEncoder>) -> Vec<wgpu::CommandBuffer> {
    if encoders.len() == 1 {
        return encoders.into_iter().map(|e| e.finish()).collect();
    }
    if let Some(crew) = crew() {
        return finish_with_crew(crew, encoders);
    }
    encoders.into_par_iter().map(|e| e.finish()).collect()
}

/// On Apple silicon, the threads that help finish a frame. The global pool is no good for it
/// there: it has a thread per core at utility class, for background tessellation, so macOS
/// keeps all of them on the few efficiency cores, where the idle ones' yielding crowds out the
/// ones encoding while the frame waits. The crew runs at the frame's own class instead and
/// is sized to the performance cores of the chip. `RUFFLE_FRAME_CREW` sets the number of
/// helpers; 0 goes back to the global pool.
pub(crate) fn crew() -> Option<&'static rayon::ThreadPool> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        static CREW: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
        CREW.get_or_init(|| {
            let asked = std::env::var("RUFFLE_FRAME_CREW").ok();
            let helpers = crew_size(asked.as_deref(), performance_cores());
            (helpers > 0).then(|| build_crew(helpers)).flatten()
        })
        .as_ref()
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    None
}

/// Helpers next to the thread that waits for the frame: one performance core is that thread's
/// and one is left for the rest of the app.
#[cfg_attr(
    not(all(target_os = "macos", target_arch = "aarch64")),
    expect(dead_code)
)]
fn crew_size(asked: Option<&str>, performance_cores: usize) -> usize {
    const MOST: usize = 5;
    asked
        .and_then(|n| n.parse().ok())
        .filter(|n| *n <= 16)
        .unwrap_or_else(|| performance_cores.saturating_sub(2).clamp(1, MOST))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn performance_cores() -> usize {
    let mut cores: i32 = 0;
    let mut size = size_of::<i32>();
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            old: *mut std::ffi::c_void,
            old_size: *mut usize,
            new: *mut std::ffi::c_void,
            new_size: usize,
        ) -> i32;
    }
    // SAFETY: the value is an `int`, and `cores` and `size` outlive the call.
    let result = unsafe {
        sysctlbyname(
            c"hw.perflevel0.physicalcpu".as_ptr(),
            (&raw mut cores).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    // Every M-series chip has at least four.
    if result == 0 {
        usize::try_from(cores).unwrap_or(4)
    } else {
        4
    }
}

/// A crew of `helpers` threads at user-interactive class (public for the benchmark).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn build_crew(helpers: usize) -> Option<rayon::ThreadPool> {
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(helpers)
        .thread_name(|i| format!("frame-crew-{i}"))
        .start_handler(|_| {
            // SAFETY: a libSystem scheduling hint for the calling thread.
            let _ = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
        })
        .build()
        .inspect_err(|error| tracing::warn!("no frame crew: {error}"))
        .ok()
}

/// Finishes `encoders` on this thread and the crew together, each taking the next one left, so
/// the frame only ever waits for encoders already being finished.
pub fn finish_with_crew(
    crew: &rayon::ThreadPool,
    encoders: Vec<wgpu::CommandEncoder>,
) -> Vec<wgpu::CommandBuffer> {
    let helpers = crew
        .current_num_threads()
        .min(encoders.len().saturating_sub(1));
    in_turn(crew, helpers, encoders, |encoder| encoder.finish())
}

fn in_turn<T: Send, R: Send>(
    crew: &rayon::ThreadPool,
    helpers: usize,
    items: Vec<T>,
    work: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    let slots: Vec<Mutex<(Option<T>, Option<R>)>> = items
        .into_iter()
        .map(|item| Mutex::new((Some(item), None)))
        .collect();
    let next = AtomicUsize::new(0);
    let share = || {
        while let Some(slot) = slots.get(next.fetch_add(1, Ordering::Relaxed)) {
            let mut slot = slot.lock().expect("each slot is taken once");
            let item = slot.0.take().expect("each slot is taken once");
            slot.1 = Some(work(item));
        }
    };
    crew.in_place_scope(|scope| {
        for _ in 0..helpers {
            scope.spawn(|_| share());
        }
        share();
    });
    slots
        .into_iter()
        .map(|slot| {
            slot.into_inner()
                .expect("no panic")
                .1
                .expect("every slot was done")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crew_keeps_the_order_and_does_each_item_once() {
        let crew = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        for count in [0, 1, 2, 3, 40] {
            let done = in_turn(&crew, 3, (0..count).collect(), |n: usize| {
                std::thread::sleep(std::time::Duration::from_micros((n % 7) as u64 * 50));
                n * 2
            });
            assert_eq!(done, (0..count).map(|n| n * 2).collect::<Vec<_>>());
        }
    }

    #[test]
    fn the_crew_fits_every_m_series_chip() {
        // Performance cores: base chips 4, then Pro, Max and Ultra.
        for (cores, helpers) in [(4, 2), (6, 4), (8, 5), (12, 5), (24, 5), (0, 1)] {
            assert_eq!(crew_size(None, cores), helpers);
        }
        assert_eq!(crew_size(Some("0"), 12), 0);
        assert_eq!(crew_size(Some("3"), 12), 3);
        assert_eq!(crew_size(Some("many"), 12), 5);
    }
}
