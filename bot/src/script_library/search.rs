//! Searching the library, ranked, with the reason each result matched.
//!
//! [`SearchIndex::build`] reads the loaded library and the loaded item index once (at load, never
//! per search) into lowercase keys; [`SearchIndex::search`] only reads those keys. Nothing here
//! touches the disk.
//!
//! Ranking, best first:
//! 1. [`MatchRank`]: an item name or a title equal to the search, then one starting with it, then
//!    one containing it (or all its words), then anything else (description, maps, monsters,
//!    source, author, path, tags).
//! 2. Within a rank: titles that name the search, then descriptions that do, then scripts that
//!    make the item their farm goal, then scripts that get it (hunt, kill, drop, buy, quest
//!    reward, merge), then scripts that name it in their own file rather than through a helper,
//!    then the scripts that name fewer items (a focused farm before a do-everything script), then
//!    by title.
//!
//! The keys carry each entry's id. Keys from another load (entries added, removed or reordered
//! since) never describe the wrong entry: an entry whose key does not carry its id is matched on
//! its title, path and tags alone.

use super::item_index::{ItemFact, ItemIndex};
use super::{Filter, IndexEntry, Library, ScriptFormat};
use std::collections::BTreeSet;

/// How closely a result matched, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MatchRank {
    Exact,
    Prefix,
    Contains,
    Other,
}

/// One search result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// Index into `Library::entries`.
    pub index: usize,
    pub rank: MatchRank,
    /// Why it matched, in plain words ("Item: Void Aura (farm goal, quest reward) through
    /// AuraKit.Collect"). Empty when there is no search text.
    pub reason: String,
    /// The entry's item facts are from an older copy of its file (see
    /// [`super::item_index::EntryFacts::stale`]); the reason says so when it used them.
    pub stale: bool,
}

#[derive(Debug)]
struct ItemKey {
    key: String,
    name: String,
    via: String,
    helper: Option<String>,
    goal: bool,
    gets: bool,
}

impl ItemKey {
    fn of(fact: &ItemFact) -> Self {
        Self {
            key: norm(&fact.name),
            name: fact.name.clone(),
            via: fact.via_text(),
            helper: fact.helper.clone(),
            goal: fact.is_goal(),
            gets: fact.gets(),
        }
    }
}

#[derive(Debug, Default)]
struct Keys {
    /// The entry these keys were built for.
    id: String,
    /// The item facts are from an older copy of the file.
    stale: bool,
    title: String,
    description: String,
    items: Vec<ItemKey>,
    maps: Vec<String>,
    monsters: Vec<String>,
}

/// Lowercase search keys for every library entry, in library order.
#[derive(Debug, Default)]
pub struct SearchIndex {
    keys: Vec<Keys>,
    /// Entries that have item facts.
    with_items: usize,
}

/// Lowercase, words separated by one space.
fn norm(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The importer writes "null" for a missing title or description.
fn text_or_empty(s: &str) -> String {
    let n = norm(s);
    if n == "null" { String::new() } else { n }
}

fn level(field: &str, q: &str, terms: &[&str]) -> Option<MatchRank> {
    if field.is_empty() {
        None
    } else if field == q {
        Some(MatchRank::Exact)
    } else if field.starts_with(q) {
        Some(MatchRank::Prefix)
    } else if field.contains(q) || (terms.len() > 1 && terms.iter().all(|t| field.contains(t))) {
        Some(MatchRank::Contains)
    } else {
        None
    }
}

/// Sort key within a rank; smaller is better (see the module notes).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Strength {
    title_misses: bool,
    description_misses: bool,
    not_goal: bool,
    not_gets: bool,
    through_helper: bool,
    items_named: usize,
}

impl SearchIndex {
    /// Builds the keys once. `items` is the loaded item index, if any.
    pub fn build(lib: &Library, items: Option<&ItemIndex>) -> Self {
        let mut with_items = 0;
        let keys = lib
            .entries
            .iter()
            .map(|e| {
                let mut k = Keys {
                    id: e.entry.id.clone(),
                    title: text_or_empty(&e.entry.title),
                    description: text_or_empty(&e.entry.description),
                    ..Keys::default()
                };
                if let Some(found) = items.and_then(|i| i.facts_for(&e.entry)) {
                    let facts = found.facts;
                    k.stale = found.stale;
                    with_items += usize::from(!facts.items.is_empty());
                    k.items = facts.items.iter().map(ItemKey::of).collect();
                    k.maps = facts.maps.iter().map(|m| norm(m)).collect();
                    k.monsters = facts.monsters.iter().map(|m| norm(m)).collect();
                }
                k
            })
            .collect();
        Self { keys, with_items }
    }

    /// Searches entry `index` by the title the list shows.
    pub(super) fn set_title(&mut self, index: usize, title: &str) {
        if let Some(k) = self.keys.get_mut(index) {
            k.title = text_or_empty(title);
        }
    }

    /// Library entries the item index has facts for.
    pub fn entries_with_items(&self) -> usize {
        self.with_items
    }

    /// The entries that pass `filter`, best match first, each with why it matched. With no
    /// search text it is [`Library::filter_indices`] in library order.
    pub fn search(&self, lib: &Library, filter: &Filter, favorites: &BTreeSet<String>) -> Vec<Hit> {
        let q = norm(&filter.query);
        let passes = |e: &super::LibraryEntry| {
            filter.category.is_none_or(|c| e.category == c)
                && filter.format.is_none_or(|f| e.entry.format == f)
                && (!filter.favorites_only || favorites.contains(&e.entry.id))
        };
        if q.is_empty() {
            return lib
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| passes(e))
                .map(|(index, _)| Hit { index, rank: MatchRank::Other, reason: String::new(), stale: false })
                .collect();
        }
        let terms: Vec<&str> = q.split(' ').collect();
        let owned_terms: Vec<String> = terms.iter().map(|t| (*t).to_string()).collect();
        let mut scored: Vec<(MatchRank, Strength, String, usize, String, bool)> = Vec::new();
        for (index, e) in lib.entries.iter().enumerate() {
            if !passes(e) {
                continue;
            }
            let Some(k) = self.keys.get(index).filter(|k| k.id == e.entry.id) else {
                // Keys from another load: search the haystack only.
                if e.matches_query(&owned_terms) {
                    scored.push((MatchRank::Other, Strength::weakest(), e.entry.title.to_lowercase(), index, "Title, path or tags".into(), false));
                }
                continue;
            };
            if let Some((rank, strength, mut reason, from_facts)) = Self::score(k, e, &q, &terms, &owned_terms) {
                let stale = k.stale && from_facts;
                if stale {
                    reason.push_str("; the script changed since the item index was built");
                }
                scored.push((rank, strength, k.title.clone(), index, reason, stale));
            }
        }
        scored.sort_by(|a, b| (a.0, a.1, &a.2, a.3).cmp(&(b.0, b.1, &b.2, b.3)));
        scored
            .into_iter()
            .map(|(rank, _, _, index, reason, stale)| Hit { index, rank, reason, stale })
            .collect()
    }

    fn score(
        k: &Keys,
        e: &super::LibraryEntry,
        q: &str,
        terms: &[&str],
        owned_terms: &[String],
    ) -> Option<(MatchRank, Strength, String, bool)> {
        let title_level = level(&k.title, q, terms);
        // The best item: by rank, then goal, then gets, then named in the script's own file.
        let best_item = k
            .items
            .iter()
            .filter_map(|i| level(&i.key, q, terms).map(|r| (r, !i.goal, !i.gets, i.helper.is_some(), i)))
            .min_by(|a, b| (a.0, a.1, a.2, a.3, &a.4.key).cmp(&(b.0, b.1, b.2, b.3, &b.4.key)));
        let title_names = k.title.contains(q);
        let description_names = k.description.contains(q);
        let items_named = k.items.len();

        let item_rank = best_item.as_ref().map(|b| b.0);
        let rank = match (title_level, item_rank) {
            (Some(t), Some(i)) => t.min(i),
            (Some(t), None) => t,
            (None, Some(i)) => i,
            (None, None) => MatchRank::Other,
        };
        if let Some((_, not_goal, not_gets, helper, item)) = best_item.filter(|b| b.0 == rank) {
            let mut reason = format!("Item: {}", item.name);
            if !item.via.is_empty() {
                reason.push_str(&format!(" ({})", item.via));
            }
            if let Some(h) = &item.helper {
                reason.push_str(&format!(" through {h}"));
            }
            if title_level.is_some() {
                reason.push_str("; title");
            }
            let strength = Strength {
                title_misses: !title_names,
                description_misses: !description_names,
                not_goal,
                not_gets,
                through_helper: helper,
                items_named,
            };
            Some((rank, strength, reason, true))
        } else if title_level.is_some() {
            let strength = Strength {
                title_misses: !title_names,
                description_misses: !description_names,
                not_goal: true,
                not_gets: true,
                through_helper: false,
                items_named,
            };
            Some((rank, strength, "Title".into(), false))
        } else {
            let (reason, from_facts) = Self::other_reason(k, e, q, terms, owned_terms)?;
            Some((rank, Strength::weakest(), reason, from_facts))
        }
    }

    /// Description, map, monster, or the title, source, author, path and tags together.
    /// The reason, and whether it came from the item facts.
    fn other_reason(k: &Keys, e: &super::LibraryEntry, q: &str, terms: &[&str], owned_terms: &[String]) -> Option<(String, bool)> {
        if level(&k.description, q, terms).is_some() {
            return Some(("Description".into(), false));
        }
        if let Some(m) = k.maps.iter().find(|m| m.as_str() == q || terms.contains(&m.as_str())) {
            return Some((format!("Map: {m}"), true));
        }
        if let Some(m) = k.monsters.iter().find(|m| level(m, q, terms).is_some()) {
            return Some((format!("Monster: {m}"), true));
        }
        e.matches_query(owned_terms).then(|| ("Title, path or tags".to_string(), false))
    }
}

impl Strength {
    fn weakest() -> Self {
        Self {
            title_misses: true,
            description_misses: true,
            not_goal: true,
            not_gets: true,
            through_helper: true,
            items_named: usize::MAX,
        }
    }
}

/// How a result row looks: whether it can be run here, or is shown for reference only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultLook {
    /// Runs or loads in this app: full colour, no badge.
    Runnable,
    /// A C# script while C# scripts can't run here: dimmed, with a badge.
    ReferenceOnly,
}

impl ResultLook {
    /// `cs_runner_available` is `skua::skua_runner_available()`; it is passed in so this stays a
    /// pure decision the Scripts window applies to each row. (The index's `runnable` field says
    /// whether BeastQuest itself runs the format, so it is false for every C# entry and is not
    /// read here.)
    pub fn of(entry: &IndexEntry, cs_runner_available: bool) -> Self {
        match entry.format {
            ScriptFormat::Gbot | ScriptFormat::Chain | ScriptFormat::Lua => Self::Runnable,
            ScriptFormat::SkuaCs if cs_runner_available => Self::Runnable,
            ScriptFormat::SkuaCs => Self::ReferenceOnly,
        }
    }

    /// Short badge text drawn on the row, if any.
    pub fn badge(self) -> Option<&'static str> {
        match self {
            Self::Runnable => None,
            Self::ReferenceOnly => Some("Reference only"),
        }
    }

    /// Whether the row's title is drawn in the muted colour.
    pub fn dimmed(self) -> bool {
        self != Self::Runnable
    }

    /// Hover text for the badge.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Runnable => "",
            Self::ReferenceOnly => "C# scripts can't run here yet. Read it to see how it farms, or use a .gbot bot.",
        }
    }
}

#[cfg(test)]
mod tests;
