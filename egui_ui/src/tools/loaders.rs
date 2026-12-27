//! Compact Loader / Grabber tool window (mirrors Grimlite-Li `Loaders.cs` + `Grabber.cs`):
//! - Loader section: Hair shop / Shop / Quest (+ batch count, Force Accept, Ghost) / Armor customizer
//! - Quest IDs and Shop IDs: every ID BeastQuest knows, narrowed by a filter; a click loads one
//! - Grabbed tree view with search filter and full right-click context menus
//! - Grabber controls: Shop items, Quest IDs, Quest items/drop rates, Inventory, Temp, Bank, Monsters, All Monsters

use crate::show_detached_window_sized;
use crate::system::{THIS_COMPUTER, this_computer};
use crate::theme;
use egui::{Context, OpenUrl, RichText, ScrollArea, TextEdit, Ui};
use grimlite_bot::Bot;
use grimlite_bot::gbot::{BotCommand, QuestEntry};
use grimlite_bot::grabber::{
    GrabItemMeta, GrabKind, GrabNode, GrabNodeAction, GrabOrderBy, fetch_grabbed,
};
use grimlite_bot::host::FlashArg;
use grimlite_bot::script_library::data::{RefData, default_data_dir};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One quest or shop in the ID lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct IdRow {
    id: i32,
    /// Empty when nothing on this Mac names it. Never made up.
    name: String,
    /// Where a shop was used, shown while it has no name.
    place: String,
    /// Where the row came from, for the hover text.
    source: String,
    /// What the filter reads: the name and place in lower case.
    text: String,
}

impl IdRow {
    fn new(id: i32, name: &str, place: String, source: String) -> Self {
        let name = name.trim().to_owned();
        let text = format!("{name} {place}").to_lowercase();
        Self { id, name, place, source, text }
    }

    /// What follows the ID on the row.
    fn label(&self) -> &str {
        if self.name.is_empty() { &self.place } else { &self.name }
    }
}

/// Every quest and shop ID known before the game says anything, each list in ID order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct KnownIds {
    quests: Vec<IdRow>,
    shops: Vec<IdRow>,
}

/// The one place the lists come from. A newer ID file on this Mac is read here.
fn known_ids(dir: &Path) -> Result<KnownIds, String> {
    RefData::load(dir).map(|data| ids_from(&data))
}

fn ids_from(data: &RefData) -> KnownIds {
    // The app's own lists have no folder. Their facts are the wiki's, which its licence has us say.
    let ours = data.dir.as_os_str().is_empty().then_some("From the lists in BeastQuest (AQW Wiki, CC BY-SA 3.0).");
    let quests = data.quests.values()
        .map(|q| IdRow::new(q.id, &q.name, String::new(), ours.unwrap_or(this_computer!("From the quest list on ", ".")).to_owned()))
        .collect();
    let mut shops: Vec<IdRow> = data.shops.iter()
        .map(|s| {
            let script = s.example_source.rsplit('/').next().unwrap_or("").trim_end_matches(".cs");
            let source = if script.is_empty() {
                ours.unwrap_or(this_computer!("From the shop list on ", ".")).to_owned()
            } else {
                format!("From the shop list on {THIS_COMPUTER}. Used by the script {script}.")
            };
            let mut row = IdRow::new(s.id, "", shop_place(&s.items_seen, script, &s.maps), source);
            // Every item is searchable, not only the ones that fit on the row.
            row.text = format!("{} {}", row.text, s.items_seen.join(" ").to_lowercase());
            row
        })
        .collect();
    shops.sort_by_key(|s| s.id);
    KnownIds { quests, shops }
}

/// What a shop row says until the game names the shop: what scripts bought there, or else the
/// script that used it, then the map. All of it comes from the shop list; nothing is made up.
fn shop_place(items: &[String], script: &str, maps: &[String]) -> String {
    // "#123" is an item known only by number.
    let names: Vec<&str> = items.iter().map(String::as_str).filter(|i| !i.starts_with('#')).collect();
    let what = match names.as_slice() {
        // A "Core" script uses hundreds of shops, so its name says nothing about one.
        [] if script.starts_with("Core") => String::new(),
        [] => spaced(script),
        [a] => (*a).to_owned(),
        [a, b] => format!("{a}, {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} +{}", rest.len()),
    };
    let maps = maps.join(", ");
    match (what.is_empty(), maps.is_empty()) {
        (false, false) => format!("{what} · {maps}"),
        (false, true) => what,
        (true, _) => maps,
    }
}

/// "HeadlessHorsemanGear" as "Headless Horseman Gear".
fn spaced(name: &str) -> String {
    let mut out = String::new();
    let mut after_lower = false;
    for c in name.chars() {
        if c.is_uppercase() && after_lower {
            out.push(' ');
        }
        after_lower = c.is_lowercase();
        out.push(c);
    }
    out
}

/// Adds a name the game sent this session, or gives it to the row that has the ID already.
/// Says whether anything changed.
fn add_seen(rows: &mut Vec<IdRow>, id: i32, name: &str) -> bool {
    const SEEN: &str = "Seen in the game this session.";
    let at = rows.binary_search_by_key(&id, |r| r.id);
    let place = match at {
        Ok(i) if name.trim().is_empty() || rows[i].name == name.trim() => return false,
        Ok(i) => std::mem::take(&mut rows[i].place),
        Err(_) => String::new(),
    };
    let row = IdRow::new(id, name, place, SEEN.to_owned());
    match at {
        Ok(i) => rows[i] = row,
        Err(i) => rows.insert(i, row),
    }
    true
}

/// Rows that hold every word of `query` in the ID, name or place. The exact ID comes first, then
/// IDs that start with it, then the rest, each in ID order.
fn filter_rows(rows: &[IdRow], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut hits: Vec<(u8, usize)> = rows.iter().enumerate()
        .filter_map(|(i, row)| {
            let id = row.id.to_string();
            if !words.iter().all(|w| id.contains(w) || row.text.contains(w)) {
                return None;
            }
            let rank = if id == query { 0 } else if id.starts_with(&query) { 1 } else { 2 };
            Some((rank, i))
        })
        .collect();
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, i)| i).collect()
}

/// What the middle of the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum View {
    Quests,
    Shops,
    Grabbed,
}

impl View {
    const ALL: [(Self, &'static str, &'static str); 3] = [
        (Self::Quests, "Quest IDs", "Every quest ID BeastQuest knows. Click one to load it"),
        (Self::Shops, "Shop IDs", "Every shop ID BeastQuest knows. Click one to load it"),
        (Self::Grabbed, "Grab from game", "List what the game has loaded right now"),
    ];
}

enum Reading {
    /// Not read yet, or the last read failed; tried again when the window opens.
    Idle,
    Busy(Arc<Mutex<Option<Result<KnownIds, String>>>>),
    Done,
}

/// The two ID lists: what is on this Mac, plus what the game sent this session.
struct IdLists {
    dir: PathBuf,
    reading: Reading,
    ids: KnownIds,
    seen_quests: BTreeMap<i32, String>,
    seen_shops: BTreeMap<i32, String>,
    looked: Option<Instant>,
    filter: String,
    /// Rows left by the filter, kept until the filter, the list or its rows change.
    shown: Vec<usize>,
    shown_for: Option<(View, String)>,
}

impl IdLists {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            reading: Reading::Idle,
            ids: KnownIds::default(),
            seen_quests: BTreeMap::new(),
            seen_shops: BTreeMap::new(),
            looked: None,
            filter: String::new(),
            shown: Vec::new(),
            shown_for: None,
        }
    }

    fn read(&mut self, ctx: &Context) {
        if !matches!(self.reading, Reading::Idle) {
            return;
        }
        let slot = Arc::new(Mutex::new(None));
        let (out, dir, ctx) = (Arc::clone(&slot), self.dir.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("beastquest-id-lists".into()).spawn(move || {
            let ids = known_ids(&dir);
            if let Ok(mut out) = out.lock() {
                *out = Some(ids);
            }
            ctx.request_repaint();
        });
        self.reading = if spawned.is_ok() { Reading::Busy(slot) } else { Reading::Done };
    }

    fn poll(&mut self) {
        let Reading::Busy(slot) = &self.reading else { return };
        let Some(result) = slot.lock().ok().and_then(|mut s| s.take()) else { return };
        // Without the files the lists still fill from the game, and typing an ID still works.
        self.set(result.unwrap_or_default());
    }

    fn set(&mut self, ids: KnownIds) {
        self.ids = ids;
        for (id, name) in &self.seen_quests {
            add_seen(&mut self.ids.quests, *id, name);
        }
        for (id, name) in &self.seen_shops {
            add_seen(&mut self.ids.shops, *id, name);
        }
        self.reading = Reading::Done;
        self.shown_for = None;
    }

    /// Remembers the quests and the shop the game has loaded, about once a second.
    fn look(&mut self, bot: &Bot) {
        if self.looked.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.looked = Some(Instant::now());
        let mut changed = false;
        for quest in bot.state.quests.read().values().filter(|q| q.id > 0) {
            if self.seen_quests.get(&quest.id) != Some(&quest.name) {
                self.seen_quests.insert(quest.id, quest.name.clone());
                changed |= add_seen(&mut self.ids.quests, quest.id, &quest.name);
            }
        }
        if let Some(shop) = bot.state.shop.read().as_ref().filter(|s| s.id > 0)
            && self.seen_shops.get(&shop.id) != Some(&shop.name)
        {
            self.seen_shops.insert(shop.id, shop.name.clone());
            changed |= add_seen(&mut self.ids.shops, shop.id, &shop.name);
        }
        if changed {
            self.shown_for = None;
        }
    }

    fn rows(&self, view: View) -> &[IdRow] {
        if view == View::Shops { &self.ids.shops } else { &self.ids.quests }
    }

    fn refilter(&mut self, view: View) {
        if self.shown_for.as_ref().is_none_or(|(v, q)| *v != view || *q != self.filter) {
            self.shown = filter_rows(self.rows(view), &self.filter);
            self.shown_for = Some((view, self.filter.clone()));
        }
    }
}

/// One row of an ID list: the ID in its own column, then the name on one line.
fn id_row(ui: &mut Ui, at: usize, row: &IdRow, selected: bool) -> egui::Response {
    use theme::{Palette, Radius, Space, Type};
    let size = egui::vec2(ui.available_width(), Space::CONTROL_H);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, format!("{} {}", row.id, row.label()))
    });
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            Palette::ACCENT_SELECT
        } else if resp.hovered() || resp.has_focus() {
            Palette::BG_BUTTON_HOVER
        } else if at % 2 == 1 {
            Palette::BG_ROW_ALT
        } else {
            egui::Color32::TRANSPARENT
        };
        let p = ui.painter_at(rect);
        p.rect_filled(rect, egui::CornerRadius::same(Radius::SMALL), fill);
        let line = |text: &str, color, width: f32| {
            let font = egui::FontId::proportional(Type::BODY);
            let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
            job.wrap = egui::text::TextWrapping { max_width: width.max(1.0), max_rows: 1, break_anywhere: true, ..Default::default() };
            p.layout_job(job)
        };
        let left = rect.left() + Space::SM;
        let name_left = left + ID_W;
        let id = line(&row.id.to_string(), Palette::TEXT_MUTED, ID_W - Space::SM);
        let color = if row.name.is_empty() { Palette::TEXT_MUTED } else { Palette::TEXT_PRIMARY };
        let name = line(row.label(), color, rect.right() - Space::SM - name_left);
        for (x, galley) in [(left, id), (name_left, name)] {
            p.galley(egui::pos2(x, rect.center().y - galley.size().y * 0.5), galley, color);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Room for the longest quest ID.
const ID_W: f32 = 56.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadKind {
    HairShop,
    Shop,
    Quest,
    ArmorCustomizer,
}

impl LoadKind {
    const ALL: &[Self] = &[
        Self::HairShop,
        Self::Shop,
        Self::Quest,
        Self::ArmorCustomizer,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::HairShop => "Hair shop",
            Self::Shop => "Shop",
            Self::Quest => "Quest",
            Self::ArmorCustomizer => "Armor customizer",
        }
    }
}

pub struct LoadersWindow {
    bot: Arc<Bot>,
    pub open: bool,

    // Loader state
    load_input: String,
    load_kind: LoadKind,
    quest_count: i32,
    ghost_accept: bool,

    // Grabber state
    grab_kind: GrabKind,
    order_by: GrabOrderBy,
    search_text: String,
    grabbed: Arc<Mutex<Vec<GrabNode>>>,
    grabbing: Arc<AtomicBool>,
    selected_key: Option<String>,
    expanded_keys: HashSet<String>,
    status: Arc<Mutex<String>>,

    view: View,
    lists: IdLists,
}

impl LoadersWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        #[cfg_attr(not(test), expect(unused_mut, reason = "tests put made-up rows in"))]
        let mut lists = IdLists::new(default_data_dir());
        // Tests and saved pictures never read the owner's files.
        #[cfg(test)]
        lists.set(tests::made_up());
        Self {
            view: View::Quests,
            lists,
            bot,
            open: false,
            load_input: String::new(),
            load_kind: LoadKind::Quest,
            quest_count: 1,
            ghost_accept: false,
            grab_kind: GrabKind::QuestIds,
            order_by: GrabOrderBy::Id,
            search_text: String::new(),
            grabbed: Arc::new(Mutex::new(Vec::new())),
            grabbing: Arc::new(AtomicBool::new(false)),
            selected_key: None,
            expanded_keys: HashSet::new(),
            status: Arc::new(Mutex::new(String::new())),
        }
    }

    fn set_status(&self, msg: impl Into<String>) {
        if let Ok(mut s) = self.status.lock() {
            *s = msg.into();
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        self.lists.look(&self.bot);
        if !self.open {
            return;
        }
        self.lists.read(ctx);
        self.lists.poll();
        let mut open = self.open;
        show_detached_window_sized(
            ctx,
            "grimlite_loaders",
            "Shop & Quest Loader",
            [330.0, 420.0],
            Some([300.0, 350.0]),
            &mut open,
            |ui| {
                crate::theme::comfortable(ui);
                self.show_body(ui);
            },
        );
        self.open = open;
    }

    fn show_body(&mut self, ui: &mut Ui) {
        let is_quest = self.load_kind == LoadKind::Quest;

        ui.label(
            RichText::new("Type an ID, or pick one from the lists.")
                .small()
                .color(theme::Palette::TEXT_MUTED),
        );
        ui.add_space(crate::theme::Space::XXS);

        // 1. Top: Loader card (pinned to top so it never feeds back into vertical window resize)
        egui::Panel::top("grimlite_loaders_top")
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                theme::card(ui, "Loader", |ui| {
                    let right_w = 74.0;
                    let spacing = ui.spacing().item_spacing.x;

                    // Row 1: ID input + quest count
                    ui.horizontal(|ui| {
                        let left_w = (ui.available_width() - right_w - spacing).max(80.0);
                        let hint = match self.load_kind {
                            LoadKind::Quest => "Quest ID (or 1,2,3)",
                            LoadKind::Shop => "Shop ID",
                            LoadKind::HairShop => "Hair shop ID",
                            LoadKind::ArmorCustomizer => "No ID needed",
                        };
                        ui.add_enabled(
                            self.load_kind != LoadKind::ArmorCustomizer,
                            TextEdit::singleline(&mut self.load_input)
                                .hint_text(hint)
                                .desired_width(left_w),
                        )
                        .on_hover_text("Number to open. For quests, list several with commas");
                        ui.add_enabled_ui(is_quest, |ui| {
                            theme::num_input(ui, &mut self.quest_count, 1..=30, right_w)
                                .on_hover_text("How many quests in a row to open, from this number");
                        });
                    });

                    // Row 2: Load type dropdown + Accept
                    ui.horizontal(|ui| {
                        let left_w = (ui.available_width() - right_w - spacing).max(80.0);
                        theme::dropdown(ui, "loader_kind_cb", self.load_kind.label(), left_w, |ui| {
                            for &k in LoadKind::ALL {
                                ui.selectable_value(&mut self.load_kind, k, k.label());
                            }
                        })
                        .response
                        .on_hover_text("What to open: a hair shop, shop, quest or armor editor");
                        ui.add_enabled_ui(is_quest, |ui| {
                            if ui
                                .add_sized([right_w, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Accept"))
                                .on_hover_text("Open these quests and accept them for you")
                                .clicked()
                            {
                                self.trigger_force_accept();
                            }
                        });
                    });

                    // Row 3: Load button + Ghost checkbox
                    ui.horizontal(|ui| {
                        let left_w = (ui.available_width() - right_w - spacing).max(80.0);
                        if theme::primary_button(ui, "Load", [left_w, crate::theme::Space::CONTROL_H_COMPACT])
                            .on_hover_text("Open the chosen shop, quest or editor")
                            .clicked()
                        {
                            self.trigger_load();
                        }
                        ui.allocate_ui_with_layout(
                            egui::vec2(right_w, 21.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.add_enabled_ui(is_quest, |ui| {
                                    crate::theme::checkbox(ui, &mut self.ghost_accept, "Ghost")
                                        .on_hover_text("Accept quests faster, with shorter waits");
                                });
                            },
                        );
                    });
                });
                ui.add_space(crate::theme::Space::XS);
            });

        ui.horizontal(|ui| {
            for (view, label, hint) in View::ALL {
                if theme::nav_item(ui, self.view == view, label).on_hover_text(hint).clicked() {
                    self.view = view;
                }
            }
        });
        ui.add_space(theme::Space::XS);
        if self.view != View::Grabbed {
            self.show_ids(ui);
            return;
        }

        // 2. Bottom: Search + Grab controls (pinned to bottom — eliminates height-creep math)
        egui::Panel::bottom("grimlite_loaders_bottom")
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(crate::theme::Space::XS);
                let right_w = 68.0;
                let spacing = ui.spacing().item_spacing.x;

                // Search input + Clear (same right_w as Order By dropdown below so edges align)
                ui.horizontal(|ui| {
                    let left_w = (ui.available_width() - right_w - spacing).max(80.0);
                    ui.add(
                        TextEdit::singleline(&mut self.search_text)
                            .hint_text("Filter grabbed items...")
                            .desired_width(left_w),
                    )
                    .on_hover_text("Type to show only matching results");
                    if ui
                        .add_sized([right_w, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Clear"))
                        .on_hover_text("Clear the filter")
                        .clicked()
                    {
                        self.search_text.clear();
                    }
                });

                // Grab type + Order By
                ui.horizontal(|ui| {
                    let left_w = (ui.available_width() - right_w - spacing).max(80.0);
                    theme::dropdown(ui, "grabber_kind_cb", self.grab_kind.label(), left_w, |ui| {
                        for &k in GrabKind::ALL {
                            ui.selectable_value(&mut self.grab_kind, k, k.label());
                        }
                    })
                    .response
                    .on_hover_text("What kind of game data to list");
                    ui.add_enabled_ui(self.grab_kind.supports_order_by(), |ui| {
                        theme::dropdown(
                            ui,
                            "grabber_order_cb",
                            self.order_by.label(),
                            right_w,
                            |ui| {
                                for &o in GrabOrderBy::ALL {
                                    ui.selectable_value(&mut self.order_by, o, o.label());
                                }
                            },
                        )
                        .response
                        .on_hover_text("How to sort the results");
                    });
                });

                // Grab button + status
                ui.horizontal(|ui| {
                    let is_busy = self.grabbing.load(Ordering::Acquire);
                    if ui
                        .add_enabled_ui(!is_busy, |ui| {
                            theme::secondary_button(
                                ui,
                                if is_busy { "Grabbing..." } else { "Grab" },
                                [96.0, crate::theme::Space::CONTROL_H_COMPACT],
                            )
                        })
                        .inner
                        .on_hover_text("List the chosen data from the game")
                        .clicked()
                    {
                        self.trigger_grab();
                    }
                    let status_txt = self.status.lock().map(|s| s.clone()).unwrap_or_default();
                    if !status_txt.is_empty() {
                        ui.label(RichText::new(status_txt).small().weak());
                    }
                });
            });

        // 3. Center: Grabbed Tree filling exact remaining space between top and bottom panels
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let list_h = (ui.available_height() - 6.0).max(60.0);
                theme::list_box(ui, Some(list_h), |ui| {
                    let nodes = self.grabbed.lock().map(|g| g.clone()).unwrap_or_default();
                    let query = self.search_text.trim().to_ascii_lowercase();
                    ScrollArea::vertical()
                        .id_salt("grimlite_loaders_tree_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = crate::theme::Space::XXS;
                            if self.grabbing.load(Ordering::Acquire) {
                                ui.label(RichText::new("Grabbing from game...").small().weak());
                            } else if nodes.is_empty() {
                                crate::theme::empty_state(ui, "Nothing here yet. Pick a type below and click Grab. Right-click any item for more actions.");
                            } else {
                                let mut row_idx = 0usize;
                                for (i, node) in nodes.iter().enumerate() {
                                    if !query.is_empty() && !node_matches(node, &query) {
                                        continue;
                                    }
                                    let path = i.to_string();
                                    self.render_node(ui, node, &path, 0, &mut row_idx, &query);
                                }
                                if row_idx == 0 {
                                    crate::theme::empty_state(ui, "Nothing matches the filter.");
                                }
                            }
                        });
                });
            });
    }

    /// The filter and the list of quest or shop IDs. A click does what typing the ID and pressing
    /// Load does, blocked shops included.
    fn show_ids(&mut self, ui: &mut Ui) {
        let view = self.view;
        let status = self.status.lock().map(|s| s.clone()).unwrap_or_default();
        egui::Panel::bottom("grimlite_loaders_status")
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.add_space(theme::Space::XS);
                ui.label(RichText::new(status).size(theme::Type::CAPTION).color(theme::Palette::TEXT_MUTED));
            });
        let width = ui.available_width();
        theme::text_input(ui, &mut self.lists.filter, "Filter by ID or name", width);
        self.lists.refilter(view);
        ui.add_space(theme::Space::XS);

        let (kind, noun) = if view == View::Shops { (LoadKind::Shop, "shop") } else { (LoadKind::Quest, "quest") };
        let lists = &self.lists;
        let rows = lists.rows(view);
        let loaded = (self.load_kind == kind).then(|| self.load_input.trim().parse::<i32>().ok()).flatten();
        let mut picked = None;
        theme::list_box(ui, Some((ui.available_height() - 6.0).max(60.0)), |ui| {
            if lists.shown.is_empty() {
                theme::empty_state(ui, &if matches!(lists.reading, Reading::Busy(_)) {
                    "Reading the ID lists...".to_owned()
                } else if rows.is_empty() {
                    format!("No {noun} IDs yet. Each {noun} you load in the game is added here.")
                } else {
                    "Nothing matches. You can still type an ID above and press Load.".to_owned()
                });
                return;
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            // A new filter starts at the top.
            ScrollArea::vertical()
                .id_salt(("grimlite_loaders_ids", view, &lists.filter))
                .auto_shrink([false, false])
                .show_rows(ui, theme::Space::CONTROL_H, lists.shown.len(), |ui, range| {
                    for at in range {
                        let row = &rows[lists.shown[at]];
                        let resp = id_row(ui, at, row, loaded == Some(row.id));
                        // The whole name, in case the row cut it short.
                        let hover = if row.name.is_empty() { row.source.clone() } else { format!("{}\n{}", row.name, row.source) };
                        if resp.on_hover_text(hover).clicked() {
                            picked = Some(row.id);
                        }
                    }
                });
        });
        if let Some(id) = picked {
            self.load_kind = kind;
            self.load_input = id.to_string();
            self.trigger_load();
        }
    }

    fn render_node(
        &mut self,
        ui: &mut Ui,
        node: &GrabNode,
        path: &str,
        depth: usize,
        row_idx: &mut usize,
        query: &str,
    ) {
        let has_children = !node.children.is_empty();
        let is_expanded = has_children && (!query.is_empty() || self.expanded_keys.contains(path));
        let is_selected = self.selected_key.as_deref() == Some(path);
        let is_match = !query.is_empty() && node.label.to_ascii_lowercase().contains(query);

        let cur_row = *row_idx;
        *row_idx += 1;

        let prefix = if has_children {
            if is_expanded { "▾ " } else { "▸ " }
        } else {
            ""
        };
        let indent = (depth as i8 * 14).min(56);
        let highlight = is_match.then_some(theme::Palette::BORDER_FOCUS);
        let resp = theme::list_text_row(
            ui,
            cur_row,
            is_selected,
            indent,
            format!("{prefix}{}", node.label),
            highlight,
        );

        if resp.clicked() {
            self.selected_key = Some(path.to_string());
            if has_children {
                if self.expanded_keys.contains(path) {
                    self.expanded_keys.remove(path);
                } else {
                    self.expanded_keys.insert(path.to_string());
                }
            }
        }
        if resp.secondary_clicked() {
            self.selected_key = Some(path.to_string());
        }
        resp.context_menu(|ui| self.show_context_menu(ui, &node.action, &node.label));

        if is_expanded {
            for (ci, child) in node.children.iter().enumerate() {
                if !query.is_empty() && !node_matches(child, query) && !is_match {
                    continue;
                }
                let child_path = format!("{path}.{ci}");
                self.render_node(ui, child, &child_path, depth + 1, row_idx, query);
            }
        }
    }

    fn show_context_menu(&self, ui: &mut Ui, action: &GrabNodeAction, fallback_label: &str) {
        match action {
            GrabNodeAction::None => {
                if ui.button("Copy Text").on_hover_text("Copy this line to the clipboard").clicked() {
                    ui.ctx().copy_text(fallback_label.to_string());
                    self.set_status(format!("Copied: {fallback_label}"));
                    ui.close();
                }
                if let Some((_, val)) = fallback_label.split_once(": ") {
                    let val = val.trim();
                    if !val.is_empty() && ui.button("Copy Value").on_hover_text("Copy only the value after the colon").clicked() {
                        ui.ctx().copy_text(val.to_string());
                        self.set_status(format!("Copied: {val}"));
                        ui.close();
                    }
                }
            }
            GrabNodeAction::WikiCopy { name } => {
                self.menu_wiki_and_copy(ui, name);
            }
            GrabNodeAction::Shop { shop_id, name } => {
                if ui.button("Load Shop").on_hover_text("Open this shop in the game").clicked() {
                    self.bot
                        .spawn_flash_action("loadShop", vec![FlashArg::from(*shop_id)]);
                    self.set_status(format!("Loading shop {shop_id}"));
                    ui.close();
                }
                ui.separator();
                self.menu_wiki_and_copy(ui, name);
            }
            GrabNodeAction::ShopItem {
                shop_id,
                item_id,
                shop_item_id,
                name,
                qty,
                cost,
                is_ac,
            } => {
                let buy_label = if *is_ac && *cost > 0 {
                    format!("Buy This Item ({cost} AC!)")
                } else {
                    "Buy This Item".to_string()
                };
                if ui
                    .button(if *is_ac && *cost > 0 {
                        RichText::new(buy_label).color(theme::Palette::WARNING)
                    } else {
                        RichText::new(buy_label)
                    })
                    .on_hover_text("Buy this item now")
                    .clicked()
                {
                    self.bot.spawn_flash_action(
                        "buyItemQty",
                        vec![
                            FlashArg::from(*item_id),
                            FlashArg::from(*shop_item_id),
                            FlashArg::from(*qty),
                        ],
                    );
                    self.set_status(format!("Buying {name}"));
                    ui.close();
                }
                if ui.button("Add Buy Command").on_hover_text("Add a buy step to your bot commands").clicked() {
                    let mut cfg = self.bot.runner.config();
                    cfg.commands.push(BotCommand::Buy {
                        shop_id: *shop_id,
                        item_name: name.clone(),
                        qty: *qty,
                        by_id: false,
                        item_id: 0,
                        shop_item_id: 0,
                    });
                    self.bot.runner.update_config(cfg);
                    self.set_status(format!("Added Buy: {name}"));
                    ui.close();
                }
                ui.separator();
                self.menu_wiki_and_copy(ui, name);
            }
            GrabNodeAction::Quest {
                quest_id,
                i_slot,
                i_value,
                reqs,
            } => {
                if ui.button("Add to Quest List").on_hover_text("Add this quest to your bot quest list").clicked() {
                    let mut cfg = self.bot.runner.config();
                    if !cfg.quests.iter().any(|q| q.id == *quest_id) {
                        cfg.quests.push(QuestEntry {
                            id: *quest_id,
                            item_id: None,
                            safe_relogin: false,
                        });
                        self.bot.runner.update_config(cfg);
                    }
                    self.set_status(format!("Added quest {quest_id}"));
                    ui.close();
                }
                if ui.button("Accept Quest").on_hover_text("Accept this quest now").clicked() {
                    self.bot
                        .spawn_flash_action("acceptQuest", vec![FlashArg::from(*quest_id)]);
                    self.set_status(format!("Accepted quest {quest_id}"));
                    ui.close();
                }
                if ui.button("Complete Quest (Once)").on_hover_text("Turn in this quest one time").clicked() {
                    self.bot.spawn_flash_action(
                        "completeQuest",
                        vec![FlashArg::from(*quest_id), FlashArg::from(-1)],
                    );
                    self.set_status(format!("Completed quest {quest_id}"));
                    ui.close();
                }
                if ui.button("Complete Quest (Maxed)").on_hover_text("Turn in this quest as many times as possible").clicked() {
                    self.bot.spawn_flash_action(
                        "completeQuest",
                        vec![
                            FlashArg::from(*quest_id),
                            FlashArg::from(-1),
                            FlashArg::from(-1),
                        ],
                    );
                    self.set_status(format!("Completed quest {quest_id} (max)"));
                    ui.close();
                }
                if ui.button("Load Quest").on_hover_text("Open this quest in the game").clicked() {
                    self.bot
                        .spawn_flash_action("loadQuest", vec![FlashArg::from(*quest_id)]);
                    self.set_status(format!("Loaded quest {quest_id}"));
                    ui.close();
                }
                if !reqs.is_empty() {
                    ui.separator();
                    if ui.button("Copy All Requirements").on_hover_text("Copy the quest requirements to the clipboard").clicked() {
                        ui.ctx().copy_text(format_items_clipboard(reqs));
                        self.set_status("Copied quest reqs");
                        ui.close();
                    }
                    if ui.button("Copy Bypass Packet").on_hover_text("Copy the packet that skips this quest requirement").clicked() {
                        let pkt = format!(
                            r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"updateQuest","iValue":{i_value},"iIndex":{i_slot}}}}}}}"#
                        );
                        ui.ctx().copy_text(pkt);
                        self.set_status("Copied bypass packet");
                        ui.close();
                    }
                }
            }
            GrabNodeAction::ItemList { items } => {
                if ui.button("Add All to Whitelist").on_hover_text("Add every item to your drop whitelist").clicked() {
                    let mut cfg = self.bot.runner.config();
                    for it in items {
                        if !it.is_temp
                            && !cfg.drops.iter().any(|d| d.eq_ignore_ascii_case(&it.name))
                        {
                            cfg.drops.push(it.name.clone());
                        }
                    }
                    self.bot.runner.update_config(cfg);
                    self.set_status(format!("Added {} items to whitelist", items.len()));
                    ui.close();
                }
                if ui.button("Copy All").on_hover_text("Copy every item name and quantity").clicked() {
                    ui.ctx().copy_text(format_items_clipboard(items));
                    self.set_status("Copied item list");
                    ui.close();
                }
            }
            GrabNodeAction::Item { name, is_temp } => {
                if !*is_temp
                    && ui
                        .button("Add to Whitelist")
                        .on_hover_text("Keep this item when it drops")
                        .clicked()
                {
                    let mut cfg = self.bot.runner.config();
                    if !cfg.drops.iter().any(|d| d.eq_ignore_ascii_case(name)) {
                        cfg.drops.push(name.clone());
                        self.bot.runner.update_config(cfg);
                    }
                    self.set_status(format!("Whitelisted {name}"));
                    ui.close();
                }
                self.menu_wiki_and_copy(ui, name);
            }
        }
    }

    fn menu_wiki_and_copy(&self, ui: &mut Ui, name: &str) {
        if ui.button("Copy Name to Clipboard").on_hover_text("Copy the name to the clipboard").clicked() {
            ui.ctx().copy_text(name.to_string());
            self.set_status(format!("Copied: {name}"));
            ui.close();
        }
        if ui.button("Go to Wiki Page").on_hover_text("Open this item on the AQW Wiki").clicked() {
            let url = format!("https://aqwwiki.wikidot.com/{}", name.replace(' ', "+"));
            ui.ctx().open_url(OpenUrl::new_tab(url));
            ui.close();
        }
        if ui.button("Search on Wiki").on_hover_text("Search the AQW Wiki for this name").clicked() {
            let url = format!(
                "https://aqwwiki.wikidot.com/search:site/q/{}",
                name.replace(' ', "+")
            );
            ui.ctx().open_url(OpenUrl::new_tab(url));
            ui.close();
        }
    }

    fn trigger_load(&self) {
        let raw = self.load_input.trim().to_string();
        match self.load_kind {
            LoadKind::HairShop => {
                if let Ok(id) = raw.parse::<i32>() {
                    grimlite_bot::control::actions::spawn_load_hair_shop(&self.bot, id);
                    self.set_status(format!("Hair shop {id}"));
                } else {
                    self.set_status("Invalid Hair Shop ID");
                }
            }
            LoadKind::Shop => {
                if let Ok(id) = raw.parse::<i32>() {
                    // The same call `shop.load` makes for control clients; a blocked shop is refused.
                    match grimlite_bot::control::actions::spawn_load_shop(&self.bot, id) {
                        Ok(()) => self.set_status(format!("Shop {id}")),
                        Err(_) => self.set_status(format!("Shop {id} is blocked (see the Debug log)")),
                    }
                } else {
                    self.set_status("Invalid Shop ID");
                }
            }
            LoadKind::Quest => {
                let ids = parse_quest_ids(&raw, self.quest_count);
                if ids.is_empty() {
                    self.set_status("Invalid Quest ID");
                    return;
                }
                self.set_status(format!("Loading {} quest(s)", ids.len()));
                grimlite_bot::control::actions::spawn_load_quests(&self.bot, ids);
            }
            LoadKind::ArmorCustomizer => {
                self.bot.spawn_flash_action(
                    "callGameFunction",
                    vec![FlashArg::from("openArmorCustomize")],
                );
                self.set_status("Armor customizer");
            }
        }
    }

    fn trigger_force_accept(&self) {
        let ids = parse_quest_ids(self.load_input.trim(), self.quest_count);
        if ids.is_empty() {
            self.set_status("Invalid Quest ID");
            return;
        }
        let bot = Arc::clone(&self.bot);
        let ghost = self.ghost_accept;
        self.set_status(format!("Force accepting {} quest(s)", ids.len()));
        let _ = std::thread::Builder::new()
            .name("grimlite-force-accept".into())
            .spawn(move || {
                let Some(flash) = bot.flash() else {
                    return;
                };
                grimlite_bot::control::actions::load_quests(&bot, &ids, None);
                std::thread::sleep(Duration::from_millis(900));
                for id in ids {
                    let in_prog = flash
                        .call_bool("isQuestInProgress", &[FlashArg::from(id)])
                        .unwrap_or(false);
                    if !in_prog {
                        let _ = flash.call_bool("acceptQuest", &[FlashArg::from(id)]);
                        std::thread::sleep(Duration::from_millis(if ghost { 500 } else { 900 }));
                    }
                }
            });
    }

    fn trigger_grab(&mut self) {
        if self.grabbing.swap(true, Ordering::AcqRel) {
            return;
        }
        self.selected_key = None;
        self.expanded_keys.clear();
        let bot = Arc::clone(&self.bot);
        let kind = self.grab_kind;
        let order = self.order_by;
        let out = Arc::clone(&self.grabbed);
        let busy = Arc::clone(&self.grabbing);
        let status = Arc::clone(&self.status);
        self.set_status(format!("Grabbing {}...", kind.label()));

        let _ = std::thread::Builder::new()
            .name("grimlite-grabber".into())
            .spawn(move || {
                let nodes = fetch_grabbed(&bot, kind, order);
                let count = nodes.len();
                if let Ok(mut guard) = out.lock() {
                    *guard = nodes;
                }
                if let Ok(mut s) = status.lock() {
                    *s = format!("Grabbed {count} {}", kind.label());
                }
                busy.store(false, Ordering::Release);
            });
    }
}

fn parse_quest_ids(raw: &str, count: i32) -> Vec<i32> {
    if raw.contains(',') {
        raw.split(',')
            .filter_map(|s| s.trim().parse::<i32>().ok())
            .collect()
    } else if let Ok(start) = raw.parse::<i32>() {
        let n = count.clamp(1, 30);
        (0..n).map(|i| start + i).collect()
    } else {
        Vec::new()
    }
}

fn node_matches(node: &GrabNode, query: &str) -> bool {
    if node.label.to_ascii_lowercase().contains(query) {
        return true;
    }
    node.children.iter().any(|c| node_matches(c, query))
}

fn format_items_clipboard(items: &[GrabItemMeta]) -> String {
    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    let qtys: Vec<String> = items.iter().map(|i| i.qty.to_string()).collect();
    format!(
        "\"ItemName\" : \"{}\",\n\"Quantity\" : \"{}\"",
        names.join(","),
        qtys.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use grimlite_bot::script_library::data::{QuestRow, ShopRow};
    use grimlite_bot::state::{QuestInfo, ShopInfo};

    fn quest(id: i32, name: &str) -> IdRow {
        IdRow::new(id, name, String::new(), "From the quest list on this Mac.".to_owned())
    }

    /// Made-up rows, for tests and the saved pictures.
    pub(super) fn made_up() -> KnownIds {
        let mut quests = vec![
            quest(10, "Lost Lantern"),
            quest(101, "Ember Hunt"),
            quest(210, "Ten Small Favors"),
            quest(1010, "The Quiet Mill"),
        ];
        quests.extend((0..2_000).map(|i| quest(20_000 + i, &format!("Sample Quest {}", i + 1))));
        let shop = |id, place: &str| IdRow::new(id, "", place.to_owned(), "From the shop list on this Mac.".to_owned());
        KnownIds { quests, shops: vec![shop(7, "samplemap"), shop(44, "testtown, samplemap"), shop(70, "")] }
    }

    fn found(rows: &[IdRow], query: &str) -> Vec<i32> {
        filter_rows(rows, query).into_iter().map(|i| rows[i].id).collect()
    }

    struct Window {
        ctx: Context,
        w: LoadersWindow,
        texts: Vec<(String, egui::Rect)>,
    }

    impl Window {
        fn new() -> Self {
            let mut w = LoadersWindow::new(Bot::new());
            w.open = true;
            let mut s = Self { ctx: Context::default(), w, texts: Vec::new() };
            s.frames();
            s
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
                events,
                ..Default::default()
            };
            let w = &mut self.w;
            let mut out = self.ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                w.show(&ctx);
            });
            out.textures_delta.clear();
            self.texts = out.shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => {
                    let rect = t.visual_bounding_rect().intersect(c.clip_rect);
                    rect.is_positive().then(|| (t.galley.text().to_owned(), rect))
                }
                _ => None,
            }).collect();
        }

        fn frames(&mut self) {
            for _ in 0..3 {
                self.frame(Vec::new());
            }
        }

        fn click(&mut self, label: &str) {
            let at = self.texts.iter().find(|(t, _)| t == label)
                .unwrap_or_else(|| panic!("no {label} in {:?}", self.texts)).1.center();
            let press = |pressed| egui::Event::PointerButton {
                pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(at)]);
            self.frame(vec![press(true)]);
            self.frame(vec![press(false)]);
            self.frame(vec![egui::Event::PointerGone]);
            self.frames();
        }

        fn shows(&self, text: &str) -> bool {
            self.texts.iter().any(|(t, _)| t == text)
        }

        fn status(&self) -> String {
            self.w.status.lock().unwrap().clone()
        }
    }

    #[test]
    fn the_filter_reads_ids_names_and_maps_with_the_exact_id_first() {
        let ids = made_up();
        let quests = &ids.quests[..4];
        assert_eq!(found(quests, ""), [10, 101, 210, 1010]);
        assert_eq!(found(quests, "10"), [10, 101, 1010, 210]);
        assert_eq!(found(quests, "1010"), [1010]);
        assert_eq!(found(quests, "  HUNT ember "), [101]);
        assert!(found(quests, "ember mill").is_empty());
        assert_eq!(found(&ids.shops, "samplemap"), [7, 44]);
    }

    #[test]
    fn the_tables_give_names_only_where_they_have_them() {
        let mut data = RefData::default();
        data.quests.insert(5, QuestRow {
            id: 5, name: "Lost Lantern".into(), member: false, level: 1, once: false, requirements: Vec::new(), rewards: Vec::new(),
        });
        for id in [9, 3] {
            data.shops.push(ShopRow {
                id, maps: vec!["samplemap".into()], items_seen: vec!["Sample Sword".into()], example_source: "pack/Good/SampleMerge.cs".into(),
            });
        }
        let ids = ids_from(&data);
        assert_eq!((ids.quests[0].id, ids.quests[0].label()), (5, "Lost Lantern"));
        assert_eq!(ids.shops.iter().map(|s| s.id).collect::<Vec<_>>(), [3, 9]);
        // What it sells and the map stand in for the missing name.
        assert!(ids.shops[0].name.is_empty());
        assert_eq!(ids.shops[0].label(), "Sample Sword \u{b7} samplemap");
        assert_eq!(found(&ids.shops, "sword"), [3, 9]);
        let many: Vec<String> = ["#7", "A", "B", "C"].map(String::from).to_vec();
        assert_eq!(shop_place(&many, "X", &[]), "A, B +1");
        assert_eq!(shop_place(&[], "HeadlessHorsemanGear", &["asylum".into()]), "Headless Horseman Gear \u{b7} asylum");
        assert_eq!(shop_place(&[], "CoreDailies", &["xancave".into()]), "xancave");
        assert!(ids.shops[0].source.contains("SampleMerge") && !ids.shops[0].source.contains('/'));
    }

    #[test]
    fn what_the_game_sends_joins_the_lists_and_outlasts_a_later_read() {
        let bot = Bot::new();
        let mut lists = IdLists::new(PathBuf::from("no-such-folder"));
        bot.state.quests.write().insert(300, QuestInfo { id: 300, name: "Night Watch".into(), accepted: false, reqs: Vec::new() });
        *bot.state.shop.write() = Some(ShopInfo { id: 44, name: "Mill Goods".into(), items: Vec::new() });
        lists.look(&bot);
        bot.state.quests.write().clear();
        lists.set(made_up());
        assert_eq!(found(&lists.ids.quests, "night"), [300]);
        assert!(lists.ids.quests.is_sorted_by_key(|r| r.id));
        // The shop has its real name now, and its map still finds it.
        assert_eq!(found(&lists.ids.shops, "mill goods"), [44]);
        assert_eq!(found(&lists.ids.shops, "testtown"), [44]);
        assert_eq!(lists.ids.shops.len(), 3);
        // Nameless data never wipes a name.
        assert!(!add_seen(&mut lists.ids.shops, 44, " "));
    }

    #[test]
    fn without_a_folder_the_lists_in_the_app_are_shown_with_their_source() {
        let mut s = Window::new();
        s.w.lists = IdLists::new(std::env::temp_dir().join("bq-loaders-no-such-folder"));
        let start = Instant::now();
        while !matches!(s.w.lists.reading, Reading::Done) {
            assert!(start.elapsed() < Duration::from_secs(20));
            s.frame(Vec::new());
        }
        s.frames();
        assert!(s.shows("Chipped Tooth"), "{:?}", s.texts);
        let known = known_ids(Path::new("/no/such/folder")).unwrap();
        assert!(known.quests.iter().chain(&known.shops).all(|r| r.source.contains("AQW Wiki, CC BY-SA 3.0")));
    }

    #[test]
    fn damaged_files_leave_empty_lists_that_say_so() {
        let dir = std::env::temp_dir().join(format!("bq-loaders-damaged-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("quests.csv"), "nothing\n").unwrap();
        let mut s = Window::new();
        s.w.lists = IdLists::new(dir.clone());
        let start = Instant::now();
        while !matches!(s.w.lists.reading, Reading::Done) {
            assert!(start.elapsed() < Duration::from_secs(20));
            s.frame(Vec::new());
        }
        std::fs::remove_dir_all(&dir).unwrap();
        s.frames();
        assert!(s.shows("No quest IDs yet. Each quest you load in the game is added here."), "{:?}", s.texts);
    }

    #[test]
    fn choosing_a_row_does_what_typing_the_id_does() {
        let mut s = Window::new();
        // Only the rows in view are drawn.
        let drawn = s.texts.iter().filter(|(t, _)| t.starts_with("Sample Quest")).count();
        assert!((1..60).contains(&drawn), "{drawn} rows drawn");

        s.click("Ember Hunt");
        assert_eq!((s.w.load_input.as_str(), s.status().as_str()), ("101", "Loading 1 quest(s)"));
        s.click("Shop IDs");
        s.click("samplemap");
        assert!(s.w.load_kind == LoadKind::Shop);
        assert_eq!((s.w.load_input.as_str(), s.status().as_str()), ("7", "Shop 7"));

        // An ID that is on no list still loads, and a blocked one is still refused.
        s.w.load_input = "987654".into();
        s.click("Load");
        assert_eq!(s.status(), "Shop 987654");
        let blocked = grimlite_bot::script_library::risk::BLOCKED_SHOP_IDS[0].id;
        add_seen(&mut s.w.lists.ids.shops, blocked, "Sample Blocked");
        s.w.lists.shown_for = None;
        s.frames();
        s.click("Sample Blocked");
        assert_eq!(s.status(), format!("Shop {blocked} is blocked (see the Debug log)"));
    }

    #[test]
    fn typing_in_the_filter_narrows_the_list() {
        let mut s = Window::new();
        s.click("Filter by ID or name");
        s.frame(vec![egui::Event::Text("lantern".into())]);
        s.frames();
        assert!(s.shows("Lost Lantern") && !s.shows("Ember Hunt"), "{:?}", s.texts);
        s.frame(vec![egui::Event::Text("zzz".into())]);
        s.frames();
        assert!(s.texts.iter().any(|(t, _)| t.starts_with("Nothing matches.")), "{:?}", s.texts);
    }
}
