//! BeastQuest Design System (SSOT): flat, matte Apple-style dark gray with a muted gold accent.
//!
//! Direction from the owner's design brief (docs/DESIGN-BRIEF.md, "Look"): `#1c1c1e` surfaces,
//! no gradients, glow or gloss, system font, 8 to 12 px corners, filled buttons in a muted matte
//! gold, comfortable spacing and thin one-weight line icons (`crate::shell::icons`).
//!
//! Every color is a [`Palette`] role, every size a token in [`Type`], [`Space`] or [`Radius`].
//! Semantic colors stay distinct from the brand gold: success green, warning yellow, danger red,
//! HP red, MP blue and target orange.
//! - Sunken input fields (`text_input`, `num_input`): darkest inset fill and a hairline border
//! - Dropdown selectors (`dropdown`): flat raised surface
//! - Action buttons (`primary_button`, `danger_button`, `toggle_button`): flat fills, no borders glow
//! - Section cards (`card`): flat raised panel with a hairline border and a plain title

use egui::emath::Numeric;
use egui::{
    Color32, ComboBox, Context, CornerRadius, DragValue, Margin, Response, RichText, Stroke,
    TextEdit, Ui, Visuals, WidgetText,
};
use std::hash::Hash;
use std::ops::RangeInclusive;

/// Color roles for BeastQuest (Desktop, Headless and Android).
pub struct Palette;

impl Palette {
    /// Sidebar, top bar and window background: Apple dark gray `#1c1c1e`.
    pub const BG_BASE: Color32 = Color32::from_rgb(28, 28, 30);
    /// Cards and lists inside a window: one step up from the base.
    pub const BG_SURFACE: Color32 = Color32::from_rgb(36, 36, 38);
    /// Every other row of a long list.
    pub const BG_ROW_ALT: Color32 = Color32::from_rgb(42, 42, 44);
    /// Window header strip, popovers, the tour card and raised controls: `#2c2c2e`.
    pub const BG_ELEVATED: Color32 = Color32::from_rgb(44, 44, 46);
    /// Status pills in the top bar (darker than the bar so they read as wells).
    pub const BG_PILL: Color32 = Color32::from_rgb(24, 24, 26);
    /// Sunken text and number fields, log and list wells.
    pub const BG_INPUT: Color32 = Color32::from_rgb(20, 20, 22);
    pub const BG_DROPDOWN: Color32 = Color32::from_rgb(44, 44, 46);
    pub const BG_DROPDOWN_HOVER: Color32 = Color32::from_rgb(58, 58, 60);
    /// Secondary (gray) buttons at rest, hovered and pressed.
    pub const BG_BUTTON: Color32 = Color32::from_rgb(44, 44, 46);
    pub const BG_BUTTON_HOVER: Color32 = Color32::from_rgb(58, 58, 60);
    pub const BG_BUTTON_ACTIVE: Color32 = Color32::from_rgb(36, 36, 38);
    /// What dims the window behind the tour, the setup screen and dialogs.
    pub const SCRIM: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 150);
    /// Drop shadow under floating windows and popovers (a shadow, not a glow).
    pub const SHADOW: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 110);

    /// Dividers and card edges. Decorative: nothing depends on seeing them.
    pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(52, 52, 55);
    /// Edges of floating windows, popovers and the active account tab.
    pub const BORDER_STRONG: Color32 = Color32::from_rgb(68, 68, 71);
    /// Outline of controls whose edge is how you find them (fields, checkboxes, buttons):
    /// at least 3:1 against every surface a control sits on (WCAG 2.1, 1.4.11).
    pub const BORDER_CONTROL: Color32 = Color32::from_rgb(118, 118, 124);
    /// The same outline under the pointer.
    pub const BORDER_HOVER: Color32 = Color32::from_rgb(150, 150, 156);
    /// Keyboard focus ring and the edge of an open dropdown.
    pub const BORDER_FOCUS: Color32 = Color32::from_rgb(201, 164, 98);

    /// Muted matte gold: selected sidebar item, focus, links, accent text.
    pub const ACCENT_BRAND: Color32 = Color32::from_rgb(201, 164, 98);
    pub const ACCENT_BRAND_HOVER: Color32 = Color32::from_rgb(214, 180, 118);
    /// Filled primary buttons (text on them is [`Self::ON_ACCENT`]).
    pub const ACCENT_PRIMARY: Color32 = Color32::from_rgb(176, 142, 82);
    pub const ACCENT_PRIMARY_HOVER: Color32 = Color32::from_rgb(190, 156, 96);
    pub const ACCENT_PRIMARY_ACTIVE: Color32 = Color32::from_rgb(164, 132, 76);
    pub const ACCENT_PRIMARY_BORDER: Color32 = Color32::from_rgb(176, 142, 82);
    /// Dark text on gold fills (5:1 or better on every gold fill; white on gold is under 3.5:1).
    pub const ON_ACCENT: Color32 = Color32::from_rgb(28, 24, 18);
    /// Selection background (selected rows, sidebar item): gold at low strength on gray.
    pub const ACCENT_SELECT: Color32 = Color32::from_rgb(70, 61, 44);
    /// Matte look: no glow. Kept as a role so older call sites compile; paints nothing.
    pub const ACCENT_GLOW: Color32 = Color32::TRANSPARENT;

    pub const SUCCESS: Color32 = Color32::from_rgb(98, 196, 124);
    pub const SUCCESS_DIM: Color32 = Color32::from_rgb(76, 160, 100);
    pub const SUCCESS_BG: Color32 = Color32::from_rgb(34, 58, 42);
    pub const SUCCESS_BG_HOVER: Color32 = Color32::from_rgb(42, 72, 52);
    pub const SUCCESS_BG_ACTIVE: Color32 = Color32::from_rgb(28, 48, 35);
    pub const WARNING: Color32 = Color32::from_rgb(232, 200, 76);
    pub const WARNING_BG: Color32 = Color32::from_rgb(78, 66, 26);
    pub const WARNING_BG_HOVER: Color32 = Color32::from_rgb(96, 81, 32);
    /// Red text and icons: 4.5:1 or better on every gray surface and on [`Self::DANGER_BG`].
    pub const DANGER: Color32 = Color32::from_rgb(244, 134, 126);
    pub const DANGER_BG: Color32 = Color32::from_rgb(66, 34, 34);
    pub const DANGER_BG_HOVER: Color32 = Color32::from_rgb(86, 42, 41);
    pub const DANGER_BG_ACTIVE: Color32 = Color32::from_rgb(54, 28, 28);
    pub const DANGER_BORDER: Color32 = Color32::from_rgb(122, 56, 54);

    pub const HP_FILL: Color32 = Color32::from_rgb(196, 64, 58);
    pub const MP_FILL: Color32 = Color32::from_rgb(64, 128, 212);
    pub const TARGET_FILL: Color32 = Color32::from_rgb(214, 118, 56);
    /// Meters and progress bars: done (green) and in progress or neutral (blue).
    pub const METER_OK: Color32 = Color32::from_rgb(76, 160, 100);
    pub const METER_PROGRESS: Color32 = Color32::from_rgb(64, 128, 212);

    /// Game data kinds in the explorers (item rarity tiers, list kinds). Text colors, each 4.5:1
    /// or better on the list surfaces.
    pub const DATA_COMMON: Color32 = Color32::from_rgb(220, 220, 220);
    pub const DATA_RARE: Color32 = Color32::from_rgb(171, 225, 215);
    pub const DATA_EPIC: Color32 = Color32::from_rgb(206, 172, 144);
    pub const DATA_LEGENDARY: Color32 = Color32::from_rgb(245, 157, 217);
    pub const DATA_QUEST: Color32 = Color32::from_rgb(201, 171, 176);
    pub const DATA_DROP: Color32 = Color32::from_rgb(225, 151, 207);
    pub const DATA_ITEM: Color32 = Color32::from_rgb(156, 216, 240);
    /// Faint guide lines and hover washes drawn over a list (white at very low strength).
    pub const WASH_FAINT: Color32 = Color32::from_rgba_premultiplied(4, 4, 4, 4);
    pub const WASH: Color32 = Color32::from_rgba_premultiplied(11, 11, 11, 11);
    pub const GUIDE: Color32 = Color32::from_rgba_premultiplied(14, 14, 14, 14);
    /// Images drawn as they are (no tint).
    pub const IMAGE: Color32 = Color32::WHITE;

    /// Matte look: no gloss highlight. Kept as a role so older call sites compile; paints nothing.
    pub const GLASS_HIGHLIGHT: Color32 = Color32::TRANSPARENT;

    /// Body text, labels, values.
    pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(235, 235, 240);
    /// Window and card titles, the hovered sidebar item.
    pub const TEXT_TITLE: Color32 = Color32::from_rgb(242, 242, 247);
    /// Secondary text: helper lines, hints, placeholders. 4.5:1 or better on every surface,
    /// hover fill and selection it is drawn on.
    pub const TEXT_MUTED: Color32 = Color32::from_rgb(168, 168, 174);
    /// Section captions and quiet labels on the plain surfaces (base, surface, elevated, list
    /// rows); never on a hover or selected fill. 4.5:1 or better there.
    pub const TEXT_FAINT: Color32 = Color32::from_rgb(147, 147, 153);
    /// Labels of disabled controls only (WCAG exempts inactive controls from contrast).
    pub const TEXT_DISABLED: Color32 = Color32::from_rgb(108, 108, 114);
}

/// Type scale in points. Body text is 14 (egui's default was 12.5): the brief asks for bigger text.
/// Nothing a person must read is smaller than [`Type::CAPTION`].
pub struct Type;

impl Type {
    /// Captions, badges, section names, the helper line under a window title.
    pub const CAPTION: f32 = 12.0;
    /// Notes and hints under a control (a step under body, still easy to read).
    pub const NOTE: f32 = 13.0;
    /// Labels, inputs, list rows.
    pub const BODY: f32 = 14.0;
    pub const BUTTON: f32 = 14.0;
    /// Window and card titles.
    pub const TITLE: f32 = 15.0;
    /// The app name in the sidebar.
    pub const BRAND: f32 = 16.0;
    /// Titles of the tour card and the course panel.
    pub const SUBHEADING: f32 = 17.0;
    /// Section headings (About, guides, the setup screen).
    pub const HEADING: f32 = 19.0;
    pub const MONO: f32 = 13.0;
    /// Tiny key labels drawn inside the floating key overlay (not text a person reads to act).
    pub const KEYCAP: f32 = 9.0;
}

/// Spacing scale in points ("Comfortable" in the brief). Every gap in the UI is one of these.
pub struct Space;

impl Space {
    pub const XXS: f32 = 2.0;
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 6.0;
    pub const MD: f32 = 10.0;
    pub const LG: f32 = 14.0;
    pub const XL: f32 = 20.0;
    pub const XXL: f32 = 28.0;
    /// Height of buttons, fields and dropdowns.
    pub const CONTROL_H: f32 = 28.0;
    /// The one main button of a page that asks a single question, as wide as the page.
    pub const MAIN_H: f32 = 38.0;
    /// A `choice_row` without and with a note.
    pub const CHOICE_H: f32 = 48.0;
    pub const CHOICE_NOTE_H: f32 = 56.0;
    /// Height of buttons inside list rows and dense toolbars.
    pub const CONTROL_H_COMPACT: f32 = 22.0;
    /// Gap between widgets in a row / between rows.
    pub const ITEM: egui::Vec2 = egui::vec2(8.0, 7.0);
    /// Gap between the columns and rows of a label and value grid.
    pub const GRID: egui::Vec2 = egui::vec2(10.0, 6.0);
    pub const BUTTON_PAD: egui::Vec2 = egui::vec2(12.0, 4.0);
    /// Inner padding of a window body or docked tool.
    pub const WINDOW_PAD: Margin = Margin::symmetric(14, 12);
}

/// Inner padding of frames (margins), as egui `Margin`s.
pub struct Pad;

impl Pad {
    /// A window body or docked tool.
    pub const WINDOW: Margin = Space::WINDOW_PAD;
    /// A card.
    pub const CARD: Margin = Margin::symmetric(12, 10);
    /// A dialog or the setup screen.
    pub const DIALOG: Margin = Margin::same(22);
    /// The tour card, the course panel and other popovers.
    pub const POPOVER: Margin = Margin::same(18);
    /// A banner or notice row.
    pub const BANNER: Margin = Margin::symmetric(14, 8);
    /// A list row or a small framed group.
    pub const ROW: Margin = Margin::symmetric(10, 6);
    /// A small framed group with a little more air.
    pub const GROUP: Margin = Margin::same(8);
    /// A menu.
    pub const MENU: Margin = Margin::same(6);
    /// A tight frame around a single control.
    pub const TIGHT: Margin = Margin::same(4);
    /// A chip or badge.
    pub const CHIP: Margin = Margin::symmetric(6, 2);
    /// The top bar (height comes from the bar itself).
    pub const BAR: Margin = Margin::symmetric(10, 0);
    /// A window header strip.
    pub const HEADER: Margin = Margin::symmetric(12, 7);
    /// Text inside a field.
    pub const FIELD: Margin = Margin::symmetric(6, 1);
}

/// Corner radii in points. The brief: windows and cards 10 to 12, controls 8. Small marks
/// (badges, meter bars, drag grips) use the two small steps so they do not turn into pills.
pub struct Radius;

impl Radius {
    /// Meter bars, grips, tiny marks.
    pub const MARK: u8 = 2;
    /// Badges, chips, keycaps.
    pub const CHIP: u8 = 4;
    pub const SMALL: u8 = 6;
    pub const CONTROL: u8 = 8;
    pub const CARD: u8 = 10;
    pub const WINDOW: u8 = 12;
}

/// Line widths in points.
pub struct Line;

impl Line {
    /// Borders, dividers, outlines.
    pub const HAIRLINE: f32 = 1.0;
    /// Line icons (one weight everywhere, see `shell::icons`).
    pub const ICON: f32 = 1.5;
    /// Keyboard focus ring and the selected state of a mark.
    pub const FOCUS: f32 = 1.5;
    /// The tour highlight and other emphasis rings.
    pub const EMPHASIS: f32 = 2.0;
}

/// Motion. Only short fades and slides; none of them carries meaning on its own.
pub struct Motion;

impl Motion {
    /// egui's animation time for collapsing sections, tooltips and toggles.
    pub const STANDARD: f32 = 0.12;
}

/// Shadows. Floating windows and popovers get one soft shadow; nothing else does.
pub struct Elevation;

impl Elevation {
    pub const WINDOW: egui::Shadow = egui::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Palette::SHADOW,
    };
    pub const POPOVER: egui::Shadow = egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Palette::SHADOW,
    };
    pub const MENU: egui::Shadow = egui::Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Palette::SHADOW,
    };
}

/// The same comfortable density for every window body. Replaces the old per-window compact
/// overrides (item spacing 5x4, 20 px controls).
pub fn comfortable(ui: &mut Ui) {
    let s = ui.spacing_mut();
    s.item_spacing = Space::ITEM;
    s.button_padding = Space::BUTTON_PAD;
    s.interact_size.y = Space::CONTROL_H;
}

/// Comfortable spacing for dense lists inside a window (the Bot step list, explorers): rows a
/// little tighter than ordinary controls so long lists stay readable.
pub fn comfortable_list(ui: &mut Ui) {
    let sp = ui.spacing_mut();
    sp.item_spacing = egui::vec2(6.0, 4.0);
    sp.button_padding = egui::vec2(8.0, 3.0);
    sp.interact_size.y = 24.0;
}

/// The one look for "nothing here yet": muted, plain words, wrapped, saying what to do next
/// where there is something to do.
pub fn empty_state(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .size(Type::BODY - 1.0)
                .color(Palette::TEXT_MUTED),
        )
        .wrap(),
    );
}

/// Applies the BeastQuest look globally to an `egui::Context`: colors, type scale, spacing, radii.
pub fn apply(ctx: &Context) {
    let mut visuals = Visuals::dark();

    visuals.panel_fill = Palette::BG_BASE;
    visuals.window_fill = Palette::BG_BASE;
    visuals.faint_bg_color = Palette::BG_SURFACE;
    visuals.extreme_bg_color = Palette::BG_INPUT;
    visuals.code_bg_color = Palette::BG_INPUT;
    visuals.hyperlink_color = Palette::ACCENT_BRAND;
    visuals.weak_text_color = Some(Palette::TEXT_MUTED);
    visuals.slider_trailing_fill = true;

    visuals.window_corner_radius = CornerRadius::same(Radius::WINDOW);
    visuals.window_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_STRONG);
    // A soft drop shadow separates a floating window from the game (macOS does the same); it is
    // a shadow, not a glow, so it stays within the matte look.
    visuals.window_shadow = Elevation::WINDOW;
    visuals.popup_shadow = Elevation::MENU;
    visuals.menu_corner_radius = CornerRadius::same(Radius::CONTROL);

    visuals.selection.bg_fill = Palette::ACCENT_SELECT;
    // Gold: the focus ring of text fields and the text of selected items.
    visuals.selection.stroke = Stroke::new(Line::HAIRLINE, Palette::ACCENT_BRAND);

    let control = CornerRadius::same(Radius::CONTROL);

    // Non-interactive surfaces (labels, separators, frames)
    visuals.widgets.noninteractive.bg_fill = Palette::BG_SURFACE;
    visuals.widgets.noninteractive.weak_bg_fill = Palette::BG_SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(Line::HAIRLINE, Palette::TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = control;

    // Resting controls: flat fill, hairline border.
    visuals.widgets.inactive.bg_fill = Palette::BG_BUTTON;
    visuals.widgets.inactive.weak_bg_fill = Palette::BG_BUTTON;
    visuals.widgets.inactive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_CONTROL);
    visuals.widgets.inactive.fg_stroke = Stroke::new(Line::HAIRLINE, Palette::TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = control;
    visuals.widgets.inactive.expansion = 0.0;

    // Hover: one step lighter, lighter border, no size jump.
    visuals.widgets.hovered.bg_fill = Palette::BG_BUTTON_HOVER;
    visuals.widgets.hovered.weak_bg_fill = Palette::BG_BUTTON_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_HOVER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(Line::HAIRLINE, Palette::TEXT_TITLE);
    visuals.widgets.hovered.corner_radius = control;
    visuals.widgets.hovered.expansion = 0.0;

    // Pressed: darker fill, gold edge.
    visuals.widgets.active.bg_fill = Palette::BG_BUTTON_ACTIVE;
    visuals.widgets.active.weak_bg_fill = Palette::BG_BUTTON_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(Line::FOCUS, Palette::BORDER_FOCUS);
    visuals.widgets.active.fg_stroke = Stroke::new(Line::HAIRLINE, Palette::TEXT_TITLE);
    visuals.widgets.active.corner_radius = control;
    visuals.widgets.active.expansion = 0.0;

    // Open dropdown or popup trigger: gold edge.
    visuals.widgets.open.bg_fill = Palette::BG_DROPDOWN;
    visuals.widgets.open.weak_bg_fill = Palette::BG_DROPDOWN;
    visuals.widgets.open.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::ACCENT_BRAND);
    visuals.widgets.open.fg_stroke = Stroke::new(Line::HAIRLINE, Palette::TEXT_TITLE);
    visuals.widgets.open.corner_radius = control;
    visuals.widgets.open.expansion = 0.0;

    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
    ctx.set_visuals_of(egui::Theme::Light, visuals);

    // Slim, auto-hiding floating scrollbars (hidden when idle, visible on hover or scrolling).
    let scroll = egui::style::ScrollStyle {
        floating: true,
        bar_width: 6.0,
        floating_width: 4.0,
        floating_allocated_width: 0.0,
        bar_inner_margin: 3.0,
        bar_outer_margin: 2.0,
        handle_min_length: 24.0,
        foreground_color: true,
        dormant_background_opacity: 0.0,
        active_background_opacity: 0.16,
        interact_background_opacity: 0.38,
        dormant_handle_opacity: 0.0,
        active_handle_opacity: 0.55,
        interact_handle_opacity: 0.78,
        ..egui::style::ScrollStyle::floating()
    };
    ctx.all_styles_mut(|style| {
        style.spacing.scroll = scroll;
        apply_type_and_spacing(style);
    });
    apply_motion(ctx, crate::system::prefers_reduced_motion());
}

/// Motion for the whole UI: [`Motion::STANDARD`], or none at all when the person asked macOS to
/// reduce motion (System Settings, Accessibility, Display). Smooth scrolling goes too.
pub fn apply_motion(ctx: &Context, reduced: bool) {
    ctx.all_styles_mut(|style| {
        style.animation_time = if reduced { 0.0 } else { Motion::STANDARD };
        style.scroll_animation = if reduced {
            egui::style::ScrollAnimation::none()
        } else {
            egui::style::ScrollAnimation::default()
        };
    });
}

/// The type scale and comfortable spacing as egui text styles and spacing (split out for tests).
pub fn apply_type_and_spacing(style: &mut egui::Style) {
    use egui::{FontFamily, FontId, TextStyle};
    style.text_styles = [
        (TextStyle::Small, FontId::new(Type::CAPTION, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(Type::BODY, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(Type::BUTTON, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new(Type::HEADING, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(Type::MONO, FontFamily::Monospace)),
    ]
    .into();
    let s = &mut style.spacing;
    s.item_spacing = Space::ITEM;
    s.button_padding = Space::BUTTON_PAD;
    s.interact_size = egui::vec2(40.0, Space::CONTROL_H);
    s.menu_margin = Margin::same(6);
    s.window_margin = Margin::same(0);
    s.icon_width = 16.0;
    s.icon_width_inner = 9.0;
    s.icon_spacing = 6.0;
    s.combo_height = 320.0;
    style.interaction.tooltip_delay = 0.35;
}

/// Flat dark window frame with zero inner margin so [`window_header`] sits flush edge-to-edge.
pub fn window_frame(ctx: &Context) -> egui::Frame {
    egui::Frame::window(&ctx.global_style()).inner_margin(Margin::ZERO)
}

/// Tracks active closable windows in focus order and consumes `Escape` only for the topmost
/// focused window (when no popup/dropdown is open above it).
/// Where the keyboard focus ring goes this pass: around the focused control, if one is.
pub fn focus_ring(ctx: &Context) -> Option<egui::Rect> {
    let id = ctx.memory(|m| m.focused())?;
    let resp = ctx.read_response(id)?;
    resp.rect.is_positive().then(|| resp.rect.expand(Space::XXS))
}

/// Draws one gold ring around whatever has keyboard focus, on top of everything, so Tab always
/// shows where you are (egui's own widgets only brighten a little on focus).
pub fn paint_focus_ring(ctx: &Context) {
    if let Some(rect) = focus_ring(ctx) {
        ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("beastquest_focus_ring")))
            .rect_stroke(
                rect,
                CornerRadius::same(Radius::CONTROL),
                Stroke::new(Line::FOCUS, Palette::BORDER_FOCUS),
                egui::StrokeKind::Outside,
            );
    }
}

pub fn consume_esc_if_focused(ui: &Ui) -> bool {
    let ctx = ui.ctx();
    let layer_id = ui.layer_id();
    let stack_id = egui::Id::new("grimlite_window_focus_stack");

    let press_pos = ctx.input(|i| {
        i.pointer
            .any_pressed()
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    let clicked_this_layer = press_pos.and_then(|pos| ctx.layer_id_at(pos)) == Some(layer_id);
    let visible_layers = ctx.memory(|m| m.areas().visible_layer_ids());

    let is_top = ctx.data_mut(|d| {
        let stack = d.get_temp_mut_or_default::<Vec<egui::LayerId>>(stack_id);
        stack.retain(|l| *l == layer_id || visible_layers.contains(l));
        if let Some(pos) = stack.iter().position(|l| *l == layer_id) {
            if clicked_this_layer {
                stack.remove(pos);
                stack.push(layer_id);
            }
        } else {
            stack.push(layer_id);
        }
        // Keep Foreground modals ordered above Middle windows while preserving recency within each Order.
        stack.sort_by_key(|l| l.order);
        stack.last() == Some(&layer_id)
    });

    if is_top
        && !egui::Popup::is_any_open(ctx)
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        ctx.data_mut(|d| {
            let stack = d.get_temp_mut_or_default::<Vec<egui::LayerId>>(stack_id);
            stack.retain(|l| *l != layer_id);
        });
        return true;
    }
    false
}

/// Custom flat dark window header bar matching BeastQuest's card/toolbar aesthetic:
/// crimson (or custom) left accent bar, bold title, optional collapse chevron, and close button.
pub fn window_header(
    ui: &mut Ui,
    title: &str,
    accent: Option<Color32>,
    collapsed: Option<&mut bool>,
    open: Option<&mut bool>,
) {
    window_header_with_extra(ui, title, accent, collapsed, open, |_| {});
}

/// Same as [`window_header`], with an extra right-aligned header slot (rendered left of collapse/close).
pub fn window_header_with_extra(
    ui: &mut Ui,
    title: &str,
    accent: Option<Color32>,
    collapsed: Option<&mut bool>,
    open: Option<&mut bool>,
    extra: impl FnOnce(&mut Ui),
) {
    let is_collapsed = collapsed.as_deref().copied().unwrap_or(false);
    let r = Radius::WINDOW - 1;
    let resp = egui::Frame::new()
        .fill(Palette::BG_ELEVATED)
        .corner_radius(CornerRadius {
            nw: r,
            ne: r,
            sw: if is_collapsed { r } else { 0 },
            se: if is_collapsed { r } else { 0 },
        })
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // Only alerts carry a colored mark (e.g. the staff warning); ordinary windows
                // stay plain.
                if let Some(accent) = accent {
                    let (mark, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(mark.center(), 4.0, accent);
                }

                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(Type::TITLE)
                            .strong()
                            .color(Palette::TEXT_TITLE),
                    )
                    .selectable(false)
                    .truncate(),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if let Some(is_open) = open {
                        let close = crate::shell::icons::icon_button(
                            ui,
                            crate::shell::icons::Icon::Close,
                            "Close",
                        );
                        if close.clicked() || consume_esc_if_focused(ui) {
                            *is_open = false;
                        }
                    }

                    if let Some(col_flag) = collapsed {
                        let (icon, hint) = if *col_flag {
                            (crate::shell::icons::Icon::ChevronRight, "Expand")
                        } else {
                            (crate::shell::icons::Icon::ChevronDown, "Collapse")
                        };
                        if crate::shell::icons::icon_button(ui, icon, hint).clicked() {
                            *col_flag = !*col_flag;
                        }
                    }

                    extra(ui);
                });
            });
        })
        .response;

    if !is_collapsed {
        let y = resp.rect.bottom();
        ui.painter().line_segment(
            [
                egui::pos2(resp.rect.left(), y),
                egui::pos2(resp.rect.right(), y),
            ],
            Stroke::new(Line::HAIRLINE, Palette::BORDER_SUBTLE),
        );
    }
}

/// Flat raised card with a hairline border and a plain title (no accent bar, no gloss line).
pub fn card(ui: &mut Ui, title: &str, add_contents: impl FnOnce(&mut Ui)) {
    let frame = egui::Frame::new()
        .fill(Palette::BG_SURFACE)
        .stroke(Stroke::new(Line::HAIRLINE, Palette::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(Radius::CARD))
        .inner_margin(Margin::symmetric(12, 10));
    // Subtract full frame margin (inner_margin + 2 * stroke.width) so the outer rect
    // never exceeds available_width() and triggers an infinite resize loop inside Panels.
    let target_inner_w = (ui.available_width() - frame.total_margin().sum().x)
        .floor()
        .max(40.0);
    frame.show(ui, |ui| {
        ui.set_width(target_inner_w);
        ui.set_max_width(target_inner_w);
        if !title.is_empty() {
            ui.label(
                RichText::new(title)
                    .size(Type::BODY)
                    .strong()
                    .color(Palette::TEXT_TITLE),
            );
            ui.add_space(Space::XS);
        }
        add_contents(ui);
    });
    // More room between cards ("Comfortable").
    ui.add_space(Space::XS);
}

/// Canonical height matching a standard `egui::Button` in the current `Ui` style.
pub fn control_height(ui: &Ui) -> f32 {
    let text_h = ui.text_style_height(&egui::TextStyle::Button);
    let pad_y = ui.spacing().button_padding.y;
    (text_h + 2.0 * pad_y).max(ui.spacing().interact_size.y)
}

/// Sunken single-line text field with dark inset background and crimson focus outline.
pub fn text_input(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        w.inactive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_CONTROL);
        w.hovered.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_HOVER);

        let h = control_height(ui);
        let mut edit = TextEdit::singleline(value)
            .background_color(Palette::BG_INPUT)
            .desired_width(width)
            .min_size(egui::vec2(0.0, h))
            .margin(Margin::symmetric(6, 1))
            .vertical_align(egui::Align::Center);
        if !hint.is_empty() {
            edit = edit.hint_text(RichText::new(hint).color(Palette::TEXT_MUTED));
        }
        ui.add(edit)
    })
    .inner
}

/// Sunken multi-line text field with dark inset background and crimson focus outline.
pub fn multiline_input(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    rows: usize,
) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        w.inactive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_CONTROL);
        w.hovered.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_HOVER);

        let mut edit = TextEdit::multiline(value)
            .background_color(Palette::BG_INPUT)
            .desired_width(width)
            .desired_rows(rows);
        if !hint.is_empty() {
            edit = edit.hint_text(RichText::new(hint).color(Palette::TEXT_MUTED));
        }
        ui.add(edit)
    })
    .inner
}

/// Sunken multi-line text field with explicit `[width, height]` dimensions.
pub fn multiline_input_sized(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    size: [f32; 2],
) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        w.inactive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_CONTROL);
        w.hovered.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_HOVER);

        let mut edit = TextEdit::multiline(value).background_color(Palette::BG_INPUT);
        if !hint.is_empty() {
            edit = edit.hint_text(RichText::new(hint).color(Palette::TEXT_MUTED));
        }
        ui.add_sized(size, edit)
    })
    .inner
}

/// Sunken numeric input (`DragValue` styled as a flat inset input field).
pub fn num_input<N: Numeric>(
    ui: &mut Ui,
    value: &mut N,
    range: RangeInclusive<N>,
    width: f32,
) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        w.inactive.weak_bg_fill = Palette::BG_INPUT;
        w.inactive.bg_fill = Palette::BG_INPUT;
        w.inactive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_CONTROL);
        w.hovered.weak_bg_fill = Palette::BG_INPUT;
        w.hovered.bg_fill = Palette::BG_INPUT;
        w.hovered.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_HOVER);
        w.active.weak_bg_fill = Palette::BG_INPUT;
        w.active.bg_fill = Palette::BG_INPUT;
        w.active.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::ACCENT_BRAND);

        let h = control_height(ui);
        ui.add_sized([width, h], DragValue::new(value).range(range))
    })
    .inner
}

/// Flat elevated dropdown (`ComboBox`) with clear contrast against card surfaces and inputs.
pub fn dropdown<R>(
    ui: &mut Ui,
    id_salt: impl Hash + std::fmt::Debug,
    selected_text: impl Into<WidgetText>,
    width: f32,
    menu_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    dropdown_with_height(ui, id_salt, selected_text, width, None, menu_contents)
}

/// Flat elevated dropdown (`ComboBox`) with an optional custom popup height.
pub fn dropdown_with_height<R>(
    ui: &mut Ui,
    id_salt: impl Hash + std::fmt::Debug,
    selected_text: impl Into<WidgetText>,
    width: f32,
    popup_height: Option<f32>,
    menu_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        w.inactive.weak_bg_fill = Palette::BG_DROPDOWN;
        w.inactive.bg_fill = Palette::BG_DROPDOWN;
        w.inactive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_CONTROL);
        w.hovered.weak_bg_fill = Palette::BG_DROPDOWN_HOVER;
        w.hovered.bg_fill = Palette::BG_DROPDOWN_HOVER;
        w.hovered.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::BORDER_HOVER);
        w.open.weak_bg_fill = Palette::BG_DROPDOWN;
        w.open.bg_fill = Palette::BG_DROPDOWN;
        w.open.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::ACCENT_BRAND);
        // Tighter side padding than a button so short values ("Enter", "Spawn") fit unclipped.
        ui.spacing_mut().button_padding.x = Space::SM;
        ui.spacing_mut().icon_spacing = Space::XS;
        ui.spacing_mut().icon_width = Space::MD;

        // `ComboBox::width` in egui 0.36 sets the outer button width directly; subtract 1px margin
        // so it aligns cleanly with TextEdit/Button rows without overflowing container width.
        let desired_w = width.max(24.0);
        let row_h = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(
            egui::vec2(desired_w, row_h),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(desired_w);
                ui.set_max_width(desired_w);
                let inner_w = (desired_w - 1.0).max(24.0);
                let mut cb = ComboBox::from_id_salt(id_salt)
                    .selected_text(selected_text)
                    .width(inner_w)
                    .truncate();
                if let Some(h) = popup_height {
                    cb = cb.height(h);
                }
                cb.show_ui(ui, menu_contents)
            },
        )
        .inner
    })
    .inner
}

/// Icon-only Pause / Resume button (amber highlight while paused, muted when disabled).
pub fn pause_button(ui: &mut Ui, paused: bool, enabled: bool, size: [f32; 2]) -> Response {
    let desired = egui::vec2(size[0], size[1]);
    let (rect, resp) = ui.allocate_exact_size(
        desired,
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let resp = if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };

    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let bg = if !enabled {
            Palette::BG_SURFACE
        } else if paused {
            if hovered {
                Palette::WARNING_BG_HOVER
            } else {
                Palette::WARNING_BG
            }
        } else if hovered {
            Palette::BG_BUTTON_HOVER
        } else {
            Palette::BG_BUTTON
        };
        let border = if !enabled {
            Stroke::new(Line::HAIRLINE, Palette::BORDER_SUBTLE)
        } else if paused {
            Stroke::new(Line::HAIRLINE, Palette::WARNING)
        } else {
            Stroke::new(
                Line::HAIRLINE,
                if hovered {
                    Palette::BORDER_HOVER
                } else {
                    Palette::BORDER_CONTROL
                },
            )
        };
        let icon_col = if !enabled {
            Palette::TEXT_MUTED.gamma_multiply(0.5)
        } else if paused || hovered {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_PRIMARY
        };

        let p = ui.painter();
        p.rect(
            rect,
            CornerRadius::same(Radius::CONTROL),
            bg,
            border,
            egui::StrokeKind::Inside,
        );

        let c = rect.center();
        if paused {
            // Resume (Play triangle)
            let pts = vec![
                egui::pos2(c.x - 3.0, c.y - 4.5),
                egui::pos2(c.x + 4.5, c.y),
                egui::pos2(c.x - 3.0, c.y + 4.5),
            ];
            p.add(egui::Shape::convex_polygon(pts, icon_col, Stroke::NONE));
        } else {
            // Pause (two vertical bars)
            let bar_w = 2.4;
            let bar_h = 9.0;
            let bar_gap = 2.6;
            let left_bar = egui::Rect::from_center_size(
                egui::pos2(c.x - (bar_w + bar_gap) * 0.5, c.y),
                egui::vec2(bar_w, bar_h),
            );
            let right_bar = egui::Rect::from_center_size(
                egui::pos2(c.x + (bar_w + bar_gap) * 0.5, c.y),
                egui::vec2(bar_w, bar_h),
            );
            p.rect_filled(left_bar, CornerRadius::same(1), icon_col);
            p.rect_filled(right_bar, CornerRadius::same(1), icon_col);
        }
    }
    resp.on_hover_text(if paused { "Resume bot" } else { "Pause bot" })
}

fn apply_primary_button_visuals(ui: &mut Ui) {
    let w = &mut ui.style_mut().visuals.widgets;
    w.inactive.weak_bg_fill = Palette::ACCENT_PRIMARY;
    w.inactive.bg_fill = Palette::ACCENT_PRIMARY;
    w.inactive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::ACCENT_PRIMARY_BORDER);
    w.hovered.weak_bg_fill = Palette::ACCENT_PRIMARY_HOVER;
    w.hovered.bg_fill = Palette::ACCENT_PRIMARY_HOVER;
    w.hovered.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::ACCENT_BRAND);
    w.active.weak_bg_fill = Palette::ACCENT_PRIMARY_ACTIVE;
    w.active.bg_fill = Palette::ACCENT_PRIMARY_ACTIVE;
    w.active.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::ACCENT_BRAND);
}

/// Filled gold primary button: the one main action of a view (explicit size).
pub fn primary_button(ui: &mut Ui, label: &str, size: [f32; 2]) -> Response {
    primary_button_enabled(ui, true, label, size)
}

/// Filled gold primary button (explicit size + enabled flag).
pub fn primary_button_enabled(ui: &mut Ui, enabled: bool, label: &str, size: [f32; 2]) -> Response {
    ui.scope(|ui| {
        if enabled {
            apply_primary_button_visuals(ui);
            count_primary(ui);
        }
        let text = if enabled {
            RichText::new(label).strong().color(Palette::ON_ACCENT)
        } else {
            RichText::new(label)
        };
        ui.add_enabled(enabled, egui::Button::new(text).min_size(size.into()))
    })
    .inner
}

/// Filled gold primary button (auto-sized).
pub fn primary_btn(ui: &mut Ui, label: &str) -> Response {
    ui.scope(|ui| {
        apply_primary_button_visuals(ui);
        count_primary(ui);
        ui.button(RichText::new(label).strong().color(Palette::ON_ACCENT))
    })
    .inner
}


/// The one main button of a page that asks a single question, as wide as the page. Gray while
/// another button in the window has the gold.
pub fn wide_button(ui: &mut Ui, gold: bool, enabled: bool, label: &str) -> Response {
    let size = [ui.available_width(), Space::MAIN_H];
    // A button puts its label where its layout starts, so the middle needs a centered one.
    ui.vertical_centered(|ui| {
        if gold {
            primary_button_enabled(ui, enabled, label, size)
        } else {
            secondary_button_enabled(ui, enabled, label, size)
        }
    })
    .inner
}

/// One answer to the question a page asks: a full-width row with the answer, an optional note under
/// it and an arrow. Reachable with Tab like any button.
pub fn choice_row(ui: &mut Ui, label: &str, note: &str) -> Response {
    let height = if note.is_empty() { Space::CHOICE_H } else { Space::CHOICE_NOTE_H };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if ui.is_rect_visible(rect) {
        let (fill, border) = if resp.hovered() || resp.has_focus() {
            (Palette::BG_BUTTON_HOVER, Palette::BORDER_HOVER)
        } else {
            (Palette::BG_SURFACE, Palette::BORDER_STRONG)
        };
        let p = ui.painter_at(rect);
        p.rect(rect, CornerRadius::same(Radius::CARD), fill, Stroke::new(Line::HAIRLINE, border), egui::StrokeKind::Inside);
        let left = rect.left() + Space::LG;
        let arrow = egui::Rect::from_center_size(egui::pos2(rect.right() - Space::XL, rect.center().y), egui::Vec2::splat(Space::LG));
        crate::shell::icons::paint(&p, arrow, crate::shell::icons::Icon::ChevronRight, Palette::TEXT_MUTED);
        let line = |text: &str, size: f32, color: Color32| {
            let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), egui::FontId::proportional(size), color);
            job.wrap = egui::text::TextWrapping {
                max_width: (arrow.left() - left - Space::SM).max(1.0),
                max_rows: 1,
                break_anywhere: true,
                ..Default::default()
            };
            p.layout_job(job)
        };
        let title = line(label, Type::TITLE, Palette::TEXT_TITLE);
        if note.is_empty() {
            p.galley(egui::pos2(left, rect.center().y - title.size().y * 0.5), title, Palette::TEXT_TITLE);
        } else {
            let under = line(note, Type::CAPTION, Palette::TEXT_MUTED);
            let top = rect.center().y - (title.size().y + Space::XXS + under.size().y) * 0.5;
            let below = top + title.size().y + Space::XXS;
            p.galley(egui::pos2(left, top), title, Palette::TEXT_TITLE);
            p.galley(egui::pos2(left, below), under, Palette::TEXT_MUTED);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The quiet ways on from a page: text links at its left and right edges. Returns the one pressed.
pub fn link_row<'a>(ui: &mut Ui, left: &[&'a str], right: &[&'a str]) -> Option<&'a str> {
    let mut pressed = None;
    ui.add_space(Space::SM);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::XL;
        for text in left {
            if ui.link(*text).clicked() {
                pressed = Some(*text);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for text in right.iter().rev() {
                if ui.link(*text).clicked() {
                    pressed = Some(*text);
                }
            }
        });
    });
    pressed
}

/// A tab inside a window, for a row of choices that wraps (Make my own): the label, a hover
/// fill, and a gold underline on the selected one. Reachable with Tab like any button.
pub fn nav_item(ui: &mut Ui, selected: bool, label: &str) -> Response {
    let font = egui::FontId::proportional(Type::NOTE);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, Palette::TEXT_PRIMARY);
    let desired = egui::vec2(
        (galley.size().x + Space::SM * 2.0).ceil(),
        Space::CONTROL_H_COMPACT,
    );
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label));
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let p = ui.painter();
        let bg = if selected {
            Some(Palette::ACCENT_SELECT)
        } else if hovered {
            Some(Palette::BG_BUTTON_HOVER)
        } else {
            None
        };
        if let Some(bg) = bg {
            p.rect_filled(rect, CornerRadius::same(Radius::SMALL), bg);
        }
        if selected {
            let bar = egui::Rect::from_min_max(
                egui::pos2(rect.left() + Space::SM, rect.bottom() - Line::EMPHASIS),
                egui::pos2(rect.right() - Space::SM, rect.bottom()),
            );
            p.rect_filled(bar, CornerRadius::same(Radius::MARK), Palette::ACCENT_BRAND);
        }
        let text_col = if selected || hovered { Palette::TEXT_TITLE } else { Palette::TEXT_MUTED };
        p.galley(rect.center() - galley.size() * 0.5, galley, text_col);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
/// Gray secondary button: every action in a view except its one primary.
pub fn secondary_button(ui: &mut Ui, label: &str, size: [f32; 2]) -> Response {
    secondary_button_enabled(ui, true, label, size)
}

/// Gray secondary button (explicit size + enabled flag).
pub fn secondary_button_enabled(ui: &mut Ui, enabled: bool, label: &str, size: [f32; 2]) -> Response {
    ui.add_enabled(enabled, egui::Button::new(label).min_size(size.into()))
}

/// Gray secondary button (auto-sized).
pub fn secondary_btn(ui: &mut Ui, label: &str) -> Response {
    ui.button(label)
}

/// How many filled gold buttons each layer (window) drew this pass. Tests read it to hold
/// every view to one primary action.
#[cfg(test)]
pub(crate) fn primary_counts(ctx: &Context) -> std::collections::HashMap<egui::LayerId, usize> {
    ctx.data(|d| d.get_temp::<PrimaryCounts>(primary_counts_id()).unwrap_or_default().0)
}

/// Starts a fresh count of primary buttons for the pass about to run.
#[cfg(test)]
pub(crate) fn reset_primary_counts(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<PrimaryCounts>(primary_counts_id()));
}

#[cfg(test)]
#[derive(Clone, Default)]
struct PrimaryCounts(std::collections::HashMap<egui::LayerId, usize>);

#[cfg(test)]
fn primary_counts_id() -> egui::Id {
    egui::Id::new("beastquest_primary_counts")
}

fn count_primary(ui: &Ui) {
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        *d.get_temp_mut_or_default::<PrimaryCounts>(primary_counts_id())
            .0
            .entry(ui.layer_id())
            .or_default() += 1;
    });
    #[cfg(not(test))]
    let _ = ui;
}

/// Red destructive button (e.g., `Remove`, `Stop Account`).
pub fn danger_button(ui: &mut Ui, label: &str, enabled: bool, size: [f32; 2]) -> Response {
    ui.scope(|ui| {
        if enabled {
            let w = &mut ui.style_mut().visuals.widgets;
            w.inactive.weak_bg_fill = Palette::DANGER_BG;
            w.inactive.bg_fill = Palette::DANGER_BG;
            w.inactive.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::DANGER_BORDER);
            w.hovered.weak_bg_fill = Palette::DANGER_BG_HOVER;
            w.hovered.bg_fill = Palette::DANGER_BG_HOVER;
            w.hovered.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::DANGER);
            w.active.weak_bg_fill = Palette::DANGER_BG_ACTIVE;
            w.active.bg_fill = Palette::DANGER_BG_ACTIVE;
            w.active.bg_stroke = Stroke::new(Line::HAIRLINE, Palette::DANGER);
        }
        let text = if enabled {
            RichText::new(label).color(Palette::DANGER)
        } else {
            RichText::new(label)
        };
        ui.add_enabled(enabled, egui::Button::new(text).min_size(size.into()))
    })
    .inner
}

/// Reusable N-option flat segmented pill switch (e.g., `[ All | Odd | Even ]`).
/// `selected` is the 0-based index of the active segment.
pub fn segmented_options(
    ui: &mut Ui,
    selected: &mut usize,
    options: &[&str],
    total_width: f32,
) -> Response {
    let height = control_height(ui);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(total_width, height), egui::Sense::click());
    let count = options.len().max(1);
    if *selected >= count {
        *selected = 0;
    }

    if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let rel_x = (pos.x - rect.min.x).clamp(0.0, rect.width() - 0.001);
        let idx = ((rel_x / rect.width().max(1.0)) * count as f32).floor() as usize;
        *selected = idx.min(count - 1);
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(Radius::CONTROL),
            Palette::BG_INPUT,
            Stroke::new(Line::HAIRLINE, Palette::BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );

        let seg_w = rect.width() / count as f32;
        let seg_rect = |i: usize| -> egui::Rect {
            let min_x = rect.min.x + seg_w * i as f32;
            let max_x = if i + 1 == count {
                rect.max.x
            } else {
                rect.min.x + seg_w * (i + 1) as f32
            };
            egui::Rect::from_min_max(egui::pos2(min_x, rect.min.y), egui::pos2(max_x, rect.max.y))
        };

        // Subtle hover highlight on inactive segment
        let hovered_idx = response
            .hovered()
            .then(|| ui.ctx().pointer_hover_pos())
            .flatten()
            .map(|pos| {
                let rel_x = (pos.x - rect.min.x).clamp(0.0, rect.width() - 0.001);
                ((rel_x / rect.width().max(1.0)) * count as f32).floor() as usize
            })
            .map(|i| i.min(count - 1));
        if let Some(hi) = hovered_idx
            && hi != *selected
        {
            painter.rect_filled(
                seg_rect(hi).shrink(2.0),
                CornerRadius::same(Radius::SMALL),
                Color32::from_rgba_unmultiplied(255, 255, 255, 10),
            );
        }

        // Smooth sliding crimson pill
        let anim_idx =
            ui.ctx()
                .animate_value_with_time(response.id.with("seg_slide"), *selected as f32, 0.12);
        let pill_x = rect.min.x + seg_w * anim_idx;
        let active_rect = egui::Rect::from_min_size(
            egui::pos2(pill_x, rect.min.y),
            egui::vec2(seg_w, rect.height()),
        )
        .shrink(2.0);
        painter.rect_filled(active_rect, CornerRadius::same(Radius::SMALL), Palette::ACCENT_BRAND);

        let font = egui::FontId::proportional(Type::BODY);
        for (i, label) in options.iter().enumerate() {
            let color = if i == *selected {
                Palette::ON_ACCENT
            } else if hovered_idx == Some(i) {
                Palette::TEXT_PRIMARY
            } else {
                Palette::TEXT_MUTED
            };
            painter.text(
                seg_rect(i).center(),
                egui::Align2::CENTER_CENTER,
                *label,
                font.clone(),
                color,
            );
        }
    }

    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Reusable 2-option flat segmented pill switch (e.g., `[ HP | MP ]`, `[ <= Lower | >= Greater ]`).
/// `value == false` selects the left segment; `value == true` selects the right segment.
pub fn segmented_switch(
    ui: &mut Ui,
    value: &mut bool,
    left_label: &str,
    right_label: &str,
    total_width: f32,
) -> Response {
    let mut idx = usize::from(*value);
    let resp = segmented_options(ui, &mut idx, &[left_label, right_label], total_width);
    *value = idx != 0;
    resp
}

/// Standard font size (in logical points) for all reusable list item rows.
pub const LIST_ITEM_FONT_SIZE: f32 = Type::BODY;

/// Flat dark list container (`BG_SURFACE` + hairline `BORDER_SUBTLE`) with optional fixed height.
pub fn list_box(ui: &mut Ui, height: Option<f32>, add_contents: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(Palette::BG_SURFACE)
        .stroke(Stroke::new(Line::HAIRLINE, Palette::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(Radius::CARD))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            if let Some(h) = height {
                ui.set_min_height(h);
                ui.set_max_height(h);
            }
            add_contents(ui);
        });
}

/// Paints a sleek 2.5px vertical flat accent indicator bar along the left edge of a list row.
pub fn paint_row_accent_bar(ui: &Ui, row_rect: egui::Rect, color: Color32) {
    let bar = egui::Rect::from_min_max(
        egui::pos2(row_rect.left() + 1.0, row_rect.top() + 3.0),
        egui::pos2(row_rect.left() + 3.5, row_rect.bottom() - 3.0),
    );
    ui.painter().rect_filled(bar, CornerRadius::same(1), color);
}

/// Paints a 6-dot vertical drag grip handle inside `rect`.
pub fn paint_drag_grip(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let cx = rect.center().x;
    let cy = rect.center().y;
    for dy in [-4.0, 0.0, 4.0] {
        for dx in [-2.0, 2.0] {
            painter.circle_filled(egui::pos2(cx + dx, cy + dy), 1.1, color);
        }
    }
}

/// Computes the target item index when dragging `from` to drop slot `insert_before` in a list of `len`.
pub fn resolve_drop_index(from: usize, insert_before: usize, len: usize) -> Option<usize> {
    if len < 2 || from >= len || insert_before > len {
        return None;
    }
    let to = if insert_before > from {
        insert_before - 1
    } else {
        insert_before
    };
    (to != from && to < len).then_some(to)
}

/// Result returned by [`reorderable_list_box`] when a drag-and-drop reorder completes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReorderEvent {
    pub from: usize,
    pub to: usize,
}

/// Reusable scrollable framed list (`list_box` + `list_row`) with drag-grip reordering,
/// accent drop-slot indicator line, and floating drag ghost preview.
///
/// Modeled on `AccountsWindow` so every reorderable list shares one canonical implementation.
#[allow(clippy::too_many_arguments)]
pub fn reorderable_list_box(
    ui: &mut Ui,
    id_salt: impl Hash + std::fmt::Debug,
    height: Option<f32>,
    total_len: usize,
    indices: &[usize],
    can_reorder: bool,
    disabled_hint: Option<&str>,
    empty_text: &str,
    mut is_selected: impl FnMut(usize) -> bool,
    mut ghost_label: impl FnMut(usize) -> Option<String>,
    mut render_row: impl FnMut(&mut Ui, usize),
) -> Option<ReorderEvent> {
    let base_id = ui.make_persistent_id(id_salt);
    let drag_id = base_id.with("drag_idx");
    let scroll_id = base_id.with("scroll");
    let ghost_id = base_id.with("ghost");

    // Store raw `usize` consistently (never `Option<usize>`) so `get_temp::<usize>` matches `insert_temp::<usize>`.
    let mut dragging_idx: Option<usize> = if can_reorder {
        ui.ctx().data(|d| d.get_temp::<usize>(drag_id))
    } else {
        None
    };
    if dragging_idx.is_some_and(|i| i >= total_len) {
        dragging_idx = None;
    }

    let pointer_pos = ui.ctx().pointer_interact_pos();
    let mut drop_slot: Option<(usize, f32, f32, f32)> = None;
    let mut first_row_rect: Option<egui::Rect> = None;
    let mut last_row_rect: Option<egui::Rect> = None;

    list_box(ui, height, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if indices.is_empty() {
                    if !empty_text.is_empty() {
                        empty_state(ui, empty_text);
                    }
                    return;
                }

                for (visible_idx, &idx) in indices.iter().enumerate() {
                    let is_dragged = dragging_idx == Some(idx);
                    let row_resp = list_row(ui, visible_idx, is_selected(idx), 0, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let grip_sense = if can_reorder {
                                egui::Sense::drag()
                            } else {
                                egui::Sense::hover()
                            };
                            let (grip_rect, grip_resp) =
                                ui.allocate_exact_size(egui::vec2(14.0, 20.0), grip_sense);
                            let grip_color = if !can_reorder {
                                Color32::from_rgba_unmultiplied(160, 150, 134, 65)
                            } else if is_dragged || grip_resp.hovered() {
                                Palette::TEXT_PRIMARY
                            } else {
                                Palette::TEXT_MUTED
                            };
                            paint_drag_grip(ui.painter(), grip_rect, grip_color);

                            if can_reorder {
                                if grip_resp.drag_started() {
                                    dragging_idx = Some(idx);
                                }
                                if grip_resp.hovered() && dragging_idx.is_none() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                                }
                                grip_resp.on_hover_text("Drag to reorder");
                            } else if let Some(hint) = disabled_hint {
                                grip_resp.on_hover_text(hint);
                            }

                            render_row(ui, idx);
                        });
                    });

                    if first_row_rect.is_none() {
                        first_row_rect = Some(row_resp.rect);
                    }
                    last_row_rect = Some(row_resp.rect);

                    if is_dragged {
                        ui.painter().rect_stroke(
                            row_resp.rect,
                            CornerRadius::same(Radius::SMALL),
                            Stroke::new(Line::HAIRLINE, Palette::ACCENT_BRAND),
                            egui::StrokeKind::Inside,
                        );
                    }

                    if dragging_idx.is_some()
                        && let Some(pos) = pointer_pos
                        && pos.y >= row_resp.rect.top()
                        && pos.y <= row_resp.rect.bottom()
                    {
                        let (slot, line_y) = if pos.y < row_resp.rect.center().y {
                            (idx, row_resp.rect.top())
                        } else {
                            (idx + 1, row_resp.rect.bottom())
                        };
                        drop_slot = Some((
                            slot,
                            row_resp.rect.left() + 2.0,
                            row_resp.rect.right() - 2.0,
                            line_y,
                        ));
                    }
                }

                if dragging_idx.is_some()
                    && drop_slot.is_none()
                    && let Some(pos) = pointer_pos
                {
                    if let Some(first) = first_row_rect
                        && pos.y < first.top()
                    {
                        drop_slot = Some((0, first.left() + 2.0, first.right() - 2.0, first.top()));
                    } else if let Some(last) = last_row_rect
                        && pos.y > last.bottom()
                    {
                        drop_slot = Some((
                            total_len,
                            last.left() + 2.0,
                            last.right() - 2.0,
                            last.bottom(),
                        ));
                    }
                }

                if let Some((_, x0, x1, y)) = drop_slot {
                    ui.painter().line_segment(
                        [egui::pos2(x0, y), egui::pos2(x1, y)],
                        Stroke::new(2.0, Palette::ACCENT_BRAND),
                    );
                }
            });
    });

    let mut reordered = None;
    if let Some(from_idx) = dragging_idx {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if let (Some(pos), Some(label)) = (ui.ctx().pointer_interact_pos(), ghost_label(from_idx)) {
            egui::Area::new(ghost_id)
                .order(egui::Order::Tooltip)
                .interactable(false)
                .fixed_pos(pos + egui::vec2(12.0, -10.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(Palette::BG_SURFACE)
                        .stroke(Stroke::new(Line::HAIRLINE, Palette::ACCENT_BRAND))
                        .corner_radius(CornerRadius::same(Radius::SMALL))
                        .inner_margin(Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.label(RichText::new(label).small().strong().color(Palette::TEXT_TITLE));
                        });
                });
        }
        if !ui.ctx().input(|i| i.pointer.primary_down()) {
            if let Some((insert_before, _, _, _)) = drop_slot
                && let Some(to_idx) = resolve_drop_index(from_idx, insert_before, total_len)
            {
                reordered = Some(ReorderEvent {
                    from: from_idx,
                    to: to_idx,
                });
            }
            dragging_idx = None;
        }
    }

    match dragging_idx {
        Some(idx) if can_reorder => ui.ctx().data_mut(|d| {
            d.insert_temp::<usize>(drag_id, idx);
        }),
        _ => ui.ctx().data_mut(|d| d.remove::<usize>(drag_id)),
    }

    reordered
}

/// Full-width list row with custom background fill, optional left accent bar, and left indent.
/// Does NOT overlay a click layer on top of child widgets so inner buttons/checkboxes work cleanly.
pub fn list_row_with_bg(
    ui: &mut Ui,
    bg: Color32,
    indent_px: i8,
    add_contents: impl FnOnce(&mut Ui),
) -> Response {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(Radius::SMALL))
        .inner_margin(Margin {
            left: 8_i8.saturating_add(indent_px),
            right: 8,
            top: 4,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add_contents(ui);
        })
        .response
}

/// Reusable full-width list row with subtle zebra striping, hover tint, and crimson selected accent bar.
pub fn list_row(
    ui: &mut Ui,
    row_idx: usize,
    selected: bool,
    indent_px: i8,
    add_contents: impl FnOnce(&mut Ui),
) -> Response {
    let bg = if selected {
        Palette::ACCENT_SELECT
    } else if row_idx % 2 == 1 {
        Palette::BG_ROW_ALT
    } else {
        Color32::TRANSPARENT
    };
    let resp = list_row_with_bg(ui, bg, indent_px, add_contents);
    if selected {
        paint_row_accent_bar(ui, resp.rect, Palette::ACCENT_BRAND);
    } else if ui.rect_contains_pointer(resp.rect) {
        ui.painter().rect_filled(
            resp.rect,
            CornerRadius::same(Radius::SMALL),
            Color32::from_rgba_unmultiplied(255, 255, 255, 16),
        );
    }
    resp
}

/// Reusable full-width selectable text row (`LIST_ITEM_FONT_SIZE` = 11.5pt, zebra + hover + crimson bar).
pub fn list_text_row(
    ui: &mut Ui,
    row_idx: usize,
    selected: bool,
    indent_px: i8,
    text: impl Into<String>,
    color: Option<Color32>,
) -> Response {
    let mut rt = RichText::new(text.into()).size(LIST_ITEM_FONT_SIZE);
    if selected {
        rt = rt.color(Palette::TEXT_TITLE);
    } else if let Some(c) = color {
        rt = rt.color(c);
    }
    list_row(ui, row_idx, selected, indent_px, |ui| {
        ui.add(egui::Label::new(rt).selectable(false));
    })
    .interact(egui::Sense::click())
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Meter (HP, MP, target, memory, quest progress): the label and value on one line, a thin
/// bar under them. Text never sits on the colored fill, so it keeps full contrast whatever the
/// fill color and however full the bar is.
pub fn stat_bar(ui: &mut Ui, label: &str, value: &str, fraction: f32, fill: Color32) {
    let frac = fraction.clamp(0.0, 1.0);
    let font = egui::FontId::proportional(Type::CAPTION);
    let text_h = ui.fonts_mut(|f| f.row_height(&font));
    let bar_h = Space::SM;
    let desired = egui::vec2(
        ui.available_width().max(80.0),
        text_h + Space::XXS + bar_h,
    );
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, format!("{label}: {value}"))
    });
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    painter.text(rect.left_top(), egui::Align2::LEFT_TOP, label, font.clone(), Palette::TEXT_PRIMARY);
    if !value.is_empty() {
        painter.text(rect.right_top(), egui::Align2::RIGHT_TOP, value, font, Palette::TEXT_MUTED);
    }
    let track = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - bar_h),
        rect.right_bottom(),
    );
    let radius = CornerRadius::same(Radius::MARK);
    painter.rect_filled(track, radius, Palette::BG_INPUT);
    if frac > 0.0 {
        let fill_w = (track.width() * frac).max(bar_h).min(track.width());
        let fill_rect = egui::Rect::from_min_size(track.min, egui::vec2(fill_w, bar_h));
        painter.rect_filled(fill_rect, radius, fill);
    }
}

/// Reusable Player & Target stats telemetry block (name, level, HP, MP, and active target).
pub fn player_telemetry(ui: &mut Ui, snap: &grimlite_bot::state::PlayerSnapshot) {
    ui.horizontal(|ui| {
        let name = if snap.username.is_empty() {
            "Not logged in"
        } else {
            snap.username.as_str()
        };
        ui.label(
            RichText::new(name)
                .strong()
                .size(Type::BODY)
                .color(Palette::TEXT_TITLE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(236, 208, 72, 22))
                .stroke(Stroke::new(
                    Line::HAIRLINE,
                    Color32::from_rgba_unmultiplied(236, 208, 72, 90),
                ))
                .corner_radius(CornerRadius::same(Radius::SMALL))
                .inner_margin(Margin::symmetric(6, 1))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("Lv. {}", snap.level))
                            .strong()
                            .size(Type::CAPTION)
                            .color(Palette::WARNING),
                    );
                });
        });
    });

    ui.add_space(4.0);
    let hp_frac = if snap.max_hp > 0 {
        snap.hp as f32 / snap.max_hp as f32
    } else {
        0.0
    };
    stat_bar(
        ui,
        "HP",
        &format!("{} / {}", snap.hp, snap.max_hp),
        hp_frac,
        Palette::HP_FILL,
    );

    ui.add_space(3.0);
    let mp_frac = if snap.max_mp > 0 {
        snap.mp as f32 / snap.max_mp as f32
    } else {
        0.0
    };
    stat_bar(
        ui,
        "MP",
        &format!("{} / {}", snap.mp, snap.max_mp),
        mp_frac,
        Palette::MP_FILL,
    );

    if !snap.target_name.is_empty() {
        ui.add_space(4.0);
        let t_frac = if snap.target_max_hp > 0 {
            snap.target_hp as f32 / snap.target_max_hp as f32
        } else {
            0.0
        };
        stat_bar(
            ui,
            &snap.target_name,
            &format!("{} / {}", snap.target_hp, snap.target_max_hp),
            t_frac,
            Palette::TARGET_FILL,
        );
    }
}

/// Reusable modern flat ON/OFF toggle button with an animated status indicator dot.
pub fn toggle_button(
    ui: &mut Ui,
    active: bool,
    enabled: bool,
    label_off: &str,
    label_on: &str,
    size: Option<[f32; 2]>,
) -> Response {
    toggle_button_impl(ui, active, enabled, label_off, label_on, size, false)
}

/// Start / Stop toggle button with crisp vector Play (`▶`) and Stop (`■`) icons.
pub fn play_stop_button(
    ui: &mut Ui,
    active: bool,
    enabled: bool,
    label_off: &str,
    label_on: &str,
    size: Option<[f32; 2]>,
) -> Response {
    toggle_button_impl(ui, active, enabled, label_off, label_on, size, true)
}

fn toggle_button_impl(
    ui: &mut Ui,
    active: bool,
    enabled: bool,
    label_off: &str,
    label_on: &str,
    size: Option<[f32; 2]>,
    play_stop_icon: bool,
) -> Response {
    let label = if active { label_on } else { label_off };
    let font = egui::FontId::proportional(Type::BODY);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::WHITE);

    let dot_r = 3.2_f32;
    let dot_gap = 6.0_f32;
    let pad_x = 10.0_f32;
    let content_w = dot_r * 2.0 + dot_gap + galley.size().x;
    let desired = match size {
        Some([w, h]) => egui::vec2(w, h),
        None => egui::vec2(
            (content_w + pad_x * 2.0).ceil(),
            (galley.size().y + 8.0).max(Space::CONTROL_H),
        ),
    };

    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let t = ui.ctx().animate_bool_responsive(response.id, active);
        let painter = ui.painter();

        let mix = |a: Color32, b: Color32, f: f32| {
            let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f).round() as u8;
            Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
        };

        let off_fill = if pressed {
            Palette::BG_BUTTON_ACTIVE
        } else if hovered {
            Palette::BG_BUTTON_HOVER
        } else {
            Palette::BG_BUTTON
        };
        let on_fill = if pressed {
            Palette::SUCCESS_BG_ACTIVE
        } else if hovered {
            Palette::SUCCESS_BG_HOVER
        } else {
            Palette::SUCCESS_BG
        };

        let mut fill = mix(off_fill, on_fill, t);
        let off_border = if hovered {
            Palette::BORDER_HOVER
        } else {
            Palette::BORDER_CONTROL
        };
        let on_border = if hovered {
            Palette::SUCCESS
        } else {
            Palette::SUCCESS_DIM
        };
        let mut border_color = mix(off_border, on_border, t);

        if !enabled {
            fill = fill.gamma_multiply(0.55);
            border_color = border_color.gamma_multiply(0.45);
        }

        painter.rect(
            rect,
            CornerRadius::same(Radius::CONTROL),
            fill,
            Stroke::new(Line::HAIRLINE, border_color),
            egui::StrokeKind::Inside,
        );
        // Center [dot + gap + label] horizontally inside the button
        let total_w = content_w.min(rect.width() - 8.0);
        let start_x = rect.center().x - total_w * 0.5;
        let dot_center = egui::pos2(start_x + dot_r, rect.center().y);

        let off_dot = if hovered {
            Palette::ACCENT_BRAND
        } else if play_stop_icon {
            Palette::TEXT_PRIMARY
        } else {
            Palette::TEXT_MUTED
        };
        let mut dot_color = mix(off_dot, Palette::SUCCESS, t);
        if !enabled {
            dot_color = dot_color.gamma_multiply(0.45);
        }
        if play_stop_icon {
            if active {
                painter.rect_filled(
                    egui::Rect::from_center_size(dot_center, egui::vec2(6.8, 6.8)),
                    CornerRadius::same(1),
                    dot_color,
                );
            } else {
                let pts = vec![
                    egui::pos2(dot_center.x - 2.8, dot_center.y - 4.0),
                    egui::pos2(dot_center.x + 4.2, dot_center.y),
                    egui::pos2(dot_center.x - 2.8, dot_center.y + 4.0),
                ];
                painter.add(egui::Shape::convex_polygon(pts, dot_color, Stroke::NONE));
            }
        } else {
            painter.circle_filled(dot_center, dot_r, dot_color);
        }

        let text_color = if !enabled {
            Palette::TEXT_MUTED.gamma_multiply(0.65)
        } else if active || hovered {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_PRIMARY
        };
        let text_pos = egui::pos2(
            dot_center.x + dot_r + dot_gap,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, text_color);
    }

    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Flat checkbox: gold fill (`Palette::ACCENT_BRAND`) with a dark checkmark when on.
/// Drop-in replacement for `ui.checkbox(checked, text)`.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: impl Into<WidgetText>) -> Response {
    let widget_text: WidgetText = text.into();
    let box_size = 16.0_f32;
    let icon_gap = 8.0_f32;

    let galley = if widget_text.is_empty() {
        None
    } else {
        let wrap_w = (ui.available_width() - box_size - icon_gap).max(20.0);
        Some(widget_text.into_galley(ui, None, wrap_w, egui::TextStyle::Body))
    };

    let desired_size = if let Some(ref g) = galley {
        egui::vec2(
            box_size + icon_gap + g.size().x,
            box_size.max(g.size().y).max(18.0),
        )
    } else {
        egui::vec2(box_size.max(16.0), box_size.max(16.0))
    };

    let (rect, mut response) = ui.allocate_exact_size(desired_size, egui::Sense::click());
    if response.clicked() && ui.is_enabled() {
        *checked = !*checked;
        response.mark_changed();
    }

    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hovered = response.hovered() && enabled;
        let t = ui.ctx().animate_bool_responsive(response.id, *checked);
        let painter = ui.painter();

        let box_rect = egui::Rect::from_center_size(
            egui::pos2(rect.left() + box_size * 0.5, rect.center().y),
            egui::vec2(box_size, box_size),
        );

        let unchecked_fill = if hovered {
            Palette::BG_BUTTON_HOVER
        } else {
            Palette::BG_BUTTON
        };
        let checked_fill = if hovered {
            Palette::ACCENT_BRAND_HOVER
        } else {
            Palette::ACCENT_BRAND
        };

        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        let mut fill = Color32::from_rgb(
            mix(unchecked_fill.r(), checked_fill.r()),
            mix(unchecked_fill.g(), checked_fill.g()),
            mix(unchecked_fill.b(), checked_fill.b()),
        );
        if !enabled {
            fill = fill.gamma_multiply(0.5);
        }

        let border = if t < 0.5 {
            let stroke_color = if hovered {
                Palette::BORDER_HOVER
            } else {
                Palette::BORDER_CONTROL
            };
            Stroke::new(Line::HAIRLINE, stroke_color.gamma_multiply(1.0 - t * 2.0))
        } else {
            Stroke::NONE
        };

        painter.rect(
            box_rect,
            CornerRadius::same(Radius::SMALL),
            fill,
            border,
            egui::StrokeKind::Inside,
        );

        // Dark checkmark on the gold box when checked
        if t > 0.05 {
            let check_color = Palette::ON_ACCENT.gamma_multiply(if enabled { t } else { t * 0.5 });
            let p1 = egui::pos2(
                box_rect.left() + box_size * 0.24,
                box_rect.top() + box_size * 0.53,
            );
            let p2 = egui::pos2(
                box_rect.left() + box_size * 0.43,
                box_rect.top() + box_size * 0.72,
            );
            let p3 = egui::pos2(
                box_rect.left() + box_size * 0.77,
                box_rect.top() + box_size * 0.30,
            );
            painter.add(egui::Shape::line(
                vec![p1, p2, p3],
                Stroke::new(1.8, check_color),
            ));
        }

        if let Some(g) = galley {
            let text_pos = egui::pos2(
                box_rect.right() + icon_gap,
                rect.center().y - g.size().y * 0.5,
            );
            let text_color = if !enabled {
                Palette::TEXT_MUTED
            } else if hovered {
                Palette::TEXT_TITLE
            } else {
                Palette::TEXT_PRIMARY
            };
            painter.galley(text_pos, g, text_color);
        }
    }

    if ui.is_enabled() {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Outcome of a single frame of [`confirm_dialog`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    Pending,
    Confirmed,
    Cancelled,
}

/// Reusable centered flat confirmation window (`Cancel` / `confirm_label`) for destructive or
/// important actions across any BeastQuest tool window.
pub fn confirm_dialog(
    ctx: &Context,
    id: &str,
    title: &str,
    message: &str,
    confirm_label: &str,
    destructive: bool,
) -> ConfirmAction {
    let mut action = ConfirmAction::Pending;

    let frame = window_frame(ctx);

    egui::Window::new(title)
        .id(egui::Id::new(id))
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .auto_sized()
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .frame(frame)
        .show(ctx, |ui| {
            let esc_pressed = consume_esc_if_focused(ui);
            let content_w = 256.0;
            ui.set_width(content_w + 24.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            window_header(ui, title, destructive.then_some(Palette::DANGER), None, None);
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(content_w);
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    ui.spacing_mut().button_padding = egui::vec2(8.0, 3.0);

                    ui.label(
                        RichText::new(message)
                            .size(Type::CAPTION)
                            .color(Palette::TEXT_PRIMARY),
                    );
                    ui.add_space(6.0);

                    ui.allocate_ui_with_layout(
                        egui::vec2(content_w, 24.0),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let confirm_resp = if destructive {
                                danger_button(ui, confirm_label, true, [84.0, Space::CONTROL_H])
                            } else {
                                primary_button(ui, confirm_label, [84.0, Space::CONTROL_H])
                            };
                            if confirm_resp.clicked() {
                                action = ConfirmAction::Confirmed;
                            }

                            if ui
                                .add_sized([76.0, Space::CONTROL_H], egui::Button::new("Cancel"))
                                .clicked()
                                || esc_pressed
                            {
                                action = ConfirmAction::Cancelled;
                            }
                        },
                    );
                });
        });

    action
}

/// Paints a status dot. `busy` adds a thin ring, so "running" reads without relying on color.
pub fn status_dot(ui: &mut Ui, color: Color32, busy: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if busy {
            p.circle_stroke(rect.center(), 4.6, Stroke::new(1.2, color));
            p.circle_filled(rect.center(), 2.4, color);
        } else {
            p.circle_filled(rect.center(), 3.2, color);
        }
    }
    resp
}

/// Compact sunken capsule container for grouping related navbar / toolbar quick-actions tightly.
pub fn toolbar_group(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) -> Response {
    egui::Frame::new()
        .fill(Palette::BG_PILL)
        .stroke(Stroke::new(Line::HAIRLINE, Palette::BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(Radius::CONTROL))
        .inner_margin(Margin::symmetric(3, 1))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                add_contents(ui);
            });
        })
        .response
}

/// Follower's split button (`[● | Follower]`): the dot starts or stops following, the name
/// opens the Follower window. It is one control of the toolbar's height, whatever the parent's
/// layout direction. Returns `(toggled_running, clicked_window)`.
pub fn maid_split_pill(ui: &mut Ui, running: bool, window_open: bool, height: f32) -> (bool, bool) {
    let font = egui::FontId::proportional(Type::BODY);
    let galley = ui
        .painter()
        .layout_no_wrap("Follower".to_owned(), font, Color32::WHITE);
    let dot_w = 20.0_f32;
    let label_w = (galley.size().x + 16.0).ceil();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(dot_w + label_w, height), egui::Sense::hover());
    let dot_rect = egui::Rect::from_min_size(rect.min, egui::vec2(dot_w, height));
    let label_rect = egui::Rect::from_min_max(egui::pos2(dot_rect.right(), rect.top()), rect.max);
    let id = ui.id().with("follower_split");
    let dot = ui.interact(dot_rect, id.with("dot"), egui::Sense::click());
    let name = ui.interact(label_rect, id.with("name"), egui::Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = dot.hovered() || name.hovered();
        let fill = if running {
            Palette::SUCCESS_BG
        } else if window_open {
            Palette::ACCENT_SELECT
        } else {
            Palette::BG_BUTTON
        };
        let border = if running {
            Palette::SUCCESS_DIM
        } else if window_open {
            Palette::ACCENT_PRIMARY_BORDER
        } else if hovered {
            Palette::BORDER_HOVER
        } else {
            Palette::BORDER_CONTROL
        };
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(Radius::CONTROL), fill);
        for (part, resp) in [(dot_rect, &dot), (label_rect, &name)] {
            if resp.hovered() {
                p.rect_filled(part.shrink(2.0), CornerRadius::same(Radius::SMALL), Palette::BG_BUTTON_HOVER);
            }
        }
        p.rect_stroke(
            rect,
            CornerRadius::same(Radius::CONTROL),
            Stroke::new(Line::HAIRLINE, border),
            egui::StrokeKind::Inside,
        );
        p.vline(
            dot_rect.right(),
            rect.center().y - 6.0..=rect.center().y + 6.0,
            Stroke::new(Line::HAIRLINE, Palette::BORDER_STRONG),
        );
        let c = dot_rect.center() + egui::vec2(1.0, 0.0);
        if running {
            p.circle_stroke(c, 4.6, Stroke::new(1.2, Palette::SUCCESS));
            p.circle_filled(c, 2.4, Palette::SUCCESS);
        } else {
            let col = if dot.hovered() { Palette::ACCENT_BRAND } else { Palette::TEXT_MUTED };
            p.circle_filled(c, 2.9, col);
        }
        let col = if running || window_open || name.hovered() {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_PRIMARY
        };
        p.galley(label_rect.center() - galley.size() * 0.5, galley, col);
    }

    let toggled = dot
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if running {
            "Stop following"
        } else {
            "Start following the player set in the Follower window"
        })
        .clicked();
    let opened = name
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Follower: follow another player and fight alongside them")
        .clicked();
    (toggled, opened)
}

/// Ultra-compact animated toggle pill designed for dense game-bot toolbars (navbar quick actions).
pub fn compact_toggle_pill(
    ui: &mut Ui,
    active: bool,
    enabled: bool,
    label_off: &str,
    label_on: &str,
    play_stop_icon: bool,
    height: f32,
) -> Response {
    let label = if active { label_on } else { label_off };
    let font = egui::FontId::proportional(Type::BODY);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::WHITE);

    let icon_r = 2.9_f32;
    let icon_gap = 5.0_f32;
    let pad_x = 7.0_f32;
    let content_w = icon_r * 2.0 + icon_gap + galley.size().x;
    let desired = egui::vec2((content_w + pad_x * 2.0).ceil(), height);

    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(desired, sense);

    if ui.is_rect_visible(rect) {
        let hovered = enabled && response.hovered();
        let pressed = enabled && response.is_pointer_button_down_on();
        let t = ui.ctx().animate_bool_responsive(response.id, active);
        let painter = ui.painter();

        let mix = |a: Color32, b: Color32, f: f32| {
            let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f).round() as u8;
            Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
        };

        let off_fill = if pressed {
            Palette::BG_BUTTON_ACTIVE
        } else if hovered {
            Palette::BG_BUTTON_HOVER
        } else {
            Palette::BG_BUTTON
        };
        let on_fill = if pressed {
            Palette::SUCCESS_BG_ACTIVE
        } else if hovered {
            Palette::SUCCESS_BG_HOVER
        } else {
            Palette::SUCCESS_BG
        };

        let mut fill = mix(off_fill, on_fill, t);
        let off_border = if hovered {
            Palette::BORDER_HOVER
        } else {
            Palette::BORDER_CONTROL
        };
        let on_border = if hovered {
            Palette::SUCCESS
        } else {
            Palette::SUCCESS_DIM
        };
        let mut border = mix(off_border, on_border, t);
        if !enabled {
            fill = fill.gamma_multiply(0.55);
            border = border.gamma_multiply(0.45);
        }

        painter.rect(
            rect,
            CornerRadius::same(Radius::CONTROL),
            fill,
            Stroke::new(Line::HAIRLINE, border),
            egui::StrokeKind::Inside,
        );

        let start_x = rect.center().x - content_w * 0.5;
        let icon_c = egui::pos2(start_x + icon_r, rect.center().y);

        let off_icon = if hovered {
            Palette::ACCENT_BRAND
        } else if play_stop_icon {
            Palette::TEXT_PRIMARY
        } else {
            Palette::TEXT_MUTED
        };
        let mut icon_col = mix(off_icon, Palette::SUCCESS, t);
        if !enabled {
            icon_col = icon_col.gamma_multiply(0.45);
        }

        if play_stop_icon {
            if active {
                painter.rect_filled(
                    egui::Rect::from_center_size(icon_c, egui::vec2(6.0, 6.0)),
                    CornerRadius::same(1),
                    icon_col,
                );
            } else {
                let pts = vec![
                    egui::pos2(icon_c.x - 2.4, icon_c.y - 3.6),
                    egui::pos2(icon_c.x + 3.6, icon_c.y),
                    egui::pos2(icon_c.x - 2.4, icon_c.y + 3.6),
                ];
                painter.add(egui::Shape::convex_polygon(pts, icon_col, Stroke::NONE));
            }
        } else {
            painter.circle_filled(icon_c, icon_r, icon_col);
        }

        let text_col = if !enabled {
            Palette::TEXT_MUTED.gamma_multiply(0.65)
        } else if active || hovered {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_PRIMARY
        };
        let text_pos = egui::pos2(
            icon_c.x + icon_r + icon_gap,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, text_col);
    }

    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Compact toolbar action button with crisp border and subtle top highlight matching `toolbar_group` height.
pub fn toolbar_action_button(ui: &mut Ui, label: &str, height: f32) -> Response {
    let font = egui::FontId::proportional(Type::BODY);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Palette::TEXT_PRIMARY);
    let desired = egui::vec2((galley.size().x + 14.0).ceil().max(42.0), height);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let pressed = resp.is_pointer_button_down_on();
        let p = ui.painter();

        let bg = if pressed {
            Palette::BG_BUTTON_ACTIVE
        } else if hovered {
            Palette::BG_BUTTON_HOVER
        } else {
            Palette::BG_BUTTON
        };
        let border = if pressed {
            Palette::ACCENT_BRAND
        } else if hovered {
            Palette::BORDER_HOVER
        } else {
            Palette::BORDER_CONTROL
        };

        p.rect(
            rect,
            CornerRadius::same(Radius::CONTROL),
            bg,
            Stroke::new(Line::HAIRLINE, border),
            egui::StrokeKind::Inside,
        );

        let text_col = if hovered || pressed {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_PRIMARY
        };
        p.galley(
            egui::pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            text_col,
        );
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Compact vector refresh / sync icon button (replaces plain `"x"` quick-jump sync button).
pub fn refresh_icon_button(ui: &mut Ui, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let pressed = resp.is_pointer_button_down_on();
        let p = ui.painter();

        let bg = if pressed {
            Palette::BG_BUTTON_ACTIVE
        } else if hovered {
            Palette::BG_BUTTON_HOVER
        } else {
            Palette::BG_BUTTON
        };
        let border = if pressed {
            Palette::ACCENT_BRAND
        } else if hovered {
            Palette::BORDER_HOVER
        } else {
            Palette::BORDER_CONTROL
        };

        p.rect(
            rect,
            CornerRadius::same(Radius::CONTROL),
            bg,
            Stroke::new(Line::HAIRLINE, border),
            egui::StrokeKind::Inside,
        );

        let icon_col = if pressed {
            Palette::ACCENT_BRAND
        } else if hovered {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_PRIMARY
        };
        let c = rect.center();
        let r = (size * 0.25).clamp(3.8, 5.4);
        let stroke = Stroke::new(1.4, icon_col);
        let arm = (r * 0.62).clamp(2.4, 3.4);

        // Two counter-clockwise curved arrows (top-left & bottom-right tips)
        let segments = 10;
        let top_start = -0.15_f32;
        let top_end = -2.42_f32;
        let top_pts: Vec<egui::Pos2> = (0..=segments)
            .map(|i| {
                let a = top_start + (top_end - top_start) * (i as f32 / segments as f32);
                egui::pos2(c.x + r * a.cos(), c.y + r * a.sin())
            })
            .collect();
        p.add(egui::Shape::line(top_pts, stroke));
        let top_tip = egui::pos2(c.x + r * top_end.cos(), c.y + r * top_end.sin());
        p.add(egui::Shape::line(
            vec![
                top_tip + egui::vec2(0.0, -arm),
                top_tip,
                top_tip + egui::vec2(arm, 0.0),
            ],
            stroke,
        ));

        let bot_start = std::f32::consts::PI - 0.15_f32;
        let bot_end = std::f32::consts::PI - 2.42_f32;
        let bot_pts: Vec<egui::Pos2> = (0..=segments)
            .map(|i| {
                let a = bot_start + (bot_end - bot_start) * (i as f32 / segments as f32);
                egui::pos2(c.x + r * a.cos(), c.y + r * a.sin())
            })
            .collect();
        p.add(egui::Shape::line(bot_pts, stroke));
        let bot_tip = egui::pos2(c.x + r * bot_end.cos(), c.y + r * bot_end.sin());
        p.add(egui::Shape::line(
            vec![
                bot_tip + egui::vec2(-arm, 0.0),
                bot_tip,
                bot_tip + egui::vec2(0.0, arm),
            ],
            stroke,
        ));
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}


/// What a contrast pair must reach (WCAG 2.1 AA).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContrastNeed {
    /// Text and icons that carry text meaning: 4.5:1 (1.4.3).
    Text,
    /// Edges, focus rings and state marks a person needs to see: 3:1 (1.4.11).
    Ui,
}

impl ContrastNeed {
    pub fn ratio(self) -> f32 {
        match self {
            Self::Text => 4.5,
            Self::Ui => 3.0,
        }
    }
}

/// One foreground color drawn on a set of backgrounds, as the UI uses it.
pub struct ContrastUse {
    pub fg: (&'static str, Color32),
    pub on: &'static [(&'static str, Color32)],
    pub need: ContrastNeed,
}

macro_rules! tok {
    ($($name:ident),* $(,)?) => { &[$((stringify!($name), Palette::$name)),*] };
}

/// Every foreground and background pair the UI draws, by role. A test checks each against
/// WCAG 2.1 AA; `DESIGN.md` lists the same table. Adding a color use means adding it here.
pub const CONTRAST_USES: &[ContrastUse] = &[
    ContrastUse {
        fg: ("TEXT_PRIMARY", Palette::TEXT_PRIMARY),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_PILL, BG_BUTTON, BG_BUTTON_HOVER, BG_BUTTON_ACTIVE, BG_DROPDOWN_HOVER, ACCENT_SELECT, SUCCESS_BG, WARNING_BG, DANGER_BG),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("TEXT_TITLE", Palette::TEXT_TITLE),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_PILL, BG_BUTTON, BG_BUTTON_HOVER, BG_DROPDOWN_HOVER, ACCENT_SELECT, WARNING_BG, DANGER_BG),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("TEXT_MUTED", Palette::TEXT_MUTED),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_PILL, BG_BUTTON, BG_BUTTON_HOVER, BG_BUTTON_ACTIVE, BG_DROPDOWN_HOVER, ACCENT_SELECT, SUCCESS_BG, DANGER_BG),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("TEXT_FAINT", Palette::TEXT_FAINT),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_PILL),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("ACCENT_BRAND", Palette::ACCENT_BRAND),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_PILL, BG_BUTTON_HOVER, ACCENT_SELECT),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("ON_ACCENT", Palette::ON_ACCENT),
        on: tok!(ACCENT_PRIMARY, ACCENT_PRIMARY_HOVER, ACCENT_PRIMARY_ACTIVE, ACCENT_BRAND),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("SUCCESS", Palette::SUCCESS),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_PILL, BG_BUTTON, BG_BUTTON_HOVER, SUCCESS_BG),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("WARNING", Palette::WARNING),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_PILL, BG_BUTTON, BG_BUTTON_HOVER, WARNING_BG),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("DANGER", Palette::DANGER),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_PILL, BG_BUTTON, BG_BUTTON_HOVER, DANGER_BG, DANGER_BG_HOVER),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("DATA_COMMON", Palette::DATA_COMMON),
        on: tok!(BG_SURFACE, BG_ROW_ALT, BG_INPUT, ACCENT_SELECT),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("DATA_RARE", Palette::DATA_RARE),
        on: tok!(BG_SURFACE, BG_ROW_ALT, BG_INPUT, ACCENT_SELECT),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("DATA_EPIC", Palette::DATA_EPIC),
        on: tok!(BG_SURFACE, BG_ROW_ALT, BG_INPUT, ACCENT_SELECT),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("DATA_LEGENDARY", Palette::DATA_LEGENDARY),
        on: tok!(BG_SURFACE, BG_ROW_ALT, BG_INPUT, ACCENT_SELECT),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("DATA_QUEST", Palette::DATA_QUEST),
        on: tok!(BG_SURFACE, BG_ROW_ALT, BG_INPUT, ACCENT_SELECT),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("DATA_DROP", Palette::DATA_DROP),
        on: tok!(BG_SURFACE, BG_ROW_ALT, BG_INPUT, ACCENT_SELECT),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("DATA_ITEM", Palette::DATA_ITEM),
        on: tok!(BG_SURFACE, BG_ROW_ALT, BG_INPUT, ACCENT_SELECT),
        need: ContrastNeed::Text,
    },
    ContrastUse {
        fg: ("BORDER_CONTROL", Palette::BORDER_CONTROL),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT),
        need: ContrastNeed::Ui,
    },
    ContrastUse {
        fg: ("BORDER_FOCUS", Palette::BORDER_FOCUS),
        on: tok!(BG_BASE, BG_SURFACE, BG_ROW_ALT, BG_ELEVATED, BG_INPUT, BG_BUTTON, BG_BUTTON_HOVER, BG_BUTTON_ACTIVE),
        need: ContrastNeed::Ui,
    },
    ContrastUse {
        fg: ("ACCENT_BRAND", Palette::ACCENT_BRAND),
        on: tok!(ACCENT_SELECT),
        need: ContrastNeed::Ui,
    },
    ContrastUse {
        fg: ("METER_OK", Palette::METER_OK),
        on: tok!(BG_INPUT, BG_SURFACE),
        need: ContrastNeed::Ui,
    },
    ContrastUse {
        fg: ("METER_PROGRESS", Palette::METER_PROGRESS),
        on: tok!(BG_INPUT, BG_SURFACE),
        need: ContrastNeed::Ui,
    },
];

/// WCAG 2.1 relative luminance of an opaque sRGB color.
pub fn relative_luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG 2.1 contrast ratio between two opaque colors (1 to 21).
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_dialog_is_compact() {
        let ctx = Context::default();
        let mut rect = None;
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let _ = confirm_dialog(
                    ui.ctx(),
                    "test_confirm_dialog",
                    "Delete Account",
                    "Remove saved account \"remake\"?",
                    "Delete",
                    true,
                );
            });
            out.textures_delta.clear();
            rect = ctx.memory(|m| m.area_rect(egui::Id::new("test_confirm_dialog")));
        }
        let r = rect.expect("confirm dialog should render");
        assert!(
            r.width() <= 310.0 && r.height() <= 130.0,
            "confirm dialog should be compact, got {}x{}",
            r.width(),
            r.height()
        );
    }

    #[test]
    fn escape_closes_only_focused_top_window() {
        let ctx = Context::default();
        let mut back_open = true;
        let mut front_open = true;

        let make_input = |esc: bool| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            };
            if esc {
                input.events.push(egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            input
        };

        let run_windows = |input: egui::RawInput, back_open: &mut bool, front_open: &mut bool| {
            let mut out = ctx.run_ui(input, |ui| {
                if *back_open {
                    egui::Window::new("Back")
                        .id(egui::Id::new("esc_test_back"))
                        .default_pos([10.0, 10.0])
                        .title_bar(false)
                        .show(ui.ctx(), |ui| {
                            window_header(ui, "Back", None, None, Some(back_open));
                        });
                }
                if *front_open {
                    egui::Window::new("Front")
                        .id(egui::Id::new("esc_test_front"))
                        .default_pos([300.0, 10.0])
                        .title_bar(false)
                        .show(ui.ctx(), |ui| {
                            window_header(ui, "Front", None, None, Some(front_open));
                        });
                }
            });
            out.textures_delta.clear();
        };

        // Frame 1 & 2: open back first, then front (front becomes top of focus stack)
        for _ in 0..2 {
            run_windows(make_input(false), &mut back_open, &mut front_open);
        }
        assert!(back_open && front_open);

        // Simulate pressing and dragging inside front window (must not panic on Context lock)
        let mut press_input = make_input(false);
        press_input
            .events
            .push(egui::Event::PointerMoved(egui::pos2(320.0, 20.0)));
        press_input.events.push(egui::Event::PointerButton {
            pos: egui::pos2(320.0, 20.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        run_windows(press_input, &mut back_open, &mut front_open);

        let mut drag_input = make_input(false);
        drag_input
            .events
            .push(egui::Event::PointerMoved(egui::pos2(360.0, 40.0)));
        run_windows(drag_input, &mut back_open, &mut front_open);

        let mut release_input = make_input(false);
        release_input.events.push(egui::Event::PointerButton {
            pos: egui::pos2(360.0, 40.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        run_windows(release_input, &mut back_open, &mut front_open);

        // Press Escape once -> only front closes, back stays open
        run_windows(make_input(true), &mut back_open, &mut front_open);
        assert!(!front_open, "focused top window should close on Escape");
        assert!(back_open, "background window should remain open");

        // Next frame (back is now top of stack), press Escape -> back closes
        run_windows(make_input(false), &mut back_open, &mut front_open);
        run_windows(make_input(true), &mut back_open, &mut front_open);
        assert!(!back_open, "now-focused back window should close on Escape");
    }

    #[test]
    fn reorderable_list_box_drags_item_to_new_slot() {
        let ctx = egui::Context::default();
        let items = ["Alpha", "Beta", "Gamma"];
        let indices = [0usize, 1, 2];
        let run_frame = |events: Vec<egui::Event>| -> (Option<ReorderEvent>, Vec<egui::Pos2>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(400.0, 300.0),
            )),
                events,
                ..Default::default()
            };
            let mut evt = None;
            let mut grip_centers = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    evt = reorderable_list_box(
                        ui,
                        "test_reorder_list",
                        Some(120.0),
                        items.len(),
                        &indices,
                        true,
                        None,
                        "",
                        |_| false,
                        |i| Some(items[i].to_string()),
                        |ui, i| {
                            let r = ui.label(items[i]).rect;
                            // Grip is immediately to the left of the row content inside `list_row`.
                            grip_centers.push(egui::pos2(r.left() - 10.0, r.center().y));
                        },
                    );
                });
            });
            output.textures_delta.clear();
            (evt, grip_centers)
        };

        // Warm-up layout frame
        let (evt, grip_centers) = run_frame(vec![]);
        assert_eq!(evt, None);
        assert_eq!(grip_centers.len(), 3);
        let start = grip_centers[0];
        let target = egui::pos2(grip_centers[2].x, grip_centers[2].y + 8.0);

        // Press on row 0 grip
        assert_eq!(
            run_frame(vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ])
            .0,
            None
        );
        // Drag past row 2 bottom
        assert_eq!(run_frame(vec![egui::Event::PointerMoved(target)]).0, None);
        // Release pointer -> emits ReorderEvent { from: 0, to: 2 }
        let (dropped, _) = run_frame(vec![egui::Event::PointerButton {
            pos: target,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(dropped, Some(ReorderEvent { from: 0, to: 2 }));
    }

    #[test]
    fn compact_toolbar_primitives_render_within_compact_bounds() {
        let ctx = Context::default();
        apply(&ctx);
        let mut group_rect = None;
        let mut pill_rect = None;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 200.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::Panel::top("test_compact_nav").show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let _ = maid_split_pill(ui, true, false, Space::CONTROL_H);
                    group_rect = Some(
                        toolbar_group(ui, |ui| {
                            pill_rect = Some(
                                compact_toggle_pill(ui, true, true, "Bot", "Botting", true, 20.0)
                                    .rect,
                            );
                            let _ = compact_toggle_pill(
                                ui, false, true, "Auto Atk", "Auto Atk", false, 20.0,
                            );
                            let _ = refresh_icon_button(ui, 20.0);
                        })
                        .rect,
                    );
                    let _ = toolbar_action_button(ui, "Bank", 24.0);
                });
            });
        });
        out.textures_delta.clear();

        let gr = group_rect.expect("toolbar_group should render");
        let pr = pill_rect.expect("compact_toggle_pill should render");
        assert!(
            gr.height() <= 28.0 && gr.width() <= 210.0,
            "toolbar group should remain compact, got {}x{}",
            gr.width(),
            gr.height()
        );
        assert!(
            (pr.height() - 20.0).abs() < 0.5,
            "compact_toggle_pill should honor explicit height, got {}",
            pr.height()
        );
    }

    #[test]
    fn text_input_and_segmented_switch_match_button_height() {
        let ctx = Context::default();
        apply(&ctx);
        let mut btn_h = 0.0_f32;
        let mut input_h = 0.0_f32;
        let mut seg_h = 0.0_f32;
        let mut val = String::from("test");
        let mut flag = false;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 200.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.horizontal(|ui| {
                    btn_h = ui.button("Clear").rect.height();
                    input_h = text_input(ui, &mut val, "Hint", 120.0).rect.height();
                    seg_h = segmented_switch(ui, &mut flag, "A", "B", 100.0)
                        .rect
                        .height();
                });
            });
        });
        out.textures_delta.clear();

        assert!(
            (input_h - btn_h).abs() <= 1.0,
            "text_input height ({input_h}) should match button height ({btn_h})"
        );
        assert!(
            (seg_h - btn_h).abs() <= 0.5,
            "segmented_switch height ({seg_h}) should match button height ({btn_h})"
        );
    }

    #[test]
    fn toolbar_group_shrink_wraps_inside_rtl_parent() {
        let ctx = Context::default();
        apply(&ctx);
        let mut cell_x = 0.0_f32;
        let mut refresh_x = 0.0_f32;
        let mut group_w = 0.0_f32;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 100.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::Panel::top("test_rtl_group").show(ui, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let _ = toolbar_action_button(ui, "Bank", 24.0);
                    group_w = toolbar_group(ui, |ui| {
                        refresh_x = refresh_icon_button(ui, 20.0).rect.left();
                        cell_x = dropdown(ui, "test_cell", "r11", 76.0, |_| {})
                            .response
                            .rect
                            .left();
                    })
                    .rect
                    .width();
                });
            });
        });
        out.textures_delta.clear();

        assert!(
            refresh_x > cell_x,
            "refresh icon ({refresh_x}) must be to the right of cell dropdown ({cell_x})"
        );
        assert!(
            group_w < 160.0,
            "toolbar_group should shrink-wrap its children, got width {group_w}"
        );
    }

    #[test]
    fn top_bar_status_controls_fit_the_top_bar() {
        let ctx = Context::default();
        apply(&ctx);
        let mut bar_h = 0.0_f32;
        let mut tallest = 0.0_f32;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 300.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let resp = egui::Panel::top("test_top_bar")
                .exact_size(crate::shell::TOP_BAR_HEIGHT)
                .show(ui, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let h = Space::CONTROL_H;
                        for r in [
                            toolbar_action_button(ui, "Bank", h).rect,
                            refresh_icon_button(ui, h).rect,
                            dropdown(ui, "test_pad", "Spawn", 68.0, |_| {}).response.rect,
                            compact_toggle_pill(ui, false, true, "Auto Attack", "Auto Attack", false, h)
                                .rect,
                            compact_toggle_pill(ui, true, true, "Run Bot", "Running", true, h).rect,
                        ] {
                            tallest = tallest.max(r.height());
                        }
                        let (a, _) = maid_split_pill(ui, true, false, Space::CONTROL_H);
                        let _ = a;
                    });
                })
                .response;
            bar_h = resp.rect.height();
        });
        out.textures_delta.clear();
        assert!(
            (bar_h - crate::shell::TOP_BAR_HEIGHT).abs() < 0.5,
            "top bar should keep its height, got {bar_h}"
        );
        assert!(
            tallest <= crate::shell::TOP_BAR_HEIGHT - 8.0,
            "status controls should leave room in the top bar, tallest {tallest}"
        );
    }

    /// The top bar lays out right to left, where Follower once stretched to the whole bar.
    #[test]
    fn follower_is_as_tall_as_the_other_toolbar_buttons() {
        let ctx = Context::default();
        apply(&ctx);
        let mut heights = Vec::new();
        let mut dot = None;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(600.0, 44.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let h = Space::CONTROL_H;
                    let _ = maid_split_pill(ui, false, false, h);
                    dot = Some(ui.id().with("follower_split").with("dot"));
                    heights.push(toolbar_action_button(ui, "Bank", h).rect.height());
                },
            );
        });
        out.textures_delta.clear();
        let dot = ctx.read_response(dot.expect("drawn")).expect("the follower dot was laid out");
        heights.push(dot.rect.height());
        assert!(heights.iter().all(|h| (h - Space::CONTROL_H).abs() < 0.5), "{heights:?}");
    }

    /// Every foreground and background pair in [`CONTRAST_USES`] meets WCAG 2.1 AA. Prints the
    /// whole table (`cargo test ... -- --nocapture` shows it) so DESIGN.md can quote it.
    #[test]
    fn every_color_pair_in_use_meets_wcag_aa() {
        let mut failures = Vec::new();
        let mut checked = 0;
        for u in CONTRAST_USES {
            for (bg_name, bg) in u.on {
                let r = contrast_ratio(u.fg.1, *bg);
                checked += 1;
                println!("{:<15} on {:<22} {:>5.2}:1  needs {}", u.fg.0, bg_name, r, u.need.ratio());
                if r + 1e-3 < u.need.ratio() {
                    failures.push(format!("{} on {}: {r:.2}, needs {}", u.fg.0, bg_name, u.need.ratio()));
                }
            }
        }
        assert!(checked > 100, "the table covers the UI ({checked} pairs)");
        assert!(failures.is_empty(), "below WCAG AA:\n{}", failures.join("\n"));
    }

    /// Tab reaches a button and the focus ring has a place to go.
    #[test]
    fn tab_focuses_a_control_and_the_ring_follows_it() {
        let ctx = Context::default();
        let draw = |events: Vec<egui::Event>| {
            let input = egui::RawInput { events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                let _ = secondary_button(ui, "First", [60.0, Space::CONTROL_H]);
                let _ = primary_button(ui, "Second", [60.0, Space::CONTROL_H]);
            }).textures_delta.clear();
        };
        draw(Vec::new());
        assert!(focus_ring(&ctx).is_none(), "no ring before any key");
        let tab = |pressed| egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        draw(vec![tab(true), tab(false)]);
        draw(Vec::new());
        let ring = focus_ring(&ctx).expect("Tab focused a control");
        assert!(ring.width() >= 60.0 && ring.height() >= Space::CONTROL_H, "{ring:?}");
    }

    #[test]
    fn primary_buttons_are_counted_per_window() {
        let ctx = Context::default();
        reset_primary_counts(&ctx);
        ctx.run_ui(Default::default(), |ui| {
            let _ = primary_button(ui, "One", [60.0, Space::CONTROL_H]);
            let _ = primary_btn(ui, "Two");
            let _ = secondary_button(ui, "Gray", [60.0, Space::CONTROL_H]);
            let _ = primary_button_enabled(ui, false, "Off", [60.0, Space::CONTROL_H]);
        }).textures_delta.clear();
        let counts = primary_counts(&ctx);
        assert_eq!(counts.values().sum::<usize>(), 2, "enabled gold buttons only");
    }

    #[test]
    fn contrast_math_matches_wcag_reference_values() {
        assert!((contrast_ratio(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 1e-6);
        // #767676 on white is the well-known 4.54:1 threshold gray.
        let gray = Color32::from_rgb(0x76, 0x76, 0x76);
        assert!((contrast_ratio(gray, Color32::WHITE) - 4.54).abs() < 0.01);
    }

    /// Files whose raw color and size literals are pinned instead of banned, and why. A pinned
    /// file fails as soon as it gains one more literal than its count here.
    const PINNED: &[(&str, usize, &str)] = &[];
    /// Files the check skips, and why.
    const SKIPPED: &[(&str, &str)] = &[
        ("theme.rs", "the tokens themselves"),
        ("mobile.rs", "the Android layout, not part of the macOS client"),
        ("shell/snapshots.rs", "test-only picture harness"),
    ];

    /// What a raw literal looks like, one check per kind. Each takes a code line and says
    /// whether it holds a literal of that kind.
    fn literal_kinds(line: &str) -> Vec<&'static str> {
        fn digit_after(line: &str, pat: &str) -> bool {
            line.match_indices(pat).any(|(i, _)| {
                line[i + pat.len()..].trim_start().starts_with(|c: char| c.is_ascii_digit())
            })
        }
        let mut kinds = Vec::new();
        let color_fns = [
            "Color32::from_rgb(",
            "Color32::from_rgba_unmultiplied(",
            "Color32::from_rgba_premultiplied(",
            "Color32::from_gray(",
            "Color32::from_black_alpha(",
            "Color32::from_white_alpha(",
        ];
        let named_color = line.match_indices("Color32::").any(|(i, _)| {
            let rest = &line[i + "Color32::".len()..];
            let name: String = rest.chars().take_while(|c| c.is_ascii_uppercase() || *c == '_').collect();
            !name.is_empty() && name != "TRANSPARENT" && !rest[name.len()..].starts_with('(')
        });
        if named_color || color_fns.iter().any(|p| digit_after(line, p)) {
            kinds.push("color");
        }
        if [".size(", "FontId::proportional(", "FontId::monospace(", "FontId::new("]
            .iter()
            .any(|p| digit_after(line, p))
        {
            kinds.push("font size");
        }
        if ["CornerRadius::same(", ".corner_radius("].iter().any(|p| digit_after(line, p)) {
            kinds.push("radius");
        }
        if ["Margin::same(", "Margin::symmetric("].iter().any(|p| digit_after(line, p)) {
            kinds.push("margin");
        }
        // A gap is a token; zero (no gap) is not a design value.
        let nonzero_numbers = |s: &str| {
            s.split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .filter(|t| t.starts_with(|c: char| c.is_ascii_digit()))
                .any(|t| t.parse::<f32>().is_ok_and(|v| v != 0.0))
        };
        let spacing_call = line.match_indices("add_space(").any(|(i, _)| {
            let arg = &line[i + "add_space(".len()..];
            let arg = &arg[..arg.find(')').unwrap_or(arg.len())];
            arg.trim().starts_with(|c: char| c.is_ascii_digit()) && nonzero_numbers(arg)
        });
        let spacing_set = ["item_spacing", "interact_size", "button_padding"].iter().any(|k| {
            line.match_indices(k).any(|(i, _)| {
                let rest = line[i + k.len()..].trim_start_matches(".x").trim_start_matches(".y").trim_start();
                rest.strip_prefix('=').is_some_and(|r| {
                    let rhs = &r[..r.find(';').unwrap_or(r.len())];
                    let bare = rhs.replace("egui::vec2(", "").replace("vec2(", "");
                    let literal_args: String = bare
                        .split(',')
                        .filter(|p| p.trim().starts_with(|c: char| c.is_ascii_digit()))
                        .collect::<Vec<_>>()
                        .join(",");
                    nonzero_numbers(&literal_args)
                })
            })
        });
        if spacing_call || spacing_set {
            kinds.push("spacing");
        }
        if line.contains(".spacing([") && digit_after(line, ".spacing([") {
            kinds.push("spacing");
        }
        if digit_after(line, "Stroke::new(") {
            kinds.push("line width");
        }
        // `[width, height]` with a literal control height (12 to 40 points).
        let mut rest = line;
        while let Some(i) = rest.find('[') {
            let after = &rest[i + 1..];
            if let Some(end) = after.find(']') {
                let parts: Vec<&str> = after[..end].split(',').map(str::trim).collect();
                if parts.len() == 2
                    && !parts[0].is_empty()
                    && parts[1].contains('.')
                    && parts[1].parse::<f32>().is_ok_and(|h| (12.0..=40.0).contains(&h))
                {
                    kinds.push("control height");
                }
            }
            rest = after;
        }
        kinds
    }

    /// The code part of a source file: comments and the test module dropped. A line that ends
    /// in an open bracket carries the next line too, so `Stroke::new(` with its width on the
    /// next line is still seen.
    fn code_lines(src: &str) -> Vec<(usize, String, String)> {
        let code = src.split("#[cfg(test)]\nmod tests").next().unwrap_or(src);
        let lines: Vec<&str> = code.lines().map(|l| l.split("//").next().unwrap_or("")).collect();
        lines
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
            .map(|(i, l)| {
                let mut joined = (*l).to_owned();
                let mut carried = String::new();
                if l.trim_end().ends_with(['(', '['])
                    && let Some(next) = lines.get(i + 1) {
                        joined.push_str(next.trim());
                        carried = next.trim().to_owned();
                    }
                (i + 1, joined, carried)
            })
            .collect()
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).expect("read src").flatten() {
            let p = e.path();
            if p.is_dir() {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// No raw color, font size, radius, margin, spacing, line width or control height outside
    /// `theme.rs`: every one is a token, so one change to a token changes the whole app.
    #[test]
    fn no_raw_design_literals_outside_the_theme() {
        let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();
        let mut failures = Vec::new();
        for path in files {
            let rel = path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
            if SKIPPED.iter().any(|(f, _)| *f == rel) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let r = rel.as_str();
            let found: Vec<String> = code_lines(&text)
                .into_iter()
                .flat_map(|(n, l, carried)| {
                    // What the carried line holds on its own is counted on its own line.
                    let mut kinds = literal_kinds(&l);
                    for k in literal_kinds(&carried) {
                        if let Some(i) = kinds.iter().position(|x| *x == k) {
                            kinds.remove(i);
                        }
                    }
                    kinds.into_iter().map(move |k| format!("{r}:{n}: {k}: {}", l.trim())).collect::<Vec<_>>()
                })
                .collect();
            match PINNED.iter().find(|(f, _, _)| *f == rel) {
                Some((_, max, _)) => {
                    if found.len() > *max {
                        failures.push(format!("{rel}: {} raw literals, pinned at {max}:\n  {}", found.len(), found.join("\n  ")));
                    }
                }
                None => failures.extend(found),
            }
        }
        assert!(failures.is_empty(), "use a theme token instead:\n{}", failures.join("\n"));
    }

    #[test]
    fn literal_check_finds_each_kind_and_passes_tokens() {
        assert_eq!(literal_kinds("p.rect_filled(r, 0.0, Color32::from_rgb(1, 2, 3))"), ["color"]);
        assert_eq!(literal_kinds("x.color(Color32::WHITE)"), ["color"]);
        assert!(literal_kinds("Color32::TRANSPARENT").is_empty());
        assert!(literal_kinds("Color32::from_rgb(r, g, b)").is_empty(), "data colors pass");
        assert_eq!(literal_kinds("RichText::new(t).size(11.0)"), ["font size"]);
        assert!(literal_kinds("RichText::new(t).size(Type::CAPTION)").is_empty());
        assert_eq!(literal_kinds("CornerRadius::same(4)"), ["radius"]);
        assert_eq!(literal_kinds("Margin::symmetric(10, 8)"), ["margin"]);
        assert_eq!(literal_kinds("ui.add_space(6.0);"), ["spacing"]);
        assert_eq!(literal_kinds("ui.spacing_mut().item_spacing.y = 8.0;"), ["spacing"]);
        assert_eq!(literal_kinds("s.item_spacing = egui::vec2(6.0, 4.0);"), ["spacing"]);
        assert!(literal_kinds("s.item_spacing = Space::ITEM;").is_empty());
        assert!(literal_kinds("ui.spacing_mut().item_spacing.y = 0.0;").is_empty(), "zero is no gap");
        assert!(literal_kinds("s.item_spacing = vec2(0.0, Space::XXS);").is_empty());
        assert_eq!(literal_kinds("s.item_spacing = vec2(0.0, 2.0);"), ["spacing"]);
        assert!(literal_kinds("const FPS: [i32; 2] = [24, 30];").is_empty(), "integer data arrays pass");
        assert_eq!(literal_kinds("Stroke::new(1.5, c)"), ["line width"]);
        assert_eq!(literal_kinds("ui.add_sized([88.0, 24.0], b)"), ["control height"]);
        assert!(literal_kinds("ui.add_sized([88.0, Space::CONTROL_H], b)").is_empty());
        assert_eq!(literal_kinds("ui.add_sized([half, 22.0], b)"), ["control height"]);
        assert_eq!(literal_kinds("Grid::new(1).spacing([10.0, 5.0])"), ["spacing"]);
        assert!(literal_kinds("show_window(ctx, id, \"T\", [380.0, 470.0])").is_empty(), "window sizes pass");
    }
}
