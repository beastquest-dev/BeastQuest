//! The hands-on course: chapters done in the real app, each with a checklist that ticks itself
//! when the app sees the step done (never on a button press that only says "next").
//!
//! The course is a small window beside the game. It never covers the game, never takes clicks
//! from it and never opens by itself: it starts from the tour's first screen, from Help, from
//! Settings > Game Options or from the `help.show` control command (`what`: `course` or a
//! chapter id). Progress (chapters done or skipped, items ticked, the chapter in progress) is
//! saved in the layout file, so it resumes after a restart from Help.
//!
//! Chapters are data ([`CHAPTERS`]). A chapter for a feature this build does not have yet is
//! listed with `available: false`: it shows "Not available yet" and its plan, and a builder
//! adding the feature fills in its items (text and a done-check) and flips the flag.

use crate::shell::icons::{self, Icon};
use crate::shell::layout::{self, Audience};
use crate::system::this_computer;
use crate::theme::{self, Palette, Radius, Space, Type};
use egui::{Context, CornerRadius, Id, Rect, RichText, Stroke};

/// What the app looks at to tick checklist items. Gathered by the shell each pass, only while
/// the course window is open.
#[derive(Clone, Debug, Default)]
pub struct Signals {
    /// Window ids of the tools open now.
    pub open_tools: Vec<&'static str>,
    pub logged_in: bool,
    /// A proxy is saved for the next start.
    pub proxy_saved: bool,
    /// The Farm window has a search typed or a category picked.
    pub scripts_searched: bool,
    /// A script is open in the library's preview.
    pub script_previewed: bool,
    /// The Bot runs now.
    pub bot_running: bool,
    /// The Bot's step list has at least one step.
    pub has_steps: bool,
    /// The Bot's drops list has at least one item.
    pub has_drops: bool,
    /// A tool's ? guide is open.
    pub guide_open: bool,
    /// The Bot ran while this chapter was open and has stopped since (set by the course).
    pub bot_stopped_after_running: bool,
}

impl Signals {
    fn tool(&self, id: &str) -> bool {
        self.open_tools.contains(&id)
    }
}

/// One checklist line.
pub struct Item {
    /// Stable id, saved as `chapter/item`.
    pub id: &'static str,
    pub text: &'static str,
    /// Ticks the item when it returns true (looked at every pass while the chapter is open).
    pub seen: Option<fn(&Signals) -> bool>,
    /// A button that ticks the item, for a decision the app cannot see (reading a label, or
    /// choosing not to use a proxy). Its label says the decision.
    pub choice: Option<&'static str>,
}

/// One chapter.
pub struct Chapter {
    pub id: &'static str,
    pub title: &'static str,
    /// What this chapter will do, said before it does anything.
    pub will_do: &'static str,
    /// Opening words for someone new to botting.
    pub intro_new: &'static str,
    /// Opening words for someone coming from another bot client.
    pub intro_switching: &'static str,
    /// False: the feature is not in this build yet; the chapter shows its plan only.
    pub available: bool,
    /// The sidebar row "Show me where" points at.
    pub show_tool: Option<&'static str>,
    pub items: &'static [Item],
}

const fn seen(id: &'static str, text: &'static str, check: fn(&Signals) -> bool) -> Item {
    Item {
        id,
        text,
        seen: Some(check),
        choice: None,
    }
}

const fn choose(id: &'static str, text: &'static str, label: &'static str) -> Item {
    Item {
        id,
        text,
        seen: None,
        choice: Some(label),
    }
}

/// A chapter for a feature that is not in this build yet.
const fn later(id: &'static str, title: &'static str, will_do: &'static str) -> Chapter {
    Chapter {
        id,
        title,
        will_do,
        intro_new: "",
        intro_switching: "",
        available: false,
        show_tool: None,
        items: &[],
    }
}

/// The course, in order.
pub const CHAPTERS: &[Chapter] = &[
    Chapter {
        id: "connect-safely",
        title: "Connect safely",
        will_do: "Nothing changes by itself. You open the Proxy window, read what it does, then either save a proxy or choose to play without one.",
        intro_new: "A proxy sends your game traffic through another computer, so the game sees that computer's address instead of your home's. It is optional. Many players never use one. If you are not sure, play without one.",
        intro_switching: "Same idea as the proxy setting in other clients: one SOCKS5 proxy for the whole app, game and web traffic both. It takes effect after a restart.",
        available: true,
        show_tool: Some("beastquest_privacy"),
        items: &[
            seen("open-proxy", "Open Proxy (Settings in the sidebar)", |s| {
                s.tool("beastquest_privacy")
            }),
            Item {
                id: "decide",
                text: "Save a proxy, or choose to play without one",
                seen: Some(|s| s.proxy_saved),
                choice: Some("Play without a proxy"),
            },
        ],
    },
    Chapter {
        id: "log-in",
        title: "Log in",
        will_do: "Waits while you log in. The course never asks for, sees or stores your password. You type it into the game's own login box.",
        intro_new: "Log in the way you always do, in the game itself. Once the game shows your character, this ticks.",
        intro_switching: "No login form of ours to fill: use the game's own. The Log in tool can keep account names for quick switching if you want that later.",
        available: true,
        show_tool: None,
        items: &[seen("logged-in", "Log in to the game", |s| s.logged_in)],
    },
    Chapter {
        id: "find-script",
        title: "Find a script",
        will_do: "Nothing runs. You open Farm, search or pick a goal, open one script to read its preview, and look at its risk labels.",
        intro_new: "A script is a ready-made bot someone wrote. Before anything runs, BeastQuest shows what it does and labels its risk. Low: normal play. Medium: it changes game settings or starts other scripts. High: it buys, sells or sends raw game messages. Blocked: it touches a shop BeastQuest refuses to open.",
        intro_switching: "Your library is searchable by name and goal. Every script gets a risk label, worked out step by step: buying, selling, raw packets and blocked shops are flagged.",
        available: true,
        show_tool: Some("grimlite_bot_manager"),
        items: &[
            seen("open", "Open Farm", |s| s.tool("grimlite_bot_manager")),
            seen("search", "Type a search or pick a goal", |s| {
                s.scripts_searched
            }),
            seen("preview", "Open a script to see its preview", |s| {
                s.script_previewed
            }),
            choose("risk", "Read its risk labels", "I read the labels"),
        ],
    },
    Chapter {
        id: "script-library",
        title: "Getting the script library",
        will_do: "Nothing downloads by itself. You open Farm, press Search all, then Download the script library, read each source's link and licence, then decide whether to press Download.",
        intro_new: this_computer!("BeastQuest comes with no bots. Other players write them and keep them in public GitHub repositories. The Get scripts window lists those sources with what each holds and its licence. A source downloads only when you press its Download button: through your proxy if you set one, otherwise straight from ", " to GitHub."),
        intro_switching: "No bot pack ships with the app. Pick a source in Get scripts, check its licence, press Download. With a proxy set it goes only through the proxy. A script starts as soon as you press Run, and it can buy, sell, trade and bank. Its page in Farm lists its steps and risks.",
        available: true,
        show_tool: Some("grimlite_bot_manager"),
        items: &[
            seen("open", "Open Farm", |s| s.tool("grimlite_bot_manager")),
            choose("licence", "In Get scripts, read a source's link and licence", "I read it"),
            choose("decide", "Press Download on a source, or decide not to", "Done"),
        ],
    },
    Chapter {
        id: "first-bot",
        title: "Run a first bot",
        will_do: "You build a harmless bot of one step that only waits, then start it yourself. Nothing is bought, sold or sent.",
        intro_new: "Open Farm > Search all > Step editor. On the Utilities tab, press + Delay. That step only waits. Press Start at the bottom left to run it.",
        intro_switching: "Farm > Search all > Step editor holds the .gbot command list. Utilities > + Delay adds a step that waits while you see Start and the status in action.",
        available: true,
        show_tool: Some("grimlite_bot_manager"),
        items: &[
            seen("open", "Open Farm", |s| s.tool("grimlite_bot_manager")),
            seen("step", "Add one step (Utilities > + Delay)", |s| {
                s.has_steps
            }),
            seen("start", "Press Start", |s| s.bot_running),
        ],
    },
    Chapter {
        id: "progress-stop",
        title: "Read progress and stop",
        will_do: "You open Logs to watch what the bot does, then stop it yourself.",
        intro_new: "Logs shows each step as it happens. Stop is the same button as Start, and Run Bot in the top bar stops it too.",
        intro_switching: "Logs has the script, debug and chat streams. Stop from Farm or the top bar; both stop at once.",
        available: true,
        show_tool: Some("grimlite_logs"),
        items: &[
            seen("logs", "Open Logs", |s| s.tool("grimlite_logs")),
            seen("stop", "Start a bot, then stop it", |s| {
                s.bot_stopped_after_running
            }),
        ],
    },
    Chapter {
        id: "drops",
        title: "Drops",
        will_do: "You add one item name to the drops list. The bot then picks up that drop when it shows.",
        intro_new: "The drops list says which items the bot accepts. Open Farm > Search all > Step editor > Items & Quests, type an item name and press + Drops List.",
        intro_switching: "Open Farm > Search all > Step editor. The drops list is in Items & Quests. Pickup and reject options are in Settings.",
        available: true,
        show_tool: Some("grimlite_bot_manager"),
        items: &[seen("drop", "Add an item to the drops list", |s| {
            s.has_drops
        })],
    },
    Chapter {
        id: "class-combat",
        title: "Class and combat setup",
        will_do: "You open Smart Combat and look at the rules for a class. Nothing changes unless you press Save.",
        intro_new: "Smart Combat says which skills your class uses and in what order. Most classes already have a setup. A bot uses it when its own skill list is empty.",
        intro_switching: "Per-class rotations with conditions and guards, stored per class name. An empty Skills list in the step editor means Smart Combat picks.",
        available: true,
        show_tool: Some("grimlite_smart_combat"),
        items: &[
            seen("open", "Open Smart Combat", |s| {
                s.tool("grimlite_smart_combat")
            }),
            choose(
                "look",
                "Find your class and read its rules",
                "I found my class",
            ),
        ],
    },
    Chapter {
        id: "when-stuck",
        title: "When something stalls",
        will_do: "Nothing runs. You learn the four things to try, and open Fast Travel, the one you may not have used yet.",
        intro_new: "If the bot stops moving: 1. Look at Logs for the last step. 2. Press Stop. 3. Use Fast Travel to go back to the map. 4. Press Start again.",
        intro_switching: "There is no automatic recovery in this build yet. Logs, Stop, Fast Travel back to the map, Start again.",
        available: true,
        show_tool: Some("grimlite_fast_travel"),
        items: &[
            seen("travel", "Open Fast Travel", |s| {
                s.tool("grimlite_fast_travel")
            }),
            choose("steps", "Remember the four steps", "Got it"),
        ],
    },
    Chapter {
        id: "ai-control",
        title: "AI Control",
        will_do: "Nothing is turned on. You open AI Control and read what it allows.",
        intro_new: this_computer!("AI Control lets programs on ", ", like an AI agent, read the game and play for you. It is off unless you turn it on. It can never log in for you. Risky actions (buying, selling, bank moves, raw game messages) need a second switch, which turns itself off when BeastQuest closes."),
        intro_switching: "A local socket API for agents and the command line tool, never on the network, with a key that changes each launch. Login is never exposed; risky actions need their own switch.",
        available: true,
        show_tool: Some("beastquest_ai_control"),
        items: &[
            seen("open", "Open AI Control", |s| {
                s.tool("beastquest_ai_control")
            }),
            choose("read", "Read what it can and cannot do", "I read it"),
        ],
    },
    Chapter {
        id: "help",
        title: "Getting help",
        will_do: "You open one tool's short guide. Nothing else changes.",
        intro_new: "Every tool has a ? in its header with a short guide. Hover over any control to see what it does. Settings at the bottom of the sidebar runs this course or the tour again.",
        intro_switching: "The ? in each tool header opens its guide. Settings in the sidebar, Game Options and the help.show command all restart the tour or a course chapter.",
        available: true,
        show_tool: None,
        items: &[
            seen("guide", "Press ? in any tool's header", |s| s.guide_open),
            choose(
                "again",
                "Know where to run this again (Settings in the sidebar)",
                "Got it",
            ),
        ],
    },
    later(
        "stall-recovery",
        "Automatic stall recovery",
        "Will show what BeastQuest does when a bot stops moving: first it tries steps inside the game, then it logs in again at most once every 20 minutes, and if that fails too it stops the bot and keeps a screenshot and the logs for you.",
    ),
    later(
        "scheduler",
        "Scheduler",
        "Will show how to start and stop bots at set times. It runs only while BeastQuest is open, and it logs in only the accounts you ticked for it.",
    ),
    later(
        "army-queue",
        "Army queue",
        "Will show how to line up several accounts: first one after another, then several at once, two tabs at a time unless you raise it (four at most).",
    ),
    later(
        "discord",
        "Discord alerts",
        "Will show how to send bot alerts to a Discord channel you own through a webhook.",
    ),
    later(
        "telegram",
        "Telegram remote",
        "Will show how to check on and stop your bots from Telegram.",
    ),
    later(
        "script-checks",
        "Script data checks",
        "Will show how BeastQuest checks the maps, items and quests a script needs before it runs.",
    ),
    later(
        "health-check",
        "Health check",
        "Will show the one page that says whether the game, the proxy and your bots are working.",
    ),
    later(
        "skill-rules",
        "Skill rules for each class",
        "Will show how to set when each class uses each skill: on cooldown, below a health or mana level, or only against certain monsters.",
    ),
    later(
        "potions",
        "Automatic potions",
        "Will show how to have the bot drink potions on its own while keeping a reserve you set aside, so it never uses the last ones.",
    ),
    later(
        "auto-enhance",
        "Auto-enhance",
        "Will show how to have new gear enhanced for you. It is off until you turn it on, and it shows the gold it will spend before it spends any.",
    ),
    later(
        "map-movement",
        "Moving around a map",
        "Will show how to jump to any cell and pad, walk with the arrow keys, and hunt a monster through every room of a map.",
    ),
];

/// The chapter with this id (as `help.show` and the layout file name it).
pub fn chapter_id(name: &str) -> Option<&'static str> {
    let name = name.trim();
    CHAPTERS
        .iter()
        .find(|c| c.id.eq_ignore_ascii_case(name))
        .map(|c| c.id)
}

fn index_of(id: &str) -> Option<usize> {
    CHAPTERS.iter().position(|c| c.id == id)
}

fn tick_key(chapter: &Chapter, item: &Item) -> String {
    format!("{}/{}", chapter.id, item.id)
}

/// How far a chapter has got, from the saved progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NotAvailable,
    Done,
    Skipped,
    /// Some or none of its items ticked.
    Open {
        ticked: usize,
        of: usize,
    },
}

pub fn status(progress: &layout::CourseProgress, chapter: &Chapter) -> Status {
    if !chapter.available {
        return Status::NotAvailable;
    }
    if progress.done.contains(chapter.id) {
        return Status::Done;
    }
    if progress.skipped.contains(chapter.id) {
        return Status::Skipped;
    }
    let ticked = chapter
        .items
        .iter()
        .filter(|i| progress.ticked.contains(&tick_key(chapter, i)))
        .count();
    Status::Open {
        ticked,
        of: chapter.items.len(),
    }
}

/// The chapter to open: the saved one, else the first available one not done or skipped.
fn resume_index(progress: &layout::CourseProgress) -> usize {
    progress
        .current
        .as_deref()
        .and_then(index_of)
        .or_else(|| {
            CHAPTERS
                .iter()
                .position(|c| matches!(status(progress, c), Status::Open { .. }))
        })
        .unwrap_or(0)
}

/// Where the course stands, for the Help menu ("Resume: Find a script").
pub fn resume_title() -> Option<&'static str> {
    let store = layout::store();
    let p = &store.state().course;
    p.current
        .as_deref()
        .and_then(index_of)
        .map(|i| CHAPTERS[i].title)
}

// --- Window state -------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct Runtime {
    open: bool,
    /// The chapter shown.
    chapter: usize,
    /// The Bot was seen running while this chapter was shown.
    saw_running: bool,
    /// "Show me where" rings this tool's sidebar row until this time.
    point: Option<(&'static str, f64)>,
}

fn state_id() -> Id {
    Id::new("beastquest_course")
}

fn runtime(ctx: &Context) -> Runtime {
    ctx.data(|d| d.get_temp::<Runtime>(state_id()))
        .unwrap_or_default()
}

fn set_runtime(ctx: &Context, rt: Runtime) {
    ctx.data_mut(|d| d.insert_temp(state_id(), rt));
}

/// Opens the course at `chapter`, or where it left off. Use `onboarding::request` from buttons,
/// so a running bot is asked about first.
pub fn open(ctx: &Context, chapter: Option<&'static str>) {
    let index = {
        let store = layout::store();
        chapter
            .and_then(index_of)
            .unwrap_or_else(|| resume_index(&store.state().course))
    };
    go_to(ctx, index);
    let mut rt = runtime(ctx);
    rt.open = true;
    set_runtime(ctx, rt);
    ctx.request_repaint();
}

/// Closes the course window. Progress stays saved.
pub fn close(ctx: &Context) {
    let mut rt = runtime(ctx);
    rt.open = false;
    rt.point = None;
    set_runtime(ctx, rt);
}

pub fn is_open(ctx: &Context) -> bool {
    runtime(ctx).open
}

/// The sidebar row "Show me where" is pointing at now, if any.
pub fn pointed_tool(ctx: &Context) -> Option<&'static str> {
    let rt = runtime(ctx);
    let (tool, until) = rt.point?;
    let now = ctx.input(|i| i.time);
    if now < until {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        Some(tool)
    } else {
        None
    }
}

fn go_to(ctx: &Context, index: usize) {
    let index = index.min(CHAPTERS.len() - 1);
    let mut rt = runtime(ctx);
    rt.chapter = index;
    rt.saw_running = false;
    rt.point = None;
    set_runtime(ctx, rt);
    layout::store().update(|s| s.course.current = Some(CHAPTERS[index].id.to_owned()));
}

/// Ticks what `signals` shows done in chapter `index`, saves it, and marks the chapter done
/// once every item is ticked. Returns whether anything changed.
fn apply_signals(index: usize, signals: &Signals) -> bool {
    let chapter = &CHAPTERS[index];
    if !chapter.available {
        return false;
    }
    let new: Vec<String> = {
        let store = layout::store();
        let p = &store.state().course;
        chapter
            .items
            .iter()
            .filter(|i| i.seen.is_some_and(|f| f(signals)))
            .map(|i| tick_key(chapter, i))
            .filter(|k| !p.ticked.contains(k))
            .collect()
    };
    if new.is_empty() {
        return false;
    }
    layout::store().update(|s| {
        s.course.ticked.extend(new.iter().cloned());
        complete_if_all_ticked(&mut s.course, chapter);
    })
}

fn complete_if_all_ticked(p: &mut layout::CourseProgress, chapter: &Chapter) {
    let all = chapter
        .items
        .iter()
        .all(|i| p.ticked.contains(&tick_key(chapter, i)));
    if all && !chapter.items.is_empty() {
        p.done.insert(chapter.id.to_owned());
        p.skipped.remove(chapter.id);
    }
}

/// What the window asked for this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    None,
    Choose(usize),
    Skip,
    Next,
    Redo,
    Go(usize),
    Point(&'static str),
}

/// Width of the course window, in points.
const PANEL_W: f32 = 340.0;

/// Ticks items and draws the course window while it is open. Call once per pass after the
/// tools. `signals` is only looked at for the chapter shown.
pub fn show(ctx: &Context, signals: &Signals) {
    let mut rt = runtime(ctx);
    if !rt.open {
        return;
    }
    let index = rt.chapter.min(CHAPTERS.len() - 1);
    if signals.bot_running {
        rt.saw_running = true;
    }
    let mut signals = signals.clone();
    signals.bot_stopped_after_running = rt.saw_running && !signals.bot_running;
    apply_signals(index, &signals);
    set_runtime(ctx, rt);

    let (progress, audience) = {
        let store = layout::store();
        (store.state().course.clone(), store.state().tour_audience)
    };
    let chapter = &CHAPTERS[index];
    let chapter_status = status(&progress, chapter);
    let mut ask = Ask::None;
    let mut open = true;
    let screen = ctx.content_rect();
    let collapse_id = Id::new("beastquest_course_collapsed");
    let mut collapsed = ctx
        .data(|d| d.get_temp::<bool>(collapse_id))
        .unwrap_or(false);
    // A small window of its own beside the game: it never docks, never dims the game and
    // never takes its clicks, so a running bot carries on underneath.
    egui::Window::new("Hands-on course")
        .id(Id::new("beastquest_course_window"))
        .title_bar(false)
        .frame(theme::window_frame(ctx))
        .resizable(false)
        .pivot(egui::Align2::RIGHT_TOP)
        .default_pos(egui::pos2(
            screen.right() - Space::LG,
            screen.top() + super::TOP_BAR_HEIGHT + Space::LG,
        ))
        // Below the top bar, so the quick controls stay in reach.
        .constrain_to(Rect::from_min_max(
            egui::pos2(screen.left(), screen.top() + super::TOP_BAR_HEIGHT),
            screen.max,
        ))
        .show(ctx, |ui| {
            ui.set_width(PANEL_W + f32::from(theme::Pad::WINDOW.left + theme::Pad::WINDOW.right));
            theme::window_header(ui, "Hands-on course", None, Some(&mut collapsed), Some(&mut open));
            if theme::consume_esc_if_focused(ui) {
                open = false;
            }
            if collapsed {
                return;
            }
            // The body scrolls when the window is short (a small screen, the chapter list open).
            let body_max = (screen.height() - super::TOP_BAR_HEIGHT - Space::XXL * 3.0).max(Space::XXL * 4.0);
            egui::ScrollArea::vertical()
                .id_salt("beastquest_course_body")
                .max_height(body_max)
                .show(ui, |ui| {
            egui::Frame::new().inner_margin(theme::Pad::WINDOW).show(ui, |ui| {
            ui.set_width(PANEL_W);
            ui.spacing_mut().item_spacing.y = Space::SM;
            // Counted like "All chapters (n of m done)": only the chapters this build has.
            let place = if chapter.available {
                let nth = CHAPTERS[..=index].iter().filter(|c| c.available).count();
                let of = CHAPTERS.iter().filter(|c| c.available).count();
                format!("Chapter {nth} of {of}")
            } else {
                "Planned chapter".to_string()
            };
            ui.label(
                RichText::new(place)
                    .size(Type::CAPTION)
                    .color(Palette::TEXT_MUTED),
            );
            ui.label(
                RichText::new(chapter.title)
                    .size(Type::SUBHEADING)
                    .strong()
                    .color(Palette::TEXT_TITLE),
            );
            match chapter_status {
                Status::NotAvailable => status_chip(ui, "Not available yet", Palette::WARNING),
                Status::Done => status_chip(ui, "Done", Palette::SUCCESS),
                Status::Skipped => status_chip(ui, "Skipped", Palette::TEXT_MUTED),
                Status::Open { .. } => {}
            }
            ui.label(
                RichText::new("What this chapter does")
                    .size(Type::CAPTION)
                    .color(Palette::TEXT_FAINT),
            );
            ui.add(egui::Label::new(RichText::new(chapter.will_do).color(Palette::TEXT_PRIMARY)).wrap());
            if chapter.available {
                let intro = match audience {
                    Audience::New => chapter.intro_new,
                    Audience::Switching => chapter.intro_switching,
                };
                ui.add(egui::Label::new(RichText::new(intro).color(Palette::TEXT_MUTED)).wrap());
                ui.add_space(Space::XXS);
                for (i, item) in chapter.items.iter().enumerate() {
                    let ticked = progress.ticked.contains(&tick_key(chapter, item));
                    if checklist_row(ui, item, ticked) {
                        ask = Ask::Choose(i);
                    }
                }
            } else {
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "This feature is not in this build yet. Skip ahead; the chapter fills in once it ships.",
                        )
                        .color(Palette::TEXT_MUTED),
                    )
                    .wrap(),
                );
            }
            ui.add_space(Space::XS);
            if let Some(tool) = chapter.show_tool.filter(|_| chapter.available)
                && theme::secondary_button(ui, "Show me where", [PANEL_W, Space::CONTROL_H_COMPACT])
                    .on_hover_text("Rings the place to click in the sidebar for a few seconds")
                    .clicked()
            {
                ask = Ask::Point(tool);
            }
            ui.horizontal(|ui| {
                let last = index + 1 == CHAPTERS.len();
                match chapter_status {
                    Status::Done => {
                        if theme::secondary_button(ui, "Do it again", [96.0, Space::CONTROL_H])
                            .on_hover_text("Clear this chapter's ticks and do it again")
                            .clicked()
                        {
                            ask = Ask::Redo;
                        }
                    }
                    Status::Open { .. } => {
                        if ui
                            .add(egui::Button::new(RichText::new("Skip chapter").color(Palette::TEXT_MUTED)).frame(false))
                            .on_hover_text("Move on. You can come back to it from the chapter list")
                            .clicked()
                        {
                            ask = Ask::Skip;
                        }
                    }
                    Status::Skipped | Status::NotAvailable => {}
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = !matches!(chapter_status, Status::Open { .. });
                    let label = if last { "Finish" } else { "Next chapter" };
                    if theme::primary_button_enabled(ui, ready, label, [112.0, Space::CONTROL_H])
                        .on_disabled_hover_text("Do the steps above first, or skip the chapter")
                        .clicked()
                    {
                        ask = Ask::Next;
                    }
                });
            });
            ui.add_space(Space::XXS);
            ui.separator();
            let list_id = Id::new("beastquest_course_list_open");
            let mut list_open = ui.ctx().data(|d| d.get_temp::<bool>(list_id)).unwrap_or(false);
            let done = CHAPTERS
                .iter()
                .filter(|c| status(&progress, c) == Status::Done)
                .count();
            let available = CHAPTERS.iter().filter(|c| c.available).count();
            let label = format!("All chapters ({done} of {available} done)");
            if row(ui, &label, if list_open { "Hide" } else { "Show" }, false) {
                list_open = !list_open;
                ui.ctx().data_mut(|d| d.insert_temp(list_id, list_open));
            }
            if list_open {
                // Kept short so the window never grows past a small screen.
                egui::ScrollArea::vertical()
                    .id_salt("beastquest_course_list")
                    .max_height(Space::CONTROL_H_COMPACT * 8.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = Space::XXS;
                        for (i, c) in CHAPTERS.iter().enumerate() {
                            if chapter_row(ui, c, status(&progress, c), i == index) {
                                ask = Ask::Go(i);
                            }
                        }
                    });
            }
            });
                });
        });
    ctx.data_mut(|d| d.insert_temp(collapse_id, collapsed));

    match ask {
        Ask::None => {}
        Ask::Choose(i) => {
            let key = tick_key(chapter, &chapter.items[i]);
            layout::store().update(|s| {
                s.course.ticked.insert(key);
                complete_if_all_ticked(&mut s.course, chapter);
            });
        }
        Ask::Skip => {
            layout::store().update(|s| {
                s.course.skipped.insert(chapter.id.to_owned());
            });
            go_to(ctx, next_open(index));
        }
        Ask::Next => {
            if index + 1 == CHAPTERS.len() {
                layout::store().update(|s| s.course.current = None);
                open = false;
            } else {
                go_to(ctx, next_open(index));
            }
        }
        Ask::Redo => {
            layout::store().update(|s| {
                s.course.done.remove(chapter.id);
                s.course.skipped.remove(chapter.id);
                let prefix = format!("{}/", chapter.id);
                s.course.ticked.retain(|k| !k.starts_with(&prefix));
            });
            go_to(ctx, index);
        }
        Ask::Go(i) => go_to(ctx, i),
        Ask::Point(tool) => {
            let mut rt = runtime(ctx);
            rt.point = Some((tool, ctx.input(|i| i.time) + 4.0));
            set_runtime(ctx, rt);
            // A collapsed sidebar still rings the icon; the label shows on hover.
        }
    }
    if !open {
        close(ctx);
    }
}

/// The chapter after `index` that still has something to do (or simply the next one).
fn next_open(index: usize) -> usize {
    let store = layout::store();
    let p = &store.state().course;
    (index + 1..CHAPTERS.len())
        .find(|&i| matches!(status(p, &CHAPTERS[i]), Status::Open { .. }))
        .unwrap_or((index + 1).min(CHAPTERS.len() - 1))
}

fn status_chip(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    egui::Frame::new()
        .fill(Palette::BG_PILL)
        .corner_radius(CornerRadius::same(Radius::CHIP))
        .inner_margin(theme::Pad::CHIP)
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(Type::CAPTION).color(color));
        });
}

/// One checklist line: a tick mark, the text, and the decision button for a choice item.
/// Returns whether the decision button was pressed.
fn checklist_row(ui: &mut egui::Ui, item: &Item, ticked: bool) -> bool {
    let mut chose = false;
    ui.horizontal_top(|ui| {
        let (rect, mark) =
            ui.allocate_exact_size(egui::vec2(icons::SIZE, icons::SIZE), egui::Sense::hover());
        // Read out as a checkbox the app ticks, not one to press.
        mark.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, false, ticked, item.text)
        });
        let p = ui.painter();
        if ticked {
            p.circle_filled(rect.center(), icons::SIZE / 2.0, Palette::SUCCESS_BG);
            icons::paint(p, rect, Icon::Check, Palette::SUCCESS);
        } else {
            p.circle_stroke(
                rect.center(),
                icons::SIZE / 2.0 - 1.0,
                Stroke::new(theme::Line::HAIRLINE, Palette::BORDER_CONTROL),
            );
        }
        let color = if ticked {
            Palette::TEXT_MUTED
        } else {
            Palette::TEXT_PRIMARY
        };
        let choice = item.choice.filter(|_| !ticked);
        // The decision button sits at the right; the text takes what is left and wraps.
        let button_w = choice.map_or(0.0, |label| {
            let galley = ui.painter().layout_no_wrap(
                label.to_owned(),
                egui::FontId::proportional(Type::BUTTON),
                Palette::TEXT_PRIMARY,
            );
            galley.size().x + 2.0 * Space::BUTTON_PAD.x + ui.spacing().item_spacing.x
        });
        let text_w = (ui.available_width() - button_w).max(Space::XXL);
        ui.vertical(|ui| {
            ui.set_width(text_w);
            ui.add(egui::Label::new(RichText::new(item.text).color(color)).wrap());
        });
        if let Some(label) = choice {
            chose = theme::secondary_button(ui, label, [0.0, Space::CONTROL_H_COMPACT])
                .on_hover_text("Ticks this line")
                .clicked();
        }
    });
    chose
}

/// One row of the chapter list. Returns whether it was clicked.
fn chapter_row(ui: &mut egui::Ui, chapter: &Chapter, status: Status, current: bool) -> bool {
    let mark = match status {
        Status::Done => "Done",
        Status::Skipped => "Skipped",
        Status::NotAvailable => "Later",
        Status::Open { ticked, of } if ticked > 0 => {
            return row(ui, chapter.title, &format!("{ticked} of {of}"), current);
        }
        Status::Open { .. } => "",
    };
    row(ui, chapter.title, mark, current)
}

fn row(ui: &mut egui::Ui, title: &str, mark: &str, current: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), Space::CONTROL_H_COMPACT),
        egui::Sense::click(),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if current || resp.hovered() {
            let fill = if current {
                Palette::ACCENT_SELECT
            } else {
                Palette::BG_BUTTON_HOVER
            };
            p.rect_filled(rect, CornerRadius::same(Radius::SMALL), fill);
        }
        let font = egui::FontId::proportional(Type::BODY);
        p.text(
            egui::pos2(rect.left() + Space::SM, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            font,
            Palette::TEXT_PRIMARY,
        );
        p.text(
            egui::pos2(rect.right() - Space::SM, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            mark,
            egui::FontId::proportional(Type::CAPTION),
            Palette::TEXT_MUTED,
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Opens the course at chapter `id` with no running-bot check (pictures and tests).
#[cfg(test)]
pub(crate) fn open_at(ctx: &Context, id: &str) {
    open(ctx, chapter_id(id));
}

/// Presses "Show me where" for the chapter shown (pictures and tests).
#[cfg(test)]
pub(crate) fn point_now(ctx: &Context) {
    let mut rt = runtime(ctx);
    if let Some(tool) = CHAPTERS[rt.chapter].show_tool {
        rt.point = Some((tool, ctx.input(|i| i.time) + 4.0));
        set_runtime(ctx, rt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_text() -> Vec<&'static str> {
        let mut out = Vec::new();
        for c in CHAPTERS {
            out.extend([c.id, c.title, c.will_do, c.intro_new, c.intro_switching]);
            for i in c.items {
                out.extend([i.id, i.text]);
                out.extend(i.choice);
            }
        }
        out
    }

    #[test]
    fn course_text_uses_plain_words() {
        for t in all_text() {
            assert!(!t.contains('\u{2014}'), "em dash: {t}");
            let l = t.to_ascii_lowercase();
            assert!(!l.contains("grimoire") && !l.contains("grimlite"), "{t}");
        }
    }

    #[test]
    fn every_chapter_is_whole() {
        let mut ids: Vec<&str> = CHAPTERS.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), CHAPTERS.len(), "chapter ids are unique");
        for c in CHAPTERS {
            assert!(
                !c.will_do.is_empty(),
                "{}: says what it will do first",
                c.id
            );
            assert!(
                c.id.chars().all(|ch| ch.is_ascii_lowercase() || ch == '-'),
                "{}: ids are plain words with dashes (help.show takes them)",
                c.id
            );
            if c.available {
                assert!(!c.items.is_empty(), "{}: has a checklist", c.id);
                assert!(
                    !c.intro_new.is_empty() && !c.intro_switching.is_empty(),
                    "{}",
                    c.id
                );
                assert_ne!(
                    c.intro_new, c.intro_switching,
                    "{}: each audience has its own words",
                    c.id
                );
                for i in c.items {
                    assert!(
                        i.seen.is_some() || i.choice.is_some(),
                        "{}/{} can be ticked",
                        c.id,
                        i.id
                    );
                }
            } else {
                assert!(
                    c.items.is_empty(),
                    "{}: a later chapter has no checklist yet",
                    c.id
                );
            }
        }
        for later in [
            "stall-recovery",
            "scheduler",
            "army-queue",
            "discord",
            "telegram",
            "script-checks",
            "health-check",
            "skill-rules",
            "potions",
            "auto-enhance",
            "map-movement",
        ] {
            let c = CHAPTERS.iter().find(|c| c.id == later).expect(later);
            assert!(!c.available, "{later} is not in this build yet");
        }
    }

    #[test]
    fn the_login_chapter_never_asks_for_a_password() {
        let c = CHAPTERS.iter().find(|c| c.id == "log-in").unwrap();
        for i in c.items {
            assert!(i.choice.is_none(), "logging in is seen, never typed here");
        }
        assert!(
            c.will_do
                .contains("never asks for, sees or stores your password")
        );
    }

    #[test]
    fn items_tick_from_what_the_app_sees_and_finish_the_chapter() {
        let _g = crate::shell::snapshots::lock();
        layout::store().update(|s| s.course = layout::CourseProgress::default());
        let i = index_of("find-script").unwrap();
        let ch = &CHAPTERS[i];
        // Nothing seen: nothing ticks.
        assert!(!apply_signals(i, &Signals::default()));
        let s = Signals {
            open_tools: vec!["grimlite_bot_manager"],
            scripts_searched: true,
            script_previewed: true,
            ..Signals::default()
        };
        assert!(apply_signals(i, &s));
        let p = layout::store().state().course.clone();
        assert_eq!(
            status(&p, ch),
            Status::Open { ticked: 3, of: 4 },
            "the choice item waits"
        );
        // Ticks stay ticked when the window closes again.
        assert!(!apply_signals(i, &Signals::default()));
        layout::store().update(|s| {
            s.course.ticked.insert(tick_key(ch, &ch.items[3]));
            complete_if_all_ticked(&mut s.course, ch);
        });
        assert_eq!(status(&layout::store().state().course, ch), Status::Done);
        layout::store().update(|s| s.course = layout::CourseProgress::default());
    }

    #[test]
    fn the_course_resumes_where_it_left_off() {
        let mut p = layout::CourseProgress::default();
        assert_eq!(resume_index(&p), 0);
        p.done.insert("connect-safely".into());
        p.skipped.insert("log-in".into());
        assert_eq!(CHAPTERS[resume_index(&p)].id, "find-script");
        p.current = Some("drops".into());
        assert_eq!(CHAPTERS[resume_index(&p)].id, "drops");
        p.current = Some("a-chapter-from-a-newer-build".into());
        assert_eq!(CHAPTERS[resume_index(&p)].id, "find-script");
        assert_eq!(chapter_id(" Find-Script "), Some("find-script"));
        assert_eq!(chapter_id("nope"), None);
    }
}
