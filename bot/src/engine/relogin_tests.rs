//! Auto-relogin never edits a server's reported limits: a full server is reported as full and
//! the attempt ends there (the runner's recovery rules decide what is next). Fake game, no sleeps.

use super::*;
use crate::engine::relogin::server_join_refusal;
use crate::host::{BotError, FlashArg, FlashHost};

/// Answers the relogin calls; `connectServer` answers `join`. Every call is recorded.
struct Game {
    join: &'static str,
    calls: Mutex<Vec<(String, String)>>,
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        self.calls.lock().push((name.to_string(), format!("{args:?}")));
        Ok(match name {
            "isTemporarilyKicked" => "false",
            "connectServer" => self.join,
            _ => "true",
        }
        .to_string())
    }
}

/// Loads a script that may log in again, on Twilly.
fn with_relogin(bot: &Bot) -> BotConfig {
    let config = BotConfig { server: "Twilly".into(), auto_relogin: true, ..BotConfig::default() };
    bot.runner.update_config(config.clone());
    config
}

/// What a run its owner started on "Hero" may do, with `rights` on top.
fn owner_run(rights: Rights) -> Arc<RunGrant> {
    crate::script_library::gate::check(&Provenance::Owner, "", std::path::Path::new(""))
        .unwrap()
        .start("relog-test", "hero", IssuedBy::Owner, rights)
        .unwrap()
}

/// One relogin against a game whose server list answers `join`. Only for answers that end the
/// attempt: a joined server goes on to wait for the map, which this test does not do.
fn relogin_once(join: &'static str) -> (Arc<Bot>, Arc<Game>, bool) {
    let game = Arc::new(Game { join, calls: Mutex::new(Vec::new()) });
    let bot = Bot::new();
    bot.set_host(game.clone());
    let config = with_relogin(&bot);
    let running = Arc::new(AtomicBool::new(true));
    let run = owner_run(Rights::of(&[Right::Login]));
    let joined = log_in_again(&bot, &config, &running, run.permit().unwrap(), &None) == relogin::Login::Back;
    (bot, game, joined)
}

#[test]
fn a_full_server_is_reported_full_and_not_joined() {
    let (bot, game, joined) = relogin_once("full");
    assert!(!joined, "a full server counts as a failed relogin");
    let calls = game.calls.lock().clone();
    let names: Vec<&str> = calls.iter().map(|(n, _)| n.as_str()).collect();
    assert!(names.contains(&"relogin") && names.contains(&"connectServer"), "{names:?}");
    // Nothing was written to the game, and it did not wait to be logged in.
    assert!(!names.iter().any(|n| matches!(*n, "setGameObject" | "callGameFunction" | "callGameFunction0")), "{names:?}");
    assert!(!names.contains(&"isLoggedIn"), "{names:?}");
    let logged = bot.logs.debug_lines().join("\n");
    assert!(logged.contains("Server `Twilly` is full, so it was not joined"), "{logged}");
}

#[test]
fn an_offline_or_missing_server_is_not_joined_either() {
    for (answer, says) in [("offline", "is offline"), ("missing", "is not in the server list"), ("", "is not in the server list")] {
        let (bot, _, joined) = relogin_once(answer);
        assert!(!joined, "{answer}");
        let logged = bot.logs.debug_lines().join("\n");
        assert!(logged.contains(says), "{answer}: {logged}");
    }
    assert_eq!(server_join_refusal("connecting", "Twilly"), None);
    assert_eq!(server_join_refusal("\"connecting\"", "Twilly"), None);
}

#[test]
fn a_server_name_is_shown_plain_and_short() {
    let long = format!("Twi\nlly{}", "x".repeat(200));
    let why = server_join_refusal("full", &long).unwrap();
    assert!(!why.contains('\n') && why.len() < 120, "{why}");
}

/// A game that lets nobody past the map loading; the function sees every call.
struct Hooked<F>(std::sync::Weak<Bot>, Arc<AtomicBool>, F);
impl<F: Fn(&Bot, &AtomicBool, &str) + Send + Sync> FlashHost for Hooked<F> {
    fn call(&self, name: &str, _: &[FlashArg]) -> Result<String, BotError> {
        if let Some(bot) = self.0.upgrade() {
            (self.2)(&bot, &self.1, name);
        }
        Ok(match name {
            "isTemporarilyKicked" => "false",
            "connectServer" => "connecting",
            _ => "true",
        }
        .to_string())
    }
}

/// A game whose host answers `logout` with `answer` (a host code), taking the player out when
/// `leaves`. Every call is kept, and the first `relogin` ends the recovery (its run stops).
struct LogoutGame {
    bot: std::sync::Weak<Bot>,
    running: Arc<AtomicBool>,
    answer: &'static str,
    leaves: bool,
    calls: Mutex<Vec<String>>,
}

impl FlashHost for LogoutGame {
    fn call(&self, name: &str, _: &[FlashArg]) -> Result<String, BotError> {
        self.calls.lock().push(name.to_string());
        let bot = self.bot.upgrade();
        match name {
            "logout" => {
                if self.leaves && let Some(bot) = &bot {
                    bot.state.update_player(crate::state::PlayerSnapshot::default());
                }
                return Ok(self.answer.to_string());
            }
            "relogin" => self.running.store(false, Ordering::Release),
            _ => {}
        }
        Ok(match name {
            "isTemporarilyKicked" => "false",
            "connectServer" => "connecting",
            _ => "true",
        }
        .to_string())
    }
}

/// One recovery relog on "Hero" (`logged_in` or not) against a host answering `logout` with
/// `answer`: what it ended with, the calls made and the script log.
fn recover_after_logout(logged_in: bool, answer: &'static str, leaves: bool) -> (Relog, Vec<String>, Vec<String>) {
    let bot = Bot::new();
    let running = Arc::new(AtomicBool::new(true));
    let game = Arc::new(LogoutGame { bot: Arc::downgrade(&bot), running: running.clone(), answer, leaves, calls: Mutex::new(Vec::new()) });
    bot.set_host(game.clone());
    if logged_in {
        bot.state.update_player(crate::state::PlayerSnapshot { logged_in: true, username: "Hero".into(), ..Default::default() });
    }
    with_relogin(&bot);
    // Virtual time: waiting the 10 s for a game that stays in takes no real time.
    let domain = Arc::new(crate::clock::virtual_time::Domain::default());
    let ended = domain.run(|| recover_by_relog(&bot, &running, &owner_run(Rights::of(&[Right::Login]))));
    let calls = game.calls.lock().clone();
    (ended, calls, bot.logs.script_lines())
}

/// Nothing to log out from while nobody is in (the movie reloads): recovery logs back in.
#[test]
fn a_refused_logout_while_out_goes_on_to_log_back_in() {
    let (ended, calls, log) = recover_after_logout(false, "no-game", false);
    assert!(matches!(ended, Relog::Ended), "recovery gave up: {}", match ended { Relog::Failed(_, why) => why, _ => String::new() });
    assert!(calls.iter().any(|c| c == "relogin"), "{calls:?}");
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].contains("logged out already") && log[0].contains("the game is not loaded"), "{log:?}");
}

/// A refusal while the character is in ends recovery at once, said once: by the Stopped line
/// the run writes from the reason, not by recovery as well.
#[test]
fn a_refused_logout_while_in_ends_recovery_and_is_said_once() {
    let (ended, calls, log) = recover_after_logout(true, "no-game", false);
    let Relog::Failed(RunOutcome::StallGaveUp, why) = ended else { panic!("recovery did not give up") };
    assert!(why.contains("the game is not loaded"), "{why}");
    assert!(!calls.iter().any(|c| c == "relogin"), "{calls:?}");
    assert!(log.is_empty(), "the reason is said by the Stopped line only: {log:?}");
}

/// The game threw but left: one line, written once it is known the game left.
#[test]
fn a_logout_that_threw_but_left_is_said_once_as_logged_out() {
    let (ended, calls, log) = recover_after_logout(true, "error:1234", true);
    assert!(matches!(ended, Relog::Ended));
    assert!(calls.iter().any(|c| c == "relogin"), "{calls:?}");
    assert_eq!(log.len(), 1, "{log:?}");
    assert!(log[0].ends_with("Recovery logged out, though the game raised error #1234."), "{log:?}");
}

/// The game threw and stayed in: the reason is in the Stopped line only.
#[test]
fn a_logout_that_threw_and_stayed_in_is_said_once() {
    let (ended, _, log) = recover_after_logout(true, "error:1234", false);
    let Relog::Failed(RunOutcome::StallGaveUp, why) = ended else { panic!("recovery did not give up") };
    assert!(why.contains("error #1234"), "{why}");
    assert!(log.is_empty(), "{log:?}");
}

/// Runs one relogin with the three visual options on; `during` sees every game call.
fn relogin_with_visuals(during: impl Fn(&Bot, &AtomicBool, &str) + Send + Sync + 'static) -> Arc<Bot> {
    let bot = Bot::new();
    bot.options.update(|o| {
        o.lag_killer = true;
        o.hide_players = true;
        o.disable_animations = true;
    });
    let running = Arc::new(AtomicBool::new(true));
    bot.set_host(Arc::new(Hooked(Arc::downgrade(&bot), running.clone(), during)));
    let config = with_relogin(&bot);
    let run = owner_run(Rights::of(&[Right::Login]));
    assert_ne!(log_in_again(&bot, &config, &running, run.permit().unwrap(), &None), relogin::Login::Back);
    bot
}

/// The login itself asks the run's own permit, so a run that ended sends none.
#[test]
fn a_login_is_not_sent_for_a_run_that_is_over() {
    let game = Arc::new(Game { join: "full", calls: Mutex::new(Vec::new()) });
    let bot = Bot::new();
    bot.set_host(game.clone());
    let config = with_relogin(&bot);
    let run = owner_run(Rights::of(&[Right::Login]));
    end_permit(&run);
    let login = log_in_again(&bot, &config, &AtomicBool::new(true), run.permit().unwrap(), &None);
    assert_eq!(login, relogin::Login::Failed(Denied::Ended.to_string()));
    assert!(!game.calls.lock().iter().any(|(name, _)| name == "relogin" || name == "connectServer"));
}

#[test]
fn a_relogin_stopped_at_any_step_puts_the_visual_options_back() {
    // (Calls from the option worker are not steps of the relogin, and none stops it.)
    for step in ["isTemporarilyKicked", "relogin", "areServersLoaded", "connectServer", "isMapLoading"] {
        let bot = relogin_with_visuals(move |bot, running, name| {
            if name == step {
                let o = bot.options.get();
                assert!(!o.lag_killer && !o.hide_players && !o.disable_animations, "{name}");
                running.store(false, Ordering::Release);
            }
        });
        let o = bot.options.get();
        assert!(o.lag_killer && o.hide_players && o.disable_animations, "stopped at {step}");
    }
}

#[test]
fn a_change_made_during_a_relogin_is_kept() {
    let bot = relogin_with_visuals(|bot, running, name| {
        if name == "connectServer" {
            bot.options.update(|o| o.hide_players = false);
            let mut o = bot.options.get();
            o.fps = 15;
            bot.apply_live_options(o);
            running.store(false, Ordering::Release);
        }
    });
    let o = bot.options.get();
    assert!(o.lag_killer && !o.hide_players && o.disable_animations);
    assert_eq!(o.fps, 15);
    assert!(bot.runner.config().lag_killer, "a pause is not written into the loaded bot");
}

/// A pause that cuts a recovery login short uses up one of its three tries.
#[test]
fn pauses_cannot_send_recovery_logins_without_limit() {
    let bot = Bot::new();
    let running = Arc::new(AtomicBool::new(true));
    let logins = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let sent = logins.clone();
    bot.set_host(Arc::new(Hooked(Arc::downgrade(&bot), running.clone(), move |bot: &Bot, _: &AtomicBool, name: &str| {
        match name {
            "relogin" => {
                sent.fetch_add(1, Ordering::AcqRel);
            }
            "areServersLoaded" => bot.runner.paused.store(true, Ordering::Release),
            _ => {}
        }
    })));
    with_relogin(&bot);
    // The owner goes on each time, and presses Stop if it never ends.
    let (paused, stop, start) = (bot.runner.paused.clone(), running.clone(), std::time::Instant::now());
    let owner = std::thread::spawn(move || {
        while stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(50));
            paused.store(false, Ordering::Release);
            if start.elapsed() > Duration::from_secs(20) {
                stop.store(false, Ordering::Release);
            }
        }
    });
    let owner_may = owner_run(Rights::of(&[Right::Login]));
    let ended = recover_by_relog(&bot, &running, &owner_may);
    running.store(false, Ordering::Release);
    owner.join().unwrap();
    assert!(matches!(ended, Relog::Failed(RunOutcome::LoginFailed, _)));
    assert_eq!(logins.load(Ordering::Acquire), RELOG_TRIES);
}

/// Recovery asks for the route before it logs out: a refused one leaves the character in the game.
#[test]
fn a_recovery_with_a_refused_route_sends_no_logout_and_no_login() {
    use crate::privacy::{rig, world, ELSEWHERE};
    // A proxy is required and none is set: only a restart fixes that.
    let world = world(ELSEWHERE);
    let rig = rig(None, true, None, &world.settings(), |_| {});
    let bot = Bot::new();
    let running = Arc::new(AtomicBool::new(true));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let log = sent.clone();
    bot.set_host(Arc::new(Hooked(Arc::downgrade(&bot), running.clone(), move |_: &Bot, _: &AtomicBool, name: &str| {
        log.lock().push(name.to_string());
    })));
    bot.relogin.stand_in_gate(rig.gate);
    with_relogin(&bot);
    let ended = recover_by_relog(&bot, &running, &owner_run(Rights::of(&[Right::Login])));
    let Relog::Failed(RunOutcome::LoginFailed, why) = ended else { panic!("the run did not end as a failed login") };
    assert!(why.contains("A proxy is required"), "{why}");
    let sent = sent.lock();
    assert!(!sent.iter().any(|n| ["logout", "relogin", "connectServer"].contains(&n.as_str())), "{sent:?}");
}

/// A name that is not in the list is refused, never replaced by the server joined last. Checked on
/// the AS3 source, like the test below.
#[test]
fn the_host_swf_joins_no_other_server_than_the_one_named() {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../host/as3/grimoire/game/AutoRelogin.as");
    let text = std::fs::read_to_string(source).unwrap();
    let connect = text.split("function Connect(").nth(1).unwrap().split("function ServerState(").next().unwrap();
    assert!(connect.contains("return \"missing\""));
    assert!(!connect.contains("= Root.Game.objServerInfo"), "Connect falls back to the last server");
}

/// The host SWF's relogin code reads the server list and never writes a field of it (the old
/// code set `iMax = 5000` to join a full server). Checked on the AS3 source the host SWF is
/// built from, so the line cannot come back.
#[test]
fn the_host_swf_never_writes_a_server_list_field() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../host/as3");
    let fields = ["iMax", "iCount", "bOnline", "iChat", "bUpg", "iLevel", "sIP", "iPort", "SERVER_"];
    let mut offenders = Vec::new();
    let mut stack = vec![root.clone()];
    let mut scanned = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("as") {
                continue;
            }
            scanned += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                // An assignment: `=` that is not part of `==`, `!=`, `<=` or `>=`.
                let Some(at) = code.char_indices().find(|&(i, c)| {
                    c == '='
                        && !code[i + 1..].starts_with('=')
                        && !code[..i].ends_with(['=', '!', '<', '>'])
                }) else {
                    continue;
                };
                let target = &code[..at.0];
                let writes_entry = target.contains("objServerInfo.")
                    || target.contains("serialCmd.servers[")
                    || fields.iter().any(|f| target.trim_end().ends_with(&format!(".{f}")) || target.contains(&format!("[{f}")));
                // The player's own chat setting is the game's, not the server's (`chatF.iChat`).
                if writes_entry && !target.contains("chatF.") {
                    offenders.push(format!("{}:{}: {}", path.strip_prefix(&root).unwrap_or(&path).display(), n + 1, line.trim()));
                }
            }
        }
    }
    assert!(scanned > 5, "the AS3 sources were not found under {}", root.display());
    assert!(offenders.is_empty(), "server list fields written:\n{}", offenders.join("\n"));
}

/// A run and its step are set, and taken, as one: a start and a stop at the same moment never
/// leave a new run without its step, or end the step of the run after.
#[test]
fn a_run_and_its_step_change_hands_together() {
    use crate::script_library::{risk, state::ScriptsState};
    let bot = Bot::new();
    bot.set_host(Arc::new(Game { join: "full", calls: Mutex::new(Vec::new()) }));
    bot.state.update_player(crate::state::PlayerSnapshot {
        logged_in: true,
        alive: true,
        hp: 100,
        max_hp: 100,
        username: "Hero".into(),
        ..Default::default()
    });
    let dir = std::env::temp_dir().join(format!("bq-step-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    bot.set_scripts_state_path(Some(dir.join("state.json")));
    let raw = r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"step handover","Commands":{"$values":[
        {"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":60000}]}}"#;
    bot.load_gbot_str("step.gbot", raw).unwrap();
    let mut state = ScriptsState::new_empty();
    state.approve(&risk::analyze_gbot_text(raw).approval_key);
    state.save(&dir.join("state.json")).unwrap();

    // With the step held here, whoever changes the run has to wait with the run still in hand.
    let held_together = |act: &(dyn Fn(&Arc<Bot>) + Sync), running: bool| {
        std::thread::scope(|s| {
            let step = bot.runner.active_step.lock();
            s.spawn(|| act(&bot));
            let end = Instant::now() + Duration::from_secs(5);
            while bot.runner.is_running() != running && Instant::now() < end {
                std::thread::yield_now();
            }
            let changed = bot.runner.is_running() == running;
            std::thread::sleep(Duration::from_millis(100));
            let held = bot.runner.active_run.try_lock().is_none();
            drop(step);
            changed && held
        })
    };
    let started = held_together(&|bot| bot.try_start_bot().unwrap(), true);
    let stopped = held_together(&|bot| bot.runner.stop(), false);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(started, "a run was there before its step");
    assert!(stopped, "a run was gone before its step");
}
