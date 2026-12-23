//! Views of one library. Browsing and suggestions are deliberately independent. In
//! particular changing rooms never changes the selected file or the list's scroll id.
use super::*;
use crate::shell::icons::{self, Icon};
use crate::theme::{Palette, Space, Type};
pub(super) use grimlite_bot::script_library::discovery::file_name;
use grimlite_bot::script_library::discovery::{Browse, Fit, Group, Guide, Here, Standings};
use grimlite_bot::script_library::item_index::plain_name;
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub(super) enum Row {
    Section(String, usize),
    Item(usize),
}

#[derive(Default)]
pub(super) struct Browser {
    pub catalog: Catalog,
    /// What ran here and what its author updated lately; orders a goal, never approves.
    pub standings: Standings,
    pub browse: Browse,
    applied: Option<Browse>,
    pub groups: Vec<Group>,
    pub rows: Vec<Row>,
    pub here: Option<Here>,
    pub nearby: Vec<(usize, Fit)>,
    pub compare: bool,
    pub narrow_details: bool,
    pub source_panel: bool,
    grouped_by_source: bool,
    skua_ready: Option<bool>,
}

pub(crate) fn location(bot: &Bot) -> Option<Here> {
    let player = bot.state.player.read();
    if !player.logged_in || player.map_loading || !player.loaded || player.map.is_empty() {
        return None;
    }
    let (map, cell, pad) = (player.map.clone(), player.cell.clone(), player.pad.clone());
    let target = (!player.target_is_player
        && player.target_hp > 0
        && !player.target_name.is_empty()
        && (player.target_cell.is_empty() || player.target_cell.eq_ignore_ascii_case(&cell)))
    .then(|| player.target_name.clone());
    drop(player);
    let mut monsters: Vec<_> = bot
        .state
        .monsters
        .read()
        .iter()
        .filter(|m| !cell.is_empty() && m.hp > 0 && m.cell.eq_ignore_ascii_case(&cell))
        .map(|m| m.name.clone())
        .collect();
    monsters.extend(target);
    Here::new(&map, &cell, &pad, monsters)
}

impl Browser {
    /// Returns whether the filtered list changed. A location-only update leaves it intact.
    pub fn refresh(
        &mut self,
        lib: &Library,
        matches: &[usize],
        state: &ScriptsState,
        force: bool,
        bot: &Bot,
    ) -> bool {
        let ready = skua::skua_runner_available();
        let rebuild = force
            || self.skua_ready != Some(ready)
            || self.applied.as_ref() != Some(&self.browse)
            || self.grouped_by_source != self.source_panel;
        if rebuild {
            self.skua_ready = Some(ready);
            self.catalog.set_skua_available(lib, ready);
            self.grouped_by_source = self.source_panel;
            self.groups = self.catalog.groups(lib, matches, &self.browse, state);
            if self.browse.goal != Goal::All {
                self.catalog.best_first(&mut self.groups, &self.standings);
            }
            self.rows.clear();
            if self.source_panel {
                let mut sections = std::collections::BTreeMap::new();
                for (slot, group) in self.groups.iter().enumerate() {
                    let guide = &self.catalog.guides[group.versions[0]];
                    let source = self
                        .browse
                        .source
                        .as_deref()
                        .unwrap_or_else(|| guide.source());
                    let kind = if self.browse.goal == Goal::Storylines {
                        guide.story
                    } else {
                        None
                    };
                    let key = (
                        !state.preferred_sources.contains(source),
                        source,
                        kind.map(Story::label),
                    );
                    sections
                        .entry(key)
                        .or_insert_with(Vec::new)
                        .push(Row::Item(slot));
                }
                for ((_, source, kind), rows) in sections {
                    let label = kind
                        .map_or_else(|| source.to_owned(), |kind| format!("{source}  ·  {kind}"));
                    self.rows.push(Row::Section(label, rows.len()));
                    self.rows.extend(rows);
                }
            } else if self.browse.goal == Goal::Storylines && self.browse.also.is_none() {
                for kind in [Story::Saga, Story::Chapter] {
                    let section = self.rows.len();
                    self.rows
                        .extend(self.groups.iter().enumerate().filter_map(|(slot, group)| {
                            (self.catalog.guides[group.versions[0]].story == Some(kind))
                                .then_some(Row::Item(slot))
                        }));
                    let n = self.rows.len() - section;
                    if n > 0 {
                        self.rows
                            .insert(section, Row::Section(kind.label().to_owned(), n));
                    }
                }
            } else {
                self.rows.extend((0..self.groups.len()).map(Row::Item));
            }
            self.applied = Some(self.browse.clone());
        }
        let here = location(bot);
        if rebuild || here != self.here {
            self.here = here;
            self.nearby = self
                .here
                .as_ref()
                .map(|h| self.catalog.nearby(lib, &self.groups, h, state))
                .unwrap_or_default();
        }
        rebuild
    }

    fn select_goal(&mut self, goal: Goal) {
        if self.browse.goal != goal {
            self.browse.story = None;
        }
        self.browse.also = None;
        self.browse.item = None;
        self.browse.goal = goal;
        self.narrow_details = false;
    }

    pub fn variants(&self, idx: usize) -> &[usize] {
        self.groups
            .iter()
            .find(|group| group.versions.contains(&idx))
            .map(|group| group.versions.as_slice())
            .unwrap_or_default()
    }
}

fn dropdown(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<String>,
    options: &BTreeSet<String>,
    width: f32,
) {
    let current = value.as_deref().unwrap_or(label).to_owned();
    theme::dropdown(ui, label, current, width, |ui| {
        if ui.selectable_label(value.is_none(), label).clicked() {
            *value = None;
        }
        for option in options {
            if ui
                .selectable_label(value.as_ref() == Some(option), option)
                .clicked()
            {
                *value = Some(option.clone());
            }
        }
    });
}

impl ScriptsWindow {
    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        // When a running script takes up the top of a short dock, spend one
        // row on goal selection. Keep the search, current map and results in view.
        let compact = ui.available_height() < 375.0;
        ui.horizontal(|ui| {
            if compact {
                let current = self.browser.browse.goal;
                theme::dropdown(
                    ui,
                    "scripts_goal",
                    format!("Goal  ·  {}", current.label()),
                    148.0,
                    |ui| {
                        // Two short columns fit on either side of the picker, even
                        // when the active run places it midway down the window.
                        ui.set_min_width(234.0);
                        egui::Grid::new("script_goal_choices")
                            .num_columns(2)
                            .show(ui, |ui| {
                                for pair in Goal::ALL.chunks(2) {
                                    for &goal in pair {
                                        if ui
                                            .selectable_label(current == goal, goal.label())
                                            .clicked()
                                        {
                                            self.browser.select_goal(goal);
                                            ui.close();
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    },
                );
            } else {
                ui.label(
                    RichText::new("Choose a goal")
                        .size(Type::SUBHEADING)
                        .strong()
                        .color(Palette::TEXT_TITLE),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.tools_menu(ui);
                let active =
                    self.browser.browse.source.is_some() || self.browser.browse.creator.is_some();
                if theme::nav_item(ui, self.browser.source_panel || active, "Collections").clicked()
                {
                    self.browser.source_panel = !self.browser.source_panel;
                }
            });
        });
        if !compact {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(Space::XXS, Space::XS);
                for goal in Goal::ALL {
                    if theme::nav_item(ui, self.browser.browse.goal == goal, goal.label()).clicked()
                    {
                        self.browser.select_goal(goal);
                    }
                }
            });
        }
        if self.browser.browse.goal == Goal::Storylines && self.browser.browse.also.is_none() {
            ui.horizontal_wrapped(|ui| {
                if theme::nav_item(ui, self.browser.browse.story.is_none(), "Both").clicked() {
                    self.browser.browse.story = None;
                }
                for kind in [Story::Saga, Story::Chapter] {
                    if theme::nav_item(ui, self.browser.browse.story == Some(kind), kind.label())
                        .clicked()
                    {
                        self.browser.browse.story = Some(kind);
                    }
                }
            });
        }
        if self.browser.source_panel {
            self.collections(ui);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            let wide = ui.available_width() >= 590.0 && !self.browser.source_panel;
            let width = (ui.available_width() - if wide { 442.0 } else { 264.0 }).max(124.0);
            theme::text_input(
                ui,
                &mut self.filter.query,
                "Search scripts, maps, items",
                width,
            )
            .on_hover_text("Search by title, item, map, tags, collection or author");
            let fmt_text = self
                .filter
                .format
                .map_or("All formats", ScriptFormat::label);
            theme::dropdown(ui, "scripts_fmt", fmt_text, 115.0, |ui| {
                ui.selectable_value(&mut self.filter.format, None, "All formats");
                for format in ScriptFormat::ALL {
                    ui.selectable_value(&mut self.filter.format, Some(format), format.label());
                }
            });
            let extra = self.filter.category.is_some()
                || self.filter.favorites_only
                || self.browser.browse.source.is_some()
                || self.browser.browse.creator.is_some();
            if wide {
                dropdown(
                    ui,
                    "All collections",
                    &mut self.browser.browse.source,
                    &self.browser.catalog.sources,
                    156.0,
                );
            }
            ui.menu_button(if extra { "Filters +" } else { "Filters" }, |ui| {
                theme::checkbox(ui, &mut self.filter.favorites_only, "Favorites only");
                ui.separator();
                ui.label(
                    RichText::new("Library category")
                        .small()
                        .color(Palette::TEXT_MUTED),
                );
                ui.selectable_value(&mut self.filter.category, None, "All categories");
                for cat in Category::ALL {
                    ui.selectable_value(&mut self.filter.category, Some(cat), cat.label());
                }
                ui.separator();
                if ui.button("Collections and creators").clicked() {
                    self.browser.source_panel = true;
                    ui.close();
                }
            });
            if (self.filter != Filter::default() || extra)
                && ui
                    .button("Clear")
                    .on_hover_text("Clear search and filters. Keep this goal.")
                    .clicked()
            {
                self.clear_filters();
            }
        });
        self.refilter_if_needed();
        if !self.browser.source_panel {
            self.nearby_strip(ui, compact);
        }
    }

    pub fn clear_filters(&mut self) {
        self.filter = Filter::default();
        self.browser.browse.source = None;
        self.browser.browse.creator = None;
        self.browser.browse.story = None;
    }

    fn collections(&mut self, ui: &mut Ui) {
        let mut changed = false;
        theme::card(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| {
                dropdown(
                    ui,
                    "All collections",
                    &mut self.browser.browse.source,
                    &self.browser.catalog.sources,
                    190.0,
                );
                dropdown(
                    ui,
                    "All creators",
                    &mut self.browser.browse.creator,
                    &self.browser.catalog.creators,
                    156.0,
                );
                if ui.button("Done").clicked() {
                    self.browser.source_panel = false;
                }
            });
            ui.horizontal_wrapped(|ui| {
                let b = &self.browser.browse;
                if let Some(source) = &b.source {
                    changed |= preference(
                        ui,
                        &mut self.state.preferred_sources,
                        source,
                        "Prefer collection",
                    );
                }
                if let Some(creator) = &b.creator {
                    changed |= preference(
                        ui,
                        &mut self.state.preferred_creators,
                        creator,
                        "Prefer creator",
                    );
                }
                if b.source.is_none() && b.creator.is_none() {
                    ui.label(
                        RichText::new(
                            "Choose a collection or a credited creator to make it a preference.",
                        )
                        .small()
                        .color(Palette::TEXT_MUTED),
                    );
                }
            });
        });
        if changed {
            self.save_state();
            self.applied = None;
        }
    }

    fn tools_menu(&mut self, ui: &mut Ui) {
        let updates = library_updates::update_count();
        ui.menu_button(
            if updates > 0 {
                format!("Tools ({updates})")
            } else {
                "Tools".into()
            },
            |ui| {
                if ui.button("Make my own").clicked() {
                    self.farm.go(farm::Page::Make);
                    ui.close();
                }
                if ui.button("New quest chain").clicked() {
                    self.chain_editor.open_new();
                    ui.close();
                }
                if ui.button("Drop filter").clicked() {
                    self.drop_filter.open = true;
                    ui.close();
                }
                if ui.button("Skills").on_hover_text("Opens Smart Combat, where each class keeps its skills").clicked() {
                    self.farm.link = Some(farm::Link::SmartCombat);
                    ui.close();
                }
                if ui.button("Private room").on_hover_text("Opens Fast Travel, where the room for your own jumps is set").clicked() {
                    self.farm.link = Some(farm::Link::FastTravel);
                    ui.close();
                }
                ui.separator();
                if ui.button("Reload library").clicked() {
                    self.reload(ui.ctx());
                    ui.close();
                }
                if ui.button("Updates").clicked() {
                    self.updates.open = true;
                    ui.close();
                }
            },
        );
    }

    fn nearby_strip(&mut self, ui: &mut Ui, compact: bool) {
        if !matches!(self.load, LoadState::Ready(_)) {
            return;
        }
        let mut pick = None;
        let b = &self.browser;
        let location = b.here.as_ref().map(|h| {
            [h.map.as_str(), h.cell.as_str(), h.pad.as_str()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("  ·  ")
        });
        egui::Frame::new()
            .fill(Palette::BG_SURFACE)
            .inner_margin(theme::Pad::ROW)
            .corner_radius(theme::Radius::SMALL)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !compact {
                    ui.set_min_height(Space::CONTROL_H * 2.0 + ui.spacing().item_spacing.y);
                }
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(Space::LG), Sense::hover());
                    icons::paint(ui.painter(), rect, Icon::Travel, Palette::ACCENT_BRAND);
                    let text = location.as_ref().map_or_else(
                        || "Waiting for a map".to_string(),
                        |s| format!("Near you  ·  {s}"),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(text)
                                .size(Type::NOTE)
                                .color(Palette::ACCENT_BRAND),
                        )
                        .truncate(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if compact && b.nearby.is_empty() && location.is_some() {
                            ui.label(
                                RichText::new("No nearby matches")
                                    .small()
                                    .color(Palette::TEXT_MUTED),
                            );
                        } else if !b.nearby.is_empty() {
                            ui.menu_button(format!("{} nearby", b.nearby.len()), |ui| {
                                ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                                    ui.set_max_width(320.0);
                                    for (idx, fit) in &b.nearby {
                                        let title = &b.catalog.guides[*idx].title;
                                        if ui
                                            .selectable_label(
                                                self.selected == Some(*idx),
                                                format!("{title}  ·  {}", fit.label()),
                                            )
                                            .clicked()
                                        {
                                            pick = Some(*idx);
                                            ui.close();
                                        }
                                    }
                                });
                            });
                        }
                    });
                });
                if compact {
                    return;
                }
                if b.nearby.is_empty() {
                    let text = if location.is_none() {
                        "Browse now. Suggestions appear when your map loads."
                    } else {
                        "No nearby matches for this view. Browse the library below."
                    };
                    ui.add(
                        egui::Label::new(RichText::new(text).small().color(Palette::TEXT_MUTED))
                            .truncate(),
                    );
                } else {
                    let count =
                        b.nearby
                            .len()
                            .min(if ui.available_width() >= 640.0 { 2 } else { 1 });
                    ui.columns(count, |columns| {
                        for (col, (idx, fit)) in columns.iter_mut().zip(&b.nearby) {
                            let name = &b.catalog.guides[*idx].title;
                            let line = format!("{}  ·  {name}", fit.label());
                            if col
                                .add(egui::Button::new(&line).truncate().min_size(egui::vec2(
                                    col.available_width(),
                                    Space::CONTROL_H_COMPACT,
                                )))
                                .on_hover_text(format!("Preview {name}\n{}", fit.label()))
                                .clicked()
                            {
                                pick = Some(*idx);
                            }
                        }
                    });
                }
            });
        if let Some(idx) = pick {
            self.select(idx);
        }
    }
}

fn preference(ui: &mut Ui, set: &mut BTreeSet<String>, name: &str, text: &str) -> bool {
    let mut checked = set.contains(name);
    let original = checked;
    theme::checkbox(ui, &mut checked, text)
        .on_hover_text("Prefer this version among similar matches.");
    if checked == original {
        return false;
    }
    if checked {
        set.insert(name.to_owned());
    } else {
        set.remove(name);
    }
    true
}

fn sample(values: &[String], count: usize) -> String {
    let mut text = values[..values.len().min(count)].join(", ");
    if values.len() > count {
        text.push_str(&format!(" +{} more", values.len() - count));
    }
    text
}

pub(super) fn summary(ui: &mut Ui, guide: &Guide, changed: bool) {
    if guide.helper {
        ui.label(
            RichText::new("Shared Skua code. Choose a script with a starting point to run it.")
                .color(Palette::TEXT_MUTED),
        );
        return;
    }
    if changed {
        ui.label(RichText::new(if gate::asks() {
            "The file changed since it was indexed. Review the current source and approval details."
        } else {
            "The file changed since it was indexed. Look at its current steps before you run it."
        })
            .color(Palette::WARNING));
        return;
    }
    if !guide.description.is_empty() {
        ui.label(RichText::new(&guide.description).size(Type::NOTE));
    }
    let reward = if !guide.rewards.is_empty() {
        sample(&guide.rewards, 2)
    } else if !guide.quests.is_empty() {
        format!(
            "Quest progress · {} known {}",
            guide.quests.len(),
            if guide.quests.len() == 1 {
                "quest"
            } else {
                "quests"
            }
        )
    } else if guide.story.is_some() {
        "Story progress".to_owned()
    } else {
        "Not specified".to_owned()
    };
    let requirements = if guide.requires.is_empty() {
        "Not specified".to_owned()
    } else {
        guide.requires.join(" · ")
    };
    let mut maps: Vec<_> = guide.destinations.iter().cloned().collect();
    maps.extend(
        guide
            .maps
            .iter()
            .filter(|m| !guide.destinations.contains(*m))
            .cloned(),
    );
    let travel = if maps.is_empty() {
        "Route unknown".to_owned()
    } else {
        sample(&maps, 3)
    };
    theme::card(ui, "", |ui| {
        let width = (ui.available_width() - 85.0).max(80.0);
        egui::Grid::new("before_run")
            .num_columns(2)
            .spacing(Space::GRID)
            .min_col_width(56.0)
            .max_col_width(width)
            .show(ui, |ui| {
                for (label, text) in [
                    ("Reward", reward),
                    ("Requires", requirements),
                    ("Travel", travel),
                ] {
                    ui.label(RichText::new(label).small().color(Palette::TEXT_MUTED));
                    ui.label(RichText::new(text).size(Type::NOTE));
                    ui.end_row();
                }
            });
        if maps.len() > 3 || !guide.quests.is_empty() || guide.rewards.len() > 2 {
            ui.collapsing("Route and quest details", |ui| {
                if !guide.destinations.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Main maps · {}",
                            guide
                                .destinations
                                .iter()
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                        .small(),
                    );
                }
                let others = &maps[guide.destinations.len()..];
                if !others.is_empty() {
                    ui.label(
                        RichText::new(format!("Possible stops · {}", others.join(", "))).small(),
                    );
                }
                if !guide.quests.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Quest IDs · {}",
                            guide
                                .quests
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                        .small(),
                    );
                }
                if !guide.rewards.is_empty() {
                    ui.label(
                        RichText::new(format!("Possible items · {}", guide.rewards.join(", ")))
                            .small(),
                    );
                }
                ui.label(
                    RichText::new(
                        "These clues come from the script. Your progress can change the route.",
                    )
                    .small()
                    .color(Palette::TEXT_MUTED),
                );
            });
        }
    });
}

impl ScriptsWindow {
    pub(super) fn preview_scroll(&mut self, ui: &mut Ui) {
        let id = self.selected;
        ScrollArea::vertical()
            .id_salt(("scripts_preview", id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                if id.is_some() {
                    self.details(ui);
                } else {
                    self.welcome(ui);
                }
            });
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let LoadState::Ready(lib) = &self.load else {
            return;
        };
        let mut pick = None;
        let first = self
            .browser
            .nearby
            .first()
            .map(|(idx, fit)| (*idx, fit.label()))
            .or_else(|| {
                self.browser
                    .groups
                    .iter()
                    .filter_map(|g| g.versions.first())
                    .find(|i| {
                        let g = &self.browser.catalog.guides[**i];
                        g.recommendable()
                    })
                    .map(|&idx| (idx, "First match"))
            });
        if let Some((idx, reason)) = first {
            let guide = &self.browser.catalog.guides[idx];
            let entry = &lib.entries[idx].entry;
            theme::card(ui, "", |ui| {
                ui.label(RichText::new(reason).small().color(Palette::ACCENT_BRAND));
                ui.label(
                    RichText::new(&guide.title)
                        .size(Type::SUBHEADING)
                        .color(Palette::TEXT_TITLE),
                );
                ui.label(
                    RichText::new(format!("{}  ·  {}  ·  {}", entry.format.label(), file_name(entry), guide.source()))
                        .small()
                        .color(Palette::TEXT_MUTED),
                );
                if !guide.what.is_empty() {
                    ui.label(RichText::new(plain_name(&guide.what, 140)).size(Type::NOTE));
                } else {
                    ui.label(
                        RichText::new("Preview the steps to see what this script does.")
                            .size(Type::NOTE),
                    );
                }
                ui.add_space(Space::XS);
                if theme::primary_btn(ui, "Preview script").clicked() {
                    pick = Some(idx);
                }
            });
        }
        ui.add_space(Space::SM);
        ui.label(
            RichText::new("How it works")
                .strong()
                .color(Palette::TEXT_TITLE),
        );
        for (n, text) in [
            ("1", "Choose a goal or pick a script near you."),
            (
                "2",
                "Check the reward, requirements and travel. Compare versions when available.",
            ),
            (
                "3",
                if gate::asks() {
                    "Press Run when ready. New or changed scripts ask for approval first."
                } else {
                    "Press Run when ready. It starts at once."
                },
            ),
        ] {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(n).color(Palette::ACCENT_BRAND));
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .size(Type::NOTE)
                            .color(Palette::TEXT_MUTED),
                    )
                    .wrap(),
                );
            });
        }
        if let Some(idx) = pick {
            self.select(idx);
        }
    }
}
