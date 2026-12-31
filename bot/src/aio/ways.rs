//! The quest chains that raise a reputation: the table in `data/aio/reputation-farms.json`, and
//! the farms one character can do now.
//!
//! The table holds a quest only when it can be turned in again and again. A farm that misses a
//! fact (the map, the monster, how many) stays in the table and is never offered.

use super::facts::Facts;
use super::plan::Target;
use super::scan::Scan;
use super::{Reading, TOP_RANK};
use crate::script_library::chain::{ChainStep, FarmSection, QuestChain};
use serde::Deserialize;
use std::sync::OnceLock;

const SHIPPED: &str = include_str!("../../data/aio/reputation-farms.json");

/// One item the quest asks for and where it comes from.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FarmStep {
    /// The name `/join` takes. Not known on a farm that is not complete.
    pub map: Option<String>,
    pub monsters: Vec<String>,
    pub item: String,
    pub count: u32,
    /// A quest item that is gone after the turn-in.
    pub temp: bool,
    /// What is only a guess about this step, in plain words. A farm with one is never run.
    #[serde(default)]
    pub guess: Option<String>,
}

/// A quest that raises a reputation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Farm {
    /// The game's number for the quest.
    pub quest: Option<i32>,
    pub name: String,
    pub giver: String,
    /// The wiki page the farm was read from, and the day.
    pub page: String,
    pub read: Option<String>,
    /// Reputation points for one turn-in.
    pub points: Option<u32>,
    pub daily: bool,
    pub seasonal: bool,
    /// Members only. `None` means not known.
    pub member: Option<bool>,
    pub level: Option<u32>,
    /// The rank in this reputation that the quest asks for.
    pub rank: u32,
    pub steps: Vec<FarmStep>,
    /// What is not known yet. Empty on a farm that can be run.
    pub missing: Vec<String>,
}

/// A reputation and every repeatable quest that raises it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReputationFarms {
    pub name: String,
    /// The game's id for the reputation.
    pub id: Option<i32>,
    pub page: String,
    pub read: String,
    pub farms: Vec<Farm>,
    /// Why no farm of this reputation can be run.
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct FarmBook {
    pub reputations: Vec<ReputationFarms>,
}

/// Why a farm is shut for a character. In the order the player is told: what playing on opens
/// comes first.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Shut {
    Level(u32),
    Rank(u32),
    Story,
    Unread(String),
    Daily,
    Season,
    Members,
}

impl Shut {
    fn reason(&self, name: &str) -> String {
        match self {
            Self::Level(need) => format!("the first {name} farm needs level {need}"),
            Self::Rank(need) => {
                format!("every known {name} farm needs rank {need} or more in it first")
            }
            Self::Story => format!("finish the story that opens the {name} quests first"),
            Self::Unread(why) => format!("can't tell which {name} farm is open: {why}"),
            Self::Daily => format!("{name} only has quests for once a day"),
            Self::Season => format!("the {name} quests are only there for a part of the year"),
            Self::Members => format!("every {name} farm left is for members only"),
        }
    }

    /// The same for one farm, in a few words.
    fn note(&self) -> String {
        match self {
            Self::Level(need) => format!("needs level {need}"),
            Self::Rank(need) => format!("needs rank {need}"),
            Self::Story => "its story comes first".into(),
            Self::Unread(why) => format!("can't tell if it is open: {why}"),
            Self::Daily => "once a day".into(),
            Self::Season => "only a part of the year".into(),
            Self::Members => "members only".into(),
        }
    }
}

/// A farm the player could ask about, and why it does not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    pub farm: String,
    /// Reputation points for one turn-in.
    pub points: u32,
    pub why: String,
}

impl Farm {
    /// Nothing is missing, so it can become a chain.
    pub fn complete(&self) -> bool {
        self.missing.is_empty()
            && self.quest.is_some()
            && self.points.is_some()
            && !self.steps.is_empty()
            && self.steps.iter().all(|s| {
                s.map.is_some() && !s.monsters.is_empty() && s.guess.is_none()
            })
    }

    fn shut(&self, id: i32, scan: &Scan, facts: &dyn Facts) -> Option<Shut> {
        if self.member == Some(true) && scan.member != Reading::Known(true) {
            return Some(Shut::Members);
        }
        if self.seasonal {
            return Some(Shut::Season);
        }
        if self.daily {
            return Some(Shut::Daily);
        }
        match (&scan.level, self.level.unwrap_or(1)) {
            (_, 0 | 1) => {}
            (Reading::Known(level), need) if *level >= need => {}
            (Reading::Known(_), need) => return Some(Shut::Level(need)),
            (Reading::Unknown(why), _) => return Some(Shut::Unread(why.clone())),
        }
        // A character that never did a quest for a reputation has no line for it in the game, so
        // only the farms that ask for no rank are open.
        let rank = scan.reputation_rank(id).known().copied().unwrap_or(1);
        if rank < self.rank {
            return Some(Shut::Rank(self.rank));
        }
        // Missing quest data is never read as open.
        let Some(quest) = facts.quest(self.quest?) else {
            return Some(Shut::Unread("the quest data is missing".into()));
        };
        if quest.slot > 0 && quest.value > 1 {
            match scan.story_step(quest.slot) {
                Reading::Known(step) if step >= quest.value - 1 => {}
                Reading::Known(_) => return Some(Shut::Story),
                Reading::Unknown(why) => return Some(Shut::Unread(why)),
            }
        }
        None
    }

    fn items(&self) -> u32 {
        self.steps.iter().map(|s| s.count).sum()
    }

    /// The chain that repeats this quest until it is stopped. It leaves cell and pad out: the wiki
    /// does not give them, and a hunt finds the room by its monster.
    fn chain(&self, reputation: &str) -> Result<QuestChain, String> {
        let (Some(quest), Some(points)) = (self.quest, self.points) else {
            return Err(format!("{}: not known: {}", self.name, self.missing.join(", ")));
        };
        let mut steps = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            let map = step.map.as_deref().ok_or_else(|| format!("{}: no map", self.name))?;
            let mut line = ChainStep::new(quest, map);
            line.monsters.clone_from(&step.monsters);
            line.item.clone_from(&step.item);
            line.count = step.count;
            line.temp = step.temp;
            steps.push(line);
        }
        let mut chain = QuestChain::new(&format!("AIO Beast: {reputation}, {}", self.name));
        chain.description = format!("{points} {reputation} points for each turn-in.");
        chain.farm = Some(FarmSection { steps, passes: 0 });
        chain.compile().map(|_| chain)
    }
}

impl FarmBook {
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("The reputation farm table: {e}"))
    }

    /// The table that ships with the app.
    pub fn shipped() -> &'static Self {
        static BOOK: OnceLock<FarmBook> = OnceLock::new();
        BOOK.get_or_init(|| {
            Self::parse(SHIPPED).unwrap_or_else(|e| {
                tracing::error!("{e}");
                Self::default()
            })
        })
    }

    pub fn reputation(&self, id: i32) -> Option<&ReputationFarms> {
        self.reputations.iter().find(|r| r.id == Some(id))
    }

    /// The farms [`Self::chains`] does not give, with their points known.
    fn left_out(&self, id: i32, scan: &Scan, facts: &dyn Facts) -> Vec<LeftOut> {
        let farms = self.reputation(id).map_or(&[][..], |r| &r.farms);
        farms
            .iter()
            .filter_map(|farm| {
                let why = if farm.complete() {
                    farm.shut(id, scan, facts)?.note()
                } else if let ([], Some(guess)) =
                    (&farm.missing[..], farm.steps.iter().find_map(|s| s.guess.as_ref()))
                {
                    format!("not known: {guess}")
                } else if farm.missing.is_empty() {
                    "not known well enough".into()
                } else {
                    let more = farm.missing.len().saturating_sub(2);
                    let first = farm.missing[..farm.missing.len() - more].join(", ");
                    match more {
                        0 => format!("not known: {first}"),
                        _ => format!("not known: {first} and {more} more"),
                    }
                };
                Some(LeftOut { farm: farm.name.clone(), points: farm.points?, why })
            })
            .collect()
    }

    fn chains(
        &self,
        id: i32,
        rank: u32,
        scan: &Scan,
        facts: &dyn Facts,
    ) -> Result<Vec<QuestChain>, String> {
        if scan
            .reputation_rank(id)
            .known()
            .is_some_and(|have| *have >= rank.min(TOP_RANK))
        {
            return Ok(Vec::new());
        }
        let Some(reputation) = self.reputation(id) else {
            let name = facts.reputation_name(id).unwrap_or("this reputation");
            return Err(format!("no farm is known for {name} yet"));
        };
        let name = reputation.name.as_str();
        let mut open = Vec::new();
        let mut shut = Vec::new();
        for farm in reputation.farms.iter().filter(|f| f.complete()) {
            match farm.shut(id, scan, facts) {
                None => open.push(farm),
                Some(why) => shut.push(why),
            }
        }
        if open.is_empty() {
            return Err(shut.iter().min().map_or_else(
                || format!("no complete farm is known for {name} yet"),
                |why| why.reason(name),
            ));
        }
        // A quest nobody marks as free or members only may be refused, so it comes last.
        open.sort_by_key(|f| (f.member.is_none(), std::cmp::Reverse(f.points), f.items()));
        open.into_iter().map(|f| f.chain(name)).collect()
    }
}

/// The points one turn-in of a chain made by [`Farm::chain`] gives, from its description.
pub fn turn_in_points(chain: &QuestChain) -> Option<u32> {
    let text = chain.description.strip_suffix(" points for each turn-in.")?;
    text.split(' ').next()?.parse().ok()
}

/// The quest chains that raise `target` now, best points for one turn-in first. The first is the
/// one to run; the others are there when it can't go on. Each repeats until it is stopped. A new
/// rank can open a better quest, so ask again after every rank.
///
/// Empty when the rank is reached. The error is the reason to show the player.
pub fn chains_for(
    target: &Target,
    scan: &Scan,
    facts: &dyn Facts,
) -> Result<Vec<QuestChain>, String> {
    match target {
        Target::Reputation { id, rank } => FarmBook::shipped().chains(*id, *rank, scan, facts),
        Target::Level { .. } | Target::Gold { .. } => {
            Err("levels and gold come from the farm spots".into())
        }
        Target::Class { .. } | Target::ClassRank { .. } | Target::Story { .. } => {
            Err("no quest chain is known for this yet".into())
        }
    }
}

/// The farms for `target` that [`chains_for`] leaves out, and why.
pub fn left_out(target: &Target, scan: &Scan, facts: &dyn Facts) -> Vec<LeftOut> {
    match target {
        Target::Reputation { id, .. } => FarmBook::shipped().left_out(*id, scan, facts),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::facts::CsvFacts;
    use super::super::scan::{OwnedReputation, Stories};
    use super::*;

    const SAND: i32 = 15;
    const ITEMS: &str = "name,type,member,ac\nX,Sword,0,0\n";

    fn facts() -> CsvFacts {
        let head = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,requirements,rewards\n";
        let rows = "10,Small,false,1,false,-1,0,15,0,,\n\
                    11,Big,false,1,false,-1,0,15,3600,,\n\
                    12,Members,true,1,false,-1,0,15,0,,\n\
                    13,Story,false,1,false,7,3,15,0,,\n";
        CsvFacts::from_text(&format!("{head}{rows}"), ITEMS).unwrap()
    }

    fn farm(quest: i32, points: u32) -> Farm {
        Farm {
            quest: Some(quest),
            name: format!("Quest {quest}"),
            giver: "Zahad".into(),
            page: "https://aqwwiki.wikidot.com/zahad-s-quests".into(),
            read: None,
            points: Some(points),
            daily: false,
            seasonal: false,
            member: Some(false),
            level: Some(1),
            rank: 1,
            steps: vec![FarmStep {
                map: Some("sandsea".into()),
                monsters: vec!["Cactus Creeper".into()],
                item: "Needle".into(),
                count: 5,
                temp: true,
                guess: None,
            }],
            missing: Vec::new(),
        }
    }

    fn book(farms: Vec<Farm>) -> FarmBook {
        FarmBook {
            reputations: vec![ReputationFarms {
                name: "Sandsea".into(),
                id: Some(SAND),
                page: String::new(),
                read: String::new(),
                farms,
                missing: Vec::new(),
            }],
        }
    }

    fn who(level: u32, member: bool, rank: u32) -> Scan {
        let mut scan = Scan::nothing("not read");
        scan.level = Reading::Known(level);
        scan.member = Reading::Known(member);
        scan.reputations = Reading::Known(vec![OwnedReputation {
            id: Some(SAND),
            name: "Sandsea".into(),
            rank,
        }]);
        scan
    }

    #[test]
    fn a_farm_left_out_says_why_in_a_few_words() {
        let named = |name: &str, farm: Farm| Farm { name: name.into(), ..farm };
        let book = book(vec![
            named("Open", farm(10, 100)),
            named("Ranked", Farm { rank: 4, ..farm(11, 300) }),
            named("Members", Farm { member: Some(true), ..farm(12, 400) }),
            named("Strong", Farm { level: Some(60), ..farm(10, 500) }),
            named("Holes", Farm { missing: vec!["where X comes from".into()], ..farm(10, 900) }),
            named("Guessed", {
                let mut guessed = farm(10, 950);
                guessed.steps[0].guess = Some("whether Boss can be beaten without a group".into());
                assert!(!guessed.complete());
                guessed
            }),
            named("Pointless", Farm { points: None, missing: vec!["points".into()], ..farm(10, 0) }),
        ]);
        let told: Vec<_> = book
            .left_out(SAND, &who(20, false, 1), &facts())
            .into_iter()
            .map(|l| format!("{} {}: {}", l.farm, l.points, l.why))
            .collect();
        assert_eq!(
            told,
            [
                "Ranked 300: needs rank 4",
                "Members 400: members only",
                "Strong 500: needs level 60",
                "Holes 900: not known: where X comes from",
                "Guessed 950: not known: whether Boss can be beaten without a group",
            ]
        );
    }

    fn quests(book: &FarmBook, scan: &Scan) -> Result<Vec<i32>, String> {
        let chains = book.chains(SAND, 10, scan, &facts())?;
        Ok(chains
            .iter()
            .map(|c| c.farm.as_ref().unwrap().steps[0].quest)
            .collect())
    }

    #[test]
    fn a_better_quest_opens_with_the_rank() {
        let mut big = farm(11, 500);
        big.rank = 3;
        let book = book(vec![farm(10, 100), big]);
        assert_eq!(quests(&book, &who(1, false, 1)).unwrap(), [10]);
        assert_eq!(quests(&book, &who(1, false, 3)).unwrap(), [11, 10]);
        assert!(quests(&book, &who(1, false, 10)).unwrap().is_empty());
    }

    #[test]
    fn a_members_quest_needs_a_known_member() {
        let mut paid = farm(12, 900);
        paid.member = Some(true);
        let all = book(vec![farm(10, 100), paid.clone()]);
        assert_eq!(quests(&all, &who(1, true, 1)).unwrap(), [12, 10]);
        assert_eq!(quests(&all, &who(1, false, 1)).unwrap(), [10]);
        let only = book(vec![paid]);
        let mut unread = who(1, false, 1);
        unread.member = Reading::unknown("not read");
        for scan in [who(1, false, 1), unread] {
            assert!(quests(&only, &scan).unwrap_err().contains("members only"));
        }
    }

    #[test]
    fn a_quest_nobody_marks_comes_after_the_known_ones() {
        let mut unsure = farm(11, 900);
        unsure.member = None;
        let book = book(vec![unsure, farm(10, 100)]);
        assert_eq!(quests(&book, &who(1, false, 1)).unwrap(), [10, 11]);
    }

    #[test]
    fn the_level_and_the_story_have_to_be_there() {
        let mut high = farm(10, 100);
        high.level = Some(50);
        let high = book(vec![high]);
        let why = quests(&high, &who(20, false, 1)).unwrap_err();
        assert!(why.contains("level 50"), "{why}");
        assert_eq!(quests(&high, &who(50, false, 1)).unwrap(), [10]);

        let story = book(vec![farm(13, 100)]);
        let mut scan = who(50, false, 1);
        let mut steps = vec![0; 100];
        steps[7] = 1;
        scan.stories = Reading::Known(Stories { fields: vec![Reading::Known(steps.clone())] });
        assert!(quests(&story, &scan).unwrap_err().contains("story"));
        steps[7] = 2;
        scan.stories = Reading::Known(Stories { fields: vec![Reading::Known(steps)] });
        assert_eq!(quests(&story, &scan).unwrap(), [13]);
    }

    #[test]
    fn a_farm_whose_quest_is_not_in_the_facts_is_not_taken_as_open() {
        let book = book(vec![farm(99, 100)]);
        let why = quests(&book, &who(50, false, 1)).unwrap_err();
        assert!(why.contains("the quest data is missing"), "{why}");
    }

    #[test]
    fn a_character_nothing_is_known_about_gets_the_open_farms_only() {
        let mut ranked = farm(11, 500);
        ranked.rank = 3;
        let scan = Scan::nothing("log in first");
        assert_eq!(quests(&book(vec![farm(10, 100), ranked]), &scan).unwrap(), [10]);
        let mut high = farm(10, 100);
        high.level = Some(50);
        assert!(quests(&book(vec![high]), &scan).unwrap_err().contains("log in first"));
    }

    #[test]
    fn once_a_day_seasonal_and_unfinished_farms_are_not_offered() {
        let change = |f: fn(&mut Farm)| {
            let mut one = farm(10, 100);
            f(&mut one);
            quests(&book(vec![one]), &who(1, false, 1)).unwrap_err()
        };
        assert!(change(|f| f.daily = true).contains("once a day"));
        assert!(change(|f| f.seasonal = true).contains("part of the year"));
        assert!(change(|f| f.missing.push("the map".into())).contains("no complete farm"));
        assert!(change(|f| f.steps[0].map = None).contains("no complete farm"));
        let none = FarmBook::default().chains(SAND, 10, &who(1, false, 1), &facts());
        assert!(none.unwrap_err().contains("no farm is known"));
    }

    #[test]
    fn the_chain_repeats_and_leaves_the_room_to_the_hunt() {
        let chains = book(vec![farm(10, 100)])
            .chains(SAND, 10, &who(1, false, 1), &facts())
            .unwrap();
        let section = chains[0].farm.as_ref().unwrap();
        assert_eq!(section.passes, 0);
        let line = &section.steps[0];
        let plain = ChainStep::new(10, "sandsea");
        assert_eq!((&line.cell, &line.pad), (&plain.cell, &plain.pad));
        assert_eq!((line.item.as_str(), line.count, line.temp), ("Needle", 5, true));
    }

    #[test]
    fn every_shipped_farm_is_whole_or_says_what_is_missing() {
        let book = FarmBook::parse(SHIPPED).unwrap();
        assert!(!book.reputations.is_empty());
        let mut ids = std::collections::HashSet::new();
        for reputation in &book.reputations {
            assert!(reputation.id.is_none_or(|id| ids.insert(id)), "{}", reputation.name);
            let whole = reputation.farms.iter().filter(|f| f.complete()).count();
            assert_eq!(whole == 0, !reputation.missing.is_empty(), "{}", reputation.name);
            for farm in &reputation.farms {
                assert_eq!(farm.complete(), farm.missing.is_empty(), "{}", farm.name);
                assert!((1..=TOP_RANK).contains(&farm.rank), "{}", farm.name);
                if farm.complete() {
                    let chain = farm.chain(&reputation.name).unwrap();
                    assert_eq!(turn_in_points(&chain), farm.points, "{}", farm.name);
                }
            }
        }
    }

    #[test]
    fn other_goals_say_so() {
        let scan = Scan::nothing("x");
        for target in [Target::Class { name: "Mage".into() }, Target::Gold { amount: 5 }] {
            assert!(chains_for(&target, &scan, &facts()).is_err());
        }
    }
}
