//! BeastQuest Headless Mode — Tabbed multi-account Ruffle `NullRenderer` (0% GPU, 2 FPS)
//! with dashboard navigation (Main, Inventory, Quests), item-list logs, and next-packet filtering.

#![windows_subsystem = "windows"]

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod null_engine;

use crate::null_engine::HeadlessEngine;
use eframe::egui;
use egui::{Color32, ComboBox, RichText, ScrollArea, TextEdit};
use grimlite_bot::Bot;
use grimlite_bot::capture::InterceptedPacket;
use grimlite_bot::host::FlashArg;
use grimlite_bot::state::{PlayerSnapshot, SimpleItem};
use grimlite_egui::bot_managers::BotManagerWindow;
use grimlite_egui::maid::MaidWindow;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

const SERVERS: &[&str] = &[
    "Twilly",
    "Twig",
    "Artix",
    "Sepulchure",
    "Gravelyn",
    "Safiria",
    "Sir Ver",
    "Swordhaven (EU)",
    "Galanoth",
    "Alteon",
    "Yorumi",
    "Yokai (SEA)",
    "Espada",
];

const PACKET_LOG_CAPACITY: usize = 500;
#[cfg(not(target_os = "macos"))]
const APP_ICON_RGBA: &[u8] = include_bytes!("../../app/assets/grimlite-icon-64.rgba");

fn append_crash_log(entry: &str) {
    let log_path = grimlite_bot::options::app_data_dir().join("headless-crash.log");
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        use std::io::Write;
        let _ = f.write_all(entry.as_bytes());
    }
}

fn install_crash_logger() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let bt = std::backtrace::Backtrace::force_capture();
        let entry = format!(
            "=== BeastQuest Headless Panic ===\nThread: {thread}\nLocation: {loc}\nMessage: {msg}\nBacktrace:\n{bt}\n\n"
        );
        append_crash_log(&entry);
        prev(info);
    }));
}

#[cfg(target_os = "windows")]
fn dx12_device_available() -> bool {
    use eframe::egui_wgpu::wgpu;

    let Ok(rt) = tokio::runtime::Builder::new_current_thread().build() else {
        return false;
    };
    rt.block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = instance.enumerate_adapters(wgpu::Backends::DX12).await;
        for adapter in adapters {
            if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
                continue;
            }
            let desc = wgpu::DeviceDescriptor {
                label: Some("grimlite headless dx12 probe"),
                required_limits: wgpu::Limits {
                    max_texture_dimension_2d: 8192,
                    ..wgpu::Limits::default()
                },
                ..Default::default()
            };
            if adapter.request_device(&desc).await.is_ok() {
                return true;
            }
        }
        false
    })
}

fn configure_native_options(native_options: &mut eframe::NativeOptions) {
    if let Ok(pref) = std::env::var("GRIMLITE_RENDERER") {
        if pref.eq_ignore_ascii_case("glow") {
            native_options.renderer = eframe::Renderer::Glow;
            return;
        }
        if pref.eq_ignore_ascii_case("wgpu") {
            native_options.renderer = eframe::Renderer::Wgpu;
            return;
        }
    }

    #[cfg(target_os = "windows")]
    {
        use eframe::egui_wgpu::{WgpuSetup, wgpu};

        // Respect explicit WGPU_BACKEND overrides, otherwise avoid Vulkan on Windows
        // (Intel/Adreno Vulkan drivers frequently crash or hang at startup) and fall back
        // to OpenGL (Glow) when no usable hardware DX12 device is available.
        if std::env::var_os("WGPU_BACKEND").is_none() {
            if dx12_device_available() {
                native_options.renderer = eframe::Renderer::Wgpu;
                if let WgpuSetup::CreateNew(ref mut create_new) =
                    native_options.wgpu_options.wgpu_setup
                {
                    create_new.instance_descriptor.backends = wgpu::Backends::DX12;
                    create_new.power_preference = wgpu::PowerPreference::LowPower;
                }
            } else {
                native_options.renderer = eframe::Renderer::Glow;
            }
        }
    }
}

fn main() -> eframe::Result {
    install_crash_logger();
    // On macOS, passing `None` makes `eframe` fall back to the built-in egui logo, while passing
    // a 64x64 bitmap overwrites the crisp `.app` bundle `BeastQuest.icns` Dock icon. Passing
    // `IconData::default()` is `eframe`'s sentinel to skip `setApplicationIconImage:` and keep the
    // native `.icns` bundle icon (matching `grimlite-ri`). Windows/Linux use the 64x64 RGBA icon.
    #[cfg(target_os = "macos")]
    let icon = egui::IconData::default();
    #[cfg(not(target_os = "macos"))]
    let icon = egui::IconData {
        rgba: APP_ICON_RGBA.to_vec(),
        width: 64,
        height: 64,
    };
    let mut native_options = eframe::NativeOptions {
        centered: cfg!(windows),
        viewport: egui::ViewportBuilder::default()
            .with_title("BeastQuest — Headless")
            .with_app_id("grimlite-headless")
            .with_inner_size([1080.0, 680.0])
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };
    configure_native_options(&mut native_options);

    let res = eframe::run_native(
        "BeastQuest Headless",
        native_options,
        Box::new(|cc| {
            grimlite_egui::theme::apply(&cc.egui_ctx);
            Ok(Box::new(HeadlessApp::new()))
        }),
    );
    if let Err(ref err) = res {
        append_crash_log(&format!(
            "=== BeastQuest Headless Startup Error ===\n{err}\n\n"
        ));
    }
    res
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DashboardMenu {
    Main,
    Inventory,
    Quests,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogTab {
    Debug,
    Packets,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InventoryTab {
    Inventory,
    Temp,
    Bank,
    Drops,
}

impl InventoryTab {
    fn index(self) -> usize {
        match self {
            Self::Inventory => 0,
            Self::Temp => 1,
            Self::Bank => 2,
            Self::Drops => 3,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemTypeFilter {
    All,
    Weapon,
    Class,
    Armor,
    Helm,
    Cape,
    Pet,
    Etc,
    Misc,
    Pots,
}

impl ItemTypeFilter {
    const ALL: &[Self] = &[
        Self::All,
        Self::Weapon,
        Self::Class,
        Self::Armor,
        Self::Helm,
        Self::Cape,
        Self::Pet,
        Self::Etc,
        Self::Misc,
        Self::Pots,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Weapon => "Weapon",
            Self::Class => "Class",
            Self::Armor => "Armor",
            Self::Helm => "Helm",
            Self::Cape => "Cape",
            Self::Pet => "Pet",
            Self::Etc => "Etc",
            Self::Misc => "Misc",
            Self::Pots => "Pots",
        }
    }

    fn classify(category: &str) -> Self {
        let c = category.trim().to_lowercase();
        match c.as_str() {
            "sword" | "axe" | "dagger" | "gun" | "handgun" | "rifle" | "bow" | "mace"
            | "gauntlet" | "polearm" | "staff" | "wand" | "whip" | "weapon" => Self::Weapon,
            "class" => Self::Class,
            "armor" => Self::Armor,
            "helm" => Self::Helm,
            "cape" => Self::Cape,
            "pet" => Self::Pet,
            "necklace" | "amulet" | "ground" | "ground item" | "floor item" => Self::Etc,
            "potion" | "elixir" | "tonic" | "scroll" | "consumable" => Self::Pots,
            _ => {
                if c.contains("ground") || c.contains("amulet") || c.contains("necklace") {
                    Self::Etc
                } else if c.contains("pot") || c.contains("elixir") || c.contains("tonic") {
                    Self::Pots
                } else {
                    Self::Misc
                }
            }
        }
    }

    fn matches(self, category: &str) -> bool {
        self == Self::All || Self::classify(category) == self
    }

    fn is_equippable(category: &str) -> bool {
        matches!(
            Self::classify(category),
            Self::Weapon | Self::Class | Self::Armor | Self::Helm | Self::Cape | Self::Pet
        )
    }
}

struct Session {
    user: String,
    password: String,
    server: String,
    started_at: Instant,
    bot: Arc<Bot>,
    engine: Option<HeadlessEngine>,
    bot_manager: BotManagerWindow,
    show_bot_manager: bool,
    maid: MaidWindow,
    last_active_cmd_idx: Option<usize>,
    last_inv_sync: Instant,
    inv_searches: [String; 4],
    // Next-packet filtered log (already-written packets are never retroactively filtered)
    last_pkt_ver: u64,
    last_pkt_seq: u64,
    packet_log: VecDeque<InterceptedPacket>,
}

impl Session {
    fn new(user: String, password: String, server: String) -> Self {
        let bot = Bot::new();
        bot.capture.set_logging_server(false);
        bot.capture.set_logging_client(false);
        let bot_manager = BotManagerWindow::new(
            bot.clone(),
            Some(Box::new(|| {
                rfd::FileDialog::new()
                    .add_filter("Grimoire Bot", &["gbot", "json"])
                    .pick_file()
            })),
            Some(Box::new(|| {
                rfd::FileDialog::new()
                    .add_filter("Grimoire Bot", &["gbot"])
                    .set_file_name("bot.gbot")
                    .save_file()
            })),
        );
        let maid = MaidWindow::new(
            bot.clone(),
            Some(Box::new(|| {
                rfd::FileDialog::new()
                    .add_filter("Maid Config", &["json"])
                    .pick_file()
            })),
            Some(Box::new(|| {
                rfd::FileDialog::new()
                    .add_filter("Maid Config", &["json"])
                    .set_file_name("maid.json")
                    .save_file()
            })),
        );
        let engine = Some(HeadlessEngine::spawn(
            bot.clone(),
            user.clone(),
            password.clone(),
            server.clone(),
        ));
        Self {
            user,
            password,
            server,
            started_at: Instant::now(),
            bot,
            engine,
            bot_manager,
            show_bot_manager: false,
            maid,
            last_active_cmd_idx: None,
            last_inv_sync: Instant::now() - std::time::Duration::from_secs(10),
            inv_searches: Default::default(),
            last_pkt_ver: 0,
            last_pkt_seq: 0,
            packet_log: VecDeque::with_capacity(256),
        }
    }

    fn is_running(&self) -> bool {
        self.engine.as_ref().is_some_and(HeadlessEngine::is_running)
    }

    fn inv_search(&self, tab: InventoryTab) -> &str {
        &self.inv_searches[tab.index()]
    }

    fn inv_search_mut(&mut self, tab: InventoryTab) -> &mut String {
        &mut self.inv_searches[tab.index()]
    }

    fn stop(&mut self) {
        self.bot.stop_bot();
        self.bot.maid.stop(&self.bot);
        if let Some(eng) = self.engine.take() {
            eng.stop();
        }
        self.bot.state.reset_session();
    }

    fn reconnect(&mut self) {
        self.stop();
        self.started_at = Instant::now();
        self.bot.logs.push_debug(format!(
            "[Headless] Reconnecting {} to {}...",
            self.user, self.server
        ));
        self.engine = Some(HeadlessEngine::spawn(
            self.bot.clone(),
            self.user.clone(),
            self.password.clone(),
            self.server.clone(),
        ));
    }

    /// Appends only newly arrived packets that match the current next-packet filters.
    /// Packets already written to `packet_log` are kept untouched.
    fn poll_next_packets(&mut self, allow_server: bool, allow_client: bool, filter_text: &str) {
        self.bot.capture.set_logging_server(allow_server);
        self.bot.capture.set_logging_client(allow_client);
        let ver = self.bot.capture.version();
        if ver == self.last_pkt_ver {
            return;
        }
        self.last_pkt_ver = ver;

        let (first_seq, pkts) = self.bot.capture.snapshot();
        let end_seq = first_seq + pkts.len() as u64;
        if end_seq <= self.last_pkt_seq {
            // Capture buffer was cleared externally; reset sequence cursor
            if end_seq < self.last_pkt_seq {
                self.last_pkt_seq = end_seq;
            }
            return;
        }

        let start_idx = self.last_pkt_seq.saturating_sub(first_seq) as usize;
        let q = filter_text.trim().to_lowercase();
        for pkt in pkts.into_iter().skip(start_idx) {
            let dir_ok = match pkt.outbound {
                Some(false) => allow_server,
                Some(true) => allow_client,
                None => allow_server || allow_client,
            };
            if !dir_ok {
                continue;
            }
            if !q.is_empty() && !pkt.packet.to_lowercase().contains(&q) {
                continue;
            }
            if self.packet_log.len() >= PACKET_LOG_CAPACITY {
                self.packet_log.pop_front();
            }
            self.packet_log.push_back(pkt);
        }
        self.last_pkt_seq = end_seq;
    }
}

/// Auth is considered complete once the game reports logged-in state and
/// player telemetry (username + max HP) has loaded.
fn is_auth_ready(snap: &PlayerSnapshot) -> bool {
    snap.logged_in && !snap.username.is_empty() && snap.max_hp > 0
}

struct HeadlessApp {
    // Multi-account tabs
    sessions: BTreeMap<String, Session>,
    active_session: Option<String>,
    next_id: usize,

    // Auth modal ("New Tab — Launch Headless Account")
    show_new_tab_dialog: bool,
    username: String,
    password: String,
    show_password: bool,
    server: String,
    error_msg: Option<String>,

    // Close-tab confirmation modal
    confirm_close_session: Option<String>,

    // Dashboard navigation
    menu: DashboardMenu,
    log_tab: LogTab,
    inv_tab: InventoryTab,
    item_type_filter: ItemTypeFilter,

    // Single filter text field for Logs (Debug & next-packet Live Packets)
    log_filter: String,
    auto_scroll: bool,
    show_server_packets: bool,
    show_client_packets: bool,

    // Quests filter
    quest_search: String,
    quest_active_only: bool,

    // About
    show_about: bool,

    /// Links held back while a proxy is in use (the browser does not use it), shown with Copy.
    held_links: Vec<String>,
}

impl HeadlessApp {
    fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
            active_session: None,
            next_id: 1,
            show_new_tab_dialog: true,
            username: String::new(),
            password: String::new(),
            show_password: false,
            server: "Twilly".to_string(),
            error_msg: None,
            confirm_close_session: None,
            menu: DashboardMenu::Main,
            log_tab: LogTab::Debug,
            inv_tab: InventoryTab::Inventory,
            item_type_filter: ItemTypeFilter::All,
            log_filter: String::new(),
            auto_scroll: true,
            show_server_packets: false,
            show_client_packets: false,
            quest_search: String::new(),
            quest_active_only: false,
            show_about: false,
            held_links: Vec::new(),
        }
    }

    /// BeastQuest: the proxy gate's state. While the game is blocked, a bar under the title
    /// says why, with Retry. When a check passes after a block, every session connects again.
    fn privacy_bar(&mut self, ui: &mut egui::Ui) {
        use grimlite_bot::privacy::{self, BlockKind, Phase};
        let Some(gate) = privacy::gate_if_started() else {
            return;
        };
        if gate.take_reload_request() {
            for sess in self.sessions.values_mut() {
                sess.reconnect();
            }
        }
        let status = gate.status();
        if status.phase == Phase::Direct {
            return;
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        let blocked = status.phase == Phase::Blocked || (status.phase == Phase::Checking && status.reason.is_some());
        if !blocked {
            return;
        }
        egui::Panel::top("headless_privacy_blocked").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Game blocked to keep this computer's address hidden.")
                        .strong()
                        .color(Color32::from_rgb(239, 83, 80)),
                );
                if let Some(reason) = &status.reason {
                    ui.label(reason);
                }
                if let (Some(BlockKind::Unconfirmed), Some(at)) = (status.kind, status.next_retry_text()) {
                    ui.label(RichText::new(format!("Trying again on its own at {at}.")).weak());
                }
                if status.needs_restart {
                    ui.label(RichText::new("Fix the proxy setting, then restart.").weak());
                } else {
                    let checking = status.phase == Phase::Checking;
                    let label = if checking { "Checking..." } else { "Retry" };
                    if ui.add_enabled(!checking, egui::Button::new(label)).clicked() {
                        gate.request_check();
                    }
                    ui.label(RichText::new("When a check passes, every account connects again.").weak());
                }
            });
        });
    }

    /// BeastQuest: while a proxy is in use, links are not handed to the system browser (which
    /// does not use the proxy); they are held and shown with Copy link instead. Runs last in
    /// the frame, after everything that could ask to open a link.
    fn hold_links(&mut self, ctx: &egui::Context) {
        let mut asked = Vec::new();
        ctx.output_mut(|out| {
            out.commands.retain(|command| match command {
                egui::OutputCommand::OpenUrl(open) => {
                    asked.push(open.url.clone());
                    false
                }
                _ => true,
            })
        });
        if !asked.is_empty() {
            if grimlite_bot::privacy::outside_proxy_allowed() {
                for url in asked {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            } else {
                self.held_links.extend(asked);
            }
        }
        if self.held_links.is_empty() {
            return;
        }
        let mut open = true;
        let mut copied = None;
        egui::Window::new("Link not opened")
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(
                    "A proxy is in use, and your web browser does not use it. Opening these links \
                     in the browser would show the site this computer's address, so they are not \
                     opened. Copy one to open it yourself.",
                );
                for (i, link) in self.held_links.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.monospace(link);
                        if ui.button("Copy link").clicked() {
                            copied = Some(i);
                        }
                    });
                }
            });
        if let Some(i) = copied {
            ctx.copy_text(self.held_links.remove(i));
        }
        if !open {
            self.held_links.clear();
        }
    }

    fn launch_account(&mut self) -> bool {
        self.error_msg = None;
        let user = self.username.trim().to_string();
        if user.is_empty() {
            self.error_msg = Some("Username is required.".to_string());
            return false;
        }
        if self.password.is_empty() {
            self.error_msg = Some("Password is required.".to_string());
            return false;
        }
        let server = if self.server.trim().is_empty() {
            "Twilly".to_string()
        } else {
            self.server.trim().to_string()
        };

        let id = format!("acc-{}", self.next_id);
        self.next_id += 1;
        let sess = Session::new(user, self.password.clone(), server);
        self.sessions.insert(id.clone(), sess);
        self.active_session = Some(id);
        self.password.clear();
        true
    }
}

impl Drop for HeadlessApp {
    fn drop(&mut self) {
        for sess in self.sessions.values_mut() {
            sess.stop();
            sess.bot.plugins.unload_all();
        }
    }
}

impl eframe::App for HeadlessApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(std::time::Duration::from_millis(200));

        // Poll next packets for all sessions using the active next-packet filter settings
        for sess in self.sessions.values_mut() {
            sess.poll_next_packets(
                self.show_server_packets,
                self.show_client_packets,
                &self.log_filter,
            );
        }

        self.privacy_bar(ui);

        // Top bar: + New Tab, account tabs, and active session controls
        egui::Panel::top("headless_top").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                if ui.button("+ New Tab").clicked() {
                    self.error_msg = None;
                    self.show_new_tab_dialog = true;
                }
                if ui.selectable_label(self.show_about, "About").clicked() {
                    self.show_about = !self.show_about;
                }
                ui.separator();

                if self.sessions.is_empty() {
                    ui.label(RichText::new("No accounts launched yet.").weak());
                } else {
                    let mut select_tab: Option<String> = None;
                    let mut close_tab: Option<String> = None;

                    for (id, sess) in &self.sessions {
                        let selected = self.active_session.as_deref() == Some(id.as_str());
                        let fill = if selected {
                            Color32::from_rgb(154, 100, 22)
                        } else {
                            Color32::from_rgb(36, 32, 27)
                        };
                        let stroke = if selected {
                            egui::Stroke::new(1.0, Color32::from_rgb(242, 169, 59))
                        } else {
                            egui::Stroke::new(1.0, Color32::from_rgb(66, 59, 49))
                        };

                        let running = sess.is_running();
                        let snap = sess.bot.player_snapshot();
                        let ready = running && is_auth_ready(&snap);

                        egui::Frame::new()
                            .fill(fill)
                            .stroke(stroke)
                            .corner_radius(4.0)
                            .inner_margin(egui::Margin::symmetric(7, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let (dot_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(8.0, 14.0),
                                        egui::Sense::hover(),
                                    );
                                    let dot_color = if ready {
                                        Color32::from_rgb(34, 197, 94)
                                    } else if running {
                                        Color32::from_rgb(240, 190, 70)
                                    } else {
                                        Color32::from_rgb(107, 114, 128)
                                    };
                                    ui.painter()
                                        .circle_filled(dot_rect.center(), 3.5, dot_color);

                                    let label_text = format!("{} @ {}", sess.user, sess.server);
                                    let label_resp = ui.add(
                                        egui::Label::new(RichText::new(label_text).color(
                                            if selected {
                                                Color32::WHITE
                                            } else {
                                                Color32::from_rgb(209, 213, 219)
                                            },
                                        ))
                                        .sense(egui::Sense::click()),
                                    );
                                    if label_resp.clicked() {
                                        select_tab = Some(id.clone());
                                    }

                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("×")
                                                    .size(13.0)
                                                    .color(Color32::from_rgb(209, 213, 219)),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text("Close tab")
                                        .clicked()
                                    {
                                        close_tab = Some(id.clone());
                                    }
                                });
                            });
                    }

                    if let Some(id) = select_tab {
                        self.active_session = Some(id);
                    }
                    if let Some(id) = close_tab {
                        self.confirm_close_session = Some(id);
                    }
                }

                // Right-side controls for active session
                if let Some(active_id) = self.active_session.clone()
                    && let Some(sess) = self.sessions.get_mut(&active_id)
                {
                    let running = sess.is_running();
                    let snap = sess.bot.player_snapshot();
                    let ready = running && is_auth_ready(&snap);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if running {
                            if grimlite_egui::theme::danger_button(
                                ui,
                                "Stop Account",
                                true,
                                [94.0, 22.0],
                            )
                            .on_hover_text("Disconnect and stop the headless engine for this tab")
                            .clicked()
                            {
                                sess.stop();
                            }
                        } else if grimlite_egui::theme::toggle_button(
                            ui,
                            true,
                            true,
                            "↻ Reconnect",
                            "↻ Reconnect",
                            Some([94.0, 22.0]),
                        )
                        .on_hover_text("Reconnect this headless account")
                        .clicked()
                        {
                            sess.reconnect();
                        }

                        if ready {
                            ui.separator();
                            ui.scope(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if ui
                                    .selectable_label(sess.maid.open, "Maid")
                                    .on_hover_text("Open Maid window")
                                    .clicked()
                                {
                                    sess.maid.open = !sess.maid.open;
                                }
                                let mut maid_on = sess.bot.maid.is_running();
                                if ui
                                    .checkbox(&mut maid_on, "")
                                    .on_hover_text("Start / Stop Maid")
                                    .changed()
                                {
                                    sess.bot.maid.toggle(sess.bot.clone());
                                }
                            });
                            ui.separator();
                            if ui
                                .selectable_label(sess.show_bot_manager, "Bot Editor")
                                .clicked()
                            {
                                sess.show_bot_manager = !sess.show_bot_manager;
                            }
                        }
                    });
                }
            });
        });

        // Dashboard body for active session
        let active_id = self.active_session.clone();
        if let Some(id) = active_id
            && let Some(sess) = self.sessions.get_mut(&id)
        {
            let running = sess.is_running();
            let snap = sess.bot.player_snapshot();
            let ready = running && is_auth_ready(&snap);

            // Dashboard navigation rail (Main, Inventory, Quests)
            egui::Panel::left("dashboard_nav")
                .default_size(132.0)
                .resizable(false)
                .show(ui, |ui| {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("DASHBOARD")
                            .size(11.0)
                            .strong()
                            .color(Color32::from_rgb(130, 140, 160)),
                    );
                    ui.add_space(6.0);

                    nav_button(ui, &mut self.menu, DashboardMenu::Main, "Main");
                    ui.add_space(3.0);
                    nav_button(ui, &mut self.menu, DashboardMenu::Inventory, "Inventory");
                    ui.add_space(3.0);
                    nav_button(ui, &mut self.menu, DashboardMenu::Quests, "Quests");
                });

            if ready
                && matches!(self.menu, DashboardMenu::Inventory | DashboardMenu::Quests)
                && sess.last_inv_sync.elapsed() >= std::time::Duration::from_millis(2500)
            {
                sess.last_inv_sync = Instant::now();
                sess.bot.refresh_inventory_from_flash();
            }

            match self.menu {
                DashboardMenu::Main => {
                    // Left column inside Main: Player Telemetry + Bot Controls (gated by auth)
                    egui::Panel::left("main_telemetry_panel")
                        .default_size(285.0)
                        .show(ui, |ui| {
                            render_telemetry_card(ui, &id, sess, &snap, running, ready);

                            if ready {
                                ui.add_space(6.0);

                                // 1. Bot Controls card
                                grimlite_egui::theme::card(ui, "Bot Controls", |ui| {
                                    let bot_running = sess.bot.runner.is_running();
                                    let cmd_count = sess.bot.runner.command_count();
                                    let has_cmds = cmd_count > 0;
                                    let loaded = sess.bot.runner.loaded_name();

                                    ui.horizontal(|ui| {
                                        let script_label = if loaded.is_empty() {
                                            "No .gbot loaded".to_string()
                                        } else {
                                            format!("{loaded} ({cmd_count} cmds)")
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(script_label).small().color(
                                                    if loaded.is_empty() {
                                                        grimlite_egui::theme::Palette::TEXT_MUTED
                                                    } else {
                                                        grimlite_egui::theme::Palette::TEXT_PRIMARY
                                                    },
                                                ),
                                            )
                                            .truncate(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let (badge, col) = if bot_running {
                                                    (
                                                        format!(
                                                            "Step #{}",
                                                            sess.bot.runner.current_index()
                                                        ),
                                                        grimlite_egui::theme::Palette::SUCCESS,
                                                    )
                                                } else {
                                                    (
                                                        "IDLE".to_string(),
                                                        grimlite_egui::theme::Palette::TEXT_MUTED,
                                                    )
                                                };
                                                ui.label(
                                                    RichText::new(badge)
                                                        .small()
                                                        .strong()
                                                        .color(col),
                                                );
                                            },
                                        );
                                    });

                                    ui.add_space(4.0);
                                    let half = ((ui.available_width() - 6.0) * 0.5).max(80.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        if grimlite_egui::theme::toggle_button(
                                            ui,
                                            bot_running,
                                            bot_running || has_cmds,
                                            "▶ Start Bot",
                                            "⏹ Stop Bot",
                                            Some([half, 24.0]),
                                        )
                                        .clicked()
                                        {
                                            if bot_running {
                                                sess.bot.stop_bot();
                                            } else {
                                                sess.bot.start_bot();
                                            }
                                        }

                                        if ui
                                            .add_sized(
                                                [half, 24.0],
                                                egui::Button::new("Load .gbot…"),
                                            )
                                            .clicked()
                                            && let Some(path) = rfd::FileDialog::new()
                                                .add_filter("Grimoire Bot", &["gbot", "json"])
                                                .pick_file()
                                            && let Err(e) = sess.bot.load_gbot_file(&path)
                                        {
                                            sess.bot
                                                .logs
                                                .push_debug(format!("[Bot] Load error: {e}"));
                                        }
                                    });

                                    ui.add_space(3.0);
                                    let full_w = ui.available_width().max(120.0);
                                    let editor_clicked = if sess.show_bot_manager {
                                        grimlite_egui::theme::primary_button(
                                            ui,
                                            "Bot Editor (Open)",
                                            [full_w, 22.0],
                                        )
                                        .clicked()
                                    } else {
                                        ui.add_sized(
                                            [full_w, 22.0],
                                            egui::Button::new("Open Bot Editor"),
                                        )
                                        .clicked()
                                    };
                                    if editor_clicked {
                                        sess.show_bot_manager = !sess.show_bot_manager;
                                    }
                                });

                                ui.add_space(6.0);

                                // 2. Maid Controls card
                                grimlite_egui::theme::card(ui, "Maid Controls", |ui| {
                                    let maid_running = sess.bot.maid.is_running();
                                    let maid_cfg = sess.bot.maid.config();
                                    let target = maid_cfg.target.trim();

                                    ui.horizontal(|ui| {
                                        let target_label = if target.is_empty() {
                                            "No follow target".to_string()
                                        } else {
                                            format!("Follow: {target}")
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(target_label).small().color(
                                                    if target.is_empty() {
                                                        grimlite_egui::theme::Palette::TEXT_MUTED
                                                    } else {
                                                        grimlite_egui::theme::Palette::TEXT_PRIMARY
                                                    },
                                                ),
                                            )
                                            .truncate(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let (badge, col) = if maid_running {
                                                    (
                                                        "RUNNING",
                                                        grimlite_egui::theme::Palette::SUCCESS,
                                                    )
                                                } else {
                                                    (
                                                        "IDLE",
                                                        grimlite_egui::theme::Palette::TEXT_MUTED,
                                                    )
                                                };
                                                ui.label(
                                                    RichText::new(badge)
                                                        .small()
                                                        .strong()
                                                        .color(col),
                                                );
                                            },
                                        );
                                    });

                                    ui.add_space(4.0);
                                    let half = ((ui.available_width() - 6.0) * 0.5).max(80.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        if grimlite_egui::theme::toggle_button(
                                            ui,
                                            maid_running,
                                            true,
                                            "▶ Start Maid",
                                            "⏹ Stop Maid",
                                            Some([half, 24.0]),
                                        )
                                        .clicked()
                                        {
                                            sess.bot.maid.toggle(sess.bot.clone());
                                        }

                                        let maid_clicked = if sess.maid.open {
                                            grimlite_egui::theme::primary_button(
                                                ui,
                                                "Maid (Open)",
                                                [half, 24.0],
                                            )
                                            .clicked()
                                        } else {
                                            ui.add_sized(
                                                [half, 24.0],
                                                egui::Button::new("Open Maid"),
                                            )
                                            .clicked()
                                        };
                                        if maid_clicked {
                                            sess.maid.open = !sess.maid.open;
                                        }
                                    });
                                });
                            } else if running {
                                ui.add_space(6.0);
                                grimlite_egui::theme::card(ui, "Status", |ui| {
                                    ui.label(
                                        RichText::new(
                                            "Waiting for login & player telemetry to load...",
                                        )
                                        .small()
                                        .weak()
                                        .italics(),
                                    );
                                });
                            } else {
                                ui.add_space(6.0);
                                grimlite_egui::theme::card(ui, "Disconnected", |ui| {
                                    ui.label(
                                        RichText::new(
                                            "Account is stopped. Choose server and reconnect:",
                                        )
                                        .small()
                                        .weak(),
                                    );
                                    ui.add_space(4.0);
                                    let full_w = ui.available_width().max(120.0);
                                    let selected_server = sess.server.clone();
                                    grimlite_egui::theme::dropdown(
                                        ui,
                                        format!("reconnect_server_{id}"),
                                        selected_server,
                                        full_w,
                                        |ui| {
                                            for &srv in SERVERS {
                                                ui.selectable_value(
                                                    &mut sess.server,
                                                    srv.to_string(),
                                                    srv,
                                                );
                                            }
                                        },
                                    );
                                    ui.add_space(4.0);
                                    if grimlite_egui::theme::toggle_button(
                                        ui,
                                        true,
                                        true,
                                        "↻ Reconnect Account",
                                        "↻ Reconnect Account",
                                        Some([full_w, 26.0]),
                                    )
                                    .clicked()
                                    {
                                        sess.reconnect();
                                    }
                                });
                            }
                        });

                    // Center inside Main: Resizable Commands Panel (top) + Logs Panel (bottom)
                    egui::CentralPanel::default().show(ui, |ui| {
                        let cfg = sess.bot.runner.config();
                        let bot_running = sess.bot.runner.is_running();
                        let active_idx = sess.bot.runner.current_index();

                        egui::Panel::top(format!("main_commands_panel_{id}"))
                            .resizable(true)
                            .default_size(195.0)
                            .min_size(64.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("Commands ({})", cfg.commands.len()))
                                            .strong(),
                                    );
                                    if bot_running {
                                        ui.label(
                                            RichText::new(format!("[Running step #{active_idx}]"))
                                                .small()
                                                .color(Color32::from_rgb(120, 225, 150)),
                                        );
                                    }
                                });
                                ui.add_space(2.0);

                                if cfg.commands.is_empty() {
                                    let hint = if ready {
                                        "No .gbot loaded. Click 'Load .gbot...' in Bot Controls."
                                    } else {
                                        "Waiting for authentication to finish before loading a bot."
                                    };
                                    ui.label(RichText::new(hint).weak());
                                } else {
                                    let should_scroll_to_active =
                                        bot_running && sess.last_active_cmd_idx != Some(active_idx);
                                    if !bot_running {
                                        sess.last_active_cmd_idx = None;
                                    }

                                    ScrollArea::vertical()
                                        .id_salt(format!("cmd_list_{id}"))
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            for (i, cmd) in cfg.commands.iter().enumerate() {
                                                let is_cur = bot_running && i == active_idx;
                                                let bg = if is_cur {
                                                    Color32::from_rgb(20, 62, 42)
                                                } else if i % 2 == 1 {
                                                    Color32::from_rgba_unmultiplied(
                                                        255, 255, 255, 6,
                                                    )
                                                } else {
                                                    Color32::TRANSPARENT
                                                };
                                                let row_resp = egui::Frame::new()
                                                    .fill(bg)
                                                    .corner_radius(3.0)
                                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                                    .show(ui, |ui| {
                                                        ui.set_min_width(ui.available_width());
                                                        let prefix =
                                                            if is_cur { "> " } else { "  " };
                                                        let text =
                                                            format!("{prefix}[{i:02}] {cmd}");
                                                        let rt = if is_cur {
                                                            RichText::new(text)
                                                                .monospace()
                                                                .strong()
                                                                .color(Color32::from_rgb(
                                                                    120, 225, 150,
                                                                ))
                                                        } else {
                                                            RichText::new(text).monospace()
                                                        };
                                                        ui.label(rt);
                                                    })
                                                    .response;
                                                if is_cur && should_scroll_to_active {
                                                    row_resp
                                                        .scroll_to_me(Some(egui::Align::Center));
                                                    sess.last_active_cmd_idx = Some(active_idx);
                                                }
                                            }
                                        });
                                }
                            });

                        egui::CentralPanel::default().show(ui, |ui| {
                            // Logs section (single filter text field + item list)
                            ui.horizontal_wrapped(|ui| {
                                ui.selectable_value(&mut self.log_tab, LogTab::Debug, "Debug Logs");
                                ui.selectable_value(
                                    &mut self.log_tab,
                                    LogTab::Packets,
                                    format!("Live Packets ({})", sess.packet_log.len()),
                                );
                                ui.separator();

                                if ui.button("Clear").clicked() {
                                    match self.log_tab {
                                        LogTab::Debug => sess.bot.logs.clear_debug(),
                                        LogTab::Packets => sess.packet_log.clear(),
                                    }
                                }
                                if self.log_tab == LogTab::Packets {
                                    ui.checkbox(&mut self.show_server_packets, "Server");
                                    ui.checkbox(&mut self.show_client_packets, "Client");
                                }
                                ui.checkbox(&mut self.auto_scroll, "Auto-scroll");
                                ui.add(
                                    TextEdit::singleline(&mut self.log_filter)
                                        .hint_text(if self.log_tab == LogTab::Packets {
                                            "Next-packet filter..."
                                        } else {
                                            "Filter logs..."
                                        })
                                        .desired_width(180.0),
                                );
                            });
                            ui.separator();

                            match self.log_tab {
                                LogTab::Debug => {
                                    let q = self.log_filter.trim().to_lowercase();
                                    let lines: Vec<String> = sess
                                        .bot
                                        .logs
                                        .debug_lines()
                                        .into_iter()
                                        .filter(|l| q.is_empty() || l.to_lowercase().contains(&q))
                                        .collect();
                                    ScrollArea::vertical()
                                        .id_salt(format!("debug_logs_{id}"))
                                        .auto_shrink([false, false])
                                        .stick_to_bottom(self.auto_scroll)
                                        .show(ui, |ui| {
                                            if lines.is_empty() {
                                                ui.label(RichText::new("No logs yet.").weak());
                                            } else {
                                                for (idx, line) in lines.iter().enumerate() {
                                                    render_debug_list_item(ui, idx, line);
                                                }
                                            }
                                        });
                                }
                                LogTab::Packets => {
                                    // Already-written packets are displayed as-is (filters only apply to next packets)
                                    ScrollArea::vertical()
                                        .id_salt(format!("packets_{id}"))
                                        .auto_shrink([false, false])
                                        .stick_to_bottom(self.auto_scroll)
                                        .show(ui, |ui| {
                                            if sess.packet_log.is_empty() {
                                                ui.label(
                                                    RichText::new("No packets captured yet.")
                                                        .weak(),
                                                );
                                            } else {
                                                for (idx, pkt) in sess.packet_log.iter().enumerate()
                                                {
                                                    render_packet_list_item(ui, idx, pkt);
                                                }
                                            }
                                        });
                                }
                            }
                        });
                    });
                }

                DashboardMenu::Inventory => {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let inv_items = sess.bot.state.inventory_list();
                        let temp_items = sess.bot.state.temp_inventory_list();
                        let bank_items = sess.bot.state.bank_list();
                        let drops = sess.bot.state.drop_list();

                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(
                                &mut self.inv_tab,
                                InventoryTab::Inventory,
                                format!("Inventory ({})", inv_items.len()),
                            );
                            ui.selectable_value(
                                &mut self.inv_tab,
                                InventoryTab::Temp,
                                format!("Temp Inventory ({})", temp_items.len()),
                            );
                            ui.selectable_value(
                                &mut self.inv_tab,
                                InventoryTab::Bank,
                                format!("Bank ({})", bank_items.len()),
                            );
                            ui.selectable_value(
                                &mut self.inv_tab,
                                InventoryTab::Drops,
                                format!("Drops ({})", drops.len()),
                            );
                            ui.separator();
                            let inv_tab_idx = self.inv_tab.index();
                            ui.add(
                                TextEdit::singleline(sess.inv_search_mut(self.inv_tab))
                                    .id(egui::Id::new(("inv_search", &id, inv_tab_idx)))
                                    .hint_text("Search items...")
                                    .desired_width(180.0),
                            );
                            if self.inv_tab == InventoryTab::Bank && ready {
                                if ui.button("Load Bank").clicked() {
                                    let room_id = sess.bot.state.room_id();
                                    let _ = sess
                                        .bot
                                        .capture
                                        .send_to_server(&format!("%xt%zm%loadBank%{room_id}%All%"));
                                }
                            } else if self.inv_tab == InventoryTab::Drops {
                                let room_id = sess.bot.state.room_id();
                                if ui
                                    .add_enabled(
                                        !drops.is_empty(),
                                        egui::Button::new("Pickup All"),
                                    )
                                    .clicked()
                                {
                                    for d in &drops {
                                        let _ = sess.bot.capture.send_to_server(&format!(
                                            "%xt%zm%getDrop%{room_id}%{}%",
                                            d.id
                                        ));
                                    }
                                }
                            }
                        });

                        if self.inv_tab == InventoryTab::Drops {
                            // Item type grouping sub-tabs on Drops
                            ui.add_space(2.0);
                            ui.horizontal_wrapped(|ui| {
                                for &group in ItemTypeFilter::ALL {
                                    let count = if group == ItemTypeFilter::All {
                                        drops.len()
                                    } else {
                                        drops
                                            .iter()
                                            .filter(|d| group.matches(&d.category))
                                            .count()
                                    };
                                    ui.selectable_value(
                                        &mut self.item_type_filter,
                                        group,
                                        format!("{} ({count})", group.label()),
                                    );
                                }
                            });
                            ui.separator();

                            let room_id = sess.bot.state.room_id();
                            let q = sess.inv_search(self.inv_tab).trim().to_lowercase();
                            let filtered_drops: Vec<_> = drops
                                .iter()
                                .filter(|d| {
                                    self.item_type_filter.matches(&d.category)
                                        && (q.is_empty()
                                            || d.name.to_lowercase().contains(&q)
                                            || d.category.to_lowercase().contains(&q))
                                })
                                .collect();
                            ScrollArea::vertical()
                                .id_salt(format!(
                                    "drops_list_{id}_{}",
                                    self.item_type_filter as u8
                                ))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    if filtered_drops.is_empty() {
                                        ui.label(RichText::new("No drops available.").weak());
                                    } else {
                                        for (idx, d) in filtered_drops.iter().enumerate() {
                                            egui::Frame::new()
                                                .fill(row_bg(idx))
                                                .corner_radius(3.0)
                                                .inner_margin(egui::Margin::symmetric(8, 4))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new(&d.name).strong());
                                                        if d.qty > 1 {
                                                            ui.label(
                                                                RichText::new(format!("x{}", d.qty))
                                                                    .monospace()
                                                                    .color(Color32::from_rgb(
                                                                        120, 210, 255,
                                                                    )),
                                                            );
                                                        }
                                                        if d.is_ac {
                                                            ui.label(
                                                                RichText::new("AC")
                                                                    .small()
                                                                    .strong()
                                                                    .color(Color32::from_rgb(
                                                                        255, 210, 90,
                                                                    )),
                                                            );
                                                        }
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                if ui.button("Pickup").clicked() {
                                                                    let _ = sess
                                                                        .bot
                                                                        .capture
                                                                        .send_to_server(&format!(
                                                                            "%xt%zm%getDrop%{room_id}%{}%",
                                                                            d.id
                                                                        ));
                                                                }
                                                                if !d.category.is_empty() {
                                                                    ui.label(
                                                                        RichText::new(&d.category)
                                                                            .small()
                                                                            .weak(),
                                                                    );
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                        }
                                    }
                                });
                        } else {
                            let items: &[SimpleItem] = match self.inv_tab {
                                InventoryTab::Inventory => &inv_items,
                                InventoryTab::Temp => &temp_items,
                                InventoryTab::Bank => &bank_items,
                                InventoryTab::Drops => &[],
                            };

                            // Show item type grouping sub-tabs for Inventory & Bank (not Temp Inventory)
                            let use_type_filter = self.inv_tab != InventoryTab::Temp;
                            if use_type_filter {
                                ui.add_space(2.0);
                                ui.horizontal_wrapped(|ui| {
                                    for &group in ItemTypeFilter::ALL {
                                        let count = if group == ItemTypeFilter::All {
                                            items.len()
                                        } else {
                                            items
                                                .iter()
                                                .filter(|it| group.matches(&it.category))
                                                .count()
                                        };
                                        ui.selectable_value(
                                            &mut self.item_type_filter,
                                            group,
                                            format!("{} ({count})", group.label()),
                                        );
                                    }
                                });
                            }
                            ui.separator();

                            let q = sess.inv_search(self.inv_tab).trim().to_lowercase();
                            let mut filtered: Vec<&SimpleItem> = items
                                .iter()
                                .filter(|it| {
                                    (!use_type_filter || self.item_type_filter.matches(&it.category))
                                        && (q.is_empty()
                                            || it.name.to_lowercase().contains(&q)
                                            || it.category.to_lowercase().contains(&q))
                                })
                                .collect();
                            // Sort equipped items to the very top, then alphabetically
                            filtered.sort_by(|a, b| {
                                b.equipped
                                    .cmp(&a.equipped)
                                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                            });

                            ScrollArea::vertical()
                                .id_salt(format!(
                                    "inv_list_{id}_{}_{}",
                                    self.inv_tab as u8,
                                    if use_type_filter {
                                        self.item_type_filter as u8
                                    } else {
                                        255
                                    }
                                ))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    if filtered.is_empty() {
                                        let empty_msg = match self.inv_tab {
                                            InventoryTab::Bank if bank_items.is_empty() => {
                                                "Bank not loaded yet. Click 'Load Bank' to fetch bank items."
                                            }
                                            _ => "No items found.",
                                        };
                                        ui.label(RichText::new(empty_msg).weak());
                                    } else {
                                        for (idx, it) in filtered.iter().enumerate() {
                                            let bg = if it.equipped {
                                                Color32::from_rgb(18, 52, 38)
                                            } else {
                                                row_bg(idx)
                                            };
                                            egui::Frame::new()
                                                .fill(bg)
                                                .corner_radius(3.0)
                                                .inner_margin(egui::Margin::symmetric(8, 4))
                                                .show(ui, |ui| {
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new(&it.name).strong());
                                                        if it.qty > 1 {
                                                            ui.label(
                                                                RichText::new(format!("x{}", it.qty))
                                                                    .monospace()
                                                                    .color(Color32::from_rgb(
                                                                        120, 210, 255,
                                                                    )),
                                                            );
                                                        }
                                                        if it.is_ac {
                                                            ui.label(
                                                                RichText::new("AC")
                                                                    .small()
                                                                    .strong()
                                                                    .color(Color32::from_rgb(
                                                                        255, 210, 90,
                                                                    )),
                                                            );
                                                        }
                                                        if it.equipped {
                                                            ui.label(
                                                                RichText::new("Equipped")
                                                                    .small()
                                                                    .strong()
                                                                    .color(Color32::from_rgb(
                                                                        120, 225, 150,
                                                                    )),
                                                            );
                                                        }
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                if self.inv_tab
                                                                    == InventoryTab::Inventory
                                                                    && ready
                                                                    && !it.equipped
                                                                    && ItemTypeFilter::is_equippable(
                                                                        &it.category,
                                                                    )
                                                                    && ui.button("Equip").clicked()
                                                                {
                                                                    let bot = sess.bot.clone();
                                                                    let item_name = it.name.clone();
                                                                    std::thread::spawn(move || {
                                                                        if let Some(flash) =
                                                                            bot.flash()
                                                                        {
                                                                            let _ = flash.call_bool(
                                                                                "equipItem",
                                                                                &[FlashArg::from(
                                                                                    item_name
                                                                                        .as_str(),
                                                                                )],
                                                                            );
                                                                        }
                                                                    });
                                                                }
                                                                if !it.category.is_empty() {
                                                                    ui.label(
                                                                        RichText::new(&it.category)
                                                                            .small()
                                                                            .weak(),
                                                                    );
                                                                }
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "ID {}",
                                                                        it.id
                                                                    ))
                                                                    .small()
                                                                    .monospace()
                                                                    .weak(),
                                                                );
                                                            },
                                                        );
                                                    });
                                                });
                                        }
                                    }
                                });
                        }
                    });
                }

                DashboardMenu::Quests => {
                    egui::CentralPanel::default().show(ui, |ui| {
                        let quests = sess.bot.state.quest_list();
                        let active_count = quests.iter().filter(|q| q.accepted).count();

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Quests ({active_count} active / {} loaded)",
                                    quests.len()
                                ))
                                .strong(),
                            );
                            ui.separator();
                            ui.checkbox(&mut self.quest_active_only, "Active only");
                            ui.add(
                                TextEdit::singleline(&mut self.quest_search)
                                    .hint_text("Search quests...")
                                    .desired_width(200.0),
                            );
                        });
                        ui.separator();

                        let q_search = self.quest_search.trim().to_lowercase();
                        let filtered: Vec<_> = quests
                            .iter()
                            .filter(|q| {
                                (!self.quest_active_only || q.accepted)
                                    && (q_search.is_empty()
                                        || q.name.to_lowercase().contains(&q_search)
                                        || q.id.to_string().contains(&q_search))
                            })
                            .collect();

                        ScrollArea::vertical()
                            .id_salt(format!("quests_list_{id}"))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if filtered.is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "No quests loaded yet. Quests appear automatically as they are loaded or accepted in-game.",
                                        )
                                        .weak(),
                                    );
                                } else {
                                    for quest in filtered {
                                        let all_done = !quest.reqs.is_empty()
                                            && quest.reqs.iter().all(|r| {
                                                sess.bot
                                                    .state
                                                    .item_qty(r.item_id, &r.name, r.is_temp)
                                                    >= r.required
                                            });
                                        egui::Frame::group(ui.style()).show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "[{}] {}",
                                                        quest.id, quest.name
                                                    ))
                                                    .strong(),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if quest.accepted && all_done {
                                                            ui.label(
                                                                RichText::new("Ready to Turn In")
                                                                    .small()
                                                                    .strong()
                                                                    .color(Color32::from_rgb(
                                                                        120, 225, 150,
                                                                    )),
                                                            );
                                                        } else if quest.accepted {
                                                            ui.label(
                                                                RichText::new("In Progress")
                                                                    .small()
                                                                    .color(Color32::from_rgb(
                                                                        240, 190, 70,
                                                                    )),
                                                            );
                                                        } else {
                                                            ui.label(
                                                                RichText::new("Loaded")
                                                                    .small()
                                                                    .weak(),
                                                            );
                                                        }
                                                    },
                                                );
                                            });

                                            if !quest.reqs.is_empty() {
                                                ui.add_space(4.0);
                                                for req in &quest.reqs {
                                                    let have = sess.bot.state.item_qty(
                                                        req.item_id,
                                                        &req.name,
                                                        req.is_temp,
                                                    );
                                                    let frac = if req.required > 0 {
                                                        (have as f32 / req.required as f32)
                                                            .clamp(0.0, 1.0)
                                                    } else {
                                                        1.0
                                                    };
                                                    let bar_color = if have >= req.required {
                                                        Color32::from_rgb(34, 150, 80)
                                                    } else {
                                                        Color32::from_rgb(45, 115, 215)
                                                    };
                                                    grimlite_egui::theme::stat_bar(
                                                        ui,
                                                        &req.name,
                                                        &format!("{have} / {}", req.required),
                                                        frac,
                                                        bar_color,
                                                    );
                                                    ui.add_space(2.0);
                                                }
                                            }
                                        });
                                        ui.add_space(4.0);
                                    }
                                }
                            });
                    });
                }
            }

            if ready && sess.show_bot_manager {
                let mut open = sess.show_bot_manager;
                sess.bot_manager.show(&ctx, &mut open);
                sess.show_bot_manager = open;
            }
            if ready {
                sess.maid.poll_quick_hotkeys(&ctx, &[]);
                sess.maid.show(&ctx);
            }
        } else {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(
                            "No active account tab. Click '+ New Tab' to launch an account.",
                        )
                        .weak(),
                    );
                });
            });
        }

        // Auth Modal Window ("New Tab — Launch Headless Account")
        if self.show_new_tab_dialog {
            let mut open = self.show_new_tab_dialog;
            let mut close_now = false;
            egui::Window::new("New Tab — Launch Headless Account")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .fixed_size([380.0, 0.0])
                .show(&ctx, |ui| {
                    if grimlite_egui::theme::consume_esc_if_focused(ui) {
                        close_now = true;
                    }
                    if let Some(err) = &self.error_msg {
                        ui.colored_label(Color32::from_rgb(248, 113, 113), err);
                        ui.add_space(4.0);
                    }

                    ui.label("Username");
                    ui.add(
                        TextEdit::singleline(&mut self.username)
                            .hint_text("AQW account username")
                            .desired_width(ui.available_width()),
                    );
                    ui.add_space(6.0);

                    ui.label("Password");
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.password)
                                .password(!self.show_password)
                                .hint_text("Account password")
                                .desired_width(ui.available_width() - 56.0),
                        );
                        if ui
                            .button(if self.show_password { "Hide" } else { "Show" })
                            .clicked()
                        {
                            self.show_password = !self.show_password;
                        }
                    });
                    ui.add_space(6.0);

                    ui.label("Server");
                    ComboBox::from_id_salt("headless_server_select")
                        .selected_text(&self.server)
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for &srv in SERVERS {
                                ui.selectable_value(&mut self.server, srv.to_string(), srv);
                            }
                        });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (ui.button("Launch Account").clicked() || enter_pressed)
                            && self.launch_account()
                        {
                            close_now = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close_now = true;
                        }
                    });
                });
            self.show_new_tab_dialog = open && !close_now;
        }

        // Close Tab Confirmation Modal
        if let Some(target_id) = self.confirm_close_session.clone() {
            if let Some(info) = self
                .sessions
                .get(&target_id)
                .map(|s| (s.user.clone(), s.server.clone(), s.is_running()))
            {
                let (user, server, is_running) = info;
                let mut open = true;
                let mut close_dialog = false;
                egui::Window::new("Close Account Tab?")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                    .fixed_size([360.0, 0.0])
                    .show(&ctx, |ui| {
                        if grimlite_egui::theme::consume_esc_if_focused(ui) {
                            close_dialog = true;
                        }
                        ui.label(format!("Close tab for {user} @ {server}?"));
                        if is_running {
                            ui.add_space(4.0);
                            ui.colored_label(
                                Color32::from_rgb(252, 211, 77),
                                "This will stop the running headless engine and disconnect the account.",
                            );
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui
                                .button(
                                    RichText::new("Yes, Close Tab")
                                        .color(Color32::from_rgb(248, 113, 113)),
                                )
                                .clicked()
                            {
                                if let Some(mut sess) = self.sessions.remove(&target_id) {
                                    sess.stop();
                                    sess.bot.plugins.unload_all();
                                }
                                if self.active_session.as_deref() == Some(target_id.as_str()) {
                                    self.active_session = self.sessions.keys().next().cloned();
                                }
                                close_dialog = true;
                            }
                            if ui.button("Cancel").clicked() {
                                close_dialog = true;
                            }
                        });
                    });
                if !open || close_dialog {
                    self.confirm_close_session = None;
                }
            } else {
                self.confirm_close_session = None;
            }
        }

        if self.show_about {
            let mut open = self.show_about;
            grimlite_egui::show_detached_window_sized(
                &ctx,
                "headless_about",
                "About BeastQuest Headless",
                [380.0, 260.0],
                Some([320.0, 200.0]),
                &mut open,
                |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("BeastQuest Headless")
                                .size(18.0)
                                .strong()
                                .color(grimlite_egui::theme::Palette::ACCENT_BRAND),
                        );
                        ui.label(
                            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .small()
                                .weak(),
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(
                        "Multi-account headless Ruffle bot runner (0% GPU, 2 FPS) for AdventureQuest Worlds.",
                    );
                    ui.add_space(6.0);
                    ui.hyperlink_to(
                        "github.com/Froztt13/Grimlite-Ri",
                        "https://github.com/Froztt13/Grimlite-Ri",
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(grimlite_bot::updater::NO_UPDATE_CHECK)
                            .small()
                            .weak(),
                    );
                },
            );
            self.show_about = open;
        }

        self.hold_links(&ctx);
    }
}

fn nav_button(ui: &mut egui::Ui, current: &mut DashboardMenu, target: DashboardMenu, label: &str) {
    let selected = *current == target;
    let fill = if selected {
        Color32::from_rgb(154, 100, 22)
    } else {
        Color32::TRANSPARENT
    };
    let text_color = if selected {
        Color32::WHITE
    } else {
        Color32::from_rgb(214, 206, 192)
    };
    let btn = egui::Button::new(RichText::new(label).color(text_color).strong())
        .fill(fill)
        .min_size(egui::vec2(ui.available_width(), 28.0));
    if ui.add(btn).clicked() {
        *current = target;
    }
}

fn row_bg(idx: usize) -> Color32 {
    if idx % 2 == 1 {
        Color32::from_rgba_unmultiplied(255, 255, 255, 7)
    } else {
        Color32::TRANSPARENT
    }
}

fn render_debug_list_item(ui: &mut egui::Ui, idx: usize, line: &str) {
    let font = egui::FontId::monospace(12.0);
    let mut job = egui::text::LayoutJob::default();
    let append = |job: &mut egui::text::LayoutJob, text: &str, color: Color32| {
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color,
                ..Default::default()
            },
        );
    };

    if line.starts_with('[')
        && let Some(end_ts) = line.find(']')
    {
        append(&mut job, &line[..=end_ts], Color32::from_rgb(130, 140, 160));
        let rest = &line[end_ts + 1..];
        let msg_color = if rest.contains("Error") || rest.contains("Failed") {
            Color32::from_rgb(248, 113, 113)
        } else if rest.contains("Warning") {
            Color32::from_rgb(252, 211, 77)
        } else {
            Color32::from_rgb(225, 229, 236)
        };
        append(&mut job, rest, msg_color);
    } else {
        append(&mut job, line, Color32::from_rgb(225, 229, 236));
    }

    egui::Frame::new()
        .fill(row_bg(idx))
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(job);
        });
}

fn render_packet_list_item(ui: &mut egui::Ui, idx: usize, pkt: &InterceptedPacket) {
    let font = egui::FontId::monospace(12.0);
    let mut job = egui::text::LayoutJob::default();
    let append = |job: &mut egui::text::LayoutJob, text: &str, color: Color32| {
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color,
                ..Default::default()
            },
        );
    };

    let dir_color = match pkt.outbound {
        Some(true) => Color32::from_rgb(120, 190, 255),
        Some(false) => Color32::from_rgb(130, 225, 150),
        None => Color32::from_rgb(255, 110, 110),
    };
    append(
        &mut job,
        &format!("[{}] ", pkt.timestamp),
        Color32::from_rgb(130, 140, 160),
    );
    append(&mut job, &format!("[{}] ", pkt.direction()), dir_color);
    append(&mut job, &pkt.packet, Color32::from_rgb(225, 229, 236));

    egui::Frame::new()
        .fill(row_bg(idx))
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(job);
        });
}

fn render_telemetry_card(
    ui: &mut egui::Ui,
    id: &str,
    sess: &Session,
    snap: &PlayerSnapshot,
    running: bool,
    ready: bool,
) {
    grimlite_egui::theme::card(ui, "Player Telemetry", |ui| {
        let mut display_snap = snap.clone();
        if display_snap.username.is_empty() {
            display_snap.username = sess.user.clone();
        }
        grimlite_egui::theme::player_telemetry(ui, &display_snap);

        ui.add_space(6.0);
        egui::Grid::new(format!("telemetry_grid_{id}"))
            .num_columns(2)
            .spacing([12.0, 3.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Status").weak());
                if ready {
                    ui.label(
                        RichText::new("Online (2 FPS)").color(Color32::from_rgb(120, 225, 150)),
                    );
                } else if running {
                    ui.label(
                        RichText::new("Authenticating...").color(Color32::from_rgb(240, 190, 70)),
                    );
                } else {
                    ui.label(RichText::new("Stopped").color(Color32::GRAY));
                }
                ui.end_row();

                ui.label(RichText::new("Server").weak());
                ui.label(RichText::new(&sess.server).monospace());
                ui.end_row();

                ui.label(RichText::new("Uptime").weak());
                let secs = sess.started_at.elapsed().as_secs();
                ui.label(RichText::new(format!("{}m {}s", secs / 60, secs % 60)).monospace());
                ui.end_row();

                ui.label(RichText::new("Map").weak());
                let map_str = if snap.map.is_empty() {
                    "-".to_string()
                } else {
                    format!("{}-{}", snap.map, sess.bot.state.room_number())
                };
                ui.label(RichText::new(map_str).monospace());
                ui.end_row();

                ui.label(RichText::new("Cell / Pad").weak());
                ui.label(RichText::new(format!("{} / {}", snap.cell, snap.pad)).monospace());
                ui.end_row();

                ui.label(RichText::new("Gold").weak());
                ui.label(
                    RichText::new(format!("{}", snap.gold))
                        .monospace()
                        .color(Color32::from_rgb(255, 210, 90)),
                );
                ui.end_row();
            });
    });
}
