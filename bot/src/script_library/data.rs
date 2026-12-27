//! Reference data for the activity templates: quests, items, monsters by map, drops seen in
//! community scripts, and shops seen in them. Read from the owner's CSV files in
//! `~/Documents/BeastQuest/Data/` when there are any (`scripts/import-reference-data.ts` copies
//! them there), else from the lists inside the app (`scripts/aqw-wiki/lists.ts` makes those from the
//! AQW Wiki, CC BY-SA 3.0; see `bot/data/aio/CREDITS.md`). Nothing here asks the game server for
//! anything.

use crate::home_path::HomeDisplay;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Files the importer writes, all required.
pub const QUESTS_CSV: &str = "quests.csv";
pub const ITEMS_CSV: &str = "items.csv";
pub const MONSTERS_CSV: &str = "monsters-by-map.csv";
pub const DROPS_CSV: &str = "drops-from-scripts.csv";
pub const SHOPS_CSV: &str = "shops.csv";
const MAX_CSV_BYTES: u64 = 32 * 1024 * 1024;
const ALL_CSV: [&str; 5] = [QUESTS_CSV, ITEMS_CSV, MONSTERS_CSV, DROPS_CSV, SHOPS_CSV];

/// The lists inside the app: "=name" lines, each followed by that list.
static SHIPPED: &[u8] = include_bytes!("../../data/lists.gz");

/// One of the lists inside the app.
fn shipped(name: &str) -> Result<String, String> {
    use std::io::Read;
    let mut text = String::new();
    flate2::read::GzDecoder::new(SHIPPED)
        .take(MAX_CSV_BYTES)
        .read_to_string(&mut text)
        .map_err(|e| format!("the lists in the app could not be read ({e})"))?;
    let body = text
        .strip_prefix(&format!("={name}\n"))
        .or_else(|| text.split_once(&format!("\n={name}\n")).map(|(_, rest)| rest))
        .ok_or_else(|| format!("the app has no list {name}"))?;
    Ok(body.split_once("\n=").map_or(body, |(list, _)| list).to_owned())
}

/// Whether `dir` holds any of the lists.
fn has_lists(dir: &Path) -> bool {
    ALL_CSV.iter().any(|f| dir.join(f).symlink_metadata().is_ok())
}

/// The text of one list: the owner's file in `dir`, or the app's own when `dir` holds none of
/// the lists. The two are never mixed, so a file missing beside others is still an error.
pub(crate) fn list_text(dir: &Path, name: &str) -> Result<String, String> {
    if !has_lists(dir) {
        return shipped(name);
    }
    let path = dir.join(name);
    let meta = std::fs::metadata(&path).map_err(|_| {
        format!(
            "{name} is missing from {}. Remove the other lists there to use the ones in the app.",
            dir.shown()
        )
    })?;
    if meta.len() > MAX_CSV_BYTES {
        return Err(format!("{name} is larger than 32 MB; refused"));
    }
    super::files::read_text_limited(&path, MAX_CSV_BYTES).map_err(|e| format!("{name}: {e}"))
}

/// `~/Documents/BeastQuest/Data`, next to the Scripts library.
pub fn default_data_dir() -> PathBuf {
    super::default_library_root()
        .parent()
        .map(|p| p.join("Data"))
        .unwrap_or_else(|| PathBuf::from("Data"))
}

/// One "Name xN" part of a quest's requirements or rewards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemCount {
    pub name: String,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestRow {
    pub id: i32,
    pub name: String,
    pub member: bool,
    pub level: u32,
    pub once: bool,
    pub requirements: Vec<ItemCount>,
    pub rewards: Vec<ItemCount>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemRow {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub member: bool,
    pub ac: bool,
    pub temp: bool,
    /// Most of this item one inventory slot holds, from the optional `max_stack` column. `None`
    /// when the column is missing, empty or zero.
    pub max_stack: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropRow {
    pub map: String,
    pub monster: String,
    pub item: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShopRow {
    pub id: i32,
    pub maps: Vec<String>,
    pub items_seen: Vec<String>,
    pub example_source: String,
}

impl ShopRow {
    /// Shops a community script opened with a merge call are named "...Merge" in the source.
    pub fn looks_like_merge(&self) -> bool {
        self.example_source.to_ascii_lowercase().contains("merge")
    }

    /// "Shop 16 (yulgar)", without the script it was seen in.
    pub fn place(&self) -> String {
        let maps = if self.maps.is_empty() {
            "unknown map".to_string()
        } else {
            self.maps.join(", ")
        };
        format!("Shop {} ({maps})", self.id)
    }

    pub fn label(&self) -> String {
        let place = self.place();
        let src = self
            .example_source
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim_end_matches(".cs");
        if src.is_empty() {
            place
        } else {
            format!("{place} - {src}")
        }
    }
}

/// All reference data, indexed for the templates.
#[derive(Clone, Debug, Default)]
pub struct RefData {
    /// Where the lists came from; empty for the ones in the app.
    pub dir: PathBuf,
    pub quests: BTreeMap<i32, QuestRow>,
    pub items: Vec<ItemRow>,
    items_by_name: HashMap<String, usize>,
    /// Max stack by item name; `None` where rows with that name disagree or one has none.
    stack_by_name: HashMap<String, Option<u32>>,
    /// Names that two or more items carry and two or more quests ask for.
    shared_names: HashSet<String>,
    pub monsters_by_map: BTreeMap<String, Vec<String>>,
    pub drops: Vec<DropRow>,
    pub shops: Vec<ShopRow>,
}

pub(super) fn key(s: &str) -> String {
    s.trim().to_lowercase()
}

fn shared_names(quests: &BTreeMap<i32, QuestRow>, items: &[ItemRow]) -> HashSet<String> {
    let mut ids: HashMap<String, HashSet<i64>> = HashMap::new();
    for i in items {
        ids.entry(key(&i.name)).or_default().insert(i.id);
    }
    let mut asking: HashMap<String, u32> = HashMap::new();
    for q in quests.values() {
        for name in q.requirements.iter().map(|r| key(&r.name)).collect::<HashSet<_>>() {
            *asking.entry(name).or_default() += 1;
        }
    }
    asking.retain(|name, quests| *quests > 1 && ids.get(name).is_some_and(|i| i.len() > 1));
    asking.into_keys().collect()
}

/// Keep the first spelling in display order with one membership lookup per name.
pub(super) fn distinct_by<'a, K: Eq + std::hash::Hash>(
    names: impl Iterator<Item = &'a str>,
    key: impl Fn(&'a str) -> K,
) -> impl Iterator<Item = &'a str> {
    let mut seen = HashSet::new();
    names.filter(move |&name| seen.insert(key(name)))
}

impl RefData {
    /// Reads every list in `dir`, or the ones in the app when it holds none (see [`list_text`]).
    pub fn load(dir: &Path) -> Result<Self, String> {
        let read = |name: &str| -> Result<Vec<Vec<String>>, String> {
            parse_csv(&list_text(dir, name)?).map_err(|e| format!("{name}: {e}"))
        };
        let mut data = Self::from_tables(
            read(QUESTS_CSV)?,
            read(ITEMS_CSV)?,
            read(MONSTERS_CSV)?,
            read(DROPS_CSV)?,
            read(SHOPS_CSV)?,
        )?;
        if has_lists(dir) {
            data.dir = dir.to_path_buf();
        }
        Ok(data)
    }

    /// Builds the indexes from parsed tables (header row first). Pure, for tests.
    pub fn from_tables(
        quests: Vec<Vec<String>>,
        items: Vec<Vec<String>>,
        monsters: Vec<Vec<String>>,
        drops: Vec<Vec<String>>,
        shops: Vec<Vec<String>>,
    ) -> Result<Self, String> {
        let mut data = RefData::default();
        let q = Table::new("quests.csv", quests, &["quest_id", "name", "member", "level", "once", "requirements", "rewards"])?;
        for r in q.rows() {
            let Ok(id) = q.get(r, "quest_id").parse::<i32>() else {
                continue;
            };
            data.quests.insert(
                id,
                QuestRow {
                    id,
                    name: q.get(r, "name").to_string(),
                    member: q.get(r, "member") == "true",
                    level: q.get(r, "level").parse().unwrap_or(0),
                    once: q.get(r, "once") == "true",
                    requirements: parse_item_counts(q.get(r, "requirements")),
                    rewards: parse_item_counts(q.get(r, "rewards")),
                },
            );
        }
        let it = Table::new("items.csv", items, &["item_id", "name", "type", "member", "ac", "temp"])?;
        for r in it.rows() {
            let Ok(id) = it.get(r, "item_id").parse::<i64>() else {
                continue;
            };
            let flag = |c: &str| matches!(it.get(r, c), "1" | "true");
            let row = ItemRow {
                id,
                name: it.get(r, "name").to_string(),
                kind: it.get(r, "type").to_string(),
                member: flag("member"),
                ac: flag("ac"),
                temp: flag("temp"),
                max_stack: it.get(r, "max_stack").trim().parse::<u32>().ok().filter(|&n| n > 0),
            };
            // Every row counts: a row with no stack under a shared name makes the stack unknown.
            let stack = row.max_stack;
            data.stack_by_name
                .entry(key(&row.name))
                .and_modify(|s| {
                    if *s != stack {
                        *s = None;
                    }
                })
                .or_insert(stack);
            data.items_by_name.entry(key(&row.name)).or_insert(data.items.len());
            data.items.push(row);
        }
        data.shared_names = shared_names(&data.quests, &data.items);
        let m = Table::new("monsters-by-map.csv", monsters, &["map", "monster"])?;
        let mut by_map: HashMap<String, Vec<&str>> = HashMap::new();
        for r in m.rows() {
            let map = key(m.get(r, "map"));
            let mon = m.get(r, "monster").trim();
            if map.is_empty() || mon.is_empty() {
                continue;
            }
            by_map.entry(map).or_default().push(mon);
        }
        for (map, names) in by_map {
            let unique = distinct_by(names.into_iter(), |s| s);
            data.monsters_by_map
                .insert(map, unique.map(str::to_owned).collect());
        }
        let d = Table::new("drops-from-scripts.csv", drops, &["map", "monster", "item_or_objective"])?;
        for r in d.rows() {
            data.drops.push(DropRow {
                map: key(d.get(r, "map")),
                monster: d.get(r, "monster").trim().to_string(),
                item: d.get(r, "item_or_objective").trim().to_string(),
            });
        }
        let s = Table::new("shops.csv", shops, &["shop_id", "maps", "items_seen", "example_source"])?;
        for r in s.rows() {
            let Ok(id) = s.get(r, "shop_id").parse::<i32>() else {
                continue;
            };
            data.shops.push(ShopRow {
                id,
                maps: split_list(s.get(r, "maps")),
                items_seen: split_list(s.get(r, "items_seen")),
                example_source: s.get(r, "example_source").to_string(),
            });
        }
        Ok(data)
    }

    pub fn item(&self, name: &str) -> Option<&ItemRow> {
        self.items_by_name.get(&key(name)).map(|&i| &self.items[i])
    }

    /// The max stack of the item named `name`, only when every row with that name has the same
    /// one. Names the table holds with different stacks, or with a blank stack on any row (several
    /// items share a name), give `None`, so nothing is warned on a guess.
    pub fn max_stack(&self, name: &str) -> Option<u32> {
        self.stack_by_name.get(&key(name)).copied().flatten()
    }

    /// Whether several items carry this name and several quests ask for it. A drop place recorded
    /// under such a name alone does not say which quest it is about.
    pub fn shared_name(&self, item: &str) -> bool {
        self.shared_names.contains(&key(item))
    }

    pub fn item_by_id(&self, id: i64) -> Option<&ItemRow> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn quest(&self, id: i32) -> Option<&QuestRow> {
        self.quests.get(&id)
    }

    /// Monsters seen on `map` in community scripts.
    pub fn monsters_on(&self, map: &str) -> &[String] {
        self.monsters_by_map
            .get(&key(map))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Where an item drops: the player's own table, or the shipped story drops when it says nothing.
    pub fn drop_sources(&self, item: &str) -> Vec<&DropRow> {
        let k = key(item);
        let own: Vec<&DropRow> = self.drops.iter().filter(|d| key(&d.item) == k).collect();
        if own.is_empty() { super::story_drops::sources(item).iter().collect() } else { own }
    }

    /// Items seen dropping from a monster on a map.
    pub fn drops_of(&self, map: &str, monster: &str) -> Vec<&str> {
        let (m, mon) = (key(map), key(monster));
        self.drops
            .iter()
            .filter(|d| d.map == m && key(&d.monster) == mon)
            .map(|d| d.item.as_str())
            .collect()
    }

    /// Quests that give `item` as a reward.
    pub fn quests_rewarding(&self, item: &str) -> Vec<&QuestRow> {
        let k = key(item);
        self.quests
            .values()
            .filter(|q| q.rewards.iter().any(|r| key(&r.name) == k))
            .collect()
    }

    /// Quests whose name contains every word of `text`, best (shortest name) first.
    pub fn search_quests(&self, text: &str, limit: usize) -> Vec<&QuestRow> {
        let words: Vec<String> = text.split_whitespace().map(key).collect();
        if words.is_empty() {
            return Vec::new();
        }
        if let Ok(id) = text.trim().parse::<i32>() {
            return self.quest(id).into_iter().collect();
        }
        let mut hits: Vec<&QuestRow> = self
            .quests
            .values()
            .filter(|q| {
                let n = key(&q.name);
                words.iter().all(|w| n.contains(w.as_str()))
            })
            .collect();
        hits.sort_by_key(|q| (q.name.len(), q.id));
        hits.truncate(limit);
        hits
    }

    /// Maps whose name starts with `text` (case ignored).
    pub fn search_maps(&self, text: &str, limit: usize) -> Vec<&str> {
        let k = key(text);
        self.monsters_by_map
            .keys()
            .filter(|m| m.starts_with(&k))
            .take(limit)
            .map(String::as_str)
            .collect()
    }

    pub fn shop(&self, id: i32) -> Option<&ShopRow> {
        self.shops.iter().find(|s| s.id == id)
    }

    /// Shops that look like merge shops, for the planner's list.
    pub fn merge_shops(&self) -> Vec<&ShopRow> {
        self.shops.iter().filter(|s| s.looks_like_merge()).collect()
    }
}

/// "Name x3; Other x1" into parts. A part without " xN" counts once.
pub fn parse_item_counts(text: &str) -> Vec<ItemCount> {
    text.split("; ")
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                return None;
            }
            match part.rsplit_once(" x") {
                Some((name, n)) if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() => {
                    Some(ItemCount {
                        name: name.trim().to_string(),
                        count: n.parse().unwrap_or(1),
                    })
                }
                _ => Some(ItemCount {
                    name: part.to_string(),
                    count: 1,
                }),
            }
        })
        .collect()
}

fn split_list(text: &str) -> Vec<String> {
    text.split(';')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

struct Table {
    name: &'static str,
    cols: HashMap<String, usize>,
    rows: Vec<Vec<String>>,
}

impl Table {
    fn new(name: &'static str, mut rows: Vec<Vec<String>>, need: &[&str]) -> Result<Self, String> {
        if rows.is_empty() {
            return Err(format!("{name} is empty"));
        }
        let header = rows.remove(0);
        let cols: HashMap<String, usize> = header
            .iter()
            .enumerate()
            .map(|(i, h)| (h.trim().trim_start_matches('\u{feff}').to_string(), i))
            .collect();
        for n in need {
            if !cols.contains_key(*n) {
                return Err(format!("{name} has no \"{n}\" column"));
            }
        }
        Ok(Self { name, cols, rows })
    }

    fn rows(&self) -> std::ops::Range<usize> {
        0..self.rows.len()
    }

    fn get(&self, row: usize, col: &str) -> &str {
        let _ = self.name;
        self.cols
            .get(col)
            .and_then(|&i| self.rows[row].get(i))
            .map(String::as_str)
            .unwrap_or("")
    }
}

/// A small CSV reader: commas, double-quoted fields with "" escapes, LF or CRLF line ends.
pub fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut line = 1usize;
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push(c);
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                line += 1;
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if quoted {
        return Err(format!("a quoted field never ends (line {line})"));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

#[cfg(test)]
pub(crate) fn sample() -> RefData {
    let t = |s: &str| parse_csv(s).unwrap();
    RefData::from_tables(
        t("\"quest_id\",\"name\",\"member\",\"level\",\"once\",\"slot\",\"value\",\"faction_id\",\"faction_rep\",\"gold\",\"xp\",\"requirements\",\"rewards\"\n\
           \"3\",\"Chipped Tooth\",\"false\",\"1\",\"false\",\"-1\",\"0\",\"1\",\"0\",\"100\",\"100\",\"Chipped Tooth x10\",\"Small Skull x1\"\n\
           \"7\",\"Zorbak's Reward\",\"false\",\"1\",\"false\",\"-1\",\"0\",\"1\",\"0\",\"200\",\"100\",\"Small Skull x8\",\"Bone Sword x1; Bone Shield x1\"\n\
           \"40\",\"Slime Sample\",\"false\",\"3\",\"true\",\"5\",\"1\",\"1\",\"0\",\"0\",\"0\",\"\",\"\"\n"),
        t("\"item_id\",\"name\",\"type\",\"member\",\"ac\",\"temp\",\"max_stack\",\"link\",\"file\",\"meta\"\n\
           \"100\",\"Chipped Tooth\",\"Item\",\"0\",\"0\",\"1\",\"10\",\"\",\"\",\"\"\n\
           \"101\",\"Small Skull\",\"Item\",\"0\",\"0\",\"0\",\"8\",\"\",\"\",\"\"\n\
           \"102\",\"Bone Sword\",\"Sword\",\"0\",\"0\",\"0\",\"1\",\"\",\"\",\"\"\n\
           \"103\",\"Bone Shield\",\"Item\",\"0\",\"0\",\"0\",\"1\",\"\",\"\",\"\"\n\
           \"104\",\"Shadow Shard\",\"Item\",\"0\",\"0\",\"0\",\"500\",\"\",\"\",\"\"\n\
           \"105\",\"Twin Badge\",\"Item\",\"0\",\"0\",\"0\",\"5\",\"\",\"\",\"\"\n\
           \"106\",\"Twin Badge\",\"Item\",\"0\",\"0\",\"0\",\"20\",\"\",\"\",\"\"\n\
           \"107\",\"Loose Gem\",\"Item\",\"0\",\"0\",\"0\",\"\",\"\",\"\",\"\"\n"),
        t("\"map\",\"monster\"\n\"farm\",\"Skeleton\"\n\"farm\",\"Slime\"\n\"shadowfall\",\"Shadow Warrior\"\n"),
        t("\"map\",\"monster\",\"item_or_objective\"\n\"farm\",\"Skeleton\",\"Chipped Tooth\"\n\"shadowfall\",\"Shadow Warrior\",\"Shadow Shard\"\n"),
        t("\"shop_id\",\"maps\",\"items_seen\",\"source_count\",\"example_source\"\n\
           \"10\",\"battleon\",\"Baby Red Dragon\",\"2\",\"auqw__Scripts/Other/FarmJoeKits/1MemberFarmsKit.cs\"\n\
           \"55\",\"shadowfall\",\"Shadow Blade; #9001\",\"3\",\"auqw__Scripts/Other/MergeShops/ShadowMerge.cs\"\n"),
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_reads_quotes_escapes_and_line_ends() {
        let rows = parse_csv("\"a\",\"b \"\"q\"\"\",c\r\n\"x,y\",,\"multi\nline\"\n").unwrap();
        assert_eq!(rows, vec![
            vec!["a".to_string(), "b \"q\"".into(), "c".into()],
            vec!["x,y".into(), "".into(), "multi\nline".into()],
        ]);
        assert!(parse_csv("\"open").is_err());
    }

    #[test]
    fn item_counts_split_names_and_numbers() {
        assert_eq!(parse_item_counts("Small Skull x8; Box x Two; Gem x12"), vec![
            ItemCount { name: "Small Skull".into(), count: 8 },
            ItemCount { name: "Box x Two".into(), count: 1 },
            ItemCount { name: "Gem".into(), count: 12 },
        ]);
        assert!(parse_item_counts("").is_empty());
    }

    #[test]
    fn indexes_answer_the_template_questions() {
        let d = sample();
        assert_eq!(d.quest(7).unwrap().rewards.len(), 2);
        assert!(d.item("chipped tooth").unwrap().temp);
        assert_eq!(d.monsters_on("FARM"), ["Skeleton", "Slime"]);
        assert_eq!(d.drop_sources("Shadow Shard")[0].map, "shadowfall");
        assert_eq!(d.quests_rewarding("Bone Shield")[0].id, 7);
        assert_eq!(d.search_quests("tooth", 5)[0].id, 3);
        assert_eq!(d.merge_shops().len(), 1);
        assert!(d.shop(55).unwrap().label().contains("ShadowMerge"));
    }

    #[test]
    fn the_players_own_drops_win_over_the_shipped_story_drops() {
        let item = "Abel's Test Passed";
        let mut d = sample();
        let shipped = d.drop_sources(item);
        assert_eq!((shipped[0].map.as_str(), shipped[0].monster.as_str()), ("icedungeon", "Abel"));
        d.drops.push(DropRow { map: "farm".into(), monster: "Slime".into(), item: item.into() });
        let own = d.drop_sources(item);
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].map, "farm");
    }

    #[test]
    fn duplicate_checks_do_not_compare_every_pair_of_monsters() {
        use std::cell::Cell;

        struct Counted<'a>(&'a str, &'a Cell<usize>);
        impl PartialEq for Counted<'_> {
            fn eq(&self, other: &Self) -> bool {
                self.1.set(self.1.get() + 1);
                self.0 == other.0
            }
        }
        impl Eq for Counted<'_> {}
        impl std::hash::Hash for Counted<'_> {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                std::hash::Hash::hash(self.0, state);
            }
        }
        let names: Vec<_> = (0..4096).map(|i| format!("Monster {i}")).collect();
        let checks = Cell::new(0);
        let twice = names.iter().chain(&names).map(String::as_str);
        let unique: Vec<_> = distinct_by(twice, |s| Counted(s, &checks)).collect();
        assert_eq!(unique, names);
        assert!(checks.get() < names.len() * 16);
    }

    #[test]
    fn max_stack_is_read_and_left_out_when_names_disagree() {
        let d = sample();
        assert_eq!(d.item("Shadow Shard").unwrap().max_stack, Some(500));
        assert_eq!(d.max_stack("shadow shard"), Some(500));
        assert_eq!(d.max_stack("Twin Badge"), None, "two rows, two stacks: no guess");
        assert_eq!(d.item("Loose Gem").unwrap().max_stack, None);
        assert_eq!(d.max_stack("Loose Gem"), None);
        assert_eq!(d.max_stack("Not In The Table"), None);
        // A blank stack under a shared name makes it unknown, in either order.
        let t = |s: &str| parse_csv(s).unwrap();
        let shared = |rows: &str| {
            RefData::from_tables(
                t("quest_id,name,member,level,once,requirements,rewards\n"),
                t(&format!("item_id,name,type,member,ac,temp,max_stack\n{rows}")),
                t("map,monster\n"),
                t("map,monster,item_or_objective\n"),
                t("shop_id,maps,items_seen,example_source\n"),
            )
            .unwrap()
        };
        assert_eq!(shared("1,Cut Gem,Item,0,0,0,10\n2,Cut Gem,Item,0,0,0,\n").max_stack("Cut Gem"), None);
        assert_eq!(shared("2,Cut Gem,Item,0,0,0,\n1,Cut Gem,Item,0,0,0,10\n").max_stack("Cut Gem"), None);
        assert_eq!(shared("1,Cut Gem,Item,0,0,0,10\n2,cut gem,Item,0,0,0,10\n").max_stack("Cut Gem"), Some(10));
        // An items table without the column still loads.
        let old = RefData::from_tables(
            t("quest_id,name,member,level,once,requirements,rewards\n"),
            t("item_id,name,type,member,ac,temp\n1,Old Row,Item,0,0,0\n"),
            t("map,monster\n"),
            t("map,monster,item_or_objective\n"),
            t("shop_id,maps,items_seen,example_source\n"),
        )
        .unwrap();
        assert_eq!(old.item("Old Row").unwrap().max_stack, None);
        assert_eq!(old.max_stack("Old Row"), None);
    }

    #[test]
    fn missing_columns_are_named() {
        let err = RefData::from_tables(
            parse_csv("\"id\"\n").unwrap(),
            vec![],
            vec![],
            vec![],
            vec![],
        )
        .unwrap_err();
        assert!(err.contains("quest_id"), "{err}");
    }
}
