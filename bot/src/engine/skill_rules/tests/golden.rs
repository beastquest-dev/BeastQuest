//! RF 5.4: the golden table, both ways (text to rules, JSON to rules), plus export and the
//! community file round trip (SK1, SK2, SK10).

use super::*;
use crate::engine::skill_rules::skua_json::{rotation_json, skua_text};
use crate::engine::skill_rules::text::steps_text;
use serde_json::Value;

use Join::{And, Or};
use Op::{Ge, Le};

fn parsed(text: &str) -> (Vec<Step>, Vec<(usize, String)>) {
    parse_steps(text)
}

/// One JSON step read as a whole file (`Test Lancer`, mode Base).
fn json_steps(step_json: &str) -> Rotation {
    let file = format!(
        r#"{{"Test Lancer": {{"Base": {{"skillUseMode": "UseIfAvailable", "skillTimeout": 100, "skills": [{step_json}]}}}}}}"#
    );
    let mut f = parse_json(&file).unwrap();
    assert_eq!(f.rotations.len(), 1);
    f.rotations.remove(0)
}

/// Text written back by export and read again gives the same steps; so does JSON.
fn assert_exports_round_trip(steps: &[Step]) {
    let (text, notes) = steps_text(steps);
    assert!(notes.is_empty(), "{text}: {notes:?}");
    let (again, notes) = parse_steps(&text);
    assert!(notes.is_empty(), "{text}: {notes:?}");
    assert_eq!(again, steps, "text export {text}");
    let r = rotation(Loop::UseIfAvailable, steps.to_vec());
    let (json, notes) = rotation_json(&r);
    assert!(notes.is_empty(), "{notes:?}");
    let back = json_steps(
        &json["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(","),
    );
    assert_eq!(back.steps, steps, "JSON export {json}");
}

/// A golden row: the text reads into `expected` with no notes, export reads back the same, and
/// when the row has a JSON form, Skua's conversion of it is `text` and it reads the same.
fn golden(text: &str, json: Option<&str>, expected: Vec<Step>) {
    let (steps, notes) = parsed(text);
    assert!(notes.is_empty(), "{text}: {notes:?}");
    assert_eq!(steps, expected, "{text}");
    assert_exports_round_trip(&expected);
    if let Some(json) = json {
        let v: Value = serde_json::from_str(&format!("[{json}]")).unwrap();
        let (skua, _, notes) = skua_text(v.as_array().unwrap());
        assert!(notes.is_empty(), "{json}: {notes:?}");
        assert_eq!(skua, text, "Skua's text of {json}");
        let r = json_steps(json);
        assert!(r.notes.is_empty(), "{json}: {:?}", r.notes);
        assert_eq!(r.steps, expected, "{json}");
    }
}

#[test]
fn g01_g02_g03_g05_health_mana_and_a_self_aura() {
    golden(
        r#"3 H<75% A<"The Ninth Ledger" 0"#,
        Some(
            r#"{"skillId":3,"rules":[{"type":"Health","value":75,"comparison":"less","isPercentage":true},{"type":"Aura","auraName":"The Ninth Ledger","auraTarget":"self","value":0,"comparison":"less"}]}"#,
        ),
        vec![step(3, vec![hp(Le, 75.0), me(Le, "the ninth ledger", 0.0)])],
    );
    golden(
        r#"4 H>70% M<70% A<"Rising Spire" 0"#,
        Some(
            r#"{"skillId":4,"rules":[{"type":"Health","value":70,"comparison":"greater"},{"type":"Mana","value":70,"comparison":"less"},{"type":"Aura","auraName":"Rising Spire","value":0,"comparison":"less"}]}"#,
        ),
        vec![step(4, vec![hp(Ge, 70.0), mp(Le, 70.0), me(Le, "rising spire", 0.0)])],
    );
}

#[test]
fn g04_g11_mana_percent_and_absolute() {
    golden(
        "2 M>50%",
        Some(r#"{"skillId":2,"rules":[{"type":"Mana","value":50,"comparison":"greater","isPercentage":true}]}"#),
        vec![step(2, vec![mp(Ge, 50.0)])],
    );
    golden(
        "2 M>5#",
        Some(r#"{"skillId":2,"rules":[{"type":"Mana","value":5,"comparison":"greater","isPercentage":false}]}"#),
        vec![step(2, vec![mp_abs(Ge, 5.0)])],
    );
}

#[test]
fn g06_g16_g20_trailing_skip_flag() {
    golden(
        r#"3 H<75% A<"The Ninth Ledger" 0S"#,
        Some(
            r#"{"skillId":3,"rules":[{"type":"Health","value":75,"comparison":"less"},{"type":"Aura","auraName":"The Ninth Ledger","value":0,"comparison":"less"}],"skipOnMatch":true}"#,
        ),
        vec![skip(step(3, vec![hp(Le, 75.0), me(Le, "the ninth ledger", 0.0)]))],
    );
    golden(
        "4S",
        Some(r#"{"skillId":4,"skipOnMatch":true}"#),
        vec![skip(step(4, vec![]))],
    );
    golden(
        "3 WW1500 M<100%S",
        Some(
            r#"{"skillId":3,"rules":[{"type":"Wait","timeout":1500},{"type":"Mana","value":100,"comparison":"less"}],"skipOnMatch":true}"#,
        ),
        vec![skip(step(3, vec![wait(1500), mp(Le, 100.0)]))],
    );
}

#[test]
fn g07_wait() {
    golden(
        "4 WW5000",
        Some(r#"{"skillId":4,"rules":[{"type":"Wait","timeout":5000}]}"#),
        vec![step(4, vec![wait(5000)])],
    );
    // One W reads the same.
    assert_eq!(parsed("4 W5000").0, vec![step(4, vec![wait(5000)])]);
}

#[test]
fn g08_g10_g19_aura_values() {
    golden(
        r#"1 A>"IX - Verdict" 0.5"#,
        Some(r#"{"skillId":1,"rules":[{"type":"Aura","auraName":"IX - Verdict","value":0.5,"comparison":"greater"}]}"#),
        vec![step(1, vec![me(Ge, "ix - verdict", 0.5)])],
    );
    golden(
        r#"1 A>"Last Horizon" 22"#,
        Some(r#"{"skillId":1,"rules":[{"type":"Aura","auraName":"Last Horizon","value":22,"comparison":"greater"}]}"#),
        vec![step(1, vec![me(Ge, "last horizon", 22.0)])],
    );
    golden(
        r#"4 A<"Steadfast" 0.5"#,
        Some(r#"{"skillId":4,"rules":[{"type":"Aura","auraName":"Steadfast","value":0.5,"comparison":"less"}]}"#),
        vec![step(4, vec![me(Le, "steadfast", 0.5)])],
    );
}

#[test]
fn g09_g18_bare_slots_0_and_5() {
    golden("0", Some(r#"{"skillId":0}"#), vec![step(0, vec![])]);
    golden("5", Some(r#"{"skillId":5,"rules":[]}"#), vec![step(5, vec![])]);
}

#[test]
fn g12_g13_g15_multi_aura_groups() {
    golden(
        r#"1 MA<"XII - The Tower" 0& MA<"0 - The Wanderer" 0"#,
        Some(
            r#"{"skillId":1,"rules":[{"type":"MultiAura","auraName":"XII - The Tower","value":0,"comparison":"less"},{"type":"MultiAura","auraName":"0 - The Wanderer","value":0,"comparison":"less"}],"isMultiAura":true,"multiAuraOperator":"AND"}"#,
        ),
        vec![step(
            1,
            vec![group(
                And,
                vec![
                    ck(Who::Me, Le, "xii - the tower", 0.0),
                    ck(Who::Me, Le, "0 - the wanderer", 0.0),
                ],
            )],
        )],
    );
    golden(
        r#"4 M<4# MA<"Chambers Empty" 0& MA>"Time Fold" 4S"#,
        Some(
            r#"{"skillId":4,"rules":[{"type":"Mana","value":4,"comparison":"less","isPercentage":false},{"type":"MultiAura","auraName":"Chambers Empty","value":0,"comparison":"less"},{"type":"MultiAura","auraName":"Time Fold","value":4,"comparison":"greater"}],"isMultiAura":true,"multiAuraOperator":"AND","skipOnMatch":true}"#,
        ),
        vec![skip(step(
            4,
            vec![
                mp_abs(Le, 4.0),
                group(
                    And,
                    vec![
                        ck(Who::Me, Le, "chambers empty", 0.0),
                        ck(Who::Me, Ge, "time fold", 4.0),
                    ],
                ),
            ],
        ))],
    );
    golden(
        r#"4 H>70% MA<"Glass Pact" 0: MA<"Ember Pact" 0"#,
        Some(
            r#"{"skillId":4,"rules":[{"type":"Health","value":70,"comparison":"greater","isPercentage":true},{"type":"MultiAura","auraName":"Glass Pact","value":0,"comparison":"less"},{"type":"MultiAura","auraName":"Ember Pact","value":0,"comparison":"less"}],"isMultiAura":true,"multiAuraOperator":"OR"}"#,
        ),
        vec![step(
            4,
            vec![
                hp(Ge, 70.0),
                group(
                    Or,
                    vec![
                        ck(Who::Me, Le, "glass pact", 0.0),
                        ck(Who::Me, Le, "ember pact", 0.0),
                    ],
                ),
            ],
        )],
    );
}

#[test]
fn g14_g17_target_auras() {
    golden(
        r#"1 A<"scorch" 0 TARGET"#,
        Some(r#"{"skillId":1,"rules":[{"type":"Aura","auraName":"scorch","auraTarget":"target","value":0,"comparison":"less"}]}"#),
        vec![step(1, vec![tgt(Le, "scorch", 0.0)])],
    );
    golden(
        r#"4 A>"Bright Seal" 1 TARGET"#,
        Some(r#"{"skillId":4,"rules":[{"type":"Aura","auraName":"Bright Seal","auraTarget":"target","value":1,"comparison":"greater"}]}"#),
        vec![step(4, vec![tgt(Ge, "bright seal", 1.0)])],
    );
}

#[test]
fn g21_or_word() {
    golden(
        "4 H<30% OR M>50%",
        Some(
            r#"{"skillId":4,"rules":[{"type":"Health","value":30,"comparison":"less"},{"type":"Mana","value":50,"comparison":"greater"}],"ruleOperator":"OR"}"#,
        ),
        vec![any(step(4, vec![hp(Le, 30.0), mp(Ge, 50.0)]))],
    );
    // "or" inside a quoted name, or inside a word, is not the word.
    let (steps, _) = parsed(r#"4 A<"sword or shield" 0"#);
    assert!(!steps[0].any);
    let (steps, _) = parsed("4 H<30% ORM>50%");
    assert!(!steps[0].any);
    assert!(parse::has_or("h<30% or"));
    assert!(parse::has_or("or h<30%"));
}

#[test]
fn g22_party_health_and_absolute_health() {
    golden(
        "1 PH<50%",
        Some(r#"{"skillId":1,"rules":[{"type":"PartyHealth","value":50,"comparison":"less"}]}"#),
        vec![step(
            1,
            vec![Rule::PartyHp {
                op: Le,
                value: 50.0,
                unit: Unit::Pct,
            }],
        )],
    );
    golden(
        "2 H<4000#",
        Some(r#"{"skillId":2,"rules":[{"type":"Health","value":4000,"comparison":"less","isPercentage":false}]}"#),
        vec![step(2, vec![hp_abs(Le, 4000.0)])],
    );
}

#[test]
fn g23_multi_aura_on_the_target() {
    let expected = vec![step(
        3,
        vec![group(
            And,
            vec![
                ck(Who::Target, Ge, "veil", 1.0),
                ck(Who::Target, Le, "thorn", 0.0),
            ],
        )],
    )];
    golden(
        r#"3 MA>"Veil" 1 TARGET& MA<"Thorn" 0 TARGET"#,
        Some(
            r#"{"skillId":3,"rules":[{"type":"MultiAura","auraName":"Veil","auraTarget":"target","value":1,"comparison":"greater"},{"type":"MultiAura","auraName":"Thorn","auraTarget":"target","value":0,"comparison":"less"}],"isMultiAura":true,"multiAuraOperator":"AND"}"#,
        ),
        expected.clone(),
    );
    // A blank before the operator reads the same.
    let (steps, notes) = parsed(r#"3 MA>"Veil" 1 TARGET & MA<"Thorn" 0 TARGET"#);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(steps, expected);
}

#[test]
fn g24_escaped_quote_and_unquoted_name() {
    golden(r#"2 A>"a\"b" 1"#, None, vec![step(2, vec![me(Ge, "a\"b", 1.0)])]);
    golden("2 A>stack 2", None, vec![step(2, vec![me(Ge, "stack", 2.0)])]);
}

#[test]
fn g25_the_library_string() {
    golden(
        "4 | 1 | 3M<30 | 2H<30",
        None,
        vec![
            step(4, vec![]),
            step(1, vec![]),
            step(3, vec![mp(Le, 30.0)]),
            step(2, vec![hp(Le, 30.0)]),
        ],
    );
}

#[test]
fn sk1_any_letter_case_reads_the_same() {
    let a = parsed(r#"4 h<30% a<"X Mark" 0 target | 2 ma>"P" 1& ma<"q" 0 TaRgEt | 3 ww200 m>5#s"#);
    let b = parsed(r#"4 H<30% A<"x mark" 0 TARGET | 2 MA>"p" 1& MA<"Q" 0 TARGET | 3 WW200 M>5#S"#);
    assert_eq!(a, b);
    assert!(a.1.is_empty(), "{:?}", a.1);
}

// ---------------------------------------------------------------------------------------------
// G26 to G30: Skua's quirks, reproduced and listed
// ---------------------------------------------------------------------------------------------

fn notes_of(text: &str) -> Vec<String> {
    parsed(text).1.into_iter().map(|(_, n)| n).collect()
}

#[test]
fn g26_a_rule_after_an_aura_is_lost() {
    let (steps, notes) = parsed(r#"4 A<"x" 0 H<30"#);
    assert_eq!(steps, vec![step(4, vec![me(Le, "x", 0.0)])]);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].0, 1);
    assert!(
        notes[0].1.contains(r#"Skua ignores "H<30" here because it follows an aura"#),
        "{notes:?}"
    );
}

#[test]
fn g27_multi_aura_without_an_operator_keeps_only_the_first() {
    let text = r#"4 MA<"x" 0 MA<"y" 0"#;
    let (steps, notes) = parsed(text);
    assert_eq!(
        steps,
        vec![step(4, vec![group(And, vec![ck(Who::Me, Le, "x", 0.0)])])]
    );
    assert!(notes[0].1.starts_with("Skua reads only the first aura check here"), "{notes:?}");
    // "Use what was meant" puts the operator in.
    let fixed = meant(text).expect("a fix");
    assert_eq!(fixed, r#"4 MA<"x" 0 & MA<"y" 0"#);
    let (steps, notes) = parsed(&fixed);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(
        steps,
        vec![step(
            4,
            vec![group(
                And,
                vec![ck(Who::Me, Le, "x", 0.0), ck(Who::Me, Le, "y", 0.0)]
            )]
        )]
    );
    assert_eq!(meant(r#"4 MA<"x" 0& MA<"y" 0"#), None);

    // The lost name is read again one character at a time: a letter and a digit in it start a
    // stray rule, as in Skua.
    let (steps, _) = parsed(r#"4 MA<"x" 0 MA<"h1" 0"#);
    assert_eq!(
        steps,
        vec![step(4, vec![hp(Le, 1.0), group(And, vec![ck(Who::Me, Le, "x", 0.0)])])]
    );

    // Two single aura checks in a row lose the second the same way.
    let (steps, notes) = parsed(r#"4 A<"x" 0 A<"y" 0"#);
    assert_eq!(steps, vec![step(4, vec![me(Le, "x", 0.0)])]);
    assert!(notes[0].1.starts_with("Skua reads only the first aura check here"), "{notes:?}");
}

#[test]
fn g28_unquoted_multi_aura_name_is_dropped() {
    let (steps, notes) = parsed("4 MA<ex 0");
    assert_eq!(steps, vec![step(4, vec![])]);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].1.contains("multi-aura names need quotes"));
}

#[test]
fn g29_a_rule_without_a_number_is_dropped() {
    for (text, key) in [("4 W", "W"), ("4 H", "H"), ("4 H<", "H"), ("4 M>%", "M"), ("4 PH#", "PH")] {
        let (steps, notes) = parsed(text);
        assert_eq!(steps, vec![step(4, vec![])], "{text}");
        assert_eq!(notes.len(), 1, "{text}: {notes:?}");
        assert!(notes[0].1.contains(&format!("{key} needs a number")), "{text}: {notes:?}");
    }
}

#[test]
fn g30_skip_flag_after_a_blank() {
    golden("4 H<30% S", None, vec![skip(step(4, vec![hp(Le, 30.0)]))]);
    // An S that is not last is not the flag, and is listed.
    let (steps, notes) = parsed("4 S H<30%");
    assert_eq!(steps, vec![step(4, vec![hp(Le, 30.0)])]);
    assert_eq!(notes.len(), 1, "{notes:?}");
    // A word ending in s at the end of a step sets the flag, as in Skua, and says so.
    let (steps, notes) = parsed(r#"4 A>"x" 1 targets"#);
    assert!(steps[0].skip);
    assert!(notes.is_empty(), "the target word itself is not listed: {notes:?}");
    let notes = notes_of(r#"4 A>"x" 1 SELFS"#);
    assert!(notes.iter().any(|n| n.contains("skip if not ready")), "{notes:?}");
}

#[test]
fn g31_sk10_slot_6_refused_and_unknown_characters_listed() {
    let (steps, notes) = parsed("1 | 6 H<50%");
    assert_eq!(steps, vec![step(1, vec![])]);
    assert_eq!(notes, vec![(2, "slot 6 does not exist; the step is left out".to_string())]);
    for slot in 6..=9 {
        assert!(parsed(&format!("{slot} H<50%")).0.is_empty(), "slot {slot} imports");
    }
    let (steps, notes) = parsed("4 H<30% Q");
    assert_eq!(steps, vec![step(4, vec![hp(Le, 30.0)])]);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].0, 1);
    assert!(notes[0].1.contains("\"Q\""), "{notes:?}");
    // A piece that does not start with a digit is listed, never dropped quietly.
    let (steps, notes) = parsed("x1 | 2");
    assert_eq!(steps, vec![step(2, vec![])]);
    assert_eq!(notes[0].0, 1);
    // The line form names the step too.
    let r = parse_line("Base = Test Lancer = 1 | 7 | 2 H<30% Q = Use if Available").unwrap();
    assert_eq!(r.steps.len(), 2);
    let steps: Vec<_> = r.notes.iter().map(|n| n.step).collect();
    assert_eq!(steps, vec![Some(2), Some(3)]);
    assert!(r.notes[0].to_string().starts_with("Test Lancer (Base), step 2: slot 7"));
}

#[test]
fn g32_json_drop_rules() {
    let r = json_steps(
        r#"{"skillId":2,"rules":[
            {"type":"Aura","auraName":"Lone","value":1,"comparison":"greater"},
            {"type":"MultiAura","auraName":"P","value":1,"comparison":"greater"},
            {"type":"MultiAura","auraName":"Q","value":0,"comparison":"less"}
          ],"isMultiAura":true,"multiAuraOperator":"AND"},
          {"skillId":3,"rules":[
            {"type":"Health","value":40,"comparison":"less"},
            {"type":"MultiAura","auraName":"R","value":1,"comparison":"greater"},
            {"type":"Skip"}
          ]}"#,
    );
    assert_eq!(
        r.steps,
        vec![
            step(
                2,
                vec![group(
                    And,
                    vec![ck(Who::Me, Ge, "p", 1.0), ck(Who::Me, Le, "q", 0.0)]
                )]
            ),
            step(3, vec![hp(Le, 40.0)]),
        ]
    );
    let notes: Vec<_> = r.notes.iter().map(|n| (n.step, n.text.as_str())).collect();
    assert_eq!(
        notes,
        vec![
            (
                Some(1),
                "Skua ignores this aura check because the step is a multi-aura step"
            ),
            (
                Some(2),
                "Skua ignores this multi-aura check because the step is not a multi-aura step"
            ),
        ],
        "the Skip type is left to skipOnMatch without a note"
    );
}

#[test]
fn json_folds_single_auras_and_reads_skua_fields_exactly() {
    // Several single aura checks become one group, any with OR (Skua's fold).
    let r = json_steps(
        r#"{"skillId":1,"rules":[
            {"type":"Aura","auraName":"A1","value":1,"comparison":"greater"},
            {"type":"Aura","auraName":"A2","value":2,"comparison":"greater","auraTarget":"target"},
            {"type":"Health","value":20,"comparison":"less"}
          ],"ruleOperator":"OR"}"#,
    );
    assert_eq!(
        r.steps,
        vec![any(step(
            1,
            vec![
                hp(Le, 20.0),
                group(
                    Or,
                    vec![ck(Who::Me, Ge, "a1", 1.0), ck(Who::Target, Ge, "a2", 2.0)]
                )
            ]
        ))]
    );
    // Skua compares the strings exactly: "Greater" is not "greater", "Target" not "target".
    let r = json_steps(
        r#"{"skillId":1,"rules":[{"type":"Aura","auraName":"A1","value":1,"comparison":"Greater","auraTarget":"Target"}]}"#,
    );
    assert_eq!(r.steps, vec![step(1, vec![me(Le, "a1", 1.0)])]);
    // A fractional health value is read as Skua reads its text: the whole part, listed.
    let r = json_steps(r#"{"skillId":1,"rules":[{"type":"Health","value":70.5,"comparison":"less"}]}"#);
    assert_eq!(r.steps, vec![step(1, vec![hp(Le, 70.0)])]);
    assert!(!r.notes.is_empty());
    // skillId 10 is refused rather than read as Skua's text would ("10" is slot 1).
    let r = json_steps(r#"{"skillId":10}"#);
    assert!(r.steps.is_empty());
    assert_eq!(r.notes.len(), 1);
}

#[test]
fn json_modes_read_ticks_use_modes_and_file_order() {
    let file = parse_json(
        r#"{
          "Test Lancer": {
            "Solo": {"skillUseMode": "WaitForCooldown", "skillTimeout": 25, "resetComboOnTargetChange": true, "skills": [{"skillId": 1}]},
            "Farm": {"skillTimeout": 30, "skills": [{"skillId": 2}]},
            "Atk": {"skillUseMode": "useifavailable", "skillTimeout": 25, "skillTimeoutMs": 2550, "skills": [{"skillId": 3}]}
          },
          "Test Warden": {"Hero": {"skills": []}}
        }"#,
    )
    .unwrap();
    let modes: Vec<_> = file.rotations.iter().map(|r| (r.mode, r.loop_kind, r.timeout_ms)).collect();
    assert_eq!(
        modes,
        vec![
            (ClassMode::Solo, Loop::WaitForCooldown, 2500),
            (ClassMode::Farm, Loop::UseIfAvailable, 3000),
            (ClassMode::Atk, Loop::WaitForCooldown, 2550),
        ],
        "file order kept; ticks of 100 ms; the ms field wins; Skua's exact use-mode match"
    );
    assert!(file.rotations[0].reset_on_target);
    assert_eq!(file.notes.len(), 1, "an unknown mode is listed: {:?}", file.notes);

    // Export writes ticks, and milliseconds only when ticks cannot hold them.
    let (json, _) = rotation_json(&file.rotations[0]);
    assert_eq!(json["skillTimeout"], 25);
    assert!(json.get("skillTimeoutMs").is_none());
    let (json, _) = rotation_json(&file.rotations[2]);
    assert_eq!(json["skillTimeout"], 26);
    assert_eq!(json["skillTimeoutMs"], 2550);
    let (text, notes) = to_json(&file.rotations);
    assert!(notes.is_empty());
    let again = parse_json(&text).unwrap();
    let shape = |r: &Rotation| (r.class_name.clone(), r.mode, r.loop_kind, r.timeout_ms, r.reset_on_target, r.steps.clone());
    assert_eq!(
        again.rotations.iter().map(shape).collect::<Vec<_>>(),
        file.rotations.iter().map(shape).collect::<Vec<_>>()
    );
}

#[test]
fn export_glues_the_multi_aura_operator_and_lists_what_skua_cannot_hold() {
    let s = step(
        2,
        vec![group(
            Or,
            vec![
                ck(Who::Me, Ge, "p", 1.0),
                ck(Who::Target, Le, "q", 0.0),
                ck(Who::Me, Le, "r", 2.5),
            ],
        )],
    );
    let (text, notes) = steps_text(std::slice::from_ref(&s));
    assert!(notes.is_empty());
    assert_eq!(text, r#"2 MA>"p" 1: MA<"q" 0 TARGET: MA<"r" 2.5"#);
    assert_eq!(parse_steps(&text).0, vec![s]);

    // A self aura followed by another rule gets a word that names no target, so the rule after
    // it is not swallowed.
    let s = step(1, vec![me(Le, "x", 0.0), hp(Le, 30.0)]);
    let (text, _) = steps_text(std::slice::from_ref(&s));
    assert_eq!(text, r#"1 A<"x" 0 SELF H<30%"#);
    assert_eq!(parse_steps(&text), (vec![s], vec![]));

    // BeastQuest-only rules have no Skua form: left out and listed, in text and JSON.
    let s = step(
        3,
        vec![
            Rule::AuraSecsLeft {
                who: Who::Me,
                name: "x".into(),
                op: Ge,
                value: 2.0,
            },
            Rule::Counter {
                name: "c".into(),
                op: Ge,
                value: 1.0,
            },
            Rule::SkillReady { slot: 2 },
            Rule::Hp {
                op: Op::Lt,
                value: 5.0,
                unit: Unit::Pct,
            },
        ],
    );
    let (text, notes) = steps_text(std::slice::from_ref(&s));
    assert_eq!(text, "3");
    assert_eq!(notes.len(), 4, "{notes:?}");
    let mut json_notes = Vec::new();
    let v = skua_json::step_json(&s, &mut json_notes);
    assert_eq!(v, serde_json::json!({"skillId": 3}));
    assert_eq!(json_notes.len(), 4, "{json_notes:?}");
}

#[test]
fn line_form_reads_and_writes_both_loops() {
    let r = parse_line(r#"Solo = Test Lancer = 1 | 2 H<30%S = 25"#).unwrap();
    assert_eq!(r.loop_kind, Loop::WaitForCooldown);
    assert_eq!(r.timeout_ms, 2500);
    assert_eq!(r.to_line().0, "Solo = Test Lancer = 1 | 2 H<30%S = 25");
    let r = parse_line("base = Test Lancer = 3 =  use if  available").unwrap();
    assert_eq!(r.loop_kind, Loop::UseIfAvailable);
    assert_eq!(r.mode, ClassMode::Base);
    assert_eq!(r.to_line().0, "Base = Test Lancer = 3 = Use if Available");
    assert!(parse_line("Hero = Test Lancer = 1").is_err());
    let (rs, notes) = parse_lines("Base = A = 1\n\nnot a line\nFarm = B = 2 = 10");
    assert_eq!(rs.len(), 2);
    assert_eq!(notes.len(), 1);
    assert!(notes[0].text.starts_with("line 3:"));
}

#[test]
fn merge_preview_marks_new_changed_and_same() {
    let a = parse_line("Base = Test Lancer = 1 | 2").unwrap();
    let b = parse_line("Base = test lancer = 1 | 3").unwrap();
    let c = parse_line("Farm = Test Lancer = 1").unwrap();
    let preview = merge_preview(std::slice::from_ref(&a), &[a.clone(), b, c]);
    let kinds: Vec<_> = preview.iter().map(|p| p.2).collect();
    assert_eq!(kinds, vec![MergeKind::Same, MergeKind::Changed, MergeKind::New]);
}

// ---------------------------------------------------------------------------------------------
// SK2: the community file, when there is a copy
// ---------------------------------------------------------------------------------------------

/// Only a file named on purpose: a test never reads the library of whoever runs it.
fn community_copy() -> Option<std::path::PathBuf> {
    std::env::var_os("BQ_SKILLS_FILE").map(Into::into)
}

#[test]
fn library_round_trip() {
    let release = std::env::var("BQ_RELEASE_CHECK").is_ok_and(|v| v == "1");
    let Some(path) = community_copy() else {
        assert!(!release, "the release check needs the community rule file (BQ_SKILLS_FILE)");
        eprintln!("library_round_trip: no copy of the community rule file; skipped");
        return;
    };
    let text = std::fs::read_to_string(&path).expect("a readable rule file");
    let source: Value = serde_json::from_str(&text).unwrap();
    let file = parse_json(&text).unwrap();
    let mut checked = 0;
    for r in &file.rotations {
        let what = format!("{} ({})", r.class_name, r.mode.name());
        // JSON to rules to text to rules.
        let (steps_text, notes) = r.steps_text();
        assert!(notes.is_empty(), "{what}: {notes:?}");
        let (again, notes) = parse_steps(&steps_text);
        assert!(notes.is_empty(), "{what}: {steps_text}: {notes:?}");
        assert_eq!(again, r.steps, "{what}: {steps_text}");
        // Rules to JSON to rules, the timeout in ticks.
        let (json, notes) = rotation_json(r);
        assert!(notes.is_empty(), "{what}: {notes:?}");
        let original = &source[&r.class_name][r.mode.name()];
        if original.get("skillTimeoutMs").is_none() {
            assert_eq!(json["skillTimeout"], original["skillTimeout"], "{what}: ticks");
        }
        let (whole, _) = to_json(std::slice::from_ref(r));
        let back = parse_json(&whole).unwrap();
        assert_eq!(back.rotations.len(), 1);
        let b = &back.rotations[0];
        assert_eq!(
            (&b.steps, b.loop_kind, b.timeout_ms, b.reset_on_target),
            (&r.steps, r.loop_kind, r.timeout_ms, r.reset_on_target),
            "{what}"
        );
        checked += 1;
    }
    let notes: Vec<String> = file.all_notes().map(ToString::to_string).collect();
    eprintln!(
        "library_round_trip: {checked} class modes round-tripped, {} notes",
        notes.len()
    );
    for n in notes.iter().take(20) {
        eprintln!("  {n}");
    }
    assert!(checked > 0);
}
