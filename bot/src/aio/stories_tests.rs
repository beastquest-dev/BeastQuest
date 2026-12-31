use super::*;
use crate::aio::facts::CsvFacts;
use crate::script_library::data::parse_csv;

// Slot 7 is placeable; slot 8 has a talk quest; slot 9 has a members quest.
const QUESTS: &str = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n\
101,First Fang,false,1,true,7,1,,,0,0,Fang x2,\n\
102,Second Fang,false,1,true,7,2,,,0,0,Fang x3,\n\
201,A Talk,false,1,true,8,1,,,0,0,,\n\
202,A Fight,false,1,true,8,2,,,0,0,Fang,\n\
301,Members Only,true,1,true,9,1,,,0,0,Fang,\n";

fn data() -> RefData {
    let t = |s: &str| parse_csv(s).unwrap();
    RefData::from_tables(
        t(QUESTS),
        t("item_id,name,type,member,ac,temp\n"),
        t("map,monster\nforest,Wolf\n"),
        t("map,monster,item_or_objective\nforest,Wolf,Fang\n"),
        t("shop_id,maps,items_seen,example_source\n"),
    )
    .unwrap()
}

fn facts() -> CsvFacts {
    CsvFacts::from_text(QUESTS, "item_id,name,type,member,ac,temp\n").unwrap()
}

struct Fake(Vec<StoryScript>, BTreeMap<String, String>);

impl Shelf for Fake {
    fn scripts(&self) -> &[StoryScript] {
        &self.0
    }
    fn skip(&self, file: &str) -> Option<String> {
        self.1.get(file).cloned()
    }
}

fn shelf(scripts: &[(&str, &[i32])], skips: &[(&str, &str)]) -> Fake {
    Fake(
        scripts.iter().map(|(f, q)| StoryScript { file: (*f).to_string(), quests: q.iter().copied().collect() }).collect(),
        skips.iter().map(|(f, w)| ((*f).to_string(), (*w).to_string())).collect(),
    )
}

fn ways(slot: i32, step: i32, library: &Fake) -> StoryWay {
    story_ways(slot, &Reading::Known(step), &Scan::nothing("test"), &facts(), &data(), library)
}

fn starts(way: StoryWay) -> Vec<ScriptStart> {
    match way {
        StoryWay::Scripts(s) => s,
        other => panic!("expected scripts, got {other:?}"),
    }
}

#[test]
fn a_placeable_story_is_our_own_chain_from_the_present_step() {
    let library = shelf(&[("Story/All.cs", &[101, 102])], &[]);
    let StoryWay::Chain(chain) = ways(7, 1, &library) else { panic!("expected a chain") };
    let text = serde_json::to_string(&chain.chain).unwrap();
    assert!(text.contains("102") && !text.contains("101"), "{text}");
    assert!(matches!(ways(7, 2, &library), StoryWay::Done));
}

/// Quest 10435 is in the shipped wiki quests: Noxus' Bait x1 from Noxus' Gift on castleparty.
fn with_wiki_quest(items: &str) -> StoryWay {
    let quests = format!("{QUESTS}501,Before,false,1,true,11,1,,,0,0,Fang x2,\n10435,Noxus' Gift,false,1,true,11,2,,,0,0,{items},\n502,After,false,1,true,11,3,,,0,0,Fang,\n");
    let t = |s: &str| parse_csv(s).unwrap();
    let items = "item_id,name,type,member,ac,temp\n";
    let data = RefData::from_tables(
        t(&quests),
        t(items),
        t("map,monster\nforest,Wolf\n"),
        t("map,monster,item_or_objective\nforest,Wolf,Fang\n"),
        t("shop_id,maps,items_seen,example_source\n"),
    )
    .unwrap();
    let facts = CsvFacts::from_text(&quests, items).unwrap();
    story_ways(11, &Reading::Known(0), &Scan::nothing("test"), &facts, &data, &shelf(&[], &[]))
}

#[test]
fn a_quest_only_the_wiki_lists_items_for_is_hunted_in_its_place_and_named_as_such() {
    let StoryWay::Chain(made) = with_wiki_quest("") else { panic!("expected a chain") };
    let quests: Vec<i32> = made.chain.steps.iter().map(|s| s.quest).collect();
    assert_eq!(quests, [501, 10435, 502]);
    let step = &made.chain.steps[1];
    assert_eq!((step.map.as_str(), step.monsters.as_slice(), step.item.as_str()), ("castleparty", &["Noxus' Gift".to_string()][..], ""));
    assert!(step.note.contains("AQW Wiki") && step.note.contains("Noxus' Bait x1"), "{}", step.note);
    assert!(made.gaps.iter().any(|g| g.contains("10435") && g.contains("AQW Wiki")), "{:?}", made.gaps);
}

#[test]
fn our_own_items_win_over_the_wiki() {
    let StoryWay::Chain(made) = with_wiki_quest("Fang x4") else { panic!("expected a chain") };
    let step = &made.chain.steps[1];
    assert_eq!((step.map.as_str(), step.item.as_str(), step.count), ("forest", "Fang", 4));
    assert!(made.gaps.iter().all(|g| !g.contains("Wiki")), "{:?}", made.gaps);
}

#[test]
fn every_shipped_wiki_quest_names_its_items_monsters_and_map() {
    assert!(!WIKI_QUESTS.is_empty());
    for q in WIKI_QUESTS.values() {
        assert!(!q.map.is_empty() && !q.monsters.is_empty() && !q.items.is_empty(), "{q:?}");
        assert!(q.items.iter().all(|i| i.count > 0 && !i.name.is_empty()), "{q:?}");
    }
}

/// One story quest whose item the player's own tables say nothing about.
fn story_of(quest: i32, item: &str) -> StoryWay {
    let quests = format!("{}{quest},Horror,false,1,true,10,1,,,0,0,{item} x2,\n", QUESTS);
    let data = RefData::from_tables(
        parse_csv(&quests).unwrap(),
        parse_csv("item_id,name,type,member,ac,temp\n").unwrap(),
        parse_csv("map,monster\ndeepforest,Aberrant Horror\nstairway,Grateful Undead\n").unwrap(),
        parse_csv("map,monster,item_or_objective\nforest,Wolf,Fang\n").unwrap(),
        parse_csv("shop_id,maps,items_seen,example_source\n").unwrap(),
    )
    .unwrap();
    let facts = CsvFacts::from_text(&quests, "item_id,name,type,member,ac,temp\n").unwrap();
    story_ways(10, &Reading::Known(0), &Scan::nothing("test"), &facts, &data, &shelf(&[], &[]))
}

/// Quest 8080 is the one the shipped wiki table names for this item.
#[test]
fn a_story_only_the_wiki_table_places_is_our_own_chain() {
    let StoryWay::Chain(chain) = story_of(8080, "Aberrant Horror Slain") else { panic!("expected a chain") };
    let text = serde_json::to_string(&chain.chain).unwrap();
    assert!(text.contains("8080") && text.contains("deepforest") && text.contains("Aberrant Horror"), "{text}");
    assert!(matches!(story_of(8080, "No Such Item Anywhere"), StoryWay::Nothing(_)));
}

/// Three quests ask for "Soldiers Defeated", each from other soldiers on another map.
#[test]
fn an_item_name_quests_share_is_hunted_where_this_quests_own_one_drops() {
    let falguard = &["Chaonslaught Caster", "Chaonslaught Cavalry", "Chaonslaught Warrior"][..];
    for (quest, map, monsters) in [(2666, "falguard", falguard), (8062, "murdermoon", &["Tempest Soldier"][..])] {
        let StoryWay::Chain(made) = story_of(quest, "Soldiers Defeated") else { panic!("expected a chain for {quest}") };
        let step = made.chain.steps.last().unwrap();
        assert_eq!((step.map.as_str(), &step.monsters[..]), (map, &monsters.iter().map(|m| m.to_string()).collect::<Vec<_>>()[..]));
    }
}

/// The wiki gives palooza, stairway and talkypalooza; the player's own list only knows the monster on stairway.
#[test]
fn of_several_wiki_maps_the_one_the_players_own_monster_list_confirms_wins() {
    let StoryWay::Chain(made) = story_of(650, "Box of Brightburn Matches") else { panic!("expected a chain") };
    assert_eq!(made.chain.steps.last().unwrap().map, "stairway");
}

/// The tables as they are for two shared names: the only recorded place belongs to 4159 and 8009.
/// Quests 9001 and 9002 stand for quests the wiki says nothing about.
fn shared(quest: i32) -> TemplateResult {
    let row = |id: i32, item: &str| format!("{id},Quest {id},false,1,true,{},1,,,0,0,{item} x3,\n", if id == quest { 10 } else { 77 });
    let quests = format!(
        "{QUESTS}{}{}{}{}{}{}",
        row(2631, "Frogzard Meat"),
        row(4159, "Frogzard Meat"),
        row(9001, "Frogzard Meat"),
        row(2440, "Coffee Beans"),
        row(8009, "Coffee Beans"),
        row(9002, "Lone Bean")
    );
    let items = "item_id,name,type,member,ac,temp\n15804,Frogzard Meat,,,,\n29365,Frogzard Meat,,,,\n14392,Coffee Beans,,,,\n60501,Coffee Beans,,,,\n5,Lone Bean,,,,\n6,Lone Bean,,,,\n";
    let t = |s: &str| parse_csv(s).unwrap();
    let data = RefData::from_tables(
        t(&quests),
        t(items),
        t("map,monster\nnexus,Frogzard\ngreenguardwest,Frogzard\nfarm,Scarecrow\nvendorbooths,Caffeine Imp\n"),
        t("map,monster,item_or_objective\nnexus,Frogzard,Frogzard Meat\nvendorbooths,Caffeine Imp,Coffee Beans\nforest,Wolf,Lone Bean\n"),
        t("shop_id,maps,items_seen,example_source\n"),
    )
    .unwrap();
    let facts = CsvFacts::from_text(&quests, items).unwrap();
    match story_ways(10, &Reading::Known(0), &Scan::nothing("test"), &facts, &data, &shelf(&[], &[])) {
        StoryWay::Chain(made) => *made,
        other => panic!("expected a chain for {quest}, got {other:?}"),
    }
}

#[test]
fn a_place_recorded_for_another_quests_item_gives_way_to_this_quests_own() {
    let places = [
        (2631, "greenguardwest", "Frogzard"),
        (4159, "nexus", "Frogzard"),
        (2440, "farm", "Scarecrow"),
        (8009, "vendorbooths", "Caffeine Imp"),
    ];
    for (quest, map, monster) in places {
        let made = shared(quest);
        let step = made.chain.steps.last().unwrap();
        assert_eq!((step.map.as_str(), step.monsters.as_slice()), (map, &[monster.to_string()][..]), "{quest}");
    }
    assert!(shared(2631).gaps.is_empty() && shared(2440).gaps.is_empty());
}

#[test]
fn a_place_known_only_by_a_shared_name_is_called_a_guess() {
    let guess = shared(9001);
    assert_eq!(guess.chain.steps.last().unwrap().map, "nexus");
    assert!(guess.gaps.iter().any(|g| g.contains("9001") && g.contains("Frogzard Meat") && g.contains("guess")), "{:?}", guess.gaps);
    // Two items carry this name, but only one quest asks for it.
    assert!(shared(9002).gaps.is_empty());
}

#[test]
fn another_quests_item_of_the_same_name_places_nothing() {
    let StoryWay::Nothing(why) = story_of(401, "Soldiers Defeated") else { panic!("expected no way") };
    assert!(why.contains("401") && why.contains("Soldiers Defeated"), "{why}");
}

#[test]
fn a_story_we_cannot_place_takes_the_story_script_that_covers_it() {
    let library = shelf(
        &[("Farm/Mixed.cs", &[201, 202, 900]), ("Story/Eight.cs", &[201, 202]), ("Army/Eight.cs", &[201, 202]), ("CoreEight.cs", &[201, 202])],
        &[],
    );
    let got = starts(ways(8, 0, &library));
    assert_eq!(got, [ScriptStart { file: "Story/Eight.cs".into(), covers: vec![201, 202], skip: None }]);
}

#[test]
fn the_smallest_script_that_covers_a_story_wins() {
    let library = shelf(&[("Story/All.cs", &[201, 202, 900, 901]), ("Other/Eight.cs", &[201, 202])], &[]);
    assert_eq!(starts(ways(8, 0, &library))[0].file, "Other/Eight.cs");
}

#[test]
fn several_scripts_are_listed_in_quest_order() {
    let library = shelf(&[("Story/B.cs", &[202]), ("Story/A.cs", &[201])], &[]);
    let got = starts(ways(8, 0, &library));
    assert_eq!(got.iter().map(|s| s.file.as_str()).collect::<Vec<_>>(), ["Story/A.cs", "Story/B.cs"]);
}

#[test]
fn a_skipped_script_gives_way_to_another_and_keeps_its_reason_alone() {
    let both: &[(&str, &[i32])] = &[("Story/A.cs", &[201, 202]), ("Other/B.cs", &[201, 202])];
    let got = starts(ways(8, 0, &shelf(both, &[("Story/A.cs", "set the options of Story/A.cs first")])));
    assert_eq!((got[0].file.as_str(), &got[0].skip), ("Other/B.cs", &None));
    let got = starts(ways(8, 0, &shelf(&both[..1], &[("Story/A.cs", "set the options of Story/A.cs first")])));
    assert_eq!(got[0].skip.as_deref(), Some("set the options of Story/A.cs first"));
}

/// What the game's record of a story allows: its first quests, up to the one nobody can place.
#[test]
fn a_story_known_only_at_its_start_is_played_up_to_there() {
    let first = |step: i32, library: &Fake| {
        let text = QUESTS.replace("201,A Talk,false,1,true,8,1,,,0,0,,", "201,A Talk,false,1,true,8,1,,,0,0,Fang,").replace("202,A Fight,false,1,true,8,2,,,0,0,Fang,", "202,A Fight,false,1,true,8,2,,,0,0,,");
        assert_ne!(text, QUESTS);
        let t = |s: &str| parse_csv(s).unwrap();
        let data = RefData::from_tables(
            t(&text),
            t("item_id,name,type,member,ac,temp\n"),
            t("map,monster\nforest,Wolf\n"),
            t("map,monster,item_or_objective\nforest,Wolf,Fang\n"),
            t("shop_id,maps,items_seen,example_source\n"),
        )
        .unwrap();
        story_ways(8, &Reading::Known(step), &Scan::nothing("test"), &facts(), &data, library)
    };
    let StoryWay::Chain(chain) = first(0, &shelf(&[], &[])) else { panic!("expected a chain") };
    assert_eq!(chain.chain.steps.iter().map(|s| s.quest).collect::<Vec<_>>(), [201]);
    assert!(chain.gaps.iter().any(|g| g.contains("first 1 of 2") && g.contains("202")), "{:?}", chain.gaps);
    // After it the run asks again, and is told what stops the rest.
    let StoryWay::Nothing(why) = first(1, &shelf(&[], &[])) else { panic!("expected a reason") };
    assert!(why.contains("202"), "{why}");
    // A script for the whole story goes first; one that may not start does not.
    let whole: &[(&str, &[i32])] = &[("Story/A.cs", &[201, 202])];
    assert!(matches!(first(0, &shelf(whole, &[])), StoryWay::Scripts(_)));
    assert!(matches!(first(0, &shelf(whole, &[("Story/A.cs", "it buys")])), StoryWay::Chain(_)));
    assert!(matches!(first(1, &shelf(whole, &[("Story/A.cs", "it buys")])), StoryWay::Scripts(_)));
}

#[test]
fn every_reason_an_item_stops_a_chain_is_told_apart() {
    let quests = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n\
        1,One,false,1,true,9,1,,,0,0,Fang x1; Sword x1; Medal x1; Dust x1,\n2,Two,false,1,true,9,2,,,0,0,,Medal x1\n";
    let t = |s: &str| parse_csv(s).unwrap();
    let data = RefData::from_tables(
        t(quests),
        t("item_id,name,type,member,ac,temp\n"),
        t("map,monster\nforest,Wolf\n"),
        t("map,monster,item_or_objective\nforest,Wolf,Fang\n"),
        t("shop_id,maps,items_seen,example_source\n5,town,Sword,test\n"),
    )
    .unwrap();
    let named = |s, item: &str| (s, item.to_string());
    assert_eq!(stops(&data, 1), [named(Stop::Shop, "Sword"), named(Stop::Reward, "Medal"), named(Stop::NoPlace, "Dust")]);
    assert_eq!(stops(&data, 2), [named(Stop::NothingListed, "")]);
    assert_eq!(stops(&data, 3), [named(Stop::NoQuest, "")]);
}

#[test]
fn nothing_names_the_first_quest_nobody_can_place() {
    let StoryWay::Nothing(why) = ways(8, 0, &shelf(&[("Story/Half.cs", &[202])], &[])) else { panic!() };
    assert!(why.contains("201") && why.contains("A Talk"), "{why}");
}

#[test]
fn a_members_quest_is_skipped_only_for_a_known_non_member() {
    let mut scan = Scan::nothing("test");
    let none = shelf(&[], &[]);
    assert!(matches!(story_ways(9, &Reading::Known(0), &scan, &facts(), &data(), &none), StoryWay::Chain(_)));
    scan.member = Reading::Known(false);
    let StoryWay::Nothing(why) = story_ways(9, &Reading::Known(0), &scan, &facts(), &data(), &none) else { panic!() };
    assert!(why.contains("membership"), "{why}");
}

#[test]
fn an_unnamed_story_shows_its_first_and_last_quest() {
    assert_eq!(name_of(7, None, &facts()), "First Fang to Second Fang");
    assert_eq!(name_of(9, None, &facts()), "Members Only");
    let note = StoryNote { name: "Fangs".into(), ..StoryNote::default() };
    assert_eq!(name_of(7, Some(&note), &facts()), "Fangs");
}

#[test]
fn seasonal_stories_run_in_season_and_unknown_ones_are_not_skipped() {
    let note = StoryNote { season: "Frostval".into(), months: vec![12], ..StoryNote::default() };
    assert_eq!(skipped_for_now(Some(&note), 12), None);
    assert!(skipped_for_now(Some(&note), 6).unwrap().contains("Frostval"));
    assert_eq!(skipped_for_now(None, 6), None);
    assert_eq!(skipped_for_now(Some(&StoryNote::default()), 6), None);
    let closed = StoryNote { closed: "a one time event".into(), ..StoryNote::default() };
    assert_eq!(skipped_for_now(Some(&closed), 12).as_deref(), Some("a one time event"));
}

#[test]
fn a_story_is_stuck_five_minutes_after_a_turn_in_that_did_not_move_it() {
    let at = Duration::from_secs;
    let mut p = Progress::new(3);
    assert!(!p.stuck(3, at(10_000)), "no turn-in yet");
    p.turned_in(at(10));
    p.turned_in(at(200));
    assert!(!p.stuck(3, at(309)));
    assert!(p.stuck(3, at(310)));
    assert!(!p.stuck(4, at(311)), "a rise clears it");
    p.turned_in(at(400));
    assert!(!p.stuck(4, at(699)));
}

#[test]
fn a_library_script_that_sells_or_has_unset_options_is_skipped() {
    let root = std::env::temp_dir().join(format!("bq-stories-{}", std::process::id()));
    let scripts = root.join(SKUA_SCRIPTS_DIR).join("Story");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(scripts.join("Sells.cs"), "class Script { void ScriptMain() { Core.SellItem(\"Junk\"); } }\n").unwrap();
    std::fs::write(scripts.join("Plain.cs"), "class Script { void ScriptMain() { Core.EnsureAccept(1); } }\n").unwrap();
    std::fs::write(root.join(SKUA_SCRIPTS_DIR).join("CoreBots.cs"), "class CoreBots { }\n").unwrap();
    let form = |preconfigure: bool, saved: bool| OptionsForm {
        storage: "x".into(),
        preconfigure,
        saved,
        options: vec![crate::script_library::skua::OptionField {
            group: String::new(),
            name: "n".into(),
            display_name: String::new(),
            description: String::new(),
            kind: crate::script_library::skua::OptionKind::Bool,
            enum_values: Vec::new(),
            default: String::new(),
            value: String::new(),
        }],
    };
    let unset = move |_: &Path, _: &str| Ok(form(true, false));
    let set = move |_: &Path, _: &str| Ok(form(true, true));
    let shelf = |cs_off: Option<&str>, options| LibraryShelf {
        root: &root,
        scripts: Vec::new(),
        cs_off: cs_off.map(str::to_string),
        options,
    };
    let sells = shelf(None, &set).skip("Story/Sells.cs").unwrap();
    assert!(sells.to_lowercase().contains("sells"), "{sells}");
    assert_eq!(shelf(None, &set).skip("Story/Plain.cs"), None);
    assert_eq!(shelf(None, &unset).skip("Story/Plain.cs").as_deref(), Some("set the options of Story/Plain.cs first"));
    assert_eq!(shelf(Some("C# scripts are off"), &set).skip("Story/Plain.cs").as_deref(), Some("C# scripts are off"));
}

#[test]
fn a_rebuilt_index_lists_the_quests_of_a_story_script() {
    let dir = std::env::temp_dir().join(format!("bq-story-index-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Story")).unwrap();
    let script = "//cs_include Scripts/Story/CoreEight.cs\nclass Do { public void ScriptMain(IScriptInterface bot) { new CoreEight().DoAll(); } }";
    std::fs::write(dir.join("Story/Eight.cs"), script).unwrap();
    let story = |quest| format!("class CoreEight {{ public void DoAll() {{ Story.ChainQuest({quest}); }} }}");
    std::fs::write(dir.join("Story/CoreEight.cs"), story(201)).unwrap();
    let quests_of = |index: &ItemIndex| {
        scripts_in(index).into_iter().find(|s| s.file == "Story/Eight.cs").map(|s| s.quests)
    };
    let (first, _) = ItemIndex::build(&dir, None, None, "now");
    assert_eq!(quests_of(&first), Some(BTreeSet::from([201])));
    // Only the story file changes: the script's own row is kept, its quests are not.
    std::fs::write(dir.join("Story/CoreEight.cs"), story(202)).unwrap();
    let (second, _) = ItemIndex::build(&dir, None, Some(&first), "later");
    assert_eq!(quests_of(&second), Some(BTreeSet::from([202])));
}

/// For the slots with no way to play: how many each reason stops first, stops at all, and stops alone.
#[derive(Default)]
struct StopTable {
    rows: BTreeMap<(&'static str, Stop), [usize; 5]>,
    /// Slots with a members' quest, slots whose story is closed, and slots of a season.
    also: BTreeMap<&'static str, [usize; 3]>,
    slots: Vec<String>,
}

impl StopTable {
    fn add(&mut self, group: &'static str, slot: i32, facts: &CsvFacts, data: &RefData) {
        let left = quests_left(slot, 0, facts);
        let found: Vec<Vec<(Stop, String)>> = left.iter().map(|q| stops(data, q.id)).collect();
        let kinds: BTreeSet<Stop> = found.iter().flatten().map(|(s, _)| *s).collect();
        if let Some((first, _)) = found.iter().flatten().next() {
            self.rows.entry((group, *first)).or_default()[0] += 1;
        }
        for kind in &kinds {
            let row = self.rows.entry((group, *kind)).or_default();
            row[1] += 1;
            row[2] += usize::from(kinds.len() == 1);
            row[3] += found.iter().filter(|q| q.iter().any(|(s, _)| s == kind)).count();
            row[4] += found.iter().flatten().filter(|(s, _)| s == kind).count();
        }
        let open = found.iter().filter(|q| q.is_empty()).count();
        let lead = found.iter().take_while(|q| q.is_empty()).count();
        let level = left.iter().map(|q| q.level).max().unwrap_or(0);
        let about = note(slot);
        let closed = about.map_or("", |n| n.closed.as_str());
        let also = self.also.entry(group).or_default();
        also[0] += usize::from(left.iter().any(|q| q.member));
        also[1] += usize::from(!closed.is_empty());
        also[2] += usize::from(about.is_some_and(|n| !n.season.is_empty()));
        let each: Vec<String> = left
            .iter()
            .zip(&found)
            .flat_map(|(q, f)| f.iter().map(move |(s, item)| format!("{} {s:?} {item}", q.id)))
            .collect();
        self.slots.push(format!(
            "{group}|{slot}|{}|{} steps|{open} placed|{lead} at the start|level {level}|{closed}|{}",
            name_of(slot, about, facts),
            left.len(),
            each.join("; ")
        ));
    }

    /// What our own chain would do, so that chains to try can be picked.
    fn add_chain(&mut self, slot: i32, chain: &crate::script_library::chain::QuestChain, facts: &CsvFacts) {
        let steps: Vec<String> = chain
            .steps
            .iter()
            .map(|s| format!("{}/{}/{}/{} x{}", s.quest, s.map, s.monsters.join("+"), s.item, s.count))
            .collect();
        self.slots.push(format!("chain|{slot}|{}|{}", name_of(slot, note(slot), facts), steps.join("; ")));
    }

    fn print(&self) {
        println!("\ngroup      first  slots  alone  quests  items  reason");
        for ((group, stop), [first, all, alone, quests, items]) in &self.rows {
            println!("{group:10} {first:5} {all:6} {alone:6} {quests:7} {items:6}  {}", stop.text());
        }
        for (group, [member, closed, season]) in &self.also {
            println!("{group:10} slots with a members' quest {member}, closed {closed}, seasonal {season}");
        }
        // The slot list is long, so it is only written when a file is named for it.
        if let Ok(path) = std::env::var("AIO_COVERAGE_SLOTS") {
            std::fs::write(path, self.slots.join("\n")).unwrap();
        }
    }
}

/// Counts, over the player's own data and library, how each story would be done from its start.
/// Options are not read here (that needs the script runner), so a script with unset options counts
/// as ready.
#[test]
#[ignore = "reads the data and library on this computer"]
fn coverage_on_this_computer() {
    let home = std::env::var("HOME").unwrap();
    let data_dir = Path::new(&home).join("Documents/BeastQuest/Data");
    let root = Path::new(&home).join("Documents/BeastQuest/Scripts");
    let (facts, data) = (CsvFacts::load(&data_dir).unwrap(), RefData::load(&data_dir).unwrap());
    let old = ItemIndex::load(&root).unwrap();
    let started = std::time::Instant::now();
    let (index, _) = ItemIndex::build(&root.join(SKUA_SCRIPTS_DIR), Some(&data), old.as_ref(), "coverage");
    println!("index built in {:?}", started.elapsed());
    let none = |_: &Path, _: &str| {
        Ok(OptionsForm { storage: String::new(), preconfigure: false, saved: false, options: Vec::new() })
    };
    let shelf = LibraryShelf { root: &root, scripts: scripts_in(&index), cs_off: None, options: &none };
    let mut slots: BTreeMap<&str, usize> = BTreeMap::new();
    let mut quests: BTreeMap<&str, usize> = BTreeMap::new();
    let mut skips: BTreeMap<String, usize> = BTreeMap::new();
    let mut table = StopTable::default();
    let mut part = 0;
    // Held-back slots where only a later script is held back, so the story does begin.
    let mut begun = Vec::new();
    for (&slot, ids) in facts.stories() {
        let way = story_ways(slot, &Reading::Known(0), &Scan::nothing("coverage"), &facts, &data, &shelf);
        if let StoryWay::Chain(made) = &way {
            table.add_chain(slot, &made.chain, &facts);
        }
        let kind = match way {
            StoryWay::Done => "no quest",
            StoryWay::Chain(_) if quests_left(slot, 0, &facts).iter().all(|q| stops(&data, q.id).is_empty()) => "own chain",
            StoryWay::Chain(chain) => {
                part += chain.chain.steps.iter().map(|s| s.quest).collect::<BTreeSet<_>>().len();
                "own chain, first part"
            }
            StoryWay::Nothing(_) => "nothing",
            StoryWay::Scripts(starts) => {
                let mut held = false;
                for why in starts.iter().filter_map(|s| s.skip.as_deref()) {
                    held = true;
                    let why = why.split_once(": ").map_or(why, |(_, w)| w);
                    *skips.entry(why.chars().take(90).collect()).or_default() += 1;
                }
                if held && starts[0].skip.is_none() {
                    begun.push(slot);
                }
                if held { "library script, held back" } else { "library script" }
            }
        };
        let group = match kind {
            "nothing" => "nothing",
            "library script, held back" => "held back",
            "own chain, first part" => "first part",
            _ => "",
        };
        if !group.is_empty() {
            table.add(group, slot, &facts, &data);
        }
        *slots.entry(kind).or_default() += 1;
        *quests.entry(kind).or_default() += ids.len();
    }
    println!("scripts indexed: {}", shelf.scripts.len());
    println!("slots: {slots:?}");
    println!("quests: {quests:?}, of the first parts {part} are played");
    println!("held back later on, the first script does start: {begun:?}");
    let mut skips: Vec<_> = skips.into_iter().collect();
    skips.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (why, n) in skips.iter().take(12) {
        println!("{n:4} {why}");
    }
    table.print();
}

#[test]
fn a_repeatable_step_is_played_and_one_quest_does_a_shared_step() {
    let text = format!("{QUESTS}103,Members' Way,true,1,false,7,1,,,0,0,,\n104,Third,false,1,true,7,3,,,0,0,,\n105,Hard Way,false,50,false,7,3,,,0,0,,\n");
    let facts = CsvFacts::from_text(&text, "item_id,name,type,member,ac,temp\n").unwrap();
    let left: Vec<i32> = quests_left(7, 0, &facts).iter().map(|q| q.id).collect();
    assert_eq!(left, [101, 102, 104]);
}

#[test]
fn a_quest_the_planner_counts_as_no_story_step_is_not_waited_for() {
    let text = format!("{QUESTS}103,Not A Step,false,1,true,7,40,,,0,0,,\n");
    let facts = CsvFacts::from_text(&text, "item_id,name,type,member,ac,temp\n").unwrap();
    let left: Vec<i32> = quests_left(7, 1, &facts).iter().map(|q| q.id).collect();
    assert_eq!(left, [102]);
}

#[test]
fn a_story_the_game_did_not_answer_for_is_not_started_from_the_beginning() {
    let library = shelf(&[("Story/All.cs", &[101, 102])], &[]);
    let step = Reading::unknown("the game did not answer for a story");
    let way = story_ways(7, &step, &Scan::nothing("test"), &facts(), &data(), &library);
    let StoryWay::Nothing(why) = way else { panic!("expected a reason, got {way:?}") };
    assert!(why.contains("did not answer"), "{why}");
}

#[test]
fn a_step_without_a_place_is_skipped_with_its_own_reason() {
    let quests = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n\
        2096,Talk,false,1,true,9,1,,,0,0,Convince the Knights x5,\n2441,Heart,false,1,true,9,2,,,0,0,Default Sword x1,\n\
        1,Other,false,1,true,9,3,,,0,0,Default Sword x1,\n";
    let t = |s: &str| parse_csv(s).unwrap();
    let data = |drops: &str| {
        RefData::from_tables(
            t(quests),
            t("item_id,name,type,member,ac,temp\n"),
            t("map,monster\nforest,Wolf\n"),
            t(&format!("map,monster,item_or_objective\n{drops}")),
            t("shop_id,maps,items_seen,example_source\n"),
        )
        .unwrap()
    };
    let none = data("");
    let why = |quest| unplaced(&none, quest).unwrap();
    assert_eq!(why(2096), "quest 2096 (Talk): a talk or click step in doomhaven whose number we don't know: Convince the Knights");
    assert_eq!(why(2441), "quest 2441 (Heart): the quest takes a Default Sword: buy one first (100 gold)");
    // A reason is for its own quest only, and never lets the step in.
    assert_eq!(why(1), "quest 1 (Other): no known map and monster for an item: Default Sword");
    assert_eq!(stops(&none, 2096), [(Stop::NoPlace, "Convince the Knights".to_string())]);
}

#[test]
fn every_shipped_reason_is_short_and_plain() {
    assert!(STORY_REASONS.len() > 400);
    for ((quest, item), why) in STORY_REASONS.iter() {
        assert!(why.len() < 130 && !why.ends_with('.') && !item.is_empty(), "{quest} {item}: {why}");
    }
}

#[test]
fn a_wiki_drop_is_found_whatever_the_ellipsis_or_apostrophe() {
    assert!(!wiki_spots(8898, "Mr Ded... Dead").is_empty());
    assert!(!wiki_spots(8898, "Mr Ded\u{2026} Dead").is_empty());
    assert!(!wiki_spots(10662, "Legionnaire\u{2019}s Anima").is_empty());
    assert!(!wiki_spots(10662, "legionnaire's anima").is_empty());
    assert!(wiki_spots(1, "Mr Ded... Dead").is_empty());
}
