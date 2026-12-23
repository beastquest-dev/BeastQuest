//! Cuts credentials out of text before it leaves the app through the control server (logs,
//! packets): the game's `<pword>` login field, any value in JSON or `key=value` text whose key
//! looks secret ([`is_secret_name`]), any email address, and any Discord webhook address, which
//! works like a password. Game objects read through `flash.call` go through `scrub_game_value`,
//! which empties the account email and any password field (owner's rule, 20261220: no control
//! read returns the account email or password, under any role).
//! The packets a Lua plugin watches go through the narrower `cut_credential_fields`, which cuts
//! only the login field, credential fields and webhook addresses and leaves every other byte as
//! the game sent it.
//!
//! Every scan here goes forward once, so the work grows with the length of the text however
//! often a pattern repeats in it. A value whose end is missing is cut to the end of the text.

use serde_json::Value;
use std::borrow::Cow;

const MARK: &str = "[redacted]";
const ADDRESS: &str = "[address]";
/// A key holding any of these (any case) is a secret: `strToken`, `accessToken`, `sessionKey`,
/// `clientSecret`, `strEmail` and so on. `pass` and `auth` have their own rule.
const SECRET_PARTS: [&str; 11] = [
    "pword", "pwd", "token", "secret", "session", "email", "cookie", "credential", "apikey", "api_key", "api-key",
];
/// Other words that, found in text, mean it may hold a secret worth scanning for. `\u` is there
/// because JSON may spell any letter of a key that way.
const MORE_TRIGGERS: [&str; 5] = ["pass", "auth", "@", "webhooks", "\\u"];
/// How deep JSON inside a JSON string inside a JSON string is followed.
const QUOTE_LEVELS: usize = 8;

/// Whether a field, key or path segment names a credential, the login session or the account
/// email. The one rule for every filter in the control server and the plugins.
pub fn is_secret_name(name: &str) -> bool {
    is_secret_key_bytes(name.as_bytes())
}

/// Holds one of [`SECRET_PARTS`]; or `pass`, except in `passive` (the game's passive skills); or
/// `auth`, except in `author` (but `authorization` counts).
fn is_secret_key_bytes(key: &[u8]) -> bool {
    let at = |i: usize, word: &[u8]| key.get(i..i + word.len()).is_some_and(|s| s.eq_ignore_ascii_case(word));
    (0..key.len()).any(|i| {
        SECRET_PARTS.iter().any(|part| at(i, part.as_bytes()))
            || (at(i, b"pass") && !at(i, b"passive"))
            || (at(i, b"auth") && (!at(i, b"author") || at(i, b"authoriz") || at(i, b"authoris")))
    })
}

fn is_key_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')
}

fn starts_with_ignore_case(bytes: &[u8], at: usize, word: &[u8]) -> bool {
    bytes.get(at..at + word.len()).is_some_and(|s| s.eq_ignore_ascii_case(word))
}

/// The first `word` (any case) at or after `from`.
fn find_ignore_case(bytes: &[u8], word: &[u8], from: usize) -> Option<usize> {
    let first = word[0].to_ascii_lowercase();
    (from..(bytes.len() + 1).saturating_sub(word.len()))
        .find(|&i| bytes[i].to_ascii_lowercase() == first && starts_with_ignore_case(bytes, i, word))
}

fn is_percent_hex(bytes: &[u8], at: usize) -> bool {
    bytes.get(at) == Some(&b'%') && bytes.get(at + 1..at + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit))
}

/// Runs one cutter; text it leaves alone is not copied.
fn apply<'a>(text: Cow<'a, str>, cut: impl Fn(&str) -> Option<String>) -> Cow<'a, str> {
    match cut(&text) {
        Some(cut) => Cow::Owned(cut),
        None => text,
    }
}

/// `text` with some ranges replaced, built front to back.
struct Cutter<'a> {
    text: &'a str,
    out: String,
    copied: usize,
}

impl<'a> Cutter<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, out: String::new(), copied: 0 }
    }

    fn replace(&mut self, start: usize, end: usize, with: &str) {
        self.out.push_str(&self.text[self.copied..start]);
        self.out.push_str(with);
        self.copied = end;
    }

    /// None when nothing was replaced.
    fn finish(mut self) -> Option<String> {
        if self.copied == 0 && self.out.is_empty() {
            return None;
        }
        self.out.push_str(&self.text[self.copied..]);
        Some(self.out)
    }
}

/// What a Lua plugin's packet hook gets (`plugins::PluginManager`): the packet with its
/// credentials cut and nothing else changed. Three shapes are cut: the login message's
/// `<pword>` element; the text, object or list value of a JSON field whose key names a
/// credential or the email (`strToken`, `strPassword`, `strEmail`; the rule is
/// [`is_secret_name`]); and a Discord webhook address. Free text (chat that holds an address or
/// a word such as "pass", text shaped like `key=value`) and numbers (`sessionTime`) stay as the
/// game sent them. A packet with none of these comes back borrowed, so the network path pays no
/// allocation for it.
///
/// Which inbound messages carry a credential is unconfirmed against the live game: the
/// `<pword>` element is what the client sends at login, and `strEmail` is the field
/// `world.myAvatar.objData` holds. [`SECRET_PARTS`] is the one place to correct the key rule.
pub fn cut_credential_fields(text: &str) -> Cow<'_, str> {
    let text = apply(Cow::Borrowed(text), rebuild_login_answer);
    let text = apply(text, cut_pword_element);
    let text = apply(text, cut_webhook_addresses);
    apply(text, |t| cut_json_values(t, false))
}

/// Returns `text` with credential values, email addresses and webhook addresses replaced.
pub fn redact(text: &str) -> Cow<'_, str> {
    if let Some(rebuilt) = rebuild_login_answer(text) {
        // It holds only what was put in it, and going round again would never end.
        return Cow::Owned(rebuilt);
    }
    let lower = text.to_ascii_lowercase();
    if !SECRET_PARTS.iter().chain(&MORE_TRIGGERS).any(|k| lower.contains(k)) {
        return Cow::Borrowed(text);
    }
    let out = apply(Cow::Borrowed(text), cut_pword_element);
    let out = apply(out, cut_webhook_addresses);
    let out = apply(out, |t| cut_json_values(t, true));
    let out = apply(out, cut_key_values);
    apply(out, cut_email_addresses)
}

/// The longest outside text one field of an event carries.
const MAX_FIELD_CHARS: usize = 128;

/// One name from the game (an item, a monster, a map) for an event: redacted, then cut to
/// [`MAX_FIELD_CHARS`].
pub fn field(text: &str) -> String {
    redact(text).chars().take(MAX_FIELD_CHARS).collect()
}

/// The server's messages about the login itself. Their fields have no names, so nothing in them
/// tells a token from a number: only what is listed in [`rebuild_login_answer`] is passed on.
const LOGIN_ANSWERS: [&str; 2] = ["loginResponse", "logoutWarning"];

fn login_answer_name(name: &str) -> Option<&'static str> {
    LOGIN_ANSWERS.into_iter().find(|k| k.eq_ignore_ascii_case(name.trim()))
}

fn yes_or_no(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().filter(|n| matches!(n, 0 | 1)).map(|n| n == 1),
        Value::String(s) if s == "1" || s.eq_ignore_ascii_case("true") => Some(true),
        Value::String(s) if s == "0" || s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

/// Builds a login answer again from its name and its yes or no, leaving out every other field.
/// `None` when `text` holds no such message. The `%xt%` form is found anywhere in the text (a
/// log line may quote it) and everything after it goes; the JSON form is the whole text.
fn rebuild_login_answer(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(at) = find_ignore_case(bytes, b"%xt%", from) {
        from = at + b"%xt%".len();
        let mut fields = text[from..].split('%');
        let Some(name) = fields.next().and_then(login_answer_name) else { continue };
        let said = fields.nth(1).and_then(|f| yes_or_no(&Value::from(f)));
        let said = said.map_or(MARK.to_string(), |b| b.to_string());
        return Some(format!("{}%xt%{name}%-1%{said}%", redact(&text[..at])));
    }
    if !text.trim_start().starts_with('{') {
        return None;
    }
    // An escaped letter would hide the name from a plain search.
    let named = LOGIN_ANSWERS.iter().any(|k| find_ignore_case(bytes, k.to_ascii_lowercase().as_bytes(), 0).is_some());
    if !named && !text.contains("\\u00") {
        return None;
    }
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        // It cannot be read, so it cannot be shown to be safe.
        return named.then(|| MARK.to_string());
    };
    let answer = root.get("b")?.get("o")?;
    let name = login_answer_name(answer.get("cmd")?.as_str()?)?;
    let mut kept = serde_json::Map::new();
    kept.insert("cmd".into(), Value::from(name));
    for key in ["bSuccess", "success"] {
        if let Some(b) = answer.get(key).and_then(yes_or_no) {
            kept.insert(key.into(), Value::from(b));
        }
    }
    Some(serde_json::json!({"t": "xt", "b": {"r": -1, "o": kept}}).to_string())
}

fn is_email_local(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'+' | b'-')
}

fn is_email_domain(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')
}

/// `name@host.tld` anywhere in text: the local part, `@` and domain become `[redacted]`.
fn cut_email_addresses(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut cut = Cutter::new(text);
    for (at, _) in text.match_indices('@') {
        if at < cut.copied {
            continue;
        }
        let mut start = at;
        while start > cut.copied && is_email_local(bytes[start - 1]) {
            start -= 1;
        }
        let mut end = at + 1;
        while end < bytes.len() && is_email_domain(bytes[end]) {
            end += 1;
        }
        let domain = text[at + 1..end].trim_end_matches(['.', '-']);
        let tld_ok = domain
            .rsplit_once('.')
            .is_some_and(|(host, tld)| !host.is_empty() && tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()));
        if start < at && tld_ok {
            cut.replace(start, at + 1 + domain.len(), MARK);
        }
    }
    cut.finish()
}

/// The body of `<pword>secret</pword>`, also as CDATA and with attributes in the tag.
fn cut_pword_element(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut cut = Cutter::new(text);
    let mut from = 0;
    while let Some(open) = find_ignore_case(bytes, b"<pword", from) {
        from = open + b"<pword".len();
        if !bytes.get(from).is_none_or(|c| c.is_ascii_whitespace() || matches!(c, b'>' | b'/')) {
            continue;
        }
        let Some(tag_end) = bytes[from..].iter().position(|&c| c == b'>').map(|n| from + n) else {
            cut.replace(from, bytes.len(), MARK);
            break;
        };
        from = tag_end + 1;
        if bytes[tag_end - 1] == b'/' {
            continue;
        }
        let end = pword_end(bytes, from);
        if end > from {
            cut.replace(from, end, MARK);
        }
        from = end;
    }
    cut.finish()
}

/// Where the closing tag of a `<pword>` body starts, or the end of the text without one. A
/// closing tag inside CDATA is part of the password.
fn pword_end(bytes: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < bytes.len() {
        if starts_with_ignore_case(bytes, i, b"<![CDATA[") {
            match bytes[i..].windows(3).position(|w| w == b"]]>") {
                Some(n) => i += n + 3,
                None => return bytes.len(),
            }
        } else if starts_with_ignore_case(bytes, i, b"</pword") {
            return i;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// The length of a path separator at `at`: `/`, `\/`, `\u002f` or a percent-encoded one.
fn separator_len(bytes: &[u8], at: usize) -> usize {
    let mut i = at;
    while bytes.get(i) == Some(&b'\\') {
        i += 1;
    }
    if bytes.get(i) == Some(&b'/') {
        return i + 1 - at;
    }
    if i > at {
        return if starts_with_ignore_case(bytes, i, b"u002f") { i + 5 - at } else { 0 };
    }
    if bytes.get(i) != Some(&b'%') {
        return 0;
    }
    i += 1;
    while bytes.get(i..i + 2) == Some(b"25") {
        i += 2;
    }
    if starts_with_ignore_case(bytes, i, b"2f") { i + 2 - at } else { 0 }
}

/// A Discord webhook address, whole or cut short (`webhooks/` and a digit are enough), in plain,
/// JSON-escaped or percent-encoded form, becomes `[address]`.
fn cut_webhook_addresses(text: &str) -> Option<String> {
    const KEY: &[u8] = b"webhooks";
    let bytes = text.as_bytes();
    let mut cut = Cutter::new(text);
    let mut from = 0;
    while let Some(at) = find_ignore_case(bytes, KEY, from) {
        from = at + KEY.len();
        let separator = separator_len(bytes, from);
        if separator == 0 || !bytes.get(from + separator).is_some_and(u8::is_ascii_digit) {
            continue;
        }
        let mut start = at;
        while start > cut.copied {
            let c = bytes[start - 1];
            let part = c.is_ascii_alphanumeric()
                || matches!(c, b'.' | b'/' | b':' | b'\\' | b'_' | b'-' | b'@')
                || is_percent_hex(bytes, start - 1);
            if !part {
                break;
            }
            start -= 1;
        }
        let mut end = from + separator;
        while end < bytes.len() {
            let c = bytes[end];
            if c.is_ascii_alphanumeric() || b"_-./:?=&#~+@!".contains(&c) {
                end += 1;
            } else if is_percent_hex(bytes, end) {
                end += 3;
            } else if separator_len(bytes, end) > 0 {
                end += separator_len(bytes, end);
            } else if let Some((_, len)) = unicode_escape(bytes, end) {
                end += len;
            } else {
                break;
            }
        }
        cut.replace(start, end, ADDRESS);
        from = end;
    }
    cut.finish()
}

/// `\u0041` at `at` (any number of backslashes): its character and length.
fn unicode_escape(bytes: &[u8], at: usize) -> Option<(char, usize)> {
    let slashes = slashes_at(bytes, at);
    let hex = bytes.get(at + slashes + 1..at + slashes + 5)?;
    if slashes == 0 || bytes[at + slashes] != b'u' || !hex.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let code = u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
    Some((char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER), slashes + 5))
}

fn slashes_at(bytes: &[u8], at: usize) -> usize {
    bytes[at.min(bytes.len())..].iter().take_while(|&&c| c == b'\\').count()
}

/// How deeply a quote after `slashes` backslashes is nested: `"` is 0, `\"` is 1 (a string
/// inside a string), `\\\"` is 2. An even count is escaped backslashes and then a plain quote.
fn quote_level(slashes: usize) -> usize {
    (slashes.trailing_ones() as usize).min(QUOTE_LEVELS - 1)
}

/// The backslashes that belong to a quote of `level`.
fn quote_slashes(level: usize) -> usize {
    (1 << level) - 1
}

/// The next `quote` at or after `from` that is nested no deeper than `level`: where it starts
/// (with its backslashes) and its own level.
fn closing_quote(bytes: &[u8], from: usize, quote: u8, level: usize) -> Option<(usize, usize)> {
    let mut slashes = 0;
    for (i, &c) in bytes.iter().enumerate().skip(from) {
        if c == b'\\' {
            slashes += 1;
            continue;
        }
        if c == quote && quote_level(slashes) <= level {
            let found = quote_level(slashes);
            return Some((i - quote_slashes(found), found));
        }
        slashes = 0;
    }
    None
}

/// Skips JSON whitespace; inside a nested string that may be spelled `\n`, `\t` or `\r`.
fn skip_json_space(bytes: &[u8], mut at: usize, level: usize) -> usize {
    loop {
        match bytes.get(at) {
            Some(b' ' | b'\t' | b'\r' | b'\n') => at += 1,
            Some(b'\\') if level > 0 => {
                let slashes = slashes_at(bytes, at);
                if !matches!(bytes.get(at + slashes), Some(b'n' | b't' | b'r')) {
                    return at;
                }
                at += slashes + 1;
            }
            _ => return at,
        }
    }
}

/// Where the object or list that opens at `at` ends: past its own closing bracket, at the end of
/// the string it is nested in, or at the end of the text.
fn compound_end(bytes: &[u8], at: usize, level: usize) -> usize {
    let mut depth = 0usize;
    let mut i = at;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\\' => {
                let slashes = slashes_at(bytes, i);
                if bytes.get(i + slashes) != Some(&b'"') {
                    i += slashes.max(1);
                    continue;
                }
                let found = quote_level(slashes);
                if found < level {
                    return i + slashes - quote_slashes(found);
                }
                i += slashes + 1;
                if found == level {
                    match closing_quote(bytes, i, b'"', level) {
                        Some((end, l)) if l == level => i = end + quote_slashes(l) + 1,
                        Some((end, _)) => return end,
                        None => return bytes.len(),
                    }
                }
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// A key as JSON reads it: `\u0054oken` is `Token`. Only good for [`is_secret_key_bytes`].
fn is_secret_json_key(key: &[u8]) -> bool {
    if !key.contains(&b'\\') {
        return is_secret_key_bytes(key);
    }
    let mut plain = Vec::with_capacity(key.len());
    let mut i = 0;
    while i < key.len() {
        if let Some((c, len)) = unicode_escape(key, i) {
            plain.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            i += len;
            continue;
        }
        if key[i] != b'\\' {
            plain.push(key[i]);
        }
        i += 1;
    }
    is_secret_key_bytes(&plain)
}

/// The value of every JSON field whose key names a secret becomes `"[redacted]"`: a string, an
/// object or a list, and with `everything` also a bare value (a number) and fields of JSON that
/// is itself inside a JSON string.
fn cut_json_values(text: &str, everything: bool) -> Option<String> {
    let bytes = text.as_bytes();
    let mut cut = Cutter::new(text);
    // For each nesting level, the position after its last quote: where a key that closes next began.
    let mut last = [0usize; QUOTE_LEVELS];
    let mut slashes = 0;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if c == b'\\' {
            slashes += 1;
            continue;
        }
        let level = quote_level(std::mem::take(&mut slashes));
        if c != b'"' || (level > 0 && !everything) {
            continue;
        }
        let key = last[level]..(i - 1 - quote_slashes(level)).max(last[level]);
        last[level..].fill(i);
        let colon = skip_json_space(bytes, i, level);
        if bytes.get(colon) != Some(&b':') || !is_secret_json_key(&bytes[key]) {
            continue;
        }
        let start = skip_json_space(bytes, colon + 1, level);
        let quoted = start + slashes_at(bytes, start);
        let end = if bytes.get(quoted) == Some(&b'"') {
            if quote_level(quoted - start) < level {
                continue; // The string this field is nested in ends here.
            }
            match closing_quote(bytes, quoted + 1, b'"', level) {
                Some((end, l)) if l == level => end + quote_slashes(l) + 1,
                Some((end, _)) => end,
                None => bytes.len(),
            }
        } else if matches!(bytes.get(start), Some(b'{' | b'[')) {
            compound_end(bytes, start, level)
        } else if everything {
            bare_end(bytes, start, level)
        } else {
            continue;
        };
        if end > start {
            let quote = format!("{}\"", "\\".repeat(quote_slashes(level)));
            cut.replace(start, end, &format!("{quote}{MARK}{quote}"));
            last[level..].fill(end);
            i = end;
        }
    }
    cut.finish()
}

/// The end of a number, a word or anything else unquoted.
fn bare_end(bytes: &[u8], start: usize, level: usize) -> usize {
    let mut slashes = 0;
    for (i, &c) in bytes.iter().enumerate().skip(start) {
        match c {
            b',' | b'}' | b']' => return i,
            b'\\' => {
                slashes += 1;
                continue;
            }
            b'"' if quote_level(slashes) < level => return i - quote_slashes(quote_level(slashes)),
            _ => {}
        }
        slashes = 0;
    }
    bytes.len()
}

/// `password=secret`, `token: "secret"` and the like. A quoted value goes up to its closing
/// quote, any other up to the next `&`, `;`, `,` or space, and an `Authorization` or `Cookie`
/// header up to the end of its line.
fn cut_key_values(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    // `%` separates the fields of a game packet; anywhere else it is part of the value.
    let packet = bytes.first() == Some(&b'%');
    let mut cut = Cutter::new(text);
    let mut i = 0;
    while i < bytes.len() {
        let separator = match bytes[i] {
            b'=' | b':' => 1,
            b'%' if starts_with_ignore_case(bytes, i, b"%3d") || starts_with_ignore_case(bytes, i, b"%3a") => 3,
            _ => {
                i += 1;
                continue;
            }
        };
        let key = key_before(bytes, i, cut.copied);
        i += separator;
        if !is_secret_key_bytes(key) {
            continue;
        }
        let mut start = i;
        while matches!(bytes.get(start), Some(b' ' | b'\t' | b'=' | b':' | b'>')) {
            start += 1;
        }
        let quoted = start + slashes_at(bytes, start);
        if let Some(&quote @ (b'"' | b'\'')) = bytes.get(quoted) {
            let end = closing_quote(bytes, quoted + 1, quote, quote_level(quoted - start)).map_or(bytes.len(), |(end, _)| end);
            if end > quoted + 1 && &text[quoted + 1..end] != MARK {
                cut.replace(quoted + 1, end, MARK);
            }
            i = end.max(quoted + 1);
            if end < bytes.len() {
                i += slashes_at(bytes, end) + 1;
            }
            continue;
        }
        let holds = |word: &[u8]| find_ignore_case(key, word, 0).is_some();
        let end = if holds(b"authorization") || holds(b"cookie") {
            bytes[start..].iter().position(|c| matches!(c, b'\r' | b'\n')).map_or(bytes.len(), |n| start + n)
        } else {
            word_end(bytes, start, packet)
        };
        if end > start && &text[start..end] != MARK {
            cut.replace(start, end, MARK);
        }
        i = end.max(i);
    }
    cut.finish()
}

/// The key that ends right before a separator at `end`, without its closing quote or the spaces
/// after it. Never reaches back before `floor`.
fn key_before(bytes: &[u8], mut end: usize, floor: usize) -> &[u8] {
    while end > floor && matches!(bytes[end - 1], b' ' | b'\t') {
        end -= 1;
    }
    if end > floor && matches!(bytes[end - 1], b'"' | b'\'') {
        end -= 1;
        while end > floor && bytes[end - 1] == b'\\' {
            end -= 1;
        }
    }
    let mut start = end;
    while start > floor && is_key_char(bytes[start - 1]) {
        start -= 1;
    }
    &bytes[start..end]
}

/// The end of an unquoted value: a word, a whole object or list, or a word such as `Bearer`
/// together with the one after it.
fn word_end(bytes: &[u8], start: usize, packet: bool) -> usize {
    let word = |from: usize| {
        let mut j = from;
        while j < bytes.len() {
            match bytes[j] {
                b'&' | b';' | b',' => break,
                c if c.is_ascii_whitespace() => break,
                b'%' if packet && !is_percent_hex(bytes, j) => break,
                _ => j += 1,
            }
        }
        j
    };
    if matches!(bytes.get(start), Some(b'{' | b'[')) {
        return word(compound_end(bytes, start, 0));
    }
    let end = word(start);
    let scheme = [&b"bearer"[..], b"basic", b"digest", b"bot"].iter().any(|s| bytes[start..end].eq_ignore_ascii_case(s));
    if scheme && bytes.get(end) == Some(&b' ') { word(end + 1) } else { end }
}

/// A game value read through `flash.call` with the account email and password fields
/// emptied: JSON objects at any depth, or (not JSON) the text rules of `redact`.
pub fn scrub_game_value(text: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(mut v) if v.is_object() || v.is_array() => {
            scrub_json(&mut v);
            v.to_string()
        }
        _ => redact(text).into_owned(),
    }
}

/// [`scrub_game_value`] on a value that is already parsed.
pub fn scrub_json(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if is_secret_name(key) {
                    *value = serde_json::Value::String(String::new());
                } else {
                    scrub_json(value);
                }
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(scrub_json),
        serde_json::Value::String(s) => {
            let cut = apply(Cow::Borrowed(s.as_str()), cut_webhook_addresses);
            let cut = apply(cut, |t| cut_json_values(t, true));
            if let Cow::Owned(cut) = apply(cut, cut_email_addresses) {
                *s = cut;
            }
        }
        _ => {}
    }
}

/// Whether a game object path names the account email (read as an empty string, no game call).
pub fn is_email_path(path: &str) -> bool {
    path.split(['.', '[', ']', '"', '\''])
        .any(|seg| seg.to_ascii_lowercase().contains("email"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_cut_and_other_text_is_left_alone() {
        let login = "<msg t='sys'><body action='login' r='0'><login z='zone_master'><nick><![CDATA[SPIDER#0001~hero~3.0098]]></nick><pword><![CDATA[s3cr3t-token]]></pword></login></body></msg>";
        let r = redact(login);
        assert!(!r.contains("s3cr3t"), "{r}");
        assert!(r.contains("hero") && r.contains("<pword>[redacted]</pword>"), "{r}");

        let json = r#"{"user":"hero","password":"hunter2","Token" : "abc","n":1,"pass":12345}"#;
        let r = redact(json);
        assert!(!r.contains("hunter2") && !r.contains("abc") && !r.contains("12345"), "{r}");
        assert!(r.contains(r#""user":"hero""#), "{r}");

        let form = "user=hero&password=hunter2&x=1; token: zzz";
        let r = redact(form);
        assert!(!r.contains("hunter2") && !r.contains("zzz"), "{r}");
        assert!(r.contains("user=hero") && r.contains("x=1"), "{r}");

        let plain = "%xt%zm%moveToCell%1%Enter%Spawn%";
        assert!(matches!(redact(plain), Cow::Borrowed(_)));
        assert_eq!(redact("Passage to the town"), "Passage to the town");
    }

    /// A Discord webhook address works like a password: whoever has it can post there.
    #[test]
    fn a_webhook_address_is_cut_and_other_text_is_left_alone() {
        let hook = "https://discord.com/api/webhooks/123456789012345678/FAKEfake-0123456789";
        for text in [format!("posting to {hook} now"), format!(r#"{{"sUrl": "{hook}" }}"#), hook.to_uppercase()] {
            let r = redact(&text);
            assert!(!r.to_lowercase().contains("fakefake") && !r.contains("123456789012345678"), "{r}");
        }
        assert_eq!(redact(&format!("posting to {hook} now")), "posting to [address] now");
        assert!(matches!(redact("What webhooks are"), Cow::Borrowed(_)));
    }

    /// PLAUSIBLE item: secrets are found by the shape of their key and email addresses by
    /// their own shape, not by an exact list of key names.
    #[test]
    fn secrets_are_found_by_pattern() {
        let obj = r#"{"strToken":"t1","accessToken":"t2","authToken":"t3","sessionKey":"t4","clientSecret":"t5","Author":"Kept","strPass":"t6"}"#;
        let s = scrub_game_value(obj);
        for secret in ["t1", "t2", "t3", "t4", "t5", "t6"] {
            assert!(!s.contains(&format!("\"{secret}\"")), "{secret} in {s}");
        }
        assert!(s.contains("Kept"), "{s}");
        assert!(!scrub_game_value(r#"{"strUsername":"me@mail.com"}"#).contains("mail.com"));
        let r = redact(r#"{"strToken":"t1","sessionKey":"t4","n":1}"#);
        assert!(!r.contains("t1") && !r.contains("t4"), "{r}");
        let r = redact("[MultiLaunch] Logging in as owner.name+aq@example.co.uk now");
        assert!(!r.contains("example.co.uk") && !r.contains("owner.name"), "{r}");
        assert!(r.contains("Logging in as") && r.contains("now"), "{r}");
        let r = redact("%xt%zm%whisper%1%hi there%me@mail.com%");
        assert!(!r.contains("me@mail.com") && r.contains("%xt%zm%whisper%1%hi there%"), "{r}");
        assert_eq!(redact("Kill 5 monsters @ the docks"), "Kill 5 monsters @ the docks");
    }

    #[test]
    fn game_objects_never_carry_the_email_or_password() {
        let obj = r#"{"objData":{"strUsername":"hero","strEmail":"me@example.com","intLevel":50,"inner":[{"StrEmail":"x@y"}]},"strPassword":"p"}"#;
        let s = scrub_game_value(obj);
        assert!(!s.contains("example.com") && !s.contains("x@y") && !s.contains("\"p\""), "{s}");
        assert!(s.contains("hero") && s.contains("50"), "{s}");
        assert_eq!(scrub_game_value("plain"), "plain");
        assert!(is_email_path("world.myAvatar.objData.strEmail"));
        assert!(is_email_path("world.myAvatar[\"objData\"][\"strEmail\"]"));
        assert!(!is_email_path("world.myAvatar.objData.intLevel"));
        let packet = r#"{"strEmail":"me@example.com","n":1}"#;
        assert!(!redact(packet).contains("example.com"));
    }

    #[test]
    fn plugin_packets_lose_only_their_credential_fields() {
        // Nothing to cut: the packet comes back borrowed, with no copy made.
        for plain in [
            "%xt%zm%moveToCell%1%Enter%Spawn%",
            "%xt%chatm%0%zone~mail me@example.com, pass: 1234, token=abc%Hero%",
            r#"{"cmd":"sAct","passive":[{"nam":"Grit"}],"sessionTime":120,"Author":"x","note":"strToken"}"#,
            r#"{"msg":"a \"strToken\": \"x\" b"}"#,
            "Passage to the town",
            "",
        ] {
            assert!(matches!(cut_credential_fields(plain), Cow::Borrowed(_)), "{plain}");
        }
        let cut = cut_credential_fields(r#"{"STRTOKEN" : "a\"b","n":1,"oauth":"z","sMsg":"Ünïcode ok","strEmail":"me@x.io"}"#);
        assert_eq!(cut, r#"{"STRTOKEN" : "[redacted]","n":1,"oauth":"[redacted]","sMsg":"Ünïcode ok","strEmail":"[redacted]"}"#);
        let cut = cut_credential_fields("<PWORD>abc</PWORD> and {\"strPassword\":\"p\"}");
        assert_eq!(cut, "<PWORD>[redacted]</PWORD> and {\"strPassword\":\"[redacted]\"}");
        assert_eq!(cut_credential_fields(r#"{"strToken":"unterminated"#), r##"{"strToken":"[redacted]""##);
        // The key rule is the one `redact` uses, in any case.
        for key in ["strToken", "AUTHKEY", "x_session", "apiKey", "Password", "strEmail"] {
            assert_eq!(is_secret_key_bytes(key.as_bytes()), is_secret_name(&key.to_ascii_lowercase()), "{key}");
            assert!(is_secret_key_bytes(key.as_bytes()), "{key}");
        }
        for key in ["Author", "strUsername", "intLevel", "authorName"] {
            assert!(!is_secret_key_bytes(key.as_bytes()), "{key}");
        }
    }

    #[test]
    fn authorization_is_a_secret_and_author_is_not() {
        for key in ["Authorization", "authorization", "proxyAuthorisation", "coauthor_authKey"] {
            assert!(is_secret_name(key), "{key}");
        }
        for key in ["author", "Authors", "passive", "authorName"] {
            assert!(!is_secret_name(key), "{key}");
        }
        for text in [
            r#"{"Authorization":"Bearer abc123","n":1}"#,
            "Authorization: Bearer abc123\nnext",
            "proxy-authorization=Basic abc123",
            "auth: Bearer abc123 tail",
        ] {
            assert!(!redact(text).contains("abc123"), "{}", redact(text));
        }
        assert_eq!(redact("Authorization: Bearer abc123\nnext"), "Authorization: [redacted]\nnext");
        assert!(!cut_credential_fields(r#"{"Authorization":"abc123"}"#).contains("abc123"));
        assert!(!scrub_game_value(r#"{"authorization":"abc123"}"#).contains("abc123"));
    }

    #[test]
    fn a_plugin_packet_loses_a_webhook_address_in_any_spelling() {
        let packet = "%xt%chatm%0%zone~see https://discord.com/api/webhooks/123456/FAKE-tok_en ok%Hero%";
        assert_eq!(cut_credential_fields(packet), "%xt%chatm%0%zone~see [address] ok%Hero%");
        for spelled in [
            r"https:\/\/discord.com\/api\/webhooks\/123456\/FAKEtoken",
            "https%3A%2F%2Fdiscord.com%2Fapi%2Fwebhooks%2F123456%2FFAKEtoken",
            r"https:\u002f\u002fdiscord.com\u002fapi\u002fwebhooks\u002f123456\u002fFAKE\u0074oken",
            "HTTPS://DISCORD.COM/API/WEBHOOKS/123456/FAKETOKEN",
            "webhooks/123456/FAKEtoken",
        ] {
            let json = format!(r#"{{"sUrl":"{spelled}","n":1}}"#);
            assert_eq!(cut_credential_fields(&json), r#"{"sUrl":"[address]","n":1}"#);
            assert_eq!(redact(&json), r#"{"sUrl":"[address]","n":1}"#);
        }
        assert!(matches!(cut_credential_fields("the webhooks/ page, webhooks 12"), Cow::Borrowed(_)));
        assert!(!scrub_game_value(r#"{"a":["discord.com/api/webhooks/123456/FAKEtoken"]}"#).contains("FAKE"));
    }

    #[test]
    fn every_legal_spelling_of_a_json_credential_is_cut() {
        for json in [
            r#"{"str\u0054oken":"SECRET","n":1}"#,
            r#"{"strToken\u0020x":"SECRET","n":1}"#,
            "{\"strToken\"\t:\r\n\t\"SECRET\",\"n\":1}",
            r#"{"strToken":{"a":"}","b":["SECRET",{"c":"SECRET"}]},"n":1}"#,
            r#"{"my token!":["SECRET","x]"],"n":1}"#,
            r#"{"strToken":"a\\\"SECRET","n":1}"#,
        ] {
            let parsed: serde_json::Value = serde_json::from_str(json).unwrap();
            assert!(parsed["n"] == 1);
            for cut in [cut_credential_fields(json), redact(json)] {
                assert!(!cut.contains("SECRET"), "{cut}");
                let v: serde_json::Value = serde_json::from_str(&cut).unwrap_or_else(|e| panic!("{e}: {cut}"));
                assert_eq!(v["n"], 1, "{cut}");
            }
        }
        // JSON inside a JSON string, once and twice.
        let mut json = serde_json::json!({"strToken": "SECRET", "pass": 77123, "session": {"k": "SECRET"}, "n": 1}).to_string();
        for _ in 0..2 {
            json = serde_json::json!({ "data": json, "after": "kept" }).to_string();
            let cut = redact(&json);
            assert!(!cut.contains("SECRET") && !cut.contains("77123"), "{cut}");
            let v: serde_json::Value = serde_json::from_str(&cut).unwrap_or_else(|e| panic!("{e}: {cut}"));
            assert_eq!(v["after"], "kept", "{cut}");
        }
        // Cut off in the middle: nothing after the key is let through.
        for json in [r#"{"strToken":["SECRET","#, r#"{"strToken":{"a":"SECRET"#, r#"{\"strToken\":\"SECRET"#] {
            assert!(!redact(json).contains("SECRET"), "{}", redact(json));
        }
    }

    #[test]
    fn quoted_and_encoded_key_values_are_cut_whole() {
        for (text, want) in [
            (r#"login password="hunter 2" ok"#, r#"login password="[redacted]" ok"#),
            (r#"password = "hun\"ter" ok"#, r#"password = "[redacted]" ok"#),
            ("{'password': 'hunter 2', 'n': 1}", "{'password': '[redacted]', 'n': 1}"),
            ("user=hero&password=hun%26ter%202&x=1", "user=hero&password=[redacted]&x=1"),
            ("password=50%off&x=1", "password=[redacted]&x=1"),
            ("api-key: zzz end", "api-key: [redacted] end"),
            ("%xt%zm%password=hunter%Hero%", "%xt%zm%password=[redacted]%Hero%"),
            ("u%3Dhero%26password%3Dhunter2", "u%3Dhero%26password%3D[redacted]"),
        ] {
            assert_eq!(redact(text), want);
            assert_eq!(redact(want), want, "a second pass changes nothing");
        }
        assert!(!redact(r#"password="hunter"#).contains("hunter"));
    }

    #[test]
    fn a_login_field_is_cut_in_any_shape() {
        for text in [
            "<pword type='a'>SECRET</pword >",
            "<PWORD\n><![CDATA[SEC</pword>SECRET]]></PWORD>",
            "<pword>SECRET",
            "<pword SECRET",
        ] {
            assert!(!redact(text).contains("SEC"), "{}", redact(text));
            assert!(!cut_credential_fields(text).contains("SEC"));
        }
        assert_eq!(redact("<pword/><nick>hero</nick>"), "<pword/><nick>hero</nick>");
    }

    /// One packet must not cost more than its size: twice the text is about twice the work. The
    /// old scan copied the rest of the packet at every element, minutes of work for this input.
    #[test]
    fn long_hostile_text_is_cut_in_linear_time() {
        let started = std::time::Instant::now();
        for (unit, n) in [
            ("<pword>x</pword>", 200_000),
            ("<pword/>", 200_000),
            ("<pword><![CDATA[", 100_000),
            ("webhooks/1 ", 200_000),
            ("webhooks%25", 200_000),
            ("\"token\":", 200_000),
            ("\"token\":[", 200_000),
            ("\\\"token\\\":\\\"", 200_000),
            ("token= ", 200_000),
            ("\\", 2_000_000),
            ("pass@", 200_000),
        ] {
            let text = unit.repeat(n);
            redact(&text);
            cut_credential_fields(&text);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    }
}
