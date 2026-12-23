//! Game content may touch the clipboard only right after the person pressed a key or a mouse
//! button in the game window.
//!
//! `System.setClipboard` (AS2 and AS3) and the text-field copy, cut and paste all reach the
//! clipboard through `DesktopUiBackend`. Flash Player allowed `setClipboard` from any code;
//! here a write or a read is allowed only within [`GESTURE_WINDOW`] of a real key or mouse
//! button event from the window. Otherwise it is dropped and the first drop of the run is
//! logged. Input the bot or the control socket synthesizes never passes through the window's
//! event loop, so it never counts as a gesture.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long after a key or mouse button event game content may use the clipboard: a few
/// frames at the game's 24 fps, enough for a click handler that runs on the next frame.
pub const GESTURE_WINDOW: Duration = Duration::from_millis(250);

/// What happens to one clipboard access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    /// Dropped; `log` is true only for the first drop of the run.
    Dropped { log: bool },
}

#[derive(Debug, Default)]
pub struct Gate {
    last_gesture: Option<Instant>,
    dropped: u64,
}

impl Gate {
    pub const fn new() -> Self {
        Self { last_gesture: None, dropped: 0 }
    }

    /// A key or mouse button was pressed or released in the game window at `now`.
    pub fn note_gesture(&mut self, now: Instant) {
        self.last_gesture = Some(now);
    }

    /// Whether a clipboard access at `now` is allowed.
    pub fn check(&mut self, now: Instant) -> Decision {
        let recent = self
            .last_gesture
            .is_some_and(|at| now.checked_duration_since(at).is_some_and(|d| d <= GESTURE_WINDOW));
        if recent {
            return Decision::Allowed;
        }
        self.dropped += 1;
        Decision::Dropped { log: self.dropped == 1 }
    }
}

static GATE: Mutex<Gate> = Mutex::new(Gate::new());

/// Records a real key or mouse button event from the game window.
pub fn note_gesture() {
    if let Ok(mut gate) = GATE.lock() {
        gate.note_gesture(Instant::now());
    }
}

/// Whether game content may use the clipboard now (`what` names the access for the log).
/// A poisoned lock refuses: the clipboard is never reached without the check.
pub fn allow(what: &str) -> bool {
    let decision = match GATE.lock() {
        Ok(mut gate) => gate.check(Instant::now()),
        Err(_) => Decision::Dropped { log: true },
    };
    match decision {
        Decision::Allowed => true,
        Decision::Dropped { log } => {
            if log {
                tracing::warn!(
                    "Game content tried to {what} the clipboard without a key press or click; \
                     dropped (later drops this run are not logged)"
                );
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_with_no_gesture_is_dropped_and_logged_once() {
        let mut gate = Gate::new();
        let t = Instant::now();
        assert_eq!(gate.check(t), Decision::Dropped { log: true });
        assert_eq!(gate.check(t + Duration::from_millis(10)), Decision::Dropped { log: false });
        assert_eq!(gate.check(t + Duration::from_secs(5)), Decision::Dropped { log: false });
    }

    #[test]
    fn a_write_right_after_a_click_is_allowed() {
        let mut gate = Gate::new();
        let t = Instant::now();
        gate.note_gesture(t);
        assert_eq!(gate.check(t), Decision::Allowed);
        assert_eq!(gate.check(t + GESTURE_WINDOW), Decision::Allowed);
    }

    #[test]
    fn a_write_after_the_window_closes_is_dropped() {
        let mut gate = Gate::new();
        let t = Instant::now();
        gate.note_gesture(t);
        assert_eq!(gate.check(t + GESTURE_WINDOW + Duration::from_millis(1)), Decision::Dropped { log: true });
        // A new gesture opens it again; the log line stays at one per run.
        let later = t + Duration::from_secs(2);
        gate.note_gesture(later);
        assert_eq!(gate.check(later + Duration::from_millis(30)), Decision::Allowed);
        assert_eq!(gate.check(later + Duration::from_secs(1)), Decision::Dropped { log: false });
    }

    #[test]
    fn a_gesture_stamped_after_the_access_does_not_count() {
        let mut gate = Gate::new();
        let t = Instant::now();
        gate.note_gesture(t + Duration::from_millis(100));
        assert_eq!(gate.check(t), Decision::Dropped { log: true });
    }

    #[test]
    fn every_game_clipboard_path_in_the_backend_asks_the_gate() {
        let src = include_str!("backends/ui.rs");
        let get = src.find("fn clipboard_content").expect("read path");
        let set = src.find("fn set_clipboard_content").expect("write path");
        let get_body = &src[get..set];
        let set_body = &src[set..src[set..].find("\n    }\n").map(|e| set + e).expect("end")];
        assert!(get_body.contains("clipboard_gate::allow(\"read\")"), "{get_body}");
        assert!(set_body.contains("clipboard_gate::allow(\"write\")"), "{set_body}");
        let app = include_str!("app.rs");
        assert!(app.matches("clipboard_gate::note_gesture()").count() >= 2, "mouse and keyboard both note gestures");
    }
}
