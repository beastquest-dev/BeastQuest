//! BeastQuest: what became of a GPU device, kept per device.
//!
//! The GPU can drop the device (the driver ran out of memory or was reset). Everything made
//! with it is gone: pipelines, textures, shapes. The app then makes a new device and rebuilds
//! its renderers on it (`WgpuRenderBackend::rebuild`). Two things are remembered here:
//! - why a device was *lost*: nothing is drawn with it any more and its errors are tolerated;
//! - that a device was *retired*: a renderer on a new device took over. From then on the
//!   handles made with the old one say so (`is_lost` of the handle traits), and whoever keeps
//!   one registers its shape or bitmap again from its own copy.
//!
//! A late callback of the old device only ever marks the old device.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// What became of one device (see the module).
#[derive(Debug, Default)]
pub struct DeviceLoss {
    reason: Mutex<Option<String>>,
    lost: AtomicBool,
    retired: AtomicBool,
}

/// Of the device made last.
static CURRENT: Mutex<Option<Arc<DeviceLoss>>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl DeviceLoss {
    /// The record of a new device, the current one from now on. Kept by the device's callbacks
    /// (see `gpu_oom::install_error_handler`) and by the `Descriptors` made for it.
    pub(crate) fn of_new_device() -> Arc<Self> {
        let loss = Arc::new(Self::default());
        *lock(&CURRENT) = Some(loss.clone());
        loss
    }

    /// Why the current device was lost, or `None` while it works.
    pub(crate) fn current() -> Option<String> {
        lock(&CURRENT).as_ref().and_then(|loss| loss.reason())
    }

    /// The device is lost. Called inside wgpu, possibly with its locks held: this only
    /// remembers it. The first reason is kept.
    pub(crate) fn lose(&self, reason: String) {
        let mut kept = lock(&self.reason);
        if kept.is_none() {
            *kept = Some(reason);
        }
        self.lost.store(true, Ordering::Release);
    }

    /// Another device took over: every handle made with this one is to be made again.
    pub(crate) fn retire(&self) {
        self.lose("replaced by a new device".into());
        self.retired.store(true, Ordering::Release);
    }

    /// Why the device was lost, or `None` while it works.
    pub fn reason(&self) -> Option<String> {
        lock(&self.reason).clone()
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }
}

/// Draws, uploads and filters left out because a handle in them was from a retired device.
static STALE: AtomicU32 = AtomicU32::new(0);

/// Whether something made with a device whose `loss` this is can't be used any more. Using it
/// with the new device would be a fatal error, so it is left out instead and counted: whoever
/// kept the handle should have made it again.
pub(crate) fn is_stale(loss: &DeviceLoss, what: &str) -> bool {
    if !loss.is_retired() {
        return false;
    }
    if STALE.fetch_add(1, Ordering::Relaxed) < 20 {
        tracing::warn!(
            target: "ruffle_aqw_perf",
            "{what} left out: it was made with the graphics device that was lost"
        );
    }
    true
}

/// How many uses of a retired device's handles were left out so far.
pub fn stale_uses() -> u32 {
    STALE.load(Ordering::Relaxed)
}
