//! BeastQuest: the address checks, and the verdict they lead to.
//!
//! One check asks plain-IP services (never a game host) which address they see:
//!
//! - through the proxy, once over IPv4 and once over IPv6 ([`check_outbound`], which takes the
//!   proxy as a required argument): what the game would be seen from;
//! - directly, without the proxy ([`check_direct`]), once per family: this Mac's own address
//!   right now. These are the only requests BeastQuest makes on purpose outside the proxy. They
//!   go to a different service than the proxied ones and never to the game, and they let the
//!   verdict rest on a live comparison instead of a recorded file that may be out of date.
//!
//! No request carries a User-Agent, cookie or referer, and none follows a redirect.
//! [`decide`] lets the game through only when every address family that works through the
//! proxy is confirmed different from this Mac's live address; anything it can't confirm blocks.

use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use reqwest::Url;

/// What the proxy's exit looks like, over IPv4 and over IPv6 (these names have only an A or
/// only an AAAA record, so each answers in one family) ...
/// Each address ends in `/`: the compiler packs texts back to back, and the release audit must
/// see where the name ends.
pub const DEFAULT_CHECK_URL: &str = "https://api.ipify.org/";
pub const DEFAULT_CHECK_URL_V6: &str = "https://api6.ipify.org/";
/// ... and what this Mac's own connection looks like: a different service on purpose, so no
/// one service sees both addresses side by side.
pub const DEFAULT_DIRECT_URL: &str = "https://ipv4.icanhazip.com/";
pub const DEFAULT_DIRECT_URL_V6: &str = "https://ipv6.icanhazip.com/";

/// How long one probe may take. The probes of one check run at the same time.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(12);

/// A bare IPv6 home address stands for this whole block. A home connection gets a block (a /56
/// is common, some ISPs give a /48 or a /64) and macOS rotates addresses inside it, so an
/// exact match would miss a leak.
pub const HOME_V6_PREFIX: u8 = 56;

/// Domains a check address may never use: the game's own hosts.
const GAME_DOMAINS: &[&str] = &["aq.com", "aqworlds.com", "artix.com", "battleon.com"];

/// The longest answer read from a service. An IPv6 address is at most 45 characters.
const MAX_ANSWER_BYTES: u64 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    V4,
    V6,
}

impl Family {
    pub fn name(self) -> &'static str {
        match self {
            Family::V4 => "IPv4",
            Family::V6 => "IPv6",
        }
    }

    fn matches(self, ip: &IpAddr) -> bool {
        matches!((self, ip), (Family::V4, IpAddr::V4(_)) | (Family::V6, IpAddr::V6(_)))
    }
}

/// Checks a check-service URL: https, with a host that is not one of the game's. A plain http
/// answer can be rewritten on its way, so only the tests' local servers may use it.
pub fn parse_check_url(raw: &str) -> Result<Url, String> {
    parse_check_url_with(raw, cfg!(test))
}

pub(super) fn parse_check_url_with(raw: &str, allow_http: bool) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|e| format!("Not a URL: {e}"))?;
    match url.scheme() {
        "https" => {}
        "http" if allow_http => {}
        other => return Err(format!("A check address must start with https:// (got {other}://).")),
    }
    let Some(host) = url.host_str() else {
        return Err("A check address needs a host.".into());
    };
    let host = host.to_ascii_lowercase();
    if GAME_DOMAINS
        .iter()
        .any(|game| host == *game || host.ends_with(&format!(".{game}")))
    {
        return Err(format!("A check address can't be a game host ({host})."));
    }
    Ok(url)
}

/// A reqwest client that sends everything through `proxy`. Every BeastQuest HTTP client is
/// built here, so none can be built without the proxy when one is in use: with a proxy, the
/// client has no direct route (reqwest turns off system proxy settings when one is given, and a
/// proxy that fails to parse is an error, never a fallback). `None` is a direct client, used
/// only when the gate is `Direct` and by [`check_direct`].
pub fn client_builder(proxy: Option<&Url>) -> Result<reqwest::blocking::ClientBuilder, String> {
    let builder = reqwest::blocking::Client::builder();
    match proxy {
        Some(url) => {
            let proxy = reqwest::Proxy::all(url.as_str()).map_err(|e| format!("Proxy error: {e}"))?;
            Ok(builder.proxy(proxy))
        }
        None => Ok(builder),
    }
}

/// Why a probe failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeError {
    /// No connection to the service was made. Through the proxy this means the proxy refused or
    /// could not reach it, so nothing leaves that way.
    NoConnection(String),
    /// Anything else: a timeout after connecting, an HTTP error, an answer that isn't an IP.
    Failed(String),
}

impl ProbeError {
    pub fn text(&self) -> &str {
        match self {
            ProbeError::NoConnection(s) | ProbeError::Failed(s) => s,
        }
    }
}

fn quiet_client(proxy: Option<&Url>, timeout: Duration) -> Result<reqwest::blocking::Client, ProbeError> {
    let builder = match proxy {
        Some(_) => client_builder(proxy).map_err(ProbeError::Failed)?,
        // Not even the system proxy settings: a direct probe must see this Mac's own address.
        None => client_builder(None).map_err(ProbeError::Failed)?.no_proxy(),
    };
    builder
        .timeout(timeout)
        .connect_timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .build()
        .map_err(|e| ProbeError::Failed(format!("could not set up the check: {e}")))
}

fn probe(client: reqwest::blocking::Client, endpoint: &Url, family: Family) -> Result<IpAddr, ProbeError> {
    let response = client.get(endpoint.clone()).send().map_err(|e| {
        // A timeout is never "no connection": a slow or blackholed route is not a proxy that
        // refuses to carry this address family, so nothing may be concluded from it.
        if e.is_timeout() {
            ProbeError::Failed("it timed out".into())
        } else if e.is_connect() {
            ProbeError::NoConnection("could not connect".into())
        } else {
            ProbeError::Failed(format!("the request failed: {e}"))
        }
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(ProbeError::Failed(format!(
            "the check address answered with HTTP {}",
            status.as_u16()
        )));
    }
    let mut body = String::new();
    response
        .take(MAX_ANSWER_BYTES)
        .read_to_string(&mut body)
        .map_err(|e| ProbeError::Failed(format!("could not read the answer: {e}")))?;
    let text = body.trim();
    let ip = text.parse::<IpAddr>().map_err(|_| {
        ProbeError::Failed(format!(
            "the check address did not answer with an IP address (got {:?})",
            shorten(text)
        ))
    })?;
    if !family.matches(&ip) {
        return Err(ProbeError::Failed(format!(
            "the {} check address answered with {ip}, which is not an {} address",
            family.name(),
            family.name()
        )));
    }
    Ok(ip)
}

/// Asks `endpoint`, through `proxy`, which `family` address it sees. Blocking.
pub fn check_outbound(proxy: &Url, endpoint: &Url, family: Family, timeout: Duration) -> Result<IpAddr, ProbeError> {
    probe(quiet_client(Some(proxy), timeout)?, endpoint, family)
}

/// Asks `endpoint`, without any proxy, which `family` address this Mac has right now. Blocking.
/// Only for plain-IP services: [`parse_check_url`] refuses game hosts.
pub fn check_direct(endpoint: &Url, family: Family, timeout: Duration) -> Result<IpAddr, ProbeError> {
    probe(quiet_client(None, timeout)?, endpoint, family)
}

fn shorten(text: &str) -> String {
    text.chars().take(40).collect()
}

/// A home address or block: `203.0.113.7`, `203.0.113.0/24`, `2001:db8:1:200::/56`. A bare
/// IPv4 address is that one address; a bare IPv6 address stands for its /56.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomePrefix {
    pub addr: IpAddr,
    pub len: u8,
}

impl HomePrefix {
    pub fn single(ip: IpAddr) -> Self {
        match ip {
            IpAddr::V4(_) => Self { addr: ip, len: 32 },
            IpAddr::V6(_) => Self { addr: ip, len: HOME_V6_PREFIX },
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let (addr, len) = match text.split_once('/') {
            Some((addr, len)) => (addr.trim().parse::<IpAddr>().ok()?, Some(len.trim().parse::<u8>().ok()?)),
            None => (text.parse::<IpAddr>().ok()?, None),
        };
        let max = if addr.is_ipv4() { 32 } else { 128 };
        match len {
            Some(len) if len == 0 || len > max => None,
            Some(len) => Some(Self { addr, len }),
            None => Some(Self::single(addr)),
        }
    }

    pub fn contains(&self, ip: &IpAddr) -> bool {
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX.checked_shl(32 - u32::from(self.len)).unwrap_or(0);
                (u32::from(net) & mask) == (u32::from(*ip) & mask)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX.checked_shl(128 - u32::from(self.len)).unwrap_or(0);
                (u128::from(net) & mask) == (u128::from(*ip) & mask)
            }
            _ => false,
        }
    }
}

impl std::fmt::Display for HomePrefix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let full = if self.addr.is_ipv4() { 32 } else { 128 };
        if self.len == full {
            write!(f, "{}", self.addr)
        } else {
            write!(f, "{}/{}", self.addr, self.len)
        }
    }
}

/// Global IPv6 addresses (2000::/3) among `addrs`. macOS does not translate IPv6, so these sit
/// inside the home connection's IPv6 block.
pub fn global_v6(addrs: &[IpAddr]) -> Vec<Ipv6Addr> {
    let mut out: Vec<Ipv6Addr> = addrs
        .iter()
        .filter_map(|ip| match ip {
            IpAddr::V6(v6) if (v6.segments()[0] & 0xe000) == 0x2000 => Some(*v6),
            _ => None,
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The addresses on this Mac's network interfaces, sorted. A change means the network changed.
#[cfg(unix)]
pub fn interface_addresses() -> Vec<IpAddr> {
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs allocates a list into `head`, freed below with freeifaddrs.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return out;
    }
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: `cur` is a node of the list getifaddrs returned, which is not freed yet.
        let ifa = unsafe { &*cur };
        let addr = ifa.ifa_addr;
        if !addr.is_null() {
            // SAFETY: `addr` points to a sockaddr whose family says which struct it is.
            let family = i32::from(unsafe { (*addr).sa_family });
            if family == libc::AF_INET {
                // SAFETY: an AF_INET sockaddr is a sockaddr_in.
                let sin = unsafe { &*(addr as *const libc::sockaddr_in) };
                out.push(IpAddr::V4(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr))));
            } else if family == libc::AF_INET6 {
                // SAFETY: an AF_INET6 sockaddr is a sockaddr_in6.
                let sin6 = unsafe { &*(addr as *const libc::sockaddr_in6) };
                out.push(IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr)));
            }
        }
        cur = ifa.ifa_next;
    }
    // SAFETY: `head` came from getifaddrs and is freed once.
    unsafe { libc::freeifaddrs(head) };
    out.sort_unstable();
    out.dedup();
    out
}

/// Without a way to list interfaces, no change is ever seen and no local IPv6 is known (an
/// IPv6 path through the proxy then needs the live probe or a recorded block to pass).
#[cfg(not(unix))]
pub fn interface_addresses() -> Vec<IpAddr> {
    Vec::new()
}

/// Everything one check learned.
#[derive(Clone, Debug)]
pub struct Probes {
    /// What the IPv4 service saw through the proxy.
    pub proxied_v4: Result<IpAddr, ProbeError>,
    /// What the IPv6 service saw through the proxy. `NoConnection` means the proxy has no IPv6
    /// path, so nothing can leave over IPv6.
    pub proxied_v6: Result<IpAddr, ProbeError>,
    /// This Mac's own addresses right now (a different service, without the proxy).
    pub direct_v4: Result<IpAddr, ProbeError>,
    pub direct_v6: Result<IpAddr, ProbeError>,
    /// Global IPv6 addresses on this Mac's interfaces.
    pub local_v6: Vec<Ipv6Addr>,
}

/// Why the game is blocked, which decides how the block clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    /// The proxy showed a home address. Only Retry (or Check now) checks again.
    Leak,
    /// The check could not confirm a difference (a probe failed, nothing to compare with).
    /// Checked again on its own, with a growing wait.
    Unconfirmed,
}

/// What a check decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Every address family that works through the proxy shows an address that differs from
    /// this Mac's live address (and from every recorded home block).
    Safe { v4: IpAddr, v6: Option<IpAddr> },
    /// The game must not connect.
    Blocked {
        reason: String,
        kind: BlockKind,
        /// The addresses seen through the proxy, when the probes got any.
        outbound: Vec<IpAddr>,
    },
}

impl Verdict {
    pub fn is_safe(&self) -> bool {
        matches!(self, Verdict::Safe { .. })
    }

    pub fn kind(&self) -> Option<BlockKind> {
        match self {
            Verdict::Safe { .. } => None,
            Verdict::Blocked { kind, .. } => Some(*kind),
        }
    }
}

/// Decides from one check's probes and the recorded home blocks. Anything short of a confirmed
/// difference from a live home address blocks. The recorded list adds reasons to block, and is
/// one of the ways an IPv6 path can be compared; it is never enough on its own for IPv4.
pub fn decide(probes: &Probes, recorded: &[HomePrefix]) -> Verdict {
    let mut outbound = Vec::new();
    outbound.extend(probes.proxied_v4.as_ref().ok().copied());
    outbound.extend(probes.proxied_v6.as_ref().ok().copied());
    let block = |kind: BlockKind, reason: String| Verdict::Blocked {
        reason,
        kind,
        outbound: outbound.clone(),
    };

    // IPv4 must work through the proxy and differ from this Mac's live address.
    let v4 = match &probes.proxied_v4 {
        Ok(ip) => *ip,
        Err(ProbeError::NoConnection(_)) => {
            return block(
                BlockKind::Unconfirmed,
                "The address check could not connect through the proxy. Is the proxy running?".into(),
            );
        }
        Err(ProbeError::Failed(e)) => {
            return block(
                BlockKind::Unconfirmed,
                format!("The address check through the proxy could not finish: {e}."),
            );
        }
    };
    if let Some(home) = recorded.iter().find(|home| home.contains(&v4)) {
        return block(
            BlockKind::Leak,
            format!("The proxy sends traffic out from {v4}, which is your recorded home address ({home})."),
        );
    }
    match &probes.direct_v4 {
        Ok(own) if *own == v4 => {
            return block(
                BlockKind::Leak,
                format!(
                    "The proxy sends traffic out from {v4}, the same address this Mac has without \
                     it. Either the route is leaking or a VPN covers the whole Mac; BeastQuest \
                     can't tell which, so the game stays blocked."
                ),
            );
        }
        Ok(_) => {}
        Err(e) => {
            return block(
                BlockKind::Unconfirmed,
                format!(
                    "BeastQuest could not learn this Mac's own address to compare with the proxy's \
                     ({}), so it can't confirm your home address is hidden.",
                    e.text()
                ),
            );
        }
    }

    // IPv6: if the proxy carries it, it must sit outside every live and recorded home block.
    let v6 = match &probes.proxied_v6 {
        Err(ProbeError::NoConnection(_)) => None,
        Err(ProbeError::Failed(e)) => {
            return block(
                BlockKind::Unconfirmed,
                format!("The IPv6 check through the proxy could not finish: {e}."),
            );
        }
        Ok(ip) => {
            let mut live: Vec<HomePrefix> = probes
                .local_v6
                .iter()
                .map(|v6| HomePrefix::single(IpAddr::V6(*v6)))
                .collect();
            if let Ok(own) = probes.direct_v6 {
                live.push(HomePrefix::single(own));
            }
            if let Some(home) = live.iter().chain(recorded).find(|home| home.contains(ip)) {
                return block(
                    BlockKind::Leak,
                    format!("The proxy sends IPv6 traffic out from {ip}, inside your home network ({home})."),
                );
            }
            let comparable = !live.is_empty() || recorded.iter().any(|home| home.addr.is_ipv6());
            if !comparable {
                return block(
                    BlockKind::Unconfirmed,
                    format!(
                        "The proxy carries IPv6 ({ip}), but BeastQuest found no home IPv6 address \
                         to compare it with, so it can't confirm the game would be hidden."
                    ),
                );
            }
            Some(*ip)
        }
    };
    Verdict::Safe { v4, v6 }
}

/// Reads home blocks: one per line; blank lines and lines starting with `#` are skipped. Any
/// other line that isn't an address or block is an error, so a damaged file never reads as
/// "no home".
pub fn parse_home_addresses(text: &str) -> Result<Vec<HomePrefix>, String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let prefix = HomePrefix::parse(line).ok_or_else(|| {
            format!(
                "the home address file has a line that isn't an IP address or block: {:?}",
                shorten(line)
            )
        })?;
        if !out.contains(&prefix) {
            out.push(prefix);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    /// A proxy that accepts and then says nothing: the route is slow or blackholed, which proves
    /// nothing about what it can carry.
    #[test]
    fn a_connect_that_times_out_is_not_a_proxy_refusing_to_carry() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = format!("socks5h://{}", silent.local_addr().unwrap());
        let client = reqwest::blocking::Client::builder()
            .proxy(reqwest::Proxy::all(proxy).unwrap())
            .connect_timeout(std::time::Duration::from_millis(300))
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        let got = probe(client, &Url::parse("https://check.invalid/").unwrap(), Family::V6);
        assert!(matches!(got, Err(ProbeError::Failed(_))), "a timeout was read as no connection");
    }
}
