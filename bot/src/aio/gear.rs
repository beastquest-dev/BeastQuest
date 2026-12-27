//! Keeping the worn gear enhanced: which worn piece is behind, which shop sells for it, and which
//! listing is bought. Nothing here opens a shop or sends anything. AIO Beast buys gear
//! enhancements with gold and nothing else.
//!
//! What is never bought: anything priced in ACs, a members-only listing for a non-member, a
//! listing above the character's level, and one that is not better than what is on the piece. A
//! piece with an Awe or Forge special, or with something the facts do not explain, is left alone.

use crate::engine::enhance::shops::{self, best_listing, proven_home, shop_for};
use crate::engine::enhance::{Facts, Holds, Pick, Piece, Pieces, Player, Slot};
use crate::game::state::{ShopItem, SimpleItem};

/// How many levels behind the character a weapon is reason enough for a trip. The trainers' shops
/// sell each piece every four levels, and only near the character's level, so a later look can
/// come after the next one has left the shop.
pub const WEAPON_BEHIND: i32 = 4;
/// The same for the other pieces. They are sold one to three levels off the weapon, so a trip for
/// the weapon brings them up too, and this only counts where the weapon can't lead.
pub const BEHIND: i32 = 8;
/// One trip spends at most this part of the gold in hand.
pub const SHARE: i64 = 4;
/// What the game writes in a class's description before the type that suits it.
const RECOMMENDED: &str = "recommended enhancement:";
/// The order the pieces are brought up in: what helps most comes first.
const ORDER: [Slot; 4] = [Slot::Weapon, Slot::Class, Slot::Helm, Slot::Cape];

/// What the character wears.
#[derive(Clone, Debug, Default)]
pub struct Worn {
    pub pieces: Pieces,
    /// The type the game recommends for the class, as its pattern.
    pub class_type: Option<i32>,
    /// What the weapon is called in a line: "sword", "dagger".
    pub weapon: String,
    pub max_hp: i32,
}

impl Worn {
    /// `None` while the game has not said what is worn.
    pub fn read(items: &[SimpleItem], max_hp: i32, facts: &Facts) -> Option<Self> {
        let pieces = Pieces::equipped(items);
        let class = pieces.get(Slot::Class)?;
        let of = |piece: &Piece| items.iter().find(|i| i.char_item_id == piece.char_item_id);
        let class_type = of(class)
            .and_then(|item| item.raw.as_deref())
            .and_then(|raw| raw.get("sDesc")?.as_str())
            .and_then(|desc| recommended(desc, facts));
        let weapon = pieces
            .get(Slot::Weapon)
            .and_then(of)
            .map(|item| item.category.trim().to_ascii_lowercase())
            .filter(|word| (1..=12).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_lowercase()))
            .unwrap_or_else(|| "weapon".into());
        Some(Self { class_type, weapon, max_hp, pieces })
    }

    /// The enhancement levels of everything worn, added up.
    pub fn gear(&self) -> i32 {
        ORDER
            .into_iter()
            .filter_map(|slot| self.pieces.get(slot))
            .fold(0, |sum, piece| sum.saturating_add(piece.level.max(0)))
    }

    fn word(&self, slot: Slot) -> &str {
        match slot {
            Slot::Weapon if self.weapon.is_empty() => "weapon",
            Slot::Weapon => &self.weapon,
            Slot::Class => "class armor",
            Slot::Helm => "helm",
            Slot::Cape => "cape",
        }
    }
}

/// The type a class description recommends, as its pattern.
pub fn recommended(desc: &str, facts: &Facts) -> Option<i32> {
    // Lower case of ASCII only, so a place found in one is the same place in the other.
    let at = desc.to_ascii_lowercase().find(RECOMMENDED)? + RECOMMENDED.len();
    let word: String = desc[at..].trim_start().chars().take_while(|c| c.is_alphabetic()).collect();
    facts.type_named(&word).map(|t| t.pattern)
}

/// A worn piece that is behind, and where its enhancement is sold.
#[derive(Clone, Debug)]
pub struct Want {
    pub slot: Slot,
    /// "sword", "helm".
    pub word: String,
    pub piece: Piece,
    pub pattern: i32,
    pub shop: i32,
    pub map: String,
    /// Far enough behind to be worth a trip of its own.
    pub due: bool,
}

/// A type that can't be bought yet: its shop, and why in one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoShop {
    pub pattern: i32,
    pub why: String,
}

/// The worn pieces that are behind at `level` at all, in the order they are brought up, and the types no
/// proven shop sells.
pub fn wanted(facts: &Facts, worn: &Worn, level: i32) -> (Vec<Want>, Vec<NoShop>) {
    let (mut wants, mut missing) = (Vec::new(), Vec::<NoShop>::new());
    for slot in ORDER {
        let Some(piece) = worn.pieces.get(slot) else { continue };
        let behind = level.saturating_sub(piece.level);
        if behind < 1 {
            continue;
        }
        let due = behind >= if slot == Slot::Weapon { WEAPON_BEHIND } else { BEHIND };
        let own = match facts.read_holds(slot, piece.pattern, piece.proc_id) {
            Holds::Nothing => None,
            Holds::Pick(Pick::Normal { pattern }) => Some(pattern),
            Holds::Pick(_) | Holds::Unknown { .. } => continue,
        };
        let Some(pattern) = worn.class_type.or(own) else { continue };
        let shop = shop_for(facts, slot, &Pick::Normal { pattern }, level);
        if let Some((shop, map)) = shop.and_then(|shop| Some((shop, proven_home(facts, shop)?))) {
            wants.push(Want {
                slot,
                word: worn.word(slot).into(),
                piece: piece.clone(),
                pattern,
                shop,
                map: map.into(),
                due,
            });
        } else if due && !missing.iter().any(|m| m.pattern == pattern) {
            let name = facts.type_by_pattern(pattern).map_or("this type", |t| t.label.as_str());
            let why = match shop {
                Some(shop) => format!("shop {shop} for {name} enhancements has not been checked in the game yet"),
                None => format!("no shop is known for {name} enhancements"),
            };
            missing.push(NoShop { pattern, why });
        }
    }
    (wants, missing)
}

/// One enhancement to buy.
#[derive(Clone, Debug)]
pub struct Order {
    pub want: Want,
    pub listing: ShopItem,
}

impl Order {
    /// "Enhancing the sword (level 16, 760 gold)".
    pub fn line(&self) -> String {
        format!("Enhancing the {} (level {}, {} gold)", self.want.word, self.listing.level, self.listing.cost)
    }
}

#[derive(Clone, Debug)]
pub enum Choice {
    /// The shop has nothing better for the piece.
    Nothing(String),
    /// The best one costs more than may be spent now.
    Short(i64),
    Buy(Box<Order>),
}

/// What to buy for `want` out of the shop's `items`, with `left` gold still free to spend.
pub fn choose(facts: &Facts, want: &Want, items: &[ShopItem], player: Player, left: i64) -> Choice {
    let pick = Pick::Normal { pattern: want.pattern };
    // The shop's number and a listing's name don't say which type it gives, only this does.
    let of_type: Vec<ShopItem> = items.iter().filter(|i| i.pattern == want.pattern).cloned().collect();
    let Ok(listing) = best_listing(facts, want.slot, &pick, &of_type, player) else {
        return Choice::Nothing(format!("shop {} sells nothing for the {}", want.shop, want.word));
    };
    // Looked at again here, whatever picked it.
    if shops::refusal(&listing, player).is_some() || listing.ac || listing.cost < 0 {
        return Choice::Nothing(format!("shop {} sells nothing for the {}", want.shop, want.word));
    }
    if listing.level <= want.piece.level {
        return Choice::Nothing(format!("shop {} sells nothing better for the {}", want.shop, want.word));
    }
    if listing.cost > left {
        return Choice::Short(listing.cost);
    }
    Choice::Buy(Box::new(Order { want: want.clone(), listing }))
}

/// The next level the shop lists for `want` above the character's: before it, another trip finds
/// nothing. `None` when it lists none.
pub fn next_level(facts: &Facts, want: &Want, items: &[ShopItem], player: Player) -> Option<i32> {
    let pick = Pick::Normal { pattern: want.pattern };
    let of_type = items.iter().filter(|i| i.pattern == want.pattern && shops::matches(facts, want.slot, &pick, i));
    let later = of_type.filter(|i| !i.ac && (player.member || !i.member) && i.level > player.level);
    later.map(|i| i.level).min()
}

/// Why an enhancement was not bought.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Oops {
    /// Nothing was sent. The trip ends and the plan goes on.
    Skip(String),
    /// Something was sent and the answer was not the right one. Nothing more is bought in this run.
    Stop(String),
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn piece(level: i32, pattern: i32) -> Piece {
        Piece {
            item_id: 1,
            char_item_id: 11,
            name: "Piece".into(),
            level,
            pattern,
            proc_id: 0,
            enh_id: 1,
        }
    }

    /// A Fighter class with everything at `level`.
    pub fn worn(level: i32) -> Worn {
        let piece = || Some(piece(level, 2));
        Worn {
            pieces: Pieces { class: piece(), weapon: piece(), cape: piece(), helm: piece() },
            class_type: Some(2),
            weapon: "sword".into(),
            max_hp: 1000,
        }
    }

    /// The shop as the game sent it.
    pub fn shop() -> Vec<ShopItem> {
        let state = std::sync::Arc::new(crate::game::state::GameState::default());
        let packets = crate::game::state::StatePacketInterceptor::new(state.clone(), Default::default());
        let line = include_str!("../engine/enhance/fixtures/enhance-shop.jsonl").lines().next().unwrap();
        let o: serde_json::Value = serde_json::from_str(line).unwrap();
        packets.handle_json_packet(&serde_json::json!({ "b": { "o": o } }));
        let shop = state.shop.read().clone().unwrap();
        assert_eq!((shop.id, shop.items.len()), (141, 15));
        shop.items
    }

    fn bought(worn: &Worn, slot: Slot, items: &[ShopItem], player: Player, left: i64) -> Choice {
        let facts = Facts::shipped();
        let (wants, _) = wanted(facts, worn, player.level);
        let want = wants.iter().find(|w| w.slot == slot).expect("the piece is behind");
        choose(facts, want, items, player, left)
    }

    fn listing(choice: Choice) -> (i32, i32, i64) {
        match choice {
            Choice::Buy(o) => (o.listing.item_id, o.listing.level, o.listing.cost),
            other => panic!("{other:?}"),
        }
    }

    const FREE: Player = Player { level: 18, member: false };

    #[test]
    fn a_class_says_which_type_it_wants() {
        let facts = Facts::shipped();
        assert_eq!(recommended("Strong. Recommended enhancement: Fighter. More.", facts), Some(2));
        assert_eq!(recommended("é RECOMMENDED ENHANCEMENT:Fighter", facts), Some(2));
        assert_eq!(recommended("Recommended enhancement: Banana", facts), None);
        assert_eq!(recommended("Recommended enhancement:", facts), None);
        assert_eq!(recommended("A class.", facts), None);
    }

    #[test]
    fn a_trip_is_due_for_the_weapon_first_and_brings_everything_up() {
        let facts = Facts::shipped();
        assert!(wanted(facts, &worn(18), 18).0.is_empty());
        let due = |gear: i32| wanted(facts, &worn(gear), 18).0.iter().filter(|w| w.due).map(|w| w.slot).collect::<Vec<_>>();
        assert!(due(15).is_empty());
        assert_eq!(due(14), [Slot::Weapon]);
        assert_eq!(due(10), ORDER);
        let (wants, missing) = wanted(facts, &worn(14), 18);
        assert_eq!(wants.iter().map(|w| w.slot).collect::<Vec<_>>(), ORDER);
        assert!(wants.iter().all(|w| w.shop == 141 && w.map == "trainers"));
        assert!(missing.is_empty());
    }

    #[test]
    fn a_special_or_an_unknown_enhancement_is_left_alone() {
        let facts = Facts::shipped();
        let mut worn = worn(1);
        worn.pieces.weapon.as_mut().unwrap().proc_id = 2;
        worn.pieces.helm.as_mut().unwrap().pattern = 9999;
        let slots: Vec<_> = wanted(facts, &worn, 18).0.iter().map(|w| w.slot).collect();
        assert_eq!(slots, [Slot::Class, Slot::Cape]);
    }

    #[test]
    fn without_a_recommendation_the_type_on_the_piece_stays() {
        let facts = Facts::shipped();
        let mut worn = worn(1);
        worn.class_type = None;
        assert!(wanted(facts, &worn, 18).0.iter().all(|w| w.pattern == 2));
        // Nothing on it and nothing recommended: left alone.
        for piece in [&mut worn.pieces.weapon, &mut worn.pieces.class, &mut worn.pieces.helm, &mut worn.pieces.cape] {
            piece.as_mut().unwrap().pattern = 0;
        }
        assert!(wanted(facts, &worn, 18).0.is_empty());
    }

    #[test]
    fn an_unproven_shop_is_not_used() {
        let facts = Facts::shipped();
        let of = |shop| facts.types.iter().find(|t| t.shop == Some(shop)).unwrap().pattern;
        for (shop, pattern, level) in [(143, of(143), 18), (146, of(146), 18), (768, of(141), 50)] {
            let mut worn = worn(1);
            worn.class_type = Some(pattern);
            let (wants, missing) = wanted(facts, &worn, level);
            assert!(wants.is_empty(), "{shop}");
            assert_eq!(missing.len(), 1);
            assert!(missing[0].why.contains(&shop.to_string()), "{missing:?}");
        }
    }

    #[test]
    fn the_trainers_shops_serve_their_types() {
        let facts = Facts::shipped();
        for shop in [141, 142, 144, 145] {
            let of = facts.types.iter().find(|t| t.shop == Some(shop)).unwrap();
            let mut worn = worn(1);
            worn.class_type = Some(of.pattern);
            let (wants, missing) = wanted(facts, &worn, 18);
            assert!(missing.is_empty(), "{missing:?}");
            assert_eq!(wants.len(), 4, "{shop}");
            assert!(wants.iter().all(|w| (w.shop, w.pattern, &*w.map) == (shop, of.pattern, "trainers")));
        }
    }

    #[test]
    fn the_recorded_shop_gives_the_best_one_at_the_level() {
        let (items, worn) = (shop(), worn(1));
        assert_eq!(listing(bought(&worn, Slot::Weapon, &items, FREE, 9999)), (2972, 16, 760));
        assert_eq!(listing(bought(&worn, Slot::Class, &items, FREE, 9999)), (3055, 17, 810));
        assert_eq!(listing(bought(&worn, Slot::Helm, &items, FREE, 9999)), (2999, 15, 710));
        assert_eq!(listing(bought(&worn, Slot::Cape, &items, FREE, 9999)), (3029, 18, 860));
        let member = Player { member: true, ..FREE };
        assert_eq!(listing(bought(&worn, Slot::Weapon, &items, member, 9999)), (3780, 18, 1760));
    }

    #[test]
    fn what_is_never_bought() {
        let one = |change: fn(&mut ShopItem)| {
            let mut item = shop().into_iter().find(|i| i.item_id == 2972).unwrap();
            change(&mut item);
            [item]
        };
        let nothing = |items: &[ShopItem], level: i32| {
            matches!(bought(&worn(level), Slot::Weapon, items, FREE, 9999), Choice::Nothing(_))
        };
        assert!(!nothing(&one(|_| ()), 1));
        assert!(nothing(&one(|i| i.ac = true), 1), "ACs");
        assert!(nothing(&one(|i| i.member = true), 1), "member");
        assert!(nothing(&one(|i| i.level = 19), 1), "above the level");
        assert!(nothing(&one(|i| i.level = 12), 13), "a downgrade");
        assert!(nothing(&one(|i| i.level = 13), 13), "no gain");
        assert!(nothing(&one(|i| i.cost = -1), 1), "no price");
        assert!(nothing(&one(|i| i.pattern = 3), 1), "another type under the same name");
        assert!(nothing(&one(|i| i.pattern = 0), 1), "no type sent");
        assert!(nothing(&[], 1), "an empty shop");
    }

    #[test]
    fn the_shop_says_when_to_come_back() {
        let facts = Facts::shipped();
        let (wants, _) = wanted(facts, &worn(1), 18);
        let want = wants.iter().find(|w| w.slot == Slot::Weapon).unwrap();
        let one = shop().into_iter().find(|i| i.item_id == 2972).unwrap();
        let at = |level: i32, change: fn(&mut ShopItem)| {
            let mut item = ShopItem { level, ..one.clone() };
            change(&mut item);
            item
        };
        let next = |items: &[ShopItem]| next_level(facts, want, items, FREE);
        assert_eq!(next(&[at(16, |_| ()), at(28, |_| ()), at(24, |_| ())]), Some(24));
        assert_eq!(next(&[at(16, |_| ())]), None);
        assert_eq!(next(&[at(24, |i| i.member = true), at(24, |i| i.ac = true), at(24, |i| i.pattern = 3)]), None);
    }

    #[test]
    fn one_that_costs_too_much_waits_for_gold() {
        let (items, worn) = (shop(), worn(1));
        assert!(matches!(bought(&worn, Slot::Weapon, &items, FREE, 759), Choice::Short(760)));
        assert_eq!(listing(bought(&worn, Slot::Weapon, &items, FREE, 760)).2, 760);
    }
}
