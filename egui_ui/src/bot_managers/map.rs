//! Bot Manager - Travel tab (Join Map, Load Map, Walk To Position, Jump Cell, Go To Player).

use super::{BotManagerWindow, group_box, non_empty_or, two_columns};
use crate::theme;
use egui::{RichText, Ui};
use grimlite_bot::gbot::{BotCommand, BotConfig};

impl BotManagerWindow {
    pub(super) fn show_travel_tab(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;

        two_columns(ui, |cols| {
            dirty |= self.card_join_map(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::MD);
            dirty |= self.card_load_map(&mut cols[0], cfg);

            dirty |= self.card_walk_to(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::MD);
            dirty |= self.card_jump_cell(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::MD);
            dirty |= self.card_go_to_player(&mut cols[1], cfg);
        });
        dirty
    }

    fn card_join_map(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Join Map", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Map name").small().weak());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_btn(ui, "Use Current")
                        .on_hover_text("Fill map, cell and pad from where you are now.")
                        .clicked()
                    {
                        let snap = self.bot.player_snapshot();
                        if !snap.map.is_empty() {
                            self.join_map = format!("{}-99999", snap.map);
                        }
                        if !snap.cell.is_empty() {
                            self.join_cell = snap.cell;
                        }
                        if !snap.pad.is_empty() {
                            self.join_pad = snap.pad;
                        }
                    }
                });
            });
            theme::text_input(ui, &mut self.join_map, "e.g. battleon-99999", f32::INFINITY)
                .on_hover_text("Map name plus a room number, like battleon-99999.");

            ui.add_space(crate::theme::Space::XS);
            let half = ((ui.available_width() - 6.0) * 0.5).max(70.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::Space::SM;
                ui.vertical(|ui| {
                    ui.label(RichText::new("Cell").small().weak());
                    theme::text_input(ui, &mut self.join_cell, "Enter", half)
                        .on_hover_text("The area of the map to stand in after joining.");
                });
                ui.vertical(|ui| {
                    ui.label(RichText::new("Pad").small().weak());
                    theme::text_input(ui, &mut self.join_pad, "Spawn", half)
                        .on_hover_text("The exact spot inside that area to stand on.");
                });
            });

            ui.add_space(crate::theme::Space::SM);
            if theme::secondary_button(ui, "+ Join Map", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Adds a step: travel to this map and cell.")
                .clicked()
                && !self.join_map.trim().is_empty()
            {
                self.push_command(
                    cfg,
                    BotCommand::Join {
                        map: self.join_map.trim().to_string(),
                        cell: non_empty_or(&self.join_cell, "Enter"),
                        pad: non_empty_or(&self.join_pad, "Spawn"),
                    },
                );
                dirty = true;
            }
        });
        dirty
    }

    fn card_load_map(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Load Map", |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Load", [56.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Adds a step: load this map file into the game.")
                        .clicked()
                    {
                        let swf = self.load_map_swf.trim();
                        if !swf.is_empty() && swf.to_ascii_lowercase().ends_with(".swf") {
                            self.push_command(
                                cfg,
                                BotCommand::LoadMap {
                                    swf: swf.to_string(),
                                },
                            );
                            dirty = true;
                        }
                    }
                    let w = ui.available_width().max(36.0);
                    theme::text_input(ui, &mut self.load_map_swf, "Map file (.swf)", w)
                        .on_hover_text("Map file name. It must end in .swf.");
                });
            });
        });
        dirty
    }

    fn card_walk_to(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Walk To Position", |ui| {
            ui.horizontal(|ui| {
                ui.label("X");
                theme::num_input(ui, &mut self.walk_x, 0..=960, 58.0)
                    .on_hover_text("Sideways spot on the screen, 0 to 960.");
                ui.add_space(crate::theme::Space::SM);
                ui.label("Y");
                theme::num_input(ui, &mut self.walk_y, 0..=550, 58.0)
                    .on_hover_text("Up and down spot on the screen, 0 to 550.");
            });
            ui.add_space(crate::theme::Space::XS);
            if theme::secondary_button(ui, "+ Walk To", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Adds a step: walk your character to this spot.")
                .clicked()
            {
                self.push_command(
                    cfg,
                    BotCommand::Walk {
                        x: self.walk_x,
                        y: self.walk_y,
                    },
                );
                dirty = true;
            }
        });
        dirty
    }

    fn card_jump_cell(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Jump Cell", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Cell / pad").small().weak());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_btn(ui, "Use Current")
                        .on_hover_text("Fill cell and pad from where you are now.")
                        .clicked()
                    {
                        let snap = self.bot.player_snapshot();
                        if !snap.cell.is_empty() {
                            self.jump_cell = snap.cell;
                        }
                        if !snap.pad.is_empty() {
                            self.jump_pad = snap.pad;
                        }
                    }
                });
            });
            let half = ((ui.available_width() - 6.0) * 0.5).max(70.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::Space::SM;
                theme::text_input(ui, &mut self.jump_cell, "Cell (e.g. Enter)", half)
                    .on_hover_text("The area of the map to move to.");
                theme::text_input(ui, &mut self.jump_pad, "Pad (e.g. Spawn)", half)
                    .on_hover_text("The exact spot inside that area.");
            });
            ui.add_space(crate::theme::Space::SM);
            ui.horizontal(|ui| {
                let btn_w = ((ui.available_width() - 5.0) * 0.5).max(60.0);
                if theme::secondary_button(ui, "Jump Cell", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: move to this cell and pad.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::MoveToCell {
                            cell: non_empty_or(&self.jump_cell, "Enter"),
                            pad: non_empty_or(&self.jump_pad, "Spawn"),
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Set Spawn", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: make your current cell your respawn spot.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::SetSpawn);
                    dirty = true;
                }
            });
        });
        dirty
    }

    fn card_go_to_player(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Go To Player", |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Go To", [60.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Adds a step: travel to where this player is.")
                        .clicked()
                        && !self.goto_player_name.trim().is_empty()
                    {
                        self.push_command(
                            cfg,
                            BotCommand::GotoPlayer {
                                player_name: self.goto_player_name.trim().to_string(),
                            },
                        );
                        dirty = true;
                    }
                    let w = ui.available_width().max(32.0);
                    theme::text_input(ui, &mut self.goto_player_name, "Player name", w)
                        .on_hover_text("Name of the player to travel to.");
                });
            });
        });
        dirty
    }
}
