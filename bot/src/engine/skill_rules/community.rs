//! The community rule file in the person's script library (`Skills/AdvancedSkills.json`, kept by
//! the library updater, RF-LIB-SKILLS). Read only, and only after the person approved the exact
//! bytes, the same SHA-256 approval a script needs before it runs.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::model::{ClassMode, Rotation};
use super::skua_json::{RuleFile, parse_json};

/// The rule file's path inside the library and inside a Skua scripts folder.
pub const RULES_FILE: &str = "Skills/AdvancedSkills.json";
/// Largest rule file read.
pub const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Why the community rotations are or are not in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CommunityStatus {
    /// The library has no rule file.
    #[default]
    Absent,
    /// Found, but these exact bytes were not approved yet.
    WaitingForApproval { sha256: String },
    /// Found but not readable as a rule file.
    Unreadable(String),
    Loaded,
}

#[derive(Clone, Debug, Default)]
pub struct CommunitySkills {
    pub source: Option<PathBuf>,
    pub status: CommunityStatus,
    pub file: RuleFile,
    /// Lowercase class name to the indices of its rotations, in file order.
    by_class: HashMap<String, Vec<usize>>,
}

fn class_key(name: &str) -> String {
    name.trim().to_lowercase()
}

impl CommunitySkills {
    pub fn from_file(file: RuleFile, source: Option<PathBuf>) -> Self {
        let mut by_class: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, r) in file.rotations.iter().enumerate() {
            by_class.entry(class_key(&r.class_name)).or_default().push(i);
        }
        Self {
            source,
            status: CommunityStatus::Loaded,
            file,
            by_class,
        }
    }

    /// Reads the library's rule file when `approved` holds the SHA-256 of its exact bytes. While
    /// scripts run without asking (`gate::asks`) it needs no approval; every other check stays.
    pub fn load(library_root: &Path, approved: &BTreeSet<String>) -> Self {
        let Some(path) = find_rules_file(library_root) else {
            return Self::default();
        };
        let failed = |status: CommunityStatus| Self {
            source: Some(path.clone()),
            status,
            ..Self::default()
        };
        match std::fs::metadata(&path) {
            Ok(m) if m.len() > MAX_FILE_BYTES => {
                return failed(CommunityStatus::Unreadable(format!(
                    "the rule file is larger than {} MB",
                    MAX_FILE_BYTES / (1024 * 1024)
                )));
            }
            Ok(_) => {}
            Err(e) => {
                return failed(CommunityStatus::Unreadable(format!(
                    "the rule file could not be read: {e}"
                )));
            }
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                return failed(CommunityStatus::Unreadable(format!(
                    "the rule file could not be read: {e}"
                )));
            }
        };
        let sha256 = crate::script_library::sha256_hex(&bytes);
        if crate::script_library::gate::asks() && !approved.contains(&sha256) {
            return failed(CommunityStatus::WaitingForApproval { sha256 });
        }
        let Ok(text) = String::from_utf8(bytes) else {
            return failed(CommunityStatus::Unreadable(
                "the rule file is not UTF-8 text".to_string(),
            ));
        };
        match parse_json(&text) {
            Ok(file) => Self::from_file(file, Some(path)),
            Err(e) => failed(CommunityStatus::Unreadable(e)),
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.status == CommunityStatus::Loaded
    }

    /// How many classes have a rotation.
    pub fn len(&self) -> usize {
        self.by_class.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_class.is_empty()
    }

    /// A class's rotation in one mode; the class name in any case.
    pub fn rotation(&self, class_name: &str, mode: ClassMode) -> Option<&Rotation> {
        self.by_class
            .get(&class_key(class_name))?
            .iter()
            .map(|&i| &self.file.rotations[i])
            .find(|r| r.mode == mode)
    }

    /// A class's first rotation in the file (Skua's fallback when the requested mode is missing).
    pub fn first(&self, class_name: &str) -> Option<&Rotation> {
        let i = *self.by_class.get(&class_key(class_name))?.first()?;
        self.file.rotations.get(i)
    }
}

/// The rule file of the script library at `library_root`: `skua-cs/<repo>/Skills/AdvancedSkills.json`
/// for the first repository (by name) that has one, then `Skills/AdvancedSkills.json` at the top.
/// A path that resolves outside the library is never used.
pub fn find_rules_file(library_root: &Path) -> Option<PathBuf> {
    let root = std::fs::canonicalize(library_root).ok()?;
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(root.join("skua-cs"))
        .map(|dir| {
            dir.filter_map(Result::ok)
                .map(|e| e.path().join(RULES_FILE))
                .collect()
        })
        .unwrap_or_default();
    candidates.sort();
    candidates.push(root.join(RULES_FILE));
    candidates.into_iter().find_map(|p| {
        let real = std::fs::canonicalize(&p).ok()?;
        (real.starts_with(&root) && real.is_file()).then_some(real)
    })
}
