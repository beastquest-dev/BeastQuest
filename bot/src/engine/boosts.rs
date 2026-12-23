//! Owned gear only. The sMeta format comes from saved item records.
//! No boosted item has been read live yet. Never use the truncated metaValues.

use crate::state::{SimpleItem, equip_slot_group};
use std::cmp::Ordering;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal<'a> {
    AllDamage,
    Race(&'a str),
    Gold,
    Experience,
    Reputation,
    ClassPoints,
}

#[derive(Default, Debug, PartialEq)]
pub struct Boost {
    pub percent: f64,
    pub unclear: bool,
}

/// Unknown keys count only for an exact target race, including less common races like Orc.
pub fn parse(meta: &str, goal: Goal<'_>) -> Boost {
    let mut result = Boost::default();
    for token in meta.split(',') {
        let Some((key, value)) = token.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let kind = match key.to_ascii_lowercase().as_str() {
            "dmgall" | "alldmg" => Goal::AllDamage,
            "gold" => Goal::Gold,
            "exp" | "xp" => Goal::Experience,
            "rep" => Goal::Reputation,
            "cp" => Goal::ClassPoints,
            "dmg" | "all" => {
                result.unclear = true;
                continue;
            }
            "" | "anim" | "chance" | "offsetx" | "offsety" => continue,
            _ if matches!(goal, Goal::Race(race) if key.eq_ignore_ascii_case(race.trim())) => goal,
            _ => continue,
        };
        // Defensive ceiling, not a claim about a game limit. Never stack duplicate tags.
        if kind == goal
            && let Ok(multiplier) = value.trim().parse::<f64>()
            && multiplier > 1.0
            && multiplier <= 10.0
        {
            result.percent = result.percent.max((multiplier - 1.0) * 100.0);
        }
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Location {
    Inventory,
    Bank,
    House,
}

#[derive(Clone, Copy, Debug)]
pub struct Owned<'a> {
    pub item: &'a SimpleItem,
    pub location: Location,
}

impl Owned<'_> {
    pub fn equipped(self) -> bool {
        self.location == Location::Inventory && self.item.equipped
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Pick<'a> {
    pub gear: Owned<'a>,
    pub percent: f64,
}

fn compare(a: &Pick<'_>, b: &Pick<'_>) -> Ordering {
    let (x, y) = (a.gear.item, b.gear.item);
    b.percent
        .total_cmp(&a.percent)
        .then_with(|| b.gear.equipped().cmp(&a.gear.equipped()))
        .then_with(|| a.gear.location.cmp(&b.gear.location))
        .then_with(|| x.name.to_lowercase().cmp(&y.name.to_lowercase()))
        .then_with(|| x.id.cmp(&y.id))
        .then_with(|| x.char_item_id.cmp(&y.char_item_id))
}

#[derive(Debug)]
pub struct SlotPicks<'a> {
    pub slot: &'static str,
    pub best: Pick<'a>,
    pub runner_up: Option<Pick<'a>>,
}

#[derive(Default, Debug)]
pub struct Suggestions<'a> {
    pub slots: Vec<SlotPicks<'a>>,
    pub unclear: Vec<Owned<'a>>,
}

#[derive(Clone, Copy)]
pub struct Wardrobe<'a> {
    pub inventory: &'a [SimpleItem],
    pub bank: &'a [SimpleItem],
    pub house: &'a [SimpleItem],
    pub level: i32,
    pub member: bool,
}

impl<'a> Wardrobe<'a> {
    pub fn suggest(self, goal: Goal<'_>) -> Suggestions<'a> {
        let mut slots = BTreeMap::<_, SlotPicks>::new();
        let mut unclear = vec![];
        for (location, items) in [
            (Location::Inventory, self.inventory),
            (Location::Bank, self.bank),
            (Location::House, self.house),
        ] {
            for item in items {
                if item.qty <= 0
                    || item.id <= 0
                    || item.name.trim().is_empty()
                    || item.level.max(item.enh_level) > self.level
                    || (item.member && !self.member)
                    || item.meta.is_empty()
                {
                    continue;
                }
                let slot = equip_slot_group(&item.category);
                if slot.is_empty() {
                    continue;
                }
                let gear = Owned { item, location };
                let boost = parse(&item.meta, goal);
                if boost.unclear {
                    unclear.push(gear);
                }
                if boost.percent == 0.0 {
                    continue;
                }
                let mut pick = Pick {
                    gear,
                    percent: boost.percent,
                };
                if let Some(row) = slots.get_mut(slot) {
                    if compare(&pick, &row.best).is_lt() {
                        std::mem::swap(&mut pick, &mut row.best);
                    }
                    if row
                        .runner_up
                        .is_none_or(|second| compare(&pick, &second).is_lt())
                    {
                        row.runner_up = Some(pick);
                    }
                } else {
                    slots.insert(
                        slot,
                        SlotPicks {
                            slot,
                            best: pick,
                            runner_up: None,
                        },
                    );
                }
            }
        }
        Suggestions {
            slots: slots.into_values().collect(),
            unclear,
        }
    }

    /// Keep the strongest all-damage item fixed. No assumption about stacking.
    pub fn all_and_race(self, race: &str) -> Option<[SlotPicks<'a>; 2]> {
        let strongest = |a: &SlotPicks<'_>, b: &SlotPicks<'_>| compare(&a.best, &b.best);
        let all = self
            .suggest(Goal::AllDamage)
            .slots
            .into_iter()
            .min_by(strongest)?;
        let target = self
            .suggest(Goal::Race(race))
            .slots
            .into_iter()
            .filter(|row| row.slot != all.slot)
            .min_by(strongest)?;
        Some([all, target])
    }
}

#[cfg(test)]
mod tests;
