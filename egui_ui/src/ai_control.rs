//! The bridge between Options > AI Control and the app, which owns the control server: the
//! window shows `ControlView` and queues `ControlAction`s; the app applies them once a frame
//! and keeps the view current. Desktop only: without a bridge the menu item is hidden.

use std::sync::Mutex;

/// One connected program, as the window lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ControlClientRow {
    pub session: u64,
    pub client: String,
    pub role: String,
    /// "launched" for a helper the app started, "socket" otherwise.
    pub how: String,
    pub busy: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ControlView {
    /// The saved switch: the server listens while this is on.
    pub enabled: bool,
    /// Allow risky actions for AI agents (not saved; off at every launch).
    pub risky_for_agents: bool,
    /// Where it listens, while it does.
    pub socket_path: Option<String>,
    /// Where `beastquest-cli` is, when the app found it next to itself.
    pub cli_path: Option<String>,
    pub clients: Vec<ControlClientRow>,
    /// Why the last change failed.
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlAction {
    SetEnabled(bool),
    SetRiskyForAgents(bool),
}

#[derive(Default)]
pub struct ControlBridge {
    view: Mutex<ControlView>,
    actions: Mutex<Vec<ControlAction>>,
}

impl ControlBridge {
    pub fn new(view: ControlView) -> Self {
        Self {
            view: Mutex::new(view),
            actions: Mutex::new(Vec::new()),
        }
    }

    pub fn view(&self) -> ControlView {
        self.view.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn update_view(&self, change: impl FnOnce(&mut ControlView)) {
        change(&mut self.view.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// Queues `action` and shows it in the view at once (the app applies it next frame).
    pub fn request(&self, action: ControlAction) {
        self.update_view(|v| match action {
            ControlAction::SetEnabled(on) => v.enabled = on,
            ControlAction::SetRiskyForAgents(on) => v.risky_for_agents = on,
        });
        self.actions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(action);
    }

    pub fn take_actions(&self) -> Vec<ControlAction> {
        std::mem::take(&mut *self.actions.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_show_at_once_and_drain_once() {
        let b = ControlBridge::default();
        b.request(ControlAction::SetEnabled(true));
        b.request(ControlAction::SetRiskyForAgents(true));
        let v = b.view();
        assert!(v.enabled && v.risky_for_agents);
        assert_eq!(b.take_actions().len(), 2);
        assert!(b.take_actions().is_empty());
    }
}
