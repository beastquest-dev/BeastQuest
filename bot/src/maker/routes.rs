use super::*;
pub use crate::aio::spots::Fighter as Character;
use crate::{
    aio::{
        Reading,
        facts::CsvFacts,
        plan::Target,
        scan::Scan,
        spots::{Fighter, SpotBook},
        ways,
    },
    engine::chain_act::{ChainAction, Part},
};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Route {
    pub goal: Goal,
    pub steps: Vec<ChainStep>,
    pub alternatives: Vec<Vec<ChainStep>>,
}
impl Goal {
    /// The goal in words, without the wiki's page marks ("Escherion (Monster) (1)").
    pub fn title(&self) -> String {
        let mut name = self.name.as_str();
        while let Some((base, mark)) = name.strip_suffix(')').and_then(|n| n.rsplit_once(" (")) {
            if mark != "Monster" && !mark.bytes().all(|b| b.is_ascii_digit()) {
                break;
            }
            name = base;
        }
        Goal { name: name.into(), ..self.clone() }.full_title()
    }
    /// The same with the exact page name, for telling two choices apart.
    pub fn full_title(&self) -> String {
        match self.kind {
            Kind::Level if self.name == "Level" => format!("Level {}", self.count),
            Kind::Class | Kind::Reputation => format!("{} rank {}", self.name, self.count),
            _ if self.count > 1 => format!("{} {}", self.count, self.name),
            _ => self.name.clone(),
        }
    }
    pub fn folder(&self) -> &'static str {
        match self.kind {
            Kind::Level => "Levels and gold",
            Kind::Class => "Classes",
            Kind::Reputation => "Reputations",
            Kind::Boss => "Bosses",
            Kind::Daily => "Dailies",
            Kind::Merge => "Merges",
            Kind::Quest => "Quests",
            Kind::Item => "Items",
        }
    }
}
fn list<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a str> {
    v[k].as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}
fn cards(name: &str, kind: &str) -> Vec<Value> {
    let result = crate::lookup::look(name);
    if result["status"] != "found" {
        return vec![];
    }
    result["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["kind"] == kind)
        .take(12)
        .cloned()
        .collect()
}
fn card(name: &str, kind: &str) -> Result<Value, String> {
    cards(name, kind)
        .into_iter()
        .min_by_key(|v| {
            !v["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .ok_or_else(|| format!("No exact {kind} entry for {name}."))
}
fn id(c: &Value) -> Result<i32, String> {
    list(c, "ids")
        .next()
        .and_then(|i| i.parse().ok())
        .filter(|&i| i > 0)
        .ok_or_else(|| format!("No confirmed game number for {}.", c["name"]))
}
/// Whether a bot for this item would do this quest and take the item as its reward.
pub(super) fn comes_from(item: &str, quest: &str) -> bool {
    card(item, "item").is_ok_and(|c| {
        c["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(item))
            && id(&c).is_ok()
            && !c["dropsFrom"].is_array()
            && !c["needs"].is_array()
            && list(&c, "quests").next().is_some_and(|q| q.eq_ignore_ascii_case(quest))
    })
}
fn allowed(c: &Value, who: Fighter) -> Result<(), String> {
    for mark in list(c, "marks") {
        match mark {
            "member" if !who.member => return Err(format!("{} is for members only.", c["name"])),
            "rare" => return Err(format!("{} is rare and no longer available.", c["name"])),
            "seasonal" => {
                return Err(format!(
                    "{} is seasonal. Its event isn't confirmed open.",
                    c["name"]
                ));
            }
            _ => {}
        }
    }
    if let Some(n) = c["level"].as_u64()
        && n > u64::from(who.level)
    {
        return Err(format!("{} needs level {n}.", c["name"]));
    }
    Ok(())
}
fn part(s: &str) -> Result<Part, String> {
    let (name, n) = s.rsplit_once(" x").ok_or("Unknown quantity.")?;
    Ok(Part {
        item: name.into(),
        count: n
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or("Unknown quantity.")?,
    })
}
fn game_name(s: &str) -> &str {
    s.split(" (").next().unwrap_or(s)
}
fn danger(c: &Value, who: Fighter) -> (u32, u32) {
    let mut values = list(c, "stats")
        .next()
        .unwrap_or("")
        .split(|x: char| !x.is_ascii_digit())
        .filter_map(|n| n.parse::<u32>().ok());
    (
        values.next().unwrap_or(999).saturating_sub(who.level),
        values.next().unwrap_or(u32::MAX),
    )
}
/// What a shop asks for an item. The wiki writes some names differently on the shop's page and on the
/// item's ("Face Of The Piercer", "Face of The Piercer"), so a miss is looked up again by letters
/// and digits alone, and taken only when one listing fits.
fn price_of<'a>(shop: &'a Value, name: &str) -> Option<&'a str> {
    let priced = || list(shop, "sells").filter_map(|s| s.split_once(" / "));
    if let Some((_, cost)) = priced().find(|(n, _)| *n == name) {
        return Some(cost);
    }
    let bare = |s: &str| {
        s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
    };
    let wanted = bare(name);
    let mut fits = priced().filter(|(n, _)| bare(n) == wanted);
    let (_, cost) = fits.next()?;
    fits.next().is_none().then_some(cost)
}
fn group(s: &str) -> bool {
    s.to_ascii_lowercase().starts_with("ultra ")
}
/// Where an item drops, as (monster, map). An empty map means any map the monster is on. A monster
/// with several versions gives the item only on the maps named in `dropsAt`.
fn drop_sources(c: &Value) -> Vec<(String, String)> {
    let mut sources = vec![];
    for monster in list(c, "dropsFrom") {
        let at: Vec<_> = list(c, "dropsAt")
            .filter_map(|d| d.rsplit_once(" / ").filter(|(m, _)| *m == monster))
            .map(|(m, map)| (m.to_owned(), map.to_owned()))
            .collect();
        if at.is_empty() {
            sources.push((monster.to_owned(), String::new()));
        } else {
            sources.extend(at);
        }
    }
    sources
}
fn fights(sources: &[(String, String)], who: Fighter) -> Result<Vec<ChainStep>, String> {
    let mut picks = vec![];
    for (monster, map) in sources.iter().take(60) {
        if group(monster) {
            continue;
        }
        for c in cards(monster, "monster") {
            if allowed(&c, who).is_err() {
                continue;
            }
            for m in list(&c, "maps")
                .filter(|m| map.is_empty() || m == map)
                .take(8)
            {
                if m.contains(' ') {
                    continue;
                }
                let mut s = ChainStep::new(0, m);
                s.monsters = vec![game_name(monster).into()];
                picks.push((danger(&c, who), s))
            }
        }
    }
    picks.sort_by_key(|p| p.0);
    if picks.is_empty() {
        return Err(if sources.iter().any(|(m, _)| group(m)) {
            "This is a group boss. Bring a group for that fight."
        } else {
            "No confirmed solo fight and map for this drop."
        }
        .into());
    }
    Ok(picks.into_iter().map(|p| p.1).collect())
}
fn quest(c: &Value, who: Fighter) -> Result<Vec<ChainStep>, String> {
    allowed(c, who)?;
    let mut lines = vec![];
    if !c["needs"].is_array() && c["repeat"] == "once" && c["rewards"].is_array() {
        let map = list(c, "maps")
            .find(|m| !m.contains(' '))
            .ok_or("No confirmed quest map.")?;
        let mut s = ChainStep::new(id(c)?, map);
        s.note = c["name"].as_str().unwrap_or_default().into();
        return Ok(vec![s]);
    }
    for need in list(c, "needs") {
        let p = part(need)?;
        let sources: Vec<_> = list(c, "dropsFrom")
            .filter_map(|s| {
                let mut a = s.split(" / ");
                if a.next()? != p.item {
                    return None;
                }
                Some((a.next()?.to_string(), a.next()?.to_string()))
            })
            .collect();
        let mut s = fights(&sources, who)
            .map_err(|why| format!("{} needs {}. {why}", c["name"], p.item))?
            .remove(0);
        s.quest = id(c)?;
        s.note = c["name"].as_str().unwrap_or_default().into();
        s.temp = !cards(&p.item, "item")
            .iter()
            .any(|i| i["ids"].is_array() || i["type"] != "Quest objective");
        s.count = p.count;
        s.item = p.item;
        lines.push(s);
    }
    if lines.is_empty() {
        return Err("No confirmed quest objectives.".into());
    }
    Ok(lines)
}
fn rep(name: &str, rank: u32, who: Fighter) -> Result<Vec<Vec<ChainStep>>, String> {
    struct MakerFacts {
        quests: Vec<crate::aio::facts::QuestFact>,
        by_id: std::collections::HashMap<i32, usize>,
        stories: std::collections::BTreeMap<i32, Vec<i32>>,
    }
    impl crate::aio::facts::Facts for MakerFacts {
        fn quests(&self) -> &[crate::aio::facts::QuestFact] { &self.quests }
        fn quest(&self, id: i32) -> Option<&crate::aio::facts::QuestFact> {
            self.by_id.get(&id).map(|&i| &self.quests[i])
        }
        fn classes(&self) -> &[crate::aio::facts::ClassFact] { &[] }
        fn class(&self, _name: &str) -> Option<&crate::aio::facts::ClassFact> { None }
        fn reputations(&self) -> &[i32] { &[] }
        fn stories(&self) -> &std::collections::BTreeMap<i32, Vec<i32>> { &self.stories }
        fn gold_cap(&self) -> i64 { 100_000_000 }
    }
    let r = ways::FarmBook::shipped()
        .reputations
        .iter()
        .find(|r| r.name == name)
        .ok_or("Unknown reputation.")?;
    let mut scan = Scan::nothing("No story reading");
    scan.level = Reading::Known(who.level);
    scan.member = Reading::Known(who.member);
    let target = Target::Reputation {
        id: r.id.ok_or("Unknown faction number.")?,
        rank,
    };
    let mut quests = Vec::new();
    let mut by_id = std::collections::HashMap::new();
    for farm in &r.farms {
        if let Some(id) = farm.quest
            && !by_id.contains_key(&id)
        {
            by_id.insert(id, quests.len());
            quests.push(crate::aio::facts::QuestFact {
                id,
                slot: 0,
                value: 0,
                ..Default::default()
            });
        }
    }
    let facts = MakerFacts {
        quests,
        by_id,
        stories: std::collections::BTreeMap::new(),
    };
    let chains = ways::chains_for(&target, &scan, &facts)?;
    let mut routes = vec![];
    for chain in chains {
        if let Some(f) = chain.farm {
            let mut lines = f.steps;
            if let Ok(q) = card(&format!("quest {}", lines[0].quest), "quest")
                && allowed(&q, who).is_err()
            {
                continue;
            }
            lines[0].until = Some(Until::Reputation(name.into(), rank));
            for line in &mut lines {
                line.note = r
                    .farms
                    .iter()
                    .find(|f| f.quest == Some(line.quest))
                    .map(|f| f.name.clone())
                    .unwrap_or_default()
            }
            routes.push(lines);
        }
    }
    routes.sort_by_key(|lines| {
        lines
            .iter()
            .filter_map(|s| {
                cards(s.monsters.first()?, "monster")
                    .first()
                    .map(|c| danger(c, who))
            })
            .max()
            .unwrap_or((999, u32::MAX))
    });
    if routes.is_empty() {
        return Err(format!("No open farm for {name}."));
    }
    Ok(routes)
}
fn item(
    name: &str,
    count: u32,
    who: Fighter,
    remaining: &mut usize,
    depth: usize,
) -> Result<Vec<ChainStep>, String> {
    if depth > 6 || *remaining == 0 {
        return Err("Too many linked ingredients to verify.".into());
    }
    *remaining -= 1;
    let c = card(name, "item")?;
    allowed(&c, who)?;
    if let Some(q) = c["during"].as_str() {
        return quest(&card(q, "quest")?, who);
    }
    let reward = match name {
        "Void Aura" => Some("Retrieve Void Auras"),
        "Blood Gem of the Archfiend" => Some("Kiss the Void"),
        _ => None,
    };
    if let Some(q) = reward {
        let mut lines = if name == "Void Aura" {
            rep("Evil", 10, who)?.remove(0)
        } else {
            vec![]
        };
        let mut objectives = quest(&card(q, "quest")?, who)?;
        objectives[0].until = Some(Until::Reward(name.into(), count));
        lines.extend(objectives);
        return Ok(lines);
    }
    if c["dropsFrom"].is_array() {
        let mut s = fights(&drop_sources(&c), who)?.remove(0);
        s.item = name.into();
        s.count = count;
        return Ok(vec![s]);
    }
    if name == "Necrotic Sword of Doom (Sword)" {
        return Err("Doom Heart needs ULTRA Sepulchure, a group boss. You can gather Void Aura for the sword first.".into());
    }
    if !c["needs"].is_array() {
        for source in list(&c, "quests").take(8) {
            let Ok(q) = card(source, "quest") else {
                continue;
            };
            if !list(&q, "rewards").any(|p| part(p).is_ok_and(|p| p.item == name)) {
                continue;
            }
            if let Ok(mut lines) = quest(&q, who) {
                // Where the game offers a choice, this is the one to take.
                if let (Some(last), Ok(reward)) = (lines.last_mut(), id(&c)) {
                    last.reward = reward;
                }
                if q["repeat"] == "day" || q["repeat"] == "once" {
                    if count > 1 {
                        continue;
                    }
                } else {
                    lines[0].until = Some(Until::Reward(name.into(), count));
                }
                return Ok(lines);
            }
        }
    }
    let shop = card(
        list(&c, "shops")
            .next()
            .ok_or_else(|| format!("No verified shop or drop for {name}."))?,
        "shop",
    )?;
    allowed(&shop, who)?;
    let costs = price_of(&shop, name).ok_or("This shop has no matching price.")?;
    let mut lines = vec![];
    let mut eats = vec![];
    let mut price = 0;
    for cost in costs.split(", ") {
        let p = part(cost)?;
        match p.item.as_str() {
            "AC" | "ACs" => return Err("That purchase costs ACs.".into()),
            "Gold" => price = u64::from(p.count),
            _ => {
                lines.extend(item(
                    &p.item,
                    p.count.checked_mul(count).ok_or("Too many parts.")?,
                    who,
                    remaining,
                    depth + 1,
                )?);
                eats.push(p)
            }
        }
    }
    let mut s = ChainStep::new(0, list(&shop, "maps").next().ok_or("Unknown shop map.")?);
    let shop = id(&shop)?;
    s.action = Some(if eats.is_empty() {
        ChainAction::Buy {
            shop,
            item: name.into(),
            count,
            price: Some(price),
            ac: false,
        }
    } else {
        ChainAction::Merge {
            shop,
            item: name.into(),
            count,
            eats,
            price: Some(price),
            ac: false,
        }
    });
    lines.push(s);
    Ok(lines)
}
pub fn plan(goal: Goal, who: Fighter) -> Result<Route, String> {
    let n = goal.count;
    let name = &goal.name;
    if n == 0 || name.is_empty() || name.len() > 240 || name.chars().any(char::is_control) {
        return Err("Invalid goal name or count.".into());
    }
    if goal.kind == Kind::Level && !matches!(name.as_str(), "Level" | "Gold") {
        return Err("Choose level or gold.".into());
    }
    let mut ways = match goal.kind {
        Kind::Level | Kind::Class => {
            let mut spots: Vec<_> = SpotBook::shipped()?
                .spots()
                .iter()
                .filter(|s| s.fits(who) && s.quest.is_none())
                .collect();
            spots.sort_by_key(|s| s.monster_levels.iter().max().copied().unwrap_or(999));
            spots
                .into_iter()
                .map(|spot| {
                    let mut s = ChainStep::new(0, &spot.map);
                    s.cell.clone_from(&spot.room);
                    s.pad.clone_from(&spot.pad);
                    s.monsters.clone_from(&spot.monsters);
                    let mut lines = vec![];
                    if goal.kind == Kind::Class {
                        s.rank = n;
                        if name != "Current class" {
                            let mut wear = ChainStep::new(0, "");
                            wear.action = Some(ChainAction::Wear { item: name.clone() });
                            lines.push(wear)
                        }
                    } else {
                        s.until = Some(if name == "Gold" {
                            Until::Gold(n)
                        } else {
                            Until::Level(n)
                        })
                    }
                    lines.push(s);
                    lines
                })
                .collect()
        }
        Kind::Reputation => rep(name, n, who)?,
        Kind::Quest | Kind::Daily => {
            let story = name.strip_prefix("Story to ");
            let c = card(story.unwrap_or(name), "quest")?;
            allowed(&c, who)?;
            if n > 1 {
                return Err("For repeat quests, choose the reward and how many you want.".into());
            }
            let mut lines = quest(&c, who)?;
            if story.is_some() {
                let mut step = c.clone();
                let mut seen = std::collections::BTreeSet::new();
                loop {
                    let Some(prev) = list(&step, "after").next().map(str::to_string) else {
                        break;
                    };
                    if !seen.insert(id(&step)?) || seen.len() > 32 {
                        return Err("The story order isn't clear.".into());
                    }
                    let prior = card(&prev, "quest")?;
                    let mut before = quest(&prior, who)?;
                    before.append(&mut lines);
                    lines = before;
                    step = prior;
                }
            }
            if let Some(rank) = list(&c, "ranks").next()
                && let Some((r, n)) = rank.rsplit_once(' ')
            {
                let mut before = rep(r, n.parse().map_err(|_| "Check the rank.")?, who)?.remove(0);
                before.append(&mut lines);
                lines = before
            }
            vec![lines]
        }
        Kind::Boss => {
            if n > 100 {
                return Err("Choose up to 100 fights.".into());
            }
            fights(&[(name.clone(), String::new())], who)?
                .into_iter()
                .map(|s| vec![s; n as usize])
                .collect()
        }
        Kind::Item | Kind::Merge => vec![item(name, n, who, &mut 32, 0)?],
    };
    if ways.is_empty() {
        return Err("No safe place is known for this level.".into());
    }
    let steps = ways.remove(0);
    if ways.is_empty()
        && matches!(goal.kind, Kind::Quest | Kind::Daily | Kind::Item)
        && !goal.name.starts_with("Story to ")
    {
        let mut alternate = steps.clone();
        for s in &mut alternate {
            if s.quest == 0 || s.item.is_empty() {
                continue;
            }
            let Ok(q) = card(&format!("quest {}", s.quest), "quest") else {
                continue;
            };
            let places = list(&q, "dropsFrom")
                .filter_map(|d| {
                    let mut fields = d.split(" / ");
                    let item = fields.next()?;
                    let monster = fields.next()?;
                    let map = fields.next()?;
                    (item == s.item && map != s.map).then(|| (monster.to_owned(), map.to_owned()))
                })
                .collect::<Vec<_>>();
            if !places.is_empty()
                && let Ok(other) = fights(&places, who)
            {
                s.map.clone_from(&other[0].map);
                s.monsters.clone_from(&other[0].monsters)
            }
        }
        if alternate != steps {
            ways.push(alternate)
        }
    }
    if goal.kind == Kind::Item
        && steps.len() == 1
        && steps[0].quest == 0
        && steps[0].action.is_none()
    {
        let c = card(name, "item")?;
        for mut s in fights(&drop_sources(&c), who)?.into_iter().skip(1).take(8) {
            s.count = n;
            s.item = name.clone();
            if s != steps[0] {
                ways.push(vec![s])
            }
        }
    }
    build(&goal.title(), steps.clone(), Settings::default())?;
    Ok(Route {
        goal,
        steps,
        alternatives: ways,
    })
}

/// Check edits against the same sources as the first pick. A change of quantity
/// is allowed, but it cannot silently turn a hunt into an unrelated quest.
pub fn check_route(r: &Route, who: Fighter) -> Result<(), String> {
    let original = plan(r.goal.clone(), who)?;
    let same = |a: &ChainStep, b: &ChainStep| {
        a.quest == b.quest
            && a.map.eq_ignore_ascii_case(&b.map)
            && a.monsters == b.monsters
            && a.item == b.item
            && a.action == b.action
    };
    for s in &r.steps {
        if original
            .steps
            .iter()
            .chain(original.alternatives.iter().flatten())
            .any(|b| same(s, b))
        {
            continue;
        }
        if s.quest > 0 {
            let q = card(&format!("quest {}", s.quest), "quest")?;
            if quest(&q, who)?.iter().any(|b| same(s, b)) {
                continue;
            }
        }
        if s.quest == 0 && s.action.is_none() && s.monsters.len() == 1 {
            let sources = if s.item.is_empty() {
                vec![(s.monsters[0].clone(), s.map.clone())]
            } else {
                let c = card(&s.item, "item")?;
                allowed(&c, who)?;
                drop_sources(&c)
                    .into_iter()
                    .filter(|(_, map)| map.is_empty() || *map == s.map)
                    .map(|(m, _)| (m, s.map.clone()))
                    .collect()
            };
            if fights(&sources, who)?
                .iter()
                .any(|b| b.monsters == s.monsters)
            {
                continue;
            }
        }
        return Err(format!(
            "Cannot verify {} in /join {}. Choose a listed place.",
            s.monsters.join(", "),
            s.map
        ));
    }
    Ok(())
}

/// Prefer a known setup for the fight, then a higher rank, then the class in use. A class far
/// behind the best one owned in rank or enhancement comes last, whatever its setup.
/// Counts only stand for class points when the worn class confirms the reading.
pub fn class_for(bot: &crate::Bot, boss: bool) -> Option<String> {
    use crate::engine::skill_rules::suggest::{Fight, built_in};
    let p = bot.player_snapshot();
    let inv = bot.state.inventory_list();
    let fight = if boss { Fight::Boss } else { Fight::Farm };
    if !inv.iter().any(|i| {
        i.name.eq_ignore_ascii_case(&p.class_name)
            && crate::aio::rank_of_points(i64::from(i.qty)) as i32 == p.class_rank
    }) {
        return None;
    }
    let classes = || inv.iter().filter(|i| i.category.eq_ignore_ascii_case("Class") && (!i.member || p.member));
    let rank_of = |i: &crate::state::SimpleItem| crate::aio::rank_of_points(i64::from(i.qty)) as i32;
    let top_rank = classes().map(rank_of).max()?;
    let top_enh = classes().map(|i| i.enh_level).max()?;
    classes()
        .filter_map(|i| {
            let rank = rank_of(i);
            let grown = rank + 3 >= top_rank && i.enh_level + 10 >= top_enh;
            let score = built_in()
                .iter()
                .filter(|s| {
                    s.min_rank <= rank
                        && s.profile.matches_class(&i.name)
                        && (s.fights.is_empty() || s.fights.contains(&fight))
                })
                .map(|s| (grown, !s.fights.is_empty(), rank, i.equipped))
                .max()?;
            Some((score, i.name.clone()))
        })
        .max()
        .map(|(_, name)| name)
}

pub fn measured_gold_minutes(
    book: &crate::aio::times::TimeBook,
    have: i64,
    goal: u32,
) -> Option<u32> {
    use crate::aio::goals::{GoalKind, Goals};
    let mut scan = Scan::nothing("Only the gold balance is known.");
    scan.gold = Reading::Known(have);
    let mut goals = Goals::default();
    goals
        .add(GoalKind::Gold {
            amount: i64::from(goal),
        })
        .ok()?;
    let mut plan = crate::aio::plan::plan(&scan, &goals, &CsvFacts::default());
    book.fill(&mut plan, &scan);
    plan.steps.first()?.time.takes
}
