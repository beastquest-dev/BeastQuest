//! The approval gate and the per-script trade grant, on a fake game (no network, no Flash).

use super::*;
use crate::Bot;
use crate::host::{BotError, FlashArg, FlashHost};
use crate::script_library::risk::RiskKind;
use crate::script_library::sha256_hex;
use crate::state::PlayerSnapshot;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Records every game call; answers `true` to shop and bank checks so steps finish fast.
#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<String>>,
}

impl Recorder {
    fn names(&self) -> Vec<String> {
        self.calls.lock().clone()
    }
    fn saw(&self, name: &str) -> bool {
        self.calls.lock().iter().any(|c| c == name)
    }
}

impl FlashHost for Recorder {
    fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, BotError> {
        self.calls.lock().push(name.to_string());
        Ok(match name {
            "isShopLoaded" | "isBankLoaded" | "isLoggedIn" => "true".into(),
            _ => String::new(),
        })
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("bq-gate-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn bot_in(dir: &Path) -> (Arc<Bot>, Arc<Recorder>) {
    let host = Arc::new(Recorder::default());
    let bot = Bot::new();
    bot.state.update_player(PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        alive: true,
        hp: 1000,
        max_hp: 1000,
        state: 1,
        map: "battleon".into(),
        cell: "Enter".into(),
        pad: "Spawn".into(),
        ..Default::default()
    });
    bot.set_host(host.clone());
    bot.set_scripts_state_path(Some(dir.join("scripts-state.json")));
    (bot, host)
}

const T: &str = "Grimoire.Botting.Commands";

fn gbot_with(commands: &[String], extra: &str) -> String {
    format!(
        r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","BotDelay":50{extra},"Commands":{{"$values":[{}]}}}}"#,
        commands.join(",")
    )
}

fn cmd(kind: &str, fields: &str) -> String {
    let sep = if fields.is_empty() { "" } else { "," };
    format!(r#"{{"$type":"{T}.{kind}, Grimoire"{sep}{fields}}}"#)
}

fn stop() -> String {
    cmd("Misc.CmdStop", "")
}

fn approve(dir: &Path, key: &str, trade: bool) {
    let path = dir.join("scripts-state.json");
    let mut st = ScriptsState::load(&path).unwrap();
    if trade {
        st.grant_trade(key);
    } else {
        st.approve(key);
    }
    st.save(&path).unwrap();
}

fn wait_stopped(bot: &Arc<Bot>) {
    let end = Instant::now() + Duration::from_secs(10);
    while bot.runner.is_running() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!bot.runner.is_running(), "the run did not end");
    let end = Instant::now() + Duration::from_secs(3);
    while bot.progress.snapshot().running && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn script_log(bot: &Bot) -> String {
    bot.logs.script_snapshot().lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n")
}

// ---------------------------------------------------------------- preview

#[test]
fn the_preview_lists_every_shop_item_and_bank_move() {
    let raw = gbot_with(
        &[
            cmd("Item.CmdLoad", r#""ShopId":1234"#),
            cmd("Item.CmdBuy", r#""ShopId":1234,"ItemName":"Dragon Scale","Qty":2"#),
            cmd("Item.CmdSell", r#""ItemName":"Junk""#),
            cmd("Item.CmdBankTransfer", r#""ItemName":"Gem","TransferFromBank":false"#),
            cmd("Misc.CmdPacket", r#""Packet":"%xt%zm%bankToInv%1%55%""#),
        ],
        r#","Items":["Void Aura"],"InventOnStart":true"#,
    );
    let r = risk::analyze_gbot_text(&raw);
    let lines: Vec<String> = r.trades.iter().map(risk::TradeStep::line).collect();
    assert_eq!(
        lines,
        vec![
            "Setting: takes Void Aura out of the bank at start",
            "Step 1: opens a shop (shop 1234)",
            "Step 2: buys Dragon Scale x2 (shop 1234)",
            "Step 3: sells Junk",
            "Step 4: puts Gem in the bank",
            "Step 5: sends a raw game message: %xt%zm%bankToInv%1%55%",
        ]
    );
    assert!(r.trades());
    assert!(r.flags.iter().any(|f| f.kind == RiskKind::Bank && f.step == Some(4)));
    assert!(r.flags.iter().any(|f| f.kind == RiskKind::Bank && f.step.is_none()));
    assert_eq!(r.approval_key, sha256_hex(raw.as_bytes()), "no children: the key is the file hash");
    assert!(r.blocked_reason().is_none());
}

#[test]
fn unsupported_steps_are_named_once_per_type_before_running() {
    let unknown = cmd("Misc.CmdMadeUp", "");
    let raw = gbot_with(
        &[unknown.clone(), stop(), unknown.clone(), unknown, cmd("Misc.CmdChange", r#""Text":"x","Guild":false"#)],
        "",
    );
    let r = risk::analyze_gbot_text(&raw);
    let made_up: Vec<_> = r.flags.iter().filter(|f| f.reason.contains("CmdMadeUp")).collect();
    assert_eq!(made_up.len(), 1, "{:?}", r.flags);
    assert!(made_up[0].reason.contains("steps 1, 3 and 4"), "{}", made_up[0].reason);
    assert_eq!(made_up[0].level, risk::RiskLevel::Medium);
    let change = r.flags.iter().find(|f| f.reason.contains("CmdChange")).unwrap();
    assert_eq!(change.level, risk::RiskLevel::Low);
    assert!(change.reason.contains("on purpose"));
    assert_eq!(r.unsupported.get("CmdMadeUp"), Some(&3));
}

// ---------------------------------------------------------------- trade grant

fn buyer(dir: &Path) -> (PathBuf, String) {
    let raw = gbot_with(
        &[
            cmd("Misc.CmdLog", r#""Text":"before","Debug":false"#),
            cmd("Item.CmdLoad", r#""ShopId":1234"#),
            stop(),
        ],
        "",
    );
    let path = dir.join("buyer.gbot");
    std::fs::write(&path, &raw).unwrap();
    (path, raw)
}

#[test]
fn without_the_trade_grant_the_shop_step_is_refused_with_a_plain_message() {
    let dir = temp_dir("nogrant");
    let (bot, host) = bot_in(&dir);
    let (path, raw) = buyer(&dir);
    approve(&dir, &sha256_hex(raw.as_bytes()), false);
    bot.load_gbot_file(&path).unwrap();
    bot.try_start_bot().expect("approved scripts start");
    wait_stopped(&bot);
    assert!(!host.saw("loadShop"), "the shop was opened: {:?}", host.names());
    let log = script_log(&bot);
    assert!(log.contains("Step 2 opens a shop (shop 1234)"), "{log}");
    assert!(log.contains("not allowed to trade"), "{log}");
    let snap = bot.progress.snapshot();
    assert!(snap.failure.as_deref().unwrap_or("").contains("not allowed to trade"), "{snap:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_the_trade_grant_the_shop_step_runs() {
    let dir = temp_dir("grant");
    let (bot, host) = bot_in(&dir);
    let (path, raw) = buyer(&dir);
    approve(&dir, &sha256_hex(raw.as_bytes()), true);
    bot.load_gbot_file(&path).unwrap();
    bot.try_start_bot().unwrap();
    wait_stopped(&bot);
    assert!(host.saw("loadShop"), "{:?}", host.names());
    assert!(!script_log(&bot).contains("not allowed to trade"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_edited_file_loses_its_approval_and_its_trade_grant() {
    let dir = temp_dir("edited");
    let (bot, _host) = bot_in(&dir);
    let (path, raw) = buyer(&dir);
    let old_key = sha256_hex(raw.as_bytes());
    approve(&dir, &old_key, true);
    let edited = raw.replace("1234", "1235");
    std::fs::write(&path, &edited).unwrap();
    bot.load_gbot_file(&path).unwrap();
    let err = bot.try_start_bot().unwrap_err();
    assert!(err.contains("not approved"), "{err}");
    assert!(!bot.runner.is_running());
    let st = ScriptsState::load(&dir.join("scripts-state.json")).unwrap();
    assert!(st.may_trade(&old_key));
    assert!(!st.may_trade(&sha256_hex(edited.as_bytes())), "the grant does not follow the edit");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shop_399_is_refused_even_with_approval_and_a_trade_grant() {
    let dir = temp_dir("399");
    let (bot, host) = bot_in(&dir);
    let raw = gbot_with(&[cmd("Item.CmdLoad", r#""ShopId":399"#), stop()], "");
    let path = dir.join("trap.gbot");
    std::fs::write(&path, &raw).unwrap();
    approve(&dir, &sha256_hex(raw.as_bytes()), true);
    bot.load_gbot_file(&path).unwrap();
    let err = bot.try_start_bot().unwrap_err();
    assert!(err.contains("399"), "{err}");
    assert!(!bot.runner.is_running());
    assert!(!host.saw("loadShop"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bank_moves_need_the_trade_grant_too() {
    let dir = temp_dir("bank");
    let (bot, host) = bot_in(&dir);
    let raw = gbot_with(
        &[cmd("Item.CmdBankTransfer", r#""ItemName":"Gem","TransferFromBank":false"#), stop()],
        r#","Items":["Gem"],"InventOnStart":true"#,
    );
    let path = dir.join("bank.gbot");
    std::fs::write(&path, &raw).unwrap();
    approve(&dir, &sha256_hex(raw.as_bytes()), false);
    bot.load_gbot_file(&path).unwrap();
    bot.try_start_bot().unwrap();
    wait_stopped(&bot);
    let calls = host.names();
    assert!(
        !calls.iter().any(|c| c == "transferToBank" || c == "transferToInv" || c == "loadBank"),
        "{calls:?}"
    );
    let log = script_log(&bot);
    assert!(log.contains("Did not take the listed items out of the bank"), "{log}");
    assert!(log.contains("Step 1 puts Gem in the bank"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- one gate for every route

#[test]
fn nothing_unapproved_starts_by_any_route() {
    let dir = temp_dir("routes");
    let (bot, _host) = bot_in(&dir);
    let raw = gbot_with(&[cmd("Misc.CmdLog", r#""Text":"x","Debug":false"#), stop()], "");
    let path = dir.join("plain.gbot");
    std::fs::write(&path, &raw).unwrap();

    // A file (the Bot window's Open, `bot.load`).
    bot.load_gbot_file(&path).unwrap();
    assert!(matches!(
        bot.runner.check_gate(&dir.join("scripts-state.json")),
        Err(Refusal::NeedsApproval { .. })
    ));
    assert!(bot.try_start_bot().is_err());
    // The app's own Start button hands it to the Scripts window to preview.
    bot.start_bot();
    assert!(!bot.runner.is_running());
    let review = bot.take_review_request().expect("a preview is asked for");
    assert_eq!(review.raw, raw);
    assert_eq!(review.path.as_deref(), Some(path.as_path()));

    // Text without a file (`load_gbot_str`, the Scripts window).
    bot.load_gbot_str("plain.gbot", &raw).unwrap();
    assert!(bot.try_start_bot().is_err());

    // Steps loaded some other way cannot run at all.
    bot.runner.load_config("raw".into(), crate::gbot::BotConfig::from_gbot_json(&raw).unwrap());
    let err = bot.try_start_bot().unwrap_err();
    assert!(err.contains("cannot check"), "{err}");

    // A quest chain that was never saved.
    let mut chain = crate::script_library::chain::QuestChain::new("Unsaved");
    chain.steps.push(crate::script_library::chain::ChainStep::new(0, "farm"));
    chain.steps[0].monsters = vec!["Slime".into()];
    bot.load_quest_chain("Unsaved", chain.compile().unwrap()).unwrap();
    let err = bot.try_start_bot().unwrap_err();
    assert!(err.contains("never saved"), "{err}");

    // Approved: it runs.
    approve(&dir, &sha256_hex(raw.as_bytes()), false);
    bot.load_gbot_file(&path).unwrap();
    bot.try_start_bot().unwrap();
    wait_stopped(&bot);

    // Built by hand in the Bot window (clearing every step first): the owner's own steps run.
    bot.runner.update_config(crate::gbot::BotConfig::default());
    let mut cfg = crate::gbot::BotConfig::from_gbot_json(&raw).unwrap();
    cfg.bot_delay = 50;
    bot.runner.update_config(cfg);
    bot.try_start_bot().expect("owner-built steps start");
    wait_stopped(&bot);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- scripts started with LoadBot

fn load_bot(name: &str) -> String {
    cmd(
        "Misc.CmdLoadBot",
        &format!(r#""BotFileName":"{name}","BotFilePath":"{name}","PassDropList":true,"PassSkillPreset":false"#),
    )
}

#[test]
fn a_changed_child_needs_a_new_approval_and_is_refused_mid_run() {
    let dir = temp_dir("child");
    let (bot, host) = bot_in(&dir);
    let child = gbot_with(&[cmd("Misc.CmdLog", r#""Text":"child ran","Debug":false"#), stop()], "");
    std::fs::write(dir.join("child.gbot"), &child).unwrap();
    let parent = gbot_with(&[cmd("Misc.CmdDelay", r#""Delay":400"#), load_bot("child.gbot"), stop()], "");
    let ppath = dir.join("parent.gbot");
    std::fs::write(&ppath, &parent).unwrap();

    let report = risk::analyze_gbot_from(&parent, &ppath);
    assert!(report.children.values().any(|c| *c == sha256_hex(child.as_bytes())));
    assert_ne!(report.approval_key, sha256_hex(parent.as_bytes()), "the key covers the child");
    approve(&dir, &report.approval_key, false);

    // Approved as a whole: runs, child included.
    bot.load_gbot_file(&ppath).unwrap();
    bot.try_start_bot().unwrap();
    wait_stopped(&bot);
    assert!(script_log(&bot).contains("child ran"), "{}", script_log(&bot));

    // The child changes after approval: the parent needs approval again.
    let changed = child.replace("child ran", "child changed");
    std::fs::write(dir.join("child.gbot"), &changed).unwrap();
    assert!(bot.try_start_bot().unwrap_err().contains("not approved"));

    // The child changes while the parent runs: the LoadBot step is refused.
    std::fs::write(dir.join("child.gbot"), &child).unwrap();
    bot.load_gbot_file(&ppath).unwrap();
    bot.try_start_bot().unwrap();
    std::fs::write(dir.join("child.gbot"), &changed).unwrap();
    wait_stopped(&bot);
    let log = script_log(&bot);
    assert!(log.contains("not part of what you approved"), "{log}");
    assert!(!log.contains("child changed"), "{log}");
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn approved_helpers_cannot_trade_places() {
    let dir = temp_dir("places");
    let says = |text: &str| gbot_with(&[cmd("Misc.CmdLog", &format!(r#""Text":"{text}","Debug":false"#)), stop()], "");
    let (one, two) = (says("one"), says("two"));
    let parent = gbot_with(&[load_bot("a.gbot"), load_bot("b.gbot"), load_bot("a.gbot"), stop()], "");
    let key_with = |folder: &str, a: Option<&str>, b: Option<&str>| {
        let folder = dir.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        for (name, text) in [("a.gbot", a), ("b.gbot", b)] {
            let _ = std::fs::remove_file(folder.join(name));
            if let Some(text) = text {
                std::fs::write(folder.join(name), text).unwrap();
            }
        }
        risk::analyze_gbot_from(&parent, &folder.join("parent.gbot")).approval_key
    };
    let approved = key_with("x", Some(&one), Some(&two));
    assert_ne!(approved, key_with("x", Some(&two), Some(&one)), "swapped");
    assert_ne!(approved, key_with("x", Some(&one), Some(&one)), "one replaced by the other");
    assert_eq!(approved, key_with("x", Some(&one), Some(&two)), "put back");
    assert_eq!(approved, key_with("y/z", Some(&one), Some(&two)), "the whole bundle moved");

    // One helper: the key from before this rule still counts, so nothing is asked again.
    let single = gbot_with(&[load_bot("a.gbot"), load_bot("a.gbot"), stop()], "");
    let old = format!("beastquest-bundle-1\n{}\n{}\n", sha256_hex(single.as_bytes()), sha256_hex(one.as_bytes()));
    let key = risk::analyze_gbot_from(&single, &dir.join("x/single.gbot")).approval_key;
    assert_eq!(key, sha256_hex(old.as_bytes()));

    // Swapped after the approval: refused, and the trade grant does not carry over.
    let (bot, _host) = bot_in(&dir);
    let top = dir.join("x/parent.gbot");
    std::fs::write(&top, &parent).unwrap();
    approve(&dir, &approved, true);
    key_with("x", Some(&two), Some(&one));
    bot.load_gbot_file(&top).unwrap();
    assert!(bot.try_start_bot().unwrap_err().contains("not approved"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A yes to a file as one kind of script must not cover the same bytes as another kind.
#[test]
fn an_approval_only_covers_the_kind_of_script_that_was_shown() {
    use crate::script_library::ScriptFormat;
    use crate::script_library::chain::{ChainStep, QuestChain, analyze_chain_text};
    let dir = temp_dir("kinds");
    let mut chain = QuestChain::new("Mine");
    let mut line = ChainStep::new(0, "wolfden");
    line.monsters = vec!["Wolf".into()];
    chain.steps.push(line);
    let raw = chain.to_json();
    let sha = sha256_hex(raw.as_bytes());
    approve(&dir, &sha, true);
    let state_path = dir.join("scripts-state.json");
    let as_chain = Provenance::Chain { source_sha256: QuestChain::parse(&raw).unwrap().source_sha256 };
    assert!(matches!(check(&as_chain, "Mine", &state_path), Err(Refusal::NeedsApproval { .. })));

    let keys = ScriptFormat::ALL.map(|f| f.approval_key(&sha));
    assert_eq!(keys[1], analyze_chain_text(&raw).approval_key);
    assert_ne!(keys[1], sha);
    assert_ne!(keys[3], sha);
    assert_ne!(keys[1], keys[3]);

    // A chain renamed to .gbot would read as a bot with no steps.
    let as_bot = Provenance::Gbot { raw: raw.into(), path: None };
    match check(&as_bot, "Mine", &state_path) {
        Err(Refusal::Blocked(why)) => assert!(why.contains("quest chain"), "{why}"),
        other => panic!("{:?}", other.err()),
    }
}

#[test]
fn chains_nested_too_deep_are_refused_not_skipped() {
    let dir = temp_dir("deep");
    // s0 -> s1 -> ... -> s10: deeper than the check goes.
    for i in 0..=10 {
        let next = if i < 10 { vec![load_bot(&format!("s{}.gbot", i + 1))] } else { vec![stop()] };
        std::fs::write(dir.join(format!("s{i}.gbot")), gbot_with(&next, "")).unwrap();
    }
    let top = dir.join("s0.gbot");
    let raw = std::fs::read_to_string(&top).unwrap();
    let r = risk::analyze_gbot_from(&raw, &top);
    let why = r.blocked_reason().expect("blocked");
    assert!(why.contains("nested more than"), "{why}");

    // A trade step hidden deep inside: shown up to the depth checked, and the whole is refused.
    let (bot, _host) = bot_in(&dir);
    approve(&dir, &r.approval_key, true);
    bot.load_gbot_file(&top).unwrap();
    assert!(bot.try_start_bot().unwrap_err().contains("nested more than"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_loop_of_scripts_is_checked_once_and_stopped_when_it_nests_too_far() {
    let dir = temp_dir("loop");
    let a = gbot_with(&[load_bot("b.gbot")], "");
    let b = gbot_with(&[load_bot("a.gbot")], "");
    std::fs::write(dir.join("a.gbot"), &a).unwrap();
    std::fs::write(dir.join("b.gbot"), &b).unwrap();
    let apath = dir.join("a.gbot");
    let r = risk::analyze_gbot_from(&a, &apath);
    assert!(r.blocked_reason().is_none(), "{:?}", r.flags);
    assert!(r.children.values().any(|c| *c == sha256_hex(b.as_bytes())));

    let (bot, _host) = bot_in(&dir);
    approve(&dir, &r.approval_key, false);
    bot.load_gbot_file(&apath).unwrap();
    bot.try_start_bot().unwrap();
    wait_stopped(&bot);
    let log = script_log(&bot);
    assert!(log.contains("already nested 16 deep"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trade_refusal_names_raw_messages_after_variables_are_filled_in() {
    let packet = crate::gbot::BotCommand::Packet {
        packet: "%xt%zm%[verb]%1%5%".into(),
        to_client: false,
        spam_times: 1,
        delay_ms: 0,
    };
    assert!(trade_refusal(&packet, Some("%xt%zm%moveToCell%1%5%"), 3).is_none());
    let why = trade_refusal(&packet, Some("%xt%zm%buyItem%1%5%"), 3).unwrap();
    assert!(why.starts_with("Step 3 sends a raw game message that trades"), "{why}");
}

// ---------------------------------------------------------------- read once: the checked bytes run

#[test]
fn a_gbot_swapped_on_disk_after_it_was_read_runs_the_approved_bytes() {
    let dir = temp_dir("swap-gbot");
    let (bot, _host) = bot_in(&dir);
    let approved = gbot_with(&[cmd("Misc.CmdLog", r#""Text":"approved ran","Debug":false"#), stop()], "");
    let swapped = gbot_with(&[cmd("Misc.CmdLog", r#""Text":"swapped ran","Debug":false"#), stop()], "");
    let path = dir.join("swap.gbot");
    std::fs::write(&path, &approved).unwrap();
    approve(&dir, &sha256_hex(approved.as_bytes()), false);
    let (p, s) = (path.clone(), swapped.clone());
    read_hook::on_next_read(&path, move || std::fs::write(&p, &s).unwrap());

    bot.load_gbot_file(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), swapped, "the file was swapped after the read");
    bot.try_start_bot().expect("the approved bytes start");
    wait_stopped(&bot);
    let log = script_log(&bot);
    assert!(log.contains("approved ran"), "{log}");
    assert!(!log.contains("swapped ran"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_loadbot_child_swapped_after_its_read_runs_the_bytes_that_were_checked() {
    let dir = temp_dir("swap-child");
    let (bot, _host) = bot_in(&dir);
    let child = gbot_with(&[cmd("Misc.CmdLog", r#""Text":"child approved ran","Debug":false"#), stop()], "");
    let swapped = gbot_with(&[cmd("Misc.CmdLog", r#""Text":"child swapped ran","Debug":false"#), stop()], "");
    let cpath = dir.join("child.gbot");
    std::fs::write(&cpath, &child).unwrap();
    let parent = gbot_with(&[load_bot("child.gbot"), stop()], "");
    let ppath = dir.join("parent.gbot");
    std::fs::write(&ppath, &parent).unwrap();
    approve(&dir, &risk::analyze_gbot_from(&parent, &ppath).approval_key, false);
    bot.load_gbot_file(&ppath).unwrap();
    // The run reads the child at its LoadBot step; swap it the moment that read is done.
    let (p, s) = (cpath.clone(), swapped.clone());
    read_hook::on_next_read(&cpath.canonicalize().unwrap(), move || std::fs::write(&p, &s).unwrap());
    bot.try_start_bot().unwrap();
    wait_stopped(&bot);
    assert_eq!(std::fs::read_to_string(&cpath).unwrap(), swapped, "the child was swapped after the read");
    let log = script_log(&bot);
    assert!(log.contains("child approved ran"), "{log}");
    assert!(!log.contains("child swapped ran"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_lua_plugin_runs_and_reloads_the_approved_bytes_never_the_file() {
    let dir = temp_dir("swap-lua");
    let bot = Bot::new();
    let path = dir.join("bqswaptest.lua");
    let approved = "plugin = { name = \"approved\" }\n";
    std::fs::write(&path, approved).unwrap();
    let (p, swapped) = (path.clone(), "plugin = { name = \"swapped\" }\n");
    read_hook::on_next_read(&path, move || std::fs::write(&p, swapped).unwrap());
    let bytes = read_script(&path).unwrap();
    assert_eq!(sha256_hex(bytes.as_bytes()), sha256_hex(approved.as_bytes()));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), swapped);

    let id = bot.plugins.load_approved_plugin(bot.clone(), path.clone(), bytes.as_bytes()).unwrap();
    assert_eq!(bot.plugins.loaded_meta(&id).unwrap().name, "approved");
    bot.plugins.reload_plugin(bot.clone(), &id).unwrap();
    assert_eq!(bot.plugins.loaded_meta(&id).unwrap().name, "approved", "a reload reruns the approved bytes");
    bot.plugins.unload_plugin(&id);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a control client's `bot.start` checks against its capabilities: the loaded steps plus
/// the scripts their `LoadBot` steps start, read from the loaded file's folder.
#[test]
fn the_loaded_report_follows_loadbot_children() {
    let dir = temp_dir("loaded-report");
    let (bot, _host) = bot_in(&dir);
    let child = gbot_with(&[cmd("Misc.CmdPacket", r#""Packet":"%xt%zm%buyItem%1%5%","Client":false,"Spam":1,"Delay":0"#), stop()], "");
    std::fs::write(dir.join("child.gbot"), &child).unwrap();
    let parent = gbot_with(&[load_bot("child.gbot"), stop()], "");
    let ppath = dir.join("parent.gbot");
    std::fs::write(&ppath, &parent).unwrap();
    bot.load_gbot_file(&ppath).unwrap();
    let r = bot.runner.loaded_report().unwrap();
    assert!(
        r.flags.iter().any(|f| f.kind == RiskKind::Buy && f.reason.starts_with("In \"child.gbot\"")),
        "{:?}",
        r.flags
    );
    assert!(r.trades.iter().any(|t| t.script == "child.gbot"), "{:?}", r.trades);
    // Without the file's folder, the child could not be followed: the text-only report misses it.
    let text_only = risk::analyze_gbot_text(&bot.runner.config().to_gbot_json().unwrap());
    assert!(!text_only.flags.iter().any(|f| f.kind == RiskKind::Buy));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- one permit per run

use crate::control::permit::{self, Issue, IssuedBy, Right};

const HERO: &str = "Hero";

/// An approved script that sells, on disk, with its approval key.
/// The text names `dir`, so each test has its own approval key: taking a key back reaches every
/// run in the process, those of tests running at the same time too.
fn selling_script(dir: &Path, file: &str) -> (String, PathBuf, String) {
    let own = format!(r#""Text":"{}","Debug":false"#, dir.file_name().unwrap().to_string_lossy());
    let raw = gbot_with(&[cmd("Misc.CmdLog", &own), cmd("Item.CmdSell", r#""ItemName":"Junk""#), stop()], "");
    let path = dir.join(file);
    std::fs::write(&path, &raw).unwrap();
    let key = risk::analyze_gbot_from(&raw, &path).approval_key;
    (raw, path, key)
}

fn from_file(raw: &str, path: &Path) -> Provenance {
    Provenance::Gbot { raw: raw.into(), path: Some(path.to_path_buf()) }
}

#[test]
fn taking_the_trade_grant_back_reaches_a_run_already_going() {
    let dir = temp_dir("take-back");
    let state = dir.join("scripts-state.json");
    let (raw, path, key) = selling_script(&dir, "sell.gbot");
    approve(&dir, &key, true);
    let start = |id: &str| {
        check(&from_file(&raw, &path), "sell", &state).unwrap().start(id, HERO, IssuedBy::Owner, Rights::NONE).unwrap()
    };
    let run = start("take-back-1");
    assert!(run.ask(Right::Trade, HERO).is_ok());
    assert!(start("take-back-other").ask(Right::Trade, "Other").is_err(), "the grant is for the character it began on");

    let before = ScriptsState::load(&state).unwrap();
    let mut edited = before.clone();
    edited.revoke_trade(&key);
    assert!(run.ask(Right::Trade, HERO).is_ok(), "nothing is taken back before the save");
    edited.save_edits(&before, &state).unwrap();
    assert!(run.ask(Right::Trade, HERO).is_err(), "the run kept a grant the owner took back");

    // Granting again helps the next run only.
    approve(&dir, &key, true);
    assert!(run.ask(Right::Trade, HERO).is_err());
    assert!(start("take-back-2").ask(Right::Trade, HERO).is_ok());
}

#[test]
fn withdrawing_a_plugins_approval_ends_only_that_plugin() {
    use crate::script_library::ScriptFormat;
    let dir = temp_dir("take-back-plugin");
    let state = dir.join("scripts-state.json");
    let file = sha256_hex(b"take-back-plugin");
    let key = ScriptFormat::Lua.approval_key(&file);
    let other = ScriptFormat::Lua.approval_key(&sha256_hex(b"take-back-other-plugin"));
    for approved in [&key, &other, &file] {
        approve(&dir, approved, true);
    }
    let issue = |run_id: &str, key: &str| {
        permit::Permit::issue(Issue {
            ticket: permit::ticket(),
            run_id,
            keys: &[key],
            account: None,
            by: IssuedBy::Owner,
            rights: Rights::of(&[Right::Plugins]),
        })
        .unwrap()
    };
    let plugin = issue("take-back-plugin-1", &key);
    let other_plugin = issue("take-back-plugin-2", &other);
    let same_file = issue("take-back-plugin-3", &file);

    let before = ScriptsState::load(&state).unwrap();
    let mut edited = before.clone();
    edited.revoke_trade(&key);
    edited.save_edits(&before, &state).unwrap();
    assert!(plugin.ask(Right::Plugins, HERO).is_ok(), "losing the trade grant must not end a plugin");

    let before = ScriptsState::load(&state).unwrap();
    let mut edited = before.clone();
    assert!(edited.approved_hashes.remove(&key));
    assert!(plugin.ask(Right::Plugins, HERO).is_ok(), "nothing is taken back before the save");
    edited.save_edits(&before, &state).unwrap();
    assert!(plugin.ask(Right::Plugins, HERO).is_err(), "the plugin kept an approval the owner took back");
    assert!(other_plugin.ask(Right::Plugins, HERO).is_ok());
    assert!(same_file.ask(Right::Plugins, HERO).is_ok(), "the plain file hash is another key");
}

#[test]
fn a_grant_that_was_never_started_allows_nothing() {
    let dir = temp_dir("unstarted");
    let state = dir.join("scripts-state.json");
    let (raw, path, key) = selling_script(&dir, "sell.gbot");
    approve(&dir, &key, true);
    let grant = check(&from_file(&raw, &path), "sell", &state).unwrap();
    assert!(grant.ask(Right::Trade, HERO).is_err());
}

#[test]
fn a_file_started_by_hand_built_steps_needs_its_own_approval_and_grant() {
    let dir = temp_dir("hand-child");
    let state = dir.join("scripts-state.json");
    let (raw, path, key) = selling_script(&dir, "sell.gbot");
    let parent = check(&Provenance::Owner, "", &state).unwrap().start("hand", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    assert!(parent.ask(Right::Trade, HERO).is_ok());
    let child = || parent.check_child(&raw, &path, "sell", HERO, &state);

    assert!(matches!(child(), Err(Refusal::NeedsApproval { .. })));
    approve(&dir, &key, false);
    let run = child().unwrap().start("hand-1", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    assert!(run.ask(Right::Trade, HERO).is_err(), "the child borrowed the parent's right to trade");
    approve(&dir, &key, true);
    let run = child().unwrap().start("hand-2", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    assert!(run.ask(Right::Trade, HERO).is_ok());
}

#[test]
fn a_file_found_by_its_name_still_needs_its_own_approval() {
    let dir = temp_dir("found-by-name");
    let state = dir.join("scripts-state.json");
    std::fs::create_dir(dir.join("sub")).unwrap();
    let (raw, path, key) = selling_script(&dir.join("sub"), "sell.gbot");
    let found = crate::gbot::resolve_gbot_path("C:\\Other PC\\SELL.gbot", "", Some(&dir)).unwrap();
    assert_eq!(found, path.canonicalize().unwrap());

    let parent = check(&Provenance::Owner, "", &state).unwrap().start("named", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    let child = || parent.check_child(&raw, &found, "sell", HERO, &state);
    assert!(matches!(child(), Err(Refusal::NeedsApproval { .. })));
    approve(&dir, &key, false);
    assert!(child().is_ok());
}

#[test]
fn a_script_that_starts_itself_is_checked_once() {
    let dir = temp_dir("starts-itself");
    let raw = gbot_with(&[load_bot("loop.gbot"), stop()], "");
    let path = dir.join("loop.gbot");
    std::fs::write(&path, &raw).unwrap();
    // The same file, named through its folder's parent and by its real path.
    let other = dir.join("..").join(dir.file_name().unwrap()).join("loop.gbot");
    let real = path.canonicalize().unwrap();
    assert_eq!(
        risk::analyze_gbot_from(&raw, &other).approval_key,
        risk::analyze_gbot_from(&raw, &real).approval_key
    );
}

#[test]
fn a_bundled_child_follows_the_approval_and_the_grant_of_its_bundle() {
    let dir = temp_dir("bundle-child");
    let state = dir.join("scripts-state.json");
    let (child_raw, child_path, _) = selling_script(&dir, "child.gbot");
    let raw = gbot_with(&[load_bot("child.gbot"), stop()], "");
    let path = dir.join("parent.gbot");
    std::fs::write(&path, &raw).unwrap();
    let key = risk::analyze_gbot_from(&raw, &path).approval_key;
    approve(&dir, &key, true);
    let parent = check(&from_file(&raw, &path), "parent", &state).unwrap();
    let parent = parent.start("bundle", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    let child = |text: &str| parent.check_child(text, &child_path, "child", HERO, &state);

    let run = child(&child_raw).unwrap().start("bundle-1", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    assert!(run.ask(Right::Trade, HERO).is_ok());
    assert!(matches!(child(&child_raw.replace("Junk", "Sword")), Err(Refusal::Blocked(_))));

    // The child's own end leaves its parent going.
    run.permit().unwrap().end();
    assert!(run.ask(Right::Trade, HERO).is_err());
    assert!(parent.ask(Right::Trade, HERO).is_ok());

    // Taken back and granted again while the parent runs: a new child cannot get round it.
    let mut st = ScriptsState::load(&state).unwrap();
    st.revoke_trade(&key);
    st.save(&state).unwrap();
    approve(&dir, &key, true);
    let run = child(&child_raw).unwrap().start("bundle-2", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    assert!(run.ask(Right::Trade, HERO).is_err(), "the child revived the parent's lost grant");
}

/// An approved parent that starts `child.gbot`, running with every right it can have.
fn running_bundle(dir: &Path, id: &str) -> (Arc<RunGrant>, String, PathBuf, String) {
    let (child_raw, child_path, _) = selling_script(dir, "child.gbot");
    let raw = gbot_with(&[load_bot("child.gbot"), stop()], "");
    let path = dir.join("parent.gbot");
    std::fs::write(&path, &raw).unwrap();
    let key = risk::analyze_gbot_from(&raw, &path).approval_key;
    approve(dir, &key, true);
    let parent = check(&from_file(&raw, &path), "parent", &dir.join("scripts-state.json")).unwrap()
        .start(id, HERO, IssuedBy::Owner, Rights::all()).unwrap();
    (parent, child_raw, child_path, key)
}

#[test]
fn only_signing_in_can_be_added_to_an_approved_script() {
    let dir = temp_dir("extra-rights");
    let state = dir.join("scripts-state.json");
    let (raw, path, key) = selling_script(&dir, "sell.gbot");
    approve(&dir, &key, false);
    let run = |id: &str, extra| {
        check(&from_file(&raw, &path), "sell", &state).unwrap().start(id, HERO, IssuedBy::Owner, extra).unwrap()
    };
    let with_all = run("extra-all", Rights::all());
    let with_none = run("extra-none", Rights::NONE);
    for right in Right::ALL {
        assert_eq!(with_all.ask(right, HERO).is_ok(), right == Right::Login, "{right:?}");
        assert!(with_none.ask(right, HERO).is_err(), "{right:?}");
    }
}

#[test]
fn an_approved_file_covers_a_child_only_at_its_own_place() {
    let dir = temp_dir("child-place");
    let state = dir.join("scripts-state.json");
    let (parent, child_raw, child_path, _) = running_bundle(&dir, "place");
    assert!(parent.check_child(&child_raw, &child_path, "child", HERO, &state).is_ok());

    // The same bytes somewhere else are another script: own approval, own grant.
    let copy = dir.join("copy.gbot");
    std::fs::write(&copy, &child_raw).unwrap();
    let from_copy = || parent.check_child(&child_raw, &copy, "copy", HERO, &state);
    assert!(matches!(from_copy(), Err(Refusal::NeedsApproval { .. })));
    approve(&dir, &risk::analyze_gbot_from(&child_raw, &copy).approval_key, false);
    let run = from_copy().unwrap().start("place-copy", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    assert!(run.ask(Right::Trade, HERO).is_err(), "the copy borrowed the bundle's trade grant");

    // The parent's own bytes at the child's place are approved bytes in the wrong place.
    let parent_raw = std::fs::read_to_string(dir.join("parent.gbot")).unwrap();
    std::fs::write(&child_path, &parent_raw).unwrap();
    let swapped = parent.check_child(&parent_raw, &child_path, "child", HERO, &state);
    assert!(matches!(swapped, Err(Refusal::Blocked(_))));
}

#[test]
fn a_child_never_gets_a_right_its_parent_has_lost() {
    let dir = temp_dir("child-rights");
    let state = dir.join("scripts-state.json");
    for (i, right) in [Right::Trade, Right::Bank, Right::Shop, Right::Packets, Right::Login].into_iter().enumerate() {
        let (parent, child_raw, child_path, key) = running_bundle(&dir, &format!("lost-{i}"));
        let start = |n: &str| parent.check_child(&child_raw, &child_path, "child", HERO, &state).unwrap()
            .start(&format!("lost-{i}-{n}"), HERO, IssuedBy::Owner, Rights::all()).unwrap();
        assert!(start("before").ask(right, HERO).is_ok(), "{right:?}");
        permit::take_back_script(&key, Rights::of(&[right]));
        assert!(start("after").ask(right, HERO).is_err(), "{right:?} came back in a child");
    }

    let (parent, child_raw, child_path, _) = running_bundle(&dir, "over");
    let child = parent.check_child(&child_raw, &child_path, "child", HERO, &state).unwrap();
    parent.permit().unwrap().end();
    assert!(child.start("over-1", HERO, IssuedBy::Owner, Rights::all()).is_err());
}

#[test]
fn taking_the_parents_approval_back_reaches_a_separately_approved_child() {
    let dir = temp_dir("child-above");
    let state = dir.join("scripts-state.json");
    let (parent, _, _, key) = running_bundle(&dir, "above");
    let (raw, path, own) = selling_script(&dir, "other.gbot");
    approve(&dir, &own, true);
    let run = parent.check_child(&raw, &path, "other", HERO, &state).unwrap()
        .start("above-1", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    assert!(run.ask(Right::Trade, HERO).is_ok());
    permit::take_back_script(&key, trade_rights());
    assert!(run.ask(Right::Trade, HERO).is_err());
}

#[path = "released_tests.rs"]
mod released;
