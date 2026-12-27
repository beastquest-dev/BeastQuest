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
}

impl AccountsWindow {
    /// Whether a saved or typed password is on screen right now (a screenshot is refused then).
    pub fn is_showing_secret(&self) -> bool {
        self.open && (!self.revealed_rows.is_empty() || self.show_add_password)
    }

    pub fn new(bot: Arc<Bot>) -> Self {
        let accounts = load_accounts();
        Self {
            bot,
            open: false,
            was_open: false,
            accounts,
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
        }
    }

    /// Takes any queued multi-launch account specs requested by the user this frame.
    pub fn take_pending_launches(&mut self) -> Vec<LaunchAccountSpec> {
        std::mem::take(&mut self.pending_launches)
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            self.was_open = false;
            self.pending_delete = None;
            return;
        }

        // Reload from disk whenever the window is opened so accounts saved in other tabs appear immediately.
        if !self.was_open {
            self.was_open = true;
            self.accounts = load_accounts();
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
                                            [96.0, crate::theme::Space::CONTROL_H_COMPACT],
                                        )
                                        .on_hover_text("Open a tab for each ticked account and log it in")
                                        .clicked()
                                        {
                                            let server = self.selected_server.clone();
                                            let specs: Vec<LaunchAccountSpec> = self
                                                .accounts
                                                .iter()
                                                .filter(|a| {
                                                    self.selected_accounts
                                                        .contains(&a.username.to_ascii_lowercase())
                                                })
                                                .map(|a| LaunchAccountSpec {
                                                    username: a.username.clone(),
                                                    password: a.password.clone(),
                                                    server: server.clone(),
                                                })
                                                .collect();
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
                        theme::card(ui, "Add Account", |ui| {
                            let show_w = 46.0;
                            let avail = ui.available_width();
                            let field_w = ((avail - show_w - 10.0) * 0.5).max(80.0);

                            ui.horizontal(|ui| {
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
                            });

                            ui.horizontal(|ui| {
                                let can_save = !self.add_username.trim().is_empty()
                                    && !self.add_password.is_empty();
                                if green_action_button(ui, "Save Account", can_save, [96.0, crate::theme::Space::CONTROL_H_COMPACT])
                                    .on_hover_text("Save this login to the list")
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
                    });

                // 3. Center panel: Scrollable account list filling exact remaining space
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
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

                        if let Some(evt) = reordered
                            && reorder_account(&mut self.accounts, evt.from, evt.to)
                        {
                            let saved = save_accounts(&self.accounts);
                            self.pending_delete = None;
                            if let Some(moved) = self.accounts.get(evt.to) {
                                self.status = save_status(saved, format!("Moved '{}'", moved.username));
                            }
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
            && let Some((idx, username)) = self.pending_delete.clone()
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
                    if idx < self.accounts.len() && self.accounts[idx].username == username {
                        let removed = self.accounts.remove(idx);
                        let key = removed.username.to_ascii_lowercase();
                        self.revealed_rows.remove(&key);
                        self.selected_accounts.remove(&key);
                        let saved = save_accounts(&self.accounts);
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
    }

    fn save_current_form(&mut self) {
        let username = self.add_username.trim().to_string();
        let password = self.add_password.clone();
        if username.is_empty() || password.is_empty() {
            return;
        }
        upsert_account(
            &mut self.accounts,
            SavedAccount {
                username: username.clone(),
                password,
            },
        );
        let saved = save_accounts(&self.accounts);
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

fn parse_accounts_json(raw: &str) -> Vec<SavedAccount> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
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
        .collect()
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
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// The key on disk, or a new one. A key that is there but cannot be read is never replaced.
fn load_or_create_master_key(path: &Path) -> io::Result<[u8; 32]> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() => return Err(io::Error::other("the account key is not a plain file")),
        Ok(_) => {
            if let Ok(key) = <[u8; 32]>::try_from(std::fs::read(path)?) {
                return Ok(key);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut key = [0u8; 32];
    fill_random_bytes(&mut key);
    write_private(path, &key)?;
    Ok(key)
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

fn load_accounts() -> Vec<SavedAccount> {
    let path = accounts_file_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let trimmed = raw.trim();
    if trimmed.starts_with(ENCRYPTED_PREFIX) {
        let Ok(key) = load_or_create_master_key(&accounts_key_path()) else {
            return Vec::new();
        };
        let Some(plain) = decrypt_payload(&key, trimmed) else {
            return Vec::new();
        };
        let Ok(json) = String::from_utf8(plain) else {
            return Vec::new();
        };
        return parse_accounts_json(&json);
    }

    // Legacy plaintext migration: read once and immediately re-save encrypted.
    let legacy = parse_accounts_json(trimmed);
    if !legacy.is_empty()
        && let Err(e) = save_accounts(&legacy) {
            eprintln!("saved accounts are still unencrypted: {e}");
        }
    legacy
}

fn save_status(saved: io::Result<()>, done: String) -> String {
    match saved {
        Ok(()) => done,
        Err(e) => format!("Could not save: {e}"),
    }
}

fn save_accounts(accounts: &[SavedAccount]) -> io::Result<()> {
    save_accounts_in(&accounts_file_path(), &accounts_key_path(), accounts)
}

fn save_accounts_in(path: &Path, key_path: &Path, accounts: &[SavedAccount]) -> io::Result<()> {
    let key = load_or_create_master_key(key_path)?;
    let encrypted = encrypt_payload(&key, serialize_accounts_json(accounts).as_bytes());
    write_private(path, encrypted.as_bytes())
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
        let parsed = parse_accounts_json(std::str::from_utf8(&decrypted).unwrap());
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
        let mut win = AccountsWindow::new(bot);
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
    }
}
