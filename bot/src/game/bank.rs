//! The bank as the game client keeps it. The client downloads the whole bank once, the first
//! time it is wanted: it fills `world.bankinfo`, then sets `world.myAvatar.bank`. No game message
//! carries the list, so it is read from the client.

use super::flash::Flash;
use super::state::GameState;
use serde_json::Value;

/// The one sign that the download ended, also for an empty bank.
const READY: &str = "world.myAvatar.bank";
const ITEMS: &str = "world.bankinfo.BankArray";

/// Reads the bank when the client has it. Returns whether the bank is known.
pub fn read(state: &GameState, flash: &Flash) -> bool {
    if state.bank_loaded() {
        return true;
    }
    // The bag comes with the new character, so a bank left over from another login is never read.
    if !state.is_logged_in() || state.inventory.read().is_empty() || !downloaded(flash) {
        return false;
    }
    let Ok(items) = flash.get::<Vec<Value>>(ITEMS) else {
        return false;
    };
    state.set_bank(&items);
    true
}

/// Asks the client to download the bank, as opening the bank window does but without the window.
/// Nothing is asked when the client has it.
pub fn ask(flash: &Flash) {
    if !downloaded(flash) {
        let _ = flash.call_game_function("getBank", &[]);
    }
}

fn downloaded(flash: &Flash) -> bool {
    flash.get::<Vec<Value>>(READY).is_ok()
}
