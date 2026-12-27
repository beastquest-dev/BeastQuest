use super::*;

fn goto(name: &str) -> BotCommand {
    BotCommand::GotoLabel { name: name.into() }
}
fn label(name: &str) -> BotCommand {
    BotCommand::Label { name: name.into() }
}
fn ask(kind: StatementKind, value1: &str, value2: &str) -> BotCommand {
    BotCommand::Statement {
        kind,
        value1: value1.into(),
        value2: value2.into(),
    }
}
fn cell(name: &str) -> BotCommand {
    BotCommand::MoveToCell {
        cell: name.into(),
        pad: "Left".into(),
    }
}
fn accept(quest_id: i32) -> BotCommand {
    BotCommand::AcceptQuest { quest_id }
}
fn turn_in(quest_id: i32) -> BotCommand {
    BotCommand::CompleteQuest {
        quest_id,
        item_id: -1,
        qty: 1,
    }
}
fn collect(item: &str) -> BotCommand {
    BotCommand::GetDrop {
        item_name: item.into(),
    }
}
fn script(commands: Vec<BotCommand>) -> BotConfig {
    BotConfig {
        commands,
        enable_pickup_all: false,
        ..Default::default()
    }
}
fn told(commands: Vec<BotCommand>) -> Vec<(Vec<usize>, String)> {
    dead_ends(&script(commands), true, Some(&tables()))
}

fn tables() -> RefData {
    let t = |head: &str, rows: &[&str]| -> Vec<Vec<String>> {
        std::iter::once(&head)
            .chain(rows)
            .map(|r| r.split('|').map(str::to_string).collect())
            .collect()
    };
    RefData::from_tables(
        t(
            "quest_id|name|member|level|once|slot|value|faction_id|faction_rep|gold|xp|requirements|rewards",
            &[
                "10|First Steps|false|1|true|-1|0|1|0|0|0||",
                "11|Bone Tax|false|1|false|-1|0|1|0|0|0|Old Relic x1|",
                "12|Relic Hunt|false|1|false|-1|0|1|0|0|0||Old Relic x1",
                "13|Bone Hunt|false|1|false|-1|0|1|0|0|0|Old Relic x1; Bone x5|",
            ],
        ),
        t(
            "item_id|name|type|member|ac|temp|max_stack|link|file|meta",
            &["1|Old Relic|Item|0|0|0|1|||", "2|Bone|Item|0|0|1|5|||"],
        ),
        t("map|monster", &[]),
        t("map|monster|item_or_objective", &[]),
        t("shop_id|maps|items_seen|source_count|example_source", &[]),
    )
    .unwrap()
}

#[test]
fn a_one_time_quest_taken_again_is_named() {
    use StatementKind::*;
    let take = |id: i32, more: Vec<BotCommand>| {
        let mut steps = more;
        steps.extend([
            label("A"),
            accept(id),
            ask(QuestNotInProgress, &id.to_string(), ""),
            goto("a"),
            cell("r2"),
        ]);
        steps
    };
    assert_eq!(
        told(take(10, vec![])),
        [(
            vec![3],
            "Quest 10 \"First Steps\" can be done only once: when your character has done it, the script waits here"
                .to_string()
        )]
    );
    assert_eq!(told(take(12, vec![])), []);
    // It looks first, so it knows.
    assert_eq!(
        told(take(
            10,
            vec![ask(QuestCompletedOnce, "10", ""), cell("r2")]
        )),
        []
    );
    // It gives up after some tries.
    let mut tries = take(10, vec![]);
    tries.splice(
        3..4,
        [
            goto("B"),
            cell("r2"),
            label("B"),
            ask(IntLessThan, "n", "5"),
            goto("A"),
        ],
    );
    assert_eq!(told(tries), []);
    assert_eq!(dead_ends(&script(take(10, vec![])), true, None), []);
}

#[test]
fn a_cell_it_never_goes_to_is_named() {
    use StatementKind::*;
    let wait = |to: &str, at: &str| {
        vec![
            label("A"),
            cell(to),
            ask(CellIsNot, at, ""),
            BotCommand::Index {
                index: 2,
                op: IndexOp::Up,
            },
            cell(to),
        ]
    };
    assert_eq!(
        told(wait("Blank", "Wait")),
        [(
            vec![3],
            "Waits to be in \"Wait\", a part of the map it never goes to".to_string()
        )]
    );
    assert_eq!(told(wait("Wait", "wait")), []);
    assert_eq!(told(wait("Blank", "Enter")), []);
    assert_eq!(told(wait("[room]", "Wait")), []);
    let mut hunting = wait("Blank", "Wait");
    hunting[1] = BotCommand::Kill {
        monster: "*".into(),
        hunt: true,
    };
    assert_eq!(told(hunting), []);
    // A walk through a door ends in the next cell.
    let mut walking = wait("Blank", "Wait");
    walking[1] = BotCommand::Walk { x: 900, y: 300 };
    assert_eq!(told(walking), []);
    let mut door = wait("Blank", "Wait");
    door[1] = BotCommand::Packet {
        packet: "%xt%zm%mtcid%1%5%".into(),
        delay_ms: 0,
        spam_times: 1,
        to_client: false,
    };
    assert_eq!(told(door), []);
}

#[test]
fn waiting_for_other_players_is_named() {
    use StatementKind::*;
    let wait = |kind, count: &str| vec![label("A"), ask(kind, count, ""), goto("A"), cell("r2")];
    let group = "Needs a group: it waits until enough other players are there".to_string();
    assert_eq!(
        told(wait(PlayersLessThan, "[many]")),
        [(vec![2], group.clone())]
    );
    assert_eq!(told(wait(PlayersLessThan, "4")), [(vec![2], group)]);
    // You are one player yourself, and waiting for a quiet room is no group.
    assert_eq!(told(wait(PlayersLessThan, "1")), []);
    assert_eq!(told(wait(PlayersGreaterThan, "1")), []);
}

#[test]
fn a_mixed_up_quest_number_is_named() {
    let ready = |quest: i32| BotCommand::Statement {
        kind: StatementKind::QuestCompleted,
        value1: quest.to_string(),
        value2: String::new(),
    };
    let asks = BotCommand::Packet {
        packet: "%xt%zm%getQuests%1%56%57%".into(),
        delay_ms: 0,
        spam_times: 1,
        to_client: false,
    };
    assert_eq!(
        told(vec![asks, accept(57), ready(57), turn_in(56)]),
        [(
            vec![4],
            "Waits for quest 57 but turns in quest 56, and never turns in 57".to_string()
        )]
    );
    assert_eq!(told(vec![accept(57), ready(57), turn_in(57)]), []);
    // Two quests with nothing between them to say they were mixed up.
    assert_eq!(told(vec![accept(57), turn_in(56)]), []);
    assert_eq!(
        told(vec![accept(57), ready(57), turn_in(56), turn_in(57)]),
        []
    );
    // The run turns in a quest on the list by itself.
    let listed = BotCommand::AddQuestList {
        quest_id: 57,
        item_id: -1,
    };
    assert_eq!(told(vec![listed, accept(57), ready(57), turn_in(56)]), []);
}

#[test]
fn an_item_the_quest_asks_for_and_the_script_never_collects_is_named() {
    assert_eq!(
        told(vec![accept(11), turn_in(11)]),
        [(
            vec![2],
            "Quest 11 \"Bone Tax\" asks for Old Relic x1, which the script never collects"
                .to_string()
        )]
    );
    assert_eq!(
        told(vec![accept(11), collect("old relic"), turn_in(11)]),
        []
    );
    assert_eq!(
        told(vec![accept(12), turn_in(12), accept(11), turn_in(11)]),
        []
    );
    let mut all = script(vec![accept(11), turn_in(11)]);
    all.enable_pickup_all = true;
    assert_eq!(dead_ends(&all, true, Some(&tables())), []);
    // The script knows a thing of this quest by another name, so the relic may be renamed too.
    assert_eq!(
        told(vec![accept(13), collect("Dusty Relic"), turn_in(13)]),
        []
    );
    let named = told(vec![accept(13), collect("Bone"), turn_in(13)]);
    assert_eq!(named.len(), 1);
    // The other script may collect it.
    assert_eq!(
        dead_ends(
            &script(vec![accept(11), turn_in(11)]),
            false,
            Some(&tables())
        ),
        []
    );
}

/// Counts each text over the owner's own library, to see whether a rule is too loud.
/// `cargo test -p grimlite_bot --lib -- --ignored --nocapture dead_ends_in_the_library`
#[test]
#[ignore = "reads the script library on this Mac"]
fn dead_ends_in_the_library() {
    let data = RefData::load(&default_data_dir()).unwrap();
    let mut to_read = vec![super::super::default_library_root()];
    while let Some(dir) = to_read.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                to_read.push(path);
            } else if path.extension().is_some_and(|e| e == "gbot") {
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let text = String::from_utf8_lossy(&bytes);
                let Ok(cfg) = BotConfig::from_gbot_json(text.trim_start_matches('\u{feff}')) else {
                    continue;
                };
                let alone = !cfg
                    .commands
                    .iter()
                    .any(|c| matches!(c, BotCommand::LoadBot { .. }));
                for (steps, what) in dead_ends(&cfg, alone, Some(&data)) {
                    println!(
                        "DEAD\t{}\t{:?}\t{what}",
                        path.file_name().unwrap().to_string_lossy(),
                        steps
                    );
                }
            }
        }
    }
}
