use super::super::item_index::plain_name;
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Goal {
    #[default]
    All,
    Xp,
    Gold,
    Classes,
    Reputation,
    Items,
    Storylines,
    Quests,
    Dailies,
    Ultras,
    Seasonal,
    /// Followers, checkers and other scripts that support a player instead of earning something.
    Helpers,
    /// Nothing in the file says what it is for.
    Other,
}

impl Goal {
    pub const ALL: [Self; 13] = [
        Self::All,
        Self::Xp,
        Self::Gold,
        Self::Classes,
        Self::Reputation,
        Self::Items,
        Self::Storylines,
        Self::Quests,
        Self::Dailies,
        Self::Ultras,
        Self::Seasonal,
        Self::Helpers,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All scripts",
            Self::Xp => "Levels",
            Self::Gold => "Gold",
            Self::Classes => "Class",
            Self::Reputation => "Reputation",
            Self::Items => "Merge & items",
            Self::Storylines => "Storylines",
            Self::Quests => "Quests",
            Self::Dailies => "Dailies",
            Self::Ultras => "Ultras & army",
            Self::Seasonal => "Seasonal",
            Self::Helpers => "Helpers",
            Self::Other => "Everything else",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Story {
    Saga,
    Chapter,
}

impl Story {
    pub fn label(self) -> &'static str {
        match self {
            Self::Saga => "Full sagas",
            Self::Chapter => "Individual chapters",
        }
    }
}

pub(super) fn words(text: &str) -> String {
    let mut out = String::new();
    let mut previous_lower = false;
    for c in text.chars() {
        if (!c.is_alphanumeric() || (c.is_uppercase() && previous_lower))
            && !out.is_empty()
            && !out.ends_with(' ')
        {
            out.push(' ');
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        }
        previous_lower = c.is_lowercase();
    }
    out.trim_end().to_owned()
}

/// Whether an entry is a story chapter or a whole saga.
fn story(e: &IndexEntry) -> Option<Story> {
    let title = words(&e.title);
    let desc = words(&plain_name(&e.description, 240));
    let tags = words(&format!(
        "{} {} {}",
        e.title,
        e.original_path,
        e.keywords.join(" ")
    ));
    let tokens: HashSet<_> = tags.split_whitespace().collect();
    let has = |names: &str| names.split_whitespace().any(|name| tokens.contains(name));
    let title_has = |needle: &str| title.split_whitespace().any(|t| t == needle);
    // A scope marker can contain the saga's name ("the full Age of Ruin saga").
    // A prerequisite mentioning an entire saga is not evidence of what this script runs.
    let names_arc = |s: &str| {
        s.split_whitespace().any(|word| {
            matches!(
                word,
                "story" | "stories" | "saga" | "storyline" | "storylines" | "chapters"
            )
        })
    };
    let full_description = e
        .description
        .split(['.', '!', '?', '\n'])
        .take(4)
        .any(|sentence| {
            let text = words(&plain_name(sentence, 180));
            !text.split_whitespace().any(|w| {
                matches!(
                    w,
                    "first" | "before" | "requires" | "need" | "must" | "prerequisite"
                )
            }) && text
                .split_whitespace()
                .any(|w| matches!(w, "full" | "entire"))
                && names_arc(&text)
        });
    let story = has("story stories storyline storylines chapter chapters questline")
        || (title_has("saga") && !has("drop drops merge extra farm farming"))
        || (title_has("all") && names_arc(&desc) && !has("drops merge farm farming"))
        || (full_description && !has("drops merge farm farming"));
    // "saga" is a tag on hundreds of individual chapters. Only use evidence of scope
    // in the title or the author's description for a whole arc.
    let file = e
        .original_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let entrypoint = file.strip_prefix('0').is_some_and(|s| {
        let stem = s.trim_start_matches('0');
        stem.starts_with("doall") || stem.starts_with("complete")
    });
    let partial = [
        "part",
        "chapter",
        "bonus",
        "extra",
        "drops",
        "prerequisites",
        "prerequisite",
    ]
    .iter()
    .any(|s| title_has(s));
    let full = !partial
        && (entrypoint
            || full_description
            || title_has("all")
                && (names_arc(&title) || names_arc(&desc) || title.contains("do all"))
            || (title_has("full") || title_has("entire")) && names_arc(&title)
            || title_has("saga")
                && !title_has("quest")
                && (title_has("story")
                    || title_has("complete")
                    || desc.contains("complete")
                    || desc.contains("finish")));
    // Shops and drop farms borrow a story's words without playing it.
    let story = (story && !has("merge")) || in_story_folder(e);
    story.then_some(if full { Story::Saga } else { Story::Chapter })
}

/// Filed under a collection's own Story folder.
fn in_story_folder(e: &IndexEntry) -> bool {
    let path = e.original_path.replace('\\', "/").to_ascii_lowercase();
    path.starts_with("story/") && !path.contains("merge")
}

fn confirmed(raw: &str) -> Option<String> {
    let name = plain_name(raw, 80);
    (!matches!(
        name.to_ascii_lowercase().as_str(),
        "" | "author"
            | "anonymous"
            | "unknown"
            | "none"
            | "null"
            | "n/a"
            | "me"
            | "your name"
            | "compatibility fixture"
            | "-"
            | "?"
    ))
    .then_some(name)
}

/// The author's description as plain text, or nothing when it holds an editor's placeholder, a
/// raw RTF document or packed data instead of words.
pub(super) fn clean_description(raw: &str) -> String {
    let text = plain_name(raw, 300);
    let placeholder = matches!(
        words(&text).as_str(),
        "null"
            | "none"
            | "n a"
            | "description"
            | "description write in rtf"
            | "description in rtf"
            | "description write in rich text format"
            | "description in rich text format"
    );
    if placeholder
        || text.starts_with(r"{\rtf")
        || text.split_whitespace().any(|word| word.len() > 90)
    {
        return String::new();
    }
    text
}

fn group_key(e: &IndexEntry, author: Option<&str>, story: Option<Story>) -> String {
    // Preserve chapter numbers, meaningful qualifiers and quantities. A fuzzy title match
    // must never make one adventure disappear into another.
    let mut key = e.title.to_lowercase();
    if let Some(a) = author {
        let a = a.to_lowercase();
        for prefix in [format!("[{a}]"), format!("{a} - ")] {
            if let Some(rest) = key.strip_prefix(&prefix) {
                key = rest.trim().to_owned();
            }
        }
    }
    for suffix in [" [skua]", " [grimlite]", " [grimoire]", ".gbot", ".cs"] {
        if let Some(rest) = key.strip_suffix(suffix) {
            key = rest.trim().to_owned();
        }
    }
    if let Some((base, version)) = key.rsplit_once(" v")
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version.chars().all(|c| c.is_ascii_digit() || c == '.')
    {
        key = base.to_owned();
    }
    let mut key = words(&key);
    if story == Some(Story::Saga) {
        // Only collapse explicit whole-arc suffixes. Keep mode, date and part qualifiers.
        for suffix in [
            " all stories",
            " all storylines",
            " all chapters",
            " do all",
            " all",
        ] {
            if let Some(name) = key.strip_suffix(suffix)
                && !matches!(name, "" | "complete" | "do")
            {
                key = name.to_owned();
                break;
            }
        }
    }
    if matches!(
        key.as_str(),
        "" | "null" | "unnamed" | "untitled" | "story" | "daily" | "test"
    ) || matches!(e.format, ScriptFormat::Lua | ScriptFormat::Chain)
    {
        return format!("file:{}", e.id);
    }
    format!("{story:?}:{key}")
}

impl Guide {
    pub(super) fn new(entry: &LibraryEntry) -> Self {
        let e = &entry.entry;
        let author = confirmed(&e.author);
        let story = story(e);
        let mut collections = vec![plain_name(&e.source_repo, 120)];
        for other in &e.also_in {
            let name = plain_name(&other.repo, 120);
            if !name.is_empty() && !collections.contains(&name) {
                collections.push(name);
            }
        }
        let mut requires = Vec::new();
        let description = clean_description(&e.description);
        for sentence in description.split(['.', '!', '?']) {
            let lower = sentence.to_lowercase();
            if [
                "must ",
                "requires ",
                "requirement",
                "prerequisite",
                " first",
                "need to ",
                "need a ",
            ]
            .iter()
            .any(|key| lower.contains(key))
            {
                requires.push(plain_name(sentence, 120));
                break;
            }
        }
        if e.original_path.to_ascii_lowercase().contains("seasonal/") {
            requires.push("Seasonal event access".to_string());
        }
        if e.title.to_ascii_lowercase().contains("[mem]") {
            requires.push("Membership".to_string());
        }
        let key = group_key(e, author.as_deref(), story);
        Self {
            author,
            collections,
            story,
            description,
            requires,
            key,
            title: plain::title(e),
            developer: plain::is_developer_file(e),
            ..Self::default()
        }
    }
}
