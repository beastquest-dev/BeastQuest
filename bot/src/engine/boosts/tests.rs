use super::*;
use crate::state::parse_simple_item;
use serde_json::json;

fn gear(id: i32, name: &str, category: &str, meta: &str) -> SimpleItem {
    parse_simple_item(
        &json!({"ItemID":id,"sName":name,"sType":category,"sMeta":meta,
        "metaValues":{"gold":1,"dmgAll":9}}),
    )
    .unwrap()
}

fn wardrobe(inventory: &[SimpleItem]) -> Wardrobe<'_> {
    Wardrobe {
        inventory,
        bank: &[],
        house: &[],
        level: 50,
        member: false,
    }
}

#[test]
fn only_game_meta_scores_each_goal() {
    let items = [gear(
        1,
        "Blade",
        "Sword",
        "dmgAll:1.35,exp:1.25,rep:1.25,cp:1.25,gold:1.25,AutoAdd",
    )];
    for (goal, expected) in [
        (Goal::AllDamage, 35.),
        (Goal::Experience, 25.),
        (Goal::Reputation, 25.),
        (Goal::ClassPoints, 25.),
        (Goal::Gold, 25.),
    ] {
        let result = wardrobe(&items).suggest(goal);
        assert!((result.slots[0].best.percent - expected).abs() < 1e-8);
    }
    assert_eq!(
        parse(" \n AllDmg : 1.5, dmgAll:1.25", Goal::AllDamage).percent,
        50.
    );
    assert_eq!(parse("Xp: 1.125", Goal::Experience).percent, 12.5);
    for race in [
        "Undead",
        "Chaos",
        "Elemental",
        "Dragonkin",
        "Human",
        "Drakath",
        "ORC",
    ] {
        let meta = "Undead:1.30,Chaos:1.30,Elemental:1.30,Dragonkin:1.30,Human:1.30,AutoAdd,\n Drakath:1.30, Orc : 1.30";
        assert!((parse(meta, Goal::Race(race)).percent - 30.).abs() < 1e-8);
    }
}

#[test]
fn ignores_noise_and_reports_ambiguous_tags_without_scoring_them() {
    let meta = "33,Boost,NoSell,NoUndo,Warrior,anim:ef_sb,chance:.3,OffsetX:5,Goldfish:1.4,Gold:NaN,gold:inf,gold:1000,gold:1,gold:-2,allDmg:1:5,Humanity:1.5, Dmg: 1.05,All:";
    for goal in [
        Goal::Gold,
        Goal::Race("Gold"),
        Goal::AllDamage,
        Goal::Race("Human"),
        Goal::Race("OffsetX"),
        Goal::Race("All"),
    ] {
        assert_eq!(
            parse(meta, goal),
            Boost {
                percent: 0.,
                unclear: true
            }
        );
    }
}

#[test]
fn wearable_only_ranked_per_slot_with_stable_ties_and_locations() {
    let item = |id, name| gear(id, name, "Sword", "Undead:1.75,gold:1.25");
    let mut bag = vec![
        item(1, "Alpha"),
        item(2, "Zephyr"),
        item(3, "Birch"),
        gear(4, "Tonic", "Item", "Gold:2"),
        gear(5, "Crown", "Helm", "Gold:1.5"),
        gear(6, "High", "Cape", "Gold:2"),
        gear(7, "Enhanced", "Cape", "Gold:2"),
        gear(8, "Premium", "Cape", "Gold:2"),
        gear(9, "Gone", "Pet", "Gold:2"),
    ];
    bag[1].equipped = true;
    bag[5].level = 51;
    bag[6].enh_level = 51;
    bag[7].member = true;
    bag[8].qty = 0;
    let bank = [item(10, "Aardvark"), gear(11, "Hat", "Helm", "Gold:1.75")];
    let house = [gear(12, "Hood", "Helm", "Gold:1.8")];
    for _ in 0..2 {
        let owned = Wardrobe {
            bank: &bank,
            house: &house,
            ..wardrobe(&bag)
        };
        let result = owned.suggest(Goal::Gold);
        assert_eq!(result.slots.len(), 2);
        let helm = &result.slots[0];
        assert_eq!(
            (helm.slot, helm.best.gear.location, helm.best.percent),
            ("helm", Location::House, 80.)
        );
        let alt = helm.runner_up.unwrap();
        assert_eq!((alt.gear.location, alt.percent), (Location::Bank, 75.));
        let sword = &result.slots[1];
        assert_eq!(sword.best.gear.item.name, "Zephyr");
        assert_eq!(sword.runner_up.unwrap().gear.item.name, "Alpha");
        let member = Wardrobe {
            member: true,
            ..owned
        };
        assert_eq!(
            member.suggest(Goal::Gold).slots[0].best.gear.item.name,
            "Premium"
        );
        bag.reverse();
    }
}

#[test]
fn pair_keeps_separate_values_and_requires_two_slots() {
    let bag = [
        gear(1, "Blade", "Sword", "dmgAll:1.51"),
        gear(2, "Rod", "Staff", "Orc:1.9"),
        gear(3, "Cape", "Cape", "Orc:1.75"),
        gear(4, "Hat", "Helm", "Orc:1.3"),
    ];
    assert!(wardrobe(&bag[..2]).all_and_race("Orc").is_none());
    let [all, race] = wardrobe(&bag).all_and_race("Orc").unwrap();
    assert_eq!((all.slot, race.slot), ("weapon", "cape"));
    assert!((all.best.percent - 51.).abs() < 1e-8);
    assert_eq!(race.best.percent, 75.);
}
