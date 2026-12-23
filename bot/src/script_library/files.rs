//! The one way the library reads and replaces files it does not fully control.
//!
//! Reads have a size limit and refuse links, folders and pipes. Writes go to a new file with an
//! unpredictable name that is then renamed over the target, so a link planted at either name is
//! never written through.

use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The largest script file (`.gbot`, chain, C#, Lua) the library reads. The largest known
/// community script is far below this.
pub const MAX_SCRIPT_BYTES: u64 = 16 * 1024 * 1024;
/// The largest index, item index or saved state file the library reads.
pub const MAX_INDEX_BYTES: u64 = 256 * 1024 * 1024;

/// Opens a regular file for reading. The last path part must not be a link.
fn open_regular(path: &Path) -> Result<File> {
    if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(Error::new(ErrorKind::InvalidInput, "this is a link, not a file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(all(unix, not(target_os = "android")))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Closes the gap between the check above and this open; a pipe must not block the app.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "this is not a regular file"));
    }
    Ok(file)
}

/// Reads a regular file of at most `limit` bytes.
pub fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = open_regular(path)?;
    let too_large = || Error::new(ErrorKind::FileTooLarge, "this file is too large");
    if file.metadata()?.len() > limit {
        return Err(too_large());
    }
    // The file can grow after the check, so the read itself is limited too.
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

/// [`read_limited`] for a text file, which must be valid UTF-8.
pub fn read_text_limited(path: &Path, limit: u64) -> Result<String> {
    String::from_utf8(read_limited(path, limit)?)
        .map_err(|_e| Error::new(ErrorKind::InvalidData, "this file is not valid UTF-8 text"))
}

/// The real path of `path` when it is inside `root` after every link is resolved.
pub fn real_path_inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    (path != root && path.starts_with(&root)).then_some(path)
}

/// Replaces `path` with `bytes`: a new file beside it, flushed, then renamed over it.
pub fn replace_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let (tmp, mut file) = create_beside(path)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// A new, exclusively created file in the folder of `path`. `create_new` never opens an
/// existing file or link, so a taken name only means trying the next one.
fn create_beside(path: &Path) -> Result<(PathBuf, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "this path has no file name"))?
        .to_string_lossy()
        .into_owned();
    for _ in 0..16 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".{name}.{}-{nanos}-{n}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(Error::new(ErrorKind::AlreadyExists, "could not make a temporary file"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bq-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_read_stops_at_its_limit_and_refuses_links_and_folders() {
        let d = dir("read");
        let file = d.join("a.gbot");
        std::fs::write(&file, b"12345").unwrap();
        assert_eq!(read_limited(&file, 5).unwrap(), b"12345");
        assert_eq!(read_limited(&file, 4).unwrap_err().kind(), ErrorKind::FileTooLarge);
        symlink(&file, d.join("link.gbot")).unwrap();
        assert!(read_limited(&d.join("link.gbot"), 5).is_err());
        assert!(read_limited(&d, 5).is_err());
        std::fs::write(&file, [0xff, 0xfe]).unwrap();
        assert!(read_text_limited(&file, 5).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_replaced_file_never_writes_through_a_link() {
        let d = dir("write");
        let (victim, target) = (d.join("victim"), d.join("index.json"));
        std::fs::write(&victim, b"keep").unwrap();
        symlink(&victim, &target).unwrap();
        replace_file(&target, b"new").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert_eq!(read_limited(&target, 10).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "no temporary file is left");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_path_that_leaves_its_folder_through_a_link_is_not_inside() {
        let d = dir("inside");
        std::fs::create_dir_all(d.join("root/sub")).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        std::fs::write(d.join("root/sub/a"), b"").unwrap();
        std::fs::write(d.join("out/b"), b"").unwrap();
        symlink(d.join("out"), d.join("root/link")).unwrap();
        assert!(real_path_inside(&d.join("root"), &d.join("root/sub/a")).is_some());
        assert!(real_path_inside(&d.join("root"), &d.join("root/link/b")).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
