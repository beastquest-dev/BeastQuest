//! BeastQuest: privacy settings (`<data dir>/BeastQuest/privacy.json`) and the recorded home
//! address (`~/.config/beastquest/home-ip.txt`, written by the owner's route tool and by the
//! Proxy window).

use crate::home_path::HomeDisplay;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::check::{self, HomePrefix};

/// Shortest and longest time between timed checks while the game runs. The timer is only the
/// backstop: a new connection more than [`super::gate::FRESH_FOR`] after the last pass, a
/// network change, or a change in the proxy's address checks at once.
pub const MIN_RECHECK_SECS: u64 = 15;
pub const MAX_RECHECK_SECS: u64 = 120;
pub const DEFAULT_RECHECK_SECS: u64 = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacySettings {
    pub version: u32,
    /// "Require a proxy". `None` follows `proxy_ever_configured`, so it is on by default once a
    /// proxy has been set, and a deleted proxy file can't put the game on the home connection.
    pub require_proxy: Option<bool>,
    /// A proxy was set at some point (saved in the Proxy window, or in use at a launch).
    pub proxy_ever_configured: bool,
    /// The plain-IP services asked through the proxy, over IPv4 and IPv6.
    pub check_url: String,
    pub check_url_v6: String,
    /// The plain-IP services asked directly, for this Mac's own address. A different service
    /// from the proxied ones, so no one service sees both addresses.
    pub direct_url: String,
    pub direct_url_v6: String,
    /// Seconds between checks while the game runs.
    pub recheck_secs: u64,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            version: 1,
            require_proxy: None,
            proxy_ever_configured: false,
            check_url: check::DEFAULT_CHECK_URL.to_string(),
            check_url_v6: check::DEFAULT_CHECK_URL_V6.to_string(),
            direct_url: check::DEFAULT_DIRECT_URL.to_string(),
            direct_url_v6: check::DEFAULT_DIRECT_URL_V6.to_string(),
            recheck_secs: DEFAULT_RECHECK_SECS,
        }
    }
}

impl PrivacySettings {
    /// Whether the game must have a proxy.
    pub fn proxy_required(&self) -> bool {
        self.require_proxy.unwrap_or(self.proxy_ever_configured)
    }

    pub fn recheck_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.recheck_secs.clamp(MIN_RECHECK_SECS, MAX_RECHECK_SECS))
    }

    /// The four check services, each checked: (proxied IPv4, proxied IPv6, direct IPv4,
    /// direct IPv6).
    pub fn check_urls(&self) -> Result<[reqwest::Url; 4], String> {
        let parse = |name: &str, raw: &str| {
            check::parse_check_url(raw).map_err(|e| format!("the {name} check address is not usable: {e}"))
        };
        Ok([
            parse("IPv4", &self.check_url)?,
            parse("IPv6", &self.check_url_v6)?,
            parse("direct IPv4", &self.direct_url)?,
            parse("direct IPv6", &self.direct_url_v6)?,
        ])
    }
}

/// Where the gate reads its settings and the home address.
#[derive(Clone, Debug)]
pub struct GatePaths {
    pub settings: PathBuf,
    pub home: PathBuf,
}

impl GatePaths {
    /// The app's real files.
    pub fn standard() -> Self {
        Self {
            settings: super::data_dir().join("privacy.json"),
            home: home_ip_path(),
        }
    }
}

/// `~/.config/beastquest/home-ip.txt`.
pub fn home_ip_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("beastquest")
        .join("home-ip.txt")
}

/// Reads the settings. A missing file gives the defaults. A file that can't be read or parsed
/// gives the defaults with a proxy treated as configured, so "Require a proxy" stays on: a
/// damaged settings file never turns the requirement off.
pub fn load_settings(path: &Path) -> PrivacySettings {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<PrivacySettings>(&text) {
            Ok(settings) => settings,
            Err(e) => {
                tracing::error!("Privacy settings at {} can't be read ({e}); requiring a proxy", path.shown());
                damaged_defaults()
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => PrivacySettings::default(),
        Err(e) => {
            tracing::error!("Privacy settings at {} can't be read ({e}); requiring a proxy", path.shown());
            damaged_defaults()
        }
    }
}

fn damaged_defaults() -> PrivacySettings {
    PrivacySettings {
        proxy_ever_configured: true,
        ..PrivacySettings::default()
    }
}

/// Saves the settings (owner-only file, replaced in one step).
pub fn save_settings(path: &Path, settings: &PrivacySettings) -> io::Result<()> {
    if let Err(e) = settings.check_urls() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, e));
    }
    let text = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    write_private(path, &format!("{text}\n"))
}

/// Reads the recorded home blocks. A missing file is an empty list; a file that can't be read
/// or has a line that isn't an address or block is an error.
pub fn read_home(path: &Path) -> Result<Vec<HomePrefix>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => check::parse_home_addresses(&text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("can't read {}: {e}", path.shown())),
    }
}

/// Records `home` as the home address or block (replacing the file's contents).
pub fn save_home(path: &Path, home: HomePrefix) -> io::Result<()> {
    write_private(path, &format!("{home}\n"))
}

/// Writes `text` to `path` readable only by the owner, through a temporary file and a rename
/// so a crash never leaves half a file.
pub(super) fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or_else(|| io::Error::other("the path has no folder"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("privacy")
    ));
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)
}
