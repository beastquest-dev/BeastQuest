//! The control server's sockets: the path listener (`control.sock` plus a per-launch token) and
//! connections handed to helpers the app launches. One reader thread, one writer thread and
//! one worker thread per request in flight; nothing here runs on the app's main thread.

use crate::home_path::HomeDisplay;
use super::caps::{Cap, Caps, Role};
use super::catalogue::{self, RunsOn};
use super::events::{BotEvent, EventKind};
use super::exec::{self, Call, ControlHost, Session};
use super::protocol::{
    self, ControlError, ErrorCode, HELLO_TIMEOUT_MS, MAX_CLIENT_FRAME, MAX_IN_FLIGHT, MAX_SERVER_FRAME,
    MAX_TIMEOUT_MS, PROTOCOL_VERSION, Params,
};
use super::redact::redact;
use super::permit::Permit;
use super::registry::TabChange;
use super::{CONTROL_FD_ENV, CONTROL_TAB_ENV, SOCKET_NAME, TOKEN_NAME};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const MAX_CONNECTIONS: usize = 16;
const WRITE_QUEUE: usize = 512;
/// Threads one client can have at work, the ones whose request was already answered included.
/// Twice the requests in flight: a timed out request frees its slot at once, and a game call
/// that hangs must not lock the client out.
const MAX_WORKERS: usize = 2 * MAX_IN_FLIGHT;
/// What may wait for one client in all: every answer it can ask for at once, and the events.
const MAX_BACKLOG_BYTES: usize = (MAX_IN_FLIGHT + 1) * MAX_SERVER_FRAME;
/// Room in each client's queue that events never use, so answers, pongs and the closing `bye`
/// still fit while events pile up.
const ANSWER_RESERVE: usize = 64;
/// How long the writer thread waits on a client that does not read before dropping it.
const WRITE_WAIT: Duration = Duration::from_secs(10);
const WATCHDOG_TICK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnKind {
    /// Came in through `control.sock` with the token.
    Path,
    /// A socket handed to a helper the app launched.
    Inherited,
}

/// One connection as the Options window shows it.
#[derive(Clone, Debug)]
pub struct ClientInfo {
    pub session: u64,
    pub client: String,
    pub role: Role,
    pub kind: ConnKind,
    pub tab: Option<u64>,
    pub in_flight: usize,
}

struct InFlight {
    op: &'static str,
    run: Arc<AtomicBool>,
    /// Set by whoever sends the one answer (the worker, the watchdog, a cancel or a stop).
    answered: AtomicBool,
    deadline: Instant,
    tab: Option<u64>,
    /// An agent's request that only the owner's risky switch allowed.
    risky: bool,
    /// Why an `ANSWERED_BY_WORKER` request was told to stop (a timeout, a stop).
    ended: Mutex<Option<ControlError>>,
}

/// Requests whose own worker always gives the answer: it says in time whether anything is
/// held, where an early "cancelled" could cross a hold that was just made or ended. Their id
/// stays in flight until then.
const ANSWERED_BY_WORKER: [&str; 3] = ["options.hold", "options.release", "perf.settings.hold"];

impl InFlight {
    fn claim(&self) -> bool {
        !self.answered.swap(true, Ordering::AcqRel)
    }
}

#[derive(Default)]
struct Subs {
    mask: u32,
    tabs: Option<HashSet<u64>>,
}

#[derive(Default)]
struct EventSeq {
    seq: u64,
    dropped: u64,
}

/// Notes a helper may send in one burst, and how many a second after that.
const NOTE_BURST: f64 = 20.0;
const NOTE_RATE: f64 = 10.0;

/// A token bucket for one connection's notes and message-box lines.
pub(super) struct NoteBudget {
    tokens: f64,
    last: Instant,
    dropped: u64,
}

impl NoteBudget {
    pub(super) fn new() -> Self {
        Self { tokens: NOTE_BURST, last: Instant::now(), dropped: 0 }
    }

    /// `Some(notes dropped since the last one let through)` when this note may go, else `None`.
    pub(super) fn take(&mut self) -> Option<u64> {
        let now = Instant::now();
        self.tokens = (self.tokens + now.duration_since(self.last).as_secs_f64() * NOTE_RATE).min(NOTE_BURST);
        self.last = now;
        if self.tokens < 1.0 {
            self.dropped += 1;
            return None;
        }
        self.tokens -= 1.0;
        Some(std::mem::take(&mut self.dropped))
    }
}

/// What the server has heard from a launched helper.
#[derive(Debug, Default)]
pub struct HelperSignals {
    /// Its `hello` was accepted: the connection came up.
    pub connected: AtomicBool,
    /// It said the script runs (compiling is over).
    pub running: AtomicBool,
    /// A stop asked for before the connection came up: the tab and the reason.
    pub stop: Mutex<Option<(u64, String)>>,
}

/// What the writer thread is handed.
enum Out {
    Frame(String),
    /// Everything queued before this is written, then the socket is closed.
    HangUp,
}

impl Out {
    fn len(&self) -> usize {
        match self {
            Out::Frame(text) => text.len(),
            Out::HangUp => 0,
        }
    }
}

/// What waits for the writer, in frames and in bytes.
#[derive(Default)]
struct Backlog {
    frames: AtomicUsize,
    bytes: AtomicUsize,
}

impl Backlog {
    fn add(&self, bytes: usize) {
        self.frames.fetch_add(1, Ordering::AcqRel);
        self.bytes.fetch_add(bytes, Ordering::AcqRel);
    }

    fn sub(&self, bytes: usize) {
        self.frames.fetch_sub(1, Ordering::AcqRel);
        self.bytes.fetch_sub(bytes, Ordering::AcqRel);
    }

    /// An event is let in only while there is room for the answers that must still arrive, and
    /// while everything waiting stays under the size of one frame.
    fn takes_event(&self, bytes: usize) -> bool {
        self.frames.load(Ordering::Acquire) < WRITE_QUEUE - ANSWER_RESERVE
            && self.bytes.load(Ordering::Acquire).saturating_add(bytes) <= MAX_SERVER_FRAME
    }
}

/// One running worker thread; dropping it gives the place back.
struct WorkerSlot(Arc<AtomicUsize>);

impl WorkerSlot {
    fn take(workers: &Arc<AtomicUsize>) -> Option<Self> {
        workers
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_WORKERS).then_some(n + 1))
            .ok()?;
        Some(Self(workers.clone()))
    }
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Conn {
    session: Session,
    kind: ConnKind,
    out: SyncSender<Out>,
    /// What is queued and not yet written (the writer counts it down).
    queued: Arc<Backlog>,
    /// Threads working for this client. A request that was answered early (a timeout, a cancel)
    /// may still be running, so this and not `in_flight` is what the thread limit counts.
    workers: Arc<AtomicUsize>,
    stream: UnixStream,
    in_flight: Mutex<HashMap<i64, Arc<InFlight>>>,
    subs: Mutex<Subs>,
    events: Mutex<EventSeq>,
    notes: Arc<Mutex<NoteBudget>>,
    closed: AtomicBool,
    /// Set for a launched helper the launcher watches.
    signals: Option<Arc<HelperSignals>>,
}

impl Conn {
    /// Drops the client now: both directions shut, nothing more is written.
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Says `bye` and ends the connection without waiting: the reader stops now, the writer
    /// sends what is queued (the `bye` last) and closes. A client with a full queue is dropped.
    fn hang_up(&self, bye: &Value) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let queued = self.queue(Out::Frame(bye.to_string())) && self.queue(Out::HangUp);
        let how = if queued { std::net::Shutdown::Read } else { std::net::Shutdown::Both };
        let _ = self.stream.shutdown(how);
    }

    fn queue(&self, out: Out) -> bool {
        let bytes = out.len();
        if self.queued.bytes.load(Ordering::Acquire).saturating_add(bytes) > MAX_BACKLOG_BYTES {
            return false;
        }
        self.queued.add(bytes);
        match self.out.try_send(out) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.queued.sub(bytes);
                false
            }
        }
    }

    /// Queues a frame that must arrive (answers, stops, pongs). Never waits: a client whose
    /// queue is full is not reading, and is dropped so it cannot hold up the thread sending.
    fn send(&self, frame: &Value) {
        let mut text = frame.to_string();
        if text.len() > MAX_SERVER_FRAME {
            let id = frame.get("id").and_then(Value::as_i64).unwrap_or(0);
            text = protocol::res_err(
                id,
                &ControlError::new(ErrorCode::Internal, "the answer is larger than 16 MiB"),
            )
            .to_string();
        }
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if !self.queue(Out::Frame(text)) {
            tracing::warn!("[Control] session {} stopped reading; dropped", self.session.id);
            self.close();
        }
    }

    fn answer(&self, id: i64, result: Result<Value, ControlError>) {
        let frame = match result {
            Ok(v) => protocol::res_ok(id, v),
            Err(e) => protocol::res_err(id, &e),
        };
        self.send(&frame);
    }

    /// Ends one request with `err` if nobody answered it yet, tells its command to stop, and
    /// frees its slot (a command that ignores the stop no longer counts against the limit).
    fn end(&self, id: i64, entry: &Arc<InFlight>, err: ControlError) {
        if ANSWERED_BY_WORKER.contains(&entry.op) {
            entry.ended.lock().get_or_insert(err);
            entry.run.store(false, Ordering::Release);
            return;
        }
        entry.run.store(false, Ordering::Release);
        if entry.claim() {
            self.answer(id, Err(err));
        }
        let mut map = self.in_flight.lock();
        if map.get(&id).is_some_and(|e| Arc::ptr_eq(e, entry)) {
            map.remove(&id);
        }
    }

    /// An app event (no tab) goes to every connection that subscribed to its kind, whatever
    /// `tabs` it named, except launched helpers, which hear only their own tab.
    fn wants_app(&self, kind: EventKind) -> bool {
        self.session.role != Role::Script && self.subs.lock().mask & kind.bit() != 0
    }

    fn wants(&self, tab: u64, kind: EventKind) -> bool {
        // A launched helper hears only its own tab, whatever it subscribed to.
        if self.session.role == Role::Script && self.session.default_tab != Some(tab) {
            return false;
        }
        let subs = self.subs.lock();
        subs.mask & kind.bit() != 0 && subs.tabs.as_ref().is_none_or(|t| t.contains(&tab))
    }

    /// Never blocks: an event that would eat into the answer reserve is dropped and counted.
    /// `tab` is `None` for an app event; its frame says `"tab": null`.
    fn push_event(&self, tab: Option<u64>, event: &BotEvent) {
        let mut seq = self.events.lock();
        let mut frame = json!({
            "t": "event",
            "event": event.kind.as_str(),
            "tab": tab,
            "seq": seq.seq + 1,
            "time": chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
            "data": event.data,
        });
        if seq.dropped > 0 {
            frame["dropped"] = json!(seq.dropped);
        }
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let text = frame.to_string();
        if self.queued.takes_event(text.len()) && self.queue(Out::Frame(text)) {
            seq.seq += 1;
            seq.dropped = 0;
        } else {
            seq.dropped += 1;
        }
    }

    fn info(&self) -> ClientInfo {
        ClientInfo {
            session: self.session.id,
            client: self.session.client.clone(),
            role: self.session.role,
            kind: self.kind,
            tab: self.session.default_tab,
            in_flight: self.in_flight.lock().len(),
        }
    }
}

struct PendingHello {
    deadline: Instant,
    stream: UnixStream,
    done: Arc<AtomicBool>,
}

struct PathListener {
    /// Which opening of the listener this is; a connection accepted by an earlier one is
    /// refused when it finishes its hello late.
    epoch: u64,
    /// Device and inode of the socket this listener made, and the token it wrote: `close`
    /// removes those files only while they are still these.
    socket_id: (u64, u64),
    token: String,
    dir: PathBuf,
    stop: UnixStream,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The control server. Lives as long as the app; the path listener opens and closes with the
/// Options switch, while launched helpers work whatever the switch says.
pub struct ControlServer {
    host: Arc<ControlHost>,
    conns: Mutex<HashMap<u64, Arc<Conn>>>,
    next_session: AtomicU64,
    listener: Mutex<Option<PathListener>>,
    token: Mutex<Option<String>>,
    /// Per tab, the id of the server's subscription on that tab's `EventHub`.
    tab_subs: Mutex<HashMap<u64, (Weak<crate::Bot>, u64)>>,
    /// The server's subscription on the app hub (`ControlHost::app_events`).
    app_sub: Mutex<Option<u64>>,
    watcher: Mutex<Option<u64>>,
    /// Held across computing and applying the event mask, so two changes cannot apply out of
    /// order and leave a client's events switched off.
    mask_lock: Mutex<()>,
    next_epoch: AtomicU64,
    /// Connections still in their hello: the watchdog closes each one whose whole hello takes
    /// longer than `HELLO_TIMEOUT_MS`, however slowly its bytes drip in.
    pending: Mutex<Vec<PendingHello>>,
    /// Launched helpers and their tabs, so a stop also reaches one that is not connected yet.
    launched: Mutex<Vec<(u64, Weak<HelperSignals>)>>,
    version: String,
}

impl ControlServer {
    pub fn new(host: Arc<ControlHost>, version: impl Into<String>) -> Arc<Self> {
        host.owned_by(&host);
        let server = Arc::new(Self {
            host,
            conns: Mutex::new(HashMap::new()),
            next_session: AtomicU64::new(0),
            listener: Mutex::new(None),
            token: Mutex::new(None),
            tab_subs: Mutex::new(HashMap::new()),
            watcher: Mutex::new(None),
            app_sub: Mutex::new(None),
            mask_lock: Mutex::new(()),
            next_epoch: AtomicU64::new(0),
            pending: Mutex::new(Vec::new()),
            launched: Mutex::new(Vec::new()),
            version: version.into(),
        });
        let weak = Arc::downgrade(&server);
        let watch_id = server.host.registry.watch(Arc::new(move |change: &TabChange| {
            if let Some(s) = weak.upgrade() {
                match change {
                    TabChange::Added(tab, bot) => s.attach_tab(*tab, bot),
                    TabChange::Removed(tab) => s.detach_tab(*tab),
                }
            }
        }));
        *server.watcher.lock() = Some(watch_id);
        for (tab, bot) in server.host.registry.all() {
            server.attach_tab(tab, &bot);
        }
        server.attach_app();
        let weak = Arc::downgrade(&server);
        let _ = std::thread::Builder::new()
            .name("control-watchdog".into())
            .spawn(move || {
                while let Some(s) = weak.upgrade() {
                    s.expire_requests();
                    drop(s);
                    std::thread::sleep(WATCHDOG_TICK);
                }
            });
        server
    }

    pub fn host(&self) -> &Arc<ControlHost> {
        &self.host
    }

    /// The owner's "Allow risky actions for AI agents" switch. Turning it off ends every
    /// agent request that only it allowed, then takes back plugins and scripts it allowed
    /// (`ControlHost::set_risky_for_agents`). Never waits on a client.
    pub fn set_risky_for_agents(&self, allowed: bool) {
        if !allowed {
            // The flag first, so no new risky request starts while these end.
            self.host.set_risky_for_agents(false);
            for conn in self.conn_list() {
                let entries: Vec<(i64, Arc<InFlight>)> =
                    conn.in_flight.lock().iter().filter(|(_, e)| e.risky).map(|(i, e)| (*i, e.clone())).collect();
                for (id, e) in entries {
                    let msg = format!("{} was cancelled: the owner turned risky actions for AI agents off", e.op);
                    conn.end(id, &e, ControlError::new(ErrorCode::Cancelled, msg));
                }
            }
            return;
        }
        self.host.set_risky_for_agents(true);
    }

    // ---------------------------------------------------------------- tabs and events

    /// The mask the server's subscription on every tab needs: what any client wants, plus
    /// stop requests (always).
    fn wanted_mask(&self) -> u32 {
        let conns: Vec<Arc<Conn>> = self.conns.lock().values().cloned().collect();
        conns
            .iter()
            .fold(EventKind::ScriptStopRequested.bit(), |m, c| m | c.subs.lock().mask)
    }

    /// The mask the server's subscription on the app hub needs: the app kinds that a client
    /// other than a launched helper wants (helpers never get app events).
    fn wanted_app_mask(&self) -> u32 {
        let conns: Vec<Arc<Conn>> = self.conns.lock().values().cloned().collect();
        conns
            .iter()
            .filter(|c| c.session.role != Role::Script)
            .fold(0, |m, c| m | c.subs.lock().mask)
            & EventKind::app_mask()
    }

    fn attach_tab(self: &Arc<Self>, tab: u64, bot: &Arc<crate::Bot>) {
        let _order = self.mask_lock.lock();
        let mask = self.wanted_mask();
        let weak = Arc::downgrade(self);
        let id = bot.events.subscribe(
            mask,
            Arc::new(move |ev: &BotEvent| {
                if let Some(s) = weak.upgrade() {
                    s.on_event(tab, ev);
                }
            }),
        );
        let old = self.tab_subs.lock().insert(tab, (Arc::downgrade(bot), id));
        if let Some((old_bot, old_id)) = old
            && let Some(b) = old_bot.upgrade()
        {
            b.events.unsubscribe(old_id);
        }
    }

    /// Subscribes to the app hub, with or without a tab open.
    fn attach_app(self: &Arc<Self>) {
        let _order = self.mask_lock.lock();
        let mask = self.wanted_app_mask();
        let weak = Arc::downgrade(self);
        let id = self.host.app_events().subscribe(
            mask,
            Arc::new(move |ev: &BotEvent| {
                if let Some(s) = weak.upgrade() {
                    s.on_app_event(ev);
                }
            }),
        );
        if let Some(old) = self.app_sub.lock().replace(id) {
            self.host.app_events().unsubscribe(old);
        }
    }

    /// Like `on_event` for an event of no tab: only flags and non-blocking queue sends.
    fn on_app_event(&self, ev: &BotEvent) {
        for conn in self.conn_list() {
            if conn.wants_app(ev.kind) {
                conn.push_event(None, ev);
            }
        }
    }

    fn detach_tab(&self, tab: u64) {
        let old = self.tab_subs.lock().remove(&tab);
        if let Some((bot, id)) = old
            && let Some(b) = bot.upgrade()
        {
            b.events.unsubscribe(id);
        }
        // A helper working on the tab is told to stop (its calls end `stopped`; the launcher ends
        // its process if it does not); any other request on the tab ends now.
        self.stop_scripts_on(tab, "the tab was closed", &self.conn_list());
        for conn in self.conn_list() {
            let entries: Vec<(i64, Arc<InFlight>)> = conn
                .in_flight
                .lock()
                .iter()
                .filter(|(_, e)| e.tab == Some(tab))
                .map(|(id, e)| (*id, e.clone()))
                .collect();
            for (id, e) in entries {
                conn.end(id, &e, ControlError::new(ErrorCode::NoTab, format!("tab {tab} was closed")));
            }
        }
    }

    fn refresh_masks(&self) {
        let _order = self.mask_lock.lock();
        let mask = self.wanted_mask();
        let subs: Vec<(Weak<crate::Bot>, u64)> = self.tab_subs.lock().values().cloned().collect();
        for (bot, id) in subs {
            if let Some(b) = bot.upgrade() {
                b.events.set_mask(id, mask);
            }
        }
        if let Some(id) = *self.app_sub.lock() {
            self.host.app_events().set_mask(id, self.wanted_app_mask());
        }
    }

    /// Runs on whatever thread published the event (possibly under the game state's lock):
    /// only flags and non-blocking queue sends here.
    fn on_event(&self, tab: u64, ev: &BotEvent) {
        let reason = ev.data.get("reason").and_then(Value::as_str).unwrap_or("Stop was pressed");
        if ev.kind == EventKind::ScriptStopRequested {
            // Noted before the connections are listed: a helper that joins in between either is
            // in the list or finds the note.
            for (_, s) in self.launched.lock().iter().filter(|(t, _)| *t == tab) {
                if let Some(s) = s.upgrade() {
                    *s.stop.lock() = Some((tab, reason.to_string()));
                }
            }
        }
        let conns = self.conn_list();
        if ev.kind == EventKind::ScriptStopRequested {
            self.stop_scripts_on(tab, reason, &conns);
        }
        for conn in conns {
            if !conn.wants(tab, ev.kind) {
                continue;
            }
            let caps = self.host.effective_caps(&conn.session);
            if ev.kind.is_packet() && !caps.has(Cap::PacketsRead) {
                continue;
            }
            conn.push_event(Some(tab), ev);
        }
    }

    /// Ends the blocking calls of script connections working on `tab` and sends them `stop`.
    fn stop_scripts_on(&self, tab: u64, reason: &str, conns: &[Arc<Conn>]) {
        let active = self.host.registry.active_id();
        for conn in conns.iter().filter(|c| c.session.role == Role::Script) {
            let entries: Vec<(i64, Arc<InFlight>)> = conn
                .in_flight
                .lock()
                .iter()
                .filter(|(_, e)| e.tab == Some(tab))
                .map(|(id, e)| (*id, e.clone()))
                .collect();
            let on_tab = !entries.is_empty()
                || match conn.session.default_tab {
                    Some(t) => t == tab,
                    None => active == Some(tab),
                };
            if !on_tab {
                continue;
            }
            for (_, e) in &entries {
                e.run.store(false, Ordering::Release);
            }
            // The stop goes first, so a helper reading in order learns why its calls end.
            conn.send(&json!({"t": "stop", "tab": tab, "reason": reason}));
            if conn.closed.load(Ordering::Acquire) {
                continue;
            }
            for (id, e) in &entries {
                let msg = format!("{} was ended by a stop request: {reason}", e.op);
                let err = ControlError::new(ErrorCode::Stopped, msg);
                // `end` never waits: a full queue drops the client.
                conn.end(*id, e, err);
            }
        }
    }

    fn conn_list(&self) -> Vec<Arc<Conn>> {
        self.conns.lock().values().cloned().collect()
    }

    fn expire_requests(&self) {
        let now = Instant::now();
        self.pending.lock().retain(|p| {
            if p.done.load(Ordering::Acquire) {
                return false;
            }
            if p.deadline <= now {
                let _ = p.stream.shutdown(std::net::Shutdown::Both);
                return false;
            }
            true
        });
        for conn in self.conn_list() {
            let late: Vec<(i64, Arc<InFlight>)> = conn
                .in_flight
                .lock()
                .iter()
                .filter(|(_, e)| e.deadline <= now && !e.answered.load(Ordering::Acquire))
                .map(|(id, e)| (*id, e.clone()))
                .collect();
            for (id, e) in late {
                conn.end(
                    id,
                    &e,
                    ControlError::new(ErrorCode::Timeout, format!("{} did not finish in time", e.op)),
                );
            }
        }
    }

    // ---------------------------------------------------------------- the path listener

    /// Opens `<dir>/control.sock` and writes a new `<dir>/token`. Closes a listener already
    /// open. Returns the socket path.
    ///
    /// When it cannot, the reason (in plain words) is also left in `<dir>/last-error` (0600) for
    /// the CLI to show; a start that works removes it.
    pub fn open(self: &Arc<Self>, dir: &Path) -> io::Result<PathBuf> {
        self.close();
        match self.open_listener(dir) {
            Ok(path) => {
                let _ = std::fs::remove_file(dir.join(super::LAST_ERROR_NAME));
                Ok(path)
            }
            Err(e) => {
                if prepare_private_dir(dir).is_ok() {
                    let _ = write_private_file(&dir.join(super::LAST_ERROR_NAME), &e.to_string());
                }
                Err(e)
            }
        }
    }

    fn open_listener(self: &Arc<Self>, dir: &Path) -> io::Result<PathBuf> {
        let sock_path = dir.join(SOCKET_NAME);
        let len = sock_path.as_os_str().len();
        if len > super::SOCKET_PATH_MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "the control socket path is too long ({len} bytes; the system limit is {}): {}. Set {} to a shorter folder.",
                    super::SOCKET_PATH_MAX,
                    sock_path.shown(),
                    super::CONTROL_DIR_ENV,
                ),
            ));
        }
        prepare_private_dir(dir)?;
        // Another BeastQuest already serving here keeps its socket and token.
        if UnixStream::connect(&sock_path).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("another BeastQuest is already serving control at {}", sock_path.shown()),
            ));
        }
        let token = new_token()?;
        let token_path = dir.join(TOKEN_NAME);
        write_private_file(&token_path, &token)?;
        remove_stale_socket(&sock_path)?;
        let listener = UnixListener::bind(&sock_path)?;
        std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))?;
        let socket_id = file_id(&sock_path)?;
        listener.set_nonblocking(true)?;
        *self.token.lock() = Some(token.clone());
        let (stop, thread_stop) = UnixStream::pair()?;
        let weak = Arc::downgrade(self);
        let epoch = self.next_epoch.fetch_add(1, Ordering::Relaxed) + 1;
        let thread = std::thread::Builder::new()
            .name("control-listener".into())
            .spawn(move || {
                // Closing the other end wakes poll even when no client ever connects.
                let mut fds = [
                    libc::pollfd { fd: thread_stop.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                    libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                ];
                let mut retry = false;
                loop {
                    // On accept errors back off with just the stop socket, still interruptible.
                    let (count, timeout) = if retry { (1, 200) } else { (2, -1) };
                    // SAFETY: both sockets live through the call and count never exceeds fds.len().
                    if unsafe { libc::poll(fds.as_mut_ptr(), count, timeout) } < 0 {
                        let e = io::Error::last_os_error();
                        if e.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        tracing::warn!("[Control] listener poll failed: {e}");
                        break;
                    }
                    if fds[0].revents != 0 {
                        break;
                    }
                    if retry {
                        retry = false;
                        continue;
                    }
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let Some(server) = weak.upgrade() else { break };
                            server.accept_path(stream, epoch);
                        }
                        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                        Err(e) => {
                            tracing::warn!("[Control] accept failed: {e}");
                            retry = true;
                        }
                    }
                }
            })?;
        self.host.set_agents_on(true);
        *self.listener.lock() = Some(PathListener {
            epoch,
            socket_id,
            token,
            dir: dir.to_path_buf(),
            stop,
            thread: Some(thread),
        });
        tracing::info!("[Control] listening on {}", sock_path.shown());
        Ok(sock_path)
    }

    /// Stops listening, ends path connections with `server_stopping`, and removes the socket
    /// and token. Launched helpers keep their connections.
    pub fn close(&self) {
        self.host.set_agents_on(false);
        let Some(mut l) = self.listener.lock().take() else {
            return;
        };
        drop(l.stop);
        if let Some(t) = l.thread.take() {
            let _ = t.join();
        }
        *self.token.lock() = None;
        let sock_path = l.dir.join(SOCKET_NAME);
        if file_id(&sock_path).ok() == Some(l.socket_id) {
            let _ = std::fs::remove_file(&sock_path);
        }
        let token_path = l.dir.join(TOKEN_NAME);
        if std::fs::read_to_string(&token_path).is_ok_and(|t| t == l.token) {
            let _ = std::fs::remove_file(&token_path);
        }
        // Never waits on a client: each writer sends its `bye` and closes on its own thread.
        for conn in self.conn_list().into_iter().filter(|c| c.kind == ConnKind::Path) {
            conn.hang_up(&protocol::bye("server_stopping", "the owner turned the control server off"));
        }
    }

    /// Closes everything, launched helpers included (the app is quitting).
    pub fn shutdown(&self) {
        self.close();
        for conn in self.conn_list() {
            conn.hang_up(&protocol::bye("server_stopping", "BeastQuest is closing"));
        }
        if let Some(id) = self.watcher.lock().take() {
            self.host.registry.unwatch(id);
        }
        if let Some(id) = self.app_sub.lock().take() {
            self.host.app_events().unsubscribe(id);
        }
    }

    pub fn is_open(&self) -> bool {
        self.listener.lock().is_some()
    }

    pub fn socket_path(&self) -> Option<PathBuf> {
        self.listener.lock().as_ref().map(|l| l.dir.join(SOCKET_NAME))
    }

    pub fn clients(&self) -> Vec<ClientInfo> {
        let mut list: Vec<ClientInfo> = self.conn_list().iter().map(|c| c.info()).collect();
        list.sort_by_key(|c| c.session);
        list
    }

    fn accept_path(self: &Arc<Self>, stream: UnixStream, epoch: u64) {
        let waiting = self.pending.lock().iter().filter(|p| !p.done.load(Ordering::Acquire)).count();
        if self.conns.lock().len() >= MAX_CONNECTIONS || waiting >= MAX_CONNECTIONS {
            let mut s = stream;
            let _ = writeln!(s, "{}", protocol::bye("busy", "too many control connections"));
            return;
        }
        if !same_user(&stream) {
            tracing::warn!("[Control] refused a connection from another user");
            return;
        }
        let _ = stream.set_nonblocking(false);
        let server = self.clone();
        let _ = std::thread::Builder::new()
            .name("control-conn".into())
            .spawn(move || server.run_connection(stream, ConnKind::Path, Some(epoch), None, (Caps::empty(), None), None));
    }

    // ---------------------------------------------------------------- launched helpers

    /// Serves an already-connected socket for a helper working on `tab` with `caps` (set by
    /// the app from what the owner approved). No token; the connection is role `script`.
    pub fn serve_stream(self: &Arc<Self>, stream: UnixStream, tab: u64, caps: Caps) -> io::Result<()> {
        self.serve_stream_watched(stream, tab, caps, None, None)
    }

    /// [`Self::serve_stream`], setting `signals.connected` once the helper's `hello` is accepted.
    pub(super) fn serve_stream_watched(
        self: &Arc<Self>,
        stream: UnixStream,
        tab: u64,
        caps: Caps,
        permit: Option<Arc<Permit>>,
        signals: Option<Arc<HelperSignals>>,
    ) -> io::Result<()> {
        let server = self.clone();
        std::thread::Builder::new()
            .name("control-helper".into())
            .spawn(move || server.run_connection(stream, ConnKind::Inherited, None, Some(tab), (caps, permit), signals))?;
        Ok(())
    }

    /// Closes every launched helper's connection pinned to `tab`: it loses every capability at
    /// once, even a process that got out of reach of the kill.
    pub fn close_helper_connections(&self, tab: u64) {
        for conn in self.conn_list() {
            if conn.kind == ConnKind::Inherited && conn.session.default_tab == Some(tab) {
                conn.close();
            }
        }
    }

    /// The signals of a helper about to be launched for `tab`.
    pub(super) fn new_signals(&self, tab: u64) -> Arc<HelperSignals> {
        let signals = Arc::new(HelperSignals::default());
        let mut launched = self.launched.lock();
        launched.retain(|(_, s)| s.strong_count() > 0);
        launched.push((tab, Arc::downgrade(&signals)));
        signals
    }

    /// Launches a helper with one end of a new socket pair as its file descriptor 3, and
    /// `BEASTQUEST_CONTROL_FD` / `BEASTQUEST_CONTROL_TAB` in its environment.
    pub fn launch_helper(self: &Arc<Self>, cmd: Command, tab: u64, caps: Caps) -> io::Result<Child> {
        self.launch_helper_watched(cmd, tab, caps, None).map(|(child, _)| child)
    }

    /// [`Self::launch_helper`] for a run with a permit, which is asked again at every request.
    /// Also returns what the server hears from the helper.
    pub fn launch_helper_watched(
        self: &Arc<Self>,
        mut cmd: Command,
        tab: u64,
        caps: Caps,
        permit: Option<Arc<Permit>>,
    ) -> io::Result<(Child, Arc<HelperSignals>)> {
        let signals = self.new_signals(tab);
        let (ours, theirs) = UnixStream::pair()?;
        let fd = theirs.as_raw_fd();
        cmd.env(CONTROL_FD_ENV, "3").env(CONTROL_TAB_ENV, tab.to_string());
        let max_fd = descriptor_limit();
        // SAFETY: only async-signal-safe calls (dup2, fcntl) run between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if fd == 3 {
                    if libc::fcntl(3, libc::F_SETFD, 0) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                } else if libc::dup2(fd, 3) == -1 {
                    return Err(io::Error::last_os_error());
                }
                // Only 0, 1, 2 and 3 cross the exec: every other descriptor the app holds (one a
                // library opened without close-on-exec, or one another thread opened in the
                // moment before it set the flag) is closed on exec. A descriptor that is not open
                // just answers EBADF.
                for other in 4..max_fd {
                    libc::fcntl(other, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        drop(theirs);
        if let Err(e) = self.serve_stream_watched(ours, tab, caps, permit, Some(signals.clone())) {
            // Nobody would answer it: end it rather than leave it waiting.
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok((child, signals))
    }

    // ---------------------------------------------------------------- one connection

    fn run_connection(
        self: &Arc<Self>,
        stream: UnixStream,
        kind: ConnKind,
        epoch: Option<u64>,
        tab: Option<u64>,
        rights: (Caps, Option<Arc<Permit>>),
        signals: Option<Arc<HelperSignals>>,
    ) {
        let Ok(read_half) = stream.try_clone() else { return };
        let Ok(write_half) = stream.try_clone() else { return };
        let mut reader = BufReader::new(read_half);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(HELLO_TIMEOUT_MS)));
        let hello_done = Arc::new(AtomicBool::new(false));
        if let Ok(watch) = stream.try_clone() {
            self.pending.lock().push(PendingHello {
                deadline: Instant::now() + Duration::from_millis(HELLO_TIMEOUT_MS),
                stream: watch,
                done: hello_done.clone(),
            });
        }
        let session = self.handshake(&mut reader, &stream, kind, tab, rights);
        hello_done.store(true, Ordering::Release);
        let session = match session {
            Some(s) => s,
            None => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
                return;
            }
        };
        let _ = stream.set_read_timeout(None);
        let (tx, rx) = mpsc::sync_channel::<Out>(WRITE_QUEUE);
        let queued = Arc::new(Backlog::default());
        let conn = Arc::new(Conn {
            session,
            kind,
            out: tx,
            queued: queued.clone(),
            workers: Arc::new(AtomicUsize::new(0)),
            stream,
            in_flight: Mutex::new(HashMap::new()),
            subs: Mutex::new(Subs::default()),
            events: Mutex::new(EventSeq::default()),
            notes: Arc::new(Mutex::new(NoteBudget::new())),
            closed: AtomicBool::new(false),
            signals: signals.clone(),
        });
        self.host.share_note_budget(conn.session.id, &conn.notes);
        let writer_conn = Arc::downgrade(&conn);
        let writer = std::thread::Builder::new()
            .name("control-writer".into())
            .spawn(move || write_loop(write_half, rx, &queued, writer_conn));
        if writer.is_err() {
            return;
        }
        {
            // Under the listener lock: a path client finishing its hello while the owner turns
            // control off is either seen by `close` or refused here.
            let listener = self.listener.lock();
            let current = listener.as_ref().map(|l| l.epoch);
            if kind == ConnKind::Path && current != epoch {
                drop(listener);
                conn.hang_up(&protocol::bye("server_stopping", "the owner turned the control server off"));
                return;
            }
            conn.send(&self.hello_reply(&conn.session));
            self.conns.lock().insert(conn.session.id, conn.clone());
            if let Some(g) = &signals {
                g.connected.store(true, Ordering::Release);
                let stop = g.stop.lock().take();
                if let Some((tab, reason)) = stop {
                    conn.send(&json!({"t": "stop", "tab": tab, "reason": reason}));
                }
            }
        }
        tracing::info!(
            "[Control] {} connected as {} (session {})",
            conn.session.client,
            conn.session.role.as_str(),
            conn.session.id
        );
        loop {
            match read_frame(&mut reader) {
                Ok(Some(line)) => {
                    // A panic here must still reach the cleanup below, or the connection leaks.
                    let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.on_frame(&conn, &line)));
                    if handled.is_err() {
                        tracing::warn!("[Control] session {} hit an internal error; closed", conn.session.id);
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    if e.kind() == io::ErrorKind::InvalidData {
                        conn.send(&protocol::bye("bad_frame", "a frame was longer than 1 MiB"));
                    }
                    break;
                }
            }
            if conn.closed.load(Ordering::Acquire) {
                break;
            }
        }
        // The client is gone: its requests stop, its subscriptions end.
        let entries: Vec<Arc<InFlight>> = conn.in_flight.lock().drain().map(|(_, e)| e).collect();
        for e in entries {
            e.run.store(false, Ordering::Release);
            e.answered.store(true, Ordering::Release);
        }
        self.host.release_holds(conn.session.id);
        conn.close();
        self.conns.lock().remove(&conn.session.id);
        self.refresh_masks();
        tracing::info!("[Control] session {} ended", conn.session.id);
    }

    fn handshake(
        &self,
        reader: &mut BufReader<UnixStream>,
        stream: &UnixStream,
        kind: ConnKind,
        tab: Option<u64>,
        (launch_caps, permit): (Caps, Option<Arc<Permit>>),
    ) -> Option<Session> {
        let mut w = stream;
        let line = read_frame(reader).ok()??;
        let Ok(frame) = serde_json::from_slice::<Value>(&line) else {
            return None;
        };
        let refuse = |w: &mut &UnixStream, code: &str, msg: &str| {
            let _ = writeln!(w, "{}", protocol::bye(code, msg));
            None
        };
        if frame.get("t").and_then(Value::as_str) != Some("hello") {
            return refuse(&mut w, "bad_hello", "the first frame must be hello");
        }
        if kind == ConnKind::Path {
            let expected = self.token.lock().clone();
            let given = frame.get("token").and_then(Value::as_str).unwrap_or("");
            match expected {
                Some(t) if constant_time_eq(t.as_bytes(), given.as_bytes()) => {}
                _ => return refuse(&mut w, "unauthorized", "wrong or missing token"),
            }
        }
        if frame.get("protocol").and_then(Value::as_i64) != Some(PROTOCOL_VERSION) {
            return refuse(&mut w, "protocol_mismatch", "server speaks protocol 1");
        }
        // The role follows from how the client connected: a path connection is an agent, a
        // socket the app handed to a helper it launched is a script. `role` in the hello may
        // only confirm that.
        let role = match kind {
            ConnKind::Path => Role::Agent,
            ConnKind::Inherited => Role::Script,
        };
        match frame.get("role") {
            None | Some(Value::Null) => {}
            Some(v) if v.as_str().and_then(Role::parse) == Some(role) => {}
            Some(_) if kind == ConnKind::Path => {
                return refuse(&mut w, "bad_hello", "a connection through the socket path is always role agent");
            }
            Some(_) => return refuse(&mut w, "bad_hello", "a launched helper must use role script"),
        }
        let client: String = frame
            .get("client")
            .and_then(Value::as_str)
            .unwrap_or("unnamed")
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect();
        let caps = match kind {
            ConnKind::Path => Caps::agent_default(),
            ConnKind::Inherited => launch_caps.without(Cap::Plugins),
        };
        Some(Session {
            id: self.next_session.fetch_add(1, Ordering::Relaxed) + 1,
            role,
            caps,
            permit,
            default_tab: tab,
            client,
        })
    }

    fn hello_reply(&self, s: &Session) -> Value {
        json!({
            "t": "hello",
            "protocol": PROTOCOL_VERSION,
            "server": "BeastQuest",
            "version": self.version,
            "session": s.id,
            "role": s.role.as_str(),
            "caps": self.host.effective_caps(s).names(),
            "tab": s.default_tab,
            "limits": {
                "max_in_flight": MAX_IN_FLIGHT,
                "max_frame_bytes": MAX_CLIENT_FRAME,
                "default_timeout_ms": protocol::DEFAULT_TIMEOUT_MS,
                "max_timeout_ms": MAX_TIMEOUT_MS,
            },
        })
    }

    fn on_frame(self: &Arc<Self>, conn: &Arc<Conn>, line: &[u8]) {
        let Ok(frame) = serde_json::from_slice::<Value>(line) else {
            conn.send(&json!({"t":"res","id":null,"ok":false,"error":
                ControlError::new(ErrorCode::BadFrame, "not a JSON object").to_json()}));
            return;
        };
        let id = frame.get("id").and_then(Value::as_i64);
        match frame.get("t").and_then(Value::as_str).unwrap_or("") {
            "req" => match id {
                Some(id) => self.on_request(conn, id, &frame),
                None => conn.send(&json!({"t":"res","id":null,"ok":false,"error":
                    ControlError::new(ErrorCode::BadFrame, "a req needs an integer id").to_json()})),
            },
            "cancel" => {
                if let Some(id) = id {
                    let entry = conn.in_flight.lock().get(&id).cloned();
                    if let Some(e) = entry {
                        conn.end(id, &e, ControlError::new(ErrorCode::Cancelled, "cancelled by the client"));
                    }
                }
            }
            "ping" => conn.send(&json!({"t": "pong", "id": frame.get("id").cloned().unwrap_or(Value::Null)})),
            "pong" => {}
            "bye" => conn.close(),
            "note" => self.on_note(conn, &frame),
            other => {
                if let Some(id) = id {
                    conn.answer(id, Err(ControlError::new(ErrorCode::BadFrame, format!("unknown frame type `{other}`"))));
                } else {
                    tracing::debug!("[Control] ignored a `{other}` frame");
                }
            }
        }
    }

    /// `note` frames write the tab's Script log, so only a launched helper (the `script`
    /// capability) may send them, at most `NOTE_BURST` at once and `NOTE_RATE` a second, with
    /// control characters replaced by spaces so one note is one line.
    fn on_note(&self, conn: &Arc<Conn>, frame: &Value) {
        if !self.host.effective_caps(&conn.session).has(Cap::Script) {
            tracing::debug!("[Control] session {} sent a note without the script capability", conn.session.id);
            return;
        }
        // Before the rate limit: a chatty helper must not leave its run reading "compiling".
        if frame.get("op").and_then(Value::as_str) == Some("script.status")
            && frame.pointer("/params/state").and_then(Value::as_str) == Some("running")
            && let Some(signals) = &conn.signals
        {
            signals.running.store(true, Ordering::Release);
        }
        let dropped_before = match conn.notes.lock().take() {
            Some(dropped) => dropped,
            None => return,
        };
        let params = frame.get("params").cloned().unwrap_or(Value::Null);
        let Ok((_, bot)) = self.host.registry.resolve(None, conn.session.default_tab) else {
            return;
        };
        if dropped_before > 0 {
            bot.logs.push_script(format!(
                "[{}] {dropped_before} notes were dropped (more than {NOTE_RATE} a second)",
                conn.session.client
            ));
        }
        let text = |v: &Value, k: &str| -> String {
            v.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(2000)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        };
        match frame.get("op").and_then(Value::as_str).unwrap_or("") {
            "log" => {
                let level = text(&params, "level");
                let line = format!("[{} {level}] {}", conn.session.client, text(&params, "text"));
                bot.logs.push_script(redact(&line));
            }
            "script.status" => {
                let state = text(&params, "state");
                let line = format!(
                    "[{}] {} {} {}",
                    conn.session.client,
                    text(&params, "name"),
                    state,
                    text(&params, "message")
                );
                bot.logs.push_script(redact(&line));
                if state == "stopped" || state == "failed" {
                    let entries: Vec<(i64, Arc<InFlight>)> =
                        conn.in_flight.lock().iter().map(|(i, e)| (*i, e.clone())).collect();
                    for (id, e) in entries {
                        conn.end(id, &e, ControlError::new(ErrorCode::Stopped, format!("the script {state}")));
                    }
                }
            }
            other => tracing::debug!("[Control] ignored note `{other}`"),
        }
    }

    fn on_request(self: &Arc<Self>, conn: &Arc<Conn>, id: i64, frame: &Value) {
        let op = frame.get("op").and_then(Value::as_str).unwrap_or("");
        let spec = match exec::lookup(op) {
            Ok(s) => s,
            Err(e) => return conn.answer(id, Err(e)),
        };
        if let Err(e) = exec::authorize(&self.host, &conn.session, spec) {
            if spec.id == "packet.send" {
                self.host.note_unsent(&conn.session, frame.get("params").unwrap_or(&Value::Null));
            }
            return conn.answer(id, Err(e));
        }
        let params = frame.get("params").cloned().unwrap_or(Value::Null);
        let tab = match frame.get("tab") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64() {
                Some(t) => Some(t),
                None => return conn.answer(id, Err(ControlError::bad_request("`tab` must be a tab id"))),
            },
        };
        if let Err(e) = exec::check_pinned(&conn.session, spec, tab, &params) {
            return conn.answer(id, Err(e));
        }
        let timeout_ms = match frame.get("timeout_ms") {
            None | Some(Value::Null) => spec.default_timeout_ms,
            Some(v) => match v.as_u64() {
                Some(ms) => ms.clamp(1, MAX_TIMEOUT_MS),
                None => return conn.answer(id, Err(ControlError::bad_request("`timeout_ms` must be a positive integer"))),
            },
        };
        if spec.runs_on == RunsOn::Server {
            let result = self.run_server_command(conn, spec.id, &params, tab);
            return conn.answer(id, result);
        }
        // The tab is fixed now, so a stop on that tab finds the request.
        let resolved = if spec.runs_on == RunsOn::Engine {
            match self.host.registry.resolve(tab, conn.session.default_tab) {
                Ok((t, _)) => Some(t),
                Err(e) => return conn.answer(id, Err(e)),
            }
        } else {
            tab
        };
        let entry = Arc::new(InFlight {
            op: spec.id,
            run: Arc::new(AtomicBool::new(true)),
            answered: AtomicBool::new(false),
            deadline: Instant::now() + Duration::from_millis(timeout_ms),
            tab: resolved,
            risky: conn.session.role == Role::Agent && spec.capability.is_risky(),
            ended: Mutex::new(None),
        });
        let slot = {
            let mut map = conn.in_flight.lock();
            if map.contains_key(&id) {
                drop(map);
                return conn.answer(id, Err(ControlError::new(ErrorCode::BadFrame, format!("request {id} is already in flight"))));
            }
            if map.len() >= MAX_IN_FLIGHT {
                drop(map);
                return conn.answer(id, Err(ControlError::new(ErrorCode::Busy, format!("at most {MAX_IN_FLIGHT} requests in flight"))));
            }
            let Some(slot) = WorkerSlot::take(&conn.workers) else {
                drop(map);
                return conn.answer(id, Err(ControlError::new(ErrorCode::Busy, "requests that were ended are still finishing; try again shortly")));
            };
            map.insert(id, entry.clone());
            slot
        };
        let server = self.clone();
        let worker_conn = conn.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("control-{}", spec.id))
            .spawn(move || {
                let call = Call {
                    spec,
                    params: &params,
                    tab: resolved,
                    run: &entry.run,
                    timeout: Duration::from_millis(timeout_ms),
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    exec::run_command(&server.host, &worker_conn.session, &call)
                }))
                .unwrap_or_else(|_| Err(ControlError::new(ErrorCode::Internal, format!("{} panicked", spec.id))));
                drop(slot);
                // A request told to stop says why, not only that it was cancelled.
                let result = result.map_err(|e| match entry.ended.lock().take() {
                    Some(why) if e.code == ErrorCode::Cancelled => why,
                    _ => e,
                });
                if entry.claim() {
                    worker_conn.answer(id, result);
                }
                // Only this request's own entry: after a timeout the id may already be reused.
                let mut map = worker_conn.in_flight.lock();
                if map.get(&id).is_some_and(|e| Arc::ptr_eq(e, &entry)) {
                    map.remove(&id);
                }
            });
        if spawned.is_err()
            && let Some(e) = conn.in_flight.lock().remove(&id)
                && e.claim() {
                    conn.answer(id, Err(ControlError::new(ErrorCode::Internal, "could not start a worker thread")));
                }
    }

    fn run_server_command(
        self: &Arc<Self>,
        conn: &Arc<Conn>,
        op: &str,
        params: &Value,
        tab: Option<u64>,
    ) -> Result<Value, ControlError> {
        let spec = exec::lookup(op)?;
        let p = Params::new(params)?;
        p.only(&spec.param_names())?;
        match op {
            "commands" => Ok(catalogue::catalogue_json()),
            "tabs.list" => Ok(self.host.registry.list_json()),
            "events.subscribe" => {
                let names = p
                    .opt_str_list("events")?
                    .ok_or_else(|| ControlError::bad_request("missing `events`"))?;
                let mut mask = 0u32;
                for n in &names {
                    if n == "*" {
                        mask |= EventKind::star_mask();
                    } else {
                        let k = EventKind::parse(n)
                            .ok_or_else(|| ControlError::bad_request(format!("unknown event `{n}`")))?;
                        if k.is_packet() && !self.host.effective_caps(&conn.session).has(Cap::PacketsRead) {
                            return Err(ControlError::new(ErrorCode::Forbidden, "packet events need `packets.read`"));
                        }
                        mask |= k.bit();
                    }
                }
                let tabs = p
                    .opt_i64_list("tabs")?
                    .map(|t| t.into_iter().filter_map(|x| u64::try_from(x).ok()).collect::<HashSet<u64>>());
                let now = {
                    let mut subs = conn.subs.lock();
                    subs.mask |= mask;
                    if tabs.is_some() {
                        subs.tabs = tabs;
                    }
                    subs.mask
                };
                self.refresh_masks();
                Ok(json!({"events": mask_names(now)}))
            }
            "events.unsubscribe" => {
                let names = p.opt_str_list("events")?;
                let now = {
                    let mut subs = conn.subs.lock();
                    match names {
                        None => subs.mask = 0,
                        Some(names) => {
                            for n in names {
                                if n == "*" {
                                    subs.mask &= !EventKind::star_mask();
                                } else if let Some(k) = EventKind::parse(&n) {
                                    subs.mask &= !k.bit();
                                }
                            }
                        }
                    }
                    subs.mask
                };
                self.refresh_masks();
                Ok(json!({"events": mask_names(now)}))
            }
            "script.stop" => {
                let (t, bot) = self.host.registry.resolve(tab, conn.session.default_tab)?;
                let reason = p.opt_str("reason")?.unwrap_or_else(|| format!("{} asked to stop", conn.session.client));
                bot.events
                    .publish(EventKind::ScriptStopRequested, || json!({"reason": reason, "by": "client"}));
                Ok(json!({"tab": t}))
            }
            other => Err(ControlError::new(ErrorCode::Internal, format!("no server handler for {other}"))),
        }
    }
}

fn mask_names(mask: u32) -> Vec<&'static str> {
    EventKind::ALL
        .into_iter()
        .filter(|k| mask & k.bit() != 0)
        .map(EventKind::as_str)
        .collect()
}

fn write_loop(mut stream: UnixStream, rx: Receiver<Out>, queued: &Backlog, conn: Weak<Conn>) {
    let _ = stream.set_write_timeout(Some(WRITE_WAIT));
    while let Ok(out) = rx.recv() {
        let bytes = out.len();
        let text = match out {
            Out::Frame(text) => text,
            Out::HangUp => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
                break;
            }
        };
        let ok = stream
            .write_all(text.as_bytes())
            .and_then(|()| stream.write_all(b"\n"))
            .is_ok();
        queued.sub(bytes);
        if !ok {
            if let Some(c) = conn.upgrade() {
                c.close();
            }
            break;
        }
    }
}

/// Reads one line of at most `MAX_CLIENT_FRAME` bytes. Blank lines are skipped; `Ok(None)` is
/// the end of the stream; a longer line is `InvalidData`.
fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    loop {
        let mut line = Vec::new();
        let n = reader
            .by_ref()
            .take(MAX_CLIENT_FRAME as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') && line.len() > MAX_CLIENT_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long"));
        }
        while matches!(line.last(), Some(b'\n' | b'\r')) {
            line.pop();
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        return Ok(Some(line));
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Creates `dir` with mode 0700, or checks an existing one is a real folder of ours and makes
/// it 0700.
fn prepare_private_dir(dir: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a folder", dir.shown()),
            ));
        }
        Ok(m) => {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid has no preconditions and cannot fail.
            if m.uid() != unsafe { libc::geteuid() } {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("the control folder {} belongs to another user", dir.shown()),
                ));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        Err(e) => return Err(e),
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Writes `text` to a new file created with mode 0600 (any old file is removed first).
fn write_private_file(path: &Path, text: &str) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(text.as_bytes())
}

/// Device and inode of `path` itself (not what a symlink points to).
fn file_id(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path)?;
    Ok((m.dev(), m.ino()))
}

fn remove_stale_socket(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() => std::fs::remove_file(path),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a socket", path.shown()),
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The peer runs as the same user as the app.
fn same_user(stream: &UnixStream) -> bool {
    // SAFETY: getuid has no preconditions.
    peer_uid(stream).is_some_and(|uid| uid == unsafe { libc::getuid() })
}

/// The user id of the process on the other end (macOS and the BSDs: `getpeereid`).
#[cfg(not(target_os = "linux"))]
fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: getpeereid only writes the two out-parameters.
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    (rc == 0).then_some(uid)
}

/// The user id of the process on the other end (Linux has no `getpeereid`: `SO_PEERCRED`).
#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> Option<libc::uid_t> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let size = std::mem::size_of::<libc::ucred>();
    let mut len = libc::socklen_t::try_from(size).ok()?;
    // SAFETY: getsockopt writes at most `len` bytes into `cred`, which is that large.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast::<libc::c_void>(),
            &mut len,
        )
    };
    (rc == 0 && usize::try_from(len).ok() == Some(size)).then_some(cred.uid)
}

/// One past the highest descriptor number a new helper could inherit. The limit is capped (an
/// unlimited one would mean a billion calls at every launch), and a descriptor opened before the
/// limit was lowered can lie above it, so the ones open now count too.
#[cfg(unix)]
pub(crate) fn descriptor_limit() -> i32 {
    const CAP: libc::rlim_t = 65_536;
    // SAFETY: getrlimit only fills the struct it is given.
    let mut lim: libc::rlimit = unsafe { std::mem::zeroed() };
    let cur = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } == 0 {
        lim.rlim_cur.min(CAP)
    } else {
        CAP
    };
    limit_for(i32::try_from(cur).unwrap_or(65_536), highest_open())
}

#[cfg(unix)]
fn limit_for(limit: i32, highest: Option<i32>) -> i32 {
    limit.max(highest.map_or(0, |fd| fd.saturating_add(1)))
}

/// The highest descriptor open in this process.
#[cfg(unix)]
fn highest_open() -> Option<i32> {
    std::fs::read_dir("/dev/fd")
        .ok()?
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .max()
}

#[cfg(test)]
mod descriptor_tests {
    use super::*;

    #[test]
    fn descriptors_above_the_limit_are_closed_too() {
        assert_eq!(limit_for(256, Some(10)), 256);
        assert_eq!(limit_for(256, Some(4_000)), 4_001);
        assert_eq!(limit_for(256, None), 256);
        let file = std::fs::File::open("/dev/null").unwrap();
        // SAFETY: duplicates a descriptor owned here to a number of at least 200.
        let high = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 200) };
        assert!(high >= 200);
        assert!(highest_open().unwrap() >= high);
        // SAFETY: `high` was opened above and is closed once.
        unsafe { libc::close(high) };
    }
}

#[cfg(test)]
mod backlog_tests {
    use super::*;

    /// Events that wait for a slow reader are limited by their size as well as their number, and
    /// one that is too big for a frame is never let in.
    #[test]
    fn waiting_events_are_limited_in_bytes() {
        let b = Backlog::default();
        assert!(!b.takes_event(MAX_SERVER_FRAME + 1));
        let size = MAX_SERVER_FRAME / 4;
        for _ in 0..4 {
            assert!(b.takes_event(size));
            b.add(size);
        }
        assert!(!b.takes_event(size), "more than one frame's worth waits");
        b.sub(size);
        assert!(b.takes_event(size), "written events make room again");

        let small = Backlog::default();
        for _ in 0..WRITE_QUEUE - ANSWER_RESERVE {
            assert!(small.takes_event(1));
            small.add(1);
        }
        assert!(!small.takes_event(1), "the places kept for answers were used");
    }
}
