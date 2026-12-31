//! A quest chain's buy, merge, bank, wear and rank steps. Every step can run twice (what is
//! already done is left alone), and anything that stops one says why and ends the run.

use super::CommandContext;
use super::{item, map};
use crate::aio::classes::owns;
use crate::bank;
use crate::engine::chain_act::{ChainAction, Part};
use crate::engine::pace::ms;
use crate::engine::spend::{ChainPurchase, SpendBook};
use crate::engine::world::{self, ShopItem};
use crate::gbot::{BotCommand, same_name};
use crate::host::FlashArg;
use std::sync::atomic::Ordering;

pub fn execute(ctx: &CommandContext<'_>, cmd: &BotCommand) -> usize {
    let BotCommand::ChainAct { action } = cmd else {
        return ctx.idx + 1;
    };
    run(ctx, action, SpendBook::shared())
}

/// Runs one action against `book` and returns the next step.
pub(super) fn run(ctx: &CommandContext<'_>, action: &ChainAction, book: &SpendBook) -> usize {
    let next = ctx.idx + 1;
    let done = match action {
        ChainAction::Buy {
            shop,
            item,
            count,
            ac,
            price,
        } => {
            let want = Want {
                shop: *shop,
                item,
                count: *count,
                ac: *ac,
                price: *price,
                eats: &[],
            };
            buy(ctx, &want, book)
        }
        ChainAction::Merge {
            shop,
            item,
            count,
            eats,
            ac,
            price,
        } => {
            let want = Want {
                shop: *shop,
                item,
                count: *count,
                ac: *ac,
                price: *price,
                eats,
            };
            buy(ctx, &want, book)
        }
        ChainAction::BankIn { item, count } => bank_in(ctx, item, *count),
        ChainAction::BankOut { item, count } => bank_out(ctx, item, *count),
        ChainAction::Wear { item } => wear(ctx, item),
        ChainAction::RankAgain { rank, label } => match rank_again(ctx, *rank, label) {
            Ok(Some(pos)) => return pos,
            Ok(None) => Ok(()),
            Err(why) => Err(why),
        },
        ChainAction::Need {
            item,
            count,
            temp,
            map,
        } => need(ctx, item, *count, *temp, map),
        ChainAction::Click { id, item, temp } => {
            click(ctx, *id, item, *temp);
            Ok(())
        }
        ChainAction::Stand { cell, pad } => {
            // Sends nothing when the player already stands there.
            map::hunt_to_cell(ctx, cell, pad);
            Ok(())
        }
    };
    if let Err(why) = done {
        stop(ctx, &why);
    }
    next
}

/// Ends the run with the reason shown to the owner.
fn stop(ctx: &CommandContext<'_>, why: &str) {
    // A run the owner already stopped keeps its own ending.
    if !ctx.is_running() {
        return;
    }
    let why = format!("Step {}: {why}", ctx.idx + 1);
    ctx.bot.logs.push_script(format!("Stopped: {why}"));
    ctx.bot.logs.push_debug(format!("[Bot] Stopped: {why}"));
    ctx.bot.publish_progress(&ctx.bot.progress.fail(why));
    ctx.running.store(false, Ordering::Release);
}

fn say(ctx: &CommandContext<'_>, text: String) {
    ctx.bot.logs.push_script(text);
}

/// How many of `item` the bag holds. An owned class counts as one, whatever its class points.
fn in_bag(ctx: &CommandContext<'_>, item: &str) -> u32 {
    let qty = u32::try_from(ctx.bot.state.item_qty(0, item, false)).unwrap_or(0);
    qty.max(u32::from(owns(&ctx.bot.state.inventory.read(), item)))
}

/// An empty bag means the game has not sent it: a character always carries something.
fn bag_read(ctx: &CommandContext<'_>) -> Result<(), String> {
    if ctx.bot.state.inventory.read().is_empty() {
        return Err("The game has not sent your bag yet. Nothing was bought or moved.".into());
    }
    Ok(())
}

/// How many of `item` the bank holds, asking the game for the bank list first if it has not
/// sent it. A list that never came is not an empty bank.
fn in_bank(ctx: &CommandContext<'_>, item: &str) -> Result<u32, String> {
    if !ctx.bot.state.bank_loaded() {
        let known = || bank::read(&ctx.bot.state, ctx.flash);
        if !known() {
            bank::ask(ctx.flash);
            ctx.wait_until(ms::BANK_LOAD, 150, known);
        }
    }
    if !ctx.bot.state.bank_loaded() {
        return Err("The game did not send your bank list. Nothing was bought or moved.".into());
    }
    let bank = ctx.bot.state.bank.read();
    let qty = bank.iter().find(|i| same_name(&i.name, item)).map_or(0, |i| u32::try_from(i.qty).unwrap_or(0));
    Ok(qty.max(u32::from(owns(&bank, item))))
}

struct Want<'a> {
    shop: i32,
    item: &'a str,
    count: u32,
    ac: bool,
    price: Option<u64>,
    eats: &'a [Part],
}

fn listing_of(ctx: &CommandContext<'_>, want: &Want<'_>) -> Result<ShopItem, String> {
    let open = || {
        ctx.bot
            .state
            .shop
            .read()
            .as_ref()
            .is_some_and(|s| s.id == want.shop)
    };
    let loaded = ctx
        .flash
        .call_bool("isShopLoaded", &[FlashArg::from(want.shop)])
        .unwrap_or(false);
    if !loaded || !open() {
        item::load_shop(ctx, want.shop);
        ctx.wait_until(ms::SHOP_OPEN, 150, open);
    }
    if !open() {
        return Err(format!("The game did not open shop {}.", want.shop));
    }
    current_listing(ctx, want)
}

/// Never load a shop at the send boundary. A changed shop cancels the purchase.
fn current_listing(ctx: &CommandContext<'_>, want: &Want<'_>) -> Result<ShopItem, String> {
    let shop = ctx.bot.state.shop.read();
    let shop = shop
        .as_ref()
        .filter(|s| s.id == want.shop)
        .ok_or("The open shop changed.")?;
    let mut rows = shop.items.iter().filter(|i| same_name(&i.name, want.item));
    let first = rows
        .next()
        .ok_or_else(|| format!("Shop {} does not sell {}.", want.shop, want.item))?;
    let row = if rows.clone().next().is_none() {
        first
    } else {
        let mut exact = std::iter::once(first).chain(rows).filter(|i| {
            (i.ac == want.ac || i.cost == 0)
                && want
                    .price
                    .is_some_and(|price| u64::try_from(i.cost) == Ok(price))
        });
        let ambiguous = format!(
            "No unique listing matches the price and currency for {}.",
            want.item
        );
        let row = exact.next().ok_or_else(|| ambiguous.clone())?;
        if exact.next().is_some() {
            return Err(ambiguous);
        }
        row
    };
    if row.item_id <= 0
        || row.shop_item_id <= 0
        || row.cost < 0
        || shop
            .items
            .iter()
            .filter(|i| i.shop_item_id == row.shop_item_id)
            .count()
            != 1
    {
        return Err(format!(
            "The shop did not identify a valid listing for {}.",
            want.item
        ));
    }
    Ok(row.clone())
}

fn before_send(
    ctx: &CommandContext<'_>,
    want: &Want<'_>,
    checked: &ShopItem,
    total: u64,
) -> Result<(), String> {
    for part in want.eats {
        if ctx
            .bot
            .state
            .inventory
            .read()
            .iter()
            .any(|i| same_name(&i.name, &part.item) && i.equipped)
            || ctx
                .flash
                .call_bool("isEquipped", &[FlashArg::from(part.item.as_str())])
                .unwrap_or(true)
        {
            return Err(format!(
                "Take off {} before using it in a merge.",
                part.item
            ));
        }
    }
    if !ctx
        .flash
        .call_bool("isShopLoaded", &[FlashArg::from(want.shop)])
        .unwrap_or(false)
    {
        return Err("The shop closed or changed.".into());
    }
    let now = current_listing(ctx, want)?;
    if (now.item_id, now.shop_item_id, now.ac, now.cost, now.qty)
        != (
            checked.item_id,
            checked.shop_item_id,
            checked.ac,
            checked.cost,
            checked.qty,
        )
    {
        return Err("The shop listing changed before purchase.".into());
    }
    let login = ctx.bot.state.username_lower();
    let grant = ctx
        .grant
        .as_deref()
        .ok_or("The run has no purchase permit.")?;
    if !ctx.bot.is_logged_in()
        || !ctx.username.eq_ignore_ascii_case(&login)
        || grant
            .ask(crate::control::permit::Right::Shop, &login)
            .is_err()
        || (checked.ac && total > grant.acs_left())
        || !ctx.is_running()
    {
        return Err(
            "The run stopped, the character changed or the purchase is no longer allowed.".into(),
        );
    }
    Ok(())
}

fn buy(ctx: &CommandContext<'_>, want: &Want<'_>, book: &SpendBook) -> Result<(), String> {
    bag_read(ctx)?;
    let have = in_bag(ctx, want.item);
    if have >= want.count {
        say(
            ctx,
            format!("Already have {have} {}: nothing bought.", want.item),
        );
        return Ok(());
    }
    let banked = in_bank(ctx, want.item)?;
    if have.saturating_add(banked) >= want.count {
        say(
            ctx,
            format!(
                "{} is already yours, in the bank: nothing bought.",
                want.item
            ),
        );
        return Ok(());
    }
    let run_id = ctx
        .grant
        .as_ref()
        .and_then(|g| g.permit())
        .map(|p| p.run_id().to_owned())
        .ok_or("A purchase only happens inside an approved run.")?;
    ctx.exit_combat_in_place(500);
    if !ctx.is_running() {
        return Ok(());
    }
    if item::refuse_blocked_shop(ctx, want.shop) {
        return Ok(());
    }
    let listing = listing_of(ctx, want)?;
    if !ctx.is_running() {
        return Ok(());
    }
    let name = listing.name.clone();
    let per = u32::try_from(listing.qty).unwrap_or(1).max(1);
    let purchases = (want.count - have - banked).div_ceil(per);
    let items = purchases.saturating_mul(per);
    let cost = u64::try_from(listing.cost).unwrap_or(0);
    let unit = |ac: bool| if ac { "ACs" } else { "gold" };
    // The game marks some free merges as AC items. Free is free in either currency.
    if listing.ac != want.ac && cost > 0 {
        return Err(format!(
            "The shop prices {name} in {}, not {}. Nothing was bought.",
            unit(listing.ac),
            unit(want.ac)
        ));
    }
    if want.price.is_some_and(|p| cost > p) {
        return Err(format!(
            "{name} now costs {cost} {}, more than the {} listed. Nothing was bought.",
            unit(listing.ac),
            want.price.unwrap_or(0)
        ));
    }
    let total = cost.saturating_mul(u64::from(purchases));
    let player = ctx.bot.state.snapshot();
    if listing.level > 1 && player.level < listing.level {
        return Err(format!(
            "{name} needs level {}. You are level {}.",
            listing.level, player.level
        ));
    }
    if listing.member && !player.member {
        return Err(format!("{name} needs a membership."));
    }
    let purse = u64::try_from(if listing.ac {
        player.coins
    } else {
        player.gold
    })
    .unwrap_or(0);
    if total > purse {
        let kind = unit(listing.ac);
        return Err(format!(
            "Not enough {kind}: {name} costs {total} {kind}, you have {purse}."
        ));
    }
    for part in want.eats {
        let need = part.count.saturating_mul(purchases);
        let got = in_bag(ctx, &part.item);
        if got < need {
            return Err(format!(
                "The merge needs {need} {} in your bag. You have {got}.",
                part.item
            ));
        }
    }
    if !world::has_room_for(&ctx.bot.state, &name) {
        return Err(format!("Your bag is full, so {name} has nowhere to go."));
    }
    let asks: Vec<String> =
        world::shop_requirements(&player, &listing, i32::try_from(purchases).unwrap_or(1))
            .into_iter()
            .filter(|r| r.met.is_none())
            .map(|r| r.text)
            .collect();

    // A farm step comes round again, so the allowance is checked against what the run has
    // already sent, not only against the list.
    let grant = ctx.grant.as_deref();
    let left = grant.map_or(0, |g| g.acs_left());
    if listing.ac && total > left {
        return Err(format!(
            "{name} costs {total} ACs and this run has {left} ACs of its allowance left. Nothing was bought."
        ));
    }

    // Written down before it is sent: a purchase that cannot be logged is not made.
    let line = book.record_chain(&ChainPurchase {
        login: &ctx.username,
        run_id: &run_id,
        item_id: listing.item_id,
        item: &name,
        shop_id: want.shop,
        map: &player.map,
        quantity: purchases,
        unit_gold: if listing.ac {
            0
        } else {
            cost.try_into().unwrap_or_default()
        },
        ac: listing.ac.then_some(total),
        gold_before: player.gold,
    })?;

    item::reread_owned(ctx, 0, &name);
    let before = in_bag(ctx, &name);
    let qty = i32::try_from(items).unwrap_or(i32::MAX);
    if !want.eats.is_empty() {
        let parts = want
            .eats
            .iter()
            .map(|p| format!("{} {}", p.count.saturating_mul(purchases), p.item))
            .collect::<Vec<_>>();
        say(
            ctx,
            format!(
                "Merging {name} at shop {} uses up {}.",
                want.shop,
                parts.join(", ")
            ),
        );
    }
    if let Err(why) = before_send(ctx, want, &listing, total) {
        line.cancelled(&why)?;
        return Err(why);
    }
    // Counted as it is sent: an answer that never comes may still be a purchase.
    if listing.ac
        && let Some(grant) = ctx.grant.as_deref()
    {
        grant.acs_sent(total);
    }
    let _ = ctx.flash.call_bool(
        "buyItemQtyById",
        &[
            FlashArg::from(qty),
            FlashArg::from(listing.item_id),
            FlashArg::from(listing.shop_item_id),
        ],
    );
    // The pacing every purchase keeps.
    ctx.sleep(item::SHOP_ACTION_MIN_MS);
    ctx.wait_until(ms::BUY_ANSWER - item::SHOP_ACTION_MIN_MS, 500, || {
        item::reread_owned(ctx, 0, &name);
        in_bag(ctx, &name) > before
    });
    let after = in_bag(ctx, &name);
    let bought = after >= before.saturating_add(items);
    let gold_after = Some(ctx.bot.state.snapshot().gold);
    let failed = (!bought).then(|| {
        let mut why = format!(
            "The game did not put {name} in your bag ({after} of {} there).",
            before + items
        );
        if !asks.is_empty() {
            why.push_str(&format!(" The shop asks for {}.", asks.join(", ")));
        }
        why
    });
    if let Err(e) = line.finish(bought, gold_after, failed.as_deref()) {
        ctx.bot.logs.push_script(e);
    }
    match failed {
        // A stop halfway leaves the pending or failed line; the next run looks in the bag first.
        Some(why) => Err(why),
        None => {
            say(ctx, format!("Got {items} {name}."));
            Ok(())
        }
    }
}

fn move_call(ctx: &CommandContext<'_>, call: &str, item: &str, moved: impl Fn() -> bool) -> bool {
    let _ = ctx.flash.call_bool(call, &[FlashArg::from(item)]);
    let done = ctx.wait_until(ms::BANK_MOVE, 200, &moved);
    ctx.sleep(ms::BANK_NEXT);
    done
}

fn holds(ctx: &CommandContext<'_>, call: &str, item: &str) -> Option<bool> {
    ctx.flash
        .call_bool(call, &[FlashArg::from(item), FlashArg::from(1)])
        .ok()
}

/// The game moves a whole stack, so a count is what the bank has to end up with.
fn bank_in(ctx: &CommandContext<'_>, item: &str, count: Option<u32>) -> Result<(), String> {
    bag_read(ctx)?;
    let bag = in_bag(ctx, item);
    let bank = in_bank(ctx, item)?;
    if count.is_some_and(|c| bank >= c) || (count.is_none() && bag == 0 && bank > 0) {
        say(ctx, format!("{item} is already in the bank."));
        return Ok(());
    }
    if bag == 0 {
        return Err(format!("{item} is not in your bag."));
    }
    if let Some(c) = count
        && bag.saturating_add(bank) < c
    {
        return Err(format!(
            "You have {} {item}, not the {c} to bank.",
            bag + bank
        ));
    }
    let takes_slot = bank == 0
        && !ctx
            .bot
            .state
            .inventory
            .read()
            .iter()
            .any(|i| same_name(&i.name, item) && i.is_ac);
    if takes_slot && world::bank_space(&ctx.bot.state).is_some_and(|s| s.free() <= 0) {
        return Err(format!("Your bank is full, so {item} cannot go in."));
    }
    ctx.exit_combat_in_place(500);
    if !ctx.is_running() {
        return Ok(());
    }
    if !move_call(ctx, "transferToBank", item, || {
        holds(ctx, "hasItem", item) == Some(false)
    }) {
        return Err(format!("The game did not move {item} to the bank."));
    }
    say(ctx, format!("Put {item} in the bank."));
    Ok(())
}

/// The game moves a whole stack, so a count is what the bag has to end up with.
fn bank_out(ctx: &CommandContext<'_>, item: &str, count: Option<u32>) -> Result<(), String> {
    bag_read(ctx)?;
    let bag = in_bag(ctx, item);
    if count.is_some_and(|c| bag >= c) {
        say(ctx, format!("{item} is already in your bag."));
        return Ok(());
    }
    let bank = in_bank(ctx, item)?;
    if bank == 0 {
        if count.is_none() && bag > 0 {
            say(ctx, format!("{item} is already in your bag."));
            return Ok(());
        }
        return Err(format!("{item} is not in your bank."));
    }
    if let Some(c) = count
        && bag.saturating_add(bank) < c
    {
        return Err(format!(
            "You have {} {item}, not the {c} to take out.",
            bag + bank
        ));
    }
    if !world::has_room_for(&ctx.bot.state, item) {
        return Err(format!("Your bag is full, so {item} has nowhere to go."));
    }
    ctx.exit_combat_in_place(500);
    if !ctx.is_running() {
        return Ok(());
    }
    if !move_call(ctx, "transferToInv", item, || {
        holds(ctx, "hasItem", item) == Some(true)
    }) {
        return Err(format!("The game did not move {item} to your bag."));
    }
    say(ctx, format!("Took {item} out of the bank."));
    Ok(())
}

fn wear(ctx: &CommandContext<'_>, item: &str) -> Result<(), String> {
    let worn = |ctx: &CommandContext<'_>| {
        ctx.flash
            .call_bool("isEquipped", &[FlashArg::from(item)])
            .unwrap_or(false)
    };
    if worn(ctx) {
        return Ok(());
    }
    if in_bag(ctx, item) == 0 {
        return Err(format!("{item} is not in your bag, so it cannot be worn."));
    }
    ctx.exit_combat_in_place(500);
    for _ in 0..3 {
        if !ctx.is_running() || worn(ctx) {
            break;
        }
        let _ = ctx.flash.call_bool("equipItem", &[FlashArg::from(item)]);
        ctx.sleep(500);
    }
    if ctx.is_running() && !worn(ctx) {
        return Err(format!(
            "The game did not put on {item}. It may need a level, rank or membership."
        ));
    }
    Ok(())
}

/// Only looks. An item the game sends late still counts.
fn need(
    ctx: &CommandContext<'_>,
    item: &str,
    count: u32,
    temp: bool,
    map: &str,
) -> Result<(), String> {
    let have = || u32::try_from(ctx.bot.state.item_qty(0, item, temp)).unwrap_or(0);
    if ctx.wait_until(ms::DROP_ANSWER, 150, || have() >= count) || !ctx.is_running() {
        return Ok(());
    }
    Err(format!(
        "The map {map} gave {} of {count} {item}. The run cannot go on without it.",
        have()
    ))
}

/// One map click. A slow answer is waited for, so it does not cost the next click.
fn click(ctx: &CommandContext<'_>, id: i32, item: &str, temp: bool) {
    let have = || ctx.bot.state.item_qty(0, item, temp);
    let before = have();
    item::click_map_item(ctx, id);
    ctx.wait_until(ms::DROP_ANSWER, 150, || have() > before);
}

/// The step to go back to while the worn class is below `rank`.
fn rank_again(ctx: &CommandContext<'_>, rank: u32, label: &str) -> Result<Option<usize>, String> {
    let player = ctx.bot.state.snapshot();
    if player.class_name.is_empty() {
        return Err("No class is worn, so there is no class rank to raise.".into());
    }
    if u32::try_from(player.class_rank).unwrap_or(0) >= rank {
        return Ok(None);
    }
    ctx.config
        .commands
        .iter()
        .position(|c| matches!(c, BotCommand::Label { name } if name == label))
        .map(Some)
        .ok_or_else(|| "The chain lost the place to hunt again from.".into())
}

#[cfg(test)]
#[path = "chain_shop_tests.rs"]
mod tests;
