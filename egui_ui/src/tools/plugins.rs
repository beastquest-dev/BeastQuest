//! Lua Plugin Manager window & dynamic declarative plugin UI renderer.

use grimlite_bot::home_path::HomeDisplay;
use crate::bot_managers::FileDialogFn;
use crate::{show_detached_window_sized, theme};
use egui::{Color32, Context, RichText, ScrollArea, Slider, Ui};
use grimlite_bot::Bot;
use grimlite_bot::plugins::{PluginListEntry, PluginManager, UiNode, UiValue};
use grimlite_bot::script_library::sha256_hex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub struct PluginsWindow {
    bot: Arc<Bot>,
    pub open: bool,
    pick_plugin: Option<FileDialogFn>,
    entries: Vec<PluginListEntry>,
    needs_scan: bool,
    status_msg: Option<(String, bool)>,
    /// The plugin file waiting on the script approval dialog.
    waiting: Option<Waiting>,
    /// The dialog for [`Self::waiting`] is still to be opened.
    ask: bool,
    /// Where installs go; the plugins folder unless a test sets another.
    pub(crate) dir: Option<PathBuf>,
}

/// The bytes read when the owner picked the file. They are what the dialog shows and what gets
/// installed; the picked file may be a temporary one that is gone by then.
struct Waiting {
    path: PathBuf,
    source: Vec<u8>,
    install: bool,
}

impl PluginsWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            bot,
            open: false,
            pick_plugin: None,
            entries: Vec::new(),
            needs_scan: true,
            status_msg: None,
            waiting: None,
            ask: false,
            dir: None,
        }
    }

    pub fn set_plugin_dialog(&mut self, pick_plugin: Option<FileDialogFn>) {
        self.pick_plugin = pick_plugin;
    }

    pub fn install_plugin_from_path(&mut self, path: &std::path::Path) {
        let source = match std::fs::read(path) {
            Ok(source) => source,
            Err(e) => {
                self.status_msg = Some((format!("Failed to read {}: {e}", path.shown()), true));
                return;
            }
        };
        if let Err(e) = PluginManager::check_plugin(path, &source) {
            self.status_msg = Some((e, true));
        } else if !self.bot.plugins.is_approved_source(&self.bot, &source) {
            // Nothing is copied or stopped until the owner approves: Cancel keeps what is there.
            self.ask_first(path.to_path_buf(), source, true);
        } else if let Some(installed) = self.install(path, &source) {
            self.load_or_ask(installed);
        }
        self.entries = self.bot.plugins.list_entries();
    }

    fn install(&mut self, picked: &std::path::Path, source: &[u8]) -> Option<PathBuf> {
        let dir = self.dir.clone().unwrap_or_else(PluginManager::plugins_dir);
        self.bot
            .plugins
            .install_plugin(&self.bot, picked, source, &dir)
            .map_err(|e| self.status_msg = Some((e, true)))
            .ok()
    }

    fn ask_first(&mut self, path: PathBuf, source: Vec<u8>, install: bool) {
        self.status_msg = Some((format!("Check {} before it runs.", plugin_id(&path)), false));
        self.waiting = Some(Waiting { path, source, install });
        self.ask = true;
    }

    /// Loads an approved plugin file; any other is handed to the script approval dialog.
    fn load_or_ask(&mut self, path: PathBuf) {
        if !self.bot.plugins.is_approved(&self.bot, &path) {
            match std::fs::read(&path) {
                Ok(source) => self.ask_first(path, source, false),
                Err(e) => self.status_msg = Some((format!("Failed to read {}: {e}", path.shown()), true)),
            }
            return;
        }
        self.status_msg = Some(match self.bot.plugins.load_plugin(self.bot.clone(), path) {
            Ok(id) => (format!("Loaded {id}"), false),
            Err(e) => (e, true),
        });
    }

    /// The plugin (name, bytes) to show in the approval dialog, once.
    pub fn take_approval_request(&mut self) -> Option<(String, Vec<u8>)> {
        if !std::mem::take(&mut self.ask) {
            return None;
        }
        self.waiting
            .as_ref()
            .map(|w| (plugin_id(&w.path), w.source.clone()))
    }

    /// The dialog's answer for the file with this SHA-256: `None` is Cancel, `Some(load)` an
    /// approval. Either way nothing is left waiting, so no later approval finishes an old request.
    pub fn approval_answered(&mut self, sha256: &str, load: Option<bool>) {
        let Some(waiting) = self.waiting.take_if(|w| sha256_hex(&w.source) == sha256) else {
            return;
        };
        let id = plugin_id(&waiting.path);
        let Some(load) = load else {
            self.status_msg = Some((format!("{id} was not approved."), false));
            return;
        };
        let path = if waiting.install {
            self.install(&waiting.path, &waiting.source)
        } else {
            Some(waiting.path)
        };
        match path {
            Some(path) if load => self.load_or_ask(path),
            Some(_) => self.status_msg = Some((format!("Approved {id}."), false)),
            None => {}
        }
        self.needs_scan = true;
    }

    pub fn has_open_window(&self) -> bool {
        self.open || self.bot.plugins.any_window_open()
    }

    pub fn toggle_open(&mut self) {
        self.open = !self.open;
        if self.open {
            self.needs_scan = true;
        }
    }

    /// Renders quick items for the top navbar `Plugins` dropdown menu.
    pub fn menu_items(&mut self, ui: &mut Ui) {
        if ui
            .selectable_label(self.open, "Plugin Manager...")
            .on_hover_text("Add, load or remove plugins")
            .clicked()
        {
            self.toggle_open();
            ui.close();
        }

        let loaded: Vec<PluginListEntry> = self
            .bot
            .plugins
            .list_entries()
            .into_iter()
            .filter(|e| e.loaded && e.has_ui)
            .collect();

        if !loaded.is_empty() {
            ui.separator();
            for entry in loaded {
                if ui
                    .selectable_label(entry.window_open, &entry.meta.name)
                    .on_hover_text("Show or hide this plugin's window")
                    .clicked()
                {
                    self.bot
                        .plugins
                        .set_window_open(&entry.id, !entry.window_open);
                    ui.close();
                }
            }
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        if self.open {
            if self.needs_scan {
                self.entries = self.bot.plugins.list_entries();
                self.needs_scan = false;
            }
            self.show_manager_window(ctx);
        }

        self.show_plugin_ui_windows(ctx);
    }

    fn show_manager_window(&mut self, ctx: &Context) {
        let mut open = self.open;
        let plugins_dir = PluginManager::plugins_dir();

        show_detached_window_sized(
            ctx,
            "grimlite_plugin_manager",
            "Plugins",
            [420.0, 360.0],
            Some([360.0, 260.0]),
            &mut open,
            |ui| {
                crate::theme::comfortable(ui);

                ui.label(
                    RichText::new(
                        "Plugins are small add-on scripts that give the app extra tools.",
                    )
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
                );

                // Top toolbar
                ui.horizontal(|ui| {
                    if self.pick_plugin.is_some()
                        && theme::primary_button(ui, "Browse & Load...", [112.0, crate::theme::Space::CONTROL_H_COMPACT])
                            .on_hover_text("Pick a plugin file. It is copied to the folder and started")
                            .clicked()
                        && let Some(ref picker) = self.pick_plugin
                        && let Some(path) = picker()
                    {
                        self.install_plugin_from_path(&path);
                    }

                    if ui
                        .button("Refresh")
                        .on_hover_text("Look for new or changed plugins in the folder")
                        .clicked()
                    {
                        self.entries = self.bot.plugins.list_entries();
                        self.status_msg = None;
                    }
                });

                ui.label(
                    RichText::new(format!("Folder: {}", plugins_dir.shown()))
                        .small()
                        .color(theme::Palette::TEXT_MUTED),
                );

                if let Some((ref msg, is_err)) = self.status_msg {
                    ui.label(RichText::new(msg).small().color(if is_err {
                        theme::Palette::DANGER
                    } else {
                        theme::Palette::SUCCESS
                    }));
                }

                ui.separator();

                let mut rescan = false;
                let mut load = None;
                ScrollArea::vertical()
                    .id_salt("grimlite_plugin_manager_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.entries.is_empty() {
                            theme::card(ui, "No Plugins Found", |ui| {
                                ui.label(
                                    RichText::new(
                                        "Click \"Browse & Load...\" to install a .lua plugin, or place .lua files directly in the plugins folder above.",
                                    )
                                    .small()
                                    .color(theme::Palette::TEXT_MUTED),
                                );
                            });
                            return;
                        }

                        for entry in &self.entries {
                            theme::card(ui, "", |ui| {
                                ui.horizontal(|ui| {
                                    // Status indicator dot
                                    let dot_color = if entry.last_error.is_some() {
                                        theme::Palette::DANGER
                                    } else if entry.loaded {
                                        theme::Palette::SUCCESS
                                    } else {
                                        theme::Palette::TEXT_MUTED
                                    };
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(8.0, 8.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(rect.center(), 3.5, dot_color);

                                    ui.label(
                                        RichText::new(&entry.meta.name)
                                            .strong()
                                            .color(theme::Palette::TEXT_PRIMARY),
                                    );
                                    ui.label(
                                        RichText::new(format!("v{}", entry.meta.version))
                                            .small()
                                            .color(theme::Palette::TEXT_MUTED),
                                    );

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if entry.loaded {
                                                if theme::danger_button(
                                                    ui,
                                                    "Unload",
                                                    true,
                                                    [56.0, crate::theme::Space::CONTROL_H_COMPACT],
                                                )
                                                .on_hover_text("Stop this plugin and delete its file")
                                                .clicked()
                                                {
                                                    match self
                                                        .bot
                                                        .plugins
                                                        .unload_and_remove_plugin(&entry.id)
                                                    {
                                                        Ok(()) => {
                                                            self.status_msg = Some((
                                                                format!(
                                                                    "Unloaded & removed {}",
                                                                    entry.id
                                                                ),
                                                                false,
                                                            ));
                                                        }
                                                        Err(e) => {
                                                            self.status_msg = Some((e, true));
                                                        }
                                                    }
                                                    rescan = true;
                                                }
                                                if entry.has_ui
                                                    && ui
                                                        .add_sized(
                                                            [36.0, crate::theme::Space::CONTROL_H_COMPACT],
                                                            egui::Button::new("UI"),
                                                        )
                                                        .on_hover_text("Show or hide this plugin's window")
                                                        .clicked()
                                                {
                                                    self.bot.plugins.set_window_open(
                                                        &entry.id,
                                                        !entry.window_open,
                                                    );
                                                    rescan = true;
                                                }
                                            } else if theme::secondary_button(
                                                ui,
                                                "Load",
                                                [54.0, crate::theme::Space::CONTROL_H_COMPACT],
                                            )
                                            .on_hover_text("Start this plugin")
                                            .clicked()
                                            {
                                                load = Some(entry.path.clone());
                                                rescan = true;
                                            }
                                        },
                                    );
                                });

                                if !entry.meta.author.is_empty() {
                                    ui.label(
                                        RichText::new(format!(
                                            "by {}  ·  {}.lua",
                                            entry.meta.author, entry.id
                                        ))
                                        .small()
                                        .color(theme::Palette::TEXT_MUTED),
                                    );
                                }
                                if !entry.meta.description.is_empty() {
                                    ui.label(
                                        RichText::new(&entry.meta.description)
                                            .small()
                                            .color(theme::Palette::TEXT_PRIMARY),
                                    );
                                }
                                if let Some(ref err) = entry.last_error {
                                    ui.label(
                                        RichText::new(format!("Error: {err}"))
                                            .small()
                                            .color(theme::Palette::DANGER),
                                    );
                                }
                            });
                            ui.add_space(crate::theme::Space::XS);
                        }
                    });

                if let Some(path) = load {
                    self.load_or_ask(path);
                }
                if rescan {
                    self.entries = self.bot.plugins.list_entries();
                }
            },
        );

        self.open = open;
    }

    fn show_plugin_ui_windows(&mut self, ctx: &Context) {
        let snapshots = self.bot.plugins.open_ui_snapshots();
        for (id, snap) in snapshots {
            let mut open = true;
            let win_id = format!("grimlite_lua_plugin_{id}");
            let title = snap.meta.name.clone();
            let mut values = snap.values;

            let is_mobile = ctx
                .data(|d| {
                    d.get_temp::<egui::Rect>(egui::Id::new(
                        crate::mobile::MOBILE_CONSTRAIN_RECT_KEY,
                    ))
                })
                .is_some();

            show_detached_window_sized(
                ctx,
                &win_id,
                &title,
                [290.0, 0.0],
                Some([240.0, 80.0]),
                &mut open,
                |ui| {
                    crate::theme::comfortable(ui);
                    let mut render_body = |ui: &mut Ui| {
                        render_nodes(ui, &self.bot, &id, &snap.nodes, &mut values);
                        if let Some(ref err) = snap.last_error {
                            ui.add_space(crate::theme::Space::XS);
                            ui.label(
                                RichText::new(format!("Lua Error: {err}"))
                                    .small()
                                    .color(theme::Palette::DANGER),
                            );
                        }
                    };
                    if is_mobile {
                        ScrollArea::vertical()
                            .id_salt(format!("lua_plugin_scroll_{id}"))
                            .auto_shrink([false, true])
                            .show(ui, render_body);
                    } else {
                        render_body(ui);
                    }
                },
            );

            if !open {
                self.bot.plugins.set_window_open(&id, false);
                self.needs_scan = true;
            }
        }
    }
}

fn render_nodes(
    ui: &mut Ui,
    bot: &Arc<Bot>,
    plugin_id: &str,
    nodes: &[UiNode],
    values: &mut HashMap<String, UiValue>,
) {
    for node in nodes {
        match node {
            UiNode::Card { title, items } => {
                theme::card(ui, title, |ui| {
                    render_nodes(ui, bot, plugin_id, items, values);
                });
                ui.add_space(crate::theme::Space::XS);
            }
            UiNode::Row { items } => {
                ui.horizontal(|ui| {
                    render_nodes(ui, bot, plugin_id, items, values);
                });
            }
            UiNode::List {
                id,
                height,
                on_reorder,
                items,
            } => {
                render_list_node(ui, bot, plugin_id, id, *height, on_reorder.as_deref(), items, values);
            }
            UiNode::Label {
                text,
                muted,
                strong,
                color,
            } => {
                let mut rt = RichText::new(text);
                if *muted {
                    rt = rt.small().color(theme::Palette::TEXT_MUTED);
                }
                if *strong {
                    rt = rt.strong();
                }
                if let Some([r, g, b]) = *color {
                    rt = rt.color(Color32::from_rgb(r, g, b));
                }
                ui.label(rt);
            }
            UiNode::Input { id, hint, width } => {
                let mut buf = match values.get(id) {
                    Some(UiValue::Text(s)) => s.clone(),
                    _ => String::new(),
                };
                let w = width.unwrap_or_else(|| ui.available_width().max(80.0));
                if theme::text_input(ui, &mut buf, hint, w).changed() {
                    let val = UiValue::Text(buf);
                    values.insert(id.clone(), val.clone());
                    bot.plugins.send_change(plugin_id, id.clone(), val, None);
                }
            }
            UiNode::Checkbox {
                id,
                label,
                on_change,
            } => {
                let mut checked = matches!(values.get(id), Some(UiValue::Bool(true)));
                if theme::checkbox(ui, &mut checked, label).changed() {
                    let val = UiValue::Bool(checked);
                    values.insert(id.clone(), val.clone());
                    bot.plugins
                        .send_change(plugin_id, id.clone(), val, on_change.clone());
                }
            }
            UiNode::Toggle {
                id,
                label_off,
                label_on,
                on_change,
                full_width,
            } => {
                let active = matches!(values.get(id), Some(UiValue::Bool(true)));
                let size = full_width.then(|| [ui.available_width(), crate::theme::Space::CONTROL_H_COMPACT]);
                if theme::toggle_button(ui, active, true, label_off, label_on, size).clicked() {
                    let val = UiValue::Bool(!active);
                    values.insert(id.clone(), val.clone());
                    bot.plugins
                        .send_change(plugin_id, id.clone(), val, on_change.clone());
                }
            }
            UiNode::Segmented {
                id,
                options,
                bool_mode,
                on_change,
                width,
            } => {
                let total_w = width.unwrap_or_else(|| ui.available_width()).max(80.0);
                let opt_refs: Vec<&str> = options.iter().map(String::as_str).collect();
                if *bool_mode {
                    let prev = matches!(values.get(id), Some(UiValue::Bool(true)));
                    let mut idx = usize::from(prev);
                    theme::segmented_options(ui, &mut idx, &opt_refs, total_w);
                    let active = idx != 0;
                    if active != prev {
                        let val = UiValue::Bool(active);
                        values.insert(id.clone(), val.clone());
                        bot.plugins
                            .send_change(plugin_id, id.clone(), val, on_change.clone());
                    }
                } else {
                    let prev_idx = match values.get(id) {
                        Some(UiValue::Text(s)) => options.iter().position(|o| o == s).unwrap_or(0),
                        _ => 0,
                    };
                    let mut idx = prev_idx;
                    theme::segmented_options(ui, &mut idx, &opt_refs, total_w);
                    if idx != prev_idx
                        && let Some(selected) = options.get(idx)
                    {
                        let val = UiValue::Text(selected.clone());
                        values.insert(id.clone(), val.clone());
                        bot.plugins
                            .send_change(plugin_id, id.clone(), val, on_change.clone());
                    }
                }
            }
            UiNode::Button {
                label,
                primary,
                danger,
                on_click,
                width,
            } => {
                let size = [width.unwrap_or(72.0), crate::theme::Space::CONTROL_H_COMPACT];
                let clicked = if *danger {
                    theme::danger_button(ui, label, true, size).clicked()
                } else if *primary {
                    theme::primary_button(ui, label, size).clicked()
                } else {
                    ui.add_sized(size, egui::Button::new(label)).clicked()
                };
                if clicked && !on_click.is_empty() {
                    bot.plugins.send_click(plugin_id, on_click.clone());
                }
            }
            UiNode::Slider {
                id,
                label,
                min,
                max,
                on_change,
            } => {
                let mut num = match values.get(id) {
                    Some(UiValue::Number(n)) => *n,
                    _ => *min,
                };
                ui.horizontal(|ui| {
                    if !label.is_empty() {
                        ui.label(label);
                    }
                    if ui.add(Slider::new(&mut num, *min..=*max)).changed() {
                        let val = UiValue::Number(num);
                        values.insert(id.clone(), val.clone());
                        bot.plugins
                            .send_change(plugin_id, id.clone(), val, on_change.clone());
                    }
                });
            }
            UiNode::Separator => {
                ui.separator();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_list_node(
    ui: &mut Ui,
    bot: &Arc<Bot>,
    plugin_id: &str,
    list_id: &str,
    height: Option<f32>,
    on_reorder: Option<&str>,
    items: &[UiNode],
    values: &mut HashMap<String, UiValue>,
) {
    let Some(cb) = on_reorder.filter(|s| !s.trim().is_empty()) else {
        theme::list_box(ui, height, |ui| {
            ScrollArea::vertical()
                .id_salt(format!("lua_plugin_list_{plugin_id}_{list_id}"))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    render_nodes(ui, bot, plugin_id, items, values);
                });
        });
        return;
    };

    let indices: Vec<usize> = (0..items.len()).collect();
    let can_reorder = items.len() > 1;
    let reordered = theme::reorderable_list_box(
        ui,
        ("lua_plugin_list", plugin_id, list_id),
        height,
        items.len(),
        &indices,
        can_reorder,
        None,
        "",
        |_| false,
        |idx| items.get(idx).and_then(extract_node_preview),
        |ui, idx| match &items[idx] {
            UiNode::Row { items: inner } => {
                render_nodes(ui, bot, plugin_id, inner, values);
            }
            other => {
                render_nodes(ui, bot, plugin_id, std::slice::from_ref(other), values);
            }
        },
    );

    if let Some(evt) = reordered {
        bot.plugins
            .send_reorder(plugin_id, cb.to_string(), evt.from + 1, evt.to + 1);
    }
}

fn extract_node_preview(node: &UiNode) -> Option<String> {
    match node {
        UiNode::Label { text, .. } if !text.trim().is_empty() => Some(text.clone()),
        UiNode::Row { items } => items.iter().find_map(extract_node_preview),
        _ => None,
    }
}

fn plugin_id(path: &std::path::Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
