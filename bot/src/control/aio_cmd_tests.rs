//! The AIO Beast commands. Fake host only: no plan is played here (`aio::run_tests` does that).

use super::*;
use crate::aio::run::{Caller, HELD_BACK};
use crate::aio::spots::SpotBook;
use crate::control::aio_cmd::ControlCaller;
use crate::control::permit::{Right, Rights};

struct Stage {
    bot: Arc<Bot>,
    host: Arc<ControlHost>,
    agent: Session,
}

/// A tab logged in as `login`; each test has its own, because the goals are saved by login.
fn stage(login: &str) -> Stage {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let mut player = bot.read_player(Clone::clone);
    player.username = login.into();
    bot.state.update_player(player);
    let dir = scratch_dir();
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, &bot);
    let host = Arc::new(ControlHost::new(registry, dir.join("library"), dir.join("scripts-state.json")));
    host.owned_by(&host);
    bot.set_scripts_state_path(Some(dir.join("scripts-state.json")));
    Stage { bot, host, agent: session(Role::Agent, Caps::agent_default()) }
}

impl Stage {
    fn send(&self, op: &str, params: Value) -> Result<Value, ControlError> {
        run(&self.host, &self.agent, op, params)
    }

    fn caller(&self) -> ControlCaller {
        ControlCaller { host: Arc::downgrade(&self.host), session: self.agent.clone() }
    }

    fn load_spot(&self) {
        let book = SpotBook::shipped().unwrap();
        self.bot.load_quest_chain("AIO Beast: test", book.spots()[0].chain().unwrap()).unwrap();
    }

    fn stop(&self) {
        self.bot.runner.stop();
        let end = Instant::now() + Duration::from_secs(5);
        while self.bot.runner.is_running() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!self.bot.runner.is_running(), "the run did not stop");
    }
}

#[test]
fn a_run_of_the_plan_never_holds_the_risky_rights() {
    let _off = crate::script_library::gate::switch::as_released();
    let s = stage("aio-rights");
    s.host.set_risky_for_agents(true);
    s.load_spot();
    s.caller().start(&s.bot, HELD_BACK).unwrap();
    let grant = s.bot.runner.run_grant().expect("a run has a grant");
    for right in [Right::Trade, Right::Bank, Right::Shop, Right::Packets] {
        assert!(grant.ask(right, "aio-rights").is_err(), "{right:?}");
    }
    s.stop();
    // The same agent and the same steps with nothing held back: the rights are there.
    s.load_spot();
    s.caller().start(&s.bot, Rights::NONE).unwrap();
    let grant = s.bot.runner.run_grant().expect("a run has a grant");
    assert!(grant.ask(Right::Trade, "aio-rights").is_ok());
    s.stop();
}

#[test]
fn an_agents_plan_enhances_gear_only_while_risky_actions_are_allowed() {
    let s = stage("aio-gear");
    let caller = s.caller();
    assert!(!caller.may_enhance());
    s.host.set_risky_for_agents(true);
    assert!(caller.may_enhance());
    s.host.set_agents_on(false);
    assert!(!caller.may_enhance(), "AI Control is off");
    s.host.set_agents_on(true);
    s.host.set_risky_for_agents(false);
    assert!(!caller.may_enhance(), "asked again each time");
    let gone = ControlCaller { host: std::sync::Weak::new(), session: s.agent };
    assert!(!gone.may_enhance());
    assert!(crate::aio::run::OwnerCaller.may_enhance());
}

#[test]
fn every_run_of_the_plan_asks_again_whether_the_agent_may_start_it() {
    let _off = crate::script_library::gate::switch::as_released();
    let s = stage("aio-again");
    let caller = s.caller();
    s.load_spot();
    caller.start(&s.bot, HELD_BACK).unwrap();
    s.stop();
    s.host.set_agents_on(false);
    s.load_spot();
    let why = caller.start(&s.bot, HELD_BACK).unwrap_err();
    assert!(why.contains("AI Control was turned off"), "{why}");
    assert!(!s.bot.runner.is_running());
}

#[test]
fn goals_are_saved_and_read_back() {
    let s = stage("aio-goals");
    let before = s.send("aio.state", Value::Null).unwrap();
    assert_eq!((&before["state"], &before["goals"]), (&json!("idle"), &json!([])));
    let list = json!([{"goal": "level", "level": 30}, {"goal": "gold", "amount": 5000, "paused": true}]);
    let changes = crate::aio::goals::changes_by_command();
    s.send("aio.goals.set", json!({"goals": list, "own_order": true, "use_boosts": false})).unwrap();
    assert!(crate::aio::goals::changes_by_command() > changes, "an open window reads them again");
    let after = s.send("aio.state", Value::Null).unwrap();
    assert_eq!(after["goals"][0], json!({"goal": "level", "level": 30, "paused": false}));
    assert_eq!(after["goals"][1], json!({"goal": "gold", "amount": 5000, "paused": true}));
    assert_eq!(after["own_order"], json!(true));
    assert_eq!(after["options"], json!({"ac_limit": 0, "rank_classes": true, "use_boosts": false, "choices": []}));
    // The whole list is replaced, and what was not named stays.
    s.send("aio.goals.set", json!({"goals": [{"goal": "max_gold"}]})).unwrap();
    let last = s.send("aio.state", Value::Null).unwrap();
    assert_eq!(last["goals"], json!([{"goal": "max_gold", "paused": false}]));
    assert_eq!(last["options"]["use_boosts"], json!(false));
}

#[test]
fn one_bad_goal_saves_nothing() {
    let s = stage("aio-bad");
    s.send("aio.goals.set", json!({"goals": [{"goal": "level", "level": 20}]})).unwrap();
    for bad in [
        json!([{"goal": "level", "level": 30}, {"goal": "level", "level": 0}]),
        json!([{"goal": "level", "level": 30, "pasued": true}]),
        json!([{"goal": "level", "level": 30}, {"goal": "level", "level": 30}]),
        json!([{"goal": "everything"}]),
        json!(["level"]),
        json!("level"),
    ] {
        let err = s.send("aio.goals.set", json!({"goals": bad})).unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest, "{bad}: {err}");
    }
    let err = s.send("aio.goals.set", json!({"goals": [], "ac_limit": 500})).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest, "the AC limit is the player's: {err}");
    let now = s.send("aio.state", Value::Null).unwrap();
    assert_eq!(now["goals"], json!([{"goal": "level", "level": 20, "paused": false}]));
}

#[test]
fn start_is_refused_while_logged_out_or_with_ai_control_off() {
    let s = stage("aio-start");
    s.host.set_agents_on(false);
    let err = s.send("aio.start", Value::Null).unwrap_err();
    assert!(err.to_string().contains("AI Control was turned off"), "{err}");
    s.host.set_agents_on(true);
    let mut player = s.bot.read_player(Clone::clone);
    player.logged_in = false;
    s.bot.state.update_player(player);
    assert_eq!(s.send("aio.start", Value::Null).unwrap_err().code, ErrorCode::NotLoggedIn);
    assert_eq!(s.send("aio.state", Value::Null).unwrap()["goals"], Value::Null);
    assert!(!s.bot.aio.is_active());
}

#[test]
fn the_goals_stay_as_they_are_while_the_plan_runs_and_stop_ends_it() {
    let s = stage("aio-running");
    s.send("aio.goals.set", json!({"goals": [{"goal": "level", "level": 30}]})).unwrap();
    s.send("aio.start", Value::Null).unwrap();
    if s.bot.aio.is_active() {
        let set = s.send("aio.goals.set", json!({"goals": []}));
        assert!(set.is_err() || !s.bot.aio.is_active(), "goals changed while the plan ran");
    }
    s.send("aio.stop", Value::Null).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while s.bot.aio.is_active() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!s.bot.aio.is_active(), "the plan did not stop");
    assert!(!s.bot.runner.is_running());
}

#[test]
fn the_general_stop_between_two_runs_ends_the_plan_but_the_plans_own_does_not() {
    use crate::engine::run_record::RunOutcome;
    let s = stage("aio-between");
    s.bot.stop_bot();
    assert_eq!(s.bot.aio.asked_to_stop(), None, "no plan is played");

    s.bot.aio.between_runs();
    assert!(!s.bot.runner.is_running());
    s.bot.stop_bot_because(RunOutcome::Finished, "Level 10 is reached.");
    assert_eq!(s.bot.aio.asked_to_stop(), None, "the plan ends its own runs and goes on");
    s.bot.stop_bot();
    assert!(s.bot.aio.asked_to_stop().is_some_and(|why| why.starts_with("You pressed Stop.")));

    // Game staff in the map or a refused account ends the plan too, and the reason is shown.
    s.bot.aio.between_runs();
    s.bot.stop_bot_because(RunOutcome::StoppedByRule, "Game staff came into the map.");
    s.bot.stop_bot();
    assert_eq!(s.bot.aio.asked_to_stop().as_deref(), Some("Game staff came into the map."));
}

#[test]
fn text_that_can_name_a_script_is_marked_as_untrusted() {
    let s = stage("scriptnames");
    let answer = s.send("aio.state", Value::Null).unwrap();
    let paths: Vec<&str> = answer["untrusted_paths"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    for path in ["/why", "/step/title", "/step/spot", "/skipped/*/title", "/skipped/*/reason"] {
        assert!(paths.contains(&path), "{path}");
    }
}

#[test]
fn only_the_listed_class_move_gets_its_right_until_stop() {
    use crate::aio::classes::ClassStart;
    use crate::aio::run::OwnerCaller;
    use crate::engine::chain_act::ChainAction;
    use crate::script_library::chain::{ChainStep, QuestChain};
    let _off = crate::script_library::gate::switch::as_released();
    let s = stage("aio-class");
    let agent = s.caller();
    for (right, action) in [
        (Right::Shop, ChainAction::Buy { item: "Fighter".into(), shop: 17, count: 1, ac: true, price: Some(100) }),
        (Right::Bank, ChainAction::BankIn { item: "Spare".into(), count: None }),
    ] {
        let mut chain = QuestChain::new("AIO Beast: class");
        chain.version = 2;
        // Keep the fake runner on its first hunt while its permit is inspected.
        let mut hunt = ChainStep::new(0, "forest");
        hunt.monsters.push("Wolf".into());
        hunt.item = "Stone".into();
        chain.steps.push(hunt);
        let mut step = ChainStep::new(0, if right == Right::Shop { "town" } else { "" });
        step.action = Some(action);
        chain.steps.push(step);
        let compiled = chain.compile().unwrap();
        let ac = if right == Right::Shop { 100 } else { 0 };
        let start = ClassStart::new(&compiled.config, "aio-class", ac).unwrap();
        assert!(start.check(&compiled.config, "changed", start.held).is_err());
        assert!(start.check(&Default::default(), "aio-class", start.held).is_err());
        s.bot.load_quest_chain(&chain.name, compiled.clone()).unwrap();
        s.host.set_risky_for_agents(false);
        assert!(agent.start_class(&s.bot, start.held, Some(&start)).is_err());
        for caller in [&OwnerCaller as &dyn Caller, &agent] {
            s.host.set_risky_for_agents(true);
            s.bot.load_quest_chain(&chain.name, compiled.clone()).unwrap();
            caller.start_class(&s.bot, start.held, Some(&start)).unwrap();
            let grant = s.bot.runner.run_grant().unwrap();
            for r in [Right::Shop, Right::Trade, Right::Bank, Right::Packets] {
                assert_eq!(grant.ask(r,"aio-class").is_ok(), r == right);
            }
            assert_eq!(grant.acs_left(), ac);
            s.stop();
            let deadline = Instant::now() + Duration::from_secs(1);
            while grant.ask(right, "aio-class").is_ok() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(grant.ask(right, "aio-class").is_err());
        }
        if ac > 0 {
            s.bot.load_quest_chain(&chain.name, compiled).unwrap();
            assert!(OwnerCaller.start(&s.bot, Rights::NONE).unwrap_err().contains("AC allowance"));
        }
    }
}
