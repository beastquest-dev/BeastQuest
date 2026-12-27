//! Tests for the skill rules. Every fixture is written for these tests: invented class and aura
//! names that keep the forms of RF's golden table (5.4), and the names of BeastQuest's own
//! built-in profiles. The community file is never part of the repository; `library_round_trip`
//! reads the person's own copy when there is one.

mod eval_loops;
mod golden;
mod lookup_state;
mod suggest;

use super::*;

pub(super) fn ck(who: Who, op: Op, name: &str, value: f64) -> AuraCheck {
    AuraCheck {
        who,
        op,
        name: name.to_string(),
        value,
        matching: AuraMatch::Exact,
    }
}

pub(super) fn me(op: Op, name: &str, value: f64) -> Rule {
    Rule::Aura(ck(Who::Me, op, name, value))
}

pub(super) fn tgt(op: Op, name: &str, value: f64) -> Rule {
    Rule::Aura(ck(Who::Target, op, name, value))
}

pub(super) fn group(join: Join, checks: Vec<AuraCheck>) -> Rule {
    Rule::AuraGroup { join, checks }
}

pub(super) fn hp(op: Op, value: f64) -> Rule {
    Rule::Hp {
        op,
        value,
        unit: Unit::Pct,
    }
}

pub(super) fn hp_abs(op: Op, value: f64) -> Rule {
    Rule::Hp {
        op,
        value,
        unit: Unit::Abs,
    }
}

pub(super) fn mp(op: Op, value: f64) -> Rule {
    Rule::Mp {
        op,
        value,
        unit: Unit::Pct,
    }
}

pub(super) fn mp_abs(op: Op, value: f64) -> Rule {
    Rule::Mp {
        op,
        value,
        unit: Unit::Abs,
    }
}

pub(super) fn wait(ms: u32) -> Rule {
    Rule::Wait { ms }
}

pub(super) fn step(slot: usize, rules: Vec<Rule>) -> Step {
    Step {
        slot,
        any: false,
        skip: false,
        rules,
    }
}

pub(super) fn skip(mut s: Step) -> Step {
    s.skip = true;
    s
}

pub(super) fn any(mut s: Step) -> Step {
    s.any = true;
    s
}

pub(super) fn rotation(loop_kind: Loop, steps: Vec<Step>) -> Rotation {
    Rotation {
        class_name: "Test Lancer".into(),
        mode: ClassMode::Base,
        loop_kind,
        timeout_ms: model::DEFAULT_TIMEOUT_MS,
        reset_on_target: false,
        steps,
        notes: Vec::new(),
    }
}

/// A scratch folder under the system's temporary folder, empty.
pub(super) fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bq-skill-rules-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The module's own source files, for the text scans.
pub(super) const SOURCES: &[(&str, &str)] = &[
    ("mod.rs", include_str!("../mod.rs")),
    ("model.rs", include_str!("../model.rs")),
    ("parse.rs", include_str!("../parse.rs")),
    ("text.rs", include_str!("../text.rs")),
    ("skua_json.rs", include_str!("../skua_json.rs")),
    ("state.rs", include_str!("../state.rs")),
    ("eval.rs", include_str!("../eval.rs")),
    ("loops.rs", include_str!("../loops.rs")),
    ("community.rs", include_str!("../community.rs")),
];

#[test]
fn skill_rules_opens_no_network_path_and_never_sleeps() {
    for (file, source) in SOURCES {
        for word in [
            "reqwest",
            "TcpStream",
            "TcpListener",
            "UdpSocket",
            "ureq",
            "hyper",
            "std::net",
            "http://",
            "https://",
            "Command::new",
            "fs::write",
            "File::create",
        ] {
            assert!(!source.contains(word), "{file} mentions {word}");
        }
    }
    // The only sleep is the real clock's, which the loops never call (SK4).
    for (file, source) in SOURCES {
        let sleeps =
            source.matches("thread::sleep").count() + source.matches("clock::sleep(").count();
        let allowed = usize::from(*file == "loops.rs");
        assert_eq!(sleeps, allowed, "{file} sleeps");
    }
    let loops = include_str!("../loops.rs");
    let body = &loops[loops.find("impl LoopState").unwrap()..];
    assert!(!body.contains("sleep_ms("), "the loop state calls the clock's sleep");
}

/// SK14: no text of this feature holds an em dash or the old product names.
#[test]
fn feature_text_has_no_em_dash_or_old_names() {
    let mut texts: Vec<(&str, &str)> = SOURCES.to_vec();
    texts.push(("state_reader", include_str!("../../../../../host/as3/grimlite/host/StateReader.as")));
    for (file, source) in texts {
        assert!(!source.contains('\u{2014}'), "{file} holds an em dash");
        if file == "state_reader" {
            // The host's package path is a code name; its comments and strings are checked below.
            let body = &source[source.find("public class StateReader").unwrap()..];
            assert!(!body.to_lowercase().contains("grimoire"), "{file}");
            continue;
        }
        let lower = source.to_lowercase();
        assert!(!lower.contains("grimoire"), "{file} names the old product");
        assert!(!lower.contains("grimlite"), "{file} names the old product");
    }
}
