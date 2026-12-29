//! `session.relogin`: logs the shown tab out and back in on the character it played last.
//!
//! - The login the game already holds is used. No password, account name or character name comes
//!   in, goes out or is logged here.
//! - The login itself is `engine::relogin`'s, with all its waits, its count of failed tries and
//!   its stop on a ban. The count is never cleared here.
//! - Its permit is for the character this tab played last. Another one that comes in is logged
//!   out again.

use super::permit::{IssuedBy, Issue, Permit, Right, Rights, Ticket};
use super::protocol::{ControlError, ErrorCode};
use crate::engine::relogin::{self, NoRoute, Return};
use crate::flash::Flash;
use crate::Bot;
use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

/// How long the game may take to log out.
const LOGOUT_LIMIT: Duration = Duration::from_secs(10);
/// How long a tab stays watched after a login was undone: one on its way could still come in.
const LATE_LOGIN: Duration = Duration::from_secs(5);
/// How often a login that must not stay is logged out.
const LOGOUTS: u32 = 3;

const RUNNING: &str = "A bot or script is running on this tab. Stop it before logging in again.";
const NO_ROUTE: &str = "The proxy route is not ready, so no login went out. The owner can see why in the app.";

fn refused(why: impl Into<String>) -> ControlError {
    ControlError::new(ErrorCode::Refused, why)
}

fn something_runs(bot: &Arc<Bot>) -> bool {
    bot.runner.is_running()
        || bot.auto_attack.is_running()
        || bot.maid.is_running()
        || crate::script_library::skua::cs_running(bot)
}

fn is_in(bot: &Bot, flash: &Flash) -> bool {
    bot.is_logged_in() || flash.call_bool("isLoggedIn", &[]).unwrap_or(false)
}

/// What the host said to `logout` (`Player.Logout` in the host movie). The host answers `true`
/// or one of its own codes, never the game's words; the reasons here are made from that code.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LogoutAnswer {
    /// Taken, or no clear answer (an older host movie, or the call did not get through): wait
    /// for the game to leave, as before.
    Taken,
    /// Nothing will log out (the game is not loaded, or has no logout to call): said at once.
    Refused(String),
    /// The game threw while logging out. It may have logged out all the same, so this is waited
    /// on like `Taken`; the reason is only given when the game did not leave.
    Threw(String),
}

/// Asks the game to log out.
pub(crate) fn ask_logout(flash: &Flash) -> LogoutAnswer {
    flash.call_str("logout", &[]).map_or(LogoutAnswer::Taken, |answer| read_logout(&answer))
}

/// Reads the host's answer to `logout`.
pub(crate) fn read_logout(answer: &str) -> LogoutAnswer {
    let code = answer.trim().trim_matches('"');
    match code {
        _ if code.is_empty() || code.eq_ignore_ascii_case("true") => LogoutAnswer::Taken,
        "no-game" => LogoutAnswer::Refused("the game is not loaded".into()),
        "no-logout" => LogoutAnswer::Refused("the game has no logout to call on this screen".into()),
        _ => LogoutAnswer::Threw(match code.strip_prefix("error:") {
            Some(id) if !id.is_empty() && id.len() <= 6 && id.bytes().all(|b| b.is_ascii_digit()) => {
                format!("the game raised error #{id}")
            }
            _ if code.starts_with("error") => "the game raised an error".into(),
            _ => "the game said no".into(),
        }),
    }
}

/// Why logging out did not end with the tab out.
enum NotOut {
    /// The host said nothing will log out.
    Refused(String),
    /// Still in after `LOGOUT_LIMIT`, or `go_on` said no; with why, when the game threw.
    Waited(Option<String>),
}

/// Logs out and waits until the game says so.
fn log_out(bot: &Bot, flash: &Flash, go_on: &dyn Fn() -> bool) -> Result<(), NotOut> {
    let threw = match ask_logout(flash) {
        LogoutAnswer::Refused(why) => return Err(NotOut::Refused(why)),
        LogoutAnswer::Threw(why) => Some(why),
        LogoutAnswer::Taken => None,
    };
    if relogin::poll(go_on, LOGOUT_LIMIT, || !is_in(bot, flash)) == Some(true) {
        Ok(())
    } else {
        Err(NotOut::Waited(threw))
    }
}

/// Undoes a login that must not stay, also one that comes in late.
fn undo_login(bot: &Bot, flash: &Flash, go_on: &dyn Fn() -> bool) -> bool {
    (0..LOGOUTS).any(|_| {
        log_out(bot, flash, go_on).is_ok() && relogin::poll(go_on, LATE_LOGIN, || is_in(bot, flash)) == Some(false)
    })
}

/// Logs the tab out and back in, and gives the server it is on once the map is loaded.
///
/// `ticket` is taken before the caller reads whether AI Control is on. `connected` says no once
/// the caller is gone, cancelled or out of time. The owner sees a log line however it ends.
pub fn relog(
    bot: &Arc<Bot>,
    by: IssuedBy,
    ticket: Ticket,
    server: Option<&str>,
    connected: &dyn Fn() -> bool,
) -> Result<String, ControlError> {
    let result = check_and_relog(bot, by, ticket, server, connected);
    match &result {
        Ok(server) => bot.logs.push_script(format!("[AI Control] Logged in again on `{server}`")),
        Err(why) => bot.logs.push_script(format!("[AI Control] Not logged in again: {}", why.message)),
    }
    result
}

fn check_and_relog(
    bot: &Arc<Bot>,
    by: IssuedBy,
    ticket: Ticket,
    server: Option<&str>,
    connected: &dyn Fn() -> bool,
) -> Result<String, ControlError> {
    let Some(flash) = bot.flash() else {
        return Err(ControlError::new(ErrorCode::NoGame, "The game is not loaded on this tab."));
    };
    if something_runs(bot) {
        return Err(refused(RUNNING));
    }
    if bot.is_auto_login_active() {
        return Err(ControlError::new(ErrorCode::Busy, "The app is already logging this tab in."));
    }
    let Some(_claim) = bot.relogin.claim() else {
        return Err(ControlError::new(ErrorCode::Busy, "This tab is already logging in again."));
    };
    let Some(player) = bot.relogin.last_player() else {
        return Err(ControlError::new(
            ErrorCode::NotLoggedIn,
            "No character has played on this tab since the app started. Ask the owner to log in.",
        ));
    };
    if let Some(why) = not_allowed(bot) {
        return Err(why);
    }
    let issue = Issue {
        ticket,
        run_id: "session.relogin",
        keys: &[],
        account: Some(&player),
        by,
        rights: Rights::of(&[Right::Login]),
    };
    let permit = Permit::issue(issue).map_err(|_| switched_off())?;
    // While the character is still in, so its name is cut from anything the game says later.
    bot.relogin.names(bot);
    bot.logs.push_script("[AI Control] An AI asked to log this tab out and back in");

    let sent_before = bot.relogin.logins_sent();
    let ended = log_out_and_in(bot, &flash, server.unwrap_or_default(), connected, &permit);
    let result = ended.inspect_err(|_why| {
        let sent = bot.relogin.logins_sent() != sent_before;
        // A run the owner started meanwhile keeps the login, unless it is the wrong character's.
        let stays = || !permit.is_over() && something_runs(bot);
        if sent && !stays() && !undo_login(bot, &flash, &|| !bot.is_shut_down() && !stays()) && !stays() {
            bot.logs.push_script("[AI Control] The game did not log out again. Look at this tab and log it out by hand");
        }
    });
    permit.end();
    result
}

fn switched_off() -> ControlError {
    ControlError::new(ErrorCode::Stopped, "AI Control was turned off, so the login was stopped.")
}

/// Why nothing may log in now. The game's own words stay with the owner.
fn not_allowed(bot: &Bot) -> Option<ControlError> {
    if bot.relogin.blocked().is_some() {
        return Some(refused("The game refused this account, so nothing logs in again until the owner does."));
    }
    bot.relogin.gives_up().map(|_| {
        refused(
            "Too many logins in a row failed on this tab, so no more go out. \
             The count starts over when the owner starts a bot or script.",
        )
    })
}

fn log_out_and_in(
    bot: &Arc<Bot>,
    flash: &Flash,
    server: &str,
    connected: &dyn Fn() -> bool,
    permit: &Permit,
) -> Result<String, ControlError> {
    // Once it said no it stays no, so a run that starts and stops in between still ends this.
    let (on, ran) = (Cell::new(true), Cell::new(false));
    let go_on = || {
        ran.set(ran.get() || something_runs(bot));
        on.set(on.get() && !ran.get() && connected() && !bot.is_shut_down());
        on.get()
    };
    let wanted = || go_on() && permit.ask_login().is_ok();
    let stopped = || {
        if let Some(why) = bot.relogin.blocked().and_then(|_| not_allowed(bot)) {
            Some(why)
        } else if permit.ask_login().is_err() {
            Some(switched_off())
        } else if ran.get() {
            Some(refused("A bot or script was started on this tab, so the login was stopped."))
        } else if !on.get() {
            Some(ControlError::new(ErrorCode::Cancelled, "The login was stopped."))
        } else {
            None
        }
    };

    // Asked before logging out: without a route the character stays in the game.
    match relogin::hold_route(bot, &go_on, permit, &mut 0) {
        Ok(_) => {}
        Err(NoRoute::Refused(_)) => return Err(refused(NO_ROUTE)),
        Err(NoRoute::Stopped) => return Err(stopped().unwrap_or_else(|| refused(NO_ROUTE))),
    }
    if !wanted() {
        return Err(stopped().unwrap_or_else(switched_off));
    }
    if is_in(bot, flash) {
        match log_out(bot, flash, &wanted) {
            Ok(()) => {}
            // Said at once, and no login goes out.
            Err(NotOut::Refused(why)) => {
                return Err(ControlError::new(ErrorCode::GameError, format!("Logout failed: {why}.")));
            }
            Err(NotOut::Waited(threw)) => {
                return Err(stopped().unwrap_or_else(|| match threw {
                    Some(why) => ControlError::new(ErrorCode::GameError, format!("Logout failed: {why}.")),
                    None => ControlError::new(ErrorCode::GameError, "The game did not log out."),
                }));
            }
        }
    }

    let why = match relogin::bring_back_once(bot, server, Duration::ZERO, &go_on, permit) {
        Return::Back => {
            let now = bot.read_player(|p| p.server.trim().to_string());
            let named = Some(server.trim().to_string());
            let on = [Some(now), named, bot.relogin.last_server()].into_iter().flatten().find(|s| !s.is_empty());
            return Ok(relogin::shown_server(&on.unwrap_or_else(|| "the last server".into())));
        }
        Return::Stopped => None,
        Return::GaveUp(why) => Some(why),
    };
    if permit.is_over() {
        return Err(refused("A different character came in, not the one this tab played last. Ask the owner to log in."));
    }
    if let Some(ended) = stopped() {
        return Err(ended);
    }
    Err(match why {
        // The reason of a try that was counted names the server at most.
        Some(why) if bot.relogin.failed_with(&why) => ControlError::new(ErrorCode::GameError, why),
        _ => not_allowed(bot).unwrap_or_else(|| refused(NO_ROUTE)),
    })
}

#[cfg(test)]
#[path = "relogin_cmd_tests.rs"]
mod tests;
