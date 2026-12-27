//! BeastQuest: the control server on the desktop (Options > AI Control). The server, its
//! commands and their checks live in `grimlite_bot::control`; this side owns its lifetime
//! (on when the saved switch is, closed at exit), keeps the AI Control window's view
//! current, and answers the two commands that need the window: showing a tab and a
//! screenshot. Both are asked of the main thread through an event and waited for with a
//! timeout on the asking worker thread; the main thread never waits on a control client.

use crate::custom_event::{ControlRequest, RuffleEvent};
use crate::mugetsu::{self, PERF_HOLDS};
use crate::screenshot::{self, CaptureError, CaptureSlot};
use grimlite_bot::control::exec::{AppExecutor, ControlHost, HelpFlow, PerfSetting, hold_refused};
use grimlite_bot::control::launcher::{HelperLauncher, LauncherConfig};
use grimlite_bot::control::perf::{APP_LOG, PerfBefore, PerfField, PerfLog};
use grimlite_bot::control::protocol::{ControlError, ErrorCode};
use grimlite_bot::control::registry::TabRegistry;
use grimlite_bot::control::server::{ConnKind, ControlServer};
use grimlite_bot::control::{self as ctl, ControlSettings};
use grimlite_bot::script_library::skua;
use grimlite_egui::ai_control::{ControlAction, ControlBridge, ControlClientRow};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::event_loop::EventLoopProxy;

/// How often the AI Control window's list of connections is refreshed.
const VIEW_REFRESH: Duration = Duration::from_millis(500);

pub struct AppControl {
    host: Arc<ControlHost>,
    server: Arc<ControlServer>,
    /// Starts and ends Skua C# helpers for the Scripts window. It works whether or not the AI
    /// Control switch is on: a helper talks over its own socket pair, not the control socket.
    launcher: Arc<HelperLauncher>,
    bridge: Arc<ControlBridge>,
    settings_path: PathBuf,
    next_view: Instant,
}

impl AppControl {
    /// Builds the server (closed) and opens it when the saved switch is on.
    pub fn start(
        registry: Arc<TabRegistry>,
        bridge: Arc<ControlBridge>,
        capture: Arc<CaptureSlot>,
        proxy: EventLoopProxy<RuffleEvent>,
    ) -> Self {
        let host = Arc::new(ControlHost::with_default_paths(registry));
        host.set_app(Some(Arc::new(WindowSide {
            proxy: Mutex::new(proxy),
            capture,
        })));
        let server = ControlServer::new(Arc::clone(&host), env!("CARGO_PKG_VERSION"));
        let launcher = HelperLauncher::new(&server, LauncherConfig::app_default());
        skua::install_launcher(Some(launcher.clone()));
        let settings_path = ctl::settings_path();
        let enabled = ControlSettings::load(&settings_path).enabled;
        let cli_path = cli_path();
        bridge.update_view(|view| {
            view.enabled = enabled;
            view.risky_for_agents = false;
            view.cli_path = cli_path;
        });
        let control = Self {
            host,
            server,
            launcher,
            bridge,
            settings_path,
            next_view: Instant::now(),
        };
        if enabled {
            control.open();
        }
        control
    }

    /// Applies what the AI Control window asked for and refreshes its view. Called on every
    /// turn of the event loop; cheap when nothing changed.
    pub fn tick(&mut self) {
        let actions = self.bridge.take_actions();
        let changed = !actions.is_empty();
        for action in actions {
            match action {
                ControlAction::SetEnabled(on) => self.set_enabled(on),
                ControlAction::SetRiskyForAgents(on) => {
                    self.server.set_risky_for_agents(on);
                    tracing::info!(
                        "AI Control: risky actions for AI agents {}",
                        if on { "allowed" } else { "refused" }
                    );
                }
            }
        }
        let now = Instant::now();
        if changed || now >= self.next_view {
            self.next_view = now + VIEW_REFRESH;
            self.refresh_view();
        }
    }

    fn set_enabled(&self, on: bool) {
        let saved = ControlSettings { enabled: on }.save(&self.settings_path);
        if on {
            self.open();
        } else {
            self.server.close();
            self.bridge.update_view(|view| view.error = None);
            tracing::info!("AI Control: control server off");
        }
        if let Err(e) = saved {
            tracing::warn!("AI Control: the switch couldn't be saved: {e}");
            self.bridge
                .update_view(|view| view.error = Some(format!("Not saved for next launch: {e}")));
        }
    }

    fn open(&self) {
        if self.server.is_open() {
            return;
        }
        let dir = ctl::default_control_dir();
        match self.server.open(&dir) {
            Ok(path) => {
                tracing::info!("AI Control: listening at {}", grimlite_bot::home_path::display_path(&path));
                self.bridge.update_view(|view| view.error = None);
            }
            Err(e) => {
                tracing::warn!("AI Control: couldn't start in {}: {e}", grimlite_bot::home_path::display_path(&dir));
                self.bridge
                    .update_view(|view| view.error = Some(format!("Couldn't start: {e}")));
            }
        }
    }

    fn refresh_view(&self) {
        let socket = self.server.socket_path().map(|p| p.display().to_string());
        let clients: Vec<ControlClientRow> = self
            .server
            .clients()
            .into_iter()
            .map(|c| ControlClientRow {
                session: c.session,
                client: c.client,
                role: c.role.as_str().to_string(),
                how: match c.kind {
                    ConnKind::Inherited => "launched".to_string(),
                    ConnKind::Path => "socket".to_string(),
                },
                busy: c.in_flight,
            })
            .collect();
        let risky = self.host.risky_for_agents();
        self.bridge.update_view(|view| {
            view.socket_path = socket;
            view.clients = clients;
            view.risky_for_agents = risky;
        });
    }
}

impl Drop for AppControl {
    fn drop(&mut self) {
        // C# helpers get a stop and a short grace, then are ended; then clients are told
        // BeastQuest is closing, and the socket and key file are removed.
        skua::install_launcher(None);
        self.launcher.shutdown();
        self.server.shutdown();
        self.host.set_app(None);
    }
}

/// `beastquest-cli` next to the running app, when it is there. From an AppImage it is a link in
/// the data folder, which still works in the AI's saved setup after the app is closed.
fn cli_path() -> Option<String> {
    #[cfg(target_os = "linux")]
    if let Some(file) = grimlite_bot::home_path::appimage() {
        let folder = grimlite_bot::privacy::data_dir().join("bin");
        return match grimlite_bot::home_path::appimage_cli_link(&file, &folder) {
            Ok(link) => Some(link.display().to_string()),
            Err(e) => {
                tracing::warn!("no link to the command line tool: {e}");
                None
            }
        };
    }
    let exe = std::env::current_exe().ok()?;
    let cli = exe.parent()?.join("beastquest-cli");
    cli.is_file().then(|| cli.display().to_string())
}

/// The window, as the control server sees it.
struct WindowSide {
    proxy: Mutex<EventLoopProxy<RuffleEvent>>,
    capture: Arc<CaptureSlot>,
}

impl WindowSide {
    fn send(&self, request: ControlRequest) -> Result<(), ControlError> {
        self.proxy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send_event(RuffleEvent::GrimliteControl(request))
            .map_err(|_| ControlError::new(ErrorCode::AppUnavailable, "the app window is closing"))
    }
}

impl AppExecutor for WindowSide {
    fn select_tab(&self, tab: u64, timeout: Duration) -> Result<(), ControlError> {
        let (tx, rx) = sync_channel(1);
        self.send(ControlRequest::SelectTab(tab, tx))?;
        match rx.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(why)) => Err(ControlError::new(ErrorCode::NoTab, why)),
            Err(RecvTimeoutError::Timeout) => Err(ControlError::new(
                ErrorCode::Timeout,
                "the window did not switch tabs in time",
            )),
            Err(RecvTimeoutError::Disconnected) => Err(ControlError::new(
                ErrorCode::AppUnavailable,
                "the app window is closing",
            )),
        }
    }

    fn show_help(&self, what: HelpFlow, timeout: Duration) -> Result<(), ControlError> {
        if let HelpFlow::Chapter(name) = &what
            && grimlite_egui::shell::course::chapter_id(name).is_none()
        {
            return Err(ControlError::bad_request(format!(
                "no course chapter `{name}`; `what` must be tour, look, course, setup or one of: {}",
                grimlite_egui::shell::course::CHAPTERS.iter().map(|c| c.id).collect::<Vec<_>>().join(", ")
            )));
        }
        let (tx, rx) = sync_channel(1);
        self.send(ControlRequest::ShowHelp(what, tx))?;
        window_answer(&rx, timeout)
    }

    fn perf_log(&self) -> Option<Arc<PerfLog>> {
        Some(APP_LOG.clone())
    }

    fn perf_settings(&self) -> Result<Vec<PerfSetting>, ControlError> {
        Ok(PerfField::ALL
            .into_iter()
            .map(|field| {
                let own = mugetsu::own_perf_value(field);
                match PERF_HOLDS.value(field) {
                    Some(value) => PerfSetting { field, value, own: Some(own) },
                    None => PerfSetting { field, value: own, own: None },
                }
            })
            .collect())
    }

    fn hold_perf(&self, session: u64, values: &[(PerfField, i64)]) -> Result<PerfBefore, ControlError> {
        let before = PERF_HOLDS.hold(session, values).map_err(hold_refused)?;
        if let Err(closing) = self.send(ControlRequest::PerfHoldsChanged) {
            PERF_HOLDS.undo(&before);
            return Err(closing);
        }
        Ok(before)
    }

    fn undo_perf(&self, before: &PerfBefore) {
        PERF_HOLDS.undo(before);
        let _ = self.send(ControlRequest::PerfHoldsChanged);
    }

    fn release_perf(&self, session: u64, fields: Option<&[PerfField]>) -> Vec<PerfField> {
        let ended = PERF_HOLDS.release(session, fields);
        if !ended.is_empty() {
            let _ = self.send(ControlRequest::PerfHoldsChanged);
        }
        ended
    }

    fn show_window(&self, timeout: Duration) -> Result<(), ControlError> {
        let (tx, rx) = sync_channel(1);
        self.send(ControlRequest::ShowWindow(tx))?;
        window_answer(&rx, timeout)
    }

    fn open_panel(&self, panel: &str, timeout: Duration) -> Result<(), ControlError> {
        let names = grimlite_egui::shell::panel_names();
        if !names.iter().any(|name| name == panel) {
            return Err(ControlError::bad_request(format!(
                "no panel of that name; `panel` must be one of: {}",
                names.join(", ")
            )));
        }
        let (tx, rx) = sync_channel(1);
        self.send(ControlRequest::OpenPanel(panel.to_owned(), tx))?;
        window_answer(&rx, timeout)
    }

    fn screenshot(&self, timeout: Duration) -> Result<Vec<u8>, ControlError> {
        let deadline = Instant::now() + timeout;
        let (tx, rx) = sync_channel(1);
        self.capture.request(tx);
        self.send(ControlRequest::Redraw)?;
        screenshot::wait_for_frame(&rx, timeout)
            .and_then(|captured| screenshot::to_png(captured, deadline))
            .map_err(capture_error)
    }

    /// The main thread draws that tab's game alone and records its copy (`ControlRequest::
    /// TabPicture`); the copy is answered at once or from the present thread, and the wait for
    /// it, the readback and the PNG are done here, on the asking thread, up to `timeout`.
    fn tab_picture(&self, tab: u64, timeout: Duration) -> Result<Vec<u8>, ControlError> {
        let deadline = Instant::now() + timeout;
        let (tx, rx) = sync_channel(1);
        self.send(ControlRequest::TabPicture(tab, tx))?;
        screenshot::wait_for_tab_picture(&rx, timeout)
            .and_then(|captured| screenshot::to_png(captured, deadline))
            .map_err(capture_error)
    }
}

fn window_answer(rx: &Receiver<Result<(), String>>, timeout: Duration) -> Result<(), ControlError> {
    match rx.recv_timeout(timeout) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(why)) => Err(ControlError::new(ErrorCode::AppUnavailable, why)),
        Err(RecvTimeoutError::Timeout) => Err(ControlError::new(
            ErrorCode::Timeout,
            "the window did not answer in time",
        )),
        Err(RecvTimeoutError::Disconnected) => Err(ControlError::new(
            ErrorCode::AppUnavailable,
            "the app window is closing",
        )),
    }
}

fn capture_error(e: CaptureError) -> ControlError {
    let code = match &e {
        CaptureError::SecretOnScreen(_) | CaptureError::NotInGame(_) => ErrorCode::Refused,
        CaptureError::NoTab(_) => ErrorCode::NoTab,
        CaptureError::TimedOut(_) => ErrorCode::Timeout,
        CaptureError::Gone(_) => ErrorCode::AppUnavailable,
        CaptureError::Failed(_) => ErrorCode::Internal,
    };
    ControlError::new(code, e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shown_password_is_a_refusal_and_a_late_frame_a_timeout() {
        use grimlite_egui::screen_secrets::ScreenSecret;
        assert_eq!(
            capture_error(CaptureError::SecretOnScreen(ScreenSecret::Password)).code,
            ErrorCode::Refused
        );
        assert_eq!(
            capture_error(CaptureError::TimedOut("x".into())).code,
            ErrorCode::Timeout
        );
        assert_eq!(
            capture_error(CaptureError::Gone("x".into())).code,
            ErrorCode::AppUnavailable
        );
    }

    #[test]
    fn a_tab_at_the_login_screen_is_a_refusal_with_its_reason() {
        use crate::screenshot::GameScreen;
        let e = capture_error(CaptureError::NotInGame(GameScreen::LoginOrServers));
        assert_eq!(e.code, ErrorCode::Refused);
        assert!(
            e.message.starts_with("no screenshot: ") && e.message.contains("login"),
            "{}",
            e.message
        );
        let e = capture_error(CaptureError::NoTab(9));
        assert_eq!(e.code, ErrorCode::NoTab);
        assert_eq!(e.message, "no screenshot: there is no tab 9");
    }
}
