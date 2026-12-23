//! Global right-click context menu (`Cut`, `Copy`, `Paste`, `Select All`) for every `egui::TextEdit`
//! across all BeastQuest UI windows.
//!
//! Uses `egui::Context::viewport` (`interact_widgets.hovered`) + `TextEditState::load` to detect
//! right-clicks on any `TextEdit` automatically, and injects the corresponding `egui::Event` via
//! `on_begin_pass` so every single input box gets native-feeling Copy/Cut/Paste/Select All with
//! zero per-widget boilerplate.

use crate::theme::Palette;
use egui::text_edit::TextEditState;
use egui::{
    Align, Area, Button, Context, CornerRadius, Event, Frame, Id, Key, Layout,
    Modifiers, Order, Pos2, Stroke, vec2,
};
use std::sync::Arc;

#[derive(Clone)]
struct MenuState {
    target_id: Id,
    pos: Pos2,
}

#[derive(Clone)]
struct PendingAction {
    target_id: Id,
    event: Event,
}

const MENU_STATE_KEY: &str = "grimlite_text_edit_ctx_menu_state";
const PENDING_ACTION_KEY: &str = "grimlite_text_edit_ctx_pending_action";
const INSTALLED_KEY: &str = "grimlite_text_edit_ctx_installed";

/// Installs the `on_begin_pass` event injector once per `egui::Context`.
pub fn install(ctx: &Context) {
    let already = ctx.data(|d| d.get_temp::<bool>(Id::new(INSTALLED_KEY)).unwrap_or(false));
    if already {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(Id::new(INSTALLED_KEY), true));

    ctx.on_begin_pass(
        "grimlite_text_edit_ctx_menu",
        Arc::new(|ui: &mut egui::Ui| {
            let ctx = ui.ctx();
            let pending = ctx
                .data_mut(|d| d.remove_temp::<Option<PendingAction>>(Id::new(PENDING_ACTION_KEY)))
                .flatten();
            if let Some(action) = pending {
                ctx.memory_mut(|m| m.request_focus(action.target_id));
                ctx.input_mut(|i| i.events.push(action.event));
            }
        }),
    );
}

/// Detects right-clicks on any `TextEdit` and renders the `Cut / Copy / Paste / Select All` popup.
pub fn show(ctx: &Context) {
    install(ctx);

    let secondary_clicked = ctx.input(|i| i.pointer.secondary_clicked());
    if secondary_clicked {
        // Collect hovered widget IDs first so the `ctx.viewport` read lock is released before
        // `TextEditState::load(ctx, id)` acquires a lock on `ContextImpl`.
        let hovered_ids: Vec<Id> =
            ctx.viewport(|vp| vp.interact_widgets.hovered.iter().copied().collect());
        let hovered_text_edit = hovered_ids
            .into_iter()
            .find(|&id| TextEditState::load(ctx, id).is_some());
        if let Some(target_id) = hovered_text_edit
            && let Some(pos) = ctx.pointer_interact_pos().or_else(|| ctx.pointer_latest_pos())
        {
            ctx.memory_mut(|m| m.request_focus(target_id));
            ctx.data_mut(|d| {
                d.insert_temp(Id::new(MENU_STATE_KEY), Some(MenuState { target_id, pos }));
            });
        } else {
            ctx.data_mut(|d| d.remove_temp::<Option<MenuState>>(Id::new(MENU_STATE_KEY)));
        }
    }

    let Some(menu) = ctx
        .data(|d| d.get_temp::<Option<MenuState>>(Id::new(MENU_STATE_KEY)))
        .flatten()
    else {
        return;
    };

    let has_selection = TextEditState::load(ctx, menu.target_id)
        .and_then(|s| s.cursor.char_range())
        .is_some_and(|r| r.primary != r.secondary);

    let mut queued: Option<Event> = None;
    let mut should_close = false;

    let area = Area::new(Id::new("grimlite_text_edit_ctx_popup"))
        .order(Order::Foreground)
        .fixed_pos(menu.pos)
        .constrain_to(ctx.content_rect())
        .interactable(true)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Palette::BG_SURFACE)
                .stroke(Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_STRONG))
                .corner_radius(CornerRadius::same(crate::theme::Radius::SMALL))
                .inner_margin(crate::theme::Pad::TIGHT)
                .shadow(crate::theme::Elevation::MENU)
                .show(ui, |ui| {
                    ui.set_min_width(142.0);
                    ui.spacing_mut().item_spacing = vec2(0.0, crate::theme::Space::XXS);
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        let cmd_label = if cfg!(target_os = "macos") {
                            "Cmd"
                        } else {
                            "Ctrl"
                        };

                        if ui
                            .add_enabled(
                                has_selection,
                                Button::new("Cut").shortcut_text(format!("{cmd_label}+X")),
                            )
                            .clicked()
                        {
                            queued = Some(Event::Cut);
                            should_close = true;
                        }

                        if ui
                            .add_enabled(
                                has_selection,
                                Button::new("Copy").shortcut_text(format!("{cmd_label}+C")),
                            )
                            .clicked()
                        {
                            queued = Some(Event::Copy);
                            should_close = true;
                        }

                        if ui
                            .add(Button::new("Paste").shortcut_text(format!("{cmd_label}+V")))
                            .clicked()
                        {
                            if let Some(text) = read_clipboard_text()
                                && !text.is_empty()
                            {
                                queued = Some(Event::Paste(text));
                            }
                            should_close = true;
                        }

                        ui.separator();

                        if ui
                            .add(Button::new("Select All").shortcut_text(format!("{cmd_label}+A")))
                            .clicked()
                        {
                            queued = Some(Event::Key {
                                key: Key::A,
                                physical_key: Some(Key::A),
                                pressed: true,
                                repeat: false,
                                modifiers: Modifiers::COMMAND,
                            });
                            should_close = true;
                        }
                    });
                });
        });

    if let Some(event) = queued {
        ctx.data_mut(|d| {
            d.insert_temp(
                Id::new(PENDING_ACTION_KEY),
                Some(PendingAction {
                    target_id: menu.target_id,
                    event,
                }),
            );
        });
        ctx.request_repaint();
    }

    let escaped = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    if should_close || escaped || (!secondary_clicked && area.response.clicked_elsewhere()) {
        ctx.data_mut(|d| d.remove_temp::<Option<MenuState>>(Id::new(MENU_STATE_KEY)));
    }
}

#[cfg(not(target_os = "android"))]
fn read_clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

#[cfg(target_os = "android")]
fn read_clipboard_text() -> Option<String> {
    None
}
