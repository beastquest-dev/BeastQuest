//! Discord: "Join our Discord" and "Request a script" in Help, and the window for alerts to a
//! channel of the owner's own. The rules for what is sent are in `grimlite_bot::alerts`; the
//! request window sends nothing: it copies the text and opens an invite.

use crate::screen_secrets::ScreenSecret;
use crate::show_detached_window_sized;
use crate::theme::{self, Palette, Space};
use egui::{Context, Id, OpenUrl, RichText, ScrollArea, TextEdit, Ui};
use grimlite_bot::Bot;
use grimlite_bot::alerts::{self, Home, Kept, ScriptRequest, View};
use grimlite_bot::engine::run_record::Scrubber;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Alerts,
    Request,
}

#[derive(Clone)]
struct SharedHome(Arc<Home>);

/// The invites in force: the ones built into the app, or a test's.
#[derive(Clone, Copy, Default)]
struct Invites {
    general: Option<&'static str>,
    requests: Option<&'static str>,
}

fn invites(ctx: &Context) -> Invites {
    ctx.data(|d| d.get_temp(Id::new("beastquest_discord_invites")))
        .unwrap_or_else(|| Invites { general: alerts::invite(), requests: alerts::requests_invite() })
}

fn request_id() -> Id {
    Id::new("beastquest_discord_requested")
}

/// Hands every tab's window the app's one sender. Without it the alerts window is not offered.
pub fn share(ctx: &Context, home: &Arc<Home>) {
    ctx.data_mut(|d| d.insert_temp(Id::new("beastquest_discord_home"), SharedHome(home.clone())));
}

fn home(ctx: &Context) -> Option<Arc<Home>> {
    ctx.data(|d| d.get_temp::<SharedHome>(Id::new("beastquest_discord_home"))).map(|h| h.0)
}

fn open(ctx: &Context, page: Page) {
    ctx.data_mut(|d| d.insert_temp(request_id(), page));
    ctx.request_repaint();
}

/// The Help items. Each is hidden while its invite is not set.
pub fn help_items(ui: &mut Ui) {
    let invites = invites(ui.ctx());
    if let Some(invite) = invites.general
        && ui.button("Join our Discord").on_hover_text("Opens the invite in your browser").clicked()
    {
        ui.ctx().open_url(OpenUrl::new_tab(invite));
        ui.close();
    }
    if invites.requests.is_some()
        && ui.button("Request a script").on_hover_text("Write a request to post in our Discord").clicked()
    {
        open(ui.ctx(), Page::Request);
        ui.close();
    }
}

/// Whether [`tools_item`] has something to show.
pub fn has_alerts(ctx: &Context) -> bool {
    home(ctx).is_some()
}

pub fn tools_item(ui: &mut Ui) {
    if ui
        .button("Discord alerts")
        .on_hover_text("Get told in your own Discord channel when a bot stops, stalls or finishes")
        .clicked()
    {
        open(ui.ctx(), Page::Alerts);
        ui.close();
    }
}

pub struct DiscordWindow {
    bot: Arc<Bot>,
    alerts_open: bool,
    request_open: bool,
    /// The address being typed. Emptied as soon as it is used or the window closes.
    typed: String,
    replacing: bool,
    /// The item names as typed, so a comma can be typed after one.
    drops: Option<String>,
    problem: Option<&'static str>,
    request: ScriptRequest,
    request_problem: Option<&'static str>,
    copied: bool,
}

impl DiscordWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            bot,
            alerts_open: false,
            request_open: false,
            typed: String::new(),
            replacing: false,
            drops: None,
            problem: None,
            request: ScriptRequest::default(),
            request_problem: None,
            copied: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.alerts_open || self.request_open
    }

    pub fn show(&mut self, ctx: &Context) {
        match ctx.data_mut(|d| d.remove_temp::<Page>(request_id())) {
            Some(Page::Alerts) => self.alerts_open = true,
            Some(Page::Request) => self.request_open = true,
            None => {}
        }
        if self.alerts_open {
            self.show_alerts(ctx);
        }
        if !self.alerts_open {
            self.typed.clear();
            self.replacing = false;
            self.drops = None;
            self.problem = None;
        }
        if self.request_open {
            self.show_request(ctx);
        }
    }

    fn show_alerts(&mut self, ctx: &Context) {
        let Some(home) = home(ctx) else {
            self.alerts_open = false;
            return;
        };
        // Shows that an address is kept, also while alerts are off.
        home.look();
        let mut open = true;
        show_detached_window_sized(
            ctx,
            "beastquest_discord_alerts",
            "Discord alerts",
            [440.0, 640.0],
            Some([360.0, 320.0]),
            &mut open,
            |ui| {
                ScrollArea::vertical().id_salt("beastquest_discord_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    self.alerts_body(ui, &home);
                });
            },
        );
        self.alerts_open = open;
        // The sending goes on without a click here.
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    fn alerts_body(&mut self, ui: &mut Ui, home: &Arc<Home>) {
        let before = home.settings();
        let mut s = before.clone();
        let view = home.view();

        theme::card(ui, "Where alerts go", |ui| {
            theme::checkbox(ui, &mut s.on, "Send alerts to my Discord channel");
            self.address_row(ui, home, &view);
            state_lines(ui, home, &view, s.on);
            if let Some(problem) = self.problem {
                ui.label(RichText::new(problem).color(Palette::DANGER));
            }
            muted(
                ui,
                if home.can_keep() && cfg!(target_os = "linux") {
                    "Use a webhook from a channel you own. It is kept in your desktop's keyring and never shown in full."
                } else if home.can_keep() {
                    "Use a webhook from a channel you own. It is kept in your Mac's Keychain and never shown in full."
                } else {
                    "Use a webhook from a channel you own. On this system it is kept only until BeastQuest quits, \
                     and never shown in full."
                },
            );
        });
        ui.add_space(Space::SM);

        theme::card(ui, "Tell me when", |ui| {
            ui.columns(2, |c| {
                theme::checkbox(&mut c[0], &mut s.stopped, "Stopped or failed");
                theme::checkbox(&mut c[1], &mut s.stalled, "Stalled");
                theme::checkbox(&mut c[0], &mut s.relogin, "Logged in again");
                theme::checkbox(&mut c[1], &mut s.finished, "Finished");
                theme::checkbox(&mut c[0], &mut s.goals, "Quest or rank goal reached");
                theme::checkbox(&mut c[1], &mut s.drops, "Chosen drops");
            });
            ui.horizontal(|ui| {
                ui.label("Drops");
                let text = self.drops.get_or_insert_with(|| before.drop_names.join(", "));
                let width = (ui.available_width() - Space::SM).max(120.0);
                if theme::text_input(ui, text, "Item names, separated by commas", width).changed() {
                    s.drop_names = alerts::names_from(text);
                }
            });
            muted(ui, "A run you stop yourself sends no alert. C# scripts send no goal alerts, only the end of the run.");
        });
        ui.add_space(Space::SM);

        theme::card(ui, "Live status", |ui| {
            theme::checkbox(ui, &mut s.live_status, "Keep one status message per run up to date");
            muted(ui, "Script, time, kills, drops and state. The same message is edited, so the channel stays quiet.");
        });
        ui.add_space(Space::SM);

        theme::card(ui, "Names to include", |ui| {
            ui.horizontal(|ui| {
                theme::checkbox(ui, &mut s.show_character, "Character");
                theme::checkbox(ui, &mut s.show_account, "Account");
                theme::checkbox(ui, &mut s.show_server, "Server");
            });
            muted(ui, "Off means the name is cut from every message. Your character name is also your login name. \
                 Account is the tab's number, such as Account 2.");
        });
        ui.add_space(Space::SM);

        muted(ui, "Messages never ping anyone.");
        if !view.notes.is_empty() {
            ui.add_space(Space::SM);
            theme::card(ui, "Lately", |ui| {
                for note in view.notes.iter().rev().take(5) {
                    ui.label(note);
                }
            });
        }
        if s != before {
            home.change_settings(s);
        }
    }

    fn address_row(&mut self, ui: &mut Ui, home: &Arc<Home>, view: &View) {
        if let Some(masked) = view.webhook.as_ref().filter(|_| !self.replacing) {
            ui.horizontal(|ui| {
                ui.label("Webhook");
                // A copy: what is typed here goes nowhere.
                let width = (ui.available_width() - 90.0).max(120.0);
                theme::text_input(ui, &mut masked.clone(), "", width);
                if ui.button("Replace").on_hover_text("Paste another webhook address").clicked() {
                    self.replacing = true;
                }
            });
            ui.horizontal(|ui| {
                let can = !view.testing && view.stopped_by_discord.is_none();
                let test = ui.add_enabled(can, egui::Button::new("Send a test"));
                if test.on_hover_text("Sends one message to your channel").clicked() {
                    self.problem = home.send_test().err();
                }
                if ui.button("Remove").on_hover_text("Forget this address. No more alerts are sent").clicked() {
                    home.remove_webhook();
                    self.problem = None;
                }
                if view.testing {
                    ui.label(RichText::new("Sending...").color(Palette::TEXT_MUTED));
                } else if view.tested {
                    ui.label(RichText::new("Test sent").color(Palette::SUCCESS));
                }
            });
            return;
        }
        if !self.typed.is_empty() {
            // Drawn as dots, and still no picture of the window while it is there.
            crate::screen_secrets::mark(ui.ctx(), ScreenSecret::Token);
        }
        let mut save = false;
        ui.horizontal(|ui| {
            ui.label("Webhook");
            let width = (ui.available_width() - 150.0).max(120.0);
            // Dots from the first letter: it works like a password.
            let field = ui.add(
                TextEdit::singleline(&mut self.typed)
                    .password(true)
                    .hint_text(RichText::new("Paste the webhook address").color(Palette::TEXT_MUTED))
                    .desired_width(width),
            );
            save |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            save |= ui.add_enabled(!self.typed.trim().is_empty(), egui::Button::new("Save")).clicked();
            if self.replacing && ui.button("Cancel").clicked() {
                self.replacing = false;
                self.typed.clear();
                self.problem = None;
            }
        });
        if save && !self.typed.trim().is_empty() {
            match home.set_webhook(&self.typed) {
                Ok(()) => {
                    self.replacing = false;
                    self.problem = None;
                }
                Err(why) => self.problem = Some(why),
            }
            self.typed.clear();
        }
    }

    fn show_request(&mut self, ctx: &Context) {
        let Some(invite) = invites(ctx).requests else {
            self.request_open = false;
            return;
        };
        let mut open = true;
        let mut close = false;
        show_detached_window_sized(
            ctx,
            "beastquest_script_request",
            "Request a script",
            [400.0, 440.0],
            Some([340.0, 320.0]),
            &mut open,
            |ui| {
                ScrollArea::vertical().id_salt("beastquest_request_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    close |= self.request_body(ui, invite);
                });
            },
        );
        self.request_open = open && !close;
        if !self.request_open {
            self.request = ScriptRequest::default();
            self.request_problem = None;
            self.copied = false;
        }
    }

    /// Answers whether the window should close.
    fn request_body(&mut self, ui: &mut Ui, invite: &str) -> bool {
        let width = ui.available_width() - Space::SM;
        ui.label("Name");
        theme::text_input(ui, &mut self.request.name, "", width);
        ui.label("What it should do");
        theme::multiline_input(ui, &mut self.request.what, "", width, 5);
        ui.label("Link (optional)");
        theme::text_input(ui, &mut self.request.link, "Wiki page or forum post", width);
        ui.add_space(Space::SM);
        muted(
            ui,
            "Copies the text and opens our requests channel. You paste it and press send there. \
             BeastQuest sends nothing itself.",
        );
        if let Some(problem) = self.request_problem {
            ui.label(RichText::new(problem).color(Palette::DANGER));
        }
        ui.add_space(Space::SM);
        let mut close = false;
        ui.horizontal(|ui| {
            if theme::primary_button(ui, "Copy and open Discord", [180.0, Space::CONTROL_H]).clicked() {
                match self.request.text(&Scrubber::for_bot(&self.bot)) {
                    Ok(text) => {
                        ui.ctx().copy_text(text);
                        ui.ctx().open_url(OpenUrl::new_tab(invite));
                        self.request_problem = None;
                        self.copied = true;
                    }
                    Err(why) => {
                        self.request_problem = Some(why);
                        self.copied = false;
                    }
                }
            }
            close = ui.button("Cancel").clicked();
            if self.copied {
                ui.label(RichText::new("Copied").color(Palette::TEXT_MUTED));
            }
        });
        close
    }
}

/// What the owner should know about the address and the connection now.
fn state_lines(ui: &mut Ui, home: &Home, view: &View, on: bool) {
    let mut warn = |text: String| {
        ui.label(RichText::new(text).color(Palette::WARNING));
    };
    if let Some(gone) = &view.stopped_by_discord {
        warn(gone.clone());
    } else if on && view.webhook.is_none() && home.kept() != Kept::Working {
        warn("No alerts are sent until you add a webhook.".into());
    }
    if let Kept::Failed(why) = home.kept() {
        warn(format!("{}: {why}. The address is not saved for the next launch.", home.store()));
    }
    if home.unsaved() {
        warn("Your choices could not be saved. They last until BeastQuest quits.".into());
    }
    if view.route_down {
        warn("Alerts are waiting for the connection check.".into());
    }
    if let Some(wait) = view.wait {
        warn(format!("Discord asked BeastQuest to wait {} s.", wait.as_secs_f64().ceil()));
    }
}

fn muted(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(Palette::TEXT_MUTED));
}

#[cfg(test)]
mod tests {
    use super::*;
    use grimlite_bot::alerts::AlertSettings;
    use crate::shell::snapshots::{Fixture, MINIMUM, NORMAL, Shot, drawn_text, lock, reset_layout};

    const SECRET: &str = "FAKEfakeTOKENtoken_-0123456789012345678901234567890123456789ABCDEFGH";

    fn at(s: &Shot, label: &str) -> egui::Pos2 {
        let shapes = &s.last_output().shapes;
        let found = shapes.iter().find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
            _ => None,
        });
        found.unwrap_or_else(|| panic!("no {label:?} in {:?}", drawn_text(s.last_output())))
    }

    fn click_at(s: &mut Shot, at: egui::Pos2) -> egui::PlatformOutput {
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        s.pass(vec![egui::Event::PointerMoved(at)]);
        s.pass(vec![press(true)]);
        s.pass(vec![press(false)]);
        let out = s.last_output().platform_output.clone();
        s.passes(2);
        out
    }

    fn click(s: &mut Shot, label: &str) -> egui::PlatformOutput {
        let at = at(s, label);
        click_at(s, at)
    }

    fn says(s: &Shot, text: &str) -> bool {
        drawn_text(s.last_output()).iter().any(|t| t.contains(text))
    }

    /// Whether a pass refuses a picture for a token (marks are read in their own pass).
    fn marked(s: &mut Shot) -> bool {
        let ctx = s.ctx.clone();
        let mut seen = false;
        let window = &mut s.fixture.ui.tools.discord;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            window.show(ui.ctx());
            seen = crate::screen_secrets::shown(ui.ctx()).contains(&ScreenSecret::Token);
        })
        .textures_delta
        .clear();
        seen
    }

    fn set_invites(s: &Shot, general: Option<&'static str>, requests: Option<&'static str>) {
        s.ctx.data_mut(|d| d.insert_temp(Id::new("beastquest_discord_invites"), Invites { general, requests }));
    }

    fn open_settings_menu(s: &mut Shot) {
        click(s, "Settings");
    }

    fn a_home(name: &str) -> (Arc<Home>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("beastquest-discord-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Home::for_pictures(dir.join("alerts.json")), dir)
    }

    #[test]
    fn each_help_item_is_hidden_until_its_invite_is_set() {
        let _g = lock();
        for (general, requests) in [(None, None), (Some("https://discord.gg/madeup1"), None), (None, Some("https://discord.gg/madeup2"))] {
            reset_layout();
            let mut s = Shot::new(Fixture::new(false), NORMAL);
            set_invites(&s, general, requests);
            s.passes(2);
            open_settings_menu(&mut s);
            assert!(says(&s, "Report a problem"));
            assert_eq!(says(&s, "Join our Discord"), general.is_some());
            assert_eq!(says(&s, "Request a script"), requests.is_some());
            assert!(!says(&s, "Discord alerts"), "no sender, no window for it");
        }
        // As built now: both are set.
        reset_layout();
        let mut s = Shot::new(Fixture::new(false), NORMAL);
        s.passes(2);
        open_settings_menu(&mut s);
        assert!(says(&s, "Join our Discord") && says(&s, "Request a script"));
        reset_layout();
    }

    #[test]
    fn join_opens_the_invite_and_a_request_is_copied_and_not_sent() {
        let _g = lock();
        reset_layout();
        let mut s = Shot::new(Fixture::new(true), NORMAL);
        set_invites(&s, Some("https://discord.gg/madeup1"), Some("https://discord.gg/madeup2"));
        s.passes(2);
        let commands = |out: egui::PlatformOutput| {
            let (mut copied, mut opened) = (None, None);
            for c in out.commands {
                match c {
                    egui::OutputCommand::CopyText(t) => copied = Some(t),
                    egui::OutputCommand::OpenUrl(o) => opened = Some(o.url),
                    _ => {}
                }
            }
            (copied, opened)
        };
        open_settings_menu(&mut s);
        assert_eq!(commands(click(&mut s, "Join our Discord")), (None, Some("https://discord.gg/madeup1".into())));

        open(&s.ctx, Page::Request);
        s.passes(3);
        assert!(says(&s, "BeastQuest sends nothing itself"));
        assert_eq!(commands(click(&mut s, "Copy and open Discord")), (None, None), "nothing was written yet");
        assert!(says(&s, "Give the script a name."));
        s.fixture.ui.tools.discord.request =
            ScriptRequest { name: "Example farm".into(), what: "Farms it for Testhero.".into(), link: String::new() };
        let (copied, opened) = commands(click(&mut s, "Copy and open Discord"));
        let copied = copied.expect("copied");
        assert!(copied.starts_with("Script request: Example farm") && !copied.contains("Testhero"), "{copied}");
        assert_eq!(opened.as_deref(), Some("https://discord.gg/madeup2"));
        click(&mut s, "Cancel");
        assert!(!s.fixture.ui.tools.discord.is_open());
        assert_eq!(s.fixture.ui.tools.discord.request, ScriptRequest::default());
        reset_layout();
    }

    #[test]
    fn the_address_is_never_drawn_and_the_boxes_are_as_agreed() {
        let _g = lock();
        reset_layout();
        let (home, dir) = a_home("typed");
        let mut s = Shot::new(Fixture::new(true), egui::vec2(1280.0, 900.0));
        share(&s.ctx, &home);
        s.passes(2);
        open_settings_menu(&mut s);
        click(&mut s, "Discord alerts");
        s.passes(2);
        assert!(!home.settings().on && home.settings() == AlertSettings::default());
        assert!(says(&s, "Send alerts to my Discord channel") && says(&s, "Messages never ping anyone"));
        let address = format!("https://discord.com/api/webhooks/123456789012345678/{SECRET}");
        for (typed, taken) in [("https://example.com/hook/FAKEfake", false), (address.as_str(), true)] {
            s.fixture.ui.tools.discord.typed = typed.into();
            s.passes(2);
            assert!(!says(&s, "FAKEfake") && !says(&s, "https://"), "{:?}", drawn_text(s.last_output()));
            assert!(marked(&mut s), "no picture while it is typed");
            click(&mut s, "Save");
            assert!(!marked(&mut s));
            assert!(s.fixture.ui.tools.discord.typed.is_empty(), "it stays no longer than needed");
            assert!(!says(&s, "FAKEfake"));
            assert_eq!(home.view().webhook.is_some(), taken);
            assert_eq!(says(&s, "That isn't a Discord webhook address"), !taken);
        }
        assert!(says(&s, "discord.com/api/webhooks/\u{2022}"));
        click(&mut s, "Send alerts to my Discord channel");
        click(&mut s, "Character");
        assert!(home.settings().on && home.settings().show_character);
        click(&mut s, "Remove");
        assert_eq!(home.view().webhook, None);
        let _ = std::fs::remove_dir_all(dir);
        reset_layout();
    }

    /// With every item showing, the menu still ends inside the smallest window.
    #[test]
    fn the_settings_menu_fits_with_every_item() {
        let _g = lock();
        for size in [NORMAL, MINIMUM] {
            reset_layout();
            let (home, _) = a_home("menu");
            let mut s = Shot::new(Fixture::new(false), size);
            share(&s.ctx, &home);
            set_invites(&s, Some("https://discord.gg/madeup1"), Some("https://discord.gg/madeup2"));
            s.passes(2);
            click_at(&mut s, egui::pos2(28.0, size.y - 29.0));
            assert!(at(&s, "Hotkeys").y > 8.0 && at(&s, "About").y < size.y - 8.0, "{size:?}: {:?} {:?}", at(&s, "Hotkeys"), at(&s, "About"));
        }
        reset_layout();
    }

    #[test]
    fn closing_the_window_forgets_what_was_typed() {
        let _g = lock();
        reset_layout();
        let (home, dir) = a_home("closed");
        let mut s = Shot::new(Fixture::new(false), NORMAL);
        share(&s.ctx, &home);
        open(&s.ctx, Page::Alerts);
        s.passes(3);
        let w = &mut s.fixture.ui.tools.discord;
        w.typed = SECRET.into();
        w.alerts_open = false;
        s.passes(1);
        assert!(s.fixture.ui.tools.discord.typed.is_empty());
        let _ = std::fs::remove_dir_all(dir);
        reset_layout();
    }
}
