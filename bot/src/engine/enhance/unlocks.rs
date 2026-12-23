//! Which enhancement unlocks the player holds (RF design 7.2, EN4). Read locally only: each
//! unlock quest's progress slot and value come from the facts file, and the player's value for
//! that slot comes from a [`QuestValues`] reader the caller supplies (the game's own quest value
//! for the slot). No quest is ever loaded for this. Until a quest's slot is known, the owner's
//! hand tick decides; with neither, the unlock is unknown and nothing that needs it is bought.

use super::model::Facts;
use std::collections::BTreeMap;

/// The player's progress value for a quest slot, read from the game state the client already
/// holds. `None` when it cannot be read.
pub trait QuestValues {
    fn quest_value(&self, slot: i32) -> Option<i32>;
}

impl<F: Fn(i32) -> Option<i32>> QuestValues for F {
    fn quest_value(&self, slot: i32) -> Option<i32> {
        self(slot)
    }
}

/// A reader that knows nothing (every unlock then comes from the hand ticks).
pub struct NoQuestValues;

impl QuestValues for NoQuestValues {
    fn quest_value(&self, _slot: i32) -> Option<i32> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnlockState {
    Unlocked,
    Locked,
    /// Neither the game state nor a hand tick says; treated as not unlocked.
    Unknown,
}

/// Where an unlock's state came from, for the Enhance tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnlockSource {
    /// The quest's slot value, read locally: `have` against the `value` that means done.
    QuestValue {
        slot: i32,
        value: i32,
        have: i32,
    },
    /// The owner's tick in the Enhance tab.
    HandTick,
    NotKnown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnlockStatus {
    pub name: String,
    pub label: String,
    pub quest: i32,
    pub state: UnlockState,
    pub source: UnlockSource,
    /// A further requirement the owner confirms by hand (a reputation rank).
    pub also: Option<String>,
}

/// Every unlock's state for one player.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnlockTable {
    by_name: BTreeMap<String, UnlockStatus>,
}

impl UnlockTable {
    /// Reads every unlock in the facts. A quest value read wins over a tick: the game's own
    /// state is right when they disagree. A quest that is done but has a further requirement
    /// (Hearty's reputation rank) counts as unlocked only once the owner ticks it.
    /// `ticks` maps an unlock name to the owner's tick (true: unlocked, false: not).
    pub fn read(facts: &Facts, quests: &dyn QuestValues, ticks: &BTreeMap<String, bool>) -> Self {
        let by_name = facts
            .unlocks
            .iter()
            .map(|u| {
                let tick = ticks.get(&u.name).copied();
                let read = u
                    .slot
                    .zip(u.value)
                    .and_then(|(slot, value)| Some((slot, value, quests.quest_value(slot)?)));
                // A quest is done once its slot value reaches the value (as Skua checks a
                // one-time quest). Unconfirmed against the live game, see the facts file.
                let (state, source) = match read {
                    Some((slot, value, have)) => {
                        let source = UnlockSource::QuestValue { slot, value, have };
                        let state = match (have >= value, u.also.is_some(), tick) {
                            (false, _, _) => UnlockState::Locked,
                            (true, false, _) | (true, true, Some(true)) => UnlockState::Unlocked,
                            (true, true, Some(false)) => UnlockState::Locked,
                            (true, true, None) => UnlockState::Unknown,
                        };
                        (state, source)
                    }
                    None => match tick {
                        Some(true) => (UnlockState::Unlocked, UnlockSource::HandTick),
                        Some(false) => (UnlockState::Locked, UnlockSource::HandTick),
                        None => (UnlockState::Unknown, UnlockSource::NotKnown),
                    },
                };
                let status = UnlockStatus {
                    name: u.name.clone(),
                    label: u.label.clone(),
                    quest: u.quest,
                    state,
                    source,
                    also: u.also.clone(),
                };
                (u.name.clone(), status)
            })
            .collect();
        Self { by_name }
    }

    /// A table with the given states and nothing else (an unlisted name reads as unknown).
    pub fn with_states<'a>(states: impl IntoIterator<Item = (&'a str, UnlockState)>) -> Self {
        let by_name = states
            .into_iter()
            .map(|(name, state)| {
                let status = UnlockStatus {
                    name: name.to_string(),
                    label: name.to_string(),
                    quest: 0,
                    state,
                    source: UnlockSource::HandTick,
                    also: None,
                };
                (name.to_string(), status)
            })
            .collect();
        Self { by_name }
    }

    pub fn state(&self, name: &str) -> UnlockState {
        self.by_name
            .get(name)
            .map_or(UnlockState::Unknown, |s| s.state)
    }

    pub fn status(&self, name: &str) -> Option<&UnlockStatus> {
        self.by_name.get(name)
    }

    /// All unlocks, by name.
    pub fn statuses(&self) -> impl Iterator<Item = &UnlockStatus> {
        self.by_name.values()
    }
}
