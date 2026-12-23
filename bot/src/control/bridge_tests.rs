//! Tests of the bridge rules (`bridge.rs`): the rules on their own, then one test for each kind
//! of caller (a Lua plugin, a `.gbot` step, the C# script helper over its socket, an agent of
//! the control server), each through a real `Bot` with a fake game. No Flash player, no network.

use super::*;
use crate::Bot;
use crate::control::caps::{Caps, Role};
use crate::control::catalogue;
use crate::control::exec::{self, Call, ControlHost, Session};
use crate::control::protocol::ErrorCode;
use crate::control::registry::TabRegistry;
use crate::host::{BotError, FlashHost};
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// What the fake game holds in every field: if this reaches a caller, the bridge let it out.
const SECRET: &str = "hunter2-not-for-readers";

/// A game that answers every reflection read with the secret, as if each path led to the
/// password box. A path ending in `.cfg` answers an object with password fields beside ordinary
/// ones. Every call is recorded.
#[derive(Default)]
struct Game {
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl Game {
    fn saw(&self, name: &str) -> bool {
        self.calls.lock().iter().any(|(n, _)| n == name)
    }

    /// Whether any call's arguments mention `needle` (a path or a name).
    fn saw_text(&self, needle: &str) -> bool {
        self.calls.lock().iter().any(|(_, args)| args.iter().any(|a| a.contains(needle)))
    }
}

fn object_answer() -> String {
    format!(
        r#"{{"sName":"Hero","passive":"stays","intLevel":50,"strPassword":"{SECRET}","login":{{"sToken":"{SECRET}","iCount":3}}}}"#
    )
}

impl FlashHost for Game {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        let texts: Vec<String> = args
            .iter()
            .map(|a| match a {
                FlashArg::String(s) => s.clone(),
                other => format!("{other:?}"),
            })
            .collect();
        let answer = match name {
            "getGameObject" | "callGameFunction" | "callGameFunction0" => {
                if texts.first().is_some_and(|p| p.ends_with(".cfg")) {
                    object_answer()
                } else {
                    format!("\"{SECRET}\"")
                }
            }
            _ => "true".to_string(),
        };
        self.calls.lock().push((name.to_string(), texts));
        Ok(answer)
    }
}

fn bot_on(game: &Arc<Game>) -> Arc<Bot> {
    let bot = Bot::new();
    bot.set_host(game.clone());
    bot
}

fn scratch_dir() -> std::path::PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "bq-bridge-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn control_host(bot: &Arc<Bot>) -> Arc<ControlHost> {
    let registry = Arc::new(TabRegistry::default());
    registry.register(1, bot);
    let dir = scratch_dir();
    bot.set_scripts_state_path(Some(dir.join("scripts-state.json")));
    Arc::new(ControlHost::new(registry, dir.join("library"), dir.join("scripts-state.json")))
}

fn s(text: &str) -> FlashArg {
    FlashArg::from(text)
}

fn b64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ---- the rules -------------------------------------------------------------------------------

#[test]
fn the_login_form_and_password_are_never_read() {
    for (name, path) in [
        ("getGameObject", "mcLogin.pi.text"),
        ("getGameObject", "mcLogin"),
        ("getGameObject", "world.loginInfo.strPassword"),
        ("getGameObject", "loginInfo"),
        ("getGameObject", "world.stage.focus.text"),
        ("getGameObject", "world.stage.focus"),
        ("getGameObject", "world.rootClass.mcLogin.pi.text"),
        ("getGameObject", "world.a[\"mcLogin\"].pi"),
        ("getGameObject", "userPreference.data.strPass"),
        ("getGameObject", "world.myAvatar.token"),
        ("getGameObject", "world.loaderInfo.applicationDomain"),
        ("isNull", "mcLogin.pi.text"),
        ("callGameFunction", "mcLogin.pi.text.toString"),
        ("callGameFunction0", "world.stage.focus.text.toString"),
        ("callGameFunction", "world.loaderInfo.applicationDomain.getDefinition"),
        ("setGameObject", "mcLogin.pi.displayAsPassword"),
        ("setGameObject", "mcLogin.pi.text.length"),
    ] {
        let why = check(name, &[s(path), s("x")]).expect_err(path);
        assert!(why.starts_with(BLOCKED_PREFIX), "{why}");
        assert!(why.contains("never read"), "{why}");
    }
    // The login step writes the form; the typed account name may be read.
    for (name, path) in [
        ("setGameObject", "mcLogin.ni.text"),
        ("setGameObject", "mcLogin.pi.text"),
        ("getGameObject", "mcLogin.ni.text"),
        ("getGameObject", "world.myAvatar.objData.strUsername"),
        ("getGameObject", "world.myAvatar.dataLeaf.passives"),
        ("isNull", "world.map.Left"),
        ("callGameFunction", "world.getQuestValue"),
    ] {
        assert!(check(name, &[s(path), s("x")]).is_ok(), "{name} {path}");
    }
    // A path sent as JSON text is the same path.
    assert!(check("getGameObject", &[FlashArg::Json(json!("mcLogin.pi.text"))]).is_err());
    // Arguments that name the app's own code or the login form.
    for arg in ["grimoire.Root", "Grimlite::Main", "mcLogin", "strPassword"] {
        assert!(check("callGameFunction", &[s("world.rootClass.getChildByName"), s(arg)]).is_err(), "{arg}");
    }
    assert!(check("callGameFunction", &[s("world.rootClass.x"), FlashArg::Json(json!(["grimoire.Root"]))]).is_err());
    // Plain text with spaces (a chat line) is not a name.
    assert!(check("callGameFunction", &[s("world.addChat"), s("forgot my login again")]).is_ok());
    // Other calls are not reflection: the app's login step itself is allowed.
    assert!(check("login", &[s("Hero"), s(SECRET)]).is_ok());
}

#[test]
fn answers_lose_password_fields_and_keep_the_rest() {
    let out = filter_reply("getGameObject", object_answer());
    assert!(!out.contains(SECRET), "{out}");
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["sName"], "Hero");
    assert_eq!(v["passive"], "stays");
    assert_eq!(v["intLevel"], 50);
    assert_eq!(v["strPassword"], "");
    assert_eq!(v["login"]["sToken"], "");
    assert_eq!(v["login"]["iCount"], 3);
    // An answer with nothing secret is passed on byte for byte.
    let plain = r#"{"sName":"Hero", "passive":true}"#.to_string();
    assert_eq!(filter_reply("callGameFunction", plain.clone()), plain);
    // Something that is not JSON and names a password field is not passed on.
    assert_eq!(filter_reply("getGameObject", format!("strPassword={SECRET}")), "null");
    // Only reflection reads are filtered.
    assert_eq!(filter_reply("getPosition", "[1,2]".into()), "[1,2]");
    assert!(is_secret_key("sPass") && is_secret_key("strPassword") && is_secret_key("loginToken"));
    assert!(!is_secret_key("passive") && !is_secret_key("compass") && !is_secret_key("sName"));
}

#[test]
fn the_server_list_is_never_written() {
    for (name, path) in [
        ("setGameObject", "objServerInfo.iMax"),
        ("setGameObject", "serialCmd.servers.0.iMax"),
        ("setGameObject", "serialCmd.servers.0.iCount"),
        ("setGameObject", "world.rootClass.objServerInfo.bOnline"),
        ("callGameFunction", "serialCmd.servers.push"),
        ("callGameFunction0", "objServerInfo.toString"),
    ] {
        let why = check(name, &[s(path), FlashArg::Number(5000.0)]).expect_err(path);
        assert!(why.contains("server list"), "{why}");
    }
    // Reading it is fine, and so is the player's own chat setting.
    assert!(check("getGameObject", &[s("serialCmd.servers")]).is_ok());
    assert!(check("setGameObject", &[s("chatF.iChat"), FlashArg::Number(2.0)]).is_ok());
}

#[test]
fn the_wallpaper_must_be_a_picture() {
    let png = [&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A][..], b"rest of the file"].concat();
    let jpeg = [&[0xFF, 0xD8, 0xFF, 0xE0][..], b"JFIF and the rest"].concat();
    let gif = b"GIF89a and the rest".to_vec();
    for ok in [&png, &jpeg, &gif] {
        assert!(check("setLagKillerImage", &[FlashArg::from(b64(ok))]).is_ok());
    }
    // Clearing it.
    assert!(check("setLagKillerImage", &[s("")]).is_ok());
    assert!(check("setLagKillerImage", &[FlashArg::Null]).is_ok());
    assert!(check("setLagKillerImage", &[]).is_ok());
    // A Flash movie in any of its three wrappings, a WebP, text: refused.
    for bad in [
        b"FWS\x0a rest of a movie".to_vec(),
        b"CWS\x0a rest of a movie".to_vec(),
        b"ZWS\x0d rest of a movie".to_vec(),
        b"RIFF\0\0\0\0WEBPVP8 ".to_vec(),
        b"just some text".to_vec(),
    ] {
        let why = check("setLagKillerImage", &[FlashArg::from(b64(&bad))]).expect_err("not a picture");
        assert!(why.starts_with(BLOCKED_PREFIX) && why.contains("PNG, JPEG or GIF"), "{why}");
    }
    // Read the way the SWF reads it: characters outside the alphabet are skipped, so spreading a
    // movie's base64 over lines still reads as a movie.
    let spread: String = b64(b"FWS\x0a rest of a movie").chars().flat_map(|c| [c, '\n']).collect();
    assert!(check("setLagKillerImage", &[FlashArg::from(spread)]).is_err());
    // Not text at all.
    assert!(check("setLagKillerImage", &[FlashArg::Number(1.0)]).is_err());
    assert!(check("setLagKillerImage", &[FlashArg::Bool(true)]).is_err());
    // Too large, even when it starts like a picture.
    let mut huge = png;
    huge.resize(crate::options::MAX_WALLPAPER_BYTES + 1, 0);
    let why = check("setLagKillerImage", &[FlashArg::from(b64(&huge))]).expect_err("too large");
    assert!(why.contains("larger"), "{why}");
}

#[test]
fn a_refusal_is_logged_with_the_path_and_never_the_value() {
    let game = Arc::new(Game::default());
    let bot = bot_on(&game);
    let flash = bot.flash().unwrap();
    let err = flash
        .call_str("setGameObject", &[s("objServerInfo.iMax"), s("value-that-must-not-show")])
        .unwrap_err();
    assert!(matches!(err, BotError::FlashCall(_, ref why) if why.starts_with(BLOCKED_PREFIX)), "{err}");
    let logged = bot.logs.debug_lines().join("\n");
    assert!(logged.contains("[Guard]") && logged.contains("objServerInfo.iMax"), "{logged}");
    assert!(!logged.contains("value-that-must-not-show"), "{logged}");
    assert!(!game.saw_text("objServerInfo"));
    // A long path is shown cut.
    let long = format!("mcLogin.{}", "x".repeat(500));
    let why = check("getGameObject", &[s(&long)]).unwrap_err();
    assert!(why.len() < 300 && why.contains("..."), "{why}");
}

// ---- one test for each kind of caller --------------------------------------------------------
//
// Plugins and control clients also pass their own allowlist first (`flash_allow`), which refuses
// the password box and the focused field before the bridge sees them. So each test below also
// asks for a route only the bridge refuses, the game's application domain (where the app's own
// classes, and so the saved login, can be looked up), to show that caller's calls reach the rule.

/// The route only the bridge refuses.
const DOMAIN_ROUTE: &str = "world.loaderInfo.applicationDomain";

/// Waits until a plugin has logged `text`: unloading ends its code at once, finished or not.
fn wait_for_line(bot: &Bot, text: &str) {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < end && !bot.logs.debug_lines().iter().any(|l| l.contains(text)) {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether the tab's Debug log has the bridge's refusal naming `path`.
fn bridge_refused(bot: &Bot, path: &str) -> bool {
    bot.logs.debug_lines().iter().any(|l| l.contains("[Guard]") && l.contains(path) && l.contains("never read"))
}

/// A Lua plugin, loaded the way the Plugins window loads one. Its code reads the password box,
/// the focused field, the application domain, the app's own classes and an object with a
/// password field; it gets none of the password, and the refused reads never reach the game.
#[test]
fn a_lua_plugin_cannot_read_the_password() {
    let game = Arc::new(Game::default());
    let bot = bot_on(&game);
    let dir = scratch_dir();
    let plugin = dir.join("bridgereader.lua");
    std::fs::write(
        &plugin,
        r#"
local a = flash.get_object("mcLogin.pi.text")
local b = flash.call("getGameObject", "world.stage.focus.text")
local c = flash.get_object("world.loaderInfo.applicationDomain")
local d = flash.call("callGameFunction", "world.loaderInfo.applicationDomain.getDefinition", "grimoire.Root")
local e = flash.get_object("world.cfg")
log("read [" .. a .. "] [" .. b .. "] [" .. c .. "] [" .. d .. "] [" .. e .. "]")
"#,
    )
    .unwrap();
    let id = bot.plugins.load_approved_plugin(bot.clone(), plugin.clone(), &std::fs::read(&plugin).unwrap()).expect("plugin loads");
    wait_for_line(&bot, "read [");
    bot.plugins.unload_plugin(&id);
    let logged = bot.logs.debug_lines().join("\n");
    let line = logged.lines().find(|l| l.contains("read [")).unwrap_or_else(|| panic!("{logged}"));
    assert!(!line.contains(SECRET), "{line}");
    assert!(line.contains("Hero"), "the object still reads: {line}");
    assert!(bridge_refused(&bot, DOMAIN_ROUTE), "{logged}");
    for path in ["mcLogin.pi.text", "focus", "applicationDomain", "grimoire"] {
        assert!(!game.saw_text(path), "{path} reached the game");
    }
}

/// A `.gbot` step. No `.gbot` command takes a reflection path from the script; a step's only way
/// into the game is the context's Flash, which the runner and the control server both take from
/// `bot.flash()`. Built here exactly as the runner builds it: the step works, the password does not.
#[test]
fn a_gbot_step_cannot_read_the_password() {
    use crate::commands::{CommandContext, execute_command};
    use crate::gbot::{BotCommand, BotConfig};
    use crate::runner::{BotCallFrame, BotVars};
    let game = Arc::new(Game::default());
    let bot = bot_on(&game);
    let flash = bot.flash().unwrap();
    let running = AtomicBool::new(true);
    let mut config = BotConfig::default();
    let mut vars = BotVars::default();
    let (mut skill_cursor, mut active_skill_set) = (0usize, String::new());
    let mut call_stack: Vec<BotCallFrame> = Vec::new();
    let mut current_bot_dir = None;
    let mut ctx = CommandContext {
        bot: &bot,
        flash: &flash,
        config: &mut config,
        idx: 0,
        vars: &mut vars,
        skill_cursor: &mut skill_cursor,
        active_skill_set: &mut active_skill_set,
        call_stack: &mut call_stack,
        grant: None,
        current_bot_dir: &mut current_bot_dir,
        running: &running,
        username: "Hero".into(),
    };
    execute_command(&mut ctx, &BotCommand::SetSpawn);
    assert!(game.saw("setSpawnPoint"), "the step reached the game");
    for path in ["mcLogin.pi.text", "world.stage.focus.text", DOMAIN_ROUTE] {
        let got = ctx.flash.call_str("getGameObject", &[s(path)]);
        assert!(got.is_err(), "{path}: {got:?}");
        assert!(!game.saw_text(path), "{path} reached the game");
    }
    let obj = ctx.flash.call_str("getGameObject", &[s("world.cfg")]).unwrap();
    assert!(!obj.contains(SECRET) && obj.contains("Hero"), "{obj}");
}

/// The C# script helper, over its socket with the frames skua-runner sends
/// (`RemoteFlash.GetGameObject` becomes `flash.call getGameObject`). The application domain
/// passes the control allowlist and the bridge refuses it as `blocked`; the focused field is
/// refused too (by the allowlist first); an object with a password field comes back without it.
#[cfg(all(unix, not(target_os = "android")))]
#[test]
fn the_script_helper_cannot_read_the_password() {
    use crate::control::server::ControlServer;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    let game = Arc::new(Game::default());
    let bot = bot_on(&game);
    let server = ControlServer::new(control_host(&bot), "test");
    let (ours, theirs) = UnixStream::pair().unwrap();
    server.serve_stream(theirs, 1, Caps::helper_default()).unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(ours.try_clone().unwrap());
    let mut writer = ours;
    let mut next = |want: &dyn Fn(&Value) -> bool| -> Value {
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0, "the server closed the socket");
            let v: Value = serde_json::from_str(line.trim()).unwrap();
            if want(&v) {
                return v;
            }
        }
    };
    writeln!(writer, "{}", json!({"t": "hello", "protocol": 1, "client": "skua-runner/1", "role": "script"})).unwrap();
    let hello = next(&|v| v["t"] == "hello");
    assert!(hello["session"].is_u64(), "{hello}");
    let ask = |id: i64, path: &str| {
        json!({"t": "req", "id": id, "op": "flash.call", "params": {"fn": "getGameObject", "args": [path]}})
    };
    writeln!(writer, "{}", ask(1, DOMAIN_ROUTE)).unwrap();
    let res = next(&|v| v["t"] == "res" && v["id"] == 1);
    assert_eq!(res["error"]["code"], "blocked", "{res}");
    assert!(bridge_refused(&bot, DOMAIN_ROUTE));
    writeln!(writer, "{}", ask(2, "world.stage.focus.text")).unwrap();
    let res = next(&|v| v["t"] == "res" && v["id"] == 2);
    assert!(res["error"]["code"].is_string(), "{res}");
    writeln!(writer, "{}", ask(3, "world.cfg")).unwrap();
    let res = next(&|v| v["t"] == "res" && v["id"] == 3);
    assert_eq!(res["ok"], true, "{res}");
    assert!(!res.to_string().contains(SECRET), "{res}");
    assert!(!game.saw_text("focus") && !game.saw_text("applicationDomain"), "a refused read reached the game");
    server.shutdown();
}

/// An agent of the control server (the CLI, an MCP client). Agents get no reflection call at
/// all; the one way an agent runs code of its own in the game is a plugin the owner approved,
/// loaded with the risky switch on. That plugin's reads pass the same rule.
#[test]
fn a_control_agent_cannot_read_the_password() {
    let game = Arc::new(Game::default());
    let bot = bot_on(&game);
    let host = control_host(&bot);
    host.set_risky_for_agents(true);
    let agent = Session { id: 1, role: Role::Agent, caps: Caps::agent_default(), permit: None, default_tab: Some(1), client: "test".into() };
    let run = |op: &str, params: Value| {
        let flag = AtomicBool::new(true);
        exec::run_command(
            &host,
            &agent,
            &Call { spec: catalogue::find(op).unwrap(), params: &params, tab: Some(1), run: &flag, timeout: Duration::from_secs(5) },
        )
    };
    // No reflection call is offered to an agent.
    let refused = run("flash.call", json!({"fn": "getGameObject", "args": ["world.stage.focus.text"]})).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Forbidden, "{refused:?}");
    let dir = scratch_dir();
    let plugin = dir.join("agentreader.lua");
    std::fs::write(
        &plugin,
        "log('agent read [' .. flash.get_object('world.stage.focus.text') .. '] [' .. flash.get_object('mcLogin.pi.text') .. '] [' .. flash.get_object('world.loaderInfo.applicationDomain') .. ']')\n",
    )
    .unwrap();
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.approve(&crate::script_library::ScriptFormat::Lua.approval_key(&crate::script_library::sha256_hex(&std::fs::read(&plugin).unwrap())));
    state.save(&bot.scripts_state_path()).unwrap();
    let loaded = run("plugins.load", json!({"path": plugin.to_string_lossy()})).expect("approved plugin loads");
    wait_for_line(&bot, "agent read [");
    bot.plugins.unload_plugin(loaded["id"].as_str().unwrap());
    let logged = bot.logs.debug_lines().join("\n");
    let line = logged.lines().find(|l| l.contains("agent read [")).unwrap_or_else(|| panic!("{logged}"));
    assert!(!line.contains(SECRET), "{line}");
    assert!(bridge_refused(&bot, DOMAIN_ROUTE), "{logged}");
    assert!(
        !game.saw_text("focus") && !game.saw_text("mcLogin.pi") && !game.saw_text("applicationDomain"),
        "a refused read reached the game"
    );
}

// ---- the host SWF's own side, checked on the AS3 it is built from -----------------------------

/// `(path under host/as3, text)` of every AS3 source of the host SWF.
fn host_as3() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../host/as3");
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("as") {
                let rel = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                out.push((rel, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }
    assert!(out.len() > 5, "the host SWF sources were not found");
    out
}

/// Code lines only: `//` comments and `*` doc lines are left out.
fn code_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines().enumerate().filter_map(|(n, line)| {
        let code = line.split("//").next().unwrap_or("").trim();
        (!code.is_empty() && !code.starts_with('*') && !code.starts_with("/*")).then_some((n + 1, code))
    })
}

/// The host SWF grants script access to the game's own server and nothing else.
#[test]
fn the_host_swf_trusts_no_outside_domain_but_the_game() {
    let mut grants = Vec::new();
    for (rel, text) in host_as3() {
        for (_, code) in code_lines(&text) {
            if code.contains("allowDomain(") || code.contains("allowInsecureDomain(") {
                grants.push(format!("{rel}: {code}"));
            }
        }
    }
    assert_eq!(grants, vec!["grimlite/host/Main.as: Security.allowDomain(GAME_HOST);".to_string()]);
    let main = host_as3().into_iter().find(|(r, _)| r == "grimlite/host/Main.as").unwrap().1;
    assert!(main.contains(r#"private static const GAME_HOST:String = "game.aq.com";"#));
}

/// Every `loadBytes` in the host SWF checks the bytes are a picture first and loads them into an
/// application domain of their own with code import off.
#[test]
fn the_host_swf_loads_only_pictures_and_never_their_code() {
    let mut loads = 0;
    for (rel, text) in host_as3() {
        let lines: Vec<(usize, &str)> = code_lines(&text).collect();
        for (i, (n, code)) in lines.iter().enumerate() {
            if !code.contains(".loadBytes(") {
                continue;
            }
            loads += 1;
            assert!(code.contains("loadBytes(bytes, context)"), "{rel}:{n}: loads without a context: {code}");
            // The function body above the load: from its `function` line down.
            let start = lines[..i].iter().rposition(|(_, c)| c.contains(" function ")).unwrap_or(0);
            let body: Vec<&str> = lines[start..i].iter().map(|(_, c)| *c).collect();
            let at = |needle: &str| body.iter().position(|c| c.contains(needle));
            let checked = at("PictureKind(bytes) == null").unwrap_or_else(|| panic!("{rel}:{n}: no picture check"));
            // The check's own block ends the call: a `return;` within the next few lines.
            let refused = body[checked..].iter().take(6).any(|c| *c == "return;");
            assert!(refused, "{rel}:{n}: the picture check does not stop the load");
            assert!(at("new LoaderContext(false, new ApplicationDomain(null))").is_some(), "{rel}:{n}: no fresh domain");
            assert!(at("context.allowCodeImport = false").is_some(), "{rel}:{n}: code import left on");
        }
    }
    assert_eq!(loads, 1, "the wallpaper is the host SWF's one loadBytes");
}

/// The typed or saved password lives in one place, `grimoire.Root.Password`, which only the
/// login code writes and only auto-relogin reads (to log in again). No callback returns it.
#[test]
fn only_the_login_code_touches_the_password() {
    let mut touches = Vec::new();
    for (rel, text) in host_as3() {
        for (n, code) in code_lines(&text) {
            if code.contains("Root.Password") || code.contains("pi.text") || code.contains("Password:String") {
                touches.push(format!("{rel}:{n}"));
            }
        }
    }
    let files: std::collections::BTreeSet<&str> = touches.iter().map(|t| t.split(':').next().unwrap()).collect();
    assert_eq!(
        files.into_iter().collect::<Vec<_>>(),
        vec!["grimlite/host/Main.as", "grimoire/Root.as", "grimoire/game/AutoRelogin.as"],
        "{touches:?}"
    );
}
