//! What the owner chose in the Scripts window: favorites and approved file hashes. Stored as
//! JSON in the app's settings folder so it survives restarts and cache clears.
//!
//! Approval rule: a `.gbot` runs without a preview only when the SHA-256 of the exact bytes
//! being run was approved before. A new file, or any change to a file, means a new hash and the
//! preview with a confirm shows again.
//!
//! Trading rule: a script that opens shops, buys, sells or moves bank items may do so only when
//! the owner also granted it "may trade" for the same key. The grant is stored apart from the
//! approval and is lost with any change to the file, like the approval. Keys come from
//! `risk::ScriptReport::approval_key`.
//!
//! Library trust: the owner may trust the installed C# scripts folder as a whole. Its scripts
//! then run without a preview (`gate::check_cs`) for as long as every C# file in the folder is
//! the one that was there when the owner said yes. Any change, addition or removal ends the
//! trust, whoever made it; trading rules stay.
//!
//! The owner's per-script progress switches are kept the same way: per key, lost with any
//! change to the file. "Waits on purpose" gives the run a 20-minute activity window instead of
//! 8; "rare drop" raises the kill limit without goal progress to 600 (`engine::progress`).

use crate::control::permit::{self, Right, Rights};
use crate::home_path::HomeDisplay;
use crate::script_library::risk::RiskCounts;
use crate::script_library::skua::LibraryRead;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const STATE_VERSION: u32 = 1;
// Windows on different character tabs share the same settings file. Serialize
// read-modify-write sequences as well as use of the temporary filename.
static WRITER: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptsState {
    pub version: u32,
    #[serde(default)]
    pub favorites: BTreeSet<String>,
    /// Browsing preferences only. These do not grant permission to run or trade.
    #[serde(default)]
    pub preferred_sources: BTreeSet<String>,
    #[serde(default)]
    pub preferred_creators: BTreeSet<String>,
    #[serde(default)]
    pub approved_hashes: BTreeSet<String>,
    /// Keys the owner allowed to open shops, buy, sell and move bank items.
    #[serde(default)]
    pub trade_hashes: BTreeSet<String>,
    /// Keys the owner marked "this script waits on purpose".
    #[serde(default)]
    pub wait_hashes: BTreeSet<String>,
    /// Keys the owner marked "rare drop".
    #[serde(default)]
    pub rare_drop_hashes: BTreeSet<String>,
    /// C# scripts whose own file the owner approved: the SHA-256 of the script file alone.
    #[serde(default)]
    pub approved_mains: BTreeSet<String>,
    /// Files C# scripts include that the owner approved, as `<sha256 or missing> <path>` with the
    /// path relative to the scripts root and lower-cased. Shared by every script that includes it.
    #[serde(default)]
    pub approved_includes: BTreeSet<String>,
    /// One grant per approved main file, compared separately for every helper.
    #[serde(default)]
    pub cs_trade_grants: BTreeMap<String, CsTradeGrant>,
    /// Scripts folders the owner trusts as a whole: canonical absolute path to
    /// [`LibraryRead::digest`] at the time. A C# script inside one runs without a preview while
    /// the folder still has that digest. Trading still needs its own grant. Files from before
    /// the digest hold a plain list, which reads as no trust.
    #[serde(default, deserialize_with = "trusted_with_digest")]
    pub trusted_libraries: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CsTradeGrant {
    profiles: BTreeMap<String, String>,
    dropped: bool,
    /// Every included file and its bytes when the grant was given ([`CsRecord::include_entry`]).
    /// Counted calls miss a trade written in a way the reader does not know, so any other byte
    /// ends the grant. A grant saved before this field has none, and asks once more.
    #[serde(default)]
    files: BTreeSet<String>,
}

impl CsTradeGrant {
    fn valid(&self) -> bool {
        self.profiles.iter().all(|(path, counts)| {
            is_include_entry(&format!("missing {path}")) && RiskCounts::parse_grant_profile(counts).is_some()
        }) && self.files.iter().all(|entry| is_include_entry(entry))
    }

    /// Whether the grant was saved by a version that did not record the files. Every included
    /// file has a profile, so a grant with profiles and no files can only be such a one.
    pub fn saved_before_files(&self) -> bool {
        self.files.is_empty() && !self.profiles.is_empty()
    }

    /// Why this grant no longer lets its script trade, for the owner. Only for a grant that
    /// does not cover the script any more.
    pub fn why_off(&self) -> &'static str {
        if self.saved_before_files() {
            "Trading is off until you approve it again."
        } else {
            "Trading is off because an included file changed."
        }
    }

    pub fn baseline(&self, path: &str) -> RiskCounts {
        self.profiles.get(&path.to_lowercase())
            .and_then(|s| RiskCounts::parse_grant_profile(s)).unwrap_or_default()
    }

    /// Whether everything `before` allowed is still allowed. A grant that only learned about
    /// another helper, or allows more than it did, has taken nothing back.
    fn allows_all_of(&self, before: &Self) -> bool {
        before.dropped
            || (!self.dropped
                && before.profiles.keys().all(|path| {
                    before.baseline(path).raised_over(&self.baseline(path)).is_empty()
                }))
    }

    // Case variants must never combine into a broader grant. Missing paths
    // have a zero allowance, but still matter to later helper approvals.
    fn restrict_to(&mut self, other: &Self) {
        self.dropped |= other.dropped || self.files != other.files;
        for path in other.profiles.keys() {
            self.profiles.entry(path.clone()).or_insert_with(|| RiskCounts::default().grant_profile());
        }
        for (path, profile) in &mut self.profiles {
            let a = RiskCounts::parse_grant_profile(profile).unwrap_or_default();
            let b = other.baseline(path);
            *profile = RiskCounts {
                shop: a.shop.min(b.shop), buy: a.buy.min(b.buy), sell: a.sell.min(b.sell),
                bank: a.bank.min(b.bank), raw_packet: a.raw_packet.min(b.raw_packet),
                ..RiskCounts::default()
            }.grant_profile();
        }
    }

    /// Whether approving `record` changes a file this grant was given for. Only the script the
    /// grant belongs to can add or drop a file. Any other script counts when it approves other
    /// bytes at the same path.
    fn files_changed(&self, record: &CsRecord, same_main: bool) -> bool {
        let now = record.include_entries();
        if same_main {
            return self.files != now;
        }
        let path_of = |entry: &str| entry.split_once(' ').map(|(_, path)| path.to_string());
        let mine: BTreeSet<_> = self.files.iter().filter_map(|e| path_of(e)).collect();
        now.iter().any(|e| !self.files.contains(e) && path_of(e).is_some_and(|p| mine.contains(&p)))
    }

    pub fn covers(&self, record: &CsRecord) -> bool {
        !self.dropped
            && self.files == record.include_entries()
            && record.risks.iter().all(|(path, counts)| counts.raised_over(&self.baseline(path)).is_empty())
    }
}

/// What approving one C# script records: its own file, every file it includes, and what those
/// includes reach for (the trade grant is bound to it). Built from the bytes that were read once
/// (`skua::CsApproval::record`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsRecord {
    /// The combined key the launcher checks before a start (`skua::CsApproval::key`).
    pub key: String,
    pub main_sha256: String,
    /// `(path relative to the scripts root, SHA-256 or "missing")`, in the order reached.
    pub includes: Vec<(String, String)>,
    pub risks: BTreeMap<String, RiskCounts>,
    /// The scripts folder the main file itself sits in (canonical absolute path), `None` when it
    /// lives elsewhere and only borrows the library's helpers.
    pub library: Option<String>,
}

/// The value an include that does not exist is recorded with. Creating the file later changes
/// the value, so the new file needs an approval of its own.
pub const MISSING_INCLUDE: &str = "missing";

impl CsRecord {
    /// The `approved_includes` entry for one include.
    pub fn include_entry(rel: &str, sha256: &str) -> String {
        format!("{} {}", sha256.to_ascii_lowercase(), rel.to_lowercase())
    }

    fn include_entries(&self) -> BTreeSet<String> {
        self.includes.iter().map(|(rel, sha)| Self::include_entry(rel, sha)).collect()
    }

    /// The includes not covered by `approved`.
    pub fn unapproved_includes<'a>(&'a self, approved: &BTreeSet<String>) -> Vec<&'a (String, String)> {
        self.includes
            .iter()
            .filter(|(rel, sha)| !approved.contains(&Self::include_entry(rel, sha)))
            .collect()
    }
}

/// `<Application Support>/BeastQuest/scripts-state.json`.
pub fn default_state_path() -> PathBuf {
    crate::privacy::data_dir().join("scripts-state.json")
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// An `approved_includes` entry: a lower-case SHA-256 or [`MISSING_INCLUDE`], one space, then a
/// plain relative path (no leading `/`, no `.` or `..` part, no control character).
fn is_include_entry(s: &str) -> bool {
    let Some((sha, rel)) = s.split_once(' ') else {
        return false;
    };
    let sha_ok = sha == MISSING_INCLUDE || (is_sha256_hex(sha) && sha == sha.to_ascii_lowercase());
    sha_ok
        && !rel.is_empty()
        && rel == rel.to_lowercase()
        && !rel.starts_with('/')
        && !rel.chars().any(char::is_control)
        && rel.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

impl ScriptsState {
    /// Loads the state. A missing file is an empty state; an unreadable one is reported so the
    /// caller can show it, and the caller starts from empty (every script previews again).
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = match super::files::read_text_limited(path, super::files::MAX_INDEX_BYTES) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: STATE_VERSION,
                    ..Self::default()
                });
            }
            Err(e) => return Err(format!("could not read {}: {e}", path.shown())),
        };
        let mut state: Self = serde_json::from_str(&raw)
            .map_err(|e| format!("could not read {}: {e}", path.shown()))?;
        if state.version != STATE_VERSION {
            return Err(format!(
                "{} is version {}, expected {STATE_VERSION}",
                path.shown(),
                state.version
            ));
        }
        state.approved_hashes.retain(|h| is_sha256_hex(h));
        state.trade_hashes.retain(|h| is_sha256_hex(h));
        state.wait_hashes.retain(|h| is_sha256_hex(h));
        state.rare_drop_hashes.retain(|h| is_sha256_hex(h));
        state.approved_mains.retain(|h| is_sha256_hex(h));
        state.approved_includes.retain(|e| is_include_entry(e));
        state.trusted_libraries.retain(|p, digest| is_library_path(p) && is_sha256_hex(digest));
        for (main, grant) in std::mem::take(&mut state.cs_trade_grants) {
            if is_sha256_hex(&main) && grant.valid() {
                state.cs_trade_grants.entry(main.to_ascii_lowercase())
                    .and_modify(|saved| saved.restrict_to(&grant))
                    .or_insert(grant);
            }
        }
        Ok(state)
    }

    /// Writes the state through a temporary file so a crash cannot leave half a file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let _guard = WRITER.lock();
        let before = Self::load(path).ok();
        self.write_file(path)?;
        if let Some(before) = before {
            self.take_back_from_runs(&before);
        }
        Ok(())
    }

    /// Tells runs already going about every permission `before` had and this state does not.
    /// Only called once this state is on disk: a run starting now reads the new answer.
    fn take_back_from_runs(&self, before: &Self) {
        let gone = before
            .trade_hashes
            .difference(&self.trade_hashes)
            .chain(before.approved_hashes.difference(&self.approved_hashes))
            .chain(before.approved_mains.difference(&self.approved_mains));
        let narrowed = before.cs_trade_grants.iter().filter(|(main, grant)| {
            !self.cs_trade_grants.get(*main).is_some_and(|now| now.allows_all_of(grant))
        });
        let keys: BTreeSet<String> = gone
            .chain(narrowed.map(|(main, _)| main))
            .map(|key| key.to_ascii_lowercase())
            .collect();
        for key in &keys {
            permit::take_back_script(key, super::gate::trade_rights());
        }
        // A plugin runs on its approval alone, so only losing that ends it.
        for key in before.approved_hashes.difference(&self.approved_hashes) {
            permit::take_back_script(&key.to_ascii_lowercase(), Rights::of(&[Right::Plugins]));
        }
    }

    /// Apply just this tab's edits to the latest saved choices. A stale tab
    /// changing a favorite must never resurrect a revoked permission.
    pub fn save_edits(&self, previous: &Self, path: &Path) -> Result<Self, String> {
        fn apply(saved: &mut BTreeSet<String>, old: &BTreeSet<String>, new: &BTreeSet<String>) {
            saved.extend(new.difference(old).cloned());
            for removed in old.difference(new) {
                saved.remove(removed);
            }
        }
        let _guard = WRITER.lock();
        let mut current = Self::load(path)?;
        let before = current.clone();
        // The new includes were checked against the grants in this tab.
        // A concurrent grant edit can change which helpers need checking.
        if self.approved_includes != previous.approved_includes
            && current.cs_trade_grants != previous.cs_trade_grants
        {
            return Err("Trading permissions changed in another tab. Review the script again.".into());
        }
        apply(&mut current.favorites, &previous.favorites, &self.favorites);
        apply(&mut current.preferred_sources, &previous.preferred_sources, &self.preferred_sources);
        apply(&mut current.preferred_creators, &previous.preferred_creators, &self.preferred_creators);
        apply(&mut current.approved_hashes, &previous.approved_hashes, &self.approved_hashes);
        apply(&mut current.trade_hashes, &previous.trade_hashes, &self.trade_hashes);
        apply(&mut current.wait_hashes, &previous.wait_hashes, &self.wait_hashes);
        apply(&mut current.rare_drop_hashes, &previous.rare_drop_hashes, &self.rare_drop_hashes);
        apply(&mut current.approved_mains, &previous.approved_mains, &self.approved_mains);
        apply(&mut current.approved_includes, &previous.approved_includes, &self.approved_includes);
        for library in previous.trusted_libraries.keys().chain(self.trusted_libraries.keys()) {
            let new = self.trusted_libraries.get(library);
            if new != previous.trusted_libraries.get(library) {
                match new {
                    Some(digest) => current.trusted_libraries.insert(library.clone(), digest.clone()),
                    None => current.trusted_libraries.remove(library),
                };
            }
        }
        for main in previous.cs_trade_grants.keys().chain(self.cs_trade_grants.keys()) {
            if self.cs_trade_grants.get(main) != previous.cs_trade_grants.get(main) {
                if let Some(grant) = self.cs_trade_grants.get(main) {
                    current.cs_trade_grants.insert(main.clone(), grant.clone());
                } else {
                    current.cs_trade_grants.remove(main);
                }
            }
        }
        current.write_file(path)?;
        current.take_back_from_runs(&before);
        Ok(current)
    }

    fn write_file(&self, path: &Path) -> Result<(), String> {
        assert_eq!(self.version, STATE_VERSION, "saving a state of the wrong version");
        assert!(
            self.approved_hashes
                .iter()
                .chain(&self.trade_hashes)
                .chain(&self.wait_hashes)
                .chain(&self.rare_drop_hashes)
                .chain(&self.approved_mains)
                .all(|h| is_sha256_hex(h)),
            "approved hashes must be SHA-256 hex"
        );
        assert!(
            self.approved_includes.iter().all(|e| is_include_entry(e)),
            "approved includes must be <sha256 or missing> <relative path>"
        );
        assert!(
            self.trusted_libraries.iter().all(|(p, digest)| is_library_path(p) && is_sha256_hex(digest)),
            "trusted libraries must be absolute paths with a SHA-256 digest"
        );
        assert!(
            self.cs_trade_grants.iter().all(|(main, grant)| {
                is_sha256_hex(main) && *main == main.to_ascii_lowercase() && grant.valid()
            }),
            "C# trade grants must be <lower-case sha256> <grant profile>"
        );
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("could not make {}: {e}", dir.shown()))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        super::files::replace_file(path, json.as_bytes())
            .map_err(|e| format!("could not save {}: {e}", path.shown()))
    }

    pub fn new_empty() -> Self {
        Self {
            version: STATE_VERSION,
            ..Self::default()
        }
    }

    /// True when the script with this content hash must show its preview and a confirm first.
    pub fn needs_preview(&self, sha256: &str) -> bool {
        !self.approved_hashes.contains(&sha256.to_ascii_lowercase())
    }

    /// Records the owner's approval of this exact content.
    pub fn approve(&mut self, sha256: &str) {
        let h = sha256.to_ascii_lowercase();
        assert!(is_sha256_hex(&h), "approve() needs a SHA-256 hex hash");
        self.approved_hashes.insert(h);
    }

    /// True when the owner allowed this key to trade (shops, buy, sell, bank). A trade grant
    /// without the approval counts for nothing.
    pub fn may_trade(&self, key: &str) -> bool {
        let k = key.to_ascii_lowercase();
        self.approved_hashes.contains(&k) && self.trade_hashes.contains(&k)
    }

    /// Records the owner's approval of this exact content and allows it to trade.
    pub fn grant_trade(&mut self, key: &str) {
        self.approve(key);
        self.trade_hashes.insert(key.to_ascii_lowercase());
    }

    /// Takes back a trade grant; the approval stays.
    pub fn revoke_trade(&mut self, key: &str) {
        self.trade_hashes.remove(&key.to_ascii_lowercase());
    }

    /// True when the owner marked this approved key "this script waits on purpose".
    pub fn waits_on_purpose(&self, key: &str) -> bool {
        let k = key.to_ascii_lowercase();
        self.approved_hashes.contains(&k) && self.wait_hashes.contains(&k)
    }

    /// Turns "this script waits on purpose" on or off for a key. Only an approved key keeps it.
    pub fn set_waits_on_purpose(&mut self, key: &str, on: bool) {
        let k = key.to_ascii_lowercase();
        let approved = on && is_sha256_hex(&k) && self.approved_hashes.contains(&k);
        switch(&mut self.wait_hashes, k, approved);
    }

    /// True when the owner marked this approved key "rare drop".
    pub fn rare_drop(&self, key: &str) -> bool {
        let k = key.to_ascii_lowercase();
        self.approved_hashes.contains(&k) && self.rare_drop_hashes.contains(&k)
    }

    /// Turns "rare drop" on or off for a key. Only an approved key keeps it.
    pub fn set_rare_drop(&mut self, key: &str, on: bool) {
        let k = key.to_ascii_lowercase();
        let approved = on && is_sha256_hex(&k) && self.approved_hashes.contains(&k);
        switch(&mut self.rare_drop_hashes, k, approved);
    }

    /// Records the owner's approval of a C# script: its own file and every file it includes, so a
    /// later change to a shared include is approved once for every script that includes it. The
    /// combined key is approved too, so a build from before this rule still runs it.
    pub fn approve_cs(&mut self, record: &CsRecord) {
        self.approve(&record.key);
        let main = record.main_sha256.to_ascii_lowercase();
        assert!(is_sha256_hex(&main), "approve_cs() needs the script's SHA-256");
        self.approved_mains.insert(main);
        for (rel, sha) in &record.includes {
            let entry = CsRecord::include_entry(rel, sha);
            assert!(is_include_entry(&entry), "{entry:?} is not an include entry");
            self.approved_includes.insert(entry);
        }
        // A later rollback must not restore trading. Mark grants even for other dependents.
        for (main, grant) in &mut self.cs_trade_grants {
            if !grant.dropped {
                grant.dropped = grant.files_changed(record, main == &record.main_sha256);
            }
        }
    }

    /// Approves a C# script and allows it to trade for as long as every file it
    /// includes keeps the bytes it has now. Replaces any earlier grant of the same file.
    pub fn grant_trade_cs(&mut self, record: &CsRecord) {
        self.approve_cs(record);
        // Consume an old combined grant so it cannot reappear after a rollback.
        self.revoke_trade(&record.key);
        self.cs_trade_grants.insert(record.main_sha256.to_ascii_lowercase(), CsTradeGrant {
            profiles: record.risks.iter().map(|(p, c)| (p.clone(), c.grant_profile())).collect(),
            dropped: false,
            files: record.include_entries(),
        });
    }

    pub fn revoke_trade_cs(&mut self, record: &CsRecord) {
        self.revoke_trade(&record.key);
        self.cs_trade_grants.remove(&record.main_sha256.to_ascii_lowercase());
    }

    /// Runs every C# script inside this scripts folder without a preview while the folder has
    /// the content of `now`, a read made after the owner agreed. `asked` is the digest shown when
    /// the owner was asked. Refuses, and changes nothing, when the two differ.
    pub fn trust_library(&mut self, now: &LibraryRead, asked: &str) -> bool {
        let same = now.digest() == asked;
        if same {
            self.trusted_libraries.insert(now.library().to_string(), asked.to_string());
        }
        same
    }

    pub fn distrust_library(&mut self, library: &str) {
        self.trusted_libraries.remove(library);
    }

    /// The scripts folder of this script when the owner trusted it. Whether the trust still holds
    /// takes a [`LibraryRead`] and [`Self::trust_covers`].
    pub fn trusted_library_of<'a>(&self, record: &'a CsRecord) -> Option<&'a str> {
        record.library.as_deref().filter(|l| self.trusted_libraries.contains_key(*l))
    }

    /// Whether the script sits in a scripts folder the owner trusts, that folder is unchanged in
    /// `now`, and the bytes in `record` are the ones in it.
    pub fn trust_covers(&self, record: &CsRecord, now: &LibraryRead) -> bool {
        self.trusted_libraries.get(now.library()).is_some_and(|trusted| trusted == now.digest())
            && now.covers(record)
    }

    /// Whether the owner approved this C# script's own file.
    pub fn cs_main_approved(&self, main_sha256: &str) -> bool {
        self.approved_mains.contains(&main_sha256.to_ascii_lowercase())
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.contains(id)
    }

    /// Flips a favorite and returns whether it is now a favorite.
    pub fn toggle_favorite(&mut self, id: &str) -> bool {
        if self.favorites.remove(id) {
            false
        } else {
            self.favorites.insert(id.to_string());
            true
        }
    }
}

/// Reads `trusted_libraries`. The older plain list named folders without saying what was in
/// them, so it trusts nothing and the owner is asked once more.
fn trusted_with_digest<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Digests(BTreeMap<String, String>),
        Older(serde::de::IgnoredAny),
    }
    Ok(match Saved::deserialize(d)? {
        Saved::Digests(map) => map,
        Saved::Older(_) => BTreeMap::new(),
    })
}

/// A `trusted_libraries` entry: an absolute path below the root folder, with no `..`.
pub(super) fn is_library_path(s: &str) -> bool {
    use std::path::Component;
    let path = Path::new(s);
    path.is_absolute()
        && path.components().any(|c| matches!(c, Component::Normal(_)))
        && !path.components().any(|c| matches!(c, Component::ParentDir))
}

fn switch(set: &mut BTreeSet<String>, key: String, on: bool) {
    if on {
        set.insert(key);
    } else {
        set.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_library::sha256_hex;

    #[test]
    fn approval_is_per_hash_and_a_changed_file_needs_preview_again() {
        let mut s = ScriptsState::new_empty();
        let v1 = sha256_hex(b"script v1");
        let v2 = sha256_hex(b"script v1 edited");
        assert!(s.needs_preview(&v1), "first run previews");
        s.approve(&v1);
        assert!(!s.needs_preview(&v1), "same bytes run straight away");
        assert!(s.needs_preview(&v2), "changed bytes preview again");
        assert!(!s.needs_preview(&v1.to_uppercase()), "hash case does not matter");
    }

    #[test]
    #[cfg(unix)]
    fn saving_approvals_never_writes_through_a_link() {
        let dir = std::env::temp_dir().join(format!("bq-scripts-state-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (path, other) = (dir.join("scripts-state.json"), dir.join("other"));
        std::fs::write(&other, b"keep").unwrap();
        for name in ["scripts-state.json", "scripts-state.json.tmp", "scripts-state.tmp"] {
            std::os::unix::fs::symlink(&other, dir.join(name)).unwrap();
        }
        let mut s = ScriptsState::new_empty();
        s.approve(&sha256_hex(b"farm"));
        s.save(&path).unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), b"keep");
        assert_eq!(ScriptsState::load(&path).unwrap(), s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn approvals_and_favorites_survive_a_save_and_load() {
        let dir = std::env::temp_dir().join(format!("bq-scripts-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("scripts-state.json");
        assert_eq!(ScriptsState::load(&path).unwrap(), ScriptsState::new_empty());

        let mut s = ScriptsState::new_empty();
        let h = sha256_hex(b"farm");
        s.approve(&h);
        assert!(s.toggle_favorite("gbot:a"));
        assert!(s.toggle_favorite("gbot:b"));
        assert!(!s.toggle_favorite("gbot:b"));
        s.save(&path).unwrap();

        let back = ScriptsState::load(&path).unwrap();
        assert!(!back.needs_preview(&h));
        assert!(back.is_favorite("gbot:a"));
        assert!(!back.is_favorite("gbot:b"));

        std::fs::write(&path, r#"{"version":1,"approved_hashes":["not-a-hash"]}"#).unwrap();
        assert!(ScriptsState::load(&path).unwrap().approved_hashes.is_empty());
        std::fs::write(&path, "garbage").unwrap();
        assert!(ScriptsState::load(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rare_drop_is_per_approved_key() {
        let mut s = ScriptsState::new_empty();
        let h = sha256_hex(b"rare farm");
        s.set_rare_drop(&h, true);
        assert!(!s.rare_drop(&h), "an unapproved script cannot hold the switch");
        s.approve(&h);
        s.set_rare_drop(&h, true);
        assert!(s.rare_drop(&h));
        assert!(!s.waits_on_purpose(&h), "the switches are separate");
        s.set_rare_drop(&h, false);
        assert!(!s.rare_drop(&h));
    }

    #[test]
    fn waits_on_purpose_is_per_approved_key_and_survives_a_save() {
        let dir = std::env::temp_dir().join(format!("bq-scripts-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("scripts-state.json");
        let mut s = ScriptsState::new_empty();
        let h = sha256_hex(b"waits for a boss");
        s.set_waits_on_purpose(&h, true);
        assert!(!s.waits_on_purpose(&h), "an unapproved script cannot hold the switch");
        s.approve(&h);
        s.set_waits_on_purpose(&h, true);
        assert!(s.waits_on_purpose(&h.to_uppercase()));
        assert!(!s.waits_on_purpose(&sha256_hex(b"edited")), "a changed file loses it");
        s.save(&path).unwrap();
        assert!(ScriptsState::load(&path).unwrap().waits_on_purpose(&h));
        s.set_waits_on_purpose(&h, false);
        assert!(!s.waits_on_purpose(&h));
        // A file from before the switch existed still reads.
        std::fs::write(&path, format!(r#"{{"version":1,"approved_hashes":["{h}"]}}"#)).unwrap();
        assert!(!ScriptsState::load(&path).unwrap().waits_on_purpose(&h));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
