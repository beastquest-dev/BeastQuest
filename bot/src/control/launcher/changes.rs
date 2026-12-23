//! What a run's game messages may have done to the owner's items. A run that may have changed
//! them is never started again by itself.
//!
//! It reads every outgoing game message (the helper's, the app's and the game's own), stores
//! only a kind, or for an unknown message its name, and never changes or delays a message.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Item changers, with the word the reason uses.
const CHANGERS: &[(&str, &str)] = &[
    ("buyItem", "bought something"),            // bot/src/network/handlers/progress_signals.rs
    ("sellItem", "sold something"),             // bot/src/control/tests.rs
    ("bankToInv", "moved items at the bank"),   // bot/src/script_library/bundled_screen.rs
    ("bankFromInv", "moved items at the bank"), // bot/src/script_library/bundled_screen.rs
    ("bankSwapInv", "moved items at the bank"), // bot/src/script_library/risk.rs
    ("enhanceItemShop", "enhanced an item"),    // docs/research/20261221_requested-features-design.md
];

/// Messages that cannot move items out, each only where our code or docs already show it.
/// `cmd` is listed by its sub-command.
const SAFE: &[&str] = &[
    "moveToCell",       // walking: bot/src/control/tests.rs
    "cmd-tfer",         // map join: skua-runner QuestsShopsSend.cs
    "house",            // house join: bot/src/control/script_cmds.rs
    "cmd-uopref",       // player settings: bot/src/control/script_cmds.rs
    "gar",              // combat: bot/src/engine/pace.rs
    "aggroMon",         // combat: bot/src/control/exec.rs
    "acceptQuest",      // quests: bot/src/network/handlers/progress_signals.rs
    "tryQuestComplete", // quests: docs/skua-behavior
    "updateQuest",      // quests: skua-runner PacketRouter.cs
    "getDrop",          // drops: bot/src/commands/item.rs
    "getMapItem",       // map items: bot/src/control/flash_allow.rs
    "equipItem",        // equip: bot/src/control/flash_allow.rs
    "unequipItem",      // equip: skua-runner PacketRouter.cs
    "useItem",          // potion use: bot/src/engine/consumables_tests.rs
    "serverUseItem",    // potion use: bot/src/commands/item.rs
    "message",          // chat: bot/src/control/tests.rs
    "whisper",          // chat: skua-runner QuestsShopsSend.cs
    "chatm",            // chat: bot/src/control/tests.rs
    "emotea",           // chat: bot/src/control/tests.rs
    "restRequest",      // rest: docs/skua-api
    "afk",              // away flag: bot/src/control/script_cmds.rs
    "setAchievement",   // badge: bot/src/network/capture.rs
    "loadShop",         // list load: bot/src/control/guard.rs
    "loadEnhShop",      // list load: docs/research/20261220_skua-internals.md
    "loadHairShop",     // list load: docs/research/20261220_skua-internals.md
    "loadBank",         // list load: host/as3/grimoire/game/Bank.as
    "mailList",         // list load: skua-runner QuestsShopsSend.cs
];

const NAME_LEN: usize = 40;

/// The raw name of each NUL-separated message in one send. The system protocol (`<msg ...>`:
/// login and keep-alive) cannot move items and is left out.
fn names_of(data: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(data).split('\0').filter_map(name_of).collect()
}

fn name_of(text: &str) -> Option<String> {
    let text = text.trim_matches(|c: char| c.is_whitespace());
    if text.is_empty() || text.starts_with("<msg ") || text.starts_with("<policy-file-request") {
        return None;
    }
    Some(if let Some(rest) = text.strip_prefix("%xt%") {
        // zm%<name>%<room>%<arg>%...
        let mut f = rest.split('%').skip(1);
        let name = f.next().unwrap_or("");
        match name {
            "cmd" => format!("cmd-{}", f.nth(1).unwrap_or("")),
            _ => name.to_string(),
        }
    } else {
        serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|v| v.pointer("/b/o/cmd").and_then(|c| c.as_str().map(str::to_owned)))
            .unwrap_or_default()
    })
}

/// A name as it may be shown: letters, digits, `_` and `-`, cut short.
fn shown(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).take(NAME_LEN).collect();
    if clean.is_empty() { "unreadable".into() } else { clean }
}

#[derive(Default)]
struct Marks {
    /// The first thing that may have changed items, as the reason says it.
    why: Option<String>,
    /// Unknown names seen, and how many of them were already read out.
    unknown: Vec<String>,
    read: usize,
    last_change: Option<Instant>,
}

/// One tab's watch over its outgoing messages. Idle until armed by a C# run.
#[derive(Default)]
pub struct ItemWatch {
    on: AtomicBool,
    marks: Mutex<Marks>,
}

impl ItemWatch {
    /// A run starts: forget the last one.
    pub fn arm(&self) {
        *self.marks.lock() = Marks::default();
        self.on.store(true, Ordering::Release);
    }

    pub fn disarm(&self) {
        self.on.store(false, Ordering::Release);
    }

    pub fn note(&self, data: &[u8]) {
        if !self.on.load(Ordering::Acquire) {
            return;
        }
        for name in names_of(data) {
            if !SAFE.contains(&name.as_str()) {
                self.mark(&name);
            }
        }
    }

    fn mark(&self, raw: &str) {
        let mut m = self.marks.lock();
        m.last_change = Some(Instant::now());
        let why = match CHANGERS.iter().find(|(n, _)| *n == raw) {
            Some((_, words)) => format!("it {words}"),
            None => {
                let name = shown(raw);
                if m.unknown.len() < 50 && !m.unknown.contains(&name) {
                    m.unknown.push(name.clone());
                }
                format!("it sent a game message BeastQuest doesn't know ({name})")
            }
        };
        m.why.get_or_insert(why);
    }

    /// Why the items may have changed since the run started.
    pub fn changed(&self) -> Option<String> {
        self.marks.lock().why.clone()
    }

    /// A trade or bank message went out this recently, so its answer may still be on the way.
    pub fn waiting(&self, within: Duration) -> bool {
        self.marks.lock().last_change.is_some_and(|t| t.elapsed() < within)
    }

    /// Unknown names not yet written to the run's log.
    pub fn new_unknown(&self) -> Vec<String> {
        let mut m = self.marks.lock();
        let out = m.unknown[m.read..].to_vec();
        m.read = m.unknown.len();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn armed() -> ItemWatch {
        let w = ItemWatch::default();
        w.arm();
        w
    }

    #[test]
    fn a_farm_run_of_listed_messages_changes_nothing() {
        let w = armed();
        for m in [
            "<msg t='sys'><body action='login' r='0'></body></msg>",
            "%xt%zm%cmd%1%tfer%Hero%battleon%",
            "%xt%zm%moveToCell%1%Enter%Spawn%\0",
            "%xt%zm%acceptQuest%1%11%",
            "%xt%zm%gar%1%0%a1>m:1%wvz%",
            "%xt%zm%getDrop%1%5%",
            "%xt%zm%tryQuestComplete%1%11%-1%false%wvz%",
            "%xt%zm%restRequest%1%%",
        ] {
            w.note(m.as_bytes());
        }
        assert_eq!(w.changed(), None);
    }

    #[test]
    fn each_changer_says_its_kind_and_keeps_no_text() {
        for (packet, words) in [
            ("%xt%zm%buyItem%1%14%55%900%", "it bought something"),
            ("%xt%zm%sellItem%1%14%1%77%", "it sold something"),
            ("%xt%zm%bankFromInv%1%14%77%", "it moved items at the bank"),
            ("%xt%zm%bankSwapInv%1%14%77%", "it moved items at the bank"),
            ("%xt%zm%enhanceItemShop%1%14%2%9%", "it enhanced an item"),
        ] {
            let w = armed();
            w.note(packet.as_bytes());
            assert_eq!(w.changed().as_deref(), Some(words), "{packet}");
            assert!(w.waiting(Duration::from_secs(10)));
        }
    }

    #[test]
    fn an_unknown_name_counts_and_is_cut_and_read_once() {
        let w = armed();
        w.note(b"%xt%zm%made<Up>Delete%1%secret words%");
        w.note(b"%xt%zm%made<Up>Delete%1%2%");
        assert_eq!(w.changed().as_deref(), Some("it sent a game message BeastQuest doesn't know (madeUpDelete)"));
        assert_eq!(w.new_unknown(), ["madeUpDelete"]);
        assert!(w.new_unknown().is_empty());
        let long = armed();
        long.note(format!("%xt%zm%{}%1%", "x".repeat(90)).as_bytes());
        assert_eq!(long.new_unknown()[0].len(), 40);
        let json = armed();
        json.note(br#"{"t":"xt","b":{"r":1,"o":{"cmd":"fakeDelete"}}}"#);
        assert_eq!(json.new_unknown(), ["fakeDelete"]);
        let cmd = armed();
        cmd.note(b"%xt%zm%cmd%1%dropitem%5%");
        assert_eq!(cmd.new_unknown(), ["cmd-dropitem"]);
    }

    #[test]
    fn a_name_is_compared_as_sent_and_every_message_of_a_send_is_checked() {
        let w = armed();
        w.note(b"%xt%zm%g!ar%1%0%");
        assert_eq!(w.changed().as_deref(), Some("it sent a game message BeastQuest doesn't know (gar)"));
        let w = armed();
        w.note(b"%xt%zm%gar%1%0%\0%xt%zm%buyItem%1%14%55%900%\0");
        assert_eq!(w.changed().as_deref(), Some("it bought something"));
    }

    #[test]
    fn nothing_counts_before_a_run_arms_it() {
        let w = ItemWatch::default();
        w.note(b"%xt%zm%buyItem%1%14%55%900%");
        assert_eq!(w.changed(), None);
    }
}
