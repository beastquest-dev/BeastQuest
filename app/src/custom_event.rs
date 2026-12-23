//! Custom event type for desktop ruffle

use ruffle_core::events::PlayerNotification;
use ruffle_frontend_utils::content::ContentDescriptor;

use crate::gui::DialogDescriptor;
use crate::player::{LaunchOptions, PlayerRunnable};

pub enum OpenType {
    File,
    Directory,
}

/// User-defined events.
pub enum RuffleEvent {
    /// Another launch requested the current desktop window.
    Reopen,

    /// Indicates that a task is ready to be polled.
    TaskPoll(PlayerRunnable),

    /// Indicates that an asynchronous SWF metadata load has been completed.
    OnMetadata(ruffle_core::swf::HeaderExt),

    /// The user requested to pick and then open a file.
    BrowseAndOpen(Box<LaunchOptions>, OpenType),

    /// The user requested to open a movie.
    Open(ContentDescriptor, Box<LaunchOptions>),

    /// The user requested to close the current SWF.
    CloseFile,

    /// The user requested to enter full screen.
    EnterFullScreen,

    /// The user requested to exit full screen.
    ExitFullScreen,

    /// The user requested to exit Ruffle.
    ExitRequested,

    /// The user selected an item in the right-click context menu.
    ContextMenuItemClicked(usize),

    /// The user changed one of BeastQuest's client settings (right-click or menu bar).
    ClientSetting(crate::mugetsu::Setting),

    /// In-window client notice (graphics fallback, built-in GPU tip, performance offer).
    ClientNotice(crate::mugetsu::Notice),

    /// The movie wants to open a dialog.
    OpenDialog(DialogDescriptor),

    /// Ruffle core has a notification to handle.
    PlayerNotification(PlayerNotification),

    /// Export Ruffle Bundle from currently playing content and open save dialog.
    ExportBundle,

    /// BeastQuest: marshal a Flash ExternalInterface call onto the main/engine thread for a specific tab.
    GrimliteFlashCall(u64, grimlite_frontend::ruffle_host::FlashCallRequest),

    /// BeastQuest: user switched, opened, or closed an account tab.
    GrimliteTabAction(grimlite_egui::TabBarAction),

    /// BeastQuest: virtual key actions emitted by floating on-screen key buttons.
    GrimliteVirtualKeys(Vec<grimlite_bot::keys::VirtualKeyAction>),

    /// BeastQuest: a request from the control server (Settings > AI Control) that needs the window.
    GrimliteControl(ControlRequest),
}

/// BeastQuest: what the control server asks of the window (see `crate::control`).
pub enum ControlRequest {
    /// Show this tab; answered once it is the shown one.
    SelectTab(u64, std::sync::mpsc::SyncSender<Result<(), String>>),
    /// Draw this tab's game alone now, shown or not, and copy it out (see
    /// `crate::screenshot::capture_tab`); answered with the copy to read back.
    TabPicture(u64, std::sync::mpsc::SyncSender<crate::screenshot::CaptureResult>),
    /// What an AI agent holds of the performance settings changed.
    PerfHoldsChanged,
    /// Bring the window forward (`window.show`).
    ShowWindow(std::sync::mpsc::SyncSender<Result<(), String>>),
    /// Draw a frame soon (a screenshot is waiting for one).
    Redraw,
    /// Open the panel of this name (`ui.open`); answered once it is asked for.
    OpenPanel(String, std::sync::mpsc::SyncSender<Result<(), String>>),
    /// Open the tour, the course or the setup screen (`help.show`); answered once it is asked for.
    ShowHelp(
        grimlite_bot::control::exec::HelpFlow,
        std::sync::mpsc::SyncSender<Result<(), String>>,
    ),
}
