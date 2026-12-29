//! BeastQuest Tools modules: Accounts, Fast Travel, Loaders, Hotkeys, Cosmetics, Packets and Scripts.

pub mod accounts;
pub mod ai_control;
pub mod aio;
pub mod cosmetics;
pub mod discord;
pub mod floating_keys;
pub mod gear_picker;
pub mod hotkeys;
pub mod loaders;
pub mod logs;
pub mod low_memory;
pub mod packets;
pub mod plugins;
pub mod performance;
pub mod privacy;
pub mod chain_editor;
pub mod drop_filter;
pub mod library_updates;
pub mod progress_view;
pub mod report;
pub mod scripts;
pub mod sense;
pub mod templates;
pub mod smart_combat;
pub(crate) mod tips;
pub mod travels;

use crate::bot_managers::FileDialogFn;
use crate::maid::MaidWindow;
use crate::tools::accounts::AccountsWindow;
use crate::tools::ai_control::AiControlWindow;
use crate::tools::cosmetics::CosmeticsWindow;
use crate::tools::discord::DiscordWindow;
use crate::tools::floating_keys::FloatingKeysWindow;
use crate::tools::hotkeys::{HotkeyEffects, HotkeysWindow};
use crate::tools::loaders::LoadersWindow;
use crate::tools::logs::LogsWindow;
use crate::tools::packets::PacketsWindows;
use crate::tools::plugins::PluginsWindow;
use crate::tools::performance::PerformanceWindow;
use crate::tools::privacy::PrivacyWindow;
use crate::tools::report::ReportWindow;
use crate::tools::scripts::ScriptsWindow;
use crate::tools::sense::SenseWindow;
use crate::tools::smart_combat::SmartCombatWindow;
use crate::tools::travels::TravelsWindow;
use egui::{Context, Key, Ui};
use grimlite_bot::Bot;
use std::sync::Arc;

pub struct ToolsWindows {
    pub accounts: AccountsWindow,
    pub maid: MaidWindow,
    pub travels: TravelsWindow,
    pub(crate) tips: tips::TipsWindow,
    pub loaders: LoadersWindow,
    pub logs: LogsWindow,
    pub hotkeys: HotkeysWindow,
    pub floating_keys: FloatingKeysWindow,
    pub cosmetics: CosmeticsWindow,
    pub aio: aio::AioWindow,
    pub gear_picker: gear_picker::GearPicker,
    pub smart_combat: SmartCombatWindow,
    pub plugins: PluginsWindow,
    pub packets: PacketsWindows,
    pub privacy: PrivacyWindow,
    pub performance: PerformanceWindow,
    pub ai_control: AiControlWindow,
    pub report: ReportWindow,
    pub discord: DiscordWindow,
    pub scripts: ScriptsWindow,
    pub sense: SenseWindow,
}

impl ToolsWindows {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            accounts: AccountsWindow::new(bot.clone()),
            maid: MaidWindow::new(bot.clone(), None, None),
            travels: TravelsWindow::new(bot.clone()),
            tips: tips::TipsWindow::new(bot.clone()),
            loaders: LoadersWindow::new(bot.clone()),
            logs: LogsWindow::new(bot.clone()),
            hotkeys: HotkeysWindow::new(bot.clone()),
            floating_keys: FloatingKeysWindow::new(),
            cosmetics: CosmeticsWindow::new(bot.clone()),
            aio: aio::AioWindow::new(bot.clone()),
            gear_picker: gear_picker::GearPicker::new(bot.clone()),
            smart_combat: SmartCombatWindow::new(bot.clone()),
            plugins: PluginsWindow::new(bot.clone()),
            packets: PacketsWindows::new(bot.clone()),
            privacy: PrivacyWindow::new(),
            performance: PerformanceWindow::with_options(bot.options.clone()),
            ai_control: AiControlWindow::default(),
            report: ReportWindow::new(bot.clone()),
            discord: DiscordWindow::new(bot.clone()),
            sense: SenseWindow::new(bot.clone()),
            scripts: ScriptsWindow::new(bot),
        }
    }

    pub fn set_maid_dialogs(
        &mut self,
        pick_json: Option<FileDialogFn>,
        save_json: Option<FileDialogFn>,
    ) {
        // Beast Sense saves through the same save dialog.
        let save_json = save_json.map(Arc::new);
        self.sense.set_save_dialog(save_json.clone().map(|d| Arc::new(move || d()) as _));
        self.maid.set_dialogs(pick_json, save_json.map(|d| Box::new(move || d()) as FileDialogFn));
    }

    pub fn set_plugin_dialog(&mut self, pick_plugin: Option<FileDialogFn>) {
        self.plugins.set_plugin_dialog(pick_plugin);
    }

    /// Whether any tool window is currently open.
    pub fn has_open_window(&self) -> bool {
        self.accounts.open
            || self.maid.open
            || self.travels.open
            || self.tips.open
            || self.loaders.open
            || self.logs.open
            || self.hotkeys.open
            || self.floating_keys.open
            || self.cosmetics.open
            || self.aio.open
            || self.gear_picker.open
            || self.sense.open
            || self.smart_combat.open
            || self.privacy.open
            || self.performance.open
            || self.report.is_open()
            || self.discord.is_open()
            || self.scripts.has_open_window()
            || self.plugins.has_open_window()
            || self.packets.show_logger
            || self.packets.show_spammer
            || self.packets.show_tamperer
    }

    /// Renders the `Tools` dropdown menu items in the top navigation bar.
    pub fn menu_items(&mut self, ui: &mut Ui) {
        if ui
            .selectable_label(self.travels.open, "Fast Travel")
            .on_hover_text("Jump straight to a map, or unlock story maps")
            .clicked()
        {
            self.travels.open = !self.travels.open;
            ui.close();
        }
        if ui
            .selectable_label(self.loaders.open, "Shop & Quest Loader")
            .on_hover_text("Open any shop or quest by its ID, and list IDs from the game")
            .clicked()
        {
            self.loaders.open = !self.loaders.open;
            ui.close();
        }
        if ui
            .selectable_label(self.hotkeys.open, "Hotkeys")
            .on_hover_text("Set keyboard shortcuts for game and BeastQuest actions")
            .clicked() {
            self.hotkeys.open = !self.hotkeys.open;
            ui.close();
        }
        #[cfg(target_os = "android")]
        if ui
            .selectable_label(self.floating_keys.open, "Floating Keys")
            .clicked()
        {
            self.floating_keys.open = !self.floating_keys.open;
            ui.close();
        }
        if ui
            .selectable_label(self.scripts.drop_filter.open, "Drop filter")
            .on_hover_text("Choose which drops to take and which to turn down, for every tab")
            .clicked()
        {
            self.scripts.drop_filter.open = !self.scripts.drop_filter.open;
            ui.close();
        }
        if ui
            .selectable_label(self.gear_picker.open, "Gear Picker")
            .on_hover_text("Compare boosts on gear you own")
            .clicked()
        {
            self.gear_picker.open = !self.gear_picker.open;
            ui.close();
        }
        if ui
            .selectable_label(self.cosmetics.open, "Cosmetics")
            .on_hover_text("Change how your character looks on your screen only")
            .clicked()
        {
            self.cosmetics.open = !self.cosmetics.open;
            ui.close();
        }
        if ui
            .selectable_label(self.smart_combat.open, "Smart Combat")
            .on_hover_text("Set which skills each class uses, and when")
            .clicked()
        {
            self.smart_combat.open = !self.smart_combat.open;
            ui.close();
        }
        if ui
            .selectable_label(self.logs.open, "Logs")
            .on_hover_text("See what the app, your script and chat are doing")
            .clicked() {
            self.logs.toggle();
            ui.close();
        }
    }

    /// Renders the `Packets` dropdown menu items in the top navigation bar.
    pub fn packets_menu_items(&mut self, ui: &mut Ui) {
        self.packets.menu_items(ui);
    }

    /// Renders the `Plugins` dropdown menu items in the top navigation bar.
    pub fn plugins_menu_items(&mut self, ui: &mut Ui) {
        self.plugins.menu_items(ui);
    }

    /// Polls active hotkeys and renders all open tool windows.
    pub fn show(&mut self, ctx: &Context) -> HotkeyEffects {
        #[cfg(target_os = "android")]
        self.floating_keys.show_overlay(ctx);

        let child_keys: Vec<Key> = ctx.data_mut(|d| {
            let buf = d.get_temp_mut_or_default::<Vec<Key>>(egui::Id::new(
                "grimlite_child_pressed_keys",
            ));
            std::mem::take(buf)
        });

        let effects = self.hotkeys.poll_with_keys(ctx, &child_keys);
        self.maid.poll_quick_hotkeys(ctx, &child_keys);

        if effects.toggle_maid {
            self.maid.open = !self.maid.open;
        }
        if effects.toggle_travels {
            self.travels.open = !self.travels.open;
        }
        if effects.toggle_loaders {
            self.loaders.open = !self.loaders.open;
        }
        if effects.toggle_cosmetics {
            self.cosmetics.open = !self.cosmetics.open;
        }
        if effects.toggle_sniffer {
            self.packets.show_logger = !self.packets.show_logger;
        }
        if effects.toggle_spammer {
            self.packets.show_spammer = !self.packets.show_spammer;
        }

        self.accounts.show(ctx);
        self.maid.show(ctx);
        self.travels.show(ctx);
        self.tips.show(ctx);
        self.loaders.show(ctx);
        self.logs.show(ctx);
        self.hotkeys.show(ctx);
        #[cfg(target_os = "android")]
        self.floating_keys.show(ctx);
        self.cosmetics.show(ctx);
        self.aio.show(ctx);
        self.gear_picker.show(ctx);
        self.sense.show(ctx);
        self.smart_combat.show(ctx);
        self.plugins.show(ctx);
        if let Some((title, source)) = self.plugins.take_approval_request() {
            self.scripts.review_plugin(title, source);
        }
        self.packets.show(ctx);
        self.privacy.show(ctx);
        self.performance.show(ctx);
        self.ai_control.show(ctx);
        self.discord.show(ctx);
        self.report.show(
            ctx,
            || self.performance.bridge().map(|b| b.view()),
            || self.ai_control.bridge().map(|b| b.view().enabled),
        );
        // A running script's message box waits, unshown, while a password is on screen.
        self.scripts.hold_prompts = self.accounts.is_showing_secret();
        self.scripts.background(ctx);
        if let Some((sha256, load)) = self.scripts.take_plugin_answer() {
            self.plugins.approval_answered(&sha256, load);
        }
        effects
    }
}
