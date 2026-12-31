pub(crate) mod context_menu;
mod controller;
pub mod dialogs;
mod locale;
mod menu_bar;
mod movie;
mod client_menu;
mod picker;
mod prompt;
mod theme;
mod widgets;

pub use controller::GuiController;
pub use dialogs::DialogDescriptor;
pub use locale::LocalizableText;
pub use locale::available_languages;
pub use locale::optional_text;
pub use locale::text;
pub use locale::text_with_args;
pub use movie::{MovieView, MovieViewSoftwareTarget};
pub use picker::FilePicker;
use ruffle_frontend_utils::content::ContentDescriptor;
pub use theme::ThemePreference;

use crate::custom_event::RuffleEvent;
use crate::gui::context_menu::ContextMenu;
use crate::gui::prompt::{Action, Prompt};
use crate::player::LaunchOptions;
use crate::preferences::GlobalPreferences;
use dialogs::Dialogs;
use egui::*;
use menu_bar::MenuBar;
use rfd::AsyncFileDialog;
use ruffle_core::debug_ui::Message as DebugMessage;
use ruffle_core::{Player, PlayerEvent};
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::{fs, mem};
use winit::event_loop::EventLoopProxy;

/// The app's one alert sender. Held here so the exit can wait for it.
static ALERTS: std::sync::OnceLock<Arc<grimlite_bot::alerts::Home>> = std::sync::OnceLock::new();

fn alerts() -> &'static Arc<grimlite_bot::alerts::Home> {
    ALERTS.get_or_init(grimlite_bot::alerts::Home::open)
}

/// At exit: a last alert may still be on its way. Waits at most `max`, and not at all when
/// there is nothing to send.
pub fn finish_alerts(max: std::time::Duration) {
    if let Some(home) = ALERTS.get() {
        home.close(max);
    }
}

fn build_grimlite_ui(
    bot: Arc<grimlite_bot::Bot>,
    perf_bridge: &Arc<grimlite_egui::perf::PerfBridge>,
    control_bridge: Option<&Arc<grimlite_egui::ai_control::ControlBridge>>,
) -> grimlite_egui::GrimliteUi {
    let ui = grimlite_egui::GrimliteUi::new(
        bot,
        Some(Box::new(|| {
            rfd::FileDialog::new()
                .add_filter("Grimoire Bot", &["gbot", "json"])
                .pick_file()
        })),
        Some(Box::new(|| {
            rfd::FileDialog::new()
                .add_filter("Grimoire Bot", &["gbot"])
                .set_file_name("bot.gbot")
                .save_file()
        })),
    )
    .with_maid_dialogs(
        Some(Box::new(|| {
            rfd::FileDialog::new()
                .add_filter("Maid Config", &["json"])
                .pick_file()
        })),
        Some(Box::new(|| {
            rfd::FileDialog::new()
                .add_filter("Maid Config", &["json"])
                .set_file_name("maid.json")
                .save_file()
        })),
    )
    .with_image_dialog(Some(Box::new(|| {
        rfd::FileDialog::new()
            .add_filter("Image", &["png", "jpg", "jpeg", "webp"])
            .pick_file()
    })))
    .with_plugin_dialog(Some(Box::new(|| {
        rfd::FileDialog::new()
            .add_filter("Lua Plugin", &["lua"])
            .pick_file()
    })))
    .with_bots_folder_dialog(Some(Box::new(|| rfd::FileDialog::new().pick_folder())))
    .with_perf_bridge(perf_bridge.clone());
    match control_bridge {
        Some(bridge) => ui.with_control_bridge(bridge.clone()),
        None => ui,
    }
}

/// The main controller for the Ruffle GUI.
pub struct RuffleGui {
    event_loop: EventLoopProxy<RuffleEvent>,
    context_menu: Option<ContextMenu>,
    /// AQW build: Mugetsu's questions in the game window (see `prompt`), the first one shown.
    prompts: Vec<Prompt>,
    dialogs: Dialogs,
    menu_bar: MenuBar,

    was_suspended_before_debug: bool,
    preferences: GlobalPreferences,
    tab_uis: HashMap<u64, grimlite_egui::GrimliteUi>,
    tab_bots: Vec<(u64, Arc<grimlite_bot::Bot>)>,
    active_tab_id: u64,
    /// Options > Performance in every tab, and what it asks the app to do.
    perf_bridge: Arc<grimlite_egui::perf::PerfBridge>,
    /// Every open tab, for the control server (kept current here, where tabs come and go).
    control_registry: Arc<grimlite_bot::control::registry::TabRegistry>,
    /// Options > AI Control in every tab (desktop Unix only; hidden without it).
    control_bridge: Option<Arc<grimlite_egui::ai_control::ControlBridge>>,
    /// What the last UI pass showed that refuses a picture of the whole window (see
    /// `grimlite_egui::screen_secrets`): a password, a route detail, a code or a token.
    shown_secret: Option<ScreenSecret>,
    /// The saved drop filter generation every tab has; a save anywhere bumps it.
    drop_filter_generation: Option<u64>,
    /// Where the last UI pass left room for the game, in points (`None` until a tab shows).
    game_rect: Option<egui::Rect>,
    /// Low-memory mode per tab, saved per account (made with the first tab, which knows where
    /// settings are kept).
    low_memory: Option<grimlite_egui::tools::low_memory::LowMemoryTabs>,
}

impl RuffleGui {
    fn new(
        window: Weak<winit::window::Window>,
        event_loop: EventLoopProxy<RuffleEvent>,
        default_content: Option<ContentDescriptor>,
        default_launch_options: LaunchOptions,
        preferences: GlobalPreferences,
    ) -> Self {
        let control_registry = Arc::new(grimlite_bot::control::registry::TabRegistry::default());
        // Save All Logs lists these tabs on every system (the helper launcher is Unix only).
        grimlite_bot::control::log_export::register_tabs(&control_registry);
        Self {
            was_suspended_before_debug: false,

            context_menu: None,
            prompts: Vec::new(),
            dialogs: Dialogs::new(
                preferences.clone(),
                default_launch_options.clone(),
                default_content,
                window,
                event_loop.clone(),
            ),
            menu_bar: MenuBar::new(
                event_loop.clone(),
                default_launch_options,
                preferences.clone(),
            ),

            event_loop,
            preferences,
            tab_uis: HashMap::new(),
            tab_bots: Vec::new(),
            low_memory: None,
            active_tab_id: 0,
            perf_bridge: Arc::new(grimlite_egui::perf::PerfBridge::new(
                grimlite_egui::perf::PerfView {
                    memory_limit_mb: crate::mugetsu::memory_limit_mb(),
                    render: crate::mugetsu::render_scale_choice(crate::mugetsu::performance()),
                    settings: crate::mugetsu::perf_settings(),
                    retina: false,
                    last_freed: None,
                    hardware: Default::default(),
                    ..Default::default()
                },
            )),
            control_registry,
            control_bridge: cfg!(unix).then(|| {
                Arc::new(grimlite_egui::ai_control::ControlBridge::new(
                    grimlite_egui::ai_control::ControlView::default(),
                ))
            }),
            shown_secret: None,
            drop_filter_generation: None,
            game_rect: None,
        }
    }

    /// Hands the owner's saved drop filter to every tab after it was saved (Drop filter window
    /// or a control client), and once at launch.
    fn sync_drop_filter(&mut self) {
        let generation = grimlite_bot::drop_filter::saved_generation();
        if self.drop_filter_generation == Some(generation) {
            return;
        }
        self.drop_filter_generation = Some(generation);
        let path = grimlite_bot::drop_filter::saved_path();
        match grimlite_bot::drop_filter::load_saved(&path) {
            Ok(filter) => {
                for (_, bot) in &self.tab_bots {
                    if let Err(e) = bot.set_drop_filter(filter.as_ref()) {
                        bot.logs.push_debug(format!("[Drops] Saved drop filter not used: {e}"));
                    }
                }
            }
            Err(e) => {
                for (_, bot) in &self.tab_bots {
                    bot.logs.push_debug(format!("[Drops] Saved drop filter not used: {e}"));
                }
            }
        }
    }

    /// A reload request normally reaches the performance bridge in PrivacyWindow::show_gate.
    /// Pick it up even on idle frames and run the pass that drains the bridge.
    fn privacy_needs_pass(&self) -> bool {
        use grimlite_bot::privacy::Phase;
        let Some(gate) = grimlite_bot::privacy::gate_if_started() else {
            return false;
        };
        if self.tab_uis.contains_key(&self.active_tab_id) && gate.take_reload_request() {
            self.perf_bridge.request(grimlite_egui::perf::PerfAction::RestartGame);
            return true;
        }
        matches!(gate.phase(), Phase::Blocked | Phase::Checking)
    }

    pub fn register_tab(&mut self, tab_id: u64, bot: Arc<grimlite_bot::Bot>) {
        self.tab_uis
            .insert(tab_id, build_grimlite_ui(
                bot.clone(),
                &self.perf_bridge,
                self.control_bridge.as_ref(),
            ),
        );
        self.control_registry.register(tab_id, &bot);
        alerts().attach(tab_id, &bot);
        if self.low_memory.is_none() {
            let path = grimlite_egui::tools::low_memory::LowMemoryStore::path_for(&bot.scripts_state_path());
            self.low_memory = Some(grimlite_egui::tools::low_memory::LowMemoryTabs::new(path));
        }
        if !self.tab_bots.iter().any(|(id, _)| *id == tab_id) {
            self.tab_bots.push((tab_id, bot));
        }
        // A new tab gets the saved drop filter too.
        self.drop_filter_generation = None;
        self.active_tab_id = tab_id;
        self.control_registry.set_active(tab_id);
        self.context_menu = None;
    }

    /// Every open tab's bot.
    pub fn tab_bots(&self) -> impl Iterator<Item = &Arc<grimlite_bot::Bot>> {
        self.tab_bots.iter().map(|(_, bot)| bot)
    }

    /// Every open tab, for the control server.
    pub fn control_registry(&self) -> &Arc<grimlite_bot::control::registry::TabRegistry> {
        &self.control_registry
    }

    /// Options > AI Control.s link to the app, where the platform has a control server.
    pub fn control_bridge(&self) -> Option<&Arc<grimlite_egui::ai_control::ControlBridge>> {
        self.control_bridge.as_ref()
    }

    /// What the last UI pass showed that refuses a picture of the whole window, if anything.
    pub fn secret_on_screen(&self) -> Option<ScreenSecret> {
        self.shown_secret
    }

    /// Where the last UI pass left room for the game, in points.
    pub fn game_rect(&self) -> Option<egui::Rect> {
        self.game_rect
    }

    /// Options > Performance's link to the app (see `grimlite_egui::perf::PerfBridge`).
    pub fn perf_bridge(&self) -> &Arc<grimlite_egui::perf::PerfBridge> {
        &self.perf_bridge
    }

    pub fn active_bot(&self) -> Option<Arc<grimlite_bot::Bot>> {
        self.tab_bots
            .iter()
            .find(|(id, _)| *id == self.active_tab_id)
            .map(|(_, bot)| bot.clone())
    }

    /// Arms the tab owning `bot` to start `account_hash`'s last script once login and map load finish.
    pub fn arm_last_script(
        &mut self,
        bot: &Arc<grimlite_bot::Bot>,
        account_hash: String,
        since: std::time::Instant,
    ) {
        if let Some((tab_id, _)) = self.tab_bots.iter().find(|(_, b)| Arc::ptr_eq(b, bot))
            && let Some(tab_ui) = self.tab_uis.get_mut(tab_id)
        {
            tab_ui.arm_last_script(account_hash, since);
        }
    }

    pub fn set_active_tab(&mut self, tab_id: u64) {
        self.active_tab_id = tab_id;
        self.control_registry.set_active(tab_id);
        self.context_menu = None;
    }

    pub fn remove_tab(&mut self, tab_id: u64) {
        self.tab_uis.remove(&tab_id);
        self.tab_bots.retain(|(id, _)| *id != tab_id);
        if let Some(low_memory) = &mut self.low_memory {
            low_memory.remove(tab_id);
        }
        alerts().detach(tab_id);
        self.control_registry.remove(tab_id);
    }

    pub fn clear_tabs(&mut self) {
        self.tab_uis.clear();
        for (tab_id, _) in self.tab_bots.drain(..) {
            alerts().detach(tab_id);
        }
        self.active_tab_id = 0;
        self.control_registry.clear();
        // The tabs are gone and their ids are never used again: their low-memory state and
        // changes not taken yet go too (the saved choice per account stays).
        if let Some(low_memory) = &mut self.low_memory {
            low_memory.clear();
        }
    }

    /// Renders all of the main Ruffle UI, including the main menu and context menus.
    fn update(
        &mut self,
        egui_ctx: &egui::Context,
        egui_ui: &mut egui::Ui,
        show_menu: bool,
        mut player: Option<&mut Player>,
        menu_height_offset: f64,
    ) {
        // Read before anything is drawn too: a window closed in this pass is still in its picture.
        let before = self.tab_uis.get(&self.active_tab_id).map(TabShows::of).unwrap_or_default();
        grimlite_egui::tools::discord::share(egui_ctx, alerts());
        // Once per launch, through the proxy only; shows a badge in Scripts.
        grimlite_egui::tools::library_updates::start_launch_check(egui_ctx);
        let locale = self.preferences.language();

        self.menu_bar
            .consume_shortcuts(egui_ctx, &mut self.dialogs, player.as_deref_mut());
        if show_menu {
            self.menu_bar
                .show(&locale, egui_ui, &mut self.dialogs, player.as_deref_mut());
        }

        self.dialogs.show(&locale, egui_ctx, player.as_deref_mut());

        // Account tabs: drawn in the shell's top bar.
        let low_memory = &mut self.low_memory;
        let descriptors: Vec<grimlite_egui::TabDescriptor> = self
            .tab_bots
            .iter()
            .enumerate()
            .map(|(idx, (id, bot))| {
                let snap = bot.player_snapshot();
                let label = tab_label(idx, &snap);
                let bot_running = bot.runner.is_running()
                    || bot.auto_attack.is_running()
                    || bot.maid.is_running();
                grimlite_egui::TabDescriptor {
                    id: *id,
                    label,
                    logged_in: snap.logged_in,
                    account_known: snap.logged_in && !snap.username.trim().is_empty(),
                    bot_running,
                    low_resource: bot.options.is_low_resource_mode(),
                    low_memory: low_memory.as_mut().is_some_and(|tabs| {
                        let account = (snap.logged_in && !snap.username.trim().is_empty()).then_some(snap.username.as_str());
                        tabs.seen(*id, account);
                        tabs.is_on(*id)
                    }),
                }
            })
            .collect();
        let busy = grimlite_egui::perf::RestartBusy {
            logged_in_tabs: descriptors.iter().filter(|tab| tab.logged_in).count(),
            running_bots: descriptors.iter().filter(|tab| tab.bot_running).count(),
        };
        self.perf_bridge.update_view(|view| view.busy = busy);
        if let Some(active_ui) = self.tab_uis.get_mut(&self.active_tab_id) {
            let frame = active_ui.show_desktop(egui_ctx, egui_ui, &descriptors, self.active_tab_id);
            self.game_rect = Some(frame.game_rect);
            if frame.action != grimlite_egui::TabBarAction::None {
                let _ = self
                    .event_loop
                    .send_event(RuffleEvent::GrimliteTabAction(frame.action));
            }
            let launches = active_ui.take_pending_launches();
            if !launches.is_empty() {
                let _ = self.event_loop.send_event(RuffleEvent::GrimliteTabAction(
                    grimlite_egui::TabBarAction::LaunchAccounts(launches),
                ));
            }
            for action in self.perf_bridge.take_actions() {
                use crate::mugetsu::Setting;
                use grimlite_egui::perf::PerfAction;
                let setting = match action {
                    PerfAction::SetMemoryLimit(mb) => Setting::MemoryLimit(mb),
                    PerfAction::SetRenderScale(render) => {
                        Setting::Performance(crate::mugetsu::performance_for(render))
                    }
                    PerfAction::SetSettings(settings) => Setting::PerfSettings(settings),
                    PerfAction::ApplyPreset(preset) => Setting::LagPreset(preset),
                    PerfAction::FreeMemoryNow => Setting::FreeMemory,
                    PerfAction::SetHardware(settings) => { crate::mugetsu::save_hardware(settings); continue; }
                    PerfAction::RestartGame => Setting::RestartGame,
                    PerfAction::SetSmooth(on) => Setting::Interpolation(on),
                    PerfAction::RestartApp => Setting::Restart,
                };
                let _ = self
                    .event_loop
                    .send_event(RuffleEvent::ClientSetting(setting));
            }
            let key_actions = active_ui.take_pending_key_actions();
            if !key_actions.is_empty() {
                let _ = self
                    .event_loop
                    .send_event(RuffleEvent::GrimliteVirtualKeys(key_actions));
            }
        } else {
            // No game tab yet (or the movie was closed): the bare tab bar, so a tab can be opened.
            let action = grimlite_egui::show_tab_bar(egui_ui, &descriptors, self.active_tab_id);
            if action != grimlite_egui::TabBarAction::None {
                let _ = self
                    .event_loop
                    .send_event(RuffleEvent::GrimliteTabAction(action));
            }
        }

        // Poll armed "Launch + last script" starts on background tabs as well.
        for (&tab_id, tab_ui) in &mut self.tab_uis {
            if tab_id != self.active_tab_id {
                tab_ui.poll_background_armed(egui_ctx);
            }
        }

        if let Some(player) = player {
            let was_suspended = player.debug_ui().should_suspend_player();
            player.show_debug_ui(egui_ctx, menu_height_offset);
            if was_suspended != player.debug_ui().should_suspend_player() {
                if player.debug_ui().should_suspend_player() {
                    self.was_suspended_before_debug = !player.is_playing();
                    player.set_is_playing(false);
                } else {
                    player.set_is_playing(!self.was_suspended_before_debug);
                }
            }
            for item in player.debug_ui().items_to_save() {
                let dialog = AsyncFileDialog::new().set_file_name(&item.suggested_name);
                let picker = self.dialogs.file_picker();
                let result = picker.show_dialog(dialog, |d| d.save_file());
                if let Some(result) = result {
                    tokio::spawn(async move {
                        let Some(handle) = result.await else {
                            return;
                        };
                        let path = handle.path();
                        if let Err(e) = fs::write(path, item.data) {
                            tracing::error!(
                                "Couldn't save {} to {}: {e}",
                                item.suggested_name,
                                grimlite_bot::home_path::display_path(path),
                            );
                        }
                    });
                }
            }

            if let Some(context_menu) = &mut self.context_menu
                && !context_menu.show(&locale, egui_ctx, &self.event_loop, player.is_fullscreen())
            {
                self.close_context_menu(player);
            }
        };

        if let Some(prompt) = self.prompts.first()
            && let Some(picked) = prompt.show(egui_ctx)
        {
            match self.prompts.remove(0).into_action(picked) {
                Some(Action::RestartWithGraphics(choice)) => {
                    let _ = self.event_loop.send_event(RuffleEvent::ClientSetting(
                        crate::mugetsu::Setting::RestartWithGraphics(choice),
                    ));
                }
                Some(Action::OpenGraphicsSettings) => crate::mugetsu::open_graphics_settings(),
                Some(Action::Restart) => {
                    let _ = self.event_loop.send_event(RuffleEvent::ClientSetting(
                        crate::mugetsu::Setting::Restart,
                    ));
                }
                Some(Action::TurnOnPerformance(level)) => {
                    let _ = self.event_loop.send_event(RuffleEvent::ClientSetting(
                        crate::mugetsu::Setting::Performance(level),
                    ));
                }
                Some(Action::RestartGame) => {
                    let _ = self.event_loop.send_event(RuffleEvent::ClientSetting(
                        crate::mugetsu::Setting::RestartGame,
                    ));
                }
                None => {}
            }
        }

        // BeastQuest: what a picture of the whole window must not carry this frame, read once
        // every window of the pass was shown (`secret_tests` holds this call in place).
        let tab = self
            .tab_uis
            .get(&self.active_tab_id)
            .map(TabShows::of)
            .unwrap_or_default();
        let tab = tab.or(before);
        let gate = grimlite_bot::privacy::gate_if_started().map(|gate| gate.status());
        self.shown_secret = window_secret(tab, gate.as_ref(), egui_ctx);
    }

    /// AQW build: asks in the game window before restarting with `choice`. A Windows message
    /// box opened from winit's event handler was never shown: Windows shows one when its message
    /// queue goes idle, and inside the handler winit answered every repaint with another. The
    /// game looked frozen (its window disabled behind the invisible box) until it was ended in
    /// Task Manager.
    pub fn ask_graphics_restart(&mut self, choice: Option<crate::mugetsu::Graphics>) {
        // A later pick replaces an earlier one still being asked about.
        self.prompts.retain(|prompt| !prompt.is_graphics());
        self.prompts.push(Prompt::graphics(choice));
    }

    /// AQW build: offers the restart that gives frame interpolation its full speed (see
    /// `Prompt::interpolation_restart`), or takes the offer back (`wanted` false:
    /// interpolation was turned off again).
    pub fn offer_interpolation_restart(&mut self, wanted: bool) {
        self.prompts
            .retain(|prompt| !prompt.is_interpolation_restart());
        if wanted {
            self.prompts.push(Prompt::interpolation_restart());
        }
    }

    /// AQW build: tells the player something in the game window (see `mugetsu::Notice`).
    pub fn show_notice(&mut self, notice: crate::mugetsu::Notice) {
        // A newer memory warning replaces one still shown.
        if matches!(notice, crate::mugetsu::Notice::MemoryHigh { .. }) {
            self.prompts.retain(|prompt| !prompt.is_memory_warning());
        }
        self.prompts.push(Prompt::notice(notice));
    }

    pub fn show_context_menu(
        &mut self,
        menu: Vec<ruffle_core::ContextMenuItem>,
        settings: Option<crate::mugetsu::MenuSettings>,
        close_event: PlayerEvent,
    ) {
        if !menu.is_empty() || settings.is_some() {
            self.context_menu = Some(ContextMenu::new(menu, settings, close_event));
        }
    }

    pub fn close_context_menu(&mut self, player: &mut Player) {
        if let Some(context_menu) = mem::take(&mut self.context_menu) {
            player.handle_event(context_menu.close_event());
        }
    }

    pub fn is_context_menu_visible(&self) -> bool {
        self.context_menu.is_some()
    }

    /// Whether the active tab has Low Resource Mode enabled (Flash rendering suspended).
    pub fn is_active_tab_low_resource(&self) -> bool {
        self.tab_uis
            .get(&self.active_tab_id)
            .is_some_and(grimlite_egui::GrimliteUi::is_low_resource_mode)
    }

    /// Toggles Low Resource Mode (Flash rendering suspended) for a specific account tab.
    /// Turns low-memory mode on or off for a tab and saves it for its account; the player
    /// takes it through [`Self::take_low_memory_changes`].
    pub fn set_tab_low_memory(&mut self, tab_id: u64, on: bool) -> Result<(), String> {
        self.low_memory.as_mut().ok_or("No tab is open yet.")?.set(tab_id, on)
    }

    /// Low-memory changes the tabs' players still have to take: `(tab id, on)`.
    pub fn take_low_memory_changes(&mut self) -> Vec<(u64, bool)> {
        self.low_memory.as_mut().map(|tabs| tabs.take_pending()).unwrap_or_default()
    }

    /// Puts back a change a busy player could not take yet.
    pub fn retry_low_memory_change(&mut self, tab_id: u64, on: bool) {
        if let Some(tabs) = &mut self.low_memory {
            tabs.retry(tab_id, on);
        }
    }

    pub fn toggle_tab_low_resource(&self, tab_id: u64) {
        if let Some((_, bot)) = self.tab_bots.iter().find(|(id, _)| *id == tab_id) {
            let cur = bot.options.is_low_resource_mode();
            bot.set_low_resource_mode(!cur);
        }
    }

    /// Whether an interactive UI window, dialog, prompt, or dropdown popup is currently open.
    /// Static top chrome (`TabBar` + `NavBar`) alone does not need unthrottled repaints when
    /// events occur inside the Flash game area.
    pub fn has_interactive_overlay(&self, ctx: &egui::Context) -> bool {
        let active_open = self
            .tab_uis
            .get(&self.active_tab_id)
            .is_some_and(grimlite_egui::GrimliteUi::has_open_window);
        active_open
            || grimlite_egui::shell::onboarding::covers_window(ctx)
            || grimlite_egui::shell::course::is_open(ctx)
            || grimlite_egui::shell::help::guide_open(ctx)
            || self.is_active_tab_low_resource()
            || !self.prompts.is_empty()
            || self.context_menu.is_some()
            || egui::Popup::is_any_open(ctx)
            || ctx.egui_wants_keyboard_input()
    }

    /// Notifies the GUI that the player has been destroyed.
    fn on_player_destroyed(&mut self) {
        self.dialogs.close_dialogs_with_notifiers();
    }

    /// Notifies the GUI that a new player was created.
    fn on_player_created(
        &mut self,
        opt: LaunchOptions,
        content_descriptor: ContentDescriptor,
        mut player: grimlite_frontend::gpu::TabPlayerGuard<'_>,
    ) {
        self.menu_bar.currently_opened = Some((content_descriptor.clone(), opt.clone()));

        // Update dialog state to reflect the newly-opened movie's options.
        self.dialogs
            .recreate_open_dialog(opt, Some(content_descriptor), self.event_loop.clone());

        player.set_volume(self.dialogs.volume_controls.get_volume());
    }
}

// BeastQuest: what refuses a picture of the whole window.
use grimlite_egui::screen_secrets::ScreenSecret;

#[cfg(test)]
pub(crate) use movie::headless_view;

/// What the shown tab's own windows report about the last pass (they keep it in their state).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TabShows {
    /// The Accounts window shows a saved or typed password.
    password: bool,
    /// The Proxy window is open.
    proxy_window: bool,
}

impl TabShows {
    fn or(self, other: Self) -> Self {
        Self {
            password: self.password || other.password,
            proxy_window: self.proxy_window || other.proxy_window,
        }
    }

    fn of(ui: &grimlite_egui::GrimliteUi) -> Self {
        Self {
            password: ui.is_showing_secret(),
            proxy_window: ui.is_showing_route_detail(),
        }
    }
}

/// What on screen refuses a picture of the whole window after a pass of `ctx` (call it in the
/// pass, after every window was shown): what the shown tab reports (`tab`), the game-blocked
/// notice (drawn for `gate`), and what any window marked in this pass
/// (`grimlite_egui::screen_secrets::mark`).
fn window_secret(
    tab: TabShows,
    gate: Option<&grimlite_bot::privacy::GateStatus>,
    ctx: &egui::Context,
) -> Option<ScreenSecret> {
    shown_secret(
        tab.password,
        tab.proxy_window,
        gate,
        &grimlite_egui::screen_secrets::shown(ctx),
    )
}

/// What on screen refuses a picture of the whole window this frame, the first of: a password
/// shown in the Accounts window (`password_shown`), the Proxy window open
/// (`proxy_window_open`), the game-blocked notice (drawn for `gate`), or what a window marked
/// itself (`marked`, see `grimlite_egui::screen_secrets`).
fn shown_secret(
    password_shown: bool,
    proxy_window_open: bool,
    gate: Option<&grimlite_bot::privacy::GateStatus>,
    marked: &[ScreenSecret],
) -> Option<ScreenSecret> {
    if password_shown {
        return Some(ScreenSecret::Password);
    }
    if let Some(&secret) = marked.first() {
        return Some(secret);
    }
    if proxy_window_open {
        return Some(ScreenSecret::ProxyWindow);
    }
    gate.filter(|status| shows_blocked_notice(status))
        .map(|_| ScreenSecret::BlockedNotice)
}

/// Whether the Proxy window's blocked notice covers the game for `status`: the condition
/// `PrivacyWindow::show_gate` (grimlite_egui) draws it under, with the proxy and this Mac's
/// addresses on it.
fn shows_blocked_notice(status: &grimlite_bot::privacy::GateStatus) -> bool {
    use grimlite_bot::privacy::Phase;
    status.phase == Phase::Blocked || (status.phase == Phase::Checking && status.reason.is_some())
}

fn tab_label(idx: usize, snap: &grimlite_bot::state::PlayerSnapshot) -> String {
    if snap.logged_in && !snap.username.trim().is_empty() {
        snap.username.clone()
    } else {
        format!("Account #{}", idx + 1)
    }
}

#[cfg(test)]
mod tab_label_tests {
    use super::tab_label;
    use grimlite_bot::state::PlayerSnapshot;

    #[test]
    fn account_tab_label_uses_position_not_internal_id() {
        let logged_out = PlayerSnapshot::default();
        assert_eq!(tab_label(0, &logged_out), "Account #1");
        // Second open tab keeps displaying "Account #2" even if earlier tabs were closed (e.g. id=4).
        assert_eq!(tab_label(1, &logged_out), "Account #2");

        let logged_in = PlayerSnapshot {
            logged_in: true,
            username: "Hero".into(),
            ..Default::default()
        };
        assert_eq!(tab_label(1, &logged_in), "Hero");
    }
}

#[cfg(test)]
mod secret_tests {
    use super::*;
    use crate::screenshot::{CaptureError, CaptureSlot, admit_window_capture};
    use grimlite_bot::privacy::{GateStatus, Phase};

    fn gate(phase: Phase, reason: Option<&str>) -> GateStatus {
        GateStatus {
            phase,
            proxy: Some("socks5://proxy.invalid:1080".into()),
            required: true,
            outbound: Vec::new(),
            own: Vec::new(),
            homes: Vec::new(),
            checked_at: None,
            reason: reason.map(str::to_string),
            kind: None,
            next_retry: None,
            ever_safe: false,
            needs_restart: false,
        }
    }

    /// Asks for a full-window picture and lets the frame's check answer it, as the window's
    /// render does (`GuiController::render`).
    fn window_capture(shown: Option<ScreenSecret>) -> Option<Result<(), String>> {
        let slot = Arc::new(CaptureSlot::default());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        slot.request(tx);
        let pending = slot.take().expect("waiting");
        let admitted = admit_window_capture(pending, shown);
        if admitted.is_some() {
            return None;
        }
        Some(
            rx.try_recv()
                .expect("answered at once")
                .map(|_| ())
                .map_err(|e| e.to_string()),
        )
    }

    /// The open dialog's proxy field may carry a login, so it marks itself while it has one.
    #[test]
    fn the_open_dialog_marks_its_proxy_field() {
        let dialog: String = include_str!("gui/dialogs/open_dialog.rs").split_whitespace().collect();
        assert!(dialog.contains("self.options.proxy,locale).is_valid();mark_proxy(ui,&self.proxy_url);"));
    }

    #[test]
    fn a_full_window_picture_is_refused_while_any_secret_or_route_detail_is_shown() {
        let safe = gate(Phase::Safe, None);
        let cases: [(&str, Option<ScreenSecret>); 7] = [
            (
                "a shown saved password",
                shown_secret(true, false, Some(&safe), &[]),
            ),
            (
                "the phone pairing code",
                shown_secret(false, false, Some(&safe), &[ScreenSecret::PairingCode]),
            ),
            (
                "an unmasked token or webhook field",
                shown_secret(false, false, None, &[ScreenSecret::Token]),
            ),
            (
                "the Proxy window's host and port",
                shown_secret(false, true, Some(&safe), &[]),
            ),
            (
                "the blocked notice",
                shown_secret(false, false, Some(&gate(Phase::Blocked, Some("leak"))), &[]),
            ),
            (
                "the blocked notice while checking again",
                shown_secret(
                    false,
                    false,
                    Some(&gate(Phase::Checking, Some("leak"))),
                    &[],
                ),
            ),
            (
                "a route detail another window marked",
                shown_secret(false, false, None, &[ScreenSecret::ProxyWindow]),
            ),
        ];
        for (what, shown) in cases {
            let secret = shown.unwrap_or_else(|| panic!("{what}: nothing refuses the picture"));
            let answer = window_capture(Some(secret))
                .unwrap_or_else(|| panic!("{what}: the capture went ahead"));
            let why = answer.expect_err(what);
            assert!(
                why.starts_with("no screenshot: ") && !why.contains('\n'),
                "{what}: {why}"
            );
        }
    }

    #[test]
    fn nothing_secret_on_screen_lets_the_full_window_picture_through() {
        for status in [
            None,
            Some(gate(Phase::Direct, None)),
            Some(gate(Phase::Safe, None)),
            Some(gate(Phase::Checking, None)),
        ] {
            let shown = shown_secret(false, false, status.as_ref(), &[]);
            assert_eq!(shown, None, "{status:?}");
            assert!(window_capture(shown).is_none(), "admitted");
        }
    }

    /// One egui pass of `ctx` in which `windows` draw, then what `update` computes at its end.
    fn after_pass(
        ctx: &egui::Context,
        tab: TabShows,
        gate: Option<&GateStatus>,
        windows: impl Fn(&egui::Context),
    ) -> Option<ScreenSecret> {
        let mut seen = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            windows(ui.ctx());
            seen = window_secret(tab, gate, ui.ctx());
        });
        // (Nothing is painted here: the pass's font uploads are let go on purpose.)
        output.textures_delta.clear();
        seen
    }

    /// What `update` reads at the end of a pass, from real egui passes: a window that marks
    /// what it shows while it shows it (the phone pairing code, an unmasked token or webhook
    /// field), what the shown tab reports, and the blocked notice. Each refuses the full-window
    /// picture; the pass after it stopped showing refuses nothing.
    #[test]
    fn what_a_pass_showed_refuses_the_full_window_picture_and_the_next_pass_lets_it_through() {
        use grimlite_egui::screen_secrets::mark;
        let ctx = egui::Context::default();
        let none = TabShows::default();
        let safe = gate(Phase::Safe, None);
        let pairing = |ctx: &egui::Context| {
            egui::Window::new("Pair your phone").show(ctx, |ui| {
                ui.label("482 913");
                mark(ui.ctx(), ScreenSecret::PairingCode);
            });
        };
        let token = |ctx: &egui::Context| {
            egui::Window::new("Alerts").show(ctx, |ui| {
                ui.label("https://example.invalid/hook");
                mark(ui.ctx(), ScreenSecret::Token);
            });
        };
        let blocked = gate(Phase::Blocked, Some("leak"));
        let cases: [(&str, Option<ScreenSecret>, ScreenSecret); 5] = [
            (
                "the phone pairing code",
                after_pass(&ctx, none, Some(&safe), pairing),
                ScreenSecret::PairingCode,
            ),
            (
                "an unmasked token or webhook field",
                after_pass(&ctx, none, None, token),
                ScreenSecret::Token,
            ),
            (
                "a shown saved password",
                after_pass(&ctx, TabShows { password: true, proxy_window: false }, None, |_| {}),
                ScreenSecret::Password,
            ),
            (
                "the Proxy window",
                after_pass(&ctx, TabShows { password: false, proxy_window: true }, None, |_| {}),
                ScreenSecret::ProxyWindow,
            ),
            (
                "the blocked notice",
                after_pass(&ctx, none, Some(&blocked), |_| {}),
                ScreenSecret::BlockedNotice,
            ),
        ];
        for (what, shown, want) in cases {
            assert_eq!(shown, Some(want), "{what}");
            let why = window_capture(shown)
                .unwrap_or_else(|| panic!("{what}: the capture went ahead"))
                .expect_err(what);
            assert!(why.starts_with("no screenshot: "), "{what}: {why}");
        }
        let shown = after_pass(&ctx, none, Some(&safe), |ctx| {
            egui::Window::new("Pair your phone").show(ctx, |ui| {
                ui.label("Paired.");
            });
        });
        assert_eq!(shown, None, "the code is gone: nothing refuses");
        assert!(window_capture(shown).is_none(), "admitted");
    }

    /// `src` with `//` comments and all white space taken out.
    fn code_only(src: &str) -> String {
        src.lines()
            .map(|line| line.split("//").next().unwrap_or(""))
            .collect::<String>()
            .split_whitespace()
            .collect()
    }

    /// The two lines no headless test can reach (a `RuffleGui` needs the app's event loop): at
    /// the end of every pass `update` records what that pass showed, from the shown tab, the
    /// gate and the pass's marks, after every window was drawn; and the window's render answers
    /// a full-window capture with it. Each line is held in place here, so dropping or moving
    /// either one fails this test.
    #[test]
    fn every_pass_records_what_it_showed_and_the_window_capture_is_answered_with_it() {
        let gui = include_str!("gui.rs");
        let start = gui.find("\n    fn update(").expect("RuffleGui::update");
        let end = start + 1 + gui[start + 1..].find("\n    }\n").expect("its end");
        let update = code_only(&gui[start..end]);
        let recorded = [
            "lettab=self.tab_uis.get(&self.active_tab_id).map(TabShows::of).unwrap_or_default();",
            "lettab=tab.or(before);",
            "letgate=grimlite_bot::privacy::gate_if_started().map(|gate|gate.status());",
            "self.shown_secret=window_secret(tab,gate.as_ref(),egui_ctx);",
        ];
        let mut at = Vec::new();
        for line in recorded {
            at.push(
                update
                    .find(line)
                    .unwrap_or_else(|| panic!("update no longer has: {line}")),
            );
        }
        let last = *at.last().expect("lines");
        assert!(
            update.ends_with("self.shown_secret=window_secret(tab,gate.as_ref(),egui_ctx);"),
            "nothing may draw after the pass's secrets are recorded"
        );
        for drawn in [
            "self.dialogs.show(",
            "active_ui.show_desktop(",
            "grimlite_egui::show_tab_bar(",
            "player.show_debug_ui(",
            "context_menu.show(",
            "prompt.show(",
        ] {
            let drawn_at = update
                .find(drawn)
                .unwrap_or_else(|| panic!("update no longer draws {drawn}"));
            assert!(drawn_at < last, "{drawn} draws after the pass's secrets are read");
        }
        assert!(
            code_only(gui).contains(
                "pubfnsecret_on_screen(&self)->Option<ScreenSecret>{self.shown_secret}"
            ),
            "the window reads what the last pass recorded"
        );

        let controller = code_only(include_str!("gui/controller.rs"));
        let pass = controller
            .find("self.gui.update(")
            .expect("the window's render runs the pass");
        let reserve = controller.find("letpending_capture=self.capture.take();").expect("reserve the capture");
        let required = controller.find("screenshot:pending_capture.is_some(),").expect("capture forces a pass");
        let layout = controller.find("self.layout_chrome(").expect("run the pass");
        let admit = controller
            .find("letcapture=pending_capture.and_then(|pending|{crate::screenshot::admit_window_capture(pending,self.gui.secret_on_screen())});")
            .expect("the window's render admits a full-window capture with what the pass showed");
        assert!(pass < layout && reserve < required && required < layout && layout < admit);
    }

    #[test]
    fn the_refusal_names_what_is_on_screen() {
        let refused = CaptureError::SecretOnScreen(ScreenSecret::ProxyWindow).to_string();
        assert!(refused.contains("Proxy window"), "{refused}");
        assert_eq!(
            shown_secret(true, true, None, &[ScreenSecret::Token]),
            Some(ScreenSecret::Password),
            "a shown password is named first"
        );
    }
}
