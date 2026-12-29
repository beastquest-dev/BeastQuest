//! "Report a problem" (About, and Help in the Settings menu): says what a report holds, collects
//! it only after a yes, shows all of it, then copies it and opens our Discord or the public issue
//! page. The app sends nothing: the player pastes the text, and what is copied is what is shown. What may be in it is decided in
//! `grimlite_bot::report`.

use crate::perf::{PerfView, memory_label};
use crate::theme::{self, Palette, Space};
use crate::{show_detached_window_sized, system};
use egui::{Context, Id, OpenUrl, RichText, ScrollArea, TextEdit, Ui};
use grimlite_bot::Bot;
use grimlite_bot::alerts;
use grimlite_bot::report::{self, Facts, on_off};
use grimlite_bot::script_library::skua;
use std::sync::Arc;

#[path = "save_logs.rs"]
pub mod save_logs;

/// The new-issue page, with nothing about the player or the report in the address.
pub const NEW_ISSUE_URL: &str = "https://github.com/beastquest-dev/BeastQuest/issues/new";

const COLLECTED: &[&str] = &[
    if cfg!(target_os = "linux") {
        "App version, Linux version, processor and memory size"
    } else {
        "App version, macOS version, chip and memory size"
    },
    "How much memory BeastQuest uses, and how many tabs are open",
    "Game options and performance settings",
    "Whether the C# helper and AI Control are on",
    "The last errors and warnings, with the details taken out",
];

const NEVER: &str = if cfg!(target_os = "linux") {
    "Never in it: account, character, guild or player names, passwords, chat, \
     server addresses, or folder names from your computer."
} else {
    "Never in it: account, character, guild or player names, passwords, chat, \
     server addresses, or folder names from your Mac."
};

pub struct ReportWindow {
    bot: Arc<Bot>,
    open: bool,
    /// The collected text; `None` until the player says yes.
    report: Option<String>,
    copied: bool,
    /// Our Discord's invite; without one only GitHub is offered.
    invite: Option<&'static str>,
    /// The last Save All Logs in this opening: where it went, or why it failed.
    saved: Option<Result<save_logs::Saved, String>>,
    /// Facts to show instead of this Mac's (pictures and tests).
    #[cfg(test)]
    pub(crate) fixture: Option<Facts>,
    #[cfg(test)]
    collect_now: bool,
    /// Opens at the smallest size (pictures and tests).
    #[cfg(test)]
    smallest: bool,
}

fn request_id() -> Id {
    Id::new("beastquest_report_requested")
}

fn tabs_id() -> Id {
    Id::new("beastquest_report_open_tabs")
}

/// Opens the window on the next pass, at its first question.
pub fn request(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(request_id(), true));
    ctx.request_repaint();
}

/// Tells the window how many account tabs are open (the shell knows, a tab's tools do not).
pub fn note_open_tabs(ctx: &Context, tabs: usize) {
    ctx.data_mut(|d| d.insert_temp(tabs_id(), tabs));
}

impl ReportWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            bot,
            open: false,
            report: None,
            copied: false,
            invite: alerts::invite(),
            saved: None,
            #[cfg(test)]
            fixture: None,
            #[cfg(test)]
            collect_now: false,
            #[cfg(test)]
            smallest: false,
        }
    }

    /// Says yes on the next pass (pictures).
    #[cfg(test)]
    pub(crate) fn collect_next_pass(&mut self) {
        self.collect_now = true;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// `perf` and `ai_control` are read only when the player asks for the report.
    pub fn show(&mut self, ctx: &Context, perf: impl Fn() -> Option<PerfView>, ai_control: impl Fn() -> Option<bool>) {
        if ctx.data_mut(|d| d.remove_temp::<bool>(request_id())).is_some() && !self.open {
            self.open = true;
            self.report = None;
            self.copied = false;
            self.saved = None;
        }
        if !self.open {
            return;
        }
        let mut open = true;
        let mut collect = false;
        let mut cancel = false;
        let mut save = false;
        let mut open_folder = false;
        let size = [400.0, 400.0];
        #[cfg(test)]
        let size = if self.smallest { [1.0, 1.0] } else { size };
        show_detached_window_sized(
            ctx,
            "beastquest_report",
            "Report a problem",
            size,
            Some([340.0, 300.0]),
            &mut open,
            |ui| match &self.report {
                // One scrolling page the size of the window, so Save all logs and its result
                // stay in reach however small the window or the screen is.
                None => {
                    ScrollArea::vertical().id_salt("beastquest_report_ask").auto_shrink([false, false]).show(ui, |ui| {
                        ask(ui, &mut collect, &mut cancel);
                        ui.add_space(Space::MD);
                        save_logs_entry(ui, self.saved.as_ref(), &mut save, &mut open_folder);
                    });
                }
                Some(text) => ready(ui, text, self.invite, &mut self.copied, &mut collect),
            },
        );
        #[cfg(test)]
        {
            collect |= std::mem::take(&mut self.collect_now);
        }
        if save {
            self.saved = Some(save_logs::save_now(&self.bot).map_err(|e| e.to_string()));
        }
        if open_folder && let Some(Ok(saved)) = &self.saved {
            grimlite_bot::privacy::reveal_dir(&saved.folder);
        }
        if collect {
            self.report = Some(report::build(&self.facts(ctx, perf(), ai_control()), &self.bot.logs.debug_lines()));
            self.copied = false;
        }
        self.open = open && !cancel;
        if !self.open {
            // The next time asks again.
            self.report = None;
        }
    }

    fn facts(&self, ctx: &Context, perf: Option<PerfView>, ai_control: Option<bool>) -> Facts {
        #[cfg(test)]
        if let Some(facts) = &self.fixture {
            return facts.clone();
        }
        Facts {
            app_memory_bytes: Some(system::process_memory_bytes()).filter(|b| *b > 0),
            open_tabs: ctx.data(|d| d.get_temp::<usize>(tabs_id())),
            game_options: report::game_options(&self.bot.options.get()),
            performance: perf.map(|view| performance_rows(&view)).unwrap_or_default(),
            helper_ready: skua::skua_runner_available(),
            helper_running: skua::cs_running(&self.bot),
            ai_control,
            ..Facts::from_system()
        }
    }
}

fn performance_rows(view: &PerfView) -> Vec<(&'static str, String)> {
    let s = &view.settings;
    vec![
        ("Memory limit", memory_label(view.memory_limit_mb)),
        ("Memory warning", memory_label(s.warn_mb)),
        ("Render scale", view.render.label().to_owned()),
        ("Frame rate cap", s.fps_cap.to_string()),
        ("Slow down in background", on_off(s.slow_in_background).to_owned()),
        ("Lag Killer preset", s.lag_preset.label().to_owned()),
    ]
}

/// The first page; the caller scrolls it.
fn ask(ui: &mut Ui, collect: &mut bool, cancel: &mut bool) {
    {
        ui.label("BeastQuest can write a short report for you to post. Nothing is collected until you say yes.");
        ui.add_space(Space::SM);
        theme::card(ui, "What it collects", |ui| {
            for line in COLLECTED {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("•").color(Palette::ACCENT_BRAND));
                    ui.label(*line);
                });
            }
        });
        ui.add_space(Space::SM);
        ui.label(NEVER);
        ui.add_space(Space::XS);
        ui.label(RichText::new("You see the whole report first. BeastQuest does not send it.").color(Palette::TEXT_MUTED));
        ui.add_space(Space::MD);
        ui.horizontal(|ui| {
            *collect |= theme::primary_button(ui, "Yes, make the report", [170.0, Space::CONTROL_H])
                .on_hover_text("Collects the things listed above and shows them to you")
                .clicked();
            *cancel |= ui.button("Cancel").on_hover_text("Close without collecting anything").clicked();
        });
    }
}

/// Save All Logs: every tab's logs into one new folder, then an offer to open it.
fn save_logs_entry(ui: &mut Ui, saved: Option<&Result<save_logs::Saved, String>>, save: &mut bool, open_folder: &mut bool) {
    theme::card(ui, "Save all logs", |ui| {
        ui.label(
            "Saves the Script and Debug logs of every tab, and this session's log, into one new folder. \
             Passwords, tokens and email addresses are cut. Character and account names stay in: \
             read the files before you share them.",
        );
        ui.add_space(Space::XS);
        ui.horizontal_wrapped(|ui| {
            *save |= ui
                .button("Save all logs")
                .on_hover_text("One file per tab, in a new folder named for the date and time")
                .clicked();
            match saved {
                Some(Ok(saved)) => {
                    ui.label(
                        RichText::new(format!(
                            "Saved {} to {}",
                            plural(saved.files.len(), "file"),
                            grimlite_bot::home_path::display_path(&saved.folder)
                        ))
                        .color(Palette::TEXT_MUTED),
                    );
                    *open_folder |= ui.button("Open folder").on_hover_text("Shows the folder in your file manager").clicked();
                }
                Some(Err(why)) => {
                    ui.label(RichText::new(format!("Couldn't save the logs: {why}")).color(Palette::DANGER));
                }
                None => {}
            }
        });
    });
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

/// Copies the report as shown, then opens `url` for the player to paste it.
fn copy_and_open(ui: &Ui, text: &str, url: &str, copied: &mut bool) {
    ui.ctx().copy_text(text.to_owned());
    ui.ctx().open_url(OpenUrl::new_tab(url));
    *copied = true;
}

fn ready(ui: &mut Ui, text: &str, invite: Option<&str>, copied: &mut bool, again: &mut bool) {
    ui.label("This is the whole report. Nothing has been sent.");
    ui.add_space(Space::XS);
    // Room for the line below the text, and three rows of buttons when the window is narrow.
    let text_h = (ui.available_height() - 116.0).max(110.0);
    ScrollArea::vertical()
        .id_salt("beastquest_report_text")
        .max_height(text_h)
        .min_scrolled_height(text_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // A `&str` buffer: it can be selected, never typed in.
            let mut shown = text;
            ui.add(TextEdit::multiline(&mut shown).code_editor().desired_width(f32::INFINITY));
        });
    ui.add_space(Space::XS);
    ui.label(match invite {
        Some(_) => "Paste it in #bug-reports. Take out any names first.",
        None => "You need a GitHub account. Paste the report into the new issue there.",
    });
    ui.add_space(Space::XS);
    ui.horizontal_wrapped(|ui| {
        if let Some(invite) = invite {
            if theme::primary_button(ui, "Copy report and open Discord", [210.0, Space::CONTROL_H])
                .on_hover_text("Copies the text above and opens our Discord in your browser")
                .clicked()
            {
                copy_and_open(ui, text, invite, copied);
            }
            if ui
                .button("Open GitHub instead")
                .on_hover_text("Copies the text above and opens the new issue page. You need a GitHub account")
                .clicked()
            {
                copy_and_open(ui, text, NEW_ISSUE_URL, copied);
            }
        } else if theme::primary_button(ui, "Copy report and open GitHub", [210.0, Space::CONTROL_H])
            .on_hover_text("Copies the text above and opens the new issue page in your browser")
            .clicked()
        {
            copy_and_open(ui, text, NEW_ISSUE_URL, copied);
        }
        *again |= ui.button("Collect again").on_hover_text("Replaces the text with a fresh report").clicked();
        if *copied {
            ui.label(RichText::new("Copied").color(Palette::TEXT_MUTED));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::snapshots::{Fixture, MINIMUM, NORMAL, Shot, drawn_text, left_out, lock, reset_layout};

    const ISSUES: &str = "https://github.com/beastquest-dev/BeastQuest/issues/new";

    /// What a click copied, and the addresses it opened.
    fn copied_and_opened(out: &egui::PlatformOutput) -> (Option<String>, Vec<String>) {
        let mut copied = None;
        let mut opened = Vec::new();
        for command in &out.commands {
            match command {
                egui::OutputCommand::CopyText(t) => copied = Some(t.clone()),
                egui::OutputCommand::OpenUrl(o) => opened.push(o.url.clone()),
                _ => {}
            }
        }
        (copied, opened)
    }

    fn made_up_facts() -> Facts {
        Facts {
            app_version: "1.0.0".into(),
            app_build: Some("1.0.0".into()),
            macos_version: Some("27.0".into()),
            chip: Some("Apple M1".into()),
            memory_bytes: Some(8 << 30),
            app_memory_bytes: Some(812 << 20),
            open_tabs: Some(1),
            game_options: report::game_options(&grimlite_bot::options::BotOptions::default()),
            performance: performance_rows(&PerfView::default()),
            helper_ready: false,
            helper_running: false,
            ai_control: Some(false),
        }
    }

    /// A report whose log is too long to show whole, with fixed times.
    fn long_report() -> String {
        let log: Vec<String> = (0..report::MAX_LOG_LINES)
            .map(|i| format!("[12:34:{i:02}] [Quest] Failed to accept {}: quest not loaded", 4000 + i))
            .collect();
        report::build(&made_up_facts(), &log)
    }

    /// The window on its second page, showing `text`.
    fn showing(text: &str, smallest: bool, invite: Option<&'static str>) -> Shot {
        let mut s = Shot::new(Fixture::new(true), NORMAL);
        s.fixture.ui.tools.report.smallest = smallest;
        s.fixture.ui.tools.report.invite = invite;
        request(&s.ctx);
        s.passes(2);
        s.fixture.ui.tools.report.report = Some(text.to_owned());
        s.passes(4);
        s
    }

    fn click(s: &mut Shot, label: &str) -> egui::PlatformOutput {
        let at = s
            .last_output()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", drawn_text(s.last_output())));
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

    fn says(s: &Shot, text: &str) -> bool {
        drawn_text(s.last_output()).iter().any(|t| t.contains(text))
    }

    #[test]
    fn it_asks_then_shows_then_copies_and_opens_discord_or_github() {
        let _g = lock();
        reset_layout();
        let mut s = Shot::new(Fixture::new(true), NORMAL);
        s.fixture.bot.logs.push_debug("[Login] Connected as Testhero");
        s.fixture.bot.logs.push_debug("[Bot] Stopped: Testhero died");
        request(&s.ctx);
        s.passes(3);
        assert!(says(&s, "What it collects") && says(&s, "Nothing is collected until you say yes"));
        assert!(!says(&s, "BeastQuest problem report"), "shown before the yes");
        assert!(s.fixture.ui.tools.report.report.is_none(), "collected before the yes");

        click(&mut s, "Yes, make the report");
        assert!(says(&s, "Paste it in #bug-reports. Take out any names first."));
        assert!(!says(&s, "Copied"), "before any press");
        let text = s.fixture.ui.tools.report.report.clone().expect("collected after the yes");
        assert!(says(&s, &text), "the window shows the whole report");
        assert!(!text.contains("Testhero"), "{text}");
        for row in ["Open tabs: 1", "AI Control: off", "Render scale: Full", "Hide players: off", "[Bot] Stopped: ..."] {
            assert!(text.contains(row), "missing {row:?} in {text}");
        }

        let invite = alerts::invite().expect("the app has an invite");
        for (label, url) in [("Copy report and open Discord", invite), ("Open GitHub instead", ISSUES)] {
            let out = click(&mut s, label);
            assert_eq!(copied_and_opened(&out), (Some(text.clone()), vec![url.to_owned()]), "{label}");
            assert!(says(&s, "Copied"));
        }
        // Collecting again opens and copies nothing.
        let out = click(&mut s, "Collect again");
        assert_eq!(copied_and_opened(&out), (None, vec![]));
        assert!(!says(&s, "Copied"), "the fresh report is not the copied one");
        reset_layout();
    }

    #[test]
    fn without_an_invite_only_github_is_offered() {
        let _g = lock();
        reset_layout();
        let mut s = showing("BeastQuest problem report", false, None);
        assert!(!says(&s, "Discord") && !says(&s, "#bug-reports") && !says(&s, "Open GitHub instead"));
        assert!(says(&s, "You need a GitHub account"));
        let out = click(&mut s, "Copy report and open GitHub");
        let text = "BeastQuest problem report".to_owned();
        assert_eq!(copied_and_opened(&out), (Some(text), vec![ISSUES.to_owned()]));
        reset_layout();
    }

    #[test]
    fn a_long_report_is_copied_as_shown_and_every_button_fits_the_smallest_window() {
        let _g = lock();
        reset_layout();
        let text = long_report();
        assert!(text.contains("Older lines left out to keep this short: "), "{text}");
        assert!(text.encode_utf16().count() <= report::MAX_LEN);
        let mut s = showing(&text, true, alerts::invite());
        assert!(says(&s, &text), "the window shows the whole report");
        for label in ["Copy report and open Discord", "Open GitHub instead"] {
            let out = click(&mut s, label);
            assert_eq!(copied_and_opened(&out).0.as_deref(), Some(text.as_str()), "{label}");
        }
        // With "Copied" showing too, nothing is cut off by the window's edge.
        for label in ["Copy report and open Discord", "Open GitHub instead", "Collect again", "Copied"] {
            let (rect, clip) = s
                .last_output()
                .shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => Some((t.visual_bounding_rect(), c.clip_rect)),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no {label:?}"));
            assert!(clip.contains_rect(rect), "{label:?} at {rect:?} is cut off by {clip:?}");
        }
        reset_layout();
    }

    /// The screen of the lead's live check on Linux (20261229), where Save all logs was cut off.
    const LIVE_LINUX: egui::Vec2 = egui::vec2(1166.0, 594.0);

    /// Where the text `label` (or a line starting with it) is drawn, and its clip.
    fn drawn_at(s: &Shot, label: &str) -> Option<(egui::Rect, egui::Rect)> {
        s.last_output().shapes.iter().find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with(label) => Some((t.visual_bounding_rect(), c.clip_rect)),
            _ => None,
        })
    }

    /// Scrolls the window's page to its top, then down until `label` is wholly inside its clip
    /// and the screen, as a player would; false when it never gets there.
    fn reachable(s: &mut Shot, label: &str, screen: egui::Vec2) -> bool {
        let shown = |s: &Shot| {
            drawn_at(s, label).is_some_and(|(rect, clip)| {
                clip.contains_rect(rect) && egui::Rect::from_min_size(egui::Pos2::ZERO, screen).contains_rect(rect)
            })
        };
        // Any line of the page will do to put the pointer over it (lines scrolled away are not drawn).
        const PAGE: [&str; 4] = ["BeastQuest can write", "Never in it", "You see the whole report", "Passwords, tokens"];
        let wheel = |s: &mut Shot, dy: f32| {
            let Some((_, clip)) = std::iter::once(label).chain(PAGE).chain(COLLECTED.iter().copied()).find_map(|l| drawn_at(s, l)) else {
                return false;
            };
            s.pass(vec![egui::Event::PointerMoved(clip.center())]);
            s.pass(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, dy),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
            s.passes(8);
            true
        };
        if !wheel(s, 5000.0) {
            return false;
        }
        for _ in 0..16 {
            if shown(s) || !wheel(s, -80.0) {
                break;
            }
        }
        shown(s)
    }

    #[test]
    fn save_all_logs_and_its_result_can_be_reached_at_every_window_size() {
        let _g = lock();
        let folder = std::path::PathBuf::from("/home/player/.local/state/BeastQuest/Saved logs/20261229-1105");
        let results = [
            Ok(save_logs::Saved { folder, files: vec!["Test Hero.log".into(), save_logs::SESSION_FILE.into()] }),
            Err("Permission denied (os error 13)".to_owned()),
        ];
        for (screen, smallest) in [(NORMAL, false), (LIVE_LINUX, false), (MINIMUM, true)] {
            for result in &results {
                reset_layout();
                let mut s = Shot::new(Fixture::new(true), screen);
                s.fixture.ui.tools.report.smallest = smallest;
                request(&s.ctx);
                s.passes(3);
                s.fixture.ui.tools.report.saved = Some(result.clone());
                s.passes(4);
                let line = match result {
                    Ok(_) => "Saved 2 files to",
                    Err(_) => "Couldn't save the logs: Permission denied",
                };
                let mut labels = vec!["Yes, make the report", "Cancel", "Save all logs", line];
                if result.is_ok() {
                    labels.push("Open folder");
                }
                for label in labels {
                    assert!(
                        reachable(&mut s, label, screen),
                        "{label:?} can't be reached at {screen:?} (smallest: {smallest}); drawn at {:?}, among {:?}",
                        drawn_at(&s, label),
                        drawn_text(s.last_output())
                    );
                }
            }
        }
        reset_layout();
    }

    /// The report page at its smallest, and with a log too long to show whole.
    #[test]
    fn pictures_of_the_smallest_window_and_a_long_report() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/screenshots/design");
        if std::env::var_os("UPDATE_SNAPSHOTS").is_none() && left_out("report pictures", &folder, "docs/screenshots/design folder") {
            return;
        }
        let _g = lock();
        let mut failures = Vec::new();
        for (name, text, smallest) in [
            ("tools/report-problem-ready-smallest", report::build(&made_up_facts(), &[]), true),
            ("tools/report-problem-ready-long", long_report(), false),
        ] {
            reset_layout();
            let mut s = showing(&text, smallest, alerts::invite());
            if !smallest {
                // Down to the end of the text, where the count is.
                s.pass(vec![egui::Event::PointerMoved(egui::pos2(260.0, 240.0))]);
                s.pass(vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -290.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                }]);
                s.passes(30);
            }
            failures.extend(s.snap(name));
        }
        reset_layout();
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn cancel_collects_nothing_and_the_next_time_asks_again() {
        let _g = lock();
        reset_layout();
        let mut s = Shot::new(Fixture::new(false), NORMAL);
        request(&s.ctx);
        s.passes(3);
        click(&mut s, "Cancel");
        assert!(!s.fixture.ui.tools.report.is_open() && s.fixture.ui.tools.report.report.is_none());
        request(&s.ctx);
        s.passes(3);
        click(&mut s, "Yes, make the report");
        s.fixture.ui.tools.report.open = false;
        s.passes(1);
        request(&s.ctx);
        s.passes(3);
        assert!(says(&s, "What it collects"));
        reset_layout();
    }

    #[test]
    fn about_and_help_both_open_it() {
        let _g = lock();
        reset_layout();
        let mut s = Shot::new(Fixture::new(false), NORMAL);
        s.fixture.ui.about.skip_release_check();
        s.fixture.ui.about.open = true;
        s.passes(4);
        click(&mut s, "Report a problem");
        assert!(s.fixture.ui.tools.report.is_open(), "from About");

        // The smallest window too: the menu must still fit, down to About, its last row.
        for size in [NORMAL, MINIMUM] {
            reset_layout();
            let mut s = Shot::new(Fixture::new(false), size);
            // (The narrow sidebar shows only the icon, at the bottom left.)
            let at = egui::pos2(28.0, size.y - 29.0);
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            s.pass(vec![egui::Event::PointerMoved(at)]);
            s.pass(vec![press(true)]);
            s.pass(vec![press(false)]);
            s.passes(4);
            let about = s.last_output().shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == "About" => Some(t.visual_bounding_rect()),
                _ => None,
            });
            let about = about.expect("About is in the menu");
            assert!(about.top() > 0.0 && about.bottom() < size.y, "About is off the window: {about:?}");
            click(&mut s, "Report a problem");
            assert!(s.fixture.ui.tools.report.is_open(), "from Help at {size:?}");
        }
        reset_layout();
    }

    #[test]
    fn its_words_have_no_em_dashes() {
        assert!(COLLECTED.iter().chain([&NEVER]).all(|t| !t.contains('\u{2014}')));
    }
}
