//! Map navigation commands: Join, MoveToCell, Walk, SetSpawn, Yulgar
//! (aligned with Grimlite-Li `CmdJoin`, `CmdMoveToCell`, `CmdWalk`, `CmdSetSpawn`, `CmdYulgar`).

use super::CommandContext;
use crate::engine::movement;
use crate::engine::pace::ms;
use crate::gbot::BotCommand;
use crate::host::FlashArg;

pub fn execute(ctx: &mut CommandContext<'_>, cmd: &BotCommand) -> usize {
    match cmd {
        BotCommand::Join { map, cell, pad } => {
            ensure_in_map_and_cell(ctx, map, cell, pad);
        }
        BotCommand::JoinRoom { map, room, cell, pad } => {
            let base = ctx.resolve(map);
            let room = room_for_join(&ctx.resolve(room));
            let target = match room {
                Some(r) if !base.contains('-') => format!("{}-{r}", base.trim()),
                _ => base,
            };
            let cell = if cell.trim().is_empty() { "Enter".to_string() } else { cell.clone() };
            let pad = if pad.trim().is_empty() { "Spawn".to_string() } else { pad.clone() };
            ensure_in_map_and_cell(ctx, &target, &cell, &pad);
        }
        BotCommand::MoveToCell { cell, pad } => {
            let c = ctx.resolve(cell);
            let p = ctx.resolve(pad);
            move_to_cell_loop(ctx, &c, &p);
        }
        BotCommand::Walk { x, y } => {
            let _ = ctx
                .flash
                .call_bool("walkTo", &[FlashArg::from(*x), FlashArg::from(*y)]);
            ctx.wait_until(5000, 150, || {
                match ctx.flash.call_json::<[i32; 2]>("getPosition", &[]) {
                    Ok(pos) => (pos[0] - *x).abs() <= 10 && (pos[1] - *y).abs() <= 10,
                    Err(_) => true,
                }
            });
        }
        BotCommand::SetSpawn => {
            let _ = ctx.flash.call_bool("setSpawnPoint", &[]);
        }
        _ => {}
    }
    ctx.idx + 1
}

/// The `.gbot` MoveToCell step and every engine jump: one [`movement::jump`] with its defaults
/// (no pad correction, as `.gbot` jumps always had; paced; newest wins). In the cell on that
/// pad already: nothing is sent.
/// In the cell on another pad: one pad move. Otherwise one jump message, then a wait of up to
/// [`movement::ARRIVE_TIMEOUT_MS`] for the cell; the step ends early when the run stops.
pub fn move_to_cell_loop(ctx: &CommandContext<'_>, cell: &str, pad: &str) -> movement::JumpResult {
    let opts = movement::JumpOpts { gap_ms: ms::CELL_JUMP, ..movement::JumpOpts::default() };
    movement::jump_while(ctx.bot, cell, pad, &opts, &|| ctx.is_running())
}

/// Shared SSOT helper matching Grimlite-Li `CmdJoin.cs`:
/// - Skips re-joining if already in target map (only moves cell if needed + sets spawn).
/// - Exits combat to `Blank, Spawn` before transferring maps.
/// - Waits for `Player.Map == base_map` (5s) and `!isMapLoading()` (40s), then moves cell & sets spawn.
pub fn ensure_in_map_and_cell(ctx: &CommandContext<'_>, map: &str, cell: &str, pad: &str) {
    let m = normalize_join_map(&ctx.resolve(map));
    let c = ctx.resolve(cell);
    let p = ctx.resolve(pad);
    let base_map = m.split('-').next().unwrap_or(&m);

    let snap = ctx.bot.player_snapshot();
    if snap.map.eq_ignore_ascii_case(base_map) {
        if !c.is_empty() && !snap.cell.eq_ignore_ascii_case(&c) {
            move_to_cell_loop(ctx, &c, &p);
        }
        let _ = ctx.flash.call_bool("setSpawnPoint", &[]);
        return;
    }

    ctx.exit_combat_to_blank(1500);
    join_map_wait(ctx, &m, &c, &p, 3);

    if !c.is_empty() && !ctx.bot.player_snapshot().cell.eq_ignore_ascii_case(&c) {
        move_to_cell_loop(ctx, &c, &p);
    }
    let _ = ctx.flash.call_bool("setSpawnPoint", &[]);
}

fn join_map_wait(ctx: &CommandContext<'_>, map: &str, cell: &str, pad: &str, tries: usize) {
    let base_map = map.split('-').next().unwrap_or(map);
    let mut failed = false;
    for attempt in 0..tries.max(1) {
        if attempt > 0 {
            ctx.sleep(ms::MAP_FAILED);
        }
        if !ctx.is_running() {
            break;
        }
        let _ = ctx.flash.call_bool(
            "joinMap",
            &[
                FlashArg::from(map),
                FlashArg::from(cell),
                FlashArg::from(pad),
            ],
        );
        let arrived = ctx.wait_until(5000, 200, || {
            ctx.bot.player_snapshot().map.eq_ignore_ascii_case(base_map)
        });
        ctx.wait_until(40_000, 250, || {
            !ctx.flash.call_bool("isMapLoading", &[]).unwrap_or(false)
        });
        failed = !arrived;
        if arrived {
            ctx.bot.pace.map_settling();
            break;
        }
    }
    if failed && ctx.is_running() {
        ctx.bot.logs.push_script(format!("Did not reach {base_map}: the game did not change map."));
    }
}

fn pseudo_rand_u32() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(42424)
}

/// Converts non-numeric private room suffixes (e.g. `spellcraft-a`) into random private room numbers.
pub fn normalize_join_map(map: &str) -> String {
    if let Some((name, room)) = map.split_once('-')
        && !room.is_empty()
        && room.parse::<u32>().is_err()
    {
        let room_num = 10000 + (pseudo_rand_u32() % 89999);
        return format!("{name}-{room_num}");
    }
    map.to_string()
}

/// The room part of a `CmdJoin2` step: `1e99` asks for a random room (1001 to 99999, like the
/// clients that write it), an empty field means none, a variable that was never set means none.
pub fn room_for_join(resolved: &str) -> Option<String> {
    let r = resolved.trim();
    if r.is_empty() || (r.starts_with('[') && r.ends_with(']')) {
        return None;
    }
    if r == "1e99" {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        return Some((1001 + nanos % 98_999).to_string());
    }
    Some(r.to_string())
}
