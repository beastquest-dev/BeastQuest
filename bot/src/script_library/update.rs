//! Safe library updates: check each source for a newer commit, and on the owner's approval
//! download that commit, check it, and swap it in.
//!
//! Rules:
//! - With a proxy set, all network traffic goes through it and nowhere else, by way of the proxy
//!   gate's relay, and only once the gate's address check has passed. With a broken proxy
//!   setting, a required proxy that is missing, or a gate that is blocked or still checking,
//!   nothing is asked or downloaded and the reason is shown.
//! - With no proxy set and none required (the game connects directly too), a download the owner
//!   pressed goes straight to GitHub ([`ProxyNet::for_press`]). The check at launch never does:
//!   without a proxy it makes no connection.
//! - Nothing downloads without a press; the check only shows a badge.
//! - Each source is pinned to a commit (`sources[].commit`, and `commit` on each entry).
//! - The download lands in `<library>/.staging/`, is checked (the archive names the commit it
//!   holds, paths stay inside the library, sizes are bounded), and only then swapped in by
//!   rename. The index is written last, so a crash before that leaves the old index in charge,
//!   and the journal lets the next run put every moved file back.
//! - A file the owner edited (its bytes no longer match the index) is never overwritten, and
//!   nothing under `My scripts` is ever touched. Nothing is deleted from the library.
//! - The first download of an offered source ([`sources`]) works on a library that is empty or
//!   missing, under the same checks. An index that cannot be read is kept as a copy beside the
//!   new one, and a file already in place with the same bytes is listed, not written again.
//! - Besides scripts, exactly one data file is kept: Skua's community class rotations
//!   ([`SKILLS_DATA_FILE`] from auqw/Scripts), under the same rules and hash. It is recorded in
//!   the index's `data_files`, never as a script, so it is never listed or run, and the app reads
//!   it only once the owner approved its exact bytes.

use crate::home_path::HomeDisplay;
use super::{
    DataFile, INDEX_VERSION, IndexEntry, Location, MY_SCRIPTS_DIR, ScriptFormat, ScriptIndex,
    SourceRepo, category, csv_cell, files, item_index, parse_index, sha256_hex,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

pub(super) mod sources;
pub use sources::{CHECKED_ON, NO_LICENCE, OFFERED, OfferedSource, download_source, offered};

/// Folder inside the library for downloads in progress and the swap journal.
pub const STAGING_DIR: &str = ".staging";
const JOURNAL_FILE: &str = "journal.json";
/// The most an answer about a source (its main branch, its newest commit) may hold.
const MAX_ANSWER_BYTES: u64 = 1024 * 1024;
/// The hosts a GitHub answer may send a request on to (a renamed source answers with one).
const GITHUB_HOSTS: &[&str] = &["api.github.com", "codeload.github.com", "github.com"];
/// The most tags read from one script's header.
const MAX_HEADER_TAGS: usize = 64;
/// Limits on one source download.
pub const MAX_ARCHIVE_BYTES: u64 = 300 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_FILES: usize = 50_000;
/// Same exclusions as the importer.
const SKUA_REPO: &str = "auqw/Scripts";
const SKUA_EXCLUDED_DIRS: &[&str] = &["SkuaScriptsGenerator"];
/// The one data file kept, by its path inside auqw/Scripts. It lands beside the Skua scripts
/// (`skua-cs/auqw__Scripts/Skills/AdvancedSkills.json`), where C# runs look for it under their
/// scripts folder and the class setups find it.
pub const SKILLS_DATA_FILE: &str = "Skills/AdvancedSkills.json";

/// True only for the community skill file of the Skua source; every other `.json` is left out.
pub fn is_data_file(repo: &str, rel_path: &str) -> bool {
    repo.eq_ignore_ascii_case(SKUA_REPO) && rel_path == SKILLS_DATA_FILE
}

/// What a source check or download needs from the network. The real one goes through the proxy;
/// tests use a fake that counts calls.
pub trait UpdateNet {
    /// Latest commit on the default branch of `owner/name`.
    fn latest_commit(&self, repo: &str) -> Result<String, String>;
    /// The zip archive of `owner/name` at `commit`.
    fn download_archive(&self, repo: &str, commit: &str) -> Result<Vec<u8>, String>;
}

/// Why updates cannot be checked with this proxy setting, if they cannot.
pub fn no_route_reason(saved: &crate::privacy::SavedProxy) -> Option<String> {
    use crate::privacy::SavedProxy;
    match saved {
        SavedProxy::Off => Some(
            "No proxy is set in Options > Proxy, so library updates were not checked. The check at launch only goes through a proxy.".into(),
        ),
        SavedProxy::Broken(why) => Some(format!(
            "The proxy setting cannot be used ({why}), so library updates were not checked."
        )),
        SavedProxy::On(_) => None,
    }
}

/// Opens the network route for updates: the saved proxy, as `route` hands it out (the gate's
/// relay once a check passed; see [`gate_route`]). Returns the reason when there is no route;
/// `route` and `connect` are not called without a saved proxy, and `connect` is not called
/// when `route` refuses, so no connection of any kind is made.
pub fn open_route<N>(
    saved: &crate::privacy::SavedProxy,
    route: impl FnOnce(&reqwest::Url) -> Result<reqwest::Url, String>,
    connect: impl FnOnce(&reqwest::Url) -> Result<N, String>,
) -> Result<N, String> {
    if let Some(reason) = no_route_reason(saved) {
        return Err(reason);
    }
    let crate::privacy::SavedProxy::On(url) = saved else {
        return Err("No proxy is set.".into());
    };
    let routed = route(url).map_err(|e| {
        format!("The proxy check has not passed ({e}), so library updates were not checked.")
    })?;
    connect(&routed)
}

/// How long a library check waits for a proxy check that is still running.
const ROUTE_WAIT: Duration = Duration::from_secs(30);

/// How long one source archive may take. The largest is about 155 MB.
const ARCHIVE_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// The real route: the proxy gate's relay once its address check passes. The gate stands in
/// front of the saved proxy, so the request leaves through it, and is refused (never sent
/// directly) while the gate blocks.
pub fn gate_route(_saved: &reqwest::Url) -> Result<reqwest::Url, String> {
    crate::privacy::checked_route(ROUTE_WAIT)
}

/// The real network side: GitHub through the saved proxy, or directly for a press when no proxy
/// is set and none is required.
pub struct ProxyNet {
    client: reqwest::blocking::Client,
    /// For a direct route, what says it may still be used: asked before every request and all
    /// through the download. `None` for a route through the relay, which the gate guards itself.
    still_direct: Option<fn() -> bool>,
}

/// Whether a pressed download may go straight to GitHub at this moment: the proxy setting on
/// disk is off (read now, not at launch) and the gate lets this run connect directly.
fn direct_now() -> bool {
    matches!(crate::privacy::saved_proxy(), crate::privacy::SavedProxy::Off) && crate::privacy::outside_proxy_allowed()
}

const DIRECT_STOPPED: &str = "the proxy setting changed, so the direct download was stopped. Try again";

/// Reads a download to its end, asking `allowed` before every piece.
fn read_download(mut from: impl Read, allowed: impl Fn() -> bool) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut piece = vec![0u8; 256 * 1024];
    loop {
        if !allowed() {
            return Err(DIRECT_STOPPED.into());
        }
        match from.read(&mut piece) {
            Ok(0) => return Ok(out),
            Ok(n) => out.extend_from_slice(&piece[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("the download stopped before it finished ({e})")),
        }
        if out.len() as u64 > MAX_ARCHIVE_BYTES {
            return Err(format!("the download is larger than {} MB", MAX_ARCHIVE_BYTES / 1024 / 1024));
        }
    }
}

/// Which way a pressed download would go now, to show before the press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PressWay {
    /// No proxy is set and none is required: straight to GitHub.
    Direct,
    /// Through the proxy, once its check has passed.
    Proxy,
    /// It would be refused, and why.
    Refused(String),
}

/// [`PressWay`] for a saved proxy setting and whether the gate lets this run connect directly.
fn way_for(saved: &crate::privacy::SavedProxy, gate_direct: bool) -> PressWay {
    use crate::privacy::SavedProxy;
    match (saved, gate_direct) {
        (SavedProxy::Off, true) => PressWay::Direct,
        (SavedProxy::On(_), false) => PressWay::Proxy,
        (SavedProxy::On(_), true) => PressWay::Refused(
            "The proxy you saved is used after a restart. Restart BeastQuest, then download.".into(),
        ),
        (SavedProxy::Off, false) => PressWay::Refused(
            "BeastQuest needs a proxy for this, and none is saved. Set one in Options > Proxy, then restart.".into(),
        ),
        (SavedProxy::Broken(why), _) => PressWay::Refused(format!(
            "The proxy setting cannot be used ({why}), so nothing can be downloaded. Fix it in Options > Proxy."
        )),
    }
}

/// Which way a pressed download would go now. Only reads: it starts no gate and connects to
/// nothing, so a window may ask while it draws.
pub fn press_way() -> PressWay {
    let saved = crate::privacy::saved_proxy();
    let direct = match crate::privacy::gate_if_started() {
        Some(gate) => gate.is_direct(),
        None => matches!(saved, crate::privacy::SavedProxy::Off) && !crate::privacy::privacy_settings().proxy_required(),
    };
    way_for(&saved, direct)
}

impl ProxyNet {
    pub fn new(proxy: &reqwest::Url) -> Result<Self, String> {
        Self::build(crate::privacy::check::client_builder(Some(proxy))?, None)
    }

    /// The route for a download the owner pressed. Straight to GitHub only when no proxy is
    /// saved and the gate lets this run connect directly; otherwise the checked relay, or the
    /// reason there is none.
    pub fn for_press() -> Result<Self, String> {
        if direct_now() {
            return Self::build(crate::privacy::check::client_builder(None)?, Some(direct_now));
        }
        match press_way() {
            PressWay::Refused(why) => Err(why),
            _ => Self::from_saved(),
        }
    }

    fn build(builder: reqwest::blocking::ClientBuilder, still_direct: Option<fn() -> bool>) -> Result<Self, String> {
        let client = builder
            .user_agent("BeastQuest-library-updater")
            .redirect(reqwest::redirect::Policy::custom(move |next| {
                let direct = still_direct.is_none_or(|ask| ask());
                match may_follow(next.url(), next.previous().len(), direct) {
                    Ok(()) => next.follow(),
                    Err(why) => next.error(why),
                }
            }))
            .timeout(Duration::from_secs(120))
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client, still_direct })
    }

    fn allowed(&self) -> bool {
        self.still_direct.is_none_or(|ask| ask())
    }

    /// Starts a request, unless the direct route may no longer be used.
    fn get(&self, url: String) -> Result<reqwest::blocking::RequestBuilder, String> {
        if !self.allowed() {
            return Err(DIRECT_STOPPED.into());
        }
        Ok(self.client.get(url))
    }

    /// The route from the saved setting, or why there is none.
    pub fn from_saved() -> Result<Self, String> {
        open_route(&crate::privacy::saved_proxy(), gate_route, Self::new)
    }
}

fn check_repo_name(repo: &str) -> Result<(), String> {
    let ok = repo.split('/').count() == 2
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
        && !repo.contains("..");
    if ok {
        Ok(())
    } else {
        Err(format!("\"{repo}\" is not an owner/name source"))
    }
}

/// Whether an answer may send a request on to `url`: GitHub's own hosts over HTTPS, a few times,
/// and only while the route may still be used.
fn may_follow(url: &reqwest::Url, before: usize, route_open: bool) -> Result<(), &'static str> {
    if !route_open {
        Err(DIRECT_STOPPED)
    } else if before > 5 {
        Err("GitHub sent the request on too many times")
    } else if url.scheme() == "https"
        && url.port().is_none()
        && url.host_str().is_some_and(|h| GITHUB_HOSTS.contains(&h))
    {
        Ok(())
    } else {
        Err("the answer pointed to a site that is not GitHub, so it was not followed")
    }
}

/// Reads a short text answer, refusing one that is longer than `limit`.
fn read_answer(from: impl Read, limit: u64) -> Result<String, String> {
    let mut bytes = Vec::new();
    from.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("GitHub's answer could not be read: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err("GitHub's answer was too long, so it was not used".into());
    }
    String::from_utf8(bytes).map_err(|_| "GitHub's answer was not text".into())
}

/// A failed request in plain words.
fn net_error(e: reqwest::Error) -> String {
    match e.status().map(|s| s.as_u16()) {
        Some(403 | 429) => "GitHub is not taking more requests from this internet address right now. Try again in an hour.".into(),
        Some(404) => "GitHub has no public repository there any more.".into(),
        Some(code) => format!("GitHub answered with error {code}. Try again later."),
        None if e.is_timeout() => "GitHub took too long to answer. Try again.".into(),
        None => format!("GitHub could not be reached ({e})."),
    }
}

fn is_commit(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

impl UpdateNet for ProxyNet {
    fn latest_commit(&self, repo: &str) -> Result<String, String> {
        check_repo_name(repo)?;
        let info: serde_json::Value = self
            .get(format!("https://api.github.com/repos/{repo}"))?
            .header("Accept", "application/vnd.github+json")
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(net_error)
            .and_then(|r| read_answer(r, MAX_ANSWER_BYTES))
            .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))?;
        let branch = info
            .get("default_branch")
            .and_then(|b| b.as_str())
            .filter(|b| !b.is_empty() && !b.contains(".."))
            .ok_or("the source did not name its main branch")?;
        let sha = self
            .get(format!("https://api.github.com/repos/{repo}/commits/{branch}"))?
            .header("Accept", "application/vnd.github.sha")
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(net_error)
            .and_then(|r| read_answer(r, MAX_ANSWER_BYTES))?;
        let sha = sha.trim().to_ascii_lowercase();
        if is_commit(&sha) {
            Ok(sha)
        } else {
            Err("the source did not answer with a commit".into())
        }
    }

    fn download_archive(&self, repo: &str, commit: &str) -> Result<Vec<u8>, String> {
        check_repo_name(repo)?;
        if !is_commit(commit) {
            return Err("not a commit".into());
        }
        let resp = self
            .get(format!("https://codeload.github.com/{repo}/zip/{commit}"))?
            .timeout(ARCHIVE_TIMEOUT)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(net_error)?;
        read_download(resp, || self.allowed())
    }
}

/// One source after a check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceStatus {
    pub repo: String,
    pub pinned: String,
    pub latest: Option<String>,
    pub error: Option<String>,
}

impl SourceStatus {
    pub fn has_update(&self) -> bool {
        self.latest
            .as_deref()
            .is_some_and(|l| !l.eq_ignore_ascii_case(&self.pinned))
    }
}

/// Asks the network for each source's latest commit. Errors stay per source.
pub fn check_sources(net: &dyn UpdateNet, sources: &[SourceRepo]) -> Vec<SourceStatus> {
    sources
        .iter()
        .map(|s| match net.latest_commit(&s.repo) {
            Ok(latest) => SourceStatus {
                repo: s.repo.clone(),
                pinned: s.commit.clone(),
                latest: Some(latest),
                error: None,
            },
            Err(e) => SourceStatus {
                repo: s.repo.clone(),
                pinned: s.commit.clone(),
                latest: None,
                error: Some(e),
            },
        })
        .collect()
}

/// The whole check: opens the route (or says why not) and checks every source.
pub fn check_for_updates<N: UpdateNet>(
    sources: &[SourceRepo],
    route: impl FnOnce() -> Result<N, String>,
) -> Result<Vec<SourceStatus>, String> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let net = route()?;
    Ok(check_sources(&net, sources))
}

// ------------------------------------------------------------------------- applying

/// What an update did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct UpdateReport {
    pub repo: String,
    pub from: String,
    pub to: String,
    pub updated: usize,
    pub added: usize,
    pub unchanged: usize,
    /// Library paths the owner edited (or that the index does not know); left as they were.
    pub kept_edited: Vec<String>,
    /// Files that are gone upstream; kept, since nothing is deleted.
    pub gone_upstream: usize,
    /// Data files this update added or changed (also counted in `added` and `updated`). Their
    /// new bytes are not read by the app until the owner approves them.
    pub data_changed: Vec<String>,
    /// What rebuilding the item index after the update did, in plain words. The update stands
    /// even when that rebuild fails; the message then says why.
    pub item_index: Option<String>,
    /// Where an index that could not be read was kept, when this download replaced it.
    pub old_index: Option<String>,
}

impl UpdateReport {
    /// Whether this was the source's first download into this library.
    pub fn is_first(&self) -> bool {
        self.from.is_empty()
    }
}

/// For tests: stop the swap after this many file moves.
#[derive(Clone, Copy, Debug, Default)]
pub struct FaultPoint {
    /// One more than there are moves stops right after the new index is in place (crash only).
    pub after_moves: Option<usize>,
    /// When true the failure skips the rollback, as a crash would; `recover` cleans up after.
    pub crash: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Move {
    /// Library-relative path.
    path: String,
    /// Whether a file was there before (then it waits in `backup/<path>` until the commit).
    had_old: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Journal {
    version: u32,
    moves: Vec<Move>,
}

/// What a staged file becomes in the new index.
enum Record {
    Script(IndexEntry),
    Data(DataFile),
}

struct Staged {
    rel: String,
    record: Record,
    /// The staged bytes, or `None` when the same bytes are already in place.
    bytes_path: Option<PathBuf>,
}

/// Format of a file at `rel_path` (inside the repo) in source `repo`, by the importer's rules.
fn format_for(repo: &str, rel_path: &str) -> Option<ScriptFormat> {
    let lower = rel_path.to_ascii_lowercase();
    if lower.ends_with(".gbot") {
        return Some(ScriptFormat::Gbot);
    }
    if lower.ends_with(".lua") {
        return Some(ScriptFormat::Lua);
    }
    if lower.ends_with(".cs") && repo.eq_ignore_ascii_case(SKUA_REPO) {
        let top = rel_path.split('/').next().unwrap_or("");
        return (!SKUA_EXCLUDED_DIRS.contains(&top)).then_some(ScriptFormat::SkuaCs);
    }
    None
}

/// Folder and id prefix for a format, as the importer writes them.
fn format_tag(f: ScriptFormat) -> &'static str {
    match f {
        ScriptFormat::Gbot => "gbot",
        ScriptFormat::SkuaCs => "skua-cs",
        ScriptFormat::Lua => "lua",
        ScriptFormat::Chain => "chain",
    }
}

fn repo_dir(repo: &str) -> String {
    repo.replacen('/', "__", 1)
}

fn safe_rel(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty()
        && !path.contains('\\')
        && p.components().all(|c| matches!(c, Component::Normal(_)))
        && !path.starts_with(MY_SCRIPTS_DIR)
        && !path.starts_with(STAGING_DIR)
}

fn clean_title(s: &str) -> String {
    s.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn file_stem(rel: &str) -> String {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    match base.rfind('.') {
        Some(i) if i > 0 => base[..i].to_string(),
        _ => base.to_string(),
    }
}

struct Meta {
    title: String,
    author: String,
    description: String,
    keywords: Vec<String>,
}

/// Title, author, description and keywords, read the way the importer reads them.
fn read_meta(format: ScriptFormat, text: &str, rel: &str) -> Meta {
    let mut m = Meta {
        title: clean_title(&file_stem(rel)),
        author: String::new(),
        description: String::new(),
        keywords: Vec::new(),
    };
    match format {
        ScriptFormat::Gbot => {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) {
                if let Some(a) = v.get("Author").and_then(|a| a.as_str()) {
                    m.author = a.trim().chars().take(80).collect();
                }
                if let Some(d) = v.get("Description").and_then(|d| d.as_str()) {
                    m.description = d.trim().chars().take(500).collect();
                }
            }
        }
        ScriptFormat::SkuaCs => {
            let body = text.trim_start_matches('\u{feff}').trim_start();
            if let Some(rest) = body.strip_prefix("/*")
                && let Some(end) = rest.find("*/")
            {
                for line in rest[..end].lines() {
                    let Some((k, v)) = line.split_once(':') else {
                        continue;
                    };
                    let v = v.trim();
                    match k.trim().to_ascii_lowercase().as_str() {
                        // Skua's header template writes "null" for a field left empty.
                        "name" | "description" if v.eq_ignore_ascii_case("null") => {}
                        "name" if !v.is_empty() => m.title = v.chars().take(120).collect(),
                        "description" => m.description = v.chars().take(500).collect(),
                        "author" => m.author = v.chars().take(80).collect(),
                        "tags" => {
                            m.keywords.clear();
                            for t in v.split(',').map(str::trim).filter(|t| !t.is_empty() && t.len() <= 40) {
                                let t = t.to_lowercase();
                                if t != "null" && t != "none" && !m.keywords.contains(&t) {
                                    m.keywords.push(t);
                                }
                                if m.keywords.len() == MAX_HEADER_TAGS {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        ScriptFormat::Lua => {
            m.description = "Lua plugin. Load it from Advanced > Plugins.".into();
        }
        ScriptFormat::Chain => {}
    }
    m
}

const GENERIC_FOLDERS: &[&str] = &[
    "bots", "gbots", "resources", "website", "downloads", "grim", "shared", "fixtures", "plugins",
    "examples", "codexbank",
];

fn folder_tags(rel: &str) -> Vec<String> {
    let parts: Vec<&str> = rel.split('/').collect();
    let dirs = &parts[..parts.len().saturating_sub(1)];
    let mut out: Vec<String> = Vec::new();
    for d in [dirs.first(), dirs.last()].into_iter().flatten() {
        if !GENERIC_FOLDERS.contains(&d.to_lowercase().as_str()) && !out.iter().any(|o| o == d) {
            out.push((*d).to_string());
        }
    }
    out
}

fn unique_caseless(values: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values
        .into_iter()
        .filter(|v| !v.is_empty() && seen.insert(v.to_lowercase()))
        .collect()
}

/// Reads and checks a source archive. Returns repo-relative path -> bytes for script files.
fn read_archive(
    repo: &str,
    commit: &str,
    zip_bytes: &[u8],
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))
        .map_err(|e| format!("the download is not a readable archive: {e}"))?;
    let named = String::from_utf8_lossy(archive.comment())
        .trim()
        .to_ascii_lowercase();
    if named != commit.to_ascii_lowercase() {
        return Err(format!(
            "the download does not hold commit {} (it names \"{}\")",
            &commit[..commit.len().min(12)],
            named.chars().take(12).collect::<String>()
        ));
    }
    if archive.len() > MAX_FILES {
        return Err(format!("the download holds more than {MAX_FILES} files"));
    }
    let mut out = BTreeMap::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut f = archive
            .by_index(i)
            .map_err(|e| format!("the archive is damaged: {e}"))?;
        if f.is_dir() {
            continue;
        }
        let raw_name = f.name().map(|n| n.into_owned()).unwrap_or_default();
        if f.is_symlink() {
            return Err(format!("the archive holds a link ({raw_name}); refused"));
        }
        let Some(enclosed) = f.enclosed_name() else {
            return Err(format!("the archive holds an unsafe path ({raw_name}); refused"));
        };
        let enclosed = enclosed.to_string_lossy().replace('\\', "/");
        // GitHub archives put everything under one `<name>-<commit>/` folder.
        let Some((_, rel)) = enclosed.split_once('/') else {
            continue;
        };
        if rel.split('/').any(|c| c == ".git")
            || (format_for(repo, rel).is_none() && !is_data_file(repo, rel))
        {
            continue;
        }
        if !safe_rel(rel) {
            return Err(format!("the archive holds an unsafe path ({raw_name}); refused"));
        }
        if f.size() > MAX_FILE_BYTES {
            continue;
        }
        let mut buf = Vec::new();
        (&mut f)
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("the archive is damaged ({raw_name}): {e}"))?;
        if buf.len() as u64 > MAX_FILE_BYTES {
            continue;
        }
        total += buf.len() as u64;
        if total > MAX_ARCHIVE_BYTES {
            return Err("the scripts in the download are too large".into());
        }
        out.insert(rel.to_string(), buf);
    }
    Ok(out)
}

fn write_json_atomic(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())? + "\n";
    files::replace_file(path, text.as_bytes()).map_err(|e| format!("could not write {}: {e}", path.shown()))
}

/// The CSV export, in the importer's column order.
fn index_csv(entries: &[IndexEntry]) -> String {
    let cell = csv_cell;
    let mut out =
        String::from("id,title,format,category,tags,source_repo,author,path,sha256,runnable\r\n");
    for e in entries {
        let row = [
            cell(&e.id),
            cell(&e.title),
            format_tag(e.format).to_string(),
            cell(&e.category),
            cell(&e.tags.join("; ")),
            cell(&e.source_repo),
            cell(&e.author),
            cell(&e.path),
            e.sha256.clone(),
            e.runnable.to_string(),
        ];
        out.push_str(&row.join(","));
        out.push_str("\r\n");
    }
    out
}

/// One library change at a time in this process: a recovery never runs into a download that is
/// still being put in place.
static LIBRARY: Mutex<()> = Mutex::new(());

fn hold_library() -> MutexGuard<'static, ()> {
    LIBRARY.lock().unwrap_or_else(|e| e.into_inner())
}

/// Puts the library back the way it was if a swap was left half done, then clears the staging
/// folder. Waits for a download that is being put in place. Returns how many files were put back.
pub fn recover(root: &Path) -> Result<usize, String> {
    let _held = hold_library();
    recover_held(root)
}

fn recover_held(root: &Path) -> Result<usize, String> {
    let staging = root.join(STAGING_DIR);
    if spot(root, STAGING_DIR)? == Spot::Free {
        return Ok(0);
    }
    // Through a link this would clear a folder outside the library.
    spot(root, &format!("{STAGING_DIR}/run"))?;
    check_ours(root, &staging, true)?;
    let runs = std::fs::read_dir(&staging).map_err(|e| format!("could not read {}: {e}", staging.shown()))?;
    let mut restored = 0;
    for run in runs {
        let run = run.map_err(|e| format!("could not read {}: {e}", staging.shown()))?;
        // A stray file (Finder leaves some) holds no download.
        if run.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        restored += undo_run(root, &run.path())?;
    }
    let _ = std::fs::remove_dir(&staging);
    Ok(restored)
}

/// Undoes one staged run and clears its folder. The new index leaves the run's folder in the same
/// rename that puts it in charge, so a run whose `index.json` is gone was finished and keeps its
/// files. When anything can't be put back the folder stays, since it holds the only copies.
fn undo_run(root: &Path, dir: &Path) -> Result<usize, String> {
    let kept = |why: String| format!("{why}. The earlier copies are kept in {}", dir.shown());
    check_ours(root, dir, true).map_err(kept)?;
    let journal_path = dir.join(JOURNAL_FILE);
    if std::fs::symlink_metadata(&journal_path).is_ok() {
        check_ours(root, &journal_path, false).map_err(kept)?;
    }
    let restored = match files::read_text_limited(&journal_path, files::MAX_INDEX_BYTES) {
        // No journal: nothing had moved yet.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(kept(format!("the record of the last download could not be read: {e}"))),
        Ok(text) => {
            let journal: Journal = serde_json::from_str(&text)
                .map_err(|e| kept(format!("the record of the last download could not be read: {e}")))?;
            let staged_index = dir.join("index.json");
            if there(&staged_index).map_err(kept)? {
                check_ours(root, &staged_index, false).map_err(kept)?;
                roll_back(root, dir, &journal.moves).map_err(kept)?
            } else {
                0
            }
        }
    };
    std::fs::remove_dir_all(dir).map_err(|e| format!("could not clear {}: {e}", dir.shown()))?;
    Ok(restored)
}

/// What stands at a library path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Free,
    File,
    /// A link or a folder: never followed or replaced.
    Other,
}

/// Looks at `rel` inside the library without following links. A folder on the way that is a link
/// is refused, since writing through it would leave the library. (`root` itself may be one.)
fn spot(root: &Path, rel: &str) -> Result<Spot, String> {
    let look = |p: &Path| match std::fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("could not look at {}: {e}", p.shown())),
    };
    let mut at = root.to_path_buf();
    let mut parts = Path::new(rel).components().peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let Some(meta) = look(&at)? else {
            return Ok(Spot::Free);
        };
        if parts.peek().is_none() {
            return Ok(if meta.is_file() { Spot::File } else { Spot::Other });
        }
        if !meta.is_dir() {
            return Err(format!("{} is a link or a file, not a folder, so nothing was written there", at.shown()));
        }
    }
    Ok(Spot::Other)
}

/// Whether something is at `path`. A path that can't be looked at is an error, never "nothing".
fn there(path: &Path) -> Result<bool, String> {
    path.try_exists().map_err(|e| format!("could not look at {}: {e}", path.shown()))
}

/// Refuses a staging folder or file that this account did not make, or that others may write to
/// when they may not write to the library itself. What it says is acted on, so it must be ours.
fn check_ours(root: &Path, path: &Path, folder: bool) -> Result<(), String> {
    let look = |p: &Path| std::fs::symlink_metadata(p).map_err(|e| format!("could not look at {}: {e}", p.shown()));
    let meta = look(path)?;
    if (folder && !meta.is_dir()) || (!folder && !meta.is_file()) {
        return Err(format!("{} is not part of a download BeastQuest made", path.shown()));
    }
    #[cfg(all(unix, not(target_os = "android")))]
    {
        use std::os::unix::fs::MetadataExt;
        let library = std::fs::metadata(root).map_err(|e| format!("could not look at {}: {e}", root.shown()))?;
        // SAFETY: geteuid takes nothing, changes nothing and cannot fail.
        let me = unsafe { libc::geteuid() };
        // Some outside drives show every file as open to all; then the library is open too.
        if meta.uid() != me || meta.mode() & 0o022 & !library.mode() != 0 {
            return Err(format!("another account could have changed {}, so it was not used", path.shown()));
        }
    }
    #[cfg(not(all(unix, not(target_os = "android"))))]
    let _ = root;
    Ok(())
}

/// Makes one new folder that only this account can open. Fails if something is there already.
fn make_private_dir(path: &Path) -> std::io::Result<()> {
    let mut dir = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(path)
}

/// The SHA-256 each library file has in `index`, by path.
fn hashes_of(index: &ScriptIndex) -> HashMap<String, String> {
    let scripts = index.entries.iter().map(|e| (e.path.clone(), e.sha256.clone()));
    let data = index.data_files.iter().map(|d| (d.path.clone(), d.sha256.clone()));
    scripts.chain(data).collect()
}

/// The hashes from the index file at `path`, or none when there is no index there.
fn index_hashes(path: &Path) -> Result<HashMap<String, String>, String> {
    match files::read_text_limited(path, files::MAX_INDEX_BYTES) {
        Ok(text) => Ok(hashes_of(&parse_index(&text)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(e) => Err(format!("could not read {}: {e}", path.shown())),
    }
}

/// The SHA-256 of the file at `path`.
fn hash_of(path: &Path) -> Result<String, String> {
    files::read_limited(path, files::MAX_SCRIPT_BYTES)
        .map(|b| sha256_hex(&b))
        .map_err(|e| format!("could not read {}: {e}", path.shown()))
}

/// Undoes the moves of a run whose new index never took over. A move counts as made once its
/// staged file has left `new/`. Every move must belong to this run: a replaced file is one the
/// library's index lists, an added file one the run's own index lists. A file the owner changed
/// since is left as it is.
fn roll_back(root: &Path, run_dir: &Path, moves: &[Move]) -> Result<usize, String> {
    if moves.is_empty() {
        return Ok(0);
    }
    let new = index_hashes(&run_dir.join("index.json"))?;
    // A library without a readable index had no files to replace.
    let old = if moves.iter().any(|m| m.had_old) { index_hashes(&root.join("index.json"))? } else { HashMap::new() };
    for m in moves {
        if !safe_rel(&m.path) {
            return Err(format!("refused an unsafe path: {}", m.path));
        }
        if !new.contains_key(&m.path) || (m.had_old && !old.contains_key(&m.path)) {
            return Err(format!("the record of the last download names a file that was not part of it: {}", m.path));
        }
    }
    let mut n = 0;
    for m in moves.iter().rev() {
        let at = spot(root, &m.path)?;
        let live = root.join(&m.path);
        if m.had_old {
            let backup = run_dir.join("backup").join(&m.path);
            match spot(run_dir, &format!("backup/{}", m.path))? {
                Spot::Free => continue,
                Spot::Other => return Err(format!("could not put back {}: its copy is not a file", m.path)),
                Spot::File => {}
            }
            if at == Spot::Other {
                return Err(format!("could not put back {}: a link or a folder is in its place", m.path));
            }
            if at == Spot::File && hash_of(&live)? != new[&m.path] {
                if hash_of(&backup)? != old[&m.path] {
                    return Err(format!("{} was changed twice during the download", m.path));
                }
                continue;
            }
            std::fs::rename(&backup, &live)
                .map_err(|e| format!("could not put back {}: {e}", m.path))?;
            n += 1;
        } else if at == Spot::File
            && spot(run_dir, &format!("new/{}", m.path))? == Spot::Free
            && hash_of(&live)? == new[&m.path]
        {
            // A file this update added: take it out again, and any folder it made.
            std::fs::remove_file(&live)
                .map_err(|e| format!("could not take back {}: {e}", m.path))?;
            let mut dir = live.parent();
            while let Some(d) = dir {
                if d == root || std::fs::remove_dir(d).is_err() {
                    break;
                }
                dir = d.parent();
            }
            n += 1;
        }
    }
    Ok(n)
}

/// Applies a downloaded source archive to the library at `root`. On any failure the library is
/// left exactly as it was. `state_path` is where approvals are saved: an update that adds or
/// changes C# scripts takes back "Don't ask again" there. `fault` is for tests.
pub fn apply_update(
    root: &Path,
    repo: &str,
    commit: &str,
    zip_bytes: &[u8],
    state_path: &Path,
    fault: FaultPoint,
) -> Result<UpdateReport, String> {
    check_repo_name(repo)?;
    if !is_commit(commit) {
        return Err("not a commit".into());
    }
    let _held = hold_library();
    recover_held(root)?;
    let raw = files::read_text_limited(&root.join("index.json"), files::MAX_INDEX_BYTES)
        .map_err(|e| format!("could not read the library index: {e}"))?;
    let index: ScriptIndex = parse_index(&raw).map_err(|e| format!("library index: {e}"))?;
    let Some(src_pos) = index
        .sources
        .iter()
        .position(|s| s.repo.eq_ignore_ascii_case(repo))
    else {
        return Err(format!("{repo} is not a source of this library"));
    };
    let files = read_archive(repo, commit, zip_bytes)?;
    swap_in(root, index, src_pos, repo, commit, &files, state_path, fault)
}

/// Puts the first download of an offered source into the library at `root`, making the library
/// when there is none. A source already in the library is updated instead. On any failure the
/// library is left exactly as it was, or still missing. `fault` is for tests.
pub fn install_source(
    root: &Path,
    source: &OfferedSource,
    commit: &str,
    zip_bytes: &[u8],
    state_path: &Path,
    fault: FaultPoint,
) -> Result<UpdateReport, String> {
    let repo = source.repo;
    check_repo_name(repo)?;
    if !is_commit(commit) {
        return Err("not a commit".into());
    }
    let _held = hold_library();
    recover_held(root)?;
    let index_path = root.join("index.json");
    let mut unreadable = None;
    let mut index = match files::read_limited(&index_path, files::MAX_INDEX_BYTES) {
        Ok(raw) => match std::str::from_utf8(&raw).map_err(|e| e.to_string()).and_then(parse_index) {
            Ok(index) => index,
            Err(_) => {
                unreadable = Some(raw);
                empty_index()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => empty_index(),
        Err(e) => return Err(format!("could not read the library index: {e}")),
    };
    if let Some(pos) = index.sources.iter().position(|s| s.repo.eq_ignore_ascii_case(repo)) {
        let files = read_archive(repo, commit, zip_bytes)?;
        return swap_in(root, index, pos, repo, commit, &files, state_path, fault);
    }
    let files = read_archive(repo, commit, zip_bytes)?;
    if files.is_empty() {
        return Err("the download holds no scripts BeastQuest can read".into());
    }
    index.sources.push(SourceRepo {
        repo: repo.to_string(),
        url: source.url(),
        commit: String::new(),
    });
    let src_pos = index.sources.len() - 1;
    // The old index is copied before anything else is written, and never overwrites a copy.
    let old_index = match &unreadable {
        Some(raw) => Some(keep_old_index(root, raw)?),
        None => None,
    };
    let made = missing_folders(root);
    match swap_in(root, index, src_pos, repo, commit, &files, state_path, fault) {
        Ok(mut report) => {
            report.old_index = old_index;
            Ok(report)
        }
        Err(e) => {
            if !fault.crash {
                if let Some(name) = old_index {
                    let _ = std::fs::remove_file(root.join(name));
                }
                // Only empty folders go, and only ones this download made.
                for dir in made {
                    let _ = std::fs::remove_dir(dir);
                }
            }
            Err(e)
        }
    }
}

fn empty_index() -> ScriptIndex {
    ScriptIndex {
        version: INDEX_VERSION,
        generated: String::new(),
        sources: Vec::new(),
        entries: Vec::new(),
        data_files: Vec::new(),
    }
}

/// Copies an index that could not be read to a new name beside it; returns the name.
fn keep_old_index(root: &Path, raw: &[u8]) -> Result<String, String> {
    use std::io::Write;
    for n in 1..1000 {
        let name = format!("index-unreadable-{n}.json");
        match std::fs::File::create_new(root.join(&name)) {
            Ok(mut f) => {
                f.write_all(raw).map_err(|e| format!("could not keep the old index: {e}"))?;
                return Ok(name);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("could not keep the old index: {e}")),
        }
    }
    Err("could not keep the old index: too many copies are there already".into())
}

/// `dir` and the folders above it that do not exist yet, innermost first.
fn missing_folders(dir: &Path) -> Vec<PathBuf> {
    dir.ancestors()
        .take_while(|d| !d.as_os_str().is_empty() && !d.exists())
        .map(Path::to_path_buf)
        .collect()
}

/// Stages checked files, swaps them in, and undoes everything on a failure.
#[allow(clippy::too_many_arguments)]
fn swap_in(
    root: &Path,
    index: ScriptIndex,
    src_pos: usize,
    repo: &str,
    commit: &str,
    files: &BTreeMap<String, Vec<u8>>,
    state_path: &Path,
    fault: FaultPoint,
) -> Result<UpdateReport, String> {
    let from = index.sources[src_pos].commit.clone();
    spot(root, &format!("{STAGING_DIR}/run"))?;
    let run_dir = root
        .join(STAGING_DIR)
        .join(format!("{}-{}", &commit[..12], std::process::id()));
    std::fs::create_dir_all(root).map_err(|e| format!("could not make the library folder: {e}"))?;
    let staging = root.join(STAGING_DIR);
    match make_private_dir(&staging) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => check_ours(root, &staging, true)?,
        made => made.map_err(|e| format!("could not make the staging folder: {e}"))?,
    }
    // A new folder each time: nothing that was there before is ever taken for this download's.
    make_private_dir(&run_dir)
        .and_then(|()| make_private_dir(&run_dir.join("new")))
        .map_err(|e| format!("could not make the staging folder: {e}"))?;
    let result = stage_and_swap(root, &run_dir, index, src_pos, repo, commit, files, state_path, fault);
    match result {
        Ok(mut report) => {
            report.from = from;
            let _ = std::fs::remove_dir_all(&run_dir);
            let _ = std::fs::remove_dir(root.join(STAGING_DIR));
            // The library is updated; bring the item index up to date with the lexical pass.
            report.item_index = match item_index::refresh(root, Some(&item_index::data_dir_for(root))) {
                Ok(Some(built)) => Some(built.message()),
                Ok(None) => None,
                Err(e) => Some(format!("The item index was not rebuilt ({e}); search uses the old one until the next load.")),
            };
            Ok(report)
        }
        Err(e) if fault.crash => Err(e),
        Err(e) => {
            let undo = undo_run(root, &run_dir);
            let _ = std::fs::remove_dir(root.join(STAGING_DIR));
            match undo {
                Ok(_) => Err(format!("{e}. The library was left as it was.")),
                Err(u) => Err(format!("{e}. Putting files back also failed: {u}")),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stage_and_swap(
    root: &Path,
    run_dir: &Path,
    mut index: ScriptIndex,
    src_pos: usize,
    repo: &str,
    commit: &str,
    files: &BTreeMap<String, Vec<u8>>,
    state_path: &Path,
    fault: FaultPoint,
) -> Result<UpdateReport, String> {
    let mut report = UpdateReport {
        repo: repo.to_string(),
        to: commit.to_string(),
        ..UpdateReport::default()
    };
    let rdir = repo_dir(repo);
    let old_commit = index.sources[src_pos].commit.clone();
    let old_hashes = hashes_of(&index);
    let hashes: HashMap<&str, String> = files.iter().map(|(rel, b)| (rel.as_str(), sha256_hex(b))).collect();
    // This source's copies of other sources' scripts: only the ones that still match stay named.
    for e in index.entries.iter_mut() {
        let sha = e.sha256.clone();
        drop_copies(e, |l| l.repo.eq_ignore_ascii_case(repo) && hashes.get(l.path.as_str()) != Some(&sha));
    }
    let mut by_rel: HashMap<(ScriptFormat, String), usize> = HashMap::new();
    let mut by_hash: HashMap<(ScriptFormat, String), usize> = HashMap::new();
    for (i, e) in index.entries.iter().enumerate() {
        if e.source_repo.eq_ignore_ascii_case(repo) {
            by_rel.insert((e.format, e.original_path.clone()), i);
            // About to hold other bytes, so nothing in this download is a copy of it.
            if hashes.get(e.original_path.as_str()).is_some_and(|h| *h != e.sha256) {
                continue;
            }
        }
        by_hash.entry((e.format, e.sha256.clone())).or_insert(i);
    }

    let mut staged: Vec<Staged> = Vec::new();
    let mut seen_rel = std::collections::HashSet::new();
    let mut seen_data = false;
    for (rel, bytes) in files {
        if is_data_file(repo, rel) {
            seen_data = true;
            if let Some(s) = stage_data_file(root, run_dir, &index, repo, commit, rel, bytes, &mut report)? {
                staged.push(s);
            }
            continue;
        }
        let Some(format) = format_for(repo, rel) else {
            continue;
        };
        seen_rel.insert((format, rel.clone()));
        let hash = hashes[rel.as_str()].clone();
        let text = String::from_utf8_lossy(bytes);
        if let Some(&i) = by_rel.get(&(format, rel.clone())) {
            let old = &index.entries[i];
            if old.sha256 == hash {
                report.unchanged += 1;
                continue;
            }
            if !safe_rel(&old.path) {
                return Err(format!("refused an unsafe library path: {}", old.path));
            }
            // The owner edited the file in the library, or put a link there: never overwrite it.
            // One that can't be read may hold an edit too.
            if edited(root, &old.path, &old.sha256)? {
                report.kept_edited.push(old.path.clone());
                continue;
            }
            let meta = read_meta(format, &text, rel);
            let mut entry = old.clone();
            // The other sources' copies were of the old bytes.
            drop_copies(&mut entry, |_| true);
            entry.title = meta.title;
            entry.author = meta.author;
            entry.description = meta.description;
            entry.keywords = meta.keywords;
            entry.sha256 = hash;
            entry.size = bytes.len() as u64;
            entry.commit = commit.to_string();
            let p = run_dir.join("new").join(&old.path);
            write_staged(&p, bytes)?;
            staged.push(Staged {
                rel: old.path.clone(),
                record: Record::Script(entry),
                bytes_path: Some(p),
            });
            report.updated += 1;
            continue;
        }
        if let Some(&i) = by_hash.get(&(format, hash.clone())) {
            if i != usize::MAX {
                let loc = Location {
                    repo: repo.to_string(),
                    path: rel.clone(),
                };
                let e = &mut index.entries[i];
                if !e.also_in.contains(&loc) {
                    e.also_in.push(loc);
                }
                if !e.tags.iter().any(|t| t.eq_ignore_ascii_case(repo)) {
                    e.tags.push(repo.to_string());
                }
            }
            report.unchanged += 1;
            continue;
        }
        let lib_rel = format!("{}/{rdir}/{rel}", format_tag(format));
        if !safe_rel(&lib_rel) {
            return Err(format!("refused an unsafe path: {lib_rel}"));
        }
        let there = spot(root, &lib_rel)?;
        let in_place = there == Spot::File && same_bytes(&root.join(&lib_rel), &hash);
        if !in_place && there != Spot::Free {
            // Not these bytes and not in the index: leave it alone.
            report.kept_edited.push(lib_rel);
            continue;
        }
        let meta = read_meta(format, &text, rel);
        let category = category::derive_category(rel, &meta.title, &meta.keywords);
        let mut tags = meta.keywords.clone();
        tags.extend(folder_tags(rel));
        tags.push(repo.to_string());
        tags.push(meta.author.clone());
        let entry = IndexEntry {
            id: format!("{}:{rdir}/{rel}", format_tag(format)),
            title: meta.title,
            format,
            category: category.label().to_string(),
            tags: unique_caseless(tags),
            keywords: meta.keywords,
            source_repo: repo.to_string(),
            author: meta.author,
            description: meta.description,
            path: lib_rel.clone(),
            original_path: rel.clone(),
            sha256: hash.clone(),
            size: bytes.len() as u64,
            runnable: format == ScriptFormat::Gbot,
            also_in: Vec::new(),
            commit: commit.to_string(),
        };
        let bytes_path = stage_unless(in_place, run_dir, &lib_rel, bytes)?;
        by_hash.insert((format, hash), usize::MAX);
        staged.push(Staged {
            rel: lib_rel,
            record: Record::Script(entry),
            bytes_path,
        });
        report.added += 1;
    }
    report.gone_upstream = by_rel.keys().filter(|k| !seen_rel.contains(*k)).count();
    if !seen_data && index.data_files.iter().any(|d| d.source_repo.eq_ignore_ascii_case(repo)) {
        report.gone_upstream += 1;
    }

    // The new index, built and checked before anything moves.
    index.version = INDEX_VERSION;
    index.sources[src_pos].commit = commit.to_string();
    for e in index.entries.iter_mut() {
        if e.source_repo.eq_ignore_ascii_case(repo) && e.commit.is_empty() {
            e.commit = old_commit.clone();
        }
    }
    let pos: HashMap<String, usize> = index
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect();
    for s in &staged {
        match &s.record {
            Record::Script(entry) => match pos.get(&entry.id) {
                Some(&i) => index.entries[i] = entry.clone(),
                None => index.entries.push(entry.clone()),
            },
            Record::Data(data) => match index.data_files.iter_mut().find(|d| d.path == data.path) {
                Some(d) => *d = data.clone(),
                None => index.data_files.push(data.clone()),
            },
        }
    }
    index.generated = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let staged_index = run_dir.join("index.json");
    write_json_atomic(&staged_index, &index)?;
    std::fs::write(run_dir.join("index.csv"), index_csv(&index.entries))
        .map_err(|e| format!("could not stage the index: {e}"))?;
    let check = std::fs::read_to_string(&staged_index).map_err(|e| e.to_string())?;
    parse_index(&check).map_err(|e| format!("the new index did not check out: {e}"))?;

    // Everything checked out and nothing has moved. New or changed C# scripts must ask before
    // they run, so an earlier "Don't ask again" ends here; if that can't be saved, nothing lands.
    if staged.iter().any(|s| matches!(&s.record, Record::Script(e) if e.format == ScriptFormat::SkuaCs)) {
        sources::take_back_library_trust(state_path)?;
    }

    // The whole plan is written once, before the first move. What was moved shows in the folders.
    let moving: Vec<(&Staged, &PathBuf)> =
        staged.iter().filter_map(|s| Some((s, s.bytes_path.as_ref()?))).collect();
    let mut journal = Journal { version: 1, moves: Vec::new() };
    for (s, _) in &moving {
        let had_old = match spot(root, &s.rel)? {
            Spot::Free => false,
            Spot::File if old_hashes.contains_key(&s.rel) => true,
            _ => return Err(changed_meanwhile(&s.rel)),
        };
        journal.moves.push(Move { path: s.rel.clone(), had_old });
    }
    write_json_atomic(&run_dir.join(JOURNAL_FILE), &journal)?;
    for (n, ((s, bytes_path), m)) in moving.iter().zip(&journal.moves).enumerate() {
        if fault.after_moves == Some(n) {
            return Err("the update was interrupted".into());
        }
        let live = root.join(&s.rel);
        if spot(root, &s.rel)? != (if m.had_old { Spot::File } else { Spot::Free }) {
            return Err(changed_meanwhile(&s.rel));
        }
        if let Some(parent) = live.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("could not make a folder: {e}"))?;
        }
        if m.had_old {
            let backup = run_dir.join("backup").join(&s.rel);
            if let Some(parent) = backup.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("could not make a folder: {e}"))?;
            }
            std::fs::rename(&live, &backup)
                .map_err(|e| format!("could not move {}: {e}", s.rel))?;
            // Checked once it is out of reach: an edit made since the first look is put back.
            if !same_bytes(&backup, &old_hashes[&s.rel]) {
                return Err(changed_meanwhile(&s.rel));
            }
        }
        std::fs::rename(bytes_path, &live)
            .map_err(|e| format!("could not place {}: {e}", s.rel))?;
    }
    if fault.after_moves == Some(moving.len()) {
        return Err("the update was interrupted".into());
    }
    // Commit point: the index rename. It is also what recovery goes by (see `undo_run`).
    std::fs::rename(&staged_index, root.join("index.json"))
        .map_err(|e| format!("could not place the new index: {e}"))?;
    let _ = std::fs::rename(run_dir.join("index.csv"), root.join("index.csv"));
    if fault.after_moves == Some(moving.len() + 1) {
        return Err("the update was interrupted".into());
    }
    Ok(report)
}

fn changed_meanwhile(rel: &str) -> String {
    format!("{rel} was changed while the update was running")
}

/// Stages the community skill file under the same rules as a script: unchanged bytes are left,
/// a copy the owner edited (or one the index does not know) is never overwritten.
#[allow(clippy::too_many_arguments)]
fn stage_data_file(
    root: &Path,
    run_dir: &Path,
    index: &ScriptIndex,
    repo: &str,
    commit: &str,
    rel: &str,
    bytes: &[u8],
    report: &mut UpdateReport,
) -> Result<Option<Staged>, String> {
    let hash = sha256_hex(bytes);
    let lib_rel = format!(
        "{}/{}/{rel}",
        format_tag(ScriptFormat::SkuaCs),
        repo_dir(repo)
    );
    if !safe_rel(&lib_rel) {
        return Err(format!("refused an unsafe path: {lib_rel}"));
    }
    let mut in_place = false;
    match index.data_files.iter().find(|d| d.path == lib_rel) {
        Some(old) if old.sha256 == hash => {
            report.unchanged += 1;
            return Ok(None);
        }
        Some(old) => {
            if edited(root, &old.path, &old.sha256)? {
                report.kept_edited.push(old.path.clone());
                return Ok(None);
            }
            report.updated += 1;
        }
        None => {
            let there = spot(root, &lib_rel)?;
            in_place = there == Spot::File && same_bytes(&root.join(&lib_rel), &hash);
            if !in_place && there != Spot::Free {
                report.kept_edited.push(lib_rel);
                return Ok(None);
            }
            report.added += 1;
        }
    }
    report.data_changed.push(lib_rel.clone());
    let bytes_path = stage_unless(in_place, run_dir, &lib_rel, bytes)?;
    Ok(Some(Staged {
        rel: lib_rel.clone(),
        record: Record::Data(DataFile {
            path: lib_rel,
            original_path: rel.to_string(),
            source_repo: repo.to_string(),
            sha256: hash,
            size: bytes.len() as u64,
            commit: commit.to_string(),
        }),
        bytes_path,
    }))
}

/// Whether the file at `path` holds exactly the bytes with this SHA-256.
fn same_bytes(path: &Path, hash: &str) -> bool {
    hash_of(path).is_ok_and(|h| h == hash)
}

/// Whether something other than the file the index lists stands at `rel`: an edit, a link, or a
/// file that can't be read to tell. A missing file is not an edit.
fn edited(root: &Path, rel: &str, listed: &str) -> Result<bool, String> {
    Ok(match spot(root, rel)? {
        Spot::Free => false,
        Spot::Other => true,
        Spot::File => !same_bytes(&root.join(rel), listed),
    })
}

/// Forgets the other places `entry` was found that `gone` picks, and the tags they gave it.
fn drop_copies(entry: &mut IndexEntry, gone: impl Fn(&Location) -> bool) {
    let (out, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut entry.also_in).into_iter().partition(|l| gone(l));
    entry.also_in = stay;
    for l in out {
        let named = |repo: &str| repo.eq_ignore_ascii_case(&l.repo);
        if !named(&entry.source_repo) && !entry.also_in.iter().any(|s| named(&s.repo)) {
            entry.tags.retain(|t| !named(t));
        }
    }
}

/// Stages `bytes` for `lib_rel`, unless the same bytes are already in place.
fn stage_unless(in_place: bool, run_dir: &Path, lib_rel: &str, bytes: &[u8]) -> Result<Option<PathBuf>, String> {
    if in_place {
        return Ok(None);
    }
    let p = run_dir.join("new").join(lib_rel);
    write_staged(&p, bytes)?;
    Ok(Some(p))
}

fn write_staged(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not stage a file: {e}"))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("could not stage a file: {e}"))
}

#[cfg(test)]
mod tests;
