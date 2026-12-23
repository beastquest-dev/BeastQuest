//! Read-only catalog for the Scripts and Bot views. A goal, source or location is a
//! projection of a library index, never a copy with its own approvals or progress.
use super::item_index::lexical::{clean_map, routes::Stop};
use super::{IndexEntry, Library, LibraryEntry, ScriptFormat, state::ScriptsState};
use std::collections::{BTreeSet, HashMap, HashSet};

pub mod checks;
mod metadata;
mod plain;
mod standing;
mod tags;
#[cfg(test)]
mod tests;
mod travel;
pub use metadata::{Goal, Story};
pub use standing::{Rating, Standing, Standings, ago, entry_of_run, load_ratings, ratings_path};
pub use tags::ItemKind;

#[derive(Default, Debug)]
pub struct Guide {
    /// The name shown in lists: the author's, else the file name split into words.
    pub title: String,
    /// One line on what the script does, from its description or its own steps.
    pub what: String,
    pub author: Option<String>,
    pub collections: Vec<String>,
    /// Everything this entry is for. Never empty once the catalog is built.
    pub goals: Vec<Goal>,
    /// Which part of "Merge & items" it belongs to, when it has that goal.
    pub item: Option<ItemKind>,
    pub story: Option<Story>,
    pub description: String,
    pub requires: Vec<String>,
    pub rewards: Vec<String>,
    pub quests: BTreeSet<i64>,
    pub maps: Vec<String>,
    /// Literal travel in the first reachable method(s) with route information. Later
    /// calls can be prerequisite chapters, so they don't outrank the chapter itself.
    pub destinations: BTreeSet<String>,
    /// Shared code that does nothing when run alone.
    pub helper: bool,
    /// Kept for people who write scripts: `Templates/` and `Tools/ForDevelopers/`.
    pub developer: bool,
    pub indexed: bool,
    pub needs_runner: bool,
    /// A read-only hint for ranking. Only the existing runner can grant execution.
    pub warning: Option<&'static str>,
    key: String,
    stops: HashSet<Stop>,
}

/// The file name of an entry, without its folder.
pub fn file_name(e: &IndexEntry) -> &str {
    plain::file_name(e)
}

impl Guide {
    /// Left out of every list. Display only: the file stays on disk, includable and hashed.
    pub fn hidden(&self) -> bool {
        self.helper || self.developer
    }

    pub fn recommendable(&self) -> bool {
        self.indexed && !self.hidden() && !self.needs_runner && self.warning.is_none()
    }

    pub fn source(&self) -> &str {
        self.collections
            .first()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("Local")
    }

    pub fn preferred(&self, state: &ScriptsState) -> bool {
        self.author
            .as_ref()
            .is_some_and(|s| state.preferred_creators.contains(s))
            || self
                .collections
                .iter()
                .any(|s| state.preferred_sources.contains(s))
    }

    fn fit(&self, here: &Here) -> Option<Fit> {
        if !self.recommendable()
            || here.map.is_empty()
            || self.maps.binary_search(&here.map).is_err()
        {
            return None;
        }
        if !self.destinations.is_empty() && !self.destinations.contains(&here.map) {
            return Some(if self.story.is_some() {
                Fit::Visits
            } else {
                Fit::Indirect
            });
        }
        let mut room = false;
        let mut target = None;
        for stop in self.stops.iter().filter(|s| s.map == here.map) {
            if !stop.cell.is_empty() && here.cell.eq_ignore_ascii_case(&stop.cell) {
                room = true;
            }
            if !stop.monster.is_empty()
                && here
                    .monsters
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(&stop.monster))
                && target.is_none_or(|prior: &String| &stop.monster < prior)
            {
                target = Some(&stop.monster);
            }
        }
        if let Some(monster) = target {
            return Some(Fit::Monster(monster.clone()));
        }
        if room {
            return Some(Fit::Room);
        }
        if self.story.is_some()
            && self.maps.len() > 1
            && (self.story == Some(Story::Saga)
                || self.destinations.is_empty()
                || self.destinations.len() > 3)
        {
            Some(Fit::Visits)
        } else {
            Some(Fit::Map)
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Here {
    pub map: String,
    pub cell: String,
    pub pad: String,
    pub monsters: Vec<String>,
}

impl Here {
    pub fn new(map: &str, cell: &str, pad: &str, mut monsters: Vec<String>) -> Option<Self> {
        let map = clean_map(map)?;
        monsters.sort_unstable();
        monsters.dedup();
        Some(Self {
            map,
            cell: cell.to_owned(),
            pad: pad.to_owned(),
            monsters,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fit {
    Monster(String),
    Room,
    Map,
    Visits,
    Indirect,
}

impl Fit {
    fn rank(&self) -> u8 {
        match self {
            Self::Monster(_) => 0,
            Self::Room => 1,
            Self::Map => 2,
            Self::Visits => 3,
            Self::Indirect => 4,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Monster(name) => name.as_str(),
            Self::Room => "This room",
            Self::Map => "This map",
            Self::Visits => "Story visits here",
            Self::Indirect => "May visit here",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Browse {
    pub goal: Goal,
    /// A second goal shown with the first, for a tile that covers both.
    pub also: Option<Goal>,
    pub story: Option<Story>,
    pub item: Option<ItemKind>,
    pub source: Option<String>,
    pub creator: Option<String>,
}

impl Browse {
    pub fn matches(&self, g: &Guide) -> bool {
        !g.hidden()
            && (self.goal == Goal::All
                || g.goals.contains(&self.goal)
                || self.also.is_some_and(|goal| g.goals.contains(&goal)))
            && (self.goal != Goal::Storylines || self.story.is_none() || g.story == self.story)
            && (self.goal != Goal::Items || self.item.is_none() || g.item == self.item)
            && self
                .source
                .as_ref()
                .is_none_or(|s| g.collections.contains(s))
            && self
                .creator
                .as_ref()
                .is_none_or(|a| g.author.as_ref() == Some(a))
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Group {
    /// Best matching version first. Entries point into the original library.
    pub versions: Vec<usize>,
}

#[derive(Default, Debug)]
pub struct Catalog {
    pub guides: Vec<Guide>,
    pub sources: BTreeSet<String>,
    pub creators: BTreeSet<String>,
}

impl Catalog {
    /// The desktop can acquire or lose its private helper while the library is open.
    /// Missing support affects which file we suggest, never what is browsable.
    pub fn set_skua_available(&mut self, lib: &Library, available: bool) {
        for (guide, entry) in self.guides.iter_mut().zip(&lib.entries) {
            guide.needs_runner = !available && entry.entry.format == ScriptFormat::SkuaCs;
        }
    }

    /// Add the plain titles and the verified map and encounter terms to the existing search. This changes
    /// only in-memory search text for this load, never the imported metadata.
    pub fn attach(lib: &mut Library) -> Self {
        let catalog = Self::build(lib);
        for (index, (entry, guide)) in lib.entries.iter_mut().zip(&catalog.guides).enumerate() {
            lib.search.set_title(index, &guide.title);
            entry.haystack.push('\n');
            entry.haystack.push_str(&guide.title.to_lowercase());
            for map in &guide.maps {
                entry.haystack.push('\n');
                entry.haystack.push_str(map);
            }
            for monster in guide
                .stops
                .iter()
                .map(|stop| &stop.monster)
                .filter(|name| !name.is_empty())
                .collect::<BTreeSet<_>>()
            {
                entry.haystack.push('\n');
                entry.haystack.push_str(&monster.to_lowercase());
            }
        }
        catalog
    }

    pub fn build(lib: &Library) -> Self {
        let mut guides: Vec<_> = lib.entries.iter().map(Guide::new).collect();
        travel::index(lib, &mut guides);
        if let Some(issues) = checks::CompileIssues::local() {
            issues.annotate(lib, &mut guides);
        }
        tags::index(lib, &mut guides);
        for (guide, entry) in guides.iter_mut().zip(&lib.entries) {
            guide.what = plain::what(guide, &entry.entry);
        }
        let sources = guides
            .iter()
            .flat_map(|g| g.collections.iter().filter(|s| !s.is_empty()).cloned())
            .collect();
        let creators = guides.iter().filter_map(|g| g.author.clone()).collect();
        Self {
            guides,
            sources,
            creators,
        }
    }

    fn preference(&self, idx: usize, lib: &Library, state: &ScriptsState) -> (bool, bool, bool) {
        let guide = &self.guides[idx];
        (
            !guide.recommendable(),
            !guide.preferred(state),
            lib.entries[idx].entry.format != ScriptFormat::SkuaCs,
        )
    }

    /// Retain the search engine's ordering between different goals. Within a goal rank
    /// preferred editions, then Skua. Never collapse scripts lost to a filter back into it.
    pub fn groups(
        &self,
        lib: &Library,
        matched: &[usize],
        filter: &Browse,
        state: &ScriptsState,
    ) -> Vec<Group> {
        let mut keys = HashMap::new();
        let mut groups: Vec<Group> = Vec::new();
        for &idx in matched {
            let Some(g) = self.guides.get(idx) else {
                continue;
            };
            if !filter.matches(g) {
                continue;
            }
            let slot = *keys.entry(g.key.as_str()).or_insert_with(|| {
                groups.push(Group::default());
                groups.len() - 1
            });
            groups[slot].versions.push(idx);
        }
        for group in &mut groups {
            group
                .versions
                .sort_by_key(|i| self.preference(*i, lib, state));
        }
        groups
    }

    /// Separate shelf so a room change never reorders the list or replaces its selection.
    pub fn nearby(
        &self,
        lib: &Library,
        groups: &[Group],
        here: &Here,
        state: &ScriptsState,
    ) -> Vec<(usize, Fit)> {
        let rank = |(idx, fit): &(usize, Fit)| {
            (
                fit.rank(),
                self.preference(*idx, lib, state),
                self.guides[*idx].maps.len(),
            )
        };
        let mut picks: Vec<_> = groups
            .iter()
            .filter_map(|group| {
                group
                    .versions
                    .iter()
                    .filter_map(|&idx| self.guides[idx].fit(here).map(|fit| (idx, fit)))
                    .min_by_key(rank)
            })
            .collect();
        picks.sort_by_key(rank);
        picks
    }
}
