//! Bot Manager - Settings tab (Auto Relogin, Boosts, Bot Behavior).
//!
//! The in-game tweaks that used to live here (infinite range, hide players, walk speed, ...)
//! moved to the standalone Options > Game Options window. Their `BotConfig` fields are
//! untouched, so `.gbot` files still load and save them exactly as before.

use super::{BotManagerWindow, group_box, two_columns};
use crate::theme;
use egui::{RichText, Ui};
use grimlite_bot::engine::relogin::LAST_SERVER;
use grimlite_bot::gbot::BotConfig;
use grimlite_bot::host::FlashArg;
use grimlite_bot::options::AQW_SERVERS;

impl BotManagerWindow {
    pub(super) fn show_settings_tab(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        // No visible control edits the game-option fields from this tab any more, so these
        // stay false. The sync below is kept so the behavior is unchanged if one is re-added.
        let opt_changed = false;
        let hide_players_toggled = false;

        two_columns(ui, |cols| {
            dirty |= self.card_auto_relogin(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::SM);
            dirty |= self.card_bot_behavior(&mut cols[0], cfg);

            dirty |= self.card_boosts(&mut cols[1], cfg);
        });

        ui.add_space(crate::theme::Space::MD);
        ui.label(
            RichText::new("Game tweaks moved to Options > Game Options.")
                .small()
                .color(theme::Palette::TEXT_MUTED),
        );

        if opt_changed {
            self.bot.options.sync_from_bot_config(cfg);
            if hide_players_toggled {
                self.bot.spawn_flash_action(
                    "setHidePlayers",
                    vec![FlashArg::Bool(cfg.hide_players)],
                );
            }
        }

        dirty
    }

    fn card_auto_relogin(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Auto Relogin", |ui| {
            ui.horizontal(|ui| {
                ui.label("Server");
                let prev_srv = if cfg.server.trim().is_empty() { LAST_SERVER } else { &cfg.server }.to_string();
                let cb_w = ui.available_width().max(110.0);
                theme::dropdown(ui, "bot_opt_server_cb", prev_srv, cb_w, |ui| {
                    dirty |= ui.selectable_value(&mut cfg.server, String::new(), LAST_SERVER).changed();
                    for &srv in AQW_SERVERS {
                        if ui
                            .selectable_value(&mut cfg.server, srv.to_string(), srv)
                            .changed()
                        {
                            dirty = true;
                        }
                    }
                })
                .response
                .on_hover_text("Game server the bot logs back into.");
            });
            ui.add_space(crate::theme::Space::XXS);
            if theme::checkbox(ui, &mut cfg.auto_relogin, "Auto relogin")
                .on_hover_text("Log back in by itself if you get disconnected.")
                .changed()
            {
                dirty = true;
                if !cfg.auto_relogin {
                    cfg.auto_relogin_any = false;
                }
            }
            if ui
                .add_enabled(
                    cfg.auto_relogin,
                    egui::Checkbox::new(&mut cfg.auto_relogin_any, "Relogin on AFK"),
                )
                .on_hover_text("Also log out and back in when the game marks you AFK.")
                .on_disabled_hover_text("Turn on Auto relogin first.")
                .changed()
            {
                dirty = true;
            }
            ui.horizontal(|ui| {
                ui.label("Delay");
                dirty |= theme::num_input(ui, &mut cfg.relog_delay, 1000..=20_000, 62.0)
                    .on_hover_text("Wait after reconnecting before the bot restarts, in milliseconds.")
                    .changed();
                ui.label("ms");
            });
        });
        dirty
    }

    fn card_boosts(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Boosts", |ui| {
            let available_boosts = self
                .boosts_cache
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            if self.boost_selected_idx >= available_boosts.len() {
                self.boost_selected_idx = 0;
            }
            let selected_label = available_boosts
                .get(self.boost_selected_idx)
                .map_or("Select boost...", |b| b.name.as_str());

            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let spacing = ui.spacing().item_spacing.x;
                    let can_add = available_boosts.get(self.boost_selected_idx).is_some();
                    if ui
                        .add_enabled_ui(can_add, |ui| {
                            theme::secondary_button(ui, "+ Add", [46.0, crate::theme::Space::CONTROL_H_COMPACT])
                                .on_hover_text("Add the chosen boost to the list below.")
                                .on_disabled_hover_text("Pick a boost from the menu first.")
                        })
                        .inner
                        .clicked()
                        && let Some(item) = available_boosts.get(self.boost_selected_idx)
                        && !cfg
                            .boosts
                            .iter()
                            .any(|b| b.id == item.id && b.name.eq_ignore_ascii_case(&item.name))
                    {
                        cfg.boosts.push(item.clone());
                        dirty = true;
                    }

                    if theme::refresh_icon_button(ui, 22.0)
                        .on_hover_text("Reload the boosts from your inventory.")
                        .clicked()
                    {
                        self.refresh_inventory_boosts();
                    }

                    let cb_w = (ui.available_width() - spacing * 0.5).floor().max(40.0);
                    let resp = theme::dropdown(
                        ui,
                        "bot_opt_boost_cb",
                        selected_label,
                        cb_w,
                        |ui| {
                            if available_boosts.is_empty() {
                                ui.label(
                                    RichText::new("Click the reload button to load boosts")
                                        .small()
                                        .weak(),
                                );
                            }
                            for (idx, item) in available_boosts.iter().enumerate() {
                                ui.selectable_value(&mut self.boost_selected_idx, idx, &item.name);
                            }
                        },
                    );
                    if available_boosts.get(self.boost_selected_idx).is_some() {
                        resp.response.clone().on_hover_text(selected_label);
                    } else {
                        resp.response
                            .clone()
                            .on_hover_text("Boosts found in your inventory. Reload to fill.");
                    }
                    if resp.response.clicked() && available_boosts.is_empty() {
                        self.refresh_inventory_boosts();
                    }
                });
            });

            ui.add_space(crate::theme::Space::XS);
            if cfg.boosts.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new("No boosts yet. Boosts are checked at start and every 10 seconds.")
                            .size(theme::Type::BODY - 1.0)
                            .color(theme::Palette::TEXT_MUTED),
                    )
                    .wrap(),
                );
            } else {
                let mut remove_idx: Option<usize> = None;
                egui::ScrollArea::vertical()
                    .id_salt("bot_opt_boosts_list")
                    .max_height(88.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (idx, boost) in cfg.boosts.iter().enumerate() {
                            ui.horizontal(|ui| {
                                let row_w = (ui.available_width() - 26.0).max(40.0);
                                ui.add_sized(
                                    [row_w, crate::theme::Space::CONTROL_H_COMPACT],
                                    egui::Label::new(
                                        RichText::new(format!("• {} ({})", boost.name, boost.id))
                                            .small(),
                                    )
                                    .truncate(),
                                );
                                if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false)
                                    .on_hover_text("Remove this boost from the list.")
                                    .clicked()
                                {
                                    remove_idx = Some(idx);
                                }
                            });
                        }
                    });
                if let Some(idx) = remove_idx {
                    cfg.boosts.remove(idx);
                    dirty = true;
                }
                ui.add_space(crate::theme::Space::XXS);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Checked at start and every 10 seconds")
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized([46.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Clear"))
                            .on_hover_text("Remove every boost from the list.")
                            .clicked()
                        {
                            cfg.boosts.clear();
                            dirty = true;
                        }
                    });
                });
            }
        });
        dirty
    }

    fn card_bot_behavior(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Bot Behavior", |ui| {
            ui.horizontal(|ui| {
                ui.label("Bot delay");
                dirty |= theme::num_input(ui, &mut cfg.bot_delay, 0..=5000, 50.0)
                    .on_hover_text("Pause after each step, in milliseconds.")
                    .changed();
                ui.label("ms");
            });
            ui.label(
                RichText::new("The skill delay is on the Combat tab.")
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
            );
            ui.add_space(crate::theme::Space::XS);
            ui.separator();
            dirty |= theme::checkbox(ui, &mut cfg.restart_upon_death, "Restart upon death")
                .on_hover_text("Start again from step 1 after you respawn.")
                .changed();
            dirty |= theme::checkbox(ui, &mut cfg.restart_on_afk, "Restart bot on AFK")
                .on_hover_text("Start again from step 1 when the game marks you AFK.")
                .changed();
            dirty |= theme::checkbox(
                ui,
                &mut cfg.skip_delay_index_if,
                "Skip delay on Index/If",
            )
            .on_hover_text("No pause after conditions, labels and index steps.")
            .changed();
        });
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn opening_the_settings_changes_no_server_and_shows_the_one_in_use() {
        for (server, shown) in [("", LAST_SERVER), ("Artix", "Artix")] {
            let mut window = BotManagerWindow::new(grimlite_bot::Bot::new(), None, None);
            let mut harness = egui_kittest::Harness::new_ui_state(
                |ui, (cfg, dirty): &mut (BotConfig, bool)| *dirty |= window.show_settings_tab(ui, cfg),
                (BotConfig { server: server.into(), ..BotConfig::default() }, false),
            );
            harness.run_steps(3);
            let before = BotConfig { server: server.into(), ..BotConfig::default() };
            assert!(!harness.state().1);
            assert_eq!(format!("{:?}", harness.state().0), format!("{before:?}"));

            // Every choice can be picked, the first one too.
            let mut pick = |from: &str, choice: &str| {
                harness.get_by_value(from).click();
                harness.run_steps(3);
                harness.get_by_label(choice).click();
                harness.run_steps(3);
                harness.state().clone()
            };
            let (cfg, dirty) = pick(shown, "Twilly");
            assert!(dirty && cfg.server == "Twilly");
            assert_eq!(pick("Twilly", LAST_SERVER).0.server, "");
        }
    }
}
