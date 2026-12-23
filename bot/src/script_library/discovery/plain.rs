//! Plain names for the lists: a readable title and one line on what a script does. Display only;
//! the file, its index row and every approval stay as they are.
use super::super::item_index::plain_name;
use super::metadata::{clean_description, words};
use super::*;

/// Longest "what it does" line, in characters.
const WHAT_CHARS: usize = 110;
const TITLE_CHARS: usize = 150;

/// Folders in the C# collection kept for script writers.
pub(super) fn is_developer_file(e: &IndexEntry) -> bool {
    let path = e.original_path.replace('\\', "/").to_ascii_lowercase();
    e.format == ScriptFormat::SkuaCs
        && (path.starts_with("templates/") || path.starts_with("tools/fordevelopers/"))
}

pub(super) fn file_name(e: &IndexEntry) -> &str {
    e.original_path
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&e.path)
}

/// The file name without its extension.
fn stem(e: &IndexEntry) -> &str {
    let name = file_name(e);
    name.rsplit_once('.')
        .map_or(name, |(s, _)| if s.is_empty() { name } else { s })
}

/// The author's own name for a script, else its file name split into words.
pub(super) fn title(e: &IndexEntry) -> String {
    let given = plain_name(&e.title, TITLE_CHARS);
    let from_file = given.is_empty()
        || given.eq_ignore_ascii_case("null")
        || given == plain_name(&stem(e).replace('_', " "), TITLE_CHARS);
    let raw = if !from_file || e.format == ScriptFormat::Chain {
        given
    } else {
        // A leading 0 or 03 only sorts files in a folder.
        let name = stem(e);
        let rest = name.trim_start_matches(|c: char| c.is_ascii_digit());
        let name = if name.starts_with('0') && rest.starts_with(char::is_uppercase) {
            rest
        } else {
            name
        };
        split_words(&without_client(name))
    };
    let shown = plain_name(&without_client(&raw), TITLE_CHARS);
    if !shown.is_empty() {
        return shown;
    }
    let fallback = plain_name(stem(e), TITLE_CHARS);
    if fallback.is_empty() {
        "Untitled".into()
    } else {
        fallback
    }
}

/// Drops the names of other clients that authors put in file names ("[GrimLite]", "GrimLiteRev").
fn without_client(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if !["grimlite", "grimoire", "[skua]"].iter().any(|n| lower.contains(n)) {
        return text.trim().to_owned();
    }
    text.replace("]-[", "] [")
        .split([' ', '_'])
        .filter(|word| {
            let w = word.to_ascii_lowercase();
            !w.is_empty() && !w.contains("grimlite") && !w.contains("grimoire") && w != "[skua]"
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// "VoidHighlordV2(Farm)" as "Void Highlord V2 (Farm)".
pub(super) fn split_words(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    // Letters since the last break, so "J6" and "v2" stay whole.
    let mut run = 0usize;
    for (i, &ch) in c.iter().enumerate() {
        if ch == '_' || ch.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            run = 0;
            continue;
        }
        let prev = i.checked_sub(1).map(|p| c[p]);
        let next = c.get(i + 1).copied();
        let version = matches!(ch, 'v' | 'V') && next.is_some_and(|n| n.is_ascii_digit());
        let split = prev.is_some_and(|p| {
            (p.is_lowercase() && ch.is_uppercase())
                || (p.is_uppercase()
                    && ch.is_uppercase()
                    && next.is_some_and(char::is_lowercase)
                    && c.get(i + 2).is_some_and(|n| n.is_lowercase()))
                || (p.is_ascii_digit() && ch.is_uppercase())
                || (p.is_alphabetic() && ch.is_ascii_digit() && run > 1)
                || (p.is_alphanumeric() && version)
                || (p.is_alphanumeric() && matches!(ch, '(' | '['))
                || (matches!(p, ')' | ']') && ch.is_alphanumeric())
        });
        if split && !out.ends_with(' ') {
            out.push(' ');
            run = 0;
        }
        out.push(ch);
        run = if ch.is_alphabetic() { run + 1 } else { 0 };
    }
    out.trim_end().to_owned()
}

/// "A", "A and B", "A, B and 3 more".
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    }
}

/// Whether a description says more than the title and is not just the script's tags.
fn informs(text: &str, title: &str, e: &IndexEntry) -> bool {
    let said = words(text);
    if said.is_empty() {
        return false;
    }
    let known = words(&format!("{title} {} {}", e.title, stem(e)));
    let known: HashSet<_> = known.split_whitespace().collect();
    let tags = text.contains(',')
        && text
            .split(',')
            .all(|t| e.keywords.iter().any(|k| k.eq_ignore_ascii_case(t.trim())));
    !tags && !said.split_whitespace().all(|w| known.contains(w))
}

impl Guide {
    /// A description read from the file itself, for a file whose index row has none.
    pub(super) fn describe(&mut self, raw: &str) {
        if self.description.is_empty() {
            self.description = clean_description(raw);
        }
    }
}

/// One line: the author's first sentence, else what the steps say, else nothing.
pub(super) fn what(g: &Guide, e: &IndexEntry) -> String {
    if informs(&g.description, &g.title, e) {
        let line = &g.description;
        let end = line
            .match_indices(['.', '!', '?'])
            .map(|(i, m)| i + m.len())
            .find(|&i| i >= 12 && line[i..].starts_with(' '))
            .unwrap_or(line.len());
        let line = line[..end].trim_end_matches(' ');
        return if line.chars().count() > WHAT_CHARS {
            format!("{}...", plain_name(line, WHAT_CHARS))
        } else {
            line.to_owned()
        };
    }
    let monsters = monster_summary(&g.stops);
    let maps: Vec<String> = if g.destinations.is_empty() {
        g.maps.clone()
    } else {
        g.destinations.iter().cloned().collect()
    };
    let place = if maps.is_empty() {
        String::new()
    } else {
        format!(" in {}", listed(&maps))
    };
    let quests = match g.quests.len() {
        0 => String::new(),
        1 => "1 quest".to_owned(),
        n => format!("{n} quests"),
    };
    match (monsters.is_empty(), quests.is_empty()) {
        (false, false) => format!("Does {quests}{place}, fighting {monsters}."),
        (false, true) => format!("Fights {monsters}{place}."),
        (true, false) => format!("Does {quests}{place}."),
        (true, true) if !place.is_empty() => format!("Runs{place}."),
        _ if !g.rewards.is_empty() => format!("Gets {}.", listed(&g.rewards)),
        _ => String::new(),
    }
}

/// Keep the first spelling in display order for each ASCII case variant.
fn monster_summary(stops: &HashSet<Stop>) -> String {
    let mut names: Vec<_> = stops
        .iter()
        .map(|s| s.monster.as_str())
        .filter(|m| !m.is_empty())
        .collect();
    names.sort_unstable();
    let mut unique = super::super::data::distinct_by(names.into_iter(), str::to_ascii_lowercase);
    let Some(first) = unique.next() else {
        return String::new();
    };
    let Some(second) = unique.next() else {
        return first.to_owned();
    };
    match unique.count() {
        0 => format!("{first} and {second}"),
        n => format!("{first}, {second} and {n} more"),
    }
}
