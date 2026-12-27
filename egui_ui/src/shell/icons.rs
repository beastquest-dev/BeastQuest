//! Thin line icons, one stroke weight, drawn with the painter (no image assets, no allocation).
//!
//! Every icon is drawn in a 16 x 16 point box with [`STROKE`] width lines, so the sidebar,
//! window headers and the top bar share one icon language (design brief: "thin line icons,
//! one weight").

use crate::theme::{Palette, Radius};
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

/// Line width of every icon, in points.
pub const STROKE: f32 = crate::theme::Line::ICON;
/// Size of the icon drawing box, in points.
pub const SIZE: f32 = 16.0;
/// Hit area of an icon-only button (window header, top bar).
pub const BUTTON: f32 = 26.0;

/// Every icon BeastQuest draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Bot,
    Paw,
    Scripts,
    Follower,
    Combat,
    Travel,
    Loader,
    Hotkeys,
    Logs,
    Cosmetics,
    GearPicker,
    Sense,
    PacketLog,
    PacketSend,
    PacketEdit,
    Plugins,
    GameOptions,
    Performance,
    Proxy,
    AiControl,
    Account,
    About,
    Help,
    Close,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    ChevronLeft,
    PopOut,
    DockIn,
    Sidebar,
    Refresh,
    Plus,
    Check,
    Filter,
    Book,
}

/// Draws `icon` centered in `rect` with `color`.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    // Map a point on the 16 x 16 grid (0..16) to the screen.
    let p = |x: f32, y: f32| pos2(c.x + x - 8.0, c.y + y - 8.0);
    let s = Stroke::new(STROKE, color);
    let line = |a: Pos2, b: Pos2| {
        painter.line_segment([a, b], s);
    };
    let poly = |pts: &[(f32, f32)]| {
        for w in pts.windows(2) {
            painter.line_segment([p(w[0].0, w[0].1), p(w[1].0, w[1].1)], s);
        }
    };
    let rrect = |x0: f32, y0: f32, x1: f32, y1: f32, r: u8| {
        painter.rect_stroke(
            Rect::from_min_max(p(x0, y0), p(x1, y1)),
            CornerRadius::same(r),
            s,
            egui::StrokeKind::Middle,
        );
    };
    let circle = |x: f32, y: f32, r: f32| {
        painter.circle_stroke(p(x, y), r, s);
    };
    let dot = |x: f32, y: f32| {
        painter.circle_filled(p(x, y), 1.1, color);
    };
    // Arc on the grid, angles in radians (0 = right, clockwise on screen), drawn as segments.
    let arc = |x: f32, y: f32, r: f32, from: f32, to: f32| {
        const STEPS: usize = 12;
        let mut prev = p(x + r * from.cos(), y + r * from.sin());
        for i in 1..=STEPS {
            let a = from + (to - from) * (i as f32 / STEPS as f32);
            let next = p(x + r * a.cos(), y + r * a.sin());
            painter.line_segment([prev, next], s);
            prev = next;
        }
    };
    use std::f32::consts::PI;

    match icon {
        Icon::Bot => {
            rrect(3.0, 5.5, 13.0, 13.0, 3);
            line(p(8.0, 5.5), p(8.0, 2.8));
            dot(8.0, 2.3);
            dot(6.0, 9.2);
            dot(10.0, 9.2);
            line(p(1.5, 8.5), p(1.5, 10.5));
            line(p(14.5, 8.5), p(14.5, 10.5));
        }
        Icon::Paw => {
            circle(8.0, 10.6, 3.2);
            circle(2.9, 7.4, 1.3);
            circle(6.0, 3.6, 1.4);
            circle(10.0, 3.6, 1.4);
            circle(13.1, 7.4, 1.3);
        }
        Icon::Scripts => {
            poly(&[
                (4.0, 2.0),
                (10.0, 2.0),
                (13.0, 5.0),
                (13.0, 14.0),
                (4.0, 14.0),
                (4.0, 2.0),
            ]);
            poly(&[(10.0, 2.0), (10.0, 5.0), (13.0, 5.0)]);
            line(p(6.5, 8.0), p(10.5, 8.0));
            line(p(6.5, 10.5), p(10.5, 10.5));
        }
        Icon::Follower => {
            circle(5.5, 5.0, 2.2);
            arc(5.5, 13.5, 4.2, PI, 2.0 * PI);
            circle(11.5, 5.5, 1.8);
            arc(11.5, 13.5, 3.4, 1.15 * PI, 2.0 * PI);
        }
        Icon::Combat => {
            line(p(4.0, 12.0), p(13.5, 2.5));
            line(p(4.0, 9.0), p(7.0, 12.0));
            line(p(2.5, 13.5), p(4.0, 12.0));
        }
        Icon::Sense => {
            poly(&[(1.5, 9.0), (4.5, 9.0), (6.5, 3.5), (9.5, 13.0), (11.5, 9.0), (14.5, 9.0)]);
        }
        Icon::Travel => {
            arc(8.0, 6.5, 4.5, PI * 0.8, PI * 2.2);
            poly(&[(4.4, 9.2), (8.0, 14.5), (11.6, 9.2)]);
            circle(8.0, 6.5, 1.6);
        }
        Icon::Loader => {
            poly(&[
                (3.0, 5.5),
                (13.0, 5.5),
                (12.0, 14.0),
                (4.0, 14.0),
                (3.0, 5.5),
            ]);
            arc(8.0, 5.5, 2.6, PI, 2.0 * PI);
        }
        Icon::Hotkeys => {
            rrect(1.5, 4.0, 14.5, 12.5, 2);
            dot(4.5, 7.0);
            dot(8.0, 7.0);
            dot(11.5, 7.0);
            line(p(5.0, 10.0), p(11.0, 10.0));
        }
        Icon::Logs => {
            for y in [4.0, 8.0, 12.0] {
                dot(3.0, y);
                line(p(6.0, y), p(14.0, y));
            }
        }
        Icon::GearPicker => {
            poly(&[
                (8., 1.),
                (14., 3.),
                (13., 10.),
                (8., 15.),
                (3., 10.),
                (2., 3.),
                (8., 1.),
            ]);
            poly(&[(5., 7.), (7., 9.), (11., 5.)]);
        }
        Icon::Cosmetics => {
            poly(&[
                (8.0, 1.5),
                (9.5, 6.5),
                (14.5, 8.0),
                (9.5, 9.5),
                (8.0, 14.5),
                (6.5, 9.5),
                (1.5, 8.0),
                (6.5, 6.5),
                (8.0, 1.5),
            ]);
        }
        Icon::PacketLog => {
            line(p(5.0, 2.5), p(5.0, 13.5));
            poly(&[(2.5, 5.0), (5.0, 2.5), (7.5, 5.0)]);
            line(p(11.0, 2.5), p(11.0, 13.5));
            poly(&[(8.5, 11.0), (11.0, 13.5), (13.5, 11.0)]);
        }
        Icon::PacketSend => {
            poly(&[(2.0, 7.5), (14.0, 2.0), (9.5, 14.0), (7.5, 9.0), (2.0, 7.5)]);
            line(p(7.5, 9.0), p(14.0, 2.0));
        }
        Icon::PacketEdit => {
            poly(&[
                (3.0, 13.0),
                (3.5, 10.0),
                (11.0, 2.5),
                (13.5, 5.0),
                (6.0, 12.5),
                (3.0, 13.0),
            ]);
            line(p(9.5, 4.0), p(12.0, 6.5));
        }
        Icon::Plugins => {
            line(p(6.0, 1.5), p(6.0, 5.0));
            line(p(10.0, 1.5), p(10.0, 5.0));
            poly(&[
                (3.5, 5.0),
                (12.5, 5.0),
                (12.5, 8.0),
                (10.0, 11.0),
                (6.0, 11.0),
                (3.5, 8.0),
                (3.5, 5.0),
            ]);
            line(p(8.0, 11.0), p(8.0, 14.5));
        }
        Icon::GameOptions => {
            // Three sliders: the track stops short of each knob, so no fill is needed.
            for (y, x) in [(4.0, 10.5), (8.0, 5.5), (12.0, 9.0)] {
                line(p(2.0, y), p(x - 1.8, y));
                line(p(x + 1.8, y), p(14.0, y));
                circle(x, y, 1.8);
            }
        }
        Icon::Performance => {
            arc(8.0, 10.5, 6.0, PI, 2.0 * PI);
            line(p(8.0, 10.5), p(11.0, 6.0));
            dot(8.0, 10.5);
            line(p(2.0, 13.0), p(14.0, 13.0));
        }
        Icon::Proxy => {
            poly(&[
                (8.0, 1.5),
                (13.5, 3.5),
                (13.0, 9.0),
                (8.0, 14.5),
                (3.0, 9.0),
                (2.5, 3.5),
                (8.0, 1.5),
            ]);
        }
        Icon::AiControl => {
            rrect(1.5, 2.5, 14.5, 13.5, 2);
            poly(&[(4.5, 6.0), (7.0, 8.0), (4.5, 10.0)]);
            line(p(8.5, 10.5), p(11.5, 10.5));
        }
        Icon::Account => {
            circle(8.0, 5.0, 2.8);
            arc(8.0, 14.5, 5.5, PI, 2.0 * PI);
        }
        Icon::About => {
            circle(8.0, 8.0, 6.5);
            line(p(8.0, 7.0), p(8.0, 11.5));
            dot(8.0, 4.8);
        }
        Icon::Help => {
            circle(8.0, 8.0, 6.5);
            arc(8.0, 6.3, 2.2, PI, 2.35 * PI);
            line(p(9.3, 8.2), p(8.0, 9.4));
            dot(8.0, 11.6);
        }
        Icon::Book => {
            for (edge, fold) in [(1.5, 5.0), (14.5, 11.0)] {
                poly(&[(8.0, 4.0), (fold, 2.5), (edge, 2.5)]);
                line(p(edge, 2.5), p(edge, 12.0));
                poly(&[(edge, 12.0), (fold, 12.0), (8.0, 13.5)]);
            }
            line(p(8.0, 4.0), p(8.0, 13.5));
        }
        Icon::Close => {
            line(p(4.0, 4.0), p(12.0, 12.0));
            line(p(4.0, 12.0), p(12.0, 4.0));
        }
        Icon::ChevronDown => poly(&[(4.0, 6.0), (8.0, 10.0), (12.0, 6.0)]),
        Icon::ChevronUp => poly(&[(4.0, 10.0), (8.0, 6.0), (12.0, 10.0)]),
        Icon::ChevronRight => poly(&[(6.0, 4.0), (10.0, 8.0), (6.0, 12.0)]),
        Icon::ChevronLeft => poly(&[(10.0, 4.0), (6.0, 8.0), (10.0, 12.0)]),
        Icon::PopOut => {
            poly(&[
                (9.0, 2.5),
                (2.5, 2.5),
                (2.5, 13.5),
                (13.5, 13.5),
                (13.5, 7.0),
            ]);
            line(p(7.5, 8.5), p(14.0, 2.0));
            poly(&[(10.0, 2.0), (14.0, 2.0), (14.0, 6.0)]);
        }
        Icon::DockIn => {
            rrect(1.5, 2.5, 14.5, 13.5, 2);
            line(p(10.0, 2.5), p(10.0, 13.5));
            line(p(3.5, 8.0), p(8.0, 8.0));
            poly(&[(6.0, 6.0), (8.0, 8.0), (6.0, 10.0)]);
        }
        Icon::Sidebar => {
            rrect(1.5, 2.5, 14.5, 13.5, 2);
            line(p(6.0, 2.5), p(6.0, 13.5));
        }
        Icon::Refresh => {
            arc(8.0, 8.0, 5.0, -0.35 * PI, 1.25 * PI);
            poly(&[(9.5, 1.5), (12.1, 3.4), (10.6, 6.2)]);
        }
        Icon::Plus => {
            line(p(8.0, 3.0), p(8.0, 13.0));
            line(p(3.0, 8.0), p(13.0, 8.0));
        }
        Icon::Check => poly(&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)]),
        Icon::Filter => {
            // A funnel: wide top, narrowing to a short spout.
            poly(&[(2.5, 3.5), (13.5, 3.5), (9.0, 8.5), (9.0, 12.5), (7.0, 13.5), (7.0, 8.5), (2.5, 3.5)]);
        }
    }
}

/// An icon-only button: a 26 pt square, quiet until hovered, gold while pressed or `selected`.
pub fn icon_button(ui: &mut Ui, icon: Icon, hint: &str) -> Response {
    icon_toggle(ui, icon, false, hint)
}

/// Same as [`icon_button`], shown as on (gold icon on a raised fill) when `selected`.
pub fn icon_toggle(ui: &mut Ui, icon: Icon, selected: bool, hint: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(BUTTON, BUTTON), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let pressed = resp.is_pointer_button_down_on();
        let fill = if pressed {
            Palette::BG_BUTTON_ACTIVE
        } else if hovered || selected {
            Palette::BG_BUTTON_HOVER
        } else {
            Color32::TRANSPARENT
        };
        if fill != Color32::TRANSPARENT {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(Radius::SMALL), fill);
        }
        let color = if pressed || selected {
            Palette::ACCENT_BRAND
        } else if hovered {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_MUTED
        };
        paint(ui.painter(), rect, icon, color);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
}

/// What a screen reader says for an icon-only row button.
fn spoken(icon: Icon) -> &'static str {
    match icon {
        Icon::Close => "Remove",
        Icon::ChevronUp => "Move up",
        Icon::ChevronDown => "Move down",
        Icon::Refresh => "Refresh",
        Icon::Plus => "Add",
        Icon::Filter => "Filter",
        _ => "Button",
    }
}

/// A small framed icon button for list rows (remove, move up, move down, refresh): shaped
/// like a secondary button, with a line icon where older windows printed "x", "^" or "v".
/// `danger` draws it red (remove). Keyboard focus gets the shared ring (`theme::paint_focus_ring`).
pub fn row_icon_button(
    ui: &mut Ui,
    icon: Icon,
    size: egui::Vec2,
    enabled: bool,
    danger: bool,
) -> Response {
    // A disabled scope keeps the response honest: no clicks, and the disabled hover text shows.
    let (rect, resp) = ui
        .scope(|ui| {
            if !enabled {
                ui.disable();
            }
            ui.allocate_exact_size(size, Sense::click())
        })
        .inner;
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, spoken(icon)));
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let pressed = enabled && resp.is_pointer_button_down_on();
        let (fill, edge) = match (danger && enabled, pressed, hovered) {
            (true, true, _) => (Palette::DANGER_BG_ACTIVE, Palette::DANGER),
            (true, false, true) => (Palette::DANGER_BG_HOVER, Palette::DANGER),
            (true, false, false) => (Palette::DANGER_BG, Palette::DANGER_BORDER),
            (false, true, _) => (Palette::BG_BUTTON_ACTIVE, Palette::ACCENT_BRAND),
            (false, false, true) => (Palette::BG_BUTTON_HOVER, Palette::BORDER_HOVER),
            (false, false, false) => (Palette::BG_BUTTON, Palette::BORDER_CONTROL),
        };
        let edge = Stroke::new(crate::theme::Line::HAIRLINE, edge);
        ui.painter().rect(rect, CornerRadius::same(Radius::SMALL), fill, edge, egui::StrokeKind::Inside);
        let color = if !enabled {
            Palette::TEXT_DISABLED
        } else if danger {
            Palette::DANGER
        } else if hovered {
            Palette::TEXT_TITLE
        } else {
            Palette::TEXT_PRIMARY
        };
        paint(ui.painter(), rect, icon, color);
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Icon; 36] = [
        Icon::Sense,
        Icon::GearPicker,
        Icon::Book,
        Icon::Filter,
        Icon::Check,
        Icon::ChevronUp,
        Icon::Bot,
        Icon::Paw,
        Icon::Scripts,
        Icon::Follower,
        Icon::Combat,
        Icon::Travel,
        Icon::Loader,
        Icon::Hotkeys,
        Icon::Logs,
        Icon::Cosmetics,
        Icon::PacketLog,
        Icon::PacketSend,
        Icon::PacketEdit,
        Icon::Plugins,
        Icon::GameOptions,
        Icon::Performance,
        Icon::Proxy,
        Icon::AiControl,
        Icon::Account,
        Icon::About,
        Icon::Help,
        Icon::Close,
        Icon::ChevronDown,
        Icon::ChevronRight,
        Icon::ChevronLeft,
        Icon::PopOut,
        Icon::DockIn,
        Icon::Sidebar,
        Icon::Refresh,
        Icon::Plus,
    ];

    /// Every icon draws, stays inside its 16 pt box (plus half a stroke) and uses one stroke width.
    #[test]
    fn every_icon_stays_in_its_box_with_one_stroke_weight() {
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = Rect::from_center_size(pos2(100.0, 100.0), vec2(SIZE, SIZE));
            let bounds = rect.expand(STROKE);
            for icon in ALL {
                let layer =
                    egui::LayerId::new(egui::Order::Middle, egui::Id::new(("icon", icon as u8)));
                let painter = ui.ctx().layer_painter(layer);
                paint(&painter, rect, icon, Color32::WHITE);
                let shapes: Vec<egui::Shape> = ui.ctx().graphics(|g| {
                    g.get(layer)
                        .map(|l| l.all_entries().map(|c| c.shape.clone()).collect())
                        .unwrap_or_default()
                });
                assert!(!shapes.is_empty(), "{icon:?} drew nothing");
                for shape in &shapes {
                    let r = shape.visual_bounding_rect();
                    assert!(bounds.contains_rect(r), "{icon:?} leaves its box: {r:?}");
                    if let egui::Shape::LineSegment { stroke, .. } = shape {
                        assert!(
                            (stroke.width - STROKE).abs() < f32::EPSILON,
                            "{icon:?} stroke"
                        );
                    }
                }
            }
        }).textures_delta.clear();
    }
}
