//! Paths as people read them: a place under the home folder is written `~/...`, never with the
//! account name in it. People share screenshots, logs and error text, so whatever BeastQuest
//! shows or says about a file uses these. The real path stays in the files, in Copy and Reveal
//! actions, and in anything a program reads (a shell step, a sandbox profile, a JSON answer).

use std::fmt;
use std::path::{Path, PathBuf};

/// The home folder as `dirs` finds it (from `HOME` on macOS and Linux).
fn home() -> Option<PathBuf> {
    dirs::home_dir()
}

/// On Linux, every file and folder this program makes from here on is the user's alone (0600 and
/// 0700). Other people on the same computer can often read a home folder there, which macOS
/// doesn't allow. Called first thing in `main`, before other threads start. Does nothing elsewhere.
pub fn keep_new_files_private() {
    #[cfg(target_os = "linux")]
    // SAFETY: `umask` only sets this process's file mode mask and can't fail.
    unsafe {
        libc::umask(0o077);
    }
}

/// `path` for people: `~/rest` under the home folder, `~` for the home folder itself, and
/// unchanged anywhere else.
pub fn display_path(path: &Path) -> String {
    tilde_text(&path.to_string_lossy())
}

/// `text` with every mention of the home folder written as `~` (an error message, a log line or
/// a tooltip that quotes a path).
pub fn tilde_text(text: &str) -> String {
    match home() {
        Some(home) => tilde_with(text, &home),
        None => text.to_owned(),
    }
}

/// [`tilde_text`] with the home folder given. A mention counts only where the home folder ends
/// at a path boundary, so `/Users/ann` never shortens `/Users/anna/...`.
pub fn tilde_with(text: &str, home: &Path) -> String {
    let home = home.to_string_lossy();
    let home = home.trim_end_matches('/');
    // An empty or root home would turn every path into `~`: leave the text alone.
    if home.is_empty() || !home.starts_with('/') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(home) {
        let after = &rest[at + home.len()..];
        let name_char = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
        let mut next = after.chars();
        let boundary = match next.next() {
            None | Some('/') => true,
            // `/Users/me.old` is another folder; `/Users/me.` ends a sentence.
            Some('.') => !next.next().is_some_and(name_char),
            Some(c) => !name_char(c),
        };
        out.push_str(&rest[..at]);
        out.push_str(if boundary { "~" } else { home });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `path.shown()` in a `format!` writes the path as [`display_path`] does.
pub trait HomeDisplay {
    fn shown(&self) -> Shown<'_>;
}

impl HomeDisplay for Path {
    fn shown(&self) -> Shown<'_> {
        Shown(self)
    }
}

impl HomeDisplay for PathBuf {
    fn shown(&self) -> Shown<'_> {
        Shown(self.as_path())
    }
}

/// A path that writes itself with `~` for the home folder (see [`HomeDisplay`]).
pub struct Shown<'a>(&'a Path);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&display_path(self.0))
    }
}

/// The AppImage file this program was started from. The running program itself sits in a mount
/// that is gone when it ends, so anything that outlives this run has to name the file instead.
#[cfg(target_os = "linux")]
pub fn appimage() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    appimage_of(var("APPIMAGE")?, &var("APPDIR")?, &std::env::current_exe().ok()?)
}

/// `file` when `exe` really runs from its mount `mount`: a terminal that is an AppImage hands
/// both variables on to every program started in it.
#[cfg(any(target_os = "linux", test))]
fn appimage_of(file: PathBuf, mount: &Path, exe: &Path) -> Option<PathBuf> {
    (file.is_absolute() && mount.is_absolute() && exe.starts_with(mount)).then_some(file)
}

/// The `beastquest-cli` link to the AppImage `file` in `folder`, made or corrected. The AppImage
/// runs its command line tool when it is started under that name.
#[cfg(target_os = "linux")]
pub fn appimage_cli_link(file: &Path, folder: &Path) -> std::io::Result<PathBuf> {
    use std::io::ErrorKind;
    let link = folder.join("beastquest-cli");
    if std::fs::read_link(&link).is_ok_and(|to| to == file) {
        return Ok(link);
    }
    std::fs::create_dir_all(folder)?;
    match std::fs::symlink_metadata(&link) {
        Ok(old) if old.is_symlink() => std::fs::remove_file(&link)?,
        Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    std::os::unix::fs::symlink(file, &link)?;
    Ok(link)
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_appimage_counts_only_when_this_program_runs_from_it() {
        let of = |mount: &str, exe: &str| {
            super::appimage_of("/home/user/BeastQuest.AppImage".into(), mount.as_ref(), exe.as_ref())
        };
        assert!(of("/tmp/.mount_Beast", "/tmp/.mount_Beast/usr/bin/beastquest").is_some());
        // Started from a terminal that is itself an AppImage.
        assert_eq!(of("/tmp/.mount_term", "/usr/bin/beastquest"), None);
        assert_eq!(of("", "/usr/bin/beastquest"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_command_line_link_follows_the_appimage_and_never_replaces_a_file() {
        use super::appimage_cli_link as link;
        use std::path::Path;
        let dir = std::env::temp_dir().join(format!("bq-cli-link-{}", std::process::id()));
        let at = link(Path::new("/a/One.AppImage"), &dir).unwrap();
        assert_eq!(at, dir.join("beastquest-cli"));
        link(Path::new("/a/Two.AppImage"), &dir).unwrap();
        assert_eq!(std::fs::read_link(&at).unwrap(), Path::new("/a/Two.AppImage"));
        std::fs::remove_file(&at).unwrap();
        std::fs::write(&at, "mine").unwrap();
        assert!(link(Path::new("/a/Two.AppImage"), &dir).is_err());
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use super::*;

    const HOME: &str = "/Users/me";

    fn t(text: &str) -> String {
        tilde_with(text, Path::new(HOME))
    }

    #[test]
    fn a_path_under_home_starts_with_a_tilde() {
        assert_eq!(t("/Users/me/Documents/BeastQuest/Scripts"), "~/Documents/BeastQuest/Scripts");
        assert_eq!(t("/Users/me"), "~");
        assert_eq!(t("/Users/me/"), "~/");
    }

    #[test]
    fn every_mention_in_a_message_is_shortened() {
        assert_eq!(
            t("could not copy /Users/me/a.lua to /Users/me/Library/plugins: denied"),
            "could not copy ~/a.lua to ~/Library/plugins: denied"
        );
        assert_eq!(t("Folder: /Users/me."), "Folder: ~.");
        assert_eq!(t("(/Users/me/x)"), "(~/x)");
    }

    #[test]
    fn a_longer_name_or_another_place_is_left_alone() {
        assert_eq!(t("/Users/meg/Documents"), "/Users/meg/Documents");
        assert_eq!(t("/Users/me.old/x"), "/Users/me.old/x");
        assert_eq!(t("/Applications/BeastQuest.app"), "/Applications/BeastQuest.app");
        assert_eq!(t("no path here"), "no path here");
    }

    #[test]
    fn a_home_with_a_trailing_slash_works_the_same() {
        assert_eq!(tilde_with("/Users/me/x", Path::new("/Users/me/")), "~/x");
    }

    #[test]
    fn an_empty_or_relative_home_changes_nothing() {
        assert_eq!(tilde_with("/Users/me/x", Path::new("")), "/Users/me/x");
        assert_eq!(tilde_with("/x", Path::new("/")), "/x");
        assert_eq!(tilde_with("me/x", Path::new("me")), "me/x");
    }

    #[test]
    fn shown_formats_like_display_path() {
        let p = PathBuf::from("/Applications/BeastQuest.app");
        assert_eq!(format!("{}", p.shown()), display_path(&p));
    }
}
