//! BeastQuest: the loopback relay every proxied connection goes through.
//!
//! When a proxy is configured, the game's web client and game socket are pointed at this relay
//! (`socks5h://127.0.0.1:<relay port>`), never at the proxy itself. The relay copies bytes,
//! unchanged, between each client and the configured SOCKS5 proxy, so the SOCKS5 conversation
//! is still between the client and the proxy. What the relay adds is a gate:
//!
//! - `Hold`: a new connection waits (up to the hold limit) for the next check's verdict.
//! - `Open`: new connections are forwarded to the proxy, while the last passing check is
//!   recent (`fresh_for`). A connection after that, or after the proxy's address changed,
//!   puts the relay back in `Hold` and asks for a check (`on_stale`): a route that started
//!   leaking after a pass is caught before the connection carries anything.
//! - `Closed`: new connections are dropped at once, and closing drops every live one too.
//!
//! The relay's only outbound connection is to the proxy address it was built with
//! ([`Relay::start`]'s `upstream`). It has no other address to use, so there is no path on
//! which a connection could go out directly. With no upstream at all (a proxy is required but
//! none is set) every connection is dropped.
//!
//! The relay serves BeastQuest only. It is the app's one TCP listener (127.0.0.1, a port the
//! system picks), and any program on this Mac can connect to a loopback port, so each new
//! connection is checked before anything else happens: its client end must be a socket this
//! process holds ([`listener_owner::peer_is_this_process`]). Any other connection, or one whose
//! owner can't be found out, is dropped before the relay even connects to the proxy.
//!
//! While a login nobody watches holds the relay ([`Relay::hold_unattended`]), the proxy's own
//! listener is checked too, before each connection to it ([`RelayOptions::route_check`]): a
//! proxy address taken over by another user's program after the login started gets nothing.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::listener_owner;

/// How long connecting to the proxy may take.
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest pause after failed accepts (out of descriptors, for one), so a failing listener
/// never spins.
const MAX_ACCEPT_BACKOFF: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayMode {
    /// New connections wait for a verdict.
    Hold,
    /// New connections are forwarded to the proxy.
    Open,
    /// New connections are dropped.
    Closed,
}

/// Where the relay forwards to: the configured SOCKS5 proxy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub host: String,
    pub port: u16,
}

impl Upstream {
    /// The proxy's host and port from its URL (`socks5h://host:port`, port 1080 when absent).
    pub fn from_url(url: &reqwest::Url) -> Option<Self> {
        let host = url.host_str()?.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return None;
        }
        Some(Self {
            host: host.to_string(),
            port: url.port().unwrap_or(1080),
        })
    }
}

/// Called from a connection thread; must return quickly.
pub type Hook = Arc<dyn Fn() + Send + Sync>;

/// Whether the proxy's listener at a resolved address may carry a login nobody watches; `Err`
/// is the reason it may not. Called from a connection thread, before each connection to the
/// proxy while [`Relay::hold_unattended`] is held.
pub type RouteCheck = Arc<dyn Fn(SocketAddr) -> Result<(), String> + Send + Sync>;

/// Says whether the listener a check passed against is still the one there; `Err` is why not.
pub type RouteOwner = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// The proxy endpoint a passing check used. While it is set, the relay connects nowhere else.
#[derive(Clone)]
pub struct Route {
    pub addr: SocketAddr,
    /// Asked before each connection, for a proxy on this Mac.
    pub owner: Option<RouteOwner>,
}

/// How the relay admits connections.
#[derive(Clone)]
pub struct RelayOptions {
    /// How long a new connection may wait in `Hold`.
    pub hold_limit: Duration,
    /// How long a passing check covers new connections. `None`: forever (a relay alone, in
    /// tests).
    pub fresh_for: Option<Duration>,
    /// A forwarded connection could not reach the proxy.
    pub on_upstream_failure: Option<Hook>,
    /// A new connection found the last pass too old, or the proxy's address changed: the relay
    /// is holding and wants a check.
    pub on_stale: Option<Hook>,
    /// The check of the proxy's listener while a login nobody watches holds the relay. `None`
    /// while held: every connection is dropped, since nothing can vouch for the route.
    pub route_check: Option<RouteCheck>,
}

impl RelayOptions {
    pub fn new(hold_limit: Duration) -> Self {
        Self {
            hold_limit,
            fresh_for: None,
            on_upstream_failure: None,
            on_stale: None,
            route_check: None,
        }
    }
}

struct State {
    mode: RelayMode,
    /// Bumped by every close, so a connection admitted before a close never starts piping
    /// after it.
    generation: u64,
    /// Both sockets of every piping connection, to shut them down on close. Shared with the
    /// piping threads, so each connection holds two descriptors in all.
    live: HashMap<u64, [Arc<TcpStream>; 2]>,
    next_id: u64,
    /// When the check that last opened the relay started. `None`: no pass covers new
    /// connections (none yet, or the network changed since).
    verified_at: Option<Instant>,
    /// When the route last changed (network change, new proxy address). A pass from a check
    /// that started before this covers nothing.
    stale_at: Option<Instant>,
    /// The proxy address the last connection reached.
    last_upstream: Option<SocketAddr>,
    /// The endpoint of the last passing check. `None` for a relay opened without one (tests).
    route: Option<Route>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Connections dropped because the hold limit passed with no verdict.
    held_dropped: AtomicU64,
    /// Connections dropped because the proxy could not be reached.
    upstream_failures: AtomicU64,
    /// Times a new connection asked for a check.
    stale_holds: AtomicU64,
    /// Connections dropped because their client end is not a socket of this process.
    foreign_dropped: AtomicU64,
    /// Connections dropped because the proxy's listener failed the check of a login nobody
    /// watches.
    route_refused: AtomicU64,
    /// Logins nobody watches holding the relay now ([`UnattendedHold`]).
    unattended: AtomicUsize,
    stopped: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Relay {
    addr: SocketAddr,
    upstream: Option<Upstream>,
    shared: Arc<Shared>,
}

impl Relay {
    /// Listens on a free loopback port and starts in `mode`.
    pub fn start(upstream: Option<Upstream>, mode: RelayMode, options: RelayOptions) -> io::Result<Self> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                mode,
                generation: 0,
                live: HashMap::new(),
                next_id: 0,
                verified_at: (mode == RelayMode::Open).then(Instant::now),
                stale_at: None,
                last_upstream: None,
                route: None,
            }),
            changed: Condvar::new(),
            held_dropped: AtomicU64::new(0),
            upstream_failures: AtomicU64::new(0),
            stale_holds: AtomicU64::new(0),
            foreign_dropped: AtomicU64::new(0),
            route_refused: AtomicU64::new(0),
            unattended: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
        });
        let accept_shared = shared.clone();
        let accept_upstream = upstream.clone();
        let options = Arc::new(options);
        std::thread::Builder::new()
            .name("beastquest-relay".into())
            .spawn(move || accept_loop(listener, accept_shared, accept_upstream, options))?;
        Ok(Self {
            addr,
            upstream,
            shared,
        })
    }

    /// The loopback address clients connect to.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn upstream(&self) -> Option<&Upstream> {
        self.upstream.as_ref()
    }

    /// The proxy URL clients use: the relay's address, keeping the proxy's username and
    /// password so the SOCKS5 login still reaches the proxy.
    pub fn client_url(&self, proxy: Option<&reqwest::Url>) -> reqwest::Url {
        let mut url = reqwest::Url::parse(&format!("socks5h://127.0.0.1:{}", self.addr.port()))
            .expect("static URL shape");
        if let Some(proxy) = proxy {
            if !proxy.username().is_empty() {
                let _ = url.set_username(proxy.username());
            }
            if proxy.password().is_some() {
                let _ = url.set_password(proxy.password());
            }
        }
        url
    }

    pub fn mode(&self) -> RelayMode {
        self.shared.lock().mode
    }

    /// Lets new connections through (and the ones waiting in `Hold`), covered by a check that
    /// started now.
    #[cfg(test)]
    pub fn open(&self) {
        self.open_verified(Instant::now());
    }

    /// Lets new connections through, covered by a passing check that started at `checked_at`.
    /// A check that started before the route last changed covers nothing: the next new
    /// connection holds and asks again.
    /// Tests only: the app opens the relay to a checked route and nothing else.
    #[cfg(test)]
    pub fn open_verified(&self, checked_at: Instant) {
        self.pass(checked_at, None);
    }

    /// Lets new connections through after a passing check that used `route`: only that endpoint is connected to.
    pub fn open_verified_route(&self, checked_at: Instant, route: Route) {
        self.pass(checked_at, Some(route));
    }

    fn pass(&self, checked_at: Instant, route: Option<Route>) {
        let mut state = self.shared.lock();
        state.route = route;
        state.mode = RelayMode::Open;
        state.verified_at = Some(checked_at).filter(|at| state.stale_at.is_none_or(|stale| stale <= *at));
        drop(state);
        self.shared.changed.notify_all();
    }

    /// The last pass no longer covers new connections (the network changed): the next one
    /// waits for a check. Live connections carry on.
    pub fn mark_stale(&self) {
        let mut state = self.shared.lock();
        state.verified_at = None;
        state.stale_at = Some(Instant::now());
    }

    /// Drops every live connection and every one waiting, and refuses new ones until
    /// the next verified open. Returns how many live connections were dropped.
    pub fn close_all(&self) -> usize {
        let mut state = self.shared.lock();
        state.mode = RelayMode::Closed;
        state.generation += 1;
        state.verified_at = None;
        let live: Vec<[Arc<TcpStream>; 2]> = state.live.drain().map(|(_, s)| s).collect();
        drop(state);
        self.shared.changed.notify_all();
        for [a, b] in &live {
            let _ = a.shutdown(Shutdown::Both);
            let _ = b.shutdown(Shutdown::Both);
        }
        live.len()
    }

    /// Connections forwarded and still open.
    pub fn live_count(&self) -> usize {
        self.shared.lock().live.len()
    }

    /// Connections dropped because the hold limit passed with no verdict.
    pub fn held_dropped(&self) -> u64 {
        self.shared.held_dropped.load(Ordering::Relaxed)
    }

    /// Connections dropped because the proxy could not be reached.
    pub fn upstream_failures(&self) -> u64 {
        self.shared.upstream_failures.load(Ordering::Relaxed)
    }

    /// Times a new connection asked for a check.
    pub fn stale_holds(&self) -> u64 {
        self.shared.stale_holds.load(Ordering::Relaxed)
    }

    /// Connections dropped because another program (not BeastQuest) made them.
    pub fn foreign_dropped(&self) -> u64 {
        self.shared.foreign_dropped.load(Ordering::Relaxed)
    }

    /// Connections dropped because the proxy's listener failed the check of a login nobody
    /// watches.
    pub fn route_refused(&self) -> u64 {
        self.shared.route_refused.load(Ordering::Relaxed)
    }

    /// Checks the proxy's listener before each connection to it while the hold lives (and
    /// drops connections that fail). A login nobody watches holds one from before it starts
    /// until it is done.
    pub fn hold_unattended(&self) -> UnattendedHold {
        self.shared.unattended.fetch_add(1, Ordering::AcqRel);
        UnattendedHold {
            shared: self.shared.clone(),
        }
    }

    /// Whether a login nobody watches holds the relay now.
    pub fn unattended_held(&self) -> bool {
        self.shared.unattended.load(Ordering::Acquire) > 0
    }
}

/// See [`Relay::hold_unattended`]. Dropping it ends the hold.
pub struct UnattendedHold {
    shared: Arc<Shared>,
}

impl Drop for UnattendedHold {
    fn drop(&mut self) {
        self.shared.unattended.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        self.close_all();
        // Wake the accept loop so it sees `stopped`.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
}

/// The pause after a failed accept: 10 ms, doubling up to [`MAX_ACCEPT_BACKOFF`].
pub(super) fn next_accept_backoff(previous: Duration) -> Duration {
    if previous.is_zero() {
        Duration::from_millis(10)
    } else {
        (previous * 2).min(MAX_ACCEPT_BACKOFF)
    }
}

const MAX_CONNECTIONS: usize = 256;

fn accept_loop(listener: TcpListener, shared: Arc<Shared>, upstream: Option<Upstream>, options: Arc<RelayOptions>) {
    let mut backoff = Duration::ZERO;
    // Known: `start` read it from this listener. If it ever could not be read, no client end
    // matches it, so every connection is dropped.
    let relay_addr = listener.local_addr().unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
    loop {
        let accepted = listener.accept();
        if shared.stopped.load(Ordering::Acquire) {
            return;
        }
        let (client, peer) = match accepted {
            Ok(accepted) => {
                backoff = Duration::ZERO;
                accepted
            }
            Err(e) => {
                backoff = next_accept_backoff(backoff);
                tracing::warn!("Proxy relay: accept failed ({e}); waiting {} ms", backoff.as_millis());
                std::thread::sleep(backoff);
                continue;
            }
        };
        // Each worker holds one of these: a flood of local clients is turned away, not given threads.
        if Arc::strong_count(&shared) > MAX_CONNECTIONS {
            drop(client);
            continue;
        }
        let shared = shared.clone();
        let upstream = upstream.clone();
        let options = options.clone();
        let spawned = std::thread::Builder::new()
            .name("beastquest-relay-conn".into())
            .spawn(move || handle(shared, upstream, client, peer, relay_addr, &options));
        if let Err(e) = spawned {
            // The client socket went with the failed closure, which closes it.
            tracing::warn!("Proxy relay: could not start a connection thread: {e}");
        }
    }
}

/// Waits while the mode is `Hold`; in `Open`, holds and asks for a check when the last pass is
/// older than `fresh_for`. `Some(generation)` when the connection may go ahead.
fn admit(shared: &Shared, options: &RelayOptions) -> Option<u64> {
    let deadline = Instant::now() + options.hold_limit;
    let mut state = shared.lock();
    loop {
        match state.mode {
            RelayMode::Closed => return None,
            RelayMode::Open => {
                let fresh = match (options.fresh_for, state.verified_at) {
                    (None, _) => true,
                    (Some(limit), Some(at)) => at.elapsed() <= limit,
                    (Some(_), None) => false,
                };
                if fresh {
                    return Some(state.generation);
                }
                state.mode = RelayMode::Hold;
                drop(state);
                shared.stale_holds.fetch_add(1, Ordering::Relaxed);
                if let Some(hook) = &options.on_stale {
                    hook();
                }
                state = shared.lock();
            }
            RelayMode::Hold => {
                let now = Instant::now();
                if now >= deadline {
                    shared.held_dropped.fetch_add(1, Ordering::Relaxed);
                    return None;
                }
                state = shared
                    .changed
                    .wait_timeout(state, deadline - now)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
    }
}

/// Why no connection to the proxy was made.
enum UpstreamError {
    /// The proxy did not answer.
    Io(io::Error),
    /// A login nobody watches holds the relay, and the proxy's listener failed its check.
    Refused(String),
}

/// Connects to the proxy, trying each address its name resolves to. This is the relay's only
/// outbound connection. While a login nobody watches holds the relay, each address's listener
/// is checked right before connecting to it, and one that fails is never connected to.
/// The one address a check uses: the proxy's own, or the first its name leads to that answers.
pub(super) fn resolve_proxy(proxy: &reqwest::Url) -> Option<SocketAddr> {
    let target = Upstream::from_url(proxy)?;
    (target.host.as_str(), target.port)
        .to_socket_addrs()
        .ok()?
        .find(|addr| TcpStream::connect_timeout(addr, Duration::from_secs(3)).is_ok())
}

fn connect_upstream(
    upstream: &Upstream,
    pinned: Option<SocketAddr>,
    shared: &Shared,
    options: &RelayOptions,
) -> Result<TcpStream, UpstreamError> {
    let mut last = UpstreamError::Io(io::Error::new(io::ErrorKind::NotFound, "the proxy name did not resolve"));
    let addrs = match pinned {
        Some(addr) => vec![addr],
        None => (upstream.host.as_str(), upstream.port)
            .to_socket_addrs()
            .map_err(UpstreamError::Io)?
            .collect(),
    };
    for addr in addrs {
        if shared.unattended.load(Ordering::Acquire) > 0 {
            let checked = match &options.route_check {
                Some(check) => check(addr),
                None => Err("nothing checks the proxy for logins nobody watches".into()),
            };
            if let Err(why) = checked {
                last = UpstreamError::Refused(why);
                continue;
            }
        }
        match TcpStream::connect_timeout(&addr, UPSTREAM_CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            // A refusal says more than a later address that did not answer.
            Err(e) if !matches!(last, UpstreamError::Refused(_)) => last = UpstreamError::Io(e),
            Err(_) => {}
        }
    }
    Err(last)
}

fn handle(
    shared: Arc<Shared>,
    upstream: Option<Upstream>,
    client: TcpStream,
    peer: SocketAddr,
    relay_addr: SocketAddr,
    options: &RelayOptions,
) {
    let drop_both = |client: &TcpStream, server: Option<&TcpStream>| {
        let _ = client.shutdown(Shutdown::Both);
        if let Some(server) = server {
            let _ = server.shutdown(Shutdown::Both);
        }
    };
    // BeastQuest's own connections only, before anything else: another program gets no
    // byte through, and not even a connection to the proxy.
    let foreign = match listener_owner::peer_is_this_process(peer, relay_addr) {
        Ok(ours) => (!ours).then(|| "it came from another program".to_string()),
        Err(e) => Some(format!("which program made it could not be found out: {e}")),
    };
    if let Some(why) = foreign {
        shared.foreign_dropped.fetch_add(1, Ordering::Relaxed);
        tracing::warn!("Proxy relay: dropped a connection from local port {} ({why})", peer.port());
        drop_both(&client, None);
        return;
    }
    // Blocked: nothing is sent anywhere, not even a connection to the proxy.
    let Some(upstream) = upstream.filter(|_| shared.lock().mode != RelayMode::Closed) else {
        drop_both(&client, None);
        return;
    };
    // Wait for a verdict first, so the endpoint connected to is the one it was about.
    if admit(&shared, options).is_none() {
        drop_both(&client, None);
        return;
    }
    let route = shared.lock().route.clone();
    let pinned = route.as_ref().map(|r| r.addr);
    let server = match connect_upstream(&upstream, pinned, &shared, options) {
        Ok(server) => server,
        Err(UpstreamError::Refused(why)) => {
            shared.route_refused.fetch_add(1, Ordering::Relaxed);
            tracing::warn!("Proxy relay: a login nobody watches is running and {why}; the connection is dropped");
            drop_both(&client, None);
            return;
        }
        Err(UpstreamError::Io(e)) => {
            shared.upstream_failures.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(
                "Proxy relay: the proxy at {}:{} did not answer ({e}); the connection is dropped, never sent directly",
                upstream.host,
                upstream.port
            );
            drop_both(&client, None);
            if let Some(hook) = &options.on_upstream_failure {
                hook();
            }
            return;
        }
    };
    // Checked after connecting and before any byte: another program may have taken the address.
    if let Some(Err(why)) = route.as_ref().and_then(|r| r.owner.as_ref()).map(|owner| owner()) {
        shared.route_refused.fetch_add(1, Ordering::Relaxed);
        tracing::warn!("Proxy relay: {why}; the connection is dropped and the proxy is checked again");
        {
            let mut state = shared.lock();
            state.verified_at = None;
            state.stale_at = Some(Instant::now());
        }
        drop_both(&client, Some(&server));
        if let Some(hook) = &options.on_stale {
            hook();
        }
        return;
    }
    // The proxy's name now leads somewhere else: the route changed, so no earlier pass counts.
    if let Ok(peer) = server.peer_addr()
        && route.is_none()
    {
        let mut state = shared.lock();
        if state.last_upstream.is_some_and(|last| last != peer) {
            tracing::info!("Proxy relay: the proxy's address changed to {peer}; checking again");
            state.verified_at = None;
            state.stale_at = Some(Instant::now());
        }
        state.last_upstream = Some(peer);
    }
    let Some(generation) = admit(&shared, options) else {
        drop_both(&client, Some(&server));
        return;
    };
    let _ = client.set_nodelay(true);
    let _ = server.set_nodelay(true);
    let (client, server) = (Arc::new(client), Arc::new(server));

    // Register, unless a close happened while waiting.
    let id = {
        let mut state = shared.lock();
        if state.mode != RelayMode::Open || state.generation != generation || state.route.as_ref().map(|r| r.addr) != pinned {
            drop(state);
            drop_both(&client, Some(&server));
            return;
        }
        let id = state.next_id;
        state.next_id += 1;
        state.live.insert(id, [client.clone(), server.clone()]);
        id
    };

    let (up_from, up_to) = (client.clone(), server.clone());
    let upload = std::thread::Builder::new()
        .name("beastquest-relay-up".into())
        .spawn(move || {
            let _ = pipe(&mut &*up_from, &mut &*up_to);
            let _ = up_to.shutdown(Shutdown::Write);
        });
    match upload {
        Ok(upload) => {
            let _ = pipe(&mut &*server, &mut &*client);
            let _ = client.shutdown(Shutdown::Write);
            let _ = upload.join();
        }
        Err(e) => tracing::warn!("Proxy relay: could not start a copy thread: {e}"),
    }
    shared.lock().live.remove(&id);
    drop_both(&client, Some(&server));
}

/// Copies until end of stream or an error.
fn pipe(from: &mut impl Read, to: &mut impl Write) -> io::Result<u64> {
    let mut buf = [0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(total),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(&buf[..n])?;
        total += n as u64;
    }
}
