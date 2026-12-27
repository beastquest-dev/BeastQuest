//! The item index: what each community C# script gets, uses or asks for, by item name, stored
//! beside the library's `index.json` as [`ITEM_INDEX_FILE`] (format [`ITEM_INDEX_VERSION`]) with
//! a CSV export, [`ITEM_INDEX_CSV`]. It holds names and ids only (items, maps, monsters, quest
//! and shop ids, includes, fixed quantities), never script text. It is made from scripts that
//! carry no licence, so it is built on the computer that has the library and never shipped in
//! the app.
//!
//! Two passes build it, and neither runs a script:
//! - [`lexical`], in this crate: reads each script as tokens. [`refresh`] runs it after a library
//!   update, and [`ensure`] (from [`Library::load`]) when the library has no item index yet or
//!   one older than its `index.json` (an import or first-run download that could not build it).
//!   No .NET needed.
//! - The C# helper's `--index` mode (Roslyn), which `scripts/import-script-library.ts` runs when
//!   .NET is installed: it also follows calls one hop into included helpers. [`refresh`] keeps
//!   its rows for every file that has not changed.
//!
//! Search reads the index once, at library load; a search never reads or builds it. Rows join
//! library entries by the file's SHA-256. A row whose file has changed since it was built is
//! found by path instead and marked stale ([`EntryFacts::stale`]) until the index is rebuilt.
//!
//! Everything read here came from community scripts and is data: names are plain text without
//! control or invisible format characters, capped at [`MAX_NAME_CHARS`], and lists are capped.

pub mod lexical;
mod runs;

use super::data::RefData;
use crate::home_path::HomeDisplay;
use super::{IndexEntry, Library, ScriptFormat, csv_cell, files, sha256_hex};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The only item index format this build reads.
pub const ITEM_INDEX_VERSION: u32 = 1;
/// The index, beside the library's `index.json`.
pub const ITEM_INDEX_FILE: &str = "item-index.json";
/// Its CSV export (file, sha256, item, via, helper), for reading in a spreadsheet. Every cell
/// goes through [`csv_cell`], so a name is never read as a formula.
pub const ITEM_INDEX_CSV: &str = "item-index.csv";
/// The C# scripts folder inside the library, as the importer and library updates lay it out.
pub const SKUA_SCRIPTS_DIR: &str = "skua-cs/auqw__Scripts";
/// Longest name kept from the index (items, maps, monsters, helpers).
pub const MAX_NAME_CHARS: usize = lexical::MAX_NAME_CHARS;
/// The generator name the lexical pass writes.
pub const LEXICAL_GENERATOR: &str = "BeastQuest lexical pass";
/// The whole library's index is about 11 MB; anything far larger is refused.
const MAX_INDEX_BYTES: u64 = 128 * 1024 * 1024;
/// Caps per script, well above the largest real script (about 1,800 items through its helpers).
const MAX_ITEMS_PER_SCRIPT: usize = 5_000;
const MAX_LIST: usize = 5_000;
/// Most C# files one build reads, so a huge folder cannot stall a load.
const MAX_FILES: usize = 20_000;
const MAX_PATH_BYTES: usize = 512;
const MAX_INDEX_FACTS: usize = 500_000;
const MAX_EXPORT_BYTES: usize = MAX_INDEX_BYTES as usize;

/// How a script was seen to touch an item. Read from the index's snake_case names; a name this
/// build does not know reads as [`Via::Other`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    /// Passed as the item of a hunt call.
    Hunt,
    /// Passed as the item of a kill call.
    Kill,
    /// Added to the drops to pick up.
    Drop,
    /// Bought from a shop.
    Buy,
    /// The goal a farm logs (`FarmingLogger`).
    Goal,
    /// A reward of a quest the script accepts or completes (named through the quest table).
    QuestReward,
    /// A merge-shop choice the script offers as an option.
    MergeOption,
    /// Sold by a merge shop the script buys from (named through the shop table).
    MergeShop,
    /// Checked for in the inventory.
    Inventory,
    /// Moved between bank and inventory.
    Bank,
    /// Sold.
    Sell,
    /// Equipped.
    Equip,
    /// Named in another call.
    #[serde(other)]
    Other,
}

impl Via {
    /// Ways a script gets the item, as opposed to checking, moving or spending it.
    pub fn gets(self) -> bool {
        matches!(
            self,
            Self::Hunt
                | Self::Kill
                | Self::Drop
                | Self::Buy
                | Self::Goal
                | Self::QuestReward
                | Self::MergeOption
                | Self::MergeShop
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hunt => "hunted",
            Self::Kill => "killed for",
            Self::Drop => "picked up",
            Self::Buy => "bought",
            Self::Goal => "farm goal",
            Self::QuestReward => "quest reward",
            Self::MergeOption => "merge choice",
            Self::MergeShop => "merge shop",
            Self::Inventory => "inventory check",
            Self::Bank => "bank",
            Self::Sell => "sold",
            Self::Equip => "equipped",
            Self::Other => "named",
        }
    }

    /// The index's snake_case name.
    pub fn name(self) -> &'static str {
        self.way().name()
    }

    fn way(self) -> lexical::Way {
        use lexical::Way as W;
        match self {
            Self::Hunt => W::Hunt,
            Self::Kill => W::Kill,
            Self::Drop => W::Drop,
            Self::Buy => W::Buy,
            Self::Goal => W::Goal,
            Self::QuestReward => W::QuestReward,
            Self::MergeOption => W::MergeOption,
            Self::MergeShop => W::MergeShop,
            Self::Inventory => W::Inventory,
            Self::Bank => W::Bank,
            Self::Sell => W::Sell,
            Self::Equip => W::Equip,
            Self::Other => W::Other,
        }
    }

    fn of_way(w: lexical::Way) -> Self {
        use lexical::Way as W;
        match w {
            W::Hunt => Self::Hunt,
            W::Kill => Self::Kill,
            W::Drop => Self::Drop,
            W::Buy => Self::Buy,
            W::Goal => Self::Goal,
            W::QuestReward => Self::QuestReward,
            W::MergeOption => Self::MergeOption,
            W::MergeShop => Self::MergeShop,
            W::Inventory => Self::Inventory,
            W::Bank => Self::Bank,
            W::Sell => Self::Sell,
            W::Equip => Self::Equip,
            W::Other => Self::Other,
        }
    }
}

/// One item a script names, and how.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemFact {
    pub name: String,
    #[serde(default)]
    pub via: Vec<Via>,
    /// `None` when the script names the item in its own file; otherwise the included helper
    /// method (`Type.Method`) the one-hop pass found it in.
    #[serde(default)]
    pub helper: Option<String>,
}

impl ItemFact {
    pub fn gets(&self) -> bool {
        self.via.iter().any(|v| v.gets())
    }

    /// The script's own farm goal (`FarmingLogger`) for this item.
    pub fn is_goal(&self) -> bool {
        self.via.contains(&Via::Goal)
    }

    pub fn direct(&self) -> bool {
        self.helper.is_none()
    }

    /// "farm goal, quest reward", the ways it was found, in index order.
    pub fn via_text(&self) -> String {
        let labels: Vec<&str> = self.via.iter().map(|v| v.label()).collect();
        labels.join(", ")
    }
}

/// Where a fixed quantity came from. Only exact values reach the index; a value that depends on
/// a condition or on anything not static is left unknown by the indexer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuantityFrom {
    /// Written in the call.
    Literal,
    /// A constant or a declared value nothing assigns again.
    Constant,
    /// A parameter's default value, used because the caller gave none.
    Default,
    #[serde(other)]
    Other,
}

/// A fixed quantity a script asks of one item, and where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuantityFact {
    pub item: String,
    pub qty: u64,
    pub from: QuantityFrom,
    /// `Type.Method` the call is in.
    #[serde(rename = "where")]
    pub at: String,
    #[serde(default)]
    pub line: u32,
}

/// What the index knows about one runnable C# script.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptFacts {
    /// Path under the scripts folder, with `/`.
    pub file: String,
    pub sha256: String,
    #[serde(default)]
    pub class: Option<String>,
    #[serde(default)]
    pub items: Vec<ItemFact>,
    #[serde(default)]
    pub maps: Vec<String>,
    #[serde(default)]
    pub monsters: Vec<String>,
    #[serde(default)]
    pub quests: Vec<i64>,
    #[serde(default)]
    pub shops: Vec<i64>,
    #[serde(default)]
    pub merge_shops: Vec<i64>,
    #[serde(default)]
    pub includes: Vec<String>,
    /// Quests run through the included story file, worked out again by every build.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub story_quests: Vec<i64>,
    #[serde(default)]
    pub quantities: Vec<QuantityFact>,
    /// Arguments in an item, quantity, map, monster, quest or shop place whose value is not
    /// static. They are counted, never guessed.
    #[serde(default)]
    pub unknown: u32,
    /// Parts that could not be read (included files, or the script itself), so facts may be
    /// missing. Such a row is read again by the next build.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub incomplete: u32,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde hands the field by reference
fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Coverage of one index build, as the indexer counted it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IndexCounts {
    pub files: u64,
    pub runnable: u64,
    pub indexed: u64,
    pub failed: u64,
    /// Scripts that name at least one item in their own file.
    pub with_item_direct: u64,
    /// The same, counting items found through included helpers too.
    pub with_item: u64,
    pub with_quantity: u64,
    pub unknown_values: u64,
    /// Scripts whose row is missing facts because a part of them could not be read.
    pub incomplete: u64,
}


/// Which reference tables named quest rewards, item ids and merge shop stock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TablesUsed {
    pub quests: bool,
    pub items: bool,
    pub shops: bool,
}

impl TablesUsed {
    /// Whether every table `other` had, this had too.
    fn covers(self, other: Self) -> bool {
        (self.quests || !other.quests) && (self.items || !other.items) && (self.shops || !other.shops)
    }
}

/// A loaded item index.
#[derive(Clone, Debug, Default)]
pub struct ItemIndex {
    pub generated: String,
    pub generator: String,
    /// The scripts folder's own name (never a path from the computer that built it).
    pub scripts_root: String,
    pub tables: TablesUsed,
    pub counts: IndexCounts,
    pub scripts: Vec<ScriptFacts>,
    by_sha: HashMap<String, usize>,
    by_file: HashMap<String, usize>,
    over_budget: bool,
    /// Written by a build that records `story_quests`. Without it, empty lists mean nothing.
    has_story_quests: bool,
}

/// A library entry's row in the item index.
#[derive(Clone, Copy, Debug)]
pub struct EntryFacts<'a> {
    pub facts: &'a ScriptFacts,
    /// The entry's file changed since this row was built: the row is kept, marked, until the
    /// index is built again. Its quantities are never warned about.
    pub stale: bool,
}

/// How many of the library's C# scripts the index has facts for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// C# entries in the library.
    pub skua_entries: usize,
    /// Those the index has current facts for (same SHA-256).
    pub joined: usize,
    /// Those whose row is from an older copy of the file.
    pub stale: usize,
}

impl Coverage {
    /// C# entries with no row at all: not runnable, or new since the index was built.
    pub fn missing(&self) -> usize {
        self.skua_entries - self.joined - self.stale
    }
}

/// Plain text: whitespace, control and invisible format characters (bidirectional overrides,
/// zero-width characters) fold into single spaces, at most `max` characters.
pub fn plain_name(raw: &str, max: usize) -> String {
    lexical::plain(raw, max)
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_safe_file(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path.split('/').all(|part| !part.is_empty() && part != ".." && part != ".")
}

fn plain_list(list: &mut Vec<String>) {
    list.truncate(MAX_LIST);
    for s in list.iter_mut() {
        *s = plain_name(s, MAX_NAME_CHARS);
    }
    list.retain(|s| !s.is_empty());
}

impl ScriptFacts {
    /// Makes every string plain and capped and drops what is unusable. False when the script
    /// itself is unusable (bad hash or path).
    fn sanitize(&mut self) -> bool {
        if !is_sha256(&self.sha256) || !is_safe_file(&self.file) || self.file.len() > MAX_PATH_BYTES {
            return false;
        }
        self.class = self
            .class
            .as_deref()
            .map(|c| plain_name(c, MAX_NAME_CHARS))
            .filter(|c| !c.is_empty());
        self.items.truncate(MAX_ITEMS_PER_SCRIPT);
        for item in &mut self.items {
            item.name = plain_name(&item.name, MAX_NAME_CHARS);
            item.via.truncate(16);
            item.helper = item
                .helper
                .as_deref()
                .map(|h| plain_name(h, MAX_NAME_CHARS))
                .filter(|h| !h.is_empty());
        }
        self.items.retain(|i| !i.name.is_empty());
        plain_list(&mut self.maps);
        plain_list(&mut self.monsters);
        plain_list(&mut self.includes);
        self.quests.truncate(MAX_LIST);
        self.shops.truncate(MAX_LIST);
        self.merge_shops.truncate(MAX_LIST);
        self.quantities.truncate(MAX_LIST);
        for q in &mut self.quantities {
            q.item = plain_name(&q.item, MAX_NAME_CHARS);
            q.at = plain_name(&q.at, MAX_NAME_CHARS);
        }
        self.quantities.retain(|q| !q.item.is_empty() && q.qty > 0);
        true
    }

    /// The fact for `name` (any case).
    pub fn item(&self, name: &str) -> Option<&ItemFact> {
        self.items.iter().find(|i| i.name.eq_ignore_ascii_case(name))
    }

    /// A row from what the lexical pass read in one file.
    fn from_lexical(file: String, sha256: String, f: lexical::LexFacts) -> Self {
        Self {
            file,
            sha256,
            class: f.class,
            items: f
                .items
                .into_iter()
                .map(|i| ItemFact { name: i.name, via: i.ways.into_iter().map(Via::of_way).collect(), helper: None })
                .collect(),
            maps: f.maps,
            monsters: f.monsters,
            quests: f.quests,
            shops: f.shops,
            merge_shops: f.merge_shops,
            includes: f.includes,
            story_quests: Vec::new(),
            quantities: f
                .quantities
                .into_iter()
                .filter_map(|q| {
                    let from = match q.from {
                        lexical::ValueFrom::Literal => QuantityFrom::Literal,
                        lexical::ValueFrom::Default => QuantityFrom::Default,
                        lexical::ValueFrom::Constant => QuantityFrom::Constant,
                        lexical::ValueFrom::Branch => return None,
                    };
                    Some(QuantityFact { item: q.item, qty: q.qty, from, at: q.at, line: q.line })
                })
                .collect(),
            unknown: f.unknown,
            incomplete: f.incomplete,
        }
    }
}

/// The reference tables, as the lexical pass asks for them.
struct DataTables<'a> {
    data: &'a RefData,
    names: HashMap<i64, String>,
}

impl<'a> DataTables<'a> {
    fn new(data: &'a RefData) -> Self {
        let mut names = HashMap::with_capacity(data.items.len());
        for row in &data.items {
            names.entry(row.id).or_insert_with(|| row.name.trim().to_string());
        }
        Self { data, names }
    }
}

impl lexical::Tables for DataTables<'_> {
    fn quest_rewards(&self, quest: i64) -> Vec<String> {
        i32::try_from(quest)
            .ok()
            .and_then(|q| self.data.quest(q))
            .map(|q| q.rewards.iter().map(|r| r.name.clone()).collect())
            .unwrap_or_default()
    }

    fn item_name(&self, item: i64) -> Option<String> {
        self.names.get(&item).cloned()
    }

    fn shop_items(&self, shop: i64) -> Vec<String> {
        i32::try_from(shop)
            .ok()
            .and_then(|s| self.data.shop(s))
            .map(|s| s.items_seen.clone())
            .unwrap_or_default()
    }
}

/// The file as written.
#[derive(Serialize)]
struct Written<'a> {
    version: u32,
    has_story_quests: bool,
    generator: &'a str,
    generated: &'a str,
    scripts_root: &'a str,
    tables: TablesUsed,
    counts: IndexCounts,
    scripts: &'a [ScriptFacts],
}

impl ItemIndex {
    /// Parses `item-index.json` text. Pure, so it is testable without a file.
    pub fn parse(raw: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct VersionOnly {
            version: u32,
        }
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            has_story_quests: bool,
            #[serde(default)]
            generated: String,
            #[serde(default)]
            generator: String,
            #[serde(default)]
            scripts_root: String,
            #[serde(default)]
            tables: TablesUsed,
            #[serde(default)]
            counts: IndexCounts,
            #[serde(default)]
            scripts: Vec<ScriptFacts>,
        }
        let v: VersionOnly = serde_json::from_str(raw).map_err(|e| format!("not an item index: {e}"))?;
        if v.version != ITEM_INDEX_VERSION {
            return Err(format!(
                "item index version {}; this BeastQuest reads version {ITEM_INDEX_VERSION}",
                v.version
            ));
        }
        let raw: Raw = serde_json::from_str(raw).map_err(|e| format!("item index: {e}"))?;
        let root = plain_name(&raw.scripts_root, MAX_NAME_CHARS);
        let mut index = ItemIndex {
            generated: plain_name(&raw.generated, 40),
            generator: plain_name(&raw.generator, MAX_NAME_CHARS),
            scripts_root: if root.is_empty() || root.contains(['/', '\\']) || root == ".." { default_scripts_root() } else { root },
            tables: raw.tables,
            counts: raw.counts,
            has_story_quests: raw.has_story_quests,
            ..ItemIndex::default()
        };
        for s in raw.scripts {
            index.push(s);
        }
        Ok(index)
    }

    /// Adds a row after making it plain; unusable rows and repeated files are dropped.
    fn push(&mut self, mut s: ScriptFacts) {
        if !s.sanitize() || self.by_file.contains_key(&s.file) {
            return;
        }
        let at = self.scripts.len();
        self.by_sha.entry(s.sha256.clone()).or_insert(at);
        self.by_file.insert(s.file.clone(), at);
        self.scripts.push(s);
    }

    /// Reads `item-index.json` from `path`. `Ok(None)` when there is no such file.
    pub fn read(path: &Path) -> Result<Option<Self>, String> {
        let text = match files::read_text_limited(path, MAX_INDEX_BYTES) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", path.shown())),
        };
        Self::parse(&text).map(Some)
    }

    /// The library's item index, beside its `index.json`. `Ok(None)` when there is none: search
    /// then works by title, description and path. Nothing else is read: no index ships inside
    /// the app.
    pub fn load(library_root: &Path) -> Result<Option<Self>, String> {
        Self::read(&library_root.join(ITEM_INDEX_FILE))
    }

    /// The row for a library entry (C# scripts only). A row with the entry's SHA-256 is current;
    /// a row for the same file with other bytes comes back marked stale.
    pub fn facts_for(&self, entry: &IndexEntry) -> Option<EntryFacts<'_>> {
        if entry.format != ScriptFormat::SkuaCs {
            return None;
        }
        let file = self.file_of(entry);
        if let Some(&i) = self.by_sha.get(&entry.sha256) {
            // Copies of one file in two places share a hash; prefer the row for this path.
            let i = file.and_then(|f| self.by_file.get(f).copied()).filter(|&j| self.scripts[j].sha256 == entry.sha256).unwrap_or(i);
            return Some(EntryFacts { facts: &self.scripts[i], stale: false });
        }
        self.by_file.get(file?).map(|&i| EntryFacts { facts: &self.scripts[i], stale: true })
    }

    /// The entry's path under this index's scripts folder.
    fn file_of<'e>(&self, entry: &'e IndexEntry) -> Option<&'e str> {
        entry
            .path
            .strip_prefix("skua-cs/")?
            .strip_prefix(self.scripts_root.as_str())?
            .strip_prefix('/')
    }

    pub fn coverage(&self, lib: &Library) -> Coverage {
        let mut c = Coverage::default();
        for e in &lib.entries {
            if e.entry.format == ScriptFormat::SkuaCs {
                c.skua_entries += 1;
                match self.facts_for(&e.entry) {
                    Some(f) if f.stale => c.stale += 1,
                    Some(_) => c.joined += 1,
                    None => {}
                }
            }
        }
        c
    }

    /// Indexes the C# scripts under `scripts_root` with the lexical pass. A row of `previous`
    /// whose file has the same bytes is kept as it is (so a richer row from the C# helper stays),
    /// unless this build has reference tables that row was built without; every other runnable
    /// script is read again, and rows of files that are gone are dropped. No script is run.
    pub fn build(scripts_root: &Path, data: Option<&RefData>, previous: Option<&ItemIndex>, generated: &str) -> (Self, BuildReport) {
        Self::build_limited(scripts_root, data, previous, generated, MAX_INDEX_FACTS)
    }

    fn build_limited(
        scripts_root: &Path,
        data: Option<&RefData>,
        previous: Option<&ItemIndex>,
        generated: &str,
        mut remaining: usize,
    ) -> (Self, BuildReport) {
        let tables = data.map(DataTables::new);
        let lookup: &dyn lexical::Tables = match &tables {
            Some(t) => t,
            None => &lexical::NoTables,
        };
        let have = TablesUsed { quests: data.is_some(), items: data.is_some(), shops: data.is_some() };
        let previous = previous.filter(|p| p.tables.covers(have));
        let mut reader = lexical::Reader::new(scripts_root, lookup);
        let mut story_files = runs::StoryFiles::default();
        let mut files = reader.files();
        files.truncate(MAX_FILES);
        let mut index = ItemIndex {
            generated: plain_name(generated, 40),
            scripts_root: scripts_root
                .file_name()
                .map(|n| plain_name(&n.to_string_lossy(), MAX_NAME_CHARS))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(default_scripts_root),
            ..ItemIndex::default()
        };
        let mut report = BuildReport { tables: data.is_some(), ..BuildReport::default() };
        let mut counts = IndexCounts { files: files.len() as u64, ..IndexCounts::default() };
        for rel in &files {
            let Some(bytes) = reader.read_bytes(rel) else {
                counts.failed += 1;
                continue;
            };
            if !lexical::is_runnable(&String::from_utf8_lossy(&bytes)) {
                continue;
            }
            counts.runnable += 1;
            let sha = sha256_hex(&bytes);
            let kept = previous
                .and_then(|p| p.by_file.get(rel.as_str()).map(|&i| &p.scripts[i]))
                .filter(|row| row.sha256 == sha && row.incomplete == 0);
            let mut row = match kept {
                Some(row) => {
                    report.kept += 1;
                    row.clone()
                }
                None => {
                    report.read += 1;
                    ScriptFacts::from_lexical(rel.clone(), sha, reader.read(rel, &bytes))
                }
            };
            row.story_quests = story_files.quests(&reader, &bytes, &row.includes);
            let facts = row.items.len()
                + row.story_quests.len()
                + row.maps.len()
                + row.monsters.len()
                + row.quests.len()
                + row.shops.len()
                + row.merge_shops.len()
                + row.includes.len()
                + row.quantities.len();
            if facts > remaining {
                index.over_budget = true;
                report.note = Some("Too many facts to build the item index.".into());
                break;
            }
            remaining -= facts;
            index.push(row);
        }
        counts.indexed = index.scripts.len() as u64;
        for s in &index.scripts {
            counts.with_item_direct += u64::from(s.items.iter().any(ItemFact::direct));
            counts.with_item += u64::from(!s.items.is_empty());
            counts.with_quantity += u64::from(!s.quantities.is_empty());
            counts.unknown_values += u64::from(s.unknown);
            counts.incomplete += u64::from(s.incomplete > 0);
        }
        index.counts = counts;
        index.tables = have;
        index.has_story_quests = true;
        index.generator = match previous {
            Some(p) if report.kept > 0 && !p.generator.is_empty() && p.generator != LEXICAL_GENERATOR => {
                plain_name(&format!("{LEXICAL_GENERATOR}, keeping unchanged rows from {}", p.generator), MAX_NAME_CHARS)
            }
            _ => LEXICAL_GENERATOR.to_string(),
        };
        report.scripts = index.scripts.len();
        report.with_item = counts.with_item as usize;
        report.incomplete = counts.incomplete as usize;
        (index, report)
    }

    /// The index as `item-index.json` text.
    pub fn to_json(&self) -> String {
        self.json_bytes(MAX_EXPORT_BYTES).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default()
    }

    fn json_bytes(&self, limit: usize) -> Option<Vec<u8>> {
        use std::io::Write;
        if self.over_budget {
            return None;
        }
        let w = Written {
            version: ITEM_INDEX_VERSION,
            has_story_quests: self.has_story_quests,
            generator: &self.generator,
            generated: &self.generated,
            scripts_root: &self.scripts_root,
            tables: self.tables,
            counts: self.counts,
            scripts: &self.scripts,
        };
        let mut out = Export { bytes: Vec::new(), limit };
        serde_json::to_writer_pretty(&mut out, &w).ok()?;
        out.write_all(b"\n").ok()?;
        Some(out.bytes)
    }

    /// The CSV export: one row per script and item (file, sha256, item, via, helper).
    pub fn to_csv(&self) -> String {
        self.csv_bytes(MAX_EXPORT_BYTES).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default()
    }

    fn csv_bytes(&self, limit: usize) -> Option<Vec<u8>> {
        use std::io::Write;
        if self.over_budget {
            return None;
        }
        let mut out = Export { bytes: Vec::new(), limit };
        out.write_all(b"file,sha256,item,via,helper\r\n").ok()?;
        for s in &self.scripts {
            for item in &s.items {
                let via: Vec<&str> = item.via.iter().map(|v| v.name()).collect();
                let row = [
                    csv_cell(&s.file),
                    csv_cell(&s.sha256),
                    csv_cell(&item.name),
                    csv_cell(&via.join(";")),
                    csv_cell(item.helper.as_deref().unwrap_or("")),
                ];
                out.write_all(row.join(",").as_bytes()).ok()?;
                out.write_all(b"\r\n").ok()?;
            }
        }
        Some(out.bytes)
    }

    /// Writes `item-index.json` and `item-index.csv` into the library, each through a temporary
    /// file and a rename, so a reader never sees half a file.
    pub fn write(&self, library_root: &Path) -> Result<(), String> {
        self.write_limited(library_root, MAX_EXPORT_BYTES, MAX_EXPORT_BYTES)
    }

    fn write_limited(&self, root: &Path, json_limit: usize, csv_limit: usize) -> Result<(), String> {
        // Both exports must fit before either previous file is replaced.
        let json = self.json_bytes(json_limit).ok_or("Item index exceeds its build or JSON limit")?;
        let csv = self.csv_bytes(csv_limit).ok_or("Item index exceeds its CSV limit")?;
        for (name, bytes) in [(ITEM_INDEX_FILE, json), (ITEM_INDEX_CSV, csv)] {
            let path = root.join(name);
            files::replace_file(&path, &bytes).map_err(|e| format!("could not write {}: {e}", path.shown()))?;
        }
        Ok(())
    }
}

struct Export {
    bytes: Vec<u8>,
    limit: usize,
}

impl std::io::Write for Export {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn default_scripts_root() -> String {
    SKUA_SCRIPTS_DIR.rsplit('/').next().unwrap_or_default().to_string()
}

/// What one build did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildReport {
    /// Rows in the new index.
    pub scripts: usize,
    /// Scripts the lexical pass read this time.
    pub read: usize,
    /// Rows kept because their file did not change.
    pub kept: usize,
    /// Rows that name at least one item.
    pub with_item: usize,
    /// Rows missing facts because a part of the script could not be read.
    pub incomplete: usize,
    /// Whether the reference tables were there to name quest rewards, item ids and merge stock.
    pub tables: bool,
    /// Anything the owner should know (an old index that could not be read).
    pub note: Option<String>,
}

impl BuildReport {
    pub fn message(&self) -> String {
        let mut m = format!(
            "Item index: {} scripts, {} name an item ({} read again, {} unchanged).",
            self.scripts, self.with_item, self.read, self.kept
        );
        if self.incomplete > 0 {
            m.push_str(&format!(" {} could not be read in full and will be read again next time.", self.incomplete));
        }
        if !self.tables {
            m.push_str(" The reference tables were not found, so quest rewards and merge shop items are not named.");
        }
        if let Some(note) = &self.note {
            m.push(' ');
            m.push_str(note);
        }
        m
    }
}

/// The reference Data folder beside a library (`~/Documents/BeastQuest/Data` for the default
/// library).
pub fn data_dir_for(library_root: &Path) -> PathBuf {
    library_root.parent().map(|p| p.join("Data")).unwrap_or_else(|| PathBuf::from("Data"))
}

/// Builds or refreshes the library's item index with the lexical pass and writes it, keeping
/// the rows of unchanged files. Called after a library update, and by [`ensure`]. An index file
/// that cannot be read is replaced, and the report says so. `Ok(None)` when the library has no
/// C# scripts folder: nothing is written then.
pub fn refresh(library_root: &Path, data_dir: Option<&Path>) -> Result<Option<BuildReport>, String> {
    let previous = ItemIndex::load(library_root);
    refresh_from(library_root, data_dir, previous)
}

/// The item index with every script's story quests. One written before they were recorded is
/// built again first. `Ok(None)` when the library has no C# scripts.
pub fn with_story_quests(library_root: &Path, data_dir: &Path) -> Result<Option<ItemIndex>, String> {
    let index = ItemIndex::load(library_root)?;
    if index.as_ref().is_some_and(|index| index.has_story_quests) {
        return Ok(index);
    }
    refresh_from(library_root, Some(data_dir), Ok(index))?;
    ItemIndex::load(library_root)
}

fn refresh_from(
    library_root: &Path,
    data_dir: Option<&Path>,
    previous: Result<Option<ItemIndex>, String>,
) -> Result<Option<BuildReport>, String> {
    let scripts = library_root.join(SKUA_SCRIPTS_DIR);
    if !scripts.is_dir() {
        return Ok(None);
    }
    let data = data_dir.and_then(|d| RefData::load(d).ok());
    let (previous, note) = match previous {
        Ok(p) => (p, None),
        Err(e) => (None, Some(format!("The old item index could not be read ({e}), so every script was read again."))),
    };
    let generated = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let (index, mut report) = ItemIndex::build(&scripts, data.as_ref(), previous.as_ref(), &generated);
    index.write(library_root)?;
    report.note = note;
    Ok(Some(report))
}

/// Run at library load: builds the item index when the library has C# scripts and no item index,
/// or refreshes one older than `index.json` (an import or first-run download that could not
/// build it). An index this build cannot read (damaged, or from a newer BeastQuest) is left as
/// it is, and the error says so. `Ok(None)` when nothing was done.
pub fn ensure(library_root: &Path) -> Result<Option<BuildReport>, String> {
    let Ok(library) = std::fs::metadata(library_root.join("index.json")) else {
        return Ok(None);
    };
    let data = data_dir_for(library_root);
    match std::fs::metadata(library_root.join(ITEM_INDEX_FILE)) {
        Ok(meta) => {
            let older = matches!((meta.modified(), library.modified()), (Ok(a), Ok(b)) if a < b);
            if !older {
                return Ok(None);
            }
            let previous = ItemIndex::load(library_root).map_err(|e| {
                format!("{e}; the item index was left as it is, and search works by title and description until it is rebuilt")
            })?;
            refresh_from(library_root, Some(&data), Ok(previous))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => refresh_from(library_root, Some(&data), Ok(None)),
        Err(e) => Err(format!("could not check the item index: {e}")),
    }
}

/// A fixed quantity above what one stack of the item holds: the farm can never reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackWarning {
    pub item: String,
    pub asks: u64,
    pub max_stack: u32,
    pub from: QuantityFrom,
    /// `Type.Method` the quantity is asked in.
    pub at: String,
    pub line: u32,
}

impl StackWarning {
    pub fn message(&self) -> String {
        let kind = match self.from {
            QuantityFrom::Default => "default quantity",
            QuantityFrom::Literal => "quantity",
            QuantityFrom::Constant | QuantityFrom::Other => "fixed quantity",
        };
        let line = if self.line > 0 {
            format!(", line {}", self.line)
        } else {
            String::new()
        };
        format!(
            "Asks for {} {} ({kind} in {}{line}), but the item table says one stack holds {}. That goal can't be reached; set {} or less in the script's options if it has one.",
            self.asks, self.item, self.at, self.max_stack, self.max_stack
        )
    }
}

/// Fixed quantities in `facts` above the item's max stack in the item table. Items the table
/// does not know, or holds under one name with different or unknown stacks, are never warned
/// about.
pub fn stack_warnings(facts: &ScriptFacts, data: &RefData) -> Vec<StackWarning> {
    let mut out: Vec<StackWarning> = Vec::new();
    for q in &facts.quantities {
        let Some(max) = data.max_stack(&q.item) else {
            continue;
        };
        if q.qty <= u64::from(max) {
            continue;
        }
        if out.iter().any(|w| w.item == q.item && w.asks == q.qty && w.at == q.at) {
            continue;
        }
        out.push(StackWarning {
            item: q.item.clone(),
            asks: q.qty,
            max_stack: max,
            from: q.from,
            at: q.at.clone(),
            line: q.line,
        });
    }
    out
}

#[cfg(test)]
pub(crate) mod tests;
