//! A simulated game that `.gbot` files can run against. Tests only.
//!
//! It answers the calls the engine makes to the game client and sends the
//! server messages the engine reads. The world is built from the reference
//! tables in `~/Documents/BeastQuest/Data` when they are there, plus what the
//! file itself names: a map, cell, monster, item, quest or shop in a file
//! exists. What the tables don't know is noted, not refused.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, OnceLock, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};

use super::chain_act::ChainAction;
use super::gbot::{BotCommand, BotConfig, IndexOp, StatementKind, WhitelistAction};
use crate::Bot;
use crate::clock;
use crate::game::host::{BotError, FlashArg, FlashHost};
use crate::network::capture::PacketSink;

const HERO: &str = "hero";
const ROOM: i32 = 17;
const MON_HP: i32 = 100;

/// Prints the traffic when `GBOT_SWEEP_TRACE` is set.
fn trace(line: impl FnOnce() -> String) {
    static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("GBOT_SWEEP_TRACE").is_some());
    if *ON {
        eprintln!("{}", line());
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

pub(crate) fn low(s: &str) -> String {
    super::gbot::straight_quotes(s.trim()).to_lowercase()
}

/// `Battleon-1234` is the map `battleon`.
pub(crate) fn map_key(s: &str) -> String {
    low(s).split('-').next().unwrap_or_default().trim().to_string()
}

// ---------------------------------------------------------------- facts

#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub id: i32,
    pub name: String,
    pub kind: String,
    pub ac: bool,
    pub temp: bool,
    pub stack: i32,
    pub member: bool,
    /// The game puts it in the bag without a pickup.
    pub auto: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Quest {
    pub name: String,
    pub once: bool,
    pub slot: i32,
    pub value: i32,
    pub gold: i64,
    pub needs: Vec<(String, i32)>,
    pub gives: Vec<(String, i32)>,
}

#[derive(Default)]
pub(crate) struct Facts {
    items: HashMap<(String, bool), Item>,
    by_id: HashMap<i32, Item>,
    /// Quest items by the short link name some scripts use for them.
    links: HashMap<String, i32>,
    pub quests: HashMap<i32, Quest>,
    shops: HashMap<i32, Vec<String>>,
    drops: HashMap<(String, String), Vec<String>>,
    pub monsters: HashMap<String, Vec<String>>,
}

/// Rows of a table whose fields are quoted; a doubled quote is a quote.
fn rows(name: &str) -> Vec<Vec<String>> {
    let Some(home) = dirs::home_dir() else { return Vec::new() };
    let path = home.join("Documents/BeastQuest/Data").join(name);
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let (mut out, mut row, mut field, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                out.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            _ => field.push(c),
        }
    }
    if !row.is_empty() {
        row.push(field);
        out.push(row);
    }
    if !out.is_empty() {
        out.remove(0);
    }
    out
}

/// `Bone x3; Skull` as names with amounts.
fn counted(s: &str) -> Vec<(String, i32)> {
    s.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match s.rsplit_once(" x") {
            Some((name, n)) if n.parse::<i32>().is_ok() => (name.trim().into(), n.parse().unwrap_or(1).max(1)),
            _ => (s.into(), 1),
        })
        .collect()
}

pub(crate) fn facts() -> &'static Facts {
    static FACTS: OnceLock<Facts> = OnceLock::new();
    FACTS.get_or_init(|| {
        let mut f = Facts::default();
        let at = |r: &[String], i: usize| r.get(i).cloned().unwrap_or_default();
        for r in rows("items.csv") {
            let item = Item {
                id: at(&r, 0).parse().unwrap_or(0),
                name: at(&r, 1).trim().into(),
                kind: at(&r, 2),
                member: at(&r, 3) == "1",
                ac: at(&r, 4) == "1",
                temp: at(&r, 5) == "1",
                stack: at(&r, 6).parse().unwrap_or(1).max(1),
                auto: at(&r, 9).contains("AutoAdd"),
            };
            if item.id > 0 && !item.name.is_empty() {
                f.by_id.entry(item.id).or_insert_with(|| item.clone());
                let link = low(&at(&r, 7));
                if item.temp && !link.is_empty() {
                    f.links.entry(link).or_insert(item.id);
                }
                f.items.entry((low(&item.name), item.temp)).or_insert(item);
            }
        }
        for r in rows("quests.csv") {
            let Ok(id) = at(&r, 0).parse::<i32>() else { continue };
            f.quests.insert(
                id,
                Quest {
                    name: at(&r, 1),
                    once: at(&r, 4) == "true",
                    slot: at(&r, 5).parse().unwrap_or(-1),
                    value: at(&r, 6).parse().unwrap_or(0),
                    gold: at(&r, 9).parse().unwrap_or(0),
                    needs: counted(&at(&r, 11)),
                    gives: counted(&at(&r, 12)),
                },
            );
        }
        for r in rows("shops.csv") {
            if let Ok(id) = at(&r, 0).parse::<i32>() {
                f.shops.insert(id, counted(&at(&r, 2)).into_iter().map(|(n, _)| n).collect());
            }
        }
        for r in rows("monsters-by-map.csv") {
            f.monsters.entry(map_key(&at(&r, 0))).or_default().push(at(&r, 1).trim().into());
        }
        for r in rows("drops-from-scripts.csv") {
            f.drops.entry((map_key(&at(&r, 0)), low(&at(&r, 1)))).or_default().push(at(&r, 2).trim().into());
        }
        f
    })
}

impl Facts {
    /// The item by that name. With `temp` given, the bag asked for is tried
    /// first and the other one second.
    pub fn item(&self, name: &str, temp: Option<bool>) -> Item {
        let first = temp.unwrap_or(false);
        let key = low(name);
        for t in [first, !first] {
            if let Some(it) = self.items.get(&(key.clone(), t)) {
                return it.clone();
            }
        }
        let linked = self.links.get(&key).copied();
        if let Some(id) = key.parse::<i32>().ok().or(linked)
            && let Some(it) = self.by_id.get(&id)
        {
            return it.clone();
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut h);
        Item {
            id: 900_000_000 + (h.finish() % 90_000_000) as i32,
            name: name.trim().into(),
            kind: "Item".into(),
            ac: false,
            temp: first,
            stack: 1000,
            member: false,
            auto: false,
        }
    }
}

// ----------------------------------------------------------------- plan

#[derive(Clone, Debug)]
struct Ask {
    name: String,
    temp: Option<bool>,
    qty: i32,
}

#[derive(Clone, Debug)]
struct Hunted {
    map: String,
    /// `None` when any cell of the map will do.
    cell: Option<String>,
    monster: String,
    item: Option<Ask>,
}

#[derive(Clone, Debug)]
struct MonPlan {
    map: String,
    cell: String,
    name: String,
    id: i32,
    drops: Vec<Ask>,
}

#[derive(Clone, Debug)]
struct Offer {
    shop: i32,
    name: String,
    item_id: i32,
    line: i32,
}

/// What one file expects of the world, read from its steps.
#[derive(Default, Debug)]
pub(crate) struct Plan {
    cells: BTreeMap<String, BTreeSet<String>>,
    mons: Vec<MonPlan>,
    offers: Vec<Offer>,
    asks: BTreeMap<String, Ask>,
    loose: Vec<Ask>,
    quests: BTreeSet<i32>,
    map_items: bool,
    /// Walking onto a transfer spot: (map, cell, number of the spot) to the cell behind it.
    passages: BTreeMap<(String, String, i32), String>,
    /// What clicking a map item gives: (map, number of the map item) to the items the file tests for after it.
    spots: BTreeMap<(String, i32), Vec<Ask>>,
    bag: Vec<String>,
    bank: Vec<String>,
    /// Things the file names that the tables don't have.
    pub notes: BTreeSet<String>,
}

fn number(s: &str) -> i32 {
    s.trim().parse::<i32>().unwrap_or(1).max(1)
}

/// `id'12`, `id.12`, `id:12` and `id-12` ask for a monster by its number.
fn mon_id(asked: &str) -> Option<String> {
    let a = low(asked);
    ["id'", "id.", "id:", "id-"].iter().find_map(|p| a.strip_prefix(p).map(|r| r.trim().to_string()))
}

fn matches(asked: &str, name: &str, id: i32) -> bool {
    if let Some(n) = mon_id(asked) {
        return n == "*" || id.to_string().contains(&n);
    }
    let a = low(asked);
    a.is_empty() || a == "*" || low(name).contains(&a)
}

impl Plan {
    pub fn of(cfgs: &[&BotConfig]) -> Plan {
        let f = facts();
        let mut p = Plan::default();
        let mut hunted: Vec<Hunted> = Vec::new();
        let (mut owned, mut banked, mut farmed) = (Vec::new(), Vec::new(), HashSet::new());
        for cfg in cfgs {
            p.walk(cfg, &mut hunted);
            for q in &cfg.quests {
                p.quests.insert(q.id);
            }
            for d in cfg.drops.iter() {
                p.ask(d, None, 1);
            }
            for cmd in &cfg.commands {
                for cmd in with_values(cmd, cfg) {
                    p.names(&cmd, &mut owned, &mut banked, &mut farmed);
                }
            }
        }
        for h in &hunted {
            if let Some(a) = &h.item {
                farmed.insert(low(&a.name));
                p.ask(&a.name, a.temp, a.qty);
            }
        }
        for q in p.quests.clone() {
            for (n, _) in f.quests.get(&q).map(|q| q.gives.clone()).unwrap_or_default() {
                farmed.insert(low(&n));
            }
        }
        p.place(&hunted);

        for (from, to) in [(&owned, &mut p.bag), (&banked, &mut p.bank)] {
            for n in from {
                if !farmed.contains(&low(n)) && !to.iter().any(|x: &String| low(x) == low(n)) {
                    to.push(n.clone());
                }
            }
        }
        let bank: HashSet<String> = p.bank.iter().map(|n| low(n)).collect();
        p.bag.retain(|n| !bank.contains(&low(n)));

        // An item nobody is known to drop or sell is dropped by every monster
        // the file fights.
        let mut sourced: HashSet<String> = farmed;
        for m in &p.mons {
            sourced.extend(m.drops.iter().map(|a| low(&a.name)));
        }
        sourced.extend(p.offers.iter().map(|o| low(&o.name)));
        sourced.extend(p.bag.iter().chain(&p.bank).map(|n| low(n)));
        for h in &hunted {
            if let Some(a) = &h.item {
                sourced.remove(&low(&a.name));
            }
        }
        for m in &p.mons {
            sourced.extend(m.drops.iter().map(|a| low(&a.name)));
        }
        p.loose = p.asks.values().filter(|a| !sourced.contains(&low(&a.name))).cloned().collect();
        p
    }

    fn ask(&mut self, name: &str, temp: Option<bool>, qty: i32) {
        let key = low(name);
        if key.is_empty() || key == "*" {
            return;
        }
        let a = self.asks.entry(key).or_insert(Ask { name: name.trim().into(), temp, qty });
        a.qty = a.qty.max(qty);
        a.temp = a.temp.or(temp);
    }

    /// The item that the file tests for right after it clicks a map item comes from there.
    fn spot(&mut self, cfg: &BotConfig, at: usize, map: &str, id: i32) {
        use StatementKind as K;
        let found = cfg.commands[at + 1..].iter().take(4).find_map(|c| match c {
            BotCommand::Statement { kind, value1, value2 } => {
                let temp = match kind {
                    K::InTemp | K::NotInTemp => true,
                    K::InInventory | K::NotInInventory => false,
                    _ => return None,
                };
                Some(Ask { name: value1.trim().into(), temp: Some(temp), qty: number(value2) })
            }
            _ => None,
        });
        let Some(a) = found else { return };
        let list = self.spots.entry((low(map), id)).or_default();
        if !list.iter().any(|x| low(&x.name) == low(&a.name)) {
            list.push(a);
        }
    }

    /// Follow the steps the way the runner can, keeping the map and cell, to
    /// learn which monsters are fought where.
    fn walk(&mut self, cfg: &BotConfig, hunted: &mut Vec<Hunted>) {
        let len = cfg.commands.len();
        if len == 0 {
            return;
        }
        // Variables that name a label, map, cell or monster ("goto [Check]") are followed too.
        let places: String = cfg
            .commands
            .iter()
            .filter_map(|c| match c {
                BotCommand::GotoLabel { name } => Some(name.clone()),
                BotCommand::Join { map, cell, .. } | BotCommand::JoinRoom { map, cell, .. } => Some(format!("{map}{cell}")),
                BotCommand::MoveToCell { cell, .. } => Some(cell.clone()),
                BotCommand::Kill { monster, .. }
                | BotCommand::Attack { monster }
                | BotCommand::UseSkill { monster, .. }
                | BotCommand::UseSkillSafe { monster, .. }
                | BotCommand::KillFor { monster, .. }
                | BotCommand::ShortHunt { monster, .. }
                | BotCommand::QuestHunt { monster, .. } => Some(monster.clone()),
                _ => None,
            })
            .filter(|t| t.contains('['))
            .collect();
        // The variables that name a monster: a new monster in a known cell is worth following.
        let foes: BTreeSet<&str> = (cfg.commands.iter())
            .filter_map(|c| match c {
                BotCommand::Kill { monster, .. }
                | BotCommand::Attack { monster }
                | BotCommand::UseSkill { monster, .. }
                | BotCommand::UseSkillSafe { monster, .. } => Some(monster.as_str()),
                _ => None,
            })
            .filter(|m| m.contains('['))
            .collect();
        let foes = foes.into_iter().collect::<Vec<_>>().join("|");
        type Vars = std::rc::Rc<BTreeMap<String, String>>;
        // A hunt changes cells on its own, so the cell after it is not known.
        let roams = cfg.commands.iter().any(|c| {
            matches!(c, BotCommand::Kill { hunt: true, .. } | BotCommand::KillFor { hunt: true, .. })
                || matches!(c, BotCommand::ShortHunt { .. } | BotCommand::QuestHunt { .. })
        });
        let fill = |vars: &Vars, text: &str| {
            let mut out = text.to_string();
            if out.contains('[') {
                for (n, v) in vars.iter() {
                    out = out.replace(&format!("[{n}]"), v);
                }
            }
            out
        };
        let mut seen: HashSet<(usize, String, String, Vars)> = HashSet::new();
        // A long story file has too many combinations to follow each one. After
        // some hundred at a step, only a new place or new variables for a map count.
        let mut at_step = vec![0u32; len];
        let mut spots: HashSet<(usize, String, String, String)> = HashSet::new();
        let mut values: HashSet<(usize, String, Vars)> = HashSet::new();
        let mut todo = vec![(0usize, "battleon".to_string(), "Enter".to_string(), Vars::default())];
        let label = |n: &str| {
            cfg.commands
                .iter()
                .position(|c| matches!(c, BotCommand::Label { name } if low(name) == low(n)))
        };
        while let Some((i, map, cell, mut vars)) = todo.pop() {
            let i = if i >= len { 0 } else { i };
            let new_spot = spots.insert((i, map.clone(), low(&cell), fill(&vars, &foes)));
            let new_values = values.insert((i, map.clone(), vars.clone()));
            if at_step[i] > 200 && !new_spot && !new_values {
                continue;
            }
            if seen.len() > 2_000_000 || !seen.insert((i, map.clone(), low(&cell), vars.clone())) {
                continue;
            }
            at_step[i] += 1;
            self.cells.entry(map.clone()).or_default().insert(cell.clone());
            let (mut map, mut cell) = (map, cell);
            let mut hunt = |map: &str, cell: Option<&str>, monster: &str, item: Option<Ask>| {
                hunted.push(Hunted { map: map.into(), cell: cell.map(Into::into), monster: monster.into(), item });
            };
            let mut next = vec![i + 1];
            let land = |c: &str| if c.trim().is_empty() { "Enter".to_string() } else { c.trim().to_string() };
            match &cfg.commands[i] {
                BotCommand::Join { map: m, cell: c, .. } | BotCommand::JoinRoom { map: m, cell: c, .. } => {
                    (map, cell) = (map_key(&fill(&vars, m)), land(&fill(&vars, c)));
                }
                BotCommand::Packet { packet, .. } if packet.contains("%tfer%") => {
                    let mut to = packet.split("%tfer%").nth(1).unwrap_or_default().split('%').skip(1);
                    (map, cell) = (map_key(&fill(&vars, to.next().unwrap_or_default())), land(&fill(&vars, to.next().unwrap_or_default())));
                }
                BotCommand::Yulgar => (map, cell) = ("yulgar".into(), "Enter".into()),
                BotCommand::MoveToCell { cell: c, .. } => cell = land(&fill(&vars, c)),
                BotCommand::SetVar { name, value } if places.contains(&format!("[{name}]")) => {
                    let value = fill(&vars, value);
                    std::rc::Rc::make_mut(&mut vars).insert(name.clone(), value);
                }
                BotCommand::Kill { monster, hunt: h } => hunt(&map, (!h).then_some(&*cell), &fill(&vars, monster), None),
                BotCommand::Attack { monster }
                | BotCommand::UseSkill { monster, .. }
                | BotCommand::UseSkillSafe { monster, .. } => hunt(&map, Some(&cell), &fill(&vars, monster), None),
                // Where a transfer spot leads is what the file tests for right after it.
                BotCommand::Packet { packet, .. } if packet.contains("%mtcid%") => {
                    let to = cfg.commands[i + 1..].iter().take(3).find_map(|c| match c {
                        BotCommand::Statement { kind: StatementKind::CellIs | StatementKind::CellIsNot, value1, .. } => {
                            Some(land(value1))
                        }
                        _ => None,
                    });
                    if let Some(to) = to {
                        let spot = number(packet.split('%').nth(5).unwrap_or_default());
                        self.passages.entry((map.clone(), low(&cell), spot)).or_insert(to.clone());
                        cell = to;
                    }
                }
                BotCommand::Packet { packet, .. } if packet.contains("%moveToCell%") => {
                    cell = land(packet.split('%').nth(5).unwrap_or_default());
                }
                BotCommand::Packet { packet, .. } if packet.contains("%getMapItem%") => {
                    self.spot(cfg, i, &map, number(packet.split('%').nth(5).unwrap_or_default()));
                }
                BotCommand::MapItem { item_id } => self.spot(cfg, i, &map, *item_id),
                // An attack sent as a raw packet hits what stands in the cell.
                BotCommand::Packet { packet, .. } if packet.contains("%gar%") => hunt(&map, Some(&cell), "*", None),
                BotCommand::KillFor { monster, item_name, quantity, is_temp, hunt: h, quest_id } => {
                    let a = Ask { name: item_name.clone(), temp: Some(*is_temp), qty: number(quantity) };
                    let at = (!h).then_some(&*cell);
                    let monster = &fill(&vars, monster);
                    if *quest_id == 0 {
                        hunt(&map, at, monster, Some(a));
                    } else {
                        for (name, qty) in facts().quests.get(quest_id).map(|q| q.needs.clone()).unwrap_or_default() {
                            hunt(&map, at, monster, Some(Ask { name, temp: None, qty }));
                        }
                        hunt(&map, at, monster, None);
                    }
                }
                BotCommand::ShortHunt { map: m, cell: c, monster, item_name, quantity, is_temp, .. } => {
                    let monster = &fill(&vars, monster);
                    if !m.trim().is_empty() {
                        map = map_key(m);
                    }
                    cell = land(c);
                    let a = Ask { name: item_name.clone(), temp: Some(*is_temp), qty: number(quantity) };
                    hunt(&map, Some(&cell), monster, Some(a));
                }
                BotCommand::QuestHunt { map: m, cell: c, monster, item_name, quantity, .. } => {
                    let monster = &fill(&vars, monster);
                    if !m.trim().is_empty() {
                        map = map_key(m);
                    }
                    cell = land(c);
                    let a = Ask { name: item_name.clone(), temp: None, qty: number(quantity) };
                    hunt(&map, Some(&cell), monster, Some(a));
                }
                BotCommand::GotoLabel { name } => next = vec![label(&fill(&vars, name)).unwrap_or(i + 1)],
                BotCommand::Index { index, op } => {
                    let n = (*index).max(0) as usize;
                    next = vec![match op {
                        IndexOp::Up => i.saturating_sub(n),
                        IndexOp::Down => i + n,
                        IndexOp::Goto => n,
                    }];
                }
                // Setting a variable is a statement in the file, but it tests nothing.
                BotCommand::Statement { kind: StatementKind::UpdateVar, value1, value2 } => {
                    if places.contains(&format!("[{value1}]")) {
                        let value = fill(&vars, value2);
                        std::rc::Rc::make_mut(&mut vars).insert(value1.clone(), value);
                    }
                }
                // The walk knows where it stands, so a test for the place has one answer.
                BotCommand::Statement { kind: StatementKind::MapIs, value1, .. } => {
                    next = vec![if map == map_key(&fill(&vars, value1)) { i + 1 } else { i + 2 }];
                }
                BotCommand::Statement { kind: StatementKind::MapIsNot, value1, .. } => {
                    next = vec![if map != map_key(&fill(&vars, value1)) { i + 1 } else { i + 2 }];
                }
                BotCommand::Statement { kind: StatementKind::CellIs, value1, .. } if !roams => {
                    next = vec![if low(&cell) == low(&fill(&vars, value1)) { i + 1 } else { i + 2 }];
                }
                BotCommand::Statement { kind: StatementKind::CellIsNot, value1, .. } if !roams => {
                    next = vec![if low(&cell) != low(&fill(&vars, value1)) { i + 1 } else { i + 2 }];
                }
                BotCommand::Statement { .. } => next.push(i + 2),
                BotCommand::Stop | BotCommand::StopWithMessage { .. } => next.clear(),
                BotCommand::Restart => next = vec![0],
                _ => {}
            }
            self.cells.entry(map.clone()).or_default().insert(cell.clone());
            for n in next {
                todo.push((n, map.clone(), cell.clone(), vars.clone()));
            }
        }
    }

    fn names(&mut self, cmd: &BotCommand, own: &mut Vec<String>, bank: &mut Vec<String>, got: &mut HashSet<String>) {
        match cmd {
            BotCommand::Equip { item_name } | BotCommand::Sell { item_name } => {
                if !item_name.trim().is_empty() {
                    own.push(item_name.trim().into());
                }
            }
            BotCommand::BankTransfer { item_name, to_bank } => {
                let list = if *to_bank { own } else { bank };
                if !item_name.trim().is_empty() {
                    list.push(item_name.trim().into());
                }
            }
            BotCommand::Buy { shop_id, item_name, by_id, item_id, shop_item_id, .. } => {
                let known = facts().by_id.get(item_id).filter(|_| *by_id).map(|i| i.name.clone());
                let name = known.unwrap_or_else(|| item_name.trim().to_string());
                let name = if name.is_empty() { format!("Item {item_id}") } else { name };
                got.insert(low(&name));
                self.offers.push(Offer { shop: *shop_id, name, item_id: *item_id, line: *shop_item_id });
            }
            BotCommand::ChainAct {
                action: ChainAction::Buy { shop, item, .. } | ChainAction::Merge { shop, item, .. },
            } => {
                got.insert(low(item));
                self.offers.push(Offer { shop: *shop, name: item.clone(), item_id: 0, line: 0 });
            }
            BotCommand::MapItem { .. } => self.map_items = true,
            BotCommand::GetDrop { item_name } => self.ask(item_name, None, 1),
            BotCommand::Whitelist { item_name, action: WhitelistAction::Add } => self.ask(item_name, None, 1),
            BotCommand::AcceptQuest { quest_id }
            | BotCommand::CompleteQuest { quest_id, .. }
            | BotCommand::AddQuestList { quest_id, .. }
            | BotCommand::KillFor { quest_id, .. }
            | BotCommand::QuestHunt { quest_id, .. } if *quest_id > 0 => {
                self.quests.insert(*quest_id);
            }
            BotCommand::Packet { packet, .. } => {
                let part: Vec<&str> = packet.split('%').collect();
                if let Some(at) = part.iter().position(|p| *p == "acceptQuest" || *p == "tryQuestComplete")
                    && let Some(id) = part.get(at + 2).and_then(|n| n.parse().ok())
                {
                    self.quests.insert(id);
                }
                self.map_items |= packet.contains("%getMapItem%");
            }
            BotCommand::Statement { kind, value1, value2 } => {
                use StatementKind as K;
                let temp = match kind {
                    K::InInventory | K::NotInInventory | K::InBankOrInvent | K::NotInBankAndInvent => Some(false),
                    K::InTemp | K::NotInTemp => Some(true),
                    K::ItemPickupable | K::ItemNotPickupable | K::IsMaxStack | K::IsNotMaxStack => None,
                    _ => return,
                };
                self.ask(value1, temp, number(value2));
            }
            _ => {}
        }
    }

    fn place(&mut self, hunted: &[Hunted]) {
        let f = facts();
        let mut next_id: HashMap<String, i32> = HashMap::new();
        let any = |m: &str| matches!(low(m).as_str(), "" | "*") || mon_id(m).as_deref() == Some("*");
        // Named monsters with a cell first, then hunts, then "any monster".
        let rank = |h: &Hunted| (any(&h.monster), h.cell.is_none());
        let mut order: Vec<&Hunted> = hunted.iter().collect();
        order.sort_by_key(|h| rank(h));
        for h in order {
            let here = |m: &MonPlan| m.map == h.map && h.cell.as_ref().is_none_or(|c| low(c) == low(&m.cell));
            if !self.mons.iter().any(|m| here(m) && matches(&h.monster, &m.name, m.id)) {
                let known = f.monsters.get(&h.map);
                if known.is_none() && h.map != "battleon" {
                    self.notes.insert(format!("map {} is not in our data", h.map));
                }
                let names: Vec<String> = if any(&h.monster) {
                    let some: Vec<String> = known.into_iter().flatten().take(2).cloned().collect();
                    if some.is_empty() { vec!["Monster".into()] } else { some }
                } else if let Some(n) = mon_id(&h.monster) {
                    vec![format!("Monster {n}")]
                } else {
                    let full = known.into_iter().flatten().find(|n| low(n).contains(&low(&h.monster)));
                    if full.is_none() && known.is_some() {
                        self.notes.insert(format!("monster {} is not in our data for {}", h.monster.trim(), h.map));
                    }
                    vec![full.cloned().unwrap_or_else(|| h.monster.trim().into())]
                };
                let cell = h.cell.clone().unwrap_or_else(|| "r2".into());
                self.cells.entry(h.map.clone()).or_default().insert(cell.clone());
                for name in names {
                    for _ in 0..2 {
                        let slot = next_id.entry(h.map.clone()).or_insert(1000);
                        *slot += 1;
                        let id = mon_id(&h.monster)
                            .and_then(|n| n.parse().ok())
                            .filter(|n| !self.mons.iter().any(|m| m.map == h.map && m.id == *n))
                            .unwrap_or(*slot);
                        let known = f.drops.get(&(h.map.clone(), low(&name))).cloned().unwrap_or_default();
                        let drops = known.into_iter().map(|name| Ask { name, temp: None, qty: 1 }).collect();
                        self.mons.push(MonPlan { map: h.map.clone(), cell: cell.clone(), name: name.clone(), id, drops });
                    }
                }
            }
            let Some(a) = &h.item else { continue };
            for m in self.mons.iter_mut().filter(|m| m.map == h.map) {
                if h.cell.as_ref().is_none_or(|c| low(c) == low(&m.cell)) && matches(&h.monster, &m.name, m.id) {
                    // "Bone, Skull" asks for both.
                    for name in a.name.split(',').map(str::trim).filter(|n| !n.is_empty() && *n != "*") {
                        match m.drops.iter_mut().find(|d| low(&d.name) == low(name)) {
                            Some(d) => (d.qty, d.temp) = (d.qty.max(a.qty), d.temp.or(a.temp)),
                            None => m.drops.push(Ask { name: name.into(), ..a.clone() }),
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------- world

#[derive(Clone, Debug)]
struct Stack {
    item: Item,
    qty: i32,
    char_id: i32,
    equipped: bool,
}

impl Stack {
    fn json(&self) -> Value {
        json!({
            "ItemID": self.item.id, "CharItemID": self.char_id, "sName": self.item.name, "sType": self.item.kind,
            "iQty": self.qty, "iStk": self.item.stack, "bCoins": self.item.ac as i32, "bTemp": self.item.temp as i32,
            "bUpg": self.item.member as i32, "bEquip": self.equipped as i32, "iLvl": 1, "EnhLvl": 1, "iCost": 100,
        })
    }
}

#[derive(Clone, Debug)]
struct Mon {
    id: i32,
    name: String,
    cell: String,
    hp: i32,
    drops: Vec<Ask>,
}

enum Out {
    Json(Value),
    Text(String),
}

type Act = Box<dyn FnOnce(&mut World) + Send>;

struct World {
    plan: Arc<Plan>,
    queue: Vec<(Instant, Act)>,
    outs: Vec<Out>,
    logged_in: bool,
    loading: bool,
    map: String,
    cell: String,
    pad: String,
    pos: (i32, i32),
    gold: i64,
    hp: i32,
    alive: bool,
    bag: Vec<Stack>,
    temp: Vec<Stack>,
    bank: Vec<Stack>,
    bank_there: bool,
    floor: Vec<Stack>,
    mons: Vec<Mon>,
    target: Option<i32>,
    auto: bool,
    next_auto: Instant,
    ready: HashMap<i32, Instant>,
    accepted: BTreeSet<i32>,
    turned_in: BTreeMap<i32, u32>,
    values: HashMap<i32, i32>,
    loaded_quests: HashSet<i32>,
    shop: Option<i32>,
    shop_map: String,
    next_char: i32,
    last_snap: Value,
    ticks: u64,
    kills: u64,
    gains: u64,
    strange: BTreeSet<String>,
}

/// An equip, sell or bank step once for every value the file gives the
/// variable in its item name, so the character owns what the step will name.
fn with_values(cmd: &BotCommand, cfg: &BotConfig) -> Vec<BotCommand> {
    let (BotCommand::Equip { item_name } | BotCommand::Sell { item_name } | BotCommand::BankTransfer { item_name, .. }) = cmd
    else {
        return vec![cmd.clone()];
    };
    let mut names: Vec<String> = Vec::new();
    for c in &cfg.commands {
        let (name, value) = match c {
            BotCommand::SetVar { name, value } => (name, value),
            BotCommand::Statement { kind: StatementKind::UpdateVar, value1, value2 } => (value1, value2),
            _ => continue,
        };
        let said = item_name.replace(&format!("[{name}]"), value);
        if said != *item_name && !names.contains(&said) {
            names.push(said);
        }
    }
    if names.is_empty() {
        return vec![cmd.clone()];
    }
    names
        .into_iter()
        .map(|said| {
            let mut cmd = cmd.clone();
            if let BotCommand::Equip { item_name } | BotCommand::Sell { item_name } | BotCommand::BankTransfer { item_name, .. } =
                &mut cmd
            {
                *item_name = said;
            }
            cmd
        })
        .collect()
}

fn find<'a>(list: &'a [Stack], name: &str) -> Option<&'a Stack> {
    let key = low(name);
    list.iter().find(|s| low(&s.item.name) == key || s.item.id.to_string() == key)
}

impl World {
    fn new(plan: Arc<Plan>) -> World {
        let now = clock::now();
        let mut w = World {
            plan: plan.clone(),
            queue: Vec::new(),
            outs: Vec::new(),
            logged_in: true,
            loading: false,
            map: "battleon".into(),
            cell: "Enter".into(),
            pad: "Spawn".into(),
            pos: (480, 270),
            gold: 10_000_000,
            hp: 1000,
            alive: true,
            bag: Vec::new(),
            temp: Vec::new(),
            bank: Vec::new(),
            bank_there: false,
            floor: Vec::new(),
            mons: Vec::new(),
            target: None,
            auto: false,
            next_auto: now,
            ready: HashMap::new(),
            accepted: BTreeSet::new(),
            turned_in: BTreeMap::new(),
            values: HashMap::new(),
            loaded_quests: HashSet::new(),
            shop: None,
            shop_map: String::new(),
            next_char: 5000,
            last_snap: Value::Null,
            ticks: 0,
            kills: 0,
            gains: 0,
            strange: BTreeSet::new(),
        };
        let f = facts();
        // Story quests the file runs are open and not done yet.
        for q in plan.quests.iter().filter_map(|q| f.quests.get(q)).filter(|q| q.slot > 0) {
            let v = w.values.entry(q.slot).or_insert(i32::MAX);
            *v = (*v).min(q.value - 1);
        }
        for (names, bank) in [(&plan.bag, false), (&plan.bank, true)] {
            for n in names {
                let it = Item { temp: false, ..f.item(n, Some(false)) };
                let s = w.stack(it, 1);
                if bank { w.bank.push(s) } else { w.bag.push(s) }
            }
        }
        w.enter_map("battleon", "Enter", "Spawn");
        w.send(json!({"cmd": "loadInventoryBig", "bankCount": w.bank.len(),
            "items": w.bag.iter().map(Stack::json).collect::<Vec<_>>(), "tempitems": []}));
        w
    }

    fn stack(&mut self, item: Item, qty: i32) -> Stack {
        self.next_char += 1;
        Stack { item, qty, char_id: self.next_char, equipped: false }
    }

    fn send(&mut self, o: Value) {
        trace(|| format!("  <- {o}"));
        self.outs.push(Out::Json(json!({"t": "xt", "b": {"r": -1, "o": o}})));
    }

    fn after(&mut self, delay: u64, act: impl FnOnce(&mut World) + Send + 'static) {
        self.queue.push((clock::now() + ms(delay), Box::new(act)));
    }

    fn enter_map(&mut self, map: &str, cell: &str, pad: &str) {
        (self.map, self.cell, self.pad) = (map.into(), cell.into(), pad.into());
        // The shop stays the open one: files load it once and buy after each trip.
        (self.loading, self.target, self.auto) = (false, None, false);
        self.mons = (self.plan.mons.iter().filter(|m| m.map == map))
            .map(|m| Mon { id: m.id, name: m.name.clone(), cell: m.cell.clone(), hp: MON_HP, drops: m.drops.clone() })
            .collect();
        let mons = self.mons.clone();
        self.send(json!({
            "cmd": "moveToArea", "areaId": ROOM, "areaName": format!("{map}-42"), "strMapName": map,
            "uoBranch": [{"uoName": HERO, "strUsername": "Hero", "intHP": self.hp, "intHPMax": 1000, "intMP": 100,
                "intMPMax": 100, "intLevel": 100, "strFrame": self.cell, "strPad": self.pad, "entID": 1}],
            "mondef": mons.iter().map(|m| json!({"MonID": m.id, "strMonName": m.name, "sRace": "None", "intLevel": 10,
                "strMonFileName": "m.swf"})).collect::<Vec<_>>(),
            "monmap": mons.iter().map(|m| json!({"MonMapID": m.id, "MonID": m.id, "strFrame": m.cell})).collect::<Vec<_>>(),
            "monBranch": mons.iter().map(|m| json!({"MonMapID": m.id, "MonID": m.id, "intHP": MON_HP,
                "intHPMax": MON_HP, "intMP": 100, "intState": 1, "iLvl": 10})).collect::<Vec<_>>(),
        }));
    }

    fn join(&mut self, map: String, cell: String, pad: String) {
        let map = map_key(&map);
        if map.is_empty() || self.loading {
            return;
        }
        let or = |s: String, d: &str| if s.trim().is_empty() { d.to_string() } else { s.trim().to_string() };
        let (cell, pad) = (or(cell, "Enter"), or(pad, "Spawn"));
        self.after(300, move |w| {
            w.loading = true;
            w.after(1200, move |w| w.enter_map(&map, &cell, &pad));
        });
    }

    fn living(&self, asked: &str) -> Option<&Mon> {
        self.mons.iter().find(|m| m.hp > 0 && low(&m.cell) == low(&self.cell) && matches(asked, &m.name, m.id))
    }

    fn hit(&mut self, id: i32, dmg: i32) {
        let Some(m) = self.mons.iter_mut().find(|m| m.id == id && m.hp > 0) else { return };
        m.hp = (m.hp - dmg).max(0);
        let (hp, drops) = (m.hp, m.drops.clone());
        self.send(json!({"cmd": "ct", "m": {id.to_string(): {"intHP": hp}}}));
        if hp > 0 {
            return;
        }
        self.kills += 1;
        if self.target == Some(id) {
            (self.target, self.auto) = (None, false);
        }
        self.after(50, move |w| w.loot(drops));
        self.after(5000, move |w| {
            if let Some(m) = w.mons.iter_mut().find(|m| m.id == id && m.hp <= 0) {
                m.hp = MON_HP;
                w.send(json!({"cmd": "mtls", "id": id, "o": {"intHP": MON_HP, "intMP": 100, "intState": 1}}));
            }
        });
    }

    fn needs(&self, id: i32) -> Vec<(Item, i32)> {
        let f = facts();
        let needs = f.quests.get(&id).map(|q| q.needs.clone()).unwrap_or_default();
        needs
            .into_iter()
            .map(|(n, q)| {
                // Some names exist as a quest item and as a bag item (Bone Dust). The file knows which one it needs.
                let quest_item = f.items.get(&(low(&n), true));
                let temp = match f.items.contains_key(&(low(&n), false)) {
                    false => true,
                    true => quest_item.is_some_and(|it| {
                        let asked = self.plan.asks.get(&low(&n)).and_then(|a| a.temp);
                        asked.unwrap_or(q <= it.stack.max(1))
                    }),
                };
                (f.item(&n, Some(temp)), q)
            })
            .collect()
    }

    fn missing(&self) -> Vec<(Item, i32)> {
        let all = self.accepted.iter().flat_map(|q| self.needs(*q));
        all.filter(|(it, n)| self.count(&it.name, it.temp) < *n).collect()
    }

    fn loot(&mut self, mut drops: Vec<Ask>) {
        let f = facts();
        let known = drops.len();
        drops.extend(self.plan.loose.clone());
        for (it, qty) in self.missing() {
            if !self.sourced(&it.name) {
                drops.push(Ask { name: it.name, temp: Some(it.temp), qty });
            }
        }
        // Which monster drops these is not known, so any kill gives all of them. A share per kill
        // would leave a few behind after the wrong monster, and files that only ask for "any" then stop.
        let whole: HashSet<String> = drops.iter().skip(known).map(|a| low(&a.name)).collect();
        let mut done = HashSet::new();
        for a in drops {
            let it = f.item(&a.name, a.temp);
            if !done.insert(it.id) {
                continue;
            }
            // A quest's own item drops only while a quest that wants it is on.
            if it.temp {
                let wants = |q: &i32| f.quests.get(q).is_some_and(|q| q.needs.iter().any(|(n, _)| low(n) == low(&it.name)));
                if self.plan.quests.iter().any(wants) && !self.accepted.iter().any(wants) {
                    continue;
                }
            }
            let need = self.plan.asks.get(&low(&a.name)).map_or(a.qty, |x| x.qty.max(a.qty));
            self.give(it, if whole.contains(&low(&a.name)) { need } else { (need + 3) / 4 });
        }
    }

    fn sourced(&self, name: &str) -> bool {
        self.plan.mons.iter().any(|m| m.drops.iter().any(|d| low(&d.name) == low(name)))
            || self.plan.offers.iter().any(|o| low(&o.name) == low(name))
    }

    /// Several items share a name, so one stack holds at least what a quest or the file wants of it.
    fn room(&self, item: &Item) -> i32 {
        let f = facts();
        let name = low(&item.name);
        let quests = self.plan.quests.iter().chain(&self.accepted).filter_map(|q| f.quests.get(q));
        let need = quests.flat_map(|q| &q.needs).filter(|(n, _)| low(n) == name).map(|(_, n)| *n).max();
        let asked = self.plan.asks.get(&name).filter(|_| item.temp).map(|a| a.qty);
        item.stack.max(need.unwrap_or(0)).max(asked.unwrap_or(0))
    }

    /// Temp items go straight in the bag, the rest fall on the floor.
    fn give(&mut self, mut item: Item, qty: i32) {
        item.stack = self.room(&item);
        let held = self.count(&item.name, item.temp);
        let qty = qty.min(item.stack - held);
        if qty <= 0 {
            return;
        }
        if item.temp || item.auto {
            let s = self.add(item, qty);
            let mut o = s.json();
            (o["iQty"], o["iQtyNow"]) = (json!(qty), json!(s.qty));
            self.send(json!({"cmd": "addItems", "items": {s.item.id.to_string(): o}}));
            return;
        }
        let at = self.floor.iter().position(|s| s.item.id == item.id);
        match at {
            Some(i) => self.floor[i].qty = (self.floor[i].qty + qty).min(item.stack),
            None => {
                let s = self.stack(item.clone(), qty);
                self.floor.push(s);
            }
        }
        let mut o = self.stack(item.clone(), qty).json();
        o["CharItemID"] = json!(0);
        self.send(json!({"cmd": "dropItem", "items": {item.id.to_string(): o}}));
    }

    fn add(&mut self, item: Item, qty: i32) -> Stack {
        self.gains += 1;
        let list = if item.temp { &mut self.temp } else { &mut self.bag };
        if let Some(s) = list.iter_mut().find(|s| s.item.id == item.id) {
            s.qty = (s.qty + qty).min(s.item.stack);
            return s.clone();
        }
        let s = self.stack(item, qty);
        if s.item.temp { self.temp.push(s.clone()) } else { self.bag.push(s.clone()) }
        s
    }

    fn pick_up(&mut self, id: i32) {
        let Some(i) = self.floor.iter().position(|s| s.item.id == id) else { return };
        let d = self.floor.remove(i);
        let banked = self.bank.iter().position(|s| s.item.id == id);
        let s = match banked {
            Some(b) => {
                self.gains += 1;
                self.bank[b].qty = (self.bank[b].qty + d.qty).min(d.item.stack);
                self.bank[b].clone()
            }
            None => self.add(d.item.clone(), d.qty),
        };
        let mut o = s.json();
        o["cmd"] = json!("getDrop");
        (o["bSuccess"], o["bBank"]) = (json!(1), json!(banked.is_some() as i32));
        (o["iQty"], o["iQtyNow"]) = (json!(d.qty), json!(s.qty));
        self.send(o);
    }

    fn count(&self, name: &str, temp: bool) -> i32 {
        find(if temp { &self.temp } else { &self.bag }, name).map_or(0, |s| s.qty)
    }

    fn take(&mut self, name: &str, temp: bool, qty: i32) {
        let list = if temp { &mut self.temp } else { &mut self.bag };
        if let Some(i) = list.iter().position(|s| low(&s.item.name) == low(name)) {
            list[i].qty -= qty;
            if list[i].qty <= 0 {
                list.remove(i);
            }
        }
    }

    fn quest_json(&self, id: i32) -> Value {
        let needs = self.needs(id);
        let name = facts().quests.get(&id).map_or(format!("Quest {id}"), |q| q.name.clone());
        let items: serde_json::Map<String, Value> = (needs.iter())
            .map(|(i, _)| (i.id.to_string(), json!({"ItemID": i.id, "sName": i.name, "bTemp": i.temp as i32})))
            .collect();
        let turnin: Vec<Value> = needs.iter().map(|(i, n)| json!({"ItemID": i.id, "iQty": n, "sName": i.name})).collect();
        json!({"QuestID": id, "sName": name, "status": if self.accepted.contains(&id) { "p" } else { "" },
            "oItems": items, "turnin": turnin})
    }

    fn load_quests(&mut self, ids: Vec<i32>) {
        self.after(200, move |w| {
            let quests: serde_json::Map<String, Value> =
                ids.iter().map(|i| (i.to_string(), w.quest_json(*i))).collect();
            w.loaded_quests.extend(ids);
            w.send(json!({"cmd": "getQuests", "quests": quests}));
        });
    }

    /// A quest that can be done once, and was.
    fn done_once(&self, id: i32) -> bool {
        facts().quests.get(&id).is_some_and(|q| q.once) && self.turned_in.contains_key(&id)
    }

    /// Story quests open in order: only up to the first one of the chain that
    /// the file runs and the character has not done. A file that farms a
    /// repeatable quest is written for a character who has come that far.
    fn open(&self, id: i32) -> bool {
        let quests = &facts().quests;
        let Some(q) = quests.get(&id) else { return true };
        if self.done_once(id) {
            return false;
        }
        let at = self.values.get(&q.slot).copied().unwrap_or(0);
        let next = self.plan.quests.iter().filter_map(|p| quests.get(p))
            .filter(|p| p.slot == q.slot && p.value > at).map(|p| p.value).min();
        q.slot <= 0 || !q.once || next.is_none_or(|next| q.value <= next)
    }

    fn accept(&mut self, id: i32) {
        self.after(150, move |w| {
            if id > 0 && w.open(id) {
                if !w.loaded_quests.contains(&id) {
                    let q = w.quest_json(id);
                    w.loaded_quests.insert(id);
                    w.send(json!({"cmd": "getQuests", "quests": {id.to_string(): q}}));
                }
                w.gains += w.accepted.insert(id) as u64;
                w.send(json!({"cmd": "acceptQuest", "QuestID": id, "bSuccess": 1}));
            }
        });
    }

    /// A quest that asks for nothing (a talk or a cutscene) turns in without an accept: scripts
    /// send only its turn-in and go on from there. Taken from the scripts, not checked live.
    fn can_complete(&self, id: i32) -> bool {
        let talk = facts().quests.get(&id).is_some_and(|q| q.needs.is_empty()) && self.open(id);
        (talk || self.accepted.contains(&id)) && self.needs(id).iter().all(|(i, n)| self.count(&i.name, i.temp) >= *n)
    }

    fn complete(&mut self, id: i32, chosen: i32) {
        self.after(200, move |w| {
            let ok = w.can_complete(id);
            w.send(json!({"cmd": "ccqr", "QuestID": id, "bSuccess": ok as i32, "iQty": 1}));
            if !ok {
                return;
            }
            for (i, n) in w.needs(id) {
                w.take(&i.name, i.temp, n);
            }
            w.accepted.remove(&id);
            *w.turned_in.entry(id).or_default() += 1;
            w.gains += 1;
            let f = facts();
            let Some(q) = f.quests.get(&id) else { return };
            w.gold += q.gold;
            if q.slot > 0 {
                let v = w.values.entry(q.slot).or_insert(0);
                *v = (*v).max(q.value);
            }
            // A reward counts when the file names it or one of its other quests takes it.
            let taken = |n: &str| {
                let quests = w.plan.quests.iter().filter_map(|id| f.quests.get(id));
                quests.flat_map(|q| &q.needs).any(|(need, _)| low(need) == low(n))
            };
            let asked = |n: &str| w.plan.asks.contains_key(&low(n)) || taken(n);
            let mut gives: Vec<(String, i32)> = q.gives.iter().filter(|(n, _)| asked(n)).cloned().collect();
            if let Some(i) = f.by_id.get(&chosen).filter(|i| !gives.iter().any(|(n, _)| low(n) == low(&i.name))) {
                gives.push((i.name.clone(), 1));
            }
            for (n, qty) in gives {
                let mut item = f.item(&n, Some(false));
                // Nobody would pick up a reward that only another quest of the file takes.
                item.auto |= !w.plan.asks.contains_key(&low(&n));
                w.give(item, qty);
            }
        });
    }

    fn map_item(&mut self, id: i32) {
        self.after(300, move |w| {
            let spot = w.plan.spots.get(&(low(&w.map), id)).cloned().unwrap_or_default();
            let short = |a: &&Ask| w.count(&a.name, a.temp == Some(true)) < a.qty;
            if let Some(a) = spot.iter().find(short) {
                let item = facts().item(&a.name, a.temp);
                w.give(item, (a.qty / 50).max(1));
                return;
            }
            let next = w.missing().into_iter().find(|(i, _)| i.temp && !w.sourced(&i.name));
            let next = next.or_else(|| w.missing().into_iter().find(|(i, _)| i.temp));
            let next = next.or_else(|| {
                let a = w.plan.loose.iter().find(|a| w.count(&a.name, true).max(w.count(&a.name, false)) < a.qty)?;
                Some((facts().item(&a.name, a.temp.or(Some(true))), a.qty))
            });
            if let Some((i, _)) = next {
                w.give(i, 1);
            }
        });
    }

    fn offers(&self, shop: i32) -> Vec<(Item, i32)> {
        let f = facts();
        let mut out: Vec<(Item, i32)> = Vec::new();
        // A purchase without a shop number means the shop opened before it.
        for o in self.plan.offers.iter().filter(|o| o.shop == shop || o.shop <= 0) {
            let mut it = f.by_id.get(&o.item_id).cloned().unwrap_or_else(|| f.item(&o.name, Some(false)));
            if o.item_id > 0 {
                it.id = o.item_id;
            }
            it.temp = false;
            let line = if o.line > 0 { o.line } else { it.id };
            if !out.iter().any(|(x, l)| x.id == it.id && *l == line) {
                out.push((it, line));
            }
        }
        for n in f.shops.get(&shop).into_iter().flatten() {
            let it = Item { temp: false, ..f.item(n, Some(false)) };
            if !out.iter().any(|(x, _)| x.id == it.id) {
                let line = it.id;
                out.push((it, line));
            }
        }
        out
    }

    fn shop_json(&self, shop: i32) -> Value {
        let items: Vec<Value> = (self.offers(shop).into_iter())
            .map(|(it, line)| {
                json!({"sName": it.name, "ItemID": it.id, "ShopItemID": line,
                    "iCost": if it.ac { 0 } else { 100 }, "bCoins": it.ac as i32,
                    "sType": it.kind, "iLvl": 1, "sDesc": "", "iQty": 1, "iStk": it.stack})
            })
            .collect();
        json!({"ShopID": shop, "sName": format!("Shop {shop}"), "sLocation": self.map, "items": items})
    }

    fn load_shop(&mut self, id: i32) {
        self.after(300, move |w| {
            w.shop = Some(id);
            w.shop_map = w.map.clone();
            let info = w.shop_json(id);
            w.send(json!({"cmd": "loadShop", "shopinfo": info}));
        });
    }

    fn buy(&mut self, pick: impl Fn(&Item, i32) -> bool, qty: i32) -> bool {
        let Some(shop) = self.shop.filter(|_| self.shop_map == self.map) else { return false };
        let Some((it, _)) = self.offers(shop).into_iter().find(|(i, l)| pick(i, *l)) else { return false };
        self.after(300, move |w| {
            let price = if it.ac { 0 } else { 100 * i64::from(qty.max(1)) };
            if w.gold >= price {
                w.gold -= price;
                let s = w.add(it, qty.max(1));
                w.send(json!({"cmd": "buyItem", "bitSuccess": 1, "CharItemID": s.char_id, "ItemID": s.item.id,
                    "iQty": qty.max(1)}));
            }
        });
        true
    }

    fn bank_move(&mut self, name: &str, into: bool) -> bool {
        let from = if into { &self.bag } else { &self.bank };
        let Some(id) = find(from, name).filter(|s| !s.equipped).map(|s| s.item.id) else { return false };
        self.after(200, move |w| {
            let (from, to) = if into { (&mut w.bag, &mut w.bank) } else { (&mut w.bank, &mut w.bag) };
            let Some(i) = from.iter().position(|s| s.item.id == id) else { return };
            let s = from.remove(i);
            to.push(s);
            w.gains += 1;
            let cmd = if into { "bankFromInv" } else { "bankToInv" };
            w.send(json!({"cmd": cmd, "bSuccess": 1, "ItemID": id}));
        });
        true
    }

    fn equip(&mut self, name: &str) -> bool {
        let Some((id, kind)) = find(&self.bag, name).map(|s| (s.item.id, s.item.kind.clone())) else { return false };
        self.after(200, move |w| {
            for s in w.bag.iter_mut().filter(|s| s.item.kind == kind) {
                s.equipped = s.item.id == id;
            }
            w.send(json!({"cmd": "equipItem", "uid": 1, "ItemID": id}));
        });
        true
    }

    fn sell(&mut self, name: &str) -> bool {
        let Some(s) = find(&self.bag, name).cloned() else { return false };
        self.after(200, move |w| {
            let before = w.bag.len();
            w.bag.retain(|x| x.char_id != s.char_id);
            if w.bag.len() < before {
                w.gold += 25;
                w.gains += 1;
                w.send(json!({"cmd": "sellItem", "bSuccess": 1, "CharItemID": s.char_id, "iQty": s.qty}));
            }
        });
        true
    }

    /// An attack the file sends itself, such as "a1>m:10". A monster the file
    /// numbers differently from our map stands for one in the same cell.
    fn strike(&mut self, text: &str) {
        for part in text.split("m:").skip(1) {
            let n: String = part.chars().take_while(char::is_ascii_digit).collect();
            let here = |m: &&Mon| m.hp > 0 && low(&m.cell) == low(&self.cell);
            let named = self.mons.iter().filter(here).find(|m| m.id.to_string() == n);
            let Some(id) = named.or_else(|| self.mons.iter().find(here)).map(|m| m.id) else { return };
            self.target.get_or_insert(id);
            self.hit(id, 40);
        }
    }

    fn cast(&mut self, i: i32) -> bool {
        let now = clock::now();
        let Some(t) = self.target else { return false };
        if self.ready.get(&i).is_some_and(|r| *r > now) {
            return false;
        }
        self.ready.insert(i, now + ms(1500));
        self.after(100, move |w| w.hit(t, 40));
        true
    }

    fn logged(&mut self, on: bool) {
        self.logged_in = on;
        (self.target, self.auto, self.shop, self.loading) = (None, false, None, false);
        self.temp.clear();
        self.floor.clear();
        self.accepted.clear();
        if on {
            self.enter_map("battleon", "Enter", "Spawn");
            let items: Vec<Value> = self.bag.iter().map(Stack::json).collect();
            self.send(json!({"cmd": "loadInventoryBig", "bankCount": self.bank.len(), "items": items, "tempitems": []}));
        }
    }

    fn snapshot(&self) -> Value {
        let t = self.target.and_then(|id| self.mons.iter().find(|m| m.id == id));
        json!({
            "loggedIn": self.logged_in, "username": "Hero", "hp": self.hp, "maxHp": 1000, "mp": 100, "maxMp": 100,
            "level": 100, "gold": self.gold, "map": self.map, "cell": self.cell, "pad": self.pad,
            "state": if !self.alive { 0 } else if t.is_some() { 2 } else { 1 }, "alive": self.alive,
            "targetName": t.map(|m| m.name.clone()).unwrap_or_default(), "targetHp": t.map_or(0, |m| m.hp),
            "targetMaxHp": t.map_or(0, |_| MON_HP), "targetMonMapId": t.map_or(0, |m| m.id), "uid": 1,
            "className": "Mage", "classRank": 10, "member": true, "mapLoading": self.loading, "loaded": !self.loading,
            "x": self.pos.0, "y": self.pos.1, "server": "Test", "bagSlots": 500, "bankSlots": 500, "houseSlots": 50,
        })
    }

    fn tick(&mut self) -> (Vec<Out>, Option<Value>) {
        let now = clock::now();
        if self.auto && now >= self.next_auto {
            self.next_auto = now + ms(2000);
            if let Some(t) = self.target {
                self.hit(t, 10);
            }
        }
        loop {
            let due = (0..self.queue.len()).filter(|i| self.queue[*i].0 <= now).min_by_key(|i| self.queue[*i].0);
            let Some(i) = due else { break };
            let (_, act) = self.queue.remove(i);
            act(self);
        }
        self.ticks += 1;
        let snap = self.snapshot();
        let push = snap != self.last_snap || self.ticks.is_multiple_of(5);
        if push {
            self.last_snap = snap.clone();
        }
        (std::mem::take(&mut self.outs), push.then_some(snap))
    }

    fn object(&mut self, path: &str) -> Value {
        let list = |l: &[Stack]| Value::Array(l.iter().map(Stack::json).collect());
        let t = self.target.and_then(|id| self.mons.iter().find(|m| m.id == id));
        match path {
            "world.myAvatar.items" => list(&self.bag),
            "world.myAvatar.tempitems" => list(&self.temp),
            "world.myAvatar.houseitems" => json!([]),
            "world.bankinfo.items" | "world.bankinfo.BankArray" => list(&self.bank),
            "world.myAvatar.bank" => if self.bank_there { json!([]) } else { Value::Null },
            "world.myAvatar.objData" => json!({"iUpgDays": 100, "intGold": self.gold, "intLevel": 100, "strUsername": "Hero"}),
            "world.myAvatar.objData.iUpgDays" => json!(100),
            "world.myAvatar.factions" => json!([]),
            "world.myAvatar.target.objData.MonMapID" => json!(t.map(|m| m.id)),
            "world.myAvatar.target.dataLeaf.intHPMax" => json!(t.map(|_| MON_HP)),
            "world.shopinfo" => self.shop.map_or(Value::Null, |s| self.shop_json(s)),
            "world.uoTree" => json!({HERO: {"strFrame": self.cell, "strUsername": "Hero", "intState": 1, "afk": false}}),
            "world.monsters" => json!([]),
            _ => {
                if let Some(rest) = path.strip_prefix("world.questTree.") {
                    let mut it = rest.split('.');
                    let q = it.next().and_then(|i| i.parse().ok()).and_then(|i: i32| facts().quests.get(&i));
                    return match it.next() {
                        Some("iSlot") => json!(q.map_or(-1, |q| q.slot)),
                        Some("iValue") => json!(q.map_or(0, |q| q.value)),
                        _ => Value::Null,
                    };
                }
                self.strange.insert(format!("object {path}"));
                Value::Null
            }
        }
    }
}

// ------------------------------------------------------------ the game

pub(crate) struct Game {
    world: Mutex<World>,
    bot: Mutex<Weak<Bot>>,
    stop: AtomicBool,
}

fn text(args: &[FlashArg], i: usize) -> String {
    match args.get(i) {
        Some(FlashArg::String(s)) => s.clone(),
        Some(FlashArg::Number(n)) => n.to_string(),
        Some(FlashArg::Bool(b)) => b.to_string(),
        Some(FlashArg::Json(v)) => v.to_string(),
        _ => String::new(),
    }
}

fn int(args: &[FlashArg], i: usize) -> i32 {
    text(args, i).trim().parse::<f64>().map_or(0, |n| n as i32)
}

impl Game {
    pub fn new(plan: Arc<Plan>) -> Arc<Game> {
        Arc::new(Game {
            world: Mutex::new(World::new(plan)),
            bot: Mutex::new(Weak::new()),
            stop: AtomicBool::new(false),
        })
    }

    /// Join the bot to this game and start its clockwork. Run inside a
    /// `virtual_time::Domain` to have it go fast.
    pub fn attach(self: &Arc<Self>, bot: &Arc<Bot>) {
        *self.bot.lock() = Arc::downgrade(bot);
        bot.set_host(self.clone());
        bot.capture.set_sink(self.clone());
        self.tick(bot);
        let (game, weak) = (self.clone(), Arc::downgrade(bot));
        clock::Builder::new()
            .name("gbot-sim".into())
            .spawn(move || {
                while !game.stop.load(Ordering::Relaxed) {
                    clock::sleep(ms(100));
                    let Some(bot) = weak.upgrade() else { break };
                    game.tick(&bot);
                }
            })
            .expect("a thread for the simulated game");
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn tick(&self, bot: &Bot) {
        let (outs, snap) = self.world.lock().tick();
        for out in outs {
            let bytes = match out {
                Out::Json(v) => v.to_string(),
                Out::Text(s) => s,
            };
            let _ = bot.capture.process(bytes.as_bytes(), false);
        }
        if let Some(s) = snap {
            let _ = bot.on_flash_call("playerState", &[s.to_string()]);
        }
    }

    pub fn map(&self) -> String {
        self.world.lock().map.clone()
    }

    pub fn cell(&self) -> String {
        self.world.lock().cell.clone()
    }

    /// How many are in the bag, the temp bag or the bank.
    pub fn held(&self, name: &str) -> i32 {
        let w = self.world.lock();
        w.count(name, false).max(w.count(name, true)).max(find(&w.bank, name).map_or(0, |s| s.qty))
    }

    pub fn in_bag(&self, name: &str, temp: bool) -> i32 {
        self.world.lock().count(name, temp)
    }

    /// Whether the bag holds as many as one stack takes.
    pub fn full(&self, name: &str) -> bool {
        find(&self.world.lock().bag, name).is_some_and(|s| s.qty >= s.item.stack)
    }

    pub fn in_bank(&self, name: &str) -> bool {
        find(&self.world.lock().bank, name).is_some()
    }

    pub fn equipped(&self, name: &str) -> bool {
        find(&self.world.lock().bag, name).is_some_and(|s| s.equipped)
    }

    pub fn accepted(&self, id: i32) -> bool {
        self.world.lock().accepted.contains(&id)
    }

    pub fn open(&self, id: i32) -> bool {
        self.world.lock().open(id)
    }

    pub fn can_complete(&self, id: i32) -> bool {
        self.world.lock().can_complete(id)
    }

    pub fn turned_in(&self, id: i32) -> u32 {
        self.world.lock().turned_in.get(&id).copied().unwrap_or(0)
    }

    pub fn turn_ins(&self) -> u32 {
        self.world.lock().turned_in.values().sum()
    }

    /// (kills, everything else gained)
    pub fn progress(&self) -> (u64, u64) {
        let w = self.world.lock();
        (w.kills, w.gains)
    }

    /// What the game stands at: drops nobody took and what the open quests lack.
    pub fn standing(&self) -> Vec<String> {
        let w = self.world.lock();
        let mut out = vec![format!("at {} {}", w.map, w.cell)];
        out.extend(w.floor.iter().map(|s| format!("left lying: {} x{}", s.item.name, s.qty)));
        let missing = w.accepted.iter().flat_map(|q| w.needs(*q).into_iter().map(move |n| (*q, n)));
        out.extend(missing.filter(|(_, (i, n))| w.count(&i.name, i.temp) < *n).map(|(q, (i, n))| {
            let temp = if i.temp { "temp " } else { "" };
            format!("quest {q} lacks {temp}{} {}/{n}", i.name, w.count(&i.name, i.temp))
        }));
        out.extend(w.accepted.iter().filter(|q| w.can_complete(**q)).map(|q| format!("quest {q} is ready")));
        out
    }

    pub fn strange(&self) -> BTreeSet<String> {
        self.world.lock().strange.clone()
    }
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let mut w = self.world.lock();
        let w = &mut *w;
        let (a, b) = (text(args, 0), text(args, 1));
        let n = int(args, 0);
        let yes = |b: bool| if b { "true".to_string() } else { "false".to_string() };
        let here = |w: &World| w.mons.iter().filter(|m| m.hp > 0 && low(&m.cell) == low(&w.cell)).cloned().collect::<Vec<_>>();
        Ok(match name {
            "isLoggedIn" => yes(w.logged_in),
            "isMapLoading" => yes(w.loading),
            "isTemporarilyKicked" | "IsAfk" => yes(false),
            "areServersLoaded" => yes(true),
            "logout" => {
                w.logged(false);
                yes(true)
            }
            "login" | "resetServers" => yes(true),
            "connectServer" | "clickServer" | "relogin" => {
                w.after(2000, |w| w.logged(true));
                "connecting".into()
            }
            "joinMap" => {
                w.join(a, b, text(args, 2));
                yes(true)
            }
            "moveToCell" => {
                if !w.loading {
                    (w.cell, w.pad) = (a, b);
                    (w.target, w.auto) = (None, false);
                }
                yes(true)
            }
            "getCells" => {
                let cells = w.plan.cells.get(&w.map).cloned().unwrap_or_default();
                json!(cells.into_iter().chain(["Enter".to_string()]).collect::<BTreeSet<_>>()).to_string()
            }
            "getPosition" => json!([w.pos.0, w.pos.1]).to_string(),
            "walkTo" => {
                w.pos = (n, int(args, 1));
                yes(true)
            }
            "goTo" => yes(true),
            "playersInMap" => json!(["Hero"]).to_string(),
            "isNull" => yes(false),
            "attackMonster" => {
                let id = w.living(&a).map(|m| m.id);
                if let Some(id) = id
                    && w.target != Some(id)
                {
                    (w.target, w.auto, w.next_auto) = (Some(id), true, clock::now() + ms(500));
                }
                yes(id.is_some())
            }
            "isMonsterAvailable" => yes(w.living(&a).is_some()),
            "findHuntCell" => {
                // As the client does it: a live match here, one elsewhere, then
                // the cell we stand in if it is a spawn cell, then any spawn cell.
                let cur = low(&w.cell);
                let of = |alive: bool, here: bool| {
                    let mut all = w.mons.iter().filter(|m| matches(&a, &m.name, m.id));
                    all.find(|m| (!alive || m.hp > 0) && (low(&m.cell) == cur) == here)
                };
                let m = of(true, true).or_else(|| of(true, false)).or_else(|| of(false, true)).or_else(|| of(false, false));
                m.map(|m| m.cell.clone()).unwrap_or_default()
            }
            "getMonstersInCell" => {
                let l: Vec<Value> = (here(w).iter())
                    .map(|m| json!({"sName": m.name, "strMonName": m.name, "intHP": m.hp, "intState": 1, "MonMapID": m.id}))
                    .collect();
                json!(l).to_string()
            }
            "hasTarget" => yes(w.target.is_some()),
            "getTargetHealth" => w.target.and_then(|t| w.mons.iter().find(|m| m.id == t)).map_or(0, |m| m.hp).to_string(),
            "cancelTarget" => {
                (w.target, w.auto) = (None, false);
                yes(true)
            }
            "cancelAutoAttack" => {
                w.auto = false;
                yes(true)
            }
            "useSkill" | "forceUseSkill" => yes(w.cast(n)),
            "skillAvailable" => {
                let now = clock::now();
                w.ready.get(&n).map_or(0, |r| r.saturating_duration_since(now).as_millis()).to_string()
            }
            "getAurasValue" => "0".into(),
            "acceptQuest" => {
                w.accept(n);
                yes(true)
            }
            "completeQuest" => {
                w.complete(n, int(args, 1));
                yes(true)
            }
            "canCompleteQuest" => yes(w.can_complete(n)),
            "loadQuest" => {
                w.load_quests(vec![n]);
                yes(true)
            }
            "isQuestLoaded" => yes(w.loaded_quests.contains(&n)),
            "isQuestInProgress" => yes(w.accepted.contains(&n)),
            "isQuestAvailable" => yes(w.open(n)),
            "isQuestCompletedOnce" => yes(w.done_once(n)),
            "getMapItem" => {
                w.map_item(n);
                yes(true)
            }
            "loadShop" => {
                w.load_shop(n);
                yes(true)
            }
            "isShopLoaded" => yes(w.shop == Some(n)),
            "buyItemQty" => yes(w.buy(|i, _| low(&i.name) == low(&a), int(args, 1))),
            "buyItemQtyById" => {
                let (id, line) = (int(args, 1), int(args, 2));
                yes(w.buy(|i, l| i.id == id && (line <= 0 || l == line), n))
            }
            "sellItem" => yes(w.sell(&a)),
            "equipItem" => yes(w.equip(&a)),
            "isEquipped" => yes(find(&w.bag, &a).is_some_and(|s| s.equipped)),
            "openBank" => {
                w.after(300, |w| {
                    let items: Vec<Value> = w.bank.iter().map(Stack::json).collect();
                    w.send(json!({"cmd": "loadBank", "items": items}));
                });
                yes(true)
            }
            "transferToBank" => yes(w.bank_move(&a, true)),
            "transferToInv" => yes(w.bank_move(&a, false)),
            "hasItem" => yes(w.count(&a, false) >= int(args, 1).max(1)),
            "hasTempItem" => yes(w.count(&a, true) >= int(args, 1).max(1)),
            "hasBankItem" => yes(find(&w.bank, &a).is_some_and(|s| s.qty >= int(args, 1).max(1))),
            "rejectDrop" => {
                w.floor.retain(|s| low(&s.item.name) != low(&a));
                yes(true)
            }
            "getGameObject" => w.object(&a).to_string(),
            "callGameFunction" | "callGameFunction0" => match a.as_str() {
                "world.getQuestValue" => w.values.get(&int(args, 1)).copied().unwrap_or(0).to_string(),
                "world.sendBankSwapInvRequest" => {
                    let item = |i: usize| match args.get(i) {
                        Some(FlashArg::Json(v)) => v["sName"].as_str().unwrap_or_default().to_string(),
                        _ => String::new(),
                    };
                    let (bank, bag) = (item(1), item(2));
                    w.bank_move(&bank, false);
                    w.bank_move(&bag, true);
                    yes(true)
                }
                "getBank" => {
                    w.after(300, |w| w.bank_there = true);
                    "null".into()
                }
                "chatF.pushMsg" | "world.loadMap" => yes(true),
                _ => {
                    w.strange.insert(format!("function {a}"));
                    String::new()
                }
            },
            "rest" => {
                w.hp = 1000;
                yes(true)
            }
            "equipPotion" => yes(w.equip(&a)),
            "aggroMonsters" | "setSpawnPoint" => yes(true),
            _ if name.starts_with("set") => yes(true),
            _ => {
                w.strange.insert(format!("call {name}"));
                String::new()
            }
        })
    }
}

impl PacketSink for Game {
    fn send_to_server(&self, bytes: Vec<u8>) -> Result<(), String> {
        let raw = String::from_utf8_lossy(&bytes).trim_end_matches('\0').trim().to_string();
        trace(|| format!("-> {raw}"));
        let part: Vec<&str> = raw.split('%').collect();
        // %xt%zm%<command>%<room>%<arguments>%
        let cmd = part.get(3).copied().unwrap_or_default();
        let arg = |i: usize| part.get(5 + i).copied().unwrap_or_default().to_string();
        let num = |i: usize| arg(i).trim().parse::<i32>().unwrap_or(0);
        let mut w = self.world.lock();
        let w = &mut *w;
        match cmd {
            "moveToCell" => (w.cell, w.pad) = (arg(0), arg(1)),
            "loadShop" => w.load_shop(num(0)),
            "buyItem" => {
                let (id, line) = (num(0), num(2));
                w.buy(|i, l| i.id == id && (line <= 0 || l == line), 1);
            }
            "getDrop" => {
                let id = num(0);
                w.after(150, move |w| w.pick_up(id));
            }
            "acceptQuest" => w.accept(num(0)),
            "tryQuestComplete" => w.complete(num(0), num(1)),
            "getMapItem" => w.map_item(num(0)),
            // Crafting a scroll is a quest that the server takes without an accept.
            "crafting" => {
                if arg(0) == "spellComplete" {
                    w.accepted.insert(num(2));
                    w.complete(num(2), 0);
                }
            }
            "getQuests" => {
                let ids = part.iter().skip(5).filter_map(|p| p.trim().parse().ok()).collect();
                w.load_quests(ids);
            }
            "bankToInv" | "bankFromInv" => {
                w.bank_move(&arg(0), cmd == "bankFromInv");
            }
            "equipItem" => {
                w.equip(&arg(0));
            }
            // A tonic or elixir works at once; the game marks it as in use.
            "serverUseItem" => {
                w.equip(&arg(1));
            }
            "gar" => w.strike(&format!("{} {}", arg(1), arg(2))),
            "mtcid" => {
                if let Some(to) = w.plan.passages.get(&(w.map.clone(), low(&w.cell), num(0))).cloned() {
                    (w.cell, w.target, w.auto) = (to, None, false);
                }
            }
            "mv" | "aggroMon" | "message" | "setAchievement" | "em" | "afk" | "useItem"
            | "updateQuest" | "restRequest" | "retrieveUserData" => {}
            "cmd" if arg(0) == "tfer" => w.join(arg(2), arg(3), arg(4)),
            _ => {
                w.strange.insert(format!("packet {cmd} {}", if cmd == "cmd" { arg(0) } else { String::new() }));
            }
        }
        Ok(())
    }

    fn send_to_client(&self, bytes: Vec<u8>) -> Result<(), String> {
        let raw = String::from_utf8_lossy(&bytes).to_string();
        self.world.lock().outs.push(Out::Text(raw));
        Ok(())
    }
}
