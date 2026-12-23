//! Library update tests: no network, a fake source, scratch libraries in the temp folder.

use super::*;
use crate::privacy::SavedProxy;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";
const REPO: &str = "owner/gbots";

/// No approvals saved.
fn no_state() -> PathBuf {
    std::env::temp_dir().join("bq-update-no-such-state.json")
}

fn apply(root: &Path, repo: &str, commit: &str, zip: &[u8], fault: FaultPoint) -> Result<UpdateReport, String> {
    apply_update(root, repo, commit, zip, &no_state(), fault)
}

fn install(root: &Path, source: &OfferedSource, commit: &str, zip: &[u8], fault: FaultPoint) -> Result<UpdateReport, String> {
    install_source(root, source, commit, zip, &no_state(), fault)
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bq-update-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn entry(rel: &str, bytes: &[u8]) -> IndexEntry {
    IndexEntry {
        id: format!("gbot:owner__gbots/{rel}"),
        title: file_stem(rel),
        format: ScriptFormat::Gbot,
        category: "Other".into(),
        tags: vec![],
        keywords: vec![],
        source_repo: REPO.into(),
        author: String::new(),
        description: String::new(),
        path: format!("gbot/owner__gbots/{rel}"),
        original_path: rel.into(),
        sha256: sha256_hex(bytes),
        size: bytes.len() as u64,
        runnable: true,
        also_in: vec![],
        commit: String::new(),
    }
}

/// A library with two files from one source, plus one file in `My scripts`.
fn library(tag: &str) -> PathBuf {
    let root = scratch(tag);
    let files: [(&str, &[u8]); 2] = [("a.gbot", b"{\"Author\":\"one\"}"), ("dir/b.gbot", b"{\"Author\":\"two\"}")];
    let mut entries = Vec::new();
    for (rel, bytes) in files {
        let p = root.join("gbot/owner__gbots").join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
        entries.push(entry(rel, bytes));
    }
    let index = ScriptIndex {
        version: INDEX_VERSION,
        generated: "2026-12-20T00:00:00.000Z".into(),
        sources: vec![SourceRepo {
            repo: REPO.into(),
            url: format!("https://github.com/{REPO}"),
            commit: OLD.into(),
        }],
        entries,
        data_files: vec![],
    };
    std::fs::write(root.join("index.json"), serde_json::to_string_pretty(&index).unwrap()).unwrap();
    std::fs::write(root.join("index.csv"), "old csv\r\n").unwrap();
    std::fs::create_dir_all(root.join(MY_SCRIPTS_DIR)).unwrap();
    std::fs::write(root.join(MY_SCRIPTS_DIR).join("mine.gbot"), b"mine").unwrap();
    root
}

/// Every file under `root` with its bytes.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// A GitHub-style archive: one top folder, the commit as the archive comment.
fn archive(commit: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (path, bytes) in files {
            z.start_file(format!("gbots-{commit}/{path}"), opts).unwrap();
            z.write_all(bytes).unwrap();
        }
        z.set_comment(commit.to_string()).unwrap();
        z.finish().unwrap();
    }
    buf.into_inner()
}

fn new_release() -> Vec<u8> {
    archive(
        NEW,
        &[
            ("a.gbot", b"{\"Author\":\"one, new\"}"),
            ("dir/b.gbot", b"{\"Author\":\"two, new\"}"),
            ("c.gbot", b"{\"Author\":\"three\"}"),
            ("README.md", b"not a script"),
        ],
    )
}

#[test]
fn update_swaps_in_changed_and_new_files_and_pins_the_commit() {
    let root = library("ok");
    let report = apply(&root, REPO, NEW, &new_release(), FaultPoint::default()).unwrap();
    assert_eq!((report.updated, report.added, report.unchanged), (2, 1, 0), "{report:?}");
    assert_eq!(report.from, OLD);
    assert_eq!(std::fs::read(root.join("gbot/owner__gbots/a.gbot")).unwrap(), b"{\"Author\":\"one, new\"}");
    assert!(root.join("gbot/owner__gbots/c.gbot").exists());
    assert!(!root.join("gbot/owner__gbots/README.md").exists());
    let lib = crate::script_library::Library::load(&root).unwrap();
    assert_eq!(lib.sources[0].commit, NEW);
    let a = lib.entries.iter().find(|e| e.entry.original_path == "a.gbot").unwrap();
    assert_eq!(a.entry.commit, NEW);
    assert_eq!(a.entry.author, "one, new");
    assert_eq!(std::fs::read(root.join(MY_SCRIPTS_DIR).join("mine.gbot")).unwrap(), b"mine");
    assert!(!root.join(STAGING_DIR).exists(), "staging is cleared");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn interrupted_update_leaves_the_library_byte_identical() {
    // Three files move in this update; stop before each move and after the last one.
    for at in 0..=3 {
        for crash in [false, true] {
            let root = library("interrupt");
            let before = snapshot(&root);
            let err = apply(
                &root,
                REPO,
                NEW,
                &new_release(),
                FaultPoint {
                    after_moves: Some(at),
                    crash,
                },
            )
            .unwrap_err();
            assert!(err.contains("interrupted"), "{err}");
            if crash {
                // As after a crash: the next start puts everything back.
                recover(&root).unwrap();
            }
            assert_eq!(snapshot(&root), before, "after stopping at move {at} (crash: {crash})");
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}

#[test]
fn bad_download_changes_nothing() {
    let root = library("bad");
    let before = snapshot(&root);
    // The archive names another commit.
    let wrong = archive(OLD, &[("a.gbot", b"x")]);
    assert!(apply(&root, REPO, NEW, &wrong, FaultPoint::default()).unwrap_err().contains("does not hold commit"));
    // Not an archive at all.
    assert!(apply(&root, REPO, NEW, b"garbage", FaultPoint::default()).is_err());
    // A path that climbs out of the library.
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        z.start_file("gbots-x/../../evil.gbot", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"x").unwrap();
        z.set_comment(NEW.to_string()).unwrap();
        z.finish().unwrap();
    }
    assert!(apply(&root, REPO, NEW, &buf.into_inner(), FaultPoint::default()).unwrap_err().contains("unsafe path"));
    assert_eq!(snapshot(&root), before);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_edited_file_survives_the_update() {
    let root = library("edited");
    let edited = root.join("gbot/owner__gbots/a.gbot");
    std::fs::write(&edited, b"my own change").unwrap();
    let report = apply(&root, REPO, NEW, &new_release(), FaultPoint::default()).unwrap();
    assert_eq!(report.kept_edited, vec!["gbot/owner__gbots/a.gbot".to_string()]);
    assert_eq!(std::fs::read(&edited).unwrap(), b"my own change");
    // The other file still updated.
    assert_eq!(std::fs::read(root.join("gbot/owner__gbots/dir/b.gbot")).unwrap(), b"{\"Author\":\"two, new\"}");
    // The kept file keeps its old index record and old pin.
    let lib = crate::script_library::Library::load(&root).unwrap();
    let a = lib.entries.iter().find(|e| e.entry.original_path == "a.gbot").unwrap();
    assert_eq!(a.entry.sha256, sha256_hex(b"{\"Author\":\"one\"}"));
    assert_eq!(a.entry.commit, OLD);
    let _ = std::fs::remove_dir_all(&root);
}

struct CountingNet {
    calls: Cell<usize>,
}

impl UpdateNet for CountingNet {
    fn latest_commit(&self, _repo: &str) -> Result<String, String> {
        self.calls.set(self.calls.get() + 1);
        Ok(NEW.into())
    }
    fn download_archive(&self, _repo: &str, _commit: &str) -> Result<Vec<u8>, String> {
        self.calls.set(self.calls.get() + 1);
        Err("not in tests".into())
    }
}

#[test]
fn update_check_makes_no_connection_without_a_proxy() {
    let sources = vec![SourceRepo {
        repo: REPO.into(),
        url: String::new(),
        commit: OLD.into(),
    }];
    let probes = Cell::new(0);
    let connects = Cell::new(0);
    for saved in [SavedProxy::Off, SavedProxy::Broken("bad file".into())] {
        let r = check_for_updates(&sources, || {
            open_route(
                &saved,
                |url| {
                    probes.set(probes.get() + 1);
                    Ok(url.clone())
                },
                |_| {
                    connects.set(connects.get() + 1);
                    Ok(CountingNet { calls: Cell::new(0) })
                },
            )
        });
        let why = r.unwrap_err();
        assert!(why.contains("not checked"), "{why}");
    }
    assert_eq!((probes.get(), connects.get()), (0, 0), "no probe and no connection");

    // A proxy whose gate is blocked or still checking: asked, never connected through.
    let down = SavedProxy::On(reqwest::Url::parse("socks5h://127.0.0.1:1").unwrap());
    let why = check_for_updates(&sources, || {
        open_route(&down, |_| Err("the proxy could not be reached".into()), |_| {
            connects.set(connects.get() + 1);
            Ok(CountingNet { calls: Cell::new(0) })
        })
    })
    .unwrap_err();
    assert!(why.contains("not checked") && why.contains("could not be reached"), "{why}");
    assert_eq!(connects.get(), 0);

    // The connection goes through the route the gate hands out, not the saved proxy itself.
    let relay = reqwest::Url::parse("socks5h://127.0.0.1:40000").unwrap();
    let used = std::cell::RefCell::new(None);
    let up = SavedProxy::On(reqwest::Url::parse("socks5h://10.64.0.1:1080").unwrap());
    let _ = open_route(&up, |_| Ok(relay.clone()), |url| {
        *used.borrow_mut() = Some(url.clone());
        Ok(CountingNet { calls: Cell::new(0) })
    });
    assert_eq!(used.into_inner(), Some(relay));

    // With a working proxy the check runs and finds the newer commit.
    let up = SavedProxy::On(reqwest::Url::parse("socks5h://127.0.0.1:9050").unwrap());
    let statuses = check_for_updates(&sources, || {
        open_route(&up, |url| Ok(url.clone()), |_| Ok(CountingNet { calls: Cell::new(0) }))
    })
    .unwrap();
    assert!(statuses[0].has_update());
}

// ------------------------------------------------------------------ the community skill file

const SKUA: &str = "auqw/Scripts";
const NEWER: &str = "3333333333333333333333333333333333333333";
const SKILLS_AT: &str = "skua-cs/auqw__Scripts/Skills/AdvancedSkills.json";
const SKILLS_V1: &[u8] = br#"{"Test Lancer": {"Base": {"skills": [{"skillId": 1}]}}}"#;
const SKILLS_V2: &[u8] = br#"{"Test Lancer": {"Base": {"skills": [{"skillId": 2}]}}}"#;

/// A library with one Skua script from auqw/Scripts and no data file yet.
fn skua_library(tag: &str) -> PathBuf {
    let root = scratch(tag);
    let core = b"// core".as_slice();
    let p = root.join("skua-cs/auqw__Scripts/CoreBots.cs");
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, core).unwrap();
    let mut e = entry("CoreBots.cs", core);
    e.id = "skua-cs:auqw__Scripts/CoreBots.cs".into();
    e.format = ScriptFormat::SkuaCs;
    e.source_repo = SKUA.into();
    e.path = "skua-cs/auqw__Scripts/CoreBots.cs".into();
    e.runnable = false;
    let index = ScriptIndex {
        version: INDEX_VERSION,
        generated: "2026-12-20T00:00:00.000Z".into(),
        sources: vec![SourceRepo {
            repo: SKUA.into(),
            url: String::new(),
            commit: OLD.into(),
        }],
        entries: vec![e],
        data_files: vec![],
    };
    std::fs::write(root.join("index.json"), serde_json::to_string_pretty(&index).unwrap()).unwrap();
    root
}

fn skua_release(commit: &str, skills: &[u8]) -> Vec<u8> {
    archive(
        commit,
        &[
            ("CoreBots.cs", b"// core".as_slice()),
            ("Skills/AdvancedSkills.json", skills),
            ("Skills/UserAdvancedSkills.json", b"{}"),
            ("Skills/advancedskills.json", b"{}"),
            ("Skills/Other.json", b"{}"),
            ("Farm/Skills/AdvancedSkills.json", b"{}"),
            ("config.json", b"{}"),
            ("SkuaScriptsGenerator/x.json", b"{}"),
        ],
    )
}

fn index_of(root: &Path) -> ScriptIndex {
    parse_index(&std::fs::read_to_string(root.join("index.json")).unwrap()).unwrap()
}

fn json_files(root: &Path) -> Vec<String> {
    snapshot(root)
        .into_keys()
        .filter(|p| p.ends_with(".json") && p != "index.json")
        .collect()
}

#[test]
fn only_the_skills_file_is_kept() {
    let root = skua_library("skills-only");
    let report = apply(&root, SKUA, NEW, &skua_release(NEW, SKILLS_V1), FaultPoint::default()).unwrap();
    assert_eq!(json_files(&root), vec![item_index::ITEM_INDEX_FILE.to_string(), SKILLS_AT.to_string()]);
    assert!(item_index::ItemIndex::load(&root).unwrap().is_some());
    assert_eq!(std::fs::read(root.join(SKILLS_AT)).unwrap(), SKILLS_V1);
    assert_eq!((report.added, report.updated, report.unchanged), (1, 0, 1), "{report:?}");
    assert_eq!(report.data_changed, vec![SKILLS_AT.to_string()]);
    // Another source's file at the same path is not a data file.
    assert!(!is_data_file(REPO, SKILLS_DATA_FILE));
    assert!(is_data_file("AUQW/scripts", SKILLS_DATA_FILE));
    assert!(!is_data_file(SKUA, "Skills/advancedskills.json"));
    // Where the class setups and C# runs look for it.
    assert_eq!(
        crate::engine::skill_rules::find_rules_file(&root),
        Some(std::fs::canonicalize(root.join(SKILLS_AT)).unwrap())
    );
    let scripts_root =
        crate::script_library::skua::scripts_root_for(&root.join("skua-cs/auqw__Scripts/CoreBots.cs"), &root).unwrap();
    assert!(scripts_root.join("Skills").join("AdvancedSkills.json").is_file());
    assert_eq!(SKILLS_DATA_FILE, crate::engine::skill_rules::RULES_FILE);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn skills_file_needs_approval_and_hash() {
    use crate::engine::skill_rules::{CommunitySkills, CommunityStatus};
    let root = skua_library("skills-approval");
    apply(&root, SKUA, NEW, &skua_release(NEW, SKILLS_V1), FaultPoint::default()).unwrap();
    let index = index_of(&root);
    assert_eq!(index.data_files.len(), 1);
    let d = &index.data_files[0];
    assert_eq!(
        (d.path.as_str(), d.original_path.as_str(), d.source_repo.as_str(), d.commit.as_str()),
        (SKILLS_AT, SKILLS_DATA_FILE, SKUA, NEW)
    );
    assert_eq!(d.sha256, sha256_hex(SKILLS_V1));
    assert_eq!(d.size, SKILLS_V1.len() as u64);

    // Read only once the owner approved these exact bytes, the way a script is approved.
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    let c = CommunitySkills::load(&root, &state.approved_hashes);
    assert_eq!(c.status, CommunityStatus::WaitingForApproval { sha256: d.sha256.clone() });
    assert!(c.is_empty());
    state.approve(&d.sha256);
    let c = CommunitySkills::load(&root, &state.approved_hashes);
    assert!(c.is_loaded(), "{:?}", c.status);
    assert_eq!(c.len(), 1);

    // The same bytes again change nothing.
    let report = apply(&root, SKUA, NEWER, &skua_release(NEWER, SKILLS_V1), FaultPoint::default()).unwrap();
    assert!(report.data_changed.is_empty(), "{report:?}");
    assert_eq!(report.unchanged, 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn changed_skills_file_badged() {
    use crate::engine::skill_rules::{CommunitySkills, CommunityStatus};
    let root = skua_library("skills-changed");
    apply(&root, SKUA, NEW, &skua_release(NEW, SKILLS_V1), FaultPoint::default()).unwrap();
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.approve(&sha256_hex(SKILLS_V1));

    // A newer commit badges the source, like any changed script.
    struct Upstream;
    impl UpdateNet for Upstream {
        fn latest_commit(&self, _repo: &str) -> Result<String, String> {
            Ok(NEWER.into())
        }
        fn download_archive(&self, _repo: &str, _commit: &str) -> Result<Vec<u8>, String> {
            Err("not in tests".into())
        }
    }
    let statuses = check_sources(&Upstream, &index_of(&root).sources);
    assert!(statuses[0].has_update());

    let report = apply(&root, SKUA, NEWER, &skua_release(NEWER, SKILLS_V2), FaultPoint::default()).unwrap();
    assert_eq!((report.updated, report.added), (1, 0), "{report:?}");
    assert_eq!(report.data_changed, vec![SKILLS_AT.to_string()]);
    assert_eq!(index_of(&root).data_files[0].sha256, sha256_hex(SKILLS_V2));
    assert_eq!(index_of(&root).data_files[0].commit, NEWER);
    // The old approval does not cover the new bytes.
    let c = CommunitySkills::load(&root, &state.approved_hashes);
    assert_eq!(
        c.status,
        CommunityStatus::WaitingForApproval {
            sha256: sha256_hex(SKILLS_V2)
        }
    );

    // An owner's own edit is never overwritten, and keeps its record.
    std::fs::write(root.join(SKILLS_AT), b"{\"mine\": {}}").unwrap();
    let later = "4444444444444444444444444444444444444444";
    let report = apply(&root, SKUA, later, &skua_release(later, SKILLS_V1), FaultPoint::default()).unwrap();
    assert_eq!(report.kept_edited, vec![SKILLS_AT.to_string()]);
    assert!(report.data_changed.is_empty());
    assert_eq!(std::fs::read(root.join(SKILLS_AT)).unwrap(), b"{\"mine\": {}}");
    assert_eq!(index_of(&root).data_files[0].sha256, sha256_hex(SKILLS_V2));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn skills_file_never_runs() {
    let root = skua_library("skills-never-runs");
    apply(&root, SKUA, NEW, &skua_release(NEW, SKILLS_V1), FaultPoint::default()).unwrap();
    let lib = crate::script_library::Library::load_from(&root, None).unwrap();
    assert!(
        lib.entries.iter().all(|e| !e.entry.path.ends_with(".json")),
        "the data file is listed as a script"
    );
    assert!(lib.entries.iter().all(|e| e.entry.path != SKILLS_AT));
    let index = index_of(&root);
    assert!(index.entries.iter().all(|e| !e.path.ends_with(".json")));
    assert_eq!(index.data_files.len(), 1);
    // No script format takes a .json file.
    assert_eq!(format_for(SKUA, SKILLS_DATA_FILE), None);
    // The CSV lists scripts only.
    let csv = std::fs::read_to_string(root.join("index.csv")).unwrap();
    assert!(!csv.contains("AdvancedSkills"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn interrupted_skills_update_leaves_the_library_byte_identical() {
    for at in 0..=1 {
        for crash in [false, true] {
            let root = skua_library("skills-interrupt");
            let before = snapshot(&root);
            let err = apply(
                &root,
                SKUA,
                NEW,
                &skua_release(NEW, SKILLS_V1),
                FaultPoint {
                    after_moves: Some(at),
                    crash,
                },
            )
            .unwrap_err();
            assert!(err.contains("interrupted"), "{err}");
            if crash {
                recover(&root).unwrap();
            }
            assert_eq!(snapshot(&root), before, "after stopping at move {at} (crash: {crash})");
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}

/// Done 1 and 7 at a library update: the item index is rebuilt right after the update, so the
/// changed C# script's row describes the new file.
#[test]
fn an_update_rebuilds_the_item_index() {
    let root = scratch("items");
    let farm = |item: &str| {
        format!(
            "using Skua.Core.Interfaces;\npublic class Farm\n{{\n    public void ScriptMain(IScriptInterface bot) => Bot.Drops.Add(\"{item}\");\n    public IScriptInterface Bot => IScriptInterface.Instance;\n}}\n"
        )
    };
    let old = farm("Old Pelt");
    let rel = "Pyre/Farm.cs";
    let lib_rel = format!("skua-cs/{}/{rel}", repo_dir(SKUA_REPO));
    std::fs::create_dir_all(root.join(&lib_rel).parent().unwrap()).unwrap();
    std::fs::write(root.join(&lib_rel), &old).unwrap();
    let index = ScriptIndex {
        version: INDEX_VERSION,
        generated: String::new(),
        data_files: vec![],
        sources: vec![SourceRepo { repo: SKUA_REPO.into(), url: String::new(), commit: OLD.into() }],
        entries: vec![IndexEntry {
            id: format!("skua-cs:{}/{rel}", repo_dir(SKUA_REPO)),
            title: "Farm".into(),
            format: ScriptFormat::SkuaCs,
            category: "Other".into(),
            tags: vec![],
            keywords: vec![],
            source_repo: SKUA_REPO.into(),
            author: String::new(),
            description: String::new(),
            path: lib_rel.clone(),
            original_path: rel.into(),
            sha256: sha256_hex(old.as_bytes()),
            size: old.len() as u64,
            runnable: false,
            also_in: vec![],
            commit: String::new(),
        }],
    };
    std::fs::write(root.join("index.json"), serde_json::to_string_pretty(&index).unwrap()).unwrap();
    item_index::refresh(&root, None).unwrap().expect("built before the update");

    let new = farm("New Pelt");
    let report = apply(&root, SKUA_REPO, NEW, &archive(NEW, &[(rel, new.as_bytes())]), FaultPoint::default()).unwrap();
    assert_eq!(report.updated, 1, "{report:?}");
    let msg = report.item_index.expect("the item index was rebuilt");
    assert!(msg.contains("1 read again"), "{msg}");
    let lib = crate::script_library::Library::read_only(&root).unwrap();
    let f = lib.facts(0).expect("joined");
    assert!(!f.stale, "rebuilt with the update");
    assert!(f.facts.item("New Pelt").is_some() && f.facts.item("Old Pelt").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

/// Titles and tags come from community files; index.csv writes a formula as text.
#[test]
fn index_csv_writes_formulas_as_text() {
    let mut e = entry("x.gbot", b"{}");
    e.title = "=HYPERLINK(\"http://x\",\"y\")".into();
    e.tags = vec!["@SUM(1)".into()];
    e.author = "+1".into();
    let csv = index_csv(&[e]);
    let row = csv.lines().nth(1).unwrap();
    assert!(row.contains(",\"'=HYPERLINK(\"\"http://x\"\",\"\"y\"\")\","), "{row}");
    assert!(row.contains(",'@SUM(1),") && row.contains(",'+1,"), "{row}");
}

// ------------------------------------------------------------------ the first download

const GBOTS: &str = "Froztt13/Grimlite-Ri";
const LANCER: &[u8] = br#"{"Author":"one","Commands":{"$values":[]}}"#;

/// A source that answers with one archive and counts what it was asked.
struct FakeSource {
    zip: Result<Vec<u8>, String>,
    asked: std::cell::RefCell<Vec<String>>,
}

impl FakeSource {
    fn new(zip: Vec<u8>) -> Self {
        Self { zip: Ok(zip), asked: Default::default() }
    }
}

impl UpdateNet for FakeSource {
    fn latest_commit(&self, repo: &str) -> Result<String, String> {
        self.asked.borrow_mut().push(format!("latest {repo}"));
        Ok(NEW.into())
    }
    fn download_archive(&self, repo: &str, commit: &str) -> Result<Vec<u8>, String> {
        self.asked.borrow_mut().push(format!("zip {repo} {commit}"));
        self.zip.clone()
    }
}

/// A first download with no approvals saved yet.
fn first(root: &Path, repo: &str, net: &dyn UpdateNet) -> Result<UpdateReport, String> {
    download_source(root, repo, net, &no_state())
}

fn first_release() -> Vec<u8> {
    archive(
        NEW,
        &[
            ("bots/Lancer.gbot", LANCER),
            ("bots/dir/Two.gbot", b"{\"Author\":\"two\"}"),
            ("plugins/helper.lua", b"-- lua"),
            ("src/main.rs", b"fn main() {}"),
            ("LICENSE", b"licence text"),
        ],
    )
}

#[test]
fn first_download_fills_an_empty_or_missing_library() {
    use crate::script_library::Library;
    for missing in [false, true] {
        let base = scratch("first");
        let root = if missing { base.join("BeastQuest/Scripts") } else { base.clone() };
        assert!(Library::load_from(&root, None).is_err(), "nothing to list yet");
        let net = FakeSource::new(first_release());
        let report = first(&root, GBOTS, &net).unwrap();
        assert!(report.is_first());
        assert_eq!((report.added, report.updated, report.unchanged), (3, 0, 0), "{report:?}");
        assert_eq!(*net.asked.borrow(), vec![format!("latest {GBOTS}"), format!("zip {GBOTS} {NEW}")]);

        let lib = Library::load_from(&root, None).unwrap();
        assert_eq!(lib.entries.len(), 3);
        assert_eq!(lib.sources.len(), 1);
        assert_eq!((lib.sources[0].repo.as_str(), lib.sources[0].commit.as_str()), (GBOTS, NEW));
        assert_eq!(lib.sources[0].url, format!("https://github.com/{GBOTS}"));
        assert_eq!(std::fs::read(root.join("gbot/Froztt13__Grimlite-Ri/bots/Lancer.gbot")).unwrap(), LANCER);
        assert!(!root.join(STAGING_DIR).exists());
        // Downloading approves nothing: every script still asks before its first run.
        let state = crate::script_library::state::ScriptsState::new_empty();
        assert!(lib.entries.iter().all(|e| !state.approved_hashes.contains(&e.entry.sha256)));

        // A second source joins the first, and the usual update works on both.
        let report = first(&root, SKUA, &FakeSource::new(skua_release(NEW, SKILLS_V1))).unwrap();
        assert!(report.is_first());
        let lib = Library::load_from(&root, None).unwrap();
        assert_eq!((lib.entries.len(), lib.sources.len()), (4, 2));
        let report = apply(&root, SKUA, NEWER, &skua_release(NEWER, SKILLS_V2), FaultPoint::default()).unwrap();
        assert_eq!((report.updated, report.is_first()), (1, false), "{report:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[test]
fn first_download_keeps_my_scripts() {
    let root = scratch("first-mine");
    std::fs::create_dir_all(root.join(MY_SCRIPTS_DIR)).unwrap();
    std::fs::write(root.join(MY_SCRIPTS_DIR).join("mine.gbot"), b"{}").unwrap();
    first(&root, GBOTS, &FakeSource::new(first_release())).unwrap();
    assert_eq!(std::fs::read(root.join(MY_SCRIPTS_DIR).join("mine.gbot")).unwrap(), b"{}");
    let lib = crate::script_library::Library::load_from(&root, None).unwrap();
    assert_eq!(lib.entries.iter().filter(|e| e.mine).count(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn broken_first_download_leaves_nothing_behind() {
    let good = first_release();
    let broken: Vec<(&str, Result<Vec<u8>, String>)> = vec![
        ("cut short", Ok(good[..good.len() / 2].to_vec())),
        ("not an archive", Ok(b"<html>busy</html>".to_vec())),
        ("empty", Ok(Vec::new())),
        ("another commit", Ok(archive(OLD, &[("a.gbot", LANCER)]))),
        ("no scripts in it", Ok(archive(NEW, &[("README.md", b"hello")]))),
        ("connection lost", Err("the download stopped before it finished".into())),
    ];
    for (what, zip) in broken {
        let base = scratch("first-broken");
        let root = base.join("BeastQuest/Scripts");
        let net = FakeSource { zip, asked: Default::default() };
        assert!(first(&root, GBOTS, &net).is_err(), "{what}");
        assert!(!base.join("BeastQuest").exists(), "{what}: a folder was left behind");
        // Trying again with a good download works.
        first(&root, GBOTS, &FakeSource::new(good.clone())).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[test]
fn interrupted_first_download_is_undone() {
    let source = offered(GBOTS).unwrap();
    for at in 0..=3 {
        for crash in [false, true] {
            let base = scratch("first-interrupt");
            let root = base.join("BeastQuest/Scripts");
            let fault = FaultPoint { after_moves: Some(at), crash };
            let err = install(&root, source, NEW, &first_release(), fault).unwrap_err();
            assert!(err.contains("interrupted"), "{err}");
            if crash {
                recover(&root).unwrap();
            }
            assert!(snapshot(&base).is_empty(), "after stopping at move {at} (crash: {crash})");
            assert!(crash || !base.join("BeastQuest").exists(), "folders were left at move {at}");
            install(&root, source, NEW, &first_release(), FaultPoint::default()).unwrap();
            let _ = std::fs::remove_dir_all(&base);
        }
    }
}

#[test]
fn a_library_that_cannot_be_read_is_replaced_and_its_index_kept() {
    let root = scratch("first-damaged");
    first(&root, GBOTS, &FakeSource::new(first_release())).unwrap();
    // The owner edited one script, and then the index was damaged.
    let edited = root.join("gbot/Froztt13__Grimlite-Ri/bots/dir/Two.gbot");
    std::fs::write(&edited, b"my own change").unwrap();
    let damaged = b"{\"version\":1,\"entr";
    std::fs::write(root.join("index.json"), damaged).unwrap();
    let before = snapshot(&root);

    // A broken download changes nothing here either.
    assert!(first(&root, GBOTS, &FakeSource::new(b"x".to_vec())).is_err());
    let fault = FaultPoint { after_moves: Some(0), crash: false };
    assert!(install(&root, offered(GBOTS).unwrap(), NEW, &first_release(), fault).is_err());
    assert_eq!(snapshot(&root), before);

    let report = first(&root, GBOTS, &FakeSource::new(first_release())).unwrap();
    let kept = report.old_index.clone().expect("the old index was kept");
    assert_eq!(std::fs::read(root.join(kept)).unwrap(), damaged);
    // The untouched scripts are listed again in place; the edited one stays as it is.
    assert_eq!(report.added, 2, "{report:?}");
    assert_eq!(report.kept_edited.len(), 1);
    assert_eq!(std::fs::read(&edited).unwrap(), b"my own change");
    let lib = crate::script_library::Library::load_from(&root, None).unwrap();
    assert_eq!(lib.entries.len(), 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn only_offered_sources_can_be_downloaded_first() {
    let root = scratch("first-unknown");
    let net = FakeSource::new(first_release());
    assert!(first(&root, "someone/else", &net).unwrap_err().contains("not a source"));
    assert!(net.asked.borrow().is_empty(), "nothing was asked of the network");
    assert!(snapshot(&root).is_empty());
    // Every offer says where it lives and what its licence is.
    let mut seen = std::collections::HashSet::new();
    for s in OFFERED {
        check_repo_name(s.repo).unwrap();
        assert!(seen.insert(s.repo.to_lowercase()), "{} is listed twice", s.repo);
        assert!(s.url().starts_with("https://github.com/") && !s.holds.is_empty());
        assert!(!s.licence_label().is_empty());
    }
    assert_eq!(offered(GBOTS).unwrap().licence_label(), "GPL-3.0");
    assert_eq!(offered(SKUA).unwrap().licence_label(), NO_LICENCE);
    let _ = std::fs::remove_dir_all(&root);
}

/// The real archives, when a developer has them: `BQ_SOURCE_ZIPS` names a folder of
/// `<owner>_<name>.zip` files. Prints counts and times; opens no connection.
#[test]
fn real_source_archives_install_into_an_empty_library() {
    let Some(dir) = std::env::var_os("BQ_SOURCE_ZIPS").map(PathBuf::from) else {
        println!("skipped: BQ_SOURCE_ZIPS is not set");
        return;
    };
    let root = scratch("first-real");
    for s in OFFERED {
        let zip = std::fs::read(dir.join(format!("{}.zip", s.repo.replace('/', "_")))).unwrap();
        let commit = String::from_utf8(zip::ZipArchive::new(std::io::Cursor::new(&zip)).unwrap().comment().to_vec()).unwrap();
        let t = std::time::Instant::now();
        let r = install(&root, s, &commit, &zip, FaultPoint::default()).unwrap();
        println!("{}: {} added, {} same, {} kept, {:?}, {} MB", s.repo, r.added, r.unchanged, r.kept_edited.len(), t.elapsed(), zip.len() / 1024 / 1024);
        assert!(r.kept_edited.is_empty() && r.added > 0);
    }
    let lib = crate::script_library::Library::load_from(&root, None).unwrap();
    println!("listed {}, rejected {}", lib.entries.len(), lib.rejected);
    assert_eq!(lib.rejected, 0);
    let _ = std::fs::remove_dir_all(&root);
}

/// A press goes direct only with no proxy saved and a gate that lets this run connect directly.
#[test]
fn a_press_goes_direct_only_when_no_proxy_is_set_or_required() {
    let on = SavedProxy::On(reqwest::Url::parse("socks5h://127.0.0.1:9050").unwrap());
    assert_eq!(way_for(&SavedProxy::Off, true), PressWay::Direct);
    assert_eq!(way_for(&on, false), PressWay::Proxy);
    for (saved, gate_direct, says) in [
        (SavedProxy::Off, false, "needs a proxy"),
        (on, true, "after a restart"),
        (SavedProxy::Broken("bad file".into()), true, "bad file"),
        (SavedProxy::Broken("bad file".into()), false, "bad file"),
    ] {
        let PressWay::Refused(why) = way_for(&saved, gate_direct) else { panic!("not refused: {says}") };
        assert!(why.contains(says), "{why}");
    }
}

// ------------------------------------------------------------------ review findings

/// Finding 1: a direct route asks again before each request and all through the download.
#[test]
fn a_direct_download_stops_when_the_proxy_setting_changes() {
    let client = || crate::privacy::check::client_builder(None).unwrap();
    let net = ProxyNet::build(client(), Some(|| false)).unwrap();
    assert_eq!(net.latest_commit(GBOTS).unwrap_err(), DIRECT_STOPPED);
    assert_eq!(net.download_archive(GBOTS, NEW).unwrap_err(), DIRECT_STOPPED);

    let asked = Cell::new(0);
    let err = read_download(std::io::repeat(7), || {
        asked.set(asked.get() + 1);
        asked.get() <= 3
    })
    .unwrap_err();
    assert_eq!((err.as_str(), asked.get()), (DIRECT_STOPPED, 4), "it stops at the next piece");
    assert_eq!(read_download(&b"all of it"[..], || true).unwrap(), b"all of it");
}

/// Finding 2: a folder in the library that is a link is never written through.
#[cfg(unix)]
#[test]
fn a_linked_folder_never_takes_a_download_outside_the_library() {
    use std::os::unix::fs::symlink;
    for linked in ["gbot", "gbot/Froztt13__Grimlite-Ri", "gbot/Froztt13__Grimlite-Ri/bots", STAGING_DIR] {
        let base = scratch("linked");
        let (root, outside) = (base.join("Scripts"), base.join("outside"));
        std::fs::create_dir_all(outside.join("keep")).unwrap();
        std::fs::write(outside.join("keep/mine.txt"), b"mine").unwrap();
        std::fs::create_dir_all(root.join(linked).parent().unwrap()).unwrap();
        symlink(&outside, root.join(linked)).unwrap();
        let err = first(&root, GBOTS, &FakeSource::new(first_release())).unwrap_err();
        assert!(err.contains("is a link"), "{linked}: {err}");
        assert_eq!(snapshot(&outside).into_keys().collect::<Vec<_>>(), ["keep/mine.txt"], "{linked}");
        assert!(!root.join("index.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
    // A link in place of one script is the owner's: kept, and what it points at is untouched.
    let base = scratch("linked-file");
    let root = base.join("Scripts");
    first(&root, GBOTS, &FakeSource::new(first_release())).unwrap();
    let script = root.join("gbot/Froztt13__Grimlite-Ri/bots/Lancer.gbot");
    std::fs::write(base.join("mine.gbot"), LANCER).unwrap();
    std::fs::remove_file(&script).unwrap();
    symlink(base.join("mine.gbot"), &script).unwrap();
    let newer = archive(NEWER, &[("bots/Lancer.gbot", b"{\"Author\":\"new\"}")]);
    let report = apply(&root, GBOTS, NEWER, &newer, FaultPoint::default()).unwrap();
    assert_eq!(report.kept_edited.len(), 1, "{report:?}");
    assert_eq!(std::fs::read(base.join("mine.gbot")).unwrap(), LANCER);
    let _ = std::fs::remove_dir_all(&base);
}

/// Finding 3: a crash right after the new index is in place keeps the new files with it.
#[test]
fn a_crash_after_the_new_index_keeps_the_new_files() {
    let root = library("after-index");
    let fault = FaultPoint { after_moves: Some(4), crash: true };
    apply(&root, REPO, NEW, &new_release(), fault).unwrap_err();
    assert!(root.join(STAGING_DIR).exists());
    assert_eq!(index_of(&root).sources[0].commit, NEW, "the new index is in charge");
    assert_eq!(recover(&root).unwrap(), 0);
    assert!(!root.join(STAGING_DIR).exists());
    for e in index_of(&root).entries {
        assert_eq!(sha256_hex(&std::fs::read(root.join(&e.path)).unwrap()), e.sha256, "{}", e.path);
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Finding 4: when files can't be put back, the only copies of them stay, and a later try works.
#[test]
fn a_failed_undo_keeps_the_only_copies() {
    let root = library("undo-fails");
    let before = snapshot(&root);
    let fault = FaultPoint { after_moves: Some(3), crash: true };
    apply(&root, REPO, NEW, &new_release(), fault).unwrap_err();
    // A folder in the way of the file to put back.
    let live = root.join("gbot/owner__gbots/a.gbot");
    std::fs::remove_file(&live).unwrap();
    std::fs::create_dir_all(live.join("in the way")).unwrap();
    let backups = || snapshot(&root).into_iter().filter(|(p, _)| p.contains("/backup/")).map(|(_, b)| b).collect::<Vec<_>>();
    for _ in 0..2 {
        let err = recover(&root).unwrap_err();
        assert!(err.contains("are kept in"), "{err}");
        assert!(backups().contains(&b"{\"Author\":\"one\"}".to_vec()), "the only copy is still there");
    }
    // The same undo runs when an update fails by itself, and a new download waits for it.
    assert!(apply(&root, REPO, NEW, &new_release(), FaultPoint::default()).unwrap_err().contains("are kept in"));
    std::fs::remove_dir_all(&live).unwrap();
    recover(&root).unwrap();
    assert_eq!(snapshot(&root), before);

    // A record that can't be read is no reason to drop the copies either.
    let run = root.join(STAGING_DIR).join("damaged");
    std::fs::create_dir_all(run.join("backup")).unwrap();
    std::fs::write(run.join("backup/a.gbot"), b"only copy").unwrap();
    std::fs::write(run.join(JOURNAL_FILE), b"{").unwrap();
    assert!(recover(&root).is_err());
    assert!(run.join("backup/a.gbot").exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// Finding 5: a recovery waits for a download that is being put in place.
#[test]
fn a_recovery_waits_for_a_download_in_progress() {
    let root = scratch("recover-waits");
    let staged = root.join(STAGING_DIR).join("active/new/a.gbot");
    let held = hold_library();
    std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
    std::fs::write(&staged, b"x").unwrap();
    let (tell, done) = std::sync::mpsc::channel();
    let at = root.clone();
    let check = std::thread::spawn(move || {
        let r = recover(&at);
        tell.send(()).unwrap();
        r
    });
    assert!(done.recv_timeout(Duration::from_millis(300)).is_err(), "it did not wait");
    assert!(staged.exists(), "an active download's files were cleared");
    drop(held);
    check.join().unwrap().unwrap();
    assert!(!staged.exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// Finding 7: a first download takes back an earlier "Don't ask again", and nothing else.
#[test]
fn newly_downloaded_scripts_ask_even_after_dont_ask_again() {
    use crate::script_library::gate::{CsCheck, check_cs};
    use crate::script_library::skua::{cs_approval, installed_library};
    use crate::script_library::state::ScriptsState;
    let base = scratch("trust");
    let (root, state_path) = (base.join("Scripts"), base.join("state.json"));
    let release = |commit: &str| archive(commit, &[("CoreBots.cs", b"// core".as_slice()), ("Farm.cs", b"// farm")]);
    let dir = root.join("skua-cs/auqw__Scripts");
    std::fs::create_dir_all(&dir).unwrap();
    let mut state = ScriptsState::new_empty();
    let library = installed_library(&root).unwrap();
    let read = crate::script_library::skua::LibraryRead::of(&library).unwrap();
    assert!(state.trust_library(&read, read.digest()));
    let approved = sha256_hex(b"approved before");
    state.approve(&approved);
    state.save(&state_path).unwrap();

    // A download that never arrives, or arrives broken, changes no choice. Nor does a source
    // with no C# scripts.
    let good = release(NEW);
    for zip in [Err("lost".to_string()), Ok(good[..good.len() / 2].to_vec()), Ok(release(OLD)), Ok(archive(NEW, &[("x.md", b"x")]))] {
        let net = FakeSource { zip, asked: Default::default() };
        assert!(download_source(&root, SKUA, &net, &state_path).is_err());
        assert_eq!(ScriptsState::load(&state_path).unwrap().trusted_libraries.len(), 1);
    }
    download_source(&root, GBOTS, &FakeSource::new(first_release()), &state_path).unwrap();
    assert_eq!(ScriptsState::load(&state_path).unwrap().trusted_libraries.len(), 1);

    download_source(&root, SKUA, &FakeSource::new(release(NEW)), &state_path).unwrap();
    let state = ScriptsState::load(&state_path).unwrap();
    assert!(state.trusted_libraries.is_empty());
    assert!(state.approved_hashes.contains(&approved), "single approvals stay");
    let record = cs_approval(&dir.join("Farm.cs"), &root).unwrap().record();
    assert_eq!(check_cs(&state, &record), CsCheck::NeedsPreview);

    // With choices that can't be read or saved, nothing lands.
    let (root2, bad) = (base.join("Other"), base.join("bad.json"));
    std::fs::write(&bad, b"{").unwrap();
    assert!(download_source(&root2, SKUA, &FakeSource::new(release(NEW)), &bad).is_err());
    assert!(!root2.exists());
    let _ = std::fs::remove_dir_all(&base);
}

/// An update that adds or changes C# scripts makes them ask again; one that brings the same
/// scripts, or arrives broken, leaves "Don't ask again" alone.
#[test]
fn updated_scripts_ask_again_after_dont_ask_again() {
    use crate::script_library::gate::{CsCheck, check_cs};
    use crate::script_library::skua::{cs_approval, installed_library};
    use crate::script_library::state::ScriptsState;
    const CORE: (&str, &[u8]) = ("CoreBots.cs", b"// core");
    let changed: [&[(&str, &[u8])]; 2] = [
        &[CORE, ("Farm.cs", b"// farm, changed")],
        &[CORE, ("Farm.cs", b"// farm"), ("New.cs", b"// new")],
    ];
    for files in changed {
        let base = scratch("trust-update");
        let (root, state_path) = (base.join("Scripts"), base.join("state.json"));
        let same = [CORE, ("Farm.cs", b"// farm".as_slice())];
        download_source(&root, SKUA, &FakeSource::new(archive(NEW, &same)), &state_path).unwrap();
        let mut state = ScriptsState::new_empty();
        let library = installed_library(&root).unwrap();
        let read = crate::script_library::skua::LibraryRead::of(&library).unwrap();
    assert!(state.trust_library(&read, read.digest()));
        state.save(&state_path).unwrap();
        let trusted = || !ScriptsState::load(&state_path).unwrap().trusted_libraries.is_empty();

        apply_update(&root, SKUA, NEWER, &archive(NEWER, &same), &state_path, FaultPoint::default()).unwrap();
        assert!(trusted(), "nothing changed");
        let later = "4444444444444444444444444444444444444444";
        let zip = archive(later, files);
        assert!(apply_update(&root, SKUA, later, &zip[..zip.len() / 2], &state_path, FaultPoint::default()).is_err());
        assert!(trusted(), "a broken update changed nothing");

        // Choices that can't be saved: the update doesn't land.
        let before = snapshot(&root);
        let bad = base.join("bad.json");
        std::fs::write(&bad, b"{").unwrap();
        assert!(apply_update(&root, SKUA, later, &zip, &bad, FaultPoint::default()).is_err());
        assert_eq!(snapshot(&root), before);

        // The trust ends before the first file moves.
        let fault = FaultPoint { after_moves: Some(0), crash: false };
        assert!(apply_update(&root, SKUA, later, &zip, &state_path, fault).is_err());
        assert!(!trusted());
        apply_update(&root, SKUA, later, &zip, &state_path, FaultPoint::default()).unwrap();
        let state = ScriptsState::load(&state_path).unwrap();
        let script = root.join("skua-cs/auqw__Scripts").join(files.last().unwrap().0);
        let record = cs_approval(&script, &root).unwrap().record();
        assert_eq!(check_cs(&state, &record), CsCheck::NeedsPreview);
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// A copy that can't be looked at is an error, never "not there": the staging folder stays whole
/// until the copies can be put back.
#[cfg(unix)]
#[test]
fn an_unreadable_backup_is_never_taken_for_a_missing_one() {
    use std::os::unix::fs::PermissionsExt;
    let root = library("undo-unreadable");
    let before = snapshot(&root);
    let fault = FaultPoint { after_moves: Some(3), crash: true };
    apply(&root, REPO, NEW, &new_release(), fault).unwrap_err();
    let run = std::fs::read_dir(root.join(STAGING_DIR)).unwrap().next().unwrap().unwrap().path();
    let backup = run.join("backup");
    let mode = |m| std::fs::set_permissions(&backup, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let err = recover(&root);
    let journal_kept = run.join(JOURNAL_FILE).exists();
    mode(0o755);
    let err = err.unwrap_err();
    assert!(err.contains("could not look at") && err.contains("are kept in"), "{err}");
    assert!(journal_kept, "the record of what to put back was dropped");
    recover(&root).unwrap();
    assert_eq!(snapshot(&root), before);
    let _ = std::fs::remove_dir_all(&root);
}

/// The one download folder left behind by a crash.
fn left_run(root: &Path) -> PathBuf {
    std::fs::read_dir(root.join(STAGING_DIR)).unwrap().next().unwrap().unwrap().path()
}

/// Recovery acts only on files its own download listed, whatever the record says.
#[test]
fn a_record_that_names_other_files_is_refused() {
    let mine = "gbot/owner__gbots/mine.gbot".to_string();
    for had_old in [true, false] {
        let root = library("foreign-move");
        std::fs::write(root.join(&mine), b"mine").unwrap();
        apply(&root, REPO, NEW, &new_release(), FaultPoint { after_moves: Some(1), crash: true }).unwrap_err();
        let run = left_run(&root);
        let backup = run.join("backup").join(&mine);
        std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
        std::fs::write(&backup, b"planted").unwrap();
        let journal = Journal { version: 1, moves: vec![Move { path: mine.clone(), had_old }] };
        write_json_atomic(&run.join(JOURNAL_FILE), &journal).unwrap();
        let err = recover(&root).unwrap_err();
        assert!(err.contains("not part of it"), "{err}");
        assert_eq!(std::fs::read(root.join(&mine)).unwrap(), b"mine");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A download folder or record that others may write to, or a link, is never acted on.
#[cfg(unix)]
#[test]
fn a_download_others_could_have_changed_is_not_recovered() {
    use std::os::unix::fs::PermissionsExt;
    let open = |p: &Path| std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o777)).unwrap();
    for part in ["", "run", JOURNAL_FILE, "index.json", "link"] {
        let root = library("open-run");
        apply(&root, REPO, NEW, &new_release(), FaultPoint { after_moves: Some(2), crash: true }).unwrap_err();
        let run = left_run(&root);
        assert_eq!(std::fs::metadata(&run).unwrap().permissions().mode() & 0o777, 0o700);
        match part {
            "" => open(&root.join(STAGING_DIR)),
            "run" => open(&run),
            "link" => {
                let away = root.join("away.json");
                std::fs::rename(run.join(JOURNAL_FILE), &away).unwrap();
                std::os::unix::fs::symlink(&away, run.join(JOURNAL_FILE)).unwrap();
            }
            file => open(&run.join(file)),
        }
        let before = snapshot(&root);
        assert!(recover(&root).is_err(), "{part}");
        assert_eq!(snapshot(&root), before, "{part}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// An edit made after a crash is the owner's: undoing the download leaves it alone.
#[test]
fn undoing_a_download_keeps_a_later_edit() {
    let root = library("undo-edit");
    apply(&root, REPO, NEW, &new_release(), FaultPoint { after_moves: Some(3), crash: true }).unwrap_err();
    let base = root.join("gbot/owner__gbots");
    std::fs::write(base.join("a.gbot"), b"edited").unwrap();
    std::fs::write(base.join("c.gbot"), b"edited too").unwrap();
    recover(&root).unwrap();
    assert_eq!(std::fs::read(base.join("a.gbot")).unwrap(), b"edited");
    assert_eq!(std::fs::read(base.join("c.gbot")).unwrap(), b"edited too");
    assert_eq!(std::fs::read(base.join("dir/b.gbot")).unwrap(), b"{\"Author\":\"two\"}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A script that can't be read may hold an edit, so it is kept.
#[cfg(unix)]
#[test]
fn a_script_that_cannot_be_read_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let root = library("unreadable-live");
    let live = root.join("gbot/owner__gbots/a.gbot");
    std::fs::write(&live, b"edited").unwrap();
    let mode = |m| std::fs::set_permissions(&live, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let report = apply(&root, REPO, NEW, &new_release(), FaultPoint::default());
    mode(0o644);
    assert_eq!(report.unwrap().kept_edited, ["gbot/owner__gbots/a.gbot"]);
    assert_eq!(std::fs::read(&live).unwrap(), b"edited");
    let _ = std::fs::remove_dir_all(&root);
}

/// "Also in" says another source has the very same file, so it goes when either side changes.
#[test]
fn a_changed_script_forgets_its_former_copies() {
    let root = library("also-in");
    let copy = |repo: &str, path: &str| Location { repo: repo.into(), path: path.into() };
    let mut index = index_of(&root);
    // a.gbot changes here; b.gbot stays the same.
    index.entries[0].also_in = vec![copy("other/bots", "a.gbot")];
    index.entries[0].tags = vec!["other/bots".into(), "farm".into()];
    index.entries[1].also_in = vec![copy("other/bots", "b.gbot")];
    // A script of another source that this source used to hold a copy of.
    let mut theirs = entry("theirs.gbot", b"{\"Author\":\"theirs\"}");
    theirs.id = "gbot:other__bots/theirs.gbot".into();
    theirs.source_repo = "other/bots".into();
    theirs.path = "gbot/other__bots/theirs.gbot".into();
    theirs.also_in = vec![copy(REPO, "c.gbot")];
    index.entries.push(theirs);
    index.sources.push(SourceRepo { repo: "other/bots".into(), url: String::new(), commit: OLD.into() });
    write_json_atomic(&root.join("index.json"), &index).unwrap();
    let zip = archive(
        NEW,
        &[
            ("a.gbot", b"{\"Author\":\"one, new\"}".as_slice()),
            ("dir/b.gbot", b"{\"Author\":\"two\"}"),
            ("c.gbot", b"{\"Author\":\"three\"}"),
        ],
    );
    apply(&root, REPO, NEW, &zip, FaultPoint::default()).unwrap();
    let index = index_of(&root);
    let find = |id: &str| index.entries.iter().find(|e| e.id.ends_with(id)).unwrap();
    assert!(find("/a.gbot").also_in.is_empty());
    assert!(!find("/a.gbot").tags.iter().any(|t| t == "other/bots"));
    assert_eq!(find("/dir/b.gbot").also_in.len(), 1, "still the same file");
    assert!(find("/theirs.gbot").also_in.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_request_is_only_sent_on_within_github() {
    let ask = |url: &str, before, open| may_follow(&reqwest::Url::parse(url).unwrap(), before, open);
    assert!(ask("https://api.github.com/repositories/1", 1, true).is_ok());
    assert!(ask("https://codeload.github.com/a/b/zip/x", 1, true).is_ok());
    for bad in [
        "http://api.github.com/x",
        "https://api.github.com:8443/x",
        "https://api.github.com.example.org/x",
        "https://example.org/x",
        "https://127.0.0.1/x",
    ] {
        assert!(ask(bad, 1, true).is_err(), "{bad}");
    }
    assert!(ask("https://api.github.com/x", 1, false).is_err(), "the direct route was closed");
    assert!(ask("https://api.github.com/x", 6, true).is_err(), "a loop");
}

#[test]
fn a_long_answer_is_refused() {
    assert_eq!(read_answer(&b"12345"[..], 5).unwrap(), "12345");
    assert!(read_answer(&b"123456"[..], 5).is_err());
    assert!(read_answer(std::io::repeat(b'a'), 1000).is_err());
}

#[test]
fn a_header_gives_a_limited_number_of_tags() {
    let many: Vec<String> = (0..500).map(|i| format!("t{}", i % 200)).collect();
    let m = read_meta(ScriptFormat::SkuaCs, &format!("/*\nname: x\ntags: {}\n*/\n", many.join(",")), "x.cs");
    assert_eq!(m.keywords.len(), MAX_HEADER_TAGS);
    assert_eq!(m.keywords[..2], ["t0", "t1"]);
}
