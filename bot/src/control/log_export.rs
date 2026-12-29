//! The open tabs' logs for Save All Logs (Report a problem), on every system. The app hands
//! its tab registry over once (`register_tabs`, from `RuffleGui::new`); the helper launcher,
//! which runs only on Unix, is not needed for it.

use super::registry::TabRegistry;
use crate::Bot;
use std::sync::{Arc, Mutex, Weak};

/// The tabs registered last (the app registers one registry), for `tab_logs`.
static LOG_TABS: Mutex<Weak<TabRegistry>> = Mutex::new(Weak::new());

/// Makes `registry`'s tabs the ones `tab_logs` reads. Held weakly: it ends with the registry.
pub fn register_tabs(registry: &Arc<TabRegistry>) {
    *LOG_TABS.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(registry);
}

/// One tab's logs for Save All Logs (Report a problem), as the tab holds them: cut them
/// (`redact::redact`) before they leave the app.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabLog {
    pub tab: u64,
    /// As the tab bar titles it: the character once logged in, else "Account #n".
    pub title: String,
    pub script: Vec<String>,
    pub debug: Vec<String>,
}

/// Every tab's logs at one moment, in tab order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogSnapshot {
    /// When it was taken, local time, `YYYYMMDD-HHMM`.
    pub stamp: String,
    pub tabs: Vec<TabLog>,
}

/// Every open tab's Script and Debug logs, read only; empty when no registry was registered
/// (the CLI, tests that register none).
pub fn tab_logs() -> LogSnapshot {
    let registry = LOG_TABS.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
    tab_logs_of(registry.as_deref().map(TabRegistry::all).unwrap_or_default(), chrono::Local::now().naive_local())
}

fn tab_logs_of(tabs: Vec<(u64, Arc<Bot>)>, now: chrono::NaiveDateTime) -> LogSnapshot {
    let tabs = tabs
        .into_iter()
        .enumerate()
        .map(|(idx, (tab, bot))| {
            let snap = bot.player_snapshot();
            // The app's tab bar rule (`gui::tab_label`).
            let title = if snap.logged_in && !snap.username.trim().is_empty() {
                snap.username.clone()
            } else {
                format!("Account #{}", idx + 1)
            };
            TabLog { tab, title, script: bot.logs.script_lines(), debug: bot.logs.debug_lines() }
        })
        .collect();
    LogSnapshot { stamp: now.format("%Y%m%d-%H%M").to_string(), tabs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::PlayerSnapshot;

    #[test]
    fn every_tab_is_in_the_snapshot_titled_like_the_tab_bar() {
        let hero = Bot::new();
        hero.state.update_player(PlayerSnapshot { logged_in: true, username: "Hero".into(), ..Default::default() });
        hero.logs.push_script("[Bot] Loaded `Farm`");
        let fresh = Bot::new();
        fresh.logs.push_debug("Game loaded");
        let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 29).unwrap().and_hms_opt(9, 5, 59).unwrap();
        let snap = tab_logs_of(vec![(7, hero), (9, fresh)], now);
        assert_eq!(snap.stamp, "20261229-0905");
        let titles: Vec<_> = snap.tabs.iter().map(|t| (t.tab, t.title.as_str())).collect();
        assert_eq!(titles, [(7, "Hero"), (9, "Account #2")]);
        assert!(snap.tabs[0].script.iter().any(|l| l.contains("Loaded `Farm`")));
        assert!(snap.tabs[1].debug.iter().any(|l| l.contains("Game loaded")));
    }

    /// With no helper launcher made (Windows has none), registering the app's tabs is enough.
    #[test]
    fn registering_the_tabs_alone_lists_every_tab() {
        let registry = Arc::new(TabRegistry::default());
        let one = Bot::new();
        one.logs.push_script("first tab line");
        let two = Bot::new();
        two.logs.push_debug("second tab line");
        registry.register(1, &one);
        registry.register(2, &two);
        register_tabs(&registry);
        let snap = tab_logs();
        let tabs: Vec<_> = snap.tabs.iter().map(|t| (t.tab, t.title.as_str())).collect();
        assert_eq!(tabs, [(1, "Account #1"), (2, "Account #2")]);
        assert!(snap.tabs[0].script.iter().any(|l| l.contains("first tab line")));
        assert!(snap.tabs[1].debug.iter().any(|l| l.contains("second tab line")));
        drop(registry);
        assert!(tab_logs().tabs.is_empty(), "held weakly: a closed registry lists nothing");
    }
}
