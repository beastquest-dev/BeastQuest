//! Compact Account Manager window for saving AQW credentials, filling the login form,
//! or triggering direct login when the player is logged out.

use crate::show_detached_window_sized;
use crate::theme::{self, Palette};
use crate::screen_secrets::{ScreenSecret, mark};
use egui::{Context, RichText, Stroke, TextEdit, Ui};
use grimlite_bot::Bot;
use grimlite_bot::host::FlashArg;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const ACCOUNTS_FILE_NAME: &str = "saved_accounts.json";
const ACCOUNTS_KEY_FILE_NAME: &str = ".accounts.key";
const ENCRYPTED_PREFIX: &str = "GRIMLITE_ACCOUNTS_V1:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedAccount {
    pub username: String,
    pub password: String,
}

/// Request emitted by `AccountsWindow` to multi-launch one or more accounts into tabs and auto-login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchAccountSpec {
    pub username: String,
    pub password: String,
    pub server: String,
    pub then_run_last: bool,
}

#[derive(Default)]
struct ImportedForm {
    username: String,
    password: String,
}

pub struct AccountsWindow {
    bot: Arc<Bot>,
    pub open: bool,
    was_open: bool,

    accounts: Vec<SavedAccount>,
    filter: String,
    revealed_rows: HashSet<String>,
    selected_accounts: HashSet<String>,
    selected_server: String,
    pending_launches: Vec<LaunchAccountSpec>,
    pending_delete: Option<(usize, String)>,

    add_username: String,
    add_password: String,
    show_add_password: bool,
    status: String,

    pending_import: Arc<Mutex<Option<ImportedForm>>>,

    /// Where the list and its key live.
    files: AccountFiles,
    /// Set while the saved list cannot be read. Nothing is written until the user retries
    /// successfully or starts a new list.
    load_error: Option<LoadFailure>,
    confirm_start_new: bool,
    /// Cached `last-scripts.json` loaded when the window opens, for hover text without per-frame disk I/O.
    last_scripts_cache: crate::tools::scripts::last_script::LastScriptStore,
}

/// The saved list and the key that unlocks it.
#[derive(Clone, Debug)]
struct AccountFiles {
    list: PathBuf,
    key: PathBuf,
}

impl AccountFiles {
    fn standard() -> Self {
        Self {
            list: accounts_file_path(),
            key: accounts_key_path(),
        }
    }

    fn load(&self) -> Result<Vec<SavedAccount>, LoadFailure> {
        load_accounts_in(&self.list, &self.key)
    }

    fn save(&self, accounts: &[SavedAccount]) -> io::Result<()> {
        save_accounts_in(&self.list, &self.key, accounts)
    }
}

/// Why the saved accounts could not be read, and which file is at fault.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LoadFailure {
    path: PathBuf,
    reason: String,
}

impl AccountsWindow {
    /// Whether a saved or typed password is on screen right now (a screenshot is refused then).
    pub fn is_showing_secret(&self) -> bool {
        self.open && (!self.revealed_rows.is_empty() || self.show_add_password)
    }

    pub fn new(bot: Arc<Bot>) -> Self {
        Self::with_files(bot, AccountFiles::standard())
    }

    fn with_files(bot: Arc<Bot>, files: AccountFiles) -> Self {
        let mut window = Self {
            bot,
            open: false,
            was_open: false,
            accounts: Vec::new(),
            filter: String::new(),
            revealed_rows: HashSet::new(),
            selected_accounts: HashSet::new(),
            selected_server: "Yorumi".to_string(),
            pending_launches: Vec::new(),
            pending_delete: None,
            add_username: String::new(),
            add_password: String::new(),
            show_add_password: false,
            status: String::new(),
            pending_import: Arc::new(Mutex::new(None)),
            files,
            load_error: None,
            confirm_start_new: false,
            last_scripts_cache: crate::tools::scripts::last_script::LastScriptStore::default(),
        };
        window.reload();
        window
    }

    /// Reads the list from disk. A list that cannot be read shows an error and blocks saving; it
    /// never turns into an empty list that the next save would write over.
    fn reload(&mut self) {
        match self.files.load() {
            Ok(list) => {
                self.accounts = list;
                self.load_error = None;
                // A list that reads is never renamed aside.
                self.confirm_start_new = false;
            }
            Err(failure) => self.set_load_error(failure),
        }
    }

    fn set_load_error(&mut self, failure: LoadFailure) {
        self.accounts.clear();
        self.selected_accounts.clear();
        self.revealed_rows.clear();
        self.pending_delete = None;
        self.load_error = Some(failure);
    }

    /// Writes the list, unless the saved list could not be read.
    fn persist(&self) -> io::Result<()> {
        if self.load_error.is_some() {
            return Err(io::Error::other(
                "the saved list could not be read; retry or start a new list first",
            ));
        }
        self.files.save(&self.accounts)
    }

    /// Moves the unreadable list and its key aside (never deletes them) and starts empty.
    fn start_new_list(&mut self) {
        match start_new_list_in(&self.files.list, &self.files.key) {
            Ok(moved) => {
                self.accounts.clear();
                self.load_error = None;
                let names: Vec<String> = moved
                    .iter()
                    .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .collect();
                self.status = if names.is_empty() {
                    "Started a new list".to_string()
                } else {
                    format!("Started a new list. Old files kept as {}", names.join(", "))
                };
            }
            Err(e) => self.status = format!("Could not move the old files aside: {e}"),
        }
    }

    /// Moves the account shown at `from` to where the one shown at `to` is, and saves the list.
    /// The move is made on what is on disk now, so accounts saved in another tab are kept.
    fn move_account(&mut self, from: usize, to: usize) {
        let (Some(moved), Some(onto)) = (self.accounts.get(from), self.accounts.get(to)) else {
            return;
        };
        let (moved, onto) = (moved.username.clone(), onto.username.clone());
        self.pending_delete = None;
        self.reload();
        if self.load_error.is_some() {
            self.status = "Not moved: the saved list could not be read".to_string();
            return;
        }
        let find = |name: &str| self.accounts.iter().position(|a| a.username.eq_ignore_ascii_case(name));
        let (Some(from), Some(to)) = (find(&moved), find(&onto)) else {
            self.status = format!("Not moved: '{moved}' or '{onto}' was changed in another tab");
            return;
        };
        if reorder_account(&mut self.accounts, from, to) {
            let saved = self.persist();
            self.status = save_status(saved, format!("Moved '{moved}'"));
        }
    }

    fn build_launch_specs(&self, then_run_last: bool) -> Vec<LaunchAccountSpec> {
        let server = self.selected_server.clone();
        self.accounts
            .iter()
            .filter(|a| {
                self.selected_accounts
                    .contains(&a.username.to_ascii_lowercase())
            })
            .map(|a| LaunchAccountSpec {
                username: a.username.clone(),
                password: a.password.clone(),
                server: server.clone(),
                then_run_last,
            })
            .collect()
    }

    fn ticked_without_last_script(&self) -> Vec<&str> {
        self.accounts
            .iter()
            .filter(|a| {
                self.selected_accounts
                    .contains(&a.username.to_ascii_lowercase())
            })
            .filter(|a| {
                grimlite_bot::engine::run_record::account_hash(&a.username)
                    .and_then(|h| self.last_scripts_cache.get(&h))
                    .is_none()
            })
            .map(|a| a.username.as_str())
            .collect()
    }

    /// Takes any queued multi-launch account specs requested by the user this frame.
    pub fn take_pending_launches(&mut self) -> Vec<LaunchAccountSpec> {
        std::mem::take(&mut self.pending_launches)
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            self.was_open = false;
            self.pending_delete = None;
            self.confirm_start_new = false;
            return;
        }

        // Reload from disk whenever the window is opened so accounts saved in other tabs appear immediately.
        if !self.was_open {
            self.was_open = true;
            self.reload();
            let state_path = grimlite_bot::script_library::state::default_state_path();
            let last_path = crate::tools::scripts::last_script::LastScriptStore::path_for(&state_path);
            self.last_scripts_cache = crate::tools::scripts::last_script::LastScriptStore::load(&last_path);
        }

        // Apply async "Import from Form" result if available.
        if let Ok(mut slot) = self.pending_import.lock()
            && let Some(form) = slot.take()
        {
            if form.username.is_empty() && form.password.is_empty() {
                self.status = "Login form is empty".to_string();
            } else {
                self.add_username = form.username;
                self.add_password = form.password;
                self.status = "Imported from login form".to_string();
            }
        }

        let mut open = self.open;
        let mut close_after_login = false;
        show_detached_window_sized(
            ctx,
            "grimlite_account_manager",
            "Log in",
            [475.0, 390.0],
            Some([420.0, 310.0]),
            &mut open,
            |ui| {
                crate::theme::comfortable(ui);

                ui.label(
                    egui::RichText::new(
                        "Save your logins here, then fill the login form or sign in with one click.",
                    )
                    .small()
                    .color(Palette::TEXT_MUTED),
                );
                ui.add_space(crate::theme::Space::XXS);

                // 1. Top bar: Select All + Title + Search filter + total saved count
                egui::Panel::top("grimlite_accounts_top")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let q = self.filter.trim().to_ascii_lowercase();
                            let visible_keys: Vec<String> = self
                                .accounts
                                .iter()
                                .filter(|a| {
                                    q.is_empty() || a.username.to_ascii_lowercase().contains(&q)
                                })
                                .map(|a| a.username.to_ascii_lowercase())
                                .collect();
                            let mut all_selected = !visible_keys.is_empty()
                                && visible_keys
                                    .iter()
                                    .all(|k| self.selected_accounts.contains(k));
                            if ui
                                .add_enabled(
                                    !visible_keys.is_empty(),
                                    egui::Checkbox::new(&mut all_selected, "All"),
                                )
                                .on_hover_text("Tick or untick every account shown in the list")
                                .changed()
                            {
                                if all_selected {
                                    for k in visible_keys {
                                        self.selected_accounts.insert(k);
                                    }
                                } else {
                                    for k in visible_keys {
                                        self.selected_accounts.remove(&k);
                                    }
                                }
                            }
                            ui.label(
                                RichText::new("Saved Accounts")
                                    .size(crate::theme::Type::CAPTION)
                                    .strong()
                                    .color(Palette::TEXT_TITLE),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(format!("{} saved", self.accounts.len()))
                                            .small()
                                            .weak(),
                                    );
                                    ui.add(
                                        TextEdit::singleline(&mut self.filter)
                                            .hint_text("Search username...")
                                            .desired_width(145.0),
                                    )
                                    .on_hover_text("Type to show only accounts with this name");
                                },
                            );
                        });
                        ui.add_space(crate::theme::Space::XS);
                    });

                // 2. Bottom panel: Multi-Launch bar + Add Account card
                egui::Panel::bottom("grimlite_accounts_bottom")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        ui.add_space(crate::theme::Space::SM);
                        theme::card(ui, "Launch Selected Accounts", |ui| {
                            let selected_count = self
                                .accounts
                                .iter()
                                .filter(|a| {
                                    self.selected_accounts
                                        .contains(&a.username.to_ascii_lowercase())
                                })
                                .count();
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Server")
                                        .small()
                                        .color(Palette::TEXT_MUTED),
                                );
                                let cur_srv = self.selected_server.clone();
                                theme::dropdown(
                                    ui,
                                    "accounts_multi_launch_server",
                                    cur_srv,
                                    136.0,
                                    |ui| {
                                        for &srv in grimlite_bot::options::AQW_SERVERS {
                                            ui.selectable_value(
                                                &mut self.selected_server,
                                                srv.to_string(),
                                                srv,
                                            );
                                        }
                                    },
                                )
                                .response
                                .on_hover_text("Game server the selected accounts will join");

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let btn_lbl = if selected_count > 0 {
                                            format!("Launch ({selected_count})")
                                        } else {
                                            "Launch".to_string()
                                        };
                                        if green_action_button(
                                            ui,
                                            &btn_lbl,
                                            selected_count > 0,
                                            [88.0, crate::theme::Space::CONTROL_H_COMPACT],
                                        )
                                        .on_hover_text("Open a tab for each ticked account and log it in")
                                        .clicked()
                                        {
                                            let specs = self.build_launch_specs(false);
                                            if !specs.is_empty() {
                                                self.pending_launches.extend(specs);
                                                self.selected_accounts.clear();
                                                close_after_login = true;
                                            }
                                        }

                                        let last_lbl = if selected_count > 0 {
                                            format!("Launch + last ({selected_count})")
                                        } else {
                                            "Launch + last".to_string()
                                        };
                                        let missing = self.ticked_without_last_script();
                                        let last_hover = if missing.is_empty() {
                                            "Open each ticked account, log in, and run its last script.".to_string()
                                        } else {
                                            format!(
                                                "Open each ticked account, log in, and run its last script.\nNo last script saved for: {}",
                                                missing.join(", ")
                                            )
                                        };
                                        if green_action_button(
                                            ui,
                                            &last_lbl,
                                            selected_count > 0,
                                            [132.0, crate::theme::Space::CONTROL_H_COMPACT],
                                        )
                                        .on_hover_text(last_hover)
                                        .clicked()
                                        {
                                            let specs = self.build_launch_specs(true);
                                            if !specs.is_empty() {
                                                self.pending_launches.extend(specs);
                                                self.selected_accounts.clear();
                                                close_after_login = true;
                                            }
                                        }
                                    },
                                );
                            });
                        });

                        ui.add_space(crate::theme::Space::XS);
                        self.add_account_card(ui);
                    });

                // 3. Center panel: Scrollable account list filling exact remaining space
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        if self.load_error.is_some() {
                            self.load_error_card(ui);
                            return;
                        }
                        let list_h = (ui.available_height() - 8.0).max(60.0);
                        let mut remove_idx: Option<usize> = None;
                        let mut fill_target: Option<SavedAccount> = None;
                        let mut login_target: Option<SavedAccount> = None;
                        let mut toggle_selected: Option<(String, bool)> = None;

                        let q = self.filter.trim().to_ascii_lowercase();
                        let can_reorder = q.is_empty() && self.accounts.len() > 1;
                        let visible_indices: Vec<usize> = self
                            .accounts
                            .iter()
                            .enumerate()
                            .filter(|(_, acc)| {
                                q.is_empty() || acc.username.to_ascii_lowercase().contains(&q)
                            })
                            .map(|(idx, _)| idx)
                            .collect();
                        let empty_text = if self.accounts.is_empty() {
                            "No saved accounts yet. Add one below or click \"Import from Form\"."
                        } else {
                            "No matching accounts."
                        };
                        let disabled_hint = (!q.is_empty()).then_some("Clear search filter to reorder");

                        let accounts = &self.accounts;
                        let selected_accounts = &self.selected_accounts;
                        let revealed_rows = &mut self.revealed_rows;

                        let reordered = theme::reorderable_list_box(
                            ui,
                            "grimlite_saved_accounts",
                            Some(list_h),
                            accounts.len(),
                            &visible_indices,
                            can_reorder,
                            disabled_hint,
                            empty_text,
                            |idx| {
                                accounts.get(idx).is_some_and(|acc| {
                                    selected_accounts.contains(&acc.username.to_ascii_lowercase())
                                })
                            },
                            |idx| accounts.get(idx).map(|acc| acc.username.clone()),
                            |ui, idx| {
                                let acc = &accounts[idx];
                                let key = acc.username.to_ascii_lowercase();
                                let revealed = revealed_rows.contains(&key);
                                let mut checked = selected_accounts.contains(&key);

                                if ui
                                    .checkbox(&mut checked, "")
                                    .on_hover_text("Tick to include in Launch Selected Accounts")
                                    .changed()
                                {
                                    toggle_selected = Some((key.clone(), checked));
                                }

                                // Keep username/password on left and buttons pinned neatly on right.
                                let actions_w = 42.0 + 46.0 + 44.0 + 22.0 + 16.0;
                                let left_w = (ui.available_width() - actions_w).max(64.0);
                                let user_w = (left_w * 0.56).max(46.0);
                                let pass_w = (left_w - user_w - 4.0).max(28.0);

                                ui.allocate_ui_with_layout(
                                    egui::vec2(user_w, 20.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(&acc.username)
                                                        .strong()
                                                        .size(crate::theme::Type::CAPTION)
                                                        .color(Palette::TEXT_PRIMARY),
                                                )
                                                .truncate()
                                                .selectable(false)
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_text("Double-click to fill the login form")
                                            .double_clicked()
                                        {
                                            fill_target = Some(acc.clone());
                                        }
                                    },
                                );

                                ui.allocate_ui_with_layout(
                                    egui::vec2(pass_w, 20.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        if revealed {
                                            mark(ui.ctx(), ScreenSecret::Password);
                                        }
                                        let pass_txt = if revealed {
                                            acc.password.as_str()
                                        } else {
                                            "••••••••"
                                        };
                                        if ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(pass_txt)
                                                        .monospace()
                                                        .size(crate::theme::Type::CAPTION)
                                                        .color(if revealed {
                                                            Palette::TEXT_PRIMARY
                                                        } else {
                                                            Palette::TEXT_MUTED
                                                        }),
                                                )
                                                .truncate()
                                                .selectable(false)
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_text("Double-click to fill the login form")
                                            .double_clicked()
                                        {
                                            fill_target = Some(acc.clone());
                                        }
                                    },
                                );

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(22.0, crate::theme::Space::CONTROL_H_COMPACT), true, true)
                                            .on_hover_text("Remove this saved account")
                                            .clicked()
                                        {
                                            remove_idx = Some(idx);
                                        }

                                        if theme::secondary_button(ui, "Fill", [42.0, crate::theme::Space::CONTROL_H_COMPACT])
                                            .on_hover_text("Type this login into the game login form")
                                            .clicked()
                                        {
                                            fill_target = Some(acc.clone());
                                        }

                                        if green_action_button(ui, "Login", true, [48.0, crate::theme::Space::CONTROL_H_COMPACT])
                                            .on_hover_text("Fill the form and sign in right away")
                                            .clicked()
                                        {
                                            login_target = Some(acc.clone());
                                        }

                                        let show_lbl = if revealed { "Hide" } else { "Show" };
                                        if ui
                                            .add_sized([40.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new(show_lbl))
                                            .on_hover_text("Show or hide this saved password")
                                            .clicked()
                                        {
                                            if revealed {
                                                revealed_rows.remove(&key);
                                            } else {
                                                revealed_rows.insert(key);
                                            }
                                        }
                                    },
                                );
                            },
                        );

                        if let Some((key, checked)) = toggle_selected {
                            if checked {
                                self.selected_accounts.insert(key);
                            } else {
                                self.selected_accounts.remove(&key);
                            }
                        }

                        if let Some(evt) = reordered {
                            self.move_account(evt.from, evt.to);
                        }

                        if let Some(idx) = remove_idx
                            && let Some(acc) = self.accounts.get(idx)
                        {
                            self.pending_delete = Some((idx, acc.username.clone()));
                        }
                        if let Some(acc) = fill_target {
                            self.fill_login_form(&acc);
                        }
                        if let Some(acc) = login_target {
                            self.direct_login(&acc);
                            close_after_login = true;
                        }
                    });
            },
        );
        if close_after_login {
            open = false;
        }
        self.open = open;

        if self.open
            && let Some((_, username)) = self.pending_delete.clone()
        {
            match theme::confirm_dialog(
                ctx,
                "grimlite_confirm_delete_account",
                "Delete Account",
                &format!("Remove saved account \"{username}\"?"),
                "Delete",
                true,
            ) {
                theme::ConfirmAction::Confirmed => {
                    // Start from what is on disk, so an account saved in another tab is kept.
                    self.reload();
                    if let Some(pos) = self.accounts.iter().position(|a| a.username == username) {
                        let removed = self.accounts.remove(pos);
                        let key = removed.username.to_ascii_lowercase();
                        self.revealed_rows.remove(&key);
                        self.selected_accounts.remove(&key);
                        let saved = self.persist();
                        self.status = save_status(saved, format!("Removed '{}'", removed.username));
                    }
                    self.pending_delete = None;
                }
                theme::ConfirmAction::Cancelled => {
                    self.pending_delete = None;
                }
                theme::ConfirmAction::Pending => {}
            }
        }

        if self.open && self.confirm_start_new && self.load_error.is_some() {
            let folder = self
                .files
                .list
                .parent()
                .map(|d| d.display().to_string())
                .unwrap_or_default();
            match theme::confirm_dialog(
                ctx,
                "grimlite_confirm_new_account_list",
                "Start a New List",
                &format!(
                    "The unreadable list and its key are renamed with today's date and kept in {folder}. \
                     Nothing is deleted. Start an empty list?"
                ),
                "Start a new list",
                false,
            ) {
                theme::ConfirmAction::Confirmed => {
                    self.start_new_list();
                    self.confirm_start_new = false;
                }
                theme::ConfirmAction::Cancelled => self.confirm_start_new = false,
                theme::ConfirmAction::Pending => {}
            }
        } else {
            self.confirm_start_new = false;
        }
    }

    /// Shown in place of the list when the saved list cannot be read.
    fn load_error_card(&mut self, ui: &mut Ui) {
        let Some(failure) = self.load_error.clone() else {
            return;
        };
        theme::card(ui, "", |ui| {
            ui.label(
                RichText::new("Your saved accounts could not be read")
                    .strong()
                    .color(Palette::DANGER),
            );
            ui.add(egui::Label::new(RichText::new(&failure.reason).color(Palette::TEXT_PRIMARY)).wrap());
            ui.add(
                egui::Label::new(
                    RichText::new(format!("File: {}", failure.path.display()))
                        .small()
                        .monospace()
                        .color(Palette::TEXT_MUTED),
                )
                .wrap(),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Nothing was changed or deleted. Saving is off until Retry reads the list, \
                         or you start a new list (the old files are kept).",
                    )
                    .small()
                    .color(Palette::TEXT_MUTED),
                )
                .wrap(),
            );
            ui.add_space(crate::theme::Space::XS);
            ui.horizontal(|ui| {
                if theme::primary_button(ui, "Retry", [72.0, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Read the saved list again")
                    .clicked()
                {
                    self.reload();
                    self.status = if self.load_error.is_none() {
                        format!("Loaded {} saved", self.accounts.len())
                    } else {
                        "Still cannot read the saved list".to_string()
                    };
                }
                if theme::secondary_button(ui, "Start a new list", [120.0, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text("Rename the unreadable files aside (never deleted) and start empty")
                    .clicked()
                {
                    self.confirm_start_new = true;
                }
            });
        });
    }


    /// The Add Account card. Returns the username/password row and the card's inner rect, so a
    /// test can check the row fits.
    fn add_account_card(&mut self, ui: &mut Ui) -> (egui::Rect, egui::Rect) {
        let mut rects = (egui::Rect::NOTHING, egui::Rect::NOTHING);
        theme::card(ui, "Add Account", |ui| {
            rects.1 = ui.max_rect();
            // As wide as the wider of its two labels needs, so the button never grows past its slot.
            let font = egui::TextStyle::Button.resolve(ui.style());
            let label_w = ["Show", "Hide"]
                .into_iter()
                .map(|t| ui.fonts_mut(|f| f.layout_no_wrap(t.to_string(), font.clone(), Palette::TEXT_PRIMARY).size().x))
                .fold(0.0_f32, f32::max);
            let show_w = (label_w + 2.0 * ui.spacing().button_padding.x).ceil().max(46.0);
            let field_w = add_row_field_width(ui.available_width(), show_w, ui.spacing().item_spacing.x);

            rects.0 = ui
                .horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.add_username)
                            .hint_text("Username")
                            .desired_width(field_w),
                    )
                    .on_hover_text("Your AQW account name");
                    ui.add(
                        TextEdit::singleline(&mut self.add_password)
                            .hint_text("Password")
                            .password(!self.show_add_password)
                            .desired_width(field_w),
                    )
                    .on_hover_text("Your AQW account password");
                    // Marked while drawn: closing the window must not leave this picture open to a screenshot.
                    if self.show_add_password {
                        mark(ui.ctx(), ScreenSecret::Password);
                    }
                    let lbl = if self.show_add_password { "Hide" } else { "Show" };
                    if ui
                        .add_sized([show_w, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new(lbl))
                        .on_hover_text("Show or hide the password you are typing")
                        .clicked()
                    {
                        self.show_add_password = !self.show_add_password;
                    }
                })
                .response
                .rect;

            ui.horizontal(|ui| {
                let can_save = self.load_error.is_none()
                    && !self.add_username.trim().is_empty()
                    && !self.add_password.is_empty();
                let hover = if self.load_error.is_some() {
                    "Saving is off until the saved list can be read (see above)"
                } else {
                    "Save this login to the list"
                };
                if green_action_button(ui, "Save Account", can_save, [96.0, crate::theme::Space::CONTROL_H_COMPACT])
                    .on_hover_text(hover)
                    .on_disabled_hover_text(hover)
                    .clicked()
                {
                    self.save_current_form();
                }
                if ui
                    .add_sized([110.0, crate::theme::Space::CONTROL_H_COMPACT], egui::Button::new("Import from Form"))
                    .on_hover_text("Copy the name and password typed on the game login screen")
                    .clicked()
                {
                    self.import_from_flash_form();
                }
                if !self.status.is_empty() {
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&self.status).small().weak(),
                                )
                                .truncate(),
                            );
                        },
                    );
                }
            });
        });
        rects
    }

    fn save_current_form(&mut self) {
        let username = self.add_username.trim().to_string();
        let password = self.add_password.clone();
        if username.is_empty() || password.is_empty() {
            return;
        }
        if self.load_error.is_some() {
            self.status = "Not saved: the saved list could not be read".to_string();
            return;
        }
        // Start from what is on disk, so an account saved in another tab is kept.
        self.reload();
        if self.load_error.is_some() {
            self.status = "Not saved: the saved list could not be read".to_string();
            return;
        }
        upsert_account(
            &mut self.accounts,
            SavedAccount {
                username: username.clone(),
                password,
            },
        );
        let saved = self.persist();
        // The typed password stays in the field when it could not be written.
        if saved.is_ok() {
            self.add_username.clear();
            self.add_password.clear();
        }
        self.status = save_status(saved, format!("Saved '{username}'"));
    }

    fn fill_login_form(&mut self, acc: &SavedAccount) {
        self.bot.spawn_flash_action(
            "setGameObject",
            vec![
                FlashArg::from("mcLogin.ni.text"),
                FlashArg::from(acc.username.as_str()),
            ],
        );
        self.bot.spawn_flash_action(
            "setGameObject",
            vec![
                FlashArg::from("mcLogin.pi.text"),
                FlashArg::from(acc.password.as_str()),
            ],
        );
        self.status = format!("Filled '{}'", acc.username);
    }

    fn direct_login(&mut self, acc: &SavedAccount) {
        self.fill_login_form(acc);
        self.bot.spawn_flash_action(
            "login",
            vec![
                FlashArg::from(acc.username.as_str()),
                FlashArg::from(acc.password.as_str()),
            ],
        );
        self.status = format!("Logging in as '{}'...", acc.username);
    }

    fn import_from_flash_form(&mut self) {
        self.status = "Reading login form...".to_string();
        let bot = Arc::clone(&self.bot);
        let slot = Arc::clone(&self.pending_import);
        let _ = std::thread::Builder::new()
            .name("grimlite-accounts-import".into())
            .spawn(move || {
                let Some(flash) = bot.flash() else {
                    return;
                };
                let username = flash
                    .call_str("getGameObject", &[FlashArg::from("mcLogin.ni.text")])
                    .ok()
                    .map(|s| clean_flash_text(&s))
                    .unwrap_or_default();
                let password = flash
                    .call_str("getGameObject", &[FlashArg::from("mcLogin.pi.text")])
                    .ok()
                    .map(|s| clean_flash_text(&s))
                    .unwrap_or_default();
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(ImportedForm { username, password });
                }
            });
    }
}

fn green_action_button(ui: &mut Ui, label: &str, enabled: bool, size: [f32; 2]) -> egui::Response {
    ui.scope(|ui| {
        if enabled {
            let w = &mut ui.style_mut().visuals.widgets;
            w.inactive.weak_bg_fill = Palette::SUCCESS_BG;
            w.inactive.bg_fill = Palette::SUCCESS_BG;
            w.inactive.bg_stroke = Stroke::new(crate::theme::Line::HAIRLINE, Palette::SUCCESS);
            w.hovered.weak_bg_fill = Palette::SUCCESS_BG_HOVER;
            w.hovered.bg_fill = Palette::SUCCESS_BG_HOVER;
            w.hovered.bg_stroke = Stroke::new(crate::theme::Line::HAIRLINE, Palette::SUCCESS);
        }
        let text = if enabled {
            RichText::new(label).strong().color(Palette::SUCCESS)
        } else {
            RichText::new(label)
        };
        ui.add_enabled(enabled, egui::Button::new(text).min_size(size.into()))
    })
    .inner
}

fn clean_flash_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "null" || trimmed == "undefined" {
        return String::new();
    }
    serde_json::from_str::<String>(trimmed).unwrap_or_else(|_| trimmed.to_string())
}

fn reorder_account(accounts: &mut Vec<SavedAccount>, from: usize, to: usize) -> bool {
    if from == to || from >= accounts.len() || to >= accounts.len() {
        return false;
    }
    let item = accounts.remove(from);
    accounts.insert(to, item);
    true
}

fn upsert_account(accounts: &mut Vec<SavedAccount>, entry: SavedAccount) {
    if let Some(existing) = accounts
        .iter_mut()
        .find(|a| a.username.eq_ignore_ascii_case(&entry.username))
    {
        existing.username = entry.username;
        existing.password = entry.password;
    } else {
        accounts.push(entry);
    }
}

fn accounts_file_path() -> PathBuf {
    grimlite_bot::options::app_data_dir().join(ACCOUNTS_FILE_NAME)
}

/// The accounts in a JSON list, or `None` when the text is not a JSON list at all.
fn parse_accounts_json(raw: &str) -> Option<Vec<SavedAccount>> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return None;
    };
    Some(
        items
            .into_iter()
            .filter_map(|v| {
                let username = v.get("username")?.as_str()?.trim().to_string();
                let password = v.get("password")?.as_str()?.to_string();
                if username.is_empty() {
                    None
                } else {
                    Some(SavedAccount { username, password })
                }
            })
            .collect(),
    )
}

fn serialize_accounts_json(accounts: &[SavedAccount]) -> String {
    let arr: Vec<serde_json::Value> = accounts
        .iter()
        .map(|a| {
            serde_json::json!({
                "username": a.username,
                "password": a.password,
            })
        })
        .collect();
    serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".to_string())
}

fn accounts_key_path() -> PathBuf {
    grimlite_bot::options::app_data_dir().join(ACCOUNTS_KEY_FILE_NAME)
}

fn fill_random_bytes(out: &mut [u8]) {
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom")
            && f.read_exact(out).is_ok()
        {
            return;
        }
    }
    // Fallback entropy mixer using OS time, stack address, PID, and HashMap RandomState.
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};

    let mut ctr = 0u32;
    for chunk in out.chunks_mut(32) {
        let mut h = Sha256::new();
        h.update(ctr.to_be_bytes());
        h.update(std::process::id().to_be_bytes());
        if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {
            h.update(d.as_nanos().to_be_bytes());
        }
        let rs = RandomState::new();
        let mut bh = rs.build_hasher();
        bh.write_u32(ctr);
        h.update(bh.finish().to_be_bytes());
        let digest = h.finalize();
        chunk.copy_from_slice(&digest[..chunk.len()]);
        ctr = ctr.wrapping_add(1);
    }
}

/// Writes a file only this user can read. It is private from its first byte, a link already at
/// the path is replaced and never followed, and any failure is returned.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_private_as(path, bytes, true)
}

/// Like [`write_private`], but never replaces anything already at the path: that fails with
/// `AlreadyExists` and leaves it as it was.
fn write_private_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_private_as(path, bytes, false)
}

fn write_private_as(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    if !std::fs::symlink_metadata(dir)?.is_dir() {
        return Err(io::Error::other("the data folder is a link"));
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Also fails for a folder that belongs to someone else.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        options.mode(0o600);
    }
    let written = options
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| {
            if replace {
                std::fs::rename(&tmp, path)
            } else {
                place_new(&tmp, path)
            }
        });
    // After a rename this finds nothing; after a hard link it drops the second name.
    let _ = std::fs::remove_file(&tmp);
    written
}

/// Gives `from` the name `to` only if nothing is there yet. A hard link refuses an existing
/// name in one step; where links are not supported it falls back to a checked rename.
fn place_new(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) if std::fs::symlink_metadata(to).is_err() => std::fs::rename(from, to),
        Err(_) => Err(io::Error::from(io::ErrorKind::AlreadyExists)),
    }
}

/// The key on disk if there is one. A key that is not a plain 32-byte file is an error, never
/// `None`, so nothing ever replaces it.
fn read_master_key_file(path: &Path) -> io::Result<Option<[u8; 32]>> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() => Err(io::Error::other("the account key is not a plain file")),
        Ok(_) => {
            let bytes = std::fs::read(path)?;
            let len = bytes.len();
            <[u8; 32]>::try_from(bytes).map(Some).map_err(|_| {
                io::Error::other(format!(
                    "the account key is damaged ({len} bytes where 32 belong)"
                ))
            })
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn parse_hex_key(raw: &str) -> Option<[u8; 32]> {
    let bytes = hex_decode(raw.trim())?;
    <[u8; 32]>::try_from(bytes).ok()
}

/// Reads the master key from the OS vault (macOS Keychain / Linux Secret Service) when available,
/// migrating a legacy `.accounts.key` file off disk once stored in the vault. Unit tests stay
/// strictly on disk and never touch the owner's Keychain or keyring.
fn read_master_key(path: &Path) -> io::Result<Option<[u8; 32]>> {
    #[cfg(not(test))]
    {
        let vault = grimlite_bot::alerts::accounts_key_vault();
        if vault.lasts() {
            if let Ok(Some(hex)) = vault.read() {
                if let Some(key) = parse_hex_key(&hex) {
                    let _ = std::fs::remove_file(path);
                    return Ok(Some(key));
                }
            }
            if let Some(key) = read_master_key_file(path)? {
                if vault.write(&hex_encode(&key)).is_ok() {
                    let _ = std::fs::remove_file(path);
                }
                return Ok(Some(key));
            }
            return Ok(None);
        }
    }
    read_master_key_file(path)
}

/// The key from the OS vault or disk, or a new one when there is none. An existing key is never
/// replaced, even a damaged one: that is an error the user resolves.
fn load_or_create_master_key(path: &Path) -> io::Result<[u8; 32]> {
    if let Some(key) = read_master_key(path)? {
        return Ok(key);
    }
    let mut key = [0u8; 32];
    fill_random_bytes(&mut key);
    #[cfg(not(test))]
    {
        let vault = grimlite_bot::alerts::accounts_key_vault();
        if vault.lasts() && vault.write(&hex_encode(&key)).is_ok() {
            return Ok(key);
        }
    }
    match write_private_new(path, &key) {
        Ok(()) => Ok(key),
        // Another tab made one at the same moment: use that one.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => read_master_key_file(path)?
            .ok_or_else(|| io::Error::other("the account key vanished while it was made")),
        Err(e) => Err(e),
    }
}

fn derive_subkey(master: &[u8; 32], domain: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(master);
    h.update(domain);
    h.finalize().into()
}

fn hmac_sha256(key: &[u8; 32], data: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..32 {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn xor_keystream(enc_key: &[u8; 32], nonce: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for (block_idx, chunk) in data.chunks(32).enumerate() {
        let mut h = Sha256::new();
        h.update(enc_key);
        h.update(nonce);
        h.update((block_idx as u32).to_be_bytes());
        let stream = h.finalize();
        for (b, s) in chunk.iter().zip(stream.iter()) {
            out.push(b ^ s);
        }
    }
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.trim().as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn encrypt_payload(master_key: &[u8; 32], plaintext: &[u8]) -> String {
    let enc_key = derive_subkey(master_key, b"grimlite-accounts-enc-v1");
    let mac_key = derive_subkey(master_key, b"grimlite-accounts-mac-v1");
    let mut nonce = [0u8; 16];
    fill_random_bytes(&mut nonce);

    let ciphertext = xor_keystream(&enc_key, &nonce, plaintext);
    let mut body = Vec::with_capacity(16 + ciphertext.len() + 32);
    body.extend_from_slice(&nonce);
    body.extend_from_slice(&ciphertext);
    let tag = hmac_sha256(&mac_key, &body);
    body.extend_from_slice(&tag);

    format!("{ENCRYPTED_PREFIX}{}", hex_encode(&body))
}

fn decrypt_payload(master_key: &[u8; 32], encoded: &str) -> Option<Vec<u8>> {
    let hex_part = encoded.trim().strip_prefix(ENCRYPTED_PREFIX)?;
    let body = hex_decode(hex_part)?;
    if body.len() < 16 + 32 {
        return None;
    }
    let split_tag = body.len() - 32;
    let (nonce_and_ct, stored_tag) = body.split_at(split_tag);

    let enc_key = derive_subkey(master_key, b"grimlite-accounts-enc-v1");
    let mac_key = derive_subkey(master_key, b"grimlite-accounts-mac-v1");
    let expected_tag = hmac_sha256(&mac_key, nonce_and_ct);

    // Constant-time tag comparison
    let mut diff = 0u8;
    for (&a, &b) in stored_tag.iter().zip(expected_tag.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return None;
    }

    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&nonce_and_ct[..16]);
    let ciphertext = &nonce_and_ct[16..];
    Some(xor_keystream(&enc_key, &nonce, ciphertext))
}

/// A list read from disk, and whether it was the older unencrypted form.
struct ReadList {
    accounts: Vec<SavedAccount>,
    legacy: bool,
}

/// Reads the list without writing anything. No file means an empty list. A file that is there but
/// cannot be read, unlocked or understood is an error naming the file at fault, never an empty
/// list, so nothing later writes over it.
fn read_accounts_in(path: &Path, key_path: &Path) -> Result<ReadList, LoadFailure> {
    let fail = |at: &Path, reason: String| LoadFailure {
        path: at.to_path_buf(),
        reason,
    };
    // A list that needs no key yet (none, empty, or the old plain form) is still saved with one,
    // so a damaged key would stop every save: report it now, while the recovery card can show.
    let key_usable = || match read_master_key(key_path) {
        Ok(_) => Ok(()),
        Err(e) => Err(fail(key_path, format!("The key file is unusable: {e}."))),
    };
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return key_usable().map(|()| ReadList { accounts: Vec::new(), legacy: false });
        }
        Err(e) => return Err(fail(path, format!("The list file could not be read: {e}."))),
    };
    let Ok(text) = String::from_utf8(raw) else {
        return Err(fail(path, "The list file is damaged (it is not text).".to_string()));
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return key_usable().map(|()| ReadList { accounts: Vec::new(), legacy: false });
    }
    if trimmed.starts_with(ENCRYPTED_PREFIX) {
        let key = match read_master_key(key_path) {
            Ok(Some(key)) => key,
            Ok(None) => {
                return Err(fail(
                    key_path,
                    "The key that unlocks the list is missing.".to_string(),
                ));
            }
            Err(e) => return Err(fail(key_path, format!("The key file is unusable: {e}."))),
        };
        let Some(plain) = decrypt_payload(&key, trimmed) else {
            return Err(fail(
                path,
                "The list does not unlock with the key beside it (the file is damaged, or was saved with another key).".to_string(),
            ));
        };
        let accounts = String::from_utf8(plain)
            .ok()
            .and_then(|json| parse_accounts_json(&json))
            .ok_or_else(|| fail(path, "The list unlocked but what is inside is damaged.".to_string()))?;
        return Ok(ReadList { accounts, legacy: false });
    }
    let accounts = parse_accounts_json(trimmed)
        .ok_or_else(|| fail(path, "The list file is damaged (it is not a saved list).".to_string()))?;
    key_usable()?;
    Ok(ReadList { accounts, legacy: true })
}

/// Reads the list; an older unencrypted list is saved again encrypted.
fn load_accounts_in(path: &Path, key_path: &Path) -> Result<Vec<SavedAccount>, LoadFailure> {
    let read = read_accounts_in(path, key_path)?;
    if read.legacy
        && !read.accounts.is_empty()
        && let Err(e) = save_accounts_in(path, key_path, &read.accounts)
    {
        eprintln!("saved accounts are still unencrypted: {e}");
    }
    Ok(read.accounts)
}

fn save_status(saved: io::Result<()>, done: String) -> String {
    match saved {
        Ok(()) => done,
        Err(e) => format!("Could not save: {e}"),
    }
}

/// Writes the list. A damaged key is never replaced (the save fails), and a list file that cannot
/// be read with the current key is moved aside to a dated name before anything is written.
fn save_accounts_in(path: &Path, key_path: &Path, accounts: &[SavedAccount]) -> io::Result<()> {
    let key = load_or_create_master_key(key_path)?;
    // A link at the path is replaced, never read through (see `write_private`).
    let is_plain_file = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
    if is_plain_file && read_accounts_in(path, key_path).is_err() {
        move_aside(path, &utc_stamp(now_unix()))?;
    }
    let encrypted = encrypt_payload(&key, serialize_accounts_json(accounts).as_bytes());
    write_private(path, encrypted.as_bytes())
}

/// "Start a new list": moves the list and its key aside under one dated name (never deletes
/// them), so the next save begins with a fresh key. Returns the new names.
fn start_new_list_in(path: &Path, key_path: &Path) -> io::Result<Vec<PathBuf>> {
    let stamp = utc_stamp(now_unix());
    let mut moved = Vec::new();
    for p in [path, key_path] {
        if std::fs::symlink_metadata(p).is_ok() {
            moved.push(move_aside(p, &stamp)?);
        }
    }
    #[cfg(not(test))]
    {
        let vault = grimlite_bot::alerts::accounts_key_vault();
        if vault.lasts() {
            let _ = vault.delete();
        }
    }
    Ok(moved)
}

/// Renames `path` to `<name>.unreadable-<stamp>` (with `-1`, `-2` ... if that is taken). Nothing
/// already there is ever replaced.
fn move_aside(path: &Path, stamp: &str) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?
        .to_string_lossy()
        .into_owned();
    for n in 0..100 {
        let suffix = if n == 0 { String::new() } else { format!("-{n}") };
        let target = path.with_file_name(format!("{name}.unreadable-{stamp}{suffix}"));
        match place_new(path, &target) {
            Ok(()) => {
                // A hard link leaves the old name too; a rename does not.
                if std::fs::symlink_metadata(path).is_ok() {
                    std::fs::remove_file(path)?;
                }
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("no free name to move the file aside"))
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `YYYYMMDD-HHMMSS` in UTC for a Unix time.
fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

/// Width of each text field in the Add Account row so both fields, the Show button and the
/// gaps between them fit `avail` (a field's width already includes its own inner margin).
fn add_row_field_width(avail: f32, show_w: f32, gap: f32) -> f32 {
    ((avail - show_w - 2.0 * gap) * 0.5).floor().max(48.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::resolve_drop_index;

    #[test]
    fn a_visible_password_is_marked_in_the_pass_that_draws_it() {
        for visible in [false, true] {
            let ctx = Context::default();
            let mut window = AccountsWindow {
                bot: grimlite_bot::Bot::new(),
                open: true,
                // Set, so the owner's saved accounts are never read.
                was_open: true,
                accounts: vec![SavedAccount { username: "Hero".into(), password: "made-up".into() }],
                filter: String::new(),
                revealed_rows: if visible { HashSet::from(["hero".to_string()]) } else { HashSet::new() },
                selected_accounts: HashSet::new(),
                selected_server: "Yorumi".to_string(),
                pending_launches: Vec::new(),
                pending_delete: None,
                add_username: String::new(),
                add_password: String::new(),
                show_add_password: false,
                status: String::new(),
                pending_import: Arc::default(),
                files: AccountFiles {
                    list: std::env::temp_dir().join("bq-acct-never-written/list"),
                    key: std::env::temp_dir().join("bq-acct-never-written/key"),
                },
                load_error: None,
                confirm_start_new: false,
                last_scripts_cache: crate::tools::scripts::last_script::LastScriptStore::default(),
            };
            for add_field in [false, visible] {
                window.show_add_password = add_field;
                if add_field {
                    window.revealed_rows.clear();
                }
                let mut marked = false;
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let ctx = ui.ctx();
                    window.show(ctx);
                    marked = crate::screen_secrets::shown(ctx).contains(&ScreenSecret::Password);
                });
                out.textures_delta.clear();
                assert_eq!(marked, visible);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn account_files_are_private_and_a_link_is_never_written_through() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = std::env::temp_dir().join(format!("bq-accounts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, key, other) = (dir.join("accounts"), dir.join("key"), dir.join("other"));
        std::fs::write(&other, "mine").unwrap();
        symlink(&other, &file).unwrap();
        save_accounts_in(&file, &key, &[]).unwrap();
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "mine");
        for path in [&file, &key] {
            let m = std::fs::symlink_metadata(path).unwrap();
            assert!(m.is_file() && m.permissions().mode() & 0o777 == 0o600);
        }
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_file(&key).unwrap();
        symlink(&other, &key).unwrap();
        assert!(save_accounts_in(&file, &key, &[]).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn upsert_updates_existing_case_insensitively() {
        let mut list = vec![SavedAccount {
            username: "Hero".into(),
            password: "old".into(),
        }];
        upsert_account(
            &mut list,
            SavedAccount {
                username: "hero".into(),
                password: "new".into(),
            },
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].password, "new");
    }

    #[test]
    fn reorder_account_and_drop_index_move_entries_accurately() {
        let mut list = vec![
            SavedAccount {
                username: "alpha".into(),
                password: "1".into(),
            },
            SavedAccount {
                username: "beta".into(),
                password: "2".into(),
            },
            SavedAccount {
                username: "gamma".into(),
                password: "3".into(),
            },
        ];

        // Moving index 0 before slot 0 or 1 is a no-op.
        assert_eq!(resolve_drop_index(0, 0, list.len()), None);
        assert_eq!(resolve_drop_index(0, 1, list.len()), None);

        // Dragging alpha (0) to bottom half of beta (slot 2) lands at index 1.
        let to = resolve_drop_index(0, 2, list.len()).unwrap();
        assert_eq!(to, 1);
        assert!(reorder_account(&mut list, 0, to));
        assert_eq!(
            list.iter().map(|a| a.username.as_str()).collect::<Vec<_>>(),
            vec!["beta", "alpha", "gamma"]
        );

        // Dragging gamma (2) to top half of beta (slot 0) lands at index 0.
        let to = resolve_drop_index(2, 0, list.len()).unwrap();
        assert_eq!(to, 0);
        assert!(reorder_account(&mut list, 2, to));
        assert_eq!(
            list.iter().map(|a| a.username.as_str()).collect::<Vec<_>>(),
            vec!["gamma", "beta", "alpha"]
        );

        // Out-of-bounds and same-index operations are rejected cleanly.
        assert!(!reorder_account(&mut list, 1, 1));
        assert!(!reorder_account(&mut list, 5, 0));
    }

    #[test]
    fn clean_flash_text_handles_json_and_null() {
        assert_eq!(clean_flash_text("\"remake\""), "remake");
        assert_eq!(clean_flash_text("null"), "");
        assert_eq!(clean_flash_text("undefined"), "");
        assert_eq!(clean_flash_text("plain"), "plain");
    }

    #[test]
    fn encrypts_and_decrypts_accounts_with_authentication() {
        let key = [0x42u8; 32];
        let accounts = vec![
            SavedAccount {
                username: "remake".into(),
                password: "super_secret_password!".into(),
            },
            SavedAccount {
                username: "ferretto".into(),
                password: "another_password_123".into(),
            },
        ];
        let json = serialize_accounts_json(&accounts);
        let enc1 = encrypt_payload(&key, json.as_bytes());
        let enc2 = encrypt_payload(&key, json.as_bytes());

        assert!(enc1.starts_with(ENCRYPTED_PREFIX));
        assert!(!enc1.contains("remake"));
        assert!(!enc1.contains("super_secret_password"));
        assert_ne!(
            enc1, enc2,
            "each encryption should use a fresh random nonce"
        );

        let decrypted = decrypt_payload(&key, &enc1).expect("valid ciphertext should decrypt");
        let parsed = parse_accounts_json(std::str::from_utf8(&decrypted).unwrap()).unwrap();
        assert_eq!(parsed, accounts);

        // Tampering a single hex char must fail MAC verification.
        let mut tampered = enc1;
        let last = tampered.pop().unwrap();
        tampered.push(if last == '0' { '1' } else { '0' });
        assert!(decrypt_payload(&key, &tampered).is_none());
    }

    #[test]
    fn accounts_window_does_not_grow_in_height() {
        let ctx = egui::Context::default();
        let bot = Bot::new();
        let (dir, files) = temp_files("height");
        let mut win = AccountsWindow::with_files(bot, files);
        win.open = true;
        win.accounts = vec![
            SavedAccount {
                username: "remake".into(),
                password: "secret".into(),
            },
            SavedAccount {
                username: "ferretto".into(),
                password: "secret2".into(),
            },
        ];

        let mut heights = Vec::new();
        for _ in 0..10 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                win.show(ui.ctx());
            });
            out.textures_delta.clear();
            if let Some(r) = ctx.memory(|m| m.area_rect(egui::Id::new("grimlite_account_manager")))
            {
                heights.push(r.height());
            }
        }
        assert!(heights.len() >= 6);
        let base = heights[3];
        let last = *heights.last().unwrap();
        assert!(
            (last - base).abs() <= 1.0,
            "accounts window height drifted from {base} to {last}: {heights:?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
    /// A fresh, empty folder for one test's list and key.
    fn temp_files(tag: &str) -> (PathBuf, AccountFiles) {
        let dir = std::env::temp_dir().join(format!("bq-acct-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files = AccountFiles {
            list: dir.join(ACCOUNTS_FILE_NAME),
            key: dir.join(ACCOUNTS_KEY_FILE_NAME),
        };
        (dir, files)
    }

    fn acct(name: &str, pass: &str) -> SavedAccount {
        SavedAccount { username: name.into(), password: pass.into() }
    }

    /// Every file in `dir` whose name starts with `prefix`.
    fn names_starting(dir: &Path, prefix: &str) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(prefix)))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn a_wrong_length_key_is_never_replaced() {
        let (dir, files) = temp_files("shortkey");
        files.save(&[acct("Hero", "one")]).unwrap();
        let list_before = std::fs::read(&files.list).unwrap();
        for bad in [&b""[..], &[7u8; 10][..], &[7u8; 40][..]] {
            std::fs::write(&files.key, bad).unwrap();
            let failure = files.load().unwrap_err();
            assert_eq!(failure.path, files.key);
            assert!(failure.reason.contains("damaged"), "{failure:?}");
            assert!(load_or_create_master_key(&files.key).is_err());
            assert!(files.save(&[acct("Other", "two")]).is_err());
            assert_eq!(std::fs::read(&files.key).unwrap(), bad, "the key file was replaced");
            assert_eq!(std::fs::read(&files.list).unwrap(), list_before, "the list was written");
        }
        // With no list at all, a damaged key is still reported instead of an empty list.
        std::fs::remove_file(&files.list).unwrap();
        assert_eq!(files.load().unwrap_err().path, files.key);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unreadable_list_is_an_error_never_an_empty_list() {
        let (dir, files) = temp_files("unreadable");
        files.save(&[acct("Hero", "one")]).unwrap();
        let cases: [&[u8]; 4] = [
            &[0xff, 0xfe, 0x00],
            b"GRIMLITE_ACCOUNTS_V1:zz",
            b"GRIMLITE_ACCOUNTS_V1:00",
            b"{ not a list",
        ];
        for bytes in cases {
            std::fs::write(&files.list, bytes).unwrap();
            let failure = files.load().unwrap_err();
            assert_eq!(failure.path, files.list, "{bytes:?}");
            assert_eq!(std::fs::read(&files.list).unwrap(), bytes, "load changed the file");
        }
        // A list path that cannot be read at all (here a folder) is an error too.
        std::fs::remove_file(&files.list).unwrap();
        std::fs::create_dir(&files.list).unwrap();
        assert_eq!(files.load().unwrap_err().path, files.list);
        // No file and an empty file are genuinely empty lists.
        std::fs::remove_dir(&files.list).unwrap();
        assert_eq!(files.load().unwrap(), Vec::new());
        std::fs::write(&files.list, "  \n").unwrap();
        assert_eq!(files.load().unwrap(), Vec::new());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_list_that_fails_to_decrypt_reports_the_list_file() {
        let (dir, files) = temp_files("decrypt");
        files.save(&[acct("Hero", "one")]).unwrap();
        std::fs::write(&files.key, [9u8; 32]).unwrap();
        let failure = files.load().unwrap_err();
        assert_eq!(failure.path, files.list);
        assert!(failure.reason.contains("unlock"), "{failure:?}");
        // A missing key names the key file.
        std::fs::remove_file(&files.key).unwrap();
        assert_eq!(files.load().unwrap_err().path, files.key);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_after_a_failed_load_never_overwrites_the_old_list() {
        let (dir, files) = temp_files("nooverwrite");
        files.save(&[acct("Hero", "one"), acct("Alt", "two")]).unwrap();
        let old_list = std::fs::read(&files.list).unwrap();
        let old_key = std::fs::read(&files.key).unwrap();
        // The key is lost: a new one appears on the next save.
        std::fs::remove_file(&files.key).unwrap();

        // The window blocks the save outright and writes nothing.
        let mut window = AccountsWindow::with_files(Bot::new(), files.clone());
        assert!(window.load_error.is_some());
        window.add_username = "New".into();
        window.add_password = "three".into();
        window.save_current_form();
        assert!(window.status.starts_with("Not saved"), "{}", window.status);
        assert!(window.persist().is_err());
        assert_eq!(std::fs::read(&files.list).unwrap(), old_list);
        assert!(!files.key.exists());

        // Even a direct save moves the unreadable list aside first instead of writing over it.
        files.save(&[acct("New", "three")]).unwrap();
        let aside = names_starting(&dir, &format!("{ACCOUNTS_FILE_NAME}.unreadable-"));
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert_eq!(std::fs::read(&aside[0]).unwrap(), old_list);
        assert_eq!(files.load().unwrap(), vec![acct("New", "three")]);
        // The old pair still opens together once the old key is put back beside the old list.
        let old_key: [u8; 32] = old_key.try_into().unwrap();
        let text = std::fs::read_to_string(&aside[0]).unwrap();
        let plain = decrypt_payload(&old_key, &text).unwrap();
        assert_eq!(
            parse_accounts_json(std::str::from_utf8(&plain).unwrap()).unwrap(),
            vec![acct("Hero", "one"), acct("Alt", "two")]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_move_keeps_accounts_another_tab_saved() {
        let (dir, files) = temp_files("moveothertab");
        files.save(&[acct("Hero", "one"), acct("Alt", "two"), acct("Third", "three")]).unwrap();
        let mut window = AccountsWindow::with_files(Bot::new(), files.clone());
        // Another tab adds an account and changes a password while this window is open.
        files.save(&[acct("Hero", "one"), acct("Alt", "new"), acct("Third", "three"), acct("Fourth", "four")]).unwrap();
        // Drag Third to the top.
        window.move_account(2, 0);
        assert_eq!(
            files.load().unwrap(),
            vec![acct("Third", "three"), acct("Hero", "one"), acct("Alt", "new"), acct("Fourth", "four")]
        );
        assert_eq!(window.accounts, files.load().unwrap());
        assert_eq!(window.status, "Moved 'Third'");

        // Another tab removed the account being dragged: nothing is written.
        files.save(&[acct("Hero", "one"), acct("Alt", "new")]).unwrap();
        let before = std::fs::read(&files.list).unwrap();
        window.move_account(0, 2);
        assert_eq!(std::fs::read(&files.list).unwrap(), before);
        assert_eq!(window.accounts, vec![acct("Hero", "one"), acct("Alt", "new")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn start_a_new_list_is_never_asked_once_the_list_reads() {
        let (dir, files) = temp_files("confirmstale");
        files.save(&[acct("Hero", "one")]).unwrap();
        let good_key = std::fs::read(&files.key).unwrap();
        std::fs::write(&files.key, [1u8; 5]).unwrap();
        let ctx = Context::default();
        let frame = |w: &mut AccountsWindow| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| w.show(ui.ctx()));
            out.textures_delta.clear();
        };
        let mut window = AccountsWindow::with_files(Bot::new(), files.clone());
        window.open = true;
        frame(&mut window);
        assert!(window.load_error.is_some());

        // Asked, then the window is closed without an answer; the key comes back meanwhile.
        window.confirm_start_new = true;
        window.open = false;
        frame(&mut window);
        std::fs::write(&files.key, &good_key).unwrap();
        window.open = true;
        frame(&mut window);
        assert!(window.load_error.is_none());
        assert!(!window.confirm_start_new, "the question went with the window");

        // Asked again on a damaged key, then Retry reads the list.
        std::fs::write(&files.key, [1u8; 5]).unwrap();
        window.reload();
        window.confirm_start_new = true;
        std::fs::write(&files.key, &good_key).unwrap();
        window.reload();
        frame(&mut window);
        assert!(!window.confirm_start_new, "a list that reads is never renamed aside");
        assert_eq!(files.load().unwrap(), vec![acct("Hero", "one")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_key_is_reported_beside_an_empty_or_old_plain_list() {
        let plain = serialize_accounts_json(&[acct("Hero", "one")]);
        for (tag, list) in [("emptylist", String::new()), ("plainlist", plain.clone())] {
            let (dir, files) = temp_files(tag);
            std::fs::write(&files.list, &list).unwrap();
            std::fs::write(&files.key, [1u8; 5]).unwrap();
            let window = AccountsWindow::with_files(Bot::new(), files.clone());
            assert_eq!(window.load_error.as_ref().map(|f| &f.path), Some(&files.key), "{tag}");
            // Nothing was written: the plain list is still there to recover.
            assert_eq!(std::fs::read_to_string(&files.list).unwrap(), list, "{tag}");
            assert_eq!(std::fs::read(&files.key).unwrap(), [1u8; 5], "{tag}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
        // With no key yet, an old plain list still loads and is saved encrypted.
        let (dir, files) = temp_files("plainnokey");
        std::fs::write(&files.list, &plain).unwrap();
        let window = AccountsWindow::with_files(Bot::new(), files.clone());
        assert!(window.load_error.is_none());
        assert_eq!(window.accounts, vec![acct("Hero", "one")]);
        assert!(std::fs::read_to_string(&files.list).unwrap().trim().starts_with(ENCRYPTED_PREFIX));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn retry_and_start_a_new_list_keep_every_old_file() {
        let (dir, files) = temp_files("startnew");
        files.save(&[acct("Hero", "one")]).unwrap();
        let good_key = std::fs::read(&files.key).unwrap();
        std::fs::write(&files.key, [1u8; 5]).unwrap();
        let mut window = AccountsWindow::with_files(Bot::new(), files.clone());
        assert_eq!(window.load_error.as_ref().unwrap().path, files.key);

        // Retry after the key is restored reads the list again.
        std::fs::write(&files.key, &good_key).unwrap();
        window.reload();
        assert!(window.load_error.is_none());
        assert_eq!(window.accounts, vec![acct("Hero", "one")]);

        // Damaged again; this time the user starts a new list.
        std::fs::write(&files.key, [1u8; 5]).unwrap();
        let list_bytes = std::fs::read(&files.list).unwrap();
        window.reload();
        assert!(window.load_error.is_some());
        window.start_new_list();
        assert!(window.load_error.is_none(), "{}", window.status);
        assert!(window.status.contains(".unreadable-"), "{}", window.status);
        assert!(!files.list.exists() && !files.key.exists());
        let old_list = names_starting(&dir, &format!("{ACCOUNTS_FILE_NAME}.unreadable-"));
        let old_key = names_starting(&dir, &format!("{ACCOUNTS_KEY_FILE_NAME}.unreadable-"));
        assert_eq!(std::fs::read(&old_list[0]).unwrap(), list_bytes);
        assert_eq!(std::fs::read(&old_key[0]).unwrap(), [1u8; 5]);

        window.add_username = "Fresh".into();
        window.add_password = "pw".into();
        window.save_current_form();
        assert_eq!(files.load().unwrap(), vec![acct("Fresh", "pw")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_keeps_accounts_another_tab_added() {
        let (dir, files) = temp_files("othertab");
        let mut window = AccountsWindow::with_files(Bot::new(), files.clone());
        files.save(&[acct("FromOtherTab", "x")]).unwrap();
        window.add_username = "Mine".into();
        window.add_password = "y".into();
        window.save_current_form();
        assert_eq!(files.load().unwrap(), vec![acct("FromOtherTab", "x"), acct("Mine", "y")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_key_never_replaces_one_that_appears_first() {
        let (dir, files) = temp_files("keyrace");
        std::fs::write(&files.key, [5u8; 32]).unwrap();
        let err = write_private_new(&files.key, &[6u8; 32]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&files.key).unwrap(), [5u8; 32]);
        assert_eq!(load_or_create_master_key(&files.key).unwrap(), [5u8; 32]);
        assert!(names_starting(&dir, ".accounts.tmp").is_empty(), "temp file left behind");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_old_plain_list_is_still_read_and_encrypted() {
        let (dir, files) = temp_files("legacy");
        std::fs::write(&files.list, r#"[{"username":"Hero","password":"one"}]"#).unwrap();
        assert_eq!(files.load().unwrap(), vec![acct("Hero", "one")]);
        let text = std::fs::read_to_string(&files.list).unwrap();
        assert!(text.starts_with(ENCRYPTED_PREFIX) && !text.contains("Hero"));
        assert_eq!(files.load().unwrap(), vec![acct("Hero", "one")]);
        assert!(names_starting(&dir, &format!("{ACCOUNTS_FILE_NAME}.unreadable-")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(utc_stamp(0), "19700101-000000");
        assert_eq!(utc_stamp(1_798_761_600 + 3_661), "20270101-010101");
        assert_eq!(utc_stamp(951_782_400), "20000229-000000");
    }

    #[test]
    fn launch_with_last_script_sets_flag_only_for_ticked() {
        let (dir, files) = temp_files("launchlast");
        let mut window = AccountsWindow::with_files(Bot::new(), files);
        window.accounts = vec![acct("Alice", "one"), acct("Bob", "two"), acct("Cara", "three")];
        window.selected_server = "Artix".to_string();
        window.selected_accounts.insert("alice".to_string());
        window.selected_accounts.insert("cara".to_string());

        let with_last = window.build_launch_specs(true);
        assert_eq!(with_last.len(), 2);
        assert!(with_last.iter().all(|s| s.then_run_last && s.server == "Artix"));
        let names: Vec<&str> = with_last.iter().map(|s| s.username.as_str()).collect();
        assert_eq!(names, vec!["Alice", "Cara"]);

        let plain = window.build_launch_specs(false);
        assert_eq!(plain.len(), 2);
        assert!(plain.iter().all(|s| !s.then_run_last));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_add_account_row_fits_at_every_panel_width_from_520() {
        for panel_w in [520.0, 545.0, 570.0, 640.0, 900.0] {
            let (dir, files) = temp_files("rowfit");
            let mut window = AccountsWindow::with_files(Bot::new(), files);
            for show in [false, true] {
                window.show_add_password = show;
                let ctx = Context::default();
                let mut rects = (egui::Rect::NOTHING, egui::Rect::NOTHING);
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    let area = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(panel_w, 400.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                        crate::theme::comfortable(ui);
                        rects = window.add_account_card(ui);
                    });
                });
                out.textures_delta.clear();
                let (row, inner) = rects;
                assert!(
                    row.right() <= inner.right() + 0.5,
                    "at {panel_w} px the row ends at {} past the card's {}",
                    row.right(),
                    inner.right()
                );
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn hex_key_round_trips_and_rejects_bad_lengths() {
        let key = [0xabu8; 32];
        assert_eq!(parse_hex_key(&hex_encode(&key)), Some(key));
        assert_eq!(parse_hex_key("deadbeef"), None);
        assert_eq!(parse_hex_key(&"z".repeat(64)), None);
        let ct = encrypt_payload(&key, b"secret-json");
        assert_eq!(decrypt_payload(&key, &ct).as_deref(), Some(b"secret-json".as_slice()));
    }

}
