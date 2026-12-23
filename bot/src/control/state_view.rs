//! `state`: what BeastQuest knows about a tab, read from `GameState` with no game calls.

use super::protocol::{ControlError, ErrorCode};
use crate::Bot;
use crate::state::{AuraSnap, SimpleItem};
use serde_json::{Map, Value, json};

pub const SECTIONS: [&str; 12] = [
    "player",
    "map",
    "monsters",
    "inventory",
    "temp_inventory",
    "bank",
    "quests",
    "drops",
    "skills",
    "auras",
    "bot",
    "shop",
];

/// JSON Pointer patterns of the fields holding text from the game server or other players.
fn untrusted_paths(section: &str) -> &'static [&'static str] {
    match section {
        "player" => &["/player/username", "/player/target_name", "/player/class_name", "/player/server", "/player/target/name", "/player/target/cell"],
        "map" => &["/map/name", "/map/room", "/map/cell", "/map/pad", "/map/cells/*"],
        "monsters" => &["/monsters/*/name", "/monsters/*/cell", "/monsters/*/race", "/monsters/*/file"],
        "inventory" => &["/inventory/*/name", "/inventory/*/category", "/inventory/*/meta", "/inventory/*/raw"],
        "temp_inventory" => &["/temp_inventory/*/name", "/temp_inventory/*/category", "/temp_inventory/*/meta", "/temp_inventory/*/raw"],
        "bank" => &["/bank/*/name", "/bank/*/category", "/bank/*/meta", "/bank/*/raw"],
        "skills" => &["/skills/*/ref", "/skills/*/target"],
        "auras" => &["/auras/self/*/name", "/auras/target/*/name"],
        "quests" => &["/quests/*/name", "/quests/*/requirements/*/name"],
        "drops" => &["/drops/*/name", "/drops/*/category"],
        "shop" => &["/shop/name", "/shop/items/*/name", "/shop/items/*/category", "/shop/items/*/requirements/*/text"],
        "bot" => &[
            "/bot/loaded",
            "/bot/progress/script",
            "/bot/progress/phase_label",
            "/bot/progress/detail",
            "/bot/progress/failure",
            "/bot/progress/warning",
            "/bot/end_reason/name",
            "/bot/end_reason/reason",
            "/bot/cs_run/script",
            "/bot/cs_run/reason",
        ],
        _ => &[],
    }
}

/// What a `state` read asked for beyond the section names.
#[derive(Clone, Copy, Debug, Default)]
pub struct StateOptions {
    /// Add each item's own game object as `raw` (with `iQty` and `CharItemID` made current).
    pub raw_items: bool,
}

fn item_json(i: &SimpleItem, temp: bool, opts: StateOptions) -> Value {
    let mut v = json!({
        "id": i.id,
        "char_item_id": i.char_item_id,
        "name": i.name,
        "qty": i.qty,
        "max_stack": i.max_stack,
        "category": i.category,
        "ac": i.is_ac,
        "equipped": i.equipped,
        "temp": temp,
        "level": i.level,
        "enh_level": i.enh_level,
        "member": i.member,
        "meta": i.meta,
    });
    if opts.raw_items {
        let raw = match &i.raw {
            Some(raw) => {
                let mut raw = Value::clone(raw);
                super::redact::scrub_json(&mut raw);
                if let Value::Object(m) = &mut raw {
                    m.insert("iQty".into(), json!(i.qty));
                    if i.char_item_id > 0 {
                        m.insert("CharItemID".into(), json!(i.char_item_id));
                    }
                }
                raw
            }
            None => Value::Null,
        };
        v["raw"] = raw;
    }
    v
}

fn now_unix_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn aura_json(a: &AuraSnap, now_ms: f64) -> Value {
    let remaining_s = if a.dur < 0.0 || a.ts <= 0.0 {
        Value::Null
    } else {
        json!(((a.ts + a.dur * 1000.0 - now_ms) / 1000.0).max(0.0))
    };
    json!({
        "name": a.name,
        "value": a.value,
        "stacks": a.stacks,
        "duration_s": if a.dur < 0.0 { Value::Null } else { json!(a.dur) },
        "started_ms": a.ts,
        "remaining_s": remaining_s,
    })
}

/// The C# run as clients see it: its state, time and end reason. Its log is not sent.
fn cs_run_json(r: &crate::script_library::skua::SkuaRunReport) -> Value {
    json!({
        "script": r.script,
        "state": r.state.word(),
        "elapsed_s": r.elapsed.as_secs(),
        "reason": r.reason,
    })
}

fn section(bot: &Bot, name: &str, opts: StateOptions) -> Value {
    let st = &bot.state;
    match name {
        "player" => {
            let p = st.player.read();
            // One target object (engine::world), shown the way this section always showed it: the
            // monster under `target`, and what kind of thing is targeted under `target_kind`.
            let t = crate::engine::world::target_of(&p);
            let (target, target_kind) = match &t {
                Some(t) => match t.kind {
                    crate::engine::world::TargetKind::Monster { mon_map_id, mon_id } => (
                        json!({
                            "mon_map_id": mon_map_id,
                            "mon_id": mon_id,
                            "name": t.name,
                            "cell": t.cell,
                            "hp": t.hp,
                            "max_hp": t.max_hp,
                            "state": t.state,
                        }),
                        json!("monster"),
                    ),
                    crate::engine::world::TargetKind::Player => (Value::Null, json!("player")),
                    crate::engine::world::TargetKind::Myself => (Value::Null, json!("self")),
                },
                None => (Value::Null, Value::Null),
            };
            json!({
                "logged_in": p.logged_in,
                "username": p.username,
                "uid": if p.uid > 0 { p.uid } else { st.user_id() },
                "level": p.level,
                "xp": p.xp,
                "hp": p.hp,
                "max_hp": p.max_hp,
                "mp": p.mp,
                "max_mp": p.max_mp,
                "gold": p.gold,
                "coins": p.coins,
                "class_name": p.class_name,
                "class_rank": p.class_rank,
                "member": p.member,
                "alive": p.alive,
                "state": p.state,
                "in_combat": p.state == 2,
                "afk": st.is_afk(),
                "loaded": p.loaded,
                "map_loading": p.map_loading,
                "x": p.x,
                "y": p.y,
                "server": p.server,
                "server_ip": p.server_ip,
                "target": target,
                "target_kind": target_kind,
                // Slots as the game sent them at login (0 until then); bank_count is the game's
                // own count of items in the bank (null until the inventory arrived).
                "bag_slots": p.bag_slots,
                "bank_slots": p.bank_slots,
                "house_slots": p.house_slots,
                "bank_count": *st.bank_count.read(),
                // A monster preparing a counter attack (combat holds off until it fades).
                "counter_attack": crate::engine::world::counter_attack(bot).map(|c| json!({
                    "mon_map_id": c.mon_map_id,
                    "for_ms": u64::try_from(c.since.elapsed().as_millis()).unwrap_or(u64::MAX),
                })),
                "target_is_player": p.target_is_player,
                "target_name": p.target_name,
                "target_hp": p.target_hp,
                "target_max_hp": p.target_max_hp,
            })
        }
        "auras" => {
            let p = st.player.read();
            let now = now_unix_ms();
            json!({
                "self": p.self_auras.iter().map(|a| aura_json(a, now)).collect::<Vec<_>>(),
                "target": p.target_auras.iter().map(|a| aura_json(a, now)).collect::<Vec<_>>(),
            })
        }
        "map" => {
            let (map, cell, pad) = bot.read_player(|p| (p.map.clone(), p.cell.clone(), p.pad.clone()));
            let mut pads: Vec<String> = st.available_pads_snapshot().into_iter().collect();
            pads.sort();
            json!({
                "name": map,
                "room": st.room_number(),
                "room_id": st.room_id(),
                "cell": cell,
                "pad": pad,
                "cells": st.cell_list(),
                "pads": pads,
            })
        }
        "monsters" => Value::Array(
            st.monsters
                .read()
                .iter()
                .map(|m| {
                    json!({
                        "mon_map_id": m.mon_map_id,
                        "name": m.name,
                        "cell": m.cell,
                        "hp": m.hp,
                        "max_hp": m.max_hp,
                        "mon_id": m.mon_id,
                        "state": m.state,
                        "race": m.race,
                        "level": m.level,
                        "file": m.file,
                        "alive": m.hp > 0,
                    })
                })
                .collect(),
        ),
        "inventory" => {
            let inventory = st.inventory.read();
            let flags = st.inventory_favorites.read();
            Value::Array(inventory.iter().map(|i| {
                let mut row = item_json(i, false, opts);
                row["favorite"] = json!(flags.get(&i.id).filter(|_| i.id > 0));
                row
            }).collect())
        }
        "temp_inventory" => Value::Array(
            st.temp_inventory.read().iter().map(|i| item_json(i, true, opts)).collect(),
        ),
        "bank" => Value::Array(st.bank.read().iter().map(|i| item_json(i, false, opts)).collect()),
        "quests" => Value::Array(
            st.quest_list()
                .iter()
                .map(|q| {
                    json!({
                        "id": q.id,
                        "name": q.name,
                        "accepted": q.accepted,
                        "requirements": q.reqs.iter().map(|r| json!({
                            "item_id": r.item_id,
                            "name": r.name,
                            "required": r.required,
                            "temp": r.is_temp,
                            "have": st.item_qty(r.item_id, &r.name, r.is_temp),
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect(),
        ),
        "shop" => {
            // The shop the game last opened, each listing with what buying one requires
            // (`met` null where BeastQuest's state cannot tell).
            let p = st.snapshot();
            crate::engine::world::shop(st).map_or(Value::Null, |s| {
                json!({
                    "id": s.id,
                    "name": s.name,
                    "items": s.items.iter().map(|i| json!({
                        "item_id": i.item_id,
                        "shop_item_id": i.shop_item_id,
                        "name": i.name,
                        "cost": i.cost,
                        "ac": i.ac,
                        "level": i.level,
                        "qty": i.qty,
                        "max_stack": i.max_stack,
                        "category": i.category,
                        "member": i.member,
                        "requirements": crate::engine::world::shop_requirements(&p, i, 1).iter().map(|r| json!({
                            "kind": r.kind,
                            "text": r.text,
                            "met": r.met,
                        })).collect::<Vec<_>>(),
                    })).collect::<Vec<_>>(),
                })
            })
        }
        "drops" => {
            let mut drops = st.drop_list();
            drops.sort_by_key(|d| d.id);
            Value::Array(
                drops
                    .iter()
                    .map(|d| {
                        json!({
                            "id": d.id,
                            "name": d.name,
                            "qty": d.qty,
                            "ac": d.is_ac,
                            "category": d.category,
                            "temp": d.temp,
                        })
                    })
                    .collect(),
            )
        }
        // Time left on each cooldown is in `player.cooldowns`; this section had a field that
        // always read 0 (nothing set it), so it was removed rather than left wrong.
        "skills" => Value::Array(
            st.skills
                .read()
                .iter()
                .map(|s| {
                    json!({
                        "ref": s.skill_ref,
                        "cooldown_ms": s.cd_ms,
                        "mana": s.mp,
                        "target": s.tgt,
                    })
                })
                .collect(),
        ),
        "bot" => json!({
            "running": bot.runner.is_running(),
            "paused": bot.runner.is_paused(),
            "loaded": bot.runner.loaded_name(),
            "steps": bot.runner.command_count(),
            "step": bot.runner.current_index(),
            "auto_attack": bot.auto_attack.is_running(),
            "follower": bot.maid.is_running(),
            "game_loaded": bot.is_game_loaded(),
            "progress": serde_json::to_value(bot.progress.snapshot()).unwrap_or(Value::Null),
            "drop_filter": bot.drop_governor.current().map(|(_, by)| by),
            "end_reason": bot.runner.runs().last().map(|r| json!({
                "name": r.name,
                "outcome": r.outcome,
                "reason": r.reason,
                "ended_at": r.ended_at,
            })),
            "cs_run": crate::script_library::skua::skua_run_report(bot).map(|r| cs_run_json(&r)),
            "will_apply": will_apply(bot),
        }),
        _ => Value::Null,
    }
}

/// The game options the loaded bot carries, which loading it sets; null with none loaded.
fn will_apply(bot: &Bot) -> Value {
    if bot.runner.loaded_name().is_empty() {
        return Value::Null;
    }
    let mut options = crate::options::BotOptions::default();
    options.apply_config(&bot.runner.config());
    let mut out = super::exec::options_json(&options);
    if let Some(o) = out.as_object_mut() {
        // (A bot sets no frame rate.)
        o.remove("fps");
    }
    out
}

/// Builds `state` for `bot`. `sections` empty means all of them, each at most once.
pub fn state_json(
    bot: &Bot,
    tab: u64,
    sections: &[String],
    opts: StateOptions,
) -> Result<Value, ControlError> {
    state_json_while(bot, tab, sections, opts, &|| true)
}

/// [`state_json`] for a request that can be ended: `go_on` is asked before each section.
pub fn state_json_while(
    bot: &Bot,
    tab: u64,
    sections: &[String],
    opts: StateOptions,
    go_on: &dyn Fn() -> bool,
) -> Result<Value, ControlError> {
    let wanted: Vec<&str> = if sections.is_empty() {
        SECTIONS.to_vec()
    } else {
        let mut out = Vec::new();
        for s in sections {
            let known = SECTIONS.iter().find(|k| **k == s.as_str()).ok_or_else(|| {
                ControlError::new(
                    ErrorCode::BadRequest,
                    format!("unknown section `{s}` (sections: {})", SECTIONS.join(", ")),
                )
            })?;
            // Named twice is built once.
            if !out.contains(known) {
                out.push(*known);
            }
        }
        out
    };
    let mut obj = Map::new();
    obj.insert("tab".into(), json!(tab));
    let mut untrusted: Vec<&str> = Vec::new();
    for s in &wanted {
        if !go_on() {
            return Err(ControlError::new(ErrorCode::Cancelled, "cancelled"));
        }
        obj.insert((*s).to_string(), section(bot, s, opts));
        untrusted.extend_from_slice(untrusted_paths(s));
    }
    obj.insert("untrusted_paths".into(), json!(untrusted));
    Ok(Value::Object(obj))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_named_twice_is_built_once_and_an_ended_read_stops() {
        let bot = Bot::new();
        let twice = vec!["player".to_string(); 500];
        let asked = std::cell::Cell::new(0);
        let go_on = || {
            asked.set(asked.get() + 1);
            true
        };
        let v = state_json_while(&bot, 1, &twice, StateOptions::default(), &go_on).unwrap();
        assert_eq!(asked.get(), 1, "the section was built again");
        let paths = v["untrusted_paths"].as_array().unwrap();
        assert_eq!(paths.len(), untrusted_paths("player").len());

        let asked = std::cell::Cell::new(0);
        let ended = || {
            asked.set(asked.get() + 1);
            asked.get() < 3
        };
        let e = state_json_while(&bot, 1, &[], StateOptions::default(), &ended).unwrap_err();
        assert_eq!(e.code, ErrorCode::Cancelled);
        assert_eq!(asked.get(), 3, "it went on after it was ended");
    }

    #[test]
    fn a_raw_item_loses_its_secrets_and_room_and_skill_text_is_marked() {
        let item = SimpleItem {
            id: 7,
            name: "Gem".into(),
            raw: Some(std::sync::Arc::new(json!({"sName": "Gem", "sLink": "gem.swf", "sToken": "hunter22", "in": {"password": "hunter22"}}))),
            ..Default::default()
        };
        let v = item_json(&item, false, StateOptions { raw_items: true });
        assert!(!v.to_string().contains("hunter22"), "{v}");
        assert_eq!(v["raw"]["sLink"], "gem.swf");
        assert!(untrusted_paths("map").contains(&"/map/room"));
        assert!(untrusted_paths("skills").contains(&"/skills/*/ref"));
        assert!(untrusted_paths("skills").contains(&"/skills/*/target"));
    }

    /// SK13: the skills section no longer carries `ready_in_ms`, which always read 0 (nothing
    /// set it); time left on a cooldown comes from `player.cooldowns`.
    #[test]
    fn skills_section_has_no_ready_in_ms() {
        let bot = Bot::new();
        bot.state.skills.write().push(crate::game::state::SkillSlot {
            skill_ref: "aa".into(),
            cd_ms: 2000,
            mp: 0,
            tgt: "h".into(),
        });
        let v = state_json(&bot, 1, &["skills".to_string()], StateOptions::default()).unwrap();
        let first = &v["skills"][0];
        assert_eq!(first["cooldown_ms"], 2000);
        assert!(first.get("ready_in_ms").is_none(), "{first}");
    }
}
