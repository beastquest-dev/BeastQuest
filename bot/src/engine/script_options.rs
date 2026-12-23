//! The owner's game options, kept while a script has its own in force and put back when its run
//! ends: by Stop, at its end, or after an error. After a crash they go back at the next start.
//!
//! One rule covers every way a script changes an option: what the owner had is kept from the
//! moment a script is loaded or a run starts, a change the owner makes by hand goes into what is
//! kept, and the end of the run puts back what is kept. So nothing here needs to know which step
//! changed what, and an option the owner changed during the run stays as they set it.
//!
//! The file for a crash holds option names and numbers only: no script, account or player name.

use crate::gbot::BotConfig;
use crate::options::{BotOptions, OptionField, OptionsStore};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The gameplay options a script may change, `from` one set of options `to` another.
fn copy_gameplay(from: &BotOptions, to: &mut BotOptions) {
    for field in OptionField::ALL {
        field.write(to, field.read(from));
    }
    to.follow_enabled = from.follow_enabled;
    to.follow_player.clone_from(&from.follow_player);
}

/// What a change by hand touched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Touched {
    fields: Vec<OptionField>,
    follow: bool,
}

impl Touched {
    pub fn fields(fields: Vec<OptionField>) -> Self {
        Self { fields, follow: false }
    }

    /// Compares what was shown and what was the tab's own, before and after.
    pub fn between(before: (&BotOptions, &BotOptions), after: (&BotOptions, &BotOptions)) -> Self {
        let differs = |f: &OptionField| f.read(before.0) != f.read(after.0) || f.read(before.1) != f.read(after.1);
        let follow = |o: &BotOptions| (o.follow_enabled, o.follow_player.clone());
        Self {
            fields: OptionField::ALL.iter().copied().filter(differs).collect(),
            follow: follow(before.1) != follow(after.1),
        }
    }

    /// The options touched, with their values in `from`.
    pub fn values(&self, from: &BotOptions) -> Vec<(OptionField, i32)> {
        self.fields.iter().map(|f| (*f, f.read(from))).collect()
    }

    pub fn copy(&self, from: &BotOptions, to: &mut BotOptions) {
        for field in &self.fields {
            field.write(to, field.read(from));
        }
        self.copy_follow(from, to);
    }

    pub fn copy_follow(&self, from: &BotOptions, to: &mut BotOptions) {
        if self.follow {
            to.follow_enabled = from.follow_enabled;
            to.follow_player.clone_from(&from.follow_player);
        }
    }
}

#[derive(Default)]
struct Inner {
    /// The owner's options, while a script's are in force.
    owner: Option<BotOptions>,
    /// The run they are kept for; none while a script is only loaded.
    run: Option<String>,
    /// The loaded script brings options of its own (a `.gbot`; a quest chain has none).
    brings_options: bool,
    /// Its options are not the ones in force: its run ended, or it was loaded during a run. Its
    /// next start sets them again. Stays so through a run of another kind.
    put_away: bool,
    /// The run that ended last and the Provoke it left, until something newer starts.
    ended: Option<(String, bool)>,
    dir: Option<PathBuf>,
    /// A game is loaded in this tab, so there is something a crash could leave changed.
    live: bool,
}

/// One tab's keeper of the owner's options.
pub struct ScriptOptions {
    tab: u64,
    inner: Mutex<Inner>,
}

impl Default for ScriptOptions {
    fn default() -> Self {
        static TABS: AtomicU64 = AtomicU64::new(1);
        Self { tab: TABS.fetch_add(1, Ordering::Relaxed), inner: Mutex::default() }
    }
}

impl ScriptOptions {
    /// Saves the crash file in `dir` instead of the app's data folder.
    pub fn set_dir(&self, dir: Option<PathBuf>) {
        self.inner.lock().dir = dir;
    }

    /// A script is about to be loaded, and with `brings_options` its options applied. A script
    /// loaded earlier that never ran is over: the owner's options stay the ones from before it.
    /// A run going on stays the one the owner's options are kept for: its end gives them back, and
    /// the loaded script's count as put away, so they are set again at its start.
    pub fn before_load(&self, options: &OptionsStore, brings_options: bool) {
        let mut inner = self.inner.lock();
        let during_a_run = inner.run.is_some();
        if brings_options {
            inner.owner.get_or_insert_with(|| options.own());
        } else if !during_a_run {
            put_back(&mut inner, options);
        }
        inner.brings_options = brings_options;
        inner.put_away = brings_options && during_a_run;
        inner.ended = None;
        self.save(&inner);
    }

    /// A run starts, of any kind.
    pub fn begin_run(&self, run: &str, options: &OptionsStore) {
        let mut inner = self.inner.lock();
        inner.owner.get_or_insert_with(|| options.own());
        inner.run = Some(run.to_string());
        inner.ended = None;
        self.save(&inner);
    }

    /// Sets the loaded script's options again when an earlier run's end took them back. Call
    /// after [`Self::begin_run`].
    pub fn bring_out(&self, script: &BotConfig, options: &OptionsStore) {
        if std::mem::take(&mut self.inner.lock().put_away) {
            options.sync_from_bot_config(script);
        }
    }

    /// The run ended: the owner's options are back, also when a script was loaded meanwhile.
    pub fn end_run(&self, run: &str, options: &OptionsStore) {
        let mut inner = self.inner.lock();
        if inner.run.as_deref() == Some(run) {
            self.finish(&mut inner, options);
            inner.ended = Some((run.to_string(), options.own().provoke_monsters));
        }
    }

    /// A thread of `run` that turns quests in is done. It pauses Provoke for a turn-in and turns
    /// it on again after, which may be after the run ended and gave the options back.
    pub fn turn_ins_done(&self, run: &str, options: &OptionsStore) {
        let inner = self.inner.lock();
        if let Some((_, provoke)) = inner.ended.as_ref().filter(|(ended, _)| ended == run) {
            options.update(|o| o.provoke_monsters = *provoke);
        }
    }

    /// Stop with no run going on: a script that was only loaded gives the options back too.
    pub fn stop_idle(&self, options: &OptionsStore) {
        let mut inner = self.inner.lock();
        if inner.run.is_none() && inner.owner.is_some() {
            self.finish(&mut inner, options);
        }
    }

    /// The tab closes: nothing is left for the next start to put back.
    pub fn close(&self, options: &OptionsStore) {
        self.finish(&mut self.inner.lock(), options);
    }

    fn finish(&self, inner: &mut Inner, options: &OptionsStore) {
        put_back(inner, options);
        inner.put_away = inner.brings_options;
        self.save(inner);
    }

    /// The owner changed `touched` by hand to what `own` holds: that is what stays.
    pub fn owner_changed(&self, touched: &Touched, own: &BotOptions) {
        let mut inner = self.inner.lock();
        if touched.fields.contains(&OptionField::ProvokeMonsters)
            && let Some((_, provoke)) = &mut inner.ended
        {
            *provoke = own.provoke_monsters;
        }
        if let Some(owner) = &mut inner.owner {
            touched.copy(own, owner);
            self.save(&inner);
        }
    }

    /// Whether the loaded script's options are not in force now, so the live options must not be
    /// copied over them as a whole.
    pub fn put_away(&self) -> bool {
        self.inner.lock().put_away
    }

    /// Whether they are put away and no run is going on. A change is then the owner's; during a
    /// run of any kind it is the run's, and goes back at its end.
    pub fn between_runs(&self) -> bool {
        let inner = self.inner.lock();
        inner.put_away && inner.run.is_none()
    }

    /// The tab's game is loaded: from here a crash can leave options changed. Takes what an
    /// earlier launch left behind and answers whether it had to put anything back.
    pub fn game_loaded(&self, options: &OptionsStore) -> bool {
        let mut inner = self.inner.lock();
        if std::mem::replace(&mut inner.live, true) {
            return false;
        }
        let left = path(&inner).and_then(|p| take_left(&p, still_running));
        if let Some(left) = &left {
            let write = |o: &mut BotOptions| {
                for (name, value) in left {
                    if let Some(field) = OptionField::from_name(name) {
                        field.write(o, *value);
                    }
                }
            };
            match &mut inner.owner {
                Some(owner) => write(owner),
                None => {
                    options.update(write);
                }
            }
        }
        self.save(&inner);
        left.is_some()
    }

    fn save(&self, inner: &Inner) {
        let Some(path) = path(inner).filter(|_| inner.live) else {
            return;
        };
        let values = inner.owner.as_ref().map(values_of);
        if let Err(e) = write_entry(&path, self.tab, values) {
            tracing::warn!("The owner's options were not saved for a crash ({}).", e.kind());
        }
    }
}

fn put_back(inner: &mut Inner, options: &OptionsStore) {
    inner.run = None;
    if let Some(owner) = inner.owner.take() {
        options.update(|own| copy_gameplay(&owner, own));
    }
}

fn path(inner: &Inner) -> Option<PathBuf> {
    match &inner.dir {
        Some(dir) => Some(dir.join(FILE)),
        // A unit test writes nothing unless it set a folder.
        None if cfg!(test) => None,
        None => Some(crate::privacy::data_dir().join(FILE)),
    }
}

// ---------------------------------------------------------------- the file for a crash

const FILE: &str = "options-to-restore.json";

type Values = BTreeMap<String, i32>;

/// One tab's owner's options, and the launch that must put them back.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    process: u32,
    tab: u64,
    options: Values,
}

fn values_of(options: &BotOptions) -> Values {
    OptionField::ALL.iter().map(|f| (f.name().to_string(), f.read(options))).collect()
}

/// One writer at a time: every tab shares the file.
static FILE_LOCK: Mutex<()> = Mutex::new(());

/// An unreadable file is an empty one: the options then start at their defaults.
fn read_entries(path: &Path) -> Vec<Entry> {
    std::fs::read(path).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
}

fn write_entries(path: &Path, entries: &[Entry]) -> io::Result<()> {
    if entries.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Whole or not at all: a crash leaves the old file or the new one.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(entries)?)?;
    std::fs::rename(&tmp, path)
}

/// Sets or clears this launch's entry for `tab`.
fn write_entry(path: &Path, tab: u64, values: Option<Values>) -> io::Result<()> {
    let _one = FILE_LOCK.lock();
    let process = std::process::id();
    let mut entries = read_entries(path);
    entries.retain(|e| (e.process, e.tab) != (process, tab));
    if let Some(options) = values {
        entries.push(Entry { process, tab, options });
    }
    write_entries(path, &entries)
}

/// Takes what launches that are gone left behind. Only the first tab's is used, by the first tab
/// that asks: other new tabs start with the default options, as they always do.
fn take_left(path: &Path, running: impl Fn(u32) -> bool) -> Option<Values> {
    let _one = FILE_LOCK.lock();
    let (kept, left): (Vec<Entry>, Vec<Entry>) = read_entries(path).into_iter().partition(|e| running(e.process));
    if !left.is_empty() {
        let _ = write_entries(path, &kept);
    }
    left.into_iter().min_by_key(|e| e.tab).map(|e| e.options)
}

fn still_running(process: u32) -> bool {
    if process == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        // SAFETY: signal 0 sends nothing; it only asks whether the process exists.
        libc::pid_t::try_from(process).is_ok_and(|pid| pid > 0 && unsafe { libc::kill(pid, 0) } == 0)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(test)]
#[path = "script_options_tests.rs"]
mod tests;
