//! "All stories": what to do for a story slot from the step the character is on. It answers
//! with our own quest chain when every quest left can be placed, else with scripts from the
//! player's own library that hold those quests, else with a plain reason. A script is only named
//! here (file name and quest ids): nothing is copied or started.

use super::Reading;
use super::facts::{Facts, QuestFact};
use super::scan::{Scan, TOP_STORY_VALUE};
use crate::script_library::chain::{ChainStep, QuestChain};
use crate::script_library::data::RefData;
use crate::script_library::item_index::{ItemIndex, SKUA_SCRIPTS_DIR};
use crate::script_library::risk::RiskKind;
use crate::script_library::skua::{OptionsForm, preview_cs};
use crate::script_library::templates::{QuestChainAnswers, TemplateResult, quest_chain};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

/// A story that does not move for this long after a turn-in is stuck.
pub const STUCK_AFTER: Duration = Duration::from_secs(5 * 60);

/// A script in the player's library and the quest ids written in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoryScript {
    /// Path under the scripts folder, with `/`.
    pub file: String,
    pub quests: BTreeSet<i32>,
}

/// The player's library, as much as a story needs of it.
pub trait Shelf {
    fn scripts(&self) -> &[StoryScript];
    /// Why this script must not be started by us, or `None`. The start still goes through the
    /// same gate and approval as when the player starts it.
    fn skip(&self, file: &str) -> Option<String>;
}

/// A script for the runner to start later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptStart {
    pub file: String,
    /// The quests left that the script holds.
    pub covers: Vec<i32>,
    /// Set when it must not be started, in plain words.
    pub skip: Option<String>,
}

/// How to do what is left of a story.
#[derive(Clone, Debug)]
pub enum StoryWay {
    /// No step is left.
    Done,
    Chain(Box<TemplateResult>),
    /// Run in this order.
    Scripts(Vec<ScriptStart>),
    Nothing(String),
}

/// A quest for each step of a slot that is not done at `step`, in order. Of several quests at
/// one step any will do, so the easiest is taken.
pub fn quests_left(slot: i32, step: i32, facts: &dyn Facts) -> Vec<&QuestFact> {
    let mut left: BTreeMap<i32, &QuestFact> = BTreeMap::new();
    for q in facts.stories().get(&slot).into_iter().flatten().filter_map(|id| facts.quest(*id)) {
        if q.value <= step || q.value > TOP_STORY_VALUE {
            continue;
        }
        let easier = |old: &QuestFact| (q.member, q.level, q.id) < (old.member, old.level, old.id);
        if left.get(&q.value).is_none_or(|old| easier(old)) {
            left.insert(q.value, q);
        }
    }
    left.into_values().collect()
}

/// What keeps our own chain from doing a quest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stop {
    /// The quest is not in the quest data.
    NoQuest,
    /// The quest data lists nothing to bring: a talk or click quest, or a quest we know too little of.
    NothingListed,
    /// An item is only known from a shop, and a story run buys nothing.
    Shop,
    /// An item is only known as the reward of another quest.
    Reward,
    /// No map and monster are known for an item.
    NoPlace,
}

impl Stop {
    pub fn text(self) -> &'static str {
        match self {
            Self::NoQuest => "the quest is not in the quest data",
            Self::NothingListed => "the quest data lists nothing to bring (talk or click)",
            Self::Shop => "an item is only known from a shop",
            Self::Reward => "an item is only known as another quest's reward",
            Self::NoPlace => "no known map and monster for an item",
        }
    }
}

/// Everything that keeps our own chain from doing this quest, with the item it is about (empty
/// when it is about the quest). Empty when the chain can do it.
pub fn stops(data: &RefData, quest: i32) -> Vec<(Stop, String)> {
    let Some(q) = data.quest(quest) else { return vec![(Stop::NoQuest, String::new())] };
    if q.requirements.is_empty() {
        // Our own item facts win; the wiki only speaks where the quest data lists nothing.
        return if WIKI_QUESTS.contains_key(&quest) { Vec::new() } else { vec![(Stop::NothingListed, String::new())] };
    }
    let missing = q.requirements.iter().filter(|r| !placed(data, quest, &r.name));
    missing
        .map(|r| {
            let sold = || data.shops.iter().any(|s| s.items_seen.iter().any(|i| i.eq_ignore_ascii_case(&r.name)));
            let stop = if !data.quests_rewarding(&r.name).is_empty() {
                Stop::Reward
            } else if sold() {
                Stop::Shop
            } else {
                Stop::NoPlace
            };
            (stop, r.name.clone())
        })
        .collect()
}

/// A row of the shipped wiki drops, with the story quests it was written for.
#[derive(Debug, serde::Deserialize)]
struct WikiDrop {
    item: String,
    map: String,
    monster: String,
    quests: Vec<i32>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct WikiDropsFile {
    drops: Vec<WikiDrop>,
}

static WIKI_DROPS: LazyLock<BTreeMap<String, Vec<WikiDrop>>> = LazyLock::new(|| {
    let file: WikiDropsFile = serde_json::from_str(include_str!("../../data/aio/story-drops.json")).unwrap_or_default();
    let mut drops: BTreeMap<String, Vec<WikiDrop>> = BTreeMap::new();
    for d in file.drops {
        drops.entry(super::wiki::name_key(&d.item)).or_default().push(d);
    }
    drops
});

/// Where the wiki says this quest's item drops. Quest items often share a name ("Soldiers
/// Defeated"), and each one only drops for its own quest, so another quest's rows say nothing.
fn wiki_spots(quest: i32, item: &str) -> Vec<&'static WikiDrop> {
    // The wiki and the game spell some names differently: an ellipsis character, curly quotes.
    let rows = WIKI_DROPS.get(&super::wiki::name_key(item)).into_iter().flatten();
    rows.filter(|d| d.quests.contains(&quest)).collect()
}

/// Whether the player's own tables place this item.
fn own_place(data: &RefData, item: &str) -> bool {
    data.drop_sources(item)
        .iter()
        .any(|s| data.drops_of(&s.map, &s.monster).iter().any(|i| i.eq_ignore_ascii_case(item)))
}

fn placed(data: &RefData, quest: i32, item: &str) -> bool {
    own_place(data, item) || !wiki_spots(quest, item).is_empty()
}

/// Sends a hunt to where this very quest's item drops, by the wiki, when the player's own tables do
/// not place the item or place it under a name several quests' items share. Of several maps, one
/// where the player's own monster list has the monster too comes first. When only a shared name
/// places the item, the place stays and the answer says that it is a guess.
fn aim(step: &mut ChainStep, data: &RefData) -> Option<String> {
    if step.item.is_empty() {
        return None;
    }
    let spots = wiki_spots(step.quest, &step.item);
    if own_place(data, &step.item) {
        if !data.shared_name(&step.item) {
            return None;
        }
        if spots.is_empty() {
            return Some(format!(
                "Quest {}: hunting {} on {} is a guess. Another quest asks for an item with the same name, and the place may be that one's.",
                step.quest, step.item, step.map
            ));
        }
    }
    let sure = |s: &&&WikiDrop| data.monsters_on(&s.map).iter().any(|m| m.eq_ignore_ascii_case(&s.monster));
    let here = |s: &&&WikiDrop| s.map == step.map;
    let best = spots.iter().find(|s| sure(s) && here(s)).or_else(|| spots.iter().find(sure));
    let Some(map) = best.or_else(|| spots.iter().find(here)).or(spots.first()).map(|s| &s.map) else { return None };
    step.map = map.clone();
    step.monsters = spots.iter().filter(|s| s.map == *map).map(|s| s.monster.clone()).collect();
    None
}

#[derive(Debug, serde::Deserialize)]
struct StoryReason {
    quest: i32,
    item: String,
    reason: String,
}

#[derive(Debug, Default, serde::Deserialize)]
struct StoryReasonsFile {
    reasons: Vec<StoryReason>,
}

static STORY_REASONS: LazyLock<BTreeMap<(i32, String), String>> = LazyLock::new(|| {
    let file: StoryReasonsFile = serde_json::from_str(include_str!("../../data/aio/story-reasons.json")).unwrap_or_default();
    file.reasons.into_iter().map(|r| ((r.quest, r.item.to_lowercase()), r.reason)).collect()
});

/// What keeps this step out, in words of its own where we know more than that no map and monster
/// are known. It only explains: the step stays out all the same.
fn reason(stop: Stop, quest: i32, item: &str) -> &'static str {
    let told = || STORY_REASONS.get(&(quest, item.to_lowercase())).map(String::as_str);
    if stop == Stop::NoPlace { told().unwrap_or(stop.text()) } else { stop.text() }
}

/// Why our own chain cannot do this quest, or `None` when it can.
fn unplaced(data: &RefData, quest: i32) -> Option<String> {
    let (stop, item) = stops(data, quest).into_iter().next()?;
    let name = data.quest(quest).map_or(String::new(), |q| format!(" ({})", q.name));
    let why = reason(stop, quest, &item);
    let item = if item.is_empty() || why.contains(&item) { String::new() } else { format!(": {item}") };
    Some(format!("quest {quest}{name}: {why}{item}"))
}

/// What the AQW Wiki says a story quest asks for, where our own quest data lists nothing: every
/// item with its amount, and one map where all the monsters that drop them stand.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
struct WikiQuest {
    id: i32,
    name: String,
    map: String,
    monsters: Vec<String>,
    items: Vec<WikiItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
struct WikiItem {
    name: String,
    count: u32,
}

#[derive(Debug, Default, serde::Deserialize)]
struct WikiQuestsFile {
    quests: Vec<WikiQuest>,
}

static WIKI_QUESTS: LazyLock<BTreeMap<i32, WikiQuest>> = LazyLock::new(|| {
    serde_json::from_str::<WikiQuestsFile>(include_str!("../../data/aio/story-quests.json"))
        .map(|f| f.quests.into_iter().map(|q| (q.id, q)).collect())
        .unwrap_or_default()
});

impl WikiQuest {
    /// The items and where they drop, in plain words.
    fn text(&self) -> String {
        let items: Vec<String> = self.items.iter().map(|i| format!("{} x{}", i.name, i.count)).collect();
        format!("{} from {} on {}", items.join(", "), self.monsters.join(", "), self.map)
    }

    /// One hunt until the game says the quest is ready to turn in, so a wrong amount on the wiki
    /// cannot end it early.
    fn step(&self) -> ChainStep {
        ChainStep {
            monsters: self.monsters.clone(),
            note: format!("From the AQW Wiki: {}.", self.text()),
            ..ChainStep::new(self.id, &self.map)
        }
    }
}

/// Our own chain for these quests in order. A quest the quest data lists nothing for is played by
/// what the wiki says of it, and is named as such.
fn chain_for(name: String, quests: &[i32], data: &RefData) -> Option<TemplateResult> {
    let wiki = |id: &i32| {
        let empty = data.quest(*id).is_some_and(|q| q.requirements.is_empty());
        WIKI_QUESTS.get(id).filter(|_| empty)
    };
    let own: Vec<i32> = quests.iter().copied().filter(|id| wiki(id).is_none()).collect();
    let mut made = if own.is_empty() {
        TemplateResult { chain: QuestChain::new(&name), gaps: Vec::new() }
    } else {
        let answers = QuestChainAnswers { name, quests: own, fallback_map: String::new(), farm: None };
        quest_chain(data, &answers).ok()?
    };
    let mut known = std::mem::take(&mut made.chain.steps);
    made.gaps.extend(known.iter_mut().filter_map(|s| aim(s, data)));
    for id in quests {
        if let Some(q) = wiki(id) {
            made.chain.steps.push(q.step());
            made.gaps.push(format!("Quest {id} ({}) is played by the AQW Wiki's word: {}.", q.name, q.text()));
        } else {
            made.chain.steps.extend(known.iter().filter(|s| s.quest == *id).cloned());
        }
    }
    let many = if quests.len() == 1 { "" } else { "s" };
    made.chain.description = format!("Made from {} story quest{many}.", quests.len());
    Some(made)
}

pub fn story_ways(slot: i32, step: &Reading<i32>, scan: &Scan, facts: &dyn Facts, data: &RefData, library: &dyn Shelf) -> StoryWay {
    // An unread story is never taken for one not yet begun.
    let step = match step {
        Reading::Known(step) => *step,
        Reading::Unknown(why) => return StoryWay::Nothing(format!("where this story stands is unknown: {why}")),
    };
    let left = quests_left(slot, step, facts);
    if left.is_empty() {
        return StoryWay::Done;
    }
    let ids: Vec<i32> = left.iter().map(|q| q.id).collect();
    let closed = scan.member == Reading::Known(false);
    // The first quest our own chain cannot do, and why. The quests before it can still be done.
    let barred = left.iter().enumerate().find_map(|(at, q)| {
        let why = if closed && q.member {
            Some(format!("quest {} ({}) needs membership", q.id, q.name))
        } else {
            unplaced(data, q.id)
        };
        why.map(|why| (at, why))
    });
    let (known, why) = barred.map_or((ids.len(), None), |(at, why)| (at, Some(why)));
    let own = || {
        let mut chain = chain_for(format!("Story {slot}"), &ids[..known], data)?;
        if let Some(why) = &why {
            chain.gaps.push(format!("Plays the first {known} of {} quests, then stops: {why}.", ids.len()));
        }
        Some(StoryWay::Chain(Box::new(chain)))
    };
    if why.is_none()
        && let Some(whole) = own()
    {
        return whole;
    }
    // A script cannot do a members' quest for this player either.
    let member = closed && left.iter().any(|q| q.member);
    let scripts = if member { None } else { scripts_for(&ids, library) };
    // A script that starts and does the whole story beats a part of it.
    if let Some(starts) = &scripts
        && starts[0].skip.is_none()
    {
        return StoryWay::Scripts(starts.clone());
    }
    if known > 0
        && let Some(part) = own()
    {
        return part;
    }
    match scripts {
        Some(starts) => StoryWay::Scripts(starts),
        None => StoryWay::Nothing(why.unwrap_or_else(|| "no chain or script does the whole story".to_string())),
    }
}

/// Story scripts before others, then the one that names the fewest other quests.
fn rank(script: &StoryScript, wanted: &[i32]) -> (usize, bool, String) {
    let other = script.quests.iter().filter(|q| !wanted.contains(q)).count();
    (other, !script.file.starts_with("Story/"), script.file.clone())
}

/// Army scripts need several accounts, and `Core*` files are what scripts include.
fn startable(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    !file.starts_with("Army/") && !name.starts_with("Core")
}

/// Scripts that together hold every quest in `ids`, or `None`.
fn scripts_for(ids: &[i32], library: &dyn Shelf) -> Option<Vec<ScriptStart>> {
    let all: Vec<&StoryScript> = library.scripts().iter().filter(|s| startable(&s.file)).collect();
    let mut todo: Vec<i32> = ids.to_vec();
    let mut starts = Vec::new();
    while let Some(&first) = todo.first() {
        let mut holding: Vec<&StoryScript> = all.iter().copied().filter(|s| s.quests.contains(&first)).collect();
        // Most of what is left first, so one whole-story script beats several parts.
        holding.sort_by_cached_key(|s| {
            let covered = todo.iter().filter(|q| s.quests.contains(q)).count();
            (std::cmp::Reverse(covered), rank(s, ids))
        });
        let mut skipped = None;
        let mut chosen = None;
        for script in holding {
            match library.skip(&script.file) {
                None => {
                    chosen = Some((script, None));
                    break;
                }
                Some(why) => skipped = skipped.or(Some((script, Some(why)))),
            }
        }
        let (script, skip) = chosen.or(skipped)?;
        let covers: Vec<i32> = todo.iter().copied().filter(|q| script.quests.contains(q)).collect();
        todo.retain(|q| !script.quests.contains(q));
        starts.push(ScriptStart { file: script.file.clone(), covers, skip });
    }
    Some(starts)
}

/// The player's scripts and the quests each one runs, from the item index of their library.
pub fn scripts_in(index: &ItemIndex) -> Vec<StoryScript> {
    index
        .scripts
        .iter()
        .map(|s| StoryScript {
            file: s.file.clone(),
            quests: s.story_quests.iter().filter_map(|q| i32::try_from(*q).ok()).collect(),
        })
        .collect()
}

/// Reads a script's saved options, as the Scripts window does.
pub type OptionsOf<'a> = dyn Fn(&Path, &str) -> Result<OptionsForm, String> + 'a;

/// The library on the player's computer.
pub struct LibraryShelf<'a> {
    pub root: &'a Path,
    pub scripts: Vec<StoryScript>,
    /// Why C# scripts cannot run here (`skua::skua_runner_missing`).
    pub cs_off: Option<String>,
    pub options: &'a OptionsOf<'a>,
}

impl Shelf for LibraryShelf<'_> {
    fn scripts(&self) -> &[StoryScript] {
        &self.scripts
    }

    fn skip(&self, file: &str) -> Option<String> {
        if let Some(why) = &self.cs_off {
            return Some(why.clone());
        }
        let path = self.root.join(SKUA_SCRIPTS_DIR).join(file);
        let (report, approval) = match preview_cs(&path, self.root) {
            Ok(preview) => preview,
            Err(why) => return Some(why),
        };
        if let Some(why) = report.blocked_reason() {
            return Some(format!("{file}: {why}"));
        }
        // The script's own calls only: nearly every script includes helpers that could trade, and
        // those are refused while it runs without the trade right.
        if let Some(flag) = report.flags.iter().find(|f| f.kind.is_trade() || f.kind == RiskKind::RawPacket) {
            return Some(format!("{file}: {}", flag.reason));
        }
        match (self.options)(&path, &approval.key) {
            Ok(form) if form.preconfigure && !form.saved && !form.options.is_empty() => {
                Some(format!("set the options of {file} first"))
            }
            Ok(_) => None,
            Err(why) => Some(why),
        }
    }
}

/// What we know about one story slot beyond its quests.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct StoryNote {
    pub name: String,
    /// The wiki page the name and the notes come from.
    pub page: String,
    /// The day the page was read, `YYYYMMDD`.
    pub checked: String,
    /// The event the story is tied to, when it is seasonal.
    pub season: String,
    /// The months (1 to 12) it is open in; empty when not known.
    pub months: Vec<u32>,
    /// Why it cannot be done at all, when it is closed or rare.
    pub closed: String,
}

#[derive(Debug, Default, serde::Deserialize)]
struct NotesFile {
    slots: BTreeMap<i32, StoryNote>,
}

static NOTES: LazyLock<BTreeMap<i32, StoryNote>> = LazyLock::new(|| {
    serde_json::from_str::<NotesFile>(include_str!("../../data/aio/stories.json"))
        .map(|f| f.slots)
        .unwrap_or_default()
});

pub fn note(slot: i32) -> Option<&'static StoryNote> {
    NOTES.get(&slot)
}

/// The story's name; with none, its first and last quest.
pub fn name_of(slot: i32, note: Option<&StoryNote>, facts: &dyn Facts) -> String {
    if let Some(n) = note.filter(|n| !n.name.is_empty()) {
        return n.name.clone();
    }
    let named = |id: &i32| facts.quest(*id).map_or_else(|| format!("quest {id}"), |q| q.name.clone());
    match facts.stories().get(&slot).map(Vec::as_slice) {
        Some([only]) => named(only),
        Some([first, .., last]) => format!("{} to {}", named(first), named(last)),
        _ => "a story with no known quest".to_string(),
    }
}

/// Why a story is under "Skipped for now" today, or `None`. What is not known skips nothing.
pub fn skipped_for_now(note: Option<&StoryNote>, month: u32) -> Option<String> {
    let note = note?;
    if !note.closed.is_empty() {
        return Some(note.closed.clone());
    }
    (!note.months.is_empty() && !note.months.contains(&month))
        .then(|| format!("{} is out of season", if note.season.is_empty() { "it" } else { &note.season }))
}

/// Watches a story's step after turn-ins.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    step: i32,
    /// The first turn-in since the step last rose.
    waiting: Option<Duration>,
}

impl Progress {
    pub fn new(step: i32) -> Self {
        Self { step, waiting: None }
    }

    pub fn turned_in(&mut self, now: Duration) {
        self.waiting.get_or_insert(now);
    }

    /// Takes the step the game shows now; true when the story counts as stuck.
    pub fn stuck(&mut self, step: i32, now: Duration) -> bool {
        if step > self.step {
            self.step = step;
            self.waiting = None;
        }
        self.waiting.is_some_and(|since| now.saturating_sub(since) >= STUCK_AFTER)
    }
}

#[cfg(test)]
#[path = "stories_tests.rs"]
mod tests;
