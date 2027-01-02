//! BeastQuest: the launch gate. With a proxy configured (or required), every game connection
//! goes through the [`Relay`], and the relay only lets traffic through after a check shows that
//! every address family the proxy carries leaves from an address that differs from this Mac's
//! live address (see [`check::decide`]).
//!
//! When checks run:
//!
//! - At launch the relay holds connections until the first check decides.
//! - A new connection more than [`FRESH_FOR`] after the last pass waits while a check runs, so
//!   a route that starts leaking after a pass serves new connections for at most that long.
//! - A network change on this Mac (seen within [`NETWORK_POLL`]) and a change in the proxy's
//!   address do the same.
//! - A timer (the check interval, 15 s to two minutes) is the backstop, and the bound for
//!   connections already open: a leak that starts on the far side of the proxy (its own route
//!   failing over) and makes no new connection is caught by the next timed check.
//!
//! Worst case, from the moment a route starts leaking: new connections use it for at most
//! [`FRESH_FOR`] (15 s); connections already open for at most the interval plus two check
//! timeouts ([`check::CHECK_TIMEOUT`], 12 s each), so 84 s at the default 60 s interval and
//! 144 s at the 120 s maximum.
//!
//! A leak (the proxy shows a home address) drops every live connection and refuses new ones
//! until Retry passes. A check that could not confirm anything blocks the same way but tries
//! again on its own, waiting longer each time. A pass after a block asks the app to reload the
//! game. With no proxy and none required, the gate is `Direct` and the game connects as before.
//!
//! Logins nobody watches (army queue, scheduler, recovery) ask one more thing of the route
//! ([`Gate::unattended_route`]): that nobody else on this Mac can stand in for the proxy. A
//! proxy on this Mac's loopback is only as trustworthy as whoever listens at its address, so
//! the route is trusted for them when the gate is `Direct` (no route), or when it is `Safe` and
//! either the proxy's listener belongs to this Mac user or the proxy asks for a SOCKS5 username
//! and password. The answer is found out at each ask, and again by the relay before each
//! connection to the proxy while the login holds it ([`Gate::hold_unattended_route`]).

use crate::home_path::HomeDisplay;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime};

use reqwest::Url;

use super::check::{self, BlockKind, Family, HomePrefix, ProbeError, Probes, Verdict};
use super::listener_owner::{self, ListenerOwner};
use super::relay::{self, Hook, Relay, RelayMode, RelayOptions, Route, RouteCheck, RouteOwner, UnattendedHold, Upstream};
use super::settings::{self, GatePaths};

/// How long a new connection may wait for a verdict. Longer than one check may take, so the
/// verdict comes first.
pub const HOLD_LIMIT: Duration = Duration::from_secs(30);
/// How long a passing check covers new connections. This is the most time a route that starts
/// leaking right after a pass can serve a new game connection.
pub const FRESH_FOR: Duration = Duration::from_secs(15);
/// How often this Mac's network addresses are compared, to notice a network change.
pub const NETWORK_POLL: Duration = Duration::from_secs(2);
/// The first wait before an unconfirmed block is checked again; it doubles each time, up to the
/// check interval.
pub const RETRY_START: Duration = Duration::from_secs(5);

/// Lists this Mac's interface addresses (swapped out in tests).
pub type InterfaceSource = Arc<dyn Fn() -> Vec<IpAddr> + Send + Sync>;

/// Finds out who runs the socket listening at an address (swapped out in tests).
pub type ListenerLookup = Arc<dyn Fn(SocketAddr) -> ListenerOwner + Send + Sync>;

/// Picks the one proxy address a check and the relay use (swapped out in tests).
pub type ProxyResolver = Arc<dyn Fn(&Url) -> Option<SocketAddr> + Send + Sync>;

/// Why the route may carry a login nobody watches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteTrust {
    /// No proxy is in use and none is required (`Direct`): there is no route to stand in for.
    NoRoute,
    /// The proxy's listener belongs to this Mac user.
    SameUser,
    /// The proxy asks for a SOCKS5 username and password.
    ProxyLogin,
}

/// Why the route may not carry a login nobody watches now. `why` is for showing; `can_clear`
/// says whether waiting helps: a check is running, or an unconfirmed block is retried on its
/// own. A leak, a proxy that isn't trusted and a block only a restart fixes do not clear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteRefusal {
    pub why: String,
    pub can_clear: bool,
}

impl RouteRefusal {
    pub(super) fn waiting(why: impl Into<String>) -> Self {
        Self { why: why.into(), can_clear: true }
    }

    pub(super) fn refused(why: impl Into<String>) -> Self {
        Self { why: why.into(), can_clear: false }
    }
}

impl std::ops::Deref for RouteRefusal {
    type Target = str;

    fn deref(&self) -> &str {
        &self.why
    }
}

impl std::fmt::Display for RouteRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// The route checked for a login nobody watches; see [`Gate::hold_unattended_route`]. While it
/// lives, the relay checks the proxy's listener again before each connection to it.
pub struct UnattendedRoute {
    trust: RouteTrust,
    _hold: Option<UnattendedHold>,
}

impl UnattendedRoute {
    pub fn trust(&self) -> RouteTrust {
        self.trust
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No proxy and none required: the game connects directly, as before.
    Direct,
    /// A check is running.
    Checking,
    /// The last check passed: traffic flows through the proxy.
    Safe,
    /// The game is blocked: see `reason`.
    Blocked,
}

/// What the Proxy window and the blocked screen show.
#[derive(Clone, Debug)]
pub struct GateStatus {
    pub phase: Phase,
    /// The proxy in use, password hidden. `None` when there is none.
    pub proxy: Option<String>,
    /// "Require a proxy" as it was at launch.
    pub required: bool,
    /// The addresses the last check saw through the proxy.
    pub outbound: Vec<IpAddr>,
    /// This Mac's own addresses (without the proxy) at the last check.
    pub own: Vec<IpAddr>,
    /// The recorded home addresses and blocks at the last check.
    pub homes: Vec<HomePrefix>,
    pub checked_at: Option<SystemTime>,
    /// Why the game is blocked, in plain words.
    pub reason: Option<String>,
    /// How the block clears: Retry only (`Leak`) or on its own (`Unconfirmed`).
    pub kind: Option<BlockKind>,
    /// When an unconfirmed block is checked again on its own.
    pub next_retry: Option<SystemTime>,
    /// At least one check has passed this run.
    pub ever_safe: bool,
    /// Retry can't help: the fix needs a restart (no proxy set, or a broken proxy setting).
    pub needs_restart: bool,
}

impl GateStatus {
    fn new(phase: Phase, proxy: Option<String>, required: bool) -> Self {
        Self {
            phase,
            proxy,
            required,
            outbound: Vec::new(),
            own: Vec::new(),
            homes: Vec::new(),
            checked_at: None,
            reason: None,
            kind: None,
            next_retry: None,
            ever_safe: false,
            needs_restart: false,
        }
    }

    /// Whether the address the game is seen from is known to differ from home.
    pub fn differs_from_home(&self) -> Option<bool> {
        match (self.phase, self.kind) {
            (Phase::Safe, _) => Some(true),
            (Phase::Blocked, Some(BlockKind::Leak)) => Some(false),
            _ => None,
        }
    }

    /// "14:03:22 (40 s ago)" for the last check.
    pub fn checked_text(&self) -> Option<String> {
        let at = self.checked_at?;
        let local: chrono::DateTime<chrono::Local> = at.into();
        let ago = SystemTime::now().duration_since(at).unwrap_or_default().as_secs();
        let ago = if ago < 120 {
            format!("{ago} s ago")
        } else {
            format!("{} min ago", ago / 60)
        };
        Some(format!("{} ({ago})", local.format("%H:%M:%S")))
    }

    /// "14:05:10", when an unconfirmed block is checked again on its own.
    pub fn next_retry_text(&self) -> Option<String> {
        let local: chrono::DateTime<chrono::Local> = self.next_retry?.into();
        Some(local.format("%H:%M:%S").to_string())
    }
}

/// How the gate starts.
pub struct GateConfig {
    /// The proxy every game connection must use.
    pub upstream: Option<Url>,
    /// The saved proxy setting exists but can't be used: everything is blocked, with this reason.
    pub broken: Option<String>,
    pub required: bool,
    pub paths: GatePaths,
    pub hold_limit: Duration,
    pub check_timeout: Duration,
    pub fresh_for: Duration,
    /// Time between timed checks. `None` reads the privacy settings before each wait.
    pub recheck: Option<Duration>,
    pub retry_start: Duration,
    pub network_poll: Duration,
    pub interfaces: InterfaceSource,
    pub listener_owner: ListenerLookup,
    pub resolver: ProxyResolver,
}

impl GateConfig {
    /// The app's gate: standard timings, this Mac's real interfaces.
    pub fn new(upstream: Option<Url>, broken: Option<String>, required: bool, paths: GatePaths) -> Self {
        Self {
            upstream,
            broken,
            required,
            paths,
            hold_limit: HOLD_LIMIT,
            check_timeout: check::CHECK_TIMEOUT,
            fresh_for: FRESH_FOR,
            recheck: None,
            retry_start: RETRY_START,
            network_poll: NETWORK_POLL,
            interfaces: Arc::new(check::interface_addresses),
            listener_owner: Arc::new(listener_owner::listener_owner),
            resolver: Arc::new(relay::resolve_proxy),
        }
    }
}

/// Whether the proxy asks for a SOCKS5 username and password.
fn has_proxy_login(proxy: &Url) -> bool {
    !proxy.username().is_empty() && proxy.password().is_some_and(|p| !p.is_empty())
}

/// Whether `ip` belongs to this machine (loopback, unspecified, or one of its own interfaces).
fn is_local_ip(ip: IpAddr, interfaces: &[IpAddr]) -> bool {
    ip.is_loopback() || ip.is_unspecified() || interfaces.contains(&ip)
}

/// Whether the proxy address is this machine's own address.
fn on_this_mac(proxy: &Url, interfaces: &[IpAddr]) -> bool {
    let host = proxy.host_str().unwrap_or("").trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host.parse::<IpAddr>().is_ok_and(|ip| is_local_ip(ip, interfaces))
}

/// The addresses the proxy's listener can be looked up at without a name lookup: its address,
/// or both loopback addresses for `localhost`. `Err` for any other name.
fn proxy_listen_addrs(proxy: &Url) -> Result<Vec<SocketAddr>, String> {
    let port = proxy.port().unwrap_or(1080);
    let host = proxy.host_str().ok_or("the proxy address has no host")?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    if host.eq_ignore_ascii_case("localhost") {
        return Ok(vec![
            SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
            SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port),
        ]);
    }
    Err(format!(
        "the proxy is set by the name {host}, and BeastQuest does not look names up to find who runs a proxy. Set it \
         by its address (for example 127.0.0.1:{port})"
    ))
}

/// The plain reason a listener can't carry a login nobody watches, or `None` when it can.
fn listener_refusal(addr: SocketAddr, owner: &ListenerOwner) -> Option<String> {
    match owner {
        ListenerOwner::SameUser => None,
        ListenerOwner::OtherUser(uid) => Some(format!(
            "the proxy at {addr} is run by another user of this Mac (user id {uid}), not by you"
        )),
        ListenerOwner::NoListener => Some(format!(
            "no program of yours listens at the proxy address {addr} on this Mac, so BeastQuest can't tell who runs \
             that proxy"
        )),
        ListenerOwner::Unknown(why) => Some(format!("BeastQuest could not find out who runs the proxy at {addr} ({why})")),
    }
}

/// The decision behind [`Gate::unattended_route`], from the gate's status and proxy.
#[cfg(test)]
pub(super) fn route_trust(status: &GateStatus, proxy: Option<&Url>, lookup: &ListenerLookup) -> Result<RouteTrust, RouteRefusal> {
    route_trust_checked(status, proxy, lookup, &[], None)
}

pub(super) fn route_trust_checked(
    status: &GateStatus,
    proxy: Option<&Url>,
    lookup: &ListenerLookup,
    interfaces: &[IpAddr],
    pinned: Option<SocketAddr>,
) -> Result<RouteTrust, RouteRefusal> {
    match status.phase {
        Phase::Direct => return Ok(RouteTrust::NoRoute),
        Phase::Safe => {}
        Phase::Checking => {
            return Err(RouteRefusal::waiting("The proxy check has not finished yet, so a login nobody watches waits for it."));
        }
        Phase::Blocked => {
            let why = status.reason.clone().unwrap_or_else(|| "the proxy check did not pass".into());
            let why = format!("A login nobody watches can't start while the game is blocked: {why}");
            let can_clear = !status.needs_restart && status.kind != Some(BlockKind::Leak);
            return Err(RouteRefusal { why, can_clear });
        }
    }
    let refuse = |why: String| {
        RouteRefusal::refused(format!(
            "A login nobody watches can't use this proxy: {why}. It needs a proxy run by you on this Mac, or one that \
             asks for a username and password."
        ))
    };
    let Some(proxy) = proxy else {
        return Err(refuse("no proxy is set".into()));
    };
    let pinned_local = pinned.is_some_and(|addr| is_local_ip(addr.ip(), interfaces));
    // A password says who we are to the proxy, never who the proxy is, so a proxy on this machine
    // (including a non-loopback interface IP or a hostname that resolved locally) needs its
    // listener checked with or without one.
    if has_proxy_login(proxy) && !on_this_mac(proxy, interfaces) && !pinned_local {
        return Ok(RouteTrust::ProxyLogin);
    }
    let localhost = proxy.host_str().is_some_and(|h| h.eq_ignore_ascii_case("localhost"));
    let addrs = if pinned_local {
        vec![pinned.expect("checked is_some_and")]
    } else {
        proxy_listen_addrs(proxy).map_err(refuse)?
    };
    let mut same_user = false;
    for addr in addrs {
        match lookup(addr) {
            ListenerOwner::SameUser => same_user = true,
            // `localhost` names two addresses; one with nothing on it is never connected to.
            ListenerOwner::NoListener if localhost && !pinned_local => {}
            owner => return Err(refuse(listener_refusal(addr, &owner).unwrap_or_default())),
        }
    }
    if same_user {
        Ok(RouteTrust::SameUser)
    } else {
        Err(refuse(format!(
            "no program of yours listens at the proxy address {}, so BeastQuest can't tell who runs that proxy",
            super::display_proxy(proxy)
        )))
    }
}

/// The relay's check of each resolved proxy address while a login nobody watches holds it.
fn route_check(proxy: &Url, lookup: ListenerLookup, interfaces: Arc<dyn Fn() -> Vec<IpAddr> + Send + Sync>) -> RouteCheck {
    let login = has_proxy_login(proxy);
    Arc::new(move |addr| {
        let local = is_local_ip(addr.ip(), &interfaces());
        if login && !local {
            return Ok(());
        }
        match listener_refusal(addr, &lookup(addr)) {
            None => Ok(()),
            Some(why) => Err(why),
        }
    })
}

#[derive(Clone, Copy, Default)]
struct WakeFlags {
    /// Retry, Check now, a saved home address.
    user: bool,
    /// A stale connection, a proxy failure, a network change.
    event: bool,
    /// The gate is gone: the threads end.
    stopped: bool,
}

struct Wake {
    flags: Mutex<WakeFlags>,
    cv: Condvar,
}

impl Wake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            flags: Mutex::new(WakeFlags::default()),
            cv: Condvar::new(),
        })
    }

    fn set(&self, set: impl FnOnce(&mut WakeFlags)) {
        set(&mut self.flags.lock().unwrap_or_else(|e| e.into_inner()));
        self.cv.notify_all();
    }

    /// Waits up to `timeout` for a request or a stop, and takes the requests.
    fn wait_request(&self, timeout: Duration) -> WakeFlags {
        let guard = self.flags.lock().unwrap_or_else(|e| e.into_inner());
        let (mut guard, _) = self
            .cv
            .wait_timeout_while(guard, timeout, |f| !f.user && !f.event && !f.stopped)
            .unwrap_or_else(|e| e.into_inner());
        let taken = *guard;
        guard.user = false;
        guard.event = false;
        taken
    }

    /// Sleeps for `timeout` unless stopped. True when stopped.
    fn sleep(&self, timeout: Duration) -> bool {
        let guard = self.flags.lock().unwrap_or_else(|e| e.into_inner());
        let (guard, _) = self
            .cv
            .wait_timeout_while(guard, timeout, |f| !f.stopped)
            .unwrap_or_else(|e| e.into_inner());
        guard.stopped
    }
}

pub struct Gate {
    upstream: Option<Url>,
    relay: Option<Relay>,
    paths: GatePaths,
    check_timeout: Duration,
    recheck: Option<Duration>,
    retry_start: Duration,
    network_poll: Duration,
    interfaces: InterfaceSource,
    listener_owner: ListenerLookup,
    resolver: ProxyResolver,
    status: Mutex<GateStatus>,
    /// A check blocked since the last pass, so the next pass reloads the game.
    blocked_since_safe: AtomicBool,
    /// Relay hold drops already accounted for.
    held_dropped_seen: Mutex<u64>,
    /// A check has seen this Mac user running the proxy, so no other listener may follow it.
    proxy_was_ours: AtomicBool,
    reload_wanted: AtomicBool,
    /// One check at a time.
    checking: Mutex<()>,
    /// The resolved upstream address pinned by the most recent check.
    pinned: Mutex<Option<SocketAddr>>,
    wake: Arc<Wake>,
}

/// A proxy address nothing listens on: every connection through it fails.
pub(super) fn blackhole() -> Url {
    // Port 0 takes no connection, so no other program can stand where this points.
    Url::parse("socks5h://127.0.0.1:0").expect("static URL")
}

impl Gate {
    pub fn new(config: GateConfig) -> Self {
        let blocked = |reason: String| GateStatus {
            reason: Some(reason),
            needs_restart: true,
            ..GateStatus::new(Phase::Blocked, config.upstream.as_ref().map(super::display_proxy), config.required)
        };

        let upstream_addr = config.upstream.as_ref().and_then(Upstream::from_url);
        let broken = config.broken.clone().or_else(|| {
            (config.upstream.is_some() && upstream_addr.is_none()).then(|| "the proxy address has no host".to_string())
        });

        let (upstream, relay_upstream, mode, status) = if let Some(why) = broken {
            let reason = format!(
                "The saved proxy setting can't be used ({why}). Fix it in Options > Proxy, then \
                 restart BeastQuest."
            );
            (None, None, RelayMode::Closed, blocked(reason))
        } else if let Some(url) = config.upstream.clone() {
            let status = GateStatus::new(Phase::Checking, Some(super::display_proxy(&url)), config.required);
            (Some(url), upstream_addr, RelayMode::Hold, status)
        } else if config.required {
            let reason = "A proxy is required, but none is set. Set one in Options > Proxy and restart \
                          BeastQuest, or turn off Require a proxy there."
                .to_string();
            (None, None, RelayMode::Closed, blocked(reason))
        } else {
            return Self::assemble(config, None, None, GateStatus::new(Phase::Direct, None, false), Wake::new());
        };

        let wake = Wake::new();
        let event = |wake: &Arc<Wake>| -> Hook {
            let wake = wake.clone();
            Arc::new(move || wake.set(|f| f.event = true))
        };
        let options = RelayOptions {
            hold_limit: config.hold_limit,
            fresh_for: Some(config.fresh_for),
            on_upstream_failure: Some(event(&wake)),
            on_stale: Some(event(&wake)),
            route_check: upstream
                .as_ref()
                .map(|url| route_check(url, config.listener_owner.clone(), config.interfaces.clone())),
        };
        let (relay, status) = match Relay::start(relay_upstream, mode, options) {
            Ok(relay) => (Some(relay), status),
            Err(e) => (
                None,
                blocked(format!("BeastQuest could not start its connection guard ({e}). Restart BeastQuest.")),
            ),
        };
        Self::assemble(config, upstream, relay, status, wake)
    }

    fn assemble(config: GateConfig, upstream: Option<Url>, relay: Option<Relay>, status: GateStatus, wake: Arc<Wake>) -> Self {
        Self {
            upstream,
            relay,
            paths: config.paths,
            check_timeout: config.check_timeout,
            recheck: config.recheck,
            retry_start: config.retry_start,
            network_poll: config.network_poll,
            interfaces: config.interfaces,
            listener_owner: config.listener_owner,
            resolver: config.resolver,
            status: Mutex::new(status),
            blocked_since_safe: AtomicBool::new(false),
            held_dropped_seen: Mutex::new(0),
            proxy_was_ours: AtomicBool::new(false),
            reload_wanted: AtomicBool::new(false),
            checking: Mutex::new(()),
            pinned: Mutex::new(None),
            wake,
        }
    }

    fn lock_status(&self) -> MutexGuard<'_, GateStatus> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> GateStatus {
        self.lock_status().clone()
    }

    pub fn phase(&self) -> Phase {
        self.lock_status().phase
    }

    pub fn is_direct(&self) -> bool {
        self.phase() == Phase::Direct
    }

    /// The proxy URL every game and web client must use. `None` only when the gate is
    /// `Direct`. When the relay could not start, a proxy nothing listens on, so nothing
    /// connects.
    pub fn client_proxy(&self) -> Option<Url> {
        if self.is_direct() {
            return None;
        }
        Some(match &self.relay {
            Some(relay) => relay.client_url(self.upstream.as_ref()),
            None => blackhole(),
        })
    }

    /// The route for a request that may only leave through a checked proxy (library updates):
    /// the relay, once a check has passed. A check still running is waited for, up to `wait`.
    /// Anything else is the reason the request must not be made: no proxy in use (`Direct`), a
    /// block, or a check that has not finished.
    pub fn checked_route(&self, wait: Duration) -> Result<Url, String> {
        let deadline = Instant::now() + wait;
        loop {
            let status = self.status();
            match status.phase {
                Phase::Direct => return Err("No proxy is in use.".into()),
                Phase::Safe => return self.client_proxy().ok_or_else(|| "No proxy is in use.".into()),
                Phase::Blocked => {
                    // Callers keep this text, past the block that put an address in it.
                    let reason = status.reason.unwrap_or_else(|| "The proxy check did not pass.".into());
                    return Err(super::scrub_addresses(&reason).into_owned());
                }
                Phase::Checking if Instant::now() >= deadline => {
                    return Err("The proxy check has not finished yet.".into());
                }
                Phase::Checking => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// The proxy for a client that asked for `requested`. A gate in front of a proxy decides
    /// for every client, whatever it asked for. A `Direct` gate has no relay and no check, so a
    /// proxy asked of it is never handed out unchecked: the client gets a proxy nothing listens
    /// on. ([`super::launch_proxy`] starts a checked gate for such a request before it gets
    /// here.)
    pub fn route(&self, requested: Option<Url>) -> Option<Url> {
        if self.is_direct() {
            return requested.map(|asked| {
                tracing::error!(
                    "A launch asked for the proxy {} but no check covers it; its connections are refused",
                    super::display_proxy(&asked)
                );
                blackhole()
            });
        }
        if let Some(asked) = requested
            && Some(&asked) != self.client_proxy().as_ref()
            && Some(&asked) != self.upstream.as_ref()
        {
            tracing::warn!(
                "A launch asked for the proxy {}; it uses the checked proxy this run started with",
                super::display_proxy(&asked)
            );
        }
        self.client_proxy()
    }

    /// The relay, for tests and the status line.
    pub fn relay(&self) -> Option<&Relay> {
        self.relay.as_ref()
    }

    /// Whether the route is trusted for a login nobody watches, found out now (never kept from
    /// an earlier ask): `Direct`, or `Safe` with the proxy's listener run by this Mac user or a
    /// SOCKS5 username and password on the proxy. `Err` is the plain reason it is not, for the
    /// login to show. See the module notes.
    pub fn unattended_route(&self) -> Result<RouteTrust, RouteRefusal> {
        route_trust_checked(
            &self.status(),
            self.upstream.as_ref(),
            &self.listener_owner,
            &(self.interfaces)(),
            *self.pinned.lock().unwrap_or_else(|e| e.into_inner()),
        )
    }

    /// [`Gate::unattended_route`], and a hold for the login's length: while the returned value
    /// lives, the relay checks the proxy's listener again before each connection to it and
    /// drops connections it would refuse. A login nobody watches takes this before it starts and
    /// keeps it until it is done.
    pub fn hold_unattended_route(&self) -> Result<UnattendedRoute, RouteRefusal> {
        let trust = self.unattended_route()?;
        let hold = match (trust, &self.relay) {
            (RouteTrust::NoRoute, _) => None,
            (_, Some(relay)) => Some(relay.hold_unattended()),
            (_, None) => {
                return Err(RouteRefusal::refused("BeastQuest's connection guard is not running, so a login nobody watches can't start."))
            }
        };
        Ok(UnattendedRoute { trust, _hold: hold })
    }

    fn recheck_interval(&self) -> Duration {
        self.recheck
            .unwrap_or_else(|| settings::load_settings(&self.paths.settings).recheck_interval())
    }

    /// Runs one check now and applies its verdict. Blocking (up to the check timeout; the
    /// probes run at the same time); call it off the UI thread. `None` when there is nothing to
    /// check (`Direct`, or blocked in a way only a restart fixes).
    pub fn check_now(&self) -> Option<Verdict> {
        let _one = self.checking.lock().unwrap_or_else(|e| e.into_inner());
        let upstream = self.upstream.as_ref()?;
        let relay = self.relay.as_ref()?;
        if self.lock_status().needs_restart {
            return None;
        }

        let started = Instant::now();
        let settings = settings::load_settings(&self.paths.settings);
        let homes = settings::read_home(&self.paths.home);
        self.lock_status().phase = Phase::Checking;

        let mut pinned = None;
        let (verdict, own) = match settings.check_urls() {
            Err(e) => (
                Verdict::Blocked {
                    reason: format!("The privacy settings can't be used: {e}."),
                    kind: BlockKind::Unconfirmed,
                    outbound: Vec::new(),
                },
                Vec::new(),
            ),
            Ok(urls) => {
                // Probes and relay must use one endpoint, so it is chosen once, here.
                pinned = (self.resolver)(upstream);
                let mut probed = upstream.clone();
                if let Some(addr) = pinned {
                    let _ = probed.set_ip_host(addr.ip());
                }
                let probes = self.probe(&probed, &urls);
                let own: Vec<IpAddr> = [&probes.direct_v4, &probes.direct_v6]
                    .into_iter()
                    .filter_map(|r| r.as_ref().ok().copied())
                    .collect();
                let verdict = match &homes {
                    Ok(list) => check::decide(&probes, list),
                    Err(e) => Verdict::Blocked {
                        reason: format!(
                            "The recorded home address can't be used: {e}. Fix or empty {}.",
                            self.paths.home.shown()
                        ),
                        kind: BlockKind::Unconfirmed,
                        outbound: [&probes.proxied_v4, &probes.proxied_v6]
                            .into_iter()
                            .filter_map(|r| r.as_ref().ok().copied())
                            .collect(),
                    },
                };
                (verdict, own)
            }
        };
        // The relay opens only to the endpoint that was checked, so without one nothing passed.
        let verdict = match (verdict, pinned) {
            (Verdict::Safe { v4, v6 }, None) => Verdict::Blocked {
                reason: "The proxy's address did not answer, so the check could not be tied to it.".into(),
                kind: BlockKind::Unconfirmed,
                outbound: std::iter::once(v4).chain(v6).collect(),
            },
            (verdict, _) => verdict,
        };
        *self.pinned.lock().unwrap_or_else(|e| e.into_inner()) = pinned;
        let ifaces = (self.interfaces)();
        let route = pinned.map(|addr| Route {
            addr,
            owner: is_local_ip(addr.ip(), &ifaces).then(|| self.route_owner(addr)),
        });
        self.apply(relay, &verdict, homes.unwrap_or_default(), own, started, route);
        Some(verdict)
    }

    /// The relay's question before each connection to a proxy on this Mac: is the listener still
    /// the one that was checked? Once this user has been seen running it, only this user may.
    fn route_owner(&self, addr: SocketAddr) -> RouteOwner {
        let lookup = self.listener_owner.clone();
        let checked = lookup(addr);
        if checked == ListenerOwner::SameUser {
            self.proxy_was_ours.store(true, Ordering::Release);
        }
        let ours = self.proxy_was_ours.load(Ordering::Acquire);
        Arc::new(move || match lookup(addr) {
            ListenerOwner::SameUser => Ok(()),
            now if !ours && now == checked => Ok(()),
            now => Err(listener_refusal(addr, &now).unwrap_or_default()),
        })
    }

    /// The four probes, at the same time.
    fn probe(&self, upstream: &Url, urls: &[Url; 4]) -> Probes {
        let timeout = self.check_timeout;
        std::thread::scope(|scope| {
            let proxied_v4 = scope.spawn(|| check::check_outbound(upstream, &urls[0], Family::V4, timeout));
            let proxied_v6 = scope.spawn(|| check::check_outbound(upstream, &urls[1], Family::V6, timeout));
            let direct_v4 = scope.spawn(|| check::check_direct(&urls[2], Family::V4, timeout));
            let direct_v6 = scope.spawn(|| check::check_direct(&urls[3], Family::V6, timeout));
            let local_v6 = check::global_v6(&(self.interfaces)());
            let join = |probe: std::thread::ScopedJoinHandle<'_, Result<IpAddr, ProbeError>>| {
                probe
                    .join()
                    .unwrap_or_else(|_| Err(ProbeError::Failed("the check stopped unexpectedly".into())))
            };
            Probes {
                proxied_v4: join(proxied_v4),
                proxied_v6: join(proxied_v6),
                direct_v4: join(direct_v4),
                direct_v6: join(direct_v6),
                local_v6,
            }
        })
    }

    fn apply(&self, relay: &Relay, verdict: &Verdict, homes: Vec<HomePrefix>, own: Vec<IpAddr>, started: Instant, route: Option<Route>) {
        let mut status = self.lock_status();
        status.homes = homes;
        status.own = own;
        status.checked_at = Some(SystemTime::now());
        status.next_retry = None;
        match verdict {
            Verdict::Safe { v4, v6 } => {
                let held_dropped = relay.held_dropped();
                let mut seen = self.held_dropped_seen.lock().unwrap_or_else(|e| e.into_inner());
                let missed_connections = held_dropped > *seen;
                *seen = held_dropped;
                drop(seen);
                if self.blocked_since_safe.swap(false, Ordering::AcqRel) || missed_connections {
                    self.reload_wanted.store(true, Ordering::Release);
                }
                // `check_now` turns a pass without a route into a block.
                if let Some(route) = route {
                    relay.open_verified_route(started, route);
                }
                status.phase = Phase::Safe;
                status.outbound = std::iter::once(*v4).chain(*v6).collect();
                status.reason = None;
                status.kind = None;
                status.ever_safe = true;
                tracing::info!("Privacy check passed: the proxy exits at {:?}, not at home", status.outbound);
            }
            Verdict::Blocked { reason, kind, outbound } => {
                let dropped = relay.close_all();
                self.blocked_since_safe.store(true, Ordering::Release);
                status.phase = Phase::Blocked;
                status.outbound = outbound.clone();
                status.reason = Some(reason.clone());
                status.kind = Some(*kind);
                tracing::error!(
                    "Privacy check failed, game traffic blocked ({dropped} live connection(s) dropped): {reason}"
                );
            }
        }
    }

    /// Asks the background thread to check now (Retry and Check now). Returns at once. This is
    /// the only thing that checks again after a leak.
    pub fn request_check(&self) {
        self.wake.set(|f| f.user = true);
    }

    /// This Mac's network changed: no earlier pass covers new connections, and a check runs.
    pub fn network_changed(&self) {
        if let Some(relay) = &self.relay {
            relay.mark_stale();
        }
        tracing::info!("Network change: the proxy route is checked again");
        self.wake.set(|f| f.event = true);
    }

    /// True once after a pass that followed a block: the game should be loaded again, since
    /// what it tried while blocked failed.
    pub fn take_reload_request(&self) -> bool {
        self.reload_wanted.swap(false, Ordering::AcqRel)
    }

    /// Starts the checks (one now, then as the module notes describe) and the network watch.
    /// Both threads end when the gate is dropped.
    pub fn start_background(self: &Arc<Self>) {
        if self.upstream.is_none() || self.relay.is_none() {
            return;
        }
        let weak: Weak<Gate> = Arc::downgrade(self);
        let wake = self.wake.clone();
        let checker = std::thread::Builder::new()
            .name("beastquest-privacy-check".into())
            .spawn(move || check_loop(weak, wake));
        let weak: Weak<Gate> = Arc::downgrade(self);
        let wake = self.wake.clone();
        let interfaces = self.interfaces.clone();
        let poll = self.network_poll;
        let watcher = std::thread::Builder::new()
            .name("beastquest-network-watch".into())
            .spawn(move || {
                let mut last = interfaces();
                while !wake.sleep(poll) {
                    let now = interfaces();
                    if now != last {
                        last = now;
                        let Some(gate) = weak.upgrade() else { return };
                        gate.network_changed();
                    }
                }
            });
        if let Some(e) = checker.err().or(watcher.err()) {
            tracing::error!("Could not start the privacy check threads: {e}");
            if let Some(relay) = &self.relay {
                relay.close_all();
            }
            let mut status = self.lock_status();
            status.phase = Phase::Blocked;
            status.reason = Some(format!("BeastQuest could not start its address check ({e}). Restart BeastQuest."));
            status.needs_restart = true;
        }
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.wake.set(|f| f.stopped = true);
    }
}

/// The checker thread: check, then wait for the timer or a request, as the module notes say.
fn check_loop(weak: Weak<Gate>, wake: Arc<Wake>) {
    let mut run = true;
    let mut retry_wait: Option<Duration> = None;
    loop {
        let Some(gate) = weak.upgrade() else { return };
        if run {
            gate.check_now();
        }
        let status = gate.status();
        let leak_blocked = status.phase == Phase::Blocked && status.kind == Some(BlockKind::Leak);
        // How long until the next timed check; `None` waits for Retry.
        let wait = if status.needs_restart || leak_blocked {
            None
        } else if status.phase == Phase::Blocked {
            let next = retry_wait.map_or(gate.retry_start, |w| (w * 2).min(gate.recheck_interval().max(gate.retry_start)));
            retry_wait = Some(next);
            gate.lock_status().next_retry = Some(SystemTime::now() + next);
            Some(next)
        } else {
            retry_wait = None;
            Some(gate.recheck_interval())
        };
        drop(gate);

        let deadline = wait.map(|w| Instant::now() + w);
        let (flags, timed_out) = loop {
            // Wake at least once a second to notice a dropped gate.
            let slice = deadline.map_or(Duration::from_secs(1), |d| {
                d.saturating_duration_since(Instant::now()).min(Duration::from_secs(1))
            });
            let flags = wake.wait_request(slice);
            if flags.stopped {
                return;
            }
            if flags.user || flags.event {
                break (flags, false);
            }
            if weak.strong_count() == 0 {
                return;
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                break (flags, true);
            }
        };
        let Some(gate) = weak.upgrade() else { return };
        let leak_blocked = gate.phase() == Phase::Blocked && gate.lock_status().kind == Some(BlockKind::Leak);
        run = flags.user || (!leak_blocked && (flags.event || timed_out));
    }
}
