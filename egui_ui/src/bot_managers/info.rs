//! Bot Manager - help half of the Files & Help tab (bot summary, tab guide, shortcuts).

use super::{BotManagerWindow, group_box, two_columns};
use crate::theme;
use egui::{CornerRadius, RichText, Stroke, Ui};
use grimlite_bot::gbot::BotConfig;

impl BotManagerWindow {
    pub(super) fn show_info_tab(&self, ui: &mut Ui, cfg: &BotConfig) {
        two_columns(ui, |cols| {
            group_box(&mut cols[0], "Current Bot", |ui| {
                let loaded = self.bot.runner.loaded_name();
                egui::Grid::new("bot_info_summary_grid")
                    .num_columns(2)
                    .spacing(crate::theme::Space::GRID)
                    .show(ui, |ui| {
                        ui.label(RichText::new("Loaded File").weak());
                        ui.add(
                            egui::Label::new(if loaded.is_empty() {
                                "(unsaved)"
                            } else {
                                &loaded
                            })
                            .wrap(),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Commands").weak());
                        ui.label(cfg.commands.len().to_string());
                        ui.end_row();

                        ui.label(RichText::new("Skills").weak());
                        ui.label(cfg.skills.len().to_string());
                        ui.end_row();

                        ui.label(RichText::new("Quests").weak());
                        ui.label(cfg.quests.len().to_string());
                        ui.end_row();

                        ui.label(RichText::new("Drops").weak());
                        ui.label(cfg.drops.len().to_string());
                        ui.end_row();
                    });
            });

            cols[0].add_space(crate::theme::Space::SM);
            group_box(&mut cols[0], "Where Things Are", |ui| {
                ui.spacing_mut().item_spacing.y = crate::theme::Space::XS;
                for (tab, desc) in [
                    ("Combat", "Fight monsters, set skills, boss helpers"),
                    ("Travel", "Join maps, walk, jump cells, follow players"),
                    ("Items & Quests", "Drops, shops, banking, quests"),
                    ("Flow Control", "Labels, conditions, counters, sub-bots"),
                    ("Utilities", "Stop and restart, logs, delays, packets"),
                    ("Settings", "Relogin, boosts, delays, restart rules"),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(tab)
                                .size(crate::theme::Type::CAPTION)
                                .strong()
                                .color(theme::Palette::TEXT_PRIMARY),
                        );
                        ui.label(
                            RichText::new(desc)
                                .size(crate::theme::Type::CAPTION)
                                .color(theme::Palette::TEXT_MUTED),
                        );
                    });
                }
            });

            group_box(&mut cols[1], "Shortcuts", |ui| {
                ui.spacing_mut().item_spacing.y = crate::theme::Space::SM;
                let max_w = ui.available_width();
                for (key, desc) in [
                    ("Double-click", "Edit item"),
                    ("Shift + Click", "Select range"),
                    ("Cmd/Ctrl + Click", "Toggle select / Insert below"),
                    ("Cmd/Ctrl + Up/Down", "Reorder selected"),
                    ("Cmd/Ctrl + C / X / V", "Copy / Cut / Paste (.gbot)"),
                    ("Cmd/Ctrl + D", "Duplicate selected"),
                    ("Delete / Backspace", "Remove selected"),
                ] {
                    ui.allocate_ui_with_layout(
                        egui::vec2(max_w, 0.0),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(crate::theme::Space::SM, crate::theme::Space::XXS);
                            ui.horizontal_wrapped(|ui| {
                                egui::Frame::new()
                                    .fill(theme::Palette::BG_INPUT)
                                    .stroke(Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(crate::theme::Radius::MARK))
                                    .inner_margin(crate::theme::Pad::CHIP)
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(key)
                                                .size(crate::theme::Type::CAPTION)
                                                .monospace()
                                                .strong()
                                                .color(theme::Palette::TEXT_PRIMARY),
                                        );
                                    });
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(desc)
                                            .size(crate::theme::Type::CAPTION)
                                            .color(theme::Palette::TEXT_MUTED),
                                    )
                                    .wrap(),
                                );
                            });
                        },
                    );
                }
            });
        });
    }
}
