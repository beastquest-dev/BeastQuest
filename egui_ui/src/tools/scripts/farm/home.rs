//! Farm's first page: the last run again, then one question with seven answers. The rarer goals
//! are behind More.
use super::goal::{Pressed, Row};
use super::*;
use grimlite_bot::engine::run_record::RunOutcome;
use grimlite_bot::script_library::discovery::{ago, entry_of_run};

/// How many recent and pinned scripts lead the Search all list.
const SHELF: usize = 6;

/// One recent or pinned script.
pub(super) struct Pick {
    /// The library entry, or `None` when two files share the run's file name.
    pub idx: Option<usize>,
    pub name: String,
    /// When its last run ended and how, for one that ran.
    ran: Option<(String, RunOutcome)>,
}

impl Pick {
    /// "Ran 12 min ago", "Failed 2 h ago" or "Pinned", and whether it is a warning.
    pub fn reason(&self) -> Option<(String, bool)> {
        let Some((at, outcome)) = &self.ran else { return Some(("Pinned".into(), false)) };
        let bad = !matches!(outcome, RunOutcome::Finished | RunOutcome::StoppedByOwner);
        Some((format!("{} {}", if bad { "Failed" } else { "Ran" }, ago(at)?), bad))
    }
}

impl ScriptsWindow {
    /// Rebuilds the recent and pinned scripts when a run ended, the library or the pins changed.
    pub(super) fn refresh_shelf(&mut self) {
        if self.farm.shelf_favorites.as_ref() == Some(&self.state.favorites) {
            return;
        }
        let LoadState::Ready(lib) = &self.load else { return };
        let hidden = |i: usize| self.browser.catalog.guides[i].hidden();
        let account_runs = self.active_account_runs();
        let mut shelf: Vec<Pick> = Vec::new();
        for run in &account_runs {
            if shelf.len() == SHELF - 2 {
                break;
            }
            if run.outcome == RunOutcome::Refused || run.name.is_empty() || shelf.iter().any(|p| p.name == run.name) {
                continue;
            }
            let idx = entry_of_run(lib, run);
            let known = idx.is_some() || lib.entries.iter().any(|e| discovery::file_name(&e.entry) == run.name);
            if !known || idx.is_some_and(hidden) {
                continue;
            }
            shelf.push(Pick { idx, name: run.name.clone(), ran: Some((run.ended_at.clone(), run.outcome)) });
        }
        for (i, e) in lib.entries.iter().enumerate() {
            if shelf.len() == SHELF {
                break;
            }
            if self.state.is_favorite(&e.entry.id) && !hidden(i) && !shelf.iter().any(|p| p.idx == Some(i)) {
                shelf.push(Pick { idx: Some(i), name: discovery::file_name(&e.entry).to_owned(), ran: None });
            }
        }
        self.farm.shelf = shelf;
        self.farm.shelf_favorites = Some(self.state.favorites.clone());
    }

    pub(super) fn home_page(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("farm_home").auto_shrink([false, false]).show(ui, |ui| {
            self.last_run(ui);
            self.lost_pins(ui);
            heading(ui, "What do you want?");
            for tile in &TILES[..HOME_TILES] {
                self.goal_row(ui, *tile);
            }
            if theme::choice_row(ui, "More", "Dailies, bosses, seasonal").clicked() {
                self.farm.go(Page::More);
            }
            match theme::link_row(ui, &["Bot Maker"], &["Search all"]) {
                Some("Bot Maker") => {
                    self.templates.restart();
                    self.farm.go(Page::Maker);
                }
                Some(_) => self.open_list(Scope::All),
                None => {}
            }
        });
    }

    /// Pins on bots that used to come with BeastQuest. Only "Remove pin" removes one.
    fn lost_pins(&mut self, ui: &mut Ui) {
        // With no library on this Mac, every such pin is gone. While it loads, nothing is known.
        let listed = match &self.load {
            LoadState::Ready(lib) => Some(lib),
            LoadState::Failed(_, true) => None,
            _ => return,
        };
        let gone: Vec<String> = self.state.favorites.iter()
            .filter(|id| id.starts_with("bundled:") && !listed.is_some_and(|lib| lib.entries.iter().any(|e| &e.entry.id == *id)))
            .cloned()
            .collect();
        for id in gone {
            let name = id.rsplit([':', '/']).next().unwrap_or_default();
            note(ui, &format!("Your pinned bot \"{name}\" no longer comes with BeastQuest. Download it first: press Search all, then Download the script library or Get new scripts."));
            if ui.link(RichText::new("Remove pin").small()).clicked() {
                self.state.toggle_favorite(&id);
                self.save_state();
            }
        }
    }

    pub(super) fn more_page(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("farm_more").auto_shrink([false, false]).show(ui, |ui| {
            for tile in TILES[HOME_TILES..].iter().chain([&REST]) {
                self.goal_row(ui, *tile);
            }
        });
    }

    fn goal_row(&mut self, ui: &mut Ui, tile: Tile) {
        let note = self.player_line(tile).unwrap_or_else(|| tile.note.to_owned());
        if theme::choice_row(ui, tile.label, &note).clicked() {
            self.open_goal(tile);
        }
    }

    /// The last script that ran, one press from running again. The failure box has its own button.
    fn last_run(&mut self, ui: &mut Ui) {
        if self.failure_showing() {
            return;
        }
        let LoadState::Ready(lib) = &self.load else { return };
        let Some(pick) = self.farm.shelf.first().filter(|p| p.ran.is_some()) else { return };
        let pick_idx = pick.idx;
        let pick_name = pick.name.clone();
        let when_reason = pick.reason().unwrap_or(("Last time".into(), false));
        let row = match pick_idx {
            Some(idx) => self.entry_row(lib, idx),
            None => Row { title: pick_name.clone(), reason: None, detail: String::new(), blocked: None, has_options: false },
        };
        let has_options = row.has_options;
        let (when, bad) = when_reason;
        if let Some(why) = &row.blocked {
            note(ui, why);
        }
        let mut again = false;
        let mut open_options = false;
        theme::card(ui, "", |ui| {
            strip(ui, 40.0, |ui| {
                let size = [92.0, Space::CONTROL_H];
                again = theme::primary_button_enabled(ui, row.blocked.is_none(), "Run again", size).clicked();
                if has_options {
                    open_options = ui.link(RichText::new("Options").small()).clicked();
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    let color = if bad { Palette::WARNING } else { Palette::TEXT_MUTED };
                    ui.label(RichText::new(when).small().color(color));
                    ui.add(egui::Label::new(RichText::new(&row.title).strong().color(Palette::TEXT_TITLE)).truncate());
                });
            });
        });
        if open_options && let Some(idx) = pick_idx {
            self.pressed(idx, Pressed::Options);
        } else if again {
            match pick_idx {
                Some(idx) => self.pressed(idx, Pressed::Run),
                None => self.find_by_name(&pick_name),
            }
        }
    }

    /// Several files share this name: show them instead of guessing.
    pub(super) fn find_by_name(&mut self, name: &str) {
        self.open_list(Scope::All);
        self.browse(Browse::default(), Some(name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use std::time::{Duration, Instant};

    /// A pin on a bot BeastQuest no longer ships says so, and only "Remove pin" removes it.
    #[test]
    fn a_pin_on_a_bot_that_no_longer_ships_is_kept_until_removed() {
        pin_is_kept_until_removed(crate::tools::scripts::farm::tests::library("lost-pin"));
    }

    /// The same on an install with nothing downloaded and so no index.
    #[test]
    fn a_lost_pin_shows_before_anything_is_downloaded() {
        let dir = std::env::temp_dir().join(format!("bq-lost-pin-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        pin_is_kept_until_removed(dir);
    }

    fn pin_is_kept_until_removed(dir: std::path::PathBuf) {
        let mut w = ScriptsWindow::with_paths(Bot::new(), dir.clone(), dir.join("state.json"));
        w.farm.test_store = Some(dir.join("runs"));
        w.state.toggle_favorite("bundled:Old/Gone Bot.gbot");
        assert!(w.save_state());
        let editor = BotManagerWindow::new(Bot::new(), None, None);
        let mut harness = egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
            |ui, (w, editor): &mut (ScriptsWindow, BotManagerWindow)| {
                let ctx = ui.ctx().clone();
                w.background(&ctx);
                w.show_farm(&ctx, editor, &mut true);
            },
            (w, editor),
        );
        let start = Instant::now();
        while !matches!(harness.state().0.load, LoadState::Ready(_) | LoadState::Failed(..)) {
            assert!(start.elapsed() < Duration::from_secs(20), "library load timed out");
            std::thread::sleep(Duration::from_millis(5));
            harness.run_steps(1);
        }
        harness.run_steps(3);
        harness.get_by_label_contains("\"Gone Bot.gbot\" no longer comes with BeastQuest. Download it first");
        assert!(harness.state().0.state.is_favorite("bundled:Old/Gone Bot.gbot"));
        harness.get_by_label("Remove pin").click();
        harness.run_steps(2);
        assert!(!harness.state().0.state.is_favorite("bundled:Old/Gone Bot.gbot"));
        assert!(harness.query_by_label("Remove pin").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
