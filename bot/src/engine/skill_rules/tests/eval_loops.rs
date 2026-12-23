//! RF 5.5 (the evaluator table, SK3) and 5.6 (the loops, SK4, SK15, SK16).

use super::*;
use crate::engine::skill_rules::eval::{StepResult, holds};
use crate::engine::skill_rules::state::{AuraValue, PartyMember, SlotState};
use std::cell::Cell;
use std::collections::HashMap;

use Op::{Ge, Le};

/// A full, alive player with a target and every skill ready.
fn rs() -> RuleState {
    let mut s = RuleState {
        class_name: "Test Lancer".into(),
        alive: true,
        hp: 100,
        max_hp: 100,
        mp: 100,
        max_mp: 100,
        has_target: true,
        target_key: Some("7:3:Enter:Training Dummy".into()),
        ..RuleState::default()
    };
    for slot in &mut s.slots {
        *slot = SlotState {
            usable: true,
            cd_left_ms: 0,
            is_ok: true,
            name: String::new(),
        };
    }
    s
}

fn with_aura(mut s: RuleState, who: Who, name: &str, rule: f64) -> RuleState {
    let v = AuraValue {
        rule,
        legacy: rule.ceil() as i32,
        secs_left: None,
    };
    match who {
        Who::Me => s.self_auras.insert(name.to_string(), v),
        Who::Target => s.target_auras.insert(name.to_string(), v),
    };
    s
}

fn verdict(text: &str, state: &RuleState, usable: bool) -> Verdict {
    let (steps, notes) = parse_steps(text);
    assert!(notes.is_empty(), "{text}: {notes:?}");
    match evaluate(&steps[0], state, usable, &HashMap::new()) {
        StepResult::Done(v) => v,
        other => panic!("{text}: {other:?}"),
    }
}

// ---------------------------------------------------------------------------------------------
// SK3: the evaluator table
// ---------------------------------------------------------------------------------------------

#[test]
fn eval_health_at_exactly_the_value_holds() {
    let s = RuleState { hp: 30, ..rs() };
    assert_eq!(verdict("4 H<30%", &s, true), Verdict::Use);
    let s = RuleState { hp: 31, ..rs() };
    assert_eq!(verdict("4 H<30%", &s, true), Verdict::No);
    // The percent is truncated as Skua does: 30.9 percent is 30.
    let s = RuleState { hp: 309, max_hp: 1000, ..rs() };
    assert_eq!(verdict("4 H<30%", &s, true), Verdict::Use);
    assert_eq!(verdict("4 H>31%", &s, true), Verdict::No);
}

#[test]
fn eval_hp_zero_and_a_dead_player_give_no() {
    let dead = RuleState { hp: 0, alive: false, ..rs() };
    assert_eq!(verdict("4 H<99%", &dead, true), Verdict::No);
    // A dead player gives no even when the step would skip.
    assert_eq!(verdict("4 H<99%S", &dead, true), Verdict::No);
    // HP 0 fails a health rule even when the state still reads alive.
    let zero = RuleState { hp: 0, ..rs() };
    assert!(!holds(&hp(Le, 99.0), &zero, &HashMap::new()));
    assert!(!holds(&hp_abs(Le, 99.0), &zero, &HashMap::new()));
    // A step with no rule is used whenever it is reached, as Skua's None.
    assert_eq!(verdict("4", &dead, true), Verdict::Use);
}

#[test]
fn eval_mana_percent_needs_a_max() {
    let s = RuleState { max_mp: 0, mp: 50, ..rs() };
    assert_eq!(verdict("4 M>10%", &s, true), Verdict::No);
    assert_eq!(verdict("4 M>10#", &s, true), Verdict::Use);
}

#[test]
fn eval_target_aura_without_a_target_reads_zero() {
    let s = with_aura(RuleState { has_target: false, ..rs() }, Who::Target, "x", 3.0);
    assert_eq!(verdict(r#"4 A<"x" 0 TARGET"#, &s, true), Verdict::Use);
    assert_eq!(verdict(r#"4 A>"x" 1 TARGET"#, &s, true), Verdict::No);
}

#[test]
fn eval_multi_aura_and_is_false_when_one_check_fails() {
    let s = with_aura(with_aura(rs(), Who::Me, "x", 1.0), Who::Me, "y", 0.5);
    assert_eq!(verdict(r#"4 MA>"x" 1 & MA<"y" 0"#, &s, true), Verdict::No);
    assert_eq!(verdict(r#"4 MA>"x" 1 : MA<"y" 0"#, &s, true), Verdict::Use);
    // Names match in any case; the value compares as Skua's single-precision number.
    let s = with_aura(rs(), Who::Me, "ix - verdict", 0.5);
    assert_eq!(verdict(r#"4 A>"IX - Verdict" 0.5"#, &s, true), Verdict::Use);
}

#[test]
fn eval_and_step_skips_or_stops_at_the_first_failing_rule() {
    let s = RuleState { hp: 80, mp: 100, ..rs() };
    // RF's row writes the flag inside the text ("H<50%S M>20%"); Skua reads the flag from the
    // last character only, so the row is built from the model.
    let flagged = skip(step(4, vec![hp(Le, 50.0), mp(Ge, 20.0)]));
    let plain = step(4, vec![hp(Le, 50.0), mp(Ge, 20.0)]);
    let e = |st: &Step| evaluate(st, &s, true, &HashMap::new());
    assert_eq!(e(&flagged), StepResult::Done(Verdict::Skip));
    assert_eq!(e(&plain), StepResult::Done(Verdict::No));
    assert_eq!(verdict("4 H<50% M>20%S", &s, true), Verdict::Skip);
}

#[test]
fn eval_or_step() {
    let s = RuleState { hp: 90, mp: 60, ..rs() };
    assert_eq!(verdict("4 H<30% OR M>50%", &s, true), Verdict::Use);
    let s = RuleState { hp: 90, mp: 10, ..rs() };
    assert_eq!(verdict("4 H<30% OR M>50%", &s, true), Verdict::No);
    assert_eq!(verdict("4 H<30% OR M>50%S", &s, true), Verdict::Skip);
    // Only waits: used.
    let only_waits = any(step(4, vec![wait(0)]));
    assert_eq!(
        evaluate(&only_waits, &s, true, &HashMap::new()),
        StepResult::Done(Verdict::Use)
    );
}

#[test]
fn eval_skip_only_step_follows_usability() {
    let s = rs();
    assert_eq!(verdict("3S", &s, false), Verdict::Skip);
    assert_eq!(verdict("3S", &s, true), Verdict::Use);
    // Without the flag an unusable step is still evaluated (Wait for Cooldown waits for it).
    assert_eq!(verdict("3", &s, false), Verdict::Use);
}

#[test]
fn eval_party_health_reads_any_living_player_in_the_cell() {
    let mut s = rs();
    s.party = vec![
        PartyMember { hp: 0, max_hp: 100 },
        PartyMember { hp: 900, max_hp: 1000 },
        PartyMember { hp: 300, max_hp: 0 },
    ];
    assert_eq!(verdict("1 PH<90%", &s, true), Verdict::Use);
    assert_eq!(verdict("1 PH<89%", &s, true), Verdict::No, "the dead and maxless are passed over");
    assert_eq!(verdict("1 PH<300#", &s, true), Verdict::Use, "abs reads a player without a max");
    s.party.clear();
    assert_eq!(verdict("1 PH>0%", &s, true), Verdict::No);
}

#[test]
fn eval_beastquest_only_rules() {
    let mut s = rs();
    s.self_auras.insert(
        "focus".into(),
        AuraValue {
            rule: 2.0,
            legacy: 2,
            secs_left: Some(3.5),
        },
    );
    s.self_auras.insert(
        "aegis".into(),
        AuraValue {
            rule: 1.0,
            legacy: 1,
            secs_left: None,
        },
    );
    let left = |name: &str, op, value| Rule::AuraSecsLeft {
        who: Who::Me,
        name: name.into(),
        op,
        value,
    };
    let c = HashMap::new();
    assert!(holds(&left("Focus", Le, 4.0), &s, &c));
    assert!(holds(&left("aegis", Ge, 9999.0), &s, &c), "no end counts 9999");
    assert!(holds(&left("absent", Le, 0.0), &s, &c), "absent counts 0");
    s.slots[2].usable = false;
    assert!(!holds(&Rule::SkillReady { slot: 2 }, &s, &c));
    let counters = HashMap::from([("hits".to_string(), 3)]);
    assert!(holds(
        &Rule::Counter {
            name: " Hits ".into(),
            op: Ge,
            value: 3.0
        },
        &s,
        &counters
    ));
    // A loose check reads the older number with spaces, dashes and case ignored.
    s.self_auras.insert(
        "fire-ball".into(),
        AuraValue {
            rule: 3.0,
            legacy: 1,
            secs_left: None,
        },
    );
    let loose = Rule::Aura(AuraCheck {
        matching: AuraMatch::Loose,
        ..ck(Who::Me, Ge, "Fire Ball", 1.0)
    });
    assert!(holds(&loose, &s, &c));
    assert!(!holds(&me(Ge, "fire ball", 1.0), &s, &c), "exact needs the full name");
}

// ---------------------------------------------------------------------------------------------
// SK4: the loops
// ---------------------------------------------------------------------------------------------

/// A clock that only moves when told, and counts any sleep asked of it.
struct FakeClock {
    now: Cell<u64>,
    sleeps: Cell<u32>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            now: Cell::new(1_000),
            sleeps: Cell::new(0),
        }
    }

    fn advance(&self, ms: u64) {
        self.now.set(self.now.get() + ms);
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.now.get()
    }

    fn sleep_ms(&self, _ms: u64) {
        self.sleeps.set(self.sleeps.get() + 1);
    }
}

fn key() -> RotationKey {
    RotationKey {
        source: "test".into(),
        class: "test lancer".into(),
        mode: Some(ClassMode::Base),
    }
}

fn rot(loop_kind: Loop, text: &str) -> Rotation {
    let (steps, notes) = parse_steps(text);
    assert!(notes.is_empty(), "{text}: {notes:?}");
    rotation(loop_kind, steps)
}

fn tick(l: &mut LoopState, r: &Rotation, s: &RuleState, clock: &FakeClock) -> Choice {
    l.tick(r, &key(), s, &Switches::default(), clock).choice
}

fn picks(l: &mut LoopState, r: &Rotation, s: &RuleState, clock: &FakeClock, n: usize) -> Vec<Option<usize>> {
    (0..n).map(|_| tick(l, r, s, clock).slot()).collect()
}

#[test]
fn use_if_available_one_round() {
    let r = rot(Loop::UseIfAvailable, "1 | 2 | 3");
    let mut s = rs();
    s.slots[2].usable = false;
    s.slots[2].cd_left_ms = 40;
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(picks(&mut l, &r, &s, &clock, 4), vec![Some(1), Some(3), Some(1), Some(3)]);
    // Nothing usable: back where it started, waiting for the soonest cooldown (at most 100 ms).
    for slot in &mut s.slots {
        slot.usable = false;
    }
    let before = l.cursor();
    assert_eq!(
        tick(&mut l, &r, &s, &clock),
        Choice::Wait {
            until_ms: clock.now_ms() + 40
        }
    );
    assert_eq!(l.cursor(), before);
    s.slots[2].cd_left_ms = 0;
    assert_eq!(
        tick(&mut l, &r, &s, &clock),
        Choice::Wait {
            until_ms: clock.now_ms() + loops::ROUND_WAIT_MS
        }
    );
}

#[test]
fn use_if_available_steps_that_say_no_pass_the_turn_on() {
    let r = rot(Loop::UseIfAvailable, "1 H<10% | 2 | 3");
    let s = rs();
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(picks(&mut l, &r, &s, &clock, 3), vec![Some(2), Some(3), Some(2)]);
}

#[test]
fn unusable_step_skips_its_wait() {
    let r = rot(Loop::UseIfAvailable, "2 WW5000 | 3");
    let mut s = rs();
    s.slots[2].usable = false;
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Use(3));
    assert!(!l.has_pending_wait(), "an unusable step's rules are never read");
}

#[test]
fn wait_rule_holds_the_step_without_sleeping_then_goes_on() {
    let r = rot(Loop::UseIfAvailable, "1 WW1500 H<50% | 2");
    let s = RuleState { hp: 40, ..rs() };
    let clock = FakeClock::new();
    let start = clock.now_ms();
    let mut l = LoopState::default();
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Wait { until_ms: start + 1500 });
    clock.advance(1000);
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Wait { until_ms: start + 1500 });
    clock.advance(500);
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Use(1));
    // After the wait a rule that fails passes the round on to the next step.
    let s = RuleState { hp: 90, ..rs() };
    let mut l = LoopState::default();
    let _ = tick(&mut l, &r, &s, &clock);
    clock.advance(1500);
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Use(2));
    assert_eq!(clock.sleeps.get(), 0);
}

#[test]
fn waits_are_capped_at_60_seconds() {
    let (steps, notes) = parse_steps("1 WW90000");
    assert_eq!(notes.len(), 1, "the cap is listed: {notes:?}");
    let r = rotation(Loop::UseIfAvailable, steps);
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(
        tick(&mut l, &r, &rs(), &clock),
        Choice::Wait {
            until_ms: clock.now_ms() + 60_000
        }
    );
}

#[test]
fn wait_for_cooldown_cursor_advances_on_no() {
    let r = rot(Loop::WaitForCooldown, "1 H<10% | 2 | 3");
    let s = rs();
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Nothing, "step 1 lost its turn");
    assert_eq!(l.cursor(), 1);
    assert_eq!(picks(&mut l, &r, &s, &clock, 3), vec![Some(2), Some(3), None]);
}

#[test]
fn skip_runs_next_same_tick() {
    let r = rot(Loop::WaitForCooldown, "1S | 2 H<10%S | 3");
    let mut s = rs();
    s.slots[1].usable = false;
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Use(3));
    // At most one round: every step skipping ends the tick with nothing.
    let r = rot(Loop::WaitForCooldown, "1S | 2S");
    s.slots[2].usable = false;
    let mut l = LoopState::default();
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Nothing);
    assert_eq!(l.cursor(), 0, "a full round");
}

#[test]
fn wait_for_cooldown_holds_a_cooling_skill_then_uses_it() {
    let r = rot(Loop::WaitForCooldown, "1 | 2");
    let mut s = rs();
    s.slots[1].usable = false;
    s.slots[1].cd_left_ms = 300;
    let clock = FakeClock::new();
    let start = clock.now_ms();
    let mut l = LoopState::default();
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Wait { until_ms: start + 300 });
    assert!(l.is_holding());
    clock.advance(200);
    s.slots[1].cd_left_ms = 100;
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Wait { until_ms: start + 300 });
    clock.advance(100);
    s.slots[1].usable = true;
    s.slots[1].cd_left_ms = 0;
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Use(1));
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Use(2));
}

#[test]
fn cooldown_wait_capped() {
    let clock = FakeClock::new();
    let mut s = rs();
    s.slots[1].usable = false;
    s.slots[1].cd_left_ms = 120_000;
    for (timeout, cap) in [(0, 30_000), (500, 500), (90_000, 30_000)] {
        let mut r = rot(Loop::WaitForCooldown, "1 | 2");
        r.timeout_ms = timeout;
        let mut l = LoopState::default();
        let start = clock.now_ms();
        assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Wait { until_ms: start + cap });
        clock.advance(cap - 1);
        assert!(matches!(tick(&mut l, &r, &s, &clock), Choice::Wait { .. }));
        clock.advance(1);
        assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Nothing, "dropped at {cap} ms");
        assert!(!l.is_holding());
        assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Use(2));
    }
}

#[test]
fn a_skill_held_up_by_something_else_is_not_waited_for() {
    let r = rot(Loop::WaitForCooldown, "1 | 2");
    let mut s = rs();
    s.slots[1].usable = false;
    s.slots[1].cd_left_ms = 0;
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Nothing);
    assert!(!l.is_holding());
    assert_eq!(tick(&mut l, &r, &s, &clock), Choice::Use(2));
}

#[test]
fn skua_loops_take_turns_only_after_the_global_cooldown() {
    let r = rot(Loop::WaitForCooldown, "1 H<10% | 2");
    let s = RuleState { gcd_ms: 250, ..rs() };
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(
        tick(&mut l, &r, &s, &clock),
        Choice::Wait {
            until_ms: clock.now_ms() + 250
        }
    );
    assert_eq!(l.cursor(), 0, "no step lost its turn to the global cooldown");
}

#[test]
fn reset_on_new_target_key() {
    let mut r = rot(Loop::UseIfAvailable, "1 | 2 | 3");
    r.reset_on_target = true;
    let a = rs();
    let b = RuleState {
        target_key: Some("7:4:Enter:Training Dummy".into()),
        ..rs()
    };
    let none = RuleState {
        has_target: false,
        target_key: None,
        ..rs()
    };
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(picks(&mut l, &r, &a, &clock, 2), vec![Some(1), Some(2)]);
    assert_eq!(tick(&mut l, &r, &b, &clock), Choice::Use(1), "a new key restarts");
    assert_eq!(tick(&mut l, &r, &b, &clock), Choice::Use(2));
    assert_eq!(tick(&mut l, &r, &none, &clock), Choice::Nothing);
    assert_eq!(tick(&mut l, &r, &b, &clock), Choice::Use(1), "losing the target restarts");
    // Without the setting the cursor carries on.
    r.reset_on_target = false;
    let mut l = LoopState::default();
    assert_eq!(picks(&mut l, &r, &a, &clock, 2), vec![Some(1), Some(2)]);
    assert_eq!(tick(&mut l, &r, &b, &clock), Choice::Use(3));
}

#[test]
fn death_restarts_the_rotation() {
    let r = rot(Loop::UseIfAvailable, "1 | 2 | 3");
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(picks(&mut l, &r, &rs(), &clock, 2), vec![Some(1), Some(2)]);
    let dead = RuleState { hp: 0, alive: false, ..rs() };
    assert_eq!(tick(&mut l, &r, &dead, &clock), Choice::Nothing);
    assert_eq!(tick(&mut l, &r, &rs(), &clock), Choice::Use(1));
}

#[test]
fn a_different_rotation_starts_from_step_one() {
    let r = rot(Loop::UseIfAvailable, "1 | 2 | 3");
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(picks(&mut l, &r, &rs(), &clock, 2), vec![Some(1), Some(2)]);
    let other = RotationKey {
        mode: Some(ClassMode::Solo),
        ..key()
    };
    let t = l.tick(&r, &other, &rs(), &Switches::default(), &clock);
    assert_eq!(t.choice, Choice::Use(1));
}

#[test]
fn rank_locked_skills_are_never_used() {
    let r = rot(Loop::UseIfAvailable, "1 | 2");
    let mut s = rs();
    s.slots[1].is_ok = false;
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    assert_eq!(picks(&mut l, &r, &s, &clock, 3), vec![Some(2), Some(2), Some(2)]);
    let r = rot(Loop::WaitForCooldown, "1 | 2");
    let mut l = LoopState::default();
    assert_eq!(picks(&mut l, &r, &s, &clock, 2), vec![None, Some(2)]);
    assert!(!l.is_holding());
}

#[test]
fn no_sleep_calls_with_wait() {
    let r = rot(Loop::WaitForCooldown, "1 WW5000 | 2");
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    for _ in 0..1_000 {
        let _ = tick(&mut l, &r, &rs(), &clock);
        clock.advance(7);
    }
    assert_eq!(clock.sleeps.get(), 0, "the chooser asked the clock to sleep");
}

#[test]
fn thousand_chooses_under_50ms() {
    let r = rot(Loop::UseIfAvailable, "1 WW5000 H<50% | 2 MA>\"x\" 1 & MA<\"y\" 0 | 3");
    let s = with_aura(rs(), Who::Me, "x", 2.0);
    let clock = FakeClock::new();
    let mut l = LoopState::default();
    let started = std::time::Instant::now();
    for _ in 0..1_000 {
        std::hint::black_box(tick(&mut l, &r, &s, &clock));
    }
    let took = started.elapsed();
    // RF sets 50 ms for a release build; an unoptimised test build gets five times that.
    let limit = if cfg!(debug_assertions) { 250 } else { 50 };
    assert!(took.as_millis() < limit, "1000 chooses took {took:?}");
}

// ---------------------------------------------------------------------------------------------
// SK15: no loop uses a skill during a counter attack, and nothing moves
// ---------------------------------------------------------------------------------------------

#[test]
fn counter_attack_pauses_all_loops() {
    let clock = FakeClock::new();
    let calm = rs();
    let counter = RuleState {
        counter_attack: true,
        ..rs()
    };
    for kind in [Loop::UseIfAvailable, Loop::WaitForCooldown] {
        let r = rot(kind, "1 | 2 | 3");
        let mut l = LoopState::default();
        assert_eq!(tick(&mut l, &r, &calm, &clock), Choice::Use(1));
        let cursor = l.cursor();
        for _ in 0..5 {
            assert_eq!(tick(&mut l, &r, &counter, &clock), Choice::Nothing, "{kind:?}");
            assert_eq!(l.cursor(), cursor, "{kind:?}: the cursor moved");
        }
        assert_eq!(tick(&mut l, &r, &calm, &clock), Choice::Use(2), "{kind:?}");
    }
    // A pending wait keeps counting through the counter attack.
    let r = rot(Loop::UseIfAvailable, "1 WW1000 | 2");
    let mut l = LoopState::default();
    assert!(matches!(tick(&mut l, &r, &calm, &clock), Choice::Wait { .. }));
    clock.advance(600);
    assert_eq!(tick(&mut l, &r, &counter, &clock), Choice::Nothing);
    clock.advance(400);
    assert_eq!(tick(&mut l, &r, &calm, &clock), Choice::Use(1));

    // BeastQuest's own Rotating and Priority loops, through the shared chooser.
    for mode in [
        crate::engine::smart_combat::RotationMode::Rotating,
        crate::engine::smart_combat::RotationMode::Priority,
    ] {
        let profile = crate::engine::smart_combat::SmartClassProfile {
            name: "Test Lancer".into(),
            mode,
            rules: vec![crate::engine::smart_combat::SmartRule {
                skill_idx: 3,
                ..Default::default()
            }],
            ..Default::default()
        };
        let profiles = vec![profile];
        let mut smart = crate::engine::smart_combat::SmartCombatState::default();
        let host = host_json(r#""className":"Test Lancer","hasTarget":true,"ready":[true,true,true,true,true,true]"#);
        let community = CommunitySkills::default();
        let choose = |smart: &mut _, counter| {
            super::super::choose(smart, &profiles, &community, &host, counter, &Switches::default(), &clock)
                .0
                .choice
        };
        let index_before = smart.skill_index;
        assert_eq!(choose(&mut smart, true), Choice::Nothing, "{mode:?}");
        assert_eq!(smart.skill_index, index_before);
        assert_eq!(choose(&mut smart, false), Choice::Use(3), "{mode:?}");
    }
}

fn host_json(fields: &str) -> HostCombatState {
    HostCombatState::parse(&format!("{{{fields}}}")).unwrap()
}

// ---------------------------------------------------------------------------------------------
// Switches (engine half of SK6 and SK16)
// ---------------------------------------------------------------------------------------------

#[test]
fn switched_off_slots_are_never_evaluated_or_used() {
    let clock = FakeClock::new();
    let mut off2 = Switches::default();
    off2.0[2] = false;
    for kind in [Loop::UseIfAvailable, Loop::WaitForCooldown] {
        let r = rot(kind, "2 WW5000 | 3");
        let mut l = LoopState::default();
        for _ in 0..4 {
            let t = l.tick(&r, &key(), &rs(), &off2, &clock);
            assert_eq!(t.choice, Choice::Use(3), "{kind:?}");
            assert!(!l.has_pending_wait(), "{kind:?}: a switched-off step was evaluated");
        }
    }
}

#[test]
fn all_off_auto_attack_only() {
    let clock = FakeClock::new();
    let r = rot(Loop::UseIfAvailable, "0 | 1 | 2 | 3 | 4");
    let mut only_auto = Switches([false; 6]);
    only_auto.0[0] = true;
    let mut l = LoopState::default();
    for _ in 0..6 {
        assert_eq!(l.tick(&r, &key(), &rs(), &only_auto, &clock).choice, Choice::Use(0));
    }
    let all_off = Switches([false; 6]);
    assert!(all_off.all_off());
    let mut l = LoopState::default();
    for _ in 0..3 {
        assert!(l.tick(&r, &key(), &rs(), &all_off, &clock).choice.slot().is_none());
    }
    // BeastQuest's own profiles see an off slot as not ready.
    let profiles = vec![];
    let mut smart = crate::engine::smart_combat::SmartCombatState::default();
    let host = host_json(r#""className":"Nobody","hasTarget":true,"ready":[true,true,true,true,true,true]"#);
    let community = CommunitySkills::default();
    for _ in 0..5 {
        let (t, source) = super::super::choose(
            &mut smart,
            &profiles,
            &community,
            &host,
            false,
            &only_auto,
            &clock,
        );
        assert_eq!(source, Source::Generic);
        assert_eq!(t.choice, Choice::Use(0));
    }
}

#[test]
fn slot_0_off_cancels_the_auto_attack_after_each_target_change() {
    let clock = FakeClock::new();
    let r = rot(Loop::UseIfAvailable, "1 | 2");
    let mut off0 = Switches::default();
    off0.0[0] = false;
    let a = rs();
    let b = RuleState {
        target_key: Some("7:9:Enter:Training Dummy".into()),
        ..rs()
    };
    let none = RuleState {
        has_target: false,
        target_key: None,
        ..rs()
    };
    let mut l = LoopState::default();
    let cancels: Vec<bool> = [&a, &a, &b, &b, &none, &b]
        .iter()
        .map(|s| l.tick(&r, &key(), s, &off0, &clock).cancel_auto_attack)
        .collect();
    assert_eq!(cancels, vec![true, false, true, false, false, true]);
    // With slot 0 on nothing is cancelled.
    let mut l = LoopState::default();
    assert!(!l.tick(&r, &key(), &a, &Switches::default(), &clock).cancel_auto_attack);
}
