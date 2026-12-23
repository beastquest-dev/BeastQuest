//! RF 4.4 (lookup order, SK5), 5.7 (combat state version 2, SK8), the approved community file
//! (RF-LIB-SKILLS, engine half), and the built-in presets choosing exactly as before (SK9).

use super::*;
use crate::engine::smart_combat::{
    CombatState, ConditionKind, SmartClassProfile, SmartCombatState, SmartRule,
    default_class_profiles, find_matching_profile,
};
use std::collections::BTreeSet;

fn community(json: &str) -> CommunitySkills {
    CommunitySkills::from_file(parse_json(json).unwrap(), None)
}

const LANCER: &str = r#"{
  "Test Lancer": {
    "Farm": {"skillUseMode": "UseIfAvailable", "skills": [{"skillId": 1}]},
    "Solo": {"skillUseMode": "WaitForCooldown", "skills": [{"skillId": 2}]}
  },
  "Lich": {
    "Base": {"skills": [{"skillId": 4}]},
    "Solo": {"skills": [{"skillId": 3}]}
  }
}"#;

fn user_profile(name: &str) -> SmartClassProfile {
    SmartClassProfile {
        name: name.into(),
        rules: vec![SmartRule {
            skill_idx: 2,
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn first_slot(a: &Answer<'_>) -> Option<usize> {
    match a.plan {
        Plan::Skua(r) => r.steps.first().map(|s| s.slot),
        Plan::Profile(p) => p.rules.first().map(|r| r.skill_idx),
        Plan::Generic => None,
    }
}

#[test]
fn sk5_lookup_order() {
    let c = community(LANCER);
    let built_ins = default_class_profiles().to_vec();

    // A missing class: generic.
    let a = lookup(None, &built_ins, &c, "Nobody", ClassMode::Base);
    assert_eq!((a.source, a.mode), (Source::Generic, None));

    // A run-scoped rotation wins over everything.
    let run = parse_line("Base = Test Lancer = 5").unwrap();
    let a = lookup(Some(&run), &built_ins, &c, "Test Lancer", ClassMode::Farm);
    assert_eq!((a.source, first_slot(&a)), (Source::Run, Some(5)));

    // The requested mode at the community file; then its first entry (Skua's fallback), any case.
    let a = lookup(None, &built_ins, &c, "test lancer", ClassMode::Solo);
    assert_eq!((a.source, a.mode, a.fallback), (Source::Community, Some(ClassMode::Solo), false));
    let a = lookup(None, &built_ins, &c, "Test Lancer", ClassMode::Atk);
    assert_eq!((a.source, a.mode, a.fallback), (Source::Community, Some(ClassMode::Farm), true));
    assert_eq!(
        a.explain(ClassMode::Atk),
        "Farm from the community file, because no setup has Atk"
    );

    // A person's Base-only entry answers Base, while Solo comes from the community file.
    let mut mine = built_ins.clone();
    mine.insert(0, user_profile("Test Lancer"));
    let a = lookup(None, &mine, &c, "Test Lancer", ClassMode::Base);
    assert_eq!((a.source, a.fallback, first_slot(&a)), (Source::User, false, Some(2)));
    let a = lookup(None, &mine, &c, "Test Lancer", ClassMode::Solo);
    assert_eq!((a.source, first_slot(&a)), (Source::Community, Some(2)));
    // A mode nobody has: the person's entry (its default mode, Base) before the community's first.
    let a = lookup(None, &mine, &c, "Test Lancer", ClassMode::Def);
    assert_eq!((a.source, a.fallback), (Source::User, true));

    // A built-in class: the community file's mode first, the built-in for Base when the file has
    // none, and the built-in as the last fallback.
    let a = lookup(None, &built_ins, &c, "Lich", ClassMode::Base);
    assert_eq!((a.source, first_slot(&a)), (Source::Community, Some(4)));
    let empty = CommunitySkills::default();
    let a = lookup(None, &built_ins, &empty, "Lich", ClassMode::Base);
    assert_eq!(a.source, Source::BuiltIn);
    let a = lookup(None, &built_ins, &empty, "Lich", ClassMode::Solo);
    assert_eq!((a.source, a.fallback), (Source::BuiltIn, true));
    // An edited built-in is the person's own.
    let mut edited = built_ins.clone();
    let lich = edited.iter_mut().find(|p| p.name == "Lich").unwrap();
    lich.rules.reverse();
    lich.rules.push(SmartRule::default());
    let a = lookup(None, &edited, &c, "Lich", ClassMode::Base);
    assert_eq!(a.source, Source::User);
}

#[test]
fn with_no_community_file_the_answer_is_todays_profile() {
    let empty = CommunitySkills::default();
    let mut list = default_class_profiles().to_vec();
    list.push(user_profile("Test Lancer"));
    for p in &list {
        for name in std::iter::once(&p.name).chain(p.aliases.iter()) {
            let today = find_matching_profile(&list, name).map(|p| p as *const _);
            let a = lookup(None, &list, &empty, name, ClassMode::Base);
            let now = match a.plan {
                Plan::Profile(p) => Some(p as *const _),
                _ => None,
            };
            assert_eq!(now, today, "{name}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// SK8: combat state version 2
// ---------------------------------------------------------------------------------------------

const V2: &str = r#"{
  "v": 2, "className": "Test Lancer", "hp": 450, "maxHp": 1000, "mp": 30, "maxMp": 120,
  "hasTarget": true, "counterAttack": false,
  "ready": [true, false, true, true, false, false],
  "cdLeftMs": [0, 1200, 0, 0, 800, 0], "gcdMs": 0,
  "isOk": [true, true, true, true, false, true],
  "skillNames": ["Auto Attack", "Lance", "", "Brace", "Sweep", "Potion"],
  "selfAuras": {
    "ex mortis": {"rule": 3, "legacy": 1, "secsLeft": 4.5},
    "focus": {"rule": 1, "legacy": 2, "secsLeft": -1}
  },
  "targetAuras": {"scorch": {"rule": 2.5, "legacy": 3, "secsLeft": 1}},
  "targetKey": "7:3:Enter:Training Dummy",
  "party": [{"hp": 900, "maxHp": 1000}, {"hp": 0, "maxHp": 1000}]
}"#;

#[test]
fn sk8_every_v2_field_reaches_the_rules() {
    let host = HostCombatState::parse(V2).unwrap();
    assert!(host.is_v2());
    let s = host.rule_state(false);
    assert_eq!(s.class_name, "Test Lancer");
    assert_eq!((s.hp, s.max_hp, s.mp, s.max_mp), (450, 1000, 30, 120));
    assert!(s.alive && s.has_target && !s.counter_attack);
    assert_eq!(s.target_key.as_deref(), Some("7:3:Enter:Training Dummy"));
    let usable: Vec<bool> = s.slots.iter().map(|x| x.usable).collect();
    assert_eq!(usable, vec![true, false, true, true, false, false]);
    let cds: Vec<u32> = s.slots.iter().map(|x| x.cd_left_ms).collect();
    assert_eq!(cds, vec![0, 1200, 0, 0, 800, 0]);
    assert!(!s.slots[4].is_ok);
    assert_eq!(s.slots[1].name, "Lance");
    // Rule values for exact names (any case), the older number for loose ones.
    assert_eq!(s.aura_value(Who::Me, "Ex Mortis", AuraMatch::Exact), 3.0);
    assert_eq!(s.aura_value(Who::Me, "ExMortis", AuraMatch::Loose), 1.0);
    assert_eq!(s.aura_value(Who::Me, "exmortis", AuraMatch::Exact), 0.0);
    assert_eq!(s.aura_value(Who::Target, "SCORCH", AuraMatch::Exact), 2.5);
    assert_eq!(s.aura_secs_left(Who::Me, "ex mortis"), 4.5);
    assert_eq!(s.aura_secs_left(Who::Me, "focus"), state::NO_END_SECS);
    assert_eq!(s.party.len(), 2);
    assert!(host.rule_state(true).counter_attack, "the shared reading counts");

    // The older aura map is what BeastQuest's own profiles read: stripped names, older numbers.
    let legacy = host.legacy();
    assert_eq!(legacy.self_aura("Ex Mortis"), 1);
    assert_eq!(legacy.self_aura("focus"), 2);
    assert_eq!(legacy.target_aura("Scorch"), 3);
    assert_eq!(legacy.ready, vec![true, false, true, true, false, false]);
}

#[test]
fn sk8_an_older_host_still_parses() {
    let v1 = r#"{"className":"Lich","hp":10,"maxHp":20,"mp":5,"hasTarget":true,"counterAttack":true,
        "ready":[true,true,false,false,false],"selfAuras":{"exmortis":2},"targetAuras":{"Ex Mortis":1}}"#;
    let host = HostCombatState::parse(v1).unwrap();
    assert!(!host.is_v2());
    let s = host.rule_state(false);
    assert_eq!(s.max_mp, 0, "absent: MP percent rules never hold");
    assert!(s.counter_attack);
    assert_eq!(s.slots[0].cd_left_ms, 0);
    assert!(s.slots[4].is_ok);
    assert_eq!(s.target_key, None);
    // Stripped names are tried for exact checks too, since the old host sent nothing else.
    assert_eq!(s.aura_value(Who::Me, "Ex Mortis", AuraMatch::Exact), 2.0);
    // The legacy state is exactly what Smart Combat read from that host before.
    let old: CombatState = serde_json::from_str(v1).unwrap();
    let mut old = old;
    old.normalize_auras();
    let new = host.legacy();
    assert_eq!(
        (new.class_name, new.hp, new.max_hp, new.mp, new.has_target, new.counter_attack, new.ready),
        (old.class_name, old.hp, old.max_hp, old.mp, old.has_target, old.counter_attack, old.ready)
    );
    assert_eq!(new.self_auras, old.self_auras);
    assert_eq!(new.target_auras, old.target_auras);
}

#[test]
fn sk8_host_text_is_data_capped_and_plain() {
    let long = "x".repeat(500);
    let json = format!(
        r#"{{"v":2,"className":"{long}\u0007","hp":1,"hasTarget":true,"targetKey":"{long}","selfAuras":{{"{long}":{{"rule":1}}}}}}"#
    );
    let s = HostCombatState::parse(&json).unwrap().rule_state(false);
    assert!(s.class_name.chars().count() <= 96);
    assert!(!s.class_name.contains('\u{7}'));
    assert!(s.target_key.unwrap().chars().count() <= 96);
    assert!(s.self_auras.keys().all(|k| k.chars().count() <= 96));
}

/// The host source: every version 2 field is written, the cooldown peek comes before the call
/// that clears `OldCD` and never clears it, and the ready check makes one `SkillAvailable` call
/// per slot under today's conditions.
#[test]
fn sk8_host_writes_every_field_and_peeks_cooldowns_first() {
    let src = include_str!("../../../../../host/as3/grimlite/host/StateReader.as");
    let start = src.find("public static function readCombatState").unwrap();
    let end = src[start..].find("private static function isStunned").unwrap() + start;
    let body = &src[start..end];
    for field in [
        "v: 2", "className", "maxMp", "cdLeftMs", "gcdMs", "isOk", "skillNames", "selfAuras",
        "targetAuras", "targetKey", "party", "counterAttack", "ready",
    ] {
        assert!(body.contains(field), "readCombatState lacks {field}");
    }
    let peek = body.find("pk.OldCD").expect("the cooldown peek");
    let call = body.find("Player.SkillAvailable").expect("the readiness call");
    assert!(peek < call, "the peek must read OldCD before SkillAvailable clears it");
    assert!(!body.contains("delete"), "readCombatState clears nothing");
    assert_eq!(body.matches("Player.SkillAvailable").count(), 1);
    assert!(body.contains(
        "if (sk.isOK && !sk.skillLock && enoughMp && Player.SkillAvailable(String(i)) == 0)"
    ));
    for refusal in ["!sk.lock", "needsTarget", "potionEmpty", "stunned", "lockdownPotsTS"] {
        assert!(body.contains(refusal), "ready lacks {refusal}");
    }
    assert!(body.contains("MonMapID") && body.contains("strMonName"));
    // The rule value is Skua's: the HUD count or the summed live values, whichever is larger.
    let auras = &src[src.find("private static function ruleAuras").unwrap()..];
    assert!(auras.contains("rule: Math.max(e.hud, e.sum)"));
    assert!(auras.contains("if (a.e == 1)"));
}

// ---------------------------------------------------------------------------------------------
// The community file: approved bytes only, inside the library only
// ---------------------------------------------------------------------------------------------

fn library_with(dir: &std::path::Path, json: &str) -> std::path::PathBuf {
    let path = dir.join("skua-cs/test__Scripts").join(RULES_FILE);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, json).unwrap();
    path
}

#[test]
fn skills_file_needs_approval_and_hash() {
    let dir = temp_dir("approval");
    let path = library_with(&dir, LANCER);
    let none = BTreeSet::new();
    let c = CommunitySkills::load(&dir, &none);
    let CommunityStatus::WaitingForApproval { sha256 } = c.status.clone() else {
        panic!("{:?}", c.status);
    };
    assert!(c.is_empty());
    assert_eq!(sha256, crate::script_library::sha256_hex(LANCER.as_bytes()));
    let approved = BTreeSet::from([sha256]);
    let c = CommunitySkills::load(&dir, &approved);
    assert!(c.is_loaded(), "{:?}", c.status);
    assert!(c.rotation("Test Lancer", ClassMode::Solo).is_some());
    // Any change to the file needs a new approval.
    std::fs::write(&path, LANCER.replace("\"skillId\": 1", "\"skillId\": 2")).unwrap();
    let c = CommunitySkills::load(&dir, &approved);
    assert!(matches!(c.status, CommunityStatus::WaitingForApproval { .. }));
    assert!(c.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn skills_file_loads_without_approval_while_nothing_is_asked() {
    let _off = crate::script_library::gate::switch::as_released();
    let dir = temp_dir("released");
    library_with(&dir, LANCER);
    let c = CommunitySkills::load(&dir, &BTreeSet::new());
    assert!(c.is_loaded(), "{:?}", c.status);
    assert!(c.rotation("Test Lancer", ClassMode::Solo).is_some());
    // The checks on the file itself stay.
    library_with(&dir, "{ not json");
    let c = CommunitySkills::load(&dir, &BTreeSet::new());
    assert!(matches!(c.status, CommunityStatus::Unreadable(_)), "{:?}", c.status);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unreadable_or_absent_files_leave_the_presets_alone() {
    let dir = temp_dir("absent");
    assert_eq!(CommunitySkills::load(&dir, &BTreeSet::new()).status, CommunityStatus::Absent);
    let bad = "{ not json";
    library_with(&dir, bad);
    let approved = BTreeSet::from([crate::script_library::sha256_hex(bad.as_bytes())]);
    assert!(matches!(
        CommunitySkills::load(&dir, &approved).status,
        CommunityStatus::Unreadable(_)
    ));
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn rules_file_outside_the_library_is_never_used() {
    let dir = temp_dir("outside");
    let outside = temp_dir("outside-target");
    let real = outside.join("AdvancedSkills.json");
    std::fs::write(&real, LANCER).unwrap();
    let link = dir.join("skua-cs/test__Scripts/Skills");
    std::fs::create_dir_all(&link).unwrap();
    std::os::unix::fs::symlink(&real, link.join("AdvancedSkills.json")).unwrap();
    assert_eq!(find_rules_file(&dir), None);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(outside);
}

#[test]
fn store_reads_no_library_in_tests_and_takes_a_set_community() {
    let store = crate::engine::smart_combat::SmartCombatStore::from_profiles(vec![]);
    assert!(store.community().is_empty());
    store.set_community(community(LANCER));
    assert_eq!(store.community().len(), 2);
    let mut sw = Switches::default();
    sw.0[3] = false;
    store.set_switches(" Test Lancer ", sw);
    assert_eq!(store.switches_for("test lancer"), sw);
    assert_eq!(store.switches_for("Other"), Switches::default());
}

// ---------------------------------------------------------------------------------------------
// SK9 (built-ins): the presets choose exactly as before over a fixed table of combat states
// ---------------------------------------------------------------------------------------------

/// A small fixed-seed generator, so the table is the same on every run.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn aura_names() -> (Vec<String>, Vec<String>) {
    let mut own = Vec::new();
    let mut target = Vec::new();
    for p in default_class_profiles() {
        let conditions = p
            .rules
            .iter()
            .flat_map(|r| r.conditions.iter())
            .chain(p.guards.iter().flat_map(|g| g.conditions.iter()));
        for c in conditions {
            match c.kind {
                ConditionKind::SelfAura => own.push(c.key.clone()),
                ConditionKind::TargetAura => target.push(c.key.clone()),
                _ => {}
            }
        }
    }
    own.sort();
    own.dedup();
    target.sort();
    target.dedup();
    (own, target)
}

#[test]
fn built_in_presets_still_choose_as_before() {
    let (own, target) = aura_names();
    let profiles = default_class_profiles().to_vec();
    let empty = CommunitySkills::default();
    let clock = loops::MonotonicClock;
    let mut rng = Lcg(0x5eed);
    for p in &profiles {
        let mut before = SmartCombatState::default();
        let mut after = SmartCombatState::default();
        for n in 0..200 {
            let max_hp = 1000;
            let hp = rng.below(1001);
            let mp = rng.below(101);
            let ready: Vec<bool> = (0..6).map(|_| rng.below(4) != 0).collect();
            // The rule value (Skua's sum) differs from the older number on purpose: the
            // profiles must keep reading the older one.
            let mut v1_self = serde_json::Map::new();
            let mut v2_self = serde_json::Map::new();
            for name in &own {
                if rng.below(2) == 0 {
                    let value = rng.below(6);
                    v1_self.insert(state_key(name), value.into());
                    v2_self.insert(name.to_lowercase(), serde_json::json!({"rule": value * 2 + 1, "legacy": value}));
                }
            }
            let mut v1_target = serde_json::Map::new();
            let mut v2_target = serde_json::Map::new();
            for name in &target {
                if rng.below(2) == 0 {
                    let value = rng.below(6);
                    v1_target.insert(state_key(name), value.into());
                    v2_target.insert(name.to_lowercase(), serde_json::json!({"rule": value * 2 + 1, "legacy": value}));
                }
            }
            let common = serde_json::json!({
                "className": p.name, "hp": hp, "maxHp": max_hp, "mp": mp,
                "hasTarget": n % 17 != 0, "counterAttack": n % 23 == 0, "ready": ready,
            });
            let mut v1 = common.clone();
            v1["selfAuras"] = v1_self.into();
            v1["targetAuras"] = v1_target.into();
            let mut v2 = common;
            v2["v"] = 2.into();
            v2["selfAuras"] = v2_self.into();
            v2["targetAuras"] = v2_target.into();

            // Before: what cast_smart_skill did on main.
            let mut old: CombatState = serde_json::from_value(v1).unwrap();
            old.normalize_auras();
            let then = before.choose_skill_with(&old, find_matching_profile(&profiles, &old.class_name));
            // Now: the version 2 host through the class setup chooser.
            let host: HostCombatState = serde_json::from_value(v2).unwrap();
            let (tick, source) = choose(&mut after, &profiles, &empty, &host, false, &Switches::default(), &clock);
            assert_eq!(source, Source::BuiltIn);
            assert_eq!(tick.choice.slot(), then, "{} state {n}", p.name);
        }
    }
}

/// The key the older host used: lowercase without spaces, dashes or underscores.
fn state_key(name: &str) -> String {
    crate::engine::smart_combat::normalize_aura_key(name)
}
