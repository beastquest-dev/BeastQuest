use super::*;
use std::sync::atomic::AtomicBool;

const TRADE: Rights = Rights::of(&[Right::Trade]);

/// Each test uses its own keys and ids: the book is shared by the whole process.
fn issue(ticket: Ticket, run_id: &str, keys: &[&str], by: IssuedBy) -> Result<Arc<Permit>, Denied> {
    let rights = TRADE.with(Right::Bank);
    Permit::issue(Issue { ticket, run_id, keys, account: Some("Hero One"), by, rights })
}

fn owner(run_id: &str, key: &str) -> Arc<Permit> {
    issue(ticket(), run_id, &[key], IssuedBy::Owner).expect("issued")
}

#[test]
fn only_granted_rights_are_allowed() {
    let p = owner("granted", "k-granted");
    assert_eq!(p.ask(Right::Trade, "hero one"), Ok(()));
    assert_eq!(p.ask(Right::Bank, "HERO ONE"), Ok(()));
    assert_eq!(p.ask(Right::Shop, "Hero One"), Err(Denied::NotGranted(Right::Shop)));
}

#[test]
fn a_take_back_during_start_refuses_the_start() {
    let before = ticket();
    take_back_script("k-start", TRADE);
    let late = issue(before, "start-1", &["other", "k-start"], IssuedBy::Owner);
    assert_eq!(late.err(), Some(Denied::TakenBack(Right::Trade)));

    let again = issue(ticket(), "start-2", &["k-start"], IssuedBy::Owner).expect("approved again");
    assert_eq!(again.ask(Right::Trade, "Hero One"), Ok(()));

    let switch = SwitchId::new();
    let before = ticket();
    take_back_agents(switch, TRADE);
    let late = issue(before, "start-3", &["k-start-3"], IssuedBy::Agent(switch));
    assert_eq!(late.err(), Some(Denied::TakenBack(Right::Trade)));
}

#[test]
fn a_start_without_the_right_is_not_stopped_by_its_take_back() {
    let before = ticket();
    take_back_script("k-unrelated", Rights::of(&[Right::Shop]));
    assert!(issue(before, "unrelated", &["k-unrelated"], IssuedBy::Owner).is_ok());
}

#[test]
fn a_take_back_mid_run_ends_only_that_right() {
    let p = owner("mid", "k-mid");
    take_back_script("k-mid", TRADE);
    assert_eq!(p.ask(Right::Trade, "Hero One"), Err(Denied::TakenBack(Right::Trade)));
    assert_eq!(p.ask(Right::Bank, "Hero One"), Ok(()));
    assert_eq!(p.alive("Hero One"), Ok(()));
}

#[test]
fn approving_again_does_not_revive_a_running_script() {
    let old = owner("revive-1", "k-revive");
    take_back_script("k-revive", TRADE);
    let new = owner("revive-2", "k-revive");
    assert_eq!(new.ask(Right::Trade, "Hero One"), Ok(()));
    assert_eq!(old.ask(Right::Trade, "Hero One"), Err(Denied::TakenBack(Right::Trade)));
}

#[test]
fn two_tabs_with_the_same_script_both_lose_the_right() {
    let a = owner("tab-a", "k-tabs");
    let b = owner("tab-b", "k-tabs");
    let other = owner("tab-c", "k-tabs-other");
    take_back_script("k-tabs", TRADE);
    for p in [&a, &b] {
        assert_eq!(p.ask(Right::Trade, "Hero One"), Err(Denied::TakenBack(Right::Trade)));
    }
    assert_eq!(other.ask(Right::Trade, "Hero One"), Ok(()));
}

#[test]
fn ending_one_tab_leaves_the_other() {
    let a = owner("end-a", "k-end");
    let b = owner("end-b", "k-end");
    a.end();
    assert_eq!(a.ask(Right::Trade, "Hero One"), Err(Denied::Ended));
    assert_eq!(b.ask(Right::Trade, "Hero One"), Ok(()));
}

#[test]
fn another_character_ends_the_run_for_good() {
    let p = owner("swap", "k-swap");
    assert_eq!(p.ask(Right::Trade, "Hero Two"), Err(Denied::OtherAccount));
    assert!(p.is_over());
    assert_eq!(p.ask(Right::Trade, "Hero One"), Err(Denied::OtherAccount));
}

#[test]
fn logged_out_then_the_same_character_carries_on() {
    let p = owner("relog", "k-relog");
    assert_eq!(p.ask(Right::Trade, ""), Err(Denied::NoAccount));
    assert_eq!(p.alive("  "), Err(Denied::NoAccount));
    assert!(!p.is_over());
    assert_eq!(p.ask(Right::Trade, "hero one"), Ok(()));
}

#[test]
fn a_take_back_while_logged_out_still_counts_after_relogin() {
    let p = owner("relog-taken", "k-relog-taken");
    assert_eq!(p.ask(Right::Trade, ""), Err(Denied::NoAccount));
    take_back_script("k-relog-taken", TRADE);
    assert_eq!(p.ask(Right::Trade, "Hero One"), Err(Denied::TakenBack(Right::Trade)));
}

#[test]
fn a_script_cannot_start_with_nobody_logged_in() {
    let refused = Permit::issue(Issue {
        ticket: ticket(),
        run_id: "nobody",
        keys: &[],
        account: Some(" "),
        by: IssuedBy::Owner,
        rights: Rights::NONE,
    });
    assert_eq!(refused.err(), Some(Denied::NoAccount));
}

#[test]
fn the_ai_switch_takes_back_only_what_it_allowed() {
    let (mine, other) = (SwitchId::new(), SwitchId::new());
    let agent = issue(ticket(), "ai-1", &["k-ai"], IssuedBy::Agent(mine)).expect("issued");
    let elsewhere = issue(ticket(), "ai-2", &["k-ai"], IssuedBy::Agent(other)).expect("issued");
    let by_owner = owner("ai-3", "k-ai");
    take_back_agents(mine, Rights::all());
    assert_eq!(agent.ask(Right::Trade, "Hero One"), Err(Denied::TakenBack(Right::Trade)));
    assert_eq!(elsewhere.ask(Right::Trade, "Hero One"), Ok(()));
    assert_eq!(by_owner.ask(Right::Trade, "Hero One"), Ok(()));
}

/// Plugin code that is still inside a loop, or in its unload handler, loses everything as soon as
/// the unload begins. A fresh load of the same plugin is a different run.
#[test]
fn unloading_a_plugin_ends_its_rights_while_its_code_runs() {
    let load = |run_id| {
        Permit::issue(Issue {
            ticket: ticket(),
            run_id,
            keys: &["k-plugin"],
            account: None,
            by: IssuedBy::Owner,
            rights: Rights::of(&[Right::Packets]),
        })
        .expect("issued")
    };
    let first = load("plugin:demo:1");
    let second = load("plugin:demo:2");
    assert_eq!(first.ask(Right::Packets, ""), Ok(()));
    let unloaded = Arc::new(AtomicBool::new(false));
    let code = std::thread::spawn({
        let unloaded = Arc::clone(&unloaded);
        move || {
            while !first.is_over() {
                std::thread::yield_now();
            }
            while !unloaded.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            (first.ask(Right::Packets, "Hero One"), first.alive(""))
        }
    });
    assert!(take_back_run("plugin:demo:1"));
    unloaded.store(true, Ordering::Release);
    assert_eq!(code.join().expect("thread"), (Err(Denied::Ended), Err(Denied::Ended)));
    assert_eq!(second.ask(Right::Packets, ""), Ok(()));
    assert!(!take_back_run("plugin:demo:1"), "its permit is gone");
}

/// Many threads ask while one take-back runs. Any ask that begins after it returned must fail.
#[test]
fn no_ask_after_a_take_back_returns_can_succeed() {
    for round in 0..50 {
        let key = format!("k-race-{round}");
        let p = owner(&format!("race-{round}"), &key);
        let returned = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| loop {
                    let after = returned.load(Ordering::SeqCst);
                    let answer = p.ask(Right::Trade, "Hero One");
                    if after {
                        assert_eq!(answer, Err(Denied::TakenBack(Right::Trade)));
                        break;
                    }
                });
            }
            take_back_script(&key, TRADE);
            returned.store(true, Ordering::SeqCst);
        });
    }
}

#[test]
fn the_character_name_never_shows() {
    let p = owner("private", "k-private");
    let shown = format!("{p:?}").to_lowercase();
    assert!(!shown.contains("hero"), "{shown}");
    let denied = p.ask(Right::Trade, "Someone Else").expect_err("another character");
    let words = denied.to_string().to_lowercase();
    assert!(!words.contains("hero") && !words.contains("someone"), "{words}");
}

#[test]
fn a_relogin_is_asked_with_nobody_logged_in() {
    let login = |run_id, key, by| {
        let rights = TRADE.with(Right::Login);
        Permit::issue(Issue { ticket: ticket(), run_id, keys: &[key], account: Some("Hero One"), by, rights }).unwrap()
    };
    let p = login("login-1", "k-login-1", IssuedBy::Owner);
    assert_eq!(p.ask(Right::Trade, ""), Err(Denied::NoAccount));
    assert_eq!(p.ask_login(), Ok(()));
    // Another character came back: over, and no further login either.
    assert_eq!(p.alive("Someone Else"), Err(Denied::OtherAccount));
    assert_eq!(p.ask_login(), Err(Denied::OtherAccount));

    let switch = SwitchId::new();
    let agent = login("login-2", "k-login-2", IssuedBy::Agent(switch));
    assert_eq!(agent.ask_login(), Ok(()));
    take_back_agents(switch, Rights::of(&[Right::Login]));
    assert_eq!(agent.ask_login(), Err(Denied::TakenBack(Right::Login)));

    let ended = login("login-3", "k-login-3", IssuedBy::Owner);
    ended.end();
    assert_eq!(ended.ask_login(), Err(Denied::Ended));
    assert_eq!(owner("login-4", "k-login-4").ask_login(), Err(Denied::NotGranted(Right::Login)));
}
