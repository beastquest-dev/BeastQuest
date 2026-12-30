//! What a run's game messages may have done to the owner's items. A sale or AC spend blocks its
//! automatic restart; ordinary farming and unknown packets are allowed.
//!
//! It reads every outgoing game message (the helper's, the app's and the game's own) and never
//! changes or delays a message.

use crate::network::handlers::progress_signals::shape::BUY_REQUEST_ITEM_FIELD;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};

/// No AC balance seen yet while logged in and loaded.
const UNKNOWN: i64 = i64::MIN;

/// Messages that may move or change items: a stuck-run rejoin waits for their answers.
const ITEM_MESSAGES: [&str; 6] = ["buyItem", "sellItem", "bankToInv", "bankFromInv", "bankSwapInv", "enhanceItemShop"];

/// The AC balance, only while the player is logged in and loaded. A logged-out or loading game
/// reports 0, which is not a spend. Reads in place, without cloning the player.
fn ac_balance(state: &crate::game::state::GameState) -> Option<i64> {
    let p = state.player.read();
    (p.logged_in && p.loaded).then_some(p.coins)
}

/// The raw name of each NUL-separated message in one send. The system protocol (`<msg ...>`:
/// login and keep-alive) cannot move items and is left out.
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

#[derive(Default)]
struct Marks {
    /// The first thing that may have changed items, as the reason says it.
    why: Option<String>,
    last_change: Option<Instant>,
}

/// One tab's watch over its outgoing messages. Idle until armed by a C# run.
pub struct ItemWatch {
    on: AtomicBool,
    /// The highest AC balance seen while logged in and loaded since the run started. AC earned
    /// during the run raises it, so a later spend is still a drop.
    ac_high: AtomicI64,
    marks: Mutex<Marks>,
}

impl Default for ItemWatch {
    fn default() -> Self {
        Self { on: AtomicBool::new(false), ac_high: AtomicI64::new(UNKNOWN), marks: Mutex::default() }
    }
}

impl ItemWatch {
    /// A run starts: forget the last one. `ac_balance` is `None` when the player is not logged in
    /// and loaded yet; the first balance seen once it is becomes the start.
    pub fn arm(&self, ac_balance: Option<i64>) {
        *self.marks.lock() = Marks::default();
        self.ac_high.store(ac_balance.unwrap_or(UNKNOWN), Ordering::Release);
        self.on.store(true, Ordering::Release);
    }

    pub fn disarm(&self) {
        self.on.store(false, Ordering::Release);
    }

    /// Compares the AC balance with the highest one seen, only while logged in and loaded. A
    /// drop marks the run as having spent AC.
    pub fn check_balance(&self, state: &crate::game::state::GameState) {
        if !self.on.load(Ordering::Acquire) {
            return;
        }
        let Some(coins) = ac_balance(state) else { return };
        let high = self.ac_high.fetch_max(coins, Ordering::AcqRel);
        if high != UNKNOWN && coins < high {
            self.mark("ac-balance-drop");
        }
    }

    pub fn note(&self, data: &[u8], state: &crate::game::state::GameState) {
        if !self.on.load(Ordering::Acquire) {
            return;
        }
        self.check_balance(state);
        for part in String::from_utf8_lossy(data).split('\0') {
            let Some(name) = name_of(part) else { continue };
            if !ITEM_MESSAGES.contains(&name.as_str()) {
                continue;
            }
            if name == "sellItem" {
                self.mark("sellItem");
                continue;
            }
            if name == "buyItem" {
                let item_id = part.split('%').nth(BUY_REQUEST_ITEM_FIELD).and_then(|s| s.parse::<i32>().ok());
                if item_id.is_some_and(|id| state.shop.read().as_ref().is_some_and(|s| s.items.iter().any(|i| i.item_id == id && i.ac && i.cost > 0))) {
                    self.mark("ac-buy");
                    continue;
                }
            }
            // Allowed, but its answer may still be on the way.
            self.marks.lock().last_change = Some(Instant::now());
        }
    }

    /// A change that blocks the restart.
    fn mark(&self, raw: &str) {
        let mut m = self.marks.lock();
        m.last_change = Some(Instant::now());
        let why = match raw {
            "sellItem" => "it sold an item".to_string(),
            "ac-balance-drop" | "ac-buy" => "it spent AdventureCoins (AC)".to_string(),
            _ => "it may have changed an item".to_string(),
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

}

#[cfg(test)]
mod tests {
    use super::*;

    fn armed() -> ItemWatch {
        let w = ItemWatch::default();
        w.arm(Some(0));
        w
    }

    fn player(logged_in: bool, loaded: bool, coins: i64) -> crate::game::state::PlayerSnapshot {
        crate::game::state::PlayerSnapshot { logged_in, loaded, coins, ..Default::default() }
    }

    #[test]
    fn a_logged_out_or_loading_zero_balance_is_not_a_spend() {
        let state = crate::game::state::GameState::default();
        let w = ItemWatch::default();
        w.arm(Some(500));
        state.update_player(player(false, false, 0));
        w.note(b"<msg t='sys'><body action='login' r='0'></body></msg>", &state);
        w.note(b"%xt%zm%firstJoin%1%", &state);
        state.update_player(player(true, false, 0));
        w.note(b"%xt%zm%moveToCell%1%Enter%Spawn%", &state);
        state.update_player(player(true, true, 500));
        w.note(b"%xt%zm%gar%1%0%", &state);
        assert_eq!(w.changed(), None);
    }

    #[test]
    fn ac_earned_then_spent_is_still_a_spend() {
        let state = crate::game::state::GameState::default();
        let w = ItemWatch::default();
        w.arm(Some(500));
        state.update_player(player(true, true, 700));
        w.note(b"%xt%zm%gar%1%0%", &state);
        assert_eq!(w.changed(), None);
        state.update_player(player(true, true, 600));
        w.check_balance(&state);
        assert_eq!(w.changed().as_deref(), Some("it spent AdventureCoins (AC)"));
    }

    #[test]
    fn every_item_message_waits_for_its_answer_but_only_sales_block() {
        let state = crate::game::state::GameState::default();
        for packet in [
            "%xt%zm%buyItem%1%14%55%900%",
            "%xt%zm%bankToInv%1%14%77%",
            "%xt%zm%bankFromInv%1%14%77%",
            "%xt%zm%bankSwapInv%1%14%77%",
            "%xt%zm%enhanceItemShop%1%14%2%9%",
        ] {
            let w = armed();
            w.note(packet.as_bytes(), &state);
            assert!(w.waiting(Duration::from_secs(60)), "{packet}");
            assert_eq!(w.changed(), None, "{packet}");
        }
        let w = armed();
        w.note(b"%xt%zm%gar%1%0%", &state);
        assert!(!w.waiting(Duration::from_secs(60)));
        w.note(b"%xt%zm%sellItem%1%14%1%77%", &state);
        assert!(w.waiting(Duration::from_secs(60)));
        assert_eq!(w.changed().as_deref(), Some("it sold an item"));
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
            w.note(m.as_bytes(), &crate::game::state::GameState::default());
        }
        assert_eq!(w.changed(), None);
    }

    #[test]
    fn ordinary_buys_bank_moves_and_unknown_packets_allow_restart() {
        let w = armed();
        let state = crate::game::state::GameState::default();
        for packet in [
            "%xt%zm%buyItem%1%14%55%900%",
            "%xt%zm%bankFromInv%1%14%77%",
            "%xt%zm%bankSwapInv%1%14%77%",
            "%xt%zm%enhanceItemShop%1%14%2%9%",
            "%xt%zm%fakeDelete%1%2%",
        ] {
            w.note(packet.as_bytes(), &state);
        }
        assert_eq!(w.changed(), None);
    }

    #[test]
    fn selling_and_ac_spend_block_restart() {
        let state = crate::game::state::GameState::default();
        let w = armed();
        w.note(b"%xt%zm%sellItem%1%14%1%77%", &state);
        assert_eq!(w.changed().as_deref(), Some("it sold an item"));

        let ac = armed();
        let mut shop = crate::game::state::ShopInfo::default();
        shop.items.push(crate::game::state::ShopItem { item_id: 14, cost: 100, ac: true, ..Default::default() });
        *state.shop.write() = Some(shop);
        ac.note(b"%xt%zm%buyItem%1%14%10%900%", &state);
        assert_eq!(ac.changed().as_deref(), Some("it spent AdventureCoins (AC)"));

        let drop = armed();
        state.update_player(player(true, true, -1));
        drop.note(b"%xt%zm%gar%1%0%", &state);
        assert_eq!(drop.changed().as_deref(), Some("it spent AdventureCoins (AC)"));
    }

    #[test]
    fn unknown_names_are_ignored_for_restart_safety() {
        let w = armed();
        w.note(b"%xt%zm%made<Up>Delete%1%secret words%", &crate::game::state::GameState::default());
        w.note(b"%xt%zm%made<Up>Delete%1%2%", &crate::game::state::GameState::default());
        assert_eq!(w.changed(), None);
        assert_eq!(w.changed(), None);
        let long = armed();
        long.note(format!("%xt%zm%{}%1%", "x".repeat(90)).as_bytes(), &crate::game::state::GameState::default());
        assert_eq!(long.changed(), None);
        let json = armed();
        json.note(br#"{"t":"xt","b":{"r":1,"o":{"cmd":"fakeDelete"}}}"#, &crate::game::state::GameState::default());
        assert_eq!(json.changed(), None);
        let cmd = armed();
        cmd.note(b"%xt%zm%cmd%1%dropitem%5%", &crate::game::state::GameState::default());
        assert_eq!(cmd.changed(), None);
    }

    #[test]
    fn a_name_is_compared_as_sent_and_every_message_of_a_send_is_checked() {
        let w = armed();
        w.note(b"%xt%zm%g!ar%1%0%", &crate::game::state::GameState::default());
        assert_eq!(w.changed(), None);
        let w = armed();
        w.note(b"%xt%zm%gar%1%0%\0%xt%zm%buyItem%1%14%55%900%\0", &crate::game::state::GameState::default());
        assert_eq!(w.changed(), None);
    }

    #[test]
    fn nothing_counts_before_a_run_arms_it() {
        let w = ItemWatch::default();
        w.note(b"%xt%zm%buyItem%1%14%55%900%", &crate::game::state::GameState::default());
        assert_eq!(w.changed(), None);
    }
}
