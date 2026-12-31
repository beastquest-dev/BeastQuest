//! A quest chain's buy, merge, bank, wear and rank steps against a fake game.

use super::run;
use crate::Bot;
use crate::capture::{Interceptor, MessageInfo};
use crate::commands::CommandContext;
use crate::control::permit::{IssuedBy, Rights};
use crate::engine::chain_act::{ChainAction, Part};
use crate::engine::spend::SpendBook;
use crate::engine::spend::SystemClock;
use crate::gbot::{BotCommand, BotConfig};
use crate::host::{BotError, FlashArg, FlashHost};
use crate::script_library::gate::{self, Provenance, RunGrant};
use crate::state::{GameState, PlayerSnapshot, ShopInfo, ShopItem, SimpleItem};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// What the game is asked to do, and how it answers.
struct Game {
    state: Arc<GameState>,
    calls: Mutex<Vec<(String, String)>>,
    stock: Mutex<ShopInfo>,
    on_read: Mutex<Option<Box<dyn FnOnce(&Game) + Send>>>,
    bank: Mutex<Vec<String>>,
    worn: Mutex<String>,
    /// Off: the game takes a request and does nothing.
    answers: AtomicBool,
    /// On: opening the bank brings no list.
    bank_silent: AtomicBool,
    bank_there: AtomicBool,
    /// The owner presses Stop as this call arrives.
    stop_at: Mutex<(String, Option<Arc<AtomicBool>>)>,
}

fn text(arg: &FlashArg) -> String {
    match arg {
        FlashArg::String(s) => s.clone(),
        FlashArg::Number(n) => n.to_string(),
        other => format!("{other:?}"),
    }
}

fn item(name: &str, qty: i32) -> SimpleItem {
    SimpleItem {
        name: name.into(),
        qty,
        max_stack: 1000,
        ..Default::default()
    }
}

impl Game {
    fn give(&self, name: &str, qty: i32) {
        let mut bag = self.state.inventory.write();
        match bag.iter_mut().find(|i| i.name == name) {
            Some(i) => i.qty += qty,
            None => bag.push(item(name, qty)),
        }
    }

    fn feed(&self, packet: &str) {
        let log = Arc::new(crate::log::LogBuffer::default());
        crate::game::state::StatePacketInterceptor::new(self.state.clone(), log)
            .intercept(&mut MessageInfo::new(packet), false);
    }

    /// The calls that move money or items, in order, as "name args".
    fn sent(&self) -> Vec<String> {
        const MOVES: [&str; 5] = ["buyItemQty", "buyItemQtyById", "transferToBank", "transferToInv", "equipItem"];
        self.calls
            .lock()
            .iter()
            .filter(|(name, _)| MOVES.contains(&name.as_str()))
            .map(|(name, args)| format!("{name} {args}"))
            .collect()
    }
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let words: Vec<String> = args.iter().map(text).collect();
        self.calls.lock().push((name.into(), words.join(" ")));
        let first = words.first().cloned().unwrap_or_default();
        let answers = self.answers.load(Ordering::Relaxed);
        {
            let stop = self.stop_at.lock();
            // The bank is looked at first; the stop is for the reads after the ledger.
            if stop.0 == name
                && !first.contains("bank")
                && let Some(running) = &stop.1
            {
                running.store(false, Ordering::Release);
            }
        }
        let held = |n: &str| self.state.inventory.read().iter().any(|i| i.name == n);
        let yes = match name {
            "isShopLoaded" => self
                .state
                .shop
                .read()
                .as_ref()
                .is_some_and(|s| s.id.to_string() == first),
            "loadShop" => {
                let stock = self.stock.lock().clone();
                if stock.id.to_string() == first {
                    *self.state.shop.write() = Some(stock);
                }
                true
            }
            "getGameObject" if !first.contains("bank") => {
                if let Some(f) = self.on_read.lock().take() { f(self); }
                return Ok("[]".into());
            }
            "buyItemQtyById" => {
                if answers {
                    let shop = self.state.shop.read();
                    let row = shop.as_ref().unwrap().items.iter().find(|i| {
                        i.item_id.to_string() == words[1] && i.shop_item_id.to_string() == words[2]
                    }).unwrap();
                    self.give(&row.name, first.parse().unwrap());
                    // A fresh class comes with 0 class points, which the game sends as its quantity.
                    if row.category == "Class"
                        && let Some(class) = self.state.inventory.write().iter_mut().find(|i| i.name == row.name)
                    {
                        class.qty = 0;
                        class.category = "Class".into();
                    }
                }
                true
            }
            "buyItemQty" => {
                if answers {
                    self.give(&first, words[1].parse().unwrap());
                }
                true
            }
            "callGameFunction0" if first == "getBank" => {
                let quiet = self.bank_silent.load(Ordering::Acquire);
                self.bank_there.store(!quiet, Ordering::Release);
                true
            }
            "getGameObject" if first == "world.myAvatar.bank" => {
                let there = self.bank_there.load(Ordering::Acquire);
                return Ok(if there { "[]" } else { "null" }.into());
            }
            "getGameObject" if first == "world.bankinfo.BankArray" => {
                let items: Vec<String> = self
                    .bank
                    .lock()
                    .iter()
                    .map(|n| {
                        format!(r#"{{"ItemID":9,"sName":"{n}","iQty":1,"iStk":1,"CharItemID":9}}"#)
                    })
                    .collect();
                return Ok(format!("[{}]", items.join(",")));
            }
            "transferToBank" => {
                if answers {
                    self.state.inventory.write().retain(|i| i.name != first);
                    self.bank.lock().push(first.clone());
                    self.state.bank.write().push(item(&first, 1));
                }
                true
            }
            "transferToInv" => {
                if answers {
                    self.bank.lock().retain(|n| *n != first);
                    self.state.bank.write().retain(|i| i.name != first);
                    self.give(&first, 1);
                }
                true
            }
            "hasItem" => held(&first),
            "isEquipped" => *self.worn.lock() == first,
            "equipItem" => {
                if answers {
                    *self.worn.lock() = first;
                }
                true
            }
            _ => true,
        };
        Ok(yes.to_string())
    }
}

/// A logged-in player, a shop 5 selling one Potion for 100 gold, and a book of its own.
struct Rig {
    bot: Arc<Bot>,
    game: Arc<Game>,
    book: SpendBook,
    dir: std::path::PathBuf,
    config: BotConfig,
    running: Arc<AtomicBool>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.bot.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn potion() -> ShopItem {
    ShopItem {
        item_id: 77,
        shop_item_id: 99,
        name: "Potion".into(),
        cost: 100,
        qty: 1,
        max_stack: 1000,
        ..Default::default()
    }
}

impl Rig {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bq-chain-shop-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let bot = Bot::new();
        let game = Arc::new(Game {
            state: bot.state.clone(),
            calls: Mutex::default(),
            on_read: Mutex::default(),
            stock: Mutex::new(ShopInfo {
                id: 5,
                name: "Shop".into(),
                items: vec![potion()],
            }),
            bank: Mutex::default(),
            worn: Mutex::default(),
            answers: AtomicBool::new(true),
            stop_at: Mutex::default(),
            bank_silent: AtomicBool::new(false),
            bank_there: AtomicBool::new(false),
        });
        // Every real bag holds at least the worn class; an empty one means it was never sent.
        game.give("Rogue", 1);
        bot.set_host(game.clone());
        let rig = Self {
            book: SpendBook::open(dir.join("book"), Arc::new(SystemClock)),
            bot,
            game,
            dir,
            config: BotConfig::default(),
            running: Arc::new(AtomicBool::new(true)),
        };
        rig.player(|_| {});
        rig
    }

    fn player(&self, edit: impl FnOnce(&mut PlayerSnapshot)) {
        let mut p = PlayerSnapshot {
            logged_in: true,
            alive: true,
            hp: 100,
            max_hp: 100,
            state: 1,
            level: 20,
            gold: 1000,
            username: "Hero".into(),
            map: "town".into(),
            ..Default::default()
        };
        edit(&mut p);
        self.bot.state.update_player(p);
    }

    fn sells(&self, edit: impl FnOnce(&mut ShopItem)) {
        edit(&mut self.game.stock.lock().items[0]);
    }

    fn grant(&self) -> Arc<RunGrant> {
        gate::check(&Provenance::Owner, "test", &self.dir.join("state.json"))
            .unwrap()
            .start("run-7", "Hero", IssuedBy::Owner, Rights::NONE)
            .unwrap()
    }

    /// Runs one action as step 1 and returns the next step.
    fn act_with(&mut self, action: &ChainAction, mut grant: Option<Arc<RunGrant>>) -> usize {
        let flash = self.bot.flash().unwrap();
        let mut vars = Default::default();
        let mut cursor = Default::default();
        let mut set = Default::default();
        let mut stack = Default::default();
        let mut here = Default::default();
        self.running.store(true, Ordering::Release);
        let ctx = CommandContext {
            bot: &self.bot,
            flash: &flash,
            config: &mut self.config,
            idx: 0,
            vars: &mut vars,
            skill_cursor: &mut cursor,
            active_skill_set: &mut set,
            call_stack: &mut stack,
            grant: grant.as_mut(),
            current_bot_dir: &mut here,
            running: &self.running,
            username: "Hero".into(),
        };
        run(&ctx, action, &self.book)
    }

    fn act(&mut self, action: &ChainAction) {
        let grant = self.grant();
        self.act_with(action, Some(grant));
    }

    fn log(&self) -> String {
        self.bot.logs.script_lines().join("\n")
    }

    fn ledger(&self) -> String {
        let Ok(files) = std::fs::read_dir(self.dir.join("book/ledger")) else {
            return String::new();
        };
        files
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().starts_with("spend-"))
            .map(|f| std::fs::read_to_string(f.path()).unwrap())
            .collect()
    }
}

fn buy(count: u32) -> ChainAction {
    ChainAction::Buy {
        shop: 5,
        item: "Potion".into(),
        count,
        ac: false,
        price: Some(100),
    }
}

fn merge(need: u32) -> ChainAction {
    ChainAction::Merge {
        shop: 5,
        item: "Potion".into(),
        count: 1,
        eats: vec![Part {
            item: "Herb".into(),
            count: need,
        }],
        ac: false,
        price: None,
    }
}

fn bank_in() -> ChainAction {
    ChainAction::BankIn {
        item: "Sword".into(),
        count: None,
    }
}

fn bank_out() -> ChainAction {
    ChainAction::BankOut {
        item: "Sword".into(),
        count: None,
    }
}

fn wear() -> ChainAction {
    ChainAction::Wear {
        item: "Mage".into(),
    }
}

#[test]
fn a_purchase_is_logged_with_its_run_and_not_made_twice() {
    let mut rig = Rig::new();
    rig.act(&buy(3));
    rig.act(&buy(3));
    assert_eq!(rig.game.sent(), ["buyItemQtyById 3 77 99"]);
    assert!(rig.log().contains("Got 3 Potion."), "{}", rig.log());
    let ledger = rig.ledger();
    for has in [r#""run":"run-7""#, r#""item":"Potion""#, "town"] {
        assert!(ledger.contains(has), "{has} in {ledger}");
    }
}

#[test]
fn a_banked_item_is_owned_already() {
    let mut rig = Rig::new();
    rig.game.bank.lock().push("Potion".into());
    rig.act(&buy(1));
    assert_eq!(rig.game.sent(), [""; 0]);
    assert!(rig.log().contains("in the bank"), "{}", rig.log());
}

#[test]
fn a_merge_needs_what_it_eats() {
    let mut rig = Rig::new();
    rig.game.give("Herb", 1);
    rig.act(&merge(2));
    assert!(
        rig.log()
            .contains("The merge needs 2 Herb in your bag. You have 1."),
        "{}",
        rig.log()
    );
    assert_eq!(rig.game.sent(), [""; 0]);
    rig.game.give("Herb", 1);
    rig.act(&merge(2));
    assert_eq!(rig.game.sent(), ["buyItemQtyById 1 77 99"]);
}

#[test]
fn every_purchase_refusal_says_why_and_sends_nothing() {
    type Setup = fn(&Rig);
    let cases: [(Setup, &str); 8] = [
        (
            |r| r.sells(|i| i.cost = 101),
            "now costs 101 gold, more than the 100 listed",
        ),
        (
            |r| r.sells(|i| i.ac = true),
            "prices Potion in ACs, not gold",
        ),
        (
            |r| r.sells(|i| i.level = 30),
            "needs level 30. You are level 20.",
        ),
        (|r| r.sells(|i| i.member = true), "needs a membership"),
        (|r| r.player(|p| p.gold = 99), "Not enough gold"),
        (
            |r| r.sells(|i| i.name = "Tonic".into()),
            "Shop 5 does not sell Potion.",
        ),
        (|r| r.game.stock.lock().id = 6, "did not open shop 5"),
        (
            |r| {
                r.game.feed(r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"initUserData","uid":7,"data":{"strUsername":"Hero","iBagSlots":1}}}}"#)
            },
            "Your bag is full",
        ),
    ];
    for (setup, why) in cases {
        let mut rig = Rig::new();
        if why == "Your bag is full" {
            rig.game.give("Rock", 1);
        }
        setup(&rig);
        if why == "Your bag is full" {
            rig.player(|_| {});
        }
        rig.act(&buy(1));
        assert!(rig.log().contains(why), "{why}: {}", rig.log());
        assert_eq!(rig.game.sent(), [""; 0], "{why}");
        assert!(!rig.running.load(Ordering::Acquire), "{why} ends the run");
    }
}

#[test]
fn a_purchase_needs_an_approved_run() {
    let mut rig = Rig::new();
    rig.act_with(&buy(1), None);
    assert!(rig.log().contains("approved run"), "{}", rig.log());
    assert_eq!(rig.game.sent(), [""; 0]);
}

#[test]
fn a_purchase_counts_only_when_the_item_arrives() {
    let mut rig = Rig::new();
    rig.game.answers.store(false, Ordering::Relaxed);
    rig.act(&buy(1));
    assert!(
        rig.log().contains("did not put Potion in your bag"),
        "{}",
        rig.log()
    );
    assert!(!rig.running.load(Ordering::Acquire));
    assert!(!rig.log().contains("Got 1"));
}

#[test]
fn stop_before_the_purchase_sends_nothing() {
    let mut rig = Rig::new();
    *rig.game.stop_at.lock() = ("loadShop".into(), Some(rig.running.clone()));
    rig.act(&buy(1));
    assert_eq!(rig.game.sent(), [""; 0]);
    assert!(
        !rig.log().contains("Stopped:"),
        "the owner's stop keeps its own ending: {}",
        rig.log()
    );
}

#[test]
fn bank_and_wear_steps_move_once() {
    let mut rig = Rig::new();
    rig.game.give("Sword", 1);
    rig.act(&bank_in());
    rig.act(&bank_in());
    rig.act(&bank_out());
    rig.act(&bank_out());
    rig.game.give("Mage", 1);
    rig.act(&wear());
    rig.act(&wear());
    assert_eq!(
        rig.game.sent(),
        [
            "transferToBank Sword",
            "transferToInv Sword",
            "equipItem Mage"
        ]
    );
    assert!(!rig.log().contains("Stopped:"), "{}", rig.log());
}

#[test]
fn bank_and_wear_refusals() {
    let cases = [
        (bank_in(), "Sword is not in your bag."),
        (bank_out(), "Sword is not in your bank."),
        (wear(), "so it cannot be worn"),
        (
            ChainAction::RankAgain {
                rank: 10,
                label: "x".into(),
            },
            "No class is worn",
        ),
    ];
    for (action, why) in cases {
        let mut rig = Rig::new();
        rig.act(&action);
        assert!(rig.log().contains(why), "{why}: {}", rig.log());
        assert_eq!(rig.game.sent(), [""; 0]);
    }
}

#[test]
fn rank_goes_back_to_the_hunt_until_reached() {
    let mut rig = Rig::new();
    rig.config.commands = vec![
        BotCommand::Label { name: "a".into() },
        BotCommand::Label { name: "b".into() },
        BotCommand::Label { name: "c".into() },
        BotCommand::Label {
            name: "hunt".into(),
        },
    ];
    let again = ChainAction::RankAgain {
        rank: 5,
        label: "hunt".into(),
    };
    rig.player(|p| {
        p.class_name = "Mage".into();
        p.class_rank = 4;
    });
    let grant = rig.grant();
    assert_eq!(rig.act_with(&again, Some(grant)), 3, "back to the hunt");
    rig.player(|p| {
        p.class_name = "Mage".into();
        p.class_rank = 5;
    });
    let grant = rig.grant();
    assert_eq!(rig.act_with(&again, Some(grant)), 1);
}

const CHAIN: &str = r#"{"format":"beastquest-chain","version":2,"name":"kit","steps":[
 {"map":"town","action":{"kind":"buy","shop":5,"item":"Potion","count":2,"price":100}},
 {"action":{"kind":"bank_in","item":"Potion"}},
 {"action":{"kind":"bank_out","item":"Potion"}}]}"#;

fn compiled(text: &str) -> crate::script_library::chain::CompiledChain {
    crate::script_library::chain::QuestChain::parse(text)
        .unwrap()
        .compile()
        .unwrap()
}

#[test]
fn the_list_shown_before_a_run_is_what_gets_sent() {
    let chain = compiled(CHAIN);
    let listed = crate::engine::chain_act::listing(&chain.config.commands);
    let shown: Vec<_> = listed
        .iter()
        .map(|(_, l)| (l.item.to_string(), l.count, l.shop))
        .collect();
    assert_eq!(
        shown,
        [
            ("Potion".into(), Some(2), Some(5)),
            ("Potion".into(), None, None),
            ("Potion".into(), None, None)
        ]
    );
    let mut rig = Rig::new();
    for c in &chain.config.commands {
        if let BotCommand::ChainAct { action } = c {
            rig.act(action);
        }
    }
    assert_eq!(
        rig.game.sent(),
        [
            "buyItemQtyById 2 77 99",
            "transferToBank Potion",
            "transferToInv Potion"
        ]
    );
}

#[test]
fn a_run_without_the_rights_or_the_ac_allowance_is_refused_before_it_starts() {
    let rig = Rig::new();
    let commands = compiled(CHAIN).config.commands;
    assert_eq!(rig.grant().refuse_moves(&commands, "Hero", 0), Ok(()));
    let unstarted = gate::check(&Provenance::Owner, "test", &rig.dir.join("state.json")).unwrap();
    let why = unstarted.refuse_moves(&commands, "Hero", 0).unwrap_err();
    assert!(why.contains("not allowed to"), "{why}");

    let gems = compiled(&CHAIN.replace(r#""price":100"#, r#""price":100,"ac":true"#))
        .config
        .commands;
    for allowance in [0, 199] {
        let why = rig
            .grant()
            .refuse_moves(&gems, "Hero", allowance)
            .unwrap_err();
        assert!(why.contains("AC allowance"), "{why}");
    }
    assert_eq!(rig.grant().refuse_moves(&gems, "Hero", 200), Ok(()));
}

#[test]
fn chain_steps_stay_out_of_gbot_files_and_old_chains() {
    let chain = compiled(CHAIN);
    let why = chain.config.to_gbot_json().unwrap_err().to_string();
    assert!(why.contains("cannot be saved as a .gbot file"), "{why}");
    let smuggled = BotConfig::from_gbot_json(&chain.to_gbot_json());
    assert!(!smuggled.is_ok_and(|c| c.has_chain_steps()));

    let old = crate::script_library::chain::QuestChain::parse(
        &CHAIN.replace(r#""version":2"#, r#""version":1"#),
    );
    let why = old.unwrap().compile().unwrap_err();
    assert!(why.contains("\"version\": 2"), "{why}");
}

#[test]
fn the_review_before_a_run_lists_every_buy_and_bank_move() {
    let report = crate::script_library::chain::analyze_chain_text(CHAIN);
    assert_eq!(report.parse_error, None);
    let lines: Vec<String> = report.trades.iter().map(|t| t.what.clone()).collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines[0].contains("Buy Potion until you own 2, bag and bank together, at shop 5 (100 gold each purchase)"), "{lines:?}");
    assert!(lines[1].contains("Potion") && lines[2].contains("Potion"), "{lines:?}");
}

#[test]
fn a_farm_loop_cannot_spend_more_acs_than_it_was_allowed() {
    let mut rig = Rig::new();
    rig.player(|p| p.coins = 1000);
    rig.sells(|i| i.ac = true);
    let mut action = buy(1);
    if let ChainAction::Buy { ac, .. } = &mut action {
        *ac = true;
    }
    let grant = rig.grant();
    let commands = [BotCommand::ChainAct {
        action: action.clone(),
    }];
    grant.refuse_moves(&commands, "Hero", 200).unwrap();
    for _ in 0..5 {
        rig.act_with(&action, Some(grant.clone()));
        // A later merge uses the item up, so the next pass wants it again.
        rig.game.state.inventory.write().retain(|i| i.name != "Potion");
    }
    assert_eq!(rig.game.sent(), ["buyItemQtyById 1 77 99", "buyItemQtyById 1 77 99"]);
    assert!(rig.log().contains("of its allowance left"), "{}", rig.log());
}

#[test]
fn acs_are_counted_when_the_answer_never_comes() {
    let mut rig = Rig::new();
    rig.player(|p| p.coins = 1000);
    rig.sells(|i| i.ac = true);
    rig.game.answers.store(false, Ordering::Release);
    let mut action = buy(1);
    if let ChainAction::Buy { ac, .. } = &mut action {
        *ac = true;
    }
    let grant = rig.grant();
    let commands = [BotCommand::ChainAct {
        action: action.clone(),
    }];
    grant.refuse_moves(&commands, "Hero", 100).unwrap();
    rig.act_with(&action, Some(grant.clone()));
    assert_eq!(grant.acs_left(), 0);
}

#[test]
fn nothing_moves_when_the_bank_list_does_not_come() {
    let mut rig = Rig::new();
    rig.game.give("Sword", 1);
    rig.game.bank_silent.store(true, Ordering::Release);
    for action in [buy(1), merge(1), bank_in(), bank_out()] {
        rig.act(&action);
    }
    assert_eq!(rig.game.sent(), Vec::<String>::new());
    assert!(rig.log().contains("did not send your bank list"), "{}", rig.log());
}

#[test]
fn nothing_moves_when_the_bag_was_never_read() {
    let mut rig = Rig::new();
    rig.game.state.inventory.write().clear();
    for action in [buy(1), merge(1), bank_in(), bank_out()] {
        rig.act(&action);
    }
    assert_eq!(rig.game.sent(), Vec::<String>::new());
    assert!(rig.log().contains("has not sent your bag yet"), "{}", rig.log());
}

#[test]
fn a_move_in_the_farm_section_says_it_comes_round_again() {
    for (passes, note) in [(0, ", each pass"), (3, ", up to 3 times")] {
        let text = format!(
            r#"{{"format":"beastquest-chain","version":2,"name":"farm","farm":{{"passes":{passes},
            "steps":[{{"map":"town","action":{{"kind":"buy","shop":5,"item":"Potion","count":1}}}}]}}}}"#
        );
        let report = crate::script_library::chain::analyze_chain_text(&text);
        assert_eq!(report.parse_error, None);
        assert!(report.trades[0].what.ends_with(note), "{:?}", report.trades);
        assert!(
            report.flags.iter().any(|f| f.reason.contains(note)),
            "{:?}",
            report.flags
        );
    }
}

fn need(count: u32, temp: bool) -> ChainAction {
    ChainAction::Need {
        item: "Old Key".into(),
        count,
        temp,
        map: "tower".into(),
    }
}

#[test]
fn need_passes_with_the_item_and_asks_the_game_for_nothing() {
    let mut rig = Rig::new();
    rig.game.give("Old Key", 2);
    assert_eq!(rig.act_with(&need(2, false), None), 1);
    assert!(rig.running.load(Ordering::Acquire));
    *rig.bot.state.temp_inventory.write() = vec![item("Old Key", 3)];
    rig.game.state.inventory.write().retain(|i| i.name != "Old Key");
    rig.act_with(&need(3, true), None);
    assert!(rig.running.load(Ordering::Acquire));
    assert!(rig.game.calls.lock().is_empty());
}

#[test]
fn need_stops_the_run_and_names_the_item_and_the_map() {
    let mut rig = Rig::new();
    rig.game.give("Old Key", 1);
    rig.act_with(&need(2, false), None);
    assert!(!rig.running.load(Ordering::Acquire));
    let log = rig.log();
    assert!(log.contains("Stopped: Step 1: The map tower gave 1 of 2 Old Key."), "{log}");
    assert!(rig.game.calls.lock().is_empty());
}

#[test]
fn need_waits_for_an_item_that_comes_late() {
    let mut rig = Rig::new();
    let game = rig.game.clone();
    let late = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        game.give("Old Key", 1);
    });
    rig.act_with(&need(1, false), None);
    late.join().unwrap();
    assert!(rig.running.load(Ordering::Acquire));
}

fn click() -> ChainAction {
    ChainAction::Click { id: 77, item: "Old Key".into(), temp: false }
}

#[test]
fn a_click_waits_for_an_item_that_comes_late() {
    let mut rig = Rig::new();
    rig.game.give("Old Key", 1);
    let game = rig.game.clone();
    // Later than the pause every map click has.
    let late = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(2_300));
        game.give("Old Key", 1);
    });
    rig.act_with(&click(), None);
    assert_eq!(rig.bot.state.item_qty(0, "Old Key", false), 2);
    late.join().unwrap();
    assert_eq!(*rig.game.calls.lock(), vec![("getMapItem".to_string(), "77".to_string())]);
}

#[test]
fn a_click_without_an_answer_goes_on_and_stop_ends_the_wait() {
    let mut rig = Rig::new();
    assert_eq!(rig.act_with(&click(), None), 1);
    assert!(rig.running.load(Ordering::Acquire));
    let running = rig.running.clone();
    let stop = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        running.store(false, Ordering::Release);
    });
    let begun = std::time::Instant::now();
    rig.act_with(&click(), None);
    stop.join().unwrap();
    assert!(begun.elapsed() < std::time::Duration::from_millis(1_500), "{:?}", begun.elapsed());
}

#[test]
fn a_chain_file_cannot_write_the_compilers_own_steps() {
    for action in [
        r#"{"kind":"click","id":7,"item":"Old Key","temp":false}"#,
        r#"{"kind":"stand","cell":"r2","pad":"Left"}"#,
        r#"{"kind":"need","item":"Old Key","count":1,"temp":false,"map":"town"}"#,
    ] {
        let text = format!(
            r#"{{"format":"beastquest-chain","version":2,"name":"x","steps":[{{"map":"town","action":{action}}}]}}"#
        );
        let why = crate::script_library::chain::analyze_chain_text(&text).parse_error;
        assert!(why.as_deref().is_some_and(|w| w.contains("not one a chain can write")), "{why:?}");
    }
}

#[test]
fn a_free_merge_the_game_marks_as_an_ac_item_is_made() {
    let mut r = Rig::new();
    r.sells(|i| {
        i.cost = 0;
        i.ac = true;
    });
    r.game.give("Herb", 2);
    r.act(&merge(2));
    assert_eq!(r.game.sent(), ["buyItemQtyById 1 77 99"], "{}", r.log());
}

#[test]
fn round1_exact_listing_or_no_send() {
    let mut r = Rig::new();
    r.game.stock.lock().items.insert(
        0,
        ShopItem {
            ac: true,
            shop_item_id: 66,
            ..potion()
        },
    );
    r.act(&buy(1));
    assert_eq!(r.game.sent(), ["buyItemQtyById 1 77 99"]);
    for missing in [true, false] {
        let mut r = Rig::new();
        if missing {
            r.sells(|i| i.shop_item_id = 0);
        } else {
            r.game.stock.lock().items.push(ShopItem {
                shop_item_id: 66,
                ..potion()
            });
        }
        r.act(&buy(1));
        assert!(r.game.sent().is_empty());
    }
}

#[test]
fn round1_shop_swap_after_ledger_refuses_the_send() {
    for change in 0..5 {
        let mut r = Rig::new();
        *r.game.on_read.lock() = Some(Box::new(move |game| {
            let mut shop = game.state.shop.write();
            let s = shop.as_mut().unwrap();
            match change {
                0 => s.id += 1,
                1 => s.items[0].cost += 1,
                2 => s.items[0].ac = true,
                3 => s.items[0].item_id += 1,
                _ => s.items[0].shop_item_id += 1,
            }
        }));
        r.act(&buy(1));
        assert!(r.game.sent().is_empty());
        assert!(r.ledger().contains(r#""sent":false"#));
    }
}

#[test]
fn round1_stop_after_ledger_never_spends() {
    let mut r = Rig::new();
    r.sells(|i| i.ac = true);
    r.player(|p| p.coins = 100);
    let mut a = buy(1);
    if let ChainAction::Buy { ac, .. } = &mut a {
        *ac = true;
    }
    let grant = r.grant();
    grant
        .refuse_moves(&[BotCommand::ChainAct { action: a.clone() }], "Hero", 100)
        .unwrap();
    *r.game.stop_at.lock() = ("getGameObject".into(), Some(r.running.clone()));
    r.act_with(&a, Some(grant.clone()));
    assert!(r.game.sent().is_empty());
    assert_eq!(grant.acs_left(), 100);
    assert!(r.ledger().contains(r#""sent":false"#));
}

#[test]
fn round1_equipping_a_part_after_review_blocks_the_merge() {
    let mut r = Rig::new();
    r.game.give("Herb", 2);
    *r.game.on_read.lock() = Some(Box::new(|game| {
        game.state.inventory.write()[1].equipped = true
    }));
    r.act(&merge(2));
    assert!(r.game.sent().is_empty());
}

#[test]
fn round1_account_permit_and_allowance_are_live_at_send() {
    for change in 0..3 {
        let mut r = Rig::new();
        r.sells(|i| i.ac = true);
        r.player(|p| p.coins = 100);
        let mut a = buy(1);
        if let ChainAction::Buy { ac, .. } = &mut a {
            *ac = true;
        }
        let grant = r.grant();
        grant
            .refuse_moves(&[BotCommand::ChainAct { action: a.clone() }], "Hero", 100)
            .unwrap();
        let late = grant.clone();
        *r.game.on_read.lock() = Some(Box::new(move |game| match change {
            0 => {
                let mut p = game.state.snapshot();
                p.username = "Other".into();
                game.state.update_player(p);
            }
            1 => late.permit().unwrap().end(),
            _ => late.acs_sent(1),
        }));
        r.act_with(&a, Some(grant.clone()));
        assert!(r.game.sent().is_empty());
        assert_eq!(grant.acs_left(), if change == 2 { 99 } else { 100 });
        assert!(r.ledger().contains(r#""sent":false"#));
    }
}

fn class(name: &str) -> SimpleItem {
    SimpleItem { name: name.into(), qty: 0, category: "Class".into(), ..Default::default() }
}

fn buy_class() -> ChainAction {
    ChainAction::Buy { shop: 5, item: "Fighter".into(), count: 1, ac: false, price: Some(100) }
}

/// W2 P1-2: a class is owned when it is there, though its quantity (class points) is 0.
#[test]
fn a_class_with_no_class_points_is_owned() {
    assert!(crate::aio::classes::owns(&[class("Fighter")], "fighter"));
    assert!(!crate::aio::classes::owns(&[item("Fighter", 1)], "Fighter"), "only a class");

    let mut rig = Rig::new();
    rig.sells(|i| {
        i.name = "Fighter".into();
        i.category = "Class".into();
    });
    rig.act(&buy_class());
    assert_eq!(rig.game.sent(), ["buyItemQtyById 1 77 99"]);
    assert!(rig.log().contains("Got 1 Fighter."), "{}", rig.log());
    assert!(rig.running.load(Ordering::Acquire), "the purchase is confirmed and the run goes on");
    assert!(rig.ledger().contains(r#""verified":true"#), "{}", rig.ledger());
    rig.act(&buy_class());
    assert_eq!(rig.game.sent().len(), 1, "not bought twice");
    assert!(rig.log().contains("Already have 1 Fighter"), "{}", rig.log());

    // A merge may use it up.
    let mut merge = Rig::new();
    merge.bot.state.inventory.write().push(class("Fighter"));
    let eats = vec![Part { item: "Fighter".into(), count: 1 }];
    merge.act(&ChainAction::Merge { shop: 5, item: "Potion".into(), count: 1, eats, ac: false, price: None });
    assert_eq!(merge.game.sent(), ["buyItemQtyById 1 77 99"], "{}", merge.log());
}
