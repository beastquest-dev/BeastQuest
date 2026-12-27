//! The item index file, its join to library entries, the lexical build and its refresh. Every
//! script, title and path here is written for these tests.

use super::*;
use crate::script_library::data::{RefData, parse_csv};
use crate::script_library::{ScriptIndex, SourceRepo};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(crate) fn sha(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

/// An index in the indexer's own format.
pub(crate) fn sample_json() -> String {
    format!(
        r#"{{
  "version": 1,
  "generator": "skua-runner 1.0.0 --index",
  "generated": "2026-12-21T00:00:00Z",
  "scripts_root": "auqw__Scripts",
  "tables": {{"quests": true, "items": true, "shops": true}},
  "counts": {{"files": 4, "runnable": 3, "indexed": 3, "failed": 0, "with_item_direct": 2, "with_item": 3, "with_quantity": 1, "unknown_values": 2}},
  "scripts": [
    {{"file": "Pyre/EmberFarm.cs", "sha256": "{}", "class": "EmberFarm",
      "items": [
        {{"name": "Ember Essence", "via": ["kill", "drop", "goal", "inventory"], "helper": null}},
        {{"name": "Ash Essence", "via": ["kill", "goal"], "helper": null}}
      ],
      "maps": ["pyre"], "monsters": ["Ember Guard"], "quests": [9001], "shops": [], "merge_shops": [],
      "includes": ["Kit.cs", "Pyre/PyreKit.cs"],
      "quantities": [
        {{"item": "Ember Essence", "qty": 300, "from": "default", "where": "EmberFarm.Embers", "line": 23}},
        {{"item": "Soot Essence", "qty": 300, "from": "default", "where": "EmberFarm.Soot", "line": 40}},
        {{"item": "Twin Badge", "qty": 900, "from": "literal", "where": "EmberFarm.Badges", "line": 50}}
      ],
      "unknown": 2}},
    {{"file": "Aura/AuraCollector.cs", "sha256": "{}",
      "items": [{{"name": "Void Aura", "via": ["goal", "quest_reward", "some_future_way"], "helper": "AuraKit.Collect"}}],
      "quantities": []}},
    {{"file": "../escape.cs", "sha256": "{}", "items": [{{"name": "Bad", "via": ["drop"]}}]}},
    {{"file": "Bad/Hash.cs", "sha256": "not-a-hash", "items": []}}
  ]
}}"#,
        sha(1),
        sha(2),
        sha(3)
    )
}

pub(crate) fn sample_data() -> RefData {
    let t = |s: &str| parse_csv(s).unwrap();
    RefData::from_tables(
        t("quest_id,name,member,level,once,requirements,rewards\n9001,Light the Pyre,0,1,0,,Pyre Token x1\n"),
        t("item_id,name,type,member,ac,temp,max_stack\n\
           70001,Ember Essence,Item,0,0,0,50\n\
           70002,Soot Essence,Item,0,0,0,300\n\
           70003,Void Aura,Item,0,0,0,7500\n\
           1,Twin Badge,Item,0,0,0,5\n\
           2,Twin Badge,Item,0,0,0,1000\n\
           70004,Pyre Token,Item,0,0,0,10\n"),
        t("map,monster\n"),
        t("map,monster,item_or_objective\n"),
        t("shop_id,maps,items_seen,example_source\n"),
    )
    .unwrap()
}

fn entry(id: &str, format: ScriptFormat, path: &str, sha256: String) -> IndexEntry {
    let raw = format!(
        r#"{{"id":"{id}","title":"{id}","format":"{}","path":"{path}","sha256":"{sha256}"}}"#,
        match format {
            ScriptFormat::SkuaCs => "skua-cs",
            ScriptFormat::Gbot => "gbot",
            ScriptFormat::Lua => "lua",
            ScriptFormat::Chain => "chain",
        }
    );
    serde_json::from_str(&raw).unwrap()
}

#[test]
fn parses_version_one_and_drops_unusable_scripts() {
    let idx = ItemIndex::parse(&sample_json()).unwrap();
    assert_eq!(idx.scripts.len(), 2, "the escaping path and the bad hash are dropped");
    assert_eq!(idx.counts.with_item_direct, 2);
    assert_eq!(idx.generator, "skua-runner 1.0.0 --index");
    assert!(idx.tables.quests && idx.tables.items && idx.tables.shops);
    let ember = &idx.scripts[0];
    assert_eq!(ember.class.as_deref(), Some("EmberFarm"));
    let essence = ember.item("ember essence").unwrap();
    assert!(essence.direct() && essence.gets() && essence.is_goal());
    assert_eq!(essence.via_text(), "killed for, picked up, farm goal, inventory check");
    let aura = idx.scripts[1].item("Void Aura").unwrap();
    assert_eq!(aura.via, vec![Via::Goal, Via::QuestReward, Via::Other], "an unknown way reads as other");
    assert_eq!(aura.helper.as_deref(), Some("AuraKit.Collect"));

    let err = ItemIndex::parse(r#"{"version":2,"scripts":[]}"#).unwrap_err();
    assert!(err.contains("version 2"), "{err}");
    assert!(ItemIndex::parse("not json").is_err());
    // A folder name that is a path never becomes one.
    let odd = ItemIndex::parse(&sample_json().replace("\"auqw__Scripts\"", "\"/home/x\"")).unwrap();
    assert_eq!(odd.scripts_root, "auqw__Scripts");
}

#[test]
fn names_from_scripts_are_plain_and_capped() {
    assert_eq!(plain_name("A\u{7}B\n\n  C ", 100), "A B C");
    assert_eq!(plain_name(&"x".repeat(5000), MAX_NAME_CHARS).chars().count(), MAX_NAME_CHARS);
    assert_eq!(plain_name("ab cd", 3), "ab", "never a trailing space");
    assert_eq!(plain_name("ab cd", 4), "ab c");
    // Bidirectional overrides and zero-width characters are format characters: never kept.
    assert_eq!(plain_name("Void\u{202E}Aura\u{200B}x\u{2066}y\u{FEFF}", 100), "Void Aura x y");
    let long = "\u{e9}".repeat(300);
    // JSON escapes, so the parsed names really hold an escape, a bell and a right-to-left override.
    let raw = sample_json()
        .replace("Ash Essence", &format!("\\u001b[31mRed\\u0007Name {long}"))
        .replace("\"Ember Guard\"", "\"Ember\\u202eGuard\\u200d\"");
    let idx = ItemIndex::parse(&raw).unwrap();
    let item = idx.scripts[0].items.iter().find(|i| i.name.starts_with("[31mRed Name")).expect("kept, plain");
    assert_eq!(item.name.chars().count(), MAX_NAME_CHARS);
    assert_eq!(idx.scripts[0].monsters, vec!["Ember Guard"]);
    for item in &idx.scripts[0].items {
        assert!(item.name.chars().count() <= MAX_NAME_CHARS);
        assert!(!item.name.chars().any(|c| c.is_control() || lexical::is_format_char(c)), "{:?}", item.name);
    }
}

/// Done 7 at the join: a row whose file changed is still found, marked stale.
#[test]
fn facts_join_by_hash_and_a_changed_script_is_marked_stale() {
    let idx = ItemIndex::parse(&sample_json()).unwrap();
    let path = "skua-cs/auqw__Scripts/Pyre/EmberFarm.cs";
    let same = entry("cs:ember", ScriptFormat::SkuaCs, path, sha(1));
    let f = idx.facts_for(&same).unwrap();
    assert_eq!((f.facts.file.as_str(), f.stale), ("Pyre/EmberFarm.cs", false));
    let changed = entry("cs:ember", ScriptFormat::SkuaCs, path, sha(9));
    let f = idx.facts_for(&changed).expect("the old row is kept");
    assert!(f.stale, "new bytes: the row is marked until the index is built again");
    assert_eq!(f.facts.sha256, sha(1));
    let unknown = entry("cs:new", ScriptFormat::SkuaCs, "skua-cs/auqw__Scripts/New.cs", sha(8));
    assert!(idx.facts_for(&unknown).is_none());
    let gbot = entry("gbot:x", ScriptFormat::Gbot, "gbot/x/Pyre/EmberFarm.cs", sha(1));
    assert!(idx.facts_for(&gbot).is_none());

    let lib = Library::from_index(
        Path::new("/lib"),
        ScriptIndex {
            version: 1,
            generated: String::new(),
            sources: Vec::<SourceRepo>::new(),
            data_files: vec![],
            entries: vec![same, changed.clone(), unknown, gbot]
                .into_iter()
                .enumerate()
                .map(|(i, mut e)| {
                    e.id = format!("e{i}");
                    e
                })
                .collect(),
        },
    );
    let c = idx.coverage(&lib);
    assert_eq!((c.skua_entries, c.joined, c.stale, c.missing()), (3, 1, 1, 1));
}

/// Done 6 with the design's shape: a farm asks 300 by default of an item that stacks to 50.
#[test]
fn quantity_above_the_max_stack_is_warned() {
    let idx = ItemIndex::parse(&sample_json()).unwrap();
    let warnings = stack_warnings(&idx.scripts[0], &sample_data());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let w = &warnings[0];
    assert_eq!((w.item.as_str(), w.asks, w.max_stack), ("Ember Essence", 300, 50));
    assert_eq!(w.at, "EmberFarm.Embers");
    assert_eq!(w.from, QuantityFrom::Default);
    let msg = w.message();
    assert!(msg.contains("300 Ember Essence") && msg.contains("holds 50") && msg.contains("line 23"), "{msg}");
    assert!(!msg.contains('\u{2014}'), "no em dash in UI text");
    // Soot Essence asks 300 and stacks to 300: fine. Twin Badge has two stacks in the table: no
    // guess. Void Aura asks nothing fixed here.
    assert!(stack_warnings(&idx.scripts[1], &sample_data()).is_empty());
}

// ------------------------------------------------------------------ the lexical build on disk

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A library folder in the temporary directory with an `index.json` and C# scripts.
struct Lib {
    root: PathBuf,
}

const KIT: &str = "using System;\npublic class Kit\n{\n    public void HuntMonster(string map, string monster, string? item = null, int quant = 1) { }\n    public void FarmingLogger(string? item, int quant = 1) { }\n    public void EnsureAccept(int questID = 0) { }\n}\n";

fn farm(item: &str, quant: u32) -> String {
    format!(
        "//cs_include Scripts/Kit.cs\nusing Skua.Core.Interfaces;\npublic class Farm\n{{\n    private Kit Core = new();\n    public void ScriptMain(IScriptInterface bot) => Get();\n    public void Get(int quant = {quant})\n    {{\n        Core.FarmingLogger(\"{item}\", quant);\n        Core.EnsureAccept(9001);\n        Core.HuntMonster(\"pyre\", \"Ember Guard\", \"{item}\", quant);\n    }}\n}}\n"
    )
}

impl Lib {
    fn new() -> Self {
        let root = std::env::temp_dir()
            .join(format!("bq-item-index-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
            .join("Scripts");
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
        std::fs::create_dir_all(root.join(SKUA_SCRIPTS_DIR)).unwrap();
        let lib = Self { root };
        lib.script("Kit.cs", KIT);
        lib
    }

    fn script(&self, rel: &str, text: &str) {
        let p = self.root.join(SKUA_SCRIPTS_DIR).join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// Writes `index.json` listing every C# file with its current hash.
    fn index_json(&self) {
        let dir = self.root.join(SKUA_SCRIPTS_DIR);
        let mut entries = Vec::new();
        let mut stack = vec![dir.clone()];
        while let Some(d) = stack.pop() {
            for f in std::fs::read_dir(&d).unwrap().flatten() {
                let p = f.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "cs") {
                    let rel = p.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
                    entries.push(serde_json::json!({
                        "id": format!("cs:{rel}"), "title": rel, "format": "skua-cs",
                        "path": format!("{SKUA_SCRIPTS_DIR}/{rel}"), "original_path": rel,
                        "sha256": sha256_hex(&std::fs::read(&p).unwrap()), "runnable": false,
                    }));
                }
            }
        }
        let index = serde_json::json!({"version": 1, "generated": "", "sources": [], "entries": entries});
        std::fs::write(self.root.join("index.json"), index.to_string()).unwrap();
    }

    fn data(&self) {
        let dir = data_dir_for(&self.root);
        std::fs::create_dir_all(&dir).unwrap();
        let files = [
            ("quests.csv", "quest_id,name,member,level,once,requirements,rewards\n9001,Light the Pyre,0,1,0,,Pyre Token x1\n"),
            ("items.csv", "item_id,name,type,member,ac,temp,max_stack\n70001,Ember Essence,Item,0,0,0,50\n70004,Pyre Token,Item,0,0,0,10\n"),
            ("monsters-by-map.csv", "map,monster\n"),
            ("drops-from-scripts.csv", "map,monster,item_or_objective\n"),
            ("shops.csv", "shop_id,maps,items_seen,example_source\n"),
        ];
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
    }

    fn listing(&self) -> Vec<(String, u64)> {
        let mut out: Vec<(String, u64)> = std::fs::read_dir(&self.root)
            .unwrap()
            .flatten()
            .map(|f| (f.file_name().to_string_lossy().into_owned(), f.metadata().map(|m| m.len()).unwrap_or(0)))
            .collect();
        out.sort();
        out
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.root.parent().unwrap());
    }
}

fn entry_index(lib: &Library, rel: &str) -> usize {
    lib.entries.iter().position(|e| e.entry.original_path == rel).unwrap()
}

/// Done 1 and 2 on disk: a library with C# scripts and no item index gets one at load, beside
/// `index.json`, with its CSV, and with no .NET involved.
#[test]
fn load_builds_a_missing_index_with_the_lexical_pass() {
    let t = Lib::new();
    t.data();
    t.script("Pyre/EmberFarm.cs", &farm("Ember Essence", 300));
    t.index_json();
    let lib = Library::load(&t.root).unwrap();
    assert!(lib.item_index_note.is_none(), "{:?}", lib.item_index_note);
    let written = ItemIndex::load(&t.root).unwrap().expect("item-index.json written");
    assert_eq!(written.generator, LEXICAL_GENERATOR);
    assert_eq!(written.scripts_root, "auqw__Scripts");
    assert_eq!((written.counts.files, written.counts.runnable, written.counts.with_item), (2, 1, 1));
    assert!(written.tables.quests, "built with the Data folder beside the library");
    let csv = std::fs::read_to_string(t.root.join(ITEM_INDEX_CSV)).unwrap();
    assert!(csv.starts_with("file,sha256,item,via,helper\r\n"));
    assert!(csv.contains("Pyre/EmberFarm.cs,") && csv.contains(",Pyre Token,quest_reward,"), "{csv}");
    let names: Vec<String> = t.listing().into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["index.json", ITEM_INDEX_CSV, ITEM_INDEX_FILE, "skua-cs"], "no temporary file is left");

    let i = entry_index(&lib, "Pyre/EmberFarm.cs");
    let f = lib.facts(i).expect("joined");
    assert!(!f.stale);
    assert!(f.facts.item("Ember Essence").unwrap().is_goal());
    let warnings = lib.stack_warnings(i, &sample_data());
    assert_eq!(warnings.len(), 1, "300 of an item that stacks to 50");
    assert_eq!(warnings[0].at, "Farm.Get");
}

/// Done 7: a changed file keeps its old row, marked stale, until the index is rebuilt.
#[test]
fn a_changed_script_is_stale_until_the_index_is_rebuilt() {
    let t = Lib::new();
    t.script("Pyre/EmberFarm.cs", &farm("Ember Essence", 300));
    t.index_json();
    refresh(&t.root, None).unwrap().expect("built");
    let before = Library::read_only(&t.root).unwrap();
    let i = entry_index(&before, "Pyre/EmberFarm.cs");
    assert!(!before.facts(i).unwrap().stale);

    // A library update changes the file and index.json, and the item index is not rebuilt.
    t.script("Pyre/EmberFarm.cs", &farm("Cinder Essence", 20));
    t.index_json();
    let lib = Library::read_only(&t.root).unwrap();
    let i = entry_index(&lib, "Pyre/EmberFarm.cs");
    let f = lib.facts(i).expect("the old row is still found");
    assert!(f.stale, "the changed file's row must be marked");
    assert!(f.facts.item("Ember Essence").is_some());
    assert!(lib.stack_warnings(i, &sample_data()).is_empty(), "no warning from an out-of-date row");
    let hits = lib.search(&crate::script_library::Filter { query: "ember essence".into(), ..Default::default() }, &Default::default());
    assert_eq!(hits.len(), 1);
    assert!(hits[0].stale && hits[0].reason.contains("changed since"), "{}", hits[0].reason);

    // Rebuilt: the row is current and describes the new file.
    let report = refresh(&t.root, None).unwrap().unwrap();
    assert_eq!((report.read, report.kept), (1, 0));
    let lib = Library::read_only(&t.root).unwrap();
    let f = lib.facts(entry_index(&lib, "Pyre/EmberFarm.cs")).unwrap();
    assert!(!f.stale);
    assert!(f.facts.item("Cinder Essence").is_some() && f.facts.item("Ember Essence").is_none());
}

#[test]
fn refresh_keeps_unchanged_rows_rereads_changed_ones_and_drops_gone_ones() {
    let t = Lib::new();
    t.script("A.cs", &farm("Alpha Shard", 5));
    t.script("B.cs", &farm("Beta Shard", 5));
    t.script("C.cs", &farm("Gamma Shard", 5));
    t.index_json();
    refresh(&t.root, None).unwrap().unwrap();
    // A richer row from the C# helper for A.cs: kept while A.cs does not change.
    let mut idx = ItemIndex::load(&t.root).unwrap().unwrap();
    let a = idx.scripts.iter_mut().find(|s| s.file == "A.cs").unwrap();
    a.items.push(ItemFact { name: "Helper Item".into(), via: vec![Via::Drop], helper: Some("Kit.More".into()) });
    idx.generator = "skua-runner 1.0.0 --index".into();
    idx.write(&t.root).unwrap();

    t.script("B.cs", &farm("Beta Shard Two", 5));
    std::fs::remove_file(t.root.join(SKUA_SCRIPTS_DIR).join("C.cs")).unwrap();
    let report = refresh(&t.root, None).unwrap().unwrap();
    assert_eq!((report.scripts, report.read, report.kept), (2, 1, 1));
    assert!(report.note.is_none());
    let idx = ItemIndex::load(&t.root).unwrap().unwrap();
    let files: Vec<&str> = idx.scripts.iter().map(|s| s.file.as_str()).collect();
    assert_eq!(files, ["A.cs", "B.cs"]);
    assert!(idx.scripts[0].item("Helper Item").is_some(), "the unchanged row is kept as it was");
    assert!(idx.scripts[1].item("Beta Shard Two").is_some());
    assert!(idx.generator.contains("skua-runner 1.0.0 --index"), "{}", idx.generator);
    let msg = report.message();
    assert!(msg.contains("2 scripts") && msg.contains("reference tables were not found"), "{msg}");

    // With the reference tables now present, rows built without them are read again.
    t.data();
    let report = refresh(&t.root, Some(&data_dir_for(&t.root))).unwrap().unwrap();
    assert_eq!((report.read, report.kept), (2, 0));
}

#[test]
fn an_index_from_before_story_quests_is_built_again_once() {
    let t = Lib::new();
    t.script("A.cs", &farm("Alpha Shard", 5));
    t.index_json();
    refresh(&t.root, None).unwrap().unwrap();
    let path = t.root.join(ITEM_INDEX_FILE);
    let new = std::fs::read_to_string(&path).unwrap();
    let before = new.replace("  \"has_story_quests\": true,\n", "");
    assert_ne!(before, new);
    std::fs::write(&path, before).unwrap();
    let data = data_dir_for(&t.root);
    assert!(with_story_quests(&t.root, &data).unwrap().unwrap().has_story_quests);
    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    with_story_quests(&t.root, &data).unwrap().unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), mtime, "only once");
}

#[test]
fn load_never_replaces_an_index_it_cannot_read_and_refreshes_an_old_one() {
    let t = Lib::new();
    t.script("A.cs", &farm("Alpha Shard", 5));
    t.index_json();
    // A damaged file, older than index.json: left exactly as it is, and the library says why.
    std::fs::write(t.root.join(ITEM_INDEX_FILE), "{\"version\": 1, \"scripts\": [").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options().write(true).open(t.root.join(ITEM_INDEX_FILE)).unwrap().set_modified(old).unwrap();
    let lib = Library::load(&t.root).unwrap();
    assert_eq!(std::fs::read_to_string(t.root.join(ITEM_INDEX_FILE)).unwrap(), "{\"version\": 1, \"scripts\": [");
    let note = lib.item_index_note.clone().expect("a note");
    assert!(note.contains("left as it is"), "{note}");
    assert!(lib.item_index().is_none());
    // A file from a newer BeastQuest is never replaced either.
    std::fs::write(t.root.join(ITEM_INDEX_FILE), "{\"version\": 2}").unwrap();
    std::fs::File::options().write(true).open(t.root.join(ITEM_INDEX_FILE)).unwrap().set_modified(old).unwrap();
    Library::load(&t.root).unwrap();
    assert_eq!(std::fs::read_to_string(t.root.join(ITEM_INDEX_FILE)).unwrap(), "{\"version\": 2}");

    // A readable index older than index.json (an import that could not build one) is refreshed.
    std::fs::remove_file(t.root.join(ITEM_INDEX_FILE)).unwrap();
    refresh(&t.root, None).unwrap().unwrap();
    std::fs::File::options().write(true).open(t.root.join(ITEM_INDEX_FILE)).unwrap().set_modified(old).unwrap();
    t.script("A.cs", &farm("Alpha Shard Two", 5));
    t.index_json();
    let lib = Library::load(&t.root).unwrap();
    let f = lib.facts(entry_index(&lib, "A.cs")).unwrap();
    assert!(!f.stale && f.facts.item("Alpha Shard Two").is_some());
    // An index newer than index.json is only read.
    let bytes = std::fs::read(t.root.join(ITEM_INDEX_FILE)).unwrap();
    let mtime = std::fs::metadata(t.root.join(ITEM_INDEX_FILE)).unwrap().modified().unwrap();
    Library::load(&t.root).unwrap();
    assert_eq!(std::fs::read(t.root.join(ITEM_INDEX_FILE)).unwrap(), bytes);
    assert_eq!(std::fs::metadata(t.root.join(ITEM_INDEX_FILE)).unwrap().modified().unwrap(), mtime);
}

#[test]
fn a_library_without_csharp_scripts_gets_no_index() {
    let t = Lib::new();
    std::fs::remove_dir_all(t.root.join("skua-cs")).unwrap();
    std::fs::write(t.root.join("index.json"), r#"{"version":1,"generated":"","sources":[],"entries":[]}"#).unwrap();
    assert_eq!(refresh(&t.root, None).unwrap(), None);
    let lib = Library::load(&t.root).unwrap();
    assert!(lib.item_index().is_none() && lib.item_index_note.is_none());
    assert_eq!(t.listing().len(), 1, "nothing written");
}

/// The CSV export never hands a spreadsheet a formula, whatever a script names.
#[test]
fn the_csv_export_writes_formulas_as_text() {
    let mut idx = ItemIndex::default();
    idx.push(ScriptFacts {
        file: "A.cs".into(),
        sha256: sha(1),
        items: ["=HYPERLINK(\"x\")", "+1", "-2+3", "@SUM(A1)", "\u{200B}=cmd", "Plain, with comma", "Ember Essence"]
            .iter()
            .map(|n| ItemFact { name: (*n).into(), via: vec![Via::Drop], helper: None })
            .collect(),
        ..ScriptFacts::default()
    });
    let csv = idx.to_csv();
    let cells: Vec<&str> = csv.lines().skip(1).map(|l| l.split(',').nth(2).unwrap()).collect();
    assert_eq!(cells[0], "\"'=HYPERLINK(\"\"x\"\")\"");
    assert_eq!(&cells[1..4], ["'+1", "'-2+3", "'@SUM(A1)"]);
    assert_eq!(cells[4], "'=cmd", "the zero-width space is dropped when the name is made plain, and the formula still guarded");
    assert_eq!(cells[5], "\"Plain");
    assert_eq!(cells[6], "Ember Essence");
}

/// Done 2 on a real community library: `BQ_ITEM_INDEX_CORPUS` names the C# scripts folder and
/// `BQ_ITEM_INDEX_DATA` the reference Data folder (both optional; skipped when the first is not
/// set). Builds the index with the lexical pass alone, checks the 1,181 baseline and that the
/// design's example is flagged. `BQ_ITEM_INDEX_REPORT=1` fails on purpose to show the counts.
#[test]
fn library_index_meets_the_baseline_and_flags_the_example() {
    let Some(root) = std::env::var_os("BQ_ITEM_INDEX_CORPUS").map(PathBuf::from) else {
        return;
    };
    let data = std::env::var_os("BQ_ITEM_INDEX_DATA").and_then(|d| RefData::load(Path::new(&d)).ok());
    let started = std::time::Instant::now();
    let (idx, report) = ItemIndex::build(&root, data.as_ref(), None, "");
    let took = started.elapsed();
    let c = idx.counts;
    let line = format!(
        "item index (lexical, tables {}): {} files, {} runnable, {} name an item, {} ask a fixed quantity, {} unknown values, {} not read in full, {} ms",
        report.tables,
        c.files,
        c.runnable,
        c.with_item,
        c.with_quantity,
        c.unknown_values,
        c.incomplete,
        took.as_millis()
    );
    assert!(c.with_item >= 1181, "{line}: below the 1,181 baseline");
    // The design's example, with the item table's stack for it.
    let row = idx
        .scripts
        .iter()
        .find(|s| s.file.ends_with("HeadOfTheLegionBeast.cs"))
        .expect("the example script");
    let stack = RefData::from_tables(
        parse_csv("quest_id,name,member,level,once,requirements,rewards\n").unwrap(),
        parse_csv("item_id,name,type,member,ac,temp,max_stack\n1,Essence of Treachery,Item,0,0,0,50\n").unwrap(),
        parse_csv("map,monster\n").unwrap(),
        parse_csv("map,monster,item_or_objective\n").unwrap(),
        parse_csv("shop_id,maps,items_seen,example_source\n").unwrap(),
    )
    .unwrap();
    let warnings = stack_warnings(row, data.as_ref().unwrap_or(&stack));
    assert!(
        warnings.iter().any(|w| w.item == "Essence of Treachery" && w.asks == 300 && w.max_stack == 50 && w.at.ends_with(".EssenceTreachery")),
        "{line}; warnings {warnings:?}"
    );
    assert!(std::env::var_os("BQ_ITEM_INDEX_REPORT").is_none(), "{line}");
}

/// An item index that cannot be read names its place as `~/...`, never with the account name,
/// since the note is shown in the Scripts window and quoted in shared text. The home folder
/// itself is read (it is a folder, so the read fails); nothing is written.
#[test]
fn an_unreadable_index_names_its_place_under_home_as_tilde() {
    let Some(home) = dirs::home_dir().filter(|h| h.is_dir()) else {
        return;
    };
    let err = ItemIndex::read(&home).unwrap_err();
    assert!(err.starts_with("~: "), "{err}");
    assert!(!err.contains(&*home.to_string_lossy()), "{err}");
}

#[cfg(unix)]
#[test]
fn native_backslashes_cannot_redirect_script_reads() {
    let lib = Lib::new();
    lib.script(r"..\Outside.cs", &farm("Local Stone", 3));
    lib.script(r"Folder\Farm.cs", &farm("Other Stone", 4));
    let root = lib.root.join(SKUA_SCRIPTS_DIR);
    let reader = lexical::Reader::new(&root, &lexical::NoTables);
    assert_eq!(reader.files(), ["Kit.cs"]);
    let (index, _) = ItemIndex::build(&root, None, None, "");
    assert_eq!(index.counts.files, 1);
    assert_eq!(index.counts.failed, 0);
}

#[cfg(unix)]
#[test]
fn a_replaced_parent_cannot_redirect_main_or_include_reads() {
    let lib = Lib::new();
    let root = lib.root.join(SKUA_SCRIPTS_DIR);
    lib.script("Folder/Farm.cs", &farm("Stone", 3));
    let mut reader = lexical::Reader::new(&root, &lexical::NoTables);
    let moved = lib.root.join("Moved");
    std::fs::rename(root.join("Folder"), &moved).unwrap();
    std::os::unix::fs::symlink(moved, root.join("Folder")).unwrap();
    assert!(reader.read_bytes("Folder/Farm.cs").is_none());
    let facts = reader.read("Main.cs", b"//cs_include Folder/Farm.cs");
    assert!(facts.includes.is_empty());
    assert_eq!(facts.incomplete, 1);
}

#[cfg(unix)]
#[test]
fn publishing_ignores_links_at_both_old_temporary_names() {
    let lib = Lib::new();
    let victim = lib.root.join("Keep");
    files::replace_file(&victim, b"untouched").unwrap();
    for name in [ITEM_INDEX_FILE, ITEM_INDEX_CSV] {
        let tmp = lib.root.join(format!(".{name}.tmp-{}", std::process::id()));
        std::os::unix::fs::symlink(&victim, tmp).unwrap();
    }
    let index = ItemIndex::parse(&sample_json()).unwrap();
    index.write(&lib.root).unwrap();
    assert_eq!(files::read_limited(&victim, MAX_INDEX_BYTES).unwrap(), b"untouched");
    assert!(ItemIndex::load(&lib.root).unwrap().is_some());
    let csv = files::read_text_limited(&lib.root.join(ITEM_INDEX_CSV), MAX_INDEX_BYTES).unwrap();
    assert_eq!(csv, index.to_csv());
}

#[test]
fn either_export_limit_preserves_both_previous_files() {
    let lib = Lib::new();
    let index = ItemIndex::parse(&sample_json()).unwrap();
    let json = index.to_json();
    let csv = index.to_csv();
    let paths = [lib.root.join(ITEM_INDEX_FILE), lib.root.join(ITEM_INDEX_CSV)];
    for path in &paths {
        files::replace_file(path, b"previous").unwrap();
    }
    for (j, c) in [(json.len() - 1, csv.len()), (json.len(), csv.len() - 1)] {
        assert!(index.write_limited(&lib.root, j, c).is_err());
        for path in &paths {
            assert_eq!(files::read_limited(path, MAX_INDEX_BYTES).unwrap(), b"previous");
        }
    }
    index.write_limited(&lib.root, json.len(), csv.len()).unwrap();
    assert_eq!(files::read_text_limited(&paths[0], MAX_INDEX_BYTES).unwrap(), json);
    assert_eq!(files::read_text_limited(&paths[1], MAX_INDEX_BYTES).unwrap(), csv);
}

#[test]
fn kept_and_new_rows_share_the_fact_limit() {
    let lib = Lib::new();
    let root = lib.root.join(SKUA_SCRIPTS_DIR);
    let script = r#"class Run { public void ScriptMain() { Bot.Drops.Add("Stone"); } }"#;
    lib.script("A.cs", script);
    let (previous, _) = ItemIndex::build(&root, None, None, "");
    previous.write(&lib.root).unwrap();
    lib.script("B.cs", script);
    let (index, report) = ItemIndex::build_limited(&root, None, Some(&previous), "", 1);
    assert_eq!((report.kept, report.read), (1, 1));
    assert!(report.note.is_some());
    assert!(index.write(&lib.root).is_err());
    let saved = ItemIndex::load(&lib.root).unwrap().unwrap();
    assert_eq!(saved.scripts, previous.scripts);
}

/// One helper that can't be read costs its own facts only, and the row is read again by the next
/// build even though the script itself did not change.
#[test]
fn an_unreadable_include_keeps_the_other_facts_and_is_read_again_once_repaired() {
    let kit_two = "public class KitTwo\n{\n    public void Fetch(string? item = null, int quant = 1) { }\n}\n";
    let main = "//cs_include Scripts/Kit.cs\n//cs_include Scripts/KitTwo.cs\nusing Skua.Core.Interfaces;\npublic class Farm\n{\n    private Kit One = new();\n    private KitTwo Two = new();\n    public void ScriptMain(IScriptInterface bot)\n    {\n        One.HuntMonster(\"pyre\", \"Ember Guard\", \"Alpha Shard\", 5);\n        Two.Fetch(\"Beta Shard\", 5);\n    }\n}\n";
    for broken in [Some(";".repeat(500_001)), None] {
        let t = Lib::new();
        t.script("Main.cs", main);
        if let Some(text) = &broken {
            t.script("KitTwo.cs", text);
        }
        t.index_json();
        let report = refresh(&t.root, None).unwrap().unwrap();
        assert_eq!((report.read, report.incomplete), (1, 1));
        assert!(report.message().contains("1 could not be read in full"), "{}", report.message());
        let idx = ItemIndex::load(&t.root).unwrap().unwrap();
        assert_eq!(idx.counts.incomplete, 1);
        let row = &idx.scripts[0];
        assert_eq!((row.incomplete, row.includes.as_slice()), (1, ["Kit.cs".to_string()].as_slice()));
        assert!(row.item("Alpha Shard").is_some(), "the readable helper still counts");
        assert!(row.item("Beta Shard").is_none());

        t.script("KitTwo.cs", kit_two);
        let report = refresh(&t.root, None).unwrap().unwrap();
        assert_eq!((report.read, report.kept, report.incomplete), (1, 0, 0));
        let idx = ItemIndex::load(&t.root).unwrap().unwrap();
        assert_eq!(idx.scripts[0].incomplete, 0);
        assert!(idx.scripts[0].item("Alpha Shard").is_some() && idx.scripts[0].item("Beta Shard").is_some());
        assert_eq!(refresh(&t.root, None).unwrap().unwrap().kept, 1, "a complete row is kept");
    }
}

/// A script that can't be read at all is counted, and is not kept for the next build either.
#[test]
fn an_unreadable_script_is_counted_and_not_kept() {
    let t = Lib::new();
    t.script("Big.cs", &format!("{}{}", farm("Alpha Shard", 5), ";".repeat(500_001)));
    t.index_json();
    for _ in 0..2 {
        let report = refresh(&t.root, None).unwrap().unwrap();
        assert_eq!((report.read, report.kept, report.incomplete), (1, 0, 1));
    }
}
