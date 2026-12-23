//! Bot Manager - Utilities tab (Bot Controls, Logs, Quick Tools, Packet, Messages).

use super::{BotManagerWindow, group_box, two_columns};
use crate::theme;
use egui::{RichText, ScrollArea, Ui};
use grimlite_bot::gbot::{BotCommand, BotConfig};

impl BotManagerWindow {
    pub(super) fn show_utilities_tab(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        two_columns(ui, |cols| {
            dirty |= self.card_bot_controls(&mut cols[0], cfg);
            cols[0].add_space(crate::theme::Space::SM);
            dirty |= self.card_logs(&mut cols[0], cfg);

            dirty |= self.card_quick_tools(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::SM);
            dirty |= self.card_messages(&mut cols[1], cfg);
            cols[1].add_space(crate::theme::Space::SM);
            dirty |= self.card_packet(&mut cols[1], cfg);
        });
        dirty
    }

    fn card_bot_controls(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Bot Controls", |ui| {
            let third = ((ui.available_width() - 8.0) / 3.0).max(48.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::Space::XS;
                if theme::secondary_button(ui, "Restart", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: start the list over from step 1.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::Restart);
                    dirty = true;
                }
                if theme::secondary_button(ui, "Stop", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: stop the bot at this point.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::Stop);
                    dirty = true;
                }
                if theme::secondary_button(ui, "Logout", [third, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: log out of the game.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::Logout);
                    dirty = true;
                }
            });
        });
        dirty
    }

    fn card_logs(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Logs", |ui| {
            theme::multiline_input(ui, &mut self.log_text, "Text", f32::INFINITY, 2)
                .on_hover_text("Message to write to the logs. Click a tag below to insert it.");
            ui.add_space(crate::theme::Space::XS);
            let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "Log Script", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: write this message to the Script log.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Log {
                            text: self.log_text.clone(),
                            debug: false,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Log Debug", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: write this message to the Debug log.")
                    .clicked()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Log {
                            text: self.log_text.clone(),
                            debug: true,
                        },
                    );
                    dirty = true;
                }
            });
            ui.add_space(crate::theme::Space::XS);
            ui.label(RichText::new("Tags you can insert").small().weak());
            theme::list_box(ui, None, |ui| {
                ui.set_min_width(ui.available_width());
                ScrollArea::vertical()
                    .id_salt("misc_log_references")
                    .max_height(64.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = crate::theme::Space::XXS;
                        for (row_idx, &token) in LOG_REFERENCES.iter().enumerate() {
                            let resp = theme::list_text_row(ui, row_idx, false, 0, token, None)
                                .on_hover_text("Click to insert into the log text.");
                            if resp.clicked() {
                                self.log_text.push_str(token);
                            }
                        }
                    });
            });
        });
        dirty
    }

    fn card_quick_tools(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Quick Tools", |ui| {
            let btn_w = 86.0;

            ui.horizontal(|ui| {
                ui.label("Delay");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "+ Delay", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Adds a step: pause for this long.")
                        .clicked()
                        && let Ok(ms) = self.delay_ms.trim().parse::<u64>()
                    {
                        self.push_command(cfg, BotCommand::Delay { ms });
                        dirty = true;
                    }
                    ui.label("ms");
                    let w = ui.available_width().max(28.0);
                    theme::text_input(ui, &mut self.delay_ms, "1000", w)
                        .on_hover_text("Time to wait in milliseconds. 1000 is one second.");
                });
            });

            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                ui.label("Sound");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Play Sound", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Adds a step: play an alert sound.")
                        .clicked()
                    {
                        self.push_command(
                            cfg,
                            BotCommand::Beep {
                                times: self.beep_times.max(1),
                            },
                        );
                        dirty = true;
                    }
                    ui.label("x");
                    let num_w = ui.available_width().max(28.0);
                    theme::num_input(ui, &mut self.beep_times, 1..=50, num_w)
                        .on_hover_text("How many times the sound plays.");
                });
            });

            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                ui.label("Level");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Set Level", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Adds a step: show this level on your screen only.")
                        .clicked()
                        && let Ok(lvl) = self.misc_level.trim().parse::<i32>()
                    {
                        let pkt = format!(
                            r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"levelUp","intExpToLevel":"2000","intLevel":{lvl}}}}}}}"#
                        );
                        self.push_command(
                            cfg,
                            BotCommand::Packet {
                                packet: pkt,
                                to_client: true,
                                spam_times: 1,
                                delay_ms: 500,
                            },
                        );
                        dirty = true;
                    }
                    let w = ui.available_width().max(28.0);
                    theme::text_input(ui, &mut self.misc_level, "100", w)
                        .on_hover_text("Level number to display.");
                });
            });

            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                ui.label("FPS");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(ui, "Set FPS", [btn_w, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Adds a step: change the game's frame rate.")
                        .clicked()
                    {
                        self.push_command(
                            cfg,
                            BotCommand::SetFPS {
                                fps: self.misc_fps.clamp(1, 60),
                            },
                        );
                        dirty = true;
                    }
                    let num_w = ui.available_width().max(28.0);
                    theme::num_input(ui, &mut self.misc_fps, 1..=60, num_w)
                        .on_hover_text("Frames per second, 1 to 60. Lower uses less power.");
                });
            });

            ui.add_space(crate::theme::Space::XS);
            let half = ((ui.available_width() - 5.0) * 0.5).floor().max(48.0);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "Provoke On", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: pull nearby monsters onto you.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::Provoke { enabled: true });
                    dirty = true;
                }
                if theme::secondary_button(ui, "Provoke Off", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: stop pulling monsters onto you.")
                    .clicked()
                {
                    self.push_command(cfg, BotCommand::Provoke { enabled: false });
                    dirty = true;
                }
            });
        });
        dirty
    }

    fn card_messages(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Messages", |ui| {
            theme::text_input(ui, &mut self.client_msg_text, "Hello World!", f32::INFINITY)
                .on_hover_text("Text to show in your game chat.");
            ui.add_space(crate::theme::Space::XS);
            let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
            ui.horizontal(|ui| {
                if theme::secondary_button(ui, "Add Warning", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: show this as a warning in chat.")
                    .clicked()
                    && !self.client_msg_text.trim().is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::ClientMessage {
                            message: self.client_msg_text.trim().to_string(),
                            is_warning: true,
                        },
                    );
                    dirty = true;
                }
                if theme::secondary_button(ui, "Add Info", [half, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: show this as a normal message in chat.")
                    .clicked()
                    && !self.client_msg_text.trim().is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::ClientMessage {
                            message: self.client_msg_text.trim().to_string(),
                            is_warning: false,
                        },
                    );
                    dirty = true;
                }
            });
        });
        dirty
    }

    fn card_packet(&mut self, ui: &mut Ui, cfg: &mut BotConfig) -> bool {
        let mut dirty = false;
        group_box(ui, "Packet", |ui| {
            theme::text_input(ui, &mut self.packet_text, "%xt%zm%...%", f32::INFINITY)
                .on_hover_text("Raw game message to send. For advanced users.");
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                let switch_w = 96.0;
                theme::segmented_switch(
                    ui,
                    &mut self.packet_to_client,
                    "Server",
                    "Client",
                    switch_w,
                )
                .on_hover_text("Server sends it to the game. Client fakes it to your screen.");
                let rem = ui.available_width().floor().max(48.0);
                if theme::secondary_button(ui, "+ Packet", [rem, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Adds a step: send this message.")
                    .clicked()
                    && !self.packet_text.trim().is_empty()
                {
                    self.push_command(
                        cfg,
                        BotCommand::Packet {
                            packet: self.packet_text.trim().to_string(),
                            to_client: self.packet_to_client,
                            spam_times: 1,
                            delay_ms: 0,
                        },
                    );
                    dirty = true;
                }
            });
        });
        dirty
    }
}

const LOG_REFERENCES: &[&str] = &[
    "{USERNAME}",
    "{MAP}",
    "{GOLD}",
    "{LEVEL}",
    "{CELL}",
    "{PAD}",
    "{HEALTH}",
    "{MANA}",
    "{TIME: 12}",
    "{TIME: 24}",
    "{CLEAR}",
    "{ITEM: item name}",
    "{ITEM MAX: item name}",
    "{INT VALUE: int name}",
];
