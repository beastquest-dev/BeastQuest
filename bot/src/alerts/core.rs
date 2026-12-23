//! What to send, when, and what to do with each answer. No network, thread or clock in here: the
//! caller passes the time and carries out one [`Job`] at a time.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::send::{Outcome, Target};
use super::{AlertSettings, Identity, TabId, View, address::Webhook, text};
use crate::engine::run_record::Scrubber;

const QUEUE_MAX: usize = 50;
const RUNS_MAX: usize = 32;
const NOTES_MAX: usize = 50;
const FINALS_REMEMBERED: usize = 200;
/// The same routine news from one tab is told once in this time.
const REPEAT_AFTER: Duration = Duration::from_secs(10 * 60);
/// News that could not be sent for this long is no longer news. The end of a run is kept longer.
const ROUTINE_LIFE: Duration = Duration::from_secs(3600);
const FINAL_LIFE: Duration = Duration::from_secs(24 * 3600);
const ROUTINE_TRIES: u32 = 3;
const RETRY_MAX: Duration = Duration::from_secs(300);
const ROUTE_RETRY: Duration = Duration::from_secs(15);
/// A message this late says when it happened.
const LATE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug)]
pub(super) struct Pace {
    /// Least time between two requests. Discord allows about 30 a minute in one channel.
    pub gap: Duration,
    /// Least time between two edits of a status message when only its numbers changed.
    pub status_every: Duration,
    pub retry: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self { gap: Duration::from_secs(2), status_every: Duration::from_secs(30), retry: Duration::from_secs(5) }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Clock {
    pub at: Instant,
    pub unix: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Stopped,
    Finished,
    Stalled,
    Relogin,
    Drop,
    Goal,
}

/// Something that happened in a tab.
#[derive(Clone, Debug)]
pub(super) enum Input {
    Started { run: String, name: String },
    Stopped(Value),
    Stalled { reason: String },
    Recovered { relog: bool },
    Logout,
    Login,
    Drops(Vec<String>),
    Goal { run: String, what: String },
    /// Numbers since the last one, and the newest phase.
    Moved { kills: u64, drops: u64, phase: Option<String> },
    TabClosed,
}

struct Msg {
    seq: u64,
    kind: Kind,
    run: Option<String>,
    is_final: bool,
    title: &'static str,
    lines: Vec<String>,
    who: Identity,
    made: Clock,
    tries: u32,
    not_before: Instant,
}

/// The one status message of a run.
struct Status {
    id: Option<String>,
    changed: bool,
    urgent: bool,
    last: Option<Instant>,
    tries: u32,
    not_before: Instant,
}

struct Run {
    tab: TabId,
    id: String,
    name: String,
    who: Identity,
    started: Instant,
    kills: u64,
    drops: u64,
    state: String,
    phase: Option<String>,
    goal: Option<String>,
    /// Seconds the run took, once it is over.
    ended: Option<u64>,
    status: Option<Status>,
}

#[derive(Default)]
struct Tab {
    /// A goal of the run going on was told, so its end need not say it again.
    goal_told: bool,
    scrub: Scrubber,
    logged_out: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum What {
    Msg(u64),
    Status(String),
    Test,
}

/// One request to make. Its result goes back through [`Core::done`].
pub(super) struct Job {
    pub hook: Webhook,
    pub target: Target,
    pub body: Vec<u8>,
    what: What,
    /// Which webhook it was made for: a late answer says nothing about a newer one.
    generation: u64,
}

pub(super) enum Step {
    Send(Job),
    /// Nothing to do for this long, or until something happens.
    Wait(Option<Duration>),
}

pub(super) struct Core {
    pace: Pace,
    settings: AlertSettings,
    hook: Option<Webhook>,
    generation: u64,
    /// Goes up each time everything waiting is forgotten: news from before that is not told.
    era: u64,
    dead: bool,
    test: bool,
    tested: bool,
    tabs: HashMap<TabId, Tab>,
    runs: Vec<Run>,
    queue: VecDeque<Msg>,
    seq: u64,
    told: HashMap<(TabId, Kind, String), Instant>,
    finals: VecDeque<String>,
    /// Nothing at all is sent before this.
    quiet_until: Option<Instant>,
    /// The same for webhooks used before, by ID: taking one away and back does not end its wait.
    waits: HashMap<String, Instant>,
    route_down: bool,
    notes: VecDeque<String>,
}

impl Core {
    pub fn new(pace: Pace) -> Self {
        Self {
            pace,
            settings: AlertSettings::default(),
            hook: None,
            generation: 0,
            era: 0,
            dead: false,
            test: false,
            tested: false,
            tabs: HashMap::new(),
            runs: Vec::new(),
            queue: VecDeque::new(),
            seq: 0,
            told: HashMap::new(),
            finals: VecDeque::new(),
            quiet_until: None,
            waits: HashMap::new(),
            route_down: false,
            notes: VecDeque::new(),
        }
    }

    // ------------------------------------------------------------------ settings

    pub fn set_settings(&mut self, settings: AlertSettings) {
        if self.settings.on && !settings.on && std::mem::take(&mut self.test) {
            self.note("Test canceled: alerts were turned off.".into());
        }
        // A waiting message was worded under the old choice of names and drops: it goes unsent.
        let chosen = |s: &AlertSettings| (s.show_character, s.show_account, s.show_server, s.drop_names.clone());
        if chosen(&self.settings) != chosen(&settings) {
            self.queue.clear();
        }
        self.settings = settings;
        if !self.settings.goals {
            self.tabs.values_mut().for_each(|t| t.goal_told = false);
        }
        if !self.settings.on {
            self.forget();
        }
        let s = &self.settings;
        self.queue.retain(|m| wanted(s, m.kind));
        if !s.live_status {
            self.runs.iter_mut().for_each(|r| r.status = None);
        }
    }

    /// Another address, or none. Nothing meant for the old one is sent to the new one.
    pub fn set_webhook(&mut self, hook: Option<Webhook>) {
        if self.hook == hook && !self.dead {
            return;
        }
        if let Some((old, until)) = self.hook.take().zip(self.quiet_until.take()) {
            self.waits.insert(old.id().into(), until);
        }
        self.quiet_until = hook.as_ref().and_then(|h| self.waits.remove(h.id()));
        self.hook = hook;
        self.generation += 1;
        self.dead = false;
        self.tested = false;
        self.test = false;
        self.forget();
    }

    fn forget(&mut self) {
        self.queue.clear();
        self.runs.clear();
        self.told.clear();
        self.tabs.values_mut().for_each(|t| t.goal_told = false);
        self.era += 1;
    }

    pub fn era(&self) -> u64 {
        self.era
    }

    pub fn settings(&self) -> &AlertSettings {
        &self.settings
    }

    /// Whether anything that happens would be told.
    pub fn listening(&self) -> bool {
        self.settings.on && self.hook.is_some() && !self.dead
    }

    pub fn ask_test(&mut self) -> Result<(), &'static str> {
        if self.hook.is_none() {
            return Err("Paste a webhook address first.");
        }
        if self.dead {
            return Err(GONE);
        }
        self.test = true;
        Ok(())
    }

    pub fn idle(&self) -> bool {
        !self.test && self.queue.is_empty() && !self.runs.iter().any(|r| r.status.as_ref().is_some_and(|s| s.changed))
    }

    pub fn view(&self, now: Instant) -> View {
        View {
            webhook: self.hook.as_ref().map(Webhook::masked),
            stopped_by_discord: self.dead.then(|| GONE.to_string()),
            tested: self.tested,
            testing: self.test,
            waiting: self.queue.len(),
            wait: self.quiet_until.and_then(|t| t.checked_duration_since(now)).filter(|d| *d > self.pace.gap),
            route_down: self.route_down,
            notes: self.notes.iter().cloned().collect(),
        }
    }

    fn note(&mut self, text: String) {
        if self.notes.back() == Some(&text) {
            return;
        }
        if self.notes.len() >= NOTES_MAX {
            self.notes.pop_front();
        }
        self.notes.push_back(text);
    }

    // ------------------------------------------------------------------ what happened

    pub fn input(&mut self, tab: TabId, who: Identity, input: Input, now: Clock) {
        if !self.listening() {
            return;
        }
        // Names seen in this tab stay cut, also after a logout has cleared them.
        let scrub = {
            let t = self.tabs.entry(tab).or_default();
            t.scrub.merge(&who.scrubber());
            t.scrub.clone()
        };
        match input {
            Input::Started { run, name } => self.started(tab, who, &scrub, run, &name, now),
            Input::Stopped(record) => self.stopped(tab, who, &scrub, &record, now),
            Input::Stalled { reason } => {
                self.state(tab, "Stalled");
                let lines = vec![self.script_line(tab), format!("Reason: {}", text::plain(&scrub, &reason, 300))];
                self.tell(tab, who, Kind::Stalled, "Stalled", lines, String::new(), now);
            }
            Input::Recovered { relog } => {
                self.state(tab, "Running");
                if relog {
                    self.logged_in_again(tab, who, now);
                }
            }
            Input::Logout => {
                if self.active(tab).is_some() {
                    self.tabs.entry(tab).or_default().logged_out = true;
                    self.state(tab, "Logged out");
                }
            }
            Input::Login => {
                if std::mem::take(&mut self.tabs.entry(tab).or_default().logged_out) && self.active(tab).is_some() {
                    self.state(tab, "Running");
                    self.logged_in_again(tab, who, now);
                }
            }
            Input::Drops(names) => {
                for name in names {
                    let key = name.trim().to_lowercase();
                    if self.settings.drop_names.iter().any(|n| n.trim().to_lowercase() == key) {
                        let lines = vec![format!("Item: {}", text::plain(&scrub, &name, 80)), self.script_line(tab)];
                        self.tell(tab, who.clone(), Kind::Drop, "Drop", lines, key, now);
                    }
                }
            }
            Input::Goal { run, what } => {
                let lines = vec![text::plain(&scrub, &what, 200), self.script_line(tab)];
                // Once per run, however soon the next run gets there.
                let queued = self.tell(tab, who, Kind::Goal, "Goal reached", lines, format!("{run}\n{what}"), now);
                self.tabs.entry(tab).or_default().goal_told |= queued;
            }
            Input::Moved { kills, drops, phase } => {
                if let Some(r) = self.active(tab) {
                    let phase = phase.map(|p| text::plain(&scrub, &p, 120));
                    let changed = kills + drops > 0 || (phase.is_some() && phase != r.phase);
                    r.kills += kills;
                    r.drops += drops;
                    if phase.is_some() {
                        r.phase = phase;
                    }
                    if let Some(s) = r.status.as_mut().filter(|_| changed) {
                        s.changed = true;
                    }
                }
            }
            Input::TabClosed => {
                self.end_run(tab, "Tab closed", None, None, now);
                self.tabs.remove(&tab);
                self.told.retain(|(t, ..), _| *t != tab);
            }
        }
    }

    fn active(&mut self, tab: TabId) -> Option<&mut Run> {
        self.runs.iter_mut().find(|r| r.tab == tab && r.ended.is_none())
    }

    fn script_line(&mut self, tab: TabId) -> String {
        self.active(tab).map_or(String::new(), |r| format!("Script: {}", r.name))
    }

    fn state(&mut self, tab: TabId, state: &str) {
        if let Some(r) = self.active(tab)
            && r.state != state
        {
            r.state = state.into();
            if let Some(s) = r.status.as_mut() {
                (s.changed, s.urgent) = (true, true);
            }
        }
    }

    fn started(&mut self, tab: TabId, who: Identity, scrub: &Scrubber, id: String, name: &str, now: Clock) {
        self.end_run(tab, "Stopped", None, None, now);
        let t = self.tabs.entry(tab).or_default();
        (t.logged_out, t.goal_told) = (false, false);
        if self.runs.len() >= RUNS_MAX {
            let oldest = self.runs.iter().position(|r| r.ended.is_some()).unwrap_or(0);
            self.runs.remove(oldest);
        }
        self.runs.push(Run {
            tab,
            id,
            name: text::plain(scrub, name, 80),
            who,
            started: now.at,
            kills: 0,
            drops: 0,
            state: "Running".into(),
            phase: None,
            goal: None,
            ended: None,
            status: self.settings.live_status.then_some(Status {
                id: None,
                changed: true,
                urgent: true,
                last: None,
                tries: 0,
                not_before: now.at,
            }),
        });
    }

    fn end_run(&mut self, tab: TabId, state: &str, record: Option<&Value>, goal: Option<String>, now: Clock) {
        let Some(r) = self.active(tab) else { return };
        let total = |key: &str, seen: u64| record.and_then(|v| v["totals"][key].as_u64()).unwrap_or(seen);
        (r.kills, r.drops) = (total("kills", r.kills), total("drops", r.drops));
        r.ended = Some(
            record
                .and_then(|v| v["duration_s"].as_u64())
                .unwrap_or_else(|| now.at.saturating_duration_since(r.started).as_secs()),
        );
        r.state = state.into();
        r.goal = goal;
        r.phase = None;
        if let Some(s) = r.status.as_mut() {
            (s.changed, s.urgent) = (true, true);
        }
        self.runs.retain(|r| r.ended.is_none() || r.status.is_some());
    }

    fn stopped(&mut self, tab: TabId, who: Identity, scrub: &Scrubber, v: &Value, now: Clock) {
        let outcome = v["outcome"].as_str().unwrap_or("error");
        let run = v["run_id"].as_str().unwrap_or("").to_string();
        let t = &v["totals"];
        let goal = t["goal_have"].as_i64().zip(t["goal_need"].as_i64()).filter(|g| g.1 > 0);
        let goal_text = goal.map(|(have, need)| format!("{have} of {need}"));
        let title = match outcome {
            "finished" => "Finished",
            "stall_gave_up" => "Gave up",
            "needs_you" => "Needs you",
            "error" | "login_failed" => "Failed",
            "refused" => "Did not start",
            _ => "Stopped",
        };
        let goal_told = self.tabs.get(&tab).is_some_and(|t| t.goal_told);
        // A refused start never ran, so it ends no run.
        if outcome != "refused" {
            self.end_run(tab, title, Some(v), goal_text.clone(), now);
            self.tabs.entry(tab).or_default().logged_out = false;
        }
        // The owner was there: they pressed Stop, or saw the refusal.
        if outcome == "stopped_by_owner" || (outcome == "refused" && v["origin"] == "owner") {
            return;
        }
        let kind = match outcome {
            "finished" if self.settings.finished => Kind::Finished,
            "finished" if goal.is_some_and(|(have, need)| have >= need) && !goal_told => Kind::Goal,
            "finished" => return,
            _ => Kind::Stopped,
        };
        if !wanted(&self.settings, kind) || self.finals.contains(&run) {
            return;
        }
        if self.finals.len() >= FINALS_REMEMBERED {
            self.finals.pop_front();
        }
        self.finals.push_back(run.clone());
        let mut lines = vec![format!("Script: {}", text::plain(scrub, v["name"].as_str().unwrap_or(""), 80))];
        if kind == Kind::Stopped {
            lines.push(format!("Reason: {}", text::plain(scrub, v["reason"].as_str().unwrap_or(""), 300)));
        }
        if outcome != "refused" {
            let n = |v: &Value| v.as_u64().unwrap_or(0);
            let time = text::duration(n(&v["duration_s"]));
            lines.push(format!("Time: {time}, kills: {}, drops: {}", n(&t["kills"]), n(&t["drops"])));
        }
        lines.extend(goal_text.map(|g| format!("Goal: {g}")));
        // The end says it all: a stall of the same run still waiting to be sent is old news.
        self.queue.retain(|m| m.kind != Kind::Stalled || m.run.as_ref() != Some(&run));
        let title = if kind == Kind::Goal { "Goal reached" } else { title };
        self.push(who, kind, title, lines, Some(run), true, now);
    }

    fn logged_in_again(&mut self, tab: TabId, who: Identity, now: Clock) {
        let lines = vec![self.script_line(tab)];
        self.tell(tab, who, Kind::Relogin, "Logged in again", lines, String::new(), now);
    }

    /// Routine news: only what is ticked, and not the same again within ten minutes. Says whether
    /// it was put in the queue.
    #[allow(clippy::too_many_arguments)]
    fn tell(
        &mut self,
        tab: TabId,
        who: Identity,
        kind: Kind,
        title: &'static str,
        lines: Vec<String>,
        detail: String,
        now: Clock,
    ) -> bool {
        if !wanted(&self.settings, kind) {
            return false;
        }
        self.told.retain(|_, at| now.at.saturating_duration_since(*at) < REPEAT_AFTER);
        if self.told.insert((tab, kind, detail.clone()), now.at).is_some_and(|before| {
            // Told already: keep the first time, so steady repeats are told every ten minutes.
            self.told.insert((tab, kind, detail), before);
            true
        }) {
            return false;
        }
        let run = self.active(tab).map(|r| r.id.clone());
        self.push(who, kind, title, lines, run, false, now);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        who: Identity,
        kind: Kind,
        title: &'static str,
        mut lines: Vec<String>,
        run: Option<String>,
        is_final: bool,
        now: Clock,
    ) {
        lines.retain(|l| !l.is_empty());
        if self.queue.len() >= QUEUE_MAX {
            let oldest = self.queue.iter().position(|m| !m.is_final).unwrap_or(0);
            self.queue.remove(oldest);
            self.note("Too many messages were waiting, so the oldest was dropped.".into());
        }
        self.seq += 1;
        let not_before = now.at;
        self.queue.push_back(Msg {
            seq: self.seq, kind, run, is_final, title, lines, who, made: now, tries: 0, not_before,
        });
    }

    // ------------------------------------------------------------------ sending

    pub fn next(&mut self, now: Clock) -> Step {
        let Some(hook) = self.hook.clone().filter(|_| !self.dead) else {
            return Step::Wait(None);
        };
        let before = self.queue.len();
        self.queue.retain(|m| {
            let life = if m.is_final { FINAL_LIFE } else { ROUTINE_LIFE };
            now.at.saturating_duration_since(m.made.at) < life
        });
        if self.queue.len() < before {
            self.note("A message was dropped: it could not be sent in time.".into());
        }
        if let Some(wait) = self.quiet_until.and_then(|t| t.checked_duration_since(now.at)).filter(|d| !d.is_zero()) {
            return Step::Wait(Some(wait));
        }
        let generation = self.generation;
        let job = |target, content: &str, what| {
            Step::Send(Job { hook: hook.clone(), target, body: text::body(content), what, generation })
        };
        if self.test {
            let content = "**BeastQuest \u{2022} Test**\nAlerts from BeastQuest will show up here.";
            return job(Target::New, content, What::Test);
        }
        // The end of a run first, then other news in order, then status messages.
        let ready = |m: &&Msg| m.not_before <= now.at;
        let msg = self.queue.iter().filter(ready).find(|m| m.is_final).or_else(|| self.queue.iter().find(ready));
        if let Some(m) = msg {
            return job(Target::New, &self.msg_text(m, now), What::Msg(m.seq));
        }
        let mut soonest = self.queue.iter().map(|m| m.not_before).min();
        let mut due: Option<(&Run, Instant)> = None;
        for r in &self.runs {
            let Some(s) = r.status.as_ref().filter(|s| s.changed) else { continue };
            let paced = s.last.filter(|_| !s.urgent).map_or(s.not_before, |t| s.not_before.max(t + self.pace.status_every));
            if paced <= now.at {
                // The one that has waited longest.
                if due.is_none_or(|(_, t)| paced < t) {
                    due = Some((r, paced));
                }
            } else {
                soonest = Some(soonest.map_or(paced, |t| t.min(paced)));
            }
        }
        if let Some((r, _)) = due {
            let target = r.status.as_ref().and_then(|s| s.id.clone()).map_or(Target::New, Target::Edit);
            let step = job(target, &self.status_text(r, now), What::Status(r.id.clone()));
            let id = r.id.clone();
            // What changes while it is on its way needs another edit.
            if let Some(s) = self.status_of(&id) {
                (s.changed, s.urgent) = (false, false);
            }
            return step;
        }
        Step::Wait(soonest.map(|t| t.saturating_duration_since(now.at)))
    }

    fn status_of(&mut self, run: &str) -> Option<&mut Status> {
        self.runs.iter_mut().find(|r| r.id == run)?.status.as_mut()
    }

    /// The names the owner ticked, by the boxes as they are now.
    fn name_lines(&self, who: &Identity) -> String {
        let s = &self.settings;
        [(s.show_character, "Character", &who.character), (s.show_account, "Account", &who.account), (s.show_server, "Server", &who.server)]
            .into_iter()
            .filter(|(on, _, value)| *on && !value.trim().is_empty())
            .map(|(_, label, value)| format!("\n{label}: {}", text::plain(&Scrubber::new(), value, 40)))
            .collect()
    }

    fn msg_text(&self, m: &Msg, now: Clock) -> String {
        let mut out = format!("**BeastQuest \u{2022} {}**\n{}{}", m.title, m.lines.join("\n"), self.name_lines(&m.who));
        if now.at.saturating_duration_since(m.made.at) >= LATE {
            out.push_str(&format!("\nHappened: <t:{}:f>", m.made.unix));
        }
        out
    }

    fn status_text(&self, r: &Run, now: Clock) -> String {
        let secs = r.ended.unwrap_or_else(|| now.at.saturating_duration_since(r.started).as_secs());
        let mut out = format!(
            "**BeastQuest \u{2022} {}**\nScript: {}\nTime: {}\nKills: {}\nDrops: {}",
            r.state,
            r.name,
            text::duration(secs),
            r.kills,
            r.drops
        );
        if let Some(p) = &r.phase {
            out.push_str(&format!("\nNow: {p}"));
        }
        if let Some(g) = &r.goal {
            out.push_str(&format!("\nGoal: {g}"));
        }
        out.push_str(&self.name_lines(&r.who));
        // A crash leaves the last state standing; this shows how old it is.
        out.push_str(&format!("\nUpdated: <t:{}:R>", now.unix));
        out
    }

    /// Asked right before sending: a job can be out of date by then.
    pub fn still_wanted(&self, job: &Job) -> bool {
        job.generation == self.generation
            && match &job.what {
                What::Test => self.test,
                What::Msg(seq) => self.queue.iter().any(|m| m.seq == *seq),
                What::Status(run) => self.runs.iter().any(|r| r.id == *run && r.status.is_some()),
            }
    }

    /// The route is not ready: nothing was sent, and nothing is lost.
    pub fn no_route(&mut self, job: Job, why: &str, now: Instant) {
        if job.generation != self.generation {
            return;
        }
        match job.what {
            What::Test => {
                self.test = false;
                self.note(format!("Test not sent: {why}."));
            }
            What::Status(run) => {
                if let Some(s) = self.status_of(&run) {
                    (s.changed, s.urgent) = (true, true);
                }
            }
            What::Msg(_) => {}
        }
        self.route_down = true;
        self.quiet_until = Some(now + ROUTE_RETRY);
        self.note(format!("Alerts are waiting: {why}."));
    }

    pub fn done(&mut self, job: Job, outcome: Outcome, now: Instant) {
        let quiet = match &outcome {
            Outcome::Limited(wait) | Outcome::Sent { rest: Some(wait), .. } => self.pace.gap.max(*wait),
            _ => self.pace.gap,
        };
        if job.generation != self.generation {
            // Too late to say anything but how long that webhook must rest.
            let until = now + quiet;
            if self.hook.as_ref().is_some_and(|h| h.id() == job.hook.id()) {
                self.quiet_until = self.quiet_until.max(Some(until));
            } else {
                self.waits.insert(job.hook.id().into(), until);
            }
            return;
        }
        self.route_down = false;
        if outcome == Outcome::Gone {
            self.dead = true;
            self.tested = false;
            self.test = false;
            self.forget();
            self.note(GONE.into());
            return;
        }
        self.quiet_until = Some(now + quiet);
        if let Outcome::Limited(_) = outcome {
            self.note(format!("Discord asked BeastQuest to wait {} s.", quiet.as_secs_f64().ceil()));
        }
        match job.what {
            What::Test => {
                self.test = false;
                self.tested = matches!(outcome, Outcome::Sent { .. });
                self.note(match outcome {
                    Outcome::Sent { .. } => "Test sent.".into(),
                    Outcome::Limited(_) => "Test not sent. Try again after the wait.".into(),
                    Outcome::Unsure => "No answer to the test. Look in the channel to see if it arrived.".into(),
                    other => format!("Test not sent: {}.", why(&other)),
                });
            }
            What::Msg(seq) => self.msg_done(seq, outcome, now),
            What::Status(run) => self.status_done(&run, &job.target, outcome, now),
        }
    }

    fn msg_done(&mut self, seq: u64, outcome: Outcome, now: Instant) {
        let Some(at) = self.queue.iter().position(|m| m.seq == seq) else { return };
        let retry = self.pace.retry;
        let m = &mut self.queue[at];
        let title = m.title;
        let again = match &outcome {
            Outcome::Limited(_) => return,
            Outcome::Retry(_) => m.is_final || m.tries + 1 < ROUTINE_TRIES,
            // It may have arrived. The end of a run is worth telling twice; the rest is not.
            Outcome::Unsure => m.is_final,
            _ => false,
        };
        if again {
            m.not_before = now + backoff(retry, m.tries);
            m.tries += 1;
            self.note(format!("\"{title}\" not sent yet: {}. Trying again.", why(&outcome)));
            return;
        }
        self.queue.remove(at);
        self.note(match outcome {
            Outcome::Sent { .. } => format!("Sent: {title}."),
            other => format!("\"{title}\" was not sent: {}.", why(&other)),
        });
    }

    fn status_done(&mut self, run: &str, target: &Target, outcome: Outcome, now: Instant) {
        let retry = self.pace.retry;
        let Some(at) = self.runs.iter().position(|r| r.id == run) else { return };
        let ended = self.runs[at].ended.is_some();
        let Some(s) = self.runs[at].status.as_mut() else { return };
        let give_up = match &outcome {
            Outcome::Sent { id, .. } => {
                s.last = Some(now);
                s.tries = 0;
                if *target == Target::New {
                    s.id = id.clone();
                }
                // Without its ID it can't be edited, and a second message is not wanted.
                s.id.is_none()
            }
            Outcome::Limited(_) => {
                (s.changed, s.urgent) = (true, true);
                false
            }
            // An edit can be repeated. A new message that may have arrived can not.
            Outcome::Retry(_) | Outcome::Unsure if matches!(outcome, Outcome::Retry(_)) || *target != Target::New => {
                (s.changed, s.urgent) = (true, true);
                s.not_before = now + backoff(retry, s.tries);
                s.tries += 1;
                s.tries > 20
            }
            _ => true,
        };
        let finished = ended && !s.changed;
        if give_up {
            self.runs[at].status = None;
            if !matches!(outcome, Outcome::Sent { .. }) {
                self.note(format!("The status message stopped updating: {}.", why(&outcome)));
            }
        }
        if finished || (give_up && ended) {
            self.runs.remove(at);
        }
    }
}

const GONE: &str = "Discord says this webhook no longer exists, so alerts are off. Paste a new address to turn them on.";

fn backoff(first: Duration, tries: u32) -> Duration {
    first.saturating_mul(1 << tries.min(10)).min(RETRY_MAX)
}

fn why(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Retry(why) => why.clone(),
        Outcome::Unsure => "Discord did not answer".into(),
        Outcome::MessageGone => "it was deleted in Discord".into(),
        Outcome::Refused(code) => format!("Discord refused it (HTTP {code})"),
        Outcome::Gone => "the webhook is gone".into(),
        Outcome::Limited(_) => "Discord asked to wait".into(),
        Outcome::Sent { .. } => "sent".into(),
    }
}

fn wanted(s: &AlertSettings, kind: Kind) -> bool {
    match kind {
        Kind::Stopped => s.stopped,
        Kind::Finished => s.finished,
        Kind::Stalled => s.stalled,
        Kind::Relogin => s.relogin,
        Kind::Drop => s.drops,
        Kind::Goal => s.goals,
    }
}
