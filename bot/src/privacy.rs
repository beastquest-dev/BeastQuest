//! BeastQuest: the saved network proxy (Options > Proxy).
//!
//! The proxy URL lives in `<data dir>/BeastQuest/proxy.txt` (Application Support on macOS, never Caches, so a cache clear cannot silently drop it), one line, e.g.
//! `socks5h://10.64.0.1:1080`. It is read once at startup. When a proxy is set (or required),
//! web requests and the game socket go through the launch gate ([`gate`]): a loopback relay
//! that forwards only to that proxy, and only after a check shows the proxy's exit differs
//! from this Mac's live address. Nothing falls back to a direct connection, and nothing the
//! game asks for opens outside the proxy (see [`outside_proxy_allowed`]).

pub mod check;
pub mod gate;
pub mod listener_owner;
pub mod relay;
pub mod settings;

#[cfg(test)]
mod low_tests {
    use super::*;

    #[test]
    fn a_long_release_answer_is_not_held_and_a_dead_route_takes_no_connection() {
        assert!(read_release(std::io::repeat(b'a')).is_err());
        assert_eq!(read_release(&b"{}"[..]).unwrap(), "{}");
        assert_eq!(gate::blackhole().port(), Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_proxy_is_never_written_into_a_file_already_there() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("bq-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, other) = (dir.join("proxy"), dir.join("other"));
        std::fs::write(&other, "mine").unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        settings::write_private(&file, "socks5h://u:p@10.0.0.1:1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "mine");
        let meta = std::fs::symlink_metadata(&file).unwrap();
        assert!(meta.is_file() && meta.permissions().mode() & 0o777 == 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
#[cfg(test)]
mod gate_tests;
/// The proxy world the relogin tests share.
#[cfg(test)]
pub(crate) use gate_tests::{proxied, rig, world, Rig, ELSEWHERE, HOME};

use crate::home_path::HomeDisplay;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use reqwest::Url;

pub use check::{BlockKind, HomePrefix, Verdict};
pub use gate::{Gate, GateStatus, Phase, RouteRefusal, RouteTrust, UnattendedRoute};
pub use settings::PrivacySettings;

/// Where BeastQuest keeps settings that must survive a cache clear.
pub fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("BeastQuest")
}

fn proxy_path() -> PathBuf {
    data_dir().join("proxy.txt")
}

/// Shows the settings folder in the system file manager.
pub fn open_data_dir() {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    reveal_dir(&dir);
}

/// Shows a local folder in the system file manager (Finder on macOS). The one place outside
/// the gate that starts a program; it opens a folder, never a URL.
pub fn reveal_dir(dir: &std::path::Path) {
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(target_os = "windows")]
    let opener = "explorer";
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let opener = "xdg-open";
    if let Err(e) = std::process::Command::new(opener).arg(dir).spawn() {
        tracing::warn!("Couldn't open {}: {e}", dir.shown());
    }
}

/// The AQW release the game server is serving right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameRelease {
    pub title: String,
    pub version: String,
    pub file: String,
}

/// Parses the game server's `gameversion` JSON.
pub fn parse_game_release(body: &str) -> Result<GameRelease, String> {
    let json: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let field = |key: &str| json.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let release = GameRelease {
        title: field("sTitle"),
        version: field("sVersion"),
        file: field("sFile"),
    };
    if release.file.is_empty() {
        return Err("the server sent no game file".into());
    }
    Ok(release)
}

/// The release answer is a few hundred bytes; no server gets to make this process hold more.
const MAX_RELEASE_BYTES: u64 = 64 * 1024;

fn read_release(from: impl std::io::Read) -> Result<String, String> {
    let mut body = String::new();
    use std::io::Read;
    from.take(MAX_RELEASE_BYTES + 1)
        .read_to_string(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() as u64 > MAX_RELEASE_BYTES {
        return Err("the server's answer was too long".into());
    }
    Ok(body)
}

/// Asks the game server which release is live, through the saved proxy when one is set.
/// Blocking; call it off the UI thread.
pub fn fetch_game_release() -> Result<GameRelease, String> {
    let body = check::client_builder(load_proxy().as_ref())?
        .user_agent(concat!("BeastQuest/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?
        .get("https://game.aq.com/game/api/data/gameversion")
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())
        .and_then(|r| read_release(r))?;
    parse_game_release(&body)
}

/// What the saved proxy file says.
pub enum SavedProxy {
    /// No file, or an empty one: connect directly.
    Off,
    On(Url),
    /// The file exists but can't be read or isn't a SOCKS5 URL. Traffic is blocked, never
    /// sent directly.
    Broken(String),
}

/// The proxy URL with any password hidden, for display and logs.
pub fn display_proxy(url: &Url) -> String {
    let mut shown = url.clone();
    if shown.password().is_some() {
        let _ = shown.set_password(Some("****"));
    }
    shown.to_string()
}

/// Checks a proxy URL typed by the user. Only SOCKS5 covers both web and game traffic.
/// `socks5://` becomes `socks5h://` so host names resolve at the proxy.
pub fn parse_proxy(raw: &str) -> Result<Url, String> {
    let mut url = Url::parse(raw.trim()).map_err(|e| format!("Not a URL: {e}"))?;
    if url.scheme() == "socks5" {
        let _ = url.set_scheme("socks5h");
    }
    match url.scheme() {
        "socks5h" => {}
        other => {
            return Err(format!(
                "Use socks5h:// (got {other}://). Only SOCKS5 carries the game socket."
            ));
        }
    }
    if url.host_str().is_none() {
        return Err("The proxy URL needs a host.".into());
    }
    Ok(url)
}

/// Reads the saved proxy file.
pub fn saved_proxy() -> SavedProxy {
    saved_proxy_at(&proxy_path())
}

/// Reads a proxy file at `path`. No file means no proxy: a first run connects directly and
/// nothing about any other machine's network is built in. The setup screen's tests use
/// their own folder.
pub fn saved_proxy_at(path: &std::path::Path) -> SavedProxy {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return SavedProxy::Off,
        Err(e) => return SavedProxy::Broken(format!("can't read the proxy file: {e}")),
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return SavedProxy::Off;
    }
    match parse_proxy(raw) {
        Ok(url) => SavedProxy::On(url),
        Err(e) => SavedProxy::Broken(e),
    }
}

static GATE: Mutex<Option<Arc<Gate>>> = Mutex::new(None);

/// The proxy every web request and game socket of this run must use. With a proxy configured
/// (or required) this is the launch gate's loopback relay; a broken proxy file blocks
/// everything. `None` only when no proxy is set and none is required.
pub fn load_proxy() -> Option<Url> {
    launch_proxy(None)
}

/// [`load_proxy`] for a game launch that asked for `requested` (the `--proxy` option, or the
/// open dialog). Every proxy a client can get from here sits behind a relay and a check:
///
/// - The first call starts the gate, with `requested` taking the place of the saved proxy.
/// - A request for a proxy while the gate is `Direct` (a proxy typed in File > Open after the
///   app started without one) starts a checked gate for that proxy, which from then on covers
///   every client of this run.
/// - Once a gate stands in front of a proxy, it decides for every launch.
pub fn launch_proxy(requested: Option<Url>) -> Option<Url> {
    let gate = {
        let mut slot = GATE.lock().unwrap_or_else(|e| e.into_inner());
        let gate = select_gate(slot.take(), requested.as_ref(), start_gate);
        *slot = Some(gate.clone());
        gate
    };
    gate.route(requested)
}

/// The gate a launch asking for `requested` uses, given the one running now.
pub(crate) fn select_gate(
    current: Option<Arc<Gate>>,
    requested: Option<&Url>,
    start: impl FnOnce(Option<Url>) -> Arc<Gate>,
) -> Arc<Gate> {
    match current {
        Some(gate) if !(gate.is_direct() && requested.is_some()) => gate,
        Some(_) => {
            tracing::info!("A launch asked for a proxy; starting the address check for it");
            start(requested.cloned())
        }
        None => start(requested.cloned()),
    }
}

/// The running gate, if a network client has started it. The UI only reads it, so drawing a
/// window never starts the gate.
pub fn gate_if_started() -> Option<Arc<Gate>> {
    GATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The route for a web request that may only leave through a checked proxy (library updates):
/// the gate's relay once its address check has passed, waiting up to `wait` for a check still
/// running. Starts the gate if nothing has yet. `Err` is the reason not to make the request.
pub fn checked_route(wait: Duration) -> Result<Url, String> {
    if load_proxy().is_none() {
        return Err("No proxy is in use.".into());
    }
    match gate_if_started() {
        Some(gate) => gate.checked_route(wait),
        None => Err("The proxy check has not started.".into()),
    }
}

/// Whether a login nobody watches (army queue, scheduler, recovery) may start now, and a hold
/// that keeps the relay checking the proxy for it: see [`Gate::hold_unattended_route`]. Every
/// such login takes this first and keeps it until the login is done; `Err` is the plain reason
/// to show instead of logging in. Starts the gate if nothing has yet.
pub fn unattended_login_route() -> Result<UnattendedRoute, RouteRefusal> {
    let _ = load_proxy();
    match gate_if_started() {
        Some(gate) => gate.hold_unattended_route(),
        None => Err(RouteRefusal::waiting("The proxy check has not started, so a login nobody watches waits.")),
    }
}

/// Whether something may leave this Mac outside the proxy: a link opened in the system
/// browser, a library downloaded by the player. True only when the gate is `Direct` (no proxy
/// set and none required). Every place the app hands a URL to the system asks this first.
pub fn outside_proxy_allowed() -> bool {
    load_proxy().is_none()
}

fn start_gate(requested: Option<Url>) -> Arc<Gate> {
    let paths = settings::GatePaths::standard();
    let mut saved = settings::load_settings(&paths.settings);
    let (upstream, broken) = match requested {
        Some(url) => match parse_proxy(url.as_str()) {
            Ok(url) => (Some(url), None),
            Err(e) => (None, Some(e)),
        },
        None => match saved_proxy() {
            SavedProxy::Off => (None, None),
            SavedProxy::On(url) => (Some(url), None),
            SavedProxy::Broken(why) => (None, Some(why)),
        },
    };
    if (upstream.is_some() || broken.is_some()) && !saved.proxy_ever_configured {
        saved.proxy_ever_configured = true;
        if let Err(e) = settings::save_settings(&paths.settings, &saved) {
            tracing::warn!("Couldn't record that a proxy is configured: {e}");
        }
    }
    let gate = Arc::new(Gate::new(gate::GateConfig::new(upstream, broken, saved.proxy_required(), paths)));
    gate.start_background();
    gate
}

/// The privacy settings from their file.
pub fn privacy_settings() -> PrivacySettings {
    settings::load_settings(&settings::GatePaths::standard().settings)
}

/// Saves the privacy settings. "Require a proxy" takes effect at the next launch; the check
/// address and interval at the next check.
pub fn save_privacy_settings(new: &PrivacySettings) -> std::io::Result<()> {
    settings::save_settings(&settings::GatePaths::standard().settings, new)
}

/// The recorded home addresses and blocks (`~/.config/beastquest/home-ip.txt`).
pub fn home_addresses() -> Result<Vec<HomePrefix>, String> {
    settings::read_home(&settings::home_ip_path())
}

/// Records the home address or block. The next check uses it.
pub fn save_home_address(home: HomePrefix) -> std::io::Result<()> {
    settings::save_home(&settings::home_ip_path(), home)
}

/// `text` with every address that is not this computer's own replaced, for anything written down
/// or kept (logs, crash files, cached errors). Words that merely look like hex are left alone.
pub fn scrub_addresses(text: &str) -> std::borrow::Cow<'_, str> {
    use std::net::{IpAddr, Ipv4Addr};
    let part = |c: char| c.is_ascii_hexdigit() || c == '.' || c == ':';
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let secret = |found: &str| {
        found.parse::<IpAddr>().is_ok_and(|ip| !ip.is_loopback() && !ip.is_unspecified())
    };
    let (mut out, mut done, mut at) = (String::new(), 0, 0);
    while let Some(offset) = text[at..].find(part) {
        let start = at + offset;
        let end = text[start..].find(|c| !part(c)).map_or(text.len(), |n| start + n);
        at = end;
        if word(text[..start].chars().next_back()) || word(text[end..].chars().next()) {
            continue;
        }
        let mut found = text[start..end].trim_end_matches('.');
        // A sentence's colon goes; the `::` that ends a prefix stays.
        if !found.ends_with("::") {
            found = found.strip_suffix(':').unwrap_or(found);
        }
        // An IPv4 address with its port.
        if let Some((host, _)) = found.split_once(':')
            && host.parse::<Ipv4Addr>().is_ok()
        {
            found = host;
        }
        if secret(found) {
            out.push_str(&text[done..start]);
            out.push_str("[address]");
            done = start + found.len();
        }
    }
    if done == 0 {
        return text.into();
    }
    out.push_str(&text[done..]);
    out.into()
}

/// Saves the proxy (or clears it with `None`). Takes effect after a restart.
pub fn save_proxy(proxy: Option<&Url>) -> std::io::Result<()> {
    save_proxy_at(&proxy_path(), proxy)
}

/// [`save_proxy`] to a file at `path`.
pub fn save_proxy_at(path: &std::path::Path, proxy: Option<&Url>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match proxy {
        Some(url) => {
            settings::write_private(path, &format!("{url}\n"))?;
            // From now on "Require a proxy" defaults to on.
            let settings_path = settings::GatePaths::standard().settings;
            let mut saved = settings::load_settings(&settings_path);
            if !saved.proxy_ever_configured {
                saved.proxy_ever_configured = true;
                settings::save_settings(&settings_path, &saved)?;
            }
            Ok(())
        }
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

/// Tests a proxy typed in the Proxy window: asks the IPv4 check service which address it sees
/// through `proxy`. There is no form of this without a proxy. Blocking; call it off the UI
/// thread.
pub fn test_proxy(proxy: &Url) -> Result<IpAddr, String> {
    let endpoint = check::parse_check_url(&privacy_settings().check_url)?;
    check::check_outbound(proxy, &endpoint, check::Family::V4, check::CHECK_TIMEOUT)
        .map_err(|e| e.text().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_game_release() {
        let r = parse_game_release(
            r#"{"sFile":"Game4000r10.swf","sTitle":"Frostval 2026!","sBG":"Generic2.swf","sVersion":"R0048"}"#,
        )
        .unwrap();
        assert_eq!(r.title, "Frostval 2026!");
        assert_eq!(r.version, "R0048");
        assert_eq!(r.file, "Game4000r10.swf");
        assert!(parse_game_release("{}").is_err());
    }

    #[test]
    fn first_run_has_no_proxy() {
        let dir = std::env::temp_dir().join(format!("bq-privacy-first-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("proxy.txt");
        let _ = std::fs::remove_file(&missing);
        assert!(matches!(saved_proxy_at(&missing), SavedProxy::Off));
        std::fs::write(&missing, "\n").unwrap();
        assert!(matches!(saved_proxy_at(&missing), SavedProxy::Off));
        std::fs::write(&missing, "http://host:8080\n").unwrap();
        assert!(matches!(saved_proxy_at(&missing), SavedProxy::Broken(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn accepts_socks5_only() {
        assert!(parse_proxy("socks5h://10.64.0.1:1080").is_ok());
        assert_eq!(parse_proxy("socks5://user:pw@host:1080").unwrap().scheme(), "socks5h");
        assert_eq!(
            display_proxy(&parse_proxy("socks5h://user:pw@host:1080").unwrap()),
            "socks5h://user:****@host:1080"
        );
        assert!(parse_proxy("http://host:8080").is_err());
        assert!(parse_proxy("nonsense").is_err());
    }
}
