//! BeastQuest: Performance window (Options > Performance), the one place for memory and speed:
//! memory now and its limit, the warning level, Free memory now, Restart game, the FPS cap,
//! the render scale, slowing down in the background and the Lag Killer presets. The app
//! applies each change (see `perf::PerfBridge`); without a bridge (no app behind it) only the
//! live CPU and memory are shown.

use crate::perf::{
    LagPreset, MEMORY_CHOICES_MB, PerfAction, PerfBridge, RenderScale, SettingsChange,
    effective_warn_mb, memory_label,
};
use crate::{show_detached_window, system, theme};
use egui::{Context, RichText, Ui};
use grimlite_bot::options::FPS_RANGE;
use std::sync::Arc;

/// The FPS cap's fixed choices; anything else is "Custom".
const FPS_CHOICES: [i32; 2] = [24, 30];

#[derive(Default)]
pub struct PerformanceWindow {
    pub open: bool,
    resources: system::ResourceMonitor,
    bridge: Option<Arc<PerfBridge>>,
    /// "Custom" was picked for the FPS cap: its slider shows even while it sits on 24 or 30.
    custom_fps: bool,
    /// The Restart game confirmation is up.
    confirm_restart: bool,
}

impl PerformanceWindow {
    /// Shows `snapshot` instead of live figures (pictures and tests).
    #[cfg(test)]
    pub(crate) fn freeze_resources(&mut self, snapshot: system::ResourceSnapshot) {
        self.resources = system::ResourceMonitor::frozen(snapshot);
    }

    pub fn set_bridge(&mut self, bridge: Arc<PerfBridge>) {
        self.bridge = Some(bridge);
    }

    /// The link to the app, for the problem report.
    pub(crate) fn bridge(&self) -> Option<&PerfBridge> {
        self.bridge.as_deref()
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        // Sampled once a second, and only while this window is open.
        let res = self
            .resources
            .sample(std::time::Duration::from_secs(1))
            .clone();
        ctx.request_repaint_after(std::time::Duration::from_secs(1));

        let bridge = self.bridge.clone();
        let mut custom_fps = self.custom_fps;
        let mut confirm_restart = false;
        let mut open = self.open;
        show_detached_window(
            ctx,
            "beastquest_performance",
            "Performance",
            [380.0, 470.0],
            &mut open,
            |ui| {
                ui.spacing_mut().item_spacing.y = crate::theme::Space::MD;
                if let Some(bridge) = &bridge {
                    memory_card(ui, bridge, &res, &mut confirm_restart);
                    speed_card(ui, bridge, &mut custom_fps);
                }
                theme::card(ui, "This app", |ui| {
                    ui.spacing_mut().item_spacing.y = crate::theme::Space::SM;
                    theme::stat_bar(
                        ui,
                        "CPU",
                        &format!("{:.1}%", res.cpu_percent),
                        (res.cpu_percent / 100.0).clamp(0.0, 1.0),
                        theme::Palette::METER_PROGRESS,
                    );
                    if bridge.is_none() {
                        let ram_scale = res.peak_ram_mb.max(512.0);
                        theme::stat_bar(
                            ui,
                            "Memory",
                            &format!("{:.0} MB (peak {:.0} MB)", res.ram_mb, res.peak_ram_mb),
                            (res.ram_mb / ram_scale).clamp(0.0, 1.0),
                            theme::Palette::METER_OK,
                        );
                    }
                    let h = res.uptime_secs / 3600;
                    let m = (res.uptime_secs % 3600) / 60;
                    let s = res.uptime_secs % 60;
                    ui.label(
                        RichText::new(format!("Running for {h:02}:{m:02}:{s:02}"))
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                    );
                });
            },
        );
        self.open = open;
        self.custom_fps = custom_fps;
        if confirm_restart {
            self.confirm_restart = true;
        }
        if self.confirm_restart
            && let Some(bridge) = &self.bridge
        {
            match theme::confirm_dialog(
                ctx,
                "beastquest_restart_game",
                "Restart game?",
                "Every tab closes and the game opens again at the login screen. Running bots stop.",
                "Restart",
                true,
            ) {
                theme::ConfirmAction::Confirmed => {
                    bridge.request(PerfAction::RestartGame);
                    self.confirm_restart = false;
                }
                theme::ConfirmAction::Cancelled => self.confirm_restart = false,
                theme::ConfirmAction::Pending => {}
            }
        }
    }
}

/// A setting's name, with its hint on hover.
fn row_label(ui: &mut Ui, label: &str, hint: &str) {
    ui.label(RichText::new(label).color(theme::Palette::TEXT_PRIMARY))
        .on_hover_text(hint);
}

fn memory_card(
    ui: &mut Ui,
    bridge: &PerfBridge,
    res: &system::ResourceSnapshot,
    confirm_restart: &mut bool,
) {
    let view = bridge.view();
    theme::card(ui, "Memory", |ui| {
        ui.spacing_mut().item_spacing.y = crate::theme::Space::SM;
        let limit = view.memory_limit_mb;
        let scale = if limit == 0 {
            res.peak_ram_mb.max(512.0)
        } else {
            limit as f32
        };
        let fill = if limit != 0 && res.ram_mb >= limit as f32 {
            theme::Palette::DANGER
        } else {
            theme::Palette::METER_OK
        };
        // (On macOS the same figure Activity Monitor shows, see `system::phys_footprint_bytes`.)
        theme::stat_bar(
            ui,
            "In use",
            &if limit == 0 {
                format!("{:.0} MB, no limit set", res.ram_mb)
            } else {
                format!("{:.0} MB of {}", res.ram_mb, memory_label(limit))
            },
            (res.ram_mb / scale).clamp(0.0, 1.0),
            fill,
        );

        egui::Grid::new("beastquest_perf_memory")
            .num_columns(2)
            .spacing(crate::theme::Space::GRID)
            .show(ui, |ui| {
                row_label(
                    ui,
                    "Memory limit",
                    "Above this, BeastQuest frees caches and unused game files.",
                );
                theme::dropdown(ui, "perf_memory_limit", memory_label(limit), 120.0, |ui| {
                    for mb in MEMORY_CHOICES_MB {
                        if ui
                            .selectable_label(mb == limit, memory_label(mb))
                            .on_hover_text("BeastQuest tries to stay under this.")
                            .clicked()
                        {
                            bridge.request(PerfAction::SetMemoryLimit(mb));
                        }
                    }
                });
                ui.end_row();

                let shown_warn = effective_warn_mb(view.settings.warn_mb, limit);
                row_label(
                    ui,
                    "Warn at",
                    "Past this, a notice offers to restart the game.",
                );
                theme::dropdown(ui, "perf_warn", memory_label(shown_warn), 120.0, |ui| {
                    for mb in MEMORY_CHOICES_MB
                        .into_iter()
                        .filter(|&mb| mb == 0 || limit == 0 || mb < limit)
                    {
                        if ui
                            .selectable_label(mb == shown_warn, memory_label(mb))
                            .on_hover_text("Warn once memory passes this.")
                            .clicked()
                        {
                            let mut settings = view.settings;
                            settings.warn_mb = mb;
                            bridge.request(PerfAction::SetSettings(SettingsChange { shown: view.settings, picked: settings }));
                        }
                    }
                });
                ui.end_row();
            });

        ui.horizontal(|ui| {
            if theme::primary_button(ui, "Free memory now", [130.0, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Frees caches and game files nothing uses, right now.")
                .clicked()
            {
                bridge.request(PerfAction::FreeMemoryNow);
            }
            if theme::danger_button(ui, "Restart game", true, [110.0, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Reloads the game to the login screen, freeing its memory.")
                .clicked()
            {
                *confirm_restart = true;
            }
        });
        if let Some(freed) = &view.last_freed {
            ui.label(
                RichText::new(freed)
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
            );
        }
    });
}

fn speed_card(ui: &mut Ui, bridge: &PerfBridge, custom_fps: &mut bool) {
    let view = bridge.view();
    theme::card(ui, "Speed", |ui| {
        ui.spacing_mut().item_spacing.y = crate::theme::Space::SM;
        let mut settings = view.settings;

        row_label(
            ui,
            "FPS cap",
            "Frames per second for every tab. Lower uses less CPU.",
        );
        let fixed = FPS_CHOICES.iter().position(|&fps| fps == settings.fps_cap);
        let mut index = match fixed {
            Some(i) if !*custom_fps => i,
            _ => FPS_CHOICES.len(),
        };
        let before = index;
        theme::segmented_options(ui, &mut index, &["24", "30", "Custom"], 240.0)
            .on_hover_text("24 is lightest. Custom picks any rate from 10 to 60.");
        if index != before {
            *custom_fps = index == FPS_CHOICES.len();
            if let Some(&fps) = FPS_CHOICES.get(index) {
                settings.fps_cap = fps;
            }
        }
        if *custom_fps || fixed.is_none() {
            ui.add(egui::Slider::new(&mut settings.fps_cap, FPS_RANGE).suffix(" fps"))
                .on_hover_text("Any frame rate from 10 to 60.");
        }

        row_label(
            ui,
            "Render scale",
            "Draws the game with fewer pixels: softer, but lighter.",
        );
        let mut render = RenderScale::ALL
            .iter()
            .position(|&r| r == view.render)
            .unwrap_or(0);
        let labels: Vec<&str> = RenderScale::ALL.iter().map(|r| r.label()).collect();
        if theme::segmented_options(ui, &mut render, &labels, 300.0)
            .on_hover_text(if view.retina {
                "1x Retina draws a quarter of the pixels on this screen."
            } else {
                "1x Retina only differs from Full on a Retina screen."
            })
            .clicked()
            && RenderScale::ALL[render] != view.render
        {
            bridge.request(PerfAction::SetRenderScale(RenderScale::ALL[render]));
        }

        theme::checkbox(
            ui,
            &mut settings.slow_in_background,
            "Slow down in background",
        )
        .on_hover_text("The game runs slowly while BeastQuest is not the active app.");

        row_label(
            ui,
            "Lag Killer",
            "One click: Low hides players and animations, Best shows all.",
        );
        let mut preset = LagPreset::ALL
            .iter()
            .position(|&p| p == settings.lag_preset)
            .unwrap_or(LagPreset::ALL.len() - 1);
        let preset_labels: Vec<&str> = LagPreset::ALL.iter().map(|p| p.label()).collect();
        let preset_clicked = theme::segmented_options(ui, &mut preset, &preset_labels, 240.0)
            .on_hover_text("Sets render scale, animations and other players together.")
            .clicked();
        if preset_clicked {
            // (Picking the current preset again applies it again: options may have changed.)
            bridge.request(PerfAction::ApplyPreset(LagPreset::ALL[preset]));
        } else if settings != view.settings {
            bridge.request(PerfAction::SetSettings(SettingsChange { shown: view.settings, picked: settings }));
        }
    });
}
