//! Script categories. The rules live in `bot/assets/script-categories.json`, which the
//! importer (`scripts/import-script-library.ts`) reads too, so the app and the index agree.

use serde::Deserialize;
use std::fmt;
use std::sync::OnceLock;

const RULES_JSON: &str = include_str!("../../assets/script-categories.json");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Farming,
    Quests,
    Classes,
    Reputation,
    Gold,
    Dailies,
    Other,
}

impl Category {
    pub const ALL: [Self; 7] = [
        Self::Farming,
        Self::Quests,
        Self::Classes,
        Self::Reputation,
        Self::Gold,
        Self::Dailies,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Farming => "Farming",
            Self::Quests => "Quests",
            Self::Classes => "Classes",
            Self::Reputation => "Reputation",
            Self::Gold => "Gold",
            Self::Dailies => "Dailies",
            Self::Other => "Other",
        }
    }

    /// Reads a category label as written in the index. Unknown labels return `None`.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|c| c.label().eq_ignore_ascii_case(label.trim()))
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Deserialize)]
struct RulesFile {
    version: u32,
    fallback: String,
    rules: Vec<RawRule>,
}

#[derive(Deserialize)]
struct RawRule {
    category: String,
    words: Vec<String>,
}

struct Rules {
    fallback: Category,
    rules: Vec<(Category, Vec<String>)>,
}

/// Parses the embedded rules once. The file ships inside the binary, so a malformed file is a
/// build defect: the unit tests parse it, and a bad file panics here with the reason.
fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    RULES.get_or_init(|| {
        let file: RulesFile = serde_json::from_str(RULES_JSON)
            .unwrap_or_else(|e| panic!("script-categories.json is not valid: {e}"));
        assert_eq!(file.version, 1, "script-categories.json version must be 1");
        let fallback = Category::from_label(&file.fallback)
            .unwrap_or_else(|| panic!("unknown fallback category {}", file.fallback));
        let rules = file
            .rules
            .into_iter()
            .map(|r| {
                let cat = Category::from_label(&r.category)
                    .unwrap_or_else(|| panic!("unknown category {}", r.category));
                (cat, r.words)
            })
            .collect();
        Rules { fallback, rules }
    })
}

/// Splits text into lowercase ASCII word tokens: breaks on anything that is not a letter or a
/// digit, between a lowercase and an uppercase letter, and between letters and digits.
/// Must match `tokenize` in `scripts/import-script-library.ts`.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if !c.is_ascii_alphanumeric() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current).to_ascii_lowercase());
            }
            prev = None;
            continue;
        }
        if let Some(p) = prev
            && !current.is_empty()
        {
            let boundary = (p.is_ascii_lowercase() && c.is_ascii_uppercase())
                || (p.is_ascii_alphabetic() && c.is_ascii_digit())
                || (p.is_ascii_digit() && c.is_ascii_alphabetic());
            if boundary {
                tokens.push(std::mem::take(&mut current).to_ascii_lowercase());
            }
        }
        current.push(c);
        prev = Some(c);
    }
    if !current.is_empty() {
        tokens.push(current.to_ascii_lowercase());
    }
    tokens
}

/// Picks a category from a script's path inside its repo, its title and its header tags.
/// The first rule with a matching word wins; no match gives the fallback (Other).
pub fn derive_category(original_path: &str, title: &str, keywords: &[String]) -> Category {
    let mut text = String::with_capacity(original_path.len() + title.len() + 64);
    text.push_str(original_path);
    text.push(' ');
    text.push_str(title);
    for k in keywords {
        text.push(' ');
        text.push_str(k);
    }
    let tokens: std::collections::HashSet<String> = tokenize(&text).into_iter().collect();
    let rules = rules();
    rules
        .rules
        .iter()
        .find(|(_, words)| words.iter().any(|w| tokens.contains(w)))
        .map_or(rules.fallback, |(cat, _)| *cat)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_rules_parse_and_cover_every_category_but_other() {
        let r = rules();
        assert_eq!(r.fallback, Category::Other);
        for cat in Category::ALL {
            if cat != Category::Other {
                assert!(r.rules.iter().any(|(c, _)| *c == cat), "no rule for {cat}");
            }
        }
    }

    #[test]
    fn tokenize_splits_case_digits_and_separators() {
        assert_eq!(
            tokenize("Arts_EldersBlood_Daily_Bot.gbot"),
            vec!["arts", "elders", "blood", "daily", "bot", "gbot"]
        );
        assert_eq!(tokenize("LF1_Li"), vec!["lf", "1", "li"]);
        assert_eq!(tokenize("Alchemy_REP"), vec!["alchemy", "rep"]);
        assert_eq!(tokenize("  "), Vec::<String>::new());
    }

    #[test]
    fn derive_category_uses_folder_name_and_tags_in_rule_order() {
        assert_eq!(
            derive_category("bots/gbots/Arts_EldersBlood_Daily_Bot.gbot", "", &[]),
            Category::Dailies
        );
        assert_eq!(
            derive_category("Reputation/Alchemy_REP.gbot", "Alchemy REP", &[]),
            Category::Reputation
        );
        // Folder says Farm, tag says gold: Gold is checked before Farming.
        assert_eq!(
            derive_category(
                "Farm/DarkWarLegionGold.cs",
                "Dark War Legion Gold",
                &["gold".into(), "farm".into()]
            ),
            Category::Gold
        );
        assert_eq!(
            derive_category("Story/LordsofChaos/Core13LoC.cs", "", &[]),
            Category::Quests
        );
        assert_eq!(
            derive_category("Class Combo/TimeKeeper.gbot", "TimeKeeper", &[]),
            Category::Classes
        );
        assert_eq!(
            derive_category("Other/MergeShops/DruidMerge.cs", "Druid Merge", &[]),
            Category::Farming
        );
        assert_eq!(
            derive_category("Nation/Materials/Voucher.cs", "Voucher", &[]),
            Category::Other
        );
    }

    #[test]
    fn category_labels_round_trip() {
        for cat in Category::ALL {
            assert_eq!(Category::from_label(cat.label()), Some(cat));
        }
        assert_eq!(Category::from_label("gold"), Some(Category::Gold));
        assert_eq!(Category::from_label("Bosses"), None);
    }
}
