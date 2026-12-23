//! Bot Manager - bot file half of the Files and Help tab (Load and Save `.gbot`).

use grimlite_bot::home_path::HomeDisplay;
use super::{BotManagerWindow, group_box, two_columns};
use crate::theme;
use egui::text::LayoutJob;
use egui::{
    Color32, ColorImage, CornerRadius, FontId, Rect, RichText, ScrollArea, Sense, Shape, Stroke,
    StrokeKind, TextFormat, TextureHandle, TextureOptions, Ui, pos2, vec2,
};
use grimlite_bot::gbot::{
    BotCommand, BotConfig, bots_folder_config_path, custom_bots_mirror_dir,
    detect_default_bots_folder, load_saved_bots_folder,
};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) struct DiskBotFile {
    pub name: String,
    pub rel_path: String,
    pub path: PathBuf,
}

#[derive(Default)]
struct BotTreeNode<'a> {
    dirs: BTreeMap<String, BotTreeNode<'a>>,
    files: Vec<&'a DiskBotFile>,
}

impl<'a> BotTreeNode<'a> {
    fn insert(&mut self, entry: &'a DiskBotFile) {
        let parts: Vec<&str> = entry
            .rel_path
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() <= 1 {
            self.files.push(entry);
            return;
        }
        let mut node = self;
        for dir in &parts[..parts.len() - 1] {
            node = node.dirs.entry((*dir).to_string()).or_default();
        }
        node.files.push(entry);
    }

    fn total_files(&self) -> usize {
        self.files.len()
            + self
                .dirs
                .values()
                .map(BotTreeNode::total_files)
                .sum::<usize>()
    }

    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.dirs.values().all(BotTreeNode::is_empty)
    }
}

struct ClickedBot {
    path: PathBuf,
    rel_path: String,
    name: String,
}

impl BotManagerWindow {
    // ---- Files & Help tab: bot files on top, list summary and shortcuts below ----

    pub(super) fn show_files_help_tab(&mut self, ui: &mut Ui, cfg: &mut BotConfig, dirty: &mut bool) {
        self.show_bots_tab(ui, cfg, dirty);
        ui.add_space(crate::theme::Space::MD);
        self.show_info_tab(ui, cfg);
    }

    pub(super) fn show_bots_tab(&mut self, ui: &mut Ui, cfg: &mut BotConfig, dirty: &mut bool) {
        let panel_h = ui.available_height().max(260.0);
        two_columns(ui, |cols| {
            cols[0].set_min_height(panel_h);
            group_box(&mut cols[0], "Bot File (.gbot)", |ui| {
                let half = ((ui.available_width() - 5.0) * 0.5).max(60.0);
                ui.horizontal(|ui| {
                    if theme::secondary_button(ui, "Load .gbot...", [half, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Open a bot file from your computer.")
                        .clicked()
                        && let Some(pick) = &self.pick_gbot
                        && let Some(path) = pick()
                    {
                        match self.bot.load_gbot_file(&path) {
                            Ok(()) => {
                                *cfg = self.bot.runner.config();
                                self.selected.clear();
                                self.anchor = None;
                                self.active_bot_file.clear();
                                let name = file_name_or_path(&path);
                                self.status = format!("Loaded: {name}");
                            }
                            Err(e) => self.status = format!("Load error: {e}"),
                        }
                    }
                    if theme::secondary_button(ui, "Save .gbot...", [half, crate::theme::Space::CONTROL_H_COMPACT])
                        .on_hover_text("Save this bot to a file you can share.")
                        .clicked()
                        && let Some(save) = &self.save_gbot
                    {
                        self.bot.runner.update_config(cfg.clone());
                        if let Some(path) = save() {
                            match self.bot.save_gbot_file(&path) {
                                Ok(()) => {
                                    let name = file_name_or_path(&path);
                                    self.status = format!("Saved: {name}");
                                }
                                Err(e) => self.status = format!("Save error: {e}"),
                            }
                        }
                    }
                });

                ui.add_space(crate::theme::Space::SM);
                ui.label(RichText::new("Author").small().weak());
                *dirty |= theme::text_input(ui, &mut cfg.author, "Bot author", f32::INFINITY)
                    .on_hover_text("Your name. It is saved inside the bot file.")
                    .changed();

                if !self.status.is_empty() {
                    ui.add_space(crate::theme::Space::SM);
                    ui.label(RichText::new(&self.status).small().weak());
                }
                ui.add_space(crate::theme::Space::XS);
                crate::tools::progress_view::panel(ui, &self.bot);
            });

            cols[0].add_space(crate::theme::Space::SM);
            group_box(&mut cols[0], "", |ui| {
                show_description_box(ui, cfg, dirty);
            });

            cols[1].set_min_height(panel_h);
            group_box(&mut cols[1], "Bot Files", |ui| {
                self.show_bot_files_box(ui, cfg, dirty);
            });
        });
    }

    pub(super) fn ensure_bots_loaded(&mut self) {
        if self.disk_bots_loaded {
            return;
        }
        self.disk_bots_loaded = true;
        if let Some(saved) = load_saved_bots_folder() {
            self.bots_folder = Some(saved.clone());
            if let Ok(files) = scan_disk_bots_checked(&saved) {
                sync_custom_bots_mirror(&saved, &files);
                self.disk_bot_files = files;
                return;
            }
            // On macOS App Sandbox, user-selected folder access expires across restarts.
            // Fall back to the synced sandbox mirror of that folder if available.
            let mirror = custom_bots_mirror_dir();
            if let Ok(mirror_files) = scan_disk_bots_checked(&mirror)
                && !mirror_files.is_empty()
            {
                self.disk_bot_files = mirror_files;
                return;
            }
        }

        if let Some(default_dir) = detect_default_bots_folder() {
            self.bots_folder = Some(default_dir.clone());
            self.disk_bot_files = scan_disk_bots_checked(&default_dir).unwrap_or_default();
        } else {
            self.bots_folder = None;
            self.disk_bot_files.clear();
        }
    }

    fn show_bot_files_box(&mut self, ui: &mut Ui, cfg: &mut BotConfig, dirty: &mut bool) {
        self.ensure_bots_loaded();

        ui.horizontal(|ui| {
            let mut btn_reserve = 0.0;
            if self.pick_bots_folder.is_some() {
                btn_reserve += 76.0;
            }
            let has_query = !self.bot_files_search.is_empty();
            if has_query {
                btn_reserve += 24.0;
            }

            let input_w = (ui.available_width() - btn_reserve).max(60.0);
            theme::text_input(ui, &mut self.bot_files_search, "Search bots...", input_w)
                .on_hover_text("Type to filter the bot list.");
            if has_query && crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(crate::theme::Space::CONTROL_H_COMPACT, crate::theme::Space::CONTROL_H_COMPACT), true, false).on_hover_text("Clear the search.").clicked() {
                self.bot_files_search.clear();
            }

            if let Some(pick_folder) = &self.pick_bots_folder
                && theme::secondary_button(ui, "Set Folder", [72.0, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Choose a folder of .gbot bots to browse.")
                    .clicked()
                && let Some(folder) = pick_folder()
            {
                self.set_bots_folder(folder);
            }
        });

        let folder_label = match &self.bots_folder {
            Some(dir) => format!("Folder: {}", dir.shown()),
            None => "No bot folder yet".to_string(),
        };
        ui.add(egui::Label::new(RichText::new(folder_label).small().weak()).truncate());
        ui.add_space(crate::theme::Space::XS);

        let query = self.bot_files_search.trim().to_ascii_lowercase();
        let searching = !query.is_empty();

        let mut tree = BotTreeNode::default();
        for entry in &self.disk_bot_files {
            if searching
                && !entry.name.to_ascii_lowercase().contains(&query)
                && !entry.rel_path.to_ascii_lowercase().contains(&query)
            {
                continue;
            }
            tree.insert(entry);
        }

        let list_h = (ui.available_height() - 8.0).max(80.0);
        let mut clicked: Option<ClickedBot> = None;

        theme::list_box(ui, Some(list_h), |ui| {
            ScrollArea::vertical()
                .id_salt("bots_bundled_files_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if tree.is_empty() {
                        ui.add_space(crate::theme::Space::SM);
                        let empty_msg = if searching { "No matching bot files." } else { NO_BOTS };
                        ui.label(RichText::new(empty_msg).small().weak().italics());
                        return;
                    }

                    let mut row_idx = 0usize;
                    render_bot_tree(
                        ui,
                        &tree,
                        "",
                        0,
                        searching,
                        &self.active_bot_file,
                        &mut row_idx,
                        &mut clicked,
                    );
                });
        });

        let insert_cmd_mod = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
        if let Some(ClickedBot { path, rel_path, name }) = clicked {
            if insert_cmd_mod {
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&name)
                    .to_string();
                self.push_command(
                    cfg,
                    BotCommand::LoadBot {
                        bot_file_name: file_name,
                        bot_file_path: rel_path,
                        pass_drop_list: true,
                        pass_skill_preset: false,
                    },
                );
                *dirty = true;
            } else {
                match self.bot.load_gbot_file(&path) {
                    Ok(()) => {
                        *cfg = self.bot.runner.config();
                        self.selected.clear();
                        self.anchor = None;
                        self.active_bot_file = rel_path;
                        self.status = format!("Loaded: {name}");
                    }
                    Err(e) => self.status = format!("Load error: {e}"),
                }
            }
        }
    }

    /// Returns `(file_name, rel_path)` pairs for available `.gbot` scripts across all platforms.
    pub(super) fn available_bot_choices(&mut self) -> Vec<(String, String)> {
        self.ensure_bots_loaded();
        self.disk_bot_files
            .iter()
            .map(|d| {
                let fname = d
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&d.name)
                    .to_string();
                (fname, d.rel_path.clone())
            })
            .collect()
    }
}

/// The bot list with nothing in it: BeastQuest ships no bots.
const NO_BOTS: &str = "No bots here yet. To get some, open Farm, press Search all, then Download the script library or Get new scripts. Run them from Farm, or press Set Folder to browse them here.";

#[allow(clippy::too_many_arguments)]
fn render_bot_tree<'a>(
    ui: &mut Ui,
    node: &BotTreeNode<'a>,
    prefix: &str,
    depth: usize,
    searching: bool,
    active_bot_file: &str,
    row_idx: &mut usize,
    clicked: &mut Option<ClickedBot>,
) {
    for (dir_name, child) in &node.dirs {
        let dir_path = if prefix.is_empty() {
            dir_name.clone()
        } else {
            format!("{prefix}/{dir_name}")
        };
        let state_id = egui::Id::new(("bot_tree_dir", dir_path.as_str()));
        let mut is_open = if searching {
            true
        } else {
            ui.ctx().data(|d| d.get_temp::<bool>(state_id)).unwrap_or(false)
        };

        let count = child.total_files();
        let resp = bot_tree_folder_row(ui, *row_idx, depth, dir_name, count, is_open)
            .on_hover_text("Click to open or close this folder.");
        *row_idx += 1;

        if resp.clicked() && !searching {
            is_open = !is_open;
            ui.ctx().data_mut(|d| d.insert_temp(state_id, is_open));
        }

        if is_open {
            render_bot_tree(
                ui,
                child,
                &dir_path,
                depth + 1,
                searching,
                active_bot_file,
                row_idx,
                clicked,
            );
        }
    }

    for entry in &node.files {
        let selected = active_bot_file == entry.rel_path;
        let resp = bot_tree_file_row(ui, *row_idx, depth, &entry.name, selected)
            .on_hover_text(format!(
                "{}\nClick to load. Cmd/Ctrl-click adds it as a step.",
                entry.rel_path
            ));
        *row_idx += 1;
        if resp.clicked() {
            *clicked = Some(ClickedBot {
                path: entry.path.clone(),
                rel_path: entry.rel_path.clone(),
                name: entry.name.clone(),
            });
        }
    }
}

const TREE_INDENT_PX: f32 = 14.0;
const TREE_ROW_HEIGHT: f32 = 22.0;

fn paint_tree_guides(painter: &egui::Painter, rect: Rect, depth: usize) {
    let guide_stroke = Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::GUIDE);
    for d in 0..depth {
        let x = rect.left() + 11.0 + (d as f32) * TREE_INDENT_PX;
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], guide_stroke);
    }
}

fn bot_tree_folder_row(
    ui: &mut Ui,
    row_idx: usize,
    depth: usize,
    name: &str,
    count: usize,
    is_open: bool,
) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, TREE_ROW_HEIGHT), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(
                rect,
                CornerRadius::same(crate::theme::Radius::CHIP),
                theme::Palette::WASH,
            );
        } else if row_idx % 2 == 1 {
            painter.rect_filled(
                rect,
                CornerRadius::same(crate::theme::Radius::CHIP),
                theme::Palette::WASH_FAINT,
            );
        }

        paint_tree_guides(painter, rect, depth);

        let indent = (depth as f32) * TREE_INDENT_PX;
        let cy = rect.center().y;
        let chev_x = rect.left() + 10.0 + indent;
        let chev_stroke = Stroke::new(crate::theme::Line::FOCUS, theme::Palette::TEXT_MUTED);
        if is_open {
            painter.add(Shape::line(
                vec![
                    pos2(chev_x - 3.0, cy - 1.5),
                    pos2(chev_x, cy + 2.0),
                    pos2(chev_x + 3.0, cy - 1.5),
                ],
                chev_stroke,
            ));
        } else {
            painter.add(Shape::line(
                vec![
                    pos2(chev_x - 1.5, cy - 3.0),
                    pos2(chev_x + 2.0, cy),
                    pos2(chev_x - 1.5, cy + 3.0),
                ],
                chev_stroke,
            ));
        }

        // Minimal folder glyph
        let fx = chev_x + 12.0;
        let folder_color = if is_open {
            theme::Palette::ACCENT_BRAND
        } else {
            theme::Palette::ACCENT_PRIMARY
        };
        let folder_stroke = Stroke::new(crate::theme::Line::ICON, folder_color);
        let tab = Rect::from_min_max(pos2(fx - 5.0, cy - 4.5), pos2(fx - 0.5, cy - 2.5));
        let body = Rect::from_min_max(pos2(fx - 5.0, cy - 2.5), pos2(fx + 5.0, cy + 4.0));
        painter.rect_stroke(tab, CornerRadius::same(crate::theme::Radius::MARK), folder_stroke, StrokeKind::Inside);
        painter.rect_stroke(body, CornerRadius::same(crate::theme::Radius::MARK), folder_stroke, StrokeKind::Inside);

        let text_x = fx + 9.0;
        let count_text = format!("{count}");
        let count_galley = painter.layout_no_wrap(
            count_text,
            FontId::proportional(crate::theme::Type::CAPTION),
            theme::Palette::TEXT_MUTED,
        );
        let count_pos = pos2(
            rect.right() - 8.0 - count_galley.size().x,
            cy - count_galley.size().y * 0.5,
        );
        painter.galley(count_pos, count_galley, theme::Palette::TEXT_MUTED);

        let max_label_w = (count_pos.x - text_x - 6.0).max(20.0);
        let mut label_galley = painter.layout_no_wrap(
            name.to_string(),
            FontId::proportional(crate::theme::Type::CAPTION),
            theme::Palette::TEXT_TITLE,
        );
        if label_galley.size().x > max_label_w {
            let mut job = egui::text::LayoutJob::simple_singleline(
                name.to_string(),
                FontId::proportional(crate::theme::Type::CAPTION),
                theme::Palette::TEXT_TITLE,
            );
            job.wrap.max_width = max_label_w;
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            label_galley = painter.layout_job(job);
        }
        painter.galley(
            pos2(text_x, cy - label_galley.size().y * 0.5),
            label_galley,
            theme::Palette::TEXT_TITLE,
        );
    }

    response
}

fn bot_tree_file_row(
    ui: &mut Ui,
    row_idx: usize,
    depth: usize,
    name: &str,
    selected: bool,
) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, TREE_ROW_HEIGHT), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if selected {
            painter.rect_filled(rect, CornerRadius::same(crate::theme::Radius::CHIP), theme::Palette::ACCENT_SELECT);
            theme::paint_row_accent_bar(ui, rect, theme::Palette::ACCENT_BRAND);
        } else if response.hovered() {
            painter.rect_filled(
                rect,
                CornerRadius::same(crate::theme::Radius::CHIP),
                theme::Palette::WASH,
            );
        } else if row_idx % 2 == 1 {
            painter.rect_filled(
                rect,
                CornerRadius::same(crate::theme::Radius::CHIP),
                theme::Palette::WASH_FAINT,
            );
        }

        paint_tree_guides(painter, rect, depth);

        let indent = (depth as f32) * TREE_INDENT_PX;
        let cy = rect.center().y;
        // Align file icon with folder icon (chev_x + 12.0 = rect.left() + 22.0 + indent)
        let icon_x = rect.left() + 22.0 + indent;

        // Small script file glyph
        let icon_color = if selected {
            theme::Palette::ACCENT_BRAND
        } else {
            theme::Palette::TEXT_MUTED
        };
        let doc_rect = Rect::from_min_max(pos2(icon_x - 3.5, cy - 4.5), pos2(icon_x + 3.5, cy + 4.5));
        painter.rect_stroke(
            doc_rect,
            CornerRadius::same(crate::theme::Radius::MARK),
            Stroke::new(crate::theme::Line::ICON, icon_color),
            StrokeKind::Inside,
        );
        painter.line_segment(
            [pos2(icon_x - 1.6, cy - 1.2), pos2(icon_x + 1.6, cy - 1.2)],
            Stroke::new(crate::theme::Line::HAIRLINE, icon_color),
        );
        painter.line_segment(
            [pos2(icon_x - 1.6, cy + 1.4), pos2(icon_x + 1.2, cy + 1.4)],
            Stroke::new(crate::theme::Line::HAIRLINE, icon_color),
        );

        let text_x = icon_x + 9.0;
        let text_color = if selected {
            theme::Palette::TEXT_TITLE
        } else {
            theme::Palette::TEXT_PRIMARY
        };
        let max_label_w = (rect.right() - text_x - 6.0).max(20.0);
        let mut job = egui::text::LayoutJob::simple_singleline(
            name.to_string(),
            FontId::proportional(crate::theme::Type::CAPTION),
            text_color,
        );
        job.wrap.max_width = max_label_w;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        painter.galley(
            pos2(text_x, cy - galley.size().y * 0.5),
            galley,
            text_color,
        );
    }

    response
}

pub(super) fn set_bots_folder_on_window(win: &mut super::BotManagerWindow, folder: PathBuf) {
    save_bots_folder(Some(&folder));
    let files = scan_disk_bots_checked(&folder).unwrap_or_default();
    sync_custom_bots_mirror(&folder, &files);
    win.bots_folder = Some(folder);
    win.disk_bot_files = files;
}

pub(super) fn apply_picked_bots_folder_on_window(
    win: &mut super::BotManagerWindow,
    src_folder: &Path,
) {
    let files = scan_disk_bots_checked(src_folder).unwrap_or_default();
    sync_custom_bots_mirror(src_folder, &files);
    let mirror = custom_bots_mirror_dir();
    save_bots_folder(Some(&mirror));
    let mirrored_files = scan_disk_bots_checked(&mirror).unwrap_or_default();
    win.bots_folder = Some(mirror);
    win.disk_bot_files = mirrored_files;
    win.status = format!("Bots folder synced ({} files)", win.disk_bot_files.len());
}

fn save_bots_folder(path: Option<&Path>) {
    let cfg_path = bots_folder_config_path();
    match path {
        Some(dir) => {
            if let Some(parent) = cfg_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(cfg_path, dir.to_string_lossy().as_bytes());
        }
        None => {
            let _ = std::fs::remove_file(cfg_path);
        }
    }
}

fn sync_custom_bots_mirror(_src_root: &Path, files: &[DiskBotFile]) {
    let mirror = custom_bots_mirror_dir();
    let _ = std::fs::remove_dir_all(&mirror);
    if std::fs::create_dir_all(&mirror).is_err() {
        return;
    }
    for file in files {
        let dest = mirror.join(&file.rel_path);
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::copy(&file.path, &dest);
    }
}

fn scan_disk_bots_checked(root: &Path) -> std::io::Result<Vec<DiskBotFile>> {
    let mut out = Vec::new();
    collect_disk_bots(root, root, &mut out)?;
    out.sort_by(|a, b| a.rel_path.to_lowercase().cmp(&b.rel_path.to_lowercase()));
    Ok(out)
}

fn collect_disk_bots(root: &Path, dir: &Path, out: &mut Vec<DiskBotFile>) -> std::io::Result<()> {
    let read_dir = std::fs::read_dir(dir)?;
    let mut paths: Vec<PathBuf> = read_dir.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if path.is_dir() {
            let _ = collect_disk_bots(root, &path, out);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gbot"))
        {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let rel_path = rel.to_string_lossy().replace('\\', "/");
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("bot")
                .to_string();
            out.push(DiskBotFile {
                name,
                rel_path,
                path,
            });
        }
    }
    Ok(())
}

fn show_description_box(ui: &mut Ui, cfg: &mut BotConfig, dirty: &mut bool) {
    let is_rtf = is_rtf_text(&cfg.description);
    let edit_id = ui.id().with("desc_raw_edit");
    let mut edit_raw =
        is_rtf && ui.ctx().data(|d| d.get_temp::<bool>(edit_id)).unwrap_or(false);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = crate::theme::Space::SM;
        let (bar_rect, _) = ui.allocate_exact_size(vec2(2.5, 11.0), Sense::hover());
        ui.painter().rect_filled(
            bar_rect,
            CornerRadius::same(crate::theme::Radius::MARK),
            theme::Palette::ACCENT_BRAND,
        );
        ui.label(
            RichText::new("Description")
                .size(crate::theme::Type::CAPTION)
                .strong()
                .color(theme::Palette::TEXT_TITLE),
        );
        if is_rtf {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let lbl = if edit_raw { "Preview RTF" } else { "Edit Raw" };
                if ui
                    .small_button(lbl)
                    .on_hover_text("Switch between the formatted view and raw text.")
                    .clicked()
                {
                    edit_raw = !edit_raw;
                    ui.ctx().data_mut(|d| d.insert_temp(edit_id, edit_raw));
                }
            });
        }
    });
    ui.add_space(crate::theme::Space::XS);

    let box_h = (ui.available_height() - 8.0).max(80.0);
    if is_rtf && !edit_raw {
        let cached = cached_rtf_doc(ui.ctx(), &cfg.description);
        egui::Frame::new()
            .fill(theme::Palette::BG_INPUT)
            .stroke(Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::BORDER_SUBTLE))
            .corner_radius(egui::CornerRadius::same(crate::theme::Radius::CHIP))
            .inner_margin(crate::theme::Pad::GROUP)
            .show(ui, |ui| {
                ui.set_min_size(egui::vec2(ui.available_width(), box_h));
                ScrollArea::vertical()
                    .id_salt("bots_desc_rtf_scroll")
                    .auto_shrink([false, false])
                    .max_height(box_h - 16.0)
                    .show(ui, |ui| {
                        if cached.blocks.is_empty() {
                            ui.label(
                                RichText::new("No description.")
                                    .small()
                                    .weak()
                                    .italics(),
                            );
                        } else {
                            let max_w = ui.available_width().max(40.0);
                            for block in cached.blocks.iter() {
                                match block {
                                    CachedRtfBlock::Text(job) => {
                                        ui.label(job.clone());
                                    }
                                    CachedRtfBlock::Image { texture, goal_size } => {
                                        let tex_sz = texture.size_vec2();
                                        let mut sz = goal_size
                                            .map(|[w, h]| egui::vec2(w, h))
                                            .unwrap_or(tex_sz);
                                        if sz.x > max_w && sz.x > 0.0 {
                                            let s = max_w / sz.x;
                                            sz *= s;
                                        }
                                        ui.image(egui::load::SizedTexture::new(texture.id(), sz));
                                    }
                                }
                            }
                        }
                    });
            });
    } else {
        let w = ui.available_width();
        *dirty |= theme::multiline_input_sized(
            ui,
            &mut cfg.description,
            "Notes or requirements for this bot...",
            [w, box_h],
        )
        .on_hover_text("Notes about this bot. They are saved in the file.")
        .changed();
    }
}

fn file_name_or_path(path: &std::path::Path) -> String {
    path.file_name()
        .map_or_else(|| path.shown().to_string(), |n| n.to_string_lossy().into_owned())
}

fn is_rtf_text(s: &str) -> bool {
    s.trim_start().starts_with("{\\rtf")
}

#[derive(Clone, Copy)]
struct RtfStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    font_size: f32,
    color: Color32,
    uc_skip: usize,
}

impl RtfStyle {
    fn default_with(color: Color32) -> Self {
        Self {
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            font_size: 13.0,
            color,
            uc_skip: 1,
        }
    }

    fn to_text_format(self) -> TextFormat {
        TextFormat {
            font_id: FontId::proportional(self.font_size),
            color: self.color,
            italics: self.italic,
            underline: if self.underline {
                Stroke::new(crate::theme::Line::HAIRLINE, self.color)
            } else {
                Stroke::NONE
            },
            strikethrough: if self.strike {
                Stroke::new(crate::theme::Line::HAIRLINE, self.color)
            } else {
                Stroke::NONE
            },
            // egui's proportional font doesn't have a separate bold weight, so brighten slightly
            // when bold is set if using default color.
            ..Default::default()
        }
    }
}

enum RtfBlock {
    Text(LayoutJob),
    Image {
        rgba: ColorImage,
        goal_size: Option<[f32; 2]>,
    },
}

enum CachedRtfBlock {
    Text(LayoutJob),
    Image {
        texture: TextureHandle,
        goal_size: Option<[f32; 2]>,
    },
}

#[derive(Clone)]
struct CachedRtfDoc {
    hash: u64,
    blocks: Arc<Vec<CachedRtfBlock>>,
}

fn hash_str(s: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

fn cached_rtf_doc(ctx: &egui::Context, rtf: &str) -> CachedRtfDoc {
    let h = hash_str(rtf);
    let cache_id = egui::Id::new("bots_rtf_doc_cache");
    if let Some(cached) = ctx.data(|d| d.get_temp::<CachedRtfDoc>(cache_id))
        && cached.hash == h
    {
        return cached;
    }

    let parsed = parse_rtf_blocks(rtf, theme::Palette::TEXT_PRIMARY);
    let mut blocks = Vec::with_capacity(parsed.len());
    for (idx, block) in parsed.into_iter().enumerate() {
        match block {
            RtfBlock::Text(job) => {
                if !job.text.trim().is_empty() {
                    blocks.push(CachedRtfBlock::Text(job));
                }
            }
            RtfBlock::Image { rgba, goal_size } => {
                let texture = ctx.load_texture(
                    format!("bots_rtf_img_{h}_{idx}"),
                    rgba,
                    TextureOptions::LINEAR,
                );
                blocks.push(CachedRtfBlock::Image { texture, goal_size });
            }
        }
    }

    let doc = CachedRtfDoc {
        hash: h,
        blocks: Arc::new(blocks),
    };
    ctx.data_mut(|d| d.insert_temp(cache_id, doc.clone()));
    doc
}

struct PictBuilder {
    depth: usize,
    pic_w_goal: Option<i32>,
    pic_h_goal: Option<i32>,
    scale_x: i32,
    scale_y: i32,
    raw_bytes: Vec<u8>,
    hex_buf: Vec<u8>,
}

impl PictBuilder {
    fn new(depth: usize) -> Self {
        Self {
            depth,
            pic_w_goal: None,
            pic_h_goal: None,
            scale_x: 100,
            scale_y: 100,
            raw_bytes: Vec::new(),
            hex_buf: Vec::new(),
        }
    }

    fn flush_hex(&mut self) {
        for pair in self.hex_buf.chunks_exact(2) {
            if let Ok(s) = std::str::from_utf8(pair)
                && let Ok(b) = u8::from_str_radix(s, 16)
            {
                self.raw_bytes.push(b);
            }
        }
        self.hex_buf.clear();
    }

    fn build(mut self) -> Option<RtfBlock> {
        self.flush_hex();
        if self.raw_bytes.is_empty() {
            return None;
        }
        let img = image::load_from_memory(&self.raw_bytes).ok()?;
        let rgba8 = img.to_rgba8();
        let (w, h) = (rgba8.width() as usize, rgba8.height() as usize);
        let rgba = ColorImage::from_rgba_unmultiplied([w, h], rgba8.as_raw());
        let goal_size = match (self.pic_w_goal, self.pic_h_goal) {
            (Some(wg), Some(hg)) if wg > 0 && hg > 0 => {
                let sx = (self.scale_x.max(1) as f32) / 100.0;
                let sy = (self.scale_y.max(1) as f32) / 100.0;
                Some([(wg as f32 / 20.0) * sx, (hg as f32 / 20.0) * sy])
            }
            _ => None,
        };
        Some(RtfBlock::Image { rgba, goal_size })
    }
}

fn parse_rtf_blocks(rtf: &str, default_color: Color32) -> Vec<RtfBlock> {
    let mut blocks: Vec<RtfBlock> = Vec::new();
    let mut job = LayoutJob::default();
    let bytes = rtf.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let mut color_table: Vec<Color32> = vec![default_color];
    let mut style = RtfStyle::default_with(default_color);
    let mut stack: Vec<(RtfStyle, usize)> = Vec::new();
    let mut skip_depth: Option<usize> = None;
    let mut depth: usize = 0;

    // Color table & picture parsing state
    let mut in_colortbl = false;
    let mut colortbl_depth = 0usize;
    let mut cur_rgb: (Option<u8>, Option<u8>, Option<u8>) = (None, None, None);
    let mut pict: Option<PictBuilder> = None;

    let push_text = |job: &mut LayoutJob, text: &str, style: RtfStyle| {
        if text.is_empty() {
            return;
        }
        let mut fmt = style.to_text_format();
        if style.bold && style.color == default_color {
            fmt.color = theme::Palette::TEXT_TITLE;
        }
        job.append(text, 0.0, fmt);
    };

    while i < len {
        let b = bytes[i];
        match b {
            b'{' => {
                depth += 1;
                stack.push((style, depth));
                i += 1;
                // Check for ignorable destination `{\*` (keep `{\*\shppict` so embedded images render)
                if skip_depth.is_none()
                    && pict.is_none()
                    && i + 1 < len
                    && bytes[i] == b'\\'
                    && bytes[i + 1] == b'*'
                {
                    if bytes[i + 2..].starts_with(b"\\shppict") {
                        i += 2;
                    } else {
                        skip_depth = Some(depth);
                        i += 2;
                    }
                }
            }
            b'}' => {
                if let Some(ref p) = pict
                    && depth == p.depth
                {
                    let finished = pict.take().unwrap();
                    if let Some(img_block) = finished.build() {
                        if !job.text.trim().is_empty() {
                            blocks.push(RtfBlock::Text(std::mem::take(&mut job)));
                        } else {
                            job = LayoutJob::default();
                        }
                        blocks.push(img_block);
                    }
                }
                if in_colortbl && depth == colortbl_depth {
                    in_colortbl = false;
                }
                if skip_depth == Some(depth) {
                    skip_depth = None;
                }
                if let Some((prev_style, _)) = stack.pop() {
                    style = prev_style;
                }
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= len {
                    break;
                }
                let next = bytes[i];
                if next == b'\\' || next == b'{' || next == b'}' {
                    if skip_depth.is_none() && !in_colortbl && pict.is_none() {
                        let ch = next as char;
                        let mut buf = [0u8; 4];
                        push_text(&mut job, ch.encode_utf8(&mut buf), style);
                    }
                    i += 1;
                } else if next == b'\'' {
                    // Hex escape \'hh (Windows-1252)
                    i += 1;
                    if i + 2 <= len
                        && let Ok(hex_str) = std::str::from_utf8(&bytes[i..i + 2])
                        && let Ok(code) = u8::from_str_radix(hex_str, 16)
                    {
                        if skip_depth.is_none() && !in_colortbl && pict.is_none() {
                            let ch = decode_win1252(code);
                            let mut buf = [0u8; 4];
                            push_text(&mut job, ch.encode_utf8(&mut buf), style);
                        }
                        i += 2;
                    }
                } else if next == b'~' {
                    if skip_depth.is_none() && !in_colortbl && pict.is_none() {
                        push_text(&mut job, " ", style);
                    }
                    i += 1;
                } else if next == b'\r' || next == b'\n' {
                    if skip_depth.is_none() && !in_colortbl && pict.is_none() {
                        push_text(&mut job, "\n", style);
                    }
                    i += 1;
                } else if next.is_ascii_alphabetic() {
                    let word_start = i;
                    while i < len && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = std::str::from_utf8(&bytes[word_start..i]).unwrap_or("");
                    let mut param: Option<i32> = None;
                    if i < len && (bytes[i] == b'-' || bytes[i].is_ascii_digit()) {
                        let p_start = i;
                        if bytes[i] == b'-' {
                            i += 1;
                        }
                        while i < len && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                        param = std::str::from_utf8(&bytes[p_start..i])
                            .ok()
                            .and_then(|s| s.parse::<i32>().ok());
                    }
                    // Single space delimiter after control word is consumed
                    if i < len && bytes[i] == b' ' {
                        i += 1;
                    }

                    if skip_depth.is_some() {
                        continue;
                    }

                    if let Some(ref mut p) = pict {
                        match word {
                            "picwgoal" => p.pic_w_goal = param,
                            "pichgoal" => p.pic_h_goal = param,
                            "picscalex" => {
                                if let Some(v) = param {
                                    p.scale_x = v;
                                }
                            }
                            "picscaley" => {
                                if let Some(v) = param {
                                    p.scale_y = v;
                                }
                            }
                            "bin" => {
                                if let Some(n) = param
                                    && n > 0
                                {
                                    let n = n as usize;
                                    let end = (i + n).min(len);
                                    p.raw_bytes.extend_from_slice(&bytes[i..end]);
                                    i = end;
                                }
                            }
                            _ => {}
                        }
                        continue;
                    }

                    if in_colortbl {
                        match word {
                            "red" => cur_rgb.0 = param.map(|v| v.clamp(0, 255) as u8),
                            "green" => cur_rgb.1 = param.map(|v| v.clamp(0, 255) as u8),
                            "blue" => cur_rgb.2 = param.map(|v| v.clamp(0, 255) as u8),
                            _ => {}
                        }
                        continue;
                    }

                    match word {
                        "fonttbl" | "stylesheet" | "info" | "object" | "fldinst" | "header"
                        | "footer" | "nonshppict" => {
                            skip_depth = Some(depth);
                        }
                        "pict" => {
                            pict = Some(PictBuilder::new(depth));
                        }
                        "colortbl" => {
                            in_colortbl = true;
                            colortbl_depth = depth;
                            color_table.clear();
                            cur_rgb = (None, None, None);
                        }
                        "par" | "line" => push_text(&mut job, "\n", style),
                        "tab" => push_text(&mut job, "    ", style),
                        "emdash" => push_text(&mut job, "—", style),
                        "endash" => push_text(&mut job, "–", style),
                        "bullet" => push_text(&mut job, "•", style),
                        "lquote" => push_text(&mut job, "‘", style),
                        "rquote" => push_text(&mut job, "’", style),
                        "ldblquote" => push_text(&mut job, "“", style),
                        "rdblquote" => push_text(&mut job, "”", style),
                        "b" => style.bold = param != Some(0),
                        "i" => style.italic = param != Some(0),
                        "ul" => style.underline = param != Some(0),
                        "ulnone" => style.underline = false,
                        "strike" => style.strike = param != Some(0),
                        "fs" => {
                            if let Some(hp) = param {
                                style.font_size = (hp as f32 * 0.5).clamp(10.0, 22.0);
                            }
                        }
                        "cf" => {
                            let idx = param.unwrap_or(0).max(0) as usize;
                            style.color = color_table.get(idx).copied().unwrap_or(default_color);
                        }
                        "plain" => {
                            style = RtfStyle::default_with(default_color);
                        }
                        "uc" => {
                            if let Some(n) = param {
                                style.uc_skip = n.max(0) as usize;
                            }
                        }
                        "u" => {
                            if let Some(code) = param {
                                let cp = if code < 0 {
                                    (code + 65536) as u32
                                } else {
                                    code as u32
                                };
                                if let Some(ch) = char::from_u32(cp) {
                                    let mut buf = [0u8; 4];
                                    push_text(&mut job, ch.encode_utf8(&mut buf), style);
                                }
                                // Skip `uc_skip` fallback ASCII characters
                                let mut skipped = 0;
                                while skipped < style.uc_skip && i < len {
                                    if bytes[i] == b'{' || bytes[i] == b'}' {
                                        break;
                                    }
                                    i += 1;
                                    skipped += 1;
                                }
                            }
                        }
                        _ => {}
                    }
                } else {
                    i += 1;
                }
            }
            b'\r' | b'\n' => {
                i += 1;
            }
            _ => {
                if let Some(ref mut p) = pict {
                    if b.is_ascii_hexdigit() {
                        p.hex_buf.push(b);
                    }
                    i += 1;
                } else if in_colortbl {
                    if b == b';' {
                        let c = match cur_rgb {
                            (Some(r), Some(g), Some(b)) => Color32::from_rgb(r, g, b),
                            _ => default_color,
                        };
                        color_table.push(c);
                        cur_rgb = (None, None, None);
                    }
                    i += 1;
                } else if skip_depth.is_some() {
                    i += 1;
                } else {
                    let start = i;
                    while i < len && !matches!(bytes[i], b'{' | b'}' | b'\\' | b'\r' | b'\n') {
                        i += 1;
                    }
                    let slice = String::from_utf8_lossy(&bytes[start..i]);
                    push_text(&mut job, &slice, style);
                }
            }
        }
    }

    if !job.text.trim().is_empty() {
        blocks.push(RtfBlock::Text(job));
    }
    blocks
}

#[cfg(test)]
fn rtf_to_layout_job(rtf: &str, default_color: Color32) -> LayoutJob {
    parse_rtf_blocks(rtf, default_color)
        .into_iter()
        .find_map(|b| match b {
            RtfBlock::Text(job) => Some(job),
            RtfBlock::Image { .. } => None,
        })
        .unwrap_or_default()
}

fn decode_win1252(code: u8) -> char {
    match code {
        0x80 => '€',
        0x82 => '‚',
        0x83 => 'ƒ',
        0x84 => '„',
        0x85 => '…',
        0x86 => '†',
        0x87 => '‡',
        0x88 => 'ˆ',
        0x89 => '‰',
        0x8A => 'Š',
        0x8B => '‹',
        0x8C => 'Œ',
        0x8E => 'Ž',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x98 => '˜',
        0x99 => '™',
        0x9A => 'š',
        0x9B => '›',
        0x9C => 'œ',
        0x9E => 'ž',
        0x9F => 'Ÿ',
        _ => code as char,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_grimoire_rtf_description() {
        let rtf = r"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0\fnil Microsoft Sans Serif;}}{\colortbl ;\red255\green100\blue50;}{\*\generator Riched20}\pard\cf1\b\fs28 Note:\cf0\b0\par \i Use CAV!\par}";
        let job = rtf_to_layout_job(rtf, Color32::LIGHT_GRAY);
        assert_eq!(job.text, "Note:\nUse CAV!\n");
        assert!(job.sections.len() >= 2);
        assert_eq!(job.sections[0].format.color, Color32::from_rgb(255, 100, 50));
    }

    #[test]
    fn parses_rtf_embedded_pict_image() {
        // 1x1 red PNG in hex
        let png_hex = "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c63f8cfc0000003010100c9fe92ef0000000049454e44ae426082";
        let rtf = format!(
            r"{{\rtf1\ansi Hello\par {{\*\shppict{{\pict\pngblip\picwgoal400\pichgoal400 {png_hex}}}}}\par World}}"
        );
        let blocks = parse_rtf_blocks(&rtf, Color32::LIGHT_GRAY);
        assert_eq!(blocks.len(), 3);
        assert!(matches!(&blocks[0], RtfBlock::Text(j) if j.text.trim() == "Hello"));
        assert!(matches!(
            &blocks[1],
            RtfBlock::Image {
                rgba,
                goal_size: Some([w, h]),
            } if rgba.size == [1, 1] && (*w - 20.0).abs() < 0.01 && (*h - 20.0).abs() < 0.01
        ));
        assert!(matches!(&blocks[2], RtfBlock::Text(j) if j.text.trim() == "World"));
    }

    /// The owner's decision (20261222): no bot file is compiled into the app.
    #[test]
    fn no_bot_file_is_compiled_in() {
        let ui = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(!ui.join("build.rs").exists(), "the build script that embedded bots/ is back");
        let mut dirs = vec![ui.join("src")];
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    let embeds = text.lines().any(|l| l.contains("include_") && l.contains(concat!(".g", "bot")));
                    assert!(!embeds, "{} embeds a bot", path.display());
                }
            }
        }
    }
}
