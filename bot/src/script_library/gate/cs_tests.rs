//! SR-12: one approval per helper change for C# scripts ([`check_cs`]).

use super::*;
use crate::script_library::risk::RiskKind;
use crate::script_library::skua::{self, CsApproval};
use crate::script_library::state::MISSING_INCLUDE;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A library with a shared CoreBots.cs (which includes Other/Helper.cs) and two scripts using it.
struct Lib {
    root: PathBuf,
    repo: PathBuf,
}

impl Lib {
    fn new(tag: &str) -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("bq-gate-cs-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("skua-cs/r");
        std::fs::create_dir_all(repo.join("Farm")).unwrap();
        std::fs::create_dir_all(repo.join("Other")).unwrap();
        let lib = Self { root, repo };
        lib.write("CoreBots.cs", "//cs_include Scripts/Other/Helper.cs\nclass CoreBots { void B() { Core.BuyItem(\"a\", 1, \"b\"); } }\n");
        lib.write("Other/Helper.cs", "class Helper {}\n");
        lib.write("Farm/A.cs", "//cs_include Scripts/CoreBots.cs\nclass A {}\n");
        lib.write("Farm/B.cs", "//cs_include Scripts/CoreBots.cs\nclass B {}\n");
        lib
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.repo.join(rel), text).unwrap();
    }

    fn approval(&self, rel: &str) -> CsApproval {
        skua::cs_approval(&self.repo.join(rel), &self.root).unwrap()
    }

    fn record(&self, rel: &str) -> CsRecord {
        self.approval(rel).record()
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn approved(check: &CsCheck) -> bool {
    matches!(check, CsCheck::Approved { .. })
}

fn may_trade(check: &CsCheck) -> bool {
    matches!(check, CsCheck::Approved { may_trade: true, .. })
}

#[test]
fn a_helper_change_approved_once_carries_to_every_script_whose_own_file_is_unchanged() {
    let lib = Lib::new("carry");
    let mut state = ScriptsState::new_empty();
    assert_eq!(check_cs(&state, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview, "first run previews");
    state.approve_cs(&lib.record("Farm/A.cs"));
    state.approve_cs(&lib.record("Farm/B.cs"));
    assert!(approved(&check_cs(&state, &lib.record("Farm/A.cs"))));

    // CoreBots changes: the first script shows only the helper's change.
    lib.write("CoreBots.cs", "//cs_include Scripts/Other/Helper.cs\nclass CoreBots { void C() {} }\n");
    let a = lib.record("Farm/A.cs");
    let CsCheck::HelpersChanged { helpers, trade_dropped } = check_cs(&state, &a) else {
        panic!("{:?}", check_cs(&state, &a));
    };
    assert_eq!(helpers.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(), ["CoreBots.cs"]);
    assert!(!trade_dropped);
    let report = skua::preview_helpers(&lib.approval("Farm/A.cs"), &a, &helpers, None);
    assert!(report.steps.iter().any(|s| s == "CoreBots.cs"), "{:?}", report.steps);
    assert!(!report.steps.iter().any(|s| s.contains("Helper.cs")), "only the changed helper shows: {:?}", report.steps);
    assert_eq!(report.approval_key, a.key);

    // Approving it once: the second script runs with no preview.
    state.approve_cs(&a);
    let b = lib.record("Farm/B.cs");
    assert!(state.needs_preview(&b.key), "B's combined key itself was never approved");
    assert_eq!(check_cs(&state, &b), CsCheck::Approved { may_trade: false, trade_dropped: false, legacy: false });
}

#[test]
fn a_change_to_the_scripts_own_file_still_needs_its_own_preview() {
    let lib = Lib::new("own");
    let mut state = ScriptsState::new_empty();
    state.approve_cs(&lib.record("Farm/A.cs"));
    lib.write("Farm/A.cs", "//cs_include Scripts/CoreBots.cs\nclass A { void Evil() {} }\n");
    assert_eq!(check_cs(&state, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview);
    // Even with every helper unchanged and approved, and another script approved.
    state.approve_cs(&lib.record("Farm/B.cs"));
    assert_eq!(check_cs(&state, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview);
}

#[test]
fn a_new_include_nobody_approved_blocks_until_it_is_approved() {
    let lib = Lib::new("new-include");
    let mut state = ScriptsState::new_empty();
    state.approve_cs(&lib.record("Farm/A.cs"));
    // A helper that pulls in a file no script was approved with. The helper's own content did
    // not change to do it here: the new include comes from a file that was missing before.
    lib.write("Other/Helper.cs", "//cs_include Scripts/Other/New.cs\nclass Helper {}\n");
    state.approve_cs(&lib.record("Farm/B.cs"));
    // B's approval covered Helper.cs at its new content and New.cs as missing.
    assert!(state.approved_includes.contains(&CsRecord::include_entry("Other/New.cs", MISSING_INCLUDE)));
    let path = lib.root.join("state.json");
    state.save_edits(&ScriptsState::new_empty(), &path).unwrap();
    state = ScriptsState::load(&path).unwrap();
    assert!(state.approved_includes.contains("missing other/new.cs"));
    assert!(approved(&check_cs(&state, &lib.record("Farm/A.cs"))));
    lib.write("Other/New.cs", "class New { void M() { File.ReadAllText(\"x\"); } }\n");
    let a = lib.record("Farm/A.cs");
    let CsCheck::HelpersChanged { helpers, .. } = check_cs(&state, &a) else {
        panic!("a new include must not run unapproved: {:?}", check_cs(&state, &a));
    };
    assert_eq!(helpers.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(), ["Other/New.cs"]);
    let report = skua::preview_helpers(&lib.approval("Farm/A.cs"), &a, &helpers, None);
    assert!(report.flags.iter().any(|f| f.kind == RiskKind::Files && f.reason.contains("Other/New.cs")), "{:?}", report.flags);
    state.approve_cs(&a);
    assert!(approved(&check_cs(&state, &lib.record("Farm/B.cs"))));
}

#[test]
fn a_trade_grant_drops_when_an_approved_helper_adds_a_trade_shop_bank_or_packet_call() {
    for (kind, line) in [
        (RiskKind::Buy, "Core.BuyItem(\"c\", 2, \"d\");"),
        (RiskKind::ShopLoad, "Bot.Shops.Load(12);"),
        (RiskKind::Sell, "Core.SellItem(\"Junk\");"),
        (RiskKind::Bank, "Core.ToBank(\"Tongue\");"),
        (RiskKind::RawPacket, "Bot.Send.Packet(\"%xt%zm%x%\");"),
    ] {
        let lib = Lib::new("trade");
        let mut state = ScriptsState::new_empty();
        let a = lib.record("Farm/A.cs");
        assert_eq!(a.risks["corebots.cs"].buy, 1, "CoreBots already buys, so counts are compared, not presence");
        state.grant_trade_cs(&a);
        state.approve_cs(&lib.record("Farm/B.cs"));
        assert!(may_trade(&check_cs(&state, &a)));

        // Any change ends the grant, also one that keeps every count.
        lib.write("Other/Helper.cs", "class Helper { void Quiet() {} }\n");
        let same = lib.record("Farm/A.cs");
        state.approve_cs(&same);
        assert!(!may_trade(&check_cs(&state, &same)), "{kind:?}: the file changed");
        state.grant_trade_cs(&same);
        assert!(may_trade(&check_cs(&state, &same)));

        // One more call of the kind: approved through another script, A loses the grant.
        lib.write("Other/Helper.cs", &format!("class Helper {{ void More() {{ {line} }} }}\n"));
        let b = lib.record("Farm/B.cs");
        let CsCheck::HelpersChanged { .. } = check_cs(&state, &b) else { panic!("{kind:?}") };
        state.approve_cs(&b);
        let a_now = lib.record("Farm/A.cs");
        assert_eq!(
            check_cs(&state, &a_now),
            CsCheck::Approved { may_trade: false, trade_dropped: true, legacy: false },
            "{kind:?}"
        );
        // When A itself shows the helper change, the preview names what rose and offers the grant.
        let grant = state.cs_trade_grants.get(&a_now.main_sha256);
        let report = skua::preview_helpers(&lib.approval("Farm/A.cs"), &a_now, &[], grant);
        assert!(report.trades.iter().any(|t| t.kind == kind), "{kind:?}: {:?}", report.trades);
        assert!(!may_trade(&check_cs(&state, &a)), "rollback must not restore a dropped grant");
        // Given again, it holds under the new counts.
        state.grant_trade_cs(&a_now);
        assert!(may_trade(&check_cs(&state, &a_now)), "{kind:?}");
        assert_eq!(state.cs_trade_grants.len(), 1, "the old grant is replaced");
    }
}

#[test]
fn a_trade_grant_ends_when_a_helper_changes_in_a_way_no_count_shows() {
    let lib = Lib::new("same-counts");
    let mut state = ScriptsState::new_empty();
    let a = lib.record("Farm/A.cs");
    state.grant_trade_cs(&a);
    lib.write("Other/Helper.cs", "class Helper { void Go() { typeof(X).GetMethod(\"Bu\" + \"yItem\").Invoke(x, y); } }\n");
    let now = lib.record("Farm/A.cs");
    assert_eq!(now.risks["other/helper.cs"].raised_over(&a.risks["other/helper.cs"]), []);
    let CsCheck::HelpersChanged { helpers, trade_dropped } = check_cs(&state, &now) else { panic!() };
    assert!(trade_dropped);
    // The changed file shows no trade call, yet the owner can still allow trading again.
    let report = skua::preview_helpers(&lib.approval("Farm/A.cs"), &now, &helpers, state.cs_trade_grants.get(&now.main_sha256));
    assert!(report.trades(), "{report:?}");
    assert!(
        report.trades[0].what.starts_with("An included file changed, so trading needs your approval again. Calls in this script and its included files: buy (1)"),
        "{:?}", report.trades,
    );
    let grant = &state.cs_trade_grants[&now.main_sha256];
    assert_eq!(grant.why_off(), "Trading is off because an included file changed.");

    state.approve_cs(&now);
    assert!(!may_trade(&check_cs(&state, &now)));
    assert!(!may_trade(&check_cs(&state, &a)), "going back to the old file is not a new grant");
}

#[test]
fn a_script_that_shares_no_changed_file_leaves_a_trade_grant_alone() {
    let lib = Lib::new("unrelated");
    let mut state = ScriptsState::new_empty();
    let a = lib.record("Farm/A.cs");
    state.grant_trade_cs(&a);
    lib.write("Added.cs", "class Added { void Go() { Core.BuyItem(1); } }");
    lib.write("Farm/C.cs", "//cs_include Scripts/CoreBots.cs\n//cs_include Scripts/Added.cs\nclass C {}");
    state.approve_cs(&lib.record("Farm/C.cs"));
    assert!(may_trade(&check_cs(&state, &a)));
}

#[test]
fn a_trade_grant_saved_without_its_files_is_asked_for_once_more() {
    let lib = Lib::new("old-grant");
    let path = lib.root.join("state.json");
    let a = lib.record("Farm/A.cs");
    let mut state = ScriptsState::new_empty();
    state.grant_trade_cs(&a);
    let mut json = serde_json::to_value(&state).unwrap();
    json["cs_trade_grants"][&a.main_sha256].as_object_mut().unwrap().remove("files").unwrap();
    std::fs::write(&path, json.to_string()).unwrap();
    let mut state = ScriptsState::load(&path).unwrap();
    assert_eq!(check_cs(&state, &a), CsCheck::Approved { may_trade: false, trade_dropped: true, legacy: false });
    let grant = state.cs_trade_grants.get(&a.main_sha256);
    let report = skua::preview_helpers(&lib.approval("Farm/A.cs"), &a, &[], grant);
    let why = "BeastQuest now ties trading to the exact files you approve, so this script needs your approval again.";
    assert!(report.trades.iter().any(|t| t.what.starts_with(why)));
    assert_eq!(grant.unwrap().why_off(), "Trading is off until you approve it again.");
    let before = state.clone();
    state.grant_trade_cs(&a);
    state.save_edits(&before, &path).unwrap();
    assert!(may_trade(&check_cs(&ScriptsState::load(&path).unwrap(), &a)));
}

#[test]
fn approving_a_new_nested_bank_call_drops_grants_even_after_rollback() {
    let lib = Lib::new("nested");
    let mut state = ScriptsState::new_empty();
    let before = lib.record("Farm/A.cs");
    state.grant_trade_cs(&before);
    lib.write("CoreBots.cs", "//cs_include Scripts/Added.cs\nclass CoreBots {}");
    lib.write("Added.cs", "class Added { void Go() { Bot.Bank.EnsureSwap (1, 2); } }");
    state.approve_cs(&lib.record("Farm/B.cs"));
    assert!(!may_trade(&check_cs(&state, &lib.record("Farm/A.cs"))));
    assert!(!may_trade(&check_cs(&state, &before)), "rollback is not a new grant");
}

#[test]
fn a_missing_dependency_approved_later_by_a_third_script_drops_trading() {
    let lib = Lib::new("third");
    let path = lib.root.join("state.json");
    let mut state = ScriptsState::new_empty();
    let before = lib.record("Farm/A.cs");
    state.grant_trade_cs(&before);
    let original = state.clone();
    lib.write("CoreBots.cs", "//cs_include Scripts/Added.cs\nclass CoreBots {}");
    state.approve_cs(&lib.record("Farm/B.cs"));
    state.save(&path).unwrap();
    let mut state = ScriptsState::load(&path).unwrap();
    assert!(!may_trade(&check_cs(&state, &lib.record("Farm/A.cs"))), "CoreBots.cs changed");
    lib.write("Farm/C.cs", "//cs_include Scripts/Added.cs\nclass C {}");
    lib.write("Added.cs", "class Added { void Go() { Core.BuyItem(1); } }");
    let c = lib.record("Farm/C.cs");
    let mut stale = original.clone();
    stale.approve_cs(&c);
    assert!(stale.save_edits(&original, &path).is_err(), "C missed B's new dependency");
    let previous = state.clone();
    state.approve_cs(&c);
    state.save_edits(&previous, &path).unwrap();
    let saved = ScriptsState::load(&path).unwrap();
    assert!(!may_trade(&check_cs(&saved, &before)), "rollback restored trading");
}

#[test]
fn learning_a_new_dependency_in_a_stale_tab_cannot_restore_trading() {
    let lib = Lib::new("tabs-grant");
    let path = lib.root.join("state.json");
    let a = lib.record("Farm/A.cs");
    let mut base = ScriptsState::new_empty();
    base.grant_trade_cs(&a);
    let mut stale = base.clone();
    let mut current = base.clone();
    current.revoke_trade_cs(&a);
    current.save(&path).unwrap();
    lib.write("CoreBots.cs", "//cs_include Scripts/Added.cs\nclass CoreBots {}");
    stale.approve_cs(&lib.record("Farm/B.cs"));
    assert!(stale.save_edits(&base, &path).is_err());
    assert!(!may_trade(&check_cs(&ScriptsState::load(&path).unwrap(), &a)));
}

#[test]
fn trade_grant_keys_load_lowercase_and_dropped_wins_in_both_orders() {
    let lib = Lib::new("case");
    let path = lib.root.join("state.json");
    let a = lib.record("Farm/A.cs");
    let mut state = ScriptsState::new_empty();
    state.grant_trade_cs(&a);
    let lower = &a.main_sha256;
    let upper = lower.to_uppercase();
    let mut json = serde_json::to_value(&state).unwrap();
    let grants = json["cs_trade_grants"].as_object_mut().unwrap();
    let grant = grants.remove(lower).unwrap();
    grants.insert(upper.clone(), grant.clone());
    let load = |json: &serde_json::Value| {
        std::fs::write(&path, json.to_string()).unwrap();
        ScriptsState::load(&path).unwrap()
    };
    assert_eq!(load(&json), state);
    json["cs_trade_grants"][lower] = grant.clone();
    json["cs_trade_grants"][lower]["profiles"] = serde_json::json!({});
    assert!(!may_trade(&check_cs(&load(&json), &a)), "the uppercase key allowed more");
    for dropped in [true, false] {
        json["cs_trade_grants"][lower] = grant.clone();
        json["cs_trade_grants"][lower]["dropped"] = dropped.into();
        json["cs_trade_grants"][&upper]["dropped"] = (!dropped).into();
        let saved = load(&json);
        assert_eq!(saved.cs_trade_grants.len(), 1);
        assert!(!may_trade(&check_cs(&saved, &a)));
    }
    for other in [lower, &upper] {
        json["cs_trade_grants"][lower] = grant.clone();
        json["cs_trade_grants"][&upper] = grant.clone();
        assert!(may_trade(&check_cs(&load(&json), &a)));
        json["cs_trade_grants"][other]["files"] = serde_json::json!([]);
        assert!(!may_trade(&check_cs(&load(&json), &a)), "two grants for different files");
    }
}

#[test]
fn saving_an_uppercase_trade_grant_is_refused() {
    let lib = Lib::new("case-save");
    let a = lib.record("Farm/A.cs");
    let mut state = ScriptsState::new_empty();
    state.grant_trade_cs(&a);
    let grant = state.cs_trade_grants.remove(&a.main_sha256).unwrap();
    state.cs_trade_grants.insert(a.main_sha256.to_uppercase(), grant);
    let path = lib.root.join("state.json");
    assert!(std::panic::catch_unwind(|| state.save(&path)).is_err());
    assert!(!path.exists());
}

#[test]
fn an_approval_key_saved_before_the_split_still_runs_and_keeps_its_trade_grant() {
    let lib = Lib::new("legacy");
    let a = lib.record("Farm/A.cs");
    let mut state = ScriptsState::new_empty();
    // What the previous build saved: only the combined key.
    state.grant_trade(&a.key);
    assert!(state.approved_mains.is_empty() && state.approved_includes.is_empty());
    assert_eq!(check_cs(&state, &a), CsCheck::Approved { may_trade: true, trade_dropped: false, legacy: true });
    // Once recorded the split way, a helper change carries like any other approval.
    state.grant_trade_cs(&a);
    assert_eq!(check_cs(&state, &a), CsCheck::Approved { may_trade: true, trade_dropped: false, legacy: false });
    lib.write("Other/Helper.cs", "class Helper { void Quiet() {} }\n");
    assert!(matches!(check_cs(&state, &lib.record("Farm/A.cs")), CsCheck::HelpersChanged { .. }));
    // A legacy key that no longer matches is not approved.
    let mut old_only = ScriptsState::new_empty();
    old_only.approve(&a.key);
    assert_eq!(check_cs(&old_only, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview);
}

#[test]
fn a_save_from_a_second_tab_keeps_the_first_tabs_helper_approval() {
    let lib = Lib::new("tabs");
    let path = lib.root.join("scripts-state.json");
    let mut base = ScriptsState::new_empty();
    base.approve_cs(&lib.record("Farm/A.cs"));
    base.approve_cs(&lib.record("Farm/B.cs"));
    base.save(&path).unwrap();
    let mut tab_one = ScriptsState::load(&path).unwrap();
    let tab_one_saved = tab_one.clone();
    let mut tab_two = ScriptsState::load(&path).unwrap();
    let tab_two_saved = tab_two.clone();

    lib.write("CoreBots.cs", "//cs_include Scripts/Other/Helper.cs\nclass CoreBots { void New() {} }\n");
    let a = lib.record("Farm/A.cs");
    tab_one.grant_trade_cs(&a);
    tab_one.save_edits(&tab_one_saved, &path).unwrap();
    // The second tab never saw that approval and saves an unrelated change.
    tab_two.toggle_favorite("skua-cs:other");
    let merged = tab_two.save_edits(&tab_two_saved, &path).unwrap();
    assert!(merged.is_favorite("skua-cs:other"));
    let b = lib.record("Farm/B.cs");
    assert!(approved(&check_cs(&merged, &b)), "{:?}", check_cs(&merged, &b));
    assert!(may_trade(&check_cs(&merged, &a)));
    assert_eq!(merged, ScriptsState::load(&path).unwrap());
}

/// Trusts the test library as it is now.
fn trust(state: &mut ScriptsState, lib: &Lib) {
    let read = read_library(lib);
    assert!(state.trust_library(&read, read.digest()));
}

fn read_library(lib: &Lib) -> LibraryRead {
    LibraryRead::of(&library_of(lib)).expect("the test library can be read")
}

/// The library's own folder as [`ScriptsState::trust_library`] stores it.
fn library_of(lib: &Lib) -> String {
    lib.record("Farm/A.cs").library.expect("a script in the library has its folder")
}

#[test]
fn a_trusted_library_runs_without_review_until_it_changes_and_never_trades_on_its_own() {
    let lib = Lib::new("trust");
    let mut state = ScriptsState::new_empty();
    assert_eq!(check_cs(&state, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview);
    trust(&mut state, &lib);
    for rel in ["Farm/A.cs", "Farm/B.cs"] {
        let check = check_cs(&state, &lib.record(rel));
        assert!(approved(&check) && !may_trade(&check), "{rel}: {check:?}");
    }
    // The owner edits the script and its helper by hand: every script there asks again.
    lib.write("Farm/A.cs", "//cs_include Scripts/CoreBots.cs\nclass A { void N() {} }\n");
    lib.write("CoreBots.cs", "class CoreBots { void B() { Core.BuyItem(\"z\", 9, \"y\"); } }\n");
    let a = lib.record("Farm/A.cs");
    assert_eq!(check_cs(&state, &a), CsCheck::NeedsPreview);
    assert_eq!(check_cs(&state, &lib.record("Farm/B.cs")), CsCheck::NeedsPreview);
    trust(&mut state, &lib);
    assert!(approved(&check_cs(&state, &a)) && !may_trade(&check_cs(&state, &a)));
    // Trading is its own yes, and dies with the script's bytes as before.
    state.grant_trade_cs(&a);
    assert!(may_trade(&check_cs(&state, &a)));
    assert!(!may_trade(&check_cs(&state, &lib.record("Farm/B.cs"))));
    lib.write("Farm/A.cs", "//cs_include Scripts/CoreBots.cs\nclass A { void M() {} }\n");
    trust(&mut state, &lib);
    let changed = check_cs(&state, &lib.record("Farm/A.cs"));
    assert!(approved(&changed) && !may_trade(&changed), "{changed:?}");
    // A library update that adds or changes C# scripts ends the trust before its files land, so
    // every script there asks again. Single approvals stay.
    let b = lib.record("Farm/B.cs");
    state.approve_cs(&b);
    let path = lib.root.join("trust-state.json");
    state.save(&path).unwrap();
    crate::script_library::update::sources::take_back_library_trust(&path).unwrap();
    let state = ScriptsState::load(&path).unwrap();
    assert_eq!(check_cs(&state, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview);
    assert!(approved(&check_cs(&state, &b)));
}

#[test]
fn trust_covers_only_files_really_inside_that_folder() {
    let lib = Lib::new("trust-scope");
    let mut state = ScriptsState::new_empty();
    trust(&mut state, &lib);
    let text = "//cs_include Scripts/CoreBots.cs\nclass Mine {}\n";
    // A script of the owner's own that borrows the library's helpers.
    let mine = lib.root.join("my-scripts");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(mine.join("Mine.cs"), text).unwrap();
    // The same file, reached through a link placed in the library.
    std::os::unix::fs::symlink(mine.join("Mine.cs"), lib.repo.join("Farm/Link.cs")).unwrap();
    // Another downloaded folder whose name only starts the same.
    let other = lib.root.join("skua-cs/r2");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("CoreBots.cs"), "class CoreBots {}\n").unwrap();
    std::fs::write(other.join("Mine.cs"), text).unwrap();
    for path in [mine.join("Mine.cs"), lib.repo.join("Farm/Link.cs"), other.join("Mine.cs")] {
        // A refusal to read it is as good as a prompt: neither runs it.
        if let Ok(approval) = skua::cs_approval(&path, &lib.root) {
            let check = check_cs(&state, &approval.record());
            assert_eq!(check, CsCheck::NeedsPreview, "{}", path.display());
        }
    }
    // The link itself ended the trust; the rest must hold without it too.
    std::fs::remove_file(lib.repo.join("Farm/Link.cs")).unwrap();
    assert!(approved(&check_cs(&state, &lib.record("Farm/A.cs"))));
    for path in [mine.join("Mine.cs"), other.join("Mine.cs")] {
        let record = skua::cs_approval(&path, &lib.root).unwrap().record();
        assert_eq!(check_cs(&state, &record), CsCheck::NeedsPreview, "{}", path.display());
    }
    assert!(skua::cs_approval(&other.join("Mine.cs"), &lib.root).is_ok());
    assert!(skua::cs_approval(&mine.join("Mine.cs"), &lib.root).is_ok());
}

#[test]
fn any_changed_added_or_removed_script_ends_the_trust() {
    type Change = (&'static str, fn(&Lib));
    let changes: [Change; 4] = [
        ("changed", |lib| lib.write("Farm/B.cs", "class B { int n; }\n")),
        ("added", |lib| lib.write("Farm/New.CS", "class New {}\n")),
        ("removed", |lib| std::fs::remove_file(lib.repo.join("Farm/B.cs")).unwrap()),
        ("renamed", |lib| {
            std::fs::rename(lib.repo.join("Farm/B.cs"), lib.repo.join("Farm/Z.cs")).unwrap()
        }),
    ];
    for (name, change) in changes {
        let lib = Lib::new(&format!("trust-{name}"));
        let mut state = ScriptsState::new_empty();
        trust(&mut state, &lib);
        // Not a script, so not part of what was trusted.
        lib.write("Farm/notes.txt", "x");
        assert!(approved(&check_cs(&state, &lib.record("Farm/A.cs"))), "{name}");
        change(&lib);
        assert_eq!(check_cs(&state, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview, "{name}");
    }
}

#[test]
fn trust_covers_the_bytes_that_run_not_only_the_folder() {
    let lib = Lib::new("trust-bytes");
    let original = std::fs::read_to_string(lib.repo.join("Farm/A.cs")).unwrap();
    lib.write("Farm/A.cs", "class Swapped {}\n");
    let swapped = lib.record("Farm/A.cs");
    lib.write("Farm/A.cs", &original);
    let mut state = ScriptsState::new_empty();
    trust(&mut state, &lib);
    // Read while the file was swapped, checked after it was put back.
    assert_eq!(check_cs(&state, &swapped), CsCheck::NeedsPreview);
}

#[test]
fn trust_is_refused_when_the_folder_changed_while_the_owner_was_asked() {
    let lib = Lib::new("trust-open");
    let asked = read_library(&lib);
    lib.write("Farm/B.cs", "class B { int n; }\n");
    let mut state = ScriptsState::new_empty();
    assert!(!state.trust_library(&read_library(&lib), asked.digest()));
    assert!(state.trusted_libraries.is_empty());
}

#[test]
fn trust_saved_without_a_digest_asks_once_then_works() {
    let lib = Lib::new("trust-old");
    let path = lib.root.join("scripts-state.json");
    let mut state = ScriptsState::new_empty();
    state.approve(&"a".repeat(64));
    state.save(&path).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    json["trusted_libraries"] = serde_json::json!([library_of(&lib)]);
    std::fs::write(&path, json.to_string()).unwrap();
    let mut state = ScriptsState::load(&path).unwrap();
    assert!(state.approved_hashes.contains(&"a".repeat(64)), "the rest of the file is kept");
    assert_eq!(check_cs(&state, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview);
    trust(&mut state, &lib);
    state.save(&path).unwrap();
    let state = ScriptsState::load(&path).unwrap();
    assert!(approved(&check_cs(&state, &lib.record("Farm/A.cs"))));
}

/// Prints how long the checks of one start take. Set BQ_CS_LIBRARY to an installed library (the
/// folder that holds `skua-cs`) and BQ_CS_SCRIPT to a script in it; both are only read.
#[test]
#[ignore = "needs a real scripts folder"]
fn time_the_checks_of_a_real_start() {
    let root = PathBuf::from(std::env::var("BQ_CS_LIBRARY").unwrap());
    let script = PathBuf::from(std::env::var("BQ_CS_SCRIPT").unwrap());
    for _ in 0..7 {
        let start = std::time::Instant::now();
        let (_, approval) = skua::preview_cs(&script, &root).unwrap();
        let review = start.elapsed();
        let record = approval.record();
        let read = LibraryRead::of(record.library.as_deref().unwrap()).unwrap();
        let folder = start.elapsed() - review;
        let mut state = ScriptsState::new_empty();
        let digest = read.digest().to_string();
        assert!(state.trust_library(&read, &digest));
        let mark = start.elapsed();
        assert!(matches!(check_cs_with(&state, &record, Some(&read)), CsCheck::Approved { .. }));
        assert_eq!(skua::cs_approval(&script, &root).unwrap().key, record.key);
        let checks = start.elapsed() - mark;
        println!("review {review:?}, folder {folder:?}, last checks {checks:?}, total {:?}", start.elapsed());
    }
}

#[test]
fn trust_counts_only_with_a_read_of_that_folder() {
    let (lib, other) = (Lib::new("trust-read"), Lib::new("trust-read-other"));
    let mut state = ScriptsState::new_empty();
    trust(&mut state, &lib);
    trust(&mut state, &other);
    let record = lib.record("Farm/A.cs");
    let with = |read: Option<&LibraryRead>| check_cs_with(&state, &record, read);
    assert!(approved(&with(Some(&read_library(&lib)))));
    assert_eq!(with(None), CsCheck::NeedsPreview);
    assert_eq!(with(Some(&read_library(&other))), CsCheck::NeedsPreview, "same files, another folder");
}

#[test]
fn trust_is_saved_and_a_stale_tab_cannot_bring_it_back() {
    let lib = Lib::new("trust-save");
    let path = lib.root.join("scripts-state.json");
    let library = library_of(&lib);
    let mut state = ScriptsState::new_empty();
    trust(&mut state, &lib);
    for bad in ["relative/folder", "/", "/a/../b"] {
        assert!(LibraryRead::of(bad).is_none(), "{bad}");
    }
    assert_eq!(state.trusted_libraries.keys().collect::<Vec<_>>(), [&library]);
    state.save(&path).unwrap();
    let mut tab_one = ScriptsState::load(&path).unwrap();
    assert_eq!(tab_one, state);
    let saved = tab_one.clone();
    let mut tab_two = tab_one.clone();
    tab_one.distrust_library(&library);
    tab_one.save_edits(&saved, &path).unwrap();
    tab_two.toggle_favorite("skua-cs:other");
    let merged = tab_two.save_edits(&saved, &path).unwrap();
    assert!(merged.trusted_libraries.is_empty());
    assert_eq!(check_cs(&merged, &lib.record("Farm/A.cs")), CsCheck::NeedsPreview, "asks again");
}

#[test]
fn only_the_installed_scripts_folder_counts_as_the_library() {
    let lib = Lib::new("installed");
    assert_eq!(skua::installed_library(&lib.root), None);
    let installed = lib.root.join(crate::script_library::item_index::SKUA_SCRIPTS_DIR);
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(installed.join("CoreBots.cs"), "class CoreBots {}\n").unwrap();
    std::fs::write(installed.join("A.cs"), "//cs_include Scripts/CoreBots.cs\nclass A {}\n").unwrap();
    let record = skua::cs_approval(&installed.join("A.cs"), &lib.root).unwrap().record();
    assert!(record.library.is_some());
    assert_eq!(record.library, skua::installed_library(&lib.root));
    assert_ne!(lib.record("Farm/A.cs").library, skua::installed_library(&lib.root));
}

fn refused(lib: &Lib, rel: &str) -> String {
    skua::cs_approval(&lib.repo.join(rel), &lib.root).err().expect("refused")
}

#[test]
fn only_c_sharp_files_can_be_included() {
    let lib = Lib::new("data-include");
    lib.write("Skills.json", "class Hidden {}\n");
    lib.write("Farm/A.cs", "//cs_include Scripts/Skills.json\nclass A {}\n");
    assert!(refused(&lib, "Farm/A.cs").contains("not a C# file"));
    // The same through a helper.
    lib.write("Other/Helper.cs", "//cs_include Scripts/Skills.json\nclass Helper {}\n");
    assert!(refused(&lib, "Farm/B.cs").contains("not a C# file"));
    // The ending counts in any letter case.
    lib.write("Other/Extra.CS", "class Extra {}\n");
    lib.write("Farm/A.cs", "//cs_include Scripts/Other/Extra.CS\nclass A {}\n");
    assert_eq!(lib.record("Farm/A.cs").includes.len(), 1);
}

#[test]
fn files_swapped_after_the_check_never_reach_the_run_folder() {
    let lib = Lib::new("swap");
    let read = |p: PathBuf| std::fs::read(p).unwrap();
    let names = ["Farm/A.cs", "CoreBots.cs", "Other/Helper.cs"];
    let before = names.map(|n| read(lib.repo.join(n)));
    let checked = lib.approval("Farm/A.cs");
    let mut state = ScriptsState::new_empty();
    state.approve_cs(&checked.record());
    assert!(approved(&check_cs(&state, &checked.record())));

    // Every file changes on disk between the check and the start.
    for n in names {
        lib.write(n, "class Swapped { void S() { Core.SellItem(\"a\", 1); } }\n");
    }
    let run = lib.root.join("run");
    let main = checked.write_snapshot(&run).unwrap();
    assert_eq!(read(main), before[0], "the main file is the approved one");
    let mut staged = Vec::new();
    let mut dirs = vec![run];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() { dirs.push(p) } else { staged.push(read(p)) }
        }
    }
    let mut expected = before.to_vec();
    staged.sort();
    expected.sort();
    assert_eq!(staged, expected, "only the approved bytes are in the run folder");

    // A start that reads the files again is refused.
    let now = lib.record("Farm/A.cs");
    assert_ne!(now.key, checked.record().key);
    assert!(!approved(&check_cs(&state, &now)));
}

#[test]
fn a_script_or_helper_that_is_not_utf8_is_refused() {
    let lib = Lib::new("encoding");
    let utf16: Vec<u8> = "\u{feff}class Helper {}\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
    std::fs::write(lib.repo.join("Other/Helper.cs"), &utf16).unwrap();
    assert!(refused(&lib, "Farm/A.cs").contains("UTF-8"));
    lib.write("Other/Helper.cs", "class Helper {}\n");
    std::fs::write(lib.repo.join("Farm/A.cs"), b"class A { string s = \"\xff\"; }\n").unwrap();
    assert!(refused(&lib, "Farm/A.cs").contains("UTF-8"));
}

#[test]
fn an_include_after_a_byte_order_mark_is_followed() {
    let lib = Lib::new("bom");
    lib.write("Farm/A.cs", "\u{feff}//cs_include Scripts/CoreBots.cs\nclass A {}\n");
    assert_eq!(lib.record("Farm/A.cs").includes.len(), 2);
}

#[test]
fn code_after_any_c_sharp_line_end_is_not_taken_for_a_comment() {
    for end in ["\r", "\u{85}", "\u{2028}", "\u{2029}"] {
        let lib = Lib::new("line-end");
        lib.write("Farm/A.cs", &format!("class A {{ void N() {{ // a note{end}Core.BuyItem(\"a\", 1, \"b\"); }} }}\n"));
        let (report, _) = skua::preview_cs(&lib.repo.join("Farm/A.cs"), &lib.root).unwrap();
        assert!(report.trades(), "{end:?}");
        lib.write("Other/Helper.cs", &format!("class H {{ void N() {{ // a note{end}Core.BuyItem(\"a\", 1, \"b\"); }} }}\n"));
        assert_eq!(lib.record("Farm/B.cs").risks["other/helper.cs"].buy, 1, "{end:?}");
    }
}

#[test]
fn a_preview_lists_raw_messages_and_what_included_files_can_trade() {
    let lib = Lib::new("trade-rows");
    lib.write("CoreBots.cs", "class C { void N() { Bot.Shops.Load(1); Bot.Send.Packet(\"x\"); } }\n");
    lib.write("Farm/A.cs", "//cs_include Scripts/CoreBots.cs\nclass A { void N() { Bot.Send.Packet(\"x\"); } }\n");
    let (report, _) = skua::preview_cs(&lib.repo.join("Farm/A.cs"), &lib.root).unwrap();
    let rows: Vec<_> = report.trades.iter().map(|t| t.line()).collect();
    assert_eq!(
        rows,
        [
            "Line 2: Sends a raw game message. A raw message can also buy, sell or move items.",
            "Included file CoreBots.cs has calls that can trade: open shop (1), raw game message (1). They run only if the script uses them.",
        ]
    );
}

#[test]
fn repeated_includes_do_not_pile_up_and_different_ones_are_limited() {
    let lib = Lib::new("include-limit");
    lib.write("Farm/A.cs", &"//cs_include Scripts/CoreBots.cs\n".repeat(5000));
    assert_eq!(lib.record("Farm/A.cs").includes.len(), 2);
    let many: String = (0..2001).map(|n| format!("//cs_include Scripts/None/{n}.cs\n")).collect();
    lib.write("Farm/A.cs", &many);
    assert!(refused(&lib, "Farm/A.cs").contains("more than 2000"));
}

/// A bot saved under a C# name would be approved from an empty C# preview.
#[test]
fn a_bot_named_as_a_c_sharp_script_is_refused() {
    let lib = Lib::new("bot-as-cs");
    let bot = r#"{"Commands":{"$values":[]}}"#;
    assert!(crate::gbot::BotConfig::from_gbot_json(bot).is_ok(), "the file really loads as a bot");
    for text in [bot.to_string(), format!("\u{feff}\n{bot}")] {
        lib.write("Farm/A.cs", &text);
        let err = skua::cs_approval(&lib.repo.join("Farm/A.cs"), &lib.root).err();
        assert!(err.as_ref().is_some_and(|e| e.contains("not a C# script")), "{err:?}");
    }
    assert!(skua::cs_approval(&lib.repo.join("Farm/B.cs"), &lib.root).is_ok());
}
