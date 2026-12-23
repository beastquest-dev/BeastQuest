//! Every message here goes to a stand-in server on this Mac. [`Discord::address`] panics in a test
//! that has none, so no test can reach Discord.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use serde_json::{Value, json};

use super::saved::{load, save};
use super::send::{Outcome, Target};
use super::vault::Vault;
use super::*;

const ID: &str = "123456789012345678";
const TOKEN: &str = "FAKEfakeTOKENtoken_-0123456789012345678901234567890123456789ABCDEFGH";
const MESSAGE: &str = "987654321098765432";
const HERO: &str = "Seedhero";
const NICK: &str = "Seednick";
const SERVER: &str = "Seedserver";

fn address() -> String {
    format!("https://discord.com/api/webhooks/{ID}/{TOKEN}")
}

fn hook() -> Webhook {
    Webhook::parse(&address()).unwrap()
}

fn who() -> Identity {
    let mut scrub = Scrubber::new();
    scrub.add_ip("203.0.113.9");
    Identity { character: HERO.into(), account: NICK.into(), server: SERVER.into(), scrub }
}

fn on() -> AlertSettings {
    AlertSettings { on: true, ..AlertSettings::default() }
}

fn quiet() -> AlertSettings {
    AlertSettings { live_status: false, ..on() }
}

fn record(run: &str, outcome: &str) -> Value {
    json!({
        "run_id": run, "origin": "owner", "name": "Example farm", "outcome": outcome, "reason": "It stopped.",
        "duration_s": 6120, "totals": { "kills": 318, "drops": 27, "goal_have": 27, "goal_need": 50 },
    })
}

fn goal(run: &str, what: &str) -> Input {
    Input::Goal { run: run.into(), what: what.into() }
}

/// Another webhook than [`hook`].
fn other_hook() -> Webhook {
    Webhook::parse(&address().replace(ID, "223456789012345678")).unwrap()
}

fn sent() -> Outcome {
    Outcome::Sent { id: Some(MESSAGE.into()), rest: None }
}

/// The rules with a clock the test moves.
struct Bench {
    core: Core,
    now: Clock,
}

impl Bench {
    fn new(settings: AlertSettings) -> Self {
        let mut core = Core::new(Pace::default());
        core.set_webhook(Some(hook()));
        core.set_settings(settings);
        Self { core, now: Clock { at: Instant::now(), unix: 1_800_000_000 } }
    }

    fn pass(&mut self, secs: u64) {
        self.now.at += Duration::from_secs(secs);
        self.now.unix += secs as i64;
    }

    fn give(&mut self, input: Input) {
        self.core.input(1, who(), input, self.now);
    }

    fn start(&mut self, run: &str) {
        self.give(Input::Started { run: run.into(), name: "Example farm".into() });
    }

    fn step(&mut self) -> Option<(self::core::Job, Value)> {
        match self.core.next(self.now) {
            Step::Send(job) => {
                let body = serde_json::from_slice(&job.body).unwrap();
                Some((job, body))
            }
            Step::Wait(_) => None,
        }
    }

    /// Sends everything that is due, answering each with `outcome`.
    fn drain(&mut self, outcome: impl Fn() -> Outcome) -> Vec<(Target, String)> {
        let mut out = Vec::new();
        for _ in 0..200 {
            let Some((job, body)) = self.step() else { break };
            out.push((job.target.clone(), body["content"].as_str().unwrap().to_string()));
            self.core.done(job, outcome(), self.now.at);
            self.pass(2);
        }
        out
    }

    fn texts(&mut self) -> Vec<String> {
        self.drain(sent).into_iter().map(|(_, t)| t).collect()
    }

    fn notes(&self) -> String {
        self.core.view(self.now.at).notes.join("\n")
    }
}

// ------------------------------------------------------------------ the address

#[test]
fn only_an_official_webhook_address_is_accepted() {
    assert!(Webhook::parse(&format!("  {}\n", address())).is_ok());
    assert!(Webhook::parse(&address().replace("discord.com", "discordapp.com")).is_ok());
    let good = address();
    let bad = [
        String::new(),
        good.replace("https://", "http://"),
        good.replace("https://", ""),
        good.replace("discord.com", "discord.com.example.com"),
        good.replace("discord.com", "example.com"),
        good.replace("discord.com", "evil-discord.com"),
        good.replace("discord.com", "ptb.discord.com"),
        good.replace("discord.com", "discord.com@example.com"),
        good.replace("discord.com", "user:pass@discord.com"),
        good.replace("discord.com", "discord.com:8443"),
        good.replace("/api/webhooks/", "/api/../webhooks/"),
        good.replace("/api/webhooks/", "/api/channels/"),
        good.replace("/api/webhooks/", "\\api\\webhooks\\"),
        good.replace(ID, "12ab"),
        good.replace(ID, ""),
        format!("{good}/messages/1"),
        format!("{good}?wait=true"),
        format!("{good}#x"),
        format!("https://discord.com/api/webhooks/{ID}/short"),
        format!("https://discord.com/api/webhooks/{ID}"),
        good.replace("fake", "fa ke"),
        good.replace("fake", "fa\nke"),
        good.replace("fake", "fa%2f"),
        "https://discord.gg/abcdef".into(),
    ];
    for b in bad {
        let e = Webhook::parse(&b).expect_err(&b);
        assert_eq!(e, NOT_A_WEBHOOK);
        assert!(!e.contains(TOKEN));
    }
}

#[test]
fn the_address_has_no_way_to_be_printed() {
    let h = hook();
    for shown in [format!("{h:?}"), format!("{:?}", Some(&h)), h.masked()] {
        assert!(!shown.contains(ID) && !shown.contains(TOKEN), "{shown}");
    }
    assert_eq!(h.masked(), "discord.com/api/webhooks/\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}");
    assert_eq!(h.secret_address(), address());
}

#[test]
fn a_webhook_address_in_text_is_cut() {
    let cut = cut_webhooks(&format!("see {} now, or discordapp.com/API/WebHooks/123456/ab", address()));
    assert_eq!(cut, "see [address] now, or [address]");
    let bare = text::plain(&Scrubber::new(), &format!("webhooks/{ID}/{TOKEN}"), 300);
    assert!(!bare.contains("FAKE") && !bare.contains(ID), "{bare}");
    assert_eq!(cut_webhooks("webhooks/ are fine\u{e9}"), "webhooks/ are fine\u{e9}");
}

// ------------------------------------------------------------------ what is told

#[test]
fn off_until_turned_on_and_given_an_address() {
    let settings = AlertSettings::default();
    assert!(!settings.on);
    assert!(!settings.show_character && !settings.show_account && !settings.show_server);
    let mut b = Bench::new(settings);
    b.start("r1");
    b.give(Input::Stopped(record("r1", "error")));
    assert!(b.step().is_none());

    let mut b = Bench::new(on());
    b.core.set_webhook(None);
    b.start("r1");
    b.give(Input::Stopped(record("r1", "error")));
    assert!(b.step().is_none());
    assert!(b.core.ask_test().is_err());
}

#[test]
fn turning_alerts_off_drops_what_is_waiting() {
    let mut b = Bench::new(on());
    b.start("r1");
    b.give(Input::Stopped(record("r1", "error")));
    b.core.set_settings(AlertSettings::default());
    b.core.set_settings(on());
    assert!(b.step().is_none());
}

#[test]
fn each_box_governs_its_own_message() {
    type Tick = fn(&mut AlertSettings, bool);
    let cases: [(&str, Tick, Input); 6] = [
        ("Failed", |s, v| s.stopped = v, Input::Stopped(record("r1", "error"))),
        ("Finished", |s, v| s.finished = v, Input::Stopped(record("r1", "finished"))),
        ("Stalled", |s, v| s.stalled = v, Input::Stalled { reason: "No kills.".into() }),
        ("Logged in again", |s, v| s.relogin = v, Input::Recovered { relog: true }),
        ("Drop", |s, v| s.drops = v, Input::Drops(vec!["Example Gem".into()])),
        ("Goal reached", |s, v| s.goals = v, goal("r1", "Example rank 10")),
    ];
    for (title, set, input) in cases {
        for ticked in [true, false] {
            let mut s = quiet();
            s.drop_names = vec![" example gem ".into()];
            set(&mut s, ticked);
            let mut b = Bench::new(s);
            b.start("r1");
            b.give(input.clone());
            let texts = b.texts();
            assert_eq!(texts.len(), usize::from(ticked), "{title} {ticked}: {texts:?}");
            assert!(texts.iter().all(|t| t.starts_with(&format!("**BeastQuest \u{2022} {title}**"))), "{texts:?}");
        }
    }
}

#[test]
fn only_the_named_drops_are_told() {
    let mut b = Bench::new(AlertSettings { drops: true, drop_names: vec!["Example Gem".into()], ..quiet() });
    b.start("r1");
    b.give(Input::Drops(vec!["Other".into(), "Example Gem".into()]));
    let texts = b.texts();
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("Example Gem") && !texts[0].contains("Other"));
}

#[test]
fn the_owners_own_stop_is_not_news() {
    let mut b = Bench::new(quiet());
    b.start("r1");
    b.give(Input::Stopped(record("r1", "stopped_by_owner")));
    b.give(Input::Stopped(record("r2", "refused")));
    assert!(b.texts().is_empty());
    let mut refused = record("r3", "refused");
    refused["origin"] = json!("scheduler");
    b.give(Input::Stopped(refused));
    assert!(b.texts()[0].contains("Did not start"));
}

#[test]
fn a_finished_run_tells_its_goal_when_only_goals_are_ticked() {
    let mut b = Bench::new(AlertSettings { finished: false, ..quiet() });
    b.give(Input::Stopped(record("r1", "finished")));
    assert!(b.texts().is_empty(), "27 of 50 is not reached");
    let mut done = record("r2", "finished");
    done["totals"]["goal_have"] = json!(50);
    b.give(Input::Stopped(done));
    let texts = b.texts();
    assert!(texts[0].contains("Goal reached") && texts[0].contains("Goal: 50 of 50"), "{texts:?}");
}

#[test]
fn a_login_is_a_relogin_only_after_a_logout_in_a_run() {
    let mut b = Bench::new(quiet());
    b.give(Input::Logout);
    b.give(Input::Login);
    b.start("r1");
    b.give(Input::Login);
    assert!(b.texts().is_empty());
    b.give(Input::Logout);
    b.give(Input::Login);
    b.give(Input::Recovered { relog: true });
    assert_eq!(b.texts().len(), 1, "one relogin, told once");
}

#[test]
fn routine_news_repeats_after_ten_minutes_but_every_run_end_is_told() {
    let mut b = Bench::new(quiet());
    b.start("r1");
    let stall = || Input::Stalled { reason: "No kills.".into() };
    b.give(stall());
    b.pass(300);
    b.give(stall());
    assert_eq!(b.texts().len(), 1);
    b.pass(400);
    b.give(stall());
    assert_eq!(b.texts().len(), 1);
    // Two runs give up within a minute; the same record twice is one message.
    b.give(Input::Stopped(record("r1", "stall_gave_up")));
    b.give(Input::Stopped(record("r1", "stall_gave_up")));
    b.give(Input::Stopped(record("r2", "stall_gave_up")));
    assert_eq!(b.texts().len(), 2);
}

#[test]
fn the_end_of_a_run_replaces_its_waiting_stall() {
    let mut b = Bench::new(quiet());
    b.start("r1");
    b.give(Input::Stalled { reason: "No kills.".into() });
    b.give(Input::Stopped(record("r1", "stall_gave_up")));
    let texts = b.texts();
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("Gave up"));
}

// ------------------------------------------------------------------ names and text

#[test]
fn names_are_cut_unless_their_box_is_ticked() {
    let dirty = format!("{HERO} on {SERVER} ({NICK}) at 203.0.113.9 in /Users/{HERO}/x.gbot, {}", address());
    let mut stop = record("r1", "error");
    stop["name"] = json!(dirty);
    stop["reason"] = json!(dirty);
    let boxes = [("Character", HERO), ("Account", NICK), ("Server", SERVER)];
    for ticked in 0..8 {
        let has = |i: usize| ticked & (1 << i) != 0;
        let mut b = Bench::new(AlertSettings {
            show_character: has(0),
            show_account: has(1),
            show_server: has(2),
            drops: true,
            drop_names: vec![dirty.clone()],
            ..on()
        });
        b.give(Input::Started { run: "r1".into(), name: dirty.clone() });
        b.give(Input::Moved { kills: 1, drops: 0, phase: Some(dirty.clone()) });
        let mut all = b.texts();
        b.give(Input::Drops(vec![dirty.clone()]));
        b.give(goal("r1", &dirty));
        b.give(Input::Stalled { reason: dirty.clone() });
        all.extend(b.texts());
        b.give(Input::Stopped(stop.clone()));
        all.extend(b.texts());
        assert!(all.len() >= 6, "{all:?}");
        for text in &all {
            for (i, (label, value)) in boxes.iter().enumerate() {
                // Only its own line may hold it.
                let line = format!("\n{label}: {value}");
                assert_eq!(text.contains(&line), has(i), "{ticked} {text}");
                assert!(!text.replace(&line, "").contains(value), "{ticked} {value} in {text}");
            }
            for never in ["203.0.113.9", "/Users", ".gbot", ID, TOKEN] {
                assert!(!text.contains(never), "{never} in {text}");
            }
        }
        assert!(!b.notes().contains(HERO));
    }
}

#[test]
fn names_stay_cut_after_the_tab_logs_out() {
    let mut b = Bench::new(quiet());
    b.start("r1");
    b.core.input(1, Identity::default(), Input::Stopped({
        let mut r = record("r1", "disconnected");
        r["reason"] = json!(format!("{HERO} was logged out"));
        r
    }), b.now);
    let texts = b.texts();
    assert!(texts[0].contains("was logged out") && !texts[0].contains(HERO), "{texts:?}");
}

/// The scrubber cuts most addresses before this, so the rule is checked on its own.
#[test]
fn an_address_in_a_name_is_only_words() {
    for link in ["https://example.com", "discord://example", "http://a"] {
        assert!(!super::text::escape(link).contains("://"), "{link}");
    }
}

#[test]
fn nothing_can_ping_link_or_format() {
    let mut b = Bench::new(on());
    let nasty = "@everyone <@123> [x](https://example.com) **b** `c` ||s|| \\";
    b.give(Input::Started { run: "r1".into(), name: nasty.into() });
    b.give(goal("r1", nasty));
    b.core.ask_test().unwrap();
    let mut n = 0;
    while let Some((job, body)) = b.step() {
        assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));
        assert_eq!(body["flags"], json!(4));
        let text = body["content"].as_str().unwrap();
        for raw in ["@everyone", "://", "<@1", "](", " **b**", " `c`", " ||s"] {
            assert!(!text.contains(raw), "{raw} in {text}");
        }
        n += 1;
        b.core.done(job, sent(), b.now.at);
        b.pass(2);
    }
    assert_eq!(n, 3);
}

#[test]
fn a_message_fits_discords_limit() {
    let body: Value = serde_json::from_slice(&text::body(&"\u{1F409}".repeat(3000))).unwrap();
    assert_eq!(body["content"].as_str().unwrap().encode_utf16().count(), 2000);
}

#[test]
fn a_test_message_holds_nothing_from_the_game() {
    let mut b = Bench::new(AlertSettings { show_character: true, show_account: true, show_server: true, ..on() });
    b.start("r1");
    b.core.ask_test().unwrap();
    let (job, body) = b.step().unwrap();
    assert_eq!(body["content"], "**BeastQuest \u{2022} Test**\nAlerts from BeastQuest will show up here.");
    b.core.done(job, sent(), b.now.at);
    let v = b.core.view(b.now.at);
    assert!(v.tested && !v.testing);
    // Another address has not been tested.
    b.core.set_webhook(Some(Webhook::parse(&address().replace("discord.com", "discordapp.com")).unwrap()));
    assert!(!b.core.view(b.now.at).tested);
}

// ------------------------------------------------------------------ the status message

#[test]
fn one_status_message_per_run_is_edited_in_place() {
    let mut b = Bench::new(on());
    b.start("r1");
    let first = b.drain(sent);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, Target::New);
    assert!(first[0].1.contains("Running") && first[0].1.contains("Script: Example farm"));
    // Kills come in every second for two minutes: a few edits, never a new message.
    let mut edits = Vec::new();
    for _ in 0..120 {
        b.give(Input::Moved { kills: 1, drops: 0, phase: None });
        if let Some((job, body)) = b.step() {
            edits.push((job.target.clone(), body["content"].as_str().unwrap().to_string()));
            b.core.done(job, sent(), b.now.at);
        }
        b.pass(1);
    }
    assert!((3..=5).contains(&edits.len()), "{}", edits.len());
    assert!(edits.iter().all(|(t, _)| *t == Target::Edit(MESSAGE.into())));
    b.give(Input::Stopped(record("r1", "stopped_by_owner")));
    let last = b.drain(sent);
    assert_eq!(last.len(), 1, "a change of state does not wait: {last:?}");
    assert_eq!(last[0].0, Target::Edit(MESSAGE.into()));
    assert!(last[0].1.contains("Stopped") && last[0].1.contains("Kills: 318") && last[0].1.contains("1 h 42 min"));
    b.start("r2");
    assert_eq!(b.drain(sent)[0].0, Target::New, "a new run gets its own message");
}

#[test]
fn a_deleted_status_message_is_not_posted_again() {
    let mut b = Bench::new(on());
    b.start("r1");
    b.drain(sent);
    b.give(Input::Stalled { reason: "No kills.".into() });
    let after = b.drain(|| Outcome::MessageGone);
    assert_eq!(after.iter().filter(|(t, _)| matches!(t, Target::Edit(_))).count(), 1);
    b.give(Input::Recovered { relog: false });
    assert!(b.drain(sent).is_empty());
    // Alerts still work.
    b.give(Input::Stopped(record("r1", "error")));
    assert_eq!(b.texts().len(), 1);
}

#[test]
fn a_status_post_that_may_have_arrived_is_not_repeated() {
    let mut b = Bench::new(on());
    b.start("r1");
    assert_eq!(b.drain(|| Outcome::Unsure).len(), 1);
    b.pass(600);
    b.give(Input::Moved { kills: 5, drops: 0, phase: None });
    assert!(b.drain(sent).is_empty());
}

#[test]
fn a_failed_last_edit_is_tried_until_it_arrives() {
    let mut b = Bench::new(on());
    b.start("r1");
    b.drain(sent);
    b.give(Input::Stopped(record("r1", "stopped_by_owner")));
    let (job, _) = b.step().unwrap();
    b.core.done(job, Outcome::Unsure, b.now.at);
    assert!(!b.core.idle());
    b.pass(60);
    assert!(b.drain(sent)[0].1.contains("Stopped"));
    assert!(b.core.idle());
}

#[test]
fn a_closed_tab_does_not_leave_a_running_status() {
    let mut b = Bench::new(on());
    b.start("r1");
    b.drain(sent);
    b.give(Input::TabClosed);
    assert!(b.drain(sent)[0].1.contains("Tab closed"));
}

// ------------------------------------------------------------------ waiting, retrying, stopping

#[test]
fn discords_wait_is_obeyed_and_nothing_is_lost() {
    let mut b = Bench::new(on());
    b.start("r1");
    b.give(Input::Stopped(record("r1", "error")));
    let (job, _) = b.step().unwrap();
    b.core.done(job, Outcome::Limited(Duration::from_millis(90_500)), b.now.at);
    b.core.ask_test().unwrap();
    b.pass(90);
    assert!(b.step().is_none(), "nothing at all goes out in the wait");
    b.pass(1);
    let texts = b.texts();
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("Failed")));
}

#[test]
fn requests_keep_their_distance() {
    let mut b = Bench::new(quiet());
    b.give(Input::Stopped(record("r1", "error")));
    b.give(Input::Stopped(record("r2", "error")));
    let (job, _) = b.step().unwrap();
    b.core.done(job, sent(), b.now.at);
    b.pass(1);
    assert!(b.step().is_none());
    b.pass(1);
    let (job, _) = b.step().unwrap();
    b.core.done(job, Outcome::Sent { id: None, rest: Some(Duration::from_secs(9)) }, b.now.at);
    b.give(Input::Stopped(record("r3", "error")));
    b.pass(8);
    assert!(b.step().is_none(), "Discord's own count said 9 seconds");
    b.pass(1);
    assert!(b.step().is_some());
}

#[test]
fn a_deleted_webhook_stops_everything_until_there_is_a_new_address() {
    let mut b = Bench::new(on());
    b.start("r1");
    b.give(Input::Stopped(record("r1", "error")));
    let (job, _) = b.step().unwrap();
    b.core.done(job, Outcome::Gone, b.now.at);
    b.pass(3600);
    b.start("r2");
    b.give(Input::Stopped(record("r2", "error")));
    assert!(b.step().is_none());
    assert!(b.core.ask_test().is_err());
    assert!(!b.core.listening());
    assert!(b.core.view(b.now.at).stopped_by_discord.is_some());
    b.core.set_webhook(Some(hook()));
    b.give(Input::Stopped(record("r3", "error")));
    assert_eq!(b.texts().len(), 1);
}

#[test]
fn a_late_answer_for_an_old_address_says_nothing_about_the_new_one() {
    let mut b = Bench::new(quiet());
    b.give(Input::Stopped(record("r1", "error")));
    let (job, _) = b.step().unwrap();
    b.core.set_webhook(Some(Webhook::parse(&address().replace(ID, "223456789012345678")).unwrap()));
    b.core.done(job, Outcome::Gone, b.now.at);
    assert!(b.core.listening());
    assert!(b.step().is_none(), "what was meant for the old channel stays out of the new one");
}

#[test]
fn a_run_end_outlasts_a_long_outage_and_routine_news_does_not() {
    let mut b = Bench::new(quiet());
    b.start("r1");
    b.give(goal("r1", "Example rank 10"));
    b.give(Input::Stopped(record("r1", "error")));
    for _ in 0..(70 * 4) {
        if let Some((job, _)) = b.step() {
            b.core.no_route(job, "the proxy is down", b.now.at);
        }
        b.pass(15);
    }
    assert!(b.core.view(b.now.at).route_down);
    let texts = b.texts();
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].contains("Failed") && texts[0].contains("Happened: <t:1800000000:f>"), "{texts:?}");
    assert!(!b.core.view(b.now.at).route_down);
}

#[test]
fn routine_news_is_tried_three_times_and_never_after_a_maybe() {
    let mut b = Bench::new(quiet());
    let mut tries = 0;
    b.give(goal("r1", "a"));
    for _ in 0..100 {
        tries += b.drain(|| Outcome::Retry("Discord had a problem".into())).len();
        b.pass(10);
    }
    assert_eq!(tries, 3);
    b.give(goal("r1", "b"));
    assert_eq!(b.drain(|| Outcome::Unsure).len(), 1);
    b.pass(600);
    assert!(b.step().is_none());
    b.give(Input::Stopped(record("r1", "error")));
    assert_eq!(b.drain(|| Outcome::Unsure).len(), 1);
    b.pass(600);
    assert_eq!(b.texts().len(), 1, "a run's end is tried again");
}

#[test]
fn a_full_queue_drops_routine_news_first() {
    let mut b = Bench::new(quiet());
    b.give(Input::Stopped(record("r1", "error")));
    for i in 0..80 {
        b.give(goal("r1", &format!("goal {i}.")));
    }
    let texts = b.texts();
    assert_eq!(texts.len(), 50);
    assert!(texts[0].contains("Failed"));
    assert!(texts[1].contains("goal 31.") && texts[49].contains("goal 79."), "{:?}", (&texts[1], &texts[49]));
}

/// The end of a run stays silent about a goal only when that goal was told.
#[test]
fn a_goal_is_told_in_every_run_that_reaches_it() {
    let mut b = Bench::new(AlertSettings { finished: false, ..quiet() });
    let end = |run: &str| {
        let mut v = record(run, "finished");
        v["totals"]["goal_have"] = json!(50);
        Input::Stopped(v)
    };
    for run in ["r1", "r2"] {
        b.start(run);
        b.give(goal(run, "Example Gem, 50 of 50"));
        b.give(goal(run, "Example Gem, 50 of 50"));
        b.give(end(run));
        let texts = b.texts();
        assert_eq!(texts.len(), 1, "{run}: {texts:?}");
        assert!(texts[0].contains("Example Gem"), "{run}: {texts:?}");
    }
    // Told to another channel, or with the box off, is not told here.
    let changes: [fn(&mut Core); 2] = [
        |c| c.set_webhook(Some(other_hook())),
        |c| {
            let s = c.settings().clone();
            c.set_settings(AlertSettings { goals: false, ..s.clone() });
            c.set_settings(s);
        },
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let run = format!("c{i}");
        b.start(&run);
        b.give(goal(&run, "Example Gem, 50 of 50"));
        change(&mut b.core);
        b.give(end(&run));
        let texts = b.texts();
        assert_eq!(texts.len(), 1, "{run}: {texts:?}");
        assert!(texts[0].contains("Goal: 50 of 50"), "{run}: {texts:?}");
    }
    // Reached while the box was off, so it was never put in the queue.
    let s = b.core.settings().clone();
    b.start("r3");
    b.core.set_settings(AlertSettings { goals: false, ..s.clone() });
    b.give(goal("r3", "Example Gem, 50 of 50"));
    b.core.set_settings(s);
    b.give(end("r3"));
    assert_eq!(b.texts().len(), 1);
}

#[test]
fn taking_an_address_away_and_back_does_not_end_discords_wait() {
    let wait = || Outcome::Limited(Duration::from_secs(90));
    // The answer comes before the address is taken away, while it is away, or once it is back.
    for late in 0..3 {
        let mut b = Bench::new(quiet());
        b.give(Input::Stopped(record("r1", "error")));
        let (job, _) = b.step().unwrap();
        let mut job = Some(job);
        for (step, address) in [None, Some(other_hook()), Some(hook())].into_iter().enumerate() {
            if step == [0, 1, 9][late] {
                b.core.done(job.take().unwrap(), wait(), b.now.at);
            }
            b.core.set_webhook(address);
            if step == 1 {
                b.core.ask_test().unwrap();
                let (job, _) = b.step().expect("another webhook has no wait");
                b.core.done(job, sent(), b.now.at);
            }
        }
        if let Some(job) = job {
            b.core.done(job, wait(), b.now.at);
        }
        b.core.ask_test().unwrap();
        b.pass(89);
        assert!(b.step().is_none(), "case {late}");
        b.pass(1);
        assert!(b.step().is_some(), "case {late}");
    }
}

#[test]
fn turning_alerts_off_cancels_a_waiting_test() {
    let mut b = Bench::new(quiet());
    b.core.ask_test().unwrap();
    b.core.set_settings(AlertSettings::default());
    assert!(b.step().is_none());
    assert!(!b.core.view(b.now.at).testing && b.notes().contains("Test canceled"));
    // With alerts off a test can still be asked for, and another choice does not cancel it.
    b.core.ask_test().unwrap();
    b.core.set_settings(AlertSettings { drops: true, ..AlertSettings::default() });
    assert!(b.step().is_some());
}

// ------------------------------------------------------------------ against a stand-in server

#[derive(Clone, Debug)]
struct Seen {
    line: String,
    head: String,
    body: Value,
}

struct Fake {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

/// Answers the first requests with `answers` in turn, the rest with a sent message.
fn fake(answers: Vec<String>) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        let mut answers = answers.into_iter();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut from = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            while from.read_line(&mut head).is_ok_and(|n| n > 2) {}
            let len = head
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
                .unwrap_or(0);
            let mut body = vec![0; len];
            from.read_exact(&mut body).unwrap();
            log.lock().push(Seen {
                line: head.lines().next().unwrap_or("").into(),
                head,
                body: serde_json::from_slice(&body).unwrap_or(Value::Null),
            });
            let answer = answers.next().unwrap_or_else(|| reply("200 OK", "", &format!("{{\"id\":\"{MESSAGE}\"}}")));
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    Fake { base, seen }
}

fn reply(status: &str, headers: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

fn discord(base: &str) -> Discord {
    let mut d = Discord::new(Duration::from_secs(5));
    d.stand_in = Some(base.into());
    d
}

fn one(target: &Target, answer: String) -> (Outcome, Vec<Seen>) {
    let f = fake(vec![answer]);
    let outcome = discord(&f.base).send(&hook(), None, target, text::body("hi"));
    let seen = f.seen.lock().clone();
    (outcome, seen)
}

#[test]
fn a_post_and_an_edit_use_discords_webhook_calls() {
    let ok = || reply("200 OK", "", &format!("{{\"id\":\"{MESSAGE}\"}}"));
    let (outcome, seen) = one(&Target::New, ok());
    assert_eq!(outcome, sent());
    assert_eq!(seen[0].line, format!("POST /api/webhooks/{ID}/{TOKEN}?wait=true HTTP/1.1"));
    assert_eq!(seen[0].body, json!({ "content": "hi", "allowed_mentions": { "parse": [] }, "flags": 4 }));
    let head = seen[0].head.to_ascii_lowercase();
    assert!(!head.contains("user-agent") && !head.contains("referer") && !head.contains("cookie"), "{head}");
    let (_, seen) = one(&Target::Edit(MESSAGE.into()), ok());
    assert_eq!(seen[0].line, format!("PATCH /api/webhooks/{ID}/{TOKEN}/messages/{MESSAGE} HTTP/1.1"));
}

#[test]
fn every_answer_is_read_for_what_it_means() {
    let new = Target::New;
    let edit = Target::Edit(MESSAGE.into());
    let limited = |h: &str, b: &str| one(&new, reply("429 Too Many Requests", h, b)).0;
    assert_eq!(limited("Retry-After: 7\r\n", ""), Outcome::Limited(Duration::from_secs(7)));
    assert_eq!(limited("", "{\"retry_after\":1.5}"), Outcome::Limited(Duration::from_millis(1500)));
    assert_eq!(limited("Retry-After: 3\r\n", "{\"retry_after\":9}"), Outcome::Limited(Duration::from_secs(9)));
    for odd in ["Retry-After: soon\r\n", "Retry-After: -4\r\n", "Retry-After: NaN\r\n", ""] {
        assert_eq!(limited(odd, "<html>"), Outcome::Limited(Duration::from_secs(60)), "{odd}");
    }
    assert!(matches!(limited("Retry-After: 1e300\r\n", ""), Outcome::Limited(_)));
    assert_eq!(one(&new, reply("404 Not Found", "", "{\"code\":10015}")).0, Outcome::Gone);
    assert_eq!(one(&edit, reply("404 Not Found", "", "{\"code\":10015}")).0, Outcome::Gone);
    assert_eq!(one(&edit, reply("404 Not Found", "", "{\"code\":10008}")).0, Outcome::MessageGone);
    assert_eq!(one(&new, reply("401 Unauthorized", "", "")).0, Outcome::Gone);
    assert_eq!(one(&new, reply("400 Bad Request", "", "")).0, Outcome::Refused(400));
    assert!(matches!(one(&new, reply("502 Bad Gateway", "", "")).0, Outcome::Retry(_)));
    // An ID that is not an ID never becomes part of an address.
    let odd = one(&new, reply("200 OK", "", "{\"id\":\"../../x\"}")).0;
    assert_eq!(odd, Outcome::Sent { id: None, rest: None });
    let used = "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset-After: 4\r\n";
    assert_eq!(one(&new, reply("204 No Content", used, "")).0, Outcome::Sent { id: None, rest: Some(Duration::from_secs(4)) });
    let left = "X-RateLimit-Remaining: 3\r\nX-RateLimit-Reset-After: 4\r\n";
    assert_eq!(one(&new, reply("204 No Content", left, "")).0, Outcome::Sent { id: None, rest: None });
}

#[test]
fn a_redirect_is_not_followed() {
    let other = fake(vec![]);
    let to = format!("Location: {}/stolen\r\n", other.base);
    for code in ["301 Moved", "302 Found", "307 Temporary Redirect", "308 Permanent Redirect"] {
        let (outcome, seen) = one(&Target::New, reply(code, &to, ""));
        assert!(matches!(outcome, Outcome::Refused(_)), "{outcome:?}");
        assert_eq!(seen.len(), 1);
    }
    assert!(other.seen.lock().is_empty());
}

/// Catches every trace line in the process that holds the address, from any library.
struct Catcher {
    network_lines: std::sync::atomic::AtomicUsize,
    leaks: Mutex<Vec<String>>,
}

struct Lines(String);

impl tracing::field::Visit for Lines {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{field}={value:?} "));
    }
}

impl Catcher {
    fn look(&self, meta: &tracing::Metadata<'_>, lines: Lines) {
        if meta.target().starts_with("hyper") || meta.target().starts_with("reqwest") {
            self.network_lines.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if lines.0.contains(TOKEN) {
            self.leaks.lock().push(format!("{}: {}", meta.target(), lines.0));
        }
    }
}

impl tracing::Subscriber for &'static Catcher {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let mut lines = Lines(String::new());
        span.record(&mut lines);
        self.look(span.metadata(), lines);
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut lines = Lines(String::new());
        event.record(&mut lines);
        self.look(event.metadata(), lines);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn the_address_is_in_no_error_note_or_trace_line() {
    static CATCHER: Catcher =
        Catcher { network_lines: std::sync::atomic::AtomicUsize::new(0), leaks: Mutex::new(Vec::new()) };
    tracing::subscriber::set_global_default(&CATCHER).expect("another test took the trace lines");
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", l.local_addr().unwrap())
    };
    let mut outcomes = vec![discord(&closed).send(&hook(), None, &Target::New, text::body("hi"))];
    assert!(matches!(outcomes[0], Outcome::Retry(_)));
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut slow = Discord::new(Duration::from_millis(200));
    slow.stand_in = Some(format!("http://{}", silent.local_addr().unwrap()));
    outcomes.push(slow.send(&hook(), None, &Target::New, text::body("hi")));
    assert_eq!(outcomes[1], Outcome::Unsure);
    // A proxy that is not there: an error, never a direct connection.
    let f = fake(vec![]);
    let proxy = reqwest::Url::parse(&closed.replace("http", "socks5h")).unwrap();
    outcomes.push(discord(&f.base).send(&hook(), Some(proxy), &Target::New, text::body("hi")));
    assert!(matches!(outcomes[2], Outcome::Retry(_)), "{:?}", outcomes[2]);
    assert!(f.seen.lock().is_empty());
    for code in ["404 Not Found", "500 Oops", "400 Bad Request", "200 OK"] {
        outcomes.push(one(&Target::New, reply(code, "", &address())).0);
    }
    for outcome in outcomes {
        assert!(!format!("{outcome:?}").contains(TOKEN));
        let mut b = Bench::new(quiet());
        b.give(Input::Stopped(record("r1", "error")));
        let (job, _) = b.step().unwrap();
        b.core.done(job, outcome, b.now.at);
        assert!(!format!("{:?}", b.core.view(b.now.at)).contains(TOKEN));
    }
    assert!(CATCHER.network_lines.load(std::sync::atomic::Ordering::Relaxed) > 0, "nothing was watched");
    assert_eq!(*CATCHER.leaks.lock(), Vec::<String>::new());
}

// ------------------------------------------------------------------ the whole way

fn alerts(base: &str, route: Route) -> Alerts {
    let ms = Duration::from_millis;
    let a = Alerts::start_with(route, discord(base), Pace { gap: ms(5), status_every: ms(20), retry: ms(5) });
    a.set_webhook(Some(hook()));
    a
}

fn identity() -> IdentityFn {
    Arc::new(who)
}

const DONE: Duration = Duration::from_secs(20);

#[test]
fn a_run_goes_from_the_games_events_to_the_channel() {
    let f = fake(vec![]);
    let a = alerts(&f.base, Box::new(|| Ok(None)));
    let hub = Arc::new(EventHub::default());
    a.attach(1, &hub, identity());
    assert!(!hub.wants(EventKind::BotStopped), "nothing is built while alerts are off");
    a.set_settings(on());
    assert!(!hub.wants(EventKind::PacketIn) && !hub.wants(EventKind::PacketOut));
    hub.publish(EventKind::BotStarted, || json!({ "run_id": "r1", "name": "Example farm" }));
    assert!(a.finish(DONE));
    hub.publish(EventKind::MonsterKilled, || json!({ "name": HERO }));
    hub.publish(EventKind::Drop, || json!({ "items": [{ "name": HERO }] }));
    hub.publish(EventKind::BotProgress, || json!({ "phase_label": "hunting" }));
    hub.publish(EventKind::Logout, || json!({}));
    hub.publish(EventKind::Login, || json!({ "username": HERO }));
    assert!(a.finish(DONE));
    hub.publish(EventKind::BotStopped, || record("r1", "finished"));
    assert!(a.finish(DONE));
    let seen = f.seen.lock().clone();
    let texts: Vec<&str> = seen.iter().map(|s| s.body["content"].as_str().unwrap()).collect();
    let posts = |title: &str| {
        seen.iter().filter(|s| s.line.starts_with("POST") && s.body["content"].as_str().unwrap().contains(title)).count()
    };
    assert_eq!((posts("Running"), posts("Logged in again"), posts("Finished")), (1, 1, 1), "{texts:#?}");
    let last_edit = seen.iter().rfind(|s| s.line.starts_with("PATCH")).unwrap();
    assert!(last_edit.body["content"].as_str().unwrap().contains("Finished"));
    assert!(texts.iter().any(|t| t.contains("Kills: 1\nDrops: 1")), "{texts:#?}");
    assert!(texts.iter().all(|t| !t.contains(HERO)), "{texts:#?}");
    let subscribers = hub.subscriber_count();
    a.detach(1);
    assert_eq!(hub.subscriber_count(), subscribers - 1);
}

#[test]
fn finish_waits_for_the_message_on_its_way() {
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let a = alerts(&format!("http://{}", silent.local_addr().unwrap()), Box::new(|| Ok(None)));
    let hub = Arc::new(EventHub::default());
    a.attach(1, &hub, identity());
    a.set_settings(on());
    // Only a status message: while it is on its way, nothing else is waiting.
    hub.publish(EventKind::BotStarted, || json!({ "run_id": "r1", "name": "Example farm" }));
    let _held = silent.accept().unwrap();
    assert!(!a.finish(Duration::from_millis(200)));
}

#[test]
fn a_deleted_webhook_ends_the_requests_and_the_listening() {
    let f = fake(vec![reply("404 Not Found", "", "{\"code\":10015}")]);
    let a = alerts(&f.base, Box::new(|| Ok(None)));
    let hub = Arc::new(EventHub::default());
    a.attach(1, &hub, identity());
    a.set_settings(quiet());
    hub.publish(EventKind::BotStopped, || record("r1", "error"));
    let end = Instant::now() + DONE;
    while hub.wants(EventKind::BotStopped) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!hub.wants(EventKind::BotStopped));
    hub.publish(EventKind::BotStopped, || record("r2", "error"));
    assert!(a.send_test().is_err());
    assert!(a.finish(DONE));
    assert_eq!(f.seen.lock().len(), 1);
}

/// Something the sending thread asks for that holds it up the first time, until it is let go.
struct Hold {
    asked: mpsc::Receiver<()>,
    go: Option<mpsc::Sender<()>>,
}

fn hold() -> (Hold, impl Fn() + Send + Sync + 'static) {
    let (asked_tx, asked) = mpsc::channel();
    let (go, go_rx) = mpsc::channel::<()>();
    let (asked_tx, go_rx) = (Mutex::new(asked_tx), Mutex::new(go_rx));
    let wait = move || {
        let _ = asked_tx.lock().send(());
        // Ends for good once the other side is dropped.
        let _ = go_rx.lock().recv();
    };
    (Hold { asked, go: Some(go) }, wait)
}

impl Hold {
    fn reached(&self) {
        self.asked.recv_timeout(DONE).unwrap();
    }

    fn let_go(&mut self) {
        self.go = None;
    }
}

/// Events in the inbox, events the sending thread has in hand, and a message about to leave.
#[test]
fn nothing_from_before_an_address_change_reaches_the_new_one() {
    for to in [None, Some(other_hook())] {
        // The thread is held at the route, with a test in hand and events in the inbox.
        let f = fake(vec![]);
        let (mut at_route, wait) = hold();
        let a = alerts(&f.base, Box::new(move || {
            wait();
            Ok(None)
        }));
        let hub = Arc::new(EventHub::default());
        a.attach(1, &hub, identity());
        a.set_settings(on());
        a.send_test().unwrap();
        at_route.reached();
        hub.publish(EventKind::BotStarted, || json!({ "run_id": "r1", "name": "Example farm" }));
        hub.publish(EventKind::MonsterKilled, || json!({ "name": "Example" }));
        hub.publish(EventKind::BotStopped, || record("r1", "error"));
        a.set_webhook(to.clone());
        a.set_webhook(Some(other_hook()));
        at_route.let_go();
        assert!(a.finish(DONE));
        assert!(f.seen.lock().is_empty(), "{:?}", f.seen.lock());

        // The thread is held while it reads what it took from the inbox.
        let (mut at_names, wait) = hold();
        a.attach(2, &hub, Arc::new(move || {
            wait();
            who()
        }));
        a.detach(1);
        hub.publish(EventKind::BotStopped, || record("r2", "error"));
        at_names.reached();
        a.set_webhook(to);
        a.set_webhook(Some(hook()));
        at_names.let_go();
        assert!(a.finish(DONE));
        assert!(f.seen.lock().is_empty(), "{:?}", f.seen.lock());
        hub.publish(EventKind::BotStopped, || record("r3", "error"));
        assert!(a.finish(DONE));
        assert_eq!(f.seen.lock().len(), 1, "news from after the change is told");
        assert!(f.seen.lock()[0].line.contains(ID));
    }
}

#[test]
fn a_test_for_the_old_address_is_not_sent_once_there_is_a_new_one() {
    let f = fake(vec![]);
    let (mut at_route, wait) = hold();
    let a = alerts(&f.base, Box::new(move || {
        wait();
        Ok(None)
    }));
    a.send_test().unwrap();
    at_route.reached();
    a.set_webhook(Some(other_hook()));
    a.send_test().unwrap();
    at_route.let_go();
    assert!(a.finish(DONE));
    let seen = f.seen.lock();
    assert_eq!(seen.len(), 1);
    assert!(!seen[0].line.contains(ID), "it went to the old address");
}

#[test]
fn turning_alerts_off_stops_a_message_about_to_leave() {
    for test in [true, false] {
        let f = fake(vec![]);
        let (mut at_route, wait) = hold();
        let a = alerts(&f.base, Box::new(move || {
            wait();
            Ok(None)
        }));
        let hub = Arc::new(EventHub::default());
        a.attach(1, &hub, identity());
        a.set_settings(quiet());
        if test {
            a.send_test().unwrap();
        } else {
            hub.publish(EventKind::BotStopped, || record("r1", "error"));
        }
        at_route.reached();
        hub.publish(EventKind::BotStopped, || record("r2", "error"));
        a.set_settings(AlertSettings::default());
        a.set_settings(quiet());
        at_route.let_go();
        assert!(a.finish(DONE));
        assert!(f.seen.lock().is_empty(), "{:?}", f.seen.lock());
    }
}

#[test]
fn the_inbox_keeps_its_limit_and_the_end_of_a_run() {
    let f = fake(vec![]);
    let (mut at_route, wait) = hold();
    let a = alerts(&f.base, Box::new(move || {
        wait();
        Ok(None)
    }));
    let hub = Arc::new(EventHub::default());
    a.attach(1, &hub, identity());
    a.set_settings(AlertSettings { drops: true, drop_names: (0..1000).map(|i| format!("Example {i}")).collect(), ..on() });
    a.send_test().unwrap();
    at_route.reached();
    hub.publish(EventKind::BotStopped, || record("r1", "error"));
    for i in 0..1000 {
        hub.publish(EventKind::Drop, || json!({ "items": [{ "name": format!("Example {i}") }] }));
        assert!(a.shared.inbox.lock().items.len() <= INBOX_MAX, "after drop {i}");
    }
    assert_eq!(a.shared.inbox.lock().items.len(), INBOX_MAX);
    at_route.let_go();
    assert!(a.finish(DONE));
    let seen = f.seen.lock();
    assert!(seen.iter().any(|s| s.body["content"].as_str().unwrap().contains("Failed")), "the run's end was dropped");
}

#[test]
fn a_blocked_route_opens_no_connection() {
    let f = fake(vec![]);
    let a = alerts(&f.base, Box::new(|| Err("the proxy is down".into())));
    let hub = Arc::new(EventHub::default());
    a.attach(1, &hub, identity());
    a.set_settings(on());
    hub.publish(EventKind::BotStarted, || json!({ "run_id": "r1", "name": "Example farm" }));
    hub.publish(EventKind::BotStopped, || record("r1", "error"));
    let end = Instant::now() + DONE;
    while !a.view().route_down && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(a.view().route_down);
    assert!(!a.finish(Duration::from_millis(100)), "it is still waiting");
    assert!(f.seen.lock().is_empty());
}

#[test]
fn settings_survive_saving_and_hold_no_address() {
    let s = AlertSettings { drops: true, drop_names: vec!["Example Gem".into()], ..on() };
    let text = serde_json::to_string(&s).unwrap();
    assert!(!text.contains("http") && !text.contains("webhook"));
    assert_eq!(serde_json::from_str::<AlertSettings>(&text).unwrap(), s);
    // A file from an older build gets the usual choices for what it does not name.
    assert_eq!(serde_json::from_str::<AlertSettings>("{}").unwrap(), AlertSettings::default());
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("beastquest-alerts-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn the_choices_are_saved_for_the_owner_only_and_a_damaged_file_means_off() {
    let dir = temp("choices");
    let path = dir.join("alerts.json");
    assert_eq!(load(&path), AlertSettings::default());
    let mine = AlertSettings { drops: true, goals: false, drop_names: names_from("Example Gem, , example gem,Other\u{7}"), ..on() };
    assert_eq!(mine.drop_names, ["Example Gem", "Other"]);
    save(&path, &mine).unwrap();
    assert_eq!(load(&path), mine);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // A file from an older version, and ones that make no sense.
    std::fs::write(&path, r#"{"on":true,"gone":1}"#).unwrap();
    assert_eq!(load(&path), on());
    for bad in ["", "{", r#"{"on":"yes"}"#, "[]x"] {
        std::fs::write(&path, bad).unwrap();
        assert!(!load(&path).on, "{bad}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_a_real_invite_is_opened_and_both_are_set() {
    use super::community::is_invite;
    for good in ["https://discord.gg/made-up1", "https://discord.com/invite/MadeUp"] {
        assert!(is_invite(good), "{good}");
    }
    for bad in [
        "",
        "http://discord.gg/madeup",
        "https://discord.gg/",
        "https://discord.gg/a/b",
        "https://discord.gg/madeup?x=1",
        "https://discord.gg.example.com/madeup",
        "https://example.com/invite/madeup",
    ] {
        assert!(!is_invite(bad), "{bad}");
    }
    assert_eq!(invite(), Some("https://discord.gg/N6TGezgRjZ"));
    assert_eq!(requests_invite(), Some("https://discord.gg/g3WsvmfFfF"));
}

#[test]
fn a_script_request_is_clean_text() {
    let mut scrub = Scrubber::new();
    scrub.add_name(HERO);
    let ask = |name: &str, what: &str, link: &str| {
        ScriptRequest { name: name.into(), what: what.into(), link: link.into() }.text(&scrub)
    };
    assert_eq!(
        ask(" Example farm ", "Farms it.\n\n Then stops. ", "https://example.com/wiki").unwrap(),
        "Script request: Example farm\nWhat it should do: Farms it.\nThen stops.\nLink: <https://example.com/wiki>"
    );
    assert!(!ask("Example", "Stops", " ").unwrap().contains("Link"));
    let hook = address();
    let text = ask("Example @everyone", &format!("For {HERO}, <@{ID}>\u{7} see {hook}"), "").unwrap();
    assert!(!text.contains(HERO) && !text.contains(TOKEN) && !text.contains('\u{7}'), "{text}");
    assert!(!text.contains("@everyone") && !text.contains(&format!("<@{ID}")), "{text}");

    assert!(ask(" ", "x", "").is_err() && ask("x", " \n", "").is_err());
    assert!(ask("x", &"long words ".repeat(200), "").is_err());
    let with_login = "https://someone:pw@example.com/";
    for link in ["example.com", "javascript:alert(1)", "file:///etc/hosts", "https://localhost/x", "http://192.0.2.1/", with_login, &hook] {
        assert!(ask("x", "y", link).is_err(), "{link}");
    }
    assert!(ask("x", "y", "https://example.com/a>b").unwrap().ends_with("a%3Eb>"));
    // Whatever is typed fits in one Discord message.
    let most = ask(&"n".repeat(500), &"w".repeat(1200), &format!("https://example.com/{}", "l".repeat(270))).unwrap();
    assert!(most.encode_utf16().count() <= 2000);
}

/// A store that remembers what was done with it, and can be slow or refuse.
#[derive(Default)]
struct Drawer {
    holds: Mutex<Option<String>>,
    used: Mutex<Vec<&'static str>>,
    broken: bool,
    slow: bool,
    full: bool,
}

struct In(Arc<Drawer>);

impl In {
    fn did(&self, what: &'static str) -> Result<(), String> {
        self.0.used.lock().push(what);
        if self.0.slow {
            std::thread::sleep(Duration::from_millis(60));
        }
        if self.0.broken { Err("the Keychain said no (code 1)".into()) } else { Ok(()) }
    }
}

impl Vault for In {
    fn lasts(&self) -> bool {
        true
    }
    fn read(&self) -> Result<Option<String>, String> {
        self.did("read")?;
        Ok(self.0.holds.lock().clone())
    }
    fn write(&self, secret: &str) -> Result<(), String> {
        self.did("write")?;
        if self.0.full {
            return Err("the Keychain said no (code 2)".into());
        }
        *self.0.holds.lock() = Some(secret.into());
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        self.did("delete")?;
        *self.0.holds.lock() = None;
        Ok(())
    }
}

fn home(drawer: &Arc<Drawer>, dir: &std::path::Path) -> Arc<Home> {
    let no_way = Box::new(|| Err("no route in this test".to_string()));
    Home::open_with(Alerts::by(no_way), Box::new(In(drawer.clone())), dir.join("alerts.json"))
}

fn settled(home: &Home) -> Kept {
    for _ in 0..400 {
        if home.kept() != Kept::Working {
            return home.kept();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the store never answered")
}

#[test]
fn the_address_is_kept_in_the_store_only_and_comes_back() {
    let (dir, drawer) = (temp("home"), Arc::new(Drawer::default()));
    let h = home(&drawer, &dir);
    // A read says so at once, before its thread starts.
    assert_eq!(h.kept(), Kept::Nothing);
    assert!(drawer.used.lock().is_empty(), "the store is left alone while alerts are off");
    assert_eq!(h.set_webhook("https://example.com/api/webhooks/1/x"), Err(NOT_A_WEBHOOK));
    h.set_webhook(&address()).unwrap();
    assert_eq!(settled(&h), Kept::Saved);
    assert_eq!(drawer.holds.lock().as_deref(), Some(address().as_str()));
    h.change_settings(on());
    assert!(!h.unsaved());
    for file in std::fs::read_dir(&dir).unwrap().flatten() {
        let text = std::fs::read_to_string(file.path()).unwrap();
        assert!(!text.contains(TOKEN) && !text.contains(ID), "{:?} holds the address", file.path());
    }
    drop(h);

    // The next launch has alerts on, so it reads the address back.
    let h = home(&drawer, &dir);
    assert_eq!(settled(&h), Kept::Saved);
    let shown = format!("{:?}", h.view());
    assert!(h.view().webhook.is_some() && !shown.contains(TOKEN) && !shown.contains(ID), "{shown}");
    h.remove_webhook();
    assert_eq!(settled(&h), Kept::Nothing);
    assert_eq!((drawer.holds.lock().clone(), h.view().webhook), (None, None));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_slow_store_never_brings_an_older_address_back() {
    let dir = temp("slow");
    let drawer = Arc::new(Drawer { holds: Mutex::new(Some(address())), slow: true, ..Drawer::default() });
    let h = home(&drawer, &dir);
    h.look();
    std::thread::sleep(Duration::from_millis(15));
    h.remove_webhook();
    assert_eq!(settled(&h), Kept::Nothing);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!((h.view().webhook, h.kept()), (None, Kept::Nothing));
    assert_eq!(*drawer.holds.lock(), None);
}

#[test]
fn a_store_that_refuses_is_said_and_the_address_still_works_now() {
    let drawer = Arc::new(Drawer { broken: true, ..Drawer::default() });
    let h = home(&drawer, &temp("broken"));
    h.set_webhook(&address()).unwrap();
    let Kept::Failed(why) = settled(&h) else { panic!() };
    assert!(!why.contains(TOKEN) && h.view().webhook.is_some(), "{why}");
}

#[test]
fn a_new_address_that_cannot_be_kept_does_not_leave_the_old_one_to_return() {
    let drawer = Arc::new(Drawer { holds: Mutex::new(Some("the old address".into())), full: true, ..Drawer::default() });
    let h = home(&drawer, &temp("full"));
    h.set_webhook(&address()).unwrap();
    assert!(matches!(settled(&h), Kept::Failed(_)));
    assert_eq!(*drawer.holds.lock(), None);
}

#[test]
fn only_the_asked_for_drops_leave_the_game_thread() {
    let many: Vec<_> = (0..20_000).map(|n| json!({"name": format!("Junk {n} {}", "x".repeat(1000))})).collect();
    let mut items = many;
    items.push(json!({"name": " Example Gem "}));
    items.push(json!({"name": "example gem"}));
    let wanted = vec!["example gem".to_string()];
    assert_eq!(super::picked(&wanted, &json!(items)), [" Example Gem "]);
    assert!(super::picked(&[], &json!(items)).is_empty(), "drop alerts off: nothing is copied");
}

#[test]
fn a_system_without_a_store_says_so() {
    let no_way = Box::new(|| Err("no route in this test".to_string()));
    let h = Home::open_with(Alerts::by(no_way), Box::new(super::vault::Session), temp("session").join("a.json"));
    h.set_webhook(&address()).unwrap();
    assert_eq!((settled(&h), h.can_keep()), (Kept::ThisSession, false));
}

#[test]
fn closing_ends_every_tab() {
    let h = home(&Arc::new(Drawer::default()), &temp("close"));
    let (one, two) = (crate::Bot::new(), crate::Bot::new());
    h.attach(1, &one);
    h.attach(2, &two);
    assert!(h.close(Duration::from_secs(2)));
    assert!(h.alerts.shared.tabs.lock().is_empty());
}

/// With no proxy an alert goes out directly; with one it takes the checked relay or nothing.
#[test]
fn the_route_is_direct_only_without_a_proxy() {
    use super::send::route_for;
    use crate::privacy::Phase;
    let relay = || Some(reqwest::Url::parse("socks5h://127.0.0.1:9").unwrap());
    assert_eq!(route_for(Phase::Direct, true, None), Ok(None));
    assert!(route_for(Phase::Direct, false, None).is_err(), "a proxy was saved after the start");
    assert_eq!(route_for(Phase::Safe, false, relay()), Ok(relay()));
    assert!(route_for(Phase::Safe, false, None).is_err());
    for no_proxy in [true, false] {
        assert!(route_for(Phase::Checking, no_proxy, relay()).is_err());
        assert!(route_for(Phase::Blocked, no_proxy, relay()).is_err(), "the proxy is down");
    }
}

#[test]
fn a_reached_goal_goes_from_the_game_to_the_channel_once() {
    let f = fake(vec![]);
    let a = alerts(&f.base, Box::new(|| Ok(None)));
    let hub = Arc::new(EventHub::default());
    a.attach(1, &hub, identity());
    a.set_settings(AlertSettings { goals: false, ..quiet() });
    assert!(!hub.wants(EventKind::BotGoal));
    a.set_settings(AlertSettings { finished: false, ..quiet() });
    for run in ["r1", "r2"] {
        hub.publish(EventKind::BotStarted, || json!({ "run_id": run, "name": "Example farm" }));
        if run == "r1" {
            hub.publish(EventKind::BotGoal, || json!({ "run_id": run, "what": "Example Gem", "have": 50, "need": 50 }));
        }
        let mut done = record(run, "finished");
        done["totals"]["goal_have"] = json!(50);
        hub.publish(EventKind::BotStopped, || done);
        assert!(a.finish(DONE));
    }
    let seen = f.seen.lock();
    let texts: Vec<&str> = seen.iter().map(|s| s.body["content"].as_str().unwrap()).collect();
    assert_eq!(texts.len(), 2, "one for each run: {texts:#?}");
    assert!(texts[0].contains("Goal reached") && texts[0].contains("\nExample Gem, 50 of 50"), "{texts:#?}");
    assert!(texts[1].contains("Goal: 50 of 50"), "{texts:#?}");
}

/// The Account box adds the tab's number. The login name is in no message.
#[test]
fn the_account_is_the_tabs_number() {
    let f = fake(vec![]);
    let vault = Box::new(super::vault::Session);
    let h = Home::open_with(alerts(&f.base, Box::new(|| Ok(None))), vault, temp("account").join("a.json"));
    h.alerts.set_webhook(Some(hook()));
    let bot = crate::Bot::new();
    bot.state.update_player(crate::state::PlayerSnapshot { logged_in: true, username: HERO.into(), ..Default::default() });
    h.attach(2, &bot);
    for show_account in [true, false] {
        h.change_settings(AlertSettings { show_account, ..quiet() });
        bot.events.publish(EventKind::BotStopped, || record(if show_account { "r1" } else { "r2" }, "error"));
        assert!(h.alerts.finish(DONE));
    }
    let seen = f.seen.lock();
    let texts: Vec<&str> = seen.iter().map(|s| s.body["content"].as_str().unwrap()).collect();
    assert_eq!(texts.len(), 2, "{texts:#?}");
    assert!(texts[0].contains("\nAccount: Account 2") && !texts[1].contains("Account"), "{texts:#?}");
    assert!(texts.iter().all(|t| !t.contains(HERO)));
}
