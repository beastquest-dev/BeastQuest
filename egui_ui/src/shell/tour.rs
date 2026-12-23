//! The guided tour. Its first screen asks two things: how to learn (a quick look around, or
//! the hands-on course in `course`) and who it is for (new to botting, or coming from another
//! bot client). Each of the four answers gets its own wording. The look-around then walks each
//! part of the window with one short paragraph, with Next and Back, in about two minutes.
//!
//! It runs by itself on the first start of this build (after the setup screen on a new
//! install), again when [`layout::TOUR_VERSION`] goes up, and on the next start when "Show the
//! tour next time BeastQuest starts" is ticked; never while a bot or script runs (see
//! `onboarding`, which asks first). Finishing or skipping records the version in the layout
//! file. While no tour is running nothing here does any work beyond one flag read per pass.

use crate::shell::course;
use crate::shell::layout::{self, Audience, TourStyle};

use crate::theme::{self, Palette, Radius, Space, Type};
use egui::{Context, CornerRadius, Id, Rect, RichText, Stroke};

/// Places on screen a tour step can point at. The sidebar and top bar record their rects while
/// a tour runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// No highlight: the card sits in the middle of the window.
    Center,
    Tabs,
    Status,
    Play,
    Tools,
    Advanced,
    Settings,
    Help,
}

const TARGETS: usize = 8;

impl Target {
    fn index(self) -> usize {
        self as usize
    }
}

/// One look-around step, worded for each audience.
pub struct Step {
    pub target: Target,
    pub title: &'static str,
    /// For someone new to botting: plain words, nothing assumed.
    pub body_new: &'static str,
    /// For someone coming from another bot client: where things are and what differs.
    pub body_switching: &'static str,
}

impl Step {
    pub fn body(&self, audience: Audience) -> &'static str {
        match audience {
            Audience::New => self.body_new,
            Audience::Switching => self.body_switching,
        }
    }
}

/// The look-around, in order (about two minutes at a normal reading pace).
pub const STEPS: &[Step] = &[
    Step {
        target: Target::Tabs,
        title: "Account tabs",
        body_new: "Each tab is one game account. Press + to open another. The dot shows its state: gray is logged out, green is logged in, and a ring means a bot is running.",
        body_switching: "One tab per account, each with its own game and bot, so several accounts run in one window. The dot is the state: gray logged out, green logged in, a ring while a bot runs.",
    },
    Step {
        target: Target::Status,
        title: "Quick controls",
        body_new: "Once you log in, this bar starts and stops your bot, Auto Attack and the Follower. It also jumps between cells and pads and opens your bank.",
        body_switching: "The always-there controls: Run Bot, Auto Attack, Follower, cell and pad jump, bank. They act on the tab you are looking at.",
    },
    Step {
        target: Target::Play,
        title: "Play",
        body_new: "Farm is where you pick what you want, such as levels or gold, and run a ready-made script or make your own. The Follower button in the top bar follows a friend and fights beside them. Smart Combat sets which skills each class uses. Beast Sense shows how a run is going.",
        body_switching: "Farm holds the script library, which shows each script's risk, and the step editor, which loads .gbot files. Follower, in the top bar, is the old Maid. Smart Combat holds per-class skill rules. Beast Sense shows how a run is going.",
    },
    Step {
        target: Target::Tools,
        title: "Tools",
        body_new: "Fast Travel jumps to any map. The Shop & Quest Loader opens shops and quests by number. Cosmetics lives here too.",
        body_switching: "Fast Travel, the Shop & Quest Loader, Cosmetics and more, each a tool of its own instead of a menu item.",
    },
    Step {
        target: Target::Advanced,
        title: "Advanced tools",
        body_new: "Logs, game messages (packets) and plugins are hidden. Settings has a switch that shows them. Sending or changing game messages is the riskiest thing in the app, so leave it off at first.",
        body_switching: "Logs, the packet logger, spammer and tamperer and Lua plugins are hidden until you turn on Show advanced tools in Settings.",
    },
    Step {
        target: Target::Settings,
        title: "Settings",
        body_new: "Hotkeys, Performance (memory, FPS and the Lag Killer), Proxy and AI Control. You can leave all of them as they are.",
        body_switching: "Hotkeys, Performance (memory limit, FPS, Lag Killer), a per-app SOCKS5 Proxy, and AI Control for local agents.",
    },
    Step {
        target: Target::Center,
        title: "Tools open beside the game",
        body_new: "A tool opens in a column next to the game, so the game never hides behind it. The pop-out button in its header turns it into a window you can move, and the dock button puts it back.",
        body_switching: "Tools dock beside the game by default. Pop one out to float it, dock it back from its header, and drag the column edge to resize. The layout is remembered.",
    },
    Step {
        target: Target::Center,
        title: "Staying safe",
        body_new: "Every script shows a risk label before it runs: Low, Medium, High or Blocked. BeastQuest never asks for or keeps your password, and AI Control stays off until you turn it on.",
        body_switching: "Scripts get a step-by-step risk check (buying, selling, raw packets, blocked shops). Logins happen only in the game's own form. AI Control is off by default and never logs in.",
    },
    Step {
        target: Target::Help,
        title: "Help is in Settings",
        body_new: "Press ? in any tool's header for a short guide, and hover over a control to see what it does. Settings here also runs this tour, the hands-on course and the setup screen again.",
        body_switching: "? in each tool header opens its guide; tooltips cover every control. Settings also reruns the tour, the hands-on course and the setup screen.",
    },
    Step {
        target: Target::Center,
        title: "Ready",
        body_new: "That is the whole window. When you want to try things for real, the hands-on course walks you through your first bot one small step at a time.",
        body_switching: "That is the map. The hands-on course is there if you want the details, chapter by chapter; skip any chapter you already know.",
    },
];

/// The first screen's own words.
pub const START_TITLE: &str = "Welcome to BeastQuest";
pub const START_BODY: &str =
    "Two quick questions so the tour fits you. Nothing runs and nothing changes while you answer.";
/// Shown under the welcome to someone who used the old top-bar menus.
pub const UPGRADE_NOTE: &str = "The menus moved: everything that was in the top bar now lives in the sidebar on the left, and tools open beside the game.";
pub const ASK_STYLE: &str = "How do you want to learn?";
pub const ASK_AUDIENCE: &str = "Have you used a bot before?";

/// (title, one line) for each answer.
pub const STYLE_LOOK: (&str, &str) = (
    "Look around",
    "About 2 minutes. A short note on each part of the window.",
);
pub const STYLE_COURSE: (&str, &str) = (
    "Hands-on course",
    "Do each step in the real app. Checklists tick themselves.",
);
pub const AUDIENCE_NEW: (&str, &str) = ("New to botting", "Plain words, nothing assumed.");
pub const AUDIENCE_SWITCHING: (&str, &str) = (
    "From another bot client",
    "Where things are here and what works differently.",
);

/// What happens next, for each of the four answers.
pub fn plan(style: TourStyle, audience: Audience) -> &'static str {
    match (style, audience) {
        (TourStyle::Look, Audience::New) => {
            "You will see each part of the window with a short note in plain words. Nothing runs. Use Next and Back, or the arrow keys."
        }
        (TourStyle::Look, Audience::Switching) => {
            "A quick map of where things live and what works differently here: a tab per account, tools beside the game, a risk check on every script."
        }
        (TourStyle::Course, Audience::New) => {
            "You do each step yourself in the real app, starting with staying safe and logging in. A small window beside the game lists the steps and ticks each one when BeastQuest sees it done. Nothing runs unless you start it."
        }
        (TourStyle::Course, Audience::Switching) => {
            "The same chapters with fewer words: proxy, login, the script library and its risk check, a first bot, drops, combat, getting unstuck and AI Control. Skip what you know."
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct TourState {
    /// The first screen is showing (the two questions).
    choosing: bool,
    /// The look-around step showing.
    step: Option<usize>,
    style: TourStyle,
    audience: Audience,
    rects: [Option<Rect>; TARGETS],
    /// Started by itself at launch (ending it then clears "show the tour next time").
    auto: bool,
}

fn state_id() -> Id {
    Id::new("beastquest_tour")
}

/// Starts (or restarts) the tour at its first screen, with the last answers picked.
/// `auto`: started by itself at launch. Use `onboarding::request` from buttons, so a running
/// bot is asked about first.
pub fn start(ctx: &Context, auto: bool) {
    let (style, audience) = {
        let store = layout::store();
        (store.state().tour_style, store.state().tour_audience)
    };
    ctx.data_mut(|d| {
        d.insert_temp(
            state_id(),
            TourState {
                choosing: true,
                step: None,
                style,
                audience,
                rects: [None; TARGETS],
                auto,
            },
        );
    });
}

/// Starts the look-around at its first step, skipping the first screen (`help.show look`).
pub fn start_look(ctx: &Context) {
    start(ctx, false);
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<TourState>(state_id());
        s.choosing = false;
        s.step = Some(0);
    });
}

/// Opens the look-around at step `i` for `audience` (pictures and tests).
#[cfg(test)]
pub(crate) fn start_at(ctx: &Context, i: usize, audience: Audience) {
    start(ctx, false);
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<TourState>(state_id());
        s.choosing = false;
        s.step = Some(i);
        s.audience = audience;
    });
}

/// Opens the first screen with these answers picked (pictures and tests).
#[cfg(test)]
pub(crate) fn start_choosing(ctx: &Context, style: TourStyle, audience: Audience) {
    start(ctx, false);
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<TourState>(state_id());
        s.style = style;
        s.audience = audience;
    });
}

/// Ends a running tour without recording anything (the setup screen took its place).
pub fn stop(ctx: &Context) {
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<TourState>(state_id());
        s.step = None;
        s.choosing = false;
    });
}

/// Whether a tour is running (the sidebar and top bar only record rects then).
pub fn is_running(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<TourState>(state_id()))
        .is_some_and(|s| s.choosing || s.step.is_some())
}

/// What the current step points at, while the look-around runs.
pub fn current_target(ctx: &Context) -> Option<Target> {
    ctx.data(|d| d.get_temp::<TourState>(state_id()))
        .and_then(|s| s.step)
        .map(|i| STEPS[i.min(STEPS.len() - 1)].target)
}

/// Records where `target` is this pass (call only while [`is_running`]).
pub fn record(ctx: &Context, target: Target, rect: Rect) {
    ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_default::<TourState>(state_id());
        s.rects[target.index()] = Some(rect);
    });
}

/// What the tour card asked for this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nav {
    None,
    Back,
    Next,
    Skip,
    /// Leave the look-around for the hands-on course.
    Course,
}

/// Width of the tour cards, in points.
const CARD_W: f32 = 360.0;
const START_W: f32 = 460.0;

/// Draws the tour over everything while it runs. Call once per pass after the rest of the UI.
/// `escape`: Esc was pressed this pass (taken before the windows could use it).
pub fn show(ctx: &Context, escape: bool) {
    let Some(state) = ctx.data(|d| d.get_temp::<TourState>(state_id())) else {
        return;
    };
    if state.choosing {
        show_start(ctx, state, escape);
        return;
    }
    let Some(step_idx) = state.step else {
        return;
    };
    let step_idx = step_idx.min(STEPS.len() - 1);
    let step = &STEPS[step_idx];
    let screen = ctx.content_rect();
    let highlight = match step.target {
        Target::Center => None,
        t => state.rects[t.index()].map(|r| r.expand(Space::XS)),
    };
    dim(ctx, screen, highlight);

    let mut nav = Nav::None;
    let last = step_idx + 1 == STEPS.len();
    let (pivot, pos) = card_position(screen, highlight, CARD_W);
    card(ctx, pivot, pos, CARD_W, |ui| {
        ui.label(
            RichText::new(format!("Step {} of {}", step_idx + 1, STEPS.len()))
                .size(Type::CAPTION)
                .color(Palette::TEXT_MUTED),
        );
        ui.label(
            RichText::new(step.title)
                .size(Type::SUBHEADING)
                .strong()
                .color(Palette::TEXT_TITLE),
        );
        ui.add(
            egui::Label::new(RichText::new(step.body(state.audience)).color(Palette::TEXT_PRIMARY))
                .wrap(),
        );
        ui.add_space(Space::XS);
        if last
            && theme::secondary_button(
                ui,
                "Try the hands-on course",
                [ui.available_width(), Space::CONTROL_H],
            )
            .on_hover_text("Ends the tour and opens the course beside the game")
            .clicked()
        {
            nav = Nav::Course;
        }
        ui.horizontal(|ui| {
            if quiet_button(ui, "Skip tour")
                .on_hover_text("End the tour. Run it again from Settings in the sidebar.")
                .clicked()
            {
                nav = Nav::Skip;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let next_label = if last { "Done" } else { "Next" };
                if theme::primary_button(ui, next_label, [88.0, Space::CONTROL_H]).clicked() {
                    nav = Nav::Next;
                }
                if step_idx > 0
                    && theme::secondary_button(ui, "Back", [76.0, Space::CONTROL_H]).clicked()
                {
                    nav = Nav::Back;
                }
            });
        });
    });

    if nav == Nav::None && escape {
        nav = Nav::Skip;
    }
    if nav == Nav::None {
        nav = ctx.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)
                || i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            {
                Nav::Next
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) {
                Nav::Back
            } else {
                Nav::None
            }
        });
    }
    if nav == Nav::Course {
        ctx.data_mut(|d| d.get_temp_mut_or_default::<TourState>(state_id()).step = None);
        finish(state.auto);
        course::open(ctx, None);
        return;
    }
    let next = advance(step_idx, nav);
    if next != Some(step_idx) {
        ctx.data_mut(|d| d.get_temp_mut_or_default::<TourState>(state_id()).step = next);
        if next.is_none() {
            finish(state.auto);
        }
    }
}

/// What the first screen asked for this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartNav {
    None,
    Pick(TourStyle, Audience),
    Begin,
    NotNow,
}

fn show_start(ctx: &Context, state: TourState, escape: bool) {
    let screen = ctx.content_rect();
    dim(ctx, screen, None);
    let upgraded = layout::store().state().upgraded_from_top_bar;
    let mut nav = StartNav::None;
    let (style, audience) = (state.style, state.audience);
    card(
        ctx,
        egui::Align2::CENTER_CENTER,
        screen.center(),
        START_W,
        |ui| {
            ui.label(
                RichText::new(START_TITLE)
                    .size(Type::HEADING)
                    .strong()
                    .color(Palette::TEXT_TITLE),
            );
            ui.add(egui::Label::new(RichText::new(START_BODY).color(Palette::TEXT_PRIMARY)).wrap());
            if upgraded {
                ui.add(
                    egui::Label::new(RichText::new(UPGRADE_NOTE).color(Palette::TEXT_MUTED)).wrap(),
                );
            }
            ui.add_space(Space::XS);
            question(ui, ASK_STYLE);
            ui.columns(2, |cols| {
                if choice_tile(&mut cols[0], style == TourStyle::Look, STYLE_LOOK).clicked() {
                    nav = StartNav::Pick(TourStyle::Look, audience);
                }
                if choice_tile(&mut cols[1], style == TourStyle::Course, STYLE_COURSE).clicked() {
                    nav = StartNav::Pick(TourStyle::Course, audience);
                }
            });
            question(ui, ASK_AUDIENCE);
            ui.columns(2, |cols| {
                if choice_tile(&mut cols[0], audience == Audience::New, AUDIENCE_NEW).clicked() {
                    nav = StartNav::Pick(style, Audience::New);
                }
                if choice_tile(
                    &mut cols[1],
                    audience == Audience::Switching,
                    AUDIENCE_SWITCHING,
                )
                .clicked()
                {
                    nav = StartNav::Pick(style, Audience::Switching);
                }
            });
            ui.add_space(Space::XS);
            egui::Frame::new()
                .fill(Palette::BG_SURFACE)
                .corner_radius(CornerRadius::same(Radius::CONTROL))
                .inner_margin(theme::Pad::CARD)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("What happens next")
                            .size(Type::CAPTION)
                            .color(Palette::TEXT_FAINT),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(plan(style, audience)).color(Palette::TEXT_PRIMARY),
                        )
                        .wrap(),
                    );
                });
            ui.add_space(Space::XS);
            ui.horizontal(|ui| {
                if quiet_button(ui, "Not now")
                    .on_hover_text(
                        "Close this. Run the tour or the course any time from Settings in the sidebar.",
                    )
                    .clicked()
                {
                    nav = StartNav::NotNow;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = match style {
                        TourStyle::Look => "Start the tour",
                        TourStyle::Course => "Start the course",
                    };
                    if theme::primary_button(ui, label, [140.0, Space::CONTROL_H]).clicked() {
                        nav = StartNav::Begin;
                    }
                });
            });
        },
    );
    if nav == StartNav::None && escape {
        nav = StartNav::NotNow;
    }
    match nav {
        StartNav::None => {}
        StartNav::Pick(style, audience) => ctx.data_mut(|d| {
            let s = d.get_temp_mut_or_default::<TourState>(state_id());
            s.style = style;
            s.audience = audience;
        }),
        StartNav::NotNow => {
            ctx.data_mut(|d| d.get_temp_mut_or_default::<TourState>(state_id()).choosing = false);
            finish(state.auto);
        }
        StartNav::Begin => {
            layout::store().update(|s| {
                s.tour_style = style;
                s.tour_audience = audience;
            });
            ctx.data_mut(|d| {
                let s = d.get_temp_mut_or_default::<TourState>(state_id());
                s.choosing = false;
                s.step = (style == TourStyle::Look).then_some(0);
            });
            if style == TourStyle::Course {
                finish(state.auto);
                course::open(ctx, None);
            }
        }
    }
}

/// A question heading on the first screen.
fn question(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(Type::TITLE)
            .strong()
            .color(Palette::TEXT_TITLE),
    );
}

/// A frameless, muted button for the way out (Skip, Not now).
fn quiet_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(label).color(Palette::TEXT_MUTED)).frame(false))
}

/// One answer on the first screen: a card with a title and one line, outlined in gold when
/// picked. Reachable with Tab and picked with Space or Enter.
fn choice_tile(ui: &mut egui::Ui, selected: bool, (title, line): (&str, &str)) -> egui::Response {
    let resp = egui::Frame::new()
        .fill(if selected {
            Palette::ACCENT_SELECT
        } else {
            Palette::BG_BUTTON
        })
        .stroke(Stroke::new(
            if selected {
                theme::Line::EMPHASIS
            } else {
                theme::Line::HAIRLINE
            },
            if selected {
                Palette::ACCENT_BRAND
            } else {
                Palette::BORDER_CONTROL
            },
        ))
        .corner_radius(CornerRadius::same(Radius::CONTROL))
        .inner_margin(theme::Pad::CARD)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(Space::XXL * 2.0);
            // Left-aligned, not justified (columns justify by default, which stretches the words).
            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                ui.spacing_mut().item_spacing.y = Space::XXS;
                ui.label(RichText::new(title).strong().color(Palette::TEXT_TITLE));
                ui.add(
                    egui::Label::new(
                        RichText::new(line)
                            .size(Type::NOTE)
                            .color(Palette::TEXT_MUTED),
                    )
                    .wrap(),
                );
            });
        })
        .response;
    let resp = ui.interact(resp.rect, resp.id.with("pick"), egui::Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, title)
    });
    if resp.hovered() && !selected {
        ui.painter().rect_stroke(
            resp.rect,
            CornerRadius::same(Radius::CONTROL),
            Stroke::new(theme::Line::HAIRLINE, Palette::BORDER_HOVER),
            egui::StrokeKind::Inside,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Dims the window except `highlight`, which gets a gold outline. The whole window takes the
/// clicks, so the game and the tools wait until the tour is done.
fn dim(ctx: &Context, screen: Rect, highlight: Option<Rect>) {
    egui::Area::new(Id::new("beastquest_tour_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            let _ = ui.allocate_rect(screen, egui::Sense::click());
            let p = ui.painter();
            match highlight {
                None => {
                    p.rect_filled(screen, CornerRadius::ZERO, Palette::SCRIM);
                }
                Some(h) => {
                    for r in around(screen, h) {
                        p.rect_filled(r, CornerRadius::ZERO, Palette::SCRIM);
                    }
                    p.rect_stroke(
                        h,
                        CornerRadius::same(Radius::CARD),
                        Stroke::new(theme::Line::EMPHASIS, Palette::ACCENT_BRAND),
                        egui::StrokeKind::Outside,
                    );
                }
            }
        });
}

/// A tour card `width` points wide at `pos`.
fn card(
    ctx: &Context,
    pivot: egui::Align2,
    pos: egui::Pos2,
    width: f32,
    body: impl FnOnce(&mut egui::Ui),
) {
    egui::Area::new(Id::new("beastquest_tour_card"))
        .order(egui::Order::Tooltip)
        .pivot(pivot)
        .fixed_pos(pos)
        .interactable(true)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Palette::BG_ELEVATED)
                .stroke(Stroke::new(theme::Line::HAIRLINE, Palette::BORDER_STRONG))
                .corner_radius(CornerRadius::same(Radius::WINDOW))
                .inner_margin(theme::Pad::POPOVER)
                .shadow(ctx.global_style().visuals.window_shadow)
                .show(ui, |ui| {
                    let pad = theme::Pad::POPOVER;
                    ui.set_width(width - f32::from(pad.left) - f32::from(pad.right));
                    ui.spacing_mut().item_spacing.y = Space::SM;
                    body(ui);
                });
        });
}
/// The step after `nav` from `step` (`None`: the tour is over).
fn advance(step: usize, nav: Nav) -> Option<usize> {
    match nav {
        Nav::None => Some(step),
        Nav::Back => Some(step.saturating_sub(1)),
        Nav::Next if step + 1 < STEPS.len() => Some(step + 1),
        Nav::Next | Nav::Skip | Nav::Course => None,
    }
}

/// Finishing and skipping both count as seen, so the tour shows once. A tour that started by
/// itself also used up "show the tour next time".
fn finish(auto: bool) {
    layout::store().update(|s| {
        s.tour_seen = s.tour_seen.max(layout::TOUR_VERSION);
        if auto {
            s.tour_next_start = false;
        }
    });
}

/// The four rects of `screen` around `hole`.
fn around(screen: Rect, hole: Rect) -> [Rect; 4] {
    let h = hole.intersect(screen);
    [
        Rect::from_min_max(screen.min, egui::pos2(screen.max.x, h.min.y)),
        Rect::from_min_max(egui::pos2(screen.min.x, h.max.y), screen.max),
        Rect::from_min_max(
            egui::pos2(screen.min.x, h.min.y),
            egui::pos2(h.min.x, h.max.y),
        ),
        Rect::from_min_max(
            egui::pos2(h.max.x, h.min.y),
            egui::pos2(screen.max.x, h.max.y),
        ),
    ]
}

/// Where the card goes: beside a sidebar target, under a top-bar target, centered otherwise.
fn card_position(screen: Rect, highlight: Option<Rect>, card_w: f32) -> (egui::Align2, egui::Pos2) {
    let gap = Space::LG;
    match highlight {
        None => (egui::Align2::CENTER_CENTER, screen.center()),
        // Top bar targets sit inside the top bar; everything else is in the sidebar.
        Some(h) if h.bottom() > super::TOP_BAR_HEIGHT + 8.0 => {
            // Sidebar: to the right, level with the target, kept on screen.
            let y = h.top().clamp(
                screen.top() + gap,
                (screen.bottom() - 260.0).max(screen.top()),
            );
            (egui::Align2::LEFT_TOP, egui::pos2(h.right() + gap, y))
        }
        Some(h) => {
            let x = h.left().clamp(
                screen.left() + gap,
                (screen.right() - card_w - gap).max(screen.left()),
            );
            (egui::Align2::LEFT_TOP, egui::pos2(x, h.bottom() + gap))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The welcome tells someone coming from the top-bar layout that the menus moved; a new
    /// install, which never saw the old menus, reads none of it.
    #[test]
    fn only_someone_from_the_old_layout_is_told_the_menus_moved() {
        let _g = crate::shell::snapshots::lock();
        for upgraded in [false, true] {
            layout::store().update(|s| s.upgraded_from_top_bar = upgraded);
            let ctx = Context::default();
            let start = TourState { choosing: true, ..TourState::default() };
            // Two passes: an area sizes itself on the first and draws on the second.
            ctx.run_ui(egui::RawInput::default(), |ui| show_start(ui.ctx(), start, false)).textures_delta.clear();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show_start(ui.ctx(), start, false));
            out.textures_delta.clear();
            let text = crate::shell::snapshots::drawn_text(&out).join("\n");
            assert!(text.contains(START_TITLE), "the welcome drew: {text}");
            let told = ["menus moved", "top bar", "now lives"].iter().any(|w| text.contains(w));
            assert_eq!(told, upgraded, "upgraded={upgraded}: {text}");
        }
        layout::store().update(|s| s.upgraded_from_top_bar = false);
    }

    #[test]
    fn tour_moves_back_and_forth_and_skip_ends_it() {
        assert_eq!(advance(0, Nav::Next), Some(1));
        assert_eq!(advance(0, Nav::Back), Some(0));
        assert_eq!(advance(3, Nav::Back), Some(2));
        assert_eq!(advance(3, Nav::Skip), None);
        assert_eq!(advance(STEPS.len() - 1, Nav::Next), None, "Done ends it");
        assert_eq!(advance(2, Nav::None), Some(2));
    }

    #[test]
    fn tour_text_uses_plain_words() {
        let mut all: Vec<&str> = vec![
            START_TITLE,
            START_BODY,
            UPGRADE_NOTE,
            ASK_STYLE,
            ASK_AUDIENCE,
        ];
        for (a, b) in [STYLE_LOOK, STYLE_COURSE, AUDIENCE_NEW, AUDIENCE_SWITCHING] {
            all.extend([a, b]);
        }
        for style in [TourStyle::Look, TourStyle::Course] {
            for audience in [Audience::New, Audience::Switching] {
                all.push(plan(style, audience));
            }
        }
        for s in STEPS {
            all.extend([s.title, s.body_new, s.body_switching]);
        }
        for t in all {
            assert!(!t.contains('\u{2014}'), "em dash: {t}");
            let l = t.to_ascii_lowercase();
            assert!(!l.contains("grimoire") && !l.contains("grimlite"), "{t}");
        }
    }

    #[test]
    fn each_of_the_four_answers_has_its_own_words() {
        let mut plans = vec![];
        for style in [TourStyle::Look, TourStyle::Course] {
            for audience in [Audience::New, Audience::Switching] {
                plans.push(plan(style, audience));
            }
        }
        plans.sort_unstable();
        plans.dedup();
        assert_eq!(plans.len(), 4);
        for s in STEPS {
            assert_ne!(s.body_new, s.body_switching, "{}", s.title);
        }
        // About two minutes: ten short paragraphs at a normal reading pace.
        let words: usize = STEPS
            .iter()
            .map(|s| s.body_new.split_whitespace().count())
            .sum();
        assert!((150..=450).contains(&words), "{words} words");
    }

    #[test]
    fn highlight_cut_out_leaves_the_target_clear() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
        let hole = Rect::from_min_max(egui::pos2(10.0, 100.0), egui::pos2(200.0, 300.0));
        for r in around(screen, hole) {
            assert!(!r.intersects(hole.shrink(0.5)), "{r:?} covers the target");
        }
        let total: f32 = around(screen, hole).iter().map(|r| r.area()).sum();
        assert!((total + hole.area() - screen.area()).abs() < 1.0);
    }

    #[test]
    fn card_sits_beside_sidebar_targets_and_under_top_bar_targets() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let side = Rect::from_min_max(egui::pos2(0.0, 200.0), egui::pos2(212.0, 330.0));
        let (_, p) = card_position(screen, Some(side), 360.0);
        assert!(p.x > side.right());
        let top = Rect::from_min_max(egui::pos2(220.0, 0.0), egui::pos2(700.0, 44.0));
        let (_, p) = card_position(screen, Some(top), 360.0);
        assert!(p.y > top.bottom());
        let (pivot, p) = card_position(screen, None, 360.0);
        assert_eq!((pivot, p), (egui::Align2::CENTER_CENTER, screen.center()));
    }
}
