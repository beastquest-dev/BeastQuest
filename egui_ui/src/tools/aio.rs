//! The AIO Beast window: goals, how far they are, the plan, and the run that plays it.

mod look;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Align, Context, CornerRadius, Layout, Rect, Response, RichText, Shape, Stroke, StrokeKind,
    TextStyle, TextWrapMode, Ui, Vec2, WidgetInfo, WidgetText, WidgetType, pos2, vec2,
};
use grimlite_bot::Bot;
use grimlite_bot::aio::goals::{BigChoice, GoalKind, Goals, Options, changes_by_command};
use grimlite_bot::aio::run::{AioSnapshot, AioState, OwnerCaller, PauseCause, StepNow, Unit};

use self::look::{Answer, Ask, Choices, Folders, Group, Looker, Opened, Progress, View, commas, percent};
use crate::shell::icons::{self, Icon};
use crate::theme::{self, Line, Palette, Space, Type};

const WINDOW_ID: &str = "beastquest_aio";
/// Under this width the columns stack and a goal's buttons go on their own line.
const NARROW: f32 = 640.0;
const RETRY: Duration = Duration::from_secs(2);
const MAX_AC_LIMIT: i64 = 1_000_000;
const PLAYS: &str = "It plays levels, gold, reputations, classes and stories. It buys gear enhancements and class steps with gold, and spends ACs only on what you tick, up to your limit. It never sells, trades or deletes.";
const NOT_KNOWN: &str = "not known yet";
const NO_ORDER: &str = "Fastest order needs measured times, and none of these goals has one yet. Gold and reputation goals are timed as they are played.";
const NO_STRONGEST: &str = "Strongest is off: there is no data yet on which classes are strongest.";

#[derive(Clone, Debug)]
enum Change {
    Add(GoalKind),
    Remove(usize),
    Move { from: usize, to: usize },
    Pause(usize, bool),
    FastestOrder,
    Classes { old: GoalKind, names: Vec<String> },
    Options(Options),
}

#[derive(Clone, Debug)]
enum Action {
    Change(Change),
    /// A move made with a button, which keeps the keyboard on that button.
    MoveKeeping { from: usize, to: usize, up: bool, focused: bool },
    Pick(usize),
    ClosePicker,
    Scan,
    StartOrStop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AddKind {
    #[default]
    Whole,
    Class,
    Reputation,
    Story,
    Level,
    Gold,
}

impl AddKind {
    const ALL: [Self; 6] =
        [Self::Whole, Self::Class, Self::Reputation, Self::Story, Self::Level, Self::Gold];

    const fn label(self) -> &'static str {
        match self {
            Self::Whole => "Whole goal",
            Self::Class => "One class",
            Self::Reputation => "One reputation",
            Self::Story => "One story",
            Self::Level => "A level",
            Self::Gold => "Gold amount",
        }
    }
}

const WHOLE: [&str; 5] = ["Max gold", "All reputations", "All classes", "Level 100", "All stories"];

/// The goal being put together in the add row.
#[derive(Clone, Debug)]
struct Adding {
    kind: AddKind,
    whole: usize,
    class: Option<String>,
    reputation: Option<i32>,
    story: Option<i32>,
    level: u32,
    gold: i64,
    find: String,
}

impl Default for Adding {
    fn default() -> Self {
        Self {
            kind: AddKind::Whole,
            whole: 0,
            class: None,
            reputation: None,
            story: None,
            level: 100,
            gold: 1_000_000,
            find: String::new(),
        }
    }
}

impl Adding {
    /// The goal, or what is still missing.
    fn goal(&self, choices: &Choices) -> Result<GoalKind, &'static str> {
        Ok(match self.kind {
            AddKind::Whole => match self.whole {
                0 => GoalKind::MaxGold,
                1 => GoalKind::AllReputations,
                2 if choices.classes.is_empty() => return Err("The class list is not loaded yet"),
                2 => GoalKind::Classes {
                    names: choices.classes.iter().map(|c| c.name.clone()).collect(),
                },
                3 => GoalKind::Level { level: 100 },
                _ => GoalKind::AllStories,
            },
            AddKind::Class => {
                GoalKind::Class { name: self.class.clone().ok_or("Pick a class first")? }
            }
            AddKind::Reputation => {
                GoalKind::Reputation { id: self.reputation.ok_or("Pick a reputation first")? }
            }
            AddKind::Story => GoalKind::Story { slot: self.story.ok_or("Pick a story first")? },
            AddKind::Level => GoalKind::Level { level: self.level },
            AddKind::Gold => GoalKind::Gold { amount: self.gold },
        })
    }
}

/// The class list being ticked for one goal.
#[derive(Clone, Debug)]
struct Picker {
    goal: GoalKind,
    names: BTreeSet<String>,
    find: String,
}

pub struct AioWindow {
    pub open: bool,
    bot: Arc<Bot>,
    folders: Folders,
    looker: Option<Looker>,
    login: Option<String>,
    was_open: bool,
    /// Counts the changes, so that an answer to an older list is not shown.
    seq: u64,
    book: Option<Opened>,
    view: Option<View>,
    choices: Arc<Choices>,
    looking: bool,
    retry_at: Option<Instant>,
    problem: Option<String>,
    not_saved: Option<String>,
    run: AioSnapshot,
    /// The changes made by command that the goals here already have.
    by_command: u64,
    /// The newest change that is not in the file yet. Start waits for it.
    saving: Option<u64>,
    /// The goals are being read from the file again, so a change now could undo a newer one.
    opening: bool,
    /// Scan again was pressed after a change was not saved: the goals read from the file then
    /// replace it, and the warning goes.
    reread: bool,
    /// The run moved while a scan was out, so the character is read again once it is back.
    relook: bool,
    adding: Adding,
    picker: Option<Picker>,
    /// The goal whose up (true) or down button gets the keyboard back after a move.
    refocus: Option<(GoalKind, bool)>,
}

impl AioWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self::with_folders(bot, Folders::standard())
    }

    fn with_folders(bot: Arc<Bot>, folders: Folders) -> Self {
        Self {
            open: false,
            bot,
            folders,
            looker: None,
            login: None,
            was_open: false,
            seq: 0,
            book: None,
            view: None,
            choices: Arc::default(),
            looking: false,
            retry_at: None,
            problem: None,
            not_saved: None,
            run: AioSnapshot::default(),
            by_command: changes_by_command(),
            saving: None,
            opening: false,
            reread: false,
            relook: false,
            adding: Adding::default(),
            picker: None,
            refocus: None,
        }
    }

    fn start_or_stop(&mut self, ctx: &Context) {
        if self.running() {
            self.bot.aio.stop(&self.bot);
        } else if self.can_start() {
            self.problem = self.bot.aio.start(&self.bot, Box::new(OwnerCaller)).err();
        }
        self.follow(ctx, self.bot.aio.snapshot());
    }

    const fn running(&self) -> bool {
        self.run.active
    }

    /// The run reads the goals from the file, so every change has to be in it first.
    fn can_start(&self) -> bool {
        self.saving.is_none()
            && self.not_saved.is_none()
            && !self.looking
            && self.goals().iter().any(|g| !g.paused)
    }

    /// Takes in what the run does now, and reads the character again when that moved a goal.
    fn follow(&mut self, ctx: &Context, now: AioSnapshot) {
        if now.active {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if now.seq == self.run.seq {
            return;
        }
        let moved = moment(&now) != moment(&self.run);
        self.run = now;
        if moved && self.looking {
            // The scan out now may be from before the move.
            self.relook = true;
        } else if moved {
            self.look(ctx, false);
        }
    }

    /// A change is made to the goals the file has, so not while they are being read again or
    /// after a command changed them.
    fn can_edit(&self) -> bool {
        !self.running()
            && !self.opening
            && changes_by_command() == self.by_command
            && self.book.as_ref().is_some_and(|b| !b.read_only)
    }

    fn send(&mut self, ctx: &Context, ask: Ask) {
        if self.looker.is_none() {
            match Looker::start(self.bot.clone(), self.folders.clone(), ctx.clone()) {
                Ok(looker) => self.looker = Some(looker),
                Err(why) => {
                    self.problem = Some(why);
                    return;
                }
            }
        }
        if self.looker.as_ref().is_some_and(|l| !l.ask(ask)) {
            self.lost();
        }
    }

    fn lost(&mut self) {
        self.looker = None;
        self.looking = false;
        self.opening = false;
        self.relook = false;
        self.saving = None;
        self.problem = Some("The scan stopped working. Press Scan again.".into());
    }

    fn look(&mut self, ctx: &Context, bank: bool) {
        let Some(login) = self.login.clone() else { return };
        self.looking = true;
        self.retry_at = None;
        let by_command = changes_by_command();
        let open = self.book.is_none() || by_command != self.by_command || self.reread;
        self.by_command = by_command;
        self.opening |= open;
        self.send(ctx, Ask::Look { login, seq: self.seq, bank, open });
    }

    fn poll(&mut self, ctx: &Context) {
        let login = look::login_now(&self.bot);
        if login != self.login {
            self.login = login;
            self.book = None;
            self.view = None;
            self.choices = Arc::default();
            self.picker = None;
            self.refocus = None;
            self.problem = None;
            self.not_saved = None;
            self.looking = false;
            self.opening = false;
            self.reread = false;
            self.relook = false;
            self.saving = None;
            self.adding = Adding::default();
            if !self.run.active {
                // How the last character's run ended says nothing about this one.
                self.run = AioSnapshot { seq: self.run.seq, ..AioSnapshot::default() };
            }
            self.look(ctx, false);
        } else if !self.was_open || (!self.looking && changes_by_command() != self.by_command) {
            self.look(ctx, false);
        }
        self.was_open = true;
        while let Some(next) = self.looker.as_ref().map(Looker::next) {
            match next {
                Ok(Some(answer)) => self.take(answer),
                Ok(None) => break,
                Err(()) => self.lost(),
            }
        }
        if self.relook && !self.looking {
            self.relook = false;
            self.look(ctx, false);
        }
        self.follow(ctx, self.bot.aio.snapshot());
        if let Some(at) = self.retry_at {
            let now = Instant::now();
            if now >= at {
                self.look(ctx, false);
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
    }

    fn take(&mut self, answer: Answer) {
        if self.login.as_deref() != Some(answer.login.as_str()) {
            return;
        }
        if answer.looked {
            self.looking = false;
            self.opening &= answer.opened.is_none();
        } else {
            self.not_saved = answer.not_saved;
            self.saving = self.saving.filter(|seq| *seq > answer.seq);
        }
        // Goals read before the player's newest change are older than the ones shown.
        if let Some(opened) = answer.opened
            && (self.book.is_none() || answer.seq == self.seq)
        {
            self.book = Some(opened);
            if answer.looked && self.reread {
                // The goals shown are the saved ones again.
                self.reread = false;
                self.not_saved = None;
            }
        }
        match answer.view {
            Some((view, choices)) => {
                self.choices = choices;
                if answer.seq == self.seq {
                    self.view = Some(view);
                }
            }
            None if answer.looked => {
                self.view = None;
                self.retry_at = Some(Instant::now() + RETRY);
            }
            None => {}
        }
    }

    /// Every change to the goals goes through here, so none gets in while they are locked.
    fn change(&mut self, ctx: &Context, change: Change) {
        if !self.can_edit() {
            return;
        }
        let (Some(login), Some(book)) = (self.login.clone(), self.book.as_mut()) else { return };
        let mut goals = book.goals.clone();
        if let Err(why) = apply(&mut goals, change, self.view.as_ref()) {
            self.problem = Some(why);
            return;
        }
        self.problem = None;
        if goals == book.goals {
            return;
        }
        book.goals = goals.clone();
        self.seq += 1;
        self.saving = Some(self.seq);
        let by_command = self.by_command;
        self.send(ctx, Ask::Edit { login, seq: self.seq, goals, by_command });
    }

    fn act(&mut self, ctx: &Context, action: Action) {
        match action {
            Action::Change(change) => {
                if matches!(change, Change::Classes { .. }) {
                    self.picker = None;
                }
                self.change(ctx, change);
            }
            Action::MoveKeeping { from, to, up, focused } => {
                let kind = self.goals().get(from).map(|g| g.kind.clone());
                self.refocus = kind.filter(|_| focused).map(|k| (k, up));
                self.change(ctx, Change::Move { from, to });
            }
            Action::Pick(at) => {
                let goal = self.goals().get(at).map(|g| g.kind.clone());
                if let Some(goal) = goal
                    && let GoalKind::Classes { names } = &goal
                {
                    let names = names.iter().cloned().collect();
                    self.picker = Some(Picker { goal, names, find: String::new() });
                }
            }
            Action::ClosePicker => self.picker = None,
            Action::Scan => {
                self.problem = None;
                self.reread |= self.not_saved.is_some();
                self.look(ctx, true);
            }
            Action::StartOrStop => self.start_or_stop(ctx),
        }
    }

    /// Fastest order needs a measured time for at least one goal.
    fn can_order(&self) -> bool {
        self.view.as_ref().is_some_and(|v| {
            self.goals().iter().enumerate().any(|(i, g)| {
                v.of(i, &g.kind).is_some_and(|p| p.minutes.is_some() || p.saves.is_some())
            })
        })
    }

    fn goals(&self) -> &[grimlite_bot::aio::goals::Goal] {
        self.book.as_ref().map_or(&[], |b| b.goals.list())
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            self.was_open = false;
            return;
        }
        self.poll(ctx);
        let mut open = self.open;
        let mut actions = Vec::new();
        crate::show_detached_window_sized(
            ctx,
            WINDOW_ID,
            "AIO Beast",
            [860.0, 760.0],
            Some([360.0, 360.0]),
            &mut open,
            |ui| self.body(ui, &mut actions),
        );
        self.open = open;
        for action in actions {
            self.act(ctx, action);
        }
    }

    fn body(&mut self, ui: &mut Ui, out: &mut Vec<Action>) {
        theme::comfortable(ui);
        if self.login.is_none() {
            theme::empty_state(ui, "Log in to set your goals and see the plan.");
            return;
        }
        // Start and Stop stay in sight however long the goals are.
        egui::Panel::bottom("aio_foot").frame(egui::Frame::NONE).show_separator_line(false).show(ui, |ui| {
            ui.add_space(Space::SM);
            self.foot(ui, out);
        });
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let narrow = ui.available_width() < NARROW;
            self.progress_card(ui, narrow);
            ui.add_space(Space::SM);
            self.goals_card(ui, narrow, out);
            ui.add_space(Space::SM);
            if narrow {
                self.options_card(ui, out);
                ui.add_space(Space::SM);
                self.skipped_card(ui);
            } else {
                ui.columns(2, |cols| {
                    self.options_card(&mut cols[0], out);
                    self.skipped_card(&mut cols[1]);
                });
            }
        });
    }

    /// The title of the progress card, and the word for the run beside it. Until the character is
    /// read there is no progress to show, so a run that is on or has ended is the title itself.
    fn headline(&self, bar: &Bar) -> (String, Option<&'static str>) {
        let state = state_word(&self.run);
        if self.view.is_some() {
            (bar.headline(), Some(state))
        } else if self.run.active || self.run.state != AioState::Idle {
            (state.into(), None)
        } else if self.looking {
            ("Reading your character".into(), None)
        } else {
            ("Your character is still loading".into(), None)
        }
    }

    fn progress_card(&self, ui: &mut Ui, narrow: bool) {
        let bar = Bar::new(self.goals(), self.view.as_ref(), &self.choices);
        theme::card(ui, "", |ui| {
            let (head, state) = self.headline(&bar);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(head).size(Type::TITLE).strong().color(Palette::TEXT_TITLE));
                if let Some(state) = state {
                    muted(ui, state);
                }
            });
            // During a run only its own measured time counts.
            if let Some(view) = &self.view
                && !self.running()
                && !bar.parts.is_empty()
                && !bar.all_done()
            {
                muted(ui, &time_left(view));
            }
            if !bar.parts.is_empty() {
                bar.draw(ui, !narrow);
            }
            for (label, text) in run_lines(&self.run) {
                line(ui, label, &text);
            }
            if !self.running()
                && let Some((title, why)) = self.view.as_ref().and_then(|v| v.first.as_ref())
            {
                line(ui, "First up", title);
                line(ui, "Why", why);
            }
            for note in [&self.problem, &self.not_saved].into_iter().flatten() {
                warn(ui, note);
            }
        });
    }

    fn goals_card(&mut self, ui: &mut Ui, narrow: bool, out: &mut Vec<Action>) {
        let can_edit = self.can_edit();
        theme::card(ui, "Goals", |ui| {
            let timed = self.can_order();
            ui.horizontal_wrapped(|ui| {
                muted(ui, if self.running() { "Stop to change your goals" } else { "Top goes first" });
                let size = [0.0, theme::control_height(ui)];
                if theme::secondary_button_enabled(ui, can_edit && timed, "Fastest order", size)
                    .on_hover_text("Puts the goals with the least measured time left first")
                    .on_disabled_hover_text(NO_ORDER)
                    .clicked()
                {
                    out.push(Action::Change(Change::FastestOrder));
                }
            });
            if !timed && self.view.is_some() && self.goals().len() > 1 {
                muted(ui, NO_ORDER);
            }
            if let Some(note) = self.book.as_ref().and_then(|b| b.note.as_ref()) {
                warn(ui, note);
            }
            self.goal_list(ui, narrow, can_edit, out);
            if self.running() {
                return;
            }
            ui.add_space(Space::SM);
            if self.picker.is_some() {
                self.class_picker(ui, can_edit, out);
            } else {
                self.add_row(ui, can_edit, out);
            }
        });
    }

    fn goal_list(&mut self, ui: &mut Ui, narrow: bool, can_edit: bool, out: &mut Vec<Action>) {
        let refocus = self.refocus.take();
        let goals = self.goals();
        let count = goals.len();
        let rows: Vec<Row> = goals
            .iter()
            .enumerate()
            .map(|(at, goal)| Row {
                at,
                last: at + 1 == count,
                name: self.choices.goal_name(&goal.kind),
                paused: goal.paused,
                classes: matches!(goal.kind, GoalKind::Classes { .. }),
                progress: self.view.as_ref().and_then(|v| v.of(at, &goal.kind)),
                refocus: refocus.as_ref().filter(|(k, _)| *k == goal.kind).map(|(_, up)| *up),
            })
            .collect();
        let indices: Vec<usize> = (0..count).collect();
        // Narrow rows put the buttons under the text, and a class row wraps once more.
        let row_height = |row: &Row| match (narrow, row.classes) {
            (false, _) => 44.0,
            (true, false) => 74.0,
            (true, true) => 104.0,
        };
        let height = rows.iter().take(7).map(row_height).sum::<f32>().max(44.0) + 14.0;
        let empty = if self.book.is_some() { "Add a goal to start" } else { "Opening your goals" };
        let moved = theme::reorderable_list_box(
            ui,
            "aio_goals",
            Some(height),
            count,
            &indices,
            can_edit,
            Some(if self.running() { "Stop to change your goals" } else { "These goals can't be changed" }),
            empty,
            |_| false,
            |at| rows.get(at).map(|r| r.name.clone()),
            |ui, at| {
                if let Some(row) = rows.get(at) {
                    row.show(ui, narrow, can_edit, out);
                }
            },
        );
        if let Some(moved) = moved {
            out.push(Action::Change(Change::Move { from: moved.from, to: moved.to }));
        }
    }

    fn add_row(&mut self, ui: &mut Ui, can_edit: bool, out: &mut Vec<Action>) {
        let choices = self.choices.clone();
        let adding = &mut self.adding;
        ui.add_enabled_ui(can_edit, |ui| {
            ui.horizontal_wrapped(|ui| {
                theme::dropdown(ui, "aio_add_kind", adding.kind.label(), 130.0, |ui| {
                    for kind in AddKind::ALL {
                        if ui.selectable_value(&mut adding.kind, kind, kind.label()).clicked() {
                            adding.find.clear();
                        }
                    }
                });
                match adding.kind {
                    AddKind::Whole => {
                        theme::dropdown(ui, "aio_add_whole", WHOLE[adding.whole], 150.0, |ui| {
                            for (at, name) in WHOLE.iter().enumerate() {
                                ui.selectable_value(&mut adding.whole, at, *name);
                            }
                        });
                    }
                    AddKind::Class => {
                        let list = choices.classes.iter().map(|c| (c.name.clone(), c.name.clone()));
                        pick_one(ui, "class", list, &mut adding.class, &mut adding.find);
                    }
                    AddKind::Reputation => {
                        let list = choices.reputations.iter().cloned();
                        pick_one(ui, "reputation", list, &mut adding.reputation, &mut adding.find);
                    }
                    AddKind::Story => {
                        let list = choices.stories.iter().cloned();
                        pick_one(ui, "story", list, &mut adding.story, &mut adding.find);
                    }
                    AddKind::Level => {
                        theme::num_input(ui, &mut adding.level, 1..=100, 80.0);
                    }
                    AddKind::Gold => {
                        let cap = if choices.gold_cap > 0 { choices.gold_cap } else { 100_000_000 };
                        theme::num_input(ui, &mut adding.gold, 1..=cap, 130.0);
                    }
                }
                let goal = adding.goal(&choices);
                let size = [0.0, theme::control_height(ui)];
                let add = theme::secondary_button_enabled(ui, goal.is_ok(), "Add goal", size);
                match goal {
                    Ok(goal) if add.clicked() => out.push(Action::Change(Change::Add(goal))),
                    Err(why) => {
                        add.on_disabled_hover_text(why);
                    }
                    Ok(_) => {}
                }
            });
        });
    }

    fn class_picker(&mut self, ui: &mut Ui, can_edit: bool, out: &mut Vec<Action>) {
        let choices = self.choices.clone();
        let Some(picker) = self.picker.as_mut() else { return };
        ui.label(RichText::new("Choose classes").strong().color(Palette::TEXT_TITLE));
        ui.horizontal_wrapped(|ui| {
            theme::text_input(ui, &mut picker.find, "Find a class", 150.0);
            muted(ui, &format!("{} picked", picker.names.len()));
            let size = [0.0, theme::control_height(ui)];
            let every = !choices.classes.is_empty()
                && choices.classes.iter().all(|c| picker.names.contains(&c.name));
            if theme::secondary_button_enabled(ui, can_edit && !every, "All", size).clicked() {
                picker.names.extend(choices.classes.iter().map(|c| c.name.clone()));
            }
            if theme::secondary_button_enabled(ui, can_edit && !picker.names.is_empty(), "None", size)
                .clicked()
            {
                picker.names.clear();
            }
            theme::secondary_button_enabled(ui, false, "Strongest", size)
                .on_disabled_hover_text(NO_STRONGEST);
            if theme::secondary_button_enabled(ui, can_edit && !picker.names.is_empty(), "Done", size)
                .on_disabled_hover_text("Pick at least one class")
                .clicked()
            {
                out.push(Action::Change(Change::Classes {
                    old: picker.goal.clone(),
                    names: picker.names.iter().cloned().collect(),
                }));
            }
            if theme::secondary_btn(ui, "Cancel").clicked() {
                out.push(Action::ClosePicker);
            }
        });
        muted(ui, NO_STRONGEST);
        let find = picker.find.trim().to_lowercase();
        theme::list_box(ui, Some(240.0), |ui| {
            egui::ScrollArea::vertical().id_salt("aio_classes").auto_shrink([false, false]).show(
                ui,
                |ui| {
                    let mut any = false;
                    for class in &choices.classes {
                        if !class.name.to_lowercase().contains(&find) {
                            continue;
                        }
                        any = true;
                        let mut on = picker.names.contains(&class.name);
                        let mut text = class.name.clone();
                        for (yes, tag) in [
                            (class.owned == Some(true), "owned"),
                            (class.member, "members only"),
                            (class.ac, "AC item"),
                        ] {
                            if yes {
                                text = format!("{text}, {tag}");
                            }
                        }
                        ui.add_enabled_ui(can_edit, |ui| {
                            if theme::checkbox(ui, &mut on, &text).changed() {
                                if on {
                                    picker.names.insert(class.name.clone());
                                } else {
                                    picker.names.remove(&class.name);
                                }
                            }
                        });
                    }
                    if !any {
                        muted(ui, if choices.classes.is_empty() {
                            "The class list is not loaded"
                        } else {
                            "No class has that name"
                        });
                    }
                },
            );
        });
    }

    fn options_card(&self, ui: &mut Ui, out: &mut Vec<Action>) {
        let can_edit = self.can_edit();
        let before = self.book.as_ref().map(|b| b.goals.options.clone()).unwrap_or_default();
        let mut now = before.clone();
        theme::card(ui, "Options", |ui| {
            ui.add_enabled_ui(can_edit, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label("AC limit");
                    theme::num_input(ui, &mut now.ac_limit, 0..=MAX_AC_LIMIT, 90.0)
                        .labelled_by(label.id);
                    muted(ui, "0 spends none");
                });
                for purchase in &self.choices.purchases {
                    let mut approved = now.approved_purchases.contains(purchase);
                    if theme::checkbox(ui, &mut approved, purchase).changed() {
                        if approved {
                            now.approved_purchases.insert(purchase.clone());
                        } else {
                            now.approved_purchases.remove(purchase);
                        }
                    }
                }
                theme::checkbox(ui, &mut now.bank_moves, "Allow class steps to move items to and from the bank");
                theme::checkbox(ui, &mut now.rank_classes, "Rank classes to 10");
                let mut boosts = now.use_boosts == Some(true);
                if theme::checkbox(ui, &mut boosts, "Use my boosts").changed() {
                    now.use_boosts = Some(boosts);
                }
                let mut legion = now.choices.contains(&BigChoice::JoinLegion);
                if theme::checkbox(ui, &mut legion, "Join the Legion").changed() {
                    if legion {
                        now.choices.insert(BigChoice::JoinLegion);
                    } else {
                        now.choices.remove(&BigChoice::JoinLegion);
                    }
                }
                muted(ui, "Joining the Legion costs 1,200 ACs and can't be undone.");
            });
        });
        if now != before {
            out.push(Action::Change(Change::Options(now)));
        }
    }

    fn skipped_card(&self, ui: &mut Ui) {
        theme::card(ui, "Skipped for now", |ui| {
            if !self.run.skipped.is_empty() {
                ui.label(RichText::new("In this run").strong().color(Palette::TEXT_TITLE));
                for group in &skipped_by_run(&self.run) {
                    group_list(ui, "run", group);
                }
                if self.run.skipped_more > 0 {
                    muted(ui, &format!("{} more not shown", self.run.skipped_more));
                }
                ui.add_space(Space::XS);
            }
            let Some(view) = &self.view else {
                muted(ui, "Nothing scanned yet");
                return;
            };
            if view.skipped.is_empty() && self.run.skipped.is_empty() {
                muted(ui, "Nothing is skipped");
            }
            for group in &view.skipped {
                group_list(ui, "skipped", group);
            }
            if !view.unsure.is_empty() {
                ui.add_space(Space::XS);
                ui.label(RichText::new("Can't tell yet").strong().color(Palette::TEXT_TITLE));
                for group in &view.unsure {
                    group_list(ui, "unsure", group);
                }
            }
            if view.more_groups > 0 {
                muted(ui, &format!("{} more reasons not shown", view.more_groups));
            }
            for note in &view.notes {
                muted(ui, note);
            }
        });
    }

    fn foot(&self, ui: &mut Ui, out: &mut Vec<Action>) {
        ui.horizontal_wrapped(|ui| {
            let size = [120.0, theme::control_height(ui)];
            let (ready, label) =
                if self.running() { (true, "Stop") } else { (self.can_start(), "Start") };
            if theme::primary_button_enabled(ui, ready, label, size).clicked() {
                out.push(Action::StartOrStop);
            }
            let scan = if self.looking { "Scanning" } else { "Scan again" };
            if theme::secondary_button_enabled(ui, !self.looking && !self.running(), scan, size)
                .on_hover_text("Reads your character again. The game opens your bank to read it.")
                .clicked()
            {
                out.push(Action::Scan);
            }
        });
        muted(ui, PLAYS);
    }
}

/// What has to change in a run before the goals are worth reading again.
fn moment(run: &AioSnapshot) -> (bool, Option<(&str, i64)>, usize) {
    let step = run.step.as_ref().map(|s| {
        // Gold moves with every kill, a level or a rank does not.
        (s.title.as_str(), if s.unit == Unit::Gold { 0 } else { s.now })
    });
    (run.active, step, run.done.len())
}

const fn state_word(run: &AioSnapshot) -> &'static str {
    match run.state {
        AioState::Idle | AioState::Stopped => "Stopped",
        AioState::Scanning | AioState::Running => "Running",
        AioState::Paused => match run.pause_cause {
            Some(PauseCause::ServerDown) => "Paused, the server is offline",
            Some(PauseCause::LoggedOut) => "Paused, logged out",
            Some(PauseCause::Player) | None => "Paused",
        },
        AioState::Finished => "Finished",
    }
}

/// How far the step is, in the numbers the game shows.
fn step_text(step: &StepNow) -> String {
    let mut text = match step.unit {
        Unit::Level => {
            let xp = step.xp_needed.map_or_else(String::new, |needed| {
                format!(", {} of {} XP", commas(step.xp_now), commas(needed))
            });
            format!("{} (level {} now{xp})", step.title, step.now)
        }
        Unit::Gold => {
            format!("{} ({} of {} gold)", step.title, commas(step.now), commas(step.target))
        }
        Unit::Reputation => {
            let points = match (step.points_now, step.points_needed) {
                (Some(now), Some(needed)) => format!(
                    "{} of {} points, {} to the next rank",
                    commas(now),
                    commas(needed),
                    commas(needed - now)
                ),
                _ => format!("points {NOT_KNOWN}"),
            };
            format!("{} (rank {} now, {points})", step.title, step.now)
        }
        Unit::Class if step.target == 10 => {
            let points = match (step.points_now, step.points_needed) {
                (Some(now), Some(needed)) => format!(" now, {} of {} points", commas(now), commas(needed)),
                _ => String::new(),
            };
            format!("{} (rank {}{points})", step.title, step.now)
        }
        Unit::Class => step.title.clone(),
        Unit::Story => format!("{} ({} of {} quests)", step.title, step.now, step.target),
    };
    if step.try_no > 1 {
        text.push_str(&format!(", try {}", step.try_no));
    }
    text
}

/// The lines about the run: what it does while it is on, and why it ended after that.
fn run_lines(run: &AioSnapshot) -> Vec<(&'static str, String)> {
    if !run.active {
        let ended = run.state != AioState::Idle && !run.why.is_empty();
        return ended.then(|| ("Last run", run.why.clone())).into_iter().collect();
    }
    let mut lines = Vec::new();
    let mut why = run.why.clone();
    if let Some(step) = &run.step {
        lines.push(("Now", step_text(step)));
        if !step.spot_measured {
            why.push_str(". This spot has not been measured yet");
        }
    }
    lines.push(("Why", why));
    if let Some(step) = &run.step {
        let (unit, until) = match step.unit {
            Unit::Level => ("XP", "to the next level"),
            Unit::Gold => ("gold", "to the goal"),
            Unit::Reputation => ("points", "to the goal"),
            Unit::Class => ("class points", "to the goal"),
            Unit::Story => ("quests", "to the goal"),
        };
        lines.push((
            "Rate",
            run.rate_per_min
                .map_or_else(|| NOT_KNOWN.into(), |n| format!("{} {unit} a minute", commas(n))),
        ));
        // Before a rate is measured, a time left comes from the rate expected.
        let expected = if run.rate_per_min.is_none() { ", expected" } else { "" };
        lines.push((
            "Time left",
            run.time_left_secs.map_or_else(
                || NOT_KNOWN.into(),
                |s| format!("about {} {until}{expected}", minutes_text(s.div_ceil(60))),
            ),
        ));
    }
    if !run.next.is_empty() {
        lines.push(("Next", run.next.join(", ")));
    }
    lines
}

fn minutes_text(m: u64) -> String {
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {} min", commas(i64::try_from(m / 60).unwrap_or(i64::MAX)), m % 60)
    }
}

/// The steps this run left out, by reason.
fn skipped_by_run(run: &AioSnapshot) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for skip in &run.skipped {
        let why = if skip.again {
            format!("{} (one more try later)", skip.reason)
        } else {
            skip.reason.clone()
        };
        match groups.iter_mut().find(|g| g.why == why) {
            Some(group) => group.names.push(skip.title.clone()),
            None => groups.push(Group { why, names: vec![skip.title.clone()], more: 0 }),
        }
    }
    groups
}

fn apply(goals: &mut Goals, change: Change, view: Option<&View>) -> Result<(), String> {
    match change {
        Change::Add(kind) => goals.add(kind)?,
        Change::Remove(at) => {
            goals.remove(at);
        }
        Change::Move { from, to } => {
            goals.move_to(from, to);
        }
        Change::Pause(at, paused) => {
            goals.pause(at, paused);
        }
        Change::Options(options) => goals.options = options,
        Change::FastestOrder => {
            let Some(view) = view else { return Ok(()) };
            // Time saved on the rest first where it is known, then the least time left. A goal
            // with neither keeps its place after the timed ones.
            let mut order: Vec<(GoalKind, Option<u32>, Option<u32>)> = goals
                .list()
                .iter()
                .enumerate()
                .map(|(i, g)| {
                    let p = view.of(i, &g.kind);
                    (g.kind.clone(), p.and_then(|p| p.saves), p.and_then(|p| p.minutes))
                })
                .collect();
            order.sort_by_key(|(_, saves, minutes)| {
                (std::cmp::Reverse(*saves), minutes.is_none(), *minutes)
            });
            for (to, (kind, ..)) in order.iter().enumerate() {
                if let Some(from) = goals.list().iter().position(|g| g.kind == *kind)
                    && from != to
                {
                    goals.move_to(from, to);
                }
            }
            goals.use_planned_order();
        }
        Change::Classes { old, names } => {
            let Some(at) = goals.list().iter().position(|g| g.kind == old) else {
                return Err("That goal is no longer in the list".into());
            };
            let new = GoalKind::Classes { names };
            if new == old {
                return Ok(());
            }
            let (paused, own) = (goals.list()[at].paused, goals.own_order());
            goals.remove(at);
            goals.add(new)?;
            let last = goals.list().len() - 1;
            goals.pause(last, paused);
            goals.move_to(last, at);
            if !own {
                goals.use_planned_order();
            }
        }
    }
    Ok(())
}

fn muted(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(Palette::TEXT_MUTED));
}

fn warn(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(Palette::WARNING));
}

fn line(ui: &mut Ui, label: &str, text: &str) {
    ui.scope(|ui| {
        // Text only, so the line is as tall as its text and not as a button.
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal_wrapped(|ui| {
            muted(ui, label);
            ui.label(text);
        });
    });
}

fn group_list(ui: &mut Ui, salt: &str, group: &Group) {
    // The header never wraps by itself, so its text is laid out here, on two lines at most.
    let space = ui.spacing().indent + ui.spacing().button_padding.x;
    let mut job = egui::text::LayoutJob::simple(
        format!("{}: {}", group.count(), group.why),
        egui::TextStyle::Button.resolve(ui.style()),
        egui::Color32::PLACEHOLDER,
        (ui.available_width() - space).max(0.0),
    );
    job.wrap.max_rows = 2;
    let head = ui.painter().layout_job(job);
    let cut = head.elided;
    egui::CollapsingHeader::new(head)
        .id_salt((salt, &group.why))
        .show(ui, |ui| {
            if cut {
                ui.label(&group.why);
            }
            for name in &group.names {
                ui.label(name);
            }
            if group.more > 0 {
                muted(ui, &format!("and {} more", group.more));
            }
        });
}

/// A search field and the list it narrows.
fn pick_one<T: Clone + PartialEq>(
    ui: &mut Ui,
    what: &str,
    list: impl Iterator<Item = (T, String)>,
    picked: &mut Option<T>,
    find: &mut String,
) {
    theme::text_input(ui, find, &format!("Find a {what}"), 130.0);
    let needle = find.trim().to_lowercase();
    let list: Vec<(T, String)> = list.collect();
    let shown = list
        .iter()
        .find(|(id, _)| picked.as_ref() == Some(id))
        .map_or_else(|| format!("Pick a {what}"), |(_, name)| name.clone());
    theme::dropdown(ui, ("aio_add", what), &shown, 220.0, |ui| {
        let mut any = false;
        for (id, name) in list.iter().filter(|(_, n)| n.to_lowercase().contains(&needle)) {
            any = true;
            if ui.selectable_label(picked.as_ref() == Some(id), name).clicked() {
                *picked = Some(id.clone());
            }
        }
        if !any {
            muted(ui, "Nothing to pick");
        }
    });
}

fn time_left(view: &View) -> String {
    const LEVELING: &str = "Leveling is not timed yet";
    let m = match view.minutes {
        None => return "Time left: not measured yet".into(),
        Some(_) if view.steps == 0 => return "Time left: nothing can be done right now".into(),
        Some(0) if view.leveling => return format!("Time left: not known. {LEVELING}"),
        Some(m) => m,
    };
    let time = if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {} min", commas(i64::from(m / 60)), m % 60)
    };
    // Leveling left out makes it a floor; blocked steps are not in it at all.
    let start = if view.leveling { "At least" } else { "About" };
    let what = if view.blocked { "for what can be done now" } else { "left" };
    let end = if view.leveling { format!(". {LEVELING}") } else { String::new() };
    format!("{start} {time} {what}{end}")
}

/// One goal in the list.
struct Row<'a> {
    at: usize,
    last: bool,
    name: String,
    paused: bool,
    classes: bool,
    progress: Option<&'a Progress>,
    refocus: Option<bool>,
}

impl Row<'_> {
    fn show(&self, ui: &mut Ui, narrow: bool, can_edit: bool, out: &mut Vec<Action>) {
        let buttons = if self.classes { 294.0 } else { 220.0 };
        let full = ui.available_width();
        if narrow {
            ui.allocate_ui_with_layout(vec2(full, 80.0), Layout::top_down(Align::Min), |ui| {
                self.text(ui, full);
                ui.horizontal_wrapped(|ui| self.buttons(ui, can_edit, out));
            });
        } else {
            let width = (full - buttons).max(80.0);
            ui.allocate_ui_with_layout(vec2(width, 42.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                self.text(ui, width);
            });
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                self.buttons(ui, can_edit, out);
            });
        }
    }

    fn text(&self, ui: &mut Ui, width: f32) {
        ui.set_max_width(width);
        let color = if self.paused { Palette::TEXT_MUTED } else { Palette::TEXT_TITLE };
        let name = RichText::new(format!("{}. {}", self.at + 1, self.name)).strong().color(color);
        ui.add(egui::Label::new(name).truncate());
        let mut detail = self.progress.map_or_else(|| "Not known yet".to_owned(), |p| {
            if p.detail.is_empty() || p.detail == p.label() {
                p.label()
            } else {
                format!("{}, {}", p.label(), p.detail)
            }
        });
        if self.paused {
            detail = format!("Paused. {detail}");
        }
        ui.add(egui::Label::new(RichText::new(detail).color(Palette::TEXT_MUTED)).truncate());
    }

    fn buttons(&self, ui: &mut Ui, can_edit: bool, out: &mut Vec<Action>) {
        let h = theme::control_height(ui);
        let name = &self.name;
        let button = |ui: &mut Ui, on: bool, label: &str, says: String, w: f32| -> Response {
            let resp = theme::secondary_button_enabled(ui, on, label, [w, h]);
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, on, says.clone()));
            resp.on_hover_text(says)
        };
        if self.classes && button(ui, can_edit, "Choose", format!("Choose classes for {name}"), 70.0).clicked() {
            out.push(Action::Pick(self.at));
        }
        let up = button(ui, can_edit && self.at > 0, "", format!("Move {name} up"), 30.0);
        let down = button(ui, can_edit && !self.last, "", format!("Move {name} down"), 30.0);
        // Painted, because the font may not have arrows.
        for (resp, icon) in [(&up, Icon::ChevronUp), (&down, Icon::ChevronDown)] {
            let color = if resp.enabled() { Palette::TEXT_PRIMARY } else { Palette::TEXT_DISABLED };
            let rect = Rect::from_center_size(resp.rect.center(), Vec2::splat(Space::LG));
            icons::paint(ui.painter(), rect, icon, color);
        }
        if let Some(was_up) = self.refocus {
            // At the end of the list the button used is off, so the other one takes the keyboard.
            let to_up = if was_up { self.at > 0 } else { self.last };
            if to_up { up.request_focus() } else { down.request_focus() }
        }
        if up.clicked() {
            let focused = up.has_focus();
            out.push(Action::MoveKeeping { from: self.at, to: self.at - 1, up: true, focused });
        }
        if down.clicked() {
            let focused = down.has_focus();
            out.push(Action::MoveKeeping { from: self.at, to: self.at + 1, up: false, focused });
        }
        let word = if self.paused { "Resume" } else { "Pause" };
        if button(ui, can_edit, word, format!("{word} {name}"), 68.0).clicked() {
            out.push(Action::Change(Change::Pause(self.at, !self.paused)));
        }
        if button(ui, can_edit, "Remove", format!("Remove {name}"), 68.0).clicked() {
            out.push(Action::Change(Change::Remove(self.at)));
        }
    }
}

struct Part {
    name: String,
    share: Option<f32>,
    at_least: bool,
    done: bool,
    weight: f32,
}

/// The progress bar: one part for each goal that is not paused.
struct Bar {
    parts: Vec<Part>,
    goals: usize,
    /// The widths come from measured times.
    timed: bool,
}

impl Bar {
    fn new(goals: &[grimlite_bot::aio::goals::Goal], view: Option<&View>, choices: &Choices) -> Self {
        let live: Vec<(String, Progress)> = goals
            .iter()
            .enumerate()
            .filter(|(_, g)| !g.paused)
            .map(|(i, g)| {
                let progress = view.and_then(|v| v.of(i, &g.kind)).cloned().unwrap_or_default();
                (choices.goal_name(&g.kind), progress)
            })
            .collect();
        let minutes: Option<Vec<u32>> = live.iter().map(|(_, p)| p.minutes).collect();
        let total: u32 = minutes.iter().flatten().fold(0, |a, b| a.saturating_add(*b));
        let timed = total > 0;
        #[expect(clippy::cast_precision_loss, reason = "widths on screen")]
        let weight = |at: usize| match &minutes {
            // A short goal still gets a part that can be seen.
            Some(m) if timed => (m[at] as f32).max(total as f32 / 20.0),
            _ => 1.0,
        };
        let parts = live
            .into_iter()
            .enumerate()
            .map(|(at, (name, p))| Part {
                name,
                share: p.share,
                at_least: p.at_least,
                done: p.done,
                weight: weight(at),
            })
            .collect();
        Self { parts, goals: goals.len(), timed }
    }

    fn all_done(&self) -> bool {
        !self.parts.is_empty() && self.parts.iter().all(|p| p.done)
    }

    fn headline(&self) -> String {
        if self.goals == 0 {
            return "Add a goal to start".into();
        }
        if self.parts.is_empty() {
            return "Every goal is paused".into();
        }
        if self.all_done() {
            return "All your goals are done".into();
        }
        if self.parts.iter().all(|p| p.share.is_none()) {
            return "How far your goals are is not known yet".into();
        }
        let total: f32 = self.parts.iter().map(|p| p.weight).sum();
        let done: f32 = self.parts.iter().map(|p| p.weight * p.share.unwrap_or(0.0)).sum();
        let unsure = self.parts.iter().any(|p| p.at_least || p.share.is_none());
        let start = if unsure { "At least " } else { "" };
        format!("{start}{}% of your goals done", percent(done / total))
    }

    fn draw(&self, ui: &mut Ui, wide: bool) {
        const PAW: f32 = 28.0;
        const TRACK: f32 = 20.0;
        let key = wide && self.parts.len() <= 6;
        let key_height = if key { ui.text_style_height(&TextStyle::Small) + Space::XS } else { 0.0 };
        let width = ui.available_width();
        let (rect, resp) =
            ui.allocate_exact_size(vec2(width, PAW + 2.0 + TRACK + key_height), egui::Sense::hover());
        let headline = self.headline();
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::ProgressIndicator, true, headline.clone()));
        #[expect(clippy::cast_precision_loss, reason = "at most 500 goals")]
        let count = self.parts.len() as f32;
        // With very many goals the gaps give way before the parts do.
        let gap = if count > 1.0 { (width * 0.2 / (count - 1.0)).min(3.0) } else { 0.0 };
        let total: f32 = self.parts.iter().map(|p| p.weight).sum();
        let room = gap.mul_add(-(count - 1.0), width);
        let top = rect.top() + PAW + 2.0;
        let current = self.parts.iter().position(|p| !p.done);
        let mut x = rect.left();
        for (at, part) in self.parts.iter().enumerate() {
            let w = room * part.weight / total;
            let seg = Rect::from_min_size(pos2(x, top), vec2(w, TRACK));
            let end = |outer: bool| if outer { 10 } else { 2 };
            let (l, r) = (end(at == 0), end(at + 1 == self.parts.len()));
            let round = CornerRadius { nw: l, sw: l, ne: r, se: r };
            let share = if part.done { 1.0 } else { part.share.unwrap_or(0.0) };
            let fill = if part.done { Palette::SUCCESS } else { Palette::ACCENT_PRIMARY };
            let filled = Rect::from_min_size(seg.min, vec2(w * share, TRACK));
            ui.painter().rect_filled(seg, round, Palette::BG_PILL);
            ui.painter()
                .with_clip_rect(filled.intersect(ui.clip_rect()))
                .rect_filled(seg, round, fill);
            ui.painter().rect_stroke(
                seg,
                round,
                Stroke::new(Line::HAIRLINE, Palette::BORDER_STRONG),
                StrokeKind::Inside,
            );
            if current == Some(at) {
                let left = w.mul_add(share, x) - PAW / 2.0;
                let left = left.clamp(rect.left(), (rect.right() - PAW).max(rect.left()));
                paw(ui, pos2(left, rect.top()));
            }
            if key {
                let text: WidgetText = RichText::new(&part.name).small().into();
                let galley = text.into_galley(
                    ui,
                    Some(TextWrapMode::Truncate),
                    (w - 4.0).max(1.0),
                    TextStyle::Small,
                );
                ui.painter().galley(
                    pos2(x + 2.0, seg.bottom() + Space::XS),
                    galley,
                    Palette::TEXT_MUTED,
                );
            }
            x += w + gap;
        }
        resp.on_hover_ui(|ui| {
            for part in self.parts.iter().take(20) {
                let progress = Progress {
                    share: part.share,
                    at_least: part.at_least,
                    done: part.done,
                    ..Progress::default()
                };
                ui.label(format!("{}: {}", part.name, progress.label()));
            }
            if !self.timed {
                muted(ui, "The parts are the same width because these goals have not been timed yet.");
            }
        });
    }
}

fn paw(ui: &Ui, at: egui::Pos2) {
    for (x, y, rx, ry) in [
        (14.0, 18.0, 7.0, 5.6),
        (5.4, 12.0, 2.5, 3.5),
        (11.0, 7.0, 2.6, 3.8),
        (17.0, 7.0, 2.6, 3.8),
        (22.6, 12.0, 2.5, 3.5),
    ] {
        ui.painter().add(Shape::ellipse_filled(at + vec2(x, y), vec2(rx, ry), Palette::ACCENT_BRAND));
    }
}
