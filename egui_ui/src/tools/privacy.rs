//! BeastQuest: Proxy window (Options > Proxy) and the blocked screen.
//!
//! The window says in plain words whether a proxy is in use. With one, it shows the address
//! the game is seen from, this Mac's own address, when they were last compared, and has Check
//! now. It also sets the proxy, an optional home address, "Require a proxy" and the check
//! services. Every sentence is written to be true both for someone with no proxy (the game
//! connects directly) and for someone with one. The blocked screen covers the game whenever
//! the launch gate blocks it, with the reason and Retry.

use crate::perf::{PerfAction, PerfBridge};
use crate::screen_secrets::{ScreenSecret, mark};
use crate::system::{THIS_COMPUTER, this_computer};
use crate::{show_detached_window, theme};
use egui::{Context, RichText};
use grimlite_bot::privacy::{self, BlockKind, GateStatus, HomePrefix, Phase};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const WITHOUT_PROXY: &str =
    if cfg!(target_os = "linux") { "This computer without the proxy" } else { "This Mac without the proxy" };

pub struct PrivacyWindow {
    pub open: bool,
    /// The files have been read into the fields (done on first show, so building the window
    /// reads nothing).
    loaded: bool,
    proxy_input: String,
    home_input: String,
    /// The four check services: through the proxy (IPv4, IPv6), direct (IPv4, IPv6).
    check_inputs: [String; 4],
    require_proxy: bool,
    message: Option<(bool, String)>,
    test_result: Arc<Mutex<Option<Result<IpAddr, String>>>>,
    testing: bool,
    /// Reloads the game after Retry passes (Options > Performance's Restart game path).
    perf_bridge: Option<Arc<PerfBridge>>,
}

impl Default for PrivacyWindow {
    fn default() -> Self {
        Self::new()
    }
}

fn join_ips(ips: &[IpAddr]) -> String {
    ips.iter().map(IpAddr::to_string).collect::<Vec<_>>().join(", ")
}

/// How often the route is checked and the most time a leak can go unnoticed, for the window
/// and the blocked screen.
fn window_text() -> String {
    let fresh = privacy::gate::FRESH_FOR.as_secs();
    let interval = privacy::privacy_settings().recheck_interval();
    // A leak can start just after one check saw the proxy, while that check is still waiting
    // on its other answers; the timer starts when it ends, and the next check takes its own time.
    let open = (interval + privacy::check::CHECK_TIMEOUT * 2).as_secs();
    let interval = interval.as_secs();
    format!(
        "With a proxy in use, the route is checked when the game starts, within a few seconds \
         of a network change on {THIS_COMPUTER}, before any new connection made more than {fresh} s \
         after the last check, and every {interval} s. So if the route starts leaking, new game \
         connections can use it for at most {fresh} s, and connections already open for at \
         most about {open} s, before the game is blocked."
    )
}

impl PrivacyWindow {
    pub fn new() -> Self {
        Self {
            open: false,
            loaded: false,
            proxy_input: String::new(),
            home_input: String::new(),
            check_inputs: Default::default(),
            require_proxy: false,
            message: None,
            test_result: Arc::new(Mutex::new(None)),
            testing: false,
            perf_bridge: None,
        }
    }

    /// Lets Retry reload the game once the check passes.
    pub fn set_perf_bridge(&mut self, bridge: Arc<PerfBridge>) {
        self.perf_bridge = Some(bridge);
    }

    fn load_fields(&mut self) {
        self.loaded = true;
        self.proxy_input = match privacy::saved_proxy() {
            privacy::SavedProxy::On(url) => url.to_string(),
            privacy::SavedProxy::Off | privacy::SavedProxy::Broken(_) => String::new(),
        };
        self.home_input = privacy::home_addresses()
            .ok()
            .and_then(|homes| homes.first().map(HomePrefix::to_string))
            .unwrap_or_default();
        let settings = privacy::privacy_settings();
        self.check_inputs = [
            settings.check_url.clone(),
            settings.check_url_v6.clone(),
            settings.direct_url.clone(),
            settings.direct_url_v6.clone(),
        ];
        self.require_proxy = settings.proxy_required();
    }

    fn start_test(&mut self) {
        let raw = self.proxy_input.trim();
        if raw.is_empty() {
            self.message = Some((false, "Type a proxy address to test.".into()));
            return;
        }
        let proxy = match privacy::parse_proxy(raw) {
            Ok(url) => url,
            Err(e) => {
                self.message = Some((false, e));
                return;
            }
        };
        self.testing = true;
        let slot = self.test_result.clone();
        std::thread::spawn(move || {
            let result = privacy::test_proxy(&proxy);
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(result);
            }
        });
    }

    pub fn show(&mut self, ctx: &Context) {
        self.show_gate(ctx);
        if !self.open {
            return;
        }
        if !self.loaded {
            self.load_fields();
        }
        if self.testing {
            if let Some(result) = self.test_result.lock().ok().and_then(|mut g| g.take()) {
                self.testing = false;
                self.message = Some(match result {
                    Ok(ip) => (true, format!("Through this proxy, websites see: {ip}")),
                    Err(e) => (false, format!("Test failed: {e}")),
                });
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }

        let gate_status = privacy::gate_if_started().map(|gate| gate.status());
        let mut open = self.open;
        show_detached_window(ctx, "beastquest_privacy", "Proxy", [520.0, 640.0], &mut open, |ui| {
            mark(ui.ctx(), ScreenSecret::ProxyWindow);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.status_card(ui, gate_status.as_ref());
                ui.add_space(crate::theme::Space::SM);
                self.proxy_card(ui);
                ui.add_space(crate::theme::Space::SM);
                self.home_card(ui);
                ui.add_space(crate::theme::Space::SM);
                self.safety_card(ui);
                if let Some((ok, msg)) = &self.message {
                    let color = if *ok { theme::Palette::SUCCESS } else { theme::Palette::DANGER };
                    ui.add_space(crate::theme::Space::SM);
                    ui.label(RichText::new(msg).color(color));
                }
            });
        });
        self.open = open;
    }

    fn status_card(&self, ui: &mut egui::Ui, status: Option<&GateStatus>) {
        theme::card(ui, "Status", |ui| {
            let Some(status) = status else {
                ui.label(
                    RichText::new(
                        "Nothing has connected yet. The connection settings take effect when the \
                         game loads.",
                    )
                    .color(theme::Palette::TEXT_MUTED),
                );
                return;
            };
            let (headline, color) = headline(status);
            ui.label(RichText::new(headline).strong().size(crate::theme::Type::TITLE).color(color));
            if status.phase == Phase::Direct {
                return;
            }
            ui.add_space(crate::theme::Space::SM);

            let muted = theme::Palette::TEXT_MUTED;
            let row = |ui: &mut egui::Ui, label: &str, value: String| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{label}:")).color(muted));
                    ui.label(value);
                });
            };
            row(ui, "Proxy", status.proxy.clone().unwrap_or_else(|| "none set".into()));
            row(
                ui,
                "Game is seen from",
                if status.outbound.is_empty() {
                    "not known yet".into()
                } else {
                    join_ips(&status.outbound)
                },
            );
            row(
                ui,
                WITHOUT_PROXY,
                if status.own.is_empty() {
                    "not known yet".into()
                } else {
                    join_ips(&status.own)
                },
            );
            row(
                ui,
                "Hidden",
                match status.differs_from_home() {
                    Some(true) => "Yes".into(),
                    Some(false) => "No".into(),
                    None => "Not confirmed".into(),
                },
            );
            row(ui, "Last checked", status.checked_text().unwrap_or_else(|| "never".into()));
            if !status.homes.is_empty() {
                row(
                    ui,
                    "Recorded home",
                    status.homes.iter().map(HomePrefix::to_string).collect::<Vec<_>>().join(", "),
                );
            }

            if !status.needs_restart {
                ui.add_space(crate::theme::Space::SM);
                let checking = status.phase == Phase::Checking;
                let label = if checking { "Checking..." } else { "Check now" };
                if theme::secondary_button_enabled(ui, !checking, label, [110.0, crate::theme::Space::CONTROL_H])
                    .on_hover_text(this_computer!("Compare the address seen through the proxy with ", "'s own address"))
                    .clicked()
                    && let Some(gate) = privacy::gate_if_started()
                {
                    gate.request_check();
                }
            }
        });
    }

    fn proxy_card(&mut self, ui: &mut egui::Ui) {
        theme::card(ui, "Network Proxy", |ui| {
            let field_w = ui.available_width();
            theme::text_input(ui, &mut self.proxy_input, "socks5h://127.0.0.1:1080", field_w)
                .on_hover_text("The address of a SOCKS5 proxy");
            ui.label(
                RichText::new(
                    this_computer!("Optional. With no proxy, the game connects straight from ", ". With a \
                     SOCKS5 proxy, game and web traffic both use it; if it goes down or shows \
                     ", "'s own address, the game is blocked and never connects directly. \
                     While a proxy is in use, links the game asks to open are not opened in your \
                     browser, which does not use the proxy; you can copy them instead. Restart \
                     BeastQuest after saving."),
                )
                .small()
                .color(theme::Palette::TEXT_MUTED),
            );
            ui.add_space(crate::theme::Space::SM);
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "Save", [80.0, crate::theme::Space::CONTROL_H])
                    .on_hover_text("Save this proxy. It takes effect after a restart")
                    .clicked()
                {
                    let raw = self.proxy_input.trim().to_string();
                    self.message = Some(if raw.is_empty() {
                        self.turn_off_message()
                    } else {
                        match privacy::parse_proxy(&raw) {
                            Ok(url) => match privacy::save_proxy(Some(&url)) {
                                Ok(()) => {
                                    self.require_proxy = privacy::privacy_settings().proxy_required();
                                    (true, "Saved. Restart BeastQuest to use it.".into())
                                }
                                Err(e) => (false, format!("Could not save: {e}")),
                            },
                            Err(e) => (false, e),
                        }
                    });
                }
                if theme::danger_button(ui, "Turn Off", true, [80.0, crate::theme::Space::CONTROL_H])
                    .on_hover_text("Remove the saved proxy")
                    .clicked()
                {
                    self.proxy_input.clear();
                    self.message = Some(self.turn_off_message());
                }
                let label = if self.testing { "Testing..." } else { "Test this proxy" };
                if theme::secondary_button_enabled(ui, !self.testing, label, [120.0, crate::theme::Space::CONTROL_H])
                    .on_hover_text("Shows the address a website sees through the proxy typed above")
                    .clicked()
                {
                    self.start_test();
                }
            });
        });
    }

    fn turn_off_message(&self) -> (bool, String) {
        match privacy::save_proxy(None) {
            Err(e) => (false, format!("Could not save: {e}")),
            Ok(()) if self.require_proxy => (
                true,
                "Proxy removed. Require a proxy is on, so after a restart the game stays \
                 blocked until a proxy is set."
                    .into(),
            ),
            Ok(()) => (
                true,
                this_computer!("Proxy removed. After a restart the game connects straight from ", ".").into(),
            ),
        }
    }

    fn home_card(&mut self, ui: &mut egui::Ui) {
        theme::card(ui, "Home Address", |ui| {
            ui.label(
                RichText::new(
                    this_computer!("Optional, and only used with a proxy. Each check already compares the \
                     proxy's address with ", "'s own address, found at that moment. Recording \
                     your home address, or your IPv6 block such as 2001:db8:1:200::/56, adds a \
                     second guard. It is kept in ~/.config/beastquest/home-ip.txt."),
                )
                .small()
                .color(theme::Palette::TEXT_MUTED),
            );
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                let field_w = (ui.available_width() - 90.0).max(120.0);
                theme::text_input(ui, &mut self.home_input, "203.0.113.7", field_w);
                if theme::secondary_button(ui, "Save", [80.0, crate::theme::Space::CONTROL_H])
                    .on_hover_text("Record this as your home address or block")
                    .clicked()
                {
                    self.message = Some(match HomePrefix::parse(&self.home_input) {
                        None => (false, "That is not an IP address or block.".into()),
                        Some(home) => match privacy::save_home_address(home) {
                            Ok(()) => {
                                if let Some(gate) = privacy::gate_if_started()
                                    && gate.phase() != Phase::Direct
                                {
                                    gate.request_check();
                                }
                                (true, "Home address saved. The next check uses it.".into())
                            }
                            Err(e) => (false, format!("Could not save: {e}")),
                        },
                    });
                }
            });
        });
    }

    fn safety_card(&mut self, ui: &mut egui::Ui) {
        theme::card(ui, "Safety", |ui| {
            let mut require = self.require_proxy;
            if theme::checkbox(ui, &mut require, "Require a proxy")
                .on_hover_text("Never let the game connect without a proxy")
                .changed()
            {
                let mut settings = privacy::privacy_settings();
                settings.require_proxy = Some(require);
                self.message = Some(match privacy::save_privacy_settings(&settings) {
                    Ok(()) => {
                        self.require_proxy = require;
                        (true, "Saved. It takes effect the next time BeastQuest starts.".into())
                    }
                    Err(e) => (false, format!("Could not save: {e}")),
                });
            }
            ui.label(
                RichText::new(
                    this_computer!("When on, a missing proxy setting blocks the game instead of letting it \
                     connect straight from ", ". Off until a proxy has been set, then on by \
                     default."),
                )
                .small()
                .color(theme::Palette::TEXT_MUTED),
            );
            ui.add_space(crate::theme::Space::SM);
            ui.label(RichText::new(window_text()).small().color(theme::Palette::TEXT_MUTED));
            ui.add_space(crate::theme::Space::SM);
            egui::CollapsingHeader::new("Check services")
                .id_salt("beastquest_privacy_check_services")
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            this_computer!("Services that answer with an IP address as plain text, used only \
                             while a proxy is in use. The first two are asked through the proxy; \
                             the last two are asked directly, to learn ", "'s own address, \
                             and should be a different service so no one service sees both. \
                             None of them is ever a game host, and none gets browser or account \
                             details."),
                        )
                        .small()
                        .color(theme::Palette::TEXT_MUTED),
                    );
                    let labels = [
                        "Through the proxy, IPv4",
                        "Through the proxy, IPv6",
                        "Direct, IPv4",
                        "Direct, IPv6",
                    ];
                    for (label, input) in labels.iter().zip(self.check_inputs.iter_mut()) {
                        ui.label(*label);
                        let field_w = ui.available_width();
                        theme::text_input(ui, input, "Web address of the service", field_w);
                    }
                    ui.add_space(crate::theme::Space::XS);
                    if theme::secondary_button(ui, "Save", [80.0, crate::theme::Space::CONTROL_H])
                        .on_hover_text("Use these services for the checks")
                        .clicked()
                    {
                        let mut settings = privacy::privacy_settings();
                        let [v4, v6, d4, d6] = self.check_inputs.clone().map(|s| s.trim().to_string());
                        settings.check_url = v4;
                        settings.check_url_v6 = v6;
                        settings.direct_url = d4;
                        settings.direct_url_v6 = d6;
                        self.message = Some(match privacy::save_privacy_settings(&settings) {
                            Ok(()) => (true, "Check services saved. The next check uses them.".into()),
                            Err(e) => (false, format!("Could not save: {e}")),
                        });
                    }
                });
        });
    }

    /// The blocked screen, the first-check notice, and the reload after a passing Retry.
    fn show_gate(&mut self, ctx: &Context) {
        let Some(gate) = privacy::gate_if_started() else {
            return;
        };
        if let Some(bridge) = &self.perf_bridge
            && gate.take_reload_request()
        {
            bridge.request(PerfAction::RestartGame);
        }
        let status = gate.status();
        if status.phase == Phase::Direct {
            return;
        }
        // Keep the screen current while the checks run in the background.
        ctx.request_repaint_after(Duration::from_millis(500));

        let blocked = status.phase == Phase::Blocked
            || (status.phase == Phase::Checking && status.reason.is_some());
        if blocked {
            self.blocked_screen(ctx, &status);
        } else if status.phase == Phase::Checking && !status.ever_safe {
            egui::Area::new(egui::Id::new("beastquest_gate_checking"))
                .anchor(egui::Align2::CENTER_TOP, [0.0, 48.0])
                .order(egui::Order::Foreground)
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(theme::Palette::BG_ELEVATED)
                        .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
                        .corner_radius(crate::theme::Radius::CONTROL)
                        .inner_margin(crate::theme::Pad::BANNER)
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(
                                    this_computer!("Checking that the proxy hides ", "'s address before the game connects..."),
                                )
                                .color(theme::Palette::TEXT_PRIMARY),
                            );
                        });
                });
        }
    }

    fn blocked_screen(&mut self, ctx: &Context, status: &GateStatus) {
        // Cover the game only: the sidebar, the top bar and docked tools stay usable.
        let cover = crate::shell::game_rect(ctx).unwrap_or_else(|| {
            let mut r = ctx.content_rect();
            r.min.y += crate::shell::TOP_BAR_HEIGHT;
            r
        });
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Background,
            egui::Id::new("beastquest_gate_cover"),
        ))
        .rect_filled(cover, 0.0, theme::Palette::BG_BASE);

        let retrying = status.phase == Phase::Checking;
        egui::Window::new("Game blocked")
            .id(egui::Id::new("beastquest_gate_blocked"))
            .collapsible(false)
            .resizable(false)
            .movable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(460.0)
            .show(ctx, |ui| {
                mark(ui.ctx(), ScreenSecret::BlockedNotice);
                ui.label(
                    RichText::new(this_computer!("The game is blocked to keep ", "'s address hidden"))
                        .strong()
                        .size(crate::theme::Type::BRAND)
                        .color(theme::Palette::DANGER),
                );
                ui.add_space(crate::theme::Space::SM);
                if let Some(reason) = &status.reason {
                    ui.label(RichText::new(reason).color(theme::Palette::TEXT_PRIMARY));
                }
                ui.add_space(crate::theme::Space::SM);
                let muted = theme::Palette::TEXT_MUTED;
                if let Some(proxy) = &status.proxy {
                    ui.label(RichText::new(format!("Proxy: {proxy}")).color(muted));
                }
                if !status.outbound.is_empty() {
                    ui.label(RichText::new(format!("Seen through the proxy: {}", join_ips(&status.outbound))).color(muted));
                }
                if !status.own.is_empty() {
                    ui.label(RichText::new(format!("{WITHOUT_PROXY}: {}", join_ips(&status.own))).color(muted));
                }
                if let Some(when) = status.checked_text() {
                    ui.label(RichText::new(format!("Checked: {when}")).color(muted));
                }
                ui.add_space(crate::theme::Space::SM);
                if status.needs_restart {
                    ui.label(
                        RichText::new("Fix the setting in Proxy, then restart BeastQuest.")
                            .color(theme::Palette::TEXT_PRIMARY),
                    );
                } else {
                    let again = match (status.kind, status.next_retry_text()) {
                        (Some(BlockKind::Unconfirmed), Some(at)) => {
                            format!(" BeastQuest also tries again on its own, next at {at}.")
                        }
                        _ => String::new(),
                    };
                    ui.label(
                        RichText::new(format!(
                            "Nothing reaches the game while this is up. Retry checks again.{again} \
                             When a check passes, the game restarts: every account tab closes and \
                             one opens at the login screen."
                        ))
                        .small()
                        .color(muted),
                    );
                }
                ui.add_space(crate::theme::Space::SM);
                ui.horizontal(|ui| {
                    if !status.needs_restart {
                        let label = if retrying { "Checking..." } else { "Retry" };
                        if theme::primary_button_enabled(ui, !retrying, label, [100.0, crate::theme::Space::CONTROL_H])
                            .clicked()
                            && let Some(gate) = privacy::gate_if_started()
                        {
                            gate.request_check();
                        }
                    }
                    // Retry is the one main action; when only a restart helps, Proxy settings is.
                    let size = [120.0, crate::theme::Space::CONTROL_H];
                    let settings = if status.needs_restart {
                        theme::primary_button(ui, "Proxy settings", size)
                    } else {
                        theme::secondary_button(ui, "Proxy settings", size)
                    };
                    if settings.clicked() {
                        self.open = true;
                    }
                });
            });
    }
}

/// The status card's first line and its colour.
fn headline(status: &GateStatus) -> (String, egui::Color32) {
    match status.phase {
        Phase::Direct => (
            this_computer!("No proxy is in use. The game connects straight from ", ", so game servers see \
             ", "'s internet address. To hide it, set a proxy below.")
                .into(),
            theme::Palette::TEXT_PRIMARY,
        ),
        Phase::Safe => (
            if status.own.is_empty() {
                format!("Hidden. The game is seen from {}.", join_ips(&status.outbound))
            } else {
                format!(
                    "Hidden. The game is seen from {}, not from {THIS_COMPUTER}'s own address ({}).",
                    join_ips(&status.outbound),
                    join_ips(&status.own)
                )
            },
            theme::Palette::SUCCESS,
        ),
        Phase::Checking if status.reason.is_some() => ("Blocked. Checking again...".into(), theme::Palette::DANGER),
        Phase::Checking => (
            "Checking the address the game would be seen from...".into(),
            theme::Palette::TEXT_PRIMARY,
        ),
        Phase::Blocked => (
            match status.kind {
                Some(BlockKind::Leak) => this_computer!("Blocked: the proxy showed ", "'s own or recorded home address. Press Retry once the proxy is fixed.").into(),
                _ => this_computer!("Blocked until a check can confirm ", "'s address is hidden.").into(),
            },
            theme::Palette::DANGER,
        ),
    }
}
