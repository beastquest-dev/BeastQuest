//! The app-level event hub: events that belong to no tab.
//!
//! `route.state`, `game.build_changed`, `health.result`, `schedule.task` and `queue.member`
//! ([`EventKind::is_app_level`]) come from parts of the app that have no `Bot`: the proxy gate,
//! the health check, the scheduler and the army queue. They publish here, on one hub for the
//! whole app, and never on a tab's. The control server subscribes to this hub when it is built,
//! whether or not a tab is open, so an app event is never lost for want of a tab; its frame
//! carries `"tab": null`. Alerts and the phone remote subscribe here the same way.
//!
//! Like a tab's hub, publishing never blocks and builds the event's data only when someone
//! listens to its kind.

use super::events::{EventHub, EventKind};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

static HUB: OnceLock<Arc<EventHub>> = OnceLock::new();

/// The app's hub, one per process. The app's control host (`ControlHost::with_default_paths`)
/// hands it to the control server.
pub fn hub() -> Arc<EventHub> {
    HUB.get_or_init(|| Arc::new(EventHub::default())).clone()
}

/// Publishes an app-level event on `hub`. A tab's kind is refused (returns false, nothing is
/// built or sent): a tab event without its tab would reach clients that asked for other tabs.
pub fn publish_on(hub: &EventHub, kind: EventKind, data: impl FnOnce() -> Value) -> bool {
    if !kind.is_app_level() {
        return false;
    }
    hub.publish(kind, data);
    true
}

/// Publishes an app-level event on the app's hub ([`hub`]).
pub fn publish(kind: EventKind, data: impl FnOnce() -> Value) -> bool {
    publish_on(&hub(), kind, data)
}

#[cfg(all(test, unix, not(target_os = "android")))]
#[path = "app_events_tests.rs"]
mod tests;
