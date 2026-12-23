//! Built-in class setups added after the first list, each written from its public AQW Wiki page
//! (`aqwwiki.wikidot.com/<page>`, read 20261222) in our own words and rules. Nothing here comes
//! from a guild guide, a community rule file or another client.
//!
//! How they are written:
//!
//! - Skill numbers are slots, as everywhere in Smart Combat: 0 is the auto attack, 1 to 4 the class
//!   skills (shown as Skill 2 to Skill 5).
//! - A guard may hold a skill back on health, mana, or while an effect IS up. It never waits for a
//!   named effect to appear, so a name the game spells differently costs a little damage and never
//!   a skill. Where a skill must wait for stacks, a counter of our own casts does it.
//! - One general setup per class. A class gets a second one only where the fight changes the answer.

use std::sync::OnceLock;

use super::suggest::Fight;
use crate::engine::smart_combat::{
    CompareOp::{Ge, Gt, Le, Lt},
    CounterAction, RotationMode, SmartClassProfile, SmartCondition as C, SmartGuard, SmartRule,
};

/// One built-in setup and where its facts come from.
#[derive(Clone, Debug)]
pub struct BuiltInSetup {
    pub profile: SmartClassProfile,
    /// The fights it is for; empty for all three.
    pub fights: &'static [Fight],
    /// What it does, in a few plain words.
    pub tip: &'static str,
    /// The public page: `https://aqwwiki.wikidot.com/<page>`.
    pub page: &'static str,
}

fn rule(skill_idx: usize, conditions: Vec<C>) -> SmartRule {
    SmartRule {
        skill_idx,
        conditions,
        ..Default::default()
    }
}

/// A rule whose cast adds one to `counter`.
fn counted(skill_idx: usize, counter: &str) -> SmartRule {
    SmartRule {
        counter_action: CounterAction::Increment {
            name: counter.into(),
            delta: 1,
        },
        ..rule(skill_idx, vec![])
    }
}

/// A rule that waits for `casts` counted casts, then starts the count again.
fn after(skill_idx: usize, counter: &str, casts: i32) -> SmartRule {
    SmartRule {
        counter_action: CounterAction::Set {
            name: counter.into(),
            value: 0,
        },
        ..rule(skill_idx, vec![C::counter(counter, Ge, casts)])
    }
}

/// Holds a skill back while every condition fits.
fn hold(skill_idx: usize, conditions: Vec<C>) -> SmartGuard {
    SmartGuard {
        skill_idx,
        match_any: false,
        conditions,
    }
}

fn setup(
    name: &str,
    page: &'static str,
    tip: &'static str,
    mode: RotationMode,
    rules: Vec<SmartRule>,
    guards: Vec<SmartGuard>,
) -> BuiltInSetup {
    BuiltInSetup {
        profile: SmartClassProfile {
            name: name.into(),
            mode,
            rules,
            guards,
            ..Default::default()
        },
        fights: &[],
        tip,
        page,
    }
}

/// The general setup of every class added after the first list. These also join the class list.
pub fn added() -> &'static [BuiltInSetup] {
    static ADDED: OnceLock<Vec<BuiltInSetup>> = OnceLock::new();
    ADDED.get_or_init(build_added)
}

/// Setups for one kind of fight. Offered as suggestions only.
pub fn fight_specific() -> &'static [BuiltInSetup] {
    static SPECIFIC: OnceLock<Vec<BuiltInSetup>> = OnceLock::new();
    SPECIFIC.get_or_init(build_fight_specific)
}

fn build_added() -> Vec<BuiltInSetup> {
    use RotationMode::{Priority, Rotating};
    vec![
        setup(
            "Warrior",
            "warrior-class",
            "take the guard stance, then empower your next attacks",
            Rotating,
            vec![rule(4, vec![]), rule(3, vec![C::self_aura("On Guard", Gt, 0)])],
            vec![],
        ),
        setup(
            "Mage",
            "mage",
            "freeze, then burn for double damage, then detonate",
            Rotating,
            vec![
                rule(1, vec![C::target_aura("Frozen Blood", Gt, 0)]),
                rule(3, vec![C::target_aura("Scorched", Gt, 0)]),
            ],
            vec![
                hold(2, vec![C::target_aura("Scorched", Gt, 0)]),
                hold(4, vec![C::hp(Ge, 70)]),
            ],
        ),
        setup(
            "Rogue",
            "rogue",
            "poison first, then strike while the poison runs",
            Rotating,
            vec![rule(4, vec![C::target_aura("Viper's Kiss", Gt, 0)])],
            vec![],
        ),
        setup(
            "Healer",
            "healer",
            "keep the mana skill up and heal under 75% health",
            Rotating,
            vec![
                rule(2, vec![C::hp(Lt, 50)]),
                rule(3, vec![C::target_aura("Energy Flow", Le, 0)]),
            ],
            vec![
                hold(2, vec![C::hp(Ge, 75)]),
                hold(3, vec![C::target_aura("Energy Flow", Gt, 0)]),
            ],
        ),
        setup(
            "Shaman",
            "shaman",
            "put Elemental Embrace up first, then build on it",
            Rotating,
            vec![
                rule(4, vec![C::target_aura("Elemental Embrace", Le, 0)]),
                rule(2, vec![C::target_aura("Scorched Spirit", Gt, 0)]),
            ],
            vec![hold(4, vec![C::target_aura("Elemental Embrace", Gt, 0)])],
        ),
        setup(
            "Evolved Shaman",
            "evolved-shaman-0-ac",
            "put Elemental Grasp up first and heal under 80% health",
            Rotating,
            vec![rule(4, vec![C::target_aura("Elemental Grasp", Le, 0)])],
            vec![
                hold(4, vec![C::target_aura("Elemental Grasp", Gt, 0)]),
                hold(3, vec![C::hp(Ge, 80)]),
            ],
        ),
        setup(
            "Legion Revenant",
            "legion-revenant-class",
            "keep the party boost up, then lead with the big hit",
            Rotating,
            vec![rule(3, vec![C::self_aura("Depravity", Le, 0)]), rule(4, vec![])],
            vec![hold(3, vec![C::self_aura("Depravity", Gt, 0)])],
        ),
        setup(
            "ArchMage",
            "archmage-class",
            "refill mana between spells and hold the sigil under 60% health",
            Rotating,
            vec![rule(2, vec![C::mp(Lt, 30)])],
            vec![
                hold(4, vec![C::hp(Lt, 60)]),
                hold(4, vec![C::self_aura("Arcane Sigil", Gt, 0)]),
            ],
        ),
        setup(
            "LightCaster",
            "lightcaster-class",
            "keep the boost up, and save it as a heal while it runs",
            Rotating,
            vec![rule(3, vec![C::self_aura("Illuminated", Le, 0)]), rule(4, vec![])],
            vec![hold(3, vec![C::self_aura("Illuminated", Gt, 0), C::hp(Gt, 60)])],
        ),
        setup(
            "Blaze Binder",
            "blaze-binder-merge",
            "lead with Dark Fire and use the fire shield under 80% health",
            Rotating,
            vec![rule(3, vec![C::hp(Lt, 60)]), rule(4, vec![])],
            vec![hold(3, vec![C::hp(Ge, 80)])],
        ),
        setup(
            "Glacial Berserker",
            "glacial-berserker-class-0-ac",
            "chill the target first, then use the heavy skills",
            Rotating,
            vec![rule(1, vec![C::self_aura("Curse of The Ancestors", Gt, 0)])],
            vec![],
        ),
        setup(
            "StoneCrusher",
            "stonecrusher-merge",
            "keep the party boost up and shield under 80% health",
            Rotating,
            vec![rule(2, vec![C::self_aura("Resonance", Le, 0)]), rule(4, vec![])],
            vec![hold(3, vec![C::hp(Ge, 80)])],
        ),
        setup(
            "Lord Of Order",
            "lord-of-order-0-ac",
            "keep the three party boosts up and weaken the target",
            Rotating,
            vec![
                rule(2, vec![C::hp(Lt, 60)]),
                rule(1, vec![C::self_aura("Empowerment", Le, 0)]),
                rule(3, vec![C::self_aura("Clarity", Le, 0)]),
            ],
            vec![hold(2, vec![C::self_aura("Resurgence", Gt, 0), C::hp(Ge, 60)])],
        ),
        setup(
            "ArchFiend",
            "archfiend-0-ac",
            "build marks, then boost and spend them together",
            Priority,
            vec![
                rule(3, vec![C::counter("mark", Ge, 4)]),
                after(4, "mark", 5),
                counted(1, "mark"),
                rule(2, vec![]),
                rule(0, vec![]),
            ],
            vec![],
        ),
        setup(
            "Necromancer",
            "necromancer-merge",
            "drain when hurt, and skip the skills that cost health under 50%",
            Rotating,
            vec![rule(2, vec![C::hp(Lt, 70)]), rule(4, vec![])],
            vec![
                hold(3, vec![C::mp(Gt, 70)]),
                hold(3, vec![C::hp(Lt, 50)]),
                hold(4, vec![C::hp(Lt, 50)]),
            ],
        ),
        setup(
            "Daimon",
            "daimon-non-legend",
            "open with Mind Blow and heal under 80% health",
            Rotating,
            vec![rule(1, vec![C::hp(Lt, 50)]), rule(4, vec![])],
            vec![hold(1, vec![C::hp(Ge, 80)])],
        ),
        setup(
            "Dragonslayer General",
            "dragonslayer-general-class-merge",
            "keep the shout up and rotate the rest",
            Rotating,
            vec![rule(2, vec![C::self_aura("Inspired", Le, 0)])],
            vec![hold(2, vec![C::self_aura("Inspired", Gt, 0)])],
        ),
        setup(
            "Verus DoomKnight",
            "verus-doomknight-class",
            "unleash at ten stacks of Doom, then rotate the rest",
            Rotating,
            vec![rule(4, vec![C::self_aura("Doom", Ge, 10)])],
            vec![],
        ),
        setup(
            "Cryomancer",
            "cryomancer-merge",
            "open with Flash Freeze, then shatter; heal under 80% health",
            Rotating,
            vec![
                rule(3, vec![C::hp(Lt, 60)]),
                rule(2, vec![C::self_aura("Polar Vortex", Gt, 0)]),
                rule(4, vec![]),
                rule(2, vec![C::target_aura("Frozen", Gt, 0)]),
            ],
            vec![hold(3, vec![C::hp(Ge, 80)])],
        ),
        setup(
            "Yami no Ronin",
            "yami-no-ronin-class",
            "veil the target, cut four times, then finish",
            Priority,
            vec![
                after(4, "cut", 4),
                rule(2, vec![C::target_aura("Yami", Le, 0)]),
                SmartRule {
                    conditions: vec![C::hp(Lt, 80)],
                    ..counted(3, "cut")
                },
                counted(1, "cut"),
                counted(3, "cut"),
                rule(0, vec![]),
            ],
            vec![],
        ),
        setup(
            "Abyssal Angel",
            "abyssal-angel-non-legend",
            "take flight to focus one target, and rest under 50% health",
            Rotating,
            vec![rule(3, vec![C::hp(Lt, 35)]), rule(1, vec![])],
            vec![hold(3, vec![C::hp(Ge, 50)])],
        ),
        setup(
            "Eternal Inversionist",
            "eternal-inversionist-class-0-ac",
            "lead with the big hit, then keep the target weak",
            Rotating,
            vec![rule(4, vec![])],
            vec![],
        ),
        setup(
            "Dragon Shinobi",
            "dragon-shinobi-class-merge",
            "heal under 60% health and meditate only when mana is low",
            Rotating,
            vec![rule(2, vec![C::hp(Lt, 45)]), rule(4, vec![])],
            vec![hold(2, vec![C::hp(Ge, 60)]), hold(3, vec![C::mp(Gt, 25)])],
        ),
        setup(
            "Blood Titan",
            "blood-titan-non-legend",
            "spend health on skills only while you have it to spare",
            Rotating,
            vec![],
            vec![
                hold(1, vec![C::hp(Lt, 45)]),
                hold(2, vec![C::hp(Lt, 45)]),
                hold(3, vec![C::hp(Lt, 35)]),
                hold(4, vec![C::hp(Lt, 60)]),
            ],
        ),
        setup(
            "Elemental Dracomancer",
            "elemental-dracomancer-0-ac",
            "take flight first, and use the scales when hurt or low on mana",
            Rotating,
            vec![rule(4, vec![])],
            vec![hold(3, vec![C::hp(Gt, 60), C::mp(Gt, 50)])],
        ),
        setup(
            "Paladin",
            "paladin-class",
            "blind the target and heal under 70% health",
            Rotating,
            vec![rule(2, vec![C::hp(Lt, 50)]), rule(4, vec![])],
            vec![hold(2, vec![C::hp(Ge, 70)])],
        ),
        setup(
            "Ninja",
            "ninja-class",
            "vanish, then save the strike from the shadows for your blade",
            Rotating,
            vec![rule(4, vec![])],
            vec![hold(3, vec![C::self_aura("Vanish", Gt, 0)])],
        ),
        setup(
            "ShadowScythe General",
            "shadowscythe-general-class-merge",
            "build shadows for four casts, then spend them",
            Priority,
            vec![
                rule(3, vec![C::hp(Lt, 60)]),
                after(4, "shadow", 4),
                counted(1, "shadow"),
                counted(2, "shadow"),
                counted(0, "shadow"),
            ],
            vec![],
        ),
    ]
}

fn build_fight_specific() -> Vec<BuiltInSetup> {
    use RotationMode::{Priority, Rotating};
    vec![
        BuiltInSetup {
            fights: &[Fight::Farm],
            ..setup(
                "Mage",
                "mage",
                "lead with Explosion, the skill that hits a group",
                Rotating,
                vec![rule(3, vec![])],
                vec![hold(4, vec![C::hp(Ge, 70)])],
            )
        },
        BuiltInSetup {
            fights: &[Fight::Farm],
            ..setup(
                "Abyssal Angel",
                "abyssal-angel-non-legend",
                "stay on the ground so every attack hits the group",
                Priority,
                vec![
                    rule(3, vec![C::hp(Lt, 35)]),
                    rule(2, vec![]),
                    rule(4, vec![]),
                    rule(0, vec![]),
                ],
                vec![],
            )
        },
        BuiltInSetup {
            fights: &[Fight::Boss],
            ..setup(
                "Healer",
                "healer",
                "weaken the boss and heal under 90% health",
                Rotating,
                vec![
                    rule(2, vec![C::hp(Lt, 70)]),
                    rule(3, vec![C::target_aura("Inhibition", Le, 0)]),
                ],
                vec![hold(2, vec![C::hp(Ge, 90)])],
            )
        },
        BuiltInSetup {
            fights: &[Fight::Boss],
            ..setup(
                "Paladin",
                "paladin-class",
                "keep the boss blinded and heal under 85% health",
                Rotating,
                vec![rule(2, vec![C::hp(Lt, 65)]), rule(4, vec![])],
                vec![hold(2, vec![C::hp(Ge, 85)])],
            )
        },
    ]
}
