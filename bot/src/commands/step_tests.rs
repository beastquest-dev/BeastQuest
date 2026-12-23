//! Imported Grimoire steps, from the file and its approval through the real runner.
use crate::Bot;
use crate::capture::PacketSink;
use crate::gbot::BotConfig;
use crate::host::{BotError, FlashArg, FlashHost};
use crate::script_library::{
    census, gate,
    risk::{self, RiskKind},
    state::ScriptsState,
};
use crate::state::PlayerSnapshot;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn script(steps: &[Value]) -> String {
    json!({"BotDelay":50,"Commands":{"$values":steps}}).to_string()
}

fn imported_steps() -> Vec<Value> {
    vec![
        json!({"$type":"Misc.CmdPacket2, Grimoire","Packet":"hello","Client":true,"Delay":"21"}),
        json!({"$type":"Item.CmdPacketlist2, Grimoire","Type":1,"Packet":"ping","Delay":2}),
        json!({"$type":"Misc.CmdBackgroundPacket, Grimoire","Packet":"ignore"}),
        json!({"$type":"Misc.Statements.CmdTargetAuraIsActive, Grimoire","Value1":"Fire","Tag":"Target Aura"}),
        json!({"$type":"Item.CmdBankSwap, Grimoire","BankItemName":"Bow","InventoryItemName":"Axe"}),
        json!({"$type":"Misc.CmdToggleProvokeInMap, Grimoire","Set":true}),
        json!({"$type":"Misc.CmdLoadMapSwf, Grimoire","Name":"path/map.swf"}),
        json!({"$type":"Item.CmdBuy2, Grimoire","ItemName":"Sword","ShopId":"[id]"}),
        json!({"$type":"Item.CmdLoad2, Grimoire","ShopId":"[id]"}),
    ]
}

#[test]
fn nine_steps_round_trip_and_preview_with_their_risks() {
    let mut steps = imported_steps();
    for step in &mut steps {
        step["Extra"] = json!({"keep":true});
    }
    let raw = script(&steps);
    let cfg = BotConfig::from_gbot_json(&raw).unwrap();
    assert!(cfg.commands.iter().all(|step| step.imported().is_some()));
    assert!(census::unsupported_in(&cfg).is_empty());
    let saved: Value = serde_json::from_str(&cfg.to_gbot_json().unwrap()).unwrap();
    assert_eq!(saved["Commands"]["$values"], json!(steps));
    let report = risk::analyze_gbot_text(&raw);
    assert_eq!(report.steps.len(), 9);
    assert!(report.unsupported.is_empty());
    for (i, word) in [
        "client",
        "500 ms",
        "does nothing",
        "Fire",
        "Axe",
        "does nothing",
        "path/map.swf",
        "Sword",
        "[id]",
    ]
    .iter()
    .enumerate()
    {
        assert!(report.steps[i].contains(word), "{}", report.steps[i]);
        assert!(!cfg.commands[i].to_string().contains("Unsupported"));
    }
    use RiskKind::*;
    let flags: Vec<_> = report
        .flags
        .iter()
        .map(|f| (f.step.unwrap(), f.kind))
        .collect();
    assert_eq!(
        flags,
        [
            (1, RawPacket),
            (2, RawPacket),
            (5, Bank),
            (8, Buy),
            (9, ShopLoad)
        ]
    );
    assert_eq!(report.trades.len(), 3);
    for index in [4, 7, 8] {
        assert!(gate::trade_refusal(&cfg.commands[index], None, index + 1).is_some());
    }
}

#[test]
fn equip_set_preview_explains_the_missing_file() {
    let step = json!({"$type":"Item.CmdEquipSet, Grimoire","ItemName":"Set A"});
    let raw = script(std::slice::from_ref(&step));
    let report = risk::analyze_gbot_text(&raw);
    assert_eq!(report.unsupported["CmdEquipSet"], 1);
    let reason = &report.flags[0].reason;
    for phrase in [
        "CmdEquipSet",
        "equipment set file",
        "original client's own folder",
        "no script",
    ] {
        assert!(reason.contains(phrase), "{reason}");
    }
    let cfg = BotConfig::from_gbot_json(&raw).unwrap();
    assert_eq!(cfg.commands[0].to_gbot_value(), step);
    assert_eq!(census::unsupported_in(&cfg)["CmdEquipSet"], 1);
}

#[derive(Default)]
struct Game {
    calls: Mutex<Vec<(String, Vec<FlashArg>)>>,
    packets: Mutex<Vec<(Instant, bool, String)>>,
    polls: AtomicUsize,
}

impl Game {
    fn record(&self, client: bool, bytes: Vec<u8>) -> Result<(), String> {
        let packet = String::from_utf8(bytes).unwrap();
        self.packets
            .lock()
            .push((Instant::now(), client, packet.trim_end_matches('\0').into()));
        Ok(())
    }

    fn args(&self, name: &str) -> Vec<Vec<FlashArg>> {
        self.calls
            .lock()
            .iter()
            .filter(|(call, _)| call == name)
            .map(|(_, args)| args.clone())
            .collect()
    }
}

impl PacketSink for Game {
    fn send_to_server(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.record(false, bytes)
    }
    fn send_to_client(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.record(true, bytes)
    }
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        self.calls.lock().push((name.into(), args.to_vec()));
        use FlashArg::*;
        Ok(match (name, args) {
            ("getAurasValue", [Bool(false), String(aura)]) if aura == "Fire" => "1",
            ("getAurasValue", _) => "0",
            ("getGameObject", [String(p)]) if p == "world.myAvatar.items" => r#"[{"sName":"Axe"}]"#,
            ("getGameObject", [String(p)]) if p == "world.bankinfo.items" => r#"[{"sName":"Bow"}]"#,
            ("hasItem", [String(s), ..])
                if s == "Bow" && self.polls.fetch_add(1, Ordering::Relaxed) > 0 =>
            {
                "true"
            }
            ("hasBankItem", [String(s), ..]) if s == "Axe" => "true",
            // The game never takes this one out of the bag.
            ("hasItem", [String(s), ..]) if s == "Stubborn Junk" => "true",
            ("isShopLoaded", _) if !self.args("loadShop").is_empty() => "true",
            _ => "",
        }
        .into())
    }
}

struct Run {
    bot: Arc<Bot>,
    game: Arc<Game>,
    dir: std::path::PathBuf,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.bot.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn until(ready: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < end, "timed out waiting for the test game");
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Run {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "bq-steps-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        let bot = Bot::new();
        let game = Arc::new(Game::default());
        bot.set_host(game.clone());
        bot.capture.set_sink(game.clone());
        bot.set_scripts_state_path(Some(dir.join("state.json")));
        bot.state.update_player(PlayerSnapshot {
            logged_in: true,
            alive: true,
            hp: 100,
            max_hp: 100,
            state: 1,
            username: "Hero".into(),
            map: "town".into(),
            ..Default::default()
        });
        *bot.state.room_id.write() = 17;
        *bot.state.room_number.write() = "42".into();
        Self { bot, game, dir }
    }

    fn start(&self, steps: &[Value], trade: bool) {
        let raw = script(steps);
        self.bot.load_gbot_str("steps.gbot", &raw).unwrap();
        let key = risk::analyze_gbot_text(&raw).approval_key;
        let mut state = ScriptsState::new_empty();
        if trade {
            state.grant_trade(&key);
        } else {
            state.approve(&key);
        }
        state.save(&self.dir.join("state.json")).unwrap();
        self.bot.try_start_bot().unwrap();
    }

    fn finish(&self) {
        until(|| !self.bot.runner.is_running());
    }

    fn log(&self) -> String {
        self.bot.logs.script_lines().join("\n")
    }
}

#[test]
fn packet2_expands_every_placeholder_and_waits_after_sending() {
    let mut numbers = [0, 98_998].into_iter();
    assert_eq!(
        super::misc::randomize_room_numbers("é1e21a%1e7%1e", || numbers.next().unwrap()),
        "é1001a%99999%1e"
    );
    let run = Run::new();
    run.start(&[
        set("word", "hello"),
        json!({"$type":"CmdPacket2","Packet":"[word]%{ROOM_ID}%{ROOM_NUMBER}%PLAYERNAME%{GETMAP}%1e8","Delay":150}),
        json!({"$type":"CmdPacket2","Packet":"received","Client":true}),
        stop()
    ], false);
    run.finish();
    let packets = run.game.packets.lock();
    assert_eq!(packets.len(), 2);
    assert!(!packets[0].1);
    let room = packets[0]
        .2
        .strip_prefix("hello%17%42%Hero%town%")
        .unwrap()
        .parse::<u32>()
        .unwrap();
    assert!((1001..=99999).contains(&room));
    assert!(packets[1].1);
    assert_eq!(packets[1].2, "received");
    assert!(packets[1].0.duration_since(packets[0].0) >= Duration::from_millis(150));
}

fn repeat(mode: i32, packet: &str, delay: u64) -> Value {
    json!({"$type":"CmdPacketlist2","Packet":packet,"Type":mode,"Delay":delay})
}

#[test]
fn repeating_packets_obey_the_floor_across_replacement_and_owner_stop() {
    let run = Run::new();
    run.start(
        &[
            set("word", "again"),
            repeat(1, "once", 1),
            json!({"$type":"CmdDelay","Delay":100}),
            repeat(1, "[word]", 1),
            json!({"$type":"CmdDelay","Delay":10000}),
            stop(),
        ],
        false,
    );
    until(|| run.game.packets.lock().len() >= 3);
    run.bot.stop_bot();
    let count = run.game.packets.lock().len();
    std::thread::sleep(Duration::from_millis(600));
    let sent = run.game.packets.lock();
    assert_eq!(sent.len(), count);
    assert_eq!(sent[0].2, "once");
    assert!(
        sent.iter()
            .skip(1)
            .all(|(_, client, p)| !client && p == "again")
    );
    for pair in sent.windows(2) {
        assert!(pair[1].0.duration_since(pair[0].0) >= Duration::from_millis(500));
    }
}

#[test]
fn packetlist_off_toggle_delay_and_script_stop() {
    let run = Run::new();
    let wait = json!({"$type":"CmdDelay","Delay":700});
    run.start(
        &[
            repeat(2, "first", 600),
            wait.clone(),
            repeat(2, "off", 1),
            wait.clone(),
            repeat(1, "second", 1),
            repeat(0, "", 0),
            wait.clone(),
            repeat(2, "last", 1),
            stop(),
        ],
        false,
    );
    run.finish();
    std::thread::sleep(Duration::from_millis(600));
    let sent = run.game.packets.lock();
    assert_eq!(
        sent.iter().map(|(_, _, p)| p.as_str()).collect::<Vec<_>>(),
        ["first", "first", "second", "last"]
    );
    assert!(sent[1].0.duration_since(sent[0].0) >= Duration::from_millis(600));
}

#[test]
fn packet_and_bank_trades_need_a_grant_even_after_substitution() {
    let steps = imported_steps();
    for step in [
        json!({"$type":"CmdPacket","Packet":"[payload]"}),
        json!({"$type":"CmdPacket2","Packet":"[payload]","Client":true}),
        repeat(1, "[payload]", 50),
        steps[4].clone(),
        steps[7].clone(),
        steps[8].clone(),
    ] {
        let run = Run::new();
        run.start(
            &[
                set("payload", "%xt%zm%buyItem%17%12%"),
                step.clone(),
                stop(),
            ],
            false,
        );
        run.finish();
        assert!(
            run.log().contains("not allowed to trade"),
            "{step}: {}",
            run.log()
        );
        assert!(run.game.packets.lock().is_empty());
        for call in ["loadShop", "buyItemQty", "callGameFunction"] {
            assert!(run.game.args(call).is_empty());
        }
    }
}

#[test]
fn raw_trade_packets_have_both_risks_and_blocked_shop_protection() {
    for step in [
        json!({"$type":"CmdPacket2","Packet":"%xt%zm%loadShop%1%11%"}),
        repeat(1, "%xt%zm%loadShop%1%11%", 100),
    ] {
        let raw = script(&[step]);
        let report = risk::analyze_gbot_text(&raw);
        assert_eq!(report.trades[0].kind, RiskKind::ShopLoad);
        for kind in [RiskKind::RawPacket, RiskKind::ShopLoad] {
            assert!(report.flags.iter().any(|f| f.kind == kind));
        }
        assert!(
            risk::analyze_gbot_text(&raw.replace("%11%", "%399%"))
                .blocked_reason()
                .is_some()
        );
    }
}

fn stop() -> Value {
    json!({"$type":"CmdStop"})
}

fn set(name: &str, value: &str) -> Value {
    json!({"$type":"CmdSetVar","Value1":name,"Value2":value})
}

#[test]
fn aura_controls_one_step_and_original_no_ops_do_nothing() {
    let run = Run::new();
    let steps = imported_steps();
    let mut absent = steps[3].clone();
    absent["Value1"] = json!("Ice");
    run.start(
        &[
            steps[2].clone(),
            steps[5].clone(),
            absent,
            json!({"$type":"CmdStop"}),
            steps[3].clone(),
            steps[6].clone(),
            stop(),
        ],
        false,
    );
    run.finish();
    assert_eq!(run.game.args("getAurasValue").len(), 2);
    let calls = run.game.args("callGameFunction");
    assert_eq!(calls.len(), 1);
    assert!(
        matches!(&calls[0][..], [FlashArg::String(f), FlashArg::String(p)] if f == "world.loadMap" && p == "path/map.swf")
    );
    assert!(run.game.packets.lock().is_empty());
    assert!(!run.bot.options.get().provoke_monsters);
    assert!(!run.log().contains("Skipped"));
}

#[test]
fn bank_swap_waits_for_both_items_and_uses_one_request() {
    let run = Run::new();
    let mut missing = imported_steps()[4].clone();
    missing["BankItemName"] = json!("Absent");
    run.start(&[missing, imported_steps()[4].clone(), stop()], true);
    run.finish();
    assert!(run.log().contains("Absent"));
    let calls = run.game.args("callGameFunction");
    assert_eq!(calls.len(), 1);
    assert!(
        matches!(&calls[0][..], [FlashArg::String(f), FlashArg::Json(b), FlashArg::Json(i)]
        if f == "world.sendBankSwapInvRequest" && b["sName"] == "Bow" && i["sName"] == "Axe")
    );
    assert_eq!(run.game.polls.load(Ordering::Relaxed), 2);
    assert_eq!(run.game.args("hasBankItem").len(), 1);
    assert!(!run.log().contains("did not confirm"));
}

#[test]
fn shop_variables_load_and_buy_with_permission() {
    let run = Run::new();
    let steps = imported_steps();
    run.start(
        &[set("id", "215"), steps[8].clone(), steps[7].clone(), stop()],
        true,
    );
    run.finish();
    assert!(
        matches!(&run.game.args("loadShop")[..], [args] if matches!(args[..], [FlashArg::Number(215.0)]))
    );
    assert!(
        matches!(&run.game.args("buyItemQty")[..], [args] if matches!(&args[..], [FlashArg::String(s), FlashArg::Number(1.0)] if s == "Sword"))
    );
}

#[test]
fn legacy_variable_buy_keeps_quantity_and_item_ids() {
    let run = Run::new();
    run.start(&[
        set("shop", "215"),
        json!({"$type":"CmdBuy","ShopId":"[shop]","ByID":true,"Qty":3,"ItemId":7,"ShopItemId":11}),
        stop(),
    ], true);
    run.finish();
    let calls = run.game.args("buyItemQtyById");
    assert_eq!(calls.len(), 1);
    assert!(matches!(
        &calls[0][..],
        [
            FlashArg::Number(3.0),
            FlashArg::Number(7.0),
            FlashArg::Number(11.0)
        ]
    ));
}

#[test]
fn blocked_shop_packets_never_reach_the_sink_with_a_trade_grant() {
    for step in [
        json!({"$type":"CmdPacket2","Packet":"[payload]"}),
        repeat(1, "[payload]", 1),
    ] {
        let run = Run::new();
        run.start(
            &[set("payload", "%xt%zm%loadShop%17%399%"), step, stop()],
            true,
        );
        run.finish();
        assert!(run.game.packets.lock().is_empty());
        assert!(run.log().contains("399"), "{}", run.log());
    }
}

#[test]
fn an_open_blocked_shop_cannot_be_used_by_a_buy_without_an_id() {
    let run = Run::new();
    *run.bot.state.shop.write() = Some(crate::state::ShopInfo {
        id: 399,
        ..Default::default()
    });
    run.start(
        &[
            json!({"$type":"CmdBuy","ItemName":"Axe","ByID":true,"ItemId":7}),
            stop(),
        ],
        true,
    );
    run.finish();
    assert!(run.log().contains(risk::blocked_shop(399).unwrap().reason));
    assert!(run.game.args("buyItemQtyById").is_empty());
}

#[test]
fn legacy_shop_steps_resolve_text_before_checking_the_id() {
    for kind in ["CmdLoad", "CmdBuy"] {
        let run = Run::new();
        run.start(
            &[
                set("id", "399"),
                json!({"$type":kind,"ShopId":"[id]","ItemName":"Axe"}),
                stop(),
            ],
            true,
        );
        run.finish();
        assert!(
            run.log().contains(risk::blocked_shop(399).unwrap().reason),
            "{kind}"
        );
        assert!(run.game.args("loadShop").is_empty());
        assert!(run.game.args("buyItemQty").is_empty());
    }
}

#[test]
fn literal_and_resolved_blocked_shops_stop_before_load_or_purchase() {
    for kind in ["CmdLoad", "CmdBuy", "CmdLoad2", "CmdBuy2"] {
        let run = Run::new();
        let literal = json!({"$type":kind,"ShopId":399,"ItemName":"Sword"});
        let raw = script(std::slice::from_ref(&literal));
        assert!(risk::analyze_gbot_text(&raw).blocked_reason().is_some());
        if kind.ends_with('2') {
            run.start(
                &[
                    set("id", "398"),
                    json!({"$type":kind,"ShopId":"[id]+1","ItemName":"Sword"}),
                    stop(),
                ],
                true,
            );
        } else {
            // Owner-built steps reach the runtime check without a file preview.
            run.bot
                .runner
                .load_config("steps".into(), BotConfig::from_gbot_json(&raw).unwrap());
            run.bot.runner.set_provenance(gate::Provenance::Owner);
            run.bot.try_start_bot().unwrap();
        }
        run.finish();
        assert!(
            run.log().contains(risk::blocked_shop(399).unwrap().reason),
            "{}",
            run.log()
        );
        for call in ["loadShop", "isShopLoaded", "buyItemQty", "buyItemQtyById"] {
            assert!(run.game.args(call).is_empty(), "{kind}: {call}");
        }
    }
}

/// A name or guild change only fakes what your own screen shows: the preview says it is skipped on
/// purpose instead of unsupported, the run says so once a step, and the game is never called for it.
#[test]
fn a_fake_name_step_is_shown_and_logged_as_skipped_on_purpose() {
    let change = json!({"$type":"Grimoire.Botting.Commands.Misc.CmdChange, Grimoire","Guild":true,"Text":"Example"});
    let cfg = BotConfig::from_gbot_json(&script(std::slice::from_ref(&change))).unwrap();
    let shown = cfg.commands[0].to_string();
    assert_eq!(
        shown,
        "Skipped on purpose: changes the name or guild shown on your own screen (CmdChange)"
    );
    let run = Run::new();
    run.start(&[change, stop()], true);
    run.finish();
    assert!(run.log().contains("Skipped step 1 on purpose: CmdChange"), "{}", run.log());
    assert!(!run.log().contains("cannot run"), "{}", run.log());
}

#[test]
fn step_settings_other_clients_write_keep_their_meaning() {
    use crate::gbot::BotCommand::{self, *};
    let read = |step: Value| -> BotCommand {
        BotConfig::from_gbot_json(&script(&[step])).unwrap().commands.remove(0)
    };
    let provoke = |fields: Value| {
        let mut step = json!({"$type":"Misc.CmdToggleProvoke, Grimoire"});
        step.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        read(step)
    };
    // A file leaves `Type` out when it is 0, which is off.
    assert!(matches!(provoke(json!({})), Provoke { enabled: false }));
    assert!(matches!(provoke(json!({"Type":0})), Provoke { enabled: false }));
    assert!(matches!(provoke(json!({"Type":1})), Provoke { enabled: true }));
    assert!(matches!(provoke(json!({"Set":true})), Provoke { enabled: true }));
    assert_eq!(provoke(json!({"Type":2})).unsupported_type(), Some("CmdToggleProvoke"));
    // BeastQuest's own step is unchanged, and both survive a save.
    let own = read(json!({"$type":"Misc.CmdProvoke, Grimoire"}));
    assert!(matches!(own, Provoke { enabled: true }));
    assert!(matches!(read(provoke(json!({})).to_gbot_value()), Provoke { enabled: false }));

    let gated = json!({"$type":"Combat.CmdUseSkill, Grimoire","Index":"2","Skill":"2: Heal","SafeHp":70,"SafeMp":100});
    match read(gated.clone()) {
        UseSkillSafe { monster, index, safe_hp, safe_mp, .. } => {
            assert_eq!((monster.as_str(), index.as_str(), safe_hp, safe_mp), ("*", "2", 70, 100));
        }
        other => panic!("{other:?}"),
    }
    let mut open = gated;
    open["SafeHp"] = json!(100);
    assert!(matches!(read(open), UseSkill { .. }));
    let player = read(json!({"$type":"Misc.CmdGotoPlayer, Grimoire","Name":"[Friend]"}));
    assert!(matches!(player, GotoPlayer { player_name } if player_name == "[Friend]"));
}

#[test]
fn a_packet_for_the_client_never_goes_to_the_server() {
    let steps = [json!({"$type":"Misc.CmdPacket, Grimoire","Packet":"made up","ForClient":true})];
    let report = risk::analyze_gbot_text(&script(&steps));
    assert_eq!(report.flags[0].kind, RiskKind::RawPacket);
    assert!(report.flags[0].reason.contains("Fakes a message"), "{}", report.flags[0].reason);
    let run = Run::new();
    run.start(&steps, false);
    until(|| !run.game.packets.lock().is_empty());
    run.bot.runner.stop();
    let sent = run.game.packets.lock();
    assert!(sent.iter().filter(|(_, _, p)| p == "made up").count() > 0);
    assert!(sent.iter().all(|(_, client, p)| *client || p != "made up"), "{sent:?}");
}

#[test]
fn files_that_are_not_bots_say_what_they_are() {
    let why = |text: &str| BotConfig::from_gbot_json(text).unwrap_err().to_string();
    assert!(why("<!doctype html><title>Checking</title>").contains("web page"));
    assert!(why(" \n").contains("empty"));
    let preset = json!({"Target":"someone","SkillList":"1,2","SkillDelay":150}).to_string();
    assert!(why(&preset).contains("Follower"));
    assert!(BotConfig::from_gbot_json("{}").is_ok());
}

#[test]
fn a_missing_sub_bot_is_named_in_the_script_log() {
    let run = Run::new();
    run.start(
        &[
            json!({"$type":"Misc.CmdLoadBot, Grimoire","BotFileName":"","BotFilePath":"Bots\\Set\\made\u{202E} up\u{200B} 27.gbot"}),
            json!({"$type":"Misc.CmdStop, Grimoire"}),
        ],
        false,
    );
    run.finish();
    let log = run.log();
    assert!(log.contains("\"made up 27.gbot\", which is not in your Bots folder. Download it first"), "{log}");
    // Said in the game too, and the run went on to its Stop step.
    let chat = format!("{:?}", run.game.args("callGameFunction"));
    assert!(chat.contains("chatF.pushMsg") && chat.contains("Download it first"), "{chat}");
    assert!(!log.contains("Stopped:"), "{log}");
}

#[test]
fn a_sale_the_game_ignores_is_sent_once_and_said_in_the_script_log() {
    let run = Run::new();
    run.start(&[json!({"$type":"Item.CmdSell, Grimoire","ItemName":"Stubborn Junk"}), stop()], true);
    run.finish();
    assert_eq!(run.game.args("sellItem").len(), 1);
    let log = run.log();
    assert!(log.contains("Not sold: the game did not take Stubborn Junk out of your inventory."), "{log}");
}

/// Calls `packet.send` as a script helper does, through the control executor.
fn helper_send(bot: &Arc<Bot>, packet: &str, running: &std::sync::atomic::AtomicBool) -> bool {
    use crate::control::caps::{Caps, Role};
    use crate::control::{catalogue, exec, registry::TabRegistry};
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, bot);
    let dir = std::env::temp_dir().join(format!("bq-send-{}", std::process::id()));
    let host = exec::ControlHost::new(registry, dir.join("library"), dir.join("scripts-state.json"));
    let owner = exec::Session { id: 1, role: Role::Agent, permit: None, caps: Caps::agent_default().with(crate::control::caps::Cap::PacketSend), default_tab: Some(1), client: "test".into() };
    let params = json!({"packet": packet});
    let call = exec::Call {
        spec: catalogue::find("packet.send").expect("packet.send"),
        params: &params,
        tab: Some(1),
        run: running,
        timeout: Duration::from_secs(10),
    };
    exec::run_command(&host, &owner, &call).is_ok()
}

#[test]
fn two_helper_packets_at_once_go_out_one_gap_apart_and_stop_sends_nothing() {
    use std::sync::atomic::AtomicBool;
    let run = Run::new();
    let running = AtomicBool::new(true);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| assert!(helper_send(&run.bot, "%xt%zm%gar%1%skill%", &running)));
        }
    });
    {
        let sent = run.game.packets.lock();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].0.duration_since(sent[0].0) >= Duration::from_millis(690));
    }
    std::thread::scope(|s| {
        let waiting = s.spawn(|| helper_send(&run.bot, "%xt%zm%other%1%", &running));
        std::thread::sleep(Duration::from_millis(150));
        running.store(false, Ordering::Release);
        assert!(!waiting.join().unwrap());
    });
    assert_eq!(run.game.packets.lock().len(), 2);
    assert!(run.log().contains("A packet was not sent"), "{}", run.log());
}

#[test]
fn a_raw_packet_step_holds_the_next_one_and_its_own_longer_delay_wins() {
    let run = Run::new();
    let packet = |text: &str, delay: u64| json!({"$type":"CmdPacket2","Packet":text,"Delay":delay});
    run.start(&[packet("%xt%zm%gar%1%", 0), packet("plain", 2_300), packet("last", 0), stop()], false);
    run.finish();
    let sent = run.game.packets.lock();
    assert_eq!(sent.len(), 3);
    let gap = |i: usize| sent[i].0.duration_since(sent[i - 1].0).as_millis();
    assert!((690..1_500).contains(&gap(1)), "{}", gap(1));
    assert!((2_290..3_200).contains(&gap(2)), "{}", gap(2));
}

#[test]
fn a_held_drop_stays_held_when_another_caller_asks_for_something_else() {
    let mut asks = crate::engine::pace::DropAsks::default();
    let bag = (5, 30);
    assert_eq!(asks.next(&[2], &[1, 2], bag, 0, 0), Some(2));
    assert_eq!(asks.next(&[1], &[1, 2], bag, 0, 3_000), Some(1), "a GetDrop step for 1");
    assert!(asks.is_held(2));
    assert_eq!(asks.next(&[2], &[2], bag, 0, 10_000), None, "not again with the same bag");
}

#[test]
fn ten_cancelled_helper_packets_do_not_push_the_gap() {
    use std::sync::atomic::AtomicBool;
    let run = Run::new();
    let running = AtomicBool::new(true);
    assert!(helper_send(&run.bot, "%xt%zm%first%", &running));
    std::thread::scope(|s| {
        for _ in 0..10 {
            s.spawn(|| assert!(!helper_send(&run.bot, "%xt%zm%dropped%", &running)));
        }
        std::thread::sleep(Duration::from_millis(200));
        running.store(false, Ordering::Release);
    });
    running.store(true, Ordering::Release);
    assert!(helper_send(&run.bot, "%xt%zm%last%", &running));
    let sent = run.game.packets.lock();
    assert_eq!(sent.len(), 2);
    let gap = sent[1].0.duration_since(sent[0].0).as_millis();
    assert!((1_990..2_900).contains(&gap), "{gap}");
}

#[test]
fn a_bank_list_stops_after_two_misses_and_when_a_new_run_starts() {
    let axes = vec!["Axe".to_string(); 4];
    let run = Run::new();
    crate::commands::item::unbank_items(&run.bot, &axes, None);
    assert_eq!(run.game.args("transferToInv").len(), 4, "two items, two tries each");

    let run = Run::new();
    std::thread::scope(|s| {
        let list = s.spawn(|| crate::commands::item::unbank_items(&run.bot, &axes, None));
        until(|| !run.game.args("transferToInv").is_empty());
        let started = Instant::now();
        run.start(&[stop()], false);
        list.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
    });
    assert_eq!(run.game.args("transferToInv").len(), 1);
}
