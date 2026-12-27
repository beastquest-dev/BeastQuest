//! Map navigation commands: Join, MoveToCell, Walk, SetSpawn, Yulgar
//! (aligned with Grimlite-Li `CmdJoin`, `CmdMoveToCell`, `CmdWalk`, `CmdSetSpawn`, `CmdYulgar`).

use super::CommandContext;
use crate::engine::movement;
use crate::engine::pace::ms;
use crate::gbot::BotCommand;
use crate::engine::runner::FIRST_PRIVATE_ROOM;
use crate::host::FlashArg;

pub fn execute(ctx: &mut CommandContext<'_>, cmd: &BotCommand) -> usize {
    match cmd {
        BotCommand::Join { map, cell, pad } => {
            enter_private_room(ctx, &ctx.resolve(map), cell, pad);
            ensure_in_map_and_cell(ctx, map, cell, pad);
        }
        BotCommand::JoinRoom { map, room, cell, pad } => {
            let base = ctx.resolve(map);
            let asked = ctx.resolve(room);
            let random = asked.trim() == "1e99";
            let room = room_for_join(&asked);
            let target = match room {
                Some(r) if !base.contains('-') => format!("{}-{r}", base.trim()),
                _ => base,
            };
            let cell = if cell.trim().is_empty() { "Enter".to_string() } else { cell.clone() };
            let pad = if pad.trim().is_empty() { "Spawn".to_string() } else { pad.clone() };
            if !random {
                enter_private_room(ctx, &target, &cell, &pad);
            }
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

/// A hunt's hop to the room its monster is in. The hunt picked the room, not the script, so nobody
/// knows whether `pad` is there. Without it the game puts the player at the middle of the stage,
/// often off the walkable area, where a class that fights up close never reaches its target. So
/// a missing pad is swapped for one the room has.
pub fn hunt_to_cell(ctx: &CommandContext<'_>, cell: &str, pad: &str) -> movement::JumpResult {
    let opts = movement::JumpOpts {
        gap_ms: ms::CELL_JUMP,
        auto_correct: true,
        ..movement::JumpOpts::default()
    };
    movement::jump_while(ctx.bot, cell, pad, &opts, &|| ctx.is_running())
}

/// The private room a step names (`map-71234`), when the character is on that map in another
/// room. Public rooms (under 1000) and random ones never count: the game fills the first as it
/// likes, and a loop would hop between the second forever.
fn other_private_room(map: &str, here: &str, room_here: &str) -> Option<u32> {
    let (base, room) = map.trim().split_once('-')?;
    let room: u32 = room.trim().parse().ok().filter(|n| *n >= FIRST_PRIVATE_ROOM)?;
    (base.trim().eq_ignore_ascii_case(here) && room_here.parse() != Ok(room)).then_some(room)
}

/// Moves to the private room a join step names. One try: if the game refuses (a full room), the
/// step goes on in the room the character is in, and the log says so.
fn enter_private_room(ctx: &CommandContext<'_>, map: &str, cell: &str, pad: &str) {
    let here = ctx.bot.player_snapshot().map;
    let Some(room) = other_private_room(map, &here, &ctx.bot.state.room_number()) else { return };
    ctx.exit_combat_to_entrance(1500);
    if !ctx.is_running() {
        return;
    }
    let (cell, pad) = (ctx.resolve(cell), ctx.resolve(pad));
    let _ = ctx.flash.call_bool(
        "joinMap",
        &[FlashArg::from(map.trim()), FlashArg::from(cell.as_str()), FlashArg::from(pad.as_str())],
    );
    let there = ctx.wait_until(5000, 200, || ctx.bot.state.room_number().parse() == Ok(room));
    if there {
        ctx.wait_until(40_000, 250, || !ctx.flash.call_bool("isMapLoading", &[]).unwrap_or(false));
        ctx.bot.pace.map_settling();
    } else if ctx.is_running() {
        ctx.bot.logs.push_script(format!("Did not get into room {room} of {here}. Going on in this room."));
    }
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

    ctx.exit_combat_to_entrance(1500);
    join_map_wait(ctx, &m, &c, &p, 3);

    if !c.is_empty() && !ctx.bot.player_snapshot().cell.eq_ignore_ascii_case(&c) {
        move_to_cell_loop(ctx, &c, &p);
    }
    let _ = ctx.flash.call_bool("setSpawnPoint", &[]);
}

/// The tries left for one trip. The game refuses a trip during a fight without a word, so a try
/// made in one does not count, up to a limit of its own.
struct Tries {
    left: usize,
    fights: usize,
}

impl Tries {
    const IN_FIGHTS: usize = 4;

    fn new(left: usize) -> Self {
        Self { left: left.max(1), fights: Self::IN_FIGHTS }
    }

    /// Takes one try, or says that none is left.
    fn take(&mut self, fighting: bool) -> bool {
        let pot = if fighting && self.left > 0 && self.fights > 0 { &mut self.fights } else { &mut self.left };
        let had = *pot > 0;
        *pot = pot.saturating_sub(1);
        had
    }
}

fn join_map_wait(ctx: &CommandContext<'_>, map: &str, cell: &str, pad: &str, tries: usize) {
    let base_map = map.split('-').next().unwrap_or(map);
    let mut failed = false;
    let mut tries = Tries::new(tries);
    while tries.take(ctx.is_in_combat()) {
        if failed {
            ctx.sleep(ms::MAP_FAILED);
            ctx.exit_combat_to_entrance(0);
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

#[cfg(test)]
mod tests {
    use super::{Tries, other_private_room};

    /// Live, 20261226: a bot set to room 71234 fought in public room 3, because it was already on
    /// that map.
    #[test]
    fn a_named_private_room_is_another_place_on_the_same_map() {
        assert_eq!(other_private_room("escherion-71234", "Escherion", "3"), Some(71234));
        assert_eq!(other_private_room("escherion-71234", "escherion", ""), Some(71234));
        for (map, here, room) in [
            ("escherion-71234", "escherion", "71234"),
            ("escherion-71234", "battleon", "3"),
            ("escherion", "escherion", "3"),
            ("escherion-5", "escherion", "3"),
            ("escherion-1e99", "escherion", "3"),
        ] {
            assert_eq!(other_private_room(map, here, room), None, "{map} from {here}-{room}");
        }
    }

    /// Live, 20261224: a monster kept hitting after the last turn-in. Three trips were refused in
    /// 17 seconds, and the script then stood still for 40 although the fight was over.
    #[test]
    fn a_try_made_in_a_fight_does_not_use_up_the_others() {
        let mut tries = Tries::new(3);
        assert!((0..Tries::IN_FIGHTS).all(|_| tries.take(true)));
        assert!((0..3).all(|_| tries.take(false)));
        assert!(!tries.take(false) && !tries.take(true));

        // A fight that never ends still ends the trip.
        let mut tries = Tries::new(3);
        assert_eq!((0..50).filter(|_| tries.take(true)).count(), 3 + Tries::IN_FIGHTS);
    }
}
