//! Negative evidence from the optional local Skua compile sweep. A failed check
//! can remove a suggestion only. This cache has no role in start or approval.
use super::{Guide, Library, ScriptFormat};
use crate::script_library::{sha256_hex, skua};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize)]
pub struct CompileIssues {
    // Main file digest as a quick lookup, then the digest of the complete source set.
    failed: BTreeMap<String, Vec<String>>,
}

fn bounded(path: &Path) -> Option<Vec<u8>> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    crate::script_library::files::read_limited(path, LIMIT).ok()
}

impl CompileIssues {
    pub fn cache_path(helper: &Path) -> Option<PathBuf> {
        let contracts = helper.with_file_name("BeastQuest.ScriptApi.dll");
        let runner = sha256_hex(&bounded(helper)?);
        let api = sha256_hex(&bounded(&contracts)?);
        Some(
            dirs::cache_dir()?
                .join("BeastQuest")
                .join("Script Checks")
                .join(format!("v1-{runner}-{api}.json")),
        )
    }

    pub(super) fn local() -> Option<Self> {
        let helper = skua::skua_runner_status().ok()?.helper;
        let cache = Self::cache_path(&helper)?;
        serde_json::from_slice(&bounded(&cache)?).ok()
    }

    pub fn record(&mut self, checked: &skua::CsApproval) {
        self.failed
            .entry(checked.main_sha256.clone())
            .or_default()
            .push(checked.key.clone());
    }

    pub(super) fn annotate(&self, lib: &Library, guides: &mut [Guide]) {
        for (row, guide) in lib.entries.iter().zip(guides) {
            let e = &row.entry;
            if !guide.indexed || e.format != ScriptFormat::SkuaCs || guide.helper {
                continue;
            }
            let Some(failures) = self.failed.get(&e.sha256.to_ascii_lowercase()) else {
                continue;
            };
            if let Ok(check) = skua::cs_approval(&lib.file_path(e), &lib.root)
                && failures.contains(&check.key)
            {
                guide.warning = Some(
                    "This version failed the last compile check with this Skua helper. Try another version or check for updates.",
                );
            }
        }
    }
}
