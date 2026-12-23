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

#[cfg(test)]
mod tests {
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
