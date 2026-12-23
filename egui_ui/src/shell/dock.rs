//! Docking: tools open in a column beside the game by default, with a pop-out button to float
//! any of them and a dock button to bring a floating one back. The column holds one tool at a
//! time: opening another closes the one before it. Popped-out tools stay open.
//!
//! How it fits egui: every tool window still goes through `show_detached_window_sized_ex`, which
//! asks [`host`] first. A docked tool registers itself in [`DockRegistry`] (kept in egui memory,
//! reused every frame, no allocation unless the set of docked tools changes). The shell draws
//! the dock column at the start of the next pass from that registry; when the set changes the
//! pass is discarded and rerun (`Context::request_discard`), so a tool never draws a frame in
//! the wrong place. The docked tool draws straight into the dock column on the background
//! layer, under any floating window.

use crate::shell::icons::{self, Icon};
use crate::shell::layout;
use crate::theme::{Palette, Space, Type};
use egui::{Context, Id, Rect, RichText, Sense, Stroke, Ui, UiBuilder};

/// Width of the grab area on the dock's left edge.
const SPLITTER_W: f32 = 6.0;

#[derive(Clone, Debug)]
pub(crate) struct DockEntry {
    pub id: Id,
    /// The window id (as saved in the layout file).
    pub key: String,
    pub default_width: f32,
    seen: bool,
}

/// What is docked right now, shared between the shell and the tool windows through egui memory.
#[derive(Clone, Debug, Default)]
pub(crate) struct DockRegistry {
    /// The tool in the dock column. A second entry exists only during the pass in which one tool
    /// replaces another.
    pub entries: Vec<DockEntry>,
    /// The tool shown in the dock column (the one opened last).
    pub active: Option<Id>,
    /// Where the active tool draws this pass (set by the shell before the tools run).
    pub content: Option<Rect>,
    /// The tool that gave up the column to another one during this pass.
    replaced: Option<Id>,
    /// The set of docked tools changed during this pass.
    changed: bool,
    /// The pass the desktop shell last ran in; docking is off in passes it did not run
    /// (Android, or tests that draw one tool alone).
    pass: Option<u64>,
}

fn registry_id() -> Id {
    Id::new("beastquest_dock_registry")
}

/// Runs `f` on the registry in egui memory (no clone).
pub(crate) fn with_registry<R>(ctx: &Context, f: impl FnOnce(&mut DockRegistry) -> R) -> R {
    ctx.data_mut(|d| f(d.get_temp_mut_or_default::<DockRegistry>(registry_id())))
}

/// Start of a pass: every entry must register again to stay.
pub(crate) fn begin_pass(ctx: &Context) {
    let pass = ctx.cumulative_pass_nr();
    with_registry(ctx, |r| {
        r.replaced = None;
        for e in &mut r.entries {
            e.seen = false;
        }
        r.content = None;
        r.changed = false;
        r.pass = Some(pass);
    });
}

/// End of a pass: drops tools that closed or floated, and reruns the pass if the dock changed.
pub(crate) fn end_pass(ctx: &Context) {
    let changed = with_registry(ctx, |r| {
        let before = r.entries.len();
        r.entries.retain(|e| e.seen);
        if r.entries.len() != before {
            r.changed = true;
        }
        if r.active
            .is_none_or(|a| !r.entries.iter().any(|e| e.id == a))
        {
            let next = r.entries.last().map(|e| e.id);
            if next != r.active {
                r.active = next;
                r.changed = true;
            }
        }
        r.changed
    });
    if changed {
        ctx.request_discard("dock changed");
    }
}

/// What the shell needs to draw the dock column this pass.
pub(crate) struct DockView {
    pub width: f32,
}

/// The dock column's width for this pass, or `None` when nothing is docked.
pub(crate) fn planned(ctx: &Context, window_width: f32) -> Option<DockView> {
    let (key, default) = with_registry(ctx, |r| {
        let active = r.active?;
        let e = r.entries.iter().find(|e| e.id == active)?;
        // (Cloning the key is cheap next to drawing the tool, and only while one is docked.)
        Some((e.key.clone(), e.default_width))
    })?;
    let width = layout::store()
        .state()
        .dock_width(&key, default, window_width);
    Some(DockView { width })
}

/// Draws the dock column (background, splitter) and records where the active tool draws.
pub(crate) fn show_column(root: &mut Ui, view: &DockView) -> Rect {
    let ctx = root.ctx().clone();
    let resp = egui::Panel::right("beastquest_dock")
        .exact_size(view.width)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(Palette::BG_BASE))
        .show(root, |ui| {
            let full = ui.max_rect();
            // Hairline between the game and the dock.
            ui.painter().line_segment(
                [full.left_top(), full.left_bottom()],
                Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_SUBTLE),
            );
            splitter(ui, full, view.width);
            full
        });
    let content = resp.inner;
    with_registry(&ctx, |r| r.content = Some(content));
    content
}

/// The grab area on the dock's left edge. The game is resized once, when the drag ends, not on
/// every frame of the drag (each game resize reallocates its picture).
fn splitter(ui: &mut Ui, full: Rect, width: f32) {
    let ctx = ui.ctx().clone();
    let grab = Rect::from_min_max(
        full.left_top() - egui::vec2(SPLITTER_W * 0.5, 0.0),
        full.left_bottom() + egui::vec2(SPLITTER_W * 0.5, 0.0),
    );
    let resp = ui.interact(grab, Id::new("beastquest_dock_splitter"), Sense::drag());
    let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    let window_w = ctx.content_rect().width();
    if resp.dragged()
        && let Some(pos) = ctx.pointer_interact_pos()
    {
        let new_w = layout::clamp_dock_width(full.right() - pos.x, window_w);
        let x = full.right() - new_w;
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            Id::new("bq_dock_guide"),
        ))
        .line_segment(
            [egui::pos2(x, full.top()), egui::pos2(x, full.bottom())],
            Stroke::new(crate::theme::Line::EMPHASIS, Palette::ACCENT_BRAND),
        );
    } else if resp.hovered() {
        ui.painter().line_segment(
            [full.left_top(), full.left_bottom()],
            Stroke::new(crate::theme::Line::EMPHASIS, Palette::BORDER_HOVER),
        );
    }
    if resp.drag_stopped()
        && let Some(pos) = ctx.pointer_interact_pos()
    {
        let new_w = layout::clamp_dock_width(full.right() - pos.x, window_w);
        if (new_w - width).abs() >= 1.0
            && let Some(key) = with_registry(&ctx, |r| {
                let a = r.active?;
                r.entries.iter().find(|e| e.id == a).map(|e| e.key.clone())
            })
        {
            layout::store().update(|s| {
                s.dock_widths.insert(key, new_w.round());
            });
        }
    }
}

/// Whether tool window `id` draws in the dock this pass (a sidebar tool, not popped out, and
/// the desktop shell is running).
pub(crate) fn wants(ctx: &Context, id: &str) -> bool {
    let pass = ctx.cumulative_pass_nr();
    super::spec_for_window(id).is_some()
        && with_registry(ctx, |r| r.pass == Some(pass))
        && layout::store().state().is_docked(id)
}

/// Whether tool `id` closed in this pass because another tool took the column, rather than by the
/// owner closing it. A tool that stops work or drops edits when closed asks this first.
pub(crate) fn was_replaced(ctx: &Context, id: &str) -> bool {
    with_registry(ctx, |r| r.replaced == Some(Id::new(id)))
}

/// Draws docked tool `id` into the dock column. A tool that was just opened takes the column, and
/// the tool that had it closes itself here. Call only when [`wants`] said yes.
pub(crate) fn host(
    ctx: &Context,
    id: &str,
    title: &str,
    default_width: f32,
    open: &mut bool,
    header_extra: impl FnOnce(&mut Ui),
    add_contents: &mut dyn FnMut(&mut Ui),
) {
    let win_id = Id::new(id);
    let content = with_registry(ctx, |r| {
        let active = r.active;
        match r.entries.iter_mut().find(|e| e.id == win_id) {
            // Another tool was opened since: this one gives up the column.
            Some(_) if active != Some(win_id) => {
                *open = false;
                r.replaced = Some(win_id);
                return None;
            }
            Some(e) => e.seen = true,
            None => {
                r.entries.push(DockEntry {
                    id: win_id,
                    key: id.to_owned(),
                    default_width,
                    seen: true,
                });
                // A tool that was just opened takes the column.
                r.active = Some(win_id);
                r.changed = true;
            }
        }
        r.content
    });
    let Some(rect) = content else {
        return;
    };

    let mut ui = Ui::new(
        ctx.clone(),
        win_id.with("docked"),
        UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(rect)
            .sense(Sense::hover()),
    );
    ui.set_clip_rect(rect);
    let prev_spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;
    header(&mut ui, id, title, open, header_extra);
    let body = ui.available_rect_before_wrap();
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(body.shrink2(egui::vec2(
                f32::from(Space::WINDOW_PAD.left),
                f32::from(Space::WINDOW_PAD.top),
            )))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing = prev_spacing;
    child.set_clip_rect(body);

    // Scroll where needed: a tool taller than the column scrolls from the next frame on. Tools
    // that size themselves to the space they get (logs, lists) never overflow, so they are never
    // wrapped (inside a scroll area they would have no height limit).
    let scroll_id = win_id.with("dock_scroll");
    let wrapped = ctx.data(|d| d.get_temp::<bool>(scroll_id)).unwrap_or(false);
    if wrapped {
        let out = egui::ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .show(&mut child, |ui| add_contents(ui));
        if out.content_size.y + OVERFLOW_SLACK < out.inner_rect.height() {
            ctx.data_mut(|d| d.insert_temp(scroll_id, false));
        }
    } else {
        // Read before drawing: egui grows `max_rect` to fit whatever the tool draws.
        let room = child.max_rect().height();
        add_contents(&mut child);
        if child.min_rect().height() > room + OVERFLOW_SLACK {
            ctx.data_mut(|d| d.insert_temp(scroll_id, true));
            ctx.request_repaint();
        }
    }
}

/// How far a docked tool may run past the column before it scrolls (and how much room it needs
/// before it stops scrolling), so it does not flip back and forth.
const OVERFLOW_SLACK: f32 = 8.0;

/// The docked tool's header: title, then help, pop-out and close.
fn header(ui: &mut Ui, id: &str, title: &str, open: &mut bool, extra: impl FnOnce(&mut Ui)) {
    let rect = ui.available_rect_before_wrap();
    let bar = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 40.0));
    ui.painter().line_segment(
        [bar.left_bottom(), bar.right_bottom()],
        Stroke::new(crate::theme::Line::HAIRLINE, Palette::BORDER_SUBTLE),
    );
    let mut bar_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(bar.shrink2(egui::vec2(Space::MD, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    bar_ui.spacing_mut().item_spacing.x = crate::theme::Space::XXS;
    if icons::icon_button(&mut bar_ui, Icon::Close, "Close").clicked() {
        *open = false;
    }
    if icons::icon_button(&mut bar_ui, Icon::PopOut, "Pop out into its own window").clicked() {
        set_floating(id, true);
    }
    super::help::button(&mut bar_ui, id);
    extra(&mut bar_ui);
    bar_ui.add_space(Space::SM);
    bar_ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add_space(Space::XS);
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
    });
    ui.advance_cursor_after_rect(bar);
}

/// Pops a tool out to float (`true`) or docks it again (`false`); saved in the layout file.
pub fn set_floating(id: &str, floating: bool) {
    layout::store().update(|s| {
        if floating {
            s.floating.insert(id.to_owned());
        } else {
            s.floating.remove(id);
        }
    });
}

/// Header buttons for a floating tool window: dock it again, and its guide.
pub(crate) fn floating_buttons(ui: &mut Ui, id: &str) {
    if super::spec_for_window(id).is_some()
        && icons::icon_button(ui, Icon::DockIn, "Dock beside the game").clicked()
    {
        set_floating(id, false);
    }
    super::help::button(ui, id);
}
