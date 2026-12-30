//! Fake-host tests of the control server: no Flash player, no window, no network.

use super::caps::{Cap, Caps, Role};
use super::catalogue;
use super::exec::{self, Call, ControlHost, Session};
use super::guard::BLOCKED_PREFIX;
use super::protocol::{ControlError, ErrorCode};
use super::registry::TabRegistry;
use crate::Bot;
use crate::gbot::{BotCommand, BotConfig};
use crate::host::{BotError, FlashArg, FlashHost};
use crate::state::PlayerSnapshot;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

#[path = "aio_cmd_tests.rs"]
mod aio_cmd_tests;
#[path = "child_rights_tests.rs"]
mod child_rights_tests;
#[path = "hold_tests.rs"]
mod hold_tests;
#[path = "late_checks_tests.rs"]
mod late_checks_tests;
#[path = "run_start_tests.rs"]
mod run_start_tests;

/// Records every game call with the thread that made it; `hang` names sleep before answering.
#[derive(Default)]
struct FakeHost {
    // The type is written out once, where it is used; an alias would only move it.
    #[allow(clippy::type_complexity)]
    calls: Mutex<Vec<(String, String, ThreadId, Option<String>)>>,
    hang: Vec<&'static str>,
    hang_for: Duration,
    /// Canned answers by call name (empty string otherwise).
    answers: Vec<(&'static str, &'static str)>,
}

impl FakeHost {
    fn hanging(names: &[&'static str], d: Duration) -> Self {
        Self {
            hang: names.to_vec(),
            hang_for: d,
            ..Self::default()
        }
    }

    fn saw(&self, name: &str) -> bool {
        self.calls.lock().iter().any(|(n, ..)| n == name)
    }

    fn calls_on(&self, thread: ThreadId) -> Vec<String> {
        self.calls
            .lock()
            .iter()
            .filter(|(_, _, t, _)| *t == thread)
            .map(|(n, ..)| n.clone())
            .collect()
    }

    fn calls_by_thread_name(&self, name: &str) -> Vec<String> {
        self.calls
            .lock()
            .iter()
            .filter(|(_, _, _, t)| t.as_deref() == Some(name))
            .map(|(n, ..)| n.clone())
            .collect()
    }
}

impl FlashHost for FakeHost {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let t = std::thread::current();
        self.calls.lock().push((
            name.to_string(),
            format!("{args:?}"),
            t.id(),
            t.name().map(str::to_string),
        ));
        if self.hang.contains(&name) {
            std::thread::sleep(self.hang_for);
        }
        Ok(self
            .answers
            .iter()
            .find(|(n, _)| *n == name)
            .map_or_else(String::new, |(_, a)| (*a).to_string()))
    }
}

fn logged_in_bot(host: Arc<FakeHost>) -> Arc<Bot> {
    let bot = Bot::new();
    bot.set_host(host);
    bot.state.update_player(PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        hp: 100,
        max_hp: 100,
        alive: true,
        map: "battleon".into(),
        cell: "Enter".into(),
        pad: "Spawn".into(),
        ..PlayerSnapshot::default()
    });
    bot
}

fn host_with(bot: &Arc<Bot>) -> Arc<ControlHost> {
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, bot);
    let dir = scratch_dir();
    // The bot's approval gate reads the same state file the control commands do.
    bot.set_scripts_state_path(Some(dir.join("scripts-state.json")));
    Arc::new(ControlHost::new(registry, dir.join("library"), dir.join("scripts-state.json")))
}

fn session(role: Role, caps: Caps) -> Session {
    Session {
        id: 1,
        role,
        caps,
        permit: None,
        default_tab: Some(1),
        client: "test".into(),
    }
}

fn run(host: &ControlHost, s: &Session, op: &str, params: Value) -> Result<Value, ControlError> {
    let flag = AtomicBool::new(true);
    let call = Call {
        spec: catalogue::find(op).expect("known op"),
        params: &params,
        tab: Some(1),
        run: &flag,
        timeout: Duration::from_secs(5),
    };
    exec::run_command(host, s, &call)
}

fn scratch_dir() -> std::path::PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "bqc-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn state_makes_no_game_calls() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let s = session(Role::Agent, Caps::agent_default());
    let me = std::thread::current().id();
    let v = run(&host, &s, "state", Value::Null).unwrap();
    assert_eq!(v["player"]["username"], "Hero");
    assert_eq!(v["map"]["name"], "battleon");
    assert!(v["untrusted_paths"].as_array().unwrap().iter().any(|p| p == "/player/username"));
    let v = run(&host, &s, "state", json!({"sections": ["inventory", "bot"]})).unwrap();
    assert!(v.get("player").is_none() && v.get("bot").is_some());
    assert!(fake.calls_on(me).is_empty(), "state made game calls: {:?}", fake.calls_on(me));
    let err = run(&host, &s, "state", json!({"sections": ["nope"]})).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
}

#[test]
fn shop_399_is_refused_through_every_route() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let risky = Caps::helper_default().with(Cap::Shop).with(Cap::Trade).with(Cap::PacketSend);
    let s = session(Role::Script, risky);

    // 1. The game call bridge (Loader window, .gbot steps, Lua plugins all use it).
    let err = bot.flash().unwrap().call_str("loadShop", &[FlashArg::from(399)]).unwrap_err();
    assert!(err.to_string().contains(BLOCKED_PREFIX), "{err}");
    // 2. Raw game messages, with or without a game connection.
    let err = bot.capture.send_to_server("%xt%zm%loadShop%5%399%").unwrap_err();
    assert!(err.starts_with(BLOCKED_PREFIX), "{err}");
    // 3. Every outgoing game message, after the tamperer.
    assert!(bot.capture.process(b"%xt%zm%loadShop%5%399%", true).is_none());
    assert!(bot.capture.process(b"%xt%zm%loadShop%5%398%", true).is_some());
    // 4. The Loader window's button.
    assert!(super::actions::spawn_load_shop(&bot, 399).is_err());
    // 5. Control commands, even with every risky capability.
    assert_eq!(run(&host, &s, "shop.load", json!({"id": 399})).unwrap_err().code, ErrorCode::Blocked);
    assert_eq!(
        run(&host, &s, "shop.buy", json!({"item": "x", "shop_id": 399})).unwrap_err().code,
        ErrorCode::Blocked
    );
    assert_eq!(
        run(&host, &s, "flash.call", json!({"fn": "loadShop", "args": [399]})).unwrap_err().code,
        ErrorCode::Blocked
    );
    assert_eq!(
        run(&host, &s, "packet.send", json!({"packet": "%xt%zm%loadShop%5%399%"})).unwrap_err().code,
        ErrorCode::Blocked
    );
    // 5b. Numbers the game would read as 399 (AS3 int() wraps, truncates and reads hex).
    for arg in [json!(4_294_967_695_u64), json!(399.5), json!("399.0"), json!("0x18F"), json!("3.99e2")] {
        for (func, args) in [("loadShop", json!([arg.clone()])), ("buyItem", json!([arg.clone(), "Sword"]))] {
            let err = run(&host, &s, "flash.call", json!({"fn": func, "args": args})).unwrap_err();
            assert_eq!(err.code, ErrorCode::Blocked, "{func} {arg}: {err}");
        }
    }
    assert_eq!(
        run(&host, &s, "packet.send", json!({"packet": "%xt%zm%loadShop%5%4294967695%"})).unwrap_err().code,
        ErrorCode::Blocked
    );
    // 6. A .gbot step run by the engine.
    let flag = AtomicBool::new(true);
    exec::run_one(&bot, &flag, BotConfig::default(), BotCommand::LoadShop { shop_id: 399 }).unwrap();
    // 7. A .gbot file loaded through the control server.
    let dir = scratch_dir();
    let path = dir.join("trap.gbot");
    std::fs::write(
        &path,
        r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Item.CmdLoad, Grimoire","ShopId":399}]}}"#,
    )
    .unwrap();
    // Loaded by an agent the owner allowed risky actions; a helper may not load runs at all.
    host.set_risky_for_agents(true);
    let agent = session(Role::Agent, Caps::agent_default());
    let err = run(&host, &agent, "bot.load", json!({"path": path.to_string_lossy()})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Blocked, "{err}");
    assert_eq!(run(&host, &s, "bot.load", json!({"path": path.to_string_lossy()})).unwrap_err().code, ErrorCode::Forbidden);

    let opened_399 = fake
        .calls
        .lock()
        .iter()
        .any(|(n, a, ..)| (n == "loadShop" || n == "buyItem") && a.contains("399"));
    assert!(!opened_399, "shop 399 reached the game: {:?}", fake.calls.lock());
    assert!(
        bot.logs.debug_lines().iter().any(|l| l.contains("[Guard]") && l.contains("399")),
        "no reason logged"
    );
}

#[test]
fn capabilities_gate_risky_commands_and_the_owner_switch_only_helps_agents() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let script = session(Role::Script, Caps::helper_default());
    for (op, params) in [
        ("shop.load", json!({"id": 5})),
        ("packet.send", json!({"packet": "%xt%zm%moveToCell%1%Enter%Spawn%"})),
        ("shop.buy", json!({"item": "x"})),
        ("bank.deposit", json!({"items": ["x"]})),
        ("plugins.load", json!({"path": "/tmp/x.lua"})),
    ] {
        assert_eq!(run(&host, &script, op, params).unwrap_err().code, ErrorCode::Forbidden, "{op}");
    }
    assert_eq!(
        run(&host, &script, "flash.call", json!({"fn": "loadShop", "args": [5]})).unwrap_err().code,
        ErrorCode::Forbidden
    );
    assert_eq!(
        run(&host, &script, "flash.call", json!({"fn": "callGameFunction", "args": ["x"]})).unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(
        run(&host, &script, "flash.call", json!({"fn": "getGameObject", "args": ["world.loginInfo.strPassword"]}))
            .unwrap_err()
            .code,
        ErrorCode::Forbidden
    );
    let agent = session(Role::Agent, Caps::agent_default());
    assert_eq!(run(&host, &agent, "shop.load", json!({"id": 5})).unwrap_err().code, ErrorCode::Forbidden);
    assert_eq!(
        run(&host, &agent, "flash.call", json!({"fn": "isLoggedIn"})).unwrap_err().code,
        ErrorCode::Forbidden
    );
    host.set_risky_for_agents(true);
    run(&host, &agent, "shop.load", json!({"id": 5})).unwrap();
    assert!(fake.saw("loadShop"));
    // The switch never reaches script connections.
    assert_eq!(run(&host, &script, "shop.load", json!({"id": 5})).unwrap_err().code, ErrorCode::Forbidden);
    // Chat stays out even with packet.send.
    assert_eq!(
        run(&host, &agent, "packet.send", json!({"packet": "%xt%zm%message%1%hi%zone%"})).unwrap_err().code,
        ErrorCode::Forbidden
    );
    host.set_risky_for_agents(false);
    assert_eq!(run(&host, &agent, "shop.load", json!({"id": 5})).unwrap_err().code, ErrorCode::Forbidden);
    // Unknown parameters are refused.
    assert_eq!(
        run(&host, &agent, "map.jump", json!({"cell": "r2", "speed": 9})).unwrap_err().code,
        ErrorCode::BadRequest
    );
}

#[cfg(all(unix, not(target_os = "android")))]
mod over_the_socket {
    use super::*;
    use crate::control::server::ControlServer;
    use crate::control::events::EventKind;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    struct Client {
        r: BufReader<UnixStream>,
        w: UnixStream,
        session: Option<u64>,
    }

    impl Client {
        fn connect(path: &std::path::Path) -> Self {
            let w = UnixStream::connect(path).unwrap();
            Self::wrap(w)
        }

        fn wrap(w: UnixStream) -> Self {
            Self {
                r: BufReader::new(w.try_clone().unwrap()),
                w,
                session: None,
            }
        }

        fn send(&mut self, v: Value) {
            writeln!(self.w, "{v}").unwrap();
        }

        /// The next frame, or `None` at end of stream or after `timeout`.
        fn recv(&mut self, timeout: Duration) -> Option<Value> {
            // macOS refuses the option on a socket the peer already closed; the read then ends.
            let _ = self.w.set_read_timeout(Some(timeout));
            let mut line = String::new();
            match self.r.read_line(&mut line) {
                Ok(0) | Err(_) => None,
                Ok(_) => Some(serde_json::from_str(line.trim()).unwrap()),
            }
        }

        /// Skips frames until one matches `pred`.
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

        fn res(&mut self, id: i64, timeout: Duration) -> Option<Value> {
            self.recv_where(timeout, |v| v["t"] == "res" && v["id"] == id)
        }

        /// The session id the server gave in its hello.
        fn hello_session(&self) -> u64 {
            self.session.expect("hello carried a session")
        }

        fn hello(&mut self, role: &str, token: Option<&str>) -> Value {
            let mut h = json!({"t": "hello", "protocol": 1, "client": "test/1", "role": role});
            if let Some(t) = token {
                h["token"] = json!(t);
            }
            self.send(h);
            let reply = self.recv(Duration::from_secs(2)).expect("hello answer");
            self.session = reply["session"].as_u64();
            reply
        }
    }

    struct Fixture {
        bot: Arc<Bot>,
        fake: Arc<FakeHost>,
        server: Arc<ControlServer>,
        host: Arc<ControlHost>,
        dir: std::path::PathBuf,
    }

    impl Fixture {
        fn new(fake: FakeHost) -> Self {
            let fake = Arc::new(fake);
            let bot = logged_in_bot(fake.clone());
            let host = host_with(&bot);
            let server = ControlServer::new(host.clone(), "test");
            let dir = scratch_dir().join("control");
            server.open(&dir).unwrap();
            Self { bot, fake, server, host, dir }
        }

        fn token(&self) -> String {
            std::fs::read_to_string(self.dir.join("token")).unwrap()
        }

        fn client(&self, role: &str) -> Client {
            let mut c = Client::connect(&self.dir.join("control.sock"));
            let h = c.hello(role, Some(&self.token()));
            assert_eq!(h["t"], "hello", "{h}");
            c
        }

        /// A helper connection on tab 1, as a launched script gets it.
        fn helper(&self, caps: Caps) -> Client {
            let (ours, theirs) = UnixStream::pair().unwrap();
            self.server.serve_stream(theirs, 1, caps).unwrap();
            let mut c = Client::wrap(ours);
            let h = c.hello("script", None);
            assert_eq!(h["t"], "hello", "{h}");
            c
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.server.shutdown();
        }
    }

    /// Branch review 2: over the socket, a helper is held to its tab: requests naming another
    /// tab are refused, it hears no other tab's events even when subscribed to everything, and
    /// window-wide commands are refused.
    #[test]
    fn a_helper_over_the_socket_stays_on_its_tab() {
        let f = Fixture::new(FakeHost::default());
        let two = logged_in_bot(Arc::new(FakeHost::default()));
        f.server.host().registry.register(2, &two);
        let mut h = f.helper(Caps::helper_default());
        h.send(json!({"t": "req", "id": 1, "op": "state", "tab": 2, "params": {"sections": ["player"]}}));
        let res = h.res(1, Duration::from_secs(2)).unwrap();
        assert_eq!(res["error"]["code"], "forbidden", "{res}");
        h.send(json!({"t": "req", "id": 2, "op": "events.subscribe", "params": {"events": ["packet.in"], "tabs": [2]}}));
        assert_eq!(h.res(2, Duration::from_secs(2)).unwrap()["error"]["code"], "forbidden");
        for (id, op) in [(3, "screenshot"), (4, "tabs.list"), (5, "bot.start")] {
            h.send(json!({"t": "req", "id": id, "op": op}));
            let res = h.res(id, Duration::from_secs(2)).unwrap();
            assert_eq!(res["error"]["code"], "forbidden", "{op}: {res}");
        }
        h.send(json!({"t": "req", "id": 6, "op": "events.subscribe", "params": {"events": ["packet.in"]}}));
        assert_eq!(h.res(6, Duration::from_secs(2)).unwrap()["ok"], true);
        two.capture.process(b"%xt%zm%moveToCell%1%Other%Spawn%", false);
        f.bot.capture.process(b"%xt%zm%moveToCell%1%Mine%Spawn%", false);
        let ev = h
            .recv_where(Duration::from_secs(2), |v| v["t"] == "event" && v["event"] == "packet.in")
            .expect("own tab's event");
        assert_eq!(ev["tab"], 1, "{ev}");
        let other = h.recv_where(Duration::from_millis(300), |v| v["t"] == "event" && v["tab"] == 2);
        assert!(other.is_none(), "heard tab 2: {other:?}");
    }

    /// A home folder long enough that `<Application Support>/BeastQuest/control/control.sock` is
    /// past the Unix socket limit gets the short per-user folder; a normal one keeps its own.
    #[test]
    fn a_long_home_folder_gets_a_short_control_folder() {
        use crate::control::{SOCKET_NAME, SOCKET_PATH_MAX, control_dir_for, short_control_dir};
        let short = short_control_dir();
        assert!(short.join(SOCKET_NAME).as_os_str().len() <= SOCKET_PATH_MAX, "{}", short.display());
        let normal = std::path::PathBuf::from("/Users/me/Library/Application Support/BeastQuest");
        assert_eq!(control_dir_for(None, &normal), normal.join("control"));
        let long = std::path::PathBuf::from(format!("/Users/{}/Library/Application Support/BeastQuest", "x".repeat(60)));
        assert!(long.join("control").join(SOCKET_NAME).as_os_str().len() > SOCKET_PATH_MAX);
        assert_eq!(control_dir_for(None, &long), short);
        // The override is taken as given (its own length is checked when the socket opens).
        let mine = std::ffi::OsString::from("/x/y");
        assert_eq!(control_dir_for(Some(mine), &long), std::path::PathBuf::from("/x/y"));
    }

    /// A socket path past the limit is refused before binding, in plain words, and the reason is
    /// left in `<dir>/last-error` (owner-only) for the CLI; a later good start clears it.
    #[test]
    fn a_socket_path_too_long_is_refused_in_plain_words() {
        use std::os::unix::fs::PermissionsExt;
        let bot = logged_in_bot(Arc::new(FakeHost::default()));
        let server = ControlServer::new(host_with(&bot), "test");
        let dir = scratch_dir().join("d".repeat(110));
        let err = server.open(&dir).unwrap_err().to_string();
        assert!(err.contains("too long") && (err.contains("103") || err.contains("107")), "{err}");
        let saved = std::fs::read_to_string(dir.join(crate::control::LAST_ERROR_NAME)).unwrap();
        assert_eq!(saved, err);
        assert_eq!(std::fs::metadata(dir.join(crate::control::LAST_ERROR_NAME)).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!server.is_open());

        let good = scratch_dir().join("control");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(good.join(crate::control::LAST_ERROR_NAME), "old").unwrap();
        server.open(&good).unwrap();
        assert!(!good.join(crate::control::LAST_ERROR_NAME).exists());
        server.close();
    }

    /// A control folder that belongs to another user (a squatter in a shared folder) is refused,
    /// never taken over or used.
    #[test]
    fn a_control_folder_owned_by_another_user_is_refused() {
        let bot = logged_in_bot(Arc::new(FakeHost::default()));
        let server = ControlServer::new(host_with(&bot), "test");
        let err = server.open(std::path::Path::new("/usr")).unwrap_err().to_string();
        assert!(err.contains("belongs to another user"), "{err}");
    }

    #[test]
    fn files_are_private_and_a_path_connection_needs_the_token() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new(FakeHost::default());
        let mode = |p: std::path::PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(f.dir.clone()), 0o700);
        assert_eq!(mode(f.dir.join("token")), 0o600);
        assert_eq!(mode(f.dir.join("control.sock")), 0o600);
        assert_eq!(f.token().len(), 64);

        let sock = f.dir.join("control.sock");
        // No token.
        let mut c = Client::connect(&sock);
        let bye = c.hello("agent", None);
        assert_eq!((bye["t"].as_str(), bye["code"].as_str()), (Some("bye"), Some("unauthorized")));
        assert!(c.recv(Duration::from_secs(1)).is_none(), "connection stayed open");
        // Wrong token.
        let mut c = Client::connect(&sock);
        assert_eq!(c.hello("agent", Some(&"0".repeat(64)))["code"], "unauthorized");
        // A request before hello.
        let mut c = Client::connect(&sock);
        c.send(json!({"t": "req", "id": 1, "op": "state"}));
        assert_eq!(c.recv(Duration::from_secs(1)).unwrap()["t"], "bye");
        assert!(c.recv(Duration::from_secs(1)).is_none());
        // Something that is not JSON at all (an HTTP request) is closed without a reply.
        let mut c = Client::connect(&sock);
        writeln!(c.w, "GET / HTTP/1.1\r").unwrap();
        assert!(c.recv(Duration::from_secs(1)).is_none());
        // Wrong protocol.
        let mut c = Client::connect(&sock);
        c.send(json!({"t": "hello", "protocol": 2, "client": "x", "role": "agent", "token": f.token()}));
        assert_eq!(c.recv(Duration::from_secs(1)).unwrap()["code"], "protocol_mismatch");
        // The right token.
        let mut c = f.client("agent");
        c.send(json!({"t": "req", "id": 7, "op": "tabs.list"}));
        let res = c.res(7, Duration::from_secs(2)).unwrap();
        assert_eq!(res["ok"], true, "{res}");
        assert_eq!(res["value"]["tabs"][0]["tab"], 1);
        // Closing removes the socket and token and says goodbye.
        f.server.close();
        assert_eq!(
            c.recv_where(Duration::from_secs(2), |v| v["t"] == "bye").unwrap()["code"],
            "server_stopping"
        );
        assert!(!f.dir.join("control.sock").exists() && !f.dir.join("token").exists());
    }

    /// "Cancelled" always means nothing new is held, whenever the cancel arrives.
    #[test]
    fn a_cancelled_hold_request_says_truly_whether_it_holds() {
        let f = Fixture::new(FakeHost::default());
        let mut c = f.client("agent");
        for id in 1..=200 {
            c.send(json!({"t": "req", "id": id, "op": "options.hold", "params": {"fps": 20}}));
            c.send(json!({"t": "cancel", "id": id}));
            let res = c.res(id, Duration::from_secs(2)).expect("one answer");
            assert_eq!(res["ok"] == true, !f.bot.options.holds().is_empty(), "{res}");
            f.bot.options.release_all();
        }
    }

    /// Kept waiting past its time, a hold says "timeout"; a cancelled release releases nothing.
    #[test]
    fn a_waiting_hold_times_out_and_a_cancelled_release_keeps_the_hold() {
        let f = Fixture::new(FakeHost::default());
        let mut c = f.client("agent");
        let gate = f.host.hold_gate.lock();
        c.send(json!({"t": "req", "id": 1, "op": "options.hold", "params": {"fps": 20}, "timeout_ms": 50}));
        std::thread::sleep(Duration::from_millis(1500));
        drop(gate);
        let res = c.res(1, Duration::from_secs(2)).expect("one answer");
        assert_eq!(res["error"]["code"], "timeout", "{res}");
        assert!(f.bot.options.holds().is_empty());

        c.send(json!({"t": "req", "id": 2, "op": "options.hold", "params": {"fps": 20}}));
        assert_eq!(c.res(2, Duration::from_secs(2)).unwrap()["ok"], true);
        let gate = f.host.hold_gate.lock();
        c.send(json!({"t": "req", "id": 3, "op": "options.release", "params": {}}));
        c.send(json!({"t": "cancel", "id": 3}));
        std::thread::sleep(Duration::from_millis(200));
        drop(gate);
        let res = c.res(3, Duration::from_secs(2)).expect("one answer");
        assert_eq!(res["error"]["code"], "cancelled", "{res}");
        assert_eq!(f.bot.options.holds().len(), 1);
    }

    #[test]
    fn a_hold_ends_when_its_connection_does() {
        let f = Fixture::new(FakeHost::default());
        f.bot.options.update(|o| o.lag_killer = true);
        let mut c = f.client("agent");
        c.send(json!({"t": "req", "id": 1, "op": "options.hold", "params": {"lag_killer": false}}));
        assert_eq!(c.res(1, Duration::from_secs(2)).unwrap()["value"]["lag_killer"], false);
        assert!(!f.bot.options.get().lag_killer);
        drop(c);
        let end = Instant::now() + Duration::from_secs(5);
        while !f.bot.options.get().lag_killer && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(f.bot.options.get().lag_killer, "the tab's own setting is back");
        // And when the owner turns AI Control off.
        let mut c = f.client("agent");
        c.send(json!({"t": "req", "id": 1, "op": "options.hold", "params": {"lag_killer": false}}));
        assert_eq!(c.res(1, Duration::from_secs(2)).unwrap()["ok"], true);
        f.server.close();
        let end = Instant::now() + Duration::from_secs(5);
        while !f.bot.options.holds().is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(f.bot.options.holds().is_empty());
    }

    /// Audit finding 4: the role comes from how a client connected, never from its hello.
    #[test]
    fn a_path_connection_is_always_an_agent() {
        let f = Fixture::new(FakeHost::default());
        let mut c = Client::connect(&f.dir.join("control.sock"));
        let bye = c.hello("script", Some(&f.token()));
        assert_eq!((bye["t"].as_str(), bye["code"].as_str()), (Some("bye"), Some("bad_hello")), "{bye}");
        assert!(c.recv(Duration::from_secs(1)).is_none(), "connection stayed open");
        let mut c = f.client("agent");
        c.send(json!({"t": "req", "id": 1, "op": "flash.call", "params": {"fn": "isLoggedIn"}}));
        assert_eq!(c.res(1, Duration::from_secs(2)).unwrap()["error"]["code"], "forbidden");
        // A launched helper cannot claim to be an agent either.
        let (ours, theirs) = UnixStream::pair().unwrap();
        f.server.serve_stream(theirs, 1, Caps::helper_default()).unwrap();
        let mut h = Client::wrap(ours);
        assert_eq!(h.hello("agent", None)["code"], "bad_hello");
    }

    #[test]
    fn a_script_connection_cannot_open_shops_or_send_packets() {
        let f = Fixture::new(FakeHost::default());
        let mut c = f.helper(Caps::helper_default());
        for (id, op, params) in [
            (1, "shop.load", json!({"id": 5})),
            (2, "packet.send", json!({"packet": "%xt%zm%moveToCell%1%Enter%Spawn%"})),
            (3, "flash.call", json!({"fn": "loadShop", "args": [5]})),
        ] {
            c.send(json!({"t": "req", "id": id, "op": op, "params": params}));
            let res = c.res(id, Duration::from_secs(2)).unwrap();
            assert_eq!(res["error"]["code"], "forbidden", "{op}: {res}");
        }
        assert!(!f.fake.saw("loadShop"));
        // A launched helper given the shop capability may open shop 5, never 399.
        let mut h = f.helper(Caps::helper_default().with(Cap::Shop));
        h.send(json!({"t": "req", "id": 1, "op": "shop.load", "params": {"id": 399}}));
        assert_eq!(h.res(1, Duration::from_secs(2)).unwrap()["error"]["code"], "blocked");
        h.send(json!({"t": "req", "id": 2, "op": "shop.load", "params": {"id": 5}}));
        assert_eq!(h.res(2, Duration::from_secs(10)).unwrap()["ok"], true);
    }

    #[test]
    fn a_hung_game_call_times_out_and_the_connection_keeps_working() {
        let f = Fixture::new(FakeHost::hanging(&["isLoggedIn"], Duration::from_secs(2)));
        let mut c = f.helper(Caps::helper_default());
        let t0 = Instant::now();
        c.send(json!({"t": "req", "id": 1, "op": "flash.call", "params": {"fn": "isLoggedIn"}, "timeout_ms": 300}));
        c.send(json!({"t": "ping", "id": 9}));
        let pong = c.recv_where(Duration::from_millis(500), |v| v["t"] == "pong").expect("pong while a call hangs");
        assert_eq!(pong["id"], 9);
        c.send(json!({"t": "req", "id": 2, "op": "state", "params": {"sections": ["player"]}}));
        assert_eq!(c.res(2, Duration::from_millis(500)).expect("state while a call hangs")["ok"], true);
        let res = c.res(1, Duration::from_secs(2)).unwrap();
        assert_eq!(res["error"]["code"], "timeout", "{res}");
        let took = t0.elapsed();
        assert!(took < Duration::from_millis(1000), "timeout answered after {took:?}");
        // `state` ran on its own worker and made no game calls there.
        assert!(f.fake.calls_by_thread_name("control-state").is_empty());
    }

    /// Audit finding 5: a client that stops reading never delays anyone else, and the owner's
    /// switch (`close`, on the main thread) never waits for it.
    #[test]
    fn a_client_that_stops_reading_delays_nobody() {
        let f = Fixture::new(FakeHost::hanging(&["isLoggedIn"], Duration::from_secs(3)));
        // The stuck client: subscribes to every game message, then never reads again.
        let mut stuck = f.client("agent");
        stuck.send(json!({"t": "req", "id": 1, "op": "events.subscribe", "params": {"events": ["packet.in"]}}));
        assert_eq!(stuck.res(1, Duration::from_secs(1)).unwrap()["ok"], true);
        for _ in 0..3000 {
            f.bot.capture.process(b"%xt%zm%moveToCell%1%Enter%Spawn%", false);
        }
        // Its own request times out; that answer must not hold the watchdog.
        stuck.send(json!({"t": "req", "id": 2, "op": "wait.for", "params": {"until": {"map": "yulgar"}}, "timeout_ms": 100}));
        std::thread::sleep(Duration::from_millis(20));
        let mut other = f.helper(Caps::helper_default());
        let t0 = Instant::now();
        other.send(json!({"t": "req", "id": 1, "op": "flash.call", "params": {"fn": "isLoggedIn"}, "timeout_ms": 300}));
        let res = other.res(1, Duration::from_secs(5)).unwrap();
        assert_eq!(res["error"]["code"], "timeout", "{res}");
        assert!(t0.elapsed() < Duration::from_millis(1500), "another client's timeout waited {:?}", t0.elapsed());

        // A client flooding pings it never reads is dropped, not waited for.
        let mut flood = f.client("agent");
        let flood_session = flood.hello_session();
        let _ = flood.w.set_write_timeout(Some(Duration::from_secs(2)));
        for i in 0..4000 {
            if writeln!(flood.w, "{}", json!({"t": "ping", "id": i})).is_err() {
                break;
            }
        }
        let end = Instant::now() + Duration::from_secs(3);
        while f.server.clients().iter().any(|c| c.session == flood_session) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!f.server.clients().iter().any(|c| c.session == flood_session), "flooding client kept");

        // Turning control off does not wait for the stuck client.
        let t0 = Instant::now();
        f.server.close();
        assert!(t0.elapsed() < Duration::from_millis(500), "close() took {:?}", t0.elapsed());
        drop(stuck);
    }

    /// Audit finding 9: a risky command already running ends when the owner turns the switch off.
    #[test]
    fn turning_risky_off_cancels_risky_commands_in_flight() {
        let f = Fixture::new(FakeHost::hanging(&["loadShop"], Duration::from_secs(3)));
        f.server.set_risky_for_agents(true);
        let mut c = f.client("agent");
        c.send(json!({"t": "req", "id": 1, "op": "shop.load", "params": {"id": 5}, "timeout_ms": 10000}));
        c.send(json!({"t": "req", "id": 2, "op": "wait.for", "params": {"until": {"map": "yulgar"}}, "timeout_ms": 10000}));
        std::thread::sleep(Duration::from_millis(200));
        let t0 = Instant::now();
        f.server.set_risky_for_agents(false);
        let res = c.res(1, Duration::from_secs(2)).expect("an answer");
        assert_eq!(res["error"]["code"], "cancelled", "{res}");
        assert!(t0.elapsed() < Duration::from_millis(500), "took {:?}", t0.elapsed());
        // Everyday commands keep running.
        assert!(c.res(2, Duration::from_millis(300)).is_none(), "wait.for was ended too");
    }

    /// Audit finding 12: the mask on each tab is the union of what every client wants, even
    /// when clients subscribe at the same moment.
    #[test]
    fn concurrent_subscriptions_never_lose_a_mask() {
        let f = Fixture::new(FakeHost::default());
        let kinds = [("monster.killed", EventKind::MonsterKilled), ("player.died", EventKind::PlayerDied)];
        assert!(!f.bot.events.wants(EventKind::MonsterKilled) && !f.bot.events.wants(EventKind::PlayerDied));
        let mut a = f.client("agent");
        let mut b = f.client("agent");
        for round in 0..300 {
            for (c, (name, _)) in [(&mut a, kinds[0]), (&mut b, kinds[1])] {
                c.send(json!({"t": "req", "id": round * 2, "op": "events.subscribe", "params": {"events": [name]}}));
            }
            assert_eq!(a.res(round * 2, Duration::from_secs(2)).unwrap()["ok"], true);
            assert_eq!(b.res(round * 2, Duration::from_secs(2)).unwrap()["ok"], true);
            for (_, k) in kinds {
                assert!(f.bot.events.wants(k), "round {round}: {} lost", k.as_str());
            }
            for c in [&mut a, &mut b] {
                c.send(json!({"t": "req", "id": round * 2 + 1, "op": "events.unsubscribe"}));
            }
            assert_eq!(a.res(round * 2 + 1, Duration::from_secs(2)).unwrap()["ok"], true);
            assert_eq!(b.res(round * 2 + 1, Duration::from_secs(2)).unwrap()["ok"], true);
            for (_, k) in kinds {
                assert!(!f.bot.events.wants(k), "round {round}: {} left on", k.as_str());
            }
        }
    }

    /// Audit finding 6: a request that timed out frees its slot and its id at once, even while
    /// its game call is still running.
    #[test]
    fn a_timed_out_request_frees_its_slot() {
        let f = Fixture::new(FakeHost::hanging(&["isLoggedIn"], Duration::from_millis(1500)));
        let mut c = f.helper(Caps::helper_default());
        for id in 1..=8 {
            c.send(json!({"t": "req", "id": id, "op": "flash.call", "params": {"fn": "isLoggedIn"}, "timeout_ms": 100}));
        }
        let mut timed_out = std::collections::HashSet::new();
        while timed_out.len() < 8 {
            let res = c.recv_where(Duration::from_secs(1), |v| v["t"] == "res").expect("all eight answer");
            assert_eq!(res["error"]["code"], "timeout", "{res}");
            timed_out.insert(res["id"].as_i64().unwrap());
        }
        // The eight game calls are still hanging, but their slots are free.
        c.send(json!({"t": "req", "id": 1, "op": "state", "params": {"sections": ["player"]}}));
        let res = c.res(1, Duration::from_millis(500)).unwrap();
        assert_eq!(res["ok"], true, "{res}");
        c.send(json!({"t": "req", "id": 9, "op": "state", "params": {"sections": ["player"]}}));
        assert_eq!(c.res(9, Duration::from_millis(500)).unwrap()["ok"], true);
    }

    /// Answering a request early does not hide the thread that still works for it: a client that
    /// keeps asking while its calls hang is told to wait, and gets in again once they end.
    #[test]
    fn hung_requests_cannot_pile_up_threads() {
        let f = Fixture::new(FakeHost::hanging(&["isLoggedIn"], Duration::from_millis(1500)));
        let mut c = f.helper(Caps::helper_default());
        let mut said = Vec::new();
        for round in 0..3 {
            for n in 0..8 {
                c.send(json!({"t": "req", "id": round * 8 + n, "op": "flash.call", "params": {"fn": "isLoggedIn"}, "timeout_ms": 50}));
            }
            for _ in 0..8 {
                let res = c.recv_where(Duration::from_secs(1), |v| v["t"] == "res").expect("an answer");
                said.push(res["error"]["code"].as_str().unwrap_or("ok").to_string());
            }
        }
        assert!(said[..16].iter().all(|s| s == "timeout"), "{said:?}");
        assert!(said[16..].iter().all(|s| s == "busy"), "{said:?}");
        std::thread::sleep(Duration::from_millis(1800));
        c.send(json!({"t": "req", "id": 99, "op": "state", "params": {"sections": ["player"]}}));
        assert_eq!(c.res(99, Duration::from_secs(1)).unwrap()["ok"], true);
    }

    /// Audit finding 10: only a launched helper may write the Script log, its text is cleaned
    /// and rate limited, and `logs.tail` marks every line untrusted.
    #[test]
    fn notes_need_a_helper_and_are_cleaned() {
        let f = Fixture::new(FakeHost::default());
        let mut agent = f.client("agent");
        agent.send(json!({"t": "note", "op": "log", "params": {"level": "info", "text": "AGENT-PLANTED"}}));
        agent.send(json!({"t": "note", "op": "script.status", "params": {"state": "running", "name": "AGENT-STATUS"}}));
        let mut h = f.helper(Caps::helper_default());
        h.send(json!({"t": "note", "op": "log", "params": {"level": "in\nfo", "text": "line one\n[Debug] fake line\u{1b}[31m"}}));
        for i in 0..200 {
            h.send(json!({"t": "note", "op": "log", "params": {"text": format!("flood {i}")}}));
        }
        // A round trip after the notes, so every note was read.
        h.send(json!({"t": "req", "id": 1, "op": "tabs.list"}));
        assert!(h.res(1, Duration::from_secs(2)).is_some());
        agent.send(json!({"t": "req", "id": 1, "op": "tabs.list"}));
        assert!(agent.res(1, Duration::from_secs(2)).is_some());
        let lines = f.bot.logs.script_lines();
        assert!(!lines.iter().any(|l| l.contains("AGENT-")), "an agent wrote the Script log: {lines:?}");
        let first = lines.iter().find(|l| l.contains("line one")).expect("the helper's line");
        assert!(!first.chars().any(char::is_control), "{first:?}");
        let floods = lines.iter().filter(|l| l.contains("flood")).count();
        assert!(floods <= 40, "{floods} flood lines got through");
        agent.send(json!({"t": "req", "id": 2, "op": "logs.tail", "params": {"channel": "script"}}));
        let res = agent.res(2, Duration::from_secs(2)).unwrap();
        let tail = res["value"]["lines"].as_array().unwrap();
        assert!(!tail.is_empty() && tail.iter().all(|l| l["untrusted"] == true), "{res}");
    }

    #[test]
    fn a_secret_in_a_helpers_note_never_reaches_the_script_log() {
        let f = Fixture::new(FakeHost::default());
        let mut h = f.helper(Caps::helper_default());
        h.send(json!({"t": "note", "op": "log", "params": {"level": "info", "text": "note password=hunter22"}}));
        h.send(json!({"t": "note", "op": "script.status", "params": {"state": "running", "name": "status token=hunter22"}}));
        h.send(json!({"t": "req", "id": 1, "op": "tabs.list"}));
        assert!(h.res(1, Duration::from_secs(2)).is_some());
        let lines = f.bot.logs.script_lines();
        assert!(lines.iter().any(|l| l.contains("note")), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains("hunter22")), "{lines:?}");
    }

    /// PLAUSIBLE item: a second app opening the same folder cannot take over the socket and
    /// token of the first, and closing removes only files the server itself made.
    #[test]
    fn a_second_server_cannot_take_over_the_socket() {
        let f = Fixture::new(FakeHost::default());
        let token = f.token();
        let other = ControlServer::new(host_with(&logged_in_bot(Arc::new(FakeHost::default()))), "second");
        let err = other.open(&f.dir).expect_err("a second server opened the same socket");
        assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse, "{err}");
        assert_eq!(f.token(), token, "the token was rewritten");
        let mut c = f.client("agent");
        c.send(json!({"t": "req", "id": 1, "op": "tabs.list"}));
        assert_eq!(c.res(1, Duration::from_secs(2)).unwrap()["ok"], true);

        // Files that are no longer ours (another app replaced them) are left alone on close.
        std::fs::remove_file(f.dir.join("control.sock")).unwrap();
        let _theirs = std::os::unix::net::UnixListener::bind(f.dir.join("control.sock")).unwrap();
        std::fs::remove_file(f.dir.join("token")).unwrap();
        std::fs::write(f.dir.join("token"), "theirs").unwrap();
        f.server.close();
        assert!(f.dir.join("control.sock").exists(), "closed another app's socket");
        assert_eq!(std::fs::read_to_string(f.dir.join("token")).unwrap(), "theirs");
    }

    /// PLAUSIBLE item: a client that drips its hello a byte at a time is closed when the
    /// whole hello takes longer than the limit, not only when one read does.
    #[test]
    fn a_dripped_hello_is_cut_off() {
        let f = Fixture::new(FakeHost::default());
        let mut c = Client::connect(&f.dir.join("control.sock"));
        let t0 = Instant::now();
        let mut closed = false;
        while t0.elapsed() < Duration::from_secs(9) {
            if c.w.write_all(b" ").is_err() {
                closed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
        assert!(closed, "still open after {:?}", t0.elapsed());
        assert!(t0.elapsed() < Duration::from_millis(7000), "closed after {:?}", t0.elapsed());
    }

    /// PLAUSIBLE item: closing a tab sends `stop` to the helper working on it.
    #[test]
    fn closing_a_tab_sends_stop() {
        let f = Fixture::new(FakeHost::default());
        let mut h = f.helper(Caps::helper_default());
        h.send(json!({"t": "req", "id": 1, "op": "wait.for", "params": {"until": {"map": "yulgar"}}, "timeout_ms": 60000}));
        assert!(h.res(1, Duration::from_millis(200)).is_none());
        f.server.host().registry.remove(1);
        let stop = h.recv_where(Duration::from_secs(1), |v| v["t"] == "stop").expect("stop frame");
        assert_eq!(stop["tab"], 1);
        assert!(h.res(1, Duration::from_secs(1)).is_some(), "the call ended");
    }

    #[test]
    fn stop_and_tab_close_cancel_a_pending_text_question() {
        use crate::control::prompt;
        for close in [false, true] {
            let f = Fixture::new(FakeHost::default());
            let mut h = f.helper(Caps::helper_default());
            h.send(json!({"t":"req","id":1,"op":"ui.input","params":{"text":"Name?"}}));
            let end = Instant::now() + Duration::from_secs(3);
            while prompt::pending(&f.bot).is_none() {
                assert!(Instant::now() < end, "the helper's question never opened");
                std::thread::sleep(Duration::from_millis(5));
            }
            let id = prompt::pending(&f.bot).unwrap().id;
            if close {
                f.server.host().registry.remove(1);
            } else {
                f.bot.stop_bot();
            }
            let reply = h.res(1, Duration::from_secs(2)).expect("question ended");
            // A stop frame can end the request before the question worker replies.
            assert!(reply["error"]["code"] == "stopped" || reply["value"] == json!({"text":null, "timed_out":false}), "{reply}");
            while prompt::pending(&f.bot).is_some() {
                assert!(Instant::now() < end, "the question stayed open");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!prompt::answer_text(&f.bot, id, "late"));
        }
    }

    #[test]
    fn in_flight_cap_and_cancel() {
        let f = Fixture::new(FakeHost::hanging(&["isLoggedIn"], Duration::from_millis(1500)));
        let mut c = f.helper(Caps::helper_default());
        for id in 1..=8 {
            c.send(json!({"t": "req", "id": id, "op": "flash.call", "params": {"fn": "isLoggedIn"}, "timeout_ms": 10000}));
        }
        c.send(json!({"t": "req", "id": 9, "op": "state"}));
        assert_eq!(c.res(9, Duration::from_secs(1)).unwrap()["error"]["code"], "busy");
        c.send(json!({"t": "cancel", "id": 3}));
        assert_eq!(c.res(3, Duration::from_secs(1)).unwrap()["error"]["code"], "cancelled");
        assert_eq!(c.res(4, Duration::from_secs(3)).unwrap()["ok"], true);
    }

    #[test]
    fn stop_reaches_a_blocked_fight_within_one_second() {
        let f = Fixture::new(FakeHost::default());
        let mut h = f.helper(Caps::helper_default());
        h.send(json!({"t": "req", "id": 1, "op": "combat.kill",
            "params": {"monster": "Frogzard", "item": "Frogzard Tongue", "qty": 5}, "timeout_ms": 60000}));
        // Still fighting after a while.
        assert!(h.res(1, Duration::from_millis(400)).is_none());
        let t0 = Instant::now();
        f.bot.stop_bot(); // The owner presses Stop.
        let stop = h.recv_where(Duration::from_secs(1), |v| v["t"] == "stop").expect("stop frame");
        assert_eq!(stop["tab"], 1);
        let res = h.res(1, Duration::from_secs(1)).expect("answer");
        assert_eq!(res["error"]["code"], "stopped", "{res}");
        assert!(t0.elapsed() < Duration::from_secs(1), "took {:?}", t0.elapsed());
        // The engine side really ends too (its slot frees once the fight returns).
        let end = Instant::now() + Duration::from_secs(1);
        while f.server.clients().iter().any(|c| c.in_flight > 0) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(f.server.clients().iter().all(|c| c.in_flight == 0), "fight still running");

        // script.stop from another client reaches it the same way.
        h.send(json!({"t": "req", "id": 2, "op": "wait.for", "params": {"until": {"map": "yulgar"}}, "timeout_ms": 60000}));
        assert!(h.res(2, Duration::from_millis(200)).is_none());
        let mut agent = f.client("agent");
        agent.send(json!({"t": "req", "id": 1, "op": "script.stop", "params": {"reason": "enough"}}));
        assert_eq!(agent.res(1, Duration::from_secs(1)).unwrap()["ok"], true);
        assert_eq!(h.res(2, Duration::from_secs(1)).unwrap()["error"]["code"], "stopped");
    }

    #[test]
    fn events_arrive_for_subscribers_only() {
        let f = Fixture::new(FakeHost::default());
        let mut c = f.client("agent");
        c.send(json!({"t": "req", "id": 1, "op": "events.subscribe", "params": {"events": ["*"]}}));
        assert_eq!(c.res(1, Duration::from_secs(1)).unwrap()["ok"], true);
        // Only a monster that is in the room can be reported as killed.
        f.bot.state.monsters.write().push(crate::game::state::RoomMonster {
            mon_map_id: 3,
            name: "Slime".into(),
            ..Default::default()
        });
        f.bot
            .capture
            .process(br#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"3":{"intHP":0}}}}}"#, false);
        let ev = c.recv_where(Duration::from_secs(1), |v| v["t"] == "event").expect("event");
        assert_eq!(ev["event"], "monster.killed");
        assert_eq!(ev["data"]["mon_map_id"], 3);
        assert_eq!(ev["seq"], 1);
        // Packets only when named.
        f.bot.capture.process(b"%xt%zm%moveToCell%1%Enter%Spawn%", true);
        assert!(c.recv_where(Duration::from_millis(200), |v| v["event"] == "packet.out").is_none());
        c.send(json!({"t": "req", "id": 2, "op": "events.subscribe", "params": {"events": ["packet.out"]}}));
        assert_eq!(c.res(2, Duration::from_secs(1)).unwrap()["ok"], true);
        f.bot.capture.process(b"%xt%zm%moveToCell%1%Enter%Spawn%", true);
        let ev = c.recv_where(Duration::from_secs(1), |v| v["event"] == "packet.out").expect("packet event");
        assert_eq!(ev["data"]["untrusted"], true);
    }

    #[test]
    fn a_launched_helper_talks_over_descriptor_3() {
        let f = Fixture::new(FakeHost::default());
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(r#"printf '%s\n' "$HELLO" >&3; head -n 1 <&3; echo "fd=$BEASTQUEST_CONTROL_FD tab=$BEASTQUEST_CONTROL_TAB""#)
            .env("HELLO", r#"{"t":"hello","protocol":1,"client":"sh","role":"script"}"#)
            .stdout(std::process::Stdio::piped());
        let child = f.server.launch_helper(cmd, 1, Caps::helper_default()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let first: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(first["t"], "hello", "{text}");
        assert_eq!(first["tab"], 1);
        assert_eq!(first["role"], "script");
        assert!(text.contains("fd=3 tab=1"), "{text}");
    }
}

#[test]
fn no_role_reads_the_account_email_or_password() {
    let fake = Arc::new(FakeHost {
        answers: vec![(
            "getGameObject",
            r#"{"strUsername":"Hero","strEmail":"owner@example.com","intLevel":50,"strPassword":"p4ss"}"#,
        )],
        ..FakeHost::default()
    });
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let script = session(Role::Script, Caps::helper_default());

    let v = run(&host, &script, "flash.call", json!({"fn": "getGameObject", "args": ["world.myAvatar.objData.strEmail"]})).unwrap();
    assert_eq!(v, json!(""), "the email path reads as empty");
    assert!(!fake.saw("getGameObject"), "and never reaches the game");

    let v = run(&host, &script, "flash.call", json!({"fn": "getGameObject", "args": ["world.myAvatar.objData"]})).unwrap();
    let text = v.as_str().unwrap();
    assert!(!text.contains("owner@example.com") && !text.contains("p4ss"), "{text}");
    assert!(text.contains("Hero"), "{text}");
}

/// Keeps every message the control server pushes to either side.
#[derive(Default)]
struct RecordingSink {
    to_server: Mutex<Vec<String>>,
    to_client: Mutex<Vec<String>>,
}

impl crate::capture::PacketSink for RecordingSink {
    fn send_to_server(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.to_server.lock().push(String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_string());
        Ok(())
    }
    fn send_to_client(&self, bytes: Vec<u8>) -> Result<(), String> {
        self.to_client.lock().push(String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_string());
        Ok(())
    }
}

#[test]
fn script_only_commands_send_fixed_messages_and_agents_never_reach_them() {
    let fake = Arc::new(FakeHost {
        answers: vec![
            ("getGameObject", "false"),
            ("getQuestValues", r#"{"7":{"loaded":true,"available":true,"max_turnins":3}}"#),
            ("getCooldowns", r#"{"gcdMs":420,"skills":[0,1500],"locks":{"loadShop":900}}"#),
        ],
        ..FakeHost::default()
    });
    let bot = logged_in_bot(fake.clone());
    let mut snap = bot.state.snapshot();
    snap.uid = 42;
    bot.state.update_player(snap);
    let sink = Arc::new(RecordingSink::default());
    bot.capture.set_sink(sink.clone());
    let host = host_with(&bot);
    let script = session(Role::Script, Caps::helper_default());
    let agent = session(Role::Agent, Caps::agent_default());
    host.set_risky_for_agents(true);

    let script_only: [(&str, Value); 8] = [
        ("player.afk_clear", json!({})),
        ("map.house", json!({})),
        ("player.pref", json!({"key": "bWhisper", "value": false})),
        ("mail.list", json!({"cursor": 2})),
        ("mail.claim", json!({"id": 9})),
        ("quest.update_client", json!({"slot": 3, "value": 5})),
        ("chat.local", json!({"channel": "server", "text": "Farm done"})),
        ("options.lite", json!({"flags": {"bUntargetSelf": true, "disRed": true}, "hide_monsters": true})),
    ];
    for (op, params) in &script_only {
        assert_eq!(
            run(&host, &agent, op, params.clone()).unwrap_err().code,
            ErrorCode::Forbidden,
            "{op} must stay script-only, even with risky actions on"
        );
    }
    assert!(sink.to_server.lock().is_empty() && sink.to_client.lock().is_empty());
    for (op, params) in script_only {
        run(&host, &script, op, params).unwrap_or_else(|e| panic!("{op}: {e:?}"));
    }
    assert_eq!(
        *sink.to_server.lock(),
        vec![
            "%xt%zm%afk%1%false%",
            "%xt%zm%house%1%Hero%",
            "%xt%zm%cmd%1%uopref%bWhisper%false%",
            "%xt%zm%mailList%42%2%",
            "%xt%zm%mailClaim%42%9%",
        ]
    );
    let client = sink.to_client.lock().clone();
    assert_eq!(client.len(), 2);
    assert!(client[0].contains("\"updateQuest\""), "{}", client[0]);
    assert_eq!(client[1], "%xt%chatm%0%server~Farm done%BeastQuest%");
    let calls: Vec<String> = fake.calls.lock().iter().map(|(n, a, ..)| format!("{n} {a}")).collect();
    assert!(calls.iter().any(|c| c.contains("setGameObject") && c.contains("litePreference.data.bUntargetSelf")), "{calls:?}");
    assert!(calls.iter().any(|c| c.contains("setGameObject") && c.contains("litePreference.data.dOptions.disRed")), "{calls:?}");
    assert!(calls.iter().any(|c| c.contains("world.toggleMonsters")), "red X hidden means monsters shown: {calls:?}");

    // A badge message reaches the server as written, and the window is told about the badge too.
    let badge = "%xt%zm%setAchievement%1%ia0%24%1%";
    let sender = session(Role::Script, Caps::helper_default().with(Cap::PacketSend));
    run(&host, &sender, "packet.send", json!({"packet": badge})).unwrap();
    assert_eq!(sink.to_server.lock().last().unwrap(), badge);
    let client = sink.to_client.lock().clone();
    assert_eq!(client.len(), 3);
    assert!(client[2].contains("\"setAchievement\"") && client[2].contains("\"index\":24"), "{}", client[2]);
    run(&host, &sender, "packet.send", json!({"packet": "%xt%zm%gar%1%0%"})).unwrap();
    assert_eq!(sink.to_client.lock().len(), 3, "other messages do not touch the window");

    // Refusals: names off the lists, and the guard still sees every fixed message.
    for (op, params) in [
        ("player.pref", json!({"key": "bAdmin", "value": true})),
        ("options.lite", json!({"flags": {"termsAgree": true}})),
        ("options.lite", json!({"flags": {"bHideMons": "yes"}})),
        ("chat.local", json!({"channel": "moderator", "text": "hi"})),
        ("chat.local", json!({"channel": "server", "text": "x%xt%zm%message%1%hi%"})),
        ("quest.values", json!({"ids": []})),
    ] {
        assert_eq!(run(&host, &script, op, params).unwrap_err().code, ErrorCode::BadRequest, "{op}");
    }

    // Reads every role may make.
    let v = run(&host, &agent, "quest.values", json!({"ids": [7]})).unwrap();
    assert_eq!(v["quests"]["7"]["max_turnins"], 3);
    let v = run(&host, &agent, "player.cooldowns", json!({})).unwrap();
    assert_eq!(v["gcd_ms"], 420);
    assert_eq!(v["skills_ms"][1], 1500);
    assert_eq!(v["locks_ms"]["loadShop"], 900);

    // The extra object paths are script-only (flash.call itself is) and exact.
    run(&host, &script, "flash.call", json!({"fn": "getGameObject", "args": ["ui.monsterIcon.redX.visible"]})).unwrap();
    assert_eq!(
        run(&host, &script, "flash.call", json!({"fn": "getGameObject", "args": ["ui.mcInterface"]})).unwrap_err().code,
        ErrorCode::Forbidden
    );
    assert_eq!(
        run(&host, &agent, "flash.call", json!({"fn": "getGameObject", "args": ["uoPref.bGoto"]})).unwrap_err().code,
        ErrorCode::Forbidden
    );
}

#[test]
fn state_carries_the_script_helper_fields() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let snap: PlayerSnapshot = serde_json::from_str(
        r#"{"loggedIn":true,"username":"Hero","uid":42,"xp":1000,"coins":12,"className":"Rogue","classRank":10,
            "member":true,"loaded":true,"mapLoading":false,"x":300,"y":400,"server":"Twilly","serverIp":"1.2.3.4",
            "state":2,"targetName":"Frogzard","targetHp":50,"targetMaxHp":100,"targetMonMapId":3,"targetMonId":11,
            "targetState":2,"targetCell":"Enter",
            "selfAuras":[{"name":"Focus","value":2,"stacks":2,"dur":-1,"ts":0}],
            "targetAuras":[{"name":"Stun","value":1,"stacks":1,"dur":5,"ts":1}],"auraKey":"x"}"#,
    )
    .unwrap();
    bot.state.update_player(snap);
    // An older host that sends none of the new fields still parses.
    let old: PlayerSnapshot = serde_json::from_str(r#"{"loggedIn":true,"username":"Hero"}"#).unwrap();
    assert_eq!(old.uid, 0);
    bot.state.inventory.write().push(
        crate::state::parse_simple_item(&json!({"ItemID": 5, "sName": "Potion", "iQty": 3, "iStk": 99, "CharItemID": 77,
            "sType": "Item", "iLvl": 1, "EnhLvl": 0, "sMeta": "Boost", "bUpg": 0, "sDesc": "Heals"}))
        .unwrap(),
    );
    let host = host_with(&bot);
    let agent = session(Role::Agent, Caps::agent_default());
    let v = run(&host, &agent, "state", json!({"sections": ["player", "inventory", "auras"], "raw": true})).unwrap();
    let p = &v["player"];
    assert_eq!(p["uid"], 42);
    assert_eq!(p["class_name"], "Rogue");
    assert_eq!(p["member"], true);
    assert_eq!(p["server_ip"], "1.2.3.4");
    assert_eq!(p["target"]["mon_map_id"], 3);
    assert_eq!(p["target"]["state"], 2);
    let i = &v["inventory"][0];
    assert_eq!((i["char_item_id"].clone(), i["max_stack"].clone(), i["meta"].clone()), (json!(77), json!(99), json!("Boost")));
    assert_eq!(i["raw"]["sDesc"], "Heals");
    assert_eq!(v["auras"]["self"][0]["stacks"], 2);
    assert_eq!(v["auras"]["self"][0]["duration_s"], Value::Null);
    assert_eq!(v["auras"]["target"][0]["remaining_s"], 0.0);
    assert!(fake.calls.lock().is_empty(), "state makes no game calls");
    let paths = v["untrusted_paths"].as_array().unwrap();
    assert!(paths.contains(&json!("/inventory/*/raw")) && paths.contains(&json!("/auras/self/*/name")));
}

#[test]
fn drop_filter_commands_set_save_and_refuse_reject_all() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let s = session(Role::Agent, Caps::agent_default());
    // The C# helper's "reject all but these" call.
    let v = run(&host, &s, "drops.filter.set", json!({"keep": ["Dragon Scale", "Gem*"], "reject_others": true})).unwrap();
    assert_eq!(v["owner"]["keep"], json!(["Dragon Scale", "Gem*"]));
    assert_eq!(v["set_by"], "owner");
    assert!(bot.drop_governor.is_active());
    let saved = crate::drop_filter::load_saved(&host.drop_filter_path()).unwrap().unwrap();
    assert!(saved.reject_others);
    // Throwing away every drop is refused with the reason, and the old filter stays.
    for bad in [json!({"reject_others": true}), json!({"reject": ["*"]})] {
        let err = run(&host, &s, "drops.filter.set", bad).unwrap_err();
        assert_eq!(err.code, ErrorCode::Refused);
        assert!(err.message.contains("every drop would be thrown away"), "{}", err.message);
    }
    let v = run(&host, &s, "drops.filter.get", Value::Null).unwrap();
    assert_eq!(v["owner"]["keep"][0], "Dragon Scale");
    assert!(crate::drop_filter::load_saved(&host.drop_filter_path()).unwrap().is_some());
    // Clear.
    run(&host, &s, "drops.filter.set", json!({"clear": true})).unwrap();
    assert!(!bot.drop_governor.is_active());
    assert!(crate::drop_filter::load_saved(&host.drop_filter_path()).unwrap().is_none());
    // A read-only session cannot set it.
    let reader = session(Role::Agent, Caps::of(&[Cap::Read]));
    assert_eq!(
        run(&host, &reader, "drops.filter.set", json!({"keep": ["x"]})).unwrap_err().code,
        ErrorCode::Forbidden
    );
}

#[test]
fn state_bot_section_carries_progress() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let s = session(Role::Agent, Caps::agent_default());
    let v = run(&host, &s, "state", json!({"sections": ["bot"]})).unwrap();
    assert_eq!(v["bot"]["progress"]["phase"], "idle");
    assert!(v["bot"]["drop_filter"].is_null());
    assert!(v["untrusted_paths"].as_array().unwrap().iter().any(|p| p == "/bot/progress/failure"));
}

#[test]
fn quest_chains_run_from_the_library_only_once_approved() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let s = session(Role::Agent, Caps::agent_default());
    let lib = std::env::temp_dir().join(format!("bqc-{}-chainlib", std::process::id()));
    let _ = std::fs::remove_dir_all(&lib);
    let mine = lib.join(crate::script_library::MY_SCRIPTS_DIR);
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(
        lib.join("index.json"),
        r#"{"version":1,"generated":"","sources":[],"entries":[]}"#,
    )
    .unwrap();
    let mut chain = crate::script_library::chain::QuestChain::new("Two quests");
    let mut line = crate::script_library::chain::ChainStep::new(1, "farm");
    line.monsters = vec!["Skeleton".into()];
    chain.steps.push(line);
    let raw = chain.to_json();
    std::fs::write(mine.join("Two quests.bqchain"), &raw).unwrap();
    let state_path = lib.join("scripts-state.json");
    let host = Arc::new(ControlHost::new(host.registry.clone(), lib.clone(), state_path.clone()));
    bot.set_scripts_state_path(Some(state_path.clone()));

    let found = run(&host, &s, "scripts.search", json!({"format": "chain"})).unwrap();
    assert_eq!(found["total"], 1, "{found}");
    let id = found["entries"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(found["entries"][0]["runnable"], true);
    let preview = run(&host, &s, "scripts.preview", json!({"id": id})).unwrap();
    assert_eq!(preview["runnable"], true);
    assert!(preview["steps"].as_array().unwrap().len() > 3);
    // Not approved yet.
    let err = run(&host, &s, "scripts.run", json!({"id": id})).unwrap_err();
    assert_eq!(err.code, ErrorCode::NeedsApproval);
    let mut st = crate::script_library::state::ScriptsState::new_empty();
    st.approve(&crate::script_library::ScriptFormat::Chain.approval_key(&crate::script_library::sha256_hex(raw.as_bytes())));
    st.save(&state_path).unwrap();
    let v = run(&host, &s, "scripts.run", json!({"id": id})).unwrap();
    assert_eq!(v["loaded"], "Two quests");
    assert_eq!(v["started"], true, "{v}");
    bot.stop_bot();
    let _ = std::fs::remove_dir_all(&lib);
}

/// Runs one command on a worker thread and clears its run flag (what stop, cancel and a
/// timeout do) after `stop_after`. Returns how long the command took from then.
fn run_then_stop(host: &Arc<ControlHost>, s: &Session, op: &'static str, params: Value, stop_after: Duration) -> Duration {
    let flag = Arc::new(AtomicBool::new(true));
    let worker = {
        let (host, s, flag) = (host.clone(), s.clone(), flag.clone());
        std::thread::spawn(move || {
            let call = Call {
                spec: catalogue::find(op).expect("known op"),
                params: &params,
                tab: Some(1),
                run: &flag,
                timeout: Duration::from_secs(60),
            };
            let _ = exec::run_command(&host, &s, &call);
        })
    };
    std::thread::sleep(stop_after);
    flag.store(false, Ordering::Release);
    let t0 = Instant::now();
    worker.join().unwrap();
    t0.elapsed()
}

#[test]
fn live_quest_load_checks_the_game_even_when_the_send_succeeds() {
    for (loaded, expected, missing) in [("true", vec![8274], vec![]), ("false", vec![], vec![8274])]
    {
        let fake = Arc::new(FakeHost {
            answers: vec![("loadQuest", "true"), ("isQuestLoaded", loaded)],
            ..FakeHost::default()
        });
        let bot = logged_in_bot(fake.clone());
        let host = host_with(&bot);
        let agent = session(Role::Agent, Caps::agent_default());
        let start = Instant::now();
        let answer = run(&host, &agent, "quest.load", json!({"ids":[8274]})).unwrap();
        assert_eq!(
            answer,
            json!({"ids":[8274],"loaded":expected,"missing":missing})
        );
        assert!(fake.saw("loadQuest") && start.elapsed() < Duration::from_secs(1));
    }
    assert!(catalogue::find("quest.load").unwrap().default_timeout_ms > 58_000);
}

#[test]
fn quest_accept_waits_for_the_servers_answer() {
    // The game takes the request at once; the server's answer is what comes late.
    let bot = logged_in_bot(Arc::new(FakeHost { answers: vec![("isQuestInProgress", "true")], ..FakeHost::default() }));
    let host = host_with(&bot);
    let agent = session(Role::Agent, Caps::agent_default());
    let server = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        bot.state.quests.write().insert(
            7,
            crate::state::QuestInfo { id: 7, name: "Test".into(), accepted: true, reqs: Vec::new() },
        );
    });
    let answer = run(&host, &agent, "quest.accept", json!({"id": 7})).unwrap();
    server.join().unwrap();
    assert_eq!(answer, json!({"id": 7, "accepted": true}));
}

#[test]
fn quest_batch_spaces_sends_and_checks_each_id() {
    #[derive(Default)]
    struct QuestHost(Mutex<Vec<(i32, Instant)>>);
    impl FlashHost for QuestHost {
        fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
            let [FlashArg::Number(n)] = args else {
                return Ok(String::new());
            };
            let id = *n as i32;
            match name {
                "loadQuest" => {
                    self.0.lock().push((id, Instant::now()));
                    Ok("true".into())
                }
                "isQuestLoaded" => Ok((id == 8275).to_string()),
                _ => Ok(String::new()),
            }
        }
    }
    let fake = Arc::new(QuestHost::default());
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    bot.set_host(fake.clone());
    let gap = Duration::from_millis(125);
    bot.quest_coordinator.test_load_gap.set(gap).unwrap();
    let host = host_with(&bot);
    let agent = session(Role::Agent, Caps::agent_default());
    let answer = run(&host, &agent, "quest.load", json!({"ids":[8274,8275]})).unwrap();
    let calls = fake.0.lock();
    assert_eq!(calls.len(), 2);
    assert_eq!((calls[0].0, calls[1].0), (8274, 8275));
    assert!(calls[1].1.duration_since(calls[0].1) >= gap - Duration::from_millis(5));
    assert!(calls[1].1.elapsed() < gap);
    assert_eq!(
        answer,
        json!({"ids":[8274,8275],"loaded":[8275],"missing":[8274]})
    );
    drop(calls);

    // Skua registers quests through a series of separate one-ID calls.
    let script = session(Role::Script, Caps::agent_default());
    for id in [8276, 8277] {
        run(&host, &script, "quest.load", json!({"ids":[id]})).unwrap();
    }
    let calls = fake.0.lock();
    assert_eq!(calls.len(), 4);
    assert!(calls[3].1.duration_since(calls[2].1) >= gap - Duration::from_millis(5));
}

#[test]
fn live_quest_load_stops_in_the_first_gap() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let agent = session(Role::Agent, Caps::agent_default());
    let took = run_then_stop(
        &host,
        &agent,
        "quest.load",
        json!({"ids":[8274,8275,8276]}),
        Duration::from_millis(150),
    );
    assert!(took < Duration::from_millis(400));
    assert_eq!(
        fake.calls
            .lock()
            .iter()
            .filter(|(n, ..)| n == "loadQuest")
            .count(),
        1
    );
}

/// Audit finding 6: stop, cancel and timeout end `bank.deposit`, `quest.load` and
/// `drops.reject`, not just their answers.
#[test]
fn long_commands_end_when_stopped() {
    let names: Vec<String> = (0..20).map(|i| format!("Junk {i}")).collect();
    let inventory = Value::Array(
        names.iter().map(|n| json!({"sName": n, "bCoins": 1, "bEquip": 0, "sType": "Item"})).collect(),
    );
    let inventory: &'static str = Box::leak(inventory.to_string().into_boxed_str());
    let fake = Arc::new(FakeHost {
        hang: vec!["transferToBank", "loadQuest", "rejectDrop"],
        hang_for: Duration::from_millis(150),
        answers: vec![("getGameObject", inventory)],
        ..FakeHost::default()
    });
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    host.set_risky_for_agents(true);
    let agent = session(Role::Agent, Caps::agent_default());

    let took = run_then_stop(&host, &agent, "bank.deposit", json!({"items": names}), Duration::from_millis(400));
    let banked = fake.calls.lock().iter().filter(|(n, ..)| n == "transferToBank").count();
    assert!(took < Duration::from_millis(400) && banked < 6, "bank.deposit ran on: {banked} transfers, {took:?} after stop");

    let ids: Vec<i32> = (1..=30).collect();
    let took = run_then_stop(&host, &agent, "quest.load", json!({"ids": ids}), Duration::from_millis(400));
    let loaded = fake.calls.lock().iter().filter(|(n, ..)| n == "loadQuest").count();
    assert!(took < Duration::from_millis(400) && loaded < 6, "quest.load ran on: {loaded} loads, {took:?} after stop");

    let items: serde_json::Map<String, Value> = (1..=20)
        .map(|i| (i.to_string(), json!({"ItemID": i, "sName": "Junk", "iQty": 1})))
        .collect();
    let packet = json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "dropItem", "items": items}}}).to_string();
    bot.capture.process(packet.as_bytes(), false);
    assert_eq!(bot.state.drop_list().len(), 20);
    let took = run_then_stop(&host, &agent, "drops.reject", json!({"name": "Junk"}), Duration::from_millis(400));
    let rejected = fake.calls.lock().iter().filter(|(n, ..)| n == "rejectDrop").count();
    assert!(took < Duration::from_millis(400) && rejected < 6, "drops.reject ran on: {rejected} rejects, {took:?} after stop");
}

/// Audit finding 9: `plugins.load` needs the owner's approval of that exact file, and turning
/// the risky switch off unloads what it loaded and stops a script that needed it.
#[test]
fn turning_risky_off_revokes_what_it_allowed() {
    revokes_what_it_allowed(|host| host.set_risky_for_agents(false));
}

#[test]
fn turning_ai_control_off_revokes_what_it_allowed() {
    revokes_what_it_allowed(|host| host.set_agents_on(false));
}

fn revokes_what_it_allowed(turn_off: impl Fn(&ControlHost)) {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let dir = scratch_dir();
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, &bot);
    let state_path = dir.join("scripts-state.json");
    let host = Arc::new(ControlHost::new(registry, dir.join("library"), state_path.clone()));
    bot.set_scripts_state_path(Some(state_path.clone()));
    let agent = session(Role::Agent, Caps::agent_default());
    host.set_risky_for_agents(true);

    let plugin = dir.join("bqtestplugin.lua");
    std::fs::write(&plugin, "-- a plugin that does nothing\n").unwrap();
    let err = run(&host, &agent, "plugins.load", json!({"path": plugin.to_string_lossy()})).unwrap_err();
    assert_eq!(err.code, ErrorCode::NeedsApproval, "{err}");
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.approve(&crate::script_library::ScriptFormat::Lua.approval_key(&crate::script_library::sha256_hex(&std::fs::read(&plugin).unwrap())));
    state.save(&state_path).unwrap();
    let id = run(&host, &agent, "plugins.load", json!({"path": plugin.to_string_lossy()})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let loaded = |id: &str| bot.plugins.list_entries().iter().any(|e| e.id == id && e.loaded);
    assert!(loaded(&id));

    // A script that buys (needs `trade`, which only the switch gives an agent), then waits.
    let gbot = dir.join("buyer.gbot");
    std::fs::write(
        &gbot,
        r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{"$values":[
            {"$type":"Grimoire.Botting.Commands.Item.CmdBuy, Grimoire","ShopId":5,"ItemName":"Sword","Qty":1},
            {"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":60000}]}}"#,
    )
    .unwrap();
    // The owner approved it and let it trade (it buys).
    let raw = std::fs::read_to_string(&gbot).unwrap();
    state.grant_trade(&crate::script_library::risk::analyze_gbot_from(&raw, &gbot).approval_key);
    state.save(&state_path).unwrap();
    run(&host, &agent, "bot.load", json!({"path": gbot.to_string_lossy()})).unwrap();
    run(&host, &agent, "bot.start", Value::Null).unwrap();
    assert!(bot.runner.is_running());

    turn_off(&host);
    let end = Instant::now() + Duration::from_secs(2);
    while (bot.runner.is_running() || loaded(&id)) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!loaded(&id), "the plugin stayed loaded");
    assert!(!bot.runner.is_running(), "the buying script kept running");
}

/// Audit finding 11: the chat filter reads every message in a packet, not just the first.
#[test]
fn chat_hidden_after_another_message_is_refused() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    host.set_risky_for_agents(true);
    let agent = session(Role::Agent, Caps::agent_default());
    for packet in [
        "%xt%zm%getDrop%1%1%\u{0}%xt%zm%message%hi%zone%",
        "%xt%zm%getDrop%1%1%\n%xt%zm%whisper%1%hi%friend%",
        "%xt%zm%getDrop%1%1%\r\n %xt%zm%chatm%1%hi%",
    ] {
        let err = run(&host, &agent, "packet.send", json!({"packet": packet})).unwrap_err();
        assert_eq!(err.code, ErrorCode::Forbidden, "{packet:?}: {err}");
    }
    let err = run(&host, &agent, "packet.send", json!({"packet": "%xt%zm%getDrop%1%1%\u{7}"})).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest, "control characters: {err}");
}

/// PLAUSIBLE item: names a client gives (map, cell, pad, monster, item, drop) are checked
/// against a strict character set before anything reaches the game.
#[test]
fn game_bound_names_are_checked_before_the_game_sees_them() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    host.set_risky_for_agents(true);
    let agent = session(Role::Agent, Caps::agent_default());
    let injected = "Enter%\u{0}%xt%zm%buyItem%1%5%";
    for (op, params) in [
        ("session.relogin", json!({"server": injected})),
        ("map.join", json!({"map": "battleon%xt"})),
        ("map.join", json!({"map": "battleon", "cell": injected})),
        ("map.jump", json!({"cell": "Enter", "pad": injected})),
        ("combat.kill", json!({"monster": injected})),
        ("combat.kill", json!({"monster": "Frogzard", "item": "Tongue<b>"})),
        ("drops.pickup", json!({"name": "Junk%"})),
        ("bank.deposit", json!({"items": ["ok", "bad\nname"]})),
        ("shop.buy", json!({"item": "Sword%1"})),
    ] {
        let err = run(&host, &agent, op, params.clone()).unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest, "{op} {params}: {err}");
    }
    let helper = session(Role::Script, Caps::helper_default());
    let err = run(&host, &helper, "flash.call", json!({"fn": "attackMonster", "args": [injected]})).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest, "flash.call text: {err}");
    assert!(
        !fake.calls.lock().iter().any(|(_, a, ..)| a.contains('%') || a.contains("buyItem")),
        "{:?}",
        fake.calls.lock()
    );
    // Real names still pass.
    for (op, params) in [
        ("map.jump", json!({"cell": "r2", "pad": "Left"})),
        ("drops.pickup", json!({"name": "Void Highlord's Helm (Rare)"})),
    ] {
        let res = run(&host, &agent, op, params.clone());
        assert!(res.as_ref().map_or_else(|e| e.code != ErrorCode::BadRequest, |_| true), "{op} {params}: {res:?}");
    }
}

#[test]
fn inventory_favorites_are_explicit_fresh_and_independent_of_raw() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let s = session(Role::Script, Caps::helper_default());
    for id in [8, 7, 9] {
        bot.state.inventory.write().push(crate::state::parse_simple_item(
            &json!({"ItemID": id, "sName": "Potion", "favorite": false}),
        ).unwrap());
    }
    let read = |raw: bool| {
        let v = run(&host, &s, "state", json!({"sections":["inventory"], "raw":raw})).unwrap();
        v["inventory"].as_array().unwrap().iter().map(|row| {
            assert_eq!(row.get("raw").is_some(), raw);
            row.get("favorite").expect("even unknown flags must be present").clone()
        }).collect::<Vec<_>>()
    };
    assert_eq!(read(false), vec![Value::Null; 3]);
    bot.on_flash_call("inventoryFavorites", &[r#"{"7":false,"8":true}"#.into()]);
    for raw in [false, true] {
        assert_eq!(read(raw), [json!(true), json!(false), Value::Null]);
    }
    bot.on_flash_call("inventoryFavorites", &[r#"{"7":true}"#.into()]);
    assert_eq!(read(false), [Value::Null, json!(true), Value::Null]);
    for unknown in ["null", "bad json", r#"{"7":"false"}"#] {
        bot.on_flash_call("inventoryFavorites", &[r#"{"7":false}"#.into()]);
        bot.on_flash_call("inventoryFavorites", &[unknown.into()]);
        assert_eq!(read(false), vec![Value::Null; 3]);
    }
    bot.on_flash_call("inventoryFavorites", &[r#"{"7":false}"#.into()]);
    bot.state.update_player(PlayerSnapshot::default());
    assert_eq!(read(false), vec![Value::Null; 3]);
    assert!(fake.calls.lock().is_empty());
}

#[test]
fn shop_sell_requires_trade_and_only_omission_means_whole_stack() {
    let fake = Arc::new(FakeHost {
        answers: vec![("hasItem", "true")],
        ..Default::default()
    });
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let plain = session(Role::Script, Caps::helper_default());
    let trade = session(Role::Script, Caps::helper_default().with(Cap::Trade));
    let spec = catalogue::find("shop.sell").unwrap();
    assert!(spec.params.iter().any(|p| p.name == "qty" && !p.required && p.ty == "int"));
    for name in ["sellItem", "sellItemQty"] {
        assert_eq!(super::flash_allow::required_cap(name), Some(Cap::Trade));
        assert_eq!(super::flash_allow::plugin_refusal(name, &[]), None);
        let err = run(&host, &plain, "flash.call", json!({"fn":name,"args":["Gem",2]})).unwrap_err();
        assert_eq!(err.code, ErrorCode::Forbidden);
    }
    let sell = |qty: Value| json!({"item":"Gem", "qty":qty});
    assert_eq!(run(&host, &plain, "shop.sell", sell(json!(2))).unwrap_err().code, ErrorCode::Forbidden);
    for qty in [Value::Null, json!(false), json!("2"), json!(0), json!(-1), json!(1.5), json!(2147483648_u64)] {
        assert_eq!(run(&host, &trade, "shop.sell", sell(qty)).unwrap_err().code, ErrorCode::BadRequest);
    }
    assert!(fake.calls.lock().is_empty());
    run(&host, &trade, "shop.sell", json!({"item":"Gem"})).unwrap();
    assert!(fake.saw("sellItem"));
    assert!(!fake.saw("sellItemQty"));
}

#[test]
fn shop_sell_never_retries_a_refused_quantity_as_a_stack() {
    for (reply, code) in [
        ("not found", ErrorCode::NotFound), ("not enough", ErrorCode::Refused),
        ("ambiguous name", ErrorCode::Refused), ("busy", ErrorCode::Busy),
        ("unsupported", ErrorCode::Unsupported), ("", ErrorCode::Unsupported),
        ("true", ErrorCode::Unsupported),
    ] {
        let fake = Arc::new(FakeHost {
            answers: vec![("hasItem", "true"), ("sellItemQty", reply)],
            ..Default::default()
        });
        let bot = logged_in_bot(fake.clone());
        let host = host_with(&bot);
        let s = session(Role::Script, Caps::helper_default().with(Cap::Trade));
        let err = run(&host, &s, "shop.sell", json!({"item":"Gem","qty":2})).unwrap_err();
        assert_eq!(err.code, code, "{err}");
        assert_eq!(fake.calls_on(std::thread::current().id()), ["sellItemQty"]);
    }
}

#[test]
fn shop_sell_does_not_accept_a_previous_receipt_or_guess_success() {
    let fake = Arc::new(FakeHost {
        answers: vec![("sellItemQty", "sent:77")],
        ..Default::default()
    });
    let bot = logged_in_bot(fake.clone());
    bot.capture.process(br#"{"b":{"o":{"cmd":"sellItem","CharItemID":77,"iQty":2}}}"#, false);
    let host = host_with(&bot);
    let s = session(Role::Script, Caps::helper_default().with(Cap::Trade));
    let err = run(&host, &s, "shop.sell", json!({"item":"Gem","qty":2})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Timeout);
    assert!(err.message.contains("unconfirmed"));
    assert_eq!(fake.calls_on(std::thread::current().id()), ["sellItemQty"]);
}

#[test]
fn shop_sell_sends_one_exact_quantity_and_applies_the_receipt_by_char_item_id() {
    struct SaleHost(Arc<crate::capture::CaptureProxy>);
    impl FlashHost for SaleHost {
        fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
            assert_eq!(name, "sellItemQty");
            assert!(matches!(args, [FlashArg::String(item), FlashArg::Number(2.0)] if item == "Gem"));
            self.0.process(br#"{"b":{"o":{"cmd":"sellItem","CharItemID":77,"iQty":2}}}"#, false);
            Ok("sent:77".into())
        }
    }
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    bot.set_host(Arc::new(SaleHost(bot.capture.clone())));
    bot.capture.process(br#"{"b":{"o":{"cmd":"loadInventoryBig","items":[
        {"sName":"Other","ItemID":77,"CharItemID":5,"iQty":8},
        {"sName":"Gem","ItemID":5,"CharItemID":77,"iQty":4}]}}}"#, false);
    let host = host_with(&bot);
    let s = session(Role::Script, Caps::helper_default().with(Cap::Trade));
    for left in [2, 0] {
        let v = run(&host, &s, "shop.sell", json!({"item":"Gem","qty":2})).unwrap();
        assert_eq!(v, json!({"item":"Gem","qty":2,"qty_after":left}));
    }
    assert_eq!(bot.state.inventory.read().len(), 1);
    assert_eq!(bot.state.item_qty(0, "Other", false), 8);
}

/// skua-runner gap: `shop.buy` can name the exact listing (`item_id`, `shop_item_id`), still
/// behind `trade` and the blocked-shop guard, and only with plain whole numbers.
#[test]
fn shop_buy_can_name_the_exact_listing() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let s = session(Role::Script, Caps::helper_default().with(Cap::Shop).with(Cap::Trade));
    let args_of = |name: &str| -> Vec<String> {
        fake.calls.lock().iter().filter(|(n, ..)| n == name).map(|(_, a, ..)| a.clone()).collect()
    };
    let by_id = |qty: i32, item: i32, listing: i32| {
        format!("{:?}", [FlashArg::from(qty), FlashArg::from(item), FlashArg::from(listing)])
    };

    run(&host, &s, "shop.buy", json!({"item": "Sword", "item_id": 1234, "shop_item_id": 5678, "qty": 2})).unwrap();
    assert_eq!(args_of("buyItemQtyById"), vec![by_id(2, 1234, 5678)]);
    assert!(args_of("buyItemQty").is_empty(), "bought by name too");

    // `item_id` alone picks any listing of that item.
    fake.calls.lock().clear();
    run(&host, &s, "shop.buy", json!({"item": "Sword", "item_id": 1234})).unwrap();
    assert_eq!(args_of("buyItemQtyById"), vec![by_id(1, 1234, 0)]);

    // The name is optional when the exact ID is supplied.
    fake.calls.lock().clear();
    run(&host, &s, "shop.buy", json!({"item_id": 1234})).unwrap();
    assert_eq!(args_of("buyItemQtyById"), vec![by_id(1, 1234, 0)]);
    fake.calls.lock().clear();
    run(&host, &s, "shop.buy", json!({"item_id": 1234, "shop_item_id": 5678})).unwrap();
    assert_eq!(args_of("buyItemQtyById"), vec![by_id(1, 1234, 5678)]);
    let err = run(&host, &s, "shop.buy", json!({})).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert!(err.message.contains("item or item_id is required"));

    // Without `trade`, nothing is bought.
    fake.calls.lock().clear();
    let plain = session(Role::Script, Caps::helper_default());
    let err = run(&host, &plain, "shop.buy", json!({"item": "Sword", "item_id": 1, "shop_item_id": 2})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Forbidden);

    // Only plain whole numbers from 1 up.
    for bad in [json!("5678"), json!(0), json!(-1), json!(5678.5), json!(4_294_967_296_u64), json!("0x162E"), json!(true)] {
        for field in ["item_id", "shop_item_id"] {
            let mut params = json!({"item": "Sword", "item_id": 1234, "shop_item_id": 5678});
            params[field] = bad.clone();
            let err = run(&host, &s, "shop.buy", params).unwrap_err();
            assert_eq!(err.code, ErrorCode::BadRequest, "{field} = {bad}: {err}");
        }
    }
    // A listing needs its item.
    let err = run(&host, &s, "shop.buy", json!({"item": "Sword", "shop_item_id": 5678})).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest, "{err}");

    // The blocked shop stays blocked when the listing is named.
    let err = run(&host, &s, "shop.buy", json!({"item": "Sword", "shop_id": 399, "item_id": 1, "shop_item_id": 2}))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Blocked);
    assert!(args_of("buyItemQtyById").is_empty(), "a refused buy reached the game: {:?}", fake.calls.lock());
    assert!(args_of("loadShop").is_empty());
}

/// skua-runner gap: `quest.complete` can send the game's special turn-in flag.
#[test]
fn quest_complete_can_send_the_special_flag() {
    let fake = Arc::new(FakeHost {
        answers: vec![("canCompleteQuest", "true")],
        ..FakeHost::default()
    });
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let s = session(Role::Script, Caps::helper_default());
    let completes = || -> Vec<String> {
        fake.calls.lock().iter().filter(|(n, ..)| n == "completeQuest").map(|(_, a, ..)| a.clone()).collect()
    };

    let out = run(&host, &s, "quest.complete", json!({"id": 77, "item_id": 5, "qty": 2, "special": true})).unwrap();
    assert_eq!(out["special"], true);
    assert_eq!(
        completes(),
        vec![format!("{:?}", [FlashArg::from(77), FlashArg::from(5), FlashArg::from(2), FlashArg::from(true)])]
    );

    // Without the flag the turn-in is the engine's own, with three arguments as before.
    fake.calls.lock().clear();
    let out = run(&host, &s, "quest.complete", json!({"id": 77, "item_id": 5})).unwrap();
    assert_eq!(out["special"], false);
    assert_eq!(completes(), vec![format!("{:?}", [FlashArg::from(77), FlashArg::from(5), FlashArg::from(1)])]);

    // A quest the game says cannot be completed is not sent.
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    run(&host, &s, "quest.complete", json!({"id": 77, "special": true})).unwrap();
    assert!(!fake.saw("completeQuest"));

    assert_eq!(
        run(&host, &s, "quest.complete", json!({"id": 77, "special": "yes"})).unwrap_err().code,
        ErrorCode::BadRequest
    );
}

/// skua-runner gap: each monster in `state` carries its file (`strMonFileName`).
#[test]
fn state_monsters_carry_the_monster_file() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let packet = json!({"t": "xt", "b": {"r": -1, "o": {
        "cmd": "moveToArea", "areaId": 7, "areaName": "battleontown-1", "strMapName": "battleontown",
        "mondef": [
            {"MonID": 12, "strMonName": "Frogzard", "sRace": "Beast", "iLvl": 3, "strMonFileName": "Frogzard.swf"},
            {"MonID": 13, "strMonName": "Old", "sRace": "Beast", "iLvl": 1}
        ],
        "monmap": [{"MonMapID": 1, "strFrame": "Enter"}, {"MonMapID": 2, "strFrame": "Enter"}],
        "monBranch": [
            {"MonMapID": 1, "MonID": 12, "intHP": 500, "intHPMax": 500, "intState": 1},
            {"MonMapID": 2, "MonID": 13, "intHP": 10, "intHPMax": 10, "intState": 1}
        ]
    }}})
    .to_string();
    bot.capture.process(packet.as_bytes(), false);
    let s = session(Role::Script, Caps::helper_default());
    let out = run(&host, &s, "state", json!({"sections": ["monsters"]})).unwrap();
    assert_eq!(out["monsters"][0]["file"], "Frogzard.swf", "{out}");
    assert_eq!(out["monsters"][1]["file"], "", "{out}");
    let untrusted: Vec<&str> = out["untrusted_paths"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(untrusted.contains(&"/monsters/*/file"), "{untrusted:?}");
}

/// A screenshot scaled down to fit one answer says so; one at full size says that too.
#[test]
fn a_scaled_screenshot_says_so() {
    use super::shot::Shot;
    let full = exec::screenshot_json(Shot { png: vec![1, 2, 3], width: 958, height: 550, scaled_from: None });
    assert_eq!((full["scaled"].clone(), full["width"].clone(), full["bytes"].clone()), (json!(false), json!(958), json!(3)));
    assert!(full.get("note").is_none() && full.get("window_width").is_none());
    let small = exec::screenshot_json(Shot { png: vec![1], width: 1600, height: 900, scaled_from: Some((5120, 2880)) });
    assert_eq!(small["scaled"], true);
    assert_eq!((small["window_width"].clone(), small["window_height"].clone()), (json!(5120), json!(2880)));
    assert!(small["note"].as_str().unwrap().contains("5120x2880 to 1600x900"), "{small}");
}

/// Team-lead decision 20261220: an agent's default is the tab shown; a helper's is only its
/// pinned launch tab, even after that tab is gone.
#[test]
fn a_helper_never_defaults_to_the_tab_shown() {
    let registry = TabRegistry::default();
    let shown = Bot::new();
    registry.register(1, &shown);
    registry.set_active(1);
    assert_eq!(registry.resolve(None, None).unwrap().0, 1, "agent: the tab shown");
    let err = registry.resolve(None, Some(2)).map(|(t, _)| t).unwrap_err();
    assert_eq!(err.code, ErrorCode::NoTab, "helper pinned to a closed tab 2 fell back");
}

/// The approval gate (20261220): `bot.start` on a file the owner never approved answers
/// `needs_approval` with the gate's own words and the file, never a silent `running: false`;
/// once approved it runs.
#[test]
fn an_unapproved_file_gets_the_gate_refusal_with_its_reason() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let dir = scratch_dir();
    let state_path = bot.scripts_state_path();
    let agent = session(Role::Agent, Caps::agent_default());
    let gbot = dir.join("waiter.gbot");
    std::fs::write(
        &gbot,
        r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{"$values":[
            {"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":60000}]}}"#,
    )
    .unwrap();
    run(&host, &agent, "bot.load", json!({"path": gbot.to_string_lossy()})).unwrap();
    let err = run(&host, &agent, "bot.start", Value::Null).unwrap_err();
    assert_eq!(err.code, ErrorCode::NeedsApproval, "{err:?}");
    assert!(err.message.contains("not approved"), "{}", err.message);
    assert!(err.message.contains(&gbot.display().to_string()), "names the file: {}", err.message);
    assert!(!bot.runner.is_running());

    let raw = std::fs::read_to_string(&gbot).unwrap();
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.approve(&crate::script_library::risk::analyze_gbot_from(&raw, &gbot).approval_key);
    state.save(&state_path).unwrap();
    let v = run(&host, &agent, "bot.start", Value::Null).unwrap();
    assert_eq!(v["running"], true, "{v}");
    bot.stop_bot();
}

/// `scripts.preview` shows what the owner approves (the gate's key), whether the script may
/// trade, its trade steps and the step types that do not run; a bank move needs `bank`.
#[test]
fn preview_shows_the_approval_key_and_trades_and_bank_needs_its_capability() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let dir = scratch_dir();
    let lib = dir.join("library");
    std::fs::create_dir_all(lib.join(crate::script_library::MY_SCRIPTS_DIR)).unwrap();
    std::fs::write(lib.join("index.json"), r#"{"version":1,"generated":"","sources":[],"entries":[]}"#).unwrap();
    let mut chain = crate::script_library::chain::QuestChain::new("Prev");
    let mut line = crate::script_library::chain::ChainStep::new(1, "farm");
    line.monsters = vec!["Skeleton".into()];
    chain.steps.push(line);
    let raw = chain.to_json();
    std::fs::write(lib.join(crate::script_library::MY_SCRIPTS_DIR).join("Prev.bqchain"), &raw).unwrap();
    let state_path = bot.scripts_state_path();
    let host = Arc::new(ControlHost::new(host.registry.clone(), lib, state_path.clone()));
    // An agent: helpers may not read the library or load runs (branch review 2).
    let s = session(Role::Agent, Caps::agent_default());
    let id = run(&host, &s, "scripts.search", json!({"format": "chain"})).unwrap()["entries"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let preview = run(&host, &s, "scripts.preview", json!({"id": id})).unwrap();
    let key = preview["approval_key"].as_str().expect("approval_key").to_string();
    assert_eq!(key.len(), 64, "{preview}");
    assert_eq!(preview["may_trade"], false);
    assert_eq!(preview["approved"], false);
    assert!(preview["trades"].is_array() && preview["unsupported"].is_object(), "{preview}");
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.grant_trade(&key);
    state.save(&state_path).unwrap();
    let preview = run(&host, &s, "scripts.preview", json!({"id": id})).unwrap();
    assert_eq!((preview["approved"].clone(), preview["may_trade"].clone()), (json!(true), json!(true)));

    // A .gbot that banks its items when it stops needs `bank`, which an agent lacks while the risky switch is off.
    let gbot = dir.join("banker.gbot");
    std::fs::write(
        &gbot,
        r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","BankOnStop":true,
            "Items":{"$values":["Bone Dust"]},
            "Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":10}]}}"#,
    )
    .unwrap();
    let err = run(&host, &s, "bot.load", json!({"path": gbot.to_string_lossy()})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Forbidden, "{err:?}");
    assert!(err.message.contains("`bank`"), "{}", err.message);
}

/// A question's log line is one line, is written only for a question that opened, and draws on
/// the same allowance as the script's notes.
#[test]
fn a_question_logs_one_line_only_when_it_opens_and_counts_against_the_log_limit() {
    use super::prompt::{self, Button};
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let helper = session(Role::Script, Caps::helper_default());
    let budget = std::sync::Arc::new(parking_lot::Mutex::new(super::server::NoteBudget::new()));
    host.share_note_budget(helper.id, &budget);
    let logged = |bot: &crate::Bot| {
        bot.logs.script_lines().into_iter().filter(|l| l.contains("[Script message]")).collect::<Vec<_>>()
    };
    let ask = |text: &str| {
        let panel = {
            let bot = bot.clone();
            std::thread::spawn(move || {
                for _ in 0..400 {
                    if let Some(q) = prompt::pending(&bot) {
                        assert!(prompt::answer(&bot, q.id, Button::Ok));
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                panic!("no question appeared");
            })
        };
        run(&host, &helper, "ui.message_box", json!({"text": text, "timeout_ms": 5000})).unwrap();
        panel.join().unwrap();
    };
    ask("first\nsecond");
    let lines = logged(&bot);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("first second"), "{lines:?}");
    while budget.lock().take().is_some() {}
    ask("over the limit");
    assert_eq!(logged(&bot).len(), 1, "a spent allowance writes no line");
}

/// `ui.message_box` (20261220): a helper asks, the panel answers; agents never can; the text is
/// cleaned and logged with addresses hidden; bad buttons are refused.
#[test]
fn a_helper_can_ask_the_owner_and_nobody_else_can() {
    use super::prompt::{self, Button, Buttons, Kind};
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let helper = session(Role::Script, Caps::helper_default());
    let panel = {
        let bot = bot.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                if let Some(q) = prompt::pending(&bot) {
                    assert_eq!(q.kind, Kind::Buttons(Buttons::YesNoCancel));
                    assert_eq!(q.text, "Mail a@b.co?[2J\nok", "the escape character is gone, the rest is plain text");
                    assert!(prompt::answer(&bot, q.id, Button::No));
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("no question appeared");
        })
    };
    let v = run(
        &host,
        &helper,
        "ui.message_box",
        json!({"text": "Mail a@b.co?\u{1b}[2J\nok", "buttons": "yes_no_cancel", "timeout_ms": 5000}),
    )
    .unwrap();
    panel.join().unwrap();
    assert_eq!(v, json!({"button": "no", "timed_out": false}));
    let logged = bot.logs.script_lines().join("\n");
    assert!(logged.contains("[Script message]") && !logged.contains("a@b.co"), "{logged}");

    let agent = session(Role::Agent, Caps::agent_default());
    assert_eq!(
        run(&host, &agent, "ui.message_box", json!({"text": "hi"})).unwrap_err().code,
        ErrorCode::Forbidden
    );
    host.set_risky_for_agents(true);
    assert_eq!(
        run(&host, &agent, "ui.message_box", json!({"text": "hi"})).unwrap_err().code,
        ErrorCode::Forbidden,
        "the risky switch does not give agents the script capability"
    );
    for params in [json!({"text": "hi", "buttons": "abort_retry"}), json!({"text": "\u{7}\u{200B}"}), json!({"buttons": "ok"})] {
        assert_eq!(run(&host, &helper, "ui.message_box", params.clone()).unwrap_err().code, ErrorCode::BadRequest, "{params}");
    }
    assert!(prompt::pending(&bot).is_none());
}

/// A helper's custom button names (20261221): cleaned, at most four, and the answer names the one
/// clicked. The panel's own fixed sets and the custom names are never mixed.
#[test]
fn a_helper_can_name_its_own_buttons() {
    use super::prompt::{self, Kind};
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let helper = session(Role::Script, Caps::helper_default());
    let panel = {
        let bot = bot.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                if let Some(q) = prompt::pending(&bot) {
                    let names = ["Farm it".to_string(), "Skip".to_string(), "x".repeat(29) + "..."];
                    assert_eq!(q.kind, Kind::Labels(names.to_vec()), "cleaned and capped");
                    assert!(prompt::answer_label(&bot, q.id, 2));
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("no question appeared");
        })
    };
    let v = run(
        &host,
        &helper,
        "ui.message_box",
        json!({"text": "Next?", "labels": ["  Farm\nit\u{1b}", "Skip", "x".repeat(60)], "timeout_ms": 5000}),
    )
    .unwrap();
    panel.join().unwrap();
    assert_eq!(v, json!({"button": "x".repeat(29) + "...", "index": 2, "timed_out": false}));

    for params in [
        json!({"text": "hi", "labels": []}),
        json!({"text": "hi", "labels": ["1", "2", "3", "4", "5"]}),
        json!({"text": "hi", "labels": ["\u{7}"]}),
        json!({"text": "hi", "labels": "Yes"}),
        json!({"text": "hi", "labels": [1]}),
        json!({"text": "hi", "labels": ["A"], "buttons": "ok"}),
    ] {
        assert_eq!(run(&host, &helper, "ui.message_box", params.clone()).unwrap_err().code, ErrorCode::BadRequest, "{params}");
    }
    assert!(prompt::pending(&bot).is_none());
}

/// `ui.input` (20261221): a helper asks for one line of text; agents never can; a number is digits
/// only; Cancel answers null.
#[test]
fn a_helper_can_ask_the_owner_for_text_and_nobody_else_can() {
    use super::prompt::{self, Button, Kind};
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let helper = session(Role::Script, Caps::helper_default());
    let ask = |bot: Arc<Bot>, params: Value, reply: fn(&Bot, u64) -> bool| {
        let panel = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                if let Some(q) = prompt::pending(&bot) {
                    assert!(matches!(q.kind, Kind::Input(_)), "{:?}", q.kind);
                    assert!(reply(&bot, q.id));
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("no question appeared");
        });
        let v = run(&host, &helper, "ui.input", params).unwrap();
        panel.join().unwrap();
        v
    };
    let v = ask(
        bot.clone(),
        json!({"text": "How many keys?", "numeric": true, "default": "10", "timeout_ms": 5000}),
        |bot, id| !prompt::answer_text(bot, id, "ten") && prompt::answer_text(bot, id, "25"),
    );
    assert_eq!(v, json!({"text": "25", "timed_out": false}));
    let v = ask(bot.clone(), json!({"text": "Name?"}), |bot, id| prompt::answer(bot, id, Button::Cancel));
    assert_eq!(v, json!({"text": null, "timed_out": false}));

    let agent = session(Role::Agent, Caps::agent_default());
    host.set_risky_for_agents(true);
    assert_eq!(run(&host, &agent, "ui.input", json!({"text": "hi"})).unwrap_err().code, ErrorCode::Forbidden);
    for params in [
        json!({"text": "\u{7}"}),
        json!({"default": "x"}),
        json!({"text": "hi", "numeric": "yes"}),
        json!({"text": "hi", "numeric": true, "default": "abc"}),
        json!({"text": "hi", "default": "a".repeat(201)}),
    ] {
        assert_eq!(run(&host, &helper, "ui.input", params.clone()).unwrap_err().code, ErrorCode::BadRequest, "{params}");
    }
    assert!(prompt::pending(&bot).is_none());
}

/// SR-A4: what the owner types into a script's text prompt reaches the helper and nothing else.
/// Check all three log buffers, both event hubs and the record the C# launcher saves on disk.
#[cfg(all(unix, not(target_os = "android")))]
#[test]
fn a_typed_answer_is_never_logged_or_published() {
    use super::events::{BotEvent, EventKind};
    use super::launcher::{begin_cs_record, end_cs_record};
    use crate::engine::run_record::{RunKind, RunOrigin, RunStart, Scrubber};
    use crate::engine::runner::RunTab;
    use std::os::unix::process::ExitStatusExt;
    use super::prompt;
    const SENTINEL: &str = "SENTINEL-4917-typed";
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let helper = session(Role::Script, Caps::helper_default());
    let seen: Arc<Mutex<Vec<BotEvent>>> = Arc::default();
    for hub in [bot.events.clone(), host.app_events().clone()] {
        let sink = seen.clone();
        hub.subscribe(
            EventKind::ALL.iter().fold(0, |m, k| m | k.bit()),
            Arc::new(move |e: &BotEvent| sink.lock().push(e.clone())),
        );
    }
    let dir = scratch_dir();
    bot.runner.runs().set_dir(Some(dir.clone()));
    let record = begin_cs_record(&bot, RunStart {
        origin: RunOrigin::Owner, kind: RunKind::SkuaCs, account: None, name: "Ask.cs".into(),
        approval_key: None, steps: None, kills: 0, drops: 0, scrub: Scrubber::for_bot(&bot),
    });
    let panel = {
        let bot = bot.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                if let Some(q) = prompt::pending(&bot) {
                    assert!(!format!("{q:?}").contains(SENTINEL), "a reused answer leaked through Debug");
                    assert!(prompt::answer_text(&bot, q.id, SENTINEL));
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("no question appeared");
        })
    };
    let v = run(&host, &helper, "ui.input", json!({
        "text": "Name the bot (mail a@b.co)", "default": SENTINEL, "timeout_ms": 5000
    })).unwrap();
    panel.join().unwrap();
    assert_eq!(v["text"], json!(SENTINEL), "the helper gets the answer");
    end_cs_record(&RunTab::of(&bot), &record, &Arc::downgrade(&bot), Some(std::process::ExitStatus::from_raw(0)), false, None);
    let end = Instant::now() + Duration::from_secs(5);
    let saved = loop {
        if let Some(path) = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path())
            .find(|p| p.extension().is_some_and(|ext| ext == "json")) {
            break std::fs::read_to_string(path).unwrap();
        }
        assert!(Instant::now() < end, "the run record was never written");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap()["name"], "Ask.cs");
    assert!(seen.lock().iter().any(|ev| ev.kind == EventKind::BotStopped));

    let script_log = bot.logs.script_lines().join("\n");
    assert!(script_log.contains("[Script question] Name the bot"), "{script_log}");
    assert!(!script_log.contains("a@b.co"), "addresses in the question are hidden: {script_log}");
    for (name, text) in [
        ("script log", script_log),
        ("debug log", bot.logs.debug_lines().join("\n")),
        ("chat log", bot.logs.chat_lines().join("\n")),
        ("saved run", saved),
        ("events", format!("{:?}", seen.lock())),
    ] {
        assert!(!text.contains(SENTINEL), "the typed answer reached the {name}: {text}");
    }
}

/// Each waiting drop in `state` says whether it goes to the temporary inventory (`bTemp`).
#[test]
fn state_drops_carry_the_temp_flag() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let packet = json!({"t": "xt", "b": {"r": -1, "o": {"cmd": "dropItem", "items": {
        "7": {"ItemID": 7, "sName": "Bone Dust", "iQty": 1, "bTemp": 1},
        "8": {"ItemID": 8, "sName": "Sword", "iQty": 1}
    }}}})
    .to_string();
    bot.capture.process(packet.as_bytes(), false);
    let s = session(Role::Script, Caps::helper_default());
    let out = run(&host, &s, "state", json!({"sections": ["drops"]})).unwrap();
    assert_eq!((out["drops"][0]["id"].clone(), out["drops"][0]["temp"].clone()), (json!(7), json!(true)), "{out}");
    assert_eq!((out["drops"][1]["id"].clone(), out["drops"][1]["temp"].clone()), (json!(8), json!(false)), "{out}");
}

// ---- Branch review 2 (20261221): a launched script helper stays inside its tab's game ----

fn every_cap() -> Caps {
    Caps::of(&Cap::ALL)
}

/// A `.gbot` the owner approved and allowed to trade, so a run-starting command that slips past
/// the helper rule would really start it.
fn approved_trading_gbot(bot: &Arc<Bot>, dir: &std::path::Path) -> std::path::PathBuf {
    let gbot = dir.join("granted.gbot");
    std::fs::write(
        &gbot,
        r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{"$values":[
            {"$type":"Grimoire.Botting.Commands.Item.CmdBankTransfer, Grimoire","TransferFromBank":false,"ItemName":"Bone Dust"},
            {"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":60000}]}}"#,
    )
    .unwrap();
    let raw = std::fs::read_to_string(&gbot).unwrap();
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.grant_trade(&crate::script_library::risk::analyze_gbot_from(&raw, &gbot).approval_key);
    state.save(&bot.scripts_state_path()).unwrap();
    gbot
}

/// CRITICAL finding: a helper wrote a `.gbot` and ran it with `bot.load` + `bot.start` to get
/// bank moves, trade and raw packets. No run of any kind may be started, loaded, paused, stopped
/// or approved by a helper, whatever its capabilities.
#[test]
fn a_helper_can_never_load_start_or_steer_a_run() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let dir = scratch_dir();
    let gbot = approved_trading_gbot(&bot, &dir);
    let helper = session(Role::Script, every_cap());
    for (op, params) in [
        ("bot.load", json!({"path": gbot.to_string_lossy()})),
        ("bot.start", Value::Null),
        ("bot.pause", json!({"paused": true})),
        ("bot.stop", Value::Null),
        ("scripts.run", json!({"id": "anything"})),
        ("scripts.preview", json!({"id": "anything"})),
        ("plugins.load", json!({"path": "/tmp/x.lua"})),
        ("plugins.unload", json!({"id": "x"})),
        ("session.relogin", Value::Null),
    ] {
        let err = run(&host, &helper, op, params).unwrap_err();
        assert_eq!(err.code, ErrorCode::Forbidden, "{op}: {err:?}");
    }
    assert_eq!(bot.runner.command_count(), 0, "a helper loaded steps");
    assert!(!bot.runner.is_running());

    // The owner's own load and start still work for an agent the owner allowed.
    let agent = session(Role::Agent, Caps::agent_default());
    host.set_risky_for_agents(true);
    run(&host, &agent, "bot.load", json!({"path": gbot.to_string_lossy()})).unwrap();
    run(&host, &agent, "bot.start", Value::Null).unwrap();
    assert!(bot.runner.is_running());
    // A helper cannot stop a run it does not own.
    assert_eq!(run(&host, &helper, "bot.stop", Value::Null).unwrap_err().code, ErrorCode::Forbidden);
    assert!(bot.runner.is_running());
    bot.stop_bot();
}

/// Every command says what it can reach, run starters are `run`, and walking the whole
/// catalogue as a helper with every capability starts, loads and approves nothing.
#[test]
fn walking_the_catalogue_as_a_helper_starts_nothing() {
    use super::catalogue::{CATALOGUE, Reach};
    for c in CATALOGUE {
        assert_ne!(c.reach, Reach::Unclassified, "{} has no reach", c.id);
    }
    for id in ["bot.load", "bot.start", "bot.pause", "bot.stop", "scripts.run", "plugins.load", "plugins.unload", "session.relogin", "aio.goals.set", "aio.start", "aio.stop"] {
        assert_eq!(catalogue::find(id).unwrap().reach, Reach::Run, "{id}");
    }
    // Tripwire: a command whose words talk about runs, scripts, plugins, the library or
    // approval must be `run` or `outside`, unless reviewed here with the reason it is not.
    const REVIEWED: &[(&str, &str)] = &[
        ("state", "reads bot status, starts nothing"),
        ("quest.values", "\"loaded\" is the quest window"),
        ("logs.tail", "this tab's own logs, credentials cut"),
        ("events.subscribe", "held to the helper's own tab by check_pinned and the server"),
        ("map.join", "\"loaded\" is the map"),
        ("quest.load", "opens quest windows in the game"),
        ("shop.load", "opens a shop in the game"),
        ("script.stop", "asks the helper itself to stop"),
        ("flash.call", "game function allowlist; no run or file access"),
        ("ui.message_box", "asks the owner in the run panel; starts nothing"),
        ("ui.input", "asks the owner for a line of text in the run panel; starts nothing"),
        ("options.lite", "game display settings"),
        ("commands", "the catalogue"),
        ("wait.for", "waits on state"),
        ("drops.pickup", "takes a drop"),
        ("drops.reject", "turns down a drop"),
        ("drops.script_filter", "the tab's own drop rules while its script runs; cleared at the run's end, never saved"),
    ];
    let words = ["bot.", "script", "plugin", " run", "start", "load", "approv", "schedul", "chain", ".gbot", "library", "lua"];
    let mut unreviewed = Vec::new();
    for c in CATALOGUE {
        let text = format!("{} {} {} {}", c.id, c.label, c.location, c.description).to_lowercase();
        if words.iter().any(|w| text.contains(w))
            && c.reach.helper_allowed()
            && !REVIEWED.iter().any(|(id, _)| *id == c.id)
        {
            unreviewed.push(c.id);
        }
    }
    assert!(unreviewed.is_empty(), "these mention runs, scripts or loading but are open to helpers; classify them as run or outside, or review them here: {unreviewed:?}");

    // Walk: every command, required params filled in with real inputs.
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let dir = scratch_dir();
    let gbot = approved_trading_gbot(&bot, &dir);
    let state_before = std::fs::read(bot.scripts_state_path()).unwrap();
    let helper = session(Role::Script, every_cap());
    let sample = |name: &str, ty: &str| -> Value {
        match (name, ty) {
            ("path", _) => json!(gbot.to_string_lossy()),
            ("fn", _) => json!("isLoggedIn"),
            ("packet", _) => json!("%xt%zm%moveToCell%1%Enter%Spawn%"),
            ("tab", _) => json!(1),
            ("events", _) => json!(["drop"]),
            ("until", _) => json!({"logged_in": true}),
            ("key", _) => json!("bGoto"),
            ("channel", _) => json!("server"),
            (_, "string") => json!("Bone Dust"),
            (_, "int") => json!(1),
            (_, "bool") => json!(true),
            (_, "int[]") => json!([1]),
            (_, "string[]") => json!(["Bone Dust"]),
            (_, "object") => json!({}),
            _ => json!([]),
        }
    };
    for c in CATALOGUE {
        if c.runs_on == super::catalogue::RunsOn::Server {
            // Answered by the server; its helper rule is the same `authorize`.
            let err = exec::authorize(&host, &helper, c).err();
            assert_eq!(err.is_none(), c.reach.helper_allowed(), "{}: {err:?}", c.id);
            continue;
        }
        let params = Value::Object(c.params.iter().filter(|p| p.required).map(|p| (p.name.to_string(), sample(p.name, p.ty))).collect());
        let flag = Arc::new(AtomicBool::new(true));
        let stopper = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            stopper.store(false, Ordering::Release);
        });
        let call = Call { spec: c, params: &params, tab: None, run: &flag, timeout: Duration::from_secs(5) };
        let res = exec::run_command(&host, &helper, &call);
        if !c.reach.helper_allowed() {
            assert_eq!(res.as_ref().map_err(|e| e.code).err(), Some(ErrorCode::Forbidden), "{}: {res:?}", c.id);
        }
        assert_eq!(bot.runner.command_count(), 0, "{} loaded steps for a helper", c.id);
        assert!(!bot.runner.is_running(), "{} started a run for a helper", c.id);
        assert!(bot.plugins.list_entries().iter().all(|e| !e.loaded), "{} loaded a plugin", c.id);
        assert_eq!(std::fs::read(bot.scripts_state_path()).unwrap(), state_before, "{} changed approvals", c.id);
    }
}

/// MEDIUM finding and the tab pin: a helper may not name another tab, subscribe to another
/// tab's events, list or switch tabs, or capture the window.
#[test]
fn a_pinned_helper_reaches_only_its_own_tab() {
    let one = logged_in_bot(Arc::new(FakeHost::default()));
    let two = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&one);
    host.registry.register(2, &two);
    let helper = session(Role::Script, every_cap());
    let spec = |id| catalogue::find(id).unwrap();
    let pinned = |id, tab, params: Value| exec::check_pinned(&helper, spec(id), tab, &params).map_err(|e| e.code);
    assert_eq!(pinned("state", Some(2), Value::Null), Err(ErrorCode::Forbidden));
    assert_eq!(pinned("state", Some(1), Value::Null), Ok(()));
    assert_eq!(pinned("state", None, Value::Null), Ok(()));
    assert_eq!(pinned("events.subscribe", None, json!({"events": ["drop"], "tabs": [1, 2]})), Err(ErrorCode::Forbidden));
    assert_eq!(pinned("events.subscribe", None, json!({"events": ["drop"], "tabs": ["1"]})), Err(ErrorCode::Forbidden));
    assert_eq!(pinned("events.subscribe", None, json!({"events": ["drop"], "tabs": [1]})), Ok(()));
    // A helper with no tab reaches nothing tab-bound.
    let lost = Session { default_tab: None, ..helper.clone() };
    assert_eq!(
        exec::check_pinned(&lost, spec("state"), None, &Value::Null).map_err(|e| e.code),
        Err(ErrorCode::Forbidden)
    );
    // Window-wide and other-tab commands are refused outright.
    for id in ["screenshot", "tabs.list", "tabs.select", "drops.filter.get", "drops.filter.set", "plugins.list", "scripts.search"] {
        assert_eq!(exec::authorize(&host, &helper, spec(id)).map_err(|e| e.code), Err(ErrorCode::Forbidden), "{id}");
    }
    // Agents are not pinned.
    let agent = session(Role::Agent, Caps::agent_default());
    assert!(exec::check_pinned(&agent, spec("state"), Some(2), &Value::Null).is_ok());
    assert!(exec::authorize(&host, &agent, spec("screenshot")).is_ok());
}

/// The helper's sandbox may write only under `<data>/skua-runner/` (launcher, per-run data,
/// home, work and temp folders). None of what approval, the gate or the library read is there.
#[test]
fn nothing_approval_or_the_library_reads_lives_where_a_helper_may_write() {
    let helper_base = crate::privacy::data_dir().join("skua-runner");
    let host = ControlHost::with_default_paths(Arc::new(TabRegistry::default()));
    for (what, path) in [
        ("approvals", crate::script_library::state::default_state_path()),
        ("library", crate::script_library::default_library_root()),
        ("drop filter", host.drop_filter_path()),
    ] {
        assert!(!path.starts_with(&helper_base), "{what} at {} is inside the helper's folder", path.display());
        assert!(!helper_base.starts_with(&path), "{what} at {} holds the helper's folder", path.display());
    }
}

/// `plugins.load` runs the bytes it checked: the file is read once, nothing is staged on disk,
/// and a file swapped after the load does not change what a reload runs (five-ideas, 20261221).
#[test]
fn an_approved_plugin_runs_the_bytes_that_were_checked() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    host.set_risky_for_agents(true);
    let agent = session(Role::Agent, Caps::agent_default());
    let dir = scratch_dir();
    let plugin = dir.join("bqswapplugin.lua");
    std::fs::write(&plugin, "-- approved and harmless\n").unwrap();
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.approve(&crate::script_library::ScriptFormat::Lua.approval_key(&crate::script_library::sha256_hex(&std::fs::read(&plugin).unwrap())));
    state.save(&bot.scripts_state_path()).unwrap();
    let id = run(&host, &agent, "plugins.load", json!({"path": plugin.to_string_lossy()})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(id, "bqswapplugin");
    let staged = bot.scripts_state_path().parent().unwrap().join("approved-plugins");
    assert!(!staged.exists(), "a copy was staged at {}", staged.display());
    // Swapped for code that would not even parse: a reload still runs the approved bytes.
    std::fs::write(&plugin, "this is not lua (((\n").unwrap();
    bot.plugins.reload_plugin(bot.clone(), &id).expect("reload reruns the approved bytes");
    assert!(bot.plugins.list_entries().iter().any(|e| e.id == id && e.loaded));
    bot.plugins.unload_plugin(&id);
}

#[test]
fn imported_steps_need_their_risky_capabilities_even_with_trade_granted() {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let agent = session(Role::Agent, Caps::agent_default());
    for (step, cap) in [
        (json!({"$type":"CmdPacket2","Packet":"ping","Client":true}), Cap::PacketSend),
        (json!({"$type":"CmdPacketlist2","Packet":"ping","Type":1}), Cap::PacketSend),
        (json!({"$type":"CmdBuy2","ItemName":"Bow","ShopId":"[id]"}), Cap::Trade),
        (json!({"$type":"CmdLoad2","ShopId":"[id]"}), Cap::Shop),
        (json!({"$type":"CmdBankSwap","BankItemName":"Bow","InventoryItemName":"Axe"}), Cap::Bank),
    ] {
        let raw = json!({"Commands":[step, {"$type":"CmdStop"}]}).to_string();
        bot.load_gbot_str("imported.gbot", &raw).unwrap();
        let mut state = crate::script_library::state::ScriptsState::new_empty();
        state.grant_trade(&crate::script_library::risk::analyze_gbot_text(&raw).approval_key);
        state.save(&bot.scripts_state_path()).unwrap();
        let err = run(&host, &agent, "bot.start", Value::Null).unwrap_err();
        assert_eq!(err.code, ErrorCode::Forbidden, "{err:?}");
        assert!(err.message.contains(cap.as_str()), "{err:?}");
        assert!(!bot.runner.is_running());
    }
}

/// `bot.start` checks the loaded bot with its file's folder, so a LoadBot child's risky steps
/// count (five-ideas' `loaded_report`, 20261221): an agent that loaded a parent while the risky
/// switch was on cannot start it once the switch is off, because the child buys.
#[test]
fn bot_start_counts_what_a_loadbot_child_does() {
    const T: &str = "Grimoire.Botting.Commands";
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let host = host_with(&bot);
    let dir = scratch_dir();
    let child = format!(
        r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[
            {{"$type":"{T}.Misc.CmdPacket, Grimoire","Packet":"%xt%zm%buyItem%1%5%","Client":false,"Spam":1,"Delay":0}}]}}}}"#
    );
    std::fs::write(dir.join("child.gbot"), child).unwrap();
    let parent_path = dir.join("parent.gbot");
    std::fs::write(
        &parent_path,
        format!(
            r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[
                {{"$type":"{T}.Misc.CmdLoadBot, Grimoire","BotFileName":"child.gbot","BotFilePath":"child.gbot","PassDropList":true,"PassSkillPreset":false}},
                {{"$type":"{T}.Misc.CmdDelay, Grimoire","Delay":60000}}]}}}}"#
        ),
    )
    .unwrap();
    let raw = std::fs::read_to_string(&parent_path).unwrap();
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.grant_trade(&crate::script_library::risk::analyze_gbot_from(&raw, &parent_path).approval_key);
    state.save(&bot.scripts_state_path()).unwrap();

    let agent = session(Role::Agent, Caps::agent_default());
    host.set_risky_for_agents(true);
    run(&host, &agent, "bot.load", json!({"path": parent_path.to_string_lossy()})).unwrap();
    host.set_risky_for_agents(false);
    let err = run(&host, &agent, "bot.start", Value::Null).unwrap_err();
    assert_eq!(err.code, ErrorCode::Forbidden, "{err:?}");
    assert!(!bot.runner.is_running());
}

/// One analysis of a run for every capability check (team-lead, 20261221): a parent with no
/// risky step whose LoadBot child buys is refused to an agent without `trade` on every start
/// route (`bot.load`, `scripts.run`, `bot.start` of what the owner loaded), even though the
/// owner approved it and let it trade; with the switch on, every route lets it through.
#[test]
fn every_start_route_counts_a_loadbot_childs_shop_step() {
    const T: &str = "Grimoire.Botting.Commands";
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let lib = scratch_dir().join("library");
    let mine = lib.join(crate::script_library::MY_SCRIPTS_DIR);
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(lib.join("index.json"), r#"{"version":1,"generated":"","sources":[],"entries":[]}"#).unwrap();
    std::fs::write(
        mine.join("shopchild.gbot"),
        format!(
            r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[
                {{"$type":"{T}.Item.CmdBuy, Grimoire","ShopId":5,"ItemName":"Sword","Qty":1}}]}}}}"#
        ),
    )
    .unwrap();
    let parent = mine.join("quietparent.gbot");
    std::fs::write(
        &parent,
        format!(
            r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[
                {{"$type":"{T}.Misc.CmdLoadBot, Grimoire","BotFileName":"shopchild.gbot","BotFilePath":"shopchild.gbot","PassDropList":true,"PassSkillPreset":false}},
                {{"$type":"{T}.Misc.CmdDelay, Grimoire","Delay":60000}}]}}}}"#
        ),
    )
    .unwrap();
    let state_path = lib.join("scripts-state.json");
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, &bot);
    let host = Arc::new(ControlHost::new(registry, lib, state_path.clone()));
    bot.set_scripts_state_path(Some(state_path.clone()));
    let raw = std::fs::read_to_string(&parent).unwrap();
    let key = crate::script_library::risk::analyze_gbot_from(&raw, &parent).approval_key;
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.grant_trade(&key);
    state.save(&state_path).unwrap();

    let agent = session(Role::Agent, Caps::agent_default());
    let refused = |op: &str, params: Value| {
        let err = run(&host, &agent, op, params).unwrap_err();
        assert_eq!(err.code, ErrorCode::Forbidden, "{op}: {err:?}");
        assert!(err.message.contains("`trade`"), "{op}: {}", err.message);
        assert!(!bot.runner.is_running(), "{op} started it");
    };
    refused("bot.load", json!({"path": parent.to_string_lossy()}));
    let found = run(&host, &agent, "scripts.search", json!({"query": "quietparent"})).unwrap();
    let id = found["entries"][0]["id"].as_str().expect("library entry").to_string();
    refused("scripts.run", json!({"id": id}));
    bot.load_gbot_file(&parent).unwrap();
    refused("bot.start", Value::Null);

    host.set_risky_for_agents(true);
    run(&host, &agent, "bot.start", Value::Null).unwrap();
    assert!(bot.runner.is_running());
    bot.stop_bot();
    run(&host, &agent, "bot.load", json!({"path": parent.to_string_lossy()})).unwrap();
    assert_eq!(run(&host, &agent, "scripts.run", json!({"id": id})).unwrap()["started"], true);
    bot.stop_bot();
}

/// The capability check before a load and the one at the start are one analysis: for a `.gbot`
/// with a LoadBot child and for a quest chain, the report of the file equals the report of what
/// loaded, and an owner's Bot window edit that adds a buy counts at the next start.
#[test]
fn the_load_check_and_the_start_check_are_one_analysis() {
    const T: &str = "Grimoire.Botting.Commands";
    let flags = |r: &crate::script_library::risk::ScriptReport| -> Vec<String> {
        let mut v: Vec<String> = r.flags.iter().map(|f| format!("{:?} {:?} {:?} {}", f.kind, f.level, f.step, f.reason)).collect();
        v.sort();
        v
    };
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let host = host_with(&bot);
    let dir = scratch_dir();
    std::fs::write(
        dir.join("bankchild.gbot"),
        format!(
            r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[
                {{"$type":"{T}.Item.CmdBankTransfer, Grimoire","TransferFromBank":false,"ItemName":"Bone Dust"}}]}}}}"#
        ),
    )
    .unwrap();
    let parent = dir.join("p.gbot");
    let raw = format!(
        r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[
            {{"$type":"{T}.Misc.CmdLoadBot, Grimoire","BotFileName":"bankchild.gbot","BotFilePath":"bankchild.gbot","PassDropList":true,"PassSkillPreset":false}},
            {{"$type":"{T}.Misc.CmdDelay, Grimoire","Delay":60000}}]}}}}"#
    );
    std::fs::write(&parent, &raw).unwrap();
    let before = exec::file_run_report(&raw, &parent, false).unwrap();
    assert!(before.flags.iter().any(|f| f.kind == crate::script_library::risk::RiskKind::Bank), "{:?}", before.flags);
    bot.load_gbot_file(&parent).unwrap();
    assert_eq!(flags(&before), flags(&exec::loaded_run_report(&bot).unwrap()));

    let mut chain = crate::script_library::chain::QuestChain::new("Agree");
    let mut line = crate::script_library::chain::ChainStep::new(1, "farm");
    line.monsters = vec!["Skeleton".into()];
    chain.steps.push(line);
    let chain_raw = chain.to_json();
    let chain_path = dir.join("Agree.bqchain");
    let before = exec::file_run_report(&chain_raw, &chain_path, true).unwrap();
    let compiled = crate::script_library::chain::QuestChain::parse(&chain_raw).unwrap().compile().unwrap();
    bot.load_quest_chain(&chain.name, compiled).unwrap();
    assert_eq!(flags(&before), flags(&exec::loaded_run_report(&bot).unwrap()));

    // The owner loads a quiet script, an agent may start it; after a Bot window edit adds a buy,
    // the same agent may not.
    let quiet = dir.join("quiet.gbot");
    let quiet_raw = format!(
        r#"{{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"t","Commands":{{"$values":[{{"$type":"{T}.Misc.CmdDelay, Grimoire","Delay":60000}}]}}}}"#
    );
    std::fs::write(&quiet, &quiet_raw).unwrap();
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.grant_trade(&crate::script_library::risk::analyze_gbot_from(&quiet_raw, &quiet).approval_key);
    state.save(&bot.scripts_state_path()).unwrap();
    bot.load_gbot_file(&quiet).unwrap();
    let mut cfg = bot.runner.config();
    cfg.commands.push(BotCommand::Buy {
        shop_id: 5,
        item_name: "Sword".into(),
        qty: 1,
        by_id: false,
        item_id: 0,
        shop_item_id: 0,
    });
    bot.runner.update_config(cfg);
    let agent = session(Role::Agent, Caps::agent_default());
    let err = run(&host, &agent, "bot.start", Value::Null).unwrap_err();
    assert_eq!(err.code, ErrorCode::Forbidden, "{err:?}");
    assert!(!bot.runner.is_running());
}

/// A buy the open shop's listing says cannot succeed (level, membership, gold or AC) is refused
/// with the reason before anything reaches the game; one it cannot judge goes ahead.
#[test]
fn shop_buy_is_refused_with_the_unmet_requirement() {
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake.clone());
    let host = host_with(&bot);
    let s = session(Role::Script, Caps::helper_default().with(Cap::Shop).with(Cap::Trade));
    *bot.state.shop.write() = Some(crate::game::state::ShopInfo {
        id: 5,
        name: "Shop".into(),
        items: vec![crate::game::state::ShopItem {
            item_id: 11,
            shop_item_id: 102,
            name: "Blade".into(),
            level: 99,
            qty: 1,
            max_stack: 1,
            ..Default::default()
        }],
    });
    let err = run(&host, &s, "shop.buy", json!({"item": "Blade"})).unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused, "{err}");
    assert!(err.to_string().contains("level 99"), "{err}");
    assert!(!fake.calls.lock().iter().any(|(n, ..)| n.starts_with("buyItem")), "{:?}", fake.calls.lock());
    // Not in the open shop: nothing known, so it goes to the game as before.
    run(&host, &s, "shop.buy", json!({"item": "Potion"})).unwrap();
    assert!(fake.calls.lock().iter().any(|(n, ..)| n == "buyItemQty"));
}

/// While nothing is asked before a script runs, an agent needs no approval either, but a script
/// that trades still needs the owner's "Allow risky actions" switch.
#[test]
fn an_agent_needs_no_approval_but_still_needs_risky_actions_to_trade() {
    let _off = crate::script_library::gate::switch::as_released();
    let fake = Arc::new(FakeHost::default());
    let bot = logged_in_bot(fake);
    let lib = std::env::temp_dir().join(format!("bq-unasked-agent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&lib);
    let mine = lib.join(crate::script_library::MY_SCRIPTS_DIR);
    std::fs::create_dir_all(&mine).unwrap();
    let index = r#"{"version":1,"generated":"","sources":[],"entries":[]}"#;
    std::fs::write(lib.join("index.json"), index).unwrap();
    let step = |kind: &str, fields: Value| {
        let mut v = fields;
        v["$type"] = json!(format!("Grimoire.Botting.Commands.{kind}, Grimoire"));
        v
    };
    let wait = step("Misc.CmdDelay", json!({"Delay": 20000}));
    let buy = step("Item.CmdBuy", json!({"ShopId": 1234, "ItemName": "Dragon Scale", "Qty": 1}));
    std::fs::write(mine.join("Quietone.gbot"), json!({"Commands": [wait]}).to_string()).unwrap();
    std::fs::write(mine.join("Buyerone.gbot"), json!({"Commands": [wait, buy]}).to_string()).unwrap();
    let state_path = lib.join("scripts-state.json");
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, &bot);
    let host = Arc::new(ControlHost::new(registry, lib.clone(), state_path.clone()));
    bot.set_scripts_state_path(Some(state_path.clone()));

    let agent = session(Role::Agent, Caps::agent_default());
    let id = |query: &str| {
        let found = run(&host, &agent, "scripts.search", json!({"query": query})).unwrap();
        found["entries"][0]["id"].as_str().expect("library entry").to_string()
    };
    assert_eq!(run(&host, &agent, "scripts.run", json!({"id": id("quietone")})).unwrap()["started"], true);
    bot.stop_bot();

    let buyer = json!({"id": id("buyerone")});
    let err = run(&host, &agent, "scripts.run", buyer.clone()).unwrap_err();
    assert_eq!(err.code, ErrorCode::Forbidden, "{err:?}");
    assert!(err.message.contains("`trade`"), "{}", err.message);
    assert!(!bot.runner.is_running());

    host.set_risky_for_agents(true);
    assert_eq!(run(&host, &agent, "scripts.run", buyer).unwrap()["started"], true);
    bot.stop_bot();
    assert!(!state_path.exists(), "running wrote an approval");
    let _ = std::fs::remove_dir_all(&lib);
}

/// A game that answers a fight: `on_attack` is what happens when the bot attacks.
struct FightHost {
    on_attack: Box<dyn Fn() + Send + Sync>,
    attacks: AtomicU64,
}

impl FlashHost for FightHost {
    fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, BotError> {
        Ok(match name {
            "isMonsterAvailable" => "true".into(),
            // The game has the item once the bot has attacked.
            "hasItem" => (self.attacks.load(Ordering::SeqCst) > 0).to_string(),
            "attackMonster" => {
                self.attacks.fetch_add(1, Ordering::SeqCst);
                (self.on_attack)();
                String::new()
            }
            _ => String::new(),
        })
    }
}

/// A bot in cell Enter with a Slime (map id 3) there and a Drake (map id 4) in cell r2.
fn fight_bot(on_attack: impl Fn(&Bot) + Send + Sync + 'static) -> (Arc<Bot>, Arc<FightHost>) {
    let bot = logged_in_bot(Arc::new(FakeHost::default()));
    let game = bot.clone();
    let fake = Arc::new(FightHost { on_attack: Box::new(move || on_attack(&game)), attacks: AtomicU64::new(0) });
    bot.set_host(fake.clone());
    for (mon_map_id, name, cell) in [(3, "Slime", "Enter"), (4, "Drake", "r2")] {
        bot.state.monsters.write().push(crate::game::state::RoomMonster {
            mon_map_id,
            name: name.into(),
            cell: cell.into(),
            hp: 50,
            max_hp: 50,
            ..Default::default()
        });
    }
    (bot, fake)
}

fn kill_slime(bot: &Bot) {
    bot.capture.process(br#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"3":{"intHP":0}}}}}"#, false);
}

fn set_alive(bot: &Bot, alive: bool) {
    let mut p = bot.state.player.read().clone();
    (p.alive, p.hp) = (alive, if alive { 100 } else { 0 });
    bot.state.update_player(p);
}

fn fight_call(bot: &Arc<Bot>, op: &str, params: Value) -> Result<Value, ControlError> {
    run(&host_with(bot), &session(Role::Agent, Caps::agent_default()), op, params)
}

fn refused(reason: &str) -> Value {
    json!({"done": false, "reason": reason})
}

#[test]
fn a_kill_is_done_only_when_the_named_monster_died() {
    for name in ["Slime", "sli", "*", "id:3"] {
        let (bot, _) = fight_bot(kill_slime);
        assert_eq!(fight_call(&bot, "combat.kill", json!({"monster": name})).unwrap(), json!({"done": true}), "{name}");
    }
    // The attack goes out and nothing dies.
    let (bot, fake) = fight_bot(|_| {});
    let answer = fight_call(&bot, "combat.kill", json!({"monster": "Slime"})).unwrap();
    assert_eq!(answer, refused("no matching monster died"));
    assert_eq!(fake.attacks.load(Ordering::SeqCst), 1);
    // Something else dies.
    let (bot, _) = fight_bot(kill_slime);
    bot.state.monsters.write()[1].cell = "Enter".into();
    let answer = fight_call(&bot, "combat.kill", json!({"monster": "Drake"})).unwrap();
    assert_eq!(answer, refused("no matching monster died"));
}

#[test]
fn a_monster_that_is_not_there_is_said_at_once() {
    let (bot, fake) = fight_bot(|_| {});
    let started = Instant::now();
    for (op, name, reason) in [
        ("combat.kill", "Gorillaphant", "no such monster in this cell"),
        ("combat.kill", "Drake", "no such monster in this cell"),
        ("combat.hunt", "Gorillaphant", "no such monster on this map"),
    ] {
        assert_eq!(fight_call(&bot, op, json!({"monster": name})).unwrap(), refused(reason));
    }
    let answer = fight_call(&bot, "combat.kill", json!({"monster": "Gorillaphant", "item": "Tongue"})).unwrap();
    assert_eq!(answer, json!({"item": "Tongue", "item_qty": 0, "done": false, "reason": "no such monster in this cell"}));
    assert_eq!(fake.attacks.load(Ordering::SeqCst), 0);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_dead_character_waits_for_the_respawn_and_then_fights() {
    let (bot, _) = fight_bot(kill_slime);
    set_alive(&bot, false);
    let game = bot.clone();
    let respawn = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        set_alive(&game, true);
    });
    assert_eq!(fight_call(&bot, "combat.kill", json!({"monster": "Slime"})).unwrap(), json!({"done": true}));
    respawn.join().unwrap();

    // It never respawns: the command says so before its own time limit.
    let (bot, fake) = fight_bot(kill_slime);
    set_alive(&bot, false);
    let started = Instant::now();
    let answer = fight_call(&bot, "combat.kill", json!({"monster": "Slime"})).unwrap();
    assert_eq!(answer, refused("the character is dead and did not respawn in time"));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(fake.attacks.load(Ordering::SeqCst), 0);
}

#[test]
fn an_item_fight_answers_with_the_count_and_why_it_fell_short() {
    let (bot, _) = fight_bot(|bot| {
        bot.state.inventory.write().push(
            crate::state::parse_simple_item(&json!({"ItemID": 5, "sName": "Tongue", "iQty": 2})).unwrap(),
        );
    });
    let answer = fight_call(&bot, "combat.kill", json!({"monster": "Slime", "item": "Tongue", "qty": 2})).unwrap();
    assert_eq!(answer, json!({"item": "Tongue", "item_qty": 2, "done": true}));

    let (bot, _) = fight_bot(|bot| set_alive(bot, false));
    let answer = fight_call(&bot, "combat.kill", json!({"monster": "Slime", "item": "Tongue"})).unwrap();
    assert_eq!(answer, json!({"item": "Tongue", "item_qty": 0, "done": false, "reason": "the character died"}));

    let (bot, _) = fight_bot(|bot| set_alive(bot, false));
    let answer = fight_call(&bot, "combat.kill", json!({"monster": "Slime"})).unwrap();
    assert_eq!(answer, refused("the character died"));
}

#[test]
fn a_fight_stopped_midway_is_never_done() {
    let (bot, _) = fight_bot(|_| {});
    let f = host_with(&bot);
    let flag = Arc::new(AtomicBool::new(true));
    let stop = flag.clone();
    let fake = Arc::new(FightHost {
        on_attack: Box::new(move || {
            stop.store(false, Ordering::SeqCst);
        }),
        attacks: AtomicU64::new(0),
    });
    bot.set_host(fake);
    let params = json!({"monster": "Slime"});
    let call = Call {
        spec: catalogue::find("combat.kill").unwrap(),
        params: &params,
        tab: Some(1),
        run: &flag,
        timeout: Duration::from_secs(5),
    };
    match exec::run_command(&f, &session(Role::Agent, Caps::agent_default()), &call) {
        Ok(answer) => assert_eq!(answer["done"], json!(false), "{answer}"),
        Err(e) => assert_eq!(e.code, ErrorCode::Cancelled, "{}", e.message),
    }
}
