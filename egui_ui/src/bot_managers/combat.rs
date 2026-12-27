//! Bot Manager - Combat tab: fighting cards (here) next to the skill cards (`skills.rs`).

use super::{BotManagerWindow, group_box, non_empty_or, two_columns};
use crate::theme;
use egui::Ui;
use grimlite_bot::gbot::{BotCommand, BotConfig, SpecialMode};
use grimlite_bot::handlers::SpecialZone;

impl BotManagerWindow {
    // ---- Combat tab: left = fighting, right = skills ----

    pub(super) fn show_combat_tab(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;

        two_columns(ui, |cols| {
            dirty |= self.card_kill_once(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::MD);
            dirty |= self.card_combat_controls(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::MD);
            dirty |= self.card_kill_for_items(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::MD);
            dirty |= self.card_special_handlers(&mut cols[0], cfg);

            dirty |= self.card_skill_rotation(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::MD);
            dirty |= self.card_skill_command(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::MD);
            dirty |= self.card_skill_set_label(&mut cols[1], cfg);
        });

        dirty
    }

    fn card_kill_once(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Kill/Attack Once", |ui| {
            theme::text_input(ui, &mut self.combat_monster, "Monster (* = any)", f32::INFINITY)
                .on_hover_text("Name of the monster to fight. * means any monster.");
            ui.add_space(crate::theme::Space::XXS);
            theme::checkbox(ui, &mut self.combat_hunt, "Hunt monster")
                .on_hover_text("Walk to the monster's cell first if it is elsewhere.");
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                let half = ((ui.available_width() - 5.0) * 0.5).max(50.0);
                if theme::secondary_button(ui, "Kill", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: fight this monster until it dies.")
                    .clicked()
                {
                    let m = non_empty_or(&self.combat_monster, "*");
                    self.push_command(
                        cfg,
                        BotCommand::Kill {
                            monster: m,
                            hunt: self.combat_hunt,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Attack", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: target this monster and start attacking.")
                    .clicked()
                {
                    let m = non_empty_or(&self.combat_monster, "*");
                    self.push_command(cfg, BotCommand::Attack { monster: m });
                    dirty = true;
                }
            });
        });
        dirty
    }

    fn card_combat_controls(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Combat Controls", |ui| {
            let half = ((ui.available_width() - ui.spacing().item_spacing.x) * 0.5).max(60.0);
            // Wraps to two rows when the column is too narrow for both labels side by side.
            ui.horizontal_wrapped(|ui| {
                if theme::secondary_button(ui, "Leave Combat", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: drop your target and step out of combat.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::CancelTarget);
                    dirty = true;
                }
                if theme::secondary_button(ui, "Rest Fully", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: leave combat and rest until HP and MP are full.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::Rest { full: true });
                    dirty = true;
                }
            });
        });
        dirty
    }

    fn card_kill_for_items(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Kill For Items", |ui| {
            theme::segmented_switch(
                ui,
                &mut self.kf_is_temp,
                "Items",
                "Temp items",
                ui.available_width(),
            )
            .on_hover_text("Count normal inventory items, or temporary quest items.");
            ui.add_space(crate::theme::Space::XXS);
            theme::checkbox(ui, &mut self.kf_hunt, "Hunt monster")
                .on_hover_text("Walk to the monster's cell first if it is elsewhere.");
            theme::text_input(ui, &mut self.kf_monster, "Monster (* = any)", f32::INFINITY)
                .on_hover_text("Name of the monster to fight. * means any monster.");
            ui.add_space(crate::theme::Space::XXS);
            theme::text_input(ui, &mut self.kf_item, "Item name", f32::INFINITY)
                .on_hover_text("Item to collect. Separate several items with commas.");
            ui.add_space(crate::theme::Space::XXS);
            theme::text_input(ui, &mut self.kf_qty, "Quantity (* = any)", f32::INFINITY)
                .on_hover_text("How many to collect. * means at least one.");
            ui.add_space(crate::theme::Space::XS);
            if theme::secondary_button(ui, "+ Kill For Items", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Adds a step: keep fighting until you hold the items.")
                .clicked()
                && !self.kf_item.trim().is_empty()
            {
                let item = self.kf_item.trim().to_string();
                if !self.kf_is_temp && !cfg.drops.iter().any(|d| d.eq_ignore_ascii_case(&item)) {
                    cfg.drops.push(item.clone());
                }
                self.push_command(
                    cfg,
                    BotCommand::KillFor {
                        monster: non_empty_or(&self.kf_monster, "*"),
                        item_name: item,
                        quantity: non_empty_or(&self.kf_qty, "*"),
                        is_temp: self.kf_is_temp,
                        hunt: self.kf_hunt,
                        quest_id: 0,
                    },
                );
                dirty = true;
            }
        });
        dirty
    }

    fn card_special_handlers(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Special Handlers", |ui| {
            let mut sp_on = self.bot.special_handler.is_enabled();
            self.special_zone = self.bot.special_handler.zone();
            ui.horizontal(|ui| {
                if theme::checkbox(ui, &mut sp_on, "Enabled")
                    .on_hover_text("Turn the boss helper on or off right now.")
                    .changed()
                {
                    self.bot.special_handler.set_enabled(sp_on);
                }
                let cb_w = ui.available_width().max(60.0);
                let prev = self.special_zone;
                theme::dropdown(
                    ui,
                    "special_zone_cb",
                    self.special_zone.display_name(),
                    cb_w,
                    |ui| {
                        for &z in SpecialZone::ALL {
                            ui.selectable_value(&mut self.special_zone, z, z.display_name());
                        }
                    },
                )
                .response
                .on_hover_text("Pick which boss fight the helper handles.");
                if self.special_zone != prev {
                    self.bot.special_handler.set_zone(self.special_zone);
                }
            });
            ui.add_space(crate::theme::Space::XS);
            let third = ((ui.available_width() - 8.0) / 3.0).max(46.0);
            let zone_name = self.special_zone.display_name().to_string();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::Space::XS;
                if theme::secondary_button(ui, "Start", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: turn the boss helper on.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::SpecialHandler {
                            zone: zone_name.clone(),
                            mode: SpecialMode::Start,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Stop", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: turn the boss helper off.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::SpecialHandler {
                            zone: zone_name.clone(),
                            mode: SpecialMode::Stop,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Switch", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: change the helper to this boss fight.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::SpecialHandler {
                            zone: zone_name,
                            mode: SpecialMode::Switch,
                        },
                    );
                    dirty = true;
                }
            });
        });
        dirty
    }
}
