//! Run ids, origins, outcomes, run records and the run events, on a fake game (no network, no
//! Flash, temporary folders only).

use super::*;
use crate::control::events::BotEvent;
use crate::progress::{CauseKind, StallCause, StallInfo};
use std::collections::BTreeSet;
use std::sync::atomic::AtomicUsize;

fn scratch(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("bq-runs-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---------------------------------------------------------------- names and docs

/// Backticked field names in an event's documentation (`untrusted: true` counts as `untrusted`).
fn doc_fields(doc: &str) -> BTreeSet<String> {
    doc.split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|tok| {
            let key = tok.split(':').next().unwrap_or("").trim();
            (!key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')).then(|| key.to_string())
        })
        .collect()
}

/// Every cause the progress watch reports. The match makes a new cause fail to build here
/// until it is listed (and so checked against the bot.stalled doc).
fn every_stall_cause() -> [StallCause; 9] {
    fn listed(c: StallCause) {
        match c {
            StallCause::NoActivity
            | StallCause::KillsWithoutGoal
            | StallCause::DeathsWithoutKill
            | StallCause::DeathStreak
            | StallCause::MonsterNotInMap
            | StallCause::OneTimeQuest
            | StallCause::QuestRefused
            | StallCause::MissingQuestProgress
            | StallCause::GoalAboveMaxStack => {}
        }
    }
    let all = [
        StallCause::NoActivity,
        StallCause::KillsWithoutGoal,
        StallCause::DeathsWithoutKill,
        StallCause::DeathStreak,
        StallCause::MonsterNotInMap,
        StallCause::OneTimeQuest,
        StallCause::QuestRefused,
        StallCause::MissingQuestProgress,
        StallCause::GoalAboveMaxStack,
    ];
    all.into_iter().for_each(listed);
    all
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

#[test]
fn every_new_event_kind_is_known_by_its_documented_name() {
    let wanted = [
        ("bot.stalled", EventKind::BotStalled),
        ("bot.recovery", EventKind::BotRecovery),
        ("bot.recovered", EventKind::BotRecovered),
        ("bot.goal", EventKind::BotGoal),
        ("combat.message", EventKind::CombatMessage),
        ("game.build_changed", EventKind::GameBuildChanged),
        ("health.result", EventKind::HealthResult),
        ("schedule.task", EventKind::ScheduleTask),
        ("queue.member", EventKind::QueueMember),
        ("route.state", EventKind::RouteState),
    ];
    assert_eq!(EventKind::ALL.len(), 23);
    for (name, kind) in wanted {
        assert!(EventKind::ALL.contains(&kind), "{name} missing from ALL");
        assert_eq!(EventKind::parse(name), Some(kind));
        assert_eq!(kind.as_str(), name);
        assert!(EventKind::star_mask() & kind.bit() != 0, "{name} should come with *");
    }
    let bits: BTreeSet<u32> = EventKind::ALL.iter().map(|k| k.bit()).collect();
    assert_eq!(bits.len(), EventKind::ALL.len(), "two kinds share a bit");
}

#[test]
fn names_on_the_wire_match_serde_and_the_docs() {
    fn check<T: Serialize + Copy>(all: &[T], name: impl Fn(T) -> &'static str, doc: &str) {
        for &v in all {
            assert_eq!(serde_json::to_value(v).unwrap(), json!(name(v)));
            assert!(doc.contains(name(v)), "`{}` is not in the doc: {doc}", name(v));
        }
    }
    check(RunOrigin::ALL, RunOrigin::as_str, EventKind::BotStarted.data_doc());
    check(RunKind::ALL, RunKind::as_str, EventKind::BotStarted.data_doc());
    check(RunOutcome::ALL, RunOutcome::as_str, EventKind::BotStopped.data_doc());
    // bot.stalled carries the progress watch's own cause and tag: every value is documented.
    for cause in every_stall_cause() {
        let name = serde_json::to_value(cause).unwrap();
        let name = name.as_str().unwrap();
        assert!(EventKind::BotStalled.data_doc().contains(name), "`{name}` is not in the bot.stalled doc");
    }
    for kind in [CauseKind::Transient, CauseKind::Data] {
        let name = serde_json::to_value(kind).unwrap();
        assert!(EventKind::BotStalled.data_doc().contains(name.as_str().unwrap()), "{name} is not in the bot.stalled doc");
    }
    check(RecoveryRung::ALL, RecoveryRung::as_str, EventKind::BotRecovery.data_doc());
    check(MessageSource::ALL, MessageSource::as_str, EventKind::CombatMessage.data_doc());
    check(TaskState::ALL, TaskState::as_str, EventKind::ScheduleTask.data_doc());
    check(MemberState::ALL, MemberState::as_str, EventKind::QueueMember.data_doc());
    check(RouteState::ALL, RouteState::as_str, EventKind::RouteState.data_doc());
    // The sets the design names, in its order.
    fn names<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str) -> Vec<&'static str> {
        all.iter().map(|v| name(*v)).collect()
    }
    assert_eq!(
        names(RunOutcome::ALL, RunOutcome::as_str),
        [
            "finished",
            "stopped_by_owner",
            "stopped_by_rule",
            "stall_gave_up",
            "data_problem",
            "disconnected",
            "route_down",
            "login_failed",
            "needs_you",
            "refused",
            "error"
        ]
    );
    assert_eq!(
        names(RunOrigin::ALL, RunOrigin::as_str),
        ["owner", "agent", "scheduler", "queue", "remote", "watchdog"]
    );
    assert_eq!(names(RunKind::ALL, RunKind::as_str), ["gbot", "quest_chain", "skua_cs"]);
    assert_eq!(names(RouteState::ALL, RouteState::as_str), ["direct", "checking", "safe", "blocked"]);
}

#[test]
fn the_route_state_follows_the_gate_phase() {
    use crate::privacy::Phase;
    assert_eq!(RouteState::from(Phase::Direct), RouteState::Direct);
    assert_eq!(RouteState::from(Phase::Checking), RouteState::Checking);
    assert_eq!(RouteState::from(Phase::Safe), RouteState::Safe);
    assert_eq!(RouteState::from(Phase::Blocked), RouteState::Blocked);
    let v = route_state_payload(RouteState::Blocked, Some("the proxy at 198.51.100.7:1080 did not answer"));
    assert_eq!(v["state"], "blocked");
    assert_eq!(v["reason"], "the proxy at [ip]:1080 did not answer");
    assert_eq!(route_state_payload(RouteState::Safe, None)["reason"], Value::Null);
}

#[test]
fn every_run_event_payload_has_exactly_its_documented_fields() {
    let s = Scrubber::new();
    let run = ActiveRun::new(
        RunStart {
            origin: RunOrigin::Owner,
            kind: RunKind::Gbot,
            account: None,
            name: "farm.gbot".into(),
            approval_key: Some("ab".repeat(32)),
            steps: Some(3),
            kills: 0,
            drops: 0,
            scrub: Scrubber::new(),
        },
        Instant::now(),
        SystemTime::now(),
    );
    let end = RunEnd { fallback: (RunOutcome::Finished, "done".into()), kills: 0, drops: 0, scrub: Scrubber::new() };
    let record = run.record(&end, Instant::now(), SystemTime::now());
    let samples = [
        (EventKind::BotStarted, run.started_payload()),
        (EventKind::BotStopped, record.stopped_payload()),
        (
            EventKind::BotStalled,
            stalled_payload(
                &run.run_id,
                &StallInfo { cause: StallCause::DeathsWithoutKill, kind: CauseKind::Transient, window_secs: 480, skipped_rungs: vec![1] },
                "10 deaths, no kill",
                &s,
            ),
        ),
        (EventKind::BotRecovery, recovery_payload(&run.run_id, RecoveryRung::Rejoin, 2, "rejoining", &s)),
        (EventKind::BotRecovered, recovered_payload(&run.run_id, RecoveryRung::Rejoin, 31)),
        (EventKind::CombatMessage, combat_message_payload(MessageSource::Animation, "The boss gathers power!", &s)),
        (EventKind::GameBuildChanged, build_changed_payload("R0039.01", "R0039.02")),
        (EventKind::HealthResult, health_payload("R0039.02", false, 9, &[("login".into(), "no form".into())], &s)),
        (EventKind::ScheduleTask, schedule_payload("Daily farm", TaskState::NeedsLogin, None, "logged out", &s)),
        (
            EventKind::QueueMember,
            queue_member_payload("Morning", 2, "Alt two", MemberState::Running, Some(&run.run_id), "", &s),
        ),
        (EventKind::RouteState, route_state_payload(RouteState::Blocked, Some("no answer"))),
        (EventKind::BotGoal, goal_payload(&run.run_id, "Fang", 5, 5, &s)),
    ];
    assert_eq!(samples.len(), 12, "one sample for every run event kind");
    for (kind, payload) in &samples {
        assert_eq!(keys(payload), doc_fields(kind.data_doc()), "{}: {payload}", kind.as_str());
        // Every listed outside-text field exists in the payload.
        if let Some(paths) = payload.get("untrusted_paths").and_then(Value::as_array) {
            for p in paths {
                let p = p.as_str().unwrap().replace("/*", "/0");
                assert!(payload.pointer(&p).is_some(), "{}: {p} not in {payload}", kind.as_str());
            }
        }
    }
    let totals: BTreeSet<String> = keys(&samples[1].1["totals"]);
    let doc_totals: BTreeSet<String> = ["kills", "drops", "deaths", "relogs", "recoveries", "goal_have", "goal_need"]
        .into_iter()
        .map(String::from)
        .collect();
    assert_eq!(totals, doc_totals);
    assert!(EventKind::BotStopped.data_doc().contains("`{kills, drops, deaths, relogs, recoveries, goal_have, goal_need}`"));
    assert_eq!(keys(&samples[7].1["failures"][0]), ["check", "reason"].into_iter().map(String::from).collect());
    assert_eq!(samples[5].1["untrusted"], true, "combat text is marked untrusted");
}

// ---------------------------------------------------------------- scrubbing

#[test]
fn the_scrubber_cuts_login_names_addresses_paths_and_credentials() {
    let mut s = Scrubber::new();
    s.add_name("Zephyrine77").add_ip("198.51.100.23").add_path(Path::new("/srv/someone/BeastQuest")).add_word("kio");
    let text = "Zephyrine77 (zephyrine77) logged in from 198.51.100.23 and 203.0.113.9:5588, \
                password=hunter2 mail a.b@example.org, files /srv/someone/BeastQuest/runs/x.json \
                ~/Documents/farm.gbot C:\\Users\\kio\\farm.gbot \"/home/kio/a b\" kio said hi";
    let out = s.clean(text, 1000);
    for leak in ["zephyrine77", "198.51.100.23", "203.0.113.9", "hunter2", "a.b@example", "/srv/someone", "~/Documents", "C:\\Users", "/home/kio", " kio "] {
        assert!(!out.to_ascii_lowercase().contains(&leak.to_ascii_lowercase()), "{leak} left in: {out}");
    }
    assert!(out.starts_with("[name] ([name]) logged in from [ip] and [ip]:5588"), "{out}");
    assert!(out.contains("[redacted]") && out.contains("[path]"), "{out}");
    // Ordinary words, numbers and fractions stay.
    let plain = s.clean("Hunting Wolf for Fang x5 (3/10), pass 2 of 4, version 1.2.3", 1000);
    assert_eq!(plain, "Hunting Wolf for Fang x5 (3/10), pass 2 of 4, version 1.2.3");
    // A short name is cut only as a whole word.
    let mut short = Scrubber::new();
    short.add_name("Bo");
    assert_eq!(short.clean("Bo met Bob and bo", 100), "[name] met Bob and [name]");
}

#[test]
fn the_scrubber_makes_plain_capped_text() {
    let s = Scrubber::new();
    assert_eq!(s.clean("line one\nline\ttwo\u{202E}\u{1}x", 100), "line one line twox");
    let long = "word ".repeat(500);
    let out = s.clean(&long, 50);
    assert_eq!(out.chars().count(), 50);
    assert!(out.ends_with("..."));
    // A marker cannot be forged from the text: control characters are dropped first.
    assert_eq!(s.clean("\u{1}n\u{1}", 10), "n");
}

// ---------------------------------------------------------------- ids and the store

#[test]
fn run_ids_are_unique_sort_by_start_and_are_safe_file_names() {
    let t0 = UNIX_EPOCH + Duration::from_millis(1_798_000_000_000);
    let ids: Vec<String> = (0..200).map(|i| new_run_id(t0 + Duration::from_millis(i / 10))).collect();
    let unique: BTreeSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len());
    assert!(ids.iter().all(|id| is_run_id(id)), "{ids:?}");
    let mut sorted = ids;
    sorted.sort();
    assert!(sorted.windows(2).all(|w| id_ms(&w[0]) <= id_ms(&w[1])));
    for bad in ["../../x", "1798000000000-ABCDEF01", "1798000000000-abcdef0", "1798000000000_abcdef01", ""] {
        assert!(!is_run_id(bad), "{bad}");
    }
}

fn record_at(ms: u64, outcome: RunOutcome) -> RunRecord {
    let wall = UNIX_EPOCH + Duration::from_millis(ms);
    RunRecord {
        version: RECORD_VERSION,
        run_id: new_run_id(wall),
        origin: RunOrigin::Owner,
        account: None,
        name: "farm.gbot".into(),
        kind: RunKind::Gbot,
        approval: None,
        started_at: utc(wall),
        ended_at: utc(wall),
        duration_s: 0,
        outcome,
        reason: "done".into(),
        totals: RunTotals::default(),
    }
}

#[test]
fn records_go_to_the_runs_folder_in_the_app_data_folder() {
    let data = crate::privacy::data_dir();
    assert_eq!(data.file_name().and_then(|n| n.to_str()), Some("BeastQuest"));
    // The folder a tab's runner saves to when no test set one: what the app uses.
    let bot = Bot::new();
    let dir = bot.runner.runs().resolved_dir();
    bot.shutdown();
    assert_eq!(dir, data.join("runs"));
    assert_eq!(dir, RunStore::default_dir());
    if let Some(system_data) = dirs::data_dir() {
        assert!(dir.starts_with(&system_data), "{} is not in the data folder", dir.display());
    }
    // Never the cache folder (which a cache clear empties), which is where the options live.
    if let Some(cache) = dirs::cache_dir().filter(|c| Some(c) != dirs::data_dir().as_ref()) {
        assert!(!dir.starts_with(&cache), "{} is in the cache folder", dir.display());
        #[cfg(not(target_os = "linux"))]
        assert!(!dir.starts_with(crate::options::app_data_dir()), "{}", dir.display());
        // On Linux nothing of the app's own is in the cache folder but files it can fetch again.
        #[cfg(target_os = "linux")]
        assert!(!crate::options::app_data_dir().starts_with(&cache));
    }
    #[cfg(target_os = "macos")]
    assert!(dir.ends_with("Library/Application Support/BeastQuest/runs"), "{}", dir.display());
    // A folder a test sets is where its records go, and nothing else changes.
    let tracker = RunTracker::default();
    tracker.set_dir(Some(PathBuf::from("/nowhere/runs")));
    assert_eq!(tracker.resolved_dir(), PathBuf::from("/nowhere/runs"));
    assert_eq!(tracker.store().unwrap().dir(), Path::new("/nowhere/runs"));
    tracker.set_dir(None);
    assert_eq!(tracker.resolved_dir(), data.join("runs"));
    // Unit tests never write to the real folder.
    assert!(tracker.store().is_none());
}

#[test]
fn a_writer_killed_before_the_rename_leaves_every_earlier_record_whole() {
    let dir = scratch("crash");
    let store = RunStore::new(dir.join("runs"));
    let now = SystemTime::now();
    let base = unix_ms(now) - 60_000;
    let earlier: Vec<RunRecord> = (0..3).map(|i| record_at(base + i * 1000, RunOutcome::Finished)).collect();
    for r in &earlier {
        store.save(r, now).unwrap();
    }
    let doomed = record_at(base + 10_000, RunOutcome::Error);
    DIE_BEFORE_RENAME.with(|d| d.set(true));
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store.save(&doomed, now)));
    DIE_BEFORE_RENAME.with(|d| d.set(false));
    assert!(died.is_err(), "the writer should have died");
    // Every earlier record reads back exactly; the half-written one is not a record.
    let mut back = store.recent(10);
    back.reverse();
    assert_eq!(back, earlier);
    assert!(!dir.join("runs").join(format!("{}.json", doomed.run_id)).exists());
    let tmp = dir.join("runs").join(format!(".{}.json.tmp", doomed.run_id));
    assert!(tmp.exists(), "the temporary file is what the crash left");
    // The next writer saves fine; the leftover goes once it is stale.
    let next = record_at(base + 20_000, RunOutcome::Finished);
    store.save(&next, now).unwrap();
    assert_eq!(store.recent(10).len(), 4);
    assert!(tmp.exists(), "a fresh temporary file may belong to a writer at work");
    store.prune(now + STALE_TEMP + Duration::from_secs(60)).unwrap();
    assert!(!tmp.exists());
    assert_eq!(store.recent(10).len(), 4);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_folder_keeps_the_last_500_runs_or_30_days_whichever_is_fewer() {
    let dir = scratch("prune");
    let runs = dir.join("runs");
    std::fs::create_dir_all(&runs).unwrap();
    let t0 = 1_798_000_000_000u64;
    let mut ids = Vec::new();
    for i in 0..520u64 {
        let r = record_at(t0 + i * 1000, RunOutcome::Finished);
        std::fs::write(runs.join(format!("{}.json", r.run_id)), serde_json::to_vec(&r).unwrap()).unwrap();
        ids.push(r.run_id);
    }
    // Files that are not run records are never touched.
    std::fs::write(runs.join("notes.txt"), "mine").unwrap();
    std::fs::write(runs.join("0000000000001-zzzzzzzz.json"), "{}").unwrap();
    let store = RunStore::new(runs.clone());
    let at = |ms: u64| UNIX_EPOCH + Duration::from_millis(ms);
    store.prune(at(t0 + 600_000)).unwrap();
    let left: BTreeSet<String> = store.recent(1000).into_iter().map(|r| r.run_id).collect();
    assert_eq!(left.len(), KEEP_RUNS);
    assert_eq!(left, ids[20..].iter().cloned().collect::<BTreeSet<_>>(), "the newest 500 stay");
    // 30 days after run 260 started, runs 0 to 260 are past the limit even though fewer
    // than 500 are left.
    store.prune(at(t0 + 260 * 1000 + 1 + u64::try_from(KEEP_FOR.as_millis()).unwrap())).unwrap();
    let left: Vec<String> = store.recent(1000).into_iter().map(|r| r.run_id).collect();
    assert_eq!(left.len(), 259);
    assert!(left.iter().all(|id| id_ms(id) > t0 + 260 * 1000));
    assert!(runs.join("notes.txt").exists() && runs.join("0000000000001-zzzzzzzz.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn a_runs_folder_that_is_a_symlink_is_refused() {
    let dir = scratch("symlink");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir.join("runs")).unwrap();
    let store = RunStore::new(dir.join("runs"));
    assert!(store.save(&record_at(1_798_000_000_000, RunOutcome::Finished), SystemTime::now()).is_err());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "nothing was written through the link");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn records_are_readable_by_the_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("modes");
    let store = RunStore::new(dir.join("runs"));
    let r = record_at(1_798_000_000_000, RunOutcome::Finished);
    store.save(&r, UNIX_EPOCH + Duration::from_millis(1_798_000_000_000)).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir.join("runs")), 0o700);
    assert_eq!(mode(&dir.join("runs").join(format!("{}.json", r.run_id))), 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- one run by hand

#[test]
fn a_run_tracked_by_hand_ends_once_and_its_first_reason_wins() {
    let tracker = RunTracker::default();
    let hub = EventHub::default();
    let got = Arc::new(Mutex::new(Vec::new()));
    let sink = got.clone();
    hub.subscribe(EventKind::BotStopped.bit(), Arc::new(move |e: &BotEvent| sink.lock().push(e.data.clone())));
    let t0 = Instant::now();
    let w0 = UNIX_EPOCH + Duration::from_secs(1_798_000_000);
    let run = tracker.begin(
        RunStart {
            origin: RunOrigin::Queue,
            kind: RunKind::Gbot,
            account: None,
            name: "farm.gbot".into(),
            approval_key: None,
            steps: Some(1),
            kills: 10,
            drops: 4,
            scrub: Scrubber::new(),
        },
        t0,
        w0,
    );
    assert!(tracker.note_current(RunOutcome::StallGaveUp, "nothing moved for 8 minutes"));
    assert!(!tracker.note_current(RunOutcome::StoppedByOwner, "Stop was pressed."), "the first reason wins");
    run.note_recovery();
    run.note_recovery();
    run.note_relog();
    let end = RunEnd { fallback: (RunOutcome::Error, "fallback".into()), kills: 13, drops: 4, scrub: Scrubber::new() };
    let rec = tracker.finish(&run, &end, &hub, t0 + Duration::from_secs(754), w0 + Duration::from_secs(754)).unwrap();
    assert!(tracker.finish(&run, &end, &hub, t0, w0).is_none(), "a run ends once");
    assert!(tracker.current().is_none());
    assert!(!tracker.note_current(RunOutcome::StoppedByOwner, "late"), "no run to note on");
    assert_eq!(rec.outcome, RunOutcome::StallGaveUp);
    assert_eq!(rec.reason, "nothing moved for 8 minutes");
    assert_eq!(rec.duration_s, 754);
    assert_eq!(rec.started_at, "2026-12-23T04:26:40Z");
    assert_eq!(rec.ended_at, "2026-12-23T04:39:14Z");
    assert_eq!((rec.totals.kills, rec.totals.drops, rec.totals.relogs, rec.totals.recoveries), (3, 0, 1, 2));
    assert_eq!(rec.approval, None);
    assert_eq!(got.lock().len(), 1);
    assert_eq!(got.lock()[0]["origin"], "queue");
}

// ---------------------------------------------------------------- runs on a fake game

use crate::Bot;
use crate::gbot::{BotCommand, BotConfig};
use crate::host::{BotError, FlashArg, FlashHost};
use crate::script_library::state::ScriptsState;
use crate::state::{PlayerSnapshot, SimpleItem};

/// Answers every game call with nothing, except that the game is logged in.
struct Quiet;

impl FlashHost for Quiet {
    fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, BotError> {
        Ok(if name == "isLoggedIn" { "true".into() } else { String::new() })
    }
}

fn player(username: &str) -> PlayerSnapshot {
    PlayerSnapshot {
        logged_in: true,
        username: username.into(),
        alive: true,
        hp: 1000,
        max_hp: 1000,
        state: 1,
        map: "battleon".into(),
        cell: "Enter".into(),
        pad: "Spawn".into(),
        ..Default::default()
    }
}

/// A logged-in tab with its own approvals and runs folder, collecting the events in `mask`.
struct Rig {
    bot: Arc<Bot>,
    dir: PathBuf,
    events: Arc<Mutex<Vec<BotEvent>>>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.bot.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn rig_with(tag: &str, mask: u32) -> Rig {
    let dir = scratch(tag);
    let bot = Bot::new();
    bot.set_host(Arc::new(Quiet));
    bot.state.update_player(player("Hero"));
    bot.set_scripts_state_path(Some(dir.join("scripts-state.json")));
    bot.runner.runs().set_dir(Some(dir.join("runs")));
    let events = Arc::new(Mutex::new(Vec::new()));
    if mask != 0 {
        let sink = events.clone();
        bot.events.subscribe(mask, Arc::new(move |e: &BotEvent| sink.lock().push(e.clone())));
    }
    Rig { bot, dir, events }
}

fn rig(tag: &str) -> Rig {
    rig_with(tag, EventKind::BotStarted.bit() | EventKind::BotStopped.bit())
}

impl Rig {
    fn store(&self) -> RunStore {
        RunStore::new(self.dir.join("runs"))
    }

    fn approve(&self, key: &str, trade: bool) {
        let path = self.dir.join("scripts-state.json");
        let mut st = ScriptsState::load(&path).unwrap_or_else(|_| ScriptsState::new_empty());
        st.approve(key);
        if trade {
            st.grant_trade(key);
        }
        st.save(&path).unwrap();
    }

    /// Loads steps as `.gbot` text (so they carry an approval key) and returns the key.
    fn load(&self, name: &str, commands: Vec<BotCommand>) -> String {
        let cfg = BotConfig { bot_delay: 50, commands, ..BotConfig::default() };
        let raw = cfg.to_gbot_json().unwrap();
        self.bot.load_gbot_str(name, &raw).unwrap();
        crate::script_library::risk::analyze_gbot_text(&raw).approval_key
    }

    /// Steps built by hand (no file, no approval needed).
    fn load_by_hand(&self, commands: Vec<BotCommand>) {
        let cfg = BotConfig { bot_delay: 50, commands, ..BotConfig::default() };
        self.bot.runner.load_config("by hand".into(), cfg);
        self.bot.runner.set_provenance(crate::script_library::gate::Provenance::Owner);
    }

    fn data(&self, kind: EventKind) -> Vec<Value> {
        self.events.lock().iter().filter(|e| e.kind == kind).map(|e| e.data.clone()).collect()
    }

    /// Waits for the `n`th `bot.stopped` (from 1) and returns its data.
    fn stopped(&self, n: usize) -> Value {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(v) = self.data(EventKind::BotStopped).get(n - 1) {
                return v.clone();
            }
            assert!(Instant::now() < end, "no bot.stopped number {n}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn started(&self, n: usize) -> Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(v) = self.data(EventKind::BotStarted).get(n - 1) {
                return v.clone();
            }
            assert!(Instant::now() < end, "no bot.started number {n}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until the record of `run_id` is saved and returns it.
    fn saved(&self, run_id: &str) -> RunRecord {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(r) = self.store().recent(KEEP_RUNS).into_iter().find(|r| r.run_id == run_id) {
                return r;
            }
            assert!(Instant::now() < end, "record {run_id} was not saved");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_until(&self, what: &str, f: impl Fn(&Bot) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !f(&self.bot) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn looping() -> Vec<BotCommand> {
    vec![BotCommand::Delay { ms: 50 }]
}

/// The payload without `untrusted_paths`, to compare with the saved record.
fn without_paths(v: &Value) -> Value {
    let mut v = v.clone();
    if let Value::Object(m) = &mut v {
        m.remove("untrusted_paths");
    }
    v
}

/// The saved record without its local-only opaque `account` tag, to compare with `bot.stopped`.
fn without_account(record: &RunRecord) -> Value {
    let mut v = serde_json::to_value(record).unwrap();
    if let Value::Object(m) = &mut v {
        m.remove("account");
    }
    v
}

/// The record saved for a run matches the `bot.stopped` sent for it (with `account` kept local only).
fn assert_saved(rig: &Rig, stopped: &Value) {
    let saved = rig.saved(stopped["run_id"].as_str().unwrap());
    assert!(stopped.get("account").is_none(), "wire event must omit account: {stopped}");
    assert_eq!(saved.account, bot_account_hash(&rig.bot));
    assert_eq!(without_account(&saved), without_paths(stopped));
}

/// Every non-empty `bot.stopped` names its run and how it ended.
fn assert_full_stop(v: &Value) {
    assert!(v.as_object().is_some_and(|m| m.len() > 5), "bot.stopped data is too thin: {v}");
    assert!(is_run_id(v["run_id"].as_str().unwrap_or("")), "{v}");
    let outcome = v["outcome"].as_str().unwrap_or("");
    assert!(RunOutcome::ALL.iter().any(|o| o.as_str() == outcome), "{v}");
    assert!(!v["reason"].as_str().unwrap_or("").is_empty(), "{v}");
    assert!(v["totals"].is_object(), "{v}");
}


#[test]
fn a_gbot_run_carries_its_id_origin_and_approval_from_start_to_record() {
    let rig = rig("gbot");
    let key = rig.load("farm.gbot", vec![BotCommand::Log { text: "hello".into(), debug: false }, BotCommand::Stop]);
    rig.approve(&key, false);
    rig.bot.try_start_bot().unwrap();
    let started = rig.started(1);
    let stopped = rig.stopped(1);
    let id = started["run_id"].as_str().unwrap().to_string();
    assert!(is_run_id(&id), "{started}");
    assert_eq!(started["origin"], "owner");
    assert_eq!(started["name"], "farm.gbot");
    assert_eq!(started["kind"], "gbot");
    assert_eq!(started["approval"], key[..12], "{started}");
    assert_eq!(started["steps"], 2);
    assert_eq!(started["untrusted_paths"], json!(["/name"]));

    assert_full_stop(&stopped);
    assert_eq!(stopped["run_id"], id);
    assert_eq!(stopped["origin"], "owner");
    assert_eq!(stopped["approval"], key[..12]);
    assert_eq!(stopped["outcome"], "finished");
    assert_eq!(stopped["reason"], "The script reached its Stop step.");
    assert_eq!(stopped["version"], RECORD_VERSION);
    assert!(stopped["duration_s"].as_u64().unwrap() < 10);
    let saved = rig.saved(&id);
    assert!(stopped.get("account").is_none(), "wire event must omit account: {stopped}");
    assert_eq!(saved.account, bot_account_hash(&rig.bot));
    assert_eq!(without_account(&saved), without_paths(&stopped), "the record matches what was sent");
}

#[test]
fn a_quest_chain_run_carries_its_origin_and_the_chain_approval() {
    use crate::script_library::chain::{ChainStep, QuestChain};
    let rig = rig("chain");
    let mut chain = QuestChain::new("Wolf chain");
    let mut line = ChainStep::new(0, "wolfden");
    line.monsters = vec!["Wolf".into()];
    chain.steps.push(line);
    let parsed = QuestChain::parse(&chain.to_json()).unwrap();
    let sha = parsed.source_sha256.clone().unwrap();
    rig.approve(&sha, false);
    let mut compiled = parsed.compile().unwrap();
    compiled.config.bot_delay = 50;
    rig.bot.load_quest_chain("Wolf chain", compiled).unwrap();
    rig.bot.try_start_bot_from(RunOrigin::Scheduler).unwrap();
    let started = rig.started(1);
    assert_eq!(started["origin"], "scheduler");
    assert_eq!(started["kind"], "quest_chain");
    assert_eq!(started["name"], "Wolf chain");
    assert_eq!(started["approval"], sha[..12]);
    rig.bot.stop_bot();
    let stopped = rig.stopped(1);
    assert_full_stop(&stopped);
    assert_eq!(stopped["run_id"], started["run_id"]);
    assert_eq!(stopped["origin"], "scheduler");
    assert_eq!(stopped["kind"], "quest_chain");
    assert_eq!(stopped["outcome"], "stopped_by_owner");
    assert_eq!(stopped["reason"], "Stop was pressed.");
    rig.saved(stopped["run_id"].as_str().unwrap());
}

#[test]
fn a_run_an_agent_starts_says_agent_and_its_stop_says_who() {
    use crate::control::caps::{Caps, Role};
    use crate::control::exec::{Call, ControlHost, Session, run_command};
    let rig = rig("agent");
    let registry = Arc::new(crate::control::registry::TabRegistry::default());
    registry.register(1, &rig.bot);
    let host = ControlHost::new(registry, rig.dir.join("library"), rig.dir.join("scripts-state.json"));
    let session = Session { id: 1, role: Role::Agent, caps: Caps::agent_default(), permit: None, default_tab: Some(1), client: "test".into() };
    let call = |op: &str| {
        let flag = AtomicBool::new(true);
        let params = json!({});
        run_command(
            &host,
            &session,
            &Call {
                spec: crate::control::catalogue::find(op).unwrap(),
                params: &params,
                tab: Some(1),
                run: &flag,
                timeout: Duration::from_secs(5),
            },
        )
    };
    rig.load_by_hand(looping());
    call("bot.start").unwrap();
    assert_eq!(rig.started(1)["origin"], "agent");
    call("bot.stop").unwrap();
    let stopped = rig.stopped(1);
    assert_eq!(stopped["origin"], "agent");
    assert_eq!(stopped["outcome"], "stopped_by_owner");
    assert_eq!(stopped["reason"], "Stopped by a control client.");
}

#[test]
fn each_way_a_run_ends_has_its_outcome_and_reason() {
    // The trade gate refuses a shop step.
    let rig1 = rig("trade");
    let key = rig1.load("buyer.gbot", vec![BotCommand::LoadShop { shop_id: 1234 }, BotCommand::Stop]);
    rig1.approve(&key, false);
    rig1.bot.try_start_bot().unwrap();
    let v = rig1.stopped(1);
    assert_full_stop(&v);
    assert_eq!(v["outcome"], "stopped_by_rule");
    assert!(v["reason"].as_str().unwrap().contains("not allowed to trade"), "{v}");
    assert_saved(&rig1, &v);

    // The game logs out and auto relogin is off.
    let rig2 = rig("logout");
    rig2.load_by_hand(looping());
    rig2.bot.try_start_bot().unwrap();
    rig2.started(1);
    rig2.bot.state.update_player(PlayerSnapshot { logged_in: false, ..player("Hero") });
    let v = rig2.stopped(1);
    assert_full_stop(&v);
    assert_eq!(v["outcome"], "disconnected");
    assert_eq!(v["reason"], crate::runner::LOGGED_OUT_NO_RELOG);
    assert_saved(&rig2, &v);

    // The script stops itself with a message.
    let rig3 = rig("message");
    rig3.load_by_hand(vec![BotCommand::StopWithMessage { message: "All 10 done.\nsecond line".into() }]);
    rig3.bot.try_start_bot().unwrap();
    let v = rig3.stopped(1);
    assert_full_stop(&v);
    assert_eq!(v["outcome"], "finished");
    assert_eq!(v["reason"], "The script stopped itself: All 10 done.");
    assert_saved(&rig3, &v);

    // The tab closes.
    let rig4 = rig("close");
    rig4.load_by_hand(looping());
    rig4.bot.try_start_bot().unwrap();
    rig4.started(1);
    rig4.bot.shutdown();
    let v = rig4.stopped(1);
    assert_full_stop(&v);
    assert_eq!(v["outcome"], "stopped_by_owner");
    assert_eq!(v["reason"], "The tab was closed or its game was reloaded.");
    assert_saved(&rig4, &v);

    // A newer script is loaded over a running one.
    let rig5 = rig("reload");
    rig5.load_by_hand(looping());
    rig5.bot.try_start_bot().unwrap();
    rig5.started(1);
    rig5.load_by_hand(looping());
    let v = rig5.stopped(1);
    assert_full_stop(&v);
    assert_eq!(v["outcome"], "stopped_by_owner");
    assert_eq!(v["reason"], "Another script was loaded in its place.");
    assert_saved(&rig5, &v);
}

#[test]
fn a_quest_chain_that_stops_moving_ends_as_a_stall() {
    use crate::script_library::chain::{ChainStep, QuestChain};
    let rig = rig("stall");
    rig.bot.state.update_player(PlayerSnapshot { map: "wolfden".into(), ..player("Hero") });
    // Only the hunt has a short limit, so nothing but the stall can end the run.
    let long = Duration::from_secs(60);
    rig.bot.progress.set_timeouts(crate::progress::PhaseTimeouts {
        travelling: long,
        accepting_quest: long,
        hunting_no_progress: Duration::from_millis(300),
        turning_in: long,
        respawning: long,
    });
    let mut chain = QuestChain::new("Stuck chain");
    let mut line = ChainStep::new(0, "wolfden");
    line.monsters = vec!["Wolf".into()];
    chain.steps.push(line);
    let parsed = QuestChain::parse(&chain.to_json()).unwrap();
    rig.approve(parsed.source_sha256.as_deref().unwrap(), false);
    let mut compiled = parsed.compile().unwrap();
    compiled.config.bot_delay = 50;
    rig.bot.load_quest_chain("Stuck chain", compiled).unwrap();
    rig.bot.try_start_bot().unwrap();
    let v = rig.stopped(1);
    assert_full_stop(&v);
    assert_eq!(v["outcome"], "stall_gave_up", "{v}");
    assert!(v["reason"].as_str().unwrap().starts_with("Hunting Wolf (story line 1) made no progress for"), "{v}");
    assert_saved(&rig, &v);
}

/// The whole-run progress watch stopping a quest chain: `bot.stalled` names the run, the
/// watch's cause and tag, and the run's `bot.stopped` is `stall_gave_up` with the same reason
/// (not the `stopped_by_rule` its failure text would otherwise give).
#[test]
fn a_quest_chain_the_progress_watch_stops_sends_bot_stalled_and_ends_as_a_stall() {
    use crate::script_library::chain::{ChainStep, QuestChain};
    let rig = rig_with(
        "watch-stall",
        EventKind::BotStarted.bit() | EventKind::BotStopped.bit() | EventKind::BotStalled.bit(),
    );
    rig.bot.state.update_player(PlayerSnapshot { map: "wolfden".into(), ..player("Hero") });
    // A full stack of the goal item is held and the line asks for more than one stack holds:
    // the watch reports that on its first look, long before any phase limit.
    *rig.bot.state.inventory.write() =
        vec![crate::state::SimpleItem { id: 7, name: "Wolf Fang".into(), qty: 10, max_stack: 10, ..Default::default() }];
    rig.bot.progress.set_timeouts(crate::progress::PhaseTimeouts::all(Duration::from_secs(60)));
    let mut chain = QuestChain::new("Full stack chain");
    let mut line = ChainStep::new(0, "wolfden");
    line.monsters = vec!["Wolf".into()];
    line.item = "Wolf Fang".into();
    line.count = 20;
    chain.steps.push(line);
    let parsed = QuestChain::parse(&chain.to_json()).unwrap();
    rig.approve(parsed.source_sha256.as_deref().unwrap(), false);
    let mut compiled = parsed.compile().unwrap();
    compiled.config.bot_delay = 50;
    rig.bot.load_quest_chain("Full stack chain", compiled).unwrap();
    rig.bot.try_start_bot().unwrap();
    let started = rig.started(1);
    let stopped = rig.stopped(1);
    let stalled = rig.data(EventKind::BotStalled);
    assert_eq!(stalled.len(), 1, "{stalled:?}");
    let stalled = &stalled[0];
    assert_eq!(stalled["run_id"], started["run_id"], "{stalled}");
    assert_eq!(stalled["cause"], "goal_above_max_stack", "{stalled}");
    assert_eq!(stalled["kind"], "data", "{stalled}");
    assert_eq!(stalled["window_s"], crate::progress::ACTIVITY_WINDOW.as_secs(), "{stalled}");
    assert_full_stop(&stopped);
    assert_eq!(stopped["run_id"], started["run_id"]);
    assert_eq!(stopped["outcome"], "stall_gave_up", "{stopped}");
    assert_eq!(stopped["reason"], stalled["reason"], "the record keeps the stall's own reason");
    // bot.stalled is sent before the run's bot.stopped.
    let order: Vec<EventKind> = rig
        .events
        .lock()
        .iter()
        .map(|e| e.kind)
        .filter(|k| matches!(k, EventKind::BotStalled | EventKind::BotStopped))
        .collect();
    assert_eq!(order, [EventKind::BotStalled, EventKind::BotStopped]);
    assert_saved(&rig, &stopped);
}

#[test]
fn refused_starts_are_recorded_without_a_start_event() {
    // Not approved.
    let rig1 = rig("unapproved");
    let key = rig1.load("new.gbot", vec![BotCommand::Stop]);
    let err = rig1.bot.try_start_bot_from(RunOrigin::Remote).unwrap_err();
    let v = rig1.stopped(1);
    assert_full_stop(&v);
    assert_eq!(v["outcome"], "refused");
    assert_eq!(v["origin"], "remote");
    assert_eq!(v["reason"], err.as_str());
    assert_eq!(v["approval"], key[..12], "the key it would need");
    assert_eq!(v["duration_s"], 0);
    rig1.saved(v["run_id"].as_str().unwrap());

    // Logged out.
    let rig2 = rig("loggedout");
    rig2.load_by_hand(looping());
    rig2.bot.state.update_player(PlayerSnapshot { logged_in: false, ..player("Hero") });
    rig2.bot.try_start_bot().unwrap_err();
    let v = rig2.stopped(1);
    assert_eq!(v["outcome"], "refused");
    assert_eq!(v["reason"], "Not started: the game is not logged in.");

    // The script's drop filter would throw every drop away.
    let rig3 = rig("dropfilter");
    let cfg = BotConfig {
        commands: looping(),
        drop_filter: Some(crate::drop_filter::DropFilter { keep: vec![], reject: vec![], reject_others: true }),
        ..BotConfig::default()
    };
    rig3.bot.runner.load_config("filter.gbot".into(), cfg);
    rig3.bot.runner.set_provenance(crate::script_library::gate::Provenance::Owner);
    rig3.bot.try_start_bot().unwrap();
    let v = rig3.stopped(1);
    assert_eq!(v["outcome"], "refused");
    assert!(v["reason"].as_str().unwrap().contains("drop filter was refused"), "{v}");
    rig3.saved(v["run_id"].as_str().unwrap());

    for r in [&rig1, &rig2, &rig3] {
        assert!(r.data(EventKind::BotStarted).is_empty(), "a refused start sent bot.started");
        assert_eq!(r.data(EventKind::BotStopped).len(), 1);
    }
}

#[test]
fn totals_count_kills_drops_deaths_and_the_hunt_goal() {
    let rig = rig("totals");
    rig.bot.state.inventory.write().push(SimpleItem { id: 7, name: "Fang".into(), qty: 2, ..Default::default() });
    rig.load_by_hand(vec![BotCommand::KillFor {
        monster: "Wolf".into(),
        item_name: "Fang".into(),
        quantity: "5".into(),
        is_temp: false,
        hunt: false,
        quest_id: 0,
    }]);
    // Seen before the run: not counted.
    rig.bot.state.add_kill_for_test();
    rig.bot.try_start_bot().unwrap();
    rig.started(1);
    rig.bot.state.add_kill_for_test();
    rig.bot.state.add_kill_for_test();
    let _ = rig.bot.capture.process(
        br#"{"t":"xt","b":{"r":-1,"o":{"cmd":"dropItem","items":{"9":{"ItemID":9,"sName":"Bone","iQty":1}}}}}"#,
        false,
    );
    rig.bot.state.update_player(PlayerSnapshot { alive: false, hp: 0, ..player("Hero") });
    rig.wait_until("the respawn wait", |b| b.progress.snapshot().phase == crate::progress::Phase::Respawning);
    rig.bot.stop_bot();
    let v = rig.stopped(1);
    assert_eq!(
        v["totals"],
        json!({"kills": 2, "drops": 1, "deaths": 1, "relogs": 0, "recoveries": 0, "goal_have": 2, "goal_need": 5}),
        "{v}"
    );
}

#[test]
fn records_and_run_events_hold_no_login_name_password_ip_or_path() {
    let rig = rig("identity");
    let login = "Zephyrine77";
    let ip = "198.51.100.23";
    rig.bot.state.update_player(PlayerSnapshot { server_ip: ip.into(), ..player(login) });
    let folder = rig.dir.join(format!("{login} scripts"));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("{login} farm.gbot"));
    let message = format!(
        "bye {login} password=hunter2 from {ip} see {} and /home/zeph/secret.txt or C:\\Users\\zeph\\x.gbot",
        folder.display()
    );
    let cfg = BotConfig { bot_delay: 50, commands: vec![BotCommand::StopWithMessage { message }], ..BotConfig::default() };
    let raw = cfg.to_gbot_json().unwrap();
    std::fs::write(&file, &raw).unwrap();
    rig.bot.load_gbot_file(&file).unwrap();
    let key = crate::script_library::risk::analyze_gbot_from(&raw, &file).approval_key;
    rig.approve(&key, false);
    rig.bot.try_start_bot().unwrap();
    let stopped = rig.stopped(1);
    let saved = rig.saved(stopped["run_id"].as_str().unwrap());
    let record_file = std::fs::read_to_string(rig.store().dir().join(format!("{}.json", saved.run_id))).unwrap();
    let events: String = rig.events.lock().iter().map(|e| e.data.to_string()).collect::<Vec<_>>().join("\n");
    let dir = rig.dir.display().to_string();
    for (what, text) in [("record", record_file.as_str()), ("events", events.as_str())] {
        let lower = text.to_ascii_lowercase();
        for leak in [login, ip, "hunter2", "/home/zeph", "Users\\\\zeph", dir.as_str()] {
            assert!(!lower.contains(&leak.to_ascii_lowercase()), "{what} holds {leak}: {text}");
        }
    }
    // Cut, not dropped: the reason still says what happened.
    assert_eq!(saved.name, "[name] farm.gbot");
    assert!(saved.reason.starts_with("The script stopped itself: bye [name] password=[redacted] from [ip] see [path]"), "{}", saved.reason);
}

#[test]
fn nothing_is_built_for_nobody() {
    // No subscriber at all.
    let rig = rig_with("quiet", 0);
    rig.load_by_hand(vec![BotCommand::Stop]);
    rig.bot.try_start_bot().unwrap();
    // The run file is published before the runner releases this tab. A start
    // while the previous run is still closing is intentionally a no-op.
    rig.wait_until("the record and a free runner", |bot| {
        !bot.runner.is_running() && !rig.store().recent(1).is_empty()
    });
    let first = rig.store().recent(1)[0].run_id.clone();
    assert_eq!(build_count::count(&first), 0, "a payload was built with nobody listening");

    // A subscriber to drops only.
    rig.bot.events.subscribe(EventKind::Drop.bit(), Arc::new(|_: &BotEvent| {}));
    rig.bot.try_start_bot().unwrap();
    rig.wait_until("the second record and a free runner", |bot| {
        !bot.runner.is_running() && rig.store().recent(2).len() == 2
    });
    let second = rig.store().recent(1)[0].run_id.clone();
    assert_ne!(first, second);
    assert_eq!(build_count::count(&second), 0);

    // A refused start with nobody listening for it.
    rig.bot.state.update_player(PlayerSnapshot { logged_in: false, ..player("Hero") });
    rig.bot.try_start_bot().unwrap_err();
    rig.wait_until("the refused record", |_| RunStore::new(rig.dir.join("runs")).recent(3).len() == 3);
    let third = rig.store().recent(1)[0].run_id.clone();
    assert_eq!(build_count::count(&third), 0);

    // Listening for bot.started only builds that one.
    rig.bot.state.update_player(player("Hero"));
    rig.bot.events.subscribe(EventKind::BotStarted.bit(), Arc::new(|_: &BotEvent| {}));
    rig.bot.try_start_bot().unwrap();
    rig.wait_until("the fourth record", |_| RunStore::new(rig.dir.join("runs")).recent(4).len() == 4);
    let fourth = rig.store().recent(1)[0].run_id.clone();
    assert_eq!(build_count::count(&fourth), 1, "bot.started was built once, bot.stopped never");
}

// ---------------------------------------------------------------- review fixes

#[test]
fn the_scrubber_cuts_a_path_after_any_mark_and_ipv6_addresses() {
    let s = Scrubber::new();
    let leaks = [
        ("open file:///home/zeph/x.gbot now", "/home/zeph"),
        ("path:/Users/other/BeastQuest/farm.gbot", "/Users/other"),
        ("a|/home/zeph/x", "/home/zeph"),
        ("see ./srv/zeph/x and ../srv/zeph/y", "/srv/zeph"),
        ("<a>/srv/zeph/y</a>", "/srv/zeph"),
        ("(\u{e9}/home/zeph/x)", "/home/zeph"),
        ("url=file:C:\\Users\\zeph\\x.gbot", "Users\\zeph"),
        ("{\"p\":\"/home/zeph/x\"}", "/home/zeph"),
        ("x+/home/zeph/y", "/home/zeph"),
        ("from 2001:db8::42 now", "2001:db8"),
        ("[fe80::1%en0]:5588", "fe80"),
        ("at ::ffff:192.0.2.1.", "192.0.2"),
        ("host 2001:DB8:0:0:8:800:200C:417A", "200c:417a"),
    ];
    for (text, leak) in leaks {
        let out = s.clean(text, 1000);
        assert!(!out.to_ascii_lowercase().contains(&leak.to_ascii_lowercase()), "{leak} left in {out:?} from {text:?}");
    }
    assert_eq!(s.clean("open file:///home/zeph/x.gbot now", 100), "open file:[path] now");
    assert_eq!(s.clean("from 2001:db8::42 now", 100), "from [ip] now");
    assert_eq!(s.clean("[fe80::1%en0]:5588", 100), "[[ip]]:5588");
    // Ordinary text stays: fractions, words with a slash, times, ratios, hex-looking words.
    let plain = "Fang 3/10 and/or HP 50/100 at 12:30:45, ratio 1:2, cafe face, step 2: go, a::b";
    assert_eq!(s.clean(plain, 1000), plain);
}

#[test]
fn a_refusal_that_repeats_is_recorded_once_and_a_burst_is_capped() {
    let t0 = Instant::now();
    let mut g = RefusalGate::default();
    assert!(g.admit("a", t0));
    assert!(!g.admit("a", t0 + Duration::from_secs(1)), "the same refusal again at once");
    assert!(!g.admit("a", t0 + Duration::from_secs(59)));
    assert_eq!(g.held(), 2);
    assert!(g.admit("a", t0 + REFUSAL_REPEAT_QUIET), "a minute later it is news again");
    assert_eq!(g.held(), 0);
    // Different refusals: at most REFUSALS_PER_WINDOW in a window.
    let t1 = t0 + Duration::from_secs(600);
    for i in 0..REFUSALS_PER_WINDOW {
        assert!(g.admit(&format!("k{i}"), t1 + Duration::from_millis(i as u64)));
    }
    assert!(!g.admit("other", t1 + Duration::from_secs(1)));
    assert!(!g.admit("again", t1 + Duration::from_secs(59)));
    assert!(g.admit("other", t1 + REFUSAL_WINDOW + Duration::from_secs(1)));

    // Through the tracker: 1000 refusals in a loop send one bot.stopped.
    let tracker = RunTracker::default();
    let hub = EventHub::default();
    let sent = Arc::new(AtomicUsize::new(0));
    let n = sent.clone();
    hub.subscribe(EventKind::BotStopped.bit(), Arc::new(move |_: &BotEvent| {
        n.fetch_add(1, Ordering::Relaxed);
    }));
    let start = || RunStart {
        origin: RunOrigin::Agent,
        kind: RunKind::Gbot,
        account: None,
        name: "farm.gbot".into(),
        approval_key: None,
        steps: Some(1),
        kills: 0,
        drops: 0,
        scrub: Scrubber::new(),
    };
    let wall = SystemTime::now();
    let recorded = (0..1000).filter(|_| tracker.refused(start(), "Not started: the game is not logged in.", &hub, t0, wall).is_some()).count();
    assert_eq!(recorded, 1);
    assert_eq!(sent.load(Ordering::Relaxed), 1);
    assert_eq!(tracker.refusals_held(), 999);
}

#[test]
fn refused_starts_never_push_real_runs_out_of_the_folder() {
    let dir = scratch("refused-apart");
    let runs = dir.join("runs");
    std::fs::create_dir_all(&runs).unwrap();
    let t0 = 1_798_000_000_000u64;
    let mut real = Vec::new();
    for i in 0..(KEEP_RUNS as u64) {
        let r = record_at(t0 + i * 1000, RunOutcome::Finished);
        std::fs::write(runs.join(file_name_for(&r)), serde_json::to_vec(&r).unwrap()).unwrap();
        real.push(r.run_id);
    }
    // Then a flood of refusals, all newer than every run.
    let mut refused = Vec::new();
    for i in 0..600u64 {
        let r = record_at(t0 + 10_000_000 + i * 10, RunOutcome::Refused);
        assert!(file_name_for(&r).ends_with(".refused.json"));
        std::fs::write(runs.join(file_name_for(&r)), serde_json::to_vec(&r).unwrap()).unwrap();
        refused.push(r.run_id);
    }
    let store = RunStore::new(runs.clone());
    store.prune(UNIX_EPOCH + Duration::from_millis(t0 + 20_000_000)).unwrap();
    let left = store.recent(10_000);
    let kept_runs: BTreeSet<String> = left.iter().filter(|r| r.outcome != RunOutcome::Refused).map(|r| r.run_id.clone()).collect();
    let kept_refused: BTreeSet<String> = left.iter().filter(|r| r.outcome == RunOutcome::Refused).map(|r| r.run_id.clone()).collect();
    assert_eq!(kept_runs, real.iter().cloned().collect::<BTreeSet<_>>(), "every real run is kept");
    assert_eq!(kept_refused, refused[600 - KEEP_REFUSED..].iter().cloned().collect::<BTreeSet<_>>(), "the newest refusals");
    // A refused start saved through the store gets the refused name and reads back.
    let one = record_at(t0 + 30_000_000, RunOutcome::Refused);
    store.save(&one, UNIX_EPOCH + Duration::from_millis(t0 + 30_000_000)).unwrap();
    assert!(runs.join(format!("{}.refused.json", one.run_id)).exists());
    assert_eq!(store.recent(1)[0], one);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_start_refused_in_a_loop_by_a_client_makes_one_record() {
    let rig = rig("flood");
    rig.load_by_hand(looping());
    rig.bot.state.update_player(PlayerSnapshot { logged_in: false, ..player("Hero") });
    for _ in 0..1000 {
        rig.bot.try_start_bot_from(RunOrigin::Agent).unwrap_err();
    }
    let v = rig.stopped(1);
    assert_eq!(v["outcome"], "refused");
    rig.saved(v["run_id"].as_str().unwrap());
    assert_eq!(rig.data(EventKind::BotStopped).len(), 1, "a refusal loop flooded bot.stopped");
    assert_eq!(rig.store().recent(KEEP_RUNS).len(), 1);
    // A real run afterwards is recorded as usual.
    rig.bot.state.update_player(player("Hero"));
    rig.load_by_hand(vec![BotCommand::Stop]);
    rig.bot.try_start_bot_from(RunOrigin::Agent).unwrap();
    let v = rig.stopped(2);
    assert_eq!(v["outcome"], "finished");
}

#[test]
fn every_origin_a_start_comes_through_is_the_one_its_run_carries() {
    for origin in RunOrigin::ALL {
        let rig = rig(&format!("origin-{}", origin.as_str()));
        rig.load_by_hand(vec![BotCommand::Stop]);
        rig.bot.try_start_bot_from(*origin).unwrap();
        let started = rig.started(1);
        let stopped = rig.stopped(1);
        assert_eq!(started["origin"], origin.as_str());
        assert_eq!(stopped["origin"], origin.as_str());
        assert_eq!(stopped["run_id"], started["run_id"]);
        assert_eq!(rig.saved(stopped["run_id"].as_str().unwrap()).origin, *origin);
    }
}

/// Answers every game call with nothing, except that the game is logged in and every item is
/// already there, so a hunt step ends at once.
struct HasAll;

impl FlashHost for HasAll {
    fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, BotError> {
        Ok(if matches!(name, "isLoggedIn" | "hasItem" | "hasTempItem") { "true".into() } else { String::new() })
    }
}

#[test]
fn the_hunt_goal_is_the_last_hunt_step_done_whatever_step_the_run_ends_on() {
    let rig = rig("goal-after");
    rig.bot.set_host(Arc::new(HasAll));
    rig.bot.state.inventory.write().push(SimpleItem { id: 7, name: "Fang".into(), qty: 5, ..Default::default() });
    // The step names its item and count through variables, resolved as the step ran.
    rig.load_by_hand(vec![
        BotCommand::SetVar { name: "item".into(), value: "Fang".into() },
        BotCommand::SetVar { name: "count".into(), value: "5".into() },
        BotCommand::KillFor {
            monster: "Wolf".into(),
            item_name: "[item]".into(),
            quantity: "[count]".into(),
            is_temp: false,
            hunt: false,
            quest_id: 0,
        },
        BotCommand::Log { text: "done".into(), debug: false },
        BotCommand::Stop,
    ]);
    rig.bot.try_start_bot().unwrap();
    let v = rig.stopped(1);
    assert_eq!(v["outcome"], "finished", "{v}");
    assert_eq!((v["totals"]["goal_have"].clone(), v["totals"]["goal_need"].clone()), (json!(5), json!(5)), "{v}");
}

/// Gives the item the moment a hunt asks for it, so the count goes from 2 to 5 during the step.
struct GivesFangs(std::sync::Weak<Bot>);

impl FlashHost for GivesFangs {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        if name == "hasItem"
            && matches!(args.first(), Some(FlashArg::String(item)) if item == "Fang")
            && let Some(bot) = self.0.upgrade()
            && let Some(i) = bot.state.inventory.write().iter_mut().find(|i| i.name == "Fang")
        {
            i.qty = 5;
        }
        HasAll.call(name, args)
    }
}

#[test]
fn a_hunt_goal_is_told_once_and_only_when_the_run_reached_it() {
    let rig = rig_with("goal-event", EventKind::BotStarted.bit() | EventKind::BotStopped.bit() | EventKind::BotGoal.bit());
    rig.bot.set_host(Arc::new(GivesFangs(Arc::downgrade(&rig.bot))));
    let item = |id, name: &str, qty| SimpleItem { id, name: name.into(), qty, ..Default::default() };
    rig.bot.state.inventory.write().extend([item(7, "Fang", 2), item(8, "Claw", 3)]);
    let hunt = |item: &str, count: &str| BotCommand::KillFor {
        monster: "Wolf".into(),
        item_name: item.into(),
        quantity: count.into(),
        is_temp: false,
        hunt: false,
        quest_id: 0,
    };
    // Claw was there from the start, and the pair is no single goal. Fang is hunted once, so it
    // must be seen right after its own step.
    rig.load_by_hand(vec![hunt("Claw", "3"), hunt("Fang", "5"), hunt("Fang,Claw", "5,3"), BotCommand::Stop]);
    rig.bot.try_start_bot().unwrap();
    let run = rig.stopped(1)["run_id"].clone();
    let told = rig.data(EventKind::BotGoal);
    assert_eq!(told, [json!({"run_id": run, "what": "Fang", "have": 5, "need": 5, "untrusted_paths": ["/what"]})]);
}

#[test]
fn a_goal_is_noted_once_per_run() {
    let rig = rig_with("goal-once", EventKind::BotGoal.bit());
    let start = || RunStart {
        origin: RunOrigin::Owner,
        kind: RunKind::Gbot,
        account: None,
        name: "farm.gbot".into(),
        approval_key: None,
        steps: None,
        kills: 0,
        drops: 0,
        scrub: Scrubber::for_bot(&rig.bot),
    };
    let run = ActiveRun::new(start(), Instant::now(), SystemTime::now());
    let told = || rig.data(EventKind::BotGoal).len();
    run.see_goal(&rig.bot, "Fang", 0, 5);
    rig.bot.state.inventory.write().push(SimpleItem { id: 7, name: "Blade".into(), qty: 1, ..Default::default() });
    run.see_goal(&rig.bot, "Fang", 5, 5);
    assert_eq!(told(), 0, "a count from before the inventory came says nothing");
    for (have, need, count) in [(3, 5, 0), (5, 5, 1), (0, 5, 1), (5, 5, 1), (6, 10, 1), (10, 10, 2)] {
        run.see_goal(&rig.bot, "Fang", have, need);
        assert_eq!(told(), count, "{have} of {need}");
    }
    run.see_goal(&rig.bot, "Hero rank", 3, 4);
    run.see_goal(&rig.bot, "Hero rank", 4, 4);
    assert_eq!(rig.data(EventKind::BotGoal)[2]["what"], "[name] rank");
}

/// Run A finishes with items to bank (a 2 second wait after its steps end); run B starts the
/// moment the runner is free, which may be during that wait. A's bot.stopped comes before B's
/// bot.started, and A's outcome is its own.
#[test]
fn a_runs_stop_event_comes_before_the_next_runs_start_event() {
    let rig = rig("order");
    let cfg = BotConfig {
        bot_delay: 50,
        commands: vec![BotCommand::Stop],
        items: vec!["Fang".into()],
        bank_on_stop: true,
        ..BotConfig::default()
    };
    let raw = cfg.to_gbot_json().unwrap();
    rig.bot.load_gbot_str("bank.gbot", &raw).unwrap();
    let key = crate::script_library::risk::analyze_gbot_text(&raw).approval_key;
    rig.approve(&key, true);
    rig.bot.try_start_bot().unwrap();
    let a = rig.started(1);
    rig.wait_until("the runner to be free", |b| !b.runner.is_running());
    rig.load_by_hand(looping());
    rig.bot.try_start_bot().unwrap();
    let b = rig.started(2);
    rig.bot.stop_bot();
    let a_stop = rig.stopped(1);
    let b_stop = rig.stopped(2);
    let order: Vec<(EventKind, String)> = rig
        .events
        .lock()
        .iter()
        .map(|e| (e.kind, e.data["run_id"].as_str().unwrap_or("").to_string()))
        .collect();
    let a_id = a["run_id"].as_str().unwrap().to_string();
    let b_id = b["run_id"].as_str().unwrap().to_string();
    assert_eq!(
        order,
        [
            (EventKind::BotStarted, a_id.clone()),
            (EventKind::BotStopped, a_id),
            (EventKind::BotStarted, b_id.clone()),
            (EventKind::BotStopped, b_id),
        ]
    );
    assert_eq!(a_stop["outcome"], "finished", "{a_stop}");
    assert_eq!(b_stop["outcome"], "stopped_by_owner");
}

#[test]
fn account_hash_is_opaque_normalized_and_omitted_from_wire_events() {
    assert_eq!(account_hash(""), None);
    assert_eq!(account_hash("   "), None);
    let h1 = account_hash("Alice").expect("non-empty username");
    let h2 = account_hash("  aLiCe  ").expect("normalized username");
    let h3 = account_hash("Bob").expect("distinct username");
    assert_eq!(h1, h2);
    assert_ne!(h1, h3);
    assert_eq!(h1.len(), 16);
    assert!(h1.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert!(!h1.to_ascii_lowercase().contains("alice"));

    let run = ActiveRun::new(
        RunStart {
            origin: RunOrigin::Owner,
            kind: RunKind::SkuaCs,
            account: Some(h1.clone()),
            name: "Farm.cs".into(),
            approval_key: None,
            steps: None,
            kills: 0,
            drops: 0,
            scrub: Scrubber::new(),
        },
        Instant::now(),
        SystemTime::now(),
    );
    let end = RunEnd {
        fallback: (RunOutcome::Finished, "done".into()),
        kills: 1,
        drops: 0,
        scrub: Scrubber::new(),
    };
    let rec = run.record(&end, Instant::now(), SystemTime::now());
    assert_eq!(rec.account.as_deref(), Some(h1.as_str()));

    let dir = std::env::temp_dir().join(format!("bq-account-hash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = RunStore::new(dir.clone());
    store.save(&rec, SystemTime::now()).unwrap();
    let loaded = store.recent(1);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].account.as_deref(), Some(h1.as_str()));
    let raw = serde_json::to_string(&loaded[0]).unwrap();
    assert!(!raw.to_ascii_lowercase().contains("alice"));
    let payload = loaded[0].stopped_payload();
    assert!(payload.get("account").is_none(), "wire event must omit account: {payload}");
    let _ = std::fs::remove_dir_all(&dir);
}
