//! Tests for the proxy gate, with a fake SOCKS5 proxy, fake plain-IP services and a fake game
//! server, all on loopback. Hosts reached through the proxy use the `.invalid` top-level
//! domain, which never resolves, so a request that reaches them can only have gone through the
//! proxy. The direct services (this Mac's own address) are plain loopback ports.

use super::check::{self, BlockKind, Family, HomePrefix, ProbeError, Probes, Verdict};
use super::gate::{Gate, GateConfig, Phase};
use super::relay::{Relay, RelayMode, RelayOptions, Route, Upstream};
use super::settings::{self, GatePaths, PrivacySettings};
use reqwest::Url;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// This Mac's own address right now.
pub(crate) const HOME: &str = "203.0.113.7";
/// A recorded home address that is out of date.
const OLD_HOME: &str = "192.0.2.1";
pub(crate) const ELSEWHERE: &str = "198.51.100.20";
const CHECK_HOST: &str = "ip-check.invalid";
const CHECK_HOST_V6: &str = "ip6-check.invalid";
const GAME_HOST: &str = "game.invalid";
const GAME_PORT: u16 = 5588;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const LONG: Duration = Duration::from_secs(3600);

// ---- fakes -------------------------------------------------------------------------------

/// A minimal SOCKS5 proxy (no auth, CONNECT only) that sends named hosts to local ports and
/// refuses the rest ("host unreachable"), as a proxy without that route would.
pub(crate) struct FakeSocks {
    port: u16,
    /// `host:port` of every CONNECT it was asked for.
    targets: Arc<Mutex<Vec<String>>>,
    stopped: Arc<std::sync::atomic::AtomicBool>,
}

impl FakeSocks {
    fn start(routes: HashMap<String, u16>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let targets = Arc::new(Mutex::new(Vec::new()));
        let seen = targets.clone();
        let routes = Arc::new(routes);
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_flag = stopped.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stop_flag.load(Ordering::SeqCst) {
                    return; // drops the listener: the proxy is down
                }
                let Ok(conn) = conn else { continue };
                let seen = seen.clone();
                let routes = routes.clone();
                std::thread::spawn(move || {
                    let _ = serve_socks(conn, &seen, &routes);
                });
            }
        });
        Self { port, targets, stopped }
    }

    /// The proxy goes down: from now on connecting to it is refused.
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        let deadline = Instant::now() + IO_TIMEOUT;
        while TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
            assert!(Instant::now() < deadline, "fake proxy did not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn url(&self) -> Url {
        Url::parse(&format!("socks5h://127.0.0.1:{}", self.port)).unwrap()
    }

    fn targets(&self) -> Vec<String> {
        self.targets.lock().unwrap().clone()
    }

    fn game_connects(&self) -> usize {
        let game = format!("{GAME_HOST}:{GAME_PORT}");
        self.targets().iter().filter(|t| **t == game).count()
    }
}

fn serve_socks(mut conn: TcpStream, seen: &Mutex<Vec<String>>, routes: &HashMap<String, u16>) -> io::Result<()> {
    let mut head = [0u8; 2];
    conn.read_exact(&mut head)?;
    let mut methods = vec![0u8; head[1] as usize];
    conn.read_exact(&mut methods)?;
    conn.write_all(&[0x05, 0x00])?;
    let mut req = [0u8; 4];
    conn.read_exact(&mut req)?;
    let host = match req[3] {
        0x03 => {
            let mut len = [0u8; 1];
            conn.read_exact(&mut len)?;
            let mut name = vec![0u8; len[0] as usize];
            conn.read_exact(&mut name)?;
            String::from_utf8_lossy(&name).into_owned()
        }
        0x01 => {
            let mut ip = [0u8; 4];
            conn.read_exact(&mut ip)?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        _ => return Err(io::Error::other("unsupported address type")),
    };
    let mut port = [0u8; 2];
    conn.read_exact(&mut port)?;
    let port = u16::from_be_bytes(port);
    seen.lock().unwrap().push(format!("{host}:{port}"));
    let Some(local) = routes.get(&format!("{host}:{port}")) else {
        conn.write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0])?;
        return Ok(());
    };
    let target = TcpStream::connect(("127.0.0.1", *local))?;
    conn.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])?;
    let (mut a, mut b) = (conn.try_clone()?, target.try_clone()?);
    std::thread::spawn(move || {
        let _ = io::copy(&mut a, &mut b);
        let _ = b.shutdown(Shutdown::Write);
    });
    let (mut c, mut d) = (target, conn);
    let _ = io::copy(&mut c, &mut d);
    let _ = d.shutdown(Shutdown::Both);
    Ok(())
}

/// A plain-IP service: answers every request with `ip` and keeps each request head.
struct FakeIpEndpoint {
    port: u16,
    ip: Arc<Mutex<String>>,
    heads: Arc<Mutex<Vec<String>>>,
}

impl FakeIpEndpoint {
    fn start(ip: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let ip = Arc::new(Mutex::new(ip.to_string()));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let (answer, kept) = (ip.clone(), heads.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else { continue };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    match conn.read(&mut byte) {
                        Ok(1) => head.push(byte[0]),
                        _ => break,
                    }
                }
                kept.lock().unwrap().push(String::from_utf8_lossy(&head).into_owned());
                let body = answer.lock().unwrap().clone();
                let _ = write!(
                    conn,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { port, ip, heads }
    }

    fn set_ip(&self, ip: &str) {
        *self.ip.lock().unwrap() = ip.to_string();
    }

    fn hits(&self) -> usize {
        self.heads.lock().unwrap().len()
    }

    fn direct_url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
}

/// A game server that echoes every byte.
fn start_echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { continue };
            std::thread::spawn(move || {
                let mut out = conn.try_clone().unwrap();
                let mut inp = conn;
                let _ = io::copy(&mut inp, &mut out);
            });
        }
    });
    port
}

/// A listener that counts connections: the "direct" target a fallback would reach.
struct CountingTarget {
    port: u16,
    accepts: Arc<AtomicUsize>,
}

impl CountingTarget {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepts = Arc::new(AtomicUsize::new(0));
        let count = accepts.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if conn.is_ok() {
                    count.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        Self { port, accepts }
    }

    fn accepts(&self) -> usize {
        self.accepts.load(Ordering::SeqCst)
    }
}

/// A local port nothing listens on: a proxy that is down, or a Mac with no IPv6.
fn dead_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// The client side of a SOCKS5 CONNECT by host name, as the game socket does it.
fn socks_connect(proxy: &Url, host: &str, port: u16) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect(("127.0.0.1", proxy.port().unwrap()))?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.write_all(&[0x05, 0x01, 0x00])?;
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply)?;
    if reply != [0x05, 0x00] {
        return Err(io::Error::other("auth refused"));
    }
    let mut req = vec![0x05, 0x01, 0x00, 0x03, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req)?;
    let mut head = [0u8; 10];
    stream.read_exact(&mut head)?;
    if head[1] != 0x00 {
        return Err(io::Error::other(format!("connect refused ({})", head[1])));
    }
    Ok(stream)
}

fn echo_round_trip(stream: &mut TcpStream, msg: &[u8]) -> io::Result<()> {
    stream.write_all(msg)?;
    let mut back = vec![0u8; msg.len()];
    stream.read_exact(&mut back)?;
    if back != msg {
        return Err(io::Error::other("echo mismatch"));
    }
    Ok(())
}

/// Whether the peer has closed `stream`: a read gives end of stream or a reset. A read that
/// only times out means the connection is still open.
fn is_closed(stream: &mut TcpStream) -> bool {
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut byte = [0u8; 1];
    match stream.read(&mut byte) {
        Ok(0) => true,
        Ok(_) => false,
        Err(e) => !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut),
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "beastquest-privacy-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The fake network: a proxy that reaches the IPv4 service (and the IPv6 one when it has an
/// IPv6 path) and the game, plus the direct services that tell this Mac's own address.
pub(crate) struct World {
    pub(crate) socks: FakeSocks,
    /// What the IPv4 service sees through the proxy.
    exit4: FakeIpEndpoint,
    /// What the IPv6 service sees through the proxy (reached only when the proxy has IPv6).
    exit6: FakeIpEndpoint,
    /// This Mac's own IPv4 address (asked directly).
    own4: FakeIpEndpoint,
    /// This Mac's own IPv6 address, when it has one.
    own6: Option<FakeIpEndpoint>,
    own6_dead: u16,
}

/// The proxy exits at `exit` over IPv4 and has no IPv6 path; this Mac is at `HOME` with no IPv6.
pub(crate) fn world(exit: &str) -> World {
    world_with(exit, None, None)
}

fn world_with(exit4: &str, exit6: Option<&str>, own6: Option<&str>) -> World {
    let exit4_ep = FakeIpEndpoint::start(exit4);
    let exit6_ep = FakeIpEndpoint::start(exit6.unwrap_or("2001:db8:ffff::1"));
    let game = start_echo_server();
    let mut routes = HashMap::from([
        (format!("{CHECK_HOST}:80"), exit4_ep.port),
        (format!("{GAME_HOST}:{GAME_PORT}"), game),
    ]);
    if exit6.is_some() {
        routes.insert(format!("{CHECK_HOST_V6}:80"), exit6_ep.port);
    }
    World {
        socks: FakeSocks::start(routes),
        exit4: exit4_ep,
        exit6: exit6_ep,
        own4: FakeIpEndpoint::start(HOME),
        own6: own6.map(FakeIpEndpoint::start),
        own6_dead: dead_port(),
    }
}

impl World {
    pub(crate) fn settings(&self) -> PrivacySettings {
        PrivacySettings {
            check_url: format!("http://{CHECK_HOST}/"),
            check_url_v6: format!("http://{CHECK_HOST_V6}/"),
            direct_url: self.own4.direct_url(),
            direct_url_v6: match &self.own6 {
                Some(own6) => own6.direct_url(),
                None => format!("http://127.0.0.1:{}/", self.own6_dead),
            },
            ..PrivacySettings::default()
        }
    }
}

/// A gate on temporary files, with long timers (tests shorten what they exercise) and a fake
/// list of interface addresses.
pub(crate) struct Rig {
    pub(crate) gate: Arc<Gate>,
    dir: TempDir,
    interfaces: Arc<Mutex<Vec<IpAddr>>>,
}

pub(crate) fn rig(
    upstream: Option<Url>,
    required: bool,
    home: Option<&str>,
    settings: &PrivacySettings,
    tune: impl FnOnce(&mut GateConfig),
) -> Rig {
    let dir = TempDir::new();
    let paths = GatePaths {
        settings: dir.0.join("privacy.json"),
        home: dir.0.join("home-ip.txt"),
    };
    settings::save_settings(&paths.settings, settings).unwrap();
    if let Some(home) = home {
        std::fs::write(&paths.home, format!("{home}\n")).unwrap();
    }
    let interfaces = Arc::new(Mutex::new(Vec::new()));
    let source = interfaces.clone();
    let mut config = GateConfig::new(upstream, None, required, paths);
    config.hold_limit = IO_TIMEOUT;
    config.check_timeout = IO_TIMEOUT;
    config.fresh_for = LONG;
    config.recheck = Some(LONG);
    config.retry_start = LONG;
    config.network_poll = LONG;
    config.interfaces = Arc::new(move || source.lock().unwrap().clone());
    tune(&mut config);
    Rig {
        gate: Arc::new(Gate::new(config)),
        dir,
        interfaces,
    }
}

/// A gate in front of `world`'s proxy, required, with `home` recorded (or not).
pub(crate) fn proxied(world: &World, home: Option<&str>) -> Rig {
    rig(Some(world.socks.url()), true, home, &world.settings(), |_| {})
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn reason_of(verdict: &Verdict) -> &str {
    match verdict {
        Verdict::Blocked { reason, .. } => reason,
        Verdict::Safe { .. } => panic!("expected a block, got {verdict:?}"),
    }
}

// ---- the six required cases --------------------------------------------------------------

#[test]
fn proxy_down_refuses_and_never_connects_directly() {
    let direct = CountingTarget::start();
    let own4 = FakeIpEndpoint::start(HOME);
    let proxy = Url::parse(&format!("socks5h://127.0.0.1:{}", dead_port())).unwrap();
    let target = format!("http://127.0.0.1:{}/", direct.port);
    let settings = PrivacySettings {
        // The proxied probes are aimed straight at a reachable address: they still only use
        // the proxy.
        check_url: target.clone(),
        check_url_v6: target,
        direct_url: own4.direct_url(),
        direct_url_v6: format!("http://127.0.0.1:{}/", dead_port()),
        ..PrivacySettings::default()
    };
    let rig = rig(Some(proxy), true, None, &settings, |_| {});

    let verdict = rig.gate.check_now().unwrap();
    assert!(reason_of(&verdict).contains("could not connect through the proxy"), "{verdict:?}");
    assert_eq!(verdict.kind(), Some(BlockKind::Unconfirmed));
    assert_eq!(rig.gate.phase(), Phase::Blocked);
    assert_eq!(rig.gate.relay().unwrap().mode(), RelayMode::Closed);

    // A game connection through the gate is dropped, not sent anywhere else.
    let client = rig.gate.client_proxy().unwrap();
    assert!(socks_connect(&client, "127.0.0.1", direct.port).is_err());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(direct.accepts(), 0, "nothing may reach the target directly");
}

#[test]
fn outbound_equal_to_this_macs_address_refuses() {
    // No home address recorded: the live direct probe alone catches it.
    let w = world(HOME);
    let rig = proxied(&w, None);
    let verdict = rig.gate.check_now().unwrap();
    assert!(reason_of(&verdict).contains("the same address this Mac has without it"), "{verdict:?}");
    assert_eq!(verdict.kind(), Some(BlockKind::Leak));
    let status = rig.gate.status();
    assert_eq!(status.differs_from_home(), Some(false));
    assert_eq!(status.own, vec![ip(HOME)]);
    let client = rig.gate.client_proxy().unwrap();
    assert!(socks_connect(&client, GAME_HOST, GAME_PORT).is_err());
    assert_eq!(w.socks.game_connects(), 0, "the game must never reach the proxy while blocked");

    // A recorded home address catches it too, with its own reason.
    let w = world(ELSEWHERE);
    let rig = proxied(&w, Some(ELSEWHERE));
    assert!(reason_of(&rig.gate.check_now().unwrap()).contains("your recorded home address"));
}

#[test]
fn outbound_different_from_home_allows_through_the_proxy() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);

    assert_eq!(rig.gate.check_now().unwrap(), Verdict::Safe { v4: ip(ELSEWHERE), v6: None });
    let status = rig.gate.status();
    assert_eq!(status.phase, Phase::Safe);
    assert_eq!(status.outbound, vec![ip(ELSEWHERE)]);
    assert_eq!(status.own, vec![ip(HOME)]);
    assert_eq!(status.differs_from_home(), Some(true));
    assert!(status.checked_text().is_some());
    assert!(!rig.gate.take_reload_request(), "a first pass needs no reload");

    let client = rig.gate.client_proxy().unwrap();
    assert_eq!(client.host_str(), Some("127.0.0.1"));
    assert_ne!(client.port(), Some(w.socks.port), "clients talk to the relay, not the proxy");
    let mut game = socks_connect(&client, GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut game, b"%xt%zm%moveToCell%").unwrap();

    // The proxied probes and the game went through the proxy, by name; the direct probe went
    // straight to its own service and nowhere else.
    let targets = w.socks.targets();
    assert!(targets.contains(&format!("{CHECK_HOST}:80")), "{targets:?}");
    assert!(targets.contains(&format!("{CHECK_HOST_V6}:80")), "{targets:?}");
    assert!(targets.contains(&format!("{GAME_HOST}:{GAME_PORT}")), "{targets:?}");
    assert!(!targets.iter().any(|t| t.starts_with("127.0.0.1")), "{targets:?}");
    assert_eq!(w.exit4.hits(), 1);
    assert_eq!(w.own4.hits(), 1);
}

#[test]
fn mid_session_flip_drops_the_connection_and_retry_reloads() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    assert!(rig.gate.check_now().unwrap().is_safe());
    let client = rig.gate.client_proxy().unwrap();
    let mut game = socks_connect(&client, GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut game, b"hello").unwrap();
    assert_eq!(rig.gate.relay().unwrap().live_count(), 1);

    // The route starts leaking: the next check sees this Mac's own address.
    w.exit4.set_ip(HOME);
    assert!(!rig.gate.check_now().unwrap().is_safe());
    assert_eq!(rig.gate.phase(), Phase::Blocked);
    assert!(is_closed(&mut game), "the live game connection must be dropped");
    assert_eq!(rig.gate.relay().unwrap().live_count(), 0);
    assert!(socks_connect(&client, GAME_HOST, GAME_PORT).is_err(), "new connections refused");

    // Fixed; Retry passes and asks the app to load the game again.
    w.exit4.set_ip(ELSEWHERE);
    assert!(rig.gate.check_now().unwrap().is_safe());
    assert!(rig.gate.take_reload_request());
    assert!(!rig.gate.take_reload_request(), "the reload request is taken once");
    let mut again = socks_connect(&client, GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut again, b"back").unwrap();
}

#[test]
fn no_proxy_and_not_required_allows_direct() {
    let rig = rig(None, false, None, &PrivacySettings::default(), |_| {});
    assert_eq!(rig.gate.phase(), Phase::Direct);
    assert!(rig.gate.is_direct());
    assert_eq!(rig.gate.client_proxy(), None);
    assert_eq!(rig.gate.route(None), None, "the game connects as before");
    assert!(rig.gate.relay().is_none());
    assert!(rig.gate.check_now().is_none(), "nothing to check, and no probe runs without a proxy");
}

#[test]
fn proxy_required_but_missing_refuses() {
    let direct = CountingTarget::start();
    let rig = rig(None, true, Some(HOME), &PrivacySettings::default(), |_| {});
    let status = rig.gate.status();
    assert_eq!(status.phase, Phase::Blocked);
    assert!(status.needs_restart);
    assert!(status.reason.unwrap().contains("A proxy is required, but none is set"));

    // Every client still gets the relay, which has nowhere to send anything.
    let client = rig.gate.client_proxy().unwrap();
    assert_eq!(rig.gate.route(None), Some(client.clone()));
    assert!(socks_connect(&client, "127.0.0.1", direct.port).is_err());
    assert!(rig.gate.check_now().is_none());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(direct.accepts(), 0);
}

// ---- launch hold ------------------------------------------------------------------------

#[test]
fn launch_connections_wait_for_the_first_verdict() {
    let w = world(ELSEWHERE);
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| c.hold_limit = Duration::from_secs(10));
    assert_eq!(rig.gate.phase(), Phase::Checking);
    assert_eq!(rig.gate.relay().unwrap().mode(), RelayMode::Hold);

    // The game connects before any check: it waits, and nothing reaches the game server.
    let client = rig.gate.client_proxy().unwrap();
    let pending = std::thread::spawn(move || socks_connect(&client, GAME_HOST, GAME_PORT));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(w.socks.game_connects(), 0);

    assert!(rig.gate.check_now().unwrap().is_safe());
    let mut game = pending.join().unwrap().unwrap();
    echo_round_trip(&mut game, b"late but fine").unwrap();
    assert!(!rig.gate.take_reload_request());
}

#[test]
fn launch_connection_past_the_hold_limit_is_dropped_and_the_game_reloads() {
    let w = world(ELSEWHERE);
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| c.hold_limit = Duration::from_millis(200));
    let client = rig.gate.client_proxy().unwrap();
    assert!(socks_connect(&client, GAME_HOST, GAME_PORT).is_err());
    assert_eq!(rig.gate.relay().unwrap().held_dropped(), 1);
    assert!(rig.gate.check_now().unwrap().is_safe());
    assert!(rig.gate.take_reload_request(), "the load that timed out must be tried again");
}

// ---- 1: the verdict rests on the live address, not on a file -------------------------------

#[test]
fn a_stale_home_file_cannot_pass_a_leak() {
    // The proxy exits at this Mac's address now; the recorded file still has an old one.
    let w = world(HOME);
    let rig = proxied(&w, Some(OLD_HOME));
    let verdict = rig.gate.check_now().unwrap();
    assert_eq!(verdict.kind(), Some(BlockKind::Leak), "{verdict:?}");
    assert!(socks_connect(&rig.gate.client_proxy().unwrap(), GAME_HOST, GAME_PORT).is_err());
}

#[test]
fn a_failed_direct_probe_blocks_and_never_passes() {
    // The proxy is fine and differs from the recorded home, but this Mac's own address can't
    // be learned: unknown is not a pass.
    let w = world(ELSEWHERE);
    w.own4.set_ip("<html>rate limited</html>");
    let garbled = proxied(&w, Some(OLD_HOME));
    let verdict = garbled.gate.check_now().unwrap();
    assert_eq!(verdict.kind(), Some(BlockKind::Unconfirmed), "{verdict:?}");
    assert!(reason_of(&verdict).contains("could not learn this Mac's own address"));

    let direct_dead = PrivacySettings {
        direct_url: format!("http://127.0.0.1:{}/", dead_port()),
        ..w.settings()
    };
    let unreachable = rig(Some(w.socks.url()), true, Some(OLD_HOME), &direct_dead, |_| {});
    assert_eq!(unreachable.gate.check_now().unwrap().kind(), Some(BlockKind::Unconfirmed));
}

// ---- 2: every address family the proxy carries is checked, by prefix ------------------------

fn probes(v4: &str, v6: Result<&str, ProbeError>, own4: &str, local_v6: &[&str]) -> Probes {
    Probes {
        proxied_v4: Ok(ip(v4)),
        proxied_v6: v6.map(ip),
        direct_v4: Ok(ip(own4)),
        direct_v6: Err(ProbeError::NoConnection("no IPv6".into())),
        local_v6: local_v6.iter().map(|s| s.parse().unwrap()).collect(),
    }
}

#[test]
fn decide_compares_ipv6_by_prefix_and_blocks_what_it_cannot_compare() {
    let no_v6 = || Err(ProbeError::NoConnection("refused".into()));
    // No IPv6 path through the proxy: IPv4 decides.
    assert_eq!(
        check::decide(&probes(ELSEWHERE, no_v6(), HOME, &[]), &[]),
        Verdict::Safe { v4: ip(ELSEWHERE), v6: None }
    );
    // An IPv6 exit in the same /64 as this Mac (the review's case) blocks ...
    let same64 = check::decide(&probes(ELSEWHERE, Ok("2001:db8::1"), HOME, &["2001:db8::7"]), &[]);
    assert_eq!(same64.kind(), Some(BlockKind::Leak), "{same64:?}");
    // ... and so does one elsewhere in the home /56.
    let same56 = check::decide(&probes(ELSEWHERE, Ok("2001:db8:0:ff::1"), HOME, &["2001:db8:0:1::7"]), &[]);
    assert_eq!(same56.kind(), Some(BlockKind::Leak), "{same56:?}");
    // An IPv6 exit outside the home block passes, with both addresses.
    assert_eq!(
        check::decide(&probes(ELSEWHERE, Ok("2001:db8:99::1"), HOME, &["2001:db8:1::7"]), &[]),
        Verdict::Safe { v4: ip(ELSEWHERE), v6: Some(ip("2001:db8:99::1")) }
    );
    // A working IPv6 path with nothing to compare it with blocks.
    let blind = check::decide(&probes(ELSEWHERE, Ok("2001:db8:99::1"), HOME, &[]), &[]);
    assert_eq!(blind.kind(), Some(BlockKind::Unconfirmed), "{blind:?}");
    // A recorded block is something to compare with, and a wider one catches more.
    let recorded = [HomePrefix::parse("2001:db8::/48").unwrap()];
    assert_eq!(
        check::decide(&probes(ELSEWHERE, Ok("2001:db8:0:99::1"), HOME, &[]), &recorded).kind(),
        Some(BlockKind::Leak)
    );
    assert!(check::decide(&probes(ELSEWHERE, Ok("2001:db8:1::1"), HOME, &[]), &recorded).is_safe());
    // An IPv6 probe that connected but failed is unknown, not a missing path.
    let failed = check::decide(&probes(ELSEWHERE, Err(ProbeError::Failed("timed out".into())), HOME, &[]), &[]);
    assert_eq!(failed.kind(), Some(BlockKind::Unconfirmed));
    // The live IPv6 probe counts as this Mac's address too.
    let mut live = probes(ELSEWHERE, Ok("2001:db8:5::9"), HOME, &[]);
    live.direct_v6 = Ok(ip("2001:db8:5::1"));
    assert_eq!(check::decide(&live, &[]).kind(), Some(BlockKind::Leak));
    // A recorded IPv4 block catches the IPv4 exit.
    let block24 = [HomePrefix::parse("198.51.100.0/24").unwrap()];
    assert_eq!(check::decide(&probes(ELSEWHERE, no_v6(), HOME, &[]), &block24).kind(), Some(BlockKind::Leak));
}

#[test]
fn ipv6_through_the_proxy_is_probed_and_compared() {
    // The proxy carries IPv6 and exits inside this Mac's IPv6 block: blocked.
    let w = world_with(ELSEWHERE, Some("2001:db8:1:2::9"), None);
    let rig = proxied(&w, None);
    *rig.interfaces.lock().unwrap() = vec![ip("2001:db8:1:5::1"), ip("fe80::1"), ip("192.168.1.10")];
    let verdict = rig.gate.check_now().unwrap();
    assert_eq!(verdict.kind(), Some(BlockKind::Leak), "{verdict:?}");
    assert_eq!(w.exit6.hits(), 1, "the IPv6 service was asked through the proxy");

    // Outside the home block: passes, and both addresses show.
    *rig.interfaces.lock().unwrap() = vec![ip("2001:db8:77::1")];
    assert_eq!(
        rig.gate.check_now().unwrap(),
        Verdict::Safe { v4: ip(ELSEWHERE), v6: Some(ip("2001:db8:1:2::9")) }
    );
    assert_eq!(rig.gate.status().outbound, vec![ip(ELSEWHERE), ip("2001:db8:1:2::9")]);

    // This Mac shows no IPv6 at all and nothing is recorded: nothing to compare, blocked.
    rig.interfaces.lock().unwrap().clear();
    assert_eq!(rig.gate.check_now().unwrap().kind(), Some(BlockKind::Unconfirmed));

    // The live IPv6 probe alone is enough to compare with.
    let w = world_with(ELSEWHERE, Some("2001:db8:1:2::9"), Some("2001:db8:1:3::4"));
    let rig = proxied(&w, None);
    assert_eq!(rig.gate.check_now().unwrap().kind(), Some(BlockKind::Leak));
}

#[test]
fn a_proxy_that_refuses_ipv6_passes_on_ipv4() {
    // The fake proxy answers "host unreachable" for the IPv6 service: no IPv6 path.
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    assert_eq!(rig.gate.check_now().unwrap(), Verdict::Safe { v4: ip(ELSEWHERE), v6: None });
    assert!(w.socks.targets().contains(&format!("{CHECK_HOST_V6}:80")));
    assert_eq!(w.exit6.hits(), 0);
}

// ---- 4: no route hands out an unchecked proxy -------------------------------------------------

#[test]
fn a_direct_gate_never_hands_out_a_requested_proxy() {
    let direct = CountingTarget::start();
    let rig = rig(None, false, None, &PrivacySettings::default(), |_| {});
    let raw = Url::parse(&format!("socks5h://127.0.0.1:{}", direct.port)).unwrap();
    let routed = rig.gate.route(Some(raw.clone())).unwrap();
    assert_ne!(routed, raw, "an unchecked proxy was handed out");
    assert!(socks_connect(&routed, GAME_HOST, GAME_PORT).is_err());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(direct.accepts(), 0);
}

#[test]
fn a_proxy_asked_for_after_a_direct_start_gets_a_checked_gate() {
    let w = world(ELSEWHERE);
    let settings = w.settings();
    let mut dirs = Vec::new();
    let mut start = |requested: Option<Url>| {
        let r = rig(requested, false, None, &settings, |_| {});
        dirs.push(r.dir);
        r.gate
    };

    let direct = super::select_gate(None, None, &mut start);
    assert!(direct.is_direct());
    // File > Open with a proxy typed in: a new gate in front of that proxy.
    let asked = w.socks.url();
    let checked = super::select_gate(Some(direct.clone()), Some(&asked), &mut start);
    assert!(!Arc::ptr_eq(&direct, &checked));
    let routed = checked.route(Some(asked.clone())).unwrap();
    assert_ne!(routed, asked, "the launch gets the relay, not the raw proxy");
    assert_eq!(checked.phase(), Phase::Checking);
    assert!(checked.check_now().unwrap().is_safe());
    let mut game = socks_connect(&routed, GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut game, b"checked").unwrap();

    // Once a gate stands in front of a proxy, later launches use it, whatever they ask for.
    let other = Url::parse("socks5h://127.0.0.1:9").unwrap();
    let same = super::select_gate(Some(checked.clone()), Some(&other), &mut start);
    assert!(Arc::ptr_eq(&checked, &same));
    assert_eq!(same.route(Some(other)), checked.client_proxy());
    // And a call that asks for nothing keeps whatever runs.
    assert!(Arc::ptr_eq(&checked, &super::select_gate(Some(checked.clone()), None, &mut start)));
}

// ---- 5: event checks between timer ticks ----------------------------------------------------

#[test]
fn a_leak_after_a_pass_is_caught_before_a_new_connection_uses_it() {
    let w = world(ELSEWHERE);
    // Long enough that a busy machine still makes the first connection on a fresh pass.
    let fresh_for = Duration::from_secs(3);
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| c.fresh_for = fresh_for);
    rig.gate.start_background();
    wait_until("the first pass", || rig.gate.phase() == Phase::Safe);
    let client = rig.gate.client_proxy().unwrap();
    let mut game = socks_connect(&client, GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut game, b"fresh").unwrap();
    let game_connects = w.socks.game_connects();

    // The route starts leaking; the timer is an hour away.
    w.exit4.set_ip(HOME);
    std::thread::sleep(fresh_for + Duration::from_millis(100));
    assert!(
        socks_connect(&client, GAME_HOST, GAME_PORT).is_err(),
        "a new connection after the pass went stale must wait for a check"
    );
    assert_eq!(w.socks.game_connects(), game_connects, "the held connection never reached the game");
    wait_until("the leak block", || rig.gate.phase() == Phase::Blocked);
    assert_eq!(rig.gate.status().kind, Some(BlockKind::Leak));
    assert!(rig.gate.relay().unwrap().stale_holds() >= 1);
    assert!(is_closed(&mut game), "the open connection is dropped by the block");
}

#[test]
fn a_fresh_pass_lets_new_connections_through_without_a_check() {
    let w = world(ELSEWHERE);
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| c.fresh_for = Duration::from_secs(30));
    rig.gate.start_background();
    wait_until("the first pass", || rig.gate.phase() == Phase::Safe);
    let checks = w.exit4.hits();
    let client = rig.gate.client_proxy().unwrap();
    for _ in 0..3 {
        let mut game = socks_connect(&client, GAME_HOST, GAME_PORT).unwrap();
        echo_round_trip(&mut game, b"quick").unwrap();
    }
    assert_eq!(w.exit4.hits(), checks, "no check while the pass is fresh");
    assert_eq!(rig.gate.relay().unwrap().stale_holds(), 0);
}

#[test]
fn a_network_change_holds_new_connections_until_a_check() {
    let w = world(ELSEWHERE);
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| c.network_poll = Duration::from_millis(30));
    rig.gate.start_background();
    wait_until("the first pass", || rig.gate.phase() == Phase::Safe);
    let checks = w.exit4.hits();

    // The network changes and the route now leaks. The pass is fresh (an hour) and the timer
    // is an hour away: only the network watch can notice.
    w.exit4.set_ip(HOME);
    rig.interfaces.lock().unwrap().push(ip("10.8.0.2"));
    wait_until("the network check", || rig.gate.phase() == Phase::Blocked);
    assert!(w.exit4.hits() > checks);
    assert!(socks_connect(&rig.gate.client_proxy().unwrap(), GAME_HOST, GAME_PORT).is_err());
}

#[test]
fn a_pass_from_before_a_route_change_covers_nothing() {
    let upstream = start_echo_server();
    let stale = Arc::new(AtomicUsize::new(0));
    let count = stale.clone();
    let relay = Relay::start(
        Some(Upstream { host: "127.0.0.1".into(), port: upstream }),
        RelayMode::Hold,
        RelayOptions {
            fresh_for: Some(LONG),
            on_stale: Some(Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            })),
            ..RelayOptions::new(Duration::from_millis(300))
        },
    )
    .unwrap();
    // A check starts, the network changes, then that check passes.
    let started = Instant::now();
    std::thread::sleep(Duration::from_millis(5));
    relay.mark_stale();
    relay.open_verified(started);
    let mut client = TcpStream::connect(relay.addr()).unwrap();
    assert!(is_closed(&mut client), "held past the limit and dropped, never forwarded");
    assert!(stale.load(Ordering::SeqCst) >= 1, "it asked for a new check");
    assert_eq!(relay.live_count(), 0);

    // A check that started after the change covers new connections.
    relay.open_verified(Instant::now());
    let mut client = TcpStream::connect(relay.addr()).unwrap();
    echo_round_trip(&mut client, b"covered").unwrap();
}

#[test]
fn proxy_dying_mid_session_blocks_at_once_with_a_plain_reason() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    rig.gate.start_background();
    wait_until("the first pass", || rig.gate.phase() == Phase::Safe);
    let client = rig.gate.client_proxy().unwrap();
    let mut game = socks_connect(&client, GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut game, b"before").unwrap();

    w.socks.stop();
    // The game reconnects; the proxy refuses; the gate checks at once and blocks.
    assert!(socks_connect(&client, GAME_HOST, GAME_PORT).is_err());
    wait_until("the failure check", || rig.gate.phase() == Phase::Blocked);
    let reason = rig.gate.status().reason.unwrap();
    assert!(reason.contains("could not connect through the proxy"), "{reason}");
    assert!(is_closed(&mut game), "live connections are dropped too");
}

// ---- requests that must leave through the proxy (library updates) ----------------------------

#[test]
fn library_requests_get_the_relay_only_after_a_pass() {
    let w = world(ELSEWHERE);
    let gated = proxied(&w, None);
    // Still checking: it waits as long as it was told to, then says why.
    let err = gated.gate.checked_route(Duration::from_millis(100)).unwrap_err();
    assert!(err.contains("not finished"), "{err}");

    // A pass while a request waits lets it go, through the relay.
    let gate = gated.gate.clone();
    let waiting = std::thread::spawn(move || gate.checked_route(IO_TIMEOUT));
    std::thread::sleep(Duration::from_millis(50));
    assert!(gated.gate.check_now().unwrap().is_safe());
    let route = waiting.join().unwrap().unwrap();
    assert_eq!(Some(route.clone()), gated.gate.client_proxy());
    assert_ne!(route.port(), Some(w.socks.port), "the relay, never the proxy itself");

    // A client built the way the library updater builds one reaches its server through the
    // proxy, by name.
    let client = check::client_builder(Some(&route)).unwrap().timeout(IO_TIMEOUT).build().unwrap();
    let body = client.get(format!("http://{CHECK_HOST}/")).send().unwrap().text().unwrap();
    assert_eq!(body, ELSEWHERE);

    // A block refuses new requests with its reason, and the same client can't get through.
    w.exit4.set_ip(HOME);
    assert!(!gated.gate.check_now().unwrap().is_safe());
    let err = gated.gate.checked_route(IO_TIMEOUT).unwrap_err();
    assert!(err.contains("the same address this Mac has"), "{err}");
    assert!(client.get(format!("http://{CHECK_HOST}/")).send().is_err());

    // No proxy in use: no route at all.
    let direct = rig(None, false, None, &PrivacySettings::default(), |_| {});
    assert!(direct.gate.checked_route(IO_TIMEOUT).unwrap_err().contains("No proxy"));
}

// ---- 6: robustness ------------------------------------------------------------------------

#[test]
fn a_leak_block_holds_with_no_timed_checks_until_retry() {
    let w = world(ELSEWHERE);
    // Timed checks every 50 ms and a 30 ms network watch: if anything other than Retry could
    // check while a leak blocks, it would within this test.
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| {
        c.recheck = Some(Duration::from_millis(50));
        c.network_poll = Duration::from_millis(30);
    });
    rig.gate.start_background();
    wait_until("the first pass", || rig.gate.phase() == Phase::Safe);
    wait_until("timed checks", || w.exit4.hits() >= 3);

    w.exit4.set_ip(HOME);
    wait_until("the leak block", || rig.gate.phase() == Phase::Blocked);
    assert_eq!(rig.gate.status().kind, Some(BlockKind::Leak));

    // The route is fixed and the network changes, yet nothing checks ...
    w.exit4.set_ip(ELSEWHERE);
    let checks = w.exit4.hits();
    rig.interfaces.lock().unwrap().push(ip("10.8.0.2"));
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(w.exit4.hits(), checks, "a check ran while a leak blocked");
    assert_eq!(rig.gate.phase(), Phase::Blocked);
    assert_eq!(rig.gate.status().next_retry, None);
    // ... until Retry.
    rig.gate.request_check();
    wait_until("the retry pass", || rig.gate.phase() == Phase::Safe);
    assert!(rig.gate.take_reload_request());
}

#[test]
fn an_unconfirmed_block_retries_on_its_own() {
    let w = world(ELSEWHERE);
    w.own4.set_ip("not an address");
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| {
        c.retry_start = Duration::from_millis(50);
        c.recheck = Some(Duration::from_millis(200));
    });
    rig.gate.start_background();
    wait_until("the unconfirmed block", || rig.gate.status().kind == Some(BlockKind::Unconfirmed));
    assert!(rig.gate.status().next_retry.is_some());
    wait_until("two more tries", || w.own4.hits() >= 3);
    w.own4.set_ip(HOME);
    wait_until("the pass on its own", || rig.gate.phase() == Phase::Safe);
    assert!(rig.gate.take_reload_request());
}

#[test]
fn accept_errors_back_off() {
    let mut wait = Duration::ZERO;
    let mut seen = Vec::new();
    for _ in 0..10 {
        wait = super::relay::next_accept_backoff(wait);
        seen.push(wait.as_millis());
    }
    assert_eq!(seen, [10, 20, 40, 80, 160, 320, 640, 1000, 1000, 1000]);
}

#[cfg(unix)]
fn socket_port(fd: i32, peer: bool) -> Option<u16> {
    // SAFETY: plain getsockname/getpeername into a zeroed sockaddr_storage of the given length.
    unsafe {
        let mut addr: libc::sockaddr_storage = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        let ptr = &mut addr as *mut libc::sockaddr_storage as *mut libc::sockaddr;
        let rc = if peer { libc::getpeername(fd, ptr, &mut len) } else { libc::getsockname(fd, ptr, &mut len) };
        if rc != 0 {
            return None;
        }
        match i32::from(addr.ss_family) {
            libc::AF_INET => Some(u16::from_be((*(ptr as *const libc::sockaddr_in)).sin_port)),
            libc::AF_INET6 => Some(u16::from_be((*(ptr as *const libc::sockaddr_in6)).sin6_port)),
            _ => None,
        }
    }
}

/// Open descriptors of this process that belong to a relay: its listener and accepted sockets
/// (local port `relay_port`) and its sockets to the proxy (peer port `upstream_port`).
#[cfg(unix)]
fn relay_descriptors(relay_port: u16, upstream_port: u16) -> usize {
    let fds: Vec<i32> = std::fs::read_dir("/dev/fd")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().parse().ok())
        .collect();
    fds.into_iter()
        .filter(|fd| socket_port(*fd, false) == Some(relay_port) || socket_port(*fd, true) == Some(upstream_port))
        .count()
}

#[cfg(unix)]
#[test]
fn relay_uses_two_descriptors_per_connection() {
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let upstream_port = upstream.local_addr().unwrap().port();
    // The fake proxy keeps every connection open.
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for conn in upstream.incoming().flatten() {
            held.push(conn);
        }
    });
    let relay = Relay::start(
        Some(Upstream { host: "127.0.0.1".into(), port: upstream_port }),
        RelayMode::Open,
        RelayOptions::new(Duration::from_secs(1)),
    )
    .unwrap();
    let relay_port = relay.addr().port();
    let n = 5;
    let clients: Vec<TcpStream> = (0..n).map(|_| TcpStream::connect(("127.0.0.1", relay_port)).unwrap()).collect();
    wait_until("the live connections", || relay.live_count() == n);
    std::thread::sleep(Duration::from_millis(100));
    let fds = relay_descriptors(relay_port, upstream_port);
    drop(clients);
    assert_eq!(fds, 1 + 2 * n, "the listener plus two sockets per connection");
}

// ---- no direct path ----------------------------------------------------------------------

#[test]
fn relay_only_ever_connects_to_its_proxy() {
    let direct = CountingTarget::start();
    let relay = Relay::start(
        Some(Upstream { host: "127.0.0.1".into(), port: dead_port() }),
        RelayMode::Open,
        RelayOptions::new(Duration::from_secs(1)),
    )
    .unwrap();
    let client = relay.client_url(None);
    assert!(socks_connect(&client, "127.0.0.1", direct.port).is_err());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(direct.accepts(), 0);
    assert_eq!(relay.upstream_failures(), 1);

    let closed = Relay::start(None, RelayMode::Open, RelayOptions::new(Duration::from_secs(1))).unwrap();
    assert!(socks_connect(&closed.client_url(None), "127.0.0.1", direct.port).is_err());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(direct.accepts(), 0);
}

#[test]
fn http_clients_with_a_dead_proxy_fail_instead_of_going_direct() {
    // Every BeastQuest HTTP client (game release, library updates, checks) is built by client_builder.
    let direct = CountingTarget::start();
    let dead = Url::parse(&format!("socks5h://127.0.0.1:{}", dead_port())).unwrap();
    let client = check::client_builder(Some(&dead))
        .unwrap()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let target = format!("http://127.0.0.1:{}/", direct.port);
    assert!(client.get(&target).send().is_err());

    // The proxied probe, aimed straight at a reachable address, still only uses the proxy.
    let endpoint = Url::parse(&target).unwrap();
    let err = check::check_outbound(&dead, &endpoint, Family::V4, Duration::from_secs(5)).unwrap_err();
    assert!(matches!(err, ProbeError::NoConnection(_)), "{err:?}");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(direct.accepts(), 0);
}

#[test]
fn checks_send_no_identifying_headers() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    assert!(rig.gate.check_now().unwrap().is_safe());
    for (name, heads) in [("proxied", &w.exit4.heads), ("direct", &w.own4.heads)] {
        let heads = heads.lock().unwrap().clone();
        assert_eq!(heads.len(), 1, "{name}");
        for line in heads[0].lines().skip(1) {
            let Some((header, _)) = line.split_once(':') else { continue };
            let header = header.trim().to_ascii_lowercase();
            assert!(["host", "accept"].contains(&header.as_str()), "{name}: unexpected header {header:?} in {heads:?}");
        }
    }
}

#[test]
fn check_rejects_an_answer_that_is_not_an_ip_of_its_family() {
    let w = world("<html>blocked</html>");
    let url = Url::parse(&format!("http://{CHECK_HOST}/")).unwrap();
    let err = check::check_outbound(&w.socks.url(), &url, Family::V4, IO_TIMEOUT).unwrap_err();
    assert!(err.text().contains("did not answer with an IP address"), "{err:?}");
    w.exit4.set_ip("2001:db8::1");
    let err = check::check_outbound(&w.socks.url(), &url, Family::V4, IO_TIMEOUT).unwrap_err();
    assert!(err.text().contains("not an IPv4 address"), "{err:?}");
}

// ---- source scans: every network path and every URL hand-off ---------------------------------

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// `(path from the workspace root, text)` of every `.rs` file under `dirs`.
fn sources(dirs: &[&str]) -> Vec<(String, String)> {
    let root = workspace();
    let mut out = Vec::new();
    for dir in dirs {
        let mut stack = vec![root.join(dir)];
        while let Some(path) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&path) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    let rel = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                    if rel != "bot/src/privacy/gate_tests.rs" {
                        out.push((rel, std::fs::read_to_string(&path).unwrap()));
                    }
                }
            }
        }
    }
    out
}

/// BeastQuest's crates, and the Ruffle crates the app and headless build into themselves
/// (not Ruffle's own desktop or web players, tests or tools).
const SCANNED: &[&str] = &[
    "bot/src",
    "app/src",
    "egui_ui/src",
    "frontend/src",
    "headless/src",
    "cli/src",
    "host/src",
    "ruffle/core/src",
    "ruffle/frontend-utils/src",
    "ruffle/http-cache/src",
    "ruffle/render",
    "ruffle/video",
    "ruffle/swf/src",
    "ruffle/flv/src",
    "ruffle/wstr/src",
];

const NAVIGATOR: &str = "ruffle/frontend-utils/src/backends/navigator.rs";
const OPENH264: &str = "ruffle/video/external/src/decoder/openh264.rs";

/// Every HTTP client and outbound connection is made in one of these places:
///
/// - `bot/src/privacy/check.rs` (`client_builder`, which applies the proxy when there is one);
/// - `bot/src/privacy/relay.rs` (whose only target is the proxy);
/// - Ruffle's navigator, given its proxy by `privacy::launch_proxy`: its one web client takes
///   the proxy (or none at all when the proxy can't be used), and its game socket connects
///   directly only when no proxy was given;
/// - Ruffle's OpenH264 download, which never runs: the app loads OpenH264 only after
///   `openh264::ensure_library` has put the pinned file in place (checked by the URL scan).
fn network_offenders(files: &[(String, String)]) -> Vec<String> {
    let http = [
        concat!("Client", "::builder("),
        concat!("Client", "Builder::new("),
        concat!("reqwest::Client", "::new("),
        concat!("blocking::Client", "::new("),
        concat!("reqwest", "::get("),
        concat!("blocking", "::get("),
    ];
    let tcp = [concat!("TcpStream", "::connect"), concat!("Udp", "Socket::bind")];
    let mut offenders = Vec::new();
    let mut navigators = 0;
    for (rel, text) in files {
        for pattern in http {
            let allowed = match rel.as_str() {
                "bot/src/privacy/check.rs" => true,
                NAVIGATOR => pattern == concat!("Client", "Builder::new(") && navigator_web_client_ok(text),
                OPENH264 => pattern == concat!("blocking", "::get("),
                _ => false,
            };
            if text.contains(pattern) && !allowed {
                offenders.push(format!("{rel}: builds an HTTP client ({pattern})"));
            }
        }
        for pattern in tcp {
            let allowed = match rel.as_str() {
                "bot/src/privacy/relay.rs" => true,
                NAVIGATOR => pattern == concat!("TcpStream", "::connect") && navigator_socket_ok(text),
                _ => false,
            };
            if text.contains(pattern) && !allowed {
                offenders.push(format!("{rel}: opens a network connection ({pattern})"));
            }
        }
        let marker = concat!("ExternalNavigator", "Backend::new(");
        let code = shipped(text);
        let mut rest = code.as_str();
        while let Some(at) = rest.find(marker) {
            navigators += 1;
            let call = &rest[at + marker.len()..];
            let args = matching_paren(call);
            if !args.contains("privacy::launch_proxy(") {
                offenders.push(format!("{rel}: a navigator whose proxy doesn't come from privacy::launch_proxy"));
            }
            rest = &call[args.len()..];
        }
    }
    if navigators < 2 {
        offenders.push(format!("expected the app and headless navigators, found {navigators}"));
    }
    offenders
}

/// The arguments of every call to `name(` in the shipped part of `text` (not its definition),
/// each with where it stands in [`shipped`]'s text.
fn call_args(text: &str, name: &str) -> Vec<(usize, String)> {
    let text = shipped(text);
    let text = text.as_str();
    let marker = format!("{name}(");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(&marker) {
        let start = from + at;
        let args = matching_paren(&text[start + marker.len()..]);
        let defined = text[..start].ends_with("fn ");
        let longer = text[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !defined && !longer {
            out.push((start, args.to_string()));
        }
        from = start + marker.len();
    }
    out
}

/// The library updater's one direct client: made only in `ProxyNet::for_press`, right behind
/// `direct_now`, which reads the saved proxy and asks the gate, and which the client asks again
/// while it is used.
fn direct_press_ok(update: &str) -> bool {
    let guarded = "if direct_now() {
            return Self::build(crate::privacy::check::client_builder(None)?, Some(direct_now));
        }";
    fn_body(update, "for_press").contains(guarded)
        && fn_body(update, "direct_now").contains(
            "matches!(crate::privacy::saved_proxy(), crate::privacy::SavedProxy::Off) && crate::privacy::outside_proxy_allowed()",
        )
        && call_args(update, "client_builder").iter().filter(|(_, args)| args.trim() == "None").count() == 1
}

/// The code lines of the shipped part of `text` that hold `what` (comments left out).
fn code_lines(text: &str, what: &str) -> Vec<String> {
    let holds = |l: &&str| !l.trim_start().starts_with("//") && l.contains(what);
    shipped(text).lines().filter(holds).map(|l| l.trim().to_string()).collect()
}

/// The Discord alerts' one client (off until the owner pastes a webhook address): its route is
/// `gate_route`, asked for every message. That is the gate's relay, or direct only while no proxy
/// is saved and none is in use. The only other route in the shipped code always refuses
/// (`for_pictures`).
fn alerts_route_ok(files: &[(String, String)]) -> bool {
    let shipped_file = |rel: &str| files.iter().find(|(r, _)| r == rel).map(|(_, t)| shipped(t)).unwrap_or_default();
    let (send, alerts, home) =
        (shipped_file("bot/src/alerts/send.rs"), shipped_file("bot/src/alerts/mod.rs"), shipped_file("bot/src/alerts/home.rs"));
    let (gate_route, route_for) = (fn_body(&send, "gate_route"), fn_body(&send, "route_for"));
    call_args(&send, "client_builder").len() == 1
        && gate_route.contains("crate::privacy::gate_if_started().ok_or(")
        && gate_route.contains(
            "matches!(crate::privacy::saved_proxy(), crate::privacy::SavedProxy::Off) && crate::privacy::outside_proxy_allowed();",
        )
        && gate_route.contains("route_for(gate.phase(), no_proxy, gate.client_proxy())")
        && route_for.contains("Phase::Direct if no_proxy => Ok(None),")
        && send.matches("Ok(None)").count() == 1
        && fn_body(&alerts, "start").contains("Self::by(Box::new(gate_route))")
        && alerts.matches("by(Box::new(").count() == 1
        && alerts.matches("start_with(").count() == 2
        && fn_body(&alerts, "work").contains("match route() {")
        && call_args(&alerts, "discord.send").len() == 1
        && fn_body(&alerts, "work").contains("Ok(way) => {\n                let outcome = discord.send(&job.hook, way, ")
        && fn_body(&home, "open").contains("Self::open_with(Alerts::start(), ")
        && home.matches("Alerts::").count() == 2
        && fn_body(&home, "for_pictures").contains("let nowhere = || Err(")
        && fn_body(&home, "for_pictures").contains("Alerts::by(Box::new(nowhere))")
}

/// Who may use the direct route: only the Get scripts window, for a press. `for_press` is named
/// once, where that window sets its route; the route is taken only in `start`; and `start` is
/// called only where a source's button was pressed. The launch check keeps `from_saved`.
fn direct_press_callers(files: &[(String, String)]) -> Vec<String> {
    const WINDOW: &str = "egui_ui/src/tools/library_updates.rs";
    let mut offenders = Vec::new();
    for (rel, text) in files {
        if rel.starts_with("ruffle/") || rel.ends_with("/tests.rs") || rel.contains("/tests/") || rel.ends_with("/gate_tests.rs") {
            continue;
        }
        let named = code_lines(text, "for_press").len();
        let allowed = usize::from(rel == WINDOW || rel == "bot/src/script_library/update.rs");
        if named != allowed {
            offenders.push(format!("{rel}: names the direct download route {named} times, not {allowed}"));
        }
        if rel == WINDOW {
            let in_start = fn_body(text, "start");
            let pressed = "if let Some((repo, press)) = pressed {
            self.start(ui.ctx(), repo, press);
        }";
            let ok = fn_body(text, "new").contains("route: Arc::new(|| ProxyNet::for_press()")
                && code_lines(text, ".route").len() == 1
                && in_start.contains("self.route.clone()")
                && code_lines(text, ".start(").len() == 1
                && fn_body(text, "body").contains(pressed)
                && code_lines(text, "run_check(&").iter().all(|l| l.contains("ProxyNet::from_saved"));
            if !ok {
                offenders.push(format!("{rel}: the direct download route is used without a press"));
            }
        }
    }
    offenders
}

/// How the gate is used, beyond where clients are built:
///
/// - every HTTP client is built by `check::client_builder`, and each call outside `check.rs` is
///   given a proxy from the gate: `load_proxy()` (the gate's relay), the library updater's
///   `ProxyNet::new` (fed only by `gate_route`, the relay once a check passed) or, for a pressed
///   download only, `None` behind the check in [`direct_press_ok`], the OpenH264
///   download's `proxy` (fed only by the player's route: direct while the gate allows it, else
///   `checked_route`, checked by the URL scan), the Discord alerts' `route` (see
///   [`alerts_route_ok`]), or `None` on Android, which has no gate;
/// - the direct probe runs only in the gate's check;
/// - programs started from Rust are a fixed list of local tools (none fetches anything), so no
///   `curl` or `git` reaches around the proxy;
/// - Lua plugins run in `plugin_lua`, which has no `io`, no `package` and no `os.execute`.
fn gate_use_offenders(files: &[(String, String)]) -> Vec<String> {
    let mut offenders = direct_press_callers(files);
    let file = |rel: &str| files.iter().find(|(r, _)| r == rel).map(|(_, t)| t.as_str()).unwrap_or("");
    for (rel, text) in files {
        // Ruffle is covered by network_offenders; test-only files never ship.
        if rel.starts_with("ruffle/") || rel.ends_with("/tests.rs") || rel.contains("/tests/") {
            continue;
        }
        for (_, args) in call_args(text, "client_builder") {
            let args = args.trim();
            let ok = match rel.as_str() {
                "bot/src/privacy/check.rs" => true,
                "bot/src/privacy.rs" => args == "load_proxy().as_ref()",
                "bot/src/script_library/update.rs" => args == "Some(proxy)" || (args == "None" && direct_press_ok(text)),
                "bot/src/openh264.rs" => args == "proxy",
                "bot/src/alerts/send.rs" => args == "route.as_ref()" && alerts_route_ok(files),
                _ => false,
            };
            if !ok {
                offenders.push(format!("{rel}: an HTTP client given a proxy that isn't the gate's ({args})"));
            }
        }
        for (probe, homes) in [("check_direct", &["bot/src/privacy/check.rs", "bot/src/privacy/gate.rs"][..]), (
            "check_outbound",
            &["bot/src/privacy/check.rs", "bot/src/privacy/gate.rs", "bot/src/privacy.rs"][..],
        )] {
            if !call_args(text, probe).is_empty() && !homes.contains(&rel.as_str()) {
                offenders.push(format!("{rel}: runs the {probe} probe outside the gate"));
            }
        }
        for (_, args) in call_args(text, concat!("Command", "::new")) {
            let program = args.trim();
            let ok = match rel.as_str() {
                "bot/src/privacy.rs" => program == "opener",
                "app/src/mugetsu.rs" => ["explorer", "exe"].contains(&program),
                // The C# helper, run and compile step: only ever `/usr/bin/sandbox-exec` with
                // BeastQuest's own profile, which denies every network operation (TCP, UDP,
                // loopback and Unix sockets) and every other program; the launcher tests
                // prove a helper's connects fail. So it cannot reach around the proxy.
                "bot/src/control/launcher.rs" => program == "&self.config.sandbox_exec",
                "bot/src/control/helper_cache.rs" => program == "&step.sandbox_exec",
                // Linux box mode replaces itself only after both mandatory filters.
                "bot/src/control/helper_sandbox_linux.rs" => program == "&plan.program"
                    && fn_body(text, "enter").split_once("enforce(abi(), || files(&plan), filter::install, self_check)?")
                        .is_some_and(|(before, after)| !before.contains("Command::new(") && after.contains("Command::new(&plan.program)")),
                "bot/src/control/launcher_tests.rs" => program == "helper_sandbox::SANDBOX_EXEC",
                _ => false,
            };
            if !ok {
                offenders.push(format!("{rel}: starts a program ({program}) that could reach around the proxy"));
            }
        }
        for pattern in [concat!("Lua", "::new("), concat!("Lua", "::unsafe_new"), "StdLib::ALL", "StdLib::IO", "StdLib::PACKAGE"] {
            if shipped(text).contains(pattern) {
                offenders.push(format!("{rel}: a Lua state with more than plugin_lua gives ({pattern})"));
            }
        }
        if shipped(text).contains(concat!("Lua", "::new_with(")) && rel != "bot/src/plugins/mod.rs" {
            offenders.push(format!("{rel}: a Lua state built outside plugin_lua"));
        }
    }
    let update = file("bot/src/script_library/update.rs");
    if !(update.contains("open_route(&crate::privacy::saved_proxy(), gate_route, Self::new)")
        && fn_body(update, "open_route").contains("connect(&routed)")
        && fn_body(update, "gate_route").contains("crate::privacy::checked_route("))
    {
        offenders.push("bot/src/script_library/update.rs: library updates don't take their route from the gate".into());
    }
    let plugins = file("bot/src/plugins/mod.rs");
    let sandbox = fn_body(plugins, "plugin_lua");
    if !(sandbox.contains(concat!("Lua", "::new_with(")) && sandbox.contains("PLUGIN_OS_KEEP"))
        || plugins.matches(concat!("Lua", "::new_with(")).count() != 1
    {
        offenders.push("bot/src/plugins/mod.rs: plugins don't run in plugin_lua".into());
    }
    offenders
}

/// The C# script runner (skua-runner) runs community scripts with no network of its own: the
/// macOS sandbox denies it, and `NetworkGuard` points every web client at a dead proxy and ends
/// the process on any other connect. Its only peer is BeastQuest's control socket (a Unix
/// socket). This keeps every network API in its sources to those files, and no listener at all
/// in them (the app's one TCP listener is the relay's): no listener type, no `Bind` or `Listen`
/// on a socket, no web host.
fn runner_offenders(files: &[(String, String)]) -> Vec<String> {
    let apis = [
        "HttpClient",
        "WebClient",
        "WebRequest",
        "TcpClient",
        "UdpClient",
        "TcpListener",
        "HttpListener",
        "QuicListener",
        ".Bind(",
        ".Listen(",
        "UseKestrel",
        "WebApplication",
        "WebHost",
        "ClientWebSocket",
        "SocketsHttpHandler",
        "Dns.",
        "new Socket(",
        "Process.Start",
    ];
    let mut offenders = Vec::new();
    let mut guard_installed = false;
    for (rel, text) in files {
        for line in text.lines() {
            let code = line.trim_start();
            if code.starts_with("//") || code.starts_with('*') || code.starts_with("#pragma") {
                continue;
            }
            guard_installed |= rel.ends_with("/Cli/RunCommand.cs") && code.contains("NetworkGuard.Install(");
            for api in apis {
                if !code.contains(api) {
                    continue;
                }
                let ok = match rel.rsplit('/').next().unwrap_or_default() {
                    // The risk table names the APIs it looks for.
                    "Inspector.cs" => code.starts_with("(\"System."),
                    "NetworkGuard.cs" => code.contains(".DefaultProxy = proxy") || code.contains(".DefaultWebProxy = proxy") || code.contains("ReportWebRequest("),
                    "HostConnection.cs" => api == "new Socket(" && (code.contains("AddressFamily.Unix") || code.contains("SafeSocketHandle")),
                    "Sandbox.cs" => api == "Process.Start" && code.contains("Process.Start(psi)"),
                    _ => false,
                };
                if !ok {
                    offenders.push(format!("{rel}: {code}"));
                }
            }
        }
    }
    if !guard_installed {
        offenders.push("skua-runner: RunCommand no longer installs the NetworkGuard".into());
    }
    offenders
}

/// `(path, text)` of every C# source of the script runner, tests left out.
fn runner_sources() -> Vec<(String, String)> {
    let root = workspace();
    let mut out = Vec::new();
    let mut stack = vec![root.join("skua-runner/src")];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if !matches!(path.file_name().and_then(|n| n.to_str()), Some("bin" | "obj")) {
                    stack.push(path);
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("cs") {
                let rel = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                out.push((rel, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    out
}

/// The navigator's one web client gets the proxy, and no client exists when it can't.
fn navigator_web_client_ok(text: &str) -> bool {
    text.matches(concat!("Client", "Builder::new(")).count() == 1
        && text.contains("builder = builder.proxy(")
        && text.contains("let client = if proxy_failed {\n            None")
}

/// The game socket connects to the proxy, or directly only on the branch with no proxy.
fn navigator_socket_ok(text: &str) -> bool {
    let connects: Vec<usize> = text.match_indices(concat!("TcpStream", "::connect")).map(|(i, _)| i).collect();
    let to_proxy = concat!("TcpStream", "::connect((proxy_host, proxy_port))");
    let no_proxy = "let Some(proxy) = proxy else {";
    connects.len() == 2
        && connects.iter().all(|&at| {
            text[at..].starts_with(to_proxy)
                || text[..at].rfind(no_proxy).is_some_and(|guard| at - guard < no_proxy.len() + 40)
        })
}

/// The text of a call's arguments, up to its closing parenthesis.
fn matching_paren(after_open: &str) -> &str {
    let mut depth = 1usize;
    for (i, c) in after_open.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return &after_open[..i];
                }
            }
            _ => {}
        }
    }
    after_open
}

/// The text of `fn name` up to the end of its body (the first line that closes a block at the
/// signature's indent), or "".
fn fn_body<'a>(text: &'a str, name: &str) -> &'a str {
    let Some(start) = text.find(&format!("fn {name}(")).or_else(|| text.find(&format!("fn {name}<"))) else {
        return "";
    };
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let indent = &text[line_start..start];
    let indent = &indent[..indent.len() - indent.trim_start().len()];
    let close = format!("\n{indent}}}");
    let rest = &text[start..];
    &rest[..rest.find(&close).unwrap_or(rest.len())]
}

/// Every place a URL is handed to the system browser goes through `util::open_url`, which asks
/// `privacy::outside_proxy_allowed()` first:
///
/// - `webbrowser::` appears only in `app/src/util.rs`, after the gate check;
/// - egui's link requests (About, Help, hyperlinks, `ctx.open_url`) are taken out of the frame
///   output in the app's controller before egui-winit sees them, and in headless before eframe
///   does;
/// - the OpenH264 download takes its route from the gate (direct only while the gate allows
///   it, otherwise `checked_route`), `ensure_library` is called only from the player, and the
///   player loads OpenH264 only after `ensure_library` put the pinned file in place;
/// - headless shows the block with Retry.
fn url_offenders(files: &[(String, String)]) -> Vec<String> {
    let gate_check = "privacy::outside_proxy_allowed()";
    let mut offenders = Vec::new();
    let file = |rel: &str| files.iter().find(|(r, _)| r == rel).map(|(_, t)| t.as_str()).unwrap_or("");
    for (rel, text) in files {
        if text.contains("webbrowser::") && rel != "app/src/util.rs" {
            offenders.push(format!("{rel}: hands a URL to the browser outside util::open_url"));
        }
        if text.contains(".handle_platform_output(") && rel != "app/src/gui/controller.rs" {
            offenders.push(format!("{rel}: egui output reaches the system without the link hold"));
        }
        if text.contains("OpenH264Codec::load(") && rel != "app/src/player.rs" {
            offenders.push(format!("{rel}: loads OpenH264 (a direct download) without the gate"));
        }
    }
    let open_url = fn_body(file("app/src/util.rs"), "open_url");
    match (open_url.find(gate_check), open_url.find("webbrowser::open")) {
        (Some(check), Some(open)) if check < open => {}
        _ => offenders.push("app/src/util.rs: open_url doesn't ask the gate before opening".into()),
    }
    let controller = file("app/src/gui/controller.rs");
    let hold = controller.find("egui::OutputCommand::OpenUrl(open) =>");
    let through = controller.find("crate::util::open_url(&url)");
    let handed = controller.find(".handle_platform_output(");
    if !matches!((hold, through, handed), (Some(h), Some(t), Some(o)) if h < t && t < o) {
        offenders.push("app/src/gui/controller.rs: egui link requests are not held before egui-winit".into());
    }
    let player = file("app/src/player.rs");
    let direct_only_if = player.find(&format!("if grimlite_bot::{gate_check} {{\n                        Ok(None)"));
    let checked = player.find("grimlite_bot::privacy::checked_route(");
    let fetch = player.find("grimlite_bot::openh264::ensure_library(&video_dir, route)");
    let load_after = player.find(".and_then(|_| OpenH264Codec::load(&video_dir))");
    if !matches!((direct_only_if, checked, fetch, load_after), (Some(d), Some(c), Some(f), Some(l)) if d < c && c < f && f < l)
        || player.matches("OpenH264Codec::load(").count() != 1
    {
        offenders.push("app/src/player.rs: OpenH264 can download outside the proxy".into());
    }
    for (rel, text) in files {
        let fetches = shipped(text).contains("ensure_library(");
        if fetches && rel != "app/src/player.rs" && rel != "bot/src/openh264.rs" {
            offenders.push(format!("{rel}: fetches OpenH264 without the player's gated route"));
        }
    }
    let headless = file("headless/src/main.rs");
    let hold_links = fn_body(headless, "hold_links");
    if !(hold_links.contains("egui::OutputCommand::OpenUrl(open) =>") && hold_links.contains(gate_check))
        || !headless.contains("self.hold_links(&ctx);")
    {
        offenders.push("headless/src/main.rs: links reach the browser without the gate".into());
    }
    let bar = fn_body(headless, "privacy_bar");
    if !(bar.contains("gate.request_check()") && bar.contains("take_reload_request()") && headless.contains("self.privacy_bar(ui);")) {
        offenders.push("headless/src/main.rs: no blocked bar with Retry".into());
    }
    offenders
}

#[test]
fn no_network_path_bypasses_the_gate() {
    let files = sources(SCANNED);
    assert!(files.iter().any(|(r, _)| r == NAVIGATOR), "the Ruffle navigator was not scanned");
    let mut offenders = network_offenders(&files);
    offenders.extend(gate_use_offenders(&files));
    assert!(offenders.is_empty(), "network paths outside the gate:\n{}", offenders.join("\n"));
}

#[test]
fn the_script_runner_has_no_network_of_its_own() {
    let files = runner_sources();
    assert!(files.len() > 10, "the script runner sources were not found ({} files)", files.len());
    let offenders = runner_offenders(&files);
    assert!(offenders.is_empty(), "network use in the script runner:\n{}", offenders.join("\n"));
}

#[test]
fn every_url_handed_to_the_system_goes_through_the_gate() {
    let offenders = url_offenders(&sources(SCANNED));
    assert!(offenders.is_empty(), "URLs that can leave outside the proxy:\n{}", offenders.join("\n"));
}

/// The two scans above can fail: each rule, broken on purpose in a copy of the real sources,
/// is reported.
#[test]
fn the_source_scans_catch_what_they_name() {
    let real = sources(SCANNED);
    let broken = |rel: &str, from: &str, to: &str| -> Vec<(String, String)> {
        let mut files = real.clone();
        let file = files.iter_mut().find(|(r, _)| r == rel).unwrap_or_else(|| panic!("{rel} not scanned"));
        assert!(file.1.contains(from), "{rel} no longer contains {from:?}");
        file.1 = file.1.replacen(from, to, 1);
        files
    };
    let added = |rel: &str, text: &str| -> Vec<(String, String)> {
        let mut files = real.clone();
        files.push((rel.into(), text.into()));
        files
    };
    let net_cases = [
        ("Ruffle navigator without the proxy", broken(NAVIGATOR, "builder = builder.proxy(", "let _ = (")),
        (
            "Ruffle navigator with a client when the proxy failed",
            broken(NAVIGATOR, "let client = if proxy_failed {\n            None", "let client = if false {\n            None"),
        ),
        (
            "Ruffle socket direct with a proxy set",
            broken(NAVIGATOR, "let Some(proxy) = proxy else {", "let Some(proxy) = proxy.clone().or(None) else {"),
        ),
        ("an HTTP client in Ruffle core", added("ruffle/core/src/x.rs", "let c = reqwest::blocking::get(u);")),
        ("a socket in the app", added("app/src/x.rs", "TcpStream::connect(addr)")),
        ("a navigator with a raw proxy", added("app/src/y.rs", "ExternalNavigatorBackend::new(a, b, opt.proxy.clone())")),
        (
            "a navigator with a raw proxy above a test module",
            added("app/src/w.rs", "fn f() { ExternalNavigatorBackend::new(a, opt.proxy) }\n#[cfg(test)]\nmod tests {}\n"),
        ),
    ];
    for (name, files) in net_cases {
        assert!(!network_offenders(&files).is_empty(), "the network scan missed: {name}");
    }
    let use_cases = [
        (
            "library updates through the raw saved proxy",
            broken("bot/src/script_library/update.rs", "open_route(&crate::privacy::saved_proxy(), gate_route, Self::new)", "open_route(&crate::privacy::saved_proxy(), |u| Ok(u.clone()), Self::new)"),
        ),
        (
            "a direct script download without asking the gate",
            broken("bot/src/script_library/update.rs", "SavedProxy::Off) && crate::privacy::outside_proxy_allowed()", "SavedProxy::Off)"),
        ),
        (
            "a direct script download that never looks at the saved proxy again",
            broken("bot/src/script_library/update.rs", "client_builder(None)?, Some(direct_now))", "client_builder(None)?, None)"),
        ),
        (
            "the launch check on the direct route",
            broken("egui_ui/src/tools/library_updates.rs", "run_check(&root, ProxyNet::from_saved)", "run_check(&root, ProxyNet::for_press)"),
        ),
        (
            "a background direct download",
            added("app/src/x.rs", "fn tick() { let net = update::ProxyNet::for_press(); }"),
        ),
        (
            "the window's download started without a press",
            broken("egui_ui/src/tools/library_updates.rs", "        if let Some((repo, press)) = pressed {", "        self.start(ui.ctx(), String::new(), Press::Download);\n        if let Some((repo, press)) = pressed {"),
        ),
        (
            "an HTTP client on the raw saved proxy",
            added("bot/src/control/x.rs", "let c = crate::privacy::check::client_builder(Some(&saved))?;"),
        ),
        ("an update check's HTTP client", added("bot/src/updater.rs", "let builder = crate::privacy::check::client_builder(None);")),
        ("an updater that unpacks with ditto", added("bot/src/updater.rs", "let out = std::process::Command::new(\"ditto\").arg(zip).output();")),
        ("the direct probe outside the gate", added("bot/src/script_library/y.rs", "let ip = check::check_direct(&url, Family::V4, t);")),
        ("curl started from the control server", added("bot/src/control/z.rs", "let out = std::process::Command::new(\"curl\").arg(url).output();")),
        ("git started from the library", added("bot/src/script_library/w.rs", "Command::new(\"git\").args([\"clone\", url]).status()")),
        ("a plugin with the full Lua library", broken("bot/src/plugins/mod.rs", "StdLib::MATH | StdLib::OS", "StdLib::MATH | StdLib::OS | StdLib::IO")),
        ("a plain Lua state for plugins", broken("bot/src/plugins/mod.rs", "let probe = plugin_lua()?;", "let probe = Lua::new();")),
        ("alerts on a second client", broken("bot/src/alerts/send.rs", "        self.client = Some((route, client.clone()));", "        let _ = crate::privacy::check::client_builder(None);\n        self.client = Some((route, client.clone()));")),
        ("alerts sent with no route asked", broken("bot/src/alerts/send.rs", "client_builder(route.as_ref())", "client_builder(None)")),
        ("alerts sent directly without looking at the saved proxy", broken("bot/src/alerts/send.rs", "matches!(crate::privacy::saved_proxy(), crate::privacy::SavedProxy::Off) && ", "")),
        ("alerts sent directly without asking the gate", broken("bot/src/alerts/send.rs", "SavedProxy::Off) && crate::privacy::outside_proxy_allowed()", "SavedProxy::Off)")),
        ("alerts sent directly whatever proxy is saved", broken("bot/src/alerts/send.rs", "Phase::Direct if no_proxy => Ok(None)", "Phase::Direct => Ok(None)")),
        ("alerts sent directly while the proxy is down", broken("bot/src/alerts/send.rs", "Phase::Blocked => Err(\"the proxy is down or did not pass its check\".into())", "Phase::Blocked => Ok(None)")),
        ("alerts that ignore the gate's phase", broken("bot/src/alerts/send.rs", "route_for(gate.phase(), ", "route_for(crate::privacy::Phase::Direct, ")),
        ("alerts on a route of their own", broken("bot/src/alerts/mod.rs", "Self::by(Box::new(gate_route))", "Self::by(Box::new(|| Ok(None)))")),
        ("alerts sent directly past the route they were given", broken("bot/src/alerts/mod.rs", "discord.send(&job.hook, way, ", "discord.send(&job.hook, None, ")),
        ("alerts that drop the route on the way", broken("bot/src/alerts/mod.rs", "Ok(way) => {\n", "Ok(way) => {\n                let way = way.and(None);\n")),
        ("alerts that keep an old route", broken("bot/src/alerts/mod.rs", "match route() {", "match first.clone() {")),
        ("the app's alerts on another route", broken("bot/src/alerts/home.rs", "Self::open_with(Alerts::start(), ", "Self::open_with(Alerts::by(Box::new(|| Ok(None))), ")),
        ("a picture's alerts with a real route", broken("bot/src/alerts/home.rs", "let nowhere = || Err(\"this is a picture\".to_string());", "let nowhere = || Ok(None);")),
        ("the OpenH264 client on the raw saved proxy", broken("bot/src/openh264.rs", "client_builder(proxy)", "client_builder(Some(&saved))")),
    ];
    for (name, files) in use_cases {
        assert!(!gate_use_offenders(&files).is_empty(), "the gate-use scan missed: {name}");
    }
    let runner = runner_sources();
    let runner_broken = |rel_end: &str, from: &str, to: &str| -> Vec<(String, String)> {
        let mut files = runner.clone();
        let file = files.iter_mut().find(|(r, _)| r.ends_with(rel_end)).unwrap_or_else(|| panic!("{rel_end} not scanned"));
        assert!(file.1.contains(from), "{rel_end} no longer contains {from:?}");
        file.1 = file.1.replacen(from, to, 1);
        files
    };
    let mut runner_added = runner.clone();
    runner_added.push(("skua-runner/src/SkuaRunner/Runtime/Fetch.cs".into(), "var s = await new HttpClient().GetStringAsync(u);".into()));
    let runner_cases = [
        ("an HttpClient in the runner", runner_added),
        ("a TCP socket in the host connection", runner_broken("HostConnection.cs", "new Socket(AddressFamily.Unix,", "new Socket(AddressFamily.InterNetwork,")),
        ("the network guard not installed", runner_broken("Cli/RunCommand.cs", "NetworkGuard.Install(", "NetworkGuard.Skip(")),
        (
            "the control socket listening in the runner",
            runner_broken("HostConnection.cs", "socket.ConnectAsync(", "socket.Bind(ep); socket.Listen(1); socket.ConnectAsync("),
        ),
        ("an HTTP listener in the runner", {
            let mut files = runner.clone();
            files.push(("skua-runner/src/SkuaRunner/Runtime/Serve.cs".into(), "var l = new HttpListener(); l.Start();".into()));
            files
        }),
    ];
    for (name, files) in runner_cases {
        assert!(!runner_offenders(&files).is_empty(), "the runner scan missed: {name}");
    }
    let url_cases = [
        (
            "open_url without the gate",
            broken("app/src/util.rs", "if !grimlite_bot::privacy::outside_proxy_allowed() {", "if false {"),
        ),
        ("a browser open in the video path", added("app/src/backends/z.rs", "let _ = webbrowser::open(url.as_str());")),
        (
            "egui links not held",
            broken("app/src/gui/controller.rs", "egui::OutputCommand::OpenUrl(open) =>", "egui::OutputCommand::CopyText(open) =>"),
        ),
        (
            "OpenH264 fetched through the raw proxy",
            broken("app/src/player.rs", "grimlite_bot::privacy::checked_route(std::time::Duration::from_secs(15)).map(Some)", "Ok(grimlite_bot::privacy::load_proxy())"),
        ),
        (
            "OpenH264 always direct",
            broken("app/src/player.rs", "if grimlite_bot::privacy::outside_proxy_allowed() {", "if true {"),
        ),
        (
            "OpenH264 loaded without the pinned fetch",
            broken("app/src/player.rs", ".and_then(|_| OpenH264Codec::load(&video_dir))", ";\n let _ = OpenH264Codec::load(&video_dir)"),
        ),
        ("OpenH264 fetched elsewhere", added("app/src/v.rs", "let _ = grimlite_bot::openh264::ensure_library(&dir, || Ok(None));")),
        ("headless links not held", broken("headless/src/main.rs", "self.hold_links(&ctx);", "")),
        ("headless without Retry", broken("headless/src/main.rs", "gate.request_check()", "gate.status()")),
    ];
    for (name, files) in url_cases {
        assert!(!url_offenders(&files).is_empty(), "the URL scan missed: {name}");
    }
}

// ---- decisions and files -----------------------------------------------------------------

#[test]
fn home_file_parsing_is_strict_and_takes_blocks() {
    assert_eq!(check::parse_home_addresses("").unwrap(), Vec::<HomePrefix>::new());
    let parsed =
        check::parse_home_addresses("# written by route.ts\n203.0.113.7\n\n203.0.113.7\n2001:db8:1:200::/56\n").unwrap();
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].to_string(), HOME);
    assert_eq!(parsed[1].to_string(), "2001:db8:1:200::/56");
    assert!(check::parse_home_addresses("203.0.113.7\nnot-an-ip\n").is_err());
    assert!(check::parse_home_addresses("203.0.113.0/33\n").is_err());
    // A bare IPv6 address stands for its /56.
    let bare = HomePrefix::parse("2001:db8:1:2::5").unwrap();
    assert!(bare.contains(&ip("2001:db8:1:ff::1")));
    assert!(!bare.contains(&ip("2001:db8:1:100::1")));
    assert!(!bare.contains(&ip(HOME)));

    let dir = TempDir::new();
    let path = dir.0.join("sub").join("home-ip.txt");
    assert_eq!(settings::read_home(&path).unwrap(), Vec::<HomePrefix>::new());
    settings::save_home(&path, HomePrefix::single(ip(HOME))).unwrap();
    assert_eq!(settings::read_home(&path).unwrap(), vec![HomePrefix::single(ip(HOME))]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn a_damaged_home_file_blocks() {
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    std::fs::write(rig.dir.0.join("home-ip.txt"), "garbage\n").unwrap();
    let verdict = rig.gate.check_now().unwrap();
    assert!(reason_of(&verdict).contains("can't be used"), "{verdict:?}");
    match verdict {
        Verdict::Blocked { outbound, .. } => assert_eq!(outbound, vec![ip(ELSEWHERE)]),
        Verdict::Safe { .. } => unreachable!(),
    }
}

#[test]
fn require_proxy_defaults_on_once_a_proxy_was_configured() {
    let fresh = PrivacySettings::default();
    assert!(!fresh.proxy_required());
    let configured = PrivacySettings {
        proxy_ever_configured: true,
        ..PrivacySettings::default()
    };
    assert!(configured.proxy_required());
    let opted_out = PrivacySettings {
        require_proxy: Some(false),
        ..configured.clone()
    };
    assert!(!opted_out.proxy_required());

    let dir = TempDir::new();
    let path = dir.0.join("privacy.json");
    assert_eq!(settings::load_settings(&path), PrivacySettings::default());
    settings::save_settings(&path, &configured).unwrap();
    assert_eq!(settings::load_settings(&path), configured);
    // A settings file from before the IPv6 and direct services reads with their defaults.
    std::fs::write(
        &path,
        r#"{"version":1,"proxy_ever_configured":true,"check_url":"https://api.ipify.org","recheck_secs":3600}"#,
    )
    .unwrap();
    let old = settings::load_settings(&path);
    assert_eq!(old.direct_url, check::DEFAULT_DIRECT_URL);
    assert_eq!(old.check_url_v6, check::DEFAULT_CHECK_URL_V6);
    assert_eq!(old.recheck_interval(), Duration::from_secs(settings::MAX_RECHECK_SECS));
    const { assert!(settings::MAX_RECHECK_SECS <= 120) };
    // A damaged settings file never turns the requirement off.
    std::fs::write(&path, "{ not json").unwrap();
    assert!(settings::load_settings(&path).proxy_required());
    // A bad check address is refused.
    let bad = PrivacySettings {
        direct_url: "ftp://example.invalid".into(),
        ..PrivacySettings::default()
    };
    assert!(settings::save_settings(&path, &bad).is_err());
}

#[test]
fn a_broken_proxy_setting_blocks_everything() {
    let dir = TempDir::new();
    let gate = Gate::new(GateConfig::new(
        None,
        Some("Use socks5h:// (got http://).".into()),
        false,
        GatePaths {
            settings: dir.0.join("privacy.json"),
            home: dir.0.join("home-ip.txt"),
        },
    ));
    let status = gate.status();
    assert_eq!(status.phase, Phase::Blocked);
    assert!(status.needs_restart);
    assert!(status.reason.unwrap().contains("can't be used"));
    assert!(gate.client_proxy().is_some(), "a broken setting never means direct");
    assert!(gate.check_now().is_none());
}

#[test]
fn client_url_keeps_the_proxy_login_but_points_at_the_relay() {
    let relay = Relay::start(None, RelayMode::Closed, RelayOptions::new(Duration::from_secs(1))).unwrap();
    let proxy = Url::parse("socks5h://user:p%40ss@10.64.0.1:1080").unwrap();
    let url = relay.client_url(Some(&proxy));
    assert_eq!(url.scheme(), "socks5h");
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    assert_eq!(url.port(), Some(relay.addr().port()));
    assert_eq!(url.username(), "user");
    assert_eq!(url.password(), Some("p%40ss"));
    assert_eq!(
        Upstream::from_url(&proxy),
        Some(Upstream {
            host: "10.64.0.1".into(),
            port: 1080
        })
    );
    assert_eq!(Upstream::from_url(&Url::parse("socks5h://[::1]:9050").unwrap()).unwrap().host, "::1");
}

#[test]
fn check_urls_must_be_http_and_never_a_game_host() {
    assert!(check::parse_check_url("https://api.ipify.org").is_ok());
    assert!(check::parse_check_url("http://ip-check.invalid/").is_ok());
    assert!(check::parse_check_url("socks5h://x:1").is_err());
    assert!(check::parse_check_url("nope").is_err());
    assert!(check::parse_check_url("https://game.aq.com/ip").is_err());
    assert!(check::parse_check_url("https://aq.com/").is_err());
    assert!(check::parse_check_url("https://notaq.com/").is_ok());
}

#[test]
fn interface_addresses_lists_this_macs_loopback() {
    let addrs = check::interface_addresses();
    assert!(addrs.contains(&ip("127.0.0.1")), "{addrs:?}");
    let mut sorted = addrs.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(addrs, sorted, "sorted and without repeats, so a change compares cleanly");
}

// ---- the relay serves only BeastQuest; logins nobody watches need a route of this Mac user ----

use super::gate::{GateStatus, ListenerLookup, RouteTrust};
use super::listener_owner::{self, ListenerOwner};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};

/// Turns this test binary into the second process of the tests below (see `helper_process`).
const HELPER_ENV: &str = "BEASTQUEST_GATE_TEST_HELPER";
const HELPER_TEST: &str = "privacy::gate_tests::helper_process";

/// Starts this test binary again, as another process, running `helper_process` in `role`.
fn spawn_helper(role: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([HELPER_TEST, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env(HELPER_ENV, role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// The second process of the tests below. Run on its own (no role set) it does nothing.
///
/// - `connect:<port>`: connects to 127.0.0.1:<port>, sends a request, and says whether the other
///   end closed the connection on it.
/// - `listen`: listens on a loopback port, says which, and keeps listening until its input
///   closes.
#[test]
#[ignore = "the helper process the relay and listener tests start; it does nothing on its own"]
fn helper_process() {
    let Ok(role) = std::env::var(HELPER_ENV) else { return };
    if let Some(port) = role.strip_prefix("connect:") {
        let mut stream = TcpStream::connect(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
        let wrote = stream.write(b"GET / HTTP/1.1\r\nHost: game.invalid\r\n\r\n").unwrap_or(0);
        println!("HELPER wrote={wrote} closed={}", is_closed(&mut stream));
    } else if role == "listen" {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        println!("HELPER port={}", listener.local_addr().unwrap().port());
        let mut rest = Vec::new();
        let _ = io::stdin().read_to_end(&mut rest);
        drop(listener);
    }
}

/// The helper's `HELPER ...` line, read from its output as it comes.
fn helper_says(child: &mut Child) -> String {
    use std::io::BufRead;
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while out.read_line(&mut line).unwrap() > 0 {
        // The test harness may print on the same line first.
        if let Some(at) = line.find("HELPER ") {
            let said = line[at + "HELPER ".len()..].trim_end().to_string();
            // Keep reading the rest in the background, so the helper never blocks on a full pipe.
            std::thread::spawn(move || io::copy(&mut out, &mut io::sink()));
            return said;
        }
        line.clear();
    }
    panic!("the helper process said nothing");
}

/// A stand-in proxy that only counts: connections it was given and bytes it received.
struct RecordingUpstream {
    port: u16,
    accepts: Arc<AtomicUsize>,
    bytes: Arc<AtomicUsize>,
}

impl RecordingUpstream {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (accepts, bytes) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (count, received) = (accepts.clone(), bytes.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else { continue };
                count.fetch_add(1, Ordering::SeqCst);
                let received = received.clone();
                std::thread::spawn(move || {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = conn.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        received.fetch_add(n, Ordering::SeqCst);
                    }
                });
            }
        });
        Self { port, accepts, bytes }
    }

    fn upstream(&self) -> Upstream {
        Upstream { host: "127.0.0.1".into(), port: self.port }
    }

    fn accepts(&self) -> usize {
        self.accepts.load(Ordering::SeqCst)
    }

    fn bytes(&self) -> usize {
        self.bytes.load(Ordering::SeqCst)
    }
}

#[test]
fn the_relay_drops_another_programs_connection_before_anything_goes_upstream() {
    let proxy = RecordingUpstream::start();
    let relay = Relay::start(Some(proxy.upstream()), RelayMode::Open, RelayOptions::new(IO_TIMEOUT)).unwrap();
    let port = relay.addr().port();

    // Another process on this Mac connects to the relay's port and sends a request.
    let mut helper = spawn_helper(&format!("connect:{port}"));
    let said = helper_says(&mut helper);
    assert!(helper.wait().unwrap().success(), "the helper process failed: {said}");
    assert!(said.ends_with("closed=true"), "the relay must close the other program's connection: {said}");
    wait_until("the other program's connection to be dropped", || relay.foreign_dropped() == 1);
    assert_eq!(proxy.accepts(), 0, "nothing may connect to the proxy for another program");
    assert_eq!(proxy.bytes(), 0, "no byte of another program may reach the proxy");
    assert_eq!(relay.live_count(), 0);

    // BeastQuest's own connection, to the same relay, goes through.
    let mut ours = TcpStream::connect(("127.0.0.1", port)).unwrap();
    ours.write_all(b"ours").unwrap();
    wait_until("this process's bytes at the proxy", || proxy.bytes() == 4);
    assert_eq!(proxy.accepts(), 1);
    assert_eq!(relay.foreign_dropped(), 1);
}

#[test]
fn the_peer_check_matches_only_this_processs_own_end() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let relay_addr = listener.local_addr().unwrap();
    let client = TcpStream::connect(relay_addr).unwrap();
    let (_server, peer) = listener.accept().unwrap();
    assert_eq!(peer, client.local_addr().unwrap());
    assert_eq!(listener_owner::peer_is_this_process(peer, relay_addr), Ok(true));
    // A client end connected elsewhere is not a match.
    let elsewhere = SocketAddr::from(([127, 0, 0, 1], dead_port()));
    assert_eq!(listener_owner::peer_is_this_process(peer, elsewhere), Ok(false));
    // Written as IPv6, the IPv4 addresses are the same addresses.
    let mapped = |a: SocketAddr| match a {
        SocketAddr::V4(v4) => SocketAddr::new(v4.ip().to_ipv6_mapped().into(), v4.port()),
        v6 => v6,
    };
    assert_eq!(listener_owner::peer_is_this_process(mapped(peer), mapped(relay_addr)), Ok(true));
    // Once this process closes its end, nothing of it matches any more.
    drop(client);
    assert_eq!(listener_owner::peer_is_this_process(peer, relay_addr), Ok(false));
}

#[test]
fn a_listener_of_this_user_in_another_process_is_same_user() {
    let mut helper = spawn_helper("listen");
    let said = helper_says(&mut helper);
    let port: u16 = said.strip_prefix("port=").and_then(|p| p.parse().ok()).unwrap_or_else(|| panic!("{said}"));
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    assert_eq!(listener_owner::listener_owner(addr), ListenerOwner::SameUser);

    drop(helper.stdin.take());
    assert!(helper.wait().unwrap().success());
    wait_until("the helper's listener to go", || listener_owner::listener_owner(addr) == ListenerOwner::NoListener);
}

#[test]
fn a_connected_socket_or_a_closed_listener_is_no_listener() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    assert_eq!(listener_owner::listener_owner(addr), ListenerOwner::SameUser);
    // The kernel's table holds the client end too, but it is not listening.
    let client = TcpStream::connect(addr).unwrap();
    let client_end = client.local_addr().unwrap();
    assert_eq!(listener_owner::listener_owner(client_end), ListenerOwner::NoListener);
    // Another address on the listener's port is another listener (none).
    assert_eq!(listener_owner::listener_owner(SocketAddr::from(([127, 0, 0, 2], addr.port()))), ListenerOwner::NoListener);
    drop(listener);
    assert_eq!(listener_owner::listener_owner(addr), ListenerOwner::NoListener);
    if let Ok(v6) = TcpListener::bind("[::1]:0") {
        assert_eq!(listener_owner::listener_owner(v6.local_addr().unwrap()), ListenerOwner::SameUser);
    }
}

/// Every listener of another user this machine has now (root's daemons on most Macs) is
/// reported as another user's, never as this user's.
#[test]
fn other_users_listeners_on_this_machine_are_never_same_user() {
    let me = listener_owner::effective_uid();
    let ours = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = ours.local_addr().unwrap().port();
    let table = listener_owner::tcp_table().expect("the kernel's connection table reads");
    let mine: Vec<_> = table.iter().filter(|e| e.listening && e.port == port).collect();
    assert_eq!(mine.len(), 1, "{mine:?}");
    assert_eq!((mine[0].v4, mine[0].uid), (Some(std::net::Ipv4Addr::LOCALHOST), me));
    let mut checked = 0;
    for entry in table.iter().filter(|e| e.listening && e.uid != me) {
        let ip: IpAddr = match (entry.v4, entry.v6) {
            (Some(v4), _) if v4.is_unspecified() => std::net::Ipv4Addr::LOCALHOST.into(),
            (Some(v4), _) => v4.into(),
            (None, Some(v6)) if v6.is_unspecified() => std::net::Ipv6Addr::LOCALHOST.into(),
            (None, Some(v6)) => v6.into(),
            (None, None) => continue,
        };
        let owner = listener_owner::listener_owner(SocketAddr::new(ip, entry.port));
        assert!(matches!(owner, ListenerOwner::OtherUser(_)), "{ip}:{} of user {} gave {owner:?}", entry.port, entry.uid);
        checked += 1;
    }
    eprintln!("checked {checked} listener(s) of other users");
}

// ---- logins nobody watches ---------------------------------------------------------------

/// A lookup that says whatever the test sets, and counts its calls.
fn fake_lookup(owner: ListenerOwner) -> (ListenerLookup, Arc<Mutex<ListenerOwner>>, Arc<AtomicUsize>) {
    let said = Arc::new(Mutex::new(owner));
    let calls = Arc::new(AtomicUsize::new(0));
    let (s, c) = (said.clone(), calls.clone());
    let lookup: ListenerLookup = Arc::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        s.lock().unwrap().clone()
    });
    (lookup, said, calls)
}

fn status_of(phase: Phase, reason: Option<&str>) -> GateStatus {
    GateStatus {
        phase,
        proxy: None,
        required: true,
        outbound: Vec::new(),
        own: Vec::new(),
        homes: Vec::new(),
        checked_at: None,
        reason: reason.map(str::to_string),
        kind: None,
        next_retry: None,
        ever_safe: false,
        needs_restart: false,
    }
}

#[test]
fn route_trust_needs_a_safe_gate_and_a_proxy_of_this_user_or_with_a_login() {
    use super::gate::route_trust;
    let safe = status_of(Phase::Safe, None);
    let local = Url::parse("socks5h://127.0.0.1:25345").unwrap();
    let (same, _, _) = fake_lookup(ListenerOwner::SameUser);
    let (foreign, _, _) = fake_lookup(ListenerOwner::OtherUser(0));
    let (nobody, _, _) = fake_lookup(ListenerOwner::NoListener);
    let (unknown, _, _) = fake_lookup(ListenerOwner::Unknown("the table could not be read".into()));

    assert_eq!(route_trust(&status_of(Phase::Direct, None), None, &foreign), Ok(RouteTrust::NoRoute));
    assert_eq!(route_trust(&safe, Some(&local), &same), Ok(RouteTrust::SameUser));

    let refused = route_trust(&safe, Some(&local), &foreign).unwrap_err();
    assert!(refused.contains("127.0.0.1:25345") && refused.contains("another user") && refused.contains("user id 0"), "{refused}");
    let refused = route_trust(&safe, Some(&local), &nobody).unwrap_err();
    assert!(refused.contains("no program of yours listens"), "{refused}");
    let refused = route_trust(&safe, Some(&local), &unknown).unwrap_err();
    assert!(refused.contains("could not find out who runs") && refused.contains("could not be read"), "{refused}");
    // A proxy elsewhere has no listener on this Mac.
    let remote = Url::parse("socks5h://10.64.0.1:1080").unwrap();
    assert!(route_trust(&safe, Some(&remote), &nobody).is_err());

    // Only a passing check counts.
    let checking = route_trust(&status_of(Phase::Checking, None), Some(&local), &same).unwrap_err();
    assert!(checking.contains("has not finished"), "{checking}");
    let blocked = route_trust(&status_of(Phase::Blocked, Some("The proxy shows your home address.")), Some(&local), &same).unwrap_err();
    assert!(blocked.contains("home address"), "{blocked}");

    // A username and password make a proxy elsewhere trusted; on this Mac the listener still counts.
    let with_login = Url::parse("socks5h://user:secret@10.64.0.1:25345").unwrap();
    assert_eq!(route_trust(&safe, Some(&with_login), &foreign), Ok(RouteTrust::ProxyLogin));
    let user_only = Url::parse("socks5h://user@127.0.0.1:25345").unwrap();
    assert!(route_trust(&safe, Some(&user_only), &foreign).is_err(), "a username alone is no login");
    // A refusal never shows the proxy password.
    let password_only = Url::parse("socks5h://:secret@127.0.0.1:25345").unwrap();
    let refused = route_trust(&safe, Some(&password_only), &foreign).unwrap_err();
    assert!(!refused.contains("secret"), "{refused}");
    let password_only = Url::parse("socks5h://:secret@localhost:25345").unwrap();
    let refused = route_trust(&safe, Some(&password_only), &nobody).unwrap_err();
    assert!(!refused.contains("secret") && refused.contains("****"), "{refused}");

    // A proxy set by a name is not looked up; localhost is both loopback addresses.
    let (counting, _, calls) = fake_lookup(ListenerOwner::SameUser);
    let named = Url::parse("socks5h://proxy.invalid:1080").unwrap();
    assert!(route_trust(&safe, Some(&named), &counting).unwrap_err().contains("by the name proxy.invalid"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let localhost = Url::parse("socks5h://localhost:25345").unwrap();
    let v4_only: ListenerLookup = Arc::new(|a: SocketAddr| {
        if a.is_ipv4() { ListenerOwner::SameUser } else { ListenerOwner::NoListener }
    });
    assert_eq!(route_trust(&safe, Some(&localhost), &v4_only), Ok(RouteTrust::SameUser));
    let v6_foreign: ListenerLookup = Arc::new(|a: SocketAddr| {
        if a.is_ipv4() { ListenerOwner::SameUser } else { ListenerOwner::OtherUser(0) }
    });
    assert!(route_trust(&safe, Some(&localhost), &v6_foreign).is_err());
    assert!(route_trust(&safe, Some(&localhost), &nobody).is_err());
    let v6 = Url::parse("socks5h://[::1]:25345").unwrap();
    assert_eq!(route_trust(&safe, Some(&v6), &same), Ok(RouteTrust::SameUser));
}

#[test]
fn a_route_on_another_users_listener_lets_no_unattended_login_through() {
    let w = world(ELSEWHERE);
    let (lookup, said, _) = fake_lookup(ListenerOwner::OtherUser(0));
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| c.listener_owner = lookup);
    assert!(rig.gate.check_now().unwrap().is_safe());

    let refused = rig.gate.hold_unattended_route().err().expect("another user's proxy must be refused");
    assert!(refused.contains("another user"), "{refused}");
    assert!(!rig.gate.relay().unwrap().unattended_held());

    // The same proxy run by this user: the login starts, and holds the relay.
    *said.lock().unwrap() = ListenerOwner::SameUser;
    let route = rig.gate.hold_unattended_route().unwrap();
    assert_eq!(route.trust(), RouteTrust::SameUser);
    assert!(rig.gate.relay().unwrap().unattended_held());
    let client = rig.gate.client_proxy().unwrap();
    let mut game = socks_connect(&client, GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut game, b"login").unwrap();
    assert_eq!(w.socks.game_connects(), 1);

    // The proxy's address is taken over by another user mid-login: the next connection is
    // checked again and gets nothing, not even a connection to the proxy.
    *said.lock().unwrap() = ListenerOwner::OtherUser(0);
    assert!(socks_connect(&client, GAME_HOST, GAME_PORT).is_err());
    assert_eq!(rig.gate.relay().unwrap().route_refused(), 1);
    assert_eq!(w.socks.game_connects(), 1, "no connection may reach another user's proxy");

    // With the login done, play the owner watches is not held back by the check.
    drop(route);
    assert!(!rig.gate.relay().unwrap().unattended_held());
    let mut watched = socks_connect(&client, GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut watched, b"watched").unwrap();
}

#[test]
fn the_real_lookup_trusts_a_proxy_this_user_runs() {
    // The fake proxy listens in this test process, so this Mac user runs it.
    let w = world(ELSEWHERE);
    let rig = proxied(&w, None);
    assert!(rig.gate.unattended_route().is_err(), "nothing is trusted before a check passes");
    assert!(rig.gate.check_now().unwrap().is_safe());
    let route = rig.gate.hold_unattended_route().unwrap();
    assert_eq!(route.trust(), RouteTrust::SameUser);
    let mut game = socks_connect(&rig.gate.client_proxy().unwrap(), GAME_HOST, GAME_PORT).unwrap();
    echo_round_trip(&mut game, b"login").unwrap();
    assert_eq!(rig.gate.relay().unwrap().route_refused(), 0);

    // The proxy stops: nothing of this user listens there any more.
    w.socks.stop();
    assert!(rig.gate.unattended_route().unwrap_err().contains("no program of yours listens"));
}

#[test]
fn a_direct_gate_needs_no_route_check() {
    let rig = rig(None, false, None, &PrivacySettings::default(), |c| {
        c.listener_owner = Arc::new(|_: SocketAddr| -> ListenerOwner { panic!("a direct gate has no proxy to look up") });
    });
    assert_eq!(rig.gate.phase(), Phase::Direct);
    assert_eq!(rig.gate.hold_unattended_route().unwrap().trust(), RouteTrust::NoRoute);
}

#[test]
fn the_relay_checks_the_route_before_each_connection_only_while_held() {
    let proxy = RecordingUpstream::start();
    let foreign = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let checks = Arc::new(AtomicUsize::new(0));
    let (f, c) = (foreign.clone(), checks.clone());
    let options = RelayOptions {
        route_check: Some(Arc::new(move |addr: SocketAddr| {
            c.fetch_add(1, Ordering::SeqCst);
            if f.load(Ordering::SeqCst) { Err(format!("{addr} belongs to another user")) } else { Ok(()) }
        })),
        ..RelayOptions::new(IO_TIMEOUT)
    };
    let relay = Relay::start(Some(proxy.upstream()), RelayMode::Open, options).unwrap();
    let send = |msg: &[u8]| {
        let mut s = TcpStream::connect(relay.addr()).unwrap();
        s.write_all(msg).unwrap();
        s
    };

    // Not held: play the owner watches goes through, unchecked.
    let _a = send(b"aaaa");
    wait_until("the first connection upstream", || proxy.bytes() == 4);
    assert_eq!(checks.load(Ordering::SeqCst), 0);

    // Held, and the route fails its check: dropped before the proxy hears of it.
    let hold = relay.hold_unattended();
    let mut b = send(b"bbbb");
    assert!(is_closed(&mut b));
    assert_eq!(relay.route_refused(), 1);
    assert_eq!((proxy.accepts(), proxy.bytes()), (1, 4));

    // Held, and the route passes: through, checked again for this connection.
    foreign.store(false, Ordering::SeqCst);
    let _c = send(b"cccc");
    wait_until("the third connection upstream", || proxy.bytes() == 8);
    assert_eq!(checks.load(Ordering::SeqCst), 2, "one check per connection");

    // Two holds; dropping one keeps the check on.
    let second = relay.hold_unattended();
    drop(hold);
    foreign.store(true, Ordering::SeqCst);
    let mut d = send(b"dddd");
    assert!(is_closed(&mut d));
    assert_eq!(relay.route_refused(), 2);
    drop(second);
    let _e = send(b"eeee");
    wait_until("the last connection upstream", || proxy.bytes() == 12);

    // Held with nothing to check the route: every connection is dropped.
    let bare = Relay::start(Some(proxy.upstream()), RelayMode::Open, RelayOptions::new(IO_TIMEOUT)).unwrap();
    let _hold = bare.hold_unattended();
    let mut f = TcpStream::connect(bare.addr()).unwrap();
    f.write_all(b"ffff").unwrap();
    assert!(is_closed(&mut f));
    assert_eq!(bare.route_refused(), 1);
    assert_eq!(proxy.bytes(), 12);
}

// ---- the relay is the app's one TCP listener ------------------------------------------------

/// The attribute that opens `line` (`#[...]`, after any indent) and the rest of the line after
/// it, or `None` when the line does not open with one.
fn split_attr(line: &str) -> Option<(&str, &str)> {
    let code = line.trim_start();
    if !code.starts_with("#[") {
        return None;
    }
    let mut depth = 0usize;
    for (i, c) in code.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&code[..=i], &code[i + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether an attribute keeps its item out of every build but tests: `#[cfg(test)]`, or
/// `#[cfg(all(.., test, ..))]`. (`any(test, ..)` may ship, so it does not count.)
fn test_only_cfg(attr: &str) -> bool {
    let Some(inner) = attr.strip_prefix("#[cfg(").and_then(|r| r.strip_suffix(")]")) else { return false };
    let inner = inner.trim();
    if inner == "test" {
        return true;
    }
    let Some(args) = inner.strip_prefix("all(").and_then(|r| r.strip_suffix(')')) else { return false };
    let mut depth = 0usize;
    let mut start = 0;
    let mut parts = Vec::new();
    for (i, c) in args.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&args[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&args[start..]);
    parts.iter().any(|p| p.trim() == "test")
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// When line `at` opens a test-only item (a test-only `cfg` attribute, then any other
/// attributes and comments, then the item), the index of the line after the item. The item
/// ends on its own line when it ends with `;` or closes every brace it opens there, or else at
/// the first `}` (or `};`) at its own indent. `None` when `at` opens no test-only item, or its
/// end can't be found this way.
fn test_item_end(lines: &[&str], at: usize) -> Option<usize> {
    let (attr, mut rest) = split_attr(lines[at])?;
    if !test_only_cfg(attr) {
        return None;
    }
    let mut j = at;
    loop {
        let code = rest.trim();
        if code.is_empty() || code.starts_with("//") {
            j += 1;
            rest = lines.get(j)?;
        } else if let Some((_, after)) = split_attr(code) {
            rest = after;
        } else {
            break;
        }
    }
    let code = rest.trim_end();
    if code.ends_with(';') {
        return Some(j + 1);
    }
    let (open, close) = (code.matches('{').count(), code.matches('}').count());
    if open > 0 && open == close {
        return Some(j + 1);
    }
    if !code.ends_with('{') {
        return None;
    }
    let indent = indent_of(lines[j]);
    (j + 1..lines.len())
        .find(|&k| {
            let line = lines[k].trim_end();
            line.strip_prefix(indent).is_some_and(|close| close == "}" || close == "};")
        })
        .map(|k| k + 1)
}

/// A file's text without the items only tests compile (see [`test_item_end`]): a module
/// declared for tests (`mod x;`, whose file [`test_only_files`] leaves out), an inline test
/// module or other block, a one-line item. Everything before, between and after them is
/// kept, and an item whose end can't be found is kept too, so the scans read too much rather
/// than too little.
fn shipped(text: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < lines.len() {
        if let Some(end) = test_item_end(&lines, i) {
            i = end;
            continue;
        }
        out.push_str(lines[i]);
        i += 1;
    }
    out
}

/// The module files a file declares for tests only, as paths from the workspace root: each
/// `mod name;` (at the file's top level) with a test-only `cfg` among the attributes right
/// above it or before it on its line, found where Rust looks for it (`#[path]` beside the
/// file; else beside a `mod.rs`, `lib.rs` or `main.rs`, or in the folder named after any other
/// file). Each is `(file, folder of its own submodules)`.
fn test_module_files(rel: &str, text: &str) -> Vec<(String, String)> {
    let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        // The attributes before the declaration: on its line, then on the lines above it.
        let mut attrs = Vec::new();
        let mut code = *line;
        while let Some((attr, rest)) = split_attr(code) {
            attrs.push(attr);
            code = rest.trim_start();
        }
        let decl = ["pub(crate) ", "pub(super) ", "pub "].iter().fold(code, |c, vis| c.strip_prefix(vis).unwrap_or(c));
        let Some(name) = decl.strip_prefix("mod ").and_then(|d| d.trim_end().strip_suffix(';')) else { continue };
        for above in lines[..i].iter().rev() {
            let above = above.trim();
            if above.starts_with("//") {
                continue;
            }
            match split_attr(above) {
                Some((attr, rest)) if rest.trim().is_empty() => attrs.push(attr),
                _ => break,
            }
        }
        if !attrs.iter().any(|a| test_only_cfg(a)) {
            continue;
        }
        let join = |parts: &[&str]| parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("/");
        let path = attrs.iter().find_map(|a| {
            let value = a.strip_prefix("#[path")?.trim_start().strip_prefix('=')?.trim();
            value.strip_prefix('"')?.strip_suffix("\"]").map(str::to_string)
        });
        let name = name.trim();
        match path {
            Some(path) => {
                let file = join(&[dir, &path]);
                let folder = file.strip_suffix(".rs").unwrap_or(&file).to_string();
                out.push((file, folder));
            }
            None => {
                let base = match file {
                    "mod.rs" | "lib.rs" | "main.rs" => dir.to_string(),
                    other => join(&[dir, other.strip_suffix(".rs").unwrap_or(other)]),
                };
                let folder = join(&[&base, name]);
                out.push((format!("{folder}.rs"), folder.clone()));
                out.push((format!("{folder}/mod.rs"), folder));
            }
        }
    }
    out
}

/// Whether `rel` sits in a crate's `tests`, `benches` or `examples` folder (built only for
/// `cargo test` and friends, never into the app).
fn in_crate_test_folder(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    (1..parts.len().saturating_sub(1)).any(|k| {
        matches!(parts[k], "tests" | "benches" | "examples") && workspace().join(parts[..k].join("/")).join("Cargo.toml").is_file()
    })
}

/// The files only tests compile: those a `#[cfg(test)]` module declaration points at
/// ([`test_module_files`]), everything in their module folders, a file whose own first line
/// says so (`#![cfg(test)]`), and a crate's test folders. A file merely named like a test is
/// not one.
fn test_only_files(files: &[(String, String)]) -> std::collections::HashSet<String> {
    let mut declared = Vec::new();
    for (rel, text) in files {
        declared.extend(test_module_files(rel, text));
    }
    files
        .iter()
        .filter(|(rel, text)| {
            declared.iter().any(|(file, folder)| rel == file || rel.starts_with(&format!("{folder}/")))
                || text.lines().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with("//")).is_some_and(|l| {
                    l.trim().strip_prefix("#![").is_some_and(|a| test_only_cfg(&format!("#[{a}")))
                })
                || in_crate_test_folder(rel)
        })
        .map(|(rel, _)| rel.clone())
        .collect()
}

/// Where `name` stands as a whole word in `code` (no letter, digit or `_` either side).
fn word_at(code: &str, name: &str) -> Vec<usize> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(name)
        .map(|(at, _)| at)
        .filter(|&at| {
            !code[..at].chars().next_back().is_some_and(ident) && !code[at + name.len()..].chars().next().is_some_and(ident)
        })
        .collect()
}

/// The listener and bindable socket types, by name: an import names them as much as a call.
const LISTENER_TYPES: &[&str] =
    &["TcpListener", "UdpSocket", "UnixListener", "UnixDatagram", "TcpSocket", "UnixSocket", "UdpFramed", "QuicListener"];
/// Crates and calls that serve without a `bind(` or `listen(` call or a listener type: HTTP
/// servers, socket activation, the system's own listener APIs.
const SERVER_NAMES: &[&str] = &[
    "tiny_http",
    "hyper::server",
    "hyper::Server",
    "axum",
    "warp",
    "actix_web",
    "actix_server",
    "rouille",
    "quinn",
    "listenfd",
    "launch_activate_socket",
    "nw_listener_create",
    "NWListener",
    "CFSocketCreate",
    "CFSocketSetAddress",
];
/// Server libraries a shipped crate may not depend on.
const SERVER_CRATES: &[&str] = &[
    "tiny_http",
    "tiny-http",
    "hyper",
    "axum",
    "warp",
    "actix-web",
    "actix-server",
    "actix-http",
    "rouille",
    "quinn",
    "listenfd",
    "rocket",
    "tide",
    "poem",
    "salvo",
    "gotham",
    "iron",
    "ntex",
    "may_minihttp",
];

/// The app's listeners: the relay's one TCP listener, on 127.0.0.1 with a port the system picks,
/// and the control server's Unix socket. Nothing else in shipped code may listen or bind a
/// socket, whatever it is called or imported as: no listener type by name, no `bind(` or
/// `listen(` call (a method, a path or a bare imported function), no server library by name or
/// in a shipped crate's dependencies. Whole-line comments are not code; the rest is read as it
/// stands, so a word in a string or a trailing comment can only make the scan refuse.
fn listener_offenders(files: &[(String, String)], manifests: &[(String, String)]) -> Vec<String> {
    let mut offenders = Vec::new();
    let mut relays = 0;
    let test_files = test_only_files(files);
    for (rel, text) in files {
        if test_files.contains(rel) {
            continue;
        }
        let code: String = shipped(text)
            .split_inclusive('\n')
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect();
        let calls = |name: &str| -> Vec<usize> {
            word_at(&code, name).into_iter().filter(|&at| code[at + name.len()..].trim_start().starts_with('(')).collect()
        };
        let (binds, listens) = (calls("bind"), calls("listen"));
        let (types_ok, binds_ok) = match rel.as_str() {
            "bot/src/privacy/relay.rs" => {
                relays += binds.len();
                let bind = "TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))";
                (["TcpListener"].as_slice(), binds.len() == 1 && binds.iter().all(|&at| code[..at + 4].ends_with("TcpListener::bind") && code[at - "TcpListener::".len()..].starts_with(bind)))
            }
            "bot/src/control/server.rs" => {
                (["UnixListener"].as_slice(), binds.len() == 1 && binds.iter().all(|&at| code[..at + 4].ends_with("UnixListener::bind")))
            }
            _ => ([].as_slice(), binds.is_empty()),
        };
        for name in LISTENER_TYPES {
            if !types_ok.contains(name) && !word_at(&code, name).is_empty() {
                offenders.push(format!("{rel}: names a listener or bindable socket type ({name})"));
            }
        }
        if !binds_ok {
            offenders.push(format!("{rel}: binds a socket outside the relay's one loopback listener and the control server"));
        }
        if !listens.is_empty() {
            offenders.push(format!("{rel}: calls listen"));
        }
        for name in SERVER_NAMES {
            if !word_at(&code, name).is_empty() {
                offenders.push(format!("{rel}: uses a server library or listener API ({name})"));
            }
        }
    }
    if relays != 1 {
        offenders.push(format!("expected the relay's one listener, found {relays}"));
    }
    for (rel, text) in manifests {
        let mut section = String::new();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                section = line.trim_matches(['[', ']']).to_string();
            }
            let shipped_deps = section == "dependencies" || (section.starts_with("target.") && section.ends_with(".dependencies"));
            let key = if line.starts_with('[') {
                // `[dependencies.name]`
                section.rsplit_once("dependencies.").map(|(_, name)| name.trim_matches('"').to_string())
            } else if shipped_deps {
                line.split_once('=').map(|(k, _)| k.trim().trim_matches('"').to_string())
            } else {
                None
            };
            let in_deps = shipped_deps || (line.starts_with('[') && (section.starts_with("dependencies.") || section.contains(".dependencies.")));
            if let Some(key) = key.filter(|_| in_deps)
                && SERVER_CRATES.contains(&key.as_str())
            {
                offenders.push(format!("{rel}: depends on a server library ({key})"));
            }
        }
    }
    offenders
}

/// `(path, text)` of the manifest of every crate [`SCANNED`] reads.
fn manifests() -> Vec<(String, String)> {
    let root = workspace();
    let mut dirs = std::collections::BTreeSet::new();
    for dir in SCANNED {
        let mut stack = vec![root.join(dir)];
        // The crate a `src` folder belongs to.
        if let Some(parent) = root.join(dir).parent()
            && parent.join("Cargo.toml").is_file()
        {
            dirs.insert(parent.to_path_buf());
        }
        while let Some(path) = stack.pop() {
            if path.join("Cargo.toml").is_file() {
                dirs.insert(path.clone());
            }
            let Ok(entries) = std::fs::read_dir(&path) else { continue };
            stack.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir() && !p.ends_with("target")));
        }
    }
    dirs.into_iter()
        .map(|dir| {
            let path = dir.join("Cargo.toml");
            let rel = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            (rel, std::fs::read_to_string(&path).unwrap())
        })
        .collect()
}

#[test]
fn the_relay_is_the_apps_only_tcp_listener() {
    let files = sources(SCANNED);
    let manifests = manifests();
    assert!(manifests.iter().any(|(rel, _)| rel == "bot/Cargo.toml"), "{:?}", manifests.iter().map(|m| &m.0).collect::<Vec<_>>());
    let offenders = listener_offenders(&files, &manifests);
    assert!(offenders.is_empty(), "listeners outside the relay:\n{}", offenders.join("\n"));

    // And it listens where the scan says: loopback, a port the system picked.
    let relay = Relay::start(None, RelayMode::Closed, RelayOptions::new(Duration::from_secs(1))).unwrap();
    assert_eq!(relay.addr().ip(), IpAddr::from([127, 0, 0, 1]));
    assert_ne!(relay.addr().port(), 0);

    // The scan can fail: each rule, broken on purpose. A case is the relay and the control
    // server as they are (the two listeners the scan allows) plus the real file it changes or
    // the file it adds, so no case keeps another copy of every source.
    let real = |rel: &str| -> (String, String) {
        files.iter().find(|(r, _)| r == rel).cloned().unwrap_or_else(|| panic!("{rel} not scanned"))
    };
    let base = || vec![real("bot/src/privacy/relay.rs"), real("bot/src/control/server.rs")];
    assert!(listener_offenders(&base(), &[]).is_empty());
    let broken = |rel: &str, from: &str, to: &str| -> Vec<(String, String)> {
        let mut files = base();
        files.retain(|(r, _)| r != rel);
        let (rel, text) = real(rel);
        assert!(text.contains(from), "{rel} no longer contains {from:?}");
        files.push((rel, text.replacen(from, to, 1)));
        files
    };
    let added = |rel: &str, text: &str| -> Vec<(String, String)> {
        let mut files = base();
        files.push((rel.into(), text.into()));
        files
    };
    let relay_bind = "TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))";
    let below = |rel: &str, decl: &str| broken(rel, decl, &format!("{decl}\nfn serve() {{ let _ = std::net::TcpListener::bind(\"0.0.0.0:9000\"); }}\n"));
    let cases = [
        ("the relay on every address", broken("bot/src/privacy/relay.rs", relay_bind, "TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))")),
        ("the relay on a fixed port", broken("bot/src/privacy/relay.rs", relay_bind, "TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 25345))")),
        (
            "a second listener in the relay",
            broken("bot/src/privacy/relay.rs", relay_bind, &format!("{relay_bind}?;\n        let _x = {relay_bind}")),
        ),
        ("a TCP listener in the app", added("app/src/remote.rs", "let l = std::net::TcpListener::bind(\"127.0.0.1:8080\")?;")),
        ("a tokio listener in the bot", added("bot/src/remote/x.rs", "let l = tokio::net::TcpListener::bind(addr).await?;")),
        ("a Unix listener outside the control server", added("bot/src/alerts.rs", "let l = UnixListener::bind(path)?;")),
        ("a UDP socket", added("egui_ui/src/x.rs", "let s = std::net::UdpSocket::bind(\"0.0.0.0:0\")?;")),
        ("a raw listen", added("bot/src/y.rs", "unsafe { libc::listen(fd, 1) };")),
        ("a socket2 listener", added("bot/src/y.rs", "let s = socket2::Socket::new(d, t, None)?; s.listen(8)?;")),
        (
            "a listener in a file that only looks like a test",
            added("bot/src/remote_tests.rs", "let l = std::net::TcpListener::bind(\"0.0.0.0:80\")?;"),
        ),
        (
            "a listener above a test module",
            added("app/src/z.rs", "fn f() { TcpListener::bind(a) }\n#[cfg(test)]\nmod tests {}\n"),
        ),
        // Below a test module, shipped code goes on being read.
        ("a listener below privacy.rs's test module", below("bot/src/privacy.rs", "#[cfg(test)]\nmod gate_tests;")),
        ("a listener below control/mod.rs's test module", below("bot/src/control/mod.rs", "#[cfg(test)]\nmod tests;")),
        (
            "a listener below an inline test module",
            added("bot/src/w.rs", "#[cfg(test)]\nmod tests {\n    fn t() {}\n}\n\nfn serve() { let _ = UdpSocket::bind(a); }\n"),
        ),
        (
            "a listener in a file named tests.rs that ships",
            {
                let mut files = added("bot/src/remote.rs", "pub mod tests;\n");
                files.push(("bot/src/remote/tests.rs".into(), "pub fn serve() { let _ = TcpListener::bind(a); }".into()));
                files
            },
        ),
        // Whatever it is imported as.
        ("socket2 imported bare", added("bot/src/y.rs", "use socket2::Socket;\nlet s = Socket::new(d, t, None)?;\ns.bind(&a.into())?;")),
        ("libc's listen imported bare", added("bot/src/y.rs", "use libc::listen;\nunsafe { listen(fd, 1) };")),
        ("libc's bind", added("bot/src/y.rs", "unsafe { libc::bind(fd, sa, len) };")),
        ("an aliased listener", added("bot/src/y.rs", "use std::net::TcpListener as L;\nlet l = L::bind(a)?;")),
        ("a UDP socket from another one", added("bot/src/y.rs", "let s = tokio::net::UdpSocket::from_std(std_socket)?;")),
        ("hyper's server", added("bot/src/y.rs", "let server = hyper::Server::bind(&addr).serve(make_svc);")),
        ("tiny_http", added("bot/src/y.rs", "let server = tiny_http::Server::http(\"0.0.0.0:8000\").unwrap();")),
        ("warp", added("bot/src/y.rs", "warp::serve(routes).run(([127, 0, 0, 1], 3030)).await;")),
        ("a mio listener", added("bot/src/y.rs", "let l = mio::net::TcpListener::from_std(l);")),
        ("socket activation", added("app/src/y.rs", "let fds = launch_activate_socket(name.as_ptr(), &mut fds, &mut count);")),
    ];
    for (name, files) in cases {
        assert!(!listener_offenders(&files, &manifests).is_empty(), "the listener scan missed: {name}");
    }
    // A server library added to a shipped crate.
    for dep in ["tiny_http = \"0.12\"", "axum = { version = \"0.8\" }", "[dependencies.hyper]\nversion = \"1\""] {
        let mut broken = manifests.clone();
        let bot = broken.iter_mut().find(|(r, _)| r == "bot/Cargo.toml").unwrap();
        bot.1 = bot.1.replacen("[dependencies]\n", &format!("[dependencies]\n{dep}\n"), 1);
        if dep.starts_with('[') {
            bot.1.push_str(&format!("\n{dep}\n"));
        }
        assert!(!listener_offenders(&base(), &broken).is_empty(), "the manifest scan missed: {dep}");
    }
    // Test code may listen: a test module, a module declared for tests (beside its file, or
    // by #[path]), a crate's tests folder.
    let test_code = added("bot/src/control/x.rs", "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn t() { TcpListener::bind(a); }\n}\n");
    assert!(listener_offenders(&test_code, &manifests).is_empty(), "{:?}", listener_offenders(&test_code, &manifests));
    let mut declared = added("bot/src/remote.rs", "#[cfg(test)]\nmod remote_checks;\n#[cfg(all(test, unix))]\n#[path = \"remote_more.rs\"]\nmod more;\n");
    declared.push(("bot/src/remote/remote_checks.rs".into(), "fn t() { let _ = TcpListener::bind(a); }".into()));
    declared.push(("bot/src/remote/remote_checks/deeper.rs".into(), "fn t() { let _ = UdpSocket::bind(a); }".into()));
    declared.push(("bot/src/remote_more.rs".into(), "fn t() { let _ = TcpListener::bind(a); }".into()));
    assert!(listener_offenders(&declared, &manifests).is_empty(), "{:?}", listener_offenders(&declared, &manifests));
    // `any(test, ..)` may ship.
    let maybe = added("bot/src/remote.rs", "#[cfg(any(test, feature = \"remote\"))]\nmod tests {\n    fn t() { TcpListener::bind(a); }\n}\n");
    assert!(!listener_offenders(&maybe, &manifests).is_empty());
}

#[test]
fn shipped_keeps_everything_but_test_only_items() {
    let text = "use a;\n#[cfg(test)]\nmod t;\nfn one() {}\n#[cfg(test)]\n#[path = \"x.rs\"]\nmod x;\n    #[cfg(all(unix, test))]\n    mod inner {\n        fn t() { \"}\" }\n    }\nfn two() {}\n#[cfg(test)] mod same_line;\n#[cfg(test)]\nmod tests {}\n#[cfg(test)]\nfn spans(\n    a: u32,\n) {}\nfn three() {}\n#[cfg(any(test, x))]\nfn four() {}\n";
    let kept = shipped(text);
    assert_eq!(
        kept,
        "use a;\nfn one() {}\nfn two() {}\n#[cfg(test)]\nfn spans(\n    a: u32,\n) {}\nfn three() {}\n#[cfg(any(test, x))]\nfn four() {}\n"
    );
    assert_eq!(
        test_module_files("bot/src/control/launcher.rs", "#[cfg(test)]\n#[path = \"launcher_tests.rs\"]\nmod tests;\n"),
        vec![("bot/src/control/launcher_tests.rs".to_string(), "bot/src/control/launcher_tests".to_string())]
    );
    assert_eq!(
        test_module_files("bot/src/privacy.rs", "#[cfg(test)]\nmod gate_tests;\n"),
        vec![
            ("bot/src/privacy/gate_tests.rs".to_string(), "bot/src/privacy/gate_tests".to_string()),
            ("bot/src/privacy/gate_tests/mod.rs".to_string(), "bot/src/privacy/gate_tests".to_string()),
        ]
    );
    assert_eq!(test_module_files("bot/src/control/mod.rs", "#[cfg(test)]\nmod tests;\n")[0].0, "bot/src/control/tests.rs");
    assert!(test_module_files("bot/src/a.rs", "mod tests;\n#[cfg(any(test, x))]\nmod b;\n").is_empty());
    // The real test files are found as test files.
    let files = sources(SCANNED);
    let test_files = test_only_files(&files);
    for rel in ["bot/src/control/tests.rs", "bot/src/control/launcher_tests.rs", "bot/src/engine/world_tests.rs"] {
        assert!(test_files.contains(rel), "{rel} is not found as a test file");
    }
    assert!(!test_files.contains("bot/src/privacy/relay.rs"));
}

// The endpoint a check used, and who listens on it.

#[test]
fn a_proxy_taken_over_while_watched_gets_no_connection() {
    let w = world(ELSEWHERE);
    let (lookup, said, _) = fake_lookup(ListenerOwner::SameUser);
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |c| c.listener_owner = lookup);
    assert!(rig.gate.check_now().unwrap().is_safe());
    let client = rig.gate.client_proxy().unwrap();
    echo_round_trip(&mut socks_connect(&client, GAME_HOST, GAME_PORT).unwrap(), b"ours").unwrap();

    // Another user's program takes the address. No login nobody watches is running.
    *said.lock().unwrap() = ListenerOwner::NoListener;
    assert!(socks_connect(&client, GAME_HOST, GAME_PORT).is_err());
    assert_eq!(w.socks.game_connects(), 1);
    assert_eq!(rig.gate.relay().unwrap().route_refused(), 1);

    // Checking it again does not make the newcomer trusted.
    rig.gate.check_now().unwrap();
    assert!(socks_connect(&client, GAME_HOST, GAME_PORT).is_err());
    assert_eq!(w.socks.game_connects(), 1);
}

#[test]
fn a_password_does_not_vouch_for_a_proxy_on_this_mac() {
    let safe = status_of(Phase::Safe, None);
    let url = Url::parse("socks5h://me:secret@127.0.0.1:25344").unwrap();
    let (other, _, _) = fake_lookup(ListenerOwner::OtherUser(501));
    assert!(super::gate::route_trust(&safe, Some(&url), &other).unwrap_err().contains("another user"));
    let remote = Url::parse("socks5h://me:secret@203.0.113.7:1080").unwrap();
    assert_eq!(super::gate::route_trust(&safe, Some(&remote), &other), Ok(RouteTrust::ProxyLogin));
    // Non-loopback local interface IP with credentials must still check the listener owner.
    let lan_ip: IpAddr = "192.168.1.42".parse().unwrap();
    let lan_url = Url::parse("socks5h://me:secret@192.168.1.42:1080").unwrap();
    assert!(
        super::gate::route_trust_checked(&safe, Some(&lan_url), &other, &[lan_ip], None)
            .unwrap_err()
            .contains("another user")
    );
    // Hostname with credentials that resolved to loopback must still check the listener owner.
    let named = Url::parse("socks5h://me:secret@mybox.local:1080").unwrap();
    let pinned_loopback: SocketAddr = "127.0.1.1:1080".parse().unwrap();
    assert!(
        super::gate::route_trust_checked(&safe, Some(&named), &other, &[], Some(pinned_loopback))
            .unwrap_err()
            .contains("another user")
    );
}

#[test]
fn check_addresses_must_be_https() {
    assert!(check::parse_check_url_with("http://ip-check.invalid/", false).is_err());
    assert!(check::parse_check_url_with("https://ip-check.invalid/", false).is_ok());
}

#[test]
fn a_relay_with_a_checked_endpoint_connects_nowhere_else() {
    // The name in the proxy address leads to `named`; the check was about `checked`.
    let named = RecordingUpstream::start();
    let checked = RecordingUpstream::start();
    let relay = Relay::start(
        Upstream::from_url(&Url::parse(&format!("socks5h://127.0.0.1:{}", named.port)).unwrap()),
        RelayMode::Hold,
        RelayOptions::new(Duration::from_secs(5)),
    )
    .unwrap();
    relay.open_verified_route(
        Instant::now(),
        Route {
            addr: SocketAddr::from(([127, 0, 0, 1], checked.port)),
            owner: None,
        },
    );
    let _ = socks_connect(&relay.client_url(None), GAME_HOST, GAME_PORT);
    wait_until("the checked endpoint is reached", || checked.accepts.load(Ordering::SeqCst) == 1);
    assert_eq!(named.accepts.load(Ordering::SeqCst), 0);
}

#[test]
fn a_pass_with_no_proxy_address_opens_nothing() {
    // The probes would pass, but the check could not pick the endpoint they ran against.
    let w = world(ELSEWHERE);
    let rig = rig(Some(w.socks.url()), true, None, &w.settings(), |config| config.resolver = Arc::new(|_| None));
    let verdict = rig.gate.check_now().unwrap();
    assert!(matches!(verdict, Verdict::Blocked { kind: BlockKind::Unconfirmed, .. }), "{verdict:?}");
    assert_eq!(rig.gate.status().phase, Phase::Blocked);
    assert!(socks_connect(&rig.gate.client_proxy().unwrap(), GAME_HOST, GAME_PORT).is_err());
    assert_eq!(w.socks.game_connects(), 0);
}
