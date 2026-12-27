//! Which shop sells a pick, how it is reached, and which of its listings may be bought (RF design
//! 7.2, 7.3, EN5). Listings are the ones the game last sent for that shop (its shop answer),
//! held by the caller; nothing here opens a shop.

use super::model::{Facts, Kind, Pick, Player, Slot, norm};
use crate::engine::world;
use crate::game::state::{PlayerSnapshot, ShopItem};
use std::collections::{BTreeMap, BTreeSet};

/// The enhancement shop that sells `pick` for `slot` at the player's `level`: the type's normal
/// shop (the second one from the level switch, 50), the type's Awe shop, or the slot's Forge
/// shop. `None` when no known shop sells it (Adventurer, Armsman, a pick that is not for the
/// slot).
pub fn shop_for(facts: &Facts, slot: Slot, pick: &Pick, level: i32) -> Option<i32> {
    match pick {
        Pick::Normal { pattern } => {
            let t = facts.type_by_pattern(*pattern)?;
            if level >= facts.level_switch {
                t.shop_from_switch
            } else {
                t.shop
            }
        }
        Pick::Awe { pattern, .. } => (slot == Slot::Weapon)
            .then(|| facts.type_by_pattern(*pattern)?.awe_shop)
            .flatten(),
        Pick::ForgePlain | Pick::ForgeSpecial { .. } => facts.forge.slot(slot).map(|f| f.shop),
    }
}

/// Every enhancement shop id the facts know (normal, Awe and Forge), for the guards that treat
/// an enhancement shop like a purchase.
pub fn known_shop_ids(facts: &Facts) -> BTreeSet<i32> {
    let mut ids: BTreeSet<i32> = facts
        .types
        .iter()
        .flat_map(|t| [t.shop, t.shop_from_switch, t.awe_shop])
        .flatten()
        .collect();
    ids.extend(
        Slot::SHARED
            .into_iter()
            .filter_map(|s| facts.forge.slot(s))
            .map(|f| f.shop),
    );
    ids
}

/// How a shop is reached under the owner's rule. Built for D2 option A (the recommended default
/// until the owner answers): join the shop's own map first. A shop whose map is not known yet is
/// shown in the plan and never opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Join this map (private room), then open the shop.
    Map(String),
    /// The map this shop is opened from is not known yet: preview only.
    PreviewOnly,
}

/// The map a shop is opened from: the Forge map from the facts, or a map learned on this install
/// (`homes`: shop id to map name, from watching the game open its own shops).
pub fn home(facts: &Facts, shop_id: i32, homes: &BTreeMap<i32, String>) -> Option<String> {
    if Slot::SHARED
        .into_iter()
        .filter_map(|s| facts.forge.slot(s))
        .any(|f| f.shop == shop_id)
    {
        return Some(facts.forge.map.clone());
    }
    homes
        .get(&shop_id)
        .map(|m| m.trim())
        .filter(|m| !m.is_empty())
        .map(str::to_string)
}

pub fn reach(facts: &Facts, shop_id: i32, homes: &BTreeMap<i32, String>) -> Reach {
    home(facts, shop_id, homes).map_or(Reach::PreviewOnly, Reach::Map)
}

/// Why a listing may not be bought (EN5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The listing's level is above the player's.
    AboveLevel { level: i32 },
    /// A members-only listing, and the player is not a member.
    MembersOnly,
    /// Priced in AC: never bought.
    PricedInAc,
}

impl Refusal {
    pub fn text(&self) -> String {
        match self {
            Self::AboveLevel { level } => format!("level {level} is above yours"),
            Self::MembersOnly => "members only".into(),
            Self::PricedInAc => "priced in AC".into(),
        }
    }
}

/// Why `item` may not be bought by `player`, or `None` when it may. The level and member rules
/// are the shop requirements every purchase reads ([`world::shop_requirements`]). An AC listing
/// is refused before them, whatever the player holds: those requirements would pass an AC price
/// the player can pay, and auto-enhance never spends AC. Gold is not a refusal here: the plan
/// shows the price, and the purchase checks gold and the daily cap when it happens.
pub fn refusal(item: &ShopItem, player: Player) -> Option<Refusal> {
    if item.ac {
        return Some(Refusal::PricedInAc);
    }
    let who = PlayerSnapshot {
        level: player.level,
        member: player.member,
        ..PlayerSnapshot::default()
    };
    let reqs = world::shop_requirements(&who, item, 1);
    let unmet = |kind: &str| reqs.iter().any(|r| r.kind == kind && r.met == Some(false));
    if unmet("member") {
        Some(Refusal::MembersOnly)
    } else if unmet("level") {
        Some(Refusal::AboveLevel { level: item.level })
    } else {
        None
    }
}

/// Whether a listing sells `pick` for `slot`, by its type and name (the rule and its words are
/// in the facts file, unconfirmed against the live game).
pub fn matches(facts: &Facts, slot: Slot, pick: &Pick, item: &ShopItem) -> bool {
    if !item
        .category
        .trim()
        .eq_ignore_ascii_case(facts.listings.category.trim())
    {
        return false;
    }
    let name = norm(&item.name);
    let has = |word: &str| {
        let w = norm(word);
        !w.is_empty() && name.contains(&w)
    };
    match pick {
        Pick::Normal { .. } => has(facts.listings.slot_word(slot)),
        Pick::Awe { proc_id: id, .. } | Pick::ForgeSpecial { id } => facts
            .special_by_id(slot, *id)
            .is_some_and(|s| has(&s.label)),
        Pick::ForgePlain => {
            has(&facts.listings.forge_word)
                && !facts
                    .specials
                    .iter()
                    .filter(|s| s.slot == slot && s.kind == Kind::Forge)
                    .any(|s| has(&s.label))
        }
    }
}

/// The map a normal shop is opened from, when it was seen to open and sell there.
pub fn proven_home(facts: &Facts, shop_id: i32) -> Option<&str> {
    let home = facts.homes.iter().find(|h| h.shop == shop_id && h.proven)?;
    Some(&home.map)
}

/// The listing to buy for `pick`: of the listings that sell it and that the player may buy, the
/// highest level (a members-only one first on a tie, for a member). `Err` holds why each
/// listing that sells it was refused (empty: none sells it).
pub fn best_listing(
    facts: &Facts,
    slot: Slot,
    pick: &Pick,
    items: &[ShopItem],
    player: Player,
) -> Result<ShopItem, Vec<Refusal>> {
    let mut refused = Vec::new();
    let mut best: Option<&ShopItem> = None;
    for item in items.iter().filter(|i| matches(facts, slot, pick, i)) {
        if let Some(r) = refusal(item, player) {
            refused.push(r);
            continue;
        }
        let better = best.is_none_or(|b| (item.level, item.member) > (b.level, b.member));
        if better {
            best = Some(item);
        }
    }
    best.cloned().ok_or(refused)
}
