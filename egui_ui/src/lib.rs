//! BeastQuest cross-platform egui overlay & detached tool windows.

pub mod about;
pub mod ai_control;
pub mod background_quality;
pub mod perf;
pub mod shell;
pub mod bot_managers;
pub mod command_editor;
pub mod game_options;
pub mod low_resource;
pub mod maid;
pub mod mobile;
pub mod screen_secrets;
pub mod system;
pub mod text_menu;
pub mod theme;
pub mod tools;
pub mod updater;

use grimlite_bot::home_path::HomeDisplay;
use crate::about::AboutWindow;
use crate::bot_managers::{BotManagerWindow, FileDialogFn};
use crate::game_options::GameOptionsWindow;
use crate::low_resource::LowResourceOverlay;
use crate::tools::ToolsWindows;
use crate::tools::scripts::ScriptsRequest;
use egui::{Color32, Context, Panel, RichText, ScrollArea, Ui};
use grimlite_bot::Bot;
use grimlite_bot::host::FlashArg;
use std::sync::Arc;

pub use mobile::MOBILE_RAIL_WIDTH;

/// User-selected Android graphics backend preference (persisted in `graphics.txt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MobileGraphicsApi {
    Auto = 0,
    Vulkan = 1,
    Gl = 2,
    SoftwareCpu = 3,
}

impl MobileGraphicsApi {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Vulkan,
            2 => Self::Gl,
            3 => Self::SoftwareCpu,
            _ => Self::Auto,
        }
    }

    pub fn from_str_tag(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "vulkan" | "vk" => Self::Vulkan,
            "gl" | "gles" | "opengl" => Self::Gl,
            "cpu" | "software" | "vello" => Self::SoftwareCpu,
            _ => Self::Auto,
        }
    }

    pub fn as_str_tag(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vulkan => "vulkan",
            Self::Gl => "gl",
            Self::SoftwareCpu => "cpu",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Vulkan => "Vulkan",
            Self::Gl => "GLES",
            Self::SoftwareCpu => "CPU 2D",
        }
    }
}

/// Flash vector edge-smoothing / tessellation quality preset on Android (`vector_quality.txt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MobileVectorQuality {
    High = 0,
    Medium = 1,
    Low = 2,
}

impl MobileVectorQuality {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Medium,
            2 => Self::Low,
            _ => Self::High,
        }
    }

    pub fn from_str_tag(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "medium" | "med" => Self::Medium,
            "low" => Self::Low,
            _ => Self::High,
        }
    }

    pub fn as_str_tag(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// Offscreen SWF render height preset on Android (persisted in `render_preset.txt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MobileRenderPreset {
    Native = 0,
    Balanced660p = 1,
    Fast540p = 2,
}

impl MobileRenderPreset {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Balanced660p,
            2 => Self::Fast540p,
            _ => Self::Native,
        }
    }

    pub fn from_str_tag(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "balanced" | "660p" => Self::Balanced660p,
            "fast" | "540p" => Self::Fast540p,
            _ => Self::Native,
        }
    }

    pub fn as_str_tag(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Balanced660p => "balanced",
            Self::Fast540p => "fast",
        }
    }

    pub fn max_render_height(self) -> Option<u32> {
        match self {
            Self::Native => None,
            Self::Balanced660p => Some(660),
            Self::Fast540p => Some(540),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MobileQolSettings {
    pub alert_disconnect: bool,
    pub alert_bot_stopped: bool,
    pub alert_whisper: bool,
    pub alert_whitelist_drop: bool,
    pub alert_staff_detected: bool,
}

impl Default for MobileQolSettings {
    fn default() -> Self {
        Self {
            alert_disconnect: true,
            alert_bot_stopped: true,
            alert_whisper: true,
            alert_whitelist_drop: false,
            alert_staff_detected: true,
        }
    }
}

impl MobileQolSettings {
    fn from_json_str(raw: &str) -> Self {
        let mut s = Self::default();
        let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
            return s;
        };
        if let Some(v) = val.get("alert_disconnect").and_then(serde_json::Value::as_bool) {
            s.alert_disconnect = v;
        }
        if let Some(v) = val.get("alert_bot_stopped").and_then(serde_json::Value::as_bool) {
            s.alert_bot_stopped = v;
        }
        if let Some(v) = val.get("alert_whisper").and_then(serde_json::Value::as_bool) {
            s.alert_whisper = v;
        }
        if let Some(v) = val
            .get("alert_whitelist_drop")
            .and_then(serde_json::Value::as_bool)
        {
            s.alert_whitelist_drop = v;
        }
        if let Some(v) = val
            .get("alert_staff_detected")
            .and_then(serde_json::Value::as_bool)
        {
            s.alert_staff_detected = v;
        }
        s
    }

    fn to_json_pretty(self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({
            "alert_disconnect": self.alert_disconnect,
            "alert_bot_stopped": self.alert_bot_stopped,
            "alert_whisper": self.alert_whisper,
            "alert_whitelist_drop": self.alert_whitelist_drop,
            "alert_staff_detected": self.alert_staff_detected,
        }))
        .unwrap_or_default()
    }
}

/// Shared bridge between the Android runtime and `egui_ui` for live performance settings,
/// presented FPS overlay, mobile QoL/alert toggles, and on-demand memory trimming.
pub struct MobilePerfState {
    data_dir: std::path::PathBuf,
    active_backend: std::sync::Mutex<String>,
    startup_graphics_api: MobileGraphicsApi,
    graphics_api: std::sync::atomic::AtomicU8,
    render_preset: std::sync::atomic::AtomicU8,
    vector_quality: std::sync::atomic::AtomicU8,
    frame_interpolation: std::sync::atomic::AtomicBool,
    show_fps: std::sync::atomic::AtomicBool,
    rendered_fps_x10: std::sync::atomic::AtomicU32,
    on_free_memory: Box<dyn Fn() + Send + Sync>,
    on_restart_app: Box<dyn Fn() + Send + Sync>,
    free_status: std::sync::Mutex<String>,
    qol: std::sync::Mutex<MobileQolSettings>,
}

impl MobilePerfState {
    pub fn load(
        data_dir: std::path::PathBuf,
        on_free_memory: Box<dyn Fn() + Send + Sync>,
        on_restart_app: Box<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let graphics_api = std::fs::read_to_string(data_dir.join("graphics.txt"))
            .map(|s| MobileGraphicsApi::from_str_tag(&s))
            .unwrap_or(MobileGraphicsApi::Auto);
        let render_preset = std::fs::read_to_string(data_dir.join("render_preset.txt"))
            .map(|s| MobileRenderPreset::from_str_tag(&s))
            .unwrap_or(MobileRenderPreset::Balanced660p);
        let vector_quality = std::fs::read_to_string(data_dir.join("vector_quality.txt"))
            .map(|s| MobileVectorQuality::from_str_tag(&s))
            .unwrap_or(MobileVectorQuality::High);
        let frame_interpolation = std::fs::read_to_string(data_dir.join("interpolation.txt"))
            .map(|s| !matches!(s.trim().to_ascii_lowercase().as_str(), "off" | "0" | "false"))
            .unwrap_or(true);
        let show_fps = data_dir.join("show_fps.txt").exists();
        let qol = std::fs::read_to_string(data_dir.join("mobile_qol.json"))
            .map(|s| MobileQolSettings::from_json_str(&s))
            .unwrap_or_default();
        Arc::new(Self {
            data_dir,
            active_backend: std::sync::Mutex::new(String::new()),
            startup_graphics_api: graphics_api,
            graphics_api: std::sync::atomic::AtomicU8::new(graphics_api as u8),
            render_preset: std::sync::atomic::AtomicU8::new(render_preset as u8),
            vector_quality: std::sync::atomic::AtomicU8::new(vector_quality as u8),
            frame_interpolation: std::sync::atomic::AtomicBool::new(frame_interpolation),
            show_fps: std::sync::atomic::AtomicBool::new(show_fps),
            rendered_fps_x10: std::sync::atomic::AtomicU32::new(0),
            on_free_memory,
            on_restart_app,
            free_status: std::sync::Mutex::new(String::new()),
            qol: std::sync::Mutex::new(qol),
        })
    }

    pub fn qol_settings(&self) -> MobileQolSettings {
        self.qol
            .lock()
            .map(|g| *g)
            .unwrap_or_default()
    }

    pub fn update_qol_settings(&self, f: impl FnOnce(&mut MobileQolSettings)) {
        let snapshot = if let Ok(mut guard) = self.qol.lock() {
            f(&mut guard);
            *guard
        } else {
            return;
        };
        let json = snapshot.to_json_pretty();
        if !json.is_empty() {
            let _ = std::fs::write(self.data_dir.join("mobile_qol.json"), json);
        }
    }

    pub fn graphics_api(&self) -> MobileGraphicsApi {
        MobileGraphicsApi::from_u8(self.graphics_api.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn set_graphics_api(&self, api: MobileGraphicsApi) {
        self.graphics_api
            .store(api as u8, std::sync::atomic::Ordering::Relaxed);
        let path = self.data_dir.join("graphics.txt");
        if api == MobileGraphicsApi::Auto {
            let _ = std::fs::remove_file(path);
        } else {
            let _ = std::fs::write(path, format!("{}\n", api.as_str_tag()));
        }
    }

    /// Returns `true` when the saved Graphics API differs from the currently active backend and
    /// requires an app restart to take effect.
    pub fn graphics_api_needs_restart(&self) -> bool {
        let saved = self.graphics_api();
        let active = self.active_backend();
        if active.is_empty() {
            return saved != self.startup_graphics_api;
        }
        match saved {
            MobileGraphicsApi::Vulkan => active != "vulkan",
            MobileGraphicsApi::Gl => active != "gl",
            MobileGraphicsApi::SoftwareCpu => !active.starts_with("cpu"),
            MobileGraphicsApi::Auto => saved != self.startup_graphics_api,
        }
    }

    pub fn render_preset(&self) -> MobileRenderPreset {
        MobileRenderPreset::from_u8(
            self.render_preset
                .load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    pub fn set_render_preset(&self, preset: MobileRenderPreset) {
        self.render_preset
            .store(preset as u8, std::sync::atomic::Ordering::Relaxed);
        let _ = std::fs::write(
            self.data_dir.join("render_preset.txt"),
            format!("{}\n", preset.as_str_tag()),
        );
    }

    pub fn vector_quality(&self) -> MobileVectorQuality {
        MobileVectorQuality::from_u8(
            self.vector_quality
                .load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    pub fn set_vector_quality(&self, quality: MobileVectorQuality) {
        self.vector_quality
            .store(quality as u8, std::sync::atomic::Ordering::Relaxed);
        let _ = std::fs::write(
            self.data_dir.join("vector_quality.txt"),
            format!("{}\n", quality.as_str_tag()),
        );
    }

    pub fn frame_interpolation(&self) -> bool {
        self.frame_interpolation
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_frame_interpolation(&self, on: bool) {
        self.frame_interpolation
            .store(on, std::sync::atomic::Ordering::Relaxed);
        let _ = std::fs::write(
            self.data_dir.join("interpolation.txt"),
            if on { "on\n" } else { "off\n" },
        );
    }

    pub fn show_fps(&self) -> bool {
        self.show_fps.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_show_fps(&self, on: bool) {
        self.show_fps
            .store(on, std::sync::atomic::Ordering::Relaxed);
        let path = self.data_dir.join("show_fps.txt");
        if on {
            let _ = std::fs::write(path, "on\n");
        } else {
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn set_active_backend(&self, backend: &str) {
        if let Ok(mut guard) = self.active_backend.lock() {
            guard.clear();
            guard.push_str(backend);
        }
    }

    pub fn active_backend(&self) -> String {
        self.active_backend
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_rendered_fps(&self, fps: f32) {
        let clamped = (fps.max(0.0) * 10.0).round() as u32;
        self.rendered_fps_x10
            .store(clamped, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn rendered_fps(&self) -> f32 {
        self.rendered_fps_x10
            .load(std::sync::atomic::Ordering::Relaxed) as f32
            / 10.0
    }

    pub fn trigger_free_memory(&self) {
        (self.on_free_memory)();
    }

    pub fn trigger_restart_app(&self) {
        (self.on_restart_app)();
    }

    pub fn set_free_status(&self, msg: String) {
        if let Ok(mut guard) = self.free_status.lock() {
            *guard = msg;
        }
    }

    pub fn free_status(&self) -> String {
        self.free_status
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

pub const TAB_BAR_HEIGHT: f32 = 26.0;
pub const TAB_RAIL_WIDTH: f32 = MOBILE_RAIL_WIDTH;
const APP_ICON_RGBA: &[u8] = include_bytes!("../assets/grimlite-icon-64.rgba");

/// Layout orientation for the multi-account tab switcher (`TopBar` on desktop, `LeftRail` on mobile/Android).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabLayout {
    TopBar,
    LeftRail,
}

/// Dispatches to [`show_tab_bar`] (desktop) or [`show_tab_rail_left`] (mobile/Android).
pub fn show_tabs(
    egui_ui: &mut Ui,
    layout: TabLayout,
    tabs: &[TabDescriptor],
    active_id: u64,
) -> TabBarAction {
    match layout {
        TabLayout::TopBar => show_tab_bar(egui_ui, tabs, active_id),
        TabLayout::LeftRail => show_tab_rail_left(egui_ui, tabs, active_id),
    }
}

/// Renders a thumb-friendly vertical multi-account tab rail on the left edge (mobile/Android layout).
pub fn show_tab_rail_left(
    egui_ui: &mut Ui,
    tabs: &[TabDescriptor],
    active_id: u64,
) -> TabBarAction {
    let mut action = TabBarAction::None;
    let can_close = tabs.len() > 1;

    Panel::left("grimlite_tab_rail")
        .exact_size(TAB_RAIL_WIDTH)
        .frame(
            egui::Frame::new()
                .fill(theme::Palette::BG_INPUT)
                .inner_margin(crate::theme::Pad::MENU)
                .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE)),
        )
        .show(egui_ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = crate::theme::Space::SM;

                // "+ New" account button at top of rail
                if ui
                    .add_sized(
                        [46.0, crate::theme::Space::CONTROL_H],
                        egui::Button::new(RichText::new("+").strong().size(crate::theme::Type::BRAND))
                            .fill(theme::Palette::ACCENT_PRIMARY)
                            .corner_radius(egui::CornerRadius::same(crate::theme::Radius::SMALL)),
                    )
                    .on_hover_text("Open new account tab")
                    .clicked()
                {
                    action = TabBarAction::NewTab;
                }

                ui.separator();

                ScrollArea::vertical()
                    .id_salt("grimlite_tab_rail_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = crate::theme::Space::SM;
                            for (idx, tab) in tabs.iter().enumerate() {
                                let is_active = tab.id == active_id;
                                let fill = if is_active {
                                    theme::Palette::ACCENT_SELECT
                                } else {
                                    theme::Palette::BG_SURFACE
                                };
                                let stroke = if is_active {
                                    egui::Stroke::new(crate::theme::Line::FOCUS, theme::Palette::BORDER_FOCUS)
                                } else {
                                    egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE)
                                };

                                let frame_resp = egui::Frame::new()
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(egui::CornerRadius::same(crate::theme::Radius::SMALL))
                                    .inner_margin(crate::theme::Pad::TIGHT)
                                    .show(ui, |ui| {
                                        ui.set_min_size(egui::vec2(40.0, 36.0));
                                        ui.vertical_centered(|ui| {
                                            ui.spacing_mut().item_spacing.y = crate::theme::Space::XXS;

                                            // Top row: status dot + optional close button on active tab
                                            ui.horizontal(|ui| {
                                                let dot_color = if tab.bot_running {
                                                    theme::Palette::WARNING
                                                } else if tab.logged_in {
                                                    theme::Palette::SUCCESS
                                                } else {
                                                    theme::Palette::TEXT_MUTED
                                                };
                                                let (rect, _) = ui.allocate_exact_size(
                                                    egui::vec2(7.0, 7.0),
                                                    egui::Sense::hover(),
                                                );
                                                ui.painter().circle_filled(
                                                    rect.center(),
                                                    3.2,
                                                    dot_color,
                                                );

                                                if can_close && is_active {
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            if ui
                                                                .add(
                                                                    egui::Label::new(
                                                                        RichText::new("×")
                                                                            .size(crate::theme::Type::CAPTION)
                                                                            .strong()
                                                                            .color(theme::Palette::TEXT_TITLE),
                                                                    )
                                                                    .sense(egui::Sense::click()),
                                                                )
                                                                .clicked()
                                                            {
                                                                action =
                                                                    TabBarAction::Close(tab.id);
                                                            }
                                                        },
                                                    );
                                                }
                                            });

                                            // Short label (username prefix or #N)
                                            let short = if tab.logged_in && !tab.label.is_empty() {
                                                tab.label.chars().take(5).collect::<String>()
                                            } else {
                                                format!("#{}", idx + 1)
                                            };
                                            let lbl = ui
                                                .add(
                                                    egui::Label::new(
                                                        RichText::new(short)
                                                            .size(crate::theme::Type::CAPTION)
                                                            .strong()
                                                            .color(if is_active {
                                                                theme::Palette::TEXT_TITLE
                                                            } else {
                                                                theme::Palette::TEXT_PRIMARY
                                                            }),
                                                    )
                                                    .sense(egui::Sense::click()),
                                                )
                                                .on_hover_text(&tab.label);
                                            if lbl.clicked() && !is_active {
                                                action = TabBarAction::Switch(tab.id);
                                            }
                                        });
                                    });

                                if frame_resp.response.interact(egui::Sense::click()).clicked()
                                    && !is_active
                                    && action == TabBarAction::None
                                {
                                    action = TabBarAction::Switch(tab.id);
                                }
                            }
                        });
                    });
            });
        });

    action
}

/// Lightweight metadata for rendering a single account tab in the desktop multi-tab bar.
#[derive(Clone, Debug)]
pub struct TabDescriptor {
    pub id: u64,
    pub label: String,
    pub logged_in: bool,
    /// The tab's account name is known (logged in, and the name read): what low-memory mode is
    /// saved under. Just after login the name can still be empty.
    pub account_known: bool,
    pub bot_running: bool,
    pub low_resource: bool,
    /// Low-memory mode (`tools::low_memory`) is on for this tab.
    pub low_memory: bool,
}

pub use crate::tools::accounts::LaunchAccountSpec;

/// User interaction returned by [`show_tab_bar`] or [`GrimliteUi::show_mobile`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabBarAction {
    None,
    Switch(u64),
    NewTab,
    Close(u64),
    ToggleLowResource(u64),
    /// Turn low-memory mode on or off for the tab: `(tab id, on)`.
    SetLowMemory(u64, bool),
    LaunchAccounts(Vec<LaunchAccountSpec>),
}

/// Renders the compact browser-style account tab bar above the main Grimlite navbar.
pub fn show_tab_bar(egui_ui: &mut Ui, tabs: &[TabDescriptor], active_id: u64) -> TabBarAction {
    let mut action = TabBarAction::None;
    let can_close = tabs.len() > 1;

    Panel::top("grimlite_tab_bar")
        .exact_size(TAB_BAR_HEIGHT)
        .frame(
            egui::Frame::new()
                .fill(theme::Palette::BG_INPUT)
                .inner_margin(crate::theme::Pad::CHIP)
                .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE)),
        )
        .show(egui_ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::Space::XS;

                for tab in tabs {
                    let is_active = tab.id == active_id;
                    let fill = if is_active {
                        theme::Palette::BG_SURFACE
                    } else {
                        Color32::TRANSPARENT
                    };
                    let stroke = if is_active {
                        egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_CONTROL)
                    } else {
                        egui::Stroke::NONE
                    };

                    let tab_resp = egui::Frame::new()
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(egui::CornerRadius::same(crate::theme::Radius::CHIP))
                        .inner_margin(egui::Margin {
                            left: if is_active { 8 } else { 6 },
                            right: 6,
                            top: 1,
                            bottom: 1,
                        })
                        .show(ui, |ui| {
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = crate::theme::Space::XS;

                                // Status indicator dot
                                let dot_color = if tab.bot_running {
                                    theme::Palette::WARNING
                                } else if tab.logged_in {
                                    theme::Palette::SUCCESS
                                } else {
                                    theme::Palette::TEXT_MUTED
                                };
                                theme::status_dot(ui, dot_color, tab.bot_running);

                                let text = if is_active {
                                    RichText::new(&tab.label)
                                        .size(crate::theme::Type::CAPTION)
                                        .strong()
                                        .color(theme::Palette::TEXT_TITLE)
                                } else {
                                    RichText::new(&tab.label)
                                        .size(crate::theme::Type::CAPTION)
                                        .color(theme::Palette::TEXT_MUTED)
                                };
                                let label_resp = ui
                                    .add(egui::Label::new(text).sense(egui::Sense::click()))
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if label_resp.clicked() && !is_active {
                                    action = TabBarAction::Switch(tab.id);
                                }
                                label_resp.context_menu(|ui| {
                                    show_tab_context_menu(ui, tab, can_close, &mut action);
                                });

                                if tab.low_resource {
                                    ui.label(
                                        RichText::new("LR")
                                            .size(crate::theme::Type::KEYCAP)
                                            .strong()
                                            .color(theme::Palette::ACCENT_BRAND),
                                    )
                                    .on_hover_text(
                                        "Low Resource Mode active (Flash rendering paused)",
                                    );
                                }

                                if can_close {
                                    let close = ui
                                        .add(
                                            egui::Label::new(
                                                RichText::new("×")
                                                    .size(crate::theme::Type::CAPTION)
                                                    .color(theme::Palette::TEXT_MUTED),
                                            )
                                            .sense(egui::Sense::click()),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text("Close account tab");
                                    if close.clicked() {
                                        action = TabBarAction::Close(tab.id);
                                    }
                                }
                            });
                        })
                        .response;

                    if is_active {
                        theme::paint_row_accent_bar(ui, tab_resp.rect, theme::Palette::ACCENT_BRAND);
                    }

                    tab_resp.context_menu(|ui| {
                        show_tab_context_menu(ui, tab, can_close, &mut action);
                    });
                }

                // "+ New" tab button
                if ui
                    .add_sized(
                        [22.0, crate::theme::Space::CONTROL_H_COMPACT],
                        egui::Button::new(RichText::new("+").strong().size(crate::theme::Type::NOTE)),
                    )
                    .on_hover_text("Open new account tab")
                    .clicked()
                {
                    action = TabBarAction::NewTab;
                }
            });
        });

    action
}

pub(crate) fn show_tab_context_menu(
    ui: &mut Ui,
    tab: &TabDescriptor,
    can_close: bool,
    action: &mut TabBarAction,
) {
    ui.set_min_width(156.0);
    ui.label(
        RichText::new(&tab.label)
            .small()
            .strong()
            .color(theme::Palette::TEXT_MUTED),
    );
    ui.separator();

    let mut low_res = tab.low_resource;
    if theme::checkbox(ui, &mut low_res, "Low Resource Mode").changed() {
        *action = TabBarAction::ToggleLowResource(tab.id);
        ui.close();
    }
    if let Some(on) = crate::tools::low_memory::menu_entry(ui, tab.low_memory, tab.account_known) {
        *action = TabBarAction::SetLowMemory(tab.id, on);
        ui.close();
    }
    if tab.low_memory {
        crate::tools::low_memory::status_note(ui);
    }

    if can_close {
        ui.separator();
        if ui
            .add(
                egui::Button::new(RichText::new("Close Tab").color(theme::Palette::DANGER))
                    .fill(Color32::TRANSPARENT),
            )
            .clicked()
        {
            *action = TabBarAction::Close(tab.id);
            ui.close();
        }
    }
}

pub(crate) const PADS: &[&str] = &[
    "Center", "Spawn", "Left", "Right", "Top", "Bottom", "Up", "Down",
];

/// Shows a Grimlite tool window as an in-canvas `egui::Window` inside the main application window.
pub fn show_detached_window(
    ctx: &Context,
    id: &str,
    title: &str,
    default_size: [f32; 2],
    open: &mut bool,
    add_contents: impl FnMut(&mut Ui),
) {
    show_detached_window_sized(ctx, id, title, default_size, None, open, add_contents);
}

/// Same as [`show_detached_window`], with an optional minimum inner size `[min_w, min_h]`.
pub fn show_detached_window_sized(
    ctx: &Context,
    id: &str,
    title: &str,
    default_size: [f32; 2],
    min_size: Option<[f32; 2]>,
    open: &mut bool,
    add_contents: impl FnMut(&mut Ui),
) {
    show_detached_window_sized_ex(
        ctx,
        id,
        title,
        default_size,
        min_size,
        None,
        open,
        |_| {},
        add_contents,
    );
}

/// Expands `base_bounds` on the left, right, and bottom so detached windows can be dragged
/// partially past the main window borders while keeping enough of the header visible to grab.
fn detached_window_constrain_rect(
    base_bounds: egui::Rect,
    win_size: Option<egui::Vec2>,
) -> egui::Rect {
    const KEEP_VISIBLE_X: f32 = 80.0;
    const KEEP_VISIBLE_Y: f32 = 32.0;

    let Some(size) = win_size else {
        return base_bounds;
    };
    let keep_x = KEEP_VISIBLE_X.min(size.x).min(base_bounds.width());
    let keep_y = KEEP_VISIBLE_Y.min(size.y).min(base_bounds.height());
    let extra_x = (size.x - keep_x).max(0.0);
    let extra_bottom = (size.y - keep_y).max(0.0);
    egui::Rect::from_min_max(
        egui::pos2(base_bounds.min.x - extra_x, base_bounds.min.y),
        egui::pos2(
            base_bounds.max.x + extra_x,
            base_bounds.max.y + extra_bottom,
        ),
    )
}

/// Detached window with optional `min_size`, `max_width`, and custom header controls.
#[allow(clippy::too_many_arguments)]
pub fn show_detached_window_sized_ex(
    ctx: &Context,
    id: &str,
    title: &str,
    default_size: [f32; 2],
    min_size: Option<[f32; 2]>,
    max_width: Option<f32>,
    open: &mut bool,
    header_extra: impl FnOnce(&mut Ui),
    mut add_contents: impl FnMut(&mut Ui),
) {
    if !*open {
        return;
    }
    let mobile_bounds =
        ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(mobile::MOBILE_CONSTRAIN_RECT_KEY)));
    // Desktop: sidebar tools open docked beside the game unless popped out (see `shell::dock`).
    if mobile_bounds.is_none() && shell::dock::wants(ctx, id) {
        shell::dock::host(
            ctx,
            id,
            title,
            default_size[0] * shell::WINDOW_SCALE,
            open,
            header_extra,
            &mut add_contents,
        );
        return;
    }
    let (eff_default, eff_min) = if let Some(bounds) = mobile_bounds {
        let max_w = (bounds.width() - 16.0).max(200.0);
        let max_h = (bounds.height() - 36.0).max(160.0);
        let def = [default_size[0].min(max_w), default_size[1].min(max_h)];
        let mn = min_size.map(|m| [m[0].min(max_w), m[1].min(max_h)]);
        (def, mn)
    } else {
        // Comfortable spacing: windows open about a quarter larger than their content minimum.
        let scaled = [
            default_size[0] * shell::WINDOW_SCALE,
            default_size[1] * shell::WINDOW_SCALE,
        ];
        (scaled, min_size)
    };

    let collapse_id = egui::Id::new(id).with("custom_collapsed");
    let expanded_size_id = egui::Id::new(id).with("custom_expanded_size");
    let restore_flag_id = egui::Id::new(id).with("custom_restore_size");

    let mut collapsed = ctx.data(|d| d.get_temp::<bool>(collapse_id)).unwrap_or(false);
    let prev_expanded = ctx.data(|d| d.get_temp::<egui::Vec2>(expanded_size_id));
    let mut restore_pending = ctx
        .data(|d| d.get_temp::<bool>(restore_flag_id))
        .unwrap_or(false);
    let was_collapsed = collapsed;

    let base_bounds = mobile_bounds.unwrap_or_else(|| ctx.content_rect());
    let win_id = egui::Id::new(id);
    let mut win = egui::Window::new(title)
        .id(win_id)
        .title_bar(false)
        .frame(theme::window_frame(ctx))
        .collapsible(false);
    if collapsed {
        let collapsed_w = prev_expanded.map(|s| s.x).unwrap_or(eff_default[0]).max(180.0);
        let collapsed_w = max_width.map_or(collapsed_w, |mw| collapsed_w.min(mw));
        win = win.fixed_size([collapsed_w, 0.0]).resizable(false);
    } else {
        let mut init_size =
            prev_expanded.unwrap_or_else(|| egui::vec2(eff_default[0], eff_default[1]));
        if let Some(mw) = max_width {
            init_size.x = init_size.x.min(mw);
        }
        let eff_max_w = max_width
            .map_or(base_bounds.width(), |mw| mw.min(base_bounds.width()))
            .max(1.0);
        let eff_max_h = base_bounds.height().max(1.0);
        win = win
            .default_size(init_size)
            .resizable(true)
            .max_width(eff_max_w)
            .max_height(eff_max_h);
        if let Some(min) = eff_min {
            win = win.min_size(min);
        }
    }
    let current_size = ctx.memory(|m| m.area_rect(win_id)).map(|r| r.size());
    win = win.constrain_to(detached_window_constrain_rect(base_bounds, current_size));
    win.show(ctx, |ui| {
        let prev_item_spacing = ui.spacing().item_spacing;
        ui.spacing_mut().item_spacing.y = 0.0;
        if !collapsed
            && restore_pending
            && let Some(mut saved) = prev_expanded
        {
            if let Some(mw) = max_width {
                saved.x = saved.x.min(mw);
            }
            ui.set_min_size(saved);
            restore_pending = false;
        }
        theme::window_header_with_extra(
            ui,
            title,
            None,
            Some(&mut collapsed),
            Some(open),
            |ui| {
                shell::dock::floating_buttons(ui, id);
                header_extra(ui);
            },
        );
        if collapsed {
            return;
        }
        egui::Frame::NONE
            .inner_margin(theme::Space::WINDOW_PAD)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = prev_item_spacing;
                if ui.is_sizing_pass() {
                    add_contents(ui);
                    return;
                }
                // Lock horizontal layout strictly to the window's current width so sub-pixel ScrollArea
                // rounding (on fractional mobile DPIs like 2.625x) or inner widget rows can NEVER feed
                // back into `Resize` and cause the window to slowly creep wider each frame. Manual edge /
                // corner drag-resizing still updates `ui.available_width()` directly via `Window`.
                let avail = ui.available_rect_before_wrap();
                let target_w = avail.width().max(1.0);
                let mut child =
                    ui.new_child(egui::UiBuilder::new().max_rect(avail).layout(*ui.layout()));
                child.set_clip_rect(ui.clip_rect().intersect(egui::Rect::from_min_max(
                    egui::pos2(avail.min.x - 2.0, ui.clip_rect().min.y),
                    egui::pos2(avail.max.x + 2.0, ui.clip_rect().max.y),
                )));
                add_contents(&mut child);
                let used_h = child.min_rect().height();
                ui.advance_cursor_after_rect(egui::Rect::from_min_size(
                    avail.min,
                    egui::vec2(target_w, used_h),
                ));
            });
        if !ui.is_sizing_pass() {
            let sz = ui.min_rect().size();
            if sz.x >= 100.0 && sz.y >= 40.0 {
                ctx.data_mut(|d| d.insert_temp(expanded_size_id, sz));
            }
        }
    });

    if collapsed != was_collapsed {
        ctx.data_mut(|d| {
            d.insert_temp(collapse_id, collapsed);
            if !collapsed {
                d.insert_temp(restore_flag_id, true);
            }
        });
    } else if !restore_pending {
        ctx.data_mut(|d| d.insert_temp(restore_flag_id, false));
    }
}

pub struct GrimliteUi {
    bot: Arc<Bot>,
    bot_manager: BotManagerWindow,
    pub(crate) game_options: GameOptionsWindow,
    pub(crate) low_resource: LowResourceOverlay,
    tools: ToolsWindows,

    pub(crate) about: AboutWindow,
    show_bot_manager: bool,
    pub(crate) mobile_flyout: Option<mobile::MobileFlyout>,
    pub(crate) mobile_combo_open: bool,
    pub(crate) mobile_left_inset: f32,

    theme_applied: bool,
    app_icon: Option<egui::TextureHandle>,
    mobile_perf: Option<Arc<MobilePerfState>>,
    updater: grimlite_bot::updater::AppUpdater,

    // Header Cell/Pad quick-jump state (Grimlite-Li style)
    jump_cell: String,
    jump_pad: String,
    last_map_name: String,
    last_cell_name: String,
    last_pad_name: String,
}

impl GrimliteUi {
    pub fn new(
        bot: Arc<Bot>,
        pick_gbot: Option<FileDialogFn>,
        save_gbot: Option<FileDialogFn>,
    ) -> Self {
        let bot_manager = BotManagerWindow::new(bot.clone(), pick_gbot, save_gbot);
        let game_options = GameOptionsWindow::new(bot.clone());
        let low_resource = LowResourceOverlay::new(bot.clone());
        let tools = ToolsWindows::new(bot.clone());
        let updater = grimlite_bot::updater::AppUpdater::new(grimlite_bot::updater::AppFlavor::Desktop);
        // BeastQuest for Mac: no automatic update check; an upstream release would replace this build.
        // updater.check_now(false);
        Self {
            bot,
            bot_manager,
            game_options,
            low_resource,
            tools,
            about: AboutWindow::default(),
            show_bot_manager: false,
            mobile_flyout: None,
            mobile_combo_open: false,
            mobile_left_inset: 0.0,
            theme_applied: false,
            app_icon: None,
            mobile_perf: None,
            updater,
            jump_cell: "Enter".to_string(),
            jump_pad: "Spawn".to_string(),
            last_map_name: String::new(),
            last_cell_name: String::new(),
            last_pad_name: String::new(),
        }
    }

    pub fn with_maid_dialogs(
        mut self,
        pick_json: Option<FileDialogFn>,
        save_json: Option<FileDialogFn>,
    ) -> Self {
        self.tools.set_maid_dialogs(pick_json, save_json);
        self
    }

    pub fn with_image_dialog(mut self, pick_image: Option<FileDialogFn>) -> Self {
        self.game_options.set_image_dialog(pick_image);
        self
    }

    pub fn with_plugin_dialog(mut self, pick_plugin: Option<FileDialogFn>) -> Self {
        self.tools.set_plugin_dialog(pick_plugin);
        self
    }

    pub fn with_bots_folder_dialog(mut self, pick_folder: Option<FileDialogFn>) -> Self {
        self.bot_manager.set_bots_folder_dialog(pick_folder);
        self
    }

    /// Connects Options > AI Control to the app (see `ai_control::ControlBridge`). Without it
    /// the menu item is hidden (Android).
    pub fn with_control_bridge(mut self, bridge: Arc<ai_control::ControlBridge>) -> Self {
        self.tools.ai_control.set_bridge(bridge);
        self
    }

    /// Whether a saved or typed password is on screen in this tab (screenshots are refused then).
    pub fn is_showing_secret(&self) -> bool {
        self.tools.accounts.is_showing_secret()
    }

    /// Whether this tab's Proxy window is open (docked, floating or folded): it shows the
    /// proxy's host and port, so a picture of the whole window is refused then.
    pub fn is_showing_route_detail(&self) -> bool {
        self.tools.privacy.open
    }

    /// Connects Options > Performance to the app (see `perf::PerfBridge`).
    pub fn with_perf_bridge(mut self, bridge: Arc<perf::PerfBridge>) -> Self {
        self.tools.privacy.set_perf_bridge(bridge.clone());
        self.tools.performance.set_bridge(bridge);
        self
    }

    pub fn with_mobile_perf(mut self, mobile_perf: Arc<MobilePerfState>) -> Self {
        self.game_options.set_mobile_perf(mobile_perf.clone());
        self.mobile_perf = Some(mobile_perf);
        self
    }

    /// Whether Low Resource Mode (Flash rendering suspended) is enabled for this tab.
    pub fn is_low_resource_mode(&self) -> bool {
        self.game_options.is_low_resource_mode()
    }

    /// Applies an asynchronously picked Lag Killer wallpaper image (used by Android SAF picker).
    pub fn apply_picked_lag_killer_image(&mut self, path: &std::path::Path) {
        match grimlite_bot::options::prepare_lag_killer_wallpaper(path) {
            Ok(cached) => {
                self.bot.options.update(|opts| {
                    opts.lag_killer_image = Some(cached.to_string_lossy().to_string());
                    opts.lag_killer_image_rev = opts.lag_killer_image_rev.wrapping_add(1);
                });
            }
            Err(e) => {
                self.bot.logs.push_debug(format!("[LagKiller] {e}"));
            }
        }
    }

    /// Loads an asynchronously picked `.gbot` / `.json` bot file (used by Android SAF picker).
    pub fn apply_picked_gbot(&mut self, path: &std::path::Path) {
        self.bot_manager.load_gbot_from_path(path);
    }

    /// Loads an asynchronously picked Maid `.json` config (used by Android SAF picker).
    pub fn apply_picked_maid_json(&mut self, path: &std::path::Path) {
        self.tools.maid.load_imported_json_from_path(path);
    }

    /// Installs and loads an asynchronously picked `.lua` plugin (used by Android SAF picker).
    pub fn apply_picked_plugin(&mut self, path: &std::path::Path) {
        self.tools.plugins.install_plugin_from_path(path);
    }

    /// Auto-detects and imports a file opened/shared into BeastQuest (`.gbot`, Maid `.json`,
    /// Bot `.json`, or `.lua` plugin) and opens the matching tool window.
    pub fn apply_imported_file(&mut self, path: &std::path::Path) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        if ext == "lua" {
            self.apply_picked_plugin(path);
            self.tools.plugins.open = true;
            return;
        }

        if ext == "gbot" {
            self.bot_manager.load_gbot_from_path(path);
            self.show_bot_manager = true;
            return;
        }

        let is_maid_json = std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|val| val.as_object().cloned())
            .is_some_and(|obj| {
                const MAID_KEYS: [&str; 8] = [
                    "SkillList",
                    "SafeSkillList",
                    "LockedZoneHandlerMaps",
                    "UltraBossExtra",
                    "WhitelistMapMaps",
                    "BuffStopAttackList",
                    "AttackPriorityMonster",
                    "StopFailedGoto",
                ];
                const BOT_KEYS: [&str; 4] = ["Commands", "$type", "Quests", "Drops"];
                let maid_hit = MAID_KEYS.iter().any(|k| obj.contains_key(*k));
                let bot_hit = BOT_KEYS.iter().any(|k| obj.contains_key(*k));
                maid_hit && !bot_hit
            });

        if is_maid_json {
            self.tools.maid.load_imported_json_from_path(path);
            self.tools.maid.open = true;
        } else {
            self.bot_manager.load_gbot_from_path(path);
            self.show_bot_manager = true;
        }
    }

    /// Mirrors and selects an asynchronously picked bots folder (used by Android SAF tree picker).
    pub fn apply_picked_bots_folder(&mut self, path: &std::path::Path) {
        self.bot_manager.apply_picked_bots_folder(path);
    }

    /// Updates Bot Manager status after an asynchronous Android SAF `.gbot` save completes.
    pub fn notify_saved_gbot(&mut self, name: &str) {
        self.bot_manager.notify_gbot_saved(name);
    }

    /// Updates Maid status after an asynchronous Android SAF `.json` save completes.
    pub fn notify_saved_maid_json(&mut self, name: &str) {
        self.tools.maid.notify_json_saved(name);
    }

    /// Returns any multi-launch account specs triggered from `Account Manager` during the last frame.
    pub fn take_pending_launches(&mut self) -> Vec<LaunchAccountSpec> {
        self.tools.accounts.take_pending_launches()
    }

    /// Arms this tab to run `account_hash`'s last script once login and map load finish.
    pub fn arm_last_script(&mut self, account_hash: String, since: std::time::Instant) {
        self.tools.scripts.arm_last_script(account_hash, since);
    }

    /// Polls any pending "Launch + last script" start and folder read on a background tab.
    pub fn poll_background_armed(&mut self, ctx: &Context) {
        if self.tools.scripts.is_armed() || self.tools.scripts.has_pending_folder_read() {
            self.tools.scripts.poll_armed_start(ctx);
            self.tools.scripts.poll_folder_read();
            self.handle_scripts_requests(ctx);
        }
    }

    /// Returns any virtual key actions queued by floating on-screen key buttons during the last frame.
    pub fn take_pending_key_actions(&mut self) -> Vec<grimlite_bot::keys::VirtualKeyAction> {
        self.tools.floating_keys.take_pending_key_actions()
    }

    /// Whether a mobile left-rail flyout (`Accounts`, `Quick Controls`, `Tools`, or `Packets`) is currently open.
    pub fn has_active_flyout(&self) -> bool {
        self.mobile_flyout.is_some()
    }

    /// Updates the left display-cutout safe inset (in logical points) for mobile chrome.
    pub fn set_mobile_left_inset(&mut self, left_dp: f32) {
        self.mobile_left_inset = left_dp.max(0.0);
    }

    /// Effective mobile left rail width including any hardware display-cutout safe inset.
    pub fn effective_mobile_rail_width(&self) -> f32 {
        mobile::MOBILE_RAIL_WIDTH + self.mobile_left_inset
    }

    /// Whether any Grimlite overlay window or flyout is currently open on the canvas.
    pub fn has_open_window(&self) -> bool {
        self.about.open
            || self.show_bot_manager
            || self.game_options.open
            || self.game_options.has_modal_open()
            || self.mobile_flyout.is_some()
            || self.tools.has_open_window()
            || self.updater.has_modal_open()
    }

    pub(crate) fn ensure_app_icon(&mut self, ctx: &Context) -> egui::TextureHandle {
        self.app_icon
            .get_or_insert_with(|| {
                let image = egui::ColorImage::from_rgba_unmultiplied([64, 64], APP_ICON_RGBA);
                ctx.load_texture("grimlite_app_icon", image, egui::TextureOptions::LINEAR)
            })
            .clone()
    }

    /// The tool windows and overlays (docked or floating), after the bars.
    pub(crate) fn show_windows(&mut self, ctx: &Context) {
        let hotkey_effects = self.tools.show(ctx);
        if hotkey_effects.toggle_bot {
            self.toggle_tab_bot(true);
        }
        if hotkey_effects.toggle_bot_manager {
            self.show_bot_manager = !self.show_bot_manager;
        }
        self.handle_scripts_requests(ctx);

        self.low_resource.show(ctx);

        if self.about.open {
            let icon_tex = self.ensure_app_icon(ctx);
            self.about.show(ctx, &icon_tex);
        }
        self.show_farm(ctx);
        self.game_options.show(ctx);
        self.show_staff_alert_window(ctx);
        updater::show_update_dialog(ctx, &self.updater);
        text_menu::show(ctx);
    }

    pub(crate) fn show_staff_alert_window(&self, ctx: &Context) {
        let Some(alert) = self.bot.anti_mod.active_alert() else {
            return;
        };
        let mut open = true;
        egui::Window::new("⚠ Game Staff Detected!")
            .id(egui::Id::new("grimlite_staff_alert_modal"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .title_bar(false)
            .frame(theme::window_frame(ctx))
            .collapsible(false)
            .resizable(false)
            .fixed_size([360.0, 0.0])
            .show(ctx, |ui| {
                let prev_spacing = ui.spacing().item_spacing;
                ui.spacing_mut().item_spacing.y = 0.0;
                theme::window_header(
                    ui,
                    "Game Staff Detected!",
                    Some(theme::Palette::WARNING),
                    None,
                    Some(&mut open),
                );
                egui::Frame::NONE
                    .inner_margin(crate::theme::Pad::CARD)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = prev_spacing;
                        ui.label(
                            RichText::new("Game Staff / Moderator encountered while botting!")
                                .strong()
                                .size(crate::theme::Type::BODY)
                                .color(theme::Palette::DANGER),
                        );
                        ui.add_space(crate::theme::Space::SM);
                        egui::Frame::new()
                            .fill(theme::Palette::BG_INPUT)
                            .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
                            .corner_radius(egui::CornerRadius::same(crate::theme::Radius::SMALL))
                            .inner_margin(crate::theme::Pad::CARD)
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Staff:").color(theme::Palette::TEXT_MUTED));
                                    ui.label(RichText::new(&alert.username).strong().color(theme::Palette::TEXT_TITLE));
                                });
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Access Level:").color(theme::Palette::TEXT_MUTED),
                                    );
                                    ui.label(
                                        RichText::new(format!("{} ({})", alert.access_level, alert.color))
                                            .strong()
                                            .color(theme::Palette::WARNING),
                                    );
                                });
                                if !alert.map.is_empty() {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Map:").color(theme::Palette::TEXT_MUTED));
                                        ui.label(RichText::new(&alert.map).color(theme::Palette::TEXT_TITLE));
                                    });
                                }
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Time:").color(theme::Palette::TEXT_MUTED));
                                    ui.label(RichText::new(&alert.timestamp).color(theme::Palette::TEXT_TITLE));
                                });
                            });
                        ui.add_space(crate::theme::Space::SM);
                        ui.label(
                            RichText::new(
                                "Automatic safety actions executed:\n• Bot, Auto Attack & Follower stopped\n• Auto-relogin disabled\n• Account logged out",
                            )
                            .size(crate::theme::Type::CAPTION)
                            .color(theme::Palette::TEXT_MUTED),
                        );
                        ui.add_space(crate::theme::Space::MD);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::primary_button(ui, "OK", [96.0, crate::theme::Space::CONTROL_H]).clicked() {
                                self.bot.anti_mod.dismiss_alert();
                            }
                        });
                    });
            });
        if !open {
            self.bot.anti_mod.dismiss_alert();
        }
    }

    /// The Farm window, and the tools it links to. Closed, it still answers a waiting script.
    pub(crate) fn show_farm(&mut self, ctx: &Context) {
        use crate::tools::scripts::farm::Link;
        let link = self.tools.scripts.show_farm(ctx, &mut self.bot_manager, &mut self.show_bot_manager);
        match link {
            Some(Link::SmartCombat) => self.tools.smart_combat.open = true,
            Some(Link::FastTravel) => self.tools.travels.open = true,
            Some(Link::Logs) => self.tools.logs.open = true,
            None => return,
        }
        ctx.request_repaint();
    }

    /// Carries out what the Farm window asked for: running a checked `.gbot` through the tab's
    /// runner, or opening a copy in the step editor.
    fn handle_scripts_requests(&mut self, ctx: &Context) {
        for req in self.tools.scripts.take_requests() {
            match req {
                ScriptsRequest::Run { path, raw, options } => {
                    let is_chain = path.extension().and_then(|e| e.to_str())
                        == Some(grimlite_bot::script_library::chain::CHAIN_EXTENSION);
                    // A shared or test copy has a made-up file name; the chain has its own.
                    let own = is_chain
                        .then(|| grimlite_bot::script_library::chain::QuestChain::parse(&raw).ok())
                        .flatten()
                        .map(|chain| chain.name)
                        .filter(|name| !name.trim().is_empty());
                    let name = own.unwrap_or_else(|| {
                        path.file_name()
                            .map_or_else(|| path.shown().to_string(), |n| n.to_string_lossy().into_owned())
                    });
                    let loaded = if is_chain {
                        self.bot_manager
                            .load_checked_chain_with(&raw, |chain| {
                                if let Some(opts) = &options {
                                    crate::tools::scripts::apply_chain_options(chain, opts);
                                }
                            })
                            .map(|_| ())
                    } else {
                        self.bot_manager.load_checked_gbot_with(&path, &raw, |cfg| {
                            if let Some(opts) = &options {
                                crate::tools::scripts::apply_gbot_options(cfg, opts);
                            }
                        })
                    };
                    match loaded {
                        Err(e) => self.tools.scripts.set_status(false, format!("Could not load {name}: {e}")),
                        Ok(()) if self.bot.is_logged_in() => match self.bot.try_start_bot() {
                            Ok(()) => self.tools.scripts.set_status(
                                true,
                                format!("Running {name}."),
                            ),
                            Err(e) => self.tools.scripts.set_status(false, e),
                        },
                        Ok(()) => self.tools.scripts.set_status(
                            true,
                            format!("Loaded {name}. Log in, then press Start."),
                        ),
                    }
                }
                ScriptsRequest::Edit { path } => {
                    self.bot_manager.load_gbot_from_path(&path);
                    self.show_bot_manager = true;
                    ctx.request_repaint();
                }
            }
        }
    }

    fn sync_nav_map_cell_pad(&mut self, snap: &grimlite_bot::state::PlayerSnapshot) {
        if !snap.map.is_empty() && snap.map != self.last_map_name {
            self.last_map_name = snap.map.clone();
            self.last_cell_name = snap.cell.clone();
            self.last_pad_name = snap.pad.clone();
            if !snap.cell.is_empty() {
                self.jump_cell = snap.cell.clone();
            }
            if !snap.pad.is_empty() {
                self.jump_pad = snap.pad.clone();
            }
            self.bot.refresh_map_cells();
        } else if !snap.cell.is_empty() && snap.cell != self.last_cell_name {
            self.last_cell_name = snap.cell.clone();
            self.last_pad_name = snap.pad.clone();
            self.jump_cell = snap.cell.clone();
            if !snap.pad.is_empty() {
                self.jump_pad = snap.pad.clone();
            }
            self.bot.refresh_available_pads();
        } else if !snap.pad.is_empty() && snap.pad != self.last_pad_name {
            self.last_pad_name = snap.pad.clone();
            self.jump_pad = snap.pad.clone();
        }
    }

    fn show_nav_bank_button(&self, ui: &mut Ui, qa_h: f32) {
        if theme::toolbar_action_button(ui, "Bank", qa_h)
            .on_hover_text("Open Bank")
            .clicked()
        {
            self.bot.spawn_flash_action("openBank", vec![]);
        }
    }

    fn toggle_tab_bot(&mut self, from_hotkey: bool) {
        use grimlite_bot::script_library::skua;
        if skua::cs_running(&self.bot) {
            let reason = if from_hotkey {
                "Start / Stop hotkey was pressed on this tab"
            } else {
                "Stop was pressed on this tab"
            };
            skua::stop_skua_script(&self.bot, reason);
        } else if self.bot.runner.is_running() {
            self.bot.stop_bot();
        } else if self.tools.scripts.has_last_script() {
            self.tools.scripts.run_last_script();
        } else if self.bot.runner.has_commands() {
            self.bot.start_bot();
        }
    }

    fn show_nav_bot_toggles(&mut self, ui: &mut Ui, qa_h: f32) {
        let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
        let order = if rtl { [false, true] } else { [true, false] };
        for is_bot in order {
            if is_bot {
                use grimlite_bot::script_library::skua;
                let cs_running = skua::cs_running(&self.bot);
                let bot_running = cs_running || self.bot.runner.is_running();
                let has_cmds = self.bot.runner.has_commands();
                let has_last = self.tools.scripts.has_last_script();
                let hover = if bot_running {
                    "Stop the running script".to_owned()
                } else if let Some(name) = self.tools.scripts.last_script_label() {
                    format!("Start {name}")
                } else if has_cmds {
                    "Start the script loaded in Farm".to_owned()
                } else {
                    "Nothing to run yet: pick a script or make one in Farm".to_owned()
                };
                if theme::compact_toggle_pill(
                    ui,
                    bot_running,
                    bot_running || has_cmds || has_last,
                    "Run Bot",
                    if cs_running { "Stop Skua" } else { "Running" },
                    true,
                    qa_h,
                )
                .on_hover_text(hover)
                .clicked()
                {
                    self.toggle_tab_bot(false);
                }
                if !cs_running {
                    tools::progress_view::compact(ui, &self.bot);
                }
            } else {
                let aa_on = self.bot.auto_attack.is_running();
                if theme::compact_toggle_pill(
                    ui,
                    aa_on,
                    true,
                    "Auto Attack",
                    "Auto Attack",
                    false,
                    qa_h,
                )
                .on_hover_text("Keep attacking nearby monsters with your skills, no script needed")
                .clicked()
                {
                    self.bot.auto_attack.toggle(self.bot.clone());
                }
            }
        }
    }

    fn show_nav_cell_pad_controls(
        &mut self,
        ui: &mut Ui,
        snap: &grimlite_bot::state::PlayerSnapshot,
        qa_h: f32,
    ) {
        // Visually always [Cell ▾] [Pad ▾] [↻] from left to right (adapts emit order for RTL).
        let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
        let order: [u8; 3] = if rtl { [2, 1, 0] } else { [0, 1, 2] };

        ui.spacing_mut().interact_size.y = qa_h;

        for slot in order {
                match slot {
                    0 => {
                        // Cell dropdown (themed + mouse-wheel scroll cycling when closed)
                        let cells = self.bot.state.cell_list();
                        let mut cell_changed = false;
                        let cell_resp = theme::dropdown_with_height(
                            ui,
                            "header_cell_cb",
                            self.jump_cell.clone(),
                            76.0,
                            Some(340.0),
                            |ui| {
                                for c in &cells {
                                    if ui
                                        .selectable_value(&mut self.jump_cell, c.clone(), c)
                                        .changed()
                                    {
                                        cell_changed = true;
                                    }
                                }
                            },
                        );
                        if cell_resp.response.clicked() {
                            self.bot.refresh_map_cells();
                        }
                        if cell_resp.inner.is_none() && cell_resp.response.hovered() {
                            let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
                            let scroll_id = egui::Id::new("header_cell_scroll_accum");
                            if scroll_y.abs() > 0.0 {
                                if cells.is_empty() {
                                    self.bot.refresh_map_cells();
                                } else {
                                    let mut accum = ui
                                        .ctx()
                                        .data_mut(|d| d.get_temp::<f32>(scroll_id).unwrap_or(0.0));
                                    accum += scroll_y;
                                    const THRESHOLD: f32 = 12.0;
                                    let step: isize = if accum <= -THRESHOLD {
                                        accum = 0.0;
                                        1
                                    } else if accum >= THRESHOLD {
                                        accum = 0.0;
                                        -1
                                    } else {
                                        0
                                    };
                                    ui.ctx().data_mut(|d| d.insert_temp(scroll_id, accum));
                                    if step != 0 {
                                        let cur = cells
                                            .iter()
                                            .position(|c| c.eq_ignore_ascii_case(&self.jump_cell))
                                            .unwrap_or(0)
                                            as isize;
                                        let next =
                                            (cur + step).clamp(0, (cells.len() - 1) as isize)
                                                as usize;
                                        if cells[next] != self.jump_cell {
                                            self.jump_cell = cells[next].clone();
                                            cell_changed = true;
                                        }
                                    }
                                }
                            }
                        } else {
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(egui::Id::new("header_cell_scroll_accum"), 0.0_f32);
                            });
                        }
                        if cell_changed {
                            self.bot.smart_jump_to_cell(&self.jump_cell, &self.jump_pad);
                        }
                    }
                    1 => {
                        // Pad dropdown (available/safe pads in current cell highlighted green)
                        let avail_pads = self.bot.state.available_pads_snapshot();
                        let mut pad_changed = false;
                        let pad_resp = theme::dropdown(
                            ui,
                            "header_pad_cb",
                            self.jump_pad.clone(),
                            80.0,
                            |ui| {
                                for &p in PADS {
                                    let is_safe = avail_pads.contains(&p.to_ascii_lowercase());
                                    let label = if is_safe {
                                        RichText::new(p).color(theme::Palette::SUCCESS).strong()
                                    } else {
                                        RichText::new(p)
                                    };
                                    if ui
                                        .selectable_value(&mut self.jump_pad, p.to_string(), label)
                                        .changed()
                                    {
                                        pad_changed = true;
                                    }
                                }
                            },
                        );
                        if pad_resp.response.clicked() {
                            self.bot.refresh_available_pads();
                        }
                        if pad_changed {
                            let target_cell = if self.jump_cell.is_empty() {
                                snap.cell.as_str()
                            } else {
                                self.jump_cell.as_str()
                            };
                            self.bot.spawn_flash_action(
                                "moveToCell",
                                vec![
                                    FlashArg::from(target_cell),
                                    FlashArg::from(self.jump_pad.as_str()),
                                ],
                            );
                        }
                    }
                    _ => {
                        // Refresh cells & re-sync jump to current cell/pad
                        if theme::refresh_icon_button(ui, qa_h)
                            .on_hover_text("Refresh cells & re-sync current cell/pad")
                            .clicked()
                        {
                            self.bot.refresh_map_cells();
                            if !snap.cell.is_empty() {
                                self.jump_cell = snap.cell.clone();
                            }
                            if !snap.pad.is_empty() {
                                self.jump_pad = snap.pad.clone();
                            }
                            self.bot.spawn_flash_action(
                                "moveToCell",
                                vec![
                                    FlashArg::from(self.jump_cell.as_str()),
                                    FlashArg::from(self.jump_pad.as_str()),
                                ],
                            );
                        }
                    }
                }
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Just after login the account name can still be empty: low-memory mode, saved per
    /// account, stays greyed out until it is read, so a click never silently does nothing.
    /// (`theme::checkbox` has no accessibility node, so the menu is clicked row by row.)
    #[test]
    fn low_memory_waits_for_the_account_name() {
        let clicks_reach = |account_known: bool| {
            (0..160).step_by(4).any(|y| {
                let tab = TabDescriptor {
                    id: 1,
                    label: "Account #1".into(),
                    logged_in: true,
                    account_known,
                    bot_running: false,
                    low_resource: false,
                    low_memory: false,
                };
                let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(300.0, 200.0)).build_ui_state(
                    move |ui, action: &mut TabBarAction| show_tab_context_menu(ui, &tab, false, action),
                    TabBarAction::None,
                );
                h.run_steps(2);
                let pos = egui::pos2(20.0, y as f32);
                for pressed in [true, false] {
                    h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                    h.run_steps(1);
                }
                matches!(h.state(), TabBarAction::SetLowMemory(1, true))
            })
        };
        assert!(clicks_reach(true), "with the name known the entry turns the mode on");
        assert!(!clicks_reach(false), "logged in without a name yet: the entry is greyed out");
    }

    #[test]
    fn detached_window_constrain_rect_allows_partial_off_edge_while_keeping_header_grab() {
        let base = egui::Rect::from_min_max(egui::pos2(58.0, 28.0), egui::pos2(800.0, 480.0));

        // First frame (no recorded size): spawns strictly inside base bounds.
        assert_eq!(detached_window_constrain_rect(base, None), base);

        // Measured window (400x300): can extend past left, right, and bottom, but never top.
        let expanded = detached_window_constrain_rect(base, Some(egui::vec2(400.0, 300.0)));
        assert_eq!(expanded.min.x, 58.0 - 320.0);
        assert_eq!(expanded.max.x, 800.0 + 320.0);
        assert_eq!(expanded.min.y, 28.0);
        assert_eq!(expanded.max.y, 480.0 + 268.0);

        // Collapsed window (height <= 32px): bottom snaps inside base bounds so header stays visible.
        let collapsed = detached_window_constrain_rect(base, Some(egui::vec2(300.0, 28.0)));
        assert_eq!(collapsed.min.y, 28.0);
        assert_eq!(collapsed.max.y, 480.0);
    }

    #[test]
    fn mobile_perf_graphics_api_needs_restart_and_triggers_callback() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = std::env::temp_dir().join(format!(
            "grimlite_mobile_perf_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let restarts = Arc::new(AtomicUsize::new(0));
        let restarts_cb = Arc::clone(&restarts);
        let perf = MobilePerfState::load(
            dir.clone(),
            Box::new(|| {}),
            Box::new(move || {
                restarts_cb.fetch_add(1, Ordering::Relaxed);
            }),
        );
        perf.set_active_backend("vulkan");

        // Started in Auto running Vulkan -> Vulkan needs no restart, GLES/CPU 2D do.
        assert!(!perf.graphics_api_needs_restart());
        perf.set_graphics_api(MobileGraphicsApi::Vulkan);
        assert!(!perf.graphics_api_needs_restart());
        perf.set_graphics_api(MobileGraphicsApi::Gl);
        assert!(perf.graphics_api_needs_restart());
        perf.set_graphics_api(MobileGraphicsApi::SoftwareCpu);
        assert!(perf.graphics_api_needs_restart());
        perf.set_graphics_api(MobileGraphicsApi::Auto);
        assert!(!perf.graphics_api_needs_restart());

        // Starting in GLES and switching to Auto requires restart (Auto tries Vulkan first).
        perf.set_graphics_api(MobileGraphicsApi::Gl);
        let perf_gl = MobilePerfState::load(dir.clone(), Box::new(|| {}), Box::new(|| {}));
        perf_gl.set_active_backend("gl");
        assert!(!perf_gl.graphics_api_needs_restart());
        perf_gl.set_graphics_api(MobileGraphicsApi::Auto);
        assert!(perf_gl.graphics_api_needs_restart());

        perf.trigger_restart_app();
        assert_eq!(restarts.load(Ordering::Relaxed), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
