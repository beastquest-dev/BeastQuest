//! Holds of game options and performance settings, the performance commands and the bot
//! section of `state`, against a fake app.

use super::*;
use crate::control::exec::{AppExecutor, PerfSetting};
use crate::control::perf::{PerfBefore, PerfField, PerfHolds, PerfLog, Sample};
use crate::options::OptionField;

/// An app with performance settings of its own, all 0 or off.
#[derive(Default)]
struct FakeApp {
    log: Arc<PerfLog>,
    holds: PerfHolds,
    panels: Mutex<Vec<String>>,
    /// Run once inside the next `hold_perf`.
    during_hold: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl AppExecutor for FakeApp {
    fn select_tab(&self, _: u64, _: Duration) -> Result<(), ControlError> {
        Ok(())
    }
    fn screenshot(&self, _: Duration) -> Result<Vec<u8>, ControlError> {
        Ok(Vec::new())
    }
    fn perf_log(&self) -> Option<Arc<PerfLog>> {
        Some(self.log.clone())
    }
    fn perf_settings(&self) -> Result<Vec<PerfSetting>, ControlError> {
        Ok(PerfField::ALL
            .into_iter()
            .map(|field| match self.holds.value(field) {
                Some(value) => PerfSetting { field, value, own: Some(0) },
                None => PerfSetting { field, value: 0, own: None },
            })
            .collect())
    }
    fn hold_perf(&self, session: u64, values: &[(PerfField, i64)]) -> Result<PerfBefore, ControlError> {
        let held = self.holds.hold(session, values).map_err(exec::hold_refused);
        let during = self.during_hold.lock().take();
        if let Some(during) = during {
            during();
        }
        held
    }
    fn undo_perf(&self, before: &PerfBefore) {
        self.holds.undo(before);
    }
    fn release_perf(&self, session: u64, fields: Option<&[PerfField]>) -> Vec<PerfField> {
        self.holds.release(session, fields)
    }
    fn show_window(&self, _: Duration) -> Result<(), ControlError> {
        Ok(())
    }
    fn open_panel(&self, panel: &str, _: Duration) -> Result<(), ControlError> {
        self.panels.lock().push(panel.into());
        Ok(())
    }
}

struct Rig {
    host: Arc<ControlHost>,
    app: Arc<FakeApp>,
    bot: Arc<Bot>,
    agent: Session,
}

fn rig() -> Rig {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let app = Arc::new(FakeApp::default());
    host.set_app(Some(app.clone()));
    Rig { host, app, bot, agent: session(Role::Agent, Caps::agent_default()) }
}

impl Rig {
    fn ok(&self, op: &str, params: Value) -> Value {
        run(&self.host, &self.agent, op, params).unwrap_or_else(|e| panic!("{op}: {e}"))
    }
    fn err(&self, op: &str, params: Value) -> ErrorCode {
        run(&self.host, &self.agent, op, params).expect_err(op).code
    }
}

#[test]
fn a_bot_cannot_turn_lag_killer_on_during_a_hold_and_its_wish_shows_after() {
    let r = rig();
    let held = r.ok("options.hold", json!({"lag_killer": false, "fps": 24}));
    assert_eq!(held["held_over"]["lag_killer"], false);
    // Every way a bot sets options: loading a file, a whole write, and one field.
    r.bot.load_gbot_str("farm.gbot", r#"{"LagKiller": true, "HidePlayers": true}"#).unwrap();
    assert!(!r.bot.options.get().lag_killer, "loading a bot does not break the hold");
    assert!(!r.bot.options.effective_lag_killer(true));
    assert!(r.bot.options.get().hide_players, "what is not held is the bot's");
    let mut o = r.bot.options.get();
    o.lag_killer = true;
    o.fps = 15;
    r.bot.apply_live_options(o);
    r.bot.options.update(|o| o.lag_killer = true);
    assert_eq!((r.bot.options.get().lag_killer, r.bot.options.get().fps), (false, 24));
    let read = r.ok("options.get", json!({}));
    assert_eq!((&read["lag_killer"], &read["held_over"]["lag_killer"]), (&json!(false), &json!(true)));

    let ended = r.ok("options.release", json!({"names": ["lag_killer"]}));
    assert_eq!(ended["released"], json!(["lag_killer"]));
    assert!(r.bot.options.get().lag_killer, "the bot's own setting shows again");
    assert_eq!(r.bot.options.get().fps, 24, "still held");
    r.ok("options.release", json!({}));
    assert_eq!(r.bot.options.get().fps, 15);
    assert!(r.ok("options.get", json!({})).get("held_over").is_none());
}

#[test]
fn a_whole_write_of_what_was_read_does_not_make_a_held_value_the_tabs_own() {
    let r = rig();
    r.bot.options.update(|o| o.lag_killer = true);
    r.ok("options.hold", json!({"lag_killer": false}));
    let mut o = r.bot.options.get();
    o.infinite_range = true;
    r.bot.apply_live_options(o);
    assert!(r.bot.options.own().lag_killer);
    assert!(r.bot.runner.config().lag_killer, "the loaded bot does not get the held value");
    // Asked for by name, the same value is the tab's own from now on.
    r.ok("options.set", json!({"lag_killer": false}));
    r.ok("options.release", json!({}));
    assert!(!r.bot.options.get().lag_killer);
}

#[test]
fn the_owner_wins_over_a_hold() {
    let r = rig();
    r.ok("options.hold", json!({"lag_killer": false, "hide_players": false}));
    let mut o = r.bot.options.get();
    o.lag_killer = true;
    r.bot.apply_owner_options(o);
    assert!(r.bot.options.get().lag_killer);
    let held: Vec<_> = r.bot.options.holds().iter().map(|h| h.field).collect();
    assert_eq!(held, [OptionField::HidePlayers], "only what the owner changed is let go");
    assert_eq!(r.err("options.hold", json!({"lag_killer": false})), ErrorCode::Refused);
    // The game's own checkbox is the owner too, but not the echo of what the app sent.
    r.bot.on_flash_call("hidePlayersChanged", &["false".into()]);
    assert_eq!(r.bot.options.holds().len(), 1);
    r.bot.on_flash_call("hidePlayersChanged", &["true".into()]);
    assert!(r.bot.options.holds().is_empty() && r.bot.options.get().hide_players);
    r.ok("options.release", json!({}));
    assert!(r.bot.options.get().lag_killer);
    // Picking the held value itself is a choice as well.
    r.ok("options.hold", json!({"fps": 30}));
    r.bot.owner_picks(&[(OptionField::Fps, 30)]);
    assert!(r.bot.options.holds().is_empty());
    assert_eq!(r.bot.options.own().fps, 30);
}

#[test]
fn two_connections_do_not_fight_over_an_option() {
    let r = rig();
    r.ok("options.hold", json!({"lag_killer": false}));
    let other = Session { id: 2, ..r.agent.clone() };
    let e = run(&r.host, &other, "options.hold", json!({"fps": 20, "lag_killer": true})).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert_eq!(r.bot.options.holds().len(), 1, "all or nothing");
    let ended = run(&r.host, &other, "options.release", json!({})).unwrap();
    assert_eq!(ended["released"], json!([]));
    r.host.release_holds(1);
    assert!(r.bot.options.holds().is_empty());
}

#[test]
fn bad_holds_are_refused() {
    let r = rig();
    for params in [json!({}), json!({"fps": 5}), json!({"walk_speed": 100}), json!({"lag_killer": 1}), json!({"login": true})] {
        assert_eq!(r.err("options.hold", params.clone()), ErrorCode::BadRequest, "{params}");
    }
    assert_eq!(r.err("options.release", json!({"names": ["password"]})), ErrorCode::BadRequest);
    for params in [json!({}), json!({"render_scale": "tiny"}), json!({"fps_cap": 500})] {
        assert_eq!(r.err("perf.settings.hold", params.clone()), ErrorCode::BadRequest, "{params}");
    }
    assert!(r.bot.options.holds().is_empty());
}

#[test]
fn a_cancelled_hold_holds_nothing() {
    let r = rig();
    // Held by an earlier request, which stays.
    r.ok("options.hold", json!({"lag_killer": false, "fps": 40}));
    r.ok("perf.settings.hold", json!({"warn_mb": 512}));
    for (op, params) in [("options.hold", json!({"fps": 20})), ("perf.settings.hold", json!({"fps_cap": 20}))] {
        let flag = AtomicBool::new(false);
        let call = Call {
            spec: catalogue::find(op).unwrap(),
            params: &params,
            tab: Some(1),
            run: &flag,
            timeout: Duration::from_secs(5),
        };
        assert_eq!(exec::run_command(&r.host, &r.agent, &call).unwrap_err().code, ErrorCode::Cancelled, "{op}");
        assert_eq!(r.bot.options.holds().len(), 2, "{op}");
        assert_eq!(r.bot.options.get().fps, 40, "{op}");
        assert_eq!(r.app.holds.value(PerfField::FpsCap), None);
        assert_eq!(r.app.holds.value(PerfField::WarnMb), Some(512));
    }
}

#[test]
fn a_preset_one_tab_refuses_is_held_nowhere() {
    let r = rig();
    let second = logged_in_bot(Arc::new(FakeHost::default()));
    r.host.registry.register(2, &second);
    second.options.hold(9, &[(OptionField::HidePlayers, 0)]).unwrap();
    assert_eq!(r.err("perf.settings.hold", json!({"lag_preset": "low"})), ErrorCode::Refused);
    assert!(r.bot.options.holds().is_empty());
    assert_eq!(r.app.holds.value(PerfField::RenderScale), None);
}

#[test]
fn a_direct_game_call_does_not_get_around_a_hold() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let agent = session(Role::Agent, Caps::agent_default());
    let helper = Session { id: 2, ..session(Role::Script, Caps::helper_default()) };
    run(&host, &agent, "options.hold", json!({"disable_animations": false, "lag_killer": false})).unwrap();
    let sent = |name: &str| fake.calls.lock().iter().filter(|(n, ..)| n == name).map(|(_, a, ..)| a.clone()).collect::<Vec<_>>();
    for name in ["setDisableAnimations", "setLagKiller"] {
        run(&host, &helper, "flash.call", json!({"fn": name, "args": [true]})).unwrap();
        assert!(sent(name).iter().all(|a| !a.contains("true")), "{name}: {:?}", sent(name));
    }
    // The background pace still may, and is not taken for the tab's own wish.
    bot.change_options(|o| o.lag_killer = false);
    bot.options.set_inactive_tab(true);
    bot.flash().unwrap().call_bool("setLagKiller", &[FlashArg::Bool(true)]).unwrap();
    assert!(sent("setLagKiller").last().unwrap().contains("true"));
    bot.options.set_inactive_tab(false);
    run(&host, &agent, "options.release", json!({})).unwrap();
    assert!(bot.options.get().disable_animations, "what the script asked for shows now");
    assert!(!bot.options.get().lag_killer);
}

#[test]
fn a_direct_call_that_asks_for_the_held_value_is_kept_too() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let agent = session(Role::Agent, Caps::agent_default());
    let helper = Session { id: 2, ..session(Role::Script, Caps::helper_default()) };
    bot.change_options(|o| o.disable_animations = true);
    run(&host, &agent, "options.hold", json!({"disable_animations": false, "lag_killer": false})).unwrap();
    run(&host, &helper, "flash.call", json!({"fn": "setDisableAnimations", "args": [false]})).unwrap();
    // In the background the pace decides what is sent, not what the script asked for.
    bot.options.set_inactive_tab(true);
    run(&host, &helper, "flash.call", json!({"fn": "setLagKiller", "args": [true]})).unwrap();
    bot.options.set_inactive_tab(false);
    run(&host, &agent, "options.release", json!({})).unwrap();
    assert!(!bot.options.get().disable_animations);
    assert!(bot.options.get().lag_killer);
}

#[test]
fn a_direct_walk_speed_call_keeps_to_both_walk_speed_holds() {
    for (hold, sent) in [
        (json!({"walk_speed_enabled": false}), "8"),
        (json!({"walk_speed_enabled": true}), "30"),
        (json!({"walk_speed": 20}), "20"),
        (json!({"walk_speed": 20, "walk_speed_enabled": false}), "8"),
    ] {
        let fake = Arc::new(FakeHost::default());
        let bot = logged_in_bot(fake.clone());
        let host = host_with(&bot);
        run(&host, &session(Role::Agent, Caps::agent_default()), "options.hold", hold.clone()).unwrap();
        let helper = Session { id: 2, ..session(Role::Script, Caps::helper_default()) };
        run(&host, &helper, "flash.call", json!({"fn": "setWalkSpeed", "args": [30]})).unwrap();
        let args = fake.calls.lock().iter().rev().find(|(n, ..)| n == "setWalkSpeed").unwrap().1.clone();
        assert!(args.contains(sent) && (sent == "30" || !args.contains("30")), "{hold}: {args:?}");
    }
}

#[test]
fn undoing_a_hold_leaves_a_later_one() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let first = bot.options.hold(1, &[(OptionField::Fps, 20)]).unwrap();
    bot.options.hold(1, &[(OptionField::Fps, 30)]).unwrap();
    bot.options.undo_hold(&first);
    assert_eq!(bot.options.get().fps, 30);
}

#[test]
fn a_preset_is_held_with_the_options_it_stands_for() {
    let r = rig();
    let second = logged_in_bot(Arc::new(FakeHost::default()));
    r.host.registry.register(2, &second);
    let v = r.ok("perf.settings.hold", json!({"lag_preset": "low", "fps_cap": 30}));
    assert_eq!((&v["render_scale"], &v["lag_preset"], &v["fps_cap"]), (&json!("fast"), &json!("low"), &json!(30)));
    assert_eq!(v["held_over"]["render_scale"], "full");
    for bot in [&r.bot, &second] {
        let o = bot.options.get();
        assert!(o.hide_players && o.disable_animations);
        assert_eq!(o.fps, 30);
    }
    r.ok("options.release", json!({"names": ["lag_preset"]}));
    assert_eq!(r.ok("perf.settings.get", json!({}))["render_scale"], "full");
    for bot in [&r.bot, &second] {
        let o = bot.options.get();
        assert!(!o.hide_players && !o.disable_animations);
        assert_eq!(o.fps, 30, "held on its own");
    }
    r.ok("options.release", json!({}));
    assert!(second.options.holds().is_empty());
    assert_eq!(r.ok("perf.settings.get", json!({}))["held_over"], json!({}));
}

#[test]
fn a_run_that_ends_ends_the_holds_and_says_why_it_ended() {
    use crate::engine::run_record::{RunKind, RunOrigin, RunOutcome, RunStart};
    let r = rig();
    assert!(r.ok("state", json!({"sections": ["bot"]}))["bot"]["end_reason"].is_null());
    r.ok("options.hold", json!({"lag_killer": false}));
    let run = r.bot.runner.runs().begin(
        RunStart {
            origin: RunOrigin::Agent,
            kind: RunKind::Gbot,
            account: None,
            name: "farm.gbot".into(),
            approval_key: None,
            steps: None,
            kills: 0,
            drops: 0,
            scrub: Default::default(),
        },
        Instant::now(),
        std::time::SystemTime::now(),
    );
    crate::runner::close_run(&r.bot, &run, (RunOutcome::StallGaveUp, "No progress for 5 minutes.".into()), false);
    assert!(r.bot.options.holds().is_empty());
    let state = r.ok("state", json!({"sections": ["bot"]}));
    let end = &state["bot"]["end_reason"];
    assert_eq!((&end["outcome"], &end["name"]), (&json!("stall_gave_up"), &json!("farm.gbot")));
    assert_eq!(end["reason"], "No progress for 5 minutes.");
    for path in ["/bot/end_reason/name", "/bot/end_reason/reason"] {
        assert!(state["untrusted_paths"].as_array().unwrap().contains(&json!(path)), "{path}");
    }
}

#[test]
fn state_says_which_options_the_loaded_bot_applies() {
    let r = rig();
    assert!(r.ok("state", json!({"sections": ["bot"]}))["bot"]["will_apply"].is_null());
    r.bot.load_gbot_str("farm.gbot", r#"{"LagKiller": true, "WalkSpeedEnabled": true, "WalkSpeed": 18}"#).unwrap();
    let state = r.ok("state", json!({"sections": ["bot"]}));
    let will = &state["bot"]["will_apply"];
    assert_eq!((&will["lag_killer"], &will["walk_speed"], &will["hide_players"]), (&json!(true), &json!(18), &json!(false)));
    assert!(will.get("fps").is_none());
}

#[test]
fn performance_reads_and_measurements_are_capped() {
    let r = rig();
    r.app.log.push(Instant::now(), Sample { secs: 1.0, pictures: 60, ..Sample::default() });
    assert_eq!(r.ok("perf.read", json!({}))["drawn_fps"], 60.0);
    assert_eq!(r.ok("perf.measure", json!({"seconds": 1}))["pictures"], 0);
    for (op, seconds) in [("perf.read", 0), ("perf.read", 121), ("perf.measure", 0), ("perf.measure", 61)] {
        assert_eq!(r.err(op, json!({"seconds": seconds})), ErrorCode::BadRequest, "{op} {seconds}");
    }
}

#[test]
fn the_new_commands_are_for_agents_only() {
    let r = rig();
    let helper = session(Role::Script, Caps::helper_default());
    for (op, params) in [
        ("perf.read", json!({})),
        ("perf.measure", json!({"seconds": 1})),
        ("perf.settings.get", json!({})),
        ("perf.settings.hold", json!({"fps_cap": 30})),
        ("options.hold", json!({"lag_killer": false})),
        ("options.release", json!({})),
        ("window.show", json!({})),
        ("ui.open", json!({"panel": "scripts"})),
    ] {
        assert_eq!(run(&r.host, &helper, op, params.clone()).unwrap_err().code, ErrorCode::Forbidden, "{op}");
        r.ok(op, params);
    }
    assert_eq!(*r.app.panels.lock(), ["scripts"]);
}

#[test]
fn a_second_hold_waits_until_a_cancelled_one_is_taken_back() {
    let r = rig();
    let flag = Arc::new(AtomicBool::new(true));
    let second = Arc::new(Mutex::new(None));
    let (host, agent, cancel, slot) = (r.host.clone(), r.agent.clone(), flag.clone(), second.clone());
    *r.app.during_hold.lock() = Some(Box::new(move || {
        let other = std::thread::spawn(move || run(&host, &agent, "options.hold", json!({"fps": 30})).map(|_| ()));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!other.is_finished(), "the second hold ran inside the first");
        cancel.store(false, Ordering::Release);
        *slot.lock() = Some(other);
    }));
    let params = json!({"fps_cap": 20});
    let call = Call {
        spec: catalogue::find("perf.settings.hold").unwrap(),
        params: &params,
        tab: Some(1),
        run: &flag,
        timeout: Duration::from_secs(5),
    };
    assert_eq!(exec::run_command(&r.host, &r.agent, &call).unwrap_err().code, ErrorCode::Cancelled);
    second.lock().take().unwrap().join().unwrap().unwrap();
    assert_eq!(r.bot.options.get().fps, 30);
}

#[test]
fn an_agent_cannot_turn_provoke_on() {
    let r = rig();
    for op in ["options.set", "options.hold"] {
        // Nothing of a refused request is applied.
        assert_eq!(r.err(op, json!({"provoke_monsters": true, "hide_players": true})), ErrorCode::Forbidden, "{op}");
        assert!(!r.bot.options.get().provoke_monsters && !r.bot.options.get().hide_players, "{op}");
        assert!(r.bot.options.holds().is_empty(), "{op}");
    }
    // The owner can, and an agent can turn it off.
    let mut o = r.bot.options.get();
    o.provoke_monsters = true;
    r.bot.apply_owner_options(o);
    assert!(r.bot.options.get().provoke_monsters);
    r.ok("options.hold", json!({"provoke_monsters": false}));
    assert!(!r.bot.options.get().provoke_monsters);
    r.ok("options.release", json!({}));
    assert!(r.bot.options.get().provoke_monsters, "the owner's own setting is back");
    r.ok("options.set", json!({"provoke_monsters": false}));
    assert!(!r.bot.options.get().provoke_monsters);
    // A C# script the owner approved runs as a helper, not as an agent.
    let helper = Session { id: 2, ..session(Role::Script, Caps::helper_default()) };
    run(&r.host, &helper, "options.set", json!({"provoke_monsters": true})).unwrap();
    assert!(r.bot.options.get().provoke_monsters);
}

#[test]
fn an_agent_cannot_provoke_with_a_direct_game_call() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    host.set_risky_for_agents(true);
    let provoked = || fake.calls.lock().iter().filter(|(n, ..)| n == "aggroMonsters").count();
    let call = json!({"fn": "aggroMonsters"});
    // As agents are today, and one that could use `flash.call` at all.
    for caps in [Caps::agent_default(), Caps::agent_default().with(Cap::Script)] {
        let err = run(&host, &session(Role::Agent, caps), "flash.call", call.clone()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Forbidden, "{err}");
    }
    assert_eq!(provoked(), 0);
    let scripted = session(Role::Agent, Caps::agent_default().with(Cap::Script));
    run(&host, &scripted, "flash.call", json!({"fn": "cancelTarget"})).unwrap();
    // A script the owner approved still can.
    let helper = Session { id: 2, ..session(Role::Script, Caps::helper_default()) };
    run(&host, &helper, "flash.call", call).unwrap();
    assert_eq!(provoked(), 1);
}

#[test]
fn an_agent_cannot_provoke_with_a_raw_message() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    host.set_risky_for_agents(true);
    let agent = session(Role::Agent, Caps::agent_default());
    let send = |s: &Session, packet: &str| run(&host, s, "packet.send", json!({"packet": packet}));
    let refused_as_provoke = |r: Result<Value, ControlError>| {
        r.is_err_and(|e| e.code == ErrorCode::Forbidden && e.to_string().contains("aggroMon"))
    };
    let provoke = "%xt%zm%aggroMon%1%2%3%";
    for packet in [
        provoke,
        "%xt%zm%AGGROMON%1%2%\0",
        r#"{"t":"xt","b":{"r":1,"o":{"cmd":"aggroMon","params":["2"]}}}"#,
        r#"{"t":"xt","b":{"r":1,"o":{"cmd":"\u0061ggroMon","params":["2"]}}}"#,
    ] {
        assert!(refused_as_provoke(send(&agent, packet)), "{packet}");
    }
    // Other raw messages are not refused as this, and an approved script's provoke is not either.
    assert!(!refused_as_provoke(send(&agent, "%xt%zm%moveToCell%1%Enter%Spawn%")));
    let helper = Session { id: 2, ..session(Role::Script, Caps::helper_default().with(Cap::PacketSend)) };
    assert!(!refused_as_provoke(send(&helper, provoke)));
}

#[test]
fn an_agent_loading_a_bot_does_not_turn_provoke_on() {
    let r = rig();
    let path = scratch_dir().join("provoker.gbot");
    std::fs::write(&path, r#"{"ProvokeMonsters": true, "HidePlayers": true}"#).unwrap();
    let load = json!({"path": path.to_string_lossy()});

    let out = r.ok("bot.load", load.clone());
    assert_eq!(out["provoke_monsters_left_off"], true, "{out}");
    assert!(!r.bot.options.get().provoke_monsters && !r.bot.options.own().provoke_monsters);
    assert!(!r.bot.runner.config().provoke_monsters);
    assert!(r.bot.options.get().hide_players, "the file's other options apply");

    // While the owner has it off under an agent's own hold, ending the hold does not turn it on.
    r.ok("options.hold", json!({"provoke_monsters": false}));
    r.ok("bot.load", load.clone());
    r.ok("options.release", json!({}));
    assert!(!r.bot.options.get().provoke_monsters);

    // On by the owner's choice, it stays on; and the owner's own load turns it on.
    r.bot.change_options(|o| o.provoke_monsters = true);
    let out = r.ok("bot.load", load);
    assert!(out.get("provoke_monsters_left_off").is_none(), "{out}");
    assert!(r.bot.options.get().provoke_monsters);
    r.bot.change_options(|o| o.provoke_monsters = false);
    r.bot.load_gbot_str("provoker.gbot", &std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(r.bot.options.get().provoke_monsters);
}

#[test]
fn infinite_range_can_be_held_on_and_a_release_turns_it_off() {
    let r = rig();
    r.ok("options.hold", json!({"infinite_range": true}));
    assert!(r.bot.options.get().infinite_range);
    r.ok("options.release", json!({}));
    assert!(!r.bot.options.get().infinite_range);
}

#[test]
fn a_relogin_pause_beats_a_held_visual_in_a_direct_call() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    bot.options.hold(1, &[(OptionField::LagKiller, 1)]).unwrap();
    let pause = bot.options.pause_visuals();
    assert_eq!(bot.options.held_for_call(OptionField::LagKiller, 0), Some(0));
    drop(pause);
    assert_eq!(bot.options.held_for_call(OptionField::LagKiller, 0), Some(1));
}
