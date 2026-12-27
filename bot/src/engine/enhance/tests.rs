//! Tests for the enhancement model, unlocks, shops and resolver (RF design 7, EN1 to EN5).
//! Every fixture here is written for these tests; listing names are made up to exercise the
//! matching rule in the facts file.

use super::model::norm;
use super::shops;
use super::*;
use crate::game::state::{ShopItem, SimpleItem};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

fn facts() -> &'static Facts {
    Facts::shipped()
}

fn all_unlocked() -> UnlockTable {
    UnlockTable::with_states(
        facts()
            .unlocks
            .iter()
            .map(|u| (u.name.as_str(), UnlockState::Unlocked)),
    )
}

/// Everything the resolver reads, owned, so each test can change one thing.
struct World {
    player: Player,
    unlocks: UnlockTable,
    listings: BTreeMap<i32, Vec<ShopItem>>,
    homes: BTreeMap<i32, String>,
    trigger: Trigger,
    recent: BTreeSet<i32>,
}

impl World {
    fn new(level: i32) -> Self {
        Self {
            player: Player {
                level,
                member: false,
            },
            unlocks: all_unlocked(),
            listings: BTreeMap::new(),
            homes: BTreeMap::new(),
            trigger: Trigger::Manual,
            recent: BTreeSet::new(),
        }
    }

    fn ctx(&self) -> Context<'_> {
        Context {
            facts: facts(),
            player: self.player,
            unlocks: &self.unlocks,
            listings: &self.listings,
            homes: &self.homes,
            trigger: self.trigger,
            changed_recently: &self.recent,
        }
    }

    fn lock(&mut self, name: &str) {
        let mut states: Vec<(String, UnlockState)> = self
            .unlocks
            .statuses()
            .map(|s| (s.name.clone(), s.state))
            .filter(|(n, _)| n != name)
            .collect();
        states.push((name.to_string(), UnlockState::Locked));
        self.unlocks = UnlockTable::with_states(states.iter().map(|(n, s)| (n.as_str(), *s)));
    }

    fn resolve(&self, picks: &EnhancePicks, slot: Slot, piece: Option<&Piece>) -> Resolution {
        resolve_slot(&self.ctx(), Some(picks), slot, piece)
    }
}

fn picks(v: serde_json::Value) -> EnhancePicks {
    serde_json::from_value(v).expect("picks parse")
}

fn piece(pattern: i32, proc_id: i32, level: i32) -> Piece {
    Piece {
        item_id: 7,
        char_item_id: 700,
        name: "Test Piece".into(),
        level,
        pattern,
        proc_id,
        enh_id: 0,
    }
}

fn unenhanced() -> Piece {
    piece(0, 0, 0)
}

fn listing(name: &str, level: i32) -> ShopItem {
    ShopItem {
        item_id: 9000 + level,
        shop_item_id: 1,
        name: name.into(),
        cost: i64::from(level) * 1000,
        level,
        qty: 1,
        max_stack: 1,
        category: "Enhancement".into(),
        ..ShopItem::default()
    }
}

fn special_id(slot: Slot, name: &str) -> i32 {
    facts().special_named(slot, name).expect("special").id()
}

fn target_of(r: &Resolution) -> &Target {
    r.target()
        .unwrap_or_else(|| panic!("expected a target, got {:?}", r.outcome))
}

const LUCKY: i32 = 9;
const FORGE: i32 = 10;

#[test]
fn shipped_facts_parse_and_check() {
    let f = facts();
    assert_eq!(f.types.len(), 9);
    assert_eq!(f.specials.len(), 25);
    assert_eq!(f.unlocks.len(), 23);
    assert_eq!(f.forge_pattern, FORGE);
    assert_eq!(f.level_switch, 50);
    assert_eq!(f.forge.map, "forge");
    let shops = shops::known_shop_ids(f);
    for id in [
        141, 142, 143, 144, 145, 146, 147, 762, 763, 764, 765, 766, 767, 768, 633, 635, 636, 637,
        638, 639, 2142, 2143, 2164,
    ] {
        assert!(shops.contains(&id), "shop {id} missing");
    }
    assert_eq!(shops.len(), 23);
    // Every unlock quest the design names, with its id.
    let quest = |n: &str| f.unlock(n).map(|u| u.quest);
    assert_eq!(quest("awe"), Some(2937));
    assert_eq!(quest("forge_weapon"), Some(8738));
    assert_eq!(quest("forge_cape"), Some(8758));
    assert_eq!(quest("forge_helm"), Some(8828));
    assert_eq!(quest("ravenous"), Some(9560));
    assert_eq!(quest("hearty"), Some(9466));
    assert!(f.unlock("hearty").is_some_and(|u| u.also.is_some()));
    // No slot or value is shipped until it has been observed in the game.
    assert!(
        f.unlocks
            .iter()
            .all(|u| u.slot.is_none() && u.value.is_none())
    );
}

#[test]
fn facts_check_refuses_bad_files() {
    let good: serde_json::Value =
        serde_json::from_str(include_str!("../../../assets/enhance-facts.json")).expect("json");
    assert!(Facts::parse(&good.to_string()).is_ok());
    let bad = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut v = good.clone();
        edit(&mut v);
        Facts::parse(&v.to_string())
    };
    assert!(bad(&|v| v["version"] = json!(2)).is_err(), "newer version");
    assert!(
        bad(&|v| v["types"][1]["pattern"] = json!(9)).is_err(),
        "two types on one pattern"
    );
    assert!(
        bad(&|v| v["specials"][6]["proc"] = json!(2)).is_err(),
        "two weapon specials on one proc"
    );
    assert!(
        bad(&|v| v["specials"][6]["unlock"] = json!("nothing_by_that_name")).is_err(),
        "unknown unlock"
    );
    assert!(
        bad(&|v| v["specials"][14]["pattern"] = json!(9)).is_err(),
        "cape special on a type's pattern"
    );
    assert!(
        bad(&|v| v["specials"][0]["slot"] = json!("cape")).is_err(),
        "Awe on a cape"
    );
    assert!(
        bad(&|v| v["unlocks"][0]["slot"] = json!(5)).is_err(),
        "slot without value"
    );
    assert!(
        bad(&|v| v["forge"]["cape"]["unlock"] = json!("nope")).is_err(),
        "Forge unlock missing"
    );
}

#[test]
fn ravenous_from_procid() {
    let f = facts();
    let ravenous = f.read_holds(Slot::Weapon, FORGE, 15);
    assert_eq!(ravenous, Holds::Pick(Pick::ForgeSpecial { id: 15 }));
    assert_eq!(
        f.describe(Slot::Weapon, ravenous.pick().unwrap()),
        "Ravenous"
    );
    // The pattern alone does not name the special: pattern 10 read as a weapon special would be
    // Arcana's Concerto (proc 10), which is wrong.
    assert_ne!(
        f.read_holds(Slot::Weapon, FORGE, 15),
        Holds::Pick(Pick::ForgeSpecial { id: 10 })
    );
    // A Forge proc on a normal type's pattern is not something the facts explain.
    assert_eq!(
        f.read_holds(Slot::Weapon, LUCKY, 15),
        Holds::Unknown {
            pattern: LUCKY,
            proc_id: 15
        }
    );
    // The same read from an inventory item, with the proc sent as text.
    let item = SimpleItem {
        id: 55,
        char_item_id: 555,
        name: "Test Blade".into(),
        category: "Sword".into(),
        equipped: true,
        enh_level: 80,
        raw: Some(std::sync::Arc::new(
            json!({"ItemID": 55, "sES": "Weapon", "sType": "Sword", "EnhPatternID": 10, "ProcID": "15", "iEnh": 4321}),
        )),
        ..SimpleItem::default()
    };
    let (slot, p) = Piece::from_item(&item).expect("a weapon");
    assert_eq!(slot, Slot::Weapon);
    assert_eq!(
        (p.pattern, p.proc_id, p.level, p.enh_id, p.char_item_id),
        (10, 15, 80, 4321, 555)
    );
    assert_eq!(
        f.read_holds(slot, p.pattern, p.proc_id),
        Holds::Pick(Pick::ForgeSpecial { id: 15 })
    );
}

#[test]
fn plain_forge_procid_zero() {
    let f = facts();
    assert_eq!(
        f.read_holds(Slot::Weapon, FORGE, 0),
        Holds::Pick(Pick::ForgePlain)
    );
    assert_eq!(f.describe(Slot::Weapon, &Pick::ForgePlain), "Forge");
    assert_eq!(
        f.read_holds(Slot::Cape, FORGE, 0),
        Holds::Pick(Pick::ForgePlain)
    );
    assert_eq!(
        f.read_holds(Slot::Helm, FORGE, 0),
        Holds::Pick(Pick::ForgePlain)
    );
    // The other readings, for contrast.
    assert_eq!(
        f.read_holds(Slot::Weapon, LUCKY, 0),
        Holds::Pick(Pick::Normal { pattern: LUCKY })
    );
    assert_eq!(
        f.read_holds(Slot::Weapon, LUCKY, 2),
        Holds::Pick(Pick::Awe {
            proc_id: 2,
            pattern: LUCKY
        })
    );
    assert_eq!(
        f.describe(
            Slot::Weapon,
            &Pick::Awe {
                proc_id: 2,
                pattern: LUCKY
            }
        ),
        "Awe Spiral Carve (Lucky)"
    );
    assert_eq!(
        f.read_holds(Slot::Cape, 30, 0),
        Holds::Pick(Pick::ForgeSpecial { id: 30 })
    );
    assert_eq!(
        f.read_holds(Slot::Helm, 32, 0),
        Holds::Pick(Pick::ForgeSpecial { id: 32 })
    );
    assert_eq!(
        f.read_holds(Slot::Class, LUCKY, 0),
        Holds::Pick(Pick::Normal { pattern: LUCKY })
    );
    assert_eq!(
        f.read_holds(Slot::Class, FORGE, 0),
        Holds::Unknown {
            pattern: FORGE,
            proc_id: 0
        }
    );
    assert_eq!(f.read_holds(Slot::Weapon, 0, 0), Holds::Nothing);
    assert_eq!(
        f.read_holds(Slot::Helm, 31, 0),
        Holds::Unknown {
            pattern: 31,
            proc_id: 0
        }
    );
}

#[test]
fn forge_weapon_goes_to_2142() {
    let w = World::new(80);
    let p = picks(json!({
        "weapon": [{"kind": "forge", "special": "valiance"}],
        "cape": [{"kind": "forge", "special": "lament"}],
        "helm": [{"kind": "forge", "special": "plain"}]
    }));
    let weapon = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    let t = target_of(&weapon);
    assert_eq!(t.pick, Pick::ForgeSpecial { id: 9 });
    assert_eq!(t.shop_id, 2142);
    assert_eq!(t.reach, Reach::Map("forge".into()));
    let plain = picks(json!({"weapon": [{"kind": "forge"}]}));
    assert_eq!(
        target_of(&w.resolve(&plain, Slot::Weapon, Some(&unenhanced()))).shop_id,
        2142
    );
    assert_eq!(
        target_of(&w.resolve(&p, Slot::Cape, Some(&unenhanced()))).shop_id,
        2143
    );
    assert_eq!(
        target_of(&w.resolve(&p, Slot::Helm, Some(&unenhanced()))).shop_id,
        2164
    );
    // Below level 50 too: Forge shops do not switch.
    let low = World::new(20);
    assert_eq!(
        target_of(&low.resolve(&p, Slot::Weapon, Some(&unenhanced()))).shop_id,
        2142
    );
}

#[test]
fn spellbreaker_shops() {
    let p = picks(json!({
        "class": [{"kind": "normal", "type": "SpellBreaker"}],
        "weapon": [{"kind": "awe", "special": "Spiral Carve", "type": "spellbreaker"}]
    }));
    assert_eq!(
        target_of(&World::new(49).resolve(&p, Slot::Class, Some(&unenhanced()))).shop_id,
        146
    );
    assert_eq!(
        target_of(&World::new(50).resolve(&p, Slot::Class, Some(&unenhanced()))).shop_id,
        764
    );
    let awe = World::new(80).resolve(&p, Slot::Weapon, Some(&unenhanced()));
    assert_eq!(target_of(&awe).shop_id, 636);
    assert_eq!(
        target_of(&awe).pick,
        Pick::Awe {
            proc_id: 2,
            pattern: 8
        }
    );
    // Wizard shares the Awe shop.
    let wizard =
        picks(json!({"weapon": [{"kind": "awe", "special": "awe_blast", "type": "wizard"}]}));
    assert_eq!(
        target_of(&World::new(80).resolve(&wizard, Slot::Weapon, Some(&unenhanced()))).shop_id,
        636
    );
}

#[test]
fn normal_shop_switch_at_50() {
    let f = facts();
    let expect = [
        ("fighter", 141, 768),
        ("thief", 142, 767),
        ("hybrid", 143, 766),
        ("wizard", 144, 765),
        ("healer", 145, 762),
        ("spellbreaker", 146, 764),
        ("lucky", 147, 763),
    ];
    for (name, below, from) in expect {
        let pattern = f.type_named(name).expect("type").pattern;
        let pick = Pick::Normal { pattern };
        for slot in Slot::ALL {
            assert_eq!(
                shops::shop_for(f, slot, &pick, 1),
                Some(below),
                "{name} level 1"
            );
            assert_eq!(
                shops::shop_for(f, slot, &pick, 49),
                Some(below),
                "{name} level 49"
            );
            assert_eq!(
                shops::shop_for(f, slot, &pick, 50),
                Some(from),
                "{name} level 50"
            );
            assert_eq!(
                shops::shop_for(f, slot, &pick, 100),
                Some(from),
                "{name} level 100"
            );
        }
    }
    // Types no known shop sells are passed over, never guessed.
    let p = picks(
        json!({"class": [{"kind": "normal", "type": "adventurer"}, {"kind": "normal", "type": "lucky"}]}),
    );
    let r = World::new(60).resolve(&p, Slot::Class, Some(&unenhanced()));
    assert_eq!(target_of(&r).shop_id, 763);
    assert_eq!(
        r.passed_over,
        vec![Tried {
            index: 0,
            why: PassedOver::NotSold
        }]
    );
}

#[test]
fn level_member_ac_filter() {
    let mut w = World::new(80);
    let mut ac = listing("Lucky Weapon Enhancement", 80);
    ac.ac = true;
    let mut ac_free = listing("Lucky Weapon Enhancement", 1);
    ac_free.ac = true;
    ac_free.cost = 0;
    let mut member = listing("Lucky Weapon Enhancement", 80);
    member.member = true;
    let fixture = vec![
        listing("Lucky Weapon Enhancement", 70),
        listing("Lucky Weapon Enhancement", 75),
        listing("Lucky Weapon Enhancement", 85),
        ac.clone(),
        ac_free,
        member.clone(),
        listing("Lucky Helm Enhancement", 80),
    ];
    w.listings.insert(763, fixture.clone());
    let p = picks(json!({"weapon": [{"kind": "normal", "type": "lucky"}]}));
    let t = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    let chosen = target_of(&t).listing.clone().expect("listing");
    assert_eq!((chosen.level, chosen.member, chosen.ac), (75, false, false));
    // A member may take the members-only listing; nobody takes an AC one or one above level.
    w.player.member = true;
    let chosen = target_of(&w.resolve(&p, Slot::Weapon, Some(&unenhanced())))
        .listing
        .clone()
        .expect("listing");
    assert_eq!((chosen.level, chosen.member, chosen.ac), (80, true, false));
    for player in [
        Player {
            level: 80,
            member: false,
        },
        Player {
            level: 80,
            member: true,
        },
        Player {
            level: 200,
            member: true,
        },
    ] {
        let best = shops::best_listing(
            facts(),
            Slot::Weapon,
            &Pick::Normal { pattern: LUCKY },
            &fixture,
            player,
        )
        .expect("one");
        assert!(!best.ac, "never an AC listing");
        assert!(best.level <= player.level, "never above level");
        assert!(
            player.member || !best.member,
            "never members only for a non-member"
        );
        assert!(
            norm(&best.name).contains("weapon"),
            "never another slot's listing"
        );
    }
    // Only refused listings: the entry is passed over with each reason, and nothing is bought.
    w.player.member = false;
    w.listings.insert(
        763,
        vec![listing("Lucky Weapon Enhancement", 85), ac, member],
    );
    let r = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    assert_eq!(r.outcome, Outcome::Skip(Skip::NothingAvailable));
    assert_eq!(
        r.passed_over,
        vec![Tried {
            index: 0,
            why: PassedOver::NoListing {
                shop_id: 763,
                refused: vec![
                    Refusal::AboveLevel { level: 85 },
                    Refusal::PricedInAc,
                    Refusal::MembersOnly
                ],
            },
        }]
    );
}

#[test]
fn locked_cape_leaves_weapon_and_helm() {
    let p = picks(json!({
        "confirmed": true,
        "weapon": [{"kind": "forge", "special": "valiance"}, {"kind": "normal", "type": "lucky"}],
        "cape": [{"kind": "forge", "special": "lament"}, {"kind": "normal", "type": "lucky"}],
        "helm": [{"kind": "forge", "special": "vim"}, {"kind": "normal", "type": "lucky"}]
    }));
    let pieces = Pieces {
        weapon: Some(unenhanced()),
        cape: Some(unenhanced()),
        helm: Some(unenhanced()),
        ..Pieces::default()
    };
    let mut w = World::new(80);
    let me = ClassPicks {
        name: "Test Class",
        picks: &p,
    };
    let before = plan(&w.ctx(), me, &[], &pieces);
    assert_eq!(
        target_of(before.get(Slot::Cape).unwrap()).pick,
        Pick::ForgeSpecial { id: 30 }
    );
    w.lock("lament");
    let after = plan(&w.ctx(), me, &[], &pieces);
    assert_eq!(
        target_of(after.get(Slot::Cape).unwrap()).pick,
        Pick::Normal { pattern: LUCKY }
    );
    assert_eq!(
        after.get(Slot::Cape).unwrap().passed_over,
        vec![Tried {
            index: 0,
            why: PassedOver::Locked {
                unlock: "lament".into()
            }
        }]
    );
    for slot in [Slot::Weapon, Slot::Helm] {
        assert_eq!(
            before.get(slot),
            after.get(slot),
            "{slot:?} changed when the cape was locked"
        );
    }
    assert_eq!(
        target_of(after.get(Slot::Weapon).unwrap()).pick,
        Pick::ForgeSpecial { id: 9 }
    );
    assert_eq!(
        target_of(after.get(Slot::Helm).unwrap()).pick,
        Pick::ForgeSpecial { id: 25 }
    );
}

#[test]
fn unknown_class_skips() {
    let w = World::new(80);
    let pieces = Pieces {
        class: Some(unenhanced()),
        weapon: Some(unenhanced()),
        cape: Some(unenhanced()),
        helm: Some(unenhanced()),
    };
    for slot in Slot::ALL {
        let r = resolve_slot(&w.ctx(), None, slot, pieces.get(slot));
        assert_eq!(r.outcome, Outcome::Skip(Skip::NoPicksForClass), "{slot:?}");
        assert_eq!(r.text(facts()), "no picks for this class");
    }
    let empty = EnhancePicks::default();
    let p = plan(
        &w.ctx(),
        ClassPicks {
            name: "Unknown Class",
            picks: &empty,
        },
        &[],
        &pieces,
    );
    assert_eq!(p.targets().count(), 0, "a class with no entry buys nothing");
    assert!(
        p.slots
            .iter()
            .all(|r| r.skip() == Some(&Skip::NoPicksForClass))
    );
    // A class with picks for one slot only leaves the others alone.
    let one = picks(json!({"weapon": [{"kind": "normal", "type": "lucky"}]}));
    assert_eq!(
        w.resolve(&one, Slot::Cape, Some(&unenhanced())).outcome,
        Outcome::Skip(Skip::NoPicksForSlot)
    );
}

#[test]
fn no_downgrade_against_own_list() {
    let mut w = World::new(80);
    // Holding an earlier entry of its own list: never given a later one.
    let p = picks(
        json!({"weapon": [{"kind": "forge", "special": "valiance"}, {"kind": "normal", "type": "lucky"}]}),
    );
    w.lock("valiance");
    let r = w.resolve(&p, Slot::Weapon, Some(&piece(FORGE, 9, 60)));
    assert_eq!(
        r.outcome,
        Outcome::Skip(Skip::HoldsEarlierPick { index: 0 })
    );
    // Even when its unlock is unknown (holding it proves it was bought once).
    let mut unknown = World::new(80);
    unknown.unlocks = UnlockTable::with_states([]);
    assert_eq!(
        unknown
            .resolve(&p, Slot::Weapon, Some(&piece(FORGE, 9, 60)))
            .outcome,
        Outcome::Skip(Skip::HoldsEarlierPick { index: 0 })
    );
    // A later entry of its own list is replaced by an earlier one, even a lower kind, once the
    // earlier one can be bought (here: the map its shop opens from is known).
    let lucky_then_valiance = picks(
        json!({"weapon": [{"kind": "normal", "type": "lucky"}, {"kind": "forge", "special": "valiance"}]}),
    );
    let mut w = World::new(80);
    w.homes.insert(763, "testmap".into());
    assert_eq!(
        target_of(&w.resolve(
            &lucky_then_valiance,
            Slot::Weapon,
            Some(&piece(FORGE, 9, 80))
        ))
        .pick,
        Pick::Normal { pattern: LUCKY }
    );
    // Until then the piece keeps the later entry it holds.
    w.homes.clear();
    assert_eq!(
        w.resolve(
            &lucky_then_valiance,
            Slot::Weapon,
            Some(&piece(FORGE, 9, 80))
        )
        .outcome,
        Outcome::Skip(Skip::Done { level: 80 })
    );
    // A normal type is never lower than another normal type.
    let lucky_only = picks(json!({"weapon": [{"kind": "normal", "type": "lucky"}]}));
    assert_eq!(
        target_of(&w.resolve(&lucky_only, Slot::Weapon, Some(&piece(2, 0, 80)))).pick,
        Pick::Normal { pattern: LUCKY }
    );
    // Ids nobody can read are left as they are.
    assert_eq!(
        w.resolve(&lucky_only, Slot::Weapon, Some(&piece(FORGE, 99, 80)))
            .outcome,
        Outcome::Skip(Skip::Unreadable {
            pattern: FORGE,
            proc_id: 99
        })
    );
}

#[test]
fn unlisted_special_kept_unless_replace_unlisted() {
    // The design's example: a Dauntless weapon, list "Ravenous, then Lucky", Ravenous locked.
    let dauntless = piece(FORGE, special_id(Slot::Weapon, "dauntless"), 80);
    let ravenous_then_lucky = picks(
        json!({"weapon": [{"kind": "forge", "special": "ravenous"}, {"kind": "normal", "type": "lucky"}]}),
    );
    let mut w = World::new(80);
    w.lock("ravenous");
    let r = w.resolve(&ravenous_then_lucky, Slot::Weapon, Some(&dauntless));
    assert_eq!(
        r.outcome,
        Outcome::Skip(Skip::WouldDowngrade {
            held: Pick::ForgeSpecial { id: 14 },
            target: Pick::Normal { pattern: LUCKY }
        })
    );
    assert_eq!(
        r.text(facts()),
        "holds Dauntless, which the list does not name; Lucky would be a lower kind"
    );
    // ...unless the owner allows it for that slot.
    let mut allowed = ravenous_then_lucky;
    allowed.replace_unlisted = vec!["weapon".into()];
    assert_eq!(
        target_of(&w.resolve(&allowed, Slot::Weapon, Some(&dauntless))).pick,
        Pick::Normal { pattern: LUCKY }
    );
    // Another Forge special is the same kind, not lower.
    let valiance_then_lucky = picks(
        json!({"weapon": [{"kind": "forge", "special": "valiance"}, {"kind": "normal", "type": "lucky"}]}),
    );
    assert_eq!(
        target_of(&w.resolve(&valiance_then_lucky, Slot::Weapon, Some(&dauntless))).pick,
        Pick::ForgeSpecial { id: 9 }
    );
    // An unlisted Awe weapon: a normal type is lower, Forge is not.
    let awe = piece(LUCKY, 2, 80);
    let lucky_only = picks(json!({"weapon": [{"kind": "normal", "type": "lucky"}]}));
    assert!(matches!(
        w.resolve(&lucky_only, Slot::Weapon, Some(&awe)).skip(),
        Some(Skip::WouldDowngrade { .. })
    ));
    assert_eq!(
        target_of(&w.resolve(&valiance_then_lucky, Slot::Weapon, Some(&awe))).pick,
        Pick::ForgeSpecial { id: 9 }
    );
    // An unlisted Forge cape special: a normal type is lower; plain Forge is the same kind.
    let lucky_cape = picks(json!({"cape": [{"kind": "normal", "type": "lucky"}]}));
    assert!(matches!(
        w.resolve(&lucky_cape, Slot::Cape, Some(&piece(29, 0, 80)))
            .skip(),
        Some(Skip::WouldDowngrade { .. })
    ));
    let cape = picks(json!({"cape": [{"kind": "forge"}, {"kind": "normal", "type": "lucky"}]}));
    assert_eq!(
        target_of(&w.resolve(&cape, Slot::Cape, Some(&piece(29, 0, 80)))).pick,
        Pick::ForgePlain
    );
}

#[test]
fn done_means_best_listing_level() {
    let p = picks(json!({"weapon": [{"kind": "normal", "type": "lucky"}]}));
    let mut w = World::new(80);
    w.listings.insert(
        763,
        vec![
            listing("Lucky Weapon Enhancement", 60),
            listing("Lucky Weapon Enhancement", 75),
        ],
    );
    // Holding the target at the best listing level is done, though below the player's level.
    let r = w.resolve(&p, Slot::Weapon, Some(&piece(LUCKY, 0, 75)));
    assert_eq!(r.outcome, Outcome::Skip(Skip::Done { level: 75 }));
    assert_eq!(r.text(facts()), "already holds Lucky at level 75");
    // A lower level is not done; the target is the best listing.
    let r = w.resolve(&p, Slot::Weapon, Some(&piece(LUCKY, 0, 60)));
    assert_eq!(target_of(&r).listing.as_ref().map(|l| l.level), Some(75));
    // Levelling up does not re-buy what the shop cannot improve.
    w.player.level = 81;
    assert_eq!(
        w.resolve(&p, Slot::Weapon, Some(&piece(LUCKY, 0, 75)))
            .outcome,
        Outcome::Skip(Skip::Done { level: 75 })
    );
    w.player.level = 95;
    assert_eq!(
        w.resolve(&p, Slot::Weapon, Some(&piece(LUCKY, 0, 75)))
            .outcome,
        Outcome::Skip(Skip::Done { level: 75 })
    );
    // A better listing appears: then it is a target again.
    w.listings
        .insert(763, vec![listing("Lucky Weapon Enhancement", 90)]);
    assert_eq!(
        target_of(&w.resolve(&p, Slot::Weapon, Some(&piece(LUCKY, 0, 75))))
            .listing
            .as_ref()
            .map(|l| l.level),
        Some(90)
    );
    // Shop not read yet: the player's level bounds every listing.
    let unread = World::new(80);
    assert_eq!(
        unread
            .resolve(&p, Slot::Weapon, Some(&piece(LUCKY, 0, 80)))
            .outcome,
        Outcome::Skip(Skip::Done { level: 80 })
    );
    let r = unread.resolve(&p, Slot::Weapon, Some(&piece(LUCKY, 0, 70)));
    assert_eq!(target_of(&r).listing, None);
    assert!(
        r.text(facts())
            .contains("price known once the shop is read")
    );
}

#[test]
fn picks_json_round_trip() {
    // The `enhance` object of RF design 4.2, as written there.
    let design = json!({
        "confirmed": false,
        "class":  [{"kind": "normal", "type": "lucky"}],
        "weapon": [{"kind": "forge", "special": "valiance"}, {"kind": "awe", "special": "spiral_carve"}, {"kind": "normal", "type": "lucky"}],
        "cape":   [{"kind": "forge", "special": "lament"}, {"kind": "normal", "type": "lucky"}],
        "helm":   [{"kind": "forge", "special": "vim"}, {"kind": "normal", "type": "lucky"}],
        "keep":   [],
        "replace_unlisted": []
    });
    let parsed: EnhancePicks = serde_json::from_value(design.clone()).expect("parse");
    assert_eq!(serde_json::to_value(&parsed).expect("write"), design);
    assert_eq!(parsed.weapon[1], Entry::awe("spiral_carve", None));
    assert_eq!(parsed.cape[0], Entry::forge("lament"));
    assert_eq!(parsed.class[0], Entry::normal("lucky"));
    // Fields this version does not know, plain Forge without a special, an Awe type and kept
    // slots all survive a round trip unchanged.
    let wider = json!({
        "confirmed": true,
        "class": [],
        "weapon": [{"kind": "forge"}, {"kind": "awe", "special": "mana_vamp", "type": "healer", "note": "from a later version"}],
        "cape": [{"kind": "something_new", "special": "x"}],
        "helm": [],
        "keep": ["helm"],
        "replace_unlisted": ["Weapon"],
        "future": {"a": 1}
    });
    let parsed: EnhancePicks = serde_json::from_value(wider.clone()).expect("parse");
    assert_eq!(serde_json::to_value(&parsed).expect("write"), wider);
    assert!(parsed.keeps(Slot::Helm) && !parsed.keeps(Slot::Cape));
    assert!(parsed.replaces_unlisted(Slot::Weapon));
    // A missing object reads as no picks.
    let none: EnhancePicks = serde_json::from_value(json!({})).expect("parse");
    assert!(none.is_empty() && !none.confirmed);
    // The class entry of 4.2 holds it under `enhance`.
    let class = json!({"name": "Lich", "enhance": design});
    let inner: EnhancePicks = serde_json::from_value(class["enhance"].clone()).expect("parse");
    assert_eq!(inner.list(Slot::Weapon).len(), 3);
}

#[test]
fn awe_type_comes_from_the_slot_list() {
    let w = World::new(80);
    let p = picks(
        json!({"weapon": [{"kind": "awe", "special": "health_vamp"}, {"kind": "normal", "type": "fighter"}]}),
    );
    let t = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    assert_eq!(
        target_of(&t).pick,
        Pick::Awe {
            proc_id: 4,
            pattern: 2
        }
    );
    assert_eq!(target_of(&t).shop_id, 635);
    // No type anywhere: the entry cannot choose a shop and is passed over.
    let p =
        picks(json!({"weapon": [{"kind": "awe", "special": "health_vamp"}, {"kind": "forge"}]}));
    let r = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    assert_eq!(target_of(&r).pick, Pick::ForgePlain);
    assert!(matches!(&r.passed_over[0].why, PassedOver::Invalid(_)));
}

#[test]
fn invalid_entries_are_passed_over() {
    let w = World::new(80);
    let cases = [
        (
            Slot::Cape,
            json!({"cape": [{"kind": "awe", "special": "spiral_carve", "type": "lucky"}, {"kind": "normal", "type": "lucky"}]}),
        ),
        (
            Slot::Class,
            json!({"class": [{"kind": "forge", "special": "valiance"}, {"kind": "normal", "type": "lucky"}]}),
        ),
        (
            Slot::Helm,
            json!({"helm": [{"kind": "forge", "special": "lament"}, {"kind": "normal", "type": "lucky"}]}),
        ),
        (
            Slot::Weapon,
            json!({"weapon": [{"kind": "normal", "type": "nonsense"}, {"kind": "normal", "type": "lucky"}]}),
        ),
        (
            Slot::Weapon,
            json!({"weapon": [{"kind": "mystery"}, {"kind": "normal", "type": "lucky"}]}),
        ),
    ];
    for (slot, v) in cases {
        let r = w.resolve(&picks(v), slot, Some(&unenhanced()));
        assert_eq!(target_of(&r).index, 1, "{slot:?}");
        assert!(
            matches!(&r.passed_over[0].why, PassedOver::Invalid(_)),
            "{slot:?}"
        );
    }
    // Depths can be read on a helm but is never bought.
    let depths = picks(json!({"helm": [{"kind": "forge", "special": "depths"}]}));
    let r = w.resolve(&depths, Slot::Helm, Some(&unenhanced()));
    assert_eq!(r.outcome, Outcome::Skip(Skip::NothingAvailable));
    assert_eq!(r.passed_over[0].why, PassedOver::NotSold);
    assert_eq!(
        facts().read_holds(Slot::Helm, 23, 0),
        Holds::Pick(Pick::ForgeSpecial { id: 23 })
    );
}

#[test]
fn unknown_unlock_is_not_bought() {
    let mut w = World::new(80);
    w.unlocks = UnlockTable::read(facts(), &NoQuestValues, &BTreeMap::new());
    assert!(
        w.unlocks
            .statuses()
            .all(|s| s.state == UnlockState::Unknown && s.source == UnlockSource::NotKnown)
    );
    let p = picks(
        json!({"weapon": [{"kind": "forge", "special": "valiance"}, {"kind": "awe", "special": "spiral_carve"}, {"kind": "normal", "type": "lucky"}]}),
    );
    let r = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    assert_eq!(target_of(&r).pick, Pick::Normal { pattern: LUCKY });
    assert_eq!(
        r.passed_over,
        vec![
            Tried {
                index: 0,
                why: PassedOver::UnlockUnknown {
                    unlock: "valiance".into()
                }
            },
            Tried {
                index: 1,
                why: PassedOver::UnlockUnknown {
                    unlock: "awe".into()
                }
            },
        ]
    );
}

#[test]
fn unlock_table_reads_quest_values_and_ticks() {
    // A facts file where two quests' slots have been recorded.
    let mut v: serde_json::Value =
        serde_json::from_str(include_str!("../../../assets/enhance-facts.json")).expect("json");
    for u in v["unlocks"].as_array_mut().expect("unlocks") {
        match u["name"].as_str() {
            Some("valiance") => {
                u["slot"] = json!(40);
                u["value"] = json!(3);
            }
            Some("hearty") => {
                u["slot"] = json!(41);
                u["value"] = json!(1);
            }
            _ => {}
        }
    }
    let f = Facts::parse(&v.to_string()).expect("facts");
    let quests = |slot: i32| match slot {
        40 => Some(3),
        41 => Some(1),
        _ => None,
    };
    let ticks: BTreeMap<String, bool> = [
        ("valiance".to_string(), false),
        ("lament".to_string(), true),
        ("vim".to_string(), false),
    ]
    .into();
    let t = UnlockTable::read(&f, &quests, &ticks);
    // The game's value wins over a tick that disagrees.
    assert_eq!(t.state("valiance"), UnlockState::Unlocked);
    assert_eq!(
        t.status("valiance").map(|s| s.source.clone()),
        Some(UnlockSource::QuestValue {
            slot: 40,
            value: 3,
            have: 3
        })
    );
    // Ticks decide where no slot is known.
    assert_eq!(t.state("lament"), UnlockState::Unlocked);
    assert_eq!(t.state("vim"), UnlockState::Locked);
    assert_eq!(t.state("acheron"), UnlockState::Unknown);
    // Hearty's reputation rank cannot be read: done quest plus the owner's tick.
    assert_eq!(t.state("hearty"), UnlockState::Unknown);
    let ticked: BTreeMap<String, bool> = [("hearty".to_string(), true)].into();
    assert_eq!(
        UnlockTable::read(&f, &quests, &ticked).state("hearty"),
        UnlockState::Unlocked
    );
    // A value below the one that means done is locked, whatever the tick says.
    let behind = |slot: i32| (slot == 40).then_some(2);
    let ticked: BTreeMap<String, bool> = [("valiance".to_string(), true)].into();
    assert_eq!(
        UnlockTable::read(&f, &behind, &ticked).state("valiance"),
        UnlockState::Locked
    );
}

#[test]
fn shop_home_unknown_is_preview_only() {
    let p = picks(
        json!({"class": [{"kind": "normal", "type": "lucky"}], "weapon": [{"kind": "forge", "special": "valiance"}]}),
    );
    let mut w = World::new(80);
    let class = w.resolve(&p, Slot::Class, Some(&unenhanced()));
    assert_eq!(target_of(&class).reach, Reach::PreviewOnly);
    assert!(class.text(facts()).contains("preview only"));
    w.homes.insert(763, "testmap".into());
    assert_eq!(
        target_of(&w.resolve(&p, Slot::Class, Some(&unenhanced()))).reach,
        Reach::Map("testmap".into())
    );
    // The Forge map is a fact, not something learned.
    assert_eq!(
        target_of(&w.resolve(&p, Slot::Weapon, Some(&unenhanced()))).reach,
        Reach::Map("forge".into())
    );
}

#[test]
fn unconfirmed_class_not_planned() {
    let mut w = World::new(80);
    w.trigger = Trigger::Automatic;
    let mut p = picks(json!({
        "class": [{"kind": "normal", "type": "lucky"}],
        "weapon": [{"kind": "normal", "type": "lucky"}],
        "cape": [{"kind": "normal", "type": "lucky"}],
        "helm": [{"kind": "normal", "type": "lucky"}]
    }));
    let pieces = Pieces {
        class: Some(unenhanced()),
        weapon: Some(unenhanced()),
        cape: Some(unenhanced()),
        helm: Some(unenhanced()),
    };
    let me = ClassPicks {
        name: "Test Class",
        picks: &p,
    };
    let planned = plan(&w.ctx(), me, &[], &pieces);
    assert_eq!(
        planned.targets().count(),
        0,
        "an automatic trigger planned an unconfirmed class"
    );
    assert!(
        planned
            .slots
            .iter()
            .all(|r| r.skip() == Some(&Skip::NotConfirmed))
    );
    p.confirmed = true;
    let me = ClassPicks {
        name: "Test Class",
        picks: &p,
    };
    assert_eq!(plan(&w.ctx(), me, &[], &pieces).targets().count(), 4);
    // "Enhance now" is the owner's own press after seeing the preview: it plans either way.
    p.confirmed = false;
    w.trigger = Trigger::Manual;
    let me = ClassPicks {
        name: "Test Class",
        picks: &p,
    };
    assert_eq!(plan(&w.ctx(), me, &[], &pieces).targets().count(), 4);
    // Keep wins over everything.
    p.keep = vec!["weapon".into()];
    assert_eq!(
        w.resolve(&p, Slot::Weapon, Some(&unenhanced())).outcome,
        Outcome::Skip(Skip::Keep)
    );
}

#[test]
fn changed_recently_skips_automatic() {
    let mut w = World::new(80);
    w.trigger = Trigger::Automatic;
    let p = picks(json!({"confirmed": true, "weapon": [{"kind": "normal", "type": "lucky"}]}));
    assert!(
        w.resolve(&p, Slot::Weapon, Some(&unenhanced()))
            .target()
            .is_some()
    );
    w.recent.insert(700);
    assert_eq!(
        w.resolve(&p, Slot::Weapon, Some(&unenhanced())).outcome,
        Outcome::Skip(Skip::ChangedRecently)
    );
    // The owner's own press is not limited by the record.
    w.trigger = Trigger::Manual;
    assert!(
        w.resolve(&p, Slot::Weapon, Some(&unenhanced()))
            .target()
            .is_some()
    );
}

#[test]
fn shared_item_conflict_skips() {
    let lich = picks(
        json!({"confirmed": true, "class": [{"kind": "normal", "type": "lucky"}], "weapon": [{"kind": "forge", "special": "valiance"}]}),
    );
    let mage = picks(
        json!({"confirmed": true, "class": [{"kind": "normal", "type": "wizard"}], "weapon": [{"kind": "forge", "special": "arcanas_concerto"}]}),
    );
    let pieces = Pieces {
        class: Some(unenhanced()),
        weapon: Some(piece(LUCKY, 0, 80)),
        ..Pieces::default()
    };
    let mut w = World::new(80);
    w.trigger = Trigger::Automatic;
    let me = ClassPicks {
        name: "Lich",
        picks: &lich,
    };
    let other = ClassPicks {
        name: "ArchMage",
        picks: &mage,
    };
    let p = plan(&w.ctx(), me, &[other], &pieces);
    let weapon = p.get(Slot::Weapon).unwrap();
    let wants = vec![
        ("Lich".to_string(), Pick::ForgeSpecial { id: 9 }),
        ("ArchMage".to_string(), Pick::ForgeSpecial { id: 10 }),
    ];
    assert_eq!(
        weapon.outcome,
        Outcome::Skip(Skip::Conflict {
            wants: wants.clone()
        })
    );
    assert_eq!(
        weapon.text(facts()),
        "classes disagree: Lich wants Valiance, ArchMage wants Arcana's Concerto"
    );
    assert_eq!(
        p.conflicts,
        vec![Conflict {
            slot: Slot::Weapon,
            wants
        }]
    );
    // The class item belongs to one class: never a conflict.
    assert!(p.get(Slot::Class).unwrap().target().is_some());
    // "Enhance now" applies the current class's pick and still names the conflict.
    w.trigger = Trigger::Manual;
    let p = plan(&w.ctx(), me, &[other], &pieces);
    assert_eq!(
        target_of(p.get(Slot::Weapon).unwrap()).pick,
        Pick::ForgeSpecial { id: 9 }
    );
    assert_eq!(p.conflicts.len(), 1);
    // A class whose picks are not confirmed has no say, nor does one that wants the same.
    w.trigger = Trigger::Automatic;
    let mut unconfirmed = mage.clone();
    unconfirmed.confirmed = false;
    let p = plan(
        &w.ctx(),
        me,
        &[ClassPicks {
            name: "ArchMage",
            picks: &unconfirmed,
        }],
        &pieces,
    );
    assert!(p.conflicts.is_empty() && p.get(Slot::Weapon).unwrap().target().is_some());
    let p = plan(
        &w.ctx(),
        me,
        &[ClassPicks {
            name: "Lich Two",
            picks: &lich,
        }],
        &pieces,
    );
    assert!(p.conflicts.is_empty() && p.get(Slot::Weapon).unwrap().target().is_some());
    // A class content with what the piece holds also disagrees with a change, and a kept slot
    // counts as wanting what is on it.
    let holder = picks(json!({"confirmed": true, "weapon": [{"kind": "normal", "type": "lucky"}]}));
    let p = plan(
        &w.ctx(),
        me,
        &[ClassPicks {
            name: "Holder",
            picks: &holder,
        }],
        &pieces,
    );
    assert!(matches!(
        p.get(Slot::Weapon).unwrap().skip(),
        Some(Skip::Conflict { .. })
    ));
    let keeper = picks(
        json!({"confirmed": true, "weapon": [{"kind": "forge", "special": "valiance"}], "keep": ["weapon"]}),
    );
    let p = plan(
        &w.ctx(),
        me,
        &[ClassPicks {
            name: "Keeper",
            picks: &keeper,
        }],
        &pieces,
    );
    assert!(matches!(
        p.get(Slot::Weapon).unwrap().skip(),
        Some(Skip::Conflict { .. })
    ));
}

#[test]
fn script_requests_keep_the_owner_lists() {
    let w = World::new(80);
    let p = picks(
        json!({"weapon": [{"kind": "forge", "special": "valiance"}, {"kind": "normal", "type": "lucky"}], "cape": [{"kind": "normal", "type": "lucky"}]}),
    );
    let lucky = Pick::Normal { pattern: LUCKY };
    let valiance = Pick::ForgeSpecial { id: 9 };
    // Holding an entry of its list: only an earlier entry may replace it.
    let holding_lucky = piece(LUCKY, 0, 80);
    assert_eq!(
        check_requested(&w.ctx(), Some(&p), Slot::Weapon, &holding_lucky, &valiance),
        Ok(())
    );
    let holding_valiance = piece(FORGE, 9, 80);
    assert_eq!(
        check_requested(&w.ctx(), Some(&p), Slot::Weapon, &holding_valiance, &lucky),
        Err(Skip::HoldsEarlierPick { index: 0 })
    );
    let acheron = Pick::ForgeSpecial { id: 11 };
    assert_eq!(
        check_requested(
            &w.ctx(),
            Some(&p),
            Slot::Weapon,
            &holding_valiance,
            &acheron
        ),
        Err(Skip::HoldsEarlierPick { index: 0 })
    );
    // The same enhancement again (a better level) is fine.
    assert_eq!(
        check_requested(
            &w.ctx(),
            Some(&p),
            Slot::Weapon,
            &holding_valiance,
            &valiance
        ),
        Ok(())
    );
    // An unlisted special is not downgraded, with or without picks for the class.
    let lament_cape = piece(30, 0, 80);
    assert_eq!(
        check_requested(&w.ctx(), Some(&p), Slot::Cape, &lament_cape, &lucky),
        Err(Skip::WouldDowngrade {
            held: Pick::ForgeSpecial { id: 30 },
            target: lucky.clone()
        })
    );
    assert!(check_requested(&w.ctx(), None, Slot::Cape, &lament_cape, &lucky).is_err());
    assert_eq!(
        check_requested(&w.ctx(), None, Slot::Cape, &lament_cape, &Pick::ForgePlain),
        Ok(())
    );
    assert_eq!(
        check_requested(&w.ctx(), None, Slot::Cape, &unenhanced(), &lucky),
        Ok(())
    );
    // Keep and the 24-hour record refuse whatever the request.
    let mut kept = p.clone();
    kept.keep = vec!["cape".into()];
    assert_eq!(
        check_requested(&w.ctx(), Some(&kept), Slot::Cape, &unenhanced(), &lucky),
        Err(Skip::Keep)
    );
    let mut recent = World::new(80);
    recent.recent.insert(700);
    assert_eq!(
        check_requested(&recent.ctx(), Some(&p), Slot::Cape, &unenhanced(), &lucky),
        Err(Skip::ChangedRecently)
    );
}

#[test]
fn pieces_from_equipped_items() {
    let item = |id: i32, name: &str, ty: &str, equipped: bool, raw: serde_json::Value| SimpleItem {
        id,
        char_item_id: id * 10,
        name: name.into(),
        category: ty.into(),
        equipped,
        enh_level: 50,
        raw: Some(std::sync::Arc::new(raw)),
        ..SimpleItem::default()
    };
    let long = "x".repeat(500);
    let items = vec![
        item(
            1,
            "Test Class",
            "Class",
            true,
            json!({"sES": "ar", "EnhPatternID": 9}),
        ),
        item(
            2,
            "Spare Axe",
            "Axe",
            false,
            json!({"sES": "Weapon", "EnhPatternID": 2}),
        ),
        item(
            3,
            &long,
            "Axe",
            true,
            json!({"sES": "Weapon", "EnhPatternID": 10, "ProcID": 9, "iEnh": 77}),
        ),
        item(
            4,
            "Test Cape",
            "Cape",
            true,
            json!({"sES": "ba", "EnhPatternID": 30}),
        ),
        item(5, "Test Helm", "Helm", true, json!({"sES": "he"})),
        item(
            6,
            "Test Pet",
            "Pet",
            true,
            json!({"sES": "pe", "EnhPatternID": 9}),
        ),
        item(7, "Test Armor", "Armor", true, json!({"sES": "co"})),
    ];
    let p = Pieces::equipped(&items);
    assert_eq!(
        p.class.as_ref().map(|c| (c.item_id, c.pattern)),
        Some((1, 9))
    );
    let weapon = p.weapon.as_ref().expect("weapon");
    assert_eq!(
        (
            weapon.item_id,
            weapon.pattern,
            weapon.proc_id,
            weapon.enh_id,
            weapon.char_item_id
        ),
        (3, 10, 9, 77, 30)
    );
    assert_eq!(weapon.name.chars().count(), 100, "game text is capped");
    assert_eq!(p.cape.as_ref().map(|c| c.pattern), Some(30));
    assert_eq!(
        p.helm.as_ref().map(|h| (h.pattern, h.proc_id)),
        Some((0, 0))
    );
    assert_eq!(Slot::of_item("Pet", "pe"), None);
    assert_eq!(Slot::of_item("Armor", "co"), None);
    assert_eq!(Slot::of_item("Gauntlet", ""), Some(Slot::Weapon));
}

#[test]
fn texts_are_plain() {
    // Every reason a plan can show, checked for the words and the dash user text never has.
    let f = facts();
    let outcomes = vec![
        Outcome::Skip(Skip::NoPicksForClass),
        Outcome::Skip(Skip::NoPicksForSlot),
        Outcome::Skip(Skip::NotConfirmed),
        Outcome::Skip(Skip::Keep),
        Outcome::Skip(Skip::NothingEquipped),
        Outcome::Skip(Skip::ChangedRecently),
        Outcome::Skip(Skip::Unreadable {
            pattern: 31,
            proc_id: 0,
        }),
        Outcome::Skip(Skip::NothingAvailable),
        Outcome::Skip(Skip::HoldsEarlierPick { index: 0 }),
        Outcome::Skip(Skip::Done { level: 80 }),
        Outcome::Skip(Skip::WouldDowngrade {
            held: Pick::ForgeSpecial { id: 14 },
            target: Pick::Normal { pattern: 9 },
        }),
        Outcome::Skip(Skip::Conflict {
            wants: vec![
                ("A".into(), Pick::ForgePlain),
                (
                    "B".into(),
                    Pick::Awe {
                        proc_id: 6,
                        pattern: 7,
                    },
                ),
            ],
        }),
        Outcome::Target(Target {
            index: 0,
            pick: Pick::ForgePlain,
            shop_id: 2142,
            reach: Reach::PreviewOnly,
            listing: None,
        }),
        Outcome::Target(Target {
            index: 0,
            pick: Pick::Normal { pattern: 9 },
            shop_id: 763,
            reach: Reach::Map("m".into()),
            listing: Some(listing("L", 5)),
        }),
    ];
    let mut texts: Vec<String> = Vec::new();
    for slot in Slot::ALL {
        for holds in [Holds::Nothing, Holds::Pick(Pick::Normal { pattern: 9 })] {
            for outcome in &outcomes {
                texts.push(
                    Resolution {
                        slot,
                        holds: holds.clone(),
                        outcome: outcome.clone(),
                        passed_over: vec![],
                    }
                    .text(f),
                );
            }
        }
    }
    texts.extend(
        [
            Refusal::AboveLevel { level: 9 },
            Refusal::MembersOnly,
            Refusal::PricedInAc,
        ]
        .iter()
        .map(Refusal::text),
    );
    texts.push(include_str!("../../../assets/enhance-facts.json").to_string());
    for t in &texts {
        assert!(!t.contains('\u{2014}'), "em dash in {t}");
        let lower = t.to_lowercase();
        assert!(
            !lower.contains(concat!("grim", "oire")) && !lower.contains(concat!("grim", "lite")),
            "old name in {t}"
        );
    }
}

#[test]
fn no_quest_load_ever() {
    // EN4. Unlock checks only read a quest slot's value through the caller's reader, and only
    // for slots the facts ship; with none shipped yet, the reader is never asked at all.
    let asked = std::cell::RefCell::new(Vec::new());
    let reader = |slot: i32| {
        asked.borrow_mut().push(slot);
        Some(1)
    };
    let table = UnlockTable::read(facts(), &reader, &BTreeMap::new());
    assert!(
        asked.borrow().is_empty(),
        "asked about {:?}",
        asked.borrow()
    );
    let w = World {
        unlocks: table,
        ..World::new(80)
    };
    let p = picks(
        json!({"confirmed": true, "weapon": [{"kind": "forge", "special": "valiance"}, {"kind": "normal", "type": "lucky"}]}),
    );
    let pieces = Pieces {
        weapon: Some(unenhanced()),
        ..Pieces::default()
    };
    let planned = plan(
        &w.ctx(),
        ClassPicks {
            name: "Test Class",
            picks: &p,
        },
        &[],
        &pieces,
    );
    assert_eq!(
        target_of(planned.get(Slot::Weapon).unwrap()).pick,
        Pick::Normal { pattern: LUCKY }
    );
    assert!(asked.borrow().is_empty());
    // And the module cannot reach the game: pure data and a resolver, no game call, no message,
    // no file or network access. The package that acts on a plan does so outside this module.
    let sources = [
        ("mod.rs", include_str!("mod.rs")),
        ("model.rs", include_str!("model.rs")),
        ("resolver.rs", include_str!("resolver.rs")),
        ("shops.rs", include_str!("shops.rs")),
        ("unlocks.rs", include_str!("unlocks.rs")),
    ];
    let forbidden = [
        concat!("Flash", "Host"),
        concat!("Flash", "Arg"),
        concat!("call_", "bool"),
        concat!("call_", "int"),
        concat!("call_", "json"),
        concat!("call_", "str"),
        concat!("call_game", "_function"),
        concat!(".call", "("),
        concat!("send_", "packet"),
        concat!("send", "Packet"),
        concat!("crate::", "Bot"),
        concat!("Arc<", "Bot"),
        concat!("crate::", "host"),
        concat!("load", "Shop"),
        concat!("load", "Quest"),
        concat!("get", "Quests"),
        concat!("std::", "fs"),
        concat!("std::", "net"),
        concat!("std::", "process"),
        concat!("req", "west"),
        concat!("ml", "ua"),
    ];
    for (file, text) in sources {
        for word in forbidden {
            assert!(!text.contains(word), "{file} uses {word}");
        }
    }
}

#[test]
fn setup_file_text_is_capped_in_reasons() {
    // Entry text comes from the class setup file (typed by hand, or read from the person's own
    // script library). A reason that quotes it keeps it plain and short, whatever was written.
    let long = format!("ab\n\u{7}{}", "x".repeat(1 << 20));
    let w = World::new(80);
    let cases = [
        (Slot::Weapon, json!({"kind": "normal", "type": long})),
        (Slot::Weapon, json!({"kind": "forge", "special": long})),
        (
            Slot::Weapon,
            json!({"kind": "awe", "special": long, "type": "lucky"}),
        ),
        (
            Slot::Weapon,
            json!({"kind": "awe", "special": "spiral_carve", "type": long}),
        ),
        (Slot::Weapon, json!({"kind": long})),
        (Slot::Cape, json!({"kind": "forge", "special": long})),
    ];
    for (slot, bad) in cases {
        let mut v = json!({});
        v[slot.key()] = json!([bad, {"kind": "normal", "type": "lucky"}]);
        let r = w.resolve(&picks(v), slot, Some(&unenhanced()));
        assert_eq!(target_of(&r).index, 1, "{slot:?}");
        let PassedOver::Invalid(why) = &r.passed_over[0].why else {
            panic!("expected an invalid entry, got {:?}", r.passed_over);
        };
        assert!(
            why.chars().count() <= 120,
            "{} chars kept",
            why.chars().count()
        );
        assert!(!why.chars().any(char::is_control), "control text kept");
        assert!(why.contains("abx"), "the start of the text is shown: {why}");
    }
    // Class names in a conflict note follow the same rule.
    let mine =
        picks(json!({"confirmed": true, "weapon": [{"kind": "forge", "special": "valiance"}]}));
    let theirs = picks(
        json!({"confirmed": true, "weapon": [{"kind": "forge", "special": "arcanas_concerto"}]}),
    );
    let pieces = Pieces {
        weapon: Some(unenhanced()),
        ..Pieces::default()
    };
    let p = plan(
        &w.ctx(),
        ClassPicks {
            name: &long,
            picks: &mine,
        },
        &[ClassPicks {
            name: "Other",
            picks: &theirs,
        }],
        &pieces,
    );
    let (name, _) = &p.conflicts[0].wants[0];
    assert!(name.chars().count() <= 60 && name.starts_with("ab"));
    assert!(!name.chars().any(char::is_control), "control text kept");
    // And an item name from the game, kept on the piece.
    let item = SimpleItem {
        name: long,
        category: "Axe".into(),
        equipped: true,
        raw: Some(std::sync::Arc::new(json!({"sES": "Weapon"}))),
        ..SimpleItem::default()
    };
    let (_, kept) = Piece::from_item(&item).expect("a weapon");
    assert!(kept.name.chars().count() <= 100 && kept.name.starts_with("ab"));
    assert!(
        !kept.name.chars().any(char::is_control),
        "control text kept"
    );
}

#[test]
fn unreachable_shop_passed_over_for_a_reachable_one() {
    // RF 7.3: the target is the first entry whose shop can be reached under D2 (option A: the
    // shop's own map). Until the map an Awe shop opens from is learned, an Awe entry is passed
    // over and a later Forge entry, whose map is a fact, is taken.
    let p = picks(json!({"weapon": [
        {"kind": "awe", "special": "spiral_carve", "type": "wizard"},
        {"kind": "forge", "special": "valiance"}
    ]}));
    let mut w = World::new(80);
    let r = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    let t = target_of(&r);
    assert_eq!(
        (t.index, t.shop_id, &t.reach),
        (1, 2142, &Reach::Map("forge".into()))
    );
    assert_eq!(
        r.passed_over,
        vec![Tried {
            index: 0,
            why: PassedOver::ShopMapUnknown { shop_id: 636 }
        }]
    );
    // A piece holding the earlier entry keeps it: no move down its own list.
    let awe = piece(6, 2, 80);
    assert_eq!(
        w.resolve(&p, Slot::Weapon, Some(&awe)).skip(),
        Some(&Skip::HoldsEarlierPick { index: 0 })
    );
    // Once the Awe shop's map is learned, the Awe entry is the target.
    w.homes.insert(636, "testmap".into());
    let r = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    assert_eq!(
        (target_of(&r).index, &target_of(&r).reach),
        (0, &Reach::Map("testmap".into()))
    );
    assert!(r.passed_over.is_empty());
    // With no entry reachable, the first one that could be bought is shown, preview only, and
    // only the entries before it are listed as passed over.
    w.homes.clear();
    w.lock("valiance");
    let p = picks(json!({"weapon": [
        {"kind": "forge", "special": "valiance"},
        {"kind": "awe", "special": "spiral_carve", "type": "wizard"},
        {"kind": "normal", "type": "lucky"}
    ]}));
    let r = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    assert_eq!(
        (target_of(&r).index, &target_of(&r).reach),
        (1, &Reach::PreviewOnly)
    );
    assert_eq!(
        r.passed_over,
        vec![Tried {
            index: 0,
            why: PassedOver::Locked {
                unlock: "valiance".into()
            }
        }]
    );
}

#[test]
fn malformed_entries_are_passed_over_and_kept() {
    // One entry that is not a pick (no kind, a field that is not text, not an object at all)
    // is passed over like an unknown kind; the rest of the class's lists still work, and the
    // file is written back exactly as it was read.
    let v = json!({
        "confirmed": true,
        "class": [],
        "weapon": [
            {"special": "valiance"},
            {"kind": null, "special": "valiance"},
            {"kind": 5},
            {"kind": "forge", "special": ["valiance"]},
            {"kind": "normal", "type": 9},
            "lucky",
            null,
            {"kind": "normal", "type": "lucky"}
        ],
        "cape": [{"kind": "forge", "special": "lament"}],
        "helm": [{"kind": "forge", "special": null}],
        "keep": [],
        "replace_unlisted": []
    });
    let p: EnhancePicks =
        serde_json::from_value(v.clone()).expect("one bad entry does not lose the rest");
    assert_eq!(serde_json::to_value(&p).expect("write"), v);
    let w = World::new(80);
    let r = w.resolve(&p, Slot::Weapon, Some(&unenhanced()));
    assert_eq!(target_of(&r).index, 7);
    assert_eq!(r.passed_over.len(), 7);
    for tried in &r.passed_over {
        assert!(
            matches!(tried.why, PassedOver::Invalid(_)),
            "entry {} read as a pick: {:?}",
            tried.index,
            tried.why
        );
    }
    assert_eq!(
        target_of(&w.resolve(&p, Slot::Cape, Some(&unenhanced()))).pick,
        Pick::ForgeSpecial { id: 30 }
    );
    // A null special is no special, as before: plain Forge.
    assert_eq!(
        target_of(&w.resolve(&p, Slot::Helm, Some(&unenhanced()))).pick,
        Pick::ForgePlain
    );
    // A script may not ask for anything a malformed entry seems to name.
    let held = piece(LUCKY, 0, 80);
    assert_eq!(
        check_requested(
            &w.ctx(),
            Some(&p),
            Slot::Weapon,
            &held,
            &Pick::ForgeSpecial { id: 9 }
        ),
        Err(Skip::HoldsEarlierPick { index: 0 })
    );
    // The object's own fields stay strict: a `keep` that cannot be read must not read as
    // "nothing kept", so the caller gets the error and buys nothing for the class.
    assert!(serde_json::from_value::<EnhancePicks>(json!({"keep": "weapon"})).is_err());
}

#[test]
fn conflict_needs_the_current_class() {
    // The plan names a shared-item conflict only when the current class wants something on
    // that piece and a confirmed class wants something else.
    let lich =
        picks(json!({"confirmed": true, "weapon": [{"kind": "forge", "special": "valiance"}]}));
    let mage = picks(
        json!({"confirmed": true, "weapon": [{"kind": "forge", "special": "arcanas_concerto"}]}),
    );
    let class_only =
        picks(json!({"confirmed": true, "class": [{"kind": "normal", "type": "lucky"}]}));
    let locked =
        picks(json!({"confirmed": true, "weapon": [{"kind": "forge", "special": "ravenous"}]}));
    let pieces = Pieces {
        class: Some(unenhanced()),
        weapon: Some(piece(LUCKY, 0, 80)),
        ..Pieces::default()
    };
    let others = [
        ClassPicks {
            name: "Lich",
            picks: &lich,
        },
        ClassPicks {
            name: "ArchMage",
            picks: &mage,
        },
    ];
    let mut w = World::new(80);
    w.lock("ravenous");
    for trigger in [Trigger::Automatic, Trigger::Manual] {
        w.trigger = trigger;
        for (current, why) in [
            (&class_only, Skip::NoPicksForSlot),
            (&locked, Skip::NothingAvailable),
        ] {
            let p = plan(
                &w.ctx(),
                ClassPicks {
                    name: "Healer",
                    picks: current,
                },
                &others,
                &pieces,
            );
            assert!(
                p.conflicts.is_empty(),
                "{trigger:?}: conflict without the current class: {:?}",
                p.conflicts
            );
            assert_eq!(p.get(Slot::Weapon).unwrap().skip(), Some(&why));
        }
        // The current class's own disagreement is named, with every class that has a say.
        let p = plan(
            &w.ctx(),
            ClassPicks {
                name: "Lich Too",
                picks: &lich,
            },
            &others,
            &pieces,
        );
        let valiance = Pick::ForgeSpecial { id: 9 };
        assert_eq!(
            p.conflicts,
            vec![Conflict {
                slot: Slot::Weapon,
                wants: vec![
                    ("Lich Too".into(), valiance.clone()),
                    ("Lich".into(), valiance),
                    ("ArchMage".into(), Pick::ForgeSpecial { id: 10 }),
                ]
            }]
        );
    }
}

#[test]
fn only_a_proven_home_is_given() {
    for shop in [141, 142, 144, 145] {
        assert_eq!(shops::proven_home(facts(), shop), Some("trainers"), "{shop}");
    }
    for shop in [143, 146, 147, 763, 768] {
        assert_eq!(shops::proven_home(facts(), shop), None, "{shop}");
    }
}
