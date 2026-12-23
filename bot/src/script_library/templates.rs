//! Activity templates for the Scripts window. Each asks a few plain questions, fills the rest
//! from the reference data in `~/Documents/BeastQuest/Data/`, and makes a quest chain the owner
//! can review and save under `My scripts`. The merge shop planner only reports.
//!
//! No template ever makes a buy, sell, shop-load or raw-message step: every chain is compiled
//! and checked before it is handed back, and one that holds such a step is refused.

use super::chain::{ChainStep, FarmSection, QuestChain, analyze_chain_text};
use super::data::{ItemCount, RefData, ShopRow};
use super::files::{MAX_SCRIPT_BYTES, read_text_limited, real_path_inside};
use super::risk::RiskKind;
use crate::drop_filter::DropFilter;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TemplateKind {
    QuestChain,
    PickRewards,
    MonsterDrops,
    MergePlanner,
}

impl TemplateKind {
    pub const ALL: [Self; 4] = [
        Self::QuestChain,
        Self::PickRewards,
        Self::MonsterDrops,
        Self::MergePlanner,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::QuestChain => "Quest chain",
            Self::PickRewards => "Pick quest rewards",
            Self::MonsterDrops => "Monster drops",
            Self::MergePlanner => "Merge shop planner",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Self::QuestChain => "Runs quests in order, skipping the ones already done.",
            Self::PickRewards => "Repeats one quest and picks the reward you want each time.",
            Self::MonsterDrops => "Hunts monsters on a map until you have the drops you want.",
            Self::MergePlanner => {
                "Lists what a merge shop needs and where each part drops. Read only; it never buys."
            }
        }
    }
}

/// A chain made by a template, plus the parts the reference data could not fill in.
#[derive(Clone, Debug)]
pub struct TemplateResult {
    pub chain: QuestChain,
    /// Plain-words notes on what to check or fill in by hand.
    pub gaps: Vec<String>,
}

/// Step kinds a template must never produce.
const FORBIDDEN: &[RiskKind] = &[
    RiskKind::ShopLoad,
    RiskKind::Buy,
    RiskKind::Sell,
    RiskKind::BlockedShop,
    RiskKind::RawPacket,
    RiskKind::Bank,
];

/// Compiles and checks a template's chain. Refuses one that fails to compile or would touch a
/// shop or send a raw message.
pub fn check_output(chain: &QuestChain) -> Result<(), String> {
    let report = analyze_chain_text(&chain.to_json());
    if !report.trades.is_empty() {
        return Err("A template may not open shops, buy, sell or move bank items.".into());
    }
    if let Some(e) = report.parse_error {
        return Err(e);
    }
    if let Some(f) = report.flags.iter().find(|f| FORBIDDEN.contains(&f.kind)) {
        return Err(format!(
            "The template made a step it must never make ({}); nothing was saved.",
            f.reason
        ));
    }
    Ok(())
}

fn finish(chain: QuestChain, gaps: Vec<String>) -> Result<TemplateResult, String> {
    check_output(&chain)?;
    Ok(TemplateResult { chain, gaps })
}

fn clean_map(map: &str) -> String {
    map.trim().to_lowercase()
}

/// Lines for one quest: one per required item the data can place, then a turn-in line when
/// something could not be placed.
fn quest_lines(
    data: &RefData,
    quest: i32,
    fallback_map: &str,
    gaps: &mut Vec<String>,
) -> Result<Vec<ChainStep>, String> {
    let fallback = clean_map(fallback_map);
    let Some(q) = data.quest(quest) else {
        if fallback.is_empty() {
            return Err(format!(
                "Quest {quest} is not in the reference data. Give a map to use for it."
            ));
        }
        gaps.push(format!(
            "Quest {quest} is not in the reference data, so its line only accepts and turns it in on {fallback}. Add the hunting lines yourself."
        ));
        return Ok(vec![ChainStep::new(quest, &fallback)]);
    };
    if q.member {
        gaps.push(format!("Quest {} ({}) needs membership.", q.id, q.name));
    }
    let mut lines = Vec::new();
    let mut missing: Vec<&ItemCount> = Vec::new();
    for need in &q.requirements {
        let sources = data.drop_sources(&need.name);
        if sources.is_empty() {
            missing.push(need);
            continue;
        }
        // Prefer the owner's map when the item drops there; otherwise the first map seen.
        let map = sources
            .iter()
            .find(|s| s.map == fallback)
            .map(|s| s.map.clone())
            .unwrap_or_else(|| sources[0].map.clone());
        let mut monsters: Vec<String> = Vec::new();
        for s in sources.iter().filter(|s| s.map == map) {
            if !monsters.contains(&s.monster) {
                monsters.push(s.monster.clone());
            }
        }
        let mut line = ChainStep::new(q.id, &map);
        line.monsters = monsters;
        line.item = need.name.clone();
        line.count = need.count.max(1);
        line.temp = data.item(&need.name).is_some_and(|i| i.temp);
        lines.push(line);
    }
    if lines.is_empty() || !missing.is_empty() {
        let map = lines
            .first()
            .map(|l| l.map.clone())
            .unwrap_or_else(|| fallback.clone());
        if map.is_empty() {
            return Err(format!(
                "The reference data does not say where quest {} ({}) is done. Give a map to use for it.",
                q.id, q.name
            ));
        }
        let mut line = ChainStep::new(q.id, &map);
        if !missing.is_empty() {
            let names: Vec<String> = missing
                .iter()
                .map(|m| format!("{} x{}", m.name, m.count))
                .collect();
            line.note = format!("Not placed by the data: {}", names.join(", "));
            for m in &missing {
                let from: Vec<String> = data
                    .quests_rewarding(&m.name)
                    .iter()
                    .take(3)
                    .map(|r| format!("quest {} ({})", r.id, r.name))
                    .collect();
                if from.is_empty() {
                    gaps.push(format!(
                        "Quest {}: where {} drops is not in the reference data. Add a line for it.",
                        q.id, m.name
                    ));
                } else {
                    gaps.push(format!(
                        "Quest {}: {} is a reward of {}. Put that quest earlier in the chain.",
                        q.id,
                        m.name,
                        from.join(", ")
                    ));
                }
            }
        }
        lines.push(line);
    }
    Ok(lines)
}

/// Answers for the "Quest chain" template.
#[derive(Clone, Debug, Default)]
pub struct QuestChainAnswers {
    pub name: String,
    /// Quest IDs in the order to do them.
    pub quests: Vec<i32>,
    /// Map to use where the data does not place a quest.
    pub fallback_map: String,
    /// After the story, repeat this quest (one of `quests`) this many times; 0 until stopped.
    pub farm: Option<(i32, u32)>,
}

pub fn quest_chain(data: &RefData, a: &QuestChainAnswers) -> Result<TemplateResult, String> {
    if a.quests.is_empty() {
        return Err("Pick at least one quest.".into());
    }
    let mut seen = std::collections::HashSet::new();
    if let Some(dup) = a.quests.iter().find(|q| !seen.insert(**q)) {
        return Err(format!("Quest {dup} is in the list twice."));
    }
    let mut gaps = Vec::new();
    let mut chain = QuestChain::new(if a.name.trim().is_empty() {
        "My quest chain"
    } else {
        a.name.trim()
    });
    for &q in &a.quests {
        chain.steps.extend(quest_lines(data, q, &a.fallback_map, &mut gaps)?);
    }
    if let Some((q, passes)) = a.farm {
        if data.quest(q).is_some_and(|r| r.once) {
            return Err(format!("Quest {q} can be turned in only once, so it cannot be farmed."));
        }
        let mut farm_gaps = Vec::new();
        let steps = quest_lines(data, q, &a.fallback_map, &mut farm_gaps)?;
        chain.farm = Some(FarmSection { steps, passes });
    }
    chain.description = format!(
        "Made with the Quest chain template from {} quest{}.",
        a.quests.len(),
        if a.quests.len() == 1 { "" } else { "s" }
    );
    finish(chain, gaps)
}

/// Answers for the "Pick quest rewards" template.
#[derive(Clone, Debug, Default)]
pub struct RewardAnswers {
    pub name: String,
    pub quest: i32,
    /// The reward to pick, by name, as the quest lists it.
    pub reward: String,
    /// How many turn-ins; 0 until stopped.
    pub times: u32,
    pub fallback_map: String,
}

pub fn pick_rewards(data: &RefData, a: &RewardAnswers) -> Result<TemplateResult, String> {
    let q = data
        .quest(a.quest)
        .ok_or_else(|| format!("Quest {} is not in the reference data.", a.quest))?;
    if q.once {
        return Err(format!(
            "Quest {} ({}) can be turned in only once, so there is nothing to repeat.",
            q.id, q.name
        ));
    }
    if q.rewards.is_empty() {
        return Err(format!("The reference data lists no rewards for quest {}.", q.id));
    }
    let wanted = q
        .rewards
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(a.reward.trim()))
        .ok_or_else(|| {
            let names: Vec<&str> = q.rewards.iter().map(|r| r.name.as_str()).collect();
            format!(
                "Quest {} does not give \"{}\". It gives: {}.",
                q.id,
                a.reward.trim(),
                names.join(", ")
            )
        })?;
    let item = data.item(&wanted.name).ok_or_else(|| {
        format!(
            "{} is not in the item data, so its ID is unknown and the reward cannot be picked.",
            wanted.name
        )
    })?;
    let reward_id = i32::try_from(item.id).map_err(|_| format!("{} has an ID out of range.", item.name))?;
    let mut gaps = Vec::new();
    let mut steps = quest_lines(data, q.id, &a.fallback_map, &mut gaps)?;
    for s in &mut steps {
        s.reward = reward_id;
    }
    let name = if a.name.trim().is_empty() {
        format!("{} rewards", q.name)
    } else {
        a.name.trim().to_string()
    };
    let mut chain = QuestChain::new(&name);
    chain.description = format!(
        "Repeats quest {} ({}) and picks {} each time.",
        q.id, q.name, wanted.name
    );
    chain.farm = Some(FarmSection {
        steps,
        passes: a.times,
    });
    chain.drops = Some(DropFilter {
        keep: vec![wanted.name.clone()],
        ..DropFilter::default()
    });
    finish(chain, gaps)
}

/// Answers for the "Monster drops" template.
#[derive(Clone, Debug, Default)]
pub struct DropAnswers {
    pub name: String,
    pub map: String,
    pub monsters: Vec<String>,
    /// Items to collect with how many of each. Empty hunts without collecting.
    pub items: Vec<(String, u32)>,
    /// Passes over the list; 0 until stopped.
    pub passes: u32,
}

pub fn monster_drops(data: &RefData, a: &DropAnswers) -> Result<TemplateResult, String> {
    let map = clean_map(&a.map);
    if map.is_empty() {
        return Err("Name the map.".into());
    }
    let monsters: Vec<String> = a
        .monsters
        .iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .collect();
    if monsters.is_empty() {
        return Err("Pick at least one monster.".into());
    }
    let mut gaps = Vec::new();
    let known = data.monsters_on(&map);
    for m in &monsters {
        if !known.iter().any(|k| k.eq_ignore_ascii_case(m)) {
            gaps.push(format!(
                "{m} is not listed on {map} in the reference data. Check the spelling."
            ));
        }
    }
    let mut steps = Vec::new();
    if a.items.is_empty() {
        let mut line = ChainStep::new(0, &map);
        line.monsters = monsters.clone();
        steps.push(line);
    }
    for (item, count) in &a.items {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let mut line = ChainStep::new(0, &map);
        line.monsters = monsters.clone();
        line.item = item.to_string();
        line.count = (*count).max(1);
        line.temp = data.item(item).is_some_and(|i| i.temp);
        let seen = monsters
            .iter()
            .any(|m| data.drops_of(&map, m).iter().any(|d| d.eq_ignore_ascii_case(item)));
        if !seen {
            gaps.push(format!(
                "No community script farms {item} from these monsters on {map}. It may not drop here."
            ));
        }
        steps.push(line);
    }
    if steps.is_empty() {
        return Err("Name at least one item, or none to just hunt.".into());
    }
    let name = if a.name.trim().is_empty() {
        format!("{map} drops")
    } else {
        a.name.trim().to_string()
    };
    let mut chain = QuestChain::new(&name);
    chain.description = format!("Hunts {} on {map}.", monsters.join(", "));
    chain.farm = Some(FarmSection {
        steps,
        passes: a.passes,
    });
    finish(chain, gaps)
}

// ------------------------------------------------------------------------ merge planner

/// One thing a merge shop needs, and where to get it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ingredient {
    pub name: String,
    pub temp: bool,
    pub member: bool,
    /// Plain-words lines: "Hunt Bright Treeant on brightoak for Chunk of Rubber x10".
    pub where_from: Vec<String>,
    /// Quest IDs the community script uses for it.
    pub quests: Vec<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct MergePlan {
    pub shop: String,
    pub ingredients: Vec<Ingredient>,
    /// Items community scripts were seen getting from this shop.
    pub items_seen: Vec<String>,
    pub notes: Vec<String>,
}

impl MergePlan {
    /// The plan as plain text, for the window and the clipboard.
    pub fn to_text(&self) -> String {
        let mut out = format!("Merge shop planner: {}\nRead only. BeastQuest never buys from a shop.\n", self.shop);
        if !self.items_seen.is_empty() {
            out.push_str(&format!("\nScripts were seen getting: {}\n", self.items_seen.join(", ")));
        }
        out.push_str("\nWhat it needs:\n");
        if self.ingredients.is_empty() {
            out.push_str("  Nothing found. Add the parts you see in the shop by name.\n");
        } else {
            // Costs live only in the game's own shop window; the scripts read them from there.
            out.push_str("  How many of each part, and which item needs it, is not known here. Check the shop window.\n");
        }
        for i in &self.ingredients {
            let mut tags = Vec::new();
            if i.temp {
                tags.push("quest item");
            }
            if i.member {
                tags.push("member");
            }
            let tag = if tags.is_empty() {
                String::new()
            } else {
                format!(" ({})", tags.join(", "))
            };
            out.push_str(&format!("- {}{}\n", i.name, tag));
            if i.where_from.is_empty() {
                out.push_str("    where it drops is not known\n");
            }
            for w in &i.where_from {
                out.push_str(&format!("    {w}\n"));
            }
        }
        for n in &self.notes {
            out.push_str(&format!("\nNote: {n}\n"));
        }
        out
    }
}

#[derive(Clone, Debug, Default)]
pub struct MergeAnswers {
    pub shop_id: i32,
    /// Parts the owner typed in from the shop window.
    pub extra: Vec<String>,
}

const MAX_MERGE_LABELS: usize = 4096;
const MAX_MERGE_CALLS: usize = 32_768;
const MAX_MERGE_BYTES: usize = 8 * 1024 * 1024;
const MERGE_LIMIT: &str = "This merge plan has too many parts or instructions to display.";

struct MergeBudget {
    calls: usize,
    bytes: usize,
}

impl MergeBudget {
    fn charge(&mut self, bytes: usize) -> Result<(), String> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(MERGE_LIMIT)?;
        Ok(())
    }
}

/// Each closing parenthesis ends at most one argument list for a given call name.
/// Repeated opening tokens cannot make the parser scan the same suffix again.
fn call_args<'a>(
    text: &'a str,
    name: &str,
    budget: &mut MergeBudget,
) -> Result<Vec<&'a str>, String> {
    let pattern = format!("{name}(");
    let mut out = Vec::new();
    if !text.contains(&pattern) {
        return Ok(out);
    }
    for part in text.split_inclusive(')') {
        let Some(body) = part.strip_suffix(')') else {
            break;
        };
        let Some((before, args)) = body.rsplit_once(&pattern) else {
            continue;
        };
        if before.ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            continue;
        }
        budget.calls = budget.calls.checked_sub(1).ok_or(MERGE_LIMIT)?;
        out.push(args);
    }
    Ok(out)
}

fn quest_ids(text: &str, budget: &mut MergeBudget) -> Result<Vec<i32>, String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    for name in ["EnsureAccept", "EnsureComplete", "RegisterQuests", "EnsureCompleteChoose"] {
        for args in call_args(text, name, budget)? {
            for part in args.split(',') {
                if let Ok(id) = part.trim().parse::<i32>()
                    && id > 0
                    && seen.insert(id)
                {
                    if ids.len() >= MAX_MERGE_CALLS {
                        return Err(MERGE_LIMIT.into());
                    }
                    ids.push(id);
                }
            }
        }
    }
    Ok(ids)
}

fn where_lines(body: &str, budget: &mut MergeBudget) -> Result<Vec<String>, String> {
    let mut lines = Vec::new();
    for name in ["HuntMonster", "KillMonster", "HuntMonsterMapID"] {
        for args in call_args(body, name, budget)? {
            let mut strings = Vec::new();
            let mut num = None;
            for part in args.split(',') {
                let p = part.trim();
                if let Some(s) = p.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
                    if strings.len() < 5 {
                        strings.push(s);
                    }
                } else if num.is_none() && !strings.is_empty() {
                    num = p.parse::<u32>().ok();
                }
            }
            let count = num.map(|n| format!(" x{n}")).unwrap_or_default();
            let line = match (name, strings.as_slice()) {
                ("HuntMonster", [map, target, item, ..]) => {
                    format!("Hunt {target} on {map} for {item}{count}")
                }
                ("HuntMonster", [map, target]) => format!("Hunt {target} on {map}"),
                ("KillMonster", [map, cell, pad, target, item]) => {
                    format!("Kill {target} on {map} ({cell}, {pad}) for {item}{count}")
                }
                ("HuntMonsterMapID", [map, item, ..]) => format!("Hunt on {map} for {item}"),
                _ => continue,
            };
            lines.push(line);
        }
    }
    Ok(lines)
}

/// Keep labels and bodies borrowed until the cost of every copy is known.
fn script_ingredients(
    text: &str,
    data: &RefData,
    budget: &mut MergeBudget,
) -> Result<Vec<Ingredient>, String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut pending = Vec::new();
    let mut rest = text;
    let mut labels = 0;
    while let Some((_, after)) = rest.split_once("case \"") {
        let Some((name, tail)) = after.split_once('"') else {
            break;
        };
        rest = tail;
        let Some(start) = tail.trim_start().strip_prefix(':') else {
            continue;
        };
        labels += 1;
        if labels > MAX_MERGE_LABELS {
            return Err(MERGE_LIMIT.into());
        }
        if seen.insert(name) {
            pending.push(name);
        }
        rest = start.trim_start();
        if rest.starts_with("case \"") {
            continue;
        }
        // Search for a break only within this case, even if every case falls through.
        let (block, next) = rest.split_at(rest.find("case \"").unwrap_or(rest.len()));
        rest = next;
        if pending.is_empty() {
            continue;
        }
        let body = block.split_once("break;").map_or(block, |(body, _)| body);
        let mut lines = where_lines(body, budget)?;
        let quests = quest_ids(body, budget)?;
        if lines.is_empty() {
            for id in &quests {
                let line = match data.quest(*id) {
                    Some(q) => format!("Quest {id} ({})", q.name),
                    None => format!("Quest {id}"),
                };
                lines.push(line);
            }
        }
        if body.contains("BuyItem") {
            lines.push(
                "The community script buys a part of this; the planner leaves that to you.".into(),
            );
        }
        let per_part = size_of::<Ingredient>()
            + size_of_val(quests.as_slice())
            + size_of_val(lines.as_slice())
            + lines.iter().map(String::len).sum::<usize>();
        budget.charge(per_part.saturating_mul(pending.len()))?;
        for name in pending.drain(..) {
            budget.charge(name.len())?;
            out.push(Ingredient {
                name: name.to_owned(),
                where_from: lines.clone(),
                quests: quests.clone(),
                ..Ingredient::default()
            });
        }
    }
    Ok(out)
}

/// The `(map, shop)` of each `StartBuyAllMerge(map, shop, ...)` call written with a plain shop
/// number. Commented-out lines do not count.
fn merged_shops(text: &str) -> Vec<(String, i32)> {
    const CALL: &str = "StartBuyAllMerge(";
    let code: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .flat_map(|l| [l, "\n"])
        .collect();
    code.split(CALL)
        .skip(1)
        .take(MAX_MERGE_CALLS)
        .filter_map(|call| {
            let mut args = call.split(',');
            let map = args.next()?;
            let shop = args.next()?.trim().parse().ok()?;
            Some((map.trim().trim_matches('"').trim().to_lowercase(), shop))
        })
        .collect()
}

/// A community script that merges the shop asked for, as its path under `skua-cs` and its text.
struct MergeScript {
    rel: String,
    text: String,
}

fn cs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        // The entry's own type: links are not followed.
        let Ok(kind) = e.file_type() else {
            continue;
        };
        let path = e.path();
        if kind.is_dir() {
            cs_files(&path, out);
        } else if kind.is_file() && path.extension().is_some_and(|x| x == "cs") {
            out.push(path);
        }
    }
}

/// Finds the script that merges `shop`. The reference data only names a script that was seen
/// opening the shop, which can be one that merges another shop and buys a single part here, so
/// a script counts only when its own merge call names this shop.
fn find_merge_script(scripts: &Path, shop: &ShopRow, named: Option<&str>) -> Option<MergeScript> {
    if let Some(text) = named
        && merged_shops(text).iter().any(|(_, id)| *id == shop.id)
    {
        return Some(MergeScript {
            rel: shop.example_source.trim().to_string(),
            text: text.to_string(),
        });
    }
    let mut files = Vec::new();
    cs_files(scripts, &mut files);
    files
        .into_iter()
        .filter_map(|path| {
            real_path_inside(scripts, &path)?;
            let text = read_text_limited(&path, MAX_SCRIPT_BYTES).ok()?;
            let calls = merged_shops(&text);
            if !calls.iter().any(|(_, id)| *id == shop.id) {
                return None;
            }
            let rel = path.strip_prefix(scripts).ok()?.to_string_lossy().into_owned();
            let known_map = calls.iter().any(|(map, id)| *id == shop.id && shop.maps.contains(map));
            // A real script before an example, one on a map the shop was seen on before others.
            let rank = (rel.contains("/Templates/"), !known_map, rel.clone());
            Some((rank, MergeScript { rel, text }))
        })
        .min_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, script)| script)
}

/// Builds the plan for a merge shop from the reference data, the community script that merges
/// that shop when it is in the library, and parts the owner typed in.
pub fn merge_plan(
    data: &RefData,
    library_root: Option<&Path>,
    a: &MergeAnswers,
) -> Result<MergePlan, String> {
    let shop = data
        .shop(a.shop_id)
        .ok_or_else(|| format!("Shop {} is not in the reference data.", a.shop_id))?;
    let mut plan = MergePlan {
        shop: shop.place(),
        items_seen: shop
            .items_seen
            .iter()
            .map(|i| match i.strip_prefix('#').and_then(|n| n.parse::<i64>().ok()) {
                Some(id) => data
                    .item_by_id(id)
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| format!("item {id}")),
                None => i.clone(),
            })
            .collect(),
        ..MergePlan::default()
    };
    let mut budget = MergeBudget {
        calls: MAX_MERGE_CALLS,
        bytes: MAX_MERGE_BYTES,
    };
    let mut found: BTreeMap<String, Ingredient> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let scripts = library_root.and_then(|root| real_path_inside(root, &root.join("skua-cs")));
    let named = scripts.as_ref().and_then(|dir| {
        let rel = shop.example_source.trim();
        if rel.is_empty() || rel.contains("..") || !rel.ends_with(".cs") {
            return None;
        }
        let path = dir.join(rel);
        real_path_inside(dir, &path)?;
        read_text_limited(&path, MAX_SCRIPT_BYTES).ok()
    });
    let script = scripts
        .as_ref()
        .and_then(|dir| find_merge_script(dir, shop, named.as_deref()));
    match &script {
        Some(MergeScript { rel, text }) => {
            let file = rel.rsplit('/').next().unwrap_or(rel).trim_end_matches(".cs");
            plan.shop = format!("{} - {file}", shop.place());
            for ing in script_ingredients(text, data, &mut budget)? {
                let key = ing.name.to_lowercase();
                order.push(key.clone());
                found.insert(key, ing);
            }
            if found.is_empty() {
                plan.notes.push(format!(
                    "The community script {rel} names no parts BeastQuest could read."
                ));
            }
        }
        None if named.is_some() => plan.notes.push(format!(
            "No script in your library merges this shop, so what it needs is not known. It may be an ordinary shop: {} only opens it along the way.",
            shop.example_source
        )),
        None => plan.notes.push(format!(
            "The community script for this shop ({}) is not in your library, so only the reference data is used.",
            if shop.example_source.is_empty() { "none named" } else { &shop.example_source }
        )),
    }
    for extra in &a.extra {
        let name = extra.trim();
        let key = name.to_lowercase();
        if name.is_empty() || found.contains_key(&key) {
            continue;
        }
        budget.charge(size_of::<Ingredient>() + name.len())?;
        order.push(key.clone());
        found.insert(
            key,
            Ingredient {
                name: name.to_string(),
                ..Ingredient::default()
            },
        );
    }
    // Look up all missing sources in one pass over each table.
    let mut missing: BTreeMap<&str, Vec<&mut Ingredient>> = BTreeMap::new();
    for (key, ing) in &mut found {
        if ing.where_from.is_empty() {
            missing.entry(key.trim()).or_default().push(ing);
        }
    }
    if !missing.is_empty() {
        for d in &data.drops {
            if let Some(parts) = missing.get_mut(d.item.trim().to_lowercase().as_str()) {
                for ing in parts {
                    let line = format!("Drops from {} on {}", d.monster, d.map);
                    budget.charge(size_of::<String>() + line.len())?;
                    ing.where_from.push(line);
                }
            }
        }
        let mut counts = BTreeMap::new();
        for q in data.quests.values() {
            for reward in &q.rewards {
                let key = reward.name.trim().to_lowercase();
                let Some(parts) = missing.get_mut(key.as_str()) else {
                    continue;
                };
                let (count, last) = counts.entry(key).or_insert((0, None));
                if *count >= 3 || *last == Some(q.id) {
                    continue;
                }
                *count += 1;
                *last = Some(q.id);
                for ing in parts {
                    let line = format!("Reward of quest {} ({})", q.id, q.name);
                    budget.charge(size_of::<String>() + line.len())?;
                    ing.where_from.push(line);
                }
            }
        }
    }
    for name in order {
        let Some(mut ing) = found.remove(&name) else {
            continue;
        };
        if let Some(item) = data.item(&ing.name) {
            ing.temp = item.temp;
            ing.member = item.member;
        }
        plan.ingredients.push(ing);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::gbot::BotCommand;

    fn no_shop_steps(chain: &QuestChain) {
        let parsed = QuestChain::parse(&chain.to_json()).expect("output parses");
        let compiled = parsed.compile().expect("output compiles");
        for c in &compiled.config.commands {
            assert!(
                !matches!(
                    c,
                    BotCommand::LoadShop { .. }
                        | BotCommand::Buy { .. }
                        | BotCommand::Sell { .. }
                        | BotCommand::Packet { .. }
                ),
                "template made a shop or packet step: {c:?}"
            );
        }
        let report = analyze_chain_text(&chain.to_json());
        assert!(report.parse_error.is_none());
        assert!(report.flags.iter().all(|f| !FORBIDDEN.contains(&f.kind)), "{:?}", report.flags);
    }

    #[test]
    fn quest_chain_template_places_items_and_notes_gaps() {
        let data = super::super::data::sample();
        let out = quest_chain(
            &data,
            &QuestChainAnswers {
                name: "Starter".into(),
                quests: vec![3, 7],
                fallback_map: "farm".into(),
                farm: Some((3, 2)),
            },
        )
        .unwrap();
        no_shop_steps(&out.chain);
        let s = &out.chain.steps;
        assert_eq!(s[0].quest, 3);
        assert_eq!(s[0].item, "Chipped Tooth");
        assert_eq!(s[0].monsters, ["Skeleton"]);
        assert_eq!(s[0].count, 10);
        assert!(s[0].temp);
        // Small Skull is a quest reward, not a drop: a turn-in line plus a note.
        assert_eq!(s.last().unwrap().quest, 7);
        assert!(out.gaps.iter().any(|g| g.contains("reward of quest 3")), "{:?}", out.gaps);
        assert_eq!(out.chain.farm.as_ref().unwrap().passes, 2);
        assert!(quest_chain(&data, &QuestChainAnswers { quests: vec![3, 3], ..Default::default() }).is_err());
        assert!(quest_chain(&data, &QuestChainAnswers { quests: vec![40], farm: Some((40, 1)), fallback_map: "farm".into(), ..Default::default() }).unwrap_err().contains("only once"));
    }

    #[test]
    fn pick_rewards_template_sets_the_reward_and_keeps_it() {
        let data = super::super::data::sample();
        let out = pick_rewards(
            &data,
            &RewardAnswers {
                quest: 7,
                reward: "bone shield".into(),
                times: 5,
                fallback_map: "farm".into(),
                ..Default::default()
            },
        )
        .unwrap();
        no_shop_steps(&out.chain);
        let farm = out.chain.farm.as_ref().unwrap();
        assert_eq!(farm.passes, 5);
        assert!(farm.steps.iter().all(|s| s.reward == 103));
        assert_eq!(out.chain.drops.as_ref().unwrap().keep, ["Bone Shield"]);
        let err = pick_rewards(&data, &RewardAnswers { quest: 7, reward: "Gold".into(), ..Default::default() }).unwrap_err();
        assert!(err.contains("Bone Sword"), "{err}");
    }

    #[test]
    fn monster_drops_template_collects_and_warns_on_unknown_drops() {
        let data = super::super::data::sample();
        let out = monster_drops(
            &data,
            &DropAnswers {
                map: "Shadowfall".into(),
                monsters: vec!["Shadow Warrior".into()],
                items: vec![("Shadow Shard".into(), 50), ("Gold Bar".into(), 1)],
                passes: 1,
                ..Default::default()
            },
        )
        .unwrap();
        no_shop_steps(&out.chain);
        let farm = out.chain.farm.as_ref().unwrap();
        assert_eq!(farm.steps.len(), 2);
        assert_eq!(farm.steps[0].map, "shadowfall");
        assert!(out.gaps.iter().any(|g| g.contains("Gold Bar")));
        // No items: a plain hunt.
        let hunt = monster_drops(&data, &DropAnswers { map: "farm".into(), monsters: vec!["Slime".into()], ..Default::default() }).unwrap();
        no_shop_steps(&hunt.chain);
        assert!(monster_drops(&data, &DropAnswers { map: "farm".into(), ..Default::default() }).is_err());
    }

    /// Runs the templates over the real reference data and library when they are on this Mac.
    #[test]
    fn templates_work_on_the_real_reference_data_when_present() {
        let dir = super::super::data::default_data_dir();
        let Ok(data) = RefData::load(&dir) else {
            eprintln!("no reference data in {}; skipped", dir.display());
            return;
        };
        assert!(data.quests.len() > 1000 && data.items.len() > 1000);
        // Every quest with requirements the data can place gives a valid chain.
        let mut made = 0;
        for q in data.quests.values().filter(|q| !q.requirements.is_empty()).take(300) {
            if let Ok(out) = quest_chain(&data, &QuestChainAnswers { quests: vec![q.id], fallback_map: "battleon".into(), ..Default::default() }) {
                no_shop_steps(&out.chain);
                made += 1;
            }
        }
        assert!(made > 250, "only {made} of 300 quests made a chain");
        let root = super::super::default_library_root();
        let mut read_scripts = 0;
        for shop in data.merge_shops().into_iter().take(40) {
            let plan = merge_plan(&data, Some(&root), &MergeAnswers { shop_id: shop.id, extra: vec![] }).unwrap();
            if !plan.ingredients.is_empty() {
                read_scripts += 1;
            }
            assert!(plan.to_text().contains("never buys"));
        }
        eprintln!("merge plans with parts read from scripts: {read_scripts} of 40");
    }

    /// Shop 16 is an ordinary shop that shop 2338's merge script buys one part from, and the
    /// reference data names that script for both. Shop 77's row names it too, but 77 has its own.
    #[test]
    fn merge_planner_uses_only_the_script_that_merges_the_shop() {
        let t = |s: &str| super::super::data::parse_csv(s).unwrap();
        let trobble = "auqw__Scripts/Other/MergeShops/DeepTrobbleMerge.cs";
        let data = RefData::from_tables(
            t("quest_id,name,member,level,once,requirements,rewards\n"),
            t("item_id,name,type,member,ac,temp,max_stack\n"),
            t("map,monster\n"),
            t("map,monster,item_or_objective\n"),
            t(&format!(
                "shop_id,maps,items_seen,example_source\n16,yulgar; digitalyulgar,Scarecrow Hat,{trobble}\n2338,pirates,#79817,{trobble}\n77,shadowfall,,{trobble}\n"
            )),
        )
        .unwrap();
        let root = std::env::temp_dir().join(format!("bq-merge-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let base = root.join("skua-cs/auqw__Scripts");
        let write = |rel: &str, text: &str| {
            let path = base.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "Other/MergeShops/DeepTrobbleMerge.cs",
            r#"Adv.StartBuyAllMerge("pirates", 2338, findIngredients, buyOnlyThis, buyMode: buyMode);
            // Adv.StartBuyAllMerge("yulgar", 16, findIngredients);
            case "Deep Trobble Plunger":
                Adv.BuyItem("yulgar", 16, 16946, shopItemID: 10477);
                break;"#,
        );
        // The call may be spread over lines, and an example script loses to a real one.
        write(
            "Other/MergeShops/ShadowMerge.cs",
            "Adv.StartBuyAllMerge(\n    \"shadowfall\",\n    77,\n    findIngredients\n);\ncase \"Dark Shard\":\n break;",
        );
        write(
            "Templates/Examples/MergeExample.cs",
            r#"Adv.StartBuyAllMerge("shadowfall", 77, findIngredients); case "Example Part": break;"#,
        );
        let plan = |shop_id| merge_plan(&data, Some(&root), &MergeAnswers { shop_id, extra: vec![] }).unwrap();
        let names = |p: &MergePlan| p.ingredients.iter().map(|i| i.name.clone()).collect::<Vec<_>>();

        let yulgar = plan(16);
        assert!(names(&yulgar).is_empty(), "shop 16 took another shop's parts: {:?}", names(&yulgar));
        assert!(!yulgar.shop.contains("DeepTrobble"), "{}", yulgar.shop);
        assert!(yulgar.notes[0].contains("not known"), "{:?}", yulgar.notes);

        let pirates = plan(2338);
        assert_eq!(names(&pirates), ["Deep Trobble Plunger"]);
        assert!(pirates.shop.contains("DeepTrobbleMerge"));
        assert!(pirates.to_text().contains("How many of each part"));

        let shadow = plan(77);
        assert_eq!(names(&shadow), ["Dark Shard"]);
        assert!(shadow.shop.contains("ShadowMerge"), "{}", shadow.shop);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stacked_labels_share_one_parse_and_pay_for_every_copy() {
        let text = r#"case "A": case "B": case "A":
            Core.HuntMonster("farm", "Bat");
            Core.EnsureAccept(7);
            break;"#;
        let mut budget = MergeBudget {
            calls: 2,
            bytes: MAX_MERGE_BYTES,
        };
        let parts = script_ingredients(text, &RefData::default(), &mut budget).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].where_from, ["Hunt Bat on farm"]);
        assert_eq!(parts[1].where_from, parts[0].where_from);
        assert_eq!(parts[1].quests, [7]);
        assert_eq!(budget.calls, 0);
        let mut small = MergeBudget {
            calls: 2,
            bytes: (MAX_MERGE_BYTES - budget.bytes) / 2,
        };
        assert!(script_ingredients(text, &RefData::default(), &mut small).is_err());
    }

    #[test]
    fn merge_limits_apply_across_bodies_and_overlapping_calls() {
        let mut budget = MergeBudget {
            calls: 1,
            bytes: MAX_MERGE_BYTES,
        };
        let nested = format!("{}7)", "EnsureAccept(".repeat(1000));
        assert_eq!(quest_ids(&nested, &mut budget).unwrap(), [7]);
        assert!(quest_ids("EnsureAccept(8)", &mut budget).is_err());
        let labels = r#"case "X":"#.repeat(MAX_MERGE_LABELS + 1);
        assert!(script_ingredients(&labels, &RefData::default(), &mut budget).is_err());
        let mut budget = MergeBudget {
            calls: MAX_MERGE_CALLS,
            bytes: MAX_MERGE_BYTES,
        };
        let mut text = (0..1024)
            .map(|i| format!("case \"Part {i}\":"))
            .collect::<String>();
        text.push_str(&format!("HuntMonster(\"farm\", \"{}\")", "x".repeat(8192)));
        assert!(script_ingredients(&text, &RefData::default(), &mut budget).is_err());
    }

    #[test]
    fn merge_planner_reads_the_script_and_never_makes_a_script() {
        let data = super::super::data::sample();
        let root = std::env::temp_dir().join(format!("bq-merge-plan-{}", std::process::id()));
        let dir = root.join("skua-cs/auqw__Scripts/Other/MergeShops");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ShadowMerge.cs"),
            r#"Adv.StartBuyAllMerge("shadowfall", 55, findIngredients);
            switch (req.Name) {
                default: break;
                case "Shadow Shard":
                case "Dark Shard":
                    Core.HuntMonster("shadowfall", "Shadow Warrior", req.Name, quant);
                    break;
                case "Seal":
                    Core.EnsureAccept(7);
                    Adv.BuyItem("yulgar", 16, 16946);
                    Core.EnsureComplete(7);
                    break;
            }"#,
        )
        .unwrap();
        let plan = merge_plan(&data, Some(&root), &MergeAnswers { shop_id: 55, extra: vec!["Small Skull".into()] }).unwrap();
        let names: Vec<&str> = plan.ingredients.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["Shadow Shard", "Dark Shard", "Seal", "Small Skull"]);
        assert!(plan.ingredients[0].where_from[0].contains("Hunt Shadow Warrior on shadowfall"));
        assert_eq!(plan.ingredients[2].quests, [7]);
        assert!(plan.ingredients[3].where_from[0].contains("quest 3"));
        assert!(plan.items_seen.contains(&"item 9001".to_string()));
        let text = plan.to_text();
        assert!(text.contains("never buys"));
        // The plan is a report, not a script: it does not parse as one.
        assert!(QuestChain::parse(&text).is_err());
        let _ = std::fs::remove_dir_all(&root);
        // Without the script it still answers from the data.
        let bare = merge_plan(&data, None, &MergeAnswers { shop_id: 55, extra: vec![] }).unwrap();
        assert!(bare.notes[0].contains("not in your library"));
    }
}
