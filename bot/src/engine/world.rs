//! Small, plain reads of the game world that the app's own loops (combat, the `.gbot` runner,
//! Maid) and the control server share. Each function reads [`GameState`] only, so it can be
//! tested from packets alone and called from anywhere without a game round trip.

use crate::game::state::{AuraSnap, GameState, PlayerSnapshot};

/// What the player has targeted, in one shape whether it is a monster or a player.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub kind: TargetKind,
    pub name: String,
    pub hp: i32,
    pub max_hp: i32,
    /// The game's state number (0 dead, 1 idle, 2 in combat).
    pub state: i32,
    pub cell: String,
    pub auras: Vec<AuraSnap>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetKind {
    Monster { mon_map_id: i32, mon_id: i32 },
    Player,
    /// The player has targeted their own character (a heal or buff skill does this).
    Myself,
}

/// The player's current target, or `None` when nothing is targeted.
pub fn target(state: &GameState) -> Option<Target> {
    target_of(&state.snapshot())
}

/// [`target`] for a snapshot already taken.
pub fn target_of(p: &PlayerSnapshot) -> Option<Target> {
    let kind = if p.target_is_player {
        if p.target_name.is_empty() {
            return None;
        }
        if !p.username.is_empty() && p.target_name.eq_ignore_ascii_case(&p.username) {
            TargetKind::Myself
        } else {
            TargetKind::Player
        }
    } else if p.target_mon_map_id > 0 {
        TargetKind::Monster {
            mon_map_id: p.target_mon_map_id,
            mon_id: p.target_mon_id,
        }
    } else {
        return None;
    };
    Some(Target {
        kind,
        name: p.target_name.clone(),
        hp: p.target_hp,
        max_hp: p.target_max_hp,
        state: p.target_state,
        cell: p.target_cell.clone(),
        auras: p.target_auras.clone(),
    })
}

/// Whether the player has targeted their own character, which stops the auto-attack from
/// hitting monsters until the target is dropped (`cancelTarget`).
pub fn targets_self(state: &GameState) -> bool {
    target(state).is_some_and(|t| t.kind == TargetKind::Myself)
}

pub use crate::network::handlers::anti_counter::CounterAttack;

/// The counter attack a monster is preparing now (the game warns "prepares a counter attack"
/// in a `ct` animation and ends it when the "Counter Attack" aura fades). Attacking during it
/// hurts the player, so combat holds off until it ends.
pub fn counter_attack(bot: &crate::Bot) -> Option<CounterAttack> {
    bot.anti_counter.active()
}

/// Used and total slots of a store (the bag or the bank).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub used: i32,
    pub slots: i32,
}

impl Space {
    pub fn free(self) -> i32 {
        (self.slots - self.used).max(0)
    }
}

/// The bag: items held (each stack is one slot) against `iBagSlots`. `None` until the game sent
/// the slots at login.
pub fn inventory_space(state: &GameState) -> Option<Space> {
    let slots = state.player.read().bag_slots;
    (slots > 0).then(|| Space {
        used: i32::try_from(state.inventory.read().len()).unwrap_or(i32::MAX),
        slots,
    })
}

/// The bank: the game's own count against `iBankSlots`. `None` until both arrived (the count
/// comes with the inventory, not with opening the bank).
pub fn bank_space(state: &GameState) -> Option<Space> {
    let slots = state.player.read().bank_slots;
    let used = (*state.bank_count.read())?;
    (slots > 0).then_some(Space { used, slots })
}

/// House item slots, once the game sent them at login.
pub fn house_slots(state: &GameState) -> Option<i32> {
    let slots = state.player.read().house_slots;
    (slots > 0).then_some(slots)
}

/// Whether one more of `item` (by name, any case) fits in the bag: on a stack of it that is not
/// full, or in a free slot. True while the slots are not known yet, so nothing waits on a
/// number the game has not sent.
pub fn has_room_for(state: &GameState, item: &str) -> bool {
    let stack_room = state
        .inventory
        .read()
        .iter()
        .find(|i| i.name.eq_ignore_ascii_case(item))
        .map(|i| i.qty < i.max_stack.max(1));
    match (stack_room, inventory_space(state)) {
        (Some(true), _) | (_, None) => true,
        (Some(false), Some(_)) => false,
        (None, Some(space)) => space.free() > 0,
    }
}

/// The pads tried when a jump's pad is not in the cell, best first.
const PAD_PRIORITY: &[&str] = &["Spawn", "Center", "Left", "Right", "Top", "Bottom", "Up", "Down"];

/// The best pad among `available` (lower-case names, as the game's map is read), `Spawn` when
/// none of the standard ones is there.
pub fn fallback_pad(available: &std::collections::HashSet<String>) -> &'static str {
    PAD_PRIORITY
        .iter()
        .find(|p| available.contains(&p.to_ascii_lowercase()))
        .copied()
        .unwrap_or("Spawn")
}

/// The pad to move to instead of `wanted`, when the cell's pads are known and `wanted` is not
/// one of them. A jump to a pad a cell lacks leaves the player stuck off the walkable area.
pub fn corrected_pad(available: &std::collections::HashSet<String>, wanted: &str) -> Option<&'static str> {
    if available.is_empty() || available.contains(&wanted.trim().to_ascii_lowercase()) {
        return None;
    }
    Some(fallback_pad(available))
}

/// After a jump to `cell` and `pad`: reads which pads the cell has (one game read per pad,
/// `isNull world.map.<Pad>`), keeps them in the state, and moves to the best one when `pad` is not
/// there. Returns the pad it moved to. Does nothing when the player is not in `cell`. The move
/// is paced and takes over like any other jump ([`crate::engine::movement`]).
pub fn correct_pad_after_jump(bot: &std::sync::Arc<crate::Bot>, cell: &str, pad: &str) -> Option<&'static str> {
    crate::engine::movement::correct_pad_here(bot, cell, pad)
}

pub use crate::game::state::{ShopInfo, ShopItem};

/// The shop the game last opened (from its `loadShop` answer), or `None` before any.
pub fn shop(state: &GameState) -> Option<ShopInfo> {
    state.shop.read().clone()
}

/// A listing of the open shop: by `item_id` (and `shop_item_id`, when given) if given, which
/// picks one of several listings of a name; otherwise the first listing named `name` (any case).
pub fn shop_item(state: &GameState, name: &str, item_id: Option<i32>, shop_item_id: Option<i32>) -> Option<ShopItem> {
    let shop = state.shop.read();
    let items = &shop.as_ref()?.items;
    match item_id {
        Some(id) => items
            .iter()
            .find(|i| i.item_id == id && shop_item_id.is_none_or(|s| i.shop_item_id == s))
            .cloned(),
        None => items.iter().find(|i| i.name.eq_ignore_ascii_case(name.trim())).cloned(),
    }
}

/// One thing the game requires before a purchase. `met` is `None` when BeastQuest's state does
/// not hold what it needs (reputation, class points, quest progress); the game still checks it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requirement {
    pub kind: &'static str,
    pub text: String,
    pub met: Option<bool>,
}

/// What buying `qty` purchases of `item` requires of the player `p`: level, membership, the
/// price in gold or AC, and (not checkable here) reputation, class points and quest progress.
pub fn shop_requirements(p: &PlayerSnapshot, item: &ShopItem, qty: i32) -> Vec<Requirement> {
    let mut out = Vec::new();
    let mut add = |kind, text: String, met| out.push(Requirement { kind, text, met });
    if item.level > 1 {
        add("level", format!("level {} (you are {})", item.level, p.level), Some(p.level >= item.level));
    }
    if item.member {
        add("member", "membership".into(), Some(p.member));
    }
    let price = item.cost.saturating_mul(i64::from(qty.max(1)));
    if price > 0 {
        let (kind, have, unit) = if item.ac { ("ac", p.coins, "AC") } else { ("gold", p.gold, "gold") };
        add(kind, format!("{price} {unit} (you have {have})"), Some(have >= price));
    }
    if item.faction_id > 1 && item.rep > 0 {
        let who = if item.faction.is_empty() { format!("faction {}", item.faction_id) } else { item.faction.clone() };
        add("reputation", format!("{} reputation with {who}", item.rep), None);
    }
    if item.class_id > 0 && item.class_points > 0 {
        add("class_points", format!("{} class points in class {}", item.class_points, item.class_id), None);
    }
    if item.quest_slot > 0 && item.quest_value > 0 {
        add("quest_progress", format!("quest progress {} in slot {}", item.quest_value, item.quest_slot), None);
    }
    out
}

/// The requirements known to be unmet, in plain words ("level 60 (you are 40), membership"),
/// or empty when none is.
pub fn unmet(reqs: &[Requirement]) -> String {
    reqs.iter()
        .filter(|r| r.met == Some(false))
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Why buying `qty` of a listing would fail, from the open shop's listing and the player's
/// state, in plain words ("Blade needs level 60 (you are 40), membership"). `None` when nothing
/// known stands in the way: the shop open is not `shop_id` (0 means whichever is open), the
/// listing is not in it, or only unchecked requirements remain (the game decides those).
pub fn buy_blocker(state: &GameState, shop_id: i32, name: &str, item_id: Option<i32>, shop_item_id: Option<i32>, qty: i32) -> Option<String> {
    if shop_id > 0 && state.shop.read().as_ref().is_none_or(|s| s.id != shop_id) {
        return None;
    }
    let listing = shop_item(state, name, item_id, shop_item_id)?;
    let per = listing.qty.max(1);
    let purchases = qty.max(1).saturating_add(per - 1) / per;
    let missing = unmet(&shop_requirements(&state.snapshot(), &listing, purchases));
    (!missing.is_empty()).then(|| format!("{} needs {missing}", listing.name))
}

#[cfg(test)]
#[path = "world_tests.rs"]
mod tests;
