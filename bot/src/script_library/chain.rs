//! Quest chains: a short, declarative list of quests to do in order, then an optional farm loop.
//!
//! A chain is a JSON file with the extension [`CHAIN_EXTENSION`] (format and examples:
//! `docs/QUEST-CHAINS.md`). It compiles onto ordinary engine steps, so the Scripts window shows
//! the same plain-words preview and risk flags as for a `.gbot`, and it runs through the same
//! first-run approval by hash.
//!
//! Story lines are skipped, without travelling, when their quest was already turned in once.
//! Lines in a row that share a quest ID are one quest: it is checked and accepted at the first
//! line and turned in at the last. Farm lines never skip; the farm loop runs `passes` times
//! (0 = until stopped).

use super::ScriptFormat;
use super::risk::{self, ScriptReport};
use crate::drop_filter::DropFilter;
use crate::engine::chain_act::ChainAction;
use crate::gbot::{BotCommand, BotConfig, IntOp, StatementKind};
use crate::progress::{PlanEntry, RunPlan, Section, Verify};
use serde::{Deserialize, Serialize};

/// Value of the `format` field.
pub const CHAIN_FORMAT: &str = "beastquest-chain";
/// The first chain version; hunts and quests only.
pub const CHAIN_VERSION: u32 = 1;
/// The version a chain needs once a line has an `action` or a `rank`.
pub const CHAIN_STEPS_VERSION: u32 = 2;
/// The version a chain needs once a line has a `click`. The newest version this build reads.
pub const CHAIN_CLICKS_VERSION: u32 = 3;
/// The most of one item a click line can ask for.
const MAX_CLICK_COUNT: u32 = 100;
/// Clicks tried beyond the wanted count before the line gives up.
const SPARE_CLICKS: u32 = 4;
/// The most items one merge line can use up.
const MAX_PARTS: usize = 50;
const MAX_RANK: u32 = 10;
/// File extension for quest chains (no dot).
pub const CHAIN_EXTENSION: &str = "bqchain";
/// Upper bounds so a broken file cannot build a giant script.
pub const MAX_LINES: usize = 200;
pub const MAX_COUNT: u32 = 100_000;
pub const MAX_PASSES: u32 = 100_000;
pub const MAX_CHAIN_BYTES: usize = 2 * 1024 * 1024;
const MAX_MONSTERS: usize = 512;
const MAX_FIELD_BYTES: usize = 4096;
const MAX_COMMANDS: usize = 32_768;
const MAX_EXPANDED_BYTES: usize = 32 * 1024 * 1024;

/// Stop at the first extra element, even when reading only the chain title.
fn bounded_list<'de, const LIMIT: usize, T, D>(input: D) -> Result<Vec<T>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    struct List<T, const N: usize>(std::marker::PhantomData<T>);
    impl<'a, T: Deserialize<'a>, const N: usize> serde::de::Visitor<'a> for List<T, N> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "a list of at most {N} entries")
        }

        fn visit_seq<A: serde::de::SeqAccess<'a>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut items = Vec::new();
            while items.len() < N {
                let Some(item) = seq.next_element()? else {
                    return Ok(items);
                };
                items.push(item);
            }
            if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::invalid_length(N + 1, &self));
            }
            Ok(items)
        }
    }
    input.deserialize_seq(List::<T, LIMIT>(std::marker::PhantomData))
}

fn read_drops<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<DropFilter>, D::Error> {
    use crate::drop_filter::MAX_RULES;

    #[derive(Deserialize, Default)]
    #[serde(default, deny_unknown_fields)]
    struct Rules {
        #[serde(deserialize_with = "bounded_list::<MAX_RULES, _, _>")]
        keep: Vec<String>,
        #[serde(deserialize_with = "bounded_list::<MAX_RULES, _, _>")]
        reject: Vec<String>,
        reject_others: bool,
    }
    Ok(Option::<Rules>::deserialize(input)?.map(|r| DropFilter {
        keep: r.keep,
        reject: r.reject,
        reject_others: r.reject_others,
    }))
}

fn default_cell() -> String {
    "Enter".into()
}

fn default_pad() -> String {
    "Spawn".into()
}

fn default_count() -> u32 {
    1
}

fn is_default_cell(s: &str) -> bool {
    s == "Enter"
}

fn is_default_pad(s: &str) -> bool {
    s == "Spawn"
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde hands the field by reference
fn is_one(n: &u32) -> bool {
    *n == 1
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde hands the field by reference
fn is_zero(n: &i32) -> bool {
    *n == 0
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde hands the field by reference
fn is_zero_rank(n: &u32) -> bool {
    *n == 0
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde hands the field by reference
fn is_false(b: &bool) -> bool {
    !*b
}

/// One line: one quest (or, without a quest, one hunt).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainStep {
    /// Quest ID; 0 or absent for a plain hunt with no quest.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub quest: i32,
    /// May be left out on a bank or wear line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub map: String,
    #[serde(default = "default_cell", skip_serializing_if = "is_default_cell")]
    pub cell: String,
    #[serde(default = "default_pad", skip_serializing_if = "is_default_pad")]
    pub pad: String,
    /// Monsters to hunt. With an item, any of them may drop it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(deserialize_with = "bounded_list::<MAX_MONSTERS, _, _>")]
    pub monsters: Vec<String>,
    /// Item to collect. Without one, a quest line hunts until the quest is ready to turn in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    #[serde(default = "default_count", skip_serializing_if = "is_one")]
    pub count: u32,
    /// The item is a temporary (quest) item.
    #[serde(default, skip_serializing_if = "is_false")]
    pub temp: bool,
    /// The map item to click for the item, by its ID on that map. No monsters on such a line.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub click: i32,
    /// Reward item ID to pick, for quests that offer a choice.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reward: i32,
    /// Buy, merge, bank or wear instead of a quest or hunt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<ChainAction>,
    /// On a farm hunt line: keep hunting until the worn class is this rank.
    #[serde(default, skip_serializing_if = "is_zero_rank")]
    pub rank: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<crate::maker::Until>,
    /// Free text for the owner; ignored by the engine.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl ChainStep {
    pub fn new(quest: i32, map: &str) -> Self {
        Self {
            quest,
            map: map.into(),
            cell: default_cell(),
            pad: default_pad(),
            monsters: Vec::new(),
            item: String::new(),
            count: 1,
            temp: false,
            click: 0,
            reward: 0,
            action: None,
            rank: 0,
            until: None,
            note: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FarmSection {
    #[serde(deserialize_with = "bounded_list::<MAX_LINES, _, _>")]
    pub steps: Vec<ChainStep>,
    /// How many times to run the farm lines; 0 runs until stopped.
    #[serde(default)]
    pub passes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestChain {
    pub format: String,
    pub version: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, deserialize_with = "bounded_list::<MAX_LINES, _, _>")]
    pub steps: Vec<ChainStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub farm: Option<FarmSection>,
    /// Drop filter for the run. Items named on chain lines are kept automatically.
    #[serde(deserialize_with = "read_drops")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drops: Option<DropFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<crate::maker::Settings>,
    /// The approval key of the file text this chain was read from (`parse`): its SHA-256, marked
    /// as a quest chain's. `None` for a chain built in memory and not saved yet; such a chain cannot run.
    #[serde(skip)]
    pub source_sha256: Option<String>,
}

impl QuestChain {
    pub fn new(name: &str) -> Self {
        Self {
            format: CHAIN_FORMAT.into(),
            version: CHAIN_VERSION,
            name: name.into(),
            description: String::new(),
            steps: Vec::new(),
            farm: None,
            drops: None,
            settings: None,
            source_sha256: None,
        }
    }

    /// Parses chain text. Only shape errors here; [`QuestChain::compile`] checks the content.
    pub fn parse(raw: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Head {
            format: Option<String>,
            version: Option<u32>,
        }
        if raw.len() > MAX_CHAIN_BYTES {
            return Err(format!(
                "A quest chain can use at most {MAX_CHAIN_BYTES} bytes."
            ));
        }
        let original = raw;
        let raw = raw.trim_start_matches('\u{feff}');
        let head: Head =
            serde_json::from_str(raw).map_err(|e| format!("This is not a quest chain file: {e}"))?;
        if head.format.as_deref() != Some(CHAIN_FORMAT) {
            return Err(format!(
                "This is not a quest chain file: \"format\" must be \"{CHAIN_FORMAT}\"."
            ));
        }
        match head.version {
            Some(CHAIN_VERSION..=CHAIN_CLICKS_VERSION) => {}
            Some(v) => {
                return Err(format!(
                    "This quest chain is version {v}; this BeastQuest reads versions {CHAIN_VERSION} to {CHAIN_CLICKS_VERSION}."
                ));
            }
            None => return Err("The quest chain has no \"version\".".into()),
        }
        let mut chain: Self =
            serde_json::from_str(raw).map_err(|e| format!("The quest chain has a mistake: {e}"))?;
        chain.source_sha256 = Some(approval_key(original));
        Ok(chain)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    /// Checks every line and builds the engine steps plus the progress plan.
    pub fn compile(&self) -> Result<CompiledChain, String> {
        if self.name.trim().is_empty() {
            return Err("The quest chain needs a name.".into());
        }
        let farm_steps = self.farm.as_ref().map_or(&[][..], |f| f.steps.as_slice());
        if self.steps.is_empty() && farm_steps.is_empty() {
            return Err("The quest chain has no lines: add a story line or a farm line.".into());
        }
        if self.steps.len() > MAX_LINES || farm_steps.len() > MAX_LINES {
            return Err(format!("A quest chain section can hold at most {MAX_LINES} lines."));
        }
        let passes = self.farm.as_ref().map(|f| f.passes);
        if passes.is_some_and(|p| p > MAX_PASSES) {
            return Err(format!("Farm passes can be at most {MAX_PASSES} (0 = until stopped)."));
        }
        if self.farm.is_some() && farm_steps.is_empty() {
            return Err("The farm section has no lines.".into());
        }
        self.check_expansion(farm_steps)?;
        for (i, s) in self.steps.iter().enumerate() {
            check_line(s, "Story", i + 1)?;
        }
        for (i, s) in farm_steps.iter().enumerate() {
            check_line(s, "Farm", i + 1)?;
        }
        if let Some((i, _)) = self.steps.iter().enumerate().find(|(_, s)| s.rank > 0) {
            return Err(format!("Story line {}: a rank goes on a farm line.", i + 1));
        }
        if self.version < CHAIN_STEPS_VERSION
            && self
                .steps
                .iter()
                .chain(farm_steps)
                .any(|s| s.action.is_some() || s.rank > 0)
        {
            return Err(format!(
                "Lines with an action or a rank need \"version\": {CHAIN_STEPS_VERSION} at the top of the chain."
            ));
        }
        if self.version < CHAIN_CLICKS_VERSION
            && self.steps.iter().chain(farm_steps).any(|s| s.click != 0)
        {
            return Err(format!(
                "Lines with a click need \"version\": {CHAIN_CLICKS_VERSION} at the top of the chain."
            ));
        }
        check_groups(&self.steps, "Story")?;
        check_groups(farm_steps, "Farm")?;

        let mut b = Builder::default();
        b.section(Section::Story, &self.steps, true);
        if let Some(farm) = &self.farm {
            b.push(BotCommand::Int {
                name: PASS_VAR.into(),
                value: 0,
                op: IntOp::Set,
            });
            b.pass_start = Some(b.commands.len());
            b.push(BotCommand::Label {
                name: FARM_LABEL.into(),
            });
            b.section(Section::Farm, &farm.steps, false);
            b.push(BotCommand::Int {
                name: PASS_VAR.into(),
                value: 1,
                op: IntOp::Add,
            });
            if farm.passes > 0 {
                b.push(BotCommand::Statement {
                    kind: StatementKind::IntLessThan,
                    value1: PASS_VAR.into(),
                    value2: farm.passes.to_string(),
                });
            }
            b.push(BotCommand::GotoLabel {
                name: FARM_LABEL.into(),
            });
        }
        // Log interprets braces and variable references. Keep such names in the plan only.
        b.push(BotCommand::Log {
            text: if self.name.contains(['{', '[']) {
                "Quest chain finished.".into()
            } else {
                format!("Quest chain {} finished.", self.name.trim())
            },
            debug: false,
        });
        b.push(BotCommand::Stop);

        let mut drops: Vec<String> = Vec::new();
        for s in self.steps.iter().chain(farm_steps) {
            if let Some(crate::maker::Until::Reward(name, _)) = &s.until
                && !drops.iter().any(|d| d.eq_ignore_ascii_case(name))
            {
                drops.push(name.clone());
            }
            let item = s.item.trim();
            if !item.is_empty() && !s.temp && !drops.iter().any(|d| d.eq_ignore_ascii_case(item)) {
                drops.push(item.to_string());
            }
        }
        let drop_filter = match &self.drops {
            Some(f) if !f.is_empty() => {
                let mut f = f.clone();
                for d in &drops {
                    if !f.keep.iter().any(|k| k.eq_ignore_ascii_case(d)) {
                        f.keep.push(d.clone());
                    }
                }
                f.compile().map_err(|e| format!("Drop filter: {e}"))?;
                Some(f)
            }
            _ => None,
        };
        let mut config = BotConfig {
            author: "Quest chain".into(),
            description: self.description.clone(),
            commands: b.commands,
            enable_pickup: !drops.is_empty(),
            drops,
            drop_filter,
            ..BotConfig::default()
        };
        if let Some(settings) = &self.settings {
            settings.apply(&mut config)?;
        }
        let plan = RunPlan {
            name: self.name.trim().to_string(),
            story_lines: self.steps.len(),
            farm_lines: farm_steps.len(),
            passes,
            ac_allowance: 0,
            entries: b.entries,
            pass_start: b.pass_start,
        };
        Ok(CompiledChain {
            config,
            plan,
            source_sha256: self.source_sha256.clone(),
        })
    }

    /// Charge both sections before creating any commands. Every progress entry owns
    /// the first monster name, even when the command targets a different monster.
    fn check_expansion(&self, farm: &[ChainStep]) -> Result<(), String> {
        const END_AND_FARM_COMMANDS: usize = 7;
        // Join, three story guards, accept, complete, and three hunt loop commands.
        const LINE_COMMANDS: usize = 9;
        const SLOT_BYTES: usize = size_of::<BotCommand>() + size_of::<Option<PlanEntry>>();
        const LABEL_AND_NUMBER_BYTES: usize = 64;
        if self.name.len() > MAX_FIELD_BYTES || self.description.len() > MAX_CHAIN_BYTES {
            return Err("The quest chain name or description is too long.".into());
        }
        let mut commands = END_AND_FARM_COMMANDS;
        let mut bytes = self.description.len()
            + 2 * self.name.len()
            + commands * (SLOT_BYTES + LABEL_AND_NUMBER_BYTES);
        for line in self.steps.iter().chain(farm) {
            if line.monsters.len() > MAX_MONSTERS {
                return Err(format!("A line can list at most {MAX_MONSTERS} monsters."));
            }
            let fields = [&line.map, &line.cell, &line.pad, &line.item];
            if fields
                .into_iter()
                .chain(&line.monsters)
                .any(|s| s.len() > MAX_FIELD_BYTES)
            {
                return Err(format!(
                    "A quest line name can use at most {MAX_FIELD_BYTES} bytes."
                ));
            }
            if let Some(action) = &line.action {
                let parts = match action {
                    ChainAction::Merge { eats, .. } => eats.as_slice(),
                    _ => &[],
                };
                if parts.len() > MAX_PARTS {
                    return Err(format!("A merge can use at most {MAX_PARTS} items."));
                }
                let mut names =
                    std::iter::once(action.item()).chain(parts.iter().map(|p| p.item.as_str()));
                if names.clone().any(|s| s.len() > MAX_FIELD_BYTES) {
                    return Err(format!(
                        "A quest line name can use at most {MAX_FIELD_BYTES} bytes."
                    ));
                }
                bytes += names
                    .try_fold(0, |sum: usize, s| sum.checked_add(s.len()))
                    .unwrap_or(usize::MAX / 2);
            }
            let clicks = if line.click != 0 { CLICK_COMMANDS } else { 0 };
            let slots = LINE_COMMANDS + line.monsters.len() + clicks + if line.until.is_some() { 5 } else { 0 };
            commands += slots;
            if commands > MAX_COMMANDS {
                return Err(format!(
                    "The quest chain would exceed {MAX_COMMANDS} commands."
                ));
            }
            let shared = fields.into_iter().map(String::len).sum::<usize>();
            let first = line.monsters.first().map_or(0, String::len);
            // Count the shared fields in both the command and its progress entry.
            // The extra map covers arrival verification and the extra item covers pickup.
            bytes += slots * (SLOT_BYTES + LABEL_AND_NUMBER_BYTES + 2 * shared + first)
                + line.map.len()
                + line.item.len()
                + line.monsters.iter().map(String::len).sum::<usize>();
            if bytes > MAX_EXPANDED_BYTES {
                return Err(
                    "The quest chain would use too much memory. Split it into smaller chains."
                        .into(),
                );
            }
        }
        Ok(())
    }
}

/// The engine steps for a chain and the plan that ties them to its lines.
#[derive(Clone, Debug)]
pub struct CompiledChain {
    pub config: BotConfig,
    pub plan: RunPlan,
    /// The chain file's approval key (see [`QuestChain::source_sha256`]).
    pub source_sha256: Option<String>,
}

impl CompiledChain {
    /// The same `.gbot` text the steps would be as a file.
    pub fn to_gbot_json(&self) -> String {
        self.config.to_hash_json().unwrap_or_default()
    }
}

pub(crate) const FARM_LABEL: &str = "bq-farm";
pub(crate) const PASS_VAR: &str = "bq-pass";
/// Clicks made on the current click line.
pub(crate) const CLICK_VAR: &str = "bq-clicks";

/// Commands one click line adds: stand, counter, label, check, leave, click, count, compare, back,
/// label and the last check.
const CLICK_COMMANDS: usize = 11;

fn check_line(s: &ChainStep, section: &str, n: usize) -> Result<(), String> {
    let at = format!("{section} line {n}");
    if s.quest < 0 {
        return Err(format!("{at}: the quest ID must be a positive number."));
    }
    if let Some(action) = &s.action {
        return check_action(s, action, &at);
    }
    if s.rank > MAX_RANK {
        return Err(format!("{at}: a rank is between 1 and {MAX_RANK}."));
    }
    if s.rank > 0 && (s.quest != 0 || s.monsters.is_empty() || !s.item.trim().is_empty()) {
        return Err(format!(
            "{at}: a rank goes on a hunt line with a monster, no quest and no item."
        ));
    }
    if s.map.trim().is_empty() {
        return Err(format!("{at}: the map is missing."));
    }
    if s.map.contains(char::is_whitespace) {
        return Err(format!("{at}: a map name has no spaces (\"{}\").", s.map.trim()));
    }
    if s.map.contains('%') || s.map.chars().any(char::is_control) {
        return Err(format!("{at}: a map name cannot contain '%' or control characters."));
    }
    if s.cell.trim().is_empty() || s.pad.trim().is_empty() {
        return Err(format!("{at}: the cell and pad cannot be empty."));
    }
    if s.cell.contains('%')
        || s.cell.chars().any(char::is_control)
        || s.pad.contains('%')
        || s.pad.chars().any(char::is_control)
    {
        return Err(format!("{at}: cell and pad cannot contain '%' or control characters."));
    }
    if s.monsters.iter().any(|m| m.trim().is_empty()) {
        return Err(format!("{at}: a monster name is empty."));
    }
    if s.click != 0 {
        return check_click(s, &at);
    }
    if !s.item.trim().is_empty() && s.monsters.is_empty() {
        return Err(format!("{at}: name the monster that drops {}.", s.item.trim()));
    }
    if s.item.contains(',') {
        return Err(format!("{at}: one item per line; put a second item on its own line."));
    }
    if s.count == 0 || s.count > MAX_COUNT {
        return Err(format!("{at}: the count must be between 1 and {MAX_COUNT}."));
    }
    if s.quest == 0 && s.monsters.is_empty() {
        return Err(format!("{at}: a line with no quest needs a monster to hunt."));
    }
    if s.quest == 0 && s.reward != 0 {
        return Err(format!("{at}: a reward needs a quest."));
    }
    Ok(())
}

/// The part of a line's checks that only a click line has. Its map, cell and pad are checked.
fn check_click(s: &ChainStep, at: &str) -> Result<(), String> {
    if s.click < 0 {
        return Err(format!("{at}: the click ID must be a positive number."));
    }
    if !s.monsters.is_empty() {
        return Err(format!(
            "{at}: a line clicks a map item or hunts a monster; put the hunt on its own line."
        ));
    }
    let item = s.item.trim();
    if item.is_empty() {
        return Err(format!("{at}: name the item that click {} gives.", s.click));
    }
    if item.contains(',') {
        return Err(format!("{at}: one item per line; put a second item on its own line."));
    }
    if s.count == 0 || s.count > MAX_CLICK_COUNT {
        return Err(format!(
            "{at}: the count on a click line must be between 1 and {MAX_CLICK_COUNT}."
        ));
    }
    if s.quest == 0 && s.reward != 0 {
        return Err(format!("{at}: a reward needs a quest."));
    }
    Ok(())
}

fn check_action(s: &ChainStep, action: &ChainAction, at: &str) -> Result<(), String> {
    if s.quest != 0
        || !s.monsters.is_empty()
        || !s.item.is_empty()
        || s.count != 1
        || s.temp
        || s.click != 0
        || s.reward != 0
        || s.rank != 0
    {
        return Err(format!(
            "{at}: an action line has only the action and the map it happens in."
        ));
    }
    if s.map.contains(char::is_whitespace) {
        return Err(format!(
            "{at}: a map name has no spaces (\"{}\").",
            s.map.trim()
        ));
    }
    if s.cell.trim().is_empty() || s.pad.trim().is_empty() {
        return Err(format!("{at}: the cell and pad cannot be empty."));
    }
    if matches!(action, ChainAction::RankAgain { .. }) {
        return Err(format!("{at}: write \"rank\" on a hunt line instead."));
    }
    if action.is_internal() {
        return Err(format!(
            "{at}: this action is not one a chain can write. For a map item, use a \"click\" line."
        ));
    }
    if action.item().trim().is_empty() {
        return Err(format!("{at}: the item is missing."));
    }
    let in_range = |n: u32| (1..=MAX_COUNT).contains(&n);
    let counts_ok = match action {
        ChainAction::Buy { count, .. } => in_range(*count),
        ChainAction::Merge { count, eats, .. } => {
            if eats.is_empty() || eats.iter().any(|p| p.item.trim().is_empty()) {
                return Err(format!("{at}: a merge names every item it uses up."));
            }
            in_range(*count) && eats.iter().all(|p| in_range(p.count))
        }
        ChainAction::BankIn { count, .. } | ChainAction::BankOut { count, .. } => {
            count.is_none_or(in_range)
        }
        ChainAction::Wear { .. }
        | ChainAction::RankAgain { .. }
        | ChainAction::Need { .. }
        | ChainAction::Click { .. }
        | ChainAction::Stand { .. } => true,
    };
    if !counts_ok {
        return Err(format!(
            "{at}: the count must be between 1 and {MAX_COUNT}."
        ));
    }
    if let Some(shop) = action.shop() {
        if shop <= 0 {
            return Err(format!("{at}: the shop ID must be a positive number."));
        }
        if s.map.trim().is_empty() {
            return Err(format!("{at}: name the map the shop is opened from."));
        }
    }
    Ok(())
}

/// Within lines that share a quest, a line that only hunts (no item) runs until the quest is
/// ready, so it must come last or the lines after it would never run.
fn check_groups(lines: &[ChainStep], section: &str) -> Result<(), String> {
    for g in groups(lines) {
        let last = g.end - 1;
        for i in g.clone() {
            let s = &lines[i];
            if let Some(target) = &s.until {
                if section != "Farm" || i != g.start || s.action.is_some() || s.rank > 0
                    || (s.quest == 0 && (!s.item.is_empty() || s.monsters.is_empty()))
                {
                    return Err("Put a target on the first hunt of a farm goal.".into());
                }
                target.check()?;
            }
            if s.quest > 0 && s.item.trim().is_empty() && !s.monsters.is_empty() && i != last {
                return Err(format!(
                    "{section} line {}: a line that hunts with no item runs until quest {} is ready, so it must be the last line of that quest.",
                    i + 1,
                    s.quest
                ));
            }
        }
        let rewards: Vec<i32> = g.clone().map(|i| lines[i].reward).filter(|r| *r != 0).collect();
        if rewards.len() > 1 && rewards.windows(2).any(|w| w[0] != w[1]) {
            return Err(format!(
                "{section} line {}: quest {} names two different rewards.",
                g.start + 1,
                lines[g.start].quest
            ));
        }
    }
    Ok(())
}

/// Runs of consecutive lines with the same quest ID (a line with no quest stands alone).
fn groups(lines: &[ChainStep]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let mut j = i + 1;
        if lines[i].quest > 0 {
            while j < lines.len() && lines[j].quest == lines[i].quest {
                j += 1;
            }
        }
        out.push(i..j);
        i = j;
    }
    out
}

#[derive(Default)]
struct Builder {
    commands: Vec<BotCommand>,
    entries: Vec<Option<PlanEntry>>,
    pass_start: Option<usize>,
}

impl Builder {
    fn push(&mut self, cmd: BotCommand) {
        self.commands.push(cmd);
        self.entries.push(None);
    }

    fn push_for(&mut self, cmd: BotCommand, entry: PlanEntry) {
        self.commands.push(cmd);
        self.entries.push(Some(entry));
    }

    /// Clicks the line's map item until the wanted number is there, or the tries run out.
    /// The item is looked for before each click, so a line that is already done clicks nothing.
    fn click(&mut self, s: &ChainStep, label: &str, entry: &PlanEntry) {
        let again = format!("{label}-click");
        let have = format!("{label}-have");
        let count_clicks = |value, op| BotCommand::Int {
            name: CLICK_VAR.into(),
            value,
            op,
        };
        for cmd in [
            // The join does not look at the pads: a room without this one gets the player onto
            // a pad it has.
            BotCommand::ChainAct {
                action: ChainAction::Stand {
                    cell: s.cell.trim().to_string(),
                    pad: s.pad.trim().to_string(),
                },
            },
            count_clicks(0, IntOp::Set),
            BotCommand::Label { name: again.clone() },
            BotCommand::Statement {
                kind: if s.temp { StatementKind::InTemp } else { StatementKind::InInventory },
                value1: s.item.trim().to_string(),
                value2: s.count.to_string(),
            },
            BotCommand::GotoLabel { name: have.clone() },
            // Waits for the game's answer, so a slow one does not cost another click.
            BotCommand::ChainAct {
                action: ChainAction::Click {
                    id: s.click,
                    item: s.item.trim().to_string(),
                    temp: s.temp,
                },
            },
            count_clicks(1, IntOp::Add),
            BotCommand::Statement {
                kind: StatementKind::IntLessThan,
                value1: CLICK_VAR.into(),
                value2: (s.count + SPARE_CLICKS).to_string(),
            },
            BotCommand::GotoLabel { name: again },
            BotCommand::Label { name: have },
            // Out of tries or done: the run goes on only when the item really arrived.
            BotCommand::ChainAct {
                action: ChainAction::Need {
                    item: s.item.trim().to_string(),
                    count: s.count,
                    temp: s.temp,
                    map: s.map.trim().to_string(),
                },
            },
        ] {
            self.push_for(cmd, entry.clone());
        }
    }

    fn section(&mut self, section: Section, lines: &[ChainStep], skip_done: bool) {
        let tag = match section {
            Section::Story => "story",
            Section::Farm => "farm",
        };
        for g in groups(lines) {
            let first = &lines[g.start];
            let quest = first.quest;
            let done_label = format!("bq-{tag}-{}-done", g.start + 1);
            let entry_for = |i: usize, verify: Option<Verify>| {
                let s = &lines[i];
                PlanEntry {
                    section,
                    line: i + 1,
                    quest: s.quest,
                    map: s.map.trim().to_string(),
                    cell: s.cell.trim().to_string(),
                    pad: s.pad.trim().to_string(),
                    monster: s.monsters.first().map(|m| m.trim().to_string()).unwrap_or_default(),
                    item: s.item.trim().to_string(),
                    count: s.count,
                    temp: s.temp,
                    verify,
                }
            };
            let repeat = format!("bq-{tag}-{}-target", g.start + 1);
            if let Some(target) = &first.until {
                let entry = entry_for(g.start, None);
                self.push_for(BotCommand::Label { name: repeat.clone() }, entry.clone());
                self.push_for(target.check().expect("checked by check_groups"), entry.clone());
                self.push_for(BotCommand::GotoLabel { name: done_label.clone() }, entry);
            }
            if skip_done && quest > 0 {
                self.push_for(
                    BotCommand::Statement {
                        kind: StatementKind::QuestCompletedOnce,
                        value1: quest.to_string(),
                        value2: String::new(),
                    },
                    entry_for(g.start, None),
                );
                self.push_for(
                    BotCommand::GotoLabel {
                        name: done_label.clone(),
                    },
                    entry_for(g.start, None),
                );
            }
            for i in g.clone() {
                let s = &lines[i];
                let map = s.map.trim().to_string();
                let base = map.split('-').next().unwrap_or(&map).to_string();
                if !map.is_empty() {
                    self.push_for(
                        BotCommand::Join {
                            map,
                            cell: s.cell.trim().to_string(),
                            pad: s.pad.trim().to_string(),
                        },
                        entry_for(i, Some(Verify::Arrived(base))),
                    );
                }
                if let Some(action) = &s.action {
                    self.push_for(
                        BotCommand::ChainAct {
                            action: action.clone(),
                        },
                        entry_for(i, None),
                    );
                    continue;
                }
                if i == g.start && quest > 0 {
                    self.push_for(
                        BotCommand::AcceptQuest { quest_id: quest },
                        entry_for(i, Some(Verify::Accepted(quest))),
                    );
                }
                let item = s.item.trim();
                if s.click != 0 {
                    self.click(s, &format!("bq-{tag}-{}", i + 1), &entry_for(i, None));
                } else if !item.is_empty() {
                    for m in &s.monsters {
                        self.push_for(
                            BotCommand::KillFor {
                                monster: m.trim().to_string(),
                                item_name: item.to_string(),
                                quantity: s.count.to_string(),
                                is_temp: s.temp,
                                hunt: true,
                                quest_id: 0,
                            },
                            entry_for(i, None),
                        );
                    }
                } else if quest > 0 && !s.monsters.is_empty() {
                    // Hunt until the quest can be turned in (kill objectives).
                    let loop_label = format!("bq-{tag}-{}-hunt", i + 1);
                    self.push_for(
                        BotCommand::Label {
                            name: loop_label.clone(),
                        },
                        entry_for(i, None),
                    );
                    for m in &s.monsters {
                        self.push_for(
                            BotCommand::Kill {
                                monster: m.trim().to_string(),
                                hunt: true,
                            },
                            entry_for(i, None),
                        );
                    }
                    self.push_for(
                        BotCommand::Statement {
                            kind: StatementKind::QuestNotCompleted,
                            value1: quest.to_string(),
                            value2: String::new(),
                        },
                        entry_for(i, None),
                    );
                    self.push_for(BotCommand::GotoLabel { name: loop_label }, entry_for(i, None));
                } else {
                    let again = format!("bq-{tag}-{}-rank", i + 1);
                    if s.rank > 0 {
                        self.push_for(
                            BotCommand::Label {
                                name: again.clone(),
                            },
                            entry_for(i, None),
                        );
                    }
                    for m in &s.monsters {
                        self.push_for(
                            BotCommand::Kill {
                                monster: m.trim().to_string(),
                                hunt: true,
                            },
                            entry_for(i, None),
                        );
                    }
                    if s.rank > 0 {
                        let action = ChainAction::RankAgain {
                            rank: s.rank,
                            label: again,
                        };
                        self.push_for(BotCommand::ChainAct { action }, entry_for(i, None));
                    }
                }
                if i == g.end - 1 && quest > 0 {
                    let reward = g.clone().map(|k| lines[k].reward).find(|r| *r != 0).unwrap_or(0);
                    self.push_for(
                        BotCommand::CompleteQuest {
                            quest_id: quest,
                            item_id: reward,
                            qty: 1,
                        },
                        entry_for(i, Some(Verify::TurnedIn(quest))),
                    );
                }
            }
            if first.until.is_some() {
                self.push_for(BotCommand::GotoLabel { name: repeat }, entry_for(g.end - 1, None));
            }
            if first.until.is_some() || (skip_done && quest > 0) {
                self.push_for(BotCommand::Label { name: done_label }, entry_for(g.end - 1, None));
            }
        }
    }
}

/// The key a quest chain's exact text is approved under.
fn approval_key(raw: &str) -> String {
    ScriptFormat::Chain.approval_key(&crate::script_library::sha256_hex(raw.as_bytes()))
}

/// Whether the text says it is a quest chain, valid or not.
pub fn says_it_is_a_chain(raw: &str) -> bool {
    #[derive(Deserialize)]
    struct Head {
        format: Option<serde_json::Value>,
    }
    serde_json::from_str::<Head>(raw.trim_start_matches('\u{feff}'))
        .is_ok_and(|head| head.format.is_some_and(|f| f == CHAIN_FORMAT))
}

/// Preview and risk flags for chain text, the same way a `.gbot` is checked.
pub fn analyze_chain_text(raw: &str) -> ScriptReport {
    match QuestChain::parse(raw).and_then(|c| c.compile()) {
        Ok(compiled) => match risk::analyze_config(&compiled.config, None) {
            Ok(mut report) => {
                report.approval_key = approval_key(raw);
                report
            }
            Err(e) => ScriptReport {
                parse_error: Some(format!("BeastQuest cannot read this quest chain: {e}")),
                ..ScriptReport::default()
            },
        },
        Err(e) => ScriptReport {
            parse_error: Some(e),
            ..ScriptReport::default()
        },
    }
}

/// A file name for a new chain in `My scripts`: letters, digits, spaces, dashes and underscores.
pub fn safe_file_stem(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        "quest chain".into()
    } else {
        cleaned.chars().take(80).collect()
    }
}

#[cfg(test)]
mod tests;
