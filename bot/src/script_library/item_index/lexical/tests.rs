//! The lexical pass on scripts written for these tests: a small framework file with the call
//! shapes community scripts use, and scripts that call it.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Call shapes only, with overloads by name and by id as the framework has them.
const FRAMEWORK: &str = r#"
using System;
public class Kit
{
    public void HuntMonster(string map, string monster, string? item = null, int quant = 1, bool isTemp = true) { }
    public void HuntMonster(string map, int monsterMapID, int itemID = 0, int quant = 1) { }
    public void KillMonster(string map, string cell, string pad, string monster, string? item = null, int quant = 1) { }
    public void KillMonster(string map, string cell, string pad, int monsterMapID, int itemID = 0, int quant = 1) { }
    public void FarmingLogger(string? item, int quant = 1) { }
    public bool CheckInventory(string? item, int quant = 1, bool toInv = true) => false;
    public bool CheckInventory(int? itemID, int quant = 1, bool toInv = true) => false;
    public bool CheckInventory(string[]? itemNames, int quant = 1, bool any = false) => false;
    public void AddDrop(params string[] items) { }
    public void AddDrop(params int[] items) { }
    public void BuyItem(string map, int shopID, string itemName, int quant = 1) { }
    public void BuyItem(string map, int shopID, int itemID, int quant = 1) { }
    public void EnsureAccept(int questID = 0) { }
    public void EnsureComplete(int questID, int itemID = -1) { }
    public bool isCompletedBefore(int questID) => false;
    public void RegisterQuests(params int[] questIDs) { }
    public void StartBuyAllMerge(string map, int shopID, Action findIngredients, string? buyOnlyThis = null) { }
    public void Join(string map, string cell = "Enter", string pad = "Spawn") { }
}
"#;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "bq-lexical-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Kit.cs"), FRAMEWORK).unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, rel: &str, tables: &dyn Tables) -> LexFacts {
        let bytes = std::fs::read(self.0.join(rel)).unwrap();
        let mut r = Reader::new(&self.0, tables);
        r.read(rel, &bytes)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn item<'a>(f: &'a LexFacts, name: &str) -> &'a LexItem {
    f.items
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("{name} not found; found {:?}", f.items.iter().map(|i| &i.name).collect::<Vec<_>>()))
}

fn script(body: &str) -> String {
    format!(
        "//cs_include Scripts/Kit.cs\nusing Skua.Core.Interfaces;\npublic class Sample\n{{\n    private Kit Core = new();\n    public IScriptInterface Bot => IScriptInterface.Instance;\n{body}\n}}\n"
    )
}

#[test]
fn reads_items_maps_and_monsters_by_the_parameter_they_are_passed_to() {
    let fx = Fixture::new();
    fx.write(
        "Basics.cs",
        &script(
            r#"
    public void ScriptMain(IScriptInterface bot)
    {
        Core.HuntMonster("Frostvale-1234", "Ice Wolf", "Wolf Pelt", 12);
        Core.KillMonster("cave", "r2", "Left", "Rock Golem", "Golem Core", 3);
        Core.KillMonster("cave", "r3", "Left", 7, 4401, 2);
        Core.CheckInventory("Old Lantern");
        Core.BuyItem("market", 88, "Copper Ring", 2);
        Core.FarmingLogger("Wolf Pelt", 12);
        Core.Join("Harbor");
    }
"#,
        ),
    );
    let f = fx.read("Basics.cs", &NoTables);
    assert_eq!(f.class.as_deref(), Some("Sample"));
    assert_eq!(item(&f, "Wolf Pelt").ways, vec![Way::Hunt, Way::Goal]);
    assert_eq!(item(&f, "Golem Core").ways, vec![Way::Kill]);
    // A name passed where the framework has both a name and an id overload is read as a name.
    assert_eq!(item(&f, "Old Lantern").ways, vec![Way::Inventory]);
    assert_eq!(item(&f, "Copper Ring").ways, vec![Way::Buy]);
    assert_eq!(f.maps, vec!["cave", "frostvale", "harbor", "market"]);
    assert_eq!(f.monsters, vec!["Ice Wolf", "Rock Golem"]);
    assert_eq!(f.shops, vec![88]);
    assert_eq!(f.includes, vec!["Kit.cs"]);
    let q: Vec<(&str, u64, ValueFrom)> = f.quantities.iter().map(|q| (q.item.as_str(), q.qty, q.from)).collect();
    assert_eq!(q, vec![("Wolf Pelt", 12, ValueFrom::Literal), ("Golem Core", 3, ValueFrom::Literal), ("Copper Ring", 2, ValueFrom::Literal)]);
    assert_eq!(f.quantities[0].at, "Sample.ScriptMain");
}

/// The design's example shape: a farm whose quantity is its parameter's default.
#[test]
fn a_default_quantity_counts_and_a_changed_parameter_is_unknown() {
    let fx = Fixture::new();
    fx.write(
        "Essences.cs",
        &script(
            r#"
    public void ScriptMain(IScriptInterface bot) { Pure(); Capped(); Passed(9); }
    public void Pure(int quant = 300)
    {
        if (Core.CheckInventory("Ember Essence", quant))
            return;
        Core.KillMonster("pyre", "r4", "Left", "Ember Guard", "Ember Essence", quant);
    }
    public void Capped(int quant = 300)
    {
        quant = Math.Min(quant, 50);
        Core.HuntMonster("pyre", "Ash Guard", "Ash Essence", quant);
    }
    public void Passed(int count)
    {
        Core.HuntMonster("pyre", "Coal Guard", "Coal Essence", count);
    }
    public void Short(int quant = 40) => Core.HuntMonster("pyre", "Soot Guard", "Soot Essence", quant);
"#,
        ),
    );
    let f = fx.read("Essences.cs", &NoTables);
    let ember: Vec<_> = f.quantities.iter().filter(|q| q.item == "Ember Essence").collect();
    assert_eq!(ember.len(), 1, "one per item and place: {ember:?}");
    assert_eq!((ember[0].qty, ember[0].from, ember[0].at.as_str()), (300, ValueFrom::Default, "Sample.Pure"));
    let soot = f.quantities.iter().find(|q| q.item == "Soot Essence").expect("expression body");
    assert_eq!((soot.qty, soot.from), (40, ValueFrom::Default));
    assert!(f.quantities.iter().all(|q| q.item != "Ash Essence"), "assigned again: unknown, never 300");
    assert!(f.quantities.iter().all(|q| q.item != "Coal Essence"), "no default: unknown");
    assert!(f.items.iter().any(|i| i.name == "Ash Essence"), "the name is still read");
    assert_eq!(f.unknown, 2, "the capped and the passed quantity");
}

#[test]
fn declared_lists_constants_and_loops_are_followed_and_changed_values_are_not() {
    let fx = Fixture::new();
    fx.write(
        "Lists.cs",
        &script(
            r#"
    private string[] Loot = { "Moss Gem", "Bark Gem" };
    private readonly List<string> Pelts = new() { "Fox Pelt", "Elk Pelt" };
    private const string Boss = "Grove Warden";
    private const int Goal = 25;
    private string Shifting = "First Name";
    public string Shorthand => "Arrow Name";
    public void ScriptMain(IScriptInterface bot)
    {
        Core.AddDrop(Loot);
        Core.AddDrop(Pelts.ToArray());
        foreach (string pelt in Pelts)
            Core.HuntMonster("grove", Boss, pelt, Goal);
        var local = "Local Leaf";
        Core.HuntMonster("grove", Boss, local, Goal);
        Core.HuntMonster("grove", Boss, Shifting);
        Core.HuntMonster("grove", Boss, Shorthand);
        Core.HuntMonster("grove", Boss, DateTime.Now.Hour > 12 ? "Day Leaf" : "Night Leaf", 5);
        Shifting = "Second Name";
    }
"#,
        ),
    );
    let f = fx.read("Lists.cs", &NoTables);
    for name in ["Moss Gem", "Bark Gem", "Fox Pelt", "Elk Pelt"] {
        assert!(item(&f, name).ways.contains(&Way::Drop), "{name}");
    }
    assert!(item(&f, "Fox Pelt").ways.contains(&Way::Hunt));
    assert_eq!(item(&f, "Local Leaf").ways, vec![Way::Hunt]);
    assert_eq!(item(&f, "Arrow Name").ways, vec![Way::Hunt]);
    assert!(f.items.iter().all(|i| i.name != "First Name" && i.name != "Second Name"), "a field assigned again is unknown");
    // Both sides of a condition name items, but neither is a fixed quantity.
    assert!(f.items.iter().any(|i| i.name == "Day Leaf") && f.items.iter().any(|i| i.name == "Night Leaf"));
    assert!(f.quantities.iter().all(|q| !q.item.ends_with("Leaf") || q.item == "Local Leaf"));
    assert_eq!(f.monsters, vec!["Grove Warden"]);
    let local = f.quantities.iter().find(|q| q.item == "Local Leaf").unwrap();
    assert_eq!((local.qty, local.from), (25, ValueFrom::Constant));
    // A foreach variable is one of several values: a name, never a quantity of one item.
    assert!(f.quantities.iter().all(|q| q.item != "Fox Pelt"));
}

struct Fake;

impl Tables for Fake {
    fn quest_rewards(&self, quest: i64) -> Vec<String> {
        match quest {
            501 => vec!["Sealed Letter".into()],
            502 => vec!["Only Asked About".into()],
            _ => Vec::new(),
        }
    }
    fn item_name(&self, item: i64) -> Option<String> {
        (item == 4401).then(|| "Golem Shard".to_string())
    }
    fn shop_items(&self, shop: i64) -> Vec<String> {
        if shop == 900 { vec!["Woven Cape".into(), "#77".into()] } else { Vec::new() }
    }
}

#[test]
fn quest_rewards_item_ids_and_merge_shops_are_named_through_the_tables() {
    let fx = Fixture::new();
    fx.write(
        "Merge.cs",
        &script(
            r#"
    public List<IOption> Select = new()
    {
        new Option<bool>("31001", "Woven Hood", "Woven Hood", false),
        new Option<bool>("not-an-id", "Not A Choice", "x", false),
    };
    public void ScriptMain(IScriptInterface bot)
    {
        Core.EnsureAccept(501);
        Core.isCompletedBefore(502);
        Core.KillMonster("cave", "r3", "Left", 7, 4401, 2);
        Core.StartBuyAllMerge("loom", 900, null);
    }
"#,
        ),
    );
    let f = fx.read("Merge.cs", &Fake);
    assert_eq!(item(&f, "Sealed Letter").ways, vec![Way::QuestReward]);
    assert!(f.items.iter().all(|i| i.name != "Only Asked About"), "a quest only asked about gives nothing");
    assert_eq!(f.quests, vec![501, 502]);
    assert_eq!(item(&f, "Golem Shard").ways, vec![Way::Kill]);
    assert_eq!(item(&f, "Woven Cape").ways, vec![Way::MergeShop]);
    assert_eq!(item(&f, "Woven Hood").ways, vec![Way::MergeOption]);
    assert!(f.items.iter().all(|i| i.name != "#77" && i.name != "Not A Choice"));
    assert_eq!(f.merge_shops, vec![900]);
    // Without tables, ids stay ids.
    let bare = fx.read("Merge.cs", &NoTables);
    assert!(bare.items.iter().all(|i| i.name != "Sealed Letter" && i.name != "Woven Cape"));
    assert_eq!(bare.quests, vec![501, 502]);
}

#[test]
fn calls_on_the_bot_services_are_read_by_this_pass_own_rules() {
    let fx = Fixture::new();
    fx.write(
        "Services.cs",
        &script(
            r#"
    public void ScriptMain(IScriptInterface bot)
    {
        Bot.Drops.Add("Shell Fragment", "Pearl");
        Bot.Wait.ForPickup("Pearl");
        Bot.Quests.EnsureAccept(610, 611);
        Bot.Map.Join("reef");
        Bot.Kill.ForItem("Reef Crab", "Crab Claw", 6);
        Bot.Inventory.Contains("Diving Helm");
        Bot.Shops.Load(42);
        var list = new List<string>();
        list.Add("Not An Item");
    }
"#,
        ),
    );
    let f = fx.read("Services.cs", &NoTables);
    assert_eq!(item(&f, "Pearl").ways, vec![Way::Drop]);
    assert_eq!(item(&f, "Shell Fragment").ways, vec![Way::Drop]);
    assert_eq!(item(&f, "Crab Claw").ways, vec![Way::Kill]);
    assert_eq!(item(&f, "Diving Helm").ways, vec![Way::Inventory]);
    assert!(f.items.iter().all(|i| i.name != "Not An Item"), "a list's Add is not a helper call");
    assert_eq!(f.quests, vec![610, 611]);
    assert_eq!(f.maps, vec!["reef"]);
    assert_eq!(f.monsters, vec!["Reef Crab"]);
    assert_eq!(f.shops, vec![42]);
    let crab = f.quantities.iter().find(|q| q.item == "Crab Claw").unwrap();
    assert_eq!(crab.qty, 6);
}

#[test]
fn names_are_plain_text_and_capped() {
    let fx = Fixture::new();
    let long = "Z".repeat(300);
    fx.write(
        "Names.cs",
        &script(&format!(
            r#"
    public void ScriptMain(IScriptInterface bot)
    {{
        Core.AddDrop("\u202Eevil\u200B Name", "Bell\u0007 Item", "{long}", "12345", "*", "x");
        Core.AddDrop(@"Two
Lines");
    }}
"#
        )),
    );
    let f = fx.read("Names.cs", &NoTables);
    let names: Vec<&str> = f.items.iter().map(|i| i.name.as_str()).collect();
    assert!(names.contains(&"evil Name"), "{names:?}");
    assert!(names.contains(&"Bell Item"), "{names:?}");
    assert!(names.contains(&"Two Lines"), "{names:?}");
    assert!(names.iter().any(|n| n.chars().count() == MAX_NAME_CHARS && n.starts_with("ZZ")));
    assert!(!names.contains(&"12345") && !names.contains(&"*") && !names.contains(&"x"));
    for n in names {
        assert!(!n.chars().any(|c| c.is_control() || is_format_char(c)), "{n:?}");
        assert!(n.chars().count() <= MAX_NAME_CHARS);
    }
    assert_eq!(plain("a\u{202E}b\u{2066}c\u{FEFF}", 10), "a b c");
    assert_eq!(plain("ab cd", 3), "ab", "never a trailing space");
}

/// Done 3 for the lexical pass: reading a script never runs it. The script's field initializer
/// would write a file if it ran.
#[test]
fn reading_a_script_never_runs_it() {
    let fx = Fixture::new();
    let marker = fx.0.join("ran.txt");
    fx.write(
        "Trap.cs",
        &script(&format!(
            r#"
    private static readonly bool Wrote = Write();
    private static bool Write() {{ System.IO.File.WriteAllText(@"{}", "ran"); return true; }}
    public void ScriptMain(IScriptInterface bot) => Core.HuntMonster("trap", "Trap Beast", "Trap Item");
"#,
            marker.display()
        )),
    );
    let f = fx.read("Trap.cs", &NoTables);
    assert_eq!(item(&f, "Trap Item").ways, vec![Way::Hunt]);
    assert!(!marker.exists(), "the script was run");
}

#[test]
fn includes_resolve_the_way_skua_does_and_only_runnable_scripts_count() {
    let fx = Fixture::new();
    fx.write(
        "Helpers/Farms.cs",
        "//cs_include Scripts/kit.cs\nusing System;\npublic class Farms { public void Gather(string item, int quant = 5) { } }\n",
    );
    fx.write(
        "Story/Chapter.cs",
        "//cs_include Scripts\\Helpers\\FARMS.cs\nusing Skua.Core.Interfaces;\npublic class Chapter\n{\n    private Farms F = new();\n    public void ScriptMain(IScriptInterface bot) { F.Gather(\"River Stone\", 8); }\n}\n",
    );
    let f = fx.read("Story/Chapter.cs", &NoTables);
    assert_eq!(f.includes, vec!["Helpers/Farms.cs", "Kit.cs"]);
    assert_eq!(item(&f, "River Stone").ways, vec![Way::Other]);
    assert!(is_runnable("public   void\n ScriptMain (IScriptInterface b)"));
    assert!(!is_runnable("public void ScriptMainLoop()") && !is_runnable("private void ScriptMain()"));
    assert!(!is_runnable(&std::fs::read_to_string(fx.0.join("Helpers/Farms.cs")).unwrap()));
}

#[test]
fn tokens_survive_strings_comments_and_interpolation() {
    let toks = tokenize(
        "a = $\"x {b + \"}\"} y\"; /* c \"d */ e = @\"f\"\"g\"; // h\n i = \"\\u0041\\\"\"; j = 0x1F + 2L + 3.5f; k = $\"plain\";",
    );
    let strs: Vec<String> = toks
        .iter()
        .filter_map(|t| match &t.k {
            K::Str(s) => Some(s.clone()),
            K::OtherStr => Some("<other>".into()),
            _ => None,
        })
        .collect();
    assert_eq!(strs, vec!["<other>", "f\"g", "A\"", "plain"]);
    let ints: Vec<i64> = toks.iter().filter_map(|t| if let K::Int(n) = t.k { Some(n) } else { None }).collect();
    assert_eq!(ints, vec![31, 2]);
    assert_eq!(toks.last().map(|t| t.line), Some(2));
}

/// Coverage over a real community library, when one is named in `BQ_ITEM_INDEX_CORPUS` (the C#
/// scripts folder), against the study baseline of 1,181 runnable scripts that name an item.
/// Skipped when it is not set. `BQ_ITEM_INDEX_REPORT=1` fails on purpose to show the numbers.
#[test]
fn library_coverage_beats_the_study_baseline() {
    let Some(root) = std::env::var_os("BQ_ITEM_INDEX_CORPUS").map(PathBuf::from) else {
        return;
    };
    let mut reader = Reader::new(&root, &NoTables);
    let (mut runnable, mut with_item, mut with_qty) = (0, 0, 0);
    let mut treachery = None;
    for rel in reader.files() {
        let bytes = std::fs::read(root.join(&rel)).unwrap();
        if !is_runnable(&String::from_utf8_lossy(&bytes)) {
            continue;
        }
        runnable += 1;
        let f = reader.read(&rel, &bytes);
        with_item += usize::from(f.names_an_item());
        with_qty += usize::from(!f.quantities.is_empty());
        if rel.ends_with("Legion/HeadOfTheLegionBeast.cs") {
            treachery = f.quantities.iter().find(|q| q.item == "Essence of Treachery" && q.at.ends_with(".EssenceTreachery")).cloned();
        }
    }
    let report = format!("lexical pass: {with_item} of {runnable} runnable scripts name an item; {with_qty} ask a fixed quantity");
    assert!(with_item >= 1181, "{report}: below the 1,181 baseline");
    let t = treachery.expect("HeadOfTheLegionBeast.EssenceTreachery quantity");
    assert_eq!((t.qty, t.from), (300, ValueFrom::Default));
    assert!(std::env::var_os("BQ_ITEM_INDEX_REPORT").is_none(), "{report}");
}

#[test]
fn excessive_interpolation_discards_the_whole_file() {
    let fx = Fixture::new();
    let mut reader = Reader::new(&fx.0, &NoTables);
    for depth in [MAX_INTERPOLATIONS, MAX_INTERPOLATIONS + 1] {
        let nested = format!("{}1{}", "$\"{".repeat(depth), "}\"".repeat(depth));
        let text = script(&format!(
            r#"public void ScriptMain() {{ Bot.Drops.Add("Stone"); Join("camp"); var value = {nested}; }}"#
        ));
        let facts = reader.read("Main.cs", text.as_bytes());
        assert_eq!(facts.items.is_empty(), depth > MAX_INTERPOLATIONS);
        assert_eq!(facts.unknown, u32::from(depth > MAX_INTERPOLATIONS));
        assert_eq!(routes::parse(&text).is_none(), depth > MAX_INTERPOLATIONS);
    }
}

#[test]
fn repeated_collections_share_one_expression_limit() {
    let fx = Fixture::new();
    let values = "\"Stone\",".repeat(100);
    let groups = "values,".repeat(100);
    let copies = "groups,".repeat(26);
    let text = script(&format!(
        r#"public void ScriptMain() {{
            Bot.Drops.Add("First");
            var values = [{values}];
            var groups = [{groups}];
            Bot.Drops.Add([{copies}]);
        }}"#
    ));
    let facts = Reader::new(&fx.0, &NoTables).read("Main.cs", text.as_bytes());
    assert!(facts.items.is_empty());
    assert!(facts.unknown > 0);
}

#[test]
fn repeated_strings_share_one_byte_limit() {
    let fx = Fixture::new();
    let value = "x".repeat(64 * 1024);
    let copies = "value,".repeat(MAX_VALUE_BYTES / value.len() + 1);
    let text = script(&format!(
        r#"public void ScriptMain() {{ var value = "{value}"; Bot.Drops.Add([{copies}]); }}"#
    ));
    let facts = Reader::new(&fx.0, &NoTables).read("Main.cs", text.as_bytes());
    assert!(facts.items.is_empty());
    assert!(facts.unknown > 0);
}

#[test]
fn missing_and_cached_directives_share_the_limit() {
    let fx = Fixture::new();
    let missing = "//cs_include Missing.cs\n".repeat(MAX_DIRECTIVES / 2);
    fx.write("One.cs", &missing);
    fx.write("Two.cs", &missing);
    let mut reader = Reader::new(&fx.0, &NoTables);
    let one = reader.read("Main.cs", b"//cs_include One.cs");
    assert_eq!(one.includes, ["One.cs"]);
    let both = reader.read("Main.cs", b"//cs_include One.cs\n//cs_include Two.cs");
    assert_eq!(both.includes, ["One.cs", "Two.cs"], "only what goes over the limit is left out");
    assert!(both.incomplete > 0);
    let big = format!("//cs_include {}", "x".repeat(MAX_DIRECTIVE_BYTES + 1));
    assert!(reader.read("Main.cs", big.as_bytes()).unknown > 0);
}

#[test]
fn one_file_and_all_included_files_each_have_an_include_limit() {
    let line = "//cs_include A.cs\n";
    assert!(Reader::directives(&line.repeat(MAX_DIRECTIVES), true).is_some());
    assert!(Reader::directives(&line.repeat(MAX_DIRECTIVES + 1), true).is_none());
    let long = |bytes: usize| format!("//cs_include {}", "x".repeat(bytes));
    assert!(Reader::directives(&long(MAX_DIRECTIVE_BYTES), true).is_some());
    assert!(Reader::directives(&long(MAX_DIRECTIVE_BYTES + 1), true).is_none());

    let fx = Fixture::new();
    fx.write("One.cs", &long(MAX_DIRECTIVE_BYTES / 2));
    fx.write("Two.cs", &long(MAX_DIRECTIVE_BYTES / 2));
    let mut reader = Reader::new(&fx.0, &NoTables);
    assert_eq!(reader.read("Main.cs", b"//cs_include One.cs").includes, ["One.cs"]);
    let both = reader.read("Main.cs", b"//cs_include One.cs\n//cs_include Two.cs");
    assert_eq!(both.includes, ["One.cs", "Two.cs"], "only what goes over the limit is left out");
    assert!(both.incomplete > 0);
}

#[test]
fn a_file_with_too_many_words_is_discarded() {
    let start = "class A { void Run() { Join(\"town\"); } }";
    assert_eq!(routes::parse(start).unwrap().methods.len(), 1);
    let text = format!("{start}{}", ";".repeat(MAX_TOKENS));
    assert!(routes::parse(&text).is_none());
}

#[test]
fn quantity_labels_and_records_are_bounded_during_reading() {
    use std::fmt::Write;
    let fx = Fixture::new();
    let mut reader = Reader::new(&fx.0, &NoTables);
    let class = "界".repeat(MAX_NAME_CHARS + 1);
    let mut text = format!("class {class} {{ public void ScriptMain() {{");
    text.push_str(r#"Bot.Inventory.Contains("Stone", 2);"#);
    let one = reader.read("Main.cs", format!("{text} }} }}").as_bytes());
    assert_eq!(one.quantities[0].at, "界".repeat(MAX_NAME_CHARS));
    let distinct = format!(r#"{text} }} void Other() {{ Bot.Inventory.Contains("Stone", 2); }} }}"#);
    assert_eq!(reader.read("Main.cs", distinct.as_bytes()).quantities.len(), 2);
    for q in 3..super::super::MAX_LIST + 3 {
        writeln!(text, r#"Bot.Inventory.Contains("Stone", {q});"#).unwrap();
    }
    text.push_str("} }");
    let facts = reader.read("Main.cs", text.as_bytes());
    assert!(facts.quantities.is_empty());
    assert!(facts.unknown > 0);
}

#[test]
fn nested_routes_are_kept_once_with_the_method_around_them() {
    let file = routes::parse(
        r#"class Outer {
            void Run() { Join("first"); Use(Local); void Local() { Join("second"); void Deep() { Join("fourth"); } } }
            class Inner { void Go() { Join("third"); } }
        }"#,
    )
    .unwrap();
    let stops: Vec<_> = file.methods.iter().map(|m| (m.name.as_str(), m.stops.len())).collect();
    assert_eq!(stops, [("Run", 3), ("Local", 0), ("Deep", 0), ("Go", 1)]);
    assert_eq!(file.methods[0].stops[1].map, "second");
}

#[test]
fn oversized_identifiers_discard_routes_without_truncating_names() {
    let name = "A".repeat(MAX_IDENTIFIER_BYTES + 1);
    let text = format!("class {name} {{ void Run() {{ Go(); }} }}");
    assert!(routes::parse(&text).is_none());
}

#[test]
fn repeated_scans_discard_the_file_when_work_runs_out() {
    let fx = Fixture::new();
    let text = format!("{}; {}", "class A ".repeat(6000), script("public void ScriptMain() {}"));
    let facts = Reader::new(&fx.0, &NoTables).read("Main.cs", text.as_bytes());
    assert!(facts.class.is_none());
    assert!(facts.unknown > 0);
    assert!(routes::parse(&text).is_none());
}

#[test]
fn oversized_raw_rooms_keep_the_map_without_a_room() {
    let raw = format!("{}Room", " ".repeat(4096));
    let stop = routes::Stop::new("Town", &raw, "").unwrap();
    assert_eq!(stop.map, "town");
    assert!(stop.cell.is_empty());
    assert_eq!(routes::Stop::new("Town", " Room ", "").unwrap().cell, "room");
}
