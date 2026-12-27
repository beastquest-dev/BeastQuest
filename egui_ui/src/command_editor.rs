//! Detached Command Editor window opened by double-clicking any item in the Bot Manager list.

use crate::show_detached_window_sized;
use crate::theme::{self, Palette};
use egui::{Context, RichText, TextEdit, Ui};
use grimlite_bot::gbot::{
    BotCommand, BotConfig, IndexOp, IntOp, QuestEntry, SkillEntry, SpecialMode, StatementKind,
    WhitelistAction,
};
use grimlite_bot::handlers::SpecialZone;

#[derive(Clone)]
pub enum EditTarget {
    Command {
        index: usize,
        draft: BotCommand,
        unknown_json: String,
    },
    Skill {
        index: usize,
        draft: SkillEntry,
    },
    Quest {
        index: usize,
        draft: QuestEntry,
        item_id_text: String,
    },
    Drop {
        index: usize,
        draft: String,
    },
    Item {
        index: usize,
        draft: String,
    },
}

#[derive(Default)]
pub struct CommandEditorWindow {
    target: Option<EditTarget>,
    error: String,
}

impl CommandEditorWindow {
    pub fn open_command(&mut self, index: usize, cmd: BotCommand) {
        let unknown_json = match &cmd {
            BotCommand::Unknown { raw, .. } => {
                serde_json::to_string_pretty(raw).unwrap_or_default()
            }
            _ => String::new(),
        };
        self.error.clear();
        self.target = Some(EditTarget::Command {
            index,
            draft: cmd,
            unknown_json,
        });
    }

    pub fn open_skill(&mut self, index: usize, skill: SkillEntry) {
        self.error.clear();
        self.target = Some(EditTarget::Skill {
            index,
            draft: skill,
        });
    }

    pub fn open_quest(&mut self, index: usize, quest: QuestEntry) {
        let item_id_text = quest.item_id.clone().unwrap_or_default();
        self.error.clear();
        self.target = Some(EditTarget::Quest {
            index,
            draft: quest,
            item_id_text,
        });
    }

    pub fn open_drop(&mut self, index: usize, name: String) {
        self.error.clear();
        self.target = Some(EditTarget::Drop { index, draft: name });
    }

    pub fn open_item(&mut self, index: usize, name: String) {
        self.error.clear();
        self.target = Some(EditTarget::Item { index, draft: name });
    }

    pub fn close(&mut self) {
        self.target = None;
        self.error.clear();
    }

    /// Shows the detached Command Editor window if active. Returns `true` if `cfg` was modified.
    pub fn show(&mut self, ctx: &Context, cfg: &mut BotConfig) -> bool {
        let Some(mut target) = self.target.take() else {
            return false;
        };

        let title = match &target {
            EditTarget::Command { index, .. } => format!("Command Editor #{index:02}"),
            EditTarget::Skill { index, .. } => format!("Skill Editor #{index:02}"),
            EditTarget::Quest { index, .. } => format!("Quest Editor #{index:02}"),
            EditTarget::Drop { index, .. } => format!("Drop Editor #{index:02}"),
            EditTarget::Item { index, .. } => format!("Item Editor #{index:02}"),
        };

        let mut open = true;
        let mut saved = false;
        let mut cancelled = false;
        let mut err_msg = std::mem::take(&mut self.error);

        show_detached_window_sized(
            ctx,
            "grimlite_command_editor",
            &title,
            [400.0, 260.0],
            Some([340.0, 190.0]),
            &mut open,
            |ui| {
                crate::theme::comfortable(ui);

                egui::Panel::bottom("cmd_editor_footer")
                    .resizable(false)
                    .show_separator_line(true)
                    .show(ui, |ui| {
                        ui.add_space(crate::theme::Space::XS);
                        ui.horizontal(|ui| {
                            if !err_msg.is_empty() {
                                ui.label(
                                    RichText::new(&err_msg)
                                        .small()
                                        .color(Palette::DANGER),
                                );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .button("Cancel")
                                        .on_hover_text("Close without saving changes")
                                        .clicked()
                                    {
                                        cancelled = true;
                                    }
                                    if theme::primary_button(ui, "Save", [64.0, crate::theme::Space::CONTROL_H_COMPACT])
                                        .on_hover_text("Save your changes to the list")
                                        .clicked()
                                    {
                                        saved = true;
                                    }
                                },
                            );
                        });
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(
                                "Change this entry, then press Save to update the list.",
                            )
                            .small()
                            .color(Palette::TEXT_MUTED),
                        );
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| match &mut target {
                                EditTarget::Command {
                                    draft,
                                    unknown_json,
                                    ..
                                } => render_command_fields(ui, draft, unknown_json),
                                EditTarget::Skill { draft, .. } => render_skill_fields(ui, draft),
                                EditTarget::Quest {
                                    draft,
                                    item_id_text,
                                    ..
                                } => render_quest_fields(ui, draft, item_id_text),
                                EditTarget::Drop { draft, .. } => {
                                    ui.label("Drop Item Name:");
                                    ui.add(
                                        TextEdit::singleline(draft)
                                            .desired_width(f32::INFINITY),
                                    )
                                    .on_hover_text("Exact name of the item to pick up");
                                }
                                EditTarget::Item { draft, .. } => {
                                    ui.label("Bank Item Name:");
                                    ui.add(
                                        TextEdit::singleline(draft)
                                            .desired_width(f32::INFINITY),
                                    )
                                    .on_hover_text("Exact name of the item to move to or from the bank");
                                }
                            });
                    });
            },
        );

        let mut dirty = false;
        if saved {
            match apply_target(&mut target, cfg) {
                Ok(()) => {
                    dirty = true;
                    open = false;
                }
                Err(e) => {
                    err_msg = e;
                }
            }
        }

        self.error = err_msg;
        if open && !cancelled && !dirty {
            self.target = Some(target);
        }
        dirty
    }
}

fn apply_target(target: &mut EditTarget, cfg: &mut BotConfig) -> Result<(), String> {
    match target {
        EditTarget::Command {
            index,
            draft,
            unknown_json,
        } => {
            if let BotCommand::Unknown { raw, .. } = draft {
                let parsed: serde_json::Value = serde_json::from_str(unknown_json)
                    .map_err(|e| format!("Invalid JSON: {e}"))?;
                *raw = parsed;
            }
            if *index < cfg.commands.len() {
                cfg.commands[*index] = draft.clone();
                Ok(())
            } else {
                Err("Command index out of range".into())
            }
        }
        EditTarget::Skill { index, draft } => {
            if *index < cfg.skills.len() {
                cfg.skills[*index] = draft.clone();
                Ok(())
            } else {
                Err("Skill index out of range".into())
            }
        }
        EditTarget::Quest {
            index,
            draft,
            item_id_text,
        } => {
            let trimmed = item_id_text.trim();
            draft.item_id = if trimmed.is_empty() || trimmed == "-1" {
                None
            } else {
                Some(trimmed.to_string())
            };
            if *index < cfg.quests.len() {
                cfg.quests[*index] = draft.clone();
                Ok(())
            } else {
                Err("Quest index out of range".into())
            }
        }
        EditTarget::Drop { index, draft } => {
            if *index < cfg.drops.len() {
                cfg.drops[*index] = draft.trim().to_string();
                Ok(())
            } else {
                Err("Drop index out of range".into())
            }
        }
        EditTarget::Item { index, draft } => {
            if *index < cfg.items.len() {
                cfg.items[*index] = draft.trim().to_string();
                Ok(())
            } else {
                Err("Item index out of range".into())
            }
        }
    }
}

fn render_skill_fields(ui: &mut Ui, s: &mut SkillEntry) {
    egui::Grid::new("skill_editor_grid")
        .num_columns(2)
        .spacing(crate::theme::Space::GRID)
        .show(ui, |ui| {
            ui.label("Text / Name:");
            ui.add(TextEdit::singleline(&mut s.text).desired_width(220.0))
                .on_hover_text("Name shown for this skill in the list");
            ui.end_row();

            ui.label("Index:");
            ui.add(TextEdit::singleline(&mut s.index).desired_width(80.0))
                .on_hover_text("Skill slot number this entry uses");
            ui.end_row();

            ui.label("Type:");
            let skill_type_resp = theme::dropdown(
                ui,
                "edit_skill_type",
                match s.skill_type {
                    1 => "Safe Skill (1)",
                    2 => "Skill Set Label (2)",
                    _ => "Normal (0)",
                },
                150.0,
                |ui| {
                    ui.selectable_value(&mut s.skill_type, 0, "Normal (0)");
                    ui.selectable_value(&mut s.skill_type, 1, "Safe Skill (1)");
                    ui.selectable_value(&mut s.skill_type, 2, "Skill Set Label (2)");
                },
            );
            skill_type_resp.response.on_hover_text(
                "Normal always fires. Safe Skill fires when health or mana is low",
            );
            ui.end_row();

            ui.label("Safe %:");
            theme::num_input(ui, &mut s.safe_value, 0..=100, 60.0)
                .on_hover_text("Use this skill when the bar drops to this percent");
            ui.end_row();

            ui.label("Safe Target:");
            ui.horizontal(|ui| {
                crate::theme::checkbox(ui, &mut s.safe_health, "HP")
                    .on_hover_text("Watch your health bar");
                crate::theme::checkbox(ui, &mut s.safe_mana, "MP")
                    .on_hover_text("Watch your mana bar");
            });
            ui.end_row();
        });
}

fn render_quest_fields(ui: &mut Ui, q: &mut QuestEntry, item_id_text: &mut String) {
    egui::Grid::new("quest_editor_grid")
        .num_columns(2)
        .spacing(crate::theme::Space::GRID)
        .show(ui, |ui| {
            ui.label("Quest ID:");
            theme::num_input(ui, &mut q.id, 0..=999_999, 90.0)
                .on_hover_text("Number of the quest");
            ui.end_row();

            ui.label("Reward Item ID:");
            ui.add(
                TextEdit::singleline(item_id_text)
                    .hint_text("Empty or -1 = any")
                    .desired_width(140.0),
            )
            .on_hover_text("Item you pick as the reward. Empty takes any");
            ui.end_row();

            ui.label("Safe Relogin:");
            crate::theme::checkbox(ui, &mut q.safe_relogin, "");
            ui.end_row();
        });
}

fn render_command_fields(ui: &mut Ui, cmd: &mut BotCommand, unknown_json: &mut String) {
    egui::Grid::new("cmd_editor_grid")
        .num_columns(2)
        .spacing(crate::theme::Space::GRID)
        .show(ui, |ui| match cmd {
            BotCommand::Kill { monster, hunt } => {
                ui.label("Monster:");
                ui.add(TextEdit::singleline(monster).desired_width(230.0))
                    .on_hover_text("Name of the monster. Use * for any monster");
                ui.end_row();
                ui.label("Hunt:");
                crate::theme::checkbox(ui, hunt, "Hunt monster across cells")
                    .on_hover_text("Move to the cell where the monster is");
                ui.end_row();
            }
            BotCommand::Attack { monster } => {
                ui.label("Monster:");
                ui.add(TextEdit::singleline(monster).desired_width(230.0))
                    .on_hover_text("Name of the monster. Use * for any monster");
                ui.end_row();
            }
            BotCommand::KillFor {
                monster,
                item_name,
                quantity,
                is_temp,
                hunt,
                quest_id,
            } => {
                ui.label("Monster:");
                ui.add(TextEdit::singleline(monster).desired_width(230.0))
                    .on_hover_text("Name of the monster. Use * for any monster");
                ui.end_row();
                if *quest_id > 0 {
                    ui.label("Until:");
                    ui.label(format!("Quest {quest_id} can be turned in. The item below is not used."));
                    ui.end_row();
                }
                ui.label("Item Name:");
                ui.add(TextEdit::singleline(item_name).desired_width(230.0))
                    .on_hover_text("Exact name of the item");
                ui.end_row();
                ui.label("Quantity:");
                ui.add(TextEdit::singleline(quantity).desired_width(120.0))
                    .on_hover_text("How many of the item you want to have");
                ui.end_row();
                ui.label("Temp Item:");
                crate::theme::checkbox(ui, is_temp, "Temp inventory")
                    .on_hover_text("Count the item in the temporary inventory");
                ui.end_row();
                ui.label("Hunt:");
                crate::theme::checkbox(ui, hunt, "Hunt monster across cells")
                    .on_hover_text("Move to the cell where the monster is");
                ui.end_row();
            }
            BotCommand::ShortHunt {
                map,
                cell,
                pad,
                monster,
                item_name,
                quantity,
                is_temp,
                delay_after_kill,
            } => {
                ui.label("Map:");
                ui.add(TextEdit::singleline(map).desired_width(230.0))
                    .on_hover_text("Map name, like battleon or whitemap-1234");
                ui.end_row();
                ui.label("Cell / Pad:");
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(cell).desired_width(105.0))
                        .on_hover_text("Cell to fight in. Separate several with commas");
                    ui.add(TextEdit::singleline(pad).desired_width(105.0))
                        .on_hover_text("Spot in the cell where you appear, like Spawn");
                });
                ui.end_row();
                ui.label("Monster:");
                ui.add(TextEdit::singleline(monster).desired_width(230.0))
                    .on_hover_text("Name of the monster. Use * for any monster");
                ui.end_row();
                ui.label("Item Name:");
                ui.add(TextEdit::singleline(item_name).desired_width(230.0))
                    .on_hover_text("Exact name of the item");
                ui.end_row();
                ui.label("Quantity:");
                ui.add(TextEdit::singleline(quantity).desired_width(100.0))
                    .on_hover_text("How many of the item you want to have");
                ui.end_row();
                ui.label("Temp / Delay:");
                ui.horizontal(|ui| {
                    crate::theme::checkbox(ui, is_temp, "Temp")
                        .on_hover_text("Count the item in the temporary inventory");
                    ui.label("Delay:");
                    theme::num_input(ui, delay_after_kill, 0..=30_000, 65.0)
                        .on_hover_text("Wait this long after each kill, in thousandths of a second");
                    ui.label("ms");
                });
                ui.end_row();
            }
            BotCommand::QuestHunt {
                map,
                cell,
                pad,
                monster,
                item_name,
                quantity,
                quest_id,
            } => {
                ui.label("Map:");
                ui.add(TextEdit::singleline(map).desired_width(230.0))
                    .on_hover_text("Map name, like battleon or whitemap-1234");
                ui.end_row();
                ui.label("Cell / Pad:");
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(cell).desired_width(105.0))
                        .on_hover_text("Cell to fight in. Separate several with commas");
                    ui.add(TextEdit::singleline(pad).desired_width(105.0))
                        .on_hover_text("Spot in the cell where you appear, like Spawn");
                });
                ui.end_row();
                ui.label("Monster:");
                ui.add(TextEdit::singleline(monster).desired_width(230.0))
                    .on_hover_text("Name of the monster. Use * for any monster");
                ui.end_row();
                ui.label("Item Name:");
                ui.add(TextEdit::singleline(item_name).desired_width(230.0))
                    .on_hover_text("Exact name of the item");
                ui.end_row();
                ui.label("Quantity:");
                ui.add(TextEdit::singleline(quantity).desired_width(100.0))
                    .on_hover_text("How many of the item you want to have");
                ui.end_row();
                ui.label("Quest ID:");
                theme::num_input(ui, quest_id, 0..=999_999, 90.0)
                    .on_hover_text("Number of the quest");
                ui.end_row();
            }
            BotCommand::UseSkill {
                monster,
                index,
                wait,
                force,
            } => {
                ui.label("Monster:");
                ui.add(TextEdit::singleline(monster).desired_width(220.0))
                    .on_hover_text("Name of the monster. Use * for any monster");
                ui.end_row();
                ui.label("Skill Index:");
                ui.add(TextEdit::singleline(index).desired_width(100.0))
                    .on_hover_text("Skill slot to use, from 1 to 5");
                ui.end_row();
                ui.label("Options:");
                ui.horizontal(|ui| {
                    crate::theme::checkbox(ui, wait, "Wait for cooldown")
                        .on_hover_text("Wait until the skill is ready before using it");
                    crate::theme::checkbox(ui, force, "Force use")
                        .on_hover_text("Use the skill even if no monster is targeted");
                });
                ui.end_row();
            }
            BotCommand::SkillSet { name }
            | BotCommand::Label { name }
            | BotCommand::GotoLabel { name } => {
                ui.label("Name:");
                ui.add(TextEdit::singleline(name).desired_width(230.0))
                    .on_hover_text("Name used to find this entry again");
                ui.end_row();
            }
            BotCommand::ChainAct { action } => {
                ui.label("Step:");
                ui.label(action.describe());
                ui.end_row();
            }
            BotCommand::Rest { full } => {
                ui.label("Full Rest:");
                crate::theme::checkbox(ui, full, "Wait until full HP & MP")
                    .on_hover_text("Keep resting until health and mana are full");
                ui.end_row();
            }
            BotCommand::Join { map, cell, pad } => {
                ui.label("Map:");
                ui.add(TextEdit::singleline(map).desired_width(230.0))
                    .on_hover_text("Map name, like battleon or whitemap-1234");
                ui.end_row();
                ui.label("Cell:");
                ui.add(TextEdit::singleline(cell).desired_width(160.0))
                    .on_hover_text("Cell name inside the map, like Enter");
                ui.end_row();
                ui.label("Pad:");
                ui.add(TextEdit::singleline(pad).desired_width(160.0))
                    .on_hover_text("Spot inside the cell where you appear, like Spawn");
                ui.end_row();
            }
            BotCommand::MoveToCell { cell, pad } => {
                ui.label("Cell:");
                ui.add(TextEdit::singleline(cell).desired_width(180.0))
                    .on_hover_text("Cell name inside the map, like Enter");
                ui.end_row();
                ui.label("Pad:");
                ui.add(TextEdit::singleline(pad).desired_width(180.0))
                    .on_hover_text("Spot inside the cell where you appear, like Spawn");
                ui.end_row();
            }
            BotCommand::Walk { x, y } => {
                ui.label("X:");
                theme::num_input(ui, x, 0..=960, 70.0)
                    .on_hover_text("Horizontal spot on the map to walk to");
                ui.end_row();
                ui.label("Y:");
                theme::num_input(ui, y, 0..=550, 70.0)
                    .on_hover_text("Vertical spot on the map to walk to");
                ui.end_row();
            }
            BotCommand::GetDrop { item_name }
            | BotCommand::Sell { item_name }
            | BotCommand::Equip { item_name } => {
                ui.label("Item Name:");
                ui.add(TextEdit::singleline(item_name).desired_width(230.0))
                    .on_hover_text("Exact name of the item");
                ui.end_row();
            }
            BotCommand::LoadShop { shop_id } => {
                ui.label("Shop ID:");
                theme::num_input(ui, shop_id, 0..=999_999, 90.0)
                    .on_hover_text("Number of the shop");
                ui.end_row();
            }
            BotCommand::Buy {
                shop_id,
                item_name,
                qty,
                by_id,
                item_id,
                shop_item_id,
            } => {
                ui.label("Mode:");
                theme::segmented_switch(ui, by_id, "Item Name", "Item ID", 170.0)
                    .on_hover_text("Find the item to buy by its name or by its number");
                ui.end_row();
                ui.label("Shop ID:");
                theme::num_input(ui, shop_id, 0..=999_999, 90.0)
                    .on_hover_text("Number of the shop");
                ui.end_row();
                if *by_id {
                    ui.label("Item ID:");
                    theme::num_input(ui, item_id, 0..=999_999, 90.0)
                        .on_hover_text("Number of the item");
                    ui.end_row();
                    ui.label("Shop Item ID:");
                    theme::num_input(ui, shop_item_id, 0..=999_999, 90.0)
                        .on_hover_text("Number of the item inside the shop");
                } else {
                    ui.label("Item Name:");
                    ui.add(TextEdit::singleline(item_name).desired_width(230.0))
                        .on_hover_text("Exact name of the item");
                }
                ui.end_row();
                ui.label("Quantity:");
                theme::num_input(ui, qty, 1..=9999, 70.0)
                    .on_hover_text("How many to buy");
                ui.end_row();
            }
            BotCommand::BankTransfer { item_name, to_bank } => {
                ui.label("Item Name:");
                ui.add(TextEdit::singleline(item_name).desired_width(230.0))
                    .on_hover_text("Exact name of the item");
                ui.end_row();
                ui.label("Direction:");
                crate::theme::checkbox(ui, to_bank, "Move to bank (unchecked moves to inventory)")
                    .on_hover_text("Checked moves to the bank. Unchecked moves to your bag");
                ui.end_row();
            }
            BotCommand::MapItem { item_id } => {
                ui.label("Map Item ID:");
                theme::num_input(ui, item_id, 0..=999_999, 90.0)
                    .on_hover_text("Number of the map item to grab");
                ui.end_row();
            }
            BotCommand::Whitelist { item_name, action } => {
                ui.label("Item Name:");
                ui.add(TextEdit::singleline(item_name).desired_width(230.0))
                    .on_hover_text("Exact name of the item");
                ui.end_row();
                ui.label("Action:");
                theme::dropdown(ui, "edit_whitelist_action", action.label(), 210.0, |ui| {
                    for a in WhitelistAction::ALL {
                        ui.selectable_value(action, a, a.label());
                    }
                })
                .response
                .on_hover_text("The item name is used only by Add item and Remove item");
                ui.end_row();
            }
            BotCommand::AcceptQuest { quest_id } | BotCommand::RemoveQuestList { quest_id } => {
                ui.label("Quest ID:");
                theme::num_input(ui, quest_id, 0..=999_999, 90.0)
                    .on_hover_text("Number of the quest");
                ui.end_row();
            }
            BotCommand::AddQuestList { quest_id, item_id } => {
                ui.label("Quest ID:");
                theme::num_input(ui, quest_id, 0..=999_999, 90.0)
                    .on_hover_text("Number of the quest");
                ui.end_row();
                ui.label("Reward Item ID:");
                theme::num_input(ui, item_id, -1..=999_999, 90.0)
                    .on_hover_text("Reward item number. Use -1 for any reward");
                ui.end_row();
            }
            BotCommand::CompleteQuest {
                quest_id,
                item_id,
                qty,
            } => {
                ui.label("Quest ID:");
                theme::num_input(ui, quest_id, 0..=999_999, 90.0)
                    .on_hover_text("Number of the quest");
                ui.end_row();
                ui.label("Reward Item ID:");
                theme::num_input(ui, item_id, -1..=999_999, 90.0)
                    .on_hover_text("Reward item number. Use -1 for any reward");
                ui.end_row();
                ui.label("Qty (-1 = Max):");
                theme::num_input(ui, qty, -1..=999, 90.0)
                    .on_hover_text("How many times to turn in. -1 means as many as possible");
                ui.end_row();
            }
            BotCommand::Delay { ms } => {
                ui.label("Delay (ms):");
                theme::num_input(ui, ms, 0..=600_000, 90.0)
                    .on_hover_text("How long to wait, in thousandths of a second");
                ui.end_row();
            }
            BotCommand::Index { index, op } => {
                ui.label("Mode:");
                theme::dropdown(
                    ui,
                    "edit_index_op",
                    match op {
                        IndexOp::Up => "Jump back",
                        IndexOp::Down => "Jump forward",
                        IndexOp::Goto => "Jump to number",
                    },
                    130.0,
                    |ui| {
                        ui.selectable_value(op, IndexOp::Up, "Jump back");
                        ui.selectable_value(op, IndexOp::Down, "Jump forward");
                        ui.selectable_value(op, IndexOp::Goto, "Jump to number");
                    },
                )
                .response
                .on_hover_text("Jump back or forward by some commands, or to a set one");
                ui.end_row();
                ui.label("Index:");
                theme::num_input(ui, index, 0..=9999, 80.0)
                    .on_hover_text("Number of the command to move by or jump to");
                ui.end_row();
            }
            BotCommand::Packet {
                packet,
                to_client,
                spam_times,
                delay_ms,
            } => {
                ui.label("Packet:");
                ui.add(TextEdit::singleline(packet).desired_width(240.0))
                    .on_hover_text("The packet text to send");
                ui.end_row();
                ui.label("To Client:");
                crate::theme::checkbox(ui, to_client, "Send to game client")
                    .on_hover_text("Send the packet to your game instead of the server");
                ui.end_row();
                ui.label("Spam Times:");
                theme::num_input(ui, spam_times, 1..=1000, 70.0)
                    .on_hover_text("How many times to send the packet");
                ui.end_row();
                ui.label("Delay (ms):");
                theme::num_input(ui, delay_ms, 0..=60_000, 80.0)
                    .on_hover_text("Wait between sends, in thousandths of a second");
                ui.end_row();
            }
            BotCommand::Int { name, value, op } => {
                ui.label("Var Name:");
                ui.add(TextEdit::singleline(name).desired_width(180.0))
                    .on_hover_text("Name of the variable");
                ui.end_row();
                ui.label("Value:");
                theme::num_input(ui, value, i32::MIN..=i32::MAX, 90.0)
                    .on_hover_text("Number to set, add or subtract");
                ui.end_row();
                ui.label("Operation:");
                theme::dropdown(ui, "edit_int_op", format!("{op:?}"), 90.0, |ui| {
                    ui.selectable_value(op, IntOp::Set, "Set");
                    ui.selectable_value(op, IntOp::Add, "Add");
                    ui.selectable_value(op, IntOp::Sub, "Sub");
                })
                .response
                .on_hover_text("Set the number, add to it, or subtract from it");
                ui.end_row();
            }
            BotCommand::SetVar { name, value } => {
                ui.label("Var Name:");
                ui.add(TextEdit::singleline(name).desired_width(180.0))
                    .on_hover_text("Name of the variable");
                ui.end_row();
                ui.label("Value:");
                ui.add(TextEdit::singleline(value).desired_width(220.0))
                    .on_hover_text("Value to store in the variable");
                ui.end_row();
            }
            BotCommand::Log { text, debug } => {
                ui.label("Text:");
                ui.add(TextEdit::singleline(text).desired_width(240.0))
                    .on_hover_text("Text to show in the log");
                ui.end_row();
                ui.label("Target:");
                crate::theme::checkbox(ui, debug, "Write to debug log (unchecked writes to script log)")
                    .on_hover_text("Checked writes to the debug log. Unchecked to the script log");
                ui.end_row();
            }
            BotCommand::Blank { text } => {
                ui.label("Text:");
                ui.add(TextEdit::singleline(text).desired_width(240.0))
                    .on_hover_text("Text to show in the log");
                ui.end_row();
            }
            BotCommand::ClientMessage {
                message,
                is_warning,
            } => {
                ui.label("Message:");
                ui.add(TextEdit::singleline(message).desired_width(240.0))
                    .on_hover_text("Message to show on screen");
                ui.end_row();
                ui.label("Type:");
                crate::theme::checkbox(ui, is_warning, "Warning (unchecked = Info)")
                    .on_hover_text("Checked shows a warning. Unchecked shows plain info");
                ui.end_row();
            }
            BotCommand::LoadMap { swf } => {
                ui.label("Map SWF:");
                ui.add(TextEdit::singleline(swf).desired_width(240.0))
                    .on_hover_text("File name of the map to load");
                ui.end_row();
            }
            BotCommand::Provoke { enabled } => {
                ui.label("Provoke:");
                crate::theme::checkbox(ui, enabled, "Make monsters target you")
                    .on_hover_text("Make monsters in the room target you");
                ui.end_row();
            }
            BotCommand::SetFPS { fps } => {
                ui.label("Game FPS:");
                theme::num_input(ui, fps, 1..=60, 60.0)
                    .on_hover_text("Frames per second for the game");
                ui.end_row();
            }
            BotCommand::Beep { times } => {
                ui.label("Times:");
                theme::num_input(ui, times, 1..=50, 70.0)
                    .on_hover_text("How many times to beep");
                ui.end_row();
            }
            BotCommand::GotoPlayer { player_name } => {
                ui.label("Player Name:");
                ui.add(TextEdit::singleline(player_name).desired_width(220.0))
                    .on_hover_text("Name of the player to go to");
                ui.end_row();
            }
            BotCommand::SpecialHandler { zone, mode } => {
                ui.label("Zone:");
                let cur_zone = zone.clone();
                theme::dropdown(ui, "edit_special_zone", cur_zone, 220.0, |ui| {
                    for &z in SpecialZone::ALL {
                        let name = z.display_name().to_string();
                        ui.selectable_value(zone, name.clone(), name);
                    }
                })
                .response
                .on_hover_text("Which boss or event fight the helper should handle");
                ui.end_row();
                ui.label("Mode:");
                theme::dropdown(
                    ui,
                    "edit_special_mode",
                    format!("{mode:?}"),
                    120.0,
                    |ui| {
                        ui.selectable_value(mode, SpecialMode::Start, "Start");
                        ui.selectable_value(mode, SpecialMode::Stop, "Stop");
                        ui.selectable_value(mode, SpecialMode::Switch, "Switch");
                    },
                )
                .response
                .on_hover_text("Start the helper, stop it, or switch to another zone");
                ui.end_row();
            }
            BotCommand::Statement {
                kind,
                value1,
                value2,
            } => {
                ui.label("Condition:");
                theme::dropdown(ui, "edit_stmt_kind", format!("{kind:?}"), 210.0, |ui| {
                    for k in all_statement_kinds() {
                        ui.selectable_value(kind, k.clone(), format!("{k:?}"));
                    }
                })
                .response
                .on_hover_text("If this is false, the next command is skipped");
                ui.end_row();
                ui.label("Value 1:");
                ui.add(TextEdit::singleline(value1).desired_width(220.0))
                    .on_hover_text("First value the condition checks, like an item or map name");
                ui.end_row();
                ui.label("Value 2:");
                ui.add(TextEdit::singleline(value2).desired_width(220.0))
                    .on_hover_text("Second value, like a quantity. Leave empty if not needed");
                ui.end_row();
            }
            BotCommand::LoadBot {
                bot_file_name,
                bot_file_path,
                pass_drop_list,
                pass_skill_preset,
            } => {
                ui.label("File Name:");
                ui.add(TextEdit::singleline(bot_file_name).desired_width(230.0))
                    .on_hover_text("Name of the bot file to load");
                ui.end_row();
                ui.label("File Path:");
                ui.add(TextEdit::singleline(bot_file_path).desired_width(230.0))
                    .on_hover_text("Where the bot file is saved on this computer");
                ui.end_row();
                ui.label("Options:");
                ui.horizontal(|ui| {
                    crate::theme::checkbox(ui, pass_drop_list, "Pass drops")
                        .on_hover_text("Give your drop list to the loaded bot");
                    crate::theme::checkbox(ui, pass_skill_preset, "Pass skills")
                        .on_hover_text("Give your skill list to the loaded bot");
                });
                ui.end_row();
            }
            BotCommand::Unknown { type_name, .. } => {
                ui.label("Raw Type:");
                ui.label(RichText::new(type_name.as_str()).small().weak());
                ui.end_row();
                ui.label("JSON:");
                ui.add(
                    TextEdit::multiline(unknown_json)
                        .desired_rows(6)
                        .desired_width(250.0)
                        .code_editor(),
                )
                .on_hover_text("Raw command data. Edit only if you know the format");
                ui.end_row();
            }
            BotCommand::UseSkillSafe {
                monster,
                index,
                skill,
                wait,
                safe_hp,
                safe_mp,
            } => {
                ui.label("Monster:");
                ui.add(TextEdit::singleline(monster).desired_width(230.0));
                ui.end_row();
                ui.label("Skill slot:");
                ui.add(TextEdit::singleline(index).desired_width(60.0))
                    .on_hover_text("Skill slot 0 to 5, or a [variable]");
                ui.end_row();
                ui.label("Skill name:");
                ui.add(TextEdit::singleline(skill).desired_width(230.0))
                    .on_hover_text("Shown only; the slot decides which skill is used");
                ui.end_row();
                ui.label("Wait:");
                crate::theme::checkbox(ui, wait, "Wait until the skill is ready");
                ui.end_row();
                ui.label("Use at HP %:");
                ui.add(egui::DragValue::new(safe_hp).range(0..=100))
                    .on_hover_text("Use the skill only when your HP is at or under this percent. 100 means always");
                ui.end_row();
                ui.label("Use at MP %:");
                ui.add(egui::DragValue::new(safe_mp).range(0..=100))
                    .on_hover_text("Use the skill only when your MP is at or under this percent. 100 means always");
                ui.end_row();
            }
            BotCommand::JoinRoom { map, room, cell, pad } => {
                ui.label("Map:");
                ui.add(TextEdit::singleline(map).desired_width(230.0));
                ui.end_row();
                ui.label("Room:");
                ui.add(TextEdit::singleline(room).desired_width(230.0))
                    .on_hover_text("A room number, or 1e99 for a random private room. Empty means any room");
                ui.end_row();
                ui.label("Cell:");
                ui.add(TextEdit::singleline(cell).desired_width(230.0));
                ui.end_row();
                ui.label("Pad:");
                ui.add(TextEdit::singleline(pad).desired_width(230.0));
                ui.end_row();
            }
            BotCommand::AcceptQuestVar { quest_id } => {
                ui.label("Quest ID:");
                ui.add(TextEdit::singleline(quest_id).desired_width(230.0))
                    .on_hover_text("A number, or a [variable] that holds one");
                ui.end_row();
            }
            BotCommand::CompleteQuestVar { quest_id, item_id } => {
                ui.label("Quest ID:");
                ui.add(TextEdit::singleline(quest_id).desired_width(230.0))
                    .on_hover_text("A number, or a [variable] that holds one");
                ui.end_row();
                ui.label("Reward ID:");
                ui.add(TextEdit::singleline(item_id).desired_width(230.0))
                    .on_hover_text("The reward item ID to pick. Empty for none");
                ui.end_row();
            }
            BotCommand::StopWithMessage { message } => {
                ui.label("Message:");
                ui.add(TextEdit::multiline(message).desired_rows(3).desired_width(230.0))
                    .on_hover_text("Written to the script log when the bot stops here");
                ui.end_row();
            }
            BotCommand::SetBotDelay { delay, .. } => {
                ui.label("Delay (ms):");
                ui.add(TextEdit::singleline(delay).desired_width(230.0))
                    .on_hover_text("Time between steps in milliseconds, or a [variable]");
                ui.end_row();
            }
            BotCommand::CancelTarget
            | BotCommand::CancelAutoAttack
            | BotCommand::SetSpawn
            | BotCommand::Yulgar
            | BotCommand::Logout
            | BotCommand::ClearTemp
            | BotCommand::Return
            | BotCommand::Stop
            | BotCommand::Restart => {
                crate::theme::empty_state(ui, "This step has nothing to set.");
                ui.end_row();
            }
        });
}

pub fn all_statement_kinds() -> Vec<StatementKind> {
    vec![
        StatementKind::InInventory,
        StatementKind::NotInInventory,
        StatementKind::InTemp,
        StatementKind::NotInTemp,
        StatementKind::InBank,
        StatementKind::NotInBank,
        StatementKind::InBankOrInvent,
        StatementKind::NotInBankAndInvent,
        StatementKind::InHouse,
        StatementKind::NotInHouse,
        StatementKind::Equipped,
        StatementKind::NotEquipped,
        StatementKind::IsMaxStack,
        StatementKind::IsNotMaxStack,
        StatementKind::ItemPickupable,
        StatementKind::ItemNotPickupable,
        StatementKind::ListInInv,
        StatementKind::MapIs,
        StatementKind::MapIsNot,
        StatementKind::CellIs,
        StatementKind::CellIsNot,
        StatementKind::QuestInProgress,
        StatementKind::QuestNotInProgress,
        StatementKind::QuestCompleted,
        StatementKind::QuestNotCompleted,
        StatementKind::QuestCompletedOnce,
        StatementKind::QuestNotCompletedOnce,
        StatementKind::QuestAvailable,
        StatementKind::QuestNotAvailable,
        StatementKind::MonsterInRoom,
        StatementKind::MonsterNotInRoom,
        StatementKind::MonsterHealthGreaterThan,
        StatementKind::MonsterHealthLessThan,
        StatementKind::MonstersGreaterThan,
        StatementKind::MonstersLessThan,
        StatementKind::SpecialAnims,
        StatementKind::HasTarget,
        StatementKind::NotHasTarget,
        StatementKind::InCombat,
        StatementKind::NotInCombat,
        StatementKind::IsMember,
        StatementKind::IsNotMember,
        StatementKind::HealthLessThan,
        StatementKind::HealthGreaterThan,
        StatementKind::HealthPercentageGreaterThan,
        StatementKind::HealthPercentageLessThan,
        StatementKind::TargetHealthGreaterThan,
        StatementKind::TargetHealthLessThan,
        StatementKind::TargetHealthBetween,
        StatementKind::TargetHealthNotBetween,
        StatementKind::TargetAuraIsNotActive,
        StatementKind::AvailableMonstersGreaterThan,
        StatementKind::AvailableMonstersLessThan,
        StatementKind::PlayersInCellGreaterThan,
        StatementKind::PlayersInCellLessThan,
        StatementKind::ManaLessThan,
        StatementKind::ManaGreaterThan,
        StatementKind::GoldGreaterThan,
        StatementKind::GoldLessThan,
        StatementKind::LevelGreaterThan,
        StatementKind::LevelLessThan,
        StatementKind::LevelIs,
        StatementKind::FactionRankGreaterThan,
        StatementKind::FactionRankLessThan,
        StatementKind::NameEquals,
        StatementKind::PlayerInRoom,
        StatementKind::PlayerNotInRoom,
        StatementKind::PlayerIsInCell,
        StatementKind::PlayerIsNotInCell,
        StatementKind::PlayerIsInMyCell,
        StatementKind::PlayerIsNotInMyCell,
        StatementKind::PlayersGreaterThan,
        StatementKind::PlayersLessThan,
        StatementKind::PlayerInMyCellGreaterThan,
        StatementKind::PlayerInMyCellLessThan,
        StatementKind::PlayerHPGreaterThan,
        StatementKind::PlayerHPLessThan,
        StatementKind::PlayerAuraEquals,
        StatementKind::PlayerAuraGreaterThan,
        StatementKind::PlayerAuraLessThan,
        StatementKind::TargetAuraEquals,
        StatementKind::TargetAuraGreaterThan,
        StatementKind::TargetAuraLessThan,
        StatementKind::TargetAuraDuration,
        StatementKind::IntIs,
        StatementKind::IntIsNot,
        StatementKind::IntGreaterThan,
        StatementKind::IntLessThan,
        StatementKind::IntEqualInt,
        StatementKind::IntNotEqualInt,
        StatementKind::VarEqualVar,
        StatementKind::VarNotEqualVar,
        StatementKind::UpdateVar,
    ]
}
