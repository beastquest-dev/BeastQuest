//! Following the tab's run: the bar while it goes on, and the box with the real error after it
//! stops. The error text comes from the run's own record, where credentials are already cut.
use super::*;
use crate::tools::progress_view;
use grimlite_bot::control::redact::redact;
use grimlite_bot::engine::run_record::RunOutcome;
use std::time::{Duration, Instant};

/// How long to wait for a finished run's record, which is saved off the running thread.
const RECORD_WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Watch {
    going: Option<Going>,
    /// A run that ended, until its record is read: its id and when it ended.
    ended: Option<(String, Instant)>,
}

struct Going {
    id: String,
    since: Instant,
    /// The tab's kill and drop counters at the start; `None` when the run was joined late, so
    /// no wrong number is shown.
    base: Option<(u64, u64)>,
}

pub(super) struct Failure {
    record: RunRecord,
    /// The message as shown and copied.
    message: String,
}

pub(super) fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn length(secs: u64) -> String {
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s} s"),
        (m, s) if m < 60 => format!("{m} min {s} s"),
        (m, _) => format!("{} h {} min", m / 60, m % 60),
    }
}

pub(super) fn plural(n: u64, one: &str) -> String {
    format!("{} {one}{}", thousands(i64::try_from(n).unwrap_or(i64::MAX)), if n == 1 { "" } else { "s" })
}

impl ScriptsWindow {
    /// Notices a run starting or ending, whoever started it.
    pub(in crate::tools::scripts) fn watch_run(&mut self, ctx: &Context) {
        self.maker_watch(ctx);
        let now = self.bot.runner.runs().current().map(|r| (r.run_id.clone(), r.kind));
        let watch = &mut self.farm.watch;
        let now_id = now.as_ref().map(|(id, _)| id.as_str());
        if now_id != watch.going.as_ref().map(|g| g.id.as_str()) {
            if let Some(old) = watch.going.take() {
                watch.ended = Some((old.id, Instant::now()));
            }
            if let Some((id, kind)) = now {
                // If a .gbot/chain started directly outside Farm (e.g. from Bot Manager), remember it.
                if matches!(kind, grimlite_bot::engine::run_record::RunKind::Gbot | grimlite_bot::engine::run_record::RunKind::QuestChain) {
                    let loaded_name = self.bot.runner.loaded_name();
                    let matches_file = matches!(&self.tab_last_script, Some(last_script::TabLastScript::File(f)) if
                        f.format != ScriptFormat::SkuaCs
                        && (f.title == loaded_name || f.path.file_name().is_some_and(|n| n.to_string_lossy() == loaded_name)));
                    if !matches_file && self.bot.runner.has_commands() {
                        self.tab_last_script = Some(last_script::TabLastScript::LoadedGbot);
                    }
                }
                // A run id starts with its start time in milliseconds.
                let started = id.split('-').next().and_then(|ms| ms.parse::<u64>().ok()).unwrap_or(0);
                let ago = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(Duration::ZERO, |d| d.saturating_sub(Duration::from_millis(started)));
                let state = &self.bot.state;
                self.farm.watch.going = Some(Going {
                    id,
                    since: Instant::now().checked_sub(ago).unwrap_or_else(Instant::now),
                    base: (ago < Duration::from_secs(2)).then(|| (state.kill_count(), state.drop_count())),
                });
                self.farm.failure = None;
                self.farm.show_log = false;
            }
        }
        let Some((id, at)) = self.farm.watch.ended.clone() else { return };
        if let Some(record) = self.run_store().and_then(|s| s.recent(8).into_iter().find(|r| r.run_id == id)) {
            self.farm.watch.ended = None;
            self.run_ended(record);
        } else if at.elapsed() > RECORD_WAIT {
            self.farm.watch.ended = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    pub(in crate::tools::scripts) fn run_ended(&mut self, record: RunRecord) {
        self.maker_ended(&record);
        self.farm.reading = Reading::Wanted;
        match record.outcome {
            RunOutcome::Finished => {
                self.status = Some((true, format!("{} finished after {}.", record.name, length(record.duration_s))));
            }
            RunOutcome::StoppedByOwner => self.status = None,
            // A refused start already said why where Start was pressed.
            RunOutcome::Refused => {}
            _ => {
                self.status = None;
                let message = match record.reason.trim() {
                    "" => "It stopped with an error and gave no message.".to_owned(),
                    text => redact(text).into_owned(),
                };
                self.farm.failure = Some(Failure { record, message });
            }
        }
    }

    pub(super) fn failure_showing(&self) -> bool {
        self.farm.failure.is_some()
    }

    /// The running script or bot: what it is doing, Pause where it can pause, and Stop.
    pub(in crate::tools::scripts) fn run_bar(&self, ui: &mut Ui) {
        let cs = skua::skua_run_status(&self.bot).filter(|s| s.running);
        if cs.is_none() && !self.bot.runner.is_running() {
            return;
        }
        let paused = cs.is_none() && self.bot.runner.is_paused();
        let (name, detail) = match &cs {
            Some(run) => {
                let last = run.lines.iter().rev().find(|s| !s.trim().is_empty());
                (run.script.clone(), last.map_or_else(|| "Starting...".into(), |l| redact(l).into_owned()))
            }
            None => (self.bot.runner.loaded_name(), progress_view::step_line(&self.bot)),
        };
        let mut facts = Vec::new();
        if let Some(going) = &self.farm.watch.going {
            facts.push(clock(going.since.elapsed().as_secs()));
            if let Some((kills, drops)) = going.base {
                facts.push(plural(self.bot.state.kill_count().saturating_sub(kills), "kill"));
                facts.push(plural(self.bot.state.drop_count().saturating_sub(drops), "drop"));
            }
        }
        let progress = self.bot.progress.snapshot();
        if cs.is_none() && progress.running {
            facts.push(plural(u64::from(progress.deaths), "death"));
        }
        let (mut stop, mut pause) = (false, false);
        theme::card(ui, "", |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), Space::CONTROL_H),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    stop = theme::danger_button(ui, "Stop", true, [64.0, Space::CONTROL_H])
                        .on_hover_text("Stop the current run on this tab")
                        .clicked();
                    if cs.is_none() {
                        pause = theme::secondary_button(
                            ui,
                            if paused { "Resume" } else { "Pause" },
                            [72.0, Space::CONTROL_H],
                        )
                        .clicked();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let color = if paused { Palette::WARNING } else { Palette::SUCCESS };
                        theme::status_dot(ui, color, !paused);
                        let name = if name.is_empty() { "your bot" } else { &name };
                        let state = if paused { "Paused" } else { "Running" };
                        // `truncate()` already shows the full text when elided; adding `.on_hover_text`
                        // would stack two tooltips.
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{state} {name}"))
                                    .strong()
                                    .color(Palette::TEXT_TITLE),
                            )
                            .truncate(),
                        );
                    });
                },
            );
            ui.add(
                egui::Label::new(
                    RichText::new(&detail)
                        .small()
                        .color(Palette::ACCENT_BRAND),
                )
                .wrap(),
            );
            if !facts.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(facts.join("  ·  "))
                            .small()
                            .color(Palette::TEXT_MUTED),
                    )
                    .wrap(),
                );
            }
            if cs.is_none() && (progress.kind == "quest_chain" || progress.warning.is_some()) {
                progress_view::panel(ui, &self.bot);
            }
        });
        if stop {
            if cs.is_some() {
                skua::stop_skua_script(&self.bot, "Stop was pressed on this tab");
            } else {
                self.bot.stop_bot();
            }
        } else if pause {
            self.bot.toggle_bot_pause();
        }
        ui.ctx().request_repaint_after(Duration::from_millis(300));
    }

    /// Why the last run stopped, in the script's own words, and what to do about it.
    pub(super) fn failure_box(&mut self, ui: &mut Ui) {
        let Some(failure) = &self.farm.failure else { return };
        let run = &failure.record;
        let title = format!("{} stopped after {}", run.name, length(run.duration_s));
        // A script's preview has its own gold button. The other pages give theirs up for this one.
        let gold = !matches!(self.farm.page, Page::Details | Page::Library);
        let log = skua::skua_run_status(&self.bot).filter(|s| !s.running && s.script == run.name);
        let (mut again, mut dismiss, mut logs) = (false, false, false);
        egui::Frame::new()
            .fill(Palette::DANGER_BG)
            .stroke(egui::Stroke::new(theme::Line::HAIRLINE, Palette::DANGER_BORDER))
            .corner_radius(theme::Radius::CARD)
            .inner_margin(theme::Pad::CARD)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(&title).strong().color(Palette::TEXT_TITLE));
                ScrollArea::vertical().id_salt("farm_failure").max_height(96.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&failure.message).size(Type::NOTE).color(Palette::DANGER)).wrap());
                });
                ui.add_space(Space::XS);
                ui.horizontal_wrapped(|ui| {
                    let size = [92.0, Space::CONTROL_H_COMPACT];
                    again = if gold {
                        theme::primary_button(ui, "Run again", size)
                    } else {
                        theme::secondary_button(ui, "Run again", size)
                    }.clicked();
                    let label = if self.farm.show_log { "Hide log" } else { "Show full log" };
                    logs = theme::secondary_button(ui, label, size).clicked();
                    if theme::secondary_button(ui, "Copy", [60.0, Space::CONTROL_H_COMPACT])
                        .on_hover_text("Copy this message").clicked() {
                        ui.ctx().copy_text(format!("{title}\n{}", failure.message));
                    }
                    dismiss = theme::secondary_button(ui, "Dismiss", [72.0, Space::CONTROL_H_COMPACT]).clicked();
                });
                if self.farm.show_log && let Some(log) = &log {
                    ScrollArea::vertical().id_salt("farm_failure_log").max_height(180.0).stick_to_bottom(true)
                        .auto_shrink([false, true]).show(ui, |ui| {
                            for line in &log.lines {
                                ui.add(egui::Label::new(RichText::new(redact(line)).small().monospace()).wrap());
                            }
                        });
                }
            });
        ui.add_space(Space::XS);
        if again {
            self.run_again();
        } else if dismiss {
            self.farm.failure = None;
        } else if logs {
            if log.is_some() {
                self.farm.show_log = !self.farm.show_log;
            } else {
                // A bot's lines are in the Logs window, with the rest of the tab's.
                self.farm.link = Some(Link::Logs);
            }
        }
    }

    /// Starts the script that failed once more, through the same review as the first time.
    fn run_again(&mut self) {
        let Some(name) = self.farm.failure.as_ref().map(|f| f.record.name.clone()) else { return };
        let same = |(title, path, _): &(String, PathBuf, ScriptFormat)| {
            path.file_name().is_some_and(|n| n.to_string_lossy() == name) || *title == name
        };
        if let Some((title, path, format)) = self.farm.started.clone().filter(same) {
            self.begin(title, path, format);
            return;
        }
        let found = match (&self.load, &self.farm.failure) {
            (LoadState::Ready(lib), Some(f)) => grimlite_bot::script_library::discovery::entry_of_run(lib, &f.record),
            _ => None,
        };
        if let Some(idx) = found {
            self.run_entry(idx);
        } else if self.bot.runner.loaded_name() == name && self.bot.runner.has_commands() {
            self.bot.start_bot();
        } else {
            self.find_by_name(&name);
        }
    }
}
