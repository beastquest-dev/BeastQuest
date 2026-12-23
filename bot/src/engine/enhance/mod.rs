//! Auto-enhance, data half (RF design section 7, package RF-ENH-MODEL): the enhancement facts
//! shipped with the app, the per-class picks a class setup stores, which unlocks the player
//! holds, which shop sells what, and the resolver that turns a class's priority lists into one
//! target or a reasoned skip per slot.
//!
//! Everything here is pure data and pure functions. Nothing sends a game message, opens a shop
//! or loads a quest; the executor that acts on a plan (RF-ENH-APPLY) is built separately, behind
//! the owner's switch, the spend ledger and the verified-use registry.

pub mod model;
pub mod resolver;
pub mod shops;
pub mod unlocks;

pub use model::{EnhancePicks, Entry, Facts, Holds, Kind, Pick, Piece, Pieces, Player, Slot};
pub use resolver::{
    ClassPicks, Conflict, Context, Outcome, PassedOver, Plan, Resolution, Skip, Target, Tried,
    Trigger, check_requested, plan, resolve_slot,
};
pub use shops::{Reach, Refusal};
pub use unlocks::{
    NoQuestValues, QuestValues, UnlockSource, UnlockState, UnlockStatus, UnlockTable,
};

#[cfg(test)]
mod tests;
