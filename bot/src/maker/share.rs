use super::*;
use crate::control::protocol::{base64_decode, base64_encode};
use crate::engine::chain_act::ChainAction;
use crate::script_library::{chain::analyze_chain_text, risk};
use flate2::{Compression, bufread::ZlibDecoder, write::ZlibEncoder};
use std::io::{Read, Write};

const MAX_RAW: usize = 65536;
pub const MAX_CODE: usize = 4096;

pub fn review(c: &QuestChain) -> Result<(), String> {
    let compiled = c.compile()?;
    for cmd in &compiled.config.commands {
        if let BotCommand::ChainAct { action } = cmd
            && let Some(buy) = action.listed()
            && buy.shop.is_some()
            && (buy.ac || buy.price.is_none())
        {
            return Err("Only purchases with a known gold price are allowed.".into());
        }
    }
    let report = analyze_chain_text(&c.to_json());
    if let Some(reason) = report.blocked_reason() {
        return Err(reason.into());
    }
    Ok(())
}
pub fn encode(c: &QuestChain) -> Result<String, String> {
    review(c)?;
    let raw = serde_json::to_vec(c).map_err(|e| e.to_string())?;
    let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
    zip.write_all(&raw).map_err(|e| e.to_string())?;
    let code = format!(
        "BQ1-{}",
        base64_encode(&zip.finish().map_err(|e| e.to_string())?)
    );
    if code.len() > MAX_CODE || raw.len() > MAX_RAW {
        return Err("This plan is too long for a code. Share its file.".into());
    }
    Ok(code)
}
pub fn decode(code: &str) -> Result<QuestChain, String> {
    if code.len() > MAX_CODE {
        return Err("That code is too long.".into());
    }
    let data = code
        .strip_prefix("BQ1-")
        .and_then(base64_decode)
        .ok_or("Expected a BQ1 share code.")?;
    let mut zip = ZlibDecoder::new(data.as_slice());
    let mut raw = String::new();
    zip.by_ref()
        .take(MAX_RAW as u64 + 1)
        .read_to_string(&mut raw)
        .map_err(|_| "Damaged code.")?;
    if !zip.get_ref().is_empty() || raw.len() > MAX_RAW {
        return Err("Invalid code size.".into());
    }
    import(&raw)
}
pub fn import(raw: &str) -> Result<QuestChain, String> {
    if raw.len() > MAX_RAW {
        return Err("This shared plan is too large.".into());
    }
    let c = QuestChain::parse(raw)?;
    review(&c)?;
    if c.farm.as_ref().is_some_and(|f| f.passes == 0) {
        return Err("This file repeats without stopping.".into());
    }
    for s in c.steps.iter().chain(c.farm.iter().flat_map(|f| &f.steps)) {
        if let Some(a) = &s.action
            && a.shop().is_some()
        {
            let n = a.listed().and_then(|l| l.count).ok_or("Missing amount.")?;
            let goal = Goal {
                kind: Kind::Merge,
                name: a.item().into(),
                count: n,
            };
            let known = plan(
                goal,
                Character {
                    level: 100,
                    member: true,
                },
            )?;
            if known.steps.last().and_then(|s| s.action.as_ref()) != Some(a) {
                return Err("That purchase differs from the wiki listing.".into());
            }
        }
    }
    Ok(c)
}
/// Convert only the combinations whose meaning survives the round trip.
pub struct Legacy {
    pub chain: QuestChain,
    pub omitted: Vec<String>,
}

pub fn legacy(raw: &str) -> Result<Legacy, String> {
    let report = risk::analyze_gbot_text(raw);
    if let Some(e) = report.blocked_reason() {
        return Err(e.into());
    }
    let cfg = BotConfig::from_gbot_json(raw).map_err(|e| e.to_string())?;
    let mut omitted = vec![];
    let mut settings = Settings {
        reconnect: cfg.auto_relogin,
        pickup_all: cfg.enable_pickup_all,
        rest: cfg.rest_below,
        ..Default::default()
    };
    // Old files may carry RestBelow in their extra settings. BotConfig's
    // runtime rest field itself is never serialized.
    if let Some(n) = cfg
        .extra
        .get("RestBelow")
        .and_then(|v| v.as_u64())
        .filter(|&n| n <= 100)
    {
        settings.rest = n as u8;
    }
    for skill in &cfg.skills {
        if skill.safe_health
            || skill.safe_mana
            || skill.safe_value != 0
            || skill.is_safe_mp
            || skill.safe_type != 0
            || skill.skill_type != 0
        {
            omitted.push("Skill order with special rules for when to use a skill".into());
            settings.skills.clear();
            break;
        }
        match skill.index.parse::<u8>() {
            Ok(n @ 1..=4) if settings.skills.len() < 12 => settings.skills.push(n),
            _ => {
                omitted.push("Skill order with unavailable skills or more than 12 entries".into());
                settings.skills.clear();
                break;
            }
        }
    }
    for b in &cfg.boosts {
        if b.id > 0
            && b.name.len() <= 100
            && b.name.to_lowercase().contains("boost")
            && settings.boosts.len() < 16
        {
            settings.boosts.push((b.id, b.name.clone()));
        } else {
            omitted.push(format!("Boost that could not be matched: {}", b.name));
        }
    }
    let mut filter = cfg.drop_filter.clone().unwrap_or_default();
    for item in &cfg.drops {
        if !filter.keep.contains(item) {
            filter.keep.push(item.clone());
        }
    }
    // Compare all serialized options, including extensions we don't know.
    // Don't display arbitrary values such as server or follow names.
    let defaults = serde_json::to_value(BotConfig::default()).map_err(|e| e.to_string())?;
    let actual = serde_json::to_value(&cfg).map_err(|e| e.to_string())?;
    for (key, value) in actual.as_object().ok_or("Cannot read old settings.")? {
        if defaults.get(key) == Some(value) {
            continue;
        }
        let label = match key.as_str() {
            "Commands" | "Skills" | "Boosts" | "AutoRelogin" | "EnablePickupAll" | "Drops"
            | "DropFilter" => continue,
            "RestBelow" if value.as_u64().is_some_and(|n| n <= 100) => continue,
            "Author" => "Author credit",
            "Description" => "File description",
            "Items" => "Items to equip or carry",
            "Quests" => "Extra quests",
            "SkillDelay" => "Wait between skills",
            "BotDelay" => "Wait between steps",
            "EnablePickup" => "Turning off drop pickup",
            "EnableRejection" => "Rejecting unlisted drops",
            "EnablePickupAcTagged" => "Picking up all AC-tagged drops",
            "AutoReloginAny" => "Reconnect to any server",
            "Server" => "Preferred server",
            "RelogDelay" => "Wait before reconnecting",
            "RelogRetryUponFailure" => "Retry a failed login",
            "InfiniteAttackRange" => "Extended attack range",
            "ProvokeMonsters" => "Provoke monsters",
            "EnemyMagnet" => "Pull monsters closer",
            "LagKiller" => "Reduce lag",
            "HidePlayers" => "Hide players",
            "SkipCutscenes" => "Skip cutscenes",
            "DisableAnimations" => "Turn off animations",
            "WalkSpeed" | "WalkSpeedEnabled" => "Custom walking speed",
            "AntiCounter" => "Counterattack setting",
            "FollowCheck" | "FollowName" => "Following another player",
            "RestartUponDeath" => "Restart after dying",
            "RestartOnAFK" => "Restart after going idle",
            "InventOnStart" => "Inventory on start",
            "BankOnStop" => "Bank items when stopping",
            "ExitCombatBeforeRest" => "Leave combat before resting",
            "ExitCombatBeforeQuest" => "Leave combat before quests",
            "SkipDelayIndexIf" => "Skip the wait after a condition",
            "DropDelay" => "Wait before picking up drops",
            "Equipment" => "Equipment set",
            other => {
                omitted.push(format!("Other file setting: {other}"));
                continue;
            }
        };
        if !omitted.iter().any(|s| s == label) {
            omitted.push(label.into())
        }
    }
    let mut at = ChainStep::new(0, "");
    let mut lines = vec![];
    let mut pending = None;
    for cmd in cfg.commands {
        match cmd {
            BotCommand::Join { map, cell, pad } => {
                at.map = map;
                at.cell = cell;
                at.pad = pad
            }
            BotCommand::AcceptQuest { quest_id } if pending.is_none() => {
                pending = Some(lines.len());
                at.quest = quest_id
            }
            BotCommand::CompleteQuest {
                quest_id,
                item_id,
                qty: 1,
            } if at.quest == quest_id && pending.is_some_and(|i| lines.len() > i) => {
                let last: &mut ChainStep = lines.last_mut().unwrap();
                last.reward = item_id;
                at.quest = 0;
                pending = None
            }
            BotCommand::KillFor {
                monster,
                item_name,
                quantity,
                is_temp,
                quest_id: 0,
                ..
            } => {
                let mut s = at.clone();
                s.monsters.push(monster);
                s.item = item_name;
                s.count = quantity
                    .parse()
                    .map_err(|_| "This count changes while playing.")?;
                s.temp = is_temp;
                lines.push(s)
            }
            BotCommand::Kill { monster, .. } if at.quest == 0 => {
                let mut s = at.clone();
                s.monsters.push(monster);
                lines.push(s)
            }
            BotCommand::Stop => break,
            BotCommand::Log { .. } | BotCommand::Blank { .. } => {}
            other => {
                return Err(format!(
                    "Cannot safely convert this step: {}",
                    risk::plain_step(&other)
                ));
            }
        }
    }
    if pending.is_some() {
        return Err("The file accepts a quest without turning it in.".into());
    }
    let mut chain = build("Imported hunt", lines, settings)?;
    if !filter.is_empty() {
        chain.drops = Some(filter);
    }
    review(&chain)?;
    Ok(Legacy { chain, omitted })
}
pub fn round(c: &QuestChain) -> Result<QuestChain, String> {
    review(c)?;
    let all = if c.steps.is_empty() {
        &c.farm.as_ref().ok_or("No hunt.")?.steps
    } else {
        &c.steps
    };
    let first = all
        .iter()
        .position(|s| s.action.is_none())
        .ok_or("There is no fight to test without a purchase.")?;
    let mut lines = vec![];
    for s in &all[first..] {
        if !lines.is_empty() && (s.quest == 0 || s.quest != all[first].quest) {
            break;
        }
        let mut s = s.clone();
        s.until = None;
        s.rank = 0;
        if s.quest == 0 {
            s.count = 1
        }
        lines.push(s)
    }
    let mut settings = c.settings.clone().unwrap_or_default();
    settings.boosts.clear();
    settings.bank = false;
    settings.retry = false;
    build(&format!("Test {}", c.name), lines, settings)
}
pub fn banking(
    c: &QuestChain,
    items: &[crate::state::SimpleItem],
    slots: i32,
) -> Option<ChainStep> {
    if slots <= 0 || items.len() < slots as usize {
        return None;
    }
    let mut keep = std::collections::BTreeSet::new();
    for s in c.steps.iter().chain(c.farm.iter().flat_map(|f| &f.steps)) {
        keep.insert(s.item.to_lowercase());
        if let Some(Until::Reward(item, _)) = &s.until {
            keep.insert(item.to_lowercase());
        }
        if let Some(a) = &s.action {
            keep.insert(a.item().to_lowercase());
            if let ChainAction::Merge { eats, .. } = a {
                keep.extend(eats.iter().map(|p| p.item.to_lowercase()))
            }
        }
    }
    if let Some(f) = &c.drops {
        keep.extend(f.keep.iter().map(|s| s.to_lowercase()))
    }
    let item = items.iter().find(|i| {
        !i.equipped
            && i.is_ac
            && !i.name.is_empty()
            && !keep.contains(&i.name.to_lowercase())
            && matches!(i.category.as_str(), "Sword" | "Cape" | "Helm" | "Armor")
    })?;
    let mut line = ChainStep::new(0, "");
    line.action = Some(ChainAction::BankIn {
        item: item.name.clone(),
        count: None,
    });
    Some(line)
}

/// A plain goal can be re-planned locally. A changed or composite plan travels
/// as the exact compressed chain instead. Neither form carries permission.
pub fn share(c: &QuestChain, goal: &Goal, who: Character) -> Result<String, String> {
    let route = plan(goal.clone(), who)?;
    let standard = Settings {
        bank: true,
        retry: true,
        ..Default::default()
    };
    let fresh = build(&goal.title(), route.steps, standard)?;
    if fresh.to_json() != c.to_json() {
        return encode(c);
    }
    let index = TILES
        .iter()
        .position(|row| row.0 == goal.kind)
        .ok_or("Unknown goal.")?;
    Ok(format!(
        "BQ-{}-{}-{}",
        index + 1,
        goal.count,
        base64_encode(goal.name.as_bytes())
    ))
}
pub fn receive(code: &str, who: Character) -> Result<QuestChain, String> {
    if !code.starts_with("BQ-") {
        return decode(code);
    }
    if code.len() > 360 {
        return Err("This goal code is too long.".into());
    }
    let mut fields = code[3..].split('-');
    let kind = fields
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| TILES.get(i))
        .ok_or("Unknown goal.")?
        .0;
    let count = fields
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|n| *n > 0)
        .ok_or("Missing amount.")?;
    let name = fields
        .next()
        .and_then(base64_decode)
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or("Damaged goal name.")?;
    if fields.next().is_some()
        || name.is_empty()
        || name.chars().any(char::is_control)
        || name.contains(['[', '{', '%'])
        || kind == Kind::Class
            && name != "Current class"
            && crate::lookup::look(&name)["status"] != "found"
    {
        return Err("Invalid goal code.".into());
    }
    let goal = Goal { kind, count, name };
    let route = plan(goal.clone(), who)?;
    let chain = build(
        &goal.title(),
        route.steps,
        Settings {
            bank: true,
            retry: true,
            ..Default::default()
        },
    )?;
    review(&chain)?;
    Ok(chain)
}
