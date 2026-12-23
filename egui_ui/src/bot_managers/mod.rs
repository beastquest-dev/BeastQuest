//! The step editor, drawn as a page of the Farm window (split per tab under `bot_managers/`):
//! - Left column: persistent full-width list explorer (`explorer.rs`)
//! - Right column: seven tabs of command & config builders:
//!   Combat (`combat` + `skills`), Travel (`map`), Items & Quests (`item` + `quest`),
//!   Flow Control (`misc2`), Utilities (`misc`), Settings (`options`),
//!   Files & Help (`bots` + `info`).

mod bots;
mod combat;
mod explorer;
mod info;
mod item;
mod map;
mod misc;
mod misc2;
mod options;
mod quest;
mod skills;

use grimlite_bot::home_path::HomeDisplay;
use crate::command_editor::CommandEditorWindow;
use crate::theme;
use egui::{Context, ScrollArea, Ui};
use grimlite_bot::Bot;
use grimlite_bot::gbot::{BoostEntry, BotCommand, QuestEntry, SkillEntry, StatementKind};
use grimlite_bot::handlers::SpecialZone;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};


pub type FileDialogFn = Box<dyn Fn() -> Option<PathBuf> + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Commands,
    Skills,
    Quests,
    Drops,
    Items,
}

impl ListKind {
    const ALL: &[Self] = &[
        Self::Commands,
        Self::Skills,
        Self::Quests,
        Self::Drops,
        Self::Items,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Commands => "Commands",
            Self::Skills => "Skills",
            Self::Quests => "Quests",
            Self::Drops => "Drops",
            Self::Items => "Items",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Combat,
    Travel,
    ItemsQuests,
    FlowControl,
    Utilities,
    Settings,
    FilesHelp,
}

impl RightTab {
    const ALL: &[Self] = &[
        Self::Combat,
        Self::Travel,
        Self::ItemsQuests,
        Self::FlowControl,
        Self::Utilities,
        Self::Settings,
        Self::FilesHelp,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Combat => "Combat",
            Self::Travel => "Travel",
            Self::ItemsQuests => "Items & Quests",
            Self::FlowControl => "Flow Control",
            Self::Utilities => "Utilities",
            Self::Settings => "Settings",
            Self::FilesHelp => "Files & Help",
        }
    }

    /// Short tooltip for the tab button.
    fn tooltip(self) -> &'static str {
        match self {
            Self::Combat => "Fight monsters and set your skills.",
            Self::Travel => "Move between maps, cells and players.",
            Self::ItemsQuests => "Drops, shops, banking and quests.",
            Self::FlowControl => "Loops, conditions and counters.",
            Self::Utilities => "Stop, log, wait and other helpers.",
            Self::Settings => "Relogin, boosts and timing rules.",
            Self::FilesHelp => "Load and save bots, plus shortcuts.",
        }
    }

    /// One plain-words line under the tab strip: what the tab is for and when to use it.
    fn helper(self) -> &'static str {
        match self {
            Self::Combat => {
                "Fight monsters and choose your skills. Each button adds a step to the Commands list on the left."
            }
            Self::Travel => {
                "Move to other maps, spots and players. Use it when your bot must go somewhere before it fights."
            }
            Self::ItemsQuests => {
                "Pick up, buy, sell and bank items, and accept or turn in quests. Buttons add steps to the list."
            }
            Self::FlowControl => {
                "Make the bot repeat or skip steps. Use labels, conditions and counters to build loops."
            }
            Self::Utilities => {
                "Stop or restart the bot, write notes to the logs, wait, play sounds and send packets."
            }
            Self::Settings => {
                "Choose how the bot behaves: relogin, boosts and timing. These are saved with the bot file."
            }
            Self::FilesHelp => {
                "Load and save .gbot bot files, try the ready-made bots, and learn the list shortcuts."
            }
        }
    }
}

#[derive(Clone, Default)]
enum ClipboardBuffer {
    #[default]
    Empty,
    Commands(Vec<BotCommand>),
    Skills(Vec<SkillEntry>),
    Quests(Vec<QuestEntry>),
    Drops(Vec<String>),
    Items(Vec<String>),
}

pub struct BotManagerWindow {
    bot: Arc<Bot>,
    /// A file was opened for editing: the Farm window turns to this page once.
    pub(crate) show_steps: bool,
    pick_gbot: Option<FileDialogFn>,
    save_gbot: Option<FileDialogFn>,
    pick_bots_folder: Option<FileDialogFn>,

    // Left list explorer state (multi-select + copy/paste + reactive search)
    list_kind: ListKind,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    last_scrolled_idx: Option<usize>,
    clipboard: ClipboardBuffer,
    right_collapsed: bool,
    cmd_held: bool,
    search_text: String,
    clear_all_lists: bool,
    command_editor: CommandEditorWindow,

    // Right tab state
    tab: RightTab,
    status: String,
    bot_files_search: String,
    active_bot_file: String,
    bots_folder: Option<PathBuf>,
    disk_bot_files: Vec<bots::DiskBotFile>,
    disk_bots_loaded: bool,

    // Combat inputs
    combat_monster: String,
    combat_hunt: bool,
    kf_is_temp: bool,
    kf_hunt: bool,
    kf_monster: String,
    kf_item: String,
    kf_qty: String,

    // Skills tab inputs
    skill_idx: i32,
    safe_is_mp: bool,
    safe_lower: bool,
    safe_threshold: i32,
    skill_cmd_monster: String,
    skill_cmd_idx: i32,
    skill_cmd_wait: bool,
    skill_cmd_force: bool,
    skill_set_name: String,

    // Map inputs
    join_map: String,
    join_cell: String,
    join_pad: String,
    jump_cell: String,
    jump_pad: String,
    walk_x: i32,
    walk_y: i32,
    map_item_id: String,

    // Item inputs
    item_name: String,
    shop_id: String,
    shop_by_id: bool,
    shop_item_name: String,
    shop_item_id: String,
    shop_shop_item_id: String,
    buy_qty: String,

    // Quest inputs
    quest_id: String,
    quest_item_id: String,
    quest_complete_qty: i32,
    auto_quest_id: String,
    auto_quest_item_id: String,

    // Utilities / Travel inputs
    delay_ms: String,
    beep_times: i32,
    misc_level: String,
    misc_fps: i32,
    goto_player_name: String,
    label_name: String,
    packet_text: String,
    packet_to_client: bool,
    log_text: String,

    // Flow Control / Utilities / Travel extras (Statement, Messages, Load Map, Temp Integer, Index, Special Handlers) inputs
    stmt_category: &'static str,
    stmt_kind: StatementKind,
    stmt_v1: String,
    stmt_v2: String,
    client_msg_text: String,
    load_map_swf: String,
    temp_int_name: String,
    temp_int_val: i32,
    index_val: i32,
    special_zone: SpecialZone,
    load_bot_name: String,
    load_bot_path: String,
    load_bot_pass_drops: bool,
    load_bot_pass_skills: bool,

    // Boosts picker cache (populated async off the UI thread)
    boosts_cache: Arc<Mutex<Vec<BoostEntry>>>,
    boost_selected_idx: usize,
}

impl BotManagerWindow {
    pub fn new(
        bot: Arc<Bot>,
        pick_gbot: Option<FileDialogFn>,
        save_gbot: Option<FileDialogFn>,
    ) -> Self {
        Self {
            bot,
            show_steps: false,
            pick_gbot,
            save_gbot,
            pick_bots_folder: None,
            list_kind: ListKind::Commands,
            selected: BTreeSet::new(),
            anchor: None,
            last_scrolled_idx: None,
            clipboard: ClipboardBuffer::Empty,
            right_collapsed: false,
            cmd_held: false,
            search_text: String::new(),
            clear_all_lists: false,
            command_editor: CommandEditorWindow::default(),
            tab: RightTab::Combat,
            status: String::new(),
            bot_files_search: String::new(),
            active_bot_file: String::new(),
            bots_folder: None,
            disk_bot_files: Vec::new(),
            disk_bots_loaded: false,
            combat_monster: "*".into(),
            combat_hunt: false,
            kf_is_temp: false,
            kf_hunt: false,
            kf_monster: "*".into(),
            kf_item: String::new(),
            kf_qty: "1".into(),
            skill_idx: 1,
            safe_is_mp: false,
            safe_lower: true,
            safe_threshold: 60,
            skill_cmd_monster: "*".into(),
            skill_cmd_idx: 1,
            skill_cmd_wait: false,
            skill_cmd_force: false,
            skill_set_name: String::new(),
            join_map: "battleon-99999".into(),
            join_cell: "Enter".into(),
            join_pad: "Spawn".into(),
            jump_cell: "Enter".into(),
            jump_pad: "Spawn".into(),
            walk_x: 480,
            walk_y: 350,
            map_item_id: String::new(),
            item_name: String::new(),
            shop_id: String::new(),
            shop_by_id: false,
            shop_item_name: String::new(),
            shop_item_id: String::new(),
            shop_shop_item_id: String::new(),
            buy_qty: "1".into(),
            quest_id: String::new(),
            quest_item_id: "-1".into(),
            quest_complete_qty: 1,
            auto_quest_id: String::new(),
            auto_quest_item_id: "-1".into(),
            delay_ms: "1000".into(),
            beep_times: 10,
            misc_level: String::new(),
            misc_fps: 24,
            goto_player_name: String::new(),
            label_name: String::new(),
            packet_text: String::new(),
            packet_to_client: false,
            log_text: String::new(),
            stmt_category: "Item",
            stmt_kind: StatementKind::InInventory,
            stmt_v1: String::new(),
            stmt_v2: "1".into(),
            client_msg_text: String::new(),
            load_map_swf: String::new(),
            temp_int_name: String::new(),
            temp_int_val: 0,
            index_val: 0,
            special_zone: SpecialZone::UltraDage,
            load_bot_name: String::new(),
            load_bot_path: String::new(),
            load_bot_pass_drops: true,
            load_bot_pass_skills: false,
            boosts_cache: Arc::new(Mutex::new(Vec::new())),
            boost_selected_idx: 0,
        }
    }

    /// Whether the builder column is hidden, which makes the page narrow.
    pub(crate) fn is_compact(&self) -> bool {
        self.right_collapsed
    }

    /// The header button that hides or shows the builder column. Returns whether it was pressed.
    pub(crate) fn compact_button(ui: &mut Ui, right_collapsed: bool) -> bool {
        let (btn_rect, btn_resp) =
            ui.allocate_exact_size(egui::vec2(20.0, 18.0), egui::Sense::click());
        let hovered = btn_resp.hovered();
        if hovered {
            ui.painter().rect_filled(
                btn_rect,
                egui::CornerRadius::same(crate::theme::Radius::CHIP),
                theme::Palette::BG_BUTTON_HOVER,
            );
        }
        let icon_col = if hovered {
            theme::Palette::TEXT_TITLE
        } else {
            theme::Palette::TEXT_MUTED
        };
        let box_rect =
            egui::Rect::from_center_size(btn_rect.center(), egui::vec2(12.0, 10.0));
        ui.painter().rect_stroke(
            box_rect,
            egui::CornerRadius::same(crate::theme::Radius::MARK),
            egui::Stroke::new(crate::theme::Line::ICON, icon_col),
            egui::StrokeKind::Inside,
        );
        let split_x = box_rect.left() + 5.0;
        ui.painter().line_segment(
            [
                egui::pos2(split_x, box_rect.top()),
                egui::pos2(split_x, box_rect.bottom()),
            ],
            egui::Stroke::new(crate::theme::Line::ICON, icon_col),
        );
        if !right_collapsed {
            let right_fill = egui::Rect::from_min_max(
                egui::pos2(split_x + 1.0, box_rect.top() + 1.5),
                egui::pos2(box_rect.right() - 1.5, box_rect.bottom() - 1.5),
            );
            ui.painter()
                .rect_filled(right_fill, egui::CornerRadius::same(crate::theme::Radius::MARK), icon_col);
        }
        let btn_resp = btn_resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(if right_collapsed {
                "Show right panel"
            } else {
                "Collapse right panel (compact)"
            });
        btn_resp.clicked()
    }

    pub(crate) fn toggle_compact(&mut self) {
        self.right_collapsed = !self.right_collapsed;
    }

    /// The whole editor: the lists on the left, the builders on the right.
    pub(crate) fn page(&mut self, ui: &mut Ui) {
        let right_collapsed = self.right_collapsed;
        crate::theme::comfortable(ui);
        let mut cfg = self.bot.runner.config();
        let mut dirty = false;
        self.cmd_held = ui.input(|i| i.modifiers.command);

        // Keyboard shortcuts for the list (Cmd/Ctrl+Up/Down, Cmd/Ctrl+C/V, Delete)
        dirty |= self.handle_list_shortcuts(ui, &mut cfg);

        if right_collapsed {
            crate::theme::comfortable_list(ui);
            dirty |= self.show_left_explorer(ui, &mut cfg);
        } else {
            // Left column: List Explorer (Commands / Skills / Quests / Drops)
            egui::Panel::left("bot_mgr_left_list")
                .default_size(255.0)
                .min_size(220.0)
                .max_size(350.0)
                .show(ui, |ui| {
                    crate::theme::comfortable_list(ui);
                    dirty |= self.show_left_explorer(ui, &mut cfg);
                });

            // Right column: Tab bar + active tab content
            egui::CentralPanel::default().show(ui, |ui| {
                crate::theme::comfortable(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = crate::theme::Space::XXS;
                    for &t in RightTab::ALL {
                        ui.selectable_value(&mut self.tab, t, t.label())
                            .on_hover_text(t.tooltip());
                    }
                });
                ui.separator();
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(self.tab.helper())
                            .small()
                            .color(theme::Palette::TEXT_MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(crate::theme::Space::XXS);

                ScrollArea::vertical()
                    .id_salt("bot_mgr_right_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let inner_w = (ui.available_width() - 2.0).floor().max(60.0);
                        ui.set_max_width(inner_w);
                        match self.tab {
                            RightTab::Combat => dirty |= self.show_combat_tab(ui, &mut cfg),
                            RightTab::Travel => dirty |= self.show_travel_tab(ui, &mut cfg),
                            RightTab::ItemsQuests => {
                                dirty |= self.show_items_quests_tab(ui, &mut cfg);
                            }
                            RightTab::FlowControl => dirty |= self.show_flow_tab(ui, &mut cfg),
                            RightTab::Utilities => {
                                dirty |= self.show_utilities_tab(ui, &mut cfg);
                            }
                            RightTab::Settings => {
                                dirty |= self.show_settings_tab(ui, &mut cfg);
                            }
                            RightTab::FilesHelp => {
                                self.show_files_help_tab(ui, &mut cfg, &mut dirty);
                            }
                        }
                    });
            });
        }

        if dirty {
            self.bot.runner.update_config(cfg);
        }
    }

    /// The step editor in a window of its own, for builds with no Farm window (headless).
    pub fn show(&mut self, ctx: &Context, open: &mut bool) {
        let max_w = self.is_compact().then_some(360.0);
        let size = if self.is_compact() { [275.0, 385.0] } else { [790.0, 385.0] };
        let collapsed = self.right_collapsed;
        let mut toggle = false;
        crate::show_detached_window_sized_ex(
            ctx,
            "grimlite_step_editor",
            "Bot Editor",
            size,
            Some([240.0, 260.0]),
            max_w,
            open,
            |ui| toggle = Self::compact_button(ui, collapsed),
            |ui| self.page(ui),
        );
        if toggle {
            self.toggle_compact();
        }
        self.step_window(ctx, *open);
    }

    /// The window for one step (opened by double-clicking a list item), while the editor shows.
    pub(crate) fn step_window(&mut self, ctx: &Context, showing: bool) {
        if !showing {
            self.command_editor.close();
            return;
        }
        let mut cfg = self.bot.runner.config();
        if self.command_editor.show(ctx, &mut cfg) {
            self.bot.runner.update_config(cfg);
        }
    }

    pub fn set_bots_folder_dialog(&mut self, pick_folder: Option<FileDialogFn>) {
        self.pick_bots_folder = pick_folder;
    }

    pub fn set_bots_folder(&mut self, folder: PathBuf) {
        bots::set_bots_folder_on_window(self, folder);
    }

    pub fn apply_picked_bots_folder(&mut self, src_folder: &std::path::Path) {
        bots::apply_picked_bots_folder_on_window(self, src_folder);
    }

    pub fn load_gbot_from_path(&mut self, path: &std::path::Path) {
        self.show_steps = true;
        match self.bot.load_gbot_file(path) {
            Ok(()) => {
                self.selected.clear();
                self.anchor = None;
                self.active_bot_file.clear();
                let name = path
                    .file_name()
                    .map_or_else(|| path.shown().to_string(), |n| n.to_string_lossy().into_owned());
                self.status = format!("Loaded: {name}");
            }
            Err(e) => self.status = format!("Load error: {e}"),
        }
    }

    /// Loads `.gbot` text that the library already read and checked, so the runner gets
    /// exactly the bytes that were previewed. `path` is where it came from, so steps that start
    /// another script look in the same folder.
    pub fn load_checked_gbot(&mut self, path: &std::path::Path, raw: &str) -> Result<(), String> {
        self.load_checked_gbot_with(path, raw, |_| {})
    }

    /// [`Self::load_checked_gbot`] with user-configured settings applied in memory; approval
    /// stays bound to `raw`.
    pub fn load_checked_gbot_with(
        &mut self,
        path: &std::path::Path,
        raw: &str,
        adjust: impl FnOnce(&mut grimlite_bot::gbot::BotConfig),
    ) -> Result<(), String> {
        let name = path
            .file_name()
            .map_or_else(|| path.shown().to_string(), |n| n.to_string_lossy().into_owned());
        self.bot.load_gbot_adjusted(&name, raw, adjust)?;
        self.bot.runner.set_loaded_path(Some(path));
        self.selected.clear();
        self.anchor = None;
        self.active_bot_file.clear();
        self.status = format!("Loaded: {name}");
        Ok(())
    }

    /// Loads a quest chain whose exact text was checked and approved in the Farm window.
    pub fn load_checked_chain(&mut self, raw: &str) -> Result<String, String> {
        self.load_checked_chain_with(raw, |_| {})
    }

    /// [`Self::load_checked_chain`] with user-configured settings applied before compiling;
    /// approval stays bound to `raw`.
    pub fn load_checked_chain_with(
        &mut self,
        raw: &str,
        adjust: impl FnOnce(&mut grimlite_bot::script_library::chain::QuestChain),
    ) -> Result<String, String> {
        let mut chain = grimlite_bot::script_library::chain::QuestChain::parse(raw)?;
        adjust(&mut chain);
        let compiled = chain.compile()?;
        self.bot.load_quest_chain(&chain.name, compiled)?;
        self.selected.clear();
        self.anchor = None;
        self.active_bot_file.clear();
        self.status = format!("Loaded quest chain: {}", chain.name);
        Ok(chain.name)
    }

    pub fn notify_gbot_saved(&mut self, name: &str) {
        self.status = format!("Saved: {name}");
    }

    pub(super) fn refresh_inventory_boosts(&self) {
        let bot = self.bot.clone();
        let cache = self.boosts_cache.clone();
        let _ = std::thread::Builder::new()
            .name("bot-boosts-inv".into())
            .spawn(move || {
                let list = bot
                    .flash()
                    .map(|f| grimlite_bot::commands::item::list_inventory_boosts(&f))
                    .unwrap_or_default();
                if let Ok(mut guard) = cache.lock() {
                    *guard = list;
                }
            });
    }
}

/// Narrowest a card column may get before the two columns stack (cards stay readable instead of
/// wrapping one letter per line).
const COLUMN_MIN: f32 = 230.0;

/// Two card columns side by side, or one above the other when the window is too narrow for
/// both (a docked Farm window in a small app window).
pub(super) fn two_columns(ui: &mut Ui, add_contents: impl FnOnce(&mut [Ui])) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = crate::theme::Space::MD;
        if ui.available_width() >= 2.0 * COLUMN_MIN + crate::theme::Space::MD {
            ui.columns(2, |cols| {
                for col in cols.iter_mut() {
                    col.spacing_mut().item_spacing.x = crate::theme::Space::SM;
                }
                add_contents(cols);
            });
            return;
        }
        // Stacked: the second column starts below the first. Its height is only known once the
        // first is drawn, so it comes from the last pass and a changed height redraws the pass.
        let height_id = ui.id().with("two_columns_stacked_h");
        let first_h: f32 = ui.data(|d| d.get_temp(height_id)).unwrap_or(0.0);
        let top = ui.cursor().min;
        let width = ui.available_width();
        let tall = 1.0e5;
        let child = |ui: &mut Ui, y: f32| {
            let mut c = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(egui::pos2(top.x, y), egui::vec2(width, tall)))
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            c.spacing_mut().item_spacing.x = crate::theme::Space::SM;
            c
        };
        let mut cols = [
            child(ui, top.y),
            child(ui, top.y + first_h + crate::theme::Space::MD),
        ];
        add_contents(&mut cols);
        let drawn_h = cols[0].min_rect().height();
        if (drawn_h - first_h).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(height_id, drawn_h));
            ui.ctx().request_discard("stacked step editor columns changed height");
        }
        ui.allocate_rect(cols[0].min_rect().union(cols[1].min_rect()), egui::Sense::hover());
    });
}

pub(super) fn group_box(ui: &mut Ui, title: &str, add_contents: impl FnOnce(&mut Ui)) {
    theme::card(ui, title, add_contents);
}

pub(super) fn non_empty_or(s: &str, fallback: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        fallback.to_string()
    } else {
        t.to_string()
    }
}
