//! Remembers the last runnable script used by each account (`.cs`, `.gbot`, or `.bqchain`)
//! so the top-bar Run Bot button and Start / Stop hotkey can start it again directly.
//!
//! Stored locally in `last-scripts.json` beside `scripts.json` and `script-options.json`,
//! keyed strictly by the opaque account hash from `run_record::account_hash`.

use grimlite_bot::script_library::ScriptFormat;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A script launched through Farm/Scripts that can be started again via Run Bot or hotkey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LastScript {
    pub title: String,
    pub path: PathBuf,
    pub format: ScriptFormat,
}

impl LastScript {
    /// Only runnable script formats belong here (never Lua plugins).
    pub(crate) fn is_runnable(format: ScriptFormat) -> bool {
        matches!(format, ScriptFormat::Gbot | ScriptFormat::Chain | ScriptFormat::SkuaCs)
    }

    pub(crate) fn display_name(&self) -> String {
        let title = self.title.trim();
        if !title.is_empty() {
            title.to_owned()
        } else {
            self.path
                .file_name()
                .map_or_else(|| "script".to_owned(), |n| n.to_string_lossy().into_owned())
        }
    }
}

/// What the tab's Run Bot button and Start / Stop hotkey should start next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TabLastScript {
    /// The last `.cs`, `.gbot`, or `.bqchain` started via Farm/Scripts (or loaded for this account).
    File(LastScript),
    /// A `.gbot`/chain started directly from the step editor or runner without a file launch.
    LoadedGbot,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LastScriptStore {
    entries: BTreeMap<String, LastScript>,
}

impl LastScriptStore {
    pub(crate) fn path_for(state_path: &Path) -> PathBuf {
        state_path.with_file_name("last-scripts.json")
    }

    pub(crate) fn load(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&raw).unwrap_or_default()
    }

    fn parse(raw: &str) -> Option<Self> {
        let json: Value = serde_json::from_str(raw).ok()?;
        let entries = json.get("entries")?.as_object()?;
        let parsed = entries
            .iter()
            .filter_map(|(k, v)| {
                let title = v.get("title")?.as_str()?.to_owned();
                let path = PathBuf::from(v.get("path")?.as_str()?);
                let format = serde_json::from_value::<ScriptFormat>(v.get("format")?.clone()).ok()?;
                Some((k.clone(), LastScript { title, path, format }))
            })
            .collect();
        Some(Self { entries: parsed })
    }

    fn to_json_pretty(&self) -> Result<String, String> {
        let mut entries = Map::new();
        for (k, v) in &self.entries {
            let format = serde_json::to_value(v.format)
                .map_err(|e| format!("could not encode script format: {e}"))?;
            let mut obj = Map::new();
            obj.insert("title".into(), Value::String(v.title.clone()));
            obj.insert("path".into(), Value::String(v.path.to_string_lossy().into_owned()));
            obj.insert("format".into(), format);
            entries.insert(k.clone(), Value::Object(obj));
        }
        let mut root = Map::new();
        root.insert("entries".into(), Value::Object(entries));
        serde_json::to_string_pretty(&Value::Object(root))
            .map_err(|e| format!("could not encode last scripts: {e}"))
    }

    /// Returns the account's remembered script only if it is a runnable format and still exists.
    pub(crate) fn get(&self, account_hash: &str) -> Option<LastScript> {
        let entry = self.entries.get(account_hash)?;
        (LastScript::is_runnable(entry.format) && entry.path.is_file()).then(|| entry.clone())
    }

    /// Saves `script` for `account_hash` atomically with owner-only permissions on Unix.
    pub(crate) fn set(
        &mut self,
        account_hash: &str,
        script: LastScript,
        store_path: &Path,
    ) -> Result<(), String> {
        if !LastScript::is_runnable(script.format) {
            return Ok(());
        }
        self.entries.insert(account_hash.to_owned(), script);
        self.save(store_path)
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let json = self.to_json_pretty()?;
        let Some(parent) = path.parent() else {
            return Err("last scripts path has no parent directory".into());
        };
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not create settings directory: {e}"))?;
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        write_private(&tmp, json.as_bytes())
            .map_err(|e| format!("could not save last scripts: {e}"))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("could not replace last scripts file: {e}")
        })
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_script_store_persists_per_account_and_skips_missing_files() {
        let dir = std::env::temp_dir().join(format!("bq-last-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store_path = LastScriptStore::path_for(&dir.join("scripts.json"));
        let cs_path = dir.join("Farm.cs");
        let gbot_path = dir.join("Gold.gbot");
        let gone_path = dir.join("Gone.cs");
        std::fs::write(&cs_path, "// cs").unwrap();
        std::fs::write(&gbot_path, "{}").unwrap();
        std::fs::write(&gone_path, "// gone").unwrap();

        let mut store = LastScriptStore::load(&store_path);
        store
            .set(
                "aaaaaaaaaaaaaaaa",
                LastScript {
                    title: "Farm".into(),
                    path: cs_path.clone(),
                    format: ScriptFormat::SkuaCs,
                },
                &store_path,
            )
            .unwrap();
        store
            .set(
                "bbbbbbbbbbbbbbbb",
                LastScript {
                    title: "Gold".into(),
                    path: gbot_path.clone(),
                    format: ScriptFormat::Gbot,
                },
                &store_path,
            )
            .unwrap();
        store
            .set(
                "cccccccccccccccc",
                LastScript {
                    title: "Gone".into(),
                    path: gone_path.clone(),
                    format: ScriptFormat::SkuaCs,
                },
                &store_path,
            )
            .unwrap();
        // Lua plugins must not overwrite or persist.
        store
            .set(
                "aaaaaaaaaaaaaaaa",
                LastScript {
                    title: "Plugin".into(),
                    path: cs_path.clone(),
                    format: ScriptFormat::Lua,
                },
                &store_path,
            )
            .unwrap();
        std::fs::remove_file(&gone_path).unwrap();

        let reloaded = LastScriptStore::load(&store_path);
        assert_eq!(reloaded.get("aaaaaaaaaaaaaaaa").unwrap().path, cs_path);
        assert_eq!(reloaded.get("bbbbbbbbbbbbbbbb").unwrap().path, gbot_path);
        assert!(reloaded.get("cccccccccccccccc").is_none());
        assert!(reloaded.get("dddddddddddddddd").is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&store_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
