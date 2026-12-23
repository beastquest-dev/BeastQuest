//! Local read-only browser. Pack strings are labels, never commands.
use crate::shell::{ToolSpec, icons::Icon};
use crate::theme::{self, Palette, Space, Type};
use egui::{Context, RichText, Ui};
use grimlite_bot::Bot;
use grimlite_bot::control::actions;
use grimlite_bot::guide::{Claim, Entry, Guide, Kind, Section};
use grimlite_bot::state::{PlayerSnapshot, SimpleItem};
use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[cfg(not(test))]
use grimlite_bot::guide::installed;

#[cfg(test)]
thread_local! {
    static FIXTURE: std::cell::OnceCell<&'static Guide> = const { std::cell::OnceCell::new() };
}

#[cfg(test)]
fn installed() -> &'static Guide {
    static EMPTY: std::sync::LazyLock<Guide> = std::sync::LazyLock::new(Guide::default);
    FIXTURE.with(|f| f.get().copied().unwrap_or(&EMPTY))
}

pub(crate) fn spec() -> Option<&'static ToolSpec> {
    static TOOL: ToolSpec = ToolSpec {
        window_id: "beastquest_tips",
        label: "Tips",
        hint: "Browse advice on classes, cosmetics, reputations and more",
        icon: Icon::Book,
        section: crate::shell::Section::Tools,
    };
    (!installed().is_empty()).then_some(&TOOL)
}

fn title(section: Section) -> &'static str {
    match section {
        Section::Classes => "Classes",
        Section::Cosmetics => "Cosmetics",
        Section::Reputations => "Reputations",
        Section::Farming => "Farming",
        Section::More => "More",
    }
}

fn key(s: &str) -> String {
    s.trim().to_lowercase()
}

type Ranks = HashMap<String, u32>;

fn ranks(values: &[serde_json::Value]) -> Ranks {
    // Same read as the bot's faction condition. Missing values are unknown.
    values
        .iter()
        .filter_map(|v| {
            let name = key(v.get("sName")?.as_str()?);
            let rank = u32::try_from(v.get("iRank")?.as_u64()?).ok()?;
            Some((name, rank))
        })
        .collect()
}

#[derive(Default)]
struct RankRead {
    player: String,
    pending: Option<mpsc::Receiver<Ranks>>,
    last: Option<Instant>,
    values: Ranks,
}

impl RankRead {
    fn update(&mut self, bot: &Bot, player: &PlayerSnapshot, visible: bool) {
        if !player.logged_in || player.username != self.player {
            *self = Self::default();
            if !player.logged_in {
                return;
            }
            self.player.clone_from(&player.username);
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(values) => self.values = values,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.values.clear(),
            }
            self.pending = None;
        }
        if !visible
            || self
                .last
                .is_some_and(|t| t.elapsed() < Duration::from_secs(15))
        {
            return;
        }
        self.last = Some(Instant::now());
        let Some(flash) = bot.flash() else { return };
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let _ = std::thread::Builder::new()
            .name("read-factions".into())
            .spawn(move || {
                if let Ok(values) = flash.get::<Vec<serde_json::Value>>("world.myAvatar.factions") {
                    let _ = tx.send(ranks(&values));
                }
            });
    }
}

fn owned(items: &[SimpleItem], name: &str) -> Option<&'static str> {
    let name = key(name);
    let mut found = None;
    for item in items {
        let candidate = item.name.trim();
        if candidate.eq_ignore_ascii_case(&name)
            || (!candidate.is_ascii() && key(candidate) == name)
        {
            if item.equipped {
                return Some("Wearing");
            }
            found = Some("Owned");
        }
    }
    found
}

fn destination(e: &Entry) -> Option<&str> {
    let map = e.name.trim();
    (e.kind == Kind::Map
        && (1..=64).contains(&map.len())
        && map.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    .then_some(map)
}

struct Row {
    entry: &'static Entry,
    name: String,
    group: &'static str,
    mine: bool,
}

impl Row {
    fn new(entry: &'static Entry, class: &str) -> Self {
        let name = key(&entry.name);
        let group = entry.topic.strip_prefix("Cosmetics: ").unwrap_or_default();
        let mine = entry.kind == Kind::Class && name == class;
        Self {
            entry,
            name,
            group,
            mine,
        }
    }

    fn badge(&self, bot: &Bot, ranks: &Ranks) -> Option<String> {
        if self.mine {
            return Some("Your class".into());
        }
        let e = self.entry;
        if e.kind == Kind::Reputation {
            return ranks.get(&self.name).map(|r| format!("Your rank {r}"));
        }
        if e.section() != Section::Cosmetics {
            return None;
        }
        let item = if e.kind == Kind::Item {
            e.name.as_str()
        } else if self.group == "Sets" {
            let (slot, value) = e.advice.split_once(": ")?;
            if !matches!(
                slot,
                "Armor" | "Weapon" | "Helm" | "Hat" | "Cape" | "Pet" | "Rune" | "Misc"
            ) {
                return None;
            }
            value
        } else {
            return None;
        };
        owned(&bot.state.inventory.read(), item).map(str::to_owned)
    }
}

struct Browser {
    section: Section,
    query: String,
    class: String,
    rows: Vec<Row>,
    // Estimated offsets until each wrapped row is visible and can be measured.
    offsets: Vec<f32>,
    width: f32,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            section: Section::Classes,
            query: String::new(),
            class: String::new(),
            rows: vec![],
            offsets: vec![],
            width: 0.0,
        }
    }
}

impl Browser {
    fn filter(&mut self, guide: &'static Guide, class: String) {
        self.class = class;
        self.rows.clear();
        let row = |e| Row::new(e, &self.class);
        if self.query.trim().is_empty() {
            self.rows.extend(guide.list(self.section).map(row));
        } else {
            self.rows.extend(guide.search(&self.query).map(row));
        }
        // Stable ties keep the reader's newest-first dates and source order within each topic.
        self.rows.sort_by(|a, b| {
            let order = |r: &Row| {
                let section = r.entry.section();
                // Show the shared route before individual unlocks without assigning it to any faction.
                let later = if section == Section::Reputations {
                    r.entry.kind == Kind::Reputation
                } else {
                    r.entry.kind == Kind::General
                };
                (section, !r.mine, later, r.group)
            };
            order(a)
                .cmp(&order(b))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.entry.topic.cmp(&b.entry.topic))
        });
        self.offsets.clear();
    }

    fn controls(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let searching = !self.query.trim().is_empty();
        theme::dropdown(
            ui,
            "section",
            if searching {
                "All sections"
            } else {
                title(self.section)
            },
            ui.available_width(),
            |ui| {
                for section in Section::ALL {
                    if ui
                        .selectable_label(!searching && section == self.section, title(section))
                        .clicked()
                    {
                        self.section = section;
                        self.query.clear();
                        changed = true;
                        ui.close();
                    }
                }
            },
        );
        changed |= theme::text_input(
            ui,
            &mut self.query,
            "Search all sections",
            ui.available_width(),
        )
        .changed();
        changed
    }

    fn show(&mut self, ui: &mut Ui, bot: &Arc<Bot>, read: &mut RankRead) {
        theme::comfortable(ui);
        let snap = bot.player_snapshot();
        let class = if snap.logged_in {
            key(&snap.class_name)
        } else {
            String::new()
        };
        let changed = self.controls(ui) || self.offsets.is_empty() || self.class != class;
        if changed {
            self.filter(installed(), class);
        }
        read.update(
            bot,
            &snap,
            self.section == Section::Reputations || !self.query.trim().is_empty(),
        );
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_viewport(ui, |ui, viewport| {
            if self.rows.is_empty() {
                theme::empty_state(ui, "No tips found. Try another section or search.");
            }
            self.visible(ui, viewport, |ui, row, heading| {
                let badge = snap
                    .logged_in
                    .then(|| row.badge(bot, &read.values))
                    .flatten();
                if let Some(map) = draw(ui, row, heading, badge.as_deref(), snap.logged_in)
                    && let Some(target) = actions::travel_target(map, "", "", None, &snap.map)
                {
                    actions::spawn_travel(bot, target);
                }
            });
        });
    }

    fn visible(
        &mut self,
        ui: &mut Ui,
        viewport: egui::Rect,
        mut paint: impl FnMut(&mut Ui, &Row, bool),
    ) {
        let width = ui.available_width();
        if self.offsets.is_empty() || self.width != width {
            self.width = width;
            self.offsets = (0..=self.rows.len())
                .map(|i| i as f32 * Space::CONTROL_H * 4.0)
                .collect();
        }
        let start = self
            .offsets
            .partition_point(|y| *y <= viewport.top())
            .saturating_sub(1);
        let origin = ui.cursor().top();
        ui.add_space(self.offsets[start]);
        let mut delta = 0.0;
        let mut end = start;
        for (i, row) in self.rows.iter().enumerate().skip(start) {
            if ui.cursor().top() - origin >= viewport.bottom() {
                break;
            }
            let heading = i == 0
                || self.rows[i - 1].name != row.name
                || self.rows[i - 1].entry.topic != row.entry.topic
                || self.rows[i - 1].entry.section() != row.entry.section();
            ui.push_id(i, |ui| paint(ui, row, heading));
            end = i + 1;
            let bottom = ui.cursor().top() - origin;
            delta = bottom - self.offsets[end];
            self.offsets[end] = bottom;
        }
        if delta != 0.0 {
            for y in &mut self.offsets[end + 1..] {
                *y += delta;
            }
        }
        ui.set_min_height(self.offsets[self.rows.len()]);
    }
}

fn draw(
    ui: &mut Ui,
    row: &Row,
    heading: bool,
    badge: Option<&str>,
    logged_in: bool,
) -> Option<&'static str> {
    let e = row.entry;
    let mut travel = None;
    theme::card(ui, "", |ui| {
        theme::comfortable_list(ui);
        if heading {
            ui.label(
                RichText::new(e.name.trim())
                    .size(Type::TITLE)
                    .strong()
                    .color(Palette::TEXT_TITLE),
            );
            ui.label(
                RichText::new(&e.topic)
                    .size(Type::NOTE)
                    .color(Palette::TEXT_MUTED),
            );
        } else {
            ui.label(
                RichText::new(format!("{}  ·  {}", e.name.trim(), e.topic))
                    .size(Type::CAPTION)
                    .color(Palette::TEXT_MUTED),
            );
        }
        if let Some(mark) = badge {
            ui.label(
                RichText::new(mark)
                    .size(Type::NOTE)
                    .color(Palette::ACCENT_BRAND),
            );
        }
        ui.label(&e.advice);
        let claim = if e.claim == Claim::Opinion {
            "opinion"
        } else {
            "fact"
        };
        ui.label(
            RichText::new(format!("{}  ·  {claim}", e.source_date))
                .size(Type::CAPTION)
                .color(Palette::TEXT_MUTED),
        );
        if logged_in
            && let Some(map) = destination(e)
            && theme::secondary_btn(ui, &format!("Travel to /{map}")).clicked()
        {
            travel = Some(map);
        }
    });
    travel
}

pub(crate) struct TipsWindow {
    pub open: bool,
    bot: Arc<Bot>,
    browser: Browser,
    read: RankRead,
}

impl TipsWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            open: false,
            bot,
            browser: Browser::default(),
            read: RankRead::default(),
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open || installed().is_empty() {
            if self.read.last.is_some() {
                self.read = RankRead::default();
            }
            return;
        }
        crate::show_detached_window_sized(
            ctx,
            "beastquest_tips",
            "Tips",
            [360.0, 470.0],
            Some([260.0, 230.0]),
            &mut self.open,
            |ui| self.browser.show(ui, &self.bot, &mut self.read),
        );
    }
}

#[cfg(test)]
mod tests;
