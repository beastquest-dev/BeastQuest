use crate::bot_managers::FileDialogFn;
use crate::show_detached_window_sized;
use crate::theme;
use egui::{Context, Key, RichText, ScrollArea, TextEdit, Ui};
use grimlite_bot::Bot;
use grimlite_bot::maid::{MaidConfig, MaidPreset, SpecialAnimTrigger, TriggerParity, UltraBossMode};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MaidTab {
    Main,
    Combat,
    Maps,
}

pub struct MaidWindow {
    bot: Arc<Bot>,
    pub open: bool,
    tab: MaidTab,
    players_cache: Arc<Mutex<Vec<String>>>,
    status_msg: Option<(String, bool)>,
    locked_map_draft: String,
    whitelist_map_draft: String,
    special_msg_draft: String,
    pick_json: Option<FileDialogFn>,
    save_json: Option<FileDialogFn>,
    /// This frame the owner named who to follow (typed, picked, or Me): the edit is written
    /// with `set_config_naming_target`, so that name becomes the leader.
    target_named: bool,
}

impl MaidWindow {
    pub fn new(
        bot: Arc<Bot>,
        pick_json: Option<FileDialogFn>,
        save_json: Option<FileDialogFn>,
    ) -> Self {
        Self {
            bot,
            open: false,
            tab: MaidTab::Main,
            players_cache: Arc::new(Mutex::new(Vec::new())),
            status_msg: None,
            locked_map_draft: String::new(),
            whitelist_map_draft: String::new(),
            special_msg_draft: String::new(),
            pick_json,
            save_json,
            target_named: false,
        }
    }

    pub fn set_dialogs(
        &mut self,
        pick_json: Option<FileDialogFn>,
        save_json: Option<FileDialogFn>,
    ) {
        self.pick_json = pick_json;
        self.save_json = save_json;
    }

    pub fn load_json_from_path(&mut self, path: &std::path::Path) {
        match self.bot.maid.load_json_file(path) {
            Ok(name) => {
                self.bot.logs.push_debug(format!("[Follower] Loaded `{name}`"));
                self.status_msg = Some((format!("Loaded {name}"), false));
            }
            Err(e) => {
                self.bot.logs.push_debug(format!("[Follower] Load failed: {e}"));
                self.status_msg = Some((e, true));
            }
        }
    }

    pub fn load_imported_json_from_path(&mut self, path: &std::path::Path) {
        match self.bot.maid.load_imported_json_file(path) {
            Ok((name, Some(suggested))) => {
                self.bot.logs.push_debug(format!(
                    "[Follower] Imported `{name}` (leader unchanged; suggested target `{suggested}` not applied)"
                ));
                self.status_msg = Some((
                    format!("Imported {name}. Set Who to follow before starting (file suggested {suggested})."),
                    false,
                ));
            }
            Ok((name, None)) => {
                self.bot.logs.push_debug(format!("[Follower] Imported `{name}`"));
                self.status_msg = Some((format!("Imported {name}"), false));
            }
            Err(e) => {
                self.bot.logs.push_debug(format!("[Follower] Import failed: {e}"));
                self.status_msg = Some((e, true));
            }
        }
    }

    pub fn notify_json_saved(&mut self, name: &str) {
        self.bot.logs.push_debug(format!("[Follower] Saved `{name}`"));
        self.status_msg = Some((format!("Saved {name}"), false));
    }

    /// Polls Maid's quick hotkeys (`R` = Unfollow/LockCell, `T` = Stop Attack) when Maid is running.
    pub fn poll_quick_hotkeys(&self, ctx: &Context, child_keys: &[Key]) {
        if !self.bot.maid.is_running() {
            return;
        }
        if !self.bot.maid.global_hotkey_enabled() {
            return;
        }
        let root_wants_kb = ctx.egui_wants_keyboard_input();
        let pressed_r = (!root_wants_kb && ctx.input(|i| i.key_pressed(Key::R)))
            || child_keys.contains(&Key::R);
        let pressed_t = (!root_wants_kb && ctx.input(|i| i.key_pressed(Key::T)))
            || child_keys.contains(&Key::T);

        if pressed_r {
            self.bot.maid.toggle_unfollow();
        }
        if pressed_t {
            self.bot.maid.toggle_stop_attack(&self.bot);
        }
    }

    fn refresh_players(&self) {
        let bot = self.bot.clone();
        let cache = self.players_cache.clone();
        let _ = std::thread::Builder::new()
            .name("maid-players".into())
            .spawn(move || {
                if let Some(flash) = bot.flash()
                    && let Ok(raw) = flash.call_str("playersInMap", &[])
                    && let Ok(mut list) = serde_json::from_str::<Vec<String>>(&raw)
                {
                    list.sort_by_key(|s| s.to_ascii_lowercase());
                    list.dedup();
                    if let Ok(mut guard) = cache.lock() {
                        *guard = list;
                    }
                }
            });
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }

        let mut open = self.open;
        let rt = self.bot.maid.snapshot();
        if rt.stop_attack {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }

        show_detached_window_sized(
            ctx,
            "grimlite_maid",
            "Follower",
            [380.0, 440.0],
            Some([340.0, 280.0]),
            &mut open,
            |ui| {
                crate::theme::comfortable(ui);

                ui.label(
                    egui::RichText::new(
                        "Follows a player from map to map and fights alongside them.",
                    )
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
                );

                // ---- Top Bar: Load/Save + Status + Primary Start/Stop ----
                ui.horizontal(|ui| {
                    if ui
                        .add_sized([48.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Load"))
                        .on_hover_text("Open a saved Follower setup file")
                        .clicked()
                    {
                        self.handle_load_config();
                    }
                    if ui
                        .add_sized([48.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Save"))
                        .on_hover_text("Save these settings to a file")
                        .clicked()
                    {
                        self.handle_save_config();
                    }

                    if rt.on_pause {
                        ui.label(
                            RichText::new("Paused")
                                .small()
                                .strong()
                                .color(theme::Palette::WARNING),
                        );
                    } else if let Some(secs) = rt.stop_attack_elapsed_secs {
                        ui.label(
                            RichText::new(format!("Counter {:02}:{:02}", secs / 60, secs % 60))
                                .small()
                                .strong()
                                .color(theme::Palette::DANGER),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::toggle_button(
                            ui,
                            rt.running,
                            true,
                            "Start Follower",
                            "Follower: ON",
                            Some([116.0, crate::theme::Space::CONTROL_H_COMPACT]),
                        )
                        .on_hover_text("Start or stop following and fighting")
                        .clicked()
                        {
                            self.bot.maid.toggle(self.bot.clone());
                        }
                    });
                });

                if !rt.loaded_config_name.is_empty() || self.status_msg.is_some() {
                    ui.horizontal(|ui| {
                        if !rt.loaded_config_name.is_empty() {
                            ui.label(
                                RichText::new(format!("Config: {}", rt.loaded_config_name))
                                    .small()
                                    .weak(),
                            );
                        }
                        if let Some((ref msg, is_err)) = self.status_msg {
                            ui.label(RichText::new(msg).small().color(if is_err {
                                theme::Palette::DANGER
                            } else {
                                theme::Palette::SUCCESS
                            }));
                        }
                    });
                }

                ui.separator();

                // ---- Compact 3-Tab Switcher ----
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, MaidTab::Main, "Follow")
                        .on_hover_text("Who to follow and which monsters to hit first");
                    ui.selectable_value(&mut self.tab, MaidTab::Combat, "Fighting")
                        .on_hover_text("Which skills to use and when to heal");
                    ui.selectable_value(&mut self.tab, MaidTab::Maps, "Maps")
                        .on_hover_text("What to do when a map is locked or you must stay put");
                });

                // ---- Tab Body ----
                let mut cfg = self.bot.maid.config();
                let mut dirty = false;

                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let inner_w = (ui.available_width() - 2.0).floor().max(60.0);
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);
                        match self.tab {
                            MaidTab::Main => dirty |= self.show_main_tab(ui, &mut cfg),
                            MaidTab::Combat => dirty |= self.show_combat_tab(ui, &mut cfg),
                            MaidTab::Maps => dirty |= self.show_maps_tab(ui, &mut cfg),
                        }
                    });

                if dirty {
                    if std::mem::take(&mut self.target_named) {
                        self.bot.maid.set_config_naming_target(cfg);
                    } else {
                        self.bot.maid.set_config(cfg);
                    }
                }
            },
        );
        self.open = open;
    }

    fn show_main_tab(&mut self, ui: &mut Ui, cfg: &mut MaidConfig) -> bool {
        let mut dirty = false;

        theme::card(ui, "Who to Follow", |ui| {
            ui.horizontal(|ui| {
                ui.label("Player");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized([34.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Me"))
                        .on_hover_text("Use your own name, so you follow no one")
                        .clicked()
                    {
                        let me = self.bot.player_snapshot().username;
                        if !me.is_empty() {
                            cfg.target = me;
                            dirty = true;
                            self.target_named = true;
                        }
                    }
                    if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Refresh, egui::vec2(24.0, crate::theme::Space::CONTROL_H_COMPACT), true, false)
                        .on_hover_text("Reload the list of players on this map")
                        .clicked()
                    {
                        self.refresh_players();
                    }

                    let players = self
                        .players_cache
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    let resp = theme::dropdown(ui, "maid_target_picker", "Players", 62.0, |ui| {
                        if players.is_empty() {
                            ui.label(RichText::new("Click ↻ to load").small().weak());
                        }
                        for p in &players {
                            if ui
                                .selectable_label(cfg.target.eq_ignore_ascii_case(p), p)
                                .clicked()
                            {
                                cfg.target = p.clone();
                                dirty = true;
                                self.target_named = true;
                            }
                        }
                    });
                    let resp = resp
                        .response
                        .on_hover_text("Pick a player on this map to follow");
                    if resp.clicked() {
                        self.refresh_players();
                    }

                    let rem = (ui.available_width() - 8.0).max(40.0);
                    if ui
                        .add(
                            TextEdit::singleline(&mut cfg.target)
                                .hint_text("Player username...")
                                .desired_width(rem),
                        )
                        .on_hover_text("Name of the player to follow")
                        .changed()
                    {
                        dirty = true;
                        self.target_named = true;
                    }
                });
            });

            ui.add_space(crate::theme::Space::XXS);
            ui.horizontal_wrapped(|ui| {
                dirty |= crate::theme::checkbox(ui, &mut cfg.copy_walk, "Copy walking")
                    .on_hover_text("Walk to the same spot the followed player walks to")
                    .changed();
                ui.add_space(crate::theme::Space::MD);
                dirty |= crate::theme::checkbox(ui, &mut cfg.anti_counter, "Anti counter")
                    .on_hover_text("Stop attacking while a monster prepares a counter attack")
                    .changed();
            });
        });

        ui.add_space(crate::theme::Space::XS);

        theme::card(ui, "Attack Priority", |ui| {
            ui.label(
                RichText::new("Pick which monsters to hit first.")
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
            );
            ui.horizontal(|ui| {
                dirty |= crate::theme::checkbox(ui, &mut cfg.attack_priority, "Enable")
                    .on_hover_text("Hit the monsters listed here before any others")
                    .changed();
                dirty |= ui
                    .add(
                        TextEdit::singleline(&mut cfg.attack_priority_monster)
                            .hint_text("Monster1, id:2, Monster2")
                            .desired_width((ui.available_width() - 2.0).max(60.0)),
                    )
                    .on_hover_text("Monster names or ids, separated by commas, in order")
                    .changed();
            });
        });

        ui.add_space(crate::theme::Space::XS);

        theme::card(ui, "Ultra Boss Preset", |ui| {
            ui.horizontal(|ui| {
                ui.label("Mode");
                let mut ultra = cfg.ultra_boss_mode();
                let ultra_resp = theme::dropdown(
                    ui,
                    "maid_ultra_boss",
                    ultra.display_name(),
                    (ui.available_width() - 6.0).max(100.0),
                    |ui| {
                        for &mode in UltraBossMode::DISPLAY_ORDER {
                            if ui
                                .selectable_value(&mut ultra, mode, mode.display_name())
                                .changed()
                            {
                                cfg.apply_ultra_boss_mode(mode);
                                dirty = true;
                            }
                        }
                    },
                );
                ultra_resp
                    .response
                    .on_hover_text("Fill in the right settings for a known ultra boss fight");
            });
        });

        ui.add_space(crate::theme::Space::XS);

        theme::card(ui, "Boss Move Reactions", |ui| {
            ui.horizontal(|ui| {
                dirty |= crate::theme::checkbox(ui, &mut cfg.special_anims, "Enable")
                    .on_hover_text("Use a skill right away when a listed boss message appears")
                    .changed();
                ui.label("Skill number");
                dirty |= ui
                    .add_sized(
                        [48.0, crate::theme::Space::CONTROL_H_COMPACT],
                        egui::DragValue::new(&mut cfg.special_act).range(0..=5),
                    )
                    .on_hover_text("Which skill to press when a message matches")
                    .changed();
            });
            ui.add_space(crate::theme::Space::XS);
            let mut triggers = cfg.parsed_special_triggers();
            let mut list_changed = false;

            ui.horizontal(|ui| {
                let input_w = (ui.available_width() - 52.0).max(60.0);
                let resp = ui
                    .add(
                        TextEdit::singleline(&mut self.special_msg_draft)
                            .hint_text("Boss message (e.g. gather)")
                            .desired_width(input_w),
                    )
                    .on_hover_text("Text that appears in the boss move message");
                let enter_pressed =
                    resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if (theme::secondary_button(ui, "Add", [46.0, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Add this message to the list")
                    .clicked()
                    || enter_pressed)
                    && !self.special_msg_draft.trim().is_empty()
                {
                    let text = self.special_msg_draft.trim().replace(',', "").to_ascii_lowercase();
                    if !text.is_empty() && !triggers.iter().any(|t| t.text == text) {
                        triggers.push(SpecialAnimTrigger {
                            text,
                            parity: TriggerParity::Any,
                        });
                        list_changed = true;
                    }
                    self.special_msg_draft.clear();
                }
            });

            ui.add_space(crate::theme::Space::XS);
            theme::list_box(ui, None, |ui| {
                if triggers.is_empty() {
                    crate::theme::empty_state(ui, "No boss messages yet.");
                    return;
                }
                let mut remove_idx: Option<usize> = None;
                for (i, item) in triggers.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&item.text).size(theme::LIST_ITEM_FONT_SIZE));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(20.0, crate::theme::Space::CONTROL_H_COMPACT), true, true)
                                .on_hover_text("Remove this message")
                                .clicked()
                            {
                                remove_idx = Some(i);
                            }
                            let prev_idx = item.parity.as_index();
                            let mut idx = prev_idx;
                            theme::segmented_options(ui, &mut idx, &["All", "Odd", "Even"], 114.0)
                                .on_hover_text("React every time, or only on odd or even times");
                            if idx != prev_idx {
                                item.parity = TriggerParity::from_index(idx);
                                list_changed = true;
                            }
                        });
                    });
                }
                if let Some(idx) = remove_idx {
                    triggers.remove(idx);
                    list_changed = true;
                }
            });

            if list_changed {
                cfg.set_special_triggers(&triggers);
                dirty = true;
            }
        });

        dirty
    }

    fn show_combat_tab(&self, ui: &mut Ui, cfg: &mut MaidConfig) -> bool {
        let mut dirty = false;

        theme::card(ui, "Skills", |ui| {
            dirty |= crate::theme::checkbox(ui, &mut cfg.use_smart_combat, "Use Smart Combat")
                .on_hover_text("Use your Smart Combat rules instead of the settings below")
                .changed();
            ui.add_space(crate::theme::Space::XS);

            let field_w = (ui.available_width() - 86.0).max(100.0);
            egui::Grid::new("maid_skills_grid")
                .num_columns(2)
                .min_col_width(68.0)
                .spacing(crate::theme::Space::GRID)
                .show(ui, |ui| {
                    ui.label("Class preset");
                    ui.add_enabled_ui(!cfg.use_smart_combat, |ui| {
                        let mut selected_preset = cfg.class_preset;
                        let preset_resp = theme::dropdown(
                            ui,
                            "maid_class_preset",
                            selected_preset.label(),
                            field_w,
                            |ui| {
                                for &p in MaidPreset::ALL {
                                    if ui
                                        .selectable_value(&mut selected_preset, p, p.label())
                                        .changed()
                                    {
                                        p.apply_to(cfg);
                                        dirty = true;
                                    }
                                }
                            },
                        );
                        preset_resp
                            .response
                            .on_hover_text("Fill in a ready-made skill order for your class");
                    });
                    ui.end_row();

                    ui.label("Skill order");
                    ui.add_enabled_ui(!cfg.use_smart_combat, |ui| {
                        if ui
                            .add_sized(
                                [field_w, crate::theme::Space::CONTROL_H_COMPACT],
                                TextEdit::singleline(&mut cfg.skill_list).hint_text("1,2,3,4"),
                            )
                            .on_hover_text("Skill numbers to press in order, separated by commas")
                            .changed()
                        {
                            dirty = true;
                        }
                    });
                    ui.end_row();

                    ui.label("Delay");
                    ui.horizontal(|ui| {
                        dirty |= ui
                            .add_sized(
                                [76.0, crate::theme::Space::CONTROL_H_COMPACT],
                                egui::DragValue::new(&mut cfg.skill_delay)
                                    .range(80..=5000)
                                    .speed(10)
                                    .suffix(" ms"),
                            )
                            .on_hover_text("Pause between skills, in thousandths of a second")
                            .changed();
                        ui.add_space(crate::theme::Space::MD);
                        ui.add_enabled_ui(!cfg.use_smart_combat, |ui| {
                            dirty |= crate::theme::checkbox(ui, &mut cfg.wait_skill, "Wait for each skill")
                                .on_hover_text("Wait for each skill to be ready before moving on")
                                .changed();
                        });
                    });
                    ui.end_row();
                });
        });

        ui.add_space(crate::theme::Space::XS);

        theme::card(ui, "Auto Heal", |ui| {
            ui.add_enabled_ui(!cfg.use_smart_combat, |ui| {
                ui.horizontal(|ui| {
                    dirty |= crate::theme::checkbox(ui, &mut cfg.safe_skill, "Enable")
                        .on_hover_text("Use the heal skills below when your health runs low")
                        .changed();
                    ui.label("HP <=");
                    dirty |= ui
                        .add_sized(
                            [52.0, crate::theme::Space::CONTROL_H_COMPACT],
                            egui::DragValue::new(&mut cfg.safe_skill_hp)
                                .range(1..=100)
                                .suffix("%"),
                        )
                        .on_hover_text("Heal when your health drops to this percent or lower")
                        .changed();
                    ui.label("Skills");
                    dirty |= ui
                        .add(
                            TextEdit::singleline(&mut cfg.safe_skill_list)
                                .hint_text("e.g. 2,3")
                                .desired_width((ui.available_width() - 2.0).max(60.0)),
                        )
                        .on_hover_text("Heal skill numbers, separated by commas")
                        .changed();
                });
            });
        });

        ui.add_space(crate::theme::Space::XS);

        theme::card(ui, "Buffs While Paused", |ui| {
            ui.horizontal(|ui| {
                dirty |= crate::theme::checkbox(ui, &mut cfg.buff_stop_attack, "Enable")
                    .on_hover_text("Use these skills while attacking is paused")
                    .changed();
                ui.label("Skills");
                dirty |= ui
                    .add(
                        TextEdit::singleline(&mut cfg.buff_stop_attack_list)
                            .hint_text("e.g. 1,2,3 or 5")
                            .desired_width((ui.available_width() - 2.0).max(60.0)),
                    )
                    .on_hover_text("Buff skill numbers, separated by commas")
                    .changed();
            });
        });

        dirty
    }

    fn show_maps_tab(&mut self, ui: &mut Ui, cfg: &mut MaidConfig) -> bool {
        let mut dirty = false;

        // ---- Locked Map Handler (item list) ----
        theme::card(ui, "Locked Map Fallback", |ui| {
            ui.label(
                RichText::new("Maps to join when the player you follow is in a locked map.")
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
            );
            let mut items = lines_to_vec(&cfg.locked_zone_handler_maps);
            let mut changed = false;

            ui.horizontal(|ui| {
                dirty |= crate::theme::checkbox(ui, &mut cfg.locked_zone_handler, "Enable")
                    .on_hover_text("When the followed player is in a locked map, join one from this list")
                    .changed();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("Clear")
                        .on_hover_text("Remove every map from this list")
                        .clicked()
                        && !items.is_empty()
                    {
                        items.clear();
                        changed = true;
                    }
                    if ui
                        .button("Grab")
                        .on_hover_text("Add the map, cell and pad you are in now")
                        .clicked()
                    {
                        let snap = self.bot.player_snapshot();
                        if !snap.map.is_empty() {
                            let entry = format!("{};{};{}", snap.map, snap.cell, snap.pad);
                            if !items.iter().any(|x| x.eq_ignore_ascii_case(&entry)) {
                                items.push(entry);
                                changed = true;
                            }
                        }
                    }
                });
            });

            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let add_clicked = theme::secondary_button(ui, "+ Add", [52.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Add what you typed to the list")
                        .clicked();
                    let resp = ui.add(
                        TextEdit::singleline(&mut self.locked_map_draft)
                            .hint_text("whitemap-100000;Enter;Spawn")
                            .desired_width((ui.available_width() - 8.0).max(60.0)),
                    )
                    .on_hover_text("Type map;cell;pad, then press Enter");
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if (add_clicked || enter) && !self.locked_map_draft.trim().is_empty() {
                        let val = self.locked_map_draft.trim().to_string();
                        if !items.iter().any(|x| x.eq_ignore_ascii_case(&val)) {
                            items.push(val);
                            changed = true;
                        }
                        self.locked_map_draft.clear();
                    }
                });
            });

            let mut remove_idx: Option<usize> = None;
            theme::list_box(ui, Some(74.0), |ui| {
                ScrollArea::vertical()
                    .id_salt("maid_locked_maps_list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = crate::theme::Space::XXS;
                        if items.is_empty() {
                            crate::theme::empty_state(ui, "No other maps yet.");
                        }
                        for (idx, item) in items.iter().enumerate() {
                            theme::list_row(ui, idx, false, 0, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(item)
                                            .monospace()
                                            .size(theme::LIST_ITEM_FONT_SIZE),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false)
                                                .on_hover_text("Remove this entry")
                                                .clicked()
                                            {
                                                remove_idx = Some(idx);
                                            }
                                        },
                                    );
                                });
                            });
                        }
                    });
            });
            if let Some(idx) = remove_idx {
                items.remove(idx);
                changed = true;
            }
            if changed {
                cfg.locked_zone_handler_maps = items.join("\n");
                dirty = true;
            }
        });

        ui.add_space(crate::theme::Space::XS);

        // ---- Whitelist Map (item list) ----
        theme::card(ui, "Stay-Put Maps", |ui| {
            ui.label(
                RichText::new("Maps where the Follower waits instead of following.")
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
            );
            let mut items = lines_to_vec(&cfg.whitelist_map_maps);
            let mut changed = false;

            ui.horizontal(|ui| {
                dirty |= crate::theme::checkbox(ui, &mut cfg.whitelist_map, "Enable")
                    .on_hover_text("Pause following and attacking in these maps")
                    .changed();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("Clear")
                        .on_hover_text("Remove every map from this list")
                        .clicked()
                        && !items.is_empty()
                    {
                        items.clear();
                        changed = true;
                    }
                    if ui
                        .button("Grab")
                        .on_hover_text("Add the map and cell you are in now")
                        .clicked()
                    {
                        let snap = self.bot.player_snapshot();
                        if !snap.map.is_empty() {
                            let entry = format!("{};{}", snap.map, snap.cell);
                            if !items.iter().any(|x| x.eq_ignore_ascii_case(&entry)) {
                                items.push(entry);
                                changed = true;
                            }
                        }
                    }
                });
            });

            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let add_clicked = theme::secondary_button(ui, "+ Add", [52.0, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Add what you typed to the list")
                        .clicked();
                    let resp = ui.add(
                        TextEdit::singleline(&mut self.whitelist_map_draft)
                            .hint_text("map;cell  or  map;all")
                            .desired_width((ui.available_width() - 8.0).max(60.0)),
                    )
                    .on_hover_text("Type map;cell (or map;all), then press Enter");
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if (add_clicked || enter) && !self.whitelist_map_draft.trim().is_empty() {
                        let val = self.whitelist_map_draft.trim().to_string();
                        if !items.iter().any(|x| x.eq_ignore_ascii_case(&val)) {
                            items.push(val);
                            changed = true;
                        }
                        self.whitelist_map_draft.clear();
                    }
                });
            });

            let mut remove_idx: Option<usize> = None;
            theme::list_box(ui, Some(74.0), |ui| {
                ScrollArea::vertical()
                    .id_salt("maid_whitelist_maps_list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = crate::theme::Space::XXS;
                        if items.is_empty() {
                            crate::theme::empty_state(ui, "No whitelisted maps yet.");
                        }
                        for (idx, item) in items.iter().enumerate() {
                            theme::list_row(ui, idx, false, 0, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(item)
                                            .monospace()
                                            .size(theme::LIST_ITEM_FONT_SIZE),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false)
                                                .on_hover_text("Remove this entry")
                                                .clicked()
                                            {
                                                remove_idx = Some(idx);
                                            }
                                        },
                                    );
                                });
                            });
                        }
                    });
            });
            if let Some(idx) = remove_idx {
                items.remove(idx);
                changed = true;
            }
            if changed {
                cfg.whitelist_map_maps = items.join("\n");
                dirty = true;
            }
        });

        ui.add_space(crate::theme::Space::XS);

        theme::card(ui, "Retry Settings", |ui| {
            ui.horizontal(|ui| {
                ui.label("Relog delay");
                dirty |= ui
                    .add_sized(
                        [82.0, crate::theme::Space::CONTROL_H_COMPACT],
                        egui::DragValue::new(&mut cfg.relog_delay)
                            .range(1000..=30000)
                            .speed(100)
                            .suffix(" ms"),
                    )
                    .changed();
            });
            ui.horizontal(|ui| {
                dirty |=
                    crate::theme::checkbox(ui, &mut cfg.stop_failed_goto, "Stop if joining fails")
                        .on_hover_text("Stop the Follower after too many failed tries to join")
                        .changed();
                ui.label("Max fails");
                dirty |= ui
                    .add_sized(
                        [52.0, crate::theme::Space::CONTROL_H_COMPACT],
                        egui::DragValue::new(&mut cfg.stop_failed_goto_limit)
                            .range(1..=50)
                            .suffix("x"),
                    )
                    .on_hover_text("How many failed tries before the Follower stops")
                    .changed();
            });
        });

        dirty
    }

    fn handle_load_config(&mut self) {
        let Some(ref picker) = self.pick_json else {
            self.status_msg = Some(("No file dialog available".into(), true));
            return;
        };
        if let Some(path) = picker() {
            match self.bot.maid.load_json_file(&path) {
                Ok(name) => {
                    self.bot.logs.push_debug(format!("[Follower] Loaded `{name}`"));
                    self.status_msg = Some((format!("Loaded {name}"), false));
                }
                Err(e) => {
                    self.bot.logs.push_debug(format!("[Follower] Load failed: {e}"));
                    self.status_msg = Some((e, true));
                }
            }
        }
    }

    fn handle_save_config(&mut self) {
        let Some(ref saver) = self.save_json else {
            self.status_msg = Some(("No file dialog available".into(), true));
            return;
        };
        if let Some(path) = saver() {
            match self.bot.maid.save_json_file(&path) {
                Ok(name) => {
                    self.bot.logs.push_debug(format!("[Follower] Saved `{name}`"));
                    self.status_msg = Some((format!("Saved {name}"), false));
                }
                Err(e) => {
                    self.bot.logs.push_debug(format!("[Follower] Save failed: {e}"));
                    self.status_msg = Some((e, true));
                }
            }
        }
    }
}

fn lines_to_vec(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId};

    /// The Follower window in a bare egui context, driven through its accessibility tree:
    /// widgets are found by role and text and clicked or focused by accessibility actions, so
    /// the test never depends on where a widget is drawn.
    struct Harness {
        bot: Arc<Bot>,
        ctx: Context,
        window: MaidWindow,
        nodes: Vec<(NodeId, Node)>,
    }

    impl Harness {
        /// A window over a tab whose owner named `leader`, after that leader's `.target` moved
        /// the follow target to `moved_to`.
        fn new(leader: &str, moved_to: &str) -> Self {
            let bot = Bot::new();
            bot.maid
                .set_config_naming_target(MaidConfig { target: leader.into(), ..MaidConfig::default() });
            bot.maid.set_follow_target(moved_to);
            let ctx = Context::default();
            ctx.enable_accesskit();
            let mut window = MaidWindow::new(bot.clone(), None, None);
            window.open = true;
            *window.players_cache.lock().unwrap() = vec![leader.to_string(), moved_to.to_string()];
            let mut harness = Self { bot, ctx, window, nodes: Vec::new() };
            harness.frame(Vec::new());
            harness.frame(Vec::new());
            harness
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            let window = &mut self.window;
            let mut out = self.ctx.run_ui(input, |ui| window.show(ui.ctx()));
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update.take() {
                self.nodes = update.nodes;
            }
        }

        fn try_find(&self, role: Role, text: &str) -> Option<NodeId> {
            self.nodes
                .iter()
                .find(|(_, n)| {
                    n.role() == role && (n.label() == Some(text) || n.value() == Some(text))
                })
                .map(|(id, _)| *id)
        }

        fn find(&self, role: Role, text: &str) -> NodeId {
            self.try_find(role, text).unwrap_or_else(|| {
                let seen: Vec<_> = self
                    .nodes
                    .iter()
                    .filter_map(|(_, n)| Some((n.role(), n.label().or(n.value())?.to_string())))
                    .collect();
                panic!("no {role:?} \"{text}\" in the Follower window: {seen:?}")
            })
        }

        /// Picks `name` in the Players list, opening the list first unless it is open. (A
        /// click sent as an accessibility action does not close egui's popup the way a pointer
        /// click does.)
        fn pick_player(&mut self, name: &str) {
            if self.try_find(Role::Button, name).is_none() {
                self.act(Action::Click, Role::ComboBox, "Players");
            }
            self.act(Action::Click, Role::Button, name);
        }

        fn act(&mut self, action: Action, role: Role, text: &str) {
            let target_node = self.find(role, text);
            let request = ActionRequest { action, target_tree: TreeId::ROOT, target_node, data: None };
            self.frame(vec![egui::Event::AccessKitActionRequest(request)]);
            self.frame(Vec::new());
        }

        fn follow_and_leader(&self) -> (String, String) {
            (self.bot.maid.follow_target(), self.bot.maid.leader())
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            self.bot.shutdown();
        }
    }

    #[test]
    fn picking_the_name_a_leader_set_from_the_players_list_names_it_the_leader() {
        let mut h = Harness::new("Alpha", "Beta");
        assert_eq!(h.follow_and_leader(), ("Beta".into(), "Alpha".into()));
        h.pick_player("Beta");
        assert_eq!(h.follow_and_leader(), ("Beta".into(), "Beta".into()));
        // And the old leader, picked back, is named again.
        h.pick_player("Alpha");
        assert_eq!(h.follow_and_leader(), ("Alpha".into(), "Alpha".into()));
    }

    #[test]
    fn the_me_button_names_the_player_even_when_a_leader_set_that_name() {
        let mut h = Harness::new("Alpha", "Hero");
        h.bot.state.player.write().username = "Hero".into();
        h.act(Action::Click, Role::Button, "Me");
        assert_eq!(h.follow_and_leader(), ("Hero".into(), "Hero".into()));
    }

    #[test]
    fn typing_a_name_names_it_and_other_edits_name_no_one() {
        let mut h = Harness::new("Alpha", "Beta");
        // Another setting written back: the follow target and the leader stay as they were.
        h.act(Action::Click, Role::ComboBox, "None");
        h.act(Action::Click, Role::Button, "Auto Potion");
        assert_eq!(h.bot.maid.config().ultra_boss_mode(), UltraBossMode::AutoPotion);
        assert_eq!(h.follow_and_leader(), ("Beta".into(), "Alpha".into()));
        // Typing in Who to follow names what was typed.
        h.act(Action::Focus, Role::TextInput, "Beta");
        h.frame(vec![egui::Event::Text("x".into())]);
        h.frame(Vec::new());
        let (follow, leader) = h.follow_and_leader();
        assert_ne!(follow, "Beta", "typing never reached the follow target");
        assert!(follow.contains('x'), "{follow}");
        assert_eq!(leader, follow);
    }
}
