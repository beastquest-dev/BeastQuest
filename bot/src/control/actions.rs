//! Actions shared by the app's windows and the control commands, so a button and a command run
//! the same code (Fast Travel, the Loader window).

use crate::Bot;
use crate::host::FlashArg;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Where a travel goes: the map (with a room when private), the cell and the pad, each
/// defaulted the way Fast Travel does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TravelTarget {
    pub map: String,
    pub cell: String,
    pub pad: String,
    /// The game needs a jump to `m22, Left` before joining Tercessuinotlim from another map.
    pub tercess_jump: bool,
}

/// Fast Travel's rules: empty cell is `Enter`, empty pad is `Spawn`, a private room number is
/// added when `private_room` is given and the map names no room.
pub fn travel_target(
    map: &str,
    cell: &str,
    pad: &str,
    private_room: Option<u32>,
    current_map: &str,
) -> Option<TravelTarget> {
    let map_raw = map.trim();
    if map_raw.is_empty() {
        return None;
    }
    let cell = if cell.trim().is_empty() { "Enter" } else { cell.trim() };
    let pad = if pad.trim().is_empty() { "Spawn" } else { pad.trim() };
    let target_map = match private_room {
        Some(n) if !map_raw.contains('-') => format!("{map_raw}-{}", n.clamp(1, 999_999)),
        _ => map_raw.to_string(),
    };
    let base_map = map_raw.split('-').next().unwrap_or(map_raw);
    Some(TravelTarget {
        map: target_map,
        cell: cell.to_string(),
        pad: pad.to_string(),
        tercess_jump: base_map.eq_ignore_ascii_case("tercessuinotlim")
            && !current_map.eq_ignore_ascii_case("tercessuinotlim"),
    })
}

/// Runs a travel on a background thread (Fast Travel's button).
pub fn spawn_travel(bot: &Arc<Bot>, target: TravelTarget) {
    let bot = Arc::clone(bot);
    let _ = std::thread::Builder::new()
        .name("grimlite-travel".into())
        .spawn(move || {
            let Some(flash) = bot.flash() else {
                return;
            };
            if target.tercess_jump {
                let _ = flash.call_bool("moveToCell", &[FlashArg::from("m22"), FlashArg::from("Left")]);
                std::thread::sleep(Duration::from_millis(250));
            }
            let _ = flash.call_bool(
                "joinMap",
                &[
                    FlashArg::from(target.map.as_str()),
                    FlashArg::from(target.cell.as_str()),
                    FlashArg::from(target.pad.as_str()),
                ],
            );
        });
}

/// Opens a shop by ID on the action worker (the Loader window's Shop). A blocked shop is refused
/// here with its reason, before anything is queued (the guard would refuse it later anyway).
pub fn spawn_load_shop(bot: &Arc<Bot>, id: i32) -> Result<(), String> {
    super::guard::check_flash_call("loadShop", &[FlashArg::from(id)]).inspect_err(|why| {
        super::guard::report_refusal(&bot.logs, why);
    })?;
    bot.spawn_flash_action("loadShop", vec![FlashArg::from(id)]);
    Ok(())
}

/// Opens a hair shop by ID (the Loader window's Hair Shop).
pub fn spawn_load_hair_shop(bot: &Arc<Bot>, id: i32) {
    bot.spawn_flash_action(
        "callGameFunction",
        vec![FlashArg::from("world.sendLoadHairShopRequest"), FlashArg::from(id)],
    );
}

/// Opens quest windows on a background thread (the Loader window's Quest).
pub fn spawn_load_quests(bot: &Arc<Bot>, ids: Vec<i32>) {
    let bot = Arc::clone(bot);
    let _ = std::thread::Builder::new()
        .name("grimlite-load-quests".into())
        .spawn(move || load_quests(&bot, &ids, None));
}

/// Opens quest windows on a worker. A single explicit request has no pacing delay.
pub fn load_quests(bot: &Bot, ids: &[i32], run: Option<&AtomicBool>) {
    load_quest_requests(bot, ids, run, false);
}

pub(super) fn load_quest_requests(bot: &Bot, ids: &[i32], run: Option<&AtomicBool>, script: bool) {
    let Some(flash) = bot.flash() else { return };
    let active = AtomicBool::new(true);
    let run = run.unwrap_or(&active);
    for &id in ids {
        if !run.load(Ordering::Acquire) {
            break;
        }
        if ids.len() > 1 || script {
            bot.quest_coordinator.load_quest(&flash, id, run);
        } else {
            let _ = flash.call_bool("loadQuest", &[FlashArg::from(id)]);
        }
    }
}

/// Moves the named inventory items to the bank (the same choice of items as a `.gbot`'s
/// banking), stopping between items once `run` is cleared.
pub fn bank_items(bot: &Bot, items: &[String], run: &AtomicBool) {
    let Some(flash) = bot.flash() else { return };
    let inventory = flash
        .call_json::<Vec<serde_json::Value>>("getGameObject", &[FlashArg::from("world.myAvatar.items")])
        .unwrap_or_default();
    for name in crate::commands::item::filter_bankable_items(&inventory, items) {
        if !run.load(Ordering::Acquire) {
            return;
        }
        let _ = flash.call_bool("transferToBank", &[FlashArg::from(name.as_str())]);
        sleep_while_running(run, Duration::from_millis(100));
    }
}

/// Sleeps up to `total`, waking every 10 ms to check `run`.
/// A quest turn-in with the game's special flag (`tryQuestComplete(id, item, true, qty)`), in
/// the engine's own order: wait out a map load (up to 5 s), take the quest lock, check the game
/// says the quest can be completed, send, then wait the server's 1.1 s turn-in cooldown.
/// Answers whether the turn-in was sent. A stop ends every wait.
pub fn complete_quest_special(
    bot: &Bot,
    flash: &crate::flash::Flash,
    run: &AtomicBool,
    id: i32,
    item_id: i32,
    qty: i32,
) -> bool {
    if id <= 0 {
        return false;
    }
    let loaded_by = Instant::now() + Duration::from_secs(5);
    while flash.call_bool("isMapLoading", &[]).unwrap_or(false) {
        if Instant::now() >= loaded_by || !run.load(Ordering::Acquire) {
            return false;
        }
        sleep_while_running(run, Duration::from_millis(150));
    }
    let Some(_lock) = bot.quest_coordinator.acquire_complete(run) else {
        return false;
    };
    if !crate::commands::quest::is_ready_for_quest_ops(bot, flash, run)
        || !flash.call_bool("canCompleteQuest", &[FlashArg::from(id)]).unwrap_or(false)
        // Asked last: the checks above wait on the game, and the call may have ended meanwhile.
        || !run.load(Ordering::Acquire)
    {
        return false;
    }
    let _ = flash.call_bool(
        "completeQuest",
        &[FlashArg::from(id), FlashArg::from(item_id), FlashArg::from(qty.max(1)), FlashArg::from(true)],
    );
    sleep_while_running(run, Duration::from_millis(1100));
    true
}

pub fn sleep_while_running(run: &AtomicBool, total: Duration) {
    let end = Instant::now() + total;
    while run.load(Ordering::Acquire) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn travel_targets_follow_fast_travel_rules() {
        let t = travel_target("battleon", "", "", Some(12345), "yulgar").unwrap();
        assert_eq!((t.map.as_str(), t.cell.as_str(), t.pad.as_str()), ("battleon-12345", "Enter", "Spawn"));
        assert!(!t.tercess_jump);
        let t = travel_target("battleon-7", "r2", "Left", Some(12345), "").unwrap();
        assert_eq!(t.map, "battleon-7");
        assert!(travel_target("tercessuinotlim", "", "", None, "battleon").unwrap().tercess_jump);
        assert!(!travel_target("tercessuinotlim", "", "", None, "Tercessuinotlim").unwrap().tercess_jump);
        assert!(travel_target("  ", "", "", None, "").is_none());
    }
}
