//! The real `beastquest-cli` binary against a real control server in this process, with a
//! fake game behind it (no app, no network).

#![cfg(unix)]

use grimlite_bot::Bot;
use grimlite_bot::control::catalogue::catalogue_json;
use grimlite_bot::control::exec::ControlHost;
use grimlite_bot::control::registry::TabRegistry;
use grimlite_bot::control::server::ControlServer;
use grimlite_bot::host::{BotError, FlashArg, FlashHost};
use grimlite_bot::state::PlayerSnapshot;
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const BIN: &str = env!("CARGO_BIN_EXE_beastquest-cli");

#[derive(Default)]
struct FakeGame {
    calls: Mutex<Vec<String>>,
}

impl FlashHost for FakeGame {
    fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, BotError> {
        self.calls.lock().unwrap().push(name.to_string());
        Ok("true".into())
    }
}

fn scratch() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    // Short: a Unix socket path is limited to about 100 bytes.
    let dir = std::env::temp_dir().join(format!(
        "bqcli-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    private_dir(&dir);
    dir
}

/// The client refuses a control folder others can write to, whatever umask runs the tests.
fn private_dir(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
}

struct Running {
    server: Arc<ControlServer>,
    dir: PathBuf,
    game: Arc<FakeGame>,
    _bot: Arc<Bot>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.server.shutdown();
    }
}

fn start_app() -> Running {
    let game = Arc::new(FakeGame::default());
    let bot = Bot::new();
    bot.set_host(game.clone());
    bot.state.update_player(PlayerSnapshot {
        logged_in: true,
        username: "Hero".into(),
        level: 50,
        hp: 100,
        max_hp: 100,
        alive: true,
        map: "battleon".into(),
        cell: "Enter".into(),
        pad: "Spawn".into(),
        ..PlayerSnapshot::default()
    });
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, &bot);
    registry.set_active(1);
    let root = scratch();
    let host = Arc::new(ControlHost::new(
        registry,
        root.join("library"),
        root.join("scripts-state.json"),
    ));
    let server = ControlServer::new(host, "test");
    let dir = root.join("control");
    server.open(&dir).expect("server opens");
    Running {
        server,
        dir,
        game,
        _bot: bot,
    }
}

fn cli(dir: &PathBuf, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("BEASTQUEST_CONTROL_DIR", dir)
        .output()
        .expect("cli runs")
}

#[test]
fn commands_json_is_the_catalogue() {
    let out = cli(&scratch(), &["commands", "--json"]);
    assert!(out.status.success());
    let printed: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(printed, catalogue_json());
    assert!(printed["commands"].as_array().unwrap().len() >= 25);
}

#[test]
fn a_closed_app_is_exit_3_with_a_plain_message() {
    let out = cli(&scratch(), &["state"]);
    assert_eq!(out.status.code(), Some(3));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("BeastQuest isn't running, or AI Control is off"), "{err}");
}

/// When the app could not open its socket it leaves the reason in the control folder, and the
/// CLI says it in full instead of only "isn't running".
#[test]
fn a_failed_start_says_why() {
    let dir = scratch();
    std::fs::write(dir.join("last-error"), "the control socket path is too long (130 bytes; the limit is 103)").unwrap();
    let out = cli(&dir, &["state"]);
    assert_eq!(out.status.code(), Some(3));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("AI Control could not start"), "{err}");
    assert!(err.contains("the control socket path is too long (130 bytes; the limit is 103)"), "{err}");
}

/// The CLI's own socket path past the limit is said plainly, not as a cut-off system error.
#[test]
fn a_socket_path_too_long_is_said_plainly() {
    let dir = scratch().join("d".repeat(110));
    std::fs::create_dir_all(&dir).unwrap();
    let out = cli(&dir, &["state"]);
    assert_eq!(out.status.code(), Some(3));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("too long"), "{err}");
}

#[test]
fn bad_arguments_are_exit_2() {
    let out = cli(&scratch(), &["run", "--cmd", "no.such.command"]);
    assert_eq!(out.status.code(), Some(2));
    // The role is not the client's to choose (audit finding 4).
    let out = cli(&scratch(), &["run", "--role", "script", "--cmd", "tabs.list"]);
    assert_eq!(out.status.code(), Some(2), "--role is gone");
}

#[test]
fn state_run_and_refusals_through_the_socket() {
    let app = start_app();

    let out = cli(&app.dir, &["state", "--json", "--section", "player"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["player"]["username"], "Hero");

    let out = cli(&app.dir, &["state"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Hero (level 50)"));

    let out = cli(&app.dir, &["run", "--cmd", "tabs.list", "--cmd", r#"shop.load={"id":399}"#]);
    assert_eq!(out.status.code(), Some(1), "a refused command is exit 1");
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["ok"], true);
    assert_eq!(lines[1]["ok"], false);
    assert_eq!(lines[1]["error"]["code"], "forbidden", "agents have no shop capability by default");

    assert!(
        !app.game.calls.lock().unwrap().iter().any(|c| c == "loadShop"),
        "nothing reached the game"
    );
}

#[test]
fn mcp_tools_reach_the_app() {
    let app = start_app();
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("BEASTQUEST_CONTROL_DIR", &app.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for msg in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"state","arguments":{"sections":["player"]}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"call_command","arguments":{"id":"packet.send","params":{"packet":"%xt%zm%loadShop%1%399%"}}}}),
        ] {
            writeln!(stdin, "{msg}").unwrap();
        }
    }
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 3);
    let state_text = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(state_text.starts_with("Text from the game"), "untrusted note first");
    assert!(state_text.contains("\"Hero\""));
    assert_eq!(replies[2]["result"]["isError"], true, "raw packets need a capability");
    assert!(!app.game.calls.lock().unwrap().iter().any(|c| c.contains("Shop")));
}

/// Runs the MCP server over `messages` against the control folder `dir`; one reply per line.
fn mcp_exchange(dir: &PathBuf, messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("BEASTQUEST_CONTROL_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for msg in messages {
            writeln!(stdin, "{msg}").unwrap();
        }
    }
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn tool_call(id: u64, op: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"call_command","arguments":{"id":op,"params":params}}})
}

/// Audit finding 8: a command that changes something is never sent twice, whatever happens to
/// the connection; a read may be retried.
#[test]
fn mcp_never_resends_a_command_that_changes_something() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    let dir = scratch().join("control");
    private_dir(&dir);
    std::fs::write(dir.join("token"), "t").unwrap();
    let listener = UnixListener::bind(dir.join("control.sock")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    // A server that takes each request and then drops the connection without answering.
    let server_seen = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            writeln!(stream, "{}", json!({"t":"hello","protocol":1,"session":1,"role":"agent","caps":[],"tab":1})).unwrap();
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) > 0 {
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                server_seen.lock().unwrap().push(req["op"].as_str().unwrap_or("").to_string());
            }
        }
    });
    let replies = mcp_exchange(
        &dir,
        &[tool_call(1, "shop.buy", json!({"item": "Sword"})), tool_call(2, "tabs.list", json!({}))],
    );
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["result"]["isError"], true);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.iter().filter(|op| *op == "shop.buy").count(), 1, "shop.buy sent {seen:?}");
    let text = replies[0]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("may have run"), "{text}");
    assert_eq!(seen.iter().filter(|op| *op == "tabs.list").count(), 2, "a read is retried once: {seen:?}");
}

/// Audit finding 8: log lines and raw game call results carry the untrusted note, and events
/// cannot be subscribed where nothing reads them.
#[test]
fn mcp_marks_logs_untrusted_and_refuses_events() {
    let app = start_app();
    let replies = mcp_exchange(
        &app.dir,
        &[
            tool_call(1, "logs.tail", json!({"channel": "all", "lines": 5})),
            tool_call(2, "events.subscribe", json!({"events": ["*"]})),
        ],
    );
    let logs = replies[0]["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(replies[0]["result"]["isError"], false, "{logs}");
    assert!(logs.starts_with("Text from the game"), "{logs}");
    assert_eq!(replies[1]["result"]["isError"], true, "events.subscribe through MCP");
    let text = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("beastquest-cli events"), "{text}");
}
