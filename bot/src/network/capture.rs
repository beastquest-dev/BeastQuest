//! In-process packet capture, interception, and direct two-way packet injection.

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use parking_lot::{Mutex, RwLock};
use serde_json::Value;
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub const LOG_CAPACITY: usize = 1000;
const MAX_INFLATED: u64 = 16 * 1024 * 1024;

/// The most packet text the log holds, over all its entries. Chosen from the shape of the game's
/// messages, not from a recording: a move, a hit or a chat line is one short line, and the long
/// messages are item lists (inventory, bank, shop) with a record of some hundred bytes an item.
/// This leaves 16 KB for each of the `LOG_CAPACITY` entries, so normal play reaches the number of
/// entries first, and a list of thousands of items still fits whole.
pub const LOG_MAX_BYTES: usize = 16 * 1024 * 1024;

/// How much of a packet longer than `LOG_MAX_BYTES` its log entry keeps: enough to show what it
/// was, and small enough that the other entries stay.
const LOG_CUT_BYTES: usize = 64 * 1024;

/// The most an unfinished packet (no NUL yet) may hold back. The same as the most a compressed
/// packet may inflate to. By the estimate above, a list of ten thousand items is a few megabytes,
/// so this leaves room to spare.
const MAX_UNFINISHED: usize = MAX_INFLATED as usize;

/// Direct socket injection sink provided by `grimlite_frontend::capture::CaptureNavigator`.
pub trait PacketSink: Send + Sync {
    fn send_to_server(&self, bytes: Vec<u8>) -> Result<(), String>;
    fn send_to_client(&self, bytes: Vec<u8>) -> Result<(), String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageInfo {
    /// Inflated UTF-8 packet text. Mutate to tamper with the packet in flight, then call
    /// [`MessageInfo::invalidate_json_cache`] so downstream interceptors re-parse it.
    pub content: String,
    /// Set to `false` to drop/block the packet.
    pub send: bool,
    /// Lazily parsed JSON root shared by all interceptors for this packet.
    cached_json: OnceCell<Option<Value>>,
}

impl MessageInfo {
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            send: true,
            cached_json: OnceCell::new(),
        }
    }

    /// Returns the parsed JSON root for `content` (or `None` when it is not JSON / invalid).
    /// The result is cached on this message so each interceptor does not re-parse the packet.
    pub fn parsed_json(&self) -> Option<&Value> {
        self.cached_json
            .get_or_init(|| {
                let text = self.content.trim();
                if text.starts_with('{') {
                    serde_json::from_str::<Value>(text).ok()
                } else {
                    None
                }
            })
            .as_ref()
    }

    /// Clears the cached JSON after `content` was modified (e.g. by the packet tamperer).
    pub fn invalidate_json_cache(&mut self) {
        self.cached_json = OnceCell::new();
    }
}

/// Sees, edits, or drops packets between the AQW client and server.
pub trait Interceptor: Send + Sync {
    fn priority(&self) -> i32 {
        0
    }

    /// `outbound` is `true` for client -> server, `false` for server -> client.
    fn intercept(&self, message: &mut MessageInfo, outbound: bool);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterceptedPacket {
    pub timestamp: String,
    pub packet: String,
    /// `Some(true)` = OUT (client -> server), `Some(false)` = IN (server -> client), `None` = BLOCKED.
    pub outbound: Option<bool>,
}

impl InterceptedPacket {
    pub fn new(packet: String, outbound: Option<bool>) -> Self {
        Self {
            timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
            packet,
            outbound,
        }
    }

    pub fn direction(&self) -> &'static str {
        match self.outbound {
            Some(true) => "CLIENT",
            Some(false) => "SERVER",
            None => "BLOCK",
        }
    }
}

/// The logged packets, oldest first, with the size of their text.
#[derive(Default)]
struct PacketLog {
    entries: VecDeque<Arc<InterceptedPacket>>,
    bytes: usize,
}

impl PacketLog {
    /// Adds an entry; the oldest ones go until the log is within both of its limits.
    fn push(&mut self, packet: InterceptedPacket) {
        self.bytes += packet.packet.len();
        self.entries.push_back(Arc::new(packet));
        while self.entries.len() > LOG_CAPACITY || self.bytes > LOG_MAX_BYTES {
            let Some(oldest) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= oldest.packet.len();
        }
    }
}

/// The text the log keeps of a packet: all of it, or for one longer than the whole log its start
/// and a note that says so.
fn log_text(packet: &str) -> String {
    if packet.len() <= LOG_MAX_BYTES {
        return packet.to_string();
    }
    let mut end = LOG_CUT_BYTES;
    while !packet.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{} [cut: the first {end} of {} bytes]",
        &packet[..end],
        packet.len()
    )
}

/// Packets through `CaptureProxy::process` (all tabs): see `stats`.
static PACKETS: AtomicU64 = AtomicU64::new(0);
static PACKET_MICROS: AtomicU64 = AtomicU64::new(0);
static PACKET_MAX_MICROS: AtomicU64 = AtomicU64::new(0);

/// How many packets the interceptors saw (all tabs) and the microseconds they took, for the
/// app's 5 s "loop:" log line: [packets, microseconds, 0]. Never reset.
pub fn stats() -> [u64; 3] {
    [
        PACKETS.load(Ordering::Relaxed),
        PACKET_MICROS.load(Ordering::Relaxed),
        0,
    ]
}

/// The longest one packet took since the last call, in microseconds.
pub fn take_max_micros() -> u64 {
    PACKET_MAX_MICROS.swap(0, Ordering::Relaxed)
}

/// The interceptors, sorted by priority. A packet takes a snapshot (one reference count) and
/// runs them without holding the lock, so an interceptor may add or remove one.
type InterceptorList = Arc<[Arc<dyn Interceptor>]>;

/// Reads an outgoing message; it cannot change it.
type OutgoingWatch = Arc<dyn Fn(&[u8]) + Send + Sync>;

pub struct CaptureProxy {
    running: AtomicBool,
    log_client: AtomicBool,
    log_server: AtomicBool,
    interceptors: RwLock<InterceptorList>,
    /// The game socket's injection sink, with the number of the connection that set it.
    sink: RwLock<Option<(u64, Arc<dyn PacketSink>)>>,
    /// Numbers the connections (see `set_sink`).
    connections: AtomicU64,
    log: Mutex<PacketLog>,
    logged: AtomicU64,
    version: AtomicU64,
    /// Where a refused game message is reported (the tab's log; see `control::guard`).
    guard_log: RwLock<Option<Arc<crate::log::LogBuffer>>>,
    /// Sees every message going out, for a run that must know what it sent (observes only).
    outgoing_watch: RwLock<Option<OutgoingWatch>>,
}

impl Default for CaptureProxy {
    fn default() -> Self {
        Self {
            running: AtomicBool::new(false),
            log_client: AtomicBool::new(false),
            log_server: AtomicBool::new(false),
            interceptors: RwLock::new(Arc::from(Vec::new())),
            sink: RwLock::new(None),
            connections: AtomicU64::new(0),
            log: Mutex::new(PacketLog::default()),
            logged: AtomicU64::new(0),
            outgoing_watch: RwLock::new(None),
            version: AtomicU64::new(0),
            guard_log: RwLock::new(None),
        }
    }
}

impl CaptureProxy {
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn start(&self) {
        self.running.store(true, Ordering::Release);
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    pub fn is_logging_client(&self) -> bool {
        self.log_client.load(Ordering::Relaxed)
    }

    pub fn set_logging_client(&self, on: bool) {
        self.log_client.store(on, Ordering::Relaxed);
    }

    pub fn is_logging_server(&self) -> bool {
        self.log_server.load(Ordering::Relaxed)
    }

    pub fn set_logging_server(&self, on: bool) {
        self.log_server.store(on, Ordering::Relaxed);
    }

    pub fn is_logging(&self) -> bool {
        self.is_logging_client() || self.is_logging_server()
    }

    pub fn set_logging(&self, on: bool) {
        self.set_logging_client(on);
        self.set_logging_server(on);
    }

    /// Sets the game socket's injection sink. -> the connection's number, for
    /// `clear_sink_of`.
    pub fn set_sink(&self, sink: Arc<dyn PacketSink>) -> u64 {
        let connection = self.connections.fetch_add(1, Ordering::Relaxed) + 1;
        *self.sink.write() = Some((connection, sink));
        connection
    }

    /// Clears the sink if connection `connection` set it. A connection that closes after the
    /// game opened the next one (changing servers, relogging) leaves the new one's sink alone:
    /// clearing it left the bot unable to send anything on the new connection.
    pub fn clear_sink_of(&self, connection: u64) {
        let mut sink = self.sink.write();
        if sink.as_ref().is_some_and(|(set_by, _)| *set_by == connection) {
            *sink = None;
        }
    }

    pub fn clear_sink(&self) {
        *self.sink.write() = None;
    }

    /// The tab is closed (`Bot::shutdown`): no interceptor runs on a late packet any more, the
    /// bot can't inject one, and the interceptors (with the game state they hold) are let go.
    /// Packets still in flight pass through untouched.
    pub fn detach(&self) {
        self.stop();
        self.clear_sink();
        *self.interceptors.write() = Arc::from(Vec::new());
    }

    /// How many interceptors are attached.
    pub fn interceptor_count(&self) -> usize {
        self.interceptors.read().len()
    }

    fn current_sink(&self) -> Option<Arc<dyn PacketSink>> {
        self.sink.read().as_ref().map(|(_, sink)| sink.clone())
    }

    pub fn is_socket_connected(&self) -> bool {
        self.sink.read().is_some()
    }

    pub fn set_outgoing_watch(&self, watch: Option<OutgoingWatch>) {
        *self.outgoing_watch.write() = watch;
    }

    fn note_outgoing(&self, data: &[u8]) {
        if let Some(watch) = self.outgoing_watch.read().as_ref() {
            watch(data);
        }
    }

    /// Sets where refused game messages are reported (the tab's log).
    pub fn set_guard_log(&self, logs: Arc<crate::log::LogBuffer>) {
        *self.guard_log.write() = Some(logs);
    }

    fn report_refusal(&self, why: &str) {
        match self.guard_log.read().as_ref() {
            Some(logs) => crate::control::guard::report_refusal(logs, why),
            None => tracing::warn!("[Guard] {why}"),
        }
    }

    /// Injects a raw packet directly to the AQW server socket (NUL-terminated automatically).
    /// A packet that opens a blocked shop is refused (`control::guard`).
    pub fn send_to_server(&self, packet: &str) -> Result<(), String> {
        let trimmed = packet.trim();
        if let Err(why) = crate::control::guard::check_packet(trimmed.as_bytes()) {
            self.report_refusal(&why);
            return Err(why);
        }
        let sink = self
            .current_sink()
            .ok_or_else(|| "game socket is not connected".to_string())?;
        if trimmed.is_empty() {
            return Ok(());
        }
        let mut bytes = trimmed.as_bytes().to_vec();
        if bytes.last().copied() != Some(0) {
            bytes.push(0);
        }
        // Noted before the send, so a send that errors still counts.
        self.note_outgoing(&bytes);
        sink.send_to_server(bytes)?;
        if self.is_logging_client() {
            self.log_packet(trimmed, Some(true));
        }
        Ok(())
    }

    /// Sends one message a script or bot wrote. When it sets an achievement badge, the game window
    /// is told too, so its badge panels don't wait for the next login. The badge refresh is a
    /// display change only: a badge the server refuses is gone again after a relog.
    pub fn send_to_server_and_refresh(&self, packet: &str) -> Result<(), String> {
        self.send_to_server(packet)?;
        if let Some(update) = badge_update(packet) {
            if let Err(e) = self.send_to_client(&update) {
                tracing::debug!("badge refresh not shown: {e}");
            }
        }
        Ok(())
    }

    /// Injects a simulated server packet directly into the AQW client socket.
    pub fn send_to_client(&self, packet: &str) -> Result<(), String> {
        let sink = self
            .current_sink()
            .ok_or_else(|| "game socket is not connected".to_string())?;
        let trimmed = packet.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let mut bytes = trimmed.as_bytes().to_vec();
        if bytes.last().copied() != Some(0) {
            bytes.push(0);
        }
        sink.send_to_client(bytes)?;
        if self.is_logging_server() {
            self.log_packet(trimmed, Some(false));
        }
        Ok(())
    }

    pub fn add_interceptor(&self, interceptor: Arc<dyn Interceptor>) {
        let mut list = self.interceptors.write();
        let mut new = list.to_vec();
        new.push(interceptor);
        // (A stable sort: equal priorities keep the order they were added in, as before.)
        new.sort_by_key(|i| i.priority());
        *list = Arc::from(new);
    }

    pub fn remove_interceptor(&self, interceptor: &Arc<dyn Interceptor>) {
        let mut list = self.interceptors.write();
        let new: Vec<_> = list
            .iter()
            .filter(|i| !Arc::ptr_eq(i, interceptor))
            .cloned()
            .collect();
        *list = Arc::from(new);
    }

    pub fn snapshot(&self) -> (u64, Vec<InterceptedPacket>) {
        let log = self.log.lock();
        let first = self.logged.load(Ordering::Relaxed) - log.entries.len() as u64;
        (first, log.entries.iter().map(|p| (**p).clone()).collect())
    }

    /// Shares `Arc` handles instead of cloning packet strings; UI caches can hold these across
    /// frames and refresh only when `version()` changes.
    pub fn snapshot_arcs(&self) -> (u64, Vec<Arc<InterceptedPacket>>) {
        let log = self.log.lock();
        let first = self.logged.load(Ordering::Relaxed) - log.entries.len() as u64;
        (first, log.entries.iter().cloned().collect())
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn clear(&self) {
        *self.log.lock() = PacketLog::default();
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    /// Processes a single NUL-stripped packet. Returns `None` if blocked. An outgoing message
    /// that opens a blocked shop is always dropped, whether or not capture is running
    /// (`control::guard`), after the interceptors had their say (the tamperer may rewrite it).
    pub fn process<'a>(&self, data: &'a [u8], outbound: bool) -> Option<Cow<'a, [u8]>> {
        let out = self.process_unguarded(data, outbound);
        if outbound
            && let Some(bytes) = &out
            && let Err(why) = crate::control::guard::check_packet(bytes)
        {
            self.report_refusal(&why);
            return None;
        }
        if outbound && let Some(bytes) = &out {
            self.note_outgoing(bytes);
        }
        out
    }

    fn process_unguarded<'a>(&self, data: &'a [u8], outbound: bool) -> Option<Cow<'a, [u8]>> {
        if !self.is_running() {
            return Some(Cow::Borrowed(data));
        }
        let should_log = if outbound {
            self.is_logging_client()
        } else {
            self.is_logging_server()
        };
        // A snapshot: the lock isn't held while the interceptors run.
        let interceptors = self.interceptors.read().clone();
        if interceptors.is_empty() && !should_log {
            return Some(Cow::Borrowed(data));
        }
        let started = std::time::Instant::now();
        let result = self.process_with(&interceptors, data, outbound, should_log);
        let micros = started.elapsed().as_micros() as u64;
        PACKETS.fetch_add(1, Ordering::Relaxed);
        PACKET_MICROS.fetch_add(micros, Ordering::Relaxed);
        PACKET_MAX_MICROS.fetch_max(micros, Ordering::Relaxed);
        result
    }

    fn process_with<'a>(
        &self,
        interceptors: &[Arc<dyn Interceptor>],
        data: &'a [u8],
        outbound: bool,
        should_log: bool,
    ) -> Option<Cow<'a, [u8]>> {
        let raw = String::from_utf8_lossy(data);
        let inflated = if outbound { None } else { unpack(&raw) };
        let compressed = inflated.is_some();
        // What the interceptors are handed, kept to tell whether they changed it. A plain
        // packet is compared with the text it came in as (no copy kept); an inflated one with
        // a copy of what it inflated to.
        let (mut message, original) = match inflated {
            Some(inflated) => {
                let original = inflated.clone();
                (MessageInfo::new(inflated), Cow::Owned(original))
            }
            None => (MessageInfo::new(raw.as_ref()), raw),
        };

        for interceptor in interceptors {
            interceptor.intercept(&mut message, outbound);
        }

        if should_log && !is_keepalive_noise(&message.content) {
            self.log_packet(&message.content, message.send.then_some(outbound));
        }

        if !message.send {
            None
        } else if message.content == *original {
            Some(Cow::Borrowed(data))
        } else if compressed {
            Some(Cow::Owned(pack(&message.content)))
        } else {
            Some(Cow::Owned(message.content.into_bytes()))
        }
    }

    fn log_packet(&self, packet: &str, outbound: Option<bool>) {
        let entry = InterceptedPacket::new(log_text(packet), outbound);
        let mut log = self.log.lock();
        log.push(entry);
        self.logged.fetch_add(1, Ordering::Relaxed);
        self.version.fetch_add(1, Ordering::Relaxed);
    }
}

/// Returns `true` for AQW's internal keepalive/ping/ack frames (`~p`, `~a93`, ...)
/// so they don't clutter the Sniffer log while still passing through the proxy.
fn is_keepalive_noise(content: &str) -> bool {
    content.starts_with('~')
}

/// Splits raw TCP chunks into NUL-terminated SmartFox packets and passes each through `CaptureProxy`.
#[derive(Default)]
pub struct Stream {
    /// The start of an unfinished packet. Never holds a NUL.
    pending: Vec<u8>,
    /// While the rest of a packet over `MAX_UNFINISHED` is being left out: its bytes so far.
    /// 0 = not doing that.
    leaving_out: usize,
}

/// Where the first NUL of `bytes` is.
fn find_nul(bytes: &[u8]) -> Option<usize> {
    let found = bytes.iter().position(|&b| b == 0);
    #[cfg(test)]
    tests::LOOKED_AT.with(|n| n.set(n.get() + found.map_or(bytes.len(), |at| at + 1)));
    found
}

impl Stream {
    /// Above this, a buffer kept for an unfinished packet is given back once it is used up.
    const KEEP_CAPACITY: usize = 256 * 1024;

    /// -> the bytes to pass on: every whole packet of what was waiting plus `chunk`, each as
    /// the interceptors left it (blocked ones and empty ones left out), NUL-terminated. An
    /// unfinished packet at the end waits for the next chunk, up to `MAX_UNFINISHED` (see
    /// `hold`).
    pub fn filter(&mut self, proxy: &CaptureProxy, mut chunk: Vec<u8>, outbound: bool) -> Vec<u8> {
        if self.leaving_out > 0 {
            let Some(nul) = find_nul(&chunk) else {
                self.leaving_out = self.leaving_out.saturating_add(chunk.len());
                return Vec::new();
            };
            tracing::debug!(
                outbound,
                bytes = self.leaving_out.saturating_add(nul),
                "the packet over the size limit ended"
            );
            self.leaving_out = 0;
            chunk.drain(..=nul);
        }
        if !self.pending.is_empty() {
            // What waits has no NUL, so only the new bytes are searched.
            let Some(nul) = find_nul(&chunk) else {
                self.hold(&chunk, outbound);
                return Vec::new();
            };
            let first_nul = self.pending.len() + nul;
            self.pending.extend_from_slice(&chunk);
            let (out, used) = Self::split(proxy, &self.pending, Some(first_nul), outbound);
            let out = out.unwrap_or_else(|| self.pending[..used].to_vec());
            self.pending.drain(..used);
            if self.pending.is_empty() && self.pending.capacity() > Self::KEEP_CAPACITY {
                self.pending = Vec::new();
            }
            self.hold(&[], outbound);
            return out;
        }
        // Nothing waiting (the usual case): the chunk is split where it lies, and when every
        // packet in it passes as it came, the chunk itself goes on, without a copy.
        let (out, used) = Self::split(proxy, &chunk, find_nul(&chunk), outbound);
        if used < chunk.len() {
            self.hold(&chunk[used..], outbound);
        }
        match out {
            Some(out) => out,
            None => {
                chunk.truncate(used);
                chunk
            }
        }
    }

    /// Keeps `more` of an unfinished packet until the rest of it comes. One that grows past
    /// `MAX_UNFINISHED` is left out up to and with its NUL, like a blocked packet, and the
    /// connection goes on with the packet after it. Passing the bytes on as they come would only
    /// move the growth into the game's own socket buffer, which also waits for the NUL, and would
    /// send a message to the server that nothing checked. Passing on a part of it would give the
    /// game a message that is cut in the middle.
    fn hold(&mut self, more: &[u8], outbound: bool) {
        let size = self.pending.len() + more.len();
        if size <= MAX_UNFINISHED {
            self.pending.extend_from_slice(more);
            return;
        }
        self.pending = Vec::new();
        self.leaving_out = size;
        tracing::debug!(
            outbound,
            bytes = size,
            limit = MAX_UNFINISHED,
            "an unfinished packet is over the size limit: it is left out"
        );
    }

    /// Runs every whole packet of `bytes` through the proxy; `nul` is where the first one ends.
    /// -> (the bytes to pass on, or `None` when they are exactly `bytes[..used]`; how many bytes
    /// the whole packets took).
    fn split(
        proxy: &CaptureProxy,
        bytes: &[u8],
        mut nul: Option<usize>,
        outbound: bool,
    ) -> (Option<Vec<u8>>, usize) {
        let mut out: Option<Vec<u8>> = None;
        let mut start = 0usize;
        while let Some(end) = nul {
            let body = &bytes[start..end];
            let packet_start = start;
            start = end + 1;
            nul = find_nul(&bytes[start..]).map(|at| start + at);
            if body.is_empty() {
                // Left out, as before: from here on the output is not the input.
                out.get_or_insert_with(|| bytes[..packet_start].to_vec());
                continue;
            }
            match proxy.process(body, outbound) {
                Some(Cow::Borrowed(_)) if out.is_none() => {}
                Some(processed) => {
                    let out = out.get_or_insert_with(|| bytes[..packet_start].to_vec());
                    out.extend_from_slice(&processed);
                    out.push(0);
                }
                None => {
                    out.get_or_insert_with(|| bytes[..packet_start].to_vec());
                }
            }
        }
        (out, start)
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

const fn build_base64_decode_table() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 64 {
        table[BASE64[i] as usize] = i as u8;
        i += 1;
    }
    table
}

const BASE64_DECODE: [u8; 256] = build_base64_decode_table();

/// Decompresses AQW's compressed server packets: `'Z'` followed by Base64-encoded zlib data.
pub fn unpack(raw: &str) -> Option<String> {
    let body = raw.strip_prefix('Z')?;
    let body = body.trim_end_matches('=');
    if body.len() * 3 / 4 < 8 || body.chars().any(|c| c as u32 > 255) {
        return None;
    }
    let mut bytes = Vec::with_capacity(body.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0u32);
    for b in body.bytes() {
        let value = u32::from(BASE64_DECODE[b as usize]);
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    // (Room for a typical deflate ratio up front: fewer regrowths while inflating.)
    let mut inflated = Vec::with_capacity((bytes.len() * 4).min(MAX_INFLATED as usize));
    ZlibDecoder::new(&bytes[..])
        .take(MAX_INFLATED + 1)
        .read_to_end(&mut inflated)
        .ok()?;
    if inflated.len() as u64 > MAX_INFLATED {
        return None;
    }
    // Valid UTF-8 (the usual case) keeps its buffer; anything else is converted as before.
    Some(match String::from_utf8(inflated) {
        Ok(text) => text,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

/// Re-compresses an edited server packet back into AQW's `'Z'` + Base64(zlib) wire format.
pub fn pack(text: &str) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    let _ = encoder.write_all(text.as_bytes());
    let data = encoder.finish().unwrap_or_default();
    let mut out = Vec::with_capacity(1 + data.len().div_ceil(3) * 4);
    out.push(b'Z');
    for chunk in data.chunks(3) {
        let n = ((chunk[0] as u32) << 16)
            | ((*chunk.get(1).unwrap_or(&0) as u32) << 8)
            | (*chunk.get(2).unwrap_or(&0) as u32);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(BASE64[((n >> (18 - 6 * i)) as usize) & 63]);
            } else {
                out.push(b'=');
            }
        }
    }
    out
}

/// The server message that sets the badge `packet` asks for, or None when `packet` is not exactly
/// `%xt%zm%setAchievement%{room}%ia{n}%{bit}%{0|1}%`.
fn badge_update(packet: &str) -> Option<String> {
    let body = packet.trim_end_matches('\0').trim().strip_prefix("%xt%zm%setAchievement%")?;
    let parts: Vec<&str> = body.strip_suffix('%')?.split('%').collect();
    let [_room, field, bit, value] = parts[..] else { return None };
    let digits = field.strip_prefix("ia")?;
    if !(1..=2).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let bit = bit.parse::<u8>().ok().filter(|b| *b < 32)?;
    let value = value.parse::<u8>().ok().filter(|v| *v < 2)?;
    Some(
        serde_json::json!({
            "t": "xt",
            "b": {"r": -1, "o": {"cmd": "setAchievement", "field": field, "index": bit, "value": value}},
        })
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_well_formed_badge_message_refreshes_the_window() {
        let v: serde_json::Value =
            serde_json::from_str(&badge_update("%xt%zm%setAchievement%15075%ia1%20%1%").unwrap()).unwrap();
        assert_eq!(
            v["b"]["o"],
            serde_json::json!({"cmd": "setAchievement", "field": "ia1", "index": 20, "value": 1})
        );
        for bad in [
            "%xt%zm%getDrop%1%5%",
            "%xt%zm%setAchievement%1%ia0%24%",
            "%xt%zm%setAchievement%1%ia0%32%1%",
            "%xt%zm%setAchievement%1%ia0%24%2%",
            "%xt%zm%setAchievement%1%intGold%24%1%",
            "%xt%zm%setAchievement%1%ia%24%1%",
            "%xt%zm%setAchievement%1%ia0%24%1%x%",
        ] {
            assert!(badge_update(bad).is_none(), "{bad}");
        }
    }

    thread_local! {
        /// How many bytes `find_nul` looked at on this thread.
        pub(super) static LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn logging_proxy() -> CaptureProxy {
        let proxy = CaptureProxy::default();
        proxy.start();
        proxy.set_logging(true);
        proxy
    }

    #[test]
    fn the_log_is_limited_by_bytes_and_the_oldest_go_first() {
        let proxy = logging_proxy();
        let size = LOG_MAX_BYTES / 8;
        for i in 0..20 {
            let packet = format!("{i:02}{}", "x".repeat(size - 2));
            assert!(proxy.process(packet.as_bytes(), false).is_some());
        }
        let (first, logged) = proxy.snapshot();
        // Exactly the limit fits; one byte more pushes the oldest out.
        assert_eq!((first, logged.len()), (12, 8));
        assert!(logged[0].packet.starts_with("12") && logged[7].packet.starts_with("19"));
        proxy.process(b"y", false);
        let (first, logged) = proxy.snapshot();
        assert_eq!((first, logged.len()), (13, 8));
        assert_eq!(logged[7].packet, "y");
        // Cleared, it has its whole room again.
        proxy.clear();
        assert_eq!(proxy.log.lock().bytes, 0);
        for _ in 0..8 {
            proxy.process(&vec![b'z'; size], false);
        }
        assert_eq!(proxy.snapshot().1.len(), 8);
    }

    #[test]
    fn the_log_still_holds_its_number_of_small_packets() {
        let proxy = logging_proxy();
        for i in 0..LOG_CAPACITY + 5 {
            proxy.process(format!("p{i}").as_bytes(), true);
        }
        let (first, logged) = proxy.snapshot();
        assert_eq!((first, logged.len()), (5, LOG_CAPACITY));
        assert_eq!(logged[0].packet, "p5");
        let held: usize = logged.iter().map(|p| p.packet.len()).sum();
        assert_eq!(proxy.log.lock().bytes, held);
    }

    #[test]
    fn a_packet_larger_than_the_log_is_cut_there_and_whole_for_the_game() {
        let proxy = logging_proxy();
        proxy.process(b"before", false);
        // Two-byte letters after one byte: the cut would fall inside a letter.
        let packet = format!("a{}", "\u{e9}".repeat(LOG_MAX_BYTES / 2));
        assert_eq!(packet.len(), LOG_MAX_BYTES + 1);
        let mut wire = packet.clone().into_bytes();
        wire.push(0);
        let out = Stream::default().filter(&proxy, wire.clone(), false);
        assert!(out == wire, "the game gets every byte");
        let (_, logged) = proxy.snapshot();
        assert_eq!(logged.len(), 2, "the other entries stay");
        assert_eq!(logged[0].packet, "before");
        let end = LOG_CUT_BYTES - 1;
        let note = format!(" [cut: the first {end} of {} bytes]", packet.len());
        assert!(logged[1].packet.ends_with(&note));
        assert!(logged[1].packet.strip_suffix(&note) == Some(&packet[..end]));
        // One of exactly the limit is kept whole.
        proxy.process(&packet.as_bytes()[..LOG_MAX_BYTES - 1], false);
        assert_eq!(proxy.snapshot().1.last().unwrap().packet.len(), LOG_MAX_BYTES - 1);
    }

    #[test]
    fn a_packet_that_never_ends_stops_growing_and_the_next_one_arrives() {
        for outbound in [true, false] {
            let proxy = logging_proxy();
            let mut stream = Stream::default();
            assert_eq!(stream.filter(&proxy, b"one\0".to_vec(), outbound), b"one\0");
            let chunk = vec![b'x'; 1024 * 1024];
            for _ in 0..(MAX_UNFINISHED / chunk.len()) * 3 {
                assert!(stream.filter(&proxy, chunk.clone(), outbound).is_empty());
                assert!(stream.pending.len() <= MAX_UNFINISHED);
            }
            assert_eq!(stream.pending.capacity(), 0, "its memory is given back");
            // Its end comes in the middle of a chunk: what follows is passed on as ever.
            let out = stream.filter(&proxy, b"end\0two\0thr".to_vec(), outbound);
            assert_eq!(out, b"two\0");
            assert_eq!(stream.filter(&proxy, b"ee\0".to_vec(), outbound), b"three\0");
            let (_, logged) = proxy.snapshot();
            let texts: Vec<_> = logged.iter().map(|p| p.packet.as_str()).collect();
            assert_eq!(texts, ["one", "two", "three"]);
        }
    }

    #[test]
    fn an_unfinished_packet_of_the_limit_still_passes_whole() {
        let proxy = CaptureProxy::default();
        let mut stream = Stream::default();
        let packet = vec![b'x'; MAX_UNFINISHED];
        assert!(stream.filter(&proxy, packet.clone(), false).is_empty());
        let out = stream.filter(&proxy, b"\0".to_vec(), false);
        assert!(out.len() == MAX_UNFINISHED + 1 && out[..MAX_UNFINISHED] == packet);
        // One byte over, in one chunk or as the tail behind waiting bytes, is left out.
        for start in [&b""[..], &b"on"[..]] {
            let mut stream = Stream::default();
            stream.filter(&proxy, start.to_vec(), false);
            let mut chunk = b"e\0".to_vec();
            chunk.resize(2 + MAX_UNFINISHED + 1, b'x');
            let out = stream.filter(&proxy, chunk, false);
            assert_eq!(out, [start, b"e\0"].concat());
            assert_eq!(stream.pending.capacity(), 0);
            assert_eq!(stream.filter(&proxy, b"x\0two\0".to_vec(), false), b"two\0");
        }
    }

    #[test]
    fn a_packet_in_many_chunks_is_searched_once() {
        let proxy = CaptureProxy::default();
        let mut wire = vec![b'x'; 200_000];
        wire.extend_from_slice(b"\0two\0thr");
        let mut stream = Stream::default();
        LOOKED_AT.with(|n| n.set(0));
        let mut out = Vec::new();
        for chunk in wire.chunks(7) {
            out.extend(stream.filter(&proxy, chunk.to_vec(), false));
        }
        assert!(out == wire[..wire.len() - 3]);
        assert_eq!(stream.pending, b"thr");
        assert_eq!(LOOKED_AT.with(|n| n.get()), wire.len(), "every byte once");
    }

    struct DropContains(&'static str);
    impl Interceptor for DropContains {
        fn intercept(&self, message: &mut MessageInfo, _outbound: bool) {
            if message.content.contains(self.0) {
                message.send = false;
            }
        }
    }

    #[test]
    fn stream_splits_and_blocks_packets() {
        let proxy = CaptureProxy::default();
        proxy.start();
        proxy.set_logging(true);
        proxy.add_interceptor(Arc::new(DropContains("secret")));

        let mut stream = Stream::default();
        let out = stream.filter(&proxy, b"%xt%zm%hi%1%\0%xt%zm%secret%1%\0".to_vec(), true);
        assert_eq!(out, b"%xt%zm%hi%1%\0");
        let (_, logged) = proxy.snapshot();
        assert_eq!(logged.len(), 2);
        assert_eq!(logged[0].direction(), "CLIENT");
        assert_eq!(logged[1].direction(), "BLOCK");

        // Independent client/server logging filter
        proxy.clear();
        proxy.set_logging_client(false);
        proxy.set_logging_server(true);
        let _ = stream.filter(&proxy, b"%xt%zm%hi%1%\0".to_vec(), true);
        let _ = stream.filter(&proxy, b"%xt%hi%1%\0".to_vec(), false);
        let (_, logged2) = proxy.snapshot();
        assert_eq!(logged2.len(), 1);
        assert_eq!(logged2[0].direction(), "SERVER");
    }

    /// The splitting as it was before the copy-free path, to compare with.
    fn filter_as_before(
        pending: &mut Vec<u8>,
        proxy: &CaptureProxy,
        chunk: Vec<u8>,
        outbound: bool,
    ) -> Vec<u8> {
        pending.extend_from_slice(&chunk);
        let mut out = Vec::new();
        let mut start = 0usize;
        while let Some(rel) = pending[start..].iter().position(|&b| b == 0) {
            let end = start + rel;
            let body = &pending[start..end];
            start = end + 1;
            if body.is_empty() {
                continue;
            }
            if let Some(processed) = proxy.process(body, outbound) {
                out.extend_from_slice(&processed);
                out.push(0);
            }
        }
        if start > 0 {
            pending.drain(..start);
        }
        out
    }

    /// Drops packets containing "drop", rewrites "edit" to "EDITED".
    struct DropAndEdit;
    impl Interceptor for DropAndEdit {
        fn intercept(&self, message: &mut MessageInfo, _outbound: bool) {
            if message.content.contains("drop") {
                message.send = false;
            } else if message.content.contains("edit") {
                message.content = message.content.replace("edit", "EDITED");
                message.invalidate_json_cache();
            }
        }
    }

    /// A small deterministic generator (no extra test dependency).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    #[test]
    fn stream_output_is_byte_for_byte_what_it_was() {
        let proxy = CaptureProxy::default();
        proxy.start();
        proxy.add_interceptor(Arc::new(DropAndEdit));
        let packed_edit = pack("{\"cmd\":\"edit this compressed one, long enough\"}");
        let packed_plain = pack("{\"cmd\":\"a compressed one left as it is\"}");
        let packed_drop = pack("{\"cmd\":\"drop this compressed one, long enough\"}");
        let words: [&[u8]; 12] = [
            &packed_edit,
            &packed_plain,
            &packed_drop,
            b"%xt%zm%hi%1%",
            b"drop me",
            b"edit me",
            b"",
            b"{\"t\":\"xt\"}",
            b"\xff\xfe not utf8",
            b"<msg t='sys'/>",
            b"edit",
            b"plain",
        ];
        let mut rng = Lcg(7);
        for outbound in [true, false] {
            for round in 0..400 {
                // A stream of packets, cut into chunks at random places.
                let mut wire = Vec::new();
                for _ in 0..(rng.next() % 12) {
                    wire.extend_from_slice(words[(rng.next() % 12) as usize]);
                    wire.push(0);
                }
                if round % 3 == 0 {
                    // An unfinished packet at the end.
                    wire.extend_from_slice(b"%xt%partial");
                }
                let mut chunks = Vec::new();
                let mut at = 0;
                while at < wire.len() {
                    let len = 1 + (rng.next() as usize % 20);
                    let end = (at + len).min(wire.len());
                    chunks.push(wire[at..end].to_vec());
                    at = end;
                }
                let mut stream = Stream::default();
                let mut pending = Vec::new();
                for chunk in chunks {
                    let new = stream.filter(&proxy, chunk.clone(), outbound);
                    let old = filter_as_before(&mut pending, &proxy, chunk, outbound);
                    assert_eq!(new, old, "round {round}, outbound {outbound}");
                    assert_eq!(stream.pending, pending);
                }
            }
        }
    }

    #[test]
    fn unchanged_packets_pass_without_a_copy() {
        let proxy = CaptureProxy::default();
        proxy.start();
        proxy.add_interceptor(Arc::new(DropAndEdit));
        let chunk = b"%xt%a%\0%xt%b%\0%xt%c".to_vec();
        let ptr = chunk.as_ptr();
        let mut stream = Stream::default();
        let out = stream.filter(&proxy, chunk, true);
        assert_eq!(out, b"%xt%a%\0%xt%b%\0");
        assert_eq!(out.as_ptr(), ptr, "the chunk itself went on");
        assert_eq!(stream.pending, b"%xt%c");
        // Whole packets only: nothing is set aside either.
        let chunk = b"%xt%a%\0%xt%b%\0".to_vec();
        let ptr = chunk.as_ptr();
        let mut stream = Stream::default();
        let out = stream.filter(&proxy, chunk, true);
        assert_eq!(out.as_ptr(), ptr);
        assert_eq!(stream.pending.capacity(), 0);
    }

    #[test]
    fn a_closing_connection_leaves_the_next_ones_sink_alone() {
        struct NullSink;
        impl PacketSink for NullSink {
            fn send_to_server(&self, _bytes: Vec<u8>) -> Result<(), String> {
                Ok(())
            }
            fn send_to_client(&self, _bytes: Vec<u8>) -> Result<(), String> {
                Ok(())
            }
        }
        let proxy = CaptureProxy::default();
        let old = proxy.set_sink(Arc::new(NullSink));
        let new = proxy.set_sink(Arc::new(NullSink));
        // The old connection's tasks end after the new one connected.
        proxy.clear_sink_of(old);
        assert!(proxy.is_socket_connected(), "the new connection's sink was cleared");
        assert!(proxy.send_to_server("%xt%zm%hi%1%").is_ok());
        proxy.clear_sink_of(new);
        assert!(!proxy.is_socket_connected());
    }

    #[test]
    fn an_interceptor_may_add_and_remove_interceptors_while_a_packet_runs() {
        struct Adder(Arc<CaptureProxy>);
        impl Interceptor for Adder {
            fn intercept(&self, message: &mut MessageInfo, _outbound: bool) {
                if message.content == "add" {
                    // Held the read lock across this before: a deadlock.
                    self.0.add_interceptor(Arc::new(DropContains("never")));
                }
            }
        }
        let proxy = Arc::new(CaptureProxy::default());
        proxy.start();
        proxy.add_interceptor(Arc::new(Adder(proxy.clone())));
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = proxy.clone();
        std::thread::spawn(move || {
            let out = worker.process(b"add", true).map(|c| c.into_owned());
            let _ = tx.send(out);
        });
        let out = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("deadlocked");
        assert_eq!(out.as_deref(), Some(&b"add"[..]));
        assert_eq!(proxy.interceptor_count(), 2);
    }

    #[test]
    fn detach_lets_late_packets_through_untouched() {
        let proxy = CaptureProxy::default();
        proxy.start();
        proxy.add_interceptor(Arc::new(DropContains("secret")));
        proxy.detach();
        assert_eq!(proxy.interceptor_count(), 0);
        assert!(!proxy.is_socket_connected());
        let mut stream = Stream::default();
        let out = stream.filter(&proxy, b"%xt%secret%\0".to_vec(), false);
        assert_eq!(out, b"%xt%secret%\0");
    }

    #[test]
    fn unpack_keeps_invalid_utf8_conversion_as_before() {
        let text = "caf\u{e9} \u{1F600}";
        let packed = String::from_utf8(pack(text)).unwrap();
        assert_eq!(unpack(&packed).as_deref(), Some(text));
    }

    #[test]
    fn unpacks_and_packs_aqw_z_base64_zlib_packets() {
        let sample = r#"{"t":"xt","b":{"r":-1,"o":{"cmd":"moveToArea","areaId":121135,"strMapName":"battleon"}}}"#;
        let packed = pack(sample);
        let packed_str = String::from_utf8(packed).unwrap();
        assert!(packed_str.starts_with('Z'));
        let unpacked = unpack(&packed_str).expect("should unpack Z+base64+zlib");
        assert_eq!(unpacked, sample);
    }
}
