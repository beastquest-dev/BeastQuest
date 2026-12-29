//! The control server: lets an AI agent, `beastquest-cli` and the Skua script helper drive
//! BeastQuest over one local socket. The contract is `docs/CONTROL-PROTOCOL.md`.
//!
//! This module has no window or Flash player dependency: the app gives it a `TabRegistry`
//! (the live tabs) and an `AppExecutor` (the few things only the window thread can do), and
//! tests give it fake hosts.

pub mod actions;
pub mod aio_cmd;
pub mod app_events;
pub mod bridge;
pub mod caps;
pub mod catalogue;
pub mod events;
pub mod exec;
pub mod flash_allow;
pub mod guard;
pub mod perf;
pub mod permit;
pub mod prompt;
pub mod protocol;
pub mod redact;
pub mod registry;
pub mod relogin_cmd;
pub mod script_cmds;
pub mod shot;
pub mod state_view;
mod wiki_cmd;

#[cfg(all(unix, not(target_os = "android")))]
pub mod server;

#[cfg(all(unix, not(target_os = "android")))]
pub mod launcher;

pub mod log_export;

#[cfg(all(unix, not(target_os = "android")))]
pub mod helper_cache;
#[cfg_attr(all(target_os = "linux", target_arch = "x86_64"), path = "helper_sandbox_linux.rs")]
pub mod helper_sandbox;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod picture_tests;

use crate::home_path::HomeDisplay;
use std::path::{Path, PathBuf};

/// Replaces the control folder in the app and the CLI (tests).
pub const CONTROL_DIR_ENV: &str = "BEASTQUEST_CONTROL_DIR";
/// Set in a launched helper's environment: the inherited socket's file descriptor.
pub const CONTROL_FD_ENV: &str = "BEASTQUEST_CONTROL_FD";
/// Set in a launched helper's environment: the tab it works on.
pub const CONTROL_TAB_ENV: &str = "BEASTQUEST_CONTROL_TAB";
pub const SOCKET_NAME: &str = "control.sock";
pub const TOKEN_NAME: &str = "token";

/// Where the app leaves the reason AI Control could not start, for the CLI to say.
pub const LAST_ERROR_NAME: &str = "last-error";

/// The longest path a Unix socket can bind to (`sun_path` less its closing zero).
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
pub const SOCKET_PATH_MAX: usize = 103;
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
pub const SOCKET_PATH_MAX: usize = 107;

/// The control folder the app and the CLI both use: `BEASTQUEST_CONTROL_DIR` when set, else
/// `<Application Support>/BeastQuest/control`, else, when that would put the socket past
/// [`SOCKET_PATH_MAX`] (a long home folder), the short per-user [`short_control_dir`].
pub fn default_control_dir() -> PathBuf {
    control_dir_for(std::env::var_os(CONTROL_DIR_ENV), &crate::privacy::data_dir())
}

/// [`default_control_dir`] for a given override and data folder.
pub fn control_dir_for(env: Option<std::ffi::OsString>, data_dir: &Path) -> PathBuf {
    if let Some(dir) = env.filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let preferred = data_dir.join("control");
    if preferred.join(SOCKET_NAME).as_os_str().len() <= SOCKET_PATH_MAX {
        preferred
    } else {
        short_control_dir()
    }
}

/// A short folder only this user can reach: on macOS `BeastQuest-control` in the per-user
/// temporary folder the system gives (`/var/folders/../T`, itself 0700 and owned by the user);
/// elsewhere `XDG_RUNTIME_DIR`; last `/tmp/beastquest-<uid>`. The control server makes the
/// folder 0700 and refuses one that another user owns, so a squatter in a shared folder gets an
/// error, never the socket.
pub fn short_control_dir() -> PathBuf {
    const NAME: &str = "BeastQuest-control";
    let fits = |dir: &Path| dir.join(SOCKET_NAME).as_os_str().len() <= SOCKET_PATH_MAX;
    #[cfg(target_os = "macos")]
    if let Some(t) = darwin_user_temp_dir().map(|t| t.join(NAME)).filter(|d| fits(d)) {
        return t;
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(t) = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join(NAME))
        .filter(|d| fits(d))
    {
        return t;
    }
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/tmp/beastquest-{uid}"))
}

/// The per-user temporary folder from `confstr(_CS_DARWIN_USER_TEMP_DIR)`: the same for the app
/// and the CLI whatever `TMPDIR` says.
#[cfg(target_os = "macos")]
fn darwin_user_temp_dir() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut buf = vec![0u8; 1024];
    // SAFETY: the buffer is valid for its full length, which is what we pass.
    let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
    if n == 0 || n > buf.len() {
        return None;
    }
    buf.truncate(n - 1);
    let dir = PathBuf::from(std::ffi::OsString::from_vec(buf));
    dir.is_absolute().then_some(dir)
}

/// `<Application Support>/BeastQuest/beastquest-control.txt`.
pub fn settings_path() -> PathBuf {
    crate::privacy::data_dir().join("beastquest-control.txt")
}

/// What Options > AI Control saves. The risky-actions switch is not saved: it is off at every
/// launch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlSettings {
    pub enabled: bool,
}

impl ControlSettings {
    /// A missing or unreadable file is the default (off).
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut s = Self::default();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=')
                && k.trim() == "enabled"
            {
                s.enabled = v.trim() == "true";
            }
        }
        s
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.shown()))?;
        }
        std::fs::write(path, format!("enabled={}\n", self.enabled))
            .map_err(|e| format!("could not write {}: {e}", path.shown()))
    }
}
