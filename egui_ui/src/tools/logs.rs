//! Detached Logs window with Debug, Script, and Chat tabs.

use crate::{show_detached_window, theme};
use crate::screen_secrets::{ScreenSecret, mark};
use egui::{Context, RichText, ScrollArea, TextEdit};
use grimlite_bot::Bot;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum LogTab {
    #[default]
    Debug,
    Script,
    Chat,
}

impl LogTab {
    const ALL: [Self; 3] = [Self::Debug, Self::Script, Self::Chat];
    const LABELS: [&'static str; 3] = ["Technical", "Script", "Chat"];

    fn index(self) -> usize {
        match self {
            Self::Debug => 0,
            Self::Script => 1,
            Self::Chat => 2,
        }
    }
}

/// Standalone Logs window supporting Debug, Script, and Chat channels.
pub struct LogsWindow {
    bot: Arc<Bot>,
    pub open: bool,
    tab: LogTab,
    filter: String,
    auto_scroll: bool,
    /// Cached source snapshot + filter key; refreshed only when the channel version, tab, or
    /// filter text changes instead of cloning every line each frame.
    cached_key: Option<(u64, LogTab, String)>,
    cached_lines: Vec<Arc<str>>,
}

impl LogsWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            bot,
            open: false,
            tab: LogTab::Debug,
            filter: String::new(),
            auto_scroll: true,
            cached_key: None,
            cached_lines: Vec::new(),
        }
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        show_detached_window(
            ctx,
            "grimlite_logs",
            "Logs",
            [560.0, 340.0],
            &mut open,
            |ui| {
                ui.label(
                    RichText::new(
                        "A running record of what the app and your bots are doing, plus game chat.",
                    )
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
                );
                ui.add_space(crate::theme::Space::XXS);
                ui.horizontal(|ui| {
                    let mut idx = self.tab.index();
                    theme::segmented_options(ui, &mut idx, &LogTab::LABELS, 210.0)
                        .on_hover_text("Technical: app details. Script: bot messages. Chat: game chat");
                    self.tab = LogTab::ALL[idx.min(2)];

                    ui.add_space(crate::theme::Space::SM);
                    theme::checkbox(ui, &mut self.auto_scroll, "Auto-scroll")
                        .on_hover_text("Keep the newest line in view");

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("Clear")
                            .on_hover_text("Erase the lines in this tab")
                            .clicked()
                        {
                            match self.tab {
                                LogTab::Debug => self.bot.logs.clear_debug(),
                                LogTab::Script => self.bot.logs.clear_script(),
                                LogTab::Chat => self.bot.logs.clear_chat(),
                            }
                        }
                        if ui
                            .button("Copy")
                            .on_hover_text("Copy the shown lines to the clipboard")
                            .clicked()
                        {
                            let lines = self.filtered_lines();
                            ui.ctx().copy_text(lines.join("\n"));
                        }
                    });
                });

                ui.add_space(crate::theme::Space::XS);
                ui.add(
                    TextEdit::singleline(&mut self.filter)
                        .hint_text("Filter logs...")
                        .desired_width(f32::INFINITY),
                )
                .on_hover_text("Type to show only lines with these words");
                ui.add_space(crate::theme::Space::XS);

                self.refresh_cache();
                let lines = &self.cached_lines;
                let list_h = (ui.available_height() - 8.0).max(60.0);
                theme::list_box(ui, Some(list_h), |ui| {
                    if lines.is_empty() {
                        ui.add_space(crate::theme::Space::XS);
                        crate::theme::empty_state(ui, "No lines yet. They appear here as the app, your bot and chat run.");
                        return;
                    }
                    const ROW_HEIGHT: f32 = 23.0;
                    ScrollArea::vertical()
                        .id_salt(("logs_scroll", self.tab.index()))
                        .stick_to_bottom(self.auto_scroll)
                        .auto_shrink([false, false])
                        .show_rows(ui, ROW_HEIGHT, lines.len(), |ui, range| {
                            if !range.is_empty() {
                                mark(ui.ctx(), ScreenSecret::MessageRows);
                            }
                            ui.spacing_mut().item_spacing.y = crate::theme::Space::XXS;
                            for idx in range {
                                let line = &lines[idx];
                                theme::list_row(ui, idx, false, 0, |ui| {
                                    ui.label(
                                        RichText::new(line.as_ref())
                                            .monospace()
                                            .size(theme::LIST_ITEM_FONT_SIZE),
                                    );
                                });
                            }
                        });
                });
            },
        );
        self.open = open;
    }

    fn refresh_cache(&mut self) {
        let snap = match self.tab {
            LogTab::Debug => self.bot.logs.debug_snapshot(),
            LogTab::Script => self.bot.logs.script_snapshot(),
            LogTab::Chat => self.bot.logs.chat_snapshot(),
        };
        let key = (snap.version, self.tab, self.filter.clone());
        if self.cached_key.as_ref() == Some(&key) {
            return;
        }
        let q = self.filter.trim().to_ascii_lowercase();
        self.cached_lines = if q.is_empty() {
            snap.lines
        } else {
            snap.lines
                .into_iter()
                .filter(|line| line.to_ascii_lowercase().contains(&q))
                .collect()
        };
        self.cached_key = Some(key);
    }

    fn filtered_lines(&self) -> Vec<String> {
        let raw = match self.tab {
            LogTab::Debug => self.bot.logs.debug_lines(),
            LogTab::Script => self.bot.logs.script_lines(),
            LogTab::Chat => self.bot.logs.chat_lines(),
        };
        let q = self.filter.trim().to_ascii_lowercase();
        if q.is_empty() {
            return raw;
        }
        raw.into_iter()
            .filter(|line| line.to_ascii_lowercase().contains(&q))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_refused_only_while_the_window_shows_rows() {
        let _g = crate::shell::snapshots::lock();
        let bot = Bot::new();
        bot.logs.clear_debug();
        let mut win = LogsWindow::new(bot.clone());
        win.open = true;
        let ctx = egui::Context::default();
        let marked = |win: &mut LogsWindow| {
            let mut seen = false;
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    win.show(ui.ctx());
                    seen = crate::screen_secrets::shown(ui.ctx())
                        .contains(&ScreenSecret::MessageRows);
                })
                .textures_delta
                .clear();
            }
            seen
        };
        assert!(!marked(&mut win), "no rows, nothing to hide");
        bot.logs.push_debug("a line");
        assert!(marked(&mut win));
        win.open = false;
        assert!(!marked(&mut win));
    }

    #[test]
    fn logs_window_does_not_grow_in_height() {
        let bot = Bot::new();
        let mut win = LogsWindow::new(bot);
        win.open = true;

        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        let mut heights = Vec::new();
        for _ in 0..8 {
            let mut out = ctx.run_ui(raw_input.clone(), |ui| {
                win.show(ui.ctx());
            });
            out.textures_delta.clear();
            let rect = ctx
                .memory(|m| m.area_rect(egui::Id::new("grimlite_logs")))
                .expect("logs window area rect");
            heights.push(rect.height());
        }

        let first = heights[2];
        for (frame, h) in heights.iter().enumerate().skip(2) {
            assert!(
                (*h - first).abs() <= 0.5,
                "Logs window height grew on frame {frame}: {heights:?}"
            );
        }
    }
}
