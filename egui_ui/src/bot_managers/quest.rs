//! Bot Manager - quest cards, shown on the Items & Quests tab (composed in `item.rs`).

use super::{BotManagerWindow, group_box};
use crate::theme;
use egui::Ui;
use grimlite_bot::gbot::{BotCommand, BotConfig, QuestEntry};

impl BotManagerWindow {
    pub(super) fn card_quest_commands(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Quest Commands", |ui| {
            ui.horizontal(|ui| {
                ui.label("Quest ID");
                let w = ui.available_width().max(70.0);
                theme::text_input(ui, &mut self.quest_id, "e.g. 555", w)
                    .on_hover_text("Number of the quest.");
            });
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                ui.label("Reward");
                theme::text_input(ui, &mut self.quest_item_id, "-1 = any", 68.0)
                    .on_hover_text("Reward item number. -1 picks any reward.");
                ui.add_space(crate::theme::Space::XS);
                ui.label("Qty");
                theme::num_input(ui, &mut self.quest_complete_qty, -1..=999, 44.0)
                    .on_hover_text("How many times to turn in. -1 means the maximum.");
            });
            ui.add_space(crate::theme::Space::SM);
            let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "Accept Quest", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: accept this quest.")
                    .clicked()
                    && let Ok(id) = self.quest_id.trim().parse::<i32>()
                {
                    self.push_command(cfg, BotCommand::AcceptQuest { quest_id: id });
                    dirty = true;
                }
                if theme::secondary_button(ui, "Complete", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: turn in this quest for its reward.")
                    .clicked()
                    && let Ok(id) = self.quest_id.trim().parse::<i32>()
                {
                    let item_id = self.quest_item_id.trim().parse::<i32>().unwrap_or(-1);
                    let qty = if self.quest_complete_qty == 0 {
                        1
                    } else {
                        self.quest_complete_qty
                    };
                    self.push_command(
                        cfg,
                        BotCommand::CompleteQuest {
                            quest_id: id,
                            item_id,
                            qty,
                        },
                    );
                    dirty = true;
                }
            });
        });
        dirty
    }

    pub(super) fn card_auto_quest_list(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Auto-Quest List", |ui| {
            ui.horizontal(|ui| {
                ui.label("Quest ID");
                let w = ui.available_width().max(70.0);
                theme::text_input(ui, &mut self.auto_quest_id, "e.g. 555", w)
                    .on_hover_text("Quest to accept and turn in automatically.");
            });
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                ui.label("Reward ID");
                let w = ui.available_width().max(70.0);
                theme::text_input(ui, &mut self.auto_quest_item_id, "-1 = any", w)
                    .on_hover_text("Reward item number. -1 picks any reward.");
            });
            ui.add_space(crate::theme::Space::SM);
            if theme::secondary_button(ui, "+ Add To Quest List", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Add to the Quests list. It runs by itself while the bot runs.")
                .clicked()
                && let Ok(id) = self.auto_quest_id.trim().parse::<i32>()
            {
                let item = self.auto_quest_item_id.trim();
                let item_opt = if item.is_empty() || item == "-1" {
                    None
                } else {
                    Some(item.to_string())
                };
                if !cfg.quests.iter().any(|q| q.id == id) {
                    cfg.quests.push(QuestEntry {
                        id,
                        item_id: item_opt,
                        safe_relogin: false,
                    });
                    dirty = true;
                }
            }
            ui.add_space(crate::theme::Space::XS);
            let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "+ Add Step", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step that starts handling this quest automatically.")
                    .clicked()
                    && let Ok(id) = self.auto_quest_id.trim().parse::<i32>()
                {
                    let item_id = self.auto_quest_item_id.trim().parse::<i32>().unwrap_or(-1);
                    self.push_command(
                        cfg,
                        BotCommand::AddQuestList {
                            quest_id: id,
                            item_id,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "+ Remove Step", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step that stops handling this quest automatically.")
                    .clicked()
                    && let Ok(id) = self.auto_quest_id.trim().parse::<i32>()
                {
                    self.push_command(cfg, BotCommand::RemoveQuestList { quest_id: id });
                    dirty = true;
                }
            });
        });
        dirty
    }
}
