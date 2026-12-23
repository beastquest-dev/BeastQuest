//! The gate as this release ships it: scripts start and trade without being asked about, while
//! the blocked shops, the unchanged-bytes rule and the run's permit still hold.

use super::*;

/// Approvals the owner saved in an earlier version, one plain and one for trading.
fn saved_approvals(dir: &Path) -> Vec<u8> {
    approve(dir, &"a".repeat(64), false);
    approve(dir, &"b".repeat(64), true);
    std::fs::read(dir.join("scripts-state.json")).unwrap()
}

/// The recorder with every item in the bag, so sell and bank steps have something to move.
struct Stocked(Arc<Recorder>);

impl FlashHost for Stocked {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let answer = self.0.call(name, args)?;
        Ok(if name == "hasItem" { "true".into() } else { answer })
    }
}

/// Loads `raw` as a file nobody approved, runs it to its end and returns the game calls and log.
fn run_unasked(tag: &str, raw: &str) -> (Vec<String>, String) {
    let dir = temp_dir(tag);
    let before = saved_approvals(&dir);
    let (bot, host) = bot_in(&dir);
    bot.set_host(Arc::new(Stocked(host.clone())));
    let path = dir.join("script.gbot");
    std::fs::write(&path, raw).unwrap();
    bot.load_gbot_file(&path).unwrap();
    bot.start_bot();
    assert!(bot.take_review_request().is_none(), "the app asked for a preview");
    wait_stopped(&bot);
    let after = std::fs::read(dir.join("scripts-state.json")).unwrap();
    assert_eq!(before, after, "the saved approvals changed");
    let out = (host.names(), script_log(&bot));
    let _ = std::fs::remove_dir_all(&dir);
    out
}

fn says(text: &str) -> String {
    gbot_with(&[cmd("Misc.CmdLog", &format!(r#""Text":"{text}","Debug":false"#)), stop()], "")
}

#[test]
fn this_release_does_not_ask_before_scripts() {
    assert!(asks(), "the other tests here need prompts on");
    let _off = switch::as_released();
    assert!(!asks());
    let empty = ScriptsState::new_empty();
    assert!(may_run(&empty, "never seen") && may_trade(&empty, "never seen"));
}

#[test]
fn a_gbot_script_starts_at_once() {
    let _off = switch::as_released();
    let (_, log) = run_unasked("off-gbot", &says("ran unasked"));
    assert!(log.contains("ran unasked"), "{log}");
}

#[test]
fn a_shop_and_buy_step_run_without_a_trading_grant() {
    let _off = switch::as_released();
    let raw = gbot_with(
        &[
            cmd("Item.CmdLoad", r#""ShopId":1234"#),
            cmd("Item.CmdBuy", r#""ShopId":1234,"ItemName":"Dragon Scale","Qty":2"#),
            stop(),
        ],
        "",
    );
    let (calls, log) = run_unasked("off-buy", &raw);
    assert!(calls.iter().any(|c| c == "loadShop"), "{calls:?}");
    assert!(calls.iter().any(|c| c.starts_with("buyItem")), "{calls:?}\n{log}");
    assert!(!log.contains("not allowed to trade"), "{log}");
}

#[test]
fn a_sell_step_runs_without_a_trading_grant() {
    let _off = switch::as_released();
    let raw = gbot_with(&[cmd("Item.CmdSell", r#""ItemName":"Junk""#), stop()], "");
    let (calls, log) = run_unasked("off-sell", &raw);
    assert!(calls.iter().any(|c| c == "sellItem"), "{calls:?}\n{log}");
    assert!(!log.contains("not allowed to trade"), "{log}");
}

#[test]
fn a_bank_step_runs_without_a_trading_grant() {
    let _off = switch::as_released();
    let raw = gbot_with(
        &[cmd("Item.CmdBankTransfer", r#""ItemName":"Gem","TransferFromBank":false"#), stop()],
        "",
    );
    let (calls, log) = run_unasked("off-bank", &raw);
    assert!(calls.iter().any(|c| c == "transferToBank"), "{calls:?}\n{log}");
    assert!(!log.contains("not allowed to trade"), "{log}");
}

#[test]
fn a_blocked_shop_is_still_refused() {
    let _off = switch::as_released();
    let dir = temp_dir("off-399");
    let (bot, host) = bot_in(&dir);
    let path = dir.join("trap.gbot");
    std::fs::write(&path, gbot_with(&[cmd("Item.CmdLoad", r#""ShopId":399"#), stop()], "")).unwrap();
    bot.load_gbot_file(&path).unwrap();
    let err = bot.try_start_bot().unwrap_err();
    assert!(err.contains("399"), "{err}");
    assert!(!host.saw("loadShop"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_quest_chain_starts_at_once_with_trade_rights() {
    let _off = switch::as_released();
    let dir = temp_dir("off-chain");
    let mut chain = crate::script_library::chain::QuestChain::new("Mine");
    chain.steps.push(crate::script_library::chain::ChainStep::new(0, "farm"));
    chain.steps[0].monsters = vec!["Slime".into()];
    let (bot, _host) = bot_in(&dir);
    bot.load_quest_chain("Mine", chain.compile().unwrap()).unwrap();
    bot.try_start_bot().expect("a chain starts without being asked about");
    bot.stop_bot();
    wait_stopped(&bot);
    for source_sha256 in [None, Some("c".repeat(64))] {
        let grant = check(&Provenance::Chain { source_sha256 }, "Mine", &dir.join("none.json")).unwrap();
        let run = grant.start("off-chain", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
        for right in [Right::Shop, Right::Trade, Right::Bank] {
            assert!(run.ask(right, HERO).is_ok(), "{right:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_loaded_script_runs_and_one_changed_mid_run_is_refused() {
    let _off = switch::as_released();
    let dir = temp_dir("off-child");
    let (bot, host) = bot_in(&dir);
    let child = gbot_with(
        &[
            cmd("Misc.CmdLog", r#""Text":"child ran","Debug":false"#),
            cmd("Item.CmdLoad", r#""ShopId":1234"#),
            stop(),
        ],
        "",
    );
    std::fs::write(dir.join("child.gbot"), &child).unwrap();
    let parent = gbot_with(&[cmd("Misc.CmdDelay", r#""Delay":400"#), load_bot("child.gbot"), stop()], "");
    let path = dir.join("parent.gbot");
    std::fs::write(&path, &parent).unwrap();
    bot.load_gbot_file(&path).unwrap();
    bot.try_start_bot().unwrap();
    wait_stopped(&bot);
    assert!(script_log(&bot).contains("child ran"), "{}", script_log(&bot));
    assert!(host.saw("loadShop"), "the child could not open its shop: {}", script_log(&bot));

    bot.try_start_bot().unwrap();
    std::fs::write(dir.join("child.gbot"), child.replace("child ran", "child changed")).unwrap();
    wait_stopped(&bot);
    let log = script_log(&bot);
    assert!(log.contains("changed since this run started"), "{log}");
    assert!(!log.contains("child changed") && !log.contains("pprove"), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_run_still_ends_its_rights_with_stop_and_another_character() {
    let _off = switch::as_released();
    let dir = temp_dir("off-permit");
    let (raw, path, _key) = selling_script(&dir, "sell.gbot");
    let grant = || check(&from_file(&raw, &path), "sell", &dir.join("none.json")).unwrap();
    assert!(grant().ask(Right::Trade, HERO).is_err(), "no rights before the permit");
    let run = grant().start("off-permit", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    assert!(run.ask(Right::Trade, HERO).is_ok());
    assert!(run.ask(Right::Login, HERO).is_err(), "signing in again is its own choice");
    assert!(run.ask(Right::Trade, "Other").is_err(), "the rights went to another character");
    let run = grant().start("off-permit-2", HERO, IssuedBy::Owner, Rights::NONE).unwrap();
    run.permit().unwrap().end();
    assert!(run.ask(Right::Trade, HERO).is_err(), "the rights outlived the run");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_c_sharp_script_starts_at_once_and_an_asked_run_still_needs_its_approval() {
    let _off = switch::as_released();
    let record = CsRecord {
        key: "a".repeat(64),
        main_sha256: "b".repeat(64),
        includes: Vec::new(),
        risks: BTreeMap::new(),
        library: None,
    };
    let state = ScriptsState::new_empty();
    let free = CsCheck::Approved { may_trade: true, trade_dropped: false, legacy: false };
    assert_eq!(check_cs(&state, &record), free);
    assert_eq!(check_cs_with(&state, &record, None), free);
    assert_eq!(check_cs_asked(&state, &record), CsCheck::NeedsPreview);
}

/// Turning prompts on is for tests only. Nothing the app runs may flip the switch.
#[test]
fn only_tests_turn_the_switch() {
    fn walk(dir: &Path, found: &mut Vec<String>, seen: &mut usize) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if !matches!(name.as_str(), "tests" | "snapshots" | "target") {
                    walk(&path, found, seen);
                }
            } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
                *seen += 1;
                let text = std::fs::read_to_string(&path).unwrap();
                let shipped = text.split("#[cfg(test)]\nmod ").next().unwrap();
                if shipped.contains("ask_in_this_thread()") && !path.ends_with("script_library/gate.rs") {
                    found.push(path.display().to_string());
                }
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let (mut found, mut seen) = (Vec::new(), 0);
    for dir in ["bot/src", "egui_ui/src"] {
        walk(&root.join(dir), &mut found, &mut seen);
    }
    assert!(seen > 100, "only {seen} files read");
    assert!(found.is_empty(), "{found:?}");
}
