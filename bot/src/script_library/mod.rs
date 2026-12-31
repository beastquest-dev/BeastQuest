//! The Scripts library: community scripts kept in `~/Documents/BeastQuest/Scripts/`, described by
//! one versioned `index.json` that `scripts/import-script-library.ts` writes.
//!
//! Layout of the library folder:
//! - `index.json` / `index.csv`: the index (format version [`INDEX_VERSION`]) and a CSV export.
//! - `gbot/<repo>/<path>`, `skua-cs/<repo>/<path>`, `lua/<repo>/<path>`: imported files. The app
//!   never writes to these.
//! - `My scripts/`: the owner's own copies, made with "Edit a copy". Found by a folder scan.
//! - `item-index.json` / `item-index.csv`: what each C# script gets and asks for, see
//!   [`item_index`]. Read once at load and used by the ranked search ([`search`]).
//!
//! The `.gbot` bots that ship inside the app ([`bundled_bots_dir`]) are always listed too, under
//! [`BUNDLED_SOURCE`], so a first run shows them with no index, no download and no import. The
//! ranked search covers them like any other entry.

pub mod category;
pub mod census;
pub mod gate;
pub mod item_index;
pub mod chain;
pub mod data;
mod dead_ends;
pub mod discovery;
pub mod files;
pub mod risk;
pub mod search;
pub mod skua;
pub mod state;
mod story_drops;
pub mod templates;
pub mod update;

pub use category::Category;

use crate::home_path::HomeDisplay;
use item_index::{EntryFacts, ItemIndex, StackWarning};
use search::{Hit, ResultLook, SearchIndex};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// The only index format this build reads.
pub const INDEX_VERSION: u32 = 1;
/// Folder inside the library for the owner's own copies.
pub const MY_SCRIPTS_DIR: &str = "My scripts";
/// Source name shown for scripts in [`MY_SCRIPTS_DIR`].
pub const MY_SCRIPTS_SOURCE: &str = "My scripts";
/// The command that builds or refreshes the library, shown when it is missing.
pub const IMPORT_COMMAND: &str = "bun scripts/import-script-library.ts";
/// Prefix of a bundled bot's `path`. It is not a folder in the library: [`Library::file_path`]
/// maps it to the app's own bots folder, and index entries that use it are refused.
pub const BUNDLED_DIR: &str = "Bundled bots";
/// Source name shown for the bots that ship inside the app.
pub const BUNDLED_SOURCE: &str = "Bundled with BeastQuest";
/// Upper bound on files read from `My scripts` at load, so a huge folder cannot stall the UI.
const MY_SCRIPTS_SCAN_LIMIT: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScriptFormat {
    #[serde(rename = "gbot")]
    Gbot,
    #[serde(rename = "skua-cs")]
    SkuaCs,
    #[serde(rename = "lua")]
    Lua,
    /// A BeastQuest quest chain (`.bqchain`), see `chain`.
    #[serde(rename = "chain")]
    Chain,
}

impl ScriptFormat {
    pub const ALL: [Self; 4] = [Self::Gbot, Self::Chain, Self::SkuaCs, Self::Lua];

    /// The key the owner's approval of a single file is stored under. Quest chains and plugins
    /// each have their own, so a yes to a file as one kind of script never covers the same bytes
    /// as another kind. Bots and C# files that use other files have their own combined keys.
    pub fn approval_key(self, file_sha256: &str) -> String {
        let kind = match self {
            Self::Gbot | Self::SkuaCs => return file_sha256.to_ascii_lowercase(),
            Self::Chain => "beastquest-chain-1",
            Self::Lua => "beastquest-plugin-1",
        };
        sha256_hex(format!("{kind}\n{}", file_sha256.to_ascii_lowercase()).as_bytes())
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gbot => ".gbot bot",
            Self::SkuaCs => "Skua C#",
            Self::Lua => "Lua plugin",
            Self::Chain => "Quest chain",
        }
    }

    /// Whether BeastQuest can run this format itself.
    pub fn runs_here(self) -> bool {
        matches!(self, Self::Gbot | Self::Chain)
    }

    /// The format a file in `My scripts` has, by extension.
    pub fn of_my_file(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "gbot" => Some(Self::Gbot),
            chain::CHAIN_EXTENSION => Some(Self::Chain),
            "cs" => Some(Self::SkuaCs),
            _ => None,
        }
    }
}

impl fmt::Display for ScriptFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceRepo {
    pub repo: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub commit: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub repo: String,
    pub path: String,
}

/// One script as written in `index.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexEntry {
    pub id: String,
    pub title: String,
    pub format: ScriptFormat,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Tags from the script's own header (Skua `tags:` line); the category rules read these.
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub source_repo: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    /// Path relative to the library folder.
    pub path: String,
    /// Path inside the source repo.
    #[serde(default)]
    pub original_path: String,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub runnable: bool,
    /// Other repos that hold a byte-identical copy.
    #[serde(default)]
    pub also_in: Vec<Location>,
    /// Commit of the source repo this file came from (its pin). Empty in older indexes; then
    /// the source's `commit` is the pin.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
}

/// A file the library keeps for the app to read, never a script: today only Skua's community
/// class rotations ([`update::SKILLS_DATA_FILE`]). It sits apart from `entries`, so it is never
/// listed, previewed or run. Its SHA-256 is kept like a script's: an update never overwrites a
/// copy whose bytes no longer match it, and the app reads only bytes the owner approved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataFile {
    /// Path relative to the library folder.
    pub path: String,
    /// Path inside the source repo.
    pub original_path: String,
    pub source_repo: String,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptIndex {
    pub version: u32,
    #[serde(default)]
    pub generated: String,
    #[serde(default)]
    pub sources: Vec<SourceRepo>,
    pub entries: Vec<IndexEntry>,
    /// Data files kept beside the scripts (see [`DataFile`]); absent in older indexes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_files: Vec<DataFile>,
}

/// A library entry ready for the UI: the index fields plus a parsed category and a lowercase
/// search text built once at load.
#[derive(Clone, Debug)]
pub struct LibraryEntry {
    pub entry: IndexEntry,
    pub category: Category,
    pub mine: bool,
    haystack: String,
}

impl LibraryEntry {
    fn new(entry: IndexEntry, mine: bool) -> Self {
        let category = Category::from_label(&entry.category).unwrap_or_else(|| {
            category::derive_category(&entry.original_path, &entry.title, &entry.keywords)
        });
        let mut haystack = String::with_capacity(128);
        for part in [&entry.title, &entry.source_repo, &entry.author, &entry.original_path] {
            haystack.push_str(part);
            haystack.push('\n');
        }
        for tag in &entry.tags {
            haystack.push_str(tag);
            haystack.push('\n');
        }
        for loc in &entry.also_in {
            haystack.push_str(&loc.repo);
            haystack.push('\n');
        }
        let haystack = haystack.to_lowercase();
        Self {
            entry,
            category,
            mine,
            haystack,
        }
    }

    /// Whether every whitespace-separated term of `query` appears in the title, tags, source,
    /// author or path. An empty query matches everything.
    pub fn matches_query(&self, terms: &[String]) -> bool {
        terms.iter().all(|t| self.haystack.contains(t.as_str()))
    }
}

#[derive(Debug)]
pub enum LoadError {
    /// No `index.json` in the library folder.
    Missing { root: PathBuf },
    /// The index exists but cannot be read or parsed.
    Unreadable { path: PathBuf, reason: String },
    /// The index was written by a newer or older importer.
    WrongVersion { found: u32 },
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { root } => write!(
                f,
                "No script library yet at {}. Build it from the project folder with: {IMPORT_COMMAND}",
                root.shown()
            ),
            Self::Unreadable { path, reason } => write!(
                f,
                "The library index {} could not be read ({reason}). Rebuild it with: {IMPORT_COMMAND}",
                path.shown()
            ),
            Self::WrongVersion { found } => write!(
                f,
                "The library index is version {found}; this BeastQuest reads version {INDEX_VERSION}. Rebuild it with: {IMPORT_COMMAND}"
            ),
        }
    }
}

impl std::error::Error for LoadError {}

/// The loaded library. Entries are sorted by title once at load.
#[derive(Debug, Default)]
pub struct Library {
    pub root: PathBuf,
    pub entries: Vec<LibraryEntry>,
    pub sources: Vec<SourceRepo>,
    pub generated: String,
    /// Index entries dropped because their path was unsafe or their id repeated.
    pub rejected: usize,
    /// The app's own bots folder, when its bots were added (see [`BUNDLED_DIR`]).
    pub bundled_root: Option<PathBuf>,
    /// The item index read at load, if the library has one. Change it with
    /// [`Library::set_item_index`] so the search keys follow.
    item_index: Option<ItemIndex>,
    /// Why the item index is missing or was not brought up to date, in plain words.
    pub item_index_note: Option<String>,
    /// Search keys built at load from the entries and the item index.
    search: SearchIndex,
}

/// What the list shows: search text plus optional category, format and favorites filters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub query: String,
    pub category: Option<Category>,
    pub format: Option<ScriptFormat>,
    pub favorites_only: bool,
}

/// `~/Documents/BeastQuest/Scripts`, or the app data folder where there is no Documents folder.
pub fn default_library_root() -> PathBuf {
    dirs::document_dir()
        .map(|d| d.join("BeastQuest"))
        .unwrap_or_else(crate::options::app_data_dir)
        .join("Scripts")
}

/// The `.gbot` bots that ship with the app: `BeastQuest.app/Contents/Resources/bots` on macOS, or
/// `bots/` next to the program elsewhere. Found from the running program's own path only, never
/// from the home folder, so it is the same on a first run as on any other.
pub fn bundled_bots_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    bundled_bots_dir_for(&exe)
}

/// [`bundled_bots_dir`] for a given program path.
pub fn bundled_bots_dir_for(exe: &Path) -> Option<PathBuf> {
    let exe_dir = exe.parent()?;
    let mut candidates = vec![exe_dir.join("bots")];
    if let Some(contents) = exe_dir.parent() {
        candidates.push(contents.join("Resources").join("bots"));
    }
    candidates.into_iter().find(|p| p.is_dir())
}

/// A path from the index must stay inside the library: relative, no `..`, no root.
fn is_safe_relative(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Parses `index.json` text. Pure, so it is testable without a library on disk.
pub fn parse_index(raw: &str) -> Result<ScriptIndex, String> {
    #[derive(Deserialize)]
    struct VersionOnly {
        version: u32,
    }
    let v: VersionOnly =
        serde_json::from_str(raw).map_err(|e| format!("not a library index: {e}"))?;
    if v.version != INDEX_VERSION {
        return Err(format!("version {}", v.version));
    }
    serde_json::from_str(raw).map_err(|e| format!("bad entry: {e}"))
}

impl Library {
    /// Reads `<root>/index.json`, scans `<root>/My scripts/` for `.gbot` files, adds the bots
    /// that ship with the app ([`bundled_bots_dir`]) and reads the item index. When the library
    /// has C# scripts and no item index, or one older than `index.json` (an import that could not
    /// build it), the item index is built first with the lexical pass, which runs no script. A
    /// search never builds or reads it.
    pub fn load(root: &Path) -> Result<Self, LoadError> {
        Self::load_from(root, bundled_bots_dir().as_deref())
    }

    /// [`Library::load`] with the bundled bots folder given. Without an index the library still
    /// loads when `My scripts` or `bundled` holds at least one bot: those are listed and
    /// searched by title, source, author, path and tags (there is no item index without one).
    pub fn load_from(root: &Path, bundled: Option<&Path>) -> Result<Self, LoadError> {
        let note = item_index::ensure(root).err();
        let mut lib = Self::read_only_from(root, bundled)?;
        lib.item_index_note = note.or(lib.item_index_note);
        Ok(lib)
    }

    /// [`Library::load`] without building the item index: reads only.
    pub fn read_only(root: &Path) -> Result<Self, LoadError> {
        Self::read_only_from(root, bundled_bots_dir().as_deref())
    }

    /// [`Library::load_from`] without building the item index: reads only.
    pub fn read_only_from(root: &Path, bundled: Option<&Path>) -> Result<Self, LoadError> {
        let index_path = root.join("index.json");
        let raw = match files::read_text_limited(&index_path, files::MAX_INDEX_BYTES) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut lib = Self {
                    root: root.to_path_buf(),
                    ..Self::default()
                };
                if let Some(dir) = bundled {
                    lib.add_bundled(dir);
                }
                lib.add_my_scripts();
                if lib.entries.is_empty() {
                    return Err(LoadError::Missing {
                        root: root.to_path_buf(),
                    });
                }
                lib.sort();
                // No index, so no item index either; the search keys still cover every entry.
                lib.set_item_index(None);
                return Ok(lib);
            }
            Err(e) => {
                return Err(LoadError::Unreadable {
                    path: index_path,
                    reason: e.to_string(),
                });
            }
        };
        let index = parse_index(&raw).map_err(|reason| {
            if let Some(found) = reason
                .strip_prefix("version ")
                .and_then(|n| n.parse::<u32>().ok())
            {
                LoadError::WrongVersion { found }
            } else {
                LoadError::Unreadable {
                    path: index_path.clone(),
                    reason,
                }
            }
        })?;
        let mut lib = Self::from_index(root, index);
        lib.add_my_scripts();
        if let Some(dir) = bundled {
            lib.add_bundled(dir);
        }
        lib.sort();
        match ItemIndex::load(root) {
            Ok(items) => lib.set_item_index(items),
            Err(e) => {
                lib.item_index_note = Some(format!("{e}. Search works by title and description until it is rebuilt."));
                lib.set_item_index(None);
            }
        }
        Ok(lib)
    }

    /// Replaces the item index and rebuilds the search keys.
    pub fn set_item_index(&mut self, items: Option<ItemIndex>) {
        self.item_index = items;
        self.search = SearchIndex::build(self, self.item_index.as_ref());
    }

    pub fn item_index(&self) -> Option<&ItemIndex> {
        self.item_index.as_ref()
    }

    /// The entries that pass `filter`, best match first, each with why it matched (see
    /// [`search`]). Reads only what was loaded.
    pub fn search(&self, filter: &Filter, favorites: &BTreeSet<String>) -> Vec<Hit> {
        self.search.search(self, filter, favorites)
    }

    /// What the item index knows about entry `index`, if anything; marked stale when the file
    /// changed since the row was built.
    pub fn facts(&self, index: usize) -> Option<EntryFacts<'_>> {
        let e = self.entries.get(index)?;
        self.item_index.as_ref()?.facts_for(&e.entry)
    }

    /// Fixed quantities entry `index` asks above the item's max stack. A stale row gives none.
    pub fn stack_warnings(&self, index: usize, data: &data::RefData) -> Vec<StackWarning> {
        match self.facts(index) {
            Some(f) if !f.stale => item_index::stack_warnings(f.facts, data),
            _ => Vec::new(),
        }
    }

    /// How entry `index` is drawn in the list: runnable here, or reference only.
    pub fn look(&self, index: usize) -> ResultLook {
        self.entries
            .get(index)
            .map(|e| ResultLook::of(&e.entry, skua::skua_runner_available()))
            .unwrap_or(ResultLook::ReferenceOnly)
    }

    /// Builds a library from a parsed index, dropping entries with unsafe paths or repeated ids.
    pub fn from_index(root: &Path, index: ScriptIndex) -> Self {
        let mut seen = HashSet::new();
        let mut rejected = 0;
        let mut entries = Vec::with_capacity(index.entries.len());
        for e in index.entries {
            if !is_safe_relative(&e.path)
                || e.path.starts_with(MY_SCRIPTS_DIR)
                || e.path.starts_with(BUNDLED_DIR)
                || !seen.insert(e.id.clone())
            {
                rejected += 1;
                continue;
            }
            entries.push(LibraryEntry::new(e, false));
        }
        let mut lib = Self {
            root: root.to_path_buf(),
            entries,
            sources: index.sources,
            generated: index.generated,
            rejected,
            ..Self::default()
        };
        lib.set_item_index(None);
        lib
    }

    fn sort(&mut self) {
        self.entries.sort_by(|a, b| {
            b.mine
                .cmp(&a.mine)
                .then_with(|| a.entry.title.to_lowercase().cmp(&b.entry.title.to_lowercase()))
                .then_with(|| a.entry.id.cmp(&b.entry.id))
        });
    }

    /// Adds every `.gbot`, `.cs`, and quest chain under `My scripts` (up to [`MY_SCRIPTS_SCAN_LIMIT`] files).
    fn add_my_scripts(&mut self) {
        let dir = self.root.join(MY_SCRIPTS_DIR);
        let mut files = Vec::new();
        collect_my_scripts(&dir, &mut files, 0);
        files.sort();
        for path in files.into_iter().take(MY_SCRIPTS_SCAN_LIMIT) {
            let Ok(bytes) = files::read_limited(&path, max_bytes(&path)) else {
                continue;
            };
            let Ok(rel) = path.strip_prefix(&self.root) else {
                continue;
            };
            let Some(rel) = listed_path(rel) else {
                continue;
            };
            let inner = rel
                .strip_prefix(MY_SCRIPTS_DIR)
                .unwrap_or(&rel)
                .trim_start_matches('/')
                .to_string();
            let format = ScriptFormat::of_my_file(&path).unwrap_or(ScriptFormat::Gbot);
            let chain_name = (format == ScriptFormat::Chain)
                .then(|| chain::QuestChain::parse(&String::from_utf8_lossy(&bytes)).ok())
                .flatten()
                .map(|c| c.name)
                .filter(|n| !n.trim().is_empty());
            let title = chain_name.unwrap_or_else(|| {
                path.file_stem()
                    .map(|s| s.to_string_lossy().replace('_', " "))
                    .unwrap_or_default()
            });
            let mut tags = vec![MY_SCRIPTS_SOURCE.to_string()];
            if format == ScriptFormat::Chain {
                tags.push("quest chain".to_string());
            } else if format == ScriptFormat::SkuaCs {
                tags.push("skua".to_string());
            }
            let entry = IndexEntry {
                id: format!("mine:{inner}"),
                title,
                format,
                category: String::new(),
                tags,
                keywords: Vec::new(),
                source_repo: MY_SCRIPTS_SOURCE.to_string(),
                author: String::new(),
                description: String::new(),
                path: rel,
                original_path: inner,
                sha256: sha256_hex(&bytes),
                size: bytes.len() as u64,
                runnable: true,
                also_in: Vec::new(),
                commit: String::new(),
            };
            self.entries.push(LibraryEntry::new(entry, true));
        }
    }

    /// Adds every `.gbot` under the app's bots folder `dir` that the index does not already
    /// hold (same sha256). Their files are only read, never written.
    fn add_bundled(&mut self, dir: &Path) {
        let mut files = Vec::new();
        collect_gbots(dir, &mut files, 0);
        files.sort();
        let known: HashSet<String> = self.entries.iter().map(|e| e.entry.sha256.clone()).collect();
        let mut added = false;
        for path in files.into_iter().take(MY_SCRIPTS_SCAN_LIMIT) {
            let Ok(bytes) = files::read_limited(&path, max_bytes(&path)) else {
                continue;
            };
            let Ok(rel) = path.strip_prefix(dir) else {
                continue;
            };
            let Some(rel) = listed_path(rel) else {
                continue;
            };
            let sha256 = sha256_hex(&bytes);
            if known.contains(&sha256) {
                continue;
            }
            let title = path
                .file_stem()
                .map(|s| s.to_string_lossy().replace('_', " "))
                .unwrap_or_default();
            let entry = IndexEntry {
                id: format!("bundled:{rel}"),
                title,
                format: ScriptFormat::Gbot,
                category: String::new(),
                tags: vec![BUNDLED_SOURCE.to_string()],
                keywords: Vec::new(),
                source_repo: BUNDLED_SOURCE.to_string(),
                author: gbot_author(&bytes),
                description: String::new(),
                path: format!("{BUNDLED_DIR}/{rel}"),
                original_path: rel,
                sha256,
                size: bytes.len() as u64,
                runnable: true,
                also_in: Vec::new(),
                commit: String::new(),
            };
            self.entries.push(LibraryEntry::new(entry, false));
            added = true;
        }
        if added {
            self.bundled_root = Some(dir.to_path_buf());
        }
    }

    /// Absolute path of an entry's file. Index paths were checked at load; a bundled bot's path
    /// points into the app's own bots folder.
    pub fn file_path(&self, entry: &IndexEntry) -> PathBuf {
        if let Some(dir) = &self.bundled_root
            && entry.id.starts_with("bundled:")
            && let Some(rest) = entry
                .path
                .strip_prefix(BUNDLED_DIR)
                .and_then(|r| r.strip_prefix('/'))
        {
            return dir.join(rest);
        }
        self.root.join(&entry.path)
    }

    /// Indices of the entries that pass `filter`: in library order with no search text, else
    /// best match first ([`Library::search`]).
    pub fn filter_indices(&self, filter: &Filter, favorites: &BTreeSet<String>) -> Vec<usize> {
        if !filter.query.trim().is_empty() {
            return self.search(filter, favorites).into_iter().map(|h| h.index).collect();
        }
        let terms: Vec<String> = filter
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                filter.category.is_none_or(|c| e.category == c)
                    && filter.format.is_none_or(|f| e.entry.format == f)
                    && (!filter.favorites_only || favorites.contains(&e.entry.id))
                    && e.matches_query(&terms)
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// A library handle with no entries, for writing into `My scripts` before any index is read.
    pub fn at(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            ..Self::default()
        }
    }

    /// Copies a `.gbot` into `My scripts` under a name that does not exist yet and returns the
    /// new path. The source file is only read.
    pub fn copy_to_my_scripts(&self, entry: &IndexEntry) -> Result<PathBuf, String> {
        if !entry.format.runs_here() {
            return Err("Only .gbot scripts and quest chains can be copied for editing.".into());
        }
        let src = self.file_path(entry);
        self.refuse_a_path_through_a_link(&src)?;
        let bytes = files::read_limited(&src, max_bytes(&src)).map_err(|e| format!("could not read the script: {e}"))?;
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "script".to_string());
        let ext = if entry.format == ScriptFormat::Chain {
            chain::CHAIN_EXTENSION
        } else {
            "gbot"
        };
        self.write_new_my_script(&stem, ext, &bytes)
    }

    /// `path` must be a real path inside the library (or the bundled scripts): no link in any
    /// folder below it and no step out of it, so a copy only ever takes a library file.
    fn refuse_a_path_through_a_link(&self, path: &Path) -> Result<(), String> {
        let real = [Some(self.root.as_path()), self.bundled_root.as_deref()]
            .into_iter()
            .flatten()
            .any(|base| {
                let Ok(rest) = path.strip_prefix(base) else {
                    return false;
                };
                let real = files::real_path_inside(base, path);
                real.is_some() && real == base.canonicalize().ok().map(|b| b.join(rest))
            });
        if real {
            Ok(())
        } else {
            Err("could not read the script: its path is a link or leaves the library".into())
        }
    }

    /// Writes `bytes` as a new file directly in `My scripts`, named `<stem>.<ext>` or
    /// `<stem> (copy N).<ext>`, and returns its path. Never overwrites a file.
    pub fn write_new_my_script(&self, stem: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
        let dir = self.root.join(MY_SCRIPTS_DIR);
        std::fs::create_dir_all(&dir).map_err(|e| format!("could not make {MY_SCRIPTS_DIR}: {e}"))?;
        let stem = chain::safe_file_stem(stem);
        for n in 1..=999 {
            let name = if n == 1 {
                format!("{stem}.{ext}")
            } else {
                format!("{stem} (copy {n}).{ext}")
            };
            let dest = dir.join(name);
            assert!(
                dest.parent() == Some(dir.as_path()),
                "copy must land directly in My scripts"
            );
            // `create_new` refuses an existing file, so nothing is ever overwritten.
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)
            {
                Ok(mut f) => {
                    use std::io::Write;
                    f.write_all(bytes)
                        .map_err(|e| format!("could not write the copy: {e}"))?;
                    return Ok(dest);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("could not write the copy: {e}")),
            }
        }
        Err(format!("{MY_SCRIPTS_DIR} already holds 999 copies of {stem}"))
    }

    /// Replaces a file the owner keeps in `My scripts` (saving an edited quest chain). Refuses
    /// any path outside `My scripts`. Writes a temporary file, then renames it over the old one.
    pub fn overwrite_my_script(&self, path: &Path, bytes: &[u8]) -> Result<(), String> {
        let dir = self.root.join(MY_SCRIPTS_DIR);
        let inside = path.strip_prefix(&dir).is_ok_and(|rel| {
            rel.components().count() > 0
                && rel.components().all(|c| matches!(c, Component::Normal(_)))
        });
        if !inside || ScriptFormat::of_my_file(path).is_none() {
            return Err(format!("Only scripts in {MY_SCRIPTS_DIR} can be saved over."));
        }
        // A linked folder inside `My scripts` may lead anywhere on the disk.
        let folder = path.parent().unwrap_or(&dir);
        if folder != dir && files::real_path_inside(&dir, folder).is_none() {
            return Err(format!("Only scripts in {MY_SCRIPTS_DIR} can be saved over."));
        }
        files::replace_file(path, bytes).map_err(|e| format!("could not save: {e}"))
    }
}

/// The most bytes a script file may hold. A larger one is not read at all.
fn max_bytes(path: &Path) -> u64 {
    match ScriptFormat::of_my_file(path) {
        Some(ScriptFormat::Chain) => chain::MAX_CHAIN_BYTES as u64,
        _ => files::MAX_SCRIPT_BYTES,
    }
}

/// Reads a script or plugin file, up to the size its kind may have.
pub fn read_script(path: &Path) -> std::io::Result<Vec<u8>> {
    files::read_limited(path, max_bytes(path))
}

/// [`read_script`] for a file that must be UTF-8 text.
pub fn read_script_text(path: &Path) -> std::io::Result<String> {
    files::read_text_limited(path, max_bytes(path))
}

/// How the index writes the path of a found file: its parts joined by `/`. `None` for a name
/// that could not lead back to the same file (it holds a `\` or is not UTF-8).
fn listed_path(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for part in rel.components() {
        match part {
            Component::Normal(name) => parts.push(name.to_str().filter(|n| !n.contains('\\'))?),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// Every `.gbot` under `dir` (the app's own bots folder), up to [`MY_SCRIPTS_SCAN_LIMIT`].
fn collect_gbots(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 || out.len() >= MY_SCRIPTS_SCAN_LIMIT {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for item in rd.flatten() {
        let Ok(ft) = item.file_type() else {
            continue;
        };
        let path = item.path();
        if ft.is_dir() {
            collect_gbots(&path, out, depth + 1);
        } else if ft.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("gbot"))
        {
            out.push(path);
        }
    }
}

fn collect_my_scripts(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 || out.len() >= MY_SCRIPTS_SCAN_LIMIT {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for item in rd.flatten() {
        let Ok(ft) = item.file_type() else {
            continue;
        };
        let path = item.path();
        if ft.is_dir() {
            collect_my_scripts(&path, out, depth + 1);
        } else if ft.is_file() && ScriptFormat::of_my_file(&path).is_some() {
            out.push(path);
        }
    }
}

/// The `Author` field of a `.gbot` (JSON, sometimes with a byte-order mark), or "" when it is
/// missing, blank or the literal placeholder "Author".
fn gbot_author(bytes: &[u8]) -> String {
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("Author")?.as_str().map(|s| s.trim().to_string()))
        .filter(|a| !a.eq_ignore_ascii_case("author"))
        .unwrap_or_default()
}

/// One CSV cell for the library's exports (`index.csv`, `item-index.csv`). Text from community
/// scripts goes in these files, so a cell a spreadsheet would read as a formula (starting with
/// `=`, `+`, `-`, `@`, a tab or a carriage return, even after spaces or invisible characters)
/// is written as text with a leading `'`. The same goes for text after a `;` or a tab, which some
/// spreadsheets split cells on. Cells with a comma, semicolon, quote, tab or line break are quoted.
pub fn csv_cell(v: &str) -> String {
    let skipped = |c: char| (c.is_whitespace() && !c.is_control()) || item_index::lexical::is_format_char(c);
    let lead = v.trim_start_matches(skipped);
    let formula = v.starts_with(['\t', '\r']) || lead.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let mut out = String::with_capacity(v.len() + 2);
    if formula {
        out.push('\'');
    }
    // Set while only spaces and invisible characters followed the last separator, to the place
    // right after it.
    let mut after_separator = None;
    for c in v.chars() {
        if let Some(at) = after_separator.filter(|_| matches!(c, '=' | '+' | '-' | '@')) {
            out.insert(at, '\'');
        }
        out.push(c);
        if matches!(c, ';' | '\t') {
            after_separator = Some(out.len());
        } else if !skipped(c) {
            after_separator = None;
        }
    }
    let v = out;
    if v.contains([',', ';', '"', '\t', '\r', '\n']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

/// Whether these bytes load as a `.gbot` bot, whatever the file is called.
fn looks_like_a_bot(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else { return false };
    let start = text.trim_start_matches('\u{feff}').trim_start();
    start.starts_with(['{', '[']) && crate::gbot::BotConfig::from_gbot_json(text).is_ok()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_cannot_start_a_formula_after_another_separator() {
        for (raw, cell) in [
            ("Sword;=1+1", "\"Sword;'=1+1\""),
            ("Sword\t@A1", "\"Sword\t'@A1\""),
            ("a; \u{a0}\u{200b}-2;+3", "\"a;' \u{a0}\u{200b}-2;'+3\""),
            ("\u{a0}=1", "'\u{a0}=1"),
            // Text that only looks close to one stays as it is, apart from the quotes.
            ("a;b=1", "\"a;b=1\""),
            ("a-b", "a-b"),
        ] {
            assert_eq!(csv_cell(raw), cell, "{raw:?}");
        }
    }

    fn entry(id: &str, title: &str, format: &str, category: &str, tags: &[&str], path: &str) -> String {
        let tags: Vec<String> = tags.iter().map(|t| format!("\"{t}\"")).collect();
        format!(
            r#"{{"id":"{id}","title":"{title}","format":"{format}","category":"{category}",
               "tags":[{}],"source_repo":"auqw/auqw.github.io","author":"Arts","path":"{path}",
               "original_path":"x/{title}.gbot","sha256":"{}","runnable":true}}"#,
            tags.join(","),
            "ab".repeat(32)
        )
    }

    fn sample_index() -> String {
        format!(
            r#"{{"version":1,"generated":"20261220","sources":[{{"repo":"auqw/Scripts","commit":"abc"}}],"entries":[{},{},{},{},{}]}}"#,
            entry("gbot:a", "Elders Blood Daily", "gbot", "Dailies", &["daily"], "gbot/a/Elders.gbot"),
            entry("gbot:b", "Void Aura Farm", "gbot", "Farming", &["nulgath"], "gbot/a/Void.gbot"),
            entry("cs:c", "Legion Gold", "skua-cs", "Gold", &["legion"], "skua-cs/a/Gold.cs"),
            entry("gbot:evil", "Escape", "gbot", "Other", &[], "../../etc/passwd"),
            entry("gbot:a", "Duplicate id", "gbot", "Other", &[], "gbot/a/dup.gbot"),
        )
    }

    #[test]
    fn parse_index_reads_version_one_and_rejects_others() {
        let idx = parse_index(&sample_index()).expect("parses");
        assert_eq!(idx.version, 1);
        assert_eq!(idx.entries.len(), 5);
        assert_eq!(idx.sources[0].commit, "abc");
        assert_eq!(
            parse_index(r#"{"version":2,"entries":[]}"#).unwrap_err(),
            "version 2"
        );
        assert!(parse_index("not json").is_err());
    }

    #[test]
    fn from_index_drops_unsafe_paths_and_repeated_ids() {
        let lib = Library::from_index(Path::new("/lib"), parse_index(&sample_index()).unwrap());
        assert_eq!(lib.entries.len(), 3);
        assert_eq!(lib.rejected, 2);
        assert!(lib.entries.iter().all(|e| !e.entry.path.contains("..")));
        assert_eq!(
            lib.file_path(&lib.entries[0].entry),
            PathBuf::from("/lib/gbot/a/Elders.gbot")
        );
    }

    #[test]
    fn load_reports_missing_library_as_a_plain_message() {
        let dir = std::env::temp_dir().join(format!("bq-lib-missing-{}", std::process::id()));
        let err = Library::load(&dir).unwrap_err();
        assert!(matches!(err, LoadError::Missing { .. }));
        let msg = err.to_string();
        assert!(msg.contains(IMPORT_COMMAND), "{msg}");
        assert!(!msg.contains('\u{2014}'), "no em dash in UI text");
    }

    #[test]
    fn load_reads_index_and_my_scripts_from_disk() {
        let dir = std::env::temp_dir().join(format!("bq-lib-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(MY_SCRIPTS_DIR)).unwrap();
        std::fs::write(dir.join("index.json"), sample_index()).unwrap();
        std::fs::write(dir.join(MY_SCRIPTS_DIR).join("My_Farm.gbot"), b"{}").unwrap();
        let lib = Library::load(&dir).expect("loads");
        assert_eq!(lib.entries.len(), 4);
        let mine = &lib.entries[0];
        assert!(mine.mine, "My scripts sort first");
        assert_eq!(mine.entry.title, "My Farm");
        assert_eq!(mine.entry.sha256, sha256_hex(b"{}"));
        std::fs::write(dir.join("index.json"), r#"{"version":7,"entries":[]}"#).unwrap();
        assert!(matches!(
            Library::load(&dir).unwrap_err(),
            LoadError::WrongVersion { found: 7 }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn my_scripts_includes_skua_cs_files() {
        let dir = std::env::temp_dir().join(format!("bq-lib-my-cs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(MY_SCRIPTS_DIR)).unwrap();
        let src = b"// custom skua script\n";
        std::fs::write(dir.join(MY_SCRIPTS_DIR).join("MyFarm.cs"), src).unwrap();
        let lib = Library::load(&dir).expect("loads My scripts with .cs file");
        let entry = lib
            .entries
            .iter()
            .find(|e| e.entry.id == "mine:MyFarm.cs")
            .expect("MyFarm.cs listed");
        assert!(entry.mine);
        assert_eq!(entry.entry.format, ScriptFormat::SkuaCs);
        assert_eq!(entry.entry.source_repo, MY_SCRIPTS_SOURCE);
        assert!(entry.entry.runnable);
        assert!(entry.entry.tags.iter().any(|t| t == "skua"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_bot(path: &Path, author: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let body = format!("\u{feff}{{\"Author\": \"{author}\", \"Commands\": {{}}}}");
        std::fs::write(path, body).unwrap();
    }

    #[test]
    fn bundled_bots_dir_is_found_next_to_the_program_only() {
        let base = std::env::temp_dir().join(format!("bq-bundled-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let contents = base.join("BeastQuest.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        let exe = contents.join("MacOS/beastquest");
        assert_eq!(bundled_bots_dir_for(&exe), None, "no bots folder yet");
        std::fs::create_dir_all(contents.join("Resources/bots")).unwrap();
        assert_eq!(bundled_bots_dir_for(&exe), Some(contents.join("Resources/bots")));
        // Windows and Linux archives keep bots/ next to the program; that one wins.
        std::fs::create_dir_all(contents.join("MacOS/bots")).unwrap();
        assert_eq!(bundled_bots_dir_for(&exe), Some(contents.join("MacOS/bots")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn without_an_index_the_bundled_bots_and_my_scripts_are_listed() {
        let base = std::env::temp_dir().join(format!("bq-lib-bundled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("Scripts");
        let bundled = base.join("Resources/bots");
        write_bot(&bundled.join("Class/Void_Highlord.gbot"), "Froztt13");
        write_bot(&bundled.join("Gold.gbot"), "Author");
        std::fs::write(bundled.join("maid.json"), b"{}").unwrap();
        assert!(matches!(
            Library::load_from(&root, None).unwrap_err(),
            LoadError::Missing { .. }
        ));
        assert!(
            matches!(Library::load_from(&root, Some(&base.join("empty"))).unwrap_err(), LoadError::Missing { .. }),
            "an empty or absent bots folder still reports the missing library"
        );
        write_bot(&root.join(MY_SCRIPTS_DIR).join("Mine.gbot"), "");
        let lib = Library::load_from(&root, Some(&bundled)).expect("loads with no index");
        assert_eq!(lib.entries.len(), 3, "two bundled .gbot files (not the .json) plus one of mine");
        assert!(lib.entries[0].mine);
        let void = lib.entries.iter().find(|e| e.entry.title == "Void Highlord").unwrap();
        assert_eq!(void.entry.id, "bundled:Class/Void_Highlord.gbot");
        assert_eq!(void.entry.source_repo, BUNDLED_SOURCE);
        assert_eq!(void.entry.author, "Froztt13");
        assert!(!void.mine);
        let path = lib.file_path(&void.entry);
        assert_eq!(path, bundled.join("Class/Void_Highlord.gbot"));
        assert_eq!(sha256_hex(&std::fs::read(&path).unwrap()), void.entry.sha256);
        let gold = lib.entries.iter().find(|e| e.entry.title == "Gold").unwrap();
        assert_eq!(gold.entry.author, "", "the placeholder word Author is not a name");
        // Searching finds them by source name too.
        let hits = lib.filter_indices(
            &Filter { query: "bundled void".into(), ..Filter::default() },
            &BTreeSet::new(),
        );
        assert_eq!(hits.len(), 1);
        // "Edit a copy" reads the bundled file and writes only into My scripts.
        let copy = lib.copy_to_my_scripts(&void.entry).unwrap();
        assert_eq!(copy, root.join(MY_SCRIPTS_DIR).join("Void_Highlord.gbot"));
        assert!(bundled.join("Class/Void_Highlord.gbot").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_is_not_read_through_a_linked_folder() {
        let dir = std::env::temp_dir().join(format!("bq-lib-copy-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("library");
        write_bot(&root.join(MY_SCRIPTS_DIR).join("Mine.gbot"), "");
        write_bot(&dir.join("outside").join("Other.gbot"), "");
        let lib = Library::load_from(&root, None).expect("loads with no index");
        let mine = lib.entries[0].entry.clone();
        assert!(lib.copy_to_my_scripts(&mine).is_ok());
        std::os::unix::fs::symlink(dir.join("outside"), root.join("linked")).unwrap();
        for path in ["linked/Other.gbot", "../outside/Other.gbot"] {
            let mut entry = mine.clone();
            entry.path = path.into();
            assert!(lib.copy_to_my_scripts(&entry).is_err(), "{path}");
        }
        assert!(!root.join(MY_SCRIPTS_DIR).join("Other.gbot").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_script_is_listed_before_anything_is_downloaded() {
        let root = std::env::temp_dir().join(format!("bq-lib-mine-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        write_bot(&root.join(MY_SCRIPTS_DIR).join("Mine.gbot"), "");
        let lib = Library::load_from(&root, None).expect("loads with no index");
        assert_eq!(lib.entries.len(), 1);
        assert!(lib.entries[0].mine);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn with_an_index_bundled_copies_are_not_listed_twice_and_the_prefix_is_reserved() {
        let base = std::env::temp_dir().join(format!("bq-lib-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("Scripts");
        let bundled = base.join("bots");
        write_bot(&bundled.join("Same.gbot"), "A");
        write_bot(&bundled.join("Only_Bundled.gbot"), "B");
        let same_sha = sha256_hex(&std::fs::read(bundled.join("Same.gbot")).unwrap());
        std::fs::create_dir_all(&root).unwrap();
        let index = format!(
            r#"{{"version":1,"entries":[
              {{"id":"gbot:x/Same.gbot","title":"Same","format":"gbot","path":"gbot/x/Same.gbot","sha256":"{same_sha}"}},
              {{"id":"gbot:evil","title":"Evil","format":"gbot","path":"{BUNDLED_DIR}/Same.gbot","sha256":"y"}}
            ]}}"#
        );
        std::fs::write(root.join("index.json"), index).unwrap();
        let lib = Library::load_from(&root, Some(&bundled)).unwrap();
        let titles: Vec<&str> = lib.entries.iter().map(|e| e.entry.title.as_str()).collect();
        assert_eq!(titles, vec!["Only Bundled", "Same"]);
        assert_eq!(lib.rejected, 1, "an index entry may not point into the bundled folder");
        let same = lib.entries.iter().find(|e| e.entry.title == "Same").unwrap();
        assert_eq!(lib.file_path(&same.entry), root.join("gbot/x/Same.gbot"));
        let _ = std::fs::remove_dir_all(&base);
    }

    fn copy_tree(from: &Path, to: &Path) -> usize {
        std::fs::create_dir_all(to).unwrap();
        let mut gbots = 0;
        for item in std::fs::read_dir(from).unwrap().flatten() {
            let dest = to.join(item.file_name());
            if item.file_type().unwrap().is_dir() {
                gbots += copy_tree(&item.path(), &dest);
            } else {
                std::fs::copy(item.path(), &dest).unwrap();
                if dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("gbot")) {
                    gbots += 1;
                }
            }
        }
        gbots
    }

    /// A first run on a Mac with an empty home folder. The repository's real `bots/` folder is
    /// laid out the way the release build packs it (`BeastQuest.app/Contents/Resources/bots`),
    /// this test program is copied in as `Contents/MacOS/beastquest`, and it is run again with
    /// HOME set to a new empty folder. The copy ([`first_run_child`]) checks that the Bot window's
    /// folder lookup and the Scripts window's library both find every bundled bot. Afterwards
    /// the home folder must still be empty: nothing was downloaded, imported or written.
    #[test]
    fn first_run_with_an_empty_home_lists_every_bundled_bot() {
        if std::env::var_os("BQ_FIRST_RUN_EXPECT").is_some() {
            return;
        }
        let repo_bots = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bots");
        if !repo_bots.exists() {
            use std::io::Write as _;
            // Written straight to stderr: the test runner hides what a passing test prints.
            let _ = writeln!(std::io::stderr(), "skipped first_run_with_an_empty_home_lists_every_bundled_bot: this copy has no bots folder");
            return;
        }
        let base = std::env::temp_dir().join(format!("bq-first-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let contents = base.join("BeastQuest.app/Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        let expected = copy_tree(&repo_bots, &contents.join("Resources/bots"));
        assert!(expected > 0, "the repository ships bots");
        let exe = contents.join("MacOS/beastquest");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let out = std::process::Command::new(&exe)
            .args([
                "--exact",
                "script_library::tests::first_run_child",
                "--ignored",
                "--test-threads=1",
            ])
            .env("HOME", &home)
            // Linux keeps the app folder here when it is set, outside the empty home.
            .env_remove("XDG_CACHE_HOME")
            .env("BQ_FIRST_RUN_EXPECT", expected.to_string())
            .current_dir(&home)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "first-run child failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let left: Vec<_> = std::fs::read_dir(&home).unwrap().flatten().map(|e| e.path()).collect();
        assert!(left.is_empty(), "the first run wrote into the home folder: {left:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Runs inside the fake app bundle started by
    /// [`first_run_with_an_empty_home_lists_every_bundled_bot`]; does nothing elsewhere.
    #[test]
    #[ignore = "started by first_run_with_an_empty_home_lists_every_bundled_bot"]
    fn first_run_child() {
        let Some(expected) = std::env::var("BQ_FIRST_RUN_EXPECT")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
        else {
            return;
        };
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert!(crate::options::app_data_dir().starts_with(&home));

        // Bot window (Files & Help): no saved folder on a first run, so it opens the default
        // folder, which must be the one inside the app.
        assert!(crate::gbot::load_saved_bots_folder().is_none());
        let folder = crate::gbot::detect_default_bots_folder().expect("a bots folder");
        assert!(folder.ends_with("Contents/Resources/bots"), "{}", folder.shown());
        let mut files = Vec::new();
        collect_gbots(&folder, &mut files, 0);
        assert_eq!(files.len(), expected);

        // Scripts window: the library folder is in the empty home, with no index.
        let root = default_library_root();
        assert!(root.starts_with(&home));
        assert!(!root.join("index.json").exists());
        let lib = Library::load(&root).expect("the Scripts window loads with no index");
        let bundled: Vec<&LibraryEntry> = lib
            .entries
            .iter()
            .filter(|e| e.entry.source_repo == BUNDLED_SOURCE)
            .collect();
        assert_eq!(bundled.len(), expected);
        for e in bundled {
            let bytes = std::fs::read(lib.file_path(&e.entry)).unwrap();
            assert_eq!(sha256_hex(&bytes), e.entry.sha256, "{}", e.entry.path);
        }
    }

    #[test]
    fn filter_by_query_category_format_and_favorites() {
        let lib = Library::from_index(Path::new("/lib"), parse_index(&sample_index()).unwrap());
        let none = BTreeSet::new();
        let titles = |f: &Filter, favs: &BTreeSet<String>| -> Vec<String> {
            lib.filter_indices(f, favs)
                .into_iter()
                .map(|i| lib.entries[i].entry.title.clone())
                .collect()
        };
        assert_eq!(titles(&Filter::default(), &none).len(), 3);
        // Terms are ANDed and case-insensitive; tags and source repo are searched too.
        let q = |s: &str| Filter {
            query: s.into(),
            ..Filter::default()
        };
        assert_eq!(titles(&q("VOID farm"), &none), vec!["Void Aura Farm"]);
        assert_eq!(titles(&q("nulgath"), &none), vec!["Void Aura Farm"]);
        assert_eq!(titles(&q("github.io"), &none).len(), 3);
        assert!(titles(&q("void daily"), &none).is_empty());
        let cat = Filter {
            category: Some(Category::Gold),
            ..Filter::default()
        };
        assert_eq!(titles(&cat, &none), vec!["Legion Gold"]);
        let fmt = Filter {
            format: Some(ScriptFormat::Gbot),
            ..Filter::default()
        };
        assert_eq!(titles(&fmt, &none).len(), 2);
        let favs: BTreeSet<String> = ["gbot:b".to_string()].into();
        let fav = Filter {
            favorites_only: true,
            ..Filter::default()
        };
        assert_eq!(titles(&fav, &favs), vec!["Void Aura Farm"]);
    }

    #[test]
    fn copy_to_my_scripts_never_overwrites_and_leaves_original_alone() {
        let dir = std::env::temp_dir().join(format!("bq-lib-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("gbot/a")).unwrap();
        std::fs::write(dir.join("gbot/a/Farm.gbot"), b"original").unwrap();
        let lib = Library {
            root: dir.clone(),
            ..Library::default()
        };
        let e: IndexEntry = serde_json::from_str(
            r#"{"id":"gbot:a/Farm.gbot","title":"Farm","format":"gbot","path":"gbot/a/Farm.gbot","sha256":"x"}"#,
        )
        .unwrap();
        let first = lib.copy_to_my_scripts(&e).unwrap();
        let second = lib.copy_to_my_scripts(&e).unwrap();
        assert_eq!(first, dir.join(MY_SCRIPTS_DIR).join("Farm.gbot"));
        assert_eq!(second, dir.join(MY_SCRIPTS_DIR).join("Farm (copy 2).gbot"));
        assert_eq!(std::fs::read(dir.join("gbot/a/Farm.gbot")).unwrap(), b"original");
        assert_eq!(std::fs::read(&second).unwrap(), b"original");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn saving_a_script_never_follows_a_link() {
        let dir = std::env::temp_dir().join(format!("bq-lib-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mine = dir.join(MY_SCRIPTS_DIR);
        let outside = dir.join("outside");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("kept.txt"), b"kept").unwrap();
        std::fs::write(outside.join("Farm.gbot"), b"kept").unwrap();
        std::fs::write(mine.join("Farm.gbot"), b"old").unwrap();
        for name in ["Farm.bq-saving", "Farm.gbot.bq-saving", "Farm.gbot.tmp"] {
            std::os::unix::fs::symlink(outside.join("kept.txt"), mine.join(name)).unwrap();
        }
        std::os::unix::fs::symlink(&outside, mine.join("linked")).unwrap();
        let lib = Library { root: dir.clone(), ..Library::default() };
        lib.overwrite_my_script(&mine.join("Farm.gbot"), b"new").unwrap();
        assert_eq!(std::fs::read(mine.join("Farm.gbot")).unwrap(), b"new");
        assert_eq!(std::fs::read(outside.join("kept.txt")).unwrap(), b"kept");
        assert!(lib.overwrite_my_script(&mine.join("linked/Farm.gbot"), b"new").is_err());
        assert_eq!(std::fs::read(outside.join("Farm.gbot")).unwrap(), b"kept");
        // A script that is itself a link is replaced; the file it led to stays as it was.
        std::os::unix::fs::symlink(outside.join("kept.txt"), mine.join("Link.gbot")).unwrap();
        lib.overwrite_my_script(&mine.join("Link.gbot"), b"new").unwrap();
        assert_eq!(std::fs::read(mine.join("Link.gbot")).unwrap(), b"new");
        assert_eq!(std::fs::read(outside.join("kept.txt")).unwrap(), b"kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_file_over_its_size_limit_is_not_listed() {
        let dir = std::env::temp_dir().join(format!("bq-lib-large-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bundled = dir.join("bundled");
        for folder in [dir.join(MY_SCRIPTS_DIR), bundled.clone()] {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("Small.gbot"), folder.to_string_lossy().as_bytes()).unwrap();
            let sized = |name: &str, len: u64| {
                std::fs::File::create(folder.join(name)).unwrap().set_len(len).unwrap();
            };
            sized("Large.gbot", files::MAX_SCRIPT_BYTES + 1);
            sized("Large.bqchain", chain::MAX_CHAIN_BYTES as u64 + 1);
        }
        std::fs::write(dir.join("index.json"), sample_index()).unwrap();
        let lib = Library::load_from(&dir, Some(&bundled)).expect("loads");
        let titles: Vec<_> = lib.entries.iter().map(|e| e.entry.title.as_str()).collect();
        assert_eq!(titles.iter().filter(|t| **t == "Small").count(), 2, "{titles:?}");
        assert!(!titles.contains(&"Large"), "{titles:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_cannot_be_listed_exactly_is_skipped() {
        assert_eq!(listed_path(Path::new("a/Farm.gbot")).as_deref(), Some("a/Farm.gbot"));
        assert_eq!(listed_path(Path::new("a\\Farm.gbot")), None);
        assert_eq!(listed_path(Path::new("../Farm.gbot")), None);
    }

    /// Reads the real library in `~/Documents/BeastQuest/Scripts` when it exists: parses every
    /// imported `.gbot` with the engine and prints how many it cannot read (community files are
    /// not ours to fix, so that count never fails the suite), checks that every listed file is
    /// there, and that the app and the importer agree on every category. A file whose bytes no
    /// longer match the index is one the owner edited, which the updater keeps on purpose, so it
    /// is printed; only an index that disagrees with most files is a fault.
    /// Run with `-- --nocapture` to see the numbers.
    #[test]
    fn imported_library_report() {
        let root = default_library_root();
        let lib = match Library::read_only(&root) {
            Ok(lib) => lib,
            Err(e) => {
                println!("library report skipped: {e}");
                return;
            }
        };
        let mut gbots = 0;
        let mut unparseable = Vec::new();
        let mut checked = 0;
        let mut missing = Vec::new();
        let mut edited = Vec::new();
        let mut category_drift = Vec::new();
        for e in lib.entries.iter().filter(|e| !e.mine) {
            let path = lib.file_path(&e.entry);
            let Ok(bytes) = std::fs::read(&path) else {
                missing.push(e.entry.id.clone());
                continue;
            };
            checked += 1;
            if sha256_hex(&bytes) != e.entry.sha256 {
                edited.push(e.entry.id.clone());
            }
            let derived = category::derive_category(
                &e.entry.original_path,
                &e.entry.title,
                &e.entry.keywords,
            );
            if derived != e.category {
                category_drift.push(format!("{} ({} vs {})", e.entry.id, e.category, derived));
            }
            if e.entry.format == ScriptFormat::Gbot {
                gbots += 1;
                let text = String::from_utf8_lossy(&bytes);
                if let Err(err) =
                    crate::gbot::BotConfig::from_gbot_json(text.trim_start_matches('\u{feff}'))
                {
                    unparseable.push(format!("{}: {err}", e.entry.path));
                }
            }
        }
        println!(
            "library report: {} entries, {gbots} .gbot, {} the engine cannot parse",
            lib.entries.len(),
            unparseable.len()
        );
        for u in &unparseable {
            println!("  cannot parse: {u}");
        }
        for id in &edited {
            println!("  edited since import: {id}");
        }
        assert_eq!(lib.rejected, 0, "index has unsafe or repeated entries");
        assert!(missing.is_empty(), "listed files that cannot be read: {missing:?}");
        assert!(
            edited.len() * 2 <= checked,
            "{} of {checked} files do not match the index",
            edited.len()
        );
        assert!(
            category_drift.is_empty(),
            "importer and app disagree on categories: {category_drift:?}"
        );
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
