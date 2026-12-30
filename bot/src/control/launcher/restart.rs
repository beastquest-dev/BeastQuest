//! Bringing a C# run back after a disconnect or when it is stuck, or ending it with a plain reason.
//!
//! - Only with the run's "log in again" box on. Off: a disconnect ends the run, and a stuck run
//!   gets one map rejoin and then stops.
//! - A run that sold an item or spent AC is never started again (`changes`).
//! - Logins go through `relogin::bring_back` (the `.gbot` rule). Starts over are limited per run,
//!   per tab per hour, and only one may come from being stuck.
//! - Everything that ends a run (Stop, a closed tab, a ban, the box, the approval) is read before
//!   each login.

use super::*;
use crate::engine::progress::{ACTIVITY_WINDOW, DECLARED_WAIT_CAP, RECOVERIES_PER_HOUR, RECOVERIES_PER_RUN, RELOG_SPACING, WAITS_ON_PURPOSE_WINDOW};
use crate::script_library::gate::{CsCheck, check_cs_asked};
use crate::script_library::state::ScriptsState;
use std::hash::{DefaultHasher, Hash, Hasher};

/// The times the watch over a run works by.
#[derive(Clone, Copy, Debug)]
pub struct RestartTimes {
    /// How often the run is looked at.
    pub tick: Duration,
    /// Quiet this long is stuck.
    pub window: Duration,
    /// The same for a script the owner marked as waiting on purpose.
    pub long_window: Duration,
    /// The most declared waiting that stops the clock in one stuck spell.
    pub waiting_cap: Duration,
    /// At most one login for being stuck in this long, per tab.
    pub spacing: Duration,
    /// A trade or bank message this recent may still be waiting for its answer.
    pub trade_answer: Duration,
}

impl Default for RestartTimes {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(1),
            window: ACTIVITY_WINDOW,
            long_window: WAITS_ON_PURPOSE_WINDOW,
            waiting_cap: DECLARED_WAIT_CAP,
            spacing: RELOG_SPACING,
            trade_answer: Duration::from_secs(10),
        }
    }
}

/// Starts over that one run may make for being stuck.
const STUCK_RESTARTS: u32 = 1;
/// The helper's line for a long sleep: this, then the milliseconds.
pub(super) const SLEEP_MARKER: &str = "@@bq-sleep ";
/// The stop the app sends its own helper before starting over. It does not end the run.
pub(super) const INTERNAL_STOP: &str = "BeastQuest is bringing the script back";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    Lost,
    Stuck,
}

/// When a tab's automatic starts over happened: it outlives a run, so pressing Start again does
/// not clear the limits. An owner's own login or Start is never refused by it.
#[derive(Default)]
pub(super) struct TabHistory {
    starts: VecDeque<Instant>,
    last_stuck: Option<Instant>,
}

impl TabHistory {
    /// Takes one start over, or says which limit refuses it.
    fn take(&mut self, why: Why, now: Instant, spacing: Duration) -> Result<(), String> {
        while self.starts.front().is_some_and(|t| now.saturating_duration_since(*t) >= Duration::from_secs(3600)) {
            self.starts.pop_front();
        }
        if self.starts.len() >= RECOVERIES_PER_HOUR {
            return Err(format!("this tab already started over {RECOVERIES_PER_HOUR} times in the last hour"));
        }
        if why == Why::Stuck {
            if self.last_stuck.is_some_and(|t| now.saturating_duration_since(t) < spacing) {
                return Err(format!("it already logged in again for being stuck in the last {} minutes", spacing.as_secs() / 60));
            }
            self.last_stuck = Some(now);
        }
        self.starts.push_back(now);
        Ok(())
    }
}

/// What counts as the run getting something done. The script's own commands do not.
#[derive(Clone, PartialEq)]
struct Sample {
    kills: u64,
    drops: u64,
    xp: i64,
    gold: i64,
    quests: u64,
    signals: crate::network::handlers::progress_signals::SignalCounts,
    map: String,
    cell: String,
    bag: u64,
}

fn sample(bot: &Bot) -> Sample {
    let (xp, gold, map, cell) = bot.read_player(|p| (p.xp, p.gold, p.map.clone(), p.cell.clone()));
    let mut bag = DefaultHasher::new();
    for item in bot.state.inventory.read().iter().chain(bot.state.temp_inventory.read().iter()) {
        (item.id, item.qty).hash(&mut bag);
    }
    let mut signals = bot.progress.signals().counts();
    // Dying again and again, or hitting a monster that never goes lower, is not progress.
    signals.deaths = 0;
    signals.own_hits = 0;
    Sample {
        kills: bot.state.kill_count(),
        drops: bot.state.drop_count(),
        xp,
        gold,
        quests: crate::engine::progress::quest_marks(&bot.state),
        signals,
        map,
        cell,
        bag: bag.finish(),
    }
}

/// How long a run has been quiet.
pub(super) struct Quiet {
    quiet: Duration,
    last: Instant,
    seen: Option<Sample>,
    /// The lowest HP seen for each monster fought here.
    lows: HashMap<i32, i32>,
    /// Declared waiting used in this stuck spell, and what is left of the current one.
    waited: Duration,
    hold: Duration,
    rejoined: bool,
}

impl Quiet {
    pub(super) fn new(now: Instant) -> Self {
        Self { quiet: Duration::ZERO, last: now, seen: None, lows: HashMap::new(), waited: Duration::ZERO, hold: Duration::ZERO, rejoined: false }
    }

    /// The helper said its script sleeps this long.
    fn declared(&mut self, wait: Duration, cap: Duration) {
        let more = wait.min(cap.saturating_sub(self.waited));
        self.waited += more;
        self.hold = more;
    }

    /// Takes in one look; `target` is the fought monster and its HP.
    fn look(&mut self, seen: Sample, target: Option<(i32, i32)>, now: Instant, clock_stopped: bool) {
        let step = now.saturating_duration_since(std::mem::replace(&mut self.last, now));
        let moved = self.seen.as_ref().is_some_and(|old| *old != seen);
        if self.seen.as_ref().is_some_and(|old| old.kills != seen.kills || old.map != seen.map || old.cell != seen.cell) {
            self.lows.clear();
        }
        let lower = target.is_some_and(|(id, hp)| match self.lows.get_mut(&id) {
            Some(low) if hp < *low => {
                *low = hp;
                true
            }
            Some(_) => false,
            None => {
                self.lows.insert(id, hp);
                false
            }
        });
        self.seen = Some(seen);
        if moved || lower {
            self.quiet = Duration::ZERO;
            self.waited = Duration::ZERO;
            self.hold = Duration::ZERO;
            self.rejoined = false;
        } else if !self.hold.is_zero() {
            let used = step.min(self.hold);
            self.hold -= used;
            if !clock_stopped {
                self.quiet += step - used;
            }
        } else if !clock_stopped {
            self.quiet += step;
        }
    }

    /// The map was joined again: the travel is not progress.
    fn rejoined(&mut self, now: Instant) {
        self.rejoined = true;
        self.quiet = Duration::ZERO;
        self.seen = None;
        self.last = now;
    }
}

/// Whether the owner's grant still covers what this run was approved with, and what to say if it
/// no longer trades. A run that started without being asked about needs no approval to restart.
fn still_approved(bot: &Bot, run: &Run) -> Option<(bool, &'static str)> {
    if !run.asked {
        return Some((true, ""));
    }
    let record = &run.approved;
    let state = ScriptsState::load(&bot.scripts_state_path()).ok()?;
    match check_cs_asked(&state, record) {
        CsCheck::Approved { may_trade, trade_dropped, .. } => {
            let grant = state.cs_trade_grants.get(&record.main_sha256).filter(|_| trade_dropped);
            let why = grant.map_or("Trading is off because its permission was taken back.", |g| g.why_off());
            Some((may_trade, why))
        }
        _ => None,
    }
}

fn external_stop(run: &Run) -> bool {
    run.stop_reason.lock().is_some()
}

/// Asks this helper to end so the run can be brought back (or ended).
fn bring_down(run: &Run, proc: &Proc, why: Why, grace: Duration) {
    let mut w = proc.why.lock();
    if w.is_some() {
        return;
    }
    *w = Some(why);
    drop(w);
    proc.kill_within(grace);
    if let Some(bot) = run.bot.upgrade() {
        bot.events
            .publish(EventKind::ScriptStopRequested, || serde_json::json!({"reason": INTERNAL_STOP, "by": "restart"}));
    }
}

fn pause(run: &Run, until: impl Fn() -> bool, limit: Duration) -> bool {
    let start = Instant::now();
    loop {
        if until() {
            return true;
        }
        if start.elapsed() >= limit || external_stop(run) {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

/// Joins the same map, room, cell and pad again, by way of a fresh room so the map reloads.
fn rejoin(run: &Run, bot: &Bot) {
    use crate::host::FlashArg;
    let Some(flash) = bot.flash() else { return };
    let (map, cell, pad) = bot.read_player(|p| (p.map.clone(), p.cell.clone(), p.pad.clone()));
    let base = map.split('-').next().unwrap_or("").trim().to_string();
    let number = bot.state.room_number();
    if base.is_empty() {
        return;
    }
    run.log("Nothing happened for a while. Joining the map again.");
    let join = |room: &str| {
        let target = format!("{base}-{room}");
        let _ = flash.call_bool("joinMap", &[FlashArg::from(target.as_str()), FlashArg::from(cell.as_str()), FlashArg::from(pad.as_str())]);
        pause(run, || bot.state.room_number() == room && !bot.read_player(|p| p.map_loading), Duration::from_secs(if cfg!(test) { 1 } else { 20 }));
    };
    let fresh = crate::commands::map::normalize_join_map(&format!("{base}-new"));
    let fresh = fresh.rsplit('-').next().unwrap_or("").to_string();
    join(&fresh);
    if number.parse::<u32>().is_ok() {
        join(&number);
    }
}

/// One look at a running helper: a lost game or a stuck script brings it down.
fn check(launcher: &HelperLauncher, run: &Run, proc: &Proc, quiet: &mut Quiet) {
    if external_stop(run) || proc.why.lock().is_some() {
        return;
    }
    let Some(bot) = run.bot.upgrade() else { return };
    let grace = launcher.config.stop_grace;
    if !bot.is_logged_in() {
        run.log("The game logged out. Stopping the script.");
        bring_down(run, proc, Why::Lost, grace);
        return;
    }
    let times = launcher.config.restart;
    let now = Instant::now();
    for ms in std::mem::take(&mut *proc.slept.lock()) {
        quiet.declared(Duration::from_millis(ms), times.waiting_cap);
    }
    if now.saturating_duration_since(quiet.last) < times.tick {
        return;
    }
    let (loading, alive, target) = bot.read_player(|p| {
        let target = (p.target_mon_map_id > 0 && p.target_hp > 0).then_some((p.target_mon_map_id, p.target_hp));
        (p.map_loading, p.alive, target)
    });
    let asking = crate::control::prompt::pending(&bot).is_some();
    let stopped = !proc.signals.running.load(Ordering::Acquire) || loading || asking;
    quiet.look(sample(&bot), target, now, stopped);
    let window = if run.waits_on_purpose { times.long_window } else { times.window };
    if stopped || quiet.quiet < window {
        return;
    }
    if !quiet.rejoined {
        // Never while dead or while a trade or bank message may be waiting for its answer.
        if alive && !run.items.waiting(times.trade_answer) {
            rejoin(run, &bot);
            quiet.rejoined(Instant::now());
        }
        return;
    }
    run.log(format!("Stuck: nothing happened for {} minutes, also after joining the map again.", window.as_secs() / 60));
    bring_down(run, proc, Why::Stuck, grace);
}

/// Waits for one helper to end. When its deadline passes: closes its control connection, then
/// kills it by id, its group, and every process below it that was seen. When it ends on its own,
/// whatever it left behind in its group or below it is killed too.
fn wait_for_helper(launcher: &Weak<HelperLauncher>, run: &Arc<Run>, proc: &Arc<Proc>, child: &mut Child) -> Option<ExitStatus> {
    let mut quiet = Quiet::new(Instant::now());
    loop {
        proc.track_descendants();
        if exited_unreaped(proc.pid) {
            break;
        }
        let due = proc.kill_at.lock().is_some_and(|at| Instant::now() >= at);
        if due && !proc.killed.swap(true, Ordering::AcqRel) {
            if let Some(server) = run.server.upgrade() {
                server.close_helper_connections(run.tab);
            }
            proc.kill_everything(true);
        }
        if let Some(launcher) = launcher.upgrade() {
            check(&launcher, run, proc, &mut quiet);
        }
        std::thread::sleep(POLL);
    }
    // The leader has exited but is not reaped, so its group id is still its own.
    proc.kill_everything(false);
    let status = proc.reap(child);
    // Signalling a group after the reap is safe only while someone is still in it (an id in use
    // as a group id is never handed out again).
    if crate::control::launcher::proc::group_has_members(proc.pid) {
        // SAFETY: the group still has members, so the id still names this group.
        unsafe {
            libc::killpg(proc.pid, libc::SIGKILL);
        }
    }
    status
}

/// What comes after a helper ended.
enum Next {
    Again(Arc<Proc>, Child),
    /// The run is over; with a reason of its own when the helper's exit does not say it.
    Over(Option<(RunOutcome, String)>),
}

impl HelperLauncher {
    fn after(&self, run: &Arc<Run>, proc: &Proc) -> Next {
        if external_stop(run) {
            return Next::Over(None);
        }
        let Some(bot) = run.bot.upgrade() else { return Next::Over(None) };
        let why = match *proc.why.lock() {
            Some(why) => why,
            None if !bot.is_logged_in() => Why::Lost,
            None => return Next::Over(None),
        };
        let (outcome, what) = match why {
            Why::Lost => (RunOutcome::Disconnected, "The game logged out, so the script stopped."),
            Why::Stuck => (RunOutcome::StallGaveUp, "The script was stuck, so it stopped."),
        };
        let end = |more: String| Next::Over(Some((outcome, format!("{what}{more}"))));
        let items_changed = |changed: String| format!(" It was not started again: {changed} (a hand click counts).");
        if !run.relogin.load(Ordering::Acquire) {
            return end(String::new());
        }
        // A buy outside the open shop still shows as a lower balance (skipped while logged out).
        run.items.check_balance(&bot.state);
        if let Some(changed) = run.items.changed() {
            return end(items_changed(changed));
        }
        let restarts = run.restarts.load(Ordering::Acquire);
        if restarts >= RECOVERIES_PER_RUN {
            return end(format!(" It was not started again: this run already started over {RECOVERIES_PER_RUN} times."));
        }
        if why == Why::Stuck && run.stuck_restarts.load(Ordering::Acquire) >= STUCK_RESTARTS {
            return end(" It already started over once for being stuck.".into());
        }
        if let Err(e) = self.verify(&run.start) {
            return end(format!(" It was not started again: {e}"));
        }
        let go_on = || {
            !external_stop(run)
                && run.relogin.load(Ordering::Acquire)
                && !bot.runner.is_running()
                && still_approved(&bot, run).is_some()
        };
        // Why a login or a start was given up, when it was not the owner's Stop.
        let gave_up = || match () {
            () if external_stop(run) => Next::Over(None),
            () if !run.relogin.load(Ordering::Acquire) => end(" \"Log in again\" was turned off.".into()),
            () if bot.runner.is_running() => end(" A bot started on this tab.".into()),
            () => match run.items.changed() {
                Some(changed) => end(items_changed(changed)),
                None => end(" The script's approval was withdrawn.".into()),
            },
        };
        if !go_on() {
            return gave_up();
        }
        if let Err(limit) = self.history.lock().entry(run.tab).or_default().take(why, Instant::now(), self.config.restart.spacing) {
            return end(format!(" It was not started again: {limit}."));
        }
        if let Err(denied) = run.permit.ask_login() {
            return end(format!(" {denied}"));
        }
        *run.phase.lock() = Some(SkuaRunState::LoggingInAgain);
        run.log("Logging in again.");
        if why == Why::Stuck {
            use crate::control::relogin_cmd::{LogoutAnswer, ask_logout};
            // A logout that cannot happen is said at once, and no login goes out. One the game
            // threw on is waited on: it may have logged out all the same.
            let answer = bot.flash().map_or(LogoutAnswer::Taken, |flash| ask_logout(&flash));
            if let LogoutAnswer::Refused(why) = &answer {
                return end(format!(" Logout failed: {why}."));
            }
            if !pause(run, || !bot.is_logged_in(), Duration::from_secs(if cfg!(test) { 1 } else { 10 })) {
                return if external_stop(run) {
                    Next::Over(None)
                } else if let LogoutAnswer::Threw(why) = answer {
                    end(format!(" Logout failed: {why}."))
                } else {
                    end(" The game did not log out.".into())
                };
            }
        }
        match crate::engine::relogin::bring_back_unless_refused(&bot, "", Duration::ZERO, &go_on, &run.permit) {
            crate::engine::relogin::Return::Back => {}
            crate::engine::relogin::Return::Stopped => return gave_up(),
            crate::engine::relogin::Return::GaveUp(e) => return end(format!(" {e}")),
        }
        // The grant was for one character: another one, or none yet, ends the run here.
        if let Err(denied) = run.permit.alive(&bot.state.username_lower()) {
            return end(format!(" {denied}"));
        }
        run.record.note_relog();
        // Asked again around the start: a hand click during the login counts too.
        let go_on = || {
            run.items.check_balance(&bot.state);
            go_on() && run.items.changed().is_none() && run.permit.alive(&bot.state.username_lower()).is_ok()
        };
        if !go_on() {
            return gave_up();
        }
        // The file and the grant are read again right before the start.
        let checked = match self.verify(&run.start) {
            Ok(c) => c,
            Err(e) => return end(format!(" It was not started again: {e}")),
        };
        self.at("verified");
        let (may_trade, why_off) = match still_approved(&bot, run) {
            Some((granted, why)) => (run.start.may_trade && granted, why),
            None => return gave_up(),
        };
        // Held until the run points at the new helper.
        let starting = self.starting.lock();
        match self.spawn(&bot, checked, run.tab, &run.start, may_trade, &run.permit, &go_on) {
            Ok((proc, mut child)) => {
                let n = run.restarts.fetch_add(1, Ordering::AcqRel) + 1;
                if why == Why::Stuck {
                    run.stuck_restarts.fetch_add(1, Ordering::AcqRel);
                    run.record.note_recovery();
                }
                *run.phase.lock() = Some(SkuaRunState::StartingAgain(n));
                run.log(format!("Starting the script again from the top ({n} of {RECOVERIES_PER_RUN})."));
                if run.start.may_trade && !may_trade {
                    run.log(why_off.to_string());
                }
                self.at("registering");
                *run.proc.lock() = Arc::clone(&proc);
                drop(starting);
                self.at("registered");
                if !go_on() {
                    proc.kill_everything(true);
                    let status = proc.reap(&mut child);
                    run.clean_up(&proc, status);
                    return gave_up();
                }
                read_from(run, &proc, child, |child| Next::Again(proc.clone(), child))
            }
            Err(e) => {
                if go_on() {
                    end(format!(" It was not started again: {e}"))
                } else {
                    gave_up()
                }
            }
        }
    }
}

/// The run's own thread: one helper after another until the run is over.
pub(super) fn watch(launcher: Weak<HelperLauncher>, run: Arc<Run>, mut proc: Arc<Proc>, mut child: Child) {
    loop {
        let status = wait_for_helper(&launcher, &run, &proc, &mut child);
        run.drain(&proc);
        let next = match launcher.upgrade() {
            Some(l) => l.after(&run, &proc),
            None => Next::Over(None),
        };
        match next {
            Next::Again(p, c) => {
                run.clean_up(&proc, status);
                (proc, child) = (p, c);
            }
            Next::Over(own) => {
                run.finish(&proc, status, own);
                return;
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn seen(kills: u64) -> Sample {
        Sample { kills, drops: 0, xp: 0, gold: 0, quests: 0, signals: Default::default(), map: "m".into(), cell: "c".into(), bag: 0 }
    }

    const STEP: Duration = Duration::from_secs(60);

    #[test]
    fn a_monster_going_lower_is_activity_and_one_that_heals_back_is_not() {
        let t0 = Instant::now();
        let mut q = Quiet::new(t0);
        for (i, hp) in [900, 800, 700, 600].into_iter().enumerate() {
            q.look(seen(0), Some((1, hp)), t0 + STEP * (i as u32 + 1), false);
        }
        assert_eq!(q.quiet, Duration::ZERO);
        for (i, hp) in [900, 700, 600, 800].into_iter().enumerate() {
            q.look(seen(0), Some((1, hp)), t0 + STEP * (i as u32 + 5), false);
        }
        assert_eq!(q.quiet, STEP * 4);
        q.look(seen(1), None, t0 + STEP * 9, false);
        assert_eq!(q.quiet, Duration::ZERO);
    }

    #[test]
    fn a_stopped_clock_and_declared_waits_do_not_count_and_waits_are_capped_per_spell() {
        let t0 = Instant::now();
        let mut q = Quiet::new(t0);
        q.look(seen(0), None, t0 + STEP, true);
        assert_eq!(q.quiet, Duration::ZERO);
        let cap = STEP * 30;
        q.declared(STEP * 25, cap);
        q.look(seen(0), None, t0 + STEP * 26, false);
        assert_eq!(q.quiet, Duration::ZERO);
        // A loop of markers: only 5 minutes of the cap are left.
        q.declared(STEP * 25, cap);
        q.look(seen(0), None, t0 + STEP * 51, false);
        assert_eq!(q.quiet, STEP * 20);
        q.declared(STEP * 25, cap);
        q.look(seen(0), None, t0 + STEP * 52, false);
        assert_eq!(q.quiet, STEP * 21);
    }

    #[test]
    fn stuck_logins_are_spaced_per_tab() {
        let mut h = TabHistory::default();
        let t0 = Instant::now();
        assert!(h.take(Why::Stuck, t0, STEP * 20).is_ok());
        assert!(h.take(Why::Stuck, t0 + STEP * 19, STEP * 20).is_err());
        assert!(h.take(Why::Lost, t0 + STEP * 19, STEP * 20).is_ok());
        assert!(h.take(Why::Stuck, t0 + STEP * 21, STEP * 20).is_ok());
    }
}
