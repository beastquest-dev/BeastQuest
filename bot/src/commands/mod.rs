//! Modular Grimlite-Li command executors mirroring `Grimoire/Botting/Commands/`.

mod chain_shop;
pub mod combat;
pub mod item;
pub mod map;
pub mod misc;
pub(crate) mod packet_spam;
pub mod quest;
pub mod statements;
#[cfg(test)]
mod step_tests;

use crate::Bot;
use crate::flash::Flash;
use crate::gbot::{BotCommand, BotConfig};
use crate::host::FlashArg;
use crate::runner::{BotCallFrame, BotVars};
use crate::script_library::gate::RunGrant;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration};

/// Shared execution context passed to every command handler (eliminates parameter sprawl).
pub struct CommandContext<'a> {
    pub bot: &'a Bot,
    pub flash: &'a Flash,
    pub config: &'a mut BotConfig,
    pub idx: usize,
    pub vars: &'a mut BotVars,
    pub skill_cursor: &'a mut usize,
    pub active_skill_set: &'a mut String,
    pub call_stack: &'a mut Vec<BotCallFrame>,
    /// What the script being run may do. `None` outside a run, where no script can be started.
    pub grant: Option<&'a mut Arc<RunGrant>>,
    pub current_bot_dir: &'a mut Option<PathBuf>,
    pub running: &'a AtomicBool,
    pub username: String,
}

impl<'a> CommandContext<'a> {
    pub fn resolve(&self, input: &str) -> String {
        self.vars.resolve(input, &self.username)
    }

    /// `resolve` for an item or monster name: the game writes straight quotes.
    pub fn resolve_name(&self, input: &str) -> String {
        crate::gbot::straight_quotes(&self.resolve(input)).into_owned()
    }

    /// Where to look for the part this step of a quest chain is after, as the game says it.
    pub fn part_is_temp(&self, item: &str, guess: bool) -> bool {
        let plan = self.bot.runner.plan();
        match plan.as_ref().and_then(|p| p.entry(self.idx)) {
            Some(e) if e.quest > 0 && crate::gbot::same_name(&e.item, item) => {
                self.bot.state.quest_part_is_temp(e.quest, item, guess)
            }
            _ => guess,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Returns `true` while the bot is running, logged in, alive, and not pending an AFK action.
    /// Long-running combat loops use this so death, logout, or AFK immediately returns control
    /// to the runner loop instead of stalling inside a command.
    pub fn is_alive_and_logged_in(&self) -> bool {
        if !self.is_running() || !self.bot.is_logged_in() {
            return false;
        }
        let alive = self.bot.read_player(|p| p.max_hp <= 0 || (p.alive && p.hp > 0));
        if !alive {
            return false;
        }
        if ((self.config.auto_relogin && self.config.auto_relogin_any)
            || self.config.restart_on_afk)
            && self.bot.state.is_afk()
        {
            return false;
        }
        while self.is_running() && self.bot.runner.is_paused() {
            crate::clock::sleep(Duration::from_millis(100));
        }
        self.is_running()
    }

    pub fn sleep(&self, ms: u64) {
        sleep_interruptible(ms, self.running);
        while self.is_running() && self.bot.runner.is_paused() {
            crate::clock::sleep(Duration::from_millis(100));
        }
    }

    pub fn handle_drops(&self) {
        handle_drops(self.bot, self.config);
    }

    /// Polls `pred` every `interval_ms` until it returns `true`, `timeout_ms` elapses, or bot stops.
    pub fn wait_until(&self, timeout_ms: u64, interval_ms: u64, mut pred: impl FnMut() -> bool) -> bool {
        let start = crate::clock::now();
        let timeout = Duration::from_millis(timeout_ms);
        while self.is_running() {
            if pred() {
                return true;
            }
            if crate::clock::since(start) >= timeout {
                return false;
            }
            self.sleep(interval_ms.max(25));
        }
        false
    }

    /// AQW `intState == 2` means the player is currently in combat.
    pub fn is_in_combat(&self) -> bool {
        self.bot.read_player(|p| p.state == 2)
    }

    /// Exits combat by jumping to the current cell (mirrors Grimlite-Li `Player.ExitCombat` / `refreshCell`).
    pub fn exit_combat_in_place(&self, post_delay_ms: u64) {
        if !self.is_in_combat() {
            return;
        }
        let _ = self.flash.call_bool("cancelTarget", &[]);
        let snap = self.bot.player_snapshot();
        let cell = if snap.cell.is_empty() { "Enter" } else { snap.cell.as_str() };
        let pad = if snap.pad.is_empty() { "Spawn" } else { snap.pad.as_str() };
        let _ = self
            .flash
            .call_bool("moveToCell", &[FlashArg::from(cell), FlashArg::from(pad)]);
        self.wait_until(3000, 150, || !self.is_in_combat());
        if post_delay_ms > 0 {
            self.sleep(post_delay_ms);
        }
    }

    /// Exits combat by going back to the map's entrance (used before joining a map).
    pub fn exit_combat_to_entrance(&self, post_delay_ms: u64) {
        if !self.is_in_combat() {
            return;
        }
        let _ = self.flash.call_bool("cancelTarget", &[]);
        let _ = self
            .flash
            .call_bool("moveToCell", &[FlashArg::from(way_out(self.bot).as_str()), FlashArg::from("Spawn")]);
        self.wait_until(3000, 150, || !self.is_in_combat());
        if post_delay_ms > 0 {
            self.sleep(post_delay_ms);
        }
    }
}

/// The room to jump to so a fight ends: the entrance, or the room the character is in on a map
/// without one. Never "Blank": the server does not take that jump, so the monster goes on
/// hitting and every trip is refused (live, 20261226: forest, bonecastle and bludrut).
pub(crate) fn way_out(bot: &Bot) -> String {
    let cells = bot.state.map_cells.read();
    let here = bot.read_player(|p| p.cell.clone());
    let no_entrance = !cells.is_empty() && !cells.iter().any(|c| c.trim().eq_ignore_ascii_case("Enter"));
    if no_entrance && !here.is_empty() && !here.eq_ignore_ascii_case("Blank") { here } else { "Enter".into() }
}

pub fn sleep_interruptible(ms: u64, running: &AtomicBool) {
    let mut slept = 0u64;
    while slept < ms && running.load(Ordering::Acquire) {
        let step = (ms - slept).min(50);
        crate::clock::sleep(Duration::from_millis(step));
        slept += step;
    }
}

enum DropAction {
    Pickup { packet: String },
    Reject { id: i32, name: String },
}

/// Whether a hunt step of the script goes on until this item is in the bag. Its Drops list may
/// leave the item out; without the pick-up that step would never end.
fn hunted_by_a_step(config: &BotConfig, name: &str) -> bool {
    config.commands.iter().any(|cmd| match cmd {
        BotCommand::KillFor { item_name, is_temp: false, quest_id: 0, .. }
        | BotCommand::ShortHunt { item_name, is_temp: false, .. } => {
            item_name.split(',').any(|item| crate::gbot::same_name(item.trim(), name))
        }
        _ => false,
    })
}

fn plan_drops(bot: &Bot, config: &BotConfig) -> Vec<DropAction> {
    // A drop filter in force does all drop handling, paced; the older options stand aside.
    if bot.drop_governor.is_active() {
        return Vec::new();
    }
    if !config.enable_pickup
        && !config.enable_pickup_all
        && !config.enable_pickup_ac_tagged
        && !config.enable_rejection
    {
        return Vec::new();
    }
    let room_id = bot.state.room_id();
    let mut wanted = Vec::new();
    let mut actions: Vec<DropAction> = bot
        .state
        .drop_list()
        .into_iter()
        .filter_map(|drop| {
            let in_whitelist = config
                .drops
                .iter()
                .any(|d| crate::gbot::same_name(d, &drop.name))
                || hunted_by_a_step(config, &drop.name);
            let want_pickup = config.enable_pickup_all
                || (config.enable_pickup_ac_tagged && drop.is_ac)
                || (config.enable_pickup && in_whitelist);
            if want_pickup {
                // Left waiting while it does not fit; a temp item takes no bag slot.
                if drop.temp || crate::engine::world::has_room_for(&bot.state, &drop.name) {
                    wanted.push(drop.id);
                }
                None
            } else if config.enable_rejection && !in_whitelist {
                Some(DropAction::Reject {
                    id: drop.id,
                    name: drop.name,
                })
            } else {
                None
            }
        })
        .collect();
    wanted.sort_unstable();
    let waiting: Vec<i32> = bot.state.drop_list().iter().map(|d| d.id).collect();
    if !wanted.is_empty()
        && let Some(id) = bot.drop_governor.ask(&wanted, &waiting, crate::drop_filter::bag(bot), crate::drop_filter::file_delay(bot), crate::clock::now())
    {
        actions.push(DropAction::Pickup {
            packet: format!("%xt%zm%getDrop%{room_id}%{id}%"),
        });
    }
    actions
}

fn apply_drops(bot: &Bot, actions: Vec<DropAction>) {
    for action in actions {
        match action {
            DropAction::Pickup { packet } => {
                let _ = bot.capture.send_to_server(&packet);
            }
            DropAction::Reject { id, name } => {
                bot.state.remove_drop(id);
                if let Some(flash) = bot.flash() {
                    let _ = flash.call_bool(
                        "rejectDrop",
                        &[FlashArg::from(name.as_str()), FlashArg::from(id.to_string())],
                    );
                }
            }
        }
    }
}

/// Runs drop pickup/rejection against the runner's live config without cloning `BotConfig`.
/// The config read lock is only held while planning packets, never across Flash calls.
pub fn handle_drops_with_runner(bot: &Bot) {
    let actions = bot.runner.with_config(|cfg| plan_drops(bot, cfg));
    apply_drops(bot, actions);
}

pub fn handle_drops(bot: &Bot, config: &BotConfig) {
    let actions = plan_drops(bot, config);
    apply_drops(bot, actions);
}

/// Dispatches a `BotCommand` to its category module and returns the next command index.
pub fn execute_command(ctx: &mut CommandContext<'_>, cmd: &BotCommand) -> usize {
    match cmd {
        // Combat
        BotCommand::Kill { .. }
        | BotCommand::KillFor { .. }
        | BotCommand::ShortHunt { .. }
        | BotCommand::QuestHunt { .. }
        | BotCommand::Attack { .. }
        | BotCommand::UseSkill { .. }
        | BotCommand::UseSkillSafe { .. }
        | BotCommand::CancelAutoAttack
        | BotCommand::SkillSet { .. }
        | BotCommand::Rest { .. }
        | BotCommand::CancelTarget => combat::execute(ctx, cmd),

        // Map
        BotCommand::Join { .. }
        | BotCommand::JoinRoom { .. }
        | BotCommand::MoveToCell { .. }
        | BotCommand::Walk { .. }
        | BotCommand::SetSpawn
        | BotCommand::Yulgar => map::execute(ctx, cmd),

        // Item
        BotCommand::ChainAct { .. } => chain_shop::execute(ctx, cmd),
        BotCommand::GetDrop { .. }
        | BotCommand::LoadShop { .. }
        | BotCommand::Buy { .. }
        | BotCommand::Sell { .. }
        | BotCommand::Equip { .. }
        | BotCommand::BankTransfer { .. }
        | BotCommand::MapItem { .. }
        | BotCommand::Whitelist { .. } => item::execute(ctx, cmd),

        // Quest
        BotCommand::AcceptQuest { .. }
        | BotCommand::CompleteQuest { .. }
        | BotCommand::AddQuestList { .. }
        | BotCommand::RemoveQuestList { .. }
        | BotCommand::AcceptQuestVar { .. }
        | BotCommand::CompleteQuestVar { .. } => quest::execute(ctx, cmd),

        // Conditional Statements
        BotCommand::Statement {
            kind,
            value1,
            value2,
        } => {
            let v1 = ctx.resolve(value1);
            let v2 = ctx.resolve(value2);
            if statements::evaluate(ctx, kind, &v1, &v2) {
                ctx.idx + 1
            } else {
                ctx.idx + 2
            }
        }

        // Misc & fallback
        _ => misc::execute(ctx, cmd),
    }
}
