//! Logging in again after the game was left: one rule for every kind of run.
//!
//! - [`bring_back`] is the whole rule for a run that lost the game (a lost connection, a restart,
//!   a full server, a failed login): it waits, tries, and after [`TRIES`] failed tries says why
//!   the run ends. A `.gbot` run and a quest chain use it, and a C# run can call it the same way:
//!   the count lives in the tab ([`Relogin`]), so whatever runs there shares it.
//! - [`log_in`] is one try. Recovery uses it with its own three tries.
//! - [`Relogin::block`] is the end of it: once the game says the account is banned or disabled,
//!   nothing here logs in until the owner has.
//!
//! A caller passes `go_on`, which is read at least every 50 ms while waiting: once it says no
//! (Stop, a pause, auto relogin turned off) no login is sent. No password, account name or login
//! message is ever logged or kept here.

use crate::Bot;
use crate::control::permit::{Denied, Permit};
use crate::engine::run_record::Scrubber;
use crate::flash::Flash;
use crate::host::{BotError, FlashArg, FlashHost};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Failed tries before a run gives up.
pub const TRIES: u32 = 5;
/// The wait before the first try.
pub const FIRST_WAIT: Duration = Duration::from_secs(10);
/// The wait before the first try when the server kicked the player.
pub const KICKED_WAIT: Duration = Duration::from_secs(20);
/// The wait after the first failed try, and what each further one adds.
pub const RETRY_WAIT: Duration = Duration::from_secs(10);
pub const RETRY_MORE: Duration = Duration::from_secs(3);
/// The random extra on every login wait, in ms, so several tabs do not log in at one moment.
pub const EXTRA_MS: std::ops::RangeInclusive<u64> = 400..=1000;
/// How long the game may keep the login button away after a kick.
const KICK_LIMIT: Duration = Duration::from_secs(65);
/// A login lost again sooner than this did not hold: it counts as a failed try.
pub const HELD: Duration = Duration::from_secs(60);
/// A server with this many places left, or fewer, counts as full.
pub const PLACES_LEFT: i64 = 10;
/// How the windows show the choice of a script that names no server.
pub const LAST_SERVER: &str = "Last server joined";
/// The most of the game's own words that is shown.
const SHOWN: usize = 200;

/// The wait before the next try, after `failed` tries, without the random extra. A kick waits at
/// least [`KICKED_WAIT`], whichever try it is seen on.
pub fn wait_after(failed: u32, kicked: bool) -> Duration {
    let wait = match failed {
        0 => FIRST_WAIT,
        n => RETRY_WAIT + RETRY_MORE * (n - 1),
    };
    if kicked { wait.max(KICKED_WAIT) } else { wait }
}

/// A recovery relog's wait before try `n` (from 1): 10 s, then 10 and 20 s; after a kick at
/// least [`KICKED_WAIT`].
pub fn recovery_wait(n: u32, kicked: bool) -> Duration {
    let wait = FIRST_WAIT * n.saturating_sub(1).max(1);
    if kicked { wait.max(KICKED_WAIT) } else { wait }
}

/// A new random extra within [`EXTRA_MS`].
pub fn extra() -> Duration {
    use std::hash::{BuildHasher, RandomState};
    let span = EXTRA_MS.end() - EXTRA_MS.start() + 1;
    Duration::from_millis(EXTRA_MS.start() + RandomState::new().hash_one(0u8) % span)
}

#[derive(Default)]
struct Tries {
    failed: u32,
    last_why: String,
    /// When the last login got into the game.
    in_since: Option<Instant>,
}

/// What a tab knows about logging in again.
#[derive(Default)]
pub struct Relogin {
    tries: Mutex<Tries>,
    /// The game's words when it said the account is banned or disabled.
    blocked: Mutex<Option<String>>,
    /// The server refused the login now going on while it entered the world.
    refused: std::sync::atomic::AtomicBool,
    /// The server kicked the player and no login has gone out since: the next one waits
    /// [`KICKED_WAIT`], also when a pause comes between.
    kicked: std::sync::atomic::AtomicBool,
    /// The tab's game, for the one call only this file makes.
    game: Mutex<Option<Arc<dyn FlashHost>>>,
    /// The names to cut from the game's words: the login screen no longer says who is playing.
    names: Arc<Mutex<Names>>,
    /// The server this tab was seen on last.
    last_server: Mutex<String>,
    /// The character this tab was seen playing last. Kept in memory for [`crate::control::relogin_cmd`]
    /// and never shown.
    last_player: Mutex<String>,
    /// A login asked for through AI Control is going on. `last_player` stands still meanwhile.
    claimed: std::sync::atomic::AtomicBool,
    /// How many logins this file has sent.
    went_out: std::sync::atomic::AtomicU32,
    /// The proxy gate a test stands in for the app's. Without one every route is trusted.
    #[cfg(test)]
    gate: Mutex<Option<Arc<crate::privacy::Gate>>>,
}

/// One login asked for through AI Control, from its start to its end.
pub(crate) struct Claim<'a>(&'a Relogin);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.claimed.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Every name a tab was seen playing as, and what else is cut from the words that are shown.
#[derive(Clone, Debug, Default)]
pub struct Names {
    scrub: Scrubber,
    /// Lowercase.
    players: Vec<String>,
}

impl Names {
    fn see(&mut self, bot: &Bot) {
        self.scrub.merge(&Scrubber::for_bot(bot));
        self.see_player(&bot.read_player(|p| p.username.clone()));
    }

    fn see_player(&mut self, name: &str) {
        self.scrub.add_name(name);
        let player = name.trim().to_lowercase();
        if !player.is_empty() && !self.players.contains(&player) {
            self.players.push(player);
        }
    }
}

impl Relogin {
    /// The owner started a run: its tries are counted from none.
    pub fn begin_run(&self, bot: &Bot) {
        *self.tries.lock() = Tries::default();
        self.names(bot);
        self.see_server(bot);
    }

    /// Remembers the server the tab is on, and who plays there. The game says a server only while
    /// it is logged in.
    pub(crate) fn see_server(&self, bot: &Bot) {
        bot.read_player(|p| {
            let (server, mut last) = (p.server.trim(), self.last_server.lock());
            if !server.is_empty() && *last != server {
                *last = server.to_string();
            }
            let (player, mut last) = (p.username.trim(), self.last_player.lock());
            let claimed = self.claimed.load(std::sync::atomic::Ordering::Acquire);
            if !server.is_empty() && !player.is_empty() && !claimed && *last != player {
                *last = player.to_string();
            }
        });
    }

    /// Takes the tab for one login asked for through AI Control. `None` while another has it.
    pub(crate) fn claim(&self) -> Option<Claim<'_>> {
        (!self.claimed.swap(true, std::sync::atomic::Ordering::AcqRel)).then_some(Claim(self))
    }

    /// The character this tab played last, if any since the app started.
    pub(crate) fn last_player(&self) -> Option<String> {
        Some(self.last_player.lock().clone()).filter(|p| !p.is_empty())
    }

    /// The server this tab was on last, if known.
    pub(crate) fn last_server(&self) -> Option<String> {
        Some(self.last_server.lock().clone()).filter(|s| !s.is_empty())
    }

    /// How many logins went out so far.
    pub(crate) fn logins_sent(&self) -> u32 {
        self.went_out.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Whether `why` is how the last counted try failed.
    pub(crate) fn failed_with(&self, why: &str) -> bool {
        self.tries.lock().last_why == why
    }

    pub(crate) fn set_game(&self, game: Option<Arc<dyn FlashHost>>) {
        *self.game.lock() = game;
    }

    /// `game` as everyone who calls it through the tab gets it.
    pub(crate) fn guard(&self, game: Arc<dyn FlashHost>) -> LoginGuard {
        LoginGuard { game, names: self.names.clone() }
    }

    fn game(&self) -> Option<Arc<dyn FlashHost>> {
        self.game.lock().clone()
    }

    /// Every name this tab was seen playing as.
    pub fn names(&self, bot: &Bot) -> Names {
        let mut names = self.names.lock();
        names.see(bot);
        names.clone()
    }

    /// Tries that failed since a login last held.
    pub fn failed_tries(&self) -> u32 {
        self.tries.lock().failed
    }

    /// The game was left at `now`: a login that held for [`HELD`] clears the count, and one that
    /// did not counts as a failed try.
    fn note_left(&self, now: Instant) {
        let mut t = self.tries.lock();
        if let Some(since) = t.in_since.take() {
            if now.saturating_duration_since(since) >= HELD {
                *t = Tries::default();
            } else {
                t.failed += 1;
                t.last_why = "The login did not hold".into();
            }
        }
    }

    fn note_failed(&self, why: String) {
        let mut t = self.tries.lock();
        t.failed += 1;
        t.last_why = why;
    }

    fn note_in(&self, now: Instant) {
        self.tries.lock().in_since = Some(now);
    }

    /// Why no further try is made, if so.
    pub(crate) fn gives_up(&self) -> Option<String> {
        let t = self.tries.lock();
        (t.failed >= TRIES).then(|| {
            format!("Could not log in again after {TRIES} tries. The last one: {}.", t.last_why.trim_end_matches('.'))
        })
    }

    /// The game said the account is banned or disabled: nothing logs in until [`Self::allow`].
    pub fn block(&self, words: &str) {
        *self.blocked.lock() = Some(words.to_string());
    }

    /// The owner logged in, or asked for a login.
    pub fn allow(&self) {
        *self.blocked.lock() = None;
        self.refused.store(false, std::sync::atomic::Ordering::Release);
        self.login_goes_out();
    }

    /// Whether the player was kicked since the last login, looking at the game as well.
    fn kicked(&self, flash: Option<&Flash>) -> bool {
        use std::sync::atomic::Ordering;
        if flash.is_some_and(is_kicked) {
            self.kicked.store(true, Ordering::Release);
        }
        self.kicked.load(Ordering::Acquire)
    }

    fn login_goes_out(&self) {
        self.kicked.store(false, std::sync::atomic::Ordering::Release);
    }

    /// Why nothing may log in now, in plain words with the game's own.
    pub fn blocked(&self) -> Option<String> {
        self.blocked.lock().as_deref().map(blocked_reason)
    }

    /// The server refused the login while it entered the world.
    pub fn note_refused(&self) {
        self.refused.store(true, std::sync::atomic::Ordering::Release);
    }

    fn take_refused(&self) -> bool {
        self.refused.swap(false, std::sync::atomic::Ordering::AcqRel)
    }
}

/// The route held for one login nobody watches. [`log_in`] takes it, so no caller can send a
/// login without having asked [`hold_route`] first.
#[cfg(not(test))]
pub type HeldRoute = crate::privacy::UnattendedRoute;
#[cfg(test)]
pub type HeldRoute = Option<crate::privacy::UnattendedRoute>;

/// Why [`hold_route`] gave no route.
pub enum NoRoute {
    /// It will not clear, or did not clear within [`ROUTE_LIMIT`]: the reason to show.
    Refused(String),
    /// `go_on`, the permit or a ban ended the wait: the caller looks which.
    Stopped,
}

/// Takes the route for a login nobody watches, waiting out a refusal that can clear on its own.
/// `waits` is counted by the caller over all its tries, so a route that keeps failing and
/// clearing can't go on for ever.
pub fn hold_route(bot: &Bot, go_on: &dyn Fn() -> bool, permit: &Permit, waits: &mut u64) -> Result<HeldRoute, NoRoute> {
    loop {
        match bot.relogin.unattended_route() {
            Ok(route) => return Ok(route),
            Err(why) if !why.can_clear || *waits >= ROUTE_LIMIT.as_secs() => {
                bot.logs.push_debug(format!("[AutoRelogin] No login: {why}"));
                return Err(NoRoute::Refused(why.why));
            }
            Err(why) if *waits == 0 => bot.logs.push_debug(format!("[AutoRelogin] Waiting: {why}")),
            Err(_) => {}
        }
        *waits += 1;
        let wanted = || go_on() && permit.ask_login().is_ok() && bot.relogin.blocked().is_none();
        if !wait_while(&wanted, || ROUTE_POLL) {
            return Err(NoRoute::Stopped);
        }
    }
}

impl Relogin {
    /// The route every login nobody watches takes first and keeps until it is done: the relay
    /// checks who runs the proxy for as long as it is held. `Err` is why no login goes out, and
    /// whether that can still clear.
    #[cfg(not(test))]
    fn unattended_route(&self) -> Result<crate::privacy::UnattendedRoute, crate::privacy::RouteRefusal> {
        crate::privacy::unattended_login_route()
    }

    /// Puts `gate` in the place of the app's.
    #[cfg(test)]
    pub(crate) fn stand_in_gate(&self, gate: Arc<crate::privacy::Gate>) {
        *self.gate.lock() = Some(gate);
    }

    #[cfg(test)]
    fn unattended_route(&self) -> Result<Option<crate::privacy::UnattendedRoute>, crate::privacy::RouteRefusal> {
        self.gate.lock().as_ref().map(|gate| gate.hold_unattended_route()).transpose()
    }
}

/// The reason shown for a refused account.
pub fn blocked_reason(words: &str) -> String {
    format!("The game refused the login: \"{words}\". BeastQuest will not log in again until you do.")
}

/// The game's words when `text` says the account is banned or disabled, cleaned of names. They are
/// looked for in the text as the game sent it, before any name is cut from it, so a name that is
/// a part of "banned" hides nothing; a name that is the word itself is passed over.
pub fn ban_words(text: &str, names: &Names) -> Option<String> {
    says_refused(&no_markup(text), &names.players).then(|| plain(text, names))
}

/// Words that name what "disabled" is said of.
const ACCOUNT: [&str; 4] = ["account", "accounts", "login", "logins"];
const NOT_ACCOUNT: [&str; 12] = [
    "chat", "trade", "trades", "trading", "whisper", "whispers", "message", "messages", "party", "guild", "pvp", "feature",
];
/// What stands right before "banned" when it is said of someone, and not a name.
const SAID_OF: [&str; 9] =
    ["is", "are", "was", "were", "be", "been", "account", "permanently", "temporarily"];

/// Whether `text` has the whole word "banned", or "disabled" said of an account or a login.
fn says_refused(text: &str, players: &[String]) -> bool {
    // Every word in lowercase, with the number of its sentence.
    let (mut words, mut word, mut sentence): (Vec<(String, usize)>, _, _) = (Vec::new(), String::new(), 0);
    for c in text.chars().filter(|c| !is_hidden(*c)).chain(['.']) {
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
            continue;
        }
        if !word.is_empty() {
            words.push((std::mem::take(&mut word), sentence));
        }
        sentence += usize::from(matches!(c, '.' | '!' | '?' | ';' | '\n' | '\r'));
    }

    let mut is_name = vec![false; words.len()];
    for player in players {
        let name: Vec<&str> = player.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        if name.is_empty() {
            continue;
        }
        for at in 0..(words.len() + 1).saturating_sub(name.len()) {
            let said_of = name.len() == 1 && at > 0 && SAID_OF.contains(&words[at - 1].0.as_str());
            if !said_of && name.iter().zip(&words[at..]).all(|(n, (w, _))| n == w) {
                is_name[at..at + name.len()].fill(true);
            }
        }
    }

    // What the word at `i` says is disabled, when it is one of the things known here.
    let about = |i: usize| -> Option<bool> {
        let (word, _) = words.get(i).filter(|_| !is_name[i])?;
        let word = word.as_str();
        if ACCOUNT.contains(&word) { Some(true) } else { NOT_ACCOUNT.contains(&word).then_some(false) }
    };
    // For each word, what the nearest known subject after it in its sentence says.
    let mut after: Vec<Option<bool>> = vec![None; words.len()];
    for i in (0..words.len().saturating_sub(1)).rev() {
        if words[i].1 == words[i + 1].1 {
            after[i] = about(i + 1).or(after[i + 1]);
        }
    }
    let (mut before, mut sentence) = (None, 0);
    for (i, (word, at)) in words.iter().enumerate() {
        if *at != sentence {
            (before, sentence) = (None, *at);
        }
        if !is_name[i] {
            match word.as_str() {
                "banned" => return true,
                // The nearest known subject in the whole sentence, first before the word, then after.
                "disabled" if before.or(after[i]) == Some(true) => return true,
                _ => {}
            }
        }
        before = about(i).or(before);
    }
    false
}

/// Characters that show nothing and could split a word.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{AD}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// Game text as it may be shown: one line, no markup, no account name, at most [`SHOWN`] long.
pub fn plain(text: &str, names: &Names) -> String {
    let one_line = no_markup(text).split_whitespace().collect::<Vec<_>>().join(" ");
    names.scrub.clean(&one_line, SHOWN)
}

fn no_markup(text: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if in_tag => {}
            '"' => out.push('\''),
            c => out.push(c),
        }
    }
    out
}

/// The host SWF's call for the message on the login screen.
const LOGIN_MESSAGE: &str = "loginMessage";

/// Stands before the game for everyone who calls it through the tab (control clients, plugins,
/// scripts, the app's windows).
///
/// - It refuses [`LOGIN_MESSAGE`]: only [`refused_on_screen`] reads it, from the game itself.
/// - It adds the name a login is made with to the names to cut, before the login is sent: a
///   refusal comes before the game says who is playing. The name stays in memory, like the others.
pub(crate) struct LoginGuard {
    game: Arc<dyn FlashHost>,
    names: Arc<Mutex<Names>>,
}

/// The name in a call that logs in, or that fills in the login form.
fn login_name<'a>(call: &str, args: &'a [FlashArg]) -> Option<&'a str> {
    match (call, args) {
        ("login", [FlashArg::String(name), ..]) => Some(name),
        ("setGameObject", [FlashArg::String(path), FlashArg::String(name), ..]) if path == "mcLogin.ni.text" => Some(name),
        _ => None,
    }
}

impl FlashHost for LoginGuard {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        if name == LOGIN_MESSAGE {
            return Err(BotError::FlashCall(name.into(), "blocked: only the app's own relogin reads the login screen".into()));
        }
        if let Some(player) = login_name(name, args) {
            self.names.lock().see_player(player);
        }
        self.game.call(name, args)
    }
}

/// Stops everything when the login screen says the account is banned or disabled.
fn refused_on_screen(bot: &Arc<Bot>) -> bool {
    let Some(text) = bot.relogin.game().and_then(|game| game.call(LOGIN_MESSAGE, &[]).ok()) else {
        return false;
    };
    let names = bot.relogin.names(bot);
    let Some(words) = text.lines().find_map(|line| ban_words(line, &names)) else {
        return false;
    };
    bot.account_refused(&words);
    true
}

/// How one login ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Login {
    /// In the game, with the map loaded.
    Back,
    /// `go_on` said no, or the account is refused, before a login was sent.
    Stopped,
    /// The same after the login was sent: it counts as a try.
    CutShort,
    Failed(String),
}

/// How a run that lost the game goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Return {
    Back,
    /// `go_on` said no. The count is kept: calling again goes on from here.
    Stopped,
    /// The run ends, with the reason.
    GaveUp(String),
}

/// The longest one return to the game waits, in all, for a proxy route that can still clear.
const ROUTE_LIMIT: Duration = Duration::from_secs(10 * 60);
/// How often the route is asked for while it waits.
const ROUTE_POLL: Duration = Duration::from_secs(1);

/// Real waits, or a small part of them in tests.
fn paced(wait: Duration) -> Duration {
    if cfg!(test) { wait / 1000 } else { wait }
}

#[cfg(test)]
thread_local! {
    /// The full length of every wait this thread sat out, before [`paced`].
    static WAITED: std::cell::RefCell<Vec<Duration>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Waits `length` (asked again each time, so it may grow), ending early with `false` once
/// `go_on` says no.
pub(crate) fn wait_while(go_on: &dyn Fn() -> bool, mut length: impl FnMut() -> Duration) -> bool {
    let start = crate::clock::now();
    loop {
        if !go_on() {
            return false;
        }
        let whole = length();
        let left = paced(whole).saturating_sub(crate::clock::since(start));
        if left.is_zero() {
            #[cfg(test)]
            WAITED.with_borrow_mut(|w| w.push(whole));
            return true;
        }
        crate::clock::sleep(left.min(Duration::from_millis(50)));
    }
}

/// Polls `done` every half second for at most `limit`. `None` once `go_on` says no.
pub(crate) fn poll(go_on: &dyn Fn() -> bool, limit: Duration, mut done: impl FnMut() -> bool) -> Option<bool> {
    let half = Duration::from_millis(500);
    for _ in 0..limit.as_millis() / half.as_millis() {
        if !go_on() {
            return None;
        }
        if done() {
            return Some(true);
        }
        if !wait_while(go_on, || half) {
            return None;
        }
    }
    go_on().then_some(false)
}

/// Which failed try ends [`bring_back_by`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum EndsOn {
    /// The last of [`TRIES`].
    UsedUp,
    /// One the server refused.
    Refusal,
    /// Any.
    First,
}

/// Brings a run back into the game after it was left: waits and tries by the shared rule until
/// it is in, `go_on` says no, or the tries are used up. Joins only `server`, or with an empty
/// name the server joined last. `settle` is the script's own wait after a login.
pub fn bring_back(
    bot: &Arc<Bot>,
    server: &str,
    settle: Duration,
    go_on: &dyn Fn() -> bool,
    permit: &Permit,
) -> Return {
    bring_back_by(bot, server, settle, go_on, permit, EndsOn::UsedUp)
}

/// [`bring_back`], but a login the server refuses ends it at once, with no second try.
pub fn bring_back_unless_refused(
    bot: &Arc<Bot>,
    server: &str,
    settle: Duration,
    go_on: &dyn Fn() -> bool,
    permit: &Permit,
) -> Return {
    bring_back_by(bot, server, settle, go_on, permit, EndsOn::Refusal)
}

/// [`bring_back`] with one try. A failed one is counted with the others, so calling this again
/// and again stops after [`TRIES`] too.
pub(crate) fn bring_back_once(
    bot: &Arc<Bot>,
    server: &str,
    settle: Duration,
    go_on: &dyn Fn() -> bool,
    permit: &Permit,
) -> Return {
    bring_back_by(bot, server, settle, go_on, permit, EndsOn::First)
}

fn bring_back_by(
    bot: &Arc<Bot>,
    server: &str,
    settle: Duration,
    go_on: &dyn Fn() -> bool,
    permit: &Permit,
    ends_on: EndsOn,
) -> Return {
    bot.relogin.note_left(crate::clock::now());
    bot.relogin.see_server(bot);
    // Counted over every try, so a route that keeps failing and clearing can't go on for ever.
    let mut route_waits = 0;
    'tries: loop {
        refused_on_screen(bot);
        if let Some(why) = bot.relogin.blocked().or_else(|| bot.relogin.gives_up()) {
            return Return::GaveUp(why);
        }
        if !go_on() {
            return Return::Stopped;
        }
        if let Err(why) = permit.ask_login() {
            return Return::GaveUp(why.to_string());
        }
        let failed = bot.relogin.failed_tries();
        let extra = extra();
        bot.logs.push_debug(format!(
            "[AutoRelogin] Try {} of {TRIES} in {} s",
            failed + 1,
            wait_after(failed, false).as_secs()
        ));
        let waited = wait_while(&|| go_on() && !bot.is_logged_in() && bot.relogin.blocked().is_none(), || {
            // The login screen may show the kick a moment after the connection went.
            wait_after(failed, bot.relogin.kicked(bot.flash().as_ref())) + extra
        });
        if waited || bot.is_logged_in() {
            // Held until this try is over, so the server connection is made under it too.
            let route = match hold_route(bot, go_on, permit, &mut route_waits) {
                Ok(route) => route,
                Err(NoRoute::Refused(why)) => return Return::GaveUp(why),
                // The top of the loop tells why.
                Err(NoRoute::Stopped) => continue 'tries,
            };
            let mut refused = false;
            match log_in_noting(bot, server, settle, go_on, permit, &route, &mut refused) {
                Login::Back => return Return::Back,
                // Stop, a pause or a ban: the top of the loop tells which.
                Login::Stopped => {}
                Login::CutShort => {
                    let why = "The login was cut short";
                    bot.relogin.note_failed(why.into());
                    if ends_on == EndsOn::First {
                        return Return::GaveUp(why.into());
                    }
                }
                // Another character came back, or the run was ended.
                Login::Failed(why) if permit.is_over() => return Return::GaveUp(why),
                Login::Failed(why) => {
                    bot.relogin.note_failed(why.clone());
                    if ends_on == EndsOn::First || (refused && ends_on == EndsOn::Refusal) {
                        return Return::GaveUp(why);
                    }
                }
            }
        }
    }
}

/// Waits before a recovery relog's try `n`; `false` once `go_on` says no.
pub fn wait_for_recovery(bot: &Bot, n: u32, go_on: &dyn Fn() -> bool) -> bool {
    let extra = extra();
    wait_while(go_on, || recovery_wait(n, bot.relogin.kicked(bot.flash().as_ref())) + extra)
}

/// How long the character's name may take to arrive once the map is loaded.
const NAME_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

fn is_kicked(flash: &Flash) -> bool {
    flash.call_bool("isTemporarilyKicked", &[]).unwrap_or(false)
}

/// Why the host SWF's `connectServer` did not join `server`, or `None` when it is connecting.
/// The SWF never edits the server list (`host/as3/grimoire/game/AutoRelogin.as`, `Connect`):
/// it answers "connecting", "full", "offline" or "missing".
pub(crate) fn server_join_refusal(answer: &str, server: &str) -> Option<String> {
    let shown = shown_server(server);
    match answer.trim().trim_matches('"') {
        "connecting" => None,
        "full" => Some(format!("Server `{shown}` is full, so it was not joined")),
        "offline" => Some(format!("Server `{shown}` is offline, so it was not joined")),
        _ => Some(format!("Server `{shown}` is not in the server list, so nothing was joined")),
    }
}

pub(crate) fn shown_server(server: &str) -> String {
    server.chars().filter(|c| !c.is_control()).take(40).collect()
}

fn game_object(flash: &Flash, path: &str) -> Option<serde_json::Value> {
    serde_json::from_str(&flash.call_str("getGameObject", &[FlashArg::from(path)]).ok()?).ok()
}

/// The server to join: the one named, or else the one this tab was last seen on. The game's own
/// note comes after that: it is set before a join, so after a failed one it names a server the
/// player never was on. Artix only when there was none.
fn server_to_join(bot: &Bot, flash: &Flash, named: &str) -> String {
    let some = |name: &str| Some(name.trim().to_string()).filter(|n| !n.is_empty());
    some(named)
        .or_else(|| some(&bot.relogin.last_server.lock()))
        .or_else(|| some(game_object(flash, "objServerInfo")?["sName"].as_str()?))
        .unwrap_or_else(|| "Artix".into())
}

/// Places left on `server` as the game's list has it. `None` when the list does not say.
fn places_left(flash: &Flash, server: &str) -> Option<i64> {
    let number = |v: &serde_json::Value| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok());
    let list = game_object(flash, "serialCmd.servers")?;
    let list = list.as_array()?;
    let named = |same: &dyn Fn(&str) -> bool| list.iter().find(|s| s["sName"].as_str().is_some_and(same));
    let entry = named(&|n| n == server).or_else(|| named(&|n| n.to_lowercase() == server.to_lowercase()))?;
    let (count, most) = (number(&entry["iCount"])?, number(&entry["iMax"])?);
    (most > PLACES_LEFT).then_some(most - count)
}

/// Logs in once with the login the game already holds and joins `server` as the server list
/// reports it. The caller has done the waiting before it, except for a kick's own.
pub fn log_in(bot: &Arc<Bot>, server: &str, settle: Duration, go_on: &dyn Fn() -> bool, permit: &Permit, route: &HeldRoute) -> Login {
    log_in_noting(bot, server, settle, go_on, permit, route, &mut false)
}

/// [`log_in`], saying in `server_refused` whether the failure was the server refusing it.
fn log_in_noting(bot: &Arc<Bot>, server: &str, settle: Duration, go_on: &dyn Fn() -> bool, permit: &Permit, _route: &HeldRoute, server_refused: &mut bool) -> Login {
    // (The whole line stands at each place it is written: `report.rs` knows some of them.)
    let fail = |line: String| {
        bot.logs.push_debug(&line);
        Login::Failed(line.trim_start_matches("[AutoRelogin] ").to_string())
    };
    let Some(flash) = bot.flash() else {
        return Login::Failed("The game is not there".into());
    };
    if let Err(why) = permit.ask_login() {
        return fail(format!("[AutoRelogin] {why}"));
    }
    // The right to log in is asked again at every step, so taking it back stops a login under way.
    let go_on = &|| go_on() && bot.relogin.blocked().is_none() && permit.ask_login().is_ok();
    // Logging back in is not a stall.
    let _hold = bot.progress.hold(crate::progress::Hold::Relogging);
    let server = &server_to_join(bot, &flash, server);
    let shown = shown_server(server);
    let mut sent = false;
    let cut = |sent: bool| if sent { Login::CutShort } else { Login::Stopped };

    // The login screen needs the whole game drawn; every way out of here puts the options back.
    let _visuals = bot.options.pause_visuals();

    // 1. A kick keeps the login button away for a while.
    let kick_is_over = || {
        let now = is_kicked(&flash);
        if now {
            bot.relogin.kicked(Some(&flash));
        }
        !now
    };
    if poll(go_on, KICK_LIMIT, kick_is_over).is_none() {
        return Login::Stopped;
    }
    // The owner may have logged in by hand during a wait.
    if !bot.is_logged_in() {
        bot.logs.push_debug(format!("[AutoRelogin] Reconnecting to `{shown}`..."));

        // 2. A fresh login gives a fresh server list.
        let _ = flash.call_bool("resetServers", &[]);
        bot.relogin.take_refused();
        // The last look before a login goes out: a ban may have come up during the wait.
        if refused_on_screen(bot) || !go_on() {
            return Login::Stopped;
        }
        sent = true;
        // The name read before the disconnect says nothing about who this login brings in.
        bot.state.player.write().username.clear();
        bot.relogin.login_goes_out();
        bot.relogin.went_out.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if !flash.call_bool("relogin", &[]).unwrap_or(false) {
            return fail("[AutoRelogin] Re-authentication failed (missing credentials or login screen)".into());
        }

        // 3. The server list comes with the answer.
        match poll(go_on, Duration::from_secs(30), || {
            !refused_on_screen(bot) && flash.call_bool("areServersLoaded", &[]).unwrap_or(false)
        }) {
            None => return cut(sent),
            Some(false) => return fail("[AutoRelogin] Timed out waiting for server list".into()),
            Some(true) => {}
        }

        // 4. A full, nearly full or offline server is not joined, and no other is picked.
        let places = places_left(&flash, server);
        if let Some(left) = places.filter(|left| *left <= PLACES_LEFT) {
            return fail(if left > 0 {
                format!("[AutoRelogin] Server `{shown}` is nearly full ({left} places left), so it was not joined")
            } else {
                format!("[AutoRelogin] Server `{shown}` is full, so it was not joined")
            });
        }
        if refused_on_screen(bot) || !go_on() {
            return cut(sent);
        }
        let answer = flash.call_str("connectServer", &[FlashArg::from(server.as_str())]).unwrap_or_default();
        if let Some(why) = server_join_refusal(&answer, server) {
            return fail(format!("[AutoRelogin] {why}"));
        }
        if places.is_none() {
            bot.logs.push_debug(format!("[AutoRelogin] The player count of `{shown}` was not known"));
        }
    }

    // 5. In the game with the map loaded.
    let mut refused = false;
    let arrived = poll(go_on, Duration::from_secs(40), || {
        refused = refused || bot.relogin.take_refused();
        refused
            || refused_on_screen(bot)
            || (flash.call_bool("isLoggedIn", &[]).unwrap_or(false)
                && !flash.call_bool("isMapLoading", &[]).unwrap_or(true))
    });
    match arrived {
        None => return cut(sent),
        // The wait may have ended on a ban, not in the game.
        Some(true) if bot.relogin.blocked().is_some() => return cut(sent),
        Some(true) if !refused => {}
        _ if refused => {
            *server_refused = true;
            return fail(format!("[AutoRelogin] Server `{shown}` refused the login"));
        }
        _ => return fail(format!("[AutoRelogin] Failed to connect to `{shown}`")),
    }
    // The run goes on only for the character it was started on.
    let character = || permit.alive(&bot.state.username_lower());
    if poll(go_on, NAME_LIMIT, || character() != Err(Denied::NoAccount)).is_none() {
        return cut(sent);
    }
    if let Err(why) = character() {
        return fail(format!("[AutoRelogin] {why}"));
    }
    bot.relogin.note_in(crate::clock::now());

    // 6. The script's own wait before it goes on.
    wait_while(go_on, || settle);
    bot.logs.push_debug(format!("[AutoRelogin] Connected to `{shown}`"));
    Login::Back
}

#[cfg(test)]
#[path = "relogin_rule_tests.rs"]
mod tests;
