//! Script, `.gbot`, and quest-chain options: shown in Details, and before a first Run when
//! settings exist.
//!
//! No C# constructor ever runs before an explicit press by the owner, nor before approval while
//! scripts ask (`gate::asks`).
use super::*;
use grimlite_bot::gbot::BotConfig;
use grimlite_bot::engine::relogin::LAST_SERVER;
use grimlite_bot::options::AQW_SERVERS;
use grimlite_bot::script_library::chain::{MAX_COUNT, MAX_PASSES, QuestChain};
use serde_json::Value;
use skua::{OptionField, OptionKind, OptionValues, OptionsForm};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub(super) const DISTRUST_LABEL: &str = "Ask again before running library scripts";

pub(super) enum Action {
    None,
    Review,
    Trade(CsRecord, bool),
    /// Ask again before running scripts from this folder.
    Distrust(String),
    /// Options were saved for `(path, key)`.
    SavedCs(PathBuf, String),
}

struct Approval {
    record: CsRecord,
    allowed: bool,
    /// Why a grant the script held no longer lets it trade.
    dropped: Option<&'static str>,
    has_trades: bool,
    /// Runs because its whole folder is trusted.
    trusted: bool,
}

fn check_options(bot: &Bot, path: &Path, root: &Path, asks: bool) -> Option<Approval> {
    let (report, approval) = skua::preview_cs(path, root).ok()?;
    if report.blocked_reason().is_some() {
        return None;
    }
    let record = approval.record();
    // While nobody is asked there is nothing to grant, take back or ask again about.
    if !asks {
        return Some(Approval { record, allowed: false, dropped: None, has_trades: false, trusted: false });
    }
    let state = ScriptsState::load(&bot.scripts_state_path()).ok()?;
    let now = state.trusted_library_of(&record).and_then(LibraryRead::of);
    let CsCheck::Approved {
        may_trade,
        trade_dropped,
        ..
    } = gate::check_cs_asked_with(&state, &record, now.as_ref())
    else {
        return None;
    };
    let trusted = now.is_some_and(|now| state.trust_covers(&record, &now));
    Some(Approval {
        allowed: may_trade,
        dropped: state
            .cs_trade_grants
            .get(&record.main_sha256)
            .filter(|_| trade_dropped)
            .map(|grant| grant.why_off()),
        has_trades: report.trades(),
        trusted,
        record,
    })
}

/// Inline Options section in Details.
#[derive(Default)]
pub(super) struct Panel {
    selection: Option<(PathBuf, PathBuf)>,
    checking: Option<Receiver<Option<Approval>>>,
    checked: Option<Instant>,
    approved: Option<Approval>,
    form: Option<OptionsForm>,
    job: Option<Receiver<Result<OptionsForm, String>>>,
    message: Option<Result<String, String>>,
}

impl Panel {
    pub(super) fn clear_form(&mut self) {
        self.form = None;
        self.job = None;
        self.message = None;
    }

    fn refresh(&mut self, ctx: &Context, bot: &Arc<Bot>, path: &Path, root: &Path) {
        // Drop both receivers before polling if the selection changed.
        if self.selection.as_ref().is_none_or(|(p, r)| p != path || r != root) {
            *self = Self {
                selection: Some((path.to_owned(), root.to_owned())),
                ..Self::default()
            };
        }
        if let Some(rx) = &self.checking {
            let approved = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
                Ok(result) => result,
            };
            if self.approved.as_ref().map(|a| &a.record.key)
                != approved.as_ref().map(|a| &a.record.key)
            {
                self.form = None;
                self.job = None;
                self.message = None;
            }
            self.approved = approved;
            self.checking = None;
            self.checked = Some(Instant::now());
        }
        if self.checked.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            let (tx, rx) = mpsc::channel();
            let (bot, path, root, ctx) = (
                bot.clone(),
                path.to_owned(),
                root.to_owned(),
                ctx.clone(),
            );
            self.checking = Some(rx);
            let asks = gate::asks();
            std::thread::spawn(move || {
                let _ = tx.send(check_options(&bot, &path, &root, asks));
                ctx.request_repaint();
            });
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        bot: &Arc<Bot>,
        path: &Path,
        root: &Path,
    ) -> Action {
        self.refresh(ui.ctx(), bot, path, root);
        if self.checked.is_none() {
            ui.small("Checking...");
            return Action::None;
        }
        let Some(Approval {
            record,
            allowed,
            dropped,
            has_trades,
            trusted,
        }) = &self.approved
        else {
            if !gate::asks() {
                ui.small("This script cannot run here, so its options cannot be read.");
                return Action::None;
            }
            return if ui.button("Review before setting options").clicked() {
                Action::Review
            } else {
                Action::None
            };
        };
        let mut action = Action::None;
        if let Some(why) = *dropped {
            ui.colored_label(theme::Palette::WARNING, why);
        }
        if *allowed || dropped.is_some() || *has_trades {
            let label = if *allowed {
                "Take back trading"
            } else if dropped.is_some() {
                "Allow trading again"
            } else {
                "Allow trading"
            };
            if ui.button(label).clicked() {
                action = Action::Trade(record.clone(), !allowed);
                self.checking = None;
                self.checked = None;
            }
        }
        if let (true, Some(library)) = (*trusted, &record.library)
            && ui
                .button(DISTRUST_LABEL)
                .on_hover_text("Scripts you approved one by one keep their approval")
                .clicked()
        {
            action = Action::Distrust(library.clone());
            self.checking = None;
            self.checked = None;
        }
        let mut saving = false;
        if let Some(rx) = &self.job {
            match rx.try_recv() {
                Err(TryRecvError::Empty) if self.form.is_none() => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading options...");
                    });
                    return action;
                }
                // The form stays while it saves, so the pane keeps its place.
                Err(TryRecvError::Empty) => saving = true,
                Ok(Ok(form)) => {
                    if self.form.is_some() {
                        self.message = Some(Ok("Options saved.".into()));
                        action = Action::SavedCs(path.to_owned(), record.key.clone());
                    }
                    self.form = Some(form);
                }
                Ok(Err(e)) => self.message = Some(Err(e)),
                Err(_) => self.message = Some(Err("The options reader stopped.".into())),
            }
            if !saving {
                self.job = None;
            }
        }
        let mut request = None;
        if let Some(form) = &mut self.form {
            ui.strong("Options");
            if form.options.is_empty() {
                ui.label("This script has no saved settings to edit.");
            } else {
                ui.push_id((&record.key, path), |ui| {
                    if draw_form(ui, form, saving, self.message.as_ref()) {
                        request = Some(Some(values(form)));
                    }
                });
            }
        } else if ui.button("Options").clicked() {
            request = Some(None);
        }
        if let Some(set) = request {
            let (tx, rx) = mpsc::channel();
            let (bot, path, key, ctx) = (
                bot.clone(),
                path.to_owned(),
                record.key.clone(),
                ui.ctx().clone(),
            );
            self.message = None;
            self.job = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(skua::script_options(&bot, &path, &key, set.as_ref()));
                ctx.request_repaint();
            });
        }
        // With a form on screen the result is drawn beside its Save button.
        if self.form.as_ref().is_none_or(|f| f.options.is_empty())
            && let Some(Err(e)) = &self.message
        {
            ui.colored_label(theme::Palette::DANGER, e);
        }
        action
    }
}

pub(super) fn values(form: &OptionsForm) -> OptionValues {
    form.options
        .iter()
        .map(|o| (format!("{}:{}", o.group, o.name), o.value.clone()))
        .collect()
}

/// The settings that differ from the script's own. Local files store and apply only these, so
/// an untouched setting leaves the script exactly as written.
pub(super) fn changes(form: &OptionsForm) -> OptionValues {
    form.options
        .iter()
        .filter(|o| o.value != o.default)
        .map(|o| (format!("{}:{}", o.group, o.name), o.value.clone()))
        .collect()
}

pub(super) fn default_values(form: &OptionsForm) -> OptionValues {
    form.options
        .iter()
        .map(|o| {
            let def = if o.kind == OptionKind::Enum {
                o.default.replace(' ', "_")
            } else {
                o.default.clone()
            };
            (format!("{}:{}", o.group, o.name), def)
        })
        .collect()
}

pub(super) fn draw_fields(ui: &mut Ui, form: &mut OptionsForm) {
    let mut last = None;
    for (index, field) in form.options.iter_mut().enumerate() {
        if last.as_ref() != Some(&field.group) {
            if field.group != "Options" {
                ui.strong(field.group.replace('_', " "));
            }
            last = Some(field.group.clone());
        }
        ui.push_id(index, |ui| draw_field(ui, field));
    }
}

pub(super) fn draw_form(
    ui: &mut Ui,
    form: &mut OptionsForm,
    saving: bool,
    result: Option<&Result<String, String>>,
) -> bool {
    if saving {
        ui.disable();
    }
    draw_fields(ui, form);
    // One line above the buttons, always there, so nothing moves when the result arrives.
    match result {
        _ if saving => ui.label("Saving options..."),
        Some(Err(e)) => ui.colored_label(theme::Palette::DANGER, e),
        Some(Ok(done)) => ui.colored_label(theme::Palette::SUCCESS, done),
        None => ui.label("Saved options apply from the next run."),
    };
    ui.horizontal_wrapped(|ui| {
        let save = ui.button("Save").clicked();
        if ui.button("Reset to defaults").clicked() {
            for field in &mut form.options {
                field.value.clone_from(&field.default);
            }
        }
        save
    })
    .inner
}

fn is_rule_list(field: &OptionField) -> bool {
    field.group.starts_with("Drops") && (field.name.ends_with("keep") || field.name.ends_with("reject"))
}

fn draw_field(ui: &mut Ui, field: &mut OptionField) {
    let name = if field.display_name.is_empty() {
        &field.name
    } else {
        &field.display_name
    };
    if field.kind != OptionKind::Bool {
        ui.label(name);
    }
    match field.kind {
        OptionKind::Bool => {
            let mut flag = field.value.eq_ignore_ascii_case("true");
            if ui.checkbox(&mut flag, name).changed() {
                field.value = flag.to_string();
            }
        }
        OptionKind::Int => {
            let mut n = field.value.parse::<i32>().unwrap_or_default();
            if ui.add(egui::DragValue::new(&mut n)).changed() {
                field.value = n.to_string();
            }
        }
        OptionKind::String if is_rule_list(field) => {
            ui.text_edit_multiline(&mut field.value);
        }
        OptionKind::String => {
            ui.text_edit_singleline(&mut field.value);
        }
        OptionKind::Enum => {
            egui::ComboBox::from_id_salt("choice")
                .selected_text(field.value.replace('_', " "))
                .show_ui(ui, |ui| {
                    for choice in &field.enum_values {
                        ui.selectable_value(
                            &mut field.value,
                            choice.clone(),
                            choice.replace('_', " "),
                        );
                    }
                });
        }
    }
    if !field.description.is_empty() {
        ui.small(&field.description);
    }
    let kind_label = match field.kind {
        OptionKind::Bool => "Yes/No",
        OptionKind::Int => "Number",
        OptionKind::String => "Text",
        OptionKind::Enum => "Choice",
    };
    let default_shown = if field.default.is_empty() {
        "empty".to_owned()
    } else if field.kind == OptionKind::Enum {
        field.default.replace('_', " ")
    } else {
        field.default.clone()
    };
    ui.label(
        RichText::new(format!("{kind_label} · Default: {default_shown}"))
            .small()
            .color(theme::Palette::TEXT_MUTED),
    );
    ui.add_space(theme::Space::XS);
}

// ---------------------------------------------------------------------------
// Pre-run and card "Options" modal (reused across C#, .gbot, and .bqchain)
// ---------------------------------------------------------------------------

pub(super) enum ModalTarget {
    Cs {
        path: PathBuf,
        record: CsRecord,
        permit_trade: bool,
    },
    Local {
        path: PathBuf,
        raw: String,
        sha256: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditAction {
    None,
    Run,
    Restart,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ModalMode {
    BeforeRun,
    Edit(EditAction),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingSave {
    None,
    SaveOnly,
    SaveAndRun,
    SaveAndRestart,
}

pub(super) struct Modal {
    pub title: String,
    pub target: ModalTarget,
    pub mode: ModalMode,
    pub form: Option<OptionsForm>,
    job: Option<Receiver<Result<OptionsForm, String>>>,
    saving: PendingSave,
    message: Option<Result<String, String>>,
}

pub(super) enum ModalOutcome {
    Open,
    Close,
    RunCs {
        path: PathBuf,
        record: CsRecord,
        permit_trade: bool,
        saved_now: bool,
        has_options: bool,
    },
    RestartCs {
        path: PathBuf,
        record: CsRecord,
        permit_trade: bool,
        has_options: bool,
    },
    RunLocal {
        path: PathBuf,
        raw: String,
        options: Option<OptionValues>,
    },
    SavedLocal,
    SavedCs {
        path: PathBuf,
        key: String,
        has_options: bool,
    },
    Error(String),
}

impl Modal {
    pub(super) fn start_cs(
        ctx: &Context,
        bot: &Arc<Bot>,
        title: String,
        path: PathBuf,
        record: CsRecord,
        permit_trade: bool,
        mode: ModalMode,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let (bot_c, path_c, key_c, ctx_c) = (
            bot.clone(),
            path.clone(),
            record.key.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            let _ = tx.send(skua::script_options(&bot_c, &path_c, &key_c, None));
            ctx_c.request_repaint();
        });
        Self {
            title,
            target: ModalTarget::Cs {
                path,
                record,
                permit_trade,
            },
            mode,
            form: None,
            job: Some(rx),
            saving: PendingSave::None,
            message: None,
        }
    }

    pub(super) fn open_local(
        title: String,
        path: PathBuf,
        raw: String,
        sha256: String,
        form: OptionsForm,
        mode: ModalMode,
    ) -> Self {
        Self {
            title,
            target: ModalTarget::Local {
                path,
                raw,
                sha256,
            },
            mode,
            form: Some(form),
            job: None,
            saving: PendingSave::None,
            message: None,
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &Context,
        bot: &Arc<Bot>,
        root: &Path,
        local_store: &mut SavedOptionsStore,
        local_store_path: &Path,
    ) -> ModalOutcome {
        let mut outcome = ModalOutcome::Open;
        // Poll any in-flight C# options job first so BeforeRun with 0 or already-saved options
        // starts at once without flashing an empty window.
        if let Some(rx) = &self.job {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.job = None;
                    if self.form.is_none() {
                        return ModalOutcome::Error("The options reader stopped.".into());
                    }
                    self.saving = PendingSave::None;
                    self.message = Some(Err("The options reader stopped.".into()));
                }
                Ok(Err(e)) => {
                    self.job = None;
                    if self.form.is_none() {
                        return ModalOutcome::Error(e);
                    }
                    self.saving = PendingSave::None;
                    self.message = Some(Err(e));
                }
                Ok(Ok(form)) => {
                    self.job = None;
                    let saving = std::mem::replace(&mut self.saving, PendingSave::None);
                    let has_options = !form.options.is_empty();
                    if saving != PendingSave::None {
                        if let ModalTarget::Cs {
                            path,
                            record,
                            permit_trade,
                        } = &self.target
                        {
                            if saving == PendingSave::SaveAndRun {
                                return ModalOutcome::RunCs {
                                    path: path.clone(),
                                    record: record.clone(),
                                    permit_trade: *permit_trade,
                                    saved_now: true,
                                    has_options,
                                };
                            }
                            if saving == PendingSave::SaveAndRestart {
                                return ModalOutcome::RestartCs {
                                    path: path.clone(),
                                    record: record.clone(),
                                    permit_trade: *permit_trade,
                                    has_options,
                                };
                            }
                            self.form = Some(form);
                            self.message = Some(Ok("Options saved.".into()));
                            outcome = ModalOutcome::SavedCs {
                                path: path.clone(),
                                key: record.key.clone(),
                                has_options,
                            };
                        }
                    } else if self.mode == ModalMode::BeforeRun && (form.options.is_empty() || form.saved) {
                        if let ModalTarget::Cs {
                            path,
                            record,
                            permit_trade,
                        } = &self.target
                        {
                            return ModalOutcome::RunCs {
                                path: path.clone(),
                                record: record.clone(),
                                permit_trade: *permit_trade,
                                saved_now: form.saved,
                                has_options,
                            };
                        }
                    } else {
                        self.form = Some(form);
                    }
                }
            }
        }

        let mut close = false;
        let mut save_action: Option<(PendingSave, OptionValues)> = None;
        let mut run_defaults = false;
        let busy = self.job.is_some();
        let width = (ctx.content_rect().width() - 32.0).clamp(320.0, 480.0);
        let max_body = (ctx.content_rect().height() - 180.0).clamp(140.0, 420.0);
        let header = format!("Options · {}", self.title);

        egui::Window::new("Script options")
            .id(egui::Id::new("scripts_options_modal"))
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .frame(theme::window_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(width);
                close |= theme::consume_esc_if_focused(ui);
                theme::window_header(ui, &header, None, None, None);
                egui::Frame::NONE
                    .inner_margin(theme::Pad::CARD)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if self.form.is_none() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Reading options...");
                            });
                            ui.add_space(theme::Space::SM);
                            if ui.button("Cancel").clicked() {
                                close = true;
                            }
                            return;
                        }
                        let Some(form) = &mut self.form else { return };
                        if form.options.is_empty() {
                            ui.label("This script has no saved settings to edit.");
                            ui.add_space(theme::Space::SM);
                            if ui.button("Close").clicked() {
                                close = true;
                            }
                            return;
                        }
                        ScrollArea::vertical()
                            .id_salt(("scripts_options_modal_body", &self.title))
                            .max_height(max_body)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if busy {
                                    ui.disable();
                                }
                                draw_fields(ui, form);
                            });
                        ui.add_space(theme::Space::XS);
                        match &self.message {
                            _ if busy => ui.label("Saving options..."),
                            Some(Err(e)) => ui.colored_label(theme::Palette::DANGER, e),
                            Some(Ok(done)) => ui.colored_label(theme::Palette::SUCCESS, done),
                            None if self.mode == ModalMode::BeforeRun => {
                                ui.label("Set options before starting, or run with defaults.")
                            }
                            None if self.mode == ModalMode::Edit(EditAction::Restart) => {
                                ui.label("Save and restart applies changes right away. Save applies from the next run.")
                            }
                            None => ui.label("Saved options apply from the next run."),
                        };
                        ui.add_space(theme::Space::SM);
                        ui.horizontal_wrapped(|ui| {
                            if busy {
                                ui.disable();
                            }
                            match self.mode {
                                ModalMode::BeforeRun => {
                                    if theme::primary_button(
                                        ui,
                                        "Save and run",
                                        [116.0, theme::Space::CONTROL_H_COMPACT],
                                    )
                                    .clicked()
                                    {
                                        save_action = Some((PendingSave::SaveAndRun, values(form)));
                                    }
                                    if theme::secondary_button(
                                        ui,
                                        "Run with defaults",
                                        [132.0, theme::Space::CONTROL_H_COMPACT],
                                    )
                                    .clicked()
                                    {
                                        run_defaults = true;
                                    }
                                    if ui.button("Cancel").clicked() {
                                        close = true;
                                    }
                                }
                                ModalMode::Edit(action) => {
                                    match action {
                                        EditAction::Run => {
                                            if theme::primary_button(
                                                ui,
                                                "Save and run",
                                                [116.0, theme::Space::CONTROL_H_COMPACT],
                                            )
                                            .clicked()
                                            {
                                                save_action = Some((PendingSave::SaveAndRun, values(form)));
                                            }
                                        }
                                        EditAction::Restart => {
                                            if theme::primary_button(
                                                ui,
                                                "Save and restart",
                                                [144.0, theme::Space::CONTROL_H_COMPACT],
                                            )
                                            .clicked()
                                            {
                                                save_action = Some((PendingSave::SaveAndRestart, values(form)));
                                            }
                                        }
                                        EditAction::None => {}
                                    }
                                    if ui.button("Save").clicked() {
                                        save_action = Some((PendingSave::SaveOnly, values(form)));
                                    }
                                    if ui.button("Reset to defaults").clicked() {
                                        for field in &mut form.options {
                                            field.value.clone_from(&field.default);
                                        }
                                    }
                                    if ui.button("Close").clicked() {
                                        close = true;
                                    }
                                }
                            }
                        });
                    });
            });

        if close {
            return ModalOutcome::Close;
        }
        if run_defaults {
            match &self.target {
                ModalTarget::Cs { .. } => {
                    let defaults = self.form.as_ref().map(default_values).unwrap_or_default();
                    // For C# scripts, saving defaults prevents Configure() from immediately asking
                    // "This script has options you have not set. Run it with the defaults?".
                    save_action = Some((PendingSave::SaveAndRun, defaults));
                }
                ModalTarget::Local { path, raw, .. } => {
                    return ModalOutcome::RunLocal {
                        path: path.clone(),
                        raw: raw.clone(),
                        options: None,
                    };
                }
            }
        }
        if let Some((kind, vals)) = save_action {
            match &self.target {
                ModalTarget::Cs { path, record, .. } => {
                    let (tx, rx) = mpsc::channel();
                    let (bot_c, path_c, key_c, ctx_c) = (
                        bot.clone(),
                        path.clone(),
                        record.key.clone(),
                        ctx.clone(),
                    );
                    self.message = None;
                    self.saving = kind;
                    self.job = Some(rx);
                    std::thread::spawn(move || {
                        let _ = tx.send(skua::script_options(
                            &bot_c,
                            &path_c,
                            &key_c,
                            Some(&vals),
                        ));
                        ctx_c.request_repaint();
                    });
                }
                ModalTarget::Local {
                    path,
                    raw,
                    sha256,
                    ..
                } => {
                    let vals = self.form.as_ref().map(changes).unwrap_or_default();
                    match local_store.set_for(root, path, sha256, vals.clone(), local_store_path) {
                        Ok(()) => {
                            if let Some(form) = &mut self.form {
                                form.saved = true;
                            }
                            if kind == PendingSave::SaveAndRun {
                                return ModalOutcome::RunLocal {
                                    path: path.clone(),
                                    raw: raw.clone(),
                                    options: Some(vals),
                                };
                            }
                            self.message = Some(Ok("Options saved.".into()));
                            outcome = ModalOutcome::SavedLocal;
                        }
                        Err(e) => self.message = Some(Err(e)),
                    }
                }
            }
        }
        outcome
    }
}

// ---------------------------------------------------------------------------
// Saved settings store and extractors for `.gbot` bots and `.bqchain` chains
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SavedLocalEntry {
    pub sha256: String,
    pub values: OptionValues,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SavedOptionsStore {
    entries: BTreeMap<String, SavedLocalEntry>,
}

impl SavedOptionsStore {
    pub(super) fn path_for(state_path: &Path) -> PathBuf {
        state_path.with_file_name("script-options.json")
    }

    pub(super) fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&raw).unwrap_or_default()
    }

    fn parse(raw: &str) -> Option<Self> {
        let json: serde_json::Value = serde_json::from_str(raw).ok()?;
        let entries = json.get("entries")?.as_object()?;
        let entries = entries
            .iter()
            .filter_map(|(key, entry)| {
                let sha256 = entry.get("sha256")?.as_str()?.to_owned();
                let values = entry
                    .get("values")?
                    .as_object()?
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect();
                Some((key.clone(), SavedLocalEntry { sha256, values }))
            })
            .collect();
        Some(Self { entries })
    }

    pub(super) fn key_for(root: &Path, path: &Path) -> String {
        let root_c = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let path_c = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Ok(rel) = path_c.strip_prefix(&root_c) {
            format!("lib:{}", rel.to_string_lossy().to_lowercase())
        } else {
            format!("abs:{}", path_c.to_string_lossy())
        }
    }

    pub(super) fn get_for(&self, root: &Path, path: &Path, sha256: &str) -> Option<&OptionValues> {
        let entry = self.entries.get(&Self::key_for(root, path))?;
        entry
            .sha256
            .eq_ignore_ascii_case(sha256)
            .then_some(&entry.values)
    }

    pub(super) fn set_for(
        &mut self,
        root: &Path,
        path: &Path,
        sha256: &str,
        values: OptionValues,
        store_path: &Path,
    ) -> Result<(), String> {
        // Every tab shares this file: merge into what is on disk now, and keep the change in
        // memory only once it is written.
        let mut next = match std::fs::read_to_string(store_path) {
            Ok(raw) => Self::parse(&raw).ok_or("The saved options file is damaged; not overwriting it.")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(format!("Could not read saved options: {e}")),
        };
        next.entries.insert(
            Self::key_for(root, path),
            SavedLocalEntry {
                sha256: sha256.to_ascii_lowercase(),
                values,
            },
        );
        next.save(store_path)?;
        *self = next;
        Ok(())
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("Could not create options folder: {e}"))?;
        }
        let entries: serde_json::Map<String, serde_json::Value> = self
            .entries
            .iter()
            .map(|(key, entry)| {
                (key.clone(), serde_json::json!({ "sha256": entry.sha256, "values": entry.values }))
            })
            .collect();
        let json = serde_json::to_string_pretty(&serde_json::json!({ "entries": entries }))
            .map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| format!("Could not write saved options: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("Could not save options: {e}"))
    }
}

// Each argument is a separate input; a struct would only rename them.
#[allow(clippy::too_many_arguments)]
fn opt_field(
    group: &str,
    name: &str,
    display_name: &str,
    description: &str,
    kind: OptionKind,
    enum_values: Vec<String>,
    default: String,
    saved: Option<&OptionValues>,
) -> OptionField {
    let key = format!("{group}:{name}");
    let value = saved
        .and_then(|s| s.get(&key))
        .cloned()
        .unwrap_or_else(|| default.clone());
    OptionField {
        group: group.to_owned(),
        name: name.to_owned(),
        display_name: display_name.to_owned(),
        description: description.to_owned(),
        kind,
        enum_values,
        default,
        value,
    }
}

fn is_placeholder_follow(name: &str) -> bool {
    let t = name.trim();
    t.is_empty()
        || t.eq_ignore_ascii_case("player")
        || t.eq_ignore_ascii_case("player name")
}

fn parse_raw_json(raw: &str) -> Option<Value> {
    let trimmed = raw.trim_start_matches('\u{feff}');
    serde_json::from_str(trimmed).ok().or_else(|| {
        // Handle trailing commas in older `.gbot` exports just like `BotConfig::from_gbot_json`.
        let mut out = String::with_capacity(trimmed.len());
        let bytes = trimmed.as_bytes();
        let mut in_str = false;
        let mut esc = false;
        for (i, ch) in trimmed.char_indices() {
            if in_str {
                out.push(ch);
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    in_str = false;
                }
                continue;
            }
            if ch == '"' {
                in_str = true;
                out.push(ch);
            } else if ch == ','
                && matches!(
                    bytes[i + 1..].iter().find(|b| !b.is_ascii_whitespace()),
                    Some(b'}' | b']')
                )
            {
                // skip trailing comma
            } else {
                out.push(ch);
            }
        }
        serde_json::from_str(&out).ok()
    })
}

pub(super) fn gbot_options_form(
    raw: &str,
    saved: Option<&OptionValues>,
) -> Result<OptionsForm, String> {
    let cfg = BotConfig::from_gbot_json(raw).map_err(|e| format!("Could not read bot: {e}"))?;
    let json = parse_raw_json(raw);
    let obj = json.as_ref().and_then(Value::as_object);
    let has = |k: &str| obj.is_some_and(|m| m.contains_key(k));

    let mut options = Vec::new();

    if cfg.follow_check || (has("FollowName") && !is_placeholder_follow(&cfg.follow_name)) {
        options.push(opt_field(
            "Follow",
            "follow_check",
            "Follow player",
            "Follow another player while the bot runs",
            OptionKind::Bool,
            Vec::new(),
            cfg.follow_check.to_string(),
            saved,
        ));
        options.push(opt_field(
            "Follow",
            "follow_name",
            "Player to follow",
            "Character name to follow",
            OptionKind::String,
            Vec::new(),
            cfg.follow_name.clone(),
            saved,
        ));
    }

    if has("AutoRelogin")
        || has("AutoReloginAny")
        || has("Server")
        || has("RelogDelay")
        || has("RelogRetryUponFailure")
        || cfg.auto_relogin
    {
        if has("AutoRelogin") || cfg.auto_relogin {
            options.push(opt_field(
                "Auto Relogin",
                "auto_relogin",
                "Auto relogin",
                "Log back in automatically if disconnected",
                OptionKind::Bool,
                Vec::new(),
                cfg.auto_relogin.to_string(),
                saved,
            ));
        }
        if has("Server") || has("AutoRelogin") || cfg.auto_relogin {
            let server = Some(cfg.server.trim()).filter(|s| !s.is_empty()).unwrap_or(LAST_SERVER).to_owned();
            let mut servers: Vec<String> =
                std::iter::once(&LAST_SERVER).chain(AQW_SERVERS).map(|s| (*s).to_owned()).collect();
            if !servers.contains(&server) {
                servers.push(server.clone());
            }
            options.push(opt_field(
                "Auto Relogin",
                "server",
                "Server",
                "Game server to log back into",
                OptionKind::Enum,
                servers,
                server,
                saved,
            ));
        }
        if has("AutoReloginAny") || cfg.auto_relogin_any {
            options.push(opt_field(
                "Auto Relogin",
                "auto_relogin_any",
                "Relogin on AFK",
                "Log out and back in when marked AFK",
                OptionKind::Bool,
                Vec::new(),
                cfg.auto_relogin_any.to_string(),
                saved,
            ));
        }
        if has("RelogDelay") {
            options.push(opt_field(
                "Auto Relogin",
                "relog_delay",
                "Relog delay (ms)",
                "Wait after reconnecting before restarting",
                OptionKind::Int,
                Vec::new(),
                cfg.relog_delay.to_string(),
                saved,
            ));
        }
        if has("RelogRetryUponFailure") {
            options.push(opt_field(
                "Auto Relogin",
                "relog_retry_upon_failure",
                "Retry relogin on failure",
                "Keep trying to reconnect if login fails",
                OptionKind::Bool,
                Vec::new(),
                cfg.relog_retry_upon_failure.to_string(),
                saved,
            ));
        }
    }

    if has("BotDelay") {
        options.push(opt_field(
            "Bot Behavior",
            "bot_delay",
            "Bot delay (ms)",
            "Pause after each step",
            OptionKind::Int,
            Vec::new(),
            cfg.bot_delay.to_string(),
            saved,
        ));
    }
    if has("SkillDelay") {
        options.push(opt_field(
            "Bot Behavior",
            "skill_delay",
            "Skill delay (ms)",
            "Delay between skill casts",
            OptionKind::Int,
            Vec::new(),
            cfg.skill_delay.to_string(),
            saved,
        ));
    }
    if has("RestartUponDeath") {
        options.push(opt_field(
            "Bot Behavior",
            "restart_upon_death",
            "Restart upon death",
            "Start again from step 1 after respawning",
            OptionKind::Bool,
            Vec::new(),
            cfg.restart_upon_death.to_string(),
            saved,
        ));
    }
    if has("RestartOnAFK") || has("RestartOnAfk") {
        options.push(opt_field(
            "Bot Behavior",
            "restart_on_afk",
            "Restart on AFK",
            "Start again from step 1 when marked AFK",
            OptionKind::Bool,
            Vec::new(),
            cfg.restart_on_afk.to_string(),
            saved,
        ));
    }
    if has("SkipDelayIndexIf") {
        options.push(opt_field(
            "Bot Behavior",
            "skip_delay_index_if",
            "Skip delay on Index/If",
            "No pause after conditions, labels and index steps",
            OptionKind::Bool,
            Vec::new(),
            cfg.skip_delay_index_if.to_string(),
            saved,
        ));
    }

    if has("EnablePickup") {
        options.push(opt_field(
            "Drops & Bank",
            "enable_pickup",
            "Pick up listed drops",
            "Accept drops in the bot's drop list",
            OptionKind::Bool,
            Vec::new(),
            cfg.enable_pickup.to_string(),
            saved,
        ));
    }
    if has("EnableRejection") {
        options.push(opt_field(
            "Drops & Bank",
            "enable_rejection",
            "Reject unlisted drops",
            "Decline drops not in the drop list",
            OptionKind::Bool,
            Vec::new(),
            cfg.enable_rejection.to_string(),
            saved,
        ));
    }
    if has("EnablePickupAll") {
        options.push(opt_field(
            "Drops & Bank",
            "enable_pickup_all",
            "Pick up all drops",
            "Accept every drop automatically",
            OptionKind::Bool,
            Vec::new(),
            cfg.enable_pickup_all.to_string(),
            saved,
        ));
    }
    if has("EnablePickupAcTagged") {
        options.push(opt_field(
            "Drops & Bank",
            "enable_pickup_ac_tagged",
            "Pick up AC-tagged drops",
            "Accept AC-tagged drops automatically",
            OptionKind::Bool,
            Vec::new(),
            cfg.enable_pickup_ac_tagged.to_string(),
            saved,
        ));
    }
    if has("InventOnStart") && cfg.invent_on_start {
        options.push(opt_field(
            "Drops & Bank",
            "invent_on_start",
            "Unbank items on start",
            if gate::asks() {
                "Move listed items from bank when starting (needs trade grant)"
            } else {
                "Move listed items from bank when starting"
            },
            OptionKind::Bool,
            Vec::new(),
            cfg.invent_on_start.to_string(),
            saved,
        ));
    }
    if has("BankOnStop") && cfg.bank_on_stop {
        options.push(opt_field(
            "Drops & Bank",
            "bank_on_stop",
            "Bank items on stop",
            if gate::asks() {
                "Move listed items to bank when stopped (needs trade grant)"
            } else {
                "Move listed items to bank when stopped"
            },
            OptionKind::Bool,
            Vec::new(),
            cfg.bank_on_stop.to_string(),
            saved,
        ));
    }
    if let Some(df) = &cfg.drop_filter {
        options.push(opt_field(
            "Drops & Bank",
            "drop_filter_reject_others",
            "Reject everything not kept",
            "Decline all drops that do not match a keep rule",
            OptionKind::Bool,
            Vec::new(),
            df.reject_others.to_string(),
            saved,
        ));
        options.push(opt_field(
            "Drops & Bank",
            "drop_filter_keep",
            "Keep drop rules",
            "Drop names or rules to keep, one per line",
            OptionKind::String,
            Vec::new(),
            df.keep.join("\n"),
            saved,
        ));
        options.push(opt_field(
            "Drops & Bank",
            "drop_filter_reject",
            "Reject drop rules",
            "Drop names or rules to reject, one per line",
            OptionKind::String,
            Vec::new(),
            df.reject.join("\n"),
            saved,
        ));
    }

    if has("InfiniteAttackRange") && cfg.infinite_attack_range {
        options.push(opt_field(
            "Gameplay",
            "infinite_attack_range",
            "Infinite attack range",
            "Attack targets from anywhere in the room",
            OptionKind::Bool,
            Vec::new(),
            cfg.infinite_attack_range.to_string(),
            saved,
        ));
    }
    if has("ProvokeMonsters") && cfg.provoke_monsters {
        options.push(opt_field(
            "Gameplay",
            "provoke_monsters",
            "Provoke monsters",
            "Aggro nearby monsters automatically",
            OptionKind::Bool,
            Vec::new(),
            cfg.provoke_monsters.to_string(),
            saved,
        ));
    }
    if has("EnemyMagnet") && cfg.enemy_magnet {
        options.push(opt_field(
            "Gameplay",
            "enemy_magnet",
            "Enemy magnet",
            "Pull targeted monsters closer",
            OptionKind::Bool,
            Vec::new(),
            cfg.enemy_magnet.to_string(),
            saved,
        ));
    }
    if has("LagKiller") {
        options.push(opt_field(
            "Gameplay",
            "lag_killer",
            "Lag killer",
            "Hide map background to reduce lag",
            OptionKind::Bool,
            Vec::new(),
            cfg.lag_killer.to_string(),
            saved,
        ));
    }
    if has("HidePlayers") {
        options.push(opt_field(
            "Gameplay",
            "hide_players",
            "Hide players",
            "Hide other players on screen",
            OptionKind::Bool,
            Vec::new(),
            cfg.hide_players.to_string(),
            saved,
        ));
    }
    if has("SkipCutscenes") {
        options.push(opt_field(
            "Gameplay",
            "skip_cutscenes",
            "Skip cutscenes",
            "Skip story cutscenes automatically",
            OptionKind::Bool,
            Vec::new(),
            cfg.skip_cutscenes.to_string(),
            saved,
        ));
    }
    if has("DisableAnimations") {
        options.push(opt_field(
            "Gameplay",
            "disable_animations",
            "Disable animations",
            "Disable combat animations",
            OptionKind::Bool,
            Vec::new(),
            cfg.disable_animations.to_string(),
            saved,
        ));
    }
    if has("WalkSpeedEnabled") {
        options.push(opt_field(
            "Gameplay",
            "walk_speed_enabled",
            "Custom walk speed",
            "Override the character walk speed",
            OptionKind::Bool,
            Vec::new(),
            cfg.walk_speed_enabled.to_string(),
            saved,
        ));
    }
    if has("WalkSpeed") {
        options.push(opt_field(
            "Gameplay",
            "walk_speed",
            "Walk speed",
            "Movement speed (normal is 8)",
            OptionKind::Int,
            Vec::new(),
            cfg.walk_speed.to_string(),
            saved,
        ));
    }
    if has("AntiCounter") {
        options.push(opt_field(
            "Gameplay",
            "anti_counter",
            "Anti-counter",
            "Pause attacks during boss counter-attacks",
            OptionKind::Bool,
            Vec::new(),
            cfg.anti_counter.to_string(),
            saved,
        ));
    }

    Ok(OptionsForm {
        storage: "gbot".into(),
        preconfigure: true,
        saved: saved.is_some(),
        options,
    })
}

pub fn apply_gbot_options(cfg: &mut BotConfig, opts: &OptionValues) {
    let as_bool = |v: &str| v.eq_ignore_ascii_case("true");
    if let Some(v) = opts.get("Follow:follow_check") {
        cfg.follow_check = as_bool(v);
    }
    if let Some(v) = opts.get("Follow:follow_name") {
        cfg.follow_name = v.trim().to_owned();
    }
    if let Some(v) = opts.get("Auto Relogin:auto_relogin") {
        cfg.auto_relogin = as_bool(v);
    }
    if let Some(v) = opts.get("Auto Relogin:server")
        && !v.trim().is_empty()
    {
        cfg.server = if v == LAST_SERVER { String::new() } else { v.trim().to_owned() };
    }
    if let Some(v) = opts.get("Auto Relogin:auto_relogin_any") {
        cfg.auto_relogin_any = as_bool(v);
    }
    if let Some(v) = opts.get("Auto Relogin:relog_delay")
        && let Ok(n) = v.trim().parse::<u64>()
    {
        cfg.relog_delay = n.clamp(500, 60_000);
    }
    if let Some(v) = opts.get("Auto Relogin:relog_retry_upon_failure") {
        cfg.relog_retry_upon_failure = as_bool(v);
    }
    if let Some(v) = opts.get("Bot Behavior:bot_delay")
        && let Ok(n) = v.trim().parse::<u64>()
    {
        cfg.bot_delay = n.clamp(0, 60_000);
    }
    if let Some(v) = opts.get("Bot Behavior:skill_delay")
        && let Ok(n) = v.trim().parse::<u64>()
    {
        cfg.skill_delay = n.clamp(0, 60_000);
    }
    if let Some(v) = opts.get("Bot Behavior:restart_upon_death") {
        cfg.restart_upon_death = as_bool(v);
    }
    if let Some(v) = opts.get("Bot Behavior:restart_on_afk") {
        cfg.restart_on_afk = as_bool(v);
    }
    if let Some(v) = opts.get("Bot Behavior:skip_delay_index_if") {
        cfg.skip_delay_index_if = as_bool(v);
    }
    if let Some(v) = opts.get("Drops & Bank:enable_pickup") {
        cfg.enable_pickup = as_bool(v);
    }
    if let Some(v) = opts.get("Drops & Bank:enable_rejection") {
        cfg.enable_rejection = as_bool(v);
    }
    if let Some(v) = opts.get("Drops & Bank:enable_pickup_all") {
        cfg.enable_pickup_all = as_bool(v);
    }
    if let Some(v) = opts.get("Drops & Bank:enable_pickup_ac_tagged") {
        cfg.enable_pickup_ac_tagged = as_bool(v);
    }
    if let Some(v) = opts.get("Drops & Bank:invent_on_start") {
        cfg.invent_on_start &= as_bool(v);
    }
    if let Some(v) = opts.get("Drops & Bank:bank_on_stop") {
        cfg.bank_on_stop &= as_bool(v);
    }
    if let Some(df) = &mut cfg.drop_filter {
        if let Some(v) = opts.get("Drops & Bank:drop_filter_reject_others") {
            df.reject_others = as_bool(v);
        }
        if let Some(v) = opts.get("Drops & Bank:drop_filter_keep") {
            df.keep = split_rules(v);
        }
        if let Some(v) = opts.get("Drops & Bank:drop_filter_reject") {
            df.reject = split_rules(v);
        }
    }
    if let Some(v) = opts.get("Gameplay:infinite_attack_range") {
        cfg.infinite_attack_range &= as_bool(v);
    }
    if let Some(v) = opts.get("Gameplay:provoke_monsters") {
        cfg.provoke_monsters &= as_bool(v);
    }
    if let Some(v) = opts.get("Gameplay:enemy_magnet") {
        cfg.enemy_magnet &= as_bool(v);
    }
    if let Some(v) = opts.get("Gameplay:lag_killer") {
        cfg.lag_killer = as_bool(v);
    }
    if let Some(v) = opts.get("Gameplay:hide_players") {
        cfg.hide_players = as_bool(v);
    }
    if let Some(v) = opts.get("Gameplay:skip_cutscenes") {
        cfg.skip_cutscenes = as_bool(v);
    }
    if let Some(v) = opts.get("Gameplay:disable_animations") {
        cfg.disable_animations = as_bool(v);
    }
    if let Some(v) = opts.get("Gameplay:walk_speed_enabled") {
        cfg.walk_speed_enabled = as_bool(v);
    }
    if let Some(v) = opts.get("Gameplay:walk_speed")
        && let Ok(n) = v.trim().parse::<i32>()
    {
        cfg.walk_speed = n.clamp(1, 99);
    }
    if let Some(v) = opts.get("Gameplay:anti_counter") {
        cfg.anti_counter = as_bool(v);
    }
}

fn split_rules(text: &str) -> Vec<String> {
    text.split('\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn map_room_suffix(map: &str) -> Option<&str> {
    let (_, suffix) = map.rsplit_once('-')?;
    (!suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())).then_some(suffix)
}

fn strip_room_suffix(map: &str) -> &str {
    match map.rsplit_once('-') {
        Some((base, suffix))
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => map,
    }
}

pub(super) fn chain_options_form(
    raw: &str,
    saved: Option<&OptionValues>,
) -> Result<OptionsForm, String> {
    let chain = QuestChain::parse(raw)?;
    let mut options = Vec::new();

    if let Some(farm) = &chain.farm {
        options.push(opt_field(
            "Options",
            "farm_passes",
            "Repeat passes",
            "How many times to repeat the farm section (0 = until Stop)",
            OptionKind::Int,
            Vec::new(),
            farm.passes.to_string(),
            saved,
        ));
    }

    for (i, step) in chain.steps.iter().enumerate() {
        if !step.item.trim().is_empty() {
            options.push(opt_field(
                "Targets",
                &format!("story_{i}"),
                &format!("Target count: {}", step.item),
                "Stop collecting this item at this amount",
                OptionKind::Int,
                Vec::new(),
                step.count.to_string(),
                saved,
            ));
        }
    }
    if let Some(farm) = &chain.farm {
        for (i, step) in farm.steps.iter().enumerate() {
            if !step.item.trim().is_empty() {
                options.push(opt_field(
                    "Targets",
                    &format!("farm_{i}"),
                    &format!("Target count: {}", step.item),
                    "Stop collecting this item at this amount",
                    OptionKind::Int,
                    Vec::new(),
                    step.count.to_string(),
                    saved,
                ));
            }
        }
    }

    let existing_room = chain
        .steps
        .iter()
        .chain(chain.farm.iter().flat_map(|f| &f.steps))
        .find_map(|s| map_room_suffix(&s.map))
        .map(str::to_owned);
    if !chain.steps.is_empty() || chain.farm.is_some() {
        options.push(opt_field(
            "Room",
            "private_room",
            "Use a private room",
            "Join your own copy of each map instead of a public one",
            OptionKind::Bool,
            Vec::new(),
            existing_room.is_some().to_string(),
            saved,
        ));
        options.push(opt_field(
            "Room",
            "room_number",
            "Room number",
            "Room number from 1 to 99999 (used when private room is on)",
            OptionKind::String,
            Vec::new(),
            existing_room.unwrap_or_else(|| "99999".into()),
            saved,
        ));
    }

    if let Some(df) = &chain.drops {
        options.push(opt_field(
            "Drops",
            "reject_others",
            "Reject everything not kept",
            "Decline all drops that do not match a keep rule",
            OptionKind::Bool,
            Vec::new(),
            df.reject_others.to_string(),
            saved,
        ));
        options.push(opt_field(
            "Drops",
            "keep",
            "Keep drop rules",
            "Drop names or rules to keep, one per line",
            OptionKind::String,
            Vec::new(),
            df.keep.join("\n"),
            saved,
        ));
        options.push(opt_field(
            "Drops",
            "reject",
            "Reject drop rules",
            "Drop names or rules to reject, one per line",
            OptionKind::String,
            Vec::new(),
            df.reject.join("\n"),
            saved,
        ));
    }

    Ok(OptionsForm {
        storage: "chain".into(),
        preconfigure: true,
        saved: saved.is_some(),
        options,
    })
}

pub fn apply_chain_options(chain: &mut QuestChain, opts: &OptionValues) {
    if let Some(farm) = &mut chain.farm {
        if let Some(v) = opts.get("Options:farm_passes")
            && let Ok(n) = v.trim().parse::<u32>()
        {
            farm.passes = n.min(MAX_PASSES);
        }
        for (i, step) in farm.steps.iter_mut().enumerate() {
            if let Some(v) = opts.get(&format!("Targets:farm_{i}"))
                && let Ok(n) = v.trim().parse::<u32>()
            {
                step.count = n.clamp(1, MAX_COUNT);
            }
        }
    }
    for (i, step) in chain.steps.iter_mut().enumerate() {
        if let Some(v) = opts.get(&format!("Targets:story_{i}"))
            && let Ok(n) = v.trim().parse::<u32>()
        {
            step.count = n.clamp(1, MAX_COUNT);
        }
    }
    let private = opts.get("Room:private_room").map(|v| v.eq_ignore_ascii_case("true"));
    let number = opts
        .get("Room:room_number")
        .and_then(|r| r.trim().parse::<u32>().ok())
        .filter(|n| (1..=99_999).contains(n));
    if private.is_some() || number.is_some() {
        let existing = chain
            .steps
            .iter()
            .chain(chain.farm.iter().flat_map(|f| &f.steps))
            .find_map(|s| map_room_suffix(&s.map))
            .and_then(|n| n.parse::<u32>().ok());
        let room = number.or(existing).unwrap_or(99_999);
        let farm_steps = chain.farm.iter_mut().flat_map(|f| &mut f.steps);
        for step in chain.steps.iter_mut().chain(farm_steps) {
            let base = strip_room_suffix(&step.map).to_owned();
            match private {
                Some(false) => step.map = base,
                None if map_room_suffix(&step.map).is_none() => {}
                _ if !base.contains('-') => step.map = format!("{base}-{room}"),
                _ => {}
            }
        }
    }
    if let Some(df) = &mut chain.drops {
        if let Some(v) = opts.get("Drops:reject_others") {
            df.reject_others = v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = opts.get("Drops:keep") {
            df.keep = split_rules(v);
        }
        if let Some(v) = opts.get("Drops:reject") {
            df.reject = split_rules(v);
        }
    }
}

pub(super) fn local_form_for(
    path: &Path,
    format: ScriptFormat,
    raw: &str,
    saved: Option<&OptionValues>,
) -> Result<OptionsForm, String> {
    match format {
        ScriptFormat::Gbot => gbot_options_form(raw, saved),
        ScriptFormat::Chain => chain_options_form(raw, saved),
        ScriptFormat::SkuaCs | ScriptFormat::Lua => Ok(OptionsForm {
            storage: String::new(),
            preconfigure: false,
            saved: true,
            options: Vec::new(),
        }),
    }
    .map_err(|e| format!("{}: {e}", path.shown()))
}

pub(super) fn local_has_options(path: &Path, format: ScriptFormat) -> bool {
    if !matches!(format, ScriptFormat::Gbot | ScriptFormat::Chain) {
        return false;
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    local_form_for(path, format, &raw, None).is_ok_and(|f| !f.options.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn options_form_edits_bool_int_string_and_enum_and_resets_groups() {
        let form: OptionsForm = serde_json::from_str(
            r#"{
            "storage":"Farm","preconfigure":true,"options":[
            {"group":"Options","name":"flag","displayName":"Buy","description":"","type":"bool","enumValues":[],"default":"False","value":"True"},
            {"group":"Options","name":"qty","displayName":"Count","description":"Target quantity","type":"int","enumValues":[],"default":"1","value":"25"},
            {"group":"Route","name":"map","displayName":"Map","description":"","type":"string","enumValues":[],"default":"home","value":"battleon"},
            {"group":"Route","name":"mode","displayName":"Mode","description":"","type":"enum","enumValues":["Any","Gold_only"],"default":"Any","value":"Gold_only"}
        ]}"#,
        )
        .unwrap();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(360.0, 620.0))
            .build_ui_state(
                |ui, state: &mut (OptionsForm, OptionValues)| {
                    if draw_form(ui, &mut state.0, false, None) {
                        state.1 = values(&state.0);
                    }
                },
                (form, OptionValues::new()),
            );
        harness.run_steps(2);
        harness.get_by_label("Target quantity");
        harness.get_by_label("Route");
        harness.get_by_label("Mode");
        harness.get_by_label("Number · Default: 1");
        harness.get_by_label("Choice · Default: Any");
        harness.get_by_label("Buy").click();
        harness.run_steps(2);
        use egui::accesskit::Role;
        harness.get_by_role(Role::SpinButton).click();
        harness.run_steps(2);
        harness.get_by_role(Role::SpinButton).type_text("37");
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        harness.get_by_role(Role::TextInput).click();
        harness.run_steps(2);
        harness.key_press(egui::Key::End);
        harness.get_by_role(Role::TextInput).type_text("town");
        harness.run_steps(2);
        harness.get_by_role(Role::ComboBox).click();
        harness.run_steps(3);
        harness.get_by_label("Any").click();
        harness.run_steps(3);
        harness.get_by_label("Save").click();
        harness.run_steps(2);
        let saved = &harness.state().1;
        assert_eq!(saved["Options:flag"], "false");
        assert_eq!(saved["Options:qty"], "37");
        assert_eq!(saved["Route:map"], "battleontown");
        assert_eq!(saved["Route:mode"], "Any");
        harness.get_by_label("Reset to defaults").click();
        harness.run_steps(2);
        let defaults = values(&harness.state().0);
        assert_eq!(defaults["Options:qty"], "1");
        assert_eq!(defaults["Route:map"], "home");
        assert_eq!(defaults["Route:mode"], "Any");
        assert_eq!(
            harness.state().1["Options:qty"], "37",
            "reset waits for Save"
        );
    }

    #[test]
    fn first_preview_frame_has_no_actions() {
        let bot = Bot::new();
        let harness = egui_kittest::Harness::new_ui(|ui| {
            Panel::default().show(ui, &bot, Path::new("missing.cs"), Path::new("."));
        });
        harness.get_by_label("Checking...");
        assert!(harness.query_by_role(egui::accesskit::Role::Button).is_none());
    }

    /// While nothing is asked before a script runs, a script nobody approved has its options open
    /// and nothing to approve, trust or allow.
    #[test]
    fn options_need_no_approval_while_nothing_is_asked() {
        let root = std::env::temp_dir().join(format!("bq-panel-unasked-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let script = root.join("Entry.cs");
        std::fs::write(root.join("CoreBots.cs"), "class CoreBots {}").unwrap();
        std::fs::write(&script, "class Entry { void M() { Bot.Shops.Load(12); } }").unwrap();
        let bot = Bot::new();
        bot.set_scripts_state_path(Some(root.join("state.json")));
        let mut panel = Panel::default();
        let ctx = Context::default();
        let start = Instant::now();
        panel.refresh(&ctx, &bot, &script, &root);
        while panel.checking.is_some() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
            panel.refresh(&ctx, &bot, &script, &root);
        }
        assert!(panel.approved.is_some());
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, panel: &mut Panel| {
                panel.show(ui, &bot, &script, &root);
            },
            panel,
        );
        harness.run_steps(2);
        harness.get_by_label("Options");
        for gone in ["Allow trading", "Allow trading again", "Take back trading", DISTRUST_LABEL] {
            assert!(harness.query_by_label(gone).is_none(), "{gone}");
        }
        drop(harness);
        assert!(!root.join("state.json").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn options_follow_current_approval_and_discard_a_stale_form() {
        let _ask = grimlite_bot::script_library::gate::switch::ask_in_this_thread();
        let root = std::env::temp_dir().join(format!("bq-panel-options-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let helper = root.join("CoreBots.cs");
        let script = root.join("Entry.cs");
        std::fs::write(&helper, "class CoreBots {}").unwrap();
        std::fs::write(
            &script,
            "//cs_include Scripts/CoreBots.cs\nclass Entry { void M() { Bot.Shops.Load(12); } }",
        )
        .unwrap();
        let bot = Bot::new();
        bot.set_scripts_state_path(Some(root.join("state.json")));
        let mut panel = Panel::default();
        let ctx = Context::default();
        let finish = |panel: &mut Panel| {
            let start = Instant::now();
            while panel.checking.is_some() {
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
                panel.refresh(&ctx, &bot, &script, &root);
            }
        };
        panel.refresh(&ctx, &bot, &script, &root);
        assert!(panel.checking.is_some() && panel.checked.is_none());
        finish(&mut panel);
        assert!(panel.approved.is_none());
        let mut state = ScriptsState::new_empty();
        state.approve_cs(&skua::cs_approval(&script, &root).unwrap().record());
        state.save(&bot.scripts_state_path()).unwrap();
        panel.checked = None;
        panel.refresh(&ctx, &bot, &script, &root);
        finish(&mut panel);
        assert!(panel.approved.is_some());
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, panel: &mut Panel| {
                panel.show(ui, &bot, &script, &root);
            },
            panel,
        );
        harness.run_steps(2);
        harness.get_by_label("Allow trading");
        harness.get_by_label("Options");
        let panel = harness.state_mut();
        panel.form = Some(OptionsForm {
            storage: "test".into(),
            preconfigure: true,
            saved: false,
            options: vec![],
        });
        std::fs::write(&helper, "class Changed {}").unwrap();
        panel.checked = Some(Instant::now() - Duration::from_secs(4));
        panel.refresh(&ctx, &bot, &script, &root);
        assert!(panel.approved.is_some() && panel.form.is_some() && panel.checking.is_some());
        finish(panel);
        assert!(panel.approved.is_none() && panel.form.is_none());
        // Even an already queued result cannot approve another selection.
        let (tx, rx) = mpsc::channel();
        panel.checking = Some(rx);
        std::fs::write(&helper, "class CoreBots {}").unwrap();
        tx.send(Some(check_options(&bot, &script, &root, true).unwrap()))
            .unwrap();
        panel.refresh(&ctx, &bot, &helper, &root);
        assert!(panel.checked.is_none() && panel.approved.is_none());
        assert!(tx.send(None).is_err());
        panel
            .checking
            .take()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn library_trust_can_be_taken_back_from_the_options() {
        use egui_kittest::kittest::Queryable;
        let root = std::env::temp_dir().join(format!("bq-options-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::write(root.join("lib/CoreBots.cs"), "class CoreBots {}").unwrap();
        let record = skua::cs_approval(&root.join("lib/CoreBots.cs"), &root.join("lib"))
            .unwrap()
            .record();
        let library = record
            .library
            .clone()
            .expect("the script sits in the library");
        for trusted in [false, true] {
            let panel = Panel {
                selection: Some((root.join("lib/CoreBots.cs"), root.clone())),
                checked: Some(Instant::now() + Duration::from_secs(60)),
                approved: Some(Approval {
                    record: record.clone(),
                    allowed: false,
                    dropped: None,
                    has_trades: false,
                    trusted,
                }),
                form: Some(OptionsForm {
                    storage: "test".into(),
                    preconfigure: true,
                    saved: false,
                    options: vec![],
                }),
                ..Panel::default()
            };
            let bot = Bot::new();
            let (script, root) = (root.join("lib/CoreBots.cs"), root.clone());
            let mut harness = egui_kittest::Harness::new_ui_state(
                |ui, (panel, taken): &mut (Panel, Option<String>)| {
                    if let Action::Distrust(l) = panel.show(ui, &bot, &script, &root) {
                        *taken = Some(l);
                    }
                },
                (panel, None),
            );
            harness.run_steps(2);
            assert_eq!(harness.query_by_label(DISTRUST_LABEL).is_some(), trusted);
            if trusted {
                harness.get_by_label(DISTRUST_LABEL).click();
                harness.run_steps(2);
                assert_eq!(harness.state().1.as_deref(), Some(library.as_str()));
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn gbot_and_chain_options_extract_and_apply_without_losing_approval() {
        let gbot = r#"{
            "Author":"t",
            "Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, x","Delay":5}]},
            "Server":{"sName":"Yokai (SEA)"},
            "AutoRelogin":true,
            "BotDelay":1000,
            "FollowCheck":true,
            "FollowName":"Player"
        }"#;
        let form = gbot_options_form(gbot, None).unwrap();
        assert!(!form.saved);
        assert!(form.options.iter().any(|o| o.name == "server" && o.default == "Yokai (SEA)"));
        assert!(form.options.iter().any(|o| o.name == "bot_delay" && o.default == "1000"));
        assert!(form.options.iter().any(|o| o.name == "follow_name" && o.default == "Player"));

        let mut vals = values(&form);
        vals.insert("Auto Relogin:server".into(), "Artix".into());
        vals.insert("Bot Behavior:bot_delay".into(), "650".into());
        vals.insert("Follow:follow_name".into(), "Hero".into());

        let mut cfg = BotConfig::from_gbot_json(gbot).unwrap();
        apply_gbot_options(&mut cfg, &vals);
        assert_eq!(cfg.server, "Artix");
        assert_eq!(cfg.bot_delay, 650);
        assert_eq!(cfg.follow_name, "Hero");

        // Plain minimal `.gbot` has no settings.
        let minimal = r#"{"Author":"t","Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, x","Delay":5}]}}"#;
        assert!(gbot_options_form(minimal, None).unwrap().options.is_empty());

        // Quest chain settings extract passes, item counts, and private room.
        let mut chain = QuestChain::new("Test");
        let mut step = grimlite_bot::script_library::chain::ChainStep::new(0, "battleon-1234");
        step.monsters = vec!["Slime".into()];
        step.item = "Slime Goo".into();
        step.count = 10;
        chain.farm = Some(grimlite_bot::script_library::chain::FarmSection {
            steps: vec![step],
            passes: 2,
        });
        let raw_chain = chain.to_json();
        let cform = chain_options_form(&raw_chain, None).unwrap();
        assert!(cform.options.iter().any(|o| o.name == "farm_passes" && o.default == "2"));
        assert!(cform.options.iter().any(|o| o.name == "farm_0" && o.default == "10"));
        assert!(cform.options.iter().any(|o| o.name == "private_room" && o.default == "true"));
        assert!(cform.options.iter().any(|o| o.name == "room_number" && o.default == "1234"));
        let mut cvals = values(&cform);
        cvals.insert("Options:farm_passes".into(), "5".into());
        cvals.insert("Targets:farm_0".into(), "25".into());
        cvals.insert("Room:room_number".into(), "54321".into());
        apply_chain_options(&mut chain, &cvals);
        assert_eq!(chain.farm.as_ref().unwrap().passes, 5);
        assert_eq!(chain.farm.as_ref().unwrap().steps[0].count, 25);
        assert_eq!(chain.farm.as_ref().unwrap().steps[0].map, "battleon-54321");
    }

    #[test]
    fn a_bot_that_names_no_server_shows_the_last_one_joined_and_keeps_naming_none() {
        for (server, shown) in [("", LAST_SERVER), (r#""Server":{"sName":"Artix"},"#, "Artix")] {
            let raw = format!(r#"{{{server}"AutoRelogin":true,"Commands":{{"$values":[]}}}}"#);
            let form = gbot_options_form(&raw, None).unwrap();
            let field = form.options.iter().find(|o| o.name == "server").unwrap();
            assert_eq!((field.value.as_str(), field.enum_values[0].as_str()), (shown, LAST_SERVER));
            let mut cfg = BotConfig::from_gbot_json(&raw).unwrap();
            let before = cfg.server.clone();
            apply_gbot_options(&mut cfg, &values(&form));
            assert_eq!(cfg.server, before, "a form nobody changed changes nothing");
            // And it can be picked again after a named one.
            cfg.server = "Twilly".into();
            let picked = [("Auto Relogin:server".to_owned(), LAST_SERVER.to_owned())].into();
            apply_gbot_options(&mut cfg, &picked);
            assert_eq!(cfg.server, "");
        }
    }

    #[test]
    fn saved_settings_cannot_add_bank_moves_or_tweaks_the_file_lacks() {
        let raw = r#"{"Author":"t","Commands":{"$values":[]},"Items":["Gold Voucher"],"InventOnStart":false,
            "BankOnStop":false,"EnemyMagnet":false,"InfiniteAttackRange":false,"ProvokeMonsters":false}"#;
        let names = ["invent_on_start", "bank_on_stop", "enemy_magnet", "infinite_attack_range", "provoke_monsters"];
        let form = gbot_options_form(raw, None).unwrap();
        assert!(!form.options.iter().any(|o| names.contains(&o.name.as_str())));
        let saved: OptionValues = [
            "Drops & Bank:invent_on_start",
            "Drops & Bank:bank_on_stop",
            "Gameplay:enemy_magnet",
            "Gameplay:infinite_attack_range",
            "Gameplay:provoke_monsters",
        ]
        .into_iter()
        .map(|k| (k.to_owned(), "true".to_owned()))
        .collect();
        let mut cfg = BotConfig::from_gbot_json(raw).unwrap();
        apply_gbot_options(&mut cfg, &saved);
        assert!(!cfg.invent_on_start && !cfg.bank_on_stop);
        assert!(!cfg.enemy_magnet && !cfg.infinite_attack_range && !cfg.provoke_monsters);
    }

    #[test]
    fn unchanged_settings_leave_rooms_and_comma_rules_alone() {
        use grimlite_bot::script_library::chain::{ChainStep, FarmSection};
        let step = |map: &str| {
            let mut s = ChainStep::new(0, map);
            s.monsters = vec!["Slime".into()];
            s.item = "Goo".into();
            s
        };
        let mut chain = QuestChain::new("Test");
        chain.farm = Some(FarmSection { steps: vec![step("battleon"), step("yulgar-1234")], passes: 1 });
        chain.drops = Some(grimlite_bot::drop_filter::DropFilter {
            keep: vec!["Sword, Rusty".into()],
            ..Default::default()
        });
        let form = chain_options_form(&chain.to_json(), None).unwrap();
        assert!(changes(&form).is_empty());
        let mut same = chain.clone();
        apply_chain_options(&mut same, &changes(&form));
        assert_eq!(same, chain);

        let number = OptionValues::from([("Room:room_number".to_owned(), "77".to_owned())]);
        apply_chain_options(&mut same, &number);
        let maps: Vec<_> = same.farm.as_ref().unwrap().steps.iter().map(|s| s.map.as_str()).collect();
        assert_eq!(maps, ["battleon", "yulgar-77"]);

        let keep = OptionValues::from([("Drops:keep".to_owned(), "Sword, Rusty\nShield".to_owned())]);
        apply_chain_options(&mut same, &keep);
        assert_eq!(same.drops.unwrap().keep, ["Sword, Rusty", "Shield"]);
    }

    #[test]
    fn a_failed_save_is_forgotten_and_tabs_do_not_erase_each_other() {
        let dir = std::env::temp_dir().join(format!("bq-opt-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store_path = dir.join("script-options.json");
        let (one, two, sha) = (dir.join("One.gbot"), dir.join("Two.gbot"), "a".repeat(64));
        let mut first = SavedOptionsStore::load(&store_path);
        let mut second = SavedOptionsStore::load(&store_path);
        first.set_for(&dir, &one, &sha, OptionValues::new(), &store_path).unwrap();
        second.set_for(&dir, &two, &sha, OptionValues::new(), &store_path).unwrap();
        let disk = SavedOptionsStore::load(&store_path);
        assert!(disk.get_for(&dir, &one, &sha).is_some() && disk.get_for(&dir, &two, &sha).is_some());

        // A file where the folder should be makes the write fail.
        let blocked = dir.join("One.gbot.d");
        std::fs::write(&blocked, "").unwrap();
        let mut store = SavedOptionsStore::default();
        assert!(store.set_for(&dir, &one, &sha, OptionValues::new(), &blocked.join("x.json")).is_err());
        assert!(store.get_for(&dir, &one, &sha).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_options_store_rejects_mismatched_sha256_and_persists() {
        let dir = std::env::temp_dir().join(format!("bq-opt-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store_path = dir.join("script-options.json");
        let script = dir.join("MyBot.gbot");
        let mut store = SavedOptionsStore::load(&store_path);
        let mut vals = OptionValues::new();
        vals.insert("Bot Behavior:bot_delay".into(), "750".into());
        store
            .set_for(&dir, &script, &"a".repeat(64), vals.clone(), &store_path)
            .unwrap();

        let reloaded = SavedOptionsStore::load(&store_path);
        assert_eq!(reloaded.get_for(&dir, &script, &"a".repeat(64)), Some(&vals));
        assert_eq!(
            reloaded.get_for(&dir, &script, &"b".repeat(64)),
            None,
            "changed file hash must not reuse old saved options"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn modal_before_run_waits_for_save_and_run_or_run_with_defaults() {
        let dir = std::env::temp_dir().join(format!("bq-opt-modal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store_path = dir.join("script-options.json");
        let script = dir.join("Bot.gbot");
        let raw = r#"{"Author":"t","Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, x","Delay":5}]},"BotDelay":1000}"#;
        let sha = sha256_hex(raw.as_bytes());
        let bot = Bot::new();

        // 1) Pressing "Save and run" saves the edited value and emits RunLocal with it.
        let form = gbot_options_form(raw, None).unwrap();
        let modal = Modal::open_local(
            "Bot".into(),
            script.clone(),
            raw.into(),
            sha.clone(),
            form,
            ModalMode::BeforeRun,
        );
        let store = SavedOptionsStore::default();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(640.0, 480.0))
            .build_ui_state(
                |ui, (modal, store, outcome): &mut (Option<Modal>, SavedOptionsStore, Option<ModalOutcome>)| {
                    if let Some(m) = modal {
                        match m.show(ui.ctx(), &bot, &dir, store, &store_path) {
                            ModalOutcome::Open => {}
                            other => {
                                *modal = None;
                                *outcome = Some(other);
                            }
                        }
                    }
                },
                (Some(modal), store, None),
            );
        harness.run_steps(2);
        assert!(harness.state().2.is_none(), "nothing starts until a button is pressed");
        harness.get_by_label("Save and run");
        harness.get_by_label("Run with defaults");
        harness.get_by_label("Number · Default: 1000");

        use egui::accesskit::Role;
        harness.get_by_role(Role::SpinButton).click();
        harness.run_steps(2);
        harness.get_by_role(Role::SpinButton).type_text("450");
        harness.key_press(egui::Key::Enter);
        harness.run_steps(2);
        harness.get_by_label("Save and run").click();
        harness.run_steps(2);
        let Some(ModalOutcome::RunLocal { options: Some(opts), .. }) = &harness.state().2 else {
            panic!("expected RunLocal after Save and run");
        };
        assert_eq!(opts.get("Bot Behavior:bot_delay").map(String::as_str), Some("450"));
        assert!(harness.state().1.get_for(&dir, &script, &sha).is_some());

        // 2) Pressing "Run with defaults" runs with default 1000 even after editing the field.
        let form2 = gbot_options_form(raw, None).unwrap();
        let store2 = SavedOptionsStore::default();
        let modal2 = Modal::open_local(
            "Bot".into(),
            script,
            raw.into(),
            sha,
            form2,
            ModalMode::BeforeRun,
        );
        let mut h2 = egui_kittest::Harness::builder()
            .with_size(egui::vec2(640.0, 480.0))
            .build_ui_state(
                |ui, (modal, store, outcome): &mut (Option<Modal>, SavedOptionsStore, Option<ModalOutcome>)| {
                    if let Some(m) = modal {
                        match m.show(ui.ctx(), &bot, &dir, store, &store_path) {
                            ModalOutcome::Open => {}
                            other => {
                                *modal = None;
                                *outcome = Some(other);
                            }
                        }
                    }
                },
                (Some(modal2), store2, None),
            );
        h2.run_steps(2);
        h2.get_by_role(Role::SpinButton).click();
        h2.run_steps(2);
        h2.get_by_role(Role::SpinButton).type_text("999");
        h2.key_press(egui::Key::Enter);
        h2.run_steps(2);
        h2.get_by_label("Run with defaults").click();
        h2.run_steps(2);
        // Nothing is applied, so the script runs exactly as written.
        assert!(matches!(&h2.state().2, Some(ModalOutcome::RunLocal { options: None, .. })));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn options_modal_shows_save_and_restart_only_for_running_cs_script() {
        let dir = std::env::temp_dir().join(format!("bq-opts-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store_path = dir.join("script-options.json");
        let script = dir.join("Farm.cs");
        std::fs::write(&script, "// cs").unwrap();
        let bot = Bot::new();

        let make_form = || OptionsForm {
            storage: "Farm".into(),
            preconfigure: false,
            saved: true,
            options: vec![OptionField {
                group: "Options".into(),
                name: "qty".into(),
                display_name: "Count".into(),
                description: "Target count".into(),
                kind: OptionKind::Int,
                enum_values: Vec::new(),
                default: "1".into(),
                value: "10".into(),
            }],
        };

        let make_record = || CsRecord {
            key: "a".repeat(64),
            main_sha256: "a".repeat(64),
            includes: Vec::new(),
            risks: BTreeMap::new(),
            library: None,
        };

        let build = |action: EditAction| {
            let modal = Modal {
                title: "Farm".into(),
                target: ModalTarget::Cs {
                    path: script.clone(),
                    record: make_record(),
                    permit_trade: true,
                },
                mode: ModalMode::Edit(action),
                form: Some(make_form()),
                job: None,
                saving: PendingSave::None,
                message: None,
            };
            egui_kittest::Harness::builder()
                .with_size(egui::vec2(640.0, 480.0))
                .build_ui_state(
                    |ui, (modal, store): &mut (Option<Modal>, SavedOptionsStore)| {
                        if let Some(m) = modal {
                            let _ = m.show(ui.ctx(), &bot, &dir, store, &store_path);
                        }
                    },
                    (Some(modal), SavedOptionsStore::default()),
                )
        };

        // Running this script: show "Save and restart" alongside "Save".
        let mut h_restart = build(EditAction::Restart);
        h_restart.run_steps(2);
        h_restart.get_by_label("Save and restart");
        h_restart.get_by_label("Save");
        assert!(h_restart.query_by_label("Save and run").is_none());

        // Another script running: show "Save", hide both "Save and restart" and "Save and run".
        let mut h_none = build(EditAction::None);
        h_none.run_steps(2);
        h_none.get_by_label("Save");
        assert!(h_none.query_by_label("Save and restart").is_none());
        assert!(h_none.query_by_label("Save and run").is_none());

        // Idle: show "Save and run" alongside "Save".
        let mut h_run = build(EditAction::Run);
        h_run.run_steps(2);
        h_run.get_by_label("Save and run");
        h_run.get_by_label("Save");
        assert!(h_run.query_by_label("Save and restart").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
