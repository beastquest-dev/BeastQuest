//! Bot Manager - skill cards, shown on the Combat tab (composed in `combat.rs`).

use super::{BotManagerWindow, group_box};
use crate::theme;
use egui::{RichText, Ui};
use grimlite_bot::gbot::{BotCommand, BotConfig, SkillEntry};

impl BotManagerWindow {
    pub(super) fn card_skill_rotation(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Skill Rotation", |ui| {
            ui.label(RichText::new("Quick add to the Skills list").small().weak());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::Space::XS;
                for idx in 1..=4 {
                    if theme::secondary_button(ui, &idx.to_string(), [30.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text(format!("Add skill {idx} to the rotation."))
                        .clicked()
                    {
                        cfg.skills.push(SkillEntry {
                            text: format!("Skill {idx}"),
                            index: idx.to_string(),
                            skill_type: 0,
                            ..Default::default()
                        });
                        dirty = true;
                    }
                }
                let rem = ui.available_width().max(58.0);
                if theme::secondary_button(ui, "All (1-4)", [rem, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Add skills 1 to 4 to the rotation.")
                    .clicked()
                {
                    for idx in 1..=4 {
                        cfg.skills.push(SkillEntry {
                            text: format!("Skill {idx}"),
                            index: idx.to_string(),
                            skill_type: 0,
                            ..Default::default()
                        });
                    }
                    dirty = true;
                }
            });

            ui.add_space(crate::theme::Space::XS);
            ui.separator();
            ui.add_space(crate::theme::Space::XXS);
            ui.label(RichText::new("Safe skill rule").small().weak());

            ui.horizontal(|ui| {
                ui.label("Slot");
                theme::num_input(ui, &mut self.skill_idx, 0..=5, 38.0)
                    .on_hover_text("Which skill button to press.");
                ui.label("Stat");
                theme::segmented_switch(ui, &mut self.safe_is_mp, "HP", "MP", 84.0)
                    .on_hover_text("Watch your health (HP) or your mana (MP).");
            });
            ui.horizontal(|ui| {
                ui.label("When");
                let mut is_greater = !self.safe_lower;
                theme::segmented_switch(ui, &mut is_greater, "At most", "At least", 132.0)
                    .on_hover_text("Fire when the stat is at most, or at least, the percent.");
                self.safe_lower = !is_greater;
                theme::num_input(ui, &mut self.safe_threshold, 1..=100, 40.0)
                    .on_hover_text("Percent of full HP or MP.");
                ui.label("%");
            });
            ui.add_space(crate::theme::Space::XS);
            if theme::secondary_button(ui, "+ Add Safe Skill", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Adds a skill that only fires when your HP or MP matches.")
                .clicked()
            {
                let stat = if self.safe_is_mp { "MP" } else { "HP" };
                let cmp = if self.safe_lower { "<=" } else { ">=" };
                cfg.skills.push(SkillEntry {
                    text: format!(
                        "[Safe {stat} {cmp} {}%] Skill {}",
                        self.safe_threshold, self.skill_idx
                    ),
                    index: self.skill_idx.to_string(),
                    skill_type: 1,
                    safe_type: if self.safe_lower { 0 } else { 1 },
                    is_safe_mp: self.safe_is_mp,
                    safe_value: self.safe_threshold,
                    safe_health: !self.safe_is_mp,
                    safe_mana: self.safe_is_mp,
                });
                dirty = true;
            }

            ui.add_space(crate::theme::Space::XS);
            ui.separator();
            // The one place to edit `cfg.skill_delay` (it used to be duplicated in Options).
            ui.horizontal(|ui| {
                ui.label("Skill delay");
                if theme::num_input(ui, &mut cfg.skill_delay, 0..=5000, 62.0)
                    .on_hover_text("Wait between skill casts, in milliseconds.")
                    .changed()
                {
                    dirty = true;
                }
                ui.label("ms");
            });
        });
        dirty
    }

    pub(super) fn card_skill_command(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Skill Command", |ui| {
            ui.label(RichText::new("Target monster").small().weak());
            theme::text_input(
                ui,
                &mut self.skill_cmd_monster,
                "Monster (* = any)",
                f32::INFINITY,
            )
            .on_hover_text("Monster to target first. * means any monster.");
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                ui.label("Skill slot");
                theme::num_input(ui, &mut self.skill_cmd_idx, 0..=5, 42.0)
                    .on_hover_text("Which skill button to press.");
                theme::checkbox(ui, &mut self.skill_cmd_wait, "Wait")
                    .on_hover_text("Wait until the skill is ready before using it.");
                theme::checkbox(ui, &mut self.skill_cmd_force, "Force")
                    .on_hover_text("Use the skill even when you have no target.");
            });
            ui.add_space(crate::theme::Space::XS);
            if theme::secondary_button(ui, "+ Add Skill Command", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Adds a step: use one skill on a monster.")
                .clicked()
            {
                let mon = self.skill_cmd_monster.trim();
                self.push_command(
                    cfg,
                    BotCommand::UseSkill {
                        monster: if mon.is_empty() {
                            "*".to_string()
                        } else {
                            mon.to_string()
                        },
                        index: self.skill_cmd_idx.to_string(),
                        wait: self.skill_cmd_wait,
                        force: self.skill_cmd_force,
                    },
                );
                dirty = true;
            }
        });
        dirty
    }

    pub(super) fn card_skill_set_label(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Skill Set Label", |ui| {
            theme::text_input(
                ui,
                &mut self.skill_set_name,
                "Skill set name (e.g. Boss, Farm)",
                f32::INFINITY,
            )
            .on_hover_text("Name of a skill group inside the Skills list.");
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
                if theme::secondary_button(ui, "+ Add Label", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a group heading to the Skills list.")
                    .clicked()
                    && !self.skill_set_name.trim().is_empty()
                {
                    cfg.skills.push(SkillEntry {
                        text: format!("[{}]", self.skill_set_name.trim()),
                        index: String::new(),
                        skill_type: 2,
                        ..Default::default()
                    });
                    dirty = true;
                }
                if theme::secondary_button(ui, "Use Skill Set", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: switch to the skill group with this name.")
                    .clicked()
                    && !self.skill_set_name.trim().is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::SkillSet {
                            name: self.skill_set_name.trim().to_string(),
                        },
                    );
                    dirty = true;
                }
            });
        });
        dirty
    }
}
