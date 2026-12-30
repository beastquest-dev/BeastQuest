mod cache;
mod fetch;

pub use crate::backends::navigator::cache::{CacheStats, HttpCache};
use crate::backends::navigator::cache::{CacheWriter, Policy};
use crate::backends::navigator::fetch::{Download, RETRIES, RETRY_DELAY, Response, ResponseBody};
use crate::content::PlayingContent;
use async_channel::{Receiver, Sender, TryRecvError};
use async_io::Timer;
use futures_lite::FutureExt;
use reqwest::{Proxy, cookie, header};
use ruffle_core::backend::navigator::{
    ErrorResponse, NavigationMethod, NavigatorBackend, OwnedFuture, Request, SocketMode,
    SuccessResponse, async_return, create_fetch_error, get_encoding,
};
use ruffle_core::indexmap::IndexMap;
use ruffle_core::loader::Error;
use ruffle_core::socket::{ConnectionState, SocketAction, SocketHandle};
use std::collections::HashSet;
use std::fs::File;
use std::future::Future;
use std::io;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tracing::warn;
use url::{ParseError, Url};

// Turu: TCP keepalive parameters for connected game sockets.
// 60 s idle stays well below 5-15 min mobile carrier/router NAT idle timeouts while halving idle
// radio wakeups compared to 30 s. With 8 retries x 15 s interval, the kernel tolerates 180 s
// (3 min) of silence before aborting with ETIMEDOUT, surviving brief OEM background cgroup
// freeze / firewall windows on Android without dropping live game sockets.
const TCP_KEEPALIVE_TIME: Duration = Duration::from_secs(60);
const TCP_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
#[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
const TCP_KEEPALIVE_RETRIES: u32 = 8;

// Turu: configure TCP keepalive on connected game sockets.
fn configure_tcp_keepalive(sock: socket2::SockRef<'_>) -> io::Result<()> {
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(TCP_KEEPALIVE_TIME)
        .with_interval(TCP_KEEPALIVE_INTERVAL);
    #[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
    let keepalive = keepalive.with_retries(TCP_KEEPALIVE_RETRIES);
    sock.set_tcp_keepalive(&keepalive)
}

pub trait NavigatorInterface: Clone + Send + 'static {
    fn navigate_to_website(&self, url: Url);

    fn open_file(&self, path: &Path) -> impl std::future::Future<Output = io::Result<File>> + Send;

    fn confirm_socket(
        &self,
        host: &str,
        port: u16,
    ) -> impl std::future::Future<Output = bool> + Send;
}

pub trait FutureSpawner<Err> {
    fn spawn(&self, future: OwnedFuture<(), Err>);
}

/// Implementation of `NavigatorBackend` for non-web environments that can call
/// out to a web browser.
pub struct ExternalNavigatorBackend<F: FutureSpawner<Error>, I: NavigatorInterface> {
    /// Sink for tasks sent to us through `spawn_future`.
    future_spawner: F,

    /// The url to use for all relative fetches.
    base_url: Url,

    // Client to use for network requests
    client: Option<Rc<reqwest::Client>>,

    socket_allowed: HashSet<String>,

    socket_mode: SocketMode,

    upgrade_to_https: bool,

    content: Rc<PlayingContent>,

    interface: I,

    /// AQW build: the disk cache for cacheable downloads (see `cache.rs`); `None`: every
    /// request goes to the network, as in Ruffle.
    http_cache: Option<Arc<HttpCache>>,

    /// BeastQuest: a `socks5://` or `socks5h://` proxy that game sockets tunnel through.
    /// When set, sockets never fall back to a direct connection.
    socket_proxy: Option<Url>,

    /// BeastQuest: a proxy is configured but it isn't SOCKS5, so sockets must not connect.
    socket_blocked: bool,

    /// BeastQuest: what `client` was built from, to build it again with other rules.
    client_setup: ClientSetup,

    /// BeastQuest: set when the movie may only reach public addresses.
    public_only: Option<PublicAddresses>,
}

/// BeastQuest: whether `ip` is an address on the internet: not this computer, not the
/// network it is on, and not an IPv6 spelling of one of those.
fn is_public_address(ip: IpAddr) -> bool {
    fn v4(ip: Ipv4Addr) -> bool {
        let [a, b, ..] = ip.octets();
        !(a == 0
            || ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || ip.is_broadcast()
            || ip.is_multicast()
            // Shared address space (RFC 6598): carrier and private overlay networks.
            || (a == 100 && (64..128).contains(&b)))
    }
    fn v6(ip: Ipv6Addr) -> bool {
        let s = ip.segments();
        let embedded = |hi: u16, lo: u16| {
            let ([a, b], [c, d]) = (hi.to_be_bytes(), lo.to_be_bytes());
            v4(Ipv4Addr::new(a, b, c, d))
        };
        match s {
            // `::`, `::1` and the old IPv4-compatible form.
            [0, 0, 0, 0, 0, 0, _, _] => s[6] != 0 && embedded(s[6], s[7]),
            // IPv4-mapped, and the same address in its translated form.
            [0, 0, 0, 0, 0, 0xffff, hi, lo] | [0, 0, 0, 0, 0xffff, 0, hi, lo] => embedded(hi, lo),
            // NAT64: how an IPv6-only network reaches IPv4 servers.
            [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => embedded(hi, lo),
            [0x64, 0xff9b, 1, ..] => false,
            // 6to4.
            [0x2002, hi, lo, ..] => embedded(hi, lo),
            // Unique local, link-local, site-local and multicast.
            [first, ..] => {
                first & 0xfe00 != 0xfc00
                    && first & 0xffc0 != 0xfe80
                    && first & 0xffc0 != 0xfec0
                    && first & 0xff00 != 0xff00
            }
        }
    }
    match ip {
        IpAddr::V4(ip) => v4(ip),
        IpAddr::V6(ip) => v6(ip),
    }
}

/// BeastQuest: looks a name up once and hands out only its public addresses, so what was
/// checked is what gets connected to.
#[derive(Clone)]
struct PublicAddresses {
    lookup: Arc<dyn Fn(&str) -> io::Result<Vec<IpAddr>> + Send + Sync>,
    is_public: fn(IpAddr) -> bool,
}

impl Default for PublicAddresses {
    fn default() -> Self {
        Self {
            lookup: Arc::new(|host| {
                Ok((host, 0).to_socket_addrs()?.map(|addr| addr.ip()).collect())
            }),
            is_public: is_public_address,
        }
    }
}

impl PublicAddresses {
    fn refused(host: &str) -> io::Error {
        io::Error::new(
            ErrorKind::PermissionDenied,
            format!("{host} is on this computer or its network"),
        )
    }

    /// Checks what the host's own spelling tells, without looking anything up.
    fn check_host(&self, host: &str) -> io::Result<()> {
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        // An IPv6 zone (`%en0`) only makes sense on the local network.
        let bare = bare.split_once('%').map_or(bare, |(address, _)| address);
        let allowed = match bare.parse::<IpAddr>() {
            Ok(ip) => (self.is_public)(ip),
            // This also reads the short, octal and hexadecimal spellings of an IPv4 address.
            Err(_) => match url::Host::parse(host) {
                Ok(url::Host::Ipv4(ip)) => (self.is_public)(ip.into()),
                Ok(url::Host::Ipv6(ip)) => (self.is_public)(ip.into()),
                Ok(url::Host::Domain(name)) => {
                    let name = name.trim_end_matches('.');
                    name != "localhost" && !name.ends_with(".localhost")
                }
                Err(_) => false,
            },
        };
        if allowed {
            Ok(())
        } else {
            Err(Self::refused(host))
        }
    }

    /// Looks `host` up, once, and returns its public addresses.
    async fn resolve(&self, host: String) -> io::Result<Vec<IpAddr>> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut addresses = (this.lookup)(&host)?;
            addresses.retain(|ip| (this.is_public)(*ip));
            if addresses.is_empty() {
                return Err(Self::refused(&host));
            }
            Ok(addresses)
        })
        .await
        .map_err(io::Error::other)?
    }
}

impl reqwest::dns::Resolve for PublicAddresses {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let this = self.clone();
        Box::pin(async move {
            let addresses = PublicAddresses::resolve(&this, name.as_str().to_string()).await?;
            let addresses = addresses.into_iter().map(|ip| SocketAddr::new(ip, 0));
            Ok(Box::new(addresses) as reqwest::dns::Addrs)
        })
    }
}

/// BeastQuest: what the web client is built from.
#[derive(Clone)]
struct ClientSetup {
    base_url: Url,
    referer: Option<Url>,
    cookie: Option<String>,
    proxy: Option<Url>,
}

impl ClientSetup {
    fn build(&self, public_only: Option<&PublicAddresses>) -> Option<Rc<reqwest::Client>> {
        let mut builder = reqwest::ClientBuilder::new()
            .connect_timeout(std::time::Duration::from_secs(15))
            .read_timeout(std::time::Duration::from_secs(30))
            .cookie_store(true)
            .user_agent(concat!(
                "Ruffle/",
                env!("CARGO_PKG_VERSION"),
                " (https://ruffle.rs)"
            ));

        if let Some(referer) = &self.referer {
            let mut headers = header::HeaderMap::new();
            headers.insert(header::REFERER, referer.to_string().parse().unwrap());
            builder = builder.default_headers(headers);
        }

        if let Some(cookie) = &self.cookie {
            let cookie_jar = cookie::Jar::default();
            cookie_jar.add_cookie_str(cookie, &self.base_url);
            let cookie_store = std::sync::Arc::new(cookie_jar);
            builder = builder.cookie_provider(cookie_store)
        }

        if let Some(public) = public_only {
            let hops = public.clone();
            builder = builder.redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if let Err(e) = hops.check_host(attempt.url().host_str().unwrap_or_default()) {
                    return attempt.error(e);
                }
                reqwest::redirect::Policy::default().redirect(attempt)
            }));
            if self.proxy.is_none() {
                // The client looks names up itself only when it connects directly: a proxy
                // from the system settings would do its own, unchecked lookup.
                builder = builder.no_proxy().dns_resolver(Arc::new(public.clone()));
            }
        }

        let mut proxy_failed = false;
        if let Some(proxy) = &self.proxy {
            match Proxy::all(proxy.clone()) {
                Ok(proxy) => {
                    builder = builder.proxy(proxy);
                }
                Err(e) => {
                    proxy_failed = true;
                    tracing::error!(
                        "Couldn't configure the proxy at {}: {e}; web requests are disabled",
                        proxy.host_str().unwrap_or("?")
                    )
                }
            }
        }

        let client = if proxy_failed {
            None
        } else {
            builder.build().ok()
        };
        client.map(Rc::new)
    }
}

/// BeastQuest: `%XX`-decodes a URL username or password (the `url` crate hands them back
/// percent-encoded).
fn percent_decode(raw: &str) -> Vec<u8> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// BeastQuest: the addresses a socket with no proxy connects to: the ones that were checked,
/// when only public addresses are allowed.
async fn direct_addresses(
    public_only: Option<PublicAddresses>,
    host: &str,
    port: u16,
) -> io::Result<Vec<SocketAddr>> {
    let Some(public) = public_only else {
        return Ok(tokio::net::lookup_host((host, port)).await?.collect());
    };
    let addresses = public.resolve(host.to_string()).await?;
    Ok(addresses
        .into_iter()
        .map(|ip| SocketAddr::new(ip, port))
        .collect())
}

/// BeastQuest: opens a TCP connection to `host:port`, through a SOCKS5 proxy when one is set
/// (RFC 1928 CONNECT with the host name, so DNS resolves at the proxy; RFC 1929
/// username/password when the URL carries them).
async fn connect_tcp(
    proxy: Option<Url>,
    blocked: bool,
    public_only: Option<PublicAddresses>,
    host: &str,
    port: u16,
) -> io::Result<TcpStream> {
    if let Some(public) = &public_only {
        public.check_host(host)?;
    }
    if blocked {
        return Err(io::Error::other(
            "a proxy is set but it is not SOCKS5, so the socket is blocked",
        ));
    }
    let Some(proxy) = proxy else {
        return TcpStream::connect(&direct_addresses(public_only, host, port).await?[..]).await;
    };
    let fail = |msg: &str| io::Error::other(format!("SOCKS5 proxy: {msg}"));
    let proxy_host = proxy.host_str().ok_or_else(|| fail("no host"))?;
    let proxy_host = proxy_host.trim_start_matches('[').trim_end_matches(']');
    let proxy_port = proxy.port().unwrap_or(1080);
    let mut stream = TcpStream::connect((proxy_host, proxy_port)).await?;

    let user = percent_decode(proxy.username());
    let pass = percent_decode(proxy.password().unwrap_or(""));
    let use_auth = !user.is_empty();
    let method = if use_auth { 0x02 } else { 0x00 };
    stream.write_all(&[0x05, 0x01, method]).await?;
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply).await?;
    if reply[0] != 0x05 || reply[1] != method {
        return Err(fail("proxy refused the auth method"));
    }
    if use_auth {
        if user.len() > 255 || pass.len() > 255 {
            return Err(fail("username or password too long"));
        }
        let mut auth = vec![0x01, user.len() as u8];
        auth.extend_from_slice(&user);
        auth.push(pass.len() as u8);
        auth.extend_from_slice(&pass);
        stream.write_all(&auth).await?;
        stream.read_exact(&mut reply).await?;
        if reply[0] != 0x01 || reply[1] != 0x00 {
            return Err(fail("login rejected"));
        }
    }

    if host.len() > 255 {
        return Err(fail("host name too long"));
    }
    let mut req = vec![0x05, 0x01, 0x00, 0x03, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req).await?;
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != 0x05 {
        return Err(fail("bad reply"));
    }
    if head[1] != 0x00 {
        return Err(fail(&format!("connect refused (code {})", head[1])));
    }
    let addr_len = match head[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await?;
            len[0] as usize
        }
        _ => return Err(fail("bad reply")),
    };
    let mut rest = vec![0u8; addr_len + 2];
    stream.read_exact(&mut rest).await?;
    Ok(stream)
}

impl<F: FutureSpawner<Error>, I: NavigatorInterface> ExternalNavigatorBackend<F, I> {
    /// Construct a navigator backend with fetch and async capability.
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        mut base_url: Url,
        referer: Option<Url>,
        cookie: Option<String>,
        future_spawner: F,
        proxy: Option<Url>,
        upgrade_to_https: bool,
        socket_allowed: HashSet<String>,
        socket_mode: SocketMode,
        content: Rc<PlayingContent>,
        interface: I,
    ) -> Self {
        // BeastQuest: a configured proxy is all-or-nothing. Sockets only speak SOCKS5, so any
        // other scheme blocks them instead of letting them connect directly, and a proxy the
        // web client can't use leaves no web client at all.
        let mut proxy = proxy;
        if let Some(p) = proxy.as_mut()
            && p.scheme() == "socks5"
        {
            // Resolve names at the proxy, never with the local resolver.
            let _ = p.set_scheme("socks5h");
        }
        let socket_proxy = proxy.clone().filter(|p| p.scheme() == "socks5h");
        let socket_blocked = proxy.is_some() && socket_proxy.is_none();
        let client_setup = ClientSetup {
            base_url: base_url.clone(),
            referer,
            cookie,
            proxy,
        };
        let client = client_setup.build(None);

        // Force replace the last segment with empty. //

        if let Ok(mut base_url) = base_url.path_segments_mut() {
            base_url.pop().pop_if_empty().push("");
        }

        Self {
            future_spawner,
            client,
            base_url,
            upgrade_to_https,
            socket_allowed,
            socket_mode,
            content,
            interface,
            http_cache: None,
            socket_proxy,
            socket_blocked,
            client_setup,
            public_only: None,
        }
    }

    /// BeastQuest: the movie may only reach public addresses, with its sockets and its web
    /// requests: not this computer and not the network it is on. A configured proxy is our
    /// own connection and may be anywhere; names are then left to the proxy.
    pub fn with_public_addresses_only(self) -> Self {
        self.with_public_addresses(PublicAddresses::default())
    }

    fn with_public_addresses(mut self, public: PublicAddresses) -> Self {
        self.client = self.client_setup.build(Some(&public));
        self.public_only = Some(public);
        self
    }

    /// AQW build: answers cacheable downloads from `cache`, and keeps them there.
    pub fn with_http_cache(mut self, cache: Option<Arc<HttpCache>>) -> Self {
        self.http_cache = cache;
        self
    }
}

impl<F: FutureSpawner<Error> + 'static, I: NavigatorInterface> NavigatorBackend
    for ExternalNavigatorBackend<F, I>
{
    fn navigate_to_url(
        &self,
        url: &str,
        _target: &str,
        vars_method: Option<(NavigationMethod, IndexMap<String, String>)>,
    ) {
        //TODO: Should we return a result for failed opens? Does Flash care?

        //NOTE: Flash desktop players / projectors ignore the window parameter,
        //      unless it's a `_layer`, and we shouldn't handle that anyway.
        let mut parsed_url = match self.resolve_url(url) {
            Ok(parsed_url) => parsed_url,
            Err(e) => {
                tracing::error!(
                    "Could not parse URL because of {}, the corrupt URL was: {}",
                    e,
                    url
                );
                return;
            }
        };

        let modified_url = match vars_method {
            Some((_, query_pairs)) if !query_pairs.is_empty() => {
                {
                    //lifetime limiter because we don't have NLL yet
                    let mut modifier = parsed_url.query_pairs_mut();

                    for (k, v) in query_pairs.iter() {
                        modifier.append_pair(k, v);
                    }
                }

                parsed_url
            }
            _ => parsed_url,
        };

        if modified_url.scheme() == "javascript" {
            tracing::warn!(
                "SWF tried to run a script on desktop, but javascript calls are not allowed"
            );
            return;
        }

        self.interface.navigate_to_website(modified_url);
    }

    fn fetch(&self, request: Request) -> OwnedFuture<Box<dyn SuccessResponse>, ErrorResponse> {
        // TODO: honor sandbox type (local-with-filesystem, local-with-network, remote, ...)
        let mut processed_url = match self.resolve_url(request.url()) {
            Ok(url) => url,
            Err(e) => {
                return async_return(Err(create_fetch_error(request.url(), e)));
            }
        };

        let client = self.client.clone();
        let public_only = self.public_only.clone();
        // AQW build: only a plain GET can be answered from the cache or kept in it.
        let http_cache = self.http_cache.clone().filter(|_| {
            request.method() == NavigationMethod::Get
                && request.body().is_none()
                && request.headers().is_empty()
        });

        match processed_url.scheme() {
            "file" => {
                let content = self.content.clone();
                let interface = self.interface.clone();
                Box::pin(async move {
                    // We send the original url (including query parameters)
                    // back to ruffle_core in the `Response`
                    let response_url = processed_url.clone();
                    // Flash supports query parameters with local urls.
                    // SwfMovie takes care of exposing those to ActionScript -
                    // when we actually load a filesystem url, strip them out.
                    processed_url.set_query(None);

                    let contents = content.get_local_file(&processed_url, interface).await;

                    let response: Box<dyn SuccessResponse> = Box::new(Response {
                        url: response_url.to_string(),
                        response_body: ResponseBody::File(contents),
                        text_encoding: None,
                        status: 0,
                        redirected: false,
                        cache: None,
                    });

                    Ok(response)
                })
            }
            _ => Box::pin(async move {
                let client = client.ok_or_else(|| ErrorResponse {
                    url: processed_url.to_string(),
                    error: Error::FetchError("Network unavailable".to_string()),
                })?;
                if let Some(public) = &public_only {
                    public
                        .check_host(processed_url.host_str().unwrap_or_default())
                        .map_err(|e| ErrorResponse {
                            url: processed_url.to_string(),
                            error: Error::FetchError(e.to_string()),
                        })?;
                }

                // AQW build: the disk cache. A fresh entry is the answer; a stale one (or one
                // fetched with another query string) is checked with the server below.
                let cached = match &http_cache {
                    Some(cache) => {
                        let (cache, url) = (cache.clone(), processed_url.clone());
                        spawn_tokio(async move {
                            tokio::task::spawn_blocking(move || cache.lookup(&url))
                                .await
                                .ok()
                                .flatten()
                        })
                        .await
                    }
                    None => None,
                };
                let from_cache = |entry: cache::Entry| -> Box<dyn SuccessResponse> {
                    Box::new(Response {
                        url: processed_url.to_string(),
                        text_encoding: get_encoding(&entry.meta.content_type),
                        response_body: ResponseBody::File(Ok(entry.body)),
                        status: 200,
                        redirected: false,
                        cache: None,
                    })
                };
                let cached = match (cached, &http_cache) {
                    (Some(entry), Some(cache)) if entry.meta.is_fresh(&processed_url) => {
                        cache.count_served(&entry, false);
                        return Ok(from_cache(entry));
                    }
                    (cached, _) => cached,
                };

                let build_request = |cached: Option<&cache::Entry>| {
                    let mut request_builder = match request.method() {
                        NavigationMethod::Get => client.get(processed_url.clone()),
                        NavigationMethod::Post => client.post(processed_url.clone()),
                    };
                    let (body_data, mime) = request.body().clone().unwrap_or_default();
                    for (name, val) in request.headers().iter() {
                        request_builder = request_builder.header(name, val);
                    }
                    if let Some(entry) = cached {
                        if !entry.meta.etag.is_empty() {
                            request_builder =
                                request_builder.header(header::IF_NONE_MATCH, &entry.meta.etag);
                        }
                        if !entry.meta.last_modified.is_empty() {
                            request_builder = request_builder
                                .header(header::IF_MODIFIED_SINCE, &entry.meta.last_modified);
                        }
                    }
                    request_builder
                        .header("Content-Type", &mime)
                        .body(body_data)
                };

                // AQW build (macOS): a DNS or connection hiccup while the game starts used to
                // leave the window blank until Mugetsu was restarted. Retry a GET once; POSTs
                // are not retried, as repeating them could repeat an action (e.g. a login).
                // What this uses up is no longer there for a download cut off later on.
                let is_get = request.method() == NavigationMethod::Get;
                let mut retries = RETRIES;
                let response = loop {
                    match spawn_tokio(build_request(cached.as_ref()).send()).await {
                        Err(e)
                            if cfg!(target_os = "macos")
                                && is_get
                                && retries == RETRIES
                                && e.is_connect() =>
                        {
                            retries -= 1;
                            tracing::warn!(
                                "Could not connect to {processed_url}: {e}; retrying once"
                            );
                            Timer::after(RETRY_DELAY).await;
                        }
                        response => break response,
                    }
                };

                // AQW build: with the network down, a cached file is better than none.
                let response = match (response, cached, &http_cache) {
                    (Err(e), Some(entry), Some(cache)) => {
                        tracing::warn!(
                            "Couldn't check {processed_url} with the server ({e}); using the cached file"
                        );
                        cache.count_served(&entry, true);
                        return Ok(from_cache(entry));
                    }
                    (Ok(response), Some(entry), Some(cache))
                        if response.status() == reqwest::StatusCode::NOT_MODIFIED =>
                    {
                        // Unchanged: fresh again, for this query string.
                        if let Some(policy) = Policy::of_revalidation(response.headers()) {
                            let (cache, url, meta) =
                                (cache.clone(), processed_url.clone(), entry.meta.clone());
                            tokio::task::spawn_blocking(move || {
                                cache.refresh(&url, &meta, &policy)
                            });
                        }
                        cache.count_served(&entry, true);
                        return Ok(from_cache(entry));
                    }
                    (response, _, _) => response,
                };

                let response = response.map_err(|e| {
                    let inner = if e.is_connect() {
                        Error::InvalidDomain(processed_url.to_string())
                    } else {
                        Error::FetchError(e.to_string())
                    };
                    ErrorResponse {
                        url: processed_url.to_string(),
                        error: inner,
                    }
                })?;

                let url = response.url().to_string();
                let text_encoding = response
                    .headers()
                    .get("Content-Type")
                    .and_then(|content_type| content_type.to_str().ok())
                    .and_then(get_encoding);
                let status = response.status().as_u16();
                let redirected = *response.url() != processed_url;
                if !response.status().is_success() {
                    let error = Error::HttpNotOk(
                        format!("Got {}", response.status()),
                        status,
                        redirected,
                        response.content_length().unwrap_or_default(),
                    );
                    return Err(ErrorResponse { url, error });
                }

                // AQW build: keep what the server allows keeping, as its body is read.
                let cache = http_cache
                    .filter(|_| status == 200 && !redirected)
                    .and_then(|cache| {
                        let policy = Policy::of_response(response.headers())?;
                        let writer = CacheWriter::new(cache, processed_url.clone(), policy);
                        Some(Arc::new(Mutex::new(Some(writer))))
                    });

                // BeastQuest: sent again if the body is cut off. Without the cached entry's
                // validators: the server has already said that entry is out of date.
                let again = (is_get && status == 200)
                    .then(|| build_request(None).build().ok())
                    .flatten();
                let download = Download::new((*client).clone(), again, retries, response);

                let response: Box<dyn SuccessResponse> = Box::new(Response {
                    url,
                    response_body: ResponseBody::Network(Arc::new(Mutex::new(download))),
                    text_encoding,
                    status,
                    redirected,
                    cache,
                });
                Ok(response)
            }),
        }
    }

    fn resolve_url(&self, url: &str) -> Result<Url, ParseError> {
        match self.base_url.join(url) {
            Ok(url) => Ok(self.pre_process_url(url)),
            Err(error) => Err(error),
        }
    }

    fn spawn_future(&mut self, future: OwnedFuture<(), Error>) {
        self.future_spawner.spawn(future);
    }

    fn pre_process_url(&self, mut url: Url) -> Url {
        if self.upgrade_to_https && url.scheme() == "http" && url.set_scheme("https").is_err() {
            tracing::error!("Url::set_scheme failed on: {}", url);
        }
        url
    }

    fn connect_socket(
        &mut self,
        host: String,
        port: u16,
        timeout: Duration,
        handle: SocketHandle,
        receiver: Receiver<Vec<u8>>,
        sender: Sender<SocketAction>,
    ) {
        /// Tries to send the given action properly handling failures.
        ///
        /// Returns `true` when the action has been sent properly,
        /// `false` when the channel is closed.
        async fn send_action(sender: &Sender<SocketAction>, action: SocketAction) -> bool {
            sender
                .send(action)
                .await
                .inspect_err(|err| tracing::warn!("Failed to send SocketAction: {}", err))
                .is_ok()
        }

        let addr = format!("{host}:{port}");
        let is_allowed = self.socket_allowed.contains(&addr);
        let socket_mode = self.socket_mode;
        let interface = self.interface.clone();
        let socket_proxy = self.socket_proxy.clone();
        let socket_blocked = self.socket_blocked;
        let public_only = self.public_only.clone();

        let future = Box::pin(async move {
            match (is_allowed, socket_mode) {
                (false, SocketMode::Allow) | (true, _) => {} // the process is allowed to continue. just dont do anything.
                (false, SocketMode::Deny) => {
                    // Just fail the connection.
                    let action = SocketAction::Connect(handle, ConnectionState::Failed);
                    let _ = send_action(&sender, action).await;

                    tracing::warn!(
                        "SWF tried to open a socket, but opening a socket is not allowed"
                    );

                    return;
                }
                (false, SocketMode::Ask) => {
                    let attempt_sandbox_connect = interface.confirm_socket(&host, port).await;

                    if !attempt_sandbox_connect {
                        // fail the connection.
                        let action = SocketAction::Connect(handle, ConnectionState::Failed);
                        let _ = send_action(&sender, action).await;
                        return;
                    }
                }
            }

            let host2 = host.clone();

            let timeout = async {
                Timer::after(timeout).await;
                Result::<TcpStream, io::Error>::Err(io::Error::new(ErrorKind::TimedOut, ""))
            };

            let mut stream = match connect_tcp(socket_proxy, socket_blocked, public_only, &host, port)
                .or(timeout)
                .await
            {
                Err(e) if e.kind() == ErrorKind::TimedOut => {
                    warn!("Connection to {}:{} timed out", host2, port);
                    let action = SocketAction::Connect(handle, ConnectionState::TimedOut);
                    let _ = send_action(&sender, action).await;
                    return;
                }
                Ok(stream) => {
                    // Turu: configure TCP keepalive so background mobile/NAT connections stay
                    // alive without prematurely aborting during brief OEM background freezes.
                    let _ = configure_tcp_keepalive(socket2::SockRef::from(&stream));
                    let action = SocketAction::Connect(handle, ConnectionState::Connected);
                    if !send_action(&sender, action).await {
                        return;
                    }
                    stream
                }
                Err(err) => {
                    warn!("Failed to connect to {}:{}, error: {}", host2, port, err);
                    let action = SocketAction::Connect(handle, ConnectionState::Failed);
                    let _ = send_action(&sender, action).await;
                    return;
                }
            };

            let sender = sender;
            //NOTE: We clone the sender here as we cant share it between async tasks.
            let sender2 = sender.clone();
            let (mut read, mut write) = stream.split();

            let read = async move {
                loop {
                    let mut buffer = [0; 4096];

                    match read.read(&mut buffer).await {
                        Err(e) if e.kind() == ErrorKind::TimedOut => {} // try again later.
                        Err(_) | Ok(0) => {
                            let _ = send_action(&sender, SocketAction::Close(handle)).await;
                            break;
                        }
                        Ok(read) => {
                            let buffer = buffer.into_iter().take(read).collect::<Vec<_>>();

                            let action = SocketAction::Data(handle, buffer);
                            if !send_action(&sender, action).await {
                                return;
                            }
                        }
                    };
                }
            };

            let write = async move {
                let mut pending_write = vec![];

                loop {
                    let close_connection = loop {
                        match receiver.try_recv() {
                            Ok(val) => {
                                pending_write.extend(val);
                            }
                            Err(TryRecvError::Empty) => break false,
                            Err(TryRecvError::Closed) => {
                                //NOTE: Channel sender has been dropped.
                                //      This means we have to close the connection,
                                //      but not here, as we might have a pending write.
                                break true;
                            }
                        }
                    };

                    if !pending_write.is_empty() {
                        match write.write(&pending_write).await {
                            Err(e) if e.kind() == ErrorKind::TimedOut => {} // try again later.
                            Err(_) => {
                                let _ = send_action(&sender2, SocketAction::Close(handle)).await;
                                return;
                            }
                            Ok(written) => {
                                let _ = pending_write.drain(..written);
                            }
                        }
                    } else if close_connection {
                        return;
                    } else {
                        // Receiver is empty and there's no pending data,
                        // we may block here and wait for new data.
                        match receiver.recv().await {
                            Ok(val) => {
                                pending_write.extend(val);
                            }
                            Err(_) => {
                                // Ignore the error here, it will be
                                // reported again in try_recv.
                            }
                        }
                    }
                }
            };

            //NOTE: If one future exits, this will take the other one down too.
            tokio::select! {
               _ = read => {},
               _ = write => {},
            }

            if let Err(e) = stream.shutdown().await {
                tracing::warn!("Failed to shutdown write half of TcpStream: {e}");
            }
        });

        tokio::spawn(future);
    }
}

/// Spawns a new asynchronous task in a tokio runtime, without the current executor needing to belong to tokio
pub async fn spawn_tokio<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (sender, receiver) = tokio::sync::oneshot::channel();
    tokio::spawn(async move { sender.send(future.await) });
    tokio::task::unconstrained(receiver)
        .await
        .expect("Oneshot should succeed")
}

#[cfg(test)]
#[expect(clippy::unwrap_used)]
mod tests {
    use ruffle_core::socket::SocketAction::{Close, Connect, Data};
    use std::net::SocketAddr;
    use std::str::FromStr;
    use tokio::net::TcpListener;
    use tokio::task;

    use crate::content::ContentDescriptor;

    use super::*;

    impl NavigatorInterface for () {
        fn navigate_to_website(&self, _url: Url) {}

        async fn open_file(&self, path: &Path) -> io::Result<File> {
            File::open(path)
        }

        async fn confirm_socket(&self, _host: &str, _port: u16) -> bool {
            true
        }
    }

    const TIMEOUT_ZERO: Duration = Duration::ZERO;
    // The timeout has to be large enough to allow "instantaneous" actions
    // and local IO to execute, but small enough to fail tests quickly.
    const TIMEOUT: Duration = Duration::from_secs(1);

    struct TestFutureSpawner;

    impl<E: 'static> FutureSpawner<E> for TestFutureSpawner {
        fn spawn(&self, future: OwnedFuture<(), E>) {
            task::spawn_local(future);
        }
    }

    macro_rules! async_timeout {
        () => {
            async {
                Timer::after(TIMEOUT).await;
                panic!("An action which should complete timed out")
            }
        };
    }

    macro_rules! async_test {
        (
            async fn $test_name:ident() $content:block
        ) => {
            #[tokio::test(flavor = "current_thread")]
            async fn $test_name() {
                task::LocalSet::new().run_until(async move $content).await;
            }
        }
    }

    macro_rules! dummy_handle {
        () => {
            SocketHandle::default()
        };
    }

    macro_rules! assert_next_socket_actions {
        ($receiver:expr;) => {
            // no more actions
        };
        ($receiver:expr; $action:expr, $($more:expr,)*) => {
            assert_eq!($receiver.recv().or(async_timeout!()).await.expect("receive action"), $action);
            assert_next_socket_actions!($receiver; $($more,)*);
        };
    }

    fn new_test_backend(socket_allow: bool) -> ExternalNavigatorBackend<TestFutureSpawner, ()> {
        let url = Url::parse("https://example.com/path/").unwrap();
        ExternalNavigatorBackend::new(
            url.clone(),
            None,
            None,
            TestFutureSpawner,
            None,
            false,
            Default::default(),
            if socket_allow {
                SocketMode::Allow
            } else {
                SocketMode::Deny
            },
            Rc::new(PlayingContent::DirectFile(ContentDescriptor {
                url,
                root_content_path: None,
            })),
            (),
        )
    }

    async fn start_test_server() -> (task::JoinHandle<TcpStream>, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let accept_task = task::spawn_local(async move {
            let (socket, _) = listener.accept().or(async_timeout!()).await.unwrap();
            socket
        });
        (accept_task, addr)
    }

    fn connect_test_socket(
        addr: SocketAddr,
        timeout: Duration,
        socket_allow: bool,
    ) -> (Sender<Vec<u8>>, Receiver<SocketAction>) {
        let mut backend = new_test_backend(socket_allow);

        let (write, receiver) = async_channel::unbounded();
        let (sender, read) = async_channel::unbounded();

        backend.connect_socket(
            addr.ip().to_string(),
            addr.port(),
            timeout,
            dummy_handle!(),
            receiver,
            sender,
        );

        (write, read)
    }

    async fn write_server(server_socket: &mut TcpStream, data: &str) {
        server_socket
            .write(data.as_bytes())
            .or(async_timeout!())
            .await
            .expect("server write");
    }

    async fn read_server(server_socket: &mut TcpStream) -> String {
        let mut buffer = [0; 4096];

        let read = match server_socket.read(&mut buffer).await {
            Err(e) => panic!("server read error: {e}"),
            Ok(read) => read,
        };

        let buffer = buffer.into_iter().take(read).collect::<Vec<_>>();
        String::from_utf8(buffer).unwrap()
    }

    async fn write_client(client_write: &Sender<Vec<u8>>, data: &str) {
        client_write
            .send(data.as_bytes().to_vec())
            .or(async_timeout!())
            .await
            .expect("client write");
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_timeout() {
        let (_accept_task, addr) = start_test_server().await;
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT_ZERO, true);
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::TimedOut),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_connect() {
        let (accept_task, addr) = start_test_server().await;
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);
        let _server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );
    }

    // Turu: verify TCP keepalive is enabled with the relaxed mobile/OEM-freeze window.
    #[test]
    fn test_configure_tcp_keepalive() {
        let socket = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )
        .expect("create TCP socket");

        configure_tcp_keepalive(socket2::SockRef::from(&socket)).expect("configure TCP keepalive");

        assert!(
            socket.keepalive().expect("read SO_KEEPALIVE"),
            "SO_KEEPALIVE must be enabled"
        );
        #[cfg(any(target_os = "android", target_os = "linux", target_os = "macos"))]
        {
            assert_eq!(
                socket
                    .tcp_keepalive_time()
                    .expect("read TCP keepalive idle time"),
                TCP_KEEPALIVE_TIME
            );
            assert_eq!(
                socket
                    .tcp_keepalive_interval()
                    .expect("read TCP keepalive interval"),
                TCP_KEEPALIVE_INTERVAL
            );
            assert_eq!(
                socket
                    .tcp_keepalive_retries()
                    .expect("read TCP keepalive retries"),
                TCP_KEEPALIVE_RETRIES
            );
        }
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_deny() {
        let (_accept_task, addr) = start_test_server().await;
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT, false);

        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Failed),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_fail() {
        // We want to use here an address that will cause the connection to fail instantly.
        // On Windows and macOS we use an IPv6 black hole address,
        // as connections to 127.0.0.42:226 do not fail instantly.
        // On Linux we try to use a loopback address with an unused port,
        // because some hosts try connecting to the black hole address.
        let addr = if cfg!(target_os = "linux") {
            SocketAddr::from_str("127.0.0.42:226")
        } else {
            SocketAddr::from_str("[100::]:42")
        }
        .expect("test address");
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Failed),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_server_close() {
        let (accept_task, addr) = start_test_server().await;
        let (_client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        let server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );

        drop(server_socket);

        assert_next_socket_actions!(
            client_read;
            Close(dummy_handle!()),
        );
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_client_close() {
        let (accept_task, addr) = start_test_server().await;
        let (client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        let mut server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );

        drop(client_write);

        assert_eq!(read_server(&mut server_socket).await, "");
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_basic_communication() {
        let (accept_task, addr) = start_test_server().await;
        let (client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        let mut server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );

        write_server(&mut server_socket, "Hello World!").await;

        assert_next_socket_actions!(
            client_read;
            Data(dummy_handle!(), "Hello World!".as_bytes().to_vec()),
        );

        write_client(&client_write, "Hello from client").await;

        assert_eq!(read_server(&mut server_socket).await, "Hello from client");

        write_server(&mut server_socket, "from server 2").await;
        write_client(&client_write, "from client 2").await;

        assert_next_socket_actions!(
            client_read;
            Data(dummy_handle!(), "from server 2".as_bytes().to_vec()),
        );
        assert_eq!(read_server(&mut server_socket).await, "from client 2");
    }

    #[macro_rules_attribute::apply(async_test)]
    async fn test_socket_flush_before_close() {
        let (accept_task, addr) = start_test_server().await;
        let (client_write, client_read) = connect_test_socket(addr, TIMEOUT, true);

        let mut server_socket = accept_task.await.unwrap();
        assert_next_socket_actions!(
            client_read;
            Connect(dummy_handle!(), ConnectionState::Connected),
        );

        write_client(&client_write, "Sending some data").await;
        client_write.close();

        assert_eq!(read_server(&mut server_socket).await, "Sending some data");
    }

    /// AQW build: a server with one game file, as AQW's CDN serves them. Answers `304` to a
    /// request with the file's `ETag`, and counts the requests and the bodies it sent.
    async fn serve_game_file(
        listener: TcpListener,
        requests: Arc<Mutex<Vec<String>>>,
        bodies: Arc<std::sync::atomic::AtomicUsize>,
    ) {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                match socket.read(&mut buffer).await {
                    Ok(n) if n > 0 => request.extend_from_slice(&buffer[..n]),
                    _ => break,
                }
            }
            let request = String::from_utf8_lossy(&request).to_lowercase();
            let headers =
                "cache-control: public, max-age=2678400\r\netag: \"v1\"\r\nconnection: close\r\n";
            let response = if request.contains("if-none-match: \"v1\"") {
                format!("HTTP/1.1 304 Not Modified\r\n{headers}\r\n")
            } else {
                bodies.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!("HTTP/1.1 200 OK\r\n{headers}content-length: 5\r\n\r\nhello")
            };
            requests
                .lock()
                .unwrap()
                .push(request.lines().next().unwrap_or_default().to_string());
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    }

    async fn fetch_chunks(
        backend: &ExternalNavigatorBackend<TestFutureSpawner, ()>,
        url: &str,
    ) -> Vec<u8> {
        let mut response = backend
            .fetch(Request::get(url.to_string()))
            .await
            .unwrap_or_else(|e| panic!("fetch {url}: {:?}", e.error));
        assert_eq!(response.status(), 200);
        assert_eq!(response.url(), url);
        let mut body = Vec::new();
        while let Some(chunk) = response.next_chunk().await.unwrap() {
            body.extend(chunk);
        }
        body
    }

    /// Waits for the cache's writes, which happen off the test's thread.
    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            Timer::after(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    async_test! {
        async fn http_cache_answers_and_revalidates() {
            use std::sync::atomic::{AtomicUsize, Ordering};

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let bodies = Arc::new(AtomicUsize::new(0));
            let server = task::spawn(serve_game_file(listener, requests.clone(), bodies.clone()));

            let dir = tempfile::tempdir().unwrap();
            let cache = HttpCache::new(dir.path(), 1 << 30).unwrap();
            let backend = new_test_backend(false).with_http_cache(Some(cache.clone()));
            let file = format!("http://127.0.0.1:{port}/gamefiles/mon/Frogzard.swf");
            let count = || requests.lock().unwrap().len();

            // The first request downloads the file, and it is kept.
            assert_eq!(fetch_chunks(&backend, &format!("{file}?v=5.32")).await, b"hello");
            until("the entry to be written", || cache.stats().stored == 1).await;
            assert_eq!((count(), bodies.load(Ordering::Relaxed)), (1, 1));

            // The same URL again: from disk, the server isn't asked. `body()` reads it too.
            assert_eq!(fetch_chunks(&backend, &format!("{file}?v=5.32")).await, b"hello");
            let response = backend
                .fetch(Request::get(format!("{file}?v=5.32")))
                .await
                .ok()
                .unwrap();
            assert_eq!(response.body().await.unwrap(), b"hello");
            assert_eq!(count(), 1);
            assert_eq!(cache.stats().hits, 2);

            // Another query string (the game after an update): the server is asked, says
            // "not modified", and sends no body.
            assert_eq!(fetch_chunks(&backend, &format!("{file}?v=5.33")).await, b"hello");
            assert_eq!((count(), bodies.load(Ordering::Relaxed)), (2, 1));
            assert_eq!(cache.stats().revalidated, 1);
            // From then on that query is answered from disk.
            let key = Url::parse(&format!("{file}?v=5.33")).unwrap();
            until("the entry to be refreshed", || {
                cache.lookup(&key).is_some_and(|entry| entry.meta.is_fresh(&key))
            })
            .await;
            assert_eq!(fetch_chunks(&backend, &format!("{file}?v=5.33")).await, b"hello");
            assert_eq!(count(), 2);

            // A POST, or a request with headers of its own, never touches the cache.
            let mut with_header = Request::get(format!("{file}?v=5.33"));
            with_header.set_headers(IndexMap::from([("x-test".to_string(), "1".to_string())]));
            let response = backend.fetch(with_header).await.ok().unwrap();
            assert_eq!(response.body().await.unwrap(), b"hello");
            assert_eq!((count(), bodies.load(Ordering::Relaxed)), (3, 2));

            // The server is gone: a URL that would be revalidated is answered from disk.
            server.abort();
            let _ = server.await;
            assert_eq!(fetch_chunks(&backend, &format!("{file}?v=5.34")).await, b"hello");
            // Without the cache the same request fails.
            let plain = new_test_backend(false);
            assert!(plain.fetch(Request::get(format!("{file}?v=5.34"))).await.is_err());
        }
    }

    /// BeastQuest: one connection's answer: a head, and as much of the body as is sent before
    /// the connection closes.
    struct Reply {
        head: String,
        body: Vec<u8>,
    }

    const GAME_FILE: &str = "cache-control: public, max-age=2678400\r\netag: \"v1\"\r\n";

    /// A `200` with `headers` that says it is as long as `file` and stops after `sent` bytes.
    fn whole(headers: &str, file: &[u8], sent: usize) -> Reply {
        Reply {
            head: format!("200 OK\r\n{headers}content-length: {}\r\n", file.len()),
            body: file[..sent].to_vec(),
        }
    }

    /// A `206` with `headers` that starts at `from` and stops after `sent` bytes.
    fn rest(headers: &str, file: &[u8], from: usize, sent: usize) -> Reply {
        let len = file.len();
        Reply {
            head: format!(
                "206 Partial Content\r\n{headers}content-range: bytes {from}-{}/{len}\r\ncontent-length: {}\r\n",
                len - 1,
                len - from
            ),
            body: file[from..from + sent].to_vec(),
        }
    }

    /// The bytes of a file, different everywhere so that a wrong offset shows.
    fn game_file(seed: u32) -> Vec<u8> {
        (0..50_000u32)
            .flat_map(|n| (n.wrapping_mul(2_654_435_761) ^ seed).to_le_bytes())
            .collect()
    }

    /// Gives each connection the next reply, and any further one a `500`. The requests, in
    /// lower case, are kept.
    async fn serve_replies(
        listener: TcpListener,
        replies: Vec<Reply>,
        requests: Arc<Mutex<Vec<String>>>,
    ) {
        let mut replies = replies.into_iter();
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                match socket.read(&mut buffer).await {
                    Ok(n) if n > 0 => request.extend_from_slice(&buffer[..n]),
                    _ => break,
                }
            }
            requests
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&request).to_lowercase());
            let reply = replies.next().unwrap_or(Reply {
                head: "500 Internal Server Error\r\ncontent-length: 0\r\n".to_string(),
                body: Vec::new(),
            });
            let head = format!("HTTP/1.1 {}connection: close\r\n\r\n", reply.head);
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(&reply.body).await;
            let _ = socket.shutdown().await;
        }
    }

    /// What one download from a server with `replies` came to.
    struct Downloaded {
        /// The bytes handed out, also those before a failure (none for a failed whole read).
        bytes: Vec<u8>,
        error: Option<String>,
        requests: Vec<String>,
        /// The body the cache holds afterwards.
        cached: Option<Vec<u8>>,
    }

    async fn download(replies: Vec<Reply>, streamed: bool, post: bool) -> Downloaded {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let server = task::spawn(serve_replies(listener, replies, requests.clone()));
        let dir = tempfile::tempdir().unwrap();
        let cache = HttpCache::new(dir.path(), 1 << 30).unwrap();
        let backend = new_test_backend(false).with_http_cache(Some(cache.clone()));
        let url = format!("http://127.0.0.1:{port}/gamefiles/maps/town.swf");

        let request = if post {
            let body = (b"user=a".to_vec(), "text/plain".to_string());
            Request::post(url.clone(), Some(body))
        } else {
            Request::get(url.clone())
        };
        let mut response = backend.fetch(request).await.ok().unwrap();
        let mut bytes = Vec::new();
        let error = if streamed {
            loop {
                match response.next_chunk().await {
                    Ok(Some(chunk)) => bytes.extend(chunk),
                    Ok(None) => break None,
                    Err(e) => {
                        // A failed stream stays failed rather than looking complete.
                        assert!(response.next_chunk().await.is_err());
                        break Some(e.to_string());
                    }
                }
            }
        } else {
            match response.body().await {
                Ok(body) => {
                    bytes = body;
                    None
                }
                Err(e) => Some(e.to_string()),
            }
        };
        // The cache writes off this thread: give a write that shouldn't happen time to.
        let key = Url::parse(&url).unwrap();
        for _ in 0..20 {
            if cache.stats().stored > 0 {
                break;
            }
            Timer::after(Duration::from_millis(10)).await;
        }
        server.abort();
        let requests = requests.lock().unwrap().clone();
        Downloaded {
            bytes,
            error,
            requests,
            cached: cache.lookup(&key).map(|entry| entry.body),
        }
    }

    async_test! {
        async fn a_cut_off_download_goes_on_where_it_stopped() {
            let file = game_file(1);
            let half = file.len() / 2;
            for streamed in [false, true] {
                let replies = vec![
                    whole(GAME_FILE, &file, half),
                    rest(GAME_FILE, &file, half, file.len() - half),
                ];
                let got = download(replies, streamed, false).await;
                assert_eq!(got.error, None);
                assert!(got.bytes == file, "streamed: {streamed}");
                assert!(got.cached.as_ref() == Some(&file), "streamed: {streamed}");
                assert_eq!(got.requests.len(), 2);
                assert!(!got.requests[0].contains("range:"));
                assert!(got.requests[1].contains(&format!("\r\nrange: bytes={half}-\r\n")));
                assert!(got.requests[1].contains("\r\nif-range: \"v1\"\r\n"));
            }
        }
    }

    async_test! {
        async fn a_server_that_ignores_ranges_sends_nothing_twice() {
            let file = game_file(1);
            let half = file.len() / 2;
            // The last two can't be asked for a range at all.
            for headers in [GAME_FILE, "etag: W/\"v1\"\r\n", ""] {
                for streamed in [false, true] {
                    let replies = vec![
                        whole(headers, &file, half),
                        // Cut off again before anything new arrived.
                        whole(headers, &file, half / 2),
                        whole(headers, &file, file.len()),
                    ];
                    let got = download(replies, streamed, false).await;
                    assert_eq!(got.error, None);
                    assert!(got.bytes == file, "{headers} streamed: {streamed}");
                    assert_eq!(got.requests.len(), 3);
                    assert_eq!(got.requests[1].contains("\r\nrange:"), headers == GAME_FILE);
                    let cached = (headers == GAME_FILE).then_some(&file);
                    assert!(got.cached.as_ref() == cached, "{headers} streamed: {streamed}");
                }
            }
        }
    }

    async_test! {
        async fn a_body_without_a_length_is_read_again() {
            // Chunked: only the missing last chunk tells that it was cut off.
            let file = game_file(1);
            let half = file.len() / 2;
            let chunk = |part: &[u8]| {
                [format!("{:x}\r\n", part.len()).as_bytes(), part, b"\r\n"].concat()
            };
            for streamed in [false, true] {
                let head = format!("200 OK\r\n{GAME_FILE}transfer-encoding: chunked\r\n");
                let replies = vec![
                    Reply { head: head.clone(), body: chunk(&file[..half]) },
                    Reply { head, body: [chunk(&file), b"0\r\n\r\n".to_vec()].concat() },
                ];
                let got = download(replies, streamed, false).await;
                assert_eq!(got.error, None);
                assert!(got.bytes == file, "streamed: {streamed}");
                assert!(got.cached.as_ref() == Some(&file), "streamed: {streamed}");
                assert!(!got.requests[1].contains("\r\nrange:"));
            }
        }
    }

    async_test! {
        async fn repeated_cut_offs_give_up() {
            let file = game_file(1);
            for streamed in [false, true] {
                let replies = vec![
                    whole(GAME_FILE, &file, 1000),
                    rest(GAME_FILE, &file, 1000, 1000),
                    rest(GAME_FILE, &file, 2000, 1000),
                    rest(GAME_FILE, &file, 3000, file.len() - 3000),
                ];
                let got = download(replies, streamed, false).await;
                assert!(got.error.is_some());
                assert_eq!(got.requests.len(), 1 + RETRIES as usize);
                assert!(got.requests[2].contains("\r\nrange: bytes=2000-\r\n"));
                assert!(got.cached.is_none());
                // What a stream handed out before giving up is in order, each byte once.
                let handed_out = if streamed { 3000 } else { 0 };
                assert!(got.bytes == file[..handed_out]);
            }
        }
    }

    async_test! {
        async fn a_file_that_changed_is_not_joined() {
            let (old, new) = (game_file(1), game_file(2));
            let half = old.len() / 2;
            let v2 = GAME_FILE.replace("v1", "v2");
            let gone = Reply {
                head: "416 Range Not Satisfiable\r\ncontent-length: 0\r\n".to_string(),
                body: Vec::new(),
            };
            let cases = [
                ("a new ETag", GAME_FILE, whole(&v2, &new, new.len())),
                ("a range of the new file", GAME_FILE, rest(&v2, &new, half, new.len() - half)),
                ("a range from elsewhere", GAME_FILE, rest(GAME_FILE, &old, half - 1, 1000)),
                ("a range without an ETag", GAME_FILE, rest("", &new, half, new.len() - half)),
                ("now shorter", GAME_FILE, gone),
                ("other bytes, same ETag", GAME_FILE, whole(GAME_FILE, &new, new.len())),
                ("other bytes, no ETag", "", whole("", &new, new.len())),
                ("another length, no ETag", "", whole("", &old[..half + 10], half + 10)),
            ];
            for (n, (what, headers, second)) in cases.into_iter().enumerate() {
                let streamed = n % 2 == 0;
                let replies = vec![whole(headers, &old, half), second];
                let got = download(replies, streamed, false).await;
                assert!(got.error.is_some_and(|e| e.contains("changed")), "{what}");
                assert!(got.bytes == old[..if streamed { half } else { 0 }], "{what}");
                assert!(got.cached.is_none(), "{what}");
                assert_eq!(got.requests.len(), 2, "{what}");
            }
        }
    }

    async_test! {
        async fn a_cut_off_post_is_sent_once() {
            let file = game_file(1);
            for streamed in [false, true] {
                let replies = vec![
                    whole(GAME_FILE, &file, 1000),
                    whole(GAME_FILE, &file, file.len()),
                ];
                let got = download(replies, streamed, true).await;
                assert!(got.error.is_some());
                assert_eq!(got.requests.len(), 1);
                assert!(got.requests[0].starts_with("post "));
                assert!(got.cached.is_none());
            }
        }
    }

    // Only macOS retries a failed connection.
    #[cfg(target_os = "macos")]
    async_test! {
        async fn a_failed_connection_uses_up_a_retry() {
            // Nobody listens on this port until after the first try.
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            drop(listener);
            let file = game_file(1);
            let replies = vec![
                whole(GAME_FILE, &file, 1000),
                rest(GAME_FILE, &file, 1000, 1000),
                rest(GAME_FILE, &file, 2000, file.len() - 2000),
            ];
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = requests.clone();
            let server = task::spawn(async move {
                Timer::after(RETRY_DELAY / 3).await;
                serve_replies(TcpListener::bind(addr).await.unwrap(), replies, seen).await;
            });
            let backend = new_test_backend(false);
            let response = backend
                .fetch(Request::get(format!("http://{addr}/town.swf")))
                .await
                .ok()
                .unwrap();
            assert!(response.body().await.is_err());
            assert_eq!(requests.lock().unwrap().len(), RETRIES as usize);
            server.abort();
        }
    }
}

#[cfg(test)]
mod beastquest_proxy_tests {
    use super::*;
    use tokio::net::TcpListener;

    fn run<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn percent_decode_handles_escapes() {
        assert_eq!(percent_decode("p%40ss%2Fw"), b"p@ss/w");
        assert_eq!(percent_decode("100%"), b"100%");
    }

    #[test]
    fn socks5_handshake_sends_host_name_and_decoded_login() {
        run(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut greet = [0u8; 3];
                s.read_exact(&mut greet).await.unwrap();
                assert_eq!(greet, [0x05, 0x01, 0x02]);
                s.write_all(&[0x05, 0x02]).await.unwrap();
                let mut auth = vec![0u8; 2 + 4 + 1 + 4];
                s.read_exact(&mut auth).await.unwrap();
                assert_eq!(auth, b"\x01\x04user\x04p@ss");
                s.write_all(&[0x01, 0x00]).await.unwrap();
                let mut req = vec![0u8; 5 + 11 + 2];
                s.read_exact(&mut req).await.unwrap();
                assert_eq!(&req[..5], &[0x05, 0x01, 0x00, 0x03, 11]);
                assert_eq!(&req[5..16], b"game.aq.com");
                assert_eq!(&req[16..], &5588u16.to_be_bytes());
                s.write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                    .await
                    .unwrap();
                s.write_all(b"hello").await.unwrap();
            });
            let proxy = Url::parse(&format!("socks5h://user:p%40ss@127.0.0.1:{port}")).unwrap();
            let mut stream = connect_tcp(Some(proxy), false, None, "game.aq.com", 5588)
                .await
                .unwrap();
            let mut first = [0u8; 5];
            stream.read_exact(&mut first).await.unwrap();
            assert_eq!(&first, b"hello");
            server.await.unwrap();
        });
    }

    #[test]
    fn blocked_or_dead_proxy_never_connects_directly() {
        run(async {
            // A real listener the client must NOT reach.
            let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let target_port = target.local_addr().unwrap().port();
            assert!(connect_tcp(None, true, None, "127.0.0.1", target_port).await.is_err());
            let dead = Url::parse("socks5h://127.0.0.1:1").unwrap();
            assert!(
                connect_tcp(Some(dead), false, None, "127.0.0.1", target_port)
                    .await
                    .is_err()
            );
        });
    }
}

#[cfg(test)]
mod public_address_tests {
    use super::*;
    use crate::content::ContentDescriptor;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    use tokio::task;

    struct Local;

    impl<E: 'static> FutureSpawner<E> for Local {
        fn spawn(&self, future: OwnedFuture<(), E>) {
            task::spawn_local(future);
        }
    }

    fn run<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(task::LocalSet::new().run_until(f))
    }

    fn backend(proxy: Option<Url>) -> ExternalNavigatorBackend<Local, ()> {
        let url = Url::parse("https://example.com/path/").unwrap();
        ExternalNavigatorBackend::new(
            url.clone(),
            None,
            None,
            Local,
            proxy,
            false,
            Default::default(),
            SocketMode::Allow,
            Rc::new(PlayingContent::DirectFile(ContentDescriptor {
                url,
                root_content_path: None,
            })),
            (),
        )
    }

    /// Answers every name with `answer`, and counts the lookups.
    fn answering(answer: &str, is_public: fn(IpAddr) -> bool) -> (PublicAddresses, Arc<AtomicUsize>) {
        let answer: IpAddr = answer.parse().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let lookups = count.clone();
        let lookup = Arc::new(move |_: &str| {
            lookups.fetch_add(1, Ordering::SeqCst);
            Ok(vec![answer])
        });
        (PublicAddresses { lookup, is_public }, count)
    }

    /// A web server that answers every request with `reply`, and counts them.
    async fn server(reply: String) -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let count = Arc::new(AtomicUsize::new(0));
        let connections = count.clone();
        task::spawn_local(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                connections.fetch_add(1, Ordering::SeqCst);
                let reply = reply.clone();
                task::spawn_local(async move {
                    let _ = stream.read(&mut [0u8; 4096]).await;
                    let _ = stream.write_all(reply.as_bytes()).await;
                });
            }
        });
        (port, count)
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi";

    async fn socket(
        backend: &mut ExternalNavigatorBackend<Local, ()>,
        host: &str,
        port: u16,
    ) -> ConnectionState {
        let (_write, receiver) = async_channel::unbounded();
        let (sender, read) = async_channel::unbounded();
        let timeout = Duration::from_secs(2);
        backend.connect_socket(
            host.to_string(),
            port,
            timeout,
            SocketHandle::default(),
            receiver,
            sender,
        );
        match read.recv().await.unwrap() {
            SocketAction::Connect(_, state) => state,
            other => panic!("unexpected {other:?}"),
        }
    }

    async fn get(backend: &ExternalNavigatorBackend<Local, ()>, url: &str) -> bool {
        backend.fetch(Request::get(url.to_string())).await.is_ok()
    }

    #[test]
    fn only_internet_addresses_are_public() {
        for ip in [
            "0.0.0.0", "0.1.2.3", "127.0.0.1", "127.9.9.9", "10.0.0.1", "172.16.0.1",
            "172.31.255.255", "192.168.1.1", "169.254.169.254", "100.64.0.1", "100.127.0.1",
            "255.255.255.255", "224.0.0.251", "::", "::1", "::7f00:1", "fc00::1", "fd12::1",
            "fe80::1", "febf::1", "fec0::1", "ff02::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1",
            "::ffff:192.168.1.1", "::ffff:169.254.0.1", "::ffff:0.0.0.0", "::ffff:0:127.0.0.1",
            "64:ff9b::192.168.1.1", "64:ff9b:1::1", "2002:c0a8:0101::1", "2002:7f00:1::",
        ] {
            assert!(!is_public_address(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8", "100.63.0.1", "100.128.0.1", "172.15.0.1", "172.32.0.1", "192.167.1.1",
            "2606:4700::1111", "::ffff:8.8.8.8", "64:ff9b::8.8.8.8", "2002:808:808::1",
        ] {
            assert!(is_public_address(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn sockets_and_web_requests_to_a_local_address_are_refused() {
        run(async {
            let (port, connections) = server(OK.to_string()).await;
            // The same requests get through without the rule, so the server is reachable.
            let mut open = backend(None);
            assert_eq!(socket(&mut open, "127.0.0.1", port).await, ConnectionState::Connected);
            assert!(get(&open, &format!("http://127.0.0.1:{port}/")).await);
            let before = connections.load(Ordering::SeqCst);

            let mut game = backend(None).with_public_addresses_only();
            for host in [
                "127.0.0.1", "127.1", "2130706433", "0x7f.1", "0177.0.0.1", "0.0.0.0", "0",
                "127.0.0.1.", "localhost", "LOCALHOST.", "game.localhost", "::1", "[::1]",
                "::ffff:127.0.0.1", "fe80::1%lo0",
            ] {
                assert_eq!(socket(&mut game, host, port).await, ConnectionState::Failed, "{host}");
            }
            for host in [
                "127.0.0.1", "127.1", "2130706433", "0x7f.1", "0.0.0.0", "localhost", "[::1]",
                "[::ffff:127.0.0.1]",
            ] {
                assert!(!get(&game, &format!("http://{host}:{port}/")).await, "{host}");
            }
            assert_eq!(connections.load(Ordering::SeqCst), before);
        });
    }

    #[test]
    fn a_public_name_with_a_local_address_is_refused() {
        run(async {
            let (port, connections) = server(OK.to_string()).await;
            for answer in ["127.0.0.1", "::ffff:127.0.0.1"] {
                let (names, lookups) = answering(answer, is_public_address);
                let mut game = backend(None).with_public_addresses(names);
                let state = socket(&mut game, "public.example", port).await;
                assert_eq!(state, ConnectionState::Failed);
                assert!(!get(&game, &format!("http://public.example:{port}/")).await);
                assert!(lookups.load(Ordering::SeqCst) >= 2);
            }
            assert_eq!(connections.load(Ordering::SeqCst), 0);
        });
    }

    #[test]
    fn a_redirect_to_a_local_address_is_refused() {
        run(async {
            // Here 127.0.0.1 stands in for a public server, and 0.0.0.0 for a local one. Both reach
            // the servers below, so only the check keeps the last hop from being followed.
            let (target, reached) = server(OK.to_string()).await;
            for hop in ["0.0.0.0", "localhost", "local.example"] {
                let (port, _) = server(format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{hop}:{target}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                ))
                .await;
                let names = PublicAddresses {
                    lookup: Arc::new(|name| {
                        let public = name == "public.example";
                        let ip = if public { Ipv4Addr::LOCALHOST } else { Ipv4Addr::UNSPECIFIED };
                        Ok(vec![ip.into()])
                    }),
                    is_public: |ip| ip == IpAddr::from([127, 0, 0, 1]),
                };
                let game = backend(None).with_public_addresses(names);
                let response = game
                    .fetch(Request::get(format!("http://public.example:{port}/")))
                    .await;
                let error = response.err().map(|e| format!("{:?}", e.error));
                assert!(error.is_some(), "{hop}");
            }
            assert_eq!(reached.load(Ordering::SeqCst), 0);
        });
    }

    #[test]
    fn the_checked_address_is_the_one_connected_to() {
        run(async {
            let (port, connections) = server(OK.to_string()).await;
            // The name exists only in this lookup, so a second one elsewhere would fail.
            let (names, lookups) = answering("127.0.0.1", |_| true);
            let mut game = backend(None).with_public_addresses(names);
            let state = socket(&mut game, "game.invalid", port).await;
            assert_eq!(state, ConnectionState::Connected);
            assert_eq!(lookups.load(Ordering::SeqCst), 1);
            assert!(get(&game, &format!("http://game.invalid:{port}/")).await);
            assert_eq!(lookups.load(Ordering::SeqCst), 2);
            assert_eq!(connections.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    fn with_a_proxy_the_relay_works_and_no_name_is_looked_up_here() {
        run(async {
            // A SOCKS5 relay on this computer that writes down the hosts it is asked for.
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let asked = Arc::new(Mutex::new(Vec::new()));
            let hosts = asked.clone();
            task::spawn_local(async move {
                while let Ok((mut s, _)) = listener.accept().await {
                    let mut greeting = [0u8; 2];
                    s.read_exact(&mut greeting).await.unwrap();
                    let mut methods = vec![0u8; greeting[1] as usize];
                    s.read_exact(&mut methods).await.unwrap();
                    s.write_all(&[5, 0]).await.unwrap();
                    let mut head = [0u8; 5];
                    s.read_exact(&mut head).await.unwrap();
                    assert_eq!(head[3], 3, "the host is sent as a name");
                    let mut rest = vec![0u8; head[4] as usize + 2];
                    s.read_exact(&mut rest).await.unwrap();
                    rest.truncate(head[4] as usize);
                    hosts.lock().unwrap().push(String::from_utf8(rest).unwrap());
                    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await.unwrap();
                    task::spawn_local(async move {
                        // The game socket sends nothing; the web request does.
                        if s.read(&mut [0u8; 4096]).await.unwrap_or(0) > 0 {
                            let _ = s.write_all(OK.as_bytes()).await;
                        }
                    });
                }
            });
            let relay = Url::parse(&format!("socks5://127.0.0.1:{port}")).unwrap();
            let (names, lookups) = answering("8.8.8.8", is_public_address);
            let mut game = backend(Some(relay)).with_public_addresses(names);
            let state = socket(&mut game, "game.invalid", 5588).await;
            assert_eq!(state, ConnectionState::Connected);
            assert!(get(&game, "http://web.invalid/").await);
            assert_eq!(lookups.load(Ordering::SeqCst), 0);
            assert_eq!(*asked.lock().unwrap(), ["game.invalid", "web.invalid"]);

            for host in ["127.0.0.1", "127.1", "192.168.1.1", "::1", "localhost"] {
                let state = socket(&mut game, host, 5588).await;
                assert_eq!(state, ConnectionState::Failed, "{host}");
            }
            assert!(!get(&game, "http://192.168.1.1/").await);
            assert_eq!(asked.lock().unwrap().len(), 2);
        });
    }
}
