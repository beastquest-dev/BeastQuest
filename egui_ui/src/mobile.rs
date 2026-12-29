//! Mobile left-side icon toolbar, collapsible rail handle, and touch-friendly flyout popovers.
//!
//! Replaces the desktop top text navbar + separate tab strip on mobile/Android with a single
//! thumb-friendly vertical icon dock on the left edge (`MOBILE_RAIL_WIDTH`), giving the 16:9 AQW
//! canvas 100% of the vertical screen height while keeping Accounts, Farm, Maid, Quick
//! Controls (Start/Stop, Cell/Pad Jump, Bank), 1-Tap Auto Attack, Tools, Options, Logs, and About
//! accessible in one tap.

use crate::theme::{self, Palette};
use crate::{GrimliteUi, PADS, TabBarAction, TabDescriptor};
use egui::{
    Align, Align2, Color32, Context, CornerRadius, FontId, Frame, Id, Layout, Margin, Order, Panel,
    Pos2, Rect, Response, RichText, ScrollArea, Sense, Shadow, Shape, Stroke, StrokeKind, Ui, pos2,
    vec2,
};
use grimlite_bot::host::FlashArg;

/// Width of the mobile left icon toolbar in logical points (excluding any hardware cutout inset).
pub const MOBILE_RAIL_WIDTH: f32 = 74.0;

/// Key in `egui::Context::data` storing the available canvas rect to the right of the mobile rail.
pub(crate) const MOBILE_CONSTRAIN_RECT_KEY: &str = "grimlite_mobile_constrain_rect";

const ICON_BTN_SIZE: egui::Vec2 = vec2(58.0, 40.0);
const BRAND_BTN_SIZE: egui::Vec2 = vec2(58.0, 36.0);
const COLLAPSE_BTN_SIZE: egui::Vec2 = vec2(58.0, 24.0);

/// Popover flyout anchored immediately to the right of the mobile icon rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MobileFlyout {
    Accounts,
    QuickActions,
    Tools,
    Plugins,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MobileIcon {
    Accounts,
    Bot,
    Maid,
    Quick,
    Tools,
    Plugins,
    Sliders,
    CollapseLeft,
}

#[derive(Clone, Copy)]
enum ButtonTone {
    /// Normal surface button; highlighted in cyan when its window/flyout is `open`.
    Standard { open: bool },
}

impl GrimliteUi {
    /// Renders the mobile left-side icon toolbar, active flyout popover, and open tool windows.
    pub fn show_mobile(
        &mut self,
        ctx: &Context,
        egui_ui: &mut Ui,
        tabs: &[TabDescriptor],
        active_id: u64,
        rail_collapsed: &mut bool,
    ) -> TabBarAction {
        if !self.theme_applied {
            theme::apply(ctx);
            self.theme_applied = true;
        }

        // Keep cell list synced whenever the player enters a new map even while popovers are closed.
        // Borrow under a short read lock instead of cloning `PlayerSnapshot` strings every frame.
        let mut logged_in = false;
        let mut refresh_cells = false;
        let mut refresh_pads = false;
        self.bot.read_player(|snap| {
            logged_in = snap.logged_in;
            if snap.logged_in && self.tools.accounts.open {
                self.tools.accounts.open = false;
            }
            if snap.logged_in && !snap.map.is_empty() && snap.map != self.last_map_name {
                self.last_map_name.clone_from(&snap.map);
                self.last_cell_name.clone_from(&snap.cell);
                self.last_pad_name.clone_from(&snap.pad);
                if !snap.cell.is_empty() {
                    self.jump_cell.clone_from(&snap.cell);
                }
                if !snap.pad.is_empty() {
                    self.jump_pad.clone_from(&snap.pad);
                }
                refresh_cells = true;
            } else if snap.logged_in && !snap.cell.is_empty() && snap.cell != self.last_cell_name {
                self.last_cell_name.clone_from(&snap.cell);
                self.last_pad_name.clone_from(&snap.pad);
                if !snap.cell.is_empty() {
                    self.jump_cell.clone_from(&snap.cell);
                }
                if !snap.pad.is_empty() {
                    self.jump_pad.clone_from(&snap.pad);
                }
                refresh_pads = true;
            } else if snap.logged_in && !snap.pad.is_empty() && snap.pad != self.last_pad_name {
                self.last_pad_name.clone_from(&snap.pad);
                self.jump_pad.clone_from(&snap.pad);
            }
        });
        if refresh_cells {
            self.bot.refresh_map_cells();
        } else if refresh_pads {
            self.bot.refresh_available_pads();
        }

        let screen = ctx.content_rect();
        let left_offset = if *rail_collapsed {
            self.mobile_left_inset
        } else {
            self.effective_mobile_rail_width()
        };
        let constrain_rect = Rect::from_min_max(
            pos2((screen.left() + left_offset + 6.0).min(screen.right()), screen.top() + 6.0),
            pos2(screen.right() - 6.0, (screen.bottom() - 6.0).max(screen.top() + 60.0)),
        );
        ctx.data_mut(|d| {
            d.insert_temp(Id::new(MOBILE_CONSTRAIN_RECT_KEY), constrain_rect);
        });

        let mut tab_action = TabBarAction::None;

        if *rail_collapsed {
            self.mobile_flyout = None;
            let any_active = self.bot.runner.is_running()
                || self.bot.auto_attack.is_running()
                || self.bot.maid.is_running()
                || tabs.iter().any(|t| t.bot_running);
            show_collapsed_handle(ctx, any_active, self.mobile_left_inset, rail_collapsed);
        } else {
            self.render_left_icon_rail(ctx, egui_ui, tabs, logged_in, rail_collapsed);
            if let Some(flyout) = self.mobile_flyout {
                let snap = self.bot.player_snapshot();
                tab_action = self.render_mobile_flyout(ctx, flyout, tabs, active_id, &snap);
            }
        }

        let hotkey_effects = self.tools.show(ctx);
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
        crate::updater::show_update_dialog(ctx, &self.updater);
        crate::text_menu::show(ctx);

        if let Some(ref perf) = self.mobile_perf
            && perf.show_fps()
        {
            let fps = perf.rendered_fps();
            let backend = perf.active_backend();
            let color = if fps >= 27.0 {
                Palette::SUCCESS
            } else if fps >= 18.0 {
                Palette::WARNING
            } else {
                Palette::DANGER
            };
            let label = if backend.is_empty() {
                format!("{fps:.1} FPS")
            } else {
                format!("{fps:.1} FPS · {}", backend.to_ascii_uppercase())
            };
            egui::Area::new(Id::new("grimlite_mobile_fps_badge"))
                .order(Order::Foreground)
                .interactable(false)
                .anchor(Align2::RIGHT_TOP, vec2(-8.0, 6.0))
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(12, 15, 22, 195))
                        .stroke(Stroke::new(1.0, Palette::BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(7, 3))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(label)
                                    .monospace()
                                    .size(11.0)
                                    .strong()
                                    .color(color),
                            );
                        });
                });
        }

        if tab_action == TabBarAction::None {
            let launches = self.take_pending_launches();
            if !launches.is_empty() {
                tab_action = TabBarAction::LaunchAccounts(launches);
            }
        }

        tab_action
    }

    fn toggle_flyout(&mut self, target: MobileFlyout) {
        if self.mobile_flyout == Some(target) {
            self.mobile_flyout = None;
        } else {
            self.mobile_flyout = Some(target);
        }
    }

    fn render_left_icon_rail(
        &mut self,
        ctx: &Context,
        egui_ui: &mut Ui,
        tabs: &[TabDescriptor],
        logged_in: bool,
        rail_collapsed: &mut bool,
    ) {
        let icon_tex_id = self.ensure_app_icon(ctx).id();
        let safe_left = self.mobile_left_inset.max(0.0);
        let total_rail_w = MOBILE_RAIL_WIDTH + safe_left;

        Panel::left("grimlite_mobile_rail")
            .exact_size(total_rail_w)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(Color32::from_rgb(13, 16, 24))
                    .inner_margin(Margin {
                        left: 8,
                        right: 8,
                        top: 8,
                        bottom: 8,
                    }),
            )
            .show(egui_ui, |ui| {
                // Crisp subtle right border separating sidebar dock from game stage
                let panel_rect = ui.max_rect().expand2(vec2(8.0, 8.0));
                ui.painter().line_segment(
                    [
                        pos2(panel_rect.right(), panel_rect.top()),
                        pos2(panel_rect.right(), panel_rect.bottom()),
                    ],
                    Stroke::new(1.0, Color32::from_rgb(36, 43, 60)),
                );

                let max_rect = ui.max_rect();
                let inner_rect = Rect::from_min_max(
                    pos2(
                        (max_rect.left() + safe_left).min(max_rect.right()),
                        max_rect.top(),
                    ),
                    max_rect.max,
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(inner_rect), |ui| {
                    let avail_h = ui.available_height();
                    if avail_h >= 405.0 {
                        ui.vertical_centered(|ui| {
                            self.draw_rail_top_items(ui, tabs, logged_in);
                        });
                        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            self.draw_rail_bottom_items(ui, icon_tex_id, rail_collapsed, true);
                        });
                    } else {
                        ScrollArea::vertical()
                            .id_salt("grimlite_mobile_rail_scroll")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    self.draw_rail_top_items(ui, tabs, logged_in);
                                    ui.add_space(6.0);
                                    self.draw_rail_bottom_items(
                                        ui,
                                        icon_tex_id,
                                        rail_collapsed,
                                        false,
                                    );
                                });
                            });
                    }
                });
            });
    }

    fn draw_rail_top_items(
        &mut self,
        ui: &mut Ui,
        tabs: &[TabDescriptor],
        logged_in: bool,
    ) {
        let bot_running = self.bot.runner.is_running();
        let maid_running = self.bot.maid.is_running();
        let aa_running = self.bot.auto_attack.is_running();
        let any_tab_busy = tabs.iter().any(|t| t.bot_running);
        let any_tab_logged = logged_in || tabs.iter().any(|t| t.logged_in);
        let opts_active = self.bot.options.any_gameplay_active();
        let tools_open = self.mobile_flyout == Some(MobileFlyout::Tools)
            || self.tools.travels.open
            || self.tools.loaders.open
            || self.tools.hotkeys.open
            || self.tools.floating_keys.open
            || self.tools.cosmetics.open
            || self.tools.smart_combat.open
            || self.tools.logs.open
            || self.tools.packets.show_logger
            || self.tools.packets.show_spammer
            || self.tools.packets.show_tamperer;
        let plugins_open =
            self.mobile_flyout == Some(MobileFlyout::Plugins) || self.tools.plugins.has_open_window();

        ui.spacing_mut().item_spacing.y = 4.0;

        // 1. Accounts (Multi-account switcher + New Tab)
        let acc_dot = if any_tab_busy {
            Some(Palette::WARNING)
        } else if any_tab_logged {
            Some(Palette::SUCCESS)
        } else {
            None
        };
        let badge = (tabs.len() > 1).then_some(tabs.len());
        if rail_icon_button(
            ui,
            MobileIcon::Accounts,
            "Tabs",
            ButtonTone::Standard {
                open: self.mobile_flyout == Some(MobileFlyout::Accounts)
                    || self.tools.accounts.open,
            },
            acc_dot,
            badge,
            "Accounts & Tabs",
        )
        .clicked()
        {
            self.toggle_flyout(MobileFlyout::Accounts);
        }

        // 2. Quick Controls (Start/Stop Bot & Maid, Cell/Pad Jump, Bank)
        let quick_dot = (bot_running || maid_running || aa_running).then_some(Palette::SUCCESS);
        if rail_icon_button(
            ui,
            MobileIcon::Quick,
            "Quick",
            ButtonTone::Standard {
                open: self.mobile_flyout == Some(MobileFlyout::QuickActions),
            },
            quick_dot,
            None,
            "Quick Controls, Cell Jump & Bank",
        )
        .clicked()
        {
            self.toggle_flyout(MobileFlyout::QuickActions);
        }

        rail_divider(ui);

        // Main menu order: Farm, Tools (incl. Logs & Packets), Plugins, Options, Maid

        // 3. Farm
        if rail_icon_button(
            ui,
            MobileIcon::Bot,
            "Farm",
            ButtonTone::Standard {
                open: self.show_bot_manager,
            },
            bot_running.then_some(Palette::SUCCESS),
            None,
            "Farm",
        )
        .clicked()
        {
            self.mobile_flyout = None;
            self.show_bot_manager = !self.show_bot_manager;
        }

        // 4. Tools Menu (Fast Travel, Loaders, Hotkeys, Floating Keys, Cosmetics, Logs, Packets)
        if rail_icon_button(
            ui,
            MobileIcon::Tools,
            "Tools",
            ButtonTone::Standard { open: tools_open },
            None,
            None,
            "Tools",
        )
        .clicked()
        {
            self.toggle_flyout(MobileFlyout::Tools);
        }

        // 5. Plugins Menu (Plugin Manager & loaded Lua plugin windows)
        if rail_icon_button(
            ui,
            MobileIcon::Plugins,
            "Plugins",
            ButtonTone::Standard { open: plugins_open },
            None,
            None,
            "Plugins",
        )
        .clicked()
        {
            self.toggle_flyout(MobileFlyout::Plugins);
        }

        // 6. Game Options (FPS, Walk Speed, Lag Killer, Hide Players, Disable FX)
        if rail_icon_button(
            ui,
            MobileIcon::Sliders,
            "Options",
            ButtonTone::Standard {
                open: self.game_options.open,
            },
            opts_active.then_some(Palette::BORDER_FOCUS),
            None,
            "Game Options",
        )
        .clicked()
        {
            self.mobile_flyout = None;
            self.game_options.open = !self.game_options.open;
        }

        // 7. Maid Remake
        if rail_icon_button(
            ui,
            MobileIcon::Maid,
            "Maid",
            ButtonTone::Standard {
                open: self.tools.maid.open,
            },
            maid_running.then_some(Palette::SUCCESS),
            None,
            "Maid Remake",
        )
        .clicked()
        {
            self.mobile_flyout = None;
            self.tools.maid.open = !self.tools.maid.open;
        }
    }

    fn draw_rail_bottom_items(
        &mut self,
        ui: &mut Ui,
        icon_tex_id: egui::TextureId,
        rail_collapsed: &mut bool,
        reverse: bool,
    ) {
        if reverse {
            if rail_collapse_button(ui).clicked() {
                *rail_collapsed = true;
                self.mobile_flyout = None;
            }
            if rail_brand_button(ui, icon_tex_id, self.about.open).clicked() {
                self.mobile_flyout = None;
                self.about.open = !self.about.open;
            }
        } else {
            if rail_brand_button(ui, icon_tex_id, self.about.open).clicked() {
                self.mobile_flyout = None;
                self.about.open = !self.about.open;
            }
            if rail_collapse_button(ui).clicked() {
                *rail_collapsed = true;
                self.mobile_flyout = None;
            }
        }
    }

    fn render_mobile_flyout(
        &mut self,
        ctx: &Context,
        flyout: MobileFlyout,
        tabs: &[TabDescriptor],
        active_id: u64,
        snap: &grimlite_bot::state::PlayerSnapshot,
    ) -> TabBarAction {
        let mut tab_action = TabBarAction::None;
        let anchor_y: f32 = match flyout {
            MobileFlyout::Accounts => 8.0,
            MobileFlyout::QuickActions => 52.0,
            MobileFlyout::Tools => 148.0,
            MobileFlyout::Plugins => 192.0,
        };
        let screen = ctx.content_rect();
        let max_y = (screen.bottom() - 230.0).max(8.0);
        let pos = pos2(self.effective_mobile_rail_width() + 8.0, anchor_y.min(max_y));

        let win_id = match flyout {
            MobileFlyout::Accounts => "grimlite_flyout_accounts",
            MobileFlyout::QuickActions => "grimlite_flyout_quick",
            MobileFlyout::Tools => "grimlite_flyout_tools",
            MobileFlyout::Plugins => "grimlite_flyout_plugins",
        };

        let frame = Frame::new()
            .fill(Palette::BG_BASE)
            .stroke(Stroke::new(1.0, Palette::BORDER_CONTROL))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 10))
            .shadow(Shadow {
                offset: [0, 6],
                blur: 20,
                spread: 0,
                color: Color32::from_black_alpha(175),
            });

        let mut close_flyout = false;
        let mut combo_open_now = false;
        let inner = egui::Window::new(win_id)
            .id(Id::new(win_id))
            .title_bar(false)
            .resizable(false)
            .movable(false)
            .collapsible(false)
            .order(Order::Foreground)
            .fixed_pos(pos)
            .frame(frame)
            .show(ctx, |ui| {
                if theme::consume_esc_if_focused(ui) {
                    close_flyout = true;
                }
                match flyout {
                MobileFlyout::Accounts => {
                    ui.set_width(214.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Accounts")
                                .size(12.5)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} open", tabs.len()))
                                    .size(11.0)
                                    .color(Palette::TEXT_MUTED),
                            );
                        });
                    });
                    ui.add_space(4.0);

                    let can_close = tabs.len() > 1;
                    ScrollArea::vertical()
                        .id_salt("grimlite_mobile_accounts_scroll")
                        .max_height(210.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            for (idx, tab) in tabs.iter().enumerate() {
                                let is_active = tab.id == active_id;
                                let fill = if is_active {
                                    Palette::ACCENT_SELECT
                                } else {
                                    Palette::BG_SURFACE
                                };
                                let stroke = if is_active {
                                    Stroke::new(1.2, Palette::BORDER_FOCUS)
                                } else {
                                    Stroke::new(1.0, Palette::BORDER_SUBTLE)
                                };
                                let dot_color = if tab.bot_running {
                                    Palette::WARNING
                                } else if tab.logged_in {
                                    Palette::SUCCESS
                                } else {
                                    Palette::TEXT_MUTED
                                };

                                let mut close_this = false;
                                let row_resp = Frame::new()
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            let (dot_rect, _) = ui.allocate_exact_size(
                                                vec2(8.0, 8.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().circle_filled(
                                                dot_rect.center(),
                                                3.6,
                                                dot_color,
                                            );

                                            let title = if tab.label.is_empty() {
                                                format!("Account #{}", idx + 1)
                                            } else {
                                                tab.label.clone()
                                            };
                                            if ui
                                                .add(
                                                    egui::Label::new(
                                                        RichText::new(title)
                                                            .size(12.0)
                                                            .strong()
                                                            .color(if is_active {
                                                                Color32::WHITE
                                                            } else {
                                                                Palette::TEXT_PRIMARY
                                                            }),
                                                    )
                                                    .sense(Sense::click()),
                                                )
                                                .clicked()
                                                && !is_active
                                            {
                                                tab_action = TabBarAction::Switch(tab.id);
                                                close_flyout = true;
                                            }

                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if can_close {
                                                        if ui
                                                            .add_sized(
                                                                [22.0, 20.0],
                                                                egui::Button::new(
                                                                    RichText::new("×")
                                                                        .size(13.0)
                                                                        .strong(),
                                                                ),
                                                            )
                                                            .on_hover_text("Close account tab")
                                                            .clicked()
                                                        {
                                                            close_this = true;
                                                        }
                                                    } else if is_active {
                                                        ui.label(
                                                            RichText::new("Active")
                                                                .size(10.5)
                                                                .color(Palette::BORDER_FOCUS),
                                                        );
                                                    }
                                                },
                                            );
                                        });
                                    });

                                if close_this {
                                    tab_action = TabBarAction::Close(tab.id);
                                    close_flyout = true;
                                } else if row_resp.response.interact(Sense::click()).clicked()
                                    && !is_active
                                    && tab_action == TabBarAction::None
                                {
                                    tab_action = TabBarAction::Switch(tab.id);
                                    close_flyout = true;
                                }
                            }
                        });

                    ui.add_space(6.0);
                    if !snap.logged_in {
                        if flyout_menu_row(ui, "Account Manager", self.tools.accounts.open)
                            .clicked()
                        {
                            self.tools.accounts.open = !self.tools.accounts.open;
                            close_flyout = true;
                        }
                        ui.add_space(4.0);
                    }
                    if theme::primary_button(ui, "+ New Account Tab", [214.0, 28.0]).clicked() {
                        tab_action = TabBarAction::NewTab;
                        close_flyout = true;
                    }
                }

                MobileFlyout::QuickActions => {
                    ui.set_width(248.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Quick Controls")
                                .size(12.5)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let status_txt = if snap.logged_in && !snap.map.is_empty() {
                                snap.map.as_str()
                            } else if snap.logged_in {
                                "In Game"
                            } else {
                                "Login Screen"
                            };
                            ui.label(
                                RichText::new(status_txt)
                                    .size(11.0)
                                    .color(if snap.logged_in {
                                        Palette::SUCCESS
                                    } else {
                                        Palette::TEXT_MUTED
                                    }),
                            );
                        });
                    });
                    ui.add_space(5.0);

                    let cs_running = grimlite_bot::script_library::skua::cs_running(&self.bot);
                    let bot_running = cs_running || self.bot.runner.is_running();
                    let bot_paused = !cs_running && bot_running && self.bot.runner.is_paused();
                    let has_cmds = self.bot.runner.has_commands();
                    let has_last = self.tools.scripts.has_last_script();
                    let aa_on = self.bot.auto_attack.is_running();
                    let maid_on = self.bot.maid.is_running();

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if theme::pause_button(ui, bot_paused, bot_running && !cs_running, [28.0, 28.0]).clicked() {
                            self.bot.toggle_bot_pause();
                        }
                        let bot_off_label = if has_cmds || has_last { "Start" } else { "Setup…" };
                        if theme::play_stop_button(
                            ui,
                            bot_running,
                            true,
                            bot_off_label,
                            if cs_running { "Stop Skua" } else { "Stop" },
                            Some([87.0, 28.0]),
                        )
                        .clicked()
                        {
                            if bot_running || has_cmds || has_last {
                                self.toggle_tab_bot(false);
                            } else {
                                self.show_bot_manager = true;
                                close_flyout = true;
                            }
                        }

                        if theme::toggle_button(
                            ui,
                            aa_on,
                            true,
                            "Auto Attack",
                            "Auto: ON",
                            Some([121.0, 28.0]),
                        )
                        .clicked()
                        {
                            self.bot.auto_attack.toggle(self.bot.clone());
                        }
                    });

                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if theme::toggle_button(
                            ui,
                            maid_on,
                            true,
                            "Start Maid",
                            "Maid: ON",
                            Some([121.0, 28.0]),
                        )
                        .clicked()
                        {
                            self.bot.maid.toggle(self.bot.clone());
                        }

                        if ui
                            .add_enabled(
                                snap.logged_in,
                                egui::Button::new("Open Bank").min_size(vec2(121.0, 28.0)),
                            )
                            .clicked()
                        {
                            self.bot.spawn_flash_action("openBank", vec![]);
                            close_flyout = true;
                        }
                    });

                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let show_keys = self.tools.floating_keys.visible;
                        if theme::toggle_button(
                            ui,
                            show_keys,
                            self.tools.floating_keys.has_buttons(),
                            "Show Keys",
                            "Keys: ON",
                            Some([121.0, 26.0]),
                        )
                        .clicked()
                        {
                            self.tools.floating_keys.toggle_visible();
                        }

                        if ui
                            .add(egui::Button::new("Floating Keys…").min_size(vec2(121.0, 26.0)))
                            .clicked()
                        {
                            self.tools.floating_keys.open = !self.tools.floating_keys.open;
                            close_flyout = true;
                        }
                    });

                    ui.add_space(6.0);
                    theme::card(ui, "Cell & Pad Jump", |ui| {
                        ui.add_enabled_ui(snap.logged_in, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;

                                let cells = self.bot.state.cell_list();
                                let mut cell_changed = false;
                                let cell_resp = theme::dropdown(
                                    ui,
                                    "mobile_quick_cell_cb",
                                    self.jump_cell.clone(),
                                    104.0,
                                    |ui| {
                                        for c in &cells {
                                            if ui
                                                .selectable_value(
                                                    &mut self.jump_cell,
                                                    c.clone(),
                                                    c,
                                                )
                                                .changed()
                                            {
                                                cell_changed = true;
                                            }
                                        }
                                    },
                                );
                                if cell_resp.inner.is_some() {
                                    combo_open_now = true;
                                }
                                if cell_resp.response.clicked() {
                                    self.bot.refresh_map_cells();
                                }
                                if cell_changed {
                                    self.bot
                                        .smart_jump_to_cell(&self.jump_cell, &self.jump_pad);
                                }

                                let avail_pads = self.bot.state.available_pads_snapshot();
                                let mut pad_changed = false;
                                let pad_resp = theme::dropdown(
                                    ui,
                                    "mobile_quick_pad_cb",
                                    self.jump_pad.clone(),
                                    86.0,
                                    |ui| {
                                        for &p in PADS {
                                            let is_safe =
                                                avail_pads.contains(&p.to_ascii_lowercase());
                                            let label = if is_safe {
                                                RichText::new(p)
                                                    .color(Palette::SUCCESS)
                                                    .strong()
                                            } else {
                                                RichText::new(p)
                                            };
                                            if ui
                                                .selectable_value(
                                                    &mut self.jump_pad,
                                                    p.to_string(),
                                                    label,
                                                )
                                                .changed()
                                            {
                                                pad_changed = true;
                                            }
                                        }
                                    },
                                );
                                if pad_resp.inner.is_some() {
                                    combo_open_now = true;
                                }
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

                                if theme::primary_button(ui, "Go", [34.0, 22.0])
                                    .on_hover_text("Refresh cells & jump")
                                    .clicked()
                                {
                                    self.bot.refresh_map_cells();
                                    let target_cell = if self.jump_cell.is_empty() {
                                        snap.cell.clone()
                                    } else {
                                        self.jump_cell.clone()
                                    };
                                    self.bot.spawn_flash_action(
                                        "moveToCell",
                                        vec![
                                            FlashArg::from(target_cell.as_str()),
                                            FlashArg::from(self.jump_pad.as_str()),
                                        ],
                                    );
                                }
                            });
                        });
                    });
                }

                MobileFlyout::Tools => {
                    ui.set_width(210.0);
                    ui.label(
                        RichText::new("Tools")
                            .size(12.5)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.add_space(4.0);
                    ui.spacing_mut().item_spacing.y = 3.0;

                    let max_scroll_h = (ui.ctx().content_rect().height() - 64.0).max(160.0);
                    egui::ScrollArea::vertical()
                        .id_salt("mobile_tools_flyout_scroll")
                        .max_height(max_scroll_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if flyout_menu_row(ui, "Fast Travel", self.tools.travels.open).clicked()
                            {
                                self.tools.travels.open = !self.tools.travels.open;
                                close_flyout = true;
                            }
                            if flyout_menu_row(ui, "Loader / Grabber", self.tools.loaders.open)
                                .clicked()
                            {
                                self.tools.loaders.open = !self.tools.loaders.open;
                                close_flyout = true;
                            }
                            if flyout_menu_row(ui, "Hotkeys", self.tools.hotkeys.open).clicked() {
                                self.tools.hotkeys.open = !self.tools.hotkeys.open;
                                close_flyout = true;
                            }
                            if flyout_menu_row(
                                ui,
                                "Floating Keys",
                                self.tools.floating_keys.open,
                            )
                            .clicked()
                            {
                                self.tools.floating_keys.open = !self.tools.floating_keys.open;
                                close_flyout = true;
                            }
                            if flyout_menu_row(ui, "Cosmetics", self.tools.cosmetics.open).clicked()
                            {
                                self.tools.cosmetics.open = !self.tools.cosmetics.open;
                                close_flyout = true;
                            }
                            if flyout_menu_row(ui, "Smart Combat", self.tools.smart_combat.open)
                                .clicked()
                            {
                                self.tools.smart_combat.open = !self.tools.smart_combat.open;
                                close_flyout = true;
                            }
                            if flyout_menu_row(ui, "Logs", self.tools.logs.open).clicked() {
                                self.tools.logs.toggle();
                                close_flyout = true;
                            }
                            ui.separator();
                            if flyout_menu_row(ui, "Packet Logger", self.tools.packets.show_logger)
                                .clicked()
                            {
                                self.tools.packets.show_logger = !self.tools.packets.show_logger;
                                close_flyout = true;
                            }
                            if flyout_menu_row(
                                ui,
                                "Packet Sender",
                                self.tools.packets.show_spammer,
                            )
                            .clicked()
                            {
                                self.tools.packets.show_spammer = !self.tools.packets.show_spammer;
                                close_flyout = true;
                            }
                            if flyout_menu_row(
                                ui,
                                "Packet Editor",
                                self.tools.packets.show_tamperer,
                            )
                            .clicked()
                            {
                                self.tools.packets.show_tamperer =
                                    !self.tools.packets.show_tamperer;
                                close_flyout = true;
                            }
                        });
                }

                MobileFlyout::Plugins => {
                    ui.set_width(204.0);
                    ui.label(
                        RichText::new("Plugins")
                            .size(12.5)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.add_space(4.0);
                    ui.spacing_mut().item_spacing.y = 3.0;

                    if flyout_menu_row(ui, "Plugin Manager...", self.tools.plugins.open).clicked() {
                        self.tools.plugins.toggle_open();
                        close_flyout = true;
                    }

                    let loaded: Vec<_> = self
                        .bot
                        .plugins
                        .list_entries()
                        .into_iter()
                        .filter(|e| e.loaded && e.has_ui)
                        .collect();
                    if !loaded.is_empty() {
                        ui.separator();
                        for entry in loaded {
                            if flyout_menu_row(ui, &entry.meta.name, entry.window_open).clicked() {
                                self.bot
                                    .plugins
                                    .set_window_open(&entry.id, !entry.window_open);
                                close_flyout = true;
                            }
                        }
                    }
                }
                }
            });

        // Dismiss the flyout cleanly when tapping outside both the flyout card and the left rail,
        // unless an inner dropdown (`ComboBox` popup) was open on the previous or current frame.
        let combo_guard = self.mobile_combo_open || combo_open_now;
        self.mobile_combo_open = combo_open_now;
        let rail_right = self.effective_mobile_rail_width();
        if let Some(inner_resp) = inner {
            let flyout_rect = inner_resp.response.rect;
            let tapped_outside = !combo_guard
                && ctx.input(|i| {
                    i.pointer.any_pressed()
                        && i.pointer
                            .interact_pos()
                            .is_some_and(|p| p.x > rail_right && !flyout_rect.contains(p))
                });
            if tapped_outside {
                close_flyout = true;
            }
        }

        if close_flyout {
            self.mobile_flyout = None;
            self.mobile_combo_open = false;
        }

        tab_action
    }
}

fn flyout_menu_row(ui: &mut Ui, label: &str, active: bool) -> Response {
    let desired = vec2(ui.available_width(), 34.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = response.hovered() || response.is_pointer_button_down_on();

    let fill = if active {
        Color32::from_rgb(62, 22, 30)
    } else if hovered {
        Palette::BG_BUTTON_HOVER
    } else {
        Palette::BG_SURFACE
    };
    let stroke = if active {
        Stroke::new(1.25, Palette::BORDER_FOCUS)
    } else if hovered {
        Stroke::new(1.0, Palette::BORDER_HOVER)
    } else {
        Stroke::new(1.0, Palette::BORDER_SUBTLE)
    };

    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(8), fill, stroke, StrokeKind::Inside);

    if active {
        let pill = Rect::from_center_size(pos2(rect.left() + 4.0, rect.center().y), vec2(3.0, 18.0));
        painter.rect_filled(pill, CornerRadius::same(2), Palette::BORDER_FOCUS);
        painter.circle_filled(
            pos2(rect.right() - 12.0, rect.center().y),
            3.8,
            Palette::BORDER_FOCUS,
        );
    }

    painter.text(
        pos2(rect.left() + 13.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        if active || hovered {
            Color32::WHITE
        } else {
            Palette::TEXT_PRIMARY
        },
    );

    response
}

fn rail_divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(44.0, 7.0), Sense::hover());
    let y = rect.center().y;
    ui.painter().line_segment(
        [pos2(rect.left(), y), pos2(rect.right(), y)],
        Stroke::new(1.0, Color32::from_rgb(38, 46, 65)),
    );
}

/// Grimlite Ri's rail pictures. Only the Android build shows this rail, so only it carries them.
/// Every other build, and the public source, leaves them out and draws the icons instead.
#[cfg(target_os = "android")]
#[derive(Clone)]
struct MobileMenuIcons {
    accounts: egui::TextureHandle,
    quick: egui::TextureHandle,
    bot: egui::TextureHandle,
    tools: egui::TextureHandle,
    plugins: egui::TextureHandle,
    options: egui::TextureHandle,
    maid: egui::TextureHandle,
}

#[cfg(target_os = "android")]
fn load_png_icon(ctx: &Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let rgba = match image::load_from_memory(bytes) {
        Ok(img) => img.to_rgba8(),
        Err(_) => image::RgbaImage::new(1, 1),
    };
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    ctx.load_texture(name, color_img, egui::TextureOptions::LINEAR)
}

/// No picture here: `rail_icon_button` draws the icon.
#[cfg(not(target_os = "android"))]
fn mobile_icon_texture(_ctx: &Context, _icon: MobileIcon) -> Option<egui::TextureId> {
    None
}

#[cfg(target_os = "android")]
fn mobile_icon_texture(ctx: &Context, icon: MobileIcon) -> Option<egui::TextureId> {
    let key = egui::Id::new("grimlite_mobile_menu_icons");
    let icons = ctx
        .data(|d| d.get_temp::<MobileMenuIcons>(key))
        .unwrap_or_else(|| {
            let loaded = MobileMenuIcons {
                accounts: load_png_icon(
                    ctx,
                    "mobile_icon_accounts",
                    include_bytes!("../assets/users.png"),
                ),
                quick: load_png_icon(
                    ctx,
                    "mobile_icon_quick",
                    include_bytes!("../assets/quick_menu.png"),
                ),
                bot: load_png_icon(
                    ctx,
                    "mobile_icon_bot",
                    include_bytes!("../assets/bot_manager.png"),
                ),
                tools: load_png_icon(
                    ctx,
                    "mobile_icon_tools",
                    include_bytes!("../assets/tools.png"),
                ),
                plugins: load_png_icon(
                    ctx,
                    "mobile_icon_plugins",
                    include_bytes!("../assets/plugins.png"),
                ),
                options: load_png_icon(
                    ctx,
                    "mobile_icon_options",
                    include_bytes!("../assets/options.png"),
                ),
                maid: load_png_icon(
                    ctx,
                    "mobile_icon_maid",
                    include_bytes!("../assets/maid.png"),
                ),
            };
            ctx.data_mut(|d| d.insert_temp(key, loaded.clone()));
            loaded
        });

    match icon {
        MobileIcon::Accounts => Some(icons.accounts.id()),
        MobileIcon::Quick => Some(icons.quick.id()),
        MobileIcon::Bot => Some(icons.bot.id()),
        MobileIcon::Tools => Some(icons.tools.id()),
        MobileIcon::Plugins => Some(icons.plugins.id()),
        MobileIcon::Sliders => Some(icons.options.id()),
        MobileIcon::Maid => Some(icons.maid.id()),
        MobileIcon::CollapseLeft => None,
    }
}

fn rail_icon_button(
    ui: &mut Ui,
    icon: MobileIcon,
    caption: &str,
    tone: ButtonTone,
    led: Option<Color32>,
    badge_count: Option<usize>,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(ICON_BTN_SIZE, Sense::click());
    let pressed = response.is_pointer_button_down_on() || response.hovered();
    let is_open = matches!(tone, ButtonTone::Standard { open: true });

    let (fill, stroke, ink, accent, text_color) = match tone {
        ButtonTone::Standard { open: true } => (
            Color32::from_rgb(62, 22, 30),
            Stroke::new(1.4, Palette::ACCENT_BRAND),
            Color32::WHITE,
            Color32::from_rgb(255, 110, 122),
            Color32::WHITE,
        ),
        ButtonTone::Standard { open: false } => {
            if pressed {
                (
                    Palette::BG_BUTTON_HOVER,
                    Stroke::new(1.1, Palette::BORDER_HOVER),
                    Color32::WHITE,
                    Palette::ACCENT_BRAND,
                    Color32::WHITE,
                )
            } else {
                (
                    Palette::BG_SURFACE,
                    Stroke::new(1.0, Palette::BORDER_SUBTLE),
                    Palette::TEXT_PRIMARY,
                    Palette::ACCENT_BRAND.gamma_multiply(0.92),
                    Palette::TEXT_MUTED,
                )
            }
        }
    };

    let icon_tex = mobile_icon_texture(ui.ctx(), icon);
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(10), fill, stroke, StrokeKind::Inside);

    // Subtle top metallic bevel sheen for tactile gamer-HUD depth
    painter.line_segment(
        [
            pos2(rect.left() + 8.0, rect.top() + 1.5),
            pos2(rect.right() - 8.0, rect.top() + 1.5),
        ],
        Stroke::new(1.0, Color32::from_white_alpha(if is_open { 28 } else { 14 })),
    );

    if is_open {
        let pill = Rect::from_center_size(pos2(rect.left() + 3.5, rect.center().y), vec2(3.0, 20.0));
        painter.rect_filled(pill, CornerRadius::same(2), Palette::ACCENT_BRAND);
    }

    let icon_center = pos2(rect.center().x, rect.top() + 14.5);
    if let Some(tex_id) = icon_tex {
        let img_rect = Rect::from_center_size(icon_center, vec2(20.0, 20.0));
        painter.image(
            tex_id,
            img_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        paint_mobile_icon(painter, icon, icon_center, 1.14, ink, accent, fill);
    }

    painter.text(
        pos2(rect.center().x, rect.bottom() - 8.5),
        Align2::CENTER_CENTER,
        caption,
        FontId::proportional(9.5),
        text_color,
    );

    if let Some(count) = badge_count {
        let text = if count > 9 {
            "9+".to_string()
        } else {
            count.to_string()
        };
        let galley =
            painter.layout_no_wrap(text, FontId::proportional(9.5), Color32::WHITE);
        let bsize = vec2((galley.size().x + 6.0).max(15.0), 14.0);
        let brect = Rect::from_center_size(pos2(rect.right() - 6.0, rect.top() + 6.0), bsize);
        painter.rect_filled(brect, CornerRadius::same(7), Palette::ACCENT_PRIMARY);
        painter.rect_stroke(
            brect,
            CornerRadius::same(7),
            Stroke::new(1.0, Palette::BORDER_FOCUS),
            StrokeKind::Inside,
        );
        painter.galley(brect.center() - galley.size() / 2.0, galley, Color32::WHITE);
    } else if let Some(dot_color) = led {
        let at = pos2(rect.right() - 6.5, rect.top() + 6.5);
        painter.circle_filled(at, 5.0, fill);
        painter.circle_filled(at, 3.5, dot_color);
    }

    if badge_count.is_some()
        && let Some(dot_color) = led
    {
        let at = pos2(rect.left() + 6.5, rect.top() + 6.5);
        painter.circle_filled(at, 4.5, fill);
        painter.circle_filled(at, 3.2, dot_color);
    }

    response.on_hover_text(tooltip)
}

fn rail_brand_button(ui: &mut Ui, tex_id: egui::TextureId, open: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(BRAND_BTN_SIZE, Sense::click());
    let pressed = response.is_pointer_button_down_on() || response.hovered();
    let (fill, stroke) = if open {
        (
            Color32::from_rgb(62, 22, 30),
            Stroke::new(1.4, Palette::ACCENT_BRAND),
        )
    } else if pressed {
        (
            Palette::BG_BUTTON_HOVER,
            Stroke::new(1.1, Palette::BORDER_HOVER),
        )
    } else {
        (
            Palette::BG_SURFACE,
            Stroke::new(1.0, Palette::BORDER_SUBTLE),
        )
    };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(10), fill, stroke, StrokeKind::Inside);
    if open {
        let pill = Rect::from_center_size(pos2(rect.left() + 3.5, rect.center().y), vec2(3.0, 18.0));
        painter.rect_filled(pill, CornerRadius::same(2), Palette::ACCENT_BRAND);
    }
    let img_rect = Rect::from_center_size(rect.center(), vec2(22.0, 22.0));
    painter.image(
        tex_id,
        img_rect,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    response.on_hover_text("About BeastQuest & Resource Monitor")
}

fn rail_collapse_button(ui: &mut Ui) -> Response {
    let (rect, response) = ui.allocate_exact_size(COLLAPSE_BTN_SIZE, Sense::click());
    let pressed = response.is_pointer_button_down_on() || response.hovered();
    let fill = if pressed {
        Palette::BG_BUTTON_HOVER
    } else {
        Palette::BG_BASE
    };
    let stroke = if pressed {
        Stroke::new(1.0, Palette::BORDER_HOVER)
    } else {
        Stroke::new(1.0, Palette::BORDER_SUBTLE)
    };
    let ink = if pressed {
        Color32::WHITE
    } else {
        Palette::TEXT_MUTED
    };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(8), fill, stroke, StrokeKind::Inside);
    paint_mobile_icon(
        painter,
        MobileIcon::CollapseLeft,
        rect.center(),
        1.1,
        ink,
        Palette::ACCENT_BRAND,
        fill,
    );
    response.on_hover_text("Hide sidebar")
}

fn show_collapsed_handle(
    ctx: &Context,
    any_active: bool,
    safe_left: f32,
    rail_collapsed: &mut bool,
) {
    let screen = ctx.content_rect();
    let size = vec2(28.0, 72.0);
    let pos = pos2(screen.left() + safe_left.max(0.0), screen.center().y - size.y / 2.0);
    egui::Area::new(Id::new("grimlite_mobile_rail_handle"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let pressed = response.hovered() || response.is_pointer_button_down_on();
            let fill = if pressed {
                Palette::ACCENT_PRIMARY
            } else {
                Color32::from_rgb(16, 20, 30).gamma_multiply(0.92)
            };
            let corners = CornerRadius {
                nw: 0,
                sw: 0,
                ne: 12,
                se: 12,
            };
            let painter = ui.painter();
            painter.rect(
                rect,
                corners,
                fill,
                Stroke::new(1.1, Color32::from_rgb(50, 60, 82)),
                StrokeKind::Inside,
            );
            let c = rect.center();
            let s = Stroke::new(2.0, Color32::WHITE);
            painter.add(Shape::line(
                vec![
                    pos2(c.x - 2.6, c.y - 6.0),
                    pos2(c.x + 3.2, c.y),
                    pos2(c.x - 2.6, c.y + 6.0),
                ],
                s,
            ));
            if any_active {
                painter.circle_filled(pos2(c.x, rect.top() + 10.0), 3.6, Palette::SUCCESS);
            }
            if response.on_hover_text("Show BeastQuest toolbar").clicked() {
                *rail_collapsed = false;
            }
        });
}

/// Stylish dual-tone gamer HUD vector icons drawn on a scalable `16x16` logical grid centered at `c`.
fn paint_mobile_icon(
    painter: &egui::Painter,
    icon: MobileIcon,
    c: Pos2,
    scale: f32,
    color: Color32,
    accent: Color32,
    bg_fill: Color32,
) {
    let s = Stroke::new(1.65 * scale.sqrt(), color);
    let thin = Stroke::new(1.25 * scale.sqrt(), color);
    let acc_s = Stroke::new(1.7 * scale.sqrt(), accent);
    let p = |dx: f32, dy: f32| pos2(c.x + dx * scale, c.y + dy * scale);
    match icon {
        MobileIcon::Accounts => {
            // Layered guild/squad cyber-visor badges
            // Back card silhouette (right-shifted)
            painter.add(Shape::line(
                vec![
                    p(1.0, -5.6),
                    p(5.8, -5.6),
                    p(6.8, -4.4),
                    p(6.8, 3.6),
                    p(4.4, 3.6),
                ],
                thin,
            ));
            // Primary front gamer visor card with chamfered corners
            let card = vec![
                p(-6.4, -4.4),
                p(-4.8, -6.0),
                p(2.8, -6.0),
                p(4.0, -4.4),
                p(4.0, 5.2),
                p(-5.0, 5.2),
                p(-6.4, 3.8),
            ];
            painter.add(Shape::closed_line(card, s));
            // Cyber helmet dome + angular glowing crimson visor slit
            painter.line_segment([p(-3.6, -1.6), p(-1.2, -0.4)], acc_s);
            painter.line_segment([p(-1.2, -0.4), p(1.2, -1.6)], acc_s);
            // Chest armor shoulder chevron
            painter.add(Shape::line(
                vec![p(-4.2, 3.2), p(-1.2, 1.4), p(1.8, 3.2)],
                s,
            ));
        }

        MobileIcon::Bot => {
            // Angular cyberpunk mecha helmet with glowing crimson HUD visor
            // Twin swept antenna fins
            painter.line_segment([p(-4.2, -4.4), p(-5.6, -7.0)], thin);
            painter.line_segment([p(4.2, -4.4), p(5.6, -7.0)], thin);
            // Chamfered octagonal mecha face
            let mask = vec![
                p(-4.0, -5.2),
                p(4.0, -5.2),
                p(6.2, -2.6),
                p(6.2, 2.0),
                p(3.4, 5.4),
                p(-3.4, 5.4),
                p(-6.2, 2.0),
                p(-6.2, -2.6),
            ];
            painter.add(Shape::closed_line(mask, s));
            // Brow crest V
            painter.add(Shape::line(
                vec![p(-3.2, -3.2), p(0.0, -1.8), p(3.2, -3.2)],
                thin,
            ));
            // Glowing crimson visor strip
            painter.rect_filled(
                Rect::from_min_max(p(-4.2, -0.8), p(4.2, 1.3)),
                CornerRadius::same(1),
                accent,
            );
            // Chin vent grille
            painter.line_segment([p(-1.8, 3.4), p(1.8, 3.4)], thin);
        }

        MobileIcon::Maid => {
            // Winged Paladin Guild Shield with glowing crimson 4-point star emblem
            let shield = vec![
                p(0.0, -6.8),
                p(6.4, -4.6),
                p(5.2, 1.4),
                p(0.0, 6.8),
                p(-5.2, 1.4),
                p(-6.4, -4.6),
            ];
            painter.add(Shape::closed_line(shield, s));
            // Upper wing shoulder accents
            painter.line_segment([p(-4.2, -2.2), p(-2.2, -3.2)], thin);
            painter.line_segment([p(4.2, -2.2), p(2.2, -3.2)], thin);
            // Inner crimson diamond/star core
            let crest = vec![p(0.0, -3.4), p(2.4, -0.2), p(0.0, 3.4), p(-2.4, -0.2)];
            painter.add(Shape::convex_polygon(crest, accent, Stroke::NONE));
        }

        MobileIcon::Quick => {
            // Razor esports power bolt with bright metallic edge + crimson core
            let pts = vec![
                p(1.4, -6.8),
                p(-5.4, 0.8),
                p(-0.4, 0.8),
                p(-1.4, 6.8),
                p(5.4, -0.8),
                p(0.4, -0.8),
            ];
            painter.add(Shape::closed_line(pts, s));
            painter.line_segment([p(0.6, -3.2), p(-1.6, 0.0)], acc_s);
            painter.line_segment([p(1.6, 0.0), p(-0.6, 3.2)], acc_s);
        }

        MobileIcon::Tools => {
            // Sleek symmetrical 45° gamer wrench with crimson core groove
            let r = |u: f32, v: f32| p(
                (u - v) * std::f32::consts::FRAC_1_SQRT_2,
                (u + v) * std::f32::consts::FRAC_1_SQRT_2,
            );
            let wrench = vec![
                r(-2.4, -7.0),
                r(-1.5, -4.0),
                r(0.0, -3.2),
                r(1.5, -4.0),
                r(2.4, -7.0),
                r(3.7, -5.0),
                r(1.3, -2.3),
                r(1.4, 4.8),
                r(2.0, 6.2),
                r(0.9, 7.4),
                r(-0.9, 7.4),
                r(-2.0, 6.2),
                r(-1.4, 4.8),
                r(-1.3, -2.3),
                r(-3.7, -5.0),
            ];
            painter.add(Shape::closed_line(wrench, s));
            painter.line_segment([r(0.0, -1.0), r(0.0, 3.4)], acc_s);
            painter.circle_filled(r(0.0, 5.5), 1.05 * scale, accent);
        }

        MobileIcon::Sliders => {
            // Tactical esports equalizer tracks with diamond HUD faders
            for (idx, (dy, kx)) in [(-4.6, 2.4), (0.0, -2.2), (4.6, 1.6)].iter().enumerate() {
                painter.line_segment([p(-6.2, *dy), p(6.2, *dy)], thin);
                let diamond = vec![
                    p(*kx, *dy - 2.3),
                    p(*kx + 2.3, *dy),
                    p(*kx, *dy + 2.3),
                    p(*kx - 2.3, *dy),
                ];
                let thumb_fill = if idx == 1 { accent } else { bg_fill };
                let thumb_stroke = if idx == 1 { acc_s } else { s };
                painter.add(Shape::convex_polygon(diamond, thumb_fill, thumb_stroke));
            }
        }

        MobileIcon::Plugins => {
            // Cybernetic mod microchip with perimeter pins + glowing core crystal
            let body = vec![
                p(-3.2, -4.4),
                p(3.2, -4.4),
                p(4.4, -3.2),
                p(4.4, 3.2),
                p(3.2, 4.4),
                p(-3.2, 4.4),
                p(-4.4, 3.2),
                p(-4.4, -3.2),
            ];
            painter.add(Shape::closed_line(body, s));
            // Top / bottom / side pins
            for d in [-2.0, 2.0] {
                painter.line_segment([p(d, -6.6), p(d, -4.6)], thin);
                painter.line_segment([p(d, 4.6), p(d, 6.6)], thin);
                painter.line_segment([p(-6.6, d), p(-4.6, d)], thin);
                painter.line_segment([p(4.6, d), p(6.6, d)], thin);
            }
            // Inner glowing crimson core diamond
            let core = vec![p(0.0, -2.3), p(2.3, 0.0), p(0.0, 2.3), p(-2.3, 0.0)];
            painter.add(Shape::convex_polygon(core, accent, Stroke::NONE));
        }

        MobileIcon::CollapseLeft => {
            // Sleek dock edge bar + twin angular gamer chevrons (`|<`)
            painter.line_segment([p(-5.2, -3.8), p(-5.2, 3.8)], acc_s);
            for dx in [-1.2, 3.0] {
                painter.add(Shape::line(
                    vec![p(dx + 1.8, -3.6), p(dx - 1.8, 0.0), p(dx + 1.8, 3.6)],
                    s,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_side_rail_renders_full_height_without_clipping() {
        let ctx = Context::default();
        let mut ui_state = GrimliteUi::new(grimlite_bot::Bot::new(), None, None);
        let tabs = vec![TabDescriptor {
            id: 1,
            label: "Acc #1".to_string(),
            logged_in: false,
            account_known: false,
            bot_running: false,
            low_resource: false,
            low_memory: false,
        }];
        let mut collapsed = false;

        let make_input = |events| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(970.0, 443.0))),
            events,
            ..Default::default()
        };

        for _ in 0..2 {
            let mut out = ctx.run_ui(make_input(vec![]), |ui| {
                let _ = ui_state.show_mobile(&ctx, ui, &tabs, 1, &mut collapsed);
            });
            out.textures_delta.clear();
        }

        // Click the 4th button ("Tools", well below top 100px) to prove it is laid out unclipped.
        let tools_pos = pos2(37.0, 175.0);
        for pressed in [true, false] {
            let mut events = vec![egui::Event::PointerMoved(tools_pos)];
            events.push(egui::Event::PointerButton {
                pos: tools_pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            let mut out = ctx.run_ui(make_input(events), |ui| {
                let _ = ui_state.show_mobile(&ctx, ui, &tabs, 1, &mut collapsed);
            });
            out.textures_delta.clear();
        }

        assert_eq!(ui_state.mobile_flyout, Some(MobileFlyout::Tools));
    }
}
