//! Library scripts whose own source does not compile, in Skua as here. Each is keyed by the
//! SHA-256 of the exact file, so the note disappears as soon as its author ships a fixed copy.
//! The library stays untouched (owner decision 20261221): BeastQuest names the cause instead.
//! Source: the 20261221 compile sweep of 1,940 entry files (8 failures, all in these files).

const KNOWN: &[(&str, &str)] = &[
    (
        "9d1617ed7593520b22af3087c54b173ad1904e4dc1342a300f1461e332542359",
        "a stray '/' in the file (CS1525)",
    ),
    (
        "01b0185bf22b56bb8379365fe0319cc912ce34f53ea698be4080804ebd9b7576",
        "line 27 stores quest rewards (items) as text (CS0029)",
    ),
    (
        "65a85b318a87a562d5abf546f00bec93947e84823849cecfedea71941d31ad84",
        "its CoreFarms include on line 7 is commented out (CS0246)",
    ),
    (
        "fa9b74f8c309b82486b6cb19d83c2c76237bb82d5bbd7194edd44bd2899dd916",
        "it passes an array where the helper now takes a list (CS1503); it is a template to copy",
    ),
    (
        "291f51ce9041cba59b56579c2d42ccd2d7651e9074d6ba6d5b2e9a074a175639",
        "it uses ArmorOfAwe without including it (CS0246); it is an example to copy",
    ),
    (
        "4094a050a3e04aa8e40445822d42200b244597f58bb3cf12f8d90ae005c6b06d",
        "it uses CoreArmyLite without including it (CS0246); it is a template to copy",
    ),
    (
        "fc76add427da1054ae7b7a000129e45d68c9dd13a3a5a799a16b1f9eec9f121b",
        "line 52 still has the placeholder 'quant' (CS0103); it is a template to fill in",
    ),
    (
        "d2bac16d7e79d3b50043880756672ece87cdcefd2512a9e013ee073b2ec81c63",
        "it still has the placeholder 'quant' (CS0103); it is a template to fill in",
    ),
];

/// The plain-words note for a script file known not to compile because of its own source.
pub(crate) fn known_error(sha256: &str) -> Option<String> {
    KNOWN.iter().find(|(sha, _)| sha.eq_ignore_ascii_case(sha256)).map(|(_, why)| {
        format!(
            "This script has an error in its own file and does not compile here or in Skua: {why}. It needs a fix from its author."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_known_file_has_one_note_and_a_changed_file_has_none() {
        let mut seen = std::collections::BTreeSet::new();
        for (sha, _) in KNOWN {
            assert_eq!(sha.len(), 64);
            assert!(sha.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(seen.insert(*sha), "listed twice: {sha}");
            let note = known_error(&sha.to_uppercase()).expect("listed file has a note");
            assert!(note.contains("needs a fix from its author"));
            assert!(!note.contains('\u{2014}'), "no em dashes in user text");
        }
        assert_eq!(KNOWN.len(), 8);
        assert!(known_error(&"0".repeat(64)).is_none());
    }
}

#[cfg(test)]
mod library_tests {
    /// Against the owner's real library when it is on this machine (read only): each listed
    /// file's preview opens with its note. Skipped where the library is absent.
    #[test]
    fn the_real_library_files_show_their_note_first() {
        let Some(home) = std::env::var_os("HOME") else { return };
        let root = std::path::Path::new(&home).join("Documents/BeastQuest/Scripts");
        let script = root.join("skua-cs/auqw__Scripts/Templates/Examples/Quests/QuestReward[Choose]Template.cs");
        if !script.is_file() {
            return;
        }
        // macOS can keep a remote session out of Documents.
        let Ok(bytes) = std::fs::read(&script) else { return };
        if crate::script_library::sha256_hex(&bytes) != super::KNOWN[6].0 {
            return; // the author changed it, so the note no longer applies
        }
        let (report, _) = crate::script_library::skua::preview_cs(&script, &root).expect("preview");
        assert!(report.steps[0].contains("'quant'"), "{:?}", report.steps.first());
    }
}
