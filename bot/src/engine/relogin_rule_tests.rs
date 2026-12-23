//! The shared relogin rule against a made-up game. Waits run at a thousandth of their length.

use super::*;
use crate::control::permit::{self, Issue, IssuedBy, Right, Rights};
use crate::engine::run_record::RunOutcome;
use crate::privacy::{proxied, rig, world, Rig, ELSEWHERE, HOME};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

type Answer = Box<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

/// Answers `special` first, then like a game that logs in without trouble.
struct Game {
    special: Answer,
    calls: Mutex<Vec<String>>,
    /// The names `connectServer` was called with.
    joined: Mutex<Vec<String>>,
    /// Who is in the game after `connectServer`; empty when the name never arrives.
    character: Mutex<String>,
    bot: std::sync::OnceLock<std::sync::Weak<Bot>>,
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let arg = match args.first() {
            Some(FlashArg::String(s)) => s.clone(),
            _ => String::new(),
        };
        self.calls.lock().push(name.to_string());
        if name == "connectServer" {
            self.joined.lock().push(arg.clone());
            if let Some(bot) = self.bot.get().and_then(std::sync::Weak::upgrade) {
                bot.state.player.write().username = self.character.lock().clone();
            }
        }
        Ok((self.special)(name, &arg).unwrap_or_else(|| {
            match name {
                "isTemporarilyKicked" | "isMapLoading" => "false",
                "getGameObject" => "null",
                "connectServer" => "connecting",
                "loginMessage" => "",
                _ => "true",
            }
            .to_string()
        }))
    }
}

fn game(special: impl Fn(&str, &str) -> Option<String> + Send + Sync + 'static) -> (Arc<Bot>, Arc<Game>) {
    let game = Arc::new(Game { special: Box::new(special), calls: Mutex::default(), joined: Mutex::default(), character: Mutex::new("Hero".into()), bot: Default::default() });
    let bot = Bot::new();
    bot.set_host(game.clone());
    let _ = game.bot.set(Arc::downgrade(&bot));
    (bot, game)
}

/// The permit of a run started on "Hero".
fn permit_with(rights: Rights) -> Arc<Permit> {
    let ticket = permit::ticket();
    Permit::issue(Issue { ticket, run_id: "test", keys: &[], account: Some("Hero"), by: IssuedBy::Owner, rights })
        .unwrap()
}

fn permit() -> Arc<Permit> {
    permit_with(Rights::of(&[Right::Login]))
}

fn count(game: &Game, name: &str) -> usize {
    game.calls.lock().iter().filter(|c| *c == name).count()
}

fn back(bot: &Arc<Bot>) -> Return {
    bring_back(bot, "Twilly", Duration::ZERO, &|| true, &permit())
}

#[test]
fn the_waits_are_the_agreed_ones() {
    let s = |failed, kicked| wait_after(failed, kicked).as_secs();
    assert_eq!([s(0, false), s(0, true)], [10, 20]);
    assert_eq!([s(1, false), s(2, false), s(3, false), s(4, false)], [10, 13, 16, 19]);
    assert_eq!([s(1, true), s(2, true), s(3, true), s(4, true)], [20; 4], "a kick waits 20 s on any try");
    assert_eq!([1, 2, 3].map(|n| recovery_wait(n, false).as_secs()), [10, 10, 20]);
    assert_eq!([1, 2, 3].map(|n| recovery_wait(n, true).as_secs()), [20; 3]);
    let extras: Vec<u128> = (0..200).map(|_| extra().as_millis()).collect();
    assert!(extras.iter().all(|e| (400..=1000).contains(e)), "{extras:?}");
    assert!(extras.iter().any(|e| *e != extras[0]), "the extra is random");
}

#[test]
fn a_login_that_keeps_failing_ends_after_five_tries_and_says_why() {
    let (bot, game) = game(|name, _| (name == "connectServer").then(|| "full".into()));
    let Return::GaveUp(why) = back(&bot) else { panic!() };
    assert_eq!(count(&game, "relogin"), 5);
    assert!(why.contains("after 5 tries") && why.contains("`Twilly` is full"), "{why}");
    // Whatever asks next in this run shares the count: no sixth login.
    assert!(matches!(back(&bot), Return::GaveUp(_)));
    assert_eq!(count(&game, "relogin"), 5);
    // The owner starts a new run: counted from none.
    bot.relogin.begin_run(&bot);
    assert_eq!(bot.relogin.failed_tries(), 0);
}

/// The waits this thread sat out since the last call, but for the half seconds between polls.
fn waits() -> Vec<u128> {
    WAITED.take().iter().map(Duration::as_millis).filter(|ms| *ms > 500).collect()
}

/// `real` are `whole` seconds, each with its own random extra on top.
fn assert_waits(real: &[u128], whole: &[u128]) {
    assert_eq!(real.len(), whole.len(), "{real:?}");
    for (real, whole) in real.iter().zip(whole) {
        assert!((whole * 1000 + 400..=whole * 1000 + 1000).contains(real), "{real} ms is not {whole} s and an extra");
    }
}

#[test]
fn every_real_wait_has_the_random_extra() {
    waits();
    let (bot, _) = game(|name, _| (name == "connectServer").then(|| "full".into()));
    assert!(matches!(back(&bot), Return::GaveUp(_)));
    assert_waits(&waits(), &[10, 10, 13, 16, 19]);
    for (n, whole) in [(1, 10), (2, 10), (3, 20)] {
        assert!(wait_for_recovery(&bot, n, &|| true));
        assert_waits(&waits(), &[whole]);
    }
}

#[test]
fn a_kick_seen_on_a_later_try_waits_twenty_seconds() {
    waits();
    let (sent, seen) = (AtomicU32::new(0), AtomicU32::new(0));
    // The second login is answered with a kick, which shows for a moment.
    let (bot, _) = game(move |name, _| match name {
        "relogin" => {
            sent.fetch_add(1, Ordering::SeqCst);
            None
        }
        "isTemporarilyKicked" if sent.load(Ordering::SeqCst) == 2 => {
            Some((seen.fetch_add(1, Ordering::SeqCst) == 0).to_string())
        }
        "connectServer" if sent.load(Ordering::SeqCst) < 3 => Some("offline".into()),
        _ => None,
    });
    assert_eq!(back(&bot), Return::Back);
    assert_waits(&waits(), &[10, 10, 20]);

    let shown = AtomicU32::new(0);
    let (bot, _) = game(move |name, _| {
        (name == "isTemporarilyKicked").then(|| (shown.fetch_add(1, Ordering::SeqCst) == 0).to_string())
    });
    assert!(wait_for_recovery(&bot, 2, &|| true));
    assert_waits(&waits(), &[20]);
}

/// The kick shows for a moment, a pause comes, and the wait after it still knows.
#[test]
fn a_kick_seen_before_a_pause_is_remembered_until_a_login_goes_out() {
    let once = || {
        let shown = AtomicU32::new(0);
        game(move |name, _| match name {
            "isTemporarilyKicked" => Some((shown.fetch_add(1, Ordering::SeqCst) == 0).to_string()),
            "connectServer" => Some("offline".into()),
            _ => None,
        })
    };
    // Goes on until the kick was looked for, then says no.
    let paused_after_the_kick = |game: &Arc<Game>| {
        let game = game.clone();
        move || count(&game, "isTemporarilyKicked") == 0
    };
    waits();
    let (bot, seen) = once();
    assert_eq!(bring_back(&bot, "Twilly", Duration::ZERO, &paused_after_the_kick(&seen), &permit()), Return::Stopped);
    assert_eq!(count(&seen, "relogin"), 0);
    assert_waits(&waits(), &[]);
    assert!(matches!(back(&bot), Return::GaveUp(_)));
    // The kick counts for the first login only.
    assert_waits(&waits(), &[20, 10, 13, 16, 19]);

    let (bot, seen) = once();
    assert!(!wait_for_recovery(&bot, 1, &paused_after_the_kick(&seen)));
    waits();
    assert!(wait_for_recovery(&bot, 1, &|| true));
    assert_waits(&waits(), &[20]);
}

#[test]
fn pauses_cannot_send_logins_without_limit() {
    let go = Arc::new(AtomicBool::new(true));
    let pause = go.clone();
    let (bot, game) = game(move |name, _| {
        if name == "areServersLoaded" {
            pause.store(false, Ordering::SeqCst);
        }
        None
    });
    let mut last = Return::Stopped;
    for _ in 0..12 {
        go.store(true, Ordering::SeqCst);
        last = bring_back(&bot, "Twilly", Duration::ZERO, &|| go.load(Ordering::SeqCst), &permit());
    }
    assert_eq!(count(&game, "relogin"), 5);
    assert!(matches!(&last, Return::GaveUp(why) if why.contains("cut short")), "{last:?}");
}

#[test]
fn a_ban_that_comes_up_during_the_wait_stops_the_login() {
    for named in ["bring_back", "log_in"] {
        let shown = AtomicBool::new(false);
        let (bot, game) = game(move |name, _| {
            // The last call before the login itself.
            shown.fetch_or(name == "resetServers", Ordering::SeqCst);
            (name == "loginMessage" && shown.load(Ordering::SeqCst)).then(|| "Made up: this account is banned.".into())
        });
        if named == "log_in" {
            assert_eq!(log_in(&bot, "Twilly", Duration::ZERO, &|| true, &permit(), &None), Login::Stopped);
        } else {
            assert!(matches!(back(&bot), Return::GaveUp(why) if why.contains("banned")));
        }
        assert_eq!(count(&game, "relogin"), 0, "{named}");
        assert!(bot.relogin.blocked().is_some(), "{named}");
    }
}

fn names(player: &str) -> Names {
    let bot = Bot::new();
    bot.state.update_player(crate::state::PlayerSnapshot { username: player.into(), ..Default::default() });
    Relogin::default().names(&bot)
}

#[test]
fn a_ban_is_told_by_whole_words_said_of_the_account() {
    for (player, text) in [
        ("Hero", "This account is banned."),
        // Names that are a part of the word, or the word.
        ("Anne", "This account is banned."),
        ("Ban", "You were BANNED"),
        ("Banned", "This account is banned."),
        ("Banned", "Banned, your account has been banned"),
        ("Banned Bob", "Banned Bob was banned"),
        ("Able", "Your account (Able) has been permanently disabled."),
        ("Hero", "Disabled account"),
        ("Hero", "Your account is disabled for abuse of chat"),
        ("Hero", "Login has been <b>dis\u{200B}abled</b>"),
        ("Hero", "Your account, following a review of repeated violations of our rules, has been disabled."),
        ("Hero", "Disabled, after a long and careful look by the people who run this game, is your account."),
    ] {
        assert!(ban_words(text, &names(player)).is_some(), "{player}: {text}");
    }
    for (player, text) in [
        ("Banned", "Banned, please try again."),
        ("Banned", "Welcome back Banned"),
        ("Banned Bob", "Could not log in Banned Bob"),
        ("Disabled", "Disabled: the account could not be reached"),
        ("Hero", "Chat disabled"),
        ("Hero", "Chat is disabled for this account."),
        ("Hero", "Your account's chat has been disabled."),
        ("Hero", "Could not reach your account. Trading is disabled."),
        ("Hero", "The server is disabled"),
        ("Hero", "On your account, after a review of repeated violations of our rules, chat has been disabled."),
        ("Hero", "Your account is fine. After a review of the many reports we got today, fishing has been disabled."),
        ("Hero", "This account was unbanned"),
        ("Hero", "The word abandoned"),
    ] {
        assert_eq!(ban_words(text, &names(player)), None, "{player}: {text}");
    }
}

#[test]
fn an_answer_with_no_clear_yes_does_not_lift_a_ban() {
    let (bot, _) = game(|_, _| None);
    let answer = |text: &str| format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"loginResponse","sMsg":"{text}"}}}}}}"#);
    from_server(&bot, &answer("Made up: hello"));
    assert!(bot.relogin.blocked().is_none() && !bot.relogin.take_refused(), "nothing is reported");
    from_server(&bot, &answer("Made up: this account is banned."));
    assert!(bot.relogin.blocked().is_some());
    from_server(&bot, &answer("Made up: hello"));
    assert!(bot.relogin.blocked().is_some());
}

#[test]
fn a_login_that_does_not_hold_counts_and_one_that_holds_clears_the_count() {
    let relogin = Relogin::default();
    let start = Instant::now();
    relogin.note_failed("x".into());
    relogin.note_in(start);
    relogin.note_left(start + Duration::from_secs(5));
    assert_eq!(relogin.failed_tries(), 2);
    relogin.note_in(start);
    relogin.note_left(start + HELD);
    assert_eq!(relogin.failed_tries(), 0);
}

#[test]
fn a_login_that_works_goes_on() {
    let (bot, game) = game(|_, _| None);
    assert_eq!(back(&bot), Return::Back);
    assert_eq!(count(&game, "relogin"), 1);
}

#[test]
fn nothing_is_sent_once_stop_is_pressed() {
    for step in ["isTemporarilyKicked", "resetServers", "areServersLoaded", "getGameObject"] {
        let go = Arc::new(AtomicBool::new(true));
        let stop = go.clone();
        let (bot, game) = game(move |name, _| {
            if name == step {
                stop.store(false, Ordering::SeqCst);
            }
            None
        });
        assert_eq!(bring_back(&bot, "Twilly", Duration::ZERO, &|| go.load(Ordering::SeqCst), &permit()), Return::Stopped, "{step}");
        assert_eq!(count(&game, "connectServer"), 0, "{step}");
        if matches!(step, "isTemporarilyKicked" | "resetServers") {
            assert_eq!(count(&game, "relogin"), 0, "{step}");
        }
        let sent = u32::try_from(count(&game, "relogin")).unwrap();
        assert_eq!(bot.relogin.failed_tries(), sent, "only a login that was sent is a try ({step})");
    }
}

#[test]
fn a_long_wait_ends_as_soon_as_stop_is_pressed() {
    let asked = AtomicU32::new(0);
    let start = Instant::now();
    // 30 s even at a thousandth: only `go_on` can end it.
    assert!(!wait_while(&|| asked.fetch_add(1, Ordering::SeqCst) < 2, || Duration::from_secs(30_000)));
    assert!(start.elapsed() < Duration::from_secs(5));
}

/// A server list with `Twilly` at `count` of 100, and the last joined server at 1 of 100.
fn list(name: &str, path: &str, count: &str) -> Option<String> {
    match (name, path) {
        ("getGameObject", "serialCmd.servers") => {
            Some(format!(r#"[{{"sName":"Artix","iCount":1,"iMax":100}},{{"sName":"Twilly","iCount":{count},"iMax":"100"}}]"#))
        }
        ("getGameObject", "objServerInfo") => Some(r#"{"sName":"Yorumi","iCount":95,"iMax":100}"#.into()),
        _ => None,
    }
}

#[test]
fn a_server_within_ten_places_of_full_is_not_joined_and_no_other_is() {
    for (players, joined) in [("89", true), ("90", false), ("\"99\"", false), ("100", false)] {
        let (bot, game) = game(move |name, path| list(name, path, players));
        let got = log_in(&bot, "Twilly", Duration::ZERO, &|| true, &permit(), &None);
        assert_eq!(got == Login::Back, joined, "{players}: {got:?}");
        assert_eq!(count(&game, "connectServer"), usize::from(joined), "{players}");
        if let Login::Failed(why) = got {
            assert!(why.contains("full"), "{why}");
        }
    }
}

#[test]
fn a_named_server_is_the_only_one_joined_and_no_name_means_the_last_one() {
    let not_known = |bot: &Bot| bot.logs.debug_lines().iter().any(|l| l.contains("player count of") && l.contains("not known"));
    // Named and not in the list: refused, and no other is tried.
    let (bot, gone) = game(|name, path| if name == "connectServer" { Some("missing".into()) } else { list(name, path, "1") });
    let got = log_in(&bot, "Gone", Duration::ZERO, &|| true, &permit(), &None);
    assert!(matches!(&got, Login::Failed(why) if why.contains("`Gone` is not in the server list")), "{got:?}");
    assert_eq!(*gone.joined.lock(), ["Gone"]);

    // None named: the last one joined, as the game has it.
    let (bot, last) = game(|name, path| match path {
        "objServerInfo" => Some(r#"{"sName":"Twilly"}"#.into()),
        _ => list(name, path, "1"),
    });
    assert_eq!(log_in(&bot, " ", Duration::ZERO, &|| true, &permit(), &None), Login::Back);
    assert_eq!(*last.joined.lock(), ["Twilly"]);
    assert!(!not_known(&bot));

    // A join that failed left its server in the game's note: the tab was on another one.
    let (bot, last) = game(|name, path| list(name, path, "1"));
    let state = |server: &str| {
        let on = !server.is_empty();
        serde_json::json!({ "loggedIn": on, "username": if on { "Hero" } else { "" }, "server": server }).to_string()
    };
    bot.on_flash_call("playerState", &[state("Artix")]);
    bot.relogin.begin_run(&bot);
    // The owner went to another server during the run, and then the game was lost.
    bot.on_flash_call("playerState", &[state("Twilly")]);
    bot.on_flash_call("playerState", &[state("")]);
    assert_eq!(bring_back(&bot, "", Duration::ZERO, &|| true, &permit()), Return::Back);
    assert_eq!(*last.joined.lock(), ["Twilly"], "not Yorumi, which the game's note names");

    // The game has no note: as this tab saw it. With no list there is no player count to go by.
    let (bot, seen) = game(|_, _| None);
    let on = |server: &str| crate::state::PlayerSnapshot { server: server.into(), ..Default::default() };
    bot.state.update_player(on("Yorumi"));
    bot.relogin.begin_run(&bot);
    bot.state.update_player(on(""));
    assert_eq!(bring_back(&bot, "", Duration::ZERO, &|| true, &permit()), Return::Back);
    assert_eq!(*seen.joined.lock(), ["Yorumi"]);
    assert!(not_known(&bot));

    // There was none.
    let (bot, first) = game(|_, _| None);
    assert_eq!(log_in(&bot, "", Duration::ZERO, &|| true, &permit(), &None), Login::Back);
    assert_eq!(*first.joined.lock(), ["Artix"]);
}

#[test]
fn a_script_that_names_no_server_has_none() {
    use crate::gbot::BotConfig;
    let read = |raw: &str| serde_json::from_str::<BotConfig>(raw).unwrap().server;
    for raw in ["{}", r#"{"Server":null}"#, r#"{"Server":""}"#, r#"{"Server":{"sName":""}}"#, r#"{"Server":{}}"#] {
        assert_eq!(read(raw), "", "{raw}");
    }
    assert_eq!(read(r#"{"Server":{"sName":"Artix"}}"#), "Artix");
    assert_eq!(BotConfig::default().server, "");
}

#[test]
fn the_login_lines_name_nobody() {
    let (bot, _) = game(|_, _| None);
    from_server(&bot, "%xt%loginResponse%-1%true%42%Madeupname%");
    let lines = bot.logs.debug_lines().join("\n");
    assert!(lines.contains("[Login] Connected") && !lines.contains("Madeupname"), "{lines}");
    // The lines of an account launched from the list, by their source: they need a loaded game.
    let source = include_str!("../lib.rs");
    assert!(source.contains("[MultiLaunch] Logging in...") && !source.contains("`{username}`"));
}

#[test]
fn a_ban_on_the_login_screen_ends_it_until_the_owner_logs_in() {
    let shown = AtomicBool::new(false);
    let (bot, game) = game(move |name, _| {
        if name == "relogin" {
            shown.store(true, Ordering::SeqCst);
        }
        match name {
            "areServersLoaded" => Some("false".into()),
            "loginMessage" if shown.load(Ordering::SeqCst) => {
                Some("Loading\nMade up: <b>Your account</b> has been DISABLED, Hero.".into())
            }
            _ => None,
        }
    });
    bot.state.update_player(crate::state::PlayerSnapshot { username: "Hero".into(), ..Default::default() });
    bot.runner.update_config(crate::gbot::BotConfig { auto_relogin: true, auto_relogin_any: true, ..Default::default() });
    bot.relogin.begin_run(&bot);
    // The login screen no longer says who was playing.
    bot.state.update_player(crate::state::PlayerSnapshot::default());

    let Return::GaveUp(why) = back(&bot) else { panic!() };
    assert_eq!(count(&game, "relogin"), 1);
    assert!(why.contains("Made up: Your account has been DISABLED"), "{why}");
    let logs = format!("{why}{}", bot.logs.debug_lines().join("\n"));
    assert!(!logs.contains("Hero"), "the account name is never shown or logged: {logs}");
    assert!(!bot.runner.config().auto_relogin && !bot.runner.config().auto_relogin_any);

    // Not in this run, not in the next one.
    bot.relogin.begin_run(&bot);
    assert!(matches!(back(&bot), Return::GaveUp(_)));
    assert_eq!(log_in(&bot, "Twilly", Duration::ZERO, &|| true, &permit(), &None), Login::Stopped);
    assert_eq!(count(&game, "relogin"), 1);
    // The owner logged in by hand.
    from_server(&bot, "%xt%loginResponse%-1%true%42%Hero%");
    assert_eq!(bot.relogin.blocked(), None);
}

#[test]
fn a_ban_on_the_screen_while_the_map_loads_is_not_a_login() {
    let joined = AtomicBool::new(false);
    let (bot, game) = game(move |name, _| {
        if name == "connectServer" {
            joined.store(true, Ordering::SeqCst);
        }
        match name {
            "isLoggedIn" => Some("false".into()),
            "loginMessage" if joined.load(Ordering::SeqCst) => Some("Made up: this account is banned.".into()),
            _ => None,
        }
    });
    assert_eq!(log_in(&bot, "Twilly", Duration::ZERO, &|| true, &permit(), &None), Login::CutShort);
    assert_eq!(count(&game, "connectServer"), 1);
    let lines = bot.logs.debug_lines().join("\n");
    assert!(!lines.contains("Connected to"), "{lines}");
    assert!(matches!(back(&bot), Return::GaveUp(why) if why.contains("banned")));
    assert_eq!(count(&game, "relogin"), 1);
}

/// A first login: the game has not said who is playing when it refuses.
#[test]
fn the_first_logins_refusal_names_nobody() {
    let login = [FlashArg::from("Madeupname"), FlashArg::from("made-up-pass")];
    let form = [FlashArg::from("mcLogin.ni.text"), FlashArg::from("Madeupname")];
    for (call, args) in [("login", &login), ("setGameObject", &form)] {
        let (bot, _) = game(|_, _| None);
        let _ = bot.flash().unwrap().call_str(call, args);
        from_server(&bot, "%xt%loginResponse%-1%false%-1%Madeupname%Made up: Madeupname, this account is banned.%");
        let why = bot.relogin.blocked().expect("blocked");
        let all = format!("{why}{}{}", bot.logs.debug_lines().join("\n"), bot.logs.script_lines().join("\n"));
        assert!(all.contains("this account is banned"), "{all}");
        assert!(!all.to_lowercase().contains("madeupname") && !all.contains("made-up-pass"), "{call}: {all}");
    }
}

#[test]
fn a_ban_while_entering_the_world_ends_it_too() {
    let (bot, _) = game(|_, _| None);
    // Another refusal, from a player whose name has the word in it, is a failed try and no ban.
    bot.state.update_player(crate::state::PlayerSnapshot { username: "Banned Bob".into(), ..Default::default() });
    from_server(&bot, "%xt%loginResponse%-1%false%-1%Banned Bob%Made up: please try again.%");
    assert_eq!(bot.relogin.blocked(), None);
    assert!(bot.relogin.take_refused());

    from_server(&bot, "%xt%loginResponse%-1%false%-1%Banned Bob%Made up: this account is banned.%");
    let why = bot.relogin.blocked().expect("blocked");
    assert!(why.contains("this account is banned") && !why.contains("Bob"), "{why}");
}

#[test]
fn only_the_apps_own_relogin_reads_the_login_message() {
    let (bot, game) = game(|name, _| (name == "loginMessage").then(|| "Made up: account banned".into()));
    // What plugins, scripts, script helpers and control clients call the game through.
    assert!(bot.flash().unwrap().call_str("loginMessage", &[]).is_err());
    assert_eq!(count(&game, "loginMessage"), 0);
    assert!(crate::control::flash_allow::required_cap("loginMessage").is_none());
    assert!(crate::control::flash_allow::plugin_refusal("loginMessage", &[]).is_some());
    assert!(refused_on_screen(&bot));
}

/// Starts a script that hides players and waits, with auto relogin on, in a game that answers
/// `special`. `then` happens once it runs; answers how the run ended.
fn run(
    special: impl Fn(&str, &str) -> Option<String> + Send + Sync + 'static,
    then: impl FnOnce(&Arc<Bot>),
) -> (Arc<Bot>, Arc<Game>, RunOutcome, String) {
    let (bot, game) = game(special);
    let player = |logged_in| crate::state::PlayerSnapshot {
        logged_in,
        alive: true,
        hp: 100,
        max_hp: 100,
        username: "Hero".into(),
        ..Default::default()
    };
    bot.state.update_player(player(true));
    bot.load_gbot_str("made-up.gbot", r#"{"HidePlayers": true}"#).unwrap();
    let mut config = bot.runner.config();
    config.commands = vec![crate::gbot::BotCommand::Delay { ms: 20 }];
    config.auto_relogin = true;
    bot.runner.update_config(config);
    bot.runner.set_provenance(crate::script_library::gate::Provenance::Owner);
    bot.try_start_bot().expect("starts");
    assert!(bot.options.get().hide_players);
    then(&bot);
    let end = Instant::now() + Duration::from_secs(20);
    while bot.runner.is_running() || bot.runner.runs().last().is_none() {
        assert!(Instant::now() < end, "still going: {:?}", bot.logs.debug_lines());
        std::thread::sleep(Duration::from_millis(5));
    }
    let last = bot.runner.runs().last().expect("a finished run");
    assert!(!bot.options.get().hide_players, "the owner's options are back");
    (bot, game, last.outcome, last.reason)
}

fn lose_the_game(bot: &Arc<Bot>) {
    bot.state.update_player(crate::state::PlayerSnapshot { username: "Hero".into(), ..Default::default() });
}

#[test]
fn a_run_ends_as_a_failed_login_after_five_tries_with_the_options_back() {
    let (_, game, outcome, reason) =
        run(|name, _| (name == "connectServer").then(|| "offline".into()), lose_the_game);
    assert_eq!(count(&game, "relogin"), 5);
    assert_eq!(outcome, RunOutcome::LoginFailed, "{reason}");
    assert!(reason.contains("5 tries") && reason.contains("offline"), "{reason}");
}

#[test]
fn a_run_ends_on_a_ban_with_the_games_words() {
    let (bot, game, outcome, reason) = run(
        |name, _| (name == "loginMessage").then(|| "Made up: this account is banned.".into()),
        lose_the_game,
    );
    assert_eq!(count(&game, "relogin"), 0, "the words were already on the login screen");
    assert_eq!(outcome, RunOutcome::StoppedByRule);
    assert!(reason.contains("this account is banned"), "{reason}");
    assert!(!bot.runner.config().auto_relogin);
}

#[test]
fn the_games_logout_warning_stops_the_run_and_is_shown() {
    let (bot, game, outcome, reason) = run(
        |_, _| None,
        |bot| from_server(bot, "%xt%logoutWarning%-1%Made up: Hero will be logged out%60%"),
    );
    assert_eq!(outcome, RunOutcome::StoppedByRule);
    assert!(reason.contains("will be logged out") && !reason.contains("Hero"), "{reason}");
    assert!(bot.logs.script_lines().join("\n").contains(&reason));
    assert_eq!(count(&game, "relogin"), 0);
}

/// The quest list and boost threads stop with the run's permission, also while the main loop is
/// inside a long step and has not noticed yet.
#[test]
fn another_character_gets_no_quest_calls_from_the_side_threads() {
    let (bot, game) = game(|_, _| None);
    let player = |name: &str| crate::state::PlayerSnapshot {
        logged_in: true,
        alive: true,
        hp: 100,
        max_hp: 100,
        username: name.into(),
        ..Default::default()
    };
    bot.state.update_player(player("Hero"));
    bot.load_gbot_str("made-up.gbot", "{}").unwrap();
    let mut config = bot.runner.config();
    config.commands = vec![crate::gbot::BotCommand::Delay { ms: 30_000 }];
    config.quests = vec![crate::gbot::QuestEntry { id: 1, ..Default::default() }];
    bot.runner.update_config(config);
    bot.runner.set_provenance(crate::script_library::gate::Provenance::Owner);
    bot.try_start_bot().expect("starts");
    let quest_calls = || game.calls.lock().iter().filter(|call| format!("{call:?}").contains("Quest")).count();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(quest_calls() > 0, "the thread was working: {:?}", game.calls.lock());
    bot.state.update_player(player("Other"));
    std::thread::sleep(Duration::from_millis(500));
    let before = quest_calls();
    std::thread::sleep(Duration::from_millis(2500));
    let after = quest_calls();
    bot.stop_bot();
    let calls = game.calls.lock();
    let mut seen = std::collections::BTreeMap::new();
    calls[before..].iter().for_each(|c| *seen.entry(c.clone()).or_insert(0) += 1);
    assert_eq!(after, before, "{seen:?}");
}

/// The check is the run's own: a quest command after a run, with no run, still goes through.
#[test]
fn a_quest_command_with_no_run_goes_through_after_a_run_ended() {
    let (bot, game) = game(|_, _| None);
    let player = |name: &str| crate::state::PlayerSnapshot {
        logged_in: true,
        alive: true,
        hp: 100,
        max_hp: 100,
        username: name.into(),
        ..Default::default()
    };
    bot.state.update_player(player("Hero"));
    bot.load_gbot_str("made-up.gbot", "{}").unwrap();
    bot.runner.set_provenance(crate::script_library::gate::Provenance::Owner);
    bot.try_start_bot().expect("starts");
    bot.stop_bot();
    let end = Instant::now() + Duration::from_secs(20);
    while bot.runner.is_running() {
        assert!(Instant::now() < end, "still going");
        std::thread::sleep(Duration::from_millis(5));
    }
    bot.state.update_player(player("Other"));
    let flash = bot.flash().expect("a game");
    crate::control::actions::complete_quest_special(&bot, &flash, &AtomicBool::new(true), 1, -1, 1);
    assert!(game.calls.lock().iter().any(|call| call == "completeQuest"));
}

fn from_server(bot: &Bot, message: &str) {
    let _ = bot.capture.process(message.as_bytes(), false);
}

#[test]
fn no_login_goes_out_while_the_proxy_route_is_refused() {
    // A proxy is required and none is set: only a restart fixes that.
    let w = world(ELSEWHERE);
    let rig = rig(None, true, None, &w.settings(), |_| {});
    let (bot, game) = gated(&rig);
    let Return::GaveUp(why) = back(&bot) else { panic!() };
    assert!(why.contains("A proxy is required"), "{why}");
    assert_eq!(logins(&game), 0);
}

/// A game whose logins go through `rig`'s gate.
fn gated(rig: &Rig) -> (Arc<Bot>, Arc<Game>) {
    let (bot, game) = game(|_, _| None);
    *bot.relogin.gate.lock() = Some(rig.gate.clone());
    (bot, game)
}

fn logins(game: &Game) -> usize {
    count(game, "relogin") + count(game, "connectServer")
}

/// Brings the game back, running `then` the twentieth time it asks whether to go on. No login
/// may have gone out by then.
fn back_after(bot: &Arc<Bot>, game: &Game, then: impl Fn()) -> Return {
    let asked = AtomicU32::new(0);
    let go_on = || {
        if asked.fetch_add(1, Ordering::SeqCst) == 20 {
            assert_eq!(logins(game), 0, "no login before the route is trusted");
            then();
        }
        true
    };
    bring_back(bot, "Twilly", Duration::ZERO, &go_on, &permit())
}

#[test]
fn a_login_waits_for_a_running_check() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    let (bot, game) = gated(&rig);
    let back = back_after(&bot, &game, || assert!(rig.gate.check_now().unwrap().is_safe()));
    assert!(matches!(back, Return::Back), "{back:?}");
    assert!(logins(&game) > 0);
}

#[test]
fn a_login_waits_out_a_block_that_clears() {
    let w = world(ELSEWHERE);
    // The first check finds no proxy address, so it blocks as unconfirmed.
    let found = Arc::new(AtomicBool::new(false));
    let finds = found.clone();
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |config| {
        let real = config.resolver.clone();
        config.resolver = Arc::new(move |url| if finds.load(Ordering::SeqCst) { real(url) } else { None });
    });
    assert!(!rig.gate.check_now().unwrap().is_safe());
    let (bot, game) = gated(&rig);
    let back = back_after(&bot, &game, || {
        found.store(true, Ordering::SeqCst);
        assert!(rig.gate.check_now().unwrap().is_safe());
    });
    assert!(matches!(back, Return::Back), "{back:?}");
    assert!(logins(&game) > 0);
}

#[test]
fn a_leak_ends_the_return_at_once() {
    let w = world(HOME);
    let rig = proxied(&w, Some(HOME));
    assert!(!rig.gate.check_now().unwrap().is_safe());
    let (bot, game) = gated(&rig);
    let Return::GaveUp(why) = back(&bot) else { panic!() };
    assert!(why.contains("blocked"), "{why}");
    assert!(!bot.logs.debug_lines().join("\n").contains("Waiting:"), "a leak is not waited out");
    assert_eq!(logins(&game), 0);
}

#[test]
fn stop_ends_the_wait_for_the_route() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    let (bot, game) = gated(&rig);
    let asked = AtomicU32::new(0);
    let back = bring_back(&bot, "Twilly", Duration::ZERO, &|| asked.fetch_add(1, Ordering::SeqCst) < 20, &permit());
    assert!(matches!(back, Return::Stopped), "{back:?}");
    assert_eq!(logins(&game), 0);
}

#[test]
fn a_permit_taken_back_ends_the_wait_for_the_route() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    let (bot, game) = gated(&rig);
    let permit = permit();
    let asked = AtomicU32::new(0);
    let go_on = || {
        if asked.fetch_add(1, Ordering::SeqCst) == 20 {
            permit.end();
        }
        true
    };
    let back = bring_back(&bot, "Twilly", Duration::ZERO, &go_on, &permit);
    assert!(matches!(back, Return::GaveUp(_)), "{back:?}");
    assert_eq!(logins(&game), 0);
}

#[test]
fn the_wait_for_the_route_has_an_end() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    let (bot, game) = gated(&rig);
    let Return::GaveUp(why) = back(&bot) else { panic!() };
    assert!(why.contains("has not finished"), "{why}");
    assert_eq!(logins(&game), 0);
}

#[test]
fn a_long_refusal_is_read_in_one_pass() {
    let text = "disabled ".repeat(200_000);
    let started = std::time::Instant::now();
    assert_eq!(ban_words(&text, &Names::default()), None);
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
    assert!(ban_words(&(text + "account"), &Names::default()).is_some(), "the subject after it still counts");
}

#[test]
fn a_run_without_the_login_right_sends_no_login() {
    let (bot, game) = game(|_, _| None);
    let no_login = permit_with(Rights::NONE);
    assert!(matches!(bring_back(&bot, "Twilly", Duration::ZERO, &|| true, &no_login), Return::GaveUp(_)));
    assert!(matches!(log_in(&bot, "Twilly", Duration::ZERO, &|| true, &no_login, &None), Login::Failed(_)));
    assert_eq!(count(&game, "relogin"), 0);
}

#[test]
fn another_character_after_the_login_ends_the_run() {
    let (bot, game) = game(|_, _| None);
    *game.character.lock() = "Someone".into();
    let permit = permit();
    assert!(matches!(bring_back(&bot, "Twilly", Duration::ZERO, &|| true, &permit), Return::GaveUp(_)));
    assert!(permit.is_over());
    assert_eq!(count(&game, "relogin"), 1, "no second login for an ended run");
}

#[test]
fn a_name_that_never_arrives_is_not_taken_for_the_right_one() {
    let (bot, game) = game(|_, _| None);
    *game.character.lock() = String::new();
    // Left over from before the disconnect.
    bot.state.player.write().username = "Hero".into();
    let permit = permit();
    assert!(matches!(log_in(&bot, "Twilly", Duration::ZERO, &|| true, &permit, &None), Login::Failed(_)));
    assert!(!permit.is_over());
}
