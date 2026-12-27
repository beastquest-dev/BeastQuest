//! Combat commands: Kill, KillFor, ShortHunt, QuestHunt, Attack, UseSkill, SkillSet, Rest, CancelTarget
//! (aligned with Grimlite-Li `Grimoire/Botting/Commands/Combat/`).

use super::{CommandContext, map, quest};
use crate::engine::skill_rules::{self, HostCombatState, MonotonicClock};
pub use crate::engine::smart_combat::{
    CombatState, SmartCombatState, SmartCombatStore, normalize_aura_key,
};
use crate::flash::Flash;
use crate::gbot::{BotCommand, SkillEntry};
use crate::host::FlashArg;
use parking_lot::Mutex;
use std::time::Duration;

pub fn execute(ctx: &mut CommandContext<'_>, cmd: &BotCommand) -> usize {
    match cmd {
        BotCommand::Attack { monster } => {
            let m = ctx.resolve_name(monster);
            find_target(ctx, &m);
        }
        BotCommand::UseSkill {
            monster,
            index,
            wait,
            force,
        } => {
            let target = ctx.resolve_name(monster);
            find_target(ctx, &target);
            if !*force && !ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
                return ctx.idx + 1;
            }
            if *wait {
                if let Ok(ms) = ctx
                    .flash
                    .call_int("skillAvailable", &[FlashArg::from(index.as_str())])
                    && ms > 0
                {
                    ctx.sleep((ms as u64).min(15_000));
                }
                find_target(ctx, &target);
            }
            let fn_name = skill_call_name(index, *force);
            let _ = ctx
                .flash
                .call_bool(fn_name, &[FlashArg::from(index.as_str())]);
        }
        BotCommand::UseSkillSafe {
            monster,
            index,
            wait,
            safe_hp,
            safe_mp,
            ..
        } => {
            let snap = ctx.bot.player_snapshot();
            let percent = |cur: i32, max: i32| (max > 0).then(|| f64::from(cur) / f64::from(max) * 100.0);
            // Same rule as the clients that write this step: with a gate set, the skill is used
            // only at or under it; 100 means no gate.
            let passes = |cur: i32, max: i32, gate: i32| {
                gate == 100 || percent(cur, max).is_some_and(|p| p <= f64::from(gate))
            };
            if !passes(snap.hp, snap.max_hp, *safe_hp) || !passes(snap.mp, snap.max_mp, *safe_mp) {
                return ctx.idx + 1;
            }
            let plain = BotCommand::UseSkill {
                monster: monster.clone(),
                index: index.clone(),
                wait: *wait,
                force: false,
            };
            return execute(ctx, &plain);
        }
        BotCommand::CancelAutoAttack => {
            let _ = ctx.flash.call_bool("cancelAutoAttack", &[]);
        }
        BotCommand::SkillSet { name } => {
            let resolved = ctx.resolve(name);
            let normalized = resolved
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string();
            *ctx.active_skill_set = normalized;
            *ctx.skill_cursor = 0;
        }
        BotCommand::CancelTarget => {
            let _ = ctx.flash.call_bool("cancelTarget", &[]);
            let snap = ctx.bot.player_snapshot();
            let cell = if snap.cell.is_empty() {
                "Enter"
            } else {
                snap.cell.as_str()
            };
            let pad = if snap.pad.is_empty() {
                "Spawn"
            } else {
                snap.pad.as_str()
            };
            let _ = ctx
                .flash
                .call_bool("moveToCell", &[FlashArg::from(cell), FlashArg::from(pad)]);
            ctx.sleep(1000);
        }
        BotCommand::Rest { full } => {
            // 1. Always leave combat by cancelling target and jumping to the entrance before resting
            {
                let snap = ctx.bot.player_snapshot();
                let prev_cell = if snap.cell.is_empty() {
                    "Enter".to_string()
                } else {
                    snap.cell
                };
                let prev_pad = if snap.pad.is_empty() {
                    "Spawn".to_string()
                } else {
                    snap.pad
                };

                ctx.exit_combat_to_entrance(450);

                // 2. Jump back to previous cell before resting
                if !prev_cell.eq_ignore_ascii_case("Blank") {
                    let _ = ctx.flash.call_bool(
                        "moveToCell",
                        &[
                            FlashArg::from(prev_cell.as_str()),
                            FlashArg::from(prev_pad.as_str()),
                        ],
                    );
                    ctx.sleep(300);
                }
            }

            // 3. Rest (and wait until full HP/MP if `full` is requested)
            let _ = ctx.flash.call_bool("rest", &[FlashArg::Bool(*full)]);
            if *full {
                ctx.wait_until(15_000, 250, || {
                    let s = ctx.bot.player_snapshot();
                    s.max_hp > 0 && s.hp >= s.max_hp && (s.max_mp <= 0 || s.mp >= s.max_mp)
                });
            } else {
                ctx.sleep(800);
            }
        }
        BotCommand::Kill { monster, hunt } => {
            let m = ctx.resolve_name(monster);
            if *hunt {
                hunt_monster_cell_if_needed(ctx, &m, "Spawn");
            }
            if rest_if_low(ctx) && !ctx.is_alive_and_logged_in() {
                return ctx.idx + 1;
            }
            kill_once(ctx, &m);
        }
        BotCommand::KillFor {
            monster,
            item_name,
            quantity,
            is_temp,
            hunt,
            quest_id,
        } => {
            let m = ctx.resolve_name(monster);
            let items = ctx.resolve_name(item_name);
            let qtys = ctx.resolve(quantity);
            let done = |ctx: &CommandContext<'_>| {
                if *quest_id > 0 {
                    ctx.flash.call_bool("canCompleteQuest", &[FlashArg::from(*quest_id)]).unwrap_or(false)
                } else {
                    has_all_items(ctx, &items, &qtys, ctx.part_is_temp(&items, *is_temp))
                }
            };
            while ctx.is_alive_and_logged_in() && !done(ctx) {
                if *hunt && hunt_monster_cell_if_needed(ctx, &m, "Spawn") {
                    continue;
                }
                if rest_if_low(ctx) {
                    continue;
                }
                kill_once(ctx, &m);
                ctx.handle_drops();
                ctx.sleep(250);
            }
            if ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
                let _ = ctx.flash.call_bool("cancelTarget", &[]);
            }
            ctx.sleep(500);
        }
        BotCommand::ShortHunt {
            map: target_map,
            cell,
            pad,
            monster,
            item_name,
            quantity,
            is_temp,
            delay_after_kill,
        } => {
            let items = ctx.resolve_name(item_name);
            let qtys = ctx.resolve(quantity);
            if has_all_items(ctx, &items, &qtys, *is_temp) {
                return ctx.idx + 1;
            }
            let cells: Vec<String> = ctx
                .resolve(cell)
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let pads: Vec<String> = ctx
                .resolve(pad)
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let first_cell = cells.first().map(String::as_str).unwrap_or("Enter");
            let first_pad = pads.first().map(String::as_str).unwrap_or("Spawn");
            map::ensure_in_map_and_cell(ctx, target_map, first_cell, first_pad);
            let _ = ctx.flash.call_bool("setSpawnPoint", &[]);

            let mon = ctx.resolve_name(monster);
            let mut cell_idx = 0usize;
            while ctx.is_alive_and_logged_in() && !has_all_items(ctx, &items, &qtys, *is_temp) {
                if cells.len() > 1 {
                    // Explicit multi-cell rotation (`.gbot` comma-separated cells)
                    if !ctx
                        .flash
                        .call_bool("isMonsterAvailable", &[FlashArg::from(mon.as_str())])
                        .unwrap_or(false)
                    {
                        cell_idx = (cell_idx + 1) % cells.len();
                        let next_cell = &cells[cell_idx];
                        let next_pad = pads.get(cell_idx).map(String::as_str).unwrap_or("Left");
                        map::move_to_cell_loop(ctx, next_cell, next_pad);
                    }
                } else if hunt_monster_cell_if_needed(ctx, &mon, first_pad) {
                    continue;
                }

                kill_once(ctx, &mon);
                ctx.handle_drops();
                if *delay_after_kill > 0 {
                    ctx.sleep(*delay_after_kill);
                } else {
                    ctx.sleep(150);
                }
            }
            if ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
                let _ = ctx.flash.call_bool("cancelTarget", &[]);
            }
        }
        BotCommand::QuestHunt {
            map: target_map,
            cell,
            pad,
            monster,
            item_name,
            quantity,
            quest_id,
        } => {
            if *quest_id > 0 {
                quest::accept_quest(ctx, *quest_id);
            }
            map::ensure_in_map_and_cell(ctx, target_map, cell, pad);
            let items = ctx.resolve_name(item_name);
            let qtys = ctx.resolve(quantity);
            let mon = ctx.resolve_name(monster);
            while ctx.is_alive_and_logged_in() {
                let done = if *quest_id > 0 {
                    ctx.flash
                        .call_bool("canCompleteQuest", &[FlashArg::from(*quest_id)])
                        .unwrap_or(false)
                } else {
                    has_all_items(ctx, &items, &qtys, false)
                        || has_all_items(ctx, &items, &qtys, true)
                };
                if done {
                    break;
                }
                kill_once(ctx, &mon);
                ctx.handle_drops();
            }
            if *quest_id > 0
                && ctx
                    .flash
                    .call_bool("canCompleteQuest", &[FlashArg::from(*quest_id)])
                    .unwrap_or(false)
            {
                ctx.sleep(500);
                quest::complete_quest(ctx, *quest_id, -1, 1);
            }
        }
        _ => {}
    }
    ctx.idx + 1
}

/// Skill 6 (`"5"`) is the potion/scroll slot and uses `forceUseSkill` (matching Grimlite-Li)
/// so consumables/scrolls trigger `testAction` directly without `approachTarget`.
fn skill_call_name(index: &str, force: bool) -> &'static str {
    if force || index.trim() == "5" {
        "forceUseSkill"
    } else {
        "useSkill"
    }
}

/// Jumps to the cell with an alive matching monster (or its spawn cell) if not already there.
/// Returns `true` when a cell jump was performed.
fn hunt_monster_cell_if_needed(ctx: &CommandContext<'_>, monster: &str, pad: &str) -> bool {
    let hunt_cell = ctx
        .flash
        .call_str(
            "findHuntCell",
            &[FlashArg::from(monster), FlashArg::Bool(false)],
        )
        .unwrap_or_default();
    let cur_cell = ctx.bot.player_snapshot().cell;
    if !hunt_cell.is_empty() && !hunt_cell.eq_ignore_ascii_case(&cur_cell) {
        if ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
            let _ = ctx.flash.call_bool("cancelTarget", &[]);
        }
        map::hunt_to_cell(ctx, &hunt_cell, pad);
        ctx.sleep(1000);
        return true;
    }
    false
}

/// Targets a monster matching Grimlite-Li `FindTarget`:
/// if `"*"`, only attacks when player currently has no target.
fn find_target(ctx: &CommandContext<'_>, target: &str) {
    if target.trim() == "*" || target.trim().is_empty() {
        if !ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
            let _ = ctx.flash.call_bool("attackMonster", &[FlashArg::from("*")]);
        }
    } else {
        let _ = ctx
            .flash
            .call_bool("attackMonster", &[FlashArg::from(target)]);
    }
}

/// Checks comma-separated `items` and `quantities` (matches Grimlite-Li `CmdKillFor.cs`).
fn has_all_items(ctx: &CommandContext<'_>, items_csv: &str, qtys_csv: &str, is_temp: bool) -> bool {
    let items: Vec<&str> = items_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() {
        return true;
    }
    let qtys: Vec<&str> = qtys_csv.split(',').map(str::trim).collect();
    let check_fn = if is_temp { "hasTempItem" } else { "hasItem" };

    items.iter().enumerate().all(|(i, item)| {
        let qty: i32 = qtys
            .get(i)
            .or_else(|| qtys.last())
            .and_then(|q| q.parse::<i32>().ok())
            .unwrap_or(1);
        ctx.flash
            .call_bool(check_fn, &[FlashArg::from(*item), FlashArg::from(qty)])
            .unwrap_or(false)
    })
}

/// Evaluates whether a `Safe` skill (`skill_type == 1`) should fire right now (matches `Skill.cs`).
fn should_execute_skill(ctx: &CommandContext<'_>, s: &SkillEntry) -> bool {
    if s.skill_type != 1 {
        return true;
    }
    skill_gate_open(&ctx.bot.player_snapshot(), s)
}

/// Whether a gated skill's health or mana condition holds.
fn skill_gate_open(snap: &crate::state::PlayerSnapshot, s: &SkillEntry) -> bool {
    let use_mp = s.is_safe_mp || s.safe_mana;
    let pct = if use_mp {
        if snap.max_mp > 0 {
            (snap.mp as f64 / snap.max_mp as f64) * 100.0
        } else {
            100.0
        }
    } else if snap.max_hp > 0 {
        (snap.hp as f64 / snap.max_hp as f64) * 100.0
    } else {
        100.0
    };
    let threshold = s.safe_value as f64;
    match s.safe_type {
        1 => pct >= threshold,              // GreaterThan (>=)
        2 => (pct - threshold).abs() < 0.5, // Equals (==)
        _ => pct <= threshold,              // LowerThan (<=)
    }
}

/// Resolves the active skill rotation slice based on `ctx.active_skill_set` (matches `CmdKill.cs`).
fn active_skill_range(skills: &[SkillEntry], active_set: &str) -> (usize, usize) {
    if skills.is_empty() {
        return (0, 0);
    }
    if !active_set.is_empty() {
        let target = active_set
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']');
        if let Some(label_pos) = skills.iter().position(|s| {
            s.skill_type == 2
                && crate::gbot::same_name(
                    s.text.trim().trim_start_matches('[').trim_end_matches(']'),
                    target,
                )
        }) {
            let start = label_pos + 1;
            let end = skills[start..]
                .iter()
                .position(|s| s.skill_type == 2)
                .map(|rel| start + rel)
                .unwrap_or(skills.len());
            if start < end {
                return (start, end);
            }
        }
    }
    (0, skills.len())
}

/// The longest rest between two kills.
const REST_MS: u64 = 15_000;
/// How long the last fight may take to end before a rest is skipped.
const FIGHT_ENDS_MS: u64 = 1_000;
/// A rest that gave back less than this percentage of the HP did not help.
const REST_HELPED: i64 = 10;
/// The pause after a rest that did not help.
const REST_AGAIN: Duration = Duration::from_secs(120);

/// Rests until HP is full when it is under the script's `rest_below` and nothing attacks.
/// Says whether it rested.
fn rest_if_low(ctx: &mut CommandContext<'_>) -> bool {
    let percent = |hp: i32, max: i32| i64::from(hp) * 100 / i64::from(max.max(1));
    let hp = |ctx: &CommandContext<'_>| ctx.bot.read_player(|p| (p.hp, p.max_hp));
    let (before, max) = hp(ctx);
    if max <= 0 || before <= 0 || percent(before, max) >= i64::from(ctx.config.rest_below) {
        return false;
    }
    if ctx.config.no_rest_until.is_some_and(|until| crate::clock::now() < until) {
        return false;
    }
    if !ctx.wait_until(FIGHT_ENDS_MS, 100, || !ctx.is_in_combat()) {
        return false;
    }
    let _ = ctx.flash.call_bool("rest", &[FlashArg::Bool(true)]);
    ctx.wait_until(REST_MS, 250, || {
        let (now, max) = hp(ctx);
        now >= max || ctx.is_in_combat() || !ctx.is_alive_and_logged_in()
    });
    let (after, max) = hp(ctx);
    if percent(after, max) < percent(before, max) + REST_HELPED {
        ctx.config.no_rest_until = Some(crate::clock::now() + REST_AGAIN);
    }
    true
}

pub fn kill_once(ctx: &mut CommandContext<'_>, monster: &str) {
    let _ = ctx.flash.call_bool("setSpawnPoint", &[]);

    // Wait up to 3s for monster to respawn (matches Grimlite-Li CmdKill.cs line 40)
    ctx.wait_until(3000, 150, || {
        ctx.flash
            .call_bool("isMonsterAvailable", &[FlashArg::from(monster)])
            .unwrap_or(false)
    });
    if !ctx.is_running() {
        return;
    }

    let _ = ctx
        .flash
        .call_bool("attackMonster", &[FlashArg::from(monster)]);
    let start = crate::clock::now();
    let skill_delay = ctx.config.skill_delay.max(150);
    let lower_mon = monster.trim().to_ascii_lowercase();

    while ctx.is_alive_and_logged_in() && crate::clock::since(start) < Duration::from_secs(40) {
        // Respect Anti Counter Attack (mirrors Grimlite-Li CmdKill.AntiCounterHandler)
        if (ctx.config.anti_counter || ctx.bot.options.get().anti_counter)
            && ctx.bot.anti_counter.is_paused()
        {
            ctx.sleep(200);
            continue;
        }

        if !ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
            break;
        }

        // Boss priority targets (matches Grimlite-Li CmdKill.cs lines 104-122)
        let priority_target = match lower_mon.as_str() {
            "escherion" => Some("Staff of Inversion"),
            "commander gallaeon" => Some("hydra crew"),
            "vath" => Some("Stalagbite"),
            "ultra avatar tyndarius" => Some("Ultra Fire Orb"),
            _ => None,
        };
        if let Some(prio) = priority_target
            && ctx
                .flash
                .call_bool("isMonsterAvailable", &[FlashArg::from(prio)])
                .unwrap_or(false)
        {
            let _ = ctx
                .flash
                .call_bool("attackMonster", &[FlashArg::from(prio)]);
        }

        let (range_start, range_end) = active_skill_range(&ctx.config.skills, ctx.active_skill_set);
        let range_len = range_end.saturating_sub(range_start);

        if range_len > 0 {
            let offset = *ctx.skill_cursor % range_len;
            *ctx.skill_cursor = ctx.skill_cursor.wrapping_add(1);
            let skill = ctx.config.skills[range_start + offset].clone();
            if skill.skill_type != 2 && !skill.index.is_empty() && should_execute_skill(ctx, &skill)
            {
                let fn_name = skill_call_name(&skill.index, false);
                let _ = ctx
                    .flash
                    .call_bool(fn_name, &[FlashArg::from(skill.index.as_str())]);
            }
        } else {
            cast_smart_skill(
                ctx.flash,
                &ctx.bot.smart_combat,
                &ctx.bot.smart_combat_store,
                crate::engine::world::counter_attack(ctx.bot).is_some(),
            );
        }
        ctx.sleep(skill_delay);
    }

    if ctx.flash.call_bool("hasTarget", &[]).unwrap_or(false) {
        let _ = ctx.flash.call_bool("cancelTarget", &[]);
    }
}

/// Fetches live combat state from Flash in one JSON call, asks the class setup which rotation
/// this tab uses (the running script's, the person's, the community file's, the built-in one or
/// the generic one, `skill_rules::lookup`), ticks it and casts what it chose. Falls back to a
/// `1..=4` rotation, without switched-off slots, if `getCombatState` is unavailable (e.g.
/// headless mode). `counter_attack` is the shared reading (`world::counter_attack`): while it is
/// set no skill is used.
///
/// Never holds `smart` across `FlashHost::call` so the UI thread can never deadlock with worker
/// threads when opening or saving the Smart Combat editor.
pub fn cast_smart_skill(
    flash: &Flash,
    smart: &Mutex<SmartCombatState>,
    store: &SmartCombatStore,
    counter_attack: bool,
) -> bool {
    let with_party = smart.lock().rules.wants_party;
    match flash.call_json::<HostCombatState>("getCombatState", &[FlashArg::from(with_party)]) {
        Ok(host) => {
            let community = store.community();
            let switches = store.switches_for(&host.rule_state(counter_attack).class_name);
            let (tick, _source) = store.with_profiles(|profiles| {
                let mut guard = smart.lock();
                skill_rules::choose(
                    &mut guard,
                    profiles,
                    &community,
                    &host,
                    counter_attack,
                    &switches,
                    &MonotonicClock,
                )
            });
            if tick.cancel_auto_attack {
                let _ = flash.call_bool("cancelAutoAttack", &[]);
            }
            if let Some(idx) = tick.choice.slot() {
                let idx_str = idx.to_string();
                let fn_name = skill_call_name(&idx_str, false);
                let _ = flash.call_bool(fn_name, &[FlashArg::from(idx_str)]);
                return true;
            }
            false
        }
        Err(_) => {
            let key = {
                let mut guard = smart.lock();
                let switches = store.switches_for(&guard.last_class_raw);
                let mut key = None;
                for _ in 0..4 {
                    let k = (guard.skill_index % 4) + 1;
                    guard.skill_index = guard.skill_index.wrapping_add(1);
                    if switches.on(k) {
                        key = Some(k.to_string());
                        break;
                    }
                }
                key
            };
            if let Some(key) = key {
                let _ = flash.call_bool("useSkill", &[FlashArg::from(key)]);
            }
            true
        }
    }
}

/// Temporarily pauses Auto Attack (if running), waits 700ms so any in-flight cast settles,
/// invokes `forceUseSkill`, and holds 250ms before resuming Auto Attack.
/// When `always_wait` is true (e.g. inside Maid's own combat loop), the 700ms/250ms
/// delays are applied even if standalone `AutoAttack` is not active.
pub fn force_use_skill_with_pause(
    bot: &crate::Bot,
    flash: &Flash,
    idx: &str,
    always_wait: bool,
) {
    let pause_guard = bot.auto_attack.pause_guard();
    if pause_guard.is_some() || always_wait {
        crate::clock::sleep(std::time::Duration::from_millis(700));
    }
    let _ = flash.call_bool("forceUseSkill", &[FlashArg::from(idx)]);
    if pause_guard.is_some() || always_wait {
        crate::clock::sleep(std::time::Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_gate_saved_by_rev_1_4_1_casts_only_at_or_under_it() {
        let bot = crate::Bot::new();
        let skill: crate::gbot::SkillEntry = serde_json::from_value(serde_json::json!({
            "Text": "Heal", "Index": "2", "Type": 1,
            "SafePercentage": 60, "SafeHp": true, "SafeMp": false, "ComparisonType": false
        }))
        .unwrap();
        for (hp, casts) in [(50, true), (60, true), (70, false)] {
            bot.state.update_player(crate::state::PlayerSnapshot {
                hp,
                max_hp: 100,
                ..Default::default()
            });
            assert_eq!(skill_gate_open(&bot.player_snapshot(), &skill), casts, "{hp}");
        }
    }

    use super::*;
    use crate::engine::smart_combat::{
        CompareOp, CounterAction, RotationMode, SmartClassProfile, SmartCondition, SmartRule,
    };
    use std::collections::HashMap;

    fn ready_state(class_name: &str) -> CombatState {
        CombatState {
            class_name: class_name.to_string(),
            hp: 4000,
            max_hp: 4000,
            mp: 100,
            has_target: true,
            counter_attack: false,
            ready: vec![true, true, true, true, true],
            self_auras: HashMap::new(),
            target_auras: HashMap::new(),
        }
    }

    fn with_self_aura(mut state: CombatState, name: &str, val: i32) -> CombatState {
        state.self_auras.insert(normalize_aura_key(name), val);
        state
    }

    fn with_target_aura(mut state: CombatState, name: &str, val: i32) -> CombatState {
        state.target_auras.insert(normalize_aura_key(name), val);
        state
    }

    #[test]
    fn counter_attack_blocks_all_skills() {
        let mut smart = SmartCombatState::default();
        let mut s = ready_state("Void Highlord");
        s.counter_attack = true;
        assert_eq!(smart.choose_skill(&s), None);
    }

    #[test]
    fn csh_combo_cycles_reload_rift_and_nuke() {
        let mut smart = SmartCombatState::default();

        // Reload when Rounds Empty is active
        let s_reload = with_self_aura(ready_state("Chrono ShadowSlayer"), "Rounds Empty", 1);
        assert_eq!(smart.choose_skill(&s_reload), Some(1));

        // Open with skill 2 when Temporal Rift < 1
        let s_no_rift = ready_state("Chrono ShadowHunter");
        assert_eq!(smart.choose_skill(&s_no_rift), Some(2));

        // Stack skill 3 four times, then nuke with skill 4 and reset counter
        let s_rift = with_self_aura(ready_state("Chrono ShadowSlayer"), "Temporal Rift", 1);
        for _ in 0..4 {
            assert_eq!(smart.choose_skill(&s_rift), Some(3));
        }
        assert_eq!(smart.counter("rift"), 4);
        assert_eq!(smart.choose_skill(&s_rift), Some(4));
        assert_eq!(smart.counter("rift"), 0);
    }

    #[test]
    fn arcana_invoker_phases_and_nuke() {
        let mut smart = SmartCombatState::default();

        // Pre-world without The Fool -> draw with skill 1
        let s1 = ready_state("Arcana Invoker");
        assert_eq!(smart.choose_skill(&s1), Some(1));

        // Pre-world with Fool + Judgement -> advance to The World with skill 1
        let s2 = with_self_aura(
            with_self_aura(ready_state("Arcana Invoker"), "0 - The Fool", 1),
            "XX - Judgement",
            1,
        );
        assert_eq!(smart.choose_skill(&s2), Some(1));

        // In The World with 2/4 on CD, MP <= 50, End of The World > 10 -> nuke with skill 1
        let mut s3 = with_self_aura(
            with_self_aura(ready_state("Arcana Invoker"), "XXI - The World", 1),
            "End of The World",
            11,
        );
        s3.ready = vec![true, true, false, true, false];
        s3.mp = 40;
        assert_eq!(smart.choose_skill(&s3), Some(1));
    }

    #[test]
    fn ranger_and_kathool_prioritize_stack_nukes() {
        let mut smart = SmartCombatState::default();

        // Master Ranger skips 3 when Marks < 6 and prioritizes 3 when target has 6 Marks
        let s_low = ready_state("Master Ranger");
        assert!(!s_low.can_use_skill(3));
        let s_six = with_target_aura(ready_state("Master Ranger"), "Marks", 6);
        assert_eq!(smart.choose_skill(&s_six), Some(3));

        // Kathool Adept skips 3 when Feeding < 5 and prioritizes 3 at 5 stacks
        let s_k_low = ready_state("Kathool Adept");
        assert!(!s_k_low.can_use_skill(3));
        let s_k_five = with_self_aura(ready_state("Kathool Adept"), "Feeding", 5);
        assert_eq!(smart.choose_skill(&s_k_five), Some(3));
    }

    #[test]
    fn timekeeper_keeps_compress_time_and_holds_nuke_until_four_rifts() {
        let mut smart = SmartCombatState::default();

        // Compress Time is down -> priority override casts Skill 3 (index 2)
        let s_no_buff = ready_state("TimeKeeper");
        assert_eq!(smart.choose_skill(&s_no_buff), Some(2));

        // Alias match + buff active (Compress Time > 0) -> Skill 3 is skipped by its guard
        let s_active = with_self_aura(ready_state("TimeKiller"), "Compress Time", 10);
        assert!(!s_active.can_use_skill(2));

        // Buff active, Temporal Rift < 4 -> Skill 4 (index 3) is guarded, rotation skips it
        let s_low = with_self_aura(ready_state("TimeKiller"), "Compress Time", 1);
        assert!(!s_low.can_use_skill(3));
        assert_ne!(smart.choose_skill(&s_low), Some(3));

        // Temporal Rift >= 4 -> guard lifts and Skill 4 can fire
        let mut s_ready = with_self_aura(
            with_self_aura(ready_state("TimeKeeper"), "Compress Time", 1),
            "Temporal Rift",
            4,
        );
        assert!(s_ready.can_use_skill(3));
        s_ready.ready = vec![false, false, false, true, true, false];
        assert_eq!(smart.choose_skill(&s_ready), Some(3));
    }

    #[test]
    fn class_guards_respect_hp_mp_and_auras() {
        // Void Highlord: skip 1 & 3 under 60% HP
        let mut vhl = ready_state("Void Highlord");
        vhl.hp = 2000;
        assert!(!vhl.can_use_skill(1));
        assert!(vhl.can_use_skill(2));
        assert!(!vhl.can_use_skill(3));
        assert!(vhl.can_use_skill(4));

        // Lich: skip 4 under 70% HP, skip 3 when MP > 40
        let mut lich = ready_state("Lich");
        lich.hp = 2500;
        lich.mp = 60;
        assert!(!lich.can_use_skill(3));
        assert!(!lich.can_use_skill(4));
        assert!(lich.can_use_skill(2));

        // ArchPaladin: skip 2 above 60% HP
        let ap = ready_state("ArchPaladin");
        assert!(!ap.can_use_skill(2));

        // Hollowborn Vindicator: Safeguard -> 1/3, Decay -> 2, neither -> 4
        let hbv_none = ready_state("Hollowborn Vindicator");
        assert!(!hbv_none.can_use_skill(1));
        assert!(!hbv_none.can_use_skill(2));
        assert!(hbv_none.can_use_skill(4));
        let hbv_decay = with_self_aura(ready_state("Hollowborn Vindicator"), "Decay", 1);
        assert!(hbv_decay.can_use_skill(2));
        assert!(!hbv_decay.can_use_skill(4));
        let hbv_safe = with_self_aura(ready_state("Hollowborn Vindicator"), "Safeguard", 1);
        assert!(hbv_safe.can_use_skill(1));
        assert!(hbv_safe.can_use_skill(3));
        assert!(!hbv_safe.can_use_skill(2));

        // King's Echo: skip 3 while Waiting For Corvak is active
        let ke = with_self_aura(ready_state("King's Echo"), "Waiting For Corvak", 1);
        assert!(!ke.can_use_skill(3));
    }

    #[test]
    fn custom_profile_evaluates_rules_and_serializes_roundtrip() {
        let custom = SmartClassProfile {
            name: "Legion Revenant".into(),
            aliases: vec!["LR".into()],
            mode: RotationMode::Priority,
            rules: vec![
                SmartRule {
                    skill_idx: 2,
                    match_any: false,
                    conditions: vec![SmartCondition::hp(CompareOp::Lt, 70)],
                    stop_if_unready: false,
                    counter_action: CounterAction::None,
                },
                SmartRule {
                    skill_idx: 4,
                    match_any: false,
                    conditions: vec![SmartCondition::counter("arc", CompareOp::Ge, 2)],
                    stop_if_unready: false,
                    counter_action: CounterAction::Set {
                        name: "arc".into(),
                        value: 0,
                    },
                },
                SmartRule {
                    skill_idx: 1,
                    match_any: false,
                    conditions: vec![],
                    stop_if_unready: false,
                    counter_action: CounterAction::Increment {
                        name: "arc".into(),
                        delta: 1,
                    },
                },
            ],
            guards: vec![],
            ..Default::default()
        };

        let json = serde_json::to_string(&vec![custom]).unwrap();
        let parsed: Vec<SmartClassProfile> = serde_json::from_str(&json).unwrap();
        let store = SmartCombatStore::from_profiles(parsed);
        let prof = store.find_profile("LR").expect("alias LR should match");

        let mut smart = SmartCombatState::default();
        let mut s = ready_state("Legion Revenant");
        assert_eq!(smart.choose_skill_with(&s, Some(&prof)), Some(1));
        assert_eq!(smart.choose_skill_with(&s, Some(&prof)), Some(1));
        assert_eq!(smart.counter("arc"), 2);
        assert_eq!(smart.choose_skill_with(&s, Some(&prof)), Some(4));
        assert_eq!(smart.counter("arc"), 0);

        s.hp = 2000;
        assert_eq!(smart.choose_skill_with(&s, Some(&prof)), Some(2));
    }

    #[test]
    fn skill_6_potion_scroll_rule_and_force_call() {
        use crate::engine::smart_combat::ConditionKind;

        assert_eq!(skill_call_name("5", false), "forceUseSkill");
        assert_eq!(skill_call_name("1", false), "useSkill");
        assert_eq!(skill_call_name("1", true), "forceUseSkill");

        let prof = SmartClassProfile {
            name: "Test Class".into(),
            aliases: vec![],
            mode: RotationMode::Rotating,
            rules: vec![SmartRule {
                skill_idx: 5,
                match_any: false,
                conditions: vec![SmartCondition {
                    kind: ConditionKind::SkillReady,
                    key: String::new(),
                    op: CompareOp::Eq,
                    value: 6,
                }],
                stop_if_unready: false,
                counter_action: CounterAction::None,
            }],
            guards: vec![],
            ..Default::default()
        };

        let mut smart = SmartCombatState::default();
        let mut s = ready_state("Test Class");
        s.ready = vec![true, true, true, true, true, true];
        assert_eq!(smart.choose_skill_with(&s, Some(&prof)), Some(5));

        s.ready = vec![true, true, true, true, true, false];
        assert_ne!(smart.choose_skill_with(&s, Some(&prof)), Some(5));
    }

    /// A game that answers a rest as told: how much HP it gives, and whether it is broken off.
    struct RestGame {
        state: std::sync::Arc<crate::state::GameState>,
        gives: i32,
        attacked: bool,
        stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
        calls: Mutex<Vec<String>>,
    }

    impl crate::host::FlashHost for RestGame {
        fn call(&self, name: &str, _: &[FlashArg]) -> Result<String, crate::host::BotError> {
            self.calls.lock().push(name.into());
            if name == "rest" {
                let mut p = self.state.snapshot();
                p.hp += self.gives;
                p.state = if self.attacked { 2 } else { 1 };
                self.state.update_player(p);
                if let Some(running) = &self.stop {
                    running.store(false, std::sync::atomic::Ordering::Release);
                }
            }
            Ok("true".into())
        }
    }

    /// Tries to rest `tries` times at 40 of 100 HP; says how often it rested and how long it took.
    fn rests(below: u8, in_combat: bool, gives: i32, attacked: bool, stop: bool, tries: usize) -> (usize, Duration) {
        let bot = crate::Bot::new();
        let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let game = std::sync::Arc::new(RestGame {
            state: bot.state.clone(),
            gives,
            attacked,
            stop: stop.then(|| running.clone()),
            calls: Mutex::default(),
        });
        bot.set_host(game.clone());
        let flash = bot.flash().unwrap();
        let mut config = crate::gbot::BotConfig { rest_below: below, ..Default::default() };
        let mut vars = crate::runner::BotVars::default();
        let (mut cursor, mut set, mut stack, mut dir) = (0usize, String::new(), Vec::new(), None);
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
        let start = std::time::Instant::now();
        for _ in 0..tries {
            bot.state.update_player(crate::state::PlayerSnapshot {
                logged_in: true,
                alive: true,
                hp: 40,
                max_hp: 100,
                state: if in_combat { 2 } else { 1 },
                ..Default::default()
            });
            rest_if_low(&mut ctx);
        }
        let n = game.calls.lock().iter().filter(|c| *c == "rest").count();
        (n, start.elapsed())
    }

    #[test]
    fn rests_under_the_percentage_when_nothing_attacks() {
        assert_eq!(rests(50, false, 60, false, false, 2).0, 2);
        assert_eq!(rests(40, false, 60, false, false, 1).0, 0, "40 is not under 40");
    }

    #[test]
    fn does_not_rest_in_combat() {
        assert_eq!(rests(50, true, 60, false, false, 1).0, 0);
    }

    #[test]
    fn a_script_without_the_setting_never_rests() {
        assert_eq!(crate::gbot::BotConfig::default().rest_below, 0);
        assert_eq!(rests(0, false, 60, false, false, 1).0, 0);
    }

    #[test]
    fn a_rest_that_did_not_help_is_not_tried_again_soon() {
        assert_eq!(rests(50, false, 5, true, false, 3).0, 1);
        assert_eq!(rests(50, false, 30, true, false, 3).0, 3, "this one helped");
    }

    #[test]
    fn stop_ends_a_rest_at_once() {
        let (n, took) = rests(50, false, 0, false, true, 1);
        assert_eq!(n, 1);
        assert!(took < Duration::from_secs(2), "{took:?}");
    }
}
