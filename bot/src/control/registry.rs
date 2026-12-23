//! The live account tabs, for control requests that name a tab (or none: the shown tab).
//! The app keeps it current on the main thread (tab created, switched, closed); the control
//! server reads it from any thread. It holds weak handles, so it never keeps a closed tab alive.

use super::protocol::{ControlError, ErrorCode};
use crate::Bot;
use parking_lot::RwLock;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

/// A tab appeared or went away.
#[derive(Clone)]
pub enum TabChange {
    Added(u64, Arc<Bot>),
    Removed(u64),
}

pub type TabWatcher = Arc<dyn Fn(&TabChange) + Send + Sync>;

#[derive(Default)]
struct Inner {
    tabs: Vec<(u64, Weak<Bot>)>,
    active: Option<u64>,
}

#[derive(Default)]
pub struct TabRegistry {
    inner: RwLock<Inner>,
    watchers: RwLock<Vec<(u64, TabWatcher)>>,
    next_watcher: AtomicU64,
}

impl TabRegistry {
    pub fn register(&self, tab: u64, bot: &Arc<Bot>) {
        {
            let mut inner = self.inner.write();
            inner.tabs.retain(|(id, w)| *id != tab && w.strong_count() > 0);
            inner.tabs.push((tab, Arc::downgrade(bot)));
            if inner.active.is_none() {
                inner.active = Some(tab);
            }
        }
        self.notify(&TabChange::Added(tab, bot.clone()));
    }

    pub fn remove(&self, tab: u64) {
        {
            let mut inner = self.inner.write();
            inner.tabs.retain(|(id, _)| *id != tab);
            if inner.active == Some(tab) {
                inner.active = inner.tabs.first().map(|(id, _)| *id);
            }
        }
        self.notify(&TabChange::Removed(tab));
    }

    pub fn clear(&self) {
        let ids: Vec<u64> = self.inner.read().tabs.iter().map(|(id, _)| *id).collect();
        for id in ids {
            self.remove(id);
        }
    }

    pub fn set_active(&self, tab: u64) {
        self.inner.write().active = Some(tab);
    }

    pub fn active_id(&self) -> Option<u64> {
        self.inner.read().active
    }

    pub fn get(&self, tab: u64) -> Option<Arc<Bot>> {
        self.inner
            .read()
            .tabs
            .iter()
            .find(|(id, _)| *id == tab)
            .and_then(|(_, w)| w.upgrade())
            .filter(|b| !b.is_shut_down())
    }

    /// Every live tab, in the order they were opened.
    pub fn all(&self) -> Vec<(u64, Arc<Bot>)> {
        self.inner
            .read()
            .tabs
            .iter()
            .filter_map(|(id, w)| w.upgrade().map(|b| (*id, b)))
            .filter(|(_, b)| !b.is_shut_down())
            .collect()
    }

    /// The tab a request goes to: the one it names, else `default`, else the shown tab.
    pub fn resolve(
        &self,
        tab: Option<u64>,
        default: Option<u64>,
    ) -> Result<(u64, Arc<Bot>), ControlError> {
        let id = tab
            .or(default)
            .or_else(|| self.active_id())
            .ok_or_else(|| ControlError::new(ErrorCode::NoTab, "no game tab is open"))?;
        self.get(id)
            .map(|b| (id, b))
            .ok_or_else(|| ControlError::new(ErrorCode::NoTab, format!("there is no tab {id}")))
    }

    /// `tabs.list`.
    pub fn list_json(&self) -> Value {
        let active = self.active_id();
        let tabs: Vec<Value> = self
            .all()
            .into_iter()
            .map(|(id, bot)| {
                let snap = bot.player_snapshot();
                json!({
                    "tab": id,
                    "active": Some(id) == active,
                    "logged_in": snap.logged_in,
                    "username": snap.username,
                    "map": snap.map,
                    "game_loaded": bot.is_game_loaded(),
                    "bot_running": bot.runner.is_running(),
                })
            })
            .collect();
        json!({
            "tabs": tabs,
            "active": active,
            "untrusted_paths": ["/tabs/*/username", "/tabs/*/map"],
        })
    }

    /// Calls `watcher` on every tab change until `unwatch`. It runs on the thread that made the
    /// change (the app's main thread): it must return at once.
    pub fn watch(&self, watcher: TabWatcher) -> u64 {
        let id = self.next_watcher.fetch_add(1, Ordering::Relaxed) + 1;
        self.watchers.write().push((id, watcher));
        id
    }

    pub fn unwatch(&self, id: u64) {
        self.watchers.write().retain(|(w, _)| *w != id);
    }

    fn notify(&self, change: &TabChange) {
        let watchers: Vec<TabWatcher> = self.watchers.read().iter().map(|(_, w)| w.clone()).collect();
        for w in watchers {
            w(change);
        }
    }
}
