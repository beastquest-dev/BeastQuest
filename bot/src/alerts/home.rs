//! What the app holds for alerts: the sender, the owner's saved choices and the kept address.
//! The Keychain or keyring may ask the owner something and wait, so it is only used on a thread of its own.

use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;

use parking_lot::Mutex;

use super::saved;
use super::vault::{STORE, Vault, system_vault};
use super::{AlertSettings, Alerts, Identity, NOT_A_WEBHOOK, TabId, View, Webhook};
use crate::Bot;

/// Whether the address in use will be there after the app quits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Kept {
    /// There is none, or it was not looked for yet.
    #[default]
    Nothing,
    /// Being read or saved.
    Working,
    Saved,
    /// This system has no store: it lasts until the app quits.
    ThisSession,
    Failed(String),
}

#[derive(Default)]
struct State {
    kept: Kept,
    /// The kept address was asked for once.
    looked: bool,
    /// Counts the owner's changes, so an older answer never replaces a newer address.
    change: u64,
    /// The last save of the choices failed.
    unsaved: bool,
}

pub struct Home {
    pub(super) alerts: Alerts,
    vault: Box<dyn Vault>,
    path: PathBuf,
    state: Mutex<State>,
    /// One use of the store at a time, in the order the owner asked.
    using: Mutex<()>,
}

impl Home {
    /// Opens the owner's choices. The kept address is read now only if alerts are on.
    pub fn open() -> Arc<Self> {
        Self::open_with(Alerts::start(), system_vault(), saved::settings_path())
    }

    /// With nothing saved, no store and no sender behind it, for pictures and tests of a window.
    #[doc(hidden)]
    pub fn for_pictures(path: PathBuf) -> Arc<Self> {
        let nowhere = || Err("this is a picture".to_string());
        Self::open_with(Alerts::by(Box::new(nowhere)), Box::new(super::vault::Session), path)
    }

    pub(super) fn open_with(alerts: Alerts, vault: Box<dyn Vault>, path: PathBuf) -> Arc<Self> {
        let settings = saved::load(&path);
        let on = settings.on;
        alerts.set_settings(settings);
        let home = Arc::new(Self { alerts, vault, path, state: Mutex::default(), using: Mutex::new(()) });
        if on {
            home.look();
        }
        home
    }

    pub fn settings(&self) -> AlertSettings {
        self.alerts.settings()
    }

    pub fn view(&self) -> View {
        self.alerts.view()
    }

    pub fn kept(&self) -> Kept {
        self.state.lock().kept.clone()
    }

    /// Whether this system can keep the address after the app quits.
    pub fn can_keep(&self) -> bool {
        self.vault.lasts()
    }

    /// The last change to the choices is not on disk.
    pub fn unsaved(&self) -> bool {
        self.state.lock().unsaved
    }

    pub fn change_settings(self: &Arc<Self>, settings: AlertSettings) {
        let on = settings.on;
        let saved = saved::save(&self.path, &settings);
        if let Err(e) = &saved {
            tracing::warn!("The alert choices were not saved ({})", e.kind());
        }
        self.state.lock().unsaved = saved.is_err();
        self.alerts.set_settings(settings);
        if on {
            self.look();
        }
    }

    /// Reads the kept address, once. Also when the window opens, to show that there is one.
    pub fn look(self: &Arc<Self>) {
        let change = {
            let mut s = self.state.lock();
            if std::mem::replace(&mut s.looked, true) || !self.vault.lasts() {
                return;
            }
            s.kept = Kept::Working;
            s.change
        };
        self.in_background(change, move |home| {
            let read = home.vault.read();
            let mut s = home.state.lock();
            if s.change != change {
                return;
            }
            s.kept = match read.map(|r| r.map(|text| Webhook::parse(&text))) {
                Ok(None) => Kept::Nothing,
                Ok(Some(Ok(hook))) => {
                    home.alerts.set_webhook(Some(hook));
                    Kept::Saved
                }
                Ok(Some(Err(_))) => Kept::Failed(format!("what the {STORE} holds is not a webhook address")),
                Err(why) => Kept::Failed(why),
            };
        });
    }

    /// What the owner calls the place the address is kept in.
    pub fn store(&self) -> &'static str {
        STORE
    }

    /// Uses the address the owner typed, and keeps it.
    pub fn set_webhook(self: &Arc<Self>, typed: &str) -> Result<(), &'static str> {
        let hook = Webhook::parse(typed).map_err(|_| NOT_A_WEBHOOK)?;
        let change = self.changed(Some(hook.clone()));
        self.in_background(change, move |home| {
            // The old address goes first: a write that fails or never ends must not leave it to
            // come back at the next launch with the newer choices.
            let cleared = home.vault.delete();
            let wrote = home.vault.write(&hook.secret_address());
            home.settle(change, match wrote {
                Ok(()) if home.vault.lasts() => Kept::Saved,
                Ok(()) => Kept::ThisSession,
                Err(why) if cleared.is_ok() => Kept::Failed(why),
                Err(why) => Kept::Failed(format!("{why}, and the old address is still kept: remove it")),
            });
        });
        Ok(())
    }

    /// Forgets the address, here and in the store.
    pub fn remove_webhook(self: &Arc<Self>) {
        let change = self.changed(None);
        self.in_background(change, move |home| {
            let gone = home.vault.delete();
            home.settle(change, match gone {
                Ok(()) => Kept::Nothing,
                Err(why) => Kept::Failed(why),
            });
        });
    }

    pub fn send_test(&self) -> Result<(), &'static str> {
        self.alerts.send_test()
    }

    /// Follows a tab. The tab's bot is not kept alive by it.
    pub fn attach(&self, tab: TabId, bot: &Arc<Bot>) {
        let bot_ref: Weak<Bot> = Arc::downgrade(bot);
        let who = move || bot_ref.upgrade().map(|b| Identity::for_bot(&b, format!("Account {tab}"))).unwrap_or_default();
        self.alerts.attach(tab, &bot.events, Arc::new(who));
    }

    pub fn detach(&self, tab: TabId) {
        self.alerts.detach(tab);
    }

    /// The app quits: every tab counts as closed, so no status message is left saying a run goes
    /// on. Waits at most `max` for what is still to be sent.
    pub fn close(&self, max: Duration) -> bool {
        self.alerts.detach_all();
        self.alerts.finish(max)
    }

    fn changed(&self, hook: Option<Webhook>) -> u64 {
        let mut s = self.state.lock();
        s.looked = true;
        s.change += 1;
        s.kept = Kept::Working;
        // Under the lock, so an older read can't come in between.
        self.alerts.set_webhook(hook);
        s.change
    }

    fn settle(&self, change: u64, kept: Kept) {
        let mut s = self.state.lock();
        if s.change == change {
            s.kept = kept;
        }
    }

    fn in_background(self: &Arc<Self>, change: u64, work: impl FnOnce(&Self) + Send + 'static) {
        let home = self.clone();
        let started = std::thread::Builder::new().name("beastquest-alerts-store".into()).spawn(move || {
            let _one = home.using.lock();
            // A newer change has its own thread and the last word.
            if home.state.lock().change == change {
                work(&home);
            }
        });
        if started.is_err() {
            self.settle(change, Kept::Failed("the app could not start a thread for it".into()));
        }
    }
}
