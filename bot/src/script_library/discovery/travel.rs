//! Build the route index once on the library loader. Never run community code to index it.
use super::super::{
    chain::{MAX_CHAIN_BYTES, QuestChain},
    files::{read_limited, real_path_inside},
    item_index::{
        lexical::{self, routes},
        plain_name,
    },
    sha256_hex,
};
use super::*;
use crate::gbot::{BotCommand, BotConfig};

// Each stop has three bounded names. Its map and monster can also appear once
// in the guide's map list and search text. Charge each guide for its own copies.
const MAX_GUIDE_FACTS: usize = 8192;
const MAX_CATALOG_FACTS: usize = 262_144;

struct RouteBudget {
    remaining: usize,
}

impl RouteBudget {
    fn full(&self, guide: &Guide) -> bool {
        self.remaining == 0
            || guide.stops.len() + guide.destinations.len() + guide.quests.len() >= MAX_GUIDE_FACTS
    }

    fn stop(&mut self, guide: &mut Guide, stop: Stop) {
        if !self.full(guide) && guide.stops.insert(stop) {
            self.remaining -= 1;
        }
    }

    fn quest(&mut self, guide: &mut Guide, id: i64) {
        if !self.full(guide) && guide.quests.insert(id) {
            self.remaining -= 1;
        }
    }

    fn collect_body(&mut self, guide: &mut Guide, body: &routes::Body, direct: bool) {
        for stop in &body.stops {
            if self.full(guide) {
                return;
            }
            if !guide.stops.contains(stop) {
                self.stop(guide, stop.clone());
            }
            if direct && !self.full(guide) && !guide.destinations.contains(&stop.map) {
                guide.destinations.insert(stop.map.clone());
                self.remaining -= 1;
            }
        }
        if direct {
            for &id in &body.quests {
                if self.full(guide) {
                    return;
                }
                self.quest(guide, id);
            }
        }
    }
}

fn verified_text(lib: &Library, e: &IndexEntry) -> Option<String> {
    if e.format == ScriptFormat::Lua {
        return None;
    }
    let root = if e.id.starts_with("bundled:") {
        lib.bundled_root.as_ref()?
    } else {
        &lib.root
    };
    let path = lib.file_path(e);
    // Reject links in any component. Includes below resolve only to these verified, indexed
    // entries, never to arbitrary filenames in a third-party directive.
    let mut prefix = root.clone();
    for part in path.strip_prefix(root).ok()?.components() {
        prefix.push(part);
        if prefix.symlink_metadata().ok()?.is_symlink() {
            return None;
        }
    }
    const LIMIT: u64 = 2 * 1024 * 1024;
    real_path_inside(root, &path)?;
    let limit = if e.format == ScriptFormat::Chain {
        LIMIT.min(MAX_CHAIN_BYTES as u64)
    } else {
        LIMIT
    };
    let bytes = read_limited(&path, limit).ok()?;
    if !sha256_hex(&bytes).eq_ignore_ascii_case(&e.sha256) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

impl Guide {
    /// A route can end with a join to a lobby. Use an author's /map objective
    /// only to split *existing* stops, never to invent a visit or discard a
    /// room or encounter on another objective map.
    fn prioritize_destinations(&mut self, budget: &mut RouteBudget) {
        if self.maps.len() < 2 || self.destinations.len() == 1 {
            return;
        }
        let is_direct = |name: &str| {
            if self.destinations.is_empty() {
                self.maps
                    .binary_search_by(|map| map.as_str().cmp(name))
                    .is_ok()
            } else {
                self.destinations.contains(name)
            }
        };
        let mut main: BTreeSet<_> = self
            .description
            .split(['.', '!', '?', '\n'])
            .filter(|sentence| {
                !sentence.split_whitespace().any(|w| {
                    matches!(
                        w.trim_matches([',', ':']).to_ascii_lowercase().as_str(),
                        "first"
                            | "before"
                            | "requires"
                            | "need"
                            | "must"
                            | "prerequisite"
                            | "return"
                            | "returns"
                            | "afterwards"
                    )
                })
            })
            .flat_map(str::split_whitespace)
            .filter_map(|word| {
                word.trim_matches(['(', ')', ',', ':', ';'])
                    .strip_prefix('/')
            })
            .filter_map(clean_map)
            .filter(|map| is_direct(map))
            .collect();
        if main.is_empty() {
            return;
        }
        for stop in &self.stops {
            if is_direct(&stop.map) && (!stop.monster.is_empty() || !stop.cell.is_empty()) {
                main.insert(stop.map.clone());
            }
        }
        let extra = main.len().saturating_sub(self.destinations.len());
        if extra <= budget.remaining
            && self.stops.len() + self.quests.len() + main.len() <= MAX_GUIDE_FACTS
        {
            budget.remaining -= extra;
            self.destinations = main;
        }
    }

    fn collect_gbot(&mut self, config: &BotConfig, budget: &mut RouteBudget) {
        use BotCommand::{
            AcceptQuest, Attack, CompleteQuest, GetDrop, Join, JoinRoom, Kill, KillFor, MoveToCell,
            QuestHunt, ShortHunt, Yulgar,
        };
        let mut location: Option<Stop> = None;
        for cmd in &config.commands {
            if budget.full(self) {
                break;
            }
            let mut monster = "";
            let mut travel = true;
            match cmd {
                Join {
                    map: m, cell: c, ..
                }
                | JoinRoom {
                    map: m, cell: c, ..
                } => {
                    location = Stop::new(m, c, "");
                }
                Yulgar => {
                    location = Stop::new("yulgar", "", "");
                }
                MoveToCell { cell, .. } => {
                    location = location.as_ref().and_then(|s| Stop::new(&s.map, cell, ""));
                }
                Kill {
                    monster: target,
                    hunt,
                }
                | KillFor {
                    monster: target,
                    hunt,
                    ..
                } => {
                    monster = target;
                    if *hunt && let Some(place) = &mut location {
                        place.cell.clear();
                    }
                }
                Attack { monster: target } => monster = target,
                ShortHunt {
                    map: m,
                    cell: c,
                    monster: target,
                    ..
                }
                | QuestHunt {
                    map: m,
                    cell: c,
                    monster: target,
                    ..
                } => {
                    location = Stop::new(m, c, "");
                    monster = target;
                }
                _ => travel = false,
            }
            match cmd {
                KillFor {
                    item_name,
                    is_temp: false,
                    ..
                }
                | ShortHunt {
                    item_name,
                    is_temp: false,
                    ..
                }
                | GetDrop { item_name } => self.add_reward(item_name),
                CompleteQuest {
                    quest_id, item_id, ..
                } if *quest_id > 0 && *item_id > 0 => {
                    budget.quest(self, i64::from(*quest_id));
                    self.add_reward(&format!("Reward item #{item_id}"));
                }
                AcceptQuest { quest_id }
                | CompleteQuest { quest_id, .. }
                | QuestHunt { quest_id, .. }
                    if *quest_id > 0 =>
                {
                    budget.quest(self, i64::from(*quest_id));
                }
                _ => {}
            }
            if travel && let Some(place) = &location {
                if monster.is_empty() {
                    budget.stop(self, place.clone());
                } else if let Some(stop) = Stop::new(&place.map, &place.cell, monster) {
                    budget.stop(self, stop);
                }
            }
        }
    }

    fn add_reward(&mut self, value: &str) {
        let value = plain_name(value, 90);
        if !value.is_empty()
            && !value.contains(['*', '$', '%', '{', '}'])
            && !self.rewards.contains(&value)
            && self.rewards.len() < 8
        {
            self.rewards.push(value);
        }
    }

    fn collect_chain(&mut self, chain: &QuestChain, budget: &mut RouteBudget) {
        for step in chain
            .steps
            .iter()
            .chain(chain.farm.iter().flat_map(|f| &f.steps))
        {
            if step.reward > 0 {
                self.add_reward(&format!("Reward item #{}", step.reward));
            }
        }
        for step in chain
            .steps
            .iter()
            .chain(chain.farm.iter().flat_map(|f| &f.steps))
        {
            if step.quest > 0 {
                budget.quest(self, step.quest.into());
            }
            if let Some(stop) = Stop::new(&step.map, &step.cell, "") {
                budget.stop(self, stop);
            }
            for target in &step.monsters {
                if budget.full(self) {
                    break;
                }
                if let Some(stop) = Stop::new(&step.map, &step.cell, target) {
                    budget.stop(self, stop);
                }
            }
            if !step.temp {
                self.add_reward(&step.item);
            }
        }
    }
}

#[derive(Default)]
struct Source {
    paths: HashMap<String, usize>,
    files: HashMap<usize, routes::File>,
}

impl Source {
    fn include(&self, dir: &str, path: &str) -> Option<usize> {
        let path = path.replace('\\', "/");
        let path = path
            .strip_prefix("Scripts/")
            .unwrap_or(&path)
            .to_lowercase();
        self.paths
            .get(&path)
            .or_else(|| self.paths.get(&format!("{dir}/{path}")))
            .copied()
    }

    fn follow(&self, lib: &Library, root: usize, guide: &mut Guide, budget: &mut RouteBudget) {
        let mut to_visit = vec![root];
        let mut visited = HashSet::new();
        let mut methods: HashMap<(&str, &str), Option<&routes::Body>> = HashMap::new();
        let mut queue = std::collections::VecDeque::new();
        // Only reachable include directives in this same collection grant visibility.
        while let Some(idx) = to_visit.pop() {
            if visited.len() >= 400 {
                return;
            }
            if !visited.insert(idx) {
                continue;
            }
            let Some(file) = self.files.get(&idx) else {
                continue;
            };
            let path = &lib.entries[idx].entry.original_path;
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d).to_lowercase();
            to_visit.extend(file.includes.iter().filter_map(|p| self.include(&dir, p)));
            for m in &file.methods {
                if idx == root && m.name == "ScriptMain" {
                    queue.push_back((m, 0));
                }
                if m.class == "CoreBots" || m.class == "CoreStory" {
                    continue;
                }
                methods
                    .entry((&m.class, &m.name))
                    .and_modify(|other| *other = None)
                    .or_insert(Some(m));
            }
        }
        let mut called = HashSet::new();
        let mut first_depth = None;
        while let Some((body, depth)) = queue.pop_front() {
            if called.len() >= 512 || budget.full(guide) {
                break;
            }
            if !called.insert((&body.class, &body.name)) {
                continue;
            }
            if !body.stops.is_empty() {
                budget.collect_body(guide, body, *first_depth.get_or_insert(depth) == depth);
            }
            for (class, name) in &body.calls {
                if let Some(Some(next)) = methods.get(&(class.as_str(), name.as_str())) {
                    queue.push_back((*next, depth + 1));
                }
            }
        }
    }
}

pub(super) fn index(lib: &Library, guides: &mut [Guide]) {
    let mut budget = RouteBudget {
        remaining: MAX_CATALOG_FACTS,
    };
    let mut sources: HashMap<&str, Source> = HashMap::new();
    for (idx, row) in lib.entries.iter().enumerate() {
        let e = &row.entry;
        let g = &mut guides[idx];
        let Some(text) = verified_text(lib, e) else {
            continue;
        };
        let raw = text.trim_start_matches('\u{feff}');
        match e.format {
            ScriptFormat::SkuaCs => {
                let file = routes::parse(raw);
                // By content, never by name: shared code has no starting point, or one that
                // does nothing. It stays on disk and stays includable. One too large to read is
                // shown with a warning, since nothing says it is shared code.
                g.helper = !lexical::is_runnable(raw)
                    || file.as_ref().is_some_and(|file| {
                        !file.methods.iter().any(|m| m.name == "ScriptMain" && !m.idle)
                    });
                if e.original_path
                    .split('/')
                    .any(|part| part.eq_ignore_ascii_case("Templates"))
                {
                    g.warning = Some("This is a template. It may need editing before it can run.");
                } else if e
                    .original_path
                    .split('/')
                    .any(|part| part.eq_ignore_ascii_case("DeveloperTools"))
                {
                    g.warning =
                        Some("Developer variant. Review how it differs before choosing it.");
                } else if raw.contains("InputDialogViewModel") {
                    g.warning = Some(
                        "This script references a desktop dialog unavailable in the Mac helper.",
                    );
                }
                if file.is_none() {
                    g.warning = Some(
                        "This script is too large for BeastQuest to read, so what it does is not known.",
                    );
                }
                let source = sources.entry(&e.source_repo).or_default();
                source.paths.insert(e.original_path.to_lowercase(), idx);
                source.files.insert(idx, file.unwrap_or_default());
                if g.helper {
                    continue;
                }
                if let Some(row) = lib.facts(idx).filter(|row| !row.stale) {
                    let facts = row.facts;
                    for &id in facts.quests.iter().filter(|id| **id > 0) {
                        if budget.full(g) {
                            break;
                        }
                        budget.quest(g, id);
                    }
                    for item in facts
                        .items
                        .iter()
                        .filter(|f| f.is_goal())
                        .chain(facts.items.iter().filter(|f| f.gets() && f.direct()))
                    {
                        g.add_reward(&item.name);
                    }
                    for map in &facts.maps {
                        if budget.full(g) {
                            break;
                        }
                        if let Some(stop) = Stop::new(map, "", "") {
                            budget.stop(g, stop);
                        }
                    }
                }
            }
            ScriptFormat::Gbot => {
                let Ok(cfg) = BotConfig::from_gbot_json(raw) else {
                    g.warning = Some("This file could not be read as a .gbot script.");
                    continue;
                };
                if super::super::census::unsupported_in(&cfg)
                    .keys()
                    .any(|name| super::super::risk::skipped_on_purpose(name).is_none())
                {
                    g.warning =
                        Some("Some steps are unsupported. Check the step list before running.");
                } else if cfg.commands.is_empty() {
                    g.warning = Some("This file has no commands to run.");
                } else if super::super::risk::analyze_gbot_text(raw)
                    .blocked_reason()
                    .is_some()
                {
                    g.warning = Some("The preview found blocked steps. See the report below.");
                }
                g.collect_gbot(&cfg, &mut budget);
                g.describe(&cfg.description);
            }
            ScriptFormat::Chain => {
                let Ok(chain) = QuestChain::parse(raw) else {
                    g.warning =
                        Some("This quest chain could not be read. Check the preview for details.");
                    continue;
                };
                if chain.compile().is_err() {
                    g.warning = Some(
                        "This quest chain needs edits before it can run. Check the preview for details.",
                    );
                    continue;
                }
                g.collect_chain(&chain, &mut budget);
                g.describe(&chain.description);
            }
            ScriptFormat::Lua => continue,
        }
        g.indexed = true;
    }
    // Library order makes the cutoff stable across loads and across collections.
    for (idx, (row, guide)) in lib.entries.iter().zip(guides.iter_mut()).enumerate() {
        if row.entry.format == ScriptFormat::SkuaCs
            && guide.indexed
            && !budget.full(guide)
            && let Some(source) = sources.get(row.entry.source_repo.as_str())
        {
            source.follow(lib, idx, guide, &mut budget);
        }
    }
    for guide in guides {
        guide.maps = guide
            .stops
            .iter()
            .map(|s| s.map.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        guide.prioritize_destinations(&mut budget);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_routes_pay_once_per_guide_and_stop_at_the_catalog_limit() {
        let stop = Stop::new("farm", "r2", "Bat").unwrap();
        let body = routes::Body {
            stops: vec![stop.clone(), stop],
            quests: BTreeSet::from([3, 7]),
            ..routes::Body::default()
        };
        let mut budget = RouteBudget { remaining: 6 };
        let mut first = Guide::default();
        budget.collect_body(&mut first, &body, true);
        budget.collect_body(&mut first, &body, true);
        assert_eq!(first.quests.len(), 2);
        assert_eq!(budget.remaining, 2);
        let mut next = Guide::default();
        budget.collect_body(&mut next, &body, true);
        assert_eq!(next.stops.len(), 1);
        assert_eq!(next.destinations.len(), 1);
        assert!(next.quests.is_empty());
        assert_eq!(budget.remaining, 0);
    }

    #[test]
    fn one_large_route_leaves_room_for_other_guides() {
        let mut budget = RouteBudget {
            remaining: MAX_CATALOG_FACTS,
        };
        let mut guide = Guide::default();
        let body = routes::Body {
            stops: (0..=MAX_GUIDE_FACTS)
                .map(|i| Stop::new("farm", "", &format!("Bat {i}")).unwrap())
                .collect(),
            ..routes::Body::default()
        };
        budget.collect_body(&mut guide, &body, false);
        assert_eq!(guide.stops.len(), MAX_GUIDE_FACTS);
        assert_eq!(budget.remaining, MAX_CATALOG_FACTS - MAX_GUIDE_FACTS);
    }

    #[test]
    fn only_travel_and_combat_add_stops_after_a_cell_change() {
        let mut guide = Guide::default();
        let mut budget = RouteBudget {
            remaining: MAX_GUIDE_FACTS,
        };
        let cfg = BotConfig {
            commands: vec![
                BotCommand::Join {
                    map: "Farm-1".into(),
                    cell: "R2".into(),
                    pad: "Left".into(),
                },
                BotCommand::Kill {
                    monster: "Bat".into(),
                    hunt: true,
                },
                BotCommand::AcceptQuest { quest_id: 3 },
            ],
            ..BotConfig::default()
        };
        guide.collect_gbot(&cfg, &mut budget);
        assert_eq!(guide.stops.len(), 2);
        assert!(guide.quests.contains(&3));
        let cfg = BotConfig {
            commands: vec![
                BotCommand::Join {
                    map: "farm".into(),
                    cell: "x".repeat(100_000),
                    pad: "Left".into(),
                },
                BotCommand::Attack {
                    monster: "Wolf".into(),
                },
                BotCommand::MoveToCell {
                    cell: "R3".into(),
                    pad: "Left".into(),
                },
                BotCommand::Attack {
                    monster: "Rat".into(),
                },
            ],
            ..BotConfig::default()
        };
        guide.collect_gbot(&cfg, &mut budget);
        assert!(
            guide
                .stops
                .contains(&Stop::new("farm", "", "Wolf").unwrap())
        );
        assert!(
            guide
                .stops
                .contains(&Stop::new("farm", "r3", "Rat").unwrap())
        );
    }
}
