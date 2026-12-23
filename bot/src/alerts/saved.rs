//! The owner's alert choices on disk. The webhook address is never in this file.

use std::io;
use std::path::{Path, PathBuf};

use super::AlertSettings;

const FILE: &str = "discord-alerts.json";
/// More names, or longer ones, than anyone types.
const NAMES_MAX: usize = 100;
const NAME_MAX: usize = 80;

pub fn settings_path() -> PathBuf {
    crate::privacy::data_dir().join(FILE)
}

/// Reads the choices. A missing or damaged file means the defaults, which are off.
pub fn load(path: &Path) -> AlertSettings {
    let read = std::fs::read(path).ok().and_then(|raw| serde_json::from_slice::<AlertSettings>(&raw).ok());
    let mut settings = read.unwrap_or_default();
    settings.drop_names = tidy(settings.drop_names);
    settings
}

/// Saves the choices in a file only the owner can read, whole or not at all.
pub fn save(path: &Path, settings: &AlertSettings) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("the path has no folder"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(settings)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)
}

/// The item names in what the owner typed, separated by commas.
pub fn names_from(typed: &str) -> Vec<String> {
    tidy(typed.split([',', '\n']).map(str::to_owned).collect())
}

/// Trimmed, without empty ones or a name twice.
fn tidy(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(NAME_MAX).collect();
        if !name.is_empty() && out.len() < NAMES_MAX && !out.iter().any(|n| n.to_lowercase() == name.to_lowercase()) {
            out.push(name);
        }
    }
    out
}
