//! The AQW Wiki fact table joined onto the CSV facts. Where the two disagree the wiki wins, and
//! `disagreements` still shows both values. A thing the wiki does not say stays unknown.

use super::facts::{ClassFact, CsvFacts, Facts, Limits, QuestFact, Time, Way};
use super::goals::BigChoice;
use super::plan::Target;
use crate::gbot::{name_key as game_key, same_name};
use crate::script_library::data::ItemCount;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};

const CLASSES_JSON: &str = include_str!("../../data/aio/classes.json");
const REPUTATIONS_JSON: &str = include_str!("../../data/aio/reputations.json");

/// The line the app has to show wherever it shows these facts.
pub const WIKI_CREDIT: &str = "Facts from the AQW Wiki (aqwwiki.wikidot.com) and its \
    contributors, CC BY-SA 3.0 (https://creativecommons.org/licenses/by-sa/3.0/). Reorganised \
    into short values.";

/// The page an entry came from and the day it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub url: String,
    pub read: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Disagreement {
    pub what: String,
    pub wiki_member: bool,
    pub csv_member: bool,
}

#[derive(Deserialize)]
struct ClassFile {
    classes: Vec<WikiClass>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WikiClass {
    name: String,
    url: String,
    read: String,
    member_only: Option<bool>,
    rare: Option<bool>,
    seasonal: Option<bool>,
    season: Option<String>,
    /// The wiki tags the item as an AC item.
    #[serde(rename = "needsACItem")]
    ac_item: Option<bool>,
    needs: Needs,
    sources: Vec<Source>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Source {
    kind: Option<String>,
    from: String,
    maps: Vec<String>,
    member_only: Option<bool>,
    rare: Option<bool>,
    seasonal: Option<bool>,
    listing: Option<Needs>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Needs {
    level: Option<u32>,
    reputation: Option<Rank>,
    /// The name of a quest that has to be done.
    story: Option<String>,
    items: Vec<Item>,
    gold: Option<i64>,
    ac: Option<i64>,
    member_only: Option<bool>,
}

#[derive(Clone, Deserialize)]
struct Item {
    name: String,
    /// `None` when the page doesn't say how many.
    qty: Option<u32>,
}

#[derive(Clone, Deserialize)]
struct Rank {
    name: String,
    rank: u32,
}

#[derive(Deserialize)]
struct ReputationFile {
    reputations: Vec<WikiReputation>,
}

#[derive(Deserialize)]
struct WikiReputation {
    name: String,
    url: String,
    read: String,
    quests: Vec<WikiQuest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WikiQuest {
    name: String,
    member_only: Option<bool>,
}

pub struct WikiFacts {
    csv: CsvFacts,
    quests: Vec<QuestFact>,
    classes: Vec<ClassFact>,
    /// Every way to get a class, by the class name in small letters.
    ways: HashMap<String, Vec<Way>>,
    pages: HashMap<String, Page>,
    /// Reputation id to the wiki's name and page.
    names: HashMap<i32, (String, Page)>,
    disagreements: Vec<Disagreement>,
}

impl WikiFacts {
    /// The owner's lists in `folder` with the wiki's facts on top.
    pub fn load(folder: &std::path::Path) -> Result<Self, String> {
        Self::new(CsvFacts::load(folder)?)
    }

    /// [`Self::load`], or the wiki's facts alone where the lists are missing or damaged, with why.
    /// Levels and gold need no list. A class goal still does, and says so.
    pub fn load_or_wiki(folder: &std::path::Path) -> Result<(Self, Option<String>), String> {
        match Self::load(folder) {
            Ok(facts) => Ok((facts, None)),
            Err(why) => Ok((Self::new(CsvFacts::default())?, Some(why))),
        }
    }

    pub fn new(csv: CsvFacts) -> Result<Self, String> {
        Self::from_text(csv, CLASSES_JSON, REPUTATIONS_JSON)
    }

    pub fn from_text(csv: CsvFacts, classes: &str, reputations: &str) -> Result<Self, String> {
        let wiki = serde_json::from_str::<ClassFile>(classes)
            .map_err(|e| format!("classes.json: {e}"))?
            .classes;
        let reputations = serde_json::from_str::<ReputationFile>(reputations)
            .map_err(|e| format!("reputations.json: {e}"))?
            .reputations;
        let mut out = Self {
            quests: csv.quests().to_vec(),
            classes: csv.classes().to_vec(),
            csv,
            ways: HashMap::new(),
            pages: HashMap::new(),
            names: HashMap::new(),
            disagreements: Vec::new(),
        };
        out.join_reputations(&reputations);
        out.join_classes(&wiki);
        Ok(out)
    }

    /// The wiki has a page for each version of a class, such as "(Merge)" and "(AC)". The
    /// versions are one class here, and each version adds its ways.
    fn join_classes(&mut self, wiki: &[WikiClass]) {
        let mut versions: BTreeMap<String, Vec<&WikiClass>> = BTreeMap::new();
        for class in wiki {
            versions.entry(key(&class.name)).or_default().push(class);
        }
        for (key, versions) in versions {
            let member = all_agree(versions.iter().map(|w| w.member_only));
            let at = self.classes.iter().position(|c| self::key(&c.name) == key);
            match at {
                Some(at) => {
                    let class = &mut self.classes[at];
                    if let (Some(wiki_member), Some(csv_member)) = (member, class.member)
                        && wiki_member != csv_member
                    {
                        self.disagreements.push(Disagreement {
                            what: class.name.clone(),
                            wiki_member,
                            csv_member,
                        });
                    }
                    class.member = member.or(class.member);
                }
                None => self.classes.push(ClassFact {
                    name: base_name(&versions[0].name).to_string(),
                    member,
                    ac: all_agree(versions.iter().map(|w| w.ac_item)),
                    quests: Vec::new(),
                }),
            }
            let first = versions[0];
            self.pages.insert(
                key.clone(),
                Page {
                    url: first.url.clone(),
                    read: first.read.clone(),
                },
            );
            self.ways.insert(key, Vec::new());
        }
        self.classes.sort_by_cached_key(|c| c.name.to_lowercase());
        // The ways come last: a merge can ask for another class, so every name has to be there.
        for class in wiki {
            let key = key(&class.name);
            let mut ways = self.ways.remove(&key).unwrap_or_default();
            for way in self.ways_of(class) {
                let same = ways.iter_mut().find(|w| {
                    let months = way.months.clone();
                    Way { months, ..(*w).clone() } == way && w.months.is_empty() == way.months.is_empty()
                });
                match same {
                    Some(same) => {
                        same.months.extend(&way.months);
                        same.months.sort_unstable();
                        same.months.dedup();
                    }
                    None => ways.push(way),
                }
            }
            self.ways.insert(key, ways);
        }
    }

    fn ways_of(&self, class: &WikiClass) -> Vec<Way> {
        let listed = |s: &Source| {
            class.sources.iter().any(|other| {
                other.kind == s.kind
                    && other.listing.is_some()
                    && (other.from.contains(&s.from) || other.maps.contains(&s.from))
            })
        };
        if class.sources.is_empty() {
            let nowhere = Source::default();
            return vec![self.way(class, &nowhere)];
        }
        class
            .sources
            .iter()
            // A place and the shop in it are the same way; the shop says what it asks for.
            .filter(|s| s.listing.is_some() || !listed(s))
            .map(|s| self.way(class, s))
            .collect()
    }

    fn way(&self, class: &WikiClass, source: &Source) -> Way {
        let kind = source.kind.as_deref().unwrap_or_default();
        let (from, months) = place_and_months(&source.from);
        let how = match kind {
            _ if from.is_empty() => "the wiki names no place for it".to_string(),
            "shop" => format!("buy it at {from}"),
            "merge" => format!("merge it at {from}"),
            "quest" => format!("a quest at {from}"),
            "drop" => format!("a drop at {from}"),
            _ => format!("get it at {from}"),
        };
        let own = &class.needs;
        let listing = source.listing.clone();
        let mut missing = Vec::new();
        if from.is_empty() {
            missing.push("how to get this class is not known".to_string());
        } else if listing.is_none() && kind != "drop" && own.asks_nothing() {
            missing.push(format!("what it asks for is not known: {from}"));
        }
        let asked = listing.unwrap_or_default();
        // The class page's own price stands in only where no shop page was read.
        let own_price = source.listing.is_none() && !matches!(kind, "drop" | "quest");
        let gold = asked.gold.or(own.gold.filter(|_| own_price));
        let items = if own_price { &own.items } else { &asked.items };
        // A price in gold or items is the whole price.
        let paid = gold.is_some() || !items.is_empty();
        let ac_price = match asked.ac {
            None if paid || matches!(kind, "drop" | "quest") => Some(0),
            ac => ac.or(own.ac),
        };
        let mut needs = Vec::new();
        if let Some(level) = asked.level.or(own.level).filter(|l| *l > 1) {
            needs.push(Target::Level { level });
        }
        if let Some(rank) = asked.reputation.as_ref().or(own.reputation.as_ref()) {
            let id = self
                .names
                .iter()
                .find(|(_, (name, _))| same_name(name, rep_name(&rank.name)));
            match id {
                Some((id, _)) => needs.push(Target::Reputation {
                    id: *id,
                    rank: rank.rank,
                }),
                None => missing.push(format!(
                    "it needs rank {} with {}, and this account's rank there can't be read",
                    rank.rank, rank.name
                )),
            }
        }
        if let Some(quest) = asked.story.as_ref().or(own.story.as_ref()) {
            let mut steps = self
                .quests
                .iter()
                .filter(|q| q.slot > 0 && (q.once || q.value > 0) && name_key(&q.name) == name_key(quest));
            match (steps.next(), steps.next()) {
                (Some(step), None) => needs.push(Target::Story {
                    slot: step.slot,
                    step: step.value,
                }),
                _ => missing.push(format!(
                    "it needs this quest first, and whether it is done is not known: {quest}"
                )),
            }
        }
        if let Some(amount) = gold.filter(|g| *g > 0) {
            needs.push(Target::Gold { amount });
        }
        for item in items {
            let wanted = key(&item.name);
            if wanted != key(&class.name)
                && let Some(other) = self.classes.iter().find(|c| key(&c.name) == wanted)
            {
                needs.push(Target::Class {
                    name: other.name.clone(),
                });
            }
        }
        for item in items.iter().filter(|i| i.qty.is_none()) {
            missing.push(format!("how many it takes is not known: {}", item.name));
        }
        let legion = items.iter().any(|i| same_name(&i.name, "Legion Token"))
            || (kind == "quest" && own.items.iter().any(|i| same_name(&i.name, "Legion Token")));
        let seasonal = match (class.seasonal, source.seasonal) {
            _ if !months.is_empty() => Some(true),
            (Some(true), _) | (_, Some(true)) => Some(true),
            (class, source) => source.or(class),
        };
        let member = [class.member_only, source.member_only, asked.member_only];
        Way {
            kind: kind.into(),
            maps: source.maps.clone(),
            gold,
            how,
            by_quest: kind == "quest",
            needs,
            items: items
                .iter()
                .filter_map(|i| {
                    i.qty.map(|count| ItemCount {
                        name: i.name.clone(),
                        count,
                    })
                })
                .collect(),
            ac_price,
            member: if member.contains(&Some(true)) {
                Some(true)
            } else {
                source.member_only.or(class.member_only)
            },
            rare: class.rare == Some(true) || source.rare == Some(true),
            event: class.season.clone().filter(|_| seasonal == Some(true)),
            months,
            seasonal,
            choice: legion.then_some(BigChoice::JoinLegion),
            missing,
        }
    }

    /// The wiki has no reputation ids, so a reputation takes the id that most of its quests
    /// have in the CSV. With no clear majority it stays without a name, and so does an id that
    /// two reputations vote for: neither gets its name or its member flags.
    fn join_reputations(&mut self, reputations: &[WikiReputation]) {
        // By name: comparing every wiki quest with every game quest took most of a start.
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, quest) in self.quests.iter().enumerate().filter(|(_, q)| q.faction.is_some()) {
            by_name.entry(name_key(&quest.name)).or_default().push(at);
        }
        let named = |name: &str| by_name.get(&name_key(name)).map_or(&[][..], Vec::as_slice);
        let mut won: Vec<(i32, &WikiReputation)> = Vec::new();
        for reputation in reputations {
            let mut votes: BTreeMap<i32, usize> = BTreeMap::new();
            let mut total = 0;
            for quest in &reputation.quests {
                let ids: HashSet<i32> =
                    named(&quest.name).iter().filter_map(|at| self.quests[*at].faction).collect();
                if let (1, Some(id)) = (ids.len(), ids.iter().next()) {
                    *votes.entry(*id).or_default() += 1;
                    total += 1;
                }
            }
            if let Some((id, _)) = votes.into_iter().find(|(_, n)| n * 2 > total) {
                won.push((id, reputation));
            }
        }
        let mut times: HashMap<i32, usize> = HashMap::new();
        for (id, _) in &won {
            *times.entry(*id).or_default() += 1;
        }
        for (id, reputation) in won {
            if times[&id] > 1 {
                continue;
            }
            let page = Page {
                url: reputation.url.clone(),
                read: reputation.read.clone(),
            };
            self.names.insert(id, (rep_name(&reputation.name).to_string(), page));
            for quest in &reputation.quests {
                let Some(member) = quest.member_only else {
                    continue;
                };
                for at in named(&quest.name) {
                    let fact = &mut self.quests[*at];
                    if fact.faction != Some(id) || fact.member == member {
                        continue;
                    }
                    self.disagreements.push(Disagreement {
                        what: fact.name.clone(),
                        wiki_member: member,
                        csv_member: fact.member,
                    });
                    // The wiki can add membership but never takes it away: a quest the game
                    // marks members only stays so, whatever a wiki page left out.
                    fact.member |= member;
                }
            }
        }
    }

    pub fn disagreements(&self) -> &[Disagreement] {
        &self.disagreements
    }

    /// Where the wiki facts about a class or a reputation came from.
    pub fn page(&self, target: &Target) -> Option<Page> {
        match target {
            Target::Class { name } | Target::ClassRank { name } => {
                self.pages.get(&key(name)).cloned()
            }
            Target::Reputation { id, .. } => self.names.get(id).map(|(_, page)| page.clone()),
            _ => None,
        }
    }
}

impl Needs {
    fn asks_nothing(&self) -> bool {
        self.level.is_none()
            && self.reputation.is_none()
            && self.story.is_none()
            && self.items.is_empty()
            && self.gold.is_none()
            && self.ac.is_none()
    }
}

/// The words the wiki puts after a class name to tell its versions apart.
const VERSIONS: [&str; 14] = [
    "legend",
    "non-legend",
    "0 ac",
    "ac",
    "class",
    "merge",
    "rare",
    "non-rare",
    "quest",
    "special",
    "free player",
    "member",
    "non-member",
    "location",
];

/// A name without the version at its end: "Paladin (Merge)" is "Paladin".
fn base_name(name: &str) -> &str {
    let mut name = name.trim();
    while let Some((start, version)) = name.strip_suffix(')').and_then(|n| n.rsplit_once('(')) {
        let version = version.trim().to_lowercase();
        let number = !version.is_empty() && version.chars().all(|c| c.is_ascii_digit());
        if start.trim().is_empty() || !(number || VERSIONS.contains(&version.as_str())) {
            break;
        }
        name = start.trim();
    }
    name
}

fn key(name: &str) -> String {
    base_name(name).to_lowercase()
}

/// The wiki calls a reputation "DoomWood Faction" on its own page and "DoomWood" where a class
/// asks for a rank, so the word is left off both.
fn rep_name(name: &str) -> &str {
    let name = name.trim();
    name.strip_suffix(" Faction").map_or(name, str::trim_end)
}

/// A name to look quests and items up by, as [`game_key`] with the wiki's spelling made the
/// game's: an ellipsis character is "..." and the ":" the wiki puts after many quest names is
/// left off.
pub(super) fn name_key(name: &str) -> String {
    let name = name.replace('\u{2026}', "...");
    game_key(name.trim().trim_end_matches(':').trim_end())
}

/// `Some(true)` when it holds for every version, `Some(false)` when it fails for one.
fn all_agree(versions: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut all = Some(true);
    for version in versions {
        match version {
            Some(false) => return Some(false),
            Some(true) => {}
            None => all = None,
        }
    }
    all
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Splits "Event Hub (August)" into the place and its months. A month with a year behind it
/// was one time only, so it stays part of the name.
fn place_and_months(from: &str) -> (String, Vec<u32>) {
    let from = base_name(from);
    let Some((place, inside)) = from.strip_suffix(')').and_then(|n| n.rsplit_once('(')) else {
        return (from.to_string(), Vec::new());
    };
    let months: Option<Vec<u32>> = inside
        .split([',', '-', '/', '&', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let at = MONTHS.iter().position(|m| word.eq_ignore_ascii_case(m))?;
            u32::try_from(at + 1).ok()
        })
        .collect();
    match months {
        Some(months) if !months.is_empty() => (place.trim().to_string(), months),
        _ => (from.to_string(), Vec::new()),
    }
}

impl Facts for WikiFacts {
    fn quests(&self) -> &[QuestFact] {
        &self.quests
    }

    fn quest(&self, id: i32) -> Option<&QuestFact> {
        self.quests.iter().find(|q| q.id == id)
    }

    fn classes(&self) -> &[ClassFact] {
        &self.classes
    }

    fn class(&self, name: &str) -> Option<&ClassFact> {
        let name = key(name);
        self.classes.iter().find(|c| key(&c.name) == name)
    }

    fn reputations(&self) -> &[i32] {
        self.csv.reputations()
    }

    fn stories(&self) -> &BTreeMap<i32, Vec<i32>> {
        self.csv.stories()
    }

    fn gold_cap(&self) -> i64 {
        self.csv.gold_cap()
    }

    fn reputation_name(&self, id: i32) -> Option<&str> {
        self.names.get(&id).map(|(name, _)| name.as_str())
    }

    fn needs(&self, target: &Target) -> Vec<Target> {
        self.csv.needs(target)
    }

    fn limits(&self, target: &Target) -> Limits {
        self.csv.limits(target)
    }

    fn ways(&self, class: &str) -> &[Way] {
        self.ways.get(&key(class)).map_or(&[], Vec::as_slice)
    }

    fn time(&self, target: &Target) -> Time {
        self.csv.time(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUESTS: &str = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,requirements,rewards\n\
        1,Sweep,true,1,false,-1,0,7,0,,\n";
    const ITEMS: &str = "name,type,member,ac\nMade Class,Class,0,0\nTwo Way,Class,0,0\n";
    const CLASSES: &str = r#"{"classes":[
        {"name":"Made Class","url":"u1","read":"d1","memberOnly":true,"needs":{},
         "sources":[{"kind":"shop","from":"Made Shop","listing":{"reputation":{"name":"Madeville","rank":4},"ac":500}}]},
        {"name":"Two Way","url":"u2","read":"d2","memberOnly":null,"needs":{"ac":900},
         "sources":[{"kind":"shop","from":"Old Shop","listing":null},
                    {"kind":"merge","from":"New Shop","listing":{"items":[{"name":"Shard","qty":30}]}}]},
        {"name":"Wiki Only (Rare)","url":"u3","read":"d3","memberOnly":null,"rare":true,"needs":{},"sources":[]}]}"#;
    const REPUTATIONS: &str = r#"{"reputations":[{"name":"Madeville","url":"r1","read":"d3",
        "quests":[{"name":"Sweep","memberOnly":false}]}]}"#;

    fn facts() -> WikiFacts {
        let csv = CsvFacts::from_text(QUESTS, ITEMS).unwrap();
        WikiFacts::from_text(csv, CLASSES, REPUTATIONS).unwrap()
    }

    fn class(name: &str) -> Target {
        Target::Class { name: name.into() }
    }

    #[test]
    fn the_wiki_wins_and_both_values_are_listed() {
        let facts = facts();
        assert_eq!(facts.class("Made Class").unwrap().member, Some(true));
        // The wiki can't make a members only quest free; the clash is still listed.
        assert!(facts.quest(1).unwrap().member);
        let both: Vec<_> = facts
            .disagreements()
            .iter()
            .map(|d| (d.what.as_str(), d.wiki_member, d.csv_member))
            .collect();
        assert_eq!(both, [("Sweep", false, true), ("Made Class", true, false)]);
    }

    #[test]
    fn needs_price_name_and_page_come_from_the_wiki() {
        let facts = facts();
        assert_eq!(facts.reputation_name(7), Some("Madeville"));
        let [way] = facts.ways("Made Class") else {
            panic!("{:?}", facts.ways("Made Class"));
        };
        assert_eq!(way.how, "buy it at Made Shop");
        assert_eq!(way.needs, [Target::Reputation { id: 7, rank: 4 }]);
        assert_eq!((way.ac_price, way.member), (Some(500), Some(true)));
        assert_eq!(facts.page(&class("Made Class")).unwrap().url, "u1");
        assert!(WIKI_CREDIT.contains("CC BY-SA 3.0"));
    }

    #[test]
    fn each_way_keeps_its_own_price() {
        let facts = facts();
        let ways: Vec<_> = facts
            .ways("Two Way")
            .iter()
            .map(|w| (w.how.as_str(), w.ac_price, w.items.len()))
            .collect();
        assert_eq!(
            ways,
            [
                ("buy it at Old Shop", Some(900), 0),
                ("merge it at New Shop", Some(0), 1)
            ]
        );
        assert_eq!(facts.class("Two Way").unwrap().member, Some(false));
    }

    #[test]
    fn a_class_only_the_wiki_knows_is_listed_with_nothing_guessed() {
        let facts = facts();
        let class = facts.class("Wiki Only").unwrap();
        assert_eq!((class.member, class.ac), (None, None));
        let [way] = facts.ways("Wiki Only") else {
            panic!("{:?}", facts.ways("Wiki Only"));
        };
        assert!(way.rare && !way.missing.is_empty() && way.months.is_empty());
    }

    #[test]
    fn only_named_months_count() {
        let split = |from: &str| place_and_months(from);
        assert_eq!(split("Hub (June)"), ("Hub".into(), vec![6]));
        assert_eq!(split("Hub (June 2014)"), ("Hub (June 2014)".into(), vec![]));
        assert_eq!(split("Hub (East)"), ("Hub (East)".into(), vec![]));
    }

    #[test]
    fn the_wiki_never_makes_a_members_only_quest_free_and_class_ranks_find_their_reputation() {
        // Real DoomWood quest names. The shipped reputations.json now agrees with the game that
        // "Dark Spirit Orbs" is members only; the inline table below keeps the old wiki `false`.
        let quests = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,requirements,rewards\n\
            2001,De(ad)ception,false,1,false,-1,0,21,0,,\n\
            2002,A New Recruit,false,1,false,-1,0,21,0,,\n\
            2003,Essential Essences,false,1,false,-1,0,21,0,,\n\
            2004,Bust Some Dust,false,1,false,-1,0,21,0,,\n\
            2037,Dark Spirit Orbs,true,1,false,-1,0,21,0,,\n";
        let reputations = r#"{"reputations":[{"name":"DoomWood Faction","url":"r","read":"d","quests":[
            {"name":"De(ad)ception","memberOnly":false},{"name":"A New Recruit","memberOnly":false},
            {"name":"Essential Essences","memberOnly":false},{"name":"Bust Some Dust","memberOnly":false},
            {"name":"Dark Spirit Orbs","memberOnly":false}]}]}"#;
        let csv = CsvFacts::from_text(quests, ITEMS).unwrap();
        let facts = WikiFacts::from_text(csv, r#"{"classes":[]}"#, reputations).unwrap();
        assert!(facts.quest(2037).unwrap().member);
        assert!(facts.disagreements().iter().any(|d| d.what == "Dark Spirit Orbs"));
        let csv = CsvFacts::from_text(quests, ITEMS).unwrap();
        let facts = WikiFacts::new(csv).unwrap();
        assert!(facts.quest(2037).unwrap().member);
        assert!(!facts.disagreements().iter().any(|d| d.what == "Dark Spirit Orbs"));
        assert_eq!(facts.reputation_name(21), Some("DoomWood"));
        let ways = facts.ways("UndeadSlayer");
        let rank = Target::Reputation { id: 21, rank: 10 };
        assert!(ways.iter().any(|w| w.needs.contains(&rank)), "{ways:?}");
        assert!(!ways.iter().flat_map(|w| &w.missing).any(|m| m.contains("can't be read")), "{ways:?}");
    }

    #[test]
    fn a_story_step_counts_as_a_need_whether_or_not_it_is_one_time() {
        let quests = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,requirements,rewards\n\
            92,Hit Job,false,1,false,5,3,,0,,\n";
        let classes = r#"{"classes":[{"name":"Sneak","url":"u","read":"d","needs":{"story":"Hit Job:"},
            "sources":[{"kind":"shop","from":"Sneak Shop","listing":{"gold":100}}]}]}"#;
        let csv = CsvFacts::from_text(quests, ITEMS).unwrap();
        let facts = WikiFacts::from_text(csv, classes, r#"{"reputations":[]}"#).unwrap();
        let [way] = facts.ways("Sneak") else {
            panic!("{:?}", facts.ways("Sneak"));
        };
        assert!(way.needs.contains(&Target::Story { slot: 5, step: 3 }), "{way:?}");
        assert!(way.missing.is_empty(), "{way:?}");
    }

    #[test]
    fn a_wiki_name_key_drops_the_trailing_colon_and_reads_the_ellipsis() {
        assert_eq!(name_key("Rosetta Stones:"), name_key("rosetta stones"));
        assert_eq!(name_key("Mr Ded\u{2026} Dead"), name_key("Mr Ded... Dead"));
        assert_eq!(name_key("Legionnaire\u{2019}s Anima"), name_key("Legionnaire's Anima"));
        assert_eq!(rep_name("DoomWood Faction"), "DoomWood");
        assert_eq!(rep_name("Yokai"), "Yokai");
    }

    #[test]
    fn a_reputation_id_two_reputations_claim_gets_no_name_and_no_member_change() {
        let quests = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,requirements,rewards\n\
            1,Sweep,true,1,false,-1,0,7,0,,\n\
            2,Mop,false,1,false,-1,0,7,0,,\n";
        let reputations = r#"{"reputations":[
            {"name":"First","url":"r1","read":"d","quests":[{"name":"Sweep","memberOnly":true},{"name":"Mop","memberOnly":true}]},
            {"name":"Second","url":"r2","read":"d","quests":[{"name":"Mop","memberOnly":null}]}]}"#;
        let csv = CsvFacts::from_text(quests, ITEMS).unwrap();
        let facts = WikiFacts::from_text(csv, r#"{"classes":[]}"#, reputations).unwrap();
        assert_eq!(facts.reputation_name(7), None);
        assert!(!facts.quest(2).unwrap().member);
        assert!(facts.disagreements().is_empty());
    }

    #[test]
    fn the_shipped_tables_load() {
        let csv = CsvFacts::from_text(QUESTS, ITEMS).unwrap();
        let facts = WikiFacts::new(csv).unwrap();
        assert!(facts.classes().len() > 280);
        let mut months: Vec<u32> = facts
            .ways("Draco Knight")
            .iter()
            .flat_map(|w| w.months.clone())
            .collect();
        months.sort_unstable();
        assert_eq!(months, [6, 7, 8, 9]);
    }
}

#[cfg(test)]
mod limits_source {
    use super::*;

    #[test]
    fn the_limits_match_the_planner_and_name_their_source() {
        let data: serde_json::Value =
            serde_json::from_str(include_str!("../../data/aio/limits.json")).unwrap();
        for (rank, points) in data["rankPoints"]["value"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            assert_eq!(
                points.as_i64(),
                Some(crate::aio::rank_starts_at(rank as u32 + 1))
            );
        }
        assert_eq!(
            data["goldCap"]["value"].as_i64(),
            Some(CsvFacts::default().gold_cap())
        );
        assert_eq!(
            data["rankPoints"]["source"].as_str(),
            Some("https://aqwwiki.wikidot.com/exp-class-points-rep")
        );
        assert_eq!(
            data["goldCap"]["source"].as_str(),
            Some("https://aqwwiki.wikidot.com/december-2020")
        );
    }
}
