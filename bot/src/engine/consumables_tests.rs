//! Tests for the consumables engine and the verified-use registry. A fake game world answers
//! the engine's reads, a recorder keeps every send, and the clock is injected: no network,
//! no sleeping, no game.

use super::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

// ---- fakes ---------------------------------------------------------------------------------

const UID: i32 = 77;
/// A made-up game function name for test registries; not a claim about the game.
const FAKE_FN: &str = "world.testUseItem";
const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[derive(Clone, Debug)]
struct World {
    logged_in: bool,
    alive: bool,
    loading: bool,
    combat: bool,
    hp_pct: Option<f64>,
    target_max_hp: Option<i64>,
    auras: Vec<AuraSnap>,
    bag: BTreeMap<i32, BagItem>,
    bag_unreadable: bool,
    slot: SlotRead,
    slot_ready: bool,
    equip_locked: bool,
    /// The game's 5-second potion lockdown.
    lockdown: bool,
    reserved: bool,
}

impl Default for World {
    fn default() -> Self {
        Self {
            logged_in: true,
            alive: true,
            loading: false,
            combat: true,
            hp_pct: Some(100.0),
            target_max_hp: None,
            auras: Vec::new(),
            bag: BTreeMap::new(),
            bag_unreadable: false,
            slot: SlotRead::Empty,
            slot_ready: true,
            equip_locked: false,
            lockdown: false,
            reserved: false,
        }
    }
}

impl ConsumableView for World {
    fn logged_in(&self) -> bool {
        self.logged_in
    }
    fn alive(&self) -> bool {
        self.alive
    }
    fn map_loading(&self) -> bool {
        self.loading
    }
    fn in_combat(&self) -> bool {
        self.combat
    }
    fn hp_pct(&self) -> Option<f64> {
        self.hp_pct
    }
    fn target_max_hp(&self) -> Option<i64> {
        self.target_max_hp
    }
    fn self_auras(&self) -> Vec<AuraSnap> {
        self.auras.clone()
    }
    fn bag_item(&self, item_id: i32) -> BagRead {
        if self.bag_unreadable {
            return BagRead::Unreadable;
        }
        self.bag.get(&item_id).cloned().map_or(BagRead::NotHeld, BagRead::Held)
    }
    fn potion_slot(&self) -> SlotRead {
        self.slot
    }
    fn potion_slot_ready(&self) -> bool {
        self.slot_ready && !self.lockdown && self.slot != SlotRead::Empty
    }
    fn potion_lockdown(&self) -> bool {
        self.lockdown
    }
    fn equip_locked(&self) -> bool {
        self.equip_locked
    }
    fn room_id(&self) -> Option<i64> {
        Some(4242)
    }
    fn potion_slot_reserved(&self) -> bool {
        self.reserved
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Act {
    Equip(i32),
    UseSlot,
    GameCall(String, i32),
    BagUse(String, Vec<String>),
}

#[derive(Default)]
struct Recorder {
    calls: Vec<Act>,
}

impl ConsumableSends for Recorder {
    fn equip_potion(&mut self, item: &BagItem) -> bool {
        self.calls.push(Act::Equip(item.item_id));
        true
    }
    fn use_potion_slot(&mut self) -> bool {
        self.calls.push(Act::UseSlot);
        true
    }
    fn game_call(&mut self, function: &str, item: &BagItem) -> bool {
        self.calls.push(Act::GameCall(function.to_string(), item.item_id));
        true
    }
    fn bag_use(&mut self, command: &str, fields: &[String]) -> bool {
        self.calls.push(Act::BagUse(command.to_string(), fields.to_vec()));
        true
    }
}

/// How the fake server answers.
#[derive(Clone, Debug)]
struct Server {
    /// A use lowers the count and shows the item's aura (when it has one).
    responds: bool,
    equips_land: bool,
    /// The aura the game shows for an item, and its length in seconds.
    aura_of: BTreeMap<i32, (String, f64)>,
}

impl Default for Server {
    fn default() -> Self {
        Self { responds: true, equips_land: true, aura_of: BTreeMap::new() }
    }
}

/// One timed send: (ms, item it acted on, call).
type Logged = (u64, i32, Act);

struct Sim {
    engine: ConsumableEngine,
    world: World,
    server: Server,
    sends: Recorder,
    entries: Vec<ConsumableEntry>,
    registry: Registry,
    build: Option<String>,
    reverified: Vec<(String, String)>,
    answering: Vec<String>,
    on: bool,
    now_ms: u64,
    log: Vec<Logged>,
    events: Vec<ConsumableEvent>,
    ticks_with_two_sends: u32,
}

const UNIX0: f64 = 1_800_000_000_000.0;

impl Sim {
    fn new(entries: Vec<ConsumableEntry>) -> Self {
        Self {
            engine: ConsumableEngine::new(LearnedAuras::default(), SeedAuras::shipped()),
            world: World::default(),
            server: Server::default(),
            sends: Recorder::default(),
            entries,
            registry: Registry::shipped(),
            build: Some("B1".into()),
            reverified: Vec::new(),
            answering: Vec::new(),
            on: true,
            now_ms: 0,
            log: Vec::new(),
            events: Vec::new(),
            ticks_with_two_sends: 0,
        }
    }

    fn unix(&self) -> f64 {
        UNIX0 + self.now_ms as f64
    }

    fn hold(&mut self, item: BagItem) {
        self.world.bag.insert(item.item_id, item);
    }

    fn tick(&mut self) -> TickReport {
        let unix = self.unix();
        self.world.auras.retain(|a| a.dur <= 0.0 || unix < a.ts + a.dur * 1000.0);
        let before = self.sends.calls.len();
        let input = TickInput {
            now: Now { ms: self.now_ms, unix_ms: unix },
            on: self.on,
            entries: &self.entries,
            registry: &self.registry,
            build: BuildFacts { build: self.build.as_deref(), reverified: &self.reverified, answering: &self.answering },
        };
        let report = self.engine.tick(&input, &self.world, &mut self.sends);
        let new: Vec<Act> = self.sends.calls[before..].to_vec();
        if new.len() > 1 {
            self.ticks_with_two_sends += 1;
        }
        for call in new {
            let item = match &call {
                Act::Equip(id) | Act::GameCall(_, id) => *id,
                Act::UseSlot => match self.world.slot {
                    SlotRead::Holds(id) => id,
                    _ => 0,
                },
                Act::BagUse(_, fields) => fields
                    .iter()
                    .filter_map(|f| f.parse::<i32>().ok())
                    .find(|id| self.world.bag.contains_key(id))
                    .unwrap_or(0),
            };
            match &call {
                Act::Equip(id) if self.server.equips_land => self.world.slot = SlotRead::Holds(*id),
                Act::UseSlot | Act::GameCall(..) | Act::BagUse(..) if self.server.responds => self.server_uses(item),
                _ => {}
            }
            self.log.push((self.now_ms, item, call));
        }
        self.events.extend(report.events.iter().cloned());
        report
    }

    fn server_uses(&mut self, item: i32) {
        if let Some(b) = self.world.bag.get_mut(&item)
            && let Some(q) = b.qty.as_mut()
        {
            *q -= 1;
        }
        if let Some((name, dur)) = self.server.aura_of.get(&item).cloned() {
            let ts = self.unix();
            self.world.auras.retain(|a| !a.name.eq_ignore_ascii_case(&name));
            self.world.auras.push(AuraSnap { name, value: 1.0, stacks: 1, dur, ts });
        }
    }

    /// Ticks every `step` ms for `ms` ms (the first tick now).
    fn run(&mut self, ms: u64, step: u64) {
        let end = self.now_ms + ms;
        while self.now_ms < end {
            self.tick();
            self.now_ms += step;
        }
    }

    fn run_ticks(&mut self, ms: u64) {
        self.run(ms, TICK_MS);
    }

    fn uses(&self) -> Vec<&Logged> {
        self.log.iter().filter(|(_, _, c)| !matches!(c, Act::Equip(_))).collect()
    }

    fn equips(&self) -> Vec<&Logged> {
        self.log.iter().filter(|(_, _, c)| matches!(c, Act::Equip(_))).collect()
    }

    fn status(&self, e: &ConsumableEntry) -> EntryStatus {
        let input = TickInput {
            now: Now { ms: self.now_ms, unix_ms: self.unix() },
            on: self.on,
            entries: &self.entries,
            registry: &self.registry,
            build: BuildFacts { build: self.build.as_deref(), reverified: &self.reverified, answering: &self.answering },
        };
        self.engine.status(e, &input, &self.world)
    }
}

fn item(id: i32, name: &str, qty: i32) -> BagItem {
    BagItem {
        item_id: id,
        char_item_id: id + 900_000,
        name: name.into(),
        qty: Some(qty),
        category: "Item".into(),
        temp: false,
        link: String::new(),
    }
}

fn entry(kind: ConsumableKind, id: i32, name: &str) -> ConsumableEntry {
    ConsumableEntry::new(kind, id, name)
}

fn aura(name: &str, dur: f64, ts: f64) -> AuraSnap {
    AuraSnap { name: name.into(), value: 1.0, stacks: 1, dur, ts }
}

fn verified_registry(build: &str) -> Registry {
    let text = json!({
        "format": "beastquest-verified-actions",
        "version": 1,
        "kinds": {
            "tonic": {"path": "game_call", "function": FAKE_FN, "observed_build": build, "fixture_sha256": SHA},
            "elixir": {"path": "game_call", "function": FAKE_FN, "observed_build": build, "fixture_sha256": SHA}
        }
    })
    .to_string();
    let reg = Registry::parse(&text).unwrap();
    assert!(reg.problems.is_empty(), "{:?}", reg.problems);
    reg
}

/// Applies `ct` aura messages for the player (`tInf` "p:<uid>") to the fake's self auras, in
/// the shape the packet reader in `game/state.rs` reads for monsters (`aura+` with
/// `auras: [{nam, dur}]`, `aura-` with `aura: {nam}`). The shape for the player's own auras
/// is unconfirmed against the live game (requested-features design, section 14).
fn replay_ct(world: &mut World, msg: &serde_json::Value, unix_ms: f64) {
    let me = format!("p:{UID}");
    for act in msg["a"].as_array().into_iter().flatten() {
        if act["tInf"].as_str() != Some(me.as_str()) {
            continue;
        }
        match act["cmd"].as_str().unwrap_or("") {
            "aura+" | "aura++" => {
                for a in act["auras"].as_array().into_iter().flatten() {
                    let name = a["nam"].as_str().unwrap_or("").to_string();
                    world.auras.retain(|x| !x.name.eq_ignore_ascii_case(&name));
                    world.auras.push(AuraSnap { name, value: 1.0, stacks: 1, dur: a["dur"].as_f64().unwrap_or(-1.0), ts: unix_ms });
                }
            }
            "aura-" | "aura--" => {
                let name = act["aura"]["nam"].as_str().unwrap_or("");
                world.auras.retain(|x| !x.name.eq_ignore_ascii_case(name));
            }
            _ => {}
        }
    }
}

fn aura_plus(name: &str, dur: f64) -> serde_json::Value {
    json!({"cmd": "ct", "a": [{"cmd": "aura+", "tInf": format!("p:{UID}"), "auras": [{"nam": name, "dur": dur}]}]})
}

fn aura_minus(name: &str) -> serde_json::Value {
    json!({"cmd": "ct", "a": [{"cmd": "aura-", "tInf": format!("p:{UID}"), "aura": {"nam": name}}]})
}

// ---- PO3: tonics and elixirs never go out unverified ---------------------------------------

#[test]
fn tonic_elixir_unverified_sends_nothing() {
    let tonic = entry(ConsumableKind::Tonic, 5001, "Fate Tonic");
    let elixir = entry(ConsumableKind::Elixir, 5002, "Potent Battle Elixir");
    // Labelled potion and scroll, but the name or the game's sLink says tonic or elixir.
    let named = entry(ConsumableKind::Potion, 5003, "Sage Tonic");
    let mut linked = entry(ConsumableKind::Scroll, 5004, "Blue Bottle");
    linked.when = When::Always;
    let mut keep = entry(ConsumableKind::Scroll, 5005, "Calm Elixir Scroll");
    keep.keep_in_slot = true;
    let mut sim = Sim::new(vec![keep, tonic.clone(), elixir.clone(), named.clone(), linked.clone()]);
    sim.hold(item(5001, "Fate Tonic", 20));
    sim.hold(item(5002, "Potent Battle Elixir", 20));
    sim.hold(item(5003, "Sage Tonic", 20));
    let mut blue = item(5004, "Blue Bottle", 20);
    blue.link = "elixir".into();
    sim.hold(blue);
    sim.hold(item(5005, "Calm Elixir Scroll", 20));
    sim.run_ticks(120_000);
    assert!(sim.sends.calls.is_empty(), "sent {:?}", sim.sends.calls);
    for e in [&tonic, &elixir, &named, &linked] {
        assert_eq!(sim.status(e), EntryStatus::NotConfirmed("not confirmed for this game version".into()), "{}", e.name);
    }
    assert!(sim.registry.path_for("tonic", &BuildFacts { build: Some("B1"), ..BuildFacts::default() }).is_err());
}

#[test]
fn potion_scroll_need_no_registry() {
    // Potions and scrolls go through the game's own equipPotion and potion slot: they work with
    // every registry kind unverified, with an empty registry, and with the game build unknown.
    for (registry, build) in [(Registry::shipped(), Some("B1")), (Registry::default(), Some("B1")), (Registry::shipped(), None)] {
        let potion = entry(ConsumableKind::Potion, 21001, "Felicitous Philtre");
        let mut scroll = entry(ConsumableKind::Scroll, 21002, "Scroll of Quiet");
        scroll.when = When::Always;
        let mut sim = Sim::new(vec![potion.clone(), scroll.clone()]);
        sim.registry = registry;
        sim.build = build.map(str::to_string);
        sim.hold(item(21001, "Felicitous Philtre", 9));
        sim.hold(item(21002, "Scroll of Quiet", 9));
        for e in [&potion, &scroll] {
            assert_eq!(sim.status(e), EntryStatus::Ready, "{} {build:?}", e.name);
        }
        sim.run_ticks(15_000);
        let used: BTreeSet<i32> = sim.uses().iter().map(|(_, id, _)| *id).collect();
        assert_eq!(used, BTreeSet::from([21001, 21002]), "{build:?}: {:?}", sim.log);
        assert!(sim.log.iter().all(|(_, _, c)| matches!(c, Act::Equip(_) | Act::UseSlot)), "only the game's own functions");
    }
}

#[test]
fn verified_kind_only_on_its_build() {
    let tonic = entry(ConsumableKind::Tonic, 5101, "Fate Tonic");
    let make = |build: Option<&str>| {
        let mut sim = Sim::new(vec![tonic.clone()]);
        sim.registry = verified_registry("B1");
        sim.build = build.map(str::to_string);
        sim.hold(item(5101, "Fate Tonic", 20));
        sim.server.aura_of.insert(5101, ("Fate".into(), 900.0));
        sim.run_ticks(20_000);
        sim
    };
    assert!(make(None).sends.calls.is_empty(), "unknown build");
    assert!(make(Some("B2")).sends.calls.is_empty(), "another build");
    let on = make(Some("B1"));
    assert_eq!(on.sends.calls, vec![Act::GameCall(FAKE_FN.into(), 5101)]);
    // A game_call on a new build goes on once its function answers there.
    let mut sim = Sim::new(vec![tonic.clone()]);
    sim.registry = verified_registry("B1");
    sim.build = Some("B2".into());
    sim.answering = vec![FAKE_FN.into()];
    sim.hold(item(5101, "Fate Tonic", 20));
    sim.run_ticks(5_000);
    assert_eq!(sim.uses().len(), 1);
}

#[test]
fn mislabelled_tonic_never_goes_through_the_slot() {
    let named = entry(ConsumableKind::Potion, 5201, "Sage Tonic");
    let mut sim = Sim::new(vec![named]);
    sim.registry = verified_registry("B1");
    sim.hold(item(5201, "Sage Tonic", 20));
    sim.server.aura_of.insert(5201, ("Sage".into(), 900.0));
    sim.run_ticks(10_000);
    assert_eq!(sim.sends.calls, vec![Act::GameCall(FAKE_FN.into(), 5201)], "a tonic is never equipped or used from the slot");
}

#[test]
fn bridge_refuses_gated_equips_until_verified() {
    let shipped = Registry::shipped();
    let b1 = BuildFacts { build: Some("B1"), ..BuildFacts::default() };
    let none: Vec<ConsumableEntry> = Vec::new();
    assert!(bridge_check_equip(1, "Fate Tonic", "", &none, &shipped, &b1).is_err());
    assert!(bridge_check_equip(2, "potent battle ELIXIR", "", &none, &shipped, &b1).is_err());
    assert!(bridge_check_equip(3, "Blue Bottle", "tonic", &none, &shipped, &b1).is_err(), "sLink says tonic");
    assert!(bridge_check_equip(4, "Felicitous Philtre", "potion", &none, &shipped, &b1).is_ok());
    let tagged = vec![entry(ConsumableKind::Tonic, 5, "Odd Name")];
    assert!(bridge_check_equip(5, "Odd Name", "", &tagged, &shipped, &b1).is_err(), "entry says tonic");
    let mislabelled = vec![entry(ConsumableKind::Potion, 6, "Sage Tonic")];
    assert!(bridge_check_equip(6, "Sage Tonic", "", &mislabelled, &shipped, &b1).is_err(), "the name rule only makes it stricter");
    let verified = verified_registry("B1");
    assert!(bridge_check_equip(1, "Fate Tonic", "", &none, &verified, &b1).is_ok());
    let b2 = BuildFacts { build: Some("B2"), ..BuildFacts::default() };
    assert!(bridge_check_equip(1, "Fate Tonic", "", &none, &verified, &b2).is_err());
}

// ---- PO2: exact ItemID; quest, temporary and ServerUse items refused -----------------------

#[test]
fn exact_itemid_only() {
    let philtre = entry(ConsumableKind::Potion, 6001, "Felicitous Philtre");
    let mut sim = Sim::new(vec![philtre.clone()]);
    sim.hold(item(6002, "Unstable Felicitous Philtre", 9));
    sim.hold(item(6003, "Felicitous Philtre Plus", 9));
    sim.run_ticks(30_000);
    assert!(sim.sends.calls.is_empty(), "a near name is never used: {:?}", sim.sends.calls);
    assert_eq!(sim.status(&philtre), EntryStatus::WaitingForItem);
    // The ItemID is the identity, whatever the name says.
    sim.hold(item(6001, "Renamed Bottle", 9));
    sim.run_ticks(5_000);
    assert!(sim.log.iter().all(|(_, id, _)| *id == 6001));
    assert!(!sim.log.is_empty());

    // An unbound entry never acts, even with an exact-name item in the bag.
    let unbound = entry(ConsumableKind::Potion, 0, "Felicitous Philtre");
    let mut sim = Sim::new(vec![unbound.clone()]);
    sim.hold(item(6001, "Felicitous Philtre", 9));
    sim.run_ticks(10_000);
    assert!(sim.sends.calls.is_empty());
    assert_eq!(sim.status(&unbound), EntryStatus::WaitingForItem);
}

#[test]
fn binding_is_by_full_name_only() {
    let unstable = item(6101, "Unstable Fate Tonic", 3);
    assert_eq!(bind_exact_name("Fate Tonic", std::slice::from_ref(&unstable)), None);
    let exact = item(6100, "fate tonic", 3);
    assert_eq!(bind_exact_name("Fate Tonic", &[unstable, exact.clone()]), Some(6100));
    assert_eq!(bind_exact_name("Fate", std::slice::from_ref(&exact)), None);
    let twin = item(6102, "Fate Tonic", 1);
    assert_eq!(bind_exact_name("Fate Tonic", &[exact.clone(), twin]), None, "two ItemIDs: the owner picks");
    let mut quest = item(6103, "Fate Tonic", 1);
    quest.category = "Quest Item".into();
    assert_eq!(bind_exact_name("Fate Tonic", &[quest]), None);
    assert_eq!(bind_exact_name("  ", &[exact]), None);
}

#[test]
fn quest_temp_serveruse_refused() {
    let cases: Vec<(&str, BagItem)> = vec![
        ("quest item", BagItem { category: "Quest Item".into(), ..item(7001, "Moon Potion", 9) }),
        ("temporary", BagItem { temp: true, ..item(7002, "Moon Potion", 9) }),
        ("ServerUse", BagItem { category: "ServerUse".into(), ..item(7003, "Moon Potion", 9) }),
        ("Server Use", BagItem { category: "Server Use".into(), ..item(7004, "Moon Potion", 9) }),
        ("no category", BagItem { category: String::new(), ..item(7005, "Moon Potion", 9) }),
        ("a sword", BagItem { category: "Sword".into(), ..item(7006, "Moon Potion", 9) }),
    ];
    for (what, it) in cases {
        let e = entry(ConsumableKind::Potion, it.item_id, "Moon Potion");
        let mut sim = Sim::new(vec![e.clone()]);
        assert!(refusal(&it).is_some(), "{what}");
        sim.hold(it);
        sim.run_ticks(20_000);
        assert!(sim.sends.calls.is_empty(), "{what}: {:?}", sim.sends.calls);
        assert!(matches!(sim.status(&e), EntryStatus::Refused(_)), "{what}");
    }
    // A quest item named like an elixir stays refused even with elixirs verified.
    let e = entry(ConsumableKind::Elixir, 7010, "Arcane Elixir");
    let mut sim = Sim::new(vec![e]);
    sim.registry = verified_registry("B1");
    sim.hold(BagItem { category: "Quest Item".into(), ..item(7010, "Arcane Elixir", 9) });
    sim.run_ticks(20_000);
    assert!(sim.sends.calls.is_empty());
    // The same bottle as a plain bag item is used.
    let e = entry(ConsumableKind::Potion, 7011, "Moon Potion");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(7011, "Moon Potion", 9));
    sim.run_ticks(5_000);
    assert!(!sim.sends.calls.is_empty());
}

// ---- PO4: refresh window, from replayed aura messages --------------------------------------

#[test]
fn aura_refresh_window() {
    // Felicitous Philtre's aura comes from the seed table.
    let e = entry(ConsumableKind::Potion, 8001, "Felicitous Philtre");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(8001, "Felicitous Philtre", 50));
    sim.world.slot = SlotRead::Holds(8001);
    sim.server.aura_of.insert(8001, ("Felicitous Philtre".into(), 60.0));
    let unix = sim.unix();
    replay_ct(&mut sim.world, &aura_plus("Felicitous Philtre", 60.0), unix);
    sim.run_ticks(180_000);
    let uses = sim.uses();
    assert!(uses.len() >= 2, "it refreshed: {uses:?}");
    for (at, _, _) in &uses {
        // The aura started at 0 and at each earlier use; it lasts 60 s.
        let started = sim.uses().iter().map(|(t, _, _)| *t).filter(|t| t < at).max().unwrap_or(0);
        let left = 60.0 - (*at - started) as f64 / 1000.0;
        assert!(left <= 5.0, "used at {at} ms with {left} s left");
        assert!(left > 5.0 - 2.0, "used late at {at} ms with {left} s left");
    }

    // Gone: used within 2 s.
    let e = entry(ConsumableKind::Potion, 8002, "Felicitous Philtre");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(8002, "Felicitous Philtre", 50));
    sim.world.slot = SlotRead::Holds(8002);
    let unix = sim.unix();
    replay_ct(&mut sim.world, &aura_plus("Felicitous Philtre", 3600.0), unix);
    sim.run_ticks(20_000);
    assert!(sim.uses().is_empty(), "an aura with an hour left is not refreshed");
    let dropped_at = sim.now_ms;
    let unix = sim.unix();
    replay_ct(&mut sim.world, &aura_minus("Felicitous Philtre"), unix);
    sim.run_ticks(10_000);
    let first = sim.uses().first().map(|(t, _, _)| *t).expect("used after the aura dropped");
    assert!(first >= dropped_at && first - dropped_at <= 2_000, "used {} ms after the drop", first - dropped_at);
}

#[test]
fn an_aura_of_unknown_length_counts_as_on() {
    let e = entry(ConsumableKind::Potion, 8101, "Felicitous Philtre");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(8101, "Felicitous Philtre", 50));
    sim.world.slot = SlotRead::Holds(8101);
    sim.world.auras.push(aura("felicitous philtre", 0.0, 0.0));
    sim.run_ticks(60_000);
    assert!(sim.uses().is_empty());
}

// ---- PO5: where an item's aura comes from --------------------------------------------------

#[test]
fn seed_pairs_all_cited() {
    let seed = SeedAuras::shipped();
    assert!(!seed.pairs().is_empty());
    for p in seed.pairs() {
        let src = p.source.as_str();
        if let Some(rest) = src.strip_prefix("script: ") {
            let (_, file_line) = rest.split_once(' ').expect("repository then file");
            let (file, line) = file_line.rsplit_once(':').expect("file:line");
            assert!(file.ends_with(".cs") && line.parse::<u32>().is_ok_and(|n| n > 0), "{src}");
        } else {
            assert!(src.starts_with("observed: ") && src.len() > 12, "{src}");
        }
        assert_eq!(p.item, p.item.trim());
        assert_eq!(p.aura, p.aura.trim());
    }
    let missing = json!({"format": "beastquest-consumable-auras-seed", "version": 1,
        "pairs": [{"item": "Some Potion", "aura": "Some", "source": ""}]});
    assert!(SeedAuras::parse(&missing.to_string()).is_err());
    let vague = json!({"format": "beastquest-consumable-auras-seed", "version": 1,
        "pairs": [{"item": "Some Potion", "aura": "Some", "source": "guessed"}]});
    assert!(SeedAuras::parse(&vague.to_string()).is_err());
}

#[test]
fn seed_matches_the_full_name_only() {
    let seed = SeedAuras::shipped();
    assert_eq!(seed.aura_for(0, "Fate Tonic"), Some("Fate"));
    assert_eq!(seed.aura_for(11, "  fate tonic "), Some("Fate"));
    assert_eq!(seed.aura_for(0, "Unstable Fate Tonic"), None);
    assert_eq!(seed.aura_for(0, "Fate"), None);
    assert_eq!(seed.aura_for(0, "Fate Tonic Plus"), None);
    assert_eq!(seed.aura_for(0, ""), None);
}

#[test]
fn unknown_item_logs_timer() {
    let e = entry(ConsumableKind::Potion, 8201, "Mystery Draught");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(8201, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(8201);
    // The server lowers the count and shows no aura.
    sim.run_ticks(100_000);
    let notes: Vec<&String> = sim
        .events
        .iter()
        .filter_map(|ev| match ev {
            ConsumableEvent::TimerFallback { message, .. } => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(notes, vec!["no aura known for Mystery Draught, using a 30 s timer"]);
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert!(times.len() >= 3, "{times:?}");
    assert!(times.windows(2).all(|w| w[1] - w[0] >= 30_000), "{times:?}");
    assert!(sim.engine.learned().is_empty(), "nothing appeared, so nothing is learned");
}

#[test]
fn a_name_never_borrows_another_items_aura() {
    // "Unstable Fate Tonic" must not take Fate Tonic's aura: it is timed instead.
    let e = entry(ConsumableKind::Tonic, 8301, "Unstable Fate Tonic");
    let mut sim = Sim::new(vec![e]);
    sim.registry = verified_registry("B1");
    sim.hold(item(8301, "Unstable Fate Tonic", 50));
    sim.world.auras.push(aura("Fate", 3600.0, sim.unix()));
    sim.run_ticks(5_000);
    assert_eq!(sim.uses().len(), 1, "the Fate aura does not hold back an Unstable Fate Tonic");
    assert!(sim.events.iter().any(|ev| matches!(ev, ConsumableEvent::TimerFallback { timer_secs: 900, .. })));
}

#[test]
fn aura_learned_after_two_confirmed_uses() {
    let e = entry(ConsumableKind::Potion, 8401, "Mystery Draught");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(8401, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(8401);
    sim.server.aura_of.insert(8401, ("Quiet Focus".into(), 120.0));
    sim.run_ticks(5_000);
    assert_eq!(sim.uses().len(), 1);
    assert!(sim.engine.learned().is_empty(), "one confirmed use is not enough");
    // The 30 s timer still decides; the second use starts Quiet Focus again.
    sim.run_ticks(30_000);
    assert_eq!(sim.uses().len(), 2);
    assert!(sim.events.iter().any(|ev| matches!(ev, ConsumableEvent::Learned { item_id: 8401, aura, .. } if aura == "Quiet Focus")));
    assert_eq!(sim.engine.learned().get(8401).map(|l| l.aura.as_str()), Some("Quiet Focus"));
    // From now on the aura decides, not the 30 s timer: no use while 120 s of aura run.
    sim.run_ticks(100_000);
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert_eq!(times.len(), 2, "{times:?}");
    sim.run_ticks(30_000);
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert_eq!(times.len(), 3, "{times:?}");
    assert!(times[2] - times[1] >= 115_000, "{times:?}");
}

#[test]
fn a_one_off_aura_in_the_window_is_not_learned() {
    // An item with no known aura; the server lowers the count and shows nothing for it, but a
    // monster's curse lands on the player inside the 3 s after the first use.
    let e = entry(ConsumableKind::Potion, 16001, "Mystery Draught");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(16001, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(16001);
    sim.run_ticks(700);
    assert_eq!(sim.uses().len(), 1);
    let unix = sim.unix();
    sim.world.auras.push(aura("Monster Curse", 20.0, unix));
    sim.run_ticks(60_000);
    assert!(sim.engine.learned().is_empty(), "{:?}", sim.engine.learned());
    assert!(!sim.events.iter().any(|ev| matches!(ev, ConsumableEvent::Learned { .. })));
}

#[test]
fn an_expected_aura_that_did_not_show_learns_nothing_else() {
    // Felicitous Philtre's aura comes from the seed table. After the use the game shows a
    // monster's curse instead (and nothing for the philtre).
    let e = entry(ConsumableKind::Potion, 16101, "Felicitous Philtre");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(16101, "Felicitous Philtre", 50));
    sim.world.slot = SlotRead::Holds(16101);
    sim.run_ticks(700);
    let unix = sim.unix();
    sim.world.auras.push(aura("Monster Curse", 20.0, unix));
    sim.run_ticks(60_000);
    assert!(sim.engine.learned().is_empty(), "{:?}", sim.engine.learned());
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert!(times.windows(2).all(|w| w[1] - w[0] >= 30_000), "the 30 s timer decides: {times:?}");
}

#[test]
fn a_recurring_aura_is_never_learned() {
    // A class proc that lands every 2.1 s for 1 s: it shows up inside every confirm window.
    // Learning it would read "buff missing" almost always and use the item every 6 s.
    let e = entry(ConsumableKind::Potion, 16201, "Mystery Draught");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(16201, "Mystery Draught", 500));
    sim.world.slot = SlotRead::Holds(16201);
    for n in 0..(180_000 / TICK_MS) {
        if n % 3 == 1 {
            let unix = sim.unix();
            sim.world.auras.retain(|a| a.name != "Class Proc");
            sim.world.auras.push(aura("Class Proc", 1.0, unix));
        }
        sim.tick();
        sim.now_ms += TICK_MS;
    }
    assert!(sim.engine.learned().is_empty(), "{:?}", sim.engine.learned());
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert!(times.len() <= 7, "the 30 s timer, not every 6 s: {times:?}");
}

#[test]
fn a_learned_aura_that_stops_showing_is_forgotten() {
    // This install once learned a wrong aura for the item (a monster's curse). A confirmed use
    // that does not show it drops the pair and the timer decides; no use every 6 s.
    let e = entry(ConsumableKind::Potion, 16301, "Mystery Draught");
    let mut sim = Sim::new(vec![e]);
    let mut learned = LearnedAuras::default();
    learned.insert(16301, "Monster Curse", None, 0.0);
    sim.engine = ConsumableEngine::new(learned, SeedAuras::shipped());
    sim.hold(item(16301, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(16301);
    let mut changed = false;
    for _ in 0..(60_000 / TICK_MS) {
        changed |= sim.tick().learned_changed;
        sim.now_ms += TICK_MS;
    }
    assert_eq!(sim.engine.learned().get(16301), None);
    assert!(changed, "the caller is told to save");
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert!(times.windows(2).all(|w| w[1] - w[0] >= 30_000), "{times:?}");
}

#[test]
fn an_aura_from_another_items_use_is_not_learned() {
    // A potion that shows no aura and a scroll that shows "Quiet Shield" are used back to back,
    // so the scroll's aura lands inside the potion's confirm window. Only the scroll learns it.
    let potion = entry(ConsumableKind::Potion, 16601, "Mystery Draught");
    let mut scroll = entry(ConsumableKind::Scroll, 16602, "Scroll of Quiet");
    scroll.when = When::Always;
    let mut sim = Sim::new(vec![potion, scroll]);
    sim.hold(item(16601, "Mystery Draught", 500));
    sim.hold(item(16602, "Scroll of Quiet", 500));
    sim.server.aura_of.insert(16602, ("Quiet Shield".into(), 10.0));
    sim.run_ticks(600_000);
    assert_eq!(sim.engine.learned().get(16601), None, "{:?}", sim.engine.learned());
    assert_eq!(sim.engine.learned().get(16602).map(|l| l.aura.as_str()), Some("Quiet Shield"));
    let potion_uses: Vec<u64> = sim.uses().iter().filter(|(_, id, _)| *id == 16601).map(|(t, _, _)| *t).collect();
    assert!(potion_uses.windows(2).all(|w| w[1] - w[0] >= 30_000), "the potion stays on its timer: {potion_uses:?}");
}

#[test]
fn a_seed_aura_the_game_renamed_is_learned_after_two_uses() {
    // The seed table says Felicitous Philtre shows "Felicitous Philtre"; this game build shows
    // "Philtre Glow" instead. The timer decides after the first use; the second use shows the
    // same new aura, so it is learned and outranks the seed pair from then on.
    let e = entry(ConsumableKind::Potion, 16401, "Felicitous Philtre");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(16401, "Felicitous Philtre", 50));
    sim.world.slot = SlotRead::Holds(16401);
    sim.server.aura_of.insert(16401, ("Philtre Glow".into(), 120.0));
    sim.run_ticks(140_000);
    assert_eq!(sim.engine.learned().get(16401).map(|l| l.aura.as_str()), Some("Philtre Glow"));
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert_eq!(times.len(), 2, "{times:?}");
    sim.run_ticks(30_000);
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert_eq!(times.len(), 3, "the learned aura decides: {times:?}");
    assert!(times[2] - times[1] >= 115_000, "{times:?}");
}

#[test]
fn learning_stops_when_too_many_auras_come_and_go() {
    // Out of combat, more distinct auras than the engine remembers come and go by themselves.
    // After that nothing is learned this session, even a clean pair; the timer decides.
    let e = entry(ConsumableKind::Potion, 16501, "Mystery Draught");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(16501, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(16501);
    sim.server.aura_of.insert(16501, ("Quiet Focus".into(), 120.0));
    sim.world.combat = false;
    sim.tick();
    for round in 0..((BACKGROUND_CAP / 100) + 2) {
        sim.now_ms += TICK_MS;
        let unix = sim.unix();
        for n in 0..100 {
            sim.world.auras.push(aura(&format!("Passing Aura {round}-{n}"), 0.5, unix));
        }
        sim.tick();
    }
    sim.now_ms += TICK_MS;
    assert!(sim.uses().is_empty());
    sim.world.combat = true;
    sim.run_ticks(70_000);
    assert!(sim.engine.learned().is_empty(), "{:?}", sim.engine.learned());
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert!(times.len() >= 2 && times.windows(2).all(|w| w[1] - w[0] >= 30_000), "{times:?}");
}

#[test]
fn a_seed_aura_that_never_shows_falls_back_to_a_timer() {
    let e = entry(ConsumableKind::Potion, 8501, "Felicitous Philtre");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(8501, "Felicitous Philtre", 50));
    sim.world.slot = SlotRead::Holds(8501);
    // The count drops but no aura shows.
    sim.run_ticks(70_000);
    let times: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    assert!(times.len() >= 2 && times.len() <= 3, "{times:?}");
    assert!(times.windows(2).all(|w| w[1] - w[0] >= 30_000), "{times:?}");
    assert!(sim.events.iter().any(|ev| matches!(ev, ConsumableEvent::TimerFallback { message, .. }
        if message == "the aura for Felicitous Philtre did not show after a use, using a 30 s timer")));
}

#[test]
fn learned_store_round_trip_and_bad_file_kept() {
    let dir = scratch("learned");
    let mut store = LearnedAuras::default();
    assert!(store.insert(12, "Quiet Focus", Some("buff"), 5.0));
    assert!(!store.insert(12, "Quiet Focus", None, 6.0), "unchanged");
    assert!(!store.insert(0, "Nothing", None, 6.0));
    store.save(&dir).unwrap();
    let loaded = LearnedAuras::load(&dir, "20261221-010203");
    assert!(loaded.note.is_none());
    assert_eq!(loaded.store, store);
    assert!(!dir.join("learned").join(".consumable-auras.json.tmp").exists());

    let path = LearnedAuras::path(&dir);
    std::fs::write(&path, "{ not json").unwrap();
    let loaded = LearnedAuras::load(&dir, "20261221-010203");
    assert!(loaded.store.is_empty());
    let bad = dir.join("learned").join("consumable-auras.bad-20261221-010203.json");
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{ not json");
    assert!(loaded.note.unwrap().contains("kept a copy"));
    loaded.store.save(&dir).unwrap();
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{ not json", "the copy is never overwritten");

    std::fs::write(&path, json!({"format": "beastquest-learned-consumable-auras", "version": 9,
        "items": {"12": {"aura": "Quiet Focus"}}}).to_string()).unwrap();
    let loaded = LearnedAuras::load(&dir, "x");
    assert!(loaded.store.read_only);
    assert_eq!(loaded.store.get(12).map(|l| l.aura.as_str()), Some("Quiet Focus"));
    assert!(loaded.store.save(&dir).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn learned_file_that_cannot_be_read_is_left_alone() {
    // A folder where the file should be: reading fails for a reason other than "not there".
    let dir = scratch("unreadable");
    let path = LearnedAuras::path(&dir);
    std::fs::create_dir_all(&path).unwrap();
    let loaded = LearnedAuras::load(&dir, "20261221-010203");
    assert!(loaded.store.read_only, "never written over");
    assert!(loaded.note.is_some());
    assert!(loaded.store.save(&dir).is_err());
    assert!(path.is_dir());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn learned_file_with_bad_bytes_is_kept() {
    let dir = scratch("badbytes");
    let path = LearnedAuras::path(&dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes: Vec<u8> = vec![0xff, 0xfe, b'{', 0x80];
    std::fs::write(&path, &bytes).unwrap();
    let loaded = LearnedAuras::load(&dir, "20261221-010203");
    let bad = dir.join("learned").join("consumable-auras.bad-20261221-010203.json");
    assert_eq!(std::fs::read(&bad).unwrap(), bytes);
    assert!(loaded.note.unwrap().contains("kept a copy"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn learned_file_from_a_newer_version_is_read_only_whatever_its_shape() {
    let dir = scratch("newer");
    let path = LearnedAuras::path(&dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = json!({"format": "beastquest-learned-consumable-auras", "version": 2, "items": [{"id": 12, "aura": "Quiet Focus"}]}).to_string();
    std::fs::write(&path, &text).unwrap();
    let loaded = LearnedAuras::load(&dir, "20261221-010203");
    assert!(loaded.store.read_only);
    assert!(loaded.store.save(&dir).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "the newer file is untouched");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_second_bad_file_with_the_same_stamp_gets_its_own_copy() {
    let dir = scratch("twobad");
    let path = LearnedAuras::path(&dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let first = dir.join("learned").join("consumable-auras.bad-s1.json");
    std::fs::write(&first, "older bad file").unwrap();
    std::fs::write(&path, "{ newer bad file").unwrap();
    let loaded = LearnedAuras::load(&dir, "s1");
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "older bad file");
    let copies: Vec<String> = std::fs::read_dir(dir.join("learned"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("consumable-auras.bad-"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    assert!(copies.contains(&"{ newer bad file".to_string()), "{copies:?}");
    assert_eq!(copies.len(), 2, "{copies:?}");
    // Loading the same bad file again keeps no third copy.
    let again = LearnedAuras::load(&dir, "s1");
    assert!(again.note.unwrap().contains("kept a copy"));
    assert_eq!(std::fs::read_dir(dir.join("learned")).unwrap().count(), 3);
    loaded.store.save(&dir).unwrap();
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "older bad file");
    let _ = std::fs::remove_dir_all(&dir);
}

fn scratch(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!("bq-cons-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

// ---- PO6: the reserve ----------------------------------------------------------------------

/// One timed potion (a 1 s timer) with this live count and reserve, run for two minutes.
fn run_reserve(qty: Option<i32>, reserve: u32) -> Sim {
    let mut e = entry(ConsumableKind::Potion, 9001, "Mystery Draught");
    e.reserve = reserve;
    e.refresh = Refresh::Timer;
    e.timer_secs = Some(1);
    let mut sim = Sim::new(vec![e]);
    sim.hold(BagItem { qty, ..item(9001, "Mystery Draught", 0) });
    sim.world.slot = SlotRead::Holds(9001);
    sim.run_ticks(120_000);
    sim
}

#[test]
fn reserve_plus_one_allows_one_use() {
    // Count = reserve + 1: exactly one use, then the reserve stays.
    let sim = run_reserve(Some(3), 2);
    assert_eq!(sim.uses().len(), 1);
    assert_eq!(sim.world.bag[&9001].qty, Some(2));
    assert!(sim.events.iter().any(|ev| matches!(ev, ConsumableEvent::Low { item_id: 9001, left: 2, reserve: 2, .. })));
    // Count = reserve: none.
    assert!(run_reserve(Some(2), 2).uses().is_empty());
}

#[test]
fn unreadable_count_no_use() {
    // The item's count cannot be read: none.
    assert!(run_reserve(None, 2).uses().is_empty());
    // The bag cannot be read at all: nothing is sent.
    let mut sim = Sim::new(vec![entry(ConsumableKind::Potion, 9001, "Mystery Draught")]);
    sim.hold(item(9001, "Mystery Draught", 9));
    sim.world.bag_unreadable = true;
    sim.world.slot = SlotRead::Holds(9001);
    sim.run_ticks(20_000);
    assert!(sim.sends.calls.is_empty());
}

#[test]
fn reserve_default_one_keeps_last() {
    // No reserve in the file means 1: the last one stays.
    let from_file = |extra: serde_json::Value| -> ConsumableEntry {
        let mut v = json!({"kind": "potion", "item_id": 9001, "name": "Mystery Draught", "on": true});
        if let serde_json::Value::Object(m) = extra {
            v.as_object_mut().unwrap().extend(m);
        }
        serde_json::from_value(v).unwrap()
    };
    assert_eq!(from_file(json!({})).reserve, 1);
    assert_eq!(from_file(json!({"reserve": "two"})).reserve, 1);
    assert_eq!(from_file(json!({"reserve": -3})).reserve, 1);
    assert_eq!(from_file(json!({"reserve": null})).reserve, 1);
    assert_eq!(from_file(json!({"reserve": 0})).reserve, 0, "0 only when written");
    let mut e = from_file(json!({}));
    e.refresh = Refresh::Timer;
    e.timer_secs = Some(1);
    let mut sim = Sim::new(vec![e.clone()]);
    sim.hold(item(9001, "Mystery Draught", 1));
    sim.world.slot = SlotRead::Holds(9001);
    sim.run_ticks(60_000);
    assert!(sim.uses().is_empty(), "the last one is kept");
    // The reserve survives a restart (a save and a load).
    let mut kept = e;
    kept.reserve = 4;
    let back: ConsumableEntry = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
    assert_eq!(back.reserve, 4);
}

// ---- PO7: triggers -------------------------------------------------------------------------

#[test]
fn triggers_each_alone() {
    struct Case {
        what: &'static str,
        entry: fn(&mut ConsumableEntry),
        world: fn(&mut World),
        on: bool,
        uses: bool,
    }
    fn none(_: &mut ConsumableEntry) {}
    fn nothing(_: &mut World) {}
    fn always(e: &mut ConsumableEntry) {
        e.when = When::Always;
    }
    fn boss(e: &mut ConsumableEntry) {
        e.when = When::Boss;
    }
    fn hp50(e: &mut ConsumableEntry) {
        e.when = When::Always;
        e.hp_below_pct = Some(50.0);
    }
    fn combat_hp50(e: &mut ConsumableEntry) {
        e.hp_below_pct = Some(50.0);
    }
    let cases = [
        Case { what: "in combat (default), in combat", entry: none, world: nothing, on: true, uses: true },
        Case { what: "in combat (default), out of combat", entry: none, world: |w| w.combat = false, on: true, uses: false },
        Case { what: "always, out of combat", entry: always, world: |w| w.combat = false, on: true, uses: true },
        Case { what: "boss, small target", entry: boss, world: |w| w.target_max_hp = Some(50_000), on: true, uses: false },
        Case { what: "boss, boss target", entry: boss, world: |w| w.target_max_hp = Some(150_000), on: true, uses: true },
        Case { what: "boss, at the threshold", entry: boss, world: |w| w.target_max_hp = Some(100_000), on: true, uses: true },
        Case {
            what: "boss, boss target out of combat",
            entry: boss,
            world: |w| {
                w.target_max_hp = Some(150_000);
                w.combat = false;
            },
            on: true,
            uses: false,
        },
        Case { what: "boss, no target", entry: boss, world: nothing, on: true, uses: false },
        Case {
            what: "boss, own threshold",
            entry: |e| {
                e.when = When::Boss;
                e.boss_min_hp = Some(40_000);
            },
            world: |w| w.target_max_hp = Some(50_000),
            on: true,
            uses: true,
        },
        Case { what: "HP 50, at 80", entry: hp50, world: |w| w.hp_pct = Some(80.0), on: true, uses: false },
        Case { what: "HP 50, at 50", entry: hp50, world: |w| w.hp_pct = Some(50.0), on: true, uses: true },
        Case {
            what: "HP 50, at 20, out of combat",
            entry: hp50,
            world: |w| {
                w.hp_pct = Some(20.0);
                w.combat = false;
            },
            on: true,
            uses: true,
        },
        Case { what: "HP 50, unreadable", entry: hp50, world: |w| w.hp_pct = None, on: true, uses: false },
        Case { what: "buff missing, aura on", entry: always, world: |w| w.auras.push(aura("Felicitous Philtre", 3600.0, UNIX0)), on: true, uses: false },
        Case { what: "buff missing, aura gone", entry: always, world: nothing, on: true, uses: true },
        Case { what: "in combat and HP 50, in combat at 80", entry: combat_hp50, world: |w| w.hp_pct = Some(80.0), on: true, uses: false },
        Case { what: "in combat and HP 50, in combat at 30", entry: combat_hp50, world: |w| w.hp_pct = Some(30.0), on: true, uses: true },
        Case {
            what: "in combat and HP 50, out of combat at 30",
            entry: combat_hp50,
            world: |w| {
                w.hp_pct = Some(30.0);
                w.combat = false;
            },
            on: true,
            uses: false,
        },
        Case { what: "dead", entry: always, world: |w| w.alive = false, on: true, uses: false },
        Case { what: "map loading", entry: always, world: |w| w.loading = true, on: true, uses: false },
        Case { what: "logged out", entry: always, world: |w| w.logged_in = false, on: true, uses: false },
        Case { what: "feature switched off", entry: always, world: nothing, on: false, uses: false },
        Case { what: "entry switched off", entry: |e| e.on = false, world: nothing, on: true, uses: false },
    ];
    for c in cases {
        let mut e = entry(ConsumableKind::Potion, 9101, "Felicitous Philtre");
        (c.entry)(&mut e);
        let mut sim = Sim::new(vec![e]);
        sim.on = c.on;
        sim.hold(item(9101, "Felicitous Philtre", 50));
        sim.world.slot = SlotRead::Holds(9101);
        (c.world)(&mut sim.world);
        sim.run_ticks(5_000);
        assert_eq!(!sim.uses().is_empty(), c.uses, "{}", c.what);
        if !c.uses {
            assert!(sim.sends.calls.is_empty(), "{}: {:?}", c.what, sim.sends.calls);
        }
    }
}

// ---- PO8: death and class change -----------------------------------------------------------

#[test]
fn death_keeps_active_buff() {
    let e = entry(ConsumableKind::Potion, 9201, "Felicitous Philtre");
    let mut sim = Sim::new(vec![e.clone()]);
    sim.hold(item(9201, "Felicitous Philtre", 50));
    sim.world.slot = SlotRead::Holds(9201);
    sim.server.aura_of.insert(9201, ("Felicitous Philtre".into(), 600.0));
    sim.run_ticks(3_000);
    assert_eq!(sim.uses().len(), 1, "first use");
    // Dies and respawns with the aura kept: no use.
    sim.world.alive = false;
    sim.world.combat = false;
    sim.run_ticks(8_000);
    sim.world.alive = true;
    sim.world.combat = true;
    sim.run_ticks(30_000);
    assert_eq!(sim.uses().len(), 1, "no use after a respawn with the aura on");
    // Class change: the new class picks the same item; the aura is still on.
    let mut other = e;
    other.when = When::Always;
    other.reserve = 3;
    sim.entries = vec![entry(ConsumableKind::Scroll, 9299, "Scroll of Something"), other];
    sim.run_ticks(30_000);
    assert_eq!(sim.uses().len(), 1, "no use after a class change with the aura on");

    // Dies and loses the aura: used again only after the respawn wait.
    sim.world.alive = false;
    sim.world.auras.clear();
    sim.run_ticks(5_000);
    sim.world.alive = true;
    let back = sim.now_ms;
    sim.run_ticks(10_000);
    let uses = sim.uses();
    assert_eq!(uses.len(), 2);
    let at = uses[1].0;
    // The design's numbers: wait 2 s after a respawn, then the next 700 ms tick.
    assert!(at >= back + 2_000 && at <= back + 2_000 + 700, "used at +{} ms", at - back);
}

#[test]
fn death_keeps_a_timed_buff() {
    let e = entry(ConsumableKind::Potion, 9301, "Mystery Draught");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(9301, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(9301);
    sim.run_ticks(5_000);
    assert_eq!(sim.uses().len(), 1);
    let first = sim.uses()[0].0;
    sim.world.alive = false;
    sim.run_ticks(5_000);
    sim.world.alive = true;
    sim.run_ticks(40_000);
    let uses = sim.uses();
    assert_eq!(uses.len(), 2);
    assert!(uses[1].0 - first >= 30_000);
}

// ---- PO10: pacing, locks -------------------------------------------------------------------

#[test]
fn one_action_per_1500ms() {
    let timed = |kind, id, name: &str| {
        let mut e = entry(kind, id, name);
        e.refresh = Refresh::Timer;
        e.timer_secs = Some(1);
        e
    };
    let mut keep = entry(ConsumableKind::Scroll, 10004, "Scroll of Enrage");
    keep.keep_in_slot = true;
    let entries = vec![
        timed(ConsumableKind::Tonic, 10001, "Fate Tonic"),
        timed(ConsumableKind::Elixir, 10002, "Potent Battle Elixir"),
        timed(ConsumableKind::Potion, 10003, "Mystery Draught"),
        keep,
    ];
    let mut sim = Sim::new(entries);
    sim.registry = verified_registry("B1");
    for (id, name) in [(10001, "Fate Tonic"), (10002, "Potent Battle Elixir"), (10003, "Mystery Draught"), (10004, "Scroll of Enrage")] {
        sim.hold(item(id, name, 500));
    }
    // A fast loop: the engine keeps its own pace, whatever the caller's tick.
    sim.run(120_000, 100);
    let uses: Vec<u64> = sim.uses().iter().map(|(t, _, _)| *t).collect();
    let sends: Vec<u64> = sim.log.iter().map(|(t, _, _)| *t).collect();
    assert!(uses.len() >= 20, "{} uses", uses.len());
    assert!(uses.windows(2).all(|w| w[1] - w[0] >= ACTION_GAP_MS), "{uses:?}");
    assert!(sends.windows(2).all(|w| w[1] - w[0] >= SEND_GAP_MS), "{sends:?}");
    assert_eq!(sim.ticks_with_two_sends, 0);
    for id in [10001, 10002, 10003] {
        let mine: Vec<u64> = sim.uses().iter().filter(|(_, i, _)| *i == id).map(|(t, _, _)| *t).collect();
        assert!(mine.windows(2).all(|w| w[1] - w[0] >= SAME_ITEM_GAP_MS), "{id}: {mine:?}");
    }
    // The keep-in-slot scroll is put back after each potion use and never used.
    assert!(sim.uses().iter().all(|(_, id, _)| *id != 10004));
    assert!(sim.equips().iter().any(|(_, id, _)| *id == 10004));
}

#[test]
fn every_use_path_keeps_the_1500ms_gap() {
    // A tonic goes out first; 700 ms later the HP drops and the potion in the slot is wanted.
    let mut potion = entry(ConsumableKind::Potion, 10301, "Mystery Draught");
    potion.when = When::Always;
    potion.hp_below_pct = Some(50.0);
    let tonic = entry(ConsumableKind::Tonic, 10302, "Fate Tonic");
    let mut sim = Sim::new(vec![potion, tonic]);
    sim.registry = verified_registry("B1");
    sim.hold(item(10301, "Mystery Draught", 50));
    sim.hold(item(10302, "Fate Tonic", 50));
    sim.world.slot = SlotRead::Holds(10301);
    sim.run(700, 100);
    assert_eq!(sim.uses().len(), 1, "the tonic");
    sim.world.hp_pct = Some(30.0);
    sim.run(3_000, 100);
    let uses: Vec<(u64, i32)> = sim.uses().iter().map(|(t, id, _)| (*t, *id)).collect();
    assert_eq!(uses.len(), 2, "{uses:?}");
    assert_eq!(uses[1], (1_500, 10301), "{uses:?}");
    // And the other way round: a slot use first, then a verified tonic.
    let mut potion = entry(ConsumableKind::Potion, 10301, "Mystery Draught");
    potion.when = When::Always;
    let mut tonic = entry(ConsumableKind::Tonic, 10302, "Fate Tonic");
    tonic.when = When::Always;
    tonic.hp_below_pct = Some(50.0);
    let mut sim = Sim::new(vec![potion, tonic]);
    sim.registry = verified_registry("B1");
    sim.hold(item(10301, "Mystery Draught", 50));
    sim.hold(item(10302, "Fate Tonic", 50));
    sim.world.slot = SlotRead::Holds(10301);
    sim.run(700, 100);
    sim.world.hp_pct = Some(30.0);
    sim.run(3_000, 100);
    let uses: Vec<(u64, i32)> = sim.uses().iter().map(|(t, id, _)| (*t, *id)).collect();
    assert_eq!(uses, vec![(0, 10301), (1_500, 10302)]);
}

#[test]
fn locks_hold_back_equips_and_slot_uses() {
    let e = entry(ConsumableKind::Potion, 10101, "Mystery Draught");
    let mut sim = Sim::new(vec![e.clone()]);
    sim.hold(item(10101, "Mystery Draught", 50));
    sim.world.equip_locked = true;
    sim.run_ticks(20_000);
    assert!(sim.sends.calls.is_empty(), "equip lock");
    sim.world.equip_locked = false;
    sim.world.slot = SlotRead::Holds(10101);
    sim.world.slot_ready = false;
    sim.run_ticks(20_000);
    assert!(sim.sends.calls.is_empty(), "potion lockdown");
    sim.world.slot_ready = true;
    sim.run_ticks(2_000);
    assert_eq!(sim.sends.calls, vec![Act::UseSlot]);
    // A taunt window keeps the slot as it is.
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(10101, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(1);
    sim.world.reserved = true;
    sim.run_ticks(20_000);
    assert!(sim.sends.calls.is_empty());
}

#[test]
fn equips_wait_for_the_potion_lockdown() {
    // The slot holds another item and the game's potion lockdown is on: no equip for the
    // potion, and the keep-in-slot scroll waits too, until the lockdown clears.
    let potion = entry(ConsumableKind::Potion, 17001, "Mystery Draught");
    let mut keep = entry(ConsumableKind::Scroll, 17002, "Scroll of Enrage");
    keep.keep_in_slot = true;
    for entries in [vec![potion], vec![keep]] {
        let mut sim = Sim::new(entries);
        sim.hold(item(17001, "Mystery Draught", 50));
        sim.hold(item(17002, "Scroll of Enrage", 5));
        sim.world.slot = SlotRead::Holds(1);
        sim.world.lockdown = true;
        sim.run_ticks(20_000);
        assert!(sim.sends.calls.is_empty(), "{:?}", sim.sends.calls);
        sim.world.lockdown = false;
        sim.run_ticks(1_400);
        assert_eq!(sim.equips().len(), 1, "{:?}", sim.sends.calls);
    }
}

#[test]
fn equip_then_use_through_the_games_own_slot() {
    let e = entry(ConsumableKind::Potion, 10201, "Mystery Draught");
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(10201, "Mystery Draught", 50));
    sim.run_ticks(5_000);
    let calls: Vec<Act> = sim.log.iter().map(|(_, _, c)| c.clone()).collect();
    assert_eq!(calls, vec![Act::Equip(10201), Act::UseSlot]);
    assert_eq!(sim.log[1].1, 10201);
}

#[test]
fn keep_in_slot_scroll_returns_after_a_potion_use() {
    let mut keep = entry(ConsumableKind::Scroll, 11001, "Scroll of Enrage");
    keep.keep_in_slot = true;
    let potion = entry(ConsumableKind::Potion, 11002, "Mystery Draught");
    let mut sim = Sim::new(vec![potion, keep]);
    sim.hold(item(11001, "Scroll of Enrage", 5));
    sim.hold(item(11002, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(11001);
    sim.run_ticks(5_000);
    let calls: Vec<(u64, Act)> = sim.log.iter().map(|(t, _, c)| (*t, c.clone())).collect();
    assert_eq!(calls.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>(), vec![Act::Equip(11002), Act::UseSlot, Act::Equip(11001)]);
    assert!(calls[2].0 - calls[1].0 <= 1_000, "back in the slot {} ms after the use", calls[2].0 - calls[1].0);
    assert_eq!(sim.world.slot, SlotRead::Holds(11001));
}

// ---- PO15: one log line per use ------------------------------------------------------------

#[test]
fn each_use_writes_one_line_and_counts() {
    let mut e = entry(ConsumableKind::Potion, 12001, "Mystery Draught");
    e.refresh = Refresh::Timer;
    e.timer_secs = Some(1);
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(12001, "Mystery Draught\u{7}", 40));
    sim.world.slot = SlotRead::Holds(12001);
    sim.run_ticks(200_000);
    let lines: Vec<&UseLine> = sim
        .events
        .iter()
        .filter_map(|ev| match ev {
            ConsumableEvent::Used(l) => Some(l),
            _ => None,
        })
        .collect();
    let uses = sim.uses();
    assert!(uses.len() > RECENT_LINES, "{}", uses.len());
    assert_eq!(lines.len(), uses.len());
    assert_eq!(sim.engine.session_uses(), uses.len() as u64);
    for (i, (line, (at, id, _))) in lines.iter().zip(uses.iter()).enumerate() {
        assert_eq!((line.at_ms, line.item_id), (*at, *id));
        assert_eq!(line.left, 40 - 1 - i as i32);
        assert_eq!(line.text(), format!("Used Mystery Draught (in combat, 1 s timer), {} left", line.left));
    }
    assert_eq!(sim.engine.recent().count(), RECENT_LINES);
    assert_eq!(sim.engine.recent().last(), lines.last().copied());
}

// ---- PO17: silent server -------------------------------------------------------------------

#[test]
fn two_silent_uses_stop_entry() {
    let e = entry(ConsumableKind::Potion, 13001, "Felicitous Philtre");
    let mut sim = Sim::new(vec![e.clone()]);
    sim.server.responds = false;
    sim.hold(item(13001, "Felicitous Philtre", 50));
    sim.world.slot = SlotRead::Holds(13001);
    sim.run_ticks(600_000);
    assert_eq!(sim.uses().len(), 2);
    let failed = sim.events.iter().filter(|ev| matches!(ev, ConsumableEvent::Failed { item_id: 13001, .. })).count();
    let off: Vec<&String> = sim
        .events
        .iter()
        .filter_map(|ev| match ev {
            ConsumableEvent::OffForSession { message, .. } => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(failed, 2);
    assert_eq!(off, vec!["Felicitous Philtre failed twice; it is off for this session"]);
    assert_eq!(sim.status(&e), EntryStatus::OffAfterFailures);
    assert_eq!(sim.status(&e).text(), "off after two failed uses");

    // Equips that never land stop the same way.
    let mut sim = Sim::new(vec![e]);
    sim.server.equips_land = false;
    sim.hold(item(13001, "Felicitous Philtre", 50));
    sim.run_ticks(600_000);
    assert_eq!(sim.equips().len(), 2);
    assert!(sim.uses().is_empty());

    // A verified tonic on a silent server: two calls, then off.
    let mut sim = Sim::new(vec![entry(ConsumableKind::Tonic, 13002, "Fate Tonic")]);
    sim.registry = verified_registry("B1");
    sim.server.responds = false;
    sim.hold(item(13002, "Fate Tonic", 50));
    sim.run_ticks(600_000);
    assert_eq!(sim.uses().len(), 2);
}

#[test]
fn failures_add_up_over_the_session() {
    // PO17 counts failed uses of one item per session, not in a row: one failure early, many
    // good uses, one failure late, and the entry is off.
    let mut e = entry(ConsumableKind::Potion, 19001, "Mystery Draught");
    e.refresh = Refresh::Timer;
    e.timer_secs = Some(1);
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(19001, "Mystery Draught", 500));
    sim.world.slot = SlotRead::Holds(19001);
    let failed = |sim: &Sim| sim.events.iter().filter(|ev| matches!(ev, ConsumableEvent::Failed { .. })).count();
    sim.server.responds = false;
    while failed(&sim) < 1 {
        sim.run_ticks(700);
    }
    sim.server.responds = true;
    let good_from = sim.uses().len();
    sim.run_ticks(300_000);
    assert!(sim.uses().len() - good_from > 20, "many good uses between");
    assert!(!sim.events.iter().any(|ev| matches!(ev, ConsumableEvent::OffForSession { .. })));
    sim.server.responds = false;
    while failed(&sim) < 2 {
        sim.run_ticks(700);
    }
    assert!(sim.events.iter().any(|ev| matches!(ev, ConsumableEvent::OffForSession { .. })));
    sim.server.responds = true;
    let at_off = sim.uses().len();
    sim.run_ticks(60_000);
    assert_eq!(sim.uses().len(), at_off, "off for the rest of the session");
}

#[test]
fn a_lower_count_alone_confirms() {
    let mut e = entry(ConsumableKind::Potion, 13101, "Mystery Draught");
    e.refresh = Refresh::Timer;
    e.timer_secs = Some(1);
    let mut sim = Sim::new(vec![e]);
    sim.hold(item(13101, "Mystery Draught", 50));
    sim.world.slot = SlotRead::Holds(13101);
    sim.run_ticks(120_000);
    assert!(sim.uses().len() > 10);
    assert!(!sim.events.iter().any(|ev| matches!(ev, ConsumableEvent::Failed { .. })));
}

// ---- the registry --------------------------------------------------------------------------

#[test]
fn shipped_registry_every_kind_unverified() {
    let reg = Registry::shipped();
    assert!(reg.problems.is_empty(), "{:?}", reg.problems);
    assert!(Registry::parse(REGISTRY_JSON).is_ok());
    let kinds: Vec<&str> = reg.kinds().map(|(k, _)| k).collect();
    for k in ["tonic", "elixir"] {
        assert!(kinds.contains(&k), "{k}");
    }
    for (k, e) in reg.kinds() {
        assert_eq!(e.path, None, "{k} ships verified");
        assert!(!e.why.is_empty(), "{k}");
    }
    for kind in ConsumableKind::ALL {
        if kind.needs_registry() {
            assert!(reg.path_for(kind.as_str(), &BuildFacts { build: Some("any"), ..BuildFacts::default() }).is_err());
        }
    }
}

#[test]
fn registry_downgrades_incomplete_verified_entries() {
    let text = json!({
        "format": "beastquest-verified-actions",
        "version": 1,
        "kinds": {
            "no_sha": {"path": "game_call", "function": "a.b", "observed_build": "B1"},
            "no_build": {"path": "game_call", "function": "a.b", "fixture_sha256": SHA},
            "bad_fn": {"path": "game_call", "function": "a(b)", "observed_build": "B1", "fixture_sha256": SHA},
            "bad_field": {"path": "bag_use", "command": "useItem", "fields": ["room", "item_id", "name"], "observed_build": "B1", "fixture_sha256": SHA},
            "bad_const": {"path": "bag_use", "command": "useItem", "fields": ["item_id", "const:a%b"], "observed_build": "B1", "fixture_sha256": SHA},
            "no_item": {"path": "bag_use", "command": "useItem", "fields": ["room", "qty"], "observed_build": "B1", "fixture_sha256": SHA},
            "odd_path": {"path": "send_anything", "observed_build": "B1", "fixture_sha256": SHA},
            "good": {"path": "bag_use", "command": "useItem", "fields": ["room", "item_id", "char_item_id", "qty", "const:+"], "observed_build": "B1", "fixture_sha256": SHA}
        }
    })
    .to_string();
    let reg = Registry::parse(&text).unwrap();
    assert_eq!(reg.problems.len(), 7, "{:?}", reg.problems);
    let b1 = BuildFacts { build: Some("B1"), ..BuildFacts::default() };
    for (k, e) in reg.kinds() {
        assert_eq!(e.path.is_some(), k == "good", "{k}");
        assert_eq!(reg.path_for(k, &b1).is_ok(), k == "good", "{k}");
    }
    assert!(Registry::parse(r#"{"format":"something-else","version":1,"kinds":{}}"#).is_err());
    assert!(Registry::parse(r#"{"format":"beastquest-verified-actions","version":2,"kinds":{}}"#).is_err());
}

#[test]
fn bag_use_renders_only_checked_integers() {
    let fields = vec![BagField::Room, BagField::Const("+".into()), BagField::ItemId, BagField::CharItemId, BagField::Qty];
    let ids = BagUseIds { room: 4242, item_id: 11, char_item_id: 99, qty: 1 };
    assert_eq!(render_bag_use(&fields, &ids), Some(vec!["4242".into(), "+".into(), "11".into(), "99".into(), "1".into()]));
    assert_eq!(render_bag_use(&fields, &BagUseIds { room: 0, ..ids }), None);
    assert_eq!(render_bag_use(&fields, &BagUseIds { char_item_id: -5, ..ids }), None);
    // The engine sends a verified bag_use with the tab's ids.
    let text = json!({"format": "beastquest-verified-actions", "version": 1, "kinds": {
        "elixir": {"path": "bag_use", "command": "useItem", "fields": ["room", "item_id", "char_item_id", "qty"], "observed_build": "B1", "fixture_sha256": SHA}}})
    .to_string();
    let mut sim = Sim::new(vec![entry(ConsumableKind::Elixir, 14001, "Potent Battle Elixir")]);
    sim.registry = Registry::parse(&text).unwrap();
    sim.hold(item(14001, "Potent Battle Elixir", 5));
    sim.run_ticks(3_000);
    assert_eq!(sim.sends.calls, vec![Act::BagUse("useItem".into(), vec!["4242".into(), "14001".into(), "914001".into(), "1".into()])]);
}

#[test]
fn bag_use_on_a_new_build_needs_a_local_match() {
    let text = json!({"format": "beastquest-verified-actions", "version": 1, "kinds": {
        "tonic": {"path": "bag_use", "command": "useItem", "fields": ["item_id"], "observed_build": "B1", "fixture_sha256": SHA}}})
    .to_string();
    let reg = Registry::parse(&text).unwrap();
    let mine = vec![("tonic".to_string(), "B2".to_string())];
    let other = vec![("elixir".to_string(), "B2".to_string())];
    let answering = vec!["useItem".to_string()];
    let at = |reverified: &[(String, String)], answering: &[String], build: Option<&str>| {
        reg.path_for("tonic", &BuildFacts { build, reverified, answering }).is_ok()
    };
    assert!(at(&[], &[], Some("B1")));
    assert!(!at(&[], &[], Some("B2")));
    assert!(!at(&other, &[], Some("B2")));
    assert!(!at(&[], &answering, Some("B2")), "a bag_use is not turned on by a function answering");
    assert!(at(&mine, &[], Some("B2")));
    assert!(!at(&mine, &[], Some("B3")));
    assert!(!at(&mine, &[], Some("  ")));
}

/// A registry whose tonic and elixir use a recorded `bag_use` observed on build B1. The command
/// "useItem" and its field layout are made up for the tests; not a claim about the game.
fn template_registry() -> Registry {
    let fields = json!(["room", "const:+", "item_id", "char_item_id", "qty"]);
    let text = json!({"format": "beastquest-verified-actions", "version": 1, "kinds": {
        "tonic": {"path": "bag_use", "command": "useItem", "fields": fields, "observed_build": "B1", "fixture_sha256": SHA},
        "elixir": {"path": "bag_use", "command": "useItem", "fields": fields, "observed_build": "B1", "fixture_sha256": SHA},
        "boost": {"path": "game_call", "function": FAKE_FN, "observed_build": "B1", "fixture_sha256": SHA},
        "enhance": {"path": "unverified", "why": "not recorded"}
    }})
    .to_string();
    let reg = Registry::parse(&text).unwrap();
    assert!(reg.problems.is_empty(), "{:?}", reg.problems);
    reg
}

const GAME_TONIC_USE: &str = "%xt%zm%useItem%31%+%20001%920001%1%";

#[test]
fn build_change_template_kind_off_until_passive_match() {
    let dir = scratch("verified");
    let tonic = entry(ConsumableKind::Tonic, 20001, "Fate Tonic");
    let mut sim = Sim::new(vec![tonic.clone()]);
    sim.registry = template_registry();
    sim.build = Some("B2".into());
    sim.hold(item(20001, "Fate Tonic", 20));
    sim.run_ticks(20_000);
    assert!(sim.sends.calls.is_empty(), "off after the build change: {:?}", sim.sends.calls);
    assert!(
        matches!(sim.status(&tonic), EntryStatus::NotConfirmed(why) if why.contains("build B2; paused until BeastQuest sees the game do it once"))
    );

    let mut seen = VerifiedBuilds::load(&dir, "s1").store;
    // BeastQuest's own send of the very same message is never evidence.
    let own = seen.observe(&sim.registry, "tonic", Some("B2"), SendOrigin::BeastQuest, GAME_TONIC_USE);
    assert!(matches!(own, PassiveOutcome::Ignored(_)), "{own:?}");
    // The game's own message, but with another constant: still off.
    let other = seen.observe(&sim.registry, "tonic", Some("B2"), SendOrigin::GameClient, "%xt%zm%useItem%31%-%20001%920001%1%");
    assert!(matches!(other, PassiveOutcome::Mismatched { changed: false, .. }), "{other:?}");
    sim.reverified = seen.pairs();
    sim.run_ticks(10_000);
    assert!(sim.sends.calls.is_empty());

    // The player uses one by hand and the game's message matches: tonics are on again on B2,
    // and that survives a restart.
    let ok = seen.observe(&sim.registry, "tonic", Some("B2"), SendOrigin::GameClient, GAME_TONIC_USE);
    assert!(ok.changed(), "{ok:?}");
    seen.save(&dir).unwrap();
    sim.reverified = VerifiedBuilds::load(&dir, "s1").store.pairs();
    sim.run_ticks(2_100);
    assert_eq!(
        sim.sends.calls,
        vec![Act::BagUse("useItem".into(), vec!["4242".into(), "+".into(), "20001".into(), "920001".into(), "1".into()])]
    );
    // Only tonics, and only on B2.
    let on = |kind: &str, build: &str| {
        sim.registry.path_for(kind, &BuildFacts { build: Some(build), reverified: &sim.reverified, answering: &[] }).is_ok()
    };
    assert!(on("tonic", "B2") && !on("elixir", "B2") && !on("tonic", "B3"));
    let mut next = Sim::new(vec![tonic]);
    next.registry = template_registry();
    next.build = Some("B3".into());
    next.reverified = sim.reverified.clone();
    next.hold(item(20001, "Fate Tonic", 20));
    next.run_ticks(20_000);
    assert!(next.sends.calls.is_empty(), "the next build pauses again");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn passive_match_ignores_ids_and_room() {
    let reg = template_registry();
    let (command, fields) = reg.template("tonic").unwrap();
    for raw in [GAME_TONIC_USE, "%xt%zm%useItem%7%+%5%6%3%", "%xt%zm%useItem%-1%+%123456789%987654321%20%"] {
        assert_eq!(compare_with_template(command, fields, raw), Ok(()), "{raw}");
    }
    // What BeastQuest itself would send matches its own template.
    let ids = BagUseIds { room: 4242, item_id: 11, char_item_id: 99, qty: 1 };
    let ours = bag_use_message(command, &render_bag_use(fields, &ids).unwrap());
    assert_eq!(ours, "%xt%zm%useItem%4242%+%11%99%1%");
    assert_eq!(compare_with_template(command, fields, &ours), Ok(()));
    // A match from any room and bag turns that kind on for that build, once.
    let mut seen = VerifiedBuilds::default();
    let out = seen.observe(&reg, "tonic", Some("B2"), SendOrigin::GameClient, "%xt%zm%useItem%7%+%5%6%3%");
    assert!(matches!(&out, PassiveOutcome::Matched { changed: true, message } if message.contains("tonic is on again")), "{out:?}");
    let again = seen.observe(&reg, "tonic", Some(" B2 "), SendOrigin::GameClient, "%xt%zm%useItem%8%+%9%10%1%");
    assert!(matches!(again, PassiveOutcome::Matched { changed: false, .. }), "{again:?}");
    assert_eq!(seen.pairs(), vec![("tonic".to_string(), "B2".to_string())]);
    assert!(seen.contains("tonic", "B2") && !seen.contains("elixir", "B2"));
}

#[test]
fn passive_mismatch_stays_off() {
    let reg = template_registry();
    let (command, fields) = reg.template("tonic").unwrap();
    let long = format!("%xt%zm%useItem%31%+%20001%920001%{}%", "1".repeat(3_000));
    let cases: Vec<(&str, &str)> = vec![
        ("another command", "%xt%zm%serverUseItem%31%+%20001%920001%1%"),
        ("a field fewer", "%xt%zm%useItem%31%+%20001%920001%"),
        ("a field more", "%xt%zm%useItem%31%+%20001%920001%1%0%"),
        ("another constant", "%xt%zm%useItem%31%-%20001%920001%1%"),
        ("a name where an id goes", "%xt%zm%useItem%31%+%Fate Tonic%920001%1%"),
        ("an empty id", "%xt%zm%useItem%31%+%%920001%1%"),
        ("another zone", "%xt%zx%useItem%31%+%20001%920001%1%"),
        ("no closing mark", "%xt%zm%useItem%31%+%20001%920001%1"),
        ("not an extension message", "<msg t='sys'><body action='useItem'/></msg>"),
        ("too long", long.as_str()),
    ];
    for (what, raw) in cases {
        assert!(compare_with_template(command, fields, raw).is_err(), "{what}");
        let mut seen = VerifiedBuilds::default();
        let out = seen.observe(&reg, "tonic", Some("B2"), SendOrigin::GameClient, raw);
        assert!(
            matches!(&out, PassiveOutcome::Mismatched { changed: false, message } if message.contains("tonic stays paused")),
            "{what}: {out:?}"
        );
        let facts = BuildFacts { build: Some("B2"), reverified: &seen.pairs(), answering: &[] };
        assert!(reg.path_for("tonic", &facts).is_err(), "{what}");
    }
    // A mismatch withdraws an earlier match on the same build and leaves other builds alone.
    let mut seen = VerifiedBuilds::default();
    assert!(seen.observe(&reg, "tonic", Some("B2"), SendOrigin::GameClient, GAME_TONIC_USE).changed());
    assert!(seen.observe(&reg, "tonic", Some("B3"), SendOrigin::GameClient, GAME_TONIC_USE).changed());
    let out = seen.observe(&reg, "tonic", Some("B2"), SendOrigin::GameClient, "%xt%zm%useItem%31%-%20001%920001%1%");
    assert!(matches!(out, PassiveOutcome::Mismatched { changed: true, .. }), "{out:?}");
    assert_eq!(seen.pairs(), vec![("tonic".to_string(), "B3".to_string())]);
    // Not evidence either way: nothing changes.
    let before = seen.clone();
    for (kind, build, origin) in [
        ("tonic", Some("B4"), SendOrigin::BeastQuest),
        ("tonic", None, SendOrigin::GameClient),
        ("tonic", Some("  "), SendOrigin::GameClient),
        ("tonic", Some("B4\u{7}"), SendOrigin::GameClient),
        ("boost", Some("B4"), SendOrigin::GameClient),
        ("enhance", Some("B4"), SendOrigin::GameClient),
        ("potion", Some("B4"), SendOrigin::GameClient),
    ] {
        let out = seen.observe(&reg, kind, build, origin, GAME_TONIC_USE);
        assert!(matches!(out, PassiveOutcome::Ignored(_)), "{kind} {build:?} {origin:?}: {out:?}");
    }
    assert_eq!(seen, before);
}

#[test]
fn verified_builds_file_round_trip_and_bad_file_kept() {
    let dir = scratch("verified-file");
    let reg = template_registry();
    let mut seen = VerifiedBuilds::default();
    seen.observe(&reg, "tonic", Some("B2"), SendOrigin::GameClient, GAME_TONIC_USE);
    seen.observe(&reg, "elixir", Some("B2"), SendOrigin::GameClient, GAME_TONIC_USE);
    seen.save(&dir).unwrap();
    let loaded = VerifiedBuilds::load(&dir, "s1");
    assert!(loaded.note.is_none());
    assert_eq!(loaded.store, seen);

    let path = VerifiedBuilds::path(&dir);
    std::fs::write(&path, "{ not json").unwrap();
    let loaded = VerifiedBuilds::load(&dir, "s1");
    assert!(loaded.store.pairs().is_empty() && !loaded.store.read_only);
    let bad = dir.join("learned").join("verified-builds.bad-s1.json");
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{ not json");

    let newer = json!({"format": "beastquest-verified-builds", "version": 2, "builds": {"tonic": ["B2"]}}).to_string();
    std::fs::write(&path, &newer).unwrap();
    let loaded = VerifiedBuilds::load(&dir, "s2");
    assert!(loaded.store.read_only && loaded.store.save(&dir).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);

    // Entries that are not plain text are dropped on reading.
    let odd = json!({"format": "beastquest-verified-builds", "version": 1,
        "builds": [{"kind": "tonic", "build": "B2"}, {"kind": "tonic\n", "build": "B3"}, {"kind": "elixir", "build": ""}]})
    .to_string();
    std::fs::write(&path, odd).unwrap();
    assert_eq!(VerifiedBuilds::load(&dir, "s3").store.pairs(), vec![("tonic".to_string(), "B2".to_string())]);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- the entry, the class lookup, game text ------------------------------------------------

#[test]
fn entry_json_round_trip_keeps_every_field() {
    let v = json!({
        "kind": "tonic", "item_id": 11683, "name": "Fate Tonic", "on": true, "when": "boss",
        "boss_min_hp": 250000, "hp_below_pct": 40.0, "refresh": "timer", "refresh_secs_left": 8,
        "aura": "Fate", "reserve": 3, "keep_in_slot": false,
        "restock": {"to": 20, "shop": 2036, "map": "alchemyacademy"}, "timer_secs": 600
    });
    let e: ConsumableEntry = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(&e).unwrap(), v);
    // The design's example entry reads with its defaults.
    let example = json!({"kind": "tonic", "item_id": 0, "name": "Fate Tonic", "on": true, "when": "in_combat",
        "boss_min_hp": null, "hp_below_pct": null, "refresh": "aura", "refresh_secs_left": 5,
        "aura": null, "reserve": 3, "keep_in_slot": false, "restock": null});
    let e: ConsumableEntry = serde_json::from_value(example.clone()).unwrap();
    assert_eq!(serde_json::to_value(&e).unwrap(), example);
    let bare: ConsumableEntry = serde_json::from_value(json!({"kind": "scroll"})).unwrap();
    assert_eq!((bare.on, bare.when, bare.reserve, bare.refresh_secs_left), (false, When::InCombat, 1, 5));
    assert!(serde_json::from_value::<ConsumableEntry>(json!({"name": "no kind"})).is_err());
}

#[test]
fn class_entries_else_the_fallback() {
    let fallback = vec![entry(ConsumableKind::Potion, 1, "Felicitous Philtre")];
    let own = vec![entry(ConsumableKind::Tonic, 2, "Fate Tonic")];
    assert_eq!(entries_for_class(&own, &fallback), own.as_slice());
    assert_eq!(entries_for_class(&[], &fallback), fallback.as_slice());
}

#[test]
fn a_fallback_list_uses_the_first_held_item() {
    // The Follower's old Auto Potion list, as a fallback: one potion at a time, in order.
    let list = vec![
        entry(ConsumableKind::Potion, 15001, "Felicitous Philtre"),
        entry(ConsumableKind::Potion, 15002, "Potent Malice Potion"),
        entry(ConsumableKind::Potion, 15003, "Potent Honor Potion"),
    ];
    let mut sim = Sim::new(list);
    sim.hold(item(15002, "Potent Malice Potion", 1));
    sim.hold(item(15003, "Potent Honor Potion", 9));
    sim.run_ticks(5_000);
    // 15002 is at its reserve, so 15003 is the one used.
    assert_eq!(sim.log.first().map(|(_, id, _)| *id), Some(15003));
    assert!(sim.log.iter().all(|(_, id, _)| *id == 15003));
}

#[test]
fn a_gated_entry_does_not_hold_back_its_fallback() {
    // The first potion entry's name says tonic, so it waits for a verified tonic path; the
    // second potion of the group is the fallback and is used. The same for keep-in-slot scrolls.
    let gated = entry(ConsumableKind::Potion, 18001, "Sage Tonic");
    let real = entry(ConsumableKind::Potion, 18002, "Felicitous Philtre");
    let mut gated_keep = entry(ConsumableKind::Scroll, 18003, "Calm Elixir Scroll");
    gated_keep.keep_in_slot = true;
    let mut keep = entry(ConsumableKind::Scroll, 18004, "Scroll of Enrage");
    keep.keep_in_slot = true;
    let mut sim = Sim::new(vec![gated, real, gated_keep, keep]);
    sim.hold(item(18001, "Sage Tonic", 20));
    sim.hold(item(18002, "Felicitous Philtre", 20));
    sim.hold(item(18003, "Calm Elixir Scroll", 20));
    sim.hold(item(18004, "Scroll of Enrage", 20));
    sim.run_ticks(10_000);
    assert!(sim.log.iter().all(|(_, id, _)| *id != 18001 && *id != 18003), "{:?}", sim.log);
    assert!(sim.uses().iter().any(|(_, id, _)| *id == 18002), "{:?}", sim.log);
    assert!(sim.equips().iter().any(|(_, id, _)| *id == 18004), "{:?}", sim.log);

    // With tonics verified, the first entry is usable again and holds its group: the fallback
    // potion waits.
    let gated = entry(ConsumableKind::Potion, 18001, "Sage Tonic");
    let real = entry(ConsumableKind::Potion, 18002, "Felicitous Philtre");
    let mut sim = Sim::new(vec![gated, real]);
    sim.registry = verified_registry("B1");
    sim.hold(item(18001, "Sage Tonic", 20));
    sim.hold(item(18002, "Felicitous Philtre", 20));
    sim.run_ticks(10_000);
    assert_eq!(sim.sends.calls, vec![Act::GameCall(FAKE_FN.into(), 18001)]);
}

#[test]
fn game_text_is_plain_and_capped() {
    assert_eq!(plain_name("  Fate\u{0}Tonic\n "), "Fate Tonic");
    let long = "x".repeat(500);
    assert_eq!(plain_name(&long).chars().count(), NAME_CAP);
    let mut store = LearnedAuras::default();
    store.insert(1, &format!("{}\u{1b}[31m", "y".repeat(200)), None, 0.0);
    let got = &store.get(1).unwrap().aura;
    assert!(got.chars().count() <= NAME_CAP && !got.chars().any(char::is_control));
}

#[test]
fn texts_have_no_em_dash() {
    for text in [REGISTRY_JSON, SEED_JSON] {
        assert!(!text.contains('\u{2014}'));
        assert!(!text.to_lowercase().contains("grimlite") && !text.to_lowercase().contains("grimoire"));
    }
    for s in [
        EntryStatus::Off,
        EntryStatus::Ready,
        EntryStatus::WaitingForItem,
        EntryStatus::ReserveReached,
        EntryStatus::CountUnreadable,
        EntryStatus::OffAfterFailures,
        EntryStatus::Refused("x".into()),
    ] {
        assert!(!s.text().contains('\u{2014}'));
    }
}
