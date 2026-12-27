//! What a run may do from its start to its end: the rights an agent's run gets, and what each
//! switch takes back. Fake host only.

use super::*;
use crate::control::permit::{Denied, IssuedBy, Right, Rights};
use crate::engine::run_record::RunOrigin;
use crate::engine::gbot::{BotCommand, BotConfig};
use crate::script_library::gate::Provenance;
use crate::engine::runner::{Starter, Starting};
use crate::script_library::{risk, state::ScriptsState};

const BUY: &str = r#"{"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":5,"ItemName":"Sword","Qty":1},"#;

struct Stage {
    bot: Arc<Bot>,
    host: Arc<ControlHost>,
    agent: Session,
    dir: std::path::PathBuf,
}

/// A logged-in tab with one script the owner approved, trading included, loaded by an agent.
/// The script does `first`, then waits a minute.
fn stage(first: &str, relogin: bool) -> Stage {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let dir = scratch_dir();
    let state_path = dir.join("scripts-state.json");
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, &bot);
    let host = Arc::new(ControlHost::new(registry, dir.join("library"), state_path.clone()));
    bot.set_scripts_state_path(Some(state_path.clone()));
    let gbot = dir.join("script.gbot");
    let raw = format!(
        r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","AutoRelogin":{relogin},"Commands":{{"$values":[{first}
            {{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":60000}}]}}}}"#
    );
    std::fs::write(&gbot, &raw).unwrap();
    let mut state = ScriptsState::new_empty();
    let key = risk::analyze_gbot_from(&raw, &gbot).approval_key;
    state.approve(&key);
    state.grant_trade(&key);
    state.save(&state_path).unwrap();
    let agent = session(Role::Agent, Caps::agent_default());
    host.set_risky_for_agents(!first.is_empty());
    run(&host, &agent, "bot.load", json!({"path": gbot.to_string_lossy()})).unwrap();
    Stage { bot, host, agent, dir }
}

impl Stage {
    fn start(&self) -> Result<Value, ControlError> {
        run(&self.host, &self.agent, "bot.start", Value::Null)
    }

    fn may(&self, right: Right, account: &str) -> Result<(), Denied> {
        self.bot.runner.run_grant().expect("a run has a grant").ask(right, account)
    }

    fn stop(&self) {
        self.bot.runner.stop();
        let end = Instant::now() + Duration::from_secs(3);
        while self.bot.runner.is_running() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!self.bot.runner.is_running(), "the run did not stop");
    }
}

#[test]
fn an_agents_run_logs_back_in_only_while_ai_control_is_on() {
    let s = stage("", true);
    s.start().unwrap();
    assert_eq!(s.may(Right::Login, "hero"), Ok(()));
    s.host.set_agents_on(false);
    assert_eq!(s.may(Right::Login, "hero"), Err(Denied::TakenBack(Right::Login)));
    std::thread::sleep(Duration::from_millis(100));
    assert!(s.bot.runner.is_running(), "the run itself goes on");
    s.host.set_agents_on(true);
    assert!(s.may(Right::Login, "hero").is_err(), "turning it on again gives nothing back to a running script");
    s.stop();
}

#[test]
fn an_agents_run_does_not_log_in_when_the_script_has_relogin_off() {
    let s = stage("", false);
    s.start().unwrap();
    assert_eq!(s.may(Right::Login, "hero"), Err(Denied::NotGranted(Right::Login)));
    s.stop();
}

#[test]
fn an_agents_run_logs_back_in_only_on_its_own_character() {
    let s = stage("", true);
    s.start().unwrap();
    assert_eq!(s.may(Right::Login, "somebody else"), Err(Denied::OtherAccount));
    assert!(s.may(Right::Login, "hero").is_err(), "the other character ended it for good");
    s.stop();
}

#[test]
fn an_agents_start_is_refused_once_ai_control_is_off() {
    let s = stage("", true);
    s.host.set_agents_on(false);
    let err = s.start().unwrap_err();
    assert!(err.to_string().contains("AI Control was turned off"), "{err}");
    assert!(!s.bot.runner.is_running());
}

#[test]
fn risky_off_leaves_a_later_run_of_the_owner_alone() {
    let s = stage(BUY, false);
    s.start().unwrap();
    s.stop();
    s.bot.try_start_bot_from(RunOrigin::Owner).unwrap();
    s.host.set_risky_for_agents(false);
    std::thread::sleep(Duration::from_millis(200));
    assert!(s.bot.runner.is_running(), "the owner's own run was stopped: {:?}", s.bot.runner.runs().last());
    assert_eq!(s.may(Right::Trade, "hero"), Ok(()));
    s.stop();
}

#[test]
fn a_switch_that_goes_off_during_a_start_ends_it() {
    let s = stage("", true);
    let refuse = |run: &Starting<'_>| -> Result<(), String> {
        assert!(!run.run_id.is_empty());
        Err("the switch went off".into())
    };
    let starter = Starter { class: None, origin: RunOrigin::Agent, by: IssuedBy::Owner, withheld: Rights::NONE, still: Some(&refuse) };
    let err = s.bot.start_bot_as(starter).unwrap_err();
    assert!(err.contains("the switch went off"), "{err}");
    assert!(!s.bot.runner.is_running());
    if let Some(grant) = s.bot.runner.run_grant() {
        assert!(grant.ask(Right::Login, "hero").is_err(), "a refused start kept its rights");
    }
}

#[test]
fn a_script_does_not_start_without_a_character() {
    let s = stage("", true);
    s.bot.state.update_player(PlayerSnapshot { logged_in: true, hp: 100, max_hp: 100, alive: true, ..PlayerSnapshot::default() });
    let err = s.bot.try_start_bot_from(RunOrigin::Owner).unwrap_err();
    assert!(err.contains("No character is logged in on this tab."), "{err}");
    assert!(!s.bot.runner.is_running());
}

#[test]
fn a_plugin_loaded_while_the_switch_goes_off_is_unloaded() {
    let s = stage("", false);
    s.host.set_risky_for_agents(true);
    let plugin = s.dir.join("bqlateplugin.lua");
    std::fs::write(&plugin, "-- does nothing\n").unwrap();
    let state_path = s.dir.join("scripts-state.json");
    // Keeps the script's approval: other tests run the same script at the same time.
    let mut state = ScriptsState::load(&state_path).unwrap();
    let sha = crate::script_library::sha256_hex(&std::fs::read(&plugin).unwrap());
    state.approve(&crate::script_library::ScriptFormat::Lua.approval_key(&sha));
    state.save(&state_path).unwrap();
    s.host.set_agents_on(false);
    let err = run(&s.host, &s.agent, "plugins.load", json!({"path": plugin.to_string_lossy()})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Cancelled, "{err}");
    let end = Instant::now() + Duration::from_secs(2);
    let loaded = || s.bot.plugins.list_entries().iter().any(|e| e.id == "bqlateplugin" && e.loaded);
    while loaded() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!loaded(), "the plugin stayed loaded");
}

#[test]
fn a_run_winding_down_does_not_stop_the_next_one() {
    let s = stage("", false);
    for round in 0..60 {
        s.bot.try_start_bot_from(RunOrigin::Owner).unwrap();
        s.bot.runner.stop();
        s.bot.try_start_bot_from(RunOrigin::Owner).unwrap();
        std::thread::sleep(Duration::from_millis(10));
        assert!(s.bot.runner.is_running(), "round {round}: the run before it freed the runner\n{}",
            s.bot.logs.script_snapshot().lines.iter().rev().take(8).map(|l| l.to_string()).collect::<Vec<_>>().join("\n"));
        s.stop();
    }
}

/// The child every test below reaches: one buy, then a wait. Asking for the shop is the sign that
/// the buy went ahead.
fn write_buying_child(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("child.gbot");
    let raw = r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{"$values":[
        {"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":5,"ItemName":"Sword","Qty":1},
        {"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":60000}]}}"#;
    std::fs::write(&path, raw).unwrap();
    path
}

/// Approves files and lets them trade, so only the run's own rights can stand in the way.
fn approve(bot: &Bot, dir: &std::path::Path, files: &[&std::path::Path]) {
    let state_path = dir.join("scripts-state.json");
    let mut state = ScriptsState::new_empty();
    for file in files {
        let raw = std::fs::read_to_string(file).unwrap();
        let key = risk::analyze_gbot_from(&raw, file).approval_key;
        state.approve(&key);
        state.grant_trade(&key);
    }
    state.save(&state_path).unwrap();
    bot.set_scripts_state_path(Some(state_path));
}

/// A logged-in tab whose script names the script it loads with a variable, so no report made at
/// the start can follow it.
fn variable_parent() -> (Arc<FakeHost>, Arc<Bot>, Arc<ControlHost>, std::path::PathBuf) {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let dir = scratch_dir();
    let child = write_buying_child(&dir);
    let parent = dir.join("parent.gbot");
    std::fs::write(
        &parent,
        r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{"$values":[
            {"$type":"Grimoire.Botting.Commands.Misc.CmdSetVar, Grimoire","Value1":"next","Value2":"child.gbot"},
            {"$type":"Grimoire.Botting.Commands.Misc.CmdLoadBot, Grimoire","BotFileName":"[next]","BotFilePath":"[next]","PassDropList":true,"PassSkillPreset":false}]}}"#,
    )
    .unwrap();
    approve(&bot, &dir, &[&parent, &child]);
    (fake, bot, host, parent)
}

/// The same, for steps built by hand in the Bot window: they have no file to report on.
fn hand_built_parent() -> (Arc<FakeHost>, Arc<Bot>, Arc<ControlHost>) {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let dir = scratch_dir();
    let path = write_buying_child(&dir);
    approve(&bot, &dir, &[&path]);
    // A file loaded first only so the child has a folder to be found in. The steps built after it
    // replace that file, so there is nothing the start report could read.
    let empty = dir.join("empty.gbot");
    std::fs::write(&empty, r#"{"Commands":[]}"#).unwrap();
    load_as_agent(&host, &empty);
    let child = path.to_string_lossy().into_owned();
    let step = BotCommand::LoadBot {
        bot_file_name: child.clone(),
        bot_file_path: child,
        pass_drop_list: true,
        pass_skill_preset: false,
    };
    bot.runner.load_config("Hand built".into(), BotConfig { commands: vec![step], ..BotConfig::default() });
    bot.runner.set_provenance(Provenance::Owner);
    (fake, bot, host)
}

/// Waits until the run bought or stopped, and says whether it bought.
fn bought(fake: &FakeHost, bot: &Bot) -> bool {
    let sent = || fake.saw("loadShop");
    let end = Instant::now() + Duration::from_secs(5);
    while !sent() && bot.runner.is_running() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    sent()
}

fn held_back(bot: &Bot) -> bool {
    bot.logs.script_lines().iter().any(|l| l.contains("an AI started this run without \"Allow risky actions\""))
}

fn start_as_agent(host: &ControlHost) -> Result<Value, ControlError> {
    run(host, &session(Role::Agent, Caps::agent_default()), "bot.start", Value::Null)
}

fn load_as_agent(host: &ControlHost, path: &std::path::Path) {
    let agent = session(Role::Agent, Caps::agent_default());
    run(host, &agent, "bot.load", json!({"path": path.to_string_lossy()})).unwrap();
}

#[test]
fn an_agents_run_without_risky_actions_cannot_buy_through_a_named_by_variable_child() {
    let (fake, bot, host, parent) = variable_parent();
    load_as_agent(&host, &parent);
    start_as_agent(&host).unwrap();
    assert!(!bought(&fake, &bot), "the child bought for an agent without risky actions");
    assert!(!bot.runner.is_running());
    assert!(held_back(&bot), "the refusal does not say why");
}

#[test]
fn an_agents_run_with_risky_actions_buys_through_that_child() {
    let (fake, bot, host, parent) = variable_parent();
    host.set_risky_for_agents(true);
    load_as_agent(&host, &parent);
    start_as_agent(&host).unwrap();
    assert!(bought(&fake, &bot));
    bot.runner.stop();
}

#[test]
fn the_owners_run_buys_through_that_child() {
    let (fake, bot, host, parent) = variable_parent();
    load_as_agent(&host, &parent);
    bot.try_start_bot_from(RunOrigin::Owner).unwrap();
    assert!(bought(&fake, &bot));
    bot.runner.stop();
}

#[test]
fn an_agents_run_of_hand_built_steps_cannot_buy_without_risky_actions() {
    let (fake, bot, host) = hand_built_parent();
    start_as_agent(&host).unwrap();
    assert!(!bought(&fake, &bot), "hand-built steps bought for an agent without risky actions");
    assert!(held_back(&bot), "the refusal does not say why");
}

#[test]
fn turning_risky_actions_on_gives_a_running_run_nothing() {
    let s = stage("", false);
    s.host.set_risky_for_agents(false);
    s.start().unwrap();
    s.host.set_risky_for_agents(true);
    assert_eq!(s.may(Right::Trade, "hero"), Err(Denied::NotGranted(Right::Trade)));
    s.stop();
}
