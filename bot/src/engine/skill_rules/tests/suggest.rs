//! The suggestion for the worn class: matching, ranking, the owner file, picking, and which
//! classes fill in on their own. Every class, rule and file here is made up.

use super::*;
use crate::engine::skill_rules::setups;
use crate::engine::skill_rules::suggest::*;
use crate::engine::smart_combat::{
    ConditionKind, MAX_SKILL_IDX, RotationMode, SmartClassProfile, SmartCombatStore, SmartRule,
    default_class_profiles, find_matching_profile, is_unchanged_preset,
};
use std::path::PathBuf;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bq-suggest-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn mine(name: &str) -> SmartClassProfile {
    SmartClassProfile {
        name: name.into(),
        rules: vec![SmartRule {
            skill_idx: 2,
            ..Default::default()
        }],
        ..Default::default()
    }
}

/// One owner-file entry whose only rule uses `slot`, so a test can tell entries apart.
fn entry(class: &str, slot: usize, extra: &str) -> String {
    format!(r#"{{"class":"{class}","rules":[{{"skill_idx":{slot}}}]{extra}}}"#)
}

fn owner(entries: &[String]) -> OwnerSetups {
    let o = OwnerSetups::parse(&format!(r#"{{"version":1,"setups":[{}]}}"#, entries.join(",")));
    assert_eq!(o.problems, Vec::<String>::new());
    o
}

fn used(s: &Suggestion) -> (Origin, usize) {
    match s {
        Suggestion::Use { setup, .. } => (setup.origin, setup.profile.rules[0].skill_idx),
        other => panic!("no setup: {other:?}"),
    }
}

#[test]
fn saved_then_owner_file_then_built_in() {
    let list = default_class_profiles().to_vec();
    let none = OwnerSetups::default();
    let file = owner(&[entry("mage", 0, "")]);

    assert_eq!(suggest(&list, &none, " ", 10, Fight::Solo), Suggestion::NoClass);
    assert_eq!(suggest(&list, &none, "Nobody", 10, Fight::Solo), Suggestion::Nothing);
    assert_eq!(used(&suggest(&list, &none, "MAGE", 10, Fight::Solo)).0, Origin::BuiltIn);
    assert_eq!(used(&suggest(&list, &file, "Mage", 10, Fight::Solo)), (Origin::OwnerFile, 0));
    // A general entry of the file still ranks above a built-in made for the fight.
    assert_eq!(used(&suggest(&list, &file, "Mage", 10, Fight::Farm)), (Origin::OwnerFile, 0));

    let mut list = list;
    let i = list.iter().position(|p| p.name == "Mage").unwrap();
    list[i] = mine("Mage");
    match suggest(&list, &file, "Mage", 10, Fight::Solo) {
        Suggestion::Own { other: Some(s) } => assert_eq!(s.origin, Origin::OwnerFile),
        other => panic!("{other:?}"),
    }
    list.push(mine("Test Lancer"));
    assert_eq!(
        suggest(&list, &none, "Test Lancer", 10, Fight::Solo),
        Suggestion::Own { other: None }
    );
}

#[test]
fn the_fight_then_the_rank_decide_inside_the_file() {
    let file = owner(&[
        entry("Test Lancer", 1, ""),
        entry("Test Lancer", 2, r#","fights":["boss"]"#),
        entry("Test Lancer", 3, r#","min_rank":10"#),
        entry("Test Lancer", 4, r#","aliases":["Lancer"],"fights":["farm"]"#),
    ]);
    let slot = |class: &str, rank, fight| used(&suggest(&[], &file, class, rank, fight)).1;
    assert_eq!(slot("Test Lancer", 4, Fight::Solo), 1);
    assert_eq!(slot("Test Lancer", 10, Fight::Solo), 3);
    assert_eq!(slot("Test Lancer", 10, Fight::Boss), 2);
    assert_eq!(slot("test lancer", 4, Fight::Farm), 4);
    assert_eq!(slot("Lancer", 4, Fight::Farm), 4, "an alias");
    assert_eq!(slot("Test Lancer", 0, Fight::Solo), 3, "an unknown rank hides nothing");
    assert_eq!(suggest(&[], &file, "Lancer", 4, Fight::Solo), Suggestion::Nothing);
}

#[test]
fn the_reason_names_class_rank_fight_and_locked_skills() {
    let list = default_class_profiles();
    let Suggestion::Use { setup, .. } = suggest(list, &OwnerSetups::default(), "Mage", 2, Fight::Farm)
    else {
        panic!()
    };
    assert_eq!(
        setup.why("Mage", 2, Fight::Farm),
        "Why: you wear Mage at rank 2 and picked Farm. It is made for this. Built in. \
         Skills 4 and 5 are still locked at this rank."
    );
    assert_eq!(locked_skills(4), &[5]);
    assert_eq!(locked_skills(5), &[] as &[u8]);
    assert_eq!(locked_skills(0), &[] as &[u8]);
}

#[test]
fn a_bad_file_or_entry_is_named_and_the_rest_still_works() {
    let d = dir("file");
    let path = d.join(OWNER_FILE);
    let absent = OwnerSetups::load(&path);
    assert!(absent.setups.is_empty() && absent.problems.is_empty());

    std::fs::write(&path, "{").unwrap();
    assert_eq!(OwnerSetups::load(&path).problems.len(), 1);
    assert!(OwnerSetups::parse(r#"{"version":2,"setups":[]}"#).problems[0].contains("version 2"));

    let text = format!(
        r#"{{"version":1,"setups":[{},{},{},{},{},{}]}}"#,
        entry("Test Lancer", 9, ""),
        entry(" ", 1, ""),
        r#"{"class":"Test Lancer"}"#,
        r#"{"class":"Test Lancer","guards":[{"skill_idx":1}]}"#,
        r#"{"class":"Test Lancer","fights":["raid"],"rules":[{"skill_idx":1}]}"#,
        entry("Test Lancer", 3, ""),
    );
    std::fs::write(&path, text).unwrap();
    let o = SmartCombatStore::in_dir(d.clone()).owner_setups();
    assert_eq!(o.problems.len(), 5, "{:?}", o.problems);
    assert!(o.problems[0].contains("setup 1"));
    assert_eq!(o.setups.len(), 1);
    std::fs::remove_dir_all(d).unwrap();
}

/// The format in the module docs is read as written.
#[test]
fn the_documented_example_loads() {
    let docs = include_str!("../suggest.rs");
    let start = docs.find("//! ```json").unwrap();
    let end = start + docs[start..].find("//! ```\n").unwrap();
    let text: String = docs[start..end]
        .lines()
        .skip(1)
        .map(|l| l.trim_start_matches("//!"))
        .collect();
    let o = OwnerSetups::parse(&text);
    assert_eq!(o.problems, Vec::<String>::new());
    assert_eq!(o.setups[0].fights, vec![Fight::Solo, Fight::Boss]);
    assert_eq!(o.setups[0].min_rank, 5);
}

#[test]
fn a_pick_is_used_saved_and_can_be_changed_but_never_replaces_the_persons_own() {
    let d = dir("pick");
    let store = SmartCombatStore::in_dir(d.clone());
    let none = OwnerSetups::default();
    let pick = |fight| {
        let setup = match suggest(&store.profiles(), &none, "Mage", 10, fight) {
            Suggestion::Use { setup, .. } => setup,
            Suggestion::Own { other: Some(setup) } => setup,
            other => panic!("{other:?}"),
        };
        store.pick("Mage", &setup, fight).unwrap()
    };
    let count = store.profiles().len();
    let community = CommunitySkills::from_file(
        parse_json(r#"{"Mage":{"Base":{"skills":[{"skillId":1}]}}}"#).unwrap(),
        None,
    );
    let source = || lookup(None, &store.profiles(), &community, "Mage", ClassMode::Base).source;
    assert_eq!(source(), Source::Community);

    assert_eq!(pick(Fight::Solo), PickOutcome::InUse);
    assert_eq!(source(), Source::User, "a pick is the person's choice");
    assert!(matches!(
        suggest(&store.profiles(), &none, "Mage", 10, Fight::Solo),
        Suggestion::Use { in_use: true, .. }
    ));
    // Another pick takes the unedited one's place, and both survive a restart.
    assert_eq!(pick(Fight::Farm), PickOutcome::InUse);
    let again = SmartCombatStore::in_dir(d.clone());
    assert_eq!(again.profiles(), store.profiles());
    assert_eq!(again.profiles().len(), count);
    assert!(again.find_profile("Mage").unwrap().is_unedited_pick());

    // Edited after the pick: it is the person's own now.
    let mut list = store.profiles();
    let i = list.iter().position(|p| p.name == "Mage").unwrap();
    list[i].guards.clear();
    let edited = list[i].clone();
    store.save_profiles(list).unwrap();
    let copy = PickOutcome::AddedCopy("Mage (Solo suggestion)".into());
    assert_eq!(pick(Fight::Solo), copy);
    assert_eq!(pick(Fight::Solo), PickOutcome::AddedCopy("Mage (Solo suggestion) 2".into()));
    assert_eq!(store.find_profile("Mage").unwrap(), edited);
    assert_eq!(store.profiles().len(), count + 2);
    std::fs::remove_dir_all(d).unwrap();
}

/// A setup that also names other classes leaves the person's own setups for those alone, and an
/// entry that covers more classes than the pick stays for the others.
#[test]
fn a_pick_only_answers_for_its_own_classes() {
    let file = owner(&[
        entry("Test Lancer", 1, r#","aliases":["Test Bard"]"#),
        entry("Chrono ShadowHunter", 1, ""),
    ]);
    let mut list = default_class_profiles().to_vec();
    list.push(mine("Test Bard"));
    let Suggestion::Use { setup, .. } = suggest(&list, &file, "Test Lancer", 10, Fight::Solo) else {
        panic!()
    };
    apply_pick(&mut list, "Test Lancer", &setup, Fight::Solo);
    list.rotate_right(1);
    assert_eq!(find_matching_profile(&list, "Test Bard"), Some(&mine("Test Bard")));

    let Suggestion::Use { setup, .. } = suggest(&list, &file, "Chrono ShadowHunter", 10, Fight::Solo)
    else {
        panic!()
    };
    apply_pick(&mut list, "Chrono ShadowHunter", &setup, Fight::Solo);
    assert!(find_matching_profile(&list, "Chrono ShadowHunter").unwrap().is_unedited_pick());
    assert!(is_unchanged_preset(find_matching_profile(&list, "Chrono ShadowSlayer").unwrap()));
}

fn names(store: &SmartCombatStore) -> Vec<String> {
    store.profiles().into_iter().map(|p| p.name).collect()
}

/// A list saved by an earlier build: no `picked` field and no record of the added classes.
#[test]
fn an_older_list_loads_unchanged_gains_the_added_classes_and_keeps_deletions() {
    let d = dir("older");
    let old = r#"[
      {"name":"Test Lancer","aliases":[],"mode":"Rotating","rules":[{"skill_idx":2}],"guards":[]},
      {"name":"Lich","aliases":[],"mode":"Rotating","rules":[],"guards":[]},
      {"name":"Apprentice","aliases":["Mage"],"mode":"Rotating","rules":[{"skill_idx":1}]}
    ]"#;
    std::fs::write(d.join("smart_combat.json"), old).unwrap();
    let store = SmartCombatStore::in_dir(d.clone());
    let as_saved: Vec<SmartClassProfile> = serde_json::from_str(old).unwrap();
    assert_eq!(store.profiles()[..3], as_saved[..]);
    assert_eq!(store.profiles()[0], mine("Test Lancer"));
    assert!(as_saved.iter().all(|p| p.picked.is_none()));
    assert!(!serde_json::to_string(&as_saved).unwrap().contains("picked"));

    let all = names(&store);
    // A first-list class the person deleted stays gone; every added class fills in, except where
    // their own setup already answers for it.
    assert!(!all.contains(&"Void Highlord".to_string()));
    assert!(!all.contains(&"Mage".to_string()));
    assert_eq!(all.len(), 3 + setups::added().len() - 1);

    // Deleting an added class sticks after a save and a restart.
    let list = store.profiles().into_iter().filter(|p| p.name != "Rogue").collect();
    store.save_profiles(list).unwrap();
    let again = SmartCombatStore::in_dir(d.clone());
    assert!(!names(&again).contains(&"Rogue".to_string()));
    assert_eq!(names(&again), names(&store));

    // A class added by a later build still fills in for a list that never held it.
    let known: Vec<String> = setups::added()
        .iter()
        .map(|s| s.profile.name.clone())
        .filter(|n| n != "Rogue")
        .collect();
    std::fs::write(d.join("smart_combat_known.json"), serde_json::to_string(&known).unwrap()).unwrap();
    assert!(names(&SmartCombatStore::in_dir(d.clone())).contains(&"Rogue".to_string()));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn built_in_setups_are_complete_and_never_wait_on_an_effect_name() {
    let mut seen = std::collections::BTreeSet::new();
    for s in setups::added() {
        assert!(seen.insert(s.profile.name.clone()), "{} is listed twice", s.profile.name);
        assert!(s.fights.is_empty());
    }
    for s in setups::added().iter().chain(setups::fight_specific()) {
        let name = &s.profile.name;
        assert!(!s.tip.is_empty() && !s.page.is_empty(), "{name}");
        assert!(seen.contains(name), "{name} has no general setup");
        assert!(s.profile.mode == RotationMode::Rotating || !s.profile.rules.is_empty());
        let slots = s.profile.rules.iter().map(|r| r.skill_idx);
        assert!(slots.chain(s.profile.guards.iter().map(|g| g.skill_idx)).all(|i| i < MAX_SKILL_IDX));
        // With no effect visible at all, no guard that reads an effect holds a skill back.
        for g in &s.profile.guards {
            let reads_effect = |k| matches!(k, ConditionKind::SelfAura | ConditionKind::TargetAura);
            assert!(!g.conditions.is_empty(), "{name}");
            let blank = crate::engine::smart_combat::CombatState::default();
            let holds = g.conditions.iter().filter(|c| reads_effect(c.kind));
            assert!(holds.clone().all(|c| !c.eval(&blank, &Default::default())), "{name}");
        }
    }
    assert!(built_in().iter().all(|s| !s.tip.is_empty()), "every built-in says what it does");
}

/// Each built-in setup uses every skill of the class over a long fight with changing health and
/// mana, even when the game reports no effects by the names we expect.
#[test]
fn every_built_in_setup_uses_all_its_skills() {
    use crate::engine::smart_combat::{CombatState, SmartCombatState};
    for s in setups::added() {
        let mut smart = SmartCombatState::default();
        let mut cast = [0u32; 6];
        let mut free_at = [0u32; 6];
        for tick in 0..2000u32 {
            let state = CombatState {
                class_name: s.profile.name.clone(),
                hp: 100 - (tick / 20 % 9) as i32 * 10,
                max_hp: 100,
                mp: 100 - (tick / 7 % 10) as i32 * 10,
                has_target: true,
                ready: (0..6).map(|i| i < 5 && free_at[i] <= tick).collect(),
                ..Default::default()
            };
            if let Some(i) = smart.choose_skill_with(&state, Some(&s.profile)) {
                cast[i] += 1;
                free_at[i] = tick + [2, 4, 5, 8, 12, 0][i];
            }
        }
        assert!(cast[1..5].iter().all(|n| *n > 0), "{}: {cast:?}", s.profile.name);
    }
}
