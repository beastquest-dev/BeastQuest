//! The one approval gate every route to running a script passes through: the Bot window, the
//! Scripts window, hotkeys, `bot.start`, `scripts.run`, a quest chain, and every script a running
//! script starts with `LoadBot`.
//!
//! What the loaded steps came from is recorded when they load ([`Provenance`]). Starting a run
//! needs a [`RunGrant`], and the only way to get one is [`check`]: a file must be approved by the
//! owner (by the hash of the exact bytes and every script it starts), may not be blocked, and
//! trades only with the owner's separate "may trade" grant. The runner checks each script a
//! `LoadBot` step starts against the grant, and refuses trade steps the grant does not allow.
//!
//! Whether the owner is asked at all is one constant, [`ASK_BEFORE_SCRIPTS`], read through
//! [`asks`]. While it is off every script counts as approved and allowed to trade, and saved
//! approvals are neither read nor changed. A run still gets its permit, so Stop, a character
//! change and the end of the run still end its rights, and blocked shops stay blocked.

use crate::control::permit::{self, Denied, Issue, IssuedBy, Permit, Right, Rights, Ticket};
use crate::script_library::chain::analyze_chain_text;
use crate::script_library::risk::{self, ScriptReport};
use crate::script_library::skua::LibraryRead;
use crate::script_library::state::{CsRecord, ScriptsState};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Whether a script needs the owner's approval to run and a grant to trade. Off for this release.
/// It is not a setting: nothing on disk and nothing in the app changes it.
const ASK_BEFORE_SCRIPTS: bool = false;

/// Whether scripts need approval and a trade grant. Every caller asks here and nowhere else.
pub fn asks() -> bool {
    #[cfg(test)]
    return switch::asks_in_test();
    #[cfg(not(test))]
    return ASK_BEFORE_SCRIPTS || switch::asks_here();
}

/// Whether the script with this approval key may run: approved, or nothing is asked.
pub fn may_run(state: &ScriptsState, key: &str) -> bool {
    !asks() || !state.needs_preview(key)
}

/// Whether the script with this approval key may trade: granted, or nothing is asked.
pub fn may_trade(state: &ScriptsState, key: &str) -> bool {
    !asks() || state.may_trade(key)
}

/// Lets tests run with prompts on while the release has them off. The bot's own tests have them
/// on unless one turns them off; another crate's tests can only turn them on, for their thread.
#[doc(hidden)]
pub mod switch {
    use std::cell::Cell;

    thread_local! {
        static ASK: Cell<Option<bool>> = const { Cell::new(None) };
    }

    /// Puts the thread's earlier setting back when dropped.
    pub struct Restore(Option<bool>);

    impl Drop for Restore {
        fn drop(&mut self) {
            ASK.set(self.0);
        }
    }

    /// Turns prompts on for this thread. It can only make the app ask more, never less.
    #[must_use]
    pub fn ask_in_this_thread() -> Restore {
        Restore(ASK.replace(Some(true)))
    }

    #[cfg(not(test))]
    pub(super) fn asks_here() -> bool {
        ASK.get() == Some(true)
    }

    /// Turns prompts off for this thread, as in the release.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn as_released() -> Restore {
        Restore(ASK.replace(Some(super::ASK_BEFORE_SCRIPTS)))
    }

    #[cfg(test)]
    pub(super) fn asks_in_test() -> bool {
        ASK.get().unwrap_or(true)
    }
}

/// How deep `LoadBot` may nest while running (a script that keeps starting scripts without
/// returning is stopped, not allowed to grow without end).
pub const MAX_RUN_DEPTH: usize = 16;

/// Where the loaded steps came from.
#[derive(Clone, Debug)]
pub enum Provenance {
    /// Built by hand in the Bot window, or nothing loaded yet.
    Owner,
    /// `.gbot` text; `path` is the file it came from, used to find the scripts it starts.
    Gbot { raw: Arc<str>, path: Option<PathBuf> },
    /// A saved quest chain; `source_sha256` is its approval key (`ScriptFormat::approval_key`),
    /// not the plain hash of its file. `None` when never saved.
    Chain { source_sha256: Option<String> },
    /// Loaded some other way; cannot run.
    Unverified,
}

/// Permission for one run. Only [`check`] makes one.
#[derive(Clone, Debug)]
pub struct RunGrant {
    may_trade: bool,
    /// Rights whoever started the run did not have then. The run and its children never get them.
    withheld: Rights,
    /// The other script files the approval covers: where each one is, and its SHA-256.
    children: BTreeMap<PathBuf, String>,
    key: Option<String>,
    /// Taken before the approval was read, so a take-back in between stops the start.
    ticket: Ticket,
    /// Set by [`RunGrant::start`].
    permit: Option<Arc<Permit>>,
    /// The run that starts this one. The child never gets a right its parent has lost.
    parent: Option<Arc<Permit>>,
    /// Approval keys of the scripts above this one. Taking one of them back reaches this run too.
    above: Vec<String>,
    /// Whether this run was checked against the owner's approvals ([`asks`]). The scripts it
    /// starts follow the same rule, on whatever thread they start.
    asked: bool,
    /// Shared by clones: they are the same run.
    acs: std::sync::Arc<Acs>,
}

/// The run's AC allowance and the ACs it has asked the game to spend.
#[derive(Debug, Default)]
struct Acs {
    allowance: AtomicU64,
    spent: AtomicU64,
}

/// What the owner's "may trade" grant covers.
pub fn trade_rights() -> Rights {
    Rights::of(&[Right::Trade, Right::Bank, Right::Shop, Right::Packets])
}

impl RunGrant {
    /// The approval key the run was checked under (`None` for a script built in the Bot window).
    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Whether this run was checked against the owner's approvals.
    pub fn asked(&self) -> bool {
        self.asked
    }

    /// Keeps `rights` out of this run for as long as it goes: an agent's run started without
    /// "Allow risky actions" does not gain them when the switch goes on later.
    pub fn holding_back(mut self, rights: Rights) -> Self {
        for right in Right::ALL {
            if rights.has(right) {
                self.withheld = self.withheld.with(right);
            }
        }
        self
    }

    /// Whether `right` was kept from this run when it started.
    pub fn held_back(&self, right: Right) -> bool {
        self.withheld.has(right)
    }

    /// Turns the checked approval into the permit of one run on one character. Without this the
    /// grant allows nothing.
    ///
    /// `extra` is for signing in again after a disconnect: only [`Right::Login`] is taken from
    /// it. Everything else has to come from the owner's approval.
    pub fn start(
        mut self,
        run_id: &str,
        account: &str,
        by: IssuedBy,
        extra: Rights,
    ) -> Result<Arc<Self>, Denied> {
        let keys: Vec<&str> = self.key.iter().chain(&self.above).map(String::as_str).collect();
        let mut rights = if self.may_trade { trade_rights() } else { Rights::NONE };
        if extra.has(Right::Login) {
            rights = rights.with(Right::Login);
        }
        for right in Right::ALL {
            if self.withheld.has(right) {
                rights = rights.without(right);
            }
        }
        if let Some(parent) = &self.parent {
            parent.alive(account)?;
            for right in Right::ALL {
                if parent.ask(right, account).is_err() {
                    rights = rights.without(right);
                }
            }
        }
        self.permit = Some(Permit::issue(Issue {
            ticket: self.ticket,
            run_id,
            keys: &keys,
            account: Some(account),
            by,
            rights,
        })?);
        Ok(Arc::new(self))
    }

    /// May this run use `right` now? Ask at every use and never keep the answer.
    pub fn ask(&self, right: Right, account_now: &str) -> Result<(), Denied> {
        self.permit.as_ref().ok_or(Denied::Ended)?.ask(right, account_now)
    }

    /// Refuses a chain's purchases and bank moves before its first step when the started run has
    /// no right for one of them, or when one costs ACs and no AC allowance came with the run.
    pub fn refuse_moves(
        &self,
        commands: &[crate::gbot::BotCommand],
        account_now: &str,
        ac_allowance: u64,
    ) -> Result<(), String> {
        self.check_moves(false, commands, account_now, ac_allowance)
    }

    pub(crate) fn check_moves(
        &self,
        class_run: bool,
        commands: &[crate::gbot::BotCommand],
        account_now: &str,
        ac_allowance: u64,
    ) -> Result<(), String> {
        let mut acs = 0u64;
        for (step, m) in crate::engine::chain_act::listing(commands) {
            let (right, what) = if m.shop.is_some() {
                (Right::Shop, "use shops")
            } else {
                (Right::Bank, "use the bank")
            };
            if self.ask(right, account_now).is_err()
                || (!class_run && m.shop.is_some() && self.ask(Right::Trade, account_now).is_err())
            {
                return Err(format!(
                    "Step {step} needs to {what}, and this run is not allowed to. Allow it to trade, then start again."
                ));
            }
            // All the AC steps together, each at the most purchases it could take.
            if m.ac {
                let most = m
                    .price
                    .map(|p| p.saturating_mul(u64::from(m.count.unwrap_or(1))));
                acs = acs.saturating_add(most.unwrap_or(u64::MAX));
            }
            if m.ac && (m.price.is_none() || acs > ac_allowance) {
                return Err(format!(
                    "Step {step} costs ACs for {}, and this run has no AC allowance that covers it.",
                    m.item
                ));
            }
        }
        self.acs.allowance.store(ac_allowance, Ordering::Release);
        Ok(())
    }

    /// ACs of the allowance this run has not sent yet. 0 until [`RunGrant::refuse_moves`] passed.
    pub fn acs_left(&self) -> u64 {
        let allowance = self.acs.allowance.load(Ordering::Acquire);
        allowance.saturating_sub(self.acs.spent.load(Ordering::Acquire))
    }

    /// Counts ACs as spent from the moment the purchase is sent, answered or not.
    pub fn acs_sent(&self, cost: u64) {
        self.acs.spent.fetch_add(cost, Ordering::AcqRel);
    }

    /// The run's permit, once started.
    pub fn permit(&self) -> Option<&Arc<Permit>> {
        self.permit.as_ref()
    }

    /// The gate for a script this running script starts with a `LoadBot` step. The child gets a
    /// grant of its own, to be started under its own run id; this one is never handed on.
    ///
    /// - A file the approval of this script covers must still have the bytes it had then, at the
    ///   same place. The approval is read again.
    /// - Any other file, and every file started from steps built by hand, needs its own approval
    ///   and its own trade grant.
    ///
    /// When the run was not checked against approvals, neither was the child: only a file that
    /// changed since the run started, or a blocked one, is refused.
    ///
    /// Either way the child gets no right this run has lost by the time it starts.
    pub fn check_child(
        &self,
        raw: &str,
        path: &Path,
        name: &str,
        account_now: &str,
        state_path: &Path,
    ) -> Result<RunGrant, Refusal> {
        let Some(parent) = &self.permit else {
            return Err(Refusal::Blocked("The script that starts it is not running.".into()));
        };
        let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let (Some(key), Some(approved)) = (&self.key, self.children.get(&real)) else {
            let provenance = Provenance::Gbot { raw: raw.into(), path: Some(path.to_path_buf()) };
            let mut child = check_as(self.asked, &provenance, name, state_path)?;
            child.parent = Some(Arc::clone(parent));
            child.above = self.key.iter().chain(&self.above).cloned().collect();
            child.withheld = self.withheld;
            return Ok(child);
        };
        if *approved != crate::script_library::sha256_hex(raw.as_bytes()) {
            if !self.asked {
                return Err(Refusal::Blocked(format!(
                    "{} changed since this run started. Press Run again to use the new version.",
                    display(name)
                )));
            }
            return Err(Refusal::Blocked(format!(
                "\"{}\" changed since you approved the script that starts it. Approve the script again in Farm.",
                display(name)
            )));
        }
        let ticket = permit::ticket();
        let granted = if self.asked {
            let state = ScriptsState::load(state_path).unwrap_or_else(|_| ScriptsState::new_empty());
            if state.needs_preview(key) {
                return Err(Refusal::Blocked(
                    "The approval for the script that starts it was taken back.".into(),
                ));
            }
            state.may_trade(key)
        } else {
            true
        };
        Ok(RunGrant {
            may_trade: granted && self.ask(Right::Trade, account_now).is_ok(),
            withheld: self.withheld,
            children: self.children.clone(),
            key: Some(key.clone()),
            ticket,
            permit: None,
            parent: Some(Arc::clone(parent)),
            above: self.above.clone(),
            asked: self.asked,
            acs: Default::default(),
        })
    }

    /// A grant for steps built by hand in the Bot window.
    fn owner(ticket: Ticket, asked: bool) -> Self {
        Self {
            asked,
            ticket,
            permit: None,
            parent: None,
            above: Vec::new(),
            may_trade: true,
            withheld: Rights::NONE,
            children: BTreeMap::new(),
            key: None,
            acs: Default::default(),
        }
    }
}

/// Why a run did not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The owner has not approved this exact script (or one it starts changed).
    NeedsApproval { name: String, key: String },
    /// The script cannot run at all (blocked shop, unreadable, nested too deep).
    Blocked(String),
    /// The steps did not come from a file that can be checked.
    Unverifiable(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedsApproval { name, .. } => write!(
                f,
                "{name} is not approved to run in this exact form. Open it in Farm and approve it there first."
            ),
            Self::Blocked(why) => write!(f, "Not run. {why}"),
            Self::Unverifiable(why) => write!(f, "Not run. {why}"),
        }
    }
}

/// The report for loaded steps, the same one the Scripts preview shows.
pub fn report_for(provenance: &Provenance, chain_raw: Option<&str>) -> Option<ScriptReport> {
    match provenance {
        Provenance::Owner | Provenance::Unverified => None,
        Provenance::Gbot { raw, path } => Some(match path {
            Some(p) => risk::analyze_gbot_from(raw, p),
            None => risk::analyze_gbot_text(raw),
        }),
        Provenance::Chain { .. } => chain_raw.map(analyze_chain_text),
    }
}

/// Checks the loaded steps against the owner's approvals in `state_path`. A state file that
/// cannot be read counts as no approvals. While scripts run without asking ([`asks`]) the file is
/// not read, and only a blocked script or steps from nowhere are refused.
pub fn check(provenance: &Provenance, name: &str, state_path: &Path) -> Result<RunGrant, Refusal> {
    check_as(asks(), provenance, name, state_path)
}

fn check_as(asked: bool, provenance: &Provenance, name: &str, state_path: &Path) -> Result<RunGrant, Refusal> {
    let ticket = permit::ticket();
    let state = || ScriptsState::load(state_path).unwrap_or_else(|_| ScriptsState::new_empty());
    match provenance {
        Provenance::Owner => Ok(RunGrant::owner(ticket, asked)),
        Provenance::Gbot { raw, path } => {
            let report = match path {
                Some(p) => risk::analyze_gbot_from(raw, p),
                None => risk::analyze_gbot_text(raw),
            };
            if let Some(why) = report.blocked_reason() {
                return Err(Refusal::Blocked(why.to_string()));
            }
            let may_trade = if asked {
                let state = state();
                if state.needs_preview(&report.approval_key) {
                    return Err(Refusal::NeedsApproval {
                        name: display(name),
                        key: report.approval_key,
                    });
                }
                state.may_trade(&report.approval_key)
            } else {
                true
            };
            // The script itself counts too: a script that starts itself again is the same
            // approved file.
            let mut children = report.children;
            if let Some(real) = path.as_ref().and_then(|p| p.canonicalize().ok()) {
                children.insert(real, crate::script_library::sha256_hex(raw.as_bytes()));
            }
            Ok(RunGrant {
                asked,
                may_trade,
                withheld: Rights::NONE,
                children,
                key: Some(report.approval_key),
                ticket,
                permit: None,
                parent: None,
                above: Vec::new(),
                acs: Default::default(),
            })
        }
        Provenance::Unverified => Err(Refusal::Unverifiable(
            "These steps were loaded in a way BeastQuest cannot check. Load the script from a file or from Scripts.".into(),
        )),
        Provenance::Chain { source_sha256 } if !asked => Ok(RunGrant {
            key: source_sha256.clone(),
            ..RunGrant::owner(ticket, asked)
        }),
        Provenance::Chain { source_sha256 } => {
            let Some(key) = source_sha256 else {
                return Err(Refusal::Unverifiable(
                    "This quest chain was never saved. Save it into My scripts and run it from Scripts.".into(),
                ));
            };
            let state = state();
            if state.needs_preview(key) {
                return Err(Refusal::NeedsApproval {
                    name: display(name),
                    key: key.clone(),
                });
            }
            Ok(RunGrant {
                asked,
                may_trade: state.may_trade(key),
                withheld: Rights::NONE,
                children: BTreeMap::new(),
                key: Some(key.clone()),
                ticket,
                permit: None,
                parent: None,
                above: Vec::new(),
                acs: Default::default(),
            })
        }
    }
}

/// How the owner's approvals cover one C# script as it is on disk now ([`check_cs`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CsCheck {
    /// Runs without a preview.
    Approved {
        may_trade: bool,
        /// The script held a trade grant, but an included file changed since then, or the grant
        /// was saved without its files, so it no longer holds until it is given again.
        trade_dropped: bool,
        /// Approved only under the combined key saved before approvals were split; the caller
        /// records the split approval so the next helper change carries.
        legacy: bool,
    },
    /// The script's own file is approved; these included files (path, SHA-256 or `missing`) are
    /// new or changed since. One approval of them carries to every script that includes them.
    HelpersChanged { helpers: Vec<(String, String)>, trade_dropped: bool },
    /// The script's own file is new or changed: the full preview.
    NeedsPreview,
}

/// The one approval rule for C# scripts, used by every start. A script runs when the exact
/// combined key was approved (approvals saved before the split rule), or when its own file was
/// approved and every file it now includes is approved at its current content. Trading needs the
/// owner's grant for the combined key, or a grant of its own file while every included file
/// has the bytes it had when the grant was given ([`CsTradeGrant::covers`]).
///
/// A script whose own file sits in a scripts folder the owner trusts as a whole runs without
/// either approval, until any C# file in that folder is added, changed or removed.
/// Trust never lets it trade: that still needs the grant.
///
/// Reads the whole folder when only trust could let the script run, so never call this on the
/// window's drawing thread: use [`check_cs_with`].
///
/// While scripts run without asking ([`asks`]) every script is approved and may trade.
///
/// [`CsTradeGrant::covers`]: crate::script_library::state::CsTradeGrant::covers
pub fn check_cs(state: &ScriptsState, record: &CsRecord) -> CsCheck {
    if !asks() {
        return CsCheck::Approved { may_trade: true, trade_dropped: false, legacy: false };
    }
    check_cs_asked(state, record)
}

/// [`check_cs`] for a run that started while scripts needed approval: its restarts still do.
pub(crate) fn check_cs_asked(state: &ScriptsState, record: &CsRecord) -> CsCheck {
    let check = check_cs_asked_with(state, record, None);
    if matches!(check, CsCheck::Approved { .. }) {
        return check;
    }
    match state.trusted_library_of(record).and_then(LibraryRead::of) {
        Some(now) => check_cs_asked_with(state, record, Some(&now)),
        None => check,
    }
}

/// [`check_cs`] with the folder read made for this start. It reads nothing itself: with `None`,
/// trust in the folder counts for nothing.
pub fn check_cs_with(state: &ScriptsState, record: &CsRecord, now: Option<&LibraryRead>) -> CsCheck {
    if !asks() {
        return CsCheck::Approved { may_trade: true, trade_dropped: false, legacy: false };
    }
    check_cs_asked_with(state, record, now)
}

/// [`check_cs_with`] for a caller that found [`asks`] true and works on another thread.
pub fn check_cs_asked_with(state: &ScriptsState, record: &CsRecord, now: Option<&LibraryRead>) -> CsCheck {
    let grant = state.cs_trade_grants.get(&record.main_sha256);
    let split_trade = grant.is_some_and(|g| g.covers(record));
    let legacy_trade = grant.is_none() && state.may_trade(&record.key);
    let trade_dropped = grant.is_some() && !split_trade;
    let main_ok = state.cs_main_approved(&record.main_sha256);
    let unapproved = record.unapproved_includes(&state.approved_includes);
    if !state.needs_preview(&record.key) {
        return CsCheck::Approved {
            may_trade: legacy_trade || split_trade,
            trade_dropped,
            legacy: legacy_trade || !main_ok || !unapproved.is_empty(),
        };
    }
    if now.is_some_and(|now| state.trust_covers(record, now)) {
        return CsCheck::Approved { may_trade: legacy_trade || split_trade, trade_dropped, legacy: false };
    }
    if !main_ok {
        return CsCheck::NeedsPreview;
    }
    if unapproved.is_empty() {
        return CsCheck::Approved {
            may_trade: split_trade,
            trade_dropped,
            legacy: false,
        };
    }
    CsCheck::HelpersChanged {
        helpers: unapproved.into_iter().cloned().collect(),
        trade_dropped,
    }
}

fn display(name: &str) -> String {
    if name.trim().is_empty() {
        "This script".into()
    } else {
        format!("\"{}\"", name.trim())
    }
}

/// What a trade step would do, in plain words, when the run may not trade; `None` when the step
/// is not a trade. `resolved_packet` is a raw message after its variables were filled in.
pub fn trade_refusal(
    cmd: &crate::gbot::BotCommand,
    resolved_packet: Option<&str>,
    step: usize,
) -> Option<String> {
    let trade = risk::trade_of(cmd).or_else(|| {
        resolved_packet.and_then(risk::packet_trade).map(|kind| risk::TradeStep {
            step: None,
            script: String::new(),
            kind,
            shop_id: None,
            what: "sends a raw game message that trades".into(),
        })
    })?;
    let shop = trade.shop_id.map_or(String::new(), |id| format!(" (shop {id})"));
    Some(format!(
        "Step {step} {}{shop}, and this script is not allowed to trade. To let it, open it in Farm and choose Allow trading.",
        trade.what
    ))
}

/// Reads a script file once. Every loader hashes and runs these same bytes and never reads the
/// path again, so a file swapped after this read cannot run in place of what was checked.
pub fn read_script(path: &Path) -> std::io::Result<String> {
    // A link the owner picked is followed once; the bytes read are what gets approved and run.
    let text = super::files::read_text_limited(&path.canonicalize()?, super::files::MAX_SCRIPT_BYTES)?;
    #[cfg(test)]
    read_hook::after_read(path);
    Ok(text)
}

/// [`read_script`] for a file that need not be UTF-8 (a C# script or one it includes): the raw
/// bytes, read once, with the same test hook.
pub fn read_script_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let bytes = super::files::read_limited(&path.canonicalize()?, super::files::MAX_SCRIPT_BYTES)?;
    #[cfg(test)]
    read_hook::after_read(path);
    Ok(bytes)
}

/// Lets a test act right after a file is read (to swap it on disk), proving the read bytes are
/// the ones used.
#[cfg(test)]
pub(crate) mod read_hook {
    use parking_lot::Mutex;
    use std::path::{Path, PathBuf};

    type Hook = Box<dyn FnOnce() + Send>;
    static HOOKS: Mutex<Vec<(PathBuf, Hook)>> = Mutex::new(Vec::new());

    /// Runs `f` once, right after `path` is next read through `read_script`.
    pub(crate) fn on_next_read(path: &Path, f: impl FnOnce() + Send + 'static) {
        HOOKS.lock().push((path.to_path_buf(), Box::new(f)));
    }

    pub(super) fn after_read(path: &Path) {
        let due: Vec<Hook> = {
            let mut hooks = HOOKS.lock();
            let mut due = Vec::new();
            let mut i = 0;
            while i < hooks.len() {
                if hooks[i].0 == path {
                    due.push(hooks.remove(i).1);
                } else {
                    i += 1;
                }
            }
            due
        };
        for f in due {
            f();
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cs_tests;
