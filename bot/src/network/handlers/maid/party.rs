//! Party invitations and `/p` party chat commands for the Follower (behaviour of the original
//! Follower's invitation and party chat handlers).
//!
//! Who may steer the character this way:
//!
//! - Nobody while the Follower is stopped, or while its own party commands switch (`PartyCmd`)
//!   is off: an invitation or a party chat line then changes nothing and sends nothing. The
//!   game shows its own invitation box as it always does.
//! - While it runs, only the leader the owner named in "Who to follow"
//!   ([`MaidEngine::leader`](crate::engine::maid::MaidEngine::leader)): that leader's invitation
//!   is accepted and that leader's commands are obeyed, as before. There is no `.start`:
//!   a stopped Follower takes no command, so a command that starts it could never act.
//! - Every other player's invitation and command is ignored and noted once in the debug log,
//!   as plain text cut to a short length.

use crate::Bot;
use crate::capture::MessageInfo;
use crate::host::FlashArg;
use crate::log::LogBuffer;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// The field of a party invitation (`{"cmd":"pi", ...}` under `b.o`) that names the player who
/// sent it. Unconfirmed against the live game: no captured invitation was checked. Read offline,
/// two unrelated community libraries take the inviting leader's name from `owner` (one compares
/// it with the leader it expects before accepting) and the party number from `pid`. Correct it
/// here if a capture shows another name. While it is wrong no invitation is accepted, because
/// one whose sender cannot be read never is, and the debug log says the sender could not be read.
pub(crate) const INVITE_SENDER_FIELD: &str = "owner";

/// The field of a party invitation that holds the party number sent back to accept it
/// (`%xt%zm%gp%1%pa%<number>%`). Unconfirmed against the live game, read the same way.
pub(crate) const INVITE_PARTY_FIELD: &str = "pid";

/// Field positions in a chat line `%xt%chatm%<room>%party~<text>%<sender>%...` once split on
/// `%`. Unconfirmed against the live game: the same positions the game state's chat log reads
/// (`game::state`) and an unrelated game loader's chat log reads (text at 4 with its `party~`
/// prefix, sender at 5), not a captured party line. If they are wrong, the leader's commands are
/// ignored and noted under whatever the field holds, or as unreadable when it is empty. A chat text
/// cannot carry a raw `%` (the game's messages are `%`-separated both ways), so a player cannot
/// write a name into the sender field.
pub(crate) const CHAT_BODY_FIELD: usize = 4;
pub(crate) const CHAT_SENDER_FIELD: usize = 5;

/// The most characters of another player's name a log note shows.
pub(crate) const MAX_NOTE_NAME_CHARS: usize = 32;

/// How many players (per kind: invitation or command) get a note of their own. After that one
/// line says that more were ignored, so a crowd of strangers cannot flood the log.
pub(crate) const MAX_NOTED_PLAYERS: usize = 64;

/// What the guard decided for a party invitation or party chat line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Not a party invitation or party command line.
    NotParty,
    /// The Follower is stopped or its party commands are off: nothing was done.
    Off,
    /// From the leader the owner named: accepted or obeyed.
    Obeyed,
    /// From anyone else: ignored (and noted once).
    Ignored,
}

/// Who a party message comes from, as far as the guard is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gate {
    Off,
    Leader,
    Stranger,
}

/// The one rule: nothing while the Follower is stopped or its party commands are off; while it
/// runs, only a sender whose name is the owner's named leader (any case) counts. An empty
/// leader means no one is obeyed.
pub(crate) fn gate(running: bool, party_commands_on: bool, leader: &str, sender: &str) -> Gate {
    if !running || !party_commands_on {
        return Gate::Off;
    }
    let leader = leader.trim();
    if !leader.is_empty() && sender.trim().eq_ignore_ascii_case(leader) {
        Gate::Leader
    } else {
        Gate::Stranger
    }
}

fn gate_for(bot: &Bot, sender: &str) -> Gate {
    let running = bot.maid.is_running();
    if !running {
        return Gate::Off;
    }
    gate(running, bot.maid.party_commands_on(), &bot.maid.leader(), sender)
}

/// A party invitation as read from the packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Invitation {
    /// Who sent it; `None` when the packet does not name a sender.
    pub sender: Option<String>,
    /// The party number to accept with; `None` unless it is a positive whole number, so it can
    /// never carry anything else into the accept message.
    pub party: Option<u64>,
}

/// Reads a party invitation (`{"t":"xt","b":{"o":{"cmd":"pi",...}}}`); `None` for anything else.
pub(crate) fn parse_invitation(message: &MessageInfo) -> Option<Invitation> {
    if !message.content.contains("\"pi\"") {
        return None;
    }
    let obj = message.parsed_json()?.pointer("/b/o")?;
    if obj.get("cmd").and_then(Value::as_str) != Some("pi") {
        return None;
    }
    let sender = obj
        .get(INVITE_SENDER_FIELD)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let party = match obj.get(INVITE_PARTY_FIELD) {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse::<u64>().ok()
        }
        _ => None,
    }
    .filter(|&n| n > 0);
    Some(Invitation { sender, party })
}

/// A Follower party command. Arguments are kept as typed; quest numbers are read when the
/// command runs, as before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PartyCommand {
    Tp(String),
    Join(String),
    Acc(String),
    TurnIn(String),
    Target(String),
    Stop,
}

impl PartyCommand {
    /// Reads the text of a party line (`.tp <map>`, `.join <map>`, `.acc <ids>`,
    /// `.turnin <ids>`, `.target <name>`, `.stop`). Anything else is `None`, and so
    /// is a line holding a `%` or a control character: an argument ends up inside a game
    /// message (`goto`, `joinMap`), where either could add fields of its own. A real map or
    /// player name has neither.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        if !text.starts_with('.') || text.chars().any(|c| c == '%' || c.is_control()) {
            return None;
        }
        let mut split = text.splitn(2, ' ');
        let word = split.next().unwrap_or_default().trim();
        let arg = split.next().unwrap_or_default().trim().to_string();
        let with_arg = |make: fn(String) -> Self| (!arg.is_empty()).then(|| make(arg.clone()));
        match word {
            ".tp" => with_arg(Self::Tp),
            ".join" => with_arg(Self::Join),
            ".acc" => with_arg(Self::Acc),
            ".turnin" => with_arg(Self::TurnIn),
            ".target" => with_arg(Self::Target),
            ".stop" => Some(Self::Stop),
            _ => None,
        }
    }

    /// Every command word [`Self::parse`] reads, as the README lists them.
    #[cfg(test)]
    pub(crate) const WORDS: [&'static str; 6] =
        [".tp", ".join", ".acc", ".turnin", ".target", ".stop"];

    /// The command word, for log notes (never the player's own text).
    pub(crate) fn word(&self) -> &'static str {
        match self {
            Self::Tp(_) => ".tp",
            Self::Join(_) => ".join",
            Self::Acc(_) => ".acc",
            Self::TurnIn(_) => ".turnin",
            Self::Target(_) => ".target",
            Self::Stop => ".stop",
        }
    }
}

/// A party chat command line: who sent it and the command. `None` for any other packet, any
/// other chat channel, or a party line that is not a known command.
pub(crate) fn parse_party_line(raw: &str) -> Option<(String, PartyCommand)> {
    if !raw.starts_with("%xt%chatm%") {
        return None;
    }
    let parts: Vec<&str> = raw.split('%').collect();
    let (body, sender) = (parts.get(CHAT_BODY_FIELD)?, parts.get(CHAT_SENDER_FIELD)?);
    let (channel, text) = body.split_once('~')?;
    if channel != "party" {
        return None;
    }
    let command = PartyCommand::parse(text)?;
    Some((sender.trim().to_string(), command))
}

/// Another player's text as a log line may show it: control characters and invisible
/// direction or zero-width marks dropped, runs of spaces folded to one, at most `max`
/// characters (a longer text ends in "...").
pub(crate) fn plain_capped(text: &str, max: usize) -> String {
    let invisible = |c: char| {
        matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    };
    let mut out = String::new();
    for c in text.chars() {
        if c.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else if !c.is_control() && !invisible(c) {
            out.push(c);
        }
    }
    let out = out.trim_end().to_string();
    if out.chars().count() > max {
        let cut: String = out.chars().take(max.saturating_sub(3)).collect();
        format!("{}...", cut.trim_end())
    } else {
        out
    }
}

#[derive(Clone, Copy)]
enum NoteKind {
    Invitation = 0,
    Command = 1,
}

#[derive(Default)]
struct NoteBook {
    /// (kind, lowercased capped name) of every player noted so far.
    seen: HashSet<(usize, String)>,
    /// Per kind: the "more players" line was written.
    full: [bool; 2],
}

/// The Follower's party guard for one tab: decides, acts for the leader, and notes each
/// ignored player once.
#[derive(Default)]
pub(crate) struct PartyGuard {
    notes: Mutex<NoteBook>,
}

impl PartyGuard {
    /// A party invitation: accepted only from the leader the owner named, while the Follower
    /// runs with its party commands on.
    pub(crate) fn on_invitation(&self, bot: &Arc<Bot>, message: &MessageInfo) -> Outcome {
        let Some(invite) = parse_invitation(message) else {
            return Outcome::NotParty;
        };
        let sender = invite.sender.as_deref().unwrap_or_default();
        match gate_for(bot, sender) {
            Gate::Off => Outcome::Off,
            Gate::Stranger => {
                self.note(&bot.logs, NoteKind::Invitation, sender, "a party invitation");
                Outcome::Ignored
            }
            Gate::Leader => {
                let Some(pid) = invite.party else {
                    bot.logs.push_debug(
                        "[Follower] The leader's party invitation had no party number; not accepted",
                    );
                    return Outcome::Ignored;
                };
                let _ = bot.capture.send_to_server(&format!("%xt%zm%gp%1%pa%{pid}%"));
                bot.logs.push_debug(format!(
                    "[Follower] Accepted the leader's party invitation (party {pid})"
                ));
                Outcome::Obeyed
            }
        }
    }

    /// A `/p` party chat line: a command is obeyed only from the leader the owner named, while
    /// the Follower runs with its party commands on.
    pub(crate) fn on_chat(&self, bot: &Arc<Bot>, raw: &str) -> Outcome {
        let Some((sender, command)) = parse_party_line(raw) else {
            return Outcome::NotParty;
        };
        match gate_for(bot, &sender) {
            Gate::Off => Outcome::Off,
            Gate::Stranger => {
                let what = format!("party command {}", command.word());
                self.note(&bot.logs, NoteKind::Command, &sender, &what);
                Outcome::Ignored
            }
            Gate::Leader => {
                run_command(bot, command);
                Outcome::Obeyed
            }
        }
    }

    /// One debug line per ignored player and kind, as plain capped text; past
    /// [`MAX_NOTED_PLAYERS`] players of a kind, one line says more were ignored.
    fn note(&self, logs: &LogBuffer, kind: NoteKind, sender: &str, what: &str) {
        let name = plain_capped(sender, MAX_NOTE_NAME_CHARS);
        let kind_ix = kind as usize;
        let key = (kind_ix, name.to_ascii_lowercase());
        let mut book = self.notes.lock();
        if book.seen.contains(&key) {
            return;
        }
        if book.seen.iter().filter(|(k, _)| *k == kind_ix).count() >= MAX_NOTED_PLAYERS {
            if !book.full[kind_ix] {
                book.full[kind_ix] = true;
                let plural = match kind {
                    NoteKind::Invitation => "party invitations",
                    NoteKind::Command => "party commands",
                };
                logs.push_debug(format!(
                    "[Follower] Ignoring {plural} from more players; they are no longer listed"
                ));
            }
            return;
        }
        book.seen.insert(key);
        drop(book);
        if name.is_empty() {
            // The sender field read empty: either the message names no one, or the game names
            // the sender somewhere the constants above do not read (see INVITE_SENDER_FIELD
            // and CHAT_SENDER_FIELD). Then the leader's own messages land here, so say so.
            logs.push_debug(format!(
                "[Follower] Ignored {what} whose sender could not be read. If the player in Who to follow sent it, the game's message format has changed"
            ));
        } else {
            logs.push_debug(format!(
                "[Follower] Ignored {what} from \"{name}\": only the player in Who to follow is obeyed. Later ones from this player are not listed"
            ));
        }
    }
}

/// Carries out a leader's command (unchanged from before the guard).
fn run_command(bot: &Arc<Bot>, command: PartyCommand) {
    match command {
        PartyCommand::Tp(arg) => {
            let bot = Arc::clone(bot);
            let _ = std::thread::Builder::new()
                .name("maid-party-tp".into())
                .spawn(move || {
                    if arg.to_ascii_lowercase().contains("tercessuinotlim") {
                        bot.spawn_flash_action(
                            "moveToCell",
                            vec![FlashArg::from("m22"), FlashArg::from("Left")],
                        );
                        std::thread::sleep(Duration::from_millis(600));
                    }
                    bot.spawn_flash_action(
                        "joinMap",
                        vec![
                            FlashArg::from(arg),
                            FlashArg::from("Enter"),
                            FlashArg::from("Spawn"),
                        ],
                    );
                });
        }
        PartyCommand::Join(arg) => {
            bot.spawn_flash_action(
                "joinMap",
                vec![
                    FlashArg::from(arg),
                    FlashArg::from("Enter"),
                    FlashArg::from("Spawn"),
                ],
            );
        }
        PartyCommand::Acc(arg) => {
            let bot = Arc::clone(bot);
            let _ = std::thread::Builder::new()
                .name("maid-party-acc".into())
                .spawn(move || {
                    let Some(flash) = bot.flash() else {
                        return;
                    };
                    let ids = quest_ids(&arg);
                    if ids.is_empty() {
                        return;
                    }
                    let active = AtomicBool::new(true);
                    crate::commands::quest::accept_quest_ids_first(&bot, &flash, &active, &ids);
                });
        }
        PartyCommand::TurnIn(arg) => {
            let bot = Arc::clone(bot);
            let _ = std::thread::Builder::new()
                .name("maid-party-turnin".into())
                .spawn(move || {
                    let Some(flash) = bot.flash() else {
                        return;
                    };
                    let active = AtomicBool::new(true);
                    for id in quest_ids(&arg) {
                        if !bot.is_logged_in() {
                            break;
                        }
                        crate::commands::quest::complete_quest_direct(
                            &bot, &flash, &active, id, -1, 1, false, 0,
                        );
                    }
                });
        }
        PartyCommand::Target(arg) => {
            bot.maid.set_follow_target(&arg);
            bot.logs.push_debug(format!(
                "[Follower] The leader moved the follow target to \"{}\"",
                plain_capped(&arg, MAX_NOTE_NAME_CHARS)
            ));
        }
        PartyCommand::Stop => bot.maid.stop(bot),
    }
}

fn quest_ids(arg: &str) -> Vec<i32> {
    arg.split(',')
        .filter_map(|s| s.trim().parse::<i32>().ok())
        .filter(|&id| id > 0)
        .collect()
}

#[cfg(test)]
#[path = "party_tests.rs"]
mod tests;
