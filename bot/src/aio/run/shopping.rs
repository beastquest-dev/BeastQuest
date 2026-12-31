//! Gear trips in the game: the way to an enhancement shop, and one enhancement at a time with its
//! answer checked. What to buy is decided in `gear`.

use std::sync::atomic::Ordering;

use super::*;
use crate::commands::CommandContext;
use crate::control::exec::with_ctx;
use crate::engine::pace::ms;
use crate::engine::spend::{ChainPurchase, SpendBook};
use crate::game::state::SimpleItem;
use crate::gbot::BotConfig;
use crate::host::FlashArg;

const TRAVEL_MS: u64 = 5_000;
const MAP_LOAD_MS: u64 = 40_000;
/// The game takes a moment after an enhancement before it takes the next one.
const SETTLE_MS: u64 = 600;

/// The message that enhances a worn item, as the game's own shop sends it.
fn message(room: i32, order: &Order) -> String {
    let (item, enhancement) = (order.want.piece.item_id, order.listing.item_id);
    format!("%xt%zm%enhanceItemShop%{room}%{item}%{enhancement}%{}%", order.want.shop)
}

/// Whether the worn item now holds what was bought.
fn holds(items: &[SimpleItem], order: &Order) -> bool {
    pieces_of(items).get(order.want.slot).is_some_and(|piece| {
        piece.item_id == order.want.piece.item_id
            && piece.level == order.listing.level
            && piece.pattern == order.want.pattern
    })
}

fn pieces_of(items: &[SimpleItem]) -> crate::engine::enhance::Pieces {
    crate::engine::enhance::Pieces::equipped(items)
}

impl BotWorld {
    pub(super) fn worn(&self) -> Option<Worn> {
        let bot = self.bot.upgrade()?;
        let max_hp = bot.read_player(|p| (p.loaded && !p.map_loading).then_some(p.max_hp))?;
        Worn::read(&bot.state.inventory_list(), max_hp, Facts::shipped())
    }

    /// Runs one step of a trip with the game to itself. Stop ends it.
    fn on_trip<R>(&self, step: impl FnOnce(&Arc<Bot>, &mut CommandContext<'_>) -> R) -> Result<R, String> {
        let bot = self.bot.upgrade().ok_or("the tab was closed")?;
        if self.busy(&bot) {
            return Err("another script is running".into());
        }
        {
            // Held while it is set, so a Stop in between is never lost.
            let stop = self.shared.stop.lock();
            if stop.is_some() {
                return Err("it was stopped".into());
            }
            self.shared.trip.store(true, Ordering::Release);
        }
        let done = with_ctx(&bot, &self.shared.trip, BotConfig::default(), |ctx| step(&bot, ctx));
        self.shared.trip.store(false, Ordering::Release);
        done.map_err(|e| e.message)
    }

    pub(super) fn go_to_shop(&self, shop: i32, map: &str) -> Result<Vec<ShopItem>, String> {
        self.on_trip(|bot, ctx| {
            let there = || bot.read_player(|p| p.map.eq_ignore_ascii_case(map));
            ctx.exit_combat_to_entrance(1_500);
            if ctx.is_in_combat() {
                return Err("the character could not leave the fight".into());
            }
            if !there() {
                let way = [FlashArg::from(map), FlashArg::from("Enter"), FlashArg::from("Spawn")];
                let _ = ctx.flash.call_bool("joinMap", &way);
                if !ctx.wait_until(TRAVEL_MS, 200, there) {
                    return Err(format!("the way to {map} did not work"));
                }
                let loaded = || !ctx.flash.call_bool("isMapLoading", &[]).unwrap_or(false);
                if !ctx.wait_until(MAP_LOAD_MS, 250, loaded) {
                    return Err(format!("{map} did not load"));
                }
                bot.pace.map_settling();
            }
            let id = [FlashArg::from(shop)];
            let _ = ctx.flash.call_bool("loadShop", &id);
            let open = || {
                ctx.flash.call_bool("isShopLoaded", &id).unwrap_or(false)
                    && bot.state.shop.read().as_ref().is_some_and(|s| s.id == shop)
            };
            if !ctx.wait_until(ms::SHOP_OPEN, 200, open) {
                return Err(format!("shop {shop} did not open"));
            }
            let items = bot.state.shop.read().as_ref().filter(|s| s.id == shop).map(|s| s.items.clone());
            items.ok_or_else(|| format!("shop {shop} did not open"))
        })?
    }

    pub(super) fn buy_enhancement(&self, order: &Order) -> Result<(), Oops> {
        self.buy_enhancement_in(order, SpendBook::shared())
    }

    fn buy_enhancement_in(&self, order: &Order, book: &SpendBook) -> Result<(), Oops> {
        self.on_trip(|bot, ctx| {
            if ctx.is_in_combat() {
                return Err(Oops::Skip("a fight started".into()));
            }
            let Some(login) = login_of(bot) else {
                return Err(Oops::Skip("the game is logged out".into()));
            };
            if login != self.login {
                return Err(Oops::Skip("another character is logged in".into()));
            }
            let (map, gold) = bot.read_player(|p| (p.map.clone(), p.gold));
            if !map.eq_ignore_ascii_case(&order.want.map) || gold < order.listing.cost {
                return Err(Oops::Skip("the character or its gold is not where it was".into()));
            }
            // The item must still be worn as it was when the enhancement was picked.
            let worn = pieces_of(&bot.state.inventory_list());
            let same = worn.get(order.want.slot).is_some_and(|now| {
                now.item_id == order.want.piece.item_id
                    && now.char_item_id == order.want.piece.char_item_id
                    && now.level == order.want.piece.level
            });
            if !same {
                return Err(Oops::Skip(format!("the {} was changed", order.want.word)));
            }
            // The last look before gold is spent: the switch may have gone off on the way.
            if !self.caller.may_enhance() {
                return Err(Oops::Skip("an assistant started this plan".into()));
            }
            let line = book
                .record_gear(
                    &ChainPurchase {
                        login: &login,
                        run_id: "aio-beast",
                        item_id: order.listing.item_id,
                        item: &order.listing.name,
                        shop_id: order.want.shop,
                        map: &map,
                        quantity: 1,
                        unit_gold: order.listing.cost,
                        ac: None,
                        gold_before: gold,
                    },
                    order.want.piece.char_item_id,
                )
                .map_err(|why| Oops::Stop(format!("the purchase could not be written down: {why}")))?;
            let sent = if ctx.is_running() {
                bot.capture.send_to_server(&message(bot.state.room_id(), order))
            } else {
                Err("it was stopped".into())
            };
            if let Err(why) = sent {
                // Never sent, so it costs nothing and counts against no cap.
                if let Err(e) = line.cancelled(&why) {
                    bot.logs.push_debug(format!("[AIO Beast] {e}"));
                }
                return Err(Oops::Skip(why));
            }
            // Sent is sent: Stop doesn't cut the wait for the answer short.
            let from = Instant::now();
            let mut bought = holds(&bot.state.inventory_list(), order);
            while !bought && from.elapsed() < Duration::from_millis(ms::BUY_ANSWER) {
                std::thread::sleep(Duration::from_millis(100));
                bought = holds(&bot.state.inventory_list(), order);
            }
            let why = (!bought)
                .then(|| format!("the game did not confirm level {} on the {}", order.listing.level, order.want.word));
            ctx.sleep(SETTLE_MS);
            let after = bot.read_player(|p| p.gold);
            if let Err(e) = line.finish(bought, Some(after), why.as_deref()) {
                bot.logs.push_debug(format!("[AIO Beast] {e}"));
            }
            why.map_or(Ok(()), |why| Err(Oops::Stop(why)))
        })
        .unwrap_or_else(|why| Err(Oops::Skip(why)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::gear::tests as wear;
    use super::*;
    use crate::engine::enhance::Slot;

    fn order(slot: Slot, item_id: i32, level: i32) -> Order {
        let mut worn = wear::worn(1);
        for piece in [&mut worn.pieces.class, &mut worn.pieces.weapon].into_iter().flatten() {
            piece.item_id = item_id;
        }
        let (wants, _) = gear::wanted(Facts::shipped(), &worn, level);
        let want = wants.iter().find(|w| w.slot == slot).unwrap();
        let player = crate::engine::enhance::Player { level, member: false };
        match gear::choose(Facts::shipped(), want, &wear::shop(), player, 10_000) {
            Choice::Buy(order) => *order,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_message_is_the_one_the_games_shop_sends() {
        assert_eq!(message(1, &order(Slot::Weapon, 1, 18)), "%xt%zm%enhanceItemShop%1%1%2972%141%");
        assert_eq!(message(7, &order(Slot::Class, 15654, 18)), "%xt%zm%enhanceItemShop%7%15654%3055%141%");
    }

    struct Quiet;
    impl crate::host::FlashHost for Quiet {
        fn call(&self, _: &str, _: &[FlashArg]) -> Result<String, crate::host::BotError> {
            Ok("false".into())
        }
    }

    /// `username` logged in at the shop's map with plenty of gold, wearing the sword `order` is
    /// for as the item `char_item_id`, and a spend book of its own.
    fn at_the_shop(username: &str, char_item_id: i32) -> (Arc<Bot>, BotWorld, Order, SpendBook, std::path::PathBuf) {
        let order = order(Slot::Weapon, 1, 18);
        let bot = Bot::new();
        bot.set_host(Arc::new(Quiet));
        bot.state.update_player(crate::state::PlayerSnapshot {
            logged_in: true,
            loaded: true,
            alive: true,
            hp: 100,
            state: 1,
            username: username.into(),
            map: order.want.map.clone(),
            gold: 100_000,
            ..Default::default()
        });
        let sword = crate::game::state::parse_simple_item(&serde_json::json!({
            "ItemID": 1, "CharItemID": char_item_id, "sName": "A sword", "sType": "Sword", "sES": "Weapon",
            "bEquip": 1, "EnhID": 1, "EnhLvl": order.want.piece.level, "EnhPatternID": order.want.pattern, "ProcID": 0
        }))
        .unwrap();
        *bot.state.inventory.write() = vec![sword];
        let world = BotWorld {
            login: "hero".into(),
            data: OnceLock::new(),
            bot: Arc::downgrade(&bot),
            shared: Default::default(),
            caller: Box::new(OwnerCaller),
            facts: WikiFacts::new(Default::default()).unwrap(),
            story_dirs: Default::default(),
            stories: OnceLock::new(),
            began: Instant::now(),
            run_id: Mutex::new(None),
            times: Kept::default(),
            class_coins: Mutex::new(None),
        };
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bq-aio-enhance-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let book = SpendBook::open(dir.clone(), Arc::new(crate::engine::spend::SystemClock));
        (bot, world, order, book, dir)
    }

    /// W2 P2-3: an enhancement whose message never left is cancelled and counts against no cap.
    #[test]
    fn an_enhancement_never_sent_costs_nothing() {
        let (bot, world, order, book, dir) = at_the_shop("Hero", 11);
        // A test tab has no game socket, so the send fails.
        assert!(matches!(world.buy_enhancement_in(&order, &book), Err(Oops::Skip(_))));
        let lines = book.today_lines(&book.account_key("hero").unwrap()).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!((lines[0].sent, lines[0].counted()), (Some(false), 0));
        bot.shutdown();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// W2 P2-6: nothing is written down or sent for another character or another item.
    #[test]
    fn an_enhancement_is_only_for_the_plans_character_and_item() {
        for (username, char_item_id, why) in
            [("Other", 11, "another character"), ("Hero", 12, "was changed")]
        {
            let (bot, world, order, book, dir) = at_the_shop(username, char_item_id);
            match world.buy_enhancement_in(&order, &book) {
                Err(Oops::Skip(said)) => assert!(said.contains(why), "{said}"),
                other => panic!("{other:?}"),
            }
            let login = username.to_lowercase();
            assert!(book.today_lines(&book.account_key(&login).unwrap()).unwrap().is_empty());
            bot.shutdown();
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn only_the_right_item_at_the_bought_level_counts() {
        let order = order(Slot::Weapon, 1, 18);
        let state = std::sync::Arc::new(crate::game::state::GameState::default());
        let packets = crate::game::state::StatePacketInterceptor::new(state.clone(), Default::default());
        let sword = |item_id: i32, level: i32, pattern: i32| {
            crate::game::state::parse_simple_item(&serde_json::json!({
                "ItemID": item_id, "CharItemID": 11, "sName": "A sword", "sType": "Sword", "sES": "Weapon",
                "bEquip": 1, "EnhID": 1, "EnhLvl": level, "EnhPatternID": pattern, "ProcID": 0
            }))
            .unwrap()
        };
        *state.inventory.write() = vec![sword(1, 1, 2)];
        assert!(!holds(&state.inventory_list(), &order), "before the answer");
        let answer = include_str!("../../engine/enhance/fixtures/enhance-shop.jsonl").lines().nth(1).unwrap();
        let answer: serde_json::Value = serde_json::from_str(answer).unwrap();
        packets.handle_json_packet(&serde_json::json!({ "b": { "o": answer } }));
        assert!(holds(&state.inventory_list(), &order), "after it");
        for wrong in [sword(1, 14, 2), sword(1, 16, 3), sword(2, 16, 2)] {
            assert!(!holds(&[wrong], &order));
        }
        assert!(!holds(&[], &order));
    }
}
