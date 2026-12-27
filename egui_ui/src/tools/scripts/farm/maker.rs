//! Bot Maker keeps edits separate from the exact chain reviewed before a run.
use super::*;
use grimlite_bot::engine::chain_act::ChainAction;
use grimlite_bot::maker as m;
use grimlite_bot::script_library::{
    chain::{ChainStep, QuestChain, safe_file_stem},
    files,
};
use std::io::Write;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Screen {
    #[default]
    Start,
    Plan,
    Files,
    Running,
}
pub(super) struct Maker {
    screen: Screen,
    query: String,
    tile: Option<usize>,
    ask: Option<m::Ask>,
    routes: Vec<m::Route>,
    edit: Option<(usize, usize)>,
    settings: m::Settings,
    room: u32,
    gear: String,
    skip: String,
    checked: String,
    allowed: String,
    notice: String,
    input: String,
    preview: Option<QuestChain>,
    omissions: Vec<String>,
    own_old: bool,
    folder: Option<String>,
    report: Option<(QuestChain, RunRecord, bool)>,
    moved: String,
    ranks: RankReadings,
    counts: Vec<Count>,
    code: String,
    active: Option<Active>,
    #[cfg(test)]
    scroll_to: String,
    show_options: bool,
    wear_current: bool,
    times: grimlite_bot::aio::times::Kept,
}
impl Default for Maker {
    fn default() -> Self {
        Self {
            screen: Screen::Start,
            query: String::new(),
            tile: None,
            ask: None,
            routes: vec![],
            edit: None,
            settings: m::Settings {
                bank: true,
                retry: true,
                ..Default::default()
            },
            room: 0,
            gear: String::new(),
            skip: String::new(),
            checked: String::new(),
            allowed: String::new(),
            notice: String::new(),
            input: String::new(),
            preview: None,
            omissions: vec![],
            own_old: false,
            folder: None,
            report: None,
            moved: String::new(),
            ranks: Default::default(),
            counts: vec![],
            code: String::new(),
            active: None,
            #[cfg(test)]
            scroll_to: String::new(),
            show_options: false,
            wear_current: false,
            times: Default::default(),
        }
    }
}
fn is_code(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("BQ1-") || text.starts_with("BQ-")
}
#[derive(Default)]
struct RankReadings {
    last: Option<std::time::Instant>,
    pending: Option<std::sync::mpsc::Receiver<Vec<grimlite_bot::aio::scan::OwnedReputation>>>,
    seen: Vec<grimlite_bot::aio::scan::OwnedReputation>,
}
impl RankReadings {
    fn poll(&mut self, bot: &Arc<Bot>) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(rows) => self.seen = rows,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => self.seen.clear(),
            }
            self.pending = None;
        }
        if self.last.is_some_and(|t| t.elapsed().as_secs() < 4) {
            return;
        }
        let Some(flash) = bot.flash() else { return };
        self.last = Some(std::time::Instant::now());
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending = Some(rx);
        let bot = bot.clone();
        let _ = std::thread::Builder::new()
            .name("maker-ranks".into())
            .spawn(move || {
                let scan = grimlite_bot::aio::scan::scan(&bot.state, &flash);
                let _ = tx.send(scan.reputations.known().cloned().unwrap_or_default());
            });
    }
}
#[derive(Debug, PartialEq)]
struct Count {
    label: String,
    have: Option<i64>,
    need: u32,
}
fn current_step(s: &ChainStep) -> String {
    match &s.action {
        Some(ChainAction::Buy { item, shop, .. }) => format!("Buy {item} at shop {shop}"),
        Some(ChainAction::Merge { item, shop, .. }) => format!("Merge {item} at shop {shop}"),
        _ => m::sentence(s),
    }
}
// Give each step the same weight. Only credit a partial step when its
// own target has a reading. A quest's parts may be spent at turn-in.
fn partial_step(s: &ChainStep, counts: &[Count]) -> f64 {
    let (label, need) = match &s.until {
        Some(m::Until::Gold(n)) => ("Gold".into(), *n),
        Some(m::Until::Level(n)) => ("Level".into(), *n),
        Some(m::Until::Reputation(name, n)) => (format!("{name} rank"), *n),
        Some(m::Until::Reward(name, n)) => (name.clone(), *n),
        None if s.rank > 0 => ("Class rank".into(), s.rank),
        None if !s.item.is_empty() && s.quest == 0 => (s.item.clone(), s.count),
        _ => return 0.,
    };
    counts
        .iter()
        .find(|c| c.label == label && c.need == need && need > 0)
        .and_then(|c| c.have)
        .map_or(0., |n| (n as f64 / f64::from(need)).clamp(0., 1.))
}
fn counts(c: &QuestChain, bot: &Bot, ranks: &RankReadings) -> Vec<Count> {
    let mut out = Vec::new();
    let p = bot.player_snapshot();
    let bag = bot.state.inventory_list();
    let temp = bot.state.temp_inventory_list();
    let bank = bot.state.bank_list();
    let mut add = |label: String, have: Option<i64>, need: u32| {
        let count = Count {
            label,
            have: have.filter(|n| *n >= 0),
            need,
        };
        if need > 0 && !out.contains(&count) {
            out.push(count);
        }
    };
    let item = |name: &str, is_temp: bool| {
        let items = if is_temp { &temp } else { &bag };
        items
            .iter()
            .find(|i| i.name.eq_ignore_ascii_case(name))
            .map(|i| i64::from(i.qty))
            .or_else(|| (p.logged_in && !bag.is_empty()).then_some(0))
    };
    for s in c.steps.iter().chain(c.farm.iter().flat_map(|f| &f.steps)) {
        if !s.item.is_empty() {
            let temp = bot.state.quest_part_is_temp(s.quest, &s.item, s.temp);
            add(s.item.clone(), item(&s.item, temp), s.count);
        }
        if let Some(b) = s.action.as_ref().and_then(|a| a.listed())
            && b.shop.is_some()
            && let Some(n) = b.count
        {
            let owned = item(b.item, false).and_then(|v| {
                (v >= i64::from(n) || bot.state.bank_loaded()).then(|| {
                    v + bank
                        .iter()
                        .filter(|i| i.name.eq_ignore_ascii_case(b.item))
                        .map(|i| i64::from(i.qty))
                        .sum::<i64>()
                })
            });
            add(b.item.into(), owned, n)
        }
        if s.rank > 0 {
            add(
                "Class rank".into(),
                (p.logged_in && p.class_rank > 0).then_some(i64::from(p.class_rank)),
                s.rank,
            )
        }
        match &s.until {
            Some(m::Until::Reward(name, n)) => add(name.clone(), item(name, false), *n),
            Some(m::Until::Gold(n)) => add("Gold".into(), p.logged_in.then_some(p.gold), *n),
            Some(m::Until::Level(n)) => add(
                "Level".into(),
                (p.logged_in && p.level > 0).then_some(i64::from(p.level)),
                *n,
            ),
            Some(m::Until::Reputation(name, n)) => add(
                format!("{name} rank"),
                ranks
                    .seen
                    .iter()
                    .find(|r| r.name.eq_ignore_ascii_case(name))
                    .map(|r| i64::from(r.rank)),
                *n,
            ),
            _ => {}
        }
    }
    out
}
/// The counts of a run that finished. Parts handed in with a quest are gone from the bag, so "0 / 1"
/// would read as a failure. A rank is read every few seconds, and the run asked the game itself
/// before it finished, so an older reading below the target is raised to it.
fn settle(counts: &mut Vec<Count>, c: &QuestChain) {
    let steps = || c.steps.iter().chain(c.farm.iter().flat_map(|f| &f.steps));
    counts.retain(|n| {
        n.have >= Some(i64::from(n.need))
            || !steps().any(|s| s.quest > 0 && s.item == n.label && s.count == n.need)
    });
    for n in counts {
        let ranked = steps().any(|s| {
            matches!(&s.until, Some(m::Until::Reputation(name, need))
                if *need == n.need && n.label == format!("{name} rank"))
        });
        if ranked {
            n.have = n.have.max(Some(i64::from(n.need)));
        }
    }
}
struct Active {
    chain: QuestChain,
    deadline: Option<i64>,
    id: Option<String>,
    fallback: Option<QuestChain>,
    foreign: bool,
}
enum Action {
    Edit(QuestChain),
    Save(QuestChain),
    Start(QuestChain, bool),
    Community(usize),
    Logs,
    Templates,
    Advanced,
}
fn muted(ui: &mut Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).small().color(Palette::TEXT_MUTED));
}
fn tag(ui: &mut Ui, label: &str) {
    let (bg, fg) = match label {
        "Ours" | "Checked" | "Passed the check" => (Palette::SUCCESS_BG, Palette::SUCCESS),
        _ => (Palette::ACCENT_SELECT, Palette::ACCENT_BRAND),
    };
    egui::Frame::new()
        .fill(bg)
        .corner_radius(theme::Radius::SMALL)
        .inner_margin(egui::Margin::symmetric(
            Space::SM as i8,
            (Space::SM / 2.) as i8,
        ))
        .show(ui, |ui| {
            ui.label(RichText::new(label).small().color(fg));
        });
}
fn pair(ui: &mut Ui, key: &str, value: impl Into<String>) {
    let value = value.into();
    ui.horizontal_top(|ui| {
        let w = (ui.available_width() * 0.36).min(140.);
        ui.allocate_ui_with_layout(
            egui::vec2(w, 0.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(w);
                ui.label(RichText::new(key).color(Palette::TEXT_MUTED));
            },
        );
        ui.add(egui::Label::new(value).wrap());
    });
}
fn two(ui: &mut Ui, mut draw: impl FnMut(&mut Ui, usize)) {
    if ui.available_width() >= 620. {
        ui.columns(2, |cols| {
            for (i, col) in cols.iter_mut().enumerate() {
                draw(col, i)
            }
        });
    } else {
        draw(ui, 0);
        draw(ui, 1);
    }
}
fn list_entry(ui: &mut Ui, title: &str, detail: &str, badge: Option<&str>) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        let w = (ui.available_width() - if badge.is_some() { 132. } else { 68. }).max(80.);
        ui.allocate_ui_with_layout(
            egui::vec2(w, 0.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing.y = Space::XS;
                ui.strong(title);
                muted(ui, detail);
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), Space::CONTROL_H),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                clicked = ui
                    .button(if badge.is_some() { "Use" } else { "Open" })
                    .clicked();
                if let Some(label) = badge {
                    tag(ui, label)
                }
            },
        );
    });
    ui.separator();
    clicked
}
fn tested(runs: &[RunRecord], name: &str) -> String {
    runs.iter()
        .filter(|r| {
            r.name.eq_ignore_ascii_case(name)
                && r.outcome == grimlite_bot::engine::run_record::RunOutcome::Finished
        })
        .filter_map(|r| r.ended_at.split_once('T').map(|(date, _)| date))
        .max()
        .map_or_else(|| "Not measured".into(), |d| format!("Tested {d}"))
}
fn step_row(
    ui: &mut Ui,
    j: usize,
    s: &ChainStep,
    selected: bool,
    time: Option<&str>,
    turn: bool,
) -> egui::Response {
    let mut sentence = m::sentence(s);
    if turn {
        sentence.push_str(". Turn in the quest.")
    }
    let mut names = vec![s.item.as_str(), s.map.as_str(), s.note.as_str()];
    names.extend(s.monsters.iter().map(String::as_str));
    if let Some(a) = &s.action {
        names.push(a.item())
    }
    let mut job = egui::text::LayoutJob::default();
    let mut tail = sentence.as_str();
    while !tail.is_empty() {
        let next = names
            .iter()
            .filter(|n| !n.is_empty())
            .filter_map(|n| tail.find(n).map(|p| (p, n.len())))
            .min_by_key(|&(p, len)| (p, std::cmp::Reverse(len)));
        let (n, strong) = match next {
            Some((0, len)) => (len, true),
            Some((pos, _)) => (pos, false),
            None => (tail.len(), false),
        };
        let mut text = RichText::new(&tail[..n]);
        if strong {
            text = text.strong().color(Palette::TEXT_TITLE);
        }
        text.append_to(
            &mut job,
            ui.style(),
            egui::FontSelection::Default,
            egui::Align::Center,
        );
        tail = &tail[n..];
    }
    let bg = if selected {
        Palette::ACCENT_SELECT
    } else if j % 2 == 0 {
        Palette::BG_ROW_ALT
    } else {
        Palette::BG_SURFACE
    };
    let row = egui::Frame::new()
        .fill(bg)
        .inner_margin(egui::Margin::symmetric(
            Space::ITEM.x as i8,
            Space::SM as i8,
        ))
        .corner_radius(theme::Radius::SMALL)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(
                    RichText::new(format!("{}", j + 1))
                        .color(Palette::ACCENT_BRAND)
                        .strong(),
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = Space::XS;
                    ui.add(egui::Label::new(job).wrap().selectable(false));
                    if let Some(t) = time {
                        muted(ui, t);
                    }
                });
            });
        })
        .response;
    if time.is_none() {
        return row;
    }
    let r = ui
        .interact(row.rect, row.id.with(("step", j)), Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &sentence));
    if r.hovered() {
        theme::paint_row_accent_bar(ui, r.rect, Palette::ACCENT_BRAND);
    }
    r
}
fn reorder<T>(list: &mut [T], from: usize, to: usize) {
    if from >= list.len() || to >= list.len() {
        return;
    }
    if from < to {
        list[from..=to].rotate_left(1)
    } else {
        list[to..=from].rotate_right(1)
    }
}
fn tile(ui: &mut Ui, i: usize, label: &str, desc: &str, selected: bool) -> egui::Response {
    use crate::shell::icons::{self, Icon};
    let icon = [
        Icon::GearPicker,
        Icon::Book,
        Icon::Performance,
        Icon::Combat,
        Icon::Account,
        Icon::Paw,
        Icon::Plugins,
        Icon::Refresh,
    ][i];
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 64.), Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let p = ui.painter_at(rect);
    let fill = if selected {
        Palette::ACCENT_SELECT
    } else if r.hovered() {
        Palette::BG_BUTTON_HOVER
    } else {
        Palette::BG_ROW_ALT
    };
    let border = if r.has_focus() || selected {
        Palette::ACCENT_BRAND
    } else {
        Palette::BORDER_STRONG
    };
    p.rect(
        rect,
        theme::Radius::CARD,
        fill,
        egui::Stroke::new(theme::Line::HAIRLINE, border),
        egui::StrokeKind::Inside,
    );
    icons::paint(
        &p,
        egui::Rect::from_center_size(rect.min + egui::vec2(19., 19.), egui::vec2(16., 16.)),
        icon,
        Palette::ACCENT_BRAND,
    );
    p.text(
        rect.min + egui::vec2(34., 19.),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(Type::BODY),
        Palette::TEXT_TITLE,
    );
    p.text(
        rect.min + egui::vec2(10., 44.),
        egui::Align2::LEFT_CENTER,
        desc,
        egui::FontId::proportional(Type::CAPTION),
        Palette::TEXT_MUTED,
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}
fn drag(ui: &mut Ui, label: &str, key: (usize, usize)) -> Option<usize> {
    let r = ui
        .add(egui::Label::new(RichText::new(label).strong()).sense(Sense::drag()))
        .on_hover_text("Drag to reorder");
    r.dnd_set_drag_payload(key);
    r.dnd_release_payload::<(usize, usize)>()
        .filter(|k| k.0 == key.0)
        .map(|k| k.1)
}
fn who(bot: &Bot) -> m::Character {
    let p = bot.player_snapshot();
    m::Character {
        level: p.level.max(1) as u32,
        member: p.logged_in && p.member,
    }
}
impl Maker {
    pub(super) fn back(&mut self) -> bool {
        if self.screen == Screen::Start {
            return false;
        }
        self.screen = if self.screen == Screen::Running && !self.routes.is_empty() {
            Screen::Plan
        } else {
            Screen::Start
        };
        self.preview = None;
        self.notice.clear();
        true
    }
    fn choose(&mut self, goal: m::Goal, bot: &Bot) {
        self.ask = None;
        self.notice.clear();
        if self.routes.len() >= 32 {
            self.notice = "A bot can hold up to 32 goals.".into();
            return;
        }
        let mut result = m::plan(goal.clone(), who(bot));
        if goal.kind == m::Kind::Class
            && goal.name != "Current class"
            && !bot
                .state
                .inventory_list()
                .iter()
                .any(|i| i.name.eq_ignore_ascii_case(&goal.name))
        {
            result = Err(format!("{} isn't in your bag.", goal.name))
        }
        match result {
            Ok(route) => {
                self.routes.push(route);
                self.edit = None;
                self.screen = Screen::Plan;
                self.query.clear();
                self.tile = None;
            }
            Err(why) => {
                let alternative = match goal.kind {
                    m::Kind::Boss => "Greenguard Dragon",
                    m::Kind::Daily => "Bad Reputation",
                    m::Kind::Reputation => "Evil rank 10",
                    m::Kind::Class => "Class rank 10",
                    _ if why.contains("group boss") || goal.name.contains("Doom") => "Void Aura",
                    m::Kind::Merge => "Assault Pack",
                    m::Kind::Quest => "Rattle Battle",
                    _ => "Bone Dust",
                };
                self.ask = Some(m::Ask {
                    question: format!("{why} Try this instead?"),
                    choices: m::read(alternative, None).into_iter().collect(),
                })
            }
        }
    }
    fn submit(&mut self, bot: &Bot) {
        // A share code pasted as a goal opens as the shared bot it is.
        if is_code(&self.query) {
            self.input = std::mem::take(&mut self.query);
            self.screen = Screen::Files;
            self.ask = None;
            return self.open(bot, std::path::Path::new(""));
        }
        match m::read(&self.query, self.tile.map(|i| m::TILES[i].0)) {
            Ok(g) => self.choose(g, bot),
            Err(a) => self.ask = Some(a),
        }
    }
    fn start(
        &mut self,
        ui: &mut Ui,
        bot: &Bot,
        lib: Option<&Library>,
        catalog: &Catalog,
        runs: &[RunRecord],
    ) -> Option<Action> {
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            heading(ui, "What do you want?");
            if ui
                .small_button("Templates")
                .on_hover_text("Open the older step-by-step questions")
                .clicked()
            {
                action = Some(Action::Templates)
            }
            if !self.routes.is_empty() && ui.link("Your bot").clicked() {
                self.screen = Screen::Plan
            }
        });
        let limit = if self.query.is_empty() || is_code(&self.query) { m::MAX_CODE } else { 240 };
        ui.horizontal(|ui| {
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Farm 10 blood gems...")
                    .char_limit(limit)
                    .desired_width((ui.available_width() - 125.).max(90.)),
            );
            if r.changed() {
                self.ask = None
            }
            if theme::primary_button(ui, "Make the bot", [115., Space::CONTROL_H]).clicked()
                || r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            {
                self.submit(bot)
            }
        });
        ui.small("Try “Level 40” or “Farm 10 blood gems then turn in the quest”.");
        if let Some(a) = &self.ask {
            let mut choice = None;
            theme::card(ui, "", |ui| {
                ui.label(&a.question);
                for g in &a.choices {
                    if ui.button(g.full_title()).clicked() {
                        choice = Some(g.clone())
                    }
                }
            });
            if let Some(g) = choice {
                self.choose(g, bot)
            }
        }
        let cols = if ui.available_width() > 620. { 4 } else { 2 };
        for (row, tiles) in m::TILES.chunks(cols).enumerate() {
            ui.columns(cols, |uis| {
                for (j, (_, label, desc, _)) in tiles.iter().enumerate() {
                    let i = row * cols + j;
                    let ui = &mut uis[j];
                    if tile(ui, i, label, desc, self.tile == Some(i)).clicked() {
                        self.tile = if self.tile == Some(i) { None } else { Some(i) };
                        self.ask = None
                    }
                }
            });
        }
        if let Some(i) = self.tile {
            ui.horizontal_wrapped(|ui| {
                for sample in m::TILES[i].3 {
                    if ui.button(*sample).clicked() {
                        self.query = sample.to_string();
                        self.submit(bot)
                    }
                }
            });
        }
        #[cfg(test)]
        if self.scroll_to == "ready" {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        heading(ui, "Ready bots");
        two(ui, |ui, i| {
            if i == 0 {
                ui.strong("Ours");
                for name in ["Void Aura", "Evil rank 10"] {
                    if list_entry(ui, name, &tested(runs, name), Some("Ours")) {
                        self.tile = None;
                        self.query = name.into();
                        self.submit(bot);
                    }
                }
            } else {
                ui.strong("Community");
                let query = self.query.to_lowercase();
                let mut seen = 0;
                if let Some(lib) = lib {
                    for (idx, e) in lib
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(idx, e)| {
                            !e.mine
                                && e.entry.runnable
                                && catalog.guides.get(*idx).is_some_and(|g| {
                                    g.recommendable() && g.title.to_lowercase().contains(&query)
                                })
                        })
                        .take(3)
                    {
                        let guide = &catalog.guides[idx];
                        if list_entry(
                            ui,
                            &guide.title,
                            &tested(runs, discovery::file_name(&e.entry)),
                            Some("Checked"),
                        ) {
                            action = Some(Action::Community(idx))
                        }
                        seen += 1;
                    }
                }
                if seen == 0 {
                    muted(ui, "No matching scripts here.")
                }
            }
        });
        #[cfg(test)]
        if self.scroll_to == "folders" {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        ui.horizontal_wrapped(|ui| {
            heading(ui, "My bots");
            let file = ui.link("Open a file").clicked();
            let paste = ui.link("Paste a share code").clicked();
            if file || paste {
                self.screen = Screen::Files;
                self.input.clear();
                self.notice.clear();
                self.preview = None;
            }
        });
        let mut folders = std::collections::BTreeMap::<&str, Vec<_>>::new();
        if let Some(lib) = lib {
            for e in lib.entries.iter().filter(|e| e.mine) {
                let path = e
                    .entry
                    .path
                    .strip_prefix(MY_SCRIPTS_DIR)
                    .unwrap_or(&e.entry.path)
                    .trim_start_matches('/');
                let folder = path.rsplit_once('/').map_or(MY_SCRIPTS_DIR, |(dir, _)| dir);
                folders.entry(folder).or_default().push(e);
            }
            for (folder, entries) in &folders {
                let names = entries
                    .iter()
                    .map(|e| e.entry.title.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.horizontal_top(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(18., 20.), Sense::hover());
                    crate::shell::icons::paint(
                        ui.painter(),
                        rect,
                        crate::shell::icons::Icon::Scripts,
                        Palette::ACCENT_BRAND,
                    );
                    ui.vertical(|ui| {
                        if list_entry(ui, folder, &names, None) {
                            self.folder = if self.folder.as_deref() == Some(*folder) {
                                None
                            } else {
                                Some(folder.to_string())
                            };
                        }
                    });
                });
                if self.folder.as_deref() == Some(*folder) {
                    for e in entries {
                        if ui.link(&e.entry.title).clicked() {
                            self.input = lib.file_path(&e.entry).to_string_lossy().into_owned();
                            self.screen = Screen::Files;
                            self.open(bot, &lib.root);
                        }
                    }
                }
            }
        }
        if folders.is_empty() {
            muted(ui, "Saved bots will appear here by goal.")
        }
        action
    }
    fn open(&mut self, bot: &Bot, root: &std::path::Path) {
        self.omissions.clear();
        self.own_old = false;
        let input = self.input.trim();
        let result = if is_code(input) {
            m::receive(input, who(bot))
        } else {
            let path = std::path::Path::new(input);
            self.own_old = path
                .canonicalize()
                .ok()
                .zip(root.join(MY_SCRIPTS_DIR).canonicalize().ok())
                .is_some_and(|(file, dir)| file.starts_with(dir));
            files::read_text_limited(path, 65536)
                .map_err(|e| format!("Cannot read this file. {e}"))
                .and_then(|raw| {
                    if ScriptFormat::of_my_file(path) == Some(ScriptFormat::Gbot) {
                        let old = m::legacy(&raw)?;
                        self.omissions = old.omitted;
                        Ok(old.chain)
                    } else {
                        m::import(&raw)
                    }
                })
        };
        self.preview = None;
        match result {
            Ok(c) => {
                self.preview = Some(c);
                self.notice.clear()
            }
            Err(e) => self.notice = format!("Didn't pass the check. {e}"),
        }
    }
    fn files(&mut self, ui: &mut Ui, bot: &Arc<Bot>, root: &std::path::Path) -> Option<Action> {
        heading(ui, "Files and shared bots");
        if self.preview.is_none() && self.notice.is_empty() {
            ui.label("Drop a .bqchain or .gbot file here, or paste a code or file path.");
            if ui
                .add(egui::TextEdit::singleline(&mut self.input).char_limit(m::MAX_CODE))
                .changed()
            {
                self.preview = None;
                self.notice.clear()
            }
            if let Some(path) =
                ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
            {
                self.input = path.to_string_lossy().into_owned();
                self.open(bot, root)
            }
            if ui.button("Show what it does").clicked() {
                self.open(bot, root)
            }
        } else if ui.link("Open another file or code").clicked() {
            self.preview = None;
            self.notice.clear();
            self.input.clear();
            self.omissions.clear();
            return None;
        }
        let mut action = None;
        let file_name = if is_code(&self.input) {
            "Shared bot"
        } else {
            std::path::Path::new(&self.input)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Bot file")
        };
        if let Some(c) = &self.preview {
            let mut consume = false;
            theme::card(ui, "", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(if file_name == "Shared bot" {
                        &c.name
                    } else {
                        file_name
                    });
                    tag(
                        ui,
                        if self.own_old {
                            "Passed the check"
                        } else {
                            "From someone else"
                        },
                    );
                });
                muted(
                    ui,
                    if self.own_old && file_name.to_ascii_lowercase().ends_with(".gbot") {
                        "Old bot file, opened as readable steps."
                    } else if self.own_old {
                        "Your saved bot. What it does, before anything runs"
                    } else {
                        "What it does, before anything runs"
                    },
                );
                for (i, s) in c.steps.iter().enumerate() {
                    step_row(
                        ui,
                        i,
                        s,
                        false,
                        None,
                        s.quest > 0 && c.steps.get(i + 1).is_none_or(|t| s.quest != t.quest),
                    );
                }
                if let Some(f) = &c.farm {
                    if f.passes > 1 {
                        ui.label(format!("{} rounds", f.passes));
                    }
                    for (i, s) in f.steps.iter().enumerate() {
                        step_row(
                            ui,
                            i + c.steps.len(),
                            s,
                            false,
                            None,
                            s.quest > 0 && f.steps.get(i + 1).is_none_or(|t| s.quest != t.quest),
                        );
                    }
                }
                if !self.omissions.is_empty() {
                    ui.label(RichText::new("Left out of this version").color(Palette::WARNING));
                    for item in &self.omissions {
                        ui.label(format!("• {item}"));
                    }
                }
                if let Some(s) = &c.settings {
                    if s.rest > 0 {
                        pair(ui, "Rest below", format!("{}% health", s.rest));
                    }
                    if s.pickup_all {
                        ui.label("Keep all drops");
                    }
                    if s.reconnect {
                        ui.label("Log back in after a disconnect");
                    }
                    if !s.skills.is_empty() {
                        ui.label(format!("Skill order {:?}", s.skills));
                    }
                    if !s.stop_at.is_empty() {
                        ui.label(format!("Stop at {}", s.stop_at));
                    }
                    for (_, name) in &s.boosts {
                        ui.label(format!("Use {name}"));
                    }
                }
                if let Some(filter) = &c.drops {
                    if !filter.keep.is_empty() {
                        pair(ui, "Keep", filter.keep.join(", "));
                    }
                    if !filter.reject.is_empty() {
                        pair(ui, "Skip", filter.reject.join(", "));
                    }
                    if filter.reject_others {
                        ui.label("Skip all other drops.");
                    }
                }
                ui.collapsing("All engine steps", |ui| {
                    for line in analyze_chain_text(&c.to_json()).steps {
                        ui.label(line);
                    }
                });
                ui.label("Never sells, deletes, trades or spends ACs");
                if !self.own_old {
                    muted(
                        ui,
                        "Check each gold purchase. Permission lasts for one run.",
                    )
                }
                ui.horizontal_wrapped(|ui| {
                    if theme::primary_button_enabled(
                        ui,
                        !bot.runner.is_running() && !skua::cs_running(bot),
                        if self.own_old {
                            "Just run it"
                        } else {
                            "Allow once"
                        },
                        [108., Space::CONTROL_H],
                    )
                    .clicked()
                    {
                        action = Some(Action::Start(c.clone(), true));
                        consume = true;
                    }
                    if self.own_old && ui.button("Edit as steps").clicked() {
                        action = Some(Action::Edit(c.clone()));
                        consume = true;
                    }
                    if !self.own_old && ui.button("Don't run").clicked() {
                        consume = true;
                    }
                });
            });
            if consume {
                self.preview = None;
                self.input.clear();
                self.omissions.clear();
            }
        } else if !self.notice.is_empty() {
            let mut use_ours = false;
            theme::card(ui, "", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(file_name);
                    tag(ui, "Didn't pass");
                });
                ui.label(&self.notice);
                ui.label("Never sells, deletes, trades or spends ACs");
                use_ours = ui.button("Use our Bone Dust bot instead").clicked();
            });
            if use_ours {
                self.tile = None;
                self.query = "Bone Dust".into();
                self.submit(bot)
            }
        }
        action
    }
    fn goals(&mut self, ui: &mut Ui, bot: &Bot) {
        let mut moving = None;
        let mut remove = None;
        let len = self.routes.len();
        for (i, r) in self.routes.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                theme::card(ui, "", |ui| {
                    ui.horizontal(|ui| {
                        if let Some(from) = drag(ui, &format!("::  {}", i + 1), (usize::MAX, i)) {
                            moving = Some((from, i))
                        }
                        let w = (ui.available_width() - 150.).max(65.);
                        ui.allocate_ui_with_layout(
                            egui::vec2(w, Space::CONTROL_H),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_width(w);
                                ui.add(egui::Label::new(egui::RichText::new(r.goal.title()).strong()).wrap());
                            },
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), Space::CONTROL_H),
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if ui.small_button("Remove").clicked() {
                                    remove = Some(i)
                                }
                                for (up, enabled, icon, tip) in [
                                    (
                                        false,
                                        i + 1 < len,
                                        crate::shell::icons::Icon::ChevronDown,
                                        "Move down",
                                    ),
                                    (true, i > 0, crate::shell::icons::Icon::ChevronUp, "Move up"),
                                ] {
                                    let b = ui
                                        .add_enabled(
                                            enabled,
                                            egui::Button::new("").min_size(egui::vec2(23., 22.)),
                                        )
                                        .on_hover_text(tip);
                                    crate::shell::icons::paint(
                                        ui.painter(),
                                        b.rect,
                                        icon,
                                        if enabled {
                                            Palette::TEXT_TITLE
                                        } else {
                                            Palette::TEXT_MUTED
                                        },
                                    );
                                    if b.clicked() {
                                        moving = Some((i, if up { i - 1 } else { i + 1 }));
                                    }
                                }
                            },
                        );
                    });
                    let mut moved = None;
                    ui.horizontal_wrapped(|ui| {
                        for (j, s) in r.steps.iter().enumerate() {
                            if j > 0 {
                                let (rect, _) =
                                    ui.allocate_exact_size(egui::vec2(14., 16.), Sense::hover());
                                ui.painter().arrow(
                                    rect.left_center(),
                                    egui::vec2(13., 0.),
                                    egui::Stroke::new(theme::Line::ICON, Palette::TEXT_MUTED),
                                );
                            }
                            let label = if let Some(a) = &s.action {
                                a.item()
                            } else if !s.item.is_empty() {
                                &s.item
                            } else {
                                &s.map
                            };
                            let b = ui.add(
                                egui::Button::new(label)
                                    .selected(self.edit == Some((i, j)))
                                    .sense(Sense::click_and_drag()),
                            );
                            b.dnd_set_drag_payload((i, j));
                            if let Some(k) = b.dnd_release_payload::<(usize, usize)>()
                                && k.0 == i
                            {
                                moved = Some((k.1, j))
                            }
                            if b.clicked() {
                                self.edit = Some((i, j))
                            }
                        }
                    });
                    for j in 0..r.steps.len() {
                        let s = &r.steps[j];
                        let p = bot.player_snapshot();
                        let minutes = if let Some(m::Until::Gold(goal)) = s.until
                            && p.logged_in
                            && !p.username.is_empty()
                            && !cfg!(test)
                        {
                            self.times
                                .with(
                                    &p.username,
                                    || grimlite_bot::aio::times::TimeBook::of_login(&p.username),
                                    |book| m::measured_gold_minutes(book, p.gold, goal),
                                )
                                .ok()
                                .flatten()
                        } else {
                            None
                        };
                        let time = minutes.map_or_else(
                            || "Time: not measured yet".into(),
                            |n| format!("Time: about {n} min (measured)"),
                        );
                        let row = step_row(
                            ui,
                            j,
                            s,
                            self.edit == Some((i, j)),
                            Some(&time),
                            s.quest > 0 && r.steps.get(j + 1).is_none_or(|t| t.quest != s.quest),
                        );
                        row.dnd_set_drag_payload((i, j));
                        if let Some(k) = row.dnd_release_payload::<(usize, usize)>()
                            && k.0 == i
                        {
                            moved = Some((k.1, j))
                        }
                        if row.clicked() {
                            self.edit = Some((i, j));
                        }
                        if self.edit != Some((i, j)) {
                            continue;
                        }
                        heading(ui, "Change this step");
                        if !r.alternatives.is_empty() {
                            let mut pick = None;
                            for (a, alt) in r.alternatives.iter().enumerate().take(5) {
                                if let Some(s) = alt.last()
                                    && ui.button(format!("Use {}", m::sentence(s))).clicked()
                                {
                                    pick = Some(a)
                                }
                            }
                            if let Some(a) = pick {
                                std::mem::swap(&mut r.steps, &mut r.alternatives[a]);
                                self.edit = None;
                                return;
                            }
                        }
                        let line = &mut r.steps[j];
                        if line.action.is_none() {
                            ui.horizontal(|ui| {
                                ui.label("Map");
                                ui.text_edit_singleline(&mut line.map);
                            });
                            for monster in &mut line.monsters {
                                ui.horizontal(|ui| {
                                    ui.label("Monster");
                                    ui.text_edit_singleline(monster);
                                });
                            }
                            if line.quest > 0 {
                                ui.horizontal(|ui| {
                                    ui.label("Quest");
                                    ui.add(
                                        egui::DragValue::new(&mut line.quest).range(1..=i32::MAX),
                                    );
                                });
                            }
                            if !line.item.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.label("How many");
                                    ui.add(egui::DragValue::new(&mut line.count).range(1..=100000));
                                });
                            }
                            let target = match &mut line.until {
                                Some(m::Until::Level(n)) => Some((n, 100)),
                                Some(m::Until::Gold(n)) => Some((n, 2_000_000_000)),
                                Some(m::Until::Reputation(_, n)) => Some((n, 10)),
                                Some(m::Until::Reward(_, n)) => Some((n, 100000)),
                                None if line.rank > 0 => Some((&mut line.rank, 10)),
                                _ => None,
                            };
                            if let Some((n, limit)) = target {
                                ui.horizontal(|ui| {
                                    ui.label("Stop at");
                                    ui.add(egui::DragValue::new(n).range(1..=limit));
                                });
                            }
                        } else {
                            ui.label(
                                "The shop sets the recipe. Change the goal to pick another item.",
                            );
                        }
                        if ui.button("Done").clicked() {
                            if let Some(n) = match line.until.as_ref() {
                                Some(m::Until::Level(n) | m::Until::Gold(n)) => Some(*n),
                                Some(m::Until::Reward(name, n) | m::Until::Reputation(name, n))
                                    if name == &r.goal.name =>
                                {
                                    Some(*n)
                                }
                                _ if line.rank > 0 => Some(line.rank),
                                _ if r.goal.kind == m::Kind::Item && line.item == r.goal.name => {
                                    Some(line.count)
                                }
                                _ => None,
                            } {
                                r.goal.count = n
                            }
                            self.edit = None
                        }
                    }
                    if let Some((from, to)) = moved {
                        reorder(&mut r.steps, from, to);
                        self.edit = None;
                    }
                })
            });
        }
        if let Some(i) = remove {
            self.routes.remove(i);
            self.edit = None
        }
        if let Some((from, to)) = moving {
            reorder(&mut self.routes, from, to);
            self.edit = None
        }
    }
    fn options(&mut self, ui: &mut Ui, bot: &Bot) {
        let s = &mut self.settings;
        ui.horizontal_wrapped(|ui| {
            ui.label("Room number");
            ui.add(egui::DragValue::new(&mut self.room).range(0..=99999));
            ui.small("0 joins a public room");
        });
        ui.horizontal(|ui| {
            ui.label("Rest below");
            ui.add(
                egui::DragValue::new(&mut s.rest)
                    .suffix("% health")
                    .range(0..=100),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Skill order");
            for (label, v) in [
                ("Class default", vec![]),
                ("1 2 3 4", vec![1, 2, 3, 4]),
                ("2 4 3 1", vec![2, 4, 3, 1]),
            ] {
                ui.selectable_value(&mut s.skills, v, label);
            }
        });
        let inv = bot.state.inventory_list();
        let boosts = inv
            .iter()
            .filter(|i| {
                i.category.eq_ignore_ascii_case("ServerUse")
                    && i.name.to_lowercase().contains("boost")
                    && i.id > 0
            })
            .map(|i| (i.id, i.name.clone()))
            .take(16)
            .collect::<Vec<_>>();
        let mut on = !s.boosts.is_empty();
        if ui
            .add_enabled(
                !boosts.is_empty(),
                egui::Checkbox::new(&mut on, "Use my boosts"),
            )
            .on_disabled_hover_text("No boosts in your bag.")
            .changed()
        {
            s.boosts = if on { boosts } else { vec![] }
        }
        for (_, name) in &s.boosts {
            ui.small(name);
        }
        ui.checkbox(&mut s.pickup_all, "Keep all drops");
        ui.horizontal(|ui| {
            ui.label("Skip drops");
            ui.add(
                egui::TextEdit::singleline(&mut self.skip).hint_text("Names separated by commas"),
            );
        });
        ui.checkbox(
            &mut self.wear_current,
            "Keep the class I wear instead of picking for this fight",
        );
        ui.horizontal(|ui| {
            ui.label("Equipment set");
            ui.add(
                egui::TextEdit::singleline(&mut self.gear).hint_text("Items, separated by commas"),
            );
        });
        ui.horizontal(|ui| {
            ui.label("Stop at");
            ui.add(
                egui::TextEdit::singleline(&mut s.stop_at)
                    .hint_text("21:30")
                    .char_limit(5)
                    .desired_width(70.),
            );
        });
        ui.checkbox(&mut s.reconnect, "Log back in after a disconnect");
        ui.strong("When something happens");
        ui.checkbox(&mut s.bank, "If my bag is full, bank spare AC-tagged gear");
        ui.checkbox(&mut s.retry, "If a hunt stalls, try another place once");
        let mut rest = s.rest > 0;
        if ui
            .checkbox(&mut rest, "If my health is low, rest before fighting")
            .changed()
        {
            s.rest = if rest { 40 } else { 0 }
        }
    }
    fn chain(&self, bot: &Bot) -> Result<QuestChain, String> {
        let first = self.routes.first().ok_or("Add a goal to start.")?;
        let mut lines = vec![];
        if !self.wear_current
            && !self.routes.iter().any(|r| r.goal.kind == m::Kind::Class)
            && let Some(item) = m::class_for(
                bot,
                self.routes.iter().any(|r| r.goal.kind == m::Kind::Boss),
            )
            && item != bot.player_snapshot().class_name
        {
            let mut wear = ChainStep::new(0, "");
            wear.action = Some(ChainAction::Wear { item });
            lines.push(wear);
        }
        for item in self
            .gear
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !bot
                .state
                .inventory_list()
                .iter()
                .any(|i| i.name.eq_ignore_ascii_case(item))
            {
                return Err(format!("{item} isn't in your bag."));
            }
            let mut s = ChainStep::new(0, "");
            s.action = Some(ChainAction::Wear { item: item.into() });
            lines.push(s)
        }
        for route in &self.routes {
            for line in &route.steps {
                let mut line = line.clone();
                if self.room > 0 && !line.map.is_empty() {
                    line.map = format!(
                        "{}-{}",
                        line.map.split('-').next().unwrap_or_default(),
                        self.room
                    )
                }
                lines.push(line)
            }
        }
        let name = match self.routes.len() {
            0 | 1 => first.goal.title(),
            n => format!("{} and {} more", first.goal.title(), n - 1),
        };
        let mut c = m::build(&name, lines, self.settings.clone())?;
        if self.routes.len() == 1 && first.goal.name.starts_with("Story to ") {
            c.steps = c.farm.take().unwrap().steps;
        }
        let reject: Vec<String> = self
            .skip
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        if !reject.is_empty() {
            c.drops = Some(grimlite_bot::drop_filter::DropFilter {
                keep: vec![],
                reject,
                reject_others: false,
            })
        }
        if self.settings.bank
            && let Some(s) = m::banking(
                &c,
                &bot.state.inventory_list(),
                bot.player_snapshot().bag_slots,
            )
        {
            c.steps.insert(0, s)
        }
        Ok(c)
    }
    fn plan(&mut self, ui: &mut Ui, bot: &Arc<Bot>) -> Option<Action> {
        ui.spacing_mut().item_spacing.y = Space::XS;
        ui.horizontal_wrapped(|ui|{
            heading(ui,"Your bot");
            if ui.button("Add a goal").clicked(){self.screen=Screen::Start;self.notice.clear()}
            if ui.small_button("New bot").on_hover_text("Put this plan aside and start with no goals").clicked(){
                let active=self.active.take();*self=Self::default();self.active=active
            }
            ui.label("?").on_hover_text("Drag the dotted handles to reorder. Click a step or a box to change it. A merge uses the parts you gathered.");
        });
        self.goals(ui, bot);
        #[cfg(test)]
        if self.scroll_to == "options" {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        egui::CollapsingHeader::new("More options")
            .default_open(self.show_options)
            .show(ui, |ui| self.options(ui, bot));
        let c = match self.chain(bot) {
            Ok(c) => c,
            Err(e) => {
                note(ui, &e);
                return None;
            }
        };
        let json = c.to_json();
        if json != self.checked {
            if !self.checked.is_empty() {
                self.notice = "Plan changed. Check the new steps.".into()
            }
            self.checked.clear();
            self.code.clear()
        }
        if json != self.allowed {
            self.allowed.clear()
        }
        let mut action = None;
        let actions: Vec<_> = c
            .steps
            .iter()
            .chain(c.farm.iter().flat_map(|f| &f.steps))
            .filter_map(|s| s.action.as_ref())
            .collect();
        let purchases: Vec<_> = actions
            .iter()
            .filter_map(|a| a.listed())
            .filter(|b| b.shop.is_some())
            .collect();
        let buys = !purchases.is_empty();
        let total = purchases.iter().try_fold(0u64, |sum, b| {
            sum.checked_add(b.price?.checked_mul(u64::from(b.count?))?)
        });
        two(ui, |ui, idx| {
            if idx == 0 {
                theme::card(ui, "Before it starts", |ui| {
                    let p = bot.player_snapshot();
                    let picked = if !self.wear_current
                        && !self.routes.iter().any(|r| r.goal.kind == m::Kind::Class)
                    {
                        m::class_for(
                            bot,
                            self.routes.iter().any(|r| r.goal.kind == m::Kind::Boss),
                        )
                    } else {
                        None
                    };
                    let class = picked.as_deref().unwrap_or(if p.class_name.is_empty() {
                        "The one I wear"
                    } else {
                        &p.class_name
                    });
                    pair(ui, "Class", class);
                    pair(ui, "When it finishes", "Stops and tells you");
                    pair(ui, "Time", "Shown on steps with measurements");
                    for a in actions.iter().filter(|a| a.shop().is_none()) {
                        pair(ui, "Equipment or bank", a.describe());
                    }
                });
            } else {
                theme::card(ui, "Items and gold", |ui| {
                    if !buys {
                        pair(ui, "Buys with gold", "Nothing");
                    }
                    for b in &purchases {
                        pair(
                            ui,
                            "Buys with gold",
                            format!(
                                "{} × {} · shop {} · {}",
                                b.count.unwrap_or(1),
                                b.item,
                                b.shop.unwrap_or_default(),
                                b.price.map_or_else(
                                    || "price unknown".into(),
                                    |p| format!("{p} gold each")
                                )
                            ),
                        );
                    }
                    if buys && let Some(sum) = total {
                        pair(ui, "Total gold", format!("Up to {sum}"));
                    }
                    pair(ui, "ACs", "Never spent");
                    pair(ui, "Selling, deleting", "Never");
                    pair(
                        ui,
                        "Bag full",
                        if self.settings.bank {
                            "Bank spare AC-tagged gear before starting"
                        } else {
                            "Stop and tell me"
                        },
                    );
                    if buys
                        && self.allowed.is_empty()
                        && ui.button("Allow these buys for this bot").clicked()
                    {
                        self.allowed = json.clone()
                    }
                    if buys && !self.allowed.is_empty() {
                        ui.label("Gold purchases allowed for this plan.");
                    }
                });
            }
        });
        let ready = !self.checked.is_empty() && !bot.runner.is_running() && !skua::cs_running(bot);
        let wide = ui.available_width() >= 420.;
        let can_save = !self.checked.is_empty() && (!buys || !self.allowed.is_empty());
        let can_share = !self.checked.is_empty();
        let mut controls = |ui: &mut Ui| {
            if ui.button("Check").clicked() {
                match self
                    .routes
                    .iter()
                    .try_for_each(|r| m::check_route(r, who(bot)))
                    .and_then(|()| m::review(&c))
                {
                    Ok(()) => {
                        self.checked = json.clone();
                        self.notice = "Check passed. Test one round without purchases.".into()
                    }
                    Err(e) => self.notice = e,
                }
            }
            if ui
                .add_enabled(ready, egui::Button::new("Test one round"))
                .clicked()
            {
                match m::round(&c) {
                    Ok(test) => action = Some(Action::Start(test, false)),
                    Err(e) => self.notice = e,
                }
            }
            if theme::primary_button_enabled(
                ui,
                ready && (!buys || !self.allowed.is_empty()),
                "Start",
                [75., Space::CONTROL_H],
            )
            .clicked()
            {
                action = Some(Action::Start(c.clone(), false))
            }
        };
        let mut save = false;
        let mut share = false;
        let mut right = |ui: &mut Ui| {
            ui.add_space((ui.available_width() - 130.).max(0.));
            save = ui
                .add_enabled(can_save, egui::Button::new("Save"))
                .clicked();
            share = ui
                .add_enabled(can_share, egui::Button::new("Share"))
                .clicked();
        };
        if wide {
            ui.horizontal(|ui| {
                controls(ui);
                right(ui);
            });
        } else {
            ui.horizontal_wrapped(|ui| controls(ui));
            ui.horizontal(right);
        }
        if save {
            action = Some(Action::Save(c.clone()));
        }
        if share {
            match m::share(&c, &self.routes[0].goal, who(bot)) {
                Ok(code) => self.code = code,
                Err(e) => self.notice = e,
            }
        }
        if !self.code.is_empty() {
            ui.label("Whoever opens it sees the plan and allows it once.");
            ui.horizontal_top(|ui| {
                let width = (ui.available_width() - 104.).max(80.);
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    &self.code,
                    0.,
                    egui::TextFormat::simple(
                        egui::FontId::monospace(Type::CAPTION),
                        Palette::TEXT_TITLE,
                    ),
                );
                job.wrap = egui::text::TextWrapping {
                    max_width: width,
                    max_rows: 3,
                    break_anywhere: true,
                    ..Default::default()
                };
                let galley = ui.painter().layout_job(job);
                egui::Frame::new()
                    .fill(Palette::BG_ROW_ALT)
                    .inner_margin(Space::SM as i8)
                    .corner_radius(theme::Radius::SMALL)
                    .show(ui, |ui| {
                        ui.set_width(width);
                        let (r, _) = ui.allocate_exact_size(
                            egui::vec2(width, galley.size().y),
                            Sense::hover(),
                        );
                        ui.painter_at(r).galley(r.min, galley, Palette::TEXT_TITLE);
                    });
                if ui.button("Copy code").clicked() {
                    ui.ctx().copy_text(self.code.clone());
                    self.notice = "Full code copied.".into();
                }
            });
            if ui
                .add_enabled(
                    !buys || !self.allowed.is_empty(),
                    egui::Button::new("Save as a file"),
                )
                .clicked()
            {
                action = Some(Action::Save(c.clone()))
            }
        }
        action
    }
    fn running(&mut self, ui: &mut Ui, bot: &Arc<Bot>) -> Option<Action> {
        let p = bot.progress.snapshot();
        let Some(c) = self
            .active
            .as_ref()
            .map(|a| &a.chain)
            .or_else(|| self.report.as_ref().map(|r| &r.0))
        else {
            muted(ui, "No run to show.");
            return None;
        };
        let done = self.report.as_ref().map(|r| &r.1);
        let live = done.is_none() && p.running && p.script == c.name;
        let steps = c
            .steps
            .iter()
            .chain(c.farm.iter().flat_map(|f| &f.steps))
            .collect::<Vec<_>>();
        let index = p.line.and_then(|line| line.checked_sub(1)).map(|i| {
            i + if p.section == Some(grimlite_bot::progress::Section::Farm) {
                c.steps.len()
            } else {
                0
            }
        });
        if live {
            if steps
                .iter()
                .any(|s| matches!(s.until, Some(m::Until::Reputation(..))))
            {
                self.ranks.poll(bot);
            }
            self.counts = counts(c, bot, &self.ranks);
        }
        theme::card(
            ui,
            if done.is_some() {
                "Run report"
            } else if live {
                "Running"
            } else {
                "Waiting to start"
            },
            |ui| {
                ui.strong(&c.name);
                let finished = done.is_some_and(|r| {
                    r.outcome == grimlite_bot::engine::run_record::RunOutcome::Finished
                });
                let passes = c.farm.as_ref().map_or(1, |f| f.passes as usize);
                let farm_len = c.farm.as_ref().map_or(0, |f| f.steps.len());
                let total = c.steps.len() + farm_len * passes;
                let prior = if p.section == Some(grimlite_bot::progress::Section::Farm) {
                    p.pass.unwrap_or(1).saturating_sub(1) as usize * farm_len
                } else {
                    0
                };
                if finished || live && index.is_some_and(|i| i < steps.len()) && total > 0 {
                    let frac = if finished {
                        1.
                    } else {
                        let i = index.unwrap_or_default();
                        ((prior + i) as f64 + partial_step(steps[i], &self.counts)) / total as f64
                    }
                    .clamp(0., 1.);
                    ui.strong(format!("{}% of the plan done",(frac*100.).floor() as usize))
                        .on_hover_text("Each step counts equally. A step with a known count includes the part already collected.");
                    let frac = frac as f32;
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .fill(Palette::ACCENT_BRAND)
                            .desired_height(9.),
                    );
                } else if done.is_none() {
                    muted(ui, "Progress not known yet");
                }
                if let Some(r) = done {
                    pair(ui, "Result", if finished { "Finished" } else { "Stopped" });
                    if !r.reason.is_empty() {
                        ui.label(&r.reason);
                    }
                    pair(ui, "Run time", run::clock(r.duration_s));
                    pair(
                        ui,
                        "Run totals",
                        format!("{} · {}", super::run::plural(r.totals.kills, "kill"), super::run::plural(r.totals.drops, "drop")),
                    );
                } else {
                    if let Some(ms) = self
                        .active
                        .as_ref()
                        .and_then(|a| a.id.as_ref())
                        .and_then(|id| id.split('-').next()?.parse::<u64>().ok())
                    {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default();
                        pair(
                            ui,
                            "Time so far",
                            run::clock(
                                now.saturating_sub(std::time::Duration::from_millis(ms))
                                    .as_secs(),
                            ),
                        );
                    }
                    muted(ui, "Time left not known");
                }
                for count in &self.counts {
                    pair(
                        ui,
                        &count.label,
                        format!(
                            "{} / {}",
                            count.have.map_or_else(|| "?".into(), |v| v.to_string()),
                            count.need
                        ),
                    );
                    if let Some(have) = count.have {
                        ui.add(
                            egui::ProgressBar::new((have as f32 / count.need as f32).min(1.))
                                .fill(Palette::SUCCESS_DIM)
                                .desired_height(7.),
                        );
                    } else {
                        let (r, resp) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 7.),
                            Sense::hover(),
                        );
                        ui.painter()
                            .rect_filled(r, theme::Radius::SMALL, Palette::BG_INPUT);
                        resp.on_hover_text("Count not known yet");
                    }
                }
                if live && p.deaths >= 3 {
                    let kills = bot.runner.runs().current().map_or(0, |r| r.kills_so_far(bot));
                    pair(ui, "Deaths", p.deaths.to_string());
                    if kills == 0 {
                        ui.label("No kills yet. The monster looks too strong for this class and gear.");
                    }
                }
                if live {
                    ui.separator();
                    pair(
                        ui,
                        "Now",
                        index
                            .and_then(|i| steps.get(i))
                            .map_or_else(|| p.detail.clone(), |s| current_step(s)),
                    );
                    pair(
                        ui,
                        "Next",
                        index.and_then(|i| steps.get(i + 1)).map_or_else(
                            || {
                                if index.is_none() {
                                    "Waiting for the first step".into()
                                } else {
                                    "Finish and tell you".into()
                                }
                            },
                            |s| current_step(s),
                        ),
                    );
                }
            },
        );
        if !self.moved.is_empty() {
            note(ui, &self.moved);
        }
        None
    }
    fn run_buttons(&mut self, ui: &mut Ui, bot: &Arc<Bot>) -> Option<Action> {
        let mut action = None;
        let progress = bot.progress.snapshot();
        let live = self
            .active
            .as_ref()
            .is_some_and(|a| progress.running && progress.script == a.chain.name);
        ui.horizontal_wrapped(|ui| {
            if let Some((c, _, foreign)) = &self.report {
                if theme::primary_button_enabled(
                    ui,
                    !bot.runner.is_running(),
                    "Run again",
                    [110., Space::CONTROL_H],
                )
                .clicked()
                {
                    if *foreign {
                        self.screen = Screen::Files;
                        self.preview = Some(c.clone());
                        self.input = c.name.clone();
                        self.own_old = false;
                        self.notice.clear();
                    } else {
                        action = Some(Action::Start(c.clone(), false));
                    }
                }
            } else if theme::primary_button_enabled(ui, live, "Stop", [84., Space::CONTROL_H])
                .clicked()
            {
                bot.stop_bot();
            }
            if ui.link("Show the full log").clicked() {
                action = Some(Action::Logs);
            }
        });
        action
    }
    pub(super) fn follows_run(&self) -> bool {
        self.screen == Screen::Running && self.active.is_some()
    }
}
fn save(root: &std::path::Path, folder: &str, c: &QuestChain) -> Result<PathBuf, String> {
    let dir = root.join(MY_SCRIPTS_DIR).join(folder);
    for path in [root.join(MY_SCRIPTS_DIR), dir.clone()] {
        if path.is_symlink() {
            return Err("Choose a real folder for your bots.".into());
        }
        std::fs::create_dir_all(&path).map_err(|e| e.to_string())?;
        files::real_path_inside(root, &path).ok_or("The folder leaves the library.")?;
    }
    let stem = safe_file_stem(&c.name);
    let raw = c.to_json();
    for i in 1..1000 {
        let path = dir.join(if i == 1 {
            format!("{stem}.bqchain")
        } else {
            format!("{stem} ({i}).bqchain")
        });
        match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(raw.as_bytes()).map_err(|e| e.to_string())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if files::read_text_limited(&path, 65536).ok().as_ref() == Some(&raw) {
                    return Ok(path);
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Too many copies with that name.".into())
}
impl ScriptsWindow {
    pub(super) fn maker_page(&mut self, ui: &mut Ui) {
        let bot = &self.bot;
        let maker = &mut self.farm.maker;
        let lib = if let LoadState::Ready(l) = &self.load {
            Some(l.as_ref())
        } else {
            None
        };
        let mut action = None;
        let running = maker.screen == Screen::Running;
        let body_height = if running {
            (ui.available_height() - Space::CONTROL_H - Space::MD).max(50.)
        } else {
            ui.available_height()
        };
        ScrollArea::vertical()
            .max_height(body_height)
            .id_salt(format!("maker-{:?}", maker.screen))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                action = match maker.screen {
                    Screen::Start => maker.start(
                        ui,
                        bot,
                        lib,
                        &self.browser.catalog,
                        &self.farm.evidence.runs,
                    ),
                    Screen::Plan => maker.plan(ui, bot),
                    Screen::Files => maker.files(ui, bot, &self.root),
                    Screen::Running => maker.running(ui, bot),
                };
                if !maker.notice.is_empty() && maker.screen != Screen::Files {
                    ui.label(&maker.notice);
                }
                #[cfg(test)]
                if maker.scroll_to == "share" || maker.scroll_to == "review" {
                    ui.scroll_to_cursor(Some(egui::Align::Max));
                }
                ui.separator();
                ui.collapsing("Advanced", |ui| {
                    if ui.button("Old Bot Manager").clicked() {
                        action = Some(Action::Advanced)
                    }
                });
                ui.small("Game facts from the AQW Wiki · CC BY-SA 3.0")
                    .on_hover_text("aqwwiki.wikidot.com");
            });
        if running && action.is_none() {
            action = maker.run_buttons(ui, bot);
        }
        match action {
            Some(Action::Edit(c)) => self.chain_editor.open_chain(&c, None, Vec::new()),
            Some(Action::Templates) => {
                self.farm.page = Page::Make;
            }
            Some(Action::Advanced) => self.farm.go(Page::Steps),
            Some(Action::Logs) => self.farm.link = Some(Link::Logs),
            Some(Action::Community(i)) => self.open_entry(i),
            Some(Action::Save(c)) => self.maker_use(ui.ctx(), c, false, false),
            Some(Action::Start(c, foreign)) => self.maker_use(ui.ctx(), c, true, foreign),
            None => {}
        }
    }
    fn maker_use(&mut self, ctx: &Context, c: QuestChain, start: bool, foreign: bool) {
        if let Some(s) = &c.settings
            && !s.boosts.is_empty()
        {
            let inv = self.bot.state.inventory_list();
            if s.boosts.iter().any(|(id, name)| {
                !inv.iter().any(|i| {
                    i.category.eq_ignore_ascii_case("ServerUse") && i.id == *id && i.name == *name
                })
            }) {
                self.farm.maker.notice =
                    "A listed boost is missing or does not match your bag.".into();
                return;
            }
        }
        if let Err(e) = m::review(&c) {
            self.farm.maker.notice = e;
            return;
        }
        let raw = c.to_json();
        let folder = self
            .farm
            .maker
            .routes
            .first()
            .map_or("Items", |r| r.goal.folder());
        let transient = foreign || start && c.name.starts_with("Test ");
        let path = if transient {
            self.root
                .join(format!("shared-{}.bqchain", sha256_hex(raw.as_bytes())))
        } else {
            match save(&self.root, folder, &c) {
                Err(e) => {
                    self.farm.maker.notice = e;
                    return;
                }
                Ok(path) => {
                    self.farm.maker.notice = format!(
                        "Saved {} in {folder}.",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                    self.record_chain_saved(&path, &raw);
                    self.start_load(ctx);
                    path
                }
            }
        };
        if start {
            let maker = &mut self.farm.maker;
            maker.notice.clear();
            maker.screen = Screen::Running;
            let deadline = c.settings.as_ref().and_then(|s| s.deadline().ok());
            let fallback = if !foreign
                && c.settings.as_ref().is_some_and(|s| s.retry)
                && maker.routes.len() == 1
            {
                maker.routes[0].alternatives.first().and_then(|lines| {
                    let mut alt = c.clone();
                    alt.settings.as_mut()?.retry = false;
                    let farm = &mut alt.farm.as_mut()?.steps;
                    let start = farm.len().checked_sub(maker.routes[0].steps.len())?;
                    if farm[start..]
                        .iter()
                        .any(|s| s.action.as_ref().is_some_and(|a| a.shop().is_some()))
                    {
                        return None;
                    }
                    farm.truncate(start);
                    farm.extend(lines.clone());
                    for s in &mut farm[start..] {
                        if maker.room > 0 && !s.map.is_empty() {
                            s.map = format!("{}-{}", s.map, maker.room)
                        }
                    }
                    m::review(&alt).ok()?;
                    Some(alt)
                })
            } else {
                None
            };
            self.farm.started =
                (!transient).then(|| (c.name.clone(), path.clone(), ScriptFormat::Chain));
            maker.report = None;
            maker.moved.clear();
            maker.ranks = Default::default();
            maker.counts.clear();
            maker.active = Some(Active {
                foreign,
                chain: c.clone(),
                deadline,
                id: None,
                fallback,
            });
            self.begin_checked_text(c.name, path, raw, true)
        }
    }
    pub(super) fn maker_watch(&mut self, ctx: &Context) {
        let Some(a) = &mut self.farm.maker.active else {
            return;
        };
        if let Some(run) = self.bot.runner.runs().current() {
            if a.id.is_none()
                && self
                    .bot
                    .runner
                    .plan()
                    .is_some_and(|p| p.name == a.chain.name)
            {
                let expected =
                    ScriptFormat::Chain.approval_key(&sha256_hex(a.chain.to_json().as_bytes()));
                if matches!(self.bot.runner.provenance(),gate::Provenance::Chain{source_sha256:Some(key)} if key==expected)
                {
                    a.id = Some(run.run_id.clone())
                }
            }
            if a.id.as_ref() == Some(&run.run_id)
                && let Some(stop) = a.deadline
            {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
                if std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
                    >= stop as u64
                {
                    self.bot.stop_bot_because(
                        grimlite_bot::engine::run_record::RunOutcome::StoppedByRule,
                        "The stop time you set came.",
                    );
                    a.deadline = None
                }
            }
        }
    }
    pub(super) fn maker_ended(&mut self, r: &RunRecord) {
        use grimlite_bot::engine::run_record::RunOutcome;
        let maker = &mut self.farm.maker;
        if !maker
            .active
            .as_ref()
            .is_some_and(|a| a.id.as_ref() == Some(&r.run_id))
        {
            return;
        }
        let a = maker.active.take().unwrap();
        maker.notice.clear();
        if self.bot.player_snapshot().logged_in {
            maker.counts = counts(&a.chain, &self.bot, &maker.ranks);
        }
        if r.outcome == RunOutcome::Finished {
            settle(&mut maker.counts, &a.chain);
        }
        maker.report = Some((a.chain.clone(), r.clone(), a.foreign));
        if (matches!(r.outcome, RunOutcome::StallGaveUp | RunOutcome::DataProblem)
            || r.outcome == RunOutcome::StoppedByRule
                && (r.reason.contains("did not finish within")
                    || r.reason.contains("made no progress for")))
            && let Some(alt) = a.fallback
            && let Some(ctx) = self.last_ctx.clone()
            && !self.bot.runner.is_running()
        {
            let place = |c: &QuestChain| {
                c.farm
                    .iter()
                    .flat_map(|f| &f.steps)
                    .find(|s| !s.map.is_empty())
                    .map(|s| format!("/join {}", s.map))
                    .unwrap_or_else(|| "the previous spot".into())
            };
            let moved = format!(
                "Moved. {} stalled, so the bot went to {}. If it stalls again, it stops and tells you.",
                place(&a.chain),
                place(&alt)
            );
            self.maker_use(&ctx, alt, true, false);
            self.farm.maker.moved = moved;
        }
    }
}

#[cfg(test)]
impl ScriptsWindow {
    pub(crate) fn fixture_maker(&mut self, screen: &str) {
        self.farm.go(Page::Maker);
        let maker = &mut self.farm.maker;
        maker.scroll_to = screen.into();
        if screen == "start" || screen == "ready" || screen == "folders" {
            return;
        }
        maker.query = if screen == "question" {
            "Farm 10 blood gems then turn in the quest"
        } else {
            "Merge Assault Pack"
        }
        .into();
        maker.submit(&self.bot);
        if screen == "question" {
            return;
        }
        let c = maker.chain(&self.bot).unwrap();
        match screen {
            "review" => {
                maker.checked = c.to_json();
                maker.allowed = c.to_json();
            }
            "edit" => maker.edit = Some((0, 0)),
            "files" | "files-shared" => {
                maker.input = m::encode(&c).unwrap();
                maker.screen = Screen::Files;
                maker.preview = Some(c)
            }
            "files-passed" => {
                maker.screen = Screen::Files;
                maker.input = "Bone Dust.gbot".into();
                maker.own_old = true;
                let mut line = ChainStep::new(0, "battleunderb");
                line.monsters.push("Skeleton Warrior".into());
                line.item = "Bone Dust".into();
                line.count = 10;
                maker.preview =
                    Some(m::build("Bone Dust", vec![line], Default::default()).unwrap());
                maker.omissions = vec!["Wait between skills".into(), "Equipment set".into()];
            }
            "files-refused" => {
                maker.screen = Screen::Files;
                maker.input = "Old hunt.gbot".into();
                maker.notice = "The file accepts a quest without turning it in.".into();
            }
            "report" => {
                maker.screen = Screen::Running;
                maker.counts = vec![Count {
                    label: "Assault Pack".into(),
                    have: Some(1),
                    need: 1,
                }];
                maker.report = Some((
                    c,
                    super::tests::record(2, "Assault Pack", "finished", "All steps finished."),
                    false,
                ));
            }
            "running" => {
                self.bot
                    .state
                    .inventory
                    .write()
                    .push(grimlite_bot::state::SimpleItem {
                        name: c.farm.as_ref().unwrap().steps[0].item.clone(),
                        qty: 1,
                        ..Default::default()
                    });
                let compiled = c.compile().unwrap();
                self.bot.progress.start(
                    &c.name,
                    compiled.config.commands.len(),
                    Some(Arc::new(compiled.plan.clone())),
                    std::time::Instant::now(),
                );
                let idx = compiled.plan.entry(0).map(|_| 0);
                if let Some(i) =
                    idx.or_else(|| compiled.plan.entries.iter().position(Option::is_some))
                {
                    self.bot.progress.enter(
                        i,
                        &compiled.config.commands[i],
                        std::time::Instant::now(),
                    );
                }
                maker.screen = Screen::Running;
                maker.active = Some(Active {
                    chain: c,
                    id: None,
                    deadline: None,
                    fallback: None,
                    foreign: false,
                })
            }
            "options" => {
                maker.show_options = true;
                maker.settings.rest = 40;
                maker.room = 1234;
                maker.edit = None;
            }
            "share" => {
                maker.checked = c.to_json();
                maker.code = m::encode(&c).unwrap()
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maker_progress_and_dates_need_evidence() {
        let mut s = ChainStep::new(0, "battleunderb");
        s.item = "Bone Dust".into();
        s.count = 10;
        assert_eq!(partial_step(&s, &[]), 0.);
        assert_eq!(
            partial_step(
                &s,
                &[Count {
                    label: "Bone Dust".into(),
                    have: Some(6),
                    need: 10
                }]
            ),
            0.6
        );
        let failed = super::super::tests::record(1, "Bone Dust", "error", "Stopped");
        assert_eq!(tested(&[failed], "Bone Dust"), "Not measured");
        let passed = super::super::tests::record(2, "Bone Dust", "finished", "Done");
        let date = passed.ended_at[..10].to_owned();
        assert_eq!(tested(&[passed], "Bone Dust"), format!("Tested {date}"));
    }
    #[test]
    fn maker_counts_use_inventory_player_and_seen_ranks() {
        let bot = Bot::new();
        let mut p = bot.player_snapshot();
        p.logged_in = true;
        p.gold = 2600;
        p.level = 32;
        p.class_rank = 4;
        bot.state.update_player(p);
        bot.state
            .inventory
            .write()
            .push(grimlite_bot::state::SimpleItem {
                name: "Bone Dust".into(),
                qty: 7,
                ..Default::default()
            });
        let mut maker = Maker::default();
        for name in [
            "Farm 10 Bone Dust",
            "Level 40",
            "Earn 5000 gold",
            "Evil rank 10",
            "Class rank 9",
        ] {
            maker.query = name.into();
            maker.submit(&bot);
        }
        let c = maker.chain(&bot).unwrap();
        let mut ranks = RankReadings::default();
        assert!(
            counts(&c, &bot, &ranks)
                .iter()
                .any(|r| r.label == "Evil rank" && r.have.is_none())
        );
        ranks.seen.push(grimlite_bot::aio::scan::OwnedReputation {
            id: None,
            name: "Evil".into(),
            rank: 6,
        });
        let got = counts(&c, &bot, &ranks);
        for (label, have, need) in [
            ("Bone Dust", 7, 10),
            ("Level", 32, 40),
            ("Gold", 2600, 5000),
            ("Evil rank", 6, 10),
            ("Class rank", 4, 9),
        ] {
            assert!(
                got.contains(&Count {
                    label: label.into(),
                    have: Some(have),
                    need
                }),
                "{got:?}"
            );
        }
    }
    /// Live, 20261226: a finished run read "Evil rank 1 / 2" and "Youthanize 0 / 1".
    #[test]
    fn a_finished_run_does_not_show_old_ranks_or_handed_in_parts() {
        let bot = Bot::new();
        let mut maker = Maker::default();
        maker.query = "Evil rank 2".into();
        maker.submit(&bot);
        let c = maker.chain(&bot).unwrap();
        let part = c.steps.iter().chain(c.farm.iter().flat_map(|f| &f.steps)).find(|s| s.quest > 0 && !s.item.is_empty()).unwrap();
        let mut got = vec![
            Count { label: part.item.clone(), have: Some(0), need: part.count },
            Count { label: "Evil rank".into(), have: Some(1), need: 2 },
        ];
        settle(&mut got, &c);
        assert_eq!(got, [Count { label: "Evil rank".into(), have: Some(2), need: 2 }]);
    }
    /// Live, 20261226: a bot saved here opened as "From someone else", with no way to edit it.
    #[test]
    fn a_bot_saved_here_opens_as_my_own_and_one_from_elsewhere_does_not() {
        let bot = Bot::new();
        let root = std::env::temp_dir().join(format!("bq-own-{}", std::process::id()));
        let mine = root.join(MY_SCRIPTS_DIR).join("Items");
        std::fs::create_dir_all(&mine).unwrap();
        let mut maker = Maker::default();
        maker.query = "Bone Dust".into();
        maker.submit(&bot);
        let raw = maker.chain(&bot).unwrap().to_json();
        for (path, own) in [(mine.join("a.bqchain"), true), (root.join("b.bqchain"), false)] {
            std::fs::write(&path, &raw).unwrap();
            maker.input = path.to_string_lossy().into_owned();
            maker.open(&bot, &root);
            assert!(maker.preview.is_some(), "{}", maker.notice);
            assert_eq!(maker.own_old, own, "{}", path.display());
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn a_share_code_in_the_goal_box_opens_the_shared_bot() {
        let bot = Bot::new();
        let mut maker = Maker::default();
        for goal in ["Bone Dust", "Level 40"] {
            maker.query = goal.into();
            maker.submit(&bot);
        }
        let c = maker.chain(&bot).unwrap();
        assert_eq!(c.name, "Bone Dust and 1 more");
        let code = m::encode(&c).unwrap();
        let mut maker = Maker::default();
        maker.query = format!(" {code}");
        maker.submit(&bot);
        assert!(maker.screen == Screen::Files && maker.ask.is_none(), "{}", maker.notice);
        assert_eq!(maker.preview.unwrap().name, c.name);
    }
    #[test]
    fn skip_drops_ignores_blank_names() {
        let bot = Bot::new();
        let mut maker = Maker::default();
        maker.query = "Bone Dust".into();
        maker.submit(&bot);
        maker.skip = "a,  ,".into();
        let c = maker.chain(&bot).unwrap();
        assert_eq!(c.drops.as_ref().unwrap().reject, ["a"]);
        c.compile().unwrap();
        maker.skip = ", ,".into();
        assert!(maker.chain(&bot).unwrap().drops.is_none());
    }
    #[test]
    fn edits_and_order_are_saved_and_reviewed_again() {
        let bot = Bot::new();
        let mut maker = Maker::default();
        for s in ["Bone Dust", "Level 40"] {
            maker.query = s.into();
            maker.submit(&bot)
        }
        let first = maker.chain(&bot).unwrap();
        reorder(&mut maker.routes, 1, 0);
        maker.routes[1].steps[0].count = 21;
        let changed = maker.chain(&bot).unwrap();
        assert_ne!(first.to_json(), changed.to_json());
        assert_eq!(changed.name, "Level 40 and 1 more");
        let raw = changed.to_json();
        let saved = m::import(&raw).unwrap();
        let f = saved.farm.unwrap();
        assert_eq!(f.steps[1].count, 21);
        assert!(matches!(f.steps[0].until, Some(m::Until::Level(40))));
    }
}
