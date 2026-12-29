//! The desktop shell: the left sidebar (icons and labels, like Mac Settings), the one-row top bar
//! (account tabs and status only), the dock beside the game, help guides, and the setup screen and
//! tour (first run, and again from Help).
//!
//! Phase 2 of `docs/DESIGN-BRIEF.md`. The game is drawn in whatever space the shell leaves; the
//! app reads that space from [`DesktopFrame::game_rect`] after every pass.

pub mod course;
pub mod dock;
pub mod help;
pub mod icons;
pub mod layout;
pub mod onboarding;
#[cfg(test)]
pub(crate) mod snapshots;
pub mod tour;

use crate::theme::{self, Palette, Radius, Space, Type};
use crate::{GrimliteUi, TabBarAction, TabDescriptor};
use egui::{Color32, Context, CornerRadius, Panel, Rect, Response, RichText, Sense, Stroke, Ui};
use crate::tools::scripts::farm;
use icons::Icon;

/// Height of the top bar (account tabs and status).
pub const TOP_BAR_HEIGHT: f32 = 44.0;
/// Sidebar width with labels.
pub const SIDEBAR_WIDTH: f32 = 208.0;
/// Sidebar width with icons only.
pub const SIDEBAR_COLLAPSED_WIDTH: f32 = 56.0;
/// Below this window width the sidebar shows icons only (not saved: it widens again when the
/// window does).
pub const AUTO_COLLAPSE_BELOW: f32 = 860.0;
/// Windows open this much larger than their old compact default size (the brief's
/// Comfortable spacing: "windows about 25% larger").
pub const WINDOW_SCALE: f32 = 1.25;
/// Smallest window the app allows, in points: the icons-only sidebar, a docked tool at its
/// narrowest and a usable strip of game beside it.
pub const MIN_WINDOW_SIZE: (f32, f32) = (820.0, 560.0);
/// Height of one sidebar row.
const ROW_H: f32 = 32.0;
/// Height of a section name in the sidebar list (labels on).
const CAPTION_H: f32 = 26.0;
/// Height of the rule that stands in for a section name (icons only).
const CAPTION_H_COLLAPSED: f32 = 14.0;
/// Where a row's icon starts, from the row's left edge. Sidebar and Settings menu rows share it,
/// so their icons form one column.
const ICON_X: f32 = 10.0;
/// Where a row's label starts, from the row's left edge: one edge for every row, icon or not.
const LABEL_X: f32 = 36.0;
/// The gap `theme::checkbox` leaves between its box and its label.
const CHECKBOX_GAP: f32 = 8.0;
/// The Settings menu's width: its longest row on one line, without growing over the game.
const SETTINGS_MENU_W: f32 = 340.0;
/// The sidebar footer's rows: Log in (logged out only) and Settings.
fn footer_height(logged_in: bool) -> f32 {
    let rows = if logged_in { 1.0 } else { 2.0 };
    rows * (ROW_H + 2.0) + Space::MD * 2.0 + 1.0
}

/// Height the sidebar needs to show every row at once, logged out (the most rows), from the
/// same sizes the sidebar draws with.
pub fn sidebar_full_height(collapsed: bool) -> f32 {
    let gap = Space::XXS;
    let caption = if collapsed { CAPTION_H_COLLAPSED } else { CAPTION_H };
    // Settings live in the footer's menu and the advanced tools are hidden until asked for.
    let listed = [Section::Play, Section::Tools];
    let rows = tools().filter(|t| listed.contains(&t.section)).count() as f32;
    TOP_BAR_HEIGHT
        + gap
        + listed.len() as f32 * (caption + gap)
        + rows * (ROW_H + gap)
        + footer_height(false)
}

/// The size the window opens at, in points, for a game stage of `stage` points on a screen
/// whose usable area (no menu bar, no Dock) is `usable` points.
///
/// Tall enough for every sidebar row, with the game at its own shape filling the rest, so the
/// first thing a new user sees is the whole sidebar and the whole game. On a smaller screen the
/// window takes the usable area and no more, and the sidebar scrolls (with a "More below" cue).
pub fn opening_window_size(
    stage: egui::Vec2,
    usable: egui::Vec2,
    saved_collapsed: bool,
) -> egui::Vec2 {
    let (min_w, min_h) = MIN_WINDOW_SIZE;
    let side = if saved_collapsed { SIDEBAR_COLLAPSED_WIDTH } else { SIDEBAR_WIDTH };
    let aspect = if stage.x > 0.0 && stage.y > 0.0 { stage.x / stage.y } else { 16.0 / 9.0 };
    let sidebar_h = sidebar_full_height(saved_collapsed);
    let tall = (TOP_BAR_HEIGHT + stage.y).max(sidebar_h);
    let wide = side + (tall - TOP_BAR_HEIGHT) * aspect;
    let w = wide.min(usable.x).max(min_w);
    // Narrowed by the screen: the game gets shorter, so the window need only fit it and the
    // sidebar.
    let h = (TOP_BAR_HEIGHT + (w - side) / aspect).max(sidebar_h).min(tall);
    egui::vec2(w, h.min(usable.y).max(min_h))
}

/// Whether the sidebar's tool list was taller than its space in the last pass (it scrolls).
pub fn sidebar_scrolls(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(sidebar_scrolls_id())).unwrap_or(false)
}

fn sidebar_scrolls_id() -> egui::Id {
    egui::Id::new("beastquest_sidebar_scrolls")
}

/// A fade from the sidebar's colour to clear over `h` points at the top or bottom of `rect`.
fn edge_fade(painter: &egui::Painter, rect: Rect, h: f32, top: bool) {
    let solid = Palette::BG_BASE;
    let clear = Color32::from_rgba_unmultiplied(solid.r(), solid.g(), solid.b(), 0);
    let band = if top {
        Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + h))
    } else {
        Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - h), rect.max)
    };
    let (upper, lower) = if top { (solid, clear) } else { (clear, solid) };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(band.left_top(), upper);
    mesh.colored_vertex(band.right_top(), upper);
    mesh.colored_vertex(band.left_bottom(), lower);
    mesh.colored_vertex(band.right_bottom(), lower);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(egui::Shape::mesh(mesh));
}

fn settings_menu_id() -> egui::Id {
    egui::Id::new("beastquest_settings_menu")
}

/// Where a tool sits in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Play,
    Tools,
    Advanced,
    Settings,
    /// Opened from a button in the top bar, so it has no sidebar row.
    TopBar,
    /// Footer, shown only while logged out.
    Account,
}

impl Section {
    fn caption(self) -> &'static str {
        match self {
            Self::Play => "Play",
            Self::Tools => "Tools",
            Self::Advanced => "Advanced",
            Self::Settings => "Settings",
            Self::TopBar | Self::Account => "",
        }
    }

    fn tour_target(self) -> Option<tour::Target> {
        match self {
            Self::Play => Some(tour::Target::Play),
            Self::Tools => Some(tour::Target::Tools),
            Self::Advanced => Some(tour::Target::Advanced),
            Self::Settings => Some(tour::Target::Settings),
            Self::TopBar | Self::Account => None,
        }
    }
}

/// A tool the sidebar opens. Every tool here docks beside the game by default.
pub(crate) struct ToolSpec {
    /// The id its window passes to `show_detached_window_sized_ex`.
    pub window_id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub icon: Icon,
    pub section: Section,
}

pub(crate) const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        window_id: "grimlite_bot_manager",
        label: "Farm",
        hint: "Pick a goal, run a ready-made script or make your own",
        icon: Icon::Bot,
        section: Section::Play,
    },
    ToolSpec {
        window_id: "beastquest_aio",
        label: "AIO Beast",
        hint: "Set your goals and see what is left and what to do first",
        icon: Icon::Paw,
        section: Section::Play,
    },
    ToolSpec {
        window_id: "beastquest_sense",
        label: "Beast Sense",
        hint: "How the run is going, what just happened, and what your quests still need",
        icon: Icon::Sense,
        section: Section::Play,
    },
    ToolSpec {
        window_id: "grimlite_maid",
        label: "Follower",
        hint: "Follow a player from map to map and fight alongside them",
        icon: Icon::Follower,
        section: Section::TopBar,
    },
    ToolSpec {
        window_id: "grimlite_smart_combat",
        label: "Smart Combat",
        hint: "Set which skills each class uses, and when",
        icon: Icon::Combat,
        section: Section::Play,
    },
    ToolSpec {
        window_id: "grimlite_fast_travel",
        label: "Fast Travel",
        hint: "Jump straight to a map, or unlock story maps",
        icon: Icon::Travel,
        section: Section::Tools,
    },
    ToolSpec {
        window_id: "grimlite_loaders",
        label: "Shop & Quest Loader",
        hint: "Open any shop or quest by its number, and list numbers from the game",
        icon: Icon::Loader,
        section: Section::Tools,
    },
    ToolSpec {
        window_id: "grimlite_logs",
        label: "Logs",
        hint: "See what the app, your bot and chat are doing",
        icon: Icon::Logs,
        section: Section::Advanced,
    },
    ToolSpec {
        window_id: "drop_filter_window",
        label: "Drop filter",
        hint: "Choose which drops to take and which to turn down, for every tab",
        icon: Icon::Filter,
        section: Section::Tools,
    },
    ToolSpec {
        window_id: "beastquest_gear_picker",
        label: "Gear Picker",
        hint: "Compare boosts on gear you own",
        icon: Icon::GearPicker,
        section: Section::Tools,
    },
    ToolSpec {
        window_id: "grimlite_cosmetics",
        label: "Cosmetics",
        hint: "Change how your character looks on your screen only",
        icon: Icon::Cosmetics,
        section: Section::Tools,
    },
    ToolSpec {
        window_id: "grimlite_packet_logger",
        label: "Packet Log",
        hint: "See messages passing between the game and the server",
        icon: Icon::PacketLog,
        section: Section::Advanced,
    },
    ToolSpec {
        window_id: "grimlite_packet_spammer",
        label: "Packet Sender",
        hint: "Send packets once or in a repeating queue",
        icon: Icon::PacketSend,
        section: Section::Advanced,
    },
    ToolSpec {
        window_id: "grimlite_packet_tamperer",
        label: "Packet Editor",
        hint: "Block or change packets as they pass through",
        icon: Icon::PacketEdit,
        section: Section::Advanced,
    },
    ToolSpec {
        window_id: "grimlite_plugin_manager",
        label: "Plugins",
        hint: "Add, load or remove plugins",
        icon: Icon::Plugins,
        section: Section::Advanced,
    },
    ToolSpec {
        window_id: "grimlite_options",
        label: "Game Options",
        hint: "Speed, visibility and comfort tweaks for the game",
        icon: Icon::GameOptions,
        section: Section::Play,
    },
    ToolSpec {
        window_id: "grimlite_hotkeys",
        label: "Hotkeys",
        hint: "Set keyboard shortcuts for game and BeastQuest actions",
        icon: Icon::Hotkeys,
        section: Section::Settings,
    },
    ToolSpec {
        window_id: "beastquest_performance",
        label: "Performance",
        hint: "Memory, FPS and speed settings for BeastQuest",
        icon: Icon::Performance,
        section: Section::Settings,
    },
    ToolSpec {
        window_id: "beastquest_privacy",
        label: "Proxy",
        hint: "Send game traffic through a SOCKS5 proxy to hide your IP",
        icon: Icon::Proxy,
        section: Section::Settings,
    },
    ToolSpec {
        window_id: "beastquest_ai_control",
        label: "AI Control",
        hint: "Let AI agents and script helpers control BeastQuest",
        icon: Icon::AiControl,
        section: Section::Settings,
    },
    ToolSpec {
        window_id: "grimlite_account_manager",
        label: "Log in",
        hint: "Saved accounts: fill the login form or sign in with one click",
        icon: Icon::Account,
        section: Section::Account,
    },
];

/// Settings (Proxy, AI Control, Accounts) sit above Advanced so the safety settings show
/// without scrolling at the normal window size; the packet tools are for experienced players.
const SECTIONS: [Section; 4] = [
    Section::Play,
    Section::Tools,
    Section::Settings,
    Section::Advanced,
];

fn tools() -> impl Iterator<Item = &'static ToolSpec> {
    crate::tools::tips::spec().into_iter().chain(TOOLS)
}

/// The panels an AI agent may open (`ui.open`), by name. Not Log in: the saved accounts show there.
fn agent_panels() -> impl Iterator<Item = (String, &'static str)> {
    tools()
        .filter(|t| t.section != Section::Account)
        .map(|t| (panel_name(t.label), t.window_id))
}

/// A sidebar label as a name: "Shop & Quest Loader" is `shop-quest-loader`.
fn panel_name(label: &str) -> String {
    label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase()
}

pub fn panel_names() -> Vec<String> {
    agent_panels().map(|(name, _)| name).collect()
}

fn requested_panel_id() -> egui::Id {
    egui::Id::new("beastquest_requested_panel")
}

/// Asks for the panel `name` (one of [`panel_names`]) on the shown tab. It opens on the next
/// pass, as a click in the sidebar opens it; one that is open stays open.
pub fn request_panel(ctx: &Context, name: &str) {
    if let Some((_, id)) = agent_panels().find(|(n, _)| n == name) {
        ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<&'static str>>(requested_panel_id()).push(id));
        ctx.request_repaint();
    }
}

/// The sidebar entry for window `id`, if it is one of the docking tools.
pub(crate) fn spec_for_window(id: &str) -> Option<&'static ToolSpec> {
    tools().find(|t| t.window_id == id)
}

/// Space the shell takes around the game, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromeInsets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
}

/// The shell's size before its first frame, for a window `window_width` points wide (so the
/// first picture of the game is already in the right place). Nothing is docked at start.
pub fn initial_chrome_insets(window_width: f32) -> ChromeInsets {
    ChromeInsets {
        left: sidebar_width(layout::store().state().sidebar_collapsed, window_width),
        top: TOP_BAR_HEIGHT,
        right: 0.0,
    }
}

fn sidebar_width(saved_collapsed: bool, window_width: f32) -> f32 {
    if saved_collapsed || window_width < AUTO_COLLAPSE_BELOW {
        SIDEBAR_COLLAPSED_WIDTH
    } else {
        SIDEBAR_WIDTH
    }
}

/// What one desktop pass produced.
pub struct DesktopFrame {
    /// What the account tabs asked for.
    pub action: TabBarAction,
    /// Where the game goes, in points (what the sidebar, top bar and dock left free).
    pub game_rect: Rect,
}

fn game_rect_id() -> egui::Id {
    egui::Id::new("beastquest_game_rect")
}

/// Where the game shows this pass (right of the sidebar, under the top bar, left of a docked
/// tool), once the shell has laid out. Tool code that covers the game (the proxy gate) uses it.
pub fn game_rect(ctx: &Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp::<Rect>(game_rect_id()))
}

impl GrimliteUi {
    /// The whole desktop UI for one pass: sidebar, top bar with the account tabs, dock, tool
    /// windows, guides and the tour. (Android keeps its own layout, `show_mobile`.)
    pub fn show_desktop(
        &mut self,
        ctx: &Context,
        root: &mut Ui,
        tabs: &[TabDescriptor],
        active_id: u64,
    ) -> DesktopFrame {
        if !self.theme_applied {
            theme::apply(ctx);
            self.theme_applied = true;
        }
        let snap = self.bot.player_snapshot();
        if snap.logged_in && self.tools.accounts.open {
            self.tools.accounts.open = false;
        }
        if snap.logged_in {
            self.sync_nav_map_cell_pad(&snap);
        }
        for id in ctx.data_mut(|d| d.remove_temp::<Vec<&'static str>>(requested_panel_id())).unwrap_or_default() {
            self.set_tool_open(id, true);
        }
        crate::tools::report::note_open_tabs(ctx, tabs.len());
        dock::begin_pass(ctx);
        onboarding::start_if_due(ctx);
        // Esc belongs to the setup screen or tour while one covers the window, before any tool
        // window can take it.
        let escape = onboarding::covers_window(ctx)
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));

        self.show_sidebar(ctx, root, snap.logged_in);
        let action = self.show_top_bar(ctx, root, tabs, active_id, &snap);
        let window_w = ctx.content_rect().width();
        if let Some(view) = dock::planned(ctx, window_w) {
            dock::show_column(root, &view);
        }
        let game_rect = root.available_rect_before_wrap();
        ctx.data_mut(|d| d.insert_temp(game_rect_id(), game_rect));

        self.show_windows(ctx);
        help::show(ctx);
        {
            let bot = &self.bot;
            let busy = || onboarding::Busy {
                bot: tabs.iter().any(|t| t.bot_running)
                    || bot.runner.is_running()
                    || bot.maid.is_running()
                    || bot.auto_attack.is_running(),
                scripts: self.tools.ai_control.bridge().map_or(0, |b| {
                    b.view().clients.iter().filter(|c| c.role == "script").count()
                }),
            };
            let mut store = onboarding::LiveStore {
                bridge: self.tools.ai_control.bridge(),
            };
            onboarding::show(ctx, &mut store, &busy, escape);
        }
        if course::is_open(ctx) {
            let signals = self.course_signals(ctx, &snap, tabs);
            course::show(ctx, &signals);
        }
        tour::show(ctx, escape);
        theme::paint_focus_ring(ctx);
        dock::end_pass(ctx);
        DesktopFrame { action, game_rect }
    }

    /// What the hands-on course looks at this pass (only gathered while it is open).
    fn course_signals(&self, ctx: &Context, snap: &grimlite_bot::state::PlayerSnapshot, tabs: &[TabDescriptor]) -> course::Signals {
        let open_tools: Vec<&'static str> = tools()
            .map(|t| t.window_id)
            .filter(|id| self.tool_open(id))
            .collect();
        // The proxy file is read only while the Proxy window is open (where it gets saved).
        let proxy_saved = open_tools.contains(&"beastquest_privacy")
            && matches!(grimlite_bot::privacy::saved_proxy(), grimlite_bot::privacy::SavedProxy::On(_));
        let (scripts_searched, script_previewed) = self.tools.scripts.course_view();
        let cfg = self.bot.runner.config();
        course::Signals {
            open_tools,
            logged_in: snap.logged_in,
            proxy_saved,
            scripts_searched,
            script_previewed,
            bot_running: tabs.iter().any(|t| t.bot_running) || self.bot.runner.is_running(),
            has_steps: !cfg.commands.is_empty(),
            has_drops: !cfg.drops.is_empty(),
            guide_open: help::guide_open(ctx),
            bot_stopped_after_running: false,
        }
    }

    fn tool_open(&self, id: &str) -> bool {
        match id {
            "grimlite_bot_manager" => self.show_bot_manager,
            // The old Scripts window is a page of Farm.
            "scripts_window" => self.show_bot_manager && self.tools.scripts.farm.page() == farm::Page::Library,
            "grimlite_maid" => self.tools.maid.open,
            "grimlite_smart_combat" => self.tools.smart_combat.open,
            "grimlite_fast_travel" => self.tools.travels.open,
            "grimlite_loaders" => self.tools.loaders.open,
            "grimlite_hotkeys" => self.tools.hotkeys.open,
            "grimlite_logs" => self.tools.logs.open,
            "grimlite_cosmetics" => self.tools.cosmetics.open,
            "beastquest_gear_picker" => self.tools.gear_picker.open,
            "beastquest_aio" => self.tools.aio.open,
            "beastquest_sense" => self.tools.sense.open,
            "beastquest_tips" => self.tools.tips.open,
            "drop_filter_window" => self.tools.scripts.drop_filter.open,
            "grimlite_packet_logger" => self.tools.packets.show_logger,
            "grimlite_packet_spammer" => self.tools.packets.show_spammer,
            "grimlite_packet_tamperer" => self.tools.packets.show_tamperer,
            "grimlite_plugin_manager" => self.tools.plugins.open,
            "grimlite_options" => self.game_options.open,
            "beastquest_performance" => self.tools.performance.open,
            "beastquest_privacy" => self.tools.privacy.open,
            "beastquest_ai_control" => self.tools.ai_control.open,
            "grimlite_account_manager" => self.tools.accounts.open,
            _ => false,
        }
    }

    fn set_tool_open(&mut self, id: &str, open: bool) {
        let flag = match id {
            "grimlite_bot_manager" => &mut self.show_bot_manager,
            "scripts_window" => {
                if open {
                    self.tools.scripts.farm.go(farm::Page::Library);
                }
                &mut self.show_bot_manager
            }
            "grimlite_maid" => &mut self.tools.maid.open,
            "grimlite_smart_combat" => &mut self.tools.smart_combat.open,
            "grimlite_fast_travel" => &mut self.tools.travels.open,
            "grimlite_loaders" => &mut self.tools.loaders.open,
            "grimlite_hotkeys" => &mut self.tools.hotkeys.open,
            "grimlite_logs" => &mut self.tools.logs.open,
            "grimlite_cosmetics" => &mut self.tools.cosmetics.open,
            "beastquest_gear_picker" => &mut self.tools.gear_picker.open,
            "beastquest_aio" => &mut self.tools.aio.open,
            "beastquest_sense" => &mut self.tools.sense.open,
            "beastquest_tips" if spec_for_window(id).is_some() => &mut self.tools.tips.open,
            "drop_filter_window" => &mut self.tools.scripts.drop_filter.open,
            "grimlite_packet_logger" => &mut self.tools.packets.show_logger,
            "grimlite_packet_spammer" => &mut self.tools.packets.show_spammer,
            "grimlite_packet_tamperer" => &mut self.tools.packets.show_tamperer,
            "grimlite_plugin_manager" => {
                // (Opening it rescans the plugins folder.)
                if self.tools.plugins.open != open {
                    self.tools.plugins.toggle_open();
                }
                return;
            }
            "grimlite_options" => &mut self.game_options.open,
            "beastquest_performance" => &mut self.tools.performance.open,
            "beastquest_privacy" => &mut self.tools.privacy.open,
            "beastquest_ai_control" => &mut self.tools.ai_control.open,
            "grimlite_account_manager" => &mut self.tools.accounts.open,
            _ => return,
        };
        *flag = open;
    }

    /// Shows or hides the advanced tools; hiding them closes any that are open.
    fn set_show_advanced(&mut self, show: bool) {
        layout::store().update(|s| s.show_advanced = show);
        if !show {
            for tool in TOOLS.iter().filter(|t| t.section == Section::Advanced) {
                self.set_tool_open(tool.window_id, false);
            }
        }
    }

    /// A sidebar click: opens the tool (the dock then closes the one it replaces), or closes it
    /// when it is open.
    fn sidebar_click(&mut self, id: &str) {
        self.set_tool_open(id, !self.tool_open(id));
    }

    fn show_sidebar(&mut self, ctx: &Context, root: &mut Ui, logged_in: bool) {
        let window_w = ctx.content_rect().width();
        let saved_collapsed = layout::store().state().sidebar_collapsed;
        let collapsed = sidebar_width(saved_collapsed, window_w) < SIDEBAR_WIDTH;
        let width = if collapsed {
            SIDEBAR_COLLAPSED_WIDTH
        } else {
            SIDEBAR_WIDTH
        };
        let touring = tour::is_running(ctx);
        let show_advanced = layout::store().state().show_advanced;
        let icon_tex = self.ensure_app_icon(ctx);

        Panel::left("beastquest_sidebar")
            .exact_size(width)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(Palette::BG_SURFACE))
            .show(root, |ui| {
                let full = ui.max_rect();
                ui.painter().line_segment(
                    [full.right_top(), full.right_bottom()],
                    Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_SUBTLE),
                );
                let pad = if collapsed { Space::SM } else { Space::MD };
                let inner = full.shrink2(egui::vec2(pad, 0.0));
                let mut ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                ui.spacing_mut().item_spacing = egui::vec2(0.0, crate::theme::Space::XXS);

                // Brand: the app icon and name, level with the top bar. Opens About.
                let (brand, brand_resp) = ui
                    .allocate_exact_size(egui::vec2(inner.width(), TOP_BAR_HEIGHT), Sense::click());
                let p = ui.painter();
                let icon_rect = Rect::from_center_size(
                    if collapsed {
                        brand.center()
                    } else {
                        egui::pos2(brand.left() + 8.0 + 11.0, brand.center().y)
                    },
                    egui::vec2(22.0, 22.0),
                );
                p.image(
                    icon_tex.id(),
                    icon_rect,
                    Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Palette::IMAGE,
                );
                if !collapsed {
                    p.text(
                        egui::pos2(icon_rect.right() + 10.0, brand.center().y),
                        egui::Align2::LEFT_CENTER,
                        "BeastQuest",
                        egui::FontId::proportional(Type::TITLE + 1.0),
                        if brand_resp.hovered() {
                            Palette::ACCENT_BRAND_HOVER
                        } else {
                            Palette::TEXT_TITLE
                        },
                    );
                }
                if brand_resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("About BeastQuest")
                    .clicked()
                {
                    self.about.open = !self.about.open;
                }

                // Hide or show the sidebar's labels. Not offered while the window forces icons only.
                if window_w >= AUTO_COLLAPSE_BELOW {
                    if collapsed {
                        // Centred on the rail like every row below it.
                        let shown = ui
                            .vertical_centered(|ui| {
                                crate::shell::icons::icon_button(ui, Icon::Sidebar, "Show the sidebar")
                            })
                            .inner;
                        if shown.clicked() {
                            layout::store().update(|s| s.sidebar_collapsed = false);
                        }
                    } else {
                        let rect = Rect::from_center_size(
                            egui::pos2(brand.right() - 12.0, brand.center().y),
                            egui::vec2(24.0, 24.0),
                        );
                        let mut corner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                        if crate::shell::icons::icon_button(&mut corner, Icon::Sidebar, "Hide the sidebar").clicked() {
                            layout::store().update(|s| s.sidebar_collapsed = true);
                        }
                    }
                }

                // Footer height is known up front so the tool list can scroll above it.
                let footer_h = footer_height(logged_in);
                let list_h = (ui.available_height() - footer_h).max(ROW_H);
                let mut clicked: Option<&'static str> = None;
                let tour_target = if touring { tour::current_target(ctx) } else { None };
                // While the list scrolls, its bar stays faintly visible (not only on hover).
                if sidebar_scrolls(ctx) {
                    ui.spacing_mut().scroll.dormant_handle_opacity = 0.5;
                }
                let list = egui::ScrollArea::vertical()
                    .id_salt("beastquest_sidebar_list")
                    .max_height(list_h)
                    .min_scrolled_height(list_h)
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .show(&mut ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, crate::theme::Space::XXS);
                        for section in SECTIONS {
                            // Settings live in the menu at the bottom. Advanced tools are opt in, but one
                            // that is open or that the course points at still gets its row.
                            let shown: Vec<&ToolSpec> = tools()
                                .filter(|t| t.section == section)
                                .filter(|t| {
                                    section != Section::Advanced
                                        || show_advanced
                                        || self.tool_open(t.window_id)
                                        || course::pointed_tool(ctx) == Some(t.window_id)
                                })
                                .collect();
                            if section == Section::Settings || shown.is_empty() {
                                continue;
                            }
                            let top = ui.cursor().min.y;
                            section_caption(ui, section.caption(), collapsed);
                            for tool in shown {
                                if tool.window_id == "beastquest_ai_control"
                                    && !self.tools.ai_control.available()
                                {
                                    continue;
                                }
                                let open = self.tool_open(tool.window_id);
                                let row = nav_row(ui, tool.icon, tool.label, tool.hint, open, collapsed);
                                if course::pointed_tool(ctx) == Some(tool.window_id) {
                                    // The course's "Show me where": ring the row and bring it into view.
                                    ui.painter().rect_stroke(
                                        row.rect,
                                        CornerRadius::same(Radius::CONTROL),
                                        Stroke::new(crate::theme::Line::EMPHASIS, Palette::ACCENT_BRAND),
                                        egui::StrokeKind::Inside,
                                    );
                                    row.scroll_to_me(None);
                                }
                                if row.clicked() {
                                    clicked = Some(tool.window_id);
                                }
                            }
                            if touring && let Some(target) = section.tour_target() {
                                let r = Rect::from_min_max(
                                    egui::pos2(full.left(), top),
                                    egui::pos2(full.right(), ui.cursor().min.y),
                                );
                                if tour_target == Some(target) {
                                    // Bring the section the tour talks about into view, and
                                    // highlight only the part that shows.
                                    ui.scroll_to_rect(r, None);
                                }
                                tour::record(ctx, target, r.intersect(ui.clip_rect()));
                            }
                        }
                    });
                // More tools below or above than fit: a fade at that edge, a faint scroll bar,
                // and a "More below" / "Back to top" chip that scrolls by a page.
                let view = list.inner_rect;
                let offset = list.state.offset.y;
                let content_h = list.content_size.y;
                let scrolls = content_h > view.height() + 1.0;
                ctx.data_mut(|d| d.insert_temp(sidebar_scrolls_id(), scrolls));
                let fade = 28.0;
                let more_below = offset + view.height() < content_h - 1.0;
                let more_above = offset > 1.0;
                if more_below {
                    edge_fade(ui.painter(), view, fade, false);
                }
                if more_above {
                    edge_fade(ui.painter(), view, fade, true);
                }
                let mut scroll_to = None;
                if more_below && scroll_chip(&ui, view, false, collapsed).clicked() {
                    let page = offset + view.height() - ROW_H;
                    scroll_to = Some(page.min(content_h - view.height()));
                }
                if more_above && scroll_chip(&ui, view, true, collapsed).clicked() {
                    scroll_to = Some(0.0);
                }
                if let Some(y) = scroll_to {
                    let mut state = list.state;
                    state.offset.y = y.max(0.0);
                    state.store(ctx, list.id);
                    ctx.request_repaint();
                }

                // Footer.
                let footer_top = full.bottom() - footer_h;
                ui.painter().line_segment(
                    [
                        egui::pos2(inner.left(), footer_top),
                        egui::pos2(inner.right(), footer_top),
                    ],
                    Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_SUBTLE),
                );
                let mut footer = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(Rect::from_min_max(
                            egui::pos2(inner.left(), footer_top + Space::MD),
                            inner.max,
                        ))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                footer.spacing_mut().item_spacing = egui::vec2(0.0, crate::theme::Space::XXS);
                if !logged_in {
                    for tool in TOOLS.iter().filter(|t| t.section == Section::Account) {
                        let open = self.tool_open(tool.window_id);
                        if nav_row(
                            &mut footer,
                            tool.icon,
                            tool.label,
                            tool.hint,
                            open,
                            collapsed,
                        )
                        .clicked()
                        {
                            clicked = Some(tool.window_id);
                        }
                    }
                }
                let menu_open = egui::Popup::is_id_open(ctx, settings_menu_id());
                let settings = nav_row(
                    &mut footer,
                    Icon::GameOptions,
                    "Settings",
                    "Hotkeys, performance, proxy, AI Control, help and about",
                    menu_open,
                    collapsed,
                );
                if touring {
                    for target in [tour::Target::Advanced, tour::Target::Settings, tour::Target::Help] {
                        tour::record(ctx, target, settings.rect);
                    }
                }
                if course::pointed_tool(ctx)
                    .and_then(spec_for_window)
                    .is_some_and(|t| t.section == Section::Settings)
                {
                    footer.painter().rect_stroke(
                        settings.rect,
                        CornerRadius::same(Radius::CONTROL),
                        Stroke::new(crate::theme::Line::EMPHASIS, Palette::ACCENT_BRAND),
                        egui::StrokeKind::Inside,
                    );
                }
                egui::Popup::menu(&settings)
                    .id(settings_menu_id())
                    .align(egui::RectAlign::RIGHT_END)
                    .gap(Space::SM)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_width(SETTINGS_MENU_W);
                        crate::theme::comfortable(ui);
                        ui.spacing_mut().item_spacing.y = Space::XXS;
                        for tool in TOOLS.iter().filter(|t| t.section == Section::Settings) {
                            if tool.window_id == "beastquest_ai_control" && !self.tools.ai_control.available() {
                                continue;
                            }
                            let open = self.tool_open(tool.window_id);
                            if nav_row(ui, tool.icon, tool.label, tool.hint, open, false).clicked() {
                                clicked = Some(tool.window_id);
                                ui.close();
                            }
                        }
                        ui.separator();
                        let mut advanced = show_advanced;
                        if menu_checkbox(ui, &mut advanced, "Show advanced tools")
                            .on_hover_text("Logs, Packet Log, Packet Sender, Packet Editor and Plugins, in the sidebar")
                            .changed()
                        {
                            self.set_show_advanced(advanced);
                        }
                        let mut icons_only = collapsed;
                        if menu_checkbox(ui, &mut icons_only, "Icons only").changed()
                            // Narrow window: labels come back when the window is wider.
                            && (icons_only || window_w >= AUTO_COLLAPSE_BELOW || saved_collapsed)
                        {
                            layout::store().update(|s| s.sidebar_collapsed = icons_only);
                        }
                        ui.separator();
                        section_caption(ui, "Help", false);
                        at_label_edge(ui, onboarding::entry_buttons);
                        onboarding::tour_next_toggle(ui, menu_checkbox);
                        at_label_edge(ui, |ui| {
                            if ui
                                .button("Report a problem")
                                .on_hover_text("Make a short report to post on our Discord or GitHub. Asks before it collects anything")
                                .clicked()
                            {
                                crate::tools::report::request(ctx);
                                ui.close();
                            }
                            crate::tools::discord::help_items(ui);
                        });
                        menu_note(ui, "Each tool's ? button opens its own short guide.");
                        ui.separator();
                        if crate::tools::discord::has_alerts(ctx) {
                            section_caption(ui, "Tools", false);
                            at_label_edge(ui, crate::tools::discord::tools_item);
                            ui.separator();
                        }
                        if nav_row(ui, Icon::About, "About", "Version, updates and credits", self.about.open, false)
                            .clicked()
                        {
                            self.about.open = !self.about.open;
                            ui.close();
                        }
                    });

                if let Some(id) = clicked {
                    self.sidebar_click(id);
                }
            });
    }

    fn show_top_bar(
        &mut self,
        ctx: &Context,
        root: &mut Ui,
        tabs: &[TabDescriptor],
        active_id: u64,
        snap: &grimlite_bot::state::PlayerSnapshot,
    ) -> TabBarAction {
        let mut action = TabBarAction::None;
        let touring = tour::is_running(ctx);
        Panel::top("beastquest_top_bar")
            .exact_size(TOP_BAR_HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(Palette::BG_BASE)
                    .inner_margin(crate::theme::Pad::BAR),
            )
            .show(root, |ui| {
                let full = ui.max_rect();
                ui.painter().line_segment(
                    [
                        egui::pos2(full.left() - 10.0, full.bottom()),
                        egui::pos2(full.right() + 10.0, full.bottom()),
                    ],
                    Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_SUBTLE),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = Space::SM;
                    let status_start = ui.cursor().max.x;
                    if snap.logged_in {
                        let h = Space::CONTROL_H;
                        ui.spacing_mut().interact_size.y = h;
                        self.show_nav_bank_button(ui, h);
                        top_bar_divider(ui);
                        self.show_nav_cell_pad_controls(ui, snap, h);
                        top_bar_divider(ui);
                        let maid_on = self.bot.maid.is_running();
                        let (toggle_maid, open_maid) =
                            theme::maid_split_pill(ui, maid_on, self.tools.maid.open, h);
                        if toggle_maid {
                            self.bot.maid.toggle(self.bot.clone());
                        }
                        if open_maid {
                            let open = self.tools.maid.open;
                            self.set_tool_open("grimlite_maid", !open);
                        }
                        self.show_nav_bot_toggles(ui, h);
                    } else {
                        // Empty state: says what will appear here.
                        ui.label(
                            RichText::new("Log in to use the bot and travel controls here")
                                .size(Type::CAPTION)
                                .color(Palette::TEXT_FAINT),
                        );
                    }
                    let status_end = ui.min_rect().left();
                    if touring {
                        tour::record(
                            ctx,
                            tour::Target::Status,
                            Rect::from_min_max(
                                egui::pos2(status_end - 4.0, full.top() + 4.0),
                                egui::pos2(status_start + 4.0, full.bottom() - 4.0),
                            ),
                        );
                    }
                    ui.add_space(Space::LG);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let left = ui.cursor().min.x;
                        egui::ScrollArea::horizontal()
                            .id_salt("beastquest_tabs_scroll")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = Space::XS;
                                account_tabs(ui, tabs, active_id, &mut action);
                            });
                        if touring {
                            let right = ui.min_rect().right();
                            tour::record(
                                ctx,
                                tour::Target::Tabs,
                                Rect::from_min_max(
                                    egui::pos2(left - 4.0, full.top() + 4.0),
                                    egui::pos2(right + 4.0, full.bottom() - 4.0),
                                ),
                            );
                        }
                    });
                });
            });
        action
    }
}

fn top_bar_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, 18.0), Sense::hover());
    ui.painter().line_segment(
        [rect.center_top(), rect.center_bottom()],
        Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_STRONG),
    );
}

/// The chip at the bottom (or top) edge of a sidebar list that scrolls: says there is more and
/// scrolls a page when clicked.
fn scroll_chip(ui: &Ui, view: Rect, top: bool, collapsed: bool) -> Response {
    let (text, icon) = if top {
        ("Back to top", Icon::ChevronUp)
    } else {
        ("More below", Icon::ChevronDown)
    };
    let size = if collapsed { egui::vec2(28.0, 20.0) } else { egui::vec2(104.0, 20.0) };
    let y = if top {
        view.top() + Space::XS + size.y / 2.0
    } else {
        view.bottom() - Space::XS - size.y / 2.0
    };
    let rect = Rect::from_center_size(egui::pos2(view.center().x, y), size);
    let id = ui.id().with(("beastquest_sidebar_chip", top));
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    let hovered = resp.hovered();
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(Radius::CONTROL),
        if hovered { Palette::BG_ELEVATED } else { Palette::BG_SURFACE },
        Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_STRONG),
        egui::StrokeKind::Inside,
    );
    let color = if hovered { Palette::TEXT_PRIMARY } else { Palette::TEXT_MUTED };
    if collapsed {
        icons::paint(p, rect, icon, color);
    } else {
        let icon_rect = Rect::from_center_size(
            egui::pos2(rect.left() + 14.0, rect.center().y),
            egui::vec2(16.0, 16.0),
        );
        icons::paint(p, icon_rect, icon, color);
        p.text(
            egui::pos2(icon_rect.right() + 4.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(Type::CAPTION),
            color,
        );
    }
    if collapsed { resp.on_hover_text(text) } else { resp }
}

fn section_caption(ui: &mut Ui, caption: &str, collapsed: bool) {
    if collapsed {
        // Icons only: a short rule between groups stands in for the name.
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), CAPTION_H_COLLAPSED),
            Sense::hover(),
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 10.0, rect.center().y),
                egui::pos2(rect.right() - 10.0, rect.center().y),
            ],
            Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_SUBTLE),
        );
        return;
    }
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), CAPTION_H), Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left() + 10.0, rect.bottom() - 6.0),
        egui::Align2::LEFT_BOTTOM,
        caption,
        egui::FontId::proportional(Type::CAPTION),
        Palette::TEXT_FAINT,
    );
}

/// One sidebar row: icon, label, hover and selected states, keyboard focus ring.
fn nav_row(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    hint: &str,
    selected: bool,
    collapsed: bool,
) -> Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), Sense::click());
    let hovered = resp.hovered();
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fill = if selected {
            Palette::ACCENT_SELECT
        } else if hovered {
            Palette::BG_BUTTON_HOVER
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            p.rect_filled(rect, CornerRadius::same(Radius::CONTROL), fill);
        }
        let icon_center = if collapsed {
            rect.center()
        } else {
            egui::pos2(rect.left() + ICON_X + icons::SIZE * 0.5, rect.center().y)
        };
        let icon_color = if selected {
            Palette::ACCENT_BRAND
        } else if hovered {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_MUTED
        };
        icons::paint(
            p,
            Rect::from_center_size(icon_center, egui::vec2(icons::SIZE, icons::SIZE)),
            icon,
            icon_color,
        );
        if !collapsed {
            p.text(
                egui::pos2(rect.left() + LABEL_X, rect.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(Type::BODY),
                if selected || hovered {
                    Palette::TEXT_TITLE
                } else {
                    Palette::TEXT_PRIMARY
                },
            );
        }
        // Keyboard focus: the one ring `theme::paint_focus_ring` draws for every control.
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if collapsed {
        resp.on_hover_text(label)
    } else {
        resp.on_hover_text(hint)
    }
}

/// A checkbox row in the Settings menu: its box sits in the icon column and its label at the
/// label edge, like every other row there.
pub(crate) fn menu_checkbox(ui: &mut Ui, checked: &mut bool, label: &str) -> Response {
    let mut job = egui::text::LayoutJob::default();
    RichText::new(label).append_to(&mut job, ui.style(), egui::FontSelection::Default, egui::Align::Center);
    if let Some(first) = job.sections.first_mut() {
        first.leading_space = (LABEL_X - ICON_X - icons::SIZE - CHECKBOX_GAP).max(0.0);
    }
    from_x(ui, ICON_X, |ui| theme::checkbox(ui, checked, job))
}

/// Lays out `add` starting `x` in from the left edge, no taller than what it adds (a horizontal
/// row would be a whole control tall, and the menu has to fit the smallest window).
fn from_x<R>(ui: &mut Ui, x: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut rect = ui.available_rect_before_wrap();
    rect.min.x += x;
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        add,
    )
    .inner
}

/// Plain buttons in the Settings menu, with their text at the label edge and the icon column
/// left empty.
fn at_label_edge<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = LABEL_X;
        add(ui)
    })
    .inner
}

/// A note in the Settings menu, starting at the label edge.
fn menu_note(ui: &mut Ui, text: &str) {
    from_x(ui, LABEL_X, |ui| {
        ui.add(
            egui::Label::new(RichText::new(text).size(Type::CAPTION).color(Palette::TEXT_MUTED)).wrap(),
        );
    });
}

/// The account tabs: one pill per game account, then a + button.
fn account_tabs(ui: &mut Ui, tabs: &[TabDescriptor], active_id: u64, action: &mut TabBarAction) {
    let can_close = tabs.len() > 1;
    let h = 30.0;
    for tab in tabs {
        let is_active = tab.id == active_id;
        let font = egui::FontId::proportional(Type::BODY);
        let text_color = if is_active {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_MUTED
        };
        let galley = ui
            .painter()
            .layout_no_wrap(tab.label.clone(), font, text_color);
        let lr_w = if tab.low_resource { 24.0 } else { 0.0 };
        let close_w = if can_close { 22.0 } else { 0.0 };
        let w = 12.0 + 10.0 + 8.0 + galley.size().x + lr_w + close_w + 10.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), Sense::click());
        let hovered = resp.hovered();
        let p = ui.painter();
        let fill = if is_active {
            Palette::BG_ELEVATED
        } else if hovered {
            Palette::BG_SURFACE
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(rect, CornerRadius::same(Radius::CONTROL), fill);
        if is_active {
            p.rect_stroke(
                rect,
                CornerRadius::same(Radius::CONTROL),
                Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_STRONG),
                egui::StrokeKind::Inside,
            );
        }
        // State dot: gray logged out, green logged in, gold ring while a bot runs.
        let dot = egui::pos2(rect.left() + 12.0 + 5.0, rect.center().y);
        if tab.bot_running {
            p.circle_stroke(dot, 4.5, Stroke::new(crate::theme::Line::FOCUS, Palette::WARNING));
            p.circle_filled(dot, 2.0, Palette::WARNING);
        } else {
            p.circle_filled(
                dot,
                4.0,
                if tab.logged_in {
                    Palette::SUCCESS
                } else {
                    Palette::TEXT_FAINT
                },
            );
        }
        let text_pos = egui::pos2(dot.x + 5.0 + 8.0, rect.center().y - galley.size().y * 0.5);
        let text_right = text_pos.x + galley.size().x;
        p.galley(text_pos, galley, text_color);
        if tab.low_resource {
            p.text(
                egui::pos2(text_right + 6.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "LR",
                egui::FontId::proportional(Type::CAPTION - 1.0),
                Palette::ACCENT_BRAND,
            );
        }
        let mut close_hit = false;
        if can_close {
            let x_rect = Rect::from_center_size(
                egui::pos2(rect.right() - 6.0 - 8.0, rect.center().y),
                egui::vec2(16.0, 16.0),
            );
            let pointer = resp.hover_pos();
            let over_x = pointer.is_some_and(|q| x_rect.expand(2.0).contains(q));
            if hovered || is_active {
                if over_x {
                    p.rect_filled(
                        x_rect.expand(2.0),
                        CornerRadius::same(Radius::SMALL),
                        Palette::BG_BUTTON_HOVER,
                    );
                }
                icons::paint(
                    p,
                    x_rect,
                    icons::Icon::Close,
                    if over_x {
                        Palette::TEXT_TITLE
                    } else {
                        Palette::TEXT_FAINT
                    },
                );
            }
            close_hit = resp.clicked()
                && resp
                    .interact_pointer_pos()
                    .is_some_and(|q| x_rect.expand(2.0).contains(q));
        }
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if tab.low_resource {
                "Right-click for options. LR: Low Resource Mode is on (the game picture is paused)."
            } else {
                "Right-click for options"
            });
        if close_hit {
            *action = TabBarAction::Close(tab.id);
        } else if resp.clicked() && !is_active {
            *action = TabBarAction::Switch(tab.id);
        }
        resp.context_menu(|ui| {
            crate::show_tab_context_menu(ui, tab, can_close, action);
        });
    }
    if icons::icon_button(ui, Icon::Plus, "Open another account in a new tab").clicked() {
        *action = TabBarAction::NewTab;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_unique_window_and_plain_words() {
        let mut ids: Vec<&str> = TOOLS.iter().map(|t| t.window_id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), TOOLS.len(), "two tools share a window id");
        for t in TOOLS {
            for s in [t.label, t.hint] {
                assert!(!s.contains('\u{2014}'), "em dash: {s}");
                let l = s.to_ascii_lowercase();
                assert!(!l.contains("grimoire") && !l.contains("grimlite"), "{s}");
            }
        }
    }

    /// A window's title is its sidebar label, so the row you click names the window you get.
    #[test]
    fn every_tool_window_is_titled_with_its_sidebar_label() {
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        let mut dirs = vec![src];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("mobile.rs") {
                    files.push(std::fs::read_to_string(p).unwrap());
                }
            }
        }
        let mut checked = 0;
        for t in TOOLS {
            let needle = format!("\"{}\",", t.window_id);
            for text in &files {
                for (i, _) in text.match_indices(&needle) {
                    let rest = text[i + needle.len()..].trim_start();
                    let Some(title) = rest.strip_prefix('"').and_then(|r| r.split('"').next()) else {
                        continue;
                    };
                    let from = (i.saturating_sub(120)..=i).find(|&j| text.is_char_boundary(j)).unwrap_or(i);
                    if text[from..i].contains("show_detached_window") {
                        assert_eq!(title, t.label, "window {} is titled {title:?}", t.window_id);
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked >= 14, "found the window titles ({checked})");
    }

    fn run(ctx: &Context, ui_state: &mut GrimliteUi, size: egui::Vec2) -> Rect {
        let tabs = [TabDescriptor {
            id: 1,
            label: "Account #1".into(),
            logged_in: false,
            account_known: false,
            bot_running: false,
            low_resource: false,
            low_memory: false,
        }];
        let mut game = Rect::NOTHING;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let c = ui.ctx().clone();
            game = ui_state.show_desktop(&c, ui, &tabs, 1).game_rect;
        });
        out.textures_delta.clear();
        game
    }

    #[test]
    fn an_agent_opens_every_panel_by_name_except_the_saved_accounts() {
        let _g = super::snapshots::lock();
        let names = panel_names();
        for name in ["farm", "game-options", "performance", "shop-quest-loader"] {
            assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
        }
        assert!(!names.iter().any(|n| n.contains("log-in") || n.contains("account")), "{names:?}");
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "two panels share a name");

        let size = egui::vec2(1400.0, 900.0);
        for (name, id) in agent_panels() {
            let ctx = Context::default();
            // (As in the app: AI Control shows only with its link.)
            let mut ui_state = GrimliteUi::new(grimlite_bot::Bot::new(), None, None)
                .with_control_bridge(std::sync::Arc::new(crate::ai_control::ControlBridge::new(
                    crate::ai_control::ControlView::default(),
                )));
            // Asked for twice: it opens and stays open.
            for _ in 0..2 {
                request_panel(&ctx, &name);
                let _ = run(&ctx, &mut ui_state, size);
                assert!(ui_state.tool_open(id), "{name}");
            }
        }
        let ctx = Context::default();
        let mut ui_state = GrimliteUi::new(grimlite_bot::Bot::new(), None, None);
        for name in ["log-in", "grimlite_account_manager", "nothing"] {
            request_panel(&ctx, name);
            let _ = run(&ctx, &mut ui_state, size);
            assert!(!tools().any(|t| ui_state.tool_open(t.window_id)), "{name} opens nothing");
        }
        // Two asked for before a frame: both are opened (docked, the later one takes the column).
        dock::set_floating("grimlite_hotkeys", true);
        dock::set_floating("grimlite_fast_travel", true);
        request_panel(&ctx, "hotkeys");
        request_panel(&ctx, "fast-travel");
        let _ = run(&ctx, &mut ui_state, size);
        assert!(ui_state.tool_open("grimlite_hotkeys") && ui_state.tool_open("grimlite_fast_travel"));
        dock::set_floating("grimlite_hotkeys", false);
        dock::set_floating("grimlite_fast_travel", false);
    }

    /// A docked tool taller than the column scrolls; egui grows a `Ui` limit to fit what was
    /// drawn, so the check must use the height the tool was given.
    #[test]
    fn a_docked_tool_taller_than_the_column_scrolls() {
        let _g = super::snapshots::lock();
        let ctx = Context::default();
        let mut ui_state = GrimliteUi::new(grimlite_bot::Bot::new(), None, None);
        let size = egui::vec2(1400.0, 260.0);
        let id = "drop_filter_window";
        dock::set_floating(id, false);
        ui_state.sidebar_click(id);
        for _ in 0..3 {
            let _ = run(&ctx, &mut ui_state, size);
        }
        let scroll = egui::Id::new(id).with("dock_scroll");
        assert_eq!(ctx.data(|d| d.get_temp::<bool>(scroll)), Some(true));
    }

    /// The game gets the space the sidebar, top bar and dock leave; a docked tool takes a column
    /// on the right, a popped-out one floats and gives the column back.
    #[test]
    fn docked_tools_take_a_column_and_pop_out_to_float() {
        // Changes the shared layout, like the picture tests.
        let _g = super::snapshots::lock();
        let ctx = Context::default();
        let mut ui_state = GrimliteUi::new(grimlite_bot::Bot::new(), None, None);
        let size = egui::vec2(1400.0, 900.0);
        let id = "grimlite_hotkeys";
        dock::set_floating(id, false);

        let game = run(&ctx, &mut ui_state, size);
        assert_eq!(game.left(), SIDEBAR_WIDTH);
        assert_eq!(game.top(), TOP_BAR_HEIGHT);
        assert_eq!(
            game.right(),
            size.x,
            "nothing docked: the game runs to the edge"
        );

        ui_state.sidebar_click(id);
        assert!(ui_state.tool_open(id));
        let game = run(&ctx, &mut ui_state, size);
        let docked_w = size.x - game.right();
        let expected = layout::clamp_dock_width(335.0 * WINDOW_SCALE, size.x);
        assert!(
            (docked_w - expected).abs() < 1.0,
            "dock column should be the tool's width ({expected}), got {docked_w}"
        );
        assert!(
            ctx.memory(|m| m.area_rect(egui::Id::new(id))).is_none(),
            "a docked tool draws no floating window"
        );

        // One tool at a time: opening another closes the one before, whichever draws first.
        let other = "grimlite_fast_travel";
        dock::set_floating(other, false);
        ui_state.sidebar_click(other);
        for (opened, closed) in [(other, id), (id, other), (other, id)] {
            if !ui_state.tool_open(opened) {
                ui_state.sidebar_click(opened);
            }
            for _ in 0..2 {
                let _ = run(&ctx, &mut ui_state, size);
                assert!(ui_state.tool_open(opened), "{opened} stays open");
                assert!(!ui_state.tool_open(closed), "{closed} closes");
                assert!(dock::with_registry(&ctx, |r| {
                    r.entries.len() == 1 && r.active == Some(egui::Id::new(opened))
                }));
            }
        }

        // A popped-out tool floats beside the docked one, and takes the column when docked again.
        dock::set_floating(id, true);
        ui_state.sidebar_click(id);
        let _ = run(&ctx, &mut ui_state, size);
        assert!(ui_state.tool_open(id) && ui_state.tool_open(other));
        dock::set_floating(id, false);
        let _ = run(&ctx, &mut ui_state, size);
        let _ = run(&ctx, &mut ui_state, size);
        assert!(ui_state.tool_open(id) && !ui_state.tool_open(other));

        ui_state.sidebar_click(id);
        assert!(!ui_state.tool_open(id), "a click on the open tool closes it");
        let game = run(&ctx, &mut ui_state, size);
        assert_eq!(
            game.right(),
            size.x,
            "closing every docked tool gives the space back"
        );

        // Popped out: a floating window, and the game keeps its full width.
        dock::set_floating(id, true);
        ui_state.set_tool_open(id, true);
        let game = run(&ctx, &mut ui_state, size);
        let _ = run(&ctx, &mut ui_state, size);
        assert_eq!(game.right(), size.x);
        assert!(ctx.memory(|m| m.area_rect(egui::Id::new(id))).is_some());
        dock::set_floating(id, false);
    }

    #[test]
    fn sidebar_narrows_in_small_windows_and_when_saved() {
        assert_eq!(sidebar_width(false, 1400.0), SIDEBAR_WIDTH);
        assert_eq!(sidebar_width(true, 1400.0), SIDEBAR_COLLAPSED_WIDTH);
        assert_eq!(sidebar_width(false, 700.0), SIDEBAR_COLLAPSED_WIDTH);
    }

    /// AQW's stage, in points.
    const STAGE: egui::Vec2 = egui::vec2(960.0, 550.0);

    /// Draws a logged-out window (a first launch) of `size` and returns it.
    fn first_launch(size: egui::Vec2) -> snapshots::Shot {
        snapshots::reset_layout();
        let mut shot = snapshots::Shot::new(snapshots::Fixture::new(false), size);
        shot.passes(4);
        shot
    }

    #[test]
    fn a_first_launch_shows_the_whole_sidebar_and_the_whole_game() {
        let _g = snapshots::lock();
        // A 1920 x 1080 display without the menu bar and Dock.
        let size = opening_window_size(STAGE, egui::vec2(1920.0, 1012.0), false);
        assert!(size.y >= sidebar_full_height(false), "{size:?}");
        let shot = first_launch(size);
        assert!(!sidebar_scrolls(&shot.ctx), "every sidebar row shows at {size:?}");
        let game = shot.game_rect;
        assert!(
            game.width() >= STAGE.x - 0.5 && game.height() >= STAGE.y - 0.5,
            "the game shows at full size or larger: {game:?} in {size:?}"
        );
        assert!(game.left() >= SIDEBAR_WIDTH - 0.5, "labels are on: {game:?}");
        let text = snapshots::drawn_text(shot.last_output()).join("\n");
        assert!(text.contains("Settings") && !text.contains("Packet Log"), "one Settings row, advanced tools hidden: {text}");
        assert!(!text.contains("More below"), "nothing to scroll to");
    }

    #[test]
    fn on_a_small_screen_the_window_fits_it_and_the_sidebar_says_it_scrolls() {
        let _g = snapshots::lock();
        // A 1280 x 800 display without the menu bar and Dock.
        let usable = egui::vec2(1280.0, 720.0);
        let size = opening_window_size(STAGE, usable, false);
        assert!(size.x <= usable.x && size.y <= usable.y, "never past the screen: {size:?}");
        assert!(!sidebar_scrolls(&first_launch(size).ctx), "the short sidebar fits {size:?}");
        let size = egui::vec2(1280.0, 420.0);
        let shot = first_launch(size);
        assert!(sidebar_scrolls(&shot.ctx), "the sidebar is taller than {size:?}");
        let text = snapshots::drawn_text(shot.last_output()).join("\n");
        assert!(text.contains("More below"), "the cue shows: {text}");
    }

    #[test]
    fn more_below_scrolls_the_sidebar() {
        let _g = snapshots::lock();
        let size = egui::vec2(1280.0, 420.0);
        let mut shot = first_launch(size);
        let text = |shot: &snapshots::Shot| snapshots::drawn_text(shot.last_output()).join("\n");
        assert!(text(&shot).contains("More below") && !text(&shot).contains("Back to top"));
        // The chip sits centred over the bottom of the list, just above the footer.
        let at = egui::pos2(SIDEBAR_WIDTH / 2.0, size.y - footer_height(false) - Space::XS - 10.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        shot.pass(vec![egui::Event::PointerMoved(at)]);
        shot.pass(vec![button(true)]);
        shot.pass(vec![button(false)]);
        shot.passes(20);
        assert!(text(&shot).contains("Back to top"), "the list scrolled: {}", text(&shot));
    }

    /// The height the window opens at is the sidebar's real height: every row fits at it, and
    /// ten points less already hides one.
    #[test]
    fn the_sidebar_height_matches_what_the_sidebar_draws() {
        let _g = snapshots::lock();
        let full = sidebar_full_height(false);
        assert!(!sidebar_scrolls(&first_launch(egui::vec2(1400.0, full)).ctx), "fits at {full}");
        assert!(sidebar_scrolls(&first_launch(egui::vec2(1400.0, full - 10.0)).ctx), "hides a row below {full}");
    }

    #[test]
    fn the_opening_size_never_passes_the_screen() {
        for (w, h) in [(3000.0, 2000.0), (1920.0, 1012.0), (1470.0, 860.0), (1280.0, 720.0), (1024.0, 700.0), (900.0, 600.0)] {
            let usable = egui::vec2(w, h);
            for collapsed in [false, true] {
                let size = opening_window_size(STAGE, usable, collapsed);
                assert!(size.x <= w && size.y <= h, "{size:?} on {usable:?}");
                assert!(size.x >= MIN_WINDOW_SIZE.0 && size.y >= MIN_WINDOW_SIZE.1, "{size:?}");
            }
        }
        // A screen smaller than the app's minimum: the minimum wins (the system then limits it).
        let tiny = opening_window_size(STAGE, egui::vec2(640.0, 480.0), false);
        assert_eq!(tiny, egui::vec2(MIN_WINDOW_SIZE.0, MIN_WINDOW_SIZE.1));
    }
}
