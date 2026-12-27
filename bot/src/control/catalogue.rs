//! The one command catalogue. The control server dispatches by it, `beastquest-cli commands`
//! prints it, and the MCP server lists it. Section 10 of `docs/CONTROL-PROTOCOL.md` is a copy.

use super::caps::Cap;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunsOn {
    /// On a control worker thread, against the tab's `Bot` (like a Lua plugin worker).
    Engine,
    /// On the app's main thread, through an event with a reply channel.
    App,
    /// By the control server itself (catalogue, tabs, events, stop).
    Server,
}

impl RunsOn {
    pub fn as_str(self) -> &'static str {
        match self {
            RunsOn::Engine => "engine",
            RunsOn::App => "app",
            RunsOn::Server => "server",
        }
    }
}

/// What a command can touch. A launched script helper is pinned to one tab's game, so it may run
/// only `Tab` and `Session` commands; everything else, and any command not yet classified, is
/// refused to it (`exec::authorize`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Not decided. Refused to helpers; a test fails while any command is left here.
    Unclassified,
    /// Reads or acts on one tab's game only (the pinned tab for a helper).
    Tab,
    /// About the connection itself: the catalogue, its event subscriptions, its own stop.
    Session,
    /// Starts, loads, pauses, stops, approves or schedules a run, or loads code into the app.
    Run,
    /// Reaches past one tab's game: the whole window, other tabs, the owner's settings or files.
    Outside,
}

impl Reach {
    pub fn as_str(self) -> &'static str {
        match self {
            Reach::Unclassified => "unclassified",
            Reach::Tab => "tab",
            Reach::Session => "session",
            Reach::Run => "run",
            Reach::Outside => "outside",
        }
    }

    /// Whether a launched script helper may send the command (on its own tab only).
    pub fn helper_allowed(self) -> bool {
        matches!(self, Reach::Tab | Reach::Session)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ParamSpec {
    pub name: &'static str,
    /// `string`, `int`, `bool`, `object`, `string[]`, `int[]`, `any[]`.
    pub ty: &'static str,
    pub required: bool,
    pub description: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    /// Where the same action is in the app.
    pub location: &'static str,
    pub description: &'static str,
    pub params: &'static [ParamSpec],
    pub mutates: bool,
    pub capability: Cap,
    pub runs_on: RunsOn,
    /// Answers only when the action is done (a fight, a map join, a wait).
    pub blocking: bool,
    pub default_timeout_ms: u64,
    /// What it can touch; decides what a launched script helper may send.
    pub reach: Reach,
}

impl CommandSpec {
    /// Sets [`Reach`]. Every row in [`CATALOGUE`] calls it; a row that does not stays
    /// `Unclassified`, which helpers are refused.
    const fn reach(mut self, reach: Reach) -> Self {
        self.reach = reach;
        self
    }

    pub fn risky(&self) -> bool {
        self.capability.is_risky()
    }

    pub fn param_names(&self) -> Vec<&'static str> {
        self.params.iter().map(|p| p.name).collect()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "label": self.label,
            "location": self.location,
            "description": self.description,
            "params": self.params.iter().map(|p| json!({
                "name": p.name,
                "type": p.ty,
                "required": p.required,
                "description": p.description,
            })).collect::<Vec<_>>(),
            "mutates": self.mutates,
            "risky": self.risky(),
            "capability": self.capability.as_str(),
            "runs_on": self.runs_on.as_str(),
            "blocking": self.blocking,
            "default_timeout_ms": self.default_timeout_ms,
            "reach": self.reach.as_str(),
            "script_helper": self.reach.helper_allowed(),
        })
    }
}

const fn p(name: &'static str, ty: &'static str, required: bool, description: &'static str) -> ParamSpec {
    ParamSpec {
        name,
        ty,
        required,
        description,
    }
}

const QUICK: u64 = 15_000;
const FIGHT: u64 = 300_000;

#[allow(clippy::too_many_arguments)]
const fn c(
    id: &'static str,
    label: &'static str,
    location: &'static str,
    description: &'static str,
    params: &'static [ParamSpec],
    mutates: bool,
    capability: Cap,
    runs_on: RunsOn,
    blocking: bool,
    default_timeout_ms: u64,
) -> CommandSpec {
    CommandSpec {
        id,
        label,
        location,
        description,
        params,
        mutates,
        capability,
        runs_on,
        blocking,
        default_timeout_ms,
        reach: Reach::Unclassified,
    }
}

use Cap::{Act, Bank, PacketSend, Plugins, Read, Script, Shop, Trade};
use RunsOn::{App, Engine, Server};

const KILL_PARAMS: &[ParamSpec] = &[
    p("monster", "string", true, "Monster name, or * for any"),
    p("item", "string", false, "Keep fighting until you hold this item"),
    p("qty", "int", false, "How many of the item (default 1)"),
    p("temp", "bool", false, "The item is a temporary (quest) item"),
];

pub static CATALOGUE: &[CommandSpec] = &[
    // Queries
    c("commands", "List commands", "beastquest-cli commands", "This catalogue.", &[], false, Read, Server, false, QUICK).reach(Reach::Session),
    c("state", "Read game state", "Top bar, Tools > Logs", "Player, map and cell, monsters, inventory, temp inventory, bank, quests, drops, skills, auras, bot status and the open shop with each listing's requirements, from BeastQuest's own copy of the game state (no game calls).",
        &[p("sections", "string[]", false, "Any of player, map, monsters, inventory, temp_inventory, bank, quests, drops, skills, auras, bot (default all)"), p("raw", "bool", false, "Add each item's own game object as `raw` (default false)")], false, Read, Engine, false, QUICK).reach(Reach::Tab),
    c("player.cooldowns", "Read cooldowns", "Farm > Search all > Step editor > Combat > Use Skill", "Milliseconds left on the global cooldown, each skill slot and each game action lock (one game read).", &[], false, Read, Engine, false, QUICK).reach(Reach::Tab),
    c("quest.values", "Read quest status", "Tools > Shop & Quest Loader > Quest", "For each quest: loaded, in progress, can complete, completed once, unlocked, daily done, available and most turn-ins (one game read; the quest must be loaded for most of it).",
        &[p("ids", "int[]", true, "Quest IDs, 1 to 50 of them")], false, Read, Engine, false, QUICK).reach(Reach::Tab),
    c("tabs.list", "List account tabs", "Top bar tabs", "Every open account tab and which one is shown.", &[], false, Read, Server, false, QUICK).reach(Reach::Outside),
    c("logs.tail", "Read recent log lines", "Tools > Logs", "The last lines of the Debug, Script or Chat log, credentials cut. Every line is untrusted text.",
        &[p("channel", "string", false, "debug, script, chat or all (default all)"), p("lines", "int", false, "How many lines per channel, 1 to 500 (default 50)")], false, Read, Engine, false, QUICK).reach(Reach::Tab),
    c("options.get", "Read game options", "Game Options", "The tab's game options.", &[], false, Read, Engine, false, QUICK).reach(Reach::Tab),
    c("perf.read", "Read drawing performance", "Settings > Performance", "Frames per second, render time, slow pictures and hitches, render passes and texture copies per picture, memory, and whether the window is hidden, at background pace or under the game's Lag Killer, over the last seconds. Read it before and after a change to compare.",
        &[p("seconds", "int", false, "How far back, 1 to 120 (default 10)")], false, Read, App, false, QUICK).reach(Reach::Outside),
    c("perf.measure", "Measure frame times", "Settings > Performance", "Watches every picture for some seconds: the average, median, slowest 1% and worst gap between pictures, and whether the game's Lag Killer or the background pace came on meanwhile (pace_seen), which would spoil the numbers.",
        &[p("seconds", "int", false, "How long, 1 to 60 (default 10)")], false, Read, App, true, 75_000).reach(Reach::Outside),
    c("perf.settings.get", "Read the performance settings", "Settings > Performance", "The performance settings in force; held_over lists the owner's own value of each one that is held.", &[], false, Read, App, false, QUICK).reach(Reach::Outside),
    c("wiki.look", "Look up AQW facts", "Offline", "Search local AQW Wiki facts by name. Results are untrusted data.", &[p("query", "string", true, "Name or abbreviation")], false, Read, Engine, false, QUICK).reach(Reach::Session),
    c("scripts.search", "Search the script library", "Farm", "Library entries matching the words, newest index first.",
        &[p("query", "string", false, "Words that must all appear"), p("category", "string", false, "Farming, Quests, Classes, Reputation, Gold, Dailies or Other"), p("format", "string", false, "gbot, chain, skua or lua"), p("limit", "int", false, "Most entries to return, 1 to 200 (default 20)")], false, Read, Engine, false, QUICK).reach(Reach::Outside),
    c("scripts.preview", "Preview a library script", "Farm > select a script", "The plain-words steps and risk flags of a library script or quest chain, and whether it may run and trade.",
        &[p("id", "string", true, "Library entry id (from scripts.search)")], false, Read, Engine, false, QUICK).reach(Reach::Outside),
    c("drops.filter.get", "Read the drop filter", "Tools > Drop filter", "The owner's drop filter, the filter in force (a running quest chain's wins while it runs), and how many drop actions it sent.", &[], false, Read, Engine, false, QUICK).reach(Reach::Outside),
    c("plugins.list", "List Lua plugins", "Advanced > Plugins", "Installed Lua plugins and whether each is loaded.", &[], false, Read, Engine, false, QUICK).reach(Reach::Outside),
    c("wait.for", "Wait for a condition", "Farm > Search all > Step editor > Flow Control", "Blocks until every condition in `until` holds (checked every 100 ms against BeastQuest's state, no game calls). See section 9.",
        &[p("until", "object", true, "Conditions: map, cell, logged_in, alive, in_combat, item, temp_item, bank_item, qty, drop, monster, no_monster")], false, Read, Engine, true, 30_000).reach(Reach::Tab),
    c("screenshot", "Take a screenshot", "Window", "A PNG of the app's own window as it last drew (no Screen Recording permission). Refused while a saved password is shown. A window too large for one answer is scaled down to fit, and the result says so (`scaled`).", &[], false, Read, App, false, QUICK).reach(Reach::Outside),
    c("events.subscribe", "Subscribe to events", "", "Start receiving the named events (`*` for all but packets).",
        &[p("events", "string[]", true, "Event names, or *"), p("tabs", "int[]", false, "Only these tabs (default every tab)")], false, Read, Server, false, QUICK).reach(Reach::Session),
    c("events.unsubscribe", "Unsubscribe from events", "", "Stop receiving the named events (all when none are named).",
        &[p("events", "string[]", false, "Event names (default all)")], false, Read, Server, false, QUICK).reach(Reach::Session),
    // Everyday actions
    c("bot.load", "Load a .gbot file or quest chain", "Farm > Search all > Step editor > Files & Help > Load", "Loads a .gbot or .bqchain into the step editor after the same risk check Farm runs. A .gbot that turns provoke_monsters on is loaded with it left off, and it does not change who is followed; the answer says so.",
        &[p("path", "string", true, "Absolute path of the .gbot or .bqchain file")], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("bot.start", "Start the bot", "Top bar > Run Bot", "Starts the loaded .gbot.", &[], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("bot.pause", "Pause or resume the bot", "Farm > Pause", "Pauses or resumes the running .gbot.",
        &[p("paused", "bool", true, "true to pause, false to resume")], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("bot.stop", "Stop the bot", "Top bar > Running", "Stops the running .gbot (and asks a running C# script to stop).", &[], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("aio.state", "AIO Beast: goals and progress", "Tools > AIO Beast", "What AIO Beast does now, why, what comes next, what it skipped, its measured rate, and the character's goals.",
        &[], false, Read, Engine, false, QUICK).reach(Reach::Tab),
    c("aio.goals.set", "AIO Beast: set the goals", "Tools > AIO Beast", "Replaces the character's whole goal list. Refused while AIO Beast runs. The AC limit and the choices that can't be undone are set only in the window and stay as they are.",
        &[p("goals", "any[]", true, "The goals, in order, such as {\"goal\":\"level\",\"level\":30} or {\"goal\":\"gold\",\"amount\":1000000}; \"paused\":true keeps one for later"), p("own_order", "bool", false, "true keeps this order, false lets AIO Beast pick it (default false)"), p("rank_classes", "bool", false, "Rank wanted classes to 10"), p("use_boosts", "bool", false, "Use boosts")], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("aio.start", "Start AIO Beast", "Tools > AIO Beast > Start", "Scans the character and plays its goals from the top, as normal bot runs. It plays level, gold, reputation, class and quest chain story goals. Class purchases, permitted bank moves and gold enhancements require risky actions. AC purchases also need the player's approval and limit.",
        &[], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("aio.stop", "Stop AIO Beast", "Tools > AIO Beast > Stop", "Stops AIO Beast and the run it started.", &[], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("scripts.run", "Run a library script", "Farm > Run", "Loads and starts a .gbot or quest chain from the library. An agent needs \"Allow risky actions\" for a script that shops, trades or uses the bank.",
        &[p("id", "string", true, "Library entry id")], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("script.stop", "Stop the C# script", "Top bar > Running", "Asks the script helper on the tab to stop and ends its blocking calls.",
        &[p("reason", "string", false, "Shown to the helper")], true, Act, Server, false, QUICK).reach(Reach::Session),
    c("session.relogin", "Log out and back in", "Accounts > Login", "Logs the tab out and back in on the character it last played, and waits until the map is loaded. It also works from the login screen and the server list. Refused while a bot or script runs, and when no character has played on the tab since the app started: then the owner has to log in.",
        &[p("server", "string", false, "Server name (default the one last played on)")], true, Act, Engine, true, 180_000).reach(Reach::Run),
    c("map.join", "Join a map", "Tools > Fast Travel", "Joins a map (a private room unless private is false or the map names a room) and waits until it loaded.",
        &[p("map", "string", true, "Map name, optionally map-room"), p("cell", "string", false, "Cell (default Enter)"), p("pad", "string", false, "Pad (default Spawn)"), p("private", "bool", false, "Join a private room (default true)")], true, Act, Engine, true, 60_000).reach(Reach::Tab),
    c("map.jump", "Jump to a cell", "Top bar > Cell and Pad", "Moves within the map. arrived reports reaching the cell. pad_exists reports whether the requested pad exists (true, false or null if unreadable). With auto_correct enabled, corrected names the fallback for a missing pad (Spawn, Center, Left, Right, Top, Bottom, Up, Down in order). Correction defaults to off.",
        &[p("cell", "string", true, "Cell"), p("pad", "string", false, "Pad (default Spawn)"), p("auto_correct", "bool", false, "Move to a pad the cell has when this one is missing")], true, Act, Engine, true, QUICK).reach(Reach::Tab),
    c("map.walk", "Walk to a point", "Farm > Search all > Step editor > Travel > Walk", "Walks to x, y in the current cell.",
        &[p("x", "int", true, "x"), p("y", "int", true, "y")], true, Act, Engine, true, QUICK).reach(Reach::Tab),
    c("combat.attack", "Target a monster", "Farm > Search all > Step editor > Combat > Attack", "Targets a monster in the current cell.",
        &[p("monster", "string", true, "Monster name, or * for any")], true, Act, Engine, false, QUICK).reach(Reach::Tab),
    c("combat.kill", "Kill a monster", "Farm > Search all > Step editor > Combat > Kill", "Kills a monster in the current cell once, or until you hold the item. Answers done: false with a reason when that did not happen.", KILL_PARAMS, true, Act, Engine, true, FIGHT).reach(Reach::Tab),
    c("combat.hunt", "Hunt a monster", "Farm > Search all > Step editor > Combat > Hunt", "Like combat.kill, moving to whichever cell has the monster. Answers the same way.", KILL_PARAMS, true, Act, Engine, true, FIGHT).reach(Reach::Tab),
    c("combat.skill", "Use a skill", "Farm > Search all > Step editor > Combat > Use Skill", "Uses skill 0 to 5 on the current target, targeting any monster in the cell when none is targeted.",
        &[p("index", "int", true, "Skill slot, 0 to 5"), p("force", "bool", false, "Use it even without a target"), p("wait", "bool", false, "Wait for the cooldown first")], true, Act, Engine, false, QUICK).reach(Reach::Tab),
    c("combat.rest", "Rest", "Farm > Search all > Step editor > Combat > Rest", "Leaves combat and rests; with full, waits until HP and MP are full.",
        &[p("full", "bool", false, "Wait for full HP and MP")], true, Act, Engine, true, 30_000).reach(Reach::Tab),
    c("combat.cancel_target", "Cancel target", "Farm > Search all > Step editor > Combat > Cancel Target", "Drops the target and leaves combat in place.", &[], true, Act, Engine, false, QUICK).reach(Reach::Tab),
    c("quest.load", "Open quests", "Tools > Shop & Quest Loader > Quest", "Opens 1 to 30 quests about two seconds apart. Returns ids and splits them into loaded and missing using the game's quest tree at reply time. A pending reply can still appear in missing.",
        &[p("ids", "int[]", true, "Quest IDs")], true, Act, Engine, true, 90_000).reach(Reach::Tab),
    c("quest.accept", "Accept a quest", "Farm > Search all > Step editor > Items & Quests > Accept", "Accepts a quest and waits for the server.",
        &[p("id", "int", true, "Quest ID")], true, Act, Engine, true, QUICK).reach(Reach::Tab),
    c("quest.complete", "Turn in a quest", "Farm > Search all > Step editor > Items & Quests > Complete", "Turns in a quest (with a reward choice) and waits for the server.",
        &[p("id", "int", true, "Quest ID"), p("item_id", "int", false, "Reward item ID to pick"), p("qty", "int", false, "How many turn-ins (default 1)"), p("special", "bool", false, "Send the game's special turn-in flag (default false)")], true, Act, Engine, true, 30_000).reach(Reach::Tab),
    c("drops.pickup", "Take a drop", "Drops", "Takes a waiting drop by name or ID.",
        &[p("name", "string", false, "Drop name"), p("id", "int", false, "Item ID")], true, Act, Engine, false, QUICK).reach(Reach::Tab),
    c("drops.reject", "Reject a drop", "Drops", "Turns down a waiting drop by name or ID.",
        &[p("name", "string", false, "Drop name"), p("id", "int", false, "Item ID")], true, Act, Engine, false, QUICK).reach(Reach::Tab),
    c("drops.script_filter", "Set the running script's drop list", "Drops", "Sets the drop rules of the script running on this tab, in force over the owner's drop filter until the script ends: keep wins over reject, and reject_others turns down everything not kept. Same rules and pacing as the drop filter. A list that would throw away every drop is refused with the reason, and so is any list while no script is running on the tab. Not saved.",
        &[p("keep", "string[]", false, "Rules for drops to take"), p("reject", "string[]", false, "Rules for drops to turn down"), p("reject_others", "bool", false, "Turn down every drop not kept (needs a keep rule)"), p("clear", "bool", false, "Remove the script's list")], true, Act, Engine, false, QUICK).reach(Reach::Tab),
    c("drops.filter.set", "Set the drop filter", "Tools > Drop filter", "Sets the owner's drop filter on every tab and saves it: keep wins over reject, and reject_others turns down everything not kept. Rules are item names, * wildcards, #item ID, [Category] or [AC]. Actions go one at a time with a gap and back off when the server says slow down. A filter that would throw away every drop is refused with the reason.",
        &[p("keep", "string[]", false, "Rules for drops to take"), p("reject", "string[]", false, "Rules for drops to turn down"), p("reject_others", "bool", false, "Turn down every drop not kept (needs a keep rule)"), p("clear", "bool", false, "Remove the filter")], true, Act, Engine, false, QUICK).reach(Reach::Outside),
    c("options.set", "Change game options", "Game Options", "Changes the named game options; others stay as they are. An agent can only turn provoke_monsters off.",
        &[p("infinite_range", "bool", false, ""), p("provoke_monsters", "bool", false, ""), p("enemy_magnet", "bool", false, ""), p("lag_killer", "bool", false, ""), p("hide_players", "bool", false, ""), p("disable_animations", "bool", false, ""), p("skip_cutscenes", "bool", false, ""), p("walk_speed_enabled", "bool", false, ""), p("walk_speed", "int", false, "1 to 99"), p("anti_counter", "bool", false, ""), p("fps", "int", false, "10 to 60")], true, Act, Engine, false, QUICK).reach(Reach::Tab),
    c("options.hold", "Hold game options", "Game Options", "Keeps the named game options at a value, whatever a bot sets, until options.release, the end of the run, this connection or the tab. The tab then shows the value it would have had. A change the owner makes by hand wins and ends the hold. provoke_monsters can only be held off.",
        &[p("infinite_range", "bool", false, ""), p("provoke_monsters", "bool", false, ""), p("enemy_magnet", "bool", false, ""), p("lag_killer", "bool", false, ""), p("hide_players", "bool", false, ""), p("disable_animations", "bool", false, ""), p("skip_cutscenes", "bool", false, ""), p("walk_speed_enabled", "bool", false, ""), p("walk_speed", "int", false, "1 to 99"), p("anti_counter", "bool", false, ""), p("fps", "int", false, "10 to 60")], true, Act, Engine, false, QUICK).reach(Reach::Outside),
    c("options.release", "Release held options", "Game Options", "Ends this connection's holds from options.hold and perf.settings.hold: the named ones, or all of them.",
        &[p("names", "string[]", false, "Option or performance setting names (default all)")], true, Act, Engine, false, QUICK).reach(Reach::Outside),
    c("perf.settings.hold", "Hold performance settings", "Settings > Performance", "Keeps the named performance settings at a value until options.release or the end of this connection. Nothing is saved, and a change the owner makes by hand wins. fps_cap and lag_preset are also held as game options on every open tab; those parts end with that tab's run.",
        &[p("render_scale", "string", false, "full, balanced (85%), fast (70%) or logical (one pixel per point)"), p("fps_cap", "int", false, "10 to 60"), p("slow_in_background", "bool", false, "Slow down while the window is not the active one"), p("memory_limit_mb", "int", false, "0 (off) or 512 to 65536"), p("warn_mb", "int", false, "0 (off) or 256 to 65536"), p("lag_preset", "string", false, "best, balanced or low: a render scale, animations and other players")], true, Act, App, false, QUICK).reach(Reach::Outside),
    c("window.show", "Bring the window forward", "Dock > BeastQuest", "Brings the app window back when it is minimized, hidden or behind others, so it draws again.", &[], true, Act, App, false, QUICK).reach(Reach::Outside),
    c("ui.open", "Open a panel", "Sidebar", "Opens one of the app's panels on the shown tab, the same as a click in the sidebar. An unknown name answers the list. Log in (the saved accounts) is not offered.",
        &[p("panel", "string", true, "A sidebar name such as farm, performance or game-options")], true, Act, App, false, QUICK).reach(Reach::Outside),
    c("plugins.unload", "Unload a Lua plugin", "Advanced > Plugins", "Stops a loaded Lua plugin.",
        &[p("id", "string", true, "Plugin id (from plugins.list)")], true, Act, Engine, false, QUICK).reach(Reach::Run),
    c("tabs.select", "Show an account tab", "Top bar tabs", "Switches the window to a tab.",
        &[p("tab", "int", true, "Tab id (from tabs.list)")], true, Act, App, false, QUICK).reach(Reach::Outside),
    c("help.show", "Show the tour, the course or the setup screen", "Sidebar > Help", "Opens the tour, the hands-on course (or one of its chapters) or the setup screen on the owner's screen, the same as Help in the sidebar. While a bot or script is running the owner is asked first (start now or wait), so it never interrupts one. Nothing is saved unless the owner changes it there.",
        &[p("what", "string", true, "tour, look, course, setup, or a course chapter id such as find-script")], false, Act, App, false, QUICK).reach(Reach::Outside),
    // Risky
    c("shop.load", "Open a shop by ID", "Tools > Shop & Quest Loader > Shop", "Opens a shop by its ID. Blocked shop IDs are always refused.",
        &[p("id", "int", true, "Shop ID")], true, Shop, Engine, true, QUICK).reach(Reach::Tab),
    c("shop.buy", "Buy an item", "Farm > Search all > Step editor > Items & Quests > Buy", "Buys from the open shop (opening shop_id first if given). With item_id (and shop_item_id) it buys that exact listing; IDs must be plain whole numbers from 1 up.",
        &[p("item", "string", true, "Item name"), p("qty", "int", false, "How many (default 1)"), p("shop_id", "int", false, "Shop to open first"), p("item_id", "int", false, "Buy the listing with this item ID"), p("shop_item_id", "int", false, "Buy this exact listing (needs item_id)")], true, Trade, Engine, true, 30_000).reach(Reach::Tab),
    c("shop.sell", "Sell an item", "Farm > Search all > Step editor > Items & Quests > Sell", "Sells exactly qty or refuses. Omit qty to sell the whole stack.",
        &[p("item", "string", true, "Item name"), p("qty", "int", false, "Exact quantity from 1 to 2147483647")], true, Trade, Engine, true, QUICK).reach(Reach::Tab),
    c("bank.deposit", "Move items to the bank", "Farm > Search all > Step editor > Items & Quests > Bank", "Moves inventory items to the bank.",
        &[p("items", "string[]", true, "Item names")], true, Bank, Engine, true, 60_000).reach(Reach::Tab),
    c("bank.withdraw", "Move items from the bank", "Farm > Search all > Step editor > Items & Quests > Bank", "Moves bank items to the inventory.",
        &[p("items", "string[]", true, "Item names")], true, Bank, Engine, true, 60_000).reach(Reach::Tab),
    c("packet.send", "Send a raw game message", "Advanced > Packet Sender", "Sends one raw game message to the server, or fakes one from the server to the game. One message per call; no chat. A `setAchievement` message to the server also lights the badge in the game window. An agent may not send aggroMon (provoke).",
        &[p("packet", "string", true, "The message, e.g. %xt%zm%...%"), p("to", "string", false, "server (default) or client")], true, PacketSend, Engine, false, QUICK).reach(Reach::Tab),
    c("plugins.load", "Load a Lua plugin", "Advanced > Plugins > Load", "Loads a Lua plugin file the owner approved (this exact file). A plugin can do anything the app can.",
        &[p("path", "string", true, "Absolute path of the .lua file")], true, Plugins, Engine, false, QUICK).reach(Reach::Run),
    // Script helper
    c("flash.call", "Call an allowed game function", "", "Calls one game function from the allowlist (protocol section 7) and returns its string result.",
        &[p("fn", "string", true, "Function name"), p("args", "any[]", false, "Arguments: strings, numbers, booleans or null")], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("player.afk_clear", "Clear AFK", "", "Tells the server you are back (the game's own AFK reset message).", &[], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("map.house", "Go to your house", "", "Joins your own house.", &[], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("player.pref", "Change a social setting", "", "Turns one social setting on or off: bGoto, bParty, bFriend, bDuel, bGuild or bWhisper.",
        &[p("key", "string", true, "bGoto, bParty, bFriend, bDuel, bGuild or bWhisper"), p("value", "bool", true, "On or off")], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("mail.list", "Ask for a mailbox page", "", "Asks the server for one page of your mailbox; the answer arrives as a packet.in event.",
        &[p("cursor", "int", false, "Page cursor from the last answer (default 0)")], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("mail.claim", "Claim a mail", "", "Claims the items of one mail in your mailbox.",
        &[p("id", "int", true, "Mail id (from a mail.list answer)")], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("quest.update_client", "Set a quest value in the game only", "", "Tells this game window a quest slot holds a value. Nothing is sent to the server.",
        &[p("slot", "int", true, "Quest slot (iSlot)"), p("value", "int", true, "Value (iValue)")], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("chat.local", "Show a chat line in the game only", "", "Shows a line in this game window's chat. Nothing is sent to the server or other players.",
        &[p("channel", "string", true, "server, event, warning or guild"), p("text", "string", true, "The line, up to 500 characters, no % or ~"), p("from", "string", false, "Shown as the sender (default BeastQuest)")], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("options.lite", "Change the game's Lite settings", "", "Sets the game's own Lite settings by name (protocol section 7), and shows or hides monsters.",
        &[p("flags", "object", false, "Lite setting name to true or false"), p("hide_monsters", "bool", false, "Hide (true) or show (false) monsters")], true, Script, Engine, false, QUICK).reach(Reach::Tab),
    c("ui.message_box", "Ask the owner", "Farm", "Shows a question from the running script in the Farm window (never a system dialog) and waits for the owner's button. Plain text only, up to 1000 characters; control characters are removed. Give `buttons` (a fixed set) or `labels` (up to four names the script chose, cleaned, at most 32 characters each). A timeout, cancel, stop, closed tab or disconnect answers cancel. One open question per tab.",
        &[p("text", "string", true, "The question, plain text"), p("buttons", "string", false, "ok (default), ok_cancel, yes_no or yes_no_cancel"), p("labels", "string[]", false, "One to four button names instead of `buttons`; the answer carries the one clicked"), p("timeout_ms", "int", false, "How long to wait, 1000 to 300000 (default 60000)")], true, Script, Engine, true, 305_000).reach(Reach::Tab),
    c("ui.input", "Ask the owner for text", "Farm", "Shows a one-line text question from the running script in the Farm window (never a system dialog) and waits for what the owner types. The answer is never written to a log. A timeout, cancel, stop, closed tab or disconnect answers null. One open question per tab.",
        &[p("text", "string", true, "The question, plain text, up to 1000 characters"), p("default", "string", false, "What the field starts with"), p("numeric", "bool", false, "Digits only, one to nine of them (default false)"), p("timeout_ms", "int", false, "How long to wait, 1000 to 300000 (default 60000)")], true, Script, Engine, true, 305_000).reach(Reach::Tab),
];

pub fn find(id: &str) -> Option<&'static CommandSpec> {
    CATALOGUE.iter().find(|c| c.id == id)
}

/// The catalogue as `beastquest-cli commands --json` prints it.
pub fn catalogue_json() -> Value {
    json!({
        "protocol": super::protocol::PROTOCOL_VERSION,
        "commands": CATALOGUE.iter().map(CommandSpec::to_json).collect::<Vec<_>>(),
    })
}

/// The catalogue as a Markdown table (section 10 of the protocol document).
pub fn catalogue_markdown() -> String {
    let mut out = String::from(
        "| id | what it does | params | capability | blocking | script helper | where in the app |\n|---|---|---|---|---|---|---|\n",
    );
    for c in CATALOGUE {
        let params = if c.params.is_empty() {
            "none".to_string()
        } else {
            c.params
                .iter()
                .map(|p| format!("`{}`{} {}", p.name, if p.required { "" } else { "?" }, p.ty))
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} | {} |\n",
            c.id,
            c.description.replace('|', "/"),
            params,
            c.capability.as_str(),
            if c.blocking { "yes" } else { "no" },
            if c.reach.helper_allowed() { "yes" } else { "no" },
            if c.location.is_empty() { "(none)" } else { c.location },
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_and_risky_means_a_risky_capability() {
        let mut seen = HashSet::new();
        for c in CATALOGUE {
            assert!(seen.insert(c.id), "duplicate id {}", c.id);
            assert!(!c.label.is_empty() && !c.description.is_empty(), "{}", c.id);
            if c.risky() {
                assert!(c.mutates, "{} is risky but read-only", c.id);
            }
            let mut names = HashSet::new();
            for p in c.params {
                assert!(names.insert(p.name), "{} repeats param {}", c.id, p.name);
            }
        }
        for id in ["shop.load", "shop.buy", "shop.sell", "packet.send", "bank.deposit", "bank.withdraw"] {
            assert!(find(id).unwrap().risky(), "{id}");
        }
        assert!(find("login").is_none());
    }

    #[test]
    fn no_user_text_uses_an_em_dash_or_old_names() {
        for c in CATALOGUE {
            for text in [c.label, c.location, c.description]
                .into_iter()
                .chain(c.params.iter().map(|p| p.description))
            {
                assert!(!text.contains('\u{2014}'), "{}: {text}", c.id);
                let lower = text.to_lowercase();
                assert!(!lower.contains("grimoire") && !lower.contains("grimlite"), "{}: {text}", c.id);
            }
        }
    }
}

#[cfg(test)]
mod doc_tests {
    use super::*;

    const BEGIN: &str = "<!-- CATALOGUE:BEGIN -->\n";
    const END: &str = "<!-- CATALOGUE:END -->";

    /// `docs/CONTROL-PROTOCOL.md` section 10 is the catalogue. Run with
    /// `BEASTQUEST_WRITE_PROTOCOL_DOC=1` to rewrite it after changing the catalogue.
    #[test]
    fn protocol_doc_lists_the_catalogue() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/CONTROL-PROTOCOL.md");
        let doc = std::fs::read_to_string(&path).expect("protocol doc");
        let start = doc.find(BEGIN).expect("begin marker") + BEGIN.len();
        let end = doc.find(END).expect("end marker");
        let table = catalogue_markdown();
        if std::env::var_os("BEASTQUEST_WRITE_PROTOCOL_DOC").is_some() {
            let new = format!("{}{}{}", &doc[..start], table, &doc[end..]);
            std::fs::write(&path, new).expect("write doc");
            return;
        }
        assert_eq!(&doc[start..end], table, "run with BEASTQUEST_WRITE_PROTOCOL_DOC=1 to refresh the doc");
    }
}
