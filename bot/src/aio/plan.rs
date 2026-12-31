//! What is left to do, in order, each step with its reason. A plan is worked out from a scan,
//! the goals and the facts alone: it reads nothing from the game and changes nothing.
//!
//! Something unknown is never taken as done or as not done. Such a step stays in the plan as
//! [`State::Unsure`], and nothing is queued for its sake until the value is known.

use super::facts::{ClassFact, Facts, Limits, QuestFact, Time, Way};
use super::goals::{GoalKind, Goals, Options};
use super::scan::{Scan, TOP_STORY_VALUE};
use super::{Reading, TOP_RANK, rank_for_needed_points, stories};
use crate::gbot::same_name;
use std::cmp::Reverse;
use std::collections::BTreeSet;

/// One thing to reach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Level {
        level: u32,
    },
    Gold {
        amount: i64,
    },
    Reputation {
        id: i32,
        rank: u32,
    },
    Class {
        name: String,
    },
    /// A class at the top rank.
    ClassRank {
        name: String,
    },
    /// A story slot, up to a step.
    Story {
        slot: i32,
        step: i32,
    },
}

impl Target {
    /// Whether reaching `self` also reaches `other`.
    fn covers(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Level { level: a }, Self::Level { level: b }) => a >= b,
            (Self::Gold { amount: a }, Self::Gold { amount: b }) => a >= b,
            (Self::Reputation { id: a, rank: x }, Self::Reputation { id: b, rank: y }) => {
                a == b && x >= y
            }
            (Self::Story { slot: a, step: x }, Self::Story { slot: b, step: y }) => {
                a == b && x >= y
            }
            (Self::Class { name: a }, Self::Class { name: b })
            | (Self::ClassRank { name: a }, Self::ClassRank { name: b }) => same_name(a, b),
            _ => false,
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.covers(other) && other.covers(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// Something is not known that decides whether this can be done or is done already.
    Unsure(Vec<String>),
    /// This character can't do it, or the options do not allow it.
    Blocked(Vec<String>),
}

/// Whether a target can be reached, for the steps that need it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Can {
    Yes,
    Maybe,
    No,
}

impl State {
    const fn can(&self) -> Can {
        match self {
            Self::Ready => Can::Yes,
            Self::Unsure(_) => Can::Maybe,
            Self::Blocked(_) => Can::No,
        }
    }
}

/// "Reach level 22 first, for Stone Will", from the title of the step that waits.
pub fn leveling_title(until: u32, waiting: &str) -> String {
    // "Reach rank 5 with Sandsea" reads "for rank 5 with Sandsea".
    let name = ["Finish ", "Reach ", "Get "].iter().find_map(|verb| waiting.strip_prefix(verb)).unwrap_or(waiting);
    let name = match name.split_once(" up to ") {
        // A story without a name of its own goes by the quest it ends with.
        Some(("the story", last)) => last,
        Some((story, _)) => story,
        None => name,
    };
    format!("Reach level {until} first, for {name}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// Open class sources in the exact order scored for this step.
    pub(super) sources: Vec<Source>,
    pub target: Target,
    pub title: String,
    /// The player asked for it. If not, another step needs it.
    pub wanted: bool,
    pub state: State,
    /// Why it is in this place.
    pub why: Vec<String>,
    pub time: Time,
    /// Facts nobody has yet, such as "the time it takes".
    pub not_known: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Titles of wanted things that are done.
    pub done: Vec<String>,
    /// The player's choice about boosts. `None` until the player chooses.
    pub use_boosts: Option<bool>,
}

/// Works out the plan. The player's own order is kept, except where one thing needs another.
pub fn plan(scan: &Scan, goals: &Goals, facts: &dyn Facts) -> Plan {
    let mut wanted: Vec<Target> = Vec::new();
    for goal in goals.list().iter().filter(|g| !g.paused) {
        for target in expand(&goal.kind, scan, &goals.options, facts) {
            if !wanted.iter().any(|t| t.same(&target)) {
                wanted.push(target);
            }
        }
    }
    if !goals.own_order() {
        // A stable sort: where the time saved is not known, the list order stays.
        wanted.sort_by_cached_key(|t| Reverse(facts.time(t).saves));
    }
    let mut planner = Planner {
        scan,
        facts,
        options: &goals.options,
        own_order: goals.own_order(),
        wanted: &wanted,
        open: Vec::new(),
        out: Plan {
            use_boosts: goals.options.use_boosts,
            ..Plan::default()
        },
    };
    for target in &wanted {
        planner.place(target, None);
    }
    planner.out
}

fn expand(goal: &GoalKind, scan: &Scan, options: &Options, facts: &dyn Facts) -> Vec<Target> {
    let class = |name: &String| {
        let rank = options
            .rank_classes
            .then(|| Target::ClassRank { name: name.clone() });
        std::iter::once(Target::Class { name: name.clone() }).chain(rank)
    };
    let story = |slot: i32| Target::Story {
        slot,
        step: last_step(facts, slot),
    };
    match goal {
        GoalKind::MaxGold => vec![Target::Gold {
            amount: facts.gold_cap(),
        }],
        GoalKind::Gold { amount } => vec![Target::Gold { amount: *amount }],
        GoalKind::Level { level } => vec![Target::Level { level: *level }],
        GoalKind::AllReputations => {
            let mut ids: BTreeSet<i32> = facts.reputations().iter().copied().collect();
            ids.extend(
                scan.reputations
                    .known()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.id),
            );
            ids.into_iter()
                .map(|id| Target::Reputation { id, rank: TOP_RANK })
                .collect()
        }
        GoalKind::Reputation { id } => vec![Target::Reputation {
            id: *id,
            rank: TOP_RANK,
        }],
        GoalKind::AllStories => facts.stories().keys().map(|slot| story(*slot)).collect(),
        GoalKind::Story { slot } => vec![story(*slot)],
        GoalKind::Classes { names } => names.iter().flat_map(class).collect(),
        GoalKind::Class { name } => class(name).collect(),
    }
}

fn story_quests(facts: &dyn Facts, slot: i32) -> impl Iterator<Item = &QuestFact> {
    let ids = facts.stories().get(&slot).map_or(&[][..], Vec::as_slice);
    ids.iter()
        .filter_map(|id| facts.quest(*id))
        .filter(|q| (1..=TOP_STORY_VALUE).contains(&q.value))
}

/// The last step of a story, or 0 when the facts have no clear step for it.
fn last_step(facts: &dyn Facts, slot: i32) -> i32 {
    story_quests(facts, slot)
        .map(|q| q.value)
        .max()
        .unwrap_or(0)
}

/// What a target needs and what stands in its way.
#[derive(Default)]
struct Findings {
    needs: Vec<Target>,
    blocked: Vec<String>,
    unsure: Vec<String>,
}

impl Findings {
    fn can(&self) -> Can {
        if !self.blocked.is_empty() {
            Can::No
        } else if !self.unsure.is_empty() {
            Can::Maybe
        } else {
            Can::Yes
        }
    }
}

/// One way to get a class, looked into for this character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Quest(i32),
    Listing(Way),
}

struct Route {
    source: Source,
    how: String,
    found: Findings,
    ac_price: Option<i64>,
    in_season: Option<bool>,
    /// What a merge shop takes, such as "30 Treasure Potion".
    items: Vec<String>,
}

struct Planner<'a> {
    scan: &'a Scan,
    facts: &'a dyn Facts,
    options: &'a Options,
    own_order: bool,
    wanted: &'a [Target],
    /// The targets being placed right now, to notice facts that go in a circle.
    open: Vec<Target>,
    out: Plan,
}

impl Planner<'_> {
    /// Puts a target in the plan, after everything it needs. Returns whether it can be done.
    fn place(&mut self, target: &Target, needed_by: Option<&str>) -> Can {
        let wanted = self.wanted.iter().any(|t| t.same(target));
        let done = self.done(target);
        if done == Reading::Known(true) {
            let title = self.title(target);
            if wanted && !self.out.done.contains(&title) {
                self.out.done.push(title);
            }
            return Can::Yes;
        }
        if let Some(step) = self.out.steps.iter().find(|s| s.target.same(target)) {
            return step.state.can();
        }
        // A smaller need is met by a bigger step already in the plan, if that one can be done.
        let covers = |can: Can| {
            let mut steps = self.out.steps.iter();
            steps.any(|s| s.target.covers(target) && s.state.can() == can)
        };
        for can in [Can::Yes, Can::Maybe] {
            if covers(can) {
                return can;
            }
        }
        if self.open.iter().any(|t| t.same(target)) {
            return Can::No;
        }

        let title = self.title(target);
        let mut limits = self.facts.limits(target);
        let mut picked = Vec::new();
        let mut sources = Vec::new();
        let mut found = match &done {
            Reading::Unknown(why) => Findings {
                unsure: vec![why.clone()],
                ..Findings::default()
            },
            Reading::Known(_) => match self.pick_way(target, &mut sources) {
                Some((route, reason)) => {
                    limits.ac_price = route.ac_price;
                    limits.in_season = route.in_season;
                    picked.push(format!("Picked: {}, {reason}", route.how));
                    if !route.items.is_empty() {
                        picked.push(format!("It takes {}", route.items.join(", ")));
                    }
                    route.found
                }
                None => self.look_into(target),
            },
        };
        self.place_needs(target, &title, &mut found);

        let time = self.facts.time(target);
        let state = if !found.blocked.is_empty() {
            State::Blocked(found.blocked)
        } else if !found.unsure.is_empty() {
            State::Unsure(found.unsure)
        } else {
            State::Ready
        };
        let mut why = self.reasons(wanted, needed_by, time);
        why.extend(picked);
        let step = Step {
            sources,
            why,
            not_known: self.not_known(target, &limits, time),
            target: target.clone(),
            title,
            wanted,
            state,
            time,
        };
        let can = step.state.can();
        self.out.steps.push(step);
        can
    }

    fn place_needs(&mut self, target: &Target, title: &str, found: &mut Findings) {
        self.open.push(target.clone());
        let (mut unsure, mut blocked) = (Vec::new(), Vec::new());
        for need in std::mem::take(&mut found.needs) {
            let list = match self.place(&need, Some(title)) {
                Can::Yes => continue,
                Can::Maybe => &mut unsure,
                Can::No => &mut blocked,
            };
            let name = self.title(&need);
            if !list.contains(&name) {
                list.push(name);
            }
        }
        self.open.pop();
        found.unsure.extend(needed_first("which is not certain", &unsure));
        found.blocked.extend(needed_first("which can't be done", &blocked));
    }

    /// The best way to get a class for this character, and why it is the best. `None` when the
    /// facts list no ways, or the target is not a class.
    ///
    /// A way that can be done now comes first, then one without ACs, then the one that needs
    /// the fewest steps and items first.
    fn pick_way(&mut self, target: &Target, sources: &mut Vec<Source>) -> Option<(Route, String)> {
        let Target::Class { name } = target else {
            return None;
        };
        let routes = self.routes(name)?;
        let title = self.title(target);
        let tried: Vec<_> = routes
            .iter()
            .map(|route| {
                // Placing the needs shows what they lead to; the plan is put back after.
                let (steps, done) = (self.out.steps.len(), self.out.done.len());
                let mut found = Findings {
                    needs: route.found.needs.clone(),
                    blocked: route.found.blocked.clone(),
                    unsure: route.found.unsure.clone(),
                };
                self.place_needs(target, &title, &mut found);
                let new_steps = self.out.steps.len() - steps;
                self.out.steps.truncate(steps);
                self.out.done.truncate(done);
                let acs: u8 = match route.ac_price {
                    Some(0) => 0,
                    None => 1,
                    Some(_) => 2,
                };
                (found.can(), acs, new_steps, route.items.len())
            })
            .collect();
        let mut open: Vec<_> = routes.iter().zip(&tried).filter(|(route, score)| {
            score.0 == Can::Yes && route.found.needs.iter().all(|need| self.done(need) == Reading::Known(true))
        }).collect();
        open.sort_by_key(|(_, score)| **score);
        sources.extend(open.into_iter().map(|(r, _)| r.source.clone()));
        // Keep the original quest-only explanation when there are no wiki listings.
        if self.facts.ways(name).is_empty() { return None; }
        let at = (0..tried.len()).min_by_key(|i| tried[*i])?;
        let reason = pick_reason(&tried, at);
        let route = routes.into_iter().nth(at)?;
        Some((route, reason))
    }

    fn routes(&self, name: &str) -> Option<Vec<Route>> {
        let ways = self.facts.ways(name);
        let class = self.facts.class(name)?;

        let target = Target::Class { name: name.into() };
        let limits = self.facts.limits(&target);
        let mut routes = Vec::new();
        if let Some(quest) = self.class_quest(class) {
            routes.push(Route {
                source: Source::Quest(quest.id),
                how: format!("the quest {}", quest.name),
                found: self.look_into(&target),
                ac_price: limits.ac_price.or(Some(0)),
                in_season: limits.in_season,
                items: Vec::new(),
            });
        }
        let ways: Vec<&Way> = ways
            .iter()
            .filter(|w| !w.by_quest || routes.is_empty())
            .collect();
        // A way that is gone only counts when there is nothing else.
        let all_gone = routes.is_empty() && ways.iter().all(|w| w.rare);
        let open = ways.into_iter().filter(|w| all_gone || !w.rare);
        routes.extend(open.map(|way| self.look_into_way(&target, way, &limits)));
        (!routes.is_empty()).then_some(routes)
    }

    fn look_into_way(&self, target: &Target, way: &Way, limits: &Limits) -> Route {
        let mut found = Findings {
            needs: way.needs.clone(),
            blocked: Vec::new(),
            unsure: way.missing.clone(),
        };
        found.needs.extend(self.facts.needs(target));
        if way.rare {
            found
                .blocked
                .push("it is rare and no longer offered".into());
        }
        if way.member == Some(true) {
            self.members_only("this way is members only", &mut found);
        }
        let in_season = match way.seasonal {
            Some(false) => Some(true),
            Some(true) if !way.months.is_empty() => {
                let open = way.months.contains(&self.facts.month());
                if !open {
                    found
                        .blocked
                        .push(format!("only in {}", month_names(&way.months)));
                }
                Some(open)
            }
            Some(true) => {
                let event = way.event.as_deref().map_or_else(
                    || "it is seasonal".to_string(),
                    |event| format!("it is seasonal ({event})"),
                );
                found
                    .unsure
                    .push(format!("{event}, and whether it is open now is not known"));
                None
            }
            None => limits.in_season,
        };
        if way.ac_price.is_none() && way.missing.is_empty() {
            found.unsure.push("its price is not known".into());
        }
        if way.kind == "quest" {
            // Only a quest number from the game's lists can be run; the wiki names none.
            found
                .unsure
                .push("the number of this quest is not known, so it can't be run".into());
        }
        let limits = Limits {
            ac_price: way.ac_price,
            choice: way.required_choice(self.facts),
            in_season: None,
            needs_group: limits.needs_group,
        };
        self.check_limits(&limits, &mut found);
        Route {
            source: Source::Listing(way.clone()),
            how: way.how.clone(),
            found,
            ac_price: way.ac_price,
            in_season,
            items: way
                .items
                .iter()
                .map(|i| format!("{} {}", i.count, i.name))
                .collect(),
        }
    }

    fn reasons(&self, wanted: bool, needed_by: Option<&str>, time: Time) -> Vec<String> {
        let reason = match (needed_by, time.saves) {
            (Some(other), _) if wanted && self.own_order => {
                format!("Moved ahead of your own order, because this needs it first: {other}")
            }
            (Some(other), _) => format!("This needs it first: {other}"),
            (None, _) if self.own_order => "Your own order".into(),
            (None, Some(saves)) => format!("Doing it now saves about {saves} minutes on the rest"),
            (None, None) => "In the order you added it; how much time it saves is not known".into(),
        };
        vec![reason]
    }

    fn not_known(&self, target: &Target, limits: &Limits, time: Time) -> Vec<&'static str> {
        let class = match target {
            Target::Class { name } => Some(self.facts.class(name)),
            _ => None,
        };
        let ac = class.is_some_and(|c| c.is_none_or(|c| c.ac != Some(false)));
        let member = class.flatten().is_some_and(|c| c.member.is_none());
        [
            (member, "whether it is members only"),
            (time.takes.is_none(), "the time it takes"),
            (ac && limits.ac_price.is_none(), "the AC price"),
            (limits.in_season.is_none(), "whether it is in season"),
            (limits.needs_group.is_none(), "whether it needs a group"),
        ]
        .into_iter()
        .filter_map(|(missing, what)| missing.then_some(what))
        .collect()
    }

    fn done(&self, target: &Target) -> Reading<bool> {
        fn at_least<T: PartialOrd>(have: &Reading<T>, want: &T) -> Reading<bool> {
            match have {
                Reading::Known(have) => Reading::Known(have >= want),
                Reading::Unknown(why) => Reading::unknown(why),
            }
        }
        match target {
            Target::Level { level } => at_least(&self.scan.level, level),
            Target::Gold { amount } => at_least(&self.scan.gold, amount),
            Target::Reputation { id, rank } => at_least(&self.scan.reputation_rank(*id), rank),
            Target::Class { name } => self.scan.owns_class(name),
            Target::ClassRank { name } => match self.scan.class(name) {
                Some(class) => at_least(&class.rank, &TOP_RANK),
                None => self.scan.owns_class(name),
            },
            Target::Story { slot, step } => self.scan.story_step_done(*slot, *step),
        }
    }

    /// For a target that is known to be open: its needs, and what this character can't do.
    fn look_into(&self, target: &Target) -> Findings {
        let mut found = Findings::default();
        match target {
            Target::Level { .. } => {}
            Target::Gold { amount } => {
                let cap = self.facts.gold_cap();
                if *amount > cap {
                    found
                        .blocked
                        .push(format!("a character can hold {} gold at most", commas(cap)));
                }
            }
            Target::Reputation { id, .. } => self.look_into_reputation(*id, &mut found),
            Target::Class { name } => match self.facts.class(name) {
                Some(class) => self.look_into_class(class, &mut found),
                None => found
                    .unsure
                    .push("this class is not in the game data".into()),
            },
            Target::ClassRank { name } => found.needs.push(Target::Class { name: name.clone() }),
            Target::Story { slot, step } => self.look_into_story(*slot, *step, &mut found),
        }
        found.needs.extend(self.facts.needs(target));
        self.check_limits(&self.facts.limits(target), &mut found);
        found
    }

    fn look_into_reputation(&self, id: i32, found: &mut Findings) {
        let quests: Vec<&QuestFact> = self
            .facts
            .quests()
            .iter()
            .filter(|q| q.faction == Some(id))
            .collect();
        // The quest to begin with: open to this account, then the fewest points, then the level.
        match quests
            .iter()
            .min_by_key(|q| (self.shut(q), q.faction_points, q.level, q.id))
        {
            None => found
                .unsure
                .push("no quest for this reputation is in the game data".into()),
            Some(quest) => {
                if quest.member {
                    self.members_only("every quest for it is members only", found);
                }
                need_level(quest, found);
            }
        }
    }

    /// The quest to do for a class: open to this account, then the lowest level.
    fn class_quest(&self, class: &ClassFact) -> Option<&QuestFact> {
        let quests = class.quests.iter().filter_map(|id| self.facts.quest(*id));
        quests.min_by_key(|q| (self.shut(q), q.level, q.faction_points, q.id))
    }

    fn look_into_class(&self, class: &ClassFact, found: &mut Findings) {
        if class.member == Some(true) {
            self.members_only("this class is members only", found);
        }
        let Some(quest) = self.class_quest(class) else {
            found
                .unsure
                .push("how to get this class is not known".into());
            return;
        };
        if quest.member && class.member != Some(true) {
            // Other ways to get it are routes of their own, so this one is judged alone.
            self.members_only("the only quest known for it is members only", found);
        }
        // CSV carries the quest ID, while the corresponding wiki rows carry
        // restrictions. Never discard those when collapsing duplicate sources, but a
        // restriction holds only when every row has it: one live row keeps the quest open.
        let by_quest: Vec<&Way> = self.facts.ways(&class.name).iter().filter(|w| w.by_quest).collect();
        if !by_quest.is_empty() {
            if by_quest.iter().all(|w| w.rare) {
                found.blocked.push("this class quest is no longer offered".into());
            }
            if by_quest.iter().all(|w| w.member == Some(true)) {
                self.members_only("this class quest is members only", found);
            }
        }
        let choice = super::facts::quest_choice(self.facts, &class.name);
        self.check_limits(&Limits { choice, ..Default::default() }, found);
        self.need_for_quest(quest, found);
        for item in &quest.requirements {
            let choice = super::facts::ingredient_choice(self.facts, &item.name);
            self.check_limits(&Limits { choice, ..Default::default() }, found);
            if self.facts.class(&item.name).is_some() && !same_name(&item.name, &class.name) {
                found.needs.push(Target::Class {
                    name: item.name.clone(),
                });
            }
        }
        if quest.slot > 0 && quest.value > 1 {
            // The game opens a story quest when the step before it is done.
            let before = story_quests(self.facts, quest.slot)
                .map(|q| q.value)
                .filter(|v| *v < quest.value)
                .max();
            found.needs.extend(before.map(|step| Target::Story {
                slot: quest.slot,
                step,
            }));
        }
    }

    fn look_into_story(&self, slot: i32, last: i32, found: &mut Findings) {
        let Reading::Known(reached) = self.scan.story_step(slot) else {
            return;
        };
        let left: BTreeSet<i32> = story_quests(self.facts, slot)
            .map(|q| q.value)
            .filter(|v| *v > reached && *v <= last)
            .collect();
        if !left.is_empty()
            && let Some(why) = stories::skipped_for_now(stories::note(slot), self.facts.month())
        {
            found.blocked.push(why);
        }
        let mut members = Vec::new();
        for step in left {
            // Several quests can be the same step; any one of them does.
            let quest = story_quests(self.facts, slot)
                .filter(|q| q.value == step)
                .min_by_key(|q| (self.shut(q), q.level, q.faction_points, q.id));
            let Some(quest) = quest else { continue };
            if quest.member {
                members.push(quest.name.as_str());
            }
            self.need_for_quest(quest, found);
        }
        match members[..] {
            [] => {}
            [one] => self.members_only(&format!("this part is members only: {one}"), found),
            _ => {
                self.members_only(&format!("members only: {} of its quests", members.len()), found);
            }
        }
    }

    fn need_for_quest(&self, quest: &QuestFact, found: &mut Findings) {
        need_level(quest, found);
        if let Some(id) = quest.faction
            && quest.faction_points > 0
        {
            found.needs.push(Target::Reputation {
                id,
                rank: rank_for_needed_points(quest.faction_points),
            });
        }
    }

    /// Whether a quest is closed to this account, so another quest is a better pick.
    fn shut(&self, quest: &QuestFact) -> bool {
        quest.member && self.scan.member != Reading::Known(true)
    }

    fn members_only(&self, what: &str, found: &mut Findings) {
        match &self.scan.member {
            Reading::Known(true) => {}
            Reading::Known(false) => found.blocked.push(what.into()),
            Reading::Unknown(_) => {
                found.unsure.push(format!(
                    "{what}, and whether this account is a member is not known"
                ));
            }
        }
    }

    fn check_limits(&self, limits: &Limits, found: &mut Findings) {
        if let Some(price) = limits.ac_price.filter(|p| *p > 0) {
            let limit = self.options.ac_limit;
            let shown = commas(price);
            if price > limit {
                found.blocked.push(format!(
                    "it costs {shown} ACs and your limit is {}",
                    commas(limit)
                ));
            } else {
                match &self.scan.acs {
                    Reading::Known(have) if *have < price => {
                        found.blocked.push(format!(
                            "it costs {shown} ACs and you have {}",
                            commas(*have)
                        ));
                    }
                    Reading::Known(_) => {}
                    Reading::Unknown(_) => {
                        found
                            .unsure
                            .push(format!("it costs {shown} ACs and your ACs are not known"));
                    }
                }
            }
        }
        if limits.in_season == Some(false) {
            found.blocked.push("it is out of season".into());
        }
        if limits.needs_group == Some(true) {
            found.blocked.push("it needs a group".into());
        }
        if let Some(choice) = limits.choice.filter(|c| !self.options.choices.contains(c)) {
            found.blocked.push(format!(
                "you have not allowed this choice: {}",
                choice.label()
            ));
        }
    }

    fn title(&self, target: &Target) -> String {
        let class = |name: &str| {
            self.facts
                .class(name)
                .map_or_else(|| name.to_string(), |c| c.name.clone())
        };
        match target {
            Target::Level { level } => format!("Reach level {level}"),
            Target::Gold { amount } => format!("Hold {} gold", commas(*amount)),
            Target::Reputation { id, rank } => {
                let met = self
                    .scan
                    .reputations
                    .known()
                    .into_iter()
                    .flatten()
                    .find(|r| r.id == Some(*id));
                match met
                    .map(|r| r.name.as_str())
                    .or_else(|| self.facts.reputation_name(*id))
                {
                    Some(name) => format!("Reach rank {rank} with {name}"),
                    None => {
                        format!("Reach rank {rank} with reputation {id} (its name is not known)")
                    }
                }
            }
            Target::Class { name } => format!("Get the class {}", class(name)),
            Target::ClassRank { name } => format!("Rank {} to {TOP_RANK}", class(name)),
            Target::Story { slot, step } => {
                match story_quests(self.facts, *slot).find(|q| q.value == *step) {
                    Some(quest) => {
                        let story = stories::note(*slot).map_or("the story", |n| n.name.as_str());
                        format!("Finish {story} up to {}", quest.name)
                    }
                    None => format!("Finish story {slot}"),
                }
            }
        }
    }
}

fn need_level(quest: &QuestFact, found: &mut Findings) {
    if quest.level > 1 {
        found.needs.push(Target::Level { level: quest.level });
    }
}

/// Months 6 and 7 as "June and July".
fn month_names(months: &[u32]) -> String {
    let names: Vec<String> = months
        .iter()
        .filter_map(|m| u8::try_from(*m).ok())
        .filter_map(|m| chrono::Month::try_from(m).ok())
        .map(|m| m.name().to_string())
        .collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// 1234567 as "1,234,567".
fn commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (at, c) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// One reason for all the needs that share it, naming the first two.
pub(super) fn needed_first(which: &str, needs: &[String]) -> Option<String> {
    let first = needs[..needs.len().min(2)].join(", ");
    Some(match needs.len() {
        0 => return None,
        1 => format!("it needs this first, {which}: {first}"),
        2 => format!("it needs these first, {which}: {first}"),
        n => format!("it needs these first, {which}: {first} and {} more", n - 2),
    })
}

/// Why the way at `at` was picked over the others. Each score is (can, AC tier, new steps,
/// items), and the pick has the lowest.
fn pick_reason(tried: &[(Can, u8, usize, usize)], at: usize) -> String {
    let best = tried[at];
    let others = || (0..tried.len()).filter(|i| *i != at).map(|i| tried[i]);
    let rivals = || others().filter(|o| o.0 == best.0);
    let count = tried.len();
    if count == 1 {
        "the only way known".to_string()
    } else if best.0 == Can::No {
        format!("the closest of {count} ways, none of which can be done now")
    } else if best.0 == Can::Maybe {
        format!("the closest of {count} ways, none of which is certain")
    } else if rivals().next().is_none() {
        format!("the only one of {count} ways this character can do now")
    } else if best.1 == 0 && rivals().all(|o| o.1 > 0) {
        "because it costs no ACs".to_string()
    } else if rivals().all(|o| o.1 > best.1) {
        "because every other way costs ACs".to_string()
    } else if rivals().filter(|o| o.1 == best.1).all(|o| o.2 > best.2) {
        "because it needs the fewest things first".to_string()
    } else {
        format!("one of {count} ways, and no other is easier")
    }
}

#[cfg(test)]
#[test]
fn the_pick_reason_names_the_ac_tier_when_that_decides() {
    let tried = [(Can::Yes, 1, 3, 0), (Can::Yes, 2, 1, 0), (Can::Yes, 2, 0, 0)];
    assert_eq!(pick_reason(&tried, 0), "because every other way costs ACs");
    let tried = [(Can::Yes, 2, 1, 0), (Can::Yes, 2, 3, 0)];
    assert_eq!(pick_reason(&tried, 0), "because it needs the fewest things first");
    let tried = [(Can::Yes, 0, 5, 0), (Can::Yes, 2, 1, 0)];
    assert_eq!(pick_reason(&tried, 0), "because it costs no ACs");
}

#[cfg(test)]
#[test]
fn round1_shipped_class_routes_cannot_reach_legion_only_steps_with_choice_off() {
    use super::facts::CsvFacts;
    use super::scan::Scan;
    use super::wiki::WikiFacts;
    let facts = WikiFacts::new(CsvFacts::default()).unwrap();
    let mut scan = Scan::nothing("unread");
    scan.member = Reading::Known(true);
    scan.level = Reading::Known(100);
    let options = Options {
        ac_limit: i64::MAX,
        ..Default::default()
    };
    let planner = Planner {
        scan: &scan,
        facts: &facts,
        options: &options,
        own_order: false,
        wanted: &[],
        open: vec![],
        out: Default::default(),
    };
    let mut checked = 0;
    for class in facts.classes() {
        for route in planner.routes(&class.name).unwrap_or_default() {
            let parts = match &route.source {
                Source::Quest(id) => &facts.quest(*id).unwrap().requirements,
                Source::Listing(way) => &way.items,
            };
            if parts.iter().any(|p| {
                same_name(&p.name, "Legion Token") || {
                    let ways = facts.ways(&p.name);
                    !ways.is_empty() && ways.iter().all(|w| w.choice.is_some())
                }
            }) {
                checked += 1;
                assert!(
                    route.found.blocked.iter().any(|s| s.contains("Legion")),
                    "{}",
                    class.name
                );
            }
        }
    }
    assert!(checked > 0);
}
