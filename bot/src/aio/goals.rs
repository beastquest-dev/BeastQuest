//! What the player wants, in the player's order, with the options that go with it. Saved for
//! each character in its own file. The file is named by the install's keyed hash of the login
//! ([`AccountKey`]) and holds no account name and no password.

use crate::engine::spend::{AccountKey, SpendBook};
use crate::gbot::same_name;
use crate::script_library::files::{read_text_limited, replace_file};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const FORMAT: &str = "beastquest-aio-goals";
const VERSION: u32 = 1;
const MAX_BYTES: u64 = 256 * 1024;
const MAX_GOALS: usize = 500;
const MAX_NAME: usize = 120;
const BAD_COPIES: u32 = 20;

static BY_COMMAND: AtomicU64 = AtomicU64::new(0);

/// How often a command changed saved goals since the app started. An open window reads its
/// goals again when this moves.
pub fn changes_by_command() -> u64 {
    BY_COMMAND.load(Ordering::Acquire)
}

pub(crate) fn changed_by_command() {
    BY_COMMAND.fetch_add(1, Ordering::AcqRel);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "goal", rename_all = "snake_case")]
pub enum GoalKind {
    MaxGold,
    AllReputations,
    AllStories,
    Classes {
        names: Vec<String>,
    },
    Class {
        name: String,
    },
    Reputation {
        id: i32,
    },
    /// A story, by the slot the game keeps it in.
    Story {
        slot: i32,
    },
    Level {
        level: u32,
    },
    Gold {
        amount: i64,
    },
}

impl GoalKind {
    fn check(&self) -> Result<(), String> {
        let name_ok = |n: &str| !n.trim().is_empty() && n.chars().count() <= MAX_NAME;
        let ok = match self {
            Self::MaxGold | Self::AllReputations | Self::AllStories => true,
            Self::Classes { names } => {
                !names.is_empty() && names.len() <= MAX_GOALS && names.iter().all(|n| name_ok(n))
            }
            Self::Class { name } => name_ok(name),
            Self::Reputation { id } => *id > 0,
            // Slot 0 holds no story, but 1.2.2 offered it: a saved one still loads (`add` refuses a new one).
            Self::Story { slot } => *slot >= 0,
            Self::Level { level } => *level > 0,
            Self::Gold { amount } => *amount > 0,
        };
        if ok {
            Ok(())
        } else {
            Err("this goal is not filled in".into())
        }
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Class { name: a }, Self::Class { name: b }) => same_name(a, b),
            _ => self == other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    #[serde(flatten)]
    pub kind: GoalKind,
    #[serde(default)]
    pub paused: bool,
}

/// A choice that changes the character for good, so it stays off until the player allows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BigChoice {
    JoinLegion,
}

impl BigChoice {
    pub const fn label(self) -> &'static str {
        match self {
            Self::JoinLegion => "join the Legion",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// The most ACs reserved by one Start.
    pub ac_limit: i64,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub approved_purchases: BTreeSet<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bank_moves: bool,
    /// Rank wanted classes to 10.
    pub rank_classes: bool,
    /// Use boosts. `None` until the player chooses.
    pub use_boosts: Option<bool>,
    /// The big choices the player allowed.
    pub choices: BTreeSet<BigChoice>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ac_limit: 0,
            approved_purchases: BTreeSet::new(),
            bank_moves: false,
            rank_classes: true,
            use_boosts: None,
            choices: BTreeSet::new(),
        }
    }
}

/// The goal list and its options.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Goals {
    list: Vec<Goal>,
    /// The player moved a goal, so the list order is the player's own. Until then the planner
    /// puts what saves the most time first.
    own_order: bool,
    pub options: Options,
}

impl Goals {
    pub fn list(&self) -> &[Goal] {
        &self.list
    }

    pub const fn own_order(&self) -> bool {
        self.own_order
    }

    /// Adds a goal at the end.
    pub fn add(&mut self, kind: GoalKind) -> Result<(), String> {
        kind.check()?;
        if matches!(kind, GoalKind::Story { slot: 0 }) {
            return Err("this goal is not filled in".into());
        }
        if self.list.iter().any(|g| g.kind.same(&kind)) {
            return Err("this goal is already on the list".into());
        }
        if self.list.len() >= MAX_GOALS {
            return Err(format!("the list is full ({MAX_GOALS} goals)"));
        }
        self.list.push(Goal {
            kind,
            paused: false,
        });
        Ok(())
    }

    pub fn remove(&mut self, at: usize) -> Option<Goal> {
        (at < self.list.len()).then(|| self.list.remove(at))
    }

    /// Moves a goal to another place. From then on the order is the player's own.
    pub fn move_to(&mut self, from: usize, to: usize) -> bool {
        if from >= self.list.len() || to >= self.list.len() {
            return false;
        }
        let goal = self.list.remove(from);
        self.list.insert(to, goal);
        self.own_order = true;
        true
    }

    pub fn pause(&mut self, at: usize, paused: bool) -> bool {
        self.list.get_mut(at).map(|g| g.paused = paused).is_some()
    }

    /// Keeps the list order as the player's own.
    pub const fn use_own_order(&mut self) {
        self.own_order = true;
    }

    /// Goes back to the planner's order.
    pub const fn use_planned_order(&mut self) {
        self.own_order = false;
    }

    fn check(&self) -> Result<(), String> {
        if self.list.len() > MAX_GOALS {
            return Err("it holds too many goals".into());
        }
        if self.options.ac_limit < 0 {
            return Err("its AC limit is below zero".into());
        }
        self.list.iter().try_for_each(|g| g.kind.check())
    }
}

#[derive(Serialize, Deserialize)]
struct SavedFile {
    format: String,
    version: u32,
    #[serde(flatten)]
    goals: Goals,
}

/// The settings folder and the keys of its accounts.
pub(super) fn folder() -> (PathBuf, &'static SpendBook) {
    #[cfg(not(test))]
    return (crate::privacy::data_dir(), SpendBook::shared());
    // Tests never touch the player's own settings folder.
    #[cfg(test)]
    tests_folder()
}

#[cfg(test)]
fn tests_folder() -> (PathBuf, &'static SpendBook) {
    static BOOK: std::sync::OnceLock<(PathBuf, SpendBook)> = std::sync::OnceLock::new();
    let (dir, book) = BOOK.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("beastquest-goals-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary folder");
        let book = SpendBook::open(&dir, std::sync::Arc::new(crate::engine::spend::SystemClock));
        (dir, book)
    });
    (dir.clone(), book)
}

/// One character's saved goals.
#[derive(Clone, Debug)]
pub struct GoalBook {
    path: PathBuf,
    pub goals: Goals,
    /// The file must be left as it is, so nothing can be saved.
    pub read_only: bool,
    /// What the player should know about how the file read.
    pub note: Option<String>,
}

impl GoalBook {
    /// The saved goals of the character that logs in as `login`.
    pub fn of_login(login: &str) -> Result<Self, String> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (dir, spend) = folder();
        Ok(Self::open(&dir, &spend.account_key(login)?, &stamp.to_string()))
    }

    /// Opens the goals of a character. `data_dir` is the settings folder, `stamp` names the copy
    /// kept of a file that does not read.
    pub fn open(data_dir: &Path, character: &AccountKey, stamp: &str) -> Self {
        let path = data_dir
            .join("aio")
            .join(format!("goals-{}.json", character.as_str()));
        let book = |goals, read_only, note| Self {
            path: path.clone(),
            goals,
            read_only,
            note,
        };
        let text = match read_text_limited(&path, MAX_BYTES) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return book(Goals::default(), false, None);
            }
            Err(e) if e.kind() == ErrorKind::InvalidData && path.is_file() => {
                return Self::set_aside(path, "it is not a goals file", stamp);
            }
            Err(e) => {
                let note =
                    format!("Your saved goals could not be read ({e}). The file is left as it is.");
                return book(Goals::default(), true, Some(note));
            }
        };
        match parse(&text) {
            Ok(goals) => book(goals, false, None),
            Err(Refused::Newer(goals)) => {
                let note = "Your goals were saved by a newer BeastQuest. They can be read here but not changed.";
                book(goals, true, Some(note.into()))
            }
            Err(Refused::Damaged(why)) => Self::set_aside(path, &why, stamp),
        }
    }

    fn set_aside(path: PathBuf, why: &str, stamp: &str) -> Self {
        let copy = std::fs::read(&path)
            .ok()
            .and_then(|bytes| keep_copy(&path, &bytes, stamp));
        let (read_only, note) = match copy {
            Some(name) => (
                false,
                format!("Your saved goals did not read ({why}). A copy is kept as {name}."),
            ),
            None => (
                true,
                format!("Your saved goals did not read ({why}). The file is left as it is."),
            ),
        };
        Self {
            path,
            goals: Goals::default(),
            read_only,
            note: Some(note),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn save(&self) -> Result<(), String> {
        if self.read_only {
            return Err("the saved goals can't be changed; the file is left as it is".into());
        }
        self.goals.check()?;
        let file = SavedFile {
            format: FORMAT.into(),
            version: VERSION,
            goals: self.goals.clone(),
        };
        let text = serde_json::to_string_pretty(&file)
            .map_err(|e| format!("could not save the goals: {e}"))?;
        let failed = |e: std::io::Error| format!("could not save the goals: {e}");
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(failed)?;
        }
        replace_file(&self.path, text.as_bytes()).map_err(failed)
    }
}

enum Refused {
    Newer(Goals),
    Damaged(String),
}

fn parse(text: &str) -> Result<Goals, Refused> {
    let damaged = |why: &str| Refused::Damaged(why.into());
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|_e| damaged("it is damaged"))?;
    if value.get("format").and_then(serde_json::Value::as_str) != Some(FORMAT) {
        return Err(damaged("it is not a goals file"));
    }
    let version = value.get("version").and_then(serde_json::Value::as_u64);
    let read = serde_json::from_value::<Goals>(value)
        .ok()
        .filter(|g| g.check().is_ok());
    match version {
        Some(v) if v > u64::from(VERSION) => Err(Refused::Newer(read.unwrap_or_default())),
        Some(v) if v == u64::from(VERSION) => {
            read.ok_or_else(|| damaged("a goal in it is damaged"))
        }
        _ => Err(damaged("it is from an old version")),
    }
}

/// Copies a file that did not read beside itself, never over another file.
fn keep_copy(path: &Path, bytes: &[u8], stamp: &str) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let stamp: String = stamp
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(32)
        .collect();
    for n in 1..=BAD_COPIES {
        let name = format!("{stem}.bad-{stamp}-{n}.json");
        let copy = path.with_file_name(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&copy)
        {
            Ok(mut f) => {
                return f
                    .write_all(bytes)
                    .and_then(|()| f.sync_all())
                    .is_ok()
                    .then_some(name);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                if std::fs::read(&copy).is_ok_and(|kept| kept == bytes) {
                    return Some(name);
                }
            }
            Err(_) => return None,
        }
    }
    None
}
