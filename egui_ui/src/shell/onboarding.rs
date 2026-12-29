//! The setup screen, and how it and the tour start: by themselves on a first run, and again
//! any time from Help in the sidebar, Settings > Game Options, or the `help.show` control
//! command.
//!
//! The setup screen opens on what the app uses now. Nothing is written until Save on its last
//! page, and Save writes only what the person changed; Cancel (or Esc) at any step writes
//! nothing. The one exception is a first run, where closing it either way records that it was
//! seen so it does not open again at the next launch.
//!
//! Neither the tour nor the setup screen ever stops a bot or a script. Both cover the game while
//! they are open, so when one is running the person is told and can start now or wait.
//!
//! While nothing is open or waiting, a pass costs one temp-data read.

use grimlite_bot::home_path::HomeDisplay;
use super::layout::{self, LayoutState, SETUP_VERSION};
use super::tour;
use crate::ai_control::{ControlAction, ControlBridge};
use crate::system::THIS_COMPUTER;
use crate::theme::{self, Palette, Radius, Space, Type};
use egui::{Context, CornerRadius, Id, RichText, Stroke};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// What can be started again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// The tour's first screen (look around or hands-on course).
    Tour,
    /// The look-around, skipping the first screen.
    Look,
    /// The hands-on course, at a chapter (by id) or where it left off.
    Course(Option<&'static str>),
    Setup,
}

impl Flow {
    fn name(self) -> &'static str {
        match self {
            Flow::Tour | Flow::Look => "tour",
            Flow::Course(_) => "hands-on course",
            Flow::Setup => "setup screen",
        }
    }
}

/// What is running that the tour or setup screen would cover.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Busy {
    /// A bot, the Follower or Auto Attack in any tab.
    pub bot: bool,
    /// Connected C# script helpers (each one is a running script). AI agents and the CLI do
    /// not count: the agent asking for the tour is itself connected.
    pub scripts: usize,
}

impl Busy {
    pub fn any(self) -> bool {
        self.bot || self.scripts > 0
    }

    fn what(self) -> &'static str {
        if self.bot {
            "Your bot is running"
        } else {
            "A script is running"
        }
    }

    fn short(self) -> &'static str {
        if self.bot { "your bot" } else { "the script" }
    }
}

// --- The settings the setup screen reads and writes -------------------------------------

/// The saved proxy as the setup screen shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyNow {
    Off,
    /// `shown` hides any password; `url` is the saved value.
    On { shown: String, url: String },
    Broken(String),
}

/// Where the setup screen's settings live. The app uses [`LiveStore`]; tests use a folder.
pub trait SetupStore {
    fn proxy(&self) -> ProxyNow;
    /// Saves a proxy already checked by `privacy::parse_proxy`, or clears it with `None`.
    fn save_proxy(&mut self, url: Option<&str>) -> Result<(), String>;
    /// `None`: AI Control is not part of this build.
    fn ai_control(&self) -> Option<bool>;
    fn set_ai_control(&mut self, on: bool) -> Result<(), String>;
    /// How many programs are connected to AI Control now.
    fn connected(&self) -> usize;
    fn layout(&self) -> LayoutState;
    fn update_layout(&mut self, f: &mut dyn FnMut(&mut LayoutState));
    fn library_root(&self) -> PathBuf;
}

fn proxy_now(saved: grimlite_bot::privacy::SavedProxy) -> ProxyNow {
    use grimlite_bot::privacy::{SavedProxy, display_proxy};
    match saved {
        SavedProxy::Off => ProxyNow::Off,
        SavedProxy::On(url) => ProxyNow::On {
            shown: display_proxy(&url),
            url: url.to_string(),
        },
        SavedProxy::Broken(why) => ProxyNow::Broken(why),
    }
}

/// The app's own settings: the proxy file, Settings > AI Control, the layout file.
pub struct LiveStore<'a> {
    pub bridge: Option<&'a ControlBridge>,
}

impl SetupStore for LiveStore<'_> {
    fn proxy(&self) -> ProxyNow {
        proxy_now(grimlite_bot::privacy::saved_proxy())
    }

    fn save_proxy(&mut self, url: Option<&str>) -> Result<(), String> {
        let parsed = url.map(grimlite_bot::privacy::parse_proxy).transpose()?;
        grimlite_bot::privacy::save_proxy(parsed.as_ref())
            .map_err(|e| format!("could not save the proxy: {e}"))
    }

    fn ai_control(&self) -> Option<bool> {
        self.bridge.map(|b| b.view().enabled)
    }

    fn set_ai_control(&mut self, on: bool) -> Result<(), String> {
        let bridge = self
            .bridge
            .ok_or("AI Control is not part of this build")?;
        bridge.request(ControlAction::SetEnabled(on));
        Ok(())
    }

    fn connected(&self) -> usize {
        self.bridge.map_or(0, |b| b.view().clients.len())
    }

    fn layout(&self) -> LayoutState {
        layout::store().state().clone()
    }

    fn update_layout(&mut self, f: &mut dyn FnMut(&mut LayoutState)) {
        layout::store().update(f);
    }

    fn library_root(&self) -> PathBuf {
        grimlite_bot::script_library::default_library_root()
    }
}

// --- The setup screen, as plain state (tested without a window) ----------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Welcome,
    Connection,
    AiControl,
    Scripts,
    Look,
    Finish,
}

pub const PAGES: [Page; 6] = [
    Page::Welcome,
    Page::Connection,
    Page::AiControl,
    Page::Scripts,
    Page::Look,
    Page::Finish,
];

impl Page {
    fn index(self) -> usize {
        PAGES.iter().position(|p| *p == self).unwrap_or(0)
    }

    fn title(self) -> &'static str {
        match self {
            Page::Welcome => "Set up BeastQuest",
            Page::Connection => "Connection",
            Page::AiControl => "AI Control",
            Page::Scripts => "Scripts library",
            Page::Look => "Look and layout",
            Page::Finish => "Ready",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyChoice {
    /// Whatever is saved now.
    Keep,
    Direct,
    /// A typed SOCKS5 address.
    Custom(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolsChoice {
    Docked,
    Floating,
    /// Some docked, some floating: left as each tool is.
    Mixed,
}

/// What the person picked so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupValues {
    pub proxy: ProxyChoice,
    pub ai_control: Option<bool>,
    pub sidebar_collapsed: bool,
    pub tools: ToolsChoice,
    pub tour_next_start: bool,
    /// Start the tour when the setup screen closes.
    pub tour_now: bool,
}

/// What the setup screen found when it opened.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Found {
    proxy: ProxyNow,
    ai_control: Option<bool>,
    sidebar_collapsed: bool,
    tools: ToolsChoice,
    tour_next_start: bool,
    library_root: PathBuf,
    library_exists: bool,
}

/// One setting Save will write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Proxy(Option<String>),
    AiControl(bool),
    Sidebar(bool),
    Tools(ToolsChoice),
    TourNextStart(bool),
}

impl Change {
    /// Plain words for the last page.
    pub fn describe(&self) -> String {
        match self {
            Change::Proxy(None) => "Proxy: connect directly (after a restart)".into(),
            Change::Proxy(Some(url)) => {
                let shown = grimlite_bot::privacy::parse_proxy(url)
                    .map(|u| grimlite_bot::privacy::display_proxy(&u))
                    .unwrap_or_else(|_| url.clone());
                format!("Proxy: {shown} (after a restart)")
            }
            Change::AiControl(true) => "AI Control: on".into(),
            Change::AiControl(false) => "AI Control: off".into(),
            Change::Sidebar(true) => "Sidebar: icons only".into(),
            Change::Sidebar(false) => "Sidebar: names and icons".into(),
            Change::Tools(ToolsChoice::Floating) => "Tools: open as floating windows".into(),
            Change::Tools(_) => "Tools: open beside the game".into(),
            Change::TourNextStart(true) => "Show the tour next time BeastQuest starts".into(),
            Change::TourNextStart(false) => "Do not show the tour next time".into(),
        }
    }
}

/// How a setup screen ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ended {
    Saved { changes: Vec<Change>, tour_now: bool },
    Cancelled { tour_now: bool },
}

fn tools_now(floating: &BTreeSet<String>) -> ToolsChoice {
    let all = super::tools()
        .filter(|t| floating.contains(t.window_id))
        .count();
    if all == 0 {
        ToolsChoice::Docked
    } else if all == super::tools().count() {
        ToolsChoice::Floating
    } else {
        ToolsChoice::Mixed
    }
}

/// One open setup screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupSession {
    pub page: Page,
    /// Opened by itself on a new install (closing it then records it as seen).
    pub first_run: bool,
    found: Found,
    pub values: SetupValues,
    pub error: Option<String>,
}

impl SetupSession {
    /// Opens on what `store` holds now. Reads only.
    pub fn open(store: &dyn SetupStore, first_run: bool) -> Self {
        let layout = store.layout();
        let library_root = store.library_root();
        let found = Found {
            proxy: store.proxy(),
            ai_control: store.ai_control(),
            sidebar_collapsed: layout.sidebar_collapsed,
            tools: tools_now(&layout.floating),
            tour_next_start: layout.tour_next_start,
            library_exists: library_root.is_dir(),
            library_root,
        };
        let values = SetupValues {
            proxy: ProxyChoice::Keep,
            ai_control: found.ai_control,
            sidebar_collapsed: found.sidebar_collapsed,
            tools: found.tools,
            tour_next_start: found.tour_next_start,
            tour_now: first_run && layout.tour_due(),
        };
        Self {
            page: Page::Welcome,
            first_run,
            found,
            values,
            error: None,
        }
    }

    /// The typed proxy, when it is not a usable SOCKS5 address.
    pub fn proxy_error(&self) -> Option<String> {
        match &self.values.proxy {
            ProxyChoice::Custom(raw) => grimlite_bot::privacy::parse_proxy(raw).err(),
            _ => None,
        }
    }

    pub fn can_go_next(&self) -> bool {
        self.page != Page::Connection || self.proxy_error().is_none()
    }

    pub fn next(&mut self) {
        if self.can_go_next() {
            self.page = PAGES[(self.page.index() + 1).min(PAGES.len() - 1)];
        }
    }

    pub fn back(&mut self) {
        self.page = PAGES[self.page.index().saturating_sub(1)];
    }

    /// Everything Save would write: only what differs from what was found.
    pub fn changes(&self) -> Result<Vec<Change>, String> {
        let mut out = Vec::new();
        let v = &self.values;
        let f = &self.found;
        match &v.proxy {
            ProxyChoice::Keep => {}
            ProxyChoice::Direct => {
                if f.proxy != ProxyNow::Off {
                    out.push(Change::Proxy(None));
                }
            }
            ProxyChoice::Custom(raw) => {
                let url = grimlite_bot::privacy::parse_proxy(raw)?.to_string();
                let same = matches!(&f.proxy, ProxyNow::On { url: now, .. } if *now == url);
                if !same {
                    out.push(Change::Proxy(Some(url)));
                }
            }
        }
        if let Some(on) = v.ai_control
            && f.ai_control != Some(on)
        {
            out.push(Change::AiControl(on));
        }
        if v.sidebar_collapsed != f.sidebar_collapsed {
            out.push(Change::Sidebar(v.sidebar_collapsed));
        }
        if v.tools != f.tools && v.tools != ToolsChoice::Mixed {
            out.push(Change::Tools(v.tools));
        }
        if v.tour_next_start != f.tour_next_start {
            out.push(Change::TourNextStart(v.tour_next_start));
        }
        Ok(out)
    }

    /// Writes the changes (and, on a first run, that setup was seen). Nothing else is touched.
    pub fn save(&self, store: &mut dyn SetupStore) -> Result<Ended, String> {
        let changes = self.changes()?;
        for change in &changes {
            match change {
                Change::Proxy(url) => store.save_proxy(url.as_deref())?,
                Change::AiControl(on) => store.set_ai_control(*on)?,
                _ => {}
            }
        }
        let layout_changes: Vec<&Change> = changes
            .iter()
            .filter(|c| matches!(c, Change::Sidebar(_) | Change::Tools(_) | Change::TourNextStart(_)))
            .collect();
        if !layout_changes.is_empty() || self.first_run {
            let first_run = self.first_run;
            store.update_layout(&mut |s| {
                for change in &layout_changes {
                    match change {
                        Change::Sidebar(on) => s.sidebar_collapsed = *on,
                        Change::Tools(ToolsChoice::Floating) => {
                            s.floating = super::tools().map(|t| t.window_id.to_owned()).collect();
                        }
                        Change::Tools(_) => s.floating.clear(),
                        Change::TourNextStart(on) => s.tour_next_start = *on,
                        _ => {}
                    }
                }
                if first_run {
                    s.setup_seen = s.setup_seen.max(SETUP_VERSION);
                }
            });
        }
        Ok(Ended::Saved {
            changes,
            tour_now: self.values.tour_now,
        })
    }

    /// Closes without saving. A rerun writes nothing at all; a first run only records that the
    /// setup screen was seen.
    pub fn cancel(&self, store: &mut dyn SetupStore) -> Ended {
        if self.first_run {
            store.update_layout(&mut |s| s.setup_seen = s.setup_seen.max(SETUP_VERSION));
        }
        Ended::Cancelled {
            tour_now: self.first_run && store.layout().tour_due(),
        }
    }
}

// --- Starting, waiting and drawing ------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct State {
    /// Asked for, not yet looked at (a click, a command, the first run).
    requested: Option<(Flow, bool)>,
    /// Something is running: asking whether to start now or wait.
    asking: Option<(Flow, bool)>,
    /// Starts by itself once nothing is running.
    waiting: Option<(Flow, bool)>,
    setup: Option<SetupSession>,
}

impl State {
    fn idle(&self) -> bool {
        self.requested.is_none() && self.asking.is_none() && self.waiting.is_none() && self.setup.is_none()
    }
}

fn state_id() -> Id {
    Id::new("beastquest_onboarding")
}

/// Asks for the tour or the setup screen. It starts on the next pass, or asks first when a bot
/// or script is running. Works whether or not anyone is logged in.
pub fn request(ctx: &Context, flow: Flow) {
    request_inner(ctx, flow, false);
    ctx.request_repaint();
}

/// `first_run`: opened by itself at launch (closing it records it as seen).
fn request_inner(ctx: &Context, flow: Flow, first_run: bool) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<State>(state_id()).requested = Some((flow, first_run));
    });
}

static OFFERED: AtomicBool = AtomicBool::new(false);

/// On the first pass of a session: the setup screen on a new install, else the tour when due.
pub fn start_if_due(ctx: &Context) {
    if OFFERED.swap(true, Ordering::Relaxed) {
        return;
    }
    let (setup_due, tour_due) = {
        let store = layout::store();
        (store.state().setup_due(), store.state().tour_due())
    };
    if setup_due {
        request_inner(ctx, Flow::Setup, true);
    } else if tour_due {
        request_inner(ctx, Flow::Tour, true);
    }
}

/// Opens the setup screen at `page` with no running-bot check (pictures and tests). Reads the
/// settings through [`LiveStore`] with no AI Control bridge.
#[cfg(test)]
pub(crate) fn open_setup_at(ctx: &Context, page: Page) {
    let store = LiveStore { bridge: None };
    let mut session = SetupSession::open(&store, false);
    session.page = page;
    ctx.data_mut(|d| d.get_temp_mut_or_default::<State>(state_id()).setup = Some(session));
}

/// Whether the setup screen or the tour covers the window (Esc then belongs to them).
pub fn covers_window(ctx: &Context) -> bool {
    tour::is_running(ctx)
        || ctx
            .data(|d| d.get_temp::<State>(state_id()))
            .is_some_and(|s| s.setup.is_some() || s.asking.is_some())
}

fn start(ctx: &Context, state: &mut State, store: &dyn SetupStore, flow: Flow, first_run: bool) {
    if state.setup.is_some() {
        // Already open; its last page offers the tour.
        return;
    }
    match flow {
        Flow::Tour => tour::start(ctx, first_run),
        Flow::Look => tour::start_look(ctx),
        Flow::Course(chapter) => {
            if tour::is_running(ctx) {
                tour::stop(ctx);
            }
            super::course::open(ctx, chapter);
        }
        Flow::Setup => {
            if tour::is_running(ctx) {
                tour::stop(ctx);
            }
            state.setup = Some(SetupSession::open(store, first_run));
        }
    }
}

/// Runs the requests and draws the setup screen and the wait prompt. Call once per pass after
/// the windows. `busy` is asked only while something is requested or waiting. `escape`: Esc
/// was pressed while [`covers_window`].
pub fn show(ctx: &Context, store: &mut dyn SetupStore, busy: &dyn Fn() -> Busy, escape: bool) {
    let Some(mut state) = ctx.data(|d| d.get_temp::<State>(state_id())) else {
        return;
    };
    if state.idle() {
        return;
    }

    if let Some((flow, first_run)) = state.requested.take() {
        if flow == Flow::Setup && tour::is_running(ctx) {
            // The setup screen was asked for over the tour: it takes the tour's place.
            tour::stop(ctx);
        }
        let now = busy();
        if now.any() && first_run {
            // Never opens by itself over a running bot or script (an unattended run): it stays
            // due and is offered on the next launch instead.
        } else if now.any() {
            state.asking = Some((flow, first_run));
        } else {
            start(ctx, &mut state, store, flow, first_run);
        }
    }
    if let Some((flow, first_run)) = state.waiting {
        if busy().any() {
            // Checked again once a second; nothing else happens while waiting.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            show_waiting_note(ctx, flow, busy(), &mut state);
        } else {
            state.waiting = None;
            start(ctx, &mut state, store, flow, first_run);
        }
    }
    if let Some((flow, first_run)) = state.asking {
        match show_busy_prompt(ctx, flow, busy(), escape) {
            Some(BusyAnswer::StartNow) => {
                state.asking = None;
                start(ctx, &mut state, store, flow, first_run);
            }
            Some(BusyAnswer::Wait) => {
                state.asking = None;
                state.waiting = Some((flow, first_run));
            }
            Some(BusyAnswer::NotNow) => {
                state.asking = None;
            }
            None => {}
        }
    } else if let Some(mut session) = state.setup.take() {
        match show_setup(ctx, &mut session, store, escape) {
            None => state.setup = Some(session),
            Some(Ended::Saved { tour_now, .. } | Ended::Cancelled { tour_now }) => {
                if tour_now {
                    start(ctx, &mut state, store, Flow::Tour, session.first_run);
                } else if session.first_run {
                    // A new install that declined the tour now: it stays seen.
                    store.update_layout(&mut |s| s.tour_seen = s.tour_seen.max(layout::TOUR_VERSION));
                }
            }
        }
    }
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BusyAnswer {
    StartNow,
    Wait,
    NotNow,
}

fn show_busy_prompt(ctx: &Context, flow: Flow, busy: Busy, escape: bool) -> Option<BusyAnswer> {
    let mut answer = escape.then_some(BusyAnswer::NotNow);
    egui::Area::new(Id::new("beastquest_onboarding_busy"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, super::TOP_BAR_HEIGHT + 24.0))
        .show(ctx, |ui| {
            card_frame().show(ui, |ui| {
                ui.set_width(380.0);
                ui.spacing_mut().item_spacing.y = Space::SM;
                ui.label(
                    RichText::new(busy.what())
                        .size(Type::TITLE)
                        .strong()
                        .color(Palette::TEXT_TITLE),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "The {} covers the game until you close it. It never stops {}, but you cannot click the game while it is open.",
                            flow.name(),
                            busy.short()
                        ))
                        .color(Palette::TEXT_PRIMARY),
                    )
                    .wrap(),
                );
                ui.add_space(Space::XS);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(RichText::new("Not now").color(Palette::TEXT_MUTED)).frame(false))
                        .clicked()
                    {
                        answer = Some(BusyAnswer::NotNow);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::primary_button(ui, "Wait until it stops", [150.0, Space::CONTROL_H])
                            .clicked()
                        {
                            answer = Some(BusyAnswer::Wait);
                        }
                        if ui
                            .add_sized([96.0, Space::CONTROL_H], egui::Button::new("Start now"))
                            .clicked()
                        {
                            answer = Some(BusyAnswer::StartNow);
                        }
                    });
                });
            });
        });
    answer
}

fn show_waiting_note(ctx: &Context, flow: Flow, busy: Busy, state: &mut State) {
    egui::Area::new(Id::new("beastquest_onboarding_wait"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -Space::XL))
        .show(ctx, |ui| {
            card_frame().inner_margin(crate::theme::Pad::BANNER).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("The {} starts when {} stops.", flow.name(), busy.short()))
                            .size(Type::CAPTION + 1.0)
                            .color(Palette::TEXT_PRIMARY),
                    );
                    if ui.small_button("Cancel").clicked() {
                        state.waiting = None;
                    }
                });
            });
        });
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Palette::BG_ELEVATED)
        .stroke(Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_STRONG))
        .corner_radius(CornerRadius::same(Radius::WINDOW))
        .inner_margin(crate::theme::Pad::POPOVER)
        .shadow(crate::theme::Elevation::POPOVER)
}

/// What the buttons asked for this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetupNav {
    None,
    Back,
    Next,
    Save,
    Cancel,
}

/// Draws the setup screen; `Some` once it closed (and was saved or cancelled).
fn show_setup(
    ctx: &Context,
    session: &mut SetupSession,
    store: &mut dyn SetupStore,
    escape: bool,
) -> Option<Ended> {
    let mut nav = if escape { SetupNav::Cancel } else { SetupNav::None };
    let changes = session.changes();
    egui::Modal::new(Id::new("beastquest_setup"))
        .backdrop_color(crate::theme::Palette::SCRIM)
        .frame(card_frame().inner_margin(crate::theme::Pad::DIALOG))
        .show(ctx, |ui| {
            ui.set_width(460.0);
            ui.spacing_mut().item_spacing.y = Space::SM;
            ui.label(
                RichText::new(format!("Step {} of {}", session.page.index() + 1, PAGES.len()))
                    .size(Type::CAPTION)
                    .color(Palette::TEXT_MUTED),
            );
            ui.label(
                RichText::new(session.page.title())
                    .size(Type::HEADING)
                    .strong()
                    .color(Palette::TEXT_TITLE),
            );
            ui.add_space(Space::XS);
            match session.page {
                Page::Welcome => page_welcome(ui, session),
                Page::Connection => page_connection(ui, session),
                Page::AiControl => page_ai_control(ui, session, store),
                Page::Scripts => page_scripts(ui, session),
                Page::Look => page_look(ui, session),
                Page::Finish => page_finish(ui, session, &changes),
            }
            ui.add_space(Space::MD);
            ui.horizontal(|ui| {
                let cancel_hint = if session.first_run {
                    "Close without saving. Run it again from Settings in the sidebar."
                } else {
                    "Close without changing anything"
                };
                if ui
                    .add(egui::Button::new(RichText::new("Cancel").color(Palette::TEXT_MUTED)).frame(false))
                    .on_hover_text(cancel_hint)
                    .clicked()
                {
                    nav = SetupNav::Cancel;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if session.page == Page::Finish {
                        let label = match &changes {
                            Ok(c) if c.is_empty() => "Done",
                            _ => "Save",
                        };
                        let save = ui.add_enabled_ui(changes.is_ok(), |ui| {
                            theme::primary_button(ui, label, [88.0, Space::CONTROL_H])
                        });
                        if save.inner.clicked() {
                            nav = SetupNav::Save;
                        }
                    } else {
                        let next = ui.add_enabled_ui(session.can_go_next(), |ui| {
                            theme::primary_button(ui, "Next", [88.0, Space::CONTROL_H])
                        });
                        if next.inner.clicked() {
                            nav = SetupNav::Next;
                        }
                    }
                    if session.page != Page::Welcome
                        && ui
                            .add_sized([76.0, Space::CONTROL_H], egui::Button::new("Back"))
                            .clicked()
                    {
                        nav = SetupNav::Back;
                    }
                });
            });
        });

    match nav {
        SetupNav::None => None,
        SetupNav::Back => {
            session.back();
            None
        }
        SetupNav::Next => {
            session.next();
            None
        }
        SetupNav::Cancel => Some(session.cancel(store)),
        SetupNav::Save => match session.save(store) {
            Ok(ended) => Some(ended),
            Err(e) => {
                session.error = Some(e);
                None
            }
        },
    }
}

fn body(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(Palette::TEXT_PRIMARY)).wrap());
}

fn note(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .size(Type::BODY - 1.0)
                .color(Palette::TEXT_MUTED),
        )
        .wrap(),
    );
}

fn page_welcome(ui: &mut egui::Ui, session: &SetupSession) {
    if session.first_run {
        body(
            ui,
            "A few quick choices: how BeastQuest connects, whether AI agents may control it, where scripts live, and how the window looks.",
        );
        note(
            ui,
            "Nothing is saved until you press Save on the last page. Cancel closes it without changing anything, and you can open it again any time from Settings at the bottom of the sidebar.",
        );
    } else {
        body(
            ui,
            "The choices from your first start, filled in with what BeastQuest uses now. Change what you like.",
        );
        note(
            ui,
            "Nothing is saved until you press Save on the last page, and only what you change is saved. Cancel closes it without changing anything.",
        );
    }
}

fn page_connection(ui: &mut egui::Ui, session: &mut SetupSession) {
    body(
        ui,
        "BeastQuest can send all game and web traffic through a SOCKS5 proxy, for example one from your VPN app. With a proxy set, nothing connects without it.",
    );
    let now = match &session.found.proxy {
        ProxyNow::Off => "Now: a direct connection".to_owned(),
        ProxyNow::On { shown, .. } => format!("Now: {shown}"),
        ProxyNow::Broken(why) => format!("Now: blocked, the saved proxy is broken ({why})"),
    };
    ui.label(RichText::new(now).size(Type::BODY - 1.0).color(Palette::TEXT_MUTED));
    ui.add_space(Space::XS);
    let off = session.found.proxy == ProxyNow::Off;
    let choice = &mut session.values.proxy;
    if !off {
        ui.radio_value(choice, ProxyChoice::Keep, "Keep it as it is");
    }
    let direct_label = if off { "Connect directly (as now)" } else { "Connect directly" };
    let mut direct = *choice == ProxyChoice::Direct || (off && *choice == ProxyChoice::Keep);
    if ui.radio(direct, direct_label).clicked() {
        *choice = if off { ProxyChoice::Keep } else { ProxyChoice::Direct };
        direct = true;
    }
    let custom_label = if off { "Use a SOCKS5 proxy" } else { "Use a different proxy" };
    let is_custom = matches!(choice, ProxyChoice::Custom(_));
    if ui.radio(is_custom && !direct, custom_label).clicked() && !is_custom {
        *choice = ProxyChoice::Custom(String::new());
    }
    if let ProxyChoice::Custom(raw) = choice {
        // A typed address can carry a name and password.
        if !raw.is_empty() {
            crate::screen_secrets::mark(ui.ctx(), crate::screen_secrets::ScreenSecret::ProxyWindow);
        }
        ui.indent("setup_proxy_field", |ui| {
            ui.add(
                egui::TextEdit::singleline(raw)
                    .hint_text("socks5h://127.0.0.1:1080")
                    .desired_width(320.0),
            );
        });
    }
    if let Some(err) = session.proxy_error() {
        let shown = if matches!(&session.values.proxy, ProxyChoice::Custom(r) if r.trim().is_empty()) {
            "Type the proxy address, or pick another choice.".to_owned()
        } else {
            err
        };
        ui.label(RichText::new(shown).size(Type::BODY - 1.0).color(Palette::DANGER));
    }
    note(
        ui,
        "A change takes effect the next time BeastQuest starts. Settings > Proxy can check which address the world sees.",
    );
}

fn page_ai_control(ui: &mut egui::Ui, session: &mut SetupSession, store: &dyn SetupStore) {
    body(
        ui,
        &format!("Programs you run on {THIS_COMPUTER} (beastquest-cli, an AI agent, the C# script helper) can read the game state and play for you. It listens on a private file socket only, never on the network. It never sees a password. It can log a tab back in, but only on the character that tab played last."),
    );
    match &mut session.values.ai_control {
        Some(on) => {
            theme::checkbox(ui, on, "Let AI agents and script helpers control BeastQuest");
            if !*on && session.found.ai_control == Some(true) {
                let connected = store.connected();
                if connected > 0 {
                    let text = if connected == 1 {
                        "1 program is connected now. Turning this off disconnects it, which stops a running script.".to_owned()
                    } else {
                        format!("{connected} programs are connected now. Turning this off disconnects them, which stops a running script.")
                    };
                    ui.label(
                        RichText::new(text)
                        .size(Type::BODY - 1.0)
                        .color(Palette::WARNING),
                    );
                }
            }
            note(ui, "You can change this any time in Settings > AI Control.");
        }
        None => note(ui, "AI Control is not part of this build."),
    }
}

fn page_scripts(ui: &mut egui::Ui, session: &SetupSession) {
    body(
        ui,
        "Ready-made scripts and your own live in this folder. Open Farm in the sidebar to search, read and run them.",
    );
    let root = &session.found.library_root;
    egui::Frame::new()
        .fill(Palette::BG_INPUT)
        .corner_radius(CornerRadius::same(Radius::CONTROL))
        .inner_margin(crate::theme::Pad::ROW)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(root.shown().to_string())
                        .monospace()
                        .size(Type::MONO - 1.0)
                        .color(Palette::TEXT_PRIMARY),
                )
                .wrap(),
            );
        });
    if session.found.library_exists {
        if ui
            .button("Show in Finder")
            .on_hover_text("Open this folder in Finder")
            .clicked()
        {
            reveal(root);
        }
    } else {
        note(ui, "This folder does not exist yet. Farm creates it when you add or download scripts.");
    }
    note(ui, "This location is fixed in this version.");
}

/// Opens `dir` in the system file manager, through the privacy module (the one place that may
/// start a program).
fn reveal(dir: &std::path::Path) {
    grimlite_bot::privacy::reveal_dir(dir);
}

fn page_look(ui: &mut egui::Ui, session: &mut SetupSession) {
    ui.label(RichText::new("Sidebar").strong().color(Palette::TEXT_MUTED));
    let v = &mut session.values;
    ui.radio_value(&mut v.sidebar_collapsed, false, "Names and icons");
    ui.radio_value(&mut v.sidebar_collapsed, true, "Icons only");
    ui.add_space(Space::XS);
    ui.label(RichText::new("Tools open").strong().color(Palette::TEXT_MUTED));
    if session.found.tools == ToolsChoice::Mixed {
        ui.radio_value(&mut v.tools, ToolsChoice::Mixed, "Keep each tool as it is now");
    }
    ui.radio_value(&mut v.tools, ToolsChoice::Docked, "Beside the game");
    ui.radio_value(&mut v.tools, ToolsChoice::Floating, "As floating windows");
    note(
        ui,
        "Each tool's header has a button to pop it out or dock it again, and it remembers your choice.",
    );
}

fn page_finish(ui: &mut egui::Ui, session: &mut SetupSession, changes: &Result<Vec<Change>, String>) {
    match changes {
        Ok(list) if list.is_empty() => {
            body(ui, "Nothing changed. Press Done to close.");
        }
        Ok(list) => {
            body(ui, "Save will change:");
            for c in list {
                ui.label(RichText::new(format!("\u{2022}  {}", c.describe())).color(Palette::TEXT_PRIMARY));
            }
        }
        Err(e) => {
            ui.label(RichText::new(e).color(Palette::DANGER));
        }
    }
    ui.add_space(Space::XS);
    theme::checkbox(ui, &mut session.values.tour_now, "Show me around when this closes");
    theme::checkbox(
        ui,
        &mut session.values.tour_next_start,
        "Show the tour next time BeastQuest starts",
    );
    if let Some(e) = &session.error {
        ui.label(RichText::new(format!("Could not save: {e}")).color(Palette::DANGER));
    }
}

/// The Help menu's own entries: both flows and the next-start switch. Used by the sidebar's
/// Help menu and Settings > Game Options.
pub fn entry_points(ui: &mut egui::Ui) {
    entry_buttons(ui);
    tour_next_toggle(ui, |ui, on, label| theme::checkbox(ui, on, label));
}

/// The tour, course and setup buttons from [`entry_points`].
pub fn entry_buttons(ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if ui
        .button("Take the tour")
        .on_hover_text("Pick a quick look around or the hands-on course, worded for you")
        .clicked()
    {
        request(&ctx, Flow::Tour);
        ui.close();
    }
    let course_label = match super::course::resume_title() {
        Some(title) => format!("Resume the course: {title}"),
        None => "Hands-on course".to_owned(),
    };
    if ui
        .button(course_label)
        .on_hover_text("Chapters you do in the real app, with checklists that tick themselves")
        .clicked()
    {
        request(&ctx, Flow::Course(None));
        ui.close();
    }
    if ui
        .button("Set up BeastQuest again")
        .on_hover_text("Proxy, AI Control, scripts folder and layout, filled in with what you use now")
        .clicked()
    {
        request(&ctx, Flow::Setup);
        ui.close();
    }
}

/// The "show the tour next time" checkbox from [`entry_points`], drawn by `draw` so the Settings
/// menu can line it up with its other rows.
pub fn tour_next_toggle(
    ui: &mut egui::Ui,
    draw: impl FnOnce(&mut egui::Ui, &mut bool, &str) -> egui::Response,
) {
    let mut next = layout::store().state().tour_next_start;
    if draw(ui, &mut next, "Show the tour next time BeastQuest starts").changed() {
        layout::store().update(|s| s.tour_next_start = next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::layout::LayoutStore;
    use std::collections::BTreeMap;

    /// The real file formats in a folder of its own: `proxy.txt` through the app's proxy code,
    /// `beastquest-control.txt` through the control settings code, `layout.json` through the
    /// layout store.
    struct FolderStore {
        dir: PathBuf,
        layout: LayoutStore,
        writes: usize,
    }

    impl FolderStore {
        fn new(tag: &str, first_run: bool) -> Self {
            let dir = std::env::temp_dir().join(format!("bq-setup-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            if !first_run {
                std::fs::write(dir.join("proxy.txt"), "socks5h://127.0.0.1:25345\n").unwrap();
                std::fs::write(dir.join("beastquest-control.txt"), "enabled=true\n").unwrap();
            }
            let (layout, _) = LayoutStore::load(&dir, !first_run);
            Self {
                dir,
                layout,
                writes: 0,
            }
        }

        fn reopen(&mut self) {
            self.layout = LayoutStore::load(&self.dir, true).0;
        }

        fn control_path(&self) -> PathBuf {
            self.dir.join("beastquest-control.txt")
        }

        /// Every file in the folder and its bytes.
        fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
            std::fs::read_dir(&self.dir)
                .unwrap()
                .filter_map(Result::ok)
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        std::fs::read(e.path()).unwrap(),
                    )
                })
                .collect()
        }
    }

    impl Drop for FolderStore {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl SetupStore for FolderStore {
        fn proxy(&self) -> ProxyNow {
            proxy_now(grimlite_bot::privacy::saved_proxy_at(&self.dir.join("proxy.txt")))
        }

        fn save_proxy(&mut self, url: Option<&str>) -> Result<(), String> {
            // Saving a proxy also records it in the shared privacy settings, which the pictures
            // read; wait for them so a picture never sees a half-run test.
            let _pictures = crate::shell::snapshots::lock();
            self.writes += 1;
            let parsed = url.map(grimlite_bot::privacy::parse_proxy).transpose()?;
            grimlite_bot::privacy::save_proxy_at(&self.dir.join("proxy.txt"), parsed.as_ref())
                .map_err(|e| e.to_string())
        }

        fn ai_control(&self) -> Option<bool> {
            Some(grimlite_bot::control::ControlSettings::load(&self.control_path()).enabled)
        }

        fn set_ai_control(&mut self, on: bool) -> Result<(), String> {
            self.writes += 1;
            grimlite_bot::control::ControlSettings { enabled: on }.save(&self.control_path())
        }

        fn connected(&self) -> usize {
            0
        }

        fn layout(&self) -> LayoutState {
            self.layout.state().clone()
        }

        fn update_layout(&mut self, f: &mut dyn FnMut(&mut LayoutState)) {
            if self.layout.update(f) {
                self.writes += 1;
            }
        }

        fn library_root(&self) -> PathBuf {
            self.dir.join("Scripts")
        }
    }

    fn walk_to_finish(s: &mut SetupSession) {
        while s.page != Page::Finish {
            let before = s.page;
            s.next();
            assert_ne!(s.page, before, "stuck on {before:?}");
        }
    }

    #[test]
    fn rerun_with_nothing_changed_leaves_every_settings_file_byte_identical() {
        let mut store = FolderStore::new("rerun", false);
        store.layout.update(|s| {
            s.tour_seen = layout::TOUR_VERSION;
            s.floating.insert("grimlite_logs".into());
            s.dock_widths.insert("grimlite_bot_manager".into(), 512.0);
        });
        let before = store.snapshot();
        assert_eq!(before.len(), 3, "{:?}", before.keys());
        store.writes = 0;

        let mut s = SetupSession::open(&store, false);
        walk_to_finish(&mut s);
        assert_eq!(s.changes().unwrap(), Vec::new());
        let ended = s.save(&mut store).unwrap();
        assert_eq!(
            ended,
            Ended::Saved {
                changes: vec![],
                tour_now: false
            }
        );
        assert_eq!(store.writes, 0);
        assert_eq!(store.snapshot(), before, "no file changed or appeared");
    }

    #[test]
    fn rerun_shows_what_is_in_use_and_saves_only_what_changed() {
        let mut store = FolderStore::new("partial", false);
        store.writes = 0;
        let mut s = SetupSession::open(&store, false);
        assert_eq!(
            s.found.proxy,
            ProxyNow::On {
                shown: "socks5h://127.0.0.1:25345".into(),
                url: "socks5h://127.0.0.1:25345".into()
            }
        );
        assert_eq!(s.values.ai_control, Some(true), "opens on what is saved");
        // Typing the same proxy again is not a change.
        s.values.proxy = ProxyChoice::Custom("socks5://127.0.0.1:25345".into());
        assert_eq!(s.changes().unwrap(), Vec::new());
        s.values.sidebar_collapsed = true;
        let proxy_before = std::fs::read(store.dir.join("proxy.txt")).unwrap();
        let control_before = std::fs::read(store.control_path()).unwrap();
        walk_to_finish(&mut s);
        s.save(&mut store).unwrap();
        assert_eq!(store.writes, 1, "only the layout was written");
        assert!(store.layout().sidebar_collapsed);
        assert_eq!(std::fs::read(store.dir.join("proxy.txt")).unwrap(), proxy_before);
        assert_eq!(std::fs::read(store.control_path()).unwrap(), control_before);
    }

    #[test]
    fn cancel_at_any_step_after_changing_everything_changes_nothing() {
        for stop_at in PAGES {
            let mut store = FolderStore::new(&format!("cancel-{stop_at:?}"), false);
            store.layout.update(|s| s.tour_seen = layout::TOUR_VERSION);
            store.writes = 0;
            let before = store.snapshot();
            let mut s = SetupSession::open(&store, false);
            s.values.proxy = ProxyChoice::Direct;
            s.values.ai_control = Some(false);
            s.values.sidebar_collapsed = true;
            s.values.tools = ToolsChoice::Floating;
            s.values.tour_next_start = true;
            s.values.tour_now = true;
            while s.page != stop_at {
                s.next();
            }
            assert_eq!(s.cancel(&mut store), Ended::Cancelled { tour_now: false });
            assert_eq!(store.writes, 0, "cancel at {stop_at:?}");
            assert_eq!(store.snapshot(), before, "cancel at {stop_at:?}");
        }
    }

    #[test]
    fn a_bad_proxy_holds_the_connection_page_and_blocks_save() {
        let store = FolderStore::new("badproxy", false);
        let mut s = SetupSession::open(&store, false);
        s.next();
        assert_eq!(s.page, Page::Connection);
        s.values.proxy = ProxyChoice::Custom("http://10.0.0.1:8080".into());
        assert!(s.proxy_error().is_some());
        s.next();
        assert_eq!(s.page, Page::Connection, "Next waits for a usable address");
        assert!(s.changes().is_err());
        s.values.proxy = ProxyChoice::Custom("socks5://10.0.0.1:1080".into());
        s.next();
        assert_eq!(s.page, Page::AiControl);
        assert_eq!(
            s.changes().unwrap(),
            vec![Change::Proxy(Some("socks5h://10.0.0.1:1080".into()))]
        );
    }

    #[test]
    fn first_run_records_seen_either_way_and_stays_seen_after_a_restart() {
        // Save, with changes.
        let mut store = FolderStore::new("first-save", true);
        assert!(store.layout().setup_due());
        let mut s = SetupSession::open(&store, true);
        assert_eq!(s.values.proxy, ProxyChoice::Keep);
        assert!(s.values.tour_now, "a new install is offered the tour next");
        s.values.proxy = ProxyChoice::Custom("socks5h://127.0.0.1:9050".into());
        s.values.ai_control = Some(true);
        walk_to_finish(&mut s);
        s.save(&mut store).unwrap();
        store.reopen();
        assert!(!store.layout().setup_due());
        assert_eq!(
            std::fs::read_to_string(store.dir.join("proxy.txt")).unwrap(),
            "socks5h://127.0.0.1:9050\n"
        );
        assert_eq!(
            std::fs::read_to_string(store.control_path()).unwrap(),
            "enabled=true\n"
        );

        // Cancel: only the seen flag.
        let mut store = FolderStore::new("first-cancel", true);
        let s = SetupSession::open(&store, true);
        assert_eq!(s.cancel(&mut store), Ended::Cancelled { tour_now: true });
        store.reopen();
        assert!(!store.layout().setup_due());
        assert!(!store.dir.join("proxy.txt").exists());
        assert!(!store.control_path().exists());

        // The entry points still open it after that restart, filled in from the files.
        let again = SetupSession::open(&store, false);
        assert!(!again.first_run);
        assert_eq!(again.values.ai_control, Some(false));
    }

    #[test]
    fn tools_choice_reads_and_writes_every_tool() {
        let mut store = FolderStore::new("tools", false);
        let mut s = SetupSession::open(&store, false);
        assert_eq!(s.values.tools, ToolsChoice::Docked);
        s.values.tools = ToolsChoice::Floating;
        s.save(&mut store).unwrap();
        assert_eq!(tools_now(&store.layout().floating), ToolsChoice::Floating);
        store.layout.update(|s| {
            s.floating.remove("grimlite_logs");
        });
        let s = SetupSession::open(&store, false);
        assert_eq!(s.values.tools, ToolsChoice::Mixed, "a mix is kept unless changed");
        assert_eq!(s.changes().unwrap(), Vec::new());
    }

    #[test]
    fn requests_start_when_idle_and_ask_first_while_something_runs() {
        let ctx = Context::default();
        let mut store = FolderStore::new("requests", false);
        let run = |ctx: &Context, store: &mut FolderStore, busy: Busy| {
            ctx.run_ui(Default::default(), |ui| {
                show(ui.ctx(), store, &move || busy, false);
                tour::show(ui.ctx(), false);
            }).textures_delta.clear();
        };
        let state = |ctx: &Context| ctx.data(|d| d.get_temp::<State>(state_id())).unwrap_or_default();

        // Seen flags do not matter: both open from the entry points.
        store.layout.update(|s| {
            s.tour_seen = layout::TOUR_VERSION;
            s.setup_seen = SETUP_VERSION;
        });
        request(&ctx, Flow::Setup);
        run(&ctx, &mut store, Busy::default());
        assert!(state(&ctx).setup.is_some());
        assert!(covers_window(&ctx));
        // Esc cancels with nothing written.
        store.writes = 0;
        ctx.run_ui(Default::default(), |ui| {
            show(ui.ctx(), &mut store, &Busy::default, true);
        }).textures_delta.clear();
        assert!(state(&ctx).setup.is_none());
        assert_eq!(store.writes, 0);

        // A running bot: asked first, nothing opens, and Wait starts it once the bot stops.
        let running = Busy {
            bot: true,
            scripts: 0,
        };
        request(&ctx, Flow::Tour);
        run(&ctx, &mut store, running);
        assert!(state(&ctx).asking.is_some());
        assert!(!tour::is_running(&ctx));
        ctx.data_mut(|d| {
            let s = d.get_temp_mut_or_default::<State>(state_id());
            s.waiting = s.asking.take();
        });
        run(&ctx, &mut store, running);
        assert!(!tour::is_running(&ctx), "still waiting");
        run(&ctx, &mut store, Busy::default());
        assert!(tour::is_running(&ctx), "started once the bot stopped");
        assert!(state(&ctx).idle());
    }

    #[test]
    fn never_opens_by_itself_over_a_running_bot_and_the_course_waits_its_turn() {
        let _g = crate::shell::snapshots::lock();
        let ctx = Context::default();
        let mut store = FolderStore::new("unattended", false);
        let running = Busy { bot: true, scripts: 0 };
        let run = |ctx: &Context, store: &mut FolderStore, busy: Busy| {
            ctx.run_ui(Default::default(), |ui| {
                show(ui.ctx(), store, &move || busy, false);
            }).textures_delta.clear();
        };
        // At launch with a bot running nobody is watching: nothing opens and nothing asks, and
        // the tour stays due for the next launch.
        request_inner(&ctx, Flow::Tour, true);
        run(&ctx, &mut store, running);
        assert!(!tour::is_running(&ctx));
        let s = ctx.data(|d| d.get_temp::<State>(state_id())).unwrap_or_default();
        assert!(s.idle(), "no prompt over an unattended run");

        // Asked for by hand: the course asks first too, then opens at the named chapter.
        super::super::course::close(&ctx);
        request(&ctx, Flow::Course(Some("drops")));
        run(&ctx, &mut store, running);
        assert!(!super::super::course::is_open(&ctx));
        assert!(ctx.data(|d| d.get_temp::<State>(state_id())).unwrap_or_default().asking.is_some());
        ctx.data_mut(|d| d.get_temp_mut_or_default::<State>(state_id()).asking = None);
        request(&ctx, Flow::Course(Some("drops")));
        run(&ctx, &mut store, Busy::default());
        assert!(super::super::course::is_open(&ctx));
        assert_eq!(layout::store().state().course.current.as_deref(), Some("drops"));
        super::super::course::close(&ctx);
        crate::shell::snapshots::reset_layout();
    }

    /// Every string literal in this file above the tests.
    fn literals() -> Vec<String> {
        let src = include_str!("onboarding.rs");
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap();
        let mut out = Vec::new();
        let mut rest = code;
        while let Some(start) = rest.find('"') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('"') else { break };
            out.push(after[..end].to_owned());
            rest = &after[end + 1..];
        }
        out
    }

    #[test]
    fn setup_text_uses_plain_words() {
        let texts = literals();
        assert!(texts.len() > 40, "found the text");
        for t in texts {
            assert!(!t.contains('\u{2014}'), "em dash: {t}");
            let l = t.to_ascii_lowercase();
            assert!(!l.contains("grimoire") && !l.contains("grimlite"), "{t}");
        }
    }
}
