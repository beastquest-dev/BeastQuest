//! Customizable on-screen floating key buttons for mobile & touch/mouse key execution.
//!
//! Creates draggable/lockable floating buttons anywhere over the game canvas that dispatch real
//! virtual key presses to both the Flash `Player` and Grimlite's egui hotkey listener.

use crate::mobile::MOBILE_CONSTRAIN_RECT_KEY;
use crate::show_detached_window_sized;
use crate::theme::{self, Palette};
use egui::{
    Align2, Context, CornerRadius, FontId, Id, Key, Order, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, Vec2, pos2, vec2,
};
use grimlite_bot::keys::{KeyPressPhase, VirtualKey, VirtualKeyAction};
use serde_json::{Value, json};
use std::path::PathBuf;

const FLOATING_KEYS_FILE_NAME: &str = "floating_keys.json";
const DEFAULT_BUTTON_SIZE: f32 = 44.0;
const MIN_BUTTON_SIZE: f32 = 30.0;
const MAX_BUTTON_SIZE: f32 = 76.0;
const DEFAULT_OPACITY: f32 = 0.78;
const MIN_OPACITY: f32 = 0.25;

#[derive(Clone, Debug, PartialEq)]
struct FloatingKeyButton {
    id: u64,
    key: VirtualKey,
    label: String,
    pos: [f32; 2],
    size: f32,
    opacity: f32,
    enabled: bool,
}

impl FloatingKeyButton {
    fn display_caption(&self) -> &str {
        let trimmed = self.label.trim();
        if trimmed.is_empty() {
            self.key.short_label()
        } else {
            trimmed
        }
    }
}

struct StoredConfig {
    visible: bool,
    locked: bool,
    next_id: u64,
    buttons: Vec<FloatingKeyButton>,
}

/// Manages customizable floating key buttons and queues triggered key presses for host dispatch.
pub struct FloatingKeysWindow {
    pub open: bool,
    pub visible: bool,
    pub locked: bool,
    buttons: Vec<FloatingKeyButton>,
    next_id: u64,
    draft_key: VirtualKey,
    draft_label: String,
    draft_size: f32,
    draft_opacity: f32,
    held_ids: Vec<(u64, VirtualKey)>,
    pending_actions: Vec<VirtualKeyAction>,
}

impl Default for FloatingKeysWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl FloatingKeysWindow {
    pub fn new() -> Self {
        let stored = load_config();
        Self {
            open: false,
            visible: stored.visible,
            locked: stored.locked,
            buttons: stored.buttons,
            next_id: stored.next_id,
            draft_key: VirtualKey::Digit1,
            draft_label: String::new(),
            draft_size: DEFAULT_BUTTON_SIZE,
            draft_opacity: DEFAULT_OPACITY,
            held_ids: Vec::new(),
            pending_actions: Vec::new(),
        }
    }

    pub fn has_buttons(&self) -> bool {
        !self.buttons.is_empty()
    }

    /// Toggles overlay visibility and persists the preference.
    pub fn toggle_visible(&mut self) {
        self.visible = !self.visible;
        self.save();
    }

    /// Drains all virtual key events generated during the last UI pass.
    pub fn take_pending_key_actions(&mut self) -> Vec<VirtualKeyAction> {
        std::mem::take(&mut self.pending_actions)
    }

    fn save(&self) {
        let path = floating_keys_file_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(
            path,
            serialize_config(self.visible, self.locked, self.next_id, &self.buttons),
        );
    }

    fn emit_key(&mut self, ctx: &Context, key: VirtualKey, phase: KeyPressPhase) {
        self.pending_actions.push(VirtualKeyAction { key, phase });
        if matches!(phase, KeyPressPhase::Down | KeyPressPhase::Tap)
            && let Some(egui_key) = virtual_key_to_egui_key(key)
        {
            ctx.data_mut(|d| {
                d.get_temp_mut_or_default::<Vec<Key>>(Id::new("grimlite_child_pressed_keys"))
                    .push(egui_key);
            });
        }
        ctx.request_repaint();
    }

    fn release_all_held(&mut self, ctx: &Context) {
        if self.held_ids.is_empty() {
            return;
        }
        let held = std::mem::take(&mut self.held_ids);
        for (_, key) in held {
            self.emit_key(ctx, key, KeyPressPhase::Up);
        }
    }

    fn add_button(&mut self, key: VirtualKey, label: String, pos: [f32; 2], size: f32, opacity: f32) {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        self.buttons.push(FloatingKeyButton {
            id,
            key,
            label,
            pos,
            size: size.clamp(MIN_BUTTON_SIZE, MAX_BUTTON_SIZE),
            opacity: opacity.clamp(MIN_OPACITY, 1.0),
            enabled: true,
        });
        self.visible = true;
    }

    fn add_skills_preset(&mut self, bounds: Rect) {
        const SKILL_KEYS: [VirtualKey; 5] = [
            VirtualKey::Digit1,
            VirtualKey::Digit2,
            VirtualKey::Digit3,
            VirtualKey::Digit4,
            VirtualKey::Digit5,
        ];
        let size = self.draft_size.clamp(MIN_BUTTON_SIZE, MAX_BUTTON_SIZE);
        let gap = 8.0;
        let step = size + gap;
        let start_x = (bounds.right() - step * SKILL_KEYS.len() as f32 - 12.0).max(bounds.left() + 8.0);
        let y = (bounds.bottom() - size - 16.0).max(bounds.top() + 8.0);
        let mut changed = false;

        for (idx, key) in SKILL_KEYS.into_iter().enumerate() {
            if self.buttons.iter().any(|b| b.key == key) {
                continue;
            }
            let x = (start_x + idx as f32 * step).min(bounds.right() - size - 4.0);
            self.add_button(key, String::new(), [x, y], size, self.draft_opacity);
            changed = true;
        }

        if changed {
            self.visible = true;
            self.save();
        }
    }

    /// Renders active floating key buttons over the canvas. Call BEFORE hotkey polling so
    /// key triggers bound to egui shortcuts fire on the same frame.
    pub fn show_overlay(&mut self, ctx: &Context) {
        if !self.visible || self.buttons.is_empty() {
            self.release_all_held(ctx);
            return;
        }

        let bounds = overlay_bounds(ctx);
        let locked = self.locked;
        let mut dirty = false;
        let mut to_emit: Vec<(VirtualKey, KeyPressPhase)> = Vec::new();
        let mut active_enabled_ids: Vec<u64> = Vec::with_capacity(self.buttons.len());

        for b in &mut self.buttons {
            if !b.enabled {
                continue;
            }
            active_enabled_ids.push(b.id);
            let size = b.size.clamp(MIN_BUTTON_SIZE, MAX_BUTTON_SIZE);
            let clamped = clamp_pos_to_bounds(pos2(b.pos[0], b.pos[1]), vec2(size, size), bounds);
            b.pos = [clamped.x, clamped.y];

            let area_id = Id::new("grimlite_floating_key_btn").with(b.id);
            let was_held = self.held_ids.iter().any(|(id, _)| *id == b.id);
            let sense = if locked {
                Sense::click()
            } else {
                Sense::click_and_drag()
            };

            egui::Area::new(area_id)
                .order(Order::Middle)
                .interactable(true)
                .movable(false)
                .fade_in(false)
                .current_pos(clamped)
                .show(ctx, |ui| {
                    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), sense);
                    let down_now = resp.is_pointer_button_down_on();
                    let hovered = resp.hovered();
                    let alpha = b.opacity.clamp(MIN_OPACITY, 1.0);

                    let fill = if down_now || was_held {
                        Palette::ACCENT_PRIMARY.gamma_multiply((alpha + 0.16).min(1.0))
                    } else if hovered {
                        Palette::BG_BUTTON_HOVER.gamma_multiply((alpha + 0.08).min(0.95))
                    } else {
                        Palette::BG_SURFACE.gamma_multiply(alpha)
                    };
                    let stroke = if down_now || was_held {
                        Stroke::new(crate::theme::Line::FOCUS, Palette::BORDER_FOCUS)
                    } else if !locked {
                        Stroke::new(crate::theme::Line::ICON, Palette::BORDER_FOCUS.gamma_multiply(0.8))
                    } else {
                        Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_STRONG.gamma_multiply(0.9))
                    };

                    let radius = CornerRadius::same((size * 0.34).round() as u8);
                    let painter = ui.painter();
                    painter.rect(rect, radius, fill, stroke, StrokeKind::Inside);

                    let caption = b.display_caption();
                    let font_size = match caption.chars().count() {
                        0..=2 => (size * 0.38).clamp(11.0, 20.0),
                        3..=4 => (size * 0.28).clamp(10.0, 15.0),
                        _ => (size * 0.22).clamp(9.0, 13.0),
                    };
                    painter.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        caption,
                        FontId::proportional(font_size),
                        Palette::TEXT_TITLE.gamma_multiply((alpha + 0.18).min(1.0)),
                    );

                    // Subtle corner key hint when user customized the caption
                    if caption != b.key.short_label() {
                        painter.text(
                            pos2(rect.right() - 4.0, rect.top() + 3.0),
                            Align2::RIGHT_TOP,
                            b.key.short_label(),
                            FontId::monospace(crate::theme::Type::KEYCAP),
                            Palette::TEXT_MUTED,
                        );
                    }

                    if locked {
                        if down_now && !was_held {
                            self.held_ids.push((b.id, b.key));
                            to_emit.push((b.key, KeyPressPhase::Down));
                        } else if !down_now && was_held {
                            self.held_ids.retain(|(id, _)| *id != b.id);
                            to_emit.push((b.key, KeyPressPhase::Up));
                        } else if !was_held && resp.clicked() {
                            to_emit.push((b.key, KeyPressPhase::Tap));
                        }
                    } else {
                        if resp.dragged() {
                            let delta = resp.drag_delta();
                            if delta != Vec2::ZERO {
                                let moved = clamp_pos_to_bounds(
                                    pos2(b.pos[0] + delta.x, b.pos[1] + delta.y),
                                    vec2(size, size),
                                    bounds,
                                );
                                b.pos = [moved.x, moved.y];
                            }
                            if was_held {
                                self.held_ids.retain(|(id, _)| *id != b.id);
                                to_emit.push((b.key, KeyPressPhase::Up));
                            }
                        } else if resp.clicked() {
                            to_emit.push((b.key, KeyPressPhase::Tap));
                        }
                        if resp.drag_stopped() {
                            dirty = true;
                        }
                    }
                });
        }

        // Flush KeyUp for any button that was disabled or deleted while still held down.
        let mut released_orphans = Vec::new();
        self.held_ids.retain(|&(id, key)| {
            if active_enabled_ids.contains(&id) {
                true
            } else {
                released_orphans.push(key);
                false
            }
        });
        for key in released_orphans {
            to_emit.push((key, KeyPressPhase::Up));
        }

        for (key, phase) in to_emit {
            self.emit_key(ctx, key, phase);
        }
        if dirty {
            self.save();
        }
    }

    /// Renders the Floating Keys configuration window when [`Self::open`] is true.
    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        let bounds = overlay_bounds(ctx);
        show_detached_window_sized(
            ctx,
            "grimlite_floating_keys",
            "Floating Keys",
            [355.0, 340.0],
            Some([315.0, 260.0]),
            &mut open,
            |ui| {
                ui.spacing_mut().item_spacing = vec2(crate::theme::Space::SM, crate::theme::Space::SM);
                ui.spacing_mut().button_padding = vec2(crate::theme::Space::SM, crate::theme::Space::XS);
                ui.spacing_mut().interact_size.y = crate::theme::Space::CONTROL_H_COMPACT;

                let mut dirty = false;

                // Top status / lock controls
                ui.horizontal_wrapped(|ui| {
                    if theme::checkbox(ui, &mut self.visible, "Show Buttons").changed() {
                        dirty = true;
                    }
                    if theme::checkbox(ui, &mut self.locked, "Lock Positions").changed() {
                        dirty = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let active = self.buttons.iter().filter(|b| b.enabled).count();
                        ui.label(
                            RichText::new(format!("{active}/{} shown", self.buttons.len()))
                                .small()
                                .weak(),
                        );
                    });
                });

                ui.horizontal(|ui| {
                    let hint = if self.locked {
                        "Locked: tap/hold executes key directly."
                    } else {
                        "Unlocked: drag floating buttons to position them."
                    };
                    ui.label(RichText::new(hint).small().weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("Skills 1-5")
                            .on_hover_text("Create floating buttons for AQW skills 1-5")
                            .clicked()
                        {
                            self.add_skills_preset(bounds);
                        }
                    });
                });

                // Add button builder
                theme::card(ui, "Create Floating Button", |ui| {
                    ui.horizontal(|ui| {
                        let key_w = 88.0;
                        let add_w = 56.0;
                        let label_w = (ui.available_width() - key_w - add_w - 14.0).max(60.0);
                        theme::dropdown(
                            ui,
                            "floating_key_draft_key",
                            self.draft_key.display_name(),
                            key_w,
                            |ui| {
                                for &k in VirtualKey::ALL {
                                    ui.selectable_value(&mut self.draft_key, k, k.display_name());
                                }
                            },
                        );
                        ui.add_sized(
                            [label_w, crate::theme::Space::CONTROL_H_COMPACT],
                            egui::TextEdit::singleline(&mut self.draft_label)
                                .hint_text(self.draft_key.short_label()),
                        );
                        if theme::primary_button(ui, "+ Add", [add_w, crate::theme::Space::CONTROL_H_COMPACT]).clicked() {
                            let idx = self.buttons.len();
                            let default_pos = default_spawn_pos(bounds, idx, self.draft_size);
                            self.add_button(
                                self.draft_key,
                                self.draft_label.trim().to_string(),
                                default_pos,
                                self.draft_size,
                                self.draft_opacity,
                            );
                            self.draft_label.clear();
                            dirty = true;
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Size").small().weak());
                        ui.add(
                            egui::DragValue::new(&mut self.draft_size)
                                .range(MIN_BUTTON_SIZE..=MAX_BUTTON_SIZE)
                                .speed(0.5)
                                .suffix(" px"),
                        );
                        ui.label(RichText::new("Opacity").small().weak());
                        let mut pct = (self.draft_opacity * 100.0).round();
                        if ui
                            .add(
                                egui::DragValue::new(&mut pct)
                                    .range(25.0..=100.0)
                                    .speed(1.0)
                                    .suffix("%"),
                            )
                            .changed()
                        {
                            self.draft_opacity = (pct / 100.0).clamp(MIN_OPACITY, 1.0);
                        }
                        if !self.buttons.is_empty()
                            && ui
                                .button("Apply All")
                                .on_hover_text("Apply Size and Opacity to existing floating buttons")
                                .clicked()
                        {
                            for b in &mut self.buttons {
                                b.size = self.draft_size.clamp(MIN_BUTTON_SIZE, MAX_BUTTON_SIZE);
                                b.opacity = self.draft_opacity.clamp(MIN_OPACITY, 1.0);
                            }
                            dirty = true;
                        }
                    });
                });

                // Configured floating buttons list
                let mut remove_idx: Option<usize> = None;
                let mut test_press: Option<VirtualKey> = None;
                theme::list_box(ui, None, |ui| {
                    ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = crate::theme::Space::XXS;
                            if self.buttons.is_empty() {
                                ui.label(
                                    RichText::new(
                                        "No floating buttons yet. Use '+ Add' or 'Skills 1-5' above.",
                                    )
                                    .small()
                                    .weak(),
                                );
                            }
                            for (idx, b) in self.buttons.iter_mut().enumerate() {
                                theme::list_row(ui, idx, false, 0, |ui| {
                                    ui.horizontal(|ui| {
                                        if theme::checkbox(ui, &mut b.enabled, "").changed() {
                                            dirty = true;
                                        }
                                        ui.label(
                                            RichText::new(format!("[{}]", b.key.short_label()))
                                                .monospace()
                                                .strong()
                                                .size(theme::LIST_ITEM_FONT_SIZE)
                                                .color(Palette::BORDER_FOCUS),
                                        );
                                        let label_resp = ui.add_sized(
                                            [84.0, crate::theme::Space::CONTROL_H_COMPACT],
                                            egui::TextEdit::singleline(&mut b.label)
                                                .hint_text(b.key.short_label()),
                                        );
                                        if label_resp.changed() {
                                            dirty = true;
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "{:.0},{:.0}",
                                                b.pos[0], b.pos[1]
                                            ))
                                            .monospace()
                                            .small()
                                            .weak(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if crate::shell::icons::row_icon_button(ui, crate::shell::icons::Icon::Close, egui::vec2(22.0, crate::theme::Space::CONTROL_H_COMPACT), true, false)
                                                    .on_hover_text("Delete floating button")
                                                    .clicked()
                                                {
                                                    remove_idx = Some(idx);
                                                }
                                                if ui
                                                    .add_sized(
                                                        [42.0, crate::theme::Space::CONTROL_H_COMPACT],
                                                        egui::Button::new("Tap"),
                                                    )
                                                    .on_hover_text("Test key press")
                                                    .clicked()
                                                {
                                                    test_press = Some(b.key);
                                                }
                                            },
                                        );
                                    });
                                });
                            }
                        });
                });

                if let Some(idx) = remove_idx {
                    self.buttons.remove(idx);
                    dirty = true;
                }
                if let Some(key) = test_press {
                    self.emit_key(ctx, key, KeyPressPhase::Tap);
                }
                if dirty {
                    self.save();
                }
            },
        );
        self.open = open;
    }
}

fn overlay_bounds(ctx: &Context) -> Rect {
    ctx.data(|d| d.get_temp::<Rect>(Id::new(MOBILE_CONSTRAIN_RECT_KEY)))
        .unwrap_or_else(|| ctx.content_rect())
}

fn clamp_pos_to_bounds(pos: Pos2, size: Vec2, bounds: Rect) -> Pos2 {
    let min_x = bounds.left() + 4.0;
    let min_y = bounds.top() + 4.0;
    let max_x = (bounds.right() - size.x - 4.0).max(min_x);
    let max_y = (bounds.bottom() - size.y - 4.0).max(min_y);
    pos2(pos.x.clamp(min_x, max_x), pos.y.clamp(min_y, max_y))
}

fn default_spawn_pos(bounds: Rect, index: usize, size: f32) -> [f32; 2] {
    let col = (index % 5) as f32;
    let row = (index / 5) as f32;
    let step = size + 8.0;
    let raw = pos2(
        bounds.right() - step * (col + 1.0) - 8.0,
        bounds.bottom() - step * (row + 1.0) - 12.0,
    );
    let clamped = clamp_pos_to_bounds(raw, vec2(size, size), bounds);
    [clamped.x, clamped.y]
}

fn virtual_key_to_egui_key(vk: VirtualKey) -> Option<Key> {
    Some(match vk {
        VirtualKey::Digit1 => Key::Num1,
        VirtualKey::Digit2 => Key::Num2,
        VirtualKey::Digit3 => Key::Num3,
        VirtualKey::Digit4 => Key::Num4,
        VirtualKey::Digit5 => Key::Num5,
        VirtualKey::Digit6 => Key::Num6,
        VirtualKey::Digit7 => Key::Num7,
        VirtualKey::Digit8 => Key::Num8,
        VirtualKey::Digit9 => Key::Num9,
        VirtualKey::Digit0 => Key::Num0,
        VirtualKey::Space => Key::Space,
        VirtualKey::Enter => Key::Enter,
        VirtualKey::Escape => Key::Escape,
        VirtualKey::Tab => Key::Tab,
        VirtualKey::Backspace => Key::Backspace,
        VirtualKey::Delete => Key::Delete,
        VirtualKey::ArrowUp => Key::ArrowUp,
        VirtualKey::ArrowDown => Key::ArrowDown,
        VirtualKey::ArrowLeft => Key::ArrowLeft,
        VirtualKey::ArrowRight => Key::ArrowRight,
        VirtualKey::F1 => Key::F1,
        VirtualKey::F2 => Key::F2,
        VirtualKey::F3 => Key::F3,
        VirtualKey::F4 => Key::F4,
        VirtualKey::F5 => Key::F5,
        VirtualKey::F6 => Key::F6,
        VirtualKey::F7 => Key::F7,
        VirtualKey::F8 => Key::F8,
        VirtualKey::F9 => Key::F9,
        VirtualKey::F10 => Key::F10,
        VirtualKey::F11 => Key::F11,
        VirtualKey::F12 => Key::F12,
        VirtualKey::LetterA => Key::A,
        VirtualKey::LetterB => Key::B,
        VirtualKey::LetterC => Key::C,
        VirtualKey::LetterD => Key::D,
        VirtualKey::LetterE => Key::E,
        VirtualKey::LetterF => Key::F,
        VirtualKey::LetterG => Key::G,
        VirtualKey::LetterH => Key::H,
        VirtualKey::LetterI => Key::I,
        VirtualKey::LetterJ => Key::J,
        VirtualKey::LetterK => Key::K,
        VirtualKey::LetterL => Key::L,
        VirtualKey::LetterM => Key::M,
        VirtualKey::LetterN => Key::N,
        VirtualKey::LetterO => Key::O,
        VirtualKey::LetterP => Key::P,
        VirtualKey::LetterQ => Key::Q,
        VirtualKey::LetterR => Key::R,
        VirtualKey::LetterS => Key::S,
        VirtualKey::LetterT => Key::T,
        VirtualKey::LetterU => Key::U,
        VirtualKey::LetterV => Key::V,
        VirtualKey::LetterW => Key::W,
        VirtualKey::LetterX => Key::X,
        VirtualKey::LetterY => Key::Y,
        VirtualKey::LetterZ => Key::Z,
    })
}

fn floating_keys_file_path() -> PathBuf {
    grimlite_bot::options::app_data_dir().join(FLOATING_KEYS_FILE_NAME)
}

fn serialize_config(
    visible: bool,
    locked: bool,
    next_id: u64,
    buttons: &[FloatingKeyButton],
) -> String {
    let list: Vec<Value> = buttons
        .iter()
        .map(|b| {
            json!({
                "id": b.id,
                "key": b.key.id(),
                "label": b.label,
                "x": b.pos[0],
                "y": b.pos[1],
                "size": b.size,
                "opacity": b.opacity,
                "enabled": b.enabled,
            })
        })
        .collect();
    serde_json::to_string_pretty(&json!({
        "visible": visible,
        "locked": locked,
        "next_id": next_id,
        "buttons": list,
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

fn parse_config(raw: &str) -> Option<StoredConfig> {
    let val: Value = serde_json::from_str(raw).ok()?;
    let obj = val.as_object()?;
    let visible = obj.get("visible").and_then(Value::as_bool).unwrap_or(true);
    let locked = obj.get("locked").and_then(Value::as_bool).unwrap_or(false);
    let arr = obj.get("buttons").and_then(Value::as_array)?;
    let mut buttons = Vec::with_capacity(arr.len());
    let mut max_id = 0u64;

    for (idx, entry) in arr.iter().enumerate() {
        let Some(k_str) = entry.get("key").and_then(Value::as_str) else {
            continue;
        };
        let Some(key) = VirtualKey::from_id(k_str) else {
            continue;
        };
        let id = entry
            .get("id")
            .and_then(Value::as_u64)
            .filter(|id| *id > 0)
            .unwrap_or(idx as u64 + 1);
        max_id = max_id.max(id);
        let label = entry
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let x = entry.get("x").and_then(Value::as_f64).unwrap_or(400.0) as f32;
        let y = entry.get("y").and_then(Value::as_f64).unwrap_or(280.0) as f32;
        let size = entry
            .get("size")
            .and_then(Value::as_f64)
            .map_or(DEFAULT_BUTTON_SIZE, |v| {
                (v as f32).clamp(MIN_BUTTON_SIZE, MAX_BUTTON_SIZE)
            });
        let opacity = entry
            .get("opacity")
            .and_then(Value::as_f64)
            .map_or(DEFAULT_OPACITY, |v| (v as f32).clamp(MIN_OPACITY, 1.0));
        let enabled = entry.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        buttons.push(FloatingKeyButton {
            id,
            key,
            label,
            pos: [x, y],
            size,
            opacity,
            enabled,
        });
    }

    let next_id = obj
        .get("next_id")
        .and_then(Value::as_u64)
        .unwrap_or(max_id + 1)
        .max(max_id + 1);

    Some(StoredConfig {
        visible,
        locked,
        next_id,
        buttons,
    })
}

fn load_config() -> StoredConfig {
    let path = floating_keys_file_path();
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Some(parsed) = parse_config(&raw)
    {
        return parsed;
    }
    StoredConfig {
        visible: true,
        locked: false,
        next_id: 1,
        buttons: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_keys_json_roundtrip_preserves_buttons_and_flags() {
        let buttons = vec![
            FloatingKeyButton {
                id: 1,
                key: VirtualKey::Digit1,
                label: String::new(),
                pos: [512.5, 320.0],
                size: 48.0,
                opacity: 0.85,
                enabled: true,
            },
            FloatingKeyButton {
                id: 2,
                key: VirtualKey::Space,
                label: "Jump".to_string(),
                pos: [620.0, 290.0],
                size: 56.0,
                opacity: 0.6,
                enabled: false,
            },
        ];
        let raw = serialize_config(false, true, 3, &buttons);
        let parsed = parse_config(&raw).expect("valid config json should parse");
        assert!(!parsed.visible);
        assert!(parsed.locked);
        assert_eq!(parsed.next_id, 3);
        assert_eq!(parsed.buttons.len(), 2);
        assert_eq!(parsed.buttons[0].key, VirtualKey::Digit1);
        assert_eq!(parsed.buttons[0].display_caption(), "1");
        assert_eq!(parsed.buttons[1].key, VirtualKey::Space);
        assert_eq!(parsed.buttons[1].display_caption(), "Jump");
        assert!(!parsed.buttons[1].enabled);
    }

    #[test]
    fn tapping_locked_floating_button_queues_key_action() {
        let ctx = Context::default();
        let mut mgr = FloatingKeysWindow::new();
        mgr.buttons.clear();
        mgr.visible = true;
        mgr.locked = true;
        mgr.add_button(VirtualKey::Digit3, String::new(), [120.0, 120.0], 44.0, 0.8);

        let press_pos = pos2(142.0, 142.0);
        let make_input = |events| egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 480.0))),
            events,
            ..Default::default()
        };

        // Frame 1 & 2: complete initial sizing pass and populate Areas/widget rects
        for _ in 0..2 {
            let mut out = ctx.run_ui(make_input(vec![]), |ui| {
                mgr.show_overlay(ui.ctx());
            });
            out.textures_delta.clear();
        }

        // Frame 2: pointer down on button
        let mut out = ctx.run_ui(
            make_input(vec![
                egui::Event::PointerMoved(press_pos),
                egui::Event::PointerButton {
                    pos: press_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            |ui| {
                mgr.show_overlay(ui.ctx());
            },
        );
        out.textures_delta.clear();

        // Frame 3: pointer release on button
        let mut out = ctx.run_ui(
            make_input(vec![egui::Event::PointerButton {
                pos: press_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]),
            |ui| {
                mgr.show_overlay(ui.ctx());
            },
        );
        out.textures_delta.clear();

        let actions = mgr.take_pending_key_actions();
        assert!(
            actions
                .iter()
                .any(|a| a.key == VirtualKey::Digit3 && matches!(a.phase, KeyPressPhase::Down | KeyPressPhase::Tap)),
            "expected key down/tap for Digit3, got {actions:?}"
        );
        assert!(
            actions
                .iter()
                .any(|a| a.key == VirtualKey::Digit3 && matches!(a.phase, KeyPressPhase::Up | KeyPressPhase::Tap)),
            "expected key up/tap for Digit3, got {actions:?}"
        );
    }
}
