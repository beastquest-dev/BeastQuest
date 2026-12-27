//! What the character has, read from what the game already sent. A scan sends nothing to the
//! server. Only [`load_bank`] does, one request, and only when the bank was not read yet.
//!
//! Which one-time quests are done comes from the story text the game gets at login: seven
//! fields of up to 100 characters, one character for each story slot. So thousands of quests
//! cost seven local reads, plus a few local calls that check the text is read the right way.

use super::run::Standing;
use super::{Reading, rank_of_points};
use crate::bank;
use crate::engine::world::{Space, bank_space, inventory_space};
use crate::flash::Flash;
use crate::gbot::same_name;
use crate::host::{BotError, FlashArg};
use crate::state::{GameState, PlayerSnapshot};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const NOT_LOGGED_IN: &str = "log in first";
const STILL_LOADING: &str = "the character is still loading; scan again in a moment";
const CHANGED: &str = "the character changed during the scan; scan again";

/// The game's story fields. Only these are read by name: the object that holds them also holds
/// account details.
const STORY_FIELDS: [&str; 7] = [
    "world.myAvatar.objData.strQuests",
    "world.myAvatar.objData.strQuests2",
    "world.myAvatar.objData.strQuests3",
    "world.myAvatar.objData.strQuests4",
    "world.myAvatar.objData.strQuests5",
    "world.myAvatar.objData.strQuests6",
    "world.myAvatar.objData.strQuests7",
];
const SLOTS_PER_FIELD: usize = 100;

/// The highest story step one character can hold.
pub const TOP_STORY_VALUE: i32 = 35;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedClass {
    pub name: String,
    pub rank: Reading<u32>,
    pub in_bank: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedReputation {
    /// The game's id for it, when the game gave one.
    pub id: Option<i32>,
    pub name: String,
    pub rank: u32,
}

/// The story step reached in each slot, one field at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stories {
    pub fields: Vec<Reading<Vec<u8>>>,
}

/// One character, as far as the game has told us. It holds no account name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub level: Reading<u32>,
    pub xp: Reading<i64>,
    pub gold: Reading<i64>,
    pub acs: Reading<i64>,
    pub member: Reading<bool>,
    /// The classes seen so far.
    pub classes: Vec<OwnedClass>,
    /// Known when `classes` holds every class owned; otherwise says why it may not.
    pub all_classes: Reading<()>,
    pub reputations: Reading<Vec<OwnedReputation>>,
    /// All points earned, for the reputations whose points the game gave.
    pub reputation_points: BTreeMap<i32, i64>,
    /// Known once every reputation row was read, so one without a row was never started.
    pub all_reputations: Reading<()>,
    pub bag: Reading<Space>,
    pub bank: Reading<Space>,
    pub stories: Reading<Stories>,
}

impl Scan {
    /// A scan that knows nothing, for the reason given.
    pub fn nothing(why: &str) -> Self {
        Self {
            level: Reading::unknown(why),
            xp: Reading::unknown(why),
            gold: Reading::unknown(why),
            acs: Reading::unknown(why),
            member: Reading::unknown(why),
            classes: Vec::new(),
            all_classes: Reading::unknown(why),
            reputations: Reading::unknown(why),
            all_reputations: Reading::unknown(why),
            reputation_points: BTreeMap::new(),
            bag: Reading::unknown(why),
            bank: Reading::unknown(why),
            stories: Reading::unknown(why),
        }
    }

    pub fn class(&self, name: &str) -> Option<&OwnedClass> {
        self.classes.iter().find(|c| same_name(&c.name, name))
    }

    /// Whether the character owns a class. "No" needs both the bag and the bank.
    pub fn owns_class(&self, name: &str) -> Reading<bool> {
        if self.class(name).is_some() {
            return Reading::Known(true);
        }
        match &self.all_classes {
            Reading::Known(()) => Reading::Known(false),
            Reading::Unknown(why) => Reading::unknown(why),
        }
    }

    pub fn reputation_rank(&self, id: i32) -> Reading<u32> {
        match &self.reputations {
            Reading::Unknown(why) => Reading::unknown(why),
            Reading::Known(all) => all.iter().find(|r| r.id == Some(id)).map_or_else(
                || match &self.all_reputations {
                    Reading::Known(()) => Reading::Known(1),
                    Reading::Unknown(why) => Reading::unknown(why),
                },
                |r| Reading::Known(r.rank),
            ),
        }
    }

    /// All points earned in a reputation: 0 for one that was never started.
    pub fn points_in(&self, id: i32) -> Option<i64> {
        let started = || self.reputations.known()?.iter().find(|r| r.id == Some(id));
        self.reputation_points.get(&id).copied().or_else(|| {
            self.all_reputations.known()?;
            started().is_none().then_some(0)
        })
    }

    /// The step reached in a story slot.
    pub fn story_step(&self, slot: i32) -> Reading<i32> {
        // Slot 0 is also what a quest without a record can carry, so it proves nothing.
        let Some(at) = usize::try_from(slot).ok().filter(|s| *s > 0) else {
            return Reading::unknown("the game keeps no clear record for this story");
        };
        let stories = match &self.stories {
            Reading::Known(s) => s,
            Reading::Unknown(why) => return Reading::unknown(why),
        };
        match stories.fields.get(at / SLOTS_PER_FIELD) {
            None => Reading::unknown("the game keeps no record for this story"),
            Some(Reading::Unknown(why)) => Reading::unknown(why),
            Some(Reading::Known(steps)) => steps.get(at % SLOTS_PER_FIELD).map_or_else(
                || Reading::unknown("the game did not send this story"),
                |v| Reading::Known(i32::from(*v)),
            ),
        }
    }

    /// Whether a story step is done. Quests that share a slot and a step share the answer: it
    /// says the step is done, not which of those quests did it.
    pub fn story_step_done(&self, slot: i32, value: i32) -> Reading<bool> {
        if !(1..=TOP_STORY_VALUE).contains(&value) {
            return Reading::unknown("the game keeps no clear record for this quest");
        }
        match self.story_step(slot) {
            Reading::Known(step) => Reading::Known(step >= value),
            Reading::Unknown(why) => Reading::Unknown(why),
        }
    }
}

/// Reads the character. It sends nothing to the server.
pub fn scan(state: &GameState, flash: &Flash) -> Scan {
    let player = state.snapshot();
    if !player.logged_in || player.level <= 0 {
        return Scan::nothing(NOT_LOGGED_IN);
    }
    // No character has an empty bag, so an empty one means the game is still loading, and a 0 can
    // be a value it has not sent yet.
    if state.inventory.read().is_empty() {
        return Scan::nothing(STILL_LOADING);
    }
    let bank_read = state.bank_loaded();
    let classes = read_classes(state, &player, bank_read);
    let rows = flash.get::<Option<Vec<Value>>>("world.myAvatar.factions").ok().flatten();
    let out = Scan {
        level: u32::try_from(player.level).map_or_else(
            |_| Reading::unknown("the game sent no level"),
            Reading::Known,
        ),
        xp: Reading::Known(player.xp),
        gold: Reading::Known(player.gold),
        acs: Reading::Known(player.coins),
        member: Reading::Known(player.member),
        classes,
        all_classes: if bank_read {
            Reading::Known(())
        } else {
            Reading::unknown("the bank is not read yet")
        },
        reputations: read_reputations(rows.as_deref()),
        all_reputations: read_all_reputations(rows.as_deref().unwrap_or_default()),
        reputation_points: read_points(rows.as_deref().unwrap_or_default()),
        bag: space(inventory_space(state)),
        bank: space(bank_space(state)),
        stories: read_stories(flash),
    };
    // A log out or a switch part way through would mix two characters.
    let after = state.snapshot();
    if !after.logged_in || after.uid != player.uid || after.username != player.username {
        return Scan::nothing(CHANGED);
    }
    out
}

fn space(read: Option<Space>) -> Reading<Space> {
    read.map_or_else(
        || Reading::unknown("the game has not sent it yet"),
        Reading::Known,
    )
}

/// Class points are the count on the class item. The class being worn proves that: its rank
/// from points has to be the rank the game shows. If not, no other rank is claimed.
fn read_classes(state: &GameState, player: &PlayerSnapshot, bank_read: bool) -> Vec<OwnedClass> {
    let mut found: Vec<(String, i64, bool)> = Vec::new();
    let mut take = |items: Vec<crate::state::SimpleItem>, in_bank: bool| {
        found.extend(
            items
                .into_iter()
                .filter(|i| i.category.eq_ignore_ascii_case("Class"))
                .map(|i| (i.name, i64::from(i.qty), in_bank)),
        );
    };
    take(state.inventory_list(), false);
    if bank_read {
        take(state.bank_list(), true);
    }
    let shown = u32::try_from(player.class_rank).ok().filter(|r| *r > 0);
    let worn = |name: &str| same_name(name, &player.class_name);
    let agrees = found
        .iter()
        .find(|(name, _, in_bank)| !in_bank && worn(name))
        .is_some_and(|(_, points, _)| Some(rank_of_points(*points)) == shown);
    found
        .into_iter()
        .map(|(name, points, in_bank)| {
            let rank = match shown {
                Some(rank) if !in_bank && worn(&name) => Reading::Known(rank),
                _ if agrees => Reading::Known(rank_of_points(points)),
                _ => Reading::unknown("the class points do not match the rank the game shows"),
            };
            OwnedClass {
                name,
                rank,
                in_bank,
            }
        })
        .collect()
}

fn read_reputations(rows: Option<&[Value]>) -> Reading<Vec<OwnedReputation>> {
    let Some(rows) = rows else {
        return Reading::unknown("the reputations could not be read");
    };
    let all: Vec<OwnedReputation> = rows
        .iter()
        .filter_map(|row| {
            Some(OwnedReputation {
                id: whole(row.get("FactionID")).and_then(|n| i32::try_from(n).ok()),
                name: row.get("sName")?.as_str()?.trim().to_string(),
                rank: whole(row.get("iRank")).and_then(|n| u32::try_from(n).ok())?,
            })
        })
        .collect();
    if all.is_empty() {
        return Reading::unknown("the game has not sent the reputations yet");
    }
    Reading::Known(all)
}

fn read_all_reputations(rows: &[Value]) -> Reading<()> {
    let read = |row: &Value| {
        whole(row.get("FactionID")).is_some()
            && whole(row.get("iRank")).is_some()
            && row.get("sName").is_some_and(Value::is_string)
    };
    if rows.is_empty() {
        return Reading::unknown("the game has not sent the reputations yet");
    }
    if rows.iter().all(read) {
        Reading::Known(())
    } else {
        Reading::unknown("the game did not list this reputation for this character")
    }
}

fn read_points(rows: &[Value]) -> BTreeMap<i32, i64> {
    rows.iter()
        .filter_map(|row| i32::try_from(whole(row.get("FactionID"))?).ok())
        .filter_map(|id| Some((id, Standing::read(rows, id)?.points?)))
        .collect()
}

/// A whole number the game sent as a number or as text.
fn whole(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::String(s) => s.trim().parse().ok(),
        // ActionScript numbers can arrive as 7.0.
        v => v.as_i64().or_else(|| {
            v.as_f64()
                .filter(|n| n.fract() == 0.0 && n.abs() < 1e15)
                .map(|n| n as i64)
        }),
    }
}

fn read_stories(flash: &Flash) -> Reading<Stories> {
    let fields: Vec<Reading<Vec<u8>>> = STORY_FIELDS
        .iter()
        .map(|path| read_field(flash.get::<Option<String>>(path)))
        .collect();
    let mut checked = 0;
    for (n, field) in fields.iter().enumerate() {
        let Some(steps) = field.known() else { continue };
        for at in places_to_check(steps) {
            checked += 1;
            match quest_value(flash, n * SLOTS_PER_FIELD + at) {
                Some(v) if v == i64::from(steps[at]) => {}
                Some(_) => {
                    return Reading::unknown(
                        "the story record does not match the game's own answer",
                    );
                }
                None => return Reading::unknown("the game did not answer for a story"),
            }
        }
    }
    if checked == 0 {
        // Say what is wrong with the first field; with none readable they rarely differ.
        let why = fields
            .first()
            .and_then(Reading::why)
            .unwrap_or("the stories could not be read");
        return Reading::unknown(why);
    }
    Reading::Known(Stories { fields })
}

/// Both ends of a field, so both sides of every 100 boundary are compared, and one started
/// story, because zeros agree with nearly anything.
fn places_to_check(steps: &[u8]) -> Vec<usize> {
    let mut places = vec![0, steps.len().saturating_sub(1)];
    places.extend(steps.iter().position(|v| *v > 0));
    places.sort_unstable();
    places.dedup();
    places
}

fn read_field(raw: Result<Option<String>, BotError>) -> Reading<Vec<u8>> {
    let text = match raw {
        Ok(Some(text)) if !text.is_empty() => text,
        Ok(_) => return Reading::unknown("the game did not send this story"),
        Err(_) => return Reading::unknown("the story record could not be read"),
    };
    let steps: Option<Vec<u8>> = text
        .bytes()
        .map(|c| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'A'..=b'Z' => Some(c - b'A' + 10),
            _ => None,
        })
        .collect();
    match steps {
        Some(steps) if steps.len() > SLOTS_PER_FIELD => {
            Reading::unknown("the story record is longer than expected")
        }
        // Fast Travel can open every map by filling the record in, which hides the real one.
        Some(steps) if steps.iter().all(|v| i32::from(*v) == TOP_STORY_VALUE) => Reading::unknown(
            "Fast Travel has unlocked every map, which hides the real record; log in again",
        ),
        Some(steps) => Reading::Known(steps),
        None => Reading::unknown("the story record is not in the expected form"),
    }
}

/// The game's own answer for one slot. It is a local call.
fn quest_value(flash: &Flash, slot: usize) -> Option<i64> {
    let slot = f64::from(u32::try_from(slot).ok()?);
    let raw = flash
        .call_game_function("world.getQuestValue", &[FlashArg::Number(slot)])
        .ok()?;
    whole(Some(&serde_json::from_str(raw.trim()).ok()?))
}

/// Loads the bank through `open`, called one time at most and not at all when `read` finds it
/// before. Returns whether the bank is read. It waits, so never call it on the window's thread.
pub fn load_bank(
    state: &GameState,
    read: &dyn Fn() -> bool,
    open: impl FnOnce(),
    alive: &dyn Fn() -> bool,
    wait: Duration,
) -> bool {
    if read() {
        return true;
    }
    if !state.is_logged_in() || !alive() {
        return false;
    }
    open();
    let end = Instant::now() + wait;
    while alive() && Instant::now() < end {
        if read() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    read()
}

/// [`load_bank`] in the running game. This is the one request of a full scan. The game downloads
/// the bank as it does for its own bank window, which stays closed.
pub fn load_bank_in_game(bot: &std::sync::Arc<crate::Bot>, alive: &dyn Fn() -> bool) -> bool {
    let Some(flash) = bot.flash() else {
        return bot.state.bank_loaded();
    };
    load_bank(
        &bot.state,
        &|| bank::read(&bot.state, &flash),
        || bank::ask(&flash),
        alive,
        Duration::from_millis(crate::engine::pace::ms::BANK_LOAD),
    )
}
