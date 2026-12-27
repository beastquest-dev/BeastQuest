//! A class attempt owns the outfit until its chain has stopped. Cleanup is
//! independent of the chain's stop flag, including when the runner reports an error.
use super::*;
use std::sync::atomic::AtomicU32;
use crate::aio::{
    classes::{self, Bags},
    goals::Options,
    TOP_RANK, rank_starts_at,
    scan::load_bank_in_game,
};
use crate::engine::chain_act::ChainAction;
use crate::gbot::{BotCommand, same_name};
use crate::host::FlashArg;
use crate::script_library::data::RefData;

#[derive(Clone, Default)]
pub(crate) struct StateNow {
    pub options: Options,
    pub bags: Bags,
    pub worn: Vec<String>,
    pub rank: Option<u32>,
    pub banked: bool,
    pub points: i32,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Progress {
    pub rank: Option<u32>,
    pub points: i32,
    pub items: Vec<i32>,
}

impl StateNow {
    fn reached(&self, rank: bool) -> bool {
        self.rank.is_some_and(|r| !rank || r >= 10)
    }
}

impl<W: World> Player<'_, W> {
    pub(super) fn play_class(&mut self, step: &Step) -> Result<Option<String>, Halt> {
        let (name, ranking) = match &step.target {
            Target::Class { name } => (name.as_str(), false),
            Target::ClassRank { name } => (name.as_str(), true),
            _ => unreachable!(),
        };
        let since = self.world.now();
        let mut reason = "No class route is open.".to_string();
        let mut avoid = HashSet::new();
        for attempt in 1..=TRIES {
            let me = self.present()?;
            let state = match self.world.class_state(name) {
                Ok(state) => state,
                Err(why) => return Ok(Some(why)),
            };
            if state.reached(ranking) {
                return Ok(None);
            }
            let chains = if ranking {
                if state.rank.is_none() {
                    return Ok(Some(format!("Get {name} first.")));
                }
                if state.worn.is_empty() {
                    return Ok(Some("Your current class could not be read.".into()));
                }
                let playing = Playing {
                    title: &step.title,
                    need: Need::Xp,
                    target: 10,
                    since,
                    try_no: attempt,
                    avoid: avoid.clone(),
                    compare: Compare::Open,
                    beyond: HashSet::new(),
                    too_strong: None,
                };
                let spot = match self.pick_winnable(&playing, &me) {
                    Ok(Some(s)) => s,
                    Ok(None) => return Ok(Some("No rank farm fits your level.".into())),
                    Err(why) => return Ok(Some(self.wait_for_level(&step.title, &me, None, &why))),
                };
                avoid.insert(spot.id.clone());
                vec![classes::rank(name, spot, state.banked)]
            } else {
                match self.world.class_routes(step, &state) {
                    Ok(v) => v,
                    Err(why) => return Ok(Some(why)),
                }
            };
            let mut available = Vec::new();
            for mut chain in chains {
                let ready = state
                    .bags
                    .prepare(&mut chain, name, &state.options)
                    .and_then(|_| classes::allowance(&chain, &state.options, self.reserved));
                match ready {
                    Ok(cost) => available.push((chain, cost)),
                    Err(why) => {
                        self.world.class_skip(&why);
                        reason = why;
                    }
                }
            }
            if available.is_empty() {
                if state.bags.free == Some(0) && state.bags.bank_free == Some(0) {
                    return Err(Halt::stopped("Your bag and bank are both full."));
                }
                return Ok(Some(reason));
            }
            let (chain, cost) = &available[(attempt as usize - 1).min(available.len() - 1)];
            if self.no_buying
                && chain
                    .steps
                    .iter()
                    .any(|s| s.action.as_ref().is_some_and(|a| a.shop().is_some()))
            {
                return Ok(Some("Buying stopped after an unexpected shop answer.".into()));
            }
            self.present()?;
            self.reserved += cost;
            for action in chain.steps.iter().filter_map(|s| s.action.as_ref()) {
                self.world.note(&action.describe());
            }
            self.shown.state = AioState::Running;
            self.shown.pause_cause = None;
            self.shown.step = Some(StepNow {
                title: step.title.clone(),
                unit: Unit::Class,
                now: i64::from(state.rank.unwrap_or(0)),
                target: if ranking { 10 } else { 1 },
                spot: chain.name.clone(),
                spot_measured: false,
                xp_now: me.xp,
                xp_needed: me.xp_needed,
                points_now: None,
                points_needed: None,
                try_no: attempt,
                running_secs: (self.world.now() - since).as_secs(),
            });
            self.show();
            self.check_stop()?;
            self.world.start_class(chain, *cost).map_err(Halt::stopped)?;
            let result = self.watch_class(name, ranking, since, chain);
            let left = self.leave();
            if ranking {
                self.world
                    .restore(&self.login, &state.worn, name)
                    .map_err(Halt::stopped)?;
            }
            left?;
            match result? {
                Leg::Reached => return Ok(None),
                Leg::Beyond(why) => return Ok(Some(self.wait_for_level(&step.title, &me, Some(chain), &why))),
                Leg::Stuck(why) => reason = why,
                Leg::Move => {}
            }
            self.world.note(&reason);
        }
        Ok(Some(reason))
    }

    fn watch_class(&mut self, name: &str, ranking: bool, since: Duration, chain: &QuestChain) -> Result<Leg, Halt> {
        let mut fight = Fight::default();
        let places = places(chain);
        let mut deaths_seen = 0;
        let mut previous: Option<Me> = None;
        let mut last = None;
        let mut idle = Duration::ZERO;
        let mut deaths_at = 0;
        let mut meter = super::reputation::PointMeter::default();
        let mut points_seen = None;
        loop {
            self.world.rest(TICK);
            self.check_stop()?;
            let run = self.world.run();
            if let RunNow::Ended {
                outcome,
                reason,
                step_failed,
            } = &run
            {
                let leg = self.ended(*outcome, reason.clone(), *step_failed)?;
                if self.world.class_state(name).is_ok_and(|s| s.reached(ranking)) {
                    return Ok(Leg::Reached);
                }
                return Ok(if *outcome == RunOutcome::Finished {
                    Leg::Stuck(format!("The chain ended before the game confirmed {name}."))
                } else {
                    leg
                });
            }
            let RunNow::Going {
                paused, deaths, line, ..
            } = run
            else {
                unreachable!()
            };
            let Some(me) = self.world.me() else {
                points_seen = None;
                self.wait_shown(PauseCause::LoggedOut, "Waiting for the same character to log in again.");
                continue;
            };
            self.same(&me)?;
            if paused {
                points_seen = None;
                self.wait_shown(PauseCause::Player, "The bot is paused.");
                continue;
            }
            let gained = previous
                .as_ref()
                .is_some_and(|p| me.level > p.level || me.xp > p.xp || me.gold > p.gold);
            let round = Round {
                level: me.level,
                gained,
                died: deaths.saturating_sub(deaths_seen).into(),
            };
            deaths_seen = deaths;
            if let Some(why) = self.look_at_fight(&self.login, &mut fight, round, &chain.name, &places) {
                return Ok(Leg::Beyond(why));
            }
            previous = Some(me);
            idle += TICK;
            if let Some(state) = self.world.class_progress(name, chain) {
                let rank = state.rank;
                let points = (ranking && state.points > 0).then_some(i64::from(state.points));
                let passed = self.world.now();
                if let Some((at, before)) = points_seen.replace((passed, points)) {
                    meter.add(passed.saturating_sub(at), points.zip(before).map(|(now, before)| (now - before).max(0)));
                }
                // Rank loops revisit commands even when no class points arrive.
                let progress = ((!ranking).then_some(line), state);
                if last.as_ref() != Some(&progress) {
                    last = Some(progress);
                    idle = Duration::ZERO;
                    deaths_at = deaths;
                }
                self.shown.state = AioState::Running;
                self.shown.pause_cause = None;
                if let Some(step) = self.shown.step.as_mut() {
                    step.running_secs = (self.world.now() - since).as_secs();
                    if let Some(rank) = rank {
                        step.now = i64::from(rank);
                    }
                    let start = rank_starts_at(step.now as u32);
                    step.points_now = points.map(|p| (p - start).max(0));
                    step.points_needed = points.map(|_| rank_starts_at(step.now as u32 + 1) - start);
                }
                self.shown.rate_per_min = meter.rate().filter(|rate| *rate > 0);
                self.shown.time_left_secs = self.shown.rate_per_min.zip(points).and_then(|(rate, points)| {
                    u64::try_from((rank_starts_at(TOP_RANK) - points).max(0) * 60 / rate).ok()
                });
                self.show();
            }
            if deaths.saturating_sub(deaths_at) >= DEATHS_IN_A_ROW {
                return Ok(Leg::Stuck("Three deaths without class progress.".into()));
            }
            if idle >= STUCK_AFTER {
                return Ok(Leg::Stuck(format!("No progress toward {name} for 3 minutes.")));
            }
        }
    }
}

impl BotWorld {
    pub(super) fn read_class(&self, name: &str) -> Result<StateNow, String> {
        let bot = self.bot.upgrade().ok_or("The tab closed.")?;
        if login_of(&bot).as_ref() != Some(&self.login) {
            return Err("The character changed.".into());
        }
        let player = bot.state.snapshot();
        let bag = bot.state.inventory_list();
        let bank = bot.state.bank_list();
        let class =
            |i: &&crate::state::SimpleItem| i.category.eq_ignore_ascii_case("Class") && same_name(&i.name, name);
        let owned = bag.iter().find(class);
        let banked = owned.is_none() && bank.iter().any(|i| class(&i));
        let points = owned.map_or(0, |i| i.qty);
        let rank = owned.or_else(|| bank.iter().find(class)).map(|i| {
            if same_name(&player.class_name, name) {
                player.class_rank.max(1) as u32
            } else {
                crate::aio::rank_of_points(i.qty.into())
            }
        });
        let mut worn = Vec::new();
        if !player.class_name.is_empty() && bag.iter().any(|i| same_name(&player.class_name, &i.name)) {
            worn.push(player.class_name);
            worn.extend(
                bag.iter()
                    .filter(|i| i.equipped && !i.category.eq_ignore_ascii_case("Class"))
                    .map(|i| i.name.clone()),
            );
        }
        let free = crate::engine::world::inventory_space(&bot.state).map(|s| s.free());
        let bank_free = crate::engine::world::bank_space(&bot.state).map(|s| s.free());
        Ok(StateNow {
            options: Self::goals(&self.login).ok_or("Cannot read class options.")?.options,
            bags: Bags {
                bag,
                bank,
                free,
                bank_free,
            },
            worn,
            rank,
            points,
            banked,
        })
    }

    pub(super) fn routes_for(&self, step: &Step, state: &StateNow) -> Result<Vec<QuestChain>, String> {
        let data = self
            .data
            .get_or_init(|| RefData::load(&self.story_dirs.0))
            .as_ref()
            .map_err(Clone::clone)?;
        let bot = self.bot.upgrade().ok_or("The tab closed.")?;
        if login_of(&bot).as_ref() != Some(&self.login) || !bot.state.bank_loaded() {
            return Err("Cannot confirm the character's classes.".into());
        }
        let Target::Class { name } = &step.target else {
            unreachable!()
        };
        classes::routes(name, &step.sources, &self.facts, &state.options, data, &state.bags)
    }

    pub(super) fn put_back(&self, login: &str, items: &[String], training: &str) -> Result<(), String> {
        let bot = self
            .bot
            .upgrade()
            .ok_or("The tab closed before gear could be restored.")?;
        let pending = PendingOutfit {
            login: login.into(),
            training: training.into(),
            items: items.to_vec(),
            run: self.run_id.lock().clone(),
            shared: self.shared.clone(),
            start: self.shared.starts.load(Ordering::Acquire),
            refused: AtomicU32::new(0),
        };
        // The last fight or a respawn has to end first, and the goals after this one wait for it.
        // Stop need not wait, and the worker never owns the tab.
        let from = Instant::now();
        while from.elapsed() < OUTFIT_WAIT {
            if pending.attempt(&bot)? {
                bot.logs.push_script("AIO Beast put your class and gear back on.");
                return Ok(());
            }
            if self.stop_asked().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let waiting = "Your outfit is pending. AIO Beast will put it back when this character is alive and idle here.";
        bot.logs.push_script(waiting);
        let weak = Arc::downgrade(&bot);
        std::thread::Builder::new()
            .name("aio-outfit".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(250));
                    let Some(bot) = weak.upgrade() else { return };
                    if bot.is_shut_down() {
                        return;
                    }
                    let message = match pending.attempt(&bot) {
                        Ok(false) => continue,
                        Ok(true) => "AIO Beast put your class and gear back on.".to_string(),
                        Err(why) => why,
                    };
                    bot.logs.push_script(message.clone());
                    let mut shown = pending.shared.snapshot.lock();
                    if shown.why == waiting {
                        shown.why = message;
                        shown.seq += 1;
                    }
                    return;
                }
            })
            .map_err(|e| format!("Could not wait to restore your gear: {e}"))?;
        Err(waiting.into())
    }

    pub(super) fn read_bank_for_classes(&self, login: &str, goals: &Goals) -> bool {
        use crate::aio::goals::GoalKind;
        if goals
            .list()
            .iter()
            .any(|g| !g.paused && matches!(g.kind, GoalKind::Class { .. } | GoalKind::Classes { .. }))
            && let Some(bot) = self.bot.upgrade()
            && !bot.state.bank_loaded()
        {
            return load_bank_in_game(&bot, &|| {
                self.stop_asked().is_none() && login_of(&bot).as_deref() == Some(login)
            });
        }
        false
    }
}

/// How often the game may refuse the outfit before the player is told.
const OUTFIT_TRIES: u32 = 5;

/// How long a run waits for the character to be idle before it gives up on the outfit.
const OUTFIT_WAIT: Duration = Duration::from_secs(60);

struct PendingOutfit {
    login: String,
    training: String,
    items: Vec<String>,
    run: Option<String>,
    shared: Arc<Shared>,
    start: u64,
    /// Times the game refused a piece.
    refused: AtomicU32,
}

impl PendingOutfit {
    fn ready(&self, bot: &Arc<Bot>) -> Result<bool, String> {
        let current = bot.runner.runs().current();
        let latest = current.as_ref().map(|r| r.run_id.clone()).or_else(|| last_run(bot));
        if latest != self.run || self.start != self.shared.starts.load(Ordering::Acquire) || cs_running(bot) {
            return Err("Another run started. AIO Beast left your outfit alone.".into());
        }
        if bot.is_shut_down() || current.is_some() || bot.runner.is_running() {
            return Ok(false);
        }
        let p = bot.state.snapshot();
        if !p.logged_in
            || !p.username.eq_ignore_ascii_case(&self.login)
            || !p.loaded
            || !p.alive
            || p.hp <= 0
            || p.state != 1
            || p.class_name.is_empty()
        {
            return Ok(false);
        }
        let original = |name: &str| self.items.iter().any(|i| same_name(i, name));
        if (!same_name(&self.training, &p.class_name) && !original(&p.class_name))
            || bot
                .state
                .inventory
                .read()
                .iter()
                .any(|i| i.equipped && !original(&i.name) && !same_name(&i.name, &self.training))
        {
            return Err("You changed your outfit. AIO Beast left it alone.".into());
        }
        Ok(true)
    }

    /// False keeps this outfit pending, without any deadline.
    fn attempt(&self, bot: &Arc<Bot>) -> Result<bool, String> {
        let mut failed = Vec::new();
        for item in &self.items {
            if !self.ready(bot)? {
                return Ok(false);
            }
            // A refused item ends its Wear command. Still try the other slots.
            let running = AtomicBool::new(true);
            crate::control::exec::with_ctx(bot, &running, Default::default(), |ctx| {
                let action = ChainAction::Wear { item: item.clone() };
                crate::commands::execute_command(ctx, &BotCommand::ChainAct { action });
                if !ctx
                    .flash
                    .call_bool("isEquipped", &[FlashArg::from(item.as_str())])
                    .unwrap_or(false)
                {
                    failed.push(item.as_str());
                }
            })
            .map_err(|e| e.message)?;
        }
        if !self.ready(bot)? {
            return Ok(false);
        }
        if failed.is_empty() {
            Ok(true)
        } else if self.refused.fetch_add(1, Ordering::AcqRel) + 1 < OUTFIT_TRIES {
            // Monsters of the farm's room pull the character back into the fight, and the game
            // changes no class in one. The map's entrance is quiet.
            let running = AtomicBool::new(true);
            crate::control::exec::with_ctx(bot, &running, Default::default(), |ctx| {
                let _ = ctx.flash.call_bool("moveToCell", &[FlashArg::from("Enter"), FlashArg::from("Spawn")]);
                ctx.sleep(2000);
            })
            .map_err(|e| e.message)?;
            Ok(false)
        } else {
            Err(format!("The game did not put {} back on.", failed.join(", ")))
        }
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;
    use crate::host::{BotError, FlashHost};
    struct Outfit(Arc<crate::state::GameState>, AtomicBool, AtomicBool);
    impl FlashHost for Outfit {
        fn call(&self, name: &str, _: &[FlashArg]) -> Result<String, BotError> {
            if name == "isEquipped" && !self.0.snapshot().alive {
                self.1.store(true, Ordering::Release);
            }
            if name == "isEquipped" {
                self.2.store(true, Ordering::Release);
            }
            Ok("true".into())
        }
    }

    fn world(bot: &Arc<Bot>) -> BotWorld {
        BotWorld {
            login: "hero".into(),
            data: OnceLock::new(),
            bot: Arc::downgrade(bot),
            shared: Default::default(),
            caller: Box::new(OwnerCaller),
            facts: WikiFacts::new(Default::default()).unwrap(),
            story_dirs: Default::default(),
            stories: OnceLock::new(),
            began: Instant::now(),
            run_id: Mutex::new(None),
            times: Kept::default(),
        }
    }

    #[test]
    fn round1_stop_during_logout_defers_restore_and_reports_the_return() {
        let bot = Bot::new();
        let host = Arc::new(Outfit(
            bot.state.clone(),
            AtomicBool::new(false),
            AtomicBool::new(false),
        ));
        bot.set_host(host.clone());
        let world = world(&bot);
        *world.shared.stop.lock() = Some("Stop".into());
        let why = world.put_back("hero", &["Starter".into()], "Fighter").unwrap_err();
        assert!(why.contains("pending"));
        assert!(!host.2.load(Ordering::Acquire));
        bot.state.update_player(crate::state::PlayerSnapshot {
            logged_in: true,
            loaded: true,
            alive: true,
            hp: 100,
            state: 1,
            username: "Hero".into(),
            class_name: "Fighter".into(),
            ..Default::default()
        });
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && !bot.logs.script_lines().iter().any(|s| s.contains("back on")) {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(bot.logs.script_lines().iter().any(|s| s.contains("back on")));
        assert!(host.2.load(Ordering::Acquire));
        bot.shutdown();
    }

    #[test]
    fn class_points_count_while_the_rank_stays_the_same() {
        let bot = Bot::new();
        bot.state.update_player(crate::state::PlayerSnapshot {
            logged_in: true,
            username: "Hero".into(),
            class_name: "Rogue".into(),
            class_rank: 4,
            ..Default::default()
        });
        let class = |id, name: &str, equipped| crate::state::SimpleItem {
            id,
            name: name.into(),
            category: "Class".into(),
            qty: 1,
            equipped,
            ..Default::default()
        };
        *bot.state.inventory.write() = vec![class(1, "Rogue", true), class(2, "Warrior", false)];
        let world = world(&bot);
        let world = BotWorld { login: "hero".into(), ..world };
        let points = || world.class_progress("Rogue", &QuestChain::new("rank")).unwrap().points;
        let before = points();
        let gain = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"addGoldExp","intGold":90,"intExp":300,"iCP":660,"bonusCP":330,"typ":"m","id":9}}}"#;
        crate::state::StatePacketInterceptor::new(bot.state.clone(), Default::default())
            .handle_json_packet(&serde_json::from_str(gain).unwrap());
        assert_eq!(points(), before + 660);
        assert_eq!(bot.state.item_qty(2, "", false), 1);
        bot.shutdown();
    }

    #[test]
    fn round1_restore_waits_for_respawn() {
        let bot = Bot::new();
        let host = Arc::new(Outfit(
            bot.state.clone(),
            AtomicBool::new(false),
            AtomicBool::new(false),
        ));
        bot.set_host(host.clone());
        let mut p = crate::state::PlayerSnapshot {
            username: "Hero".into(),
            class_name: "Fighter".into(),
            logged_in: true,
            loaded: true,
            ..Default::default()
        };
        bot.state.update_player(p.clone());
        let world = world(&bot);
        let state = bot.state.clone();
        let wake = std::thread::spawn(move || {
            // Longer than a last fight takes to end.
            std::thread::sleep(Duration::from_millis(1500));
            p.alive = true;
            p.hp = 100;
            p.state = 1;
            state.update_player(p);
        });
        world.put_back("hero", &["Starter".into()], "Fighter").unwrap();
        wake.join().unwrap();
        bot.shutdown();
        assert!(!host.1.load(Ordering::Acquire), "restore ran while dead");
        assert!(host.2.load(Ordering::Acquire));
    }

    /// Refuses every piece in the farm's room; takes it at the map's entrance if `kind`.
    struct Crowded {
        kind: bool,
        away: AtomicBool,
        moves: AtomicU32,
    }
    impl FlashHost for Crowded {
        fn call(&self, name: &str, _: &[FlashArg]) -> Result<String, BotError> {
            if name == "moveToCell" {
                self.away.store(true, Ordering::Release);
                self.moves.fetch_add(1, Ordering::AcqRel);
            }
            Ok((name != "isEquipped" || self.kind && self.away.load(Ordering::Acquire)).to_string())
        }
    }

    /// Live, 20261226: Stop in a full room, the game refused Warrior once, and Rogue stayed on.
    #[test]
    fn a_refused_outfit_is_tried_again_at_the_entrance_and_given_up_after_five() {
        for kind in [true, false] {
            let bot = Bot::new();
            let host = Arc::new(Crowded { kind, away: AtomicBool::new(false), moves: AtomicU32::new(0) });
            bot.set_host(host.clone());
            bot.state.update_player(crate::state::PlayerSnapshot {
                logged_in: true,
                loaded: true,
                alive: true,
                hp: 100,
                state: 1,
                username: "Hero".into(),
                class_name: "Rogue".into(),
                ..Default::default()
            });
            let pending = PendingOutfit {
                login: "hero".into(),
                training: "Rogue".into(),
                items: vec!["Warrior".into()],
                run: None,
                shared: Default::default(),
                start: 0,
                refused: AtomicU32::new(0),
            };
            assert!(!pending.attempt(&bot).unwrap());
            assert_eq!(host.moves.load(Ordering::Acquire), 1);
            if kind {
                assert!(pending.attempt(&bot).unwrap());
            } else {
                for _ in 0..3 {
                    assert!(!pending.attempt(&bot).unwrap());
                }
                assert!(pending.attempt(&bot).unwrap_err().contains("Warrior"));
            }
            bot.shutdown();
        }
    }

    #[test]
    fn round1_pending_outfit_survives_long_absence_and_yields_to_player_changes() {
        let bot = Bot::new();
        let host = Arc::new(Outfit(
            bot.state.clone(),
            AtomicBool::new(false),
            AtomicBool::new(false),
        ));
        bot.set_host(host.clone());
        let pending = PendingOutfit {
            login: "hero".into(),
            training: "Fighter".into(),
            items: vec!["Starter".into(), "Blade".into()],
            run: None,
            shared: Default::default(),
            start: 0,
            refused: AtomicU32::new(0),
        };
        // Each poll represents 250 ms. There is no elapsed-time cutoff.
        for _ in 0..300 {
            assert!(!pending.attempt(&bot).unwrap());
        }
        let mut p = crate::state::PlayerSnapshot {
            logged_in: true,
            loaded: true,
            alive: true,
            hp: 100,
            state: 1,
            username: "Other".into(),
            class_name: "Fighter".into(),
            ..Default::default()
        };
        bot.state.update_player(p.clone());
        assert!(!pending.attempt(&bot).unwrap());
        p.username = "Hero".into();
        p.state = 2;
        bot.state.update_player(p.clone());
        assert!(!pending.attempt(&bot).unwrap());
        assert!(!host.2.load(Ordering::Acquire));
        p.state = 1;
        bot.state.update_player(p);
        assert!(pending.attempt(&bot).unwrap());
        assert!(host.2.swap(false, Ordering::AcqRel));
        bot.state.inventory.write().push(crate::state::SimpleItem {
            name: "New helm".into(),
            equipped: true,
            ..Default::default()
        });
        assert!(pending.attempt(&bot).unwrap_err().contains("changed your outfit"));
        bot.state.inventory.write().clear();
        pending.shared.starts.fetch_add(1, Ordering::AcqRel);
        assert!(pending.attempt(&bot).unwrap_err().contains("Another run"));
        assert!(!host.2.load(Ordering::Acquire));
        bot.shutdown();
    }
}
