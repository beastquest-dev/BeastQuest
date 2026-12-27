use super::*;
use crate::game::state::{GameState, PlayerSnapshot};
use crate::gbot::{BotCommand, BotConfig};
use crate::host::{BotError, FlashHost};
use parking_lot::Condvar;
use std::collections::HashMap;

/// A clock that moves only when a sleep asks it to, so a test on one thread sees exact times.
#[derive(Default)]
struct StepClock(AtomicU64);

impl MoveClock for StepClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    fn sleep_ms(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

/// A clock only the test moves: a sleep returns once the test has advanced past its end.
#[derive(Default)]
struct HandClock {
    now: Mutex<u64>,
    moved: Condvar,
}

impl MoveClock for HandClock {
    fn now_ms(&self) -> u64 {
        *self.now.lock()
    }

    fn sleep_ms(&self, ms: u64) {
        let mut now = self.now.lock();
        let until = *now + ms;
        while *now < until {
            let _ = self.moved.wait_for(&mut now, Duration::from_millis(20));
        }
    }
}

impl HandClock {
    fn advance(&self, ms: u64) {
        *self.now.lock() += ms;
        self.moved.notify_all();
    }
}

/// One message the fake game was asked to send.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sent {
    call: String,
    cell: String,
    pad: String,
    at: u64,
}

type Hook = Arc<dyn Fn(usize) + Send + Sync>;

/// A map whose cells have the pads listed. It records every jump and spawn message, and puts
/// the player where a jump names (as the server's answer would), except in `stuck` cells.
struct FakeGame {
    state: Arc<GameState>,
    clock: Arc<dyn MoveClock>,
    pads: HashMap<String, std::collections::HashSet<&'static str>>,
    stuck: Vec<&'static str>,
    sent: Mutex<Vec<Sent>>,
    on_send: Mutex<Option<Hook>>,
    /// The room the hunted monster is in.
    hunt: Mutex<&'static str>,
}

impl FakeGame {
    fn moves(&self) -> Vec<(String, String)> {
        self.sent
            .lock()
            .iter()
            .filter(|s| s.call == "moveToCell")
            .map(|s| (s.cell.clone(), s.pad.clone()))
            .collect()
    }

    fn times(&self) -> Vec<u64> {
        self.sent.lock().iter().filter(|s| s.call == "moveToCell").map(|s| s.at).collect()
    }

    fn saw(&self, call: &str) -> bool {
        self.sent.lock().iter().any(|s| s.call == call)
    }
}

impl FlashHost for FakeGame {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let text = |i: usize| match args.get(i) {
            Some(FlashArg::String(s)) => s.clone(),
            _ => String::new(),
        };
        match name {
            "moveToCell" | "setSpawnPoint" => {
                let (cell, pad) = (text(0), text(1));
                let n = {
                    let mut sent = self.sent.lock();
                    sent.push(Sent { call: name.into(), cell: cell.clone(), pad: pad.clone(), at: self.clock.now_ms() });
                    sent.len()
                };
                let known = self.pads.contains_key(&cell.to_ascii_lowercase());
                if name == "moveToCell" && known && !self.stuck.iter().any(|c| c.eq_ignore_ascii_case(&cell)) {
                    let mut p = self.state.snapshot();
                    p.cell = cell;
                    p.pad = pad;
                    self.state.update_player(p);
                }
                // Called without holding the hook's lock, so a hook that waits holds up only
                // the call it runs in.
                let hook = self.on_send.lock().clone();
                if let Some(hook) = hook {
                    hook(n);
                }
                Ok("true".into())
            }
            "isNull" => {
                let path = text(0);
                let pad = path.strip_prefix("world.map.").unwrap_or_default();
                let cell = self.state.snapshot().cell.to_ascii_lowercase();
                let has = self.pads.get(&cell).is_some_and(|ps| ps.contains(pad));
                Ok((!has).to_string())
            }
            "findHuntCell" => Ok((*self.hunt.lock()).to_string()),
            _ => Ok(String::new()),
        }
    }
}

const CELLS: &[(&str, &[&str])] = &[
    ("Enter", &["Spawn", "Left", "Right"]),
    ("r1", &["Left", "Right"]),
    ("r2", &["Left", "Right"]),
    ("r3", &["Spawn", "Left"]),
    ("r4", &["Center", "Right"]),
    ("r5", &["Left"]),
];

fn setup_with(clock: Arc<dyn MoveClock>, stuck: &[&'static str], at: (&str, &str)) -> (Arc<Bot>, Arc<FakeGame>) {
    let bot = Bot::new();
    bot.movement.set_clock(clock.clone());
    let game = Arc::new(FakeGame {
        state: bot.state.clone(),
        clock,
        pads: CELLS.iter().map(|(c, p)| (c.to_ascii_lowercase(), p.iter().copied().collect())).collect(),
        stuck: stuck.to_vec(),
        sent: Mutex::new(Vec::new()),
        on_send: Mutex::new(None),
        hunt: Mutex::new(""),
    });
    bot.set_host(game.clone());
    bot.state.update_player(PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        map: "testmap".into(),
        cell: at.0.into(),
        pad: at.1.into(),
        ..PlayerSnapshot::default()
    });
    (bot, game)
}

fn setup() -> (Arc<Bot>, Arc<FakeGame>) {
    setup_with(Arc::new(StepClock::default()), &[], ("Enter", "Spawn"))
}

/// The options of a jump that asks for pad correction.
fn corrected() -> JumpOpts {
    JumpOpts { auto_correct: true, ..JumpOpts::default() }
}

/// The options of a hunt's jump with the hunt delay asked for.
fn hunt(delay_ms: u64) -> JumpOpts {
    JumpOpts { hunt: Some(HuntPace { delay_ms, ..HuntPace::default() }), ..JumpOpts::default() }
}

fn here(bot: &Bot) -> (String, String) {
    bot.read_player(|p| (p.cell.clone(), p.pad.clone()))
}

fn pair(cell: &str, pad: &str) -> (String, String) {
    (cell.to_string(), pad.to_string())
}

/// A gate a fake game call waits at until the test opens it.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    moved: Condvar,
}

impl Gate {
    fn wait(&self) {
        let mut open = self.open.lock();
        while !*open {
            let _ = self.moved.wait_for(&mut open, Duration::from_millis(20));
        }
    }

    fn open(&self) {
        *self.open.lock() = true;
        self.moved.notify_all();
    }
}

/// Opens the gate when dropped, so a failing test leaves no thread waiting at it.
struct OpensOnDrop(Arc<Gate>);

impl Drop for OpensOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// Holds the first jump message inside its game call (after the fake game moved the player)
/// until the gate opens.
fn hold_first_send(game: &FakeGame) -> (Arc<Gate>, OpensOnDrop) {
    let gate = Arc::new(Gate::default());
    let held = gate.clone();
    *game.on_send.lock() = Some(Arc::new(move |n| {
        if n == 1 {
            held.wait();
        }
    }));
    (gate.clone(), OpensOnDrop(gate))
}

/// Waits in real time (short steps) for `done`, failing the test after two seconds.
fn wait_real(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(2), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// MV1, MV3: with correction asked for, a pad the cell lacks ends on the pad the merged rule
/// picks (Spawn, Center, Left, Right, Top, Bottom, Up, Down), with one extra message, and the
/// answer says arrived and names the pad. Skua would pick Left in r3; the merged order picks
/// Spawn, and an entrance cell gets no special case.
#[test]
fn missing_pad_falls_back_once_with_merged_order() {
    let (bot, game) = setup();
    let r = jump(&bot, "r2", "Spawn", &corrected());
    assert_eq!(r.outcome, JumpOutcome::Arrived, "{r:?}");
    assert!(r.arrived());
    assert_eq!((r.pad.as_str(), r.corrected, r.sends), ("Left", Some("Left"), 2));
    assert_eq!(game.moves(), vec![pair("r2", "Spawn"), pair("r2", "Left")]);
    assert_eq!(here(&bot), pair("r2", "Left"));
    // Kept for the pad list.
    assert!(bot.state.available_pads_snapshot().contains("left"));

    for (cell, asked, want) in [("r3", "Top", "Spawn"), ("r4", "Left", "Center"), ("Enter", "Top", "Spawn"), ("r1", "Top", "Left")] {
        let before = game.moves().len();
        let r = jump(&bot, cell, asked, &corrected());
        assert_eq!((r.pad.as_str(), r.corrected, r.sends), (want, Some(want), 2), "{cell} {asked}: {r:?}");
        assert_eq!(game.moves()[before..], [pair(cell, asked), pair(cell, want)], "{cell} {asked}");
        // The engine's answer is the merged rule's answer for the same pads.
        let pads: std::collections::HashSet<String> =
            CELLS.iter().find(|(c, _)| *c == cell).unwrap().1.iter().map(|p| p.to_ascii_lowercase()).collect();
        assert_eq!(world::corrected_pad(&pads, asked), Some(want), "{cell} {asked}");
    }
}

/// MV1: with the pad present in the cell, a corrected jump sends exactly one `moveToCell`.
#[test]
fn present_pad_one_movetocell() {
    let (bot, game) = setup();
    let r = jump(&bot, "r4", "Center", &corrected());
    assert_eq!((r.outcome, r.pad.as_str(), r.corrected, r.sends), (JumpOutcome::Arrived, "Center", None, 1), "{r:?}");
    assert_eq!(game.moves(), vec![pair("r4", "Center")]);
}

/// MV1: correction is off unless asked for (the merged default), and with it off the pad asked
/// for is kept and exactly one `moveToCell` leaves, even to a pad the cell lacks.
#[test]
fn auto_correct_off_one_movetocell() {
    assert!(!JumpOpts::default().auto_correct, "auto_correct must stay off by default (MV1)");
    let (bot, game) = setup();
    let r = jump(&bot, "r2", "Spawn", &JumpOpts::default());
    assert_eq!((r.outcome, r.pad.as_str(), r.corrected, r.sends), (JumpOutcome::Arrived, "Spawn", None, 1), "{r:?}");
    let r = jump(&bot, "r4", "Top", &JumpOpts { auto_correct: false, ..JumpOpts::default() });
    assert_eq!((r.outcome, r.pad.as_str(), r.corrected, r.sends), (JumpOutcome::Arrived, "Top", None, 1), "{r:?}");
    assert_eq!(game.moves(), vec![pair("r2", "Spawn"), pair("r4", "Top")]);
}

/// In the cell already: another pad is one pad move, the same pad sends nothing, and a missing
/// pad is swapped before anything is sent.
#[test]
fn same_cell_new_pad_moves() {
    let (bot, game) = setup_with(Arc::new(StepClock::default()), &[], ("r2", "Left"));
    let r = jump(&bot, "r2", "Right", &JumpOpts::default());
    assert_eq!((r.outcome, r.sends), (JumpOutcome::Arrived, 1), "{r:?}");
    assert_eq!(here(&bot), pair("r2", "Right"));

    let r = jump(&bot, "R2", "right", &JumpOpts::default());
    assert_eq!((r.outcome, r.sends), (JumpOutcome::AlreadyThere, 0), "{r:?}");
    assert!(r.arrived());

    let r = jump(&bot, "r2", "Top", &corrected());
    assert_eq!((r.outcome, r.sends, r.corrected), (JumpOutcome::Arrived, 1, Some("Left")), "{r:?}");
    assert_eq!(game.moves(), vec![pair("r2", "Right"), pair("r2", "Left")]);
}

/// RF 8.2: in the cell with the pad not known (a join or snapshot that named the cell only),
/// a jump to a pad is one pad move, never "already there"; once the pad is known, the same
/// jump sends nothing.
#[test]
fn unknown_pad_same_cell_moves() {
    for opts in [JumpOpts::default(), corrected()] {
        let (bot, game) = setup_with(Arc::new(StepClock::default()), &[], ("r2", ""));
        let r = jump(&bot, "r2", "Right", &opts);
        assert_eq!((r.outcome, r.pad.as_str(), r.sends), (JumpOutcome::Arrived, "Right", 1), "{opts:?} {r:?}");
        assert_eq!(game.moves(), vec![pair("r2", "Right")]);
        assert_eq!(here(&bot), pair("r2", "Right"));
        let r = jump(&bot, "r2", "Right", &opts);
        assert_eq!((r.outcome, r.sends), (JumpOutcome::AlreadyThere, 0), "{opts:?} {r:?}");
        assert_eq!(game.moves().len(), 1);
    }
}

/// MV6: jump messages from one tab leave at least the gap apart; a caller can ask for a
/// longer gap, never a shorter one.
#[test]
fn gap_between_sends() {
    let (bot, game) = setup();
    for cell in ["r1", "r2", "r3"] {
        assert!(jump(&bot, cell, "Left", &JumpOpts::default()).arrived());
    }
    jump(&bot, "r5", "Left", &JumpOpts { gap_ms: 1_000, ..JumpOpts::default() });
    jump(&bot, "r1", "Left", &JumpOpts { gap_ms: 0, ..JumpOpts::default() });
    assert_eq!(game.times(), vec![0, 500, 1_000, 2_000, 2_500]);
    let times = game.times();
    assert!(times.windows(2).all(|w| w[1] - w[0] >= JUMP_GAP_FLOOR_MS), "{times:?}");
}

/// MV13: a hunt's jump leaves at least 1000 ms after the tab's last jump message whatever it
/// asks for: a delay of 0 (and a gap of 0) is raised to the floor and the answer says so; a
/// longer delay is kept unflagged; the floor holds after a plain jump and for the hunt's own
/// pad correction.
#[test]
fn hunt_floor_1000ms_with_delay_zero() {
    let (bot, game) = setup();
    let zero = JumpOpts { gap_ms: 0, ..hunt(0) };
    for cell in ["r1", "r2", "r3"] {
        let r = jump(&bot, cell, "Left", &zero);
        assert_eq!((r.outcome, r.gap_ms, r.clamped), (JumpOutcome::Arrived, HUNT_GAP_FLOOR_MS, true), "{r:?}");
    }
    let r = jump(&bot, "r1", "Left", &hunt(1_500));
    assert_eq!((r.outcome, r.gap_ms, r.clamped), (JumpOutcome::Arrived, 1_500, false), "{r:?}");
    assert_eq!(game.times(), vec![0, 1_000, 2_000, 3_500]);

    let (bot, game) = setup();
    assert!(jump(&bot, "r2", "Left", &JumpOpts::default()).arrived());
    let r = jump(&bot, "r3", "Top", &JumpOpts { auto_correct: true, ..hunt(0) });
    assert_eq!((r.outcome, r.pad.as_str(), r.sends), (JumpOutcome::Arrived, "Spawn", 2), "{r:?}");
    assert_eq!(game.moves(), vec![pair("r2", "Left"), pair("r3", "Top"), pair("r3", "Spawn")]);
    assert_eq!(game.times(), vec![0, 1_000, 2_000]);
}

/// MV10: hunts change cells at most 4 times in any rolling minute per tab. A fifth change inside
/// the minute sends nothing and answers how long to wait; a pad move in the cell and a jump that
/// is not a hunt's do not count; a hunt that waits when told never puts a fifth change in any
/// 60 s; an owner's lower cap holds and a higher one is lowered to 4.
#[test]
fn hunt_cap_four_per_minute() {
    let clock = Arc::new(StepClock::default());
    let (bot, game) = setup_with(clock.clone(), &[], ("Enter", "Spawn"));
    for cell in ["r1", "r2", "r3", "r4"] {
        assert_eq!(jump(&bot, cell, "Left", &hunt(0)).outcome, JumpOutcome::Arrived);
    }
    assert_eq!(jump(&bot, "r4", "Center", &hunt(0)).outcome, JumpOutcome::Arrived);
    assert_eq!(jump(&bot, "r1", "Left", &JumpOpts::default()).outcome, JumpOutcome::Arrived);
    assert_eq!(game.times(), vec![0, 1_000, 2_000, 3_000, 4_000, 4_500]);
    let r = jump(&bot, "r5", "Left", &hunt(0));
    assert_eq!((r.outcome, r.sends, r.retry_in_ms), (JumpOutcome::HuntCapped, 0, Some(55_500)), "{r:?}");
    assert!(!r.arrived());
    assert_eq!(game.moves().len(), 6);
    assert_eq!(here(&bot), pair("r1", "Left"));
    assert_eq!(bot.movement.hunt_wait_ms(HUNT_CELL_CHANGES_MAX), 55_500);
    clock.sleep_ms(55_500);
    let r = jump(&bot, "r5", "Left", &hunt(0));
    assert_eq!((r.outcome, r.sends), (JumpOutcome::Arrived, 1), "{r:?}");
    assert_eq!(game.times().last(), Some(&60_000));

    let clock = Arc::new(StepClock::default());
    let (bot, game) = setup_with(clock.clone(), &[], ("Enter", "Spawn"));
    let cells = ["r1", "r2", "r3", "r4", "r5"];
    let (mut changes, mut waits) = (0, 0);
    while changes < 13 {
        let r = jump(&bot, cells[changes % cells.len()], "Left", &hunt(0));
        match r.outcome {
            JumpOutcome::Arrived => changes += 1,
            JumpOutcome::HuntCapped => {
                waits += 1;
                clock.sleep_ms(r.retry_in_ms.expect("how long to wait"));
            }
            other => panic!("{other:?}"),
        }
        assert!(waits < 20, "the hunt never got going again");
    }
    let times = game.times();
    assert_eq!(times.len(), 13, "{times:?}");
    assert!(times.windows(5).all(|w| w[4] - w[0] >= HUNT_WINDOW_MS), "{times:?}");
    assert!(times.windows(2).all(|w| w[1] - w[0] >= HUNT_GAP_FLOOR_MS), "{times:?}");

    let (bot, _game) = setup();
    let two = JumpOpts { hunt: Some(HuntPace { delay_ms: 1_000, max_changes: 2 }), ..JumpOpts::default() };
    assert!(jump(&bot, "r1", "Left", &two).arrived());
    assert!(jump(&bot, "r2", "Left", &two).arrived());
    assert_eq!(jump(&bot, "r3", "Left", &two).outcome, JumpOutcome::HuntCapped);
    let (bot, _game) = setup();
    let ten = JumpOpts { hunt: Some(HuntPace { delay_ms: 1_000, max_changes: 10 }), ..JumpOpts::default() };
    for cell in ["r1", "r2", "r3", "r4"] {
        assert!(jump(&bot, cell, "Left", &ten).arrived());
    }
    let r = jump(&bot, "r5", "Left", &ten);
    assert_eq!((r.outcome, r.clamped), (JumpOutcome::HuntCapped, true), "{r:?}");
    assert_eq!(HuntPace { delay_ms: 0, max_changes: 10 }.clamped(), (HuntPace::default(), true));
    assert_eq!(HuntPace::default().clamped(), (HuntPace::default(), false));
}

/// MV6: a newer jump takes over from one still waiting for its cell. The older one sends
/// nothing more; the newer one waits out the gap and lands.
#[test]
fn newest_jump_wins() {
    let clock = Arc::new(HandClock::default());
    let (bot, game) = setup_with(clock.clone(), &["r2"], ("Enter", "Spawn"));
    let first = {
        let bot = bot.clone();
        std::thread::spawn(move || jump(&bot, "r2", "Left", &JumpOpts::default()))
    };
    wait_real("the first jump to send", || game.moves().len() == 1);
    let second = {
        let bot = bot.clone();
        std::thread::spawn(move || jump(&bot, "r3", "Left", &JumpOpts::default()))
    };
    wait_real("the second jump to start", || bot.movement.is_current(2));
    let mut steps = 0;
    while !second.is_finished() {
        clock.advance(50);
        std::thread::sleep(Duration::from_millis(1));
        steps += 1;
        assert!(steps < 2_000, "the second jump never finished");
    }
    let (a, b) = (first.join().unwrap(), second.join().unwrap());
    assert_eq!((a.outcome, a.sends), (JumpOutcome::Superseded, 1), "{a:?}");
    assert_eq!((b.outcome, b.sends), (JumpOutcome::Arrived, 1), "{b:?}");
    assert_eq!(game.moves(), vec![pair("r2", "Left"), pair("r3", "Left")]);
    let times = game.times();
    assert!(times[1] - times[0] >= JUMP_GAP_FLOOR_MS, "{times:?}");
    assert_eq!(here(&bot), pair("r3", "Left"));
}

/// MV6, one jump in flight: a newer jump waits while an older one is inside a game call, and
/// sends only after the older one has stopped; the older one sends nothing more.
#[test]
fn one_jump_in_flight() {
    let (bot, game) = setup();
    let (gate, _opens) = hold_first_send(&game);
    let first = {
        let bot = bot.clone();
        std::thread::spawn(move || jump(&bot, "r2", "Left", &JumpOpts::default()))
    };
    wait_real("the first jump to be inside its game call", || game.moves().len() == 1);
    let second = {
        let bot = bot.clone();
        std::thread::spawn(move || jump(&bot, "r3", "Left", &JumpOpts::default()))
    };
    wait_real("the second jump to start", || bot.movement.is_current(2));
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(game.moves().len(), 1, "a second jump left while the first was in flight: {:?}", game.moves());
    }
    assert!(!second.is_finished());
    gate.open();
    let (a, b) = (first.join().unwrap(), second.join().unwrap());
    assert_eq!((a.outcome, a.sends), (JumpOutcome::Superseded, 1), "{a:?}");
    assert_eq!((b.outcome, b.sends), (JumpOutcome::Arrived, 1), "{b:?}");
    assert_eq!(game.moves(), vec![pair("r2", "Left"), pair("r3", "Left")]);
    let times = game.times();
    assert!(times[1] - times[0] >= JUMP_GAP_FLOOR_MS, "{times:?}");
}

/// A pad correction waiting for its turn behind a jump stuck in a game call gives up as soon
/// as a newer jump starts, like every jump, and sends nothing (it used to wait on the lock
/// with no check until the stuck call returned).
#[test]
fn correct_pad_here_gives_up_when_superseded_while_waiting() {
    let (bot, game) = setup();
    let (gate, _opens) = hold_first_send(&game);
    let first = {
        let bot = bot.clone();
        std::thread::spawn(move || jump(&bot, "r2", "Left", &JumpOpts::default()))
    };
    wait_real("the first jump to be inside its game call", || game.moves().len() == 1);
    assert_eq!(here(&bot), pair("r2", "Left"));
    let fix = {
        let bot = bot.clone();
        std::thread::spawn(move || correct_pad_here(&bot, "r2", "Top"))
    };
    wait_real("the correction to start", || bot.movement.is_current(2));
    bot.movement.begin();
    wait_real("the correction to give up", || fix.is_finished());
    assert_eq!(fix.join().unwrap(), None);
    gate.open();
    assert_eq!(first.join().unwrap().outcome, JumpOutcome::Superseded);
    assert_eq!(game.moves(), vec![pair("r2", "Left")]);
}

/// MV6 on one thread: a jump superseded while it waits for its cell stops there. It sends no
/// correction and no spawn point.
#[test]
fn a_superseded_jump_sends_nothing_more() {
    let (bot, game) = setup_with(Arc::new(StepClock::default()), &[], ("Enter", "Spawn"));
    let weak = Arc::downgrade(&bot);
    *game.on_send.lock() = Some(Arc::new(move |n| {
        if n == 1
            && let Some(b) = weak.upgrade()
        {
            b.movement.begin();
        }
    }));
    let opts = JumpOpts { set_spawn: true, ..JumpOpts::default() };
    let r = jump(&bot, "r2", "Spawn", &opts);
    assert_eq!((r.outcome, r.sends), (JumpOutcome::Superseded, 1), "{r:?}");
    assert_eq!(game.moves(), vec![pair("r2", "Spawn")]);
    assert!(!game.saw("setSpawnPoint"));
}

/// MV6: five presses within 300 ms make one jump, to the fifth cell, 250 ms after the last.
#[test]
fn five_presses_one_jump() {
    let clock = Arc::new(HandClock::default());
    let (bot, game) = setup_with(clock.clone(), &[], ("Enter", "Spawn"));
    for (i, cell) in ["r1", "r2", "r3", "r5", "r3"].iter().enumerate() {
        if i > 0 {
            clock.advance(75);
        }
        request(&bot, cell, "Left", JumpOpts::default());
    }
    // 300 ms in: nothing has left yet.
    std::thread::sleep(Duration::from_millis(5));
    assert!(game.moves().is_empty(), "{:?}", game.moves());
    clock.advance(PRESS_COALESCE_MS);
    // The clock stays at 550 until the one jump has left.
    wait_real("the coalesced jump", || !game.moves().is_empty());
    let mut steps = 0;
    while bot.movement.is_busy() {
        clock.advance(50);
        std::thread::sleep(Duration::from_millis(1));
        steps += 1;
        assert!(steps < 2_000, "the press worker never finished");
    }
    assert_eq!(game.moves(), vec![pair("r3", "Left")]);
    assert_eq!(game.times(), vec![550]);
    assert_eq!(here(&bot), pair("r3", "Left"));
}

/// MV6: a press whose jump panics inside the game host (debug builds unwind; release builds
/// abort the app) does not stop the window's later presses: the worker lets go of its flag and
/// the next press runs.
#[test]
fn a_panicking_press_leaves_presses_working() {
    let (bot, game) = setup();
    *game.on_send.lock() = Some(Arc::new(|n| {
        if n == 1 {
            panic!("injected fault in the game host");
        }
    }));
    request(&bot, "r1", "Left", JumpOpts::default());
    wait_real("the failed press to let go of the worker", || !game.moves().is_empty() && !bot.movement.is_busy());
    request(&bot, "r2", "Left", JumpOpts::default());
    wait_real("the next press to run", || game.moves().len() == 2 && !bot.movement.is_busy());
    assert_eq!(game.moves(), vec![pair("r1", "Left"), pair("r2", "Left")]);
    assert_eq!(here(&bot), pair("r2", "Left"));
}

/// A jump from a run, started after a press, wins over the press.
#[test]
fn a_blocking_jump_drops_an_older_press() {
    let clock = Arc::new(HandClock::default());
    let (bot, game) = setup_with(clock.clone(), &[], ("Enter", "Spawn"));
    request(&bot, "r1", "Left", JumpOpts::default());
    assert!(jump(&bot, "r2", "Left", &JumpOpts::default()).arrived());
    let mut steps = 0;
    while bot.movement.is_busy() {
        clock.advance(50);
        std::thread::sleep(Duration::from_millis(1));
        steps += 1;
        assert!(steps < 2_000, "the press worker never finished");
    }
    assert_eq!(game.moves(), vec![pair("r2", "Left")]);
}

/// A cell that never shows up costs one jump message and a three second wait, not a burst.
#[test]
fn a_cell_that_never_shows_sends_one_jump() {
    let clock = Arc::new(StepClock::default());
    let (bot, game) = setup_with(clock.clone(), &["r2"], ("Enter", "Spawn"));
    let r = jump(&bot, "r2", "Left", &JumpOpts::default());
    assert_eq!((r.outcome, r.sends), (JumpOutcome::NotArrived, 1), "{r:?}");
    assert_eq!(game.moves(), vec![pair("r2", "Left")]);
    assert_eq!(clock.now_ms(), ARRIVE_TIMEOUT_MS);
}

/// A stopped caller, an empty cell and a tab with no game send nothing.
#[test]
fn nothing_is_sent_when_stopped_or_without_a_cell_or_a_game() {
    let (bot, game) = setup();
    let r = jump_while(&bot, "r2", "Left", &JumpOpts::default(), &|| false);
    assert_eq!(r.outcome, JumpOutcome::Stopped);
    assert_eq!(jump(&bot, "  ", "Left", &JumpOpts::default()).outcome, JumpOutcome::NoCell);
    assert!(game.moves().is_empty());
    let empty = Bot::new();
    assert_eq!(jump(&empty, "r2", "Left", &JumpOpts::default()).outcome, JumpOutcome::NoGame);
}

/// The spawn point is set after arriving, when asked.
#[test]
fn set_spawn_after_arriving() {
    let (bot, game) = setup();
    let r = jump(&bot, "r5", "", &JumpOpts { set_spawn: true, ..corrected() });
    assert_eq!((r.pad.as_str(), r.sends), ("Left", 2), "{r:?}");
    let calls: Vec<String> = game.sent.lock().iter().map(|s| s.call.clone()).collect();
    assert_eq!(calls, vec!["moveToCell", "moveToCell", "setSpawnPoint"]);
}

fn run_step(bot: &Bot, running: &AtomicBool, cmd: &BotCommand) {
    let flash = bot.flash().expect("a game");
    let mut config = BotConfig::default();
    let mut vars = crate::runner::BotVars::default();
    let (mut cursor, mut set, mut stack, mut dir) = (0usize, String::new(), Vec::new(), None);
    let mut ctx = crate::commands::CommandContext {
        bot,
        flash: &flash,
        config: &mut config,
        idx: 0,
        vars: &mut vars,
        skill_cursor: &mut cursor,
        active_skill_set: &mut set,
        call_stack: &mut stack,
        grant: None,
        current_bot_dir: &mut dir,
        running,
        username: "Hero".into(),
    };
    crate::commands::execute_command(&mut ctx, cmd);
}

/// MV3: the `.gbot` MoveToCell step goes through the one jump: the gap, a pad move in the same
/// cell, no message when already there, and (MV1) the pad the script names, uncorrected.
#[test]
fn the_gbot_move_to_cell_step_uses_the_one_jump() {
    let (bot, game) = setup();
    let running = AtomicBool::new(true);
    let step = |cell: &str, pad: &str| BotCommand::MoveToCell { cell: cell.into(), pad: pad.into() };
    run_step(&bot, &running, &step("r2", "Spawn"));
    run_step(&bot, &running, &step("r2", "Left"));
    run_step(&bot, &running, &step("r2", "left"));
    run_step(&bot, &running, &step("r3", "Top"));
    assert_eq!(game.moves(), vec![pair("r2", "Spawn"), pair("r2", "Left"), pair("r3", "Top")]);
    // A .gbot run's jumps keep 800 ms, more than the floor every other caller has.
    assert_eq!(game.times(), vec![0, 800, 1_600]);
    // A stopped run sends nothing.
    running.store(false, Ordering::Release);
    run_step(&bot, &running, &step("r1", "Left"));
    assert_eq!(game.moves().len(), 3);
}

/// Live, 20261223: a hunt went to a room without a Spawn pad, the game put the player at the
/// middle of the stage off the walkable area, and a Warrior stood there without ever hitting.
#[test]
fn a_hunt_lands_on_a_pad_the_room_has() {
    let (bot, game) = setup();
    let running = AtomicBool::new(true);
    let hunt = |room: &'static str| {
        *game.hunt.lock() = room;
        run_step(&bot, &running, &BotCommand::Kill { monster: "Shard".into(), hunt: true });
    };
    hunt("r2");
    assert_eq!(game.moves(), vec![pair("r2", "Spawn"), pair("r2", "Left")]);
    // The room has a Spawn pad: one jump. Already in the room: none.
    hunt("r3");
    hunt("r3");
    assert_eq!(game.moves()[2..], [pair("r3", "Spawn")]);
}

/// The same for a click line, which stands somewhere before it clicks.
#[test]
fn a_stand_step_moves_off_a_pad_the_room_lacks_and_then_stays() {
    let (bot, game) = setup();
    let running = AtomicBool::new(true);
    let stand = || {
        let action = crate::engine::chain_act::ChainAction::Stand { cell: "r2".into(), pad: "Spawn".into() };
        run_step(&bot, &running, &BotCommand::ChainAct { action });
    };
    stand();
    assert_eq!(game.moves(), vec![pair("r2", "Spawn"), pair("r2", "Left")]);
    stand();
    assert_eq!(game.moves().len(), 2);
}

/// Calls `map.jump` on `bot` the way an agent does, through the control executor.
fn map_jump(bot: &Arc<Bot>, params: serde_json::Value) -> serde_json::Value {
    use crate::control::caps::{Caps, Role};
    use crate::control::{catalogue, exec, registry::TabRegistry};
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, bot);
    let dir = std::env::temp_dir().join(format!("bq-move-{}", std::process::id()));
    let host = exec::ControlHost::new(registry, dir.join("library"), dir.join("scripts-state.json"));
    let agent = exec::Session { id: 1, role: Role::Agent, permit: None, caps: Caps::agent_default(), default_tab: Some(1), client: "test".into() };
    let flag = AtomicBool::new(true);
    let call = exec::Call {
        spec: catalogue::find("map.jump").expect("map.jump"),
        params: &params,
        tab: Some(1),
        run: &flag,
        timeout: Duration::from_secs(5),
    };
    exec::run_command(&host, &agent, &call).expect("map.jump answers")
}

/// MV6: every caller keeps the 500 ms floor between this tab's jump messages, whatever it
/// asks: a blocking jump with a gap of 0 (the answer says it was raised), the `.gbot` step,
/// `map.jump` in a loop with no delay, a pad correction after a jump, and a press from the
/// window with a gap of 0.
#[test]
fn floor_500ms_any_caller() {
    use serde_json::json;
    let (bot, game) = setup();
    let running = AtomicBool::new(true);
    let r = jump(&bot, "r1", "Left", &JumpOpts { gap_ms: 0, ..JumpOpts::default() });
    assert_eq!((r.gap_ms, r.clamped), (JUMP_GAP_FLOOR_MS, true), "{r:?}");
    run_step(&bot, &running, &BotCommand::MoveToCell { cell: "r2".into(), pad: "Left".into() });
    for cell in ["r3", "r4"] {
        assert_eq!(map_jump(&bot, json!({"cell": cell, "pad": "Left"}))["arrived"], true);
    }
    // r4 has no Left: the correction made after that jump is paced like a jump.
    assert_eq!(world::correct_pad_after_jump(&bot, "r4", "Left"), Some("Center"));
    request(&bot, "r5", "Left", JumpOpts { gap_ms: 0, ..JumpOpts::default() });
    wait_real("the press", || game.moves().len() == 6 && !bot.movement.is_busy());
    assert_eq!(
        game.moves(),
        vec![pair("r1", "Left"), pair("r2", "Left"), pair("r3", "Left"), pair("r4", "Left"), pair("r4", "Center"), pair("r5", "Left")]
    );
    // The second is the .gbot step, which waits its own 800 ms; everyone else keeps 500.
    assert_eq!(game.times(), vec![0, 800, 1_300, 1_800, 2_300, 2_800]);
}

/// MV1 at the control surface: `map.jump` keeps its merged default, no correction, and sends
/// one `moveToCell`; with `auto_correct` it moves once to the merged fallback pad and answers it.
#[test]
fn map_jump_default_false_kept() {
    use serde_json::json;
    let (bot, game) = setup();
    let map_jump = |params: serde_json::Value| map_jump(&bot, params);
    assert_eq!(
        map_jump(json!({"cell": "r2", "pad": "Spawn"})),
        json!({"arrived": true, "cell": "r2", "pad": "Spawn", "corrected": null, "pad_exists": false})
    );
    assert_eq!(
        map_jump(json!({"cell": "r1", "pad": "Top", "auto_correct": true})),
        json!({"arrived": true, "cell": "r1", "pad": "Left", "corrected": "Left", "pad_exists": false})
    );
    assert_eq!(
        map_jump(json!({"cell": "r4", "pad": "Top", "auto_correct": false})),
        json!({"arrived": true, "cell": "r4", "pad": "Top", "corrected": null, "pad_exists": false})
    );
    assert_eq!(game.moves(), vec![pair("r2", "Spawn"), pair("r1", "Top"), pair("r1", "Left"), pair("r4", "Top")]);
}

#[test]
fn failed_pad_probe_is_unknown_even_when_another_pad_is_readable() {
    struct PartialMap;
    impl FlashHost for PartialMap {
        fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
            if name == "isNull"
                && let [FlashArg::String(path)] = args
            {
                if path.eq_ignore_ascii_case("world.map.Top") {
                    return Err(BotError::FlashCall(name.into(), "unavailable".into()));
                }
                return Ok((path != "world.map.Left").to_string());
            }
            Ok(String::new())
        }
    }
    let (bot, _) = setup();
    bot.set_host(Arc::new(PartialMap));
    let answer = map_jump(&bot, serde_json::json!({"cell":"Enter","pad":"Top"}));
    assert_eq!(answer.get("pad_exists"), Some(&serde_json::Value::Null));
    assert!(bot.state.available_pads_snapshot().contains("left"));
}

#[test]
fn live_jump_reports_current_pads_without_reusing_stale_ones() {
    use serde_json::json;
    let (bot, game) = setup();
    assert_eq!(
        map_jump(&bot, json!({"cell":"r3","pad":"left"}))["pad_exists"],
        true
    );
    assert_eq!(
        map_jump(&bot, json!({"cell":"r3","pad":"Left"}))["pad_exists"],
        true
    );
    bot.state.player.write().cell = "Fog".into();
    let answer = map_jump(&bot, json!({"cell":"Fog","pad":"Left"}));
    assert_eq!(answer.get("pad_exists"), Some(&serde_json::Value::Null));
    assert_eq!(game.moves(), vec![pair("r3", "left")]);
}
