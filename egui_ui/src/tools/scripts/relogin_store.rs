use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) fn path_for(state_path: &Path) -> PathBuf {
    state_path.with_file_name("relogin-scripts.json")
}

pub(super) fn load(path: &Path) -> HashSet<PathBuf> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<PathBuf>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .collect()
}

/// One toggle at a time in this process: each reads the file, changes one script and writes it.
static TOGGLING: Mutex<()> = Mutex::new(());
/// Makes every temp file name of this process its own.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Turns "log in again" on or off for one script: reads the latest file (another window may have
/// changed it), changes only that script, and saves. Returns the set as saved, for the caller to
/// keep.
pub(super) fn toggle(path: &Path, script: &Path, on: bool) -> Result<HashSet<PathBuf>, String> {
    let _one = TOGGLING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut paths = load(path);
    if on {
        paths.insert(script.to_path_buf());
    } else {
        paths.remove(script);
    }
    save(path, &paths)?;
    Ok(paths)
}

pub(super) fn save(path: &Path, paths: &HashSet<PathBuf>) -> Result<(), String> {
    let mut values: Vec<_> = paths.iter().collect();
    values.sort();
    let bytes = serde_json::to_vec_pretty(&values).map_err(|e| format!("could not encode log in again settings: {e}"))?;
    let parent = path.parent().ok_or("log in again settings path has no parent directory")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("could not create settings directory: {e}"))?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    write_private(&tmp, &bytes).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not save log in again settings: {e}")
    })?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not replace log in again settings: {e}")
    })
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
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
    fn relogin_paths_round_trip() {
        let dir = std::env::temp_dir().join(format!("bq-relogin-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = path_for(&dir.join("scripts.json"));
        let expected = HashSet::from([dir.join("Farm.cs"), dir.join("Other.cs")]);
        save(&path, &expected).unwrap();
        assert_eq!(load(&path), expected);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two windows, each with the set it loaded at the start, tick different scripts: both stay.
    #[test]
    fn two_windows_toggling_different_scripts_keep_each_others_change() {
        let dir = std::env::temp_dir().join(format!("bq-relogin-store-two-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = path_for(&dir.join("scripts.json"));
        let (farm, other, old) = (dir.join("Farm.cs"), dir.join("Other.cs"), dir.join("Old.cs"));
        save(&path, &HashSet::from([old.clone()])).unwrap();
        // Both windows loaded the file before either ticked anything.
        let (first, second) = (load(&path), load(&path));
        assert_eq!(first, second);
        let first = toggle(&path, &farm, true).unwrap();
        let second = toggle(&path, &other, true).unwrap();
        assert!(!first.contains(&other));
        assert_eq!(load(&path), HashSet::from([old.clone(), farm.clone(), other.clone()]));
        assert_eq!(second, load(&path));
        // The first window, still holding its older set, turns its script off: the second
        // window's stays on.
        let first = toggle(&path, &farm, false).unwrap();
        assert_eq!(first, HashSet::from([old, other]));
        assert_eq!(load(&path), first);
        // No temp file is left behind.
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
        assert!(left.is_empty(), "{left:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
