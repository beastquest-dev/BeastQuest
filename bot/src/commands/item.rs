//! Item, Shop, Bank, and Drop commands
//! (aligned with Grimlite-Li `Grimoire/Botting/Commands/Item/`).

use super::CommandContext;
use crate::bank;
use crate::engine::pace::ms;
use crate::gbot::{BoostEntry, BotCommand, BotConfig, WhitelistAction};
use crate::host::FlashArg;

pub fn execute(ctx: &mut CommandContext<'_>, cmd: &BotCommand) -> usize {
    match cmd {
        BotCommand::GetDrop { item_name } => {
            let name = ctx.resolve_name(item_name);
            let room_id = ctx.bot.state.room_id();
            let wanted: Vec<i32> = ctx
                .bot
                .state
                .drop_list()
                .into_iter()
                .filter(|d| crate::gbot::same_name(&d.name, &name))
                .map(|d| d.id)
                .collect();
            let bag = crate::drop_filter::bag(ctx.bot);
            let waiting: Vec<i32> = ctx.bot.state.drop_list().iter().map(|d| d.id).collect();
            if let Some(id) = ctx.bot.drop_governor.ask(&wanted, &waiting, bag, ctx.config.drop_delay_ms(), crate::clock::now()) {
                let _ = ctx
                    .bot
                    .capture
                    .send_to_server(&format!("%xt%zm%getDrop%{room_id}%{id}%"));
            } else if wanted.iter().any(|id| ctx.bot.drop_governor.is_held(*id)) {
                ctx.bot.logs.push_script(format!(
                    "Not picked up: the game did not give {name}. It is asked for again when your bag changes."
                ));
            }
            ctx.sleep(500);
        }
        BotCommand::LoadShop { shop_id } => {
            if refuse_blocked_shop(ctx, *shop_id) {
                return ctx.idx;
            }
            ctx.exit_combat_in_place(500);
            load_shop(ctx, *shop_id);
        }
        BotCommand::Buy {
            shop_id,
            item_name,
            qty,
            by_id,
            item_id,
            shop_item_id,
        } => {
            if refuse_blocked_shop(ctx, *shop_id) {
                return ctx.idx;
            }
            let item = ctx.resolve_name(item_name);
            let by = by_id.then_some((*item_id, *shop_item_id));
            buy_item(ctx, *shop_id, &item, (*qty).max(1), by);
        }
        BotCommand::Sell { item_name } => {
            let item = ctx.resolve_name(item_name);
            sell_item(ctx, &item);
        }
        BotCommand::Equip { item_name } => {
            let item = ctx.resolve_name(item_name);
            ctx.exit_combat_in_place(500);
            if let Some(inv_item) = find_inventory_item(ctx.flash, &item)
                && is_consumable_item(&inv_item)
            {
                if is_tonic_or_elixir(&inv_item) {
                    if let Some(id) = extract_item_id(&inv_item) {
                        let room_id = ctx.bot.state.room_id();
                        let _ = ctx
                            .bot
                            .capture
                            .send_to_server(&format!("%xt%zm%serverUseItem%{room_id}%+%{id}%"));
                        ctx.sleep(500);
                    }
                } else {
                    equip_potion_by_name(ctx.flash, &item);
                }
            } else {
                for _ in 0..3 {
                    if !ctx.is_running() {
                        break;
                    }
                    if ctx
                        .flash
                        .call_bool("isEquipped", &[FlashArg::from(item.as_str())])
                        .unwrap_or(false)
                    {
                        break;
                    }
                    let _ = ctx
                        .flash
                        .call_bool("equipItem", &[FlashArg::from(item.as_str())]);
                    ctx.sleep(500);
                }
                if ctx.is_running()
                    && !ctx.flash.call_bool("isEquipped", &[FlashArg::from(item.as_str())]).unwrap_or(false)
                {
                    let why = if find_inventory_item(ctx.flash, &item).is_none() {
                        format!("Not equipped: {item} is not in your bag.")
                    } else {
                        format!("Not equipped: the game did not put on {item}.")
                    };
                    ctx.bot.logs.push_script(why);
                }
            }
        }
        BotCommand::BankTransfer { item_name, to_bank } => {
            let item = ctx.resolve_name(item_name);
            ctx.exit_combat_in_place(500);
            if *to_bank {
                let in_inv = ctx
                    .flash
                    .call_bool(
                        "hasItem",
                        &[FlashArg::from(item.as_str()), FlashArg::from(1)],
                    )
                    .unwrap_or(false);
                if in_inv {
                    let _ = ctx
                        .flash
                        .call_bool("transferToBank", &[FlashArg::from(item.as_str())]);
                    let moved = ctx.wait_until(ms::BANK_MOVE, 200, || {
                        !ctx.flash
                            .call_bool(
                                "hasItem",
                                &[FlashArg::from(item.as_str()), FlashArg::from(1)],
                            )
                            .unwrap_or(false)
                    });
                    if !moved && ctx.is_running() {
                        ctx.bot.logs.push_script(format!("Not banked: the game did not move {item} to the bank."));
                    }
                } else {
                    ctx.bot.logs.push_script(format!("Not banked: {item} is not in your inventory."));
                }
            } else {
                ensure_bank_loaded(ctx.bot, ctx.flash, Some(ctx.running));
                let in_bank = ctx
                    .flash
                    .call_bool(
                        "hasBankItem",
                        &[FlashArg::from(item.as_str()), FlashArg::from(1)],
                    )
                    .unwrap_or(false);
                if in_bank {
                    let _ = ctx
                        .flash
                        .call_bool("transferToInv", &[FlashArg::from(item.as_str())]);
                    let moved = ctx.wait_until(ms::BANK_MOVE, 200, || {
                        ctx.flash
                            .call_bool(
                                "hasItem",
                                &[FlashArg::from(item.as_str()), FlashArg::from(1)],
                            )
                            .unwrap_or(false)
                    });
                    if !moved && ctx.is_running() {
                        ctx.bot.logs.push_script(format!("Not taken out: the game did not move {item} from the bank."));
                    }
                } else {
                    ctx.bot.logs.push_script(format!("Not taken out: {item} is not in your bank."));
                }
            }
        }
        BotCommand::MapItem { item_id } => {
            click_map_item(ctx, *item_id);
        }
        BotCommand::Whitelist { item_name, action } => {
            let name = ctx.resolve_name(item_name);
            apply_whitelist(ctx.config, *action, name.trim());
        }
        _ => {}
    }
    ctx.idx + 1
}

/// One paced map click and the pause after it.
pub(super) fn click_map_item(ctx: &CommandContext<'_>, id: i32) {
    ctx.bot.pace.wait_for_map_item(ctx.running);
    if !ctx.is_running() {
        return;
    }
    let _ = ctx.flash.call_bool("getMapItem", &[FlashArg::from(id)]);
    ctx.bot.pace.map_settling();
    // Grimlite-Li CmdMapItem.cs uses 1500ms delay to avoid server rate limit
    ctx.sleep(ms::MAP_ITEM_AFTER);
}

/// Only `On` turns pickup on.
fn apply_whitelist(config: &mut BotConfig, action: WhitelistAction, item: &str) {
    match action {
        WhitelistAction::On => config.enable_pickup = true,
        WhitelistAction::Off => config.enable_pickup = false,
        WhitelistAction::Clear => config.drops.clear(),
        WhitelistAction::Add => {
            if !item.is_empty() && !config.drops.iter().any(|d| crate::gbot::same_name(d, item)) {
                config.drops.push(item.to_string());
            }
        }
        WhitelistAction::Remove => config.drops.retain(|d| !crate::gbot::same_name(d, item)),
    }
}

/// Stops the run when `shop_id` is on the blocked list, with the reason shown to the owner.
/// This runs after a step's variables are resolved, so a shop ID worked out while the script
/// runs is held to the same list as one written in the file. True when the run was stopped.
pub(super) fn refuse_blocked_shop(ctx: &CommandContext<'_>, shop_id: i32) -> bool {
    let Some(blocked) = crate::script_library::risk::blocked_shop(shop_id) else {
        return false;
    };
    let why = format!("Step {} would open shop {shop_id}. {}", ctx.idx + 1, blocked.reason);
    ctx.bot.logs.push_script(format!("Stopped: {why}"));
    ctx.bot.logs.push_debug(format!("[Bot] Stopped: {why}"));
    ctx.bot.publish_progress(&ctx.bot.progress.fail(why));
    ctx.running.store(false, std::sync::atomic::Ordering::Release);
    true
}

/// The shop ID a `Buy2` or `Load2` step names once its variables are resolved. Text that is
/// not a whole number skips the step, with a line in the Script log.
pub(super) fn resolved_shop_id(ctx: &CommandContext<'_>, text: &str) -> Option<i32> {
    let resolved = ctx.resolve(text);
    match resolved.trim().parse::<i32>() {
        Ok(id) => Some(id),
        Err(_) => {
            ctx.bot.logs.push_script(format!(
                "Skipped step {}: shop ID \"{}\" is not a number.",
                ctx.idx + 1,
                resolved.trim()
            ));
            None
        }
    }
}

pub(super) fn load_shop(ctx: &CommandContext<'_>, shop_id: i32) {
    if !ctx.is_running() {
        return;
    }
    let _ = ctx.flash.call_bool("loadShop", &[FlashArg::from(shop_id)]);
    let opened = ctx.wait_until(ms::SHOP_OPEN, 150, || {
        ctx.flash
            .call_bool("isShopLoaded", &[FlashArg::from(shop_id)])
            .unwrap_or(false)
    });
    if !opened && ctx.is_running() {
        ctx.bot.logs.push_script(format!("The game did not open shop {shop_id}."));
    }
}

/// How many of `item` the tab's bag holds, by ID when one is known.
fn owned(ctx: &CommandContext<'_>, item_id: i32, item: &str) -> i32 {
    ctx.bot.state.item_qty(item_id, item, false)
}

/// Takes this one item's count from the game's own bag. The game puts a purchase there itself:
/// no message with the new count is known to follow.
pub(super) fn reread_owned(ctx: &CommandContext<'_>, item_id: i32, item: &str) {
    let Ok(items) = ctx
        .flash
        .call_json::<Vec<serde_json::Value>>("getGameObject", &[FlashArg::from("world.myAvatar.items")])
    else {
        return;
    };
    let mut bag = ctx.bot.state.inventory.write();
    for held in items.iter().filter_map(crate::state::parse_simple_item) {
        let wanted = if item_id > 0 { held.id == item_id } else { held.name.eq_ignore_ascii_case(item.trim()) };
        if !wanted {
            continue;
        }
        let known = bag
            .iter_mut()
            .find(|i| i.id == held.id && (i.char_item_id == held.char_item_id || i.char_item_id <= 0));
        match known {
            Some(known) => {
                known.qty = held.qty;
                known.char_item_id = held.char_item_id;
            }
            None => bag.push(held),
        }
    }
}

fn sell_item(ctx: &CommandContext<'_>, item: &str) {
    let has = ctx
        .flash
        .call_bool("hasItem", &[FlashArg::from(item), FlashArg::from(1)])
        .unwrap_or(false);
    if !has {
        ctx.bot.logs.push_script(format!("Not sold: {item} is not in your inventory."));
        return;
    }
    ctx.exit_combat_in_place(500);
    if !ctx.is_running() {
        return;
    }
    let before = owned(ctx, 0, item);
    let _ = ctx.flash.call_bool("sellItem", &[FlashArg::from(item)]);
    // Never sooner than before; longer only while the stack has not shrunk.
    ctx.sleep(SHOP_ACTION_MIN_MS);
    let sold = ctx.wait_until(ms::SALE_ANSWER - SHOP_ACTION_MIN_MS, 150, || {
        owned(ctx, 0, item) < before
            || !ctx
                .flash
                .call_bool("hasItem", &[FlashArg::from(item), FlashArg::from(1)])
                .unwrap_or(true)
    });
    if !sold && ctx.is_running() {
        ctx.bot.logs.push_script(format!("Not sold: the game did not take {item} out of your inventory."));
    }
}

/// Least time a purchase or a sale holds the run, whatever the answer.
pub(super) const SHOP_ACTION_MIN_MS: u64 = 600;

/// Buys `item` from a shop, opening the shop first when it is not open. `by_id` is the item
/// and shop-item IDs for a buy by ID.
fn buy_item(
    ctx: &CommandContext<'_>,
    shop_id: i32,
    item: &str,
    buy_qty: i32,
    by_id: Option<(i32, i32)>,
) {
    ctx.exit_combat_in_place(500);
    if shop_id > 0
        && !ctx
            .flash
            .call_bool("isShopLoaded", &[FlashArg::from(shop_id)])
            .unwrap_or(false)
    {
        load_shop(ctx, shop_id);
    }
    let blocker = crate::engine::world::buy_blocker(
        &ctx.bot.state,
        shop_id,
        item,
        by_id.map(|(item_id, _)| item_id),
        by_id.map(|(_, shop_item_id)| shop_item_id).filter(|id| *id > 0),
        buy_qty,
    );
    if let Some(why) = &blocker {
        ctx.bot.logs.push_script(format!("Not bought: {why}."));
    }
    if ctx.is_running() && blocker.is_none() {
        // The game buys from the open shop, even for a buy with no explicit ID.
        let open = ctx.bot.state.shop.read().as_ref().map(|shop| shop.id);
        if open.is_some_and(|id| refuse_blocked_shop(ctx, id)) {
            return;
        }
        let id = by_id.map_or(0, |(item_id, _)| item_id);
        reread_owned(ctx, id, item);
        let before = owned(ctx, id, item);
        let listed = if id > 0 {
            id
        } else {
            crate::engine::world::shop_item(&ctx.bot.state, item, None, None).map_or(0, |listing| listing.item_id)
        };
        let confirmed = || ctx.bot.progress.signals().confirmed_buys(listed);
        let confirmed_before = confirmed();
        if let Some((item_id, shop_item_id)) = by_id {
            let _ = ctx.flash.call_bool(
                "buyItemQtyById",
                &[
                    FlashArg::from(buy_qty),
                    FlashArg::from(item_id),
                    FlashArg::from(shop_item_id),
                ],
            );
        } else {
            let _ = ctx.flash.call_bool(
                "buyItemQty",
                &[FlashArg::from(item), FlashArg::from(buy_qty)],
            );
        }
        ctx.sleep(SHOP_ACTION_MIN_MS);
        // The count can stay the same after a good buy: a craft sent just before takes one while
        // the buy brings one. So the game's own yes counts too, one look later, when the bag has it.
        let mut answered = false;
        let arrived = ctx.wait_until(ms::BUY_ANSWER - SHOP_ACTION_MIN_MS, 500, || {
            reread_owned(ctx, id, item);
            owned(ctx, id, item) > before || std::mem::replace(&mut answered, confirmed() > confirmed_before)
        });
        if !arrived && ctx.is_running() {
            let stack = crate::engine::world::shop_item(
                &ctx.bot.state,
                item,
                by_id.map(|(item_id, _)| item_id),
                by_id.map(|(_, shop_item_id)| shop_item_id).filter(|id| *id > 0),
            )
            .map_or(0, |listing| listing.max_stack);
            ctx.bot.logs.push_script(if ctx.bot.state.shop.read().is_none() {
                format!("Not bought: no shop is open. Open the shop that sells {item} before you start this script.")
            } else if before > 0 && stack > 0 && before.saturating_add(buy_qty.max(1)) > stack {
                format!("Nothing to buy: you already hold {before} {item}, and one stack holds {stack}.")
            } else {
                format!("Not bought: the game did not put {item} in your inventory.")
            });
        }
    }
}

/// Use the same single request as Bank.BankSwap in the game bridge. Separate transfers
/// can leave the first item in the bank if the second move fails.
pub(super) fn bank_swap(ctx: &CommandContext<'_>, bank: &str, inventory: &str) {
    let Some(inv_item) = find_inventory_item(ctx.flash, inventory) else {
        ctx.bot.logs.push_script(format!("Not swapped: {inventory} is not in your inventory."));
        return;
    };
    ensure_bank_loaded(ctx.bot, ctx.flash, Some(ctx.running));
    let Some(bank_item) = find_item(ctx.flash, "world.bankinfo.items", bank) else {
        ctx.bot.logs.push_script(format!("Not swapped: {bank} is not in your bank."));
        return;
    };
    ctx.exit_combat_in_place(500);
    if !ctx.is_running() {
        return;
    }
    let sent = ctx.flash.call_game_function(
        "world.sendBankSwapInvRequest",
        &[FlashArg::Json(bank_item), FlashArg::Json(inv_item)],
    );
    let swapped = sent.is_ok() && ctx.wait_until(3000, 200, || {
        ctx.flash.call_bool("hasItem", &[FlashArg::from(bank), FlashArg::from(1)]).unwrap_or(false)
            && ctx.flash.call_bool("hasBankItem", &[FlashArg::from(inventory), FlashArg::from(1)]).unwrap_or(false)
    });
    if !swapped && ctx.is_running() {
        ctx.bot.logs.push_script(format!("The game did not confirm swapping {inventory} for {bank}."));
    }
}

fn find_inventory_item(flash: &crate::flash::Flash, item_name: &str) -> Option<serde_json::Value> {
    find_item(flash, "world.myAvatar.items", item_name)
}

fn find_item(flash: &crate::flash::Flash, path: &str, item_name: &str) -> Option<serde_json::Value> {
    let items = flash.get::<Vec<serde_json::Value>>(path).ok()?;
    items.into_iter().find(|it| {
        it.get("sName")
            .and_then(|v| v.as_str())
            .is_some_and(|n| crate::gbot::same_name(n, item_name))
    })
}

fn extract_item_id(item: &serde_json::Value) -> Option<String> {
    let id = item.get("ItemID").map(|v| {
        v.as_i64()
            .map(|n| n.to_string())
            .or_else(|| v.as_str().map(str::to_string))
            .unwrap_or_default()
    })?;
    (!id.is_empty()).then_some(id)
}

fn parse_i64_value(val: &serde_json::Value) -> Option<i64> {
    val.as_i64()
        .or_else(|| val.as_f64().map(|f| f as i64))
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn is_server_use_item(item: &serde_json::Value) -> bool {
    item.get("sType")
        .and_then(|v| v.as_str())
        .is_some_and(|t| t.eq_ignore_ascii_case("ServerUse"))
}

fn parse_boost_entry(item: &serde_json::Value) -> Option<BoostEntry> {
    if !is_server_use_item(item) {
        return None;
    }
    let id = item.get("ItemID").and_then(parse_i64_value).and_then(|n| i32::try_from(n).ok())?;
    let name = item.get("sName").and_then(|v| v.as_str())?.trim().to_string();
    if id <= 0 || name.is_empty() {
        return None;
    }
    Some(BoostEntry { id, name })
}

/// Lists all `ServerUse` boost items currently in `world.myAvatar.items`,
/// matching Grimlite-Li's `Inventory.Items.Where(i => i.Category == "ServerUse")`.
pub fn list_inventory_boosts(flash: &crate::flash::Flash) -> Vec<BoostEntry> {
    let Ok(items) = flash.call_json::<Vec<serde_json::Value>>(
        "getGameObject",
        &[FlashArg::from("world.myAvatar.items")],
    ) else {
        return Vec::new();
    };
    let mut boosts: Vec<BoostEntry> = Vec::new();
    for item in &items {
        if let Some(entry) = parse_boost_entry(item)
            && !boosts.iter().any(|b| b.id == entry.id)
        {
            boosts.push(entry);
        }
    }
    boosts.sort_by_key(|a| a.name.to_ascii_lowercase());
    boosts
}

/// Maps a boost name to its `world.myAvatar.objData` countdown field,
/// matching Grimlite-Li's `Player.HasActiveBoost(string name)`.
fn boost_objdata_field(boost_name: &str) -> Option<&'static str> {
    let lower = boost_name.to_ascii_lowercase();
    if lower.contains("gold") {
        Some("iBoostG")
    } else if lower.contains("class") {
        Some("iBoostCP")
    } else if lower.contains("rep") {
        Some("iBoostRep")
    } else if lower.contains("xp") || lower.contains("exp") {
        Some("iBoostXP")
    } else {
        None
    }
}

fn is_boost_active_in_obj(obj_data: &serde_json::Value, boost_name: &str) -> bool {
    let Some(field) = boost_objdata_field(boost_name) else {
        return false;
    };
    obj_data
        .get(field)
        .and_then(parse_i64_value)
        .is_some_and(|secs| secs > 0)
}

/// Returns `true` when a boost matching `boost_name` currently has remaining time in
/// `world.myAvatar.objData`.
pub fn is_boost_active(flash: &crate::flash::Flash, boost_name: &str) -> bool {
    let Ok(obj_data) = flash.call_json::<serde_json::Value>(
        "getGameObject",
        &[FlashArg::from("world.myAvatar.objData")],
    ) else {
        return false;
    };
    is_boost_active_in_obj(&obj_data, boost_name)
}

/// Checks each configured boost: if not active and present in inventory, activates it via
/// `%xt%zm%serverUseItem%{room_id}%+%{item_id}%`.
pub fn check_and_use_boosts(bot: &crate::Bot, boosts: &[BoostEntry]) {
    if boosts.is_empty() {
        return;
    }
    let Some(flash) = bot.flash() else {
        return;
    };
    let room_id = bot.state.room_id();
    if room_id <= 0 {
        return;
    }
    let Ok(items) = flash.call_json::<Vec<serde_json::Value>>(
        "getGameObject",
        &[FlashArg::from("world.myAvatar.items")],
    ) else {
        return;
    };
    let obj_data = flash
        .call_json::<serde_json::Value>(
            "getGameObject",
            &[FlashArg::from("world.myAvatar.objData")],
        )
        .unwrap_or(serde_json::Value::Null);

    for boost in boosts {
        if is_boost_active_in_obj(&obj_data, &boost.name) {
            continue;
        }
        // Match by ItemID first when configured (> 0), else fall back to case-insensitive name.
        let inv_item = items.iter().find(|it| {
            if boost.id > 0 {
                it.get("ItemID")
                    .and_then(parse_i64_value)
                    .is_some_and(|id| id == i64::from(boost.id))
            } else {
                it.get("sName")
                    .and_then(|v| v.as_str())
                    .is_some_and(|n| crate::gbot::same_name(n, boost.name.trim()))
            }
        });
        let Some(inv_item) = inv_item else {
            continue;
        };
        let Some(item_id) = extract_item_id(inv_item) else {
            continue;
        };
        let display_name = inv_item
            .get("sName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&boost.name);
        let _ = bot
            .capture
            .send_to_server(&format!("%xt%zm%serverUseItem%{room_id}%+%{item_id}%"));
        bot.logs
            .push_debug(format!("[Bot] Activated boost: {display_name} (ID {item_id})"));
        crate::clock::sleep(std::time::Duration::from_millis(200));
    }
}

/// Returns `true` when `item` has category `sType == "Item"` (consumable: potion, scroll, tonic, elixir),
/// matching `Grimlite-Li` `CmdEquip.cs` (`item.Category == "Item"`).
fn is_consumable_item(item: &serde_json::Value) -> bool {
    item.get("sType")
        .and_then(|v| v.as_str())
        .is_some_and(|t| t.eq_ignore_ascii_case("Item"))
}

/// Returns `true` when `item` is a Tonic or Elixir (activated directly via `serverUseItem`).
fn is_tonic_or_elixir(item: &serde_json::Value) -> bool {
    item.get("sName").and_then(|v| v.as_str()).is_some_and(|n| {
        let lower = n.to_ascii_lowercase();
        lower.contains("tonic") || lower.contains("elixir")
    })
}

/// Finds `item_name` in `world.myAvatar.items` and calls `Player.EquipPotion(id, desc, file, name)`
/// until equipped (bounded to 6 attempts so missing items never hang).
pub fn equip_potion_by_name(flash: &crate::flash::Flash, item_name: &str) {
    let Some(item) = find_inventory_item(flash, item_name) else {
        return;
    };

    let Some(item_id) = extract_item_id(&item) else {
        return;
    };
    let desc = item
        .get("sDesc")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let file = item
        .get("sFile")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let name = item
        .get("sName")
        .and_then(|v| v.as_str())
        .unwrap_or(item_name);

    for _ in 0..6 {
        if flash
            .call_bool("isEquipped", &[FlashArg::from(name)])
            .unwrap_or(false)
        {
            break;
        }
        let _ = flash.call_bool(
            "equipPotion",
            &[
                FlashArg::from(item_id.as_str()),
                FlashArg::from(desc),
                FlashArg::from(file),
                FlashArg::from(name),
            ],
        );
        crate::clock::sleep(std::time::Duration::from_millis(250));
    }
}

fn json_bool_field(val: &serde_json::Value, key: &str) -> bool {
    match val.get(key) {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(serde_json::Value::String(s)) => {
            let trimmed = s.trim();
            trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
        }
        _ => false,
    }
}

/// Filters `world.myAvatar.items` matching Grimlite-Li `BotManager.cs::BankingItems`:
/// `!IsEquipped && IsAcItem && Category != "Class" && Name.ToLower() != "treasure potion" && lstItems.Contains(Name)`.
pub fn filter_bankable_items(inv_items: &[serde_json::Value], wanted: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in inv_items {
        let name = item
            .get("sName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if name.is_empty() || name.eq_ignore_ascii_case("treasure potion") {
            continue;
        }
        let is_equipped = json_bool_field(item, "bEquip") || json_bool_field(item, "bEquipped");
        let is_ac = json_bool_field(item, "bCoins");
        let category = item
            .get("sType")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if is_equipped || !is_ac || category.eq_ignore_ascii_case("Class") {
            continue;
        }
        if wanted.iter().any(|w| crate::gbot::same_name(w.trim(), name)) {
            out.push(name.to_string());
        }
    }
    out
}

fn is_bank_cache_loaded(flash: &crate::flash::Flash) -> bool {
    flash
        .call_json::<Vec<serde_json::Value>>(
            "getGameObject",
            &[FlashArg::from("world.bankinfo.items")],
        )
        .is_ok_and(|items| !items.is_empty())
}

/// Downloads the bank when the game has not yet. Until then the game answers that nothing is in it.
pub(super) fn ensure_bank_loaded(
    bot: &crate::Bot,
    flash: &crate::flash::Flash,
    running: Option<&std::sync::atomic::AtomicBool>,
) {
    if bank::read(&bot.state, flash) || is_bank_cache_loaded(flash) {
        return;
    }
    bot.logs.push_debug("[Bot] Loading bank items...");
    bank::ask(flash);
    for _ in 0..20 {
        if let Some(flag) = running
            && !flag.load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        if let Some(flag) = running {
            super::sleep_interruptible(150, flag);
        } else {
            crate::clock::sleep(std::time::Duration::from_millis(150));
        }
        if bank::read(&bot.state, flash) || is_bank_cache_loaded(flash) {
            return;
        }
    }
}

/// Sleeps `ms`, or until the list is to end.
fn sleep_while(ms: u64, alive: &dyn Fn() -> bool) {
    let end = crate::clock::now() + std::time::Duration::from_millis(ms);
    while alive() {
        let left = end.saturating_duration_since(crate::clock::now());
        if left.is_zero() {
            break;
        }
        crate::clock::sleep(left.min(std::time::Duration::from_millis(50)));
    }
}

/// Moves one listed item and waits for it, trying once more after a pause. Then a short gap
/// before the next one. False when the game did not move it.
fn move_listed(
    bot: &crate::Bot,
    flash: &crate::flash::Flash,
    alive: &dyn Fn() -> bool,
    call: &str,
    name: &str,
) -> bool {
    let held = |flash: &crate::flash::Flash| {
        flash
            .call_bool("hasItem", &[FlashArg::from(name), FlashArg::from(1)])
            .unwrap_or(call == "transferToBank")
    };
    let out = call == "transferToBank";
    for attempt in 0..2 {
        if attempt > 0 {
            sleep_while(ms::BANK_AGAIN, alive);
        }
        if !alive() {
            return true;
        }
        let _ = flash.call_bool(call, &[FlashArg::from(name)]);
        let deadline = crate::clock::now() + std::time::Duration::from_millis(ms::BANK_MOVE);
        while alive() {
            if held(flash) != out {
                sleep_while(ms::BANK_NEXT, alive);
                return true;
            }
            if crate::clock::now() >= deadline {
                break;
            }
            sleep_while(50, alive);
        }
    }
    if !alive() {
        return true;
    }
    let way = if out { "to the bank" } else { "from the bank" };
    bot.logs.push_script(format!("The game did not move {name} {way}."));
    false
}

/// Items in a row that did not move before a list is given up.
const BANK_MISSES: u32 = 2;

/// Transfers every item in `items` that exists in bank to inventory (one at a time),
/// loading the bank cache first if it is not yet populated.
/// Mirrors Grimlite-Li `BotManager.cs::UnBankItems`.
pub fn unbank_items(
    bot: &std::sync::Arc<crate::Bot>,
    items: &[String],
    running: Option<&std::sync::atomic::AtomicBool>,
) {
    if items.is_empty() || !bot.is_logged_in() {
        return;
    }
    let Some(flash) = bot.flash() else {
        return;
    };
    // With no run of its own the list ends when a new run starts.
    let run_no = bot.runner.run_no();
    let alive = || {
        bot.is_logged_in()
            && !bot.is_shut_down()
            && running.map_or_else(
                || bot.runner.run_no() == run_no,
                |flag| flag.load(std::sync::atomic::Ordering::Acquire),
            )
    };
    ensure_bank_loaded(bot, &flash, running);
    bot.logs.push_debug("[Bot] Unbanking items to inventory...");
    let mut misses = 0;
    for item in items {
        if !alive() || misses >= BANK_MISSES {
            break;
        }
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let in_bank = flash
            .call_bool("hasBankItem", &[FlashArg::from(trimmed), FlashArg::from(1)])
            .unwrap_or(false);
        if !in_bank {
            continue;
        }
        misses = if move_listed(bot, &flash, &alive, "transferToInv", trimmed) { 0 } else { misses + 1 };
    }
    bot.logs.push_debug("[Bot] Unbanking done.");
}

/// Transfers eligible AC items listed in `items` from inventory to bank (one at a time),
/// mirroring Grimlite-Li `BotManager.cs::BankingItems`.
pub fn banking_items(bot: &crate::Bot, items: &[String]) {
    bank_list(bot, items, bot.runner.run_no());
}

/// [`banking_items`] for the run numbered `run_no`: it ends when a newer one starts.
pub(crate) fn bank_list(bot: &crate::Bot, items: &[String], run_no: u64) {
    if items.is_empty() || !bot.is_logged_in() {
        return;
    }
    let Some(flash) = bot.flash() else {
        return;
    };
    bot.logs.push_debug("[Bot] Banking items from inventory...");
    let inv_items = flash
        .call_json::<Vec<serde_json::Value>>(
            "getGameObject",
            &[FlashArg::from("world.myAvatar.items")],
        )
        .unwrap_or_default();
    let to_bank = filter_bankable_items(&inv_items, items);
    let alive = || bot.is_logged_in() && !bot.is_shut_down() && bot.runner.run_no() == run_no;
    let mut misses = 0;
    for name in to_bank {
        if !alive() || misses >= BANK_MISSES {
            break;
        }
        misses = if move_listed(bot, &flash, &alive, "transferToBank", &name) { 0 } else { misses + 1 };
    }
    bot.logs.push_debug("[Bot] Banking done.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filters_bankable_items_matching_grimlite_li_rules() {
        let inv = vec![
            json!({"sName": "Void Highlord", "sType": "Class", "bCoins": 1, "bEquip": 0}),
            json!({"sName": "Treasure Potion", "sType": "Item", "bCoins": 1, "bEquip": 0}),
            json!({"sName": "Equipped Sword", "sType": "Sword", "bCoins": 1, "bEquip": 1}),
            json!({"sName": "Non-AC Helm", "sType": "Helm", "bCoins": 0, "bEquip": 0}),
            json!({"sName": "Unlisted AC Armor", "sType": "Armor", "bCoins": 1, "bEquip": 0}),
            json!({"sName": "Legion Token", "sType": "Item", "bCoins": 1, "bEquip": 0}),
            json!({"sName": "Necrotic Sword of Doom", "sType": "Sword", "bCoins": true, "bEquip": false}),
        ];
        let wanted = vec![
            "Void Highlord".to_string(),
            "Treasure Potion".to_string(),
            "Equipped Sword".to_string(),
            "Non-AC Helm".to_string(),
            "legion token".to_string(),
            "Necrotic Sword of Doom".to_string(),
        ];
        assert_eq!(
            filter_bankable_items(&inv, &wanted),
            vec!["Legion Token".to_string(), "Necrotic Sword of Doom".to_string()]
        );
    }

    #[test]
    fn whitelist_reads_five_states_and_only_on_turns_pickup_on() {
        let step = |fields: serde_json::Value| {
            let mut raw = json!({"$type": "Item.CmdWhitelist, Grimoire"});
            raw.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
            match serde_json::from_value(raw).unwrap() {
                BotCommand::Whitelist { item_name, action } => (item_name, action),
                other => panic!("{other:?}"),
            }
        };
        let mut config = BotConfig { enable_pickup: false, ..Default::default() };
        let mut run = |fields| {
            let (item, action) = step(fields);
            apply_whitelist(&mut config, action, &item);
            (config.enable_pickup, config.drops.join(","))
        };
        assert_eq!(run(json!({"Item": "Gem", "State": 3})), (false, "Gem".into()));
        assert_eq!(run(json!({"ItemName": "Ore", "State": 3})), (false, "Gem,Ore".into()));
        assert_eq!(run(json!({"Item": "Gem", "State": 4})), (false, "Ore".into()));
        assert_eq!(run(json!({"State": 2})), (false, String::new()));
        assert_eq!(run(json!({"State": 0})), (true, String::new()));
        assert_eq!(run(json!({"State": 1})), (false, String::new()));
        // The older lowercase form.
        assert_eq!(run(json!({"ItemName": "Gem", "state": 0})), (false, "Gem".into()));
        assert_eq!(run(json!({"ItemName": "Gem", "state": 1})), (false, String::new()));
        assert_eq!(run(json!({"state": 0})), (true, String::new()));
    }

    #[test]
    fn maps_boost_names_to_objdata_fields() {
        assert_eq!(boost_objdata_field("DAILY XP Boost! (1 hr)"), Some("iBoostXP"));
        assert_eq!(boost_objdata_field("Experience Boost! (20 min)"), Some("iBoostXP"));
        assert_eq!(boost_objdata_field("Gold Boost! (1 hr)"), Some("iBoostG"));
        assert_eq!(boost_objdata_field("Class Points Boost! (1 hr)"), Some("iBoostCP"));
        assert_eq!(boost_objdata_field("Reputation Boost! (1 hr)"), Some("iBoostRep"));
        assert_eq!(boost_objdata_field("Rep Boost! (20 min)"), Some("iBoostRep"));
        assert_eq!(boost_objdata_field("Treasure Potion"), None);
    }

    #[test]
    fn detects_active_boost_from_objdata() {
        let obj = json!({
            "iBoostXP": 1200,
            "iBoostG": "0",
            "iBoostCP": 0,
            "iBoostRep": "45"
        });
        assert!(is_boost_active_in_obj(&obj, "DAILY XP Boost! (1 hr)"));
        assert!(!is_boost_active_in_obj(&obj, "Gold Boost! (1 hr)"));
        assert!(!is_boost_active_in_obj(&obj, "Class Points Boost! (1 hr)"));
        assert!(is_boost_active_in_obj(&obj, "Reputation Boost! (1 hr)"));
    }

    #[test]
    fn parses_only_server_use_items_as_boosts() {
        let xp = json!({
            "ItemID": 27555,
            "sName": "DAILY XP Boost! (1 hr)",
            "sType": "ServerUse"
        });
        let potion = json!({
            "ItemID": 1749,
            "sName": "Fate Tonic",
            "sType": "Item"
        });
        assert_eq!(
            parse_boost_entry(&xp),
            Some(BoostEntry {
                id: 27555,
                name: "DAILY XP Boost! (1 hr)".to_string(),
            })
        );
        assert_eq!(parse_boost_entry(&potion), None);
    }
}
