//! A script that a running script loads: it has rights of its own, never more than its caller
//! still has, and the caller gets its own back. Fake host only.

use std::sync::atomic::AtomicUsize;

use super::*;
use crate::control::permit::{self, Denied, Permit, Right, Rights};
use crate::engine::run_record::RunOrigin;
use crate::script_library::{gate::Provenance, risk, state::ScriptsState};

const T: &str = "Grimoire.Botting.Commands";

struct Family {
    bot: Arc<Bot>,
    /// The approval key of the script that was started.
    key: String,
}

/// A logged-in tab with a script the owner approved, trading included, that does `first`, loads
/// a second script which runs `child`, and then waits a minute.
fn family(first: &str, child: &str) -> Family {
    static COPY: AtomicUsize = AtomicUsize::new(0);
    let copy = COPY.fetch_add(1, Ordering::Relaxed);
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let dir = scratch_dir();
    let state_path = dir.join("scripts-state.json");
    bot.set_scripts_state_path(Some(state_path.clone()));
    let head = r#""$type":"Grimoire.Botting.Configuration, Grimoire""#;
    let raw_child = format!(r#"{{{head},"Author":"child {copy}","AutoRelogin":true,"Commands":{{"$values":[{child}]}}}}"#);
    std::fs::write(dir.join("child.gbot"), raw_child).unwrap();
    let raw = format!(
        r#"{{{head},"Author":"caller {copy}","BotDelay":50,"BankOnStop":true,"Items":{{"$values":["Fang"]}},"Commands":{{"$values":[{first},
            {{"$type":"{T}.Misc.CmdLoadBot, Grimoire","BotFileName":"child.gbot","BotFilePath":"child.gbot","PassDropList":false,"PassSkillPreset":false}},
            {{"$type":"{T}.Misc.CmdLog, Grimoire","Text":"caller is back","Debug":false}},
            {}]}}}}"#,
        wait(60000)
    );
    let path = dir.join("caller.gbot");
    std::fs::write(&path, &raw).unwrap();
    let mut state = ScriptsState::new_empty();
    let key = risk::analyze_gbot_from(&raw, &path).approval_key;
    state.approve(&key);
    state.grant_trade(&key);
    state.save(&state_path).unwrap();
    bot.load_gbot_file(&path).unwrap();
    Family { bot, key }
}

fn wait(ms: u32) -> String {
    format!(r#"{{"$type":"{T}.Misc.CmdDelay, Grimoire","Delay":{ms}}}"#)
}

/// A child that waits, then goes back to its caller.
fn wait_and_return(ms: u32) -> String {
    format!(r#"{},{{"$type":"{T}.Misc.CmdReturn, Grimoire"}}"#, wait(ms))
}

impl Family {
    fn start(&self) -> Arc<Permit> {
        self.bot.try_start_bot_from(RunOrigin::Owner).unwrap();
        self.permit()
    }

    fn permit(&self) -> Arc<Permit> {
        self.bot.runner.run_grant().and_then(|g| g.permit().cloned()).expect("a run has a permit")
    }

    fn until(&self, what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < end, "waited too long for {what}: {}", self.log());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The permit of the loaded script, once it runs.
    fn child(&self, caller: &Arc<Permit>) -> Arc<Permit> {
        self.until("the child", || self.bot.runner.run_grant().is_some_and(|g| !Arc::ptr_eq(g.permit().unwrap(), caller)));
        self.permit()
    }

    fn log(&self) -> String {
        self.bot.logs.script_snapshot().lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n")
    }

    fn stop(&self) {
        self.bot.runner.stop();
        self.until("the stop", || !self.bot.runner.is_running());
    }
}

#[test]
fn a_loaded_script_has_rights_of_its_own_that_end_when_it_returns() {
    let f = family(&wait(10), &wait_and_return(300));
    let caller = f.start();
    let child = f.child(&caller);
    assert_eq!(child.ask(Right::Trade, "hero"), Ok(()));
    assert_eq!(child.run_id(), caller.run_id(), "one run, one id");
    f.until("the return", || f.log().contains("caller is back"));
    assert_eq!(child.ask(Right::Trade, "hero"), Err(Denied::Ended));
    assert!(Arc::ptr_eq(&f.permit(), &caller), "the caller goes on with its own rights");
    assert_eq!(caller.ask(Right::Trade, "hero"), Ok(()));
    f.stop();
}

#[test]
fn a_right_taken_from_the_caller_is_not_given_to_a_script_it_loads() {
    let f = family(&wait(300), &wait(60000));
    let caller = f.start();
    permit::take_back_script(&f.key, Rights::of(&[Right::Bank]));
    let child = f.child(&caller);
    assert!(child.ask(Right::Bank, "hero").is_err());
    assert_eq!(child.ask(Right::Trade, "hero"), Ok(()), "only that right is gone");
    f.stop();
}

#[test]
fn a_right_taken_back_during_a_loaded_script_stays_gone_for_its_caller() {
    let f = family(&wait(10), &wait_and_return(300));
    let caller = f.start();
    let child = f.child(&caller);
    permit::take_back_script(&f.key, Rights::of(&[Right::Trade]));
    assert!(child.ask(Right::Trade, "hero").is_err(), "the running child kept it");
    f.until("the return", || f.log().contains("caller is back"));
    assert!(f.permit().ask(Right::Trade, "hero").is_err(), "the caller got it back");
    f.stop();
}

#[test]
fn a_stop_inside_a_loaded_script_puts_the_started_script_back() {
    let f = family(&wait(10), &wait(60000));
    let caller = f.start();
    let child = f.child(&caller);
    assert_eq!(f.bot.runner.loaded_name(), "child.gbot");
    f.stop();
    f.until("the rights to end", || child.is_over() && caller.is_over());
    assert_eq!(f.bot.runner.loaded_name(), "caller.gbot");
    let config = f.bot.runner.config();
    assert_eq!((config.items, config.bank_on_stop), (vec!["Fang".to_string()], true));
    assert!(matches!(f.bot.runner.provenance(), Provenance::Gbot { .. }));
    f.until("the grant to go", || f.bot.runner.run_grant().is_none());
}

#[test]
fn a_loaded_script_waits_until_the_character_is_known() {
    let about = format!(r#"{{"$type":"{T}.Misc.CmdLog, Grimoire","Text":"about to load","Debug":false}}"#);
    let f = family(&format!("{about},{}", wait(300)), &wait(60000));
    let caller = f.start();
    f.until("the first step", || f.log().contains("about to load"));
    let known = f.bot.player_snapshot();
    f.bot.state.update_player(PlayerSnapshot { username: String::new(), ..known.clone() });
    std::thread::sleep(Duration::from_millis(900));
    assert!(Arc::ptr_eq(&f.permit(), &caller), "a script was loaded for nobody");
    assert!(!f.log().contains("not part of what you approved"), "{}", f.log());
    f.bot.state.update_player(known);
    assert_eq!(f.child(&caller).ask(Right::Trade, "hero"), Ok(()));
    f.stop();
}

#[test]
fn the_bank_right_is_asked_again_when_a_run_ends() {
    let f = family(&wait(60000), &wait(10));
    f.start();
    permit::take_back_script(&f.key, Rights::of(&[Right::Bank]));
    f.stop();
    f.until("the refusal", || f.log().contains("Did not put the listed items in the bank"));
}

#[test]
fn clearing_the_steps_does_not_make_imported_bank_settings_the_owners() {
    let f = family(&wait(10), &wait(10));
    let mut config = f.bot.runner.config();
    config.commands.clear();
    f.bot.runner.update_config(config.clone());
    assert!(matches!(f.bot.runner.provenance(), Provenance::Gbot { .. }), "the bank list came from the script");
    config.items.clear();
    f.bot.runner.update_config(config);
    assert!(matches!(f.bot.runner.provenance(), Provenance::Owner), "nothing of the script is left");
}
