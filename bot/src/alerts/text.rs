//! Message text. Names of scripts, items and reasons come from scripts and the game, so they are
//! cleaned of identity first and then made plain: no mention, link or formatting survives.

use serde_json::json;

use crate::engine::run_record::Scrubber;

/// Discord's limit for a message.
const CONTENT_MAX: usize = 2000;
/// Hides link previews (Discord's SUPPRESS_EMBEDS).
const NO_PREVIEWS: u32 = 1 << 2;

/// Replaces anything shaped like a webhook address, whole or cut short, with `[address]`.
pub fn cut_webhooks(text: &str) -> String {
    const KEY: &str = "webhooks/";
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, _) in lower.match_indices(KEY) {
        let after = at + KEY.len();
        if at < copied || !text[after..].starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let start = text[copied..at].rfind(char::is_whitespace).map_or(copied, |i| {
            copied + i + text[copied + i..].chars().next().map_or(1, char::len_utf8)
        });
        let end = text[after..].find(char::is_whitespace).map_or(text.len(), |i| after + i);
        out.push_str(&text[copied..start]);
        out.push_str("[address]");
        copied = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// `text` with identity cut by `scrub`, safe to put in a message.
pub(super) fn plain(scrub: &Scrubber, text: &str, max: usize) -> String {
    escape(&cut_webhooks(&scrub.clean(text, max)))
}

pub(super) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' | '[' | ']' | '(' | ')' | '#') {
            out.push('\\');
        }
        out.push(c);
        // A zero-width space, so "@everyone" and "https://" are only words.
        if matches!(c, '@' | ':') {
            out.push('\u{200B}');
        }
    }
    out
}

pub(super) fn duration(secs: u64) -> String {
    match (secs / 3600, secs % 3600 / 60) {
        (0, 0) => format!("{secs} s"),
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// The request body. Every message, new or edited, goes through here: no mention can ping and no
/// link gets a preview.
pub(super) fn body(content: &str) -> Vec<u8> {
    let mut units = 0;
    let content: String = content
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= CONTENT_MAX
        })
        .collect();
    json!({
        "content": content,
        "allowed_mentions": { "parse": [] },
        "flags": NO_PREVIEWS,
    })
    .to_string()
    .into_bytes()
}
