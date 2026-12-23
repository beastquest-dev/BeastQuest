//! The one permission object for trading, bank, shop, packet, plugin and login rights.
//!
//! A `Permit` belongs to one run, to the exact approved bytes (their keys) and, for scripts, to
//! one character. The runner, a C# helper, a Lua plugin and AI Control all hold the same
//! `Arc<Permit>` and call `ask` at **every use**. Nobody keeps the answer.
//!
//! Rules this file keeps:
//! - `ask` and every take-back go through one lock, so an `ask` that begins after a take-back has
//!   returned always fails.
//! - A start takes a `Ticket` **before** it reads the approval or the switch. If the right is
//!   taken back between that moment and `issue`, `issue` fails.
//! - A child script (LoadBot) never gets its parent's permit. It passes the gate itself and is
//!   issued its own, with its own keys and run id.
//! - Every plugin load has its own run id. Unloading or withdrawing a plugin calls
//!   `take_back_run` **before** its unload handler runs. The code may still be running, but every
//!   binding asks first, so it can no longer do anything; the interrupt hook reads `is_over` to
//!   stop a loop that calls nothing.
//!
//! The character name stays in memory. It is never in `Debug`, an error, a log or a file.

use parking_lot::RwLock;
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, Weak};

/// Something a script may only do with permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Right {
    Trade,
    Bank,
    Shop,
    Packets,
    Plugins,
    Login,
}

impl Right {
    pub const ALL: [Right; 6] =
        [Right::Trade, Right::Bank, Right::Shop, Right::Packets, Right::Plugins, Right::Login];

    pub(crate) fn words(self) -> &'static str {
        match self {
            Right::Trade => "trading",
            Right::Bank => "using the bank",
            Right::Shop => "using shops",
            Right::Packets => "sending packets",
            Right::Plugins => "using plugins",
            Right::Login => "logging in",
        }
    }
}

/// A set of rights.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rights(u8);

impl Rights {
    pub const NONE: Rights = Rights(0);

    pub const fn of(rights: &[Right]) -> Self {
        let mut bits = 0;
        let mut i = 0;
        while i < rights.len() {
            bits |= 1 << rights[i] as u8;
            i += 1;
        }
        Rights(bits)
    }

    pub const fn all() -> Self {
        Self::of(&Right::ALL)
    }

    pub const fn with(self, right: Right) -> Self {
        Rights(self.0 | 1 << right as u8)
    }

    pub const fn without(self, right: Right) -> Self {
        Rights(self.0 & !(1 << right as u8))
    }

    pub const fn has(self, right: Right) -> bool {
        self.0 & (1 << right as u8) != 0
    }

    fn iter(self) -> impl Iterator<Item = Right> {
        Right::ALL.into_iter().filter(move |r| self.has(*r))
    }
}

/// Names one AI Control switch. The app has one; each test host has its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SwitchId(u64);

impl SwitchId {
    #[expect(clippy::new_without_default, reason = "every call gives a different id")]
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        SwitchId(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Where the rights came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssuedBy {
    /// The owner started it, or approved these rights for this script.
    Owner,
    /// The rights exist only because this AI Control switch is on.
    Agent(SwitchId),
}

/// The moment a start began. Take it before reading the approval or the switch.
#[derive(Clone, Copy, Debug)]
pub struct Ticket(u64);

/// What a permit is for.
pub struct Issue<'a> {
    pub ticket: Ticket,
    pub run_id: &'a str,
    /// Approval keys of the exact bytes. For C#, the combined key and the main file's.
    pub keys: &'a [&'a str],
    /// The character logged in now. `None` only for a plugin, which is loaded for the tab and
    /// can start before anyone has logged in.
    pub account: Option<&'a str>,
    pub by: IssuedBy,
    pub rights: Rights,
}

/// Why a right was refused. The text is for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    Ended,
    TakenBack(Right),
    NotGranted(Right),
    OtherAccount,
    NoAccount,
}

impl fmt::Display for Denied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Denied::Ended => f.write_str("This run is over, so it can't do anything more."),
            Denied::TakenBack(r) => {
                write!(f, "Permission for {} was taken back while this script was running.", r.words())
            }
            Denied::NotGranted(r) => {
                write!(f, "This script doesn't have permission for {}.", r.words())
            }
            Denied::OtherAccount => f.write_str(
                "Stopped: a different character is logged in on this tab. \
                 Start the script again to run it on this character.",
            ),
            Denied::NoAccount => f.write_str("No character is logged in on this tab."),
        }
    }
}

impl std::error::Error for Denied {}

const LIVE: u8 = 0;
const ENDED: u8 = 1;
const OTHER_ACCOUNT: u8 = 2;

/// Every live permit, and when each right was last taken back.
#[derive(Default)]
struct Book {
    clock: u64,
    live: Vec<Weak<Permit>>,
    /// One entry per script whose rights were ever taken back this session.
    scripts: HashMap<String, TakenAt>,
    agents: HashMap<SwitchId, TakenAt>,
}

type TakenAt = [u64; Right::ALL.len()];

static BOOK: LazyLock<RwLock<Book>> = LazyLock::new(RwLock::default);

impl Book {
    /// Marks `rights` as taken back now, in `at` and in every live permit that `hit` picks.
    fn take(&mut self, rights: Rights, hit: impl Fn(&Permit) -> bool) -> u64 {
        self.clock += 1;
        self.live.retain(|weak| {
            let Some(permit) = weak.upgrade() else { return false };
            if hit(&permit) {
                permit.taken.fetch_or(rights.0, Ordering::AcqRel);
            }
            true
        });
        self.clock
    }
}

fn stamp(at: &mut TakenAt, rights: Rights, now: u64) {
    for right in rights.iter() {
        at[right as usize] = now;
    }
}

/// Permission for one run. No `Clone`: hand out the `Arc`.
pub struct Permit {
    run_id: String,
    keys: Vec<String>,
    account: Option<String>,
    by: IssuedBy,
    rights: Rights,
    taken: AtomicU8,
    state: AtomicU8,
}

impl fmt::Debug for Permit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Permit")
            .field("run_id", &self.run_id)
            .field("by", &self.by)
            .field("rights", &self.rights)
            .field("taken", &Rights(self.taken.load(Ordering::Acquire)))
            .field("over", &self.is_over())
            .finish_non_exhaustive()
    }
}

/// Character names are the same whatever their case.
fn account_key(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_lowercase())
}

/// Call this first, before reading any approval or switch.
pub fn ticket() -> Ticket {
    Ticket(BOOK.read().clock)
}

impl Permit {
    pub fn issue(i: Issue<'_>) -> Result<Arc<Permit>, Denied> {
        let account = match i.account {
            Some(name) => Some(account_key(name).ok_or(Denied::NoAccount)?),
            None => None,
        };
        let mut book = BOOK.write();
        let by_key = i.keys.iter().filter_map(|key| book.scripts.get(*key));
        let by_switch = match i.by {
            IssuedBy::Agent(id) => book.agents.get(&id),
            IssuedBy::Owner => None,
        };
        for at in by_key.chain(by_switch) {
            if let Some(right) = i.rights.iter().find(|r| at[*r as usize] > i.ticket.0) {
                return Err(Denied::TakenBack(right));
            }
        }
        let permit = Arc::new(Permit {
            run_id: i.run_id.to_owned(),
            keys: i.keys.iter().map(|key| (*key).to_owned()).collect(),
            account,
            by: i.by,
            rights: i.rights,
            taken: AtomicU8::new(0),
            state: AtomicU8::new(LIVE),
        });
        book.live.retain(|weak| weak.strong_count() > 0);
        book.live.push(Arc::downgrade(&permit));
        Ok(permit)
    }

    /// May this run use `right` now? Call it at every use and never keep the answer.
    pub fn ask(&self, right: Right, account_now: &str) -> Result<(), Denied> {
        let _book = BOOK.read();
        self.check_alive(account_now)?;
        self.check_right(right)
    }

    fn check_right(&self, right: Right) -> Result<(), Denied> {
        if !self.rights.has(right) {
            return Err(Denied::NotGranted(right));
        }
        if Rights(self.taken.load(Ordering::Acquire)).has(right) {
            return Err(Denied::TakenBack(right));
        }
        Ok(())
    }

    /// May this run send a login now? Only for the relogin, which starts with nobody logged in, so
    /// this one question skips the character check, and only [`Right::Login`] can be asked this
    /// way. Call [`alive`](Self::alive) with the character that came back before going on.
    pub fn ask_login(&self) -> Result<(), Denied> {
        let _book = BOOK.read();
        self.check_state()?;
        self.check_right(Right::Login)
    }

    /// Is this still the same run on the same character?
    ///
    /// Logged out is refused but doesn't end the run, so a relogin can carry on. Another
    /// character ends it for good, also if the first one comes back.
    pub fn alive(&self, account_now: &str) -> Result<(), Denied> {
        let _book = BOOK.read();
        self.check_alive(account_now)
    }

    fn check_state(&self) -> Result<(), Denied> {
        match self.state.load(Ordering::Acquire) {
            LIVE => Ok(()),
            OTHER_ACCOUNT => Err(Denied::OtherAccount),
            _ => Err(Denied::Ended),
        }
    }

    fn check_alive(&self, account_now: &str) -> Result<(), Denied> {
        self.check_state()?;
        let Some(mine) = &self.account else { return Ok(()) };
        let now = account_key(account_now).ok_or(Denied::NoAccount)?;
        if now != *mine {
            self.finish(OTHER_ACCOUNT);
            return Err(Denied::OtherAccount);
        }
        Ok(())
    }

    /// The first reason stays.
    fn finish(&self, why: u8) {
        let _ = self.state.compare_exchange(LIVE, why, Ordering::AcqRel, Ordering::Acquire);
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Who started the run.
    pub fn by(&self) -> IssuedBy {
        self.by
    }

    /// True once the run has ended. Takes no lock, for a hook that polls it. To allow an action,
    /// use `ask` or `alive`.
    pub fn is_over(&self) -> bool {
        self.state.load(Ordering::Acquire) != LIVE
    }

    /// The run is over: every later `ask` fails.
    pub fn end(&self) {
        let _book = BOOK.write();
        self.finish(ENDED);
    }
}

/// Takes `rights` back from every live run of this script, in every tab, and from any start of it
/// that is already under way.
pub fn take_back_script(key: &str, rights: Rights) {
    let mut book = BOOK.write();
    let now = book.take(rights, |permit| permit.keys.iter().any(|k| k == key));
    stamp(book.scripts.entry(key.to_owned()).or_default(), rights, now);
}

/// Takes `rights` back from everything this AI Control switch allowed.
pub fn take_back_agents(switch: SwitchId, rights: Rights) {
    let mut book = BOOK.write();
    let now = book.take(rights, |permit| permit.by == IssuedBy::Agent(switch));
    stamp(book.agents.entry(switch).or_default(), rights, now);
}

/// Ends one run or one loaded plugin by its id, even while its code is still running. False when
/// no live permit has that id.
pub fn take_back_run(run_id: &str) -> bool {
    let book = BOOK.write();
    let mut found = false;
    for permit in book.live.iter().filter_map(Weak::upgrade).filter(|p| p.run_id == run_id) {
        permit.finish(ENDED);
        found = true;
    }
    found
}

#[cfg(test)]
#[path = "permit_tests.rs"]
mod tests;
