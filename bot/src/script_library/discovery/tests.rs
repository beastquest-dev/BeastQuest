use super::*;
use crate::gbot::{BotCommand, BotConfig};
use crate::script_library::{Filter, ScriptIndex, sha256_hex};
use std::fs;
use std::path::PathBuf;

struct Fixture {
    dir: PathBuf,
    entries: Vec<IndexEntry>,
}
impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "bq-discovery-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self {
            dir,
            entries: Vec::new(),
        }
    }

    fn add(&mut self, name: &str, path: &str, author: &str, raw: &str) {
        let (repo, original) = path.split_once('/').unwrap();
        let dest = self.dir.join(path);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(dest, raw).unwrap();
        let format = if path.ends_with(".cs") {
            "skua-cs"
        } else if path.ends_with(".bqchain") {
            "chain"
        } else {
            "gbot"
        };
        self.entries.push(
            serde_json::from_value(serde_json::json!({
                "id":path, "path":path, "title":name, "format":format, "source_repo":repo,
                "author":author, "original_path":original, "sha256":sha256_hex(raw.as_bytes())
            }))
            .unwrap(),
        );
    }

    fn finish(&self) -> (Library, Catalog) {
        let lib = Library::from_index(
            &self.dir,
            ScriptIndex {
                version: 1,
                entries: self.entries.clone(),
                sources: vec![],
                data_files: vec![],
                generated: String::new(),
            },
        );
        let catalog = Catalog::build(&lib);
        (lib, catalog)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn rooms(steps: &[(&str, &str, &str)]) -> String {
    let mut config = BotConfig::default();
    for (map, cell, monster) in steps {
        config.commands.push(BotCommand::Join {
            map: map.to_string(),
            cell: cell.to_string(),
            pad: "Spawn".into(),
        });
        if !monster.is_empty() {
            config.commands.push(BotCommand::Kill {
                monster: monster.to_string(),
                hunt: false,
            });
        }
    }
    config.to_gbot_json().unwrap()
}

fn all(lib: &Library, catalog: &Catalog, state: &ScriptsState) -> Vec<Group> {
    catalog.groups(
        lib,
        &lib.filter_indices(&Filter::default(), &state.favorites),
        &Browse::default(),
        state,
    )
}

#[test]
fn room_and_monster_belong_to_one_map_before_visiting_storylines() {
    let mut f = Fixture::new();
    for (name, places) in [
        (
            "Adventure Story",
            vec![("forest", "Enter", ""), ("cave", "r8", "Dragon")],
        ),
        ("Battle", vec![("forest-1234", "Enter", "")]),
        ("Camp", vec![("forest", "r2", "")]),
        ("Wolf", vec![("forest", "r4", "Wolf")]),
        ("Elsewhere", vec![("cave", "r2", "Wolf")]),
    ] {
        f.add(name, &format!("A/{name}.gbot"), "", &rooms(&places));
    }
    let (lib, catalog) = f.finish();
    let state = ScriptsState::new_empty();
    let groups = all(&lib, &catalog, &state);
    let here = Here::new(
        "FoReSt-4321",
        "R2",
        "Left",
        vec!["wolf".into(), "Dragon".into()],
    )
    .unwrap();
    let picks = catalog.nearby(&lib, &groups, &here, &state);
    assert_eq!(
        picks
            .iter()
            .map(|(i, fit)| (lib.entries[*i].entry.title.as_str(), fit.label()))
            .collect::<Vec<_>>(),
        [
            ("Wolf", "Wolf"),
            ("Camp", "This room"),
            ("Battle", "This map"),
            ("Adventure Story", "Story visits here")
        ]
    );
    assert!(
        catalog
            .nearby(&lib, &groups, &Here::default(), &state)
            .is_empty()
    );
    assert!(Here::new("", "", "", vec![]).is_none());
}

#[test]
fn named_farm_map_outranks_return_stops_without_inventing_maps_from_prose() {
    let mut f = Fixture::new();
    let travel = rooms(&[("canyon", "Enter", ""), ("town", "Enter", "")]);
    for (label, desc) in [
        (
            "Farm",
            "Requires /town first. Farm a trophy in /canyon. Returns to /town.",
        ),
        ("Unverified", "This description mentions /elsewhere."),
        ("Untitled", "Description (Write in RTF)"),
        ("Plain", "Description (in Rich Text Format)"),
        ("Template", "Description (Write in Rich Text Format)"),
    ] {
        f.add(label, &format!("A/{label}.gbot"), "", &travel);
        f.entries.last_mut().unwrap().description = desc.into();
    }
    let (lib, catalog) = f.finish();
    let guide = |title: &str| {
        &catalog.guides[lib
            .entries
            .iter()
            .position(|e| e.entry.title == title)
            .unwrap()]
    };
    let town = Here::new("Town", "Enter", "", vec![]).unwrap();
    let canyon = Here::new("Canyon", "Enter", "", vec![]).unwrap();
    assert_eq!(guide("Farm").fit(&town), Some(Fit::Indirect));
    assert_eq!(guide("Farm").fit(&canyon), Some(Fit::Map));
    assert_eq!(guide("Unverified").maps, ["canyon", "town"]);
    for title in ["Untitled", "Plain", "Template"] {
        assert!(guide(title).description.is_empty());
    }
}

#[test]
fn editions_rank_within_one_goal_and_choose_only_confirmed_authors() {
    let mut f = Fixture::new();
    f.add(
        "Ice Blade",
        "First/blade.gbot",
        "Author",
        &rooms(&[("ice", "r2", "")]),
    );
    f.add(
        "Ice Blade v2.0",
        "Next/blade.gbot",
        "Nova",
        &rooms(&[("ice", "r3", "")]),
    );
    f.add("Ice Blade", "Skua/blade.cs", "", r#"public class Blade { public void ScriptMain(IScriptInterface Bot) { Core.Join("ice"); } }"#);
    f.add(
        "Ice Blade II",
        "First/other.gbot",
        "Unknown",
        &rooms(&[("ice", "Enter", "")]),
    );
    let (lib, catalog) = f.finish();
    assert_eq!(
        catalog
            .creators
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["Nova"]
    );
    assert_eq!(catalog.sources.len(), 3);
    let mut state = ScriptsState::new_empty();
    let primary = |s: &ScriptsState| {
        let groups = all(&lib, &catalog, s);
        assert_eq!(groups.len(), 2);
        let group = groups.iter().find(|g| g.versions.len() == 3).unwrap();
        catalog.guides[group.versions[0]].source()
    };
    assert_eq!(primary(&state), "Skua");
    state.preferred_creators.insert("Nova".into());
    assert_eq!(primary(&state), "Next");
    state.preferred_creators.clear();
    state.preferred_sources.insert("First".into());
    assert_eq!(primary(&state), "First");
    let prefs = f.dir.join("prefs.json");
    state.save(&prefs).unwrap();
    let restored = ScriptsState::load(&prefs).unwrap();
    assert_eq!(primary(&restored), "First");
    assert!(restored.approved_hashes.is_empty() && restored.trade_hashes.is_empty());
    let filter = Browse {
        creator: Some("Nova".into()),
        ..Default::default()
    };
    let groups = catalog.groups(&lib, &(0..4).collect::<Vec<_>>(), &filter, &state);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].versions.len(), 1);
    let mut by_source = filter;
    by_source.source = Some("First".into());
    assert!(
        catalog
            .groups(&lib, &[0, 1, 2, 3], &by_source, &state)
            .is_empty()
    );
}

#[test]
fn multiple_goals_share_the_same_entry_and_sagas_need_scope_evidence() {
    let mut f = Fixture::new();
    let raw = rooms(&[("here", "Enter", "")]);
    f.add("Frostvale All Stories", "A/Story/00.gbot", "", &raw);
    f.add("Alpine Story", "A/Story/03.gbot", "", &raw);
    f.entries.last_mut().unwrap().keywords =
        vec!["saga".into(), "dailies".into(), "xp".into(), "gold".into()];
    f.add("Complete Chaos Saga Story", "A/Story/Chaos.gbot", "", &raw);
    f.add(
        "Seven Deadly Dragons Saga Drops",
        "A/Other/Drops.gbot",
        "",
        &raw,
    );
    let (lib, catalog) = f.finish();
    let state = ScriptsState::new_empty();
    let ids = |goal, story| {
        catalog
            .groups(
                &lib,
                &[0, 1, 2, 3],
                &Browse {
                    goal,
                    story,
                    ..Default::default()
                },
                &state,
            )
            .into_iter()
            .map(|g| lib.entries[g.versions[0]].entry.id.as_str())
            .collect::<BTreeSet<_>>()
    };
    let alpine = BTreeSet::from(["A/Story/03.gbot"]);
    assert_eq!(
        ids(Goal::Storylines, Some(Story::Saga)),
        BTreeSet::from(["A/Story/00.gbot", "A/Story/Chaos.gbot"])
    );
    assert_eq!(ids(Goal::Storylines, Some(Story::Chapter)), alpine);
    // The title says what it is, so its header words do not file it under Gold as well.
    for goal in [Goal::Gold, Goal::Xp, Goal::Dailies] {
        assert!(ids(goal, None).is_empty());
    }
    assert_eq!(ids(Goal::Items, None), BTreeSet::from(["A/Other/Drops.gbot"]));
}

#[test]
fn named_sagas_and_full_arc_entrypoints_stay_distinct_from_parts_and_extras() {
    let mut f = Fixture::new();
    let raw = rooms(&[("here", "Enter", "")]);
    for (title, path, description) in [
        (
            "Frostvale (All)",
            "A/Seasonal/Frostvale/Story/00DoAll.gbot",
            "This script completes the full Frostvale saga.",
        ),
        (
            "Frostvale All Stories",
            "B/Frostvale.gbot",
            "Finishes the entire Frostvale storylines.",
        ),
        (
            "Age Of Ruin (All)",
            "A/Age.gbot",
            "This script completes the full Age Of Ruin saga.",
        ),
        (
            "Dragons Of Yokai",
            "A/Story/DragonsOfYokai/00DoAll.gbot",
            "",
        ),
        (
            "Complete Doomwood Story",
            "A/Story/Doomwood/0CompleteDoomwood.gbot",
            "",
        ),
        (
            "Complete Doomwood Part 2",
            "A/Story/Doomwood/Part2/0CompletePart2.gbot",
            "",
        ),
        (
            "Chaos Saga Extra",
            "A/Story/Chaos/15Extra.gbot",
            "This will finish the Chaos Saga Extra quest.",
        ),
        (
            "Alpine Story",
            "A/Seasonal/Frostvale/Story/03.gbot",
            "Complete the entire Frostvale saga first.",
        ),
        (
            "Frostvale (All) Hard Mode",
            "A/Story/Hard.gbot",
            "Completes the entire Frostvale storyline.",
        ),
    ] {
        f.add(title, path, "", &raw);
        f.entries.last_mut().unwrap().description = description.into();
    }
    let (lib, catalog) = f.finish();
    let story = |name: &str| {
        catalog.guides[lib
            .entries
            .iter()
            .position(|e| e.entry.title == name)
            .unwrap()]
        .story
    };
    for title in [
        "Frostvale (All)",
        "Frostvale All Stories",
        "Age Of Ruin (All)",
        "Dragons Of Yokai",
        "Complete Doomwood Story",
        "Frostvale (All) Hard Mode",
    ] {
        assert_eq!(story(title), Some(Story::Saga), "{title}");
    }
    for title in [
        "Complete Doomwood Part 2",
        "Chaos Saga Extra",
        "Alpine Story",
    ] {
        assert_eq!(story(title), Some(Story::Chapter), "{title}");
    }
    let versions = all(&lib, &catalog, &ScriptsState::new_empty());
    assert_eq!(versions.len(), 8);
    let pair = versions
        .iter()
        .find(|group| group.versions.len() == 2)
        .unwrap();
    assert!(pair.versions.iter().all(|&i| matches!(
        lib.entries[i].entry.title.as_str(),
        "Frostvale (All)" | "Frostvale All Stories"
    )));
}

#[test]
fn compile_issue_demotes_only_matching_source_and_includes_without_changing_approvals() {
    use super::checks::CompileIssues;
    use crate::script_library::skua;
    let mut f = Fixture::new();
    let main = "//cs_include Scripts/CoreBots.cs\npublic class Mine { public void ScriptMain(IScriptInterface Bot) { Core.Join(\"forest\"); } }";
    f.add("Blade", "Skua/Blade.cs", "", main);
    f.add("Core", "Skua/CoreBots.cs", "", "public class CoreBots {}");
    f.add(
        "Blade",
        "Other/Blade.gbot",
        "Nova",
        &rooms(&[("forest", "r1", "")]),
    );
    let (lib, mut catalog) = f.finish();
    let state = ScriptsState::new_empty();
    let pick = |cat: &Catalog| {
        all(&lib, cat, &state)
            .into_iter()
            .find(|g| g.versions.len() == 2)
            .unwrap()
            .versions[0]
    };
    let skua = pick(&catalog);
    assert_eq!(catalog.guides[skua].source(), "Skua");
    catalog.set_skua_available(&lib, false);
    assert_eq!(catalog.guides[pick(&catalog)].source(), "Other");
    catalog.set_skua_available(&lib, true);
    assert_eq!(pick(&catalog), skua);
    let checked = skua::cs_approval(&f.dir.join("Skua/Blade.cs"), &f.dir).unwrap();
    assert_eq!(checked.includes.len(), 1);
    let mut issues = CompileIssues::default();
    issues.record(&checked);
    issues.annotate(&lib, &mut catalog.guides);
    assert_eq!(catalog.guides[pick(&catalog)].source(), "Other");
    assert!(!catalog.guides[skua].recommendable());
    assert!(state.needs_preview(&checked.key));
    fs::write(f.dir.join("Skua/CoreBots.cs"), "public class CoreBots { }").unwrap();
    let mut edited = Catalog::build(&lib);
    issues.annotate(&lib, &mut edited.guides);
    assert!(
        edited.guides[skua].warning.is_none(),
        "an include changed so the old diagnostic is stale"
    );
}

#[test]
fn chain_suggestions_require_a_valid_route_and_separate_tokens_from_rewards() {
    use crate::script_library::chain::{ChainStep, QuestChain};
    let mut f = Fixture::new();
    let mut chain = QuestChain::new("Hunt");
    let mut step = ChainStep::new(15, "forest");
    step.monsters.push("Wolf".into());
    step.item = "Quest token".into();
    step.temp = true;
    step.reward = 42;
    chain.steps.push(step);
    f.add("Hunt", "Mine/Hunt.bqchain", "", &chain.to_json());
    chain.steps[0] = ChainStep::new(0, "forest");
    f.add("Empty", "Mine/Empty.bqchain", "", &chain.to_json());
    let (lib, catalog) = f.finish();
    let guide = |title: &str| {
        &catalog.guides[lib
            .entries
            .iter()
            .position(|e| e.entry.title == title)
            .unwrap()]
    };
    assert_eq!(guide("Hunt").rewards, ["Reward item #42"]);
    assert_eq!(guide("Hunt").maps, ["forest"]);
    assert!(!guide("Empty").recommendable());
    assert!(guide("Empty").warning.is_some());
    let state = ScriptsState::new_empty();
    let groups = all(&lib, &catalog, &state);
    let here = Here::new("forest", "r3", "", vec!["Wolf".into()]).unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(catalog.nearby(&lib, &groups, &here, &state).len(), 1);
}

#[test]
fn invalid_files_are_browsable_but_never_suggested_and_templates_are_left_out() {
    let mut f = Fixture::new();
    let template = r#"public class Example { public void ScriptMain(IScriptInterface Bot) { Core.Join("snowglobe"); } }"#;
    f.add("Unfinished", "A/Templates/x.cs", "Nova", template);
    f.add("Broken", "A/missing.gbot", "", "This is not a bot file");
    f.add(
        "Changed",
        "A/c.gbot",
        "",
        &rooms(&[("snowglobe", "Enter", "")]),
    );
    fs::write(f.dir.join("A/c.gbot"), "different").unwrap();
    let (lib, catalog) = f.finish();
    let state = ScriptsState::new_empty();
    let groups = all(&lib, &catalog, &state);
    assert_eq!(groups.len(), 2, "the template is for script writers");
    assert!(!catalog.guides.iter().any(Guide::recommendable));
    assert_eq!(
        catalog
            .guides
            .iter()
            .filter(|g| g.warning.is_some())
            .count(),
        2
    );
    let here = Here::new("snowglobe", "Enter", "Spawn", vec![]).unwrap();
    assert!(catalog.nearby(&lib, &groups, &here, &state).is_empty());
}

#[test]
fn links_only_called_helpers_in_the_same_collection_and_ignores_changed_files() {
    let mut f = Fixture::new();
    let main = r#"//cs_include Scripts/Story/CoreFrostvale.cs
        public class Alpine {
            private static CoreFrostvale Frost { get => _Frost ??= new CoreFrostvale(); }
            public void ScriptMain(IScriptInterface Bot) { Core.SetOptions(); Frost.Alpine(); }
        }"#;
    let helper = r#"public class CoreFrostvale {
        public void Alpine() {
            // Story.KillQuest(1,"red","Bat");
            Story.MapItemQuest(1508, "alpine", 758);
            Story.KillQuest(1509, "alpine", "Glacier Mole");
        }
        public void Later() { Core.Join("elsewhere"); }
    }"#;
    f.add("Alpine Story", "A/Story/03.cs", "", main);
    f.add("Frost", "A/Story/CoreFrostvale.cs", "", helper);
    f.add("No helper", "B/03.cs", "", main);
    let (lib, catalog) = f.finish();
    let get = |id: &str| lib.entries.iter().position(|e| e.entry.id == id).unwrap();
    let alpine = get("A/Story/03.cs");
    assert_eq!(catalog.guides[alpine].maps, ["alpine"]);
    assert!(catalog.guides[get("A/Story/CoreFrostvale.cs")].helper);
    assert!(catalog.guides[get("B/03.cs")].maps.is_empty());
    let here = Here::new("alpine", "r4", "", vec!["Glacier Mole".into()]).unwrap();
    assert_eq!(
        catalog.guides[alpine].fit(&here),
        Some(Fit::Monster("Glacier Mole".into()))
    );
    fs::write(
        f.dir.join("A/Story/CoreFrostvale.cs"),
        format!("{helper}\n"),
    )
    .unwrap();
    assert!(f.finish().1.guides[alpine].maps.is_empty());
}

/// A C# file with this ScriptMain body.
fn cs(body: &str) -> String {
    format!("public class X {{ public CoreBots Core => CoreBots.Instance; public void ScriptMain(IScriptInterface Bot) {body} public void Go() {{ Core.Join(\"yulgar\"); }} }}")
}

#[test]
fn files_that_do_nothing_alone_are_hidden_by_content_and_still_included() {
    let mut f = Fixture::new();
    let hidden = [
        ("A/CoreFarms.cs", cs("{ Core.RunCore(); }")),
        ("A/CoreBots.cs", cs("{ RunCore(); }")),
        ("A/Lower.cs", cs("{\n  // Core.Join(\"alpine\");\n  Core . RunCore ( ) ;\n}")),
        ("A/Arrow.cs", cs("=> Core.RunCore();")),
        ("A/Empty.cs", cs("{ /* nothing */ }")),
        ("A/NoMain.cs", "public class Y { public void Go() { } }".to_owned()),
        ("A/Templates/Story.cs", cs("{ Go(); }")),
        ("A/Tools/ForDevelopers/Cleaner.cs", cs("{ Go(); }")),
    ];
    let shown = [
        // A Core name with work to do is a script like any other.
        ("A/CoreThatRuns.cs", cs("{ Core.SetOptions(); Go(); }")),
        ("A/RunsMore.cs", cs("{ Core.RunCore(); Go(); }")),
        ("A/Tools/Other.cs", cs("{ Go(); }")),
    ];
    for (path, raw) in hidden.iter().chain(&shown) {
        f.add(path.rsplit('/').next().unwrap(), path, "", raw);
    }
    // The owner's own bot in a folder with the same name is not a developer file.
    f.add("Mine", "A/Templates/mine.gbot", "", &rooms(&[("alpine", "r2", "Wolf")]));
    let state = ScriptsState::new_empty();
    let (mut lib, _) = f.finish();
    let before: Vec<_> = lib.entries.iter().map(|e| (e.entry.id.clone(), e.entry.sha256.clone())).collect();
    let catalog = Catalog::attach(&mut lib);
    let listed = |lib: &Library, query: &str, goal: Goal| -> BTreeSet<String> {
        let found = lib.filter_indices(&Filter { query: query.into(), ..Filter::default() }, &BTreeSet::new());
        catalog
            .groups(lib, &found, &Browse { goal, ..Browse::default() }, &state)
            .into_iter()
            .flat_map(|g| g.versions)
            .map(|i| lib.entries[i].entry.id.clone())
            .collect()
    };
    let want: BTreeSet<String> = shown.iter().map(|(p, _)| p.to_string()).chain(["A/Templates/mine.gbot".into()]).collect();
    assert_eq!(listed(&lib, "", Goal::All), want);
    for goal in Goal::ALL {
        assert!(listed(&lib, "", goal).is_subset(&want), "{goal:?}");
    }
    assert!(listed(&lib, "CoreFarms", Goal::All).is_empty(), "search must not bring one back");
    // Still in the library with the same hash, so includes and approvals are unchanged.
    let after: Vec<_> = lib.entries.iter().map(|e| (e.entry.id.clone(), e.entry.sha256.clone())).collect();
    assert_eq!(before, after);
}

/// A script over a reading limit is listed with a warning, never hidden as if it were shared code.
#[test]
fn a_script_too_large_to_read_is_listed_with_a_warning() {
    let filler = ";".repeat(500_001);
    let mut f = Fixture::new();
    f.add("Large", "A/Large.cs", "", &format!("{}{filler}", cs("{ Go(); }")));
    f.add("LargeKit", "A/LargeKit.cs", "", &format!("public class Y {{ public void Go() {{ }} }}{filler}"));
    let (mut lib, _) = f.finish();
    let catalog = Catalog::attach(&mut lib);
    let shown: Vec<_> = all(&lib, &catalog, &ScriptsState::new_empty()).into_iter().flat_map(|g| g.versions).collect();
    let at = lib.entries.iter().position(|e| e.entry.id == "A/Large.cs").unwrap();
    assert_eq!(shown, [at], "a file with no starting point is still shared code");
    assert!(catalog.guides[at].warning.is_some_and(|w| w.contains("too large")));
}

/// Real files from the community library, with the header words that misled a simpler rule.
#[test]
fn entries_are_filed_by_what_they_are_for() {
    use Goal::*;
    let go = cs("{ Go(); }");
    let hunt = |map: &str| rooms(&[(map, "r2", "Wolf")]);
    let quest = {
        let mut c = BotConfig::default();
        c.commands.push(BotCommand::AcceptQuest { quest_id: 7551 });
        c.to_gbot_json().unwrap()
    };
    // The type is written out once, where it is used; an alias would only move it.
    #[allow(clippy::type_complexity)]
    let rows: Vec<(&str, &str, &str, Vec<Goal>, Option<ItemKind>)> = vec![
        ("Farm/Leveling.cs", "Leveling [1-100]", "level, xp, farm", vec![Xp], None),
        ("Other/FreeBoosts/XPBoost.cs", "XPBoost", "", vec![Xp], None),
        ("Other/FreeBoosts/RepBoost.cs", "RepBoost", "", vec![Reputation], None),
        ("Farm/GoldFarm.cs", "Gold Farm", "gold, honor hall", vec![Gold], None),
        ("Farm/SevenCirclesWarXP+Gold.cs", "Seven Circles War", "", vec![Xp, Gold], None),
        ("Army/Farm/ArmyPrismatas.cs", "Army Prismatas", "army, gold", vec![Ultras, Gold], None),
        // A shop that sells something golden is not a gold farm.
        ("Other/MergeShops/VinarasOddMerge.cs", "Vinaras Odd Merge", "gold, pet, story", vec![Items], Some(ItemKind::Merge)),
        ("Seasonal/MayThe4th/GL24KsLootMerge.cs", "GL24Ks Loot Merge", "gold", vec![Items, Seasonal], Some(ItemKind::Merge)),
        ("Good/GearOfAwe/CapeOfAwe.cs", "Cape of Awe", "experience, reputation, class, gold", vec![Items], Some(ItemKind::Gear)),
        ("Nation/Various/LeeryExchange(gold).cs", "Leery Exchange", "", vec![Items], Some(ItemKind::Other)),
        ("Nation/Materials/TaintedGem.cs", "Tainted Gem", "", vec![Items], Some(ItemKind::Materials)),
        ("Other/Badges/TableFlipper.cs", "Table Flipper", "", vec![Items], Some(ItemKind::Badges)),
        // The Assistant is a quest, not a follower.
        ("Nation/TheAssistant.cs", "The Assistant", "", vec![Items], Some(ItemKind::Other)),
        ("Other/Classes/REP-based/BloodSorceress.cs", "Blood Sorceress", "", vec![Classes], None),
        ("Farm/REP/PetTamerREP.cs", "Pet Tamer REP", "", vec![Reputation], None),
        ("Story/Crulonwed.cs", "crulonwedding", "weekly, story", vec![Storylines], None),
        ("Dailies/ShadowShroud.cs", "Shadow Shroud", "", vec![Dailies], None),
        ("Ultrasv2/UltraDailies.cs", "Ultra Dailies", "", vec![Ultras, Dailies], None),
        ("Tools/RankUpAllClasses.cs", "Rank Up All Classes", "", vec![Classes], None),
        ("Tools/Butlerv3.cs", "Butler", "", vec![Helpers], None),
    ];
    let mut f = Fixture::new();
    for (path, title, tags, _, _) in &rows {
        f.add(title, &format!("A/{path}"), "", &go);
        f.entries.last_mut().unwrap().keywords = tags.split(", ").filter(|t| !t.is_empty()).map(str::to_owned).collect();
    }
    // Bots carry no folders worth reading: the name, then the steps.
    let bots = [
        ("Weeb_EXP_Bot.gbot", hunt("lair"), vec![Xp]),
        ("Kaos_Aggro_ManaRegen.gbot", hunt("icestormarena"), vec![Xp]),
        ("Arts_VampireREP_Bot.gbot", hunt("safiria"), vec![Reputation]),
        ("Ganku_Blood_Sorceress_[GrimLite].gbot", hunt("lair"), vec![Classes]),
        ("Kaos_TKFollower_[Pro].gbot", hunt("lair"), vec![Helpers]),
        ("Weeb_Youthanize.gbot", quest, vec![Quests]),
        ("kill.gbot", hunt("lair"), vec![Other]),
        ("My scripts/mine.bqchain", serde_json::json!({
            "format": crate::script_library::chain::CHAIN_FORMAT, "version": 1, "name": "Mine",
            "farm": {"steps": [{"map": "lair", "monsters": ["Dragon"]}]}
        }).to_string(), vec![Xp]),
    ];
    for (path, raw, _) in &bots {
        f.add(path.rsplit(['/', '.']).nth(1).unwrap(), &format!("B/{path}"), "", raw);
    }
    let (lib, catalog) = f.finish();
    let set = |goals: &[Goal]| goals.iter().copied().collect::<HashSet<_>>();
    let guide = |path: String| {
        &catalog.guides[lib.entries.iter().position(|e| e.entry.id == path).unwrap()]
    };
    for (path, _, _, goals, item) in &rows {
        let g = guide(format!("A/{path}"));
        assert_eq!((set(&g.goals), g.item), (set(goals), *item), "{path}");
    }
    for (path, _, goals) in &bots {
        assert_eq!(set(&guide(format!("B/{path}")).goals), set(goals), "{path} {:?}", guide(format!("B/{path}")).warning);
    }
    // Nothing is lost: every entry shows under at least one goal.
    let seen = |browse: Browse| -> BTreeSet<usize> {
        let found = lib.filter_indices(&Filter::default(), &BTreeSet::new());
        catalog.groups(&lib, &found, &browse, &ScriptsState::new_empty()).into_iter().flat_map(|g| g.versions).collect()
    };
    let every: BTreeSet<usize> = Goal::ALL.into_iter().filter(|g| *g != All)
        .flat_map(|goal| seen(Browse { goal, ..Browse::default() })).collect();
    assert_eq!(every, seen(Browse::default()));
    let both = seen(Browse { goal: Storylines, also: Some(Quests), ..Browse::default() });
    assert_eq!(both.len(), 2);
    // One purpose first, then the ones that touch several.
    let found = lib.filter_indices(&Filter::default(), &BTreeSet::new());
    let mut gold = catalog.groups(&lib, &found, &Browse { goal: Gold, ..Browse::default() }, &ScriptsState::new_empty());
    catalog.best_first(&mut gold, &Standings::default());
    assert_eq!(lib.entries[gold[0].versions[0]].entry.title, "Gold Farm");
    let counts: Vec<_> = gold.iter().map(|g| catalog.guides[g.versions[0]].goals.len()).collect();
    assert!(counts.is_sorted() && counts.len() == 3, "{counts:?}");
}

/// Made-up ratings and runs only.
#[test]
fn what_worked_or_was_updated_comes_first_and_trouble_comes_last() {
    use crate::engine::run_record::RunRecord;
    let day = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
    let mut f = Fixture::new();
    let go = cs("{ Go(); }");
    for name in ["Aa", "Bb", "Cc", "Dd", "Ee", "Ff", "Gg"] {
        f.add(&format!("{name} Rep"), &format!("A/Farm/REP/{name}.cs"), "", &format!("{go} // {name}"));
    }
    // The same file name twice, told apart only by what was approved.
    f.add("Twin One Rep", "A/Farm/REP/Twin.cs", "", &format!("{go} // 1"));
    f.add("Twin Two Rep", "B/Farm/REP/Twin.cs", "", &format!("{go} // 2"));
    let (lib, catalog) = f.finish();
    let at = |id: &str| lib.entries.iter().position(|e| e.entry.id == id).unwrap();
    let file = f.dir.join("ratings.json");
    fs::write(&file, r#"[
        {"path":"A/Farm/REP/Bb.cs","edits":3,"last":"2026-11-20","praise":0,"problems":0,"mentions":1},
        {"path":"A/Farm/REP/Cc.cs","last":"2026-02-01"},
        {"path":"A/Farm/REP/Dd.cs","last":"2026-12-01","problems":2},
        {"path":"A/Farm/REP/Ee.cs","last":"2024-12-01"},
        {"path":"A/Farm/REP/Ff.cs","last":"2026-12-01"},
        {"path":"A/Farm/REP/Gone.cs","last":"2026-12-01"},
        {"path":7}, "junk"
    ]"#).unwrap();
    let ratings = load_ratings(&file);
    assert_eq!(ratings.len(), 6);
    let run = |name: &str, outcome: &str, approval: Option<&str>| -> RunRecord {
        serde_json::from_value(serde_json::json!({
            "version": 1, "run_id": "1-1", "origin": "owner", "name": name, "kind": "skua_cs",
            "approval": approval, "started_at": "", "ended_at": "", "duration_s": 1,
            "outcome": outcome, "reason": "",
            "totals": {"kills":0,"drops":0,"deaths":0,"relogs":0,"recoveries":0,"goal_have":null,"goal_need":null}
        })).unwrap()
    };
    let twin = &lib.entries[at("B/Farm/REP/Twin.cs")].entry.sha256[..12];
    // Newest first. A stop by the owner says nothing, so Gg's finish counts.
    let runs = [
        run("Gg.cs", "stopped_by_owner", None),
        run("Gg.cs", "finished", None),
        run("Ff.cs", "error", None),
        run("Ff.cs", "finished", None),
        run("Twin.cs", "finished", None),
        run("Twin.cs", "finished", Some(twin)),
    ];
    assert_eq!(entry_of_run(&lib, &runs[5]), Some(at("B/Farm/REP/Twin.cs")));
    assert_eq!(entry_of_run(&lib, &runs[4]), None, "two files share the name");
    assert_eq!(entry_of_run(&lib, &runs[0]), Some(at("A/Farm/REP/Gg.cs")));
    let state = ScriptsState::new_empty();
    let order = |standings: &Standings| {
        let found = lib.filter_indices(&Filter::default(), &state.favorites);
        let mut groups = catalog.groups(&lib, &found, &Browse { goal: Goal::Reputation, ..Browse::default() }, &state);
        catalog.best_first(&mut groups, standings);
        let names: Vec<_> = groups.iter().map(|g| lib.entries[g.versions[0]].entry.title.clone()).collect();
        (names, catalog.recommended(&groups, standings))
    };
    let standings = Standings::new(&lib, &ratings, &runs, day("2026-12-21"));
    let (names, first) = order(&standings);
    assert_eq!(names, ["Gg Rep", "Twin Two Rep", "Bb Rep", "Cc Rep", "Aa Rep", "Ee Rep", "Twin One Rep", "Dd Rep", "Ff Rep"]);
    assert_eq!(first, Some(at("A/Farm/REP/Gg.cs")));
    for (id, reason) in [
        ("Gg", Some("Worked here")),
        ("Bb", Some("Updated Nov 2026")),
        ("Cc", Some("Updated Feb 2026")),
        ("Ee", None),
        ("Dd", Some("Players reported problems")),
        ("Ff", Some("Failed last time here")),
    ] {
        assert_eq!(standings.of(at(&format!("A/Farm/REP/{id}.cs"))).reason().as_deref(), reason, "{id}");
    }
    // Without the file the order stays as it is, and nothing is put forward.
    let plain = Standings::new(&lib, &load_ratings(&f.dir.join("none.json")), &[], day("2026-12-21"));
    let (names, first) = order(&plain);
    assert!(names.is_sorted() && first.is_none(), "{names:?}");
}

#[test]
fn every_entry_has_a_plain_title_and_one_line_and_its_file_name_still_finds_it() {
    let mut f = Fixture::new();
    let go = cs("{ Go(); }");
    f.add("null", "A/Farm/0ArchMage.cs", "", &go);
    f.add("Void Highlord Class", "A/VHL.cs", "", &go);
    f.add("Arts VampireREP Bot", "B/Arts VampireREP Bot.gbot", "", &rooms(&[("safiria", "r2", "Vampire"), ("safiria", "r3", "Bat")]));
    f.add("Kaos GrimLiteRev", "B/Kaos_GameHavenV2_GrimLiteRev.gbot", "", "{}");
    f.entries[1].description = "Gets the class. It takes weeks.".into();
    f.entries[0].description = "null".into();
    f.entries[2].description = "Description (Write in RTF)".into();
    f.entries[3].title = "Kaos GameHavenV2 GrimLiteRev".into();
    let (mut lib, _) = f.finish();
    let catalog = Catalog::attach(&mut lib);
    let row = |id: &str| {
        let i = lib.entries.iter().position(|e| e.entry.id == id).unwrap();
        (catalog.guides[i].title.as_str(), catalog.guides[i].what.as_str())
    };
    assert_eq!(row("A/Farm/0ArchMage.cs"), ("Arch Mage", "Runs in yulgar."));
    assert_eq!(row("A/VHL.cs"), ("Void Highlord Class", "Gets the class."));
    assert_eq!(row("B/Arts VampireREP Bot.gbot"), ("Arts Vampire REP Bot", "Fights Bat and Vampire in safiria."));
    assert_eq!(row("B/Kaos_GameHavenV2_GrimLiteRev.gbot").0, "Kaos Game Haven V2");
    for (query, id) in [
        ("0ArchMage.cs", "A/Farm/0ArchMage.cs"),
        ("arch mage", "A/Farm/0ArchMage.cs"),
        ("vhl.cs", "A/VHL.cs"),
        ("vampire rep", "B/Arts VampireREP Bot.gbot"),
    ] {
        let found = lib.filter_indices(&Filter { query: query.into(), ..Filter::default() }, &BTreeSet::new());
        assert!(found.iter().any(|i| lib.entries[*i].entry.id == id), "{query} did not find {id}");
    }
    assert!(catalog.guides.iter().all(|g| !g.title.is_empty() && !g.what.contains('\n')));
}

#[test]
fn titles_from_files_and_empty_fallbacks_are_plain_and_bounded() {
    let mut e: IndexEntry = serde_json::from_value(serde_json::json!({
        "id":"a", "title":"null", "format":"gbot", "path":"a.gbot", "sha256":""
    }))
    .unwrap();
    e.original_path = format!("Farm\u{202e}{}.gbot", "a".repeat(200));
    let shown = plain::title(&e);
    assert!(!shown.contains('\u{202e}'));
    assert_eq!(shown.chars().count(), 150);
    e.original_path = "\u{200b}\u{202e}.gbot".into();
    assert_eq!(plain::title(&e), "Untitled");
}

#[test]
fn monster_summary_counts_case_variants_once_in_display_order() {
    let mut guide = Guide::default();
    for name in ["wolf", "Bat", "Wolf", "bat", "rat", "Rat", "Toad"] {
        guide.stops.insert(Stop::new("farm", "", name).unwrap());
    }
    let e: IndexEntry = serde_json::from_value(serde_json::json!({
        "id":"a", "title":"a", "format":"gbot", "path":"a.gbot", "sha256":""
    }))
    .unwrap();
    assert_eq!(plain::what(&guide, &e), "Fights Bat, Rat and 2 more.");
}

#[test]
fn file_names_split_into_words() {
    for (name, want) in [
        ("VoidHighlordV2(Farm)", "Void Highlord V2 (Farm)"),
        ("1BookOfMagus", "1 Book Of Magus"),
        ("VHLQuest", "VHL Quest"),
        ("Dreadrock LTs", "Dreadrock LTs"),
        ("J6Saga", "J6 Saga"),
        ("Tier4_Relic", "Tier 4 Relic"),
        ("Fight 3x", "Fight 3x"),
    ] {
        assert_eq!(super::plain::split_words(name), want);
    }
}

#[test]
#[ignore = "read the installed catalog, no scripts run"]
fn discovery_installed_catalog() {
    let root = PathBuf::from(std::env::var_os("BQ_REAL_LIBRARY").unwrap());
    let bundled = std::env::var_os("BQ_REAL_APP")
        .map(|app| PathBuf::from(app).join("Contents/Resources/bots"));
    let lib = Library::read_only_from(&root, bundled.as_deref()).unwrap();
    let start = std::time::Instant::now();
    let catalog = Catalog::build(&lib);
    if std::env::var_os("BQ_SHOW_TITLES").is_some() {
        let hidden = catalog.guides.iter().filter(|g| g.hidden());
        println!("{} hidden, {} by content", hidden.clone().count(), hidden.filter(|g| g.helper).count());
        println!("{} have no line", catalog.guides.iter().filter(|g| g.what.is_empty()).count());
        for (g, e) in catalog.guides.iter().zip(&lib.entries).filter(|(g, _)| !g.hidden()).step_by(23) {
            println!("{} | {} | {}", g.title, g.what, e.entry.original_path);
        }
    }
    if std::env::var_os("BQ_SHOW_TAGS").is_some() {
        for (g, e) in catalog.guides.iter().zip(&lib.entries).filter(|(g, _)| !g.hidden()) {
            println!("TAG {}\t{:?}\t{:?}", e.entry.path, g.goals, g.item);
        }
    }
    let known = |g: &&Guide| !g.maps.is_empty();
    let skua = catalog
        .guides
        .iter()
        .enumerate()
        .filter(|(i, _)| lib.entries[*i].entry.format == ScriptFormat::SkuaCs);
    let linked = skua
        .clone()
        .filter(|(i, g)| {
            lib.facts(*i).is_some_and(|f| f.facts.maps.is_empty()) && !g.maps.is_empty()
        })
        .count();
    let groups = all(&lib, &catalog, &ScriptsState::new_empty());
    if let Some(report) = std::env::var_os("BQ_SWEEP_REPORT") {
        let sweep: serde_json::Value = serde_json::from_slice(&fs::read(report).unwrap()).unwrap();
        let mut bad = 0;
        for row in sweep["results"].as_array().unwrap() {
            if row["scriptMain"] != true || row["compiles"] != false {
                continue;
            }
            let path = row["file"].as_str().unwrap();
            let entry = lib
                .entries
                .iter()
                .position(|e| e.entry.original_path == path)
                .unwrap();
            let guide = &catalog.guides[entry];
            assert!(!guide.recommendable(), "{path} was recommended");
            assert!(
                guide.warning.is_some_and(|s| s.contains("compile check")),
                "{path} lacks a compiler warning"
            );
            assert!(groups.iter().any(|group| group.versions.contains(&entry)));
            bad += 1;
        }
        println!(
            "All {bad} compile failures are still browsable, marked and excluded from recommendations"
        );
    }
    println!(
        "{} files, {} mapped, {} Skua mapped, {} previously mapless, {} creators, {} collections, {} version groups in {:?}",
        lib.entries.len(),
        catalog.guides.iter().filter(known).count(),
        skua.map(|(_, g)| g).filter(known).count(),
        linked,
        catalog.creators.len(),
        catalog.sources.len(),
        groups.iter().filter(|g| g.versions.len() > 1).count(),
        start.elapsed()
    );
    for goal in Goal::ALL {
        println!(
            "{} {}",
            goal.label(),
            catalog
                .guides
                .iter()
                .filter(|g| Browse {
                    goal,
                    ..Default::default()
                }
                .matches(g))
                .count()
        );
    }
    let i = lib
        .entries
        .iter()
        .position(|e| e.entry.title == "Alpine Story")
        .unwrap();
    assert!(catalog.guides[i].recommendable());
    println!(
        "Alpine {:?}, directly {:?}",
        catalog.guides[i].maps, catalog.guides[i].destinations
    );
    let ice_cave = Here::new("icecave", "Enter", "", vec!["Frosty".into()]).unwrap();
    assert_eq!(catalog.guides[i].fit(&ice_cave), Some(Fit::Visits));
    assert!(catalog.guides[i].quests.contains(&1509));
    assert!(catalog.guides[i].destinations.contains("alpine"));
    assert!(catalog.guides[i].maps.contains(&"alpine".to_owned()));
    let legion = lib
        .entries
        .iter()
        .position(|e| {
            e.entry
                .original_path
                .ends_with("LegionMaterials/DagePvP.cs")
        })
        .unwrap();
    let route = &catalog.guides[legion];
    assert_eq!(
        route.fit(&Here::new("battleon", "Enter", "", vec![]).unwrap()),
        Some(Fit::Indirect)
    );
    assert_eq!(
        route.fit(&Here::new("dagepvp", "Enter", "", vec![]).unwrap()),
        Some(Fit::Map)
    );
    for g in &catalog.guides {
        assert!(!g.description.starts_with("Description (Write in"));
        assert!(!g.description.starts_with("Description (in Rich Text"));
    }
    assert!(linked > 0);
}
