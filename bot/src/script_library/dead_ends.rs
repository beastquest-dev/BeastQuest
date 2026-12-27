//! Places where a script can only wait forever, because of how its author wrote it: a one-time
//! quest it takes again, a room it never walks into, players who aren't there, a quest number it
//! mixed up, an item it never collects.
//!
//! The steps are followed as a map of jumps with one answer held fixed ("quest 710 can't be
//! taken"). When every path from there leads back to the same question and none leads out, the
//! script stands still. Anything that can't be read from the file (a jump to a name in a
//! variable, another script started in the loop) counts as a way out, so nothing is said on a
//! guess.

use super::data::{default_data_dir, RefData};
use crate::gbot::{BotCommand, BotConfig, IndexOp, StatementKind};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

/// The quest and item lists beside the library, read once. `None` when they aren't installed, and
/// in tests, which bring their own.
pub(super) fn installed_data() -> Option<&'static RefData> {
    static DATA: OnceLock<Option<RefData>> = OnceLock::new();
    if cfg!(test) {
        return None;
    }
    DATA.get_or_init(|| RefData::load(&default_data_dir()).ok())
        .as_ref()
}

/// The dead ends of one script, as (steps counted from 1, what happens there). `alone`: it starts
/// no other script and no other script started it.
pub(super) fn dead_ends(
    cfg: &BotConfig,
    alone: bool,
    data: Option<&RefData>,
) -> Vec<(Vec<usize>, String)> {
    let mut found: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut add = |what: String, step: usize| {
        let steps = found.entry(what).or_default();
        if steps.last() != Some(&step) {
            steps.push(step);
        }
    };
    if alone {
        never_entered(cfg, &mut add);
        needs_players(cfg, &mut add);
        mixed_up_quest(cfg, &mut add);
    }
    if let Some(data) = data {
        one_time_quest(cfg, data, &mut add);
        if alone {
            never_collected(cfg, data, &mut add);
        }
    }
    found
        .into_iter()
        .map(|(what, steps)| (steps, what))
        .collect()
}

/// The steps the script goes round in, when `at` is a question whose answer never changes and no
/// path leads out. `answer` gives the fixed answer of a step, `None` when it can go either way.
fn stuck_loop(
    cfg: &BotConfig,
    at: usize,
    answer: &dyn Fn(&BotCommand) -> Option<bool>,
) -> Option<BTreeSet<usize>> {
    let steps = &cfg.commands;
    let mut seen = BTreeSet::new();
    let mut to_do = vec![at];
    let mut comes_back = false;
    while let Some(i) = to_do.pop() {
        // Past the last step the script starts over: that is a round, not a dead end.
        let step = steps.get(i)?;
        if !seen.insert(i) {
            comes_back |= i == at;
            continue;
        }
        match step {
            BotCommand::GotoLabel { name } => {
                if name.contains(['[', '{']) {
                    return None;
                }
                let label = steps.iter().position(
                    |c| matches!(c, BotCommand::Label { name: n } if n.eq_ignore_ascii_case(name)),
                );
                to_do.push(label.unwrap_or(i + 1));
            }
            BotCommand::Index { index, op } => {
                let n = usize::try_from(*index).unwrap_or(0);
                to_do.push(match op {
                    IndexOp::Up => i.saturating_sub(n),
                    IndexOp::Down => i + n,
                    IndexOp::Goto => n,
                });
            }
            BotCommand::Statement { .. } => match answer(step) {
                Some(true) => to_do.push(i + 1),
                Some(false) => to_do.push(i + 2),
                None => to_do.extend([i + 1, i + 2]),
            },
            BotCommand::Stop
            | BotCommand::StopWithMessage { .. }
            | BotCommand::Restart
            | BotCommand::Return
            | BotCommand::Logout
            | BotCommand::LoadBot { .. }
            | BotCommand::ChainAct { .. }
            | BotCommand::Unknown { .. } => return None,
            _ => to_do.push(i + 1),
        }
    }
    comes_back.then_some(seen)
}

fn never_entered(cfg: &BotConfig, add: &mut dyn FnMut(String, usize)) {
    let mut goes_to: BTreeSet<String> = BTreeSet::new();
    for step in &cfg.commands {
        match step {
            BotCommand::MoveToCell { cell, .. }
            | BotCommand::Join { cell, .. }
            | BotCommand::JoinRoom { cell, .. }
            | BotCommand::ShortHunt { cell, .. }
            | BotCommand::QuestHunt { cell, .. } => {
                goes_to.insert(cell.trim().to_ascii_lowercase());
            }
            // Where these end up can't be read from the file.
            BotCommand::GotoPlayer { .. }
            | BotCommand::Yulgar
            | BotCommand::SpecialHandler { .. } => return,
            BotCommand::Packet { packet, .. }
                if packet.to_ascii_lowercase().contains("movetocell") =>
            {
                return
            }
            _ => {}
        }
    }
    if goes_to.iter().any(|c| c.contains(['[', '{'])) {
        return;
    }
    for (i, step) in cfg.commands.iter().enumerate() {
        let BotCommand::Statement {
            kind: StatementKind::CellIs | StatementKind::CellIsNot,
            value1,
            ..
        } = step
        else {
            continue;
        };
        let cell = value1.trim();
        // The game itself puts you in these on arrival and after a death.
        let arrival = ["", "enter", "spawn"].contains(&cell.to_ascii_lowercase().as_str());
        if arrival || cell.contains(['[', '{']) || goes_to.contains(&cell.to_ascii_lowercase()) {
            continue;
        }
        let answer = |c: &BotCommand| match c {
            BotCommand::Statement { kind, value1, .. }
                if value1.trim().eq_ignore_ascii_case(cell) =>
            {
                match kind {
                    StatementKind::CellIs => Some(false),
                    StatementKind::CellIsNot => Some(true),
                    _ => None,
                }
            }
            _ => None,
        };
        let Some(round) = stuck_loop(cfg, i, &answer) else {
            continue;
        };
        // A hunt goes from cell to cell by itself, and a walk can lead through a door.
        let moves = round.iter().any(|&s| match &cfg.commands[s] {
            BotCommand::Kill { hunt, .. } | BotCommand::KillFor { hunt, .. } => *hunt,
            BotCommand::Walk { .. } => true,
            BotCommand::Packet { packet, .. } => {
                packet.contains("%mtcid%") || packet.contains("%mv%")
            }
            _ => false,
        });
        if !moves {
            add(
                format!("Waits to be in \"{cell}\", a part of the map it never goes to"),
                i + 1,
            );
        }
    }
}

fn needs_players(cfg: &BotConfig, add: &mut dyn FnMut(String, usize)) {
    // The answer with nobody else around, for a step that counts players.
    let answer = |c: &BotCommand| {
        let BotCommand::Statement {
            kind,
            value1,
            value2,
        } = c
        else {
            return None;
        };
        let (count, fewer) = match kind {
            StatementKind::PlayersLessThan | StatementKind::PlayerInMyCellLessThan => {
                (value1, true)
            }
            StatementKind::PlayersGreaterThan | StatementKind::PlayerInMyCellGreaterThan => {
                (value1, false)
            }
            StatementKind::PlayersInCellLessThan => (value2, true),
            StatementKind::PlayersInCellGreaterThan => (value2, false),
            _ => return None,
        };
        let count = count.trim();
        let more_than_you = match count.parse::<i32>() {
            Ok(n) => n >= if fewer { 2 } else { 1 },
            Err(_) => count.starts_with('['),
        };
        more_than_you.then_some(fewer)
    };
    for (i, step) in cfg.commands.iter().enumerate() {
        if answer(step).is_some() && stuck_loop(cfg, i, &answer).is_some() {
            add(
                "Needs a group: it waits until enough other players are there".to_string(),
                i + 1,
            );
        }
    }
}

/// Quest numbers the script takes and turns in; the steps are of the turn-ins. `None` when some
/// can't be read from the file.
fn quest_numbers(cfg: &BotConfig) -> Option<(BTreeSet<i32>, BTreeMap<i32, usize>)> {
    let mut taken: BTreeSet<i32> = BTreeSet::new();
    let mut turned_in = BTreeMap::new();
    for (i, step) in cfg.commands.iter().enumerate() {
        match step {
            BotCommand::AcceptQuest { quest_id } => {
                taken.insert(*quest_id);
            }
            BotCommand::CompleteQuest { quest_id, .. } => {
                turned_in.entry(*quest_id).or_insert(i + 1);
            }
            BotCommand::AcceptQuestVar { .. }
            | BotCommand::CompleteQuestVar { .. }
            | BotCommand::ChainAct { .. }
            | BotCommand::Unknown { .. } => return None,
            // Asking what a quest is takes nothing and turns nothing in.
            BotCommand::Packet { packet, .. }
                if packet
                    .to_ascii_lowercase()
                    .replace("getquests", "")
                    .contains("quest") =>
            {
                return None
            }
            _ => {}
        }
    }
    Some((taken, turned_in))
}

/// Quests the script keeps on its list, which the run takes and turns in by itself.
fn listed_quests(cfg: &BotConfig) -> BTreeSet<i32> {
    let steps = cfg.commands.iter().filter_map(|c| match c {
        BotCommand::AddQuestList { quest_id, .. } => Some(*quest_id),
        _ => None,
    });
    cfg.quests.iter().map(|q| q.id).chain(steps).collect()
}

fn mixed_up_quest(cfg: &BotConfig, add: &mut dyn FnMut(String, usize)) {
    let Some((taken, turned_in)) = quest_numbers(cfg) else {
        return;
    };
    let listed = listed_quests(cfg);
    // The quest the script last looked at, and whether that was to see if it can be turned in.
    let mut ready: Option<i32> = None;
    for (i, step) in cfg.commands.iter().enumerate() {
        match step {
            BotCommand::Statement {
                kind: StatementKind::QuestCompleted | StatementKind::QuestNotCompleted,
                value1,
                ..
            } => ready = value1.trim().parse().ok(),
            BotCommand::AcceptQuest { .. } => ready = None,
            BotCommand::CompleteQuest { quest_id, .. } => {
                let Some(left) = ready.take() else {
                    continue;
                };
                if left != *quest_id
                    && taken.contains(&left)
                    && !turned_in.contains_key(&left)
                    && !listed.contains(&left)
                {
                    add(format!("Waits for quest {left} but turns in quest {quest_id}, and never turns in {left}"), i + 1);
                }
            }
            _ => {}
        }
    }
}

fn one_time_quest(cfg: &BotConfig, data: &RefData, add: &mut dyn FnMut(String, usize)) {
    let number = |v: &str| v.trim().parse::<i32>().ok();
    // A script that asks whether the quest was done already leaves it alone the second time.
    let asked: BTreeSet<i32> = cfg
        .commands
        .iter()
        .filter_map(|c| match c {
            BotCommand::Statement {
                kind:
                    StatementKind::QuestCompletedOnce
                    | StatementKind::QuestNotCompletedOnce
                    | StatementKind::QuestAvailable
                    | StatementKind::QuestNotAvailable,
                value1,
                ..
            } => number(value1),
            _ => None,
        })
        .collect();
    for (i, step) in cfg.commands.iter().enumerate() {
        let BotCommand::Statement {
            kind: StatementKind::QuestInProgress | StatementKind::QuestNotInProgress,
            value1,
            ..
        } = step
        else {
            continue;
        };
        let Some(quest) = number(value1)
            .and_then(|id| data.quest(id))
            .filter(|q| q.once && !asked.contains(&q.id))
        else {
            continue;
        };
        let answer = |c: &BotCommand| match c {
            BotCommand::Statement { kind, value1, .. } if number(value1) == Some(quest.id) => {
                match kind {
                    StatementKind::QuestInProgress | StatementKind::QuestCompleted => Some(false),
                    StatementKind::QuestNotInProgress | StatementKind::QuestNotCompleted => {
                        Some(true)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        if stuck_loop(cfg, i, &answer).is_some() {
            add(
                format!(
                    "Quest {} \"{}\" can be done only once: when your character has done it, the script waits here",
                    quest.id, quest.name
                ),
                i + 1,
            );
        }
    }
}

fn never_collected(cfg: &BotConfig, data: &RefData, add: &mut dyn FnMut(String, usize)) {
    let Some((taken, turned_in)) = quest_numbers(cfg) else {
        return;
    };
    // What these bring in isn't named in the file.
    let unnamed = cfg.commands.iter().any(|c| {
        matches!(
            c,
            BotCommand::MapItem { .. }
                | BotCommand::Buy { by_id: true, .. }
                | BotCommand::SpecialHandler { .. }
        )
    });
    if unnamed || cfg.enable_pickup_all {
        return;
    }
    let named = format!("{:?}{:?}{:?}", cfg.commands, cfg.drops, cfg.items).to_lowercase();
    let quests: BTreeSet<i32> = taken
        .into_iter()
        .chain(turned_in.keys().copied())
        .chain(listed_quests(cfg))
        .collect();
    for (id, &step) in &turned_in {
        let Some(quest) = data.quest(*id) else {
            continue;
        };
        // A quest thing the script never names is one it knows by an older name; the rest of this
        // quest's list may have been renamed with it.
        let kept = |name: &str| data.item(name).is_some_and(|i| !i.temp);
        let renamed = quest
            .requirements
            .iter()
            .any(|w| !kept(&w.name) && !named.contains(&w.name.to_lowercase()));
        if renamed {
            continue;
        }
        for wanted in &quest.requirements {
            let from_quest = data
                .quests_rewarding(&wanted.name)
                .iter()
                .any(|q| quests.contains(&q.id));
            if kept(&wanted.name) && !from_quest && !named.contains(&wanted.name.to_lowercase()) {
                add(
                    format!(
                        "Quest {id} \"{}\" asks for {} x{}, which the script never collects",
                        quest.name, wanted.name, wanted.count
                    ),
                    step,
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "dead_ends_tests.rs"]
mod tests;
