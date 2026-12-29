//! One record for every run: who started it, how it ended and why, and what it did.
//!
//! Every run (a `.gbot`, a quest chain or a C# script the helper runs) gets a run id and an
//! [`RunOrigin`] when it starts, set by the path the start came through and never by a client.
//! `bot.started` carries both. When the run ends, `bot.stopped` carries its [`RunRecord`]: the
//! [`RunOutcome`], a reason in plain words, the duration and the totals. The same record is
//! saved as one small JSON file in `<data>/runs/` ([`RunStore`]), written to a temporary file
//! and renamed, so a crash never leaves a broken record. The folder keeps the last
//! [`KEEP_RUNS`] runs and, apart from them, the last [`KEEP_REFUSED`] refused starts, each for
//! at most [`KEEP_FOR`]; a start refused again and again is recorded once ([`RefusalGate`]), so
//! refusals can neither push real runs out nor flood `bot.stopped`.
//!
//! Records and event payloads hold no login name, password, IP address or file path: every
//! text in them goes through a [`Scrubber`], which knows the tab's own login name, server
//! address and script file, and also cuts any path, IPv4 or IPv6 address or credential it
//! finds.
//!
//! The payload builders for the events later work publishes (`bot.stalled`, `bot.recovery`,
//! `bot.recovered`, `bot.goal`, `combat.message`, `game.build_changed`, `health.result`, `schedule.task`,
//! `queue.member`, `route.state`) live here too, so every publisher sends the documented shape.
//! Every builder runs only inside an `EventHub::publish` closure: nothing is built when nobody
//! listens. The kinds that belong to no tab go out on the app hub (`control::app_events`).

use crate::control::events::{EventHub, EventKind};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The record format. A reader skips records with a version it does not know.
pub const RECORD_VERSION: u32 = 1;
/// How many run records the folder keeps (runs that started; refused starts are kept apart).
pub const KEEP_RUNS: usize = 500;
/// How many refused starts the folder keeps, on top of the runs.
pub const KEEP_REFUSED: usize = 50;
/// The same refusal again within this time is not recorded or sent again.
pub const REFUSAL_REPEAT_QUIET: Duration = Duration::from_secs(60);
/// At most this many refused starts are recorded and sent per tab in [`REFUSAL_WINDOW`].
pub const REFUSALS_PER_WINDOW: usize = 6;
pub const REFUSAL_WINDOW: Duration = Duration::from_secs(60);
/// How long a run record is kept.
pub const KEEP_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A temporary file older than this was left by a writer that died; it is removed.
const STALE_TEMP: Duration = Duration::from_secs(10 * 60);
/// Longest reason kept, in characters.
pub const REASON_MAX: usize = 400;
/// Longest script name kept, in characters.
pub const NAME_MAX: usize = 120;
/// Longest game text kept in `combat.message`, in characters.
pub const MESSAGE_MAX: usize = 300;
/// Longest game build name kept, in characters.
pub const BUILD_MAX: usize = 64;
/// Goals one run keeps track of.
const GOALS_MAX: usize = 200;
/// Most failures `health.result` lists.
pub const HEALTH_FAILURES_MAX: usize = 20;
/// Text longer than this is cut before it is scrubbed (the result is cut far shorter).
const INPUT_MAX: usize = 16 * 1024;

macro_rules! named_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// The name on the control protocol and in run records.
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }
        }
    };
}

named_enum! {
    /// Who started a run. The calling path decides it, never a parameter a client sends.
    RunOrigin {
        /// The owner, from the app's own buttons, hotkeys or windows.
        Owner => "owner",
        /// A control client (`bot.start`, `scripts.run`).
        Agent => "agent",
        /// A scheduled task.
        Scheduler => "scheduler",
        /// An army queue turn.
        Queue => "queue",
        /// The phone remote.
        Remote => "remote",
        /// A recovery restart.
        Watchdog => "watchdog",
    }
}

named_enum! {
    /// How a run ended. Recovery, the login gate and script questions set `data_problem`,
    /// `route_down`, `login_failed` and `needs_you` once they land; the names are fixed here so
    /// every reader knows the whole set.
    RunOutcome {
        /// The script reached its end (its Stop step) or stopped itself.
        Finished => "finished",
        /// Stop was pressed, the tab closed, another script was loaded, or a control client
        /// asked it to stop.
        StoppedByOwner => "stopped_by_owner",
        /// A BeastQuest rule ended it: the trade gate refused a step, a quest chain step check
        /// failed, a script it starts was refused, game staff came into the map, or the AI
        /// switch was turned off.
        StoppedByRule => "stopped_by_rule",
        /// The run made no progress and nothing brought it back.
        StallGaveUp => "stall_gave_up",
        /// The script's data no longer matches the game (a renamed monster, a changed quest),
        /// so recovery stopped it for a report instead of relogging.
        DataProblem => "data_problem",
        /// The game logged out or lost its connection and the run could not go on.
        Disconnected => "disconnected",
        /// The proxy route stayed down longer than a run waits for it.
        RouteDown => "route_down",
        /// A relog was tried and did not get back into the game.
        LoginFailed => "login_failed",
        /// An unattended run met something only the owner can answer (a question with no
        /// saved answer, a login it may not make).
        NeedsYou => "needs_you",
        /// The run never started: a check before the start said no (approval, login, the
        /// trade grant, a C# script running). Waiting for an approval is `refused` too.
        Refused => "refused",
        /// Anything else: the run ended for a reason BeastQuest did not expect.
        Error => "error",
    }
}

named_enum! {
    /// What kind of steps ran.
    RunKind {
        Gbot => "gbot",
        QuestChain => "quest_chain",
        /// A Skua C# script run by the C# helper.
        SkuaCs => "skua_cs",
    }
}

named_enum! {
    /// The proxy route as the gate sees it (`route.state`).
    RouteState {
        /// No proxy is set and none is required: the game connects directly.
        Direct => "direct",
        /// A check of the route is running.
        Checking => "checking",
        /// The last check passed: traffic goes through the proxy.
        Safe => "safe",
        /// The game is blocked until the route is safe again.
        Blocked => "blocked",
    }
}

impl From<crate::privacy::Phase> for RouteState {
    fn from(phase: crate::privacy::Phase) -> Self {
        match phase {
            crate::privacy::Phase::Direct => RouteState::Direct,
            crate::privacy::Phase::Checking => RouteState::Checking,
            crate::privacy::Phase::Safe => RouteState::Safe,
            crate::privacy::Phase::Blocked => RouteState::Blocked,
        }
    }
}

named_enum! {
    /// One step of the recovery ladder (`bot.recovery`, `bot.recovered`).
    RecoveryRung {
        /// Respawn, cancel the target, jump to a spawn pad or the hunt target's cell.
        Unstick => "unstick",
        /// Join the map again.
        Rejoin => "rejoin",
        /// Log in again with the login the tab already holds.
        Relog => "relog",
        /// Restart the game in the tab.
        RestartGame => "restart_game",
        /// Start the script again from its first step under the same approval.
        RestartScript => "restart_script",
    }
}

named_enum! {
    /// Where the text of a `combat.message` was read.
    MessageSource {
        /// A warning the game showed on screen.
        Warning => "warning",
        /// A monster animation's message (boss text).
        Animation => "animation",
        /// A zone or area message.
        Zone => "zone",
        /// Any other server message.
        Server => "server",
    }
}

named_enum! {
    /// A scheduled task's state (`schedule.task`).
    TaskState {
        Due => "due",
        Started => "started",
        Skipped => "skipped",
        Missed => "missed",
        /// The tab is logged out and the task may not log in by itself.
        NeedsLogin => "needs_login",
        Finished => "finished",
        Failed => "failed",
    }
}

named_enum! {
    /// An army queue member's state (`queue.member`).
    MemberState {
        Waiting => "waiting",
        LoggingIn => "logging_in",
        Running => "running",
        Done => "done",
        Failed => "failed",
        Skipped => "skipped",
    }
}

/// What a run did. `kills` and `drops` count every monster death and drop message the tab saw
/// while the run went on; the goal is the last hunt step's item count and target when known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTotals {
    pub kills: u64,
    pub drops: u64,
    pub deaths: u32,
    pub relogs: u32,
    pub recoveries: u32,
    pub goal_have: Option<i64>,
    pub goal_need: Option<i64>,
}

/// Returns a stable, opaque 16-hex-char identifier for an account name so run history can be
/// separated per account without storing login or character names on disk.
pub fn account_hash(username: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    let normalized = username.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(b"beastquest-account-v1:");
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    Some(out)
}

/// The opaque per-account identifier for the character currently logged in on `bot`, if any.
pub fn bot_account_hash(bot: &crate::Bot) -> Option<String> {
    account_hash(&bot.state.username_lower())
}

/// One finished (or refused) run, as saved and as `bot.stopped` carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub version: u32,
    pub run_id: String,
    pub origin: RunOrigin,
    /// Opaque per-account hash saved locally so Farm can show each account's own recent scripts.
    /// Stripped from `bot.stopped` wire events and absent on legacy records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The script's file or chain name, no folder; scrubbed.
    pub name: String,
    pub kind: RunKind,
    /// The first 12 hex digits of the approval key, `None` for steps built by hand.
    pub approval: Option<String>,
    /// UTC, RFC 3339, whole seconds.
    pub started_at: String,
    pub ended_at: String,
    pub duration_s: u64,
    pub outcome: RunOutcome,
    /// Plain words; scrubbed.
    pub reason: String,
    pub totals: RunTotals,
}

impl RunRecord {
    /// The `bot.stopped` payload: the record and the fields that hold outside text.
    /// Local-only account separation hash is intentionally omitted from wire events.
    pub fn stopped_payload(&self) -> Value {
        #[cfg(test)]
        build_count::note(&self.run_id);
        let mut v = serde_json::to_value(self).unwrap_or_else(|_| json!({}));
        if let Value::Object(m) = &mut v {
            m.remove("account");
            m.insert("untrusted_paths".into(), json!(["/name", "/reason"]));
        }
        v
    }
}

// ------------------------------------------------------------------------------- scrubbing

/// Markers put in the place of what was cut. A control character can never come from the
/// text itself (they are removed first), so the markers cannot be forged or matched again.
const CUT_NAME: &str = "\u{1}n\u{1}";
const CUT_IP: &str = "\u{1}i\u{1}";
const CUT_PATH: &str = "\u{1}p\u{1}";

/// Cuts identity out of text: the login names, addresses, paths and words it was told about,
/// and any path, IPv4 or IPv6 address, email address or credential it finds on its own.
#[derive(Clone, Debug, Default)]
pub struct Scrubber {
    /// Lowercase; matched anywhere (whole words only when shorter than 4 characters).
    names: Vec<String>,
    /// Lowercase; matched as whole words only.
    words: Vec<String>,
    ips: Vec<String>,
    paths: Vec<String>,
}

fn plain_needle(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
}

impl Scrubber {
    pub fn new() -> Self {
        Self::default()
    }

    /// A login or character name (in this game they are the same).
    pub fn add_name(&mut self, name: &str) -> &mut Self {
        let n = plain_needle(name).to_ascii_lowercase();
        if n.chars().count() >= 2 && !self.names.contains(&n) {
            self.names.push(n);
        }
        self
    }

    /// A word cut only where it stands on its own (the Mac account name, say).
    pub fn add_word(&mut self, word: &str) -> &mut Self {
        let w = plain_needle(word).to_ascii_lowercase();
        if w.chars().count() >= 2 && !self.words.contains(&w) {
            self.words.push(w);
        }
        self
    }

    pub fn add_ip(&mut self, ip: &str) -> &mut Self {
        let ip = plain_needle(ip).to_ascii_lowercase();
        if ip.len() >= 3 && !self.ips.contains(&ip) {
            self.ips.push(ip);
        }
        self
    }

    pub fn add_path(&mut self, path: &Path) -> &mut Self {
        let p = plain_needle(&path.to_string_lossy());
        let p = p.trim_end_matches(['/', '\\']).to_string();
        if p.len() >= 2 && !self.paths.contains(&p) {
            self.paths.push(p);
            self.paths.sort_by_key(|p| std::cmp::Reverse(p.len()));
        }
        self
    }

    pub fn merge(&mut self, other: &Scrubber) {
        for n in &other.names {
            self.add_name(n);
        }
        for w in &other.words {
            self.add_word(w);
        }
        for ip in &other.ips {
            self.add_ip(ip);
        }
        for p in &other.paths {
            self.add_path(Path::new(p));
        }
    }

    /// The tab's identity as it is now: its login name and server address, the script file
    /// and folder it loaded from, the home and data folders and the Mac account's name.
    pub fn for_bot(bot: &crate::Bot) -> Self {
        let mut s = Self::new();
        bot.read_player(|p| {
            s.add_name(&p.username);
            s.add_ip(&p.server_ip);
        });
        if let crate::script_library::gate::Provenance::Gbot { path: Some(p), .. } = bot.runner.provenance() {
            s.add_path(&p);
        }
        if let Some(dir) = bot.runner.loaded_dir() {
            s.add_path(&dir);
        }
        s.add_path(&crate::privacy::data_dir());
        if let Some(home) = dirs::home_dir() {
            if let Some(account) = home.file_name() {
                s.add_word(&account.to_string_lossy());
            }
            s.add_path(&home);
        }
        s
    }

    /// `text` as plain text with no identity in it, at most `max` characters: control
    /// characters become spaces, credentials `[redacted]`, login names `[name]`, addresses
    /// `[ip]` and paths `[path]`.
    pub fn clean(&self, text: &str, max: usize) -> String {
        let plain: String = text
            .chars()
            .take(INPUT_MAX)
            .filter_map(|c| match c {
                '\n' | '\r' | '\t' => Some(' '),
                c if c.is_control() || is_invisible(c) => None,
                c => Some(c),
            })
            .collect();
        let mut out = crate::control::redact::redact(&plain).into_owned();
        for p in &self.paths {
            out = out.replace(p.as_str(), CUT_PATH);
        }
        out = cut_paths(&out);
        for ip in &self.ips {
            out = cut_ascii_ci(&out, ip, CUT_IP, false);
        }
        // IPv6 first, so an IPv4 written inside one (`::ffff:192.0.2.1`) goes with it.
        out = cut_ipv6(&out);
        out = cut_ipv4(&out);
        for n in &self.names {
            out = cut_ascii_ci(&out, n, CUT_NAME, n.chars().count() < 4);
        }
        for w in &self.words {
            out = cut_ascii_ci(&out, w, CUT_NAME, true);
        }
        let out = out
            .replace(CUT_PATH, "[path]")
            .replace(CUT_IP, "[ip]")
            .replace(CUT_NAME, "[name]");
        let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
        cap(&out, max)
    }
}

/// Zero-width and direction-changing characters, which can hide or reorder text.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

fn cap(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(3);
    let mut out: String = text.chars().take(keep).collect();
    out.push_str("...");
    out
}

/// Replaces every ASCII-case-insensitive match of `needle` (already lowercase).
fn cut_ascii_ci(text: &str, needle: &str, with: &str, whole_word: bool) -> String {
    if needle.is_empty() {
        return text.to_string();
    }
    // Lowercasing ASCII keeps every byte where it was, so positions carry over.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(rel) = lower[from..].find(needle) {
        let at = from + rel;
        let end = at + needle.len();
        let free = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        if !whole_word || (free(text[..at].chars().next_back()) && free(text[end..].chars().next())) {
            out.push_str(&text[copied..at]);
            out.push_str(with);
            copied = end;
            from = end;
        } else {
            from = at + lower[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Whether a path may start right after this byte: after anything but a letter, digit, `_` or
/// a path separator. So `3/10` and `and/or` stay, while a path after any other mark is cut:
/// `file:///x/y`, `key:/x/y`, `a|/x/y`, `./x/y`, `>/x/y`, and after any non-ASCII letter.
fn path_lead(c: u8) -> bool {
    !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'/' | b'\\'))
}

/// Characters that end a path.
fn path_end(c: u8) -> bool {
    c.is_ascii_whitespace() || matches!(c, b'"' | b'\'' | b'`' | b'<' | b'>' | b'|' | b',' | b';')
}

/// Length of the path starting `s`, if one starts there: `/a/b`, `~/a`, `C:\a`, `\\host\a`.
fn path_len(s: &[u8]) -> Option<usize> {
    let starts = match s {
        [b'/', ..] => true,
        [b'~', b'/', ..] | [b'\\', b'\\', ..] => true,
        [d, b':', b'\\' | b'/', ..] => d.is_ascii_alphabetic(),
        _ => false,
    };
    if !starts {
        return None;
    }
    let mut end = s.iter().position(|&c| path_end(c)).unwrap_or(s.len());
    while end > 1 && matches!(s[end - 1], b'.' | b')' | b']' | b'}' | b':') {
        end -= 1;
    }
    let token = &s[..end];
    let seps = token.iter().filter(|&&c| c == b'/' || c == b'\\').count();
    // A lone `/x` is not worth cutting; `/a/b` is.
    let enough = if token[0] == b'/' { seps >= 2 && token.len() > 2 } else { token.len() > 2 };
    enough.then_some(end)
}

fn cut_paths(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        if (i == 0 || path_lead(b[i - 1]))
            && let Some(len) = path_len(&b[i..])
        {
            out.push_str(&text[copied..i]);
            out.push_str(CUT_PATH);
            i += len;
            copied = i;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// `a.b.c.d` with four numbers of at most three digits, each at most 255.
fn is_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|n| n <= 255))
}

/// Characters an IPv6 address is written with (an IPv4 tail included).
fn v6_char(c: u8) -> bool {
    c.is_ascii_hexdigit() || c == b':' || c == b'.'
}

/// The IPv6 address at the start of `s`, if one is there: the longest run of address characters
/// that has at least two `:` and a digit (so a word like `a::b` stays) and reads as an address
/// (a `:` or `.` after it is not part of it), plus a zone (`%en0`). Returns its length.
fn ipv6_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let run = b.iter().position(|&c| !v6_char(c)).unwrap_or(b.len());
    let mut end = run;
    while end > 2 {
        let cand = &s[..end];
        if cand.bytes().filter(|&c| c == b':').count() >= 2
            && cand.bytes().any(|c| c.is_ascii_digit())
            && cand.parse::<std::net::Ipv6Addr>().is_ok()
        {
            let mut len = end;
            if end == run && b.get(end) == Some(&b'%') {
                len += 1 + b[end + 1..].iter().take_while(|c| c.is_ascii_alphanumeric()).count();
            }
            return Some(len);
        }
        if !matches!(b[end - 1], b':' | b'.') {
            return None;
        }
        end -= 1;
    }
    None
}

fn cut_ipv6(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        let free = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b':' | b'.' | b'_'));
        if free && v6_char(b[i]) {
            if let Some(len) = ipv6_len(&text[i..]) {
                out.push_str(&text[copied..i]);
                out.push_str(CUT_IP);
                i += len;
                copied = i;
                continue;
            }
            // Skip the rest of this run: an address never starts inside it.
            while i < b.len() && v6_char(b[i]) {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

fn cut_ipv4(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !(b[i - 1].is_ascii_digit() || b[i - 1] == b'.')) {
            let mut end = i;
            while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
                end += 1;
            }
            let run = text[i..end].trim_end_matches('.');
            if is_ipv4(run) {
                out.push_str(&text[copied..i]);
                out.push_str(CUT_IP);
                copied = i + run.len();
            }
            i = end;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

// ------------------------------------------------------------------------------- run ids

/// A new run id: the start time in milliseconds (13 digits, so names sort by start) and 8
/// hex digits that differ for every run, in this process and across processes.
pub fn new_run_id(started: SystemTime) -> String {
    use std::hash::{BuildHasher, Hasher};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    static SEED: std::sync::OnceLock<std::collections::hash_map::RandomState> = std::sync::OnceLock::new();
    let ms = unix_ms(started).min(9_999_999_999_999);
    let mut h = SEED.get_or_init(std::collections::hash_map::RandomState::new).build_hasher();
    h.write_u64(SEQ.fetch_add(1, Ordering::Relaxed));
    h.write_u64(ms);
    format!("{ms:013}-{:08x}", h.finish() as u32)
}

/// Whether `s` has the shape [`new_run_id`] makes (and is therefore safe as a file name).
pub fn is_run_id(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 22
        && b[..13].iter().all(u8::is_ascii_digit)
        && b[13] == b'-'
        && b[14..].iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
}

fn unix_ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn utc(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    chrono::DateTime::from_timestamp(i64::try_from(secs).unwrap_or(0), 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn short_key(key: &str) -> Option<String> {
    let k: String = key.chars().filter(char::is_ascii_hexdigit).take(12).collect::<String>().to_ascii_lowercase();
    (k.len() == 12).then_some(k)
}

// ------------------------------------------------------------------------------- live runs

/// What is known when a run starts.
pub struct RunStart {
    pub origin: RunOrigin,
    pub kind: RunKind,
    /// Opaque account hash (`bot_account_hash(bot)`) for per-account Farm history.
    pub account: Option<String>,
    /// The loaded script's name as the runner holds it (scrubbed before it leaves).
    pub name: String,
    pub approval_key: Option<String>,
    /// How many steps were loaded; `None` for a C# script, whose steps are code.
    pub steps: Option<usize>,
    /// The tab's monster death and drop counters at the start.
    pub kills: u64,
    pub drops: u64,
    pub scrub: Scrubber,
}

/// What is known when a run ends.
pub struct RunEnd {
    /// The outcome when nothing noted one while the run went on.
    pub fallback: (RunOutcome, String),
    /// The tab's monster death and drop counters now.
    pub kills: u64,
    pub drops: u64,
    /// Identity seen at the end (a login during the run, say).
    pub scrub: Scrubber,
}

/// One run while it goes on. The runner thread, its watchdog and the stop paths share it.
pub struct ActiveRun {
    pub run_id: String,
    pub origin: RunOrigin,
    pub kind: RunKind,
    account: Option<String>,
    name: String,
    approval: Option<String>,
    steps: Option<usize>,
    started: Instant,
    started_wall: SystemTime,
    kills0: u64,
    drops0: u64,
    deaths: AtomicU32,
    relogs: AtomicU32,
    recoveries: AtomicU32,
    goal: Mutex<Option<(i64, i64)>>,
    /// Goals this run saw not reached yet, and whether each was told since.
    goals_seen: Mutex<HashMap<String, bool>>,
    /// The first outcome noted wins; once set, later notes are ignored.
    end: Mutex<Option<(RunOutcome, String)>>,
    scrub: Mutex<Scrubber>,
    closed: AtomicBool,
}

impl ActiveRun {
    fn new(start: RunStart, now: Instant, wall: SystemTime) -> Self {
        Self {
            run_id: new_run_id(wall),
            origin: start.origin,
            kind: start.kind,
            account: start.account,
            name: start.name,
            approval: start.approval_key.as_deref().and_then(short_key),
            steps: start.steps,
            started: now,
            started_wall: wall,
            kills0: start.kills,
            drops0: start.drops,
            deaths: AtomicU32::new(0),
            relogs: AtomicU32::new(0),
            recoveries: AtomicU32::new(0),
            goal: Mutex::new(None),
            goals_seen: Mutex::default(),
            end: Mutex::new(None),
            scrub: Mutex::new(start.scrub),
            closed: AtomicBool::new(false),
        }
    }

    /// Records how the run ends. The first note wins; returns whether this one did.
    pub fn note_end(&self, outcome: RunOutcome, reason: impl Into<String>) -> bool {
        let mut end = self.end.lock();
        if end.is_some() {
            return false;
        }
        *end = Some((outcome, reason.into()));
        true
    }

    /// The outcome noted so far.
    pub fn noted(&self) -> Option<RunOutcome> {
        self.end.lock().as_ref().map(|(o, _)| *o)
    }

    pub fn note_death(&self) {
        self.deaths.fetch_add(1, Ordering::AcqRel);
    }

    /// Deaths noted so far in this run.
    pub fn deaths(&self) -> u32 {
        self.deaths.load(Ordering::Acquire)
    }

    /// Monster deaths the tab saw since this run started.
    pub fn kills_so_far(&self, bot: &crate::Bot) -> u64 {
        bot.state.kill_count().saturating_sub(self.kills0)
    }

    pub fn note_relog(&self) {
        self.relogs.fetch_add(1, Ordering::AcqRel);
    }

    pub fn note_recovery(&self) {
        self.recoveries.fetch_add(1, Ordering::AcqRel);
    }

    /// The goal item count and target, when the run knows them.
    pub fn set_goal(&self, have: i64, need: i64) {
        *self.goal.lock() = Some((have, need));
    }

    /// Notes how a goal stands. Answers yes once per goal: when it is reached after the run saw
    /// it not reached.
    pub fn note_goal(&self, key: &str, met: bool) -> bool {
        let mut seen = self.goals_seen.lock();
        match seen.get_mut(key) {
            Some(told) => met && !std::mem::replace(told, *told || met),
            None => {
                if !met && seen.len() < GOALS_MAX {
                    seen.insert(key.to_string(), false);
                }
                false
            }
        }
    }

    /// Notes a goal's count, and publishes `bot.goal` when it was just reached.
    pub fn see_goal(&self, bot: &crate::Bot, what: &str, have: i64, need: i64) {
        // Right after a login the counts read 0 until the game has sent the inventory.
        if bot.state.inventory.read().is_empty() {
            return;
        }
        if self.note_goal(&format!("{}\n{need}", what.to_lowercase()), have >= need) {
            bot.events.publish(crate::control::events::EventKind::BotGoal, || {
                goal_payload(&self.run_id, what, have, need, &self.scrubber())
            });
        }
    }

    /// Whether the run's end was already recorded.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// The identity this run's texts are scrubbed of.
    pub fn scrubber(&self) -> Scrubber {
        self.scrub.lock().clone()
    }

    /// The `bot.started` payload.
    pub fn started_payload(&self) -> Value {
        #[cfg(test)]
        build_count::note(&self.run_id);
        json!({
            "run_id": self.run_id,
            "origin": self.origin,
            "name": self.scrub.lock().clean(&self.name, NAME_MAX),
            "kind": self.kind,
            "approval": self.approval,
            "steps": self.steps,
            "untrusted_paths": ["/name"],
        })
    }

    fn record(&self, end: &RunEnd, now: Instant, wall: SystemTime) -> RunRecord {
        let scrub = {
            let mut s = self.scrub.lock();
            s.merge(&end.scrub);
            s.clone()
        };
        let (outcome, reason) = self.end.lock().clone().unwrap_or_else(|| end.fallback.clone());
        let goal = *self.goal.lock();
        RunRecord {
            version: RECORD_VERSION,
            run_id: self.run_id.clone(),
            origin: self.origin,
            account: self.account.clone(),
            name: scrub.clean(&self.name, NAME_MAX),
            kind: self.kind,
            approval: self.approval.clone(),
            started_at: utc(self.started_wall),
            ended_at: utc(wall),
            duration_s: now.saturating_duration_since(self.started).as_secs(),
            outcome,
            reason: scrub.clean(&reason, REASON_MAX),
            totals: RunTotals {
                kills: end.kills.saturating_sub(self.kills0),
                drops: end.drops.saturating_sub(self.drops0),
                deaths: self.deaths.load(Ordering::Acquire),
                relogs: self.relogs.load(Ordering::Acquire),
                recoveries: self.recoveries.load(Ordering::Acquire),
                goal_have: goal.map(|g| g.0),
                goal_need: goal.map(|g| g.1),
            },
        }
    }
}

/// Holds back refused starts that repeat: the same refusal again within
/// [`REFUSAL_REPEAT_QUIET`] is not recorded, and at most [`REFUSALS_PER_WINDOW`] are recorded per
/// [`REFUSAL_WINDOW`]. A client or script asking to start in a loop gets its answer each time,
/// but makes one record, one `bot.stopped` and one save, not thousands.
#[derive(Default)]
pub struct RefusalGate {
    /// When each recorded refusal in the window was recorded, oldest first.
    recorded: std::collections::VecDeque<Instant>,
    /// The last refusal recorded: what it was and when.
    last: Option<(String, Instant)>,
    /// Refusals held back since the last one recorded.
    held: u64,
}

impl RefusalGate {
    /// Whether a refusal described by `key` at `now` is recorded. Each call that says no is
    /// counted in [`Self::held`].
    pub fn admit(&mut self, key: &str, now: Instant) -> bool {
        while self.recorded.front().is_some_and(|t| now.saturating_duration_since(*t) >= REFUSAL_WINDOW) {
            self.recorded.pop_front();
        }
        let repeat = self
            .last
            .as_ref()
            .is_some_and(|(k, t)| k == key && now.saturating_duration_since(*t) < REFUSAL_REPEAT_QUIET);
        if repeat || self.recorded.len() >= REFUSALS_PER_WINDOW {
            self.held += 1;
            return false;
        }
        self.recorded.push_back(now);
        self.last = Some((key.to_string(), now));
        self.held = 0;
        true
    }

    /// Refusals held back since the last one recorded.
    pub fn held(&self) -> u64 {
        self.held
    }
}

/// The runs of one tab: the one going on now, and where finished runs are saved.
#[derive(Default)]
pub struct RunTracker {
    current: Mutex<Option<Arc<ActiveRun>>>,
    /// How the last run ended (this launch; a start that was refused is no run).
    last: Mutex<Option<RunRecord>>,
    dir: RwLock<Option<PathBuf>>,
    refusals: Mutex<RefusalGate>,
}

impl RunTracker {
    /// Saves records in `dir` instead of the default folder (`None`: the default again).
    pub fn set_dir(&self, dir: Option<PathBuf>) {
        *self.dir.write() = dir;
    }

    /// The folder records go to: the one a test set, else [`RunStore::default_dir`], under the
    /// app's data folder (Application Support on a Mac), never the cache folder.
    pub fn resolved_dir(&self) -> PathBuf {
        self.dir.read().clone().unwrap_or_else(RunStore::default_dir)
    }

    /// Where records are saved: always [`Self::resolved_dir`]. Unit tests save nothing unless
    /// a test set a folder, so a test never writes to the real data folder.
    pub fn store(&self) -> Option<RunStore> {
        if cfg!(test) && self.dir.read().is_none() {
            return None;
        }
        Some(RunStore::new(self.resolved_dir()))
    }

    /// Starts tracking a run; it becomes the current one.
    pub fn begin(&self, start: RunStart, now: Instant, wall: SystemTime) -> Arc<ActiveRun> {
        let run = Arc::new(ActiveRun::new(start, now, wall));
        *self.current.lock() = Some(run.clone());
        run
    }

    /// The record of the run that ended last on this tab.
    pub fn last(&self) -> Option<RunRecord> {
        self.last.lock().clone()
    }

    /// Does `then` if no run goes on; none can start before it is done.
    pub fn when_idle(&self, then: impl FnOnce()) {
        let current = self.current.lock();
        if current.is_none() {
            then();
        }
    }

    pub fn current(&self) -> Option<Arc<ActiveRun>> {
        self.current.lock().clone()
    }

    /// Notes how the current run ends (Stop pressed, tab closed); nothing when none runs.
    pub fn note_current(&self, outcome: RunOutcome, reason: &str) -> bool {
        self.current().is_some_and(|r| r.note_end(outcome, reason))
    }

    /// Ends a run once: builds its record and sends `bot.stopped` (built only when someone
    /// listens). `None` when this run was already ended.
    pub fn finish(
        &self,
        run: &Arc<ActiveRun>,
        end: &RunEnd,
        events: &EventHub,
        now: Instant,
        wall: SystemTime,
    ) -> Option<RunRecord> {
        if run.closed.swap(true, Ordering::AcqRel) {
            return None;
        }
        // Notes after this point have no run to change.
        run.note_end(end.fallback.0, end.fallback.1.clone());
        let record = run.record(end, now, wall);
        {
            let mut cur = self.current.lock();
            if cur.as_ref().is_some_and(|c| Arc::ptr_eq(c, run)) {
                *cur = None;
            }
        }
        *self.last.lock() = Some(record.clone());
        events.publish(EventKind::BotStopped, || record.stopped_payload());
        Some(record)
    }

    /// A run that never started: its record, with the outcome `refused`, and its
    /// `bot.stopped` (no `bot.started` comes before it). `None` when the [`RefusalGate`] held
    /// it back (the same refusal just now, or too many in the window): nothing is sent or saved.
    pub fn refused(&self, start: RunStart, reason: &str, events: &EventHub, now: Instant, wall: SystemTime) -> Option<RunRecord> {
        let key = format!(
            "{}\u{1}{}\u{1}{}\u{1}{}\u{1}{reason}",
            start.origin.as_str(),
            start.kind.as_str(),
            start.name,
            start.approval_key.as_deref().unwrap_or("")
        );
        if !self.refusals.lock().admit(&key, now) {
            return None;
        }
        let kills = start.kills;
        let drops = start.drops;
        let run = Arc::new(ActiveRun::new(start, now, wall));
        let end = RunEnd {
            fallback: (RunOutcome::Refused, reason.to_string()),
            kills,
            drops,
            scrub: Scrubber::new(),
        };
        run.closed.store(true, Ordering::Release);
        run.note_end(RunOutcome::Refused, reason);
        let record = run.record(&end, now, wall);
        events.publish(EventKind::BotStopped, || record.stopped_payload());
        Some(record)
    }

    /// Refused starts held back since the last one recorded.
    pub fn refusals_held(&self) -> u64 {
        self.refusals.lock().held()
    }
}

// ------------------------------------------------------------------------------- the store

#[cfg(test)]
thread_local! {
    /// Set by a test: the writer dies after the temporary file is written, before the rename.
    pub(crate) static DIE_BEFORE_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The folder of saved run records.
pub struct RunStore {
    dir: PathBuf,
}

/// The end of a refused start's file name; a run that started ends in `.json` alone.
const REFUSED_SUFFIX: &str = ".refused";

/// A record's file name: `<run id>.json`, or `<run id>.refused.json` for a refused start.
fn file_name_for(record: &RunRecord) -> String {
    let tag = if record.outcome == RunOutcome::Refused { REFUSED_SUFFIX } else { "" };
    format!("{}{tag}.json", record.run_id)
}

/// The run id in a record's file name, and whether it is a refused start's.
fn record_name(name: &str) -> Option<(&str, bool)> {
    let stem = name.strip_suffix(".json")?;
    let (id, refused) = match stem.strip_suffix(REFUSED_SUFFIX) {
        Some(id) => (id, true),
        None => (stem, false),
    };
    is_run_id(id).then_some((id, refused))
}

fn temp_name(name: &str) -> Option<(&str, bool)> {
    name.strip_prefix('.').and_then(|n| n.strip_suffix(".tmp")).and_then(record_name)
}

fn id_ms(id: &str) -> u64 {
    id[..13].parse().unwrap_or(0)
}

impl RunStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// `<data>/runs`.
    pub fn default_dir() -> PathBuf {
        crate::privacy::data_dir().join("runs")
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Creates the folder (owner only). A symlink in its place is refused.
    fn ensure_dir(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let meta = std::fs::symlink_metadata(&self.dir)?;
        if !meta.file_type().is_dir() {
            return Err(std::io::Error::other("the runs folder is not a plain folder"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o777 != 0o700 {
                std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(())
    }

    /// Saves a record (temporary file, flushed, then renamed over its final name), then
    /// removes what is past the limits.
    pub fn save(&self, record: &RunRecord, now: SystemTime) -> std::io::Result<()> {
        self.write(record)?;
        self.prune(now).map(|_| ())
    }

    fn write(&self, record: &RunRecord) -> std::io::Result<PathBuf> {
        use std::io::Write;
        if !is_run_id(&record.run_id) {
            return Err(std::io::Error::other("not a run id"));
        }
        self.ensure_dir()?;
        let bytes = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
        let name = file_name_for(record);
        let tmp = self.dir.join(format!(".{name}.tmp"));
        let dest = self.dir.join(name);
        {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        #[cfg(test)]
        if DIE_BEFORE_RENAME.with(std::cell::Cell::get) {
            panic!("the writer died between the temporary file and the rename");
        }
        std::fs::rename(&tmp, &dest)?;
        if let Ok(d) = std::fs::File::open(&self.dir) {
            let _ = d.sync_all();
        }
        Ok(dest)
    }

    /// Keeps the newest [`KEEP_RUNS`] runs and, counted apart, the newest [`KEEP_REFUSED`]
    /// refused starts, each younger than [`KEEP_FOR`], and removes temporary files a dead
    /// writer left. Refused starts never push a run out. Only files with a run record's own name
    /// are touched. Returns how many files were removed.
    pub fn prune(&self, now: SystemTime) -> std::io::Result<usize> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let now_ms = unix_ms(now);
        let cutoff = now_ms.saturating_sub(u64::try_from(KEEP_FOR.as_millis()).unwrap_or(u64::MAX));
        let mut runs: Vec<(String, PathBuf)> = Vec::new();
        let mut refused: Vec<(String, PathBuf)> = Vec::new();
        let mut removed = 0;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if let Some((id, was_refused)) = record_name(&name) {
                if was_refused { &mut refused } else { &mut runs }.push((id.to_string(), path));
            } else if temp_name(&name).is_some() {
                let stale = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > STALE_TEMP));
                if stale && std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
        }
        for (mut list, keep) in [(runs, KEEP_RUNS), (refused, KEEP_REFUSED)] {
            list.sort_by(|a, b| b.0.cmp(&a.0));
            for (i, (id, path)) in list.iter().enumerate() {
                if (i >= keep || id_ms(id) < cutoff) && std::fs::remove_file(path).is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    /// The newest records first, at most `limit`. Files that do not read as a record of a
    /// known version are skipped.
    pub fn recent(&self, limit: usize) -> Vec<RunRecord> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut names: Vec<(String, String)> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let id = record_name(&name)?.0.to_string();
                Some((id, name))
            })
            .collect();
        names.sort_by(|a, b| b.0.cmp(&a.0));
        names
            .iter()
            .filter_map(|(_, name)| std::fs::read(self.dir.join(name)).ok())
            .filter_map(|b| serde_json::from_slice::<RunRecord>(&b).ok())
            .filter(|r| r.version == RECORD_VERSION)
            .take(limit)
            .collect()
    }
}

// ------------------------------------------------------------------------------- payloads

/// `bot.stalled`: the progress watch reported a stall. The cause and its tag are the watch's
/// own ([`crate::progress::StallCause`], [`crate::progress::CauseKind`]), the same values
/// `bot.progress` carries in its `stall`.
pub fn stalled_payload(run_id: &str, stall: &crate::progress::StallInfo, reason: &str, scrub: &Scrubber) -> Value {
    #[cfg(test)]
    build_count::note(run_id);
    json!({
        "run_id": run_id,
        "cause": stall.cause,
        "kind": stall.kind,
        "window_s": stall.window_secs,
        "reason": scrub.clean(reason, REASON_MAX),
        "untrusted_paths": ["/reason"],
    })
}

/// `bot.recovery`: a rung was tried. `attempt` counts recoveries in this run, this one
/// included.
pub fn recovery_payload(run_id: &str, rung: RecoveryRung, attempt: u32, reason: &str, scrub: &Scrubber) -> Value {
    #[cfg(test)]
    build_count::note(run_id);
    json!({
        "run_id": run_id,
        "rung": rung,
        "attempt": attempt,
        "reason": scrub.clean(reason, REASON_MAX),
        "untrusted_paths": ["/reason"],
    })
}

/// `bot.recovered`: progress was seen again after a rung.
pub fn recovered_payload(run_id: &str, rung: RecoveryRung, after_s: u64) -> Value {
    #[cfg(test)]
    build_count::note(run_id);
    json!({"run_id": run_id, "rung": rung, "after_s": after_s})
}

/// `bot.goal`: a run reached a goal.
pub fn goal_payload(run_id: &str, what: &str, have: i64, need: i64, scrub: &Scrubber) -> Value {
    #[cfg(test)]
    build_count::note(run_id);
    json!({
        "run_id": run_id,
        "what": scrub.clean(what, NAME_MAX),
        "have": have,
        "need": need,
        "untrusted_paths": ["/what"],
    })
}

/// `combat.message`: game text, plain, cut short and scrubbed, marked untrusted.
pub fn combat_message_payload(source: MessageSource, text: &str, scrub: &Scrubber) -> Value {
    #[cfg(test)]
    build_count::note(text);
    json!({
        "source": source,
        "text": scrub.clean(text, MESSAGE_MAX),
        "untrusted": true,
    })
}

/// `game.build_changed`.
pub fn build_changed_payload(old: &str, new: &str) -> Value {
    #[cfg(test)]
    build_count::note(new);
    let scrub = Scrubber::new();
    json!({
        "old": scrub.clean(old, BUILD_MAX),
        "new": scrub.clean(new, BUILD_MAX),
        "untrusted_paths": ["/old", "/new"],
    })
}

/// `health.result`. `failures` are `(check, reason)`; at most [`HEALTH_FAILURES_MAX`] are sent.
pub fn health_payload(build: &str, passed: bool, checks: usize, failures: &[(String, String)], scrub: &Scrubber) -> Value {
    #[cfg(test)]
    build_count::note(build);
    let failures: Vec<Value> = failures
        .iter()
        .take(HEALTH_FAILURES_MAX)
        .map(|(check, reason)| json!({"check": scrub.clean(check, NAME_MAX), "reason": scrub.clean(reason, REASON_MAX)}))
        .collect();
    json!({
        "build": scrub.clean(build, BUILD_MAX),
        "passed": passed,
        "checks": checks,
        "failures": failures,
        "untrusted_paths": ["/build", "/failures/*/reason"],
    })
}

/// `schedule.task`. `task` is the owner's name for the task.
pub fn schedule_payload(task: &str, state: TaskState, run_id: Option<&str>, reason: &str, scrub: &Scrubber) -> Value {
    #[cfg(test)]
    build_count::note(task);
    json!({
        "task": scrub.clean(task, NAME_MAX),
        "state": state,
        "run_id": run_id,
        "reason": scrub.clean(reason, REASON_MAX),
        "untrusted_paths": ["/reason"],
    })
}

/// `queue.member`. `account` is the nickname the owner gave the account, never its login
/// name (which `scrub` should know, so a nickname that repeats it is cut).
#[allow(clippy::too_many_arguments)]
pub fn queue_member_payload(
    queue: &str,
    member: u32,
    account: &str,
    state: MemberState,
    run_id: Option<&str>,
    reason: &str,
    scrub: &Scrubber,
) -> Value {
    #[cfg(test)]
    build_count::note(queue);
    json!({
        "queue": scrub.clean(queue, NAME_MAX),
        "member": member,
        "account": scrub.clean(account, NAME_MAX),
        "state": state,
        "run_id": run_id,
        "reason": scrub.clean(reason, REASON_MAX),
        "untrusted_paths": ["/reason"],
    })
}

/// `route.state`: the proxy route changed state. `reason` is the gate's plain words (why it
/// blocks), with addresses and paths cut; `None` when nothing is wrong.
pub fn route_state_payload(state: RouteState, reason: Option<&str>) -> Value {
    #[cfg(test)]
    build_count::note(state.as_str());
    let scrub = Scrubber::new();
    json!({
        "state": state,
        "reason": reason.map(|r| scrub.clean(r, REASON_MAX)),
        "untrusted_paths": ["/reason"],
    })
}

/// Counts payload builds by key, so tests can see that nothing is built for nobody.
#[cfg(test)]
pub(crate) mod build_count {
    use parking_lot::Mutex;
    use std::collections::HashMap;

    static BUILDS: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

    pub fn note(key: &str) {
        *BUILDS.lock().get_or_insert_with(HashMap::new).entry(key.to_string()).or_default() += 1;
    }

    pub fn count(key: &str) -> usize {
        BUILDS.lock().as_ref().and_then(|m| m.get(key).copied()).unwrap_or(0)
    }
}

#[cfg(test)]
#[path = "run_record_tests.rs"]
mod tests;
