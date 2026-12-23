//! Ranked search over a library written for these tests. Titles, descriptions and paths are
//! invented; only the item names are the game's.

use super::*;
use crate::script_library::item_index::tests::sha;
use crate::script_library::item_index::{ITEM_INDEX_FILE, ItemIndex};
use crate::script_library::{ScriptIndex, SourceRepo};
use std::path::Path;

/// One library entry (index.json) and its facts (item-index.json).
struct Script {
    title: &'static str,
    format: &'static str,
    description: &'static str,
    path: &'static str,
    /// (name, vias, helper)
    items: &'static [(&'static str, &'static [&'static str], Option<&'static str>)],
    maps: &'static [&'static str],
}

fn index_json(scripts: &[Script]) -> serde_json::Value {
    let entries: Vec<_> = scripts
        .iter()
        .enumerate()
        .map(|(n, s)| {
            serde_json::json!({
                "id": format!("e{n}"), "title": s.title, "format": s.format, "description": s.description,
                "path": s.path, "original_path": s.path, "sha256": sha(n as u8 + 1), "runnable": s.format != "skua-cs",
            })
        })
        .collect();
    serde_json::json!({"version": 1, "generated": "", "sources": Vec::<SourceRepo>::new(), "entries": entries})
}

fn item_index_json(scripts: &[Script]) -> serde_json::Value {
    let facts: Vec<_> = scripts
        .iter()
        .enumerate()
        .map(|(n, s)| {
            let items: Vec<_> = s
                .items
                .iter()
                .map(|(name, via, helper)| serde_json::json!({"name": name, "via": via, "helper": helper}))
                .collect();
            serde_json::json!({"file": s.path, "sha256": sha(n as u8 + 1), "items": items, "maps": s.maps})
        })
        .collect();
    serde_json::json!({"version": 1, "scripts": facts})
}

fn library(scripts: &[Script]) -> (Library, ItemIndex) {
    let index: ScriptIndex = serde_json::from_value(index_json(scripts)).unwrap();
    let lib = Library::from_index(Path::new("/lib"), index);
    let items = ItemIndex::parse(&item_index_json(scripts).to_string()).unwrap();
    (lib, items)
}

fn titles(lib: &Library, hits: &[Hit]) -> Vec<String> {
    hits.iter().map(|h| lib.entries[h.index].entry.title.clone()).collect()
}

fn query(q: &str) -> Filter {
    Filter { query: q.into(), ..Filter::default() }
}

const NONE: &[&str] = &[];

/// Five scripts that farm Void Aura: three named for it, two that say so in their description,
/// most reaching it through a helper. Around them: a do-everything daily script and a class
/// script that name it directly, a merge script that only checks for it, a .gbot bot named for
/// it, and two that have nothing to do with it.
fn aura_scripts() -> Vec<Script> {
    vec![
        Script { title: "Every Daily Task", format: "skua-cs", description: "Runs each daily task.", path: "s/EveryDaily.cs",
            items: &[("Void Aura", &["drop", "quest_reward", "inventory"], None), ("Gold Voucher", &["drop"], None), ("Daily Token", &["drop"], None),
                     ("Snow Globe", &["drop"], None), ("Ice Shard", &["drop"], None), ("Spirit Orb", &["drop"], None), ("Fiend Token", &["drop"], None),
                     ("Diamond", &["drop"], None), ("Dark Crystal", &["drop"], None), ("Mystic Shard", &["drop"], None), ("Sword Rune", &["drop"], None),
                     ("Blood Gem", &["drop"], None), ("Tainted Gem", &["drop"], None), ("Totem", &["drop"], None)], maps: &["harbor"] },
        Script { title: "Boss Rush Party", format: "skua-cs", description: "Fights a boss with several accounts.", path: "s/BossRush.cs",
            items: &[("Void Aura", &["quest_reward"], None), ("Boss Token", &["quest_reward"], None)], maps: NONE },
        Script { title: "Fiend Class Unlock", format: "skua-cs", description: "Unlocks and ranks the class.", path: "s/FiendClass.cs",
            items: &[("Void Aura", &["drop", "goal", "quest_reward", "inventory"], Some("AuraKit.Collect")), ("Fiend Class", &["buy"], None),
                     ("Fiend Favor", &["goal"], Some("FiendKit.Favor")), ("Dark Crystal Shard", &["goal"], Some("FiendKit.Shard"))], maps: NONE },
        Script { title: "Nation Merge Buyer", format: "skua-cs", description: "Buys the merge items.", path: "s/NationMergeBuyer.cs",
            items: &[("Void Aura", &["inventory"], None), ("Nation Helm", &["merge_option"], None), ("Nation Cape", &["merge_option"], None)], maps: NONE },
        Script { title: "Collect Void Auras", format: "skua-cs", description: "gets void auras through the quest.", path: "s/Auras/CollectAuras.cs",
            items: &[("Void Aura", &["goal", "quest_reward", "inventory"], Some("AuraKit.Collect")), ("Fiend Essence", &["goal"], Some("AuraKit.Collect")),
                     ("Shadow Essence", &["drop"], Some("AuraKit.Collect"))], maps: &["shadowpeak"] },
        Script { title: "Quick Void Auras", format: "skua-cs", description: "gets void auras the fastest way.", path: "s/Auras/QuickAuras.cs",
            items: &[("Void Aura", &["drop", "goal", "inventory"], Some("AuraKit.Quick")), ("Void Shard", &["goal"], Some("AuraKit.Quick"))], maps: NONE },
        Script { title: "Solo Void Auras", format: "skua-cs", description: "Gets Void Auras alone.", path: "s/SoloAuras.cs",
            items: &[("Void Aura", &["drop", "goal", "quest_reward", "inventory"], None), ("Essence of Void", &["drop"], None), ("Army Token", &["drop"], None),
                     ("Fiend Essence", &["drop"], None), ("Shadow Essence", &["drop"], None), ("Void Shard", &["drop"], None), ("Aura Sigil", &["drop"], None)], maps: NONE },
        Script { title: "Shadow Essence Run", format: "skua-cs", description: "gets void auras through the shadow quest.", path: "s/Auras/ShadowRun.cs",
            items: &[("Void Aura", &["goal", "quest_reward", "inventory"], Some("AuraKit.ShadowRun")), ("Shadow Run Essence", &["goal"], Some("AuraKit.ShadowRun"))], maps: NONE },
        Script { title: "Unstable Essence Run", format: "skua-cs", description: "gets void auras through the unstable quest.", path: "s/Auras/UnstableRun.cs",
            items: &[("Void Aura", &["drop", "goal", "quest_reward", "inventory"], Some("AuraKit.UnstableRun")), ("Unstable Essence", &["goal"], Some("AuraKit.UnstableRun"))], maps: NONE },
        Script { title: "Solo Bot for Void Auras", format: "gbot", description: "A bot.", path: "g/AuraBot.gbot",
            items: &[], maps: NONE },
        Script { title: "Void Knight Visor", format: "skua-cs", description: "Buys a visor.", path: "s/VoidKnightVisor.cs",
            items: &[("Void Knight Visor", &["buy"], None)], maps: NONE },
        Script { title: "Arena Gold", format: "skua-cs", description: "Farms gold.", path: "s/ArenaGold.cs",
            items: &[("Gold", &["goal"], None)], maps: &["goldarena"] },
    ]
}

fn aura_library() -> (Library, ItemIndex) {
    library(&aura_scripts())
}

/// Done 4, the design's example: a search for Void Aura lists the Void Aura farm scripts first.
#[test]
fn void_aura_lists_the_void_aura_farm_scripts_first() {
    let (lib, items) = aura_library();
    let search = SearchIndex::build(&lib, Some(&items));
    let hits = search.search(&lib, &query("Void Aura"), &BTreeSet::new());
    let got = titles(&lib, &hits);
    let farms = ["Solo Void Auras", "Collect Void Auras", "Quick Void Auras", "Shadow Essence Run", "Unstable Essence Run"];
    let mut first: Vec<String> = got[..farms.len()].to_vec();
    first.sort();
    let mut want: Vec<String> = farms.iter().map(|s| s.to_string()).collect();
    want.sort();
    assert_eq!(first, want, "farm scripts first; got {got:?}");
    // Named for it in the title, then in the description; a script's own farm before a helper's.
    assert_eq!(&got[..3], ["Solo Void Auras", "Quick Void Auras", "Collect Void Auras"], "{got:?}");
    assert_eq!(&got[3..5], ["Shadow Essence Run", "Unstable Essence Run"], "{got:?}");
    assert!(hits[..farms.len()].iter().all(|h| h.rank == MatchRank::Exact));
    // Then the rest that name the item exactly, goal before use, focused before broad.
    assert_eq!(&got[5..9], ["Fiend Class Unlock", "Boss Rush Party", "Every Daily Task", "Nation Merge Buyer"], "{got:?}");
    // The .gbot named for it has no item facts and matches by title only, after every exact
    // item match.
    assert_eq!(got[9], "Solo Bot for Void Auras");
    assert_eq!(hits[9].rank, MatchRank::Contains);
    assert_eq!(got.len(), 10, "{got:?}");
    // A prefix: titles and items starting with the search.
    let hits = search.search(&lib, &query("void kn"), &BTreeSet::new());
    assert_eq!(titles(&lib, &hits), ["Void Knight Visor"]);
    assert_eq!(hits[0].rank, MatchRank::Prefix);
}

#[test]
fn each_result_says_why_it_matched() {
    let (lib, items) = aura_library();
    let search = SearchIndex::build(&lib, Some(&items));
    let hits = search.search(&lib, &query("void aura"), &BTreeSet::new());
    let reason = |title: &str| {
        let h = hits.iter().find(|h| lib.entries[h.index].entry.title == title).unwrap();
        h.reason.clone()
    };
    assert_eq!(
        reason("Collect Void Auras"),
        "Item: Void Aura (farm goal, quest reward, inventory check) through AuraKit.Collect; title"
    );
    assert_eq!(reason("Solo Void Auras"), "Item: Void Aura (picked up, farm goal, quest reward, inventory check); title");
    assert_eq!(reason("Solo Bot for Void Auras"), "Title");
    assert!(hits.iter().all(|h| !h.reason.is_empty() && !h.reason.contains('\u{2014}') && !h.stale));

    // Exact, prefix and contains, on a title or an item.
    let exact = search.search(&lib, &query("arena gold"), &BTreeSet::new());
    assert_eq!((exact[0].rank, exact[0].reason.as_str()), (MatchRank::Exact, "Title"));
    let prefix = search.search(&lib, &query("Unstable"), &BTreeSet::new());
    assert_eq!(titles(&lib, &prefix), ["Unstable Essence Run"]);
    assert_eq!(prefix[0].rank, MatchRank::Prefix);
    assert!(prefix[0].reason.starts_with("Item: Unstable Essence"), "{}", prefix[0].reason);
    let contains = search.search(&lib, &query("crystal"), &BTreeSet::new());
    assert!(contains.iter().all(|h| h.rank == MatchRank::Contains), "{contains:?}");
    assert_eq!(titles(&lib, &contains), ["Fiend Class Unlock", "Every Daily Task"], "a farm goal before a drop");
}

#[test]
fn descriptions_maps_and_paths_are_searched_too() {
    let (lib, items) = aura_library();
    let search = SearchIndex::build(&lib, Some(&items));
    let none = BTreeSet::new();
    let hits = search.search(&lib, &query("several accounts"), &none);
    assert_eq!(titles(&lib, &hits), ["Boss Rush Party"]);
    assert_eq!((hits[0].rank, hits[0].reason.as_str()), (MatchRank::Other, "Description"));
    let hits = search.search(&lib, &query("goldarena"), &none);
    assert_eq!(titles(&lib, &hits), ["Arena Gold"]);
    assert_eq!(hits[0].reason, "Map: goldarena");
    let hits = search.search(&lib, &query("NationMergeBuyer.cs"), &none);
    assert_eq!(titles(&lib, &hits), ["Nation Merge Buyer"]);
    assert_eq!(hits[0].reason, "Title, path or tags");
    assert!(search.search(&lib, &query("nothing like this"), &none).is_empty());
}

#[test]
fn filters_apply_and_an_empty_search_keeps_library_order() {
    let (lib, items) = aura_library();
    let search = SearchIndex::build(&lib, Some(&items));
    let none = BTreeSet::new();
    let all = search.search(&lib, &Filter::default(), &none);
    let order: Vec<usize> = all.iter().map(|h| h.index).collect();
    assert_eq!(order, lib.filter_indices(&Filter::default(), &none));
    let gbots = search.search(&lib, &Filter { query: "void aura".into(), format: Some(ScriptFormat::Gbot), ..Filter::default() }, &none);
    assert_eq!(titles(&lib, &gbots), ["Solo Bot for Void Auras"]);
    let fav: BTreeSet<String> = [lib.entries[all[0].index].entry.id.clone()].into();
    let only = search.search(&lib, &Filter { favorites_only: true, ..Filter::default() }, &fav);
    assert_eq!(only.len(), 1);
}

/// The list the Scripts window and the control surface already show is ranked: with search
/// text, [`Library::filter_indices`] is the ranked order.
#[test]
fn the_library_list_is_ranked_with_the_loaded_item_index() {
    let (mut lib, items) = aura_library();
    lib.set_item_index(Some(items));
    let none = BTreeSet::new();
    let ranked: Vec<String> = lib.filter_indices(&query("void aura"), &none).into_iter().map(|i| lib.entries[i].entry.title.clone()).collect();
    let hits = lib.search(&query("void aura"), &none);
    assert_eq!(ranked, titles(&lib, &hits));
    assert_eq!(ranked[0], "Solo Void Auras");
    assert_eq!(ranked.len(), 10, "items count as matches, not only title, path and tags");
}

/// The item index is read once, at library load. A search reads only what was loaded: with the
/// file on disk replaced after load, searches still answer from the loaded copy, and no file is
/// written or rebuilt.
#[test]
fn search_reads_only_what_was_loaded() {
    let dir = std::env::temp_dir().join(format!("bq-search-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scripts = aura_scripts();
    std::fs::write(dir.join("index.json"), index_json(&scripts).to_string()).unwrap();
    std::fs::write(dir.join(ITEM_INDEX_FILE), item_index_json(&scripts).to_string()).unwrap();
    let lib = Library::load(&dir).unwrap();
    assert!(lib.item_index().is_some());

    let replaced = item_index_json(&scripts).to_string().replace("Unstable Essence", "Replaced Item");
    std::fs::write(dir.join(ITEM_INDEX_FILE), &replaced).unwrap();
    let listing = || -> Vec<(String, u64, std::time::SystemTime)> {
        let mut v: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|f| {
                let m = f.metadata().unwrap();
                (f.file_name().to_string_lossy().into_owned(), m.len(), m.modified().unwrap())
            })
            .collect();
        v.sort();
        v
    };
    let before = listing();
    let none = BTreeSet::new();
    let hits = lib.search(&query("Unstable Essence"), &none);
    assert_eq!(titles(&lib, &hits), ["Unstable Essence Run"]);
    assert_eq!(hits[0].rank, MatchRank::Exact, "the loaded item matches exactly; the title alone would be a prefix");
    assert!(hits[0].reason.starts_with("Item: Unstable Essence"), "{}", hits[0].reason);
    assert!(lib.search(&query("Replaced Item"), &none).is_empty(), "a search never reads the file again");
    let _ = lib.filter_indices(&query("void aura"), &none);
    assert_eq!(listing(), before, "a search never writes or rebuilds the index");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Keys built for one load never describe another load's entries.
#[test]
fn keys_from_another_load_never_misattribute() {
    let (lib, items) = aura_library();
    let search = SearchIndex::build(&lib, Some(&items));
    let index: ScriptIndex = serde_json::from_value(index_json(&aura_scripts())).unwrap();
    let mut other = Library::from_index(Path::new("/lib"), index);
    other.entries.reverse();
    let hits = search.search(&other, &query("unstable essence"), &BTreeSet::new());
    assert_eq!(titles(&other, &hits), ["Unstable Essence Run"]);
    assert_eq!(hits[0].reason, "Title, path or tags");
    // An item only the facts know finds nothing rather than the wrong entry.
    assert!(search.search(&other, &query("Fiend Favor"), &BTreeSet::new()).is_empty());
}

#[test]
fn without_an_item_index_search_still_works_by_title_and_description() {
    let (lib, _) = aura_library();
    let search = SearchIndex::build(&lib, None);
    let got = titles(&lib, &search.search(&lib, &query("void aura"), &BTreeSet::new()));
    assert_eq!(got[..4], ["Collect Void Auras", "Quick Void Auras", "Solo Void Auras", "Solo Bot for Void Auras"]);
    assert!(got.contains(&"Shadow Essence Run".to_string()), "found by its description");
}

/// Done 5: runnable and reference-only results look different until C# scripts can run.
#[test]
fn reference_only_results_look_different_until_the_runner_is_available() {
    let (lib, _) = aura_library();
    let entry = |title: &str| &lib.entries.iter().find(|e| e.entry.title == title).unwrap().entry;
    let cs = entry("Collect Void Auras");
    let gbot = entry("Solo Bot for Void Auras");

    let (cs_look, gbot_look) = (ResultLook::of(cs, false), ResultLook::of(gbot, false));
    assert_eq!((cs_look, gbot_look), (ResultLook::ReferenceOnly, ResultLook::Runnable));
    assert_ne!((cs_look.badge(), cs_look.dimmed()), (gbot_look.badge(), gbot_look.dimmed()));
    assert_eq!(cs_look.badge(), Some("Reference only"));
    assert!(!cs_look.hint().is_empty() && !cs_look.hint().contains('\u{2014}'));

    let (cs_look, gbot_look) = (ResultLook::of(cs, true), ResultLook::of(gbot, true));
    assert_eq!(cs_look, gbot_look);
    assert_eq!((cs_look.badge(), cs_look.dimmed()), (None, false));

    // As the importer writes it: runnable is false for every C# entry, and changes nothing here.
    let mut imported = cs.clone();
    imported.runnable = false;
    assert_eq!(ResultLook::of(&imported, true), ResultLook::Runnable);
    assert_eq!(ResultLook::of(&imported, false), ResultLook::ReferenceOnly);

    // The library applies today's answer: C# scripts can't run here yet.
    let cs_at = lib.entries.iter().position(|e| e.entry.title == "Collect Void Auras").unwrap();
    let gbot_at = lib.entries.iter().position(|e| e.entry.title == "Solo Bot for Void Auras").unwrap();
    assert_eq!(crate::script_library::skua::skua_runner_available(), false);
    assert_eq!((lib.look(cs_at), lib.look(gbot_at)), (ResultLook::ReferenceOnly, ResultLook::Runnable));
}

/// A `.gbot` the way the app ships them, written for these tests.
fn write_bundled_bot(path: &Path, author: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("{{\"Author\": \"{author}\", \"Commands\": {{}}}}")).unwrap();
}

/// The bots that ship inside the app are searched with the same ranking and reasons as the
/// rest of the library, on a first run with no index (no item index either) and beside an
/// imported library with its item index. Each case checks the rank and reason, which only the
/// search keys give: an entry without keys would come back as "Title, path or tags".
#[test]
fn bundled_bots_are_ranked_with_and_without_an_index() {
    let base = std::env::temp_dir().join(format!("bq-search-bundled-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = base.join("Scripts");
    let bundled = base.join("Resources/bots");
    write_bundled_bot(&bundled.join("Class/Void_Highlord.gbot"), "Someone");
    write_bundled_bot(&bundled.join("Void_Highlord_Ranks.gbot"), "Someone");
    write_bundled_bot(&bundled.join("Void_Aura_Bot.gbot"), "Someone");
    let none = BTreeSet::new();

    // First run: no index.json, so the bundled bots are the library.
    let lib = Library::load_from(&root, Some(&bundled)).expect("loads with only bundled bots");
    assert!(lib.item_index().is_none());
    assert_eq!(lib.entries.len(), 3);
    let hits = lib.search(&query("Void Highlord"), &none);
    assert_eq!(titles(&lib, &hits), ["Void Highlord", "Void Highlord Ranks"]);
    assert_eq!((hits[0].rank, hits[0].reason.as_str()), (MatchRank::Exact, "Title"));
    assert_eq!((hits[1].rank, hits[1].reason.as_str()), (MatchRank::Prefix, "Title"));
    assert_eq!(lib.filter_indices(&query("Void Highlord"), &none), hits.iter().map(|h| h.index).collect::<Vec<_>>());
    let by_source = lib.search(&query("bundled with beastquest"), &none);
    assert_eq!(by_source.len(), 3, "the source name finds every bundled bot");
    for i in 0..lib.entries.len() {
        assert_eq!(lib.look(i), ResultLook::Runnable, "a bundled .gbot always runs here");
    }
    assert!(!root.exists(), "searching a first-run library writes nothing");

    // Beside an imported library: the item index ranks the C# farms, and the bundled bot named
    // for the item comes right after the exact item matches.
    std::fs::create_dir_all(&root).unwrap();
    let scripts = aura_scripts();
    std::fs::write(root.join("index.json"), index_json(&scripts).to_string()).unwrap();
    std::fs::write(root.join(ITEM_INDEX_FILE), item_index_json(&scripts).to_string()).unwrap();
    let lib = Library::load_from(&root, Some(&bundled)).unwrap();
    assert!(lib.item_index().is_some());
    assert_eq!(lib.entries.len(), scripts.len() + 3);
    let hits = lib.search(&query("Void Aura"), &none);
    let got = titles(&lib, &hits);
    let exact = hits.iter().take_while(|h| h.rank == MatchRank::Exact).count();
    assert!(exact >= 5, "the farms match the item exactly: {got:?}");
    assert!(got[..5].contains(&"Solo Void Auras".to_string()), "{got:?}");
    let bot = hits.iter().find(|h| lib.entries[h.index].entry.source_repo == crate::script_library::BUNDLED_SOURCE).expect("bundled bot listed");
    assert_eq!(lib.entries[bot.index].entry.title, "Void Aura Bot");
    assert_eq!((bot.rank, bot.reason.as_str()), (MatchRank::Prefix, "Title"));
    assert_eq!(hits.iter().position(|h| h.index == bot.index), Some(exact), "first after the exact matches");
    let hits = lib.search(&query("Void Highlord"), &none);
    assert_eq!(titles(&lib, &hits), ["Void Highlord", "Void Highlord Ranks"]);
    assert_eq!(hits[0].rank, MatchRank::Exact);
    let _ = std::fs::remove_dir_all(&base);
}
