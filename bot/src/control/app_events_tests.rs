//! The app hub: events that belong to no tab reach control clients with `"tab": null`, with or
//! without a tab open, only when a client asked for them, and never reach a launched helper.
//! Temporary folders only; no game, no network.

use super::*;
use crate::control::caps::Caps;
use crate::control::exec::ControlHost;
use crate::control::registry::TabRegistry;
use crate::control::server::ControlServer;
use crate::engine::run_record::{RouteState, route_state_payload};
use crate::state::PlayerSnapshot;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn scratch() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!("bqa-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Client {
    r: BufReader<UnixStream>,
    w: UnixStream,
}

impl Client {
    fn wrap(w: UnixStream) -> Self {
        Self { r: BufReader::new(w.try_clone().unwrap()), w }
    }

    /// An agent connection over the control socket in `dir`.
    fn agent(dir: &Path) -> Self {
        let mut c = Self::wrap(UnixStream::connect(dir.join("control.sock")).unwrap());
        let token = std::fs::read_to_string(dir.join("token")).unwrap();
        c.send(json!({"t": "hello", "protocol": 1, "client": "test/1", "role": "agent", "token": token}));
        let h = c.recv(Duration::from_secs(2)).expect("hello answer");
        assert_eq!(h["t"], "hello", "{h}");
        c
    }

    fn send(&mut self, v: Value) {
        writeln!(self.w, "{v}").unwrap();
    }

    fn recv(&mut self, timeout: Duration) -> Option<Value> {
        let _ = self.w.set_read_timeout(Some(timeout));
        let mut line = String::new();
        match self.r.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(serde_json::from_str(line.trim()).unwrap()),
        }
    }

    fn recv_where(&mut self, timeout: Duration, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            let left = end.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
            match self.recv(left) {
                Some(v) if pred(&v) => return Some(v),
                Some(_) => {}
                None => return None,
            }
        }
        None
    }

    fn subscribe(&mut self, id: i64, params: Value) {
        self.send(json!({"t": "req", "id": id, "op": "events.subscribe", "params": params}));
        let res = self.recv_where(Duration::from_secs(2), |v| v["t"] == "res" && v["id"] == id).expect("answer");
        assert_eq!(res["ok"], true, "{res}");
    }

    fn event(&mut self, name: &str, timeout: Duration) -> Option<Value> {
        self.recv_where(timeout, |v| v["t"] == "event" && v["event"] == name)
    }
}

/// A control server on its own app hub, with `tabs` registered.
struct Rig {
    hub: Arc<EventHub>,
    server: Arc<ControlServer>,
    dir: PathBuf,
    registry: Arc<TabRegistry>,
}

impl Rig {
    fn new(tabs: &[(u64, &Arc<crate::Bot>)]) -> Self {
        let dir = scratch();
        let hub = Arc::new(EventHub::default());
        let registry = Arc::new(TabRegistry::default());
        for (tab, bot) in tabs {
            registry.register(*tab, bot);
        }
        let host = Arc::new(
            ControlHost::new(registry.clone(), dir.join("library"), dir.join("scripts-state.json"))
                .with_app_events(hub.clone()),
        );
        let server = ControlServer::new(host, "test");
        server.open(&dir.join("control")).unwrap();
        Self { hub, server, dir, registry }
    }

    fn agent(&self) -> Client {
        Client::agent(&self.dir.join("control"))
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn blocked() -> Value {
    route_state_payload(RouteState::Blocked, Some("the proxy did not answer"))
}

fn logged_in_bot() -> Arc<crate::Bot> {
    let bot = crate::Bot::new();
    bot.state.update_player(PlayerSnapshot { logged_in: true, username: "Hero".into(), ..PlayerSnapshot::default() });
    bot
}

#[test]
fn the_app_kinds_are_the_tabless_ones_and_each_says_so() {
    let app: Vec<EventKind> = EventKind::ALL.into_iter().filter(|k| k.is_app_level()).collect();
    assert_eq!(
        app,
        [
            EventKind::GameBuildChanged,
            EventKind::HealthResult,
            EventKind::ScheduleTask,
            EventKind::QueueMember,
            EventKind::RouteState
        ]
    );
    for k in EventKind::ALL {
        assert_eq!(k.data_doc().starts_with("App event (no tab: the frame's tab is null)."), k.is_app_level(), "{}", k.as_str());
        assert_eq!(EventKind::app_mask() & k.bit() != 0, k.is_app_level());
    }
}

#[test]
fn an_app_event_reaches_a_client_with_no_tab_open() {
    let rig = Rig::new(&[]);
    let mut c = rig.agent();
    c.subscribe(1, json!({"events": ["route.state"]}));
    assert!(publish_on(&rig.hub, EventKind::RouteState, blocked));
    let ev = c.event("route.state", Duration::from_secs(2)).expect("route.state with no tab open");
    assert_eq!(ev["tab"], Value::Null, "{ev}");
    assert_eq!(ev["data"]["state"], "blocked");
    assert_eq!(ev["data"]["reason"], "the proxy did not answer");
    assert_eq!(ev["data"]["untrusted_paths"], json!(["/reason"]));
    assert_eq!(ev["seq"], 1);
}

#[test]
fn app_events_go_to_whoever_asked_whatever_tabs_they_named_and_never_to_a_helper() {
    let bot = logged_in_bot();
    let rig = Rig::new(&[(1, &bot)]);
    let mut drops_only = rig.agent();
    drops_only.subscribe(1, json!({"events": ["drop"]}));
    let mut tab_one = rig.agent();
    tab_one.subscribe(1, json!({"events": ["route.state", "queue.member"], "tabs": [1]}));
    let (ours, theirs) = UnixStream::pair().unwrap();
    rig.server.serve_stream(theirs, 1, Caps::helper_default()).unwrap();
    let mut helper = Client::wrap(ours);
    helper.send(json!({"t": "hello", "protocol": 1, "client": "test/1", "role": "script"}));
    assert_eq!(helper.recv(Duration::from_secs(2)).unwrap()["t"], "hello");
    helper.subscribe(1, json!({"events": ["*"]}));

    assert!(publish_on(&rig.hub, EventKind::RouteState, blocked));
    let ev = tab_one.event("route.state", Duration::from_secs(2)).expect("a client that named tabs still hears app events");
    assert_eq!(ev["tab"], Value::Null);
    assert!(drops_only.event("route.state", Duration::from_millis(200)).is_none(), "sent to a client that did not ask");
    assert!(helper.event("route.state", Duration::from_millis(200)).is_none(), "a launched helper heard an app event");
    // A tab's own events still carry their tab.
    bot.events.publish(EventKind::BotStarted, || json!({"run_id": "x"}));
    let mut all = rig.agent();
    all.subscribe(1, json!({"events": ["bot.started"]}));
    bot.events.publish(EventKind::BotStarted, || json!({"run_id": "y"}));
    assert_eq!(all.event("bot.started", Duration::from_secs(2)).unwrap()["tab"], 1);
    // A tab opened later changes nothing for app events.
    let two = logged_in_bot();
    rig.registry.register(2, &two);
    assert!(publish_on(&rig.hub, EventKind::QueueMember, || json!({"queue": "Morning"})));
    assert_eq!(tab_one.event("queue.member", Duration::from_secs(2)).unwrap()["tab"], Value::Null);
}

#[test]
fn nothing_is_built_for_nobody_and_tab_kinds_are_refused() {
    let rig = Rig::new(&[]);
    let built = AtomicUsize::new(0);
    let count = || {
        built.fetch_add(1, Ordering::Relaxed);
        blocked()
    };
    // The server listens on the hub, but no client asked: nothing is built.
    assert!(publish_on(&rig.hub, EventKind::RouteState, count));
    assert_eq!(built.load(Ordering::Relaxed), 0);
    // A helper asking for everything is not a reason to build an app event.
    let (ours, theirs) = UnixStream::pair().unwrap();
    rig.server.serve_stream(theirs, 1, Caps::helper_default()).unwrap();
    let mut helper = Client::wrap(ours);
    helper.send(json!({"t": "hello", "protocol": 1, "client": "test/1", "role": "script"}));
    assert_eq!(helper.recv(Duration::from_secs(2)).unwrap()["t"], "hello");
    helper.subscribe(1, json!({"events": ["*"]}));
    assert!(!rig.hub.wants(EventKind::RouteState));
    // Once a client asks, it is built once per event.
    let mut c = rig.agent();
    c.subscribe(1, json!({"events": ["route.state"]}));
    assert!(rig.hub.wants(EventKind::RouteState));
    assert!(!rig.hub.wants(EventKind::HealthResult));
    assert!(publish_on(&rig.hub, EventKind::RouteState, count));
    assert_eq!(built.load(Ordering::Relaxed), 1);
    // A tab's kind is never sent on the app hub, and its data is never built.
    assert!(!publish_on(&rig.hub, EventKind::BotStarted, count));
    assert_eq!(built.load(Ordering::Relaxed), 1);
    // A closed server stops listening.
    rig.server.shutdown();
    assert!(!rig.hub.wants(EventKind::RouteState));
    assert_eq!(rig.hub.subscriber_count(), 0);
}

#[test]
fn the_app_has_one_hub_and_its_control_host_uses_it() {
    assert!(Arc::ptr_eq(&hub(), &hub()));
    let host = ControlHost::with_default_paths(Arc::new(TabRegistry::default()));
    assert!(Arc::ptr_eq(host.app_events(), &hub()));
    // A host built for a test has a hub of its own.
    let other = ControlHost::new(Arc::new(TabRegistry::default()), PathBuf::from("/x"), PathBuf::from("/y"));
    assert!(!Arc::ptr_eq(other.app_events(), &hub()));
}
