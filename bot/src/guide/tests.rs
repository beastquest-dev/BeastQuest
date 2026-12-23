use super::*;
use serde_json::{Value, json};

fn pack() -> Value {
    json!({
        "marker": (["BQ", "PRIVATE", "GUIDE", "ae71c945"].join("::")),
        "version": 1, "private_terms": ["OrchardClub"],
        "entries": [{
            "kind":"item", "ids":[7, 44], "name":"  Écho Ring ",
            "topic":"style", "advice":"Try a violet trim.",
            "source_file":"colors.md", "source_date":"2025-05-03", "claim":"opinion"
        }]
    })
}

#[test]
fn version_one_before_reputations_still_loads() {
    let mut old = pack();
    old["entries"][0]["topic"] = json!("Cosmetics: Pins");
    let guide = parse(old.to_string().as_bytes()).unwrap();
    assert_eq!(guide.list(Section::Cosmetics).count(), 1);
    assert_eq!(guide.search(" ÉCHO ").count(), 1);
    assert_eq!(guide.search("pINS").count(), 1);
    assert_eq!(guide.search("VIOLET").count(), 1);
    assert_eq!(guide.search("colors.md").count(), 0);
    assert!(Guide::default().is_empty());
}

#[test]
fn browse_and_search_share_one_section_per_entry() {
    let mut data = pack();
    let base = data["entries"][0].clone();
    data["entries"] = json!([]);
    for (kind, topic, section) in [
        ("class", "Garden", Section::Classes),
        ("general", "Classes: Gear", Section::Classes),
        ("general", "Cosmetics: Sets", Section::Cosmetics),
        ("reputation", "Unlocks", Section::Reputations),
        ("general", "Reputations: Routes", Section::Reputations),
        ("map", "Ore", Section::Farming),
        ("quest", "Rewards", Section::Farming),
        ("general", "Farming: Goals", Section::Farming),
        ("item", "Boosts", Section::More),
        ("monster", "Arena", Section::More),
    ] {
        let mut row = base.clone();
        row["kind"] = json!(kind);
        row["topic"] = json!(topic);
        data["entries"].as_array_mut().unwrap().push(row);
        let guide = parse(data.to_string().as_bytes()).unwrap();
        assert_eq!(guide.search("trim").last().unwrap().section(), section);
    }
    let guide = parse(data.to_string().as_bytes()).unwrap();
    assert_eq!(guide.lookup(Kind::Reputation, None, "Écho Ring").len(), 1);
    assert_eq!(Section::ALL.map(|s| guide.list(s).count()), [2, 1, 2, 3, 2]);
}

fn fixture(test: impl FnOnce(&Path, &Path)) {
    let dir = std::env::temp_dir().join(format!(
        "bq-guide-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&dir).unwrap();
    test(&dir, &dir.join("pack.json"));
    fs::remove_dir_all(dir).unwrap();
}

fn write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

fn reject(dir: &Path) {
    let mut warnings = Vec::new();
    assert!(load(dir, |msg| warnings.push(msg)).entries.is_empty());
    assert_eq!(
        warnings,
        ["Ignoring invalid or unreadable local guide pack"]
    );
}

#[test]
fn same_name_and_id_are_scoped_to_kind() {
    let mut data = pack();
    let mut row = data["entries"][0].clone();
    row["kind"] = json!("monster");
    data["entries"].as_array_mut().unwrap().push(row);
    let guide = parse(&serde_json::to_vec(&data).unwrap()).unwrap();
    for kind in [Kind::Item, Kind::Monster] {
        for id in [Some(44), None] {
            let hits = guide.lookup(kind, id, "écho ring");
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].entry.kind, kind);
        }
    }
}

#[test]
fn missing_is_silent_and_empty() {
    fixture(|dir, _| {
        for path in [dir.to_owned(), dir.join("absent")] {
            let guide = load(&path, |_| panic!("normal install warned"));
            for kind in [
                Kind::Item,
                Kind::Quest,
                Kind::Monster,
                Kind::Class,
                Kind::Map,
                Kind::General,
            ] {
                assert!(guide.lookup(kind, Some(7), "Echo").is_empty());
            }
        }
    });
}

#[test]
fn live_item_id_wins_then_exact_name_with_provenance() {
    fixture(|dir, path| {
        let mut data = pack();
        let mut other = data["entries"][0].clone();
        other["ids"] = json!([3]);
        other["claim"] = json!("fact");
        other["source_date"] = json!("2026-04-01");
        data["entries"].as_array_mut().unwrap().push(other);
        write(path, data.to_string().as_bytes());
        let guide = load(dir, |_| panic!("unexpected rejection"));
        let item = crate::state::SimpleItem {
            id: 44,
            name: " ÉCHO RING ".into(),
            ..Default::default()
        };
        let hits = guide.lookup(Kind::Item, Some(item.id), &item.name);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matched_by, MatchBy::Id);
        assert_eq!(
            hits[0].display_line(),
            "Try a violet trim. (2025-05-03, opinion)"
        );
        assert_eq!(guide.lookup(Kind::Item, Some(7), "renamed").len(), 1);
        let hits = guide.lookup(Kind::Item, Some(888), &item.name);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].matched_by, MatchBy::NameOnly);
        assert_eq!(
            hits[0].display_line(),
            "Try a violet trim. (2026-04-01, matched by name only)"
        );
        assert!(guide.lookup(Kind::Item, None, "écho").is_empty());
        assert!(guide.lookup(Kind::Quest, Some(44), &item.name).is_empty());
    });
}

#[test]
fn text_is_inert_and_action_fields_are_invalid() {
    fixture(|dir, path| {
        let mut data = pack();
        let literal = "https://example.invalid /join pretend %xt%";
        data["entries"][0]["advice"] = json!(literal);
        write(path, data.to_string().as_bytes());
        let guide = read(dir).unwrap();
        let line: String = guide.lookup(Kind::Item, Some(7), "")[0].display_line();
        assert_eq!(line, format!("{literal} (2025-05-03, opinion)"));
        for key in ["action", "packet", "url"] {
            let mut bad = data.clone();
            bad["entries"][0][key] = json!(literal);
            write(path, bad.to_string().as_bytes());
            reject(dir);
        }
    });
}

#[test]
fn invalid_files_warn_once_without_echoing_data() {
    fixture(|dir, path| {
        write(path, b"{invalid");
        reject(dir);
        fs::File::create(path)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        reject(dir);
        for (pointer, value) in [
            ("/marker", json!("other")),
            ("/version", json!(2)),
            ("/entries/0/claim", json!("secret")),
            ("/entries/0/kind", json!("unknown")),
            ("/entries/0/ids", json!([-1])),
            ("/entries/0/source_date", json!("2025-02-30")),
            ("/entries/0/advice", json!("a".repeat(4097))),
            ("/entries/0/name", json!("a".repeat(257))),
            ("/entries/0/topic", json!(" ")),
            ("/entries/0/source_file", json!("a".repeat(257))),
        ] {
            let mut data = pack();
            *data.pointer_mut(pointer).unwrap() = value;
            write(path, data.to_string().as_bytes());
            reject(dir);
        }
    });
}

#[cfg(unix)]
#[test]
fn rejects_shared_files_and_links() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    fixture(|dir, path| {
        write(path, pack().to_string().as_bytes());
        for mode in [0o640, 0o604] {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
            reject(dir);
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        let target = dir.join("other");
        fs::rename(path, &target).unwrap();
        symlink(target, path).unwrap();
        reject(dir);
        symlink(dir, dir.join("link")).unwrap();
        reject(&dir.join("link"));
    });
}
