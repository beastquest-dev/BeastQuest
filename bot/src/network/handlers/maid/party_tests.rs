//! The Follower's party guard: nothing while it is stopped, only the owner's named leader while
//! it runs, every other player ignored and noted once. Packets here are written for these tests
//! in the shapes `party.rs` documents (unconfirmed against the live game, as noted there).

use super::*;
use crate::capture::PacketSink;
use crate::engine::maid::{MaidConfig, MaidEngine};
use crate::host::{BotError, FlashHost};
use std::time::Instant;

#[derive(Default)]
struct Sink(Mutex<Vec<String>>);

impl PacketSink for Sink {
    fn send_to_server(&self, bytes: Vec<u8>) -> Result<(), String> {
        let text = String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_string();
        self.0.lock().push(text);
        Ok(())
    }

    fn send_to_client(&self, _bytes: Vec<u8>) -> Result<(), String> {
        Ok(())
    }
}

/// Records each game call as `name:first argument`.
#[derive(Default)]
struct Host(Mutex<Vec<String>>);

impl FlashHost for Host {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let first = match args.first() {
            Some(FlashArg::String(s)) => s.clone(),
            Some(other) => format!("{other:?}"),
            None => String::new(),
        };
        self.0.lock().push(format!("{name}:{first}"));
        Ok(String::new())
    }
}

/// A tab with a connected game socket and game client, both recorded, and the Follower set up
/// with `leader` in Who to follow.
struct Rig {
    bot: Arc<Bot>,
    sink: Arc<Sink>,
    host: Arc<Host>,
}

impl Rig {
    fn new(leader: &str, running: bool) -> Self {
        let bot = Bot::new();
        let host = Arc::new(Host::default());
        bot.set_host(host.clone());
        let sink = Arc::new(Sink::default());
        bot.capture.set_sink(sink.clone());
        let cfg = MaidConfig {
            target: leader.to_string(),
            ..MaidConfig::default()
        };
        bot.maid.set_config_naming_target(cfg);
        bot.maid.set_running_for_test(running);
        Self { bot, sink, host }
    }

    /// One message from the game server through the tab's whole packet path (every handler).
    fn feed(&self, text: &str) {
        let _ = self.bot.capture.process(text.as_bytes(), false);
    }

    fn sent(&self) -> Vec<String> {
        self.sink.0.lock().clone()
    }

    /// Every game action queued so far, in order. A marker queued now comes back only after
    /// the action worker ran everything queued before it.
    fn actions(&self) -> Vec<String> {
        self.bot.spawn_flash_action("partyGuardMarker", vec![]);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            {
                let mut calls = self.host.0.lock();
                if let Some(i) = calls.iter().position(|c| c.starts_with("partyGuardMarker")) {
                    let before = calls[..i].to_vec();
                    calls.drain(..=i);
                    return before;
                }
            }
            assert!(Instant::now() < deadline, "the action worker never reached the marker");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits (bounded) for a game call starting with `prefix`, for commands that queue their
    /// action from a thread of their own.
    fn wait_for_call(&self, prefix: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if self.host.0.lock().iter().any(|c| c.starts_with(prefix)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn follower_notes(&self) -> Vec<String> {
        self.bot
            .logs
            .debug_lines()
            .into_iter()
            .filter(|l| l.contains("[Follower]"))
            .collect()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.bot.maid.set_running_for_test(false);
        self.bot.shutdown();
    }
}

fn invite(sender: &str, pid: &str) -> String {
    format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"pi","owner":"{sender}","pid":{pid}}}}}}}"#)
}

fn party_line(sender: &str, text: &str) -> String {
    format!("%xt%chatm%32123%party~{text}%{sender}%2049%32123%0%")
}

/// Every leader command, so a test can show none of them does anything.
const ALL_COMMANDS: [&str; 6] = [
    ".join battleon-1234",
    ".tp yulgar-1234",
    ".target Mallory",
    ".acc 1,2",
    ".turnin 1",
    ".stop",
];

/// A party line asking a stopped Follower to start: never a command (commands are taken only
/// while it runs).
const START: &str = ".start";

// ---- the rule itself ----

#[test]
fn gate_is_off_while_the_follower_is_stopped_or_its_party_commands_are_off() {
    assert_eq!(gate(false, true, "Leader", "Leader"), Gate::Off);
    assert_eq!(gate(false, true, "Leader", "Mallory"), Gate::Off);
    assert_eq!(gate(true, false, "Leader", "Leader"), Gate::Off);
    assert_eq!(gate(true, true, "Leader", "Leader"), Gate::Leader);
}

#[test]
fn gate_counts_only_the_named_leader_in_any_case() {
    assert_eq!(gate(true, true, "Leader", "leader"), Gate::Leader);
    assert_eq!(gate(true, true, " Leader ", "LEADER "), Gate::Leader);
    assert_eq!(gate(true, true, "Leader", "Mallory"), Gate::Stranger);
    assert_eq!(gate(true, true, "Leader", "Leader2"), Gate::Stranger);
    assert_eq!(gate(true, true, "Leader", ""), Gate::Stranger);
    // No leader named: no one is obeyed, an unnamed sender included.
    assert_eq!(gate(true, true, "", ""), Gate::Stranger);
    assert_eq!(gate(true, true, "  ", "Leader"), Gate::Stranger);
}

#[test]
fn an_invitation_names_its_sender_and_a_party_number_only_when_it_is_a_plain_number() {
    let read = |text: &str| parse_invitation(&MessageInfo::new(text));
    assert_eq!(
        read(&invite("Leader", "77")),
        Some(Invitation { sender: Some("Leader".into()), party: Some(77) })
    );
    assert_eq!(read(&invite("Leader", r#""77""#)).unwrap().party, Some(77));
    // A party number that is not a plain positive number can never reach the accept message.
    assert_eq!(read(&invite("Leader", r#""77%xt%zm%cmd%1%x%""#)).unwrap().party, None);
    assert_eq!(read(&invite("Leader", "-3")).unwrap().party, None);
    assert_eq!(read(&invite("Leader", "0")).unwrap().party, None);
    // No sender field: no sender.
    let unnamed = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"pi","pid":77}}}"#;
    assert_eq!(read(unnamed), Some(Invitation { sender: None, party: Some(77) }));
    // Not an invitation.
    assert_eq!(read(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","pi":1}}}"#), None);
    assert_eq!(read(&party_line("Leader", ".stop")), None);
}

#[test]
fn only_known_commands_on_the_party_channel_are_party_commands() {
    assert_eq!(
        parse_party_line(&party_line("Leader", ".join battleon-1234")),
        Some(("Leader".into(), PartyCommand::Join("battleon-1234".into())))
    );
    assert_eq!(
        parse_party_line(&party_line("Leader", ".stop now")),
        Some(("Leader".into(), PartyCommand::Stop))
    );
    // Other channels, plain party talk, unknown words and commands missing their argument.
    for channel in ["zone", "guild", "whisper", "server", "event", "warning"] {
        let line = format!("%xt%chatm%32123%{channel}~.stop%Leader%2049%32123%0%");
        assert_eq!(parse_party_line(&line), None, "{channel}");
    }
    assert_eq!(parse_party_line(&party_line("Leader", "hello .stop")), None);
    assert_eq!(parse_party_line(&party_line("Leader", ".dance")), None);
    for bare in [".tp", ".join", ".acc", ".turnin", ".target", ".tp   "] {
        assert_eq!(parse_party_line(&party_line("Leader", bare)), None, "{bare}");
    }
    assert_eq!(parse_party_line("%xt%chatm%32123%party~.stop"), None, "no sender field");
    // An argument that could add fields to the game message it ends up in is not a command.
    for text in [".target Mallory%xt%zm%cmd%1%x", ".join battleon\u{0}x", ".tp yulgar\r\n.stop"] {
        assert_eq!(PartyCommand::parse(text), None, "{text:?}");
    }
    assert_eq!(parse_party_line("%xt%whisper%1%.stop%Leader%Hero%"), None);
    // Every command of the list reads.
    for text in ALL_COMMANDS {
        assert!(parse_party_line(&party_line("Leader", text)).is_some(), "{text}");
    }
}

#[test]
fn other_players_text_is_made_plain_and_short_for_the_log() {
    assert_eq!(plain_capped("Mallory", 32), "Mallory");
    assert_eq!(plain_capped("  Mal\u{0}lo\u{202E}ry\nX\t ", 32), "Mallory X");
    let long = "x".repeat(200);
    let cut = plain_capped(&long, 32);
    assert_eq!(cut.chars().count(), 32);
    assert!(cut.ends_with("..."));
    assert_eq!(plain_capped("\u{200B}\u{FEFF}", 32), "");
}

// ---- outcome 1: Follower off, nothing changes and nothing is sent ----

#[test]
fn with_the_follower_off_an_invitation_or_a_party_line_changes_nothing_and_sends_nothing() {
    let rig = Rig::new("Leader", false);
    let guard = PartyGuard::default();
    // The guard itself, even from the named leader.
    assert_eq!(guard.on_invitation(&rig.bot, &MessageInfo::new(invite("Leader", "77"))), Outcome::Off);
    for text in ALL_COMMANDS {
        assert_eq!(guard.on_chat(&rig.bot, &party_line("Leader", text)), Outcome::Off, "{text}");
    }
    assert_eq!(guard.on_chat(&rig.bot, &party_line("Leader", START)), Outcome::NotParty);
    // And the whole packet path, from the leader and from a stranger.
    for sender in ["Leader", "Mallory"] {
        rig.feed(&invite(sender, "77"));
        for text in ALL_COMMANDS.into_iter().chain([START]) {
            rig.feed(&party_line(sender, text));
        }
    }
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
    assert!(rig.actions().is_empty(), "queued game actions");
    assert!(!rig.bot.maid.is_running(), ".start started a stopped Follower");
    assert_eq!(rig.bot.maid.follow_target(), "Leader");
    assert_eq!(rig.bot.maid.leader(), "Leader");
    assert!(rig.follower_notes().is_empty(), "{:?}", rig.follower_notes());
}

#[test]
fn with_the_party_commands_switch_off_nothing_is_obeyed_even_from_the_leader() {
    let rig = Rig::new("Leader", true);
    rig.bot.maid.update_config(|c| c.party_cmd = false);
    let guard = PartyGuard::default();
    assert_eq!(guard.on_invitation(&rig.bot, &MessageInfo::new(invite("Leader", "77"))), Outcome::Off);
    assert_eq!(guard.on_chat(&rig.bot, &party_line("Leader", ".stop")), Outcome::Off);
    rig.feed(&invite("Leader", "77"));
    for text in ALL_COMMANDS {
        rig.feed(&party_line("Leader", text));
    }
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
    assert!(rig.actions().is_empty());
    assert!(rig.bot.maid.is_running(), ".stop was obeyed");
    assert_eq!(rig.bot.maid.follow_target(), "Leader");
}

// ---- outcome 2: Follower on, only the named leader ----

#[test]
fn with_the_follower_on_a_strangers_invitation_and_commands_are_ignored() {
    let rig = Rig::new("Leader", true);
    let guard = PartyGuard::default();
    assert_eq!(guard.on_invitation(&rig.bot, &MessageInfo::new(invite("Mallory", "77"))), Outcome::Ignored);
    for text in ALL_COMMANDS {
        assert_eq!(guard.on_chat(&rig.bot, &party_line("Mallory", text)), Outcome::Ignored, "{text}");
    }
    rig.feed(&invite("Mallory", "77"));
    for text in ALL_COMMANDS {
        rig.feed(&party_line("Mallory", text));
    }
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
    assert!(rig.actions().is_empty(), "queued game actions");
    assert!(rig.bot.maid.is_running(), "a stranger's .stop was obeyed");
    assert_eq!(rig.bot.maid.follow_target(), "Leader");
    assert_eq!(rig.bot.maid.leader(), "Leader");
}

#[test]
fn an_invitation_with_no_sender_or_a_bad_party_number_is_never_accepted() {
    let rig = Rig::new("Leader", true);
    rig.feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"pi","pid":77}}}"#);
    rig.feed(&invite("Leader", r#""77%xt%zm%cmd%1%x%""#));
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
}

#[test]
fn ignored_players_are_noted_once_each_as_plain_capped_text() {
    let rig = Rig::new("Leader", true);
    for _ in 0..3 {
        rig.feed(&invite("Mallory", "77"));
        rig.feed(&party_line("Mallory", ".stop"));
        rig.feed(&party_line("MALLORY", ".join battleon"));
    }
    let notes = rig.follower_notes();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[0].contains("Ignored a party invitation from \"Mallory\""), "{notes:?}");
    assert!(notes[1].contains("Ignored party command .stop from \"Mallory\""), "{notes:?}");

    // A name with control and direction marks, far too long: plain, cut, on one line.
    let nasty = format!("Ev\u{202E}il\n{}", "y".repeat(300));
    rig.feed(&invite(&nasty.replace('\n', "\\n"), "77"));
    let line = rig.follower_notes().pop().unwrap();
    assert!(line.contains("\"Evil"), "{line}");
    assert!(!line.chars().any(|c| c.is_control() || c == '\u{202E}'), "{line:?}");
    let name = line.split('"').nth(1).unwrap();
    assert_eq!(name.chars().count(), MAX_NOTE_NAME_CHARS, "{name}");
    assert!(rig.sent().is_empty());
}

#[test]
fn a_crowd_of_strangers_cannot_flood_the_log() {
    let rig = Rig::new("Leader", true);
    let guard = PartyGuard::default();
    for i in 0..MAX_NOTED_PLAYERS + 20 {
        let msg = MessageInfo::new(invite(&format!("Stranger{i}"), "77"));
        assert_eq!(guard.on_invitation(&rig.bot, &msg), Outcome::Ignored);
        assert_eq!(guard.on_chat(&rig.bot, &party_line(&format!("Stranger{i}"), ".stop")), Outcome::Ignored);
    }
    let notes = rig.follower_notes();
    let invitations = notes.iter().filter(|l| l.contains("Ignored a party invitation")).count();
    let commands = notes.iter().filter(|l| l.contains("Ignored party command")).count();
    let more = notes.iter().filter(|l| l.contains("from more players")).count();
    assert_eq!((invitations, commands, more), (MAX_NOTED_PLAYERS, MAX_NOTED_PLAYERS, 2), "{}", notes.len());
    assert!(rig.sent().is_empty());
}

#[test]
fn the_named_leaders_invitation_and_commands_work_as_before() {
    let rig = Rig::new("Leader", true);
    // Invitation: accepted with its party number, sender in any case.
    rig.feed(&invite("leader", "77"));
    assert_eq!(rig.sent(), vec!["%xt%zm%gp%1%pa%77%".to_string()]);
    // .join and .tp go to the map.
    rig.feed(&party_line("Leader", ".join battleon-1234"));
    assert!(rig.actions().contains(&"joinMap:battleon-1234".to_string()));
    rig.feed(&party_line("Leader", ".tp yulgar-1234"));
    assert!(rig.wait_for_call("joinMap:yulgar-1234"), "{:?}", rig.host.0.lock());
    // .target moves the follow target.
    rig.feed(&party_line("Leader", ".target Helper"));
    assert_eq!(rig.bot.maid.follow_target(), "Helper");
    // .start is no command and changes nothing; .stop stops the Follower.
    rig.feed(&party_line("Leader", START));
    assert!(rig.bot.maid.is_running());
    rig.feed(&party_line("Leader", ".stop"));
    assert!(!rig.bot.maid.is_running());
    assert!(rig.follower_notes().iter().all(|l| !l.contains("Ignored")));
}

#[test]
fn a_leaders_target_change_does_not_hand_over_the_party_commands() {
    let rig = Rig::new("Leader", true);
    rig.feed(&party_line("Leader", ".target Helper"));
    assert_eq!(rig.bot.maid.follow_target(), "Helper");
    assert_eq!(rig.bot.maid.leader(), "Leader");
    // The Follower window writes its whole config back on any edit: still the same leader.
    let mut cfg = rig.bot.maid.config();
    cfg.copy_walk = !cfg.copy_walk;
    rig.bot.maid.set_config(cfg);
    assert_eq!(rig.bot.maid.leader(), "Leader");
    // The new follow target cannot command or invite.
    rig.feed(&invite("Helper", "88"));
    rig.feed(&party_line("Helper", ".stop"));
    rig.feed(&party_line("Helper", ".target Mallory"));
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
    assert!(rig.bot.maid.is_running());
    assert_eq!(rig.bot.maid.follow_target(), "Helper");
    // The named leader still can.
    rig.feed(&party_line("Leader", ".target Leader"));
    assert_eq!(rig.bot.maid.follow_target(), "Leader");
}

#[test]
fn the_owner_naming_a_target_names_the_leader() {
    let engine = MaidEngine::default();
    assert_eq!(engine.leader(), "");
    engine.set_config_naming_target(MaidConfig { target: " Alpha ".into(), ..MaidConfig::default() });
    assert_eq!(engine.leader(), "Alpha");
    engine.set_follow_target("Beta");
    assert_eq!((engine.follow_target().as_str(), engine.leader().as_str()), ("Beta", "Alpha"));
    // Written back, unchanged or with another target: same leader and same follow target.
    engine.set_config(engine.config());
    assert_eq!(engine.leader(), "Alpha");
    engine.set_config(MaidConfig { target: "Gamma".into(), copy_walk: true, ..engine.config() });
    assert_eq!((engine.follow_target().as_str(), engine.leader().as_str()), ("Beta", "Alpha"));
    assert!(engine.config().copy_walk, "the other settings are written");
    // Named by the owner: the new name.
    engine.set_config_naming_target(MaidConfig { target: "Gamma".into(), ..engine.config() });
    assert_eq!((engine.follow_target().as_str(), engine.leader().as_str()), ("Gamma", "Gamma"));
    // A loaded file names its own target as the leader.
    let scratch = Scratch::new("naming");
    let path = scratch.0.join("follower.json");
    std::fs::write(&path, r#"{"Target":"Delta"}"#).unwrap();
    engine.load_json_file(&path).unwrap();
    assert_eq!((engine.follow_target().as_str(), engine.leader().as_str()), ("Delta", "Delta"));
}

#[test]
fn the_owner_naming_the_target_a_leader_set_makes_it_the_leader() {
    let rig = Rig::new("Leader", true);
    rig.feed(&party_line("Leader", ".target Helper"));
    assert_eq!((rig.bot.maid.follow_target(), rig.bot.maid.leader()), ("Helper".into(), "Leader".into()));
    // The owner picks Helper, the name already in Who to follow: Helper is now the leader.
    rig.bot.maid.set_config_naming_target(rig.bot.maid.config());
    assert_eq!(rig.bot.maid.leader(), "Helper");
    rig.feed(&party_line("Leader", ".target Mallory"));
    assert_eq!(rig.bot.maid.follow_target(), "Helper", "the old leader's .target was obeyed");
    rig.feed(&invite("Helper", "88"));
    assert_eq!(rig.sent(), vec!["%xt%zm%gp%1%pa%88%".to_string()]);
    // And picking the old leader back, the name the field no longer shows, names it again.
    rig.bot.maid.set_config_naming_target(MaidConfig { target: "Leader".into(), ..rig.bot.maid.config() });
    rig.feed(&party_line("Helper", ".stop"));
    assert!(rig.bot.maid.is_running(), "Helper's .stop was obeyed after the owner named Leader");
    rig.feed(&party_line("Leader", ".stop"));
    assert!(!rig.bot.maid.is_running());
}

// ---- other players' messages of every other kind steer nothing ----

#[test]
fn whispers_chat_summons_and_requests_from_other_players_steer_nothing() {
    let rig = Rig::new("Leader", true);
    // Chat on every channel but party, whispers, and requests from other players, from the
    // leader as well as a stranger. The request shapes are written for this test and are not
    // confirmed against the live game; the point is that no handler acts on any of them.
    for sender in ["Leader", "Mallory"] {
        for channel in ["zone", "guild", "event", "server", "warning", "moderator"] {
            for text in ALL_COMMANDS {
                rig.feed(&format!("%xt%chatm%32123%{channel}~{text}%{sender}%2049%32123%0%"));
            }
        }
        for text in ALL_COMMANDS {
            rig.feed(&format!("%xt%whisper%32123%{text}%{sender}%Hero%2049%"));
        }
        for cmd in ["ps", "pd", "pr", "pk", "duelInvite", "di", "tradeInvite", "ti", "gi", "guildInvite", "fr", "requestFriend"] {
            rig.feed(&format!(
                r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"{cmd}","owner":"{sender}","unm":"{sender}","pid":77,"strMapName":"battleon","guildID":5}}}}}}"#
            ));
            rig.feed(&format!("%xt%{cmd}%-1%{sender}%77%"));
        }
    }
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
    assert!(rig.actions().is_empty(), "queued game actions");
    assert!(rig.bot.maid.is_running());
    assert_eq!(rig.bot.maid.follow_target(), "Leader");
    assert!(rig.follower_notes().is_empty(), "{:?}", rig.follower_notes());
}

// ---- who the owner named survives every write of the config ----

/// A fresh folder under the system temp folder for one test, removed when dropped.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bq-party-guard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_leaders_target_saved_to_a_file_does_not_become_the_leader_when_it_is_loaded() {
    let rig = Rig::new("Leader", true);
    rig.feed(&party_line("Leader", ".target Mallory"));
    assert_eq!(rig.bot.maid.follow_target(), "Mallory");
    let scratch = Scratch::new("save-load");
    let path = scratch.0.join("follower.json");
    rig.bot.maid.save_json_file(&path).unwrap();
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["Target"], "Leader", "the file holds who the owner named");

    // Loaded again, into this tab and into a fresh one: the owner's leader, never Mallory.
    rig.bot.maid.load_json_file(&path).unwrap();
    assert_eq!(rig.bot.maid.leader(), "Leader");
    let fresh = MaidEngine::default();
    fresh.load_json_file(&path).unwrap();
    assert_eq!(fresh.leader(), "Leader");
    rig.feed(&invite("Mallory", "77"));
    rig.feed(&party_line("Mallory", ".stop"));
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
    assert!(rig.bot.maid.is_running(), "Mallory's .stop was obeyed");
}

#[test]
fn writing_the_config_back_never_names_a_leader() {
    let rig = Rig::new("Leader", true);
    rig.feed(&party_line("Leader", ".target Helper"));
    // The Follower window read the config while the follow target was Helper...
    let mut shown = rig.bot.maid.config();
    // ...and the leader moved it again before the window wrote it back with another edit.
    rig.feed(&party_line("Leader", ".target Other"));
    shown.copy_walk = !shown.copy_walk;
    rig.bot.maid.set_config(shown.clone());
    assert_eq!(rig.bot.maid.leader(), "Leader");
    // A whole config with a different target, from any caller, names no one either.
    rig.bot.maid.set_config(MaidConfig { target: "Stranger".into(), ..shown });
    assert_eq!(rig.bot.maid.leader(), "Leader");
    // Helper, Other and Stranger were never named by the owner: none of them commands.
    for who in ["Helper", "Other", "Stranger"] {
        rig.feed(&invite(who, "77"));
        rig.feed(&party_line(who, ".stop"));
    }
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
    assert!(rig.bot.maid.is_running(), "a .stop from a player the owner never named was obeyed");
}

// ---- the README promises only what a running Follower does ----

#[test]
fn every_party_command_word_can_act_and_the_readme_lists_exactly_those() {
    // Each word reads as a command and names itself back, and the tests above that show
    // nothing happens feed every one of them.
    for word in PartyCommand::WORDS {
        let command = PartyCommand::parse(&format!("{word} 1")).unwrap_or_else(|| panic!("{word}"));
        assert_eq!(command.word(), word);
        assert!(ALL_COMMANDS.iter().any(|c| c.split(' ').next() == Some(word)), "{word}");
    }
    // Commands are taken only while the Follower runs, so a command that only starts a stopped
    // Follower could never act: no such word is read.
    assert_eq!(PartyCommand::parse(".start"), None);
    assert!(!PartyCommand::WORDS.contains(&".start"));

    let readme = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../README.md"),
    )
    .unwrap();
    let line = readme
        .lines()
        .find(|l| l.starts_with("- **Maid Remake**:"))
        .expect("the README highlights the Follower");
    let listed: Vec<&str> = line
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|s| s.starts_with('.'))
        .collect();
    assert_eq!(listed, PartyCommand::WORDS, "{line}");
    assert!(line.contains("only while it runs"), "{line}");
    assert!(line.contains("Who to follow"), "{line}");
}

// ---- a sender that cannot be read is named as that, not as a stranger ----

#[test]
fn an_invitation_or_command_whose_sender_cannot_be_read_says_so_once() {
    // If the game ever names the sender in another field or position than `party.rs` reads,
    // the leader's own invitations and commands land here: nothing is accepted or obeyed, and
    // the note says the sender could not be read rather than blaming another player.
    let rig = Rig::new("Leader", true);
    for _ in 0..3 {
        rig.feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"pi","pid":77}}}"#);
        rig.feed("%xt%chatm%32123%party~.stop%%2049%32123%0%");
    }
    let notes = rig.follower_notes();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[0].contains("Ignored a party invitation whose sender could not be read"), "{notes:?}");
    assert!(notes[1].contains("Ignored party command .stop whose sender could not be read"), "{notes:?}");
    assert!(notes.iter().all(|l| l.contains("message format has changed")), "{notes:?}");
    assert!(rig.sent().is_empty(), "sent {:?}", rig.sent());
    assert!(rig.bot.maid.is_running());
}
