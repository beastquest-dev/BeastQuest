//! Which `.gbot` step types the engine does not run, counted across a folder of scripts. The
//! Scripts preview names unsupported steps per script; this is the library-wide view, used to
//! decide what to support next.

use crate::home_path::HomeDisplay;
use crate::gbot::BotConfig;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnsupportedType {
    pub type_name: String,
    /// Scripts with at least one such step.
    pub scripts: usize,
    /// Steps of this type across all scripts.
    pub steps: usize,
    /// A few file names that use it, for looking one up.
    pub examples: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Census {
    pub scripts_read: usize,
    /// Scripts with at least one step the engine skips, skipped-on-purpose types included.
    pub scripts_with_unsupported: usize,
    /// Scripts with at least one step the engine cannot run (not counting the types skipped on
    /// purpose, see `risk::skipped_on_purpose`).
    pub scripts_with_cannot_run: usize,
    pub unreadable: Vec<(PathBuf, String)>,
    /// Most-used first (by script count, then step count, then name).
    pub unsupported: Vec<UnsupportedType>,
    /// Settings the scripts use on steps BeastQuest runs, but that it does not read: the name,
    /// then how many scripts and how many steps set it.
    pub ignored_settings: BTreeMap<String, (usize, usize)>,
}

/// The settings in one script's JSON that BeastQuest does not read, each with its count. A
/// script using one loads and runs, but that part of it does not happen.
pub fn ignored_settings_in(raw: &Value) -> BTreeMap<String, usize> {
    let is_set = |v: Option<&Value>| match v {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Bool(b)) => *b,
        _ => false,
    };
    let mut out = BTreeMap::new();
    if is_set(raw.get("AutoZone")) {
        out.insert("AutoZone".to_string(), 1);
    }
    let steps = raw
        .get("Commands")
        .and_then(|c| c.get("$values").unwrap_or(c).as_array())
        .into_iter()
        .flatten();
    for step in steps {
        let full = step.get("$type").and_then(Value::as_str).unwrap_or("");
        let name = full.split(',').next().unwrap_or("").rsplit('.').next().unwrap_or("");
        let settings: &[&str] = match name {
            "CmdKill" => &["KillPriority", "AntiCounter"],
            "CmdKillFor" | "CmdShortHunt" => &["KillPriority"],
            "CmdJoin" => &["MapSwf"],
            _ => &[],
        };
        for s in settings {
            if is_set(step.get(*s)) {
                *out.entry(format!("{name}.{s}")).or_insert(0) += 1;
            }
        }
    }
    out
}

/// The step types in one parsed script that the engine skips, each with its count.
pub fn unsupported_in(cfg: &BotConfig) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for cmd in &cfg.commands {
        if let Some(type_name) = cmd.unsupported_type() {
            let name = if type_name.is_empty() { "(no type)" } else { type_name };
            *out.entry(name.to_string()).or_insert(0) += 1;
        }
    }
    out
}

fn gbot_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            gbot_files(&p, out);
        } else if p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gbot"))
        {
            out.push(p);
        }
    }
}

/// Reads every `.gbot` under `dir` (recursively) and counts the unsupported step types.
pub fn census(dir: &Path) -> Census {
    let mut files = Vec::new();
    gbot_files(dir, &mut files);
    let mut by_type: BTreeMap<String, UnsupportedType> = BTreeMap::new();
    let mut c = Census::default();
    for path in files {
        let parsed = super::files::read_text_limited(&path, super::files::MAX_SCRIPT_BYTES)
            .map_err(|e| e.to_string())
            .and_then(|raw| {
                let raw = raw.trim_start_matches('\u{feff}');
                let cfg = BotConfig::from_gbot_json(raw).map_err(|e| e.to_string())?;
                let json = serde_json::from_str(raw).unwrap_or(Value::Null);
                Ok((cfg, ignored_settings_in(&json)))
            });
        let (cfg, ignored) = match parsed {
            Ok(read) => read,
            Err(e) => {
                c.unreadable.push((path, e));
                continue;
            }
        };
        c.scripts_read += 1;
        for (name, n) in ignored {
            let e = c.ignored_settings.entry(name).or_insert((0, 0));
            e.0 += 1;
            e.1 += n;
        }
        let found = unsupported_in(&cfg);
        if !found.is_empty() {
            c.scripts_with_unsupported += 1;
        }
        if found
            .keys()
            .any(|n| crate::script_library::risk::skipped_on_purpose(n).is_none())
        {
            c.scripts_with_cannot_run += 1;
        }
        for (name, n) in found {
            let t = by_type.entry(name.clone()).or_insert_with(|| UnsupportedType {
                type_name: name,
                ..UnsupportedType::default()
            });
            t.scripts += 1;
            t.steps += n;
            if t.examples.len() < 3
                && let Some(f) = path.file_name()
            {
                t.examples.push(f.to_string_lossy().into_owned());
            }
        }
    }
    c.unsupported = by_type.into_values().collect();
    c.unsupported.sort_by(|a, b| {
        b.scripts
            .cmp(&a.scripts)
            .then(b.steps.cmp(&a.steps))
            .then(a.type_name.cmp(&b.type_name))
    });
    c
}

impl Census {
    pub fn to_text(&self) -> String {
        let mut s = format!(
            "{} scripts read, {} could not be read.\n",
            self.scripts_read,
            self.unreadable.len()
        );
        s.push_str(&format!(
            "{} scripts have a step BeastQuest skips; {} of them have one it cannot run (the rest only skip a step on purpose).\n",
            self.scripts_with_unsupported, self.scripts_with_cannot_run
        ));
        if self.unsupported.is_empty() {
            s.push_str("Every step type in these scripts is supported.\n");
        }
        for t in &self.unsupported {
            s.push_str(&format!(
                "{}: {} scripts, {} steps (e.g. {})\n",
                t.type_name,
                t.scripts,
                t.steps,
                t.examples.join(", ")
            ));
        }
        if !self.ignored_settings.is_empty() {
            s.push_str("Settings BeastQuest does not read yet (the step still runs without them):\n");
            for (name, (scripts, uses)) in &self.ignored_settings {
                s.push_str(&format!("  {name}: {scripts} scripts, {uses} uses\n"));
            }
        }
        if !self.unreadable.is_empty() {
            s.push_str("Could not be read:\n");
            for (path, why) in &self.unreadable {
                let name = path.file_name().map_or_else(|| path.shown().to_string(), |n| n.to_string_lossy().into_owned());
                s.push_str(&format!("  {name}: {why}\n"));
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gbot(commands: &str) -> String {
        format!(r#"{{"Commands":{{"$values":[{commands}]}}}}"#)
    }

    #[test]
    fn counts_scripts_and_steps_most_used_first() {
        let dir = std::env::temp_dir().join(format!("bq-census-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let a = r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdMadeUpA, Grimoire"}"#;
        let b = r#"{"$type":"Grimoire.Botting.Commands.Misc.CmdMadeUpB, Grimoire"}"#;
        let join = r#"{"$type":"Grimoire.Botting.Commands.Map.CmdJoin, Grimoire","Map":"battleon"}"#;
        std::fs::write(dir.join("one.gbot"), gbot(&format!("{a},{a},{join}"))).unwrap();
        std::fs::write(dir.join("sub/two.gbot"), gbot(&format!("{b},{a}"))).unwrap();
        std::fs::write(dir.join("three.gbot"), gbot(join)).unwrap();
        std::fs::write(dir.join("bad.gbot"), "not json").unwrap();
        let c = census(&dir);
        assert_eq!(c.scripts_read, 3);
        assert_eq!(c.unreadable.len(), 1);
        assert_eq!(c.scripts_with_unsupported, 2);
        assert_eq!(c.scripts_with_cannot_run, 2);
        let names: Vec<(&str, usize, usize)> =
            c.unsupported.iter().map(|t| (t.type_name.as_str(), t.scripts, t.steps)).collect();
        assert_eq!(names, vec![("CmdMadeUpA", 2, 3), ("CmdMadeUpB", 1, 1)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn counts_settings_that_are_not_read() {
        let raw = serde_json::json!({"AutoZone": "Zone A", "Commands": {"$values": [
            {"$type": "Combat.CmdKill, Grimoire", "Monster": "*", "KillPriority": "id-1", "AntiCounter": true},
            {"$type": "Combat.CmdKill, Grimoire", "Monster": "*", "KillPriority": "", "AntiCounter": false},
            {"$type": "Map.CmdJoin, Grimoire", "Map": "town", "MapSwf": "a.swf"},
            {"$type": "Map.CmdJoin, Grimoire", "Map": "town"},
        ]}});
        let found: Vec<(String, usize)> = ignored_settings_in(&raw).into_iter().collect();
        let want = [("AutoZone", 1), ("CmdJoin.MapSwf", 1), ("CmdKill.AntiCounter", 1), ("CmdKill.KillPriority", 1)];
        assert_eq!(found, want.map(|(n, c)| (n.to_string(), c)));
    }

    /// Any folder of community bots: set `BQ_CENSUS_DIR` and run with `--nocapture`.
    #[test]
    fn folder_census() {
        let Some(dir) = std::env::var_os("BQ_CENSUS_DIR").map(PathBuf::from) else {
            return;
        };
        let c = census(&dir);
        println!("FOLDER CENSUS\n{}", c.to_text());
        // Follower presets sit beside the bots in the same collections.
        let (mut read, mut failed, mut dirs) = (0, Vec::new(), vec![dir]);
        while let Some(d) = dirs.pop() {
            for p in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()) {
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"))
                    && let Ok(raw) = std::fs::read_to_string(&p)
                    && raw.contains("SkillList")
                {
                    match crate::maid::config::MaidConfig::from_json(&raw) {
                        Ok(_) => read += 1,
                        Err(e) => failed.push(format!("{}: {e}", p.shown())),
                    }
                }
            }
        }
        println!("{read} follower presets read, {} could not be read.\n{}", failed.len(), failed.join("\n"));
        assert!(c.scripts_read > 0);
    }

    /// The owner's real library: prints every step type the engine skips, most-used first.
    /// Skipped when the library is not on this machine.
    #[test]
    fn real_library_census() {
        let dir = crate::script_library::default_library_root().join("gbot");
        // macOS can keep a remote session out of Documents.
        if std::fs::read_dir(&dir).is_err() {
            eprintln!("no readable library at {}; census skipped", dir.shown());
            return;
        }
        let c = census(&dir);
        println!("UNSUPPORTED CENSUS\n{}", c.to_text());
        assert!(c.scripts_read > 0);
    }
}
