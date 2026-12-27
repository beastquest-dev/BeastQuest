//! Plain-words preview of a `.gbot` script and its risk flags.
//!
//! Flags: raw game messages (packets), shop loads by ID, buying, selling and bank moves (listed
//! one by one as the script's trades), steps the engine cannot run, and steps that start another
//! script file (followed and checked too). Shop IDs in [`BLOCKED_SHOP_IDS`] block the script from
//! running, and so does a chain of scripts nested deeper than BeastQuest checks. Research behind
//! the shop list: `docs/research/20261220_shop-loader-ban-risk.md`.
//!
//! The report's `approval_key` is what the owner approves (and grants trading to): the file's
//! SHA-256 when it starts no other script, otherwise a hash over it and every script it starts, so
//! a change to any of them, or to which one runs where, needs a new approval.

use crate::engine::chain_act::Repeat;
use crate::gbot::{BotCommand, BotConfig, ImportedCommand, IndexOp, StatementKind};
use crate::script_library::dead_ends::{dead_ends, installed_data};
use crate::script_library::sha256_hex;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};

/// How deep `LoadBot` chains are followed. A chain nested deeper is refused, never run unchecked.
pub const MAX_LOAD_DEPTH: usize = 8;

/// The most a script and everything it starts may add up to; past any of these the script is
/// blocked, since the rest was not checked. Steps that start a script, over all files:
const MAX_STARTS: usize = 2_000;
/// Different scripts started.
const MAX_CHILDREN: usize = 256;
/// Bytes read from the scripts started.
const MAX_CHILD_BYTES: usize = 32 * 1024 * 1024;
/// Flags and trade steps found before another script is read.
const MAX_REPORT_ROWS: usize = 20_000;

/// A shop ID BeastQuest refuses to open, with the reason shown to the owner.
#[derive(Clone, Copy, Debug)]
pub struct BlockedShop {
    pub id: i32,
    pub reason: &'static str,
}

/// Shop IDs treated as ban triggers. Seeded from the 20261220 research; add the VoidCaster Tier 2
/// shop once its ID is known.
pub const BLOCKED_SHOP_IDS: &[BlockedShop] = &[BlockedShop {
    id: 399,
    reason: "Shop 399 is listed as a ban trap shop in old community shop lists (2013). It is unconfirmed, but BeastQuest never opens it.",
}];

pub fn blocked_shop(id: i32) -> Option<&'static BlockedShop> {
    BLOCKED_SHOP_IDS.iter().find(|b| b.id == id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Blocked,
}

impl RiskLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Blocked => "Blocked",
        }
    }
}

impl fmt::Display for RiskLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RiskKind {
    RawPacket,
    ShopLoad,
    Buy,
    Sell,
    BlockedShop,
    OtherScript,
    UnknownStep,
    GameTweak,
    /// Moves items between the bank and the inventory.
    Bank,
    /// Reaches outside the game: web requests, other programs, native code (C# scripts).
    OutsideGame,
    /// Reads or writes files (C# scripts; the sandbox limits them to the script's own folders).
    Files,
}

impl RiskKind {
    /// Steps that need the per-script "may trade" grant: shops, buying, selling, the bank.
    pub fn is_trade(self) -> bool {
        matches!(self, Self::ShopLoad | Self::Buy | Self::Sell | Self::Bank)
    }
}

/// How many lines of a C# script's included files reach for each kind of risk, uncapped. A
/// trade grant remembers the counts it was given under ([`RiskCounts::grant_profile`]), to show
/// which of [`RiskCounts::GRANT_KINDS`] a changed helper raised. Any changed byte ends the grant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RiskCounts {
    pub shop: u32,
    pub buy: u32,
    pub sell: u32,
    pub bank: u32,
    pub raw_packet: u32,
    pub outside_game: u32,
    pub files: u32,
}

impl RiskCounts {
    /// The kinds a trade grant is bound to: trading itself and raw game messages.
    pub const GRANT_KINDS: [RiskKind; 5] =
        [RiskKind::ShopLoad, RiskKind::Buy, RiskKind::Sell, RiskKind::Bank, RiskKind::RawPacket];

    /// The name each grant kind has in a stored profile.
    const PROFILE_NAMES: [(&'static str, RiskKind); 5] = [
        ("shop", RiskKind::ShopLoad),
        ("buy", RiskKind::Buy),
        ("sell", RiskKind::Sell),
        ("bank", RiskKind::Bank),
        ("packet", RiskKind::RawPacket),
    ];

    fn slot(&mut self, kind: RiskKind) -> Option<&mut u32> {
        match kind {
            RiskKind::ShopLoad => Some(&mut self.shop),
            RiskKind::Buy => Some(&mut self.buy),
            RiskKind::Sell => Some(&mut self.sell),
            RiskKind::Bank => Some(&mut self.bank),
            RiskKind::RawPacket => Some(&mut self.raw_packet),
            RiskKind::OutsideGame => Some(&mut self.outside_game),
            RiskKind::Files => Some(&mut self.files),
            // Not something a line of C# is counted as.
            RiskKind::BlockedShop | RiskKind::OtherScript | RiskKind::UnknownStep | RiskKind::GameTweak => None,
        }
    }

    /// Counts one more line of `kind`. Kinds the C# scanner never reports are ignored.
    pub fn add(&mut self, kind: RiskKind) {
        if let Some(n) = self.slot(kind) {
            *n = n.saturating_add(1);
        }
    }

    pub fn get(&self, kind: RiskKind) -> u32 {
        let mut copy = *self;
        copy.slot(kind).map_or(0, |n| *n)
    }

    /// Adds every count of `other`.
    pub fn absorb(&mut self, other: &Self) {
        for kind in Self::GRANT_KINDS.into_iter().chain([RiskKind::OutsideGame, RiskKind::Files]) {
            if let Some(n) = self.slot(kind) {
                *n = n.saturating_add(other.get(kind));
            }
        }
    }

    /// The grant kinds this has more of than `granted`, with both counts (granted, now).
    pub fn raised_over(&self, granted: &Self) -> Vec<(RiskKind, u32, u32)> {
        Self::GRANT_KINDS
            .into_iter()
            .filter(|k| self.get(*k) > granted.get(*k))
            .map(|k| (k, granted.get(k), self.get(k)))
            .collect()
    }

    /// The grant kinds as stored with a trade grant: `shop=1,buy=2,sell=0,bank=0,packet=3`.
    pub fn grant_profile(&self) -> String {
        Self::PROFILE_NAMES
            .iter()
            .map(|(name, kind)| format!("{name}={}", self.get(*kind)))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Reads [`Self::grant_profile`] back; anything else (a missing, repeated or unknown kind,
    /// a count that is not a plain number) is `None`.
    pub fn parse_grant_profile(text: &str) -> Option<Self> {
        let mut out = Self::default();
        let mut seen = [false; 5];
        for part in text.split(',') {
            let (name, count) = part.split_once('=')?;
            let at = Self::PROFILE_NAMES.iter().position(|(n, _)| *n == name)?;
            if seen[at] || count.is_empty() || !count.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            seen[at] = true;
            *out.slot(Self::PROFILE_NAMES[at].1)? = count.parse().ok()?;
        }
        seen.iter().all(|s| *s).then_some(out)
    }
}

/// One shop, buy, sell or bank action a script would take, for the preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TradeStep {
    /// 1-based step number in the script it came from; `None` for a script setting.
    pub step: Option<usize>,
    /// Empty for the script itself, else the script it starts, e.g. `"Farm.gbot"`.
    pub script: String,
    pub kind: RiskKind,
    pub shop_id: Option<i32>,
    /// Item name, or what the step does when it names none.
    pub what: String,
}

impl TradeStep {
    pub fn line(&self) -> String {
        let place = match (self.step, self.script.is_empty()) {
            (Some(n), true) => format!("Step {n}: "),
            (Some(n), false) => format!("{}, step {n}: ", self.script),
            (None, true) => String::new(),
            (None, false) => format!("{}, ", self.script),
        };
        let shop = self.shop_id.map_or(String::new(), |id| format!(" (shop {id})"));
        format!("{place}{}{shop}", self.what)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RiskFlag {
    /// 1-based step number in the script it came from.
    pub step: Option<usize>,
    pub level: RiskLevel,
    pub kind: RiskKind,
    pub reason: String,
}

/// Result of checking one `.gbot`.
#[derive(Clone, Debug, Default)]
pub struct ScriptReport {
    /// One plain-words line per step of the top-level script.
    pub steps: Vec<String>,
    pub flags: Vec<RiskFlag>,
    /// Set when the file is not a readable `.gbot`; such a script cannot run.
    pub parse_error: Option<String>,
    /// Every shop, buy, sell and bank action, including in scripts it starts.
    pub trades: Vec<TradeStep>,
    /// SHA-256 of each script file it starts (followed through `LoadBot`).
    pub children: BTreeMap<PathBuf, String>,
    /// What the owner approves and grants trading to (see the module notes).
    pub approval_key: String,
    /// Step types the engine does not run, with how many steps use each (this script and the
    /// scripts it starts).
    pub unsupported: BTreeMap<String, usize>,
}

impl ScriptReport {
    /// The first reason this script must not run, if any.
    pub fn blocked_reason(&self) -> Option<&str> {
        if let Some(e) = &self.parse_error {
            return Some(e);
        }
        self.flags
            .iter()
            .find(|f| f.level == RiskLevel::Blocked)
            .map(|f| f.reason.as_str())
    }

    pub fn highest_level(&self) -> Option<RiskLevel> {
        self.flags.iter().map(|f| f.level).max()
    }

    /// True when the script opens shops, buys, sells or moves bank items.
    pub fn trades(&self) -> bool {
        !self.trades.is_empty()
    }
}

/// The approval key for a file with this hash that starts scripts with these hashes. `starts` has
/// one line for every step that starts a script, in the order they are found. With two or more
/// different scripts the key covers it too, so approved scripts cannot trade places. File names
/// play no part: moving or renaming a whole bundle keeps its approval.
fn approval_key(file_sha256: &str, children: &BTreeSet<&String>, starts: &[String]) -> String {
    let main = file_sha256.to_ascii_lowercase();
    let text = match children.len() {
        0 => return main,
        1 => format!("beastquest-bundle-1\n{main}\n{}\n", children.iter().map(|c| c.as_str()).collect::<String>()),
        _ => format!("beastquest-bundle-2\n{main}\n{}\n", starts.join("\n")),
    };
    sha256_hex(text.as_bytes())
}

/// Step types the engine skips on purpose (they only change what your own screen shows, and
/// faking that is on the list of things BeastQuest does not take), with the reason.
pub fn skipped_on_purpose(type_name: &str) -> Option<&'static str> {
    match type_name {
        "CmdChange" => Some("changes the name or guild shown on your own screen"),
        "CmdSetClientLevel" => Some("changes the level your own game shows"),
        _ => None,
    }
}

/// Why the engine cannot run a step type, for the types where the reason is specific.
pub fn cannot_run_because(type_name: &str) -> Option<&'static str> {
    match type_name {
        "ChainStep" => Some("is a quest chain step, which runs only from a .bqchain file"),
        "CmdEquipSet" => Some(
            "needs an equipment set file from the original client's own folder, and no script comes with one",
        ),
        _ => None,
    }
}

/// A shop ID written in a step as plain digits; text that names a variable gives `None`.
fn shop_id_of(text: &str) -> Option<i32> {
    text.trim().parse().ok()
}

fn flag_shop(
    text: &str,
    item: Option<&str>,
    push: &mut impl FnMut(RiskLevel, RiskKind, String),
) {
    let id = shop_id_of(text);
    if let Some(blocked) = id.and_then(blocked_shop) {
        push(RiskLevel::Blocked, RiskKind::BlockedShop, blocked.reason.into());
        return;
    }
    let shop = match id {
        Some(id) => format!("shop {id} by its ID"),
        None => format!("a shop using {}. BeastQuest checks the ID when this step runs", text.trim()),
    };
    if let Some(name) = item {
        let what = if name.trim().is_empty() { "an item" } else { name.trim() };
        push(RiskLevel::High, RiskKind::Buy, format!("Buys {what}, opening {shop}. Spends gold or ACs."));
    } else {
        push(
            RiskLevel::High,
            RiskKind::ShopLoad,
            format!("Opens {shop}. The server checks whether you could reach that shop."),
        );
    }
}

/// Checks `.gbot` text. `LoadBot` steps are listed but not followed (no folder to look in).
pub fn analyze_gbot_text(raw: &str) -> ScriptReport {
    analyze(raw, None, None)
}

/// Checks `.gbot` text that came from `path`; `LoadBot` steps are looked up from that folder the
/// same way the runner does and checked too.
pub fn analyze_gbot_from(raw: &str, path: &Path) -> ScriptReport {
    analyze(raw, Some(path), None)
}

/// Checks steps already in memory. Unlike the text form this keeps quest chain steps, which a
/// `.gbot` file cannot hold, so their buys and bank moves are listed and flagged.
pub fn analyze_config(
    config: &BotConfig,
    path: Option<&Path>,
) -> Result<ScriptReport, serde_json::Error> {
    let raw = config.to_hash_json()?;
    Ok(analyze(
        &raw,
        path,
        config.has_chain_steps().then_some(config),
    ))
}

fn analyze(raw: &str, path: Option<&Path>, exact: Option<&BotConfig>) -> ScriptReport {
    // The bot format ignores what it does not know, so a chain would read as a bot with no steps.
    if super::chain::says_it_is_a_chain(raw) {
        return ScriptReport {
            parse_error: Some("This is a quest chain, not a .gbot bot. Give the file a name ending in .bqchain.".into()),
            ..ScriptReport::default()
        };
    }
    let cfg = match BotConfig::from_gbot_json(raw.trim_start_matches('\u{feff}')) {
        Ok(mut cfg) => {
            if let Some(exact) = exact {
                cfg.commands.clone_from(&exact.commands);
            }
            cfg
        }
        Err(e) => {
            return ScriptReport {
                parse_error: Some(format!("BeastQuest cannot read this script: {e}")),
                ..ScriptReport::default()
            };
        }
    };
    let mut report = ScriptReport {
        steps: cfg.commands.iter().map(plain_step).collect(),
        ..ScriptReport::default()
    };
    let mut visited = HashMap::new();
    if let Some(p) = path {
        // Files a script starts are found by their real path, so the script is noted by its own.
        let real = p.canonicalize().unwrap_or_else(|_e| p.to_path_buf());
        visited.insert(real, "the script itself".to_string());
    }
    let base_dir = path.and_then(Path::parent);
    let mut walk = Walk {
        visited: &mut visited,
        starts: Vec::new(),
        report: &mut report,
        start_steps: 0,
        child_bytes: 0,
        stopped: false,
    };
    flag_config(&cfg, base_dir, "", "", 0, &mut walk);
    let starts = walk.starts;
    let hashes = report.children.values().collect();
    report.approval_key = approval_key(&sha256_hex(raw.as_bytes()), &hashes, &starts);
    report
}

/// What the walk over a script and the scripts it starts collects.
struct Walk<'a> {
    /// Each script file already checked, with its SHA-256.
    visited: &'a mut HashMap<PathBuf, String>,
    /// What every step that starts a script found, in order (see [`approval_key`]).
    starts: Vec<String>,
    report: &'a mut ScriptReport,
    /// Steps that start a script, in every file so far.
    start_steps: usize,
    /// Bytes read from the scripts started.
    child_bytes: usize,
    /// Past a limit: nothing more is read, and the report holds the flag that blocks the script.
    stopped: bool,
}

impl Walk<'_> {
    fn stop(&mut self, why: &str) {
        if !std::mem::replace(&mut self.stopped, true) {
            self.report.flags.push(RiskFlag {
                step: None,
                level: RiskLevel::Blocked,
                kind: RiskKind::OtherScript,
                reason: format!("{why}. BeastQuest does not check that much, so it will not run this."),
            });
        }
    }
}

fn flag_config(
    cfg: &BotConfig,
    base_dir: Option<&Path>,
    prefix: &str,
    script: &str,
    depth: usize,
    walk: &mut Walk<'_>,
) {
    walk.start_steps += cfg.commands.iter().filter(|c| matches!(c, BotCommand::LoadBot { .. })).count();
    if walk.start_steps > MAX_STARTS {
        walk.stop(&format!("Starts other scripts in more than {MAX_STARTS} steps"));
        return;
    }
    let out = &mut walk.report.flags;
    let trades = &mut walk.report.trades;
    if !cfg.items.is_empty() && (cfg.invent_on_start || cfg.bank_on_stop) {
        let names = shorten(&cfg.items.join(", "), 80);
        let mut moves = Vec::new();
        let label = if script.is_empty() { "Setting" } else { "setting" };
        if cfg.invent_on_start {
            moves.push("takes them out of the bank when it starts");
            trades.push(TradeStep {
                step: None,
                script: script.to_string(),
                kind: RiskKind::Bank,
                shop_id: None,
                what: format!("{label}: takes {names} out of the bank at start"),
            });
        }
        if cfg.bank_on_stop {
            moves.push("puts them in the bank when it stops");
            trades.push(TradeStep {
                step: None,
                script: script.to_string(),
                kind: RiskKind::Bank,
                shop_id: None,
                what: format!("{label}: puts {names} in the bank at stop"),
            });
        }
        out.push(RiskFlag {
            step: None,
            level: RiskLevel::Medium,
            kind: RiskKind::Bank,
            reason: format!("{prefix}Lists items ({names}) and {}.", moves.join(" and ")),
        });
    }
    let mut unknown: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut tweaks = Vec::new();
    if cfg.enemy_magnet {
        tweaks.push("enemy magnet");
    }
    if cfg.infinite_attack_range {
        tweaks.push("infinite attack range");
    }
    if cfg.provoke_monsters {
        tweaks.push("provoke monsters");
    }
    if !tweaks.is_empty() {
        out.push(RiskFlag {
            step: None,
            level: RiskLevel::Medium,
            kind: RiskKind::GameTweak,
            reason: format!("{prefix}Turns on {}.", tweaks.join(", ")),
        });
    }
    // How often the farm loop reaches a buy, merge or bank step.
    let repeats: HashMap<usize, String> = crate::engine::chain_act::listing(&cfg.commands)
        .into_iter()
        .map(|(step, m)| (step, m.repeat))
        .filter(|(_, r)| *r != Repeat::Once)
        .map(|(step, r)| (step, r.note()))
        .collect();
    for (i, cmd) in cfg.commands.iter().enumerate() {
        let step = Some(i + 1);
        if let Some(mut t) = trade_of(cmd) {
            if let Some(note) = repeats.get(&(i + 1)) {
                t.what.push_str(note);
            }
            trades.push(TradeStep {
                step,
                script: script.to_string(),
                ..t
            });
        }
        let mut push = |level, kind, reason: String| {
            out.push(RiskFlag {
                step,
                level,
                kind,
                reason: format!("{prefix}{reason}"),
            });
        };
        match cmd {
            BotCommand::ChainAct { action } if action.is_move() => match action.shop() {
                Some(shop) => {
                    flag_shop(&shop.to_string(), None, &mut push);
                    push(
                        RiskLevel::High,
                        RiskKind::Buy,
                        format!(
                            "{}{}. Spends gold, ACs or items.",
                            action.describe(),
                            repeats.get(&(i + 1)).map_or("", String::as_str)
                        ),
                    );
                }
                None => push(
                    RiskLevel::Medium,
                    RiskKind::Bank,
                    format!(
                        "{}{}.",
                        action.describe(),
                        repeats.get(&(i + 1)).map_or("", String::as_str)
                    ),
                ),
            },
            BotCommand::LoadShop { shop_id } => flag_shop(&shop_id.to_string(), None, &mut push),
            BotCommand::BankTransfer { item_name, to_bank } => push(
                RiskLevel::Medium,
                RiskKind::Bank,
                if *to_bank {
                    format!("Puts {} in the bank.", item_name.trim())
                } else {
                    format!("Takes {} out of the bank.", item_name.trim())
                },
            ),
            BotCommand::Buy { shop_id, item_name, .. } => {
                flag_shop(&shop_id.to_string(), Some(item_name), &mut push);
            }
            BotCommand::Sell { item_name } => push(
                RiskLevel::Medium,
                RiskKind::Sell,
                format!("Sells {}.", item_name.trim()),
            ),
            BotCommand::Packet {
                packet, to_client, ..
            } => flag_packet(packet, *to_client, &mut push),
            BotCommand::LoadBot {
                bot_file_name,
                bot_file_path,
                ..
            } => flag_load_bot(bot_file_name, bot_file_path, base_dir, depth, &mut push),
            BotCommand::Unknown { .. } => match cmd.imported().as_ref() {
                Some(ImportedCommand::Load2 { shop_id }) => flag_shop(shop_id, None, &mut push),
                Some(ImportedCommand::Buy2 { shop_id, item_name, .. }) => {
                    flag_shop(shop_id, Some(item_name), &mut push);
                }
                Some(ImportedCommand::BankSwap { bank_item, inventory_item, .. }) => push(
                    RiskLevel::Medium,
                    RiskKind::Bank,
                    format!(
                        "Swaps {} in your inventory for {} in the bank.",
                        inventory_item.trim(),
                        bank_item.trim()
                    ),
                ),
                Some(ImportedCommand::Packet2 {
                    packet, to_client, ..
                }) => flag_packet(packet, *to_client, &mut push),
                Some(ImportedCommand::PacketSpam { mode, packet, .. }) if *mode != 0 && !packet.trim().is_empty() => {
                    flag_packet(packet, false, &mut |level, kind, reason: String| {
                        push(level, kind, format!("Keeps sending this until the script stops. {reason}"));
                    });
                }
                Some(_) => {}
                None => {
                    if let Some(name) = cmd.unsupported_type() {
                        let name = if name.is_empty() { "(no type)" } else { name };
                        unknown.entry(name.to_string()).or_default().push(i + 1);
                    }
                }
            },
            _ => {}
        }
    }
    for (name, steps) in unknown {
        *walk.report.unsupported.entry(name.clone()).or_insert(0) += steps.len();
        let at = step_list(&steps);
        let (level, reason) = match (skipped_on_purpose(&name), cannot_run_because(&name)) {
            (Some(what), _) => (
                RiskLevel::Low,
                format!("{prefix}{name} {what}; BeastQuest skips it on purpose ({at})."),
            ),
            (_, Some(why)) => (
                RiskLevel::Medium,
                format!("{prefix}{name} {why}. BeastQuest skips it ({at}), so the script may not work as written."),
            ),
            _ => (
                RiskLevel::Medium,
                format!("{prefix}BeastQuest cannot run {name} and skips it ({at}), so the script may not work as written."),
            ),
        };
        walk.report.flags.push(RiskFlag {
            step: steps.first().copied(),
            level,
            kind: RiskKind::UnknownStep,
            reason,
        });
    }
    // A script that starts others, or was started by one, shares its variables and quests with them.
    let alone = depth == 0 && !cfg.commands.iter().any(|c| matches!(c, BotCommand::LoadBot { .. }));
    let notes = left_open(cfg, alone).into_iter().chain(dead_ends(cfg, alone, installed_data()));
    for (steps, what) in notes {
        walk.report.flags.push(RiskFlag {
            step: steps.first().copied(),
            level: RiskLevel::Medium,
            kind: RiskKind::UnknownStep,
            reason: format!("{prefix}{what} ({}).", step_list(&steps)),
        });
    }
    // `LoadBot` children are checked after the flags of this script.
    for cmd in &cfg.commands {
        if let BotCommand::LoadBot {
            bot_file_name,
            bot_file_path,
            ..
        } = cmd
        {
            check_child(bot_file_name, bot_file_path, base_dir, depth, walk);
        }
    }
}

/// What the author left for the player to fill in, and limits the script tests but never sets.
/// Such a script runs, but waits for a player who doesn't exist or takes the wrong branch.
fn left_open(cfg: &BotConfig, alone: bool) -> Vec<(Vec<usize>, String)> {
    let mut found: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let set: BTreeSet<&str> = cfg
        .commands
        .iter()
        .filter_map(|c| match c {
            BotCommand::SetVar { name, .. } | BotCommand::Int { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    for (i, cmd) in cfg.commands.iter().enumerate() {
        let texts: [&str; 2] = match cmd {
            BotCommand::GotoPlayer { player_name } => [player_name, ""],
            BotCommand::Equip { item_name } => [item_name, ""],
            BotCommand::SetVar { value, .. } => [value, ""],
            BotCommand::Packet { packet, .. } => {
                let to = packet.split_once("%goto%").and_then(|(_, rest)| rest.split('%').next());
                [to.unwrap_or(""), ""]
            }
            BotCommand::Statement { value1, value2, .. } => [value1, value2],
            _ => continue,
        };
        for text in texts.into_iter().filter(|t| is_blank_to_fill(t)) {
            let text = shorten(text.trim(), 60);
            let steps = found.entry(format!("Edit the script first: it still says \"{text}\"")).or_default();
            if steps.last() != Some(&(i + 1)) {
                steps.push(i + 1);
            }
        }
        if let BotCommand::Statement {
            kind:
                StatementKind::IntIs | StatementKind::IntIsNot | StatementKind::IntGreaterThan | StatementKind::IntLessThan,
            value2,
            ..
        } = cmd
        {
            let name = value2.trim().strip_prefix('[').and_then(|v| v.strip_suffix(']'));
            if let Some(name) = name.filter(|n| alone && !n.contains(['[', ']']) && !set.contains(n)) {
                let what = format!("Compares with [{name}], which the script never sets and so counts as 0");
                found.entry(what).or_default().push(i + 1);
            }
        }
    }
    found.into_iter().map(|(what, steps)| (steps, what)).collect()
}

/// Whether a name is the author's stand-in: `<INSERT PLAYER NAME HERE>`, `PLAYERNAME`,
/// `YOUR CLASS????`. `{PLAYERNAME}` is not: the run puts your own name there.
fn is_blank_to_fill(text: &str) -> bool {
    let text = text.trim();
    let upper = text.to_ascii_uppercase();
    matches!(text, "PLAYERNAME" | "PLAYER NAME")
        || (text.starts_with('<') && text.ends_with('>') && upper.contains("PLAYER"))
        || upper.starts_with("YOUR CLASS")
        || (upper.starts_with("CHANGE YOUR ") && upper.ends_with(" HERE"))
}

/// `step 3`, `steps 3, 7 and 9`, `steps 3, 7, 9 and 40 more`.
fn step_list(steps: &[usize]) -> String {
    match steps {
        [] => String::new(),
        [one] => format!("step {one}"),
        _ if steps.len() <= 4 => {
            let (last, rest) = steps.split_last().unwrap_or((&0, &[]));
            let rest: Vec<String> = rest.iter().map(ToString::to_string).collect();
            format!("steps {} and {last}", rest.join(", "))
        }
        _ => {
            let shown: Vec<String> = steps[..3].iter().map(ToString::to_string).collect();
            format!("steps {} and {} more", shown.join(", "), steps.len() - 3)
        }
    }
}

/// The trade a step makes, if any (shop load, buy, sell, bank move, or a raw message that does
/// one of these). `step` and `script` are left for the caller.
pub fn trade_of(cmd: &BotCommand) -> Option<TradeStep> {
    let t = |kind, shop_id, what: String| {
        Some(TradeStep {
            step: None,
            script: String::new(),
            kind,
            shop_id,
            what,
        })
    };
    let name = |n: &str| {
        let n = n.trim();
        if n.is_empty() { "an item".to_string() } else { n.to_string() }
    };
    match cmd {
        BotCommand::ChainAct { action } if action.is_move() => {
            let kind = if action.shop().is_some() { RiskKind::Buy } else { RiskKind::Bank };
            t(kind, action.shop(), action.describe())
        }
        BotCommand::LoadShop { shop_id } => t(RiskKind::ShopLoad, Some(*shop_id), "opens a shop".into()),
        BotCommand::Buy {
            shop_id,
            item_name,
            qty,
            ..
        } => t(RiskKind::Buy, Some(*shop_id), format!("buys {} x{qty}", name(item_name))),
        BotCommand::Sell { item_name } => t(RiskKind::Sell, None, format!("sells {}", name(item_name))),
        BotCommand::BankTransfer { item_name, to_bank } => t(
            RiskKind::Bank,
            None,
            if *to_bank {
                format!("puts {} in the bank", name(item_name))
            } else {
                format!("takes {} out of the bank", name(item_name))
            },
        ),
        BotCommand::Packet { packet, .. } => packet_trade_step(packet, false),
        BotCommand::Unknown { .. } => match cmd.imported().as_ref()? {
            ImportedCommand::Load2 { shop_id, .. } => t(RiskKind::ShopLoad, shop_id_of(shop_id), "opens a shop".into()),
            ImportedCommand::Buy2 { shop_id, item_name, qty, .. } => {
                t(RiskKind::Buy, shop_id_of(shop_id), format!("buys {} x{qty}", name(item_name)))
            }
            ImportedCommand::BankSwap { bank_item, inventory_item, .. } => t(
                RiskKind::Bank,
                None,
                format!(
                    "swaps {} in the inventory for {} in the bank",
                    name(inventory_item),
                    name(bank_item)
                ),
            ),
            ImportedCommand::Packet2 { packet, .. } => packet_trade_step(packet, false),
            ImportedCommand::PacketSpam { mode, packet, .. } if *mode != 0 => packet_trade_step(packet, true),
            _ => None,
        },
        _ => None,
    }
}

fn packet_trade_step(packet: &str, repeating: bool) -> Option<TradeStep> {
    let action = if repeating { "keeps sending" } else { "sends" };
    Some(TradeStep {
        step: None,
        script: String::new(),
        kind: packet_trade(packet)?,
        shop_id: None,
        what: format!("{action} a raw game message: {}", shorten(packet, 60)),
    })
}

/// The trade a raw game message makes: shop load, buy, sell or a bank move, by its message name,
/// in every shape the game reads (`%xt%`, JSON and XML, escapes included).
pub fn packet_trade(packet: &str) -> Option<RiskKind> {
    crate::control::guard::packet_words(packet).iter().find_map(|word| match word.as_str() {
        "loadshop" => Some(RiskKind::ShopLoad),
        "buyitem" => Some(RiskKind::Buy),
        "sellitem" => Some(RiskKind::Sell),
        "loadbank" | "banktoinv" | "bankfrominv" | "bankswapinv" => Some(RiskKind::Bank),
        _ => None,
    })
}

fn flag_load_bot(
    file_name: &str,
    file_path: &str,
    base_dir: Option<&Path>,
    depth: usize,
    push: &mut impl FnMut(RiskLevel, RiskKind, String),
) {
    let label = display_name(file_name, file_path);
    match base_dir.and_then(|d| crate::gbot::resolve_gbot_path(file_path, file_name, Some(d))) {
        Some(_) if depth < MAX_LOAD_DEPTH => push(
            RiskLevel::Low,
            RiskKind::OtherScript,
            format!("Starts another script, {label}. Its steps are checked too."),
        ),
        Some(_) => push(
            RiskLevel::Blocked,
            RiskKind::OtherScript,
            format!("Starts another script, {label}, nested more than {MAX_LOAD_DEPTH} scripts deep. BeastQuest does not check that deep, so it will not run this."),
        ),
        None => push(
            RiskLevel::Medium,
            RiskKind::OtherScript,
            format!("Starts another script, {label}, which BeastQuest could not find, so its steps were not checked."),
        ),
    }
}

fn check_child(
    file_name: &str,
    file_path: &str,
    base_dir: Option<&Path>,
    depth: usize,
    walk: &mut Walk<'_>,
) {
    // Deeper chains were already refused by `flag_load_bot`.
    if depth >= MAX_LOAD_DEPTH || walk.stopped {
        return;
    }
    let Some(path) =
        base_dir.and_then(|d| crate::gbot::resolve_gbot_path(file_path, file_name, Some(d)))
    else {
        walk.starts.push("not found".into());
        return;
    };
    // A script already checked (a loop back to a parent, or one started twice) is not checked
    // again: its steps and hash are already in the report.
    if let Some(hash) = walk.visited.get(&path) {
        walk.starts.push(format!("again {hash}"));
        return;
    }
    if walk.visited.len() > MAX_CHILDREN {
        return walk.stop(&format!("Starts more than {MAX_CHILDREN} other scripts"));
    }
    if walk.report.flags.len() + walk.report.trades.len() > MAX_REPORT_ROWS {
        return walk.stop(&format!("The scripts it starts have more than {MAX_REPORT_ROWS} steps to review"));
    }
    let label = display_name(file_name, file_path);
    let prefix = format!("In {label}: ");
    let (real, raw) = match path.canonicalize().and_then(|real| {
        let bytes = super::files::read_limited(&real, super::files::MAX_SCRIPT_BYTES)?;
        Ok((real, bytes))
    }) {
        Ok(read) => read,
        Err(e) => {
            walk.starts.push("not read".into());
            walk.visited.insert(path, "not read".into());
            walk.report.flags.push(RiskFlag {
                step: None,
                level: RiskLevel::Medium,
                kind: RiskKind::OtherScript,
                reason: format!("{prefix}could not be read ({e}), so its steps were not checked and it will not be started."),
            });
            return;
        }
    };
    walk.child_bytes += raw.len();
    if walk.child_bytes > MAX_CHILD_BYTES {
        return walk.stop(&format!("The scripts it starts are over {} MB together", MAX_CHILD_BYTES / (1024 * 1024)));
    }
    let hash = sha256_hex(&raw);
    walk.starts.push(hash.clone());
    walk.visited.insert(path.clone(), hash.clone());
    walk.report.children.insert(real, hash);
    let text = String::from_utf8_lossy(&raw);
    match BotConfig::from_gbot_json(text.trim_start_matches('\u{feff}')) {
        Ok(cfg) => {
            let script = label.trim_matches('"').to_string();
            flag_config(&cfg, path.parent(), &prefix, &script, depth + 1, walk);
        }
        Err(e) => walk.report.flags.push(RiskFlag {
            step: None,
            level: RiskLevel::Medium,
            kind: RiskKind::OtherScript,
            reason: format!("{prefix}could not be read ({e}), so its steps were not checked."),
        }),
    }
}

fn display_name(file_name: &str, file_path: &str) -> String {
    let name = if file_name.trim().is_empty() {
        file_path.trim()
    } else {
        file_name.trim()
    };
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    if name.is_empty() {
        "an unnamed script".into()
    } else {
        format!("\"{name}\"")
    }
}

/// Raw game messages look like `%xt%zm%loadShop%{room}%399%`. Shop, buy and sell messages get
/// their own flag; any number after the message name that is a blocked shop ID blocks the script.
fn flag_packet(
    packet: &str,
    to_client: bool,
    push: &mut impl FnMut(RiskLevel, RiskKind, String),
) {
    let parts: Vec<&str> = packet.split('%').map(str::trim).collect();
    let action_at = parts.iter().position(|p| {
        let p = p.to_ascii_lowercase();
        p == "loadshop" || p == "buyitem" || p == "sellitem"
    });
    let short = shorten(packet, 80);
    if let Some(at) = action_at {
        let numbers = parts[at + 1..].iter().filter_map(|p| p.parse::<i32>().ok());
        for n in numbers {
            if let Some(b) = blocked_shop(n) {
                push(
                    RiskLevel::Blocked,
                    RiskKind::BlockedShop,
                    format!("A raw game message mentions blocked shop {}. {}", b.id, b.reason),
                );
                return;
            }
        }
        let (kind, what) = match parts[at].to_ascii_lowercase().as_str() {
            "loadshop" => (RiskKind::ShopLoad, "opens a shop by its ID"),
            "buyitem" => (RiskKind::Buy, "buys an item"),
            _ => (RiskKind::Sell, "sells an item"),
        };
        push(
            RiskLevel::High,
            kind,
            format!("Sends a raw game message that {what}: {short}"),
        );
    } else if packet_trade(packet) == Some(RiskKind::Bank) {
        push(RiskLevel::Medium, RiskKind::Bank, "Sends a bank request.".into());
    }
    if to_client {
        push(
            RiskLevel::Medium,
            RiskKind::RawPacket,
            format!("Fakes a message from the server to your game: {short}"),
        );
    } else {
        push(
            RiskLevel::High,
            RiskKind::RawPacket,
            format!("Sends a raw game message to the server: {short}"),
        );
    }
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}...")
    }
}

/// One step in plain words. Uses the engine's own wording, with conditions spelled out.
pub fn plain_step(cmd: &BotCommand) -> String {
    match cmd {
        BotCommand::Statement {
            kind,
            value1,
            value2,
        } => {
            let words = split_words(&format!("{kind:?}"));
            match (value1.trim().is_empty(), value2.trim().is_empty()) {
                (true, _) => format!("If {words}, do the next step"),
                (false, true) => format!("If {words}: {value1}, do the next step"),
                (false, false) => format!("If {words}: {value1}, {value2}, do the next step"),
            }
        }
        BotCommand::Index { index, op } => match op {
            IndexOp::Up => format!("Skip ahead {index} steps"),
            IndexOp::Down => format!("Go back {index} steps"),
            IndexOp::Goto => format!("Jump to step {index}"),
        },
        BotCommand::Packet { .. } => format!("{cmd} (raw game message)"),
        BotCommand::Unknown { .. } => match cmd.imported() {
            Some(ImportedCommand::Packet2 { .. }) => format!("{cmd} (raw game message)"),
            Some(ImportedCommand::PacketSpam { mode, .. }) if mode != 0 => format!("{cmd} (raw game message)"),
            _ => cmd.to_string(),
        },
        _ => cmd.to_string(),
    }
}

/// `NotInInventory` becomes `not in inventory`; `HP` stays `HP`.
fn split_words(camel: &str) -> String {
    let mut out = String::with_capacity(camel.len() + 8);
    let chars: Vec<char> = camel.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
        let prev_lower = i > 0 && chars[i - 1].is_ascii_lowercase();
        if i > 0 && c.is_ascii_uppercase() && (prev_lower || next_lower) {
            out.push(' ');
        }
        out.push(c);
    }
    let mut words: Vec<String> = out
        .split(' ')
        .map(|w| {
            if w.len() > 1 && w.chars().all(|c| c.is_ascii_uppercase()) {
                w.to_string()
            } else {
                w.to_ascii_lowercase()
            }
        })
        .collect();
    if let Some(first) = words.first_mut()
        && let Some(c) = first.get(..1)
    {
        *first = format!("{}{}", c.to_ascii_uppercase(), &first[1..]);
    }
    words.join(" ")
}

#[cfg(test)]
#[path = "bundled_screen.rs"]
mod bundled_screen;

#[cfg(test)]
mod tests {
    use super::*;

    fn gbot(commands: &str) -> String {
        format!(
            r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[{commands}]}}}}"#
        )
    }

    fn load(name: &str) -> String {
        format!(r#"{{"$type":"Grimoire.Botting.Commands.Misc.CmdLoadBot, Grimoire","BotFileName":"{name}","BotFilePath":"{name}"}}"#)
    }

    /// A script starting `children`, checked in a new folder.
    fn check_starting(tag: &str, children: &[(String, String)], steps: &[String]) -> ScriptReport {
        let dir = std::env::temp_dir().join(format!("bq-risk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in children {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let report = analyze_gbot_from(&gbot(&steps.join(",")), &dir.join("main.gbot"));
        std::fs::remove_dir_all(&dir).unwrap();
        report
    }

    #[test]
    fn a_script_that_starts_too_much_is_blocked_with_one_reason() {
        let blocked = |r: &ScriptReport| r.flags.iter().filter(|f| f.level == RiskLevel::Blocked).count();
        let small = |n: usize| -> Vec<(String, String)> { (0..n).map(|i| (format!("c{i}.gbot"), gbot(JOIN))).collect() };
        let starts = |c: &[(String, String)]| -> Vec<String> { c.iter().map(|(n, _)| load(n)).collect() };

        let most = small(MAX_CHILDREN);
        let r = check_starting("most", &most, &starts(&most));
        assert_eq!((r.children.len(), r.blocked_reason()), (MAX_CHILDREN, None));
        let over = small(MAX_CHILDREN + 5);
        let r = check_starting("files", &over, &starts(&over));
        assert_eq!((r.children.len(), blocked(&r)), (MAX_CHILDREN, 1));
        assert!(r.blocked_reason().unwrap().starts_with("Starts more than 256 other scripts"));

        // The same script started again and again costs a lookup each time.
        let one = small(1);
        assert_eq!(check_starting("same", &one, &vec![load("c0.gbot"); MAX_STARTS]).blocked_reason(), None);
        let r = check_starting("steps", &one, &vec![load("c0.gbot"); MAX_STARTS + 1]);
        assert_eq!((r.children.len(), blocked(&r)), (0, 1));

        // Spaces make a file large without making its steps many.
        let big = " ".repeat(15 * 1024 * 1024);
        let heavy: Vec<_> = (0..4).map(|i| (format!("h{i}.gbot"), gbot(JOIN) + &big)).collect();
        let r = check_starting("bytes", &heavy, &starts(&heavy));
        assert_eq!((r.children.len(), blocked(&r)), (2, 1));
        assert!(r.blocked_reason().unwrap().contains("over 32 MB together"));

        // Each child is small, and together they fill the report.
        let sell = r#"{"$type":"Grimoire.Botting.Commands.Item.CmdSell, Grimoire","ItemName":"Junk"}"#;
        let rows: Vec<_> = (0..8).map(|i| (format!("r{i}.gbot"), gbot(&vec![sell; 4_000].join(",")))).collect();
        let r = check_starting("rows", &rows, &starts(&rows));
        assert_eq!(blocked(&r), 1);
        assert!(r.children.len() < rows.len());
        assert!(r.blocked_reason().unwrap().contains("steps to review"));
    }

    const JOIN: &str = r#"{"$type":"Grimoire.Botting.Commands.Map.CmdJoin, Grimoire","Map":"battleon","Cell":"Enter","Pad":"Spawn"}"#;

    #[test]
    fn risk_counts_round_trip_their_grant_profile_and_name_what_rose() {
        let mut granted = RiskCounts::default();
        granted.add(RiskKind::Buy);
        granted.add(RiskKind::Buy);
        granted.add(RiskKind::RawPacket);
        granted.add(RiskKind::Files);
        granted.add(RiskKind::BlockedShop);
        assert_eq!(granted.grant_profile(), "shop=0,buy=2,sell=0,bank=0,packet=1");
        let back = RiskCounts::parse_grant_profile(&granted.grant_profile()).unwrap();
        // Files and outside-game reach are not part of what a grant is bound to.
        assert_eq!(back, RiskCounts { files: 0, ..granted });
        for bad in ["", "shop=1", "shop=0,buy=2,sell=0,bank=0,packet=1,shop=0", "shop=0,buy=-1,sell=0,bank=0,packet=0",
            "shop=0,buy=2,sell=0,bank=0,pakket=1", "shop=0,buy=,sell=0,bank=0,packet=0"] {
            assert_eq!(RiskCounts::parse_grant_profile(bad), None, "{bad}");
        }
        let mut now = granted;
        now.add(RiskKind::Files);
        assert!(now.raised_over(&granted).is_empty(), "file use does not drop a grant");
        now.add(RiskKind::Bank);
        now.add(RiskKind::RawPacket);
        assert_eq!(now.raised_over(&granted), vec![(RiskKind::Bank, 0, 1), (RiskKind::RawPacket, 1, 2)]);
        let mut fewer = granted;
        fewer.buy = 1;
        assert!(fewer.raised_over(&granted).is_empty(), "fewer calls keep the grant");
        let mut sum = granted;
        sum.absorb(&now);
        assert_eq!((sum.buy, sum.bank, sum.files), (4, 1, 3));
    }

    #[test]
    fn plain_script_has_steps_and_no_flags() {
        let r = analyze_gbot_text(&gbot(JOIN));
        assert_eq!(r.steps, vec!["Join battleon, Enter, Spawn"]);
        assert!(r.flags.is_empty());
        assert_eq!(r.blocked_reason(), None);
        assert_eq!(r.highest_level(), None);
    }

    #[test]
    fn a_trade_is_found_in_every_shape_of_a_raw_message() {
        for (packet, kind) in [
            ("%xt%zm%buyItem%1%2%3%", RiskKind::Buy),
            (r#"{"cmd":"sellItem","id":1}"#, RiskKind::Sell),
            (r#"{"cmd":"load\u0053hop"}"#, RiskKind::ShopLoad),
            ("<m c='bank&#84;oInv'/>", RiskKind::Bank),
        ] {
            assert_eq!(packet_trade(packet), Some(kind), "{packet}");
        }
        assert_eq!(packet_trade("%xt%zm%message%1%do not buyItem%"), None);
        assert_eq!(packet_trade(r#"{"cmd":"getDrop"}"#), None);
    }

    #[test]
    fn packet_step_is_flagged_high() {
        let packet = r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdPacket, Grimoire","Packet":"%xt%zm%cmd%1%tfer%x%","Client":false}"#;
        let r = analyze_gbot_text(&gbot(&format!("{JOIN},{packet}")));
        assert_eq!(r.flags.len(), 1, "{:?}", r.flags);
        let f = &r.flags[0];
        assert_eq!(f.kind, RiskKind::RawPacket);
        assert_eq!(f.level, RiskLevel::High);
        assert_eq!(f.step, Some(2));
        assert_eq!(r.blocked_reason(), None);
        assert!(r.steps[1].contains("raw game message"), "{}", r.steps[1]);
    }

    #[test]
    fn blocked_shop_id_blocks_the_script() {
        let load = r#"{"$type":"Grimoire.Botting.Commands.Item.CmdLoad, Grimoire","ShopId":399}"#;
        let r = analyze_gbot_text(&gbot(load));
        assert_eq!(r.highest_level(), Some(RiskLevel::Blocked));
        let reason = r.blocked_reason().expect("blocked");
        assert!(reason.contains("399"), "{reason}");
        assert!(!reason.contains('\u{2014}'));
    }

    #[test]
    fn blocked_shop_inside_a_raw_packet_blocks_the_script() {
        let packet = r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdPacket, Grimoire","Packet":"%xt%zm%loadShop%{ROOM}%399%"}"#;
        let r = analyze_gbot_text(&gbot(packet));
        assert_eq!(r.flags[0].kind, RiskKind::BlockedShop);
        assert!(r.blocked_reason().is_some());
    }

    #[test]
    fn other_shop_loads_and_buys_are_high_not_blocked() {
        let cmds = r#"{"$type":"Grimoire.Botting.Commands.Item.CmdLoad, Grimoire","ShopId":1201},
                      {"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":1201,"ItemName":"Potion","Qty":1},
                      {"$type":"Grimoire.Botting.Commands.Item.CmdSell, Grimoire","ItemName":"Junk"}"#;
        let r = analyze_gbot_text(&gbot(cmds));
        let kinds: Vec<RiskKind> = r.flags.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, vec![RiskKind::ShopLoad, RiskKind::Buy, RiskKind::Sell]);
        assert_eq!(r.highest_level(), Some(RiskLevel::High));
        assert_eq!(r.blocked_reason(), None);
    }

    #[test]
    fn unreadable_file_cannot_run() {
        let r = analyze_gbot_text("this is not json");
        assert!(r.blocked_reason().unwrap().starts_with("BeastQuest cannot read"));
    }

    #[test]
    fn load_bot_child_with_a_blocked_shop_blocks_the_parent() {
        let dir = std::env::temp_dir().join(format!("bq-risk-child-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let child = gbot(r#"{"$type":"Grimoire.Botting.Commands.Item.CmdLoad, Grimoire","ShopId":399}"#);
        std::fs::write(dir.join("child.gbot"), child).unwrap();
        let parent = gbot(
            r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdLoadBot, Grimoire","BotFileName":"child.gbot","BotFilePath":"child.gbot"}"#,
        );
        let parent_path = dir.join("parent.gbot");
        std::fs::write(&parent_path, &parent).unwrap();
        let r = analyze_gbot_from(&parent, &parent_path);
        assert!(
            r.flags.iter().any(|f| f.kind == RiskKind::OtherScript && f.level == RiskLevel::Low),
            "{:?}",
            r.flags
        );
        let reason = r.blocked_reason().expect("child blocks parent");
        assert!(reason.starts_with("In \"child.gbot\": "), "{reason}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_what_the_author_left_open() {
        let step = |t: &str, rest: &str| format!(r#"{{"$type":"Grimoire.Botting.Commands.{t}, Grimoire",{rest}}}"#);
        let goto = |to: &str| step("Map.CmdPacket", &format!(r#""Packet":"%xt%zm%cmd%1%goto%{to}%""#));
        let test = |limit: &str| {
            step("Misc.Statements.CmdIntGreaterThan", &format!(r#""Value1":"n","Value2":"{limit}""#))
        };
        let set = step("Misc.Statements.CmdSetVar", r#""Value1":"max","Value2":"5""#);
        let notes = |steps: &[String]| -> Vec<String> {
            let r = analyze_gbot_text(&gbot(&steps.join(",")));
            assert_eq!(r.parse_error, None);
            r.flags.into_iter().filter(|f| f.kind == RiskKind::UnknownStep).map(|f| f.reason).collect()
        };
        assert_eq!(
            notes(&[goto("<INSERT PLAYER NAME HERE>"), goto("Someone"), goto("{PLAYERNAME}")]),
            ["Edit the script first: it still says \"<INSERT PLAYER NAME HERE>\" (step 1)."]
        );
        assert_eq!(
            notes(&[test("[max]"), test("5")]),
            ["Compares with [max], which the script never sets and so counts as 0 (step 1)."]
        );
        assert_eq!(notes(&[set, test("[max]")]), [""; 0]);
    }

    #[test]
    fn split_words_reads_conditions() {
        assert_eq!(split_words("NotInInventory"), "Not in inventory");
        assert_eq!(split_words("PlayerHPLessThan"), "Player HP less than");
    }
}
