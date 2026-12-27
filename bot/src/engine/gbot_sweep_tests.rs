//! Runs .gbot files on the real runner against the simulated game and says what came of it.
//!
//! The sweep is ignored by default because it reads a folder of scripts:
//! `GBOT_SWEEP_DIR` (default `~/Documents/BeastQuest/Scripts/gbot`), `GBOT_SWEEP_ONLY` (part of a
//! path), `GBOT_SWEEP_OUT` (folder for `files.tsv` and `table.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use super::gbot::{BotCommand, BotConfig};
use super::gbot_sim::{low, map_key, Game, Plan};
use super::runner::StepProbe;
use crate::clock::{self, virtual_time::Domain};
use crate::script_library::risk;
use crate::script_library::state::ScriptsState;
use crate::Bot;

/// How long the effect of a step may take to show.
const GRACE: Duration = Duration::from_secs(3);
/// No kill, item, turn-in or new step for this long is no progress.
const IDLE: Duration = Duration::from_secs(15 * 60);
/// A run that reaches no new step for this long has shown what it does.
const SEEN: Duration = Duration::from_secs(25 * 60);
const LIMIT: Duration = Duration::from_secs(3 * 3600);
const WRAPS: u32 = 3;

/// A line in the Script log that says a step did not work, and what to call it.
const FAILED: &[(&str, &str)] = &[
    ("did not reach", "map not reached"),
    ("was not accepted", "quest not accepted"),
    ("was not turned in", "quest not turned in"),
    ("not equipped", "item not equipped"),
    ("not banked", "item not banked"),
    ("not taken out", "item not taken out of the bank"),
    ("did not open shop", "shop not opened"),
    ("not sold", "item not sold"),
    ("not bought", "item not bought"),
    ("not swapped", "item not swapped"),
    ("did not confirm swapping", "item not swapped"),
    ("could not send the packet", "packet not sent"),
    ("skipped", "step skipped"),
    ("no progress", "no progress"),
    ("recovery step", "recovery started"),
    ("not started", "not started"),
    ("unsupported", "step not supported"),
];

#[derive(Clone, Debug)]
struct Flag {
    kind: String,
    step: String,
    detail: String,
}

type Check = Box<dyn Fn(&Game) -> bool + Send>;

struct Pending {
    until: Instant,
    step: String,
    kind: &'static str,
    check: Check,
}

#[derive(Default)]
struct Seen {
    steps: BTreeSet<(usize, usize)>,
    wraps: u32,
    back: u32,
    now: String,
    new_at: Option<Instant>,
    /// Since when every step only waits or jumps: a file that has nothing left to do ends that way.
    idle_since: Option<Instant>,
    /// When the script last showed a message or played a sound of its own.
    told_at: Option<Instant>,
    armed: Option<(&'static str, Check)>,
    /// Why the running step can do nothing here, with the kind of report that belongs to it.
    expected: Option<(&'static str, &'static str)>,
    pending: Vec<Pending>,
    flags: Vec<Flag>,
}

struct Watch {
    bot: std::sync::Weak<Bot>,
    game: Arc<Game>,
    len: usize,
    seen: Mutex<Seen>,
}

/// Steps that do nothing by the game's own rules: a file that asks for a whole chain of quests at
/// once, or looks in the bank for an item it has yet to collect.
fn expected(game: &Game, cmd: &BotCommand) -> Option<(&'static str, &'static str)> {
    match cmd {
        BotCommand::AcceptQuest { quest_id } if !game.open(*quest_id) => {
            Some(("quest not accepted", "expected: quest asked for before its turn, or already done"))
        }
        BotCommand::BankTransfer { item_name, to_bank: false } if game.held(item_name) == 0 => {
            Some(("item not taken out of the bank", "expected: bank asked for an item not collected yet"))
        }
        _ => None,
    }
}

fn name_step(depth: usize, idx: usize, cmd: &BotCommand) -> String {
    let text: String = cmd.to_string().chars().take(90).collect();
    let text = text.replace(['\t', '\n', '\r'], " ");
    if depth == 0 { format!("{} {text}", idx + 1) } else { format!("+{depth}:{} {text}", idx + 1) }
}

/// What a step has to change, looked at from the state before it. `None`: nothing to check.
fn effect(game: &Game, cmd: &BotCommand) -> Option<(&'static str, Check)> {
    use BotCommand as C;
    // A name from a variable is only known when the step runs.
    let plain = |s: &str| !s.trim().is_empty() && !s.contains(['[', '{']);
    Some(match cmd {
        C::Join { map, .. } if plain(map) => {
            let want = map_key(map);
            ("wrong map after a join", Box::new(move |g| map_key(&g.map()) == want))
        }
        C::MoveToCell { cell, .. } if plain(cell) => {
            let want = low(cell);
            ("wrong cell after a move", Box::new(move |g| low(&g.cell()) == want))
        }
        C::Buy { item_name, .. } if plain(item_name) => {
            let (name, had) = (item_name.clone(), game.held(item_name));
            if game.full(item_name) {
                return None;
            }
            ("bought item did not arrive", Box::new(move |g| g.held(&name) > had))
        }
        C::Sell { item_name } if plain(item_name) => {
            let (name, had) = (item_name.clone(), game.held(item_name));
            if had == 0 {
                return None;
            }
            ("sold item still there", Box::new(move |g| g.held(&name) < had))
        }
        C::Equip { item_name } if plain(item_name) => {
            let name = item_name.clone();
            let kind = match game.held(item_name) {
                0 => "item to equip never owned",
                _ if game.in_bank(item_name) => "item to equip still in the bank",
                _ => "item not worn after Equip",
            };
            (kind, Box::new(move |g| g.equipped(&name)))
        }
        C::BankTransfer { item_name, to_bank } if plain(item_name) => {
            let (name, to_bank) = (item_name.clone(), *to_bank);
            // Nothing to move is not a failure of the step.
            if game.in_bank(&name) == to_bank || (to_bank && game.held(&name) == 0) {
                return None;
            }
            ("item on the wrong side of the bank", Box::new(move |g| g.in_bank(&name) == to_bank))
        }
        C::AcceptQuest { quest_id } => {
            let (id, had) = (*quest_id, game.turned_in(*quest_id));
            ("quest not open after Accept", Box::new(move |g| g.accepted(id) || g.turned_in(id) > had))
        }
        C::CompleteQuest { quest_id, .. } => {
            let (id, had) = (*quest_id, game.turned_in(*quest_id));
            if !game.can_complete(id) {
                return None;
            }
            ("quest ready but not turned in", Box::new(move |g| g.turned_in(id) > had))
        }
        C::KillFor { item_name, quantity, is_temp, .. }
        | C::ShortHunt { item_name, quantity, is_temp, .. }
            if plain(item_name) =>
        {
            let need = quantity.trim().parse::<i32>().ok()?;
            let (name, temp) = (item_name.clone(), *is_temp);
            // A quest turned in on the side takes the items the moment the last one drops.
            let had = game.turn_ins();
            let done = move |g: &Game| g.in_bag(&name, temp) >= need || g.turn_ins() > had;
            ("kill step left without its items", Box::new(done))
        }
        _ => return None,
    })
}

impl Watch {
    fn flag(seen: &mut Seen, kind: &str, step: &str, detail: &str) {
        if !seen.flags.iter().any(|f| f.kind == kind && f.step == step) {
            let detail = detail.replace(['\t', '\n'], " ");
            seen.flags.push(Flag { kind: kind.into(), step: step.into(), detail });
        }
    }

    fn lines(&self, seen: &mut Seen) {
        let Some(bot) = self.bot.upgrade() else { return };
        let lines = bot.logs.script_lines();
        if lines.is_empty() {
            return;
        }
        bot.logs.clear_script();
        for line in lines {
            let l = line.to_lowercase();
            if let Some((_, kind)) = FAILED.iter().find(|(p, _)| l.contains(p)) {
                let step = seen.now.clone();
                let kind = match seen.expected {
                    Some((of, why)) if of == *kind => why,
                    _ if l.contains("skipped step") && l.contains(" on purpose: ") => "expected: step skipped on purpose",
                    _ => kind,
                };
                Self::flag(seen, kind, &step, &line);
            }
        }
    }

    fn settle(&self, seen: &mut Seen) {
        let now = clock::now();
        for p in std::mem::take(&mut seen.pending) {
            if (p.check)(&self.game) {
                continue;
            }
            if now >= p.until {
                Self::flag(seen, p.kind, &p.step, "");
            } else {
                seen.pending.push(p);
            }
        }
    }
}

impl StepProbe for Watch {
    fn before(&self, depth: usize, idx: usize, cmd: &BotCommand) {
        let expected = expected(&self.game, cmd);
        let armed = if expected.is_some() { None } else { effect(&self.game, cmd) };
        let mut seen = self.seen.lock();
        self.lines(&mut seen);
        self.settle(&mut seen);
        // The next step can undo this one, so what is still open now is judged now.
        for p in std::mem::take(&mut seen.pending) {
            if p.kind.starts_with("wrong") {
                Self::flag(&mut seen, p.kind, &p.step, "");
            } else {
                seen.pending.push(p);
            }
        }
        seen.now = name_step(depth, idx, cmd);
        match cmd {
            BotCommand::Beep { .. } => seen.told_at = Some(clock::now()),
            BotCommand::Packet { packet, .. } if packet.contains("%message%") => seen.told_at = Some(clock::now()),
            // A file that still fights is not at its end.
            BotCommand::Kill { .. }
            | BotCommand::KillFor { .. }
            | BotCommand::Attack { .. }
            | BotCommand::UseSkill { .. }
            | BotCommand::UseSkillSafe { .. } => seen.told_at = None,
            _ => {}
        }
        seen.armed = armed;
        seen.expected = expected;
        if let BotCommand::Delay { .. }
        | BotCommand::Rest { .. }
        | BotCommand::Label { .. }
        | BotCommand::GotoLabel { .. }
        | BotCommand::Index { .. }
        | BotCommand::Blank { .. } = cmd
        {
            seen.idle_since.get_or_insert_with(clock::now);
        } else {
            seen.idle_since = None;
        }
        if seen.steps.insert((depth, idx)) {
            seen.new_at = Some(clock::now());
        }
    }

    fn after(&self, depth: usize, idx: usize, _cmd: &BotCommand, next: usize) {
        let mut seen = self.seen.lock();
        self.lines(&mut seen);
        if let Some((kind, check)) = seen.armed.take() {
            let step = seen.now.clone();
            seen.pending.push(Pending { until: clock::now() + GRACE, step, kind, check });
        }
        self.settle(&mut seen);
        if depth == 0 && (next == 0 || next >= self.len) {
            seen.wraps += 1;
        }
        if depth == 0 && next <= idx && seen.steps.len() >= self.len {
            seen.back += 1;
        }
    }
}

#[derive(Debug)]
struct Verdict {
    class: &'static str,
    cause: String,
    step: String,
    reached: usize,
    len: usize,
    minutes: u64,
    forced: u64,
    flags: Vec<Flag>,
    notes: BTreeSet<String>,
}

fn siblings(path: &Path, cfg: &BotConfig, depth: usize, out: &mut Vec<BotConfig>) {
    if depth == 0 {
        return;
    }
    for cmd in &cfg.commands {
        let BotCommand::LoadBot { bot_file_name, bot_file_path, .. } = cmd else { continue };
        for name in [bot_file_name, bot_file_path] {
            let leaf = name.rsplit(['/', '\\']).next().unwrap_or_default();
            let Some(dir) = path.parent().filter(|_| !leaf.is_empty()) else { continue };
            let found = [dir.join(leaf), dir.join(format!("{leaf}.gbot"))]
                .into_iter()
                .find_map(|p| std::fs::read_to_string(&p).ok());
            if let Some(next) = found.and_then(|raw| BotConfig::from_gbot_json(&raw).ok()) {
                siblings(path, &next, depth - 1, out);
                out.push(next);
                break;
            }
        }
    }
}

/// Runs one file from its first step until it ends or has shown what it does.
fn run_file(path: &Path, dir: &Path) -> Verdict {
    let mut v = Verdict {
        class: "not loaded",
        cause: String::new(),
        step: String::new(),
        reached: 0,
        len: 0,
        minutes: 0,
        forced: 0,
        flags: Vec::new(),
        notes: BTreeSet::new(),
    };
    let raw = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            v.cause = e.to_string();
            return v;
        }
    };
    let cfg = match BotConfig::from_gbot_json(raw.trim_start_matches('\u{feff}')) {
        Ok(c) => c,
        Err(e) => {
            v.cause = format!("{e:?}").chars().take(120).collect();
            return v;
        }
    };
    v.len = cfg.commands.len();
    let mut more = Vec::new();
    siblings(path, &cfg, 4, &mut more);
    let all: Vec<&BotConfig> = std::iter::once(&cfg).chain(&more).collect();
    let plan = Arc::new(Plan::of(&all));
    v.notes = plan.notes.clone();
    std::fs::create_dir_all(dir).unwrap();

    let domain = Arc::new(Domain::default());
    domain.run(|| {
        let bot = Bot::new();
        let game = Game::new(plan);
        game.attach(&bot);
        bot.set_scripts_state_path(Some(dir.join("state.json")));
        *bot.state.room_id.write() = 17;
        *bot.state.room_number.write() = "42".into();
        if let Err(e) = bot.load_gbot_file(path) {
            v.cause = e;
            bot.shutdown();
            game.stop();
            return;
        }
        let mut state = ScriptsState::new_empty();
        state.grant_trade(&risk::analyze_gbot_from(&raw, path).approval_key);
        state.save(&dir.join("state.json")).unwrap();
        let watch = Arc::new(Watch {
            bot: Arc::downgrade(&bot),
            game: Arc::clone(&game),
            len: v.len,
            seen: Mutex::new(Seen { now: "0 start".into(), ..Seen::default() }),
        });
        *bot.runner.probe.write() = Some(Arc::clone(&watch) as Arc<dyn StepProbe>);
        clock::sleep(Duration::from_secs(1));
        if let Err(e) = bot.try_start_bot() {
            v.class = "not started";
            v.cause = e;
            bot.shutdown();
            game.stop();
            return;
        }
        let (start, real) = (clock::now(), Instant::now());
        let (mut moved, mut moved_at) = (game.progress(), start);
        loop {
            clock::sleep(Duration::from_millis(250));
            let now = clock::now();
            let mut seen = watch.seen.lock();
            watch.lines(&mut seen);
            watch.settle(&mut seen);
            if game.progress() != moved {
                (moved, moved_at) = (game.progress(), now);
            }
            let new_at = seen.new_at.unwrap_or(start);
            v.step.clone_from(&seen.now);
            if !bot.runner.is_running() {
                let last = bot.runner.runs().last();
                let (outcome, reason) =
                    last.map_or(("none".into(), String::new()), |r| (format!("{:?}", r.outcome), r.reason));
                v.class = match outcome.as_str() {
                    "Finished" => "finished",
                    _ if reason.contains("reached its Stop step") => "finished",
                    _ if reason.contains("stopped itself") => "finished",
                    "LoginFailed" | "Disconnected" => "logged out",
                    _ => "stopped with an error",
                };
                v.cause = format!("{outcome}: {reason}");
                break;
            }
            if seen.wraps >= WRAPS || seen.back >= WRAPS {
                v.class = "looped";
                break;
            }
            if now - moved_at.max(new_at) > IDLE {
                if seen.told_at.is_some_and(|t| now - t < Duration::from_secs(180)) {
                    v.class = "finished";
                    v.cause = "waits at its own message or sound".into();
                } else if seen.idle_since.is_some_and(|t| now - t > IDLE / 2) {
                    v.class = "finished";
                    v.cause = "rests in its own last loop".into();
                } else {
                    v.class = "stuck";
                    v.cause = "no kill, item, turn-in or new step for 15 minutes".into();
                    v.notes.extend(game.standing().into_iter().map(|s| format!("stands: {s}")));
                }
                break;
            }
            if now - new_at > SEEN || now - start > LIMIT {
                v.class = "looped in part";
                break;
            }
            if real.elapsed() > Duration::from_secs(150) {
                v.class = "too slow to judge";
                break;
            }
        }
        v.minutes = (clock::now() - start).as_secs() / 60;
        bot.stop_bot();
        *bot.runner.probe.write() = None;
        bot.shutdown();
        game.stop();
        let seen = watch.seen.lock();
        v.reached = seen.steps.iter().filter(|(d, _)| *d == 0).count();
        v.flags.clone_from(&seen.flags);
        v.notes.extend(game.strange().into_iter().map(|s| format!("sim: {s}")));
    });
    v.forced = domain.forced();
    v
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gbot")) {
            out.push(path);
        }
    }
    out.sort();
}

fn table(rows: &[(String, Verdict)]) -> String {
    use std::fmt::Write as _;
    let mut classes: BTreeMap<&str, usize> = BTreeMap::new();
    let mut clean = 0;
    let mut causes: BTreeMap<String, Vec<(&str, &str)>> = BTreeMap::new();
    for (file, v) in rows {
        *classes.entry(v.class).or_default() += 1;
        let ran = matches!(v.class, "finished" | "looped" | "looped in part");
        clean += usize::from(ran && v.flags.iter().all(|f| f.kind.starts_with("expected: ")));
        if !ran {
            causes.entry(format!("{}: {}", v.class, v.cause)).or_default().push((file, &v.step));
        }
        for f in &v.flags {
            causes.entry(f.kind.clone()).or_default().push((file, &f.step));
        }
    }
    let mut out = format!("{} files, {clean} ran with every checked step working.\n\n", rows.len());
    for (c, n) in &classes {
        let _ = writeln!(out, "- {c}: {n}");
    }
    out.push_str("\n| Files | Steps | Cause | Example |\n|---|---|---|---|\n");
    let mut causes: Vec<_> = causes
        .into_iter()
        .map(|(c, at)| (at.iter().map(|a| a.0).collect::<BTreeSet<_>>().len(), c, at))
        .collect();
    causes.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (n, cause, at) in causes {
        let (file, step) = at[0];
        let line = format!("{cause} | {file}, step {step}").replace('\n', " ");
        let _ = writeln!(out, "| {n} | {} | {line} |", at.len());
    }
    out
}

/// Removes one script's folder when its run is over, however it ends.
struct Clean(PathBuf);

impl Drop for Clean {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_small_script_runs_to_its_end_in_the_simulated_game() {
    let home = std::env::temp_dir().join(format!("gbot-small-{}", std::process::id()));
    let _clean = Clean(home.clone());
    std::fs::create_dir_all(&home).unwrap();
    let file = home.join("small.gbot");
    let steps = serde_json::json!({"BotDelay": 50, "Commands": {"$values": [
        {"$type": "CmdJoin", "Map": "testmap-1", "Cell": "r2", "Pad": "Left"},
        {"$type": "CmdKillFor", "Monster": "Test Imp", "ItemName": "Test Horn", "Quantity": "3"},
        {"$type": "CmdStop"},
    ]}});
    std::fs::write(&file, steps.to_string()).unwrap();
    let v = run_file(&file, &home.join("run"));
    assert_eq!(v.class, "finished", "{}", v.cause);
    assert_eq!(v.reached, 3);
    assert!(v.flags.is_empty());
}

#[test]
#[ignore = "reads a folder of scripts; see the module comment"]
fn gbot_sweep_all() {
    let dir = std::env::var_os("GBOT_SWEEP_DIR").map_or_else(
        || dirs::home_dir().unwrap().join("Documents/BeastQuest/Scripts/gbot"),
        PathBuf::from,
    );
    let only = std::env::var("GBOT_SWEEP_ONLY").unwrap_or_default();
    let mut list = Vec::new();
    files(&dir, &mut list);
    list.retain(|p| p.to_string_lossy().contains(&only));
    let temp = std::env::temp_dir().join(format!("gbot-sweep-{}", std::process::id()));
    let out = std::env::var_os("GBOT_SWEEP_OUT").map_or_else(|| temp.join("out"), PathBuf::from);
    std::fs::create_dir_all(&out).unwrap();
    let (next, rows) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = list.get(i) else { break };
                let short = path.strip_prefix(&dir).unwrap_or(path).display().to_string();
                let home = temp.join(i.to_string());
                let _clean = Clean(home.clone());
                let run = std::panic::AssertUnwindSafe(|| run_file(path, &home));
                let real = std::time::Instant::now();
                if let Ok(v) = std::panic::catch_unwind(run) {
                    println!("done {i}: {} s, {} forced, {}, {short}", real.elapsed().as_secs(), v.forced, v.class);
                    rows.lock().push((short, v));
                } else {
                    println!("panicked: {short}");
                }
            });
        }
    });
    let mut rows = rows.into_inner();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut tsv = String::from("file\tclass\tcause\tstep\treached\tsteps\tminutes\tforced\tflags\tnotes\n");
    for (file, v) in &rows {
        let flags: Vec<String> =
            v.flags.iter().map(|f| format!("{} @ {} ({})", f.kind, f.step, f.detail)).collect();
        let notes: Vec<&str> = v.notes.iter().map(String::as_str).collect();
        tsv.push_str(&format!(
            "{file}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            v.class,
            v.cause.replace(['\t', '\n'], " "),
            v.step,
            v.reached,
            v.len,
            v.minutes,
            v.forced,
            flags.join(" ;; "),
            notes.join(" ;; "),
        ));
    }
    std::fs::write(out.join("files.tsv"), tsv).unwrap();
    let text = table(&rows);
    std::fs::write(out.join("table.md"), &text).unwrap();
    println!("{}", text.lines().take(40).collect::<Vec<_>>().join("\n"));
    assert_eq!(rows.len(), list.len(), "a file is missing from the table");
}
