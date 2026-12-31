//! What the game asks for each goal. The planner sees only the `Facts` trait, so the CSV files
//! can be joined by a fact table later without a change in the planner.
//!
//! The CSV files hold no farming times, AC prices, seasons, group sizes or reputation names.
//! Those answers are `None` here, which the planner shows as "not known".

use super::goals::BigChoice;
use super::plan::Target;
use crate::gbot::same_name;
use crate::script_library::data::{ITEMS_CSV, ItemCount, QUESTS_CSV, list_text, parse_csv, parse_item_counts};
use std::collections::{BTreeMap, HashMap, HashSet};
use chrono::Datelike;
use std::path::Path;

/// The faction id the game puts on quests that belong to no reputation.
const NO_FACTION: i32 = 1;

/// The most gold a character can hold.
const GOLD_CAP: i64 = 100_000_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestFact {
    pub id: i32,
    pub name: String,
    pub member: bool,
    pub level: u32,
    /// Can be turned in only one time.
    pub once: bool,
    /// Where the game keeps the story step: below 0 means nowhere.
    pub slot: i32,
    pub value: i32,
    /// The reputation the quest belongs to, when it belongs to one.
    pub faction: Option<i32>,
    /// Reputation points needed to take the quest.
    pub faction_points: i64,
    pub requirements: Vec<ItemCount>,
    pub rewards: Vec<ItemCount>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClassFact {
    pub name: String,
    /// Every version of the class is members only. `None` means not known.
    pub member: Option<bool>,
    /// Every version of the class is an AC item. That is a tag, not a price. `None` means not
    /// known.
    pub ac: Option<bool>,
    /// Quests that give the class.
    pub quests: Vec<i32>,
}

/// One way to get a class, with everything it asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Way {
    pub kind: String,
    pub maps: Vec<String>,
    pub gold: Option<i64>,
    /// What to do, such as "buy it at Arcangrove Rep Shop".
    pub how: String,
    /// A quest gives it. The quests of the CSV files say more about the same way.
    pub by_quest: bool,
    pub needs: Vec<Target>,
    /// What a merge shop takes for it.
    pub items: Vec<ItemCount>,
    pub ac_price: Option<i64>,
    pub member: Option<bool>,
    /// No longer offered.
    pub rare: bool,
    pub seasonal: Option<bool>,
    /// The yearly event a seasonal way belongs to.
    pub event: Option<String>,
    /// The months a seasonal way is open, 1 to 12. Empty when they are not known.
    pub months: Vec<u32>,
    pub choice: Option<BigChoice>,
    /// What is not known about it, in plain words.
    pub missing: Vec<String>,
}

/// What stops some accounts from a goal. `None` means not known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub ac_price: Option<i64>,
    pub in_season: Option<bool>,
    pub needs_group: Option<bool>,
    pub choice: Option<BigChoice>,
}

/// Minutes a goal takes, and minutes that doing it early saves on the rest. `None` means not
/// known; nothing is guessed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Time {
    pub takes: Option<u32>,
    pub saves: Option<u32>,
}

pub trait Facts {
    fn quests(&self) -> &[QuestFact];
    fn quest(&self, id: i32) -> Option<&QuestFact>;
    fn classes(&self) -> &[ClassFact];
    fn class(&self, name: &str) -> Option<&ClassFact>;
    /// Ids of every reputation that has a quest.
    fn reputations(&self) -> &[i32];
    /// The quests of each story slot, lowest step first. A story is a slot with a one-time quest.
    /// Its steps up to the last of those count even when the game lets a quest be repeated: each
    /// one opens the next.
    fn stories(&self) -> &BTreeMap<i32, Vec<i32>>;
    fn gold_cap(&self) -> i64;

    fn reputation_name(&self, _id: i32) -> Option<&str> {
        None
    }
    /// Things needed first, beyond what the quests themselves say.
    fn needs(&self, _target: &Target) -> Vec<Target> {
        Vec::new()
    }
    fn limits(&self, _target: &Target) -> Limits {
        Limits::default()
    }
    /// Every known way to get a class, apart from the quests in [`ClassFact::quests`].
    fn ways(&self, _class: &str) -> &[Way] {
        &[]
    }
    /// The month it is now, 1 to 12.
    fn month(&self) -> u32 {
        chrono::Local::now().month()
    }
    fn time(&self, _target: &Target) -> Time {
        Time::default()
    }
}

/// Facts from `quests.csv` and `items.csv`.
#[derive(Debug, Default)]
pub struct CsvFacts {
    quests: Vec<QuestFact>,
    by_id: HashMap<i32, usize>,
    classes: Vec<ClassFact>,
    reputations: Vec<i32>,
    stories: BTreeMap<i32, Vec<i32>>,
}

impl CsvFacts {
    pub fn load(dir: &Path) -> Result<Self, String> {
        Self::from_text(&list_text(dir, QUESTS_CSV)?, &list_text(dir, ITEMS_CSV)?)
    }

    pub fn from_text(quests: &str, items: &str) -> Result<Self, String> {
        let mut out = Self {
            quests: read_quests(quests)?,
            ..Self::default()
        };
        out.classes = read_classes(items, &out.quests)?;
        let mut reputations = HashSet::new();
        for (n, q) in out.quests.iter().enumerate() {
            out.by_id.insert(q.id, n);
            reputations.extend(q.faction);
            // Slot 0 holds no story: its step can never be read as done.
            if q.once && q.slot > 0 {
                out.stories.entry(q.slot).or_default().push(q.id);
            }
        }
        let last: HashMap<i32, i32> = (out.stories.iter())
            .filter_map(|(slot, ids)| Some((*slot, ids.iter().map(|id| out.quests[out.by_id[id]].value).max()?)))
            .collect();
        for q in out.quests.iter().filter(|q| !q.once && q.slot > 0 && q.value > 0) {
            if last.get(&q.slot).is_some_and(|last| q.value <= *last) {
                out.stories.entry(q.slot).or_default().push(q.id);
            }
        }
        out.reputations = reputations.into_iter().collect();
        out.reputations.sort_unstable();
        for ids in out.stories.values_mut() {
            ids.sort_by_key(|id| (out.quests[out.by_id[id]].value, *id));
        }
        Ok(out)
    }

    fn asks_for_legion(&self, id: i32) -> bool {
        self.quest(id).is_some_and(|q| {
            q.requirements
                .iter()
                .any(|r| r.name.starts_with("Legion Token"))
        })
    }
}

impl Facts for CsvFacts {
    fn quests(&self) -> &[QuestFact] {
        &self.quests
    }

    fn quest(&self, id: i32) -> Option<&QuestFact> {
        self.by_id.get(&id).map(|n| &self.quests[*n])
    }

    fn classes(&self) -> &[ClassFact] {
        &self.classes
    }

    fn class(&self, name: &str) -> Option<&ClassFact> {
        self.classes.iter().find(|c| same_name(&c.name, name))
    }

    fn reputations(&self) -> &[i32] {
        &self.reputations
    }

    fn stories(&self) -> &BTreeMap<i32, Vec<i32>> {
        &self.stories
    }

    fn gold_cap(&self) -> i64 {
        GOLD_CAP
    }

    fn limits(&self, target: &Target) -> Limits {
        // Legion Tokens are only paid to members of the Legion.
        let legion = match target {
            Target::Class { name } => self.class(name).is_some_and(|c| {
                !c.quests.is_empty() && c.quests.iter().all(|q| self.asks_for_legion(*q))
            }),
            _ => false,
        };
        Limits {
            choice: legion.then_some(BigChoice::JoinLegion),
            ..Limits::default()
        }
    }
}

/// The columns of a table, by name.
struct Rows {
    columns: HashMap<String, usize>,
    rows: Vec<Vec<String>>,
}

impl Rows {
    fn read(text: &str, file: &str, needed: &[&str]) -> Result<Self, String> {
        let mut rows = parse_csv(text).map_err(|e| format!("{file}: {e}"))?;
        if rows.is_empty() {
            return Err(format!("{file} is empty"));
        }
        let columns: HashMap<String, usize> = rows
            .remove(0)
            .iter()
            .enumerate()
            .map(|(n, name)| (name.trim_start_matches('\u{feff}').trim().to_string(), n))
            .collect();
        match needed.iter().find(|n| !columns.contains_key(**n)) {
            Some(missing) => Err(format!("{file} has no column {missing}")),
            None => Ok(Self { columns, rows }),
        }
    }

    fn text<'a>(&self, row: &'a [String], column: &str) -> &'a str {
        self.columns
            .get(column)
            .and_then(|n| row.get(*n))
            .map_or("", |s| s.trim())
    }

    fn flag(&self, row: &[String], column: &str) -> bool {
        matches!(self.text(row, column), "true" | "1")
    }
}

fn read_quests(text: &str) -> Result<Vec<QuestFact>, String> {
    let needed = [
        "quest_id",
        "name",
        "member",
        "level",
        "once",
        "slot",
        "value",
        "faction_id",
        "faction_rep",
        "requirements",
        "rewards",
    ];
    let table = Rows::read(text, QUESTS_CSV, &needed)?;
    let mut seen = HashSet::new();
    Ok(table
        .rows
        .iter()
        .filter_map(|row| {
            let id: i32 = table.text(row, "quest_id").parse().ok()?;
            let faction = table
                .text(row, "faction_id")
                .parse()
                .ok()
                .filter(|f| *f > NO_FACTION);
            seen.insert(id).then(|| QuestFact {
                id,
                name: table.text(row, "name").to_string(),
                member: table.flag(row, "member"),
                level: table.text(row, "level").parse().unwrap_or(0),
                once: table.flag(row, "once"),
                // A row that does not say is a quest with no record, never slot 0.
                slot: table.text(row, "slot").parse().unwrap_or(-1),
                value: table.text(row, "value").parse().unwrap_or(0),
                faction,
                faction_points: table.text(row, "faction_rep").parse().unwrap_or(0),
                requirements: parse_item_counts(table.text(row, "requirements")),
                rewards: parse_item_counts(table.text(row, "rewards")),
            })
        })
        .collect())
}

fn read_classes(text: &str, quests: &[QuestFact]) -> Result<Vec<ClassFact>, String> {
    let table = Rows::read(text, ITEMS_CSV, &["name", "type", "member", "ac"])?;
    let mut classes: BTreeMap<String, ClassFact> = BTreeMap::new();
    for row in table
        .rows
        .iter()
        .filter(|r| table.text(r, "type") == "Class")
    {
        let name = table.text(row, "name");
        if name.is_empty() {
            continue;
        }
        let (member, ac) = (table.flag(row, "member"), table.flag(row, "ac"));
        classes
            .entry(name.to_lowercase())
            .and_modify(|c| {
                c.member = c.member.map(|m| m && member);
                c.ac = c.ac.map(|a| a && ac);
            })
            .or_insert_with(|| ClassFact {
                name: name.to_string(),
                member: Some(member),
                ac: Some(ac),
                quests: Vec::new(),
            });
    }
    for quest in quests {
        for reward in &quest.rewards {
            if let Some(class) = classes.get_mut(&reward.name.to_lowercase()) {
                class.quests.push(quest.id);
            }
        }
    }
    Ok(classes.into_values().collect())
}

impl Way {
    pub(super) fn required_choice(&self, facts: &dyn Facts) -> Option<BigChoice> {
        self.choice.or_else(|| {
            self.items
                .iter()
                .find_map(|i| ingredient_choice(facts, &i.name))
        })
    }
}

/// The choice a class's quest needs: only one every wiki row for the quest asks for, since a row
/// without it is a way around it.
pub(super) fn quest_choice(facts: &dyn Facts, class: &str) -> Option<BigChoice> {
    let mut choices = facts.ways(class).iter().filter(|w| w.by_quest).map(|w| w.required_choice(facts));
    let first = choices.next()??;
    choices.all(|c| c == Some(first)).then_some(first)
}

/// A prerequisite may itself be made only by routes behind a permanent choice.
/// Revisit neither a cycle nor an unknown item as proof of a choice.
pub(super) fn ingredient_choice(facts: &dyn Facts, name: &str) -> Option<BigChoice> {
    fn needs(facts: &dyn Facts, name: &str, path: &mut Vec<String>) -> bool {
        if same_name(name, "Legion Token") {
            return true;
        }
        let ways = facts.ways(name);
        if ways.is_empty() {
            return facts.limits(&Target::Class { name: name.into() }).choice
                == Some(BigChoice::JoinLegion);
        }
        if path.iter().any(|n| same_name(n, name)) {
            return false;
        }
        path.push(name.to_owned());
        let required = ways.iter().all(|way| {
            way.choice == Some(BigChoice::JoinLegion)
                || way.items.iter().any(|i| needs(facts, &i.name, path))
        });
        path.pop();
        required
    }
    needs(facts, name, &mut Vec::new()).then_some(BigChoice::JoinLegion)
}
