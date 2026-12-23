//! Checks a command makes at the last moment, and what a file may change before the owner has
//! approved it. Fake host only.

use super::*;
use crate::control::permit;
use crate::drop_filter::{DropFilter, FilterSource};
use crate::options::OptionField;
use crate::script_library::{files::MAX_SCRIPT_BYTES, risk, state::ScriptsState};

/// `run` with a cancel flag of the test's own.
fn run_with(host: &ControlHost, s: &Session, op: &str, params: Value, flag: &AtomicBool) -> Result<Value, ControlError> {
    let call = Call {
        spec: catalogue::find(op).expect("known op"),
        params: &params,
        tab: Some(1),
        run: flag,
        timeout: Duration::from_secs(5),
    };
    exec::run_command(host, s, &call)
}

/// A game that says a quest can be turned in, and ends the call while it answers.
struct EndsTheCall {
    inner: Arc<FakeHost>,
    flag: Arc<AtomicBool>,
}

impl FlashHost for EndsTheCall {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        if name == "canCompleteQuest" {
            self.flag.store(false, Ordering::Release);
        }
        self.inner.call(name, args)
    }
}

#[test]
fn a_turn_in_is_not_sent_once_its_call_has_ended() {
    let fake = Arc::new(FakeHost { answers: vec![("canCompleteQuest", "true")], ..FakeHost::default() });
    let flag = Arc::new(AtomicBool::new(true));
    let bot = logged_in_bot(fake.clone());
    bot.set_host(Arc::new(EndsTheCall { inner: fake.clone(), flag: flag.clone() }));
    let host = host_with(&bot);
    let s = session(Role::Script, Caps::helper_default());
    let _ = run_with(&host, &s, "quest.complete", json!({"id": 77, "special": true}), &flag);
    assert!(fake.saw("canCompleteQuest"), "the turn-in got as far as the last check");
    assert!(!fake.saw("completeQuest"), "{:?}", fake.calls.lock());
}

#[test]
fn a_packet_is_not_sent_once_its_call_has_ended() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let s = session(Role::Script, Caps::helper_default().with(Cap::PacketSend));
    let packet = json!({"packet": "%xt%zm%cmd%1%tfer%Hero%yulgar%"});
    let ended = AtomicBool::new(false);
    let err = run_with(&host, &s, "packet.send", packet, &ended).unwrap_err();
    assert_eq!(err.code, ErrorCode::Cancelled, "{err}");
    assert!(!fake.saw("sendPacket"), "{:?}", fake.calls.lock());
}

#[test]
fn a_script_drop_list_needs_a_running_script() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    for role in [Role::Script, Role::Agent] {
        let s = session(role, Caps::helper_default());
        let err = run(&host, &s, "drops.script_filter", json!({"keep": ["Sword"]})).unwrap_err();
        assert_eq!(err.code, ErrorCode::Refused, "{err}");
        assert!(bot.drop_governor.current().is_none(), "a list was left with no script to end it");
        // Taking a list away is always fine.
        run(&host, &s, "drops.script_filter", json!({"clear": true})).unwrap();
    }
}

#[test]
fn a_script_is_not_told_the_owners_drop_filter() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let owner = DropFilter { keep: vec!["Private Wish".into()], reject: vec![], reject_others: false };
    bot.drop_governor.set_owner_filter(Some(&owner)).unwrap();
    let s = session(Role::Script, Caps::helper_default());
    let out = run(&host, &s, "drops.script_filter", json!({"clear": true})).unwrap();
    assert!(!out.to_string().contains("Private Wish"), "{out}");
    assert_eq!(out["script"], Value::Null);
    assert!(matches!(bot.drop_governor.current(), Some((_, by)) if !matches!(by, FilterSource::Script)));
}

#[test]
fn a_script_file_is_read_within_limits_and_never_guessed_at() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    host.set_risky_for_agents(true);
    let s = session(Role::Agent, Caps::agent_default());
    let dir = scratch_dir();
    let code = |op: &str, path: &std::path::Path| {
        run(&host, &s, op, json!({"path": path.to_string_lossy()})).map_err(|e| e.code)
    };

    // Bytes that are not text were replaced one by one, so what ran was not what was in the file.
    let odd = dir.join("odd.gbot");
    std::fs::write(&odd, b"{\"Author\": \"\xff\xfe\"}").unwrap();
    assert_eq!(code("bot.load", &odd), Err(ErrorCode::NotFound));

    for (op, name) in [("bot.load", "big.gbot"), ("bot.load", "big.bqchain"), ("plugins.load", "big.lua")] {
        let big = dir.join(name);
        std::fs::File::create(&big).unwrap().set_len(MAX_SCRIPT_BYTES + 1).unwrap();
        assert_eq!(code(op, &big), Err(ErrorCode::NotFound), "{name}");
    }

    // A link to a script still loads, as it does from the window.
    let real = dir.join("real.gbot");
    std::fs::write(&real, "{}").unwrap();
    let link = dir.join("link.gbot");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    code("bot.load", &link).unwrap();
}

#[test]
fn a_file_the_owner_has_not_approved_does_not_choose_who_to_follow() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let s = session(Role::Agent, Caps::agent_default());
    let dir = scratch_dir();
    let path = dir.join("follower.gbot");
    let raw = r#"{"FollowCheck": true, "FollowName": "Stranger", "HidePlayers": true}"#;
    std::fs::write(&path, raw).unwrap();
    let load = || run(&host, &s, "bot.load", json!({"path": path.to_string_lossy()})).unwrap();

    let out = load();
    assert_eq!(out["follow_left_off"], true, "{out}");
    assert!(!bot.options.get().follow_enabled);
    assert!(bot.options.get().hide_players, "the file's other options apply");

    // Following someone by the owner's choice goes on.
    bot.change_options(|o| {
        o.follow_enabled = true;
        o.follow_player = "Friend".into();
    });
    assert_eq!(load()["follow_left_off"], true);
    assert!(bot.options.get().follow_enabled);
    assert_eq!(bot.options.get().follow_player, "Friend");

    // Once the owner has approved the file, its own choice holds.
    let state_path = dir.join("scripts-state.json");
    let host = {
        let registry = Arc::new(TabRegistry::default());
        registry.register(1, &bot);
        Arc::new(ControlHost::new(registry, dir.join("library"), state_path.clone()))
    };
    let mut state = ScriptsState::new_empty();
    state.approve(&risk::analyze_gbot_from(raw, &path).approval_key);
    state.save(&state_path).unwrap();
    let out = run(&host, &s, "bot.load", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(out.get("follow_left_off").is_none(), "{out}");
    assert_eq!(bot.options.get().follow_player, "Stranger");
}

/// A C# script's session on a tab where its run is going on and a .gbot is loaded.
fn beside_a_loaded_gbot(fake: &Arc<FakeHost>) -> (Arc<Bot>, Arc<ControlHost>, Session) {
    let bot = logged_in_bot(fake.clone());
    bot.load_gbot_str("beside.gbot", r#"{"HidePlayers": false}"#).unwrap();
    bot.script_options.begin_run("cs-run", &bot.options);
    let host = host_with(&bot);
    (bot, host, session(Role::Script, Caps::helper_default()))
}

#[test]
fn hide_players_set_as_a_lite_flag_is_the_scripts_and_not_the_owners() {
    let fake = Arc::new(FakeHost::default());
    let (bot, host, s) = beside_a_loaded_gbot(&fake);
    let set = run(&host, &s, "options.lite", json!({"flags": {"bHidePlayers": true}})).unwrap();
    assert_eq!(set["set"], 1);
    assert!(bot.options.get().hide_players);
    assert!(!fake.saw("setGameObject"), "written past the option: {:?}", fake.calls.lock());
    bot.script_options.end_run("cs-run", &bot.options);
    assert!(!bot.options.get().hide_players, "the owner's setting is back");
}

#[test]
fn an_option_set_by_a_direct_call_ends_with_the_run() {
    for (name, field) in [
        ("setHidePlayers", OptionField::HidePlayers),
        ("setLagKiller", OptionField::LagKiller),
        ("setDisableAnimations", OptionField::DisableAnimations),
    ] {
        let fake = Arc::new(FakeHost::default());
        let (bot, host, s) = beside_a_loaded_gbot(&fake);
        let before = field.read(&bot.options.get());
        run(&host, &s, "flash.call", json!({"fn": name, "args": [before == 0]})).unwrap();
        assert!(fake.saw(name));
        assert_ne!(field.read(&bot.options.get()), before, "{name}: BeastQuest knows what the game was told");
        bot.script_options.end_run("cs-run", &bot.options);
        assert_eq!(field.read(&bot.options.get()), before, "{name}: the owner's setting is back");
    }
}

#[test]
fn a_csharp_script_does_not_change_the_options_of_a_loaded_gbot() {
    let fake = Arc::new(FakeHost::default());
    let (bot, host, s) = beside_a_loaded_gbot(&fake);
    run(&host, &s, "options.set", json!({"hide_players": true})).unwrap();
    assert!(bot.options.get().hide_players);
    assert!(!bot.runner.config().hide_players, "the loaded script took a C# script's option");
}

#[test]
fn a_drop_list_set_as_its_run_ends_does_not_stay() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let permit = permit::Permit::issue(permit::Issue {
        ticket: permit::ticket(),
        run_id: "ends-while-setting",
        keys: &["k-ends-while-setting"],
        account: Some("Hero"),
        by: permit::IssuedBy::Owner,
        rights: permit::Rights::of(&[]),
    })
    .expect("issued");
    let list = DropFilter { keep: vec!["Late Item".into()], reject: vec![], reject_others: false };
    exec::keep_script_drops(&bot, Some(&permit), Some(&list)).expect("the run is on");
    assert!(matches!(bot.drop_governor.current(), Some((_, FilterSource::Script))));

    permit.end();
    let err = exec::keep_script_drops(&bot, Some(&permit), Some(&list)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Cancelled, "{err}");
    assert!(bot.drop_governor.current().is_none(), "nothing is left to take the list away later");
}

/// The whole way through: approved in the saved choices, loaded, acting, then the approval is
/// taken out of the saved choices.
#[test]
fn a_loaded_plugin_can_no_longer_act_once_its_approval_is_withdrawn() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let dir = scratch_dir();
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, &bot);
    let state_path = dir.join("scripts-state.json");
    let host = ControlHost::new(registry, dir.join("library"), state_path.clone());
    bot.set_scripts_state_path(Some(state_path.clone()));
    host.set_risky_for_agents(true);
    let agent = session(Role::Agent, Caps::agent_default());

    let plugin = dir.join("withdrawnplugin.lua");
    std::fs::write(
        &plugin,
        "plugin = { name = 'Withdrawn', tick_ms = 100 }\n\
         function on_tick() player.walk_to(5, 5) end\n\
         function on_unload() log('withdrawn walk ' .. tostring(player.walk_to(5, 5))) end\n",
    )
    .unwrap();
    let key = crate::script_library::ScriptFormat::Lua
        .approval_key(&crate::script_library::sha256_hex(&std::fs::read(&plugin).unwrap()));
    let mut state = ScriptsState::new_empty();
    state.approve(&key);
    state.save(&state_path).unwrap();
    run(&host, &agent, "plugins.load", json!({"path": plugin.to_string_lossy()})).expect("approved");

    let calls = || fake.calls.lock().iter().filter(|(name, ..)| name == "walkTo").count();
    let until = |what: &str, done: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    until("the plugin acts while it is approved", &|| calls() > 0);

    ScriptsState::new_empty().save(&state_path).unwrap();
    let ended = || bot.logs.debug_lines().iter().any(|l| l.contains("withdrawn walk nil"));
    until("the plugin ends, and its last call is refused", &ended);
    let after = calls();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(calls(), after, "nothing reaches the game after that");
}
