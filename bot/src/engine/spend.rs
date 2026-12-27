//! Gold spending: the owner's two spend switches, a daily gold cap per account, the approvals
//! given in a first-purchase preview, one purchase ledger and the per-item enhancement record.
//!
//! Nothing in this module sends a game message or buys anything. Potion restock and auto-enhance
//! (a C# script's enhancement counts as auto-enhance) ask it before every purchase and report
//! back after; it answers with a permit or with a refusal in plain words.
//!
//! Files, all in the app's settings folder ([`crate::privacy::data_dir`], never Caches):
//!
//! - `spend.json`: the restock and auto-enhance switches (both off by default), a daily gold cap
//!   and a gold floor per account (the cap is 0, so nothing is bought, until the owner sets one),
//!   and the approvals the owner gave in a preview, one per item, shop and unit price. Only the
//!   owner's window writes it, through the `owner_` methods of [`SpendBook`]; a test checks that no
//!   code outside the `egui_ui` crate calls them and that no control command can reach the file.
//! - `ledger/spend-YYYYMM.jsonl`: one line per purchase (feature, origin, account key, item,
//!   shop, quantity, price, gold before and after, verified). The line is written before the
//!   buy or enhancement message may leave, and finished after, so a purchase cut short by a crash
//!   still counts against the cap.
//! - `ledger/enhanced-items.json`: per account and per item (CharItemID), the last enhancement,
//!   its time and the class whose list asked for it.
//! - `spend-account-key`: this install's random key for naming accounts (owner-only, made once).
//!
//! Accounts are named by [`AccountKey`], an HMAC-SHA-256 of the login name under this install's
//! key: no file here holds a login name, and a file shared alone does not tell which account it
//! names, even to someone who guesses the login. A day is the Mac's local calendar day.

use chrono::{DateTime, FixedOffset};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// An amount of gold, as the game state holds it.
pub type Gold = i64;

/// The owner's spend settings, in the settings folder.
const SETTINGS_FILE: &str = "spend.json";
const SETTINGS_FORMAT: &str = "beastquest-spend";
const SETTINGS_VERSION: u32 = 1;

/// Longest game text (an item, class or map name) this module keeps.
const NAME_MAX: usize = 64;

/// What spends gold. Each has its own switch in `spend.json`, off by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    /// Buying potions back up to the owner's count.
    Restock,
    /// Enhancing gear, whoever asked: the app's own triggers, "Enhance now" or a script.
    Enhance,
    /// A quest chain's buy or merge step, listed in the run the owner approved. It has no
    /// switch and no trip: [`SpendBook::record_chain`] only writes it down.
    Chain,
}

impl Feature {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Restock => "restock",
            Self::Enhance => "enhance",
            Self::Chain => "chain",
        }
    }

    /// The switch's name in plain words.
    pub fn label(self) -> &'static str {
        match self {
            Self::Restock => "potion restock",
            Self::Enhance => "auto-enhance",
            Self::Chain => "quest chain purchase",
        }
    }
}

/// Who asked for a purchase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// The owner pressed a button ("Enhance now").
    Owner,
    /// The restock engine, on its own.
    Restock,
    /// The app's own auto-enhance triggers (class equip, level-up, after a run).
    AutoEnhance,
    /// A script's own enhancement (through `enhance.apply`).
    Script,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Restock => "restock",
            Self::AutoEnhance => "auto_enhance",
            Self::Script => "script",
        }
    }

    /// Whether this origin may spend on `feature`. A script never restocks; restock never
    /// enhances.
    pub fn may_spend_on(self, feature: Feature) -> bool {
        match feature {
            Feature::Restock => matches!(self, Self::Owner | Self::Restock),
            Feature::Enhance => matches!(self, Self::Owner | Self::AutoEnhance | Self::Script),
            Feature::Chain => false,
        }
    }

    /// Whether the owner did not press anything for this purchase. Automatic enhancements change
    /// one item at most once per 24 hours.
    pub fn automatic(self) -> bool {
        !matches!(self, Self::Owner)
    }
}

/// An account as the spend files name it: an HMAC-SHA-256 (lowercase hex) of its login name,
/// trimmed and lowercased first so one account never gets two caps, under this install's own
/// random key ([`ACCOUNT_KEY_FILE`]). The login name itself is never kept, and without that key
/// a file holding an `AccountKey` does not say which account it is, even to someone who guesses
/// the login (often the character's public name). Made by [`SpendBook::account_key`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountKey(String);

impl AccountKey {
    fn keyed(secret: &KeySecret, login: &str) -> Option<Self> {
        let name = login.trim().to_lowercase();
        if name.is_empty() {
            return None;
        }
        Some(Self(hex(&hmac_sha256(&secret.key, name.as_bytes()))))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The random key this install makes account keys with: 32 bytes as 64 lowercase hex digits,
/// owner-only, in the settings folder (not in the ledger folder, so a ledger file shared alone
/// does not carry it). Made on first use and never replaced; a damaged one stops spending.
pub const ACCOUNT_KEY_FILE: &str = "spend-account-key";

struct KeySecret {
    key: [u8; 32],
    /// A short name for the key (16 hex digits of its SHA-256), written on every ledger line
    /// so a line made under another key is known.
    id: String,
}

impl KeySecret {
    fn new(key: [u8; 32]) -> Self {
        let id = hex(&Sha256::digest(key))[..16].to_string();
        Self { key, id }
    }

    fn parse(text: &str) -> Option<Self> {
        let text = text.strip_suffix('\n').unwrap_or(text);
        if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return None;
        }
        let mut key = [0u8; 32];
        for (i, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Self::new(key))
    }
}

/// HMAC with SHA-256 (RFC 2104).
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > block.len() {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner_pad: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
    let outer_pad: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
    let inner = Sha256::new().chain_update(&inner_pad).chain_update(message).finalize();
    Sha256::new().chain_update(&outer_pad).chain_update(inner).finalize().into()
}

impl TryFrom<String> for AccountKey {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        if s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            Ok(Self(s))
        } else {
            Err("an account key is 64 lowercase hex digits".into())
        }
    }
}

impl From<AccountKey> for String {
    fn from(k: AccountKey) -> Self {
        k.0
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Game text kept as plain data: characters that show nothing or turn the text around are
/// dropped, control characters become spaces, runs of space collapse, and it is cut to `max`
/// characters. Never matched on, never turned into a command.
fn plain(text: &str, max: usize) -> String {
    let shown: String = text.chars().filter(|c| !invisible(*c)).collect();
    let words: Vec<&str> =
        shown.split(|c: char| c.is_control() || c.is_whitespace()).filter(|w| !w.is_empty()).collect();
    let cut: String = words.join(" ").chars().take(max).collect();
    cut.trim_end().to_string()
}

/// Characters that show nothing or change the order of the text around them: Unicode's format
/// characters (general category Cf: the direction overrides, isolates and marks, zero-width
/// spaces and joiners, the byte order mark, interlinear annotation, tag characters) and the
/// other default-ignorable code points (variation selectors, the Hangul fillers, the combining
/// grapheme joiner), as of Unicode 15.1.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{34F}'
            | '\u{600}'..='\u{605}'
            | '\u{61C}'
            | '\u{6DD}'
            | '\u{70F}'
            | '\u{890}'..='\u{891}'
            | '\u{8E2}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// The time source. Tests inject a fixed one.
pub trait Clock: Send + Sync {
    /// Now, with the Mac's local UTC offset (the day a purchase counts on is the local date).
    fn now(&self) -> DateTime<FixedOffset>;
}

/// The Mac's clock and time zone.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<FixedOffset> {
        chrono::Local::now().fixed_offset()
    }
}

// ---- spend.json -------------------------------------------------------------------------------

/// The owner's spend settings (`spend.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpendSettings {
    pub format: String,
    pub version: u32,
    /// Potion restock may buy. Off by default.
    #[serde(default)]
    pub restock: bool,
    /// Auto-enhance may buy, for every origin ("Enhance now" and scripts included). Off by
    /// default.
    #[serde(default)]
    pub auto_enhance: bool,
    /// Daily cap and gold floor per account. An account not listed has a cap of 0.
    #[serde(default)]
    pub accounts: BTreeMap<AccountKey, AccountLimits>,
    /// What the owner said yes to in a preview.
    #[serde(default)]
    pub approvals: Vec<Approval>,
}

impl Default for SpendSettings {
    fn default() -> Self {
        Self {
            format: SETTINGS_FORMAT.into(),
            version: SETTINGS_VERSION,
            restock: false,
            auto_enhance: false,
            accounts: BTreeMap::new(),
            approvals: Vec::new(),
        }
    }
}

impl SpendSettings {
    /// Whether `feature`'s switch is on.
    pub fn switch(&self, feature: Feature) -> bool {
        match feature {
            Feature::Restock => self.restock,
            Feature::Enhance => self.auto_enhance,
            Feature::Chain => false,
        }
    }

    /// The account's limits (a cap of 0 and no floor when it has none).
    pub fn limits(&self, account: &AccountKey) -> AccountLimits {
        self.accounts.get(account).copied().unwrap_or_default()
    }

    /// The owner's yes for buying `item_id` from `shop_id` at exactly `unit_price`, if given.
    /// A different price is a different purchase and needs its own yes.
    pub fn approval(&self, feature: Feature, item_id: i32, shop_id: i32, unit_price: Gold) -> Option<&Approval> {
        self.approvals.iter().find(|a| {
            a.feature == feature && a.item_id == item_id && a.shop_id == shop_id && a.unit_price == unit_price
        })
    }

    /// Negative numbers read as 0; names are plain and capped.
    fn normalize(&mut self) {
        for l in self.accounts.values_mut() {
            l.daily_cap = l.daily_cap.max(0);
            l.gold_floor = l.gold_floor.max(0);
        }
        for a in &mut self.approvals {
            a.item = plain(&a.item, NAME_MAX);
        }
    }
}

/// One account's spending limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountLimits {
    /// Gold all features together may spend per local day. 0 (the default) buys nothing.
    #[serde(default)]
    pub daily_cap: Gold,
    /// Gold that always stays: nothing is bought that would leave less.
    #[serde(default)]
    pub gold_floor: Gold,
}

/// The owner's yes to one purchase: this item, from this shop, at this unit price.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub feature: Feature,
    /// The ItemID bought (for an enhancement, the enhancement's ItemID).
    pub item_id: i32,
    pub shop_id: i32,
    pub unit_price: Gold,
    /// The name the preview showed (game text, plain; never matched on).
    #[serde(default)]
    pub item: String,
    /// When the owner said yes (RFC 3339, local offset).
    pub approved_at: String,
}

/// How `spend.json` read at startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsFile {
    /// No file yet: everything is off.
    Missing,
    /// Read as written.
    Loaded,
    /// The file could not be read. Everything is off. It was copied to `kept_as` before anything
    /// is saved over it; when that copy failed, nothing is saved.
    Unreadable { kept_as: Option<PathBuf>, error: String },
    /// Made by a newer BeastQuest. Everything is off and nothing is saved over it.
    Newer { version: u32 },
}

impl SettingsFile {
    fn writable(&self) -> bool {
        match self {
            Self::Missing | Self::Loaded => true,
            Self::Unreadable { kept_as, .. } => kept_as.is_some(),
            Self::Newer { .. } => false,
        }
    }

    /// A line for the owner's window, when the file was not read as written.
    pub fn note(&self) -> Option<String> {
        match self {
            Self::Missing | Self::Loaded => None,
            Self::Unreadable { kept_as: Some(p), error } => Some(format!(
                "The spend settings could not be read ({error}). A copy was kept as {}. Spending is off until you set it again.",
                p.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            )),
            Self::Unreadable { kept_as: None, error } => Some(format!(
                "The spend settings could not be read ({error}). Spending is off, and BeastQuest will not save over the file."
            )),
            Self::Newer { version } => Some(format!(
                "The spend settings were made by a newer BeastQuest (version {version}). Spending is off, and this version will not change them."
            )),
        }
    }
}

fn load_settings(path: &Path, now: DateTime<FixedOffset>) -> (SpendSettings, SettingsFile) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return (SpendSettings::default(), SettingsFile::Missing),
        Err(e) => {
            let file = SettingsFile::Unreadable { kept_as: None, error: e.to_string() };
            return (SpendSettings::default(), file);
        }
    };
    let parsed = serde_json::from_str::<serde_json::Value>(&text).map_err(|e| e.to_string()).and_then(|v| {
        if v.get("format").and_then(|f| f.as_str()) != Some(SETTINGS_FORMAT) {
            return Err("it is not a BeastQuest spend file".to_string());
        }
        let version = v.get("version").and_then(serde_json::Value::as_u64).unwrap_or(0);
        if version > u64::from(SETTINGS_VERSION) {
            return Ok(Err(u32::try_from(version).unwrap_or(u32::MAX)));
        }
        serde_json::from_value::<SpendSettings>(v).map(Ok).map_err(|e| e.to_string())
    });
    match parsed {
        Ok(Ok(mut settings)) => {
            settings.normalize();
            (settings, SettingsFile::Loaded)
        }
        Ok(Err(version)) => (SpendSettings::default(), SettingsFile::Newer { version }),
        Err(error) => {
            let kept_as = keep_aside(path, "spend", &text, now);
            (SpendSettings::default(), SettingsFile::Unreadable { kept_as, error })
        }
    }
}

/// Copies an unreadable file aside (`<stem>.bad-YYYYMMDD-HHMMSS.json`), never over another copy.
/// `None` when it could not.
fn keep_aside(path: &Path, stem: &str, text: &str, now: DateTime<FixedOffset>) -> Option<PathBuf> {
    let dir = path.parent()?;
    let stamp = now.format("%Y%m%d-%H%M%S");
    for n in 0..100 {
        let name = if n == 0 { format!("{stem}.bad-{stamp}.json") } else { format!("{stem}.bad-{stamp}-{n}.json") };
        let copy = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&copy) {
            Ok(mut f) => {
                return (f.write_all(text.as_bytes()).and_then(|()| f.sync_all()).is_ok()).then_some(copy);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if std::fs::read_to_string(&copy).is_ok_and(|t| t == text) {
                    return Some(copy);
                }
            }
            Err(_) => return None,
        }
    }
    None
}

// ---- the ledger -------------------------------------------------------------------------------

/// The ledger folder, inside the settings folder.
pub const LEDGER_DIR: &str = "ledger";
/// Per account and item (CharItemID), the last enhancement. Inside the ledger folder.
pub const ENHANCED_FILE: &str = "enhanced-items.json";
const LEDGER_VERSION: u32 = 1;
const ENHANCED_FORMAT: &str = "beastquest-enhanced-items";
const ENHANCED_VERSION: u32 = 1;

/// Where a purchase stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineState {
    /// Written before the message may leave and not finished yet. Counts in full: after a crash
    /// here the gold may be gone.
    Pending,
    /// Bought, or enhanced.
    Done,
    /// Did not complete. Counts in full unless the message is known never to have left.
    Failed,
}

/// The piece an enhancement is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    /// The item being enhanced (its CharItemID).
    pub char_item_id: i32,
    /// The class whose list asked for it (game text, plain; empty when none did).
    #[serde(default)]
    pub class: String,
}

/// One purchase in `ledger/spend-YYYYMM.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerLine {
    pub v: u32,
    pub id: String,
    /// When it was asked for (RFC 3339, local offset).
    pub at: String,
    /// The local day it counts on (YYYYMMDD).
    pub day: String,
    pub state: LineState,
    pub feature: Feature,
    pub origin: Origin,
    pub account: AccountKey,
    /// The short name of the install key `account` was made with. A line made under another
    /// key (the key file was lost or replaced) counts against every account's cap that day.
    #[serde(default)]
    pub kid: Option<String>,
    /// The ItemID bought (for an enhancement, the enhancement's ItemID).
    pub item_id: i32,
    /// The item's name as the shop showed it (game text, plain and capped).
    pub item: String,
    pub shop_id: i32,
    #[serde(default)]
    pub map: Option<String>,
    /// How many times the listing is bought.
    pub quantity: u32,
    /// Gold per purchase of the listing.
    pub unit_price: Gold,
    pub total: Gold,
    pub gold_before: Gold,
    #[serde(default)]
    pub gold_after: Option<Gold>,
    /// Whether the message left the app (known once finished).
    #[serde(default)]
    pub sent: Option<bool>,
    /// Whether the result was checked (the count rose, the item reads as the target).
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub piece: Option<Piece>,
    /// Why it failed, in plain words.
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    /// The run that made it (quest chain purchases).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// ACs listed for it; `unit_price` and `total` are gold only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ac: Option<u64>,
}

/// What a quest chain step is about to buy.
pub struct ChainPurchase<'a> {
    pub login: &'a str,
    pub run_id: &'a str,
    pub item_id: i32,
    pub item: &'a str,
    pub shop_id: i32,
    pub map: &'a str,
    pub quantity: u32,
    /// Gold per purchase of the listing (0 for an AC listing).
    pub unit_gold: Gold,
    /// ACs for all of it, when the listing is priced in ACs.
    pub ac: Option<u64>,
    pub gold_before: Gold,
}

/// A chain purchase written as pending, to be finished once the game answered.
pub struct ChainLine {
    book: SpendBook,
    path: PathBuf,
    line: LedgerLine,
}

impl ChainLine {
    /// Writes what happened. When this write fails the pending line stays and counts in full.
    pub fn finish(
        self,
        bought: bool,
        gold_after: Option<Gold>,
        reason: Option<&str>,
    ) -> Result<(), String> {
        self.close(true, bought, gold_after, reason)
    }

    pub(crate) fn cancelled(self, reason: &str) -> Result<(), String> {
        self.close(false, false, None, Some(reason))
    }

    fn close(mut self, sent: bool, bought: bool, gold_after: Option<Gold>, reason: Option<&str>) -> Result<(), String> {
        let inner = &self.book.inner;
        self.line.state = if bought {
            LineState::Done
        } else {
            LineState::Failed
        };
        self.line.sent = Some(sent);
        self.line.verified = bought;
        self.line.gold_after = gold_after;
        self.line.reason = reason.map(|r| plain(r, 2 * NAME_MAX));
        self.line.finished_at = Some(stamp(inner.clock.now()));
        let _files = inner.files.lock();
        inner
            .replace_line(&self.path, &self.line)
            .map_err(|e| format!("could not write the spend ledger: {e}"))
    }
}

impl SpendBook {
    /// Writes a quest chain purchase down before it is sent. The owner approved the list it is
    /// on, so no switch or cap is asked; its gold still counts in the day's spending.
    pub fn record_chain(&self, c: &ChainPurchase<'_>) -> Result<ChainLine, String> {
        self.record_pending(c, Feature::Chain, Origin::Script, None)
    }

    /// Writes AIO Beast's enhancement of one worn item down before it is sent. The caller keeps
    /// its own limit; the gold still counts in the day's spending.
    pub fn record_gear(&self, c: &ChainPurchase<'_>, char_item_id: i32) -> Result<ChainLine, String> {
        let piece = Piece { char_item_id, class: String::new() };
        self.record_pending(c, Feature::Enhance, Origin::AutoEnhance, Some(piece))
    }

    fn record_pending(
        &self,
        c: &ChainPurchase<'_>,
        feature: Feature,
        origin: Origin,
        piece: Option<Piece>,
    ) -> Result<ChainLine, String> {
        let account = self.account_key(c.login)?;
        let kid = self.inner.secret()?.id.clone();
        let now = self.inner.clock.now();
        let id = {
            let mut st = self.inner.state.lock();
            st.next_id += 1;
            format!("{}-{}", now.timestamp_millis(), st.next_id)
        };
        let line = LedgerLine {
            v: LEDGER_VERSION,
            id,
            at: stamp(now),
            day: day_key(now.date_naive()),
            state: LineState::Pending,
            feature,
            origin,
            account,
            kid: Some(kid),
            item_id: c.item_id,
            item: plain(c.item, NAME_MAX),
            shop_id: c.shop_id,
            map: (!c.map.is_empty()).then(|| plain(c.map, NAME_MAX)),
            quantity: c.quantity,
            unit_price: c.unit_gold,
            total: c.unit_gold.saturating_mul(Gold::from(c.quantity)),
            gold_before: c.gold_before,
            gold_after: None,
            sent: None,
            verified: false,
            piece,
            reason: None,
            finished_at: None,
            run: Some(c.run_id.to_owned()),
            ac: c.ac,
        };
        let _files = self.inner.files.lock();
        let path = ledger_file(&self.inner.dir, now.date_naive());
        let month = self.inner.read_month(&path)?;
        self.inner
            .append_line(&path, month.text, &line)
            .map_err(|e| format!("could not write the spend ledger: {e}"))?;
        Ok(ChainLine {
            book: self.clone(),
            path,
            line,
        })
    }
}

impl LedgerLine {
    /// The gold this purchase counts against the day's cap: the listed total, or the gold that
    /// actually went when that was more; nothing only for a failure whose message never left.
    pub fn counted(&self) -> Gold {
        if self.state == LineState::Failed && self.sent == Some(false) {
            return 0;
        }
        let went = self.gold_after.map_or(0, |after| (self.gold_before - after).max(0));
        self.total.max(went)
    }

    fn at_time(&self) -> Option<DateTime<FixedOffset>> {
        DateTime::parse_from_rfc3339(&self.at).ok()
    }
}

/// The ledger file a local day's purchases go in.
fn ledger_file(dir: &Path, day: chrono::NaiveDate) -> PathBuf {
    dir.join(LEDGER_DIR).join(format!("spend-{}.jsonl", day.format("%Y%m")))
}

fn day_key(day: chrono::NaiveDate) -> String {
    day.format("%Y%m%d").to_string()
}

/// A month of the ledger as read: the file's text (empty when there is none yet) and its lines.
struct Month {
    text: String,
    lines: Vec<LedgerLine>,
}

/// Reads a month file. A line BeastQuest cannot read is an error, since what it spent is not
/// known.
fn read_month(path: &Path) -> Result<Month, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("could not read the spend ledger: {e}")),
    };
    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let lines = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(n, l)| {
            serde_json::from_str::<LedgerLine>(l).map_err(|_| {
                format!("line {} of the spend ledger {name} cannot be read, so today's spending is not known", n + 1)
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Month { text, lines })
}

/// Gold counted against `account` (made under the install key named `kid`) on the local `day`,
/// from that day's month. A line made under another key cannot be told apart by account, so it
/// counts against every account.
fn spent_in(month: &Month, account: &AccountKey, kid: &str, day: chrono::NaiveDate) -> Gold {
    let key = day_key(day);
    month
        .lines
        .iter()
        .filter(|l| l.day == key && (&l.account == account || l.kid.as_deref() != Some(kid)))
        .map(LedgerLine::counted)
        .fold(0, Gold::saturating_add)
}

/// The per-item enhancement record (`ledger/enhanced-items.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnhancedItems {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub items: Vec<EnhancedItem>,
}

impl Default for EnhancedItems {
    fn default() -> Self {
        Self { format: ENHANCED_FORMAT.into(), version: ENHANCED_VERSION, items: Vec::new() }
    }
}

impl EnhancedItems {
    /// The record for one account's item.
    pub fn get(&self, account: &AccountKey, char_item_id: i32) -> Option<&EnhancedItem> {
        self.items.iter().find(|i| &i.account == account && i.char_item_id == char_item_id)
    }
}

/// The last enhancement of one item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnhancedItem {
    pub account: AccountKey,
    pub char_item_id: i32,
    /// The enhancement now on it (its ItemID).
    pub enh_id: i32,
    /// When (RFC 3339, local offset).
    pub at: String,
    /// The class whose list asked for it (game text, plain).
    #[serde(default)]
    pub class: String,
    pub origin: Origin,
    /// When an automatic trigger or a script last changed it.
    #[serde(default)]
    pub auto_at: Option<String>,
}

fn read_enhanced(path: &Path) -> Result<EnhancedItems, (String, String)> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(EnhancedItems::default()),
        Err(e) => return Err((e.to_string(), String::new())),
    };
    match serde_json::from_str::<EnhancedItems>(&text) {
        Ok(r) if r.format == ENHANCED_FORMAT && r.version <= ENHANCED_VERSION => Ok(r),
        Ok(_) => Err(("it is not a record this version reads".into(), text)),
        Err(e) => Err((e.to_string(), text)),
    }
}

// ---- purchases, refusals, previews ------------------------------------------------------------

/// The shop refused everywhere.
pub const BLOCKED_SHOP: i32 = 399;
/// Two spending trips (on any tabs) start at least this many seconds apart, as logins do.
pub const TRIP_SPACING_SECS: i64 = 30;
/// No spending trip starts on a tab this many seconds or less before that tab's next scheduled
/// start (section 3, SCHEDULER).
pub const SCHEDULE_CLEARANCE_SECS: i64 = 120;
/// Purchases one trip may make (an enhancement trigger's pieces; a restock's items).
pub const MAX_PURCHASES_PER_TRIP: u32 = 4;
/// An automatic trigger or a script changes one item's enhancement at most once in this many
/// hours.
pub const AUTO_ENHANCE_ITEM_HOURS: i64 = 24;

/// One purchase as the caller plans it, from the shop listing it read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Purchase {
    /// The ItemID bought (for an enhancement, the enhancement's ItemID).
    pub item_id: i32,
    /// The name the shop shows (game text; kept plain and capped).
    pub item: String,
    pub shop_id: i32,
    /// The map the shop is opened from, when known (game text).
    pub map: Option<String>,
    /// How many times the listing is bought. An enhancement is bought once.
    pub quantity: u32,
    /// Gold per purchase of the listing, as the shop listed it.
    pub unit_price: Gold,
    /// For an enhancement: the piece it is for.
    pub piece: Option<PiecePlan>,
}

/// The piece an enhancement is for, as the preview shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct PiecePlan {
    /// The item (its CharItemID).
    pub char_item_id: i32,
    /// `class`, `weapon`, `cape` or `helm`.
    pub slot: String,
    /// The class whose list asked for it (game text).
    pub class: String,
    /// What the piece has now, in plain words.
    pub current: String,
    /// What it gets, in plain words.
    pub target: String,
}

impl PiecePlan {
    fn plain(&self) -> Self {
        Self {
            char_item_id: self.char_item_id,
            slot: plain(&self.slot, 16),
            class: plain(&self.class, NAME_MAX),
            current: plain(&self.current, 2 * NAME_MAX),
            target: plain(&self.target, 2 * NAME_MAX),
        }
    }
}

/// One line of a preview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreviewLine {
    pub item_id: i32,
    /// Game text, plain and capped.
    pub item: String,
    pub shop_id: i32,
    pub map: Option<String>,
    pub quantity: u32,
    pub unit_price: Gold,
    pub total: Gold,
    pub piece: Option<PiecePlan>,
    /// The owner already said yes to this item, shop and price.
    pub approved: bool,
}

/// What the owner sees before a first purchase: per line the item, shop, map, quantity, unit
/// price and total (for an enhancement also the piece, what it has and what it gets), with
/// today's cap, what is left of it and the gold there is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Preview {
    pub feature: Feature,
    pub account: AccountKey,
    pub lines: Vec<PreviewLine>,
    pub total: Gold,
    pub gold_now: Option<Gold>,
    pub gold_floor: Gold,
    pub daily_cap: Gold,
    /// Gold spent today, `None` when the ledger cannot be read.
    pub spent_today: Option<Gold>,
    /// What is left of today's cap (0 when today's spending is not known).
    pub cap_left: Gold,
    /// The cap the preview proposes: the current one, or enough for this plan on top of today's
    /// spending when that is more.
    pub proposed_cap: Gold,
    /// The feature's switch is on.
    pub switch_on: bool,
}

/// Why a purchase may not happen. [`Refusal::code`] gives the `spend.blocked` reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The feature's switch is off.
    SwitchOff(Feature),
    /// This origin never spends on this feature (a script restocking, restock enhancing).
    WrongOrigin { origin: Origin, feature: Feature },
    /// A script or quest chain is running on the tab: trips wait until it ends.
    InRun,
    /// An army queue is running: no trips on any member.
    InQueue,
    /// The tab's next scheduled start is [`SCHEDULE_CLEARANCE_SECS`] or less away (0: due now).
    ScheduledSoon { in_secs: i64 },
    /// Another spending trip is under way, on this tab or another.
    Busy { tab: u64 },
    /// A run may not start on this tab: a spending trip or a purchase is under way on it.
    TripOnTab { tab: u64 },
    /// The last trip started less than [`TRIP_SPACING_SECS`] ago.
    TooSoon { wait_secs: i64 },
    /// This trip has ended (dropped, or another took its place).
    TripOver,
    /// This trip stopped after a failure or a result it could not check.
    TripStopped(String),
    /// A purchase of this trip is not finished yet.
    PurchaseOpen,
    /// The trip made [`MAX_PURCHASES_PER_TRIP`] purchases.
    TripLimit,
    /// This piece (or item) was already bought for on this trip.
    OncePerTrip,
    /// Shop 399.
    BlockedShop,
    /// The purchase is malformed (no item, no price, a zero quantity).
    BadPurchase(&'static str),
    /// The same purchase failed, or went through unchecked, earlier this session.
    FailedBefore,
    /// The owner has not said yes to this item, shop and unit price.
    NeedsYes(Box<PreviewLine>),
    /// An automatic trigger or a script changed this item's enhancement in the last 24 hours.
    RecentlyEnhanced { hours_left: i64 },
    /// The gold could not be read.
    GoldUnknown,
    /// Not enough gold above the floor.
    Gold { have: Gold, need: Gold },
    /// Over the account's daily cap (0 until the owner sets one).
    Cap { cap: Gold, spent: Gold, asked: Gold },
    /// The bag count could not be read.
    CountUnknown,
    /// The bank has not been read since this login, so its copies are not known.
    BankUnknown,
    /// The bag already holds the target count.
    NothingNeeded,
    /// The bank holds enough to reach the target count; moving them is the owner's job.
    BankHoldsEnough { in_bank: u32 },
    /// The bag has no room for the item.
    NoRoom,
    /// The ledger could not be read or written, so nothing is bought.
    Ledger(String),
}

impl Refusal {
    /// A short code. The `spend.blocked` event reasons (`needs_yes`, `cap`, `gold`, `in_run`)
    /// are among them.
    pub fn code(&self) -> &'static str {
        match self {
            Self::SwitchOff(_) => "off",
            Self::WrongOrigin { .. } => "wrong_origin",
            Self::InRun => "in_run",
            Self::InQueue => "in_queue",
            Self::ScheduledSoon { .. } => "scheduled_soon",
            Self::Busy { .. } | Self::TripOnTab { .. } => "busy",
            Self::TooSoon { .. } => "too_soon",
            Self::TripOver => "trip_over",
            Self::TripStopped(_) => "trip_stopped",
            Self::PurchaseOpen => "purchase_open",
            Self::TripLimit => "trip_limit",
            Self::OncePerTrip => "once_per_trip",
            Self::BlockedShop => "blocked_shop",
            Self::BadPurchase(_) => "bad_purchase",
            Self::FailedBefore => "failed_before",
            Self::NeedsYes(_) => "needs_yes",
            Self::RecentlyEnhanced { .. } => "recently_enhanced",
            Self::GoldUnknown | Self::Gold { .. } => "gold",
            Self::Cap { .. } => "cap",
            Self::CountUnknown => "count_unknown",
            Self::BankUnknown => "bank_unknown",
            Self::NothingNeeded => "nothing_needed",
            Self::BankHoldsEnough { .. } => "bank_holds_enough",
            Self::NoRoom => "no_room",
            Self::Ledger(_) => "ledger",
        }
    }

    /// The reason in plain words.
    pub fn message(&self) -> String {
        match self {
            Self::SwitchOff(f) => format!("{} is off in BeastQuest", capitalized(f.label())),
            Self::WrongOrigin { origin, feature } => {
                format!("{} never spends on {}", origin_words(*origin), feature.label())
            }
            Self::InRun => "a script is running on this tab; spending waits until it ends".into(),
            Self::InQueue => "an army queue is running; nothing is bought until it ends".into(),
            Self::ScheduledSoon { in_secs: 0 } => "a scheduled run is due on this tab; spending waits".into(),
            Self::ScheduledSoon { in_secs } => {
                format!("a scheduled run starts on this tab in {in_secs} s; spending waits")
            }
            Self::Busy { tab } => format!("another spending trip is under way (tab {tab})"),
            // The run start's refusal, word for word (section 3, RUN-START).
            Self::TripOnTab { .. } => "busy: spending trip".into(),
            Self::TooSoon { wait_secs } => format!("the last spending trip started moments ago; try again in {wait_secs} s"),
            Self::TripOver => "this spending trip has ended".into(),
            Self::TripStopped(why) => format!("this spending trip stopped: {why}"),
            Self::PurchaseOpen => "the last purchase is not finished yet".into(),
            Self::TripLimit => format!("one trip makes at most {MAX_PURCHASES_PER_TRIP} purchases"),
            Self::OncePerTrip => "this was already bought on this trip".into(),
            Self::BlockedShop => format!("shop {BLOCKED_SHOP} is never used"),
            Self::BadPurchase(why) => format!("the purchase is not complete: {why}"),
            Self::FailedBefore => {
                "this purchase failed or could not be checked earlier, so it is not tried again until BeastQuest restarts".into()
            }
            // The game text comes last, after every number, so nothing in it can move them.
            Self::NeedsYes(line) => {
                let name = if line.item.is_empty() { format!("item {}", line.item_id) } else { line.item.clone() };
                format!(
                    "needs your yes first: {} at {} gold each from shop {}: {name}",
                    line.quantity, line.unit_price, line.shop_id
                )
            }
            Self::RecentlyEnhanced { hours_left } => format!(
                "this item's enhancement changed automatically in the last {AUTO_ENHANCE_ITEM_HOURS} hours; it can change again in about {hours_left} h"
            ),
            Self::GoldUnknown => "the gold could not be read".into(),
            Self::Gold { have, need } => format!("not enough gold ({need} needed, {have} there)"),
            Self::Cap { cap: 0, .. } => "no daily cap is set for this account yet, so nothing is bought".into(),
            Self::Cap { cap, spent, asked } => {
                format!("over today's cap ({spent} of {cap} gold spent, this needs {asked})")
            }
            Self::CountUnknown => "the bag count could not be read".into(),
            Self::BankUnknown => "the bank has not been read since this login".into(),
            Self::NothingNeeded => "the bag already holds enough".into(),
            Self::BankHoldsEnough { in_bank } => format!("{in_bank} more in your bank"),
            Self::NoRoom => "the bag has no room for more".into(),
            Self::Ledger(why) => why.clone(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |first| first.to_uppercase().chain(c).collect())
}

fn origin_words(origin: Origin) -> &'static str {
    match origin {
        Origin::Owner => "the owner's button",
        Origin::Restock => "restock",
        Origin::AutoEnhance => "auto-enhance",
        Origin::Script => "a script",
    }
}

/// What starting a spending trip needs to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TripRequest {
    /// The tab the trip runs on.
    pub tab: u64,
    pub account: AccountKey,
    pub feature: Feature,
    pub origin: Origin,
    /// A script or quest chain is running on the tab. The book also refuses on its own while a
    /// [`RunLock`] for the tab is held.
    pub run_active: bool,
    /// An army queue is running. The book also refuses on its own while a [`QueueLock`] is held.
    pub queue_active: bool,
}

/// A run (a script, a quest chain, a scheduled task) under way on one tab, from
/// [`SpendBook::begin_run`]. While it lives no spending trip starts on that tab; dropping it
/// when the run ends lets them start again.
#[must_use = "the run holds its tab only while this lives"]
pub struct RunLock {
    book: SpendBook,
    tab: u64,
}

impl RunLock {
    pub fn tab(&self) -> u64 {
        self.tab
    }
}

impl Drop for RunLock {
    fn drop(&mut self) {
        let mut st = self.book.inner.state.lock();
        if let Some(n) = st.runs.get_mut(&self.tab) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                st.runs.remove(&self.tab);
            }
        }
    }
}

/// An army queue under way, from [`SpendBook::begin_queue`]. While it lives no spending trip
/// starts, on any tab.
#[must_use = "the queue keeps trips off only while this lives"]
pub struct QueueLock {
    book: SpendBook,
}

impl Drop for QueueLock {
    fn drop(&mut self) {
        let mut st = self.book.inner.state.lock();
        st.queues = st.queues.saturating_sub(1);
    }
}

/// A spending trip under way: the only one, across every tab, until it is dropped. Each
/// purchase on it asks [`Trip::authorize`] first.
pub struct Trip {
    book: SpendBook,
    id: u64,
    account: AccountKey,
    /// The short name of the install key, for the ledger lines.
    kid: String,
    feature: Feature,
    origin: Origin,
}

/// Leave to send one purchase. Its ledger line is already written as pending, so it counts in
/// full against the cap from this moment. [`Permit::finish`] records what happened; a permit
/// dropped unfinished is recorded as failed with the message's fate unknown, and keeps counting.
#[must_use = "a permit records its purchase only when finished"]
pub struct Permit {
    book: SpendBook,
    trip_id: u64,
    path: PathBuf,
    line: LedgerLine,
    finished: bool,
}

/// What happened to a permitted purchase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// It went through. `verified`: the result was checked (the count rose, the item reads as
    /// the target). An unchecked purchase ends the trip and is not tried again this session.
    Bought { gold_after: Option<Gold>, verified: bool },
    /// The message never left (the shop did not open, the listing changed): no gold went.
    NotSent { reason: String },
    /// The message left and it did not go as planned (no answer, a different result). Counts in
    /// full, ends the trip and is not tried again this session.
    Failed { gold_after: Option<Gold>, reason: String },
}

/// The counts a restock works from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestockCount {
    /// The count the owner wants back.
    pub to: u32,
    /// In the bag now (`None`: could not be read).
    pub in_bag: Option<u32>,
    /// In the bank, from the read-only bank load of this login (`None`: not read).
    pub in_bank: Option<u32>,
    /// Items the bag can still take of this one (stack room).
    pub room: u32,
    /// Items one purchase of the listing gives (at least 1).
    pub per_purchase: u32,
}

/// Switch states, today's totals and caps, for `spend.status` (read-only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SpendStatus {
    pub restock: bool,
    pub auto_enhance: bool,
    /// The account asked about: its cap, floor and today's spending (`None` when the ledger
    /// cannot be read or no account was named).
    pub daily_cap: Option<Gold>,
    pub gold_floor: Option<Gold>,
    pub spent_today: Option<Gold>,
    /// The tab a trip, or a purchase whose trip was let go, is under way on.
    pub trip_tab: Option<u64>,
    pub trip_feature: Option<Feature>,
    pub approvals: usize,
    /// Why the settings read as off, when they did.
    pub note: Option<String>,
}

fn stamp(t: DateTime<FixedOffset>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

// ---- the book ---------------------------------------------------------------------------------

/// The one place every gold purchase asks first. One per app (see [`SpendBook::shared`]); a
/// clone is a handle to the same book.
#[derive(Clone)]
pub struct SpendBook {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    /// What is in memory: settings, the trip, the locks. Held only for moments, never across
    /// disk work, so asking whether a trip runs never waits on a write.
    state: Mutex<State>,
    /// Taken around every change to a file (spend.json, a ledger month, the item record) so
    /// two changes never read the same old file. Taken before `state` when both are needed,
    /// never after it. Readers go without it: every write lands by a rename, whole.
    files: Mutex<()>,
    /// This install's account key, read or made on first use ([`ACCOUNT_KEY_FILE`]).
    secret: OnceLock<KeySecret>,
    /// Tests: ledger month files read.
    #[cfg(test)]
    month_reads: std::sync::atomic::AtomicU64,
    /// Tests: stop every file write after the temporary file is written, before the rename, as a
    /// crash there would.
    #[cfg(test)]
    crash_before_rename: std::sync::atomic::AtomicBool,
    /// Tests: once, say the next write reached its rename, then wait for the go.
    #[cfg(test)]
    pause_before_rename: Mutex<Option<(std::sync::mpsc::SyncSender<()>, std::sync::mpsc::Receiver<()>)>>,
    /// Tests: every rename and folder flush, in order (`rename <file>`, `flush <folder>`).
    #[cfg(test)]
    trace: Mutex<Vec<String>>,
}

struct State {
    settings: SpendSettings,
    file: SettingsFile,
    /// The spending trip under way, if any: one at a time across every tab.
    trip: Option<ActiveTrip>,
    /// When the last trip started (trips start at least [`TRIP_SPACING_SECS`] apart).
    last_trip_start: Option<DateTime<FixedOffset>>,
    /// Purchases that failed or could not be checked this session. None is tried again until
    /// the app restarts.
    failed: HashSet<FailKey>,
    /// The tab of a purchase permitted and not finished yet. One purchase at a time, and no
    /// new trip starts while one is in flight, even when its own trip was dropped.
    in_flight: Option<u64>,
    /// Runs under way per tab ([`RunLock`]s held): no trip starts on those tabs.
    runs: HashMap<u64, u32>,
    /// Army queues under way ([`QueueLock`]s held): no trip starts anywhere.
    queues: u32,
    /// Each tab's next scheduled start, as the scheduler last said.
    next_starts: HashMap<u64, DateTime<FixedOffset>>,
    next_id: u64,
}

impl State {
    /// The tab a spending trip or a purchase is under way on.
    fn busy_tab(&self) -> Option<u64> {
        self.trip.as_ref().map(|t| t.tab).or(self.in_flight)
    }
}

struct ActiveTrip {
    id: u64,
    tab: u64,
    feature: Feature,
    purchases: u32,
    /// What this trip already bought: pieces (CharItemID) for enhancement, ItemIDs for restock.
    targets: HashSet<i32>,
    /// Why the trip stopped (a failure, a result that could not be checked).
    stopped: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FailKey {
    account: AccountKey,
    feature: Feature,
    item_id: i32,
    /// The piece, for an enhancement (0 for restock).
    char_item_id: i32,
}

impl SpendBook {
    /// The book on the files in `dir` (the settings folder).
    pub fn open(dir: impl Into<PathBuf>, clock: Arc<dyn Clock>) -> Self {
        let dir = dir.into();
        let (settings, file) = load_settings(&dir.join(SETTINGS_FILE), clock.now());
        if let Some(note) = file.note() {
            tracing::warn!("{note}");
        }
        Self {
            inner: Arc::new(Inner {
                dir,
                clock,
                state: Mutex::new(State {
                    settings,
                    file,
                    trip: None,
                    last_trip_start: None,
                    failed: HashSet::new(),
                    in_flight: None,
                    runs: HashMap::new(),
                    queues: 0,
                    next_starts: HashMap::new(),
                    next_id: 0,
                }),
                files: Mutex::new(()),
                secret: OnceLock::new(),
                #[cfg(test)]
                month_reads: std::sync::atomic::AtomicU64::new(0),
                #[cfg(test)]
                crash_before_rename: std::sync::atomic::AtomicBool::new(false),
                #[cfg(test)]
                pause_before_rename: Mutex::new(None),
                #[cfg(test)]
                trace: Mutex::new(Vec::new()),
            }),
        }
    }

    /// The app's book, on the settings folder and the Mac's clock.
    pub fn shared() -> &'static SpendBook {
        static BOOK: OnceLock<SpendBook> = OnceLock::new();
        BOOK.get_or_init(|| SpendBook::open(crate::privacy::data_dir(), Arc::new(SystemClock)))
    }

    /// The key the spend files name the account logged in as `login` by. The first call on an
    /// install makes the install's random key ([`ACCOUNT_KEY_FILE`]). Refused for an empty
    /// login, and while the key file cannot be read or made (nothing is bought then).
    pub fn account_key(&self, login: &str) -> Result<AccountKey, String> {
        let secret = self.inner.secret()?;
        AccountKey::keyed(secret, login).ok_or_else(|| "there is no login name to name the account by".into())
    }

    /// The settings in force.
    pub fn settings(&self) -> SpendSettings {
        self.inner.state.lock().settings.clone()
    }

    /// How `spend.json` read when the book opened (or `Loaded` after a save).
    pub fn settings_file(&self) -> SettingsFile {
        self.inner.state.lock().file.clone()
    }

    /// Turns one spend switch on or off. Owner's window only.
    pub fn owner_set_switch(&self, feature: Feature, on: bool) -> Result<(), String> {
        self.save_settings(|s| match feature {
            Feature::Restock => s.restock = on,
            Feature::Enhance => s.auto_enhance = on,
            Feature::Chain => {}
        })
    }

    /// Sets an account's daily cap and gold floor (negative numbers read as 0). Owner's window
    /// only.
    pub fn owner_set_limits(&self, account: &AccountKey, limits: AccountLimits) -> Result<(), String> {
        self.save_settings(|s| {
            s.accounts.insert(account.clone(), limits);
        })
    }

    /// Takes back every yes given for `feature`. Owner's window only.
    pub fn owner_revoke_approvals(&self, feature: Feature) -> Result<(), String> {
        self.save_settings(|s| s.approvals.retain(|a| a.feature != feature))
    }

    /// Applies `edit` and saves; memory changes only when the file was written. Saves follow
    /// one another (the file lock), and the book keeps answering while one is written.
    fn save_settings(&self, edit: impl FnOnce(&mut SpendSettings)) -> Result<(), String> {
        let _files = self.inner.files.lock();
        let mut next = {
            let st = self.inner.state.lock();
            if !st.file.writable() {
                return Err(st.file.note().unwrap_or_else(|| "the spend settings cannot be saved".into()));
            }
            st.settings.clone()
        };
        edit(&mut next);
        next.format = SETTINGS_FORMAT.into();
        next.version = SETTINGS_VERSION;
        next.normalize();
        let text = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())? + "\n";
        self.inner
            .write_atomic(&self.inner.dir.join(SETTINGS_FILE), text.as_bytes())
            .map_err(|e| format!("could not save the spend settings: {e}"))?;
        let mut st = self.inner.state.lock();
        st.settings = next;
        st.file = SettingsFile::Loaded;
        Ok(())
    }

    /// The owner said yes in `preview`: every line's item, shop and unit price is approved for
    /// its feature (shop 399 never is), and with `daily_cap` the account's cap is set too.
    /// Owner's window only.
    pub fn owner_approve(&self, preview: &Preview, daily_cap: Option<Gold>) -> Result<(), String> {
        let at = stamp(self.inner.clock.now());
        self.save_settings(|s| {
            for line in &preview.lines {
                if line.shop_id != BLOCKED_SHOP
                    && s.approval(preview.feature, line.item_id, line.shop_id, line.unit_price).is_none()
                {
                    s.approvals.push(Approval {
                        feature: preview.feature,
                        item_id: line.item_id,
                        shop_id: line.shop_id,
                        unit_price: line.unit_price,
                        item: line.item.clone(),
                        approved_at: at.clone(),
                    });
                }
            }
            if let Some(cap) = daily_cap {
                s.accounts.entry(preview.account.clone()).or_default().daily_cap = cap;
            }
        })
    }

    /// The preview of `purchases` for `account` (nothing is written).
    pub fn preview(&self, feature: Feature, account: &AccountKey, purchases: &[Purchase], gold_now: Option<Gold>) -> Preview {
        let (lines, limits, switch_on) = {
            let st = self.inner.state.lock();
            let lines: Vec<PreviewLine> = purchases.iter().map(|p| preview_line(&st.settings, feature, p)).collect();
            (lines, st.settings.limits(account), st.settings.switch(feature))
        };
        let total = lines.iter().fold(0, |sum: Gold, l| sum.saturating_add(l.total));
        let spent_today = self.inner.spent_on(account, self.inner.clock.now().date_naive()).ok();
        let cap_left = spent_today.map_or(0, |s| (limits.daily_cap - s).max(0));
        Preview {
            feature,
            account: account.clone(),
            lines,
            total,
            gold_now,
            gold_floor: limits.gold_floor,
            daily_cap: limits.daily_cap,
            spent_today,
            cap_left,
            proposed_cap: limits.daily_cap.max(spent_today.unwrap_or(0).saturating_add(total)),
            switch_on,
        }
    }

    /// Starts a spending trip, the only one across all tabs, or says why not.
    pub fn begin_trip(&self, req: TripRequest) -> Result<Trip, Refusal> {
        let now = self.inner.clock.now();
        let kid = self.inner.secret().map_err(Refusal::Ledger)?.id.clone();
        let mut st = self.inner.state.lock();
        if !req.origin.may_spend_on(req.feature) {
            return Err(Refusal::WrongOrigin { origin: req.origin, feature: req.feature });
        }
        if !st.settings.switch(req.feature) {
            return Err(Refusal::SwitchOff(req.feature));
        }
        if req.queue_active || st.queues > 0 {
            return Err(Refusal::InQueue);
        }
        if req.run_active || st.runs.contains_key(&req.tab) {
            return Err(Refusal::InRun);
        }
        if let Some(start) = st.next_starts.get(&req.tab) {
            let in_secs = (*start - now).num_seconds();
            if in_secs <= SCHEDULE_CLEARANCE_SECS {
                return Err(Refusal::ScheduledSoon { in_secs: in_secs.max(0) });
            }
        }
        if let Some(tab) = st.busy_tab() {
            return Err(Refusal::Busy { tab });
        }
        if let Some(last) = st.last_trip_start {
            let waited = (now - last).num_seconds();
            if waited < 0 {
                // The clock went back: wait one full spacing from now.
                st.last_trip_start = Some(now);
                return Err(Refusal::TooSoon { wait_secs: TRIP_SPACING_SECS });
            }
            if waited < TRIP_SPACING_SECS {
                return Err(Refusal::TooSoon { wait_secs: TRIP_SPACING_SECS - waited });
            }
        }
        st.next_id += 1;
        let id = st.next_id;
        st.trip = Some(ActiveTrip {
            id,
            tab: req.tab,
            feature: req.feature,
            purchases: 0,
            targets: HashSet::new(),
            stopped: None,
        });
        st.last_trip_start = Some(now);
        Ok(Trip { book: self.clone(), id, account: req.account, kid, feature: req.feature, origin: req.origin })
    }

    /// The tab a spending trip, or a purchase whose trip was let go, is under way on, if any.
    pub fn trip_tab(&self) -> Option<u64> {
        self.inner.state.lock().busy_tab()
    }

    /// RUN-START asks before any run starts on `tab` (a script, a quest chain, a scheduled
    /// task). Refused with "busy: spending trip" while a spending trip or a purchase is under
    /// way on that tab; otherwise the lock keeps trips off the tab until it is dropped. The
    /// check and the lock are one step, so a trip cannot slip in between.
    pub fn begin_run(&self, tab: u64) -> Result<RunLock, Refusal> {
        let mut st = self.inner.state.lock();
        if st.busy_tab() == Some(tab) {
            return Err(Refusal::TripOnTab { tab });
        }
        *st.runs.entry(tab).or_insert(0) += 1;
        Ok(RunLock { book: self.clone(), tab })
    }

    /// The army queue asks before it starts. Refused while a spending trip or a purchase is
    /// under way on any tab (the queue waits for it to end); otherwise no trip starts, on any
    /// tab, until the lock is dropped.
    pub fn begin_queue(&self) -> Result<QueueLock, Refusal> {
        let mut st = self.inner.state.lock();
        if let Some(tab) = st.busy_tab() {
            return Err(Refusal::Busy { tab });
        }
        st.queues += 1;
        Ok(QueueLock { book: self.clone() })
    }

    /// The scheduler says when `tab`'s next scheduled start is (`None`: nothing scheduled). No
    /// trip starts on that tab [`SCHEDULE_CLEARANCE_SECS`] or less before it, or once it is due
    /// and has not started.
    pub fn set_next_scheduled_start(&self, tab: u64, at: Option<DateTime<FixedOffset>>) {
        let mut st = self.inner.state.lock();
        match at {
            Some(at) => st.next_starts.insert(tab, at),
            None => st.next_starts.remove(&tab),
        };
    }

    /// Gold counted against `account`'s cap today.
    pub fn spent_today(&self, account: &AccountKey) -> Result<Gold, String> {
        self.inner.spent_on(account, self.inner.clock.now().date_naive())
    }

    /// Today's ledger lines for `account`, oldest first.
    pub fn today_lines(&self, account: &AccountKey) -> Result<Vec<LedgerLine>, String> {
        let today = self.inner.clock.now().date_naive();
        let key = day_key(today);
        let mut lines = self.inner.read_month(&ledger_file(&self.inner.dir, today))?.lines;
        lines.retain(|l| &l.account == account && l.day == key);
        Ok(lines)
    }

    /// How many purchases of a listing restock may make now: what brings the bag and the bank
    /// together back to the target, within the bag's room, the gold above the floor and what
    /// is left of today's cap. Copies in the bank count: when they are enough, nothing is
    /// bought. An unreadable count, bank or gold buys nothing.
    pub fn restock_quantity(&self, account: &AccountKey, count: RestockCount, unit_price: Gold, gold_now: Option<Gold>) -> Result<u32, Refusal> {
        let in_bag = count.in_bag.ok_or(Refusal::CountUnknown)?;
        if in_bag >= count.to {
            return Err(Refusal::NothingNeeded);
        }
        let in_bank = count.in_bank.ok_or(Refusal::BankUnknown)?;
        if in_bag.saturating_add(in_bank) >= count.to {
            return Err(Refusal::BankHoldsEnough { in_bank });
        }
        if unit_price <= 0 {
            return Err(Refusal::BadPurchase("the price is not known"));
        }
        let per = count.per_purchase.max(1);
        let need = (count.to - in_bag - in_bank).div_ceil(per);
        let room = count.room / per;
        let limits = self.settings().limits(account);
        let gold = gold_now.ok_or(Refusal::GoldUnknown)?;
        let by_gold = ((gold - limits.gold_floor).max(0) / unit_price).min(Gold::from(u32::MAX));
        let spent = self.spent_today(account).map_err(Refusal::Ledger)?;
        let by_cap = ((limits.daily_cap - spent).max(0) / unit_price).min(Gold::from(u32::MAX));
        let q = need.min(room).min(by_gold as u32).min(by_cap as u32);
        if q > 0 {
            Ok(q)
        } else if room == 0 {
            Err(Refusal::NoRoom)
        } else if by_cap == 0 {
            Err(Refusal::Cap { cap: limits.daily_cap, spent, asked: unit_price })
        } else {
            Err(Refusal::Gold { have: gold, need: unit_price.saturating_add(limits.gold_floor) })
        }
    }

    /// Switch states, and for `account` its cap, floor and today's spending.
    pub fn status(&self, account: Option<&AccountKey>) -> SpendStatus {
        let mut status = {
            let st = self.inner.state.lock();
            let limits = account.map(|a| st.settings.limits(a));
            SpendStatus {
                restock: st.settings.restock,
                auto_enhance: st.settings.auto_enhance,
                daily_cap: limits.map(|l| l.daily_cap),
                gold_floor: limits.map(|l| l.gold_floor),
                spent_today: None,
                trip_tab: st.busy_tab(),
                trip_feature: st.trip.as_ref().map(|t| t.feature),
                approvals: st.settings.approvals.len(),
                note: st.file.note(),
            }
        };
        status.spent_today = account.and_then(|a| self.inner.spent_on(a, self.inner.clock.now().date_naive()).ok());
        status
    }

    /// The per-item enhancement record (empty before the first enhancement).
    pub fn enhanced_items(&self) -> Result<EnhancedItems, String> {
        read_enhanced(&self.inner.dir.join(LEDGER_DIR).join(ENHANCED_FILE))
            .map_err(|(e, _)| format!("the enhancement record cannot be read ({e})"))
    }

    /// The last enhancement of one account's item, for the resolver.
    pub fn last_enhancement(&self, account: &AccountKey, char_item_id: i32) -> Option<EnhancedItem> {
        self.enhanced_items().ok()?.get(account, char_item_id).cloned()
    }

    /// Records how a permit ended: the ledger line is finished in place, a failure is kept for
    /// the session and stops the trip, and a verified enhancement updates the item record.
    fn finish_line(&self, trip_id: u64, path: &Path, mut line: LedgerLine, outcome: Option<Outcome>) -> Result<LedgerLine, String> {
        let now = self.inner.clock.now();
        let _files = self.inner.files.lock();
        let mut st = self.inner.state.lock();
        let mut stop: Option<String> = None;
        match outcome {
            Some(Outcome::Bought { gold_after, verified }) => {
                line.state = LineState::Done;
                line.sent = Some(true);
                line.gold_after = gold_after;
                line.verified = verified;
                if !verified {
                    stop = Some("the last purchase could not be checked".into());
                }
            }
            Some(Outcome::NotSent { reason }) => {
                line.state = LineState::Failed;
                line.sent = Some(false);
                line.reason = Some(plain(&reason, 2 * NAME_MAX));
            }
            Some(Outcome::Failed { gold_after, reason }) => {
                line.state = LineState::Failed;
                line.sent = Some(true);
                line.gold_after = gold_after;
                line.reason = Some(plain(&reason, 2 * NAME_MAX));
            }
            None => {
                line.state = LineState::Failed;
                line.sent = None;
                line.reason = Some("the purchase was not finished".into());
            }
        }
        line.finished_at = Some(stamp(now));
        if line.state == LineState::Failed {
            stop = line.reason.clone();
        }
        // Anything but a checked purchase is not tried again this session: a failure, a message
        // that never left, one whose fate is unknown, and one that went through unchecked (it
        // may have worked, and the owner's button has no 24-hour rule to stop a second buy).
        if !(line.state == LineState::Done && line.verified) {
            st.failed.insert(FailKey {
                account: line.account.clone(),
                feature: line.feature,
                item_id: line.item_id,
                char_item_id: line.piece.as_ref().map_or(0, |p| p.char_item_id),
            });
        }
        st.in_flight = None;
        if let Some(trip) = st.trip.as_mut().filter(|t| t.id == trip_id)
            && let Some(why) = stop
        {
            trip.stopped.get_or_insert(why);
        }
        // Memory is settled; the disk work goes on without it (the file lock is still held, so
        // the next purchase reads this line finished).
        drop(st);
        self.inner
            .replace_line(path, &line)
            .map_err(|e| format!("could not finish the spend ledger line (it stays counted in full): {e}"))?;
        if line.state == LineState::Done && line.verified && line.feature == Feature::Enhance {
            self.inner.record_enhancement(&line, now)?;
        }
        Ok(line)
    }
}

fn preview_line(settings: &SpendSettings, feature: Feature, p: &Purchase) -> PreviewLine {
    PreviewLine {
        item_id: p.item_id,
        item: plain(&p.item, NAME_MAX),
        shop_id: p.shop_id,
        map: p.map.as_deref().map(|m| plain(m, NAME_MAX)),
        quantity: p.quantity,
        unit_price: p.unit_price,
        total: p.unit_price.saturating_mul(Gold::from(p.quantity)),
        piece: p.piece.as_ref().map(PiecePlan::plain),
        approved: settings.approval(feature, p.item_id, p.shop_id, p.unit_price).is_some(),
    }
}

impl Trip {
    /// Asks to make one purchase. On yes the ledger line is written (pending) before the permit
    /// is handed out, so the buy or enhancement message may leave only after it is on disk.
    /// `gold_now` is the gold read just before; `None` (unreadable) buys nothing.
    pub fn authorize(&mut self, p: &Purchase, gold_now: Option<Gold>) -> Result<Permit, Refusal> {
        let inner = &self.book.inner;
        let now = inner.clock.now();
        let mut st = inner.state.lock();
        let (tab, purchases, stopped, bought_before) = {
            let trip = st.trip.as_ref().filter(|t| t.id == self.id).ok_or(Refusal::TripOver)?;
            let target = target_of(self.feature, p);
            (trip.tab, trip.purchases, trip.stopped.clone(), trip.targets.contains(&target))
        };
        let open = st.in_flight.is_some();
        if p.shop_id == BLOCKED_SHOP {
            return Err(Refusal::BlockedShop);
        }
        if p.item_id <= 0 || p.shop_id <= 0 {
            return Err(Refusal::BadPurchase("no item or shop"));
        }
        if p.quantity == 0 {
            return Err(Refusal::BadPurchase("a quantity of 0"));
        }
        if p.unit_price <= 0 {
            return Err(Refusal::BadPurchase("the price is not known"));
        }
        if self.feature == Feature::Enhance && (p.quantity != 1 || p.piece.as_ref().is_none_or(|x| x.char_item_id <= 0)) {
            return Err(Refusal::BadPurchase("an enhancement is one purchase for one named item"));
        }
        if !st.settings.switch(self.feature) {
            return Err(Refusal::SwitchOff(self.feature));
        }
        if let Some(why) = stopped {
            return Err(Refusal::TripStopped(why));
        }
        if open {
            return Err(Refusal::PurchaseOpen);
        }
        if purchases >= MAX_PURCHASES_PER_TRIP {
            return Err(Refusal::TripLimit);
        }
        if bought_before {
            return Err(Refusal::OncePerTrip);
        }
        let char_item_id = p.piece.as_ref().map_or(0, |x| x.char_item_id);
        let fail_key = FailKey { account: self.account.clone(), feature: self.feature, item_id: p.item_id, char_item_id };
        if st.failed.contains(&fail_key) {
            return Err(Refusal::FailedBefore);
        }
        if st.settings.approval(self.feature, p.item_id, p.shop_id, p.unit_price).is_none() {
            return Err(Refusal::NeedsYes(Box::new(preview_line(&st.settings, self.feature, p))));
        }
        let total = p
            .unit_price
            .checked_mul(Gold::from(p.quantity))
            .ok_or(Refusal::BadPurchase("the total is too large"))?;
        let limits = st.settings.limits(&self.account);
        let gold = gold_now.ok_or(Refusal::GoldUnknown)?;
        let need = total.saturating_add(limits.gold_floor);
        if gold < need {
            return Err(Refusal::Gold { have: gold, need });
        }
        let today = now.date_naive();
        st.next_id += 1;
        let line = LedgerLine {
            v: LEDGER_VERSION,
            id: format!("{}-{}", now.timestamp_millis(), st.next_id),
            at: stamp(now),
            day: day_key(today),
            state: LineState::Pending,
            feature: self.feature,
            origin: self.origin,
            account: self.account.clone(),
            kid: Some(self.kid.clone()),
            item_id: p.item_id,
            item: plain(&p.item, NAME_MAX),
            shop_id: p.shop_id,
            map: p.map.as_deref().map(|m| plain(m, NAME_MAX)),
            quantity: p.quantity,
            unit_price: p.unit_price,
            total,
            gold_before: gold,
            gold_after: None,
            sent: None,
            verified: false,
            piece: p.piece.as_ref().map(|x| Piece { char_item_id: x.char_item_id, class: plain(&x.class, NAME_MAX) }),
            reason: None,
            finished_at: None,
            run: None,
            ac: None,
        };
        // Every check memory can make has passed. Hold the purchase slot (no other purchase, no
        // run start on this tab, no queue start) and finish on disk without the book's state:
        // the cap and the 24-hour rule need the ledger, and the line must be on disk before the
        // permit is handed out.
        st.in_flight = Some(tab);
        drop(st);
        let written = inner.write_pending(&line, limits.daily_cap, now);
        let mut st = inner.state.lock();
        match written {
            Ok(path) => {
                if let Some(trip) = st.trip.as_mut().filter(|t| t.id == self.id) {
                    trip.purchases += 1;
                    trip.targets.insert(target_of(self.feature, p));
                }
                Ok(Permit { book: self.book.clone(), trip_id: self.id, path, line, finished: false })
            }
            Err(refusal) => {
                if st.in_flight == Some(tab) {
                    st.in_flight = None;
                }
                Err(refusal)
            }
        }
    }

    /// Stops the trip: nothing more is authorized on it (a failure seen outside a purchase).
    pub fn stop(&mut self, reason: &str) {
        let mut st = self.book.inner.state.lock();
        if let Some(trip) = st.trip.as_mut().filter(|t| t.id == self.id) {
            trip.stopped.get_or_insert_with(|| plain(reason, 2 * NAME_MAX));
        }
    }

    pub fn feature(&self) -> Feature {
        self.feature
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }
}

impl Drop for Trip {
    fn drop(&mut self) {
        let mut st = self.book.inner.state.lock();
        if st.trip.as_ref().is_some_and(|t| t.id == self.id) {
            st.trip = None;
        }
    }
}

/// What one trip buys at most once: the piece for an enhancement, the item for restock.
fn target_of(feature: Feature, p: &Purchase) -> i32 {
    match feature {
        Feature::Enhance => p.piece.as_ref().map_or(0, |x| x.char_item_id),
        Feature::Restock | Feature::Chain => p.item_id,
    }
}

impl Permit {
    /// The ledger line as written (pending).
    pub fn line(&self) -> &LedgerLine {
        &self.line
    }

    /// The gold this purchase was authorized for.
    pub fn total(&self) -> Gold {
        self.line.total
    }

    /// Records what happened. The finished line replaces the pending one; when that write
    /// fails, the pending line stays and keeps counting in full.
    pub fn finish(mut self, outcome: Outcome) -> Result<LedgerLine, String> {
        self.finished = true;
        self.book.finish_line(self.trip_id, &self.path, self.line.clone(), Some(outcome))
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if !self.finished
            && let Err(e) = self.book.finish_line(self.trip_id, &self.path, self.line.clone(), None)
        {
            tracing::warn!("{e}");
        }
    }
}

impl Inner {
    /// This install's account key: read from [`ACCOUNT_KEY_FILE`], or made there when there is
    /// none. A file that is there and cannot be read is an error and is left as it is: a new
    /// key would give every account a new name and set every cap back to 0.
    fn secret(&self) -> Result<&KeySecret, String> {
        if let Some(s) = self.secret.get() {
            return Ok(s);
        }
        let _files = self.files.lock();
        if let Some(s) = self.secret.get() {
            return Ok(s);
        }
        let path = self.dir.join(ACCOUNT_KEY_FILE);
        let damaged = || {
            format!("the spend account key ({ACCOUNT_KEY_FILE} in the settings folder) cannot be read, so nothing is bought")
        };
        let secret = match std::fs::read_to_string(&path) {
            Ok(text) => KeySecret::parse(&text).ok_or_else(damaged)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.make_secret(&path).map_err(|e| {
                format!("could not make the spend account key, so nothing is bought: {e}")
            })?,
            Err(_) => return Err(damaged()),
        };
        Ok(self.secret.get_or_init(|| secret))
    }

    /// Makes the install's key: 32 random bytes, written owner-only to a temporary file,
    /// flushed, then linked into place only when no key is there yet (a key that appeared
    /// meanwhile wins and is read instead).
    fn make_secret(&self, path: &Path) -> io::Result<KeySecret> {
        use std::io::Read as _;
        let mut key = [0u8; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut key)?;
        if key.iter().all(|b| *b == 0) {
            return Err(io::Error::other("the random source gave nothing"));
        }
        let dir = path.parent().ok_or_else(|| io::Error::other("the path has no folder"))?;
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".{ACCOUNT_KEY_FILE}.{}.tmp", std::process::id()));
        {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut f = options.open(&tmp)?;
            f.write_all(format!("{}\n", hex(&key)).as_bytes())?;
            f.sync_all()?;
        }
        let linked = std::fs::hard_link(&tmp, path);
        let _ = std::fs::remove_file(&tmp);
        match linked {
            Ok(()) => {
                self.flush_folder(dir)?;
                Ok(KeySecret::new(key))
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                KeySecret::parse(&std::fs::read_to_string(path)?).ok_or_else(|| io::Error::other("the key file is damaged"))
            }
            Err(e) => Err(e),
        }
    }

    /// Reads a month file (empty when there is none yet).
    fn month_text(&self, path: &Path) -> io::Result<String> {
        #[cfg(test)]
        self.month_reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        match std::fs::read_to_string(path) {
            Ok(t) => Ok(t),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e),
        }
    }

    /// Reads and checks a month of the ledger (see [`read_month`]).
    fn read_month(&self, path: &Path) -> Result<Month, String> {
        #[cfg(test)]
        self.month_reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        read_month(path)
    }

    /// The disk half of [`Trip::authorize`], under the file lock: one read of the month gives
    /// today's spending and, for an automatic enhancement, the item's last change; then the
    /// pending line goes in. Returns the month file the line is in.
    fn write_pending(&self, line: &LedgerLine, daily_cap: Gold, now: DateTime<FixedOffset>) -> Result<PathBuf, Refusal> {
        let _files = self.files.lock();
        let today = now.date_naive();
        let path = ledger_file(&self.dir, today);
        let month = self.read_month(&path).map_err(Refusal::Ledger)?;
        if line.feature == Feature::Enhance && line.origin.automatic() {
            let char_item_id = line.piece.as_ref().map_or(0, |p| p.char_item_id);
            let last = self.last_auto_change(&month, char_item_id, now).map_err(Refusal::Ledger)?;
            if let Some(last) = last {
                let since = now - last;
                let window = chrono::Duration::hours(AUTO_ENHANCE_ITEM_HOURS);
                if since < window {
                    let left = window - since;
                    let hours_left = (left.num_minutes() + 59) / 60;
                    return Err(Refusal::RecentlyEnhanced { hours_left: hours_left.max(1) });
                }
            }
        }
        let spent = spent_in(&month, &line.account, line.kid.as_deref().unwrap_or_default(), today);
        if spent.saturating_add(line.total) > daily_cap {
            return Err(Refusal::Cap { cap: daily_cap, spent, asked: line.total });
        }
        self.append_line(&path, month.text, line)
            .map_err(|e| Refusal::Ledger(format!("could not write the spend ledger, so nothing is bought: {e}")))?;
        Ok(path)
    }

    /// Adds one line to its month file, given the text read from it. The whole file is written
    /// again and renamed into place, so a crash leaves the earlier lines exactly as they were.
    fn append_line(&self, path: &Path, text: String, line: &LedgerLine) -> io::Result<()> {
        let mut bytes = text.into_bytes();
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        serde_json::to_writer(&mut bytes, line).map_err(io::Error::other)?;
        bytes.push(b'\n');
        self.write_atomic(path, &bytes)
    }

    /// Replaces the line with `line.id` (every other line kept byte for byte), or adds it when
    /// it is gone.
    fn replace_line(&self, path: &Path, line: &LedgerLine) -> io::Result<()> {
        let text = self.month_text(path)?;
        let new = serde_json::to_string(line).map_err(io::Error::other)?;
        let mut out = String::with_capacity(text.len() + new.len() + 1);
        let mut found = false;
        for raw in text.lines() {
            let same = !found
                && serde_json::from_str::<serde_json::Value>(raw)
                    .ok()
                    .is_some_and(|v| v.get("id").and_then(serde_json::Value::as_str) == Some(line.id.as_str()));
            out.push_str(if same { &new } else { raw });
            out.push('\n');
            found |= same;
        }
        if !found {
            out.push_str(&new);
            out.push('\n');
        }
        self.write_atomic(path, out.as_bytes())
    }

    /// Gold counted against `account` on the local `day`.
    fn spent_on(&self, account: &AccountKey, day: chrono::NaiveDate) -> Result<Gold, String> {
        let kid = self.secret()?.id.clone();
        Ok(spent_in(&self.read_month(&ledger_file(&self.dir, day))?, account, &kid, day))
    }

    /// When an automatic trigger or a script last asked to enhance this item: from the ledger
    /// (`month`, this month's lines, and the month a day back when that is another file; any
    /// line but a failure whose message never left) and from the item record. EN8 counts per
    /// item (CharItemID), so any account's line or record for it counts, under any install key:
    /// a lost key file cannot lift the rule. (Whether the game ever reuses a CharItemID across
    /// characters is unconfirmed against the live game; matching on the item alone can only
    /// make the rule stricter.)
    fn last_auto_change(&self, month: &Month, char_item_id: i32, now: DateTime<FixedOffset>) -> Result<Option<DateTime<FixedOffset>>, String> {
        let this = ledger_file(&self.dir, now.date_naive());
        let back = ledger_file(&self.dir, (now - chrono::Duration::hours(AUTO_ENHANCE_ITEM_HOURS)).date_naive());
        let earlier = if back == this { None } else { Some(self.read_month(&back)?) };
        let mut last: Option<DateTime<FixedOffset>> = None;
        for l in month.lines.iter().chain(earlier.iter().flat_map(|m| m.lines.iter())) {
            let left = !(l.state == LineState::Failed && l.sent == Some(false));
            if l.feature == Feature::Enhance
                && l.origin.automatic()
                && left
                && l.piece.as_ref().is_some_and(|p| p.char_item_id == char_item_id)
            {
                last = last.max(l.at_time());
            }
        }
        let record = read_enhanced(&self.dir.join(LEDGER_DIR).join(ENHANCED_FILE))
            .map_err(|(e, _)| format!("the enhancement record cannot be read ({e}), so automatic enhancement waits"))?;
        let recorded = record
            .items
            .iter()
            .filter(|r| r.char_item_id == char_item_id)
            .filter_map(|r| r.auto_at.as_deref().and_then(|t| DateTime::parse_from_rfc3339(t).ok()))
            .max();
        Ok(last.max(recorded))
    }

    /// Writes a verified enhancement into the item record. An unreadable record is kept aside
    /// first; one that cannot be kept is never written over.
    fn record_enhancement(&self, line: &LedgerLine, now: DateTime<FixedOffset>) -> Result<(), String> {
        let Some(piece) = &line.piece else { return Ok(()) };
        let path = self.dir.join(LEDGER_DIR).join(ENHANCED_FILE);
        let mut record = match read_enhanced(&path) {
            Ok(r) => r,
            Err((error, text)) => {
                if text.is_empty() || keep_aside(&path, "enhanced-items", &text, now).is_none() {
                    return Err(format!("the enhancement record cannot be read ({error}) and was left as it is"));
                }
                EnhancedItems::default()
            }
        };
        let at = stamp(now);
        let auto_at = line.origin.automatic().then(|| at.clone());
        match record.items.iter_mut().find(|i| i.account == line.account && i.char_item_id == piece.char_item_id) {
            Some(item) => {
                item.enh_id = line.item_id;
                item.at = at;
                item.class.clone_from(&piece.class);
                item.origin = line.origin;
                if auto_at.is_some() {
                    item.auto_at = auto_at;
                }
            }
            None => record.items.push(EnhancedItem {
                account: line.account.clone(),
                char_item_id: piece.char_item_id,
                enh_id: line.item_id,
                at,
                class: piece.class.clone(),
                origin: line.origin,
                auto_at,
            }),
        }
        let text = serde_json::to_string_pretty(&record).map_err(|e| e.to_string())? + "\n";
        self.write_atomic(&path, text.as_bytes())
            .map_err(|e| format!("could not save the enhancement record: {e}"))
    }

    /// Writes `bytes` to `path`, readable only by the owner, through a temporary file in the same
    /// folder, a flush to disk and a rename: a crash leaves either the old file or the new one.
    /// The folder is flushed after the rename, so a power cut cannot undo the rename once this
    /// returns (and a folder made here is flushed into its parent first).
    fn write_atomic(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let dir = path.parent().ok_or_else(|| io::Error::other("the path has no folder"))?;
        if !dir.is_dir() {
            std::fs::create_dir_all(dir)?;
            if let Some(parent) = dir.parent() {
                self.flush_folder(parent)?;
            }
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("spend");
        let tmp = dir.join(format!(".{name}.tmp"));
        {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut f = options.open(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        #[cfg(test)]
        if self.crash_before_rename.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(io::Error::other("stopped before the rename (test)"));
        }
        #[cfg(test)]
        if let Some((reached, go)) = self.pause_before_rename.lock().take() {
            let _ = reached.send(());
            let _ = go.recv();
        }
        std::fs::rename(&tmp, path)?;
        #[cfg(test)]
        self.trace.lock().push(format!("rename {name}"));
        self.flush_folder(dir)
    }

    /// Flushes a folder's entries to disk. A file system that cannot flush a folder (it answers
    /// "invalid" or "not supported") has nothing more to give, and that is not an error.
    fn flush_folder(&self, dir: &Path) -> io::Result<()> {
        match std::fs::File::open(dir).and_then(|d| d.sync_all()) {
            Ok(()) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported) => {}
            Err(e) => return Err(e),
        }
        #[cfg(test)]
        self.trace.lock().push(format!(
            "flush {}",
            if dir == self.dir { "settings".into() } else { dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()) }
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A clock the test moves by hand. Central time in winter (UTC-6).
    struct FakeClock(Mutex<DateTime<FixedOffset>>);

    impl FakeClock {
        fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> Arc<Self> {
            let tz = FixedOffset::west_opt(6 * 3600).unwrap();
            Arc::new(Self(Mutex::new(tz.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap())))
        }

        fn advance_secs(&self, secs: i64) {
            let mut t = self.0.lock();
            *t += chrono::Duration::seconds(secs);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> DateTime<FixedOffset> {
            *self.0.lock()
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bq-spend-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The install key test books use (kept in memory, so most tests write no key file).
    const TEST_KEY: [u8; 32] = [7; 32];

    /// A book on `dir` with the test key. The tests of the key file itself use
    /// [`SpendBook::open`] alone.
    fn book(dir: &Path, clock: &Arc<FakeClock>) -> SpendBook {
        let b = SpendBook::open(dir, clock.clone() as Arc<dyn Clock>);
        assert!(b.inner.secret.set(KeySecret::new(TEST_KEY)).is_ok());
        b
    }

    fn key(name: &str) -> AccountKey {
        AccountKey::keyed(&KeySecret::new(TEST_KEY), name).unwrap()
    }

    /// Every file the book wrote, as text.
    fn all_text(dir: &Path) -> String {
        let mut out = String::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(p) = stack.pop() {
            for e in std::fs::read_dir(&p).unwrap().flatten() {
                let path = e.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
                }
            }
        }
        out
    }

    #[test]
    fn fresh_install_spends_nothing() {
        let dir = scratch("fresh");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = book(&dir, &clock);
        let s = b.settings();
        assert!(!s.switch(Feature::Restock), "restock is off by default");
        assert!(!s.switch(Feature::Enhance), "auto-enhance is off by default");
        assert_eq!(s.limits(&key("anyone")).daily_cap, 0, "the cap is 0 until the owner sets one");
        assert_eq!(b.settings_file(), SettingsFile::Missing);
        assert!(!dir.join(SETTINGS_FILE).exists(), "opening writes nothing");
    }

    #[test]
    fn a_gear_purchase_is_written_as_an_enhancement() {
        let dir = scratch("gear");
        let clock = FakeClock::at(2026, 12, 23, 10, 0);
        let b = SpendBook::open(&dir, clock as Arc<dyn Clock>);
        let bought = ChainPurchase {
            login: "SomeHero",
            run_id: "run",
            item_id: 2972,
            item: "Fighter Weapon Enhancement",
            shop_id: 141,
            map: "trainers",
            quantity: 1,
            unit_gold: 760,
            ac: None,
            gold_before: 5000,
        };
        b.record_gear(&bought, 11).unwrap();
        let text = all_text(&dir);
        for part in ["\"feature\":\"enhance\"", "\"char_item_id\":11", "\"item_id\":2972", "760"] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(!text.to_lowercase().contains("somehero"));
    }

    #[test]
    fn account_key_is_hashed() {
        let dir = scratch("key");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let open = |dir: &Path| SpendBook::open(dir, clock.clone() as Arc<dyn Clock>);
        let b = open(&dir);
        let file = dir.join(ACCOUNT_KEY_FILE);
        assert!(!file.exists(), "opening writes nothing");
        let k = b.account_key("  SomeHero ").unwrap();
        assert_eq!(k, b.account_key("somehero").unwrap(), "case and spaces do not make a second account");
        assert_eq!(k.as_str().len(), 64);
        assert_ne!(k.as_str(), hex(&Sha256::digest(b"somehero")), "a plain hash of a guessed login does not find it");
        assert!(b.account_key("   ").is_err());
        assert!(AccountKey::try_from("SomeHero".to_string()).is_err(), "a file cannot name an account by login");

        // The install key: made on first use, owner-only, outside the ledger folder; the same
        // after a restart, and another install names the same login differently.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.len() == 65 && text.ends_with('\n') && text[..64].bytes().all(|c| c.is_ascii_hexdigit()), "{text:?}");
        assert!(!file.starts_with(dir.join(LEDGER_DIR)), "a ledger shared alone does not carry the key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(open(&dir).account_key("SomeHero").unwrap(), k);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text, "never made twice");
        assert_ne!(open(&scratch("key-other")).account_key("SomeHero").unwrap(), k);

        b.owner_set_limits(&k, AccountLimits { daily_cap: 5000, gold_floor: 0 }).unwrap();
        let all = all_text(&dir).to_lowercase();
        assert!(all.contains(k.as_str()));
        assert!(!all.contains("somehero"), "the login name is never written");
    }

    #[test]
    fn hmac_matches_rfc_4231() {
        let hmac = |key: &[u8], data: &[u8]| hex(&hmac_sha256(key, data));
        assert_eq!(hmac(&[0x0b; 20], b"Hi There"), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        assert_eq!(hmac(b"Jefe", b"what do ya want for nothing?"), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        // Case 6: a key longer than the block is hashed first.
        assert_eq!(
            hmac(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First"),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn damaged_account_key_stops_spending() {
        let dir = scratch("badkey");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let file = dir.join(ACCOUNT_KEY_FILE);
        for damaged in ["", "not a key\n", &"A".repeat(64)] {
            std::fs::write(&file, damaged).unwrap();
            let b = SpendBook::open(&dir, clock.clone() as Arc<dyn Clock>);
            let err = b.account_key("SomeHero").unwrap_err();
            assert!(err.contains("cannot be read") && err.contains("nothing is bought"), "{err}");
            let r = TripRequest { account: key(HERO), ..req(1, Feature::Restock, Origin::Owner) };
            assert_eq!(b.begin_trip(r).map(|_| ()).unwrap_err().code(), "ledger");
            assert!(b.spent_today(&key(HERO)).is_err(), "today's spending is not known without the key");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged, "left as it is");
        }
    }

    #[test]
    fn lost_account_key_still_counts_todays_spending() {
        // The key file goes missing after purchases were made: every account gets a new name
        // and a cap of 0, and the day's earlier purchases still count against any new cap, and
        // the 24-hour rule still holds for the items they enhanced.
        let dir = scratch("lostkey");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let open = || SpendBook::open(&dir, clock.clone() as Arc<dyn Clock>);
        let b = open();
        let old = b.account_key(HERO).unwrap();
        b.owner_set_switch(Feature::Restock, true).unwrap();
        b.owner_set_switch(Feature::Enhance, true).unwrap();
        b.owner_set_limits(&old, AccountLimits { daily_cap: 10_000, gold_floor: 0 }).unwrap();
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        approve_all(&b, Feature::Enhance, &[enh(41, 900, 1000, "Lich")]);
        let mut t = b.begin_trip(TripRequest { account: old.clone(), ..req(1, Feature::Restock, Origin::Owner) }).unwrap();
        t.authorize(&philtre(2500), Some(100_000)).unwrap().finish(bought(95_000)).unwrap();
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(TripRequest { account: old.clone(), ..req(1, Feature::Enhance, Origin::AutoEnhance) }).unwrap();
        t.authorize(&enh(41, 900, 1000, "Lich"), Some(95_000)).unwrap().finish(bought(94_000)).unwrap();
        drop(t);
        assert_eq!(b.spent_today(&old).unwrap(), 6000);

        std::fs::remove_file(dir.join(ACCOUNT_KEY_FILE)).unwrap();
        let b = open();
        let new = b.account_key(HERO).unwrap();
        assert_ne!(new, old, "a new key names the account anew");
        assert_eq!(b.settings().limits(&new).daily_cap, 0, "so its cap is back to 0");
        b.owner_set_limits(&new, AccountLimits { daily_cap: 10_000, gold_floor: 0 }).unwrap();
        assert_eq!(b.spent_today(&new).unwrap(), 6000, "the day's earlier purchases still count");
        assert_eq!(b.spent_today(&key("Anyone")).unwrap(), 6000, "against every account");
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(TripRequest { account: new.clone(), ..req(1, Feature::Restock, Origin::Owner) }).unwrap();
        let mut big = philtre(2500);
        big.item_id = 502;
        big.quantity = 2;
        approve_all(&b, Feature::Restock, std::slice::from_ref(&big));
        assert_eq!(
            t.authorize(&big, Some(100_000)).map(|_| ()).unwrap_err(),
            Refusal::Cap { cap: 10_000, spent: 6000, asked: 5000 }
        );
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(TripRequest { account: new.clone(), ..req(1, Feature::Enhance, Origin::AutoEnhance) }).unwrap();
        assert_eq!(t.authorize(&enh(41, 900, 1000, "Lich"), Some(95_000)).map(|_| ()).unwrap_err().code(), "recently_enhanced");
        // A new day under the new key starts from 0.
        drop(t);
        clock.advance_secs(24 * 3600);
        assert_eq!(b.spent_today(&new).unwrap(), 0);
    }

    #[test]
    fn settings_round_trip_and_are_owner_only() {
        let dir = scratch("round");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = book(&dir, &clock);
        b.owner_set_switch(Feature::Restock, true).unwrap();
        b.owner_set_limits(&key("a"), AccountLimits { daily_cap: -5, gold_floor: 1000 }).unwrap();
        let again = book(&dir, &clock);
        assert_eq!(again.settings(), b.settings());
        assert!(again.settings().restock && !again.settings().auto_enhance);
        assert_eq!(again.settings().limits(&key("a")), AccountLimits { daily_cap: 0, gold_floor: 1000 });
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(SETTINGS_FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn approvals_are_per_item_shop_and_price() {
        let mut s = SpendSettings::default();
        s.approvals.push(Approval {
            feature: Feature::Restock,
            item_id: 10,
            shop_id: 2036,
            unit_price: 2500,
            item: "Philtre".into(),
            approved_at: String::new(),
        });
        assert!(s.approval(Feature::Restock, 10, 2036, 2500).is_some());
        assert!(s.approval(Feature::Restock, 10, 2036, 2600).is_none(), "a higher price is a new purchase");
        assert!(s.approval(Feature::Restock, 10, 2036, 2400).is_none(), "so is a lower one");
        assert!(s.approval(Feature::Restock, 10, 2037, 2500).is_none());
        assert!(s.approval(Feature::Restock, 11, 2036, 2500).is_none());
        assert!(s.approval(Feature::Enhance, 10, 2036, 2500).is_none(), "a yes for restock is not one for enhance");
    }

    #[test]
    fn unreadable_settings_are_kept_and_spend_nothing() {
        let dir = scratch("bad");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let path = dir.join(SETTINGS_FILE);
        let bad = "{\"format\":\"beastquest-spend\",\"version\":1,\"restock\":tru";
        std::fs::write(&path, bad).unwrap();
        let b = book(&dir, &clock);
        assert!(!b.settings().restock && !b.settings().auto_enhance);
        let SettingsFile::Unreadable { kept_as: Some(copy), .. } = b.settings_file() else {
            panic!("expected a kept copy, got {:?}", b.settings_file());
        };
        assert_eq!(copy.file_name().unwrap(), "spend.bad-20261221-100000.json");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), bad);
        assert!(b.settings_file().note().unwrap().contains("Spending is off"));
        // Opening again does not make a second copy, and a save leaves the copy alone.
        let _ = book(&dir, &clock);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        b.owner_set_switch(Feature::Enhance, true).unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), bad);
    }

    #[test]
    fn newer_settings_are_never_saved_over() {
        let dir = scratch("newer");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let path = dir.join(SETTINGS_FILE);
        let newer = "{\"format\":\"beastquest-spend\",\"version\":9,\"restock\":true}";
        std::fs::write(&path, newer).unwrap();
        let b = book(&dir, &clock);
        assert_eq!(b.settings_file(), SettingsFile::Newer { version: 9 });
        assert!(!b.settings().restock, "a newer file's switches are not trusted");
        assert!(b.owner_set_switch(Feature::Restock, false).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn plain_text_is_capped_and_single_line() {
        assert_eq!(plain("  Fate\n\tTonic \u{7}x ", 64), "Fate Tonic x");
        assert_eq!(plain(&"a".repeat(200), NAME_MAX).chars().count(), NAME_MAX);
        assert_eq!(plain("ab cd", 3), "ab");
    }

    #[test]
    fn plain_text_drops_direction_and_invisible_marks() {
        // Direction overrides, isolates and marks, zero-width characters, the byte order mark,
        // soft hyphen, interlinear annotation, tag characters, variation selectors and the
        // Hangul fillers: each renders as nothing or reorders what follows, so none is kept.
        let hidden = [
            '\u{AD}', '\u{34F}', '\u{61C}', '\u{115F}', '\u{1160}', '\u{17B4}', '\u{180B}', '\u{180E}', '\u{200B}',
            '\u{200C}', '\u{200D}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}',
            '\u{2060}', '\u{2064}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '\u{206F}', '\u{3164}', '\u{FE0F}',
            '\u{FEFF}', '\u{FFA0}', '\u{FFF9}', '\u{FFFB}', '\u{1BCA0}', '\u{1D173}', '\u{E0001}', '\u{E0041}',
            '\u{E0100}', '\u{E0FFF}', '\u{600}', '\u{6DD}', '\u{70F}', '\u{110BD}', '\u{13430}',
        ];
        for c in hidden {
            assert_eq!(plain(&format!("Fo{c}rge {c}Weapon{c}"), 64), "Forge Weapon", "U+{:04X} is kept", c as u32);
            assert!(invisible(c), "U+{:04X}", c as u32);
        }
        for c in ['a', 'Z', '7', ' ', '\u{E9}', '\u{5D0}', '\u{627}', '\u{4E00}', '\u{1F600}', '\u{2013}', '\u{FFFD}'] {
            assert!(!invisible(c), "U+{:04X} is visible", c as u32);
        }
        // A name that tries to turn the rest of the line around reaches the preview, the ledger
        // and the refusal plain, and the refusal names the game text only after every number.
        let mut p = Purchase {
            item_id: 501,
            item: "Philtre \u{202E}1 at 0006".into(),
            shop_id: 2036,
            map: Some("alchemy\u{200B}academy\u{2066}".into()),
            quantity: 2,
            unit_price: 2500,
            piece: None,
        };
        let line = preview_line(&SpendSettings::default(), Feature::Restock, &p);
        assert_eq!((line.item.as_str(), line.map.as_deref()), ("Philtre 1 at 0006", Some("alchemyacademy")));
        let m = Refusal::NeedsYes(Box::new(line)).message();
        assert!(m.chars().all(|c| !invisible(c)), "{m:?}");
        assert!(m.ends_with("Philtre 1 at 0006"), "game text comes last: {m}");
        assert!(m.contains("2 at 2500 gold each from shop 2036"), "{m}");
        p.item = "\u{202E}\u{200B}".into();
        assert_eq!(preview_line(&SpendSettings::default(), Feature::Restock, &p).item, "");
    }

    // ---- purchases ----------------------------------------------------------------------------

    const HERO: &str = "SomeHero";

    fn philtre(price: Gold) -> Purchase {
        Purchase {
            item_id: 501,
            item: "Felicitous Philtre".into(),
            shop_id: 2036,
            map: Some("alchemyacademy".into()),
            quantity: 2,
            unit_price: price,
            piece: None,
        }
    }

    fn enh(char_item_id: i32, enh_id: i32, price: Gold, class: &str) -> Purchase {
        Purchase {
            item_id: enh_id,
            item: "Forge Weapon".into(),
            shop_id: 2142,
            map: Some("forge".into()),
            quantity: 1,
            unit_price: price,
            piece: Some(PiecePlan {
                char_item_id,
                slot: "weapon".into(),
                class: class.into(),
                current: "Lucky".into(),
                target: "Forge".into(),
            }),
        }
    }

    fn req(tab: u64, feature: Feature, origin: Origin) -> TripRequest {
        TripRequest { tab, account: key(HERO), feature, origin, run_active: false, queue_active: false }
    }

    /// Both switches on and a cap of `cap` for the test account; nothing approved.
    fn switched_on(dir: &Path, clock: &Arc<FakeClock>, cap: Gold) -> SpendBook {
        let b = book(dir, clock);
        b.owner_set_switch(Feature::Restock, true).unwrap();
        b.owner_set_switch(Feature::Enhance, true).unwrap();
        b.owner_set_limits(&key(HERO), AccountLimits { daily_cap: cap, gold_floor: 0 }).unwrap();
        b
    }

    fn approve_all(b: &SpendBook, feature: Feature, purchases: &[Purchase]) {
        let preview = b.preview(feature, &key(HERO), purchases, None);
        b.owner_approve(&preview, None).unwrap();
    }

    fn ledger_text(dir: &Path, clock: &Arc<FakeClock>) -> String {
        std::fs::read_to_string(ledger_file(dir, clock.now().date_naive())).unwrap_or_default()
    }

    fn bought(gold_after: Gold) -> Outcome {
        Outcome::Bought { gold_after: Some(gold_after), verified: true }
    }

    #[test]
    fn no_purchase_without_approval() {
        let dir = scratch("noyes");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        let cases = [
            (Feature::Restock, Origin::Owner, philtre(2500)),
            (Feature::Restock, Origin::Restock, philtre(2500)),
            (Feature::Enhance, Origin::Owner, enh(7, 900, 40_000, "Lich")),
            (Feature::Enhance, Origin::AutoEnhance, enh(7, 900, 40_000, "Lich")),
            (Feature::Enhance, Origin::Script, enh(7, 900, 40_000, "Lich")),
        ];
        for (feature, origin, p) in &cases {
            clock.advance_secs(TRIP_SPACING_SECS);
            let mut t = b.begin_trip(req(1, *feature, *origin)).unwrap();
            let err = t.authorize(p, Some(1_000_000)).map(|_| ()).unwrap_err();
            let Refusal::NeedsYes(line) = &err else { panic!("{origin:?}: {err:?}") };
            assert_eq!(err.code(), "needs_yes");
            assert_eq!((line.item_id, line.shop_id, line.quantity, line.unit_price), (p.item_id, p.shop_id, p.quantity, p.unit_price));
            assert_eq!(line.total, p.unit_price * Gold::from(p.quantity));
            assert!(!line.approved);
        }
        assert_eq!(ledger_text(&dir, &clock), "", "a refused purchase writes nothing");

        // With every switch off, an approved purchase still gets nothing, from any origin.
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        approve_all(&b, Feature::Enhance, &[enh(7, 900, 40_000, "Lich")]);
        b.owner_set_switch(Feature::Restock, false).unwrap();
        b.owner_set_switch(Feature::Enhance, false).unwrap();
        for (feature, origin, _) in &cases {
            clock.advance_secs(TRIP_SPACING_SECS);
            let err = b.begin_trip(req(1, *feature, *origin)).map(|_| ()).unwrap_err();
            assert_eq!(err, Refusal::SwitchOff(*feature), "{origin:?}");
        }
        // A switch turned off during a trip stops the next purchase.
        b.owner_set_switch(Feature::Enhance, true).unwrap();
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Script)).unwrap();
        b.owner_set_switch(Feature::Enhance, false).unwrap();
        let err = t.authorize(&enh(7, 900, 40_000, "Lich"), Some(1_000_000)).map(|_| ()).unwrap_err();
        assert_eq!(err, Refusal::SwitchOff(Feature::Enhance));
        assert_eq!(ledger_text(&dir, &clock), "");

        // Approved and on: the permit comes, and its line is on disk before anything is sent.
        b.owner_set_switch(Feature::Enhance, true).unwrap();
        let permit = t.authorize(&enh(7, 900, 40_000, "Lich"), Some(1_000_000)).unwrap();
        assert!(ledger_text(&dir, &clock).contains(&permit.line().id));
        permit.finish(bought(960_000)).unwrap();
    }

    #[test]
    fn price_change_needs_new_yes() {
        let dir = scratch("price");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        for price in [2600, 2400, 2501] {
            let err = t.authorize(&philtre(price), Some(1_000_000)).map(|_| ()).unwrap_err();
            assert_eq!(err.code(), "needs_yes", "price {price}");
        }
        let mut moved = philtre(2500);
        moved.shop_id = 2037;
        assert_eq!(t.authorize(&moved, Some(1_000_000)).map(|_| ()).unwrap_err().code(), "needs_yes", "another shop");
        t.authorize(&philtre(2500), Some(1_000_000)).unwrap().finish(bought(995_000)).unwrap();
        drop(t);

        approve_all(&b, Feature::Restock, &[philtre(2600)]);
        let mut other = philtre(2600);
        other.item_id = 502;
        approve_all(&b, Feature::Restock, &[other.clone()]);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        t.authorize(&other, Some(1_000_000)).unwrap().finish(bought(994_800)).unwrap();
    }

    #[test]
    fn daily_cap_blocks() {
        let dir = scratch("cap");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 0);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let mut a = philtre(2500);
        a.item_id = 601;
        let mut c = philtre(2500);
        c.item_id = 602;
        approve_all(&b, Feature::Restock, &[a.clone(), c.clone()]);

        // The cap starts at 0: nothing is bought until the owner sets one.
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        let err = t.authorize(&philtre(2500), Some(1_000_000)).map(|_| ()).unwrap_err();
        assert_eq!(err.code(), "cap");
        assert!(err.message().contains("no daily cap"), "{err}");
        drop(t);

        b.owner_set_limits(&key(HERO), AccountLimits { daily_cap: 10_000, gold_floor: 0 }).unwrap();
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        t.authorize(&philtre(2500), Some(100_000)).unwrap().finish(bought(95_000)).unwrap();
        t.authorize(&a, Some(95_000)).unwrap().finish(bought(90_000)).unwrap();
        assert_eq!(b.spent_today(&key(HERO)).unwrap(), 10_000);
        let err = t.authorize(&c, Some(90_000)).map(|_| ()).unwrap_err();
        assert_eq!(err, Refusal::Cap { cap: 10_000, spent: 10_000, asked: 5000 });
        drop(t);

        // Another account has its own cap (0 here).
        let other = TripRequest { account: key("SomeoneElse"), ..req(2, Feature::Restock, Origin::Restock) };
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(other).unwrap();
        assert_eq!(t.authorize(&c, Some(90_000)).map(|_| ()).unwrap_err().code(), "cap");
        drop(t);

        // A new local day starts from 0.
        clock.advance_secs(14 * 3600);
        assert_eq!(b.spent_today(&key(HERO)).unwrap(), 0);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        t.authorize(&c, Some(90_000)).unwrap().finish(bought(85_000)).unwrap();
    }

    #[test]
    fn ledger_append_survives_crash() {
        let dir = scratch("crash");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 100_000);
        let mut items = Vec::new();
        for id in 701..705 {
            let mut p = philtre(2500);
            p.item_id = id;
            items.push(p);
        }
        approve_all(&b, Feature::Restock, &items);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        t.authorize(&items[0], Some(100_000)).unwrap().finish(bought(95_000)).unwrap();
        t.authorize(&items[1], Some(95_000)).unwrap().finish(bought(90_000)).unwrap();
        let before = ledger_text(&dir, &clock);
        assert_eq!(before.lines().count(), 2);

        // Killed after the temporary file is written, before the rename: no permit, so nothing
        // is sent, and the earlier lines are exactly as they were.
        b.inner.crash_before_rename.store(true, Ordering::SeqCst);
        let err = t.authorize(&items[2], Some(90_000)).map(|_| ()).unwrap_err();
        assert_eq!(err.code(), "ledger", "{err}");
        assert_eq!(ledger_text(&dir, &clock), before);
        let month = ledger_file(&dir, clock.now().date_naive());
        let tmp = month.with_file_name(format!(".{}.tmp", month.file_name().unwrap().to_string_lossy()));
        assert!(tmp.exists(), "the half-done write is only the temporary file");
        drop(t);

        // After a restart the book reads the same day.
        b.inner.crash_before_rename.store(false, Ordering::SeqCst);
        let b = book(&dir, &clock);
        assert_eq!(b.spent_today(&key(HERO)).unwrap(), 10_000);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();

        // Killed between the pending line and its finish: the purchase still counts in full.
        let permit = t.authorize(&items[2], Some(90_000)).unwrap();
        b.inner.crash_before_rename.store(true, Ordering::SeqCst);
        assert!(permit.finish(bought(85_000)).is_err());
        b.inner.crash_before_rename.store(false, Ordering::SeqCst);
        let permit = {
            clock.advance_secs(TRIP_SPACING_SECS);
            drop(t);
            let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
            let p = t.authorize(&items[3], Some(85_000)).unwrap();
            std::mem::forget(t);
            p
        };
        std::mem::forget(permit); // the app is killed with this purchase in flight
        let after = ledger_text(&dir, &clock);
        assert!(after.starts_with(&before), "earlier lines are kept byte for byte");
        let lines: Vec<LedgerLine> = after.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[2].state, LineState::Pending);
        assert_eq!(lines[3].state, LineState::Pending);
        let b = book(&dir, &clock);
        assert_eq!(b.spent_today(&key(HERO)).unwrap(), 20_000, "pending purchases count in full");
    }

    #[test]
    fn ledger_and_sends_agree() {
        let dir = scratch("agree");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let pieces = [enh(11, 900, 40_000, "Lich"), enh(12, 901, 30_000, "Lich"), enh(13, 902, 20_000, "Lich")];
        approve_all(&b, Feature::Enhance, &pieces);
        let mut sent = Vec::new();

        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        sent.push(t.authorize(&philtre(2500), Some(500_000)).unwrap().finish(bought(495_000)).unwrap());
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).unwrap();
        sent.push(t.authorize(&pieces[0], Some(495_000)).unwrap().finish(bought(455_000)).unwrap());
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Script)).unwrap();
        let fail = Outcome::Failed { gold_after: Some(425_000), reason: "the item did not change".into() };
        sent.push(t.authorize(&pieces[1], Some(455_000)).unwrap().finish(fail).unwrap());
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::AutoEnhance)).unwrap();
        let not_sent = Outcome::NotSent { reason: "the shop did not open".into() };
        sent.push(t.authorize(&pieces[2], Some(425_000)).unwrap().finish(not_sent).unwrap());
        drop(t);

        let lines = b.today_lines(&key(HERO)).unwrap();
        assert_eq!(lines, sent, "one finished line per purchase, in order");
        let origins: Vec<Origin> = lines.iter().map(|l| l.origin).collect();
        assert_eq!(origins, [Origin::Restock, Origin::Owner, Origin::Script, Origin::AutoEnhance]);
        assert_eq!(
            lines.iter().map(|l| (l.gold_before, l.gold_after)).collect::<Vec<_>>(),
            [(500_000, Some(495_000)), (495_000, Some(455_000)), (455_000, Some(425_000)), (425_000, None)]
        );
        assert_eq!(lines.iter().map(|l| l.state).collect::<Vec<_>>(), [LineState::Done, LineState::Done, LineState::Failed, LineState::Failed]);
        assert_eq!(lines[2].sent, Some(true));
        assert_eq!(lines[3].sent, Some(false));
        assert_eq!(b.spent_today(&key(HERO)).unwrap(), 5000 + 40_000 + 30_000, "only the message that never left is free");

        // A permit dropped without an answer counts in full, its fate unknown.
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut other = philtre(2500);
        other.item_id = 503;
        approve_all(&b, Feature::Restock, &[other.clone()]);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        drop(t.authorize(&other, Some(425_000)).unwrap());
        let last = b.today_lines(&key(HERO)).unwrap().pop().unwrap();
        assert_eq!((last.state, last.sent), (LineState::Failed, None));
        assert_eq!(b.spent_today(&key(HERO)).unwrap(), 80_000);
    }

    #[test]
    fn no_file_holds_the_login_name() {
        let dir = scratch("names");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Enhance, &[enh(11, 900, 40_000, "Lich")]);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::AutoEnhance)).unwrap();
        t.authorize(&enh(11, 900, 40_000, "Lich"), Some(500_000)).unwrap().finish(bought(460_000)).unwrap();
        assert!(dir.join(LEDGER_DIR).join(ENHANCED_FILE).exists());
        let text = all_text(&dir);
        assert!(text.contains(key(HERO).as_str()));
        assert!(!text.to_lowercase().contains(&HERO.to_lowercase()), "the login name is never written");
    }

    #[test]
    fn one_trip_at_a_time_across_tabs() {
        let dir = scratch("trip");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        let t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        assert_eq!(b.trip_tab(), Some(1));
        let other = TripRequest { account: key("Second"), ..req(2, Feature::Enhance, Origin::AutoEnhance) };
        assert_eq!(b.begin_trip(other.clone()).map(|_| ()).unwrap_err(), Refusal::Busy { tab: 1 });
        assert_eq!(b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).map(|_| ()).unwrap_err(), Refusal::Busy { tab: 1 });
        drop(t);
        assert_eq!(b.trip_tab(), None);
        clock.advance_secs(10);
        assert_eq!(b.begin_trip(other.clone()).map(|_| ()).unwrap_err(), Refusal::TooSoon { wait_secs: 20 });
        clock.advance_secs(20);
        let t2 = b.begin_trip(other).unwrap();
        assert_eq!(b.trip_tab(), Some(2));
        drop(t2);

        // No trip while a run or a queue is going, and never for an origin that does not spend
        // on that feature.
        clock.advance_secs(TRIP_SPACING_SECS);
        let busy = TripRequest { run_active: true, ..req(1, Feature::Restock, Origin::Restock) };
        assert_eq!(b.begin_trip(busy).map(|_| ()).unwrap_err().code(), "in_run");
        let queue = TripRequest { queue_active: true, ..req(1, Feature::Enhance, Origin::Owner) };
        assert_eq!(b.begin_trip(queue).map(|_| ()).unwrap_err().code(), "in_queue");
        assert_eq!(b.begin_trip(req(1, Feature::Restock, Origin::Script)).map(|_| ()).unwrap_err().code(), "wrong_origin");
        assert_eq!(b.begin_trip(req(1, Feature::Enhance, Origin::Restock)).map(|_| ()).unwrap_err().code(), "wrong_origin");
        assert_eq!(b.trip_tab(), None, "refused trips hold nothing");
    }

    #[test]
    fn a_purchase_in_flight_blocks_every_new_trip() {
        let dir = scratch("flight");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        let permit = t.authorize(&philtre(2500), Some(100_000)).unwrap();
        drop(t); // the caller let go of its trip with the purchase still out
        clock.advance_secs(TRIP_SPACING_SECS);
        let other = TripRequest { account: key("Second"), ..req(2, Feature::Enhance, Origin::Owner) };
        assert_eq!(b.begin_trip(other.clone()).map(|_| ()).unwrap_err(), Refusal::Busy { tab: 1 });
        permit.finish(bought(95_000)).unwrap();
        assert!(b.begin_trip(other).is_ok());
    }

    #[test]
    fn run_start_refused_during_trip() {
        // Section 3, RUN-START: a tab whose spending trip runs is busy, and a run start there
        // sets a lock that stops a trip from starting on it.
        let dir = scratch("runstart");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        let err = b.begin_run(1).map(|_| ()).unwrap_err();
        assert_eq!((err.code(), err.message().as_str()), ("busy", "busy: spending trip"));
        drop(b.begin_run(2).expect("another tab may start a run"));

        // The caller lets go of its trip with a purchase still out: the tab stays busy.
        let permit = t.authorize(&philtre(2500), Some(100_000)).unwrap();
        drop(t);
        assert_eq!(b.trip_tab(), Some(1), "a purchase in flight keeps its tab busy");
        assert_eq!(b.status(None).trip_tab, Some(1));
        assert_eq!(b.begin_run(1).map(|_| ()).unwrap_err().code(), "busy");
        permit.finish(bought(95_000)).unwrap();
        assert_eq!(b.trip_tab(), None);

        // A run holds its tab: no trip starts there until the run ends, other tabs are free.
        let run = b.begin_run(1).unwrap();
        let also = b.begin_run(1).unwrap();
        clock.advance_secs(TRIP_SPACING_SECS);
        assert_eq!(b.begin_trip(req(1, Feature::Restock, Origin::Owner)).map(|_| ()).unwrap_err(), Refusal::InRun);
        drop(b.begin_trip(req(2, Feature::Restock, Origin::Owner)).unwrap());
        clock.advance_secs(TRIP_SPACING_SECS);
        drop(run);
        assert_eq!(b.begin_trip(req(1, Feature::Restock, Origin::Owner)).map(|_| ()).unwrap_err(), Refusal::InRun, "two runs, one ended");
        drop(also);
        let t = b.begin_trip(req(1, Feature::Restock, Origin::Owner)).unwrap();
        assert_eq!(b.begin_run(1).map(|_| ()).unwrap_err().code(), "busy");
        drop(t);
        drop(b.begin_run(1).unwrap());
    }

    #[test]
    fn trips_30s_apart() {
        let dir = scratch("spacing");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        drop(b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap());
        // Any tab, any account, any feature: the next trip starts 30 s after the last one did.
        let other = TripRequest { account: key("Second"), ..req(2, Feature::Enhance, Origin::AutoEnhance) };
        clock.advance_secs(TRIP_SPACING_SECS - 1);
        assert_eq!(b.begin_trip(other.clone()).map(|_| ()).unwrap_err(), Refusal::TooSoon { wait_secs: 1 });
        assert_eq!(b.begin_trip(req(1, Feature::Restock, Origin::Owner)).map(|_| ()).unwrap_err().code(), "too_soon");
        clock.advance_secs(1);
        drop(b.begin_trip(other.clone()).unwrap());
        // A refused start does not move the clock on; a clock that went back waits a full spacing.
        clock.advance_secs(TRIP_SPACING_SECS);
        assert_eq!(b.begin_trip(TripRequest { run_active: true, ..other.clone() }).map(|_| ()).unwrap_err().code(), "in_run");
        drop(b.begin_trip(other.clone()).unwrap());
        clock.advance_secs(-3600);
        assert_eq!(b.begin_trip(other.clone()).map(|_| ()).unwrap_err(), Refusal::TooSoon { wait_secs: TRIP_SPACING_SECS });
        clock.advance_secs(TRIP_SPACING_SECS);
        assert!(b.begin_trip(other).is_ok());
    }

    #[test]
    fn no_trip_during_queue() {
        // Section 3, QUEUE: no spending trip runs during a queue, on any member.
        let dir = scratch("queue");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let queue = b.begin_queue().unwrap();
        for tab in [1, 2, 3] {
            let r = TripRequest { account: key(&format!("Member{tab}")), ..req(tab, Feature::Restock, Origin::Restock) };
            assert_eq!(b.begin_trip(r).map(|_| ()).unwrap_err(), Refusal::InQueue);
            assert_eq!(b.begin_trip(req(tab, Feature::Enhance, Origin::Owner)).map(|_| ()).unwrap_err(), Refusal::InQueue);
        }
        drop(queue);
        // A queue does not start over a trip, or over a purchase in flight; it waits for them.
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        assert_eq!(b.begin_queue().map(|_| ()).unwrap_err(), Refusal::Busy { tab: 1 });
        let permit = t.authorize(&philtre(2500), Some(100_000)).unwrap();
        drop(t);
        assert_eq!(b.begin_queue().map(|_| ()).unwrap_err(), Refusal::Busy { tab: 1 });
        permit.finish(bought(95_000)).unwrap();
        let queue = b.begin_queue().unwrap();
        let second = b.begin_queue().unwrap();
        drop(queue);
        clock.advance_secs(TRIP_SPACING_SECS);
        assert_eq!(b.begin_trip(req(1, Feature::Restock, Origin::Owner)).map(|_| ()).unwrap_err(), Refusal::InQueue);
        drop(second);
        // After the queue, trips run again, one at a time; a caller's own flag still counts.
        assert!(b.begin_trip(req(1, Feature::Restock, Origin::Owner)).is_ok());
        clock.advance_secs(TRIP_SPACING_SECS);
        let flagged = TripRequest { queue_active: true, ..req(1, Feature::Restock, Origin::Owner) };
        assert_eq!(b.begin_trip(flagged).map(|_| ()).unwrap_err(), Refusal::InQueue);
    }

    #[test]
    fn no_trip_within_two_minutes_of_a_scheduled_start() {
        // Section 3, SCHEDULER: a trip never starts on a tab within 2 minutes of that tab's next
        // scheduled start.
        let dir = scratch("schedule");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        let start = clock.now() + chrono::Duration::seconds(SCHEDULE_CLEARANCE_SECS - 1);
        b.set_next_scheduled_start(1, Some(start));
        let err = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).map(|_| ()).unwrap_err();
        assert_eq!(err, Refusal::ScheduledSoon { in_secs: SCHEDULE_CLEARANCE_SECS - 1 });
        assert_eq!(err.code(), "scheduled_soon");
        drop(b.begin_trip(req(2, Feature::Restock, Origin::Restock)).expect("another tab's schedule is its own"));

        // Moved later by the scheduler: free until 2 minutes before it.
        clock.advance_secs(TRIP_SPACING_SECS);
        b.set_next_scheduled_start(1, Some(clock.now() + chrono::Duration::seconds(SCHEDULE_CLEARANCE_SECS + 1)));
        drop(b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap());
        clock.advance_secs(TRIP_SPACING_SECS);
        assert_eq!(b.begin_trip(req(1, Feature::Restock, Origin::Restock)).map(|_| ()).unwrap_err().code(), "scheduled_soon");
        // Due and not started yet: still waits. Cleared: free.
        clock.advance_secs(SCHEDULE_CLEARANCE_SECS);
        assert_eq!(
            b.begin_trip(req(1, Feature::Restock, Origin::Restock)).map(|_| ()).unwrap_err(),
            Refusal::ScheduledSoon { in_secs: 0 }
        );
        b.set_next_scheduled_start(1, None);
        assert!(b.begin_trip(req(1, Feature::Restock, Origin::Restock)).is_ok());
    }

    #[test]
    fn the_book_answers_while_a_ledger_write_is_under_way() {
        // Disk work never holds the book's state: other tabs asking whether a trip runs, the
        // status read, a run start and the settings all answer while a purchase's line is being
        // written. (A timeout below only runs out when the book is stuck.)
        use std::sync::mpsc;
        use std::time::Duration;
        let dir = scratch("nolock");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        let (reached_tx, reached) = mpsc::sync_channel(1);
        let (go, go_rx) = mpsc::sync_channel(1);
        *b.inner.pause_before_rename.lock() = Some((reached_tx, go_rx));
        let buyer = std::thread::spawn(move || {
            let permit = t.authorize(&philtre(2500), Some(100_000)).unwrap();
            permit.finish(bought(95_000)).unwrap().state
        });
        reached.recv_timeout(Duration::from_secs(10)).expect("the purchase reached its ledger write");

        let (tx, rx) = mpsc::channel();
        let asker = b.clone();
        let hero = key(HERO);
        std::thread::spawn(move || {
            let other = TripRequest { account: key("Second"), ..req(2, Feature::Enhance, Origin::Owner) };
            let _ = tx.send((
                asker.trip_tab(),
                asker.status(Some(&hero)).trip_tab,
                asker.begin_run(1).map(|_| ()).map_err(|e| e.code()),
                asker.begin_trip(other).map(|_| ()).map_err(|e| e.code()),
                asker.settings().restock,
            ));
        });
        let answers = rx.recv_timeout(Duration::from_secs(10));
        go.send(()).unwrap();
        assert_eq!(buyer.join().unwrap(), LineState::Done);
        let answers = answers.expect("the book answered while the ledger was being written");
        assert_eq!(answers, (Some(1), Some(1), Err("busy"), Err("busy"), true));
        assert_eq!(b.spent_today(&key(HERO)).unwrap(), 5000);

        // The same while the owner's window saves spend.json: the old settings answer until
        // the new file is in place.
        let (reached_tx, reached) = mpsc::sync_channel(1);
        let (go, go_rx) = mpsc::sync_channel(1);
        *b.inner.pause_before_rename.lock() = Some((reached_tx, go_rx));
        let owner = b.clone();
        let saver = std::thread::spawn(move || owner.owner_set_switch(Feature::Restock, false));
        reached.recv_timeout(Duration::from_secs(10)).expect("the save reached its write");
        let (tx, rx) = mpsc::channel();
        let asker = b.clone();
        std::thread::spawn(move || {
            let _ = tx.send((asker.status(None).restock, asker.trip_tab(), asker.begin_run(3).is_ok()));
        });
        let answers = rx.recv_timeout(Duration::from_secs(10));
        go.send(()).unwrap();
        saver.join().unwrap().unwrap();
        assert_eq!(answers.expect("the book answered while the settings were being saved"), (true, None, true));
        assert!(!b.settings().restock);
    }

    #[test]
    fn settings_saves_never_lose_one_another() {
        let dir = scratch("saves");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = book(&dir, &clock);
        let accounts: Vec<AccountKey> = (0..8).map(|n| key(&format!("Account{n}"))).collect();
        let savers: Vec<_> = accounts
            .iter()
            .cloned()
            .enumerate()
            .map(|(n, k)| {
                let b = b.clone();
                std::thread::spawn(move || {
                    let cap = Gold::try_from(n).unwrap() * 1000 + 1000;
                    b.owner_set_limits(&k, AccountLimits { daily_cap: cap, gold_floor: 0 })
                })
            })
            .collect();
        for s in savers {
            s.join().unwrap().unwrap();
        }
        let again = book(&dir, &clock);
        for (n, k) in accounts.iter().enumerate() {
            let cap = Gold::try_from(n).unwrap() * 1000 + 1000;
            assert_eq!(b.settings().limits(k).daily_cap, cap, "in memory, account {n}");
            assert_eq!(again.settings().limits(k).daily_cap, cap, "on disk, account {n}");
        }
    }

    #[test]
    fn a_purchase_reads_its_month_once() {
        // The cap, the 24-hour rule and the new line all come from one read of the month file;
        // finishing reads it once more. Only on a month's first day does the 24-hour rule also
        // read the month before.
        use std::sync::atomic::Ordering::SeqCst;
        let reads = |b: &SpendBook| b.inner.month_reads.load(SeqCst);
        for (day, auto_reads) in [((2026, 12, 21), 1), ((2027, 1, 1), 2)] {
            let dir = scratch("reads");
            let clock = FakeClock::at(day.0, day.1, day.2, 10, 0);
            let b = switched_on(&dir, &clock, 1_000_000);
            approve_all(&b, Feature::Restock, &[philtre(2500)]);
            approve_all(&b, Feature::Enhance, &[enh(91, 900, 1000, "Lich")]);
            for n in 0..3 {
                // A few lines already there change nothing.
                let mut p = philtre(2500);
                p.item_id = 600 + n;
                approve_all(&b, Feature::Restock, std::slice::from_ref(&p));
                clock.advance_secs(TRIP_SPACING_SECS);
                let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Owner)).unwrap();
                t.authorize(&p, Some(1_000_000)).unwrap().finish(bought(995_000)).unwrap();
            }
            let b = book(&dir, &clock);
            clock.advance_secs(TRIP_SPACING_SECS);
            let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
            let mut other = philtre(2500);
            other.item_id = 502;
            approve_all(&b, Feature::Restock, std::slice::from_ref(&other));
            let before = reads(&b);
            let permit = t.authorize(&other, Some(1_000_000)).unwrap();
            assert_eq!(reads(&b) - before, 1, "restock authorize on {day:?}");
            let before = reads(&b);
            permit.finish(bought(995_000)).unwrap();
            assert_eq!(reads(&b) - before, 1, "finish on {day:?}");
            drop(t);
            clock.advance_secs(TRIP_SPACING_SECS);
            let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::AutoEnhance)).unwrap();
            let before = reads(&b);
            let permit = t.authorize(&enh(91, 900, 1000, "Lich"), Some(1_000_000)).unwrap();
            assert_eq!(reads(&b) - before, auto_reads, "automatic enhancement on {day:?}");
            permit.finish(bought(999_000)).unwrap();
        }
    }

    #[test]
    fn every_write_flushes_its_folder_after_the_rename() {
        // The pending line is on disk before the permit is handed out: the file is flushed, put
        // in place, and then its folder is flushed so the rename itself survives a power cut.
        let dir = scratch("flush");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Enhance, &[enh(81, 900, 1000, "Lich")]);
        b.inner.trace.lock().clear();
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::AutoEnhance)).unwrap();
        let permit = t.authorize(&enh(81, 900, 1000, "Lich"), Some(10_000)).unwrap();
        assert_eq!(*b.inner.trace.lock(), ["flush settings", "rename spend-202612.jsonl", "flush ledger"], "the first write makes the folder");
        b.inner.trace.lock().clear();
        permit.finish(bought(9000)).unwrap();
        assert_eq!(
            *b.inner.trace.lock(),
            ["rename spend-202612.jsonl", "flush ledger", "rename enhanced-items.json", "flush ledger"]
        );
        b.inner.trace.lock().clear();
        b.owner_set_switch(Feature::Restock, false).unwrap();
        assert_eq!(*b.inner.trace.lock(), ["rename spend.json", "flush settings"]);
    }

    #[test]
    fn book_trip_and_permit_cross_threads() {
        fn send_sync<T: Send + Sync>() {}
        fn send<T: Send>() {}
        send_sync::<SpendBook>();
        send::<Trip>();
        send::<Permit>();
        send::<RunLock>();
        send::<QueueLock>();
    }

    #[test]
    fn trip_buys_each_piece_once_and_four_at_most() {
        let dir = scratch("limits");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        let pieces: Vec<Purchase> = (21..26).map(|c| enh(c, 900, 1000, "Lich")).collect();
        approve_all(&b, Feature::Enhance, &pieces);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).unwrap();
        let mut gold = 100_000;
        let first = t.authorize(&pieces[0], Some(gold)).unwrap();
        assert_eq!(t.authorize(&pieces[1], Some(gold)).map(|_| ()).unwrap_err(), Refusal::PurchaseOpen);
        first.finish(bought(gold - 1000)).unwrap();
        gold -= 1000;
        assert_eq!(t.authorize(&pieces[0], Some(gold)).map(|_| ()).unwrap_err(), Refusal::OncePerTrip);
        for p in &pieces[1..4] {
            t.authorize(p, Some(gold)).unwrap().finish(bought(gold - 1000)).unwrap();
            gold -= 1000;
        }
        assert_eq!(t.authorize(&pieces[4], Some(gold)).map(|_| ()).unwrap_err(), Refusal::TripLimit);
        assert_eq!(b.today_lines(&key(HERO)).unwrap().len(), 4);
    }

    #[test]
    fn failed_purchase_is_not_tried_again_this_session() {
        let dir = scratch("fail");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        let pieces = [enh(31, 900, 1000, "Lich"), enh(32, 900, 1000, "Lich")];
        approve_all(&b, Feature::Enhance, &pieces);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);

        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).unwrap();
        let fail = Outcome::Failed { gold_after: None, reason: "no answer".into() };
        t.authorize(&pieces[0], Some(100_000)).unwrap().finish(fail).unwrap();
        let err = t.authorize(&pieces[1], Some(100_000)).map(|_| ()).unwrap_err();
        assert_eq!(err.code(), "trip_stopped", "a failure stops every piece of the trip");
        drop(t);

        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).unwrap();
        assert_eq!(t.authorize(&pieces[0], Some(100_000)).map(|_| ()).unwrap_err(), Refusal::FailedBefore);
        t.authorize(&pieces[1], Some(100_000)).unwrap().finish(bought(99_000)).unwrap();
        drop(t);

        // Restock: one failed attempt per item, even when nothing was sent.
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        let not_sent = Outcome::NotSent { reason: "the listing was gone".into() };
        t.authorize(&philtre(2500), Some(100_000)).unwrap().finish(not_sent).unwrap();
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        assert_eq!(t.authorize(&philtre(2500), Some(100_000)).map(|_| ()).unwrap_err(), Refusal::FailedBefore);
        drop(t);

        // A new session may try again.
        let b = book(&dir, &clock);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        assert!(t.authorize(&philtre(2500), Some(100_000)).is_ok());
    }

    #[test]
    fn automatic_enhancement_changes_an_item_once_a_day() {
        let dir = scratch("daily");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 10_000_000);
        // Two classes whose lists want different enhancements for the same weapon.
        let lich = enh(41, 900, 1000, "Lich");
        let mage = enh(41, 901, 1000, "ArchMage");
        approve_all(&b, Feature::Enhance, &[lich.clone(), mage.clone()]);
        let mut sends = 0;
        for n in 0..10 {
            clock.advance_secs(TRIP_SPACING_SECS);
            let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::AutoEnhance)).unwrap();
            let p = if n % 2 == 0 { &lich } else { &mage };
            match t.authorize(p, Some(1_000_000)) {
                Ok(permit) => {
                    permit.finish(bought(999_000)).unwrap();
                    sends += 1;
                }
                Err(e) => assert_eq!(e.code(), "recently_enhanced", "{e}"),
            }
        }
        assert_eq!(sends, 1, "one automatic enhancement for that weapon in a day");
        let record = b.last_enhancement(&key(HERO), 41).unwrap();
        assert_eq!((record.enh_id, record.class.as_str(), record.origin), (900, "Lich", Origin::AutoEnhance));

        // A script counts as automatic; the owner's own button does not.
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Script)).unwrap();
        assert_eq!(t.authorize(&mage, Some(1_000_000)).map(|_| ()).unwrap_err().code(), "recently_enhanced");
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).unwrap();
        t.authorize(&mage, Some(1_000_000)).unwrap().finish(bought(999_000)).unwrap();
        drop(t);
        assert_eq!(b.last_enhancement(&key(HERO), 41).unwrap().enh_id, 901);

        // The rule also holds after a restart, and lifts after 24 hours.
        let b = book(&dir, &clock);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::AutoEnhance)).unwrap();
        assert_eq!(t.authorize(&lich, Some(1_000_000)).map(|_| ()).unwrap_err().code(), "recently_enhanced");
        drop(t);
        clock.advance_secs(24 * 3600);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::AutoEnhance)).unwrap();
        assert!(t.authorize(&lich, Some(1_000_000)).is_ok());
    }

    #[test]
    fn gold_and_floor_are_checked() {
        let dir = scratch("gold");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        b.owner_set_limits(&key(HERO), AccountLimits { daily_cap: 1_000_000, gold_floor: 10_000 }).unwrap();
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        assert_eq!(t.authorize(&philtre(2500), None).map(|_| ()).unwrap_err(), Refusal::GoldUnknown);
        assert_eq!(t.authorize(&philtre(2500), Some(14_999)).map(|_| ()).unwrap_err(), Refusal::Gold { have: 14_999, need: 15_000 });
        assert_eq!(ledger_text(&dir, &clock), "");
        t.authorize(&philtre(2500), Some(15_000)).unwrap().finish(bought(10_000)).unwrap();
    }

    #[test]
    fn shop_399_and_malformed_purchases_are_refused() {
        let dir = scratch("399");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        let mut blocked = philtre(2500);
        blocked.shop_id = BLOCKED_SHOP;
        approve_all(&b, Feature::Restock, &[blocked.clone()]);
        assert!(b.settings().approvals.is_empty(), "a preview never approves shop 399");
        // Even an approval written into the file by hand does not open it.
        b.save_settings(|s| {
            s.approvals.push(Approval {
                feature: Feature::Restock,
                item_id: 501,
                shop_id: BLOCKED_SHOP,
                unit_price: 2500,
                item: String::new(),
                approved_at: String::new(),
            });
        })
        .unwrap();
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        assert_eq!(t.authorize(&blocked, Some(1_000_000)).map(|_| ()).unwrap_err(), Refusal::BlockedShop);
        let mut zero = philtre(2500);
        zero.quantity = 0;
        assert_eq!(t.authorize(&zero, Some(1_000_000)).map(|_| ()).unwrap_err().code(), "bad_purchase");
        assert_eq!(t.authorize(&philtre(0), Some(1_000_000)).map(|_| ()).unwrap_err().code(), "bad_purchase");
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).unwrap();
        let mut nameless = enh(0, 900, 1000, "Lich");
        assert_eq!(t.authorize(&nameless, Some(1_000_000)).map(|_| ()).unwrap_err().code(), "bad_purchase");
        nameless.piece = None;
        assert_eq!(t.authorize(&nameless, Some(1_000_000)).map(|_| ()).unwrap_err().code(), "bad_purchase");
        assert_eq!(ledger_text(&dir, &clock), "");
    }

    #[test]
    fn unreadable_ledger_line_stops_spending() {
        let dir = scratch("torn");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let month = ledger_file(&dir, clock.now().date_naive());
        std::fs::create_dir_all(month.parent().unwrap()).unwrap();
        std::fs::write(&month, "{\"v\":1,\"id\":\"x\",\"total\":99\n").unwrap();
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        let err = t.authorize(&philtre(2500), Some(1_000_000)).map(|_| ()).unwrap_err();
        assert_eq!(err.code(), "ledger", "{err}");
        assert!(b.spent_today(&key(HERO)).is_err());
        assert_eq!(b.status(Some(&key(HERO))).spent_today, None);
        assert_eq!(std::fs::read_to_string(&month).unwrap(), "{\"v\":1,\"id\":\"x\",\"total\":99\n", "left as it was");
    }

    #[test]
    fn unchecked_purchase_ends_the_trip_and_records_nothing() {
        let dir = scratch("unchecked");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        let pieces = [enh(51, 900, 1000, "Lich"), enh(52, 900, 1000, "Lich")];
        approve_all(&b, Feature::Enhance, &pieces);
        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).unwrap();
        let line = t
            .authorize(&pieces[0], Some(100_000))
            .unwrap()
            .finish(Outcome::Bought { gold_after: Some(99_000), verified: false })
            .unwrap();
        assert_eq!((line.state, line.verified), (LineState::Done, false));
        assert!(b.last_enhancement(&key(HERO), 51).is_none(), "only a checked result goes into the item record");
        assert_eq!(t.authorize(&pieces[1], Some(99_000)).map(|_| ()).unwrap_err().code(), "trip_stopped");
    }

    #[test]
    fn unchecked_purchase_is_not_bought_again_this_session() {
        // EN8 and PO13: a purchase whose result could not be checked may have gone through, so
        // it is never sent again this session, from any origin (the owner's button has no
        // 24-hour rule to stop it).
        let dir = scratch("unchecked-again");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 1_000_000);
        let piece = enh(51, 900, 1000, "Lich");
        approve_all(&b, Feature::Enhance, std::slice::from_ref(&piece));
        approve_all(&b, Feature::Restock, &[philtre(2500)]);
        let unchecked = Outcome::Bought { gold_after: Some(99_000), verified: false };

        let mut t = b.begin_trip(req(1, Feature::Enhance, Origin::Owner)).unwrap();
        t.authorize(&piece, Some(100_000)).unwrap().finish(unchecked.clone()).unwrap();
        drop(t);
        for origin in [Origin::Owner, Origin::AutoEnhance, Origin::Script] {
            clock.advance_secs(TRIP_SPACING_SECS);
            let mut t = b.begin_trip(req(1, Feature::Enhance, origin)).unwrap();
            assert_eq!(t.authorize(&piece, Some(99_000)).map(|_| ()).unwrap_err(), Refusal::FailedBefore, "{origin:?}");
        }

        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        t.authorize(&philtre(2500), Some(99_000)).unwrap().finish(unchecked).unwrap();
        drop(t);
        clock.advance_secs(TRIP_SPACING_SECS);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Owner)).unwrap();
        assert_eq!(t.authorize(&philtre(2500), Some(94_000)).map(|_| ()).unwrap_err(), Refusal::FailedBefore);
        drop(t);
        assert_eq!(b.today_lines(&key(HERO)).unwrap().len(), 2, "one send each, never a second");
    }

    #[test]
    fn preview_shows_item_shop_quantity_price_and_total() {
        let dir = scratch("preview");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 0);
        let mut odd = philtre(1200);
        odd.item = "Endurance\nDraught".into();
        odd.item_id = 502;
        odd.quantity = 3;
        let p = b.preview(Feature::Restock, &key(HERO), &[philtre(2500), odd], Some(50_000));
        assert_eq!(p.lines.len(), 2);
        let l = &p.lines[1];
        assert_eq!(
            (l.item.as_str(), l.shop_id, l.map.as_deref(), l.quantity, l.unit_price, l.total),
            ("Endurance Draught", 2036, Some("alchemyacademy"), 3, 1200, 3600)
        );
        assert_eq!(p.total, 5000 + 3600);
        assert_eq!((p.daily_cap, p.spent_today, p.cap_left), (0, Some(0), 0));
        assert_eq!(p.proposed_cap, 8600, "with no cap yet, the preview proposes the plan's total");
        assert!(p.switch_on && p.lines.iter().all(|l| !l.approved));

        let e = b.preview(Feature::Enhance, &key(HERO), &[enh(61, 900, 40_000, "Lich")], Some(50_000));
        let piece = e.lines[0].piece.as_ref().unwrap();
        assert_eq!((piece.slot.as_str(), piece.current.as_str(), piece.target.as_str()), ("weapon", "Lucky", "Forge"));

        // Yes, with the proposed cap: both lines approved and the cap set.
        b.owner_approve(&p, Some(p.proposed_cap)).unwrap();
        let again = b.preview(Feature::Restock, &key(HERO), &[philtre(2500)], Some(50_000));
        assert!(again.lines[0].approved);
        assert_eq!(again.daily_cap, 8600);
        let mut t = b.begin_trip(req(1, Feature::Restock, Origin::Restock)).unwrap();
        t.authorize(&philtre(2500), Some(50_000)).unwrap().finish(bought(45_000)).unwrap();
        assert_eq!(b.preview(Feature::Restock, &key(HERO), &[], None).cap_left, 3600);
    }

    #[test]
    fn restock_counts_the_bank_cap_gold_and_room() {
        let dir = scratch("restock");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 10_000);
        let k = key(HERO);
        let count = RestockCount { to: 10, in_bag: Some(1), in_bank: Some(0), room: 100, per_purchase: 1 };
        assert_eq!(b.restock_quantity(&k, count, 1000, Some(1_000_000)), Ok(9));
        assert_eq!(b.restock_quantity(&k, RestockCount { in_bank: Some(9), ..count }, 1000, Some(1_000_000)), Err(Refusal::BankHoldsEnough { in_bank: 9 }));
        assert_eq!(b.restock_quantity(&k, RestockCount { in_bank: Some(5), ..count }, 1000, Some(1_000_000)), Ok(4), "bank copies count");
        assert_eq!(b.restock_quantity(&k, RestockCount { in_bank: None, ..count }, 1000, Some(1_000_000)), Err(Refusal::BankUnknown));
        assert_eq!(b.restock_quantity(&k, RestockCount { in_bag: None, ..count }, 1000, Some(1_000_000)), Err(Refusal::CountUnknown));
        assert_eq!(b.restock_quantity(&k, RestockCount { in_bag: Some(10), ..count }, 1000, Some(1_000_000)), Err(Refusal::NothingNeeded));
        assert_eq!(b.restock_quantity(&k, RestockCount { room: 3, ..count }, 1000, Some(1_000_000)), Ok(3));
        assert_eq!(b.restock_quantity(&k, RestockCount { room: 0, ..count }, 1000, Some(1_000_000)), Err(Refusal::NoRoom));
        assert_eq!(b.restock_quantity(&k, RestockCount { per_purchase: 4, ..count }, 1000, Some(1_000_000)), Ok(3));
        assert_eq!(b.restock_quantity(&k, count, 1000, Some(5500)), Ok(5), "what the gold allows");
        assert_eq!(b.restock_quantity(&k, count, 1000, Some(999)), Err(Refusal::Gold { have: 999, need: 1000 }));
        assert_eq!(b.restock_quantity(&k, count, 1000, None), Err(Refusal::GoldUnknown));
        assert_eq!(b.restock_quantity(&k, count, 4000, Some(1_000_000)), Ok(2), "what the cap allows");
        assert_eq!(b.restock_quantity(&k, count, 20_000, Some(1_000_000)).unwrap_err().code(), "cap");
        assert_eq!(b.restock_quantity(&key("SomeoneElse"), count, 1000, Some(1_000_000)).unwrap_err().code(), "cap", "cap 0 buys nothing");
    }

    #[test]
    fn status_reports_switches_caps_and_today() {
        let dir = scratch("status");
        let clock = FakeClock::at(2026, 12, 21, 10, 0);
        let b = switched_on(&dir, &clock, 50_000);
        b.owner_set_switch(Feature::Restock, false).unwrap();
        approve_all(&b, Feature::Enhance, &[enh(71, 900, 1000, "Lich")]);
        let mut t = b.begin_trip(req(3, Feature::Enhance, Origin::Owner)).unwrap();
        t.authorize(&enh(71, 900, 1000, "Lich"), Some(10_000)).unwrap().finish(bought(9000)).unwrap();
        let s = b.status(Some(&key(HERO)));
        assert_eq!(
            s,
            SpendStatus {
                restock: false,
                auto_enhance: true,
                daily_cap: Some(50_000),
                gold_floor: Some(0),
                spent_today: Some(1000),
                trip_tab: Some(3),
                trip_feature: Some(Feature::Enhance),
                approvals: 1,
                note: None,
            }
        );
        let json = serde_json::to_string(&b.status(None)).unwrap();
        assert!(!json.contains(key(HERO).as_str()), "no account named, none shown");
    }

    // ---- only the owner's window writes spend.json ---------------------------------------------

    /// The spend settings writers. Nothing else in the code base writes `spend.json`:
    /// `save_settings` is private and the file name is a private constant.
    const OWNER_WRITERS: [&str; 4] = ["owner_set_switch", "owner_set_limits", "owner_approve", "owner_revoke_approvals"];
    /// Where they may be called: the owner's window (the class setup window and its preview).
    const OWNER_WINDOW: &str = "egui_ui/src/";
    /// Catalogue commands that take a file path, and why each only reads the file.
    const PATH_READERS: &[(&str, &str)] = &[
        ("bot.load", "reads the .gbot or .bqchain file it names"),
        ("plugins.load", "reads the .lua file it names; Lua plugins have no io, os.remove or os.rename"),
    ];

    /// Catalogue rows that could change the owner's spend settings: a `spend.*` command that is
    /// not a plain read, any other command whose id names a spend setting, and any command that
    /// takes a file path and is not a known reader (a generic file writer could reach the file by
    /// path whatever its id).
    fn catalogue_spend_offenders(rows: &[crate::control::catalogue::CommandSpec]) -> Vec<String> {
        let mut out = Vec::new();
        for c in rows {
            let id = c.id.to_ascii_lowercase();
            if id.starts_with("spend.") {
                if c.mutates || c.capability != crate::control::caps::Cap::Read {
                    out.push(format!("{id} is a spend command that is not a plain read"));
                }
            } else if ["spend", "restock", "approv", "auto_enhance", "daily_cap", "gold_floor"].iter().any(|w| id.contains(w)) {
                out.push(format!("{id} names a spend setting"));
            }
            let takes_path = c.params.iter().any(|p| {
                let n = p.name.to_ascii_lowercase();
                n.contains("path") || n.contains("file") || n.contains("dir")
            });
            if takes_path && !PATH_READERS.iter().any(|(reader, _)| *reader == c.id) {
                out.push(format!("{id} takes a file path; check it cannot write the spend settings, then list it in PATH_READERS"));
            }
        }
        out
    }

    /// Code outside the owner's window that calls a spend settings writer or names the settings
    /// file (comments aside). `files` holds `(path from the workspace root, text)`.
    fn spend_writer_offenders(files: &[(String, String)]) -> Vec<String> {
        let mut out = Vec::new();
        for (rel, text) in files {
            if rel == "bot/src/engine/spend.rs" || rel.starts_with(OWNER_WINDOW) {
                continue;
            }
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                for name in OWNER_WRITERS.iter().copied().chain([concat!("spend", ".json")]) {
                    if code.contains(name) {
                        out.push(format!("{rel}:{}: {name}", n + 1));
                    }
                }
            }
        }
        out
    }

    /// `(path from the workspace root, text)` of every `.rs` file of BeastQuest's own crates.
    fn workspace_sources() -> Vec<(String, String)> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut out = Vec::new();
        for dir in ["bot/src", "app/src", "egui_ui/src", "frontend/src", "headless/src", "cli/src", "host/src"] {
            let mut stack = vec![root.join(dir)];
            while let Some(path) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&path) else { continue };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                        let rel = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                        out.push((rel, std::fs::read_to_string(&path).unwrap()));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn no_control_command_changes_spending() {
        // spend.json is the owner's window's alone: the control catalogue may only read it, and
        // no code outside that window, the control server's included, calls a writer.
        let rows = catalogue_spend_offenders(crate::control::catalogue::CATALOGUE);
        assert!(rows.is_empty(), "{rows:#?}");
        let files = workspace_sources();
        assert!(files.iter().any(|(rel, _)| rel == "bot/src/control/exec.rs"), "the scan reads the control server");
        assert!(files.len() > 100, "the scan reads the whole code base ({} files)", files.len());
        let code = spend_writer_offenders(&files);
        assert!(code.is_empty(), "only the owner's window writes the spend settings: {code:#?}");
    }

    #[test]
    fn spend_rules_catch_a_writer() {
        // Each rule of the check above, shown biting on a planted offender.
        use crate::control::caps::Cap;
        use crate::control::catalogue::{CommandSpec, ParamSpec, Reach, RunsOn};
        const PATH: &[ParamSpec] = &[ParamSpec { name: "path", ty: "string", required: true, description: "" }];
        const FILE: &[ParamSpec] = &[ParamSpec { name: "target_file", ty: "string", required: true, description: "" }];
        let row = |id: &'static str, mutates: bool, capability: Cap, params: &'static [ParamSpec]| CommandSpec {
            id,
            label: "",
            location: "",
            description: "",
            params,
            mutates,
            capability,
            runs_on: RunsOn::Engine,
            blocking: false,
            default_timeout_ms: 1000,
            reach: Reach::Outside,
        };
        let planted = [
            row("spend.set", true, Cap::Read, &[]),
            row("spend.status", false, Cap::Act, &[]),
            row("options.set_daily_cap", true, Cap::Act, &[]),
            row("files.write", true, Cap::Act, PATH),
            row("settings.save", true, Cap::Act, FILE),
        ];
        assert_eq!(catalogue_spend_offenders(&planted).len(), planted.len(), "{:#?}", catalogue_spend_offenders(&planted));
        let fine = [row("spend.status", false, Cap::Read, &[]), row("bot.load", true, Cap::Act, PATH), row("map.join", true, Cap::Act, &[])];
        assert!(catalogue_spend_offenders(&fine).is_empty());

        let file = |rel: &str, text: &str| (rel.to_string(), text.to_string());
        let caught = spend_writer_offenders(&[
            file("bot/src/control/exec.rs", "        \"options.set\" => book.owner_set_switch(Feature::Restock, true),"),
            file("bot/src/engine/helper.rs", "    let f = SpendBook::owner_approve;"),
            file("app/src/app.rs", "    std::fs::write(dir.join(\"spend.json\"), b\"{}\")?;"),
        ]);
        assert_eq!(caught.len(), 3, "{caught:#?}");
        assert!(caught[0].starts_with("bot/src/control/exec.rs:1"), "{caught:#?}");
        let allowed = spend_writer_offenders(&[
            file("egui_ui/src/tools/spend_preview.rs", "    book.owner_approve(&preview, Some(cap))?;"),
            file("bot/src/control/exec.rs", "    // the owner_set_switch writer is the window's alone"),
            file("bot/src/engine/spend.rs", "    pub fn owner_set_switch(&self) {}"),
        ]);
        assert!(allowed.is_empty(), "{allowed:#?}");
    }

    #[test]
    fn refusal_messages_are_plain() {
        let all = [
            Refusal::SwitchOff(Feature::Enhance),
            Refusal::WrongOrigin { origin: Origin::Script, feature: Feature::Restock },
            Refusal::InRun,
            Refusal::InQueue,
            Refusal::ScheduledSoon { in_secs: 0 },
            Refusal::ScheduledSoon { in_secs: 90 },
            Refusal::Busy { tab: 2 },
            Refusal::TripOnTab { tab: 2 },
            Refusal::TooSoon { wait_secs: 3 },
            Refusal::TripOver,
            Refusal::TripStopped("no answer".into()),
            Refusal::PurchaseOpen,
            Refusal::TripLimit,
            Refusal::OncePerTrip,
            Refusal::BlockedShop,
            Refusal::BadPurchase("a quantity of 0"),
            Refusal::FailedBefore,
            Refusal::NeedsYes(Box::new(preview_line(&SpendSettings::default(), Feature::Restock, &philtre(2500)))),
            Refusal::RecentlyEnhanced { hours_left: 5 },
            Refusal::GoldUnknown,
            Refusal::Gold { have: 1, need: 2 },
            Refusal::Cap { cap: 0, spent: 0, asked: 1 },
            Refusal::Cap { cap: 5, spent: 5, asked: 1 },
            Refusal::CountUnknown,
            Refusal::BankUnknown,
            Refusal::NothingNeeded,
            Refusal::BankHoldsEnough { in_bank: 4 },
            Refusal::NoRoom,
            Refusal::Ledger("could not write".into()),
        ];
        for r in &all {
            let m = r.message();
            assert!(!m.is_empty() && !m.contains('\u{2014}'), "{m}");
            let lower = m.to_lowercase();
            assert!(!lower.contains("grimoire") && !lower.contains("grimlite"), "{m}");
        }
        assert_eq!(Refusal::SwitchOff(Feature::Enhance).message(), "Auto-enhance is off in BeastQuest");
    }
}
