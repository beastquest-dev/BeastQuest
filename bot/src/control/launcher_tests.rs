//! Launcher tests with a fake helper: `/bin/sh` speaking the control protocol on descriptor 3.
//! No .NET, no game, no network; every folder is a fresh temp folder.

use super::*;
use crate::control::exec::ControlHost;
use crate::host::{BotError, FlashArg, FlashHost};
use crate::state::PlayerSnapshot;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::AtomicU64;
use crate::control::events::{BotEvent, EventKind};

/// The fake helper. `$1` is the mode; the launcher's own arguments follow (`$2` is the script).
const FAKE: &str = r#"
mode="$1"
send() { printf '%s\n' "$1" >&3; }
cache=; compile_only=; prev=
for a in "$@"; do
  [ "$prev" = --cache-dir ] && cache="$a"
  [ "$a" = --compile-only ] && compile_only=1
  prev="$a"
done
if [ -n "$compile_only" ]; then
  # The warm-up step: no host connection, writes the cache, runs no script code.
  if [ -e /dev/fd/3 ]; then echo "compile-only had fd 3" >&2; exit 9; fi
  echo compiled > "$cache/entry.dll" || exit 9
  exit 0
fi
if [ "$mode" = noconn ]; then
  echo "Could not start: the .NET runtime 11 was not found" >&2
  exit 3
fi
send '{"t":"hello","protocol":1,"client":"fake-helper/1","role":"script"}'
IFS= read -r hello <&3
echo "hello: $hello"
case "$*" in *"--rest-below 50"*) echo "rests below 50";; esac
case "$mode" in
  farm|sleeper)
    send '{"t":"note","op":"script.status","params":{"state":"running","name":"FrogFarm.cs"}}'
    echo "farm up" >&2
    [ "$mode" = sleeper ] && echo "@@bq-sleep 2500"
    while IFS= read -r line <&3; do
      case "$line" in *'"t":"stop"'*) exit 5;; esac
    done
    exit 3;;
  building)
    echo "farm up" >&2
    while IFS= read -r line <&3; do
      case "$line" in *'"t":"stop"'*) exit 5;; esac
    done
    exit 3;;
  env)
    echo "keys: $(env | cut -d= -f1 | sort | tr '\n' ' ')"
    echo "home: $HOME"
    echo "folder: $(pwd)"
    for f in /dev/fd/*; do echo "listed $f"; done
    # A stat of /dev/fd/N (no redirection, so the shell opens nothing of its own).
    f=4; while [ $f -lt 1024 ]; do if [ -e "/dev/fd/$f" ]; then echo "open fd $f"; fi; f=$((f+1)); done
    if [ -e /dev/fd/3 ]; then echo "fd 3 is there"; fi
    shift; for a in "$@"; do echo "arg: $a"; done
    exit 0;;
  whitelist)
    send '{"t":"req","id":1,"op":"drops.script_filter","params":{"keep":["Diamond of Nulgath","[Quest Item]"],"reject_others":true}}'
    IFS= read -r res <&3; echo "whitelist: $res"
    send '{"t":"req","id":2,"op":"drops.script_filter","params":{"reject_others":true}}'
    IFS= read -r res <&3; echo "throw-all: $res"
    echo "whitelist set"
    sleep 30;;
  state)
    send '{"t":"req","id":1,"op":"state","params":{"sections":["player"]}}'
    IFS= read -r res <&3
    case "$res" in *'"ok":true'*) echo "state ok";; *) echo "state failed";; esac
    case "$res" in *'"username":"Hero"'*) echo "state has the username";; esac
    send '{"t":"req","id":2,"op":"flash.call","params":{"fn":"getGameObject","args":["world.myAvatar.objData.strEmail"]}}'
    IFS= read -r res <&3; echo "read-2: $res"
    exit 0;;
  says)
    send '{"t":"note","op":"script.status","params":{"state":"running","name":"FrogFarm.cs"}}'
    echo "Joining frogzard as Hero with password=hunter2" >&2
    while IFS= read -r line <&3; do
      case "$line" in *'"t":"stop"'*) exit 5;; esac
    done
    exit 3;;
  coop)
    while IFS= read -r line <&3; do
      case "$line" in *'"t":"stop"'*) echo "got stop"; exit 5;; esac
    done
    exit 3;;
  chatty)
    echo "Farming Frogzard Tongue 3/5" >&2
    send '{"t":"note","op":"log","params":{"level":"info","text":"Farming Frogzard Tongue 3/5"}}'
    send '{"t":"req","id":1,"op":"tabs.list"}'
    IFS= read -r res <&3
    exit 0;;
  probe)
    secret="${HOME%/skua-runner/*}/saved_accounts.json"
    if IFS= read -r x < "$secret"; then echo "read accounts: yes $x"; else echo "read accounts: no"; fi
    if IFS= read -r x < "$2"; then echo "read script: yes"; else echo "read script: no"; fi
    port=; sock=
    while IFS= read -r l; do
      case "$l" in port=*) port="${l#port=}";; sock=*) sock="${l#sock=}";; esac
    done < "$2"
    if (echo hi > "/dev/tcp/127.0.0.1/$port") 2>/dev/null; then echo "tcp: yes"; else echo "tcp: no"; fi
    if echo hi | /usr/bin/nc -w 1 -U "$sock" 2>/dev/null; then echo "unix: yes"; else echo "unix: no"; fi
    if /bin/ls / > /dev/null 2>&1; then echo "exec: yes"; else echo "exec: no"; fi
    if (echo x > "$HOME/written") 2>/dev/null; then echo "write home: yes"; else echo "write home: no"; fi
    if [ -d "$cache" ]; then echo "cache given: yes"; fi
    if (echo x > "$cache/planted.dll") 2>/dev/null; then echo "write cache: yes"; else echo "write cache: no"; fi
    data="${HOME%/home}/data"
    if [ -e "$data/cache/scripts/planted.dll" ]; then echo "old cache: kept"; else echo "old cache: gone"; fi
    if (echo x > "$data/options.json") 2>/dev/null; then echo "write data: yes"; else echo "write data: no"; fi
    if (mkdir -p "$data/cache/scripts" && echo x > "$data/cache/scripts/planted.dll") 2>/dev/null; then echo "plant cache: yes"; else echo "plant cache: no"; fi
    echo "probe done"
    exit 0;;
  readonce)
    # What the helper compiles: its script argument and the include under its scripts root.
    script="$2"; root="$4"
    IFS= read -r first < "$script"; echo "script says: $first"
    IFS= read -r core < "$root/CoreBots.cs"; echo "include says: $core"
    if (echo x >> "$root/CoreBots.cs") 2>/dev/null; then echo "include writable: yes"; else echo "include writable: no"; fi
    exit 0;;
  takeover)
    # A script that writes its own .gbot (no preview, no approval) and starts it.
    printf '%s' '{"$type":"Grimoire.Botting.Configuration, Grimoire","Author":"x","Commands":{"$values":[{"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":60000}]}}' > "$HOME/own.gbot"
    send "{\"t\":\"req\",\"id\":1,\"op\":\"bot.load\",\"params\":{\"path\":\"$HOME/own.gbot\"}}"
    IFS= read -r res <&3; echo "load: $(printf '%s' "$res" | cut -c1-160)"
    send '{"t":"req","id":2,"op":"bot.start","params":{}}'
    IFS= read -r res <&3; echo "start: $(printf '%s' "$res" | cut -c1-160)"
    # The window shows another tab: a screenshot would be that tab, not this helper's.
    send '{"t":"req","id":3,"op":"screenshot","params":{}}'
    IFS= read -r res <&3; echo "shot: $(printf '%s' "$res" | cut -c1-160)"
    exit 0;;
  escape)
    exec /usr/bin/perl -e 'if (setpgrp(0, getpgrp(getppid()))) { print STDERR "escaped\n" } else { print STDERR "setpgrp refused\n" } require POSIX; print STDERR (POSIX::setsid() == -1 ? "setsid refused\n" : "setsid worked\n"); sleep 1 while 1';;
  descend)
    set -m
    /bin/sleep 300 &
    echo "child $!"
    while :; do /bin/sleep 1; done;;
  stubborn)
    while :; do sleep 1; done;;
  crash)
    kill -SEGV $$;;
  compile)
    echo "$2(12,5): error CS0103: The name 'Foo' does not exist in the current context"
    echo "/lib/CoreBots.cs(3,1): warning CS0168: The variable 'e' is declared but never used"
    exit 2;;
  longfail)
    # More output than is shown, then the error, then the lines a failed run still prints.
    i=0; while [ $i -lt 450 ]; do echo "[warn] line $i" >&2; i=$((i+1)); done
    echo "[error] script failed: FormatException: bad number for password=hunter2" >&2
    i=0; while [ $i -lt 80 ]; do echo "[warn] after $i" >&2; i=$((i+1)); done
    exit 1;;
  burst)
    i=0
    while [ $i -lt 200 ]; do
      send "{\"t\":\"req\",\"id\":$i,\"op\":\"state\",\"params\":{\"sections\":[\"player\"]}}"
      i=$((i+1))
    done
    n=0
    while [ $n -lt 200 ] && IFS= read -r line <&3; do n=$((n+1)); done
    echo "answers: $n"
    exit 0;;
esac
"#;

struct FakeGame;

impl FlashHost for FakeGame {
    fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, BotError> {
        Ok(match name {
            "getGameObject" => r#"{"strUsername":"Hero","strEmail":"owner@example.com"}"#.into(),
            _ => String::new(),
        })
    }
}

/// The fake helper as a sandboxed command: the shell and the few tools the modes use may run
/// (and fork); nothing else, so `/bin/ls` stands in for "any other program".
fn fake_command(mode: &str) -> HelperCommand {
    let tools = [
        "/bin/sh", "/bin/bash", "/bin/sleep", "/bin/mkdir", "/usr/bin/env", "/usr/bin/cut", "/usr/bin/sort", "/usr/bin/tr",
        "/usr/bin/perl", "/usr/bin/perl5.34", "/usr/bin/nc",
    ];
    HelperCommand {
        program: PathBuf::from("/bin/sh"),
        args: vec![OsString::from("-c"), OsString::from(FAKE), OsString::from("fake"), OsString::from(mode)],
        env: Vec::new(),
        exec_allow: tools.iter().map(PathBuf::from).filter(|p| p.exists()).collect(),
        read_allow: vec![PathBuf::from("/Library/Perl")],
        allow_fork: true,
    }
}

fn scratch(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "bq-launch-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn bot(logged_in: bool) -> Arc<Bot> {
    let bot = Bot::new();
    bot.set_host(Arc::new(FakeGame));
    bot.state.update_player(PlayerSnapshot {
        logged_in,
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

struct Fixture {
    dir: PathBuf,
    bot: Arc<Bot>,
    registry: Arc<TabRegistry>,
    host: Arc<ControlHost>,
    server: Arc<ControlServer>,
    launcher: Arc<HelperLauncher>,
    script: PathBuf,
}

impl Fixture {
    fn new(mode: &str) -> Self {
        Self::with(mode, Duration::from_millis(600), true)
    }

    fn with(mode: &str, grace: Duration, logged_in: bool) -> Self {
        Self::timed(mode, grace, logged_in, RestartTimes::default())
    }

    fn timed(mode: &str, grace: Duration, logged_in: bool, restart: RestartTimes) -> Self {
        let dir = scratch(mode);
        let repo = dir.join("library/skua-cs/repo");
        std::fs::create_dir_all(repo.join("Farm")).unwrap();
        std::fs::write(repo.join(skua::CORE_FILE), "public class CoreBots {}\n").unwrap();
        let script = repo.join("Farm/FrogFarm.cs");
        // Bytes of its own: a take-back is kept by hash for the whole process, so one test's
        // take-back must not reach the runs of the others.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let copy = NEXT.fetch_add(1, Ordering::Relaxed);
        let text = format!("//cs_include Scripts/CoreBots.cs\npublic class FrogFarm {{}}\n// test copy {copy}\n");
        std::fs::write(&script, text).unwrap();

        let bot = bot(logged_in);
        let registry = Arc::new(TabRegistry::default());
        registry.register(1, &bot);
        let host = Arc::new(ControlHost::new(
            registry.clone(),
            dir.join("library"),
            dir.join("scripts-state.json"),
        ));
        let server = ControlServer::new(host.clone(), "test");
        let mode = mode.to_string();
        let config = LauncherConfig {
            resolve: Arc::new(move || Ok(fake_command(&mode))),
            base_dir: dir.join("support/skua-runner"),
            sandbox_exec: PathBuf::from(helper_sandbox::SANDBOX_EXEC),
            library_root: dir.join("library"),
            stop_grace: grace,
            tab_close_grace: grace,
            quit_grace: grace,
            restart,
        };
        let launcher = HelperLauncher::new(&server, config);
        Self {
            host,
            dir,
            bot,
            registry,
            server,
            launcher,
            script,
        }
    }

    /// The approval key of the script as it is now (what the Scripts window approves).
    /// Entries left in the runs' temp root once any compile cache step has finished with them.
    fn tmp_entries_after_cleanup(&self) -> usize {
        let tmp = self.dir.join("support/skua-runner/tmp");
        let t0 = Instant::now();
        loop {
            let n = std::fs::read_dir(&tmp).map_or(0, Iterator::count);
            if n == 0 || t0.elapsed() > Duration::from_secs(5) {
                return n;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn key(&self) -> String {
        skua::cs_approval(&self.script, &self.dir.join("library")).unwrap().key
    }

    fn start(&self, may_trade: bool) -> Result<String, String> {
        let sha = self.key();
        self.launcher.start(
            &self.bot,
            &SkuaStart {
                path: self.script.clone(),
                sha256: sha,
                may_trade, relogin: false, hold_back: Rights::NONE, rest_below: None,
            },
        )
    }

    fn status(&self) -> SkuaRunStatus {
        self.launcher.status(&self.bot).expect("a run")
    }

    /// Waits for the run to end; returns how long that took.
    fn wait_done(&self, limit: Duration) -> Duration {
        let t0 = Instant::now();
        while self.status().running {
            assert!(t0.elapsed() < limit, "helper still running after {limit:?}: {:?}", self.status().lines);
            std::thread::sleep(Duration::from_millis(10));
        }
        t0.elapsed()
    }

    fn wait_line(&self, needle: &str, limit: Duration) {
        let t0 = Instant::now();
        while !self.status().lines.iter().any(|l| l.contains(needle)) {
            assert!(t0.elapsed() < limit, "no line with {needle:?}: {:?}", self.status().lines);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn lines(&self) -> String {
        self.status().lines.join("\n")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.launcher.shutdown();
        self.server.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn options_have_no_control_connection_and_only_set_can_write() {
    let f = Fixture::new("options");
    let base = f.dir.join("support/skua-runner");
    let dirs = HelperDirs::prepare(&base, 0, &f.key(), "Farm/FrogFarm.cs", None).unwrap();
    let command = fake_command("options");
    let options = dirs.options.canonicalize().unwrap().display().to_string();
    for write in [false, true] {
        let values = skua::OptionValues::new();
        let cmd = dirs.options_command(&f.launcher, &command, &f.script,
            &base.join("cache"), write.then_some(&values)).unwrap();
        let args: Vec<_> = cmd.get_args().map(|v| v.to_string_lossy()).collect();
        assert!(args.iter().any(|s| s == "--options"));
        assert_eq!(args.iter().any(|s| s == "--set"), write);
        assert!(!args.iter().any(|s| s == "--fd" || s == "--socket"));
        assert!(!cmd.get_envs().any(|(k, _)| k == "BEASTQUEST_CONTROL_FD"));
        let profile = &args[1];
        assert!(profile.contains(&options));
        assert_eq!(profile.lines().any(|l| l.starts_with("(allow file-read* file-write*") && l.contains(&options)), write);
        assert_eq!(profile.lines().any(|l| l.starts_with("(deny file-write*") && l.contains(&options)), !write);
    }
    f.bot.set_scripts_state_path(Some(f.dir.join("state.json")));
    let error = f.launcher.options(&f.bot, &f.script, &f.key(), None).unwrap_err();
    assert!(error.contains("Review"), "{error}");
}

#[test]
fn split_approval_reaches_checked_start_and_a_late_edit_still_blocks() {
    use crate::script_library::{gate, state::ScriptsState};
    let f = Fixture::new("split");
    let root = &f.launcher.config.library_root;
    let other = f.script.with_file_name("Other.cs");
    std::fs::write(&other, "//cs_include Scripts/CoreBots.cs\nclass Other {}").unwrap();
    let mut state = ScriptsState::new_empty();
    state.grant_trade_cs(&skua::cs_approval(&f.script, root).unwrap().record());
    state.approve_cs(&skua::cs_approval(&other, root).unwrap().record());
    let helper = root.join("skua-cs/repo/CoreBots.cs");
    std::fs::write(&helper, "class CoreBots { void M() { Core.ToBank(1); } }").unwrap();
    state.approve_cs(&skua::cs_approval(&other, root).unwrap().record());
    let record = skua::cs_approval(&f.script, root).unwrap().record();
    assert!(state.needs_preview(&record.key));
    let gate::CsCheck::Approved { may_trade, .. } = gate::check_cs(&state, &record) else { panic!() };
    assert!(!may_trade);
    let start = SkuaStart { path: f.script.clone(), sha256: record.key, may_trade, relogin: false, hold_back: Rights::NONE, rest_below: None };
    assert!(f.launcher.checked_start(&f.bot, &start).is_ok());
    std::fs::write(helper, "class CoreBots {}").unwrap();
    assert!(f.launcher.checked_start(&f.bot, &start).is_err());
}

#[test]
fn launch_gives_a_working_connection_a_clean_environment_and_private_folders() {
    let f = Fixture::new("env");
    let msg = f.start(false).unwrap();
    assert!(msg.contains("FrogFarm.cs"), "{msg}");
    f.wait_done(Duration::from_secs(5));
    let lines = f.lines();
    // The hello answer came back over descriptor 3: the script role, tab 1, raw packets but no
    // shop, trade, bank or plugins.
    let hello_line = f.status().lines.iter().find(|l| l.contains("hello: ")).cloned().expect(&lines);
    let hello: Value = serde_json::from_str(hello_line.split_once("hello: ").unwrap().1).unwrap();
    assert_eq!(hello["role"], "script", "{hello}");
    assert_eq!(hello["tab"], 1);
    let caps: Vec<&str> = hello["caps"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(caps, ["read", "act", "packets.read", "script", "packet.send"]);
    // Only what the launcher set (plus what the shell adds itself) is in the environment.
    let keys = f.status().lines.iter().find(|l| l.contains("keys: ")).cloned().expect(&lines);
    for k in keys.split_once("keys: ").unwrap().1.split_whitespace() {
        assert!(
            [
                "BEASTQUEST_CONTROL_FD", "BEASTQUEST_CONTROL_TAB", "BEASTQUEST_HOST_SANDBOX",
                "DOTNET_CLI_TELEMETRY_OPTOUT", "DOTNET_NOLOGO", "DOTNET_EnableDiagnostics",
                "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "HOME", "LANG", "PATH", "TMPDIR", "PWD", "SHLVL", "_", "OLDPWD",
            ]
            .contains(&k),
            "unexpected environment variable {k}: {keys}"
        );
    }
    let base = f.dir.join("support/skua-runner");
    // data, home and work belong to this script (by the first 16 hex of its approval key).
    let own = base.join("scripts").join(&f.key()[..16]);
    assert!(lines.contains(&format!("home: {}", own.join("home").display())), "{lines}");
    let work = own.join("work").canonicalize().unwrap();
    assert!(lines.contains(&format!("folder: {}", work.display())), "{lines}");
    assert!(!lines.contains("open fd"), "a descriptor other than 3 leaked: {lines}");
    for flag in ["--scripts-root", "--data-dir", "--quiet"] {
        assert!(lines.contains(&format!("Helper: arg: {flag}")), "{lines}");
    }
    // Only AIO Beast asks for rests between fights: a script the player runs is left alone.
    assert!(!lines.contains("--rest-below"), "{lines}");
    // The script it compiles is the staged copy in the run's `src` folder, not the library file.
    let staged = lines.lines().find_map(|l| l.strip_prefix("Helper: arg: ")).unwrap();
    assert!(staged.contains("/tmp/tab1-") && staged.ends_with("/src/Farm/FrogFarm.cs"), "{staged}");
    use std::os::unix::fs::PermissionsExt;
    for d in [base.clone(), base.join("tmp"), base.join("scripts"), own.clone(), own.join("data"), own.join("home"), own.join("work")] {
        let mode = std::fs::metadata(&d).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", d.display());
    }
    // The per-run temp folder is gone afterwards (once the compile cache step is done with it).
    assert_eq!(f.tmp_entries_after_cleanup(), 0);
    assert!(lines.ends_with("Finished."), "{lines}");
    // And the Script log has the same lines.
    assert!(f.bot.logs.script_lines().iter().any(|l| l.contains("[C# FrogFarm.cs] Finished.")));
}

#[test]
fn a_launched_helper_reads_state_and_never_the_email() {
    let f = Fixture::new("state");
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(5));
    let lines = f.lines();
    assert!(lines.contains("state ok") && lines.contains("state has the username"), "{lines}");
    let email_line = f.status().lines.iter().find(|l| l.contains("read-2: ")).cloned().expect(&lines);
    let email: Value = serde_json::from_str(email_line.split_once("read-2: ").unwrap().1).unwrap();
    assert_eq!(email["ok"], true, "{email}");
    assert_eq!(email["value"], "", "{email}");
    assert!(!lines.contains("owner@example.com"), "{lines}");
}

#[test]
fn stop_sends_the_stop_frame_and_a_cooperative_helper_ends() {
    let f = Fixture::with("coop", Duration::from_secs(5), true);
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    // The owner presses Stop in the app.
    f.bot.stop_bot();
    let took = f.wait_done(Duration::from_secs(3));
    assert!(took < Duration::from_secs(2), "took {took:?}");
    let lines = f.lines();
    assert!(lines.contains("got stop"), "{lines}");
    assert!(lines.ends_with("Stopped (Stop was pressed)."), "{lines}");
}

#[test]
fn a_helper_that_ignores_stop_is_killed_after_the_grace_period() {
    let grace = Duration::from_millis(500);
    let f = Fixture::with("stubborn", grace, true);
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    assert!(f.launcher.stop(&f.bot, "test stop"));
    let took = f.wait_done(Duration::from_secs(3));
    assert!(took >= grace && took < grace + Duration::from_millis(700), "took {took:?}");
    let lines = f.lines();
    assert!(lines.contains("did not end within the grace period") && lines.contains("test stop"), "{lines}");
    // Nothing is left running: a second stop finds nothing.
    assert!(!f.launcher.stop(&f.bot, "again"));
}

#[test]
fn a_run_reads_compiling_then_running_then_stopped_with_a_log_of_its_own() {
    let f = Fixture::with("says", Duration::from_secs(5), true);
    f.start(false).unwrap();
    f.wait_line("Joining", Duration::from_secs(5));
    let t0 = Instant::now();
    while f.launcher.report(&f.bot).unwrap().state != SkuaRunState::Running {
        assert!(t0.elapsed() < Duration::from_secs(3), "never read as running");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(f.launcher.report(&f.bot).unwrap().reason, None);
    f.bot.stop_bot();
    f.wait_done(Duration::from_secs(3));
    let report = f.launcher.report(&f.bot).unwrap();
    assert_eq!(report.state, SkuaRunState::Stopped);
    assert_eq!(report.reason.as_deref(), Some("You pressed Stop."));
    assert_eq!(f.launcher.report(&f.bot).unwrap().elapsed, report.elapsed, "the time stops with the run");
    let log = f.launcher.run_log(&f.bot).unwrap().join("\n");
    assert!(log.contains("00:00:0") && log.contains("Joining frogzard as [name]"), "{log}");
    assert!(!log.contains("Hero") && !log.contains("hunter2"), "{log}");

    // The next run starts a log of its own.
    f.start(false).unwrap();
    let next = f.launcher.run_log(&f.bot).unwrap().join("\n");
    assert!(!next.contains("Stopped (Stop was pressed)."), "{next}");
    f.wait_line("Joining", Duration::from_secs(5));
    f.launcher.stop(&f.bot, "test over");
    f.wait_done(Duration::from_secs(3));
}

#[test]
fn a_failed_run_reads_failed_and_its_log_keeps_every_line_and_the_limit() {
    let f = Fixture::new("longfail");
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(10));
    let report = f.launcher.report(&f.bot).unwrap();
    assert_eq!(report.state, SkuaRunState::Failed);
    assert!(report.reason.as_deref().unwrap().contains("Stopped by an error in the script"), "{report:?}");
    assert!(!report.reason.unwrap().contains("hunter2"));
    let log = f.launcher.run_log(&f.bot).unwrap();
    assert!(log.iter().any(|l| l.contains("line 449")) && log.iter().any(|l| l.contains("after 79")), "{}", log.len());
    assert!(!log.iter().any(|l| l.contains("were not shown")));

    let mut full = RunLog::default();
    for i in 0..MAX_RUN_LOG_LINES + 5 {
        full.push(Duration::from_secs(3723), &format!("n{i}"));
    }
    let lines = full.lines();
    assert_eq!(lines.len(), MAX_RUN_LOG_LINES + 1);
    assert_eq!(lines[0], "... 5 earlier lines were dropped.");
    assert_eq!(lines[1], "01:02:03  n5");
}

#[test]
fn only_a_clean_exit_nobody_asked_for_reads_as_finished() {
    assert_eq!(end_state(RunOutcome::Finished, false), SkuaRunState::Finished);
    assert_eq!(end_state(RunOutcome::Finished, true), SkuaRunState::Stopped);
    assert_eq!(end_state(RunOutcome::Error, false), SkuaRunState::Failed);
    assert_eq!(end_state(RunOutcome::StoppedByRule, false), SkuaRunState::Failed);
}

#[test]
fn stop_while_compiling_ends_at_once_as_stopped_by_the_owner() {
    // Never says the script runs and never reads the stop: a helper busy compiling.
    let f = Fixture::with("stubborn", Duration::from_secs(30), true);
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    assert_eq!(f.launcher.report(&f.bot).unwrap().state, SkuaRunState::Compiling);
    f.bot.stop_bot();
    let took = f.wait_done(Duration::from_secs(4));
    assert!(took < COMPILE_STOP_GRACE + Duration::from_millis(700), "took {took:?}");
    let report = f.launcher.report(&f.bot).unwrap();
    assert_eq!(report.state, SkuaRunState::Stopped);
    assert_eq!(report.reason.as_deref(), Some("You pressed Stop."));
}

#[test]
fn a_crashed_helper_is_reported_and_cleaned_up() {
    let f = Fixture::new("crash");
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(5));
    let lines = f.lines();
    assert!(lines.contains("crashed (signal 11)"), "{lines}");
    assert_eq!(f.tmp_entries_after_cleanup(), 0);
    // Its connection is gone and a new run may start.
    let t0 = Instant::now();
    while !f.server.clients().is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(2), "connection left behind");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(f.start(false).is_ok());
}

#[test]
fn a_connected_helpers_output_reaches_the_script_log_once_through_its_notes() {
    let f = Fixture::new("chatty");
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(5));
    // The Scripts window shows the output line.
    assert!(f.lines().contains("Helper: Farming Frogzard Tongue 3/5"), "{}", f.lines());
    // The Script log has it once, from the note, not again from stderr.
    let log = f.bot.logs.script_lines();
    let hits: Vec<&String> = log.iter().filter(|l| l.contains("Farming Frogzard Tongue 3/5")).collect();
    assert_eq!(hits.len(), 1, "{log:?}");
    assert!(!hits[0].contains("Helper:"), "{hits:?}");
    assert!(log.iter().any(|l| l.contains("[C# FrogFarm.cs] Finished.")), "{log:?}");
    assert!(!log.iter().any(|l| l.contains("never connected")), "{log:?}");
}

#[test]
fn a_helper_that_never_connected_has_its_output_in_the_script_log() {
    let f = Fixture::new("noconn");
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(5));
    let log = f.bot.logs.script_lines();
    assert!(log.iter().any(|l| l.contains("never connected")), "{log:?}");
    assert!(
        log.iter().any(|l| l.contains("[C# FrogFarm.cs] Helper: Could not start: the .NET runtime 11 was not found")),
        "{log:?}"
    );
    assert!(log.iter().any(|l| l.contains("lost its connection")), "{log:?}");
    assert!(f.lines().contains("Could not start"), "{}", f.lines());
}

#[test]
fn compile_errors_name_the_file_and_line() {
    let f = Fixture::new("compile");
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(5));
    let lines = f.lines();
    assert!(
        lines.contains("Compile error in FrogFarm.cs line 12: The name 'Foo' does not exist in the current context (CS0103)"),
        "{lines}"
    );
    assert!(!lines.contains("CS0168"), "warnings are not shown: {lines}");
    assert!(
        lines.ends_with("Not run: the script did not compile. Compile error in FrogFarm.cs line 12: The name 'Foo' does not exist in the current context (CS0103)"),
        "{lines}"
    );
}

#[test]
fn closing_the_tab_ends_the_helper() {
    let grace = Duration::from_millis(400);
    let f = Fixture::with("stubborn", grace, true);
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    let status_before = f.status();
    f.registry.remove(1);
    // The tab is gone from the registry, so read the run directly.
    let t0 = Instant::now();
    while f.launcher.any_running() {
        assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", status_before.lines);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(t0.elapsed() < grace + Duration::from_millis(700), "took {:?}", t0.elapsed());
}

#[test]
fn quitting_ends_every_helper_within_the_quit_grace() {
    let grace = Duration::from_millis(400);
    let f = Fixture::with("stubborn", grace, true);
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    let t0 = Instant::now();
    f.launcher.shutdown();
    assert!(!f.launcher.any_running());
    assert!(t0.elapsed() < grace + Duration::from_millis(700), "took {:?}", t0.elapsed());
    assert!(f.lines().contains("BeastQuest is closing"), "{}", f.lines());
}

/// A watcher thread that hangs never gets to end its helper, so closing does it from outside.
#[test]
fn quitting_ends_a_helper_whose_watcher_hangs() {
    let f = Fixture::with("stubborn", Duration::from_millis(300), true);
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    let pid = helper_pid(&f);
    let proc = f.launcher.runs.lock().get(&1).expect("a run").current();
    // The watcher takes this lock at every look, so it is stuck from here on.
    let why = proc.why.lock();
    std::thread::sleep(POLL * 4);
    f.launcher.shutdown();
    // Killed but not reaped (its watcher still hangs), so it is a zombie by now.
    // This looks without reaping; a helper that still runs leaves `si_pid` at 0.
    let gone = || {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        let got = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) };
        got != 0 || unsafe { info.si_pid() } == pid
    };
    let end = Instant::now() + Duration::from_secs(2);
    while !gone() && Instant::now() < end {
        std::thread::sleep(POLL);
    }
    assert!(gone(), "the helper still runs");
    drop(why);
}

/// Another client can end a run, but not make it look like the owner's own Stop.
#[test]
fn a_client_cannot_pass_its_stop_off_as_the_owners() {
    let f = Fixture::new("coop");
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    let (mut c, _permit, _) = permitted(&f, false);
    let (code, why) = answer(&mut c, 1, "script.stop", json!({"reason": "Stop was pressed"}));
    assert_eq!(code, "", "{why}");
    f.wait_done(Duration::from_secs(5));
    let run = f.launcher.runs.lock().get(&1).expect("a run").clone();
    let shown = run.ended.lock().clone().expect("it ended").1;
    assert_ne!(shown, "You pressed Stop.");
}

#[test]
fn a_very_long_stop_reason_is_cut_before_it_is_kept() {
    let f = Fixture::new("coop");
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    let run = f.launcher.runs.lock().get(&1).expect("a run").clone();
    f.bot.request_script_stop(&"long ".repeat(50_000));
    let kept = run.stop_reason.lock().clone().expect("a reason");
    assert!(kept.chars().count() <= MAX_LINE_CHARS + 1, "{} characters", kept.chars().count());
    f.wait_done(Duration::from_secs(5));
}

/// A Stop while the helper is still starting reaches it as soon as it connects.
#[test]
fn a_stop_before_the_helper_connects_is_not_lost() {
    let f = Fixture::new("env");
    let connect = |signals| {
        let (ours, theirs) = UnixStream::pair().unwrap();
        f.server.serve_stream_watched(theirs, 1, Caps::helper_default(), None, Some(signals)).unwrap();
        let mut c = Client { r: BufReader::new(ours.try_clone().unwrap()), w: ours };
        c.send(json!({"t":"hello","protocol":1,"client":"late-test","role":"script"}));
        c.recv_where(Duration::from_secs(2), |v| v["t"] == "hello").unwrap();
        c
    };
    let early = f.server.new_signals(1);
    let other_tab = f.server.new_signals(2);
    f.bot.request_script_stop("Stop was pressed");
    let stop = connect(early).recv_where(Duration::from_secs(2), |v| v["t"] == "stop").expect("a stop");
    assert_eq!(stop["reason"], "Stop was pressed");
    assert!(other_tab.stop.lock().is_none());
    // A helper launched afterwards is not told of the old stop.
    assert!(f.server.new_signals(1).stop.lock().is_none());
}

#[test]
fn nothing_starts_once_beastquest_is_closing() {
    let f = Fixture::new("env");
    f.launcher.shutdown();
    let err = f.start(false).unwrap_err();
    assert!(err.contains("BeastQuest is closing"), "{err}");
    assert!(!f.launcher.any_running());
}

#[test]
fn a_bot_started_while_a_script_compiles_keeps_the_helper_from_starting() {
    let f = Fixture::new("env");
    let raw = r#"{"$type":"Grimoire.Botting.Configuration, Grimoire","Commands":{"$values":[
        {"$type":"Grimoire.Botting.Commands.Misc.CmdDelay, Grimoire","Delay":60000}]}}"#;
    let approvals = f.dir.join("bot-state.json");
    let mut state = crate::script_library::state::ScriptsState::new_empty();
    state.approve(&crate::script_library::risk::analyze_gbot_text(raw).approval_key);
    state.save(&approvals).unwrap();
    let bot = f.bot.clone();
    *f.launcher.hook.lock() = Some(Arc::new(move |_: &HelperLauncher, at: &'static str| {
        if at == "before_start" {
            bot.set_scripts_state_path(Some(approvals.clone()));
            bot.load_gbot_str("wait.gbot", raw).unwrap();
            bot.try_start_bot_from(RunOrigin::Owner).unwrap();
        }
    }));
    let err = f.start(false).unwrap_err();
    assert!(err.contains("a bot is running on this tab"), "{err}");
    assert!(!f.launcher.any_running(), "a helper was started beside the bot");
    f.bot.runner.stop();
}

#[test]
fn starts_are_refused_in_plain_words() {
    // Not logged in.
    let f = Fixture::with("env", Duration::from_millis(300), false);
    assert!(f.start(false).unwrap_err().contains("log in first"));
    // The file changed since it was approved.
    let f = Fixture::new("env");
    let err = f
        .launcher
        .start(&f.bot, &SkuaStart { path: f.script.clone(), sha256: "0".repeat(64), may_trade: false, relogin: false, hold_back: Rights::NONE, rest_below: None })
        .unwrap_err();
    assert!(err.contains("changed since you approved it"), "{err}");
    // A second script on the same tab.
    let f = Fixture::with("stubborn", Duration::from_millis(300), true);
    f.start(false).unwrap();
    assert!(f.start(false).unwrap_err().contains("already running"));
    // A bot of another tab is not this launcher's to start.
    let stranger = bot(true);
    let err = f
        .launcher
        .start(&stranger, &SkuaStart { path: f.script.clone(), sha256: String::new(), may_trade: false, relogin: false, hold_back: Rights::NONE, rest_below: None })
        .unwrap_err();
    assert!(err.contains("not ready"), "{err}");
    // The helper missing: the probe's words reach the owner.
    let mut f2 = Fixture::new("env");
    let launcher = HelperLauncher::new(
        &f2.server,
        LauncherConfig {
            resolve: Arc::new(|| Err(".NET is not installed (no dotnet program found).".into())),
            ..f2.launcher.config.clone()
        },
    );
    f2.launcher = launcher;
    assert!(f2.start(false).unwrap_err().contains(".NET is not installed"));
    assert!(f2.bot.logs.script_lines().iter().any(|l| l.contains(".NET is not installed")));
}

#[test]
fn trade_needs_the_grant() {
    let f = Fixture::new("env");
    f.start(true).unwrap();
    f.wait_done(Duration::from_secs(5));
    let lines = f.lines();
    let hello_line = f.status().lines.iter().find(|l| l.contains("hello: ")).cloned().expect(&lines);
    let hello: Value = serde_json::from_str(hello_line.split_once("hello: ").unwrap().1).unwrap();
    let caps: Vec<&str> = hello["caps"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(caps, ["read", "act", "packets.read", "script", "shop", "trade", "bank", "packet.send"]);
    assert!(!caps.contains(&"plugins"));
    assert!(lines.contains("may buy, sell and use the bank"), "{lines}");
}

fn caps_of(f: &Fixture) -> Vec<String> {
    let line = f.status().lines.iter().find(|l| l.contains("hello: ")).cloned().unwrap_or_else(|| panic!("{}", f.lines()));
    let hello: Value = serde_json::from_str(line.split_once("hello: ").unwrap().1).unwrap();
    hello["caps"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect()
}

/// Starts the fixture's script without some rights, for as long as `still` says so.
fn start_without(f: &Fixture, may_trade: bool, hold_back: Rights, still: &dyn Fn() -> bool) -> Result<String, String> {
    let start = SkuaStart { path: f.script.clone(), sha256: f.key(), may_trade, relogin: false, hold_back, rest_below: None };
    f.launcher.start_wanted(&f.bot, &start, RunOrigin::Owner, still)
}

#[test]
fn a_run_goes_without_the_rights_it_was_started_without() {
    let all = crate::aio::run::HELD_BACK;
    // Even a script the owner lets trade.
    let f = Fixture::new("env");
    start_without(&f, true, all, &|| true).unwrap();
    f.wait_done(Duration::from_secs(5));
    assert_eq!(caps_of(&f), ["read", "act", "packets.read", "script"]);
    assert!(f.lines().contains("may not buy, sell, use the bank or send raw game messages"), "{}", f.lines());

    // It only takes away: a right the owner never gave is not handed out, and the rest stay.
    let f = Fixture::new("env");
    start_without(&f, true, Rights::of(&[Right::Bank]), &|| true).unwrap();
    f.wait_done(Duration::from_secs(5));
    assert_eq!(caps_of(&f), ["read", "act", "packets.read", "script", "shop", "trade", "packet.send"]);
    assert_eq!(helper_caps(false, Rights::of(&[Right::Bank])), helper_caps(false, Rights::NONE));
}

#[test]
fn a_message_a_run_may_not_send_is_named_once_in_the_log_and_never_shown() {
    let f = Fixture::new("env");
    let approved = skua::cs_approval(&f.script, &f.dir.join("library")).unwrap().record();
    let start = SkuaStart { path: f.script.clone(), sha256: approved.key.clone(), may_trade: false, relogin: false, hold_back: Rights::NONE, rest_below: None };
    let connect = |permit| {
        let (ours, theirs) = UnixStream::pair().unwrap();
        f.server.serve_stream_watched(theirs, 1, Caps::helper_default(), permit, None).unwrap();
        let mut c = Client { r: BufReader::new(ours.try_clone().unwrap()), w: ours };
        c.send(json!({"t":"hello","protocol":1,"client":"late-test","role":"script"}));
        c.recv_where(Duration::from_secs(2), |v| v["t"] == "hello").unwrap();
        c
    };
    let refused = |c: &mut Client, id: i64, packet: &str| {
        c.send(json!({"t":"req","id":id,"op":"packet.send","params":{"packet":packet}}));
        let answer = c.recv_where(Duration::from_secs(2), |v| v["id"] == id).unwrap();
        assert_eq!(answer["error"]["code"], "forbidden", "{answer}");
    };
    let noted = || -> Vec<String> {
        f.bot.logs.script_lines().into_iter().filter(|l| l.contains("Not sent in this run")).collect()
    };
    // A connection that belongs to no run is refused the same way and logs nothing.
    refused(&mut connect(None), 1, "%xt%zm%buyItem%1%");
    assert!(noted().is_empty());

    let mut c = connect(Some(cs_permit(&f.bot, permit::ticket(), 1, &start, &approved).unwrap()));
    refused(&mut c, 1, "%xt%zm%buyItem%1%SECRET%");
    refused(&mut c, 2, "%xt%zm%buyItem%1%OTHERSECRET%");
    refused(&mut c, 3, "SECRET without a name");
    refused(&mut c, 4, &format!("%xt%zm%{}%SECRET%", "SECRET".repeat(20)));
    let lines = noted();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("Not sent in this run: buyItem"), "{lines:?}");
    assert!(lines[1].contains("a message without a clear name"), "{lines:?}");
    for id in 5..45 {
        refused(&mut c, id, &format!("%xt%zm%name{id}%SECRET%"));
    }
    assert_eq!(noted().len(), 20);
    assert!(!f.bot.logs.script_lines().join(" ").contains("SECRET"));
    // Another run has its own list.
    let mut c = connect(Some(cs_permit(&f.bot, permit::ticket(), 2, &start, &approved).unwrap()));
    refused(&mut c, 1, "%xt%zm%buyItem%1%");
    assert_eq!(noted().len(), 21);
}

#[test]
fn a_script_the_owner_starts_keeps_the_rights_it_always_had() {
    for may_trade in [false, true] {
        let mut before = Caps::helper_default().with(Cap::PacketSend);
        if may_trade {
            before = before.with(Cap::Shop).with(Cap::Trade).with(Cap::Bank);
        }
        assert_eq!(helper_caps(may_trade, Rights::NONE), before);
        let f = Fixture::new("env");
        f.start(may_trade).unwrap();
        f.wait_done(Duration::from_secs(5));
        let caps = caps_of(&f);
        assert!(caps.iter().any(|c| c == "packet.send"), "{caps:?}");
        assert_eq!(caps.iter().any(|c| c == "trade"), may_trade, "{caps:?}");
    }
}

#[test]
fn a_stop_while_the_start_is_prepared_wins() {
    // Before the helper starts: no process at all.
    let f = Fixture::with("stubborn", Duration::from_millis(300), true);
    let reached = Arc::new(Mutex::new(Vec::new()));
    let seen = reached.clone();
    *f.launcher.hook.lock() = Some(Arc::new(move |_: &HelperLauncher, at: &'static str| seen.lock().push(at)));
    let err = start_without(&f, false, Rights::NONE, &|| false).unwrap_err();
    assert!(err.contains("not started"), "{err}");
    assert!(!reached.lock().contains(&"registering"), "a process was started");
    assert!(!f.launcher.any_running());

    // Between the start of the process and the moment a stop can find it.
    let f = Fixture::with("stubborn", Duration::from_millis(300), true);
    let stopped = Arc::new(AtomicBool::new(false));
    let set = stopped.clone();
    *f.launcher.hook.lock() = Some(Arc::new(move |_: &HelperLauncher, at: &'static str| {
        if at == "registering" {
            set.store(true, Ordering::Release);
        }
    }));
    let _ = start_without(&f, false, Rights::NONE, &|| !stopped.load(Ordering::Acquire));
    f.wait_done(Duration::from_secs(5));
    assert_eq!(f.launcher.report(&f.bot).unwrap().state, SkuaRunState::Stopped);
}

#[test]
fn a_request_burst_does_not_block_the_window_thread() {
    let f = Fixture::new("burst");
    f.start(false).unwrap();
    // While the helper floods the server, the calls the window makes stay instant.
    let mut worst = Duration::ZERO;
    let t0 = Instant::now();
    while f.status().running && t0.elapsed() < Duration::from_secs(5) {
        let t = Instant::now();
        let _ = f.launcher.status(&f.bot);
        let _ = f.bot.player_snapshot();
        f.registry.set_active(1);
        worst = worst.max(t.elapsed());
        std::thread::sleep(Duration::from_millis(1));
    }
    f.wait_done(Duration::from_secs(5));
    assert!(f.lines().contains("answers: 200"), "{}", f.lines());
    assert!(worst < Duration::from_millis(20), "a window-side call took {worst:?}");
}

// ------------------------------------------------------------------ the tab pin

struct Client {
    r: BufReader<UnixStream>,
    w: UnixStream,
}

impl Client {
    fn send(&mut self, v: Value) {
        writeln!(self.w, "{v}").unwrap();
    }

    fn recv_where(&mut self, timeout: Duration, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            let left = end.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
            let _ = self.w.set_read_timeout(Some(left));
            let mut line = String::new();
            match self.r.read_line(&mut line) {
                Ok(0) | Err(_) => return None,
                Ok(_) => {
                    let v: Value = serde_json::from_str(line.trim()).unwrap();
                    if pred(&v) {
                        return Some(v);
                    }
                }
            }
        }
        None
    }

    fn res(&mut self, id: i64) -> Value {
        self.recv_where(Duration::from_secs(3), |v| v["t"] == "res" && v["id"] == id)
            .unwrap_or_else(|| panic!("no answer to {id}"))
    }
}

#[test]
fn a_launched_helper_is_held_to_its_own_tab() {
    let f = Fixture::new("env");
    let other = bot(true);
    f.registry.register(2, &other);
    // A helper connection for tab 1, as `launch_helper` makes it.
    let (ours, theirs) = UnixStream::pair().unwrap();
    f.server.serve_stream(theirs, 1, Caps::helper_default()).unwrap();
    let mut c = Client {
        r: BufReader::new(ours.try_clone().unwrap()),
        w: ours,
    };
    c.send(json!({"t":"hello","protocol":1,"client":"pin-test","role":"script"}));
    let hello = c.recv_where(Duration::from_secs(2), |v| v["t"] == "hello").unwrap();
    assert_eq!(hello["tab"], 1);

    // Every command and read aimed at tab 2 is refused before it runs.
    for (id, op, params) in [
        (1, "state", json!({})),
        (2, "map.jump", json!({"cell": "Enter"})),
        (3, "flash.call", json!({"fn": "isLoggedIn"})),
        (4, "script.stop", json!({})),
        (5, "wait.for", json!({"until": {"alive": true}})),
    ] {
        c.send(json!({"t":"req","id":id,"op":op,"params":params,"tab":2}));
        let r = c.res(id);
        assert_eq!(r["error"]["code"], "forbidden", "{op}: {r}");
    }
    // Switching the shown tab is refused, even to its own.
    c.send(json!({"t":"req","id":6,"op":"tabs.select","params":{"tab":1}}));
    assert_eq!(c.res(6)["error"]["code"], "forbidden");
    // The tab list (other tabs, other characters) is refused.
    c.send(json!({"t":"req","id":7,"op":"tabs.list"}));
    let tabs = c.res(7);
    assert_eq!(tabs["ok"], false, "{tabs}");
    // Subscribing to another tab's events is refused; its own tab works.
    c.send(json!({"t":"req","id":8,"op":"events.subscribe","params":{"events":["*"],"tabs":[2]}}));
    assert_eq!(c.res(8)["error"]["code"], "forbidden");
    c.send(json!({"t":"req","id":9,"op":"events.subscribe","params":{"events":["*"]}}));
    assert_eq!(c.res(9)["ok"], true);
    // Its own tab still answers (no tab named, or tab 1 named).
    c.send(json!({"t":"req","id":10,"op":"state","params":{"sections":["player"]},"tab":1}));
    assert_eq!(c.res(10)["ok"], true);
    // Only tab 1's events arrive: a kill on tab 2 is not seen, a kill on tab 1 is.
    for (b, id) in [(&other, 7), (&f.bot, 3)] {
        b.state.monsters.write().push(crate::game::state::RoomMonster {
            mon_map_id: id,
            name: "Slime".into(),
            ..Default::default()
        });
    }
    other.capture.process(br#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"7":{"intHP":0}}}}}"#, false);
    f.bot.capture.process(br#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","m":{"3":{"intHP":0}}}}}"#, false);
    let ev = c.recv_where(Duration::from_secs(2), |v| v["t"] == "event").expect("an event");
    assert_eq!(ev["tab"], 1, "{ev}");
    assert_eq!(ev["data"]["mon_map_id"], 3, "{ev}");
    assert!(c.recv_where(Duration::from_millis(300), |v| v["t"] == "event").is_none());

    // Closing its tab sends it a stop.
    f.registry.remove(1);
    let stop = c.recv_where(Duration::from_secs(2), |v| v["t"] == "stop").expect("stop on tab close");
    assert_eq!(stop["tab"], 1);
}

#[test]
fn output_lines_and_exit_codes_read_in_plain_words() {
    assert_eq!(plain_output_line("   "), None);
    assert_eq!(
        plain_output_line("/a/b/Core Bots.cs(7,2): error CS1002: ; expected").as_deref(),
        Some("Compile error in Core Bots.cs line 7: ; expected (CS1002)")
    );
    assert_eq!(plain_output_line("/a/X.cs(1,1): warning CS0105: dup"), None);
    let pw = plain_output_line("login password=hunter2").unwrap();
    assert!(!pw.contains("hunter2"), "{pw}");
    // A line shaped like a compile error is cut too.
    let ce = plain_output_line("x.cs(1,1): error CS0001: password=hunter2").unwrap();
    assert!(ce.starts_with("Compile error in x.cs line 1") && !ce.contains("hunter2"), "{ce}");
    let long = "x".repeat(5000);
    assert!(plain_output_line(&long).unwrap().chars().count() <= MAX_LINE_CHARS + 3);
    let code = |c: i32| ExitStatus::from_raw(c << 8);
    assert_eq!(describe_exit(Some(code(0)), false, None), "Finished.");
    assert!(describe_exit(Some(code(5)), false, Some("Stop was pressed")).contains("Stop was pressed"));
    assert!(describe_exit(Some(code(7)), false, None).contains("network guard"));
    assert!(describe_exit(Some(code(3)), false, None).contains("lost its connection"));
    assert!(describe_exit(Some(ExitStatus::from_raw(9)), true, Some("x")).contains("grace period"));
    assert!(describe_exit(Some(ExitStatus::from_raw(11)), false, None).contains("crashed (signal 11)"));
}

/// Bytes of `x` with no newline, then `tail`, made on the fly (nothing held in memory).
struct Endless {
    left: usize,
    tail: &'static [u8],
}

impl Read for Endless {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.left > 0 {
            let n = out.len().min(self.left);
            out[..n].fill(b'x');
            self.left -= n;
            return Ok(n);
        }
        let n = out.len().min(self.tail.len());
        out[..n].copy_from_slice(&self.tail[..n]);
        self.tail = &self.tail[n..];
        Ok(n)
    }
}

fn max_rss_bytes() -> u64 {
    // SAFETY: getrusage only fills the struct it is given.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    // macOS reports bytes.
    u.ru_maxrss as u64
}

#[test]
fn an_endless_line_is_skipped_without_holding_it() {
    const SIZE: usize = 400 * 1024 * 1024;
    let before = max_rss_bytes();
    let mut lines = Vec::new();
    read_bounded_lines(Endless { left: SIZE, tail: b"\nnext line\n" }, |l| lines.push(l));
    let grown = max_rss_bytes().saturating_sub(before);
    assert_eq!(lines.len(), 2, "{:?}", lines.iter().map(String::len).collect::<Vec<_>>());
    assert_eq!(lines[0].len(), MAX_LINE_BYTES as usize);
    assert_eq!(lines[1], "next line\n");
    assert!(grown < 64 * 1024 * 1024, "reading grew the process by {} MB", grown / (1024 * 1024));
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn helper_pid(f: &Fixture) -> i32 {
    f.launcher.runs.lock().get(&1).expect("a run").current().pid
}

#[test]
fn a_helper_that_leaves_its_process_group_is_still_ended_and_cut_off() {
    let grace = Duration::from_millis(400);
    let f = Fixture::with("escape", grace, true);
    f.start(false).unwrap();
    // The sandbox refuses both ways out of the process group.
    f.wait_line("setsid ", Duration::from_secs(5));
    let lines = f.lines();
    assert!(lines.contains("setpgrp refused") && lines.contains("setsid refused"), "{lines}");
    let pid = helper_pid(&f);
    assert!(f.launcher.stop(&f.bot, "test stop"));
    let t0 = Instant::now();
    while alive(pid) && t0.elapsed() < grace + Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let escaped_alive = alive(pid);
    if escaped_alive {
        // Don't leave it behind when the check fails.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(!escaped_alive, "the helper left its group and survived Stop");
    f.wait_done(Duration::from_secs(3));
    let t0 = Instant::now();
    while !f.server.clients().is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(2), "its connection was left open");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_helpers_own_children_are_ended_with_it() {
    let grace = Duration::from_millis(400);
    let f = Fixture::with("descend", grace, true);
    f.start(false).unwrap();
    f.wait_line("Helper: child ", Duration::from_secs(5));
    let child: i32 = f
        .lines()
        .lines()
        .find_map(|l| l.strip_prefix("Helper: child "))
        .and_then(|n| n.trim().parse().ok())
        .expect("a child pid");
    // Let the launcher see the child before it is stopped.
    std::thread::sleep(Duration::from_millis(200));
    assert!(f.launcher.stop(&f.bot, "test stop"));
    f.wait_done(Duration::from_secs(3));
    let t0 = Instant::now();
    while alive(child) && t0.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let left = alive(child);
    if left {
        unsafe { libc::kill(child, libc::SIGKILL) };
    }
    assert!(!left, "the helper's child (its own process group) outlived Stop");
}

#[test]
fn the_sandbox_keeps_a_helper_from_secrets_sockets_and_programs() {
    use std::net::TcpListener;
    use std::os::unix::net::UnixListener;
    let f = Fixture::new("probe");
    // A stand-in for the saved accounts, next to the helper's folders in the support folder.
    std::fs::create_dir_all(f.dir.join("support")).unwrap();
    std::fs::write(f.dir.join("support/saved_accounts.json"), "hunter2-plain\n").unwrap();
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    tcp.set_nonblocking(true).unwrap();
    let sock = f.dir.join("s.sock");
    let unix = UnixListener::bind(&sock).unwrap();
    unix.set_nonblocking(true).unwrap();
    std::fs::write(
        &f.script,
        format!("public class FrogFarm {{}}\nport={}\nsock={}\n", tcp.local_addr().unwrap().port(), sock.display()),
    )
    .unwrap();
    // A compiled script planted in the helper's cache by an earlier run.
    let own = f.dir.join("support/skua-runner/scripts").join(&f.key()[..16]);
    std::fs::create_dir_all(own.join("data/cache/scripts")).unwrap();
    std::fs::write(own.join("data/cache/scripts/planted.dll"), "x").unwrap();
    // A compile cache the app filled for this approval earlier.
    let cache = f.dir.join("support/skua-runner/cache").join(f.key());
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("entry.dll"), "compiled").unwrap();
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(10));
    let lines = f.lines();
    assert!(lines.contains("Helper: probe done"), "{lines}");
    assert!(lines.contains("Helper: old cache: gone"), "{lines}");
    assert!(lines.contains("Helper: write data: yes"), "{lines}");
    assert!(lines.contains("Helper: plant cache: no"), "{lines}");
    // The app's compile cache for this approval is given, read only.
    assert!(lines.contains("Helper: cache given: yes"), "{lines}");
    assert!(lines.contains("Helper: write cache: no"), "{lines}");
    // It can read its script and write its own folders...
    assert!(lines.contains("Helper: read script: yes"), "{lines}");
    assert!(lines.contains("Helper: write home: yes"), "{lines}");
    // ...and nothing else.
    assert!(lines.contains("Helper: read accounts: no"), "{lines}");
    assert!(!lines.contains("hunter2"), "{lines}");
    assert!(lines.contains("Helper: tcp: no"), "{lines}");
    assert!(lines.contains("Helper: unix: no"), "{lines}");
    assert!(lines.contains("Helper: exec: no"), "{lines}");
    assert!(tcp.accept().is_err(), "a loopback connection reached the test");
    assert!(unix.accept().is_err(), "a Unix socket connection reached the test");
}

#[test]
fn nothing_starts_without_the_sandbox() {
    let mut f = Fixture::new("env");
    let launcher = HelperLauncher::new(
        &f.server,
        LauncherConfig {
            sandbox_exec: f.dir.join("no-sandbox-exec"),
            ..f.launcher.config.clone()
        },
    );
    f.launcher = launcher;
    let err = f.start(false).unwrap_err();
    assert!(err.contains("sandbox"), "{err}");
    assert!(f.launcher.status(&f.bot).is_none(), "nothing was launched");
}

#[test]
fn stale_temp_folders_are_swept_and_each_script_has_its_own_folders() {
    let f = Fixture::new("env");
    let tmp = f.dir.join("support/skua-runner/tmp");
    std::fs::create_dir_all(tmp.join("tab1-123/deep")).unwrap();
    std::fs::write(tmp.join("leftover"), "x").unwrap();
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(5));
    assert_eq!(f.tmp_entries_after_cleanup(), 0, "stale temp folders were left");

    // Folders are per approval key: another script gets other ones, the same script the same.
    let base = f.dir.join("support/skua-runner");
    let a = HelperDirs::prepare(&base, 1, &"a".repeat(64), "A.cs", Some(&[])).unwrap();
    let b = HelperDirs::prepare(&base, 1, &"b".repeat(64), "B.cs", Some(std::slice::from_ref(&a.run))).unwrap();
    let a2 = HelperDirs::prepare(&base, 2, &"a".repeat(64), "A.cs", Some(std::slice::from_ref(&a.run))).unwrap();
    assert_ne!(a.data, b.data);
    assert_ne!(a.home, b.home);
    assert_ne!(a.work, b.work);
    assert_eq!(a.data, a2.data);
    assert!(a.run.is_dir(), "a live run's folder is kept by the sweep");
    assert!(!b.run.is_dir(), "b's run folder was not live, so a2's prepare swept it");
    assert!(HelperDirs::prepare(&base, 1, "not-a-hash", "A.cs", Some(&[])).is_err());
}

#[test]
fn nothing_else_starts_on_a_tab_while_its_cs_script_runs() {
    let f = Fixture::with("stubborn", Duration::from_millis(300), true);
    skua::install_launcher(Some(f.launcher.clone()));
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    assert!(skua::cs_running(&f.bot));
    // The Bot window, the top bar, hotkeys and the explorer all go through start_bot.
    f.bot.start_bot();
    assert!(!f.bot.runner.is_running());
    assert!(f.bot.logs.script_lines().iter().any(|l| l.contains("Not started: a C# script is running")));
    // bot.start and scripts.run over the control protocol.
    let err = crate::control::exec::refuse_while_cs_runs(&f.bot).unwrap_err();
    assert_eq!(err.code, crate::control::protocol::ErrorCode::Refused);
    // Another tab is not affected.
    assert!(crate::control::exec::refuse_while_cs_runs(&bot(true)).is_ok());
    assert!(f.launcher.stop(&f.bot, "test"));
    f.wait_done(Duration::from_secs(3));
    assert!(crate::control::exec::refuse_while_cs_runs(&f.bot).is_ok());
    skua::install_launcher(None);
}

/// Run the pinned Alpine Story against the in-process fake tab. Neither the
/// normal agent socket nor the owner's approval file participates in this test.
#[test]
#[ignore = "needs an installed app, local companion and the Alpine Story reference"]
fn installed_skua_starts_alpine_on_a_fake_tab() {
    let mut f = Fixture::new("alpine");
    f.bot.runner.runs().set_dir(Some(f.dir.join("runs")));
    let root = PathBuf::from(std::env::var_os("BQ_REAL_LIBRARY").expect("BQ_REAL_LIBRARY"));
    let app = PathBuf::from(std::env::var_os("BQ_REAL_APP").expect("BQ_REAL_APP"));
    let exe = app.join("Contents/MacOS/beastquest");
    assert!(exe.is_file());
    let env = skua::ProbeEnv {
        exe: Some(exe),
        runner_override: None,
        dotnet_override: None,
        path_var: Some("/usr/bin:/bin:/usr/sbin:/sbin".into()),
        ..skua::ProbeEnv::from_process()
    };
    let paths = skua::probe(&env).unwrap();
    let command = paths.helper_command().unwrap();
    let file = root.join("skua-cs/auqw__Scripts/Seasonal/Frostvale/Story/03Alpine.cs");
    let (report, approval) = skua::preview_cs(&file, &root).unwrap();
    assert_eq!(report.blocked_reason(), None);
    // Pin the main file and its include closure at auqw/Scripts 462e1e0.
    assert_eq!(approval.key, "4235676f372f9d227b5c5fbfc88226d86178fd3c2a4b3040b620fe0d49967fd5");
    let config = LauncherConfig {
        resolve: Arc::new(move || Ok(command.clone())),
        base_dir: f.dir.join("companion"),
        library_root: root,
        ..LauncherConfig::app_default()
    };
    f.launcher = HelperLauncher::new(&f.server, config);
    let start = SkuaStart { path: file, may_trade: false, relogin: false, sha256: approval.key, hold_back: Rights::NONE, rest_below: None };
    f.launcher.start(&f.bot, &start).unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    // The real helper runs with --quiet. Its notes arrive over the tab socket.
    let started = || f.bot.logs.script_lines().iter().any(|line| line.contains("Bot Started"));
    while f.status().running && !started() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    if f.status().running {
        f.launcher.stop(&f.bot, "offline test complete");
    }
    f.wait_done(Duration::from_secs(10));
    println!("{}\n{}", paths.helper.display(), f.bot.logs.script_lines().join("\n"));
    assert!(started(), "ScriptMain did not reach Core.SetOptions");
    assert!(!f.launcher.any_running());
}

/// The real helper under BeastQuest's own sandbox profile compiles a real library script.
/// Needs .NET and a helper build (`BEASTQUEST_SKUA_RUNNER`) and a script (`BQ_REAL_CS`), so it
/// only runs by hand: `cargo test -p grimlite_bot --lib real_helper -- --ignored`.
#[test]
#[ignore = "needs .NET, a skua-runner build and a library script"]
fn the_real_helper_compiles_inside_the_sandbox() {
    let script = PathBuf::from(std::env::var("BQ_REAL_CS").expect("BQ_REAL_CS"));
    let library = PathBuf::from(std::env::var("BQ_REAL_LIBRARY").expect("BQ_REAL_LIBRARY"));
    let command = skua::skua_runner_status().and_then(|p| p.helper_command()).unwrap();
    let approval = skua::cs_approval(&script, &library).unwrap();
    let dir = scratch("real");
    let data = dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    // As the launcher does: the approved bytes, staged in a run folder.
    let run_dir = dir.join("run");
    let src = run_dir.join("src");
    let staged = approval.write_snapshot(&src).unwrap();
    // A second copy for the check below, since the compile step removes its run folder.
    let check_src = dir.join("check-src");
    let check_staged = approval.write_snapshot(&check_src).unwrap();
    // The compile step fills the app-owned cache, sandboxed, with the real helper.
    let caches = crate::control::helper_cache::CompileCaches::new(dir.join("cache"));
    caches.prepare().unwrap();
    let t0 = Instant::now();
    caches.fill(crate::control::helper_cache::CompileStep {
        key: approval.key.clone(),
        sandbox_exec: PathBuf::from(helper_sandbox::SANDBOX_EXEC),
        command: command.clone(),
        script: staged,
        src,
        run_dir: run_dir.clone(),
        bot: std::sync::Weak::new(),
    });
    let cache = caches.dir_for(&approval.key);
    while !cache.is_dir() {
        assert!(t0.elapsed() < Duration::from_secs(150), "the compile step did not fill the cache");
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("compile step: {:?}", t0.elapsed());
    while run_dir.exists() {
        assert!(t0.elapsed() < Duration::from_secs(160), "the compile step kept its run folder");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(std::fs::read_dir(&cache).unwrap().count() > 0, "the cache folder is empty");
    // A run's profile: the cache read only.
    let profile = helper_sandbox::profile(&SandboxSpec {
        command: &command,
        read_only: vec![check_src.canonicalize().unwrap(), cache.clone()],
        read_write: vec![data.canonicalize().unwrap()],
        no_write: Vec::new(),
    })
    .unwrap();
    let mut cmd = std::process::Command::new(helper_sandbox::SANDBOX_EXEC);
    cmd.arg("-p")
        .arg(&profile)
        .arg(&command.program)
        .args(&command.args)
        .arg(&check_staged)
        .arg("--scripts-root")
        .arg(&check_src)
        .arg("--cache-dir")
        .arg(&cache)
        .arg("--check");
    super::helper_env(&mut cmd, &data, &data, &command);
    let out = cmd.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    println!("{text}");
    assert!(out.status.success(), "{:?}: {text}", out.status);
    // A later run stages the same files in a folder of its own: the cache filled from the first
    // folder must still be found (asked with --compile-only, which with a read-only cache only
    // succeeds on a hit).
    let mut cmd = std::process::Command::new(helper_sandbox::SANDBOX_EXEC);
    cmd.arg("-p")
        .arg(&profile)
        .arg(&command.program)
        .args(&command.args)
        .arg(&check_staged)
        .arg("--scripts-root")
        .arg(&check_src)
        .arg("--cache-dir")
        .arg(&cache)
        .arg("--compile-only");
    super::helper_env(&mut cmd, &data, &data, &command);
    let out = cmd.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    println!("{text}");
    assert!(text.contains("is in the compile cache"), "{:?}: {text}", out.status);
}

#[test]
fn a_helper_gets_no_descriptor_but_its_own_three_and_the_socket() {
    // A descriptor the app holds without close-on-exec (as a library or a race with another
    // thread's open could leave one).
    let file = std::fs::File::open("/dev/null").unwrap();
    use std::os::fd::AsRawFd;
    // SAFETY: F_DUPFD makes a new descriptor at 300 or above; it starts without close-on-exec.
    let leaky = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 300) };
    assert!(leaky >= 300);
    let f = Fixture::new("env");
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(10));
    // SAFETY: closes only the descriptor made above.
    unsafe { libc::close(leaky) };
    let lines = f.lines();
    assert!(lines.contains("Helper: fd 3 is there"), "the probe sees descriptors: {lines}");
    assert!(!lines.contains("Helper: open fd"), "a descriptor other than 0-3 reached the helper: {lines}");
    for l in lines.lines().filter_map(|l| l.strip_prefix("Helper: listed /dev/fd/")) {
        assert!(["0", "1", "2", "3", "*"].contains(&l.trim()), "the helper sees descriptor {l}: {lines}");
    }
}

/// Records whether the app was asked for a screenshot.
struct WatchedApp {
    shots: AtomicU64,
}

impl crate::control::exec::AppExecutor for WatchedApp {
    fn select_tab(&self, _tab: u64, _timeout: Duration) -> Result<(), crate::control::protocol::ControlError> {
        Ok(())
    }

    fn screenshot(&self, _timeout: Duration) -> Result<Vec<u8>, crate::control::protocol::ControlError> {
        self.shots.fetch_add(1, Ordering::AcqRel);
        Err(crate::control::protocol::ControlError::new(
            crate::control::protocol::ErrorCode::GameError,
            "the window was captured",
        ))
    }
}

fn takeover_run() -> (Fixture, Arc<WatchedApp>, String, String, String) {
    let f = Fixture::new("takeover");
    let other = bot(true);
    f.registry.register(2, &other);
    f.registry.set_active(2);
    let app = Arc::new(WatchedApp { shots: AtomicU64::new(0) });
    f.host.set_app(Some(app.clone()));
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(10));
    let lines = f.lines();
    let field = |name: &str| {
        lines
            .lines()
            .find_map(|l| l.strip_prefix(&format!("Helper: {name}: ")))
            .unwrap_or_else(|| panic!("no {name} line: {lines}"))
            .to_string()
    };
    let (load, start, shot) = (field("load"), field("start"), field("shot"));
    (f, app, load, start, shot)
}

fn refused(res: &str) -> bool {
    res.contains(r#""error":"#) && !res.contains(r#""ok":true"#)
}

/// A script that writes a `.gbot` itself (no preview, no approval) and starts it, through a real
/// launched helper connection: never runs.
#[test]
fn a_launched_helper_cannot_start_a_gbot_it_wrote() {
    let (f, _app, load, start, _shot) = takeover_run();
    assert!(!f.bot.runner.is_running(), "the helper started a bot it wrote: {load} / {start}");
    assert!(refused(&start), "{start}");
}

/// A screenshot is of the window, which shows the active tab: a helper pinned to another tab
/// must not get it (failed on f358e36: the window was captured; fixed in 529234a).
#[test]
fn a_launched_helper_cannot_screenshot_another_tab() {
    let (_f, app, _load, _start, shot) = takeover_run();
    assert!(refused(&shot), "{shot}");
    assert_eq!(app.shots.load(Ordering::Acquire), 0, "the window was captured for a helper of another tab: {shot}");
}

/// The bytes the approval hashed (the script and every include) are the bytes the helper gets:
/// files swapped on disk right after the launcher reads them never reach it.
#[test]
fn the_helper_gets_the_bytes_that_were_approved_not_a_later_swap() {
    use crate::script_library::gate::read_hook;
    let f = Fixture::new("readonce");
    let core = f.script.parent().unwrap().parent().unwrap().join(skua::CORE_FILE);
    std::fs::write(&f.script, "//cs_include Scripts/CoreBots.cs\n// approved farm\n").unwrap();
    std::fs::write(&core, "// approved core\n").unwrap();
    let key = f.key();
    let (s2, c2) = (f.script.clone(), core.clone());
    // Swap both right after the launcher's own read of each.
    read_hook::on_next_read(&std::fs::canonicalize(&f.script).unwrap(), move || {
        std::fs::write(&s2, "// swapped farm\n").unwrap();
    });
    read_hook::on_next_read(&std::fs::canonicalize(&core).unwrap(), move || {
        std::fs::write(&c2, "// swapped core\n").unwrap();
    });
    let msg = f
        .launcher
        .start(&f.bot, &SkuaStart { path: f.script.clone(), sha256: key, may_trade: false, relogin: false, hold_back: Rights::NONE, rest_below: None })
        .unwrap();
    assert!(msg.starts_with("Started"), "{msg}");
    f.wait_done(Duration::from_secs(10));
    let lines = f.lines();
    assert!(lines.contains("Helper: script says: //cs_include Scripts/CoreBots.cs"), "{lines}");
    assert!(lines.contains("Helper: include says: // approved core"), "{lines}");
    assert!(!lines.contains("swapped"), "{lines}");
    assert!(lines.contains("Helper: include writable: no"), "{lines}");
    // The swap did happen on disk.
    assert_eq!(std::fs::read_to_string(&core).unwrap(), "// swapped core\n");
}

/// After a run the app fills the compile cache for that approval in a separate step (sandboxed,
/// no host connection, the cache its only writable folder), so the next run starts from it.
#[test]
fn the_compile_cache_is_filled_after_a_run_by_a_step_of_its_own() {
    let f = Fixture::new("env");
    let cache = f.dir.join("support/skua-runner/cache").join(f.key());
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(10));
    let lines = f.lines();
    // The run itself gets no invariant-culture switch (scripts format numbers per culture).
    assert!(!lines.contains("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT"), "{lines}");
    let t0 = Instant::now();
    while !cache.join("entry.dll").exists() {
        assert!(t0.elapsed() < Duration::from_secs(5), "the cache was not filled: {lines}");
        std::thread::sleep(Duration::from_millis(20));
    }
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&cache).unwrap().permissions().mode() & 0o777, 0o700);
}

#[test]
fn exit_8_means_the_helper_found_no_sandbox() {
    let text = describe_exit(Some(std::os::unix::process::ExitStatusExt::from_raw(8 << 8)), false, None);
    assert!(text.contains("sandbox"), "{text}");
}

/// A script that did not compile gets no compile step (it would fail the same way).
#[test]
fn a_compile_error_leaves_the_compile_cache_empty() {
    let f = Fixture::new("compile");
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(10));
    assert_eq!(f.tmp_entries_after_cleanup(), 0);
    assert!(!f.dir.join("support/skua-runner/cache").join(f.key()).exists());
}

/// A script's "keep these, turn down the rest" list goes through the drop filter (one paced
/// action at a time) as the tab's script filter, and is gone when the run ends.
#[test]
fn a_helper_whitelist_is_the_tabs_script_filter_until_the_run_ends() {
    use crate::drop_filter::FilterSource;
    let f = Fixture::new("whitelist");
    f.start(false).unwrap();
    f.wait_line("whitelist set", Duration::from_secs(5));
    let lines = f.lines();
    // Read as JSON: the order of the keys depends on which crates are built together.
    let answer = |after: &str| -> serde_json::Value {
        let text = lines.split_once(after).unwrap_or_else(|| panic!("no {after} in {lines}")).1;
        serde_json::Deserializer::from_str(text).into_iter().next().expect("an answer").expect("JSON")
    };
    let set = answer("whitelist: ");
    assert_eq!((&set["id"], &set["ok"]), (&serde_json::json!(1), &serde_json::json!(true)), "{lines}");
    // A list that keeps nothing would throw every drop away: refused.
    assert_eq!(answer("throw-all: ")["error"]["code"], "refused", "{lines}");
    let (filter, by) = f.bot.drop_governor.current().expect("a filter in force");
    assert_eq!(by, FilterSource::Script);
    assert_eq!(filter.keep, vec!["Diamond of Nulgath".to_string(), "[Quest Item]".to_string()]);
    assert!(filter.reject_others);
    assert!(f.launcher.stop(&f.bot, "test stop"));
    f.wait_done(Duration::from_secs(10));
    assert!(f.bot.drop_governor.current().is_none(), "the script's filter outlived the run");
}

// ---------------------------------------------------------------- run records

/// Collects the tab's `bot.started` and `bot.stopped` in the order they were sent.
fn run_events(bot: &Arc<Bot>) -> Arc<Mutex<Vec<BotEvent>>> {
    let got = Arc::new(Mutex::new(Vec::new()));
    let sink = got.clone();
    bot.events.subscribe(
        EventKind::BotStarted.bit() | EventKind::BotStopped.bit(),
        Arc::new(move |e: &BotEvent| sink.lock().push(e.clone())),
    );
    got
}

fn wait_events(got: &Mutex<Vec<BotEvent>>, n: usize) -> Vec<BotEvent> {
    let t0 = Instant::now();
    loop {
        {
            // One guard at a time: the lock is not reentrant.
            let seen = got.lock();
            if seen.len() >= n {
                return seen.clone();
            }
            assert!(t0.elapsed() < Duration::from_secs(10), "only {} run events: {:?}", seen.len(), *seen);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn saved_runs(dir: &Path, n: usize) -> Vec<crate::engine::run_record::RunRecord> {
    let store = crate::engine::run_record::RunStore::new(dir.to_path_buf());
    let t0 = Instant::now();
    loop {
        let got = store.recent(1000);
        if got.len() >= n {
            return got;
        }
        assert!(t0.elapsed() < Duration::from_secs(10), "only {} records saved", got.len());
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Every way the helper can end has an outcome, and the record's reason is the line the
/// Scripts window shows.
#[test]
fn every_exit_of_the_helper_has_its_run_outcome() {
    let code = |c: i32| Some(ExitStatus::from_raw(c << 8));
    let sig = |s: i32| Some(ExitStatus::from_raw(s));
    let stop = Some("Stop was pressed");
    let cases = [
        (code(0), false, None, RunOutcome::Finished),
        (code(1), false, None, RunOutcome::Error),
        (code(2), false, None, RunOutcome::Error),
        (code(3), false, None, RunOutcome::Error),
        (code(3), false, stop, RunOutcome::StoppedByOwner),
        (code(4), false, None, RunOutcome::Error),
        (code(5), false, stop, RunOutcome::StoppedByOwner),
        (code(6), false, stop, RunOutcome::StoppedByOwner),
        (code(7), false, None, RunOutcome::StoppedByRule),
        (code(8), false, None, RunOutcome::StoppedByRule),
        (code(42), false, None, RunOutcome::Error),
        (sig(9), true, Some("its tab was closed"), RunOutcome::StoppedByOwner),
        (sig(11), false, None, RunOutcome::Error),
        (None, false, None, RunOutcome::Error),
    ];
    for (status, killed, why, want) in cases {
        let (got, reason) = cs_outcome(status, killed, why);
        assert_eq!(got, want, "{status:?} killed={killed} {why:?}");
        assert_eq!(reason, describe_exit(status, killed, why));
    }
}

#[test]
fn a_failed_script_says_why_in_plain_words() {
    assert_eq!(
        script_failure("Helper: [error] script failed: NotAllowedException: not allowed by BeastQuest: Flash.CallGameFunction(\"world.x\")").unwrap(),
        "Stopped: the script needs a game call BeastQuest does not offer yet (Flash.CallGameFunction(\"world.x\"))."
    );
    assert_eq!(
        script_failure("Helper: [error] script failed: FormatException: bad number").unwrap(),
        "Stopped by an error in the script: bad number (FormatException)"
    );
    assert_eq!(script_failure("Helper: [warn] the bank is not opened"), None);
}

/// Every way a script fails before or while it runs says its own error, not "see the lines above".
#[test]
fn each_kind_of_failure_keeps_its_own_message() {
    let why = |code: i32, lines: &[&str]| {
        let mut failure = Failure::default();
        for line in lines {
            failure.note(&plain_output_line(line).unwrap());
        }
        failure.reason(code)
    };
    assert_eq!(
        why(1, &["[error] could not create the script object: NullReferenceException: no bot yet"]).unwrap(),
        "Not run: the script could not be set up: no bot yet (NullReferenceException)"
    );
    assert_eq!(
        why(1, &["[error] the runner failed: IOException: the options file is damaged"]).unwrap(),
        "Stopped: the script helper itself failed: the options file is damaged (IOException)"
    );
    assert_eq!(
        why(2, &[
            "/x/Farm.cs(12,5): error CS0103: The name 'Foo' does not exist",
            "/x/Farm.cs(14,5): error CS0103: The name 'Bar' does not exist",
        ]).unwrap(),
        "Not run: the script did not compile. Compile error in Farm.cs line 12: The name 'Foo' does not exist (CS0103). 1 more error is in the log."
    );
    // An error with no marker of its own (a missing include, an assembly that would not load).
    assert_eq!(
        why(2, &["[warn] slow", "[error] Could not find CoreBots.cs"]).unwrap(),
        "Not run: the script did not compile. Could not find CoreBots.cs"
    );
    assert_eq!(
        why(1, &["[error] not supported yet: Bot.Wait", "[error] the class would not load"]).unwrap(),
        "The script stopped with an error. Its last error line: the class would not load"
    );
    // The script's own failure wins over an error line that came later.
    assert_eq!(
        why(1, &["[error] script failed: FormatException: bad number", "[error] late"]).unwrap(),
        "Stopped by an error in the script: bad number (FormatException)"
    );
    assert_eq!(why(1, &["[warn] nothing useful"]), None);
    assert_eq!(why(0, &["[error] script failed: FormatException: bad number"]), None);
    for code in [1, 2] {
        assert!(!describe_exit(Some(ExitStatus::from_raw(code << 8)), false, None).contains("above"));
    }
}

/// The error of a script that printed more than the window shows, before and after it, still
/// reaches the run's status and its saved record, with credentials cut.
#[test]
fn a_failure_after_a_flood_of_output_is_still_the_reason() {
    let f = Fixture::new("longfail");
    let runs = f.dir.join("runs");
    f.bot.runner.runs().set_dir(Some(runs.clone()));
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(20));
    let saved = saved_runs(&runs, 1);
    assert_eq!(saved[0].outcome, RunOutcome::Error);
    assert!(saved[0].reason.starts_with("Stopped by an error in the script: bad number"), "{}", saved[0].reason);
    let shown = f.lines();
    assert!(shown.contains("Stopped by an error in the script: bad number"), "{shown}");
    assert!(!shown.contains("hunter2") && !saved[0].reason.contains("hunter2"), "{shown}");
}

/// A C# run is a run like any other: `bot.started` with its id and origin, `bot.stopped` with
/// the outcome its exit says and its totals, and the saved record, even when its tab is gone by
/// the time it ends. The launcher's own begin and end steps, without the macOS sandbox.
#[test]
fn a_cs_run_has_a_record_from_start_to_end() {
    let f = Fixture::new("env");
    let runs = f.dir.join("runs");
    f.bot.runner.runs().set_dir(Some(runs.clone()));
    let got = run_events(&f.bot);
    let key = f.key();
    let start = SkuaStart { path: f.script.clone(), sha256: key.clone(), may_trade: false, relogin: false, hold_back: Rights::NONE, rest_below: None };

    let record = begin_cs_record(&f.bot, cs_run_start(&f.bot, RunOrigin::Queue, &start, &f.launcher.config));
    f.bot.state.add_kill_for_test();
    f.bot.state.add_kill_for_test();
    record.note_death();
    end_cs_record(&RunTab::of(&f.bot), &record, &Arc::downgrade(&f.bot), Some(ExitStatus::from_raw(0)), false, None);
    let ev = wait_events(&got, 2);
    assert_eq!((ev[0].kind, ev[1].kind), (EventKind::BotStarted, EventKind::BotStopped));
    let (started, stopped) = (&ev[0].data, &ev[1].data);
    let id = started["run_id"].as_str().unwrap();
    assert!(crate::engine::run_record::is_run_id(id), "{started}");
    assert_eq!(started["origin"], "queue");
    assert_eq!(started["kind"], "skua_cs");
    assert_eq!(started["name"], "FrogFarm.cs");
    assert_eq!(started["approval"], key[..12]);
    assert_eq!(started["steps"], Value::Null);
    assert_eq!(stopped["run_id"], id);
    assert_eq!(stopped["origin"], "queue");
    assert_eq!(stopped["kind"], "skua_cs");
    assert_eq!(stopped["outcome"], "finished");
    assert_eq!(stopped["reason"], "Finished.");
    assert_eq!(stopped["totals"]["kills"], 2);
    assert_eq!(stopped["totals"]["deaths"], 1);
    let saved = saved_runs(&runs, 1);
    assert_eq!(saved[0].run_id, id);
    assert_eq!(saved[0].outcome, RunOutcome::Finished);

    // Stop noted while it runs wins over what the exit says; the tab may be gone by the end.
    let record = begin_cs_record(&f.bot, cs_run_start(&f.bot, RunOrigin::Owner, &start, &f.launcher.config));
    f.bot.stop_bot();
    end_cs_record(&RunTab::of(&f.bot), &record, &Weak::new(), Some(ExitStatus::from_raw(5 << 8)), false, Some("Stop was pressed"));
    let ev = wait_events(&got, 4);
    assert_eq!(ev[3].data["run_id"], ev[2].data["run_id"]);
    assert_eq!(ev[3].data["outcome"], "stopped_by_owner");
    assert_eq!(ev[3].data["reason"], "Stop was pressed.");

    // A run left open (its helper never reported back) is ended before the next one starts, so
    // its bot.stopped always comes first.
    let open = begin_cs_record(&f.bot, cs_run_start(&f.bot, RunOrigin::Owner, &start, &f.launcher.config));
    let next = begin_cs_record(&f.bot, cs_run_start(&f.bot, RunOrigin::Agent, &start, &f.launcher.config));
    let ev = wait_events(&got, 7);
    let kinds: Vec<EventKind> = ev[4..].iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [EventKind::BotStarted, EventKind::BotStopped, EventKind::BotStarted]);
    assert_eq!(ev[5].data["run_id"], open.run_id.as_str());
    assert_eq!(ev[6].data["run_id"], next.run_id.as_str());
    assert!(open.is_closed() && !next.is_closed());

    // Nothing names the library, the helper's folders or the test folder.
    let text: String = got.lock().iter().map(|e| e.data.to_string()).collect::<Vec<_>>().join("\n");
    let files: String = saved_runs(&runs, 2).iter().map(|r| serde_json::to_string(r).unwrap()).collect();
    for leak in [f.dir.display().to_string(), f.script.display().to_string()] {
        assert!(!text.contains(&leak) && !files.contains(&leak), "{leak} in {text}");
    }
}

/// A refused C# start is recorded as `refused` with who asked and the approval key, with no
/// `bot.started`; asking again and again makes no more records.
#[test]
fn refused_cs_starts_are_recorded_once_with_who_asked() {
    let mut f = Fixture::new("env");
    f.launcher = HelperLauncher::new(
        &f.server,
        LauncherConfig {
            sandbox_exec: f.dir.join("no-sandbox-exec"),
            ..f.launcher.config.clone()
        },
    );
    let runs = f.dir.join("runs");
    f.bot.runner.runs().set_dir(Some(runs.clone()));
    let got = run_events(&f.bot);
    let key = f.key();
    let start = SkuaStart { path: f.script.clone(), sha256: key.clone(), may_trade: false, relogin: false, hold_back: Rights::NONE, rest_below: None };
    for origin in RunOrigin::ALL {
        let err = f.launcher.start_from(&f.bot, &start, *origin).unwrap_err();
        assert!(err.contains("sandbox"), "{err}");
    }
    let ev = wait_events(&got, RunOrigin::ALL.len());
    for (e, origin) in ev.iter().zip(RunOrigin::ALL) {
        assert_eq!(e.kind, EventKind::BotStopped);
        assert_eq!(e.data["outcome"], "refused", "{}", e.data);
        assert_eq!(e.data["origin"], origin.as_str());
        assert_eq!(e.data["kind"], "skua_cs");
        assert_eq!(e.data["name"], "FrogFarm.cs");
        assert_eq!(e.data["approval"], key[..12]);
        assert!(e.data["reason"].as_str().unwrap().contains("sandbox"), "{}", e.data);
        assert!(!e.data.to_string().contains(&f.dir.display().to_string()), "{}", e.data);
    }
    for _ in 0..500 {
        f.launcher.start_from(&f.bot, &start, RunOrigin::Agent).unwrap_err();
    }
    assert_eq!(got.lock().len(), RunOrigin::ALL.len(), "a refusal loop made more events");
    assert_eq!(f.bot.runner.runs().refusals_held(), 500);
    assert_eq!(saved_runs(&runs, RunOrigin::ALL.len()).len(), RunOrigin::ALL.len());

    // Not logged in.
    let f = Fixture::with("env", Duration::from_millis(300), false);
    let got = run_events(&f.bot);
    let err = f.start(false).unwrap_err();
    assert!(err.contains("log in first"), "{err}");
    let ev = wait_events(&got, 1);
    assert_eq!(ev[0].kind, EventKind::BotStopped);
    assert_eq!(ev[0].data["outcome"], "refused");
    assert_eq!(ev[0].data["origin"], "owner");
}

/// The whole path with the fake helper: what the helper did reaches the record.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "needs the macOS sandbox")]
fn a_launched_cs_run_sends_started_and_stopped_with_its_outcome() {
    // It ends by itself.
    let f = Fixture::new("env");
    let got = run_events(&f.bot);
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(5));
    let ev = wait_events(&got, 2);
    assert_eq!((ev[0].kind, ev[1].kind), (EventKind::BotStarted, EventKind::BotStopped));
    assert_eq!(ev[0].data["kind"], "skua_cs");
    assert_eq!(ev[0].data["origin"], "owner");
    assert_eq!(ev[0].data["name"], "FrogFarm.cs");
    assert_eq!(ev[0].data["approval"], f.key()[..12]);
    assert_eq!(ev[1].data["run_id"], ev[0].data["run_id"]);
    assert_eq!(ev[1].data["outcome"], "finished", "{}", ev[1].data);
    assert_eq!(ev[1].data["reason"], "Finished.");

    // The owner stops it; a death in the game meanwhile counts for the run.
    let f = Fixture::with("coop", Duration::from_secs(5), true);
    let got = run_events(&f.bot);
    f.start(false).unwrap();
    f.wait_line("hello: ", Duration::from_secs(5));
    f.bot
        .capture
        .process(br#"{"t":"xt","b":{"r":-1,"o":{"cmd":"ct","p":{"hero":{"intHP":0}}}}}"#, false);
    f.bot.stop_bot();
    f.wait_done(Duration::from_secs(3));
    let ev = wait_events(&got, 2);
    assert_eq!(ev[1].data["outcome"], "stopped_by_owner", "{}", ev[1].data);
    assert_eq!(ev[1].data["reason"], "Stop was pressed.");
    assert_eq!(ev[1].data["totals"]["deaths"], 1, "{}", ev[1].data);

    // It crashes.
    let f = Fixture::new("crash");
    let got = run_events(&f.bot);
    f.start(false).unwrap();
    f.wait_done(Duration::from_secs(5));
    let ev = wait_events(&got, 2);
    assert_eq!(ev[1].data["outcome"], "error");
    assert!(ev[1].data["reason"].as_str().unwrap().contains("crashed (signal 11)"), "{}", ev[1].data);
}

// ---------------------------------------------------------------- bringing a run back

/// A game that can be logged out of and into. Every call is recorded.
struct Server {
    bot: Weak<Bot>,
    /// The character that is there after a login.
    who: Mutex<String>,
    join: Mutex<&'static str>,
    /// What the host answers to `logout` ("true", or a code from `Player.Logout`), and whether
    /// the game leaves.
    logout: Mutex<(&'static str, bool)>,
    calls: Mutex<Vec<String>>,
    /// When set, the AC balance a loaded login shows. Logged out, the game reads 0 and not loaded,
    /// as `StateReader` does.
    coins: Mutex<Option<i64>>,
}

impl Server {
    fn count(&self, name: &str) -> usize {
        self.calls.lock().iter().filter(|c| *c == name).count()
    }

    fn set_logged_in(&self, on: bool) {
        let Some(bot) = self.bot.upgrade() else { return };
        let mut p = bot.player_snapshot();
        p.logged_in = on;
        if on {
            p.username = self.who.lock().clone();
        }
        if let Some(coins) = *self.coins.lock() {
            p.loaded = on;
            p.coins = if on { coins } else { 0 };
        }
        bot.state.update_player(p);
    }

    /// The balance changes in the game while it is logged in and loaded.
    fn set_coins(&self, coins: i64) {
        *self.coins.lock() = Some(coins);
        if let Some(bot) = self.bot.upgrade() {
            bot.state.update_player(PlayerSnapshot { loaded: true, coins, ..bot.player_snapshot() });
        }
    }
}

impl FlashHost for Server {
    fn call(&self, name: &str, _args: &[FlashArg]) -> Result<String, BotError> {
        self.calls.lock().push(name.to_string());
        let logged_in = self.bot.upgrade().is_some_and(|b| b.is_logged_in());
        Ok(match name {
            "logout" => {
                let (answer, leaves) = *self.logout.lock();
                if leaves {
                    self.set_logged_in(false);
                }
                answer.into()
            }
            "connectServer" => {
                let answer = *self.join.lock();
                if answer == "connecting" {
                    self.set_logged_in(true);
                }
                if answer == "refused" {
                    if let Some(b) = self.bot.upgrade() {
                        b.relogin.note_refused();
                    }
                    return Ok("connecting".into());
                }
                answer.into()
            }
            "isLoggedIn" => logged_in.to_string(),
            "isTemporarilyKicked" | "isMapLoading" => "false".into(),
            "relogin" | "areServersLoaded" => "true".into(),
            _ => String::new(),
        })
    }
}

const QUICK: RestartTimes = RestartTimes {
    tick: Duration::from_millis(20),
    window: Duration::from_millis(600),
    long_window: Duration::from_millis(1800),
    waiting_cap: Duration::from_secs(5),
    spacing: Duration::from_secs(600),
    trade_answer: Duration::from_millis(50),
};

/// Never stuck during a test.
const CALM: RestartTimes = RestartTimes { window: Duration::from_secs(600), long_window: Duration::from_secs(600), ..QUICK };

const UP: &str = "Helper: farm up";
const LIMIT: Duration = Duration::from_secs(15);

struct Run2 {
    f: Fixture,
    game: Arc<Server>,
}

impl Run2 {
    fn new(mode: &str, times: RestartTimes) -> Self {
        let f = Fixture::timed(mode, Duration::from_millis(600), true, times);
        let game = Arc::new(Server { bot: Arc::downgrade(&f.bot), who: Mutex::new("Hero".into()), join: Mutex::new("connecting"), logout: Mutex::new(("true", true)), calls: Mutex::default(), coins: Mutex::default() });
        f.bot.set_host(game.clone());
        f.bot.set_scripts_state_path(Some(f.dir.join("scripts-state.json")));
        let r = Self { f, game };
        r.approve(true);
        r
    }

    fn approve(&self, yes: bool) {
        let mut state = crate::script_library::state::ScriptsState::new_empty();
        if yes {
            state.approve_cs(&skua::cs_approval(&self.f.script, &self.f.dir.join("library")).unwrap().record());
        }
        state.save(&self.f.dir.join("scripts-state.json")).unwrap();
    }

    fn start(&self, relogin: bool) {
        let start = SkuaStart { path: self.f.script.clone(), sha256: self.f.key(), may_trade: false, relogin, hold_back: Rights::NONE, rest_below: None };
        self.f.launcher.start(&self.f.bot, &start).unwrap();
        self.ups(1);
    }

    /// Waits for the n-th helper to be up.
    fn ups(&self, n: usize) {
        let t0 = Instant::now();
        while self.f.status().lines.iter().filter(|l| *l == UP).count() < n {
            assert!(t0.elapsed() < LIMIT, "helper {n} never came up: {}", self.f.lines());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Sends a message as the game's own socket would.
    fn game_sends(&self, packet: &str) {
        let _ = self.f.bot.capture.process(packet.as_bytes(), true);
    }

    fn drop_out(&self) {
        self.game.set_logged_in(false);
    }

    fn end(&self) -> String {
        self.f.wait_done(LIMIT);
        self.f.launcher.report(&self.f.bot).unwrap().reason.unwrap()
    }

    fn logins(&self) -> usize {
        self.game.count("relogin")
    }

    fn stop(&self) {
        self.f.launcher.stop(&self.f.bot, "Stop was pressed");
        self.f.wait_done(LIMIT);
    }
}

#[test]
fn with_the_box_off_a_disconnect_ends_the_run_and_nothing_logs_in() {
    let r = Run2::new("farm", CALM);
    r.start(false);
    r.drop_out();
    assert_eq!(r.end(), "The game logged out, so the script stopped.");
    assert_eq!(r.logins(), 0);
}

#[test]
fn with_the_box_on_a_disconnect_logs_in_and_starts_the_same_file_again_as_one_run() {
    let r = Run2::new("farm", CALM);
    let ends = Arc::new(AtomicUsize::new(0));
    let seen = ends.clone();
    r.f.bot.events.subscribe(EventKind::BotStopped.bit(), Arc::new(move |_: &BotEvent| {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    r.start(true);
    // Listed messages change nothing.
    r.game_sends("%xt%zm%moveToCell%1%Enter%Spawn%");
    r.game_sends("%xt%zm%gar%1%0%a1>m:1%wvz%");
    r.drop_out();
    r.ups(2);
    assert_eq!(r.logins(), 1);
    assert!(r.f.lines().contains("Starting the script again from the top (1 of 10)."), "{}", r.f.lines());
    let report = r.f.launcher.report(&r.f.bot).unwrap();
    assert!(matches!(report.state, SkuaRunState::Running | SkuaRunState::StartingAgain(1)), "{report:?}");
    assert!(r.f.status().running);
    assert_eq!(ends.load(Ordering::SeqCst), 0, "one run, not ended between helpers");
    r.stop();
    assert_eq!(ends.load(Ordering::SeqCst), 1);
    assert_eq!(r.logins(), 1);
}

#[test]
fn a_restart_that_lost_its_trading_says_why() {
    use crate::script_library::state::ScriptsState;
    const CHANGED: &str = "Trading is off because an included file changed.";
    const TAKEN_BACK: &str = "Trading is off because its permission was taken back.";
    // What happens to the grant while the script runs, and the one line the restart may add.
    for (what, says) in [("nothing", None), ("file changed", Some(CHANGED)), ("taken back", Some(TAKEN_BACK))] {
        let r = Run2::new("farm", CALM);
        let (root, saved) = (r.f.dir.join("library"), r.f.dir.join("scripts-state.json"));
        let record = || skua::cs_approval(&r.f.script, &root).unwrap().record();
        let change = |edit: &dyn Fn(&mut ScriptsState)| {
            let mut state = ScriptsState::load(&saved).unwrap();
            edit(&mut state);
            state.save(&saved).unwrap();
        };
        change(&|s| s.grant_trade_cs(&record()));
        let start = SkuaStart { path: r.f.script.clone(), sha256: r.f.key(), may_trade: true, relogin: true, hold_back: Rights::NONE, rest_below: None };
        r.f.launcher.start(&r.f.bot, &start).unwrap();
        r.ups(1);
        match what {
            // Approved with another version of the shared file, which is then put back.
            "file changed" => {
                let helper = root.join("skua-cs/repo/CoreBots.cs");
                let before = std::fs::read(&helper).unwrap();
                std::fs::write(&helper, "class CoreBots { int other; }").unwrap();
                change(&|s| s.approve_cs(&record()));
                std::fs::write(&helper, before).unwrap();
            }
            "taken back" => change(&|s| s.revoke_trade_cs(&record())),
            _ => {}
        }
        r.drop_out();
        r.ups(2);
        let lines = r.f.lines();
        assert!(lines.contains("Starting the script again from the top (1 of 10)."), "{what}: {lines}");
        for line in [CHANGED, TAKEN_BACK] {
            assert_eq!(lines.contains(line), says == Some(line), "{what}: {lines}");
        }
        r.stop();
    }
}

#[test]
fn a_restart_goes_without_the_same_rights_again() {
    let r = Run2::new("farm", CALM);
    let start = SkuaStart {
        path: r.f.script.clone(),
        sha256: r.f.key(),
        may_trade: false,
        relogin: true,
        hold_back: crate::aio::run::HELD_BACK,
        rest_below: Some(50),
    };
    r.f.launcher.start(&r.f.bot, &start).unwrap();
    r.ups(1);
    r.drop_out();
    r.ups(2);
    let status = r.f.status();
    let hellos: Vec<Value> = status
        .lines
        .iter()
        .filter_map(|l| l.split_once("hello: "))
        .map(|(_, json)| serde_json::from_str(json).unwrap())
        .collect();
    assert_eq!(hellos.len(), 2, "{}", r.f.lines());
    for hello in hellos {
        assert_eq!(hello["caps"], serde_json::json!(["read", "act", "packets.read", "script"]));
    }
    assert_eq!(status.lines.iter().filter(|l| l.ends_with("rests below 50")).count(), 2, "{}", r.f.lines());
    r.stop();
}

/// The game's own message about the character's HP, during a script and after its restart.
#[test]
fn aio_beast_sees_every_death_in_a_script_once() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    let seen = || crate::aio::run::deaths_seen(&r.f.bot);
    let hp = |hp: i32| {
        let packet = format!(r#"{{"t":"xt","b":{{"r":-1,"o":{{"cmd":"ct","p":{{"hero":{{"intHP":{hp}}}}}}}}}}}"#);
        let _ = r.f.bot.capture.process(packet.as_bytes(), false);
    };
    let wait = |deaths: u32| {
        let t0 = Instant::now();
        while seen() != Some(deaths) {
            assert!(t0.elapsed() < LIMIT, "{:?} deaths, not {deaths}", seen());
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    assert_eq!(seen(), Some(0));
    hp(0);
    wait(1);
    hp(0);
    hp(900);
    hp(0);
    wait(2);
    hp(900);
    r.drop_out();
    r.ups(2);
    assert_eq!(seen(), Some(2));
    hp(0);
    wait(3);
    r.stop();
    assert_eq!(seen(), None);
}

#[test]
fn stop_during_the_login_wait_ends_it_with_no_login_after() {
    let r = Run2::new("farm", CALM);
    *r.game.join.lock() = "full";
    r.start(true);
    r.drop_out();
    r.f.wait_line("Logging in again.", LIMIT);
    r.stop();
    assert_eq!(r.f.launcher.report(&r.f.bot).unwrap().state, SkuaRunState::Stopped);
    let after = r.logins();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.logins(), after);
}

#[test]
fn a_file_changed_since_the_approval_is_not_started_again() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    std::fs::write(&r.f.script, "public class FrogFarm { }\n").unwrap();
    r.drop_out();
    let why = r.end();
    assert!(why.contains("It was not started again") && why.contains("changed since you approved"), "{why}");
    assert_eq!(r.logins(), 0);
}

#[test]
fn a_gold_buy_is_started_again() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    r.game_sends("%xt%zm%buyItem%1%14%55%900%");
    r.drop_out();
    r.ups(2);
    assert_eq!(r.logins(), 1, "{}", r.f.lines());
    r.stop();
}

#[test]
fn an_unknown_message_allows_the_start_over() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    r.game_sends("%xt%zm%fakeDelete%1%5%");
    r.game_sends("%xt%zm%fakeDelete%1%6%");
    std::thread::sleep(Duration::from_millis(200));
    r.drop_out();
    r.ups(2);
    assert_eq!(r.logins(), 1, "{}", r.f.lines());
    r.stop();
}

#[test]
fn a_sale_blocks_the_start_over_in_plain_words() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    r.game_sends("%xt%zm%sellItem%1%14%1%77%");
    r.drop_out();
    let why = r.end();
    assert!(why.contains("it sold an item"), "{why}");
    assert_eq!(r.logins(), 0);
}

#[test]
fn an_ac_priced_buy_blocks_the_start_over_in_plain_words() {
    let r = Run2::new("farm", CALM);
    let mut shop = crate::game::state::ShopInfo::default();
    shop.items.push(crate::game::state::ShopItem { item_id: 14, cost: 100, ac: true, ..Default::default() });
    *r.f.bot.state.shop.write() = Some(shop);
    r.start(true);
    r.game_sends("%xt%zm%buyItem%1%14%55%900%");
    r.drop_out();
    let why = r.end();
    assert!(why.contains("spent AdventureCoins (AC)"), "{why}");
    assert_eq!(r.logins(), 0);
}

/// A logged-out game reads 0 AC: an account with AC still starts over after a disconnect.
#[test]
fn an_account_with_ac_starts_over_after_a_disconnect() {
    let r = Run2::new("farm", CALM);
    r.game.set_coins(500);
    r.start(true);
    r.game_sends("%xt%zm%gar%1%0%a1>m:1%wvz%");
    r.drop_out();
    assert_eq!(r.f.bot.read_player(|p| (p.logged_in, p.coins)), (false, 0));
    // The login messages go out while the balance reads 0.
    r.game_sends("<msg t='sys'><body action='login' r='0'></body></msg>");
    r.game_sends("%xt%zm%firstJoin%1%");
    r.ups(2);
    assert_eq!(r.logins(), 1, "{}", r.f.lines());
    assert!(r.f.lines().contains("Starting the script again from the top (1 of 10)."), "{}", r.f.lines());
    r.stop();
}

#[test]
fn an_ac_drop_while_logged_in_blocks_the_start_over() {
    let r = Run2::new("farm", CALM);
    r.game.set_coins(500);
    r.start(true);
    r.game.set_coins(400);
    r.game_sends("%xt%zm%gar%1%0%a1>m:1%wvz%");
    r.drop_out();
    let why = r.end();
    assert!(why.contains("spent AdventureCoins (AC)"), "{why}");
    assert_eq!(r.logins(), 0);
}

/// No message went out after the spend: the balance read after the login still catches it.
#[test]
fn an_ac_drop_seen_only_after_the_login_blocks_the_start() {
    let r = Run2::new("farm", CALM);
    r.game.set_coins(500);
    r.start(true);
    r.once_at("before_start", |_, _| panic!("got as far as the start"));
    *r.game.coins.lock() = Some(400);
    r.drop_out();
    let why = r.end();
    assert!(why.contains("spent AdventureCoins (AC)"), "{why}");
    assert_eq!(r.f.status().lines.iter().filter(|l| *l == UP).count(), 1);
}

#[test]
fn turning_the_box_off_or_withdrawing_approval_during_a_run_stops_the_next_login() {
    let off = Run2::new("farm", CALM);
    off.start(true);
    off.f.launcher.set_relogin(&off.f.bot, &off.f.script, false);
    off.drop_out();
    off.end();
    assert_eq!(off.logins(), 0);

    let withdrawn = Run2::new("farm", CALM);
    withdrawn.start(true);
    withdrawn.approve(false);
    withdrawn.drop_out();
    assert!(withdrawn.end().contains("approval was withdrawn"));
    assert_eq!(withdrawn.logins(), 0);
}

#[test]
fn a_banned_account_is_never_logged_in() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    r.f.bot.relogin.block("Your account is banned.");
    r.drop_out();
    assert!(r.end().contains("refused the login"));
    assert_eq!(r.logins(), 0);
}

#[test]
fn a_tab_starts_over_three_times_in_an_hour_and_start_does_not_clear_it() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    for n in 2..=4 {
        r.drop_out();
        r.ups(n);
    }
    r.drop_out();
    assert!(r.end().contains("3 times in the last hour"));
    assert_eq!(r.logins(), 3);
    // The owner's own Start is not refused, but the automatic login still is.
    r.game.set_logged_in(true);
    r.start(true);
    r.drop_out();
    assert!(r.end().contains("3 times in the last hour"));
    assert_eq!(r.logins(), 3);
}

#[test]
fn only_the_tab_that_lost_the_game_starts_over() {
    let r = Run2::new("farm", CALM);
    let other = bot(true);
    other.set_scripts_state_path(Some(r.f.dir.join("scripts-state.json")));
    r.f.registry.register(2, &other);
    r.start(true);
    let start = SkuaStart { path: r.f.script.clone(), sha256: r.f.key(), may_trade: false, relogin: true, hold_back: Rights::NONE, rest_below: None };
    r.f.launcher.start(&other, &start).unwrap();
    r.drop_out();
    r.ups(2);
    let lines = r.f.launcher.status(&other).unwrap().lines.join("\n");
    assert!(!lines.contains("Logging in again") && r.f.launcher.status(&other).unwrap().running, "{lines}");
    r.f.launcher.stop(&other, "Stop was pressed");
    r.stop();
}

#[test]
fn a_stuck_run_with_the_box_off_joins_the_map_once_and_stops() {
    let r = Run2::new("farm", QUICK);
    r.start(false);
    let why = r.end();
    assert!(why.starts_with("The script was stuck, so it stopped."), "{why}");
    assert_eq!(r.f.lines().matches("Joining the map again").count(), 1);
    assert!(r.game.count("joinMap") >= 1);
    assert_eq!((r.logins(), r.game.count("logout")), (0, 0));
}

#[test]
fn a_stuck_run_with_the_box_on_logs_in_once_and_then_stops() {
    let r = Run2::new("farm", QUICK);
    r.start(true);
    let why = r.end();
    assert!(why.contains("already started over once for being stuck"), "{why}");
    assert_eq!((r.logins(), r.game.count("logout")), (1, 1));
}

#[test]
fn a_stuck_run_whose_logout_cannot_happen_says_so_at_once_and_does_not_log_in() {
    let r = Run2::new("farm", QUICK);
    *r.game.logout.lock() = ("no-logout", false);
    r.start(true);
    let why = r.end();
    assert!(why.ends_with(" Logout failed: the game has no logout to call on this screen."), "{why}");
    assert_eq!((r.logins(), r.game.count("logout"), r.game.count("relogin")), (0, 1, 0));
}

#[test]
fn a_stuck_run_whose_logout_threw_but_took_logs_in_again() {
    let r = Run2::new("farm", QUICK);
    *r.game.logout.lock() = ("error:1009", true);
    r.start(true);
    let why = r.end();
    assert!(why.contains("already started over once for being stuck"), "{why}");
    assert_eq!((r.logins(), r.game.count("logout")), (1, 1));
}

#[test]
fn a_stuck_run_whose_logout_threw_and_never_took_ends_with_the_error() {
    let r = Run2::new("farm", QUICK);
    *r.game.logout.lock() = ("error:1009", false);
    r.start(true);
    let why = r.end();
    assert!(why.ends_with(" Logout failed: the game raised error #1009."), "{why}");
    assert_eq!((r.logins(), r.game.count("relogin")), (0, 0));
}

#[test]
fn compiling_is_not_stuck() {
    let r = Run2::new("building", QUICK);
    r.start(false);
    std::thread::sleep(QUICK.window * 3);
    assert!(r.f.status().running, "{}", r.f.lines());
    assert_eq!(r.game.count("joinMap"), 0);
    r.stop();
}

#[test]
fn a_declared_sleep_is_not_stuck_and_its_line_is_not_shown() {
    let r = Run2::new("sleeper", QUICK);
    r.start(false);
    std::thread::sleep(Duration::from_millis(2200));
    assert_eq!(r.game.count("joinMap"), 0, "{}", r.f.lines());
    assert!(!r.f.lines().contains("bq-sleep"));
    r.stop();
}

impl Run2 {
    /// Runs `act` once, the next time a start reaches `stage`. Returns the stages reached from now on.
    fn once_at(&self, stage: &'static str, act: impl Fn(&HelperLauncher, &Run2Parts) + Send + Sync + 'static) -> Arc<Mutex<Vec<&'static str>>> {
        let parts = Run2Parts { bot: self.f.bot.clone(), state: self.f.dir.join("scripts-state.json") };
        let done = std::sync::atomic::AtomicBool::new(false);
        let reached = Arc::new(Mutex::new(Vec::new()));
        let noted = reached.clone();
        *self.f.launcher.hook.lock() = Some(Arc::new(move |l: &HelperLauncher, at: &'static str| {
            noted.lock().push(at);
            if at == stage && !done.swap(true, Ordering::SeqCst) {
                act(l, &parts);
            }
        }));
        reached
    }

    /// Ends the run by a disconnect and expects no second helper to have come up.
    fn no_second_helper(&self) -> String {
        self.drop_out();
        self.f.wait_done(LIMIT);
        assert_eq!(self.f.status().lines.iter().filter(|l| *l == UP).count(), 1, "{}", self.f.lines());
        self.f.launcher.report(&self.f.bot).unwrap().reason.unwrap_or_default()
    }
}

struct Run2Parts {
    bot: Arc<Bot>,
    state: PathBuf,
}

impl Run2Parts {
    fn withdraw(&self) {
        crate::script_library::state::ScriptsState::new_empty().save(&self.state).unwrap();
    }
}

#[test]
fn stop_or_a_withdrawn_approval_right_before_the_start_means_no_new_helper() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    let reached = r.once_at("before_start", |l, p| {
        l.stop(&p.bot, "Stop was pressed");
    });
    r.no_second_helper();
    assert_eq!(r.f.launcher.report(&r.f.bot).unwrap().state, SkuaRunState::Stopped);
    assert_eq!(*reached.lock(), ["verified", "before_start"], "no process was started");

    for stage in ["verified", "before_start"] {
        let r = Run2::new("farm", CALM);
        r.start(true);
        let reached = r.once_at(stage, |_, p| p.withdraw());
        let why = r.no_second_helper();
        assert!(!reached.lock().contains(&"registering"), "{stage}: a process was started");
        assert!(why.contains("approval was withdrawn"), "{stage}: {why}");
    }
}

#[test]
fn a_no_right_after_the_new_helper_is_registered_kills_it_and_ends_the_run() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    r.once_at("registered", |_, p| p.withdraw());
    r.drop_out();
    let why = r.end();
    assert!(why.contains("approval was withdrawn"), "{why}");
}

#[test]
fn a_hand_purchase_during_the_login_is_seen_before_the_start() {
    let r = Run2::new("farm", CALM);
    let mut shop = crate::game::state::ShopInfo::default();
    shop.items.push(crate::game::state::ShopItem { item_id: 14, cost: 100, ac: true, ..Default::default() });
    *r.f.bot.state.shop.write() = Some(shop);
    *r.game.join.lock() = "full";
    r.start(true);
    r.once_at("before_start", |_, _| panic!("got as far as the start"));
    r.drop_out();
    r.f.wait_line("Logging in again.", LIMIT);
    r.game_sends("%xt%zm%buyItem%1%14%55%900%");
    *r.game.join.lock() = "connecting";
    let why = r.end();
    assert!(why.contains("spent AdventureCoins (AC)"), "{why}");
}

#[test]
fn a_refused_login_ends_the_run_with_no_second_try() {
    let r = Run2::new("farm", CALM);
    *r.game.join.lock() = "refused";
    r.start(true);
    r.drop_out();
    let why = r.end();
    assert!(why.contains("refused the login"), "{why}");
    assert_eq!(r.logins(), 1);
}

#[test]
fn a_start_holds_the_start_lock_until_the_new_run_is_registered() {
    let r = Run2::new("farm", CALM);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let noted = seen.clone();
    *r.f.launcher.hook.lock() = Some(Arc::new(move |l: &HelperLauncher, at: &'static str| {
        if at == "before_start" || at == "registering" {
            noted.lock().push((at, l.starting.try_lock().is_none()));
        }
    }));
    r.start(true);
    r.drop_out();
    r.ups(2);
    r.stop();
    assert_eq!(*seen.lock(), [("before_start", true), ("registering", true), ("before_start", true), ("registering", true)]);
}

// ------------------------------------------------------------------ the run's permit

/// A helper connected with the permit a run on `f` starts with, and that permit.
fn permitted(f: &Fixture, may_trade: bool) -> (Client, Arc<Permit>, CsRecord) {
    let approved = skua::cs_approval(&f.script, &f.dir.join("library")).unwrap().record();
    let start = SkuaStart { path: f.script.clone(), sha256: approved.key.clone(), may_trade, relogin: false, hold_back: Rights::NONE, rest_below: None };
    let permit = cs_permit(&f.bot, permit::ticket(), 1, &start, &approved).unwrap();
    let mut caps = Caps::helper_default().with(Cap::PacketSend);
    if may_trade {
        caps = caps.with(Cap::Shop).with(Cap::Trade).with(Cap::Bank);
    }
    let (ours, theirs) = UnixStream::pair().unwrap();
    f.server.serve_stream_watched(theirs, 1, caps, Some(permit.clone()), None).unwrap();
    let mut c = Client { r: BufReader::new(ours.try_clone().unwrap()), w: ours };
    c.send(json!({"t":"hello","protocol":1,"client":"permit-test","role":"script"}));
    c.recv_where(Duration::from_secs(2), |v| v["t"] == "hello").unwrap();
    (c, permit, approved)
}

/// The answer to one request, as its error code and message (both empty when it went through).
fn answer(c: &mut Client, id: i64, op: &str, params: Value) -> (String, String) {
    c.send(json!({"t":"req","id":id,"op":op,"params":params}));
    let r = c.res(id);
    let text = |k: &str| r["error"][k].as_str().unwrap_or_default().to_string();
    (text("code"), text("message"))
}

#[test]
fn taking_trading_back_reaches_a_csharp_run_that_is_already_connected() {
    let f = Fixture::new("env");
    let (mut c, _permit, approved) = permitted(&f, true);
    let load = json!({"shop_id": 1});
    let (code, why) = answer(&mut c, 1, "shop.load", load.clone());
    assert_ne!(code, "forbidden", "{why}");
    // The owner's grant is kept under the main file's hash, not the approval key.
    permit::take_back_script(&approved.main_sha256, crate::script_library::gate::trade_rights());
    let (code, why) = answer(&mut c, 2, "shop.load", load);
    assert_eq!(code, "forbidden", "{why}");
    assert!(why.contains("was taken back"), "{why}");
    assert_eq!(answer(&mut c, 3, "state", json!({"sections": ["player"]})).0, "", "reading still works");
}

#[test]
fn a_csharp_run_that_is_over_can_do_nothing_more() {
    let f = Fixture::new("env");
    let (mut c, permit, _) = permitted(&f, false);
    assert_eq!(answer(&mut c, 1, "state", json!({"sections": ["player"]})).0, "");
    permit.end();
    assert_eq!(answer(&mut c, 2, "state", json!({"sections": ["player"]})).0, "forbidden");
}

#[test]
fn a_csharp_run_does_not_act_on_another_character() {
    let f = Fixture::new("env");
    let (mut c, _permit, _) = permitted(&f, true);
    f.bot.state.update_player(PlayerSnapshot { username: "Other".into(), ..f.bot.player_snapshot() });
    assert_eq!(answer(&mut c, 1, "state", json!({"sections": ["player"]})).0, "forbidden");
    assert_eq!(answer(&mut c, 2, "shop.load", json!({"shop_id": 1})).0, "forbidden");
}

#[test]
fn a_permission_taken_back_while_a_csharp_run_starts_is_not_in_its_permit() {
    let f = Fixture::new("env");
    let approved = skua::cs_approval(&f.script, &f.dir.join("library")).unwrap().record();
    let start = SkuaStart { path: f.script.clone(), sha256: approved.key.clone(), may_trade: true, relogin: false, hold_back: Rights::NONE, rest_below: None };
    let ticket = permit::ticket();
    permit::take_back_script(&approved.key, crate::script_library::gate::trade_rights());
    let late = cs_permit(&f.bot, ticket, 1, &start, &approved);
    let usable = late.is_ok_and(|p| p.ask(Right::Trade, "hero").is_ok());
    assert!(!usable, "a start that began before the take-back got the right anyway");
}

#[test]
fn a_started_csharp_run_holds_a_permit_that_ends_with_it() {
    let r = Run2::new("farm", CALM);
    r.start(false);
    let permit = r.f.launcher.runs.lock()[&1].permit.clone();
    assert!(permit.ask(Right::Packets, "hero").is_ok());
    assert_eq!(permit.ask(Right::Trade, "hero"), Err(Denied::NotGranted(Right::Trade)));
    r.stop();
    assert!(permit.is_over());
}

#[test]
fn a_restart_stops_when_another_character_logged_in() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    r.once_at("before_start", |_, _| panic!("got as far as the start"));
    *r.game.who.lock() = "Other".into();
    r.drop_out();
    let why = r.end();
    assert!(why.contains("a different character is logged in"), "{why}");
    assert_eq!(r.f.status().lines.iter().filter(|l| *l == UP).count(), 1);
}

#[test]
fn a_restart_does_not_log_in_once_that_right_was_taken_back() {
    let r = Run2::new("farm", CALM);
    r.start(true);
    permit::take_back_script(&r.f.key(), Rights::of(&[Right::Login]));
    r.drop_out();
    let why = r.end();
    assert!(why.contains("was taken back"), "{why}");
    assert_eq!(r.logins(), 0);
}

// ---------------------------------------------------------------------------------------------
// Scripts that run without being asked about, as this release ships
// ---------------------------------------------------------------------------------------------

/// A run nobody approved, started with trading as the window does while nothing is asked.
fn unasked(relogin: bool) -> Run2 {
    let r = Run2::new("farm", CALM);
    r.approve(false);
    let start = SkuaStart { path: r.f.script.clone(), sha256: r.f.key(), may_trade: true, relogin, hold_back: Rights::NONE, rest_below: None };
    r.f.launcher.start(&r.f.bot, &start).unwrap();
    r.ups(1);
    r
}

#[test]
fn an_unapproved_script_runs_and_starts_again_while_nothing_is_asked() {
    let _off = crate::script_library::gate::switch::as_released();
    let r = unasked(true);
    let saved = std::fs::read(r.f.dir.join("scripts-state.json")).unwrap();
    let first = r.f.launcher.runs.lock()[&1].permit.clone();
    assert!(first.ask(Right::Trade, "hero").is_ok());
    r.drop_out();
    r.ups(2);
    assert_eq!(r.logins(), 1);
    let again = r.f.launcher.runs.lock()[&1].permit.clone();
    assert!(again.ask(Right::Trade, "hero").is_ok(), "trading was lost at the restart: {}", r.f.lines());
    assert!(again.ask(Right::Trade, "other").is_err());
    r.stop();
    assert!(first.is_over() && again.is_over());
    assert_eq!(saved, std::fs::read(r.f.dir.join("scripts-state.json")).unwrap());
}

#[test]
fn an_unasked_restart_still_refuses_a_changed_file_and_another_character() {
    let _off = crate::script_library::gate::switch::as_released();
    let r = unasked(true);
    std::fs::write(&r.f.script, "// something else\n").unwrap();
    r.drop_out();
    let why = r.end();
    assert!(why.contains("It was not started again") && why.contains("changed"), "{why}");
    assert_eq!(r.f.status().lines.iter().filter(|l| *l == UP).count(), 1);

    let r = unasked(true);
    *r.game.who.lock() = "Other".into();
    r.drop_out();
    let why = r.end();
    assert!(why.contains("a different character is logged in"), "{why}");
}

#[test]
fn an_unasked_start_of_a_changed_file_does_not_mention_an_approval() {
    let _off = crate::script_library::gate::switch::as_released();
    let r = Run2::new("farm", CALM);
    let start = SkuaStart { path: r.f.script.clone(), sha256: r.f.key(), may_trade: true, relogin: false, hold_back: Rights::NONE, rest_below: None };
    std::fs::write(&r.f.script, "// something else\n").unwrap();
    let why = r.f.launcher.start(&r.f.bot, &start).unwrap_err();
    assert!(why.contains("changed since it was read") && !why.contains("pprove"), "{why}");
}

#[test]
fn an_unasked_run_does_not_log_in_with_the_box_off() {
    let _off = crate::script_library::gate::switch::as_released();
    let r = unasked(false);
    r.drop_out();
    assert_eq!(r.end(), "The game logged out, so the script stopped.");
    assert_eq!(r.logins(), 0);
}
