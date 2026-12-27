//! What a quest chain line can do besides quests and hunts: buy, merge, bank, wear and rank.
//! There is no sell, trade or delete: the format cannot say them.

use crate::script_library::chain::{FARM_LABEL, PASS_VAR};
use serde::{Deserialize, Serialize};

use super::gbot::{BotCommand, StatementKind};

fn one() -> u32 {
    1
}

/// One item a merge takes from the bag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub item: String,
    #[serde(default = "one")]
    pub count: u32,
}

/// One purchase, merge or bank move a run will make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed<'a> {
    pub action: &'static str,
    pub item: &'a str,
    /// How many to own, bag and bank together (buy, merge), or how many to move. `None` is all.
    pub count: Option<u32>,
    pub shop: Option<i32>,
    /// Priced in ACs, not gold.
    pub ac: bool,
    /// Price of one purchase. `None` is "price not known".
    pub price: Option<u64>,
    /// How often the run reaches the step.
    pub repeat: Repeat,
}

/// A step in the farm section runs again on every pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Once,
    EachPass,
    UpTo(u32),
}

impl Repeat {
    /// What the review list adds after the move.
    pub fn note(self) -> String {
        match self {
            Self::Once => String::new(),
            Self::EachPass => ", each pass".into(),
            Self::UpTo(n) => format!(", up to {n} times"),
        }
    }
}

/// Every purchase, merge and bank move in the steps a run will send, with its step number.
pub fn listing(commands: &[BotCommand]) -> Vec<(usize, Listed<'_>)> {
    let farm = farm_steps(commands);
    commands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| match c {
            BotCommand::ChainAct { action } => action.listed().map(|mut l| {
                if let Some((steps, repeat)) = &farm
                    && steps.contains(&i)
                {
                    l.repeat = *repeat;
                }
                (i + 1, l)
            }),
            _ => None,
        })
        .collect()
}

/// Where the compiled farm loop is, and how often it runs.
fn farm_steps(commands: &[BotCommand]) -> Option<(std::ops::Range<usize>, Repeat)> {
    let start = commands
        .iter()
        .position(|c| matches!(c, BotCommand::Label { name } if name == FARM_LABEL))?;
    let end = start
        + commands[start..]
            .iter()
            .position(|c| matches!(c, BotCommand::GotoLabel { name } if name == FARM_LABEL))?;
    let passes = commands[start..end].iter().find_map(|c| match c {
        BotCommand::Statement {
            kind: StatementKind::IntLessThan,
            value1,
            value2,
        } if value1 == PASS_VAR => value2.parse::<u32>().ok(),
        _ => None,
    });
    let repeat = match passes {
        Some(1) => Repeat::Once,
        Some(n) => Repeat::UpTo(n),
        None => Repeat::EachPass,
    };
    Some((start..end, repeat))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChainAction {
    /// Buy from a shop until you own `count`, bag and bank together.
    Buy {
        shop: i32,
        item: String,
        #[serde(default = "one")]
        count: u32,
        /// The shop prices it in ACs. Refused without an AC allowance that covers it.
        #[serde(default)]
        ac: bool,
        /// Price of one purchase as listed when the chain was written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        price: Option<u64>,
    },
    /// Like `buy`, at a merge shop: the listed items are used up.
    Merge {
        shop: i32,
        item: String,
        #[serde(default = "one")]
        count: u32,
        eats: Vec<Part>,
        #[serde(default)]
        ac: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        price: Option<u64>,
    },
    /// Move an item from the bag to the bank. No count means all of it.
    BankIn {
        item: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
    },
    BankOut {
        item: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
    },
    /// Wear a class or an item from the bag.
    Wear { item: String },
    /// Jump back to `label` while the worn class is below `rank`. Written by the chain compiler
    /// for a farm line with a `rank`.
    RankAgain { rank: u32, label: String },
    /// End the run unless `count` of the item arrived. Written by the chain compiler after the
    /// map clicks that should give it.
    Need {
        item: String,
        count: u32,
        temp: bool,
        map: String,
    },
    /// Click the map item `id` once and wait until one more of the item arrives, or the game
    /// had its time to answer. Written by the chain compiler; `Need` decides at the end.
    Click { id: i32, item: String, temp: bool },
    /// Stand on `pad` of `cell`, or on a pad the room has. Written by the chain compiler.
    Stand { cell: String, pad: String },
}

impl ChainAction {
    /// The item the action names.
    pub fn item(&self) -> &str {
        match self {
            Self::Buy { item, .. }
            | Self::Merge { item, .. }
            | Self::BankIn { item, .. }
            | Self::BankOut { item, .. }
            | Self::Need { item, .. }
            | Self::Click { item, .. }
            | Self::Wear { item } => item,
            Self::RankAgain { .. } | Self::Stand { .. } => "",
        }
    }

    pub fn shop(&self) -> Option<i32> {
        match self {
            Self::Buy { shop, .. } | Self::Merge { shop, .. } => Some(*shop),
            _ => None,
        }
    }

    /// Whether only the chain compiler writes it. A chain file may not.
    pub fn is_internal(&self) -> bool {
        matches!(
            self,
            Self::RankAgain { .. } | Self::Need { .. } | Self::Click { .. } | Self::Stand { .. }
        )
    }

    /// Whether this spends or moves something the owner is shown before the run.
    pub fn is_move(&self) -> bool {
        !matches!(self, Self::Wear { .. }) && !self.is_internal()
    }

    /// What the owner is shown about this move, or `None` when nothing is bought or moved.
    pub fn listed(&self) -> Option<Listed<'_>> {
        let (action, count, shop, ac, price) = match self {
            Self::Buy {
                shop,
                count,
                ac,
                price,
                ..
            } => ("buy", Some(*count), Some(*shop), *ac, *price),
            Self::Merge {
                shop,
                count,
                ac,
                price,
                ..
            } => ("merge", Some(*count), Some(*shop), *ac, *price),
            Self::BankIn { count, .. } => ("bank in", *count, None, false, None),
            Self::BankOut { count, .. } => ("bank out", *count, None, false, None),
            Self::Wear { .. }
            | Self::RankAgain { .. }
            | Self::Need { .. }
            | Self::Click { .. }
            | Self::Stand { .. } => return None,
        };
        Some(Listed {
            action,
            item: self.item(),
            count,
            shop,
            ac,
            price,
            repeat: Repeat::Once,
        })
    }

    /// Plain words for the review list and the log.
    pub fn describe(&self) -> String {
        let price = |ac: bool, price: Option<u64>| match price {
            Some(p) => format!("{p} {} each purchase", if ac { "ACs" } else { "gold" }),
            None if ac => "costs ACs, price not known".into(),
            None => "price not known".into(),
        };
        let all = |count: Option<u32>| count.map_or("all".to_string(), |c| c.to_string());
        match self {
            Self::Buy {
                shop,
                item,
                count,
                ac,
                price: p,
            } => {
                format!(
                    "Buy {item} until you own {count}, bag and bank together, at shop {shop} ({})",
                    price(*ac, *p)
                )
            }
            Self::Merge {
                shop,
                item,
                count,
                eats,
                ac,
                price: p,
            } => {
                let eats: Vec<String> = eats
                    .iter()
                    .map(|e| format!("{} {}", e.count, e.item))
                    .collect();
                format!(
                    "Merge {item} until you own {count}, bag and bank together, at shop {shop} ({}), using up {} each time",
                    price(*ac, *p),
                    eats.join(", ")
                )
            }
            Self::BankIn { item, count } => format!("Put {} {item} in the bank", all(*count)),
            Self::BankOut { item, count } => format!("Take {} {item} out of the bank", all(*count)),
            Self::Wear { item } => format!("Wear {item}"),
            Self::RankAgain { rank, .. } => format!("Hunt again until the class is rank {rank}"),
            Self::Need {
                item, count, map, ..
            } => format!("Stop unless {count} {item} came from the map {map}"),
            Self::Click { id, item, .. } => format!("Click map item {id} for {item}"),
            Self::Stand { cell, pad } => format!("Stand in {cell}, {pad}"),
        }
    }
}
