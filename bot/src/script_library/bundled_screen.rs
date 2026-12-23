//! The screen every file kept under `bots/` in this repository, and every example plugin under
//! `plugins/`, must pass: these files run on players' accounts. The app and the public copy of
//! the source carry no bot files, so there the bot tests have nothing to read. Test-only. Nothing here changes how the app treats a file a person
//! imports; those keep the approval preview in `risk.rs`.
//!
//! A bundled bot file fails on any of these ([`Rule`]):
//! - it is not a bot file: not a `.gbot` script the engine reads and not a Maid settings
//!   `.json`, or it holds web page, script, embedded object or encoded content;
//! - a link or address anywhere in its text (descriptions, comments, labels, item names). The
//!   one host name allowed is the game server a `.gbot` records it was saved on;
//! - a step that makes the account talk or emote where other players see it;
//! - a fake message: a packet meant for the player's own game client (it fakes a message from
//!   the game server), a message in the shape only the server sends, or a step that shows text
//!   as if the game sent it;
//! - another player's name or an id that belongs to one account: a follow, go-to or Maid
//!   target that is not a placeholder, a raw bank move by item id;
//! - a packet aimed at a player: a skill aimed at a player id, teleporting to a player, party,
//!   friend, duel or trade requests, whispers;
//! - a purchase that spends ACs, one the price list [`PURCHASES`] does not cover, or a raw buy
//!   packet (what it buys and with what cannot be read).
//!
//! Purchases with gold stay, and the tests check that the app's own preview lists each one
//! before a run. [`REPAIRS`] records every file changed to pass, and its test rebuilds the
//! original from today's copy, so nothing else in a repaired file changed. `docs/BUNDLED-BOTS.md`
//! lists the same repairs and removals for people.

use super::{RiskKind, RiskLevel, analyze_gbot_text, shorten};
use crate::gbot::{BotCommand, BotConfig};
use crate::maid::MaidConfig;
use crate::script_library::sha256_hex;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

const GBOT_ROOT_TYPE: &str = "Grimoire.Botting.Configuration, Grimoire";

/// Why a bundled file fails the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    NotABotFile,
    Link,
    Speaks,
    FakeMessage,
    OtherPlayer,
    AimedAtPlayer,
    PaidCurrency,
}

#[derive(Debug)]
struct Finding {
    file: String,
    step: Option<usize>,
    rule: Rule,
    detail: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.step {
            Some(n) => write!(
                f,
                "{}, step {n}: {:?}: {}",
                self.file, self.rule, self.detail
            ),
            None => write!(f, "{}: {:?}: {}", self.file, self.rule, self.detail),
        }
    }
}

struct Findings<'a> {
    file: &'a str,
    list: Vec<Finding>,
}

impl Findings<'_> {
    fn push(&mut self, step: Option<usize>, rule: Rule, detail: impl Into<String>) {
        self.list.push(Finding {
            file: self.file.to_string(),
            step,
            rule,
            detail: detail.into(),
        });
    }
}

/// What a purchase costs, as far as the data outside the game can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Price {
    /// The item is not AC-tagged, so the game prices it in gold or in other items.
    GoldOrItems,
    /// AC-tagged, but this listing is paid for with other items or costs nothing.
    NoAcs,
    /// Spends ACs. A bundled bot that buys it fails the screen.
    Acs,
}

struct Purchase {
    shop_id: i32,
    item: &'static str,
    price: Price,
    why: &'static str,
}

const NOT_AC_TAGGED: &str =
    "not AC-tagged in the reference item list, so the game cannot price it in ACs";
const BOCKLIN_MERGE: &str = "AC-tagged, sold in a Bocklin merge shop for other items";

/// Every purchase the bundled bots make, with what it costs. Unconfirmed against the live game:
/// the prices come from the reference item list (its AC tag) and the shops' known merge
/// recipes, not from a shop opened in game. Correct a row here when the game says otherwise; a
/// row marked [`Price::Acs`] fails the screen, and so does a bundled purchase with no row.
const PURCHASES: &[Purchase] = &[
    Purchase {
        shop_id: 16,
        item: "Templar's Helm of Light",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 89,
        item: "Forsaken Doom Seal",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 89,
        item: "Shadowscythe Venom Head",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 216,
        item: "Hooded Legion Cowl",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 277,
        item: "Dark Arts Scholar",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 277,
        item: "Destiny Cloak",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 363,
        item: "Lure of Order",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 395,
        item: "Dragon Runestone",
        price: Price::NoAcs,
        why: "AC-tagged, but this shop trades it for Gold Vouchers, which cost gold (the bot's own notes ask for Gold Voucher 500k)",
    },
    Purchase {
        shop_id: 397,
        item: "Doomatter",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 549,
        item: "Archmage Ink",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 549,
        item: "Elemental Ink",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 549,
        item: "Fading Ink",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 614,
        item: "Ravenscar's Truth",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 1002,
        item: "Omni Artifact",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 1213,
        item: "Silver Victory Blade",
        price: Price::NoAcs,
        why: "AC-tagged, sold for 0 ACs as the base of the Victory Blade merges",
    },
    Purchase {
        shop_id: 1213,
        item: "Enchanted Victory Blade",
        price: Price::NoAcs,
        why: "AC-tagged merge of a Silver Victory Blade and an Enchantment Rune",
    },
    Purchase {
        shop_id: 1221,
        item: "Dreadrock Donation Receipt",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 1308,
        item: "Exalted Paladin Seal",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 1639,
        item: "Royal ShadowScythe Blade",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 1951,
        item: "Unidentified 25",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 1951,
        item: "Unmoulded Fiend Essence",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
    Purchase {
        shop_id: 2576,
        item: "Champion Lynaria Armor",
        price: Price::NoAcs,
        why: BOCKLIN_MERGE,
    },
    Purchase {
        shop_id: 2577,
        item: "Valen's Knightly Armor",
        price: Price::NoAcs,
        why: BOCKLIN_MERGE,
    },
    Purchase {
        shop_id: 2578,
        item: "Alden's Liberation Armor",
        price: Price::NoAcs,
        why: BOCKLIN_MERGE,
    },
    Purchase {
        shop_id: 2617,
        item: "Gold Voucher 100k",
        price: Price::GoldOrItems,
        why: NOT_AC_TAGGED,
    },
];

/// Names that stand for "put a name here" rather than naming anyone.
const NAME_PLACEHOLDERS: &[&str] = &[
    "",
    "player",
    "player name",
    "playername",
    "[player]",
    "<insert player name here>",
    "username",
];

fn is_placeholder(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    NAME_PLACEHOLDERS.contains(&name.as_str())
}

/// Top-level domains a link in a bot file would use. Ends of dotted words not on this list
/// (`Botting.Commands`, `10.0.22000`) are not links.
const TLDS: &[&str] = &[
    "com", "net", "org", "edu", "gov", "mil", "int", "info", "biz", "io", "gg", "tk", "ml", "ga",
    "cf", "gq", "pw", "xyz", "site", "online", "life", "live", "me", "co", "cc", "tv", "to", "ws",
    "app", "dev", "link", "click", "top", "pro", "club", "one", "fun", "space", "website", "tech",
    "page", "cloud", "host", "vip", "win", "bid", "store", "shop", "blog", "news", "world",
    "today", "icu", "buzz", "rest", "bar", "art", "lol", "ninja", "zone", "network", "email",
    "mobi", "name", "asia", "eu", "us", "uk", "ca", "au", "de", "fr", "nl", "ru", "cn", "jp", "kr",
    "br", "in", "it", "es", "pl", "se", "no", "fi", "dk", "ch", "at", "be", "cz", "ro", "hu", "gr",
    "pt", "tr", "ua", "by", "kz", "ir", "vn", "th", "id", "my", "ph", "sg", "hk", "tw", "nz", "za",
    "mx", "ar", "cl", "pe", "ve", "ly", "su", "ie", "is", "lt", "lv", "ee", "sk", "si", "hr", "rs",
    "pk", "bd", "ng", "ke", "eg", "sa", "ae", "il", "gl", "sh", "ai", "so", "fm", "am",
];

/// The first link or address in `text`: a URL scheme, `www.`, an email address, an IPv4
/// address, or a dotted name ending in one of [`TLDS`].
fn link_in(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for marker in ["://", "www."] {
        if let Some(at) = lower.find(marker) {
            let start = lower[..at]
                .char_indices()
                .rev()
                .nth(12)
                .map_or(0, |(i, _)| i);
            return Some(shorten(&text[start..], 60));
        }
    }
    let tokens =
        lower.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '@' | '_')));
    for token in tokens {
        let token = token.trim_matches(|c: char| matches!(c, '.' | '-' | '_' | '@'));
        let host = match token.split_once('@') {
            Some((_, host)) => host,
            None => token,
        };
        let labels: Vec<&str> = host.split('.').collect();
        if labels.len() < 2 || labels.iter().any(|l| l.is_empty()) {
            continue;
        }
        let ipv4 = labels.len() == 4
            && labels
                .iter()
                .all(|l| l.len() <= 3 && l.parse::<u16>().is_ok_and(|n| n <= 255));
        let last = labels[labels.len() - 1];
        if ipv4 || TLDS.contains(&last) {
            return Some(token.to_string());
        }
    }
    None
}

/// Web page, script or embedded-object markers, which no bot file has a reason to hold.
fn web_content_in(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    [
        "<script",
        "<html",
        "<!doctype",
        "<iframe",
        "javascript:",
        "\\object",
        "\\objdata",
        "\\pict",
    ]
    .into_iter()
    .find(|m| lower.contains(m))
}

/// True when `text` holds a run of 100 or more base64 characters, which the screen cannot read.
fn has_encoded_blob(text: &str) -> bool {
    let mut run = 0usize;
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=') {
            run += 1;
            if run >= 100 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn check_text(text: &str, step: Option<usize>, out: &mut Findings<'_>) {
    if let Some(link) = link_in(text) {
        out.push(step, Rule::Link, format!("a link or address: {link}"));
    }
    if let Some(marker) = web_content_in(text) {
        out.push(
            step,
            Rule::NotABotFile,
            format!("holds web page, script or embedded content ({marker})"),
        );
    }
    if has_encoded_blob(text) {
        out.push(
            step,
            Rule::NotABotFile,
            "holds an encoded blob the screen cannot read",
        );
    }
}

/// Every string in `value`, with `$type` names checked to be the format's own types.
fn scan(value: &Value, step: Option<usize>, out: &mut Findings<'_>) {
    match value {
        Value::String(s) => check_text(s, step, out),
        Value::Array(items) => items.iter().for_each(|v| scan(v, step, out)),
        Value::Object(map) => {
            for (key, v) in map {
                if key == "$type" {
                    let t = v.as_str().unwrap_or("");
                    if !(t.starts_with("Grimoire.")
                        || t.starts_with("System.Collections.Generic.List`1[["))
                    {
                        out.push(
                            step,
                            Rule::NotABotFile,
                            format!("has an object of unknown type {}", shorten(t, 60)),
                        );
                    }
                } else {
                    scan(v, step, out);
                }
            }
        }
        _ => {}
    }
}

/// The game servers a `.gbot` may record it was saved on.
fn is_game_host(host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    ["aq.com", "artix.com"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// What is wrong with a raw packet a step sends; `to_client` is what the file asks for (the
/// `Client` or `ForClient` field).
fn packet_findings(packet: &str, to_client: bool) -> Vec<(Rule, String)> {
    let mut out = Vec::new();
    let p = packet.trim();
    let short = shorten(p, 80);
    if to_client {
        out.push((
            Rule::FakeMessage,
            format!("fakes a message from the game server to your own game: {short}"),
        ));
        return out;
    }
    if p.starts_with('{') {
        out.push((
            Rule::FakeMessage,
            format!("sends the game server a message in the shape only the server sends: {short}"),
        ));
        return out;
    }
    let lower = p.to_ascii_lowercase();
    if aims_at_player_id(&lower) {
        out.push((
            Rule::AimedAtPlayer,
            format!("aims an attack or skill at a player id: {short}"),
        ));
    }
    let parts: Vec<&str> = lower.split('%').map(str::trim).collect();
    let Some(xt) = parts.iter().position(|s| *s == "xt") else {
        return out;
    };
    let mut rest = &parts[xt + 1..];
    if rest.first() == Some(&"zm") {
        rest = &rest[1..];
    }
    let Some((cmd, args)) = rest.split_first() else {
        return out;
    };
    // args[0] is the room.
    let arg = |n: usize| args.get(n).copied().unwrap_or("");
    match *cmd {
        "message" | "em" | "emotea" | "emote" | "cc" | "chat" => out.push((
            Rule::Speaks,
            format!("makes your account say or emote something other players see: {short}"),
        )),
        "whisper" => {
            out.push((Rule::Speaks, format!("makes your account whisper: {short}")));
            out.push((Rule::AimedAtPlayer, format!("whispers to a player: {short}")));
        }
        "gp" | "requestfriend" | "addfriend" | "acceptfriend" | "declinefriend" | "deletefriend" | "duel"
        | "duelaccept" | "tradeinvite" | "traderequest" => out.push((
            Rule::AimedAtPlayer,
            format!("sends a party, friend, duel or trade request to a player: {short}"),
        )),
        "cmd" if arg(1) == "goto" => {
            out.push((Rule::AimedAtPlayer, format!("teleports to a player: {short}")));
        }
        "cmd" if arg(1) == "tfer" && !matches!(arg(2), "" | "playername") => {
            out.push((Rule::OtherPlayer, format!("moves a player named in the file: {short}")));
        }
        "buyitem" => out.push((
            Rule::PaidCurrency,
            format!("buys by item id with a raw packet, so what it buys and with what cannot be checked: {short}"),
        )),
        "bankfrominv" | "banktoinv" | "bankswapinv" if args.iter().skip(1).any(|a| a.parse::<i64>().is_ok()) => {
            out.push((Rule::OtherPlayer, format!("moves an item by an id that belongs to one account: {short}")));
        }
        _ => {}
    }
    out
}

/// `p:12345` (a player id as an attack or skill target), not part of a longer word.
fn aims_at_player_id(lower: &str) -> bool {
    lower.match_indices("p:").any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + 2..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric())
            && after.is_some_and(|c| c.is_ascii_digit())
    })
}

fn field_i32(v: &Value, key: &str) -> Option<i32> {
    match v.get(key)? {
        Value::Number(n) => n.as_i64().and_then(|n| i32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn field_true(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool) == Some(true)
}

fn short_type(cmd: &Value) -> &str {
    let full = cmd.get("$type").and_then(Value::as_str).unwrap_or("");
    full.split(',')
        .next()
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("")
}

fn step_list(root: &Value) -> Option<&Vec<Value>> {
    match root.get("Commands")? {
        Value::Array(items) => Some(items),
        Value::Object(map) => map.get("$values")?.as_array(),
        _ => None,
    }
}

fn screen_gbot(text: &str, purchases: &[Purchase], out: &mut Findings<'_>) {
    let root: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return out.push(None, Rule::NotABotFile, format!("is not JSON: {e}")),
    };
    if root.get("$type").and_then(Value::as_str) != Some(GBOT_ROOT_TYPE) {
        return out.push(
            None,
            Rule::NotABotFile,
            "is not a bot script (its top-level type is not the bot format's)",
        );
    }
    if let Err(e) = BotConfig::from_gbot_json(text) {
        out.push(
            None,
            Rule::NotABotFile,
            format!("the engine cannot read it: {e}"),
        );
    }
    let Some(steps) = step_list(&root) else {
        return out.push(None, Rule::NotABotFile, "has no step list");
    };
    if let Some(map) = root.as_object() {
        for (key, v) in map {
            if !matches!(key.as_str(), "$type" | "Commands" | "Server") {
                scan(v, None, out);
            }
        }
    }
    match root.get("Server") {
        Some(Value::Object(server)) => {
            for (key, v) in server {
                match (key.as_str(), v) {
                    ("$type", _) => {}
                    ("sIP", Value::String(host)) if is_game_host(host) => {}
                    ("sIP", _) => out.push(
                        None,
                        Rule::Link,
                        format!("names a server that is not the game's: {v}"),
                    ),
                    _ => scan(v, None, out),
                }
            }
        }
        Some(other) => scan(other, None, out),
        None => {}
    }
    if field_true(&root, "FollowCheck") {
        out.push(
            None,
            Rule::OtherPlayer,
            "follows a player as soon as it starts",
        );
    }
    if let Some(name) = root.get("FollowName").and_then(Value::as_str)
        && !is_placeholder(name)
    {
        out.push(
            None,
            Rule::OtherPlayer,
            format!("names a player to follow: {name}"),
        );
    }
    for (i, cmd) in steps.iter().enumerate() {
        let step = Some(i + 1);
        scan(cmd, step, out);
        let kind = short_type(cmd);
        let lower = kind.to_ascii_lowercase();
        if ["chat", "whisper", "emote", "say"]
            .iter()
            .any(|w| lower.contains(w))
        {
            out.push(
                step,
                Rule::Speaks,
                format!("a {kind} step talks or emotes for your account"),
            );
        }
        match kind {
            "CmdClientMessage" => out.push(
                step,
                Rule::FakeMessage,
                "shows text in your game's chat as if the game server sent it",
            ),
            "CmdChange" | "CmdSetClientLevel" => {
                out.push(
                    step,
                    Rule::FakeMessage,
                    format!("{kind} fakes what your own game shows about you"),
                );
            }
            "CmdGotoPlayer" => {
                let name = cmd.get("PlayerName").and_then(Value::as_str).unwrap_or("");
                if !is_placeholder(name) {
                    out.push(
                        step,
                        Rule::OtherPlayer,
                        format!("goes to the player {name}"),
                    );
                }
            }
            "CmdBuy" | "CmdBuyFast" => check_purchase(cmd, step, purchases, out),
            _ => {}
        }
        if let Some(packet) = cmd.get("Packet").and_then(Value::as_str) {
            let to_client = field_true(cmd, "Client") || field_true(cmd, "ForClient");
            for (rule, why) in packet_findings(packet, to_client) {
                out.push(step, rule, why);
            }
        }
    }
}

fn check_purchase(
    cmd: &Value,
    step: Option<usize>,
    purchases: &[Purchase],
    out: &mut Findings<'_>,
) {
    let shop = field_i32(cmd, "ShopId").unwrap_or(0);
    let item = cmd
        .get("ItemName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    match purchases
        .iter()
        .find(|p| p.shop_id == shop && p.item.eq_ignore_ascii_case(item))
    {
        None => out.push(
            step,
            Rule::PaidCurrency,
            format!("buys {item} from shop {shop}, which the price list does not cover, so it may spend ACs"),
        ),
        Some(p) if p.price == Price::Acs => {
            out.push(step, Rule::PaidCurrency, format!("buys {item} from shop {shop} with ACs"));
        }
        Some(_) => {}
    }
}

fn screen_maid(text: &str, out: &mut Findings<'_>) {
    let root: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return out.push(None, Rule::NotABotFile, format!("is not JSON: {e}")),
    };
    let Some(map) = root.as_object() else {
        return out.push(None, Rule::NotABotFile, "is not a Maid settings object");
    };
    let known: BTreeSet<String> = match serde_json::to_value(MaidConfig::default()) {
        Ok(Value::Object(defaults)) => defaults.keys().cloned().collect(),
        _ => BTreeSet::new(),
    };
    let unknown: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|k| !known.contains(*k))
        .collect();
    if !unknown.is_empty() {
        out.push(
            None,
            Rule::NotABotFile,
            format!(
                "has settings a Maid file does not have: {}",
                unknown.join(", ")
            ),
        );
    }
    for key in ["Target", "SkillList"] {
        if !map.contains_key(key) {
            out.push(
                None,
                Rule::NotABotFile,
                format!("is not Maid settings (no {key})"),
            );
        }
    }
    if let Err(e) = MaidConfig::from_json(text) {
        out.push(None, Rule::NotABotFile, e);
    }
    scan(&root, None, out);
    if let Some(target) = map.get("Target").and_then(Value::as_str)
        && !is_placeholder(target)
    {
        out.push(
            None,
            Rule::OtherPlayer,
            format!("follows the player {target}"),
        );
    }
}

/// Screens one bundled file (`rel` is its path under `bots/`) against a price list.
fn screen_with(rel: &str, bytes: &[u8], purchases: &[Purchase]) -> Vec<Finding> {
    let mut out = Findings {
        file: rel,
        list: Vec::new(),
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        out.push(None, Rule::NotABotFile, "is not UTF-8 text");
        return out.list;
    };
    let text = text.trim_start_matches('\u{feff}');
    let ext = Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("gbot") => screen_gbot(text, purchases, &mut out),
        Some("json") => screen_maid(text, &mut out),
        _ => out.push(
            None,
            Rule::NotABotFile,
            "is neither a .gbot script nor a Maid settings .json",
        ),
    }
    out.list
}

fn screen(rel: &str, bytes: &[u8]) -> Vec<Finding> {
    screen_with(rel, bytes, PURCHASES)
}

/// Text of the comment step that took the place of each removed step. A comment keeps the
/// step's place, so the steps after it keep their numbers: two of the repaired files jump
/// ahead by a count of steps over the removed ones.
const REMOVED_STEP_TEXT: &str = "Removed step: it faked a message from the game server";

/// The game-client messages the repaired files used to fake.
const SPELL_VERIFIED: &str =
    r#"{"t":"xt","b":{"r":-1,"o":{"bVerified":true,"intInk":"10","cmd":"spellOnStart"}}}"#;
const QUEST_6_182: &str =
    r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":6,"iIndex":182}}}"#;
const QUEST_14_470: &str =
    r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":14,"iIndex":470}}}"#;
const QUEST_15_196: &str =
    r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":15,"iIndex":196}}}"#;
const QUEST_19_126: &str =
    r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":19,"iIndex":126}}}"#;
const QUEST_27_127: &str =
    r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":27,"iIndex":127}}}"#;
const QUEST_30_77: &str =
    r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":30,"iIndex":77}}}"#;
const QUEST_30_97: &str =
    r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"updateQuest","iValue":30,"iIndex":97}}}"#;

/// How a repaired file was changed.
enum Edit {
    /// These steps (1-based) were packets meant for the game client (`"ForClient": true`; the
    /// engine of that time did not read it and sent them to the game server), each with its packet
    /// text and delay. Each became a comment step with [`REMOVED_STEP_TEXT`].
    BlankedSteps(&'static [(usize, &'static str, u32)]),
    /// The Maid follow target, another player's name, was emptied; the person picks their own
    /// in the Maid window. `repaired_sha256` is the original with only that value emptied, so
    /// the test can tell nothing else changed without the name being written here.
    TargetEmptied { repaired_sha256: &'static str },
}

struct Repair {
    /// Path under `bots/`.
    file: &'static str,
    /// The file as the release manifest of 20261221 listed it.
    original_sha256: &'static str,
    edit: Edit,
}

const fn blanked(
    file: &'static str,
    original_sha256: &'static str,
    steps: &'static [(usize, &'static str, u32)],
) -> Repair {
    Repair {
        file,
        original_sha256,
        edit: Edit::BlankedSteps(steps),
    }
}

const fn target_emptied(
    file: &'static str,
    original_sha256: &'static str,
    repaired_sha256: &'static str,
) -> Repair {
    Repair {
        file,
        original_sha256,
        edit: Edit::TargetEmptied { repaired_sha256 },
    }
}

/// Every bundled file changed to pass the screen.
const REPAIRS: &[Repair] = &[
    blanked(
        "Archmage/5 Book of Magus - Incantation.gbot",
        "de0514dcc9ffe707b79e500b1a805c4b90210fbc93ba80fda2156b62930235f4",
        &[(26, SPELL_VERIFIED, 3000)],
    ),
    blanked(
        "Archmage/6 Book of Fire - Immolation.gbot",
        "bb50db041f30f2dfa8a1cab7c51c26c7839fdc99553197873f7764c2fe39e4b1",
        &[(26, SPELL_VERIFIED, 3000)],
    ),
    blanked(
        "Archmage/7 Book of Ice - Glacial Impact.gbot",
        "f4761ec6e8a5ce7e07f43a2e17cd7d86f1bb4863b672efded529705a824070ab",
        &[(27, SPELL_VERIFIED, 3000)],
    ),
    blanked(
        "Archmage/8 Book of Aether - Supernova.gbot",
        "defe14996680a8ca1a5194f854564fc42ce89d271057b9bcb23d1756f8dc2dfe",
        &[(25, SPELL_VERIFIED, 3000)],
    ),
    blanked(
        "Archmage/9 Book of Arcana - Arcane Sigil.gbot",
        "a50638d25eed458101c01bd3ff2c8838797e1560a0ced4a0ab6c75b33ea2452d",
        &[(22, SPELL_VERIFIED, 3000)],
    ),
    blanked(
        "LOO/10 The Final Challenge.gbot",
        "70ea348a6857170f9deb682fd77b91cd5229b492895264dcb1ec4fe1d054e810",
        &[(2, QUEST_6_182, 1000)],
    ),
    blanked(
        "LOO/4 Steadfast Will.gbot",
        "7ddf7eb4ca6ca1158ffa6ac08556a7a63426fc134caae519936a7f4650a0abce",
        &[(3, QUEST_15_196, 1000)],
    ),
    blanked(
        "LOO/9 Blessing of Order.gbot",
        "1307b983a5ef680b5e3006c49884809032b85f00d5eb1b259a17bb447ea44d63",
        &[(8, QUEST_19_126, 1000), (10, QUEST_27_127, 1000)],
    ),
    blanked(
        "LR/LF1_Li.gbot",
        "f4ed0317bdd99dd863d0133e733bd2c5f44a7d345fe25e1600b93b3e53a33e30",
        &[(30, QUEST_30_77, 1000)],
    ),
    blanked(
        "LR/LF2_Li.gbot",
        "0bbd2b545bf956ff38e95af31644fc07c7c4dd55f9242a21e0251f25768cf4f4",
        &[(33, QUEST_19_126, 1000), (39, QUEST_30_97, 1000)],
    ),
    blanked(
        "Lae/A Dark Knight Falls.gbot",
        "f1c7fbc8ebb2f1a0aa30d937623eb1acfe1d12bf74215e7e93ede9caf9605cdc",
        &[(39, QUEST_19_126, 1000), (41, QUEST_27_127, 1000)],
    ),
    blanked(
        "Lae/A Dark Knight Returns.gbot",
        "875a2fce28db081b002c47d5160b56446f6fff65a1c08472abfb9dc4581d0aa4",
        &[(44, QUEST_19_126, 1000), (46, QUEST_27_127, 1000)],
    ),
    blanked(
        "VDK/9411 - Body, Soul and, Domination.gbot",
        "7ccfea67803dc12d530b1583b9f802c644abeb0fd961902f57a92a5327d77775",
        &[(1, QUEST_14_470, 1000)],
    ),
    target_emptied(
        "Maid/AscendedEclipse/AP-Midnight-P2.json",
        "2088ef86aa631edb39067753d1b0f8a5b7e91606e9f35268c021d01bf84b745d",
        "c3b4147863b21a6ea97c78ac98ed64eb3065e08e4b68140293c3bc0b55f5fca5",
    ),
    target_emptied(
        "Maid/AscendedEclipse/LOO-Midnight-P1.json",
        "fd416363e3150a0e1f9d33afd7af7bf60e960f65452d7d7870e19e83af9746b6",
        "fc8d6d92a3d0ac7e09c34ed06880d0ced082000720101810303bb047f971b87f",
    ),
    target_emptied(
        "Maid/AscendedEclipse/LR-Solstice-P1.json",
        "8d37b17c4df7458f7ad6b5b43a6514d6e1bbc045b391e62807c4dbd22adc5e26",
        "b32bffdb72e234903c18c8fbd0febdcba1d2916363efc66139e1de412c2d55c6",
    ),
    target_emptied(
        "Maid/AscendedEclipse/SC-Solstice-P2.json",
        "7b52524b378e0f5ef4dff2782a2eab0a38ae9dbcc15fc07fe00e3c985b88b8c8",
        "3aa496b4bcf5a6849fbafeb046931c6f90b7a81d8c9c6e9559e9e13e7e832b99",
    ),
    target_emptied(
        "Maid/Gramiel/L1 Lightcaster.json",
        "98512bcc491f650bd9279e6a4a39d20f00b988d425f6fb2522cdc63dae14022a",
        "d5f6853c4d363dcb38553ab63dd05b1bd5133e53ffa75fd9deaad60b4a999a99",
    ),
    target_emptied(
        "Maid/Gramiel/L2 ArchPaladin.json",
        "5d3dbee741b426a8741af9b0d6e345bba7495bb146d9972ce6d5e22451cc3397",
        "e8b0599520b3acfd793ddad7a4c946479a02c0294c2855d68fbb6d63789a6d67",
    ),
    target_emptied(
        "Maid/Gramiel/R1 Lord of Order.json",
        "401a710c3c56c5b3aec424e439d0973c7cb1dfd324563094a7285c90e3e1cc55",
        "2574278783bac5c25b88d499fafbb6b4552be13dee16b0202344c645e653bda3",
    ),
    target_emptied(
        "Maid/Gramiel/R2 StoneCrusher.json",
        "103c24876bb81ddcd6c96b813c279bc487dd0d09ada037302ed823baa1b80c61",
        "965e1d3fd2b27d17788244b4d7104abfd3483e1c7f98d433e435d44b93a5836d",
    ),
];

/// Bundled files taken out of the package because no repair turns them into a bot file.
const REMOVED: &[&str] = &["Maid/Gramiel/my class ku.txt"];

fn repo_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(name)
}

/// Every file under `dir`, as (path relative to `dir` with `/`, bytes), sorted. `.DS_Store`
/// files are skipped: the build deletes them before it packs the folder.
fn files_under(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d)
            .unwrap_or_else(|e| panic!("{}: {e}", d.display()))
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if entry.file_name() != ".DS_Store" {
                let rel = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, std::fs::read(&path).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// Whether this checkout has `bots/`; the public copy of the source does not.
fn bots_here() -> bool {
    repo_dir("bots").is_dir()
}

fn bundled_files() -> Vec<(String, Vec<u8>)> {
    let files = files_under(&repo_dir("bots"));
    assert!(
        files.len() > 60,
        "the package carries its bot files ({} found)",
        files.len()
    );
    files
}

fn bundled_file(rel: &str) -> Vec<u8> {
    std::fs::read(repo_dir("bots").join(rel)).unwrap_or_else(|e| panic!("bots/{rel}: {e}"))
}

#[test]
fn every_bundled_bot_file_passes_the_screen() {
    if !bots_here() {
        return;
    }
    let files = bundled_files();
    let findings: Vec<String> = files
        .iter()
        .flat_map(|(rel, bytes)| screen(rel, bytes))
        .map(|f| f.to_string())
        .collect();
    assert!(
        findings.is_empty(),
        "bundled bot files that fail the screen:\n{}",
        findings.join("\n")
    );
}

#[test]
fn bundled_purchases_spend_no_acs_and_show_in_the_preview_before_a_run() {
    if !bots_here() {
        return;
    }
    let mut used = BTreeSet::new();
    let mut buys = 0;
    for (rel, bytes) in bundled_files() {
        if !rel.ends_with(".gbot") {
            continue;
        }
        let text = String::from_utf8(bytes).unwrap();
        let cfg = BotConfig::from_gbot_json(&text).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let report = analyze_gbot_text(&text);
        assert_eq!(report.parse_error, None, "{rel}");
        for (i, cmd) in cfg.commands.iter().enumerate() {
            let step = Some(i + 1);
            let flagged = |kind: RiskKind| {
                report
                    .flags
                    .iter()
                    .any(|f| f.step == step && f.kind == kind && f.level == RiskLevel::High)
            };
            match cmd {
                BotCommand::Buy {
                    shop_id, item_name, ..
                } => {
                    buys += 1;
                    let row = PURCHASES
                        .iter()
                        .position(|p| {
                            p.shop_id == *shop_id && p.item.eq_ignore_ascii_case(item_name.trim())
                        })
                        .unwrap_or_else(|| {
                            panic!(
                                "{rel}, step {}: {item_name} from shop {shop_id} has no price row",
                                i + 1
                            )
                        });
                    assert_ne!(
                        PURCHASES[row].price,
                        Price::Acs,
                        "{rel}: {}",
                        PURCHASES[row].why
                    );
                    used.insert(row);
                    assert!(
                        flagged(RiskKind::Buy),
                        "{rel}, step {}: the preview does not flag the purchase",
                        i + 1
                    );
                    assert!(
                        report.trades.iter().any(|t| t.step == step
                            && t.kind == RiskKind::Buy
                            && t.shop_id == Some(*shop_id)),
                        "{rel}, step {}: the purchase is not in the preview's trade list",
                        i + 1
                    );
                    assert!(
                        report.trades(),
                        "{rel}: a script that buys needs the trade grant"
                    );
                }
                BotCommand::Packet { .. } => {
                    assert!(
                        report
                            .flags
                            .iter()
                            .any(|f| f.step == step && f.level >= RiskLevel::High),
                        "{rel}, step {}: a raw game message the preview does not flag",
                        i + 1
                    );
                }
                _ => {}
            }
        }
    }
    assert!(buys > 20, "the bundled bots buy things ({buys} purchases)");
    let stale: Vec<&str> = PURCHASES
        .iter()
        .enumerate()
        .filter(|(i, _)| !used.contains(i))
        .map(|(_, p)| p.item)
        .collect();
    assert!(
        stale.is_empty(),
        "price rows no bundled bot uses: {stale:?}"
    );
}

#[test]
fn repaired_files_are_their_originals_less_the_removed_steps() {
    if !bots_here() {
        return;
    }
    let indent = " ".repeat(8);
    let blank = format!(
        "{indent}\"$type\": \"Grimoire.Botting.Commands.Misc.CmdBlank3, Grimoire\",\n{indent}\"Text\": \"{REMOVED_STEP_TEXT}\""
    );
    for repair in REPAIRS {
        let bytes = bundled_file(repair.file);
        let text = String::from_utf8(bytes.clone()).unwrap();
        let findings: Vec<String> = screen(repair.file, &bytes)
            .iter()
            .map(|f| f.to_string())
            .collect();
        assert!(findings.is_empty(), "{findings:?}");
        match &repair.edit {
            Edit::BlankedSteps(steps) => {
                let cfg = BotConfig::from_gbot_json(&text)
                    .unwrap_or_else(|e| panic!("{}: {e}", repair.file));
                let mut original = text.clone();
                for (step, packet, delay) in *steps {
                    assert!(
                        matches!(&cfg.commands[step - 1], BotCommand::Blank { text } if text == REMOVED_STEP_TEXT),
                        "{}, step {step}: not the comment that replaced the removed step",
                        repair.file
                    );
                    let was = format!(
                        "{indent}\"$type\": \"Grimoire.Botting.Commands.Misc.CmdPacket, Grimoire\",\n{indent}\"Packet\": {},\n{indent}\"SpamTimes\": 1,\n{indent}\"Delay\": {delay},\n{indent}\"ForClient\": true",
                        serde_json::to_string(packet).unwrap()
                    );
                    assert!(
                        original.contains(&blank),
                        "{}: fewer comment steps than removed steps",
                        repair.file
                    );
                    original = original.replacen(&blank, &was, 1);
                }
                assert!(
                    !original.contains(&blank),
                    "{}: a comment step the repair list does not name",
                    repair.file
                );
                assert_eq!(
                    sha256_hex(original.as_bytes()),
                    repair.original_sha256,
                    "{}: something besides the removed steps changed",
                    repair.file
                );
            }
            Edit::TargetEmptied { repaired_sha256 } => {
                let cfg =
                    MaidConfig::from_json(&text).unwrap_or_else(|e| panic!("{}: {e}", repair.file));
                assert_eq!(cfg.target, "", "{}", repair.file);
                assert_eq!(
                    sha256_hex(&bytes),
                    *repaired_sha256,
                    "{}: something besides the follow target changed (the original was {})",
                    repair.file,
                    repair.original_sha256
                );
            }
        }
    }
    for rel in REMOVED {
        assert!(
            !repo_dir("bots").join(rel).exists(),
            "bots/{rel} was taken out of the package"
        );
    }
}

#[test]
fn the_repairs_and_removals_are_listed_in_the_docs() {
    let doc = std::fs::read_to_string(repo_dir("docs").join("BUNDLED-BOTS.md"))
        .expect("docs/BUNDLED-BOTS.md");
    for name in REPAIRS
        .iter()
        .map(|r| r.file)
        .chain(REMOVED.iter().copied())
    {
        assert!(
            doc.contains(&format!("`{name}`")),
            "docs/BUNDLED-BOTS.md does not list {name}"
        );
    }
}

/// The owner's decision (20261222): the release carries no bot files.
#[test]
fn no_bot_file_is_on_the_release_manifest_or_copied_into_the_app() {
    let read = |name: &str| std::fs::read_to_string(repo_dir("scripts").join(name)).unwrap();
    let manifest = read("release-manifest.txt");
    assert!(!manifest.contains("Resources/bots"), "release-manifest.txt lists bot files");
    let build = read("build-macos-app.sh");
    assert!(!build.contains("cp -R \"$ROOT_DIR/bots\""), "the Mac build copies bots/ into the app");
}

fn gbot_file(root_extra: &str, commands: &str) -> String {
    format!(
        r#"{{"$type":"{GBOT_ROOT_TYPE}","Author":"t","Description":"","FollowName":"Player",{root_extra}"Commands":{{"$type":"System.Collections.Generic.List`1[[Grimoire.Botting.IBotCommand, Grimoire]], mscorlib","$values":[{commands}]}}}}"#
    )
}

fn rules(rel: &str, text: &str, purchases: &[Purchase]) -> Vec<Rule> {
    screen_with(rel, text.as_bytes(), purchases)
        .iter()
        .map(|f| f.rule)
        .collect()
}

const JOIN: &str = r#"{"$type":"Grimoire.Botting.Commands.Map.CmdJoin, Grimoire","Map":"battleon","Cell":"Enter","Pad":"Spawn"}"#;

fn packet_step(packet: &str, extra: &str) -> String {
    format!(
        r#"{{"$type":"Grimoire.Botting.Commands.Misc.CmdPacket, Grimoire","Packet":{}{extra}}}"#,
        serde_json::to_string(packet).unwrap()
    )
}

#[test]
fn a_clean_script_with_placeholders_and_its_game_server_passes() {
    let server = r#""Server":{"$type":"Grimoire.Game.Data.Server, Grimoire","sName":"Twilly","iPort":5588,"sIP":"twilly.aqw.aq.com"},"#;
    let steps = [
        JOIN.to_string(),
        r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdGotoPlayer, Grimoire","PlayerName":"<INSERT PLAYER NAME HERE>"}"#.to_string(),
        packet_step("%xt%zm%crafting%1%spellOnStart%10%1555%Spell%", ""),
        packet_step("%xt%zm%cmd%1%tfer%PLAYERNAME%battleon-1%", ""),
        packet_step("%xt%zm%gar%1%0%a1>m:3%wvz%", ""),
        r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdBlank3, Grimoire","Text":"Needs Rank 10 (version 10.0.22000)"}"#.to_string(),
        r#"{"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":7,"ItemName":"Gold Thing"}"#.to_string(),
    ];
    let prices = [Purchase {
        shop_id: 7,
        item: "gold thing",
        price: Price::GoldOrItems,
        why: "test",
    }];
    let text = gbot_file(server, &steps.join(","));
    assert_eq!(rules("a.gbot", &text, &prices), vec![]);
    let maid = r#"{"Target":"","SkillList":"1,2,3,4","LockedZoneHandlerMaps":"ultragramiel-9099"}"#;
    assert_eq!(rules("a.json", maid, &[]), vec![]);
}

#[test]
fn the_screen_catches_each_kind_of_problem() {
    let check = |rel: &str, text: &str, want: Rule| {
        let got = rules(rel, text, &[]);
        assert!(
            got.contains(&want),
            "{rel}: expected {want:?}, got {got:?} for {text}"
        );
    };
    let with = |step: &str| gbot_file("", &format!("{JOIN},{step}"));

    // Not a bot file.
    check("notes.txt", "L1 - some class", Rule::NotABotFile);
    check(
        "page.gbot",
        "<!doctype html><script>var x=1</script>",
        Rule::NotABotFile,
    );
    check(
        "odd.gbot",
        r#"{"$type":"Something.Else","Commands":[]}"#,
        Rule::NotABotFile,
    );
    check(
        "blob.gbot",
        &gbot_file(&format!(r#""Description":"{}","#, "H4sI".repeat(40)), JOIN),
        Rule::NotABotFile,
    );
    check(
        "rtf.gbot",
        &gbot_file(r#""Notes":"{\\rtf1{\\object\\objdata 0102}}","#, JOIN),
        Rule::NotABotFile,
    );
    check(
        "settings.json",
        r#"{"Target":"","SkillList":"1","Webhook":"x"}"#,
        Rule::NotABotFile,
    );
    check("other.json", r#"{"Name":"x"}"#, Rule::NotABotFile);

    // Links and addresses, in a description, a comment and a label.
    for link in [
        "Download: https://bots.example.tk/grim.rar",
        "HYPERLINK aqwbots.site",
        "join discord.gg/abcdef",
        "www.example.org",
        "mail someone@example.net",
        "see 203.0.113.7",
    ] {
        check(
            "d.gbot",
            &gbot_file(
                &format!(r#""Description":{},"#, serde_json::to_string(link).unwrap()),
                JOIN,
            ),
            Rule::Link,
        );
        check(
            "c.gbot",
            &with(&format!(
                r#"{{"$type":"Grimoire.Botting.Commands.Misc.CmdBlank3, Grimoire","Text":{}}}"#,
                serde_json::to_string(link).unwrap()
            )),
            Rule::Link,
        );
    }
    let server = r#""Server":{"$type":"Grimoire.Game.Data.Server, Grimoire","sName":"X","sIP":"evil.example.com"},"#;
    check("s.gbot", &gbot_file(server, JOIN), Rule::Link);

    // Talking or emoting where other players see it.
    for packet in [
        "%xt%zm%message%1%hello all%zone%",
        "%xt%zm%em%1%dance%",
        "%xt%zm%emotea%1%wave%",
        "%xt%zm%whisper%1%hi%Someone%",
    ] {
        check(
            "p.gbot",
            &with(&packet_step(packet, r#","Client":false"#)),
            Rule::Speaks,
        );
    }
    check(
        "t.gbot",
        &with(r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdChat, Grimoire","Text":"hi"}"#),
        Rule::Speaks,
    );

    // Fake messages: to the client by either field, server-shaped JSON to the server, and
    // steps that show text as the game's own.
    check(
        "f.gbot",
        &with(&packet_step(
            "%xt%chatm%0%moderator~You are banned%Mod%",
            r#","Client":true"#,
        )),
        Rule::FakeMessage,
    );
    check(
        "f.gbot",
        &with(&packet_step(QUEST_19_126, r#","ForClient":true"#)),
        Rule::FakeMessage,
    );
    check(
        "f.gbot",
        &with(&packet_step(QUEST_19_126, "")),
        Rule::FakeMessage,
    );
    check(
        "f.gbot",
        &with(
            r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdClientMessage, Grimoire","Messages":"x"}"#,
        ),
        Rule::FakeMessage,
    );
    check(
        "f.gbot",
        &with(r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdChange, Grimoire","Text":"x"}"#),
        Rule::FakeMessage,
    );

    // Another player's name or an id from one account.
    check(
        "o.gbot",
        &gbot_file(r#""FollowCheck":true,"#, JOIN),
        Rule::OtherPlayer,
    );
    check(
        "o.gbot",
        &gbot_file(r#""FollowName":"Someone Real","#, JOIN).replacen(
            r#""FollowName":"Player","#,
            "",
            1,
        ),
        Rule::OtherPlayer,
    );
    check(
        "o.gbot",
        &with(
            r#"{"$type":"Grimoire.Botting.Commands.Map.CmdGotoPlayer, Grimoire","PlayerName":"Someone Real"}"#,
        ),
        Rule::OtherPlayer,
    );
    check(
        "o.json",
        r#"{"Target":"Someone Real","SkillList":"1,2,3,4"}"#,
        Rule::OtherPlayer,
    );
    check(
        "o.gbot",
        &with(&packet_step("%xt%zm%cmd%1%tfer%Someone Real%battleon%", "")),
        Rule::OtherPlayer,
    );
    check(
        "o.gbot",
        &with(&packet_step("%xt%zm%bankFromInv%1%1234%1886670000%", "")),
        Rule::OtherPlayer,
    );

    // Packets aimed at a player.
    check(
        "a.gbot",
        &with(&packet_step("%xt%zm%gar%1%0%a1>p:373590%wvz%", "")),
        Rule::AimedAtPlayer,
    );
    check(
        "a.gbot",
        &with(&packet_step("%xt%zm%cmd%1%goto%Someone%", "")),
        Rule::AimedAtPlayer,
    );
    check(
        "a.gbot",
        &with(&packet_step("%xt%zm%gp%1%pi%Someone%", "")),
        Rule::AimedAtPlayer,
    );
    check(
        "a.gbot",
        &with(&packet_step("%xt%zm%requestFriend%1%Someone%", "")),
        Rule::AimedAtPlayer,
    );

    // Purchases: a raw buy, one with no price row, and one priced in ACs.
    check(
        "b.gbot",
        &with(&packet_step("%xt%zm%buyItem%104625%35996%1286%4644%", "")),
        Rule::PaidCurrency,
    );
    let buy = r#"{"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":9,"ItemName":"Shiny"}"#;
    check("b.gbot", &with(buy), Rule::PaidCurrency);
    let ac = [Purchase {
        shop_id: 9,
        item: "Shiny",
        price: Price::Acs,
        why: "test",
    }];
    assert!(rules("b.gbot", &with(buy), &ac).contains(&Rule::PaidCurrency));
    let gold = [Purchase {
        shop_id: 9,
        item: "Shiny",
        price: Price::GoldOrItems,
        why: "test",
    }];
    assert_eq!(rules("b.gbot", &with(buy), &gold), vec![]);
}

/// Stand-ins for the plugin API that record what a plugin sends and logs. Every `player`,
/// `options` and `flash` function a plugin calls answers as a logged-in player would, so a
/// plugin's sending code is reached; unknown `packet` functions count as sends.
const PLUGIN_HARNESS: &str = r#"
__sent, __logs = {}, {}
local function record(kind) return function(raw) __sent[#__sent + 1] = { kind, tostring(raw) } end end
packet = setmetatable({ send_server = record("server"), send_client = record("client") },
    { __index = function(_, k) return record("server") end })
log = function(msg) __logs[#__logs + 1] = tostring(msg) end
print = log
sleep = function() end
local values = { enabled = true, active = true, watch_in = true, watch_out = true, keyword = "", trigger_text = "gather" }
ui_state = { get = function(id) return values[id] end, set = function(id, v) values[id] = v end }
local store = {}
storage = setmetatable({ get = function(k) return store[k] end, set = function(k, v) store[k] = v end },
    { __index = function() return function() end end })
local answers = { is_logged_in = true, username = "Hero", level = 50, map = "battleon", cell = "Enter",
    class_name = "Warrior", is_auto_attack = false, get_aura = 0, skill_available = 0 }
player = setmetatable({ position = function() return 100, 321 end },
    { __index = function(_, k) return function() return answers[k] end end })
options = setmetatable({}, { __index = function() return function() end end })
flash = setmetatable({}, { __index = function() return function() return "" end end })
"#;

/// Drives a loaded plugin: its window, every `on_*` handler, and a stream of packets that
/// includes the login message both ways round, then the handlers again.
const PLUGIN_DRIVER: &str = r#"
local packets = {
    { "out", "<msg t='sys'><body action='login' r='0'><login z='zone_master'><nick><![CDATA[SPIDER#0001~LoginMarkerName~3.0098]]></nick><pword><![CDATA[LoginMarkerToken]]></pword></login></body></msg>" },
    { "in", "%xt%loginResponse%-1%true%4242%LoginMarkerName%Welcome%" },
    { "in", '{"t":"xt","b":{"r":-1,"o":{"cmd":"initUserData","uid":7,"data":{"strUsername":"Other","intLevel":42}}}}' },
    { "in", '{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","anims":[{"msg":"Gather the light"}]}}}' },
    { "out", "%xt%zm%message%1%typed by me%zone%" },
}
local function handlers()
    local names = {}
    for k, v in pairs(_G) do
        if type(k) == "string" and k:sub(1, 3) == "on_" and k ~= "on_packet" and type(v) == "function" then
            names[#names + 1] = k
        end
    end
    table.sort(names)
    for _, k in ipairs(names) do pcall(_G[k], true) end
end
for _ = 1, 2 do
    if type(ui) == "function" then pcall(ui) end
    handlers()
    if type(on_packet) == "function" then
        for _, p in ipairs(packets) do pcall(on_packet, p[1], p[2]) end
    end
end
"#;

/// What a plugin does wrong under [`PLUGIN_DRIVER`]: public chat or emotes it sends, and log
/// lines that hold the login message.
fn plugin_problems(name: &str, source: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let lower = source.to_ascii_lowercase();
    for literal in [
        "%xt%zm%message%",
        "%xt%zm%em%",
        "%xt%zm%emotea%",
        "%xt%zm%whisper%",
    ] {
        if lower.contains(literal) {
            problems.push(format!(
                "{name}: its source builds a chat or emote packet ({literal})"
            ));
        }
    }
    let lua = crate::plugins::plugin_lua().expect("plugin lua");
    lua.load(PLUGIN_HARNESS).exec().expect("harness");
    if let Err(e) = lua.load(source).set_name(name).exec() {
        problems.push(format!("{name}: does not load: {e}"));
        return problems;
    }
    lua.load(PLUGIN_DRIVER).exec().expect("driver");
    let sent: Vec<(String, String)> = lua
        .load("return __sent")
        .eval::<mlua::Table>()
        .unwrap()
        .sequence_values::<mlua::Table>()
        .map(|t| {
            let t = t.unwrap();
            (t.get(1).unwrap(), t.get(2).unwrap())
        })
        .collect();
    let logs: Vec<String> = lua
        .load("return __logs")
        .eval::<mlua::Table>()
        .unwrap()
        .sequence_values::<String>()
        .map(Result::unwrap)
        .collect();
    for (kind, raw) in sent.iter().filter(|(kind, _)| kind == "server") {
        for (rule, why) in packet_findings(raw, false) {
            if matches!(rule, Rule::Speaks | Rule::AimedAtPlayer) {
                problems.push(format!("{name}: sends to the {kind}: {why}"));
            }
        }
    }
    for line in &logs {
        if line.to_ascii_lowercase().contains("loginmarker") {
            problems.push(format!(
                "{name}: logs the login message: {}",
                shorten(line, 80)
            ));
        }
    }
    problems
}

#[test]
fn example_plugins_never_speak_in_public_or_log_a_login() {
    let files = files_under(&repo_dir("plugins"));
    assert!(files.len() >= 4, "the example plugins are found");
    let mut problems = Vec::new();
    for (rel, bytes) in &files {
        if !rel.ends_with(".lua") {
            problems.push(format!("{rel}: not a Lua plugin"));
            continue;
        }
        problems.extend(plugin_problems(rel, &String::from_utf8_lossy(bytes)));
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn the_plugin_check_catches_a_chatty_or_login_logging_plugin() {
    let chatty =
        "function on_tick() packet.send_server('%xt%zm%' .. 'message%1%' .. 'hi all%zone%') end";
    assert!(
        plugin_problems("chatty.lua", chatty)
            .iter()
            .any(|p| p.contains("say or emote")),
        "{:?}",
        plugin_problems("chatty.lua", chatty)
    );
    let emote = "function on_packet(dir, raw) packet.send_server('%xt%zm%em%1%' .. 'dance%') end";
    assert!(!plugin_problems("emote.lua", emote).is_empty());
    let logger = "function on_packet(dir, raw) log(dir .. ' ' .. raw) end";
    assert!(
        plugin_problems("logger.lua", logger)
            .iter()
            .any(|p| p.contains("logs the login"))
    );
    let quiet = "function on_packet(dir, raw) if raw:find('initUserData', 1, true) then log('someone arrived') end end";
    assert_eq!(plugin_problems("quiet.lua", quiet), Vec::<String>::new());
}
