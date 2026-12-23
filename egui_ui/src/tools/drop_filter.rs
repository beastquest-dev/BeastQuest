//! Drop filter window (Tools > Drop filter, Farm > Search all > Library tools > Tools): which drops to take, which
//! to turn down, and whether to turn down everything not kept. Saved for every tab.

use crate::{show_detached_window_sized, theme};
use egui::{Context, RichText, Ui};
use grimlite_bot::Bot;
use grimlite_bot::drop_filter::{self, DropFilter};
use std::path::PathBuf;
use std::sync::Arc;

pub struct DropFilterWindow {
    bot: Arc<Bot>,
    pub open: bool,
    path: PathBuf,
    keep: String,
    reject: String,
    reject_others: bool,
    loaded: bool,
    /// Closed because another tool took the dock column: unsaved edits stay for the next opening.
    set_aside: bool,
    status: Option<(bool, String)>,
}

fn lines(text: &str) -> Vec<String> {
    DropFilter::rules_from_text(text)
}

impl DropFilterWindow {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self::with_path(bot, drop_filter::saved_path())
    }

    pub fn with_path(bot: Arc<Bot>, path: PathBuf) -> Self {
        Self {
            bot,
            open: false,
            path,
            keep: String::new(),
            reject: String::new(),
            reject_others: false,
            loaded: false,
            set_aside: false,
            status: None,
        }
    }

    /// Fills the fields from the filter in force for the owner (or the saved file).
    fn load_fields(&mut self) {
        let current = self.bot.drop_governor.owner_filter().map(Ok).unwrap_or_else(|| {
            drop_filter::load_saved(&self.path).map(Option::unwrap_or_default)
        });
        match current {
            Ok(f) => {
                self.keep = f.keep.join("\n");
                self.reject = f.reject.join("\n");
                self.reject_others = f.reject_others;
            }
            Err(e) => self.status = Some((false, format!("The saved filter was not used: {e}"))),
        }
        self.loaded = true;
    }

    fn filter(&self) -> DropFilter {
        DropFilter {
            keep: lines(&self.keep),
            reject: lines(&self.reject),
            reject_others: self.reject_others,
        }
    }

    /// Checks, applies to this tab and saves (other tabs pick up the saved file). Refuses a
    /// filter that would throw away every drop, with the reason.
    pub fn save(&mut self) -> Result<(), String> {
        let f = self.filter();
        let f = (!f.is_empty()).then_some(f);
        if let Some(f) = &f {
            f.compile()?;
        }
        self.bot.set_drop_filter(f.as_ref())?;
        drop_filter::save(&self.path, f.as_ref())
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            self.loaded &= self.set_aside;
            return;
        }
        if !self.loaded {
            self.load_fields();
        }
        let mut open = self.open;
        show_detached_window_sized(
            ctx,
            "drop_filter_window",
            "Drop filter",
            [320.0, 480.0],
            Some([280.0, 360.0]),
            &mut open,
            |ui| self.body(ui),
        );
        self.open = open;
        self.set_aside = crate::shell::dock::was_replaced(ctx, "drop_filter_window");
    }

    fn body(&mut self, ui: &mut Ui) {
        ui.label(
            RichText::new("One rule per line: an item name, a name with * wildcards, #item ID, [Category] or [AC]. Keep wins over reject. Drops are handled one at a time with a short gap, and BeastQuest backs off when the server says to slow down.")
                .small()
                .color(theme::Palette::TEXT_MUTED),
        );
        ui.add_space(crate::theme::Space::SM);
        ui.label(RichText::new("Keep").strong().color(theme::Palette::TEXT_TITLE));
        ui.add(
            egui::TextEdit::multiline(&mut self.keep)
                .hint_text("Dragon Scale\nGem of *\n[Item]")
                .desired_rows(5)
                .desired_width(f32::INFINITY),
        );
        ui.label(RichText::new("Reject").strong().color(theme::Palette::TEXT_TITLE));
        ui.add(
            egui::TextEdit::multiline(&mut self.reject)
                .hint_text("[Pet]\nTrash Bag\n#12345")
                .desired_rows(5)
                .desired_width(f32::INFINITY),
        );
        ui.add_space(crate::theme::Space::XS);
        theme::checkbox(ui, &mut self.reject_others, "Reject everything not kept")
            .on_hover_text("Turns down every drop that no Keep rule matches. Needs at least one Keep rule.");
        // Say at once when the setting would be refused.
        let check = self.filter().compile();
        if let Err(why) = &check {
            ui.label(RichText::new(why).small().color(theme::Palette::DANGER));
        }
        if let Some((script_filter, _)) = self
            .bot
            .drop_governor
            .current()
            .filter(|(_, s)| *s == drop_filter::FilterSource::Script)
        {
            let keep = if script_filter.keep.is_empty() {
                "nothing".to_string()
            } else {
                script_filter.keep.join(", ")
            };
            ui.label(
                RichText::new(format!(
                    "The running quest chain has its own filter in force until it stops (keep: {keep})."
                ))
                .small()
                .color(theme::Palette::WARNING),
            );
        }
        ui.add_space(crate::theme::Space::SM);
        ui.horizontal_wrapped(|ui| {
            if theme::primary_button_enabled(ui, check.is_ok(), "Save", [80.0, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text("Use this filter on every tab and keep it after a restart")
                .clicked()
            {
                self.status = Some(match self.save() {
                    Ok(()) => (true, "Saved. The filter is on for every tab.".into()),
                    Err(e) => (false, e),
                });
            }
            if ui.button("Turn off").on_hover_text("Clear the filter on every tab").clicked() {
                self.keep.clear();
                self.reject.clear();
                self.reject_others = false;
                self.status = Some(match self.save() {
                    Ok(()) => (true, "The drop filter is off.".into()),
                    Err(e) => (false, e),
                });
            }
            let g = &self.bot.drop_governor;
            ui.label(
                RichText::new(format!(
                    "{} drop actions sent, {} slow-down warnings",
                    g.actions_sent(),
                    g.warnings_seen()
                ))
                .small()
                .color(theme::Palette::TEXT_MUTED),
            );
        });
        if let Some((ok, msg)) = &self.status {
            let color = if *ok { theme::Palette::SUCCESS } else { theme::Palette::DANGER };
            ui.label(RichText::new(msg).small().color(color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_all_is_refused_and_nothing_is_saved() {
        let dir = std::env::temp_dir().join(format!("bq-dfw-{}", std::process::id()));
        let path = dir.join("drop-filter.json");
        let mut w = DropFilterWindow::with_path(Bot::new(), path.clone());
        w.reject_others = true;
        let err = w.save().unwrap_err();
        assert!(err.contains("every drop would be thrown away"), "{err}");
        assert!(!path.exists());
        w.keep = "Dragon Scale\n\n  Gem*  ".into();
        w.save().unwrap();
        let saved = drop_filter::load_saved(&path).unwrap().unwrap();
        assert_eq!(saved.keep, ["Dragon Scale", "Gem*"]);
        assert!(w.bot.drop_governor.is_active());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opening another tool keeps unsaved edits; closing the window drops them, as before.
    #[test]
    fn edits_survive_another_tool_but_not_a_close() {
        use crate::shell::dock;
        let _g = crate::shell::snapshots::lock();
        dock::set_floating("drop_filter_window", false);
        dock::set_floating("grimlite_hotkeys", false);
        let ctx = Context::default();
        let path = std::env::temp_dir().join(format!("bq-dfw-none-{}.json", std::process::id()));
        let mut w = DropFilterWindow::with_path(Bot::new(), path);
        let pass = |w: &mut DropFilterWindow, other: bool| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let ctx = ui.ctx().clone();
                dock::begin_pass(&ctx);
                if other {
                    let mut open = true;
                    let id = "grimlite_hotkeys";
                    dock::host(&ctx, id, id, 300.0, &mut open, |_| {}, &mut |_| {});
                }
                w.show(&ctx);
                dock::end_pass(&ctx);
            });
            out.textures_delta.clear();
        };
        w.open = true;
        pass(&mut w, false);
        w.keep = "Dragon Scale".into();
        pass(&mut w, true);
        assert!(!w.open, "the other tool took the column");
        pass(&mut w, true);
        w.open = true;
        pass(&mut w, false);
        assert!(w.open);
        assert_eq!(w.keep, "Dragon Scale");

        w.open = false;
        pass(&mut w, false);
        w.open = true;
        pass(&mut w, false);
        assert_eq!(w.keep, "", "closed by the owner: reloaded from the saved filter");
    }
}
