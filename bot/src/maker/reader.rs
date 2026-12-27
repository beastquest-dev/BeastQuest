use super::*;
use crate::aio::ways::FarmBook;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Item,
    Quest,
    Level,
    Boss,
    Reputation,
    Class,
    Merge,
    Daily,
}
pub const TILES: [(Kind, &str, &str, &[&str]); 8] = [
    (
        Kind::Item,
        "An item",
        "Weapons, armor, pets",
        &["Bone Dust", "Void Aura", "Necrotic Sword of Doom"],
    ),
    (
        Kind::Quest,
        "A quest or story",
        "Quests in order",
        &[
            "Rattle Battle",
            "Story to Killer Queen",
            "Retrieve Void Auras",
        ],
    ),
    (
        Kind::Level,
        "Levels or gold",
        "A level or a gold amount",
        &["Level 40", "Level 75", "1,000,000 gold"],
    ),
    (
        Kind::Boss,
        "A boss",
        "Solo fights",
        &["Escherion", "Greenguard Dragon", "Vath"],
    ),
    (
        Kind::Reputation,
        "A reputation",
        "Choose your rank",
        &["Evil rank 10", "Yokai rank 10"],
    ),
    (
        Kind::Class,
        "Class rank",
        "Rank a class you own",
        &["Class rank 10", "Class rank 5"],
    ),
    (
        Kind::Merge,
        "A merge item",
        "Every part, then the merge",
        &[
            "Assault Pack",
            "Ascended Paladin Spear",
            "Necrotic Sword's Blade",
        ],
    ),
    (
        Kind::Daily,
        "Dailies",
        "Once a day",
        &["Bad Reputation", "The Encroaching Shadows (Daily)"],
    ),
];
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    pub kind: Kind,
    pub name: String,
    pub count: u32,
}
#[derive(Debug)]
pub struct Ask {
    pub question: String,
    pub choices: Vec<Goal>,
}
fn ask(q: &str) -> Ask {
    Ask {
        question: q.into(),
        choices: vec![],
    }
}
pub fn read(input: &str, hint: Option<Kind>) -> Result<Goal, Ask> {
    if input.len() > 240 {
        return Err(ask("Can you give just the goal and amount?"));
    }
    let clean = input
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .replace([','], "")
        .replace('’', "'")
        .to_lowercase();
    let mut s = clean.trim();
    for tail in [
        " then turn in the quest",
        " and turn in the quest",
        " then stop",
        " please",
    ] {
        s = s.strip_suffix(tail).unwrap_or(s)
    }
    for prefix in [
        "please ",
        "can you ",
        "i want to ",
        "i want ",
        "help me ",
        "get me ",
        "farm for ",
        "farm ",
        "get ",
        "collect ",
        "reach ",
        "earn ",
        "grind ",
        "do ",
        "complete ",
        "finish ",
    ] {
        s = s.strip_prefix(prefix).unwrap_or(s)
    }
    let mut story = s.starts_with("story to ");
    if story {
        s = s.trim_start_matches("story to ")
    } else if let Some(t) = [" story", " storyline", " story line", " quest line", " questline"]
        .iter()
        .find_map(|t| s.strip_suffix(t))
    {
        // "the Killer Queen story"
        story = true;
        s = t.trim_start_matches("the ");
    }
    let mut kind = if story { Some(Kind::Quest) } else { hint };
    for (p, k) in [
        ("kill ", Kind::Boss),
        ("defeat ", Kind::Boss),
        ("fight ", Kind::Boss),
        ("boss ", Kind::Boss),
        ("daily ", Kind::Daily),
        ("merge ", Kind::Merge),
        ("quest ", Kind::Quest),
        ("item ", Kind::Item),
        ("rank up ", Kind::Class),
    ] {
        if let Some(t) = s.strip_prefix(p) {
            s = t;
            kind = Some(k);
            break;
        }
    }
    let mut words: Vec<_> = s.split_whitespace().collect();
    let mut count = None;
    for i in (0..words.len()).rev() {
        if words[i].bytes().all(|b| b.is_ascii_digit()) {
            let n = words
                .remove(i)
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| ask("How many do you want?"))?;
            if count.replace(n).is_some() {
                return Err(ask("Which amount should I use?"));
            }
        }
    }
    let mut name = words.join(" ");
    // "Reputation Evil rank 2" and "class Rogue rank 5" say the kind first.
    if let Some(base) = ["reputation with ", "reputation ", "rep "].iter().find_map(|p| name.strip_prefix(p)) {
        name = format!("{} rank", base.trim_end_matches(" rank"));
    } else if let Some(base) = name.strip_prefix("class ").filter(|n| n.ends_with(" rank")) {
        name = base.into();
    }
    let goal = |kind, name: &str, n| Goal {
        kind,
        name: name.into(),
        count: n,
    };
    if matches!(
        name.as_str(),
        "level" | "levels" | "lvl" | "level up" | "level up to" | "gold" | "xp" | "to level"
    ) {
        let gold = name == "gold";
        let n = count
            .filter(|n| *n <= if gold { 2_000_000_000 } else { 100 })
            .ok_or_else(|| {
                ask(if gold {
                    "How much gold do you want?"
                } else {
                    "Which level from 1 to 100?"
                })
            })?;
        return Ok(goal(Kind::Level, if gold { "Gold" } else { "Level" }, n));
    }
    if name != "bad reputation"
        && let Some(base) = name
            .strip_suffix(" rank")
            .or_else(|| name.strip_suffix(" reputation"))
            .or_else(|| name.strip_suffix(" rep"))
    {
        name = base.trim_end_matches(" to").into();
        let n = count.unwrap_or(10);
        if n > 10 {
            return Err(ask("Which rank from 1 to 10?"));
        }
        if let Some(r) = FarmBook::shipped()
            .reputations
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(&name))
        {
            return Ok(goal(Kind::Reputation, &r.name, n));
        }
        if matches!(name.as_str(), "class" | "my class" | "current class") {
            return Ok(goal(Kind::Class, "Current class", n));
        }
        kind = Some(Kind::Class)
    }
    let mut n = count.unwrap_or(1);
    if name == "blood gems" || name == "blood gem" {
        return Err(Ask {
            question: "Which blood gem do you mean?".into(),
            choices: vec![
                goal(Kind::Item, "Blood Gem of the Archfiend", n),
                goal(Kind::Quest, "Forge Blood Gems for Nulgath", n),
            ],
        });
    }
    if kind == Some(Kind::Quest) && name.is_empty() && count.is_some() {
        name = format!("quest {n}");
        n = 1;
    }
    if name.is_empty() || n > 100000 {
        return Err(ask("What name and amount should I use?"));
    }
    if name == "nsod" || name == "necrotic sword of doom" {
        name = "Necrotic Sword of Doom (Sword)".into()
    }
    if matches!(name.as_str(), "dailies" | "daily" | "daily quest" | "daily quests")
        || kind == Some(Kind::Daily) && matches!(name.as_str(), "quest" | "quests")
    {
        return Err(Ask {
            question: "Which daily should I do?".into(),
            choices: [
                "Bad Reputation",
                "Mine Crafting",
                "The Encroaching Shadows (Daily)",
            ]
            .map(|q| goal(Kind::Daily, q, 1))
            .to_vec(),
        });
    }
    if name == "the encroaching shadows" {
        name.push_str(" (daily)")
    }
    if name == "void auras" {
        name = "void aura".into()
    }
    if kind == Some(Kind::Boss) && matches!(name.as_str(), "escherion" | "vath") {
        name = if name == "escherion" {
            "Escherion (Monster) (1)"
        } else {
            "Vath (1)"
        }
        .into()
    }
    let found = crate::lookup::look(&name);
    let mut choices = vec![];
    if kind == Some(Kind::Quest) && name.is_empty() {
        return Err(ask("Which quest?"));
    }
    for c in found["matches"].as_array().into_iter().flatten() {
        let k = match c["kind"].as_str() {
            Some("quest") if c["repeat"] == "day" => Kind::Daily,
            Some("quest") => Kind::Quest,
            Some("monster") => Kind::Boss,
            Some("class") => Kind::Class,
            Some("item") if c["shops"].is_array() && c["needs"].is_array() => Kind::Merge,
            Some("item") => Kind::Item,
            _ => continue,
        };
        if kind.is_some_and(|h| {
            h != k
                && !matches!(
                    (h, k),
                    (Kind::Item, Kind::Merge) | (Kind::Quest, Kind::Daily)
                )
        }) {
            continue;
        }
        let g = goal(
            k,
            c["name"].as_str().unwrap_or_default(),
            if k == Kind::Class {
                count.unwrap_or(10)
            } else {
                n
            },
        );
        if !choices.contains(&g) {
            choices.push(g)
        }
        if choices.len() == 6 {
            break;
        }
    }
    if choices.iter().any(|g| g.name.eq_ignore_ascii_case(&name)) {
        choices.retain(|g| g.name.eq_ignore_ascii_case(&name));
    }
    if story {
        for g in &mut choices {
            g.name = format!("Story to {}", g.name)
        }
    }
    if choices.len() == 1 && found["status"] == "found" {
        // A daily gives its reward once a day, so which one matters.
        let rewards: Vec<Goal> = found["matches"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| choices[0].kind == Kind::Daily && c["kind"] == "quest")
            .and_then(|c| c["rewards"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str()?.rsplit_once(" x"))
            .map(|(name, _)| goal(Kind::Item, name, 1))
            .filter(|g| super::routes::comes_from(&g.name, &choices[0].name))
            .collect();
        if rewards.len() > 1 {
            return Err(Ask {
                question: "Which reward do you want?".into(),
                choices: rewards,
            });
        }
        return Ok(choices.remove(0));
    }
    Err(Ask {
        question: if choices.is_empty() && story {
            "Which quest ends that story? Try \u{201c}Story to Killer Queen\u{201d}."
        } else if choices.is_empty() {
            "Which goal do you mean? Try its full game name."
        } else {
            "Which one do you mean?"
        }
        .into(),
        choices,
    })
}
