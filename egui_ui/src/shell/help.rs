//! The ? button on each tool and the short plain-words guide it opens.
//!
//! Guides are static text (no allocation to show one). Wording rules: plain words, no em
//! dashes, one idea per line.

use crate::shell::icons::{self, Icon};
use crate::system::this_computer;
use crate::theme::{self, Palette, Space, Type};
use egui::{Context, Id, RichText, Ui};
use grimlite_bot::aio::wiki::WIKI_CREDIT;

/// One tool's guide.
pub struct Guide {
    pub title: &'static str,
    /// What the tool is for, in one sentence.
    pub summary: &'static str,
    /// How to use it, step by step.
    pub steps: &'static [&'static str],
    /// Something worth knowing before you rely on it.
    pub note: Option<&'static str>,
}

/// The guide for window `id`, if it has one.
pub fn guide_for(id: &str) -> Option<&'static Guide> {
    if id == "beastquest_tips" {
        return crate::tools::tips::spec().map(|_| &TIPS);
    }
    GUIDES.iter().find(|(wid, _)| *wid == id).map(|(_, g)| g)
}

static TIPS: Guide = Guide {
    title: "Tips",
    summary: "Read advice by subject, even while logged out.",
    steps: &[
        "Choose a section or search across all sections.",
        "Sign in to see your class, items and available ranks.",
        "Travel takes you to the map shown on the button.",
    ],
    note: Some("Matches use exact names. Check the dates, as the game can change."),
};

const GUIDES: &[(&str, Guide)] = &[
    (
        "grimlite_bot_manager",
        Guide {
            title: "Farm",
            summary: "Pick what you want, then run a ready-made script or make your own.",
            steps: &[
                "Pick a goal. Scripts that worked here or were updated lately come first.",
                "Press Run and it starts at once. Library tools shows a script's steps and risks first if you want them.",
                "Bot Maker turns a goal into a plan. Choose Change to edit a step, then check the plan before starting.",
                "Search all finds any script. Library tools there has filters, collections and suggestions near you.",
                "Step editor, also there, loads and saves .gbot files and edits single steps, drops and quests.",
                "If a script fails, its message stays here with Run again, Show full log and Copy.",
            ],
            note: Some(
                "Scripts only run while you are logged in. Shops known to get accounts flagged stay blocked.",
            ),
        },
    ),
    (
        "beastquest_aio",
        Guide {
            title: "AIO Beast",
            summary: "Set your goals and see how far along you are and what to do first.",
            steps: &[
                "Log in first. It reads your character to see what is already done, and Scan again reads it once more.",
                "Pick a goal and press Add goal. Choose, on a class goal, picks which classes.",
                "The top goal goes first. Drag a goal or use its arrows to move it. Pause leaves a goal out until you resume it.",
                "Press Start to play the plan and Stop to end it. Goals change only while it is stopped. Start again plans from where you are now.",
                "Fastest order sorts your goals by time saved, once some have been timed. Times stay on this computer.",
                "Skipped for now lists what can't be done yet, and why.",
            ],
            note: Some(
                "Start plays levels, gold, reputations, classes and stories. It buys gear enhancements and class steps with gold, and spends ACs only on what you tick, up to your limit. It never sells, trades or deletes.",
            ),
        },
    ),
    (
        "grimlite_maid",
        Guide {
            title: "Follower",
            summary: "Follows another player from map to map and fights alongside them.",
            steps: &[
                "Type the name of the player to follow.",
                "Choose which monsters to hit first and which skills to use.",
                "Press Start Follower. The Follower dot in the top bar turns green while it runs.",
            ],
            note: Some("The player you follow must be on the same server."),
        },
    ),
    (
        "grimlite_smart_combat",
        Guide {
            title: "Smart Combat",
            summary: "Tells each class which skills to use, in what order, and when to hold back.",
            steps: &[
                "Find your class in the list. A * marks the class you wear now.",
                "Suggested for you offers a ready setup for that class, used only if you press its button.",
                "Change the skill order and the rules for each skill.",
                "Bot, Auto Attack and Follower all use these setups.",
            ],
            note: Some("Reset All brings back every built-in setup if you want to start over."),
        },
    ),
    (
        "grimlite_fast_travel",
        Guide {
            title: "Fast Travel",
            summary: "Jump straight to a map, or to a place you saved.",
            steps: &[
                "Click a saved place to go there.",
                "Or type a map name and press Go.",
                "+ New saves where you are now as a place.",
                "Story maps that are still locked can be opened from here too.",
            ],
            note: None,
        },
    ),
    (
        "grimlite_loaders",
        Guide {
            title: "Shop & Quest Loader",
            summary: "Opens a shop or quest by its ID, typed or picked from a list.",
            steps: &[
                "Choose what to open: shop, quest, hair shop or armor editor.",
                "Type the ID and press Load.",
                "For quests you can list several IDs with commas.",
                "Or open Quest IDs or Shop IDs, filter by ID or name, and click a row to load it.",
                "A shop with no known name shows its map. It gets its name once you open it.",
                "Grab from game lists what is loaded now. Right-click a line to copy it or open its wiki page.",
            ],
            note: Some(
                "Opening shops you cannot reach in the game is risky. Blocked shops stay blocked.",
            ),
        },
    ),
    (
        "grimlite_hotkeys",
        Guide {
            title: "Hotkeys",
            summary: "Press a key to run an action without opening menus.",
            steps: &[
                "Pick an action, then press the key you want for it.",
                "Press + Add. A key holds one action; adding it again replaces the old one.",
                "The switch at the top turns every hotkey on or off at once.",
            ],
            note: None,
        },
    ),
    (
        "grimlite_logs",
        Guide {
            title: "Logs",
            summary: "A running record of what BeastQuest and your bots are doing, plus game chat.",
            steps: &[
                "Pick a tab: Script for bot messages, Chat for game chat, Technical for app details.",
                "Type in the filter box to show only lines with those words.",
                "Copy puts the shown lines on the clipboard, for a bug report.",
            ],
            note: None,
        },
    ),
    (
        "beastquest_gear_picker",
        Guide {
            title: "Gear Picker",
            summary: "Compare the boosts on gear you can wear.",
            steps: &[
                "Choose a goal. Target a monster or type its race for race damage.",
                "Open your bank in the game to include its contents.",
                "Press Equip to put on one item from your inventory.",
            ],
            note: Some("Stored gear stays where it is. How damage boosts combine is unconfirmed."),
        },
    ),
    (
        "beastquest_sense",
        Guide {
            title: "Beast Sense",
            summary: "How the run is going, what just happened and what your quests still need.",
            steps: &[
                "Start a script. Gold, experience, kills and drops count from the start of that run.",
                "Pick a filter above the timeline to see only drops, kills, quests and so on.",
                "Save writes the run to a file, with names left out.",
            ],
            note: Some("Looking sends nothing to the game. A number the game has not said reads unknown."),
        },
    ),
    (
        "grimlite_cosmetics",
        Guide {
            title: "Cosmetics",
            summary: "Changes how your character looks on your own screen only.",
            steps: &[
                "Pick a change and press Set.",
                "Only your screen changes. Other players still see you as before.",
            ],
            note: None,
        },
    ),
    (
        "drop_filter_window",
        Guide {
            title: "Drop filter",
            summary: "Decides which drops every tab keeps and which it turns down.",
            steps: &[
                "Write one rule per line under Keep or Reject: an item name, a name with * wildcards, #item ID, or a [Category].",
                "Keep wins when a drop matches both lists.",
                "Press Save. Every tab uses the new lists at once.",
            ],
            note: None,
        },
    ),
    (
        "grimlite_packet_logger",
        Guide {
            title: "Packet Log",
            summary: "Shows the messages passing between the game and the server. For experienced players.",
            steps: &[
                "Tick what to record: messages you send, messages you receive, or both.",
                "Use the filter to find one kind of message.",
            ],
            note: Some(
                "Reading messages is safe. Sending or changing them is what gets accounts flagged.",
            ),
        },
    ),
    (
        "grimlite_packet_spammer",
        Guide {
            title: "Packet Sender",
            summary: "Sends game messages yourself, once or on a repeating timer. For experienced players.",
            steps: &[
                "Paste a message and press Send Once.",
                "Or press + Add to Queue to send a list of messages on a timer.",
            ],
            note: Some(
                "High risk: the server can tell when a message could not come from the game.",
            ),
        },
    ),
    (
        "grimlite_packet_tamperer",
        Guide {
            title: "Packet Editor",
            summary: "Blocks or changes messages as they pass through. For experienced players.",
            steps: &[
                "Press + Add to make a rule: what to match and what to do with it.",
                "Turn rules on and off with their switches.",
            ],
            note: Some("High risk: a changed message can disconnect you or flag the account."),
        },
    ),
    (
        "grimlite_plugin_manager",
        Guide {
            title: "Plugins",
            summary: "Plugins are small add-on scripts that give BeastQuest extra tools.",
            steps: &[
                "Press Browse & Load to pick a plugin file. It is copied to the folder and started.",
                "UI shows or hides a plugin's own window.",
                "Refresh picks up plugins you copied into the folder yourself.",
            ],
            note: Some(
                "Only add plugins from people you trust. A plugin can do anything a script can.",
            ),
        },
    ),
    (
        "grimlite_options",
        Guide {
            title: "Game Options",
            summary: "Tweaks for how the game plays, looks and performs.",
            steps: &[
                "Tick an option to turn it on. Most take effect at once.",
                "Hover any option to see what it does.",
            ],
            note: None,
        },
    ),
    (
        "beastquest_performance",
        Guide {
            title: "Performance",
            summary: "How much memory and power BeastQuest uses, and the settings that control it.",
            steps: &[
                "Lag Killer presets set everything at once: Low saves the most, Best looks the best.",
                "FPS cap and render scale trade smoothness and sharpness for less work.",
                "Slow down in background keeps the game light while you use other apps.",
                "Restart Game gives memory back if the warning appears.",
            ],
            note: None,
        },
    ),
    (
        "beastquest_privacy",
        Guide {
            title: "Proxy",
            summary: "Sends the game's traffic through a SOCKS5 proxy instead of your own connection.",
            steps: &[
                "Paste the proxy address your VPN provider gives you.",
                "Press Save, then restart BeastQuest.",
                "Turn Off removes it; the next start connects directly.",
            ],
            note: Some(
                "If the proxy stops working, BeastQuest blocks traffic rather than connect without it.",
            ),
        },
    ),
    (
        "beastquest_ai_control",
        Guide {
            title: "AI Control",
            summary: this_computer!("Lets AI agents and script helpers on ", " drive BeastQuest."),
            steps: &[
                "Turn it on to allow connections from this computer only.",
                "Risky actions (shops, buying, selling, raw messages) need their own switch.",
                "Turn it off to cut every connection at once.",
            ],
            note: Some(this_computer!("Nothing outside ", " can connect. No command ever takes a password.")),
        },
    ),
    (
        "grimlite_account_manager",
        Guide {
            title: "Accounts",
            summary: "Save your logins, then fill the login form or sign in with one click.",
            steps: &[
                "Press Add Account and type its name and password, or Import from Form.",
                "Fill puts the selected login into the game's form. Login signs in with it.",
                "Tick several accounts and press Launch to open a tab for each one.",
            ],
            note: Some(
                this_computer!("Saved passwords are only lightly protected on ", ". Typing yours each time is safer."),
            ),
        },
    ),
];

fn open_guide_id() -> Id {
    Id::new("beastquest_open_guide")
}

/// Whether a tool's short guide is open (the hands-on course ticks on it).
pub fn guide_open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<&'static str>(open_guide_id())).is_some()
}

/// The ? button for window `id` (nothing when it has no guide).
pub fn button(ui: &mut Ui, id: &str) {
    let Some(guide) = guide_for(id) else {
        return;
    };
    let open = ui
        .ctx()
        .data(|d| d.get_temp::<&'static str>(open_guide_id()))
        .is_some_and(|t| t == guide.title);
    if icons::icon_toggle(ui, Icon::Help, open, "What is this? A short guide").clicked() {
        let next = (!open).then_some(guide.title);
        ui.ctx().data_mut(|d| match next {
            Some(title) => {
                d.insert_temp(open_guide_id(), title);
            }
            None => d.remove::<&'static str>(open_guide_id()),
        });
    }
}

/// Draws the open guide, if any. Call once per pass after the tools.
pub fn show(ctx: &Context) {
    let Some(title) = ctx.data(|d| d.get_temp::<&'static str>(open_guide_id())) else {
        return;
    };
    let Some(guide) = GUIDES
        .iter()
        .map(|(_, g)| g)
        .find(|g| g.title == title)
        .or_else(|| guide_for("beastquest_tips").filter(|g| g.title == title))
    else {
        return;
    };
    let mut open = true;
    egui::Window::new("guide")
        .id(Id::new("beastquest_guide_window"))
        .title_bar(false)
        .frame(theme::window_frame(ctx))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .resizable(false)
        .collapsible(false)
        .fixed_size([420.0, 0.0])
        .show(ctx, |ui| {
            let spacing = ui.spacing().item_spacing;
            ui.spacing_mut().item_spacing.y = 0.0;
            theme::window_header(ui, guide.title, None, None, Some(&mut open));
            egui::Frame::NONE
                .inner_margin(Space::WINDOW_PAD)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = spacing;
                    guide_body(ui, guide);
                    ui.add_space(Space::SM);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::primary_button(ui, "Got it", [92.0, Space::CONTROL_H]).clicked() {
                            open = false;
                        }
                    });
                });
        });
    if !open {
        ctx.data_mut(|d| d.remove::<&'static str>(open_guide_id()));
    }
}

fn guide_body(ui: &mut Ui, guide: &Guide) {
    ui.label(
        RichText::new(guide.summary)
            .size(Type::BODY)
            .color(Palette::TEXT_TITLE),
    );
    ui.add_space(Space::XS);
    for (i, step) in guide.steps.iter().enumerate() {
        ui.horizontal_top(|ui| {
            ui.label(
                RichText::new(STEP_NUMBERS[i.min(STEP_NUMBERS.len() - 1)])
                    .color(Palette::ACCENT_BRAND)
                    .strong(),
            );
            ui.add(egui::Label::new(RichText::new(*step).color(Palette::TEXT_PRIMARY)).wrap());
        });
    }
    if let Some(note) = guide.note {
        ui.add_space(Space::XS);
        ui.label(
            RichText::new(note)
                .size(Type::CAPTION)
                .color(Palette::TEXT_MUTED),
        );
    }
    if let Some(credit) = credit(guide) {
        ui.add_space(Space::XS);
        ui.label(
            RichText::new(credit)
                .size(Type::CAPTION)
                .color(Palette::TEXT_MUTED),
        );
    }
}

/// Where a tool's facts come from, for the one tool that shows the wiki's.
fn credit(guide: &Guide) -> Option<&'static str> {
    (guide.title == "AIO Beast").then_some(WIKI_CREDIT)
}

const STEP_NUMBERS: [&str; 6] = ["1.", "2.", "3.", "4.", "5.", "6."];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_aio_beast_guide_credits_the_wiki() {
        let credited: Vec<_> = GUIDES
            .iter()
            .filter(|(_, g)| credit(g).is_some())
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(credited, ["beastquest_aio"]);
    }

    /// Owner rules for every word a user reads: no em dashes, never the old project names.
    #[test]
    fn guides_use_plain_words() {
        for (id, g) in GUIDES {
            let mut text = vec![g.title, g.summary];
            text.extend(g.steps.iter().copied());
            text.extend(g.note);
            for t in text {
                assert!(!t.contains('\u{2014}'), "{id}: em dash in {t:?}");
                let lower = t.to_ascii_lowercase();
                assert!(
                    !lower.contains("grimoire") && !lower.contains("grimlite"),
                    "{id}: {t:?}"
                );
            }
            assert!(g.steps.len() <= STEP_NUMBERS.len(), "{id}: too many steps");
        }
    }

    #[test]
    fn every_sidebar_tool_has_a_guide() {
        for spec in crate::shell::TOOLS {
            assert!(
                guide_for(spec.window_id).is_some(),
                "{} has no guide",
                spec.label
            );
        }
    }
}
