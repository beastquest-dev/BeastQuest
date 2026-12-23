//! "Report a problem" (About, and Help in the Settings menu): says what a report holds, collects
//! it only after a yes, shows all of it, then copies it and opens the public issue page. The app
//! sends nothing: the player pastes the text. What may be in it is decided in
//! `grimlite_bot::report`.

use crate::perf::{PerfView, memory_label};
use crate::theme::{self, Palette, Space};
use crate::{show_detached_window_sized, system};
use egui::{Context, Id, OpenUrl, RichText, ScrollArea, TextEdit, Ui};
use grimlite_bot::Bot;
use grimlite_bot::report::{self, Facts, on_off};
use grimlite_bot::script_library::skua;
use std::sync::Arc;

/// The new-issue page, with nothing about the player or the report in the address.
pub const NEW_ISSUE_URL: &str = "https://github.com/beastquest-dev/BeastQuest/issues/new";

const COLLECTED: &[&str] = &[
    "App version, macOS version, chip and memory size",
    "How much memory BeastQuest uses, and how many tabs are open",
    "Game options and performance settings",
    "Whether the C# helper and AI Control are on",
    "The last errors and warnings, with the details taken out",
];

const NEVER: &str = "Never in it: account, character, guild or player names, passwords, chat, \
                     server addresses, or folder names from your Mac.";

pub struct ReportWindow {
    bot: Arc<Bot>,
    open: bool,
    /// The collected text; `None` until the player says yes.
    report: Option<String>,
    copied: bool,
    /// Facts to show instead of this Mac's (pictures and tests).
    #[cfg(test)]
    pub(crate) fixture: Option<Facts>,
    #[cfg(test)]
    collect_now: bool,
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
            #[cfg(test)]
            fixture: None,
            #[cfg(test)]
            collect_now: false,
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
        }
        if !self.open {
            return;
        }
        let mut open = true;
        let mut collect = false;
        let mut cancel = false;
        show_detached_window_sized(
            ctx,
            "beastquest_report",
            "Report a problem",
            [400.0, 400.0],
            Some([340.0, 300.0]),
            &mut open,
            |ui| match &self.report {
                None => ask(ui, &mut collect, &mut cancel),
                Some(text) => ready(ui, text, &mut self.copied, &mut collect),
            },
        );
        #[cfg(test)]
        {
            collect |= std::mem::take(&mut self.collect_now);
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

fn ask(ui: &mut Ui, collect: &mut bool, cancel: &mut bool) {
    ScrollArea::vertical().id_salt("beastquest_report_ask").auto_shrink([false, true]).show(ui, |ui| {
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
    });
}

fn ready(ui: &mut Ui, text: &str, copied: &mut bool, again: &mut bool) {
    ui.label("This is the whole report. Nothing has been sent.");
    ui.add_space(Space::XS);
    // Room for the lines and buttons below the text.
    let text_h = (ui.available_height() - 96.0).max(110.0);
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
    ui.label("You need a GitHub account. Paste the report into the new issue there.");
    ui.add_space(Space::XS);
    ui.horizontal(|ui| {
        if theme::primary_button(ui, "Copy report and open GitHub", [210.0, Space::CONTROL_H])
            .on_hover_text("Copies the text above and opens the new issue page in your browser")
            .clicked()
        {
            ui.ctx().copy_text(text.to_owned());
            ui.ctx().open_url(OpenUrl::new_tab(NEW_ISSUE_URL));
            *copied = true;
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
    use crate::shell::snapshots::{Fixture, MINIMUM, NORMAL, Shot, drawn_text, lock, reset_layout};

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
    fn it_asks_then_shows_then_copies_and_opens_the_bare_issue_page() {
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
        assert!(says(&s, "You need a GitHub account"));
        let text = s.fixture.ui.tools.report.report.clone().expect("collected after the yes");
        assert!(says(&s, &text), "the window shows the whole report");
        assert!(!text.contains("Testhero"), "{text}");
        for row in ["Open tabs: 1", "AI Control: off", "Render scale: Full", "Hide players: off", "[Bot] Stopped: ..."] {
            assert!(text.contains(row), "missing {row:?} in {text}");
        }

        let out = click(&mut s, "Copy report and open GitHub");
        let mut copied = None;
        let mut opened = None;
        for command in &out.commands {
            match command {
                egui::OutputCommand::CopyText(t) => copied = Some(t.clone()),
                egui::OutputCommand::OpenUrl(o) => opened = Some(o.url.clone()),
                _ => {}
            }
        }
        assert_eq!(copied.as_deref(), Some(text.as_str()));
        assert_eq!(opened.as_deref(), Some("https://github.com/beastquest-dev/BeastQuest/issues/new"));
        reset_layout();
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
