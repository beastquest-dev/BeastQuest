//! One goal: the script to use, two others, and the ways to the rest. Then the plain list behind
//! "See all", Search all and My files.
use super::*;
use crate::shell::icons::{self, Icon};
use crate::system::this_computer;
use crate::tools::templates::Task;
use grimlite_bot::script_library::discovery::{ItemKind, Standing, file_name};

pub(super) const ROW_H: f32 = 56.0;
/// Scripts shown on a goal page, the first one included.
const CHOICES: usize = 3;
/// Letters of a title that fit on the wide Run button.
const RUN_TITLE: usize = 40;

/// The text of one script row.
pub(super) struct Row {
    pub title: String,
    /// A plain fact about this script on this Mac, and whether it is a warning.
    pub reason: Option<(String, bool)>,
    /// What it does. Empty when nobody said.
    pub detail: String,
    /// Why Run cannot be pressed.
    pub blocked: Option<&'static str>,
    /// Whether an "Options" link should appear on a card for this script.
    pub has_options: bool,
    /// The options profile a run starts with, when it is not Default. None while this script's
    /// Run with defaults is the run going now.
    pub profile: Option<String>,
}

impl Row {
    /// The Options link, naming the profile a run uses when there is more than Default.
    pub(super) fn options_link(&self) -> RichText {
        match &self.profile {
            Some(name) => RichText::new(format!("Options: {name}")).small(),
            None => RichText::new("Options").small(),
        }
    }
}

const NO_HELPER: &str = this_computer!("C# scripts can't run on ", " yet: their helper is missing.");
const BUSY: &str = "A script is running. Stop it to run another.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pressed {
    Run,
    Open,
    Options,
}

fn line(ui: &Ui, parts: &[(&str, f32, Color32)], width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    for (text, size, color) in parts.iter().filter(|(text, ..)| !text.is_empty()) {
        job.append(text, 0.0, egui::TextFormat::simple(egui::FontId::proportional(*size), *color));
    }
    job.wrap = egui::text::TextWrapping { max_width: width.max(1.0), max_rows: 1, break_anywhere: true, ..Default::default() };
    ui.painter().layout_job(job)
}

/// A script with its Run button. Pressing the rest of the row opens its details.
pub(super) fn row(ui: &mut Ui, row: &Row, file: &str) -> Option<Pressed> {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &row.title));
    let size = egui::vec2(56.0, Space::CONTROL_H);
    let button = egui::Rect::from_center_size(egui::pos2(rect.right() - size.x * 0.5 - Space::XS, rect.center().y), size);
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect.shrink(1.0), theme::Radius::SMALL, Palette::BG_BUTTON_HOVER);
    }
    ui.painter().hline(rect.x_range(), rect.bottom(), egui::Stroke::new(theme::Line::HAIRLINE, Palette::BORDER_SUBTLE));
    let left = rect.left() + Space::XS;
    let width = button.left() - left - Space::MD;
    let title = line(ui, &[(&row.title, Type::BODY, Palette::TEXT_TITLE)], width);
    let (reason, color) = match &row.reason {
        Some((text, bad)) => (text.as_str(), if *bad { Palette::WARNING } else { Palette::SUCCESS }),
        None => ("", Palette::TEXT_MUTED),
    };
    let dot = if reason.is_empty() || row.detail.is_empty() { "" } else { "  ·  " };
    if reason.is_empty() && row.detail.is_empty() {
        ui.painter().galley(egui::pos2(left, rect.center().y - title.size().y * 0.5), title, Palette::TEXT_TITLE);
    } else {
        let detail = line(ui, &[
            (reason, Type::CAPTION, color),
            (dot, Type::CAPTION, Palette::TEXT_MUTED),
            (&row.detail, Type::CAPTION, Palette::TEXT_MUTED),
        ], width);
        ui.painter().galley(egui::pos2(left, rect.top() + 10.0), title, Palette::TEXT_TITLE);
        ui.painter().galley(egui::pos2(left, rect.top() + 31.0), detail, Palette::TEXT_MUTED);
    }
    let run = ui.put(button, |ui: &mut Ui| theme::secondary_button_enabled(ui, row.blocked.is_none(), "Run", size.into()));
    let run = match row.blocked {
        Some(why) => run.on_disabled_hover_text(why),
        None => run.on_hover_text(run_hint()),
    };
    let more = [row.title.as_str(), row.detail.as_str(), file].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>();
    let clicked = resp.on_hover_text(more.join("\n")).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    if run.clicked() { Some(Pressed::Run) } else { clicked.then_some(Pressed::Open) }
}

/// Names one load of the library: a new load (or another library) gives another value.
fn list_load(lib: &Library) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (std::ptr::from_ref(lib) as usize, &lib.root, &lib.generated, lib.entries.len()).hash(&mut h);
    h.finish()
}

impl ScriptsWindow {
    /// What a row says about a library entry.
    pub(super) fn entry_row(&self, lib: &Library, idx: usize) -> Row {
        let (e, guide) = (&lib.entries[idx].entry, &self.browser.catalog.guides[idx]);
        let standing = self.browser.standings.of(idx);
        let mut detail = guide.what.clone();
        if e.path.starts_with(MY_SCRIPTS_DIR) {
            detail = if detail.is_empty() { "Yours".to_owned() } else { format!("Yours  ·  {detail}") };
        }
        let reason = match standing {
            Standing::Unknown if guide.warning.is_some() => Some(("Check first".to_owned(), true)),
            s => s.reason().map(|text| (text, s.trouble())),
        };
        let blocked = if guide.needs_runner {
            Some(NO_HELPER)
        } else if skua::cs_running(&self.bot) {
            Some(BUSY)
        } else {
            None
        };
        let has_options = self.entry_has_options_cached(lib, idx);
        let path = lib.file_path(e);
        let profile = has_options
            .then(|| self.local_options.named_profile_for(list_load(lib), &self.root, &path, &e.sha256))
            .flatten()
            .filter(|_| !self.running_with_defaults(&path));
        Row { title: guide.title.clone(), reason, detail, blocked, has_options, profile }
    }

    /// Says once, above the scripts, why Run is off for some or all of them.
    pub(in crate::tools::scripts) fn blocked_note(&self, ui: &mut Ui) {
        let guides = &self.browser.catalog.guides;
        if skua::cs_running(&self.bot) {
            note(ui, BUSY);
        } else if self.browser.groups.iter().any(|g| guides[g.versions[0]].needs_runner) {
            note(ui, NO_HELPER);
        }
    }

    pub(super) fn pressed(&mut self, idx: usize, what: Pressed) {
        match what {
            Pressed::Run => self.run_entry(idx),
            Pressed::Open => self.open_entry(idx),
            Pressed::Options => self.open_options_entry(idx),
        }
    }

    /// Shows what stands in for the scripts until the library is read. True when it is ready.
    fn library_ready(&mut self, ui: &mut Ui) -> bool {
        match &self.load {
            LoadState::NotStarted | LoadState::Loading(_) => loading(ui),
            LoadState::Failed(msg, missing) => {
                let (msg, missing) = (msg.clone(), *missing);
                self.show_load_failure(ui, &msg, missing);
            }
            LoadState::Ready(_) => return true,
        }
        false
    }

    pub(super) fn goal_page(&mut self, ui: &mut Ui, tile: Tile) {
        if !self.library_ready(ui) {
            return;
        }
        self.refilter_if_needed();
        self.blocked_note(ui);
        let mut pressed = None;
        let mut way = None;
        let nothing_downloaded = self.only_bundled();
        let LoadState::Ready(lib) = &self.load else { return };
        let groups = &self.browser.groups;
        let best = self.browser.catalog.recommended(groups, &self.browser.standings);
        let blocked = |idx: usize| self.browser.catalog.guides[idx].needs_runner;
        // Best first already. What can run on this Mac goes before what cannot.
        let rest = |off: bool| groups.iter()
            .filter(move |g| best.is_none_or(|b| !g.versions.contains(&b)))
            .map(|g| g.versions[0])
            .filter(move |i| blocked(*i) == off);
        let others: Vec<usize> = rest(false).chain(rest(true)).take(CHOICES - usize::from(best.is_some())).collect();
        ScrollArea::vertical().id_salt(("farm_goal", tile.label)).auto_shrink([false, false]).show(ui, |ui| {
            if let Some(idx) = best {
                let r = self.entry_row(lib, idx);
                pressed = self.best_card(ui, &r).map(|what| (idx, what));
            }
            if groups.is_empty() {
                theme::empty_state(ui, if nothing_downloaded {
                    "No scripts have been downloaded yet. To get some, go back and press Search all, then Get new scripts."
                } else {
                    "No ready-made script fits. Make your own below."
                });
            } else if best.is_some() && !others.is_empty() {
                ui.add_space(Space::SM);
                ui.label(RichText::new("Other choices").small().color(Palette::TEXT_MUTED));
            }
            for idx in others {
                if let Some(what) = row(ui, &self.entry_row(lib, idx), file_name(&lib.entries[idx].entry)) {
                    pressed = Some((idx, what));
                }
            }
            let all = format!("See all {}", thousands(i64::try_from(groups.len()).unwrap_or(i64::MAX)));
            let left: &[&str] = if groups.len() > 1 { &[&all] } else { &[] };
            way = theme::link_row(ui, left, &["Bot Maker"]).map(|text| text == "Bot Maker");
        });
        match way {
            Some(true) => {
                match tile.goal {
                    Goal::Xp | Goal::Gold | Goal::Classes => self.templates.start(Task::Kill),
                    Goal::Items => self.templates.start(Task::Drop),
                    Goal::Storylines | Goal::Dailies => self.templates.start(Task::Quests),
                    _ => self.templates.restart(),
                }
                self.farm.go(Page::Maker);
            }
            Some(false) => self.open_list(Scope::Goal(tile)),
            None => {}
        }
        if let Some((idx, what)) = pressed {
            self.pressed(idx, what);
        }
    }

    /// The script to use, when something shows it works: what it does and one wide Run button.
    fn best_card(&self, ui: &mut Ui, text: &Row) -> Option<Pressed> {
        let mut pressed = None;
        theme::card(ui, "", |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Recommended").small().color(Palette::TEXT_MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.link(RichText::new("Details").small()).clicked() {
                        pressed = Some(Pressed::Open);
                    }
                    if text.has_options && ui.link(text.options_link()).clicked() {
                        pressed = Some(Pressed::Options);
                    }
                });
            });
            ui.add(egui::Label::new(RichText::new(&text.title).size(Type::HEADING).strong().color(Palette::TEXT_TITLE)).wrap());
            if !text.detail.is_empty() {
                ui.add(egui::Label::new(RichText::new(&text.detail).size(Type::NOTE)).wrap());
            }
            if let Some((reason, _)) = &text.reason {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = Space::XS;
                    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(Space::LG), Sense::hover());
                    icons::paint(ui.painter(), rect, Icon::Check, Palette::SUCCESS);
                    ui.label(RichText::new(reason).size(Type::NOTE).color(Palette::SUCCESS));
                });
            }
            ui.add_space(Space::SM);
            let label = format!("Run {}", grimlite_bot::script_library::item_index::plain_name(&text.title, RUN_TITLE));
            let run = theme::wide_button(ui, !self.failure_showing(), text.blocked.is_none(), &label);
            if run.on_hover_text(run_hint()).clicked() {
                pressed = Some(Pressed::Run);
            }
        });
        pressed
    }

    /// A search and the scripts that match, best first.
    pub(super) fn list_page(&mut self, ui: &mut Ui, scope: Scope) {
        if !self.library_ready(ui) {
            return;
        }
        let hint = match scope {
            Scope::All => "Script, item or monster".to_owned(),
            Scope::Mine => "Search my files".to_owned(),
            Scope::Goal(tile) => format!("Search {}", tile.label),
        };
        let width = ui.available_width();
        theme::text_input(ui, &mut self.filter.query, &hint, width);
        if let Scope::Goal(tile) = scope {
            self.narrow_goal(ui, tile);
        }
        self.refilter_if_needed();
        self.blocked_note(ui);
        if self.farm.offer && self.only_bundled() {
            self.download_banner(ui);
        }
        let mut pressed = None;
        let LoadState::Ready(lib) = &self.load else { return };
        let mut rows: Vec<(usize, Option<(String, bool)>)> = Vec::new();
        if scope == Scope::All && self.filter.query.trim().is_empty() {
            // Before a search, what ran lately and what is pinned come first.
            rows.extend(self.farm.shelf.iter().filter_map(|p| Some((p.idx?, p.reason()))));
        }
        let first = rows.len();
        for group in &self.browser.groups {
            if !rows[..first].iter().any(|(i, _)| group.versions.contains(i)) {
                rows.push((group.versions[0], None));
            }
        }
        if rows.is_empty() {
            theme::empty_state(ui, if scope == Scope::Mine && self.filter.query.trim().is_empty() {
                "Nothing here yet. What you save from Bot Maker, or with Edit a copy, is listed here."
            } else {
                "Nothing matches. Try fewer or different words."
            });
        }
        let links = Space::CONTROL_H + Space::SM + Space::LG;
        ScrollArea::vertical()
            .id_salt("farm_list")
            .max_height((ui.available_height() - links).max(ROW_H * 2.0))
            .auto_shrink([false, true])
            .show_rows(ui, ROW_H, rows.len(), |ui, range| {
                for (idx, reason) in &rows[range] {
                    let mut text = self.entry_row(lib, *idx);
                    if reason.is_some() {
                        text.reason.clone_from(reason);
                    }
                    if let Some(what) = row(ui, &text, file_name(&lib.entries[*idx].entry)) {
                        pressed = Some((*idx, what));
                    }
                }
            });
        let (left, right): (&[&str], &[&str]) = match scope {
            Scope::All => (&["My files", "Get new scripts"], &["Step editor", "Library tools"]),
            Scope::Mine => (&[], &["Step editor"]),
            Scope::Goal(_) => (&[], &["Search all"]),
        };
        match theme::link_row(ui, left, right) {
            Some("My files") => self.open_list(Scope::Mine),
            Some("Get new scripts") if self.only_bundled() => self.farm.offer = !self.farm.offer,
            Some("Get new scripts") => self.updates.open = true,
            Some("Step editor") => self.farm.go(Page::Steps),
            Some("Search all") => self.open_list(Scope::All),
            Some(_) => {
                self.farm.go(Page::Library);
                self.browse(Browse::default(), None);
            }
            None => {}
        }
        if let Some((idx, what)) = pressed {
            self.pressed(idx, what);
        }
    }

    /// The smaller choices inside a broad goal.
    fn narrow_goal(&mut self, ui: &mut Ui, tile: Tile) {
        let browse = &mut self.browser.browse;
        match tile.goal {
            Goal::Items => {
                ui.horizontal_wrapped(|ui| {
                    if theme::nav_item(ui, browse.item.is_none(), "All").clicked() {
                        browse.item = None;
                    }
                    for kind in ItemKind::ALL {
                        if theme::nav_item(ui, browse.item == Some(kind), kind.label()).clicked() {
                            browse.item = Some(kind);
                        }
                    }
                });
            }
            Goal::Storylines => {
                let story = |story| Browse { goal: Goal::Storylines, story: Some(story), ..Browse::default() };
                let quests = Browse { goal: Goal::Quests, ..Browse::default() };
                ui.horizontal_wrapped(|ui| {
                    for (label, choice) in [
                        ("All", tile.browse()),
                        (Story::Saga.label(), story(Story::Saga)),
                        (Story::Chapter.label(), story(Story::Chapter)),
                        (Goal::Quests.label(), quests),
                    ] {
                        if theme::nav_item(ui, *browse == choice, label).clicked() {
                            *browse = choice;
                        }
                    }
                });
            }
            _ => {}
        }
    }
}

/// What the Run buttons say on hover: whether a script asks first is the gate's call.
fn run_hint() -> &'static str {
    if gate::asks() { "Start it. New or changed scripts ask first." } else { "Start it" }
}
