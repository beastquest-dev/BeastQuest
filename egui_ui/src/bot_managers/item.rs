//! Bot Manager - Items & Quests tab (item cards here, quest cards in `quest.rs`).

use super::{BotManagerWindow, group_box, two_columns};
use crate::theme;
use egui::{RichText, Ui};
use grimlite_bot::gbot::{BotCommand, BotConfig};

impl BotManagerWindow {
    pub(super) fn show_items_quests_tab(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        two_columns(ui, |cols| {
            dirty |= self.card_item_actions(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::MD);
            dirty |= self.card_map_item(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::MD);
            dirty |= self.card_drop_bank_rules(&mut cols[0], cfg);

            dirty |= self.card_shop(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::MD);
            dirty |= self.card_quest_commands(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::MD);
            dirty |= self.card_auto_quest_list(&mut cols[1], cfg);
        });
        dirty
    }

    fn card_item_actions(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Item Actions", |ui| {
            ui.label(RichText::new("Item name").small().weak());
            theme::text_input(ui, &mut self.item_name, "Item name", f32::INFINITY)
                .on_hover_text("Exact item name. The buttons below use it.");
            ui.add_space(crate::theme::Space::SM);
            let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
            let trimmed = self.item_name.trim().to_string();

            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "Get Drop", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: pick this item up from the drop list.")
                    .clicked()
                    && !trimmed.is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::GetDrop {
                            item_name: trimmed.clone(),
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Equip / Use", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: equip this item, or use it if it is a potion.")
                    .clicked()
                    && !trimmed.is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Equip {
                            item_name: trimmed.clone(),
                        },
                    );
                    dirty = true;
                }
            });
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "To Bank", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: move this item from your bag to the bank.")
                    .clicked()
                    && !trimmed.is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::BankTransfer {
                            item_name: trimmed.clone(),
                            to_bank: true,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "To Bag", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: move this item from the bank to your bag.")
                    .clicked()
                    && !trimmed.is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::BankTransfer {
                            item_name: trimmed.clone(),
                            to_bank: false,
                        },
                    );
                    dirty = true;
                }
            });
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "Sell", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: sell this item to a shop.")
                    .clicked()
                    && !trimmed.is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Sell {
                            item_name: trimmed.clone(),
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "+ Drops List", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Add to the Drops list: items to pick up from kills.")
                    .clicked()
                    && !trimmed.is_empty()
                    && !cfg.drops.iter().any(|d| d.eq_ignore_ascii_case(&trimmed))
                {
                    cfg.drops.push(trimmed.clone());
                    dirty = true;
                }
            });
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "+ Items List", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Add to the Items list: items the bank buttons move.")
                    .clicked()
                    && !trimmed.is_empty()
                    && !cfg.items.iter().any(|d| d.eq_ignore_ascii_case(&trimmed))
                {
                    cfg.items.push(trimmed.clone());
                    dirty = true;
                }
                if theme::secondary_button(ui, "+ Both Lists", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Add to both the Drops list and the Items list.")
                    .clicked()
                    && !trimmed.is_empty()
                {
                    if !cfg.drops.iter().any(|d| d.eq_ignore_ascii_case(&trimmed)) {
                        cfg.drops.push(trimmed.clone());
                        dirty = true;
                    }
                    if !cfg.items.iter().any(|d| d.eq_ignore_ascii_case(&trimmed)) {
                        cfg.items.push(trimmed.clone());
                        dirty = true;
                    }
                }
            });
        });
        dirty
    }

    fn card_map_item(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Map Item", |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "+ Map Item", [92.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Adds a step: collect that item from the map.")
                        .clicked()
                        && let Ok(id) = self.map_item_id.trim().parse::<i32>()
                    {
                        self.push_command(cfg, BotCommand::MapItem { item_id: id });
                        dirty = true;
                    }
                    let w = ui.available_width().max(40.0);
                    theme::text_input(ui, &mut self.map_item_id, "Map item ID (e.g. 1234)", w)
                        .on_hover_text("Number of the item to grab from the map.");
                });
            });
        });
        dirty
    }

    fn card_shop(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Shop", |ui| {
            theme::segmented_switch(
                ui,
                &mut self.shop_by_id,
                "Item name",
                "Item ID",
                ui.available_width(),
            )
            .on_hover_text("Choose to buy by item name or by item number.");
            ui.add_space(crate::theme::Space::SM);
            if self.shop_by_id {
                let half_w = ((ui.available_width() - 5.0) * 0.5).max(60.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(half_w);
                        ui.label(RichText::new("Item ID").small().weak());
                        theme::text_input(ui, &mut self.shop_item_id, "Item ID", f32::INFINITY)
                            .on_hover_text("Item number of the thing to buy.");
                    });
                    ui.vertical(|ui| {
                        ui.set_width(half_w);
                        ui.label(RichText::new("Shop item ID").small().weak());
                        theme::text_input(
                            ui,
                            &mut self.shop_shop_item_id,
                            "Shop item ID",
                            f32::INFINITY,
                        )
                        .on_hover_text("Number of this item inside the shop.");
                    });
                });
            } else {
                ui.label(RichText::new("Item name").small().weak());
                theme::text_input(
                    ui,
                    &mut self.shop_item_name,
                    "Item name to buy",
                    f32::INFINITY,
                )
                .on_hover_text("Name of the item to buy.");
            }
            ui.add_space(crate::theme::Space::SM);
            ui.horizontal(|ui| {
                ui.label("Shop ID");
                theme::text_input(ui, &mut self.shop_id, "ID", 68.0)
                    .on_hover_text("Number of the shop to open.");
                ui.add_space(crate::theme::Space::XS);
                ui.label("Qty");
                let qty_w = ui.available_width().max(38.0);
                theme::text_input(ui, &mut self.buy_qty, "1", qty_w)
                    .on_hover_text("How many to buy.");
            });
            ui.add_space(crate::theme::Space::SM);
            let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
            let shop_item = self.shop_item_name.trim().to_string();
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "Load Shop", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: open this shop.")
                    .clicked()
                    && let Ok(id) = self.shop_id.trim().parse::<i32>()
                {
                    self.push_command(cfg, BotCommand::LoadShop { shop_id: id });
                    dirty = true;
                }
                if theme::secondary_button(ui, "Buy Item", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: buy this item from the shop.")
                    .clicked()
                    && let Ok(id) = self.shop_id.trim().parse::<i32>()
                {
                    let qty = self.buy_qty.trim().parse::<i32>().unwrap_or(1).max(1);
                    if self.shop_by_id {
                        if let Ok(item_id) = self.shop_item_id.trim().parse::<i32>() {
                            let shop_item_id =
                                self.shop_shop_item_id.trim().parse::<i32>().unwrap_or(0);
                            self.push_command(
                                cfg,
                                BotCommand::Buy {
                                    shop_id: id,
                                    item_name: String::new(),
                                    qty,
                                    by_id: true,
                                    item_id,
                                    shop_item_id,
                                },
                            );
                            dirty = true;
                        }
                    } else if !shop_item.is_empty() {
                        self.push_command(
                            cfg,
                            BotCommand::Buy {
                                shop_id: id,
                                item_name: shop_item,
                                qty,
                                by_id: false,
                                item_id: 0,
                                shop_item_id: 0,
                            },
                        );
                        dirty = true;
                    }
                }
            });
        });
        dirty
    }

    fn card_drop_bank_rules(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Drop & Bank Rules", |ui| {
            dirty |= theme::checkbox(ui, &mut cfg.enable_pickup, "Enable pickup")
                .on_hover_text("Pick up drops that are on the Drops list.")
                .changed();
            dirty |= theme::checkbox(
                ui,
                &mut cfg.enable_pickup_ac_tagged,
                "Pick up all AC-tagged drops",
            )
            .on_hover_text("Pick up every premium (AC) item that drops.")
            .changed();
            dirty |= theme::checkbox(ui, &mut cfg.enable_pickup_all, "Pick up all drops")
                .on_hover_text("Pick up everything that drops.")
                .changed();
            dirty |= theme::checkbox(ui, &mut cfg.enable_rejection, "Reject unlisted drops")
                .on_hover_text("Dismiss drops that are not on the Drops list.")
                .changed();
            ui.separator();
            dirty |= theme::checkbox(
                ui,
                &mut cfg.invent_on_start,
                "Move Items list to bag on start",
            )
            .on_hover_text("Take the Items list out of the bank when the bot starts.")
            .changed();
            dirty |= theme::checkbox(
                ui,
                &mut cfg.bank_on_stop,
                "Move Items list to bank on stop",
            )
            .on_hover_text("Bank the Items list (AC, unequipped) when the bot stops.")
            .changed();
            ui.add_space(crate::theme::Space::SM);
            let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
            let can_transfer = !cfg.items.is_empty() && self.bot.is_logged_in();
            ui.horizontal(|ui| {
                if theme::secondary_button_enabled(ui, can_transfer, "Unbank Items", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Move the Items list from the bank to your bag now.")
                    .clicked()
                {
                    self.bot.spawn_unbank_items(cfg.items.clone());
                }
                if theme::secondary_button_enabled(ui, can_transfer, "Bank Items", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Move the Items list from your bag to the bank now.")
                    .clicked()
                {
                    self.bot.spawn_banking_items(cfg.items.clone());
                }
            });
        });
        dirty
    }
}
