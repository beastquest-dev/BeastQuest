//! Standalone Game Options window.

use crate::bot_managers::FileDialogFn;
use crate::{
    MobileGraphicsApi, MobilePerfState, MobileRenderPreset, MobileVectorQuality,
    show_detached_window_sized, theme,
};
use egui::{Context, RichText, ScrollArea, Slider};
use grimlite_bot::Bot;
use grimlite_bot::host::FlashArg;
use std::sync::Arc;

/// Detached `Game Options` tool window (Gameplay toggles, Speed & FPS, Low Resource Mode,
/// Android Graphics & Memory controls, and Lag Killer Wallpaper).
pub struct GameOptionsWindow {
    bot: Arc<Bot>,
    pub open: bool,
    pick_image: Option<FileDialogFn>,
    mobile_perf: Option<Arc<MobilePerfState>>,
    pending_restart_api: Option<MobileGraphicsApi>,
}

impl GameOptionsWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            bot,
            open: false,
            pick_image: None,
            mobile_perf: None,
            pending_restart_api: None,
        }
    }

    pub fn has_modal_open(&self) -> bool {
        self.pending_restart_api.is_some()
    }

    pub fn set_image_dialog(&mut self, pick_image: Option<FileDialogFn>) {
        self.pick_image = pick_image;
    }

    pub fn set_mobile_perf(&mut self, mobile_perf: Arc<MobilePerfState>) {
        self.mobile_perf = Some(mobile_perf);
    }

    pub fn is_low_resource_mode(&self) -> bool {
        self.bot.options.is_low_resource_mode()
    }

    /// Renders the detached `Game Options` window when `self.open` is `true`, plus the
    /// centered Graphics API restart confirmation modal whenever active.
    pub fn show(&mut self, ctx: &Context) {
        if self.open {
            self.show_window(ctx);
        }
        self.show_graphics_restart_dialog(ctx);
    }

    fn show_window(&mut self, ctx: &Context) {

        let shown = self.bot.options.get();
        let mut opts = shown.clone();
        let mut open = self.open;
        let mut changed = false;
        let has_mobile_perf = self.mobile_perf.is_some();
        let default_size = if has_mobile_perf {
            [340.0, 520.0]
        } else {
            [325.0, 415.0]
        };

        show_detached_window_sized(
            ctx,
            "grimlite_options",
            "Game Options",
            default_size,
            Some([300.0, 340.0]),
            &mut open,
            |ui| {
                ScrollArea::vertical()
                    .id_salt("grimlite_options_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        crate::theme::comfortable(ui);

                        ui.label(
                            egui::RichText::new(
                                "Tweaks for how the game plays, looks and performs.",
                            )
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                        );
                        ui.add_space(crate::theme::Space::XS);

                        if !has_mobile_perf {
                            theme::card(ui, "Getting started", |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    crate::shell::onboarding::entry_points(ui);
                                });
                            });
                            ui.add_space(crate::theme::Space::SM);
                        }

                        theme::card(ui, "Gameplay", |ui| {
                            ui.columns(2, |cols| {
                                cols[0].spacing_mut().item_spacing.y = crate::theme::Space::XS;
                                cols[1].spacing_mut().item_spacing.y = crate::theme::Space::XS;
                                changed |= theme::checkbox(
                                    &mut cols[0],
                                    &mut opts.infinite_range,
                                    "Infinite range",
                                )
                                .on_hover_text("Attack monsters from any distance on the map")
                                .changed();
                                changed |= theme::checkbox(
                                    &mut cols[0],
                                    &mut opts.enemy_magnet,
                                    "Enemy magnet",
                                )
                                .on_hover_text("Pull monsters toward you so they stack up")
                                .changed();
                                changed |= theme::checkbox(
                                    &mut cols[0],
                                    &mut opts.skip_cutscenes,
                                    "Skip cutscenes",
                                )
                                .on_hover_text("Skip story cutscenes automatically")
                                .changed();
                                changed |= theme::checkbox(
                                    &mut cols[0],
                                    &mut opts.anti_counter,
                                    "Anti counter",
                                )
                                .on_hover_text("Pause attacks while a monster prepares a counter attack")
                                .changed();

                                changed |= theme::checkbox(
                                    &mut cols[1],
                                    &mut opts.provoke_monsters,
                                    "Provoke monsters",
                                )
                                .on_hover_text("Make every monster in the room target you")
                                .changed();
                                changed |= theme::checkbox(
                                    &mut cols[1],
                                    &mut opts.lag_killer,
                                    "Lag killer",
                                )
                                .on_hover_text("Hide the game picture to cut lag; the game keeps running")
                                .changed();
                                if theme::checkbox(
                                    &mut cols[1],
                                    &mut opts.hide_players,
                                    "Hide players",
                                )
                                .on_hover_text("Hide other players on the map")
                                .changed()
                                {
                                    changed = true;
                                    self.bot.spawn_flash_action(
                                        "setHidePlayers",
                                        vec![FlashArg::Bool(opts.hide_players)],
                                    );
                                }
                                changed |= theme::checkbox(
                                    &mut cols[1],
                                    &mut opts.disable_animations,
                                    "Disable effects and animations",
                                )
                                .on_hover_text("Turn off spell effects and animations to cut lag")
                                .changed();
                            });

                            ui.add_space(crate::theme::Space::XS);
                            ui.separator();
                            ui.add_space(crate::theme::Space::XXS);

                            let cell = self.bot.player_snapshot().cell;
                            let display_cell = if cell.is_empty() {
                                "Not in map".to_string()
                            } else {
                                format!("Current cell: {cell}")
                            };
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(display_cell)
                                        .small()
                                        .color(theme::Palette::TEXT_MUTED),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if theme::secondary_button(
                                            ui,
                                            "Set Spawn Point",
                                            [116.0, crate::theme::Space::CONTROL_H_COMPACT],
                                        )
                                        .on_hover_text("Make the current cell your respawn point")
                                        .clicked()
                                        {
                                            self.bot.spawn_flash_action("setSpawnPoint", vec![]);
                                        }
                                    },
                                );
                            });
                        });

                        ui.add_space(crate::theme::Space::SM);

                        theme::card(ui, "Speed and FPS", |ui| {
                            egui::Grid::new("game_opts_sliders_grid")
                                .num_columns(2)
                                .spacing(crate::theme::Space::GRID)
                                .show(ui, |ui| {
                                    ui.label("Walk speed");
                                    ui.horizontal(|ui| {
                                        // (On a copy: a slider pulls a value outside its range in
                                        // by being drawn, and an agent may hold up to 99.)
                                        let mut speed = opts.walk_speed;
                                        if ui
                                            .add(Slider::new(&mut speed, 4..=40))
                                            .on_hover_text("How fast your character walks. 8 is normal")
                                            .changed()
                                        {
                                            opts.walk_speed = speed;
                                            opts.walk_speed_enabled = speed != 8;
                                            changed = true;
                                        }
                                    });
                                    ui.end_row();

                                    ui.label("Game FPS");
                                    let mut fps = opts.fps;
                                    if ui
                                        .add(Slider::new(&mut fps, 10..=60))
                                        .on_hover_text("Frames per second of the game. Lower uses less CPU")
                                        .changed()
                                    {
                                        opts.fps = fps;
                                        changed = true;
                                    }
                                    ui.end_row();
                                });
                        });

                        ui.add_space(crate::theme::Space::SM);

                        theme::card(ui, "Low Resource Mode", |ui| {
                            let low_res = self.bot.options.is_low_resource_mode();
                            ui.horizontal(|ui| {
                                ui.label("Pause game graphics");
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if theme::toggle_button(
                                            ui,
                                            low_res,
                                            true,
                                            "Off",
                                            "Active",
                                            Some([78.0, crate::theme::Space::CONTROL_H_COMPACT]),
                                        )
                                        .on_hover_text("Stop drawing the game to save CPU; bots keep running")
                                        .clicked()
                                        {
                                            self.bot.set_low_resource_mode(!low_res);
                                        }
                                    },
                                );
                            });
                            ui.add_space(crate::theme::Space::XXS);
                            ui.label(
                                RichText::new(
                                    "Stops drawing the game but keeps bots, scripts and the connection running. Good for long sessions or many accounts.",
                                )
                                .small()
                                .color(theme::Palette::TEXT_MUTED),
                            );
                        });

                        if let Some(perf) = self.mobile_perf.clone() {
                            ui.add_space(crate::theme::Space::SM);
                            theme::card(ui, "Graphics and Memory (Android)", |ui| {
                                let saved_api = perf.graphics_api();
                                let active_backend = perf.active_backend();
                                let mut picked_api: Option<MobileGraphicsApi> = None;
                                ui.horizontal(|ui| {
                                    ui.label("Graphics API");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            for api in [
                                                MobileGraphicsApi::SoftwareCpu,
                                                MobileGraphicsApi::Gl,
                                                MobileGraphicsApi::Vulkan,
                                                MobileGraphicsApi::Auto,
                                            ] {
                                                if ui
                                                    .selectable_label(
                                                        saved_api == api,
                                                        api.display_name(),
                                                    )
                                                    .on_hover_text("How the game is drawn. Takes effect after a restart")
                                                    .clicked()
                                                {
                                                    picked_api = Some(api);
                                                }
                                            }
                                        },
                                    );
                                });
                                if let Some(new_api) = picked_api
                                    && new_api != saved_api
                                {
                                    perf.set_graphics_api(new_api);
                                    if perf.graphics_api_needs_restart() {
                                        self.pending_restart_api = Some(new_api);
                                    } else {
                                        self.pending_restart_api = None;
                                    }
                                }
                                let needs_restart = perf.graphics_api_needs_restart();
                                let backend_note = if active_backend.is_empty() {
                                    "Restart app to apply Graphics API".to_string()
                                } else if needs_restart {
                                    format!("Active: {active_backend} · restart required")
                                } else {
                                    format!("Active: {active_backend}")
                                };
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(backend_note)
                                            .small()
                                            .color(if needs_restart {
                                                theme::Palette::WARNING
                                            } else {
                                                theme::Palette::TEXT_MUTED
                                            }),
                                    );
                                    if needs_restart {
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button("Restart")
                                                    .on_hover_text("Restart the app to use the new graphics setting")
                                                    .clicked() {
                                                    self.pending_restart_api =
                                                        Some(perf.graphics_api());
                                                }
                                            },
                                        );
                                    }
                                });

                                ui.add_space(crate::theme::Space::XS);
                                let preset = perf.render_preset();
                                ui.horizontal(|ui| {
                                    ui.label("Render Scale");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .selectable_label(
                                                    preset == MobileRenderPreset::Fast540p,
                                                    "540p",
                                                )
                                                .on_hover_text("Lowest detail, fastest")
                                                .clicked()
                                            {
                                                perf.set_render_preset(
                                                    MobileRenderPreset::Fast540p,
                                                );
                                            }
                                            if ui
                                                .selectable_label(
                                                    preset == MobileRenderPreset::Balanced660p,
                                                    "660p",
                                                )
                                                .on_hover_text("Middle detail and speed")
                                                .clicked()
                                            {
                                                perf.set_render_preset(
                                                    MobileRenderPreset::Balanced660p,
                                                );
                                            }
                                            if ui
                                                .selectable_label(
                                                    preset == MobileRenderPreset::Native,
                                                    "Native",
                                                )
                                                .on_hover_text("Full detail, slowest")
                                                .clicked()
                                            {
                                                perf.set_render_preset(MobileRenderPreset::Native);
                                            }
                                        },
                                    );
                                });

                                ui.add_space(crate::theme::Space::XS);
                                let vq = perf.vector_quality();
                                ui.horizontal(|ui| {
                                    ui.label("Vector Quality");
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .selectable_label(
                                                    vq == MobileVectorQuality::Low,
                                                    "Low",
                                                )
                                                .on_hover_text("Rougher shapes, faster")
                                                .clicked()
                                            {
                                                perf.set_vector_quality(MobileVectorQuality::Low);
                                            }
                                            if ui
                                                .selectable_label(
                                                    vq == MobileVectorQuality::Medium,
                                                    "Medium",
                                                )
                                                .on_hover_text("Balanced shapes and speed")
                                                .clicked()
                                            {
                                                perf.set_vector_quality(
                                                    MobileVectorQuality::Medium,
                                                );
                                            }
                                            if ui
                                                .selectable_label(
                                                    vq == MobileVectorQuality::High,
                                                    "High",
                                                )
                                                .on_hover_text("Smoothest shapes, slowest")
                                                .clicked()
                                            {
                                                perf.set_vector_quality(MobileVectorQuality::High);
                                            }
                                        },
                                    );
                                });

                                ui.add_space(crate::theme::Space::XS);
                                let mut interp = perf.frame_interpolation();
                                if theme::checkbox(
                                    ui,
                                    &mut interp,
                                    "Smooth motion (60-120 Hz)",
                                )
                                .on_hover_text("Adds in-between frames so motion looks smoother")
                                .changed()
                                {
                                    perf.set_frame_interpolation(interp);
                                }

                                ui.add_space(crate::theme::Space::XXS);
                                let mut show_fps = perf.show_fps();
                                ui.horizontal(|ui| {
                                    if theme::checkbox(ui, &mut show_fps, "Show frame rate")
                                        .on_hover_text("Show the current frames per second on screen")
                                        .changed()
                                    {
                                        perf.set_show_fps(show_fps);
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .button("Free Memory Now")
                                                .on_hover_text("Clear cached data to free up memory")
                                                .clicked() {
                                                perf.trigger_free_memory();
                                            }
                                        },
                                    );
                                });
                                let free_status = perf.free_status();
                                if !free_status.is_empty() {
                                    ui.label(
                                        RichText::new(free_status)
                                            .small()
                                            .color(theme::Palette::SUCCESS),
                                    );
                                }
                            });

                            ui.add_space(crate::theme::Space::SM);

                            theme::card(ui, "Background Alerts", |ui| {
                                let mut qol = perf.qol_settings();
                                let mut changed = false;
                                changed |= theme::checkbox(
                                    ui,
                                    &mut qol.alert_disconnect,
                                    "Disconnect / Kicked",
                                )
                                .on_hover_text("Alert you if you get disconnected or kicked")
                                .changed();
                                changed |= theme::checkbox(
                                    ui,
                                    &mut qol.alert_bot_stopped,
                                    "Bot Stopped / Finished",
                                )
                                .on_hover_text("Alert you when a bot stops or finishes")
                                .changed();
                                changed |= theme::checkbox(
                                    ui,
                                    &mut qol.alert_whisper,
                                    "Incoming Whispers",
                                )
                                .on_hover_text("Alert you when someone whispers you")
                                .changed();
                                changed |= theme::checkbox(
                                    ui,
                                    &mut qol.alert_whitelist_drop,
                                    "Whitelisted Drops",
                                )
                                .on_hover_text("Alert you when a wanted item drops")
                                .changed();
                                if changed {
                                    perf.update_qol_settings(|s| {
                                        s.alert_disconnect = qol.alert_disconnect;
                                        s.alert_bot_stopped = qol.alert_bot_stopped;
                                        s.alert_whisper = qol.alert_whisper;
                                        s.alert_whitelist_drop = qol.alert_whitelist_drop;
                                        s.alert_staff_detected = true;
                                    });
                                }
                            });
                        }

                        ui.add_space(crate::theme::Space::SM);

                        theme::card(ui, "Lag Killer Wallpaper", |ui| {
                            let has_wp = opts.lag_killer_image.is_some();
                            let display = if has_wp {
                                "Cached (960×550)"
                            } else {
                                "None (Black)"
                            };
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(display)
                                        .small()
                                        .color(if has_wp {
                                            theme::Palette::SUCCESS
                                        } else {
                                            theme::Palette::TEXT_MUTED
                                        }),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if has_wp
                                            && ui
                                                .button("Clear")
                                                .on_hover_text("Remove the wallpaper and go back to black")
                                                .clicked() {
                                            grimlite_bot::options::clear_lag_killer_wallpaper_cache();
                                            opts.lag_killer_image = None;
                                            changed = true;
                                        }
                                        if ui
                                            .button("Choose...")
                                            .on_hover_text(
                                                "Pick a PNG or JPG. It is cropped to fit",
                                            )
                                            .clicked()
                                            && let Some(ref picker) = self.pick_image
                                            && let Some(path) = picker()
                                        {
                                            match grimlite_bot::options::prepare_lag_killer_wallpaper(
                                                &path,
                                            ) {
                                                Ok(cached) => {
                                                    opts.lag_killer_image = Some(
                                                        cached.to_string_lossy().to_string(),
                                                    );
                                                    opts.lag_killer_image_rev = opts
                                                        .lag_killer_image_rev
                                                        .wrapping_add(1);
                                                    changed = true;
                                                }
                                                Err(e) => {
                                                    self.bot
                                                        .logs
                                                        .push_debug(format!("[LagKiller] {e}"));
                                                }
                                            }
                                        }
                                    },
                                );
                            });
                        });
                    });
            },
        );

        if changed {
            // Only what was changed here: a run may have ended since the options were read.
            self.bot.apply_owner_change(&shown, &opts);
        }
        self.open = open;
    }

    fn show_graphics_restart_dialog(&mut self, ctx: &Context) {
        let Some(target_api) = self.pending_restart_api else {
            return;
        };
        let Some(perf) = self.mobile_perf.clone() else {
            self.pending_restart_api = None;
            return;
        };

        let mut keep_open = true;
        let mut restart_now = false;

        let modal_resp = egui::Modal::new(egui::Id::new("grimlite_graphics_restart_modal"))
            .frame(theme::window_frame(ctx))
            .backdrop_color(crate::theme::Palette::SCRIM)
            .show(ctx, |ui| {
                ui.set_width(320.0);
                let prev_spacing = ui.spacing().item_spacing;
                ui.spacing_mut().item_spacing.y = 0.0;

                theme::window_header(
                    ui,
                    "Restart Required",
                    Some(theme::Palette::ACCENT_BRAND),
                    None,
                    Some(&mut keep_open),
                );

                egui::Frame::NONE
                    .inner_margin(crate::theme::Pad::WINDOW)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = prev_spacing;

                        ui.label(
                            RichText::new(format!(
                                "Graphics API set to {}.",
                                target_api.display_name()
                            ))
                            .strong()
                            .size(crate::theme::Type::BODY)
                            .color(theme::Palette::TEXT_PRIMARY),
                        );
                        ui.add_space(crate::theme::Space::XS);
                        ui.label(
                            RichText::new(
                                "BeastQuest needs to restart to initialize the new graphics backend.",
                            )
                            .color(theme::Palette::TEXT_PRIMARY),
                        );
                        ui.add_space(crate::theme::Space::XS);
                        ui.label(
                            RichText::new(
                                "Restarting will disconnect active sessions and stop running bots. Choose Later to apply on next launch.",
                            )
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                        );

                        ui.add_space(crate::theme::Space::LG);
                        ui.horizontal(|ui| {
                            if theme::primary_button(ui, "Restart Now", [112.0, crate::theme::Space::CONTROL_H])
                                .on_hover_text("Close and reopen the app now")
                                .clicked() {
                                restart_now = true;
                                keep_open = false;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add_sized([80.0, crate::theme::Space::CONTROL_H], egui::Button::new("Later"))
                                        .on_hover_text("Apply the change next time you open the app")
                                        .clicked()
                                    {
                                        keep_open = false;
                                    }
                                },
                            );
                        });
                    });
            });

        if modal_resp.should_close() {
            keep_open = false;
        }

        if restart_now {
            self.pending_restart_api = None;
            perf.trigger_restart_app();
        } else if !keep_open {
            self.pending_restart_api = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grimlite_bot::options::OptionField;

    fn text_at(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
            egui::Shape::Vec(all) => all.iter().find_map(|s| text_at(s, label)),
            _ => None,
        }
    }

    /// Changing one option by hand ends the hold on it and on no other, even one held at a
    /// value its slider does not reach.
    #[test]
    fn a_click_ends_only_the_hold_on_what_it_changes() {
        let _g = crate::shell::snapshots::lock();
        let bot = Bot::new();
        bot.options
            .hold(
                1,
                &[
                    (OptionField::WalkSpeed, 60),
                    (OptionField::WalkSpeedEnabled, 1),
                    (OptionField::LagKiller, 0),
                ],
            )
            .unwrap();
        let mut window = GameOptionsWindow::new(bot.clone());
        window.open = true;
        let ctx = Context::default();
        let mut draw = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| window.show(ui.ctx()));
            out.textures_delta.clear();
            out.shapes.iter().find_map(|s| text_at(&s.shape, "Lag killer"))
        };
        draw(Vec::new());
        let pos = draw(Vec::new()).expect("the Lag killer switch is drawn");
        assert_eq!(bot.options.holds().len(), 3, "drawing changes nothing");
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(vec![egui::Event::PointerMoved(pos)]);
        draw(vec![button(true)]);
        draw(vec![button(false)]);
        assert!(bot.options.get().lag_killer, "the click took");
        let held: Vec<_> = bot.options.holds().iter().map(|h| h.field).collect();
        assert_eq!(held, [OptionField::WalkSpeed, OptionField::WalkSpeedEnabled]);
        assert_eq!(bot.options.get().walk_speed, 60);
    }
}
