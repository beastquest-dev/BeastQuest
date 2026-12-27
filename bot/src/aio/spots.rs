//! Where AIO Beast fights for levels and gold: the table in `data/aio/farm-spots.json`, the pick
//! for a character, and the quest chain that farms one spot.
//!
//! A rate in the table was timed in the game and holds for the level and gear it was timed with.
//! A spot nobody has timed says so, and is offered only after every timed spot that fits.

use std::sync::OnceLock;

use serde::Deserialize;

use crate::gbot::BotCommand;
use crate::script_library::chain::{ChainStep, CompiledChain, FarmSection, QuestChain};

const SHIPPED: &str = include_str!("../../data/aio/farm-spots.json");

/// The highest character level.
const TOP_LEVEL: u32 = 100;

/// What a spot gave when it was timed, and at what level and gear.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measured {
    pub xp_per_min: u32,
    pub gold_per_min: u32,
    pub level: u32,
    /// Level, gear and date in plain words. Never a character's name.
    pub with: String,
    pub minutes: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spot {
    pub id: String,
    pub map: String,
    pub room: String,
    pub pad: String,
    /// Monster names, or `*` for every monster in the room.
    pub monsters: Vec<String>,
    pub monster_levels: Vec<u32>,
    /// A quest that the kills here complete again and again.
    pub quest: Option<i32>,
    pub min_level: u32,
    pub max_level: u32,
    /// Only members can use the spot or its quest.
    pub members: bool,
    pub measured: Option<Measured>,
}

/// What the player needs from a spot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Xp,
    Gold,
}

/// The character a spot is picked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fighter {
    pub level: u32,
    /// Known to be a member. Not known counts as no.
    pub member: bool,
}

impl Spot {
    pub const fn fits(&self, who: Fighter) -> bool {
        self.min_level <= who.level && who.level <= self.max_level && (who.member || !self.members)
    }

    /// The timed rate a minute, if the spot was timed.
    pub fn rate(&self, need: Need) -> Option<u32> {
        self.measured.as_ref().map(|m| match need {
            Need::Xp => m.xp_per_min,
            Need::Gold => m.gold_per_min,
        })
    }

    /// The spot as the player reads it.
    pub fn label(&self) -> String {
        format!("{} {}", self.map, self.room)
    }

    /// How far the monsters are from `level`, by the strongest one.
    fn distance(&self, level: u32) -> u32 {
        self.monster_levels.iter().max().map_or(u32::MAX, |m| m.abs_diff(level))
    }

    /// The name its chain runs under, which its pay is remembered by.
    pub fn name(&self) -> String {
        format!("AIO Beast: {}", self.label())
    }

    /// The chain that farms this spot until it is stopped.
    ///
    /// A hunt follows its monster to other rooms once this one is empty. With `*` that could be
    /// any room of the map, so the kills here stay in the room and wait for the next monster.
    pub fn chain(&self) -> Result<CompiledChain, String> {
        let mut line = ChainStep::new(self.quest.unwrap_or(0), &self.map);
        line.cell.clone_from(&self.room);
        line.pad.clone_from(&self.pad);
        line.monsters.clone_from(&self.monsters);
        let mut chain = QuestChain::new(&self.name());
        chain.farm = Some(FarmSection { steps: vec![line], passes: 0 });
        let mut compiled = chain.compile()?;
        for command in &mut compiled.config.commands {
            if let BotCommand::Kill { hunt, .. } = command {
                *hunt = false;
            }
        }
        Ok(compiled)
    }

    fn check(&self) -> Result<(), String> {
        let bad = |what: &str| Err(format!("Farm spot {}: {what}", self.id));
        if [&self.id, &self.map, &self.room, &self.pad].iter().any(|s| s.trim().is_empty()) {
            return bad("a name is empty.");
        }
        if self.monsters.is_empty() || self.monster_levels.is_empty() {
            return bad("no monsters.");
        }
        if self.quest.is_some_and(|q| q <= 0) {
            return bad("the quest number is wrong.");
        }
        if self.min_level == 0 || self.min_level > self.max_level || self.max_level > TOP_LEVEL {
            return bad("the level range is wrong.");
        }
        if self.measured.as_ref().is_some_and(|m| m.minutes <= 0.0 || m.level == 0) {
            return bad("the timing is not complete.");
        }
        self.chain().map(|_| ()).or_else(|e| bad(&e))
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SpotFile {
    version: u32,
    spots: Vec<Spot>,
}

/// Every known farm spot.
#[derive(Clone, Debug, Default)]
pub struct SpotBook {
    spots: Vec<Spot>,
}

impl SpotBook {
    /// The table that comes with the app.
    pub fn shipped() -> Result<&'static Self, String> {
        static BOOK: OnceLock<Result<SpotBook, String>> = OnceLock::new();
        BOOK.get_or_init(|| Self::parse(SHIPPED)).as_ref().map_err(Clone::clone)
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        let file: SpotFile =
            serde_json::from_str(raw).map_err(|e| format!("The farm spot table can't be read: {e}"))?;
        if file.version != 1 {
            return Err(format!("The farm spot table has version {}, not 1.", file.version));
        }
        for (i, spot) in file.spots.iter().enumerate() {
            spot.check()?;
            if file.spots[..i].iter().any(|s| s.id == spot.id) {
                return Err(format!("Farm spot {} is listed twice.", spot.id));
            }
        }
        Ok(Self { spots: file.spots })
    }

    pub fn spots(&self) -> &[Spot] {
        &self.spots
    }

    /// The spots that fit, best first: timed ones by their rate, then the others by how close
    /// their monsters are to the character's level, one with a quest first.
    pub fn ranked(&self, need: Need, who: Fighter) -> Vec<&Spot> {
        let mut fit: Vec<&Spot> = self.spots.iter().filter(|s| s.fits(who)).collect();
        fit.sort_by_key(|s| {
            let rate = s.rate(need);
            (
                rate.is_none(),
                std::cmp::Reverse(rate.unwrap_or(0)),
                s.distance(who.level),
                s.quest.is_none(),
            )
        });
        fit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(level: u32) -> Fighter {
        Fighter { level, member: false }
    }

    fn ids(book: &SpotBook, need: Need, who: Fighter) -> Vec<&str> {
        book.ranked(need, who).iter().map(|s| s.id.as_str()).collect()
    }

    fn spot(id: &str, extra: &str) -> String {
        format!(
            r#"{{"id":"{id}","map":"arena","room":"r2","pad":"Left","monsters":["*"],"monster_levels":[10],"quest":null,"min_level":1,"max_level":20,{extra}}}"#
        )
    }

    fn book(spots: &[String]) -> Result<SpotBook, String> {
        SpotBook::parse(&format!(r#"{{"version":1,"spots":[{}]}}"#, spots.join(",")))
    }

    #[test]
    fn the_shipped_table_has_a_spot_for_every_level() {
        let shipped = SpotBook::shipped().unwrap();
        for level in 1..=TOP_LEVEL {
            assert!(!shipped.ranked(Need::Xp, at(level)).is_empty(), "level {level}");
        }
        assert_eq!(shipped.spots().iter().filter(|s| s.measured.is_some()).count(), 4);
    }

    #[test]
    fn the_best_timed_spot_comes_first_and_untimed_ones_last() {
        let shipped = SpotBook::shipped().unwrap();
        for need in [Need::Xp, Need::Gold] {
            let list = shipped.ranked(need, at(14));
            assert_eq!(list[0].id, "battlegrounda-r3");
            assert_eq!(list[1].id, "icestormarena-r6");
            let first_untimed = list.iter().position(|s| s.measured.is_none()).unwrap();
            assert!(list[first_untimed..].iter().all(|s| s.measured.is_none()));
        }
        // The quest room stops at level 15, so the next level moves on.
        assert_eq!(ids(shipped, Need::Xp, at(16))[0], "icestormarena-r6");
        // Nothing is timed for level 40: the closest monsters win.
        assert_eq!(ids(shipped, Need::Xp, at(40))[0], "icestormarena-r11");
    }

    #[test]
    fn a_members_spot_needs_a_known_member() {
        let b = book(&[spot("a", r#""members":true,"measured":null"#)]).unwrap();
        assert!(b.ranked(Need::Xp, at(5)).is_empty());
        assert_eq!(ids(&b, Need::Xp, Fighter { level: 5, member: true }), ["a"]);
    }

    #[test]
    fn gold_and_xp_are_ranked_by_their_own_rate() {
        let timed = |xp, gold| {
            format!(
                r#""members":false,"measured":{{"xp_per_min":{xp},"gold_per_min":{gold},"level":9,"with":"Any","minutes":5}}"#
            )
        };
        let b = book(&[spot("xp", &timed(100, 1)), spot("gold", &timed(1, 100))]).unwrap();
        assert_eq!(ids(&b, Need::Xp, at(9)), ["xp", "gold"]);
        assert_eq!(ids(&b, Need::Gold, at(9)), ["gold", "xp"]);
    }

    #[test]
    fn a_broken_table_is_refused_with_the_reason() {
        let ok = spot("a", r#""members":false,"measured":null"#);
        assert!(book(&[ok.clone(), ok.clone()]).unwrap_err().contains("listed twice"));
        assert!(book(&[ok.replace("\"min_level\":1", "\"min_level\":30")]).unwrap_err().contains("level range"));
        assert!(book(&[ok.replace("[\"*\"]", "[]")]).unwrap_err().contains("no monsters"));
        assert!(SpotBook::parse(r#"{"version":2,"spots":[]}"#).unwrap_err().contains("version 2"));
    }

    #[test]
    fn a_spots_chain_stays_in_its_room_and_takes_nothing() {
        for spot in SpotBook::shipped().unwrap().spots() {
            let chain = spot.chain().unwrap();
            let commands = &chain.config.commands;
            let mut kills = 0;
            for c in commands {
                match c {
                    BotCommand::Kill { hunt, .. } => {
                        assert!(!hunt, "{} would leave its room", spot.id);
                        kills += 1;
                    }
                    BotCommand::Join { map, cell, .. } => {
                        assert_eq!((map, cell), (&spot.map, &spot.room));
                    }
                    BotCommand::KillFor { .. } | BotCommand::ShortHunt { .. } | BotCommand::QuestHunt { .. } => {
                        panic!("{} hunts outside its room", spot.id)
                    }
                    _ => {}
                }
            }
            assert!(kills > 0, "{}", spot.id);
            assert!(!chain.config.enable_pickup && chain.config.drops.is_empty());
            assert_eq!(chain.plan.passes, Some(0));
        }
    }
}
