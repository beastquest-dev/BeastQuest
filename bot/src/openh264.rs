//! Fetches Cisco's OpenH264 library (the H.264 video decoder) through the privacy gate.
//!
//! Ruffle's own loader downloads it with a bare request that skips the saved proxy. This
//! module fetches it instead, only when video is turned on in Preferences: a library already
//! in the cache that matches the pin below loads with no network at all, and a download asks
//! the caller for a route (the gate's checked relay when a proxy is in use) only then. A file
//! is kept only if its SHA-256 matches the pin. Ruffle's loader then finds the file in place,
//! checks the same hash again and never downloads by itself.

use crate::home_path::HomeDisplay;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use reqwest::Url;

/// Where Cisco publishes the binaries (the only host this module contacts).
pub const DOWNLOAD_BASE: &str = "https://ciscobinary.openh264.org/";

/// The largest library accepted after decompression. The real one is about 1 MB.
const MAX_LIBRARY_BYTES: u64 = 16 * 1024 * 1024;

/// How long the whole download may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// One published OpenH264 build: its file name and the SHA-256 of the decompressed library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    pub file_name: &'static str,
    pub sha256: &'static str,
}

/// The build Ruffle's loader expects on this Mac (OpenH264 2.7.0, the same names and hashes
/// as `ruffle/video/external/src/decoder/openh264.rs`; a test keeps the two in step).
pub fn pin_for_this_mac() -> Option<Pin> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(Pin {
            file_name: "libopenh264-2.7.0-mac-arm64.dylib",
            sha256: "2e1ae3cd10c08328ca03a1f304fd2a1a2a7e5658c6d5a8582101a963f7995ef0",
        }),
        ("macos", "x86_64") => Some(Pin {
            file_name: "libopenh264-2.7.0-mac-x64.dylib",
            sha256: "31d38bcbe9348e9b44ca38dd08fa1e2af79ffce6521276449ef05e3cd39136f4",
        }),
        _ => None,
    }
}

/// The route for a download: `Ok(None)` is direct (allowed only when no proxy is in use),
/// `Ok(Some(proxy))` goes through that proxy, `Err` is why not to download at all.
pub type Route = Result<Option<Url>, String>;

/// Makes sure the pinned library is in `dir`. Only when it is missing or does not match is
/// `route` called and the library downloaded that way. Blocking; returns the library's path.
pub fn ensure_library(dir: &Path, route: impl FnOnce() -> Route) -> Result<PathBuf, String> {
    let pin = pin_for_this_mac()
        .ok_or_else(|| "OpenH264 is only set up for macOS in this build".to_string())?;
    ensure_library_from(dir, route, DOWNLOAD_BASE, pin)
}

fn ensure_library_from(
    dir: &Path,
    route: impl FnOnce() -> Route,
    base: &str,
    pin: Pin,
) -> Result<PathBuf, String> {
    let path = dir.join(pin.file_name);
    if path.is_file() {
        let bytes = std::fs::read(&path).map_err(|e| format!("can't read {}: {e}", path.shown()))?;
        if sha256_hex(&bytes) == pin.sha256 {
            return Ok(path);
        }
        // A file that does not match is never loaded: replace it.
        tracing::warn!("OpenH264 file in the cache does not match its pinned hash; fetching it again");
        std::fs::remove_file(&path).map_err(|e| format!("can't remove {}: {e}", path.shown()))?;
    }
    let proxy = route().map_err(|why| format!("OpenH264 was not downloaded: {why}"))?;
    let library = download(base, pin, proxy.as_ref())?;
    install(dir, pin, &library)
}

/// Downloads `<base><file>.bz2` through `proxy` and returns the decompressed bytes.
fn download(base: &str, pin: Pin, proxy: Option<&Url>) -> Result<Vec<u8>, String> {
    let url = format!("{base}{}.bz2", pin.file_name);
    let mut builder = crate::privacy::check::client_builder(proxy)?
        .user_agent(concat!("BeastQuest/", env!("CARGO_PKG_VERSION")))
        .timeout(DOWNLOAD_TIMEOUT);
    if proxy.is_none() {
        // Direct means direct: never a system proxy setting.
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(|e| e.to_string())?;
    tracing::info!("Downloading OpenH264 from {url}");
    let response = client
        .get(&url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("OpenH264 download failed: {e}"))?;
    let mut library = Vec::new();
    bzip2::read::BzDecoder::new(response)
        .take(MAX_LIBRARY_BYTES + 1)
        .read_to_end(&mut library)
        .map_err(|e| format!("OpenH264 download could not be unpacked: {e}"))?;
    if library.len() as u64 > MAX_LIBRARY_BYTES {
        return Err(format!("OpenH264 download is larger than {MAX_LIBRARY_BYTES} bytes"));
    }
    Ok(library)
}

/// Writes `library` to `dir` under the pinned name only when its hash matches the pin.
fn install(dir: &Path, pin: Pin, library: &[u8]) -> Result<PathBuf, String> {
    let found = sha256_hex(library);
    if found != pin.sha256 {
        return Err(format!(
            "OpenH264 download does not match its pinned SHA-256 (expected {}, got {found}); not saved",
            pin.sha256
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.shown()))?;
    let path = dir.join(pin.file_name);
    let tmp = dir.join(format!(".{}.partial-{}", pin.file_name, std::process::id()));
    let written = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(library).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("can't save {}: {e}", path.shown()));
    }
    Ok(path)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bq-openh264-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_pin(bytes: &[u8]) -> Pin {
        let hash: &'static str = Box::leak(sha256_hex(bytes).into_boxed_str());
        Pin { file_name: "libopenh264-test.dylib", sha256: hash }
    }

    /// A local listener standing in for the proxy: reports the first byte each client sends,
    /// then closes. Nothing leaves this Mac.
    fn proxy_probe() -> (Url, mpsc::Receiver<u8>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut conn, _)) = listener.accept() {
                let mut first = [0u8; 1];
                if conn.read_exact(&mut first).is_ok() {
                    let _ = tx.send(first[0]);
                }
            }
        });
        (Url::parse(&format!("socks5h://127.0.0.1:{port}")).unwrap(), rx)
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn pins_match_the_ones_ruffles_loader_checks() {
        let ruffle = include_str!("../../ruffle/video/external/src/decoder/openh264.rs");
        let pin = pin_for_this_mac().expect("this build runs on a Mac");
        assert!(ruffle.contains(pin.file_name), "{} is not in Ruffle's loader", pin.file_name);
        assert!(ruffle.contains(pin.sha256), "{} is not in Ruffle's loader", pin.sha256);
        assert!(ruffle.contains("OpenH264Version(2, 7, 0)"), "Ruffle expects another OpenH264 version");
        assert!(ruffle.contains(DOWNLOAD_BASE));
    }

    #[test]
    fn the_download_goes_to_the_saved_proxy() {
        let dir = scratch("proxy");
        let (proxy, seen) = proxy_probe();
        let pin = fake_pin(b"never fetched");
        let err = ensure_library_from(&dir, || Ok(Some(proxy.clone())), DOWNLOAD_BASE, pin).unwrap_err();
        // SOCKS5 opens with version byte 5: the request reached the proxy, not Cisco.
        assert_eq!(seen.recv_timeout(Duration::from_secs(10)), Ok(5), "{err}");
        assert!(!dir.join(pin.file_name).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cached_library_loads_without_asking_for_a_route() {
        let dir = scratch("noroute");
        let pin = fake_pin(b"pretend library");
        std::fs::write(dir.join(pin.file_name), b"pretend library").unwrap();
        let asked = std::cell::Cell::new(false);
        let got = ensure_library_from(&dir, || { asked.set(true); Err("no route".into()) }, DOWNLOAD_BASE, pin);
        assert_eq!(got, Ok(dir.join(pin.file_name)));
        assert!(!asked.get(), "a cached library must not need the network");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_route_downloads_nothing() {
        let dir = scratch("refused");
        let pin = fake_pin(b"never fetched");
        let err = ensure_library_from(&dir, || Err("the proxy check has not passed".into()), DOWNLOAD_BASE, pin).unwrap_err();
        assert!(err.contains("the proxy check has not passed"), "{err}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dead_proxy_means_no_video_and_no_file() {
        let dir = scratch("dead");
        let dead = Url::parse("socks5h://127.0.0.1:1").unwrap();
        let pin = fake_pin(b"never fetched");
        assert!(ensure_library_from(&dir, || Ok(Some(dead.clone())), DOWNLOAD_BASE, pin).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cached_library_that_matches_is_used_without_a_request() {
        let dir = scratch("cached");
        let pin = fake_pin(b"pretend library");
        std::fs::write(dir.join(pin.file_name), b"pretend library").unwrap();
        let dead = Url::parse("socks5h://127.0.0.1:1").unwrap();
        assert_eq!(
            ensure_library_from(&dir, || Ok(Some(dead.clone())), DOWNLOAD_BASE, pin),
            Ok(dir.join(pin.file_name))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cached_library_that_does_not_match_is_removed_and_never_returned() {
        let dir = scratch("swapped");
        let pin = fake_pin(b"pretend library");
        std::fs::write(dir.join(pin.file_name), b"something else").unwrap();
        let dead = Url::parse("socks5h://127.0.0.1:1").unwrap();
        assert!(ensure_library_from(&dir, || Ok(Some(dead.clone())), DOWNLOAD_BASE, pin).is_err());
        assert!(!dir.join(pin.file_name).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_download_that_does_not_match_its_pin_is_not_saved() {
        let dir = scratch("install");
        let pin = fake_pin(b"the real one");
        let err = install(&dir, pin, b"a tampered one").unwrap_err();
        assert!(err.contains("does not match"), "{err}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert_eq!(install(&dir, pin, b"the real one"), Ok(dir.join(pin.file_name)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
