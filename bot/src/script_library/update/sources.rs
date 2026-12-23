//! The public repositories a new user can get scripts from, and the first download of one into a
//! library that may not exist yet. Nothing here is copied into the app: only names, links and
//! what each repository says about its licence.

use super::{FaultPoint, UpdateNet, UpdateReport, install_source};
use crate::script_library::state::ScriptsState;
use std::path::Path;

/// One repository offered in the app. The facts were read from GitHub on [`CHECKED_ON`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OfferedSource {
    /// `owner/name` on GitHub.
    pub repo: &'static str,
    /// What it holds, in plain words.
    pub holds: &'static str,
    /// The licence the repository states, or `None` when it states none.
    pub licence: Option<&'static str>,
    /// Size of the download, rounded up.
    pub download_mb: u32,
}

/// The day the sources below were checked: public, and with these licences.
pub const CHECKED_ON: &str = "22 December 2026";
/// Shown for a repository that states no licence.
pub const NO_LICENCE: &str = "no licence stated";

/// Every source the app offers, in the order shown.
pub const OFFERED: &[OfferedSource] = &[
    OfferedSource {
        repo: "Froztt13/Grimlite-Ri",
        holds: ".gbot bots and a few Lua plugins",
        licence: Some("GPL-3.0"),
        download_mb: 4,
    },
    OfferedSource {
        repo: "auqw/Scripts",
        holds: "C# scripts, the largest collection",
        licence: None,
        download_mb: 5,
    },
    OfferedSource {
        repo: "Froztt13/grimlite-li-gbots",
        holds: ".gbot bots",
        licence: None,
        download_mb: 1,
    },
    OfferedSource {
        repo: "auqw/auqw.github.io",
        holds: "older .gbot bots",
        licence: None,
        download_mb: 155,
    },
];

impl OfferedSource {
    pub fn url(&self) -> String {
        format!("https://github.com/{}", self.repo)
    }

    pub fn size_label(&self) -> String {
        if self.download_mb <= 1 { "under 1 MB".into() } else { format!("about {} MB", self.download_mb) }
    }

    pub fn licence_label(&self) -> &'static str {
        self.licence.unwrap_or(NO_LICENCE)
    }
}

/// The offered source named `repo`, if it is one.
pub fn offered(repo: &str) -> Option<&'static OfferedSource> {
    OFFERED.iter().find(|s| s.repo.eq_ignore_ascii_case(repo))
}

/// Downloads the newest commit of an offered source and puts it in the library at `root`,
/// which may be empty or missing. Only ever called for a press on that source's Download.
/// `state_path` is where approvals are saved (see [`take_back_library_trust`]).
pub fn download_source(root: &Path, repo: &str, net: &dyn UpdateNet, state_path: &Path) -> Result<UpdateReport, String> {
    let source = offered(repo).ok_or_else(|| format!("{repo} is not a source BeastQuest offers"))?;
    let commit = net.latest_commit(source.repo)?;
    let zip = net.download_archive(source.repo, &commit)?;
    install_source(root, source, &commit, &zip, state_path, FaultPoint::default())
}

/// Ends an earlier "Don't ask again for scripts in the installed library" in the state file at
/// `state_path`. It was given to the scripts that were there then, so a download or update that
/// adds or changes C# scripts calls this once its files are checked and before any lands.
/// Approvals of single scripts stay.
pub(in crate::script_library) fn take_back_library_trust(state_path: &Path) -> Result<(), String> {
    let saved = ScriptsState::load(state_path)?;
    if saved.trusted_libraries.is_empty() {
        return Ok(());
    }
    let mut now = saved.clone();
    now.trusted_libraries.clear();
    now.save_edits(&saved, state_path).map(|_| ())
}
