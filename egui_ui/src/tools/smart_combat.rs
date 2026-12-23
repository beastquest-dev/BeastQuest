//! Smart Combat Config window — customizable per-class rotation rules & safety guards.

use crate::{show_detached_window_sized, theme};
use egui::{ComboBox, Context, DragValue, RichText, ScrollArea, TextEdit, Ui};
use grimlite_bot::Bot;
use grimlite_bot::engine::skill_rules::suggest::{Fight, OwnerSetups, PickOutcome, Setup, Suggestion, suggest};
use grimlite_bot::smart_combat::{
    CompareOp, ConditionKind, CounterAction, MAX_SKILL_IDX, RotationMode, SmartClassProfile,
    SmartCondition, SmartGuard, SmartRule, default_class_profiles, find_matching_profile,
};
use std::sync::Arc;

pub struct SmartCombatWindow {
    bot: Arc<Bot>,
    pub open: bool,
    profiles: Vec<SmartClassProfile>,
    loaded: bool,
    selected_idx: usize,
    search: String,
    aliases_buf: String,
    last_selected_for_buf: Option<usize>,
    dirty: bool,
    status: String,
    /// "Restore built-in classes" was pressed; the confirm dialog is up.
    confirm_restore: bool,
    /// Index into [`Fight::ALL`]: what the person says they are fighting.
    fight: usize,
    /// The owner's own setups file, read each time the window opens.
    owner: Option<OwnerSetups>,
}

impl SmartCombatWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            bot,
            open: false,
            profiles: Vec::new(),
            loaded: false,
            selected_idx: 0,
            confirm_restore: false,
            search: String::new(),
            aliases_buf: String::new(),
            last_selected_for_buf: None,
            dirty: false,
            status: String::new(),
            fight: 0,
            owner: None,
        }
    }

    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.profiles = self.bot.smart_combat_store.profiles();
        self.loaded = true;
        self.selected_idx = 0;
        self.last_selected_for_buf = None;
    }

    fn sync_aliases_buf(&mut self) {
        if self.last_selected_for_buf != Some(self.selected_idx) {
            self.last_selected_for_buf = Some(self.selected_idx);
            self.aliases_buf = self
                .profiles
                .get(self.selected_idx)
                .map(|p| p.aliases.join(", "))
                .unwrap_or_default();
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            self.owner = None;
            return;
        }
        self.ensure_loaded();
        let player = self.bot.state.snapshot();
        let mut equipped_class = player.class_name.trim().to_string();
        if equipped_class.is_empty() {
            equipped_class = self.bot.smart_combat.lock().last_class_raw.clone();
        }

        let mut open = self.open;
        show_detached_window_sized(
            ctx,
            "grimlite_smart_combat",
            "Smart Combat",
            [780.0, 540.0],
            Some([620.0, 400.0]),
            &mut open,
            |ui| {
                crate::theme::comfortable(ui);

                ui.label(
                    RichText::new(
                        "Set which skills your class uses, in what order, and when to hold back.",
                    )
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
                );
                ui.add_space(crate::theme::Space::XXS);
                self.show_suggestion(ui, &equipped_class, player.class_rank);
                ui.add_space(crate::theme::Space::XS);

                egui::Panel::left("smart_combat_left_list")
                    .default_size(205.0)
                    .min_size(175.0)
                    .max_size(260.0)
                    .show(ui, |ui| {
                        self.show_left_panel(ui, &equipped_class);
                    });

                egui::CentralPanel::default().show(ui, |ui| {
                    self.show_right_panel(ui, &equipped_class);
                });
            },
        );
        self.open = open;
        if self.confirm_restore {
            match theme::confirm_dialog(
                ctx,
                "beastquest_restore_classes",
                "Restore built-in classes?",
                "Every class goes back to its built-in setup. Classes you added or changed are replaced, and this cannot be undone.",
                "Restore",
                true,
            ) {
                theme::ConfirmAction::Confirmed => {
                    self.confirm_restore = false;
                    self.restore_defaults();
                }
                theme::ConfirmAction::Cancelled => self.confirm_restore = false,
                theme::ConfirmAction::Pending => {}
            }
        }
    }

    /// One suggested setup for the worn class. Nothing changes until the button is pressed.
    fn show_suggestion(&mut self, ui: &mut Ui, class_name: &str, rank: i32) {
        let store = self.bot.smart_combat_store.clone();
        let owner = self.owner.get_or_insert_with(|| store.owner_setups());
        let problem = owner.problems.first().cloned();
        let class = class_name.trim();
        let mut picked: Option<Setup> = None;
        let mut fight = self.fight;
        let dirty = self.dirty;
        theme::card(ui, "", |ui| {
            ui.horizontal(|ui| {
                card_title_with_bar(ui, "Suggested for you");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::segmented_options(ui, &mut fight, &Fight::ALL.map(Fight::name), 180.0)
                        .on_hover_text("What you are fighting: one monster, a boss, or groups");
                    ui.label(RichText::new("Fighting").small().weak());
                });
            });
            let chosen = Fight::ALL[fight];
            let (headline, why, button) = match suggest(&self.profiles, owner, class, rank, chosen) {
                Suggestion::NoClass => (
                    "Log in and wear a class to get a suggestion.".to_string(),
                    String::new(),
                    None,
                ),
                Suggestion::Nothing => (
                    format!("No suggestion for {class} yet. The basic rotation is used."),
                    String::new(),
                    None,
                ),
                Suggestion::Own { other } => (
                    format!("You already use your own setup for {class}. It stays as it is."),
                    other.as_ref().map(|s| s.why(class, rank, chosen)).unwrap_or_default(),
                    other.map(|s| (s, "Add as a copy", true)),
                ),
                Suggestion::Use { setup, in_use } => (
                    if setup.tip.is_empty() {
                        class.to_string()
                    } else {
                        format!("{class}: {}", setup.tip)
                    },
                    setup.why(class, rank, chosen),
                    Some((setup, if in_use { "In use" } else { "Use this setup" }, !in_use)),
                ),
            };
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some((setup, label, enabled)) = button {
                        let size = [116.0, crate::theme::Space::CONTROL_H_COMPACT];
                        let hint = if dirty {
                            "Save your changes below first"
                        } else if label == "Add as a copy" {
                            "Adds it to the list. Your own setup stays in use"
                        } else {
                            "Use this for the class from now on. You can edit it after"
                        };
                        let button = theme::secondary_button_enabled(ui, enabled && !dirty, label, size)
                            .on_hover_text(hint)
                            .on_disabled_hover_text(if enabled { hint } else { "This is the setup in use" });
                        if button.clicked() {
                            picked = Some(setup);
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(headline).strong()).truncate());
                    });
                });
            });
            if !why.is_empty() {
                ui.label(RichText::new(why).small().color(theme::Palette::TEXT_MUTED));
            }
            if let Some(p) = &problem {
                ui.label(RichText::new(p).small().color(theme::Palette::WARNING));
            }
        });
        self.fight = fight;
        if let Some(setup) = picked {
            self.pick(class, &setup);
        }
    }

    /// Uses a suggestion the person pressed the button for, and shows it in the editor.
    fn pick(&mut self, class: &str, setup: &Setup) {
        let fight = Fight::ALL[self.fight];
        match self.bot.smart_combat_store.pick(class, setup, fight) {
            Ok(outcome) => {
                self.profiles = self.bot.smart_combat_store.profiles();
                let (name, status) = match outcome {
                    PickOutcome::InUse => {
                        self.bot.smart_combat.lock().reset();
                        (class.to_string(), format!("{class} uses the {} suggestion now.", fight.name()))
                    }
                    PickOutcome::AddedCopy(name) => {
                        let status = format!("Added `{name}`. Your own setup is still in use.");
                        (name, status)
                    }
                };
                if let Some(i) = self.profiles.iter().position(|p| p.matches_class(&name)) {
                    self.selected_idx = i;
                }
                self.last_selected_for_buf = None;
                self.status = status;
            }
            Err(e) => self.status = format!("Save error: {e}"),
        }
    }

    /// Puts back every built-in class setup (after the owner confirmed).
    fn restore_defaults(&mut self) {
        match self.bot.smart_combat_store.reset_defaults() {
            Ok(defaults) => {
                self.profiles = defaults;
                self.selected_idx = 0;
                self.last_selected_for_buf = None;
                self.dirty = false;
                self.bot.smart_combat.lock().reset();
                self.status = "Restored default presets.".into();
            }
            Err(e) => self.status = format!("Reset failed: {e}"),
        }
    }

    fn show_left_panel(&mut self, ui: &mut Ui, equipped_class: &str) {
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut self.search)
                    .hint_text("Search classes...")
                    .desired_width((ui.available_width() - 62.0).max(60.0)),
            )
            .on_hover_text("Type to find a class in the list");
            if theme::secondary_button(ui, "+ Add", [56.0, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Add a new class setup")
                .clicked()
            {
                let name = if !equipped_class.trim().is_empty()
                    && !self
                        .profiles
                        .iter()
                        .any(|p| p.matches_class(equipped_class))
                {
                    equipped_class.trim().to_string()
                } else {
                    format!("Custom Class {}", self.profiles.len() + 1)
                };
                self.profiles.push(SmartClassProfile {
                    name,
                    aliases: Vec::new(),
                    mode: RotationMode::Rotating,
                    rules: Vec::new(),
                    guards: Vec::new(),
                    ..Default::default()
                });
                self.selected_idx = self.profiles.len() - 1;
                self.last_selected_for_buf = None;
                self.dirty = true;
            }
        });
        ui.add_space(crate::theme::Space::XS);

        let query = self.search.trim().to_ascii_lowercase();
        // Room for the two footer rows below the list (Copy and Delete, then Restore).
        let footer_h = 2.0 * (crate::theme::Space::CONTROL_H_COMPACT + ui.spacing().item_spacing.y)
            + crate::theme::Space::XS
            + crate::theme::Space::XL;
        let list_h = (ui.available_height() - footer_h).max(120.0);
        theme::list_box(ui, Some(list_h), |ui| {
            ScrollArea::vertical()
                .id_salt("smart_combat_class_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut row_idx = 0usize;
                    for (idx, prof) in self.profiles.iter().enumerate() {
                        if !query.is_empty()
                            && !prof.name.to_ascii_lowercase().contains(&query)
                            && !prof
                                .aliases
                                .iter()
                                .any(|a| a.to_ascii_lowercase().contains(&query))
                        {
                            continue;
                        }
                        let is_equipped =
                            !equipped_class.is_empty() && prof.matches_class(equipped_class);
                        let label = if is_equipped {
                            format!("{} *", prof.name)
                        } else {
                            prof.name.clone()
                        };
                        let color = if is_equipped {
                            Some(theme::Palette::SUCCESS)
                        } else {
                            None
                        };
                        if theme::list_text_row(
                            ui,
                            row_idx,
                            idx == self.selected_idx,
                            2,
                            label,
                            color,
                        )
                        .on_hover_text("Click to edit this class. A * means you wear it now")
                        .clicked()
                        {
                            self.selected_idx = idx;
                            self.last_selected_for_buf = None;
                        }
                        row_idx += 1;
                    }
                });
        });

        ui.add_space(crate::theme::Space::XS);
        let can_edit = self.selected_idx < self.profiles.len();
        let half = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        ui.horizontal(|ui| {
            if theme::secondary_button_enabled(ui, can_edit, "Copy", [half, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Make a copy of this class setup")
                .clicked()
                && let Some(cur) = self.profiles.get(self.selected_idx).cloned()
            {
                let mut copy = cur;
                copy.name = format!("{} (Copy)", copy.name);
                copy.aliases.clear();
                self.profiles.push(copy);
                self.selected_idx = self.profiles.len() - 1;
                self.last_selected_for_buf = None;
                self.dirty = true;
            }
            if theme::danger_button(ui, "Delete", can_edit && self.profiles.len() > 1, [half, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Remove this class setup")
                .clicked()
            {
                self.profiles.remove(self.selected_idx);
                if self.selected_idx >= self.profiles.len() {
                    self.selected_idx = self.profiles.len().saturating_sub(1);
                }
                self.last_selected_for_buf = None;
                self.dirty = true;
            }
        });
        ui.horizontal(|ui| {
            if theme::secondary_button(ui, "Restore built-in classes", [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Bring back every built-in class setup. Asks first: your own classes are replaced")
                .clicked()
            {
                self.confirm_restore = true;
            }
        });
    }

    fn show_right_panel(&mut self, ui: &mut Ui, equipped_class: &str) {
        self.sync_aliases_buf();
        if self.selected_idx >= self.profiles.len() {
            ui.label(RichText::new("Select or add a class profile.").weak());
            return;
        }

        let mut changed = false;
        let mut reset_this_class = false;
        let mut save_clicked = false;

        let prof_name = self.profiles[self.selected_idx].name.clone();
        let has_default = find_matching_profile(default_class_profiles(), &prof_name).is_some();

        // Top metadata bar
        theme::card(ui, "Class Profile", |ui| {
            let prof = &mut self.profiles[self.selected_idx];
            ui.horizontal(|ui| {
                ui.label(RichText::new("Name").small().weak());
                if ui
                    .add(
                        TextEdit::singleline(&mut prof.name)
                            .hint_text("Exact AQW class name")
                            .desired_width(180.0),
                    )
                    .on_hover_text("The class name exactly as the game shows it")
                    .changed()
                {
                    changed = true;
                }
                if !equipped_class.trim().is_empty()
                    && ui
                        .small_button("Use Equipped")
                        .on_hover_text(format!("Use the class you wear now: {equipped_class}"))
                        .clicked()
                {
                    prof.name = equipped_class.trim().to_string();
                    changed = true;
                }

                ui.add_space(crate::theme::Space::SM);
                ui.label(RichText::new("Mode").small().weak());
                let mut is_priority = prof.mode == RotationMode::Priority;
                if theme::segmented_switch(ui, &mut is_priority, "Rotating", "Priority", 150.0)
                    .on_hover_text("Rotating cycles skills. Priority picks the first rule that fits")
                    .changed()
                {
                    prof.mode = if is_priority {
                        RotationMode::Priority
                    } else {
                        RotationMode::Rotating
                    };
                    changed = true;
                }
            });

            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Aliases").small().weak());
                if ui
                    .add(
                        TextEdit::singleline(&mut self.aliases_buf)
                            .hint_text("Optional comma-separated aliases (e.g. Chrono ShadowHunter)")
                            .desired_width(ui.available_width()),
                    )
                    .on_hover_text("Other names for this class that should use this setup")
                    .changed()
                {
                    prof.aliases = self
                        .aliases_buf
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                    changed = true;
                }
            });
        });

        ui.add_space(crate::theme::Space::XS);

        let body_h = (ui.available_height() - 30.0).max(120.0);
        // Both ways: a rule row wider than a narrow column scrolls sideways instead of being cut off.
        ScrollArea::both()
            .id_salt(("smart_combat_editor_scroll", self.selected_idx))
            .max_height(body_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let prof = &mut self.profiles[self.selected_idx];

                // Priority Rules section
                theme::card(ui, "", |ui| {
                    ui.horizontal(|ui| {
                        card_title_with_bar(
                            ui,
                            if prof.mode == RotationMode::Priority {
                                "Priority Rules (Top to Bottom)"
                            } else {
                                "Priority Overrides (Before Rotation)"
                            },
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::secondary_button(ui, "+ Add Rule", [78.0, crate::theme::Space::CONTROL_H_COMPACT])
                                .on_hover_text("Add a rule that picks a skill when its conditions fit")
                                .clicked()
                            {
                                prof.rules.push(SmartRule {
                                    skill_idx: 1,
                                    ..Default::default()
                                });
                                changed = true;
                            }
                        });
                    });
                    ui.add_space(crate::theme::Space::XS);

                    if prof.rules.is_empty() {
                        crate::theme::empty_state(ui, "No priority rules yet.");
                    } else {
                        changed |= edit_rules_list(ui, prof.mode, &mut prof.rules);
                    }
                });

                ui.add_space(crate::theme::Space::SM);

                // Skill Guards section
                theme::card(ui, "", |ui| {
                    ui.horizontal(|ui| {
                        card_title_with_bar(ui, "Skill Guards (Block Skill When)");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::secondary_button(ui, "+ Add Guard", [84.0, crate::theme::Space::CONTROL_H_COMPACT])
                                .on_hover_text("Add a guard that blocks a skill when its conditions fit")
                                .clicked()
                            {
                                prof.guards.push(SmartGuard {
                                    skill_idx: 1,
                                    match_any: false,
                                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 50)],
                                });
                                changed = true;
                            }
                        });
                    });
                    ui.add_space(crate::theme::Space::XS);

                    if prof.guards.is_empty() {
                        crate::theme::empty_state(ui, "No safety guards yet.");
                    } else {
                        changed |= edit_guards_list(ui, &mut prof.guards);
                    }
                });
            });

        ui.add_space(crate::theme::Space::XS);
        ui.horizontal(|ui| {
            let save_label = if self.dirty || changed {
                "Save *"
            } else {
                "Save"
            };
            if theme::primary_button(ui, save_label, [84.0, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Save your changes and use them right away")
                .clicked()
            {
                save_clicked = true;
            }
            if has_default
                && ui
                    .button("Reset Class")
                    .on_hover_text("Bring back the built-in setup for this class")
                    .clicked()
            {
                reset_this_class = true;
            }
            if !self.status.is_empty() {
                ui.label(RichText::new(&self.status).small().weak());
            }
        });

        if changed {
            self.dirty = true;
        }
        if reset_this_class {
            if let Some(def) = find_matching_profile(default_class_profiles(), &prof_name).cloned()
            {
                self.profiles[self.selected_idx] = def;
                self.last_selected_for_buf = None;
                self.dirty = true;
                self.status = format!("Reset `{prof_name}` (click Save to apply).");
            }
        }
        if save_clicked {
            match self.bot.smart_combat_store.save_profiles(self.profiles.clone()) {
                Ok(()) => {
                    self.dirty = false;
                    self.bot.smart_combat.lock().reset();
                    self.status = "Saved & applied.".into();
                }
                Err(e) => self.status = format!("Save error: {e}"),
            }
        }
    }
}

fn card_title_with_bar(ui: &mut Ui, title: &str) {
    ui.spacing_mut().item_spacing.x = crate::theme::Space::SM;
    let (bar_rect, _) = ui.allocate_exact_size(egui::vec2(2.5, 11.0), egui::Sense::hover());
    ui.painter().rect_filled(
        bar_rect,
        egui::CornerRadius::same(crate::theme::Radius::MARK),
        theme::Palette::ACCENT_BRAND,
    );
    ui.label(
        RichText::new(title)
            .size(crate::theme::Type::CAPTION)
            .strong()
            .color(theme::Palette::TEXT_TITLE),
    );
}

fn skill_combo(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    skill_idx: &mut usize,
) -> bool {
    let mut changed = false;
    let label = format!("Skill {}", (*skill_idx).min(MAX_SKILL_IDX) + 1);
    ComboBox::from_id_salt(id_salt)
        .selected_text(label)
        .width(72.0)
        .show_ui(ui, |ui| {
            for idx in 0..=MAX_SKILL_IDX {
                if ui
                    .selectable_value(skill_idx, idx, format!("Skill {}", idx + 1))
                    .changed()
                {
                    changed = true;
                }
            }
        })
        .response
        .on_hover_text("Which skill slot this entry uses");
    changed
}

fn logic_combo(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    match_any: &mut bool,
) -> bool {
    let mut changed = false;
    let label = if *match_any { "Any (OR)" } else { "All (AND)" };
    ComboBox::from_id_salt(id_salt)
        .selected_text(label)
        .width(82.0)
        .show_ui(ui, |ui| {
            changed |= ui.selectable_value(match_any, false, "All (AND)").changed();
            changed |= ui.selectable_value(match_any, true, "Any (OR)").changed();
        })
        .response
        .on_hover_text("All: every condition must fit. Any: one is enough");
    changed
}

fn edit_rules_list(ui: &mut Ui, mode: RotationMode, rules: &mut Vec<SmartRule>) -> bool {
    let mut changed = false;
    let mut move_up: Option<usize> = None;
    let mut move_down: Option<usize> = None;
    let mut remove_idx: Option<usize> = None;
    let total = rules.len();

    for (idx, rule) in rules.iter_mut().enumerate() {
        egui::Frame::new()
            .fill(theme::Palette::BG_INPUT)
            .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
            .corner_radius(egui::CornerRadius::same(crate::theme::Radius::CHIP))
            .inner_margin(crate::theme::Pad::MENU)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("#{}", idx + 1)).small().strong());
                    changed |= skill_combo(ui, ("sc_rule_skill", idx), &mut rule.skill_idx);
                    changed |= logic_combo(ui, ("sc_rule_logic", idx), &mut rule.match_any);
                    if mode == RotationMode::Priority {
                        changed |=
                            theme::checkbox(ui, &mut rule.stop_if_unready, "Wait")
                                .on_hover_text("If the skill is not ready, wait instead of trying the next rule")
                                .changed();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false).on_hover_text("Delete this rule").clicked() {
                            remove_idx = Some(idx);
                        }
                        if idx + 1 < total
                            && crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::ChevronDown, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false).on_hover_text("Move this rule down").clicked()
                        {
                            move_down = Some(idx);
                        }
                        if idx > 0 && crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::ChevronUp, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false).on_hover_text("Move this rule up").clicked() {
                            move_up = Some(idx);
                        }
                        if ui
                            .small_button("+ Cond")
                            .on_hover_text("Add a condition this rule needs")
                            .clicked()
                        {
                            rule.conditions.push(SmartCondition::default());
                            changed = true;
                        }
                    });
                });

                changed |= edit_counter_action(ui, idx, &mut rule.counter_action);
                changed |= edit_conditions_list(ui, ("sc_rule_conds", idx), &mut rule.conditions);
            });
        ui.add_space(crate::theme::Space::XS);
    }

    if let Some(i) = remove_idx {
        rules.remove(i);
        changed = true;
    } else if let Some(i) = move_up
        && i > 0
    {
        rules.swap(i, i - 1);
        changed = true;
    } else if let Some(i) = move_down
        && i + 1 < rules.len()
    {
        rules.swap(i, i + 1);
        changed = true;
    }

    changed
}

fn edit_counter_action(ui: &mut Ui, rule_idx: usize, action: &mut CounterAction) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Counter").small().weak());
        let kind_label = match action {
            CounterAction::None => "None",
            CounterAction::Increment { .. } => "Increment",
            CounterAction::Set { .. } => "Set",
        };
        ComboBox::from_id_salt(("sc_counter_kind", rule_idx))
            .selected_text(kind_label)
            .width(86.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(matches!(action, CounterAction::None), "None")
                    .on_hover_text("Do not change any counter")
                    .clicked()
                {
                    *action = CounterAction::None;
                    changed = true;
                }
                if ui
                    .selectable_label(
                        matches!(action, CounterAction::Increment { .. }),
                        "Increment",
                    )
                    .on_hover_text("Add to a counter each time this rule fires")
                    .clicked()
                {
                    *action = CounterAction::Increment {
                        name: "stack".into(),
                        delta: 1,
                    };
                    changed = true;
                }
                if ui
                    .selectable_label(matches!(action, CounterAction::Set { .. }), "Set")
                    .on_hover_text("Set a counter to a fixed number when this rule fires")
                    .clicked()
                {
                    *action = CounterAction::Set {
                        name: "stack".into(),
                        value: 0,
                    };
                    changed = true;
                }
            })
            .response
            .on_hover_text("A counter is a number the setup keeps track of while fighting");

        match action {
            CounterAction::None => {}
            CounterAction::Increment { name, delta } => {
                changed |= ui
                    .add(
                        TextEdit::singleline(name)
                            .hint_text("Counter name")
                            .desired_width(100.0),
                    )
                    .on_hover_text("Name of the counter to change")
                    .changed();
                changed |= ui
                    .add(DragValue::new(delta).speed(1))
                    .on_hover_text("How much to add each time this rule fires")
                    .changed();
            }
            CounterAction::Set { name, value } => {
                changed |= ui
                    .add(
                        TextEdit::singleline(name)
                            .hint_text("Counter name")
                            .desired_width(100.0),
                    )
                    .on_hover_text("Name of the counter to change")
                    .changed();
                changed |= ui
                    .add(DragValue::new(value).speed(1))
                    .on_hover_text("Number to set the counter to when this rule fires")
                    .changed();
            }
        }
    });
    changed
}

fn edit_guards_list(ui: &mut Ui, guards: &mut Vec<SmartGuard>) -> bool {
    let mut changed = false;
    let mut remove_idx: Option<usize> = None;

    for (idx, guard) in guards.iter_mut().enumerate() {
        egui::Frame::new()
            .fill(theme::Palette::BG_INPUT)
            .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
            .corner_radius(egui::CornerRadius::same(crate::theme::Radius::CHIP))
            .inner_margin(crate::theme::Pad::MENU)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Block").small().strong());
                    changed |= skill_combo(ui, ("sc_guard_skill", idx), &mut guard.skill_idx);
                    changed |= logic_combo(ui, ("sc_guard_logic", idx), &mut guard.match_any);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false).on_hover_text("Delete this guard").clicked() {
                            remove_idx = Some(idx);
                        }
                        if ui
                            .small_button("+ Cond")
                            .on_hover_text("Add a condition for this guard")
                            .clicked()
                        {
                            guard.conditions.push(SmartCondition::default());
                            changed = true;
                        }
                    });
                });

                changed |= edit_conditions_list(ui, ("sc_guard_conds", idx), &mut guard.conditions);
            });
        ui.add_space(crate::theme::Space::XS);
    }

    if let Some(i) = remove_idx {
        guards.remove(i);
        changed = true;
    }
    changed
}

fn edit_conditions_list(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    conditions: &mut Vec<SmartCondition>,
) -> bool {
    let mut changed = false;
    let mut remove_cond: Option<usize> = None;

    if conditions.is_empty() {
        ui.label(
            RichText::new("Always matches (no conditions).")
                .small()
                .weak()
                .italics(),
        );
        return false;
    }

    for (c_idx, cond) in conditions.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ComboBox::from_id_salt((id_salt, "kind", c_idx))
                .selected_text(cond.kind.label())
                .width(105.0)
                .show_ui(ui, |ui| {
                    for &k in ConditionKind::ALL {
                        changed |= ui
                            .selectable_value(&mut cond.kind, k, k.label())
                            .changed();
                    }
                })
                .response
                .on_hover_text("What to check: health, mana, auras, a counter or a skill");

            if cond.kind.uses_key() {
                let hint = if cond.kind == ConditionKind::Counter {
                    "Counter"
                } else {
                    "Aura name"
                };
                changed |= ui
                    .add(
                        TextEdit::singleline(&mut cond.key)
                            .hint_text(hint)
                            .desired_width(115.0),
                    )
                    .on_hover_text("Name of the aura or counter to check")
                    .changed();
            }

            ComboBox::from_id_salt((id_salt, "op", c_idx))
                .selected_text(cond.op.label())
                .width(44.0)
                .show_ui(ui, |ui| {
                    for &op in CompareOp::ALL {
                        changed |= ui
                            .selectable_value(&mut cond.op, op, op.label())
                            .changed();
                    }
                })
                .response
                .on_hover_text("How to compare, such as less than or equal to");

            if cond.kind == ConditionKind::SkillReady {
                let max_skill = MAX_SKILL_IDX as i32 + 1;
                cond.value = cond.value.clamp(1, max_skill);
                changed |= ui
                    .add(DragValue::new(&mut cond.value).range(1..=max_skill))
                    .on_hover_text("Skill number to check, from 1 to 6")
                    .changed();
            } else {
                changed |= ui
                    .add(DragValue::new(&mut cond.value).speed(1))
                    .on_hover_text("Number to compare against")
                    .changed();
            }

            if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false).on_hover_text("Remove this condition").clicked() {
                remove_cond = Some(c_idx);
            }
        });
    }

    if let Some(i) = remove_cond {
        conditions.remove(i);
        changed = true;
    }
    changed
}

#[cfg(test)]
impl SmartCombatWindow {
    /// Puts the Restore confirm up, as pressing the button does (pictures).
    pub(crate) fn ask_restore(&mut self) {
        self.confirm_restore = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    /// "Restore built-in classes" asks first; Cancel leaves every class as it was.
    #[test]
    fn restore_asks_first_and_cancel_keeps_the_classes() {
        // Pictures' scratch HOME, so the owner's own class setups are never read or written.
        let _home = crate::shell::snapshots::lock();
        let mut w = SmartCombatWindow::new(Bot::new());
        w.open = true;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1280.0, 800.0))
            .build_ui_state(|ui, w: &mut SmartCombatWindow| w.show(&ui.ctx().clone()), w);
        harness.run_steps(2);
        let before = harness.state().profiles.len();
        harness.get_by_label("Restore built-in classes").click();
        harness.run_steps(2);
        assert!(harness.state().confirm_restore, "the dialog is up");
        assert!(harness.query_all_by_label("Restore built-in classes?").count() > 0);
        harness.get_by_label("Cancel").click();
        harness.run_steps(2);
        assert!(!harness.state().confirm_restore, "Cancel closes it");
        assert_eq!(harness.query_all_by_label("Restore built-in classes?").count(), 0);
        assert_eq!(harness.state().profiles.len(), before);
        assert_eq!(harness.state().status, "", "nothing was restored");
    }

    fn wearing(class: &str, rank: i32) -> Arc<Bot> {
        let bot = Bot::new();
        bot.state.update_player(grimlite_bot::state::PlayerSnapshot {
            logged_in: true,
            class_name: class.into(),
            class_rank: rank,
            ..Default::default()
        });
        bot
    }

    fn harness<'a>(bot: Arc<Bot>) -> egui_kittest::Harness<'a, SmartCombatWindow> {
        let mut w = SmartCombatWindow::new(bot);
        w.open = true;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1280.0, 800.0))
            .build_ui_state(|ui, w: &mut SmartCombatWindow| w.show(&ui.ctx().clone()), w);
        harness.run_steps(2);
        harness
    }

    /// Showing a suggestion changes nothing; the button uses it, and an edited pick is then the
    /// person's own and is never replaced.
    #[test]
    fn a_suggestion_is_used_only_when_picked() {
        let _home = crate::shell::snapshots::lock();
        let bot = wearing("Mage", 4);
        let before = bot.smart_combat_store.profiles();
        let mut h = harness(bot.clone());
        assert!(h.query_by_label_contains("Why: you wear Mage at rank 4 and picked Solo.").is_some());
        assert!(h.query_by_label_contains("Skill 5 is still locked").is_some());
        assert_eq!(bot.smart_combat_store.profiles(), before, "only shown");

        h.get_by_label("Use this setup").click();
        h.run_steps(3);
        let picked = bot.smart_combat_store.find_profile("Mage").unwrap();
        assert!(picked.is_unedited_pick());
        assert!(h.query_by_label("In use").is_some());

        let mut list = bot.smart_combat_store.profiles();
        let i = list.iter().position(|p| p.name == "Mage").unwrap();
        list[i].rules.clear();
        let own = list[i].clone();
        bot.smart_combat_store.save_profiles(list).unwrap();
        let mut h = harness(bot.clone());
        assert!(h.query_by_label_contains("your own setup for Mage").is_some());
        h.get_by_label("Add as a copy").click();
        h.run_steps(3);
        assert_eq!(bot.smart_combat_store.find_profile("Mage").unwrap(), own);
        assert!(bot.smart_combat_store.find_profile("Mage (Solo suggestion)").is_some());
        bot.smart_combat_store.reset_defaults().unwrap();
    }

    #[test]
    fn with_no_class_or_no_setup_there_is_no_button() {
        let _home = crate::shell::snapshots::lock();
        for (class, says) in [
            ("", "Log in and wear a class"),
            ("Test Lancer", "No suggestion for Test Lancer yet"),
        ] {
            let h = harness(wearing(class, 10));
            assert!(h.query_by_label_contains(says).is_some(), "{class}");
            assert!(h.query_by_label("Use this setup").is_none());
        }
    }

    /// Unsaved edits are never lost to a pick: the button waits for Save.
    #[test]
    fn a_pick_waits_for_unsaved_edits() {
        let _home = crate::shell::snapshots::lock();
        let bot = wearing("Rogue", 10);
        let before = bot.smart_combat_store.profiles();
        let mut h = harness(bot.clone());
        h.state_mut().dirty = true;
        h.run_steps(2);
        h.get_by_label("Use this setup").click();
        h.run_steps(2);
        assert_eq!(bot.smart_combat_store.profiles(), before);
    }
}
