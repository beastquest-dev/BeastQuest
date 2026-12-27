# skua-runner

Compiles and runs an unmodified Skua script on macOS. The runner holds the script and Skua's script API;
the game lives in BeastQuest. Every game read, action and packet goes over BeastQuest's local control
protocol ([docs/CONTROL-PROTOCOL.md](../docs/CONTROL-PROTOCOL.md)), as a script-role client on the
connection BeastQuest hands it, inside a macOS sandbox.

- [PROTOCOL.md](PROTOCOL.md): which BeastQuest command, event and game call stands behind each part of
  Skua's script API, and what the runner does without each capability.
- [COVERAGE.md](COVERAGE.md): the compile sweep over the auqw Scripts repo, the members scripts use most,
  and every `IScriptInterface` member as implemented, partial or missing.

The interfaces scripts compile against are BeastQuest's own library, `src/BeastQuest.ScriptApi`
(GPL-3.0-or-later). It is written only from the clean-room notes in
[docs/skua-api](../docs/skua-api/SPEC.md) and [docs/skua-behavior](../docs/skua-behavior/BEHAVIOR.md), and keeps the
`Skua.Core.*` namespaces because community scripts name them. Never copy or read upstream Skua source for
it: upstream publishes no licence.

## Build

Needs the .NET SDK (built and tested with 11.0.100 from Homebrew). No
Windows-only dependencies: no WPF, no Windows Forms, no ActiveX.

```bash
cd skua-runner
dotnet build skua-runner.slnx
dotnet test skua-runner.slnx      # needs a Skua scripts checkout, see Tests below
```

Run it with `dotnet src/SkuaRunner/bin/Debug/net11.0/skua-runner.dll ...`. (The `skua-runner` apphost in
the same folder works only where .NET is installed in a location the apphost finds; with Homebrew .NET it
does not, so use `dotnet <dll>`.)

## In the app

A release build (`scripts/build-macos-app.sh --release`) publishes the helper self-contained, so it
carries its own .NET runtime, and `scripts/runner-bundle.ts` puts it in
`BeastQuest.app/Contents/Resources/skua-runner/`. A debug build of the app uses the project's own
helper build and an installed .NET.

Open **Scripts**, select **Skua C#**, choose an entry script and select **Run**. The first
run or a changed include requires approval. The app refreshes helper availability every five
seconds. Library files without a ScriptMain are shared includes.

For a read-only check of desktop discovery, previews and Lua syntax, run
`cargo run --release -p grimlite_bot --example check_scripts -- /Applications/BeastQuest.app "$HOME/Documents/BeastQuest/Scripts"`.
Use the compile sweep below to identify individual C# compiler errors.

## Use

BeastQuest starts the runner itself and hands it one end of a socketpair as descriptor 3 (see "How
BeastQuest launches it" below). That inherited descriptor is the only way to run a script with the
`script` capability: BeastQuest decides the role from how a client connected, and a connection to the
control socket's path is always an agent.

```bash
R="dotnet src/SkuaRunner/bin/Debug/net11.0/skua-runner.dll"
S=~/Projects/aqw-mac-ref/Scripts

$R $S/Other/Weapons/BurningBlade.cs --scripts-root $S --fd 3               # an inherited, connected socket on descriptor 3
$R $S/Other/Weapons/BurningBlade.cs --scripts-root $S --check             # compile only, nothing cached
$R $S/Other/Weapons/BurningBlade.cs --scripts-root $S --compile-only --cache-dir "$HOME/Library/Caches/skua-runner"   # compile into a cache folder
$R $S/Other/Weapons/BurningBlade.cs --scripts-root $S --inspect           # what it would touch, without running it
$R --sweep $S --json "$HOME/sweep.json"                                      # compile every script, count member use
$R --coverage --markdown                                                  # the coverage table
$R --version                                                              # this runner's version
```

`$R --help` lists every option and exit code. With no `--fd` the runner takes the descriptor from
`BEASTQUEST_CONTROL_FD`; with neither (and no `--socket`) it stops with a usage error. There is no
fallback to the control socket.

**Developer mode (`--socket`).** `--socket <path>` connects to a running BeastQuest's control socket with
the token next to it (`--token <file>` to override; a token file that group or others can read is
refused). It connects as an agent, so BeastQuest refuses game calls, message boxes, log notes and
whatever the owner's agent capabilities leave out; the runner lists what will be refused when it starts
and keeps log lines on its own output. Use it to try a script by hand, never for a real run. Inside the
sandbox the script can read that token file and reach that one socket, which is what an agent can do
anyway.

- **Includes** resolve like Skua's `ScriptManager`, under the same rule as BeastQuest's approval:
  `//cs_include Scripts/CoreBots.cs` is read as `--scripts-root` plus the path with a leading `Scripts/`
  (any case) removed. Only files under the scripts root are ever read: an absolute path, a `..` part, a
  `:` or a symlink leading out of the root is refused with warning `SKUA002` and not read. Includes of
  includes are followed (in an included file only the lines before its first `using`, as in Skua), each
  file name once; `//cs_ref` adds an assembly reference under the same rule (no corpus file uses it).
  Directive lines are blanked, so line numbers stay true. Compile errors print as
  `<absolute file>(line,col): error CSxxxx: message`, include files included, go to BeastQuest as error
  log lines, and end the run with `script.status failed` and exit 2. The likely cause comes first, in plain
  words with the compiler's own text after it in brackets: an include that is missing, a library file the
  script does not include, a script and library from different versions, something BeastQuest does not
  have, a syntax error or a mistake in the script (`Compile/CompileReasons.cs`). The sweep groups its
  failing scripts by the same causes.
- **Older scripts** compile too: the script API keeps the few names that the 2023 to 2025 libraries used
  and today's do not, such as `Bot.Stop`, `Map.LastMap` and `Shops.SellItem(name)`.
- **Compilation** is Roslyn, C# latest, against BeastQuest.ScriptApi (the interfaces and models
  scripts name), Newtonsoft.Json, CommunityToolkit.Mvvm, and the .NET base library. Scripts that
  use other packages (for example Windows-only ones) fail to compile, and the sweep counts them.
- **`--data-dir`** stands in for Skua's `%AppData%`: Skua's files are kept under `<data-dir>/Skua/`
  (`Skua.Core.Models.ClientFileSources`), so CoreBots' saved options, `DataCollectionSettings.txt`,
  `AdvancedSkills.json` and account tags end up there. Standalone runs default to a separate folder for each
  script path under `~/Library/Application Support/skua-runner-data/`. Pass the original folder
  explicitly with `--data-dir` to reuse shared settings.
- **Named cultures work.** The runner uses the system's ICU (`/usr/share/icu`), so `CultureInfo("de-DE")`
  and the like behave as on Windows, inside the sandbox too. Do not set
  `DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1`: it makes every named culture throw.

Standalone compilation accepts up to 8 MiB per source, 16 MiB per referenced assembly and
32 MiB combined per script. It accepts up to 8,192 directives and 2,000 includes. Saved options
can use up to 1 MiB per file and 65,536 characters per line. Oversized settings fall back to defaults.

### Compile cache

Only with `--cache-dir <dir>`: without it there is no cache at all (every run compiles, nothing is read
or written). A compiled script is kept as `<dir>/<key>.dll`, with `<dir>/<key>.json` holding its main
type, warnings and the dll's SHA-256. Choose a private folder you own. The runner creates new
cache directories with mode 0700 and files with mode 0600.

- **Key**: SHA-256 of the runner build, every source file's path relative to `--scripts-root` and its
  text (the script and each include; relative, so the same bytes staged in another folder hit),
  and each `//cs_ref` assembly's path and bytes. Change any of them and it compiles again.
- **Checked on every read**: a dll whose hash does not match its json, or that is not a .NET assembly, is
  removed and the script compiled again; so is one that fails to load.
- **Read-only during a run.** A sandboxed run never writes the cache. `--compile-only --cache-dir <dir>`
  fills it: no connection, no data dir, none of the script's code run; exit 0 stored (or already
  there), 2 compile errors, 1 compiled but the folder could not be written, 4 bad arguments. BeastQuest
  runs that step under its sandbox with only the cache folder writable, then the run with it read-only.
  Run by hand, the runner does the same itself: it compiles into the cache before entering its own
  sandbox, whose profile then denies writes to the cache. `--check` never touches a cache.
- **Pruned** after each write: the newest 100 entries are kept, entries not used for 30 days go, and
  temporary cache files and orphaned assemblies older than an hour are removed.

A hit skips Roslyn: `BurningBlade.cs` with CoreBots takes 2.4 s to compile on this Mac (`--check`,
20261220).

### How BeastQuest launches it

The app runs this, inside its own sandbox profile, with a connected socketpair end on descriptor 3 and
nothing on the command line about the connection:

```bash
/usr/bin/sandbox-exec -p <profile> <real dotnet> <skua-runner.dll> <script.cs in the staged copy> \
  --scripts-root <support>/skua-runner/tmp/<run>/src \
  --data-dir <support>/skua-runner/scripts/<16 hex of the approval key>/data \
  --quiet
```

- With the compile cache wired, the app first runs `--compile-only --cache-dir
  <support>/skua-runner/cache/<64 hex approval key>` (only that folder writable, no descriptor 3), then
  adds the same `--cache-dir` to the run, read-only.
- The scripts root is a per-run copy of exactly the approved bytes (the script and its resolved
  includes), so the runner compiles what the owner approved. Data, home and work are per approved script.
- A story that AIO Beast plays also gets `--rest-below <percent>` (1 to 99). Before a kill or hunt below
  that health, and out of combat, the runner rests until full, attacked, stopped, or 15 seconds have
  passed. A script the player starts never gets it, and any other value is ignored.
- `<real dotnet>` is the dotnet binary itself (Homebrew's `/opt/homebrew/bin/dotnet` is a shell script
  that execs `.../libexec/dotnet`; the profile allows executing only one file, so launch that one).
- Environment, cleared to: `HOME`, `TMPDIR=<run tmp>/`, `PATH=/usr/bin:/bin:/usr/sbin:/sbin`,
  `LANG=en_US.UTF-8`, `DOTNET_CLI_TELEMETRY_OPTOUT=1`, `DOTNET_NOLOGO=1`, `DOTNET_EnableDiagnostics=0`
  (no debugger or diagnostics socket), `BEASTQUEST_CONTROL_FD=3`, `BEASTQUEST_CONTROL_TAB=<tab>` and
  `BEASTQUEST_HOST_SANDBOX=1`.
- `BEASTQUEST_HOST_SANDBOX=1` tells the runner the app already confined it: the runner checks with the
  system (`sandbox_check`) that it really is inside a sandbox, then tries what the box must deny (see
  layer 4) before it connects, skips its own re-exec and logs `macOS sandbox: on (BeastQuest)`. If the
  variable is set and the system reports no sandbox, or the sandbox lets any of those tries through, the
  runner refuses to run (exit 8). Any environment variable outside the list above (and the locale) is
  dropped by one re-exec inside the same sandbox, with a warning naming them, before script code exists.
- `BeastQuestProfile` in `tests/SkuaRunner.Tests/LaunchTests.cs` is a copy of the profile the app
  generates (opus/skua-host e3c4a93, `bot/src/control/helper_sandbox.rs`); the launch tests run the
  runner under it, with and without the app's `DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1`, and run the
  `--compile-only` step under it with only the cache writable. The copy includes the `setpgid`/`setsid`
  deny the app added on 20261221, and the tests assert both are refused.
- `AppProfile` in the same file is the reference profile the runner was built against: deny by default;
  read the system, the dotnet root and the Homebrew libraries it links (brotli, zstd), the runner's build
  folder, the scripts root, the cache, ICU and time zone data; write the data, home, work and run tmp
  folders; no network; execute only that dotnet; no fork; no `setsid` or `setpgid`. Every path in it
  must be a real path (`/private/var/...`, not `/var/...`), because the sandbox matches real paths.
- The runner marks descriptor 3 close-on-exec as soon as it adopts it, so nothing the script might start
  can inherit the control socket.
- Working folder `<support>/skua-runner/work` (0700), stdin `/dev/null`, its own process group.
- With `--quiet`, stdout stays empty and stderr carries only warnings, errors and the runner's own start-up
  problems (each also sent as a `log` note); BeastQuest shows both as "Helper:" lines.

`tests/SkuaRunner.Tests/LaunchTests.cs` starts the built dll exactly this way (posix_spawn, descriptor 3 over
a real socketpair, the cleared environment, its own process group), once under the runner's own sandbox
and once under the reference app profile, and checks from inside the script: no token, role `script`,
descriptor 3 close-on-exec, a file outside the allowed folders and the token file cannot be read, home,
the shared temp folder and the cache cannot be written, data and the run's temp folder can, starting a
program, a raw Unix-socket connect, a loopback TCP connect, `setsid` and `setpgid` are all refused,
`de-DE` formatting works, and a map join goes through.

### Stopping

BeastQuest sends a `stop` frame (also when the tab closes). The runner reads it on its connection's own
thread, so a script event handler that never returns cannot hold it up, and a stop that arrives before
the script starts is kept and applied at once. The clock runs from the frame:

| From the stop | What happens |
|---|---|
| 0 | every runner wait and sleep returns, in-flight requests end, the script unwinds |
| 1.0 s | a script thread still running is interrupted |
| 1.5 s | a script thread still running is abandoned: the run ends as forced (exit 6) |
| up to 2.5 s | Skua's `ScriptStopping` handlers (CoreBots' clean-up) run, each for at most 1.5 s |
| 3.0 s | a watchdog ends the process (`_exit`), whatever the script did to stay alive |

Measured: a CoreBots farm 1.53 s from the frame to exit 5 (its clean-up handlers), a script that ignores
the stop 1.53 s to exit 6, a script with a blocked event handler 21 ms. BeastQuest kills the process
group 6 s after the frame; the sandbox denies `setsid` and `setpgid`, so a script cannot leave the
group, and BeastQuest also kills the runner's own pid.

A forced exit and a network-guard exit end with `_exit` after flushing output, so a `ProcessExit` handler
a script registered cannot keep the process alive. Other exits run exit handlers under a one-second
watchdog.

### Data directory

```
<data-dir>/
  Skua/                       Skua's %AppData%\Skua: CoreBots' saved options (*.cfg), AdvancedSkills.json,
                              DataCollectionSettings.txt, account tags
```

In a run the sandbox lets the runner write only here and in the run's own temp folder (and `/dev/null`
and its output). BeastQuest gives each approved script its own data folder.

### Request rate

Skua scripts poll: CoreBots asks for the player, the target and the drop list many times a second. The
runner answers those reads from a local copy of BeastQuest's state (one `state` read fills it; packets
and events mark it stale; it re-reads at most every 200 ms while the game is changing and at least once
a second otherwise; the item lists every 300 ms to 5 s), so a read costs no request. Auras come from the
state too. The end of every run logs the rate by kind, for example:

```
requests to BeastQuest while the script ran: 75 in 10.6 s (7.1 a second): 25 state (22 live, 3 items), 35 typed commands, 15 flash.call
```

Measured in the two CoreBots farm tests (20261221, two runs each):

| Test | Total a second | state | typed commands | flash.call | Busiest second |
|---|---|---|---|---|---|
| `BurningBlade.cs` | 6.7 to 7.2 | 2.3 to 2.4 | 2.9 to 3.4 | 1.4 to 1.5 | 32 |
| `SimpleItemFarming[with]instructions.cs` | 6.4 | 2.2 | 3.2 | 1.0 | 32 |

The busiest second is CoreBots' start-up (its options and the first state reads). The tests assert under
20 a second on average, no second over 40, under 10 `state` reads a second and under 5 `flash.call` a
second. If events arrive faster than a script's handlers take them, the runner drops the excess and logs
how many at the end.

### Exit codes

| Code | Meaning |
|---|---|
| 0 | finished |
| 1 | the script threw, used something not supported, or hit something BeastQuest does not allow |
| 2 | compile error |
| 3 | could not connect, BeastQuest refused the hello, or the connection was lost |
| 4 | bad arguments |
| 5 | stopped by BeastQuest |
| 6 | stopped, but the script thread would not unwind and the process ended anyway |
| 7 | the network guard ended the run |
| 8 | no sandbox: the run did not start (see below) |

## What a script can and cannot reach

A Skua script is arbitrary C#. In Skua it runs with the full rights of the person's Windows account. The
runner narrows that, in four layers.

**1. BeastQuest decides.** The runner is a script-role client: BeastQuest grants its capabilities in the
hello, checks every command against them, checks names and text (map, cell and pad names, monster and
item names, `flash.call` text, packets), and can stop the run at any time. A refusal fails in the script
and is also logged once in plain words, so one the script swallows still shows, for example
`BeastQuest did not allow shop.load (this connection lacks the shop capability); the script was not
approved for it, or this connection may not do it` or `BeastQuest refused map.join: ...` for a name with
characters BeastQuest does not pass on.

**2. The runner itself.** It opens one connection, the one BeastQuest handed it. It never holds the
account password: `Bot.Servers.Login` and the other login members are "not supported" on purpose, and
the runner has no code path that logs in. Any game path containing `email` reads as an empty string
inside the runner and never reaches BeastQuest, through `GetGameObject` and through
`Flash.Call("getGameObject", ...)` alike. Every value a game call returns (a parent object such as
`world.myAvatar.objData` included) has its secret fields emptied and email addresses replaced before
the script sees it, by the same rule as BeastQuest's own `scrub_game_value`. A script can write requests
on the control connection itself, past the runner, so BeastQuest's scrub is the control that holds; the
runner's copy covers a host that missed a field. Log lines go to BeastQuest as notes at most 16 at once and then
8 a second (under BeastQuest's own 20 and 10); a line held back still prints on the runner's output, and
the next note says how many were held back. The event queue holds at most 10,000 events or 32 MiB
of frames. Log history keeps up to 10,000 lines and 2,097,152 characters across all levels.

**3. In-process guard (every platform).**

- **Web requests** (`HttpClient`, `WebClient`, `WebRequest`) go to a proxy address that does not exist
  (`127.0.0.1` port 0), so they fail at once as an ordinary `HttpRequestException`. Each destination is
  logged once by scheme, host and port. No
  DNS lookup and no outside connection happens. CoreBots' Google Form telemetry post and its crash
  report end here; CoreBots sees an ordinary HTTP failure and carries on.
- **Raw sockets and DNS**: any .NET TCP or Unix-socket connect and any DNS lookup of a name end the
  process at once with exit code 7 and a `network guard` line naming the target (caught from .NET's own
  networking telemetry at the moment they start).
- **Script questions** appear in the Scripts run panel for up to five minutes. Message boxes offer
  standard buttons or up to four custom labels. Input dialogs accept one line of text or digits.
  File dialogs cancel with a Script log line and give the script no path.

**4. macOS sandbox (required).** A run does not start without it. Unless BeastQuest already confined it
(above), run mode compiles the script into the cache, then re-executes itself with the same pid.
It keeps stdout, stderr and the selected control descriptor and reads stdin from `/dev/null`.
It runs under `/usr/bin/sandbox-exec` with a deny-by-default profile, after first starting the
runner once under that profile (`--version`) so a profile the system rejects ends in exit 8 with the
reason. Folders that would open the box wide are refused first (exit 8): a scripts root, data folder or
cache that is `/` or holds the home folder, a data folder overlapping the scripts root, and a cache
overlapping the data folder. The profile is written to the same rules as BeastQuest's own: no Apple
base profile, so no system services by name.

- **reads**: the system libraries and data (`/System`, `/usr/lib`, `/usr/share`, the dyld cache, time
  zones, `/dev/null` and the random devices), the dotnet install and the libraries it links, the
  runner's own folder, the scripts root, the data folder, the cache, the run's temp folder, nothing else
  (no home folder, no `/etc/passwd`, no other app's files, no BeastQuest support folder or token);
- **writes**: the data folder and a fresh per-run temp folder (`TMPDIR` points there; it is removed at
  the end); the cache is read-only;
- **network**: none (the inherited descriptor needs no network rule); loopback included;
- **programs**: only the runner itself may be executed (for the re-exec), nothing may fork, and `setsid`
  and `setpgid` are refused so the script stays in the process group BeastQuest stops;
- **environment**: cleared to `LANG`, `LC_ALL`, `DOTNET_ROOT`, `DOTNET_SYSTEM_GLOBALIZATION_INVARIANT`,
  `BEASTQUEST_CONTROL_FD`, `BEASTQUEST_CONTROL_TAB` and `SKUA_RUNNER_DEBUG` from the caller, plus
  `HOME=<data folder>/home` (so `%AppData%` lands in the box), `PATH=/usr/bin:/bin:/usr/sbin:/sbin`,
  the per-run `TMPDIR`, the telemetry opt-outs and `DOTNET_EnableDiagnostics=0`. The child gets an
  explicit `--data-dir`, since the default data folder follows `HOME`.

Once inside, and before it connects or loads any script code, the runner checks the box instead of
trusting whoever set it up: a fork (`sandbox_check` for `process-fork`), a TCP connect to `127.0.0.1`
and `::1` port 0 and a UDP send to `127.0.0.1` port 0 (port 0 never carries a packet: the network
stack refuses it after the sandbox has had its say, with a different error), and opening `/Users`,
`/Volumes`, `/private/tmp` and `/private/var/folders`. Any of them let through ends the run with exit 8
and what was let through. A rule that opens one specific port or socket path cannot be found by a general
probe; the profiles themselves (the runner's and the copy of the app's in the tests) are the guard there.

The run logs `macOS sandbox: on` (or `on (BeastQuest)`) at startup. A runner started inside a sandbox
nobody announced (a terminal or tool that runs its commands sandboxed) cannot apply its own (macOS does
not stack them) and cannot tell what that one allows, so it refuses to run (exit 8). If `sandbox-exec`
is missing or fails, or the system says the runner is unconfined when BeastQuest says otherwise, the run
also stops with exit 8 and the reason. There is no switch that runs a script without the sandbox:
`--unsafe-no-sandbox` and the older `--no-sandbox` are refused as bad arguments (exit 4). Apple marks
`sandbox-exec` as deprecated; it still ships and works on this Mac (Darwin 27.2), and the tests check it.

**What is not blocked.**

- **CPU, memory, and the game itself.** A script can do anything in the game BeastQuest grants it, and spin
  forever until BeastQuest's stop (see Stopping).
- **Reads inside the allowed folders.** A script can read the other scripts in the scripts root and the
  cached compiles.
- **Executing the runtime itself.** The profile lets the runner's own binary run (the re-exec needs it),
  so a script could start a fresh .NET process on a file in its data folder. That process is in the same
  sandbox with the same rules, so it reaches nothing the script could not.

### --inspect

`--inspect` compiles the script with its includes and prints, without running anything:

- the resolved include files;
- packets the source contains (`%xt%...` strings and `Bot.Send.Packet` calls), shop loads with their ids;
- each marked **risk**, with file and line: network (HttpClient, WebClient, sockets, DNS, proxies, mail,
  ping), process start, native code (P/Invoke and `extern` methods, `Marshal`, `NativeLibrary`,
  `Unsafe`, function pointers, `unsafe` blocks), reflection (`System.Reflection`, `Activator`,
  `Type.GetType`, `GetMethod`, `GetField` and the like, `DynamicInvoke`), dynamic loading and code
  generation (`Assembly.Load`, `AssemblyLoadContext`, `AppDomain`, `Reflection.Emit`, expression
  `Compile`, module initializers) and late-bound `dynamic` calls. A use counts whether it is called,
  passed as a method group (`Func<string, Process> f = Process.Start`), read as a property
  (`AppDomain.CurrentDomain`) or reached through `using static`; `nameof` does not count;
- file and environment APIs (listed, not marked as risk).

`--json` prints the same as JSON. Example: CoreBots shows `HttpClient`, `TcpClient`, `Dns` and
`Process.Start` uses, all in its crash-report and data-collection code.

## Tests

```bash
dotnet test skua-runner.slnx
```

The end-to-end tests start the real runner (`dotnet skua-runner.dll ... --fd 3`, over a real socketpair)
against `tests/SkuaRunner.FakeHost`, a .NET stand-in for BeastQuest's control server with the same rules:
frames, hello, roles (a path connection is an agent, `role: "script"` over the path gets `bye bad_hello`,
the script role only on the inherited descriptor), token, capabilities, the note limit (20 then 10 a
second), the name and text checks, the command catalogue, the `flash.call` allowlist and the event
shapes of CONTROL-PROTOCOL.md, with a scripted game world (maps, cells, monsters with drops, inventory,
temp inventory, bank, quests, cooldowns, packets both ways). No game server is involved. They need a
checkout of the auqw Scripts repo: `SKUA_SCRIPTS_ROOT`, default `~/Projects/aqw-mac-ref/Scripts`.

What they prove (63 tests, 20261221): CoreBots with `Other/Weapons/BurningBlade.cs` and with
`Templates/Examples/ItemGathering/SimpleItemFarming[with]instructions.cs` compile and run to completion
under the request-rate limits above; the launch tests above; a host stop ends a CoreBots farm in under 2
seconds, reaches a run whose event handler is blocked, and is not lost when it comes right after the
hello; a script that ignores the stop, or registers an exit handler that never returns, still ends by 3
s; compile errors name file and line, also inside an include; a damaged or planted cache entry is
compiled again; `//cs_ref` assemblies are part of the cache key; an unsupported member and a game
function the host lacks both fail loudly with their names; a capability the host withheld and a refused
name are reported in plain words; developer mode connects as an agent and says what is refused; a wrong
token and a token others can read are refused; the account email reads empty and is never asked of the
host; log notes stay under the host's limit with a held-back count; ScriptStopping handlers run after a
script error; message boxes reach the host, or are answered Cancel when it has none; a host disconnect,
also during subscribe, ends the run with exit 3; requests racing a lost connection end at once; web
requests, raw sockets and DNS lookups are refused (each blocked destination logged once), in the
runner's own sandbox and in BeastQuest's profile. `BoxTests` run small scripts that try to leave the box
(start a process five ways, reach loopback TCP, UDP, HTTP and another program's Unix socket with the
network guard switched off by reflection, read a decoy file, the home folder and `/etc/passwd`, read
the environment, overwrite the compile cache, and the community core library's own prank, telemetry,
download and installer behaviours) and check every one fails, in both boxes, plus the refusals: an
unannounced sandbox, a sandbox that lets too much through, and folders that would open the box. Unit tests cover option parsing, the inherited-descriptor connection, include
resolution, the compile cache (key, hash check, pruning), profile quoting (checked against
`sandbox-exec`) and the coverage table.

When an end-to-end test fails, its output includes the run's states, the slowest gaps between host
requests, a request histogram and the last log lines; the full request trace is written to
`$TMPDIR/skua-runner-tests/`.

## Layout

```
skua-runner.slnx
src/BeastQuest.ScriptApi/  the interfaces and models scripts compile against (our own, GPL-3.0-or-later)
src/SkuaRunner.Generators/ source generator for the coverage table
src/SkuaRunner/            the runner: CLI, include resolver, Roslyn compiler, compile cache, control
                           protocol client, IScriptInterface implementation (Runtime/Parts), network
                           guard, sandbox
tests/SkuaRunner.FakeHost/ fake BeastQuest control server and scripted game world (tests only)
tests/SkuaRunner.Tests/    unit and end-to-end tests
```
