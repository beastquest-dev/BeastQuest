use super::*;
use crate::engine::chain_act::ChainAction;
const WHO: Character = Character {
    level: 34,
    member: false,
};
fn sample(kind: Kind, s: &str) -> QuestChain {
    let g = read(s, Some(kind)).unwrap_or_else(|e| panic!("{s}: {e:?}"));
    let r = plan(g, WHO).unwrap_or_else(|e| panic!("{s}: {e}"));
    build(&r.goal.title(), r.steps, Settings::default()).unwrap()
}
#[test]
fn eight_tiles_finish_in_simulated_game() {
    for (kind, _, _, samples) in TILES {
        let c = sample(kind, samples[0]);
        let c = decode(&encode(&c).unwrap()).unwrap();
        let cmds = c.compile().unwrap().config.commands;
        let mut pc = 0;
        let mut kills = 0;
        let mut turn_ins = 0;
        let mut rank = 1;
        let mut merged = false;
        let mut bag = std::collections::HashMap::new();
        let jump = |name: &str| {
            cmds.iter()
                .position(|c| matches!(c,BotCommand::Label{name:n} if n==name))
                .unwrap()
        };
        for _ in 0..1000 {
            let cmd = &cmds[pc];
            pc += 1;
            match cmd {
                BotCommand::Statement {
                    kind,
                    value1,
                    value2,
                } => {
                    let yes = match kind {
                        S::LevelGreaterThan => 34 + kills > value1.parse::<i32>().unwrap(),
                        S::FactionRankGreaterThan => 1 + turn_ins > value2.parse::<i32>().unwrap(),
                        S::IntLessThan => false,
                        _ => panic!("{cmd:?}"),
                    };
                    if !yes {
                        pc += 1
                    }
                }
                BotCommand::GotoLabel { name } => pc = jump(name),
                BotCommand::KillFor {
                    quantity,
                    item_name,
                    ..
                } => {
                    kills += 1;
                    bag.insert(item_name, quantity.parse::<u32>().unwrap());
                }
                BotCommand::Kill { .. } => {
                    kills += 1;
                    rank += 1
                }
                BotCommand::CompleteQuest { .. } => turn_ins += 1,
                BotCommand::ChainAct {
                    action: ChainAction::RankAgain { rank: n, label },
                } => {
                    if rank < *n {
                        pc = jump(label)
                    }
                }
                BotCommand::ChainAct {
                    action: ChainAction::Merge { eats, .. },
                } => {
                    for p in eats {
                        assert!(bag[&p.item] >= p.count)
                    }
                    merged = true
                }
                BotCommand::Stop => break,
                BotCommand::Join { map, .. } => assert!(!map.is_empty()),
                BotCommand::Label { .. }
                | BotCommand::AcceptQuest { .. }
                | BotCommand::Log { .. }
                | BotCommand::Int { .. } => {}
                _ => panic!("{cmd:?}"),
            }
        }
        assert!(
            kills > 0 && matches!(cmds[pc - 1], BotCommand::Stop),
            "{kind:?}"
        );
        match kind {
            Kind::Reputation => assert_eq!(turn_ins, 9),
            Kind::Class => assert_eq!(rank, 10),
            Kind::Quest | Kind::Daily => assert_eq!(turn_ins, 1),
            Kind::Merge => assert!(merged),
            Kind::Level => assert_eq!(kills, 6),
            _ => assert_eq!(kills, 1),
        }
        println!("{kind:?} finished with {kills} fights and {turn_ins} turn-ins");
    }
}
#[test]
fn sentences() {
    let mut total = 0;
    for p in [
        "",
        "please ",
        "can you ",
        "i want to ",
        "help me ",
        "Please help me ",
    ] {
        for (words, k, n) in [
            ("farm 10 Bone Dust", Kind::Item, 10),
            ("get 3 Void Auras", Kind::Item, 3),
            ("complete Rattle Battle", Kind::Quest, 1),
            ("fight Escherion", Kind::Boss, 1),
            ("reach level 40", Kind::Level, 40),
            ("earn 1,000,000 gold", Kind::Level, 1000000),
            ("reach Evil rank 8", Kind::Reputation, 8),
            ("reputation Evil rank 8", Kind::Reputation, 8),
            ("get reputation with Evil 8", Kind::Reputation, 8),
            ("class Rogue rank 5", Kind::Class, 5),
            ("get class rank 9", Kind::Class, 9),
            ("merge Assault Pack", Kind::Merge, 1),
            ("do Bad Reputation", Kind::Daily, 1),
        ] {
            let text = format!("{p}{words}.");
            let g = read(&text, None).unwrap_or_else(|e| panic!("{text}: {e:?}"));
            assert_eq!((g.kind, g.count), (k, n));
            total += 1;
        }
    }
    for s in [
        "farm 10 blood gems then turn in the quest",
        "please",
        "farm gold",
        "level 101",
        "rank 14",
        "some thing",
        "farm 0 Bone Dust",
        "999999999999 gold",
        "level 30 40",
        "",
    ] {
        assert!(read(s, None).is_err(), "{s}");
        total += 1
    }
    assert!(!read("Daily quest", None).unwrap_err().choices.is_empty());
    let a = read("Farm 10 blood gems then turn in the quest", None).unwrap_err();
    assert_eq!(a.choices.len(), 2);
    let r = plan(a.choices[0].clone(), WHO).unwrap();
    assert!(matches!(r.steps[0].until, Some(Until::Reward(_, 10))));
    assert_eq!(r.steps[0].quest, 3743);
    println!("{total} sentences");
}
#[test]
fn a_title_drops_the_wiki_page_marks_but_keeps_real_ones() {
    let title = |s: &str| read(s, None).unwrap().title();
    assert_eq!(title("defeat Escherion"), "Escherion");
    assert_eq!(title("5 Bone Dust"), "5 Bone Dust");
    assert_eq!(title("The Encroaching Shadows (Daily)"), "The Encroaching Shadows (Daily)");
    let p = plan(read("defeat Escherion", None).unwrap(), WHO).unwrap();
    assert_eq!(p.goal.name, "Escherion (Monster) (1)");
}
/// Live, 20261226: 71 Undead Mages in /warundead gave no Mirror Realm Token. The wiki page has four
/// versions of that monster, and only the one in Brightfall and the OverWorld drops it.
#[test]
fn a_drop_is_hunted_only_on_the_maps_of_the_version_that_gives_it() {
    let r = plan(read("Mirror Realm Token", None).unwrap(), WHO).unwrap();
    let other_ways = r.alternatives.iter().flatten();
    for s in r.steps.iter().chain(other_ways) {
        if s.monsters == ["Undead Mage"] {
            assert!(["overworld", "brightfall"].contains(&s.map.as_str()), "{}", s.map);
        }
    }
}
#[test]
fn a_shop_that_spells_the_name_differently_still_gives_the_price() {
    let r = plan(read("merge Face Of The Piercer", None).unwrap(), WHO).unwrap();
    let last = r.steps.last().unwrap();
    assert!(
        matches!(&last.action, Some(ChainAction::Merge { price: Some(10000), eats, .. }) if eats[0].count == 10),
        "{:?}",
        last.action
    );
}
#[test]
fn blocked_and_alternatives() {
    for (s, why) in [
        ("Escherion Pet", "members"),
        ("Battleon Defender Mace", "rare"),
        ("Escherion Giftbork", "seasonal"),
        ("Doom Heart", "group boss"),
    ] {
        assert!(
            plan(read(s, None).unwrap(), WHO).unwrap_err().contains(why),
            "{s}"
        );
    }
    assert!(
        plan(
            read("Escherion Pet", None).unwrap(),
            Character {
                member: true,
                ..WHO
            }
        )
        .is_ok()
    );
}
#[test]
fn hostile_codes_and_round() {
    let c = sample(Kind::Merge, "Assault Pack");
    let code = encode(&c).unwrap();
    for s in [
        "BQ1-!".into(),
        "BQ1-AAAA".into(),
        "x".repeat(10000),
        format!("{code}AAAA"),
    ] {
        assert!(decode(&s).is_err())
    }
    let test = round(&c).unwrap();
    let f = test.farm.unwrap();
    assert_eq!(f.steps.len(), 1);
    assert_eq!(f.steps[0].count, 1);
    assert!(import(&c.to_json().replace("\"ac\": false", "\"ac\": true")).is_err());
}

#[test]
fn compact_goal_codes_replan_and_edited_codes_keep_the_edits() {
    let goal = read("Farm 5 Bone Dust", None).unwrap();
    let route = plan(goal.clone(), WHO).unwrap();
    let mut c = build(
        &goal.title(),
        route.steps,
        Settings {
            bank: true,
            retry: true,
            ..Default::default()
        },
    )
    .unwrap();
    let code = share(&c, &goal, WHO).unwrap();
    assert!(code.len() < 40);
    assert_eq!(receive(&code, WHO).unwrap().to_json(), c.to_json());
    c.farm.as_mut().unwrap().steps[0].count = 9;
    assert_eq!(
        receive(&share(&c, &goal, WHO).unwrap(), WHO)
            .unwrap()
            .to_json(),
        c.to_json()
    );
    for s in [
        "BQ-0-1-YQ==",
        "BQ-9-1-YQ==",
        "BQ-1-0-YQ==",
        "BQ-1-1-YQ==-extra",
        "BQ-6-999-eA==",
    ] {
        assert!(receive(s, WHO).is_err())
    }
}
#[test]
fn verified_story_and_reward_and_an_impossible_edit() {
    let c = sample(Kind::Quest, "Story to Killer Queen");
    assert_eq!(
        c.farm
            .unwrap()
            .steps
            .iter()
            .map(|s| s.quest)
            .collect::<Vec<_>>(),
        [658, 659]
    );
    assert_eq!(read("finish the Killer Queen story", None).unwrap().name, "Story to Killer Queen");
    let ask = read("finish the Bludrut story", None).unwrap_err();
    assert!(ask.question.contains("Which quest ends that story?"), "{}", ask.question);
    let mut r = plan(read("Void Aura", None).unwrap(), WHO).unwrap();
    assert_eq!(r.steps.iter().filter(|s| s.quest == 4432).count(), 10);
    r.steps.last_mut().unwrap().map = "nowhere".into();
    assert!(check_route(&r, WHO).is_err());
}
#[test]
fn hostile_compressed_shape_and_expansion() {
    use std::io::Write;
    for raw in [
        "x".repeat(65537),
        r#"{"format":"beastquest-chain","version":3,"name":"Bad","script":"buy"}"#.to_owned(),
    ] {
        let mut zip = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        zip.write_all(raw.as_bytes()).unwrap();
        let code = format!(
            "BQ1-{}",
            crate::control::protocol::base64_encode(&zip.finish().unwrap())
        );
        assert!(decode(&code).is_err());
    }
}
#[test]
fn full_bag_never_banks_equipped_or_required_gear() {
    use crate::state::SimpleItem;
    let mut c = sample(Kind::Item, "Bone Dust");
    let mut wear = ChainStep::new(0, "");
    wear.action = Some(ChainAction::Wear {
        item: "Set sword".into(),
    });
    c.steps.push(wear);
    let items = ["Worn", "Set sword", "Bone Dust", "Spare"].map(|name| SimpleItem {
        name: name.into(),
        category: "Sword".into(),
        is_ac: true,
        equipped: name == "Worn",
        ..Default::default()
    });
    assert!(banking(&c, &items, 5).is_none());
    assert!(
        matches!(banking(&c,&items,4).unwrap().action,Some(ChainAction::BankIn{item,..}) if item=="Spare")
    )
}

#[test]
fn old_hunts_open_as_steps_and_unsafe_commands_are_refused() {
    let mut config = BotConfig {
        commands: vec![
            BotCommand::Join {
                map: "battleunderb".into(),
                cell: "Enter".into(),
                pad: "Spawn".into(),
            },
            BotCommand::KillFor {
                monster: "Skeleton Warrior".into(),
                item_name: "Bone Dust".into(),
                quantity: "10".into(),
                is_temp: false,
                hunt: true,
                quest_id: 0,
            },
            BotCommand::Stop,
        ],
        ..Default::default()
    };
    let raw = config.to_gbot_json().unwrap();
    let c = legacy(&raw).unwrap().chain;
    let step = &c.farm.as_ref().unwrap().steps[0];
    assert_eq!(step.count, 10);
    assert!(sentence(step).contains("Skeleton Warrior"));
    assert!(!sentence(step).contains("(Enter)"));
    config.commands.insert(
        0,
        BotCommand::Sell {
            item_name: "Bone Dust".into(),
        },
    );
    assert!(legacy(&config.to_gbot_json().unwrap()).is_err());
}

#[test]
fn options_compile_and_the_one_round_test_cannot_repeat_or_spend() {
    let mut c = sample(Kind::Level, "Level 40");
    c.settings = Some(Settings {
        rest: 42,
        skills: vec![2, 4, 3, 1],
        reconnect: true,
        boosts: vec![(9, "Gold Boost".into())],
        ..Default::default()
    });
    let config = c.compile().unwrap().config;
    assert_eq!(config.rest_below, 42);
    assert!(config.auto_relogin);
    assert_eq!(
        config
            .skills
            .iter()
            .map(|s| s.index.as_str())
            .collect::<Vec<_>>(),
        ["2", "4", "3", "1"]
    );
    let test = round(&c).unwrap().compile().unwrap().config;
    assert!(test.boosts.is_empty());
    assert!(!test.commands.iter().any(|cmd| matches!(
        cmd,
        BotCommand::Statement {
            kind: S::LevelGreaterThan,
            ..
        } | BotCommand::ChainAct { .. }
    )));
    assert_eq!(
        test.commands
            .iter()
            .filter(|cmd| matches!(cmd, BotCommand::Kill { .. }))
            .count(),
        1
    );
}

#[test]
fn legacy_preserves_settings_and_names_every_omission() {
    let mut cfg = BotConfig {
        commands: vec![
            BotCommand::Join {
                map: "battleon".into(),
                cell: "Enter".into(),
                pad: "Spawn".into(),
            },
            BotCommand::Kill {
                monster: "Frogzard".into(),
                hunt: true,
            },
            BotCommand::Stop,
        ],
        skills: vec![SkillEntry {
            index: "3".into(),
            text: "3".into(),
            ..Default::default()
        }],
        drops: vec!["Bone Dust".into()],
        items: vec!["Old gear".into()],
        boosts: vec![BoostEntry {
            id: 7,
            name: "Gold Boost".into(),
        }],
        auto_relogin: true,
        enable_pickup_all: true,
        hide_players: true,
        skill_delay: 900,
        ..Default::default()
    };
    cfg.extra.insert("RestBelow".into(), 40.into());
    cfg.extra.insert("Equipment".into(), "Old gear".into());
    let old = legacy(&cfg.to_gbot_json().unwrap()).unwrap();
    let c = old.chain.compile().unwrap().config;
    assert_eq!(c.rest_below, 40);
    assert_eq!(c.skills[0].index, "3");
    assert_eq!(c.boosts[0].id, 7);
    assert!(c.auto_relogin && c.enable_pickup_all);
    assert_eq!(c.drop_filter.unwrap().keep, ["Bone Dust"]);
    for label in [
        "Equipment set",
        "Items to equip or carry",
        "Hide players",
        "Wait between skills",
    ] {
        assert!(old.omitted.iter().any(|s| s == label), "{:?}", old.omitted);
    }
}

/// Live, 20261226: a rank 3 Healer without enhancements was put on for a boss over a rank 10
/// Warrior, since only Healer has a boss setup.
#[test]
fn a_class_far_behind_the_best_one_is_not_picked_for_its_setup() {
    use crate::state::{PlayerSnapshot, SimpleItem};
    let bot = crate::Bot::new();
    bot.state.update_player(PlayerSnapshot { logged_in: true, class_name: "Warrior".into(), class_rank: 10, ..Default::default() });
    let class = |name: &str, qty, enh_level| SimpleItem {
        name: name.into(), qty, enh_level, category: "Class".into(), equipped: name == "Warrior", ..Default::default()
    };
    let pick = |healer: SimpleItem| {
        *bot.state.inventory.write() = vec![healer, class("Warrior", 302500, 21)];
        class_for(&bot, true)
    };
    assert_eq!(pick(class("Healer", 3821, 1)).as_deref(), Some("Warrior"));
    assert_eq!(pick(class("Healer", 302500, 1)).as_deref(), Some("Warrior"));
    assert_eq!(pick(class("Healer", 302500, 21)).as_deref(), Some("Healer"));
}

/// Live, 20261226: Mine Crafting gives one metal of the player's choice. The bot farmed the parts
/// and then could not turn the quest in, since nobody had chosen.
#[test]
fn a_daily_with_a_choice_asks_which_reward_and_takes_it() {
    let ask = read("daily Mine Crafting", None).unwrap_err();
    assert_eq!(ask.question, "Which reward do you want?");
    let names: Vec<_> = ask.choices.iter().map(|g| g.name.as_str()).collect();
    assert!(names.contains(&"Aluminum") && names.contains(&"Silver"), "{names:?}");
    for g in ask.choices {
        let route = plan(g.clone(), WHO).unwrap();
        assert!(route.steps.iter().all(|s| s.quest == 2091), "{}", g.name);
        assert!(route.steps.last().unwrap().reward > 0, "{}", g.name);
    }
    let route = plan(read("Aluminum", None).unwrap(), WHO).unwrap();
    assert_eq!(route.steps.last().unwrap().reward, 11608);
}
