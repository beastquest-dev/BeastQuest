//! Quest chain editor (New quest chain, Edit, and Edit the steps in Bot Maker > Templates). One row is
//! one quest line: quest ID, map, cell, pad, monsters, item and count. The chain is checked as
//! you type, its plain-words preview and risk flags are the same as the library shows, and
//! it saves only into `My scripts`. Running goes through the Farm window's approval.

use grimlite_bot::home_path::HomeDisplay;
use crate::{show_detached_window_sized, theme};
use egui::{Context, RichText, ScrollArea, Ui};
use grimlite_bot::script_library::chain::{
    CHAIN_EXTENSION, ChainStep, FarmSection, QuestChain, analyze_chain_text,
};
use grimlite_bot::script_library::risk::ScriptReport;
use grimlite_bot::script_library::{Library, MY_SCRIPTS_DIR, read_script_text};
use grimlite_bot::drop_filter::DropFilter;
use std::path::{Path, PathBuf};

/// One editable line; numbers stay text until the chain is built, so typing is never fought.
#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    // Keep the fields the grid does not edit when a row moves.
    original: Option<ChainStep>,
    quest: String,
    map: String,
    cell: String,
    pad: String,
    monsters: String,
    item: String,
    count: String,
    temp: bool,
    reward: String,
    note: String,
}

impl Row {
    fn from_step(s: &ChainStep) -> Self {
        Self {
            original: Some(s.clone()),
            quest: if s.quest > 0 { s.quest.to_string() } else { String::new() },
            map: s.map.clone(),
            cell: s.cell.clone(),
            pad: s.pad.clone(),
            monsters: s.monsters.join(", "),
            item: s.item.clone(),
            count: s.count.to_string(),
            temp: s.temp,
            reward: if s.reward > 0 { s.reward.to_string() } else { String::new() },
            note: s.note.clone(),
        }
    }

    fn blank() -> Self {
        Self::from_step(&ChainStep::new(0, ""))
    }

    fn to_step(&self, section: &str, n: usize) -> Result<ChainStep, String> {
        let num = |text: &str, what: &str| -> Result<i64, String> {
            let t = text.trim();
            if t.is_empty() {
                return Ok(0);
            }
            t.parse::<i64>()
                .map_err(|_| format!("{section} line {n}: the {what} must be a number."))
        };
        let quest = i32::try_from(num(&self.quest, "quest ID")?)
            .map_err(|_| format!("{section} line {n}: the quest ID is too large."))?;
        let reward = i32::try_from(num(&self.reward, "reward ID")?)
            .map_err(|_| format!("{section} line {n}: the reward ID is too large."))?;
        let count = match num(&self.count, "count")? {
            0 => 1,
            c => u32::try_from(c).map_err(|_| format!("{section} line {n}: the count is out of range."))?,
        };
        let mut s = ChainStep::new(quest, self.map.trim());
        if let Some(original) = &self.original {
            s.action.clone_from(&original.action);
            s.until.clone_from(&original.until);
            s.rank = original.rank;
            s.click = original.click;
        }
        if !self.cell.trim().is_empty() {
            s.cell = self.cell.trim().to_string();
        }
        if !self.pad.trim().is_empty() {
            s.pad = self.pad.trim().to_string();
        }
        s.monsters = self
            .monsters
            .split(',')
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .collect();
        s.item = self.item.trim().to_string();
        s.count = count;
        s.temp = self.temp;
        s.reward = reward;
        s.note = self.note.trim().to_string();
        Ok(s)
    }
}

pub struct ChainEditor {
    pub open: bool,
    root: PathBuf,
    /// The file being edited in `My scripts`, or `None` for a new chain.
    path: Option<PathBuf>,
    name: String,
    description: String,
    settings: Option<grimlite_bot::maker::Settings>,
    version: u32,
    story: Vec<Row>,
    farm_on: bool,
    farm: Vec<Row>,
    passes: String,
    keep: String,
    reject: String,
    reject_others: bool,
    /// Notes from a template on what it could not fill in.
    gaps: Vec<String>,
    /// The last check, recomputed only when something changed.
    // The type is written out once, where it is used; an alias would only move it.
    #[allow(clippy::type_complexity)]
    checked: Option<(u64, Result<(QuestChain, ScriptReport), String>)>,
    show_preview: bool,
    status: Option<(bool, String)>,
    /// Set after a save, for the library to reload and select.
    saved: Option<PathBuf>,
}

fn hash_of<T: std::hash::Hash>(v: &T) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

impl ChainEditor {
    pub fn new(root: PathBuf) -> Self {
        Self {
            open: false,
            root,
            path: None,
            name: String::new(),
            description: String::new(),
            settings: None,
            version: 1,
            story: vec![Row::blank()],
            farm_on: false,
            farm: Vec::new(),
            passes: "1".into(),
            keep: String::new(),
            reject: String::new(),
            reject_others: false,
            gaps: Vec::new(),
            checked: None,
            show_preview: false,
            status: None,
            saved: None,
        }
    }

    /// Starts a new, empty chain.
    pub fn open_new(&mut self) {
        let root = self.root.clone();
        *self = Self::new(root);
        self.name = "My quest chain".into();
        self.open = true;
    }

    /// Opens a chain (from a template, or a file in `My scripts` when `path` is set).
    pub fn open_chain(&mut self, chain: &QuestChain, path: Option<PathBuf>, gaps: Vec<String>) {
        let root = self.root.clone();
        *self = Self::new(root);
        self.path = path;
        self.settings.clone_from(&chain.settings);
        self.version = chain.version;
        self.name = chain.name.clone();
        self.description = chain.description.clone();
        self.story = chain.steps.iter().map(Row::from_step).collect();
        if let Some(f) = &chain.farm {
            self.farm_on = true;
            self.farm = f.steps.iter().map(Row::from_step).collect();
            self.passes = f.passes.to_string();
        }
        if let Some(d) = &chain.drops {
            self.keep = d.keep.join("\n");
            self.reject = d.reject.join("\n");
            self.reject_others = d.reject_others;
        }
        self.gaps = gaps;
        self.open = true;
    }

    /// Opens a `.bqchain` file from `My scripts`.
    pub fn open_file(&mut self, path: &Path) -> Result<(), String> {
        let raw = read_script_text(path).map_err(|e| format!("could not read {}: {e}", path.shown()))?;
        let chain = QuestChain::parse(&raw)?;
        self.open_chain(&chain, Some(path.to_path_buf()), Vec::new());
        Ok(())
    }

    /// The path saved last, once; the library reloads and selects it.
    pub fn take_saved(&mut self) -> Option<PathBuf> {
        self.saved.take()
    }

    fn build(&self) -> Result<QuestChain, String> {
        let mut chain = QuestChain::new(self.name.trim());
        chain.version = self.version;
        chain.settings.clone_from(&self.settings);
        chain.description = self.description.trim().to_string();
        for (i, r) in self.story.iter().enumerate() {
            chain.steps.push(r.to_step("story", i + 1)?);
        }
        if self.farm_on {
            let passes = match self.passes.trim() {
                "" => 0,
                t => t
                    .parse::<u32>()
                    .map_err(|_| "Farm passes must be a whole number (0 runs until stopped).".to_string())?,
            };
            let mut steps = Vec::new();
            for (i, r) in self.farm.iter().enumerate() {
                steps.push(r.to_step("farm", i + 1)?);
            }
            chain.farm = Some(FarmSection { steps, passes });
        }
        let filter = DropFilter {
            keep: DropFilter::rules_from_text(&self.keep),
            reject: DropFilter::rules_from_text(&self.reject),
            reject_others: self.reject_others,
        };
        if !filter.is_empty() {
            chain.drops = Some(filter);
        }
        Ok(chain)
    }

    /// Builds, compiles and previews the chain; cached until a field changes.
    fn check(&mut self) -> &Result<(QuestChain, ScriptReport), String> {
        let key = hash_of(&(
            &self.name,
            &self.description,
            format!("{:?}{:?}", self.story, self.farm),
            self.farm_on,
            &self.passes,
            &self.keep,
            &self.reject,
            self.reject_others,
        ));
        if self.checked.as_ref().is_none_or(|(k, _)| *k != key) {
            let result = self.build().and_then(|chain| {
                let report = analyze_chain_text(&chain.to_json());
                match &report.parse_error {
                    Some(e) => Err(e.clone()),
                    None => Ok((chain, report)),
                }
            });
            self.checked = Some((key, result));
        }
        &self.checked.as_ref().expect("just set").1
    }

    /// Saves into `My scripts`: a new file for a new chain, or over the file being edited.
    pub fn save(&mut self) -> Result<PathBuf, String> {
        let chain = match self.check() {
            Ok((chain, report)) => {
                if let Some(reason) = report.blocked_reason() {
                    return Err(format!("Not saved. {reason}"));
                }
                chain.clone()
            }
            Err(e) => return Err(format!("Not saved. {e}")),
        };
        let bytes = chain.to_json().into_bytes();
        let lib = Library::at(&self.root);
        let path = match &self.path {
            Some(p) => {
                lib.overwrite_my_script(p, &bytes)?;
                p.clone()
            }
            None => lib.write_new_my_script(&chain.name, CHAIN_EXTENSION, &bytes)?,
        };
        self.path = Some(path.clone());
        self.saved = Some(path.clone());
        Ok(path)
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        show_detached_window_sized(
            ctx,
            "chain_editor_window",
            "Quest chain",
            [980.0, 620.0],
            Some([720.0, 420.0]),
            &mut open,
            |ui| self.body(ui),
        );
        self.open = open;
    }

    fn body(&mut self, ui: &mut Ui) {
        ui.label(
            RichText::new("One line is one quest step. Story lines run once in order, and quests you already turned in are skipped without travelling. Farm lines repeat for the number of passes (0 runs until you stop it). Leave the item empty to hunt until the quest is ready.")
                .small()
                .color(theme::Palette::TEXT_MUTED),
        );
        ui.add_space(crate::theme::Space::XS);
        ui.horizontal(|ui| {
            ui.label("Name");
            theme::text_input(ui, &mut self.name, "Quest chain name", 220.0);
            ui.label("Notes");
            theme::text_input(ui, &mut self.description, "What it is for", 300.0);
        });
        if !self.gaps.is_empty() {
            ui.add_space(crate::theme::Space::XS);
            egui::Frame::new()
                .fill(theme::Palette::BG_ELEVATED)
                .stroke(egui::Stroke::new(crate::theme::Line::HAIRLINE, theme::Palette::WARNING_BG))
                .corner_radius(crate::theme::Radius::SMALL)
                .inner_margin(crate::theme::Pad::ROW)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new("Check these before you save:").small().color(theme::Palette::WARNING));
                    for g in &self.gaps {
                        ui.label(RichText::new(format!("- {g}")).small());
                    }
                });
        }
        ui.add_space(crate::theme::Space::XS);
        let bottom_h = 150.0;
        let table_h = (ui.available_height() - bottom_h).max(140.0);
        ScrollArea::vertical()
            .id_salt("chain_editor_rows")
            .max_height(table_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(RichText::new("Story").strong().color(theme::Palette::TEXT_TITLE));
                rows_table(ui, "chain_story", &mut self.story);
                ui.add_space(crate::theme::Space::SM);
                theme::checkbox(ui, &mut self.farm_on, "Farm afterward")
                    .on_hover_text("Lines that repeat after the story, for a number of passes");
                if self.farm_on {
                    if self.farm.is_empty() {
                        self.farm.push(Row::blank());
                    }
                    ui.horizontal(|ui| {
                        ui.label("Passes");
                        theme::text_input(ui, &mut self.passes, "0 = until stopped", 110.0);
                    });
                    rows_table(ui, "chain_farm", &mut self.farm);
                }
            });
        ui.add_space(crate::theme::Space::XS);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(220.0);
                ui.label(RichText::new("Drops to keep").small().strong());
                ui.add(egui::TextEdit::multiline(&mut self.keep).desired_rows(3).desired_width(210.0).hint_text("Items named on lines are kept anyway"));
            });
            ui.vertical(|ui| {
                ui.set_width(220.0);
                ui.label(RichText::new("Drops to reject").small().strong());
                ui.add(egui::TextEdit::multiline(&mut self.reject).desired_rows(3).desired_width(210.0).hint_text("[Pet]\nTrash Bag"));
                theme::checkbox(ui, &mut self.reject_others, "Reject everything not kept");
            });
            ui.vertical(|ui| self.check_panel(ui));
        });
    }

    fn check_panel(&mut self, ui: &mut Ui) {
        let mut save = false;
        let ok = match self.check() {
            Ok((chain, report)) => {
                let blocked = report.blocked_reason().map(str::to_string);
                ui.label(
                    RichText::new(match &blocked {
                        Some(r) => format!("Blocked. {r}"),
                        None => format!(
                            "Ready: {} steps, {} risk flag{}.",
                            report.steps.len(),
                            report.flags.len(),
                            if report.flags.len() == 1 { "" } else { "s" }
                        ),
                    })
                    .small()
                    .color(if blocked.is_some() { theme::Palette::DANGER } else { theme::Palette::SUCCESS }),
                );
                ui.label(
                    RichText::new(format!(
                        "{} story line{}{}",
                        chain.steps.len(),
                        if chain.steps.len() == 1 { "" } else { "s" },
                        chain
                            .farm
                            .as_ref()
                            .map(|f| format!(", {} farm line{}", f.steps.len(), if f.steps.len() == 1 { "" } else { "s" }))
                            .unwrap_or_default()
                    ))
                    .small()
                    .color(theme::Palette::TEXT_MUTED),
                );
                blocked.is_none()
            }
            Err(e) => {
                ui.label(RichText::new(e.as_str()).small().color(theme::Palette::DANGER));
                false
            }
        };
        ui.horizontal(|ui| {
            save = theme::primary_button_enabled(ui, ok, "Save", [80.0, crate::theme::Space::CONTROL_H_COMPACT])
                .on_hover_text(if grimlite_bot::script_library::gate::asks() {
                    format!("Save into {MY_SCRIPTS_DIR}. Run it from the Scripts list; the first run asks you to approve it.")
                } else {
                    format!("Save into {MY_SCRIPTS_DIR}. Run it from the Scripts list.")
                })
                .clicked();
            if ui.button(if self.show_preview { "Hide steps" } else { "Show steps" }).clicked() {
                self.show_preview = !self.show_preview;
            }
        });
        if self.show_preview
            && let Some((_, Ok((_, report)))) = &self.checked
        {
            ui.allocate_ui(egui::vec2(ui.available_width().max(300.0), 220.0), |ui| {
                super::scripts::show_report(ui, report, "chain_editor_preview");
            });
        }
        if save {
            self.status = Some(match self.save() {
                Ok(p) => (
                    true,
                    format!(
                        "Saved as {}. Find it in Farm > Search all > My files.",
                        p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                    ),
                ),
                Err(e) => (false, e),
            });
        }
        if let Some((ok, msg)) = &self.status {
            let color = if *ok { theme::Palette::SUCCESS } else { theme::Palette::DANGER };
            ui.label(RichText::new(msg).small().color(color));
        }
    }
}

/// The line grid with add, move and remove buttons.
fn rows_table(ui: &mut Ui, id: &str, rows: &mut Vec<Row>) {
    let mut remove: Option<usize> = None;
    let mut swap: Option<(usize, usize)> = None;
    egui::Grid::new(id).striped(true).spacing([crate::theme::Space::XS, crate::theme::Space::XXS]).show(ui, |ui| {
        for h in ["#", "Quest", "Map", "Cell", "Pad", "Monsters (comma between)", "Item", "Count", "Quest item", "Reward ID", "Note", ""] {
            ui.label(RichText::new(h).small().color(theme::Palette::TEXT_MUTED));
        }
        ui.end_row();
        let n = rows.len();
        for (i, r) in rows.iter_mut().enumerate() {
            ui.label(RichText::new((i + 1).to_string()).small().monospace());
            ui.add(egui::TextEdit::singleline(&mut r.quest).desired_width(52.0).hint_text("none"));
            ui.add(egui::TextEdit::singleline(&mut r.map).desired_width(96.0).hint_text("map"));
            ui.add(egui::TextEdit::singleline(&mut r.cell).desired_width(56.0));
            ui.add(egui::TextEdit::singleline(&mut r.pad).desired_width(52.0));
            ui.add(egui::TextEdit::singleline(&mut r.monsters).desired_width(170.0).hint_text("Frogzard, Slime"));
            ui.add(egui::TextEdit::singleline(&mut r.item).desired_width(140.0).hint_text("hunt until ready"));
            ui.add(egui::TextEdit::singleline(&mut r.count).desired_width(44.0));
            ui.checkbox(&mut r.temp, "").on_hover_text("The item is a quest (temporary) item");
            ui.add(egui::TextEdit::singleline(&mut r.reward).desired_width(60.0).hint_text("any"));
            ui.add(egui::TextEdit::singleline(&mut r.note).desired_width(120.0));
            ui.horizontal(|ui| {
                if ui.add_enabled(i > 0, egui::Button::new("^").small()).on_hover_text("Move up").clicked() {
                    swap = Some((i, i - 1));
                }
                if ui.add_enabled(i + 1 < n, egui::Button::new("v").small()).on_hover_text("Move down").clicked() {
                    swap = Some((i, i + 1));
                }
                if ui.small_button("x").on_hover_text("Remove this line").clicked() {
                    remove = Some(i);
                }
            });
            ui.end_row();
        }
    });
    if let Some((a, b)) = swap {
        rows.swap(a, b);
    }
    if let Some(i) = remove {
        rows.remove(i);
    }
    if ui.button("Add line").clicked() {
        // A new line starts on the last line's quest and map, the usual next step.
        let mut next = rows.last().cloned().unwrap_or_else(Row::blank);
        next.original = None;
        next.monsters.clear();
        next.item.clear();
        next.count = "1".into();
        next.temp = false;
        next.note.clear();
        rows.push(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grimlite_bot::script_library::chain::MAX_CHAIN_BYTES;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bq-chain-editor-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn maker_targets_and_settings_survive_the_grid() {
        use grimlite_bot::maker::{self, Settings, Until};
        let mut s = ChainStep::new(0, "icestormarena");
        s.monsters.push("*".into());
        s.until = Some(Until::Gold(5000));
        let c = maker::build("Gold", vec![s], Settings { rest: 30, ..Settings::default() }).unwrap();
        let mut editor = ChainEditor::new(PathBuf::new());
        editor.open_chain(&c, None, Vec::new());
        assert_eq!(editor.build().unwrap(), c);
    }

    #[test]
    fn a_chain_over_its_size_limit_is_not_read() {
        let root = temp_root("too-large");
        let path = root.join("Large.bqchain");
        std::fs::File::create(&path).unwrap().set_len(MAX_CHAIN_BYTES as u64 + 1).unwrap();
        let mut ed = ChainEditor::new(root);
        let refused = ed.open_file(&path).unwrap_err();
        assert!(refused.contains("this file is too large"), "{refused}");
        assert!(!ed.open);
    }

    #[test]
    fn editor_saves_a_new_chain_into_my_scripts_and_saves_over_it_after() {
        let root = temp_root("save");
        let mut ed = ChainEditor::new(root.clone());
        ed.open_new();
        ed.name = "Frog run".into();
        ed.story[0] = Row {
            quest: "4".into(),
            map: "farm".into(),
            monsters: "Frogzard".into(),
            item: "Frog Leg".into(),
            count: "5".into(),
            temp: true,
            ..Row::blank()
        };
        let path = ed.save().unwrap();
        assert_eq!(path, root.join(MY_SCRIPTS_DIR).join("Frog run.bqchain"));
        let chain = QuestChain::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(chain.steps[0].count, 5);
        assert!(chain.steps[0].temp);
        // Saving again goes over the same file, never a second copy.
        ed.story[0].count = "6".into();
        assert_eq!(ed.save().unwrap(), path);
        assert_eq!(ed.take_saved(), Some(path.clone()));
        // Reopening shows the same lines.
        let mut again = ChainEditor::new(root.clone());
        again.open_file(&path).unwrap();
        assert_eq!(again.story[0].count, "6");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn editor_refuses_to_save_bad_lines_and_reject_all_drops() {
        let root = temp_root("bad");
        let mut ed = ChainEditor::new(root.clone());
        ed.open_new();
        ed.story[0].map = "farm".into();
        ed.story[0].item = "Frog Leg".into();
        assert!(ed.save().unwrap_err().contains("name the monster"));
        ed.story[0].monsters = "Frogzard".into();
        ed.story[0].count = "lots".into();
        assert!(ed.save().unwrap_err().contains("must be a number"));
        ed.story[0].count = "2".into();
        ed.reject_others = true;
        ed.keep.clear();
        // Lines name an item, so it is kept and this is allowed.
        ed.save().unwrap();
        assert!(!root.join(MY_SCRIPTS_DIR).join("My quest chain (copy 2).bqchain").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
