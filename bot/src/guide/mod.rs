//! Optional local advice. Give views plain text only. Live game state stays authoritative.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::sync::OnceLock;

const MAX_BYTES: u64 = 4 * 1024 * 1024;
// SHA-256 of the converter's sentinel. The literal must never be embedded in the app.
const MARKER_HASH: &str = "c2e6438a1915af86543c8055171be1e648c073bc77e008f04554c91fa9d4f4e6";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Item,
    Quest,
    Monster,
    Class,
    Reputation,
    Map,
    General,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Section {
    Classes,
    Cosmetics,
    Reputations,
    Farming,
    More,
}

impl Section {
    pub const ALL: [Self; 5] = [
        Self::Classes,
        Self::Cosmetics,
        Self::Reputations,
        Self::Farming,
        Self::More,
    ];
}

impl Entry {
    /// Version one uses topic prefixes for subjects that span several kinds.
    pub fn section(&self) -> Section {
        match self.kind {
            Kind::Class => Section::Classes,
            Kind::Reputation => Section::Reputations,
            Kind::Item | Kind::General if self.topic.starts_with("Cosmetics: ") => {
                Section::Cosmetics
            }
            Kind::General if self.topic.starts_with("Classes: ") => Section::Classes,
            Kind::General if self.topic.starts_with("Reputations: ") => Section::Reputations,
            Kind::General if self.topic.starts_with("Farming: ") => Section::Farming,
            Kind::Map | Kind::Quest => Section::Farming,
            _ => Section::More,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Claim {
    Fact,
    Opinion,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub kind: Kind,
    #[serde(default)]
    ids: Vec<i32>,
    pub name: String,
    pub topic: String,
    pub advice: String,
    pub source_file: String,
    pub source_date: String,
    pub claim: Claim,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    marker: String,
    version: u32,
    private_terms: Vec<String>,
    entries: Vec<Entry>,
}

#[derive(Default)]
pub struct Guide {
    entries: Vec<Entry>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MatchBy {
    Id,
    NameOnly,
}

pub struct Advice<'a> {
    pub entry: &'a Entry,
    pub matched_by: MatchBy,
}

impl Advice<'_> {
    pub fn display_line(&self) -> String {
        let e = self.entry;
        let opinion = if e.claim == Claim::Opinion {
            ", opinion"
        } else {
            ""
        };
        let note = if self.matched_by == MatchBy::NameOnly {
            ", matched by name only"
        } else {
            ""
        };
        format!("{} ({}{}{})", e.advice, e.source_date, opinion, note)
    }
}

/// Load at most once per process, even across tabs. Missing on a normal install.
pub fn installed() -> &'static Guide {
    static GUIDE: OnceLock<Guide> = OnceLock::new();
    GUIDE.get_or_init(|| {
        load(&crate::privacy::data_dir().join("guide-pack"), |message| {
            tracing::warn!("{message}");
        })
    })
}

impl Guide {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn list(&self, section: Section) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.section() == section)
    }

    pub fn search<'a>(&'a self, query: &str) -> impl Iterator<Item = &'a Entry> + use<'a> {
        let key = query.trim().to_lowercase();
        self.entries.iter().filter(move |e| {
            [&e.name, &e.topic, &e.advice]
                .iter()
                .any(|s| s.to_lowercase().contains(&key))
        })
    }

    /// Validate in-memory packs with the same contract as installed files.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        parse(bytes)
    }

    /// Keep conflicting advice, newest first. Fall back only if no ID matched in this kind.
    pub fn lookup(&self, kind: Kind, id: Option<i32>, name: &str) -> Vec<Advice<'_>> {
        let mut hits = Vec::new();
        if let Some(id) = id.filter(|id| *id > 0) {
            for entry in &self.entries {
                if entry.kind == kind && entry.ids.contains(&id) {
                    hits.push(Advice {
                        entry,
                        matched_by: MatchBy::Id,
                    });
                }
            }
        }
        if hits.is_empty() && !name.trim().is_empty() {
            let key = name.trim().to_lowercase();
            for entry in &self.entries {
                if entry.kind == kind && entry.name.trim().to_lowercase() == key {
                    hits.push(Advice {
                        entry,
                        matched_by: MatchBy::NameOnly,
                    });
                }
            }
        }
        hits
    }
}

fn text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.trim().is_empty() && !value.contains(char::is_control)
}

fn valid(e: &Entry) -> bool {
    e.ids.len() <= 64
        && e.ids.iter().all(|&id| id > 0)
        && text(&e.name, 256)
        && text(&e.topic, 256)
        && text(&e.advice, 4096)
        && text(&e.source_file, 256)
        && !e.source_file.contains(['/', '\\'])
        && e.source_date.len() == 10
        && chrono::NaiveDate::parse_from_str(&e.source_date, "%Y-%m-%d").is_ok()
}

fn load(dir: &Path, warn: impl FnOnce(&'static str)) -> Guide {
    match read(dir) {
        Ok(guide) => guide,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Guide::default(),
        Err(_) => {
            // Parser errors can include private data.
            warn("Ignoring invalid or unreadable local guide pack");
            Guide::default()
        }
    }
}

fn read(dir: &Path) -> io::Result<Guide> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(invalid());
    }
    let path = dir.join("pack.json");
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid());
    }
    let mut options = fs::OpenOptions::new();
    #[cfg(all(unix, not(target_os = "android")))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.read(true).open(path)?;
    let meta = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(invalid());
        }
    }
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> io::Result<Guide> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let mut pack: FileData = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if pack.version != 1
        || format!("{:x}", Sha256::digest(pack.marker.as_bytes())) != MARKER_HASH
        || !(1..=64).contains(&pack.private_terms.len())
        || !pack.private_terms.iter().all(|s| text(s, 256))
        || !pack.entries.iter().all(valid)
    {
        return Err(invalid());
    }
    pack.entries
        .sort_by(|a, b| b.source_date.cmp(&a.source_date));
    Ok(Guide {
        entries: pack.entries,
    })
}

#[cfg(test)]
mod tests;
