//! Lightweight centered canvas overlay shown while Low Resource Mode is active.

use crate::theme;
use egui::{
    Align2, Area, Context, CornerRadius, Frame, Id, Order, RichText, ScrollArea,
    Stroke, Ui,
};
use grimlite_bot::Bot;
use grimlite_bot::state::{PlayerSnapshot, QuestInfo};
use std::sync::Arc;
use std::time::Duration;

/// Lightweight centered status card rendered over the dark canvas while Low Resource Mode is active.
/// Displays player telemetry, bot status badges, active quest progress, and a restore action
/// without waking Flash rendering.
pub struct LowResourceOverlay {
    bot: Arc<Bot>,
}

impl LowResourceOverlay {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self { bot }
    }

    pub fn show(&self, ctx: &Context) {
        if !self.bot.options.is_low_resource_mode() {
            return;
        }

        // Gentle 1 Hz refresh so live telemetry and quest progress stay current at near-zero CPU/GPU cost.
        ctx.request_repaint_after(Duration::from_secs(1));

        let snap = self.bot.player_snapshot();
        let room_num = self.bot.state.room_number();
        let bot_on = self.bot.runner.is_running();
        let maid_on = self.bot.maid.is_running();
        let aa_on = self.bot.auto_attack.is_running();
        let active_quests: Vec<QuestInfo> = self
            .bot
            .state
            .quest_list()
            .into_iter()
            .filter(|q| q.accepted)
            .collect();

        let viewport_w = ctx.content_rect().width();
        let side_by_side = !active_quests.is_empty() && viewport_w >= 540.0;
        let card_w = if side_by_side {
            (viewport_w - 80.0).clamp(480.0, 560.0)
        } else {
            290.0
        };

        Area::new(Id::new("grimlite_low_resource_overlay"))
            .order(Order::Middle)
            .interactable(true)
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 14.0))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(theme::Palette::BG_SURFACE)
                    .stroke(Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_STRONG))
                    .corner_radius(CornerRadius::same(crate::theme::Radius::CARD))
                    .inner_margin(crate::theme::Pad::DIALOG)
                    .show(ui, |ui| {
                        ui.set_width(card_w);
                        ui.vertical_centered(|ui| {
                            ui.horizontal(|ui| {
                                let (bar, _) = ui.allocate_exact_size(
                                    egui::vec2(3.0, 16.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    bar,
                                    CornerRadius::same(crate::theme::Radius::MARK),
                                    theme::Palette::ACCENT_BRAND,
                                );
                                ui.label(
                                    RichText::new("Low Resource Mode")
                                        .size(crate::theme::Type::TITLE)
                                        .strong()
                                        .color(crate::theme::Palette::TEXT_TITLE),
                                );
                            });
                            ui.add_space(crate::theme::Space::XXS);
                            ui.label(
                                RichText::new(
                                    "Flash rendering paused | Bot & network remain active",
                                )
                                .small()
                                .color(theme::Palette::TEXT_MUTED),
                            );
                        });

                        ui.add_space(crate::theme::Space::MD);

                        if side_by_side {
                            let gap = 8.0;
                            let col_w = ((card_w - gap) * 0.5).max(200.0);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    self.show_telemetry_card(ui, &snap, &room_num);
                                });
                                ui.vertical(|ui| {
                                    ui.set_width(col_w);
                                    self.show_quests_card(ui, &active_quests);
                                });
                            });
                        } else {
                            self.show_telemetry_card(ui, &snap, &room_num);
                            if !active_quests.is_empty() {
                                ui.add_space(crate::theme::Space::MD);
                                self.show_quests_card(ui, &active_quests);
                            }
                        }

                        ui.add_space(crate::theme::Space::MD);

                        ui.horizontal(|ui| {
                            let badge = |ui: &mut Ui, label: &str, active: bool| {
                                let (bg, fg) = if active {
                                    (theme::Palette::SUCCESS_BG, theme::Palette::SUCCESS)
                                } else {
                                    (theme::Palette::BG_BUTTON, theme::Palette::TEXT_MUTED)
                                };
                                Frame::new()
                                    .fill(bg)
                                    .corner_radius(CornerRadius::same(crate::theme::Radius::CHIP))
                                    .inner_margin(crate::theme::Pad::CHIP)
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(label).small().strong().color(fg));
                                    });
                            };
                            badge(ui, if bot_on { "Bot: ON" } else { "Bot: OFF" }, bot_on);
                            badge(ui, if maid_on { "Maid: ON" } else { "Maid: OFF" }, maid_on);
                            badge(ui, if aa_on { "AA: ON" } else { "AA: OFF" }, aa_on);
                        });

                        ui.add_space(crate::theme::Space::LG);

                        ui.vertical_centered(|ui| {
                            if theme::primary_button(ui, "Restore Flash Rendering", [190.0, crate::theme::Space::CONTROL_H])
                                .clicked()
                            {
                                self.bot.set_low_resource_mode(false);
                                ctx.request_repaint();
                            }
                        });
                    });
            });
    }

    fn show_telemetry_card(&self, ui: &mut Ui, snap: &PlayerSnapshot, room_num: &str) {
        Frame::new()
            .fill(theme::Palette::BG_INPUT)
            .stroke(Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(crate::theme::Radius::SMALL))
            .inner_margin(crate::theme::Pad::ROW)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                theme::player_telemetry(ui, snap);
                if !snap.map.is_empty() {
                    ui.add_space(crate::theme::Space::XS);
                    let map_name = if room_num.is_empty() {
                        snap.map.clone()
                    } else {
                        format!("{}-{room_num}", snap.map)
                    };
                    let loc = if snap.cell.is_empty() {
                        map_name
                    } else {
                        format!("{map_name} ({})", snap.cell)
                    };
                    ui.label(
                        RichText::new(format!("Map: {loc}"))
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                    );
                }
            });
    }

    fn show_quests_card(&self, ui: &mut Ui, active_quests: &[QuestInfo]) {
        Frame::new()
            .fill(theme::Palette::BG_INPUT)
            .stroke(Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(crate::theme::Radius::SMALL))
            .inner_margin(crate::theme::Pad::ROW)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(format!("Active Quests ({})", active_quests.len()))
                        .small()
                        .strong()
                        .color(theme::Palette::TEXT_PRIMARY),
                );
                ui.add_space(crate::theme::Space::XS);
                ScrollArea::vertical()
                    .id_salt("low_res_active_quests")
                    .max_height(140.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (qi, quest) in active_quests.iter().enumerate() {
                            if qi > 0 {
                                ui.add_space(crate::theme::Space::SM);
                            }
                            let all_done = !quest.reqs.is_empty()
                                && quest.reqs.iter().all(|r| {
                                    self.bot.state.item_qty(r.item_id, &r.name, r.is_temp)
                                        >= r.required
                                });
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("[{}] {}", quest.id, quest.name))
                                        .small()
                                        .strong()
                                        .color(theme::Palette::TEXT_PRIMARY),
                                );
                                if all_done {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new("Ready")
                                                    .small()
                                                    .strong()
                                                    .color(theme::Palette::SUCCESS),
                                            );
                                        },
                                    );
                                }
                            });
                            for req in &quest.reqs {
                                let have =
                                    self.bot.state.item_qty(req.item_id, &req.name, req.is_temp);
                                let frac = if req.required > 0 {
                                    (have as f32 / req.required as f32).clamp(0.0, 1.0)
                                } else {
                                    1.0
                                };
                                let bar_color = if have >= req.required {
                                    crate::theme::Palette::METER_OK
                                } else {
                                    crate::theme::Palette::METER_PROGRESS
                                };
                                theme::stat_bar(
                                    ui,
                                    &req.name,
                                    &format!("{have} / {}", req.required),
                                    frac,
                                    bar_color,
                                );
                                ui.add_space(crate::theme::Space::XXS);
                            }
                        }
                    });
            });
    }
}
