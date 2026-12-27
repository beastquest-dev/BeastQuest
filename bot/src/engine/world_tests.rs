use super::*;
use crate::game::state::PlayerSnapshot;

fn player() -> PlayerSnapshot {
    PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        ..PlayerSnapshot::default()
    }
}

#[test]
fn no_target_is_none() {
    assert_eq!(target_of(&player()), None);
}

#[test]
fn a_monster_target_carries_its_ids_hp_and_auras() {
    let mut p = player();
    p.target_name = "Frogzard".into();
    p.target_hp = 40;
    p.target_max_hp = 100;
    p.target_mon_map_id = 3;
    p.target_mon_id = 14;
    p.target_state = 2;
    p.target_cell = "Enter".into();
    p.target_auras = vec![AuraSnap { name: "Stun".into(), ..AuraSnap::default() }];
    let t = target_of(&p).expect("a target");
    assert_eq!(t.kind, TargetKind::Monster { mon_map_id: 3, mon_id: 14 });
    assert_eq!((t.name.as_str(), t.hp, t.max_hp, t.state, t.cell.as_str()), ("Frogzard", 40, 100, 2, "Enter"));
    assert_eq!(t.auras.len(), 1);
}

#[test]
fn a_player_target_and_the_player_themselves_are_told_apart() {
    let mut p = player();
    p.target_is_player = true;
    p.target_name = "Friend".into();
    assert_eq!(target_of(&p).unwrap().kind, TargetKind::Player);
    // The game shows names in any case; the match ignores it.
    p.target_name = "HERO".into();
    assert_eq!(target_of(&p).unwrap().kind, TargetKind::Myself);
    let st = GameState::default();
    st.update_player(p);
    assert!(targets_self(&st));
    let mut other = player();
    other.target_is_player = true;
    other.target_name = "Friend".into();
    st.update_player(other);
    assert!(!targets_self(&st));
}

#[test]
fn the_control_state_shows_what_kind_of_thing_is_targeted() {
    let bot = crate::Bot::new();
    let mut p = player();
    p.target_is_player = true;
    p.target_name = "hero".into();
    bot.state.update_player(p);
    let v = crate::control::state_view::state_json(&bot, 1, &["player".to_string()], Default::default()).unwrap();
    assert_eq!(v["player"]["target_kind"], "self", "{v}");
    assert!(v["player"]["target"].is_null());
}

#[test]
fn a_counter_attack_shows_in_the_control_state_with_its_monster() {
    use crate::capture::{Interceptor, MessageInfo};
    let bot = crate::Bot::new();
    let v = crate::control::state_view::state_json(&bot, 1, &["player".to_string()], Default::default()).unwrap();
    assert!(v["player"]["counter_attack"].is_null(), "{v}");
    let mut warn = MessageInfo::new(
        r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","anims":[{"cInf":"m:7","msg":"Boss prepares a counter attack!"}]}}}"#,
    );
    bot.anti_counter.intercept(&mut warn, false);
    assert_eq!(counter_attack(&bot).and_then(|c| c.mon_map_id), Some(7));
    let v = crate::control::state_view::state_json(&bot, 1, &["player".to_string()], Default::default()).unwrap();
    assert_eq!(v["player"]["counter_attack"]["mon_map_id"], 7, "{v}");
}

fn feed(state: &std::sync::Arc<GameState>, packets: &[&str]) {
    use crate::capture::{Interceptor, MessageInfo};
    let i = crate::game::state::StatePacketInterceptor::new(state.clone(), std::sync::Arc::new(crate::log::LogBuffer::default()));
    for p in packets {
        i.intercept(&mut MessageInfo::new(*p), false);
    }
}

const LOGIN: &str = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"initUserData","uid":7,"strFrame":"Enter","strPad":"Spawn","data":{"strUsername":"Hero","intHP":100,"iBagSlots":3,"iBankSlots":2,"iHouseSlots":20}}}}"#;
const BAG: &str = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadInventoryBig","bankCount":1,"items":[{"ItemID":1,"sName":"Sword","iQty":1,"iStk":1,"CharItemID":11},{"ItemID":2,"sName":"Scroll","iQty":3,"iStk":10,"CharItemID":12}]}}}"#;

#[test]
fn space_is_unknown_until_the_game_sends_the_slots() {
    let st = std::sync::Arc::new(GameState::default());
    assert_eq!(inventory_space(&st), None);
    assert_eq!(bank_space(&st), None);
}

#[test]
fn inventory_and_bank_space_come_from_login_and_inventory_packets() {
    let st = std::sync::Arc::new(GameState::default());
    feed(&st, &[LOGIN, BAG]);
    assert_eq!(inventory_space(&st), Some(Space { used: 2, slots: 3 }));
    assert_eq!(inventory_space(&st).unwrap().free(), 1);
    assert_eq!(bank_space(&st), Some(Space { used: 1, slots: 2 }));
    assert_eq!(house_slots(&st), Some(20));
    // A stack that is not full takes no new slot; a new item needs a free one.
    assert!(has_room_for(&st, "scroll"));
    assert!(has_room_for(&st, "Shield"));
    // Moving one item to the bank: one less in the bag, one more in the bank.
    feed(&st, &[r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"bankFromInv","ItemID":1,"bSuccess":1}}}"#]);
    assert_eq!(inventory_space(&st), Some(Space { used: 1, slots: 3 }));
    assert_eq!(bank_space(&st), Some(Space { used: 2, slots: 2 }));
    assert_eq!(bank_space(&st).unwrap().free(), 0);
}

/// The player is read from the game many times a second, without the slots.
#[test]
fn the_slots_stay_when_the_player_is_read_again() {
    use crate::state::PlayerSnapshot;
    let st = std::sync::Arc::new(GameState::default());
    // A read from just before the game counts as logged in comes after the login message.
    feed(&st, &[LOGIN, BAG]);
    st.update_player(PlayerSnapshot::default());
    st.update_player(PlayerSnapshot { logged_in: true, ..PlayerSnapshot::default() });
    assert_eq!(inventory_space(&st), Some(Space { used: 2, slots: 3 }));
    assert_eq!((bank_space(&st), house_slots(&st)), (Some(Space { used: 1, slots: 2 }), Some(20)));
}

#[test]
fn a_full_bag_has_room_only_on_a_stack_that_is_not_full() {
    let st = std::sync::Arc::new(GameState::default());
    feed(&st, &[LOGIN.replace("\"iBagSlots\":3", "\"iBagSlots\":2").as_str(), BAG]);
    assert_eq!(inventory_space(&st).unwrap().free(), 0);
    assert!(has_room_for(&st, "Scroll"));
    assert!(!has_room_for(&st, "Sword"), "a full stack of one");
    assert!(!has_room_for(&st, "Shield"));
}

#[test]
fn the_control_state_shows_the_slots_and_the_bank_count() {
    let bot = crate::Bot::new();
    let st = std::sync::Arc::clone(&bot.state);
    feed(&st, &[LOGIN, BAG]);
    let v = crate::control::state_view::state_json(&bot, 1, &["player".to_string()], Default::default()).unwrap();
    let p = &v["player"];
    assert_eq!((p["bag_slots"].as_i64(), p["bank_slots"].as_i64(), p["house_slots"].as_i64(), p["bank_count"].as_i64()), (Some(3), Some(2), Some(20), Some(1)), "{v}");
}

fn pads(names: &[&str]) -> std::collections::HashSet<String> {
    names.iter().map(|n| n.to_ascii_lowercase()).collect()
}

#[test]
fn a_pad_the_cell_has_needs_no_correction() {
    assert_eq!(corrected_pad(&pads(&["Left", "Right"]), "left"), None);
    // Nothing known about the cell yet: leave the pad alone.
    assert_eq!(corrected_pad(&pads(&[]), "Left"), None);
}

#[test]
fn a_missing_pad_is_corrected_by_priority() {
    assert_eq!(corrected_pad(&pads(&["Right", "Left"]), "Spawn"), Some("Left"));
    assert_eq!(corrected_pad(&pads(&["Right", "Center"]), "Top"), Some("Center"));
    assert_eq!(corrected_pad(&pads(&["Down"]), "Spawn"), Some("Down"));
}

/// A game that has only the Left pad in its cell, and records the jumps it is asked for.
struct PadGame {
    jumps: parking_lot::Mutex<Vec<(String, String)>>,
}

impl crate::host::FlashHost for PadGame {
    fn call(&self, name: &str, args: &[crate::host::FlashArg]) -> Result<String, crate::host::BotError> {
        let arg = |i: usize| args.get(i).map(|a| format!("{a:?}")).unwrap_or_default();
        Ok(match name {
            "isNull" => (!arg(0).contains("world.map.Left")).to_string(),
            "moveToCell" => {
                self.jumps.lock().push((arg(0), arg(1)));
                "true".into()
            }
            _ => String::new(),
        })
    }
}

#[test]
fn correcting_a_jump_moves_to_a_pad_the_cell_has() {
    let bot = crate::Bot::new();
    let game = std::sync::Arc::new(PadGame { jumps: parking_lot::Mutex::new(Vec::new()) });
    bot.set_host(game.clone());
    bot.set_game_loaded(true);
    let mut p = player();
    p.cell = "r2".into();
    p.pad = "Spawn".into();
    bot.state.update_player(p);
    assert_eq!(correct_pad_after_jump(&bot, "r2", "Spawn"), Some("Left"));
    let jumps = game.jumps.lock().clone();
    assert_eq!(jumps.len(), 1, "{jumps:?}");
    assert!(jumps[0].0.contains("r2") && jumps[0].1.contains("Left"), "{jumps:?}");
    // A pad the cell has: no second jump.
    assert_eq!(correct_pad_after_jump(&bot, "r2", "Left"), None);
    assert_eq!(game.jumps.lock().len(), 1);
}

const SHOP: &str = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"loadShop","shopinfo":{"ShopID":"5","sName":"Yulgar's Shop","items":[
 {"ItemID":10,"ShopItemID":100,"sName":"Potion","iCost":50,"bCoins":0,"iLvl":1,"iQty":1,"iStk":100,"sType":"Item","bUpg":0},
 {"ItemID":10,"ShopItemID":101,"sName":"Potion","iCost":5,"bCoins":1,"iLvl":1,"iQty":5,"iStk":100,"sType":"Item","bUpg":0},
 {"ItemID":11,"ShopItemID":102,"sName":"Blade of Awe","iCost":200,"bCoins":0,"iLvl":60,"iQty":1,"iStk":1,"sType":"Sword","bUpg":1,
  "FactionID":3,"sFaction":"Good","iReqRep":1000,"iClass":2,"iReqCP":302500,"iQSindex":12,"iQSvalue":4}]}}}}"#;

fn shop_player(level: i32, gold: i64, member: bool) -> PlayerSnapshot {
    let mut p = player();
    p.level = level;
    p.gold = gold;
    p.coins = 0;
    p.member = member;
    p
}

#[test]
fn the_open_shop_and_its_items_come_from_load_shop() {
    let st = std::sync::Arc::new(GameState::default());
    assert!(shop(&st).is_none());
    feed(&st, &[SHOP]);
    let s = shop(&st).expect("a shop");
    assert_eq!((s.id, s.name.as_str(), s.items.len()), (5, "Yulgar's Shop", 3));
    // By name: the first listing; by ids: that exact listing.
    assert_eq!(shop_item(&st, "potion", None, None).unwrap().shop_item_id, 100);
    assert_eq!(shop_item(&st, "", Some(10), Some(101)).unwrap().cost, 5);
    assert!(shop_item(&st, "", Some(10), Some(999)).is_none());
    assert!(shop_item(&st, "Nothing", None, None).is_none());
}

#[test]
fn shop_requirements_say_what_is_met_what_is_not_and_what_cannot_be_checked() {
    let st = std::sync::Arc::new(GameState::default());
    feed(&st, &[SHOP]);
    let blade = shop_item(&st, "Blade of Awe", None, None).unwrap();
    let reqs = shop_requirements(&shop_player(40, 150, false), &blade, 1);
    let find = |k: &str| reqs.iter().find(|r| r.kind == k).unwrap_or_else(|| panic!("{k}: {reqs:?}")).clone();
    assert_eq!(find("level").met, Some(false));
    assert_eq!(find("member").met, Some(false));
    assert_eq!(find("gold").met, Some(false));
    assert_eq!(find("reputation").met, None, "not in BeastQuest's state");
    assert!(find("reputation").text.contains("Good"));
    assert_eq!(find("class_points").met, None);
    assert_eq!(find("quest_progress").met, None);
    let ok = shop_requirements(&shop_player(60, 500, true), &blade, 1);
    assert!(ok.iter().filter(|r| r.met.is_some()).all(|r| r.met == Some(true)), "{ok:?}");
    // Cost counts the quantity; an AC price checks AC.
    let potion = shop_item(&st, "", Some(10), Some(100)).unwrap();
    assert_eq!(shop_requirements(&shop_player(1, 100, false), &potion, 2).iter().find(|r| r.kind == "gold").unwrap().met, Some(true));
    assert_eq!(shop_requirements(&shop_player(1, 100, false), &potion, 3).iter().find(|r| r.kind == "gold").unwrap().met, Some(false));
    let ac = shop_item(&st, "", Some(10), Some(101)).unwrap();
    assert_eq!(shop_requirements(&shop_player(1, 1_000_000, false), &ac, 1).iter().find(|r| r.kind == "ac").unwrap().met, Some(false));
    assert!(unmet(&shop_requirements(&shop_player(40, 150, false), &blade, 1)).contains("level 60"));
}

#[test]
fn a_buy_blocker_names_what_is_missing_only_for_the_shop_that_is_open() {
    let st = std::sync::Arc::new(GameState::default());
    feed(&st, &[SHOP]);
    st.update_player(shop_player(40, 150, false));
    let why = buy_blocker(&st, 0, "Blade of Awe", None, None, 1).expect("blocked");
    assert!(why.contains("Blade of Awe") && why.contains("level 60") && why.contains("membership"), "{why}");
    // Another shop id: the open shop says nothing about it.
    assert_eq!(buy_blocker(&st, 6, "Blade of Awe", None, None, 1), None);
    assert_eq!(buy_blocker(&st, 5, "Potion", None, None, 3), None, "3 potions: three purchases at 50 gold, and 150 gold held");
    // 5 per purchase of the AC listing: 6 items are two purchases.
    assert!(buy_blocker(&st, 5, "", Some(10), Some(101), 6).unwrap().contains("10 AC"));
}

#[test]
fn the_control_state_shop_section_lists_listings_with_their_requirements() {
    let bot = crate::Bot::new();
    let st = std::sync::Arc::clone(&bot.state);
    let v = crate::control::state_view::state_json(&bot, 1, &["shop".to_string()], Default::default()).unwrap();
    assert!(v["shop"].is_null(), "{v}");
    feed(&st, &[SHOP]);
    st.update_player(shop_player(40, 150, false));
    let v = crate::control::state_view::state_json(&bot, 1, &["shop".to_string()], Default::default()).unwrap();
    assert_eq!(v["shop"]["id"], 5, "{v}");
    let blade = &v["shop"]["items"][2];
    assert_eq!((blade["item_id"].as_i64(), blade["shop_item_id"].as_i64()), (Some(11), Some(102)));
    let level = blade["requirements"].as_array().unwrap().iter().find(|r| r["kind"] == "level").unwrap();
    assert_eq!(level["met"], false);
    assert!(v["untrusted_paths"].as_array().unwrap().iter().any(|p| p == "/shop/items/*/name"), "{v}");
}
