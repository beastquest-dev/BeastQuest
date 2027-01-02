# BeastQuest for Mac: what it can and cannot do

This page is for you if someone gave you a copy of BeastQuest. It says what the app can reach on your Mac and on the internet, and how to check that yourself. Every claim below comes from the release audit (`scripts/audit-release.ts`), a test in the source, or the code named next to it. Where something is not proven, the page says so.

BeastQuest is an unofficial program. It is not made or supported by Artix Entertainment, the company behind AdventureQuest Worlds. Artix forbids bots and can ban accounts that use third-party programs. Use it knowing that.

## Linux C# scripts

The rest of this page describes the Mac. On x86-64 Linux the app starts a fresh copy of itself to apply the helper's rules before starting .NET. It passes the rules through a pipe, clears the environment and keeps only standard input and output, standard error and, for a run, the already connected control socket. The child requires Landlock ABI 3 or newer, no new privileges and a seccomp filter. A failed setup or startup check ends the child before it starts the helper.

Landlock grants reads of the runtime and helper, system libraries, time zone data, selected system files, the helper's own process information, the approved script snapshot and its compile cache. The run may write its own data, home, work, temporary files and settings. The app fills the cache in a separate confined compile step with no control connection. The helper cannot read saved accounts or list the root directory. It can still learn file metadata such as names and sizes.

Seccomp allows threads and the existing control connection. It denies new processes, new sockets, changes to the process group or session, and changes to file ownership or permissions. Linux permits native code inside the box. Once the helper is up, and before any script code runs, it also gives up starting any program, and it ends when the app ends, even in a crash. A script still has the game permissions you grant it. The box does not limit CPU time, memory or disk use.

The policy lives in `bot/src/control/helper_sandbox_linux.rs` and `bot/src/control/helper_sandbox/filter.rs`. Run `scripts/linux-box-test.sh` for local checks. These checks do not establish that every possible escape is blocked.

## The short version

- It reads your keyboard and mouse only while its own window is in front. It has no way to watch keys typed in other apps.
- It cannot see your screen or other apps' windows. It never asks for Screen Recording, Input Monitoring, Accessibility, camera, microphone, contacts or location.
- It talks to the AdventureQuest Worlds servers. A few other addresses are listed below, each with the reason.
- Your game password goes to the game's own login, which sends it to Artix over HTTPS. If you use the app's "save account" feature, it is stored on your Mac in a form that is hidden but not truly locked (details below).
- AI Control is off until you switch it on, and it only listens on your own Mac.

## Keyboard and mouse

macOS sends key presses and clicks to the app whose window is in front. An app that wants keys from other apps has to use one of a few special system features: an event tap, the HID manager, a global event monitor, or Accessibility control. macOS asks you before any of those work (Input Monitoring or Accessibility in System Settings > Privacy & Security).

The audit checks that neither program in the app (`beastquest` and `beastquest-cli`) uses any of them. It looks at every system function the programs import, and also at every piece of text inside them, so a function looked up by name while running is caught too. The full list it refuses is `FORBIDDEN_APIS` in `scripts/audit-release.ts`.

Gamepad support was removed for the same reason. The gamepad library opened the system's HID manager, which is the same door a keylogger uses, and the game has no gamepad play.

One name you may notice if you inspect the program yourself is `CGDisplayCapture`. Despite the name, it does not read the screen. The window library uses it to take over a display for full screen.

## Screen and other windows

The audit refuses screen and window capture functions (`CGWindowListCreateImage`, `CGDisplayStream`, ScreenCaptureKit and the rest of the list) and the ScreenCaptureKit framework itself.

AI Control has a "screenshot" command. It copies the app's own picture of the game, which the app draws itself, so it cannot include anything else on your screen (`app/src/screenshot.rs`). It refuses while a saved password is shown in the Accounts window.

## Copy and paste

The app reads the clipboard only when you paste: Cmd+V in a text box, the Paste item in a right-click menu, or pasting bot steps into the bot editor. It writes to the clipboard when you press one of its Copy buttons. Nothing reads the clipboard on a timer or in the background.

The game itself can ask to put text on the clipboard (the Flash `System.setClipboard` call), and text boxes inside the game copy, cut and paste. Each of these reaches the clipboard only within a quarter of a second after you press a key or click in the app's window. Otherwise it is dropped, and the first drop of each run is written to the log. Clicks and keys that the bot or AI Control sends to the game never count as yours. Tests: `app/src/clipboard_gate.rs`.

## Who it talks to on the internet

The audit pulls every web address, host name and IP address out of the programs and fails if one is not on its allowlist (`HOST_ALLOWLIST` in `scripts/audit-release.ts`). Each entry has a reason. The ones the app actually connects to:

| Address | When | Why |
|-|-|-|
| `game.aq.com` | every launch | the game itself: its version file, the game movie and its art |
| AQW game servers (`socket.aq.com`, `*.aqw.aq.com`, and others in the game's server list) | when you log in and play | the game connection |
| `ciscobinary.openh264.org` | only if you set `enable_openh264 = true` in the preferences file (off at first). Then once, at the next launch | downloads Cisco's OpenH264 video decoder (version 2.7.0). With a proxy set, only through it and only after the proxy check above has passed. The app keeps the file only if its SHA-256 matches a fingerprint built into the app. **In this build it is never downloaded**: the hardened runtime (see "Signing") only loads libraries from the app's own signer or Apple, and Cisco signs its own. So the app checks its own signature first and, with the setting on, downloads and loads nothing; it logs once that OpenH264 is unavailable and uses its built-in decoders. Tests: `openh264_tests` in `app/src/player.rs`. Stored in `~/Library/Caches/BeastQuest/Player/video`. Without it, a few game videos may not play; nothing else changes. Tests: `bot/src/openh264.rs` |
| `api.github.com` | once at launch and when you press "Check for updates" or "Check again" in Get scripts, only if a proxy is set and your library has a downloaded source; and when you press Download or Update there | asks GitHub for the newest commit of a source. The check only goes through your proxy: with none set, it connects to nothing. A press goes the way described in the next row |
| `codeload.github.com` | only when you press Download or Update on a source in Get scripts | downloads that one commit of the source, checks it and puts it in your library. With a proxy set, only through it and only after the proxy check has passed. With no proxy set and none required, straight from your Mac to GitHub, as the game itself connects; changing the proxy setting while it runs stops it. If a proxy is required but missing, or its setting is broken, the download is refused. The window says which before you press. Files you edited and My scripts are never touched, and a linked folder in the library is refused. An update can change a script you already use, and it then runs as changed, without asking. Tests: `bot/src/script_library/update/tests.rs`, and the source scan in `bot/src/privacy/gate_tests.rs` |
| `discord.com`, `discordapp.com` | only if you turn on Discord alerts and paste a webhook address of your own, and then only when there is something to tell, or when you press "Send a test" | posts to your channel what you ticked: a run that stopped, stalled or finished, and one status message per run (script name, time, kills, drops). Character, account and server names are cut unless you tick them, no message can ping anyone, and redirects are refused. With a proxy set, only through it and only after the proxy check has passed. If you change the proxy while BeastQuest runs, alerts keep using the one the running app and game use until you restart; if there was none, they wait for the restart. The address works like a password: it is kept in your Mac's Keychain, never written to a file or a log, and never shown in full. The app comes with no webhook, bot or server ID of ours, and the audit fails if one is in it. Tests: `bot/src/alerts/tests.rs` |
| `api.ipify.org`, `api6.ipify.org` | only if you set a proxy: at launch, then every 15 seconds to 2 minutes, and when you press "Test this proxy" | asks, through the proxy, which internet address a website sees. If it is your own, the app blocks the game connection |
| `ipv4.icanhazip.com`, `ipv6.icanhazip.com` | only if you set a proxy, with the check above | asks, directly, which address your own connection has, to compare. A different service on purpose, so no one service sees both addresses |
| a proxy you set | if you set one in Options > Proxy | all game and web traffic then goes through it, and never around it |

In our Discord people may talk, get help and share scripts, as text or as a public GitHub link; BeastQuest itself is downloaded from GitHub. A "Checked" tag on a shared script means a person read it, not that it is safe from bans. Links such as the AQW wiki, our two Discord invites or the source code page open in your normal web browser, and only when you click them. Other names on the allowlist are text inside the program (format names, licence notices, comments in bundled code) and are never contacted.

Two limits of this check, stated plainly:

- The game decides which server to use at run time from a list Artix sends. Those servers belong to Artix, but their names are not fixed in the app.
- A program could build an address out of pieces while running. No static check can see that. The source is open so you or someone you trust can read the networking code (`bot/src/privacy.rs`, `frontend/src/capture.rs`, `ruffle/frontend-utils/src/backends/navigator.rs`).

BeastQuest does not check for updates and holds no code to download or install one (`bot/src/updater.rs` only says so; the headless app has none either), and the audit fails if the update check's address (`repos/Froztt13/BeastQuest/releases` on GitHub's API) is in the program. The script library's downloads are separate and listed above. Its check at launch only runs through your proxy; a download you press goes through your proxy when one is set.

## Your password

When you log in, you type your username and password into the game's own login form. The game's code sends them to Artix over HTTPS. BeastQuest watches the game's connection after login (for the bot), but web requests such as the login pass straight through without being recorded (`frontend/src/capture.rs`, the `fetch` function).

Two features can keep a password on your Mac. Both are off unless you use them.

- The game's own "Save" boxes on the login form. The game keeps what you tick in its saved data under `~/Library/Application Support/BeastQuest/SharedObjects`.
- BeastQuest's Accounts window ("save account"). Saved logins are encrypted in `saved_accounts.json`. On macOS and Linux, starting in v1.2.4, BeastQuest stores the master key in the OS Keychain (macOS) or Secret Service keyring (Linux) and migrates any older `.accounts.key` file off disk once stored. If no OS keyring is available (or on Windows/Android builds without a native vault yet), it falls back to `.accounts.key` beside the list with owner-only file permissions (`0600` on Unix). Android backups are disabled (`android:allowBackup="false"`). Be clear about the fallback: any program running as your OS user that can read your user files (or unlock your session keyring) can still access saved logins. If that matters to you, do not save accounts. Also, on macOS a "clean caches" tool may delete `~/Library/Caches/BeastQuest`.

Nothing in BeastQuest reads the password back out of the game. Every call into the game, whether from the app itself, a `.gbot` step, a Lua plugin, AI Control or the C# script helper, passes one check first (`bot/src/control/bridge.rs`). A read through the login form, the text box being typed in, the game's code lookup (its application domain) or any name holding a password, token or login is refused before it reaches the game, and the text of any password field in an answer is emptied. The app's own login step only fills the form in. So the Accounts window's "Import from Form" copies the name only; type the password yourself. Tests: one for each kind of caller in `bot/src/control/bridge_tests.rs`.

Auto-relogin keeps one copy of the login you used inside the game host movie (its `Root` class). Logging in fills it, and only the relogin step reads it, to log in again. No call from outside the movie returns it.

## The game host movie

BeastQuest runs the game inside a small movie of its own, built from `host/as3`.

- It trusts no outside site but the game's own server, `game.aq.com`, to reach into it, and that grant is named in one place (`Main.as`). The player BeastQuest uses ignores such grants anyway.
- The Lag Killer wallpaper you pick is used only when the file is a PNG, JPEG or GIF by its content, never by its name. It is redrawn as a fresh JPEG, checked again each time it is sent to the game, and checked once more inside the movie, which loads it in a space of its own with code import off. A Flash movie or any other file is refused with a plain message.
- Auto-relogin joins a server only as the server list reports it: a full server is reported as full and not joined, and nothing in the list is changed.

## Opening BeastQuest again

One Mac login can have one BeastQuest desktop session. Opening a second copy requests the existing window and then exits. All account tabs stay in the first session. A separate desktop process for a graphics restart waits for the original process to exit.

The app holds an exclusive file lock in a private directory. macOS releases it on exit or after a crash. An empty lock file can remain safely. A named pipe in that directory, readable and writable only by you, accepts a single byte to bring the window forward. It carries no account information, command-line arguments or game actions. This works with AI Control switched off.

## AI Control

AI Control lets a program on your Mac, such as `beastquest-cli` or an AI assistant, drive the game: read the game state, move, fight, run scripts.

- It is off until you switch it on in Options > AI Control. The setting is saved in `~/Library/Application Support/BeastQuest/beastquest-control.txt`.
- When on, it listens on a local socket file, not on the network. The program has no network listener at all, and the audit checks that `beastquest-cli` cannot accept connections: it only connects. The socket and a new random token are created at each launch in `~/Library/Application Support/BeastQuest/control/`, or, when your home folder's path is too long for a socket, in a `BeastQuest-control` folder inside your own private temporary folder. Either folder only your user can open, and the app refuses one another user owns. A caller must present the token.
- Any program running as your user can read that token. So while AI Control is on, treat every program you run as able to control the game.
- No command takes a password, and the app never gives one to an AI. An assistant can ask the app to log a tab back in, but only on the character that tab played last, and only with the login the app already has. The first login is always yours.
- Buying, selling, opening shops and sending raw game packets are marked risky; they need a separate switch that is off at every launch.

## Community scripts and plugins

- **Bot files (`.gbot`)** are lists of game actions (travel, fight, accept quests). The bot engine that runs them has no way to start programs. The Scripts window shows a script's steps in plain words, with risky steps flagged (raw packets, shops), before it runs.
- **No bot files come with the app.** You download scripts from public repositories with the Get scripts window, one source at a time and only when you press it. Each source's link and licence are shown first, and nothing in a download runs until you press Run. **Scripts run without asking, and they can buy, sell, trade and bank.** A script's preview shows its steps and risks if you open it first. Lua plugins still ask you to approve each file. Scripts and bots are other people's work; BeastQuest does not vouch for them.
- **Lua plugins** run inside a locked-down Lua. They get the game functions BeastQuest offers, their own small storage file, and the time and date. They have no file access, cannot load other code from disk, cannot start programs and cannot read environment variables. A test checks this (`plugin_lua_has_no_file_process_or_environment_access` in `bot/src/plugins/mod.rs`). They call game functions and read game objects only through the control server's allowlist (`bot/src/control/flash_allow.rs`): no login function, no reflection bridge, nothing outside `world.` and a few listed paths, and no path that looks like a password, a token or the login form. A refused call never reaches the game and leaves one line in the Debug log without any value. The packets they watch have the login message's password field and any text field named like a credential or the email cut out; nothing else in a packet changes. Tests: `plugins_read_no_login_form_or_credential_and_call_no_login_function` in `bot/src/plugins/api.rs` and `plugins_see_packets_with_the_login_credential_cut_out` in `bot/src/plugins/mod.rs`.
- **Skua C# scripts** run in a separate helper program, `skua-runner`, inside the app in `Contents/Resources/skua-runner` with its own copy of the .NET runtime, so you install nothing. BeastQuest starts it only under macOS's sandbox, with a profile the app writes for each run: everything is denied unless allowed, and it allows reading the system libraries, the helper's folder and the scripts folder, writing only the run's own folders, and starting only the helper itself. It loads native code only from the system and the helper's own folder, never from the scripts folder or a run's folders. (An app built without the bundled helper uses an installed .NET instead, under the same kind of profile.) No network of any kind (internet, loopback or Unix sockets), no saved accounts, no other programs. If the sandbox can't be applied, nothing runs. Every C# script may send raw game messages, and those can ask the game server to buy, sell or bank too; chat, blocked shops and several messages in one call are still refused. Tests: `the_sandbox_keeps_a_helper_from_secrets_sockets_and_programs` and `nothing_starts_without_the_sandbox` in `bot/src/control/launcher_tests.rs`, and `native_code_loads_only_from_the_system_and_the_helpers_own_folders` in `bot/src/control/helper_sandbox.rs`. The audit fails an app that holds the helper without naming `/usr/bin/sandbox-exec`, and checks that the profile starts with "deny everything", that it limits native code, and that no network or system-service rule is in the app.

## What is inside the app

The audit fails if the app holds any file that is not on the checked-in list `scripts/release-manifest.txt`. Every file except the signature, `beastquest` and `beastquest-cli` is listed with a SHA-256 fingerprint. For the C# helper's program and libraries, the fingerprint covers the code without its signature. The other two are listed by name only, because each build compiles them again. The app also:

- holds nothing that names the person or Mac that built it: no home folder paths, account name, full name, git name or email, or computer name, in any file, file name, image or extended attribute (the build rewrites folder paths; the audit looks for all of these on the building Mac and fails on any),
- declares no permission requests, web link types, background modes or login items in its Info.plist,
- has no entitlements (special permissions in the signature) on `beastquest`, `beastquest-cli` or any library, and the audit fails on any at all. The C# helper program holds exactly two, explained under "Signing",
- links only Apple's own system libraries; the C# helper also links the .NET libraries beside it in its own folder,
- holds exactly three programs: `beastquest`, `beastquest-cli` and the C# helper `skua-runner`.

## Where it keeps things on your Mac

| Folder | What |
|-|-|
| `~/Library/Application Support/BeastQuest` | proxy setting, AI Control setting and socket, the game host movie, player preferences and troubleshooting switches (`Settings`), the game's own saved data (`SharedObjects`) |
| `~/Library/Caches/BeastQuest` | saved accounts, plugins, hotkeys, travel presets and other tool settings; downloaded game files (`Player`), and the OpenH264 decoder only in builds without the hardened runtime |
| `~/Library/Logs/BeastQuest` | the logs of the last 5 sessions (25 MB at most) and crash files (kept 14 days) |
| `~/Library/Application Support/ruffle`, `~/Library/Caches/ruffle` | only from older versions. BeastQuest copies the game's own saved data from there once (never one that can hold a login, never another site's or another movie's) and its own settings, leaves the originals as they are, and never reads them again |
| `~/Documents/BeastQuest/Scripts` | your own copies of scripts ("Edit a copy"), and a larger script library if you import one |
| `app.beastquest.mac` under the directory printed by `getconf DARWIN_USER_DIR` | desktop session lock and local window activation socket |

A first run writes only settings built from the app's own defaults. No proxy is set (test: `first_run_has_no_proxy` in `bot/src/privacy.rs`), AI Control is off, and since the programs carry no names, folders or private addresses from the builder's machine, nothing written from them can either.

To remove BeastQuest completely, quit it, then move the app and the folders above to the Trash.

## Check it yourself

You need [bun](https://bun.sh) and the tools that come with macOS. Get the source archive from whoever gave you the app (see `SOURCE.txt` inside the app), unpack it, and run:

```bash
bun scripts/audit-release.ts /Applications/BeastQuest.app
```

It prints one PASS or FAIL line per check with the evidence, the SHA-256 of each program, and how the app is signed. It ends with `AUDIT PASSED` or `AUDIT FAILED`, and exits with an error if anything failed. The audit's own tests build small fake apps with each kind of problem and confirm it catches them:

```bash
bun test scripts/audit-release.test.ts
```

You can also look without the script:

```bash
nm -u /Applications/BeastQuest.app/Contents/MacOS/beastquest | grep -E 'IOHID|CGEventTap|CGEventPost|AXUIElement|CGWindowList|SCStream'
codesign -d --entitlements - /Applications/BeastQuest.app
codesign -d --entitlements - /Applications/BeastQuest.app/Contents/Resources/skua-runner/skua-runner
```

The first prints nothing. The second prints no entitlements. The third prints two, `allow-jit` and `disable-library-validation`.

## Build it yourself and compare

On an Apple Silicon Mac with Rust, Java 17, the .NET SDK and bun installed ([INSTALL.md](INSTALL.md) has the commands):

```bash
export JAVA_HOME=/opt/homebrew/opt/openjdk@17 PATH=/opt/homebrew/opt/openjdk@17/bin:$PATH
./scripts/build-macos-app.sh --release
```

The build ends by running the audit on what it made, and stops with an error if the audit fails. Your copy lands in `target/release/bundle/BeastQuest.app`.

Two builds are not identical byte for byte: the build time is written into the program, and each signature is different. Compare them this way instead:

```bash
diff <(bun scripts/audit-release.ts /Applications/BeastQuest.app | grep -v sha256) \
     <(bun scripts/audit-release.ts target/release/bundle/BeastQuest.app | grep -v sha256)
diff <(nm -u /Applications/BeastQuest.app/Contents/MacOS/beastquest) \
     <(nm -u target/release/bundle/BeastQuest.app/Contents/MacOS/beastquest)
```

The first compares every file fingerprint, address and permission the audit lists. The second compares every system function each program uses. Not yet verified: that two builds of the same source give an empty second diff.

## Signing, Gatekeeper and the checksum

BeastQuest is self-signed. Its signature is "ad hoc": made on the Mac that built it, with no certificate from Apple and no developer account. It is not notarized by Apple either. That is a choice, and it will not change.

What that means for you:

- The signature seals every file in the app. If anything inside is changed after it was built, macOS notices and refuses it.
- `beastquest` and `beastquest-cli` run under macOS's hardened runtime. macOS then ignores `DYLD_` settings, so nothing can slip a library into BeastQuest when it starts, and it loads only libraries signed by the same signer or by Apple. They ask for no exceptions: they have no entitlements at all, so none of the ones that loosen this (JIT, unsigned code, library injection, outside libraries, debugging) are there. The audit fails a build that lacks the runtime flag or gives either of them any entitlement.
- The C# helper runs under the hardened runtime too, with two exceptions. `allow-jit` lets .NET compile a script as it runs; .NET does not start without it. `disable-library-validation` lets it load its own .NET libraries, which macOS would refuse because a self-signed app has no team ID to match. That second one is a real loosening, so the sandbox makes up for it: the helper can load native code only from the system and its own folder. The audit fails if the helper holds any other entitlement or lacks one of these.
- The signature does not say who made the app, and Apple has not scanned it. Your trust rests on the person who gave it to you and on the checks below.
- macOS blocks the first launch. You allow it once, for this app only. [FIRST-OPEN.md](FIRST-OPEN.md) has the steps. You never need to turn Gatekeeper off, and you should not.
- The audit's signature line shows `signature: ad hoc; team: not set; flags: adhoc,runtime`, and macOS's own check (`spctl`) shows `rejected`. Both are expected for a self-signed app. You can see the same with `codesign -dv /Applications/BeastQuest.app` (look for `flags=0x10002(adhoc,runtime)`).
- Each new version is a new self-signed app to macOS, so it may ask for Open Anyway and for the Documents folder again. [FIRST-OPEN.md](FIRST-OPEN.md) section 5 covers updates.

Each release comes as two files, plus two more inside the zip:

| File | What |
|-|-|
| `BeastQuest-<version>-mac.zip` | the app and the two files below |
| `BeastQuest-<version>-mac.zip.sha256` | the zip's SHA-256 checksum |
| `BeastQuest.app.sha256` (in the zip) | the SHA-256 of every file inside the app |
| `BeastQuest.app.audit.txt` (in the zip) | the audit report for that exact build |

Check the zip before you open it. In Terminal, in the folder that holds both files:

```bash
shasum -a 256 -c BeastQuest-1.0.0-mac.zip.sha256
```

It prints `BeastQuest-1.0.0-mac.zip: OK` when the zip is exactly the one that was built. Anything else means the file changed on the way to you; do not open it. Get the checksum through a different channel than the zip (a text instead of the download link, for example), so one person cannot swap both. A checksum that sits beside the download only proves the zip wasn't damaged, not who made it.

After unzipping, in the same folder, this checks every file in the app and prints nothing when all match:

```bash
shasum -a 256 -c --quiet BeastQuest.app.sha256
```

Then run the audit on your copy, as in "Check it yourself" above, and compare it with the report that came with it. The file list, every hash and every check should be the same. Only the Gatekeeper line in the signature section can change, once you have allowed the app:

```bash
diff <(bun scripts/audit-release.ts /Applications/BeastQuest.app) BeastQuest.app.audit.txt
```

## v1.2.4 security hardening

A source-level security review of BeastQuest v1.2.3 found **0 critical and 0 high issues**, and 17 medium issues that were fixed in v1.2.4:

- **Build and supply chain:** Every GitHub Actions step in `.github/workflows/build.yml` is pinned to a full commit SHA, Bun is pinned to `1.4.5`, write permissions are scoped to the `release` job only, `--locked` is enforced on every Cargo command across all platforms, `.rpm` and `.sha256` files are included in release checksums and attestations, `.github/workflows/pages.yml` deploys from `main` only, the `rustls-platform-verifier` Android Maven repo is pinned to a commit SHA, and `website/tools/build_bots_catalog.py` refuses symlinks.
- **Saved accounts and sandboxing:** Saved-account master keys move into macOS Keychain / Linux Secret Service with automatic migration from `.accounts.key` (and owner-only fallback where no keyring exists). Android disables Auto Backup (`android:allowBackup="false"`), restricts `open_file` to the canonical host SWF only, and enables `.with_public_addresses_only()` on movie sockets. Desktop `DataFolder::refuses` now protects `options::app_data_dir()` and `~/.config/beastquest` in addition to `dirs::data_dir()/BeastQuest`.
- **Import and runtime guards:** Imported or picked Maid JSON files no longer auto-name `Target` as the trusted party leader. The privacy gate enforces listener ownership for non-loopback local interface IPs and hostnames resolving locally even when proxy credentials are set. Windows launches `%SystemRoot%\explorer.exe` by absolute path instead of a bare name. The shop guard folds Unicode decimal digits before comparing shop IDs. Chain, `joinMap`, and `moveToCell` reject `%` and control characters. `LoadMap` / `LoadMapSwf` accept only strict relative `.swf` map paths.
- **Community bot:** The vote-bot holds all `.cs` and non-JSON pasted text submissions for Warden review (`unfamiliar`) instead of auto-posting after a keyword scan, and bounds its `holdsPassword` regex fallback to linear time per line.

## Licences

BeastQuest is free software under the GNU General Public License, version 3 or later. The app carries, in `Contents/Resources/licenses`, the licence, the notices of every package built into it (`THIRD-PARTY-LICENSES.txt`) and `SOURCE.txt`, which explains your right to the complete source code. Whoever gave you the app must also give you the source if you ask.
