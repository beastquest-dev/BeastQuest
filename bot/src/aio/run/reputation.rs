//! The reputation steps: which farm runs next, and when a rank is reached or a farm is stuck.

use super::super::strength::{Gauge, Known, Memory, Rate};
use super::super::ways::{LeftOut, turn_in_points};
use super::super::{TOP_RANK, rank_of_points, rank_starts_at};
use super::*;
use crate::script_library::risk::{RiskKind, analyze_gbot_text};

/// Where a character stands with one reputation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::aio) struct Standing {
    pub rank: u32,
    /// All points earned so far. `None` when the game doesn't say.
    pub points: Option<i64>,
}

impl Standing {
    /// From the rows the game sends. A reputation without a row has not been started. The points
    /// count only when they fit the rank the game shows, so a wrong guess stays "not known".
    pub(in crate::aio) fn read(rows: &[serde_json::Value], id: i32) -> Option<Self> {
        if rows.is_empty() {
            return None;
        }
        let number = |row: &serde_json::Value, key: &str| row.get(key).and_then(whole);
        let Some(row) = rows.iter().find(|row| number(row, "FactionID") == Some(id.into())) else {
            // A character has no row for a reputation it never earned a point in.
            let all_read = rows.iter().all(|row| number(row, "FactionID").is_some());
            return Some(Self { rank: 1, points: all_read.then_some(0) });
        };
        let rank = u32::try_from(number(row, "iRank")?).ok()?;
        let start = rank_starts_at(rank);
        let total = number(row, "iRep").filter(|p| rank_of_points(*p) == rank);
        let inside = || {
            let size = (rank < TOP_RANK).then(|| rank_starts_at(rank + 1) - start);
            number(row, "iSpillRep").filter(|p| *p >= 0 && size.is_some_and(|size| *p < size))
        };
        Some(Self { rank, points: total.or_else(|| inside().map(|p| start + p)) })
    }

    /// The points inside the rank, and how many the rank takes.
    fn in_rank(self) -> (Option<i64>, Option<i64>) {
        if self.rank >= TOP_RANK {
            return (None, None);
        }
        let start = rank_starts_at(self.rank);
        (self.points.map(|p| p - start), Some(rank_starts_at(self.rank + 1) - start))
    }
}

/// Without points only a new rank shows progress, and a high rank takes hours.
const RANK_LIMIT: Duration = Duration::from_secs(4 * 60 * 60);

/// How long a quest may take while the bot fights and nothing is turned in.
const QUEST_LIMIT: Duration = Duration::from_secs(30 * 60);

/// After this long without a turn-in, a farm that looks clearly better may take over.
const NO_TURN_IN: Duration = Duration::from_secs(5 * 60);

/// Points counted over the time the bot really played.
#[derive(Default)]
pub(super) struct PointMeter {
    played: Duration,
    gained: i64,
}

impl PointMeter {
    /// Without points on both sides the count starts again: the sum would be too low.
    pub(super) fn add(&mut self, passed: Duration, gained: Option<i64>) {
        let Some(gained) = gained else {
            *self = Self::default();
            return;
        };
        self.played += passed;
        self.gained += gained;
    }

    /// Points a minute. `None` until there are two minutes of data.
    pub(super) fn rate(&self) -> Option<i64> {
        (self.played >= RATE_NEEDS).then(|| per_minute(self.gained, self.played))
    }
}

fn per_minute(points: i64, time: Duration) -> i64 {
    points * 60 / i64::try_from(time.as_secs().max(1)).unwrap_or(i64::MAX)
}

/// The farm that runs next. Every farm is tried once before any is tried again.
fn choose<'c>(
    allowed: &'c [QuestChain],
    rates: &HashMap<String, Option<Rate>>,
    tries: &HashMap<String, u32>,
    fresh: &HashSet<String>,
    last: Option<&str>,
    guess_used: impl Fn(&str) -> bool,
) -> Option<&'c QuestChain> {
    let tried = |chain: &QuestChain| tries.get(&chain.name).copied().unwrap_or(0);
    let least = allowed.iter().map(tried).filter(|n| *n < TRIES).min()?;
    let pool = || allowed.iter().filter(|c| tried(c) == least);
    let rate = |chain: &QuestChain| rates.get(&chain.name).copied().flatten();
    let speed = |chain: &QuestChain| rate(chain).map_or(0, |r| r.per_min);
    let is_measured = |chain: &QuestChain| rate(chain).is_some_and(|r| r.known == Known::Measured);
    // A farm a new rank just opened, with nothing to compare: it is why the character moved.
    if let Some(chain) = pool().find(|c| fresh.contains(&c.name) && rate(c).is_none()) {
        return Some(chain);
    }
    // `rev`: of equals `max_by_key` takes the last, and the first listed one should win.
    let mut order: Vec<_> = pool().collect();
    order.reverse();
    let measured = order.iter().copied().filter(|c| is_measured(c)).max_by_key(|c| speed(c));
    let measured = measured.map(|best| {
        let kept = pool().find(|c| Some(c.name.as_str()) == last && is_measured(c));
        kept.filter(|kept| !rate(best).is_some_and(|r| r.clearly_beats(speed(kept)))).unwrap_or(best)
    });
    let unmeasured = order
        .iter()
        .copied()
        .filter(|c| !is_measured(c))
        .max_by_key(|c| (speed(c), fresh.contains(&c.name)));
    let Some(sure) = measured else {
        return unmeasured;
    };
    let better = unmeasured.filter(|c| {
        !guess_used(&c.name) && rate(c).is_some_and(|r| r.clearly_beats(speed(sure)))
    });
    Some(better.unwrap_or(sure))
}

/// Why `chain` was not picked when `picked` was.
fn passed_over(
    chain: &QuestChain,
    picked: &QuestChain,
    rates: &HashMap<String, Option<Rate>>,
    tries: &HashMap<String, u32>,
    stuck_at: &HashMap<String, String>,
    guess_used: bool,
) -> String {
    let tried = |c: &QuestChain| tries.get(&c.name).copied().unwrap_or(0);
    let rate = |c: &QuestChain| rates.get(&c.name).copied().flatten();
    if tried(chain) > tried(picked) {
        let why = stuck_at.get(&chain.name).map_or("it got stuck", String::as_str);
        return format!("already tried: {why}");
    }
    let Some(own) = rate(chain) else {
        return "its speed is not known".into();
    };
    let verdict = match rate(picked) {
        Some(best) if own.per_min < best.per_min => "slower",
        _ if guess_used && own.known != Known::Measured => "had its try at this level",
        _ => "not clearly faster",
    };
    format!("{} at {} points a minute, {verdict}", own.known.word(), own.per_min)
}

/// The one line about a choice: the farm that runs, and every farm with more points for one
/// turn-in with the reason it does not run.
fn choice_line(title: &str, picked: &QuestChain, rate: Option<Rate>, mut others: Vec<LeftOut>) -> String {
    let points = turn_in_points(picked);
    let speed = rate.map_or_else(
        || "speed not known".to_owned(),
        |r| format!("{} {} points a minute", r.known.word(), r.per_min),
    );
    let mut line = format!(
        "{title}: farming {}, {} points a turn-in, {speed}.",
        farm_name(picked),
        points.unwrap_or(0),
    );
    others.retain(|o| o.points > points.unwrap_or(0));
    others.sort_by_key(|o| std::cmp::Reverse(o.points));
    if others.is_empty() {
        line.push_str(" No farm gives more a turn-in.");
        return line;
    }
    let told: Vec<_> =
        others.iter().map(|o| format!("{} ({}): {}", o.farm, o.points, o.why.trim_end_matches('.'))).collect();
    line.push_str(" More a turn-in, not taken: ");
    line.push_str(&told.join("; "));
    line
}

/// Why AIO Beast may not run a farm. Every run is started without these rights as well, this
/// only says so before the start.
pub(super) fn held_back(chain: &QuestChain) -> Option<String> {
    match chain.compile() {
        Ok(compiled) => needs_held_back(&compiled.to_gbot_json()),
        Err(why) => Some(why),
    }
}

fn needs_held_back(script: &str) -> Option<String> {
    let report = analyze_gbot_text(script);
    if let Some(why) = report.parse_error {
        return Some(why);
    }
    let packets = report.flags.iter().map(|f| f.kind).filter(|k| *k == RiskKind::RawPacket);
    let right = match report.trades.iter().map(|t| t.kind).chain(packets).next()? {
        RiskKind::RawPacket => Right::Packets,
        RiskKind::ShopLoad | RiskKind::BlockedShop => Right::Shop,
        RiskKind::Bank => Right::Bank,
        _ => Right::Trade,
    };
    Some(format!("the farm needs {}, which AIO Beast never does", right.words()))
}

/// A farm's name without the "AIO Beast: " every run of it starts with.
fn short(chain: &QuestChain) -> &str {
    chain.name.strip_prefix("AIO Beast: ").unwrap_or(&chain.name)
}

/// The farm alone, without its reputation.
fn farm_name(chain: &QuestChain) -> &str {
    short(chain).split_once(", ").map_or_else(|| short(chain), |(_, farm)| farm)
}

fn left(chain: &QuestChain, why: &str) -> LeftOut {
    LeftOut {
        farm: farm_name(chain).to_owned(),
        points: turn_in_points(chain).unwrap_or(0),
        why: why.to_owned(),
    }
}

/// How long damage is gathered before it is written down.
const GAUGE_WRITES: usize = 15;

/// How the time with one farm ended.
enum Tried {
    Leg(Leg),
    /// The farm was left because the character can't beat what it asks for.
    Beyond(String),
    /// The farm was left for this one, which looks clearly faster.
    Switch(String),
}

/// A farm that may take over from the one that runs.
struct Rival {
    chain: QuestChain,
    /// Its guess was used up at this level: only a measured rate counts.
    only_measured: bool,
}

struct Climb<'t> {
    title: &'t str,
    id: i32,
    target: u32,
    since: Duration,
    try_no: u32,
    /// Points a minute the farm should give, when that is more than a guess.
    expected: Option<i64>,
    rivals: Vec<Rival>,
    /// Points for one turn-in, when known.
    turn_in: Option<u32>,
    /// It may be left when nothing is turned in for `NO_TURN_IN`.
    may_leave_early: bool,
}

impl Climb<'_> {
    /// The best other farm that is clearly faster than `now` points a minute.
    fn faster(&self, memory: &Memory, level: u32, now: i64) -> Option<String> {
        let now = u64::try_from(now).unwrap_or(0);
        self.rivals
            .iter()
            .filter_map(|rival| {
                let turn_in = turn_in_points(&rival.chain);
                let rate = memory.points_per_min(&rival.chain, level, turn_in)?;
                let counts = !rival.only_measured || rate.known == Known::Measured;
                (counts && rate.clearly_beats(now)).then_some((rate.per_min, &rival.chain.name))
            })
            .max_by_key(|(per_min, _)| *per_min)
            .map(|(_, name)| name.clone())
    }
}

impl<W: World> Player<'_, W> {
    /// Plays one reputation step. `Some` is why it was given up.
    pub(super) fn play_reputation(
        &mut self,
        title: &str,
        id: i32,
        rank: u32,
    ) -> Result<Option<String>, Halt> {
        let target = Target::Reputation { id, rank };
        let mut climb = Climb {
            title,
            id,
            target: rank,
            since: self.world.now(),
            try_no: 1,
            expected: None,
            rivals: Vec::new(),
            turn_in: None,
            may_leave_early: false,
        };
        // How often each farm got stuck, and the ones found too strong at which level.
        let mut tries: HashMap<String, u32> = HashMap::new();
        let mut beyond: HashMap<String, (u32, String)> = HashMap::new();
        let mut stuck = None;
        let mut stuck_at: HashMap<String, String> = HashMap::new();
        // Farms that a new rank opened in this run and that were not tried yet.
        let mut opened: Option<HashSet<String>> = None;
        let mut fresh = HashSet::new();
        // The farm that ran last, and the one it was left for.
        let (mut last, mut next_up) = (None::<String>, None::<String>);
        // The level at which a farm was started without a measured rate, was switched to, and was
        // left without a turn-in. Each happens once per farm and level.
        let mut guessed: HashMap<String, u32> = HashMap::new();
        let mut switched: HashMap<String, u32> = HashMap::new();
        let mut early: HashMap<String, u32> = HashMap::new();
        loop {
            let me = self.present()?;
            let start = self.wait_for(|world| world.standing(id))?;
            if start.rank >= rank {
                return Ok(None);
            }
            // Asked again after every rank: a new rank can open a better quest.
            let chains = match self.wait_for(|world| world.chains(&target))? {
                Ok(chains) => chains,
                Err(why) => return Ok(Some(why)),
            };
            let mut refused = None;
            let mut allowed = Vec::new();
            // For the log: the farms that do not run, with the reason.
            let mut others = Vec::new();
            for chain in chains {
                match held_back(&chain) {
                    Some(why) => {
                        others.push(left(&chain, &why));
                        refused = refused.or(Some(why));
                    }
                    None => allowed.push(chain),
                }
            }
            let level = me.level;
            let mut known = None;
            // The lowest level that opens one of the farms too strong now.
            let mut opens: Option<u32> = None;
            let mut rates = HashMap::new();
            self.world.sight(&me.login, &mut |room, memory| {
                let own_hp = room.map_or(0, |room| room.max_hp);
                allowed.retain(|chain| {
                    let why = beyond
                        .get(&chain.name)
                        .filter(|(at, _)| *at >= level)
                        .map(|(_, why)| why.clone())
                        .or_else(|| memory.beyond(chain, level, own_hp, None));
                    match why {
                        Some(why) => {
                            others.push(left(chain, &why));
                            known = Some(why);
                            let at = memory.opens_at(&chain.name, &places(chain), level, own_hp);
                            opens = opens.into_iter().chain(at).min();
                            false
                        }
                        None => true,
                    }
                });
                for chain in &allowed {
                    let rate = memory.points_per_min(chain, level, turn_in_points(chain));
                    rates.insert(chain.name.clone(), rate);
                }
                false
            });
            let names: HashSet<String> = allowed.iter().map(|c| c.name.clone()).collect();
            if let Some(before) = &opened {
                fresh.extend(names.difference(before).cloned());
            }
            opened = Some(names);
            let done_at = |map: &HashMap<String, u32>, name: &str| {
                map.get(name).is_some_and(|at| *at >= level)
            };
            let tried = |chain: &QuestChain| tries.get(&chain.name).copied().unwrap_or(0);
            let next = next_up
                .take()
                .and_then(|name| allowed.iter().find(|c| c.name == name && tried(c) < TRIES))
                .or_else(|| {
                    choose(&allowed, &rates, &tries, &fresh, last.as_deref(), |name| {
                        done_at(&guessed, name)
                    })
                });
            let Some(chain) = next else {
                let weak = known.or_else(|| beyond.values().next().map(|(_, why)| why.clone()));
                let weak = weak.map(|why| self.put_off(title, &me, opens, &why));
                return Ok(Some(
                    stuck
                        .or(weak)
                        .or(refused)
                        .unwrap_or_else(|| "no farm is known for it yet".into()),
                ));
            };
            climb.try_no = tried(chain) + 1;
            fresh.remove(&chain.name);
            climb.rivals = allowed
                .iter()
                .filter(|c| c.name != chain.name && tried(c) <= tried(chain))
                .filter(|c| !done_at(&switched, &c.name))
                .map(|c| Rival { chain: c.clone(), only_measured: done_at(&guessed, &c.name) })
                .collect();
            climb.turn_in = turn_in_points(chain);
            climb.may_leave_early = !done_at(&early, &chain.name);
            let rate = rates.get(&chain.name).copied().flatten();
            others.extend(allowed.iter().filter(|c| c.name != chain.name).map(|c| {
                let guess_used = done_at(&guessed, &c.name);
                left(c, &passed_over(c, chain, &rates, &tries, &stuck_at, guess_used))
            }));
            others.extend(self.world.left_out(&target));
            self.world.note(&choice_line(title, chain, rate, others));
            climb.expected = rate
                .filter(|rate| rate.known != Known::Guessed)
                .and_then(|rate| i64::try_from(rate.per_min).ok());
            if rate.is_none_or(|rate| rate.known != Known::Measured) {
                guessed.insert(chain.name.clone(), level);
            }
            last = Some(chain.name.clone());
            self.world.start_chain(chain).map_err(Halt::stopped)?;
            let login = me.login.clone();
            let mut meter = PointMeter::default();
            let mut gauge = Gauge::default();
            let leg = self.farm_reputation(&climb, chain, start, me, &mut meter, &mut gauge);
            // Whatever ended the time here, the run must not go on without the loop.
            let left = self.leave();
            self.world.took(&login, Counted::Reputation(id), meter.gained, meter.played);
            self.world.sight(&login, &mut |_, memory| {
                let hit = gauge.write(memory, level);
                memory.farm_paid(&chain.name, level, meter.played, meter.gained);
                if meter.gained <= 0 {
                    memory.farm_paid_nothing(&chain.name, level, meter.played, climb.turn_in);
                }
                hit || !meter.played.is_zero()
            });
            match leg? {
                Tried::Leg(Leg::Reached) => {
                    left?;
                    return Ok(None);
                }
                // A new rank is progress, so every farm may be tried again.
                Tried::Leg(Leg::Move) => {
                    tries.clear();
                    stuck_at.clear();
                    stuck = None;
                }
                Tried::Leg(Leg::Stuck(why)) => {
                    *tries.entry(chain.name.clone()).or_default() += 1;
                    stuck_at.insert(chain.name.clone(), why.clone());
                    stuck = Some(why);
                }
                // Not a try and not a death.
                Tried::Beyond(why) | Tried::Leg(Leg::Beyond(why)) => {
                    tracing::info!("AIO Beast: {why}");
                    beyond.insert(chain.name.clone(), (level, why));
                }
                // Not a try either.
                Tried::Switch(to) => {
                    tracing::info!("AIO Beast: left {} for a farm that looks faster: {to}", short(chain));
                    if meter.gained <= 0 {
                        early.insert(chain.name.clone(), level);
                    }
                    switched.insert(to.clone(), level);
                    next_up = Some(to);
                }
            }
            left?;
        }
    }

    fn farm_reputation(
        &mut self,
        climb: &Climb<'_>,
        chain: &QuestChain,
        start: Standing,
        me: Me,
        meter: &mut PointMeter,
        gauge: &mut Gauge,
    ) -> Result<Tried, Halt> {
        let farm = short(chain);
        let (mut last, mut body) = (start, me);
        let mut seen_at = self.world.now();
        // Played time since anything moved, and since the reputation itself did.
        let (mut quiet, mut still) = (Duration::ZERO, Duration::ZERO);
        let mut unfinished = Duration::ZERO;
        let mut fight = Fight::default();
        let places = places(chain);
        let (mut deaths_seen, mut deaths_in_a_row) = (0, 0);
        let (mut passes_seen, mut passes_still, mut line_seen) = (0, 0, None);
        self.publish_reputation(climb, farm, last, meter);
        loop {
            self.world.rest(TICK);
            self.check_stop()?;
            let now = self.world.now();
            let passed = now.saturating_sub(seen_at);
            seen_at = now;

            let (deaths, passes, line, paused) = match self.world.run() {
                RunNow::Going { deaths, passes, line, paused } => (deaths, passes, line, paused),
                RunNow::Ended { outcome, reason, step_failed } => {
                    return self.ended(outcome, reason, step_failed).map(Tried::Leg);
                }
            };
            let Some(me) = self.world.me() else {
                // The run logs in again by itself, and ends if it can't.
                self.wait_shown(PauseCause::LoggedOut, "The game is logged out. The run is logging in again.");
                continue;
            };
            self.same(&me)?;
            if paused {
                self.wait_shown(PauseCause::Player, "The bot is paused.");
                last = self.world.standing(climb.id).unwrap_or(last);
                body = me;
                gauge.rest();
                continue;
            }

            let mut too_strong = None;
            let gained_any = me.level != body.level || me.xp > body.xp || me.gold > body.gold;
            let died = u64::from(deaths.saturating_sub(deaths_seen));
            let round = Round { level: me.level, gained: gained_any, died };
            self.world.sight(&me.login, &mut |room, memory| {
                let (mut changed, why) = fight.look(memory, room, round, &chain.name, &places);
                too_strong = why;
                let Some(room) = room.filter(|room| !room.monsters.is_empty()) else {
                    gauge.rest();
                    return changed;
                };
                gauge.tick(room, passed);
                if gauge.hits() >= GAUGE_WRITES {
                    changed |= gauge.write(memory, me.level);
                }
                changed
            });
            if let Some(why) = too_strong {
                return Ok(Tried::Beyond(why));
            }

            // Not sent for a moment, such as while a map loads, is no news.
            let seen = self.world.standing(climb.id).unwrap_or(last);
            let rank_up = seen.rank > last.rank;
            let gained = last.points.zip(seen.points).map(|(before, after)| after - before);
            let first_points = last.points.is_none() && seen.points.is_some();
            let moved = rank_up || first_points || gained.is_some_and(|g| g > 0);
            meter.add(passed, gained);
            last = seen;
            if moved {
                (still, passes_still) = (Duration::ZERO, passes);
            } else {
                still += passed;
            }
            // Fights give no reputation, so XP, gold and the next line of the quest count as well.
            let fought = me.level != body.level || me.xp > body.xp || me.gold > body.gold;
            body = me;
            let finished = moved || passes != passes_seen;
            unfinished = if finished { Duration::ZERO } else { unfinished + passed };
            let busy = finished || fought || line != line_seen;
            quiet = if busy { Duration::ZERO } else { quiet + passed };
            (passes_seen, line_seen) = (passes, line);
            deaths_in_a_row = if moved || fought { 0 } else { deaths_in_a_row };
            deaths_in_a_row += deaths.saturating_sub(deaths_seen);
            deaths_seen = deaths;
            self.publish_reputation(climb, farm, last, meter);

            if last.rank >= climb.target {
                return Ok(Tried::Leg(Leg::Reached));
            }
            if rank_up {
                return Ok(Tried::Leg(Leg::Move));
            }
            if deaths_in_a_row >= DEATHS_IN_A_ROW {
                return Ok(Tried::Leg(Leg::Stuck(format!("died {deaths_in_a_row} times in a row with {farm}"))));
            }
            // Between two turn-ins, so nothing in the bag is lost.
            let paid_now = gained.is_some_and(|g| g > 0) && meter.played >= RATE_NEEDS;
            let too_long = climb.may_leave_early && unfinished >= NO_TURN_IN;
            let now_per_min = if meter.gained > 0 {
                Some(per_minute(meter.gained, meter.played))
            } else {
                // The most it can have been.
                climb.turn_in.map(|points| per_minute(points.into(), meter.played))
            };
            if let Some(now) = now_per_min.filter(|_| paid_now || too_long) {
                let mut to = None;
                self.world.sight(&body.login, &mut |_, memory| {
                    to = climb.faster(memory, body.level, now);
                    false
                });
                if let Some(to) = to {
                    return Ok(Tried::Switch(to));
                }
            }
            if quiet >= STUCK_AFTER {
                return Ok(Tried::Leg(Leg::Stuck(format!(
                    "no quest or reputation progress for {} minutes with {farm}",
                    STUCK_AFTER.as_secs() / 60
                ))));
            }
            if unfinished >= QUEST_LIMIT {
                return Ok(Tried::Leg(Leg::Stuck(format!(
                    "no quest was finished for {} minutes with {farm}",
                    QUEST_LIMIT.as_secs() / 60
                ))));
            }
            let limit = if last.points.is_some() { RATE_WINDOW } else { RANK_LIMIT };
            if still >= limit && passes > passes_still {
                return Ok(Tried::Leg(Leg::Stuck(format!(
                    "quests are turned in but the reputation did not rise for {} minutes with {farm}",
                    limit.as_secs() / 60
                ))));
            }
        }
    }

    fn publish_reputation(&mut self, climb: &Climb<'_>, farm: &str, at: Standing, meter: &PointMeter) {
        let rate = meter.rate();
        // The estimate stands in only until there is a measured rate. A farm measured at no points
        // has no time left to show beside it.
        let speed = match rate {
            Some(measured) => Some(measured).filter(|rate| *rate > 0),
            None => climb.expected,
        };
        let left = at.points.map(|points| rank_starts_at(climb.target) - points);
        self.shown.time_left_secs = match (speed, left) {
            (Some(rate), Some(left)) if rate > 0 => u64::try_from(left.max(0) * 60 / rate).ok(),
            _ => None,
        };
        let (points_now, points_needed) = at.in_rank();
        self.shown.state = AioState::Running;
        self.shown.pause_cause = None;
        self.shown.why = format!("Farming with {farm}");
        self.shown.rate_per_min = rate;
        self.shown.step = Some(StepNow {
            title: climb.title.into(),
            unit: Unit::Reputation,
            now: i64::from(at.rank),
            target: i64::from(climb.target),
            xp_now: 0,
            xp_needed: None,
            points_now,
            points_needed,
            spot: farm.into(),
            // Reputation farms have no measured table to be missing from.
            spot_measured: true,
            try_no: climb.try_no,
            running_secs: self.world.now().saturating_sub(climb.since).as_secs(),
        });
        self.show();
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::Reading;
    use super::super::super::facts::CsvFacts;
    use super::super::super::scan::OwnedReputation;
    use super::super::super::ways::FarmBook;
    use super::*;
    use serde_json::json;

    fn script(command: &str) -> String {
        format!(
            r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[{command}]}}}}"#
        )
    }

    /// Every chain the shipped table gives a member of level 100 who is one rank short.
    fn shipped_chains(id: i32) -> Result<Vec<QuestChain>, String> {
        // Each farm's quest is in the lists, outside any story: a quest the lists lack is never
        // taken as open.
        let mut quests = String::from("quest_id,name,member,level,once,slot,value,faction_id,faction_rep,requirements,rewards\n");
        for reputation in &FarmBook::shipped().reputations {
            for quest in reputation.farms.iter().filter_map(|f| f.quest) {
                quests.push_str(&format!("{quest},Quest {quest},false,1,false,-1,0,,0,,\n"));
            }
        }
        let csv = CsvFacts::from_text(&quests, "name,type,member,ac\n").unwrap();
        let facts = WikiFacts::new(csv).unwrap();
        let mut me = Scan::nothing("not read");
        me.level = Reading::Known(100);
        me.member = Reading::Known(true);
        me.reputations =
            Reading::Known(vec![OwnedReputation { id: Some(id), name: "It".into(), rank: 9 }]);
        chains_for(&Target::Reputation { id, rank: TOP_RANK }, &me, &facts)
    }

    #[test]
    fn a_real_farm_becomes_a_chain_that_may_run() {
        let book = FarmBook::shipped();
        let aegis = book.reputations.iter().find(|r| r.name == "Aegis").unwrap();
        let chains = shipped_chains(aegis.id.unwrap()).unwrap();
        let farm = chains.iter().find(|c| short(c) == "Aegis, The Best You Can Buy").unwrap();
        assert!(farm.compile().is_ok());
        assert_eq!(held_back(farm), None);
    }

    #[test]
    fn no_shipped_farm_needs_a_held_back_right() {
        let (mut listed, mut complete, mut limited, mut allowed) = (0, 0, 0, 0);
        let (mut refused, mut without) = (Vec::new(), Vec::new());
        for reputation in &FarmBook::shipped().reputations {
            listed += reputation.farms.len();
            let ready: Vec<_> = reputation.farms.iter().filter(|f| f.complete()).collect();
            complete += ready.len();
            let open = ready.iter().filter(|f| !f.daily && !f.seasonal).count();
            limited += ready.len() - open;
            let chains = match reputation.id.map(shipped_chains) {
                Some(Ok(chains)) => chains,
                Some(Err(why)) => {
                    assert_eq!(open, 0, "{}: {why}", reputation.name);
                    without.push(why);
                    continue;
                }
                None => {
                    without.push(format!("{} has no id", reputation.name));
                    continue;
                }
            };
            assert_eq!(chains.len(), open, "{}", reputation.name);
            for chain in &chains {
                match held_back(chain) {
                    Some(why) => refused.push(format!("{}: {why}", short(chain))),
                    None => allowed += 1,
                }
            }
        }
        println!("{listed} listed, {complete} complete, {limited} daily or seasonal, {allowed} allowed");
        println!("refused: {refused:#?}\nwithout a farm: {without:#?}");
        assert!(allowed > 0);
        assert!(refused.is_empty(), "{refused:#?}");
    }

    #[test]
    fn a_farm_that_needs_a_held_back_right_is_refused_by_its_name() {
        let command = |kind: &str, rest: &str| {
            script(&format!(r#"{{"$type":"Grimoire.Botting.Commands.{kind}, Grimoire",{rest}}}"#))
        };
        let buy = command("Item.CmdBuy", r#""ShopId":1201,"ItemName":"Potion","Qty":1"#);
        let packet = command("Misc.CmdPacket", r#""Packet":"%xt%zm%cmd%1%tfer%x%battleon%""#);
        let join = command("Map.CmdJoin", r#""Map":"battleon","Cell":"Enter","Pad":"Spawn""#);
        let why = |right: &str| Some(format!("the farm needs {right}, which AIO Beast never does"));
        assert_eq!(needs_held_back(&packet), why("sending packets"));
        assert_ne!(needs_held_back(&buy), None);
        assert_eq!(needs_held_back(&join), None);
        assert!(needs_held_back("not a script").is_some());
    }

    #[test]
    fn a_choice_names_the_farm_and_why_each_better_paid_one_was_not_taken() {
        let farm = |name: &str, points: u32| QuestChain {
            format: String::new(),
            version: 1,
            name: format!("AIO Beast: Sandsea, {name}"),
            description: format!("{points} Sandsea points for each turn-in."),
            steps: Vec::new(),
            farm: None,
            drops: None,
            settings: None,
            source_sha256: None,
        };
        let rate = |per_min, known| Some(Rate { per_min, known });
        let (picked, slow, stuck, new) =
            (farm("Cactus", 100), farm("Djinn", 400), farm("Oasis", 300), farm("Dunes", 200));
        let rates = HashMap::from([
            (picked.name.clone(), rate(90, Known::Measured)),
            (slow.name.clone(), rate(40, Known::Measured)),
            (new.name.clone(), None),
        ]);
        let tries = HashMap::from([(stuck.name.clone(), 1)]);
        let stuck_at = HashMap::from([(stuck.name.clone(), "the map is closed.".to_owned())]);
        let mut others: Vec<_> = [&slow, &stuck, &new]
            .map(|c| left(c, &passed_over(c, &picked, &rates, &tries, &stuck_at, false)))
            .into();
        others.push(LeftOut { farm: "Vault".into(), points: 900, why: "needs level 60".into() });
        others.push(LeftOut { farm: "Crumbs".into(), points: 10, why: "once a day".into() });
        assert_eq!(
            choice_line("Sandsea to rank 5", &picked, rates[&picked.name], others),
            "Sandsea to rank 5: farming Cactus, 100 points a turn-in, measured 90 points a minute. \
             More a turn-in, not taken: Vault (900): needs level 60; \
             Djinn (400): measured at 40 points a minute, slower; \
             Oasis (300): already tried: the map is closed; \
             Dunes (200): its speed is not known"
        );
        assert_eq!(
            choice_line("Sandsea to rank 5", &picked, None, Vec::new()),
            "Sandsea to rank 5: farming Cactus, 100 points a turn-in, speed not known. \
             No farm gives more a turn-in."
        );
    }

    #[test]
    fn points_count_only_when_they_fit_the_rank_the_game_shows() {
        let read = |row| Standing::read(&[row], 7);
        let at = |rank, points| Some(Standing { rank, points });
        assert_eq!(read(json!({"FactionID": 7, "iRank": 2, "iRep": 1000})), at(2, Some(1000)));
        assert_eq!(read(json!({"FactionID": "7", "iRank": "2", "iSpillRep": 100})), at(2, Some(1000)));
        assert_eq!(read(json!({"FactionID": 7, "iRank": 2, "iRep": 5})), at(2, None));
        assert_eq!(read(json!({"FactionID": 7, "iRank": 2, "iSpillRep": 2700})), at(2, None));
        assert_eq!(read(json!({"FactionID": 9, "iRank": 4})), at(1, Some(0)), "not started yet");
        assert_eq!(read(json!({"iRank": 4})), at(1, None), "this row could be the one");
        assert_eq!(Standing::read(&[], 7), None, "not sent yet");
    }
}
