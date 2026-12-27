//! The whole-run watch: two clocks, the named causes, their tags, kill attribution, holds,
//! recovery moves, the per-script switches, and no game call. Every test runs on a fake clock
//! with one check per second unless it says otherwise.

use super::*;
use crate::gbot::BotConfig;
use crate::handlers::progress_signals::{Refusal, ServerText};
use std::cell::{Cell, RefCell};
use std::sync::mpsc;

const MIN: u64 = 60;

struct Rig {
    t: ProgressTracker,
    start: Instant,
    at: Cell<u64>,
    obs: RefCell<Observation>,
    pending: RefCell<Vec<Refusal>>,
}

impl Rig {
    fn new(plan: Option<Arc<RunPlan>>) -> Self {
        let start = Instant::now();
        let t = ProgressTracker::default();
        t.start("t", 3, plan, start);
        let rig = Self {
            t,
            start,
            at: Cell::new(0),
            obs: RefCell::new(Observation {
                logged_in: true,
                map: "field".into(),
                cell: "Enter".into(),
                ..Default::default()
            }),
            pending: RefCell::new(Vec::new()),
        };
        // The first check at 0 s is what later checks compare with.
        assert!(rig.check().is_none());
        rig
    }

    fn gbot() -> Self {
        Self::new(None)
    }

    fn chain() -> Self {
        Self::new(Some(Arc::new(RunPlan {
            name: "c".into(),
            story_lines: 1,
            entries: vec![None, None, None],
            ..Default::default()
        })))
    }

    fn goal(self, name: &str, qty: i64) -> Self {
        self.t.set_goals(vec![GoalTarget {
            name: name.into(),
            qty,
        }]);
        self
    }

    fn hunting(&self, monster: &str) {
        let _ = self.t.enter(
            0,
            &BotCommand::Kill {
                monster: monster.into(),
                hunt: false,
            },
            self.now(),
        );
    }

    fn now(&self) -> Instant {
        self.start + Duration::from_secs(self.at.get())
    }

    fn check(&self) -> Option<Stall> {
        self.t.watch(&|| self.now(), &|| {
            let mut o = self.obs.borrow().clone();
            o.refusals = std::mem::take(&mut *self.pending.borrow_mut());
            o
        })
    }

    /// Runs `secs` checks one second apart, calling `each` (with the time in seconds) before
    /// each one. Returns the first stall and when it came.
    fn run_with(&self, secs: u64, mut each: impl FnMut(&Self, u64)) -> Option<(u64, Stall)> {
        for _ in 0..secs {
            self.at.set(self.at.get() + 1);
            each(self, self.at.get());
            if let Some(s) = self.check() {
                return Some((self.at.get(), s));
            }
        }
        None
    }

    fn run(&self, secs: u64) -> Option<(u64, Stall)> {
        self.run_with(secs, |_, _| {})
    }

    fn set(&self, f: impl FnOnce(&mut Observation)) {
        f(&mut self.obs.borrow_mut());
    }

    fn refuse(&self, r: Refusal) {
        self.pending.borrow_mut().push(r);
    }
}

fn cause(got: &Option<(u64, Stall)>) -> Option<(u64, StallCause)> {
    got.as_ref().map(|(t, s)| (*t, s.info.cause))
}

fn hit(o: &mut Observation) {
    o.counts.own_hits += 1;
}

/// A kill of the hunted monster, with its hit, gold and XP.
fn kill(o: &mut Observation) {
    o.counts.own_hits += 1;
    o.counts.kills += 1;
    o.counts.gold_xp += 1;
    o.xp += 10;
    o.gold += 5;
}

// ---------------------------------------------------------------- outcome 1: two clocks

#[test]
fn the_wrong_monster_all_night_is_reported_stalled() {
    // Hits every second and a kill every 10 seconds, with XP and gold; the goal item stays at 0.
    let r = Rig::gbot().goal("fang", 10);
    r.hunting("frogzard");
    let got = r.run_with(8 * 60 * MIN, |r, s| {
        r.set(|o| {
            hit(o);
            if s % 10 == 0 {
                kill(o);
            }
        })
    });
    // 120 kills in 20 minutes is under the kill limit: the 20 minutes ended it.
    assert_eq!(cause(&got), Some((20 * MIN, StallCause::KillsWithoutGoal)));
    let (_, s) = got.unwrap();
    assert!(!s.stops_run, "a plain script keeps going with a warning");
    assert!(
        s.snapshot
            .warning
            .as_deref()
            .unwrap_or("")
            .contains("goal does not move")
    );
}

#[test]
fn only_goal_changes_reset_the_goal_clock() {
    type Step = fn(&mut Observation);
    let goal_steps: [(&str, Step); 4] = [
        ("a goal item", |o| o.counts.goal_gains += 1),
        ("a quest accepted or turned in", |o| {
            o.counts.quest_changes += 1
        }),
        ("a quest became ready", |o| o.quests += 1),
        ("a new map", |o| o.map.push('x')),
    ];
    for (name, step) in goal_steps {
        // Activity every second; the goal moves every 19 minutes.
        let r = Rig::gbot().goal("fang", 10);
        let got = r.run_with(2 * 60 * MIN, |r, s| {
            r.set(|o| {
                hit(o);
                if s % (19 * MIN) == 0 {
                    step(o)
                }
            })
        });
        assert_eq!(cause(&got), None, "{name} is goal progress");
    }
    let activity_steps: [(&str, Step); 5] = [
        ("a hit", hit),
        ("a kill", |o| o.counts.kills += 1),
        ("gold and XP paid", |o| o.counts.gold_xp += 1),
        ("XP and gold rising", |o| {
            o.xp += 1;
            o.gold += 1
        }),
        ("a cell move", |o| o.cell.push('x')),
    ];
    for (name, step) in activity_steps {
        // In a hunt step, any activity with no goal change ends at the goal window.
        let r = Rig::gbot().goal("fang", 10);
        r.hunting("frogzard");
        let got = r.run_with(2 * 60 * MIN, |r, s| {
            r.set(|o| {
                if s % MIN == 0 {
                    step(o)
                }
            })
        });
        assert_eq!(
            cause(&got),
            Some((20 * MIN, StallCause::KillsWithoutGoal)),
            "{name} is activity only"
        );
    }
}

#[test]
fn without_a_known_goal_only_the_activity_clock_runs() {
    let r = Rig::gbot();
    r.hunting("frogzard");
    let got = r.run_with(3 * 60 * MIN, |r, s| {
        r.set(|o| {
            hit(o);
            if s % 10 == 0 {
                kill(o)
            }
        })
    });
    assert_eq!(cause(&got), None);
}

#[test]
fn the_goal_comes_from_item_steps_and_chain_lines_not_the_pickup_list() {
    let hunt = |item: &str, qty: &str| BotCommand::ShortHunt {
        map: "field".into(),
        cell: "Enter".into(),
        pad: "Spawn".into(),
        monster: "frogzard".into(),
        item_name: item.into(),
        quantity: qty.into(),
        is_temp: false,
        delay_after_kill: 0,
    };
    let config = BotConfig {
        commands: vec![
            BotCommand::KillFor {
                monster: "frogzard".into(),
                item_name: "Fang".into(),
                quantity: "10".into(),
                is_temp: false,
                hunt: false,
                quest_id: 0,
            },
            hunt("fang", "25"),
            hunt("[item]", "5"),
            hunt("Tooth, Claw", "[n]"),
        ],
        drops: vec!["Bone".into()],
        ..Default::default()
    };
    let plan = RunPlan {
        entries: vec![Some(PlanEntry {
            section: Section::Story,
            line: 1,
            quest: 5,
            map: "field".into(),
            cell: "Enter".into(),
            pad: "Spawn".into(),
            monster: "frogzard".into(),
            item: "Scale".into(),
            count: 3,
            temp: false,
            verify: None,
        })],
        ..Default::default()
    };
    let goals = goal_items(&config, Some(&plan));
    let named: Vec<(&str, i64)> = goals.iter().map(|g| (g.name.as_str(), g.qty)).collect();
    assert_eq!(
        named,
        vec![("fang", 25), ("tooth", 0), ("claw", 0), ("scale", 3)]
    );
}

// ---------------------------------------------------------------- outcome 2: named causes

#[test]
fn no_activity_for_eight_minutes_and_not_a_second_sooner() {
    let r = Rig::gbot();
    assert_eq!(cause(&r.run(8 * MIN - 1)), None);
    let got = r.run(1);
    assert_eq!(cause(&got), Some((8 * MIN, StallCause::NoActivity)));
    let (_, s) = got.unwrap();
    assert_eq!(s.info.kind, CauseKind::Transient);
    assert_eq!(s.info.window_secs, 8 * MIN);
    assert!(s.info.skipped_rungs.is_empty());
    assert_eq!(
        s.snapshot.stall.as_ref().map(|i| i.cause),
        Some(StallCause::NoActivity)
    );
    assert!(s.reason.contains("8 minutes"), "{}", s.reason);
    // Reported once; activity clears it and starts the clock over.
    assert_eq!(cause(&r.run(30 * MIN)), None);
    r.set(hit);
    assert_eq!(cause(&r.run(8 * MIN)), None);
    assert!(
        r.t.snapshot().stall.is_none(),
        "activity clears the stall mark"
    );
    assert_eq!(
        cause(&r.run(1)).map(|(_, c)| c),
        Some(StallCause::NoActivity)
    );
}

#[test]
fn a_quest_chain_stops_on_a_stall() {
    let r = Rig::chain();
    let (t, s) = r.run(10 * MIN).expect("a stall");
    assert_eq!(t, 8 * MIN);
    assert!(s.stops_run);
    assert_eq!(s.snapshot.phase, Phase::Failed);
    assert!(!s.snapshot.running);
    assert_eq!(s.snapshot.failure.as_deref(), Some(s.reason.as_str()));
    assert_eq!(
        cause(&r.run(30 * MIN)),
        None,
        "a stopped run reports nothing more"
    );
}

#[test]
fn kills_without_goal_progress_end_at_the_kill_limit() {
    let r = Rig::gbot().goal("fang", 10);
    let got = r.run_with(60 * MIN, |r, _| r.set(kill));
    assert_eq!(cause(&got), Some((150, StallCause::KillsWithoutGoal)));
    assert_eq!(got.unwrap().1.info.kind, CauseKind::Transient);
    // The second time in the same run is a data cause.
    let again = r.run_with(60 * MIN, |r, _| r.set(kill));
    assert_eq!(cause(&again), Some((300, StallCause::KillsWithoutGoal)));
    assert_eq!(again.unwrap().1.info.kind, CauseKind::Data);
}

#[test]
fn ten_deaths_without_a_kill() {
    let r = Rig::gbot();
    let got = r.run_with(10 * MIN, |r, s| {
        r.set(|o| {
            hit(o);
            if s % 10 == 0 {
                o.counts.deaths += 1
            }
        })
    });
    assert_eq!(cause(&got), Some((100, StallCause::DeathsWithoutKill)));
    // A kill starts the count over.
    let r = Rig::gbot();
    let got = r.run_with(10 * MIN, |r, s| {
        r.set(|o| {
            hit(o);
            if s % 10 == 0 {
                o.counts.deaths += 1
            }
            if s == 95 {
                o.counts.kills += 1
            }
        })
    });
    assert_eq!(cause(&got), Some((190, StallCause::DeathsWithoutKill)));
}

#[test]
fn fifteen_minutes_without_a_kill_from_the_first_of_two_deaths() {
    let deaths_at = |times: &'static [u64]| {
        let r = Rig::gbot();
        r.run_with(60 * MIN, move |r, s| {
            r.set(|o| {
                hit(o);
                if times.contains(&s) {
                    o.counts.deaths += 1
                }
            })
        })
        .map(|(t, s)| (t, s.info.cause))
    };
    assert_eq!(
        deaths_at(&[MIN, 2 * MIN]),
        Some((16 * MIN, StallCause::DeathStreak))
    );
    assert_eq!(deaths_at(&[MIN]), None, "one death is not a streak");
}

#[test]
fn the_hunt_monster_missing_from_the_loaded_map_for_90_seconds() {
    let r = Rig::gbot();
    r.hunting("frogzard");
    r.set(|o| o.hunt_monster_listed = Some(false));
    assert!(r.check().is_none());
    let got = r.run_with(10 * MIN, |r, _| r.set(hit));
    assert_eq!(cause(&got), Some((90, StallCause::MonsterNotInMap)));
    let (_, s) = got.unwrap();
    assert_eq!(s.info.kind, CauseKind::Transient);
    assert!(s.reason.contains("frogzard"));
    // A listed monster never fires.
    let r = Rig::gbot();
    r.hunting("frogzard");
    r.set(|o| o.hunt_monster_listed = Some(true));
    assert_eq!(cause(&r.run_with(10 * MIN, |r, _| r.set(hit))), None);
}

#[test]
fn the_monster_lookup_matches_like_the_game() {
    let mon = |id: i32, name: &str| RoomMonster {
        mon_map_id: id,
        name: name.into(),
        cell: "Enter".into(),
        hp: 100,
        ..Default::default()
    };
    let room = [mon(3, "Frogzard"), mon(7, "Blue Slime")];
    let names = |s: &str| {
        hunt_spec(&BotCommand::Kill {
            monster: s.into(),
            hunt: false,
        })
    };
    assert!(monster_listed(&names("frog").unwrap(), &room));
    assert!(monster_listed(&names("Ghost, slime").unwrap(), &room));
    assert!(monster_listed(&names("id.7").unwrap(), &room));
    assert!(!monster_listed(&names("id.9").unwrap(), &room));
    assert!(!monster_listed(&names("ghost").unwrap(), &room));
    assert_eq!(names("*"), None, "any monster cannot be missing");
    assert_eq!(names("[target]"), None, "a variable is not checked");
}

#[test]
fn refusals_count_within_their_windows() {
    let refusals = |every: u64, times: u64, r: Refusal| {
        let rig = Rig::gbot();
        rig.run_with(10 * MIN, move |rig, s| {
            rig.set(hit);
            if s % every == 0 && s / every <= times {
                rig.refuse(r);
            }
        })
        .map(|(t, s)| (t, s.info.cause, s.info.kind))
    };
    let one_time = Refusal::Text(ServerText::OneTimeQuest);
    let missing = Refusal::Text(ServerText::MissingQuestProgress);
    let quest = Refusal::Quest {
        quest: 9,
        turn_in: true,
    };
    use CauseKind::{Data, Transient};
    assert_eq!(
        refusals(7, 8, one_time),
        Some((56, StallCause::OneTimeQuest, Data))
    );
    assert_eq!(
        refusals(9, 8, one_time),
        None,
        "8 spread over more than a minute"
    );
    assert_eq!(
        refusals(10, 10, quest),
        Some((100, StallCause::QuestRefused, Transient))
    );
    assert_eq!(
        refusals(14, 10, quest),
        None,
        "10 spread over more than 2 minutes"
    );
    assert_eq!(
        refusals(20, 5, missing),
        Some((100, StallCause::MissingQuestProgress, Data))
    );
    assert_eq!(refusals(20, 4, missing), None);
    // The same quest: 9 refusals of one and 1 of another are not 10.
    let r = Rig::gbot();
    let got = r.run_with(10 * MIN, |r, s| {
        r.set(hit);
        if s % 10 == 0 && s <= 100 {
            let quest = if s == 100 { 10 } else { 9 };
            r.refuse(Refusal::Quest {
                quest,
                turn_in: s % 20 == 0,
            });
        }
    });
    assert_eq!(cause(&got), None);
}

#[test]
fn a_goal_above_the_max_stack_while_a_full_stack_is_held() {
    let r = Rig::gbot().goal("fang", 500);
    r.set(|o| o.stack_blocked = Some("fang".into()));
    let got = r.run_with(MIN, |r, _| r.set(hit));
    assert_eq!(cause(&got), Some((1, StallCause::GoalAboveMaxStack)));
    assert_eq!(got.unwrap().1.info.kind, CauseKind::Data);
    assert_eq!(
        cause(&r.run_with(MIN, |r, _| r.set(hit))),
        None,
        "reported once"
    );
}

#[test]
fn the_stack_check_reads_the_live_max_stack() {
    let item = |qty: i32, stack: Option<i64>, parsed: i32| SimpleItem {
        name: "Fang".into(),
        qty,
        max_stack: parsed,
        raw: stack.map(|s| Arc::new(serde_json::json!({ "iStk": s }))),
        ..Default::default()
    };
    let want = |qty: i64| {
        [GoalTarget {
            name: "fang".into(),
            qty,
        }]
    };
    assert_eq!(
        stack_blocked(&want(500), [item(300, Some(300), 300)].iter()),
        Some("fang".into())
    );
    assert_eq!(
        stack_blocked(&want(500), [item(299, Some(300), 300)].iter()),
        None,
        "not full yet"
    );
    assert_eq!(
        stack_blocked(&want(300), [item(300, Some(300), 300)].iter()),
        None,
        "reachable"
    );
    assert_eq!(
        stack_blocked(&want(0), [item(300, Some(300), 300)].iter()),
        None,
        "no number asked"
    );
    // A max stack the game did not send is not guessed (the parsed default is 1).
    let unsent = SimpleItem {
        name: "Fang".into(),
        qty: 1,
        max_stack: 1,
        raw: Some(Arc::new(serde_json::json!({}))),
        ..Default::default()
    };
    assert_eq!(stack_blocked(&want(500), [unsent].iter()), None);
}

#[test]
fn nothing_fires_in_town_without_a_hunt_step() {
    // A town map: the script has a goal (a hunt elsewhere in it) but is in town now, walking
    // between shops and selling. No hunt step, no fights, the goal does not move for hours.
    let r = Rig::gbot().goal("fang", 10);
    let _ =
        r.t.enter(0, &BotCommand::AcceptQuest { quest_id: 5 }, r.now());
    r.set(|o| {
        o.map = "town".into();
        // Even a wrong reading cannot fire a hunt cause without a hunt step.
        o.hunt_monster_listed = Some(false);
    });
    let got = r.run_with(4 * 60 * MIN, |r, s| {
        if s % (3 * MIN) == 0 {
            r.set(|o| {
                o.cell = if o.cell == "Enter" {
                    "Shop".into()
                } else {
                    "Enter".into()
                }
            });
        }
        if s % (5 * MIN) == 0 {
            r.set(|o| o.gold += 100);
        }
    });
    assert_eq!(cause(&got), None);
}

#[test]
fn an_idle_script_in_town_is_still_a_stall() {
    // "No activity at all for 8 minutes" holds on every map: a script stuck in town is the
    // plainest stall there is. A script that waits there on purpose has its own switch.
    let r = Rig::gbot();
    let _ =
        r.t.enter(0, &BotCommand::AcceptQuest { quest_id: 5 }, r.now());
    r.set(|o| o.map = "town".into());
    assert_eq!(cause(&r.run(10 * MIN)), Some((8 * MIN + 1, StallCause::NoActivity)));
}

#[test]
fn a_hunt_that_kills_without_the_goal_moving_still_fires_after_town() {
    // The same run, once it hunts: kills that never move the goal are a stall again.
    let r = Rig::gbot().goal("fang", 10);
    let _ =
        r.t.enter(0, &BotCommand::AcceptQuest { quest_id: 5 }, r.now());
    assert_eq!(
        cause(&r.run_with(60 * MIN, |r, s| if s % (3 * MIN) == 0 {
            r.set(|o| o.gold += 100)
        })),
        None
    );
    r.hunting("frogzard");
    let got = r.run_with(30 * MIN, |r, _| r.set(hit));
    assert_eq!(got.map(|(_, s)| s.info.cause), Some(StallCause::KillsWithoutGoal));
}

// ---------------------------------------------------------------- outcome 3: tags

#[test]
fn the_tag_table() {
    use CauseKind::{Data, Transient};
    use StallCause::*;
    // cause, repeat in this run, rejoined and confirmed, refusal with a reason code
    let table = [
        (NoActivity, false, false, false, Transient),
        (NoActivity, true, true, true, Transient),
        (KillsWithoutGoal, false, true, true, Transient),
        (KillsWithoutGoal, true, false, false, Data),
        (DeathsWithoutKill, true, true, true, Transient),
        (DeathStreak, true, true, true, Transient),
        (MonsterNotInMap, true, false, true, Transient),
        (MonsterNotInMap, false, true, false, Data),
        (QuestRefused, true, true, false, Transient),
        (QuestRefused, false, false, true, Data),
        (OneTimeQuest, false, false, false, Data),
        (MissingQuestProgress, false, false, false, Data),
        (GoalAboveMaxStack, false, false, false, Data),
    ];
    for (c, repeat, rejoined, coded, kind) in table {
        assert_eq!(
            cause_kind(c, repeat, rejoined, coded),
            kind,
            "{c:?} {repeat} {rejoined} {coded}"
        );
    }
}

#[test]
fn a_monster_still_missing_after_a_confirmed_rejoin_is_a_data_cause() {
    let r = Rig::gbot();
    r.hunting("frogzard");
    r.set(|o| o.hunt_monster_listed = Some(false));
    let (_, first) = r.run_with(5 * MIN, |r, _| r.set(hit)).expect("missing");
    assert_eq!(first.info.kind, CauseKind::Transient);
    // Recovery rejoins the map: it loads for 5 seconds, and the monster is still not there.
    r.t.recovery_move(RecoveryMove::Map("field-1".into()));
    r.set(|o| {
        o.map_loading = true;
        o.hunt_monster_listed = None;
    });
    assert!(r.run(5).is_none());
    r.set(|o| {
        o.map_loading = false;
        o.hunt_monster_listed = Some(false);
    });
    let (_, second) = r
        .run_with(5 * MIN, |r, _| r.set(hit))
        .expect("still missing");
    assert_eq!(second.info.cause, StallCause::MonsterNotInMap);
    assert_eq!(second.info.kind, CauseKind::Data);
}

#[test]
fn a_refusal_with_a_reason_code_is_a_data_cause() {
    let r = Rig::gbot();
    r.t.quest_reason_code(9);
    let got = r.run_with(5 * MIN, |r, s| {
        r.set(hit);
        if s % 10 == 0 {
            r.refuse(Refusal::Quest {
                quest: 9,
                turn_in: true,
            });
        }
    });
    let (_, s) = got.expect("refused");
    assert_eq!(
        (s.info.cause, s.info.kind),
        (StallCause::QuestRefused, CauseKind::Data)
    );
    assert!(s.reason.contains("quest 9"));
}

// ---------------------------------------------------------------- outcome 4: kill attribution

#[test]
fn another_players_kill_in_another_cell_resets_neither_clock() {
    let bot = crate::Bot::new();
    bot.capture.start();
    let feed = |p: &str| {
        let _ = bot.capture.process(p.as_bytes(), false);
    };
    let json = |o: &str| feed(&format!(r#"{{"t":"xt","b":{{"r":-1,"o":{o}}}}}"#));
    feed("%xt%loginResponse%-1%true%42%Hero%");
    json(
        r#"{"cmd":"moveToArea","areaId":1,"areaName":"field-1","strMapName":"field","monmap":[{"MonMapID":5,"strFrame":"Enter"},{"MonMapID":6,"strFrame":"r2"}],"monBranch":[{"MonMapID":5,"MonID":1,"intHP":100},{"MonMapID":6,"MonID":1,"intHP":100}]}"#,
    );
    {
        let mut p = bot.state.player.write();
        p.cell = "Enter".into();
        // The player targets monster 6, which stands in another cell.
        p.target_mon_map_id = 6;
    }
    let start = Instant::now();
    bot.progress.start("t", 1, None, start);
    bot.progress.set_goals(vec![GoalTarget {
        name: "fang".into(),
        qty: 5,
    }]);
    let at = Cell::new(0u64);
    let check = || {
        bot.progress
            .watch(&|| start + Duration::from_secs(at.get()), &|| {
                Observation::read(&bot, false)
            })
    };
    assert!(check().is_none());
    let before = bot.progress.signals().counts();
    let mut got = None;
    for s in 1..=10 * MIN {
        at.set(s);
        if s % 30 == 0 {
            // Another player hits the target and kills it; it comes back.
            json(
                r#"{"cmd":"ct","sarsa":[{"cInf":"p:7","iRes":1,"a":[{"tInf":"m:6","hp":100}]}],"m":{"6":{"intHP":0}}}"#,
            );
            json(r#"{"cmd":"ct","m":{"6":{"intHP":100}}}"#);
        }
        if let Some(stall) = check() {
            got = Some((s, stall.info.cause));
            break;
        }
    }
    assert_eq!(got, Some((8 * MIN, StallCause::NoActivity)));
    assert_eq!(
        bot.progress.signals().counts(),
        before,
        "nothing was counted for the player"
    );
    // The player's own hit and kill do count.
    json(
        r#"{"cmd":"ct","sarsa":[{"cInf":"p:42","iRes":1,"a":[{"tInf":"m:6","hp":100}]}],"m":{"6":{"intHP":0}}}"#,
    );
    let after = bot.progress.signals().counts();
    assert_eq!(
        (after.own_hits, after.kills),
        (before.own_hits + 1, before.kills + 1)
    );
}

// ---------------------------------------------------------------- outcome 5: holds

#[derive(Clone, Copy, Debug)]
enum HeldBy {
    Pause,
    LoggedOut,
    MapLoad,
    Relog,
    Route,
    Owner,
}

#[test]
fn held_time_pushes_both_clocks_forward_and_resuming_never_fires_at_once() {
    for held in [
        HeldBy::Pause,
        HeldBy::LoggedOut,
        HeldBy::MapLoad,
        HeldBy::Relog,
        HeldBy::Route,
        HeldBy::Owner,
    ] {
        let r = Rig::gbot().goal("fang", 10);
        // 5 minutes with nothing, then held, then nothing again.
        assert_eq!(cause(&r.run(5 * MIN)), None, "{held:?}");
        let guard = match held {
            HeldBy::Relog => Some(r.t.hold(Hold::Relogging)),
            HeldBy::Route => Some(r.t.hold(Hold::RouteNotSafe)),
            HeldBy::Owner => Some(r.t.hold(Hold::OwnerAction)),
            _ => None,
        };
        r.set(|o| match held {
            HeldBy::Pause => o.paused = true,
            HeldBy::LoggedOut => o.logged_in = false,
            HeldBy::MapLoad => o.map_loading = true,
            _ => {}
        });
        // A map load holds for at most 2 minutes; the others for as long as they last.
        let span = if matches!(held, HeldBy::MapLoad) {
            100
        } else {
            20 * MIN
        };
        assert_eq!(cause(&r.run(span)), None, "{held:?} while held");
        drop(guard);
        r.set(|o| {
            o.paused = false;
            o.logged_in = true;
            o.map_loading = false;
        });
        assert_eq!(cause(&r.run(2 * MIN)), None, "{held:?} on resume");
        let got = r.run(2 * MIN);
        let at = 5 * MIN + span + 3 * MIN;
        assert_eq!(cause(&got), Some((at, StallCause::NoActivity)), "{held:?}");
    }
}

#[test]
fn held_time_does_not_count_toward_the_goal_clock() {
    let r = Rig::gbot().goal("fang", 10);
    assert_eq!(cause(&r.run_with(15 * MIN, |r, _| r.set(hit))), None);
    r.set(|o| o.paused = true);
    assert_eq!(cause(&r.run(60 * MIN)), None);
    r.set(|o| o.paused = false);
    let got = r.run_with(10 * MIN, |r, _| r.set(hit));
    // 15 minutes before the pause, 5 after it (the pause's first second counts).
    assert_eq!(
        cause(&got).map(|(_, c)| c),
        Some(StallCause::KillsWithoutGoal)
    );
    let (t, _) = got.unwrap();
    assert!(
        (75 * MIN + 4 * MIN..=75 * MIN + 5 * MIN).contains(&t),
        "{t}"
    );
}

#[test]
fn a_map_load_that_never_ends_counts_after_two_minutes() {
    let r = Rig::gbot();
    r.set(|o| o.map_loading = true);
    let got = r.run(30 * MIN);
    assert_eq!(cause(&got), Some((8 * MIN + 120, StallCause::NoActivity)));
}

#[test]
fn the_owner_acting_starts_both_clocks_over() {
    let r = Rig::gbot();
    assert_eq!(cause(&r.run(7 * MIN)), None);
    r.t.owner_acted(r.now());
    assert_eq!(cause(&r.run(8 * MIN - 1)), None);
    assert_eq!(cause(&r.run(1)), Some((15 * MIN, StallCause::NoActivity)));
}

#[test]
fn a_long_gap_between_checks_counts_one_minute() {
    // The Mac slept for two hours between two checks.
    let r = Rig::gbot();
    assert_eq!(cause(&r.run(5 * MIN)), None);
    r.at.set(r.at.get() + 2 * 60 * MIN);
    assert!(r.check().is_none(), "waking up is not a stall");
    assert_eq!(cause(&r.run(2 * MIN - 1)), None);
    assert!(r.run(1).is_some());
}

// ---------------------------------------------------------------- outcome 6: recovery moves

#[test]
fn a_recovery_jump_that_lands_40_seconds_later_is_not_progress() {
    let r = Rig::gbot();
    assert_eq!(cause(&r.run(7 * MIN)), None);
    r.t.recovery_move(RecoveryMove::Cell("r3".into()));
    assert_eq!(cause(&r.run(40)), None);
    r.set(|o| o.cell = "r3".into());
    assert_eq!(cause(&r.run(MIN)), Some((8 * MIN, StallCause::NoActivity)));
    // Once it landed, a move of the script's own counts again.
    r.set(|o| o.cell = "r4".into());
    assert_eq!(cause(&r.run(8 * MIN)), None);
    // The same jump without the recovery mark is activity.
    let r = Rig::gbot();
    assert_eq!(cause(&r.run(7 * MIN + 40)), None);
    r.set(|o| o.cell = "r3".into());
    assert_eq!(cause(&r.run(MIN)), None);
}

#[test]
fn a_hit_landing_between_the_two_reads_cancels_the_stall() {
    let r = Rig::gbot();
    assert_eq!(cause(&r.run(8 * MIN - 1)), None);
    r.at.set(r.at.get() + 1);
    let reads = Cell::new(0);
    let got = r.t.watch(&|| r.now(), &|| {
        reads.set(reads.get() + 1);
        let mut o = r.obs.borrow().clone();
        if reads.get() > 1 {
            o.counts.own_hits += 1;
        }
        o
    });
    assert_eq!(reads.get(), 2, "the stall that was due was read again");
    assert!(got.is_none(), "{got:?}");
    // The clock started over from that hit.
    r.set(hit);
    assert_eq!(cause(&r.run(8 * MIN - 1)), None);
    assert_eq!(cause(&r.run(1)), Some((16 * MIN, StallCause::NoActivity)));
}

// ---------------------------------------------------------------- outcome 7: switches

#[test]
fn waits_on_purpose_gives_twenty_minutes_and_skips_rung_one() {
    let r = Rig::gbot();
    r.t.set_waits_on_purpose(true);
    assert_eq!(cause(&r.run(20 * MIN - 1)), None);
    let (t, s) = r.run(1).expect("a stall");
    assert_eq!((t, s.info.cause), (20 * MIN, StallCause::NoActivity));
    assert_eq!(s.info.skipped_rungs, vec![1]);
    assert_eq!(s.info.window_secs, 20 * MIN);
}

#[test]
fn rare_drop_raises_the_kill_limit_to_600() {
    let r = Rig::gbot().goal("fang", 10);
    r.t.set_rare_drop(true);
    assert_eq!(r.t.kill_limit(), 600);
    let got = r.run_with(20 * MIN, |r, _| r.set(kill));
    assert_eq!(cause(&got), Some((600, StallCause::KillsWithoutGoal)));
}

#[test]
fn a_known_drop_rate_raises_the_kill_limit() {
    let t = ProgressTracker::default();
    for (rate, limit) in [
        (None, 150),
        (Some(0.5), 150),
        (Some(0.01), 300),
        (Some(0.000_01), MAX_KILL_LIMIT),
        (Some(f64::NAN), 150),
        (Some(-1.0), 150),
    ] {
        t.set_drop_rate(rate);
        assert_eq!(t.kill_limit(), limit, "{rate:?}");
    }
}

#[test]
fn a_declared_wait_extends_the_window_up_to_thirty_minutes() {
    for (declared, window) in [
        (12 * MIN, 12 * MIN),
        (45 * MIN, 30 * MIN),
        (5 * MIN, 8 * MIN),
    ] {
        let r = Rig::gbot();
        r.t.declare_wait(Duration::from_secs(declared));
        assert_eq!(cause(&r.run(window - 1)), None, "{declared}");
        assert_eq!(
            cause(&r.run(1)),
            Some((window, StallCause::NoActivity)),
            "{declared}"
        );
    }
    let t = ProgressTracker::default();
    t.set_waits_on_purpose(true);
    t.declare_wait(Duration::from_secs(12 * MIN));
    assert_eq!(t.window(), WAITS_ON_PURPOSE_WINDOW, "the longer of the two");
    t.declare_wait(Duration::from_secs(10 * 60 * MIN));
    assert_eq!(t.window(), DECLARED_WAIT_CAP);
    t.end_wait();
    assert_eq!(t.window(), WAITS_ON_PURPOSE_WINDOW);
}

// ---------------------------------------------------------------- outcome 8: no game call

/// A game whose `stuck` call does not return until the test lets it.
struct StuckGame {
    entered: parking_lot::Mutex<Option<mpsc::Sender<()>>>,
    release: parking_lot::Mutex<mpsc::Receiver<()>>,
    callers: parking_lot::Mutex<Vec<String>>,
}

impl crate::host::FlashHost for StuckGame {
    fn call(
        &self,
        name: &str,
        _args: &[crate::host::FlashArg],
    ) -> Result<String, crate::host::BotError> {
        let who = std::thread::current().name().unwrap_or("").to_string();
        self.callers.lock().push(who);
        if name == "stuck" {
            if let Some(tx) = self.entered.lock().take() {
                let _ = tx.send(());
            }
            let _ = self.release.lock().recv_timeout(Duration::from_secs(10));
        }
        Ok(String::new())
    }
}

#[test]
fn the_watch_finishes_while_a_game_call_is_blocked() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let game = Arc::new(StuckGame {
        entered: parking_lot::Mutex::new(Some(entered_tx)),
        release: parking_lot::Mutex::new(release_rx),
        callers: parking_lot::Mutex::new(Vec::new()),
    });
    let bot = crate::Bot::new();
    bot.set_host(game.clone());
    bot.capture.start();
    let _ = bot
        .capture
        .process(b"%xt%loginResponse%-1%true%42%Hero%", false);
    let start = Instant::now();
    bot.progress.start("t", 1, None, start);
    bot.progress.set_goals(vec![GoalTarget {
        name: "fang".into(),
        qty: 5,
    }]);
    let _ = bot.progress.enter(
        0,
        &BotCommand::Kill {
            monster: "frogzard".into(),
            hunt: false,
        },
        start,
    );
    let blocked = {
        let bot = bot.clone();
        std::thread::spawn(move || {
            let _ = bot.flash().map(|f| f.call_str("stuck", &[]));
        })
    };
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the game call started");
    let (done_tx, done_rx) = mpsc::channel();
    {
        std::thread::Builder::new()
            .name("watch-under-test".into())
            .spawn(move || {
                for i in 0..20 * MIN {
                    let now = start + Duration::from_secs(i);
                    let _ = bot
                        .progress
                        .watch(&|| now, &|| Observation::read(&bot, false));
                    let _ = bot.progress.tick(now, |_| 0);
                }
                let _ = done_tx.send(());
            })
            .unwrap();
    }
    let finished = done_rx.recv_timeout(Duration::from_secs(5)).is_ok();
    let _ = release_tx.send(());
    let _ = blocked.join();
    assert!(finished, "the watch waited for the blocked game call");
    assert!(
        !game.callers.lock().iter().any(|c| c == "watch-under-test"),
        "the watch made a game call"
    );
}

#[test]
fn a_slow_probe_does_not_hold_the_tracker() {
    let t = Arc::new(ProgressTracker::default());
    let now = Instant::now();
    t.start("t", 1, None, now);
    let _ = t.enter(
        0,
        &BotCommand::Kill {
            monster: "frogzard".into(),
            hunt: false,
        },
        now,
    );
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let ticker = {
        let t = t.clone();
        std::thread::spawn(move || {
            t.tick(now, |_| {
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(Duration::from_secs(10));
                0
            })
        })
    };
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the probe ran");
    let (done_tx, done_rx) = mpsc::channel();
    {
        std::thread::spawn(move || {
            let _ = t.snapshot();
            let _ = t.watch(&|| now, &Observation::default);
            let _ = done_tx.send(());
        });
    }
    let finished = done_rx.recv_timeout(Duration::from_secs(5)).is_ok();
    let _ = release_tx.send(());
    let _ = ticker.join();
    assert!(finished, "the tracker stayed locked while the probe ran");
}

// ---------------------------------------------------------------- review findings

#[test]
fn refusals_from_before_the_run_are_not_the_runs() {
    let bot = crate::Bot::new();
    bot.capture.start();
    let feed = |p: &str| {
        let _ = bot.capture.process(p.as_bytes(), false);
    };
    feed("%xt%loginResponse%-1%true%42%Hero%");
    // The last run ended; refusals that came after its watch stopped are still queued.
    for _ in 0..QUEST_REFUSALS.0 {
        feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ccqr","QuestID":9,"bSuccess":0}}}"#);
    }
    let start = Instant::now();
    bot.progress.start("next", 1, None, start);
    let at = Cell::new(0u64);
    let mut got = None;
    for s in 0..=MIN {
        at.set(s);
        if let Some(stall) = bot
            .progress
            .watch(&|| start + Duration::from_secs(at.get()), &|| {
                Observation::read(&bot, false)
            })
        {
            got = Some((s, stall.info.cause));
            break;
        }
    }
    assert_eq!(got, None, "the new run reported the old run's refusals");
    // Refusals of the run itself still count.
    for _ in 0..QUEST_REFUSALS.0 {
        feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ccqr","QuestID":9,"bSuccess":0}}}"#);
    }
    at.set(MIN + 1);
    let stall = bot
        .progress
        .watch(&|| start + Duration::from_secs(at.get()), &|| {
            Observation::read(&bot, false)
        })
        .expect("the run's own refusals");
    assert_eq!(stall.info.cause, StallCause::QuestRefused);
}

#[test]
fn every_goal_of_a_long_chain_is_watched_under_one_name() {
    let bot = crate::Bot::new();
    bot.capture.start();
    let json = |o: &str| {
        let _ = bot.capture.process(
            format!(r#"{{"t":"xt","b":{{"r":-1,"o":{o}}}}}"#).as_bytes(),
            false,
        );
    };
    let _ = bot
        .capture
        .process(b"%xt%loginResponse%-1%true%42%Hero%", false);
    bot.progress.start("chain", 1, None, Instant::now());
    let long = "X".repeat(1000);
    let goals: Vec<GoalTarget> = (0..200)
        .map(|i| GoalTarget {
            name: format!("Item {i}"),
            qty: 1,
        })
        .chain([GoalTarget {
            name: long,
            qty: 1,
        }])
        .collect();
    bot.progress.set_goals(goals);
    let (_, targets) = bot.progress.hunt_and_targets();
    let names = bot.progress.signals().goals();
    assert_eq!(targets.len(), 201, "the watch kept every goal");
    assert_eq!(names.len(), 201, "the packet counts kept every goal");
    for t in &targets {
        assert!(t.name.chars().count() <= 128, "a goal name is capped");
        assert!(names.contains(&t.name), "{} is watched under another name", t.name);
    }
    // The last line's item dropping is goal progress.
    json(r#"{"cmd":"dropItem","items":{"299":{"ItemID":299,"sName":"Item 199","iQty":1}}}"#);
    let before = bot.progress.signals().counts().goal_gains;
    json(r#"{"cmd":"getDrop","ItemID":299,"bSuccess":1,"iQty":1}"#);
    assert_eq!(bot.progress.signals().counts().goal_gains, before + 1);
}


#[test]
fn a_goal_named_twice_is_one_goal_with_the_larger_count() {
    let goals = normalize_goals(vec![
        GoalTarget { name: "Fang".into(), qty: 5 },
        GoalTarget { name: "  fang ".into(), qty: 10 },
        GoalTarget { name: "   ".into(), qty: 3 },
        GoalTarget { name: "Hide".into(), qty: -2 },
    ]);
    assert_eq!(
        goals,
        vec![
            GoalTarget { name: "fang".into(), qty: 10 },
            GoalTarget { name: "hide".into(), qty: 0 },
        ]
    );
}

#[test]
fn a_recovery_jump_to_the_cell_it_is_already_in_ends_at_once() {
    let r = Rig::gbot();
    r.t.recovery_move(RecoveryMove::Cell("Enter".into()));
    // The jump changes nothing; the script then travels on, never back to Enter.
    let got = r.run_with(30 * MIN, |r, s| {
        if s % (3 * MIN) == 0 {
            r.set(|o| o.cell = format!("r{}", s / (3 * MIN)));
        }
    });
    assert_eq!(cause(&got), None, "the script's own travel was taken for the recovery's");
}

#[test]
fn a_recovery_join_that_lands_in_another_map_is_given_up() {
    let r = Rig::gbot();
    r.t.recovery_move(RecoveryMove::Map("cave".into()));
    r.set(|o| o.map_loading = true);
    assert!(r.run(5).is_none());
    // The game put the character somewhere else; the script travels on from there.
    r.set(|o| {
        o.map_loading = false;
        o.map = "town".into();
    });
    let got = r.run_with(30 * MIN, |r, s| {
        if s % (2 * MIN) == 0 {
            r.set(|o| o.cell = format!("r{s}"));
        }
    });
    assert_eq!(cause(&got), None, "a recovery move that never arrives held the clocks forever");
}


#[test]
fn a_recovery_jump_that_changes_nothing_leaves_the_next_move_counted() {
    let r = Rig::gbot();
    r.t.recovery_move(RecoveryMove::Cell("Enter".into()));
    assert!(r.run(7 * MIN).is_none());
    // The script's first move after the jump is its own progress.
    r.set(|o| o.cell = "r1".into());
    assert_eq!(cause(&r.run(8 * MIN + 1)), Some((15 * MIN + 1, StallCause::NoActivity)));
}

#[test]
fn a_recovery_move_that_never_happens_runs_out() {
    let r = Rig::gbot();
    // Asked to join a map; no load and no join ever comes. The script moves within the map.
    r.t.recovery_move(RecoveryMove::Map("cave".into()));
    let got = r.run_with(30 * MIN, |r, s| {
        if s % (2 * MIN) == 0 {
            r.set(|o| o.cell = format!("r{s}"));
        }
    });
    assert_eq!(cause(&got), None, "a recovery move that never happened held the clocks forever");
    // The limit counts run time only: a pause and a long map load do not use it up.
    let r = Rig::gbot();
    r.t.recovery_move(RecoveryMove::Map("cave".into()));
    r.set(|o| o.paused = true);
    assert!(r.run(10 * MIN).is_none());
    r.set(|o| {
        o.paused = false;
        o.map_loading = true;
    });
    assert!(r.run(MAP_LOAD_HOLD.as_secs() - 1).is_none());
    r.set(|o| {
        o.map_loading = false;
        o.map = "cave".into();
    });
    assert!(r.run(1).is_none());
    assert!(r.t.watch_rejoined_for_tests(), "the join arrived");
    // Past the limit, the join is given up: arriving later is not a confirmed rejoin.
    let r = Rig::gbot();
    r.t.recovery_move(RecoveryMove::Map("cave".into()));
    assert!(r.run(RECOVERY_MOVE_LIMIT.as_secs() + 1).is_none());
    r.set(|o| o.map_loading = true);
    assert!(r.run(5).is_none());
    r.set(|o| {
        o.map_loading = false;
        o.map = "cave".into();
    });
    assert!(r.run(1).is_none());
    assert!(!r.t.watch_rejoined_for_tests(), "a given-up join confirmed nothing");
}

#[test]
fn a_recovery_rejoin_of_the_same_map_waits_for_its_load() {
    let r = Rig::gbot();
    r.t.recovery_move(RecoveryMove::Map("field".into()));
    assert!(r.run(10).is_none());
    assert!(!r.t.watch_rejoined_for_tests(), "no load seen yet");
    r.set(|o| o.map_loading = true);
    assert!(r.run(3).is_none());
    r.set(|o| o.map_loading = false);
    assert!(r.run(1).is_none());
    assert!(r.t.watch_rejoined_for_tests(), "the rejoin arrived");
}

#[test]
fn a_delay_step_is_not_time_without_activity() {
    // A Delay step's own time (at most DECLARED_WAIT_CAP) does not count; after it, the
    // activity window runs as before.
    for (delay_mins, stall_at) in [(15, 23), (120, 38), (2, 10)] {
        let r = Rig::gbot();
        let _ = r.t.enter(
            0,
            &BotCommand::Delay {
                ms: delay_mins * 60_000,
            },
            r.now(),
        );
        assert_eq!(cause(&r.run(stall_at * MIN - 1)), None, "{delay_mins}");
        assert_eq!(
            cause(&r.run(1)),
            Some((stall_at * MIN, StallCause::NoActivity)),
            "{delay_mins}"
        );
    }
    // Idle time before the Delay still counts, and the next step ends the Delay's credit.
    let r = Rig::gbot();
    assert!(r.run(5 * MIN).is_none());
    let _ = r.t.enter(0, &BotCommand::Delay { ms: 15 * 60_000 }, r.now());
    assert!(r.run(15 * MIN).is_none());
    let join = BotCommand::Join {
        map: "a".into(),
        cell: "b".into(),
        pad: "c".into(),
    };
    let _ = r.t.enter(1, &join, r.now());
    assert_eq!(cause(&r.run(3 * MIN)), Some((23 * MIN, StallCause::NoActivity)));
    // A Delay that the next step replaces at once gives nothing.
    let r = Rig::gbot();
    let _ = r.t.enter(0, &BotCommand::Delay { ms: 15 * 60_000 }, r.now());
    let _ = r.t.enter(1, &join, r.now());
    assert_eq!(cause(&r.run(8 * MIN)), Some((8 * MIN, StallCause::NoActivity)));
}

#[test]
fn the_owner_acting_after_a_run_stopped_keeps_its_stall() {
    let r = Rig::chain();
    let (_, s) = r.run(10 * MIN).expect("a stall");
    assert!(s.stops_run);
    r.t.owner_acted(r.now());
    let snap = r.t.snapshot();
    assert_eq!(snap.stall.map(|i| i.cause), Some(StallCause::NoActivity));
    assert_eq!(snap.seq, s.snapshot.seq, "a stopped run's report did not change");
}


/// A game where every call waits until the test lets it go, and says which threads called.
#[derive(Default)]
struct HeldGame {
    released: std::sync::atomic::AtomicBool,
    callers: parking_lot::Mutex<Vec<String>>,
}

impl crate::host::FlashHost for HeldGame {
    fn call(
        &self,
        name: &str,
        _args: &[crate::host::FlashArg],
    ) -> Result<String, crate::host::BotError> {
        let who = std::thread::current().name().unwrap_or("").to_string();
        self.callers.lock().push(who);
        let until = Instant::now() + Duration::from_secs(10);
        while !self.released.load(std::sync::atomic::Ordering::Acquire) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(match name {
            "isLoggedIn" => "true".into(),
            _ => String::new(),
        })
    }
}

#[test]
fn the_watch_finishes_while_the_runner_is_stuck_in_a_game_call() {
    let game = Arc::new(HeldGame::default());
    let bot = crate::Bot::new();
    bot.state.update_player(crate::state::PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        alive: true,
        hp: 1000,
        max_hp: 1000,
        state: 1,
        map: "battleon".into(),
        cell: "Enter".into(),
        pad: "Spawn".into(),
        ..Default::default()
    });
    bot.set_host(game.clone());
    bot.capture.start();
    // Steps built by hand: the runner's own path makes the game calls.
    bot.runner.update_config(BotConfig {
        commands: vec![
            BotCommand::MoveToCell {
                cell: "r2".into(),
                pad: "Left".into(),
            },
            BotCommand::Kill {
                monster: "frogzard".into(),
                hunt: false,
            },
        ],
        bot_delay: 50,
        ..Default::default()
    });
    bot.try_start_bot().expect("hand-built steps start");
    let until = Instant::now() + Duration::from_secs(5);
    while !game.callers.lock().iter().any(|c| c == "grimlite-runner") && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    let runner_stuck = game.callers.lock().iter().any(|c| c == "grimlite-runner");
    let (done_tx, done_rx) = mpsc::channel();
    {
        let bot = bot.clone();
        std::thread::Builder::new()
            .name("watch-under-test".into())
            .spawn(move || {
                let start = Instant::now();
                for i in 0..20 * MIN {
                    let now = start + Duration::from_secs(i);
                    let _ = bot
                        .progress
                        .watch(&|| now, &|| Observation::read(&bot, false));
                    let _ = bot.progress.tick(now, |probe| match probe {
                        Probe::Item { name, temp } => i64::from(bot.state.item_qty(0, name, *temp)),
                        Probe::Kills => bot.state.kill_count() as i64,
                        Probe::None => 0,
                    });
                    let _ = bot.progress.snapshot();
                }
                let _ = done_tx.send(());
            })
            .unwrap();
    }
    let finished = done_rx.recv_timeout(Duration::from_secs(5)).is_ok();
    game.released.store(true, std::sync::atomic::Ordering::Release);
    bot.stop_bot();
    let until = Instant::now() + Duration::from_secs(5);
    while bot.runner.is_running() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(runner_stuck, "the runner never reached a game call: {:?}", game.callers.lock());
    assert!(finished, "the watch waited for the runner's stuck game call");
    assert!(
        !game.callers.lock().iter().any(|c| c == "watch-under-test"),
        "the watch made a game call"
    );
}

// ---------------------------------------------------------------- the recovery ladder

use crate::engine::run_record::RecoveryRung::{Rejoin, Relog, Unstick};

impl Rig {
    /// Recovery on; `no_relog` says why a relog is not allowed.
    fn recovering(self, no_relog: Option<&'static str>) -> Self {
        self.t.set_recovery(RecoveryRules { no_relog });
        self
    }

    /// Takes the step a stall asked for, the way the runner does, `secs` long.
    fn take(&self, s: &Stall, secs: u64) -> RecoveryRung {
        let climb = s.recover.unwrap_or_else(|| panic!("no recovery step: {}", s.reason));
        assert!(!s.stops_run);
        assert_eq!(self.t.begin_recovery(self.now()), Some(climb));
        assert!(self.run(secs).is_none(), "nothing is reported while a step is being taken");
        self.t.end_recovery(self.now());
        climb.rung
    }

    /// Lets the run stall and takes the step asked for, until it gives up. Returns the steps
    /// with the time each was asked for, the stall it gave up on and when.
    fn climb_out(&self) -> (Vec<(u64, RecoveryRung)>, u64, Stall) {
        let mut taken = Vec::new();
        for _ in 0..20 {
            let (at, s) = self.run(2 * 60 * MIN).expect("a stall");
            if s.recover.is_none() {
                return (taken, at, s);
            }
            taken.push((at, self.take(&s, 5)));
        }
        panic!("recovery never gave up: {taken:?}");
    }
}

#[test]
fn a_stuck_run_goes_back_in_then_joins_again_then_relogs_then_stops() {
    for rig in [Rig::gbot(), Rig::chain()] {
        let r = rig.recovering(None);
        let (taken, at, s) = r.climb_out();
        let w = 8 * MIN;
        // One whole window without anything before each step, and once each. (A step is 5
        // seconds, and the check that ends it starts the clocks again.)
        assert_eq!(taken, [(w, Unstick), (2 * w + 6, Rejoin), (3 * w + 12, Relog)]);
        assert_eq!(at, 4 * w + 18);
        assert!(s.stops_run, "a plain script stops too");
        assert!(s.reason.starts_with("Nothing happened for 8 minutes"), "{}", s.reason);
        assert!(
            s.reason.contains(
                "Recovery tried going back into the room, then joining the map again, then logging out and back in, and it did not help."
            ),
            "{}",
            s.reason
        );
        assert_eq!(r.t.snapshot().phase, Phase::Failed);
        assert_eq!(r.t.snapshot().failure, Some(s.reason));
        assert!(r.run(60 * MIN).is_none(), "a stopped run is not recovered again");
    }
}

#[test]
fn without_recovery_the_watch_only_reports() {
    let r = Rig::gbot();
    let (_, s) = r.run(10 * MIN).unwrap();
    assert!(s.recover.is_none() && !s.stops_run);
    assert_eq!(r.t.begin_recovery(r.now()), None);
}

#[test]
fn no_relog_when_it_is_not_allowed_and_the_reason_says_why() {
    let r = Rig::gbot().recovering(Some("auto relogin is off"));
    let (taken, _, s) = r.climb_out();
    assert_eq!(taken.iter().map(|t| t.1).collect::<Vec<_>>(), [Unstick, Rejoin]);
    assert!(s.stops_run);
    assert!(s.reason.ends_with("It did not log in again: auto relogin is off."), "{}", s.reason);
}

#[test]
fn a_script_that_waits_on_purpose_skips_the_first_step() {
    let r = Rig::gbot().recovering(None);
    r.t.set_waits_on_purpose(true);
    let (taken, _, _) = r.climb_out();
    assert_eq!(taken.iter().map(|t| t.1).collect::<Vec<_>>(), [Rejoin, Relog]);
    assert_eq!(taken[0].0, 20 * MIN);
}

#[test]
fn progress_after_a_step_ends_the_climb_and_travel_does_not() {
    let r = Rig::gbot().recovering(None);
    let (_, s) = r.run(10 * MIN).unwrap();
    assert_eq!(r.take(&s, 5), Unstick);
    // The script walks on and gets nothing done: not recovered, and the next step is the second.
    r.set(|o| o.map = "town".into());
    assert!(r.run(MIN).is_none());
    assert_eq!(r.t.take_recovered(), None);
    let (_, s) = r.run(10 * MIN).unwrap();
    assert_eq!(r.take(&s, 5), Rejoin);
    // A hit: recovered, said once, counted from the first stall.
    r.set(hit);
    assert!(r.run(1).is_none());
    let (rung, after) = r.t.take_recovered().expect("recovered");
    assert_eq!(rung, Rejoin);
    assert_eq!(after, r.at.get() - 8 * MIN);
    assert_eq!(r.t.take_recovered(), None);
    // A new stall starts at the first step.
    let (_, s) = r.run(10 * MIN).unwrap();
    assert_eq!(s.recover, Some(Climb { rung: Unstick, attempt: 3 }));
}

#[test]
fn progress_before_the_step_starts_calls_it_off() {
    let r = Rig::gbot().recovering(None);
    let (_, s) = r.run(10 * MIN).unwrap();
    assert!(s.recover.is_some());
    r.set(kill);
    assert!(r.run(1).is_none());
    assert_eq!(r.t.begin_recovery(r.now()), None);
    assert_eq!(r.t.take_recovered(), None, "no step was taken");
    // It did not count either.
    let (_, s) = r.run(10 * MIN).unwrap();
    assert_eq!(s.recover, Some(Climb { rung: Unstick, attempt: 1 }));
}

#[test]
fn never_a_fourth_step_in_an_hour() {
    let r = Rig::gbot().recovering(None);
    // Each stall is cured by the first step, and the run stalls again right after.
    for n in 1..=3 {
        let (_, s) = r.run(10 * MIN).unwrap();
        assert_eq!(s.recover, Some(Climb { rung: Unstick, attempt: n }));
        r.take(&s, 5);
        r.set(hit);
        assert!(r.run(1).is_none());
    }
    let (at, s) = r.run(10 * MIN).unwrap();
    assert!(at < 60 * MIN);
    assert!(s.stops_run && s.recover.is_none());
    assert!(s.reason.contains("The limit of 3 recovery steps in an hour is reached."), "{}", s.reason);
}

/// Stalls and is cured by the first step every `every` minutes, until the run stops.
fn cured_every(every: u64) -> (u32, Stall) {
    let r = Rig::gbot().recovering(None);
    let mut steps = 0;
    loop {
        assert!(steps < 50, "no limit");
        let busy = (every - 8) * MIN;
        assert!(r.run_with(busy, |r, _| r.set(hit)).is_none());
        let (_, s) = r.run(10 * MIN).unwrap();
        if s.recover.is_none() {
            return (steps, s);
        }
        assert_eq!(r.take(&s, 5), Unstick);
        steps += 1;
    }
}

#[test]
fn never_an_eleventh_step_in_a_run() {
    let (steps, s) = cured_every(30);
    assert_eq!(steps, 10);
    assert!(s.stops_run);
    assert!(s.reason.contains("The limit of 10 recovery steps in one run is reached."), "{}", s.reason);
}

#[test]
fn never_a_second_relog_within_twenty_minutes() {
    // Phase limits get a chain through its steps fast; the hourly limit is not reached first
    // because the two earlier steps were over an hour ago.
    let mut l = Ladder { rules: Some(RecoveryRules::default()), ..Default::default() };
    let t0 = Instant::now();
    l.last_relog = Some(t0);
    let skip = [Unstick, Rejoin];
    let why = l.next(t0 + RELOG_SPACING - Duration::from_secs(1), Needs::Fight, &skip, None).unwrap_err();
    assert!(why.contains("it already did in the last 20 minutes"), "{why}");
    assert_eq!(l.next(t0 + RELOG_SPACING, Needs::Fight, &skip, None).unwrap().rung, Relog);
}

#[test]
fn legitimate_waits_and_long_fights_never_start_a_recovery() {
    // A boss with no kill for three hours, a hit every 20 seconds, a death now and then.
    let r = Rig::gbot().goal("boss blade", 1).recovering(None);
    r.hunting("boss");
    let mut seen = Vec::new();
    for _ in 0..3 * 60 * MIN {
        r.at.set(r.at.get() + 1);
        let s = r.at.get();
        r.set(|o| {
            o.hunt_monster_listed = Some(true);
            if s.is_multiple_of(20) {
                hit(o);
            }
            if s.is_multiple_of(25 * MIN) {
                o.counts.deaths += 1;
            }
        });
        if let Some(stall) = r.check() {
            assert!(!stall.stops_run && stall.recover.is_none(), "{}", stall.reason);
            seen.push(stall.info.cause);
        }
    }
    assert!(seen.iter().all(|c| matches!(c, StallCause::KillsWithoutGoal | StallCause::DeathStreak)), "{seen:?}");

    // A rare drop: kills all night without it.
    let r = Rig::gbot().goal("rare", 1).recovering(None);
    r.hunting("frogzard");
    for _ in 0..6 * 60 * MIN {
        r.at.set(r.at.get() + 1);
        if r.at.get().is_multiple_of(5) {
            r.set(kill);
        }
        if let Some(stall) = r.check() {
            assert!(!stall.stops_run && stall.recover.is_none(), "{}", stall.reason);
        }
    }

    // A Delay step of 25 minutes, a pause, a log-out, a hold, and a declared wait.
    let r = Rig::gbot().recovering(None);
    let _ = r.t.enter(0, &BotCommand::Delay { ms: 25 * MIN * 1000 }, r.now());
    assert!(r.run(25 * MIN).is_none(), "delay");
    let r = Rig::gbot().recovering(None);
    r.set(|o| o.paused = true);
    assert!(r.run(5 * 60 * MIN).is_none(), "paused");
    let r = Rig::gbot().recovering(None);
    r.set(|o| o.logged_in = false);
    assert!(r.run(5 * 60 * MIN).is_none(), "logged out");
    let r = Rig::gbot().recovering(None);
    {
        let _hold = r.t.hold(Hold::OwnerAction);
        assert!(r.run(5 * 60 * MIN).is_none(), "held");
    }
    let r = Rig::gbot().recovering(None);
    r.t.declare_wait(Duration::from_secs(28 * MIN));
    assert!(r.run(28 * MIN - 1).is_none(), "declared wait");
}

#[test]
fn dying_again_and_again_gets_the_in_game_steps_and_no_relog() {
    let r = Rig::gbot().recovering(None);
    let mut rungs = Vec::new();
    let end = loop {
        let (_, s) = r
            .run_with(60 * MIN, |r, s| {
                r.set(|o| {
                    hit(o);
                    if s % 30 == 0 {
                        o.counts.deaths += 1;
                    }
                })
            })
            .expect("a stall");
        assert_eq!(s.info.cause, StallCause::DeathsWithoutKill);
        if s.recover.is_none() {
            break s;
        }
        rungs.push(r.take(&s, 5));
    };
    assert_eq!(rungs, [Unstick, Rejoin]);
    assert!(end.stops_run);
    assert!(end.reason.contains("too strong"), "{}", end.reason);
}

#[test]
fn a_missing_monster_joins_again_once_and_is_never_worth_a_relog() {
    let r = Rig::gbot().recovering(None);
    r.hunting("renamed");
    r.set(|o| o.hunt_monster_listed = Some(false));
    let (at, s) = r.run(10 * MIN).unwrap();
    assert_eq!((at, s.info.cause), (91, StallCause::MonsterNotInMap));
    assert_eq!(r.take(&s, 5), Rejoin);
    // Still missing: a warning, so a script that waits for an event monster goes on.
    let (_, s) = r.run(10 * MIN).unwrap();
    assert_eq!(s.info.cause, StallCause::MonsterNotInMap);
    assert!(s.recover.is_none() && !s.stops_run);
    // Nothing happens at all: the room once more, then it stops for the script's data.
    let (_, s) = r.run(10 * MIN).unwrap();
    assert_eq!(s.info.cause, StallCause::NoActivity);
    assert_eq!(r.take(&s, 5), Unstick);
    let mut last = None;
    while let Some((_, s)) = r.run(10 * MIN) {
        assert!(s.recover.is_none(), "{:?}", s.recover);
        last = Some(s);
    }
    let last = last.unwrap();
    assert!(last.stops_run);
    assert_eq!((last.info.cause, last.info.kind), (StallCause::NoActivity, CauseKind::Data));
    assert!(last.reason.contains("It did not log in again: the hunted monster was still missing"), "{}", last.reason);
}

#[test]
fn a_chain_step_limit_tries_recovery_first_and_a_refused_turn_in_does_not() {
    let r = Rig::chain().recovering(Some("auto relogin is off"));
    r.t.set_timeouts(PhaseTimeouts::all(Duration::from_secs(MIN)));
    r.hunting("frogzard");
    let mut rungs = Vec::new();
    let failed = loop {
        r.at.set(r.at.get() + 1);
        assert!(r.check().is_none());
        match r.t.tick(r.now(), |_| 0) {
            Tick::Nothing => {}
            Tick::Recover { climb, reason } => {
                assert!(reason.starts_with("Hunting frogzard"), "{reason}");
                assert_eq!(r.t.begin_recovery(r.now()), Some(climb));
                r.at.set(r.at.get() + 30);
                assert_eq!(r.t.tick(r.now(), |_| 0), Tick::Nothing, "a step is being taken");
                r.t.end_recovery(r.now());
                rungs.push((r.at.get(), climb.rung));
            }
            Tick::TimedOut(s) => break s.failure.unwrap(),
            Tick::Warned(s) => panic!("{s:?}"),
        }
        assert!(r.at.get() < 10 * MIN);
    };
    assert_eq!(rungs, [(90, Unstick), (180, Rejoin)]);
    assert!(failed.starts_with("Hunting frogzard") && failed.contains("auto relogin is off"), "{failed}");

    let r = Rig::chain().recovering(None);
    r.t.set_timeouts(PhaseTimeouts::all(Duration::from_secs(MIN)));
    let _ = r.t.enter(0, &BotCommand::CompleteQuest { quest_id: 5, item_id: 0, qty: 1 }, r.now());
    assert!(matches!(r.t.tick(r.now() + Duration::from_secs(MIN), |_| 0), Tick::TimedOut(_)));
}

#[test]
fn a_step_that_never_starts_or_never_ends_stops_the_run() {
    let r = Rig::gbot().recovering(None);
    let (_, s) = r.run(10 * MIN).unwrap();
    assert!(s.recover.is_some());
    let asked = r.now();
    let at = |secs| asked + Duration::from_secs(secs);
    assert_eq!(r.t.recovery_overdue(at(119), false), None);
    // A pause does not count against it.
    assert_eq!(r.t.recovery_overdue(at(200), true), None);
    assert_eq!(r.t.recovery_overdue(at(319), false), None);
    let why = r.t.recovery_overdue(at(320), false).expect("overdue");
    assert!(why.contains("could not start"), "{why}");

    r.t.begin_recovery(at(320)).unwrap();
    assert_eq!(r.t.recovery_overdue(at(439), false), None);
    let why = r.t.recovery_overdue(at(440), false).expect("overdue");
    assert!(why.contains("the game is not answering"), "{why}");
    r.t.end_recovery(at(441));
    assert_eq!(r.t.recovery_overdue(at(9999), false), None);
}

// ---------------------------------------------------------------- recovery in the runner

/// A game that joins rooms, logs in and out, and never lets a hunt get anywhere.
struct Town {
    bot: std::sync::Weak<crate::Bot>,
    calls: parking_lot::Mutex<Vec<String>>,
    /// Whether a login works.
    login: bool,
}

impl crate::host::FlashHost for Town {
    fn call(&self, name: &str, args: &[crate::host::FlashArg]) -> Result<String, crate::host::BotError> {
        let arg = |i: usize| match args.get(i) {
            Some(crate::host::FlashArg::String(s)) => s.to_string(),
            _ => String::new(),
        };
        let Some(bot) = self.bot.upgrade() else { return Ok("false".into()) };
        match name {
            "moveToCell" => {
                self.calls.lock().push(format!("cell {}", arg(0)));
                bot.state.player.write().cell = arg(0);
            }
            "joinMap" => {
                self.calls.lock().push(format!("join {}", arg(0)));
                *bot.state.room_number.write() = arg(0).rsplit('-').next().unwrap_or("").to_string();
            }
            "logout" => {
                self.calls.lock().push("logout".into());
                let here = bot.player_snapshot();
                bot.state.update_player(crate::state::PlayerSnapshot { logged_in: false, ..here });
            }
            "relogin" => {
                self.calls.lock().push("relogin".into());
                if !self.login {
                    return Ok("false".into());
                }
            }
            "connectServer" => {
                let here = bot.player_snapshot();
                bot.state.update_player(crate::state::PlayerSnapshot { logged_in: true, username: "Hero".into(), ..here });
                return Ok("connecting".into());
            }
            "isTemporarilyKicked" | "isMapLoading" | "hasTarget" | "IsAfk" => return Ok("false".into()),
            _ => {}
        }
        Ok("true".into())
    }
}

/// Runs `commands` as a quest chain with a hunt limit of 300 ms until it stops by itself, and
/// returns the game's calls, the failure and the Script log.
fn run_stuck(commands: Vec<BotCommand>, auto_relogin: bool, login: bool, room: &str) -> (Vec<String>, String, String) {
    let bot = crate::Bot::new();
    bot.state.update_player(crate::state::PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        alive: true,
        hp: 1000,
        max_hp: 1000,
        state: 1,
        map: "field".into(),
        cell: "r2".into(),
        pad: "Left".into(),
        ..Default::default()
    });
    *bot.state.room_number.write() = room.into();
    let game = Arc::new(Town { bot: Arc::downgrade(&bot), calls: Default::default(), login });
    bot.set_host(game.clone());
    let long = Duration::from_secs(60);
    bot.progress.set_timeouts(PhaseTimeouts {
        travelling: long,
        accepting_quest: long,
        hunting_no_progress: Duration::from_millis(300),
        turning_in: long,
        respawning: long,
    });
    let entries = commands.iter().map(|_| None).collect();
    let config = BotConfig { commands, bot_delay: 50, auto_relogin, relog_delay: 1000, ..Default::default() };
    bot.runner.load_plan("Stuck".into(), config, Arc::new(RunPlan { name: "Stuck".into(), entries, ..Default::default() }));
    bot.runner.set_provenance(crate::script_library::gate::Provenance::Owner);
    bot.try_start_bot().expect("starts");
    let end = Instant::now() + Duration::from_secs(30);
    while bot.runner.is_running() {
        assert!(Instant::now() < end, "still running: {:?}", game.calls.lock());
        std::thread::sleep(Duration::from_millis(10));
    }
    let calls = game.calls.lock().clone();
    (calls, bot.progress.snapshot().failure.unwrap_or_default(), bot.logs.script_lines().join("\n"))
}

fn hunt() -> BotCommand {
    BotCommand::Kill { monster: "frogzard".into(), hunt: false }
}

/// The calls that belong to recovery, with a fresh room's random number left out.
fn moves(calls: &[String]) -> Vec<String> {
    calls
        .iter()
        .map(|c| match c.strip_prefix("join field-") {
            Some(n) if n != "4242" => "join field-new".to_string(),
            _ => c.clone(),
        })
        .collect()
}

#[test]
fn the_runner_takes_every_step_and_then_stops_with_a_plain_reason() {
    let (calls, failure, log) = run_stuck(vec![hunt()], true, true, "4242");
    let moves = moves(&calls);
    // Back into the room, a new room and back into the private one, then one relog.
    assert_eq!(moves[..3], ["cell r2", "join field-new", "join field-4242"], "{moves:?}");
    assert_eq!(calls.iter().filter(|c| *c == "logout").count(), 1, "{calls:?}");
    assert_eq!(calls.iter().filter(|c| *c == "relogin").count(), 1, "{calls:?}");
    assert!(failure.starts_with("Hunting frogzard"), "{failure}");
    assert!(failure.contains("then logging out and back in, and it did not help"), "{failure}");
    for line in [
        "Recovery step 1: going back into the room.",
        "Recovery step 2: joining the map again.",
        "Recovery step 3: logging out and back in.",
        "Stopped: Hunting frogzard",
    ] {
        assert!(log.contains(line), "`{line}` is not in the Script log:\n{log}");
    }
}

#[test]
fn the_runner_never_logs_out_with_auto_relogin_off_or_after_a_purchase() {
    let (calls, failure, _) = run_stuck(vec![hunt()], false, true, "3");
    assert_eq!(moves(&calls), ["cell r2", "join field-new"], "a public room is not joined by number");
    assert!(failure.contains("auto relogin is off"), "{failure}");

    let sell = BotCommand::Sell { item_name: "Nothing Held".into() };
    let (calls, failure, _) = run_stuck(
        vec![
            sell,
            BotCommand::Label { name: "again".into() },
            hunt(),
            BotCommand::GotoLabel { name: "again".into() },
        ],
        true,
        true,
        "3",
    );
    assert!(!calls.iter().any(|c| c == "logout"), "{calls:?}");
    assert!(failure.contains("already bought or sold"), "{failure}");
}

#[test]
fn a_recovery_login_that_keeps_failing_is_tried_three_times() {
    let (calls, failure, _) = run_stuck(vec![hunt()], true, false, "3");
    assert_eq!(calls.iter().filter(|c| *c == "relogin").count(), 3, "{calls:?}");
    assert!(failure.contains("could not log in again after 3 tries"), "{failure}");
}

/// A hunt for an item that never drops: the step itself never ends.
fn endless_hunt() -> BotCommand {
    BotCommand::KillFor {
        monster: "frogzard".into(),
        item_name: "Fang".into(),
        quantity: "5".into(),
        is_temp: false,
        hunt: false,
        quest_id: 0,
    }
}

#[test]
fn a_hunt_step_that_never_ends_is_left_for_recovery_and_done_again() {
    let (calls, failure, log) = run_stuck(vec![endless_hunt(), BotCommand::Stop], false, true, "3");
    assert_eq!(
        calls.iter().filter(|c| c.starts_with("join ")).count(),
        1,
        "the second step was reached: {calls:?}"
    );
    // The hunt was done again after each step: the script never went on to its Stop.
    assert!(failure.starts_with("Hunting frogzard for Fang"), "{failure}\n{log}");
}

#[test]
fn stop_ends_a_step_that_never_ends() {
    let bot = crate::Bot::new();
    bot.state.update_player(crate::state::PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        alive: true,
        hp: 1000,
        max_hp: 1000,
        map: "field".into(),
        cell: "r2".into(),
        ..Default::default()
    });
    bot.set_host(Arc::new(Town { bot: Arc::downgrade(&bot), calls: Default::default(), login: true }));
    bot.runner.update_config(BotConfig { commands: vec![endless_hunt()], bot_delay: 50, ..Default::default() });
    bot.try_start_bot().expect("starts");
    std::thread::sleep(Duration::from_millis(400));
    assert!(bot.runner.is_running());
    // The runner's own hold on the bot goes away with its thread.
    let held = Arc::strong_count(&bot);
    bot.stop_bot();
    let end = Instant::now() + Duration::from_secs(3);
    while Arc::strong_count(&bot) >= held {
        assert!(Instant::now() < end, "the step went on after Stop");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_stall_names_what_the_quests_still_lack() {
    let state = GameState::default();
    let req = |name: &str, required| crate::state::QuestReq {
        item_id: 0,
        name: name.into(),
        required,
        is_temp: false,
    };
    let quest = |id, accepted, reqs| crate::state::QuestInfo { id, name: String::new(), accepted, reqs };
    {
        let mut quests = state.quests.write();
        quests.insert(1, quest(1, true, vec![req("Bone", 5), req("Skull", 2), req("Ash", 1)]));
        quests.insert(2, quest(2, true, vec![req("Fang", 3), req("", 1)]));
        quests.insert(3, quest(3, false, vec![req("Claw", 9)]));
    }
    state.inventory.write().push(SimpleItem { name: "Fang".into(), qty: 1, ..Default::default() });
    let lacking = lacking(&state);
    assert_eq!(
        lacking_words(&lacking, 0),
        " Still needed: Fang 1/3 (quest 2), Bone 0/5 (quest 1), Skull 0/2 (quest 1), and 1 more."
    );
    assert_eq!(lacking_words(&lacking, 2), " Still needed: Fang 1/3 (quest 2).");
    assert_eq!(lacking_words(&lacking, 9), "");

    let r = Rig::new(None);
    r.set(|o| o.lacking = lacking.clone());
    let (_, stall) = r.run(60 * MIN).expect("nothing happens, so it stalls");
    assert!(stall.reason.contains("Still needed: Fang 1/3 (quest 2)"), "{}", stall.reason);
}
