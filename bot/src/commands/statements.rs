//! Conditional Statement evaluators (`Grimoire/Botting/Commands/Misc/Statements/`).

use super::CommandContext;
use crate::gbot::{StatementKind, same_name, straight_quotes};
use crate::host::FlashArg;
use serde_json::Value;

pub fn evaluate(ctx: &mut CommandContext<'_>, kind: &StatementKind, v1: &str, v2: &str) -> bool {
    // The game writes straight quotes. A stored variable keeps the text as written.
    let (straight1, straight2) = (straight_quotes(v1), straight_quotes(v2));
    let (v1, v2) = match kind {
        StatementKind::UpdateVar => (v1, v2),
        _ => (straight1.as_ref(), straight2.as_ref()),
    };
    let snap = ctx.bot.player_snapshot();
    let qty = if v2.trim() == "*" {
        1
    } else {
        v2.parse::<i32>().unwrap_or(1)
    };
    let n1 = v1.parse::<i32>().unwrap_or(0);
    let n2 = v2.parse::<i32>().unwrap_or(0);

    if matches!(
        kind,
        StatementKind::InBank | StatementKind::NotInBank | StatementKind::InBankOrInvent | StatementKind::NotInBankAndInvent
    ) {
        super::item::ensure_bank_loaded(ctx.bot, ctx.flash, Some(ctx.running));
    }
    // A click line of a quest chain asks for its part this way.
    let kind = match kind {
        StatementKind::InInventory if ctx.part_is_temp(v1, false) => &StatementKind::InTemp,
        StatementKind::InTemp if !ctx.part_is_temp(v1, true) => &StatementKind::InInventory,
        _ => kind,
    };
    match kind {
        StatementKind::InInventory => ctx
            .flash
            .call_bool("hasItem", &[FlashArg::from(v1), FlashArg::from(qty)])
            .unwrap_or(false),
        StatementKind::NotInInventory => !ctx
            .flash
            .call_bool("hasItem", &[FlashArg::from(v1), FlashArg::from(qty)])
            .unwrap_or(false),
        StatementKind::InTemp => ctx
            .flash
            .call_bool("hasTempItem", &[FlashArg::from(v1), FlashArg::from(qty)])
            .unwrap_or(false),
        StatementKind::NotInTemp => !ctx
            .flash
            .call_bool("hasTempItem", &[FlashArg::from(v1), FlashArg::from(qty)])
            .unwrap_or(false),
        StatementKind::InBank => ctx
            .flash
            .call_bool("hasBankItem", &[FlashArg::from(v1), FlashArg::from(qty)])
            .unwrap_or(false),
        StatementKind::NotInBank => !ctx
            .flash
            .call_bool("hasBankItem", &[FlashArg::from(v1), FlashArg::from(qty)])
            .unwrap_or(false),
        StatementKind::InBankOrInvent => {
            ctx.flash
                .call_bool("hasItem", &[FlashArg::from(v1), FlashArg::from(qty)])
                .unwrap_or(false)
                || ctx
                    .flash
                    .call_bool("hasBankItem", &[FlashArg::from(v1), FlashArg::from(qty)])
                    .unwrap_or(false)
        }
        StatementKind::NotInBankAndInvent => {
            !ctx.flash
                .call_bool("hasItem", &[FlashArg::from(v1), FlashArg::from(qty)])
                .unwrap_or(false)
                && !ctx
                    .flash
                    .call_bool("hasBankItem", &[FlashArg::from(v1), FlashArg::from(qty)])
                    .unwrap_or(false)
        }
        StatementKind::InHouse => has_house_item(ctx, v1, qty),
        StatementKind::NotInHouse => !has_house_item(ctx, v1, qty),
        StatementKind::Equipped => ctx
            .flash
            .call_bool("isEquipped", &[FlashArg::from(v1)])
            .unwrap_or(false),
        StatementKind::NotEquipped => !ctx
            .flash
            .call_bool("isEquipped", &[FlashArg::from(v1)])
            .unwrap_or(false),
        StatementKind::IsMaxStack => is_max_stack(ctx, v1),
        StatementKind::IsNotMaxStack => !is_max_stack(ctx, v1),
        StatementKind::ItemPickupable => ctx
            .bot
            .state
            .drop_list()
            .iter()
            .any(|d| same_name(&d.name, v1)),
        StatementKind::ItemNotPickupable => !ctx
            .bot
            .state
            .drop_list()
            .iter()
            .any(|d| same_name(&d.name, v1)),
        StatementKind::ListInInv => ctx.config.items.iter().all(|item| {
            ctx.flash
                .call_bool("hasItem", &[FlashArg::from(item.as_str()), FlashArg::from(1)])
                .unwrap_or(false)
        }),
        StatementKind::MapIs => snap.map.eq_ignore_ascii_case(map_name(v1)),
        StatementKind::MapIsNot => !snap.map.eq_ignore_ascii_case(map_name(v1)),
        StatementKind::CellIs => snap.cell.eq_ignore_ascii_case(v1),
        StatementKind::CellIsNot => !snap.cell.eq_ignore_ascii_case(v1),
        StatementKind::QuestInProgress => ctx
            .flash
            .call_bool("isQuestInProgress", &[FlashArg::from(n1)])
            .unwrap_or(false),
        StatementKind::QuestNotInProgress => !ctx
            .flash
            .call_bool("isQuestInProgress", &[FlashArg::from(n1)])
            .unwrap_or(false),
        StatementKind::QuestCompleted => ctx
            .flash
            .call_bool("canCompleteQuest", &[FlashArg::from(n1)])
            .unwrap_or(false),
        StatementKind::QuestNotCompleted => !ctx
            .flash
            .call_bool("canCompleteQuest", &[FlashArg::from(n1)])
            .unwrap_or(false),
        StatementKind::QuestCompletedOnce => {
            super::quest::quest_done_before(ctx.bot, ctx.flash, ctx.running, n1)
        }
        StatementKind::QuestNotCompletedOnce => {
            !super::quest::quest_done_before(ctx.bot, ctx.flash, ctx.running, n1)
        }
        StatementKind::QuestAvailable => ctx
            .flash
            .call_bool("isQuestAvailable", &[FlashArg::from(n1)])
            .unwrap_or(false),
        StatementKind::QuestNotAvailable => !ctx
            .flash
            .call_bool("isQuestAvailable", &[FlashArg::from(n1)])
            .unwrap_or(false),
        StatementKind::MonsterInRoom => ctx
            .flash
            .call_bool("isMonsterAvailable", &[FlashArg::from(v1)])
            .unwrap_or(false),
        StatementKind::MonsterNotInRoom => !ctx
            .flash
            .call_bool("isMonsterAvailable", &[FlashArg::from(v1)])
            .unwrap_or(false),
        StatementKind::MonsterHealthGreaterThan => monster_health(ctx, v1) > n2,
        StatementKind::MonsterHealthLessThan => monster_health(ctx, v1) < n2,
        StatementKind::MonstersGreaterThan => visible_monsters_count(ctx) > n1,
        StatementKind::MonstersLessThan => visible_monsters_count(ctx) < n1,
        StatementKind::SpecialAnims => {
            let last_msg = ctx.bot.state.last_animation_message().to_lowercase();
            let matched = !last_msg.is_empty()
                && v1
                    .split(',')
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .any(|kw| last_msg.contains(&kw));
            if matched {
                let skill = v2.trim();
                if !skill.is_empty() {
                    let _ = ctx
                        .flash
                        .call_bool("forceUseSkill", &[FlashArg::from(skill)]);
                }
            }
            matched
        }
        StatementKind::HasTarget => ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false),
        StatementKind::NotHasTarget => !ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false),
        StatementKind::InCombat => ctx.is_in_combat(),
        StatementKind::NotInCombat => !ctx.is_in_combat(),
        StatementKind::IsMember => is_member(ctx),
        StatementKind::IsNotMember => !is_member(ctx),
        StatementKind::HealthLessThan => snap.hp < n1,
        StatementKind::HealthGreaterThan => snap.hp > n1,
        StatementKind::HealthPercentageGreaterThan => health_percent(&snap).is_some_and(|p| p > f64::from(n1)),
        StatementKind::HealthPercentageLessThan => health_percent(&snap).is_some_and(|p| p < f64::from(n1)),
        StatementKind::TargetHealthGreaterThan => {
            if !ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
                v2.eq_ignore_ascii_case("true")
            } else {
                target_health(ctx) >= n1
            }
        }
        StatementKind::TargetHealthLessThan => {
            if !ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
                v2.eq_ignore_ascii_case("true")
            } else {
                target_health(ctx) <= n1
            }
        }
        StatementKind::TargetHealthBetween => {
            let has_target = ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false);
            if let Some((lo_s, hi_s)) = v1.split_once(',') {
                // The older form: health points as "low,high", with `Value2` the no-target answer.
                if !has_target {
                    return v2.eq_ignore_ascii_case("true");
                }
                let lo = lo_s.trim().parse::<i32>().unwrap_or(0);
                let hi = hi_s.trim().parse::<i32>().unwrap_or(0);
                let hp = target_health(ctx);
                hp >= lo && hp <= hi
            } else {
                has_target && target_percent_between(ctx, v1, v2) == Some(true)
            }
        }
        // False with no target, like "between".
        StatementKind::TargetHealthNotBetween => {
            ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false)
                && target_percent_between(ctx, v1, v2) == Some(false)
        }
        StatementKind::TargetAuraIsNotActive => !target_has_aura(ctx, v1),
        // Every monster in the cell, hidden and dead ones too.
        StatementKind::AvailableMonstersGreaterThan => monsters_in_cell_count(ctx) > n1,
        StatementKind::AvailableMonstersLessThan => monsters_in_cell_count(ctx) < n1,
        // `Value1` is the cell, `Value2` the count; a count that is not a number is false.
        StatementKind::PlayersInCellGreaterThan => {
            v2.trim().parse::<i32>().is_ok_and(|n| players_in_named_cell(ctx, v1) > n)
        }
        StatementKind::PlayersInCellLessThan => {
            v2.trim().parse::<i32>().is_ok_and(|n| players_in_named_cell(ctx, v1) < n)
        }
        StatementKind::ManaLessThan => snap.mp < n1,
        StatementKind::ManaGreaterThan => snap.mp > n1,
        StatementKind::GoldGreaterThan => snap.gold > i64::from(n1),
        StatementKind::GoldLessThan => snap.gold < i64::from(n1),
        StatementKind::LevelGreaterThan => snap.level > n1,
        StatementKind::LevelLessThan => snap.level < n1,
        StatementKind::LevelIs => snap.level == n1,
        StatementKind::FactionRankGreaterThan => faction_rank(ctx, v1, n2.saturating_add(1)) > n2,
        StatementKind::FactionRankLessThan => faction_rank(ctx, v1, n2) < n2,
        StatementKind::NameEquals => snap.username.eq_ignore_ascii_case(v1),
        StatementKind::PlayerInRoom => players_in_map(ctx)
            .iter()
            .any(|p| p.eq_ignore_ascii_case(v1)),
        StatementKind::PlayerNotInRoom => !players_in_map(ctx)
            .iter()
            .any(|p| p.eq_ignore_ascii_case(v1)),
        StatementKind::PlayerIsInCell => player_in_cell(ctx, v1, v2),
        StatementKind::PlayerIsNotInCell => !player_in_cell(ctx, v1, v2),
        StatementKind::PlayerIsInMyCell => player_in_cell(ctx, v1, &snap.cell),
        StatementKind::PlayerIsNotInMyCell => !player_in_cell(ctx, v1, &snap.cell),
        StatementKind::PlayersGreaterThan => (players_in_map(ctx).len() as i32) > n1,
        StatementKind::PlayersLessThan => (players_in_map(ctx).len() as i32) < n1,
        StatementKind::PlayerInMyCellGreaterThan => {
            players_in_cell_count(ctx, &snap.cell) > n1
        }
        StatementKind::PlayerInMyCellLessThan => {
            players_in_cell_count(ctx, &snap.cell) < n1
        }
        StatementKind::PlayerHPGreaterThan => player_hp_pct(ctx, v1) > n2,
        StatementKind::PlayerHPLessThan => player_hp_pct(ctx, v1) < n2,
        StatementKind::PlayerAuraEquals => aura_value(ctx, true, v1) == n2,
        StatementKind::PlayerAuraGreaterThan => aura_value(ctx, true, v1) > n2,
        StatementKind::PlayerAuraLessThan => aura_value(ctx, true, v1) < n2,
        StatementKind::TargetAuraEquals => aura_value(ctx, false, v1) == n2,
        StatementKind::TargetAuraGreaterThan => aura_value(ctx, false, v1) > n2,
        StatementKind::TargetAuraLessThan => aura_value(ctx, false, v1) < n2,
        StatementKind::TargetAuraDuration => {
            let mon_id = ctx
                .flash
                .call_str("getGameObject", &[FlashArg::from("world.myAvatar.target.objData.MonMapID")])
                .ok()
                .and_then(|s| s.trim().trim_matches('"').parse::<i32>().ok())
                .unwrap_or(0);
            if mon_id <= 0 {
                false
            } else {
                let rem = ctx.bot.state.enemy_aura_remaining_ms(mon_id, v1);
                rem > 0 && rem <= n2
            }
        }
        StatementKind::IntIs => ctx.vars.ints.get(v1).copied().unwrap_or(0) == n2,
        StatementKind::IntIsNot => ctx.vars.ints.get(v1).copied().unwrap_or(0) != n2,
        StatementKind::IntGreaterThan => ctx.vars.ints.get(v1).copied().unwrap_or(0) >= n2,
        StatementKind::IntLessThan => ctx.vars.ints.get(v1).copied().unwrap_or(0) < n2,
        StatementKind::IntEqualInt => {
            ctx.vars.ints.get(v1).copied().unwrap_or(0)
                == ctx.vars.ints.get(v2).copied().unwrap_or(0)
        }
        StatementKind::IntNotEqualInt => {
            ctx.vars.ints.get(v1).copied().unwrap_or(0)
                != ctx.vars.ints.get(v2).copied().unwrap_or(0)
        }
        StatementKind::VarEqualVar => v1.eq_ignore_ascii_case(v2),
        StatementKind::VarNotEqualVar => !v1.eq_ignore_ascii_case(v2),
        StatementKind::UpdateVar => {
            if ctx.vars.strings.contains_key(v1) {
                ctx.vars.strings.insert(v1.to_string(), v2.to_string());
                true
            } else {
                false
            }
        }
    }
}

fn has_house_item(ctx: &CommandContext<'_>, name: &str, qty: i32) -> bool {
    let Ok(items) = ctx
        .flash
        .call_json::<Vec<Value>>("getGameObject", &[FlashArg::from("world.myAvatar.houseitems")])
    else {
        return false;
    };
    items.iter().any(|it| {
        let sname = it.get("sName").and_then(Value::as_str).unwrap_or("");
        let iqty = it.get("iQty").and_then(Value::as_i64).unwrap_or(1) as i32;
        same_name(sname, name) && iqty >= qty
    })
}

fn is_max_stack(ctx: &CommandContext<'_>, name: &str) -> bool {
    let Ok(items) = ctx
        .flash
        .call_json::<Vec<Value>>("getGameObject", &[FlashArg::from("world.myAvatar.items")])
    else {
        return false;
    };
    items.iter().any(|it| {
        let sname = it.get("sName").and_then(Value::as_str).unwrap_or("");
        let qty = it.get("iQty").and_then(Value::as_i64).unwrap_or(0);
        let stk = it.get("iStk").and_then(Value::as_i64).unwrap_or(0);
        same_name(sname, name) && stk > 0 && qty >= stk
    })
}

fn is_member(ctx: &CommandContext<'_>) -> bool {
    ctx.flash
        .call_json::<i32>("getGameObject", &[FlashArg::from("world.myAvatar.objData.iUpgDays")])
        .map(|days| days > 0)
        .unwrap_or(false)
}

/// The rank in a faction. `goal` is the rank the script is after: reaching it is told once.
fn faction_rank(ctx: &CommandContext<'_>, name: &str, goal: i32) -> i32 {
    let Ok(factions) = ctx
        .flash
        .call_json::<Vec<Value>>("getGameObject", &[FlashArg::from("world.myAvatar.factions")])
    else {
        return 0;
    };
    let rank = factions
        .iter()
        .find(|f| {
            f.get("sName")
                .and_then(Value::as_str)
                .is_some_and(|n| same_name(n, name))
        })
        .and_then(|f| f.get("iRank").and_then(Value::as_i64))
        .unwrap_or(0) as i32;
    // No factions at all: the game has not sent them yet.
    if let Some(run) = ctx.bot.runner.runs().current().filter(|_| goal > 0 && !factions.is_empty()) {
        run.see_goal(ctx.bot, &format!("{} rank", name.trim()), rank.into(), goal.into());
    }
    rank
}

fn target_health(ctx: &CommandContext<'_>) -> i32 {
    ctx.flash
        .call_int("getTargetHealth", &[])
        .unwrap_or(0) as i32
}

/// A map name as scripts write it, without the room number ("battleon-1234").
fn map_name(value: &str) -> &str {
    value.split('-').next().unwrap_or(value).trim()
}

/// Whether the target's health is between two percents; `None` when either value is not a number
/// or the game reports no maximum.
fn target_percent_between(ctx: &CommandContext<'_>, low: &str, high: &str) -> Option<bool> {
    let low = low.trim().parse::<f64>().ok()?;
    let high = high.trim().parse::<f64>().ok()?;
    let max = ctx
        .flash
        .call_json::<i64>(
            "getGameObject",
            &[FlashArg::from("world.myAvatar.target.dataLeaf.intHPMax")],
        )
        .ok()
        .filter(|max| *max > 0)?;
    let percent = f64::from(target_health(ctx)) / max as f64 * 100.0;
    Some(percent >= low && percent <= high)
}

fn monster_health(ctx: &CommandContext<'_>, monster: &str) -> i32 {
    if let Ok(mons) = ctx.flash.call_json::<Vec<Value>>("getMonstersInCell", &[]) {
        let target = monster.trim().to_lowercase();
        if let Some(hp) = mons.iter().find_map(|m| {
            let name = m.get("sName").and_then(Value::as_str).unwrap_or("");
            let matches = target.is_empty() || target == "*" || straight_quotes(name).to_lowercase().contains(&target);
            matches.then(|| m.get("intHP").and_then(Value::as_i64).unwrap_or(0) as i32)
        }) {
            return hp;
        }
    }
    ctx.bot
        .state
        .find_monster_in_cell(monster)
        .map_or(0, |m| m.hp)
}

fn visible_monsters_count(ctx: &CommandContext<'_>) -> i32 {
    if let Ok(mons) = ctx
        .flash
        .call_json::<Vec<Value>>("getVisibleMonstersInCell", &[])
    {
        return mons.len() as i32;
    }
    if let Ok(mons) = ctx.flash.call_json::<Vec<Value>>("getMonstersInCell", &[]) {
        return mons.len() as i32;
    }
    0
}

fn monsters_in_cell_count(ctx: &CommandContext<'_>) -> i32 {
    ctx.flash
        .call_json::<Vec<Value>>("getMonstersInCell", &[])
        .map_or(0, |mons| mons.len() as i32)
}

/// "Wait" and "Blank" stand for the Enter cell; an empty name matches nobody.
fn players_in_named_cell(ctx: &CommandContext<'_>, cell: &str) -> i32 {
    let cell = cell.trim();
    if cell.is_empty() {
        0
    } else if cell.eq_ignore_ascii_case("wait") || cell.eq_ignore_ascii_case("blank") {
        players_in_cell_count(ctx, "Enter")
    } else {
        players_in_cell_count(ctx, cell)
    }
}

fn players_in_map(ctx: &CommandContext<'_>) -> Vec<String> {
    ctx.flash
        .call_json::<Vec<String>>("playersInMap", &[])
        .unwrap_or_default()
}

fn player_in_cell(ctx: &CommandContext<'_>, player: &str, cell: &str) -> bool {
    let Ok(tree) = ctx
        .flash
        .call_json::<Value>("getGameObject", &[FlashArg::from("world.uoTree")])
    else {
        return false;
    };
    let key = player.trim().to_lowercase();
    tree.get(&key)
        .and_then(|u| u.get("strFrame"))
        .and_then(Value::as_str)
        .is_some_and(|frame| frame.eq_ignore_ascii_case(cell.trim()))
}

fn players_in_cell_count(ctx: &CommandContext<'_>, cell: &str) -> i32 {
    let Ok(tree) = ctx
        .flash
        .call_json::<Value>("getGameObject", &[FlashArg::from("world.uoTree")])
    else {
        return 0;
    };
    let Some(obj) = tree.as_object() else {
        return 0;
    };
    obj.values()
        .filter(|u| {
            u.get("strFrame")
                .and_then(Value::as_str)
                .is_some_and(|frame| frame.eq_ignore_ascii_case(cell.trim()))
        })
        .count() as i32
}

fn player_hp_pct(ctx: &CommandContext<'_>, name: &str) -> i32 {
    let Ok(tree) = ctx
        .flash
        .call_json::<Value>("getGameObject", &[FlashArg::from("world.uoTree")])
    else {
        return 0;
    };
    let key = name.trim().to_lowercase();
    let Some(u) = tree.get(&key) else {
        return 0;
    };
    let hp = u.get("intHP").and_then(Value::as_i64).unwrap_or(0);
    let max_hp = u.get("intHPMax").and_then(Value::as_i64).unwrap_or(0);
    if max_hp > 0 {
        ((hp * 100) / max_hp) as i32
    } else {
        0
    }
}

pub(super) fn target_has_aura(ctx: &CommandContext<'_>, name: &str) -> bool {
    aura_value(ctx, false, &ctx.resolve(name)) > 0
}

fn aura_value(ctx: &CommandContext<'_>, is_self: bool, aura_name: &str) -> i32 {
    ctx.flash
        .call_int("getAurasValue", &[FlashArg::Bool(is_self), FlashArg::from(aura_name)])
        .unwrap_or(0) as i32
}

/// Health as a percentage of the maximum; `None` before the game reports a maximum.
fn health_percent(snap: &crate::state::PlayerSnapshot) -> Option<f64> {
    (snap.max_hp > 0).then(|| f64::from(snap.hp) / f64::from(snap.max_hp) * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::BotVars;
    use crate::gbot::BotConfig;
    use crate::host::{BotError, FlashHost};
    use crate::state::PlayerSnapshot;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A made-up room: a target at 50 of 200 health, a monster at 100, faction rank 4.
    #[derive(Default)]
    struct Room {
        no_target: AtomicBool,
        rank_up: AtomicBool,
    }

    impl FlashHost for Room {
        fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
            use FlashArg::String as Text;
            Ok(match (name, args) {
                ("hasTarget", _) => (!self.no_target.load(Ordering::Relaxed)).to_string(),
                ("getTargetHealth", _) => "50".into(),
                ("getMonstersInCell", _) => r#"[{"sName":"Slime","intHP":100}]"#.into(),
                ("getGameObject", [Text(path)]) if path.ends_with("intHPMax") => "200".into(),
                ("getGameObject", [Text(path)]) if path == "world.myAvatar.factions" => {
                    let rank = if self.rank_up.load(Ordering::Relaxed) { 5 } else { 4 };
                    format!(r#"[{{"sName":"Evil","iRank":{rank}}}]"#)
                }
                ("getGameObject", [Text(path)]) if path == "world.uoTree" => {
                    r#"{"a":{"strFrame":"Enter"},"b":{"strFrame":"Enter"},"c":{"strFrame":"r2"}}"#.into()
                }
                ("getAurasValue", [_, Text(aura)]) => i32::from(aura == "Burn").to_string(),
                ("hasItem", [Text(item), ..]) => (item == "Hero's Blade").to_string(),
                _ => String::new(),
            })
        }
    }

    #[test]
    fn comparisons_match_the_client_that_wrote_the_file() {
        use StatementKind as S;
        let bot = crate::Bot::new();
        bot.state.update_player(PlayerSnapshot { map: "battleon".into(), ..Default::default() });
        let room = Arc::new(Room::default());
        bot.set_host(room.clone());
        let flash = crate::flash::Flash::new(room.clone());
        let mut config = BotConfig::default();
        let mut vars = BotVars::default();
        vars.ints.insert("n".into(), 5);
        let (mut cursor, mut set, mut stack, mut dir) = (0, String::new(), Vec::new(), None);
        let running = AtomicBool::new(true);
        let mut ctx = CommandContext {
            bot: &bot,
            flash: &flash,
            config: &mut config,
            idx: 0,
            vars: &mut vars,
            skill_cursor: &mut cursor,
            active_skill_set: &mut set,
            call_stack: &mut stack,
            grant: None,
            current_bot_dir: &mut dir,
            running: &running,
            username: "Hero".into(),
        };
        let table = [
            (S::IntGreaterThan, "n", "5", true),
            (S::IntGreaterThan, "n", "6", false),
            (S::MonsterHealthGreaterThan, "Slime", "100", false),
            (S::MonsterHealthGreaterThan, "Slime", "99", true),
            (S::MonsterHealthLessThan, "Slime", "100", false),
            (S::MonsterHealthLessThan, "Slime", "101", true),
            (S::FactionRankGreaterThan, "Evil", "4", false),
            (S::FactionRankGreaterThan, "Evil", "3", true),
            (S::MapIs, "battleon-1234", "", true),
            (S::MapIsNot, "battleon-1234", "", false),
            (S::TargetHealthBetween, "20", "60", true),
            (S::TargetHealthBetween, "30", "60", false),
            (S::TargetHealthBetween, "40,60", "", true),
            (S::InInventory, "Hero\u{2019}s Blade", "1", true),
            (S::TargetHealthNotBetween, "30", "60", true),
            (S::TargetHealthNotBetween, "20", "60", false),
            (S::TargetAuraIsNotActive, "Burn", "", false),
            (S::TargetAuraIsNotActive, "Chill", "", true),
            (S::AvailableMonstersGreaterThan, "0", "", true),
            (S::AvailableMonstersLessThan, "1", "", false),
            (S::PlayersInCellGreaterThan, "r2", "0", true),
            (S::PlayersInCellGreaterThan, "r2", "1", false),
            (S::PlayersInCellGreaterThan, "Blank", "1", true),
            (S::PlayersInCellLessThan, "Wait", "2", false),
            (S::PlayersInCellLessThan, "", "1", true),
            (S::PlayersInCellLessThan, "r2", "many", false),
        ];
        for (kind, v1, v2, expected) in table {
            assert_eq!(evaluate(&mut ctx, &kind, v1, v2), expected, "{kind:?} {v1} {v2}");
        }
        room.no_target.store(true, Ordering::Relaxed);
        assert!(!evaluate(&mut ctx, &S::TargetHealthBetween, "0", "100"));
        assert!(!evaluate(&mut ctx, &S::TargetHealthNotBetween, "0", "10"));
        assert!(evaluate(&mut ctx, &S::TargetHealthBetween, "40,60", "true"));

        // A rank the script waits for is a goal of the run; one it already had is not.
        use crate::engine::run_record::{RunKind, RunOrigin, RunStart, Scrubber};
        let told = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let sink = told.clone();
        let kind = crate::control::events::EventKind::BotGoal;
        bot.events.subscribe(kind.bit(), Arc::new(move |e| sink.lock().push(e.data.clone())));
        bot.state.inventory.write().push(crate::state::SimpleItem { id: 1, name: "Blade".into(), qty: 1, ..Default::default() });
        let start = || RunStart {
            origin: RunOrigin::Owner,
            kind: RunKind::Gbot,
            account: None,
            name: "rep.gbot".into(),
            approval_key: None,
            steps: None,
            kills: 0,
            drops: 0,
            scrub: Scrubber::new(),
        };
        let (less, greater) = (S::FactionRankLessThan, S::FactionRankGreaterThan);
        let checks = [
            (vec![(&less, "5")], 1),
            (vec![(&greater, "4")], 1),
            (vec![(&less, "5"), (&greater, "4")], 1),
            (vec![(&less, "3"), (&greater, "3"), (&greater, "5")], 0),
        ];
        for (steps, count) in checks {
            bot.runner.runs().begin(start(), std::time::Instant::now(), std::time::SystemTime::now());
            told.lock().clear();
            for up in [false, true, true] {
                room.rank_up.store(up, Ordering::Relaxed);
                for &(check, rank) in &steps {
                    evaluate(&mut ctx, check, "Evil", rank);
                }
            }
            let told = told.lock();
            assert_eq!(told.len(), count, "{steps:?}: {told:?}");
            for t in told.iter() {
                assert_eq!((t["what"].as_str(), t["have"].as_i64(), t["need"].as_i64()), (Some("Evil rank"), Some(5), Some(5)));
            }
        }
    }
}
