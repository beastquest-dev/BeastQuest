//! Beast Sense: one page about the run in progress. It reads what the recorder
//! (`grimlite_bot::engine::sense`) and the game state already hold, and sends nothing. A closed
//! window does no work; an open one works out its numbers again only when something was recorded
//! or a second has passed.

use crate::theme::{self, Palette, Space, Type};
use egui::{Context, RichText, ScrollArea, Ui};
use grimlite_bot::Bot;
use grimlite_bot::engine::sense::{Entry, Kind, QuestNeeds, RunView, Sense, Tally};
use grimlite_bot::script_library::data::{RefData, default_data_dir};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

type SaveDialog = Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>;

const FILTERS: [(&str, Option<Kind>); 7] = [
    ("All", None),
    ("Drops", Some(Kind::Drop)),
    ("Kills", Some(Kind::Kill)),
    ("Deaths", Some(Kind::Death)),
    ("Quests", Some(Kind::Quest)),
    ("Shop", Some(Kind::Shop)),
    ("Run", Some(Kind::Run)),
];

/// What the page shows, worked out once for a revision and a second.
struct Page {
    key: (u64, u64),
    run: Option<RunView>,
    quests: Vec<QuestNeeds>,
    /// Newest first.
    timeline: Vec<Entry>,
    lines_dropped: u64,
    logged_in: bool,
}

pub struct SenseWindow {
    pub open: bool,
    bot: Arc<Bot>,
    sense: Arc<Sense>,
    filter: usize,
    page: Option<Page>,
    born: Instant,
    /// The drop tables on this computer, read once when the page is first opened.
    tables: Arc<OnceLock<Option<RefData>>>,
    loading: bool,
    save_dialog: Option<SaveDialog>,
    saved: Option<String>,
    /// Pictures draw made-up numbers that must not be worked out again.
    #[cfg(test)]
    frozen: bool,
}

impl SenseWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            open: false,
            sense: Sense::attach(&bot),
            bot,
            filter: 0,
            page: None,
            born: Instant::now(),
            tables: Arc::default(),
            loading: false,
            save_dialog: None,
            saved: None,
            #[cfg(test)]
            frozen: false,
        }
    }

    pub fn set_save_dialog(&mut self, dialog: Option<SaveDialog>) {
        self.save_dialog = dialog;
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        self.load_tables(ctx);
        self.update();
        let mut open = self.open;
        crate::show_detached_window_sized(
            ctx,
            "beastquest_sense",
            "Beast Sense",
            [560.0, 600.0],
            Some([300.0, 300.0]),
            &mut open,
            |ui| {
                ScrollArea::vertical()
                    .id_salt("beast_sense")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.body(ui));
            },
        );
        self.open = open;
        // The clock and the rates move; a change in the game repaints on its own.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn load_tables(&mut self, ctx: &Context) {
        if std::mem::replace(&mut self.loading, true) {
            return;
        }
        let (tables, ctx) = (self.tables.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("beast-sense-tables".into()).spawn(move || {
            let _ = tables.set(RefData::load(&default_data_dir()).ok());
            ctx.request_repaint();
        });
        // Without them the page says "unknown" for where to get an item.
        if let Err(e) = spawned {
            self.bot.logs.push_debug(format!("[Beast Sense] the drop tables were not read: {e}"));
        }
    }

    fn update(&mut self) {
        #[cfg(test)]
        if self.frozen {
            return;
        }
        let logged_in = self.bot.is_logged_in();
        let key = (self.sense.revision(), self.born.elapsed().as_secs());
        if self.page.as_ref().is_some_and(|p| p.key == key && p.logged_in == logged_in) {
            return;
        }
        let now = Instant::now();
        let (mut timeline, lines_dropped) = self.sense.timeline();
        timeline.reverse();
        self.page = Some(Page {
            key,
            run: self.sense.run_view(&self.bot, now),
            quests: self.sense.quests(&self.bot, self.tables.get().and_then(Option::as_ref)),
            timeline,
            lines_dropped,
            logged_in,
        });
    }

    fn body(&mut self, ui: &mut Ui) {
        let Some(page) = &self.page else { return };
        let mut save = false;
        theme::card(ui, "How is my run going?", |ui| match &page.run {
            Some(run) => run_card(ui, run),
            None if !page.logged_in => theme::empty_state(ui, "Log in to see your run."),
            None => theme::empty_state(ui, "No run yet. Start a script from Farm and it shows here."),
        });
        theme::card(ui, "What does this quest still need?", |ui| {
            if page.quests.is_empty() {
                let none = if page.logged_in { "No active quests." } else { "Unknown while logged out." };
                theme::empty_state(ui, none);
            }
            for quest in &page.quests {
                quest_needs(ui, quest);
            }
        });
        theme::card(ui, "What just happened?", |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, (label, _)) in FILTERS.iter().enumerate() {
                    if ui.selectable_label(self.filter == i, *label).clicked() {
                        self.filter = i;
                    }
                }
            });
            let wanted = FILTERS[self.filter].1;
            let lines: Vec<&Entry> = page.timeline.iter().filter(|e| wanted.is_none_or(|k| e.kind == k)).collect();
            if lines.is_empty() {
                theme::empty_state(ui, "Nothing yet.");
            } else {
                timeline_rows(ui, &lines);
            }
            if page.lines_dropped > 0 {
                muted(ui, &format!("{} older lines did not fit.", page.lines_dropped));
            }
            if page.run.is_some() {
                ui.horizontal(|ui| {
                    let label = if self.save_dialog.is_some() { "Save…" } else { "Copy" };
                    save = theme::secondary_button(ui, label, [80.0, Space::CONTROL_H_COMPACT]).clicked();
                    muted(ui, self.saved.as_deref().unwrap_or("Names left out"));
                });
            }
        });
        if save {
            self.save(ui);
        }
    }

    fn save(&mut self, ui: &Ui) {
        let Some(text) = self.sense.export(&self.bot, Instant::now()) else { return };
        match &self.save_dialog {
            Some(pick) => {
                if let Some(path) = pick() {
                    self.saved = Some(match std::fs::write(&path, text) {
                        Ok(()) => "Saved. Names left out.".into(),
                        Err(e) => format!("Not saved: {e}"),
                    });
                }
            }
            None => {
                ui.ctx().copy_text(text);
                self.saved = Some("Copied. Names left out.".into());
            }
        }
    }
}

fn muted(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(Palette::TEXT_MUTED));
}

/// "12 s", "4 min 12 s", "1 h 02 min".
fn spoken(time: Duration) -> String {
    let s = time.as_secs();
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s / 60 % 60),
    }
}

/// A timeline time: "26:02", "1:05:00".
fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// 18420 as "18,420".
fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The state word and its color.
fn state_of(run: &RunView) -> (&'static str, egui::Color32) {
    if run.old_for.is_some() && run.running {
        return ("Logged out", Palette::WARNING);
    }
    match run.ended.as_ref().map(|(outcome, _)| outcome.as_str()) {
        None => ("Running", Palette::SUCCESS),
        Some("finished") => ("Finished", Palette::SUCCESS),
        Some("stopped_by_owner" | "stopped_by_rule") => ("Stopped", Palette::TEXT_MUTED),
        Some(_) => ("Failed", Palette::DANGER),
    }
}

fn run_card(ui: &mut Ui, run: &RunView) {
    let (state, color) = state_of(run);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&run.name).strong());
        ui.label(RichText::new(state).small().strong().color(color));
        let time = spoken(run.elapsed);
        muted(ui, &if run.running { time } else { format!("ran {time}") });
    });
    if let Some((_, reason)) = &run.ended {
        ui.label(RichText::new(reason).small());
    }
    if let Some(age) = run.old_for {
        ui.label(RichText::new(format!("Old values, from {} ago.", spoken(age))).small().color(Palette::WARNING));
    }
    ui.add_space(Space::XS);
    let old = run.old_for.is_some();
    let wanted = match run.wanted.as_slice() {
        [] => ("Drops", run.drops),
        [w] => ("Wanted drops", Tally { total: Some(w.have), per_hour: w.per_hour }),
        _ => ("Drops", run.drops),
    };
    let stats = [("Gold", run.gold), ("Experience", run.xp), ("Class points", run.class_points), ("Kills", run.kills), wanted];
    let columns = if ui.available_width() >= 440.0 { 5 } else { 2 };
    for row in stats.chunks(columns) {
        ui.columns(columns, |cells| {
            for (cell, (name, tally)) in cells.iter_mut().zip(row) {
                muted(cell, name);
                let total = match (*name, run.wanted.first().and_then(|w| w.need), tally.total) {
                    ("Wanted drops", Some(need), Some(have)) => format!("{have} of {need}"),
                    ("Gold" | "Experience" | "Class points", _, Some(n)) => format!("+{}", grouped(n)),
                    (_, _, Some(n)) => grouped(n),
                    (_, _, None) => "unknown".into(),
                };
                let color = if old { Palette::TEXT_MUTED } else { Palette::TEXT_TITLE };
                cell.label(RichText::new(total).size(Type::HEADING).strong().color(color));
                muted(cell, &tally.per_hour.map_or_else(|| "rate unknown".into(), |r| format!("{} / h", grouped(r))));
            }
        });
        ui.add_space(Space::XS);
    }
    if run.wanted.len() > 1 {
        for w in &run.wanted {
            let need = w.need.map_or_else(String::new, |n| format!(" of {n}"));
            ui.label(RichText::new(format!("{}: {}{need}", w.name, w.have)).small());
        }
    }
    if run.running {
        let time = |t: Option<Duration>| t.map_or_else(|| "unknown".into(), |t| format!("about {}", spoken(t)));
        if run.wanted.iter().any(|w| w.need.is_some()) {
            ui.label(RichText::new(format!("Time to the goal: {}", time(run.to_goal))).small());
        }
        ui.label(RichText::new(format!("Time to the next level: {}", time(run.to_level))).small());
    }
}

fn quest_needs(ui: &mut Ui, quest: &QuestNeeds) {
    ui.label(RichText::new(&quest.name).strong());
    if quest.needs.is_empty() {
        muted(ui, "What it needs: unknown");
    }
    for need in &quest.needs {
        ui.label(RichText::new(format!("{}  {} / {}", need.item, need.have, need.need)).small());
        if need.have < need.need {
            match &need.source {
                Some((map, monster)) => muted(ui, &format!("{monster}, in {map}")),
                None => muted(ui, "Where to get it: unknown"),
            }
        }
    }
}

fn timeline_rows(ui: &mut Ui, lines: &[&Entry]) {
    let height = ui.text_style_height(&egui::TextStyle::Small);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = crate::theme::Line::HAIRLINE;
        ui.spacing_mut().interact_size.y = height;
        ScrollArea::vertical()
            .id_salt("beast_sense_timeline")
            .max_height(260.0)
            .auto_shrink([false, true])
            .show_rows(ui, height, lines.len(), |ui, rows| {
                for entry in &lines[rows] {
                    ui.horizontal(|ui| {
                        muted(ui, &clock(entry.at_s));
                        let text = if entry.count > 1 {
                            format!("{} ×{}", entry.text, entry.count)
                        } else {
                            entry.text.clone()
                        };
                        ui.add(egui::Label::new(RichText::new(text).small()).truncate());
                    });
                }
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use grimlite_bot::control::events::EventKind;
    use serde_json::json;

    #[test]
    fn a_closed_page_does_no_work_and_an_open_one_lists_newest_first() {
        let bot = Bot::new();
        let mut window = SenseWindow::new(bot.clone());
        let ctx = Context::default();
        let frame = |window: &mut SenseWindow| {
            ctx.run_ui(egui::RawInput::default(), |ui| window.show(ui.ctx())).textures_delta.clear();
        };
        bot.events.publish(EventKind::BotStarted, || json!({"run_id": "r", "name": "FrogFarm.gbot"}));
        bot.events.publish(EventKind::MonsterKilled, || json!({"name": "Frogzard"}));
        frame(&mut window);
        assert!(window.page.is_none() && !window.loading, "closed: nothing was read");
        std::thread::sleep(Duration::from_millis(1100));
        bot.events.publish(EventKind::PlayerDied, || json!({}));
        window.open = true;
        frame(&mut window);
        let page = window.page.as_ref().unwrap();
        assert_eq!(page.timeline[0].text, "Died");
        assert!(page.timeline.windows(2).all(|w| w[0].at_s >= w[1].at_s), "{:?}", page.timeline);
        bot.events.publish(
            EventKind::BotStopped,
            || json!({"run_id": "r", "reason": "Stop was pressed.", "outcome": "stopped_by_owner"}),
        );
        frame(&mut window);
        let run = window.page.as_ref().unwrap().run.as_ref().unwrap();
        assert_eq!(state_of(run).0, "Stopped");
        assert_eq!(run.ended.as_ref().unwrap().1, "Stop was pressed.");
    }

    /// The page part way through a run, with made-up numbers.
    #[test]
    fn snapshots_a_run_in_progress() {
        use crate::shell::snapshots::{Fixture, MINIMUM, NORMAL, Shot, lock, reset_layout};
        use grimlite_bot::engine::sense::{Need, Wanted};
        let pictures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/screenshots/design");
        if std::env::var_os("UPDATE_SNAPSHOTS").is_none()
            && crate::shell::snapshots::left_out("snapshots_a_run_in_progress", &pictures, "docs/screenshots/design folder")
        {
            return;
        }
        let _g = lock();
        let tally = |total, per_hour| Tally { total: Some(total), per_hour: Some(per_hour) };
        let line = |at_s, kind, text: &str, count| Entry { at_s, kind, text: text.into(), count };
        let mut failures = Vec::new();
        for (size, tag) in [(NORMAL, "normal"), (MINIMUM, "min")] {
            reset_layout();
            let mut f = Fixture::new(true);
            let window = &mut f.ui.tools.sense;
            window.open = true;
            window.frozen = true;
            window.loading = true;
            window.page = Some(Page {
                key: (0, 0),
                run: Some(RunView {
                    name: "FrogFarm.gbot".into(),
                    running: true,
                    ended: None,
                    elapsed: Duration::from_secs(1572),
                    gold: tally(18_420, 42_183),
                    xp: tally(96_300, 220_534),
                    class_points: Tally { total: None, per_hour: None },
                    kills: tally(214, 490),
                    drops: tally(61, 140),
                    wanted: vec![Wanted { name: "Frog Leg".into(), have: 31, need: Some(50), per_hour: Some(71) }],
                    to_goal: Some(Duration::from_secs(963)),
                    to_level: None,
                    old_for: None,
                }),
                quests: vec![QuestNeeds {
                    name: "Frogs in the Well".into(),
                    needs: vec![
                        Need { item: "Frog Leg".into(), have: 31, need: 50, source: Some(("greenguard".into(), "Frogzard".into())) },
                        Need { item: "Well Water".into(), have: 0, need: 1, source: None },
                    ],
                }],
                timeline: vec![
                    line(1569, Kind::Kill, "Killed Frogzard", 12),
                    line(1540, Kind::Drop, "Drop: Frog Leg", 3),
                    line(1302, Kind::Death, "Died", 1),
                    line(1290, Kind::Run, "Recovered", 1),
                    line(905, Kind::Shop, "Sold Rusty Claymore", 1),
                    line(610, Kind::Quest, "Turned in Frogs in the Well", 2),
                    line(0, Kind::Run, "Run started", 1),
                ],
                lines_dropped: 0,
                logged_in: true,
            });
            let mut shot = Shot::new(f, size);
            failures.extend(shot.snap(&format!("tools/beast-sense-running-{tag}")));
        }
        reset_layout();
        assert!(failures.is_empty(), "snapshots changed:\n{}", failures.join("\n"));
    }

    #[test]
    fn numbers_and_times_read_in_words() {
        assert_eq!((grouped(5), grouped(18420), grouped(-1_000_000)), ("5".into(), "18,420".into(), "-1,000,000".into()));
        assert_eq!((clock(62), clock(3900)), ("01:02".into(), "1:05:00".into()));
        assert_eq!(spoken(Duration::from_secs(1572)), "26 min 12 s");
    }
}
