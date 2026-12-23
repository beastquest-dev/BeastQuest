//! Farm > Make my own: what to do, which, and when to stop, one page each, with help from the
//! reference data in `~/Documents/BeastQuest/Data/`. The answers make a quest chain to start,
//! save or edit. The merge shop planner only lists what a merge needs and where it drops.

use crate::theme::{self, Palette, Space, Type};
use egui::{Context, RichText, ScrollArea, Ui};
use grimlite_bot::script_library::data::{RefData, default_data_dir};
use grimlite_bot::script_library::templates::{
    self, DropAnswers, MergeAnswers, MergePlan, QuestChainAnswers, RewardAnswers, TemplateResult,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// How many quests or drops a search shows.
const FOUND: usize = 12;

pub const DATA_IMPORT_COMMAND: &str = "bun scripts/import-reference-data.ts";

/// The first question's answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Task {
    Quests,
    Reward,
    Drop,
    Kill,
    Merge,
}

impl Task {
    pub(crate) const ALL: [Self; 5] = [Self::Drop, Self::Quests, Self::Reward, Self::Kill, Self::Merge];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Quests => "Do quests",
            Self::Reward => "Get a quest reward",
            Self::Drop => "Farm a drop",
            Self::Kill => "Kill for XP or gold",
            Self::Merge => "Get merge parts",
        }
    }

    fn note(self) -> &'static str {
        match self {
            Self::Quests => "In order, once or over and over",
            Self::Reward => "Turn in one quest for one reward",
            Self::Drop => "Kill until you have enough",
            Self::Kill => "Hunts the monsters you pick",
            Self::Merge => "Lists what a merge shop needs and where it drops",
        }
    }
}

/// What the owner asked for with the finished steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Make {
    Start,
    Save,
    Edit,
}

enum DataState {
    NotStarted,
    Loading(Arc<Mutex<Option<Result<RefData, String>>>>),
    Ready(Arc<RefData>),
    Failed(String),
}

pub struct TemplatesWindow {
    data_dir: PathBuf,
    library_root: PathBuf,
    data: DataState,
    task: Task,
    /// The question on show: what to do, which, when to stop.
    step: usize,
    /// Choosing a drop by its map and monster instead of by its name.
    by_hand: bool,
    /// The name field for Save for later is open.
    naming: bool,
    name: String,
    // Quest chain / pick rewards
    quest_search: String,
    quests: Vec<i32>,
    fallback_map: String,
    farm_on: bool,
    farm_quest: i32,
    farm_passes: String,
    reward: String,
    times: String,
    // Monster drops
    map: String,
    pub(super) here: Option<grimlite_bot::script_library::discovery::Here>,
    manual_monsters: String,
    monsters: Vec<String>,
    items: Vec<(String, String)>,
    extra_item: String,
    item_search: String,
    /// 0 stops only at the Stop button.
    drop_passes: String,
    private: bool,
    room: String,
    // Merge planner
    shop_search: String,
    shop_id: i32,
    extra_parts: String,
    plan: Option<MergePlan>,
    error: Option<String>,
    /// What the last steps made could not fill in.
    gaps: Vec<String>,
}

impl TemplatesWindow {
    /// Starts at the first question. Answers already given stay.
    pub(crate) fn restart(&mut self) {
        self.step = 0;
        self.naming = false;
        self.error = None;
    }

    /// Starts at the second question, with the first one answered.
    pub(crate) fn start(&mut self, task: Task) {
        self.restart();
        self.pick(task);
        self.step = 1;
    }

    /// Goes back one question. False on the first one.
    pub(crate) fn step_back(&mut self) -> bool {
        let moved = self.step > 0;
        self.step = self.step.saturating_sub(1);
        self.error = None;
        moved
    }

    pub(crate) fn step_line(&self) -> String {
        let of = if self.step > 0 && self.task == Task::Merge { 2 } else { 3 };
        format!("Step {} of {of}", self.step + 1)
    }

    pub(crate) fn pick(&mut self, task: Task) {
        if self.task != task {
            self.task = task;
            self.error = None;
            self.plan = None;
            self.gaps.clear();
        }
    }

    pub fn new(library_root: PathBuf) -> Self {
        Self::with_data_dir(library_root, default_data_dir())
    }

    pub fn with_data_dir(library_root: PathBuf, data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            library_root,
            data: DataState::NotStarted,
            task: Task::Drop,
            step: 0,
            by_hand: false,
            naming: false,
            name: String::new(),
            quest_search: String::new(),
            quests: Vec::new(),
            fallback_map: String::new(),
            farm_on: false,
            farm_quest: 0,
            farm_passes: "1".into(),
            reward: String::new(),
            times: "1".into(),
            map: String::new(),
            here: None,
            manual_monsters: String::new(),
            monsters: Vec::new(),
            items: Vec::new(),
            extra_item: String::new(),
            item_search: String::new(),
            drop_passes: "0".into(),
            private: false,
            room: new_room(),
            shop_search: String::new(),
            shop_id: 0,
            extra_parts: String::new(),
            plan: None,
            error: None,
            gaps: Vec::new(),
        }
    }

    fn poll_data(&mut self, ctx: &Context) {
        match &self.data {
            DataState::NotStarted => {
                let slot = Arc::new(Mutex::new(None));
                let out = slot.clone();
                let dir = self.data_dir.clone();
                let ctx = ctx.clone();
                let spawned = std::thread::Builder::new()
                    .name("beastquest-reference-data".into())
                    .spawn(move || {
                        let r = RefData::load(&dir);
                        if let Ok(mut g) = out.lock() {
                            *g = Some(r);
                        }
                        ctx.request_repaint();
                    });
                self.data = match spawned {
                    Ok(_) => DataState::Loading(slot),
                    Err(e) => DataState::Failed(format!("could not start loading: {e}")),
                };
            }
            DataState::Loading(slot) => {
                let done = slot.lock().ok().and_then(|mut g| g.take());
                match done {
                    Some(Ok(d)) => self.data = DataState::Ready(Arc::new(d)),
                    Some(Err(e)) => self.data = DataState::Failed(e),
                    None => {}
                }
            }
            DataState::Ready(_) | DataState::Failed(_) => {}
        }
    }

    /// The whole page. `gold` is false while another button in the window is the main one.
    pub(crate) fn page(&mut self, ui: &mut Ui, gold: bool) -> Option<(Make, TemplateResult)> {
        self.poll_data(ui.ctx());
        if self.step == 0 {
            self.first_question(ui);
            return None;
        }
        let data = match &self.data {
            DataState::Ready(d) => d.clone(),
            DataState::Failed(e) => {
                let e = e.clone();
                theme::card(ui, "No reference data", |ui| {
                    ui.label(RichText::new(e).small());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(DATA_IMPORT_COMMAND).monospace());
                        if ui.small_button("Copy").clicked() {
                            ui.ctx().copy_text(DATA_IMPORT_COMMAND.into());
                        }
                    });
                    if ui.button("Try again").clicked() {
                        self.data = DataState::NotStarted;
                    }
                });
                return None;
            }
            _ => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the reference data...");
                });
                return None;
            }
        };
        ScrollArea::vertical()
            .id_salt(("make_my_own", self.task.label(), self.step))
            .auto_shrink([false, false])
            .show(ui, |ui| self.questions(ui, &data, gold))
            .inner
    }

    fn first_question(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("make_my_own_first").auto_shrink([false, false]).show(ui, |ui| {
            question(ui, "What should it do?");
            for task in Task::ALL {
                if theme::choice_row(ui, task.label(), task.note()).clicked() {
                    self.pick(task);
                    self.step = 1;
                }
            }
        });
    }

    fn questions(&mut self, ui: &mut Ui, data: &RefData, gold: bool) -> Option<(Make, TemplateResult)> {
        if self.step > 1 && self.task != Task::Merge {
            return self.last_question(ui, data, gold);
        }
        question(ui, match self.task {
            Task::Quests => "Which quests, in order?",
            Task::Reward => "Which quest and reward?",
            Task::Drop => "Which drop?",
            Task::Kill => "Which monsters?",
            Task::Merge => "Which merge shop?",
        });
        match self.task {
            Task::Quests => self.which_quests(ui, data),
            Task::Reward => self.which_reward(ui, data),
            Task::Drop => {
                if self.find_drop(ui, data) {
                    self.step = 2;
                }
                if self.by_hand {
                    self.which_monsters(ui, data);
                } else if theme::link_row(ui, &["Pick a map and monster instead"], &[]).is_some() {
                    self.by_hand = true;
                }
            }
            Task::Kill => self.which_monsters(ui, data),
            Task::Merge => {
                self.merge_form(ui, data, gold);
                self.show_error(ui);
                return None;
            }
        }
        // A drop found by name goes on by itself. Anything else says when it is done.
        if self.ready(data) {
            ui.add_space(Space::MD);
            if theme::wide_button(ui, gold, true, "Next").clicked() {
                self.step = 2;
            }
        }
        None
    }

    fn last_question(&mut self, ui: &mut Ui, data: &RefData, gold: bool) -> Option<(Make, TemplateResult)> {
        question(ui, "When should it stop?");
        self.stop_question(ui, data);
        ui.add_space(Space::XS);
        ui.horizontal_wrapped(|ui| {
            theme::checkbox(ui, &mut self.private, "Use a private room")
                .on_hover_text("Join your own copy of each map instead of a public one");
            if self.private {
                theme::text_input(ui, &mut self.room, "number", 64.0)
                    .on_hover_text("Room number, 1 to 99999. Friends can join with the same number");
            }
        });
        let quests = matches!(self.task, Task::Quests | Task::Reward);
        if quests && (!self.gaps.is_empty() || self.error.is_some() || !self.fallback_map.is_empty()) {
            self.fallback(ui);
        }
        ui.add_space(Space::MD);
        let ready = self.ready(data);
        let mut made = theme::wide_button(ui, gold, ready, "Start")
            .on_hover_text("Saves it to My scripts, shows what it does, then runs it. It never buys, sells or opens a shop.")
            .clicked()
            .then_some(Make::Start);
        if ready {
            match theme::link_row(ui, &["Save for later"], &["Edit the steps"]) {
                Some("Save for later") => self.naming = !self.naming,
                Some(_) => made = Some(Make::Edit),
                None => {}
            }
            if self.naming {
                ui.horizontal(|ui| {
                    theme::text_input(ui, &mut self.name, "Name (optional)", 220.0);
                    if theme::secondary_button(ui, "Save", [72.0, Space::CONTROL_H])
                        .on_hover_text("Saves it to My scripts without running it").clicked() {
                        made = Some(Make::Save);
                    }
                });
            }
        }
        for gap in &self.gaps {
            ui.label(RichText::new(gap).small().color(Palette::WARNING));
        }
        let out = made.and_then(|what| match self.build(data) {
            Ok(result) => {
                self.error = None;
                // Notes on what to check stop the first Start; the second one goes ahead.
                let unread = self.gaps != result.gaps;
                self.gaps.clone_from(&result.gaps);
                if what == Make::Start && unread && !result.gaps.is_empty() {
                    self.error = Some("Check the notes above. Press Start again to run it as it is.".into());
                    return None;
                }
                Some((what, result))
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        });
        self.show_error(ui);
        out
    }

    fn show_error(&self, ui: &mut Ui) {
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).small().color(Palette::DANGER));
        }
    }

    fn ready(&self, data: &RefData) -> bool {
        match self.task {
            Task::Quests => !self.quests.is_empty(),
            Task::Reward => self.quests.first().is_some_and(|id| data.quest(*id).is_some()) && !self.reward.is_empty(),
            Task::Drop => !self.map.trim().is_empty() && !self.targets(data).is_empty() && !self.items.is_empty(),
            Task::Kill => !self.map.trim().is_empty() && !self.targets(data).is_empty(),
            Task::Merge => false,
        }
    }

    /// The answers as a quest chain, checked by the template code.
    fn build(&self, data: &RefData) -> Result<TemplateResult, String> {
        let count = |text: &str, what: &str| parse_count(text, what).unwrap_or(Ok(0));
        let mut result = match self.task {
            Task::Quests => {
                let farm = if self.farm_on {
                    if !self.quests.contains(&self.farm_quest) {
                        return Err("Pick the quest to repeat.".into());
                    }
                    Some((self.farm_quest, count(&self.farm_passes, "times")?))
                } else {
                    None
                };
                templates::quest_chain(data, &QuestChainAnswers {
                    name: self.name.clone(),
                    quests: self.quests.clone(),
                    fallback_map: self.fallback_map.clone(),
                    farm,
                })?
            }
            Task::Reward => templates::pick_rewards(data, &RewardAnswers {
                name: self.name.clone(),
                quest: *self.quests.first().ok_or("Pick a quest first.")?,
                reward: self.reward.clone(),
                times: count(&self.times, "times")?,
                fallback_map: self.fallback_map.clone(),
            })?,
            Task::Drop | Task::Kill => {
                let drop = self.task == Task::Drop;
                let mut items = Vec::new();
                for (name, n) in self.items.iter().filter(|_| drop) {
                    items.push((name.clone(), count(n, name)?.max(1)));
                }
                let map = self.map.trim().to_lowercase();
                let name = match self.name.trim() {
                    "" if drop => items.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", "),
                    "" => format!("{map} hunt"),
                    own => own.to_owned(),
                };
                templates::monster_drops(data, &DropAnswers {
                    name,
                    map,
                    monsters: self.targets(data),
                    items,
                    // Enough of each drop ends the run; a hunt goes round by round.
                    passes: if drop { 1 } else { count(&self.drop_passes, "rounds")? },
                })?
            }
            Task::Merge => return Err("The merge planner only lists parts.".into()),
        };
        if self.private {
            let room = match parse_count(&self.room, "The room number") {
                Some(Ok(n @ 1..=99_999)) => n,
                Some(Err(e)) => return Err(e),
                _ => return Err("The room number must be from 1 to 99999.".into()),
            };
            let farm = result.chain.farm.iter_mut().flat_map(|f| &mut f.steps);
            for step in result.chain.steps.iter_mut().chain(farm).filter(|s| !s.map.contains('-')) {
                step.map = format!("{}-{room}", step.map);
            }
            templates::check_output(&result.chain)?;
        }
        Ok(result)
    }

    fn stop_question(&mut self, ui: &mut Ui, data: &RefData) {
        match self.task {
            Task::Quests => {
                ui.horizontal_wrapped(|ui| {
                    if theme::nav_item(ui, !self.farm_on, "After the last quest").clicked() {
                        self.farm_on = false;
                    }
                    if theme::nav_item(ui, self.farm_on, "After repeating one").clicked() {
                        self.farm_on = true;
                    }
                });
                if self.farm_on {
                    ui.horizontal_wrapped(|ui| {
                        let label = data.quest(self.farm_quest).map_or("Pick a quest".to_string(), |q| q.name.clone());
                        theme::dropdown(ui, "tpl_farm_quest", &label, 200.0, |ui| {
                            for id in &self.quests {
                                let n = data.quest(*id).map_or(id.to_string(), |q| q.name.clone());
                                if ui.selectable_label(self.farm_quest == *id, n).clicked() {
                                    self.farm_quest = *id;
                                }
                            }
                        });
                        count_or_stop(ui, &mut self.farm_passes, "times");
                    });
                }
            }
            Task::Reward => count_or_stop(ui, &mut self.times, "turn-ins"),
            Task::Drop => {
                if self.items.is_empty() {
                    ui.label(RichText::new("Go back and pick a drop first.").small().color(Palette::TEXT_MUTED));
                }
                let mut remove = None;
                for (i, (name, n)) in self.items.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label("Stop when I have");
                        theme::text_input(ui, n, "1", 56.0);
                        ui.label(name.as_str());
                        if ui.link("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.items.remove(i);
                }
            }
            Task::Kill | Task::Merge => count_or_stop(ui, &mut self.drop_passes, "rounds, one kill of each monster per round"),
        }
    }

    /// Finds a drop by name anywhere in the reference data and fills in its map and monster.
    /// True when one was picked.
    fn find_drop(&mut self, ui: &mut Ui, data: &RefData) -> bool {
        let width = ui.available_width();
        theme::text_input(ui, &mut self.item_search, "Search an item", width);
        let find = self.item_search.trim().to_lowercase();
        let mut picked = None;
        if find.chars().count() > 1 {
            let mut hits: Vec<_> = data.drops.iter().filter(|d| d.item.to_lowercase().contains(&find)).collect();
            hits.sort_by_key(|d| (d.item.len(), d.item.to_lowercase()));
            if hits.is_empty() {
                ui.label(RichText::new("No community script farms that. Pick a map and monster, then type the item.")
                    .small().color(Palette::TEXT_MUTED));
            }
            for d in hits.into_iter().take(FOUND) {
                if theme::choice_row(ui, &d.item, &format!("Drops from {} in {}", d.monster, d.map)).clicked() {
                    picked = Some(d.clone());
                }
            }
        }
        let found = picked.is_some();
        if let Some(d) = picked {
            if d.map != self.map.trim().to_lowercase() {
                self.monsters.clear();
                self.items.clear();
            }
            self.map = d.map;
            if !self.monsters.contains(&d.monster) {
                self.monsters.push(d.monster);
            }
            if !self.items.iter().any(|(n, _)| *n == d.item) {
                self.items.push((d.item, "1".into()));
            }
            self.item_search.clear();
        }
        found
    }

    /// Search box plus results; returns a quest picked this frame.
    fn quest_picker(&mut self, ui: &mut Ui, data: &RefData) -> Option<i32> {
        let width = ui.available_width();
        theme::text_input(ui, &mut self.quest_search, "Find a quest by name or ID", width);
        let mut picked = None;
        if !self.quest_search.trim().is_empty() {
            for q in data.search_quests(&self.quest_search, FOUND) {
                let member = if q.member { ", member only" } else { "" };
                if theme::choice_row(ui, &q.name, &format!("Quest {}, level {}{member}", q.id, q.level)).clicked() {
                    picked = Some(q.id);
                }
            }
        }
        if picked.is_some() {
            self.quest_search.clear();
        }
        picked
    }

    fn fallback(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Map for parts the data cannot place").small());
            theme::text_input(ui, &mut self.fallback_map, "map name, e.g. battleon", 170.0);
        });
    }

    fn which_quests(&mut self, ui: &mut Ui, data: &RefData) {
        if let Some(id) = self.quest_picker(ui, data)
            && !self.quests.contains(&id)
        {
            self.quests.push(id);
        }
        let mut remove = None;
        for (i, id) in self.quests.iter().enumerate() {
            ui.horizontal(|ui| {
                let name = data.quest(*id).map_or("not in the data", |q| q.name.as_str());
                ui.label(format!("{}. {name}", i + 1)).on_hover_text(format!("Quest {id}"));
                if ui.link("Remove").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.quests.remove(i);
        }
    }

    fn which_reward(&mut self, ui: &mut Ui, data: &RefData) {
        if let Some(id) = self.quest_picker(ui, data) {
            self.quests = vec![id];
            self.reward.clear();
        }
        if let Some(q) = self.quests.first().and_then(|id| data.quest(*id)) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{} ({})", q.name, q.id)).strong());
                let shown = if self.reward.is_empty() { "Pick a reward".to_string() } else { self.reward.clone() };
                theme::dropdown(ui, "tpl_reward", &shown, 240.0, |ui| {
                    for r in &q.rewards {
                        if ui.selectable_label(self.reward == r.name, &r.name).clicked() {
                            self.reward = r.name.clone();
                        }
                    }
                });
            });
        }
    }

    /// The ticked monsters plus, on a map the data does not know, the typed ones.
    fn targets(&self, data: &RefData) -> Vec<String> {
        let mut targets = self.monsters.clone();
        let map = self.map.trim().to_lowercase();
        if !map.is_empty() && data.monsters_on(&map).is_empty() {
            for name in self.manual_monsters.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if !targets.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                    targets.push(name.to_owned());
                }
            }
        }
        targets
    }

    fn which_monsters(&mut self, ui: &mut Ui, data: &RefData) {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Map");
            changed = theme::text_input(ui, &mut self.map, "map name", 200.0).changed();
            if let Some(current) = self.here.as_ref().map(|h| &h.map)
                && !current.eq_ignore_ascii_case(self.map.trim())
                && ui.button(format!("Use {current}")).on_hover_text("Use this character's map").clicked()
            {
                self.map.clone_from(current);
                changed = true;
            }
        });
        if changed {
            self.monsters.clear();
            self.manual_monsters.clear();
            self.items.clear();
        }
        let map = self.map.trim().to_lowercase();
        if !map.is_empty() && data.monsters_on(&map).is_empty() {
            ui.horizontal_wrapped(|ui| {
                for m in data.search_maps(&map, 12) {
                    if ui.small_button(m).clicked() {
                        self.map = m.to_string();
                    }
                }
            });
        }
        let known = data.monsters_on(&map);
        // The reference files are incomplete. A live room observation can fill a gap,
        // but a later move or defeat must never drop a choice the player already made.
        let local = self.here.as_ref().filter(|h| h.map == map)
            .map_or(&[][..], |h| h.monsters.as_slice());
        let mut choices: Vec<String> = Vec::new();
        for name in local.iter().chain(known).chain(&self.monsters) {
            if !name.trim().is_empty() && !choices.iter().any(|n| n.eq_ignore_ascii_case(name)) {
                choices.push(name.clone());
            }
        }
        if map.is_empty() {
            ui.label(RichText::new("Choose a map above to see its monsters and drops.").small().color(Palette::TEXT_MUTED));
        } else if !choices.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for m in &choices {
                    let mut on = self.monsters.iter().any(|n| n.eq_ignore_ascii_case(m));
                    let label = if local.contains(m) { format!("{m}  ·  in this room") } else { m.clone() };
                    if theme::checkbox(ui, &mut on, label).changed() {
                        if on {
                            self.monsters.push(m.clone());
                        } else {
                            self.monsters.retain(|x| !x.eq_ignore_ascii_case(m));
                        }
                    }
                }
            });
        }
        if !map.is_empty() && known.is_empty() {
            ui.label(RichText::new(if choices.is_empty() {
                "No monsters listed for this map. Separate names with commas."
            } else {
                "You can also type names separated by commas."
            }).small());
            theme::text_input(ui, &mut self.manual_monsters, "Monster, Monster", 260.0);
        }
        if self.task != Task::Drop {
            return;
        }
        let targets = self.targets(data);
        let mut seen: Vec<String> = Vec::new();
        for m in &targets {
            for d in data.drops_of(&map, m) {
                if !seen.iter().any(|s| s.eq_ignore_ascii_case(d)) {
                    seen.push(d.to_string());
                }
            }
        }
        if seen.is_empty() {
            let hint = if targets.is_empty() {
                "Select a monster to see known drops."
            } else {
                "No known drops. Type an item below."
            };
            ui.label(RichText::new(hint).small().color(Palette::TEXT_MUTED));
        } else if seen.iter().any(|d| !self.items.iter().any(|(n, _)| n == d)) {
            ui.horizontal_wrapped(|ui| {
                for d in &seen {
                    if !self.items.iter().any(|(n, _)| n == d) && ui.small_button(format!("+ {d}")).clicked() {
                        self.items.push((d.clone(), "1".into()));
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            theme::text_input(ui, &mut self.extra_item, "another item name", 200.0);
            if ui.small_button("Add").clicked() && !self.extra_item.trim().is_empty() {
                self.items.push((self.extra_item.trim().to_string(), "1".into()));
                self.extra_item.clear();
            }
        });
    }

    fn merge_form(&mut self, ui: &mut Ui, data: &RefData, gold: bool) {
        let width = ui.available_width();
        theme::text_input(ui, &mut self.shop_search, "Search by map or name", width);
        let filter = self.shop_search.trim().to_lowercase();
        ScrollArea::vertical()
            .id_salt("tpl_shops")
            .max_height(150.0)
            .show(ui, |ui| {
                for s in data.merge_shops() {
                    let label = s.label();
                    if !filter.is_empty() && !label.to_lowercase().contains(&filter) {
                        continue;
                    }
                    if ui.selectable_label(self.shop_id == s.id, label).clicked() {
                        self.shop_id = s.id;
                        self.plan = None;
                    }
                }
            });
        ui.label(RichText::new("Parts you see in the shop that are not listed (one per line, optional)").small());
        ui.add(egui::TextEdit::multiline(&mut self.extra_parts).desired_rows(2).desired_width(320.0));
        ui.add_space(Space::XS);
        let size = [110.0, Space::CONTROL_H_COMPACT];
        let plan = if gold {
            theme::primary_button_enabled(ui, self.shop_id != 0, "Make plan", size)
        } else {
            theme::secondary_button_enabled(ui, self.shop_id != 0, "Make plan", size)
        };
        if plan.clicked() {
            let answers = MergeAnswers {
                shop_id: self.shop_id,
                extra: self.extra_parts.lines().map(str::to_string).collect(),
            };
            match templates::merge_plan(data, Some(&self.library_root), &answers) {
                Ok(p) => {
                    self.plan = Some(p);
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(plan) = &self.plan {
            let text = plan.to_text();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Plan (read only)").strong().color(Palette::TEXT_TITLE));
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(text.clone());
                }
            });
            ui.label(RichText::new(text).small().monospace());
        }
    }
}

fn question(ui: &mut Ui, text: &str) {
    ui.add_space(Space::SM);
    ui.label(RichText::new(text).size(Type::SUBHEADING).strong().color(Palette::TEXT_TITLE));
    ui.add_space(Space::XXS);
}

/// A number of times, where 0 means only the Stop button ends it.
fn count_or_stop(ui: &mut Ui, value: &mut String, unit: &str) {
    ui.horizontal_wrapped(|ui| {
        let forever = value.trim() == "0" || value.trim().is_empty();
        if theme::nav_item(ui, forever, "When I press Stop").clicked() {
            *value = "0".into();
        }
        if theme::nav_item(ui, !forever, "After a number").clicked() && forever {
            *value = "10".into();
        }
        if !forever {
            theme::text_input(ui, value, "10", 56.0);
            ui.label(RichText::new(unit).small().color(Palette::TEXT_MUTED));
        }
    });
}

/// A five-digit room nobody is likely to be in.
fn new_room() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    (10_000 + nanos / 1_000 % 89_999).to_string()
}

/// A whole number from a text field; empty means "not given".
fn parse_count(text: &str, what: &str) -> Option<Result<u32, String>> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    Some(t.parse::<u32>().map_err(|_| format!("{what} must be a whole number.")))
}

#[cfg(test)]
impl TemplatesWindow {
    /// A drop hunt with its answers filled in, over made-up reference data.
    pub(crate) fn fixture_drop(&mut self) {
        let mut data = RefData::default();
        data.monsters_by_map.insert("battleon".into(), vec!["Bunny".into(), "Rat".into()]);
        data.drops.push(grimlite_bot::script_library::data::DropRow {
            map: "battleon".into(),
            monster: "Bunny".into(),
            item: "Food".into(),
        });
        self.data = DataState::Ready(Arc::new(data));
        self.pick(Task::Drop);
        self.map = "battleon".into();
        self.monsters = vec!["Bunny".into()];
        self.items = vec![("Food".into(), "100".into())];
        self.room = "4567".into();
        self.item_search = "Food".into();
    }

    pub(crate) fn fixture_step(&mut self, step: usize) {
        self.step = step;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_data_shows_the_import_command_instead_of_failing() {
        let dir = std::env::temp_dir().join(format!("bq-tpl-none-{}", std::process::id()));
        let mut w = TemplatesWindow::with_data_dir(dir.clone(), dir.join("no-data"));
        let ctx = Context::default();
        for _ in 0..50 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                assert!(w.page(ui, true).is_none());
            });
            // No renderer takes this output.
            out.textures_delta.clear();
            if matches!(w.data, DataState::Failed(_)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let DataState::Failed(msg) = &w.data else {
            panic!("data should have failed to load");
        };
        assert!(msg.contains("import-reference-data"), "{msg}");
    }

    fn small_data() -> RefData {
        let row = |map: &str, monster: &str, item: &str| grimlite_bot::script_library::data::DropRow {
            map: map.into(),
            monster: monster.into(),
            item: item.into(),
        };
        let mut data = RefData::default();
        data.monsters_by_map.insert("battleon".into(), vec!["Bunny".into(), "Rat".into()]);
        data.drops.push(row("battleon", "Bunny", "Food"));
        data
    }

    #[test]
    fn the_three_answers_become_checked_steps() {
        let dir = std::env::temp_dir();
        let data = small_data();
        let mut w = TemplatesWindow::with_data_dir(dir.clone(), dir);
        w.pick(Task::Drop);
        assert!(!w.ready(&data));
        w.map = "battleon".into();
        w.monsters = vec!["Bunny".into()];
        w.items = vec![("Food".into(), "100".into())];
        assert!(w.ready(&data));
        let made = w.build(&data).unwrap();
        let farm = made.chain.farm.as_ref().unwrap();
        assert_eq!((made.chain.name.as_str(), farm.passes, farm.steps[0].count), ("Food", 1, 100));
        assert!(made.gaps.is_empty(), "{:?}", made.gaps);
        // The same answers in a private room: only the room is new.
        w.private = true;
        w.room = "4567".into();
        assert_eq!(w.build(&data).unwrap().chain.farm.unwrap().steps[0].map, "battleon-4567");
        w.room = "friends".into();
        assert!(w.build(&data).is_err());
        w.private = false;
        // A hunt keeps going until Stop, and ignores the drop picked for the other question.
        w.pick(Task::Kill);
        let farm = w.build(&data).unwrap().chain.farm.unwrap();
        assert_eq!((farm.passes, farm.steps[0].item.as_str()), (0, ""));
        w.drop_passes = "ten".into();
        assert!(w.build(&data).is_err());
        w.pick(Task::Merge);
        assert!(!w.ready(&data) && w.build(&data).is_err());
    }
}
