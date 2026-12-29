//! `session.relogin` against a made-up game. Waits run at a thousandth of their length.

use super::*;
use crate::control::caps::{Cap, Caps, Role};
use crate::control::catalogue;
use crate::control::exec::{self, Call, ControlHost, Session};
use crate::control::permit::{self, SwitchId};
use crate::control::registry::TabRegistry;
use crate::engine::relogin::TRIES;
use crate::game::state::PlayerSnapshot;
use crate::host::{BotError, FlashArg, FlashHost};
use crate::privacy::{rig, world, ELSEWHERE};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, Weak};

const HERO: &str = "Hero";
/// Stands for the game's own words, which can hold an account name.
const WORDS: &str = "secret-words";

type Hook = Box<dyn Fn(&Arc<Bot>, &str) -> Option<String> + Send + Sync>;

/// A game that logs in and out without trouble, unless `hook` answers first.
struct Game {
    hook: Hook,
    calls: Mutex<Vec<String>>,
    /// Who comes in with the next login.
    character: Mutex<String>,
    is_in: AtomicBool,
    /// What `logout` answers once the game has left: "true", or an error code it threw with.
    logout_says: Mutex<&'static str>,
    bot: OnceLock<Weak<Bot>>,
}

impl Game {
    fn enter(&self, bot: &Bot, name: &str, server: &str) {
        self.is_in.store(true, Ordering::SeqCst);
        bot.state.update_player(PlayerSnapshot {
            logged_in: true,
            username: name.into(),
            server: server.into(),
            ..Default::default()
        });
        bot.relogin.see_server(bot);
    }

    fn leave(&self, bot: &Bot) {
        self.is_in.store(false, Ordering::SeqCst);
        bot.state.update_player(PlayerSnapshot::default());
        bot.relogin.see_server(bot);
    }

    fn count(&self, name: &str) -> usize {
        self.calls.lock().iter().filter(|c| *c == name).count()
    }

    fn inside(&self) -> bool {
        self.is_in.load(Ordering::SeqCst)
    }
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        self.calls.lock().push(name.to_string());
        let bot = self.bot.get().and_then(Weak::upgrade).expect("the tab is there");
        if let Some(answer) = (self.hook)(&bot, name) {
            return Ok(answer);
        }
        let answer = match name {
            "logout" => {
                self.leave(&bot);
                *self.logout_says.lock()
            }
            "connectServer" => {
                let Some(FlashArg::String(server)) = args.first() else { panic!("no server") };
                self.enter(&bot, &self.character.lock().clone(), server);
                "connecting"
            }
            "isLoggedIn" if !self.inside() => "false",
            "isTemporarilyKicked" | "isMapLoading" => "false",
            "getGameObject" => "null",
            "loginMessage" => "",
            _ => "true",
        };
        Ok(answer.to_string())
    }
}

/// A tab nobody has played on yet.
fn fresh(hook: impl Fn(&Arc<Bot>, &str) -> Option<String> + Send + Sync + 'static) -> (Arc<Bot>, Arc<Game>) {
    let game = Arc::new(Game {
        hook: Box::new(hook),
        calls: Mutex::default(),
        character: Mutex::new(HERO.into()),
        is_in: AtomicBool::new(false),
        logout_says: Mutex::new("true"),
        bot: OnceLock::new(),
    });
    let bot = Bot::new();
    bot.set_host(game.clone());
    let _ = game.bot.set(Arc::downgrade(&bot));
    (bot, game)
}

/// A tab where Hero plays on Twilly.
fn playing(hook: impl Fn(&Arc<Bot>, &str) -> Option<String> + Send + Sync + 'static) -> (Arc<Bot>, Arc<Game>) {
    let (bot, game) = fresh(hook);
    game.enter(&bot, HERO, "Twilly");
    (bot, game)
}

fn plain(_: &Arc<Bot>, _: &str) -> Option<String> {
    None
}

fn ask_as(bot: &Arc<Bot>, by: IssuedBy, server: Option<&str>, connected: &dyn Fn() -> bool) -> Result<String, ControlError> {
    let result = relog(bot, by, permit::ticket(), server, connected);
    // Nothing that leaves this command names a character or repeats the game's words.
    let said = match &result {
        Ok(server) => server.clone(),
        Err(why) => why.message.clone(),
    };
    for line in bot.logs.script_lines().iter().chain(&bot.logs.debug_lines()).chain([&said]) {
        for secret in [HERO, "Villain", WORDS] {
            assert!(!line.to_lowercase().contains(&secret.to_lowercase()), "{line}");
        }
    }
    result
}

fn ask(bot: &Arc<Bot>) -> Result<String, ControlError> {
    ask_as(bot, IssuedBy::Agent(SwitchId::new()), None, &|| true)
}

/// The refusal, checked to have left the game alone.
fn refusal(bot: &Arc<Bot>, game: &Game) -> ControlError {
    let (before, was_in) = (game.count("logout"), game.inside());
    let why = ask(bot).unwrap_err();
    assert_eq!((game.count("logout"), game.inside()), (before, was_in), "{}", why.message);
    assert_eq!(game.count("relogin"), 0, "{}", why.message);
    assert!(owner_saw(bot, &format!("Not logged in again: {}", why.message)));
    why
}

fn owner_saw(bot: &Bot, text: &str) -> bool {
    bot.logs.script_lines().iter().any(|l| l.contains("[AI Control]") && l.contains(text))
}

#[test]
fn logs_out_and_back_in_on_the_same_server_and_character() {
    let (bot, game) = playing(plain);
    assert_eq!(ask(&bot).unwrap(), "Twilly");
    assert_eq!((game.count("logout"), game.count("relogin")), (1, 1));
    assert!(game.inside());
    assert!(owner_saw(&bot, "asked to log this tab out and back in") && owner_saw(&bot, "Logged in again on `Twilly`"));
    // The tab is free for the next one.
    assert_eq!(ask_as(&bot, IssuedBy::Owner, Some("Artix"), &|| true).unwrap(), "Artix");
}

#[test]
fn works_from_the_login_screen_and_the_server_list() {
    let (bot, game) = playing(plain);
    game.leave(&bot);
    assert_eq!(ask(&bot).unwrap(), "Twilly");
    assert_eq!((game.count("logout"), game.count("relogin")), (0, 1));
}

#[test]
fn refused_without_a_game_or_a_character() {
    let why = relog(&Bot::new(), IssuedBy::Owner, permit::ticket(), None, &|| true).unwrap_err();
    assert_eq!(why.code, ErrorCode::NoGame);
    let (bot, game) = fresh(plain);
    let why = refusal(&bot, &game);
    assert_eq!(why.code, ErrorCode::NotLoggedIn);
    assert!(why.message.contains("Ask the owner to log in"));
}

#[test]
fn refused_while_something_runs_or_logs_in() {
    let (bot, game) = playing(plain);
    bot.maid.set_running_for_test(true);
    assert_eq!(refusal(&bot, &game).message, RUNNING);
    bot.maid.set_running_for_test(false);
    let claim = bot.relogin.claim();
    assert_eq!(refusal(&bot, &game).code, ErrorCode::Busy);
    drop(claim);
    assert!(ask(&bot).is_ok());
}

#[test]
fn refused_after_a_ban_without_the_games_words() {
    let (bot, game) = playing(plain);
    bot.relogin.block(WORDS);
    let why = refusal(&bot, &game);
    assert!(why.message.contains("until the owner does"), "{}", why.message);
}

#[test]
fn a_ban_midway_ends_it_without_the_games_words() {
    let (bot, game) = playing(|bot, name| {
        if name == "connectServer" {
            bot.relogin.block(WORDS);
        }
        None
    });
    let why = ask(&bot).unwrap_err();
    assert!(why.message.contains("The game refused this account"), "{}", why.message);
    assert!(!game.inside());
}

#[test]
fn each_failed_login_counts_and_asking_again_does_not_start_the_count_over() {
    let (bot, game) = playing(|_, name| (name == "connectServer").then(|| "full".into()));
    for n in 1..=TRIES {
        let why = ask(&bot).unwrap_err();
        assert!(why.message.contains("`Twilly` is full"), "{}", why.message);
        assert_eq!(game.count("relogin") as u32, n, "one login each time");
    }
    let outs = game.count("logout");
    let why = ask(&bot).unwrap_err();
    assert!(why.message.contains("Too many logins"), "{}", why.message);
    assert_eq!((game.count("relogin") as u32, game.count("logout")), (TRIES, outs));
}

#[test]
fn without_a_route_the_character_stays_in() {
    let w = world(ELSEWHERE);
    let rig = rig(None, true, None, &w.settings(), |_| {});
    let (bot, game) = playing(plain);
    bot.relogin.stand_in_gate(rig.gate);
    assert_eq!(refusal(&bot, &game).message, NO_ROUTE);
}

#[test]
fn another_character_that_comes_back_is_logged_out() {
    let (bot, game) = playing(plain);
    *game.character.lock() = "Villain".into();
    let why = ask(&bot).unwrap_err();
    assert!(why.message.contains("different character"), "{}", why.message);
    assert!(!game.inside() && !bot.is_logged_in());
    assert_eq!(game.count("logout"), 2);
    // The tab's own character is still the one it logs in as.
    assert_eq!(bot.relogin.last_player().as_deref(), Some(HERO));
    *game.character.lock() = HERO.into();
    assert!(ask(&bot).is_ok());
}

#[test]
fn a_game_that_does_not_log_out_is_said_so_and_no_login_goes_out() {
    let (bot, game) = playing(|_, name| (name == "logout").then(|| "true".into()));
    assert!(ask(&bot).unwrap_err().message.contains("did not log out"));
    assert_eq!(game.count("relogin"), 0);
}

#[test]
fn a_logout_that_cannot_happen_is_said_at_once_with_its_reason_and_no_login_goes_out() {
    for (answer, reason) in [
        ("\"no-game\"", "the game is not loaded"),
        ("no-logout", "the game has no logout to call on this screen"),
    ] {
        let (bot, game) = playing(move |_, name| (name == "logout").then(|| answer.into()));
        let why = ask(&bot).unwrap_err();
        assert_eq!(why.code, ErrorCode::GameError, "{answer}");
        assert_eq!(why.message, format!("Logout failed: {reason}."), "{answer}");
        // Asked once, not tried again, and no login went out.
        assert_eq!((game.count("logout"), game.count("relogin"), game.count("connectServer")), (1, 0, 0), "{answer}");
        assert!(game.inside(), "{answer}");
        assert!(owner_saw(&bot, &format!("Not logged in again: Logout failed: {reason}.")), "{answer}");
    }
}

#[test]
fn a_logout_the_game_threw_on_but_took_still_logs_in_again() {
    for said in ["error:1009", "error"] {
        let (bot, game) = playing(plain);
        *game.logout_says.lock() = said;
        assert_eq!(ask(&bot).unwrap(), "Twilly", "{said}");
        assert_eq!((game.count("logout"), game.count("relogin")), (1, 1), "{said}");
        assert!(game.inside(), "{said}");
    }
}

#[test]
fn a_logout_the_game_threw_on_and_never_took_fails_with_the_error_and_no_login() {
    for (said, reason) in [("error:1009", "the game raised error #1009"), ("error", "the game raised an error")] {
        // The game stays in.
        let (bot, game) = playing(move |_, name| (name == "logout").then(|| said.into()));
        let why = ask(&bot).unwrap_err();
        assert_eq!(why.code, ErrorCode::GameError, "{said}");
        assert_eq!(why.message, format!("Logout failed: {reason}."), "{said}");
        assert_eq!((game.count("relogin"), game.count("connectServer")), (0, 0), "{said}");
        assert!(game.inside(), "{said}");
    }
}

#[test]
fn the_game_words_in_a_logout_answer_never_leave() {
    let (bot, game) = playing(|_, name| (name == "logout").then(|| WORDS.into()));
    // (`ask` checks the words are nowhere in the answer or the owner's log.)
    assert_eq!(ask(&bot).unwrap_err().message, "Logout failed: the game said no.");
    assert_eq!(game.count("relogin"), 0);
}

#[test]
fn an_unclear_logout_answer_waits_for_the_game_as_before() {
    // No answer (an older host movie): the game may still log out, so it is waited on, and only
    // then said not to have.
    let (bot, game) = playing(|_, name| (name == "logout").then(String::new));
    let why = ask(&bot).unwrap_err();
    assert!(why.message.contains("did not log out") && !why.message.contains("Logout failed"), "{}", why.message);
    assert_eq!(game.count("relogin"), 0);
}

#[test]
fn logout_answers_read_as_the_host_means_them() {
    for taken in ["true", "True", "\"True\"", " true ", ""] {
        assert_eq!(read_logout(taken), LogoutAnswer::Taken, "{taken:?}");
    }
    assert_eq!(read_logout("no-game"), LogoutAnswer::Refused("the game is not loaded".into()));
    assert_eq!(read_logout("error:1069"), LogoutAnswer::Threw("the game raised error #1069".into()));
    // Only a short number is repeated; anything else in an error code is not.
    for odd in ["error:", "error:12a", "error:1234567", "error: Hero"] {
        assert_eq!(read_logout(odd), LogoutAnswer::Threw("the game raised an error".into()), "{odd}");
    }
    assert_eq!(read_logout("false"), LogoutAnswer::Threw("the game said no".into()));
}

/// Turns AI Control off, as the switch does, at the game's call named `at`.
fn switched_off_at(at: &'static str) -> (Result<String, ControlError>, Arc<Game>) {
    let switch = SwitchId::new();
    let (bot, game) = playing(move |_, name| {
        if name == at {
            permit::take_back_agents(switch, Rights::of(&[Right::Login]));
        }
        None
    });
    let result = ask_as(&bot, IssuedBy::Agent(switch), None, &|| true);
    assert!(owner_saw(&bot, "Not logged in again: AI Control was turned off"));
    (result, game)
}

#[test]
fn ai_control_off_stops_it_at_every_step() {
    for (at, logins) in [("logout", 0), ("relogin", 1), ("connectServer", 1), ("isMapLoading", 1)] {
        let (result, game) = switched_off_at(at);
        assert_eq!(result.unwrap_err().code, ErrorCode::Stopped, "{at}");
        assert_eq!(game.count("relogin"), logins, "{at}");
        assert!(!game.inside(), "{at}: the login must not stay");
    }
}

#[test]
fn a_switch_turned_off_before_the_start_refuses_it() {
    let (bot, game) = playing(plain);
    let (switch, ticket) = (SwitchId::new(), permit::ticket());
    permit::take_back_agents(switch, Rights::of(&[Right::Login]));
    let why = relog(&bot, IssuedBy::Agent(switch), ticket, None, &|| true).unwrap_err();
    assert_eq!(why.code, ErrorCode::Stopped);
    assert_eq!((game.count("logout"), game.count("relogin")), (0, 0));
}

#[test]
fn a_disconnect_stops_it_midway() {
    static GONE: AtomicBool = AtomicBool::new(false);
    let (bot, game) = playing(|_, name| {
        if name == "connectServer" {
            GONE.store(true, Ordering::SeqCst);
        }
        None
    });
    let by = IssuedBy::Agent(SwitchId::new());
    let why = ask_as(&bot, by, None, &|| !GONE.load(Ordering::SeqCst)).unwrap_err();
    assert_eq!(why.code, ErrorCode::Cancelled);
    assert!(!game.inside());
}

#[test]
fn a_run_the_owner_starts_midway_keeps_the_login() {
    let (bot, game) = playing(|bot, name| {
        if name == "isMapLoading" {
            bot.maid.set_running_for_test(true);
        }
        None
    });
    let why = ask(&bot).unwrap_err();
    assert!(why.message.contains("was started on this tab"), "{}", why.message);
    assert!(game.inside());
    assert_eq!(game.count("logout"), 1);
}

#[test]
fn a_login_that_comes_in_late_is_logged_out_too() {
    // The game says it is still loading, until after the first logout that undoes the login.
    static OUTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let (bot, game) = playing(|bot, name| match name {
        "connectServer" => Some("connecting".into()),
        "logout" => {
            OUTS.fetch_add(1, Ordering::SeqCst);
            None
        }
        "isLoggedIn" if OUTS.load(Ordering::SeqCst) == 2 => {
            // Comes in on the third look after that logout.
            static LOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            if LOOKS.fetch_add(1, Ordering::SeqCst) < 3 {
                return Some("false".into());
            }
            bot.state.update_player(PlayerSnapshot { logged_in: true, username: HERO.into(), ..Default::default() });
            None
        }
        _ => None,
    });
    assert!(ask(&bot).unwrap_err().message.contains("Failed to connect"));
    assert_eq!(game.count("logout"), 3);
    assert!(!bot.is_logged_in());
}

/// The control host with this tab as tab 1.
fn host_with(bot: &Arc<Bot>) -> Arc<ControlHost> {
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, bot);
    // Nothing here writes to it.
    let dir = std::env::temp_dir().join("bqc-relogin-none");
    Arc::new(ControlHost::new(registry, dir.join("library"), dir.join("scripts-state.json")))
}

/// Sends `session.relogin` the way a connection does.
fn send(host: &ControlHost, role: Role, params: Value, open: &AtomicBool) -> Result<Value, ControlError> {
    let session = Session {
        id: 1,
        role,
        caps: Caps::of(&Cap::ALL),
        permit: None,
        default_tab: Some(1),
        client: "test".into(),
    };
    let call = Call {
        spec: catalogue::find("session.relogin").expect("known"),
        params: &params,
        tab: Some(1),
        run: open,
        timeout: Duration::from_secs(5),
    };
    exec::run_command(host, &session, &call)
}

#[test]
fn an_agent_sends_it_and_gets_only_the_server() {
    let (bot, game) = playing(plain);
    let host = host_with(&bot);
    let open = AtomicBool::new(true);
    let answer = send(&host, Role::Agent, json!({"server": "Artix"}), &open).unwrap();
    assert_eq!(answer, json!({"logged_in": true, "server": "Artix", "untrusted_paths": ["/server"]}));
    assert_eq!(game.count("relogin"), 1);
}

#[test]
fn a_command_that_may_not_log_in_never_touches_the_game() {
    let (bot, game) = playing(plain);
    let host = host_with(&bot);
    let (open, closed) = (AtomicBool::new(true), AtomicBool::new(false));
    let ask = |role, params, open: &AtomicBool| send(&host, role, params, open).unwrap_err().code;
    assert_eq!(ask(Role::Script, Value::Null, &open), ErrorCode::Forbidden);
    assert_eq!(ask(Role::Agent, json!({"password": "x"}), &open), ErrorCode::BadRequest);
    assert_eq!(ask(Role::Agent, json!({"username": "x"}), &open), ErrorCode::BadRequest);
    assert_eq!(ask(Role::Agent, json!({"server": "Artix%xt"}), &open), ErrorCode::BadRequest);
    ask(Role::Agent, Value::Null, &closed);
    host.set_agents_on(false);
    assert_eq!(ask(Role::Agent, Value::Null, &open), ErrorCode::Refused);
    assert_eq!((game.count("logout"), game.count("relogin")), (0, 0));
    assert!(game.inside());
}

#[test]
fn ai_control_off_midway_ends_a_sent_command() {
    let shared: Arc<OnceLock<Arc<ControlHost>>> = Arc::default();
    let seen = shared.clone();
    let (bot, game) = playing(move |_, name| {
        if name == "relogin" {
            seen.get().expect("set below").set_agents_on(false);
        }
        None
    });
    let host = host_with(&bot);
    let _ = shared.set(host.clone());
    let why = send(&host, Role::Agent, Value::Null, &AtomicBool::new(true)).unwrap_err();
    assert_eq!(why.code, ErrorCode::Stopped, "{why}");
    assert!(!game.inside());
}
