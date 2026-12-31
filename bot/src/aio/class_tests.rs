use super::*;
use crate::aio::{
    classes,
    facts::CsvFacts,
    goals::{BigChoice, Options},
    run::class::StateNow,
    wiki::WikiFacts,
};
use crate::script_library::data::{RefData, parse_csv};
use crate::state::SimpleItem;

const BUY: &str = r#"{"kind":"shop","from":"Class Shop","maps":["Town"],"listing":{"gold":100}}"#;
const MERGE: &str =
    r#"{"kind":"merge","from":"Forge","maps":["Mountain"],"listing":{"items":[{"name":"Stone","qty":3}]}}"#;

fn routes(sources: &str, gold: i64, options: &Options) -> Result<Vec<QuestChain>, String> {
    let quests = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n";
    let items = "item_id,name,type,member,ac,temp\n123,Fighter,Class,0,0,0\n";
    let csv = CsvFacts::from_text(quests, items).unwrap();
    let wiki = format!(
        r#"{{"classes":[{{"name":"Fighter","url":"u","read":"d","memberOnly":false,"seasonal":false,"needs":{{}},"sources":[{sources}]}}]}}"#
    );
    let facts = WikiFacts::from_text(csv, &wiki, r#"{"reputations":[]}"#).unwrap();
    let t = |s: &str| parse_csv(s).unwrap();
    let data = RefData::from_tables(
        t(quests),
        t(items),
        t("map,monster\nhill,Wolf\n"),
        t("map,monster,item_or_objective\nhill,Wolf,Stone\nhill,Wolf,Legion Token\n"),
        t("shop_id,maps,items_seen,example_source\n17,town,Fighter,\n18,mountain,Fighter,\n"),
    )
    .unwrap();
    let mut scan = Scan::nothing("unread");
    scan.member = Reading::Known(false);
    scan.level = Reading::Known(5);
    scan.gold = Reading::Known(gold);
    scan.acs = Reading::Known(500);
    scan.all_classes = Reading::Known(());
    let mut goals = crate::aio::goals::Goals::default();
    goals.options = options.clone();
    goals
        .add(crate::aio::goals::GoalKind::Class { name: "Fighter".into() })
        .unwrap();
    let plan = crate::aio::plan::plan(&scan, &goals, &facts);
    let step = plan
        .steps
        .iter()
        .find(|s| matches!(s.target, Target::Class { .. }))
        .unwrap();
    classes::routes("Fighter", &step.sources, &facts, options, &data, &Default::default())
}

fn item(name: &str) -> SimpleItem {
    SimpleItem {
        name: name.into(),
        qty: 1,
        ..Default::default()
    }
}

fn play(rank: bool, chains: Vec<QuestChain>) -> Fake {
    let name = "Fighter".to_string();
    let target = if rank {
        Target::ClassRank { name }
    } else {
        Target::Class { name }
    };
    fake(5, &[target], &[]).with(|g| {
        let state = StateNow {
            bags: classes::Bags {
                bag: vec![item("Spare")],
                free: Some(4),
                bank_free: Some(2),
                ..Default::default()
            },
            rank: rank.then_some(1),
            worn: vec!["Starter".into(), "Blade".into()],
            ..Default::default()
        };
        g.classes = Some(Classes {
            state,
            chains: chains.clone(),
            ..Default::default()
        });
    })
}

#[test]
fn first_shop_fails_then_farm_and_merge_work() {
    let chains = routes(&format!("{BUY},{MERGE}"), 100, &Options::default()).unwrap();
    assert_eq!(chains.len(), 2);
    assert_eq!(chains[1].steps[0].monsters, ["Wolf"]);
    assert_eq!(chains[1].steps[0].count, 3);
    let game = play(false, chains)
        .with(|g| g.classes.as_mut().unwrap().fail = 1)
        .play();
    assert_eq!(game.starts.len(), 2);
    let actions = &game.classes.as_ref().unwrap().actions;
    assert!(actions[0].contains("Buy Fighter") && actions[0].contains("100 gold"));
    assert!(actions[1].contains("Merge Fighter") && actions[1].contains("3 Stone"));
    assert_eq!(game.last().done.len(), 1);
}

#[test]
fn no_gold_no_membership_zero_limit_and_unnamed_choice_are_closed() {
    let mut options = Options::default();
    assert!(routes(BUY, 0, &options).is_err());
    assert!(routes(&BUY.replace("\"gold\"", "\"memberOnly\":true,\"gold\""), 100, &options).is_err());
    assert!(routes(&BUY.replace("gold", "ac"), 100, &options).is_err());
    let legion = MERGE.replace("Stone", "Legion Token");
    assert!(routes(&legion, 100, &options).is_err());
    options.choices.insert(BigChoice::JoinLegion);
    assert!(routes(&legion, 100, &options).is_ok());
}

#[test]
fn acs_require_the_exact_line_and_reservations_survive_retries() {
    let mut options = Options {
        ac_limit: 100,
        ..Default::default()
    };
    let chain = routes(&BUY.replace("gold", "ac"), 100, &options).unwrap().remove(0);
    let line = chain.steps[0].action.as_ref().unwrap().describe();
    let run = |options: &Options| {
        play(false, vec![chain.clone()])
            .with(|g| {
                let c = g.classes.as_mut().unwrap();
                c.state.options = options.clone();
                c.fail = 1;
            })
            .play()
    };
    assert!(run(&options).starts.is_empty());
    options.approved_purchases.insert(line.clone());
    assert_eq!(run(&options).starts.len(), 1);
    options.ac_limit = 0;
    assert!(run(&options).starts.is_empty());
    options.ac_limit = 500;
    options.approved_purchases = [line.replace("17", "19")].into();
    assert!(run(&options).starts.is_empty());
}

#[test]
fn full_bag_needs_permission_and_two_full_stores_stop() {
    let run = |on, space| {
        play(false, routes(BUY, 100, &Default::default()).unwrap())
            .with(|g| {
                let state = &mut g.classes.as_mut().unwrap().state;
                state.bags.free = Some(0);
                state.bags.bank_free = Some(space);
                state.options.bank_moves = on;
            })
            .play()
    };
    assert!(run(false, 1).starts.is_empty());
    let game = run(true, 1);
    let actions = &game.classes.as_ref().unwrap().actions;
    assert!(actions[0].contains("Spare") && actions[1].contains("Buy Fighter"));
    let full = run(true, 0);
    assert_eq!(full.last().state, AioState::Stopped);
    assert!(full.last().why.contains("both full") && full.starts.is_empty());
}

#[test]
fn bank_out_wear_best_spot_and_restore_after_success_stop_error_and_disconnect() {
    for case in ["done", "stop", "error", "logout", "stuck"] {
        let mut world = play(true, vec![]).with(|g| {
            let c = g.classes.as_mut().unwrap();
            c.state.banked = true;
            c.state.options.bank_moves = true;
            c.stalled = case == "stuck";
            if case == "error" {
                c.fail = 1;
            }
        });
        if case == "stop" {
            world = world.at(2, |g| g.stop = Some("Stop".into()));
        }
        if case == "logout" {
            world = world.at(2, |g| g.me = None).at(12, |g| g.me = Some(hero(5)));
        }
        let g = world.play();
        let c = g.classes.as_ref().unwrap();
        assert_eq!(c.state.worn, ["Starter", "Blade"]);
        assert_eq!(c.restores, g.starts.len());
        assert!(g.starts[0].contains("low r1"));
        assert!(c.actions[0].contains("bank") && c.actions[1].contains("Wear Fighter"));
        assert!(c.actions.iter().any(|a| a.contains("rank 10")));
        match case {
            "stop" => assert_eq!(g.clock.as_secs(), 2),
            "error" => assert_eq!(c.restores, 2),
            "stuck" => {
                assert_eq!(c.restores, 4);
                assert!(reasons(&g)[0].contains("3 minutes"));
            }
            _ => assert_eq!(g.last().done.len(), 1),
        }
    }
}

#[test]
fn newly_bought_class_is_ranked_then_original_outfit_is_back() {
    let g = play(false, routes(BUY, 100, &Options::default()).unwrap())
        .with(|g| {
            g.steps
                .push((Target::ClassRank { name: "Fighter".into() }, State::Ready));
        })
        .play();
    assert_eq!(g.last().done.len(), 2);
    let c = g.classes.as_ref().unwrap();
    assert_eq!(c.state.rank, Some(10));
    assert_eq!(c.state.worn, ["Starter", "Blade"]);
    assert!(c.actions[0].contains("Buy Fighter"));
    assert!(c.actions[1].contains("Wear Fighter"));
}

#[test]
fn round1_held_class_needs_exact_merge_approval_at_zero_acs() {
    let mut options = Options::default();
    let mut chain = routes(MERGE, 100, &options).unwrap().remove(0);
    let mut stone = item("Stone");
    stone.category = "Class".into();
    stone.qty = 3;
    let bags = classes::Bags {
        bag: vec![stone],
        free: Some(2),
        ..Default::default()
    };
    let line = chain.steps.last().unwrap().action.as_ref().unwrap().describe();
    assert!(
        bags.prepare(&mut chain, "Fighter", &options)
            .unwrap_err()
            .contains(&line)
    );
    options.approved_purchases.insert(line);
    bags.prepare(&mut chain, "Fighter", &options).unwrap();
}

#[test]
fn round1_csv_quest_cannot_lose_the_listed_choice_member_or_rare_mark() {
    let csv = || {
        CsvFacts::from_text(
        "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n7,Test,false,1,false,-1,0,,,0,0,Stone,Fighter\n",
        "name,type,member,ac\nFighter,Class,false,false\n").unwrap()
    };
    for mark in [
        r#""listing":{"items":[{"name":"Legion Token","qty":1}]}"#,
        r#""memberOnly":true"#,
        r#""rare":true"#,
    ] {
        let wiki = format!(
            r#"{{"classes":[{{"name":"Fighter","url":"u","read":"d","memberOnly":false,"seasonal":false,"needs":{{}},"sources":[{{"kind":"quest","from":"Test",{mark}}}]}}]}}"#
        );
        let facts = WikiFacts::from_text(csv(), &wiki, r#"{"reputations":[]}"#).unwrap();
        let mut scan = Scan::nothing("unread");
        scan.member = Reading::Known(false);
        scan.level = Reading::Known(5);
        scan.all_classes = Reading::Known(());
        let mut goals = crate::aio::goals::Goals::default();
        goals
            .add(crate::aio::goals::GoalKind::Class { name: "Fighter".into() })
            .unwrap();
        let plan = crate::aio::plan::plan(&scan, &goals, &facts);
        let step = plan
            .steps
            .iter()
            .find(|s| matches!(s.target, Target::Class { .. }))
            .unwrap();
        assert!(step.sources.is_empty(), "{mark}: {step:?}");
    }
}

#[test]
fn round1_quest_approval_covers_every_part_and_equipment_is_rechecked() {
    use crate::gbot::BotCommand;
    use crate::host::{BotError, FlashArg, FlashHost};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Host(AtomicBool, AtomicBool, AtomicBool);
    impl FlashHost for Host {
        fn call(&self, name: &str, _: &[FlashArg]) -> Result<String, BotError> {
            Ok(match name {
                "isMapLoading" | "isQuestInProgress" => false,
                "canCompleteQuest" => {
                    // Equipment changes while waiting for the coordinator.
                    self.0.store(self.1.load(Ordering::Acquire), Ordering::Release);
                    true
                }
                "completeQuest" => {
                    self.2.store(true, Ordering::Release);
                    true
                }
                "isEquipped" => self.0.load(Ordering::Acquire),
                _ => panic!("unexpected call {name}"),
            }
            .to_string())
        }
    }
    let quests = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n7,Test,false,1,false,-1,0,,,0,0,Stone x3; Blade,Fighter\n";
    let items =
        "item_id,name,type,member,ac,temp\n123,Fighter,Class,0,0,0\n124,Blade,Sword,0,0,0\n125,Stone,Misc,0,0,0\n";
    let facts = CsvFacts::from_text(quests, items).unwrap();
    let t = |s: &str| parse_csv(s).unwrap();
    let data = RefData::from_tables(
        t(quests),
        t(items),
        t("map,monster\nhill,Wolf\n"),
        t("map,monster,item_or_objective\nhill,Wolf,Stone\nhill,Wolf,Blade\n"),
        t("shop_id,maps,items_seen,example_source\n"),
    )
    .unwrap();
    let mut options = Options::default();
    let mut blade = item("Blade");
    blade.category = "Sword".into();
    let bags = classes::Bags {
        bag: vec![blade],
        free: Some(3),
        ..Default::default()
    };
    let lines = classes::purchases(&data, &facts, "Fighter", &bags.bag);
    assert_eq!(lines.len(), 1);
    let line = lines.first().unwrap();
    assert!(line.contains("quest 7") && line.contains("using up 3 Stone, 1 Blade"));
    let mut chain = classes::routes(
        "Fighter",
        &[crate::aio::plan::Source::Quest(7)],
        &facts,
        &options,
        &data,
        &bags,
    )
    .unwrap()
    .remove(0);
    assert!(
        bags.prepare(&mut chain, "Fighter", &options)
            .unwrap_err()
            .contains(line)
    );
    options.approved_purchases.insert(line.replace("3 Stone", "2 Stone"));
    assert!(bags.prepare(&mut chain, "Fighter", &options).is_err());
    options.approved_purchases.insert(line.clone());
    bags.prepare(&mut chain, "Fighter", &options).unwrap();
    let use_up = classes::Consumption::from_chain(&chain, &options).unwrap();
    let cmd = chain
        .compile()
        .unwrap()
        .config
        .commands
        .into_iter()
        .find(|c| matches!(c, BotCommand::CompleteQuest { .. }))
        .unwrap();
    let bot = crate::Bot::new();
    let host = Arc::new(Host(
        AtomicBool::new(false),
        AtomicBool::new(true),
        AtomicBool::new(false),
    ));
    bot.state.update_player(crate::state::PlayerSnapshot {
        username: "Hero".into(),
        logged_in: true,
        alive: true,
        hp: 50,
        ..Default::default()
    });
    bot.set_host(host.clone());
    let running = AtomicBool::new(true);
    crate::control::exec::with_ctx(&bot, &running, Default::default(), |ctx| {
        assert!(use_up.turn_in(ctx, &cmd).is_err());
        assert!(!host.2.load(Ordering::Acquire));
        host.1.store(false, Ordering::Release);
        use_up.turn_in(ctx, &cmd).unwrap();
        assert!(host.2.load(Ordering::Acquire));
    })
    .unwrap();
    assert!(bot.logs.script_lines().iter().any(|s| s.contains(line)));
    bot.shutdown();
}

#[test]
fn round1_unapproved_gear_merge_skips_to_the_safe_shop() {
    let mut chains = routes(&format!("{BUY},{MERGE}"), 100, &Options::default()).unwrap();
    chains.reverse();
    for kind in ["Class", "Sword", "Armor", "Helm", "Cape", "Pet", "Amulet"] {
        let g = play(false, chains.clone())
            .with(|g| {
                let mut part = item("Stone");
                part.category = kind.into();
                g.classes.as_mut().unwrap().state.bags.bank.push(part);
            })
            .play();
        assert_eq!(g.starts.len(), 1);
        assert!(g.classes.unwrap().actions[0].contains("Buy Fighter"));
        assert!(
            g.notes
                .iter()
                .any(|n| n.contains("Approve") && n.contains("using up 3 Stone"))
        );
    }
}

#[test]
fn round1_owned_ingredient_still_needs_its_own_choice_on_quest_and_merge() {
    let csv = CsvFacts::from_text(
        "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n7,Test,false,1,false,-1,0,,,0,0,Stone,Fighter\n",
        "name,type,member,ac\nFighter,Class,false,false\nStone,Class,false,false\n").unwrap();
    let wiki = format!(
        r#"{{"classes":[
        {{"name":"Fighter","url":"u","read":"d","memberOnly":false,"seasonal":false,"needs":{{}},"sources":[{MERGE}]}},
        {{"name":"Stone","url":"v","read":"d","memberOnly":false,"seasonal":false,"needs":{{}},"sources":[{}]}}
    ]}}"#,
        MERGE.replace("Stone", "Legion Token")
    );
    let facts = WikiFacts::from_text(csv, &wiki, r#"{"reputations":[]}"#).unwrap();
    let mut scan = Scan::nothing("unread");
    scan.member = Reading::Known(false);
    scan.level = Reading::Known(5);
    scan.all_classes = Reading::Known(());
    scan.classes.push(crate::aio::scan::OwnedClass {
        name: "Stone".into(),
        rank: Reading::Known(1),
        in_bank: false,
    });
    let mut goals = crate::aio::goals::Goals::default();
    goals
        .add(crate::aio::goals::GoalKind::Class { name: "Fighter".into() })
        .unwrap();
    for expected in [0, 2] {
        let plan = crate::aio::plan::plan(&scan, &goals, &facts);
        let step = plan
            .steps
            .iter()
            .find(|s| matches!(&s.target, Target::Class {name} if name == "Fighter"))
            .unwrap();
        assert_eq!(step.sources.len(), expected, "{step:?}");
        goals.options.choices.insert(BigChoice::JoinLegion);
    }
}

/// Live, 20261226: an hour of ranking a class said "Rate not known yet" from start to end.
#[test]
fn ranking_a_class_shows_its_points_its_rate_and_the_time_left() {
    let mut world = play(true, vec![]).with(|g| {
        let c = g.classes.as_mut().unwrap();
        c.stalled = true;
        (c.state.rank, c.state.points) = (Some(6), 44_100);
    });
    for second in 1..250 {
        world = world.at(second, |g| g.classes.as_mut().unwrap().state.points += 100);
    }
    let game = world.at(250, |g| g.stop = Some("Stop".into())).play();
    let at = |secs| {
        let shown = game.shown.iter().filter(|s| s.rate_per_min.is_some() == (secs >= 120));
        shown.filter_map(|s| Some((s, s.step.as_ref()?))).find(|(_, s)| s.running_secs == secs).unwrap()
    };
    let (_, step) = at(60);
    assert_eq!((step.now, step.points_now, step.points_needed), (6, Some(6_000), Some(34_300)));
    let (later, step) = at(200);
    assert_eq!((step.points_now, later.rate_per_min), (Some(20_000), Some(6_000)));
    assert_eq!(later.time_left_secs, Some((302_500 - 64_100) / 100));
}

/// W2 P1-1: a failed attempt that sent no ACs gives its reservation back; one that may have keeps it.
#[test]
fn a_class_attempt_that_spent_no_acs_gives_its_reservation_back() {
    let options = Options { ac_limit: 100, ..Default::default() };
    let chain = routes(&BUY.replace("gold", "ac"), 100, &options).unwrap().remove(0);
    let line = chain.steps[0].action.as_ref().unwrap().describe();
    let run = |spent: Option<u64>| {
        play(false, vec![chain.clone()])
            .with(|g| {
                let c = g.classes.as_mut().unwrap();
                c.state.options = Options { approved_purchases: [line.clone()].into(), ..options.clone() };
                c.fail = 1;
                c.acs_spent = spent;
            })
            .play()
    };
    let free = run(Some(0));
    assert_eq!(free.starts.len(), 2, "the retry gets the ACs back");
    assert_eq!(free.last().done.len(), 1);
    for kept in [Some(100), None] {
        assert_eq!(run(kept).starts.len(), 1, "{kept:?}");
    }
}

/// W2 P2-4: the gold a class step is about to spend is not taken by a gear trip first.
#[test]
fn no_gear_trip_comes_before_a_class_step() {
    let game = play(false, routes(BUY, 100, &Default::default()).unwrap())
        .with(|g| {
            g.me = Some(Me { gold: 100_000, ..hero(18) });
            g.worn = Some(wear::worn(1));
            g.shop = Ok(wear::shop());
        })
        .play();
    assert!(game.trips.is_empty() && game.bought.is_empty(), "{:?}", game.trips);
    assert_eq!(game.starts.len(), 1);
    assert_eq!(game.last().done.len(), 1);
}

/// W1 P2-3: an outfit that can't go back on yet never hides why the run ended.
#[test]
fn a_pending_outfit_never_hides_why_the_run_ended() {
    let lost = play(true, vec![])
        .with(|g| g.classes.as_mut().unwrap().restore_fails = true)
        .at(2, |g| {
            g.me = None;
            g.end_run(RunOutcome::Disconnected, "The connection was lost.", false);
        })
        .play();
    assert_eq!(lost.last().state, AioState::Paused);
    assert_eq!(lost.last().pause_cause, Some(PauseCause::LoggedOut));
    assert!(lost.notes.iter().any(|n| n.contains("pending")), "{:?}", lost.notes);
    let done = play(true, vec![]).with(|g| g.classes.as_mut().unwrap().restore_fails = true).play();
    assert_eq!(done.last().state, AioState::Stopped);
    assert!(done.last().why.contains("pending"), "{}", done.last().why);
}
