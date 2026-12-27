//! One jump function per tab: [`jump`] (blocking, for engine threads) and [`request`] (a press
//! from the window, coalesced on a worker thread). Today the `.gbot` MoveToCell step (with the
//! joins and hunt hops that reuse it), `map.jump` and [`world::correct_pad_after_jump`] go
//! through it. The top bar's smart jump shares its generation counter but still sends on its
//! own; it, the arrow keys and the hunt engine (with [`HuntPace`]) are wired by the packages
//! that own those files (RF-MOVE-WIRE, RF-KEYS, RF-HUNT).
//!
//! What it guarantees, per tab:
//!
//! - One pad rule, the merged one: with `auto_correct` (off unless asked, as `map.jump` has
//!   always had it, so `.gbot` jumps are unchanged), a pad the cell does not have is swapped
//!   for the one [`world::fallback_pad`] picks (Spawn, Center, Left, Right, Top, Bottom, Up,
//!   Down, then Spawn), once, after the player is in the cell (or before sending, when the
//!   player is already there and the cell's pads can be read).
//! - Newest wins: every jump takes a new generation number; an older jump stops at its next
//!   check (within [`SLICE_MS`] while it waits for its turn or the gap, [`POLL_MS`] while it
//!   waits for the cell, or when the game call it is in returns) and sends nothing more.
//! - One jump in flight, and pacing: jump messages leave at least `gap_ms` apart, never less
//!   than [`JUMP_GAP_FLOOR_MS`]. The community's one explicit ban warning is about cell hopping.
//! - Hunts (RF MV10, MV13): a hunt's jump leaves at least [`HUNT_GAP_FLOOR_MS`] after the
//!   tab's last jump message whatever delay it asks for, and hunts change cells at most
//!   [`HUNT_CELL_CHANGES_MAX`] times in any [`HUNT_WINDOW_MS`]; at the cap the jump sends
//!   nothing and answers how long to wait. The floors and the cap live here, so no caller
//!   that goes through this module can go under them.
//! - Presses within [`PRESS_COALESCE_MS`] of each other coalesce into one jump to the last.
//! - No client-only jump: every jump is the game's `moveToCell`, which tells the server. Skua's
//!   `clientOnly` moves the view without the server and no library script uses it (RF MV2).
//!
//! Time comes from a [`MoveClock`] so tests run on a clock they move themselves.

use crate::Bot;
use crate::engine::world;
use crate::flash::Flash;
use crate::host::FlashArg;
use parking_lot::{Mutex, MutexGuard, RwLock};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Least time between two jump messages from one tab. A caller may ask for more (a hunt asks
/// for its hunt delay), never less.
pub const JUMP_GAP_FLOOR_MS: u64 = 500;
/// Least time between a hunt's jump and this tab's last jump message, whatever hunt delay is
/// asked for (Skua's default hunt delay). A hunt may ask for more, never less (RF MV13).
pub const HUNT_GAP_FLOOR_MS: u64 = 1_000;
/// Most cell changes hunts make in one tab in any [`HUNT_WINDOW_MS`]. A design value, not
/// observed against the live game; the owner may lower it, never raise it (RF MV10).
pub const HUNT_CELL_CHANGES_MAX: u32 = 4;
/// The rolling window the hunt cap counts over.
pub const HUNT_WINDOW_MS: u64 = 60_000;
/// How long a jump waits for the player to show up in the new cell.
pub const ARRIVE_TIMEOUT_MS: u64 = 3_000;
/// How often the player's cell and the cell's pads are read while waiting.
pub const POLL_MS: u64 = 100;
/// Presses closer together than this collapse into one jump to the last one pressed.
pub const PRESS_COALESCE_MS: u64 = 250;
/// Longest single wait for a turn or the gap: a newer jump or a stop is noticed within this.
pub const SLICE_MS: u64 = 50;
/// After the player arrives, the cell's pads are read for at least this long before a jump
/// gives up correcting (the cell's art may still be drawing).
const PAD_READ_MIN_MS: u64 = 1_000;

/// Time as movement sees it.
pub trait MoveClock: Send + Sync {
    /// Milliseconds since some fixed start.
    fn now_ms(&self) -> u64;
    /// Waits about `ms` (never asked for more than [`SLICE_MS`] or [`POLL_MS`] at once).
    fn sleep_ms(&self, ms: u64);
}

struct SystemClock(Instant);

impl MoveClock for SystemClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(crate::clock::since(self.0).as_millis()).unwrap_or(u64::MAX)
    }

    fn sleep_ms(&self, ms: u64) {
        crate::clock::sleep(Duration::from_millis(ms));
    }
}

/// How one jump behaves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpOpts {
    /// After arriving, check the pad exists in the cell and move once to the fallback pad
    /// when it does not. Default off, the merged default of `map.jump`, so `.gbot` jumps
    /// are unchanged; a caller that wants correction asks for it.
    pub auto_correct: bool,
    /// Read pads even without correction when the caller needs a pad report.
    pub report_pad: bool,
    /// Make the cell and pad the respawn point after arriving (`setSpawnPoint`). Default off.
    pub set_spawn: bool,
    /// Least time since this tab's last jump message before this one leaves, raised to
    /// [`JUMP_GAP_FLOOR_MS`] when lower.
    pub gap_ms: u64,
    /// Set for a hunt's jump: its delay and its cell-change cap, with the engine's floor and
    /// cap applied whatever is asked. Default none (not a hunt).
    pub hunt: Option<HuntPace>,
}

impl Default for JumpOpts {
    fn default() -> Self {
        Self {
            auto_correct: false,
            report_pad: false,
            set_spawn: false,
            gap_ms: JUMP_GAP_FLOOR_MS,
            hunt: None,
        }
    }
}

impl JumpOpts {
    /// The least time this jump keeps after the tab's last jump message, the floors applied,
    /// and whether a floor or the hunt cap changed what the caller asked for.
    pub fn pace(&self) -> (u64, bool) {
        let mut clamped = self.gap_ms < JUMP_GAP_FLOOR_MS;
        let mut gap = self.gap_ms.max(JUMP_GAP_FLOOR_MS);
        if let Some(hunt) = self.hunt {
            let (kept, hunt_clamped) = hunt.clamped();
            clamped |= hunt_clamped;
            gap = gap.max(kept.delay_ms);
        }
        (gap, clamped)
    }
}

/// How a hunt paces its jumps (RF MV10, MV13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HuntPace {
    /// The hunt delay asked for: least time before a hunt jump leaves. Raised to
    /// [`HUNT_GAP_FLOOR_MS`] when lower.
    pub delay_ms: u64,
    /// Most hunt cell changes per [`HUNT_WINDOW_MS`] in this tab. Lowered to
    /// [`HUNT_CELL_CHANGES_MAX`] when higher; 0 means hunts never change cells.
    pub max_changes: u32,
}

impl Default for HuntPace {
    fn default() -> Self {
        Self { delay_ms: HUNT_GAP_FLOOR_MS, max_changes: HUNT_CELL_CHANGES_MAX }
    }
}

impl HuntPace {
    /// The pace the engine keeps (the floor and the cap applied), and whether that changed
    /// what was asked, so an answer can say the delay was clamped.
    pub fn clamped(self) -> (Self, bool) {
        let kept = Self {
            delay_ms: self.delay_ms.max(HUNT_GAP_FLOOR_MS),
            max_changes: self.max_changes.min(HUNT_CELL_CHANGES_MAX),
        };
        (kept, kept != self)
    }
}

/// How a jump ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JumpOutcome {
    /// The player is in the cell (and on the pad, or the fallback pad).
    Arrived,
    /// The player was already in the cell on that pad; nothing was sent.
    AlreadyThere,
    /// The cell did not show up within [`ARRIVE_TIMEOUT_MS`].
    NotArrived,
    /// A newer jump in this tab took over.
    Superseded,
    /// The caller stopped (a run ended, the tab closed).
    Stopped,
    /// No game is loaded in the tab.
    NoGame,
    /// No cell was named.
    NoCell,
    /// A hunt's cell change was refused: hunts in this tab already made the most cell changes
    /// the cap allows in the last [`HUNT_WINDOW_MS`]. Nothing was sent; the hunt waits in place
    /// ([`JumpResult::retry_in_ms`] says how long).
    HuntCapped,
}

/// What a jump did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpResult {
    pub outcome: JumpOutcome,
    /// The player's cell when the jump ended.
    pub cell: String,
    /// The pad the jump moved to: the one asked for, or the fallback when corrected.
    pub pad: String,
    /// The fallback pad, when the pad asked for is not in the cell.
    pub corrected: Option<&'static str>,
    /// Whether the requested pad was present before correction, if the pads were readable.
    pub pad_exists: Option<bool>,
    /// Jump messages sent (`moveToCell` calls), corrections included.
    pub sends: u32,
    /// The least time this jump kept after the tab's last jump message, the floors applied.
    pub gap_ms: u64,
    /// A floor or the hunt cap changed what the caller asked for (an answer says so).
    pub clamped: bool,
    /// For [`JumpOutcome::HuntCapped`]: how long until hunts may change cells again.
    pub retry_in_ms: Option<u64>,
}

impl JumpResult {
    /// The player is in the cell the jump named.
    pub fn arrived(&self) -> bool {
        matches!(self.outcome, JumpOutcome::Arrived | JumpOutcome::AlreadyThere)
    }
}

/// A press waiting for its turn on the worker (see [`request`]).
#[derive(Clone, Debug)]
struct Pending {
    cell: String,
    pad: String,
    opts: JumpOpts,
    at_ms: u64,
    generation: u64,
}

/// One tab's movement state. Lives on [`Bot`].
pub struct Movement {
    generation: AtomicU64,
    in_flight: Mutex<()>,
    last_send_ms: Mutex<Option<u64>>,
    clock: RwLock<Arc<dyn MoveClock>>,
    pending: Mutex<Option<Pending>>,
    worker: AtomicBool,
    /// When hunts in this tab sent a jump into another cell, oldest first, within the window.
    hunt_changes: Mutex<VecDeque<u64>>,
}

impl Default for Movement {
    fn default() -> Self {
        Self {
            generation: AtomicU64::new(0),
            in_flight: Mutex::new(()),
            last_send_ms: Mutex::new(None),
            clock: RwLock::new(Arc::new(SystemClock(crate::clock::now()))),
            pending: Mutex::new(None),
            worker: AtomicBool::new(false),
            hunt_changes: Mutex::new(VecDeque::new()),
        }
    }
}

impl Movement {
    /// Starts a new jump: every older one in this tab stops at its next check.
    pub fn begin(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Whether `generation` is still the newest jump.
    pub fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::Acquire) == generation
    }

    /// Replaces the clock (tests).
    pub fn set_clock(&self, clock: Arc<dyn MoveClock>) {
        *self.clock.write() = clock;
    }

    /// Whether a press is waiting or being carried out on the worker.
    pub fn is_busy(&self) -> bool {
        self.worker.load(Ordering::Acquire)
    }

    /// How long until a hunt in this tab may change cells again under `max_changes` per
    /// [`HUNT_WINDOW_MS`] (lowered to [`HUNT_CELL_CHANGES_MAX`]); 0 when it may now.
    pub fn hunt_wait_ms(&self, max_changes: u32) -> u64 {
        let now = self.now();
        let mut changes = self.hunt_changes.lock();
        while changes.front().is_some_and(|&t| now.saturating_sub(t) >= HUNT_WINDOW_MS) {
            changes.pop_front();
        }
        let max = max_changes.min(HUNT_CELL_CHANGES_MAX) as usize;
        if max == 0 {
            return HUNT_WINDOW_MS;
        }
        if changes.len() < max {
            return 0;
        }
        // One more fits once every change up to this one has left the window.
        let oldest_to_leave = changes[changes.len() - max];
        oldest_to_leave.saturating_add(HUNT_WINDOW_MS).saturating_sub(now).max(1)
    }

    fn clock(&self) -> Arc<dyn MoveClock> {
        self.clock.read().clone()
    }

    fn now(&self) -> u64 {
        self.clock().now_ms()
    }
}

/// Moves the player to `cell` and `pad` and waits until there, on the calling thread. For
/// engine threads (runs, `map.jump`, hunts); the window uses [`request`].
pub fn jump(bot: &Bot, cell: &str, pad: &str, opts: &JumpOpts) -> JumpResult {
    jump_while(bot, cell, pad, opts, &|| true)
}

/// [`jump`] that also ends when `keep_going` turns false (a stopped run).
pub fn jump_while(bot: &Bot, cell: &str, pad: &str, opts: &JumpOpts, keep_going: &dyn Fn() -> bool) -> JumpResult {
    let generation = bot.movement.begin();
    run(bot, cell, pad, opts, generation, keep_going)
}

/// A jump asked for from the window (arrow keys, the top bar, the pad list). Returns at once.
/// It takes over from any jump under way, waits until no newer press came for
/// [`PRESS_COALESCE_MS`], then jumps on a worker thread to the newest one.
pub fn request(bot: &Arc<Bot>, cell: &str, pad: &str, opts: JumpOpts) {
    let m = &bot.movement;
    let generation = m.begin();
    *m.pending.lock() = Some(Pending {
        cell: cell.to_string(),
        pad: pad.to_string(),
        opts,
        at_ms: m.now(),
        generation,
    });
    if m.worker.swap(true, Ordering::AcqRel) {
        return;
    }
    let bot = Arc::clone(bot);
    let spawned = crate::clock::Builder::new()
        .name("beastquest-jump".into())
        .spawn(move || press_worker(&bot));
    if spawned.is_err() {
        m.worker.store(false, Ordering::Release);
    }
}

/// Clears the worker flag when the worker thread unwinds, so the next press starts a new one.
/// The normal exit clears it under the pending lock instead (see [`press_worker`]).
struct ClearOnUnwind<'a>(&'a AtomicBool);

impl Drop for ClearOnUnwind<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(false, Ordering::Release);
        }
    }
}

fn press_worker(bot: &Bot) {
    let m = &bot.movement;
    // A panic must never leave the flag set: every later press would wait for a worker that
    // is gone. (Release builds abort on a panic; debug builds and tests unwind.)
    let _flag = ClearOnUnwind(&m.worker);
    loop {
        let next = {
            let mut slot = m.pending.lock();
            match slot.as_ref() {
                // Cleared under the lock: a press that lands after this spawns a new worker.
                None => {
                    m.worker.store(false, Ordering::Release);
                    return;
                }
                // A blocking jump started since this press; it wins.
                Some(p) if !m.is_current(p.generation) => {
                    *slot = None;
                    continue;
                }
                Some(p) => {
                    if m.now() >= p.at_ms.saturating_add(PRESS_COALESCE_MS) { slot.take() } else { None }
                }
            }
        };
        match next {
            Some(p) => {
                // A fault inside the game host ends this press only; the worker carries on.
                let jumped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run(bot, &p.cell, &p.pad, &p.opts, p.generation, &|| true)
                }));
                if jumped.is_err() {
                    tracing::warn!("[Movement] a jump from the window failed inside the game host; later jumps still run");
                }
            }
            None => {
                let now = m.now();
                let due = m.pending.lock().as_ref().map_or(now, |p| p.at_ms.saturating_add(PRESS_COALESCE_MS));
                if due > now {
                    m.clock().sleep_ms((due - now).min(SLICE_MS));
                }
            }
        }
    }
}

/// When a pad name is missing or `*`, the jump goes to Spawn (as the top bar always did).
fn normalize_pad(pad: &str) -> String {
    let p = pad.trim();
    if p.is_empty() || p == "*" { "Spawn".to_string() } else { p.to_string() }
}

/// What stops a jump early, checked between every two steps.
fn interrupted(bot: &Bot, generation: u64, keep_going: &dyn Fn() -> bool) -> Option<JumpOutcome> {
    if !bot.movement.is_current(generation) {
        Some(JumpOutcome::Superseded)
    } else if !keep_going() || bot.is_shut_down() {
        Some(JumpOutcome::Stopped)
    } else {
        None
    }
}

/// Waits for this tab's one jump in flight to end, then holds the turn until the guard drops.
/// The jump holding it was superseded by this one's `begin`, so it lets go at its next check
/// (one game call or one slice). While waiting, this jump gives up as soon as it is superseded
/// itself or stopped, like at every other step.
fn take_turn<'a>(bot: &'a Bot, generation: u64, keep_going: &dyn Fn() -> bool) -> Result<MutexGuard<'a, ()>, JumpOutcome> {
    loop {
        if let Some(why) = interrupted(bot, generation, keep_going) {
            return Err(why);
        }
        if let Some(turn) = bot.movement.in_flight.try_lock_for(Duration::from_millis(SLICE_MS)) {
            // A newer jump may have started while this one waited.
            return match interrupted(bot, generation, keep_going) {
                Some(why) => Err(why),
                None => Ok(turn),
            };
        }
    }
}

/// Waits until `gap_ms` (never under [`JUMP_GAP_FLOOR_MS`]) has passed since this tab's last
/// jump message. Callers pass [`JumpOpts::pace`].
fn wait_for_gap(bot: &Bot, gap_ms: u64, generation: u64, keep_going: &dyn Fn() -> bool) -> Option<JumpOutcome> {
    let m = &bot.movement;
    let gap = gap_ms.max(JUMP_GAP_FLOOR_MS);
    loop {
        if let Some(why) = interrupted(bot, generation, keep_going) {
            return Some(why);
        }
        let due = m.last_send_ms.lock().map_or(0, |t| t.saturating_add(gap));
        let now = m.now();
        if now >= due {
            return None;
        }
        m.clock().sleep_ms((due - now).min(SLICE_MS));
    }
}

/// Sends one jump message and notes when, for the gap. Returns that time.
fn send(bot: &Bot, flash: &Flash, cell: &str, pad: &str, out: &mut JumpResult) -> u64 {
    let _ = flash.call_bool("moveToCell", &[FlashArg::from(cell), FlashArg::from(pad)]);
    let at = bot.movement.now();
    *bot.movement.last_send_ms.lock() = Some(at);
    out.sends += 1;
    at
}

/// Polls `done` every [`POLL_MS`] until it holds (`Ok(true)`), `deadline_ms` passes
/// (`Ok(false)`) or the jump is interrupted.
fn poll_until(
    bot: &Bot,
    deadline_ms: u64,
    generation: u64,
    keep_going: &dyn Fn() -> bool,
    mut done: impl FnMut() -> bool,
) -> Result<bool, JumpOutcome> {
    let m = &bot.movement;
    loop {
        if let Some(why) = interrupted(bot, generation, keep_going) {
            return Err(why);
        }
        if done() {
            return Ok(true);
        }
        let now = m.now();
        if now >= deadline_ms {
            return Ok(false);
        }
        m.clock().sleep_ms((deadline_ms - now).min(POLL_MS));
    }
}

/// The pads of the cell the player is in, also kept in the state for the pad list.
fn read_pads(bot: &Bot, flash: &Flash, wanted: &str) -> (HashSet<String>, Option<bool>) {
    let (found, exists) = crate::query_cell_pads(flash, wanted);
    if !found.is_empty() {
        found.clone_into(&mut bot.state.available_pads.write());
    }
    (found, exists)
}

fn run(bot: &Bot, cell: &str, pad: &str, opts: &JumpOpts, generation: u64, keep_going: &dyn Fn() -> bool) -> JumpResult {
    let cell = cell.trim();
    let pad = normalize_pad(pad);
    let mut out = JumpResult {
        outcome: JumpOutcome::NoCell,
        cell: bot.read_player(|p| p.cell.clone()),
        pad: pad.clone(),
        corrected: None,
        pad_exists: None,
        sends: 0,
        gap_ms: 0,
        clamped: false,
        retry_in_ms: None,
    };
    let (gap, clamped) = opts.pace();
    (out.gap_ms, out.clamped) = (gap, clamped);
    let finish = |mut out: JumpResult, outcome: JumpOutcome| {
        out.outcome = outcome;
        out.cell = bot.read_player(|p| p.cell.clone());
        out
    };
    if cell.is_empty() {
        return finish(out, JumpOutcome::NoCell);
    }
    let Some(flash) = bot.flash() else {
        return finish(out, JumpOutcome::NoGame);
    };
    // One jump in flight: an older one notices it was superseded at its next check.
    let _turn = match take_turn(bot, generation, keep_going) {
        Ok(turn) => turn,
        Err(why) => return finish(out, why),
    };

    let (here_cell, here_pad) = bot.read_player(|p| (p.cell.clone(), p.pad.clone()));
    if here_cell.eq_ignore_ascii_case(cell) {
        // Already in the cell: its pads can be read now, so a missing pad is swapped before
        // anything is sent, and a jump to where the player stands sends nothing.
        let mut target = pad.clone();
        if opts.auto_correct || opts.report_pad {
            let (pads, exists) = read_pads(bot, &flash, &pad);
            out.pad_exists = exists;
            if opts.auto_correct
                && let Some(better) = world::corrected_pad(&pads, &pad)
            {
                target = better.to_string();
                out.corrected = Some(better);
            }
        }
        out.pad.clone_from(&target);
        // "Already there" only on a pad the state knows: an unknown pad (empty, as after a
        // join that named the cell only) could be any pad, so the jump is a pad move.
        if !here_pad.trim().is_empty() && here_pad.trim().eq_ignore_ascii_case(&target) {
            if opts.set_spawn {
                let _ = flash.call_bool("setSpawnPoint", &[]);
            }
            return finish(out, JumpOutcome::AlreadyThere);
        }
        if let Some(why) = wait_for_gap(bot, gap, generation, keep_going) {
            return finish(out, why);
        }
        send(bot, &flash, cell, &target, &mut out);
        if opts.set_spawn {
            let _ = flash.call_bool("setSpawnPoint", &[]);
        }
        return finish(out, JumpOutcome::Arrived);
    }

    // A hunt's change of cell counts against the hunt cap; at the cap nothing is sent and the
    // hunt waits in place. (A pad move in the cell above is not a change of cell.)
    if let Some(hunt) = opts.hunt {
        let wait = bot.movement.hunt_wait_ms(hunt.clamped().0.max_changes);
        if wait > 0 {
            out.retry_in_ms = Some(wait);
            return finish(out, JumpOutcome::HuntCapped);
        }
    }
    if let Some(why) = wait_for_gap(bot, gap, generation, keep_going) {
        return finish(out, why);
    }
    let sent_at = send(bot, &flash, cell, &pad, &mut out);
    if opts.hunt.is_some() {
        bot.movement.hunt_changes.lock().push_back(sent_at);
    }
    let in_cell = || bot.read_player(|p| p.cell.eq_ignore_ascii_case(cell));
    match poll_until(bot, sent_at.saturating_add(ARRIVE_TIMEOUT_MS), generation, keep_going, in_cell) {
        Err(why) => return finish(out, why),
        Ok(false) => return finish(out, JumpOutcome::NotArrived),
        Ok(true) => {}
    }

    if opts.auto_correct {
        let arrived_at = bot.movement.now();
        let deadline = sent_at
            .saturating_add(ARRIVE_TIMEOUT_MS)
            .max(arrived_at.saturating_add(PAD_READ_MIN_MS));
        let mut pads = HashSet::new();
        let read = poll_until(bot, deadline, generation, keep_going, || {
            (pads, out.pad_exists) = read_pads(bot, &flash, &pad);
            !pads.is_empty()
        });
        if let Err(why) = read {
            return finish(out, why);
        }
        if let Some(better) = world::corrected_pad(&pads, &pad) {
            if let Some(why) = wait_for_gap(bot, gap, generation, keep_going) {
                return finish(out, why);
            }
            send(bot, &flash, cell, better, &mut out);
            out.corrected = Some(better);
            out.pad = better.to_string();
        }
    } else if opts.report_pad {
        out.pad_exists = read_pads(bot, &flash, &pad).1;
    }
    if opts.set_spawn {
        let _ = flash.call_bool("setSpawnPoint", &[]);
    }
    finish(out, JumpOutcome::Arrived)
}

/// Correction only, for a jump someone else already made: when the player is in `cell` and the
/// cell lacks `pad`, moves once (paced, as a new jump) to the fallback pad and returns it.
/// It takes its turn like any jump: superseded or stopped while waiting, it sends nothing.
pub fn correct_pad_here(bot: &Bot, cell: &str, pad: &str) -> Option<&'static str> {
    let cell = cell.trim();
    let in_cell = || bot.read_player(|p| p.cell.eq_ignore_ascii_case(cell));
    if !in_cell() {
        return None;
    }
    let flash = bot.flash()?;
    let generation = bot.movement.begin();
    let keep_going = || true;
    let _turn = take_turn(bot, generation, &keep_going).ok()?;
    // The jump it waited behind may have moved the player on.
    if !in_cell() {
        return None;
    }
    let pad = normalize_pad(pad);
    let (pads, exists) = read_pads(bot, &flash, &pad);
    let better = world::corrected_pad(&pads, &pad)?;
    if wait_for_gap(bot, JUMP_GAP_FLOOR_MS, generation, &keep_going).is_some() {
        return None;
    }
    let mut out = JumpResult {
        outcome: JumpOutcome::Arrived,
        cell: cell.to_string(),
        pad: better.to_string(),
        corrected: Some(better),
        pad_exists: exists,
        sends: 0,
        gap_ms: JUMP_GAP_FLOOR_MS,
        clamped: false,
        retry_in_ms: None,
    };
    send(bot, &flash, cell, better, &mut out);
    Some(better)
}

#[cfg(test)]
#[path = "movement_tests.rs"]
mod tests;
