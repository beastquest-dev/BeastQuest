//! Class routes use the planner's facts for costs and the library for game IDs.
use super::facts::{Facts, Way};
use super::goals::Options;
use super::plan::Source;
use super::run::HELD_BACK;
use super::spots::Spot;
use crate::control::permit::{Right, Rights};
use crate::engine::chain_act::{ChainAction as Action, Part, listing};
use crate::gbot::{BotConfig, same_name};
use crate::script_library::chain::{ChainStep, FarmSection, QuestChain};
use crate::script_library::data::RefData;
use crate::state::SimpleItem;
use std::collections::BTreeSet;

/// Passed by reference to one synchronous start. A different load, login or
/// permission set between loading and starting must never inherit this approval.
pub struct ClassStart {
    pub(crate) held: Rights,
    pub(crate) consumption: Option<Consumption>,
    login: String,
    expected: String,
    allowance: u64,
}

impl ClassStart {
    pub(crate) fn new(config: &BotConfig, login: &str, allowance: u64) -> Result<Self, String> {
        let mut held = HELD_BACK;
        for (_, line) in listing(&config.commands) {
            held = held.without(if line.shop.is_some() { Right::Shop } else { Right::Bank });
        }
        Ok(Self {
            held,
            consumption: None,
            login: login.into(),
            expected: config.to_hash_json().map_err(|e| e.to_string())?,
            allowance,
        })
    }

    pub(crate) fn check(&self, config: &BotConfig, login: &str, held: Rights) -> Result<u64, String> {
        if self.login != login || self.expected != config.to_hash_json().map_err(|e| e.to_string())? {
            return Err("The character or class steps changed before starting.".into());
        }
        if !held.has(Right::Trade)
            || !held.has(Right::Packets)
            || [Right::Shop, Right::Bank]
                .iter()
                .any(|&r| held.has(r) != self.held.has(r))
        {
            return Err("These class steps need permission to use the shop or bank.".into());
        }
        Ok(self.allowance)
    }
}

fn line(action: Action, map: &str) -> ChainStep {
    let mut step = ChainStep::new(0, map);
    step.action = Some(action);
    step
}

fn shop(data: &RefData, name: &str, way: &Way) -> Result<ChainStep, String> {
    let key = |s: &str| {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let mut matches = data.shops.iter().filter_map(|s| {
        if s.id <= 0
            || crate::script_library::risk::blocked_shop(s.id).is_some()
            || !s.items_seen.iter().any(|i| same_name(name, i))
        {
            return None;
        }
        let map = s
            .maps
            .iter()
            .find(|m| !m.is_empty() && way.maps.iter().any(|w| key(w) == key(m)))?;
        Some((s.id, map))
    });
    let Some((shop, map)) = matches.next() else {
        return Err(format!("No shop number and map are known for {name} at this price."));
    };
    if matches.next().is_some() {
        return Err(format!("More than one shop matches {name} here."));
    }
    let ac = way.ac_price.ok_or("The AC price is unknown.")? > 0;
    let cost = if ac { way.ac_price } else { way.gold.or(Some(0)) };
    let price = Some(u64::try_from(cost.unwrap_or(-1)).map_err(|_| "The price is invalid.")?);
    let item = name.to_owned();
    let action = match way.kind.as_str() {
        "merge" if !way.items.is_empty() => Action::Merge {
            item,
            shop,
            count: 1,
            ac,
            price,
            eats: way
                .items
                .iter()
                .map(|i| Part {
                    item: i.name.clone(),
                    count: i.count,
                })
                .collect(),
        },
        "shop" if way.items.is_empty() => Action::Buy {
            item,
            shop,
            count: 1,
            ac,
            price,
        },
        _ => return Err("The shop's merge ingredients are unclear.".into()),
    };
    Ok(line(action, map))
}

fn wearable(category: &str, slot: &str) -> bool {
    crate::engine::enhance::Slot::of_item(category, slot).is_some()
        || matches!(
            category.trim().to_ascii_lowercase().as_str(),
            "weapon"
                | "armor"
                | "armour"
                | "costume"
                | "pet"
                | "battle pet"
                | "amulet"
                | "necklace"
                | "shield"
                | "ground"
                | "miscellaneous gear"
        )
        || matches!(
            slot.to_ascii_lowercase().as_str(),
            "ar" | "co" | "he" | "ba" | "pe" | "am" | "ga" | "pet" | "armor" | "cape" | "helm"
        )
}

fn valuable(item: &SimpleItem) -> bool {
    let slot = item
        .raw
        .as_ref()
        .and_then(|v| v.get("sES"))
        .and_then(|s| s.as_str())
        .unwrap_or("");
    item.equipped || wearable(&item.category, slot)
}

/// The class compiler produces at most one merge or one quest per route.
#[derive(Clone)]
pub(crate) struct Consumption {
    quest: Option<i32>,
    parts: Vec<Part>,
    pub(crate) line: String,
    approved: bool,
}

impl Consumption {
    fn quest(id: i32, name: &str, parts: Vec<Part>) -> Self {
        let what = parts
            .iter()
            .map(|p| format!("{} {}", p.count, p.item))
            .collect::<Vec<_>>()
            .join(", ");
        Self {
            quest: Some(id),
            parts,
            line: format!("Turn in quest {id} for {name}, using up {what}"),
            approved: false,
        }
    }

    pub(super) fn from_chain(chain: &QuestChain, options: &Options) -> Option<Self> {
        let steps = chain.steps.iter().chain(chain.farm.iter().flat_map(|f| &f.steps));
        let mut use_up = if let Some(action @ Action::Merge { eats, .. }) = steps
            .clone()
            .find_map(|s| s.action.as_ref().filter(|a| matches!(a, Action::Merge { .. })))
        {
            Self {
                quest: None,
                parts: eats.clone(),
                line: action.describe(),
                approved: false,
            }
        } else {
            let name = chain.drops.as_ref()?.keep.first()?;
            let id = steps.clone().find(|s| s.quest > 0)?.quest;
            Self::quest(
                id,
                name,
                steps
                    .filter(|s| s.quest == id)
                    .map(|s| Part {
                        item: s.item.clone(),
                        count: s.count,
                    })
                    .collect(),
            )
        };
        use_up.approved = options.approved_purchases.contains(&use_up.line);
        Some(use_up)
    }

    fn check<'a>(&self, held: impl Iterator<Item = &'a SimpleItem>) -> Result<(), String> {
        for item in held.filter(|i| self.parts.iter().any(|p| same_name(&p.item, &i.name))) {
            if item.equipped {
                return Err(format!("Take off {} before using it as an ingredient.", item.name));
            }
            if !self.approved && valuable(item) {
                return Err(format!("Approve this first: {}", self.line));
            }
        }
        Ok(())
    }

    pub(crate) fn turn_in(
        &self,
        ctx: &crate::commands::CommandContext<'_>,
        cmd: &crate::gbot::BotCommand,
    ) -> Result<(), String> {
        let crate::gbot::BotCommand::CompleteQuest { quest_id, item_id, qty } = *cmd else {
            return Err("Expected a quest turn-in.".into());
        };
        if self.quest != Some(quest_id) {
            return Err("The class quest changed.".into());
        }
        // The same predicate is polled for the answer. Only check and log the
        // ingredients before the send, while they are still in the bag.
        let checked = std::cell::OnceCell::new();
        crate::commands::quest::complete_quest_checked(
            ctx.bot,
            ctx.flash,
            ctx.running,
            quest_id,
            item_id,
            qty,
            ctx.config.exit_combat_before_quest,
            ctx.config.bot_delay,
            &|| {
                checked.get_or_init(|| self.before(ctx, cmd)).is_ok()
                    && ctx.is_running()
                    && ctx.bot.is_logged_in()
                    && ctx.username.eq_ignore_ascii_case(&ctx.bot.state.username_lower())
            },
        );
        checked.into_inner().unwrap_or(Ok(()))
    }

    pub(crate) fn before(
        &self,
        ctx: &crate::commands::CommandContext<'_>,
        cmd: &crate::gbot::BotCommand,
    ) -> Result<(), String> {
        use crate::gbot::BotCommand;
        match cmd {
            BotCommand::CompleteQuest { quest_id, .. } if Some(*quest_id) == self.quest => {
                for part in &self.parts {
                    if ctx
                        .flash
                        .call_bool("isEquipped", &[crate::host::FlashArg::from(part.item.as_str())])
                        .unwrap_or(true)
                    {
                        return Err(format!("Take off {} before turning in this quest.", part.item));
                    }
                }
            }
            BotCommand::ChainAct {
                action: Action::Merge { .. },
            } if self.quest.is_none() => {}
            _ => return Ok(()),
        }
        self.check(ctx.bot.state.inventory.read().iter())?;
        ctx.bot.logs.push_script(self.line.clone());
        Ok(())
    }
}

/// The exact lines shown and saved by the owner's checkboxes, including gold
/// merges and quest turn-ins that would consume equipment.
pub fn purchases(data: &RefData, facts: &dyn Facts, name: &str, held: &[SimpleItem]) -> BTreeSet<String> {
    let gear = |part: &str| {
        held.iter().any(|i| same_name(part, &i.name) && valuable(i))
            || data.item(part).is_some_and(|i| wearable(&i.kind, ""))
            || facts.class(part).is_some()
    };
    let mut lines: BTreeSet<_> = facts
        .ways(name)
        .iter()
        .filter(|w| !w.rare && (w.ac_price.is_some_and(|p| p > 0) || w.items.iter().any(|p| gear(&p.name))))
        .filter_map(|w| shop(data, name, w).ok()?.action.map(|a| a.describe()))
        .collect();
    if let Some(class) = facts.class(name) {
        for q in class.quests.iter().filter_map(|id| data.quest(*id)) {
            if q.requirements.iter().any(|p| gear(&p.name)) {
                let parts = q
                    .requirements
                    .iter()
                    .map(|p| Part {
                        item: p.name.clone(),
                        count: p.count,
                    })
                    .collect();
                lines.insert(Consumption::quest(q.id, name, parts).line);
            }
        }
    }
    lines
}

pub(super) fn allowance(chain: &QuestChain, options: &Options, reserved: u64) -> Result<u64, String> {
    let mut cost = 0u64;
    for a in chain.steps.iter().filter_map(|s| s.action.as_ref()) {
        let Some(m) = a.listed() else { continue };
        if m.shop.is_none() && !options.bank_moves {
            return Err("Bank moves are off.".into());
        }
        if m.ac {
            cost = cost
                .checked_add(m.price.ok_or("Unknown AC price.")?)
                .ok_or("Invalid AC total.")?;
            if cost == 0 || cost > (options.ac_limit.max(0) as u64).saturating_sub(reserved) {
                return Err("This purchase exceeds your remaining AC limit.".into());
            }
            if !options.approved_purchases.contains(&a.describe()) {
                return Err(format!("Approve this purchase first: {}", a.describe()));
            }
        }
    }
    Ok(cost)
}

fn hunt(data: &RefData, item: &str, count: u32, quest: i32) -> Result<ChainStep, String> {
    let sources = data.drop_sources(item);
    let source = sources
        .first()
        .ok_or_else(|| format!("No drop location is known for {item}."))?;
    let mut step = ChainStep::new(quest, &source.map);
    step.monsters = sources
        .iter()
        .filter(|d| d.map == source.map)
        .map(|d| d.monster.clone())
        .collect();
    step.item = item.into();
    step.count = count;
    step.temp = quest > 0 && data.item(item).is_some_and(|i| i.temp);
    Ok(step)
}

/// Whether `items` hold the class `name`. A class's quantity is its class points, which are 0 for
/// a fresh class, so a class is owned when it is there at all.
pub(crate) fn owns(items: &[SimpleItem], name: &str) -> bool {
    items.iter().any(|i| i.category.eq_ignore_ascii_case("Class") && same_name(&i.name, name))
}

#[derive(Default, Clone)]
pub(super) struct Bags {
    pub bag: Vec<SimpleItem>,
    pub bank: Vec<SimpleItem>,
    pub free: Option<i32>,
    pub bank_free: Option<i32>,
}

impl Bags {
    fn need(
        &self,
        steps: &mut Vec<ChainStep>,
        data: &RefData,
        name: &str,
        count: u32,
        quest: i32,
        options: &Options,
    ) -> Result<(), String> {
        let qty = |items: &[SimpleItem]| {
            let qty = items.iter().find(|i| same_name(&i.name, name)).map_or(0, |i| i.qty.max(0) as u32);
            qty.max(u32::from(owns(items, name)))
        };
        if self.bag.iter().any(|i| i.equipped && same_name(&i.name, name)) {
            return Err(format!("Take off {name} before using it as an ingredient."));
        }
        let have = qty(&self.bag);
        if have >= count && quest == 0 {
            return Ok(());
        }
        let bank = qty(&self.bank);
        if have < count && bank > 0 && options.bank_moves {
            steps.push(line(
                Action::BankOut {
                    item: name.into(),
                    count: None,
                },
                "",
            ));
            if quest == 0 && bank.saturating_add(have) >= count {
                return Ok(());
            }
        }
        steps.push(hunt(data, name, count, quest)?);
        Ok(())
    }

    /// Reserve one slot per incoming stack, including the result of a merge.
    pub fn prepare(&self, chain: &mut QuestChain, name: &str, options: &Options) -> Result<(), String> {
        if let Some(use_up) = Consumption::from_chain(chain, options) {
            use_up.check(self.bag.iter().chain(&self.bank))?;
        }
        let mut needed = vec![name];
        for s in chain.steps.iter().chain(chain.farm.iter().flat_map(|f| &f.steps)) {
            if !s.item.is_empty() && !s.temp {
                needed.push(&s.item);
            }
            if let Some(Action::BankOut { item, .. }) = &s.action {
                needed.push(item);
            }
            if let Some(Action::Merge { eats, .. }) = &s.action {
                needed.extend(eats.iter().map(|p| p.item.as_str()));
            }
        }
        needed.sort_by_key(|i| crate::gbot::name_key(i));
        needed.dedup_by(|a, b| same_name(a, b));
        let slots = needed
            .iter()
            .filter(|n| !self.bag.iter().any(|i| same_name(&i.name, n)))
            .count() as i32;
        if slots == 0 {
            return Ok(());
        }
        let short = slots - self.free.ok_or("The game has not shown the bag size.")?;
        if short <= 0 {
            return Ok(());
        }
        if self.bank_free == Some(0) {
            return Err("Your bag and bank are both full.".into());
        }
        if !options.bank_moves {
            return Err("Your bag is full and bank moves are off.".into());
        }
        if self.bank_free.unwrap_or(0) < short {
            return Err("There is not enough room in your bag and bank.".into());
        }
        let moves: Vec<_> = self
            .bag
            .iter()
            .filter(|i| {
                !i.equipped
                    && i.qty > 0
                    && !i.name.is_empty()
                    && !i.category.eq_ignore_ascii_case("Class")
                    && !needed.iter().any(|n| same_name(&i.name, n))
                    && self.bag.iter().filter(|b| same_name(&i.name, &b.name)).count() == 1
            })
            .take(short as usize)
            .map(|i| {
                line(
                    Action::BankIn {
                        item: i.name.clone(),
                        count: None,
                    },
                    "",
                )
            })
            .collect();
        if moves.len() != short as usize {
            return Err("Your bag is full and no safe bank move makes enough room.".into());
        }
        chain.steps.splice(..0, moves);
        Ok(())
    }
}

pub(super) fn rank(name: &str, spot: &Spot, banked: bool) -> QuestChain {
    let mut chain = QuestChain::new(&format!("AIO Beast: rank {name} at {}", spot.label()));
    chain.version = 2;
    if banked {
        chain.steps.push(line(
            Action::BankOut {
                item: name.into(),
                count: None,
            },
            "",
        ));
    }
    chain.steps.push(line(Action::Wear { item: name.into() }, ""));
    let mut hunt = ChainStep::new(0, &spot.map);
    hunt.cell.clone_from(&spot.room);
    hunt.pad.clone_from(&spot.pad);
    hunt.monsters.clone_from(&spot.monsters);
    hunt.rank = 10;
    chain.farm = Some(FarmSection {
        steps: vec![hunt],
        passes: 1,
    });
    chain
}

pub(super) fn routes(
    name: &str,
    sources: &[Source],
    facts: &dyn Facts,
    options: &Options,
    data: &RefData,
    bags: &Bags,
) -> Result<Vec<QuestChain>, String> {
    let mut chains = Vec::new();
    let mut why = format!("No way to get {name} is open yet.");
    for source in sources {
        let make = || -> Result<QuestChain, String> {
            let mut chain = QuestChain::new(&format!("AIO Beast: get {name}"));
            chain.version = 2;
            // A fresh options read can differ from the scan used to plan.
            let required = match source {
                Source::Listing(w) => w.required_choice(facts),
                Source::Quest(id) => super::facts::quest_choice(facts, name)
                    .or_else(|| {
                        data.quest(*id)?
                            .requirements
                            .iter()
                            .find_map(|i| super::facts::ingredient_choice(facts, &i.name))
                    }),
            };
            if let Some(choice) = required.filter(|c| !options.choices.contains(c)) {
                return Err(format!("You have not allowed the choice to {}.", choice.label()));
            }
            match source {
                Source::Listing(w) if w.kind == "drop" => chain.steps.push(hunt(data, name, 1, 0)?),
                Source::Listing(w) => {
                    let buy = shop(data, name, w)?;
                    for part in &w.items {
                        bags.need(&mut chain.steps, data, &part.name, part.count, 0, options)?;
                    }
                    chain.steps.push(buy);
                }
                Source::Quest(id) => {
                    let id = *id;
                    let q = data.quest(id).ok_or("The class quest is missing.")?;
                    let mut hunt = Vec::new();
                    chain.drops = Some(crate::drop_filter::DropFilter {
                        keep: vec![name.into()],
                        ..Default::default()
                    });
                    for part in &q.requirements {
                        bags.need(&mut hunt, data, &part.name, part.count, id, options)?;
                    }
                    let (mut moves, mut lines): (Vec<_>, Vec<_>) = hunt.into_iter().partition(|s| s.action.is_some());
                    chain.steps.append(&mut moves);
                    if lines.is_empty() {
                        return Err(format!("No quest location is known for {}.", q.name));
                    }
                    if q.rewards.len() > 1 {
                        let reward = data
                            .item(name)
                            .and_then(|i| i32::try_from(i.id).ok())
                            .ok_or("The reward ID is unknown.")?;
                        for s in &mut lines {
                            s.reward = reward;
                        }
                    }
                    if q.once {
                        chain.steps.append(&mut lines);
                    } else {
                        chain.farm = Some(FarmSection {
                            steps: lines,
                            passes: 1,
                        });
                    }
                }
            }
            chain.compile()?;
            Ok(chain)
        };
        match make() {
            Ok(chain) if !chains.contains(&chain) => chains.push(chain),
            Err(e) => why = e,
            _ => {}
        }
    }
    if chains.is_empty() { Err(why) } else { Ok(chains) }
}
