//! What each entry is for, worked out from the entry itself: where its author filed it and what
//! they called it first, its header words only when those say nothing, then what its steps do.
//! Computed on every load, so an owner's own file and anything an update brings in is filed the
//! same way. Nothing here writes to a script.
use super::metadata::words;
use super::*;

/// The parts of the wide "Merge & items" goal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ItemKind {
    Merge,
    Gear,
    Materials,
    Badges,
    Other,
}

impl ItemKind {
    pub const ALL: [Self; 5] = [Self::Merge, Self::Gear, Self::Materials, Self::Badges, Self::Other];

    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "Merge shops",
            Self::Gear => "Weapons and armor",
            Self::Materials => "Materials",
            Self::Badges => "Badges and pets",
            Self::Other => "Other items",
        }
    }
}

const STORY: &str = "story stories storyline storylines saga questline chapter chapters";
const REPUTATION: &str = "rep reputation faction";
const LEVELS: &str = "xp exp experience level levels leveling levelling";
const DAILIES: &str = "daily dailies weekly weeklies monthly";
const ULTRAS: &str = "ultra ultras army raid raids boss bosses";
/// "The Assistant" is a quest, so that word is no evidence.
const HELPERS: &str = "follow follower followers butler slave slaves mule helper checker taunt taunter stalker watcher welcomer spammer spam";
const SEASONAL: &str = "seasonal frostval frostvale mogloween christmas halloween grenwog";
const GEAR: &str = "set sets gear weapon weapons armor armors armour armours helm helms cape capes \
    sword swords blade blades axe bow staff scythe dagger daggers spear mace gauntlets shield \
    claymore katana wings hammer";
const MATERIALS: &str = "material materials token tokens gem gems medal medals trophy trophies \
    shard shards essence essences ingredients resources orb orbs aura auras energy blood coin \
    coins ore scroll scrolls voucher vouchers contract supplies";
const BADGES: &str = "badge badges pet pets";
const DROPS: &str = "drop drops item items insignia reward rewards";
/// Classes people know by their letters.
const CLASS_LETTERS: &str = "vhl loo vdk cav ynr";
/// Class names the community collection files outside its Classes folder.
const CLASS_NAMES: &[&str] = &[
    "void highlord",
    "legion revenant",
    "lord of order",
    "chaos avenger",
    "arch paladin",
    "yami no ronin",
    "arch mage",
    "verus doom knight",
    "arch doom knight",
    "arcana invoker",
    "dragon of time",
    "infinite legion dark caster",
];

/// Folders in the community collection whose name alone says what is inside.
const FOLDERS: &[(&str, Goal)] = &[
    ("classes", Goal::Classes),
    ("vhl", Goal::Classes),
    ("loo", Goal::Classes),
    ("vdk", Goal::Classes),
    ("archmage", Goal::Classes),
    ("class combo", Goal::Classes),
    ("revenant", Goal::Classes),
    ("yami no ronin", Goal::Classes),
    ("rep", Goal::Reputation),
    ("dailies", Goal::Dailies),
    ("dependencies dailies", Goal::Dailies),
    ("farm gold", Goal::Gold),
    ("farm joe kits", Goal::Xp),
    ("lr", Goal::Classes),
    ("army", Goal::Ultras),
    ("ultra boss", Goal::Ultras),
    ("ultras", Goal::Ultras),
    ("ultrasv2", Goal::Ultras),
    ("ultrasv3", Goal::Ultras),
    ("world boss", Goal::Ultras),
    ("story", Goal::Storylines),
    ("seasonal", Goal::Seasonal),
    ("frostval in july", Goal::Seasonal),
];

/// Folders of a story faction or a shop: what is inside earns an item, unless it says otherwise.
const ITEM_FOLDERS: &str = "nation legion darkon hollowborn evil good chaos other shadows \
    enhancement farm";

const MAX_CLASS_NAMES: usize = 4096;
const MAX_CLASS_BYTES: usize = 256;

/// The names of the classes this library can earn, two words or more ("Blood Sorceress"). One
/// word is not enough: "Lich" and "Bard" are monsters and places too.
fn class_names<'a>(entries: impl Iterator<Item = &'a IndexEntry>) -> HashSet<String> {
    let in_classes = |e: &IndexEntry| {
        e.original_path
            .rsplit_once('/')
            .is_some_and(|(dirs, _)| dirs.split('/').any(|d| d.eq_ignore_ascii_case("classes")))
    };
    let mut classes: HashSet<_> = CLASS_NAMES.iter().map(|s| (*s).to_owned()).collect();
    for entry in entries {
        if classes.len() >= MAX_CLASS_NAMES {
            break;
        }
        if entry.format == ScriptFormat::SkuaCs && in_classes(entry) {
            let name = simple(plain::file_name(entry));
            if name.len() <= MAX_CLASS_BYTES && name.contains(' ') {
                classes.insert(name);
            }
        }
    }
    classes
}

/// Look up whole word spans of the normalized title. Work per word is bounded
/// by the longest possible class name, independent of the number of classes.
fn mentions_class(text: &str, classes: &HashSet<String>) -> bool {
    let mut start = 0;
    for word in text.split(' ') {
        let mut end = start + word.len();
        while end < text.len() && end - start < MAX_CLASS_BYTES {
            let tail = &text[end + 1..];
            end += 1 + tail.find(' ').unwrap_or(tail.len());
            if end - start <= MAX_CLASS_BYTES && classes.contains(&text[start..end]) {
                return true;
            }
        }
        start += word.len() + 1;
    }
    false
}

/// A file or folder name as lowercase words, without its extension, sort number or "[Mem]".
fn simple(name: &str) -> String {
    let name = name.rsplit_once('.').map_or(name, |(s, ext)| if ext.len() <= 7 { s } else { name });
    let name = name.split(['[', '(']).next().unwrap_or(name);
    words(&plain::split_words(name.trim_start_matches(|c: char| c.is_ascii_digit())))
}

fn any(tokens: &HashSet<&str>, names: &str) -> bool {
    names.split_whitespace().any(|n| tokens.contains(n))
}

/// Tags every entry. Runs after the files were read, so it can use what their steps do.
pub(super) fn index(lib: &Library, guides: &mut [Guide]) {
    let classes = class_names(lib.entries.iter().map(|row| &row.entry));
    for (guide, entry) in guides.iter_mut().zip(&lib.entries) {
        let (goals, item) = tag(&entry.entry, guide, &classes);
        if goals.contains(&Goal::Storylines) && guide.story.is_none() {
            guide.story = Some(Story::Chapter);
        }
        guide.goals = goals;
        guide.item = item;
    }
}

fn tag(e: &IndexEntry, g: &Guide, classes: &HashSet<String>) -> (Vec<Goal>, Option<ItemKind>) {
    let path = e.original_path.replace('\\', "/");
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", &path));
    let folders: Vec<String> = dirs.split('/').map(|d| words(&plain::split_words(d))).collect();
    let raw_folders: Vec<String> = dirs.split('/').map(str::to_ascii_lowercase).collect();
    let in_folder = |name: &str| {
        folders.iter().any(|f| f == name) || raw_folders.iter().any(|f| f == name)
    };
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let name = words(&plain::split_words(&format!("{stem} {}", g.title)));
    let names: HashSet<&str> = name.split_whitespace().collect();
    let community = e.format == ScriptFormat::SkuaCs;

    let mut goals: Vec<Goal> = Vec::new();
    let mut add = |goal: Goal, applies: bool| {
        if applies && !goals.contains(&goal) {
            goals.push(goal);
        }
    };

    // A merge shop script farms whatever its shop asks for: its item names are not its purpose.
    let merge = in_folder("merge shops")
        || in_folder("mergeshops")
        || any(&names, "merge")
        || folders.iter().any(|f| f.split_whitespace().any(|w| w == "merge"));
    if merge {
        add(Goal::Items, true);
    } else {
        for (folder, goal) in FOLDERS {
            add(*goal, *goal != Goal::Seasonal && in_folder(folder));
        }
        let badge = any(&names, BADGES);
        let has_class = !badge && !has_phrase(&name, "first class") && (any(&names, "class classes")
            || any(&names, CLASS_LETTERS)
            || folders
                .iter()
                .chain([&simple(file), &simple(&g.title), &name])
                .any(|text| mentions_class(text, classes)));
        let story = any(&names, STORY) || g.story.is_some();
        // "Seven Deadly Dragons Saga Drops" farms what a story leaves behind.
        let story = story && (g.story.is_some() || !any(&names, "drop drops extra farm farming"));
        add(Goal::Storylines, story);
        // A class's own name inside a story is where the story happens, not a class to earn.
        // "Beast Master REP" is the faction.
        let reputation = any(&names, REPUTATION);
        add(Goal::Classes, has_class && !story && !reputation && !in_folder("story"));
        add(Goal::Reputation, reputation);
        add(Goal::Xp, any(&names, LEVELS) || name.contains("fastest exp"));
        // "(Gold)" in a name says how the item is paid for.
        let pays_gold = path.to_ascii_lowercase().contains("(gold") || any(&names, "voucher vouchers");
        add(Goal::Gold, any(&names, "gold") && !(community && pays_gold));
        add(Goal::Dailies, any(&names, DAILIES));
        add(Goal::Ultras, any(&names, ULTRAS));
        // "Pet Tamer REP" earns reputation and "Blood Titan" a class, whatever the words say.
        let earns = goals.iter().any(|g| matches!(g, Goal::Reputation | Goal::Classes | Goal::Xp));
        let mut add = |goal: Goal, applies: bool| {
            if applies {
                push(&mut goals, goal);
            }
        };
        add(
            Goal::Items,
            !earns && [GEAR, MATERIALS, BADGES, DROPS].iter().any(|list| any(&names, list)),
        );
        // The author's own words settle it only for a file kept with the farming scripts, or one
        // whose name and folder say nothing.
        if goals.is_empty() || raw_folders.iter().any(|f| f == "farm") || any(&names, "boosts") {
            let keywords = words(&e.keywords.join(" "));
            let keywords: HashSet<&str> = keywords.split_whitespace().collect();
            let mut add = |goal: Goal, list: &str| {
                if any(&keywords, list) && !goals.contains(&goal) {
                    goals.push(goal);
                }
            };
            add(Goal::Xp, LEVELS);
            add(Goal::Gold, "gold");
            add(Goal::Reputation, REPUTATION);
            add(Goal::Dailies, DAILIES);
            add(Goal::Ultras, ULTRAS);
            if goals.is_empty() {
                let mut add = |goal: Goal, list: &str| {
                    if any(&keywords, list) {
                        push(&mut goals, goal);
                    }
                };
                add(Goal::Storylines, STORY);
                add(Goal::Ultras, "boss bosses");
            }
        }
        if says_reputation(&g.description) && community && !goals.contains(&Goal::Classes) {
            push(&mut goals, Goal::Reputation);
        }
        if !community && (in_folder("eclipse") || in_folder("ascended eclipse")) {
            push(&mut goals, Goal::Ultras);
        }
        by_steps(e, g, &mut goals);
    }
    let helper = any(&names, HELPERS);
    if helper && !goals.iter().any(|g| matches!(g, Goal::Storylines | Goal::Classes | Goal::Reputation)) {
        goals.retain(|g| matches!(g, Goal::Ultras));
        push(&mut goals, Goal::Helpers);
    }
    if goals.is_empty() {
        if in_folder("tools") {
            push(&mut goals, Goal::Helpers);
        } else if any(&names, "quest quests prereq prereqs prerequisites requirements unlock") {
            push(&mut goals, Goal::Quests);
        } else if folders.iter().any(|f| f.split_whitespace().any(|w| ITEM_FOLDERS.split_whitespace().any(|n| n == w))) {
            push(&mut goals, Goal::Items);
        }
    }
    if in_folder("seasonal") || any(&names, SEASONAL) {
        push(&mut goals, Goal::Seasonal);
    }
    if goals.is_empty() {
        goals.push(Goal::Other);
    }
    let item = goals.contains(&Goal::Items).then(|| {
        let folder: HashSet<&str> = folders.iter().flat_map(|f| f.split_whitespace()).collect();
        if merge {
            ItemKind::Merge
        } else if any(&folder, "badge badges pet pets") {
            ItemKind::Badges
        } else if any(&folder, "materials tokens medals auras") {
            ItemKind::Materials
        } else if any(&folder, "weapon weapons armor weaponkits") || any(&names, GEAR) {
            ItemKind::Gear
        } else if any(&names, BADGES) {
            ItemKind::Badges
        } else if any(&names, MATERIALS) {
            ItemKind::Materials
        } else {
            ItemKind::Other
        }
    });
    (goals, item)
}

fn push(goals: &mut Vec<Goal>, goal: Goal) {
    if !goals.contains(&goal) {
        goals.push(goal);
    }
}

fn has_phrase(text: &str, phrase: &str) -> bool {
    text.match_indices(phrase).any(|(i, m)| {
        text[..i].chars().next_back().is_none_or(|c| c == ' ')
            && text[i + m.len()..].chars().next().is_none_or(|c| c == ' ')
    })
}

/// "farm the Blade of Awe reputation up to rank 6"
fn says_reputation(description: &str) -> bool {
    let text = words(description);
    has_phrase(&text, "reputation") && (text.contains("farm") || text.contains("rank"))
}

/// Maps people go to for experience, and for gold.
const XP_MAPS: &[&str] = &["icestormarena", "icewing", "sevencircleswar"];
const GOLD_MAPS: &[&str] = &["battlegrounde", "honorhall"];

/// What the steps say, for a bot or chain: its maps, items and quests.
fn by_steps(e: &IndexEntry, g: &Guide, goals: &mut Vec<Goal>) {
    let maps: BTreeSet<&str> = g.stops.iter().map(|s| s.map.as_str()).collect();
    let bot = matches!(e.format, ScriptFormat::Gbot | ScriptFormat::Chain);
    let only = |list: &[&str]| !maps.is_empty() && maps.iter().all(|m| list.contains(m));
    let open = goals.iter().all(|g| *g == Goal::Ultras);
    if bot && open && only(XP_MAPS) {
        push(goals, Goal::Xp);
    }
    if bot && open && only(GOLD_MAPS) {
        push(goals, Goal::Gold);
    }
    // Shared code visits an ultra's map for one ingredient, so this holds for bots only.
    if bot && goals.is_empty() && maps.iter().any(|m| m.starts_with("ultra") || *m == "ascendeclipse") {
        push(goals, Goal::Ultras);
    }
    if !bot || !goals.is_empty() {
        return;
    }
    if !g.quests.is_empty() {
        goals.push(Goal::Quests);
    } else if !g.rewards.is_empty() {
        goals.push(Goal::Items);
    } else if e.format == ScriptFormat::Chain && !maps.is_empty() {
        // A chain that only fights, with nothing to collect or turn in, is there to level.
        goals.push(Goal::Xp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_lookup_bounds_learned_names_and_matches_whole_words() {
        let entry: IndexEntry = serde_json::from_value(serde_json::json!({
            "id":"a", "title":"a", "format":"skua-cs", "path":"a.cs", "sha256":""
        }))
        .unwrap();
        let rows: Vec<_> = (0..=MAX_CLASS_NAMES)
            .map(|i| IndexEntry {
                original_path: format!("Classes/Shared Name {i}.cs"),
                ..entry.clone()
            })
            .collect();
        let classes = class_names(rows.iter());
        assert_eq!(classes.len(), MAX_CLASS_NAMES);
        assert!(mentions_class("farm shared name 1 today", &classes));
        assert!(!mentions_class("unshared name 1", &classes));
        assert!(mentions_class("find lord of order", &classes));
        assert!(!mentions_class("lord of orders", &classes));
    }
}
