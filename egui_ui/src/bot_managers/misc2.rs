//! Bot Manager - Flow Control tab (Label, Conditional Statement, Temp Integer, Index,
//! Load Bot / Return). Also holds the statement catalog used by the Conditional card.

use super::{BotManagerWindow, group_box, two_columns};
use crate::theme;
use egui::{RichText, ScrollArea, Ui};
use grimlite_bot::gbot::{BotCommand, BotConfig, IndexOp, IntOp, StatementKind};

impl BotManagerWindow {
    // ---- Flow Control: left = labels and conditions, right = variables, index and sub-bots ----

    pub(super) fn show_flow_tab(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        two_columns(ui, |cols| {
            dirty |= self.card_label(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::SM);
            dirty |= self.card_conditional(&mut cols[0], cfg);

            dirty |= self.card_temp_integer(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::SM);
            dirty |= self.card_index(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::SM);
            dirty |= self.card_load_bot(&mut cols[1], cfg);
        });
        dirty
    }

    fn card_label(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Label", |ui| {
            theme::text_input(
                ui,
                &mut self.label_name,
                "Label name (e.g. LOOP)",
                f32::INFINITY,
            )
            .on_hover_text("Name for a spot you can jump back to.");
            ui.add_space(crate::theme::Space::XS);
            let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "+ Label", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step that marks a spot to jump back to.")
                    .clicked()
                    && !self.label_name.trim().is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Label {
                            name: self.label_name.trim().to_string(),
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Goto Label", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: jump to the label with this name.")
                    .clicked()
                    && !self.label_name.trim().is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::GotoLabel {
                            name: self.label_name.trim().to_string(),
                        },
                    );
                    dirty = true;
                }
            });

            let existing_labels: Vec<String> = cfg
                .commands
                .iter()
                .filter_map(|c| match c {
                    BotCommand::Label { name } if !name.trim().is_empty() => Some(name.clone()),
                    _ => None,
                })
                .collect();

            ui.add_space(crate::theme::Space::XS);
            theme::list_box(ui, None, |ui| {
                ui.set_min_width(ui.available_width());
                ScrollArea::vertical()
                    .id_salt("misc_existing_labels")
                    .max_height(66.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = crate::theme::Space::XXS;
                        if existing_labels.is_empty() {
                            ui.label(
                                RichText::new("No labels in the list yet")
                                    .small()
                                    .weak()
                                    .italics(),
                            );
                            return;
                        }
                        let mut goto_clicked: Option<String> = None;
                        for (row_idx, name) in existing_labels.iter().enumerate() {
                            let is_cur = self.label_name.eq_ignore_ascii_case(name);
                            let resp = theme::list_text_row(
                                ui,
                                row_idx,
                                is_cur,
                                0,
                                format!("[{name}]"),
                                None,
                            )
                            .on_hover_text("Click to pick it. Double-click to add a jump step.");
                            if resp.double_clicked() {
                                self.label_name = name.clone();
                                goto_clicked = Some(name.clone());
                            } else if resp.clicked() {
                                self.label_name = name.clone();
                            }
                        }
                        if let Some(target) = goto_clicked {
                            self.push_command(cfg, BotCommand::GotoLabel { name: target });
                            dirty = true;
                        }
                    });
            });
        });
        dirty
    }

    fn card_conditional(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Conditional Statement", |ui| {
            let full_w = ui.available_width();

            // Category dropdown (Tag)
            let prev_cat = self.stmt_category;
            theme::dropdown(ui, "stmt_cat_cb", self.stmt_category, full_w, |ui| {
                for &cat in STATEMENT_CATEGORIES {
                    ui.selectable_value(&mut self.stmt_category, cat, cat);
                }
            })
            .response
            .on_hover_text("Choose what kind of thing to check.");
            let filtered: Vec<StatementMeta> = statement_catalog()
                .into_iter()
                .filter(|m| m.category == self.stmt_category)
                .collect();
            if self.stmt_category != prev_cat || !filtered.iter().any(|m| m.kind == self.stmt_kind)
            {
                if let Some(first) = filtered.first() {
                    self.stmt_kind = first.kind.clone();
                    self.stmt_v1.clear();
                    self.stmt_v2 = first.default_v2.to_string();
                }
            }

            ui.add_space(crate::theme::Space::XS);
            // Statement dropdown filtered by category
            let cur_meta = filtered
                .iter()
                .find(|m| m.kind == self.stmt_kind)
                .cloned()
                .unwrap_or_else(|| filtered[0].clone());
            let prev_kind = self.stmt_kind.clone();
            theme::dropdown(ui, "stmt_kind_cb", cur_meta.label, full_w, |ui| {
                for m in &filtered {
                    ui.selectable_value(&mut self.stmt_kind, m.kind.clone(), m.label);
                }
            })
            .response
            .on_hover_text("Choose the exact check. If true, the next step runs.");
            if self.stmt_kind != prev_kind
                && let Some(m) = filtered.iter().find(|m| m.kind == self.stmt_kind)
            {
                self.stmt_v1.clear();
                self.stmt_v2 = m.default_v2.to_string();
            }

            let active_meta = filtered
                .iter()
                .find(|m| m.kind == self.stmt_kind)
                .cloned()
                .unwrap_or(cur_meta);

            if let Some(d1) = active_meta.desc1 {
                ui.add_space(crate::theme::Space::XS);
                theme::text_input(ui, &mut self.stmt_v1, d1, f32::INFINITY)
                    .on_hover_text("First value for this check.");
            }
            if let Some(d2) = active_meta.desc2 {
                ui.add_space(crate::theme::Space::XS);
                theme::text_input(ui, &mut self.stmt_v2, d2, f32::INFINITY)
                    .on_hover_text("Second value for this check.");
            }

            ui.add_space(crate::theme::Space::SM);
            if theme::secondary_button(ui, "+ Add Condition", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Adds a check. If false, the next step is skipped.")
                .clicked()
            {
                let v1 = if active_meta.desc1.is_some() {
                    self.stmt_v1.trim().to_string()
                } else {
                    String::new()
                };
                let v2 = if active_meta.desc2.is_some() {
                    self.stmt_v2.trim().to_string()
                } else {
                    String::new()
                };
                self.push_command(
                    cfg,
                    BotCommand::Statement {
                        kind: self.stmt_kind.clone(),
                        value1: v1,
                        value2: v2,
                    },
                );
                dirty = true;
            }
        });
        dirty
    }

    fn card_load_bot(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Load Bot / Return", |ui| {
            let choices = self.available_bot_choices();
            let current_label = if self.load_bot_path.trim().is_empty() {
                "Pick bot file...".to_string()
            } else if !self.load_bot_name.trim().is_empty() {
                self.load_bot_name.trim().to_string()
            } else {
                self.load_bot_path.trim().to_string()
            };

            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let spacing = ui.spacing().item_spacing.x;
                    if let Some(pick) = &self.pick_gbot
                        && ui
                            .add_sized([26.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("..."))
                            .on_hover_text("Browse for a .gbot file.")
                            .clicked()
                        && let Some(path) = pick()
                    {
                        self.load_bot_name = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("bot.gbot")
                            .to_string();
                        self.load_bot_path =
                            to_portable_bot_path(&path, self.bots_folder.as_deref());
                    }

                    let cb_w = (ui.available_width() - spacing * 0.5).floor().max(50.0);
                    theme::dropdown(ui, "misc2_load_bot_cb", &current_label, cb_w, |ui| {
                        if choices.is_empty() {
                            ui.label(egui::RichText::new("No .gbot files found").small().weak());
                        }
                        for (idx, (fname, rel)) in choices.iter().enumerate() {
                            let selected = self.load_bot_path.eq_ignore_ascii_case(rel);
                            if theme::list_text_row(ui, idx, selected, 0, rel, None).clicked() {
                                self.load_bot_name = fname.clone();
                                self.load_bot_path = rel.clone();
                            }
                        }
                    })
                    .response
                    .on_hover_text("Pick a bot from your bots folder or the built-in list.");
                });
            });

            ui.add_space(crate::theme::Space::XS);
            if theme::text_input(
                ui,
                &mut self.load_bot_path,
                "Bot path (e.g. Sub/bot.gbot or [var])",
                f32::INFINITY,
            )
            .on_hover_text("Path to the .gbot file, or a [variable] holding one.")
            .changed()
            {
                let norm = self.load_bot_path.replace('\\', "/");
                if let Some(fname) = norm.rsplit('/').next().map(str::trim)
                    && !fname.is_empty()
                    && !fname.contains('[')
                {
                    self.load_bot_name = fname.to_string();
                }
            }

            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                theme::checkbox(ui, &mut self.load_bot_pass_drops, "Pass drops")
                    .on_hover_text("Give the loaded bot your Drops list too.");
                ui.add_space(crate::theme::Space::SM);
                theme::checkbox(ui, &mut self.load_bot_pass_skills, "Pass skills")
                    .on_hover_text("Give the loaded bot your Skills list too.");
            });

            ui.add_space(crate::theme::Space::XS);
            let half = ((ui.available_width() - 5.0) * 0.5).max(56.0);
            ui.horizontal(|ui| {
                let path_trim = self.load_bot_path.trim().to_string();
                let can_load = !path_trim.is_empty();
                if ui
                    .add_enabled_ui(can_load, |ui| {
                        theme::secondary_button(ui, "+ Load Bot", [half, crate::theme::Space::CONTROL_H_COMPACT])
                            .on_hover_text("Adds a step: switch to another bot file.")
                    })
                    .inner
                    .clicked()
                {
                    let norm = path_trim.replace('\\', "/");
                    let fname = if !self.load_bot_name.trim().is_empty() {
                        self.load_bot_name.trim().to_string()
                    } else {
                        norm.rsplit('/')
                            .next()
                            .unwrap_or(path_trim.as_str())
                            .trim()
                            .to_string()
                    };
                    self.push_command(
                        cfg,
                        BotCommand::LoadBot {
                            bot_file_name: fname,
                            bot_file_path: path_trim,
                            pass_drop_list: self.load_bot_pass_drops,
                            pass_skill_preset: self.load_bot_pass_skills,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "+ Return", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: go back to the bot that loaded this one.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::Return);
                    dirty = true;
                }
            });
        });
        dirty
    }

    fn card_temp_integer(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Temp Integer", |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::num_input(ui, &mut self.temp_int_val, -999_999..=999_999, 56.0)
                        .on_hover_text("Number to store when you press Set.");
                    let w = ui.available_width().max(36.0);
                    theme::text_input(ui, &mut self.temp_int_name, "Counter name", w)
                        .on_hover_text("Name of a counter you can check in conditions.");
                });
            });
            ui.add_space(crate::theme::Space::XS);
            let third = ((ui.available_width() - 8.0) / 3.0).max(46.0);
            let name = self.temp_int_name.trim().to_string();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::Space::XS;
                if theme::secondary_button(ui, "Set", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: set the counter to this number.")
                    .clicked()
                    && !name.is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Int {
                            name: name.clone(),
                            value: self.temp_int_val,
                            op: IntOp::Set,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "+1", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: add 1 to the counter.")
                    .clicked()
                    && !name.is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Int {
                            name: name.clone(),
                            value: 1,
                            op: IntOp::Add,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "-1", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: subtract 1 from the counter.")
                    .clicked()
                    && !name.is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Int {
                            name: name.clone(),
                            value: 1,
                            op: IntOp::Sub,
                        },
                    );
                    dirty = true;
                }
            });
            ui.add_space(crate::theme::Space::XS);
            if theme::secondary_button(ui, "Clear Variables", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Adds a step: forget all counters and variables.")
                .clicked()
            {
                self.push_command(cfg, BotCommand::ClearTemp);
                dirty = true;
            }
        });
        dirty
    }

    fn card_index(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Index", |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::Space::XS;
                let num_w = 52.0;
                theme::num_input(ui, &mut self.index_val, 0..=9999, num_w)
                    .on_hover_text("A step number, or how many steps to move.");
                let btn_w = ((ui.available_width() - 8.0) / 3.0).max(38.0);
                if theme::secondary_button(ui, "Goto", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: jump to that step number.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Index {
                            index: self.index_val,
                            op: IndexOp::Goto,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Up", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: jump back up the list by this many steps.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Index {
                            index: self.index_val,
                            op: IndexOp::Up,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Down", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: skip down the list by this many steps.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Index {
                            index: self.index_val,
                            op: IndexOp::Down,
                        },
                    );
                    dirty = true;
                }
            });
        });
        dirty
    }
}


fn to_portable_bot_path(path: &std::path::Path, bots_folder: Option<&std::path::Path>) -> String {
    if let Some(root) = bots_folder
        && let Ok(rel) = path.strip_prefix(root)
    {
        return rel.to_string_lossy().replace('\\', "/");
    }
    path.to_string_lossy().replace('\\', "/")
}

pub(super) const STATEMENT_CATEGORIES: &[&str] = &[
    "Item",
    "Map",
    "Quest",
    "Monster",
    "This player",
    "Player",
    "Aura",
    "Misc",
];

/// Canonical mapping from a [`StatementKind`] to its category in [`STATEMENT_CATEGORIES`].
pub(super) fn statement_category(kind: &StatementKind) -> &'static str {
    use StatementKind as S;
    match kind {
        S::InInventory
        | S::NotInInventory
        | S::InTemp
        | S::NotInTemp
        | S::InBank
        | S::NotInBank
        | S::InBankOrInvent
        | S::NotInBankAndInvent
        | S::InHouse
        | S::NotInHouse
        | S::Equipped
        | S::NotEquipped
        | S::IsMaxStack
        | S::IsNotMaxStack
        | S::ItemPickupable
        | S::ItemNotPickupable
        | S::ListInInv => "Item",

        S::MapIs | S::MapIsNot | S::CellIs | S::CellIsNot => "Map",

        S::QuestInProgress
        | S::QuestNotInProgress
        | S::QuestCompleted
        | S::QuestNotCompleted
        | S::QuestCompletedOnce
        | S::QuestNotCompletedOnce
        | S::QuestAvailable
        | S::QuestNotAvailable => "Quest",

        S::MonsterInRoom
        | S::MonsterNotInRoom
        | S::MonsterHealthGreaterThan
        | S::MonsterHealthLessThan
        | S::MonstersGreaterThan
        | S::MonstersLessThan
        | S::AvailableMonstersGreaterThan
        | S::AvailableMonstersLessThan
        | S::SpecialAnims => "Monster",

        S::InCombat
        | S::NotInCombat
        | S::HasTarget
        | S::NotHasTarget
        | S::IsMember
        | S::IsNotMember
        | S::HealthLessThan
        | S::HealthGreaterThan
        | S::HealthPercentageGreaterThan
        | S::HealthPercentageLessThan
        | S::TargetHealthGreaterThan
        | S::TargetHealthLessThan
        | S::TargetHealthBetween
        | S::TargetHealthNotBetween
        | S::ManaLessThan
        | S::ManaGreaterThan
        | S::GoldGreaterThan
        | S::GoldLessThan
        | S::LevelGreaterThan
        | S::LevelIs
        | S::LevelLessThan
        | S::FactionRankGreaterThan
        | S::FactionRankLessThan
        | S::NameEquals => "This player",

        S::PlayerInRoom
        | S::PlayerNotInRoom
        | S::PlayerIsInCell
        | S::PlayerIsNotInCell
        | S::PlayerIsInMyCell
        | S::PlayerIsNotInMyCell
        | S::PlayersGreaterThan
        | S::PlayersLessThan
        | S::PlayerInMyCellGreaterThan
        | S::PlayerInMyCellLessThan
        | S::PlayersInCellGreaterThan
        | S::PlayersInCellLessThan
        | S::PlayerHPGreaterThan
        | S::PlayerHPLessThan => "Player",

        S::PlayerAuraEquals
        | S::PlayerAuraGreaterThan
        | S::PlayerAuraLessThan
        | S::TargetAuraEquals
        | S::TargetAuraGreaterThan
        | S::TargetAuraLessThan
        | S::TargetAuraDuration
        | S::TargetAuraIsNotActive => "Aura",

        S::IntIs
        | S::IntIsNot
        | S::IntGreaterThan
        | S::IntLessThan
        | S::IntEqualInt
        | S::IntNotEqualInt
        | S::VarEqualVar
        | S::VarNotEqualVar
        | S::UpdateVar => "Misc",
    }
}

#[derive(Clone)]
struct StatementMeta {
    category: &'static str,
    kind: StatementKind,
    label: &'static str,
    desc1: Option<&'static str>,
    desc2: Option<&'static str>,
    default_v2: &'static str,
}

fn statement_catalog() -> Vec<StatementMeta> {
    use StatementKind as S;
    let m = |category, kind, label, desc1, desc2, default_v2| StatementMeta {
        category,
        kind,
        label,
        desc1,
        desc2,
        default_v2,
    };
    vec![
        // Item
        m(
            "Item",
            S::InInventory,
            "Item is in inventory",
            Some("Item name"),
            Some("Quantity"),
            "1",
        ),
        m(
            "Item",
            S::NotInInventory,
            "Item is not in inventory",
            Some("Item name"),
            Some("Quantity"),
            "1",
        ),
        m(
            "Item",
            S::InTemp,
            "Item is in temp inventory",
            Some("Item name"),
            Some("Quantity"),
            "1",
        ),
        m(
            "Item",
            S::NotInTemp,
            "Item is not in temp inventory",
            Some("Item name"),
            Some("Quantity"),
            "1",
        ),
        m(
            "Item",
            S::InBank,
            "Item is in bank",
            Some("Item name"),
            Some("Quantity"),
            "1",
        ),
        m(
            "Item",
            S::NotInBank,
            "Item is not in bank",
            Some("Item name"),
            Some("Quantity"),
            "1",
        ),
        m(
            "Item",
            S::InBankOrInvent,
            "Item is in bank or inventory",
            Some("Item name"),
            Some("Quantity"),
            "1",
        ),
        m(
            "Item",
            S::NotInBankAndInvent,
            "Item not in bank and inventory",
            Some("Item name"),
            Some("Quantity"),
            "1",
        ),
        m(
            "Item",
            S::Equipped,
            "Is equipped",
            Some("Item name"),
            None,
            "",
        ),
        m(
            "Item",
            S::NotEquipped,
            "Is not equipped",
            Some("Item name"),
            None,
            "",
        ),
        m(
            "Item",
            S::InHouse,
            "Is in house",
            Some("Item name"),
            Some("Quantity (* = any)"),
            "1",
        ),
        m(
            "Item",
            S::NotInHouse,
            "Is not in house",
            Some("Item name"),
            Some("Quantity (* = any)"),
            "1",
        ),
        m(
            "Item",
            S::IsMaxStack,
            "Item is max in inventory",
            Some("Item name"),
            None,
            "",
        ),
        m(
            "Item",
            S::IsNotMaxStack,
            "Item is not max in inventory",
            Some("Item name"),
            None,
            "",
        ),
        m(
            "Item",
            S::ItemPickupable,
            "Has dropped",
            Some("Item name"),
            None,
            "",
        ),
        m(
            "Item",
            S::ItemNotPickupable,
            "Has not dropped",
            Some("Item name"),
            None,
            "",
        ),
        m(
            "Item",
            S::ListInInv,
            "All in List is in inventory",
            None,
            None,
            "",
        ),
        // Map
        m("Map", S::MapIs, "Map is", Some("Map name"), None, ""),
        m("Map", S::MapIsNot, "Map is not", Some("Map name"), None, ""),
        m("Map", S::CellIs, "Cell is", Some("Cell"), None, ""),
        m("Map", S::CellIsNot, "Cell is not", Some("Cell"), None, ""),
        // Quest
        m(
            "Quest",
            S::QuestInProgress,
            "Quest is in progress",
            Some("Quest ID"),
            None,
            "",
        ),
        m(
            "Quest",
            S::QuestNotInProgress,
            "Quest is not in progress",
            Some("Quest ID"),
            None,
            "",
        ),
        m(
            "Quest",
            S::QuestCompleted,
            "Quest can be turned in",
            Some("Quest ID"),
            None,
            "",
        ),
        m(
            "Quest",
            S::QuestNotCompleted,
            "Quest can not be turned in",
            Some("Quest ID"),
            None,
            "",
        ),
        m(
            "Quest",
            S::QuestCompletedOnce,
            "Quest was turned in before",
            Some("Quest ID"),
            None,
            "",
        ),
        m(
            "Quest",
            S::QuestNotCompletedOnce,
            "Quest was never turned in",
            Some("Quest ID"),
            None,
            "",
        ),
        m(
            "Quest",
            S::QuestAvailable,
            "Quest is available",
            Some("Quest ID"),
            None,
            "",
        ),
        m(
            "Quest",
            S::QuestNotAvailable,
            "Quest is not available",
            Some("Quest ID"),
            None,
            "",
        ),
        // Monster
        m(
            "Monster",
            S::MonsterInRoom,
            "Is in room",
            Some("Monster name"),
            None,
            "",
        ),
        m(
            "Monster",
            S::MonsterNotInRoom,
            "Is not in room",
            Some("Monster name"),
            None,
            "",
        ),
        m(
            "Monster",
            S::MonsterHealthGreaterThan,
            "Monster HP greater than",
            Some("Monster name"),
            Some("Health"),
            "0",
        ),
        m(
            "Monster",
            S::MonsterHealthLessThan,
            "Monster HP less than",
            Some("Monster name"),
            Some("Health"),
            "0",
        ),
        m(
            "Monster",
            S::MonstersGreaterThan,
            "Count is greater than",
            Some("Monster count"),
            None,
            "",
        ),
        m(
            "Monster",
            S::MonstersLessThan,
            "Count is less than",
            Some("Monster count"),
            None,
            "",
        ),
        m(
            "Monster",
            S::AvailableMonstersGreaterThan,
            "Count with hidden and dead is greater than",
            Some("Monster count"),
            None,
            "",
        ),
        m(
            "Monster",
            S::AvailableMonstersLessThan,
            "Count with hidden and dead is less than",
            Some("Monster count"),
            None,
            "",
        ),
        m(
            "Monster",
            S::SpecialAnims,
            "Special Anims",
            Some("Animation message"),
            Some("Skill to use"),
            "",
        ),
        // This player
        m("This player", S::InCombat, "Is in combat", None, None, ""),
        m(
            "This player",
            S::NotInCombat,
            "Not in combat",
            None,
            None,
            "",
        ),
        m("This player", S::HasTarget, "Is has target", None, None, ""),
        m(
            "This player",
            S::NotHasTarget,
            "Is not has target",
            None,
            None,
            "",
        ),
        m("This player", S::IsMember, "Is Member", None, None, ""),
        m(
            "This player",
            S::IsNotMember,
            "Is Not Member",
            None,
            None,
            "",
        ),
        m(
            "This player",
            S::HealthLessThan,
            "Health is less than",
            Some("Health"),
            None,
            "",
        ),
        m(
            "This player",
            S::HealthGreaterThan,
            "Health is greater than",
            Some("Health"),
            None,
            "",
        ),
        m(
            "This player",
            S::TargetHealthGreaterThan,
            "Target health greater than",
            Some("Health"),
            Some("Default true/false"),
            "false",
        ),
        m(
            "This player",
            S::TargetHealthLessThan,
            "Target health less than",
            Some("Health"),
            Some("Default true/false"),
            "false",
        ),
        m(
            "This player",
            S::TargetHealthBetween,
            "Target health between",
            Some("StartHP,EndHP"),
            Some("Default true/false"),
            "false",
        ),
        m(
            "This player",
            S::TargetHealthNotBetween,
            "Target health not between",
            Some("Low percent"),
            Some("High percent"),
            "",
        ),
        m(
            "This player",
            S::ManaLessThan,
            "Mana is less than",
            Some("Mana"),
            None,
            "",
        ),
        m(
            "This player",
            S::ManaGreaterThan,
            "Mana is greater than",
            Some("Mana"),
            None,
            "",
        ),
        m(
            "This player",
            S::GoldGreaterThan,
            "Gold is greater than",
            Some("Gold"),
            None,
            "",
        ),
        m(
            "This player",
            S::GoldLessThan,
            "Gold is less than",
            Some("Gold"),
            None,
            "",
        ),
        m(
            "This player",
            S::LevelGreaterThan,
            "Level is greater than",
            Some("Level"),
            None,
            "",
        ),
        m(
            "This player",
            S::LevelIs,
            "Level is",
            Some("Level"),
            None,
            "",
        ),
        m(
            "This player",
            S::LevelLessThan,
            "Level is less than",
            Some("Level"),
            None,
            "",
        ),
        m(
            "This player",
            S::FactionRankGreaterThan,
            "Faction Rank is greater than",
            Some("Faction"),
            Some("Rank"),
            "1",
        ),
        m(
            "This player",
            S::FactionRankLessThan,
            "Faction Rank is less than",
            Some("Faction"),
            Some("Rank"),
            "10",
        ),
        m(
            "This player",
            S::NameEquals,
            "Name equals",
            Some("Player name"),
            None,
            "",
        ),
        // Player
        m(
            "Player",
            S::PlayerInRoom,
            "Player is in room",
            Some("Player name"),
            None,
            "",
        ),
        m(
            "Player",
            S::PlayerNotInRoom,
            "Player is not in room",
            Some("Player name"),
            None,
            "",
        ),
        m(
            "Player",
            S::PlayerIsInCell,
            "Player is in cell",
            Some("Player name"),
            Some("Cell name"),
            "",
        ),
        m(
            "Player",
            S::PlayerIsNotInCell,
            "Player is not in cell",
            Some("Player name"),
            Some("Cell name"),
            "",
        ),
        m(
            "Player",
            S::PlayerIsInMyCell,
            "Player is in my cell",
            Some("Player name"),
            None,
            "",
        ),
        m(
            "Player",
            S::PlayerIsNotInMyCell,
            "Player is not in my cell",
            Some("Player name"),
            None,
            "",
        ),
        m(
            "Player",
            S::PlayersGreaterThan,
            "Count is greater than",
            Some("Player count"),
            None,
            "",
        ),
        m(
            "Player",
            S::PlayersLessThan,
            "Count is less than",
            Some("Player count"),
            None,
            "",
        ),
        m(
            "Player",
            S::PlayerInMyCellGreaterThan,
            "Player count is greater than [cell]",
            Some("Player count"),
            None,
            "",
        ),
        m(
            "Player",
            S::PlayerInMyCellLessThan,
            "Player count is Less than [cell]",
            Some("Player count"),
            None,
            "",
        ),
        m(
            "Player",
            S::PlayersInCellGreaterThan,
            "Player count in a cell is greater than",
            Some("Cell"),
            Some("Player count"),
            "",
        ),
        m(
            "Player",
            S::PlayersInCellLessThan,
            "Player count in a cell is less than",
            Some("Cell"),
            Some("Player count"),
            "",
        ),
        m(
            "Player",
            S::PlayerHPGreaterThan,
            "Health is greater than",
            Some("Player name"),
            Some("Health in percentage"),
            "50",
        ),
        m(
            "Player",
            S::PlayerHPLessThan,
            "Health is less than",
            Some("Player name"),
            Some("Health in percentage"),
            "50",
        ),
        // Aura
        m(
            "Aura",
            S::PlayerAuraEquals,
            "Player aura value equals",
            Some("Aura name"),
            Some("Aura value"),
            "0",
        ),
        m(
            "Aura",
            S::PlayerAuraGreaterThan,
            "Player aura value greater than",
            Some("Aura name"),
            Some("Aura value"),
            "0",
        ),
        m(
            "Aura",
            S::PlayerAuraLessThan,
            "Player aura value less than",
            Some("Aura name"),
            Some("Aura value"),
            "0",
        ),
        m(
            "Aura",
            S::TargetAuraEquals,
            "Target aura value equals",
            Some("Aura name"),
            Some("Aura value"),
            "0",
        ),
        m(
            "Aura",
            S::TargetAuraGreaterThan,
            "Target aura value greater than",
            Some("Aura name"),
            Some("Aura value"),
            "0",
        ),
        m(
            "Aura",
            S::TargetAuraLessThan,
            "Target aura value less than",
            Some("Aura name"),
            Some("Aura value"),
            "0",
        ),
        m(
            "Aura",
            S::TargetAuraDuration,
            "Monster (ID) Aura duration is less than",
            Some("Aura Name"),
            Some("Duration remaining (in ms)"),
            "2000",
        ),
        m(
            "Aura",
            S::TargetAuraIsNotActive,
            "Monster aura is not active",
            Some("Aura Name"),
            None,
            "",
        ),
        // Misc
        m("Misc", S::IntIs, "Int is", Some("Int"), Some("Value"), "0"),
        m(
            "Misc",
            S::IntIsNot,
            "Int is not",
            Some("Int"),
            Some("Value"),
            "0",
        ),
        m(
            "Misc",
            S::IntGreaterThan,
            "Int at or above",
            Some("Int"),
            Some("Value"),
            "0",
        ),
        m(
            "Misc",
            S::IntLessThan,
            "Int less than",
            Some("Int"),
            Some("Value"),
            "0",
        ),
        m(
            "Misc",
            S::IntEqualInt,
            "Int is equal to Int",
            Some("Int1"),
            Some("Int2"),
            "",
        ),
        m(
            "Misc",
            S::IntNotEqualInt,
            "Int is not equal to Int",
            Some("Int1"),
            Some("Int2"),
            "",
        ),
        m(
            "Misc",
            S::VarEqualVar,
            "Var is equal to Var",
            Some("Var1"),
            Some("Var2"),
            "",
        ),
        m(
            "Misc",
            S::VarNotEqualVar,
            "Var is not equal to Var",
            Some("Var1"),
            Some("Var2"),
            "",
        ),
        m(
            "Misc",
            S::UpdateVar,
            "Update Temporary Variable",
            Some("Variable Name"),
            Some("Value"),
            "",
        ),
    ]
}
