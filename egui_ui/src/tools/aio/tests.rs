//! The AIO Beast window: its numbers, the lock while running, the keyboard, and small sizes.

use super::look::{ClassChoice, STALE, view};
use super::*;
use crate::shell::snapshots::{self, drawn_text};
use egui_kittest::{Harness, kittest::{NodeT, Queryable}};
use grimlite_bot::aio::facts::{ClassFact, CsvFacts, Facts, QuestFact, Time};
use grimlite_bot::aio::goals::{Goal, GoalBook};
use grimlite_bot::aio::scan::OwnedReputation;
use grimlite_bot::engine::spend::SpendBook;
use grimlite_bot::aio::plan::Target;
use grimlite_bot::aio::run::Skipped;
use grimlite_bot::aio::{Reading, scan::Scan};
use grimlite_bot::state::PlayerSnapshot;
use std::collections::BTreeMap;
use std::path::PathBuf;

const QUESTS: &str = "quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards\n\
    1,First Light,false,5,true,20,1,2,0,0,0,,\n\
    2,Last Light,false,5,true,20,2,2,0,0,0,,\n";
const ITEMS: &str = "name,type,member,ac\nStar Mage,Class,false,false\nMoon Rogue,Class,true,false\n";

fn facts() -> CsvFacts {
    CsvFacts::from_text(QUESTS, ITEMS).expect("facts")
}

/// The same facts with measured times for levels and gold.
struct Timed(CsvFacts);

impl Facts for Timed {
    fn quests(&self) -> &[QuestFact] {
        self.0.quests()
    }
    fn quest(&self, id: i32) -> Option<&QuestFact> {
        self.0.quest(id)
    }
    fn classes(&self) -> &[ClassFact] {
        self.0.classes()
    }
    fn class(&self, name: &str) -> Option<&ClassFact> {
        self.0.class(name)
    }
    fn reputations(&self) -> &[i32] {
        self.0.reputations()
    }
    fn stories(&self) -> &BTreeMap<i32, Vec<i32>> {
        self.0.stories()
    }
    fn gold_cap(&self) -> i64 {
        self.0.gold_cap()
    }
    fn time(&self, target: &Target) -> Time {
        match target {
            Target::Level { .. } => Time { takes: Some(90), saves: Some(30) },
            Target::Gold { .. } => Time { takes: Some(45), saves: None },
            _ => Time::default(),
        }
    }
}

/// Gold is timed and leveling is not, as with the times a run measures.
struct GoldOnly(Timed);

impl Facts for GoldOnly {
    fn quests(&self) -> &[QuestFact] {
        self.0.quests()
    }
    fn quest(&self, id: i32) -> Option<&QuestFact> {
        self.0.quest(id)
    }
    fn classes(&self) -> &[ClassFact] {
        self.0.classes()
    }
    fn class(&self, name: &str) -> Option<&ClassFact> {
        self.0.class(name)
    }
    fn reputations(&self) -> &[i32] {
        self.0.reputations()
    }
    fn stories(&self) -> &BTreeMap<i32, Vec<i32>> {
        self.0.stories()
    }
    fn gold_cap(&self) -> i64 {
        self.0.gold_cap()
    }
    fn time(&self, target: &Target) -> Time {
        match target {
            Target::Level { .. } => Time::default(),
            other => self.0.time(other),
        }
    }
}

fn scan() -> Scan {
    let mut scan = Scan::nothing("not read in this test");
    scan.level = Reading::Known(50);
    scan.gold = Reading::Known(250_000);
    scan.member = Reading::Known(false);
    scan
}

fn goals(kinds: &[GoalKind]) -> Goals {
    let mut goals = Goals::default();
    while goals.remove(0).is_some() {}
    for kind in kinds {
        goals.add(kind.clone()).expect("goal");
    }
    goals
}

const LEVEL: GoalKind = GoalKind::Level { level: 100 };
const GOLD: GoalKind = GoalKind::Gold { amount: 1_000_000 };

fn classes(names: &[&str]) -> GoalKind {
    GoalKind::Classes { names: names.iter().map(|n| (*n).to_owned()).collect() }
}

fn kinds(goals: &Goals) -> Vec<GoalKind> {
    goals.list().iter().map(|g| g.kind.clone()).collect()
}

/// A logged-in window with these goals open and the plan made from `facts`.
fn window(kinds: &[GoalKind], facts: &dyn Facts) -> AioWindow {
    let bot = Bot::new();
    log_in(&bot, "Testhero");
    let folder = std::env::temp_dir().join(format!(
        "aio-window-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let mut w = AioWindow::with_folders(
        bot,
        Folders { goals: folder.clone(), lists: folder.join("none") },
    );
    let goals = goals(kinds);
    let scan = scan();
    w.view = Some(view(&scan, &goals, facts, None));
    w.choices = Arc::new(Choices::new(&scan, facts));
    w.book = Some(Opened { goals, read_only: false, note: None });
    w.login = Some("testhero".into());
    w.was_open = true;
    w.open = true;
    w
}

fn log_in(bot: &Bot, name: &str) {
    bot.state.update_player(PlayerSnapshot {
        logged_in: true,
        username: name.into(),
        level: 50,
        ..Default::default()
    });
}

fn log_out(bot: &Bot) {
    bot.state.update_player(PlayerSnapshot::default());
}

fn harness(w: AioWindow, size: egui::Vec2) -> Harness<'static, AioWindow> {
    let mut h =
        Harness::builder().with_size(size).build_ui_state(|ui, w: &mut AioWindow| w.show(ui.ctx()), w);
    h.run_steps(4);
    h
}

fn text(h: &Harness<'_, AioWindow>) -> String {
    drawn_text(h.output()).join("\n")
}

fn running() -> AioSnapshot {
    AioSnapshot {
        state: AioState::Running,
        active: true,
        why: "Other goals need it".into(),
        step: Some(StepNow {
            title: "Reach level 100".into(),
            unit: Unit::Level,
            now: 50,
            target: 100,
            xp_now: 1_200,
            xp_needed: Some(9_000),
            points_now: None,
            points_needed: None,
            spot: "Test spot".into(),
            spot_measured: true,
            try_no: 1,
            running_secs: 30,
        }),
        next: vec!["1,000,000 gold".into()],
        ..AioSnapshot::default()
    }
}

fn run_text(run: &AioSnapshot) -> String {
    run_lines(run).iter().map(|(label, text)| format!("{label}: {text}\n")).collect()
}

/// Draws frames until this holds.
fn wait(h: &mut Harness<'_, AioWindow>, what: &str, done: impl Fn(&AioWindow) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !done(h.state()) {
        assert!(Instant::now() < end, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(20));
        h.run_steps(1);
    }
}

#[test]
fn numbers_read_well_and_never_round_up_to_done() {
    assert_eq!(commas(1_234_567), "1,234,567");
    assert_eq!(commas(-1000), "-1,000");
    assert_eq!(commas(999), "999");
    assert_eq!(percent(0.0), 0);
    assert_eq!(percent(0.29), 29);
    assert_eq!(percent(0.999), 99);
    assert_eq!(percent(1.0), 99);
}

#[test]
fn unknown_and_unmeasured_values_say_so() {
    let goals = goals(&[LEVEL, GoalKind::AllReputations]);
    let v = view(&Scan::nothing("still loading"), &goals, &facts(), None);
    assert_eq!(v.of(0, &LEVEL).unwrap().label(), "Not known yet");
    assert_eq!(v.minutes, None);
    assert_eq!(time_left(&v), "Time left: not measured yet");
    let bar = Bar::new(goals.list(), Some(&v), &Choices::default());
    assert_eq!(bar.headline(), "How far your goals are is not known yet");
}

#[test]
fn progress_and_time_come_from_the_scan_and_the_plan() {
    let goals = goals(&[GOLD, LEVEL]);
    let v = view(&scan(), &goals, &Timed(facts()), None);
    assert_eq!(v.of(0, &GOLD).unwrap().label(), "25%");
    assert!(v.of(1, &LEVEL).unwrap().share.is_some());
    assert_eq!(v.minutes, Some(135));
    assert_eq!(time_left(&v), "About 2 h 15 min left");

    // One goal without a measured time leaves the whole plan without one.
    let more = self::goals(&[GOLD, LEVEL, GoalKind::AllStories]);
    assert_eq!(view(&scan(), &more, &Timed(facts()), None).minutes, None);
}

#[test]
fn done_goals_say_done_and_paused_goals_leave_the_bar() {
    let mut goals = goals(&[GoalKind::Level { level: 50 }]);
    let v = view(&scan(), &goals, &facts(), None);
    assert_eq!(v.progress[0].1.label(), "Done");
    let choices = Choices::default();
    let bar = Bar::new(goals.list(), Some(&v), &choices);
    assert!(bar.all_done());
    assert_eq!(bar.headline(), "All your goals are done");
    goals.pause(0, true);
    assert_eq!(Bar::new(goals.list(), Some(&v), &choices).headline(), "Every goal is paused");
    assert_eq!(Bar::new(&[], None, &choices).headline(), "Add a goal to start");
}

#[test]
fn goals_are_named_the_way_the_player_picked_them() {
    let c = Choices::new(&scan(), &facts());
    assert_eq!(c.goal_name(&classes(&["Star Mage", "Moon Rogue"])), "All classes");
    assert_eq!(c.goal_name(&classes(&["Star Mage"])), "1 class");
    assert_eq!(c.goal_name(&LEVEL), "Level 100");
    assert_eq!(c.goal_name(&GOLD), "1,000,000 gold");
    assert_eq!(c.goal_name(&GoalKind::Story { slot: 20 }), "Story up to Last Light");
    assert_eq!(c.goal_name(&GoalKind::Reputation { id: 2 }), "Reputation 2 (name not known)");
}

#[test]
fn an_unfinished_pick_says_what_is_missing() {
    let c = Choices::new(&scan(), &facts());
    let mut adding = Adding::default();
    assert_eq!(adding.goal(&c), Ok(GoalKind::MaxGold));
    adding.whole = 2;
    assert_eq!(adding.goal(&Choices::default()), Err("The class list is not loaded yet"));
    assert_eq!(c.goal_name(&adding.goal(&c).unwrap()), "All classes");
    for (kind, why) in [
        (AddKind::Class, "Pick a class first"),
        (AddKind::Reputation, "Pick a reputation first"),
        (AddKind::Story, "Pick a story first"),
    ] {
        adding.kind = kind;
        assert_eq!(adding.goal(&c), Err(why));
    }
}

#[test]
fn a_class_change_keeps_place_pause_and_order() {
    let old = classes(&["Star Mage"]);
    let mut g = goals(&[GOLD, old.clone(), LEVEL]);
    g.pause(1, true);
    g.use_planned_order();
    let names = vec!["Moon Rogue".to_owned()];
    apply(&mut g, Change::Classes { old: old.clone(), names: names.clone() }, None).unwrap();
    assert_eq!(kinds(&g), [GOLD, classes(&["Moon Rogue"]), LEVEL]);
    assert!(g.list()[1].paused);
    assert!(!g.own_order());
    let gone = apply(&mut g, Change::Classes { old, names }, None);
    assert_eq!(gone, Err("That goal is no longer in the list".into()));
}

#[test]
fn fastest_order_puts_the_most_time_saved_first() {
    let mut g = goals(&[GOLD, GoalKind::AllStories, LEVEL]);
    let v = view(&scan(), &g, &Timed(facts()), None);
    apply(&mut g, Change::FastestOrder, Some(&v)).unwrap();
    assert_eq!(kinds(&g), [LEVEL, GOLD, GoalKind::AllStories]);
    assert!(!g.own_order());
}

#[test]
fn buttons_add_move_pause_and_remove() {
    let _home = snapshots::lock();
    let w = window(&[LEVEL, GOLD], &facts());
    let bot = w.bot.clone();
    let mut h = harness(w, snapshots::NORMAL);
    h.get_by_label("Move 1,000,000 gold up").click();
    h.run_steps(3);
    assert_eq!(kinds(&h.state().book.as_ref().unwrap().goals), [GOLD, LEVEL]);
    h.get_by_label("Pause Level 100").click();
    h.run_steps(3);
    let paused = |h: &Harness<'_, AioWindow>| h.state().goals().iter().map(|g: &Goal| g.paused).collect::<Vec<_>>();
    assert_eq!(paused(&h), [false, true]);
    h.get_by_label("Resume Level 100").click();
    h.run_steps(3);
    assert_eq!(paused(&h), [false, false]);
    h.get_by_label("Remove 1,000,000 gold").click();
    h.run_steps(3);
    h.get_by_label("Add goal").click();
    h.run_steps(3);
    assert_eq!(kinds(&h.state().book.as_ref().unwrap().goals), [LEVEL, GoalKind::MaxGold]);
    bot.shutdown();
}

#[test]
fn dragging_a_goal_moves_it() {
    let _home = snapshots::lock();
    let w = window(&[LEVEL, GOLD, GoalKind::AllStories], &facts());
    let bot = w.bot.clone();
    let mut h = harness(w, snapshots::NORMAL);
    // The grip sits just left of the row.
    let row = h.get_by_label_contains("3. All stories").rect();
    let from = egui::pos2(row.left() - 11.0, h.get_by_label("Pause All stories").rect().center().y);
    let to = h.get_by_label_contains("1. Level 100").rect().center() - vec2(0.0, 6.0);
    h.drag_at(from);
    h.run_steps(2);
    for i in 1..=6u8 {
        h.hover_at(from.lerp(to, f32::from(i) / 6.0));
        h.run_steps(1);
    }
    h.drop_at(to);
    h.run_steps(3);
    assert_eq!(kinds(&h.state().book.as_ref().unwrap().goals)[0], GoalKind::AllStories);
    bot.shutdown();
}

#[test]
fn the_keyboard_moves_a_goal_and_stays_on_it() {
    let _home = snapshots::lock();
    let w = window(&[LEVEL, GOLD, GoalKind::AllStories], &facts());
    let bot = w.bot.clone();
    let mut h = harness(w, snapshots::NORMAL);
    h.get_by_label("Move All stories up").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!(kinds(&h.state().book.as_ref().unwrap().goals)[1], GoalKind::AllStories);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert_eq!(kinds(&h.state().book.as_ref().unwrap().goals)[0], GoalKind::AllStories);
    bot.shutdown();
}

#[test]
fn start_begins_the_run_and_stop_ends_it() {
    let _home = snapshots::lock();
    let w = window(&[LEVEL], &facts());
    let bot = w.bot.clone();
    let mut h = harness(w, snapshots::NORMAL);
    assert!(text(&h).contains(PLAYS));
    assert!(!bot.aio.is_active(), "it never starts by itself");
    wait(&mut h, "the goals are read", |w| w.can_start());
    h.get_by_label("Start").click();
    h.run_steps(3);
    wait(&mut h, "the run begins", |w| w.run.seq > 0);
    wait(&mut h, "the run ends or can be stopped", |w| w.run.active || !w.bot.aio.is_active());
    if h.state().run.active {
        h.get_by_label("Stop").click();
    }
    wait(&mut h, "the run ends", |w| !w.run.active && !w.bot.aio.is_active());
    assert!(!h.state().run.why.is_empty());
    bot.shutdown();
}

#[test]
fn start_is_in_sight_in_a_small_window() {
    let _home = snapshots::lock();
    let w = window(&[LEVEL, GOLD, GoalKind::AllStories], &facts());
    let bot = w.bot.clone();
    let size = egui::vec2(600.0, 480.0);
    let mut h = harness(w, size);
    h.run_steps(4);
    let start = h.get_by_label("Start").rect();
    assert!(start.min.y > 0.0 && start.max.y <= size.y, "{start:?}");
    bot.shutdown();
}

#[test]
fn a_refused_start_says_why() {
    let _home = snapshots::lock();
    let mut w = window(&[LEVEL], &facts());
    let bot = w.bot.clone();
    log_out(&bot);
    w.start_or_stop(&Context::default());
    assert_eq!(w.problem.as_deref(), Some("Log in first, then press Start."));
    assert!(!bot.aio.is_active());
    bot.shutdown();
}

#[test]
fn start_waits_until_every_change_is_saved() {
    let _home = snapshots::lock();
    let mut w = window(&[LEVEL], &facts());
    let bot = w.bot.clone();
    assert!(w.can_start());
    w.change(&Context::default(), Change::Add(GOLD));
    assert!(!w.can_start(), "the file does not have the new goal yet");
    w.start_or_stop(&Context::default());
    assert!(!bot.aio.is_active());
    let mut h = harness(w, snapshots::NORMAL);
    wait(&mut h, "the change is saved", AioWindow::can_start);
    let goals = &mut h.state_mut().book.as_mut().unwrap().goals;
    for at in 0..goals.list().len() {
        goals.pause(at, true);
    }
    assert!(!h.state().can_start(), "nothing to play when every goal is paused");
    bot.shutdown();
}

#[test]
fn rate_and_time_left_come_only_from_the_run() {
    let mut run = running();
    let shown = run_text(&run);
    assert!(shown.contains("Reach level 100 (level 50 now, 1,200 of 9,000 XP)"), "{shown}");
    assert!(shown.contains("Rate: not known yet\nTime left: not known yet"), "{shown}");
    run.rate_per_min = Some(1_500);
    run.time_left_secs = Some(3_700);
    let shown = run_text(&run);
    assert!(shown.contains("Rate: 1,500 XP a minute\n"), "{shown}");
    assert!(shown.contains("Time left: about 1 h 2 min to the next level\n"), "{shown}");
    let step = run.step.as_mut().unwrap();
    (step.xp_needed, step.spot_measured, step.try_no) = (None, false, 2);
    let shown = run_text(&run);
    assert!(shown.contains("(level 50 now), try 2"), "{shown}");
    assert!(shown.contains("This spot has not been measured yet"), "{shown}");
}

#[test]
fn a_reputation_step_shows_the_rank_and_the_points_to_the_next_one() {
    let mut run = running();
    let step = run.step.as_mut().unwrap();
    (step.title, step.unit) = ("Reach rank 10 with Test Town".into(), Unit::Reputation);
    (step.now, step.target, step.xp_needed) = (2, 10, None);
    let shown = run_text(&run);
    assert!(shown.contains("(rank 2 now, points not known yet)"), "{shown}");
    let step = run.step.as_mut().unwrap();
    (step.points_now, step.points_needed) = (Some(1_200), Some(3_600));
    let shown = run_text(&run);
    assert!(shown.contains("(rank 2 now, 1,200 of 3,600 points, 2,400 to the next rank)"), "{shown}");
    assert!(shown.contains("Rate: not known yet\nTime left: not known yet"), "{shown}");
    (run.rate_per_min, run.time_left_secs) = (Some(50), Some(3_700));
    let shown = run_text(&run);
    assert!(shown.contains("Rate: 50 points a minute\n"), "{shown}");
    assert!(shown.contains("Time left: about 1 h 2 min to the goal\n"), "{shown}");
}

#[test]
fn a_story_step_shows_the_quests_done_and_what_plays_it() {
    let mut run = running();
    let step = run.step.as_mut().unwrap();
    (step.title, step.unit) = ("Finish Test Story".into(), Unit::Story);
    (step.now, step.target, step.xp_needed) = (3, 12, None);
    run.why = "Playing Test Story with Story/Test.cs".into();
    let shown = run_text(&run);
    assert!(shown.contains("Finish Test Story"), "{shown}");
    assert!(shown.contains("(3 of 12 quests)"), "{shown}");
    assert!(shown.contains("Why: Playing Test Story with Story/Test.cs\n"), "{shown}");
}

#[test]
fn an_ended_run_says_why_and_a_pause_says_who() {
    let mut run = running();
    run.state = AioState::Paused;
    run.pause_cause = Some(PauseCause::ServerDown);
    assert_eq!(state_word(&run), "Paused, the server is offline");
    let ended = AioSnapshot {
        state: AioState::Stopped,
        why: "You pressed Stop".into(),
        ..AioSnapshot::default()
    };
    assert_eq!(run_text(&ended), "Last run: You pressed Stop\n");
    assert_eq!(run_text(&AioSnapshot::default()), "");
}

#[test]
fn what_the_run_left_out_is_listed_by_reason() {
    let _home = snapshots::lock();
    let mut w = window(&[LEVEL, GOLD], &facts());
    let bot = w.bot.clone();
    let skip = |title: &str, reason: &str, again| Skipped {
        title: title.into(),
        reason: reason.into(),
        again,
    };
    w.run = AioSnapshot {
        skipped: vec![
            skip("Good rank 10", "not in this version yet", false),
            skip("Evil rank 10", "not in this version yet", false),
            skip("Reach level 60", "no progress", true),
        ],
        ..running()
    };
    let groups = skipped_by_run(&w.run);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].names, ["Good rank 10", "Evil rank 10"]);
    assert_eq!(groups[1].why, "no progress (one more try later)");
    let mut h = harness(w, egui::vec2(1200.0, 1400.0));
    assert!(!text(&h).contains("Nothing is skipped"));
    h.get_by_label("2: not in this version yet").click();
    h.run_steps(8);
    let shown = text(&h);
    for part in ["In this run", "Good rank 10", "Evil rank 10"] {
        assert!(shown.contains(part), "{part} in {shown}");
    }
    bot.shutdown();
}

#[test]
fn a_long_reason_takes_two_lines_and_is_whole_when_opened() {
    let _home = snapshots::lock();
    let reason = "Newyear is out of season, needs these first, which can't be done: ".repeat(6);
    for size in [snapshots::NORMAL, snapshots::MINIMUM, vec2(380.0, 420.0)] {
        let mut w = window(&[LEVEL], &facts());
        let bot = w.bot.clone();
        w.run = AioSnapshot {
            skipped: vec![Skipped {
                title: "Finish Frostval".into(),
                reason: reason.clone(),
                again: false,
            }],
            ..running()
        };
        let mut h = harness(w, size);
        let head = format!("1: {reason}");
        let r = h.get_by_label(&head).rect();
        assert!(r.left() >= -0.5 && r.right() <= size.x + 0.5, "{r:?} at {size:?}");
        assert!(r.height() < 50.0, "more than two lines: {r:?} at {size:?}");
        assert!(!text(&h).lines().any(|l| l == reason));
        h.get_by_label(&head).scroll_to_me();
        h.run_steps(4);
        h.get_by_label(&head).click();
        h.run_steps(8);
        assert!(h.query_by_label(&reason).is_some(), "the whole reason at {size:?}");
        bot.shutdown();
    }
}

#[test]
fn a_stopped_run_is_said_once() {
    let _home = snapshots::lock();
    let ended = AioSnapshot {
        state: AioState::Stopped,
        why: "You pressed Stop. Press Start to go on from a fresh scan.".into(),
        ..AioSnapshot::default()
    };
    for (read, looking) in [(true, false), (false, true), (false, false)] {
        let mut w = window(&[LEVEL, GOLD], &facts());
        let bot = w.bot.clone();
        w.run = ended.clone();
        w.looking = looking;
        if !read {
            w.view = None;
        }
        let bar = Bar::new(w.goals(), w.view.as_ref(), &w.choices);
        let (head, state) = w.headline(&bar);
        let said = format!("{head} {}", state.unwrap_or_default());
        assert_eq!(said.matches("Stopped").count(), 1, "{said}");
        assert!(!said.contains("Reading") && !said.contains("loading"), "{said}");
        assert!(!run_text(&w.run).contains("Stopped"));

        w.run = AioSnapshot::default();
        let (head, state) = w.headline(&bar);
        assert_eq!(head.contains("your character") || head.contains("Your character"), !read);
        assert_eq!(state.is_some(), read, "{head}");
        bot.shutdown();
    }
}

#[test]
fn goals_are_locked_while_running_and_open_again_after() {
    let _home = snapshots::lock();
    let mut w = window(&[LEVEL, GOLD], &facts());
    let bot = w.bot.clone();
    w.run = running();
    let ctx = Context::default();
    let options = Options { rank_classes: false, ..w.book.as_ref().unwrap().goals.options.clone() };
    for change in [
        Change::Add(GoalKind::MaxGold),
        Change::Remove(0),
        Change::Move { from: 1, to: 0 },
        Change::Pause(0, true),
        Change::FastestOrder,
        Change::Options(options),
    ] {
        let before = w.book.as_ref().unwrap().goals.clone();
        w.change(&ctx, change);
        assert_eq!(w.book.as_ref().unwrap().goals, before);
    }
    let mut h = harness(w, snapshots::NORMAL);
    let shown = text(&h);
    for part in ["Running", "Stop to change your goals", "Reach level 100", "Other goals need it"] {
        assert!(shown.contains(part), "{part} in {shown}");
    }
    assert!(h.query_by_label("Add goal").is_none());
    assert!(h.get_by_label("Remove Level 100").accesskit_node().is_disabled());
    h.state_mut().run = AioSnapshot::default();
    h.run_steps(3);
    h.get_by_label("Remove Level 100").click();
    h.run_steps(3);
    assert_eq!(kinds(&h.state().book.as_ref().unwrap().goals), [GOLD]);
    bot.shutdown();
}

#[test]
fn the_class_list_picks_all_none_and_never_guesses_strongest() {
    let _home = snapshots::lock();
    let w = window(&[classes(&["Star Mage"])], &facts());
    let bot = w.bot.clone();
    let mut h = harness(w, snapshots::NORMAL);
    h.get_by_label("Choose classes for 1 class").click();
    h.run_steps(3);
    assert!(h.get_by_label("Strongest").accesskit_node().is_disabled());
    assert!(text(&h).contains("1 picked"));
    h.get_by_label("All").click();
    h.run_steps(3);
    assert!(text(&h).contains("2 picked"));
    h.get_by_label("Done").click();
    h.run_steps(3);
    assert!(h.state().picker.is_none());
    assert_eq!(h.state().choices.goal_name(&h.state().goals()[0].kind), "All classes");
    bot.shutdown();
}

#[test]
fn another_login_clears_the_window_and_old_answers_are_dropped() {
    let mut w = window(&[LEVEL], &facts());
    let answer = |login: &str, seq| Answer {
        login: login.into(),
        seq,
        looked: false,
        opened: None,
        not_saved: None,
        view: Some((View { steps: 77, ..View::default() }, Arc::default())),
    };
    w.seq = 5;
    w.take(answer("testhero", 4));
    assert_ne!(w.view.as_ref().unwrap().steps, 77);
    w.take(answer("someone else", 5));
    assert_ne!(w.view.as_ref().unwrap().steps, 77);
    w.take(answer("testhero", 5));
    assert_eq!(w.view.as_ref().unwrap().steps, 77);

    log_in(&w.bot, "Otherhero");
    w.poll(&Context::default());
    assert_eq!(w.login.as_deref(), Some("otherhero"));
    assert!(w.book.is_none() && w.view.is_none());
    w.bot.shutdown();
}

#[test]
fn changes_are_saved_and_come_back() {
    let folder = tempfile_dir("saved");
    let bot = Bot::new();
    log_in(&bot, "Testhero");
    let folders = Folders { goals: folder.clone(), lists: folder.join("none") };
    let wait = |w: &mut AioWindow, what: &dyn Fn(&AioWindow) -> bool| {
        let end = Instant::now() + Duration::from_secs(60);
        while !what(w) {
            assert!(Instant::now() < end, "timed out");
            w.poll(&Context::default());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let mut w = AioWindow::with_folders(bot.clone(), folders.clone());
    wait(&mut w, &|w| w.book.is_some());
    let before = w.goals().len();
    w.change(&Context::default(), Change::Add(GoalKind::Level { level: 77 }));
    let mine = w.book.as_ref().unwrap().goals.clone();
    assert_eq!(mine.list().len(), before + 1);
    drop(w);

    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let mut again = AioWindow::with_folders(bot.clone(), folders.clone());
        wait(&mut again, &|w| w.book.is_some());
        if kinds(&again.book.as_ref().unwrap().goals) == kinds(&mine) {
            break;
        }
        assert!(Instant::now() < end, "the change was not saved");
    }

    // Goals saved by a command show up in a window that is already open.
    let mut open = AioWindow::with_folders(bot.clone(), folders.clone());
    wait(&mut open, &|w| w.book.is_some() && !w.looking);
    let mut other = AioWindow::with_folders(bot.clone(), folders);
    wait(&mut other, &|w| w.book.is_some() && !w.looking);
    other.change(&Context::default(), Change::Add(GoalKind::Level { level: 88 }));
    wait(&mut other, &|w| w.saving.is_none());
    open.poll(&Context::default());
    assert_eq!(kinds(&open.book.as_ref().unwrap().goals), kinds(&mine));
    open.by_command = open.by_command.wrapping_sub(1);
    wait(&mut open, &|w| w.goals().iter().any(|g| g.kind == GoalKind::Level { level: 88 }));
    bot.shutdown();
    let _ = std::fs::remove_dir_all(folder);
}

fn tempfile_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aio-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

/// A window full of long names, with every list filled.
fn crowded() -> AioWindow {
    let long = "The Extraordinarily Long Winded Champion of the Seventh Forgotten Realm Beyond";
    let mut w = window(
        &[LEVEL, GoalKind::Class { name: long.into() }, classes(&["Star Mage"]), GOLD, GoalKind::AllStories],
        &facts(),
    );
    let mut choices = (*w.choices).clone();
    choices.classes.push(ClassChoice { name: long.into(), member: true, ac: true, owned: None });
    w.choices = Arc::new(choices);
    w
}

#[test]
fn it_fits_the_smallest_window_with_long_names() {
    let _home = snapshots::lock();
    for size in [snapshots::NORMAL, snapshots::MINIMUM, vec2(380.0, 420.0)] {
        let w = crowded();
        let bot = w.bot.clone();
        let mut h = harness(w, size);
        h.run_steps(2);
        for n in h.get_all_by_role(egui::accesskit::Role::Button) {
            let r = n.rect();
            assert!(r.left() >= -0.5 && r.right() <= size.x + 0.5, "{r:?} at {size:?}");
        }
        bot.shutdown();
    }
}

#[test]
fn logged_out_shows_only_how_to_begin() {
    let _home = snapshots::lock();
    let mut w = AioWindow::new(Bot::new());
    w.open = true;
    let bot = w.bot.clone();
    let h = harness(w, snapshots::NORMAL);
    assert!(text(&h).contains("Log in to set your goals and see the plan."));
    assert!(h.query_by_label("Start").is_none());
    bot.shutdown();
}

/// Polls the window until this holds.
fn poll_until(w: &mut AioWindow, what: &str, done: impl Fn(&AioWindow) -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done(w) {
        assert!(Instant::now() < end, "never happened: {what}");
        w.poll(&Context::default());
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn has_level(goals: &Goals, level: u32) -> bool {
    goals.list().iter().any(|g| g.kind == GoalKind::Level { level })
}

fn progress_of(minutes: Option<u32>, saves: Option<u32>) -> Progress {
    Progress { share: Some(0.5), minutes, saves, ..Progress::default() }
}

#[test]
fn fastest_order_turns_on_with_measured_minutes_and_puts_the_quickest_first() {
    let _home = snapshots::lock();
    let mut w = window(&[LEVEL, GoalKind::AllStories, GOLD], &facts());
    let bot = w.bot.clone();
    assert!(!w.can_order(), "nothing is timed");
    // As a run measures them: minutes left, and nothing on time saved.
    w.view = Some(View {
        progress: vec![
            (LEVEL, progress_of(Some(90), None)),
            (GoalKind::AllStories, progress_of(None, None)),
            (GOLD, progress_of(Some(45), None)),
        ],
        ..View::default()
    });
    assert!(w.can_order());
    let mut h = harness(w, snapshots::NORMAL);
    assert!(!h.get_by_label("Fastest order").accesskit_node().is_disabled());
    h.get_by_label("Fastest order").click();
    h.run_steps(3);
    let goals = &h.state().book.as_ref().unwrap().goals;
    assert_eq!(kinds(goals), [GOLD, LEVEL, GoalKind::AllStories]);
    assert!(!goals.own_order());
    bot.shutdown();
}

#[test]
fn a_change_made_on_goals_a_command_since_changed_is_not_saved_over_them() {
    let folder = tempfile_dir("stale");
    let bot = Bot::new();
    log_in(&bot, "Testhero");
    let folders = Folders { goals: folder.clone(), lists: folder.join("none") };
    let ctx = Context::default();
    let mut w = AioWindow::with_folders(bot.clone(), folders);
    poll_until(&mut w, "the goals are read", |w| w.book.is_some() && !w.looking);
    assert!(w.can_edit());

    // A command saves a goal while the window still has the goals from before.
    let key = SpendBook::shared().account_key("testhero").unwrap();
    let mut book = GoalBook::open(&folder, &key, "1");
    book.goals.add(GoalKind::Level { level: 66 }).unwrap();
    book.save().unwrap();
    let mut stale = w.book.as_ref().unwrap().goals.clone();
    stale.add(GoalKind::Level { level: 77 }).unwrap();
    w.seq += 1;
    w.saving = Some(w.seq);
    let by_command = changes_by_command().wrapping_add(1);
    w.send(&ctx, Ask::Edit { login: "testhero".into(), seq: w.seq, goals: stale, by_command });
    poll_until(&mut w, "the change is answered", |w| w.saving.is_none());

    assert_eq!(w.not_saved.as_deref(), Some(STALE));
    assert!(!w.can_start());
    let shown = &w.book.as_ref().unwrap().goals;
    assert!(has_level(shown, 66) && !has_level(shown, 77), "the saved goals are shown again");
    let saved = GoalBook::open(&folder, &key, "2");
    assert!(has_level(&saved.goals, 66) && !has_level(&saved.goals, 77), "the command's goal is kept");
    bot.shutdown();
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn the_window_does_not_edit_goals_a_command_changed_until_it_reads_them() {
    let _home = snapshots::lock();
    let mut w = window(&[LEVEL], &facts());
    assert!(w.can_edit());
    w.by_command = w.by_command.wrapping_sub(1);
    assert!(!w.can_edit());
    w.by_command = changes_by_command();
    w.opening = true;
    assert!(!w.can_edit(), "not while the goals are read again");
    w.bot.shutdown();
}

#[test]
fn scan_again_after_a_failed_save_reads_the_goals_and_clears_the_warning() {
    let folder = tempfile_dir("unsaved");
    let bot = Bot::new();
    log_in(&bot, "Testhero");
    let folders = Folders { goals: folder.clone(), lists: folder.join("none") };
    let mut w = AioWindow::with_folders(bot.clone(), folders);
    poll_until(&mut w, "the goals are read", |w| w.book.is_some() && !w.looking);
    w.book.as_mut().unwrap().goals.add(GoalKind::Level { level: 99 }).unwrap();
    w.not_saved = Some("the disk is full".into());
    assert!(!w.can_start());
    w.act(&Context::default(), Action::Scan);
    assert!(w.reread && w.opening);
    poll_until(&mut w, "the goals are read again", |w| !w.reread);
    assert_eq!(w.not_saved, None);
    assert!(!has_level(&w.book.as_ref().unwrap().goals, 99), "the unsaved goal is gone");
    bot.shutdown();
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_move_seen_during_a_scan_reads_the_character_again_after_it() {
    let mut w = window(&[LEVEL], &facts());
    let ctx = Context::default();
    w.run = AioSnapshot { seq: 5, ..running() };
    w.looking = true;
    let now = w.bot.aio.snapshot();
    w.follow(&ctx, now);
    assert!(w.relook && w.looker.is_none(), "no second scan while one is out");
    w.take(Answer {
        login: "testhero".into(),
        seq: w.seq,
        looked: true,
        opened: None,
        not_saved: None,
        view: None,
    });
    assert!(!w.looking);
    w.poll(&ctx);
    assert!(!w.relook && w.looking, "read again for the move");
    w.bot.shutdown();
}

#[test]
fn time_left_says_when_leveling_or_blocked_steps_are_left_out() {
    let view = |minutes, leveling, blocked| View { minutes: Some(minutes), leveling, blocked, steps: 3, ..View::default() };
    assert_eq!(time_left(&view(40, false, false)), "About 40 min left");
    assert_eq!(time_left(&view(40, false, true)), "About 40 min for what can be done now");
    assert_eq!(time_left(&view(130, true, false)), "At least 2 h 10 min left. Leveling is not timed yet");
    assert_eq!(
        time_left(&view(40, true, true)),
        "At least 40 min for what can be done now. Leveling is not timed yet"
    );
    assert_eq!(time_left(&view(0, true, false)), "Time left: not known. Leveling is not timed yet");

    // A level goal no longer hides the time of the gold goal beside it.
    let goals = goals(&[GOLD, LEVEL]);
    let v = view_of(&goals, &GoldOnly(Timed(facts())));
    assert_eq!((v.minutes, v.leveling, v.blocked), (Some(45), true, false));
    assert_eq!(time_left(&v), "At least 45 min left. Leveling is not timed yet");
    assert_eq!(v.of(0, &GOLD).unwrap().minutes, Some(45));
    assert_eq!(v.of(1, &LEVEL).unwrap().minutes, None, "a level goal has no time of its own");
}

fn view_of(goals: &Goals, facts: &dyn Facts) -> View {
    view(&scan(), goals, facts, None)
}

#[test]
fn a_goal_that_can_not_be_done_now_is_left_out_of_the_time_and_says_so() {
    let moon = GoalKind::Class { name: "Moon Rogue".into() };
    let goals = goals(&[GOLD, moon.clone()]);
    // Every class is read, so a members class is known to be out of reach for a free player.
    let mut scan = scan();
    scan.all_classes = Reading::Known(());
    let v = view(&scan, &goals, &Timed(facts()), None);
    assert!(v.blocked, "{v:?}");
    assert_eq!(v.minutes, Some(45));
    assert_eq!(time_left(&v), "About 45 min for what can be done now");
    assert_eq!(v.of(1, &moon).unwrap().minutes, None, "{v:?}");
}

#[test]
fn rank_progress_starts_at_none_of_the_way() {
    let rep = GoalKind::Reputation { id: 2 };
    let goals = goals(&[rep.clone()]);
    let at = |rank| {
        let mut scan = scan();
        scan.reputations = Reading::Known(vec![OwnedReputation { id: Some(2), name: "Test Town".into(), rank }]);
        scan.all_reputations = Reading::Known(());
        view(&scan, &goals, &facts(), None).of(0, &rep).cloned().unwrap()
    };
    let first = at(1);
    assert_eq!(first.label(), "0%", "{first:?}");
    assert!(first.detail.contains("Rank 1 of 10"), "{first:?}");
    assert_eq!(at(4).label(), "33%");
}

#[test]
fn a_time_from_the_expected_rate_says_so() {
    let mut run = running();
    run.time_left_secs = Some(720);
    let shown = run_text(&run);
    assert!(shown.contains("Rate: not known yet\nTime left: about 12 min to the next level, expected\n"), "{shown}");
    run.rate_per_min = Some(1_500);
    assert!(run_text(&run).contains("Time left: about 12 min to the next level\n"));
}
