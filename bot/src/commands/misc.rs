//! Misc commands: Delay, Label, GotoLabel, Index, Packet, Int, SetVar, Log, Provoke, SetFPS, Stop, Restart
//! (aligned with Grimlite-Li `Grimoire/Botting/Commands/Misc/`).

use crate::home_path::HomeDisplay;
use super::CommandContext;
use crate::gbot::{BotCommand, BotConfig, ImportedCommand, IndexOp, IntOp, resolve_gbot_path};
use crate::host::FlashArg;
use crate::control::permit::{Denied, IssuedBy, Right, Rights};
use crate::runner::{BotCallFrame, end_permit};
use crate::script_library::gate::{self, Refusal, RunGrant};
use std::sync::Arc;
use std::sync::atomic::Ordering;

pub fn execute(ctx: &mut CommandContext<'_>, cmd: &BotCommand) -> usize {
    match cmd {
        BotCommand::Delay { ms } => {
            ctx.sleep(*ms);
        }
        BotCommand::Label { .. } | BotCommand::Blank { .. } => {}
        BotCommand::GotoLabel { name } => {
            let target = ctx.resolve(name);
            if let Some(pos) = ctx.config.commands.iter().position(|c| {
                matches!(c, BotCommand::Label { name: n } if n.eq_ignore_ascii_case(&target))
            }) {
                return pos;
            }
        }
        BotCommand::Index { index, op } => {
            let n = (*index).max(0) as usize;
            return match op {
                IndexOp::Up => ctx.idx.saturating_sub(n),
                IndexOp::Down => (ctx.idx + n).min(ctx.config.commands.len()),
                IndexOp::Goto => n.min(ctx.config.commands.len()),
            };
        }
        BotCommand::Int { name, value, op } => {
            let entry = ctx.vars.ints.entry(name.clone()).or_insert(0);
            match op {
                IntOp::Set => *entry = *value,
                IntOp::Add => *entry += *value,
                IntOp::Sub => *entry -= *value,
            }
        }
        BotCommand::SetVar { name, value } => {
            let resolved = ctx.resolve(value);
            ctx.vars.strings.insert(name.clone(), resolved);
        }
        BotCommand::Log { text, debug } => {
            if text.contains("{CLEAR}") {
                if *debug {
                    ctx.bot.logs.clear_debug();
                } else {
                    ctx.bot.logs.clear_script();
                }
            } else {
                let msg = format_log_text(ctx, text);
                if *debug {
                    ctx.bot.logs.push_debug(msg);
                } else {
                    ctx.bot.logs.push_script(&msg);
                    ctx.bot.logs.push_debug(format!("[Script] {msg}"));
                }
            }
        }
        BotCommand::Stop => {
            ctx.running.store(false, Ordering::Release);
            return ctx.idx;
        }
        BotCommand::Restart => {
            return 0;
        }
        BotCommand::StopWithMessage { message } => {
            // The message is the script author's text: one line, kept short.
            let first = message.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
            let short: String = first.chars().take(120).collect();
            let more = if first.chars().count() > 120 { "..." } else { "" };
            if short.is_empty() {
                ctx.bot.logs.push_script("The script stopped itself.");
            } else {
                ctx.bot
                    .logs
                    .push_script(format!("The script stopped itself: {short}{more}"));
            }
            ctx.running.store(false, Ordering::Release);
            return ctx.idx;
        }
        BotCommand::SetBotDelay { delay, .. } => {
            let text = ctx.resolve(delay);
            match text.trim().parse::<i64>() {
                Ok(ms) => {
                    let ms = ms.clamp(0, 60_000) as u64;
                    ctx.config.bot_delay = ms;
                    // The runner copies the live delay each step, so set it there too.
                    ctx.bot.runner.set_bot_delay(ms);
                }
                Err(_) => ctx
                    .bot
                    .logs
                    .push_script(format!("Skipped: bot delay \"{text}\" is not a number.")),
            }
        }
        BotCommand::Provoke { enabled } => {
            ctx.bot.change_options(|o| o.provoke_monsters = *enabled);
        }
        BotCommand::SetFPS { fps } => {
            ctx.bot.options.update(|o| o.fps = *fps);
        }
        BotCommand::Logout => {
            let _ = crate::engine::runner::ask_logout_and_say_why(ctx.bot, ctx.flash);
            ctx.sleep(500);
        }
        BotCommand::Beep { times } => {
            let count = (*times).clamp(1, 50);
            for _ in 0..count {
                if !ctx.is_running() {
                    break;
                }
                play_alert_sound();
                ctx.sleep(250);
            }
        }
        BotCommand::GotoPlayer { player_name } => {
            let target = ctx.resolve(player_name);
            if !target.trim().is_empty() {
                let _ = ctx
                    .flash
                    .call_bool("goTo", &[FlashArg::from(target.trim())]);
                ctx.sleep(500);
                ctx.wait_until(40_000, 250, || {
                    !ctx.flash.call_bool("isMapLoading", &[]).unwrap_or(false)
                });
            }
        }
        BotCommand::ClearTemp => {
            ctx.vars.ints.clear();
            ctx.vars.strings.clear();
        }
        BotCommand::ClientMessage {
            message,
            is_warning,
        } => {
            let msg = ctx.resolve(message);
            let msg_type = if *is_warning { "warning" } else { "server" };
            let _ = ctx.flash.call_game_function(
                "chatF.pushMsg",
                &[
                    FlashArg::from(msg_type),
                    FlashArg::from(msg.as_str()),
                    FlashArg::from("SERVER"),
                    FlashArg::from(""),
                    FlashArg::from(""),
                    FlashArg::from("0"),
                ],
            );
        }
        BotCommand::LoadMap { swf } => load_map_swf(ctx, swf),
        BotCommand::LoadBot {
            bot_file_name,
            bot_file_path,
            pass_drop_list,
            pass_skill_preset,
        } => {
            let file_path = ctx.resolve(bot_file_path);
            let file_name = ctx.resolve(bot_file_name);
            let loaded = if let Some(resolved_path) =
                resolve_gbot_path(&file_path, &file_name, ctx.current_bot_dir.as_deref())
            {
                match crate::script_library::gate::read_script(&resolved_path) {
                    Ok(raw) => {
                        let display = resolved_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("bot.gbot")
                            .to_string();
                        let dir = resolved_path.parent().map(std::path::Path::to_path_buf);
                        Some((display, raw, dir, resolved_path))
                    }
                    Err(e) => {
                        ctx.bot.logs.push_debug(format!(
                            "[Bot] LoadBot read error ({}): {e}",
                            resolved_path.shown()
                        ));
                        ctx.bot.logs.push_script(format!(
                            "Skipped step {}: the bot it starts could not be read: {e}",
                            ctx.idx + 1
                        ));
                        None
                    }
                }
            } else {
                ctx.bot.logs.push_debug(format!(
                    "[Bot] LoadBot file not found: `{}` ({})",
                    file_name.trim(),
                    file_path.trim()
                ));
                let wanted = if file_name.trim().is_empty() { &file_path } else { &file_name };
                let wanted = wanted.rsplit(['/', '\\']).next().unwrap_or_default().trim();
                // The name comes from the script, so the game chat gets it as plain text only.
                let wanted: String =
                    wanted.chars().filter(|c| plain_char(*c)).take(80).collect();
                let why = format!(
                    "Skipped step {}: it starts another bot, \"{wanted}\", which is not in your Bots folder. Download it first: open Farm, press Search all, then Download the script library or Get new scripts.",
                    ctx.idx + 1
                );
                let _ = ctx.flash.call_game_function(
                    "chatF.pushMsg",
                    &["warning", why.as_str(), "SERVER", "", "", "0"].map(FlashArg::from),
                );
                ctx.bot.logs.push_script(why);
                None
            };

            if ctx.call_stack.len() >= crate::script_library::gate::MAX_RUN_DEPTH
                && let Some((display_name, ..)) = &loaded
            {
                let why = format!(
                    "Step {} starts \"{display_name}\", but scripts are already nested {} deep. Stopped so it cannot grow without end.",
                    ctx.idx + 1,
                    ctx.call_stack.len()
                );
                return refuse_child(ctx, why);
            }
            if !ctx.is_running() {
                return ctx.idx;
            }
            if let Some((display_name, raw, new_dir, path)) = loaded {
                match BotConfig::from_gbot_json(&raw) {
                    Ok(new_cfg) if !new_cfg.commands.is_empty() => {
                        let caller_name = ctx.bot.runner.loaded_name();
                        let next_cfg = merge_sub_bot_config(
                            ctx.config,
                            new_cfg,
                            *pass_drop_list,
                            *pass_skill_preset,
                        );
                        // The approval gate: the exact text about to run is what gets checked.
                        let child = match child_grant(ctx, &display_name, &raw, &path, next_cfg.auto_relogin) {
                            Ok(child) => child,
                            Err(ChildRefused::Wait) => {
                                ctx.sleep(100);
                                return ctx.idx;
                            }
                            Err(ChildRefused::No(why)) => return refuse_child(ctx, why),
                        };
                        let caller = ctx.grant.as_deref_mut().map(|g| std::mem::replace(g, child.clone()));
                        if !(*pass_skill_preset && !ctx.config.skills.is_empty()) {
                            ctx.active_skill_set.clear();
                        }
                        ctx.call_stack.push(BotCallFrame {
                            name: caller_name,
                            config: ctx.config.clone(),
                            resume_idx: ctx.idx + 1,
                            bot_dir: ctx.current_bot_dir.clone(),
                            grant: caller,
                        });
                        *ctx.config = next_cfg;
                        *ctx.current_bot_dir = new_dir;
                        *ctx.skill_cursor = 0;
                        ctx.bot
                            .runner
                            .sync_active_sub_bot(display_name.clone(), ctx.config.clone(), Some(child), true, ctx.running);
                        ctx.bot.options.sync_from_bot_config(ctx.config);
                        if !ctx.config.quests.is_empty() {
                            crate::commands::quest::accept_all_quests_first(
                                ctx.bot,
                                ctx.flash,
                                ctx.running,
                                &ctx.config.quests,
                            );
                        }
                        ctx.bot.logs.push_debug(format!(
                            "[Bot] Loaded sub-bot `{display_name}` (stack depth {})",
                            ctx.call_stack.len()
                        ));
                        return 0;
                    }
                    Ok(_) => {
                        ctx.bot.logs.push_debug(format!(
                            "[Bot] LoadBot skipped empty bot `{display_name}`"
                        ));
                    }
                    Err(e) => {
                        ctx.bot.logs.push_debug(format!(
                            "[Bot] LoadBot parse error (`{display_name}`): {e}"
                        ));
                        ctx.bot.logs.push_script(format!(
                            "Skipped step {}: BeastQuest cannot read \"{display_name}\": {e}",
                            ctx.idx + 1
                        ));
                    }
                }
            }
        }
        BotCommand::Return => {
            if let Some(frame) = pop_return_frame(ctx.call_stack) {
                let resume_idx = frame.resume_idx.min(frame.config.commands.len());
                let restored_name = frame.name.clone();
                *ctx.config = frame.config;
                *ctx.current_bot_dir = frame.bot_dir;
                // The loaded script's rights end here, and the caller goes on with its own.
                if let (Some(now), Some(caller)) = (ctx.grant.as_deref_mut(), &frame.grant) {
                    let child = std::mem::replace(now, caller.clone());
                    end_permit(&child);
                }
                ctx.active_skill_set.clear();
                *ctx.skill_cursor = 0;
                ctx.bot
                    .runner
                    .sync_active_sub_bot(
                        restored_name.clone(),
                        ctx.config.clone(),
                        frame.grant,
                        !ctx.call_stack.is_empty(),
                        ctx.running,
                    );
                ctx.bot.options.sync_from_bot_config(ctx.config);
                if !ctx.config.quests.is_empty() {
                    crate::commands::quest::accept_all_quests_first(
                        ctx.bot,
                        ctx.flash,
                        ctx.running,
                        &ctx.config.quests,
                    );
                }
                ctx.bot.logs.push_debug(format!(
                    "[Bot] Returned to `{restored_name}` at index {resume_idx} (stack depth {})",
                    ctx.call_stack.len()
                ));
                return resume_idx;
            } else {
                ctx.bot
                    .logs
                    .push_debug("[Bot] Return ignored (no parent bot on call stack)");
            }
        }
        BotCommand::SpecialHandler { zone, mode } => {
            let resolved = ctx.resolve(zone);
            if !resolved.trim().is_empty() {
                ctx.bot.special_handler.set_from_script(&resolved, *mode);
            }
        }
        BotCommand::Packet {
            packet,
            to_client,
            spam_times,
            delay_ms,
        } => {
            let count = (*spam_times).max(1);
            for i in 0..count {
                ctx.bot.pace.wait(ctx.running);
                if !ctx.is_running() {
                    break;
                }
                let resolved = resolve_packet_text(ctx.bot, ctx.vars, packet);
                if let Err(e) = send_packet(ctx, &resolved, *to_client) {
                    ctx.bot.logs.push_debug(format!("[Packet Cmd] {e}"));
                    ctx.bot.logs.push_script(format!("Could not send the packet: {e}"));
                    break;
                }
                if !*to_client {
                    ctx.bot.pace.raw_packet_sent(&resolved, *delay_ms);
                }
                if i + 1 < count && *delay_ms > 0 {
                    ctx.sleep(*delay_ms);
                }
            }
        }
        BotCommand::Unknown { .. } => {
            if let Some(step) = prepare_imported(ctx.bot, ctx.vars, cmd) {
                return execute_imported(ctx, step);
            }
            let type_name = cmd.unsupported_type().unwrap_or_default();
            if let Some(what) = crate::script_library::risk::skipped_on_purpose(type_name) {
                ctx.bot.logs.push_script(format!(
                    "Skipped step {} on purpose: {type_name} only {what}. The rest of the script runs as written.",
                    ctx.idx + 1
                ));
                return ctx.idx + 1;
            }
            let why = crate::script_library::risk::cannot_run_because(type_name)
                .map(|w| format!(" It {w}."))
                .unwrap_or_default();
            ctx.bot.logs.push_script(format!(
                "Skipped step {}: BeastQuest cannot run {type_name}.{why}",
                ctx.idx + 1
            ));
            ctx.bot
                .logs
                .push_debug(format!("[Bot] Skipping unsupported command: {type_name}"));
        }
        _ => {}
    }
    ctx.idx + 1
}

/// Resolves Grimlite-Li `CmdLog` tokens (`{USERNAME}`, `{MAP}`, `{GOLD}`, `{LEVEL}`, `{CELL}`,
/// `{PAD}`, `{HEALTH}`, `{MANA}`, `{TIME}`, `{TIME: 12}`, `{TIME: 24}`, `{ITEM: ...}`, `{ITEM MAX: ...}`, `{INT VALUE: ...}`).
fn format_log_text(ctx: &CommandContext<'_>, raw: &str) -> String {
    let snap = ctx.bot.player_snapshot();
    let room_id = ctx.bot.state.room_id().to_string();
    let now = chrono::Local::now();

    let mut out = ctx.resolve(raw);
    out = out
        .replace("{USERNAME}", &snap.username)
        .replace("{MAP}", &snap.map)
        .replace("{ROOM_ID}", &room_id)
        .replace("{ROOM_NUM}", &room_id)
        .replace("{GOLD}", &snap.gold.to_string())
        .replace("{LEVEL}", &snap.level.to_string())
        .replace("{CELL}", &snap.cell)
        .replace("{PAD}", &snap.pad)
        .replace("{HEALTH}", &snap.hp.to_string())
        .replace("{MANA}", &snap.mp.to_string())
        .replace("{TIME: 12}", &now.format("%I:%M:%S %p").to_string())
        .replace("{TIME: 24}", &now.format("%H:%M:%S").to_string())
        .replace("{TIME}", &now.format("%H:%M:%S").to_string());

    // Replace parameterized tokens: {ITEM: name}, {ITEM MAX: name}, {INT VALUE: key}
    out = replace_param_token(&out, "{ITEM:", |name| {
        ctx.bot
            .state
            .inventory_list()
            .into_iter()
            .find(|it| it.name.eq_ignore_ascii_case(name))
            .map(|it| it.qty)
            .unwrap_or(0)
            .to_string()
    });
    out = replace_param_token(&out, "{ITEM MAX:", |name| {
        ctx.flash
            .call_json::<Vec<serde_json::Value>>("getGameObject", &[FlashArg::from("world.myAvatar.items")])
            .ok()
            .and_then(|items| {
                items.into_iter().find_map(|it| {
                    let sname = it.get("sName").and_then(|v| v.as_str())?;
                    if sname.eq_ignore_ascii_case(name) {
                        it.get("iStk").and_then(|v| v.as_i64())
                    } else {
                        None
                    }
                })
            })
            .unwrap_or(0)
            .to_string()
    });
    out = replace_param_token(&out, "{INT VALUE:", |key| {
        ctx.vars.ints.get(key).copied().unwrap_or(0).to_string()
    });

    out
}

fn replace_param_token(input: &str, prefix: &str, lookup: impl Fn(&str) -> String) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    let prefix_upper = prefix.to_ascii_uppercase();
    while let Some(pos) = rest.to_ascii_uppercase().find(&prefix_upper) {
        result.push_str(&rest[..pos]);
        let after = &rest[pos + prefix.len()..];
        if let Some(end) = after.find('}') {
            let arg = after[..end].trim();
            result.push_str(&lookup(arg));
            rest = &after[end + 1..];
        } else {
            result.push_str(&rest[pos..]);
            return result;
        }
    }
    result.push_str(rest);
    result
}

const ALERT_BEEP_WAV: &[u8] = include_bytes!("../../assets/beep.wav");

/// Plays the embedded `beep.wav` alert sound cross-platform (macOS, Windows, Linux, Android)
/// via `cpal`, falling back to terminal bell `\x07` if no audio output device is available.
fn play_alert_sound() {
    crate::clock::Builder::new()
        .name("grimlite-beep".into())
        .spawn(|| {
            if !play_wav_cpal(ALERT_BEEP_WAV) {
                print!("\x07");
            }
        })
        .ok();
}

fn parse_pcm16_mono_wav(bytes: &[u8]) -> Option<(u32, Vec<f32>)> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let sample_rate = u32::from_le_bytes(bytes[24..28].try_into().ok()?);
    let bits_per_sample = u16::from_le_bytes(bytes[34..36].try_into().ok()?);
    if sample_rate == 0 || bits_per_sample != 16 {
        return None;
    }
    let samples = bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
        .collect();
    Some((sample_rate, samples))
}

fn play_wav_cpal(wav_bytes: &[u8]) -> bool {
    use cpal::SampleFormat;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let Some((src_rate, samples)) = parse_pcm16_mono_wav(wav_bytes) else {
        return false;
    };
    if samples.is_empty() {
        return false;
    }

    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        return false;
    };
    let Ok(supported) = device.default_output_config() else {
        return false;
    };

    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let dst_rate = config.sample_rate.0.max(1);
    let channels = config.channels as usize;
    let total_dst_frames = ((samples.len() as u64 * dst_rate as u64) / src_rate as u64) as usize;
    if total_dst_frames == 0 || channels == 0 {
        return false;
    }

    let cursor = Arc::new(AtomicUsize::new(0));
    let samples = Arc::new(samples);

    let sample_at = move |samples: &[f32], frame: usize| -> f32 {
        if frame >= total_dst_frames {
            return 0.0;
        }
        let src_pos = (frame as f64 * src_rate as f64) / dst_rate as f64;
        let idx = src_pos as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = samples.get(idx).copied().unwrap_or(0.0);
        let s1 = samples.get(idx + 1).copied().unwrap_or(s0);
        s0 + (s1 - s0) * frac
    };

    let stream = match sample_format {
        SampleFormat::F32 => {
            let cur = Arc::clone(&cursor);
            let samp = Arc::clone(&samples);
            device.build_output_stream(
                &config,
                move |out: &mut [f32], _| {
                    let start = cur.fetch_add(out.len() / channels, Ordering::Relaxed);
                    for (f, frame) in out.chunks_mut(channels).enumerate() {
                        let v = sample_at(&samp, start + f);
                        frame.fill(v);
                    }
                },
                |_| {},
                None,
            )
        }
        SampleFormat::I16 => {
            let cur = Arc::clone(&cursor);
            let samp = Arc::clone(&samples);
            device.build_output_stream(
                &config,
                move |out: &mut [i16], _| {
                    let start = cur.fetch_add(out.len() / channels, Ordering::Relaxed);
                    for (f, frame) in out.chunks_mut(channels).enumerate() {
                        let v = (sample_at(&samp, start + f).clamp(-1.0, 1.0) * 32767.0) as i16;
                        frame.fill(v);
                    }
                },
                |_| {},
                None,
            )
        }
        SampleFormat::U16 => {
            let cur = Arc::clone(&cursor);
            let samp = Arc::clone(&samples);
            device.build_output_stream(
                &config,
                move |out: &mut [u16], _| {
                    let start = cur.fetch_add(out.len() / channels, Ordering::Relaxed);
                    for (f, frame) in out.chunks_mut(channels).enumerate() {
                        let v = ((sample_at(&samp, start + f).clamp(-1.0, 1.0) * 0.5 + 0.5)
                            * 65535.0) as u16;
                        frame.fill(v);
                    }
                },
                |_| {},
                None,
            )
        }
        _ => return false,
    };

    let Ok(stream) = stream else {
        return false;
    };
    if stream.play().is_err() {
        return false;
    }

    let duration_ms = ((samples.len() as u64 * 1000) / src_rate as u64).max(50) + 40;
    crate::clock::sleep(std::time::Duration::from_millis(duration_ms));
    true
}

/// Resolve once so the trade gate inspects exactly the text the sender uses.
pub(crate) fn prepare_imported(
    bot: &crate::Bot,
    vars: &crate::runner::BotVars,
    cmd: &BotCommand,
) -> Option<ImportedCommand> {
    let mut step = cmd.imported()?;
    match &mut step {
        ImportedCommand::Packet2 { packet, .. } => {
            let resolved = resolve_packet_text(bot, vars, packet);
            *packet = randomize_room_numbers(&resolved, || {
                use std::hash::{BuildHasher, RandomState};
                RandomState::new().hash_one(()) as u32
            });
        }
        ImportedCommand::PacketSpam { packet, .. } => {
            *packet = resolve_packet_text(bot, vars, packet);
        }
        _ => {}
    }
    Some(step)
}

pub(crate) fn execute_imported(ctx: &mut CommandContext<'_>, step: ImportedCommand) -> usize {
    use super::item;
    match step {
        ImportedCommand::Load2 { shop_id } => {
            if let Some(shop_id) = item::resolved_shop_id(ctx, &shop_id) {
                return item::execute(ctx, &BotCommand::LoadShop { shop_id });
            }
        }
        ImportedCommand::Buy2 { shop_id, item_name, qty, by_id, item_id, shop_item_id } => {
            if let Some(shop_id) = item::resolved_shop_id(ctx, &shop_id) {
                return item::execute(ctx, &BotCommand::Buy {
                    shop_id, item_name, qty, by_id, item_id, shop_item_id,
                });
            }
        }
        ImportedCommand::BankSwap { bank_item, inventory_item } => {
            item::bank_swap(ctx, ctx.resolve(&bank_item).trim(), ctx.resolve(&inventory_item).trim());
        }
        ImportedCommand::TargetAuraIsActive { aura } => {
            if !super::statements::target_has_aura(ctx, &aura) {
                return ctx.idx + 2;
            }
        }
        ImportedCommand::LoadMapSwf { name } => load_map_swf(ctx, &name),
        ImportedCommand::NoOp { .. } => {}
        ImportedCommand::Packet2 { packet, to_client, delay_ms } => {
            match send_packet(ctx, &packet, to_client) {
                Ok(()) if !to_client => ctx.bot.pace.raw_packet_sent(&packet, delay_ms),
                Ok(()) => {}
                Err(e) => ctx.bot.logs.push_script(format!("Could not send the packet: {e}")),
            }
            ctx.sleep(delay_ms);
        }
        ImportedCommand::PacketSpam { mode, packet, delay_ms } => {
            ctx.vars.packet_spam.update(ctx.bot, mode, packet, delay_ms);
        }
    }
    ctx.idx + 1
}

fn send_packet(ctx: &CommandContext<'_>, packet: &str, client: bool) -> Result<(), String> {
    if client {
        ctx.bot.capture.send_to_client(packet)
    } else {
        ctx.bot.capture.send_to_server_and_refresh(packet)
    }
}

pub(crate) fn resolve_packet_text(bot: &crate::Bot, vars: &crate::runner::BotVars, raw: &str) -> String {
    let snap = bot.player_snapshot();
    let room_id = bot.state.room_id().to_string();
    let number = bot.state.room_number();
    let mut text = vars.resolve(raw, &snap.username)
        .replace("{ROOM_ID}", &room_id)
        .replace("{ROOM_NUMBER}", if number.is_empty() { &room_id } else { &number })
        .replace("PLAYERNAME", &snap.username)
        .replace("{GETMAP}", &snap.map);
    while text.contains("--") {
        text = text.replace("--", "-");
    }
    text
}

/// Replace each `1e<digits>` in Packet2, including those inside map names.
pub(crate) fn randomize_room_numbers(text: &str, mut rng: impl FnMut() -> u32) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'1' && bytes.get(i + 1) == Some(&b'e') {
            let mut end = i + 2;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > i + 2 {
                out.push_str(&(1001 + rng() % 98_999).to_string());
                i = end;
                continue;
            }
        }
        let Some(ch) = text[i..].chars().next() else { break };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Only relative `.swf` map paths under the game's maps folder are allowed.
fn is_safe_map_swf(path: &str) -> bool {
    if path.is_empty()
        || path.contains("://")
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.contains("..")
    {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    if !lower.ends_with(".swf") || lower.len() <= 4 {
        return false;
    }
    path.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b'.'))
}

/// Loads a map file by path (`CmdLoadMap` and `CmdLoadMapSwf`).
fn load_map_swf(ctx: &CommandContext<'_>, raw: &str) {
    let file = ctx.resolve(raw);
    let trimmed = file.trim();
    if is_safe_map_swf(trimmed) {
        let _ = ctx
            .flash
            .call_game_function("world.loadMap", &[FlashArg::from(trimmed)]);
        ctx.sleep(1000);
    } else if !trimmed.is_empty() {
        ctx.bot
            .logs
            .push_script(format!("Refused unsafe map path: {trimmed}"));
    }
}

/// Merges inherited drops & optional skill preset from caller config into loaded sub-bot config,
/// matching Grimlite-Li `CmdLoadBot.Execute`.
fn merge_sub_bot_config(
    caller: &BotConfig,
    mut sub: BotConfig,
    pass_drop_list: bool,
    pass_skill_preset: bool,
) -> BotConfig {
    if pass_skill_preset && !caller.skills.is_empty() {
        sub.skills = caller.skills.clone();
    }
    if pass_drop_list {
        for drop in &caller.drops {
            if !sub.drops.iter().any(|d| d.eq_ignore_ascii_case(drop)) {
                sub.drops.push(drop.clone());
            }
        }
    }
    sub
}

fn pop_return_frame(call_stack: &mut Vec<BotCallFrame>) -> Option<BotCallFrame> {
    while let Some(frame) = call_stack.pop() {
        if !frame.config.commands.is_empty() {
            return Some(frame);
        }
        if let Some(grant) = &frame.grant {
            end_permit(grant);
        }
    }
    None
}

/// Stops the run at a step whose script may not start, saying why.
fn refuse_child(ctx: &CommandContext, why: String) -> usize {
    ctx.bot.logs.push_script(format!("Stopped: {why}"));
    ctx.bot.logs.push_debug(format!("[Bot] Stopped: {why}"));
    ctx.bot.publish_progress(&ctx.bot.progress.fail(why));
    ctx.running.store(false, Ordering::Release);
    ctx.idx
}

/// Why a script did not get rights of its own.
enum ChildRefused {
    /// No character is logged in right now: the step is done again once there is one.
    Wait,
    No(String),
}

/// The rights of a script this step starts: checked against the owner's approvals now, never more
/// than the script that starts it still has, and part of the same run.
fn child_grant(
    ctx: &CommandContext,
    name: &str,
    raw: &str,
    path: &std::path::Path,
    relogin: bool,
) -> Result<Arc<RunGrant>, ChildRefused> {
    let step = ctx.idx + 1;
    let not_approved = || {
        if !ctx.grant.as_deref().map_or_else(gate::asks, |g| g.asked()) {
            return ChildRefused::No(format!("Step {step} starts \"{name}\", but this run may no longer start scripts. Press Run again."));
        }
        ChildRefused::No(format!(
            "Step {step} starts \"{name}\", which is not part of what you approved (it changed, or was not there when you approved). Approve the script again in Farm."
        ))
    };
    let denied = |d: Denied| match d {
        Denied::NoAccount => ChildRefused::Wait,
        other => ChildRefused::No(other.to_string()),
    };
    let Some((parent, permit)) = ctx.grant.as_deref().and_then(|g| Some((g, g.permit()?))) else {
        return Err(not_approved());
    };
    let account = ctx.bot.state.username_lower();
    permit.alive(&account).map_err(denied)?;
    let child = parent
        .check_child(raw, path, name, &account, &ctx.bot.scripts_state_path())
        .map_err(|refusal| match refusal {
            Refusal::Unverifiable(why) => ChildRefused::No(format!("Step {step} starts \"{name}\". {why}")),
            Refusal::Blocked(why) if !parent.asked() => {
                ChildRefused::No(format!("Step {step} starts \"{name}\", which was not started. {why}"))
            }
            _ => not_approved(),
        })?;
    // The owner may always turn relogin on. An AI's run has it only while the script asks for it.
    let login = matches!(permit.by(), IssuedBy::Owner) || relogin;
    let extra = if login { Rights::of(&[Right::Login]) } else { Rights::NONE };
    child.start(permit.run_id(), &account, permit.by(), extra).map_err(denied)
}

/// False for controls, markup characters, and characters that are invisible or change the
/// direction text is shown in.
fn plain_char(c: char) -> bool {
    !c.is_control()
        && !"<>&$".contains(c)
        && !matches!(c,
            '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gbot::SkillEntry;

    #[test]
    fn merge_sub_bot_preserves_drops_and_optional_skills() {
        let caller = BotConfig {
            drops: vec!["Treasure Potion".into(), "Gold Voucher".into()],
            skills: vec![SkillEntry {
                text: "1".into(),
                index: "1".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let sub = BotConfig {
            drops: vec!["gold voucher".into(), "Unidentified 13".into()],
            skills: vec![SkillEntry {
                text: "2".into(),
                index: "2".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let merged_keep_drops = merge_sub_bot_config(&caller, sub.clone(), true, false);
        assert_eq!(merged_keep_drops.drops.len(), 3);
        assert_eq!(merged_keep_drops.skills[0].index, "2");

        let merged_pass_skills = merge_sub_bot_config(&caller, sub, false, true);
        assert_eq!(merged_pass_skills.drops.len(), 2);
        assert_eq!(merged_pass_skills.skills[0].index, "1");
    }

    #[test]
    fn pops_non_empty_return_frame() {
        let mut stack = vec![
            BotCallFrame {
                name: "parent.gbot".into(),
                config: BotConfig {
                    commands: vec![BotCommand::Return],
                    ..Default::default()
                },
                resume_idx: 3,
                bot_dir: None,
                grant: None,
            },
            BotCallFrame {
                name: "empty.gbot".into(),
                config: BotConfig::default(),
                resume_idx: 1,
                bot_dir: None,
                grant: None,
            },
        ];
        let popped = pop_return_frame(&mut stack).expect("pop valid parent");
        assert_eq!(popped.name, "parent.gbot");
        assert_eq!(popped.resume_idx, 3);
        assert!(stack.is_empty());
    }
}
