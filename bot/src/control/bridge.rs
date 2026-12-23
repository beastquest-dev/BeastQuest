//! The rules every call into the game passes on the Rust side of the bridge.
//!
//! A tab's game is reached only through [`super::guard::GuardedHost`]: `Bot::set_host` wraps
//! every host in it and `Bot::flash()` hands out only the wrapped one. The app's own steps,
//! `.gbot` commands, Lua plugins and the control server (which the C# script helper talks to)
//! all call through it, so the rules here cover each of them once and none needs its own copy:
//!
//! - **The game password is never read back.** A reflection call (`getGameObject`, `isNull`,
//!   `callGameFunction`, `callGameFunction0`, `setGameObject`) on a path through the login
//!   form, the focused text field, the game's application domain or any name that holds a
//!   password, token or login is refused before it reaches the game. A reflection answer that
//!   still holds a password-like field has that field's text emptied. The app's login step
//!   only writes the form (`setGameObject mcLogin.ni.text` and `mcLogin.pi.text`, then
//!   `login`), which stays allowed; the typed account name (`mcLogin.ni.text`) may be read.
//! - **Server limits are never edited.** No write or call reaches the server list or the
//!   joined server's entry (`serialCmd`, `objServerInfo`), so a full server stays full.
//! - **The wallpaper is a picture.** `setLagKillerImage` is sent only a PNG, JPEG or GIF (by its
//!   first bytes) no larger than [`crate::options::MAX_WALLPAPER_BYTES`]. The host SWF checks
//!   the same bytes again before it loads them.
//!
//! Refusals name the call and the path, never a value.

use super::guard::BLOCKED_PREFIX;
use crate::host::FlashArg;
use crate::options::{MAX_WALLPAPER_BYTES, picture_kind};
use serde_json::Value;

/// The reflection bridge (`host/as3/grimoire/Caller.as`): calls whose first argument is a
/// dotted path from the game's root object.
const REFLECTION_CALLS: [&str; 5] = [
    "getGameObject",
    "setGameObject",
    "callGameFunction",
    "callGameFunction0",
    "isNull",
];

/// Reflection calls whose answer is whatever game value the path names.
const REFLECTION_READS: [&str; 3] = ["getGameObject", "callGameFunction", "callGameFunction0"];

/// Parts of a name that mark a password, a login token or the login form.
const CREDENTIAL_PARTS: [&str; 6] = ["password", "passwd", "pword", "pwd", "token", "login"];

/// Path segments that lead to a password field without naming it: `stage.focus` is whatever
/// text field the player is typing in (the password box while they type it), and the
/// application domain hands out the app's own classes, `grimoire.Root.Password` among them.
/// Which other names the live game uses for its login screen is unconfirmed against the live
/// game; this list is the one place to add one.
const LOGIN_ROUTES: [&str; 2] = ["focus", "applicationdomain"];

/// The app's login step fills the game's own form, then calls `login`
/// (`Bot::spawn_auto_login`, the Accounts window). Exact paths only.
const LOGIN_FORM_WRITES: [&str; 2] = ["mcLogin.ni.text", "mcLogin.pi.text"];

/// The typed account name, which the Accounts window's "Import from Form" copies.
/// The password box beside it is never read.
const LOGIN_NAME_READ: &str = "mcLogin.ni.text";

/// The game's server list and the entry of the server it joins, both as the server sent
/// them (count, capacity, online flag, chat mode, member-only, level). Read-only to callers.
const SERVER_LIST_OBJECTS: [&str; 2] = ["serialcmd", "objserverinfo"];

/// Package names of the app's own SWF code, which no game call may name.
const HOST_CODE_NAMES: [&str; 2] = ["grimoire", "grimlite"];

/// The longest path or name shown in a refusal; game paths are short.
const SHOWN_MAX: usize = 80;

/// Checks one call before it reaches the game. `Err` holds a refusal starting with
/// [`BLOCKED_PREFIX`].
pub fn check(name: &str, args: &[FlashArg]) -> Result<(), String> {
    if name == "setLagKillerImage" {
        return check_wallpaper(args);
    }
    if !REFLECTION_CALLS.contains(&name) {
        return Ok(());
    }
    let Some(path) = args.first().and_then(arg_text) else {
        return Ok(());
    };
    let path = path.trim();
    let allowed_login_step = match name {
        "setGameObject" => LOGIN_FORM_WRITES.contains(&path),
        "getGameObject" => path == LOGIN_NAME_READ,
        _ => false,
    };
    if !allowed_login_step && segments(path).any(|seg| is_credential_name(seg) || names_a_secret(seg) || is_one_of(seg, &LOGIN_ROUTES)) {
        return Err(format!(
            "{BLOCKED_PREFIX}{name} of `{}` was refused: the game's login form and password are never read",
            shown(path)
        ));
    }
    let writes = matches!(name, "setGameObject" | "callGameFunction" | "callGameFunction0");
    if writes && segments(path).any(|seg| is_one_of(seg, &SERVER_LIST_OBJECTS)) {
        return Err(format!(
            "{BLOCKED_PREFIX}{name} of `{}` was refused: the server list is what the server sent and is never changed",
            shown(path)
        ));
    }
    if name.starts_with("callGameFunction") {
        for arg in &args[1..] {
            if let Some(why) = call_arg_refusal(arg) {
                return Err(format!("{BLOCKED_PREFIX}{name} of `{}` was refused: {why}", shown(path)));
            }
        }
    }
    Ok(())
}

/// Passes a game answer back to the caller, with the text of any password-like field emptied
/// when the call was a reflection read. Answers without such a field are returned as they came.
pub fn filter_reply(name: &str, reply: String) -> String {
    if !REFLECTION_READS.contains(&name) || !mentions_secret_key(&reply) {
        return reply;
    }
    let Ok(mut value) = serde_json::from_str::<Value>(&reply) else {
        // The bridge answers JSON; anything else that names a password field is not passed on.
        return "null".to_string();
    };
    if empty_secret_fields(&mut value) {
        serde_json::to_string(&value).unwrap_or_else(|_| "null".to_string())
    } else {
        reply
    }
}

/// Whether an object key names a password or token. "passive" and "compass" are not.
pub fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ["password", "passwd", "pword", "pwd", "token"].iter().any(|p| lower.contains(p)) || ends_in_pass(key)
}

/// `pass` as a whole word at the end of a name: `pass`, `sPass`, `user_pass`, never `compass`.
fn ends_in_pass(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(before) = lower.strip_suffix("pass") else {
        return false;
    };
    before.is_empty() || before.ends_with('_') || name[before.len()..].starts_with('P')
}

fn is_credential_name(seg: &str) -> bool {
    let lower = seg.to_ascii_lowercase();
    CREDENTIAL_PARTS.iter().any(|p| lower.contains(p)) || ends_in_pass(seg)
}

/// A name the shared rule in [`redact`](super::redact) calls secret: a session key, an auth key,
/// a cookie. A direct read answers with the bare value, so nothing later could tell it was one.
/// Two words don't count on their own: `email`, which the control server and plugins answer
/// empty before a call is made, and `compass`, which only happens to contain "pass".
///
/// For paths only. A call's arguments hold map and item names, and those may use such words.
pub(super) fn names_a_secret(seg: &str) -> bool {
    let rest = seg.to_ascii_lowercase().replace("email", "/").replace("compass", "/");
    super::redact::is_secret_name(&rest)
}

/// Path segments as written. The bridge splits on `.`; brackets, quotes and spaces are split
/// too so `a["mcLogin"]` reads the same as `a.mcLogin`.
pub(super) fn segments(path: &str) -> impl Iterator<Item = &str> {
    path.split(|c: char| matches!(c, '.' | '[' | ']' | '"' | '\'') || c.is_whitespace())
        .filter(|s| !s.is_empty())
}

/// Whether a segment is one of `names` (lowercase), whatever its case.
fn is_one_of(seg: &str, names: &[&str]) -> bool {
    names.iter().any(|n| seg.eq_ignore_ascii_case(n))
}

/// Text the game receives for this argument, when it is text.
fn arg_text(arg: &FlashArg) -> Option<&str> {
    match arg {
        FlashArg::String(s) => Some(s),
        FlashArg::Json(Value::String(s)) => Some(s),
        _ => None,
    }
}

/// Why a `callGameFunction` argument is refused: it names the app's own code, or it is a
/// single name (no spaces) that names a credential, such as `getChildByName("mcLogin")`.
fn call_arg_refusal(arg: &FlashArg) -> Option<&'static str> {
    let mut texts: Vec<&str> = Vec::new();
    match arg {
        FlashArg::String(s) => texts.push(s),
        FlashArg::Json(v) => collect_strings(v, &mut texts),
        _ => {}
    }
    for text in texts {
        let lower = text.to_ascii_lowercase();
        if HOST_CODE_NAMES.iter().any(|n| lower.contains(n)) {
            return Some("an argument names the app's own code");
        }
        if !text.chars().any(char::is_whitespace) && segments(text).any(is_credential_name) {
            return Some("an argument names the game's login form or a password");
        }
    }
    None
}

fn collect_strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(items) => items.iter().for_each(|i| collect_strings(i, out)),
        Value::Object(map) => map.iter().for_each(|(k, i)| {
            out.push(k);
            collect_strings(i, out);
        }),
        _ => {}
    }
}

/// A quick look for a key that may name a secret, so ordinary answers are never parsed.
/// No copy of the answer is made: inventory answers run to many kilobytes on every poll.
fn mentions_secret_key(reply: &str) -> bool {
    let bytes = reply.as_bytes();
    ["pass", "pword", "pwd", "token"].iter().any(|p| {
        let p = p.as_bytes();
        bytes.windows(p.len()).any(|w| w.eq_ignore_ascii_case(p))
    })
}

/// Empties the text of every secret-looking field; returns whether anything changed.
/// Numbers and flags are left, so a password field never becomes a different type.
fn empty_secret_fields(v: &mut Value) -> bool {
    match v {
        Value::Object(map) => {
            let mut changed = false;
            for (key, item) in map.iter_mut() {
                if is_secret_key(key) {
                    changed |= empty_strings(item);
                } else {
                    changed |= empty_secret_fields(item);
                }
            }
            changed
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= empty_secret_fields(item);
            }
            changed
        }
        _ => false,
    }
}

fn empty_strings(v: &mut Value) -> bool {
    match v {
        Value::String(s) if !s.is_empty() => {
            s.clear();
            true
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                changed |= empty_strings(item);
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for item in map.values_mut() {
                changed |= empty_strings(item);
            }
            changed
        }
        _ => false,
    }
}

/// `setLagKillerImage` takes base64 text (empty clears the wallpaper). The text is read the
/// way the host SWF reads it (`Settings.decodeBase64`: characters outside the alphabet are
/// skipped, `=` ends it) and must be a PNG, JPEG or GIF no larger than the cap.
fn check_wallpaper(args: &[FlashArg]) -> Result<(), String> {
    let text = match args.first() {
        None | Some(FlashArg::Null) => return Ok(()),
        Some(arg) => arg_text(arg).ok_or_else(|| {
            format!("{BLOCKED_PREFIX}setLagKillerImage was refused: the wallpaper must be sent as base64 text")
        })?,
    };
    let (head, len) = decode_base64_head(text, 16);
    if len == 0 {
        // The SWF treats this as "no wallpaper".
        return Ok(());
    }
    if len > MAX_WALLPAPER_BYTES {
        return Err(format!(
            "{BLOCKED_PREFIX}setLagKillerImage was refused: the wallpaper is larger than {} MB",
            MAX_WALLPAPER_BYTES / (1024 * 1024)
        ));
    }
    if picture_kind(&head).is_none() {
        return Err(format!(
            "{BLOCKED_PREFIX}setLagKillerImage was refused: the wallpaper is not a PNG, JPEG or GIF picture"
        ));
    }
    Ok(())
}

/// The first `keep` decoded bytes and the decoded length, reading base64 exactly as the host
/// SWF does.
fn decode_base64_head(text: &str, keep: usize) -> (Vec<u8>, usize) {
    let mut head = Vec::with_capacity(keep);
    let (mut buf, mut bits, mut len) = (0u32, 0u32, 0usize);
    for b in text.bytes() {
        let val = match b {
            b'=' => break,
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if head.len() < keep {
                head.push(((buf >> bits) & 0xFF) as u8);
            }
            len += 1;
            buf &= (1 << bits) - 1;
        }
    }
    (head, len)
}

/// A path or name as a refusal shows it: one line, at most [`SHOWN_MAX`] characters.
fn shown(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(SHOWN_MAX)
        .collect();
    if text.chars().count() > SHOWN_MAX {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
