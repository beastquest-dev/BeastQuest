//! What AIO Beast knows about monsters and about how hard the character hits, so it never
//! stays at a fight it can't win. Kept in the character's file, next to the measured times.
//!
//! Map and monster names are game text: data only, and cut to a fixed length.

use crate::script_library::chain::{ChainStep, QuestChain};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// With measured damage, a monster that takes longer than this to kill is too strong. Far
/// above any farm monster a character can handle, and six kills still fit in the time one
/// quest may take.
const KILL_LIMIT: u64 = 300;
/// Without a measure: this many levels above the character, and also `HARD_HP` times its HP.
const LEVELS_ABOVE: i64 = 20;
/// Alone, either number refuses farms that work: a high monster with little HP dies anyway.
const HARD_HP: i64 = 20;
/// At any level, a monster with this many times the character's HP is a boss for a group.
const BOSS_HP: i64 = 200;
/// Damage counts only against monsters up to this far above the character. Higher ones shrug
/// off most hits, which says nothing about the others.
const MEASURE_ABOVE: i64 = 10;
/// Milliseconds of fighting before the measure is trusted.
const DAMAGE_NEEDS: u64 = 20_000;
/// Older damage times (in milliseconds) are halved past this, so new gear shows soon.
const DAMAGE_KEEPS: u64 = 600_000;
const FARM_KEEPS: u64 = 4 * 3600;
const MAX_SEEN: usize = 300;
const MAX_FARMS: usize = 100;
const MAX_LEVELS: usize = 20;
const MAX_NAME: usize = 64;
const MAX_DEATHS: usize = 100;
/// Deaths to one monster without a kill that make it too strong.
const DEADLY: u32 = 2;
/// Levels after which what was too strong gets a new try: what the character did before says
/// little about it by then.
pub const TRY_AGAIN: u32 = 3;
pub const TOP_LEVEL: u32 = 100;
const MAX_WAITS: usize = 100;
/// A new version can know a better farm or an easier way, so it does not keep the old waits.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Worn enhancement levels, added up over all pieces, that make a clearly stronger character.
const GEAR_GAIN: i32 = 5;
/// The same for max HP within one level, in percent.
const HP_GAIN: i64 = 8;
/// How many of the last kills and deaths are looked at: half of them deaths is too many.
const LAST_FIGHTS: usize = 10;
/// Deaths in twice as many fights that still count as going well.
const WENT_WELL: usize = 5;
/// A kill of a monster nobody measured yet, with the way to it.
const TYPICAL_KILL_SECS: u64 = 15;
/// Handing in a quest and taking it again.
const TURN_IN_SECS: u64 = 6;
/// Going from the place of one quest line to the next.
const MOVE_SECS: u64 = 6;
/// A farm left sooner than this says nothing about how fast it is.
const TELLS_SOMETHING: Duration = Duration::from_secs(60);

/// One monster of the map, as the game sent it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Monster {
    pub id: i32,
    pub name: String,
    pub level: i32,
    pub hp: i32,
    pub max_hp: i32,
}

/// The map the character stands in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Room {
    pub map: String,
    /// The character's own HP, 0 when not sent.
    pub max_hp: i32,
    /// The monster the character targets, 0 for none.
    pub target: i32,
    pub monsters: Vec<Monster>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub map: String,
    pub name: String,
    pub level: i32,
    pub max_hp: i32,
    /// Unix seconds.
    pub date: u64,
}

/// Deaths to one monster since the last kill on its map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Death {
    pub map: String,
    pub name: String,
    /// The character's level when it died.
    pub level: u32,
    pub monster_level: i32,
    pub max_hp: i32,
    pub count: u32,
}

/// A map and the monsters to kill there.
pub type Place<'a> = (&'a str, &'a [String]);

/// The places of the chain's own lines and of the lines it farms.
pub fn places(chain: &QuestChain) -> Vec<Place<'_>> {
    lines(chain).map(|step| (step.map.as_str(), step.monsters.as_slice())).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sum {
    /// Seconds, except in [`Memory`]'s damage, where it is milliseconds: a hit comes every second
    /// or so, and whole seconds would drop most of each one's time.
    pub seconds: u64,
    pub total: u64,
}

impl Sum {
    fn add(&mut self, seconds: u64, total: u64, keep: u64) {
        self.seconds = self.seconds.saturating_add(seconds);
        self.total = self.total.saturating_add(total);
        while self.seconds > keep {
            self.seconds /= 2;
            self.total /= 2;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct FarmTime {
    /// The lowest level the farm paid at.
    pub level: u32,
    pub paid: Sum,
    /// What it can bring at most, from a try that paid nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_most: Option<AtMost>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct AtMost {
    pub level: u32,
    pub per_min: u64,
}

/// Where a number comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    /// The farm paid it.
    Measured,
    /// From the HP of its monsters and the damage this character does.
    Estimated,
    /// At least one of its monsters is unknown, so a typical kill stands in.
    Guessed,
}

impl Known {
    pub fn word(self) -> &'static str {
        match self {
            Self::Measured => "measured",
            Self::Estimated => "estimated",
            Self::Guessed => "guessed",
        }
    }
}

/// Points a minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub per_min: u64,
    pub known: Known,
}

impl Rate {
    /// 1.5 times as fast. Less is not worth a change, and two near-equal farms must not take turns.
    pub fn clearly_beats(self, per_min: u64) -> bool {
        self.per_min > 0 && self.per_min.saturating_mul(2) >= per_min.saturating_mul(3)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Memory {
    #[serde(default)]
    monsters: Vec<Seen>,
    /// By character level, over milliseconds. The older file kept whole seconds under another
    /// name, which is left behind and measured again.
    #[serde(default, rename = "damage_ms")]
    damage: BTreeMap<u32, Sum>,
    /// By farm, under the name of its quest chain.
    #[serde(default)]
    farms: BTreeMap<String, FarmTime>,
    #[serde(default)]
    deaths: Vec<Death>,
    /// Goals put off until a level, by title.
    #[serde(default)]
    waits: BTreeMap<String, Wait>,
    /// How strong the character was when the rest was learned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    strength: Option<Strength>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Strength {
    #[serde(default)]
    pub level: u32,
    #[serde(default)]
    pub max_hp: i32,
    /// The enhancement levels of everything worn, added up.
    #[serde(default)]
    pub gear: i32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Wait {
    #[serde(default)]
    until: u32,
    #[serde(default)]
    why: String,
    #[serde(default)]
    version: String,
}

fn cut(text: &str) -> String {
    text.trim().chars().take(MAX_NAME).collect()
}

/// A map without its room number, so "wardwarf-1234" is "wardwarf".
fn base(map: &str) -> String {
    cut(map.split('-').next().unwrap_or_default()).to_ascii_lowercase()
}

/// The chain's own lines and the lines it farms.
fn lines(chain: &QuestChain) -> impl Iterator<Item = &ChainStep> {
    chain.steps.iter().chain(chain.farm.iter().flat_map(|farm| &farm.steps))
}

fn accepts(monsters: &[String], name: &str) -> bool {
    monsters.iter().any(|want| want == "*" || cut(want).eq_ignore_ascii_case(name))
}

/// The end of a reason: who it is too much for.
fn who(level: u32, own_hp: i32) -> String {
    if own_hp > 0 {
        format!("level {level} with {} HP", grouped(own_hp))
    } else {
        format!("level {level}")
    }
}

/// One look at a fight.
#[derive(Clone, Copy, Debug)]
pub struct Round {
    pub level: u32,
    /// XP or gold came in since the last look, so something was killed.
    pub gained: bool,
    /// Deaths since the last look.
    pub died: u64,
}

#[derive(Clone, Debug)]
struct Foe {
    id: i32,
    map: String,
    name: String,
    level: i32,
    hp: i32,
    max_hp: i32,
}

impl Foe {
    /// Whether something else must have died: this one is still being fought, hurt and not healed.
    fn still_up(&self, room: &Room) -> bool {
        base(&room.map) != self.map
            || (room.target == self.id
                && room
                    .monsters
                    .iter()
                    .any(|m| m.id == self.id && m.hp > 0 && m.hp < m.max_hp && m.hp <= self.hp))
    }
}

/// What one run of a place has shown so far.
#[derive(Debug, Default)]
pub struct Fight {
    checked: HashSet<String>,
    /// The monster last targeted. A death clears the target.
    foe: Option<Foe>,
    /// The last fights at `level`, oldest first: `true` is a death, `false` a kill.
    last: VecDeque<bool>,
    level: u32,
    /// It went well here for a while, so one bad stretch is not enough to give it up.
    went_well: bool,
}

impl Fight {
    /// Why the last fights cost too much: the character died in at least half of them. A place
    /// that has paid or went well before gets twice as many fights to recover.
    fn costly(&mut self, round: Round, paid: bool, own_hp: i32) -> Option<String> {
        if self.level != round.level {
            (self.level, self.last) = (round.level, VecDeque::new());
        }
        if round.gained {
            self.last.push_back(false);
        }
        self.last.extend((0..round.died.min(LAST_FIGHTS as u64)).map(|_| true));
        while self.last.len() > 2 * LAST_FIGHTS {
            self.last.pop_front();
        }
        let deaths = |fights: usize| self.last.iter().rev().take(fights).filter(|died| **died).count();
        self.went_well |= self.last.len() == 2 * LAST_FIGHTS && deaths(2 * LAST_FIGHTS) <= WENT_WELL;
        let fights = if paid || self.went_well { 2 * LAST_FIGHTS } else { LAST_FIGHTS };
        let died = deaths(fights);
        if round.died == 0 || died < fights / 2 {
            return None;
        }
        let last = self.foe.as_ref().map_or(String::new(), |foe| {
            format!(", the last time to {} (level {}, {} HP)", foe.name, foe.level, grouped(foe.max_hp))
        });
        let kills = self.last.len().min(fights) - died;
        let s = if kills == 1 { "" } else { "s" };
        Some(format!("died {died} times for {kills} kill{s}{last}, too strong for {}", who(round.level, own_hp)))
    }

    /// Takes note of the fight and says why it can't be won, if it can't. The first is `true`
    /// when the memory changed. A farm `name` that has paid is never refused.
    pub fn look(
        &mut self,
        memory: &mut Memory,
        room: Option<&Room>,
        round: Round,
        name: &str,
        places: &[Place<'_>],
    ) -> (bool, Option<String>) {
        let mut changed = false;
        let mut why = None;
        let own_hp = room.map_or(0, |room| room.max_hp);
        let paid = memory.paid(name, round.level);
        if let Some(room) = room {
            if round.gained {
                let killed = self.foe.as_ref().filter(|foe| !foe.still_up(room));
                changed |= memory.spared(&room.map, killed.map(|foe| foe.name.as_str()));
            }
            if !room.monsters.is_empty() && self.checked.insert(room.map.clone()) {
                changed |= memory.saw(room);
                why = memory.beyond_at(name, places, round.level, own_hp, Some(room));
            }
        }
        if round.died > 0 && let Some(foe) = &self.foe {
            for _ in 0..round.died.min(u64::from(DEADLY)) {
                memory.died(&foe.map, &foe.name, foe.level, foe.max_hp, round.level);
            }
            changed = true;
            if !paid {
                why = why.or_else(|| memory.deadly(&foe.map, std::slice::from_ref(&foe.name), round.level, own_hp));
            }
        }
        let costly = self.costly(round, paid, own_hp);
        if let Some(room) = room
            && let Some(m) = room.monsters.iter().find(|m| m.id == room.target && m.max_hp > 0)
        {
            self.foe = Some(Foe {
                id: m.id,
                map: base(&room.map),
                name: cut(&m.name),
                level: m.level,
                hp: m.hp,
                max_hp: m.max_hp,
            });
        }
        (changed, why.or(costly))
    }
}

/// 422650 as "422,650".
fn grouped(number: i32) -> String {
    let digits = number.max(0).to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Longest stretch without a hit that still counts as fighting. A longer one is standing
/// still (out of reach, walking, waiting) and must not make the character look weak.
const SWING_GAP: Duration = Duration::from_secs(5);

/// Damage seen on the monster the character targets, kept until it is written down.
#[derive(Debug, Default)]
pub struct Gauge {
    last: Option<(i32, i32)>,
    /// Time since the last hit, counted with the next one.
    quiet: Duration,
    /// Monster level, time and HP taken off.
    hits: Vec<(i32, Duration, i32)>,
}

impl Gauge {
    pub fn tick(&mut self, room: &Room, passed: Duration) {
        let target = room.monsters.iter().find(|m| m.id == room.target && m.hp > 0);
        if let (Some(monster), Some((id, hp))) = (target, self.last)
            && monster.id == id
        {
            let damage = hp.saturating_sub(monster.hp);
            self.quiet = self.quiet.saturating_add(passed);
            if damage > 0 {
                let fought = if self.quiet > SWING_GAP { passed } else { self.quiet };
                self.hits.push((monster.level, fought, damage));
                self.quiet = Duration::ZERO;
            }
        } else {
            self.quiet = Duration::ZERO;
        }
        self.last = target.map(|m| (m.id, m.hp));
    }

    /// Fighting stopped: what follows is not measured against what came before.
    pub fn rest(&mut self) {
        self.last = None;
        self.quiet = Duration::ZERO;
    }

    pub fn hits(&self) -> usize {
        self.hits.len()
    }

    /// `true` when something was written.
    pub fn write(&mut self, memory: &mut Memory, level: u32) -> bool {
        let any = !self.hits.is_empty();
        for (monster_level, passed, damage) in self.hits.drain(..) {
            memory.hit(level, monster_level, passed, damage);
        }
        any
    }
}

impl Memory {
    /// Cuts what a file may have grown to.
    pub fn bound(&mut self) {
        for seen in &mut self.monsters {
            seen.map = base(&seen.map);
            seen.name = cut(&seen.name);
        }
        if self.monsters.len() > MAX_SEEN {
            self.monsters.drain(..self.monsters.len() - MAX_SEEN);
        }
        while self.damage.len() > MAX_LEVELS {
            self.damage.pop_first();
        }
        for death in &mut self.deaths {
            death.map = base(&death.map);
            death.name = cut(&death.name);
        }
        if self.deaths.len() > MAX_DEATHS {
            self.deaths.drain(..self.deaths.len() - MAX_DEATHS);
        }
        self.farms.retain(|name, _| name.len() <= 4 * MAX_NAME);
        while self.farms.len() > MAX_FARMS {
            self.farms.pop_first();
        }
        while self.waits.len() > MAX_WAITS {
            self.waits.pop_first();
        }
    }

    /// Takes note of the monsters of a map. `true` when something is new.
    pub fn saw(&mut self, room: &Room) -> bool {
        let map = base(&room.map);
        let date = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut news = false;
        for monster in &room.monsters {
            let name = cut(&monster.name);
            if map.is_empty() || name.is_empty() || monster.max_hp <= 0 {
                continue;
            }
            let known = self.monsters.iter().any(|s| {
                s.map == map && s.name == name && s.level == monster.level && s.max_hp == monster.max_hp
            });
            if !known {
                news = true;
                let (level, max_hp) = (monster.level, monster.max_hp);
                self.monsters.push(Seen { map: map.clone(), name, level, max_hp, date });
            }
        }
        self.bound();
        news
    }

    /// HP taken off a monster over `passed` of fighting.
    pub fn hit(&mut self, level: u32, monster_level: i32, passed: Duration, damage: i32) {
        if i64::from(monster_level) > i64::from(level) + MEASURE_ABOVE {
            return;
        }
        let damage = u64::try_from(damage).unwrap_or(0);
        let millis = u64::try_from(passed.as_millis()).unwrap_or(u64::MAX);
        self.damage.entry(level).or_default().add(millis, damage, DAMAGE_KEEPS);
        self.bound();
    }

    /// Damage per second, measured at this level or else at the nearest one below it.
    fn damage_per_sec(&self, level: u32) -> Option<u64> {
        self.damage_at(level).map(|(_, per_sec)| per_sec)
    }

    /// The same, with the level it was measured at.
    fn damage_at(&self, level: u32) -> Option<(u32, u64)> {
        self.damage
            .range(..=level)
            .rev()
            .find(|(_, sum)| {
                sum.seconds >= DAMAGE_NEEDS && sum.total.saturating_mul(1000) >= sum.seconds
            })
            .map(|(at, sum)| (*at, sum.total.saturating_mul(1000) / sum.seconds))
    }

    pub fn farm_paid(&mut self, farm: &str, level: u32, played: Duration, points: i64) {
        let points = u64::try_from(points).unwrap_or(0);
        if points == 0 || played.as_secs() == 0 {
            return;
        }
        let time = self.farms.entry(farm.into()).or_default();
        time.level = if time.paid.total == 0 { level } else { time.level.min(level) };
        time.paid.add(played.as_secs(), points, FARM_KEEPS);
        self.bound();
    }

    fn too_strong(&self, level: u32, own_hp: i32, monster_level: i32, max_hp: i32) -> bool {
        if let Some((at, per_sec)) = self.damage_at(level) {
            let slow = u64::try_from(max_hp).unwrap_or(0) / per_sec > KILL_LIMIT;
            if !slow || level < at + TRY_AGAIN {
                return slow;
            }
        }
        if own_hp <= 0 {
            return false;
        }
        let times = i64::from(max_hp) / i64::from(own_hp);
        times > BOSS_HP
            || (times > HARD_HP && i64::from(monster_level) > i64::from(level) + LEVELS_ABOVE)
    }

    /// Whether `farm` has paid at this level or below, so it works whatever the numbers say.
    pub fn paid(&self, farm: &str, level: u32) -> bool {
        self.farms.get(farm).is_some_and(|t| t.level <= level && t.paid.total > 0)
    }

    /// The character died fighting this monster.
    pub fn died(&mut self, map: &str, name: &str, monster_level: i32, max_hp: i32, level: u32) {
        let (map, name) = (base(map), cut(name));
        let at = self.deaths.iter().position(|d| d.map == map && d.name == name);
        let count = at.map(|at| self.deaths.remove(at)).filter(|d| d.level == level).map_or(0, |d| d.count);
        let count = count.saturating_add(1);
        self.deaths.push(Death { map, name, level, monster_level, max_hp, count });
        self.bound();
    }

    /// Something was killed on `map`: a single death there was bad luck, and the one `killed`
    /// can be won. `true` when that forgot one.
    fn spared(&mut self, map: &str, killed: Option<&str>) -> bool {
        let map = base(map);
        let before = self.deaths.len();
        self.deaths
            .retain(|d| d.map != map || (d.count >= DEADLY && killed != Some(d.name.as_str())));
        self.deaths.len() != before
    }

    /// Why one of `monsters` on `map` has killed the character too often at this level.
    fn deadly(&self, map: &str, monsters: &[String], level: u32, own_hp: i32) -> Option<String> {
        let map = base(map);
        self.deaths
            .iter()
            .find(|d| {
                d.count >= DEADLY
                    && d.level.saturating_add(TRY_AGAIN) > level
                    && d.map == map
                    && accepts(monsters, &d.name)
            })
            .map(|d| {
                format!(
                    "{} (level {}, {} HP) killed the character twice with no kill between, too strong for {}",
                    d.name,
                    d.monster_level,
                    grouped(d.max_hp),
                    who(level, own_hp)
                )
            })
    }

    /// The level at which what is too strong now gets a new try. `None` when no level helps.
    /// With no known monster in the way, that is a few levels up.
    pub fn opens_at(&self, name: &str, places: &[Place<'_>], level: u32, own_hp: i32) -> Option<u32> {
        if self.beyond_at(name, places, level, own_hp, None).is_some() {
            return (level + 1..=TOP_LEVEL).find(|l| self.beyond_at(name, places, *l, own_hp, None).is_none());
        }
        // Only a death at one of these places says anything about them.
        let here = |d: &&Death| places.iter().any(|(map, monsters)| base(map) == d.map && accepts(monsters, &d.name));
        let boss = own_hp > 0
            && self.deaths.iter().rev().find(here).is_some_and(|d| {
                d.level == level && i64::from(d.max_hp) / i64::from(own_hp) > BOSS_HP
            });
        (level < TOP_LEVEL && !boss).then(|| (level + TRY_AGAIN).min(TOP_LEVEL))
    }

    /// Compares the character with the one the memory is about. After a clear gain, deaths, waits
    /// and measured damage from before no longer count. The first is `true` when something was
    /// written, the second when it was such a gain.
    ///
    /// The mark stays where it is on a smaller gain or a loss, so small gains add up and taking
    /// a good piece off and on again is no gain. Max HP grows with every level, so it only
    /// speaks within one.
    ///
    /// The first look at a memory without a mark only sets it, so waits from before the mark
    /// existed stay for that run.
    pub fn stronger(&mut self, now: Strength) -> (bool, bool) {
        let Some(old) = self.strength else {
            self.strength = Some(now);
            return (true, false);
        };
        let gear = now.gear >= old.gear.saturating_add(GEAR_GAIN);
        let hp = old.level == now.level
            && old.max_hp > 0
            && i64::from(now.max_hp) * 100 >= i64::from(old.max_hp) * (100 + HP_GAIN);
        if gear || hp {
            self.deaths.clear();
            self.waits.clear();
            self.damage.clear();
            self.strength = Some(Strength { gear: now.gear.max(old.gear), ..now });
            return (true, true);
        }
        if old.level == now.level && old.max_hp > 0 {
            return (false, false);
        }
        self.strength = Some(Strength { gear: old.gear, ..now });
        (true, false)
    }

    /// Remembers that the goal `title` waits for a level.
    pub fn wait(&mut self, title: &str, level: u32, until: u32, why: &str) {
        self.waits.retain(|_, w| w.until > level && w.version == VERSION);
        self.waits.insert(title.into(), Wait { until, why: why.into(), version: VERSION.into() });
        self.bound();
    }

    /// The level the goal `title` still waits for, with the reason.
    pub fn waiting(&self, title: &str, level: u32) -> Option<(u32, &str)> {
        let wait = self.waits.get(title)?;
        (wait.until > level && wait.version == VERSION).then_some((wait.until, wait.why.as_str()))
    }

    /// Why the character can't do one of `chain`'s lines.
    pub fn beyond(&self, chain: &QuestChain, level: u32, own_hp: i32, here: Option<&Room>) -> Option<String> {
        self.beyond_at(&chain.name, &places(chain), level, own_hp, here)
    }

    /// Why the character can't fight at one of `places` on the map it stands in, or with no
    /// `here` map, on any map whose monsters are remembered. A farm `name` that has paid at this
    /// level or below works, whatever the numbers say.
    pub fn beyond_at(
        &self,
        name: &str,
        places: &[Place<'_>],
        level: u32,
        own_hp: i32,
        here: Option<&Room>,
    ) -> Option<String> {
        if self.paid(name, level) {
            return None;
        }
        places.iter().find_map(|&(map, monsters)| {
            if let Some(why) = self.deadly(map, monsters, level, own_hp) {
                return Some(why);
            }
            let map = base(map);
            let weakest = match here {
                Some(room) if base(&room.map) == map => room
                    .monsters
                    .iter()
                    .filter(|m| m.max_hp > 0 && accepts(monsters, &cut(&m.name)))
                    .map(|m| (m.max_hp, m.level, cut(&m.name)))
                    .min(),
                Some(_) => None,
                None => self
                    .monsters
                    .iter()
                    .filter(|s| s.map == map && accepts(monsters, &s.name))
                    .map(|s| (s.max_hp, s.level, s.name.clone()))
                    .min(),
            };
            let (max_hp, monster_level, name) = weakest?;
            self.too_strong(level, own_hp, monster_level, max_hp).then(|| {
                format!(
                    "{name} is level {monster_level} with {} HP, too strong for {}",
                    grouped(max_hp),
                    who(level, own_hp)
                )
            })
        })
    }

    /// Remembers that `farm` paid nothing in `played`, so it can't be faster than one turn-in in
    /// that time. An old guess must not send the same character there again.
    pub fn farm_paid_nothing(&mut self, farm: &str, level: u32, played: Duration, turn_in: Option<u32>) {
        let (Some(points), true) = (turn_in, played >= TELLS_SOMETHING) else { return };
        let per_min = u64::from(points) * 60 / played.as_secs().max(1);
        let slow = &mut self.farms.entry(farm.into()).or_default().at_most;
        *slow = Some(match *slow {
            Some(known) if known.level == level => AtMost { level, per_min: known.per_min.min(per_min) },
            _ => AtMost { level, per_min },
        });
        self.bound();
    }

    /// The points a minute `chain` brings: measured when it paid before, else worked out from its
    /// monsters. `None` when the points of one turn-in are not known either.
    pub fn points_per_min(&self, chain: &QuestChain, level: u32, turn_in: Option<u32>) -> Option<Rate> {
        let farm = self.farms.get(&chain.name);
        if let Some(paid) = farm.map(|f| f.paid).filter(|p| p.seconds > 0 && p.total > 0) {
            return Some(Rate { per_min: paid.total * 60 / paid.seconds, known: Known::Measured });
        }
        let points = u64::from(turn_in?);
        let per_sec = self.damage_per_sec(level);
        let mut known = Known::Estimated;
        let (mut seconds, mut places) = (TURN_IN_SECS, Vec::new());
        for step in lines(chain) {
            let map = base(&step.map);
            let max_hp = self
                .monsters
                .iter()
                .filter(|s| s.map == map && accepts(&step.monsters, &s.name))
                .map(|s| u64::try_from(s.max_hp).unwrap_or(0))
                .min();
            let kill = max_hp.zip(per_sec).map(|(hp, per_sec)| (hp / per_sec).max(1));
            if kill.is_none() {
                known = Known::Guessed;
            }
            let kills = u64::from(step.count).max(1);
            seconds = seconds.saturating_add(kills.saturating_mul(kill.unwrap_or(TYPICAL_KILL_SECS)));
            places.push((map, step.cell.as_str()));
        }
        // The quest repeats, so the way from its last line back to the first counts too.
        let back = places.last()?;
        let moves = std::iter::once(back).chain(&places).zip(&places).filter(|(a, b)| a != b).count();
        seconds = seconds.saturating_add(MOVE_SECS * moves as u64);
        let most = farm.and_then(|f| f.at_most).filter(|most| level <= most.level);
        let per_min = (points * 60 / seconds).min(most.map_or(u64::MAX, |most| most.per_min));
        Some(Rate { per_min, known })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain(monster: &str) -> QuestChain {
        let mut line = ChainStep::new(1, "wardwarf");
        line.monsters = vec![monster.into()];
        let mut chain = QuestChain::new("farm");
        chain.farm = None;
        chain.steps = vec![line];
        chain
    }

    fn room(monsters: &[(i32, &str, i32, i32)]) -> Room {
        let monsters = monsters
            .iter()
            .map(|&(id, name, level, hp)| Monster { id, name: name.into(), level, hp, max_hp: hp })
            .collect();
        Room { map: "wardwarf-77".into(), max_hp: 2000, target: 1, monsters }
    }

    #[test]
    fn a_clear_gain_in_strength_clears_what_was_too_strong() {
        let at = |level, max_hp, gear| Strength { level, max_hp, gear };
        let known = |mark: Option<Strength>| {
            let mut memory = Memory { strength: mark, ..Memory::default() };
            memory.wait("Farm", 18, 22, "too strong");
            memory.hit(18, 18, Duration::from_secs(60), 6000);
            memory
        };
        let kept = |m: &Memory| (m.waiting("Farm", 18).is_some(), m.damage_per_sec(18).is_some());
        let old = Some(at(18, 1100, 4));
        for (now, gained) in [
            (at(18, 1100, 4), false),
            (at(18, 1150, 8), false),
            (at(18, 1100, 9), true),
            (at(18, 1188, 4), true),
            // A level brings its own HP; that alone is what the waits count on already.
            (at(19, 1300, 4), false),
            (at(18, 700, 0), false),
        ] {
            let mut memory = known(old);
            assert_eq!(memory.stronger(now).1, gained, "{now:?}");
            assert_eq!(kept(&memory), (!gained, !gained), "{now:?}");
        }
        // A file from before the mark: the first look only sets it.
        let mut memory = known(None);
        assert_eq!(memory.stronger(at(18, 1100, 60)), (true, false));
        assert_eq!(kept(&memory), (true, true));
        // Taking pieces off and on again is no gain, and small gains add up.
        assert_eq!(memory.stronger(at(18, 1000, 10)), (false, false));
        assert_eq!(memory.stronger(at(18, 1100, 60)), (false, false));
        assert_eq!(memory.stronger(at(18, 1100, 63)), (false, false));
        assert_eq!(memory.stronger(at(18, 1100, 65)), (true, true));
        assert_eq!(memory.stronger(at(18, 1100, 65)), (false, false));
    }

    #[test]
    fn measured_damage_beats_the_first_guess() {
        let mut memory = Memory::default();
        let boss = room(&[(1, "Boss", 60, 100_000)]);
        assert!(memory.beyond(&chain("Boss"), 15, 2000, Some(&boss)).is_some());
        memory.hit(15, 15, Duration::from_secs(60), 60_000);
        assert!(memory.beyond(&chain("boss"), 15, 2000, Some(&boss)).is_none());
        // And the other way: a monster the guess lets through, too slow for this character.
        let mut slow = Memory::default();
        slow.hit(15, 15, Duration::from_secs(60), 600);
        let ogre = room(&[(1, "Ogre", 16, 30_000)]);
        assert!(slow.beyond(&chain("*"), 15, 2000, Some(&ogre)).is_some());
    }

    #[test]
    fn damage_time_keeps_the_part_of_a_second() {
        let mut memory = Memory::default();
        for _ in 0..20 {
            memory.hit(15, 15, Duration::from_millis(1900), 100);
        }
        // 2,000 HP over 38 s, not over 20 whole seconds.
        assert_eq!(memory.damage_per_sec(15), Some(52));
        let mut quick = Memory::default();
        for _ in 0..40 {
            quick.hit(15, 15, Duration::from_millis(500), 50);
        }
        assert_eq!(quick.damage_per_sec(15), Some(100));
    }

    #[test]
    fn a_boss_death_elsewhere_does_not_rule_out_waiting_for_a_level() {
        let mut memory = Memory::default();
        memory.died("lair-1234", "Boss", 50, 90_000_000, 15);
        let any = ["*".to_owned()];
        let lair = [("lair", any.as_slice())];
        let field = [("field", any.as_slice())];
        assert_eq!(memory.opens_at("farm", &lair, 15, 2000), None);
        assert_eq!(memory.opens_at("farm", &field, 15, 2000), Some(18));
    }

    #[test]
    fn damage_is_read_from_the_target_and_not_from_far_higher_monsters() {
        let mut memory = Memory::default();
        let mut gauge = Gauge::default();
        let mut here = room(&[(1, "Slime", 10, 100_000)]);
        for _ in 0..40 {
            gauge.tick(&here, Duration::from_secs(1));
            here.monsters[0].hp -= 50;
        }
        assert!(gauge.write(&mut memory, 15));
        assert_eq!(memory.damage_per_sec(15), Some(50));
        assert_eq!(memory.damage_per_sec(14), None);
        memory.hit(20, 90, Duration::from_secs(500), 1);
        assert_eq!(memory.damage_per_sec(20), Some(50));
    }

    #[test]
    fn what_is_remembered_stays_small() {
        let mut memory = Memory::default();
        let long = "x".repeat(5000);
        for hp in 1..1000 {
            memory.saw(&room(&[(1, &long, 1, hp)]));
        }
        assert_eq!(memory.monsters.len(), MAX_SEEN);
        assert_eq!(memory.monsters[0].name.len(), MAX_NAME);
        assert_eq!(memory.monsters[0].map, "wardwarf");
    }

    #[test]
    fn a_shard_thirteen_levels_up_is_fought_and_the_grizzly_beside_it_is_not_needed() {
        let here = room(&[(1, "Shard of Moonlight", 28, 1760), (2, "Tainted Grizzly", 50, 65_620)]);
        let memory = Memory::default();
        assert!(memory.beyond(&chain("Shard of Moonlight"), 15, 1006, Some(&here)).is_none());
        assert!(memory.beyond(&chain("*"), 15, 1006, Some(&here)).is_none());
        assert!(memory.beyond(&chain("Tainted Grizzly"), 15, 1006, Some(&here)).is_some());
    }

    fn farm(counts: &[(&str, u32)]) -> QuestChain {
        let mut chain = chain("Slime");
        chain.steps = counts
            .iter()
            .map(|&(map, count)| {
                let mut line = ChainStep::new(1, map);
                line.monsters = vec!["Slime".into()];
                line.map = map.into();
                line.count = count;
                line
            })
            .collect();
        chain
    }

    #[test]
    fn a_farm_nobody_saw_is_guessed_from_its_kills_and_ways() {
        let memory = Memory::default();
        let rate = |counts: &[(&str, u32)]| memory.points_per_min(&farm(counts), 15, Some(500)).unwrap();
        assert_eq!(rate(&[("a", 1)]), Rate { per_min: 500 * 60 / 21, known: Known::Guessed });
        assert_eq!(rate(&[("a", 20)]).per_min, 500 * 60 / 306);
        assert_eq!(rate(&[("a", 1), ("b", 1)]).per_min, 500 * 60 / 48, "there and back");
        assert_eq!(memory.points_per_min(&farm(&[("a", 1)]), 15, None), None);
    }

    #[test]
    fn a_long_try_without_points_lowers_the_guess_until_the_next_level() {
        let mut memory = Memory::default();
        let one = farm(&[("a", 1)]);
        memory.farm_paid_nothing(&one.name, 15, Duration::from_secs(300), Some(500));
        assert_eq!(memory.points_per_min(&one, 15, Some(500)).unwrap().per_min, 100);
        assert_eq!(memory.points_per_min(&one, 16, Some(500)).unwrap().per_min, 500 * 60 / 21);
    }

    #[test]
    fn standing_still_is_not_counted_as_fighting() {
        let mut memory = Memory::default();
        let mut gauge = Gauge::default();
        let mut here = room(&[(1, "Slime", 10, 100_000)]);
        for second in 0..200 {
            gauge.tick(&here, Duration::from_secs(1));
            // A hit every other second, then two minutes off the walkable area.
            if second % 2 == 0 && !(30..150).contains(&second) {
                here.monsters[0].hp -= 100;
            }
        }
        assert!(gauge.write(&mut memory, 15));
        let rate = memory.damage_per_sec(15).unwrap_or(0);
        assert!((45..=55).contains(&rate), "{rate}");
    }

    /// Seen live: level 16 with 1,037 HP against a 4,000 HP monster in earthstorm.
    fn golem() -> Room {
        Room { map: "earthstorm-1".into(), max_hp: 1037, ..room(&[(1, "Golem", 16, 4000)]) }
    }

    fn fought(memory: &mut Memory, rounds: &[(bool, u64)]) -> Option<String> {
        let monsters = ["*".to_owned()];
        let places = [("earthstorm", monsters.as_slice())];
        let (mut fight, here) = (Fight::default(), golem());
        let mut why = None;
        for &(gained, died) in rounds {
            let round = Round { level: 16, gained, died };
            why = fight.look(memory, Some(&here), round, "story", &places).1;
        }
        why
    }

    #[test]
    fn two_deaths_without_a_kill_are_too_strong_until_three_levels_later() {
        let mut memory = Memory::default();
        assert_eq!(fought(&mut memory, &[(false, 0), (false, 1)]), None);
        let why = fought(&mut memory, &[(false, 0), (false, 1)]).unwrap();
        assert!(why.contains("Golem (level 16, 4,000 HP) killed the character twice"), "{why}");
        assert!(why.contains("level 16 with 1,037 HP"), "{why}");
        let any = ["*".to_owned()];
        let places = [("earthstorm", any.as_slice())];
        assert!(memory.beyond_at("other", &places, 16, 1037, None).is_some());
        assert!(memory.beyond_at("other", &places, 18, 1100, None).is_some());
        assert_eq!(memory.beyond_at("other", &places, 19, 1100, None), None);
        assert_eq!(memory.opens_at("other", &places, 16, 1037), Some(19));
    }

    #[test]
    fn the_level_a_place_opens_at_is_the_lowest_one_the_guard_allows() {
        let any = ["*".to_owned()];
        let places = [("cave", any.as_slice())];
        let saw = |level, hp| {
            let mut memory = Memory::default();
            let ogre = Monster { id: 1, name: "Ogre".into(), level, hp, max_hp: hp };
            memory.saw(&Room { map: "cave".into(), monsters: vec![ogre], ..Room::default() });
            memory
        };
        let ogre = saw(36, 60_000);
        let at = ogre.opens_at("farm", &places, 15, 2000).unwrap();
        assert!(at > 15 && at <= 36, "{at}");
        assert!(ogre.beyond_at("farm", &places, at - 1, 2000, None).is_some());
        assert_eq!(ogre.beyond_at("farm", &places, at, 2000, None), None);
        // A boss with this much HP is too much at every level.
        assert_eq!(saw(36, 90_000_000).opens_at("farm", &places, 15, 2000), None);
        // Nothing known: three levels up, and never past the last one.
        let unknown = Memory::default();
        assert_eq!(unknown.opens_at("farm", &places, 15, 2000), Some(18));
        assert_eq!(unknown.opens_at("farm", &places, 99, 2000), Some(100));
        assert_eq!(unknown.opens_at("farm", &places, 100, 2000), None);
    }

    #[test]
    fn a_goal_waits_for_its_level_until_then_and_only_in_the_same_version() {
        let mut memory = Memory::default();
        memory.wait("Stone Will", 17, 20, "too strong");
        let mut kept: Memory = serde_json::from_str(&serde_json::to_string(&memory).unwrap()).unwrap();
        assert_eq!(kept.waiting("Stone Will", 19), Some((20, "too strong")));
        assert_eq!(kept.waiting("Stone Will", 20), None);
        assert_eq!(kept.waiting("Other", 17), None);
        kept.waits.get_mut("Stone Will").unwrap().version = "0.0.1".into();
        assert_eq!(kept.waiting("Stone Will", 17), None);
        // A file from before there were waits still opens.
        assert!(serde_json::from_str::<Memory>("{}").unwrap().waits.is_empty());
    }

    #[test]
    fn a_kill_between_the_deaths_or_a_place_that_paid_is_never_refused() {
        let mut slow = Memory::default();
        assert_eq!(fought(&mut slow, &[(false, 0), (false, 1), (true, 0), (false, 1)]), None);
        let mut paid = Memory::default();
        paid.farm_paid("story", 16, Duration::from_secs(120), 100);
        assert_eq!(fought(&mut paid, &[(false, 0), (false, 1), (false, 1)]), None);
    }

    #[test]
    fn killing_the_monster_clears_what_it_did_before() {
        let mut memory = Memory::default();
        fought(&mut memory, &[(false, 0), (false, 1)]);
        assert!(fought(&mut memory, &[(false, 0), (false, 1)]).is_some());
        let any = ["*".to_owned()];
        let places = [("earthstorm", any.as_slice())];
        let mut fight = Fight::default();
        let round = |gained| Round { level: 16, gained, died: 0 };
        fight.look(&mut memory, Some(&golem()), round(false), "story", &places);
        let gone = Room { monsters: Vec::new(), ..golem() };
        fight.look(&mut memory, Some(&gone), round(true), "story", &places);
        assert_eq!(memory.beyond_at("other", &places, 16, 1037, None), None);
    }

    #[test]
    fn a_kill_beside_the_hurt_monster_does_not_clear_it() {
        let mut memory = Memory::default();
        fought(&mut memory, &[(false, 0), (false, 1)]);
        assert!(fought(&mut memory, &[(false, 0), (false, 1)]).is_some());
        let any = ["*".to_owned()];
        let places = [("earthstorm", any.as_slice())];
        let mut fight = Fight::default();
        let round = |gained| Round { level: 16, gained, died: 0 };
        fight.look(&mut memory, Some(&golem()), round(false), "story", &places);
        let mut hurt = golem();
        hurt.monsters[0].hp -= 500;
        fight.look(&mut memory, Some(&hurt), round(true), "story", &places);
        assert!(memory.beyond_at("other", &places, 16, 1037, None).is_some());
    }

    const DEATH: (bool, u64) = (false, 1);
    const KILL: (bool, u64) = (true, 0);

    #[test]
    fn dying_as_often_as_killing_is_too_strong_after_ten_fights() {
        let start = [(false, 0)];
        let mut rounds = [&start[..], &[KILL, DEATH].repeat(4)[..], &[KILL]].concat();
        assert_eq!(fought(&mut Memory::default(), &rounds), None);
        rounds.push(DEATH);
        let why = fought(&mut Memory::default(), &rounds).unwrap();
        assert_eq!(
            why,
            "died 5 times for 5 kills, the last time to Golem (level 16, 4,000 HP), \
             too strong for level 16 with 1,037 HP"
        );
    }

    #[test]
    fn a_death_now_and_then_never_ends_a_fight() {
        let rounds = [KILL, KILL, KILL, DEATH].repeat(100);
        for n in 1..=rounds.len() {
            assert_eq!(fought(&mut Memory::default(), &rounds[..n]), None, "{n}");
        }
    }

    #[test]
    fn a_place_that_paid_or_went_well_needs_twenty_bad_fights() {
        let bad = |pairs: usize| [KILL, DEATH].repeat(pairs);
        let mut paid = Memory::default();
        paid.farm_paid("story", 16, Duration::from_secs(120), 100);
        assert_eq!(fought(&mut paid, &bad(9)), None);
        assert!(fought(&mut paid, &bad(10)).unwrap().contains("died 10 times for 10 kills"));

        let good = [KILL].repeat(20);
        assert_eq!(fought(&mut Memory::default(), &[&good[..], &bad(9)].concat()), None);
        assert!(fought(&mut Memory::default(), &[&good[..], &bad(10)].concat()).is_some());
    }
}
