//! BeastQuest has no self-updater.
//!
//! The project BeastQuest was built from asked GitHub's release API for a newer version and
//! could download it, replace the app and start it again. None of that is here any more: a new
//! version of BeastQuest is a download with a SHA-256 checksum that the person checks against
//! one given in a second place (see docs/FIRST-OPEN.md). Nothing in this module makes a
//! connection, starts a program, writes a file or starts a thread.
//!
//! The types stay so the shared update dialog (`grimlite_egui::updater`) keeps compiling until
//! it is removed with the window it sits in; nothing sets a state that opens it.

use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;

/// BeastQuest's releases page. About's "Check for new versions" link opens it in the browser
/// on a click; the app itself never asks GitHub anything.
pub const GITHUB_RELEASES_PAGE: &str = "https://github.com/beastquest-dev/BeastQuest/releases/latest";

/// What "Check for Updates" answers: there is no check to make.
pub const NO_UPDATE_CHECK: &str = "BeastQuest does not check for updates. A new version comes as a download \
with a SHA-256 checksum; compare it with the checksum you were given in a second place.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppFlavor {
    Desktop,
    Headless,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub body: String,
    pub html_url: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size: u64,
    pub checksums_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate {
        latest: String,
    },
    Available(ReleaseInfo),
    Downloading {
        progress: f32,
        downloaded: u64,
        total: u64,
    },
    Installing,
    /// Android system package installer sheet was launched in-app.
    InstallerLaunched,
    ReadyToRestart,
    Failed {
        message: String,
        interactive: bool,
    },
}

/// The update state the shared About section and dialog read. It only ever holds `Idle` or the
/// plain answer that there is no update check.
#[derive(Clone)]
pub struct AppUpdater {
    flavor: AppFlavor,
    status: Arc<Mutex<UpdateStatus>>,
}

impl AppUpdater {
    pub fn new(flavor: AppFlavor) -> Self {
        Self {
            flavor,
            status: Arc::new(Mutex::new(UpdateStatus::Idle)),
        }
    }

    pub fn flavor(&self) -> AppFlavor {
        self.flavor
    }

    pub fn current_version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.lock().clone()
    }

    pub fn has_modal_open(&self) -> bool {
        matches!(
            *self.status.lock(),
            UpdateStatus::Available(_)
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::Installing
                | UpdateStatus::InstallerLaunched
                | UpdateStatus::ReadyToRestart
                | UpdateStatus::Failed {
                    interactive: true,
                    ..
                }
        )
    }

    pub fn dismiss(&self) {
        *self.status.lock() = UpdateStatus::Idle;
    }

    pub fn skip_version(&self, _version: &str) {
        self.dismiss();
    }

    /// Asked for by a click: says there is no update check, in place (no dialog). Without a
    /// click (`interactive` false) it does nothing.
    pub fn check_now(&self, interactive: bool) {
        if interactive {
            self.say_no_update_check();
        }
    }

    /// Installs nothing: says there is no update check, in place.
    pub fn install_update(&self, _release: ReleaseInfo) {
        self.say_no_update_check();
    }

    fn say_no_update_check(&self) {
        *self.status.lock() = UpdateStatus::Failed {
            message: NO_UPDATE_CHECK.to_string(),
            interactive: false,
        };
    }
}

/// Kept so the Android front end compiles; there is nothing to install, so the hook is dropped.
pub fn set_apk_install_hook(_hook: impl Fn(&Path) -> Result<(), String> + Send + Sync + 'static) {}

/// Kept so the Android front end compiles; there is no install to report on.
pub fn report_external_install_result(_success: bool, _error_message: Option<String>) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> ReleaseInfo {
        ReleaseInfo {
            version: "9.9.9".into(),
            tag_name: "v9.9.9".into(),
            body: String::new(),
            html_url: String::new(),
            asset_name: Some("x.zip".into()),
            asset_url: Some("https://example.invalid/x.zip".into()),
            asset_size: 1,
            checksums_url: None,
        }
    }

    #[test]
    fn a_launch_checks_nothing_and_a_click_only_says_there_is_no_check() {
        let updater = AppUpdater::new(AppFlavor::Headless);
        updater.check_now(false);
        assert_eq!(updater.status(), UpdateStatus::Idle);
        updater.check_now(true);
        match updater.status() {
            UpdateStatus::Failed { message, interactive } => {
                assert!(!interactive, "the answer is shown in place, never as a dialog");
                assert!(message.contains("checksum"), "{message}");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!updater.has_modal_open());
    }

    #[test]
    fn installing_an_update_does_nothing() {
        let updater = AppUpdater::new(AppFlavor::Desktop);
        updater.install_update(release());
        assert!(!updater.has_modal_open());
        assert!(!matches!(
            updater.status(),
            UpdateStatus::Downloading { .. } | UpdateStatus::Installing | UpdateStatus::ReadyToRestart
        ));
    }

    /// `text` with its test module cut off (where this module's own test strings live).
    fn shipped(text: &str) -> &str {
        text.split("#[cfg(test)]\nmod tests").next().unwrap_or(text)
    }

    /// No source that goes into a shipped binary (the app, the headless app, the CLI and the
    /// crates they build in) names the release check's address, and this module carries no
    /// download or install code: no client, no program, no thread, no file write.
    #[test]
    fn no_shipped_source_names_the_release_check_or_installs_updates() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
        let denied = [
            concat!("repos/Froztt13/", "BeastQuest/releases"),
            concat!("api.github.com/repos/", "Froztt13"),
            concat!("grimlite-", "update-install"),
            concat!("download_and_", "install"),
        ];
        let mut offenders = Vec::new();
        let mut scanned = 0;
        for dir in ["bot/src", "app/src", "egui_ui/src", "frontend/src", "headless/src", "cli/src", "host/src"] {
            let mut stack = vec![root.join(dir)];
            while let Some(dir) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|e| e == "rs") {
                        scanned += 1;
                        let text = std::fs::read_to_string(&path).unwrap();
                        for part in denied {
                            if shipped(&text).contains(part) {
                                offenders.push(format!("{}: {part}", path.display()));
                            }
                        }
                    }
                }
            }
        }
        assert!(scanned > 100, "the scan found only {scanned} files");
        assert!(offenders.is_empty(), "{offenders:#?}");

        let this = std::fs::read_to_string(root.join("bot/src/updater.rs")).unwrap();
        for code in [
            concat!("Command", "::new"),
            concat!("client_", "builder("),
            concat!("reqwest", "::"),
            concat!("thread", "::Builder"),
            concat!("thread", "::spawn"),
            concat!("fs", "::write"),
            concat!("fs", "::remove"),
            concat!("fs", "::rename"),
        ] {
            assert!(!shipped(&this).contains(code), "bot/src/updater.rs has {code}");
        }
    }
}
