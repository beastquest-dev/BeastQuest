#!/usr/bin/env bun
/**
 * Release audit for a built BeastQuest.app. Anyone can run it on a copy they were given:
 *
 *   bun scripts/audit-release.ts /path/to/BeastQuest.app
 *
 * Prints one PASS or FAIL line per check, with the evidence, and exits 1 if any check
 * fails (2 on a usage error). It needs only bun and the tools that ship with macOS
 * (nm, otool, codesign, plutil, spctl); nothing is installed and nothing is sent anywhere.
 *
 * Checks:
 *   1. forbidden-apis   No Mach-O in the bundle imports, or names as a string, an API that
 *                       reads input outside the app's window, reads other apps' windows or
 *                       captures the screen (FORBIDDEN_APIS); no file of the C# helper names
 *                       one either (its .NET assemblies are read as ASCII and UTF-16 text).
 *   2. linked-libraries Every Mach-O links only system libraries (/usr/lib, /System), and
 *                       none links a framework on FORBIDDEN_FRAMEWORKS. A file of the C# helper
 *                       may also link a file beside it (@loader_path/<name>) and has no
 *                       library search path (LC_RPATH).
 *   3. builder-identity Nothing in the bundle identifies who or what built it: no
 *                       "/Users/<name>/" or "/home/<name>/" path, account name, home folder,
 *                       full name, git user.name or user.email, or host name, in any file,
 *                       file name, SWF compressed inside a binary, PNG text chunk or EXIF, or
 *                       extended attribute (scripts/identity.ts lists what is looked for).
 *                       Packed files are opened and their contents scanned; one that can't be
 *                       opened, or a Flash movie packed with LZMA, fails the check.
 *                       Fixed public data matched byte for byte by its sha256
 *                       (KNOWN_DATA_BLOCKS: Brotli's dictionary of English words and web text)
 *                       is left out of this and the other text scans, and named in the report.
 *   4. info-plist       Every Info.plist key is on the reviewed list; usage descriptions,
 *                       URL schemes, background modes, login items and launch environment
 *                       variables each have their own allowlist (empty unless listed).
 *   5. manifest         Every file in the bundle is on the checked-in manifest
 *                       (scripts/release-manifest.txt): path plus sha256 for files that are
 *                       not binaries, and for the C# helper's binaries the sha256 of their
 *                       code without its signature ("code:"). A new, missing or changed file
 *                       fails.
 *   6. network-literals Every host name, URL host and IP literal found in the binaries (and
 *                       in SWF movies compressed inside them) is on HOST_ALLOWLIST, each with
 *                       a reason. A new destination fails until someone reads it. A part
 *                       of the app's own update-check address (DENIED_URL_PARTS) fails too.
 *                       A host name spelled by chance in the page hashes of a code signature
 *                       is listed but does not fail (signatureHashRanges); an IP still does.
 *                       Hosts found only in the C# helper's files may instead be on
 *                       HELPER_HOST_ALLOWLIST (text the helper never contacts: its sandbox
 *                       denies every network operation).
 *   7. entitlements     Each binary's entitlements are printed. None may hold any, except that
 *                       the C# helper program holds exactly HELPER_ENTITLEMENTS.
 *   8. programs         The bundle holds exactly the programs on ALLOWED_PROGRAMS (the app
 *                       and beastquest-cli) and, in Contents/Resources/skua-runner/, the C#
 *                       helper program with its libraries and .NET assemblies (HELPER_DIR):
 *                       no other binary, no script with "#!", no other executable file, no
 *                       sandbox profile file (.sb), no .NET file outside that folder, no
 *                       folder inside it, and no file built from unlicensed source
 *                       (UNLICENSED_FILE_RE).
 *   9. helper-sandbox   The app's launcher for the C# script helper starts it only under
 *                       /usr/bin/sandbox-exec with the profile the app builds: the profile's
 *                       fixed parts (HELPER_PROFILE_REQUIRED, "(deny default)" first) are in the
 *                       app, no binary carries a sandbox rule word that would open the network,
 *                       mach services or everything (HELPER_PROFILE_DENIED), and the CLI names
 *                       no sandbox-exec (only the app launches helpers).
 *  10. control-socket   The control server's Unix socket and its off-by-default settings
 *                       file are named in the app, and beastquest-cli imports no listen() or
 *                       accept(): the CLI only connects, it never opens a way in.
 *  11. signature        Every binary is signed and carries the hardened runtime flag
 *                       ("runtime"), so macOS ignores DYLD_* variables (and, for the app and
 *                       the CLI, loads only libraries from the same signer or Apple); the
 *                       bundle's signature
 *                       verifies. Prints each binary's sha256, signer and flags, and what
 *                       Gatekeeper says (information: an ad hoc build is always rejected).
 *  12. guide-pack       Scan raw files before any check that prints matching text.
 *  13. discord-secrets  No file holds a Discord webhook address, bot token or server ID. When one
 *                       does, only this check reports, because the others quote what they find.
 *
 * The Linux packages: give the AppImage, .deb, .rpm, or any combination of them
 *   bun scripts/audit-release.ts <BeastQuest.AppImage> <beastquest.deb> <beastquest.rpm>
 * Each is opened in a temporary folder and gets the checks above that apply to Linux (1, 2, 3, 5,
 * 6, 8, 10, 12 and 13), plus:
 *   package-layout     Nothing but the expected parts: the reviewed AppImage runtime and its files,
 *                      a .deb, or an .rpm with no install scripts. Files belong to root, with no
 *                      special rights and no extended attributes.
 *   package-details    The metainfo is the reviewed text; the .deb's control file and checksums
 *                      or the .rpm's headers and requires fit the files.
 *   same-files         With more than one given: all install the same files under usr/.
 * The Linux packages carry a fixed set of managed helper files under usr/Resources. A Mac can
 * open the .deb as it is; the AppImage needs unsquashfs (squashfs-tools); an .rpm needs rpm,
 * rpm2cpio and cpio.
 *
 * Maintainers: after a deliberate change to the files, rewrite that system's part of the manifest with
 *   bun scripts/audit-release.ts <App, or AppImage, deb and rpm> --write-manifest
 * and review the diff before committing it.
 */

import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readlinkSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { isIP, isIPv6 } from "node:net";
import { ExpansionBudget } from "./packed.ts";
import { readLimited, readPrefix, writeAtomic } from "./safe-file.ts";
import { crc32, inflateRawSync, inflateSync } from "node:zlib";
import { checkGuide } from "./guide-audit.ts";
import { type Identifier, PackedFileError, builderIdentifiers, contentsOf, decodedText, formatHit, maskKnownData, pngMetadata, scanForIdentity } from "./identity.ts";
import { ZipReadError } from "./zip-read.ts";

// ---------------------------------------------------------------------------------------------
// Policy. Every list below is reviewed by hand; widening one is a security decision.
// ---------------------------------------------------------------------------------------------

/**
 * APIs that would let a program read keys or mouse input outside its own window, act on other
 * apps, read other apps' windows or capture the screen. Matched as substrings of imported
 * symbol names and of strings inside the binary (a dlsym() lookup needs the name as a string).
 */
export const FORBIDDEN_APIS: readonly string[] = [
  // Raw keyboard and HID device access (Input Monitoring).
  "IOHIDManager",
  "IOHIDDeviceOpen",
  "IOHIDDeviceRegisterInputValueCallback",
  "IOHIDCheckAccess",
  "IOHIDRequestAccess",
  // System-wide event taps, synthetic input and global key state.
  "CGEventTap",
  "CGEventPost",
  "CGEventSourceKeyState",
  "CGEventSourceButtonState",
  "addGlobalMonitorForEventsMatchingMask",
  // Accessibility control of other apps.
  "AXUIElement",
  "AXIsProcessTrusted",
  "AXObserver",
  // Screen and window capture.
  "CGWindowListCreateImage",
  "CGWindowListCopyWindowInfo",
  "CGDisplayCreateImage",
  "CGDisplayStream",
  "CGPreflightScreenCaptureAccess",
  "CGRequestScreenCaptureAccess",
  "SCStream",
  "SCShareableContent",
  "SCScreenshotManager",
];

/** Frameworks whose only purpose is one of the forbidden capabilities. */
export const FORBIDDEN_FRAMEWORKS: readonly string[] = ["ScreenCaptureKit.framework"];

/** Info.plist keys reviewed as harmless. Any other key fails until it is reviewed. */
export const REVIEWED_PLIST_KEYS: readonly string[] = [
  "CFBundleDevelopmentRegion",
  "CFBundleDisplayName",
  "CFBundleExecutable",
  "CFBundleIconFile",
  "CFBundleIdentifier",
  "CFBundleInfoDictionaryVersion",
  "CFBundleName",
  "CFBundlePackageType",
  "CFBundleShortVersionString",
  "CFBundleVersion",
  "CFBundleSupportedPlatforms",
  "LSApplicationCategoryType",
  "LSSupportsGameMode",
  "LSMinimumSystemVersion",
  "NSHighResolutionCapable",
  "LSEnvironment",
];

/** Keys ending in "UsageDescription" (camera, microphone, contacts...): none are allowed. */
export const ALLOWED_USAGE_DESCRIPTIONS: readonly string[] = [];
/** URL schemes the app registers (CFBundleURLTypes): none. */
export const ALLOWED_URL_SCHEMES: readonly string[] = [];
/** Background modes (UIBackgroundModes): none. */
export const ALLOWED_BACKGROUND_MODES: readonly string[] = [];
/** Login-item and helper keys (SMPrivilegedExecutables and friends): none. */
export const ALLOWED_LOGIN_ITEM_KEYS: readonly string[] = [];
/** Environment variables set at launch through LSEnvironment, each with its reason. */
export const ALLOWED_LAUNCH_ENV: Readonly<Record<string, string>> = {
  MIMALLOC_OS_TAG: "tags the memory allocator's pages so Activity Monitor does not count them as graphics memory",
};

const USAGE_DESCRIPTION_SUFFIX = "UsageDescription";
const URL_SCHEME_KEY = "CFBundleURLTypes";
const BACKGROUND_MODE_KEY = "UIBackgroundModes";
const LOGIN_ITEM_KEYS: readonly string[] = [
  "SMPrivilegedExecutables",
  "SMAuthorizedClients",
  "SMLoginItemSetEnabled",
  "LSBackgroundOnly",
  "LSUIElement",
];

/**
 * Host names, URL hosts and IP literals that may appear in the binaries, each with its reason.
 * "contacted" means the app connects there in normal use; "text" means the name only appears
 * in a message, a format namespace or a library's documentation and is never contacted.
 * Names match exactly; there are no wildcards.
 */
/** The programs a release may hold, each with what it is. Anything else that can run fails. */
export const ALLOWED_PROGRAMS: Readonly<Record<string, string>> = {
  "Contents/MacOS/beastquest": "the app",
  "Contents/MacOS/beastquest-cli":
    "the command line and MCP front end for Options > AI Control; connects to the app's control socket",
};

/** The one program the helper launcher starts (bot/src/control/helper_sandbox.rs). */
export const SANDBOX_EXEC = "/usr/bin/sandbox-exec";

/** Fixed parts of the helper's sandbox profile that must be in the app (helper_sandbox.rs). */
export const HELPER_PROFILE_REQUIRED: readonly string[] = [
  "(version 1)",
  "(deny default)",
  "(deny syscall-unix (syscall-number SYS_setpgid SYS_setsid))",
  // Native code only from the system and the helper's own folders (library validation is
  // off for the bundled helper, see HELPER_ENTITLEMENTS).
  "(deny file-map-executable)",
];

/**
 * Sandbox rule words that would let a helper reach the network, mach services or everything.
 * The profile denies by default and names none of them, so none may be in either binary.
 */
export const HELPER_PROFILE_DENIED: readonly RegExp[] = [
  /\((?:allow|debug)\s+default\b/,
  /\bnetwork-(?:outbound|inbound|bind)\b/,
  /\(allow\s+network\*/,
  /\bmach-(?:lookup|register|priv-host-port|task-name)\b/,
  /\bsystem-socket\b/,
];

/** File kinds that belong to the helper or its sandbox; outside HELPER_DIR, never in a build. */
const HELPER_FILE_RE = /\.(?:sb|dll|exe|runtimeconfig\.json|deps\.json|csx?)$/i;

/**
 * The bundled C# helper (bot/src/script_library/skua.rs, scripts/runner-bundle.ts): one folder
 * with the self-contained skua-runner program, its .NET runtime libraries and assemblies.
 */
export const HELPER_DIR = "Contents/Resources/skua-runner/";
export const HELPER_PROGRAM = `${HELPER_DIR}skua-runner`;

/**
 * The entitlements the helper program holds, exactly, each with why
 * (app/assets/skua-runner.entitlements.plist). No other file may hold either.
 */
export const HELPER_ENTITLEMENTS: Readonly<Record<string, string>> = {
  "com.apple.security.cs.allow-jit": ".NET compiles code at run time; its runtime does not start without it",
  "com.apple.security.cs.disable-library-validation":
    "ad hoc code has no Team ID, so library validation refuses the helper's own runtime libraries; " +
    "the helper's sandbox maps native code only from the system and this folder instead",
};

/** The files besides the program and its libraries that the helper folder may hold. */
const HELPER_DATA_RE = /^[A-Za-z0-9][A-Za-z0-9._-]*\.dll$|^skua-runner\.(?:deps|runtimeconfig)\.json$/;

/** Upstream Skua's own files, which have no licence to pass on; never shipped. The helper's
 * script interfaces are BeastQuest's own (BeastQuest.ScriptApi.dll). */
export const UNLICENSED_FILE_RE = /^skua\./i;

const MH_EXECUTE = 2;
const MH_DYLIB = 6;

/** What the app must name for its control server (docs/CONTROL-PROTOCOL.md section 1). */
export const CONTROL_SOCKET_NAMES: readonly string[] = ["control.sock", "beastquest-control.txt"];

/** Imports that would let the CLI accept connections. */
const LISTEN_SYMBOLS: readonly string[] = ["_listen", "_accept", "_accept$NOCANCEL"];

const GAME_SERVER = "contacted: an AQW game server from the game's own server list";
const BROWSER_LINK = "text: a link that opens in your web browser only when you click it";
/**
 * What would let a stranger post in, or point at, somebody's Discord server: a webhook address, a
 * bot token, or a server's ID in an address. The app has none of its own (alerts go to a webhook
 * the user pastes), so any at all fails. An ID alone is only a number and can't be told apart.
 */
const DISCORD_SECRETS: ReadonlyArray<{ readonly what: string; readonly pattern: RegExp }> = [
  { what: "a Discord webhook address", pattern: /webhooks\/\d{15,25}\/[\w-]{20,}/gi },
  { what: "a Discord bot token", pattern: /(?<![\w.-])[MNO][\w-]{23,27}\.[\w-]{6}\.[\w-]{27,45}(?![\w-])/g },
  { what: "a Discord server ID", pattern: /discord(?:app)?\.com\/(?:api\/(?:v\d+\/)?)?(?:channels|guilds|servers)\/\d{15,25}/gi },
];

/** What of [`DISCORD_SECRETS`] is in `text`, by name and place. The match itself is never repeated. */
export function discordSecrets(text: string): string[] {
  return DISCORD_SECRETS.flatMap(({ what, pattern }) => [...text.matchAll(pattern)].map((m) => `${what} at character ${m.index}`));
}

/**
 * Address parts that may not appear in a binary even on an allowlisted host: the app's own
 * update check (bot/src/updater.rs asks GitHub's API for the latest release). Nothing in the
 * Mac app calls it, and this keeps it that way. The releases page link in the update dialog
 * (github.com/.../releases/latest, opened in a browser on a click) is not the check.
 */
export const DENIED_URL_PARTS: readonly string[] = ["repos/Froztt13/BeastQuest/releases"];

/** Two strings side by side in the binary, read as one name. Read the context, then list the run. */
const ADJACENT = "text: adjacent strings in the app, read as one: ";

export const HOST_ALLOWLIST: Readonly<Record<string, string>> = {
  "auqw.github.io": "text: the name of a script collection on github.com (auqw/auqw.github.io)",
  // Seen in the release build of 20261222. A build that packs its strings differently fails here
  // until the new run is read and listed (and the old one removed).
  "www.aq.comaqwwiki.wikidot.com": `${ADJACENT}www.aq.com + aqwwiki.wikidot.com (the Help menu's links)`,
  "aqwwiki.wikidot.combeastquestcheck": `${ADJACENT}aqwwiki.wikidot.com + "BeastQuest", "Check for new versions"`,
  "aqwwiki.wikidot.comcheck": `${ADJACENT}aqwwiki.wikidot.com + "Check for new versions" (1.2.1 macOS string packing)`,
  "updiscord.comdiscordapp.com": `${ADJACENT}"up" + discord.com + discordapp.com (1.2.1 macOS string packing)`,
  "eload.github.com": `${ADJACENT}"eload" + github.com (1.2.1 Linux string packing)`,
  "4.cn": "false positive: ARM64 bl instruction bytes in Contents/MacOS/beastquest (1.2.2)",
  "ipv6.icanhazip.comstruct": `${ADJACENT}ipv6.icanhazip.com + "struct"`,
  // Contacted in normal use.
  "game.aq.com": "contacted: the game itself (version file, game movie and art), from Artix Entertainment",
  "api.github.com":
    "contacted: script library updates (bot/src/script_library/update.rs) look up each source's latest commit; the check at launch goes through the saved proxy only and does nothing without one, while a pressed download goes direct when no proxy is set or required",
  "codeload.github.com":
    "contacted: script library updates download one pinned commit's archive, only after the owner presses Download or Update: through the saved proxy when one is set, direct when none is set or required, refused when a required proxy is missing",
  "socket.aq.com": GAME_SERVER,
  "socket4.aq.com": GAME_SERVER,
  "socket5.aq.com": GAME_SERVER,
  "artix.aqw.aq.com": GAME_SERVER,
  "galanoth.aqw.aq.com": GAME_SERVER,
  "gravelyn.aqw.aq.com": GAME_SERVER,
  "twilly.aqw.aq.com": GAME_SERVER,
  "alteon.aqw.artix.com": GAME_SERVER,
  "asia.game.artix.com": GAME_SERVER,
  "ciscobinary.openh264.org":
    "contacted: Cisco's OpenH264 video decoder, only after it is turned on in Preferences (off at first), through the saved proxy; kept only if its sha256 matches the pin (bot/src/openh264.rs)",
  "discord.com":
    "contacted only with Discord alerts on: your own channel's webhook, by the proxy route when one is set (bot/src/alerts); also the fixed start of an invite address, opened in your browser only when you click it",
  "discordapp.com": "the same: Discord's older name, still found in webhook addresses people have saved",
  "api.ipify.org":
    "contacted only with a proxy set: the proxy gate's check of the address the proxy shows (through the proxy), at launch and every 15 s to 2 min, and Options > Proxy's test",
  "api6.ipify.org": "contacted only with a proxy set: the same check over IPv6, through the proxy",
  "ipv4.icanhazip.com":
    "contacted only with a proxy set: the gate's check of this Mac's own address (directly, to compare; a different service so no one service sees both)",
  "ipv6.icanhazip.com": "contacted only with a proxy set: the same check of this Mac's own address over IPv6, directly",
  "203.0.113.7": "text: a documentation example address (RFC 5737), the placeholder in Options > Privacy's home address box",
  "example.orgvalue1": "text: two adjacent strings in Ruffle's open dialog, the example.org placeholder and a cookie example (value1=cookie1), read as one",
  localhost: "text: this Mac only; the proxy example in Ruffle's open dialog (socks5://localhost:8080)",
  "ruffle.rsabout-ruffle-visit-github": "text: two adjacent strings, Ruffle's home page and a message id, read as one (\"rs\" is left off the TLD list so source file names are not read as hosts)",
  "aq.com":
    "text: the About window's link label (the link opens www.aq.com) and the proxy check's list of game domains, which a check address may never use",
  remotelocalwithfilelocaltrusted:
    "text: a lone \"http://\" prefix next to Flash's sandbox type names (remote, localWithFile, localTrusted), not a host",
  "127.0.0.1": "this Mac only: the loopback address (AI Control server, local proxy examples)",
  // Links that open in the browser only on a click.
  "www.aq.com": BROWSER_LINK,
  "aqwwiki.wikidot.com": BROWSER_LINK,
  "github.com": "text: source and credit links; opens in your browser only when you click it",
  "creativecommons.org": "text: the licence link in the AQW Wiki credit under AIO Beast; the app never contacts it",
  "ruffle.rs": "text: Ruffle's home page in credits and the version string",
  "discord.gg": "text: BeastQuest's two invites (Join our Discord, Request a script) and Ruffle's community link in the About credit; each opens in your browser only when you click it, and the app itself never contacts it",
  "opencollective.com": "text: Ruffle's sponsor link in the About credit; opens in your browser only when you click it",
  // Names that are never contacted.
  "2001:db8:1:200::": "text: the example address in the proxy help (2001:db8 is reserved for documentation)",
  "adobe.com": "text: an ActionScript namespace name",
  "www.adobe.com": "text: an ActionScript namespace name",
  "ns.adobe.com": "text: an Adobe AIR descriptor namespace name",
  "flash.net": "text: the ActionScript package name flash.net",
  "www.w3.org": "text: XML and shader-language namespace names",
  "www.apple.com": "text: the property list document type",
  "docs.rs": "text: a library's error message",
  "example.org": "text: a placeholder in Ruffle's open dialog",
  "blog.demofox.org": "text: a credit comment inside a bundled shader",
  "www.shadertoy.com": "text: a credit comment inside a bundled shader",
  "wiki.archlinux.org": "text: a comment inside the window library's input method code",
  "www.mpegla.com": "text: the OpenH264 licence notice",
  "www.openh264.org": "text: the OpenH264 licence notice",
  "loadall.so": "text: a file name in Lua's default library search path, not a host",
  "host": "text: the placeholder in the proxy help text (socks5h://host:1080)",
  "sourcegithub.com": "text: two adjacent strings, \"Upstream source\" and \"github.com/...\", read as one",
};

// ---------------------------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------------------------

/** Every address-like text in the helper's .NET files, read one by one (20261222). Exact entries only. */
const HELPER_HOST_GROUPS: ReadonlyArray<readonly [reason: string, literals: string]> = [
  ["an empty file version in .NET", "0.0.0.0"],
  ["a fragment of packed text in System.Private.Xml, not an address", "07.cc"],
  [
    "a .NET assembly version number",
    "1.0.0.0 10.0.0.0 11.0.0.0 13.0.0.0 16.0.0.0 2.0.0.0 2.1.0.0 3.0.0.0 3.5.0.0 4.0.0.0 4.0.1.0 4.2.1.0 " +
    "5.12.0.0 6.0.0.0 8.0.0.0 8.1.0.0 8.4.0.0 8.4.0.1",
  ],
  ["a certificate algorithm id (X25519)", "1.3.101.110"],
  ["the version number scripts are told (skua-runner --help)", "1.4.4.4"],
  [
    "a certificate field id (X.500 and X.509), not an address",
    "2.5.29.10 2.5.29.14 2.5.29.15 2.5.29.17 2.5.29.18 2.5.29.19 2.5.29.20 2.5.29.21 2.5.29.31 2.5.29.32 " +
    "2.5.29.33 2.5.29.35 2.5.29.36 2.5.29.37 2.5.29.54 2.5.4.10 2.5.4.100 2.5.4.104 2.5.4.105 2.5.4.11 " +
    "2.5.4.12 2.5.4.13 2.5.4.15 2.5.4.17 2.5.4.18 2.5.4.19 2.5.4.2 2.5.4.20 2.5.4.24 2.5.4.25 2.5.4.27 " +
    "2.5.4.3 2.5.4.4 2.5.4.41 2.5.4.42 2.5.4.43 2.5.4.44 2.5.4.46 2.5.4.5 2.5.4.51 2.5.4.54 2.5.4.6 " +
    "2.5.4.65 2.5.4.7 2.5.4.8 2.5.4.80 2.5.4.81 2.5.4.83 2.5.4.86 2.5.4.87 2.5.4.89 2.5.4.9 2.5.4.94 " +
    "2.5.4.95 2.5.4.97 2.5.4.98 2.5.4.99",
  ],
  [
    "a help link in a message or package description",
    "aka.ms developer.microsoft.com go.microsoft.com learn.microsoft.com msdn.microsoft.com " +
    "www.newtonsoft.com www.nuget.org",
  ],
  [
    "a link inside the file's own signing certificate",
    "cacerts.digicert.com crl.microsoft.com crl3.digicert.com crl4.digicert.com ocsp.digicert.com0a " +
    "ocsp.digicert.com0c ocsp.digicert.com0o ocsp.digicert.com0x www.digicert.com www.microsoft.com " +
    "www.microsoft.com0",
  ],
  ["XML collation name", "collations.microsoft.com"],
  [
    "XML namespace name",
    "exslt.org manifests.microsoft.com microsoft.com schemas.datacontract.org schemas.microsoft.com " +
    "schemas.xmlsoap.org",
  ],
  ["XML namespace name in Newtonsoft.Json", "james.newtonking.com"],
  ["the schema name in a Roslyn report format", "json.schemastore.org"],
  ["a counter name in System.Net.Quic (msquic.app.send_bytes)", "msquic.app"],
  ["the name of an old RSS document type", "my.netscape.com"],
  ["a file name in the .NET host (runtimeconfig.dev.json)", "runtimeconfig.dev"],
  ["a proxy scheme name in System.Net.Http", "socks4"],
  ["XML namespace fragments side by side", "www.w3.or.w3.org"],
  ["a fragment of packed text in Roslyn, not an address", "z.sh"],
  ["this Mac itself, in the runner's own description of a sandbox test (a TCP connect to ::1)", "::1"],
];

/**
 * Hosts that appear only in the C# helper's files, each with its reason. None is contacted:
 * the helper's sandbox denies every network operation (helper-sandbox check), so these are
 * text in the .NET runtime and the libraries it ships (error messages, XML namespaces,
 * documentation links). A host in the app or the CLI is checked against HOST_ALLOWLIST alone.
 */
export const HELPER_HOST_ALLOWLIST: Readonly<Record<string, string>> = Object.fromEntries(
  HELPER_HOST_GROUPS.flatMap(([reason, literals]) => literals.split(" ").map((l) => [l, reason])),
);

export type CheckStatus = "PASS" | "FAIL";

export interface CheckResult {
  readonly name: string;
  readonly status: CheckStatus;
  readonly summary: string;
  readonly evidence: readonly string[];
}

export interface AuditOptions {
  /** Tests use a disposable pack instead of the installed one. */
  readonly guidePath?: string;
  /** Manifest text (see `formatManifest`); `null` fails the manifest check. */
  readonly manifestText: string | null;
  readonly hostAllowlist: Readonly<Record<string, string>>;
  /** What identifies the builder (see scripts/identity.ts); none may appear in any file. */
  readonly identifiers: readonly Identifier[];
}

export interface BundleFile {
  /** Path relative to the bundle root, with "/" separators. */
  readonly path: string;
  readonly absolute: string;
  readonly kind: "macho" | "elf" | "file" | "symlink";
}

// ---------------------------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------------------------

class AuditError extends Error {}

function run(cmd: readonly string[], cwd?: string): { code: number; stdout: string; stderr: string } {
  const proc = Bun.spawnSync([...cmd], { cwd, stdout: "pipe", stderr: "pipe" });
  return {
    code: proc.exitCode ?? -1,
    stdout: proc.stdout.toString(),
    stderr: proc.stderr.toString(),
  };
}

function sha256(data: Uint8Array): string {
  return createHash("sha256").update(data).digest("hex");
}

const MACHO_MAGICS: ReadonlySet<number> = new Set([
  0xfeedface, 0xcefaedfe, 0xfeedfacf, 0xcffaedfe, 0xcafebabf, 0xbfbafeca,
]);

/** Mach-O (thin or universal). 0xcafebabe is shared with Java class files: a universal
 * binary holds few architectures, a class file has its version number there instead. */
export function isMachO(bytes: Uint8Array): boolean {
  if (bytes.length < 8) return false;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const magic = view.getUint32(0, false);
  if (MACHO_MAGICS.has(magic)) return true;
  if (magic === 0xcafebabe) return view.getUint32(4, false) < 20;
  if (magic === 0xbebafeca) return view.getUint32(4, true) < 20;
  return false;
}

/** Everything under `root`. Linux programs are only told apart in a Linux package. */
export function listBundle(root: string, linux = false): BundleFile[] {
  const out: BundleFile[] = [];
  const walk = (dir: string): void => {
    for (const name of readdirSync(dir).sort()) {
      const absolute = join(dir, name);
      const rel = relative(root, absolute).split(sep).join("/");
      const stat = lstatSync(absolute);
      if (stat.isSymbolicLink()) {
        out.push({ path: rel, absolute, kind: "symlink" });
      } else if (stat.isDirectory()) {
        walk(absolute);
      } else if (stat.isFile()) {
        const head = readPrefix(absolute, 8);
        out.push({ path: rel, absolute, kind: isMachO(head) ? "macho" : linux && isElf(head) ? "elf" : "file" });
      } else {
        throw new AuditError(`unexpected file type (not file, folder or link): ${rel}`);
      }
    }
  };
  walk(root);
  return out;
}

/**
 * Runs of printable ASCII, like `strings -a -n 4`. With `shortCStrings`, a three-character run
 * ("::1") is kept too, but only between NUL bytes: code and signatures spell three characters by
 * chance all the time.
 */
export function printableStrings(bytes: Uint8Array, minLength = 4, shortCStrings = false): string[] {
  return printableRuns(bytes, minLength, shortCStrings).map((run) => run.text);
}

/** The runs of `printableStrings`, each with the byte it starts at. */
function printableRuns(bytes: Uint8Array, minLength: number, shortCStrings: boolean): Array<{ start: number; text: string }> {
  const out: Array<{ start: number; text: string }> = [];
  let start = -1;
  for (let i = 0; i <= bytes.length; i++) {
    const b = i < bytes.length ? bytes[i]! : 0;
    const printable = (b >= 0x20 && b <= 0x7e) || b === 0x09;
    if (printable) {
      if (start < 0) start = i;
    } else if (start >= 0) {
      const shortCString = shortCStrings && i - start === 3 && start > 0 && bytes[start - 1] === 0 && b === 0;
      if (i - start >= minLength || shortCString) out.push({ start, text: Buffer.from(bytes.subarray(start, i)).toString("latin1") });
      start = -1;
    }
  }
  return out;
}

/** Runs of ASCII stored as UTF-16LE (the string tables of .NET assemblies). */
export function utf16Strings(bytes: Uint8Array, minLength = 4): string[] {
  const out: string[] = [];
  for (const start of [0, 1]) {
    let run: number[] = [];
    // One step past the last whole code unit, so a run at the very end is kept.
    for (let i = start; i <= bytes.length; i += 2) {
      const whole = i + 1 < bytes.length;
      const lo = whole ? bytes[i]! : 0;
      const hi = whole ? bytes[i + 1]! : 1;
      if (hi === 0 && ((lo >= 0x20 && lo <= 0x7e) || lo === 0x09)) {
        run.push(lo);
      } else {
        if (run.length >= minLength) out.push(Buffer.from(run).toString("latin1"));
        run = [];
      }
    }
  }
  return out;
}

export function inHelper(file: { readonly path: string }): boolean {
  return file.path.startsWith(HELPER_DIR) || linuxHelper.has(file.path);
}

export interface ByteRange {
  readonly start: number;
  /** One past the last byte. */
  readonly end: number;
}

/** Hash size in bytes by CodeDirectory hash type: SHA-1, SHA-256, SHA-256 cut to 20, SHA-384. */
const SIGNATURE_HASH_SIZES: Readonly<Record<number, number>> = { 1: 20, 2: 32, 3: 20, 4: 48 };

/**
 * Where the hash slots of a Mach-O file's code signatures are, in every architecture slice. The
 * slots hold only hashes, which differ in every build and now and then spell a short host name.
 * The rest of the signature (identifier, team, requirements, entitlements) is not included.
 *
 * Empty when any header is damaged or unusual, so that the whole file is read as text. The slots
 * must be exactly one hash per page of the code before the signature. That they are the right
 * hashes is for `codesign --verify` in the signature check.
 */
export function signatureHashRanges(bytes: Uint8Array): ByteRange[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  try {
    return machoSlices(view).flatMap((slice) => sliceHashRanges(view, slice));
  } catch (e) {
    // RangeError: a header points outside the file.
    if (e instanceof SignatureLayoutError || e instanceof RangeError) return [];
    throw e;
  }
}

class SignatureLayoutError extends Error {}

function layout(ok: boolean, what: string): void {
  if (!ok) throw new SignatureLayoutError(what);
}

/** Sorted by start; throws when two overlap. */
function separate(ranges: ByteRange[], what: string): ByteRange[] {
  const sorted = [...ranges].sort((a, b) => a.start - b.start);
  for (let i = 1; i < sorted.length; i++) layout(sorted[i]!.start >= sorted[i - 1]!.end, `${what} overlap`);
  return sorted;
}

/** The architecture slices of a universal file, or the whole of a thin one. */
function machoSlices(view: DataView): ByteRange[] {
  const magic = view.getUint32(0, false);
  if (magic !== 0xcafebabe && magic !== 0xcafebabf) return [{ start: 0, end: view.byteLength }];
  const wide = magic === 0xcafebabf;
  const count = view.getUint32(4, false);
  const tableEnd = 8 + count * (wide ? 32 : 20);
  layout(count > 0 && tableEnd <= view.byteLength, "architecture table");
  const slices: ByteRange[] = [];
  for (let i = 0; i < count; i++) {
    const at = 8 + i * (wide ? 32 : 20);
    const start = wide ? Number(view.getBigUint64(at + 8, false)) : view.getUint32(at + 8, false);
    const size = wide ? Number(view.getBigUint64(at + 16, false)) : view.getUint32(at + 12, false);
    layout(start >= tableEnd && size > 0 && start + size <= view.byteLength, "architecture slice");
    slices.push({ start, end: start + size });
  }
  return separate(slices, "architecture slices");
}

function sliceHashRanges(view: DataView, slice: ByteRange): ByteRange[] {
  const magic = view.getUint32(slice.start, true);
  // Little-endian 64-bit and 32-bit: every architecture macOS still runs.
  layout(magic === 0xfeedfacf || magic === 0xfeedface, "slice header");
  const commands = slice.start + (magic === 0xfeedfacf ? 32 : 28);
  const count = view.getUint32(slice.start + 16, true);
  const commandsEnd = commands + view.getUint32(slice.start + 20, true);
  layout(commandsEnd <= slice.end, "load commands");
  let signature: ByteRange | null = null;
  let at = commands;
  for (let i = 0; i < count; i++) {
    layout(at + 8 <= commandsEnd, "load command");
    const size = view.getUint32(at + 4, true);
    layout(size >= 8 && at + size <= commandsEnd, "load command size");
    if (view.getUint32(at, true) === 0x1d /* LC_CODE_SIGNATURE */) {
      layout(signature === null && size === 16, "signature command");
      const start = slice.start + view.getUint32(at + 8, true);
      signature = { start, end: start + view.getUint32(at + 12, true) };
    }
    at += size;
  }
  if (signature === null) return [];
  // A signature is always the last thing in its slice.
  layout(signature.start >= commandsEnd && signature.end === slice.end, "signature place");

  // From here on every number is big-endian.
  const base = signature.start;
  layout(view.getUint32(base, false) === 0xfade0cc0, "signature header");
  const total = view.getUint32(base + 4, false);
  const parts = view.getUint32(base + 8, false);
  const indexEnd = 12 + parts * 8;
  layout(indexEnd <= total && base + total <= signature.end, "signature size");
  const blobs: ByteRange[] = [];
  for (let i = 0; i < parts; i++) {
    const offset = view.getUint32(base + 16 + i * 8, false);
    layout(offset >= indexEnd && offset + 8 <= total, "signature part");
    const size = view.getUint32(base + offset + 4, false);
    layout(size >= 8 && offset + size <= total, "signature part size");
    blobs.push({ start: base + offset, end: base + offset + size });
  }
  return separate(blobs, "signature parts")
    .filter((blob) => view.getUint32(blob.start, false) === 0xfade0c02)
    .map((blob) => codeDirectoryHashes(view, blob, signature.start - slice.start));
}

/** The hash slots of one CodeDirectory, whose signature covers `codeSize` bytes. */
function codeDirectoryHashes(view: DataView, blob: ByteRange, codeSize: number): ByteRange {
  const field = (offset: number): number => view.getUint32(blob.start + offset, false);
  const version = field(8);
  const headerSize = version >= 0x20500 ? 96 : version >= 0x20400 ? 88 : version >= 0x20300 ? 64 : version >= 0x20200 ? 52 : version >= 0x20100 ? 48 : 44;
  layout(blob.start + headerSize <= blob.end, "code directory header");
  const hashSize = view.getUint8(blob.start + 36);
  layout(SIGNATURE_HASH_SIZES[view.getUint8(blob.start + 37)] === hashSize, "hash type");
  const pageBits = view.getUint8(blob.start + 39);
  layout(pageBits === 0 || (pageBits >= 12 && pageBits <= 16), "page size");
  // Page lists with gaps are not used on macOS.
  layout(version < 0x20100 || field(44) === 0, "scatter list");
  const wideLimit = version >= 0x20300 ? Number(view.getBigUint64(blob.start + 56, false)) : 0;
  layout((wideLimit === 0 ? field(32) : wideLimit) === codeSize, "signed size");
  const codeSlots = field(28);
  layout(codeSlots === (pageBits === 0 ? 1 : Math.ceil(codeSize / 2 ** pageBits)), "hash count");

  // The names come before the slots; the special slots end where the page slots start.
  let namesEnd = headerSize;
  for (const name of [field(20), version >= 0x20200 ? field(48) : 0]) {
    if (name === 0) continue;
    layout(name >= headerSize && blob.start + name < blob.end, "name");
    let end = blob.start + name;
    while (end < blob.end && view.getUint8(end) !== 0) end++;
    layout(end < blob.end, "name end");
    namesEnd = Math.max(namesEnd, end + 1 - blob.start);
  }
  const first = field(16) - field(24) * hashSize;
  const last = field(16) + codeSlots * hashSize;
  layout(first >= namesEnd && blob.start + last <= blob.end, "hash slots");
  return { start: blob.start + first, end: blob.start + last };
}

/** The Mach-O file type (2 program, 6 library), from the header of a thin 64-bit file. */
export function machoFileType(path: string): number {
  const head = readPrefix(path, 16);
  const view = new DataView(head.buffer, head.byteOffset, head.byteLength);
  if (view.getUint32(0, false) === 0xcffaedfe) return view.getUint32(12, true);
  // Universal or 32-bit: ask otool (one header line per architecture; all must agree).
  const r = run(["otool", "-h", path]);
  const types = new Set(
    r.stdout
      .split("\n")
      .map((l) => l.trim().split(/\s+/))
      .filter((f) => f[0]?.startsWith("0x") === true && f.length >= 5)
      .map((f) => Number(f[4])),
  );
  if (types.size !== 1) throw new AuditError(`cannot tell what kind of Mach-O ${path} is`);
  return [...types][0]!;
}

/** sha256 of a binary's code with its signature removed (an ad hoc signature differs each time). */
export function unsignedCodeSha256(path: string): string {
  const dir = mkdtempSync(join(tmpdir(), "bq-audit-code-"));
  try {
    const copy = join(dir, "code");
    copyFileSync(path, copy);
    const r = run(["codesign", "--remove-signature", copy]);
    if (r.code !== 0 && !/not signed/.test(r.stderr)) throw new AuditError(`codesign --remove-signature failed on ${path}: ${r.stderr.trim()}`);
    return sha256(readLimited(copy));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const MAX_SWF_BYTES = 256 * 1024 * 1024;

/** Finds zlib-compressed SWF movies ("CWS" header) inside a binary and inflates them. */
export function embeddedSwfs(bytes: Uint8Array, budget = new ExpansionBudget()): Uint8Array[] {
  const out: Uint8Array[] = [];
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  for (let i = 0; i + 8 < bytes.length; i++) {
    if (bytes[i] !== 0x43 || bytes[i + 1] !== 0x57 || bytes[i + 2] !== 0x53) continue; // "CWS"
    const version = bytes[i + 3]!;
    if (version < 6 || version > 50) continue;
    const declared = view.getUint32(i + 4, true);
    // The two-byte zlib header must be divisible by 31. A stray CWS alone is not a movie.
    if (bytes[i + 8] !== 0x78 || i + 10 > bytes.length || view.getUint16(i + 8) % 31 !== 0) continue;
    if (declared < 16 || declared > MAX_SWF_BYTES) throw new AuditError("Invalid embedded SWF length");
    out.push(budget.inflate(inflateSync, bytes.subarray(i + 8), declared - 8).data);
  }
  return out;
}

/**
 * The gzip members inside a program (the wiki facts are thousands of them), opened. Packed bytes
 * spell short host names by chance, so the text scans read what a member holds in place of its
 * bytes. Only a member whose own checksum and length match counts, so nothing else is left out.
 */
export function embeddedGzips(bytes: Uint8Array, budget = new ExpansionBudget()): Array<{ start: number; end: number; data: Uint8Array }> {
  const out: Array<{ start: number; end: number; data: Uint8Array }> = [];
  const all = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const magic = Buffer.from([0x1f, 0x8b, 0x08, 0x00]);
  for (let i = all.indexOf(magic); i >= 0; i = all.indexOf(magic, i)) {
    const start = i;
    i += magic.length;
    let member: { data: Uint8Array; used: number };
    try {
      const r = inflateRawSync(all.subarray(start + 10), { info: true, maxOutputLength: MAX_SWF_BYTES }) as unknown as {
        buffer: Buffer;
        engine: { bytesWritten: number };
      };
      member = { data: r.buffer, used: r.engine.bytesWritten };
    } catch {
      continue; // not a member: its bytes stay in the scans
    }
    const tail = start + 10 + member.used;
    if (tail + 8 > all.length || all.readUInt32LE(tail) !== crc32(member.data) || all.readUInt32LE(tail + 4) !== member.data.length) continue;
    budget.reserve(member.data.length);
    out.push({ start, end: tail + 8, data: member.data });
    i = tail + 8;
  }
  return out;
}

/**
 * Where LZMA-packed Flash movies ("ZWS" header) start inside a file. Nothing here can open one. A
 * stray "ZWS" is not a movie: the version, length and LZMA settings must be possible, and the packed
 * data of a real one always starts with a zero byte.
 */
export function lzmaSwfOffsets(bytes: Uint8Array): number[] {
  const out: number[] = [];
  const data = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  for (let i = data.indexOf("ZWS", 0, "latin1"); i >= 0 && i + 17 < data.length; i = data.indexOf("ZWS", i + 1, "latin1")) {
    const version = data[i + 3]!;
    if (version >= 6 && version <= 50 && data.readUInt32LE(i + 4) >= 16 && data[i + 12]! < 225 && data[i + 17] === 0) out.push(i);
  }
  return out;
}

// ---------------------------------------------------------------------------------------------
// Network literal extraction
// ---------------------------------------------------------------------------------------------

// Literals in a Rust binary are not NUL-terminated, so neighbours run together
// ("https://a.comhttps://b.com"): a host stops before the next scheme.
const SCHEMES = "https?|wss?|ftp|socks5h?|socks4a?|tcp|udp|rtmpe?|rtmpt";
const URL_RE = new RegExp(
  // No word boundary before the scheme: strings in a binary are packed back to back
  // ("...ipify.orghttps://next.host"), and each URL must still be seen.
  String.raw`(?:${SCHEMES}):\/\/(\[[a-f0-9:.]+\]|(?:(?!(?:${SCHEMES}):\/\/)[^\s"'<>\\\x60/?#|{}\[\]^(),;=&])+)`,
  "gi",
);
// Keep Rust namespace separators out of the address list.
const IPV6_RE = /(?<![\w:])([a-f\d:]{2,39}(?:\.\d{1,3}){0,3})(?![\w:])/gi;
function ipv6Host(value: string): string | null {
  if (!isIPv6(value)) return null;
  return new URL("http://[" + value + "]/").hostname.slice(1, -1);
}
/** "::1" as a word of its own. */
const IPV6_LOOPBACK_RE = /(?<![^\s"'`(),;=/])::1(?![^\s"'`(),;=/])/;
/**
 * Whether an address outside a URL and brackets has at least three written groups (an IPv4 tail
 * is two). Shorter forms ("::d", "23::32") are what random bytes and Rust paths look like.
 */
function writtenOut(address: string): boolean {
  const groups = address.split(":").filter((group) => group !== "");
  return groups.length + (address.includes(".") ? 1 : 0) >= 3;
}
const IPV4_RE = /(?<![\d.])(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?![\d.])/g;
const TLDS = [
  "com", "net", "org", "io", "gg", "dev", "app", "co", "me", "info", "xyz", "us", "uk",
  "de", "ru", "cn", "tv", "cc", "ai", "so", "to", "ly", "sh", "gl", "eu", "fr", "jp",
  "kr", "biz", "cloud", "site", "online", "live", "page", "link",
];
const HOST_RE = new RegExp(
  String.raw`(?<![A-Za-z0-9_.@-])((?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:${TLDS.join("|")}))(?=(?:${SCHEMES}):\/\/|[^A-Za-z0-9_-]|$)`,
  "g",
);

export interface NetworkLiterals {
  /** host (lowercase) -> one example string it was found in */
  readonly hosts: Map<string, string>;
}

function normalizeHost(raw: string): string | null {
  let host = raw.toLowerCase();
  const at = host.lastIndexOf("@");
  if (at >= 0) host = host.slice(at + 1);
  if (host.startsWith("[")) return ipv6Host(host.slice(1, host.indexOf("]")));
  if (isIPv6(host)) return ipv6Host(host);
  const colon = host.indexOf(":");
  if (colon >= 0) host = host.slice(0, colon);
  host = host.replace(/\.+$/, "");
  if (host.length === 0) return null;
  // Format strings and templates ("{}", "%s", "$host") are not destinations.
  if (/[%${}*]/.test(host)) return null;
  return host;
}

export function extractNetworkLiterals(strings: Iterable<string>): NetworkLiterals {
  const hosts = new Map<string, string>();
  const add = (host: string | null, context: string): void => {
    if (host === null || hosts.has(host)) return;
    hosts.set(host, context.length > 160 ? `${context.slice(0, 157)}...` : context);
  };
  for (const s of strings) {
    for (const m of s.matchAll(URL_RE)) add(normalizeHost(m[1]!), s);
    for (const m of s.matchAll(/\[([a-f\d:.]+)\]/gi)) add(ipv6Host(m[1]!), s);
    for (const m of s.matchAll(IPV6_RE)) {
      if (writtenOut(m[1]!)) add(ipv6Host(m[1]!), s);
    }
    if (IPV6_LOOPBACK_RE.test(s)) add("::1", s);
    for (const m of s.matchAll(IPV4_RE)) {
      const octets = [m[1], m[2], m[3], m[4]].map((o) => Number(o));
      if (octets.every((o) => o <= 255) && m.slice(1, 5).every((o) => o!.length === 1 || !o!.startsWith("0"))) {
        add(octets.join("."), s);
      }
    }
    for (const m of s.matchAll(HOST_RE)) add(normalizeHost(m[1]!), s);
  }
  return { hosts };
}

/**
 * Whether `host` is on the list: the whole name, exactly. Literals in a binary are packed back to
 * back, so two can read as one name; each such run is its own HOST_ALLOWLIST entry (ADJACENT),
 * never a rule, because "www.aq.com" + "munity" is also the real domain www.aq.community.
 */
export function hostAllowed(host: string, allowlist: Readonly<Record<string, string>>): boolean {
  if (Object.hasOwn(allowlist, host)) return true;
  const ip = ipv6Host(host);
  return ip !== null && Object.keys(allowlist).some(key => ipv6Host(key.replace(/^\[|\]$/g, "")) === ip);
}

// ---------------------------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------------------------

/** One line per file: "<sha256>  <path>" for content files, "macho  <path>" for binaries
 * (their bytes change with every build), "link -> <target>  <path>" for symlinks and
 * "signature  <path>" for the code signature files that codesign writes. */
export function manifestLine(file: BundleFile): string {
  if (file.kind === "symlink") return `link:${readlinkSync(file.absolute)}  ${file.path}`;
  // The helper's binaries are not rebuilt by this build: their code is pinned.
  if (file.kind === "macho" && inHelper(file)) return `code:${unsignedCodeSha256(file.absolute)}  ${file.path}`;
  if (file.kind === "macho" || file.kind === "elf") return `${file.kind}  ${file.path}`;
  if (file.path.startsWith("Contents/_CodeSignature/")) return `signature  ${file.path}`;
  return `${sha256(readLimited(file.absolute))}  ${file.path}`;
}

export function formatManifest(files: readonly BundleFile[]): string {
  const header = [
    "# BeastQuest.app release manifest, checked by scripts/audit-release.ts.",
    "# Every file in the bundle: sha256 (content files), macho (binaries; rebuilt each time),",
    "# code:<sha256 of the code without its signature> (the C# helper's binaries),",
    "# signature (written by codesign) or link:<target> (symlinks). Regenerate with",
    "#   bun scripts/audit-release.ts <App> --write-manifest",
    "# and read the diff before committing it.",
  ];
  return `${[...header, ...files.map(manifestLine)].join("\n")}\n`;
}

function parseManifest(text: string): Map<string, string> {
  const entries = new Map<string, string>();
  for (const raw of text.split("\n")) {
    const line = raw.trimEnd();
    if (line === "" || line.startsWith("#")) continue;
    const split = line.indexOf("  ");
    if (split <= 0) throw new AuditError(`manifest line is malformed: ${line}`);
    entries.set(line.slice(split + 2), line.slice(0, split));
  }
  return entries;
}

// ---------------------------------------------------------------------------------------------
// Checks
// ---------------------------------------------------------------------------------------------

function pass(name: string, summary: string, evidence: string[] = []): CheckResult {
  return { name, status: "PASS", summary, evidence };
}
function fail(name: string, summary: string, evidence: string[]): CheckResult {
  return { name, status: "FAIL", summary, evidence };
}

function undefinedSymbols(path: string): string[] {
  const r = run(["nm", "-u", "-j", path]);
  if (r.code !== 0) throw new AuditError(`nm -u failed on ${path}: ${r.stderr.trim()}`);
  return r.stdout.split("\n").map((s) => s.trim()).filter((s) => s.length > 0);
}

function checkForbiddenApis(
  machos: readonly BundleFile[],
  helperData: readonly BundleFile[],
  stringsOf: (f: BundleFile) => string[],
  importsOf: (f: BundleFile) => string[] = (f) => undefinedSymbols(f.absolute),
  forbidden: readonly string[] = FORBIDDEN_APIS,
): CheckResult {
  const evidence: string[] = [];
  let imports = 0;
  for (const file of machos) {
    const symbols = importsOf(file);
    imports += symbols.length;
    for (const symbol of symbols) {
      const hit = forbidden.find((api) => symbol.includes(api));
      if (hit !== undefined) evidence.push(`${file.path}: imports ${symbol}`);
    }
  }
  for (const file of [...machos, ...helperData]) {
    for (const s of stringsOf(file)) {
      const hit = forbidden.find((api) => s.includes(api));
      if (hit !== undefined) evidence.push(`${file.path}: string names ${hit}: "${s.slice(0, 120)}"`);
    }
  }
  const scope = `${machos.length} binaries and ${helperData.length} helper assemblies, ${imports} imported symbols, ${forbidden.length} forbidden names`;
  return evidence.length === 0
    ? pass("forbidden-apis", `none found (${scope})`)
    : fail("forbidden-apis", `${evidence.length} hit(s) (${scope})`, evidence);
}

function checkLinkedLibraries(machos: readonly BundleFile[], files: readonly BundleFile[]): CheckResult {
  const siblings = new Set(files.filter(inHelper).map((f) => f.path));
  const evidence: string[] = [];
  const failures: string[] = [];
  for (const file of machos) {
    const r = run(["otool", "-L", file.absolute]);
    if (r.code !== 0) throw new AuditError(`otool -L failed on ${file.path}: ${r.stderr.trim()}`);
    const libs = r.stdout
      .split("\n")
      .slice(1)
      .map((l) => l.trim().replace(/\s+\(compatibility.*$/, ""))
      .filter((l) => l.length > 0 && !l.endsWith(":"));
    const helper = inHelper(file);
    if (helper) {
      // A library's own install name is printed first; it is not a link.
      const id = run(["otool", "-D", file.absolute]).stdout.split("\n").slice(1).map((l) => l.trim()).find((l) => l.length > 0);
      if (id !== undefined && libs[0] === id) libs.shift();
      const rpaths = run(["otool", "-l", file.absolute]).stdout.split("\n").filter((l) => l.trim() === "cmd LC_RPATH").length;
      if (rpaths > 0) failures.push(`${file.path}: has ${rpaths} library search path(s) (LC_RPATH)`);
    }
    evidence.push(`${file.path}: ${libs.length} libraries`);
    for (const lib of libs) {
      const system = lib.startsWith("/usr/lib/") || lib.startsWith("/System/Library/");
      const besideIt = helper && /^@loader_path\/[^/]+$/.test(lib) && siblings.has(`${HELPER_DIR}${lib.slice("@loader_path/".length)}`);
      if (!system && !besideIt) failures.push(`${file.path}: links a non-system library: ${lib}`);
      const banned = FORBIDDEN_FRAMEWORKS.find((f) => lib.includes(f));
      if (banned !== undefined) failures.push(`${file.path}: links ${banned}`);
    }
  }
  return failures.length === 0
    ? pass("linked-libraries", "only system libraries (and, in the C# helper, files beside each other), none forbidden", evidence)
    : fail("linked-libraries", `${failures.length} problem(s)`, failures);
}

function checkBuilderIdentity(
  files: readonly BundleFile[],
  bytesOf: (f: BundleFile) => Uint8Array,
  options: AuditOptions,
  root: string,
  budget: ExpansionBudget,
): CheckResult {
  const evidence: string[] = [];
  const leftOut: string[] = [];
  let count = 0;
  const scan = (label: string, text: string) => {
    count++;
    for (const hit of scanForIdentity(label, text, options.identifiers)) evidence.push(formatHit(hit));
  };
  const scanBytes = (label: string, bytes: Uint8Array) => {
    scan(label, Buffer.from(bytes.buffer, bytes.byteOffset, bytes.length).toString("latin1"));
    for (const [encoding, text] of decodedText(bytes, options.identifiers)) scan(label + " (" + encoding + ")", text);
  };
  scan("file names", files.map(f => f.path).join("\n"));
  for (const file of files) {
    if (file.kind === "symlink") {
      scan(file.path + " (link target)", readlinkSync(file.absolute));
      continue;
    }
    // Programs are read as they are. Any other file is opened first, however deeply it is packed.
    let parts: Array<{ label: string; bytes: Uint8Array; text?: string }>;
    if (file.kind === "macho" || file.kind === "elf") {
      parts = [{ label: file.path, bytes: bytesOf(file) }];
    } else {
      try {
        parts = contentsOf(file.path, bytesOf(file), 0, budget);
      } catch (e) {
        if (!(e instanceof PackedFileError || e instanceof ZipReadError)) throw e;
        evidence.push(`${file.path}: could not be opened, so it was not checked (${e.message})`);
        continue;
      }
    }
    for (const part of parts) {
      const { bytes, masked } = maskKnownData(part.bytes);
      for (const m of masked) leftOut.push(`${part.label}: left out of the text scans: ${m}`);
      scanBytes(part.label, bytes);
      // A zip's records are also searched joined together, as a name can run across two of them.
      if (part.text !== undefined && part.text.length > part.bytes.length) scan(part.label + " (records)", part.text);
      for (const swf of embeddedSwfs(bytes, budget)) scanBytes(part.label + " (embedded SWF)", swf);
      const packed = embeddedGzips(bytes, budget);
      if (packed.length) scanBytes(part.label + " (packed data)", Buffer.concat(packed.flatMap(({ data }) => [data, Buffer.alloc(1)])));
      for (const at of lzmaSwfOffsets(bytes)) {
        evidence.push(`${part.label}: holds an LZMA-packed Flash movie at byte ${at}, which can't be opened here, so it was not checked`);
      }
      const meta = pngMetadata(bytes, budget);
      if (meta.length) scan(part.label + " (image metadata)", meta.join("\n"));
    }
  }
  // Only macOS has this tool. On Linux the package-layout check refuses any attribute.
  if (process.platform === "darwin") {
    const xattrs = run(["xattr", "-r", "-l", root]);
    if (xattrs.code !== 0 || xattrs.stderr.trim()) return fail("builder-identity", "Could not inspect extended attributes", []);
    scan("extended attributes", xattrs.stdout.split(root).join("<App>"));
  }
  const looked = [...new Set(options.identifiers.map((i) => i.source))];
  const scope =
    `${count} sources (files and what is packed in them, embedded movies, image metadata, file names, extended attributes); ` +
    `looked for any /Users/<name>/ or /home/<name>/ path and ${looked.join(", ")}`;
  return evidence.length === 0
    ? pass("builder-identity", `none found (${scope})`, leftOut)
    : fail("builder-identity", `${evidence.length} hit(s) (${scope})`, [...evidence, ...leftOut]);
}

function readPlist(path: string): Record<string, unknown> {
  const r = run(["plutil", "-convert", "json", "-o", "-", path]);
  if (r.code !== 0) throw new AuditError(`plutil could not read ${path}: ${r.stderr.trim()}`);
  const parsed: unknown = JSON.parse(r.stdout);
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new AuditError(`${path} is not a dictionary plist`);
  }
  return parsed as Record<string, unknown>;
}

function checkInfoPlists(files: readonly BundleFile[]): CheckResult {
  const plists = files.filter((f) => f.kind === "file" && basename(f.path) === "Info.plist");
  if (plists.length === 0) return fail("info-plist", "no Info.plist in the bundle", []);
  const failures: string[] = [];
  const evidence: string[] = [];
  for (const file of plists) {
    const plist = readPlist(file.absolute);
    const keys = Object.keys(plist);
    evidence.push(`${file.path}: ${keys.length} keys`);
    for (const key of keys) {
      if (key.endsWith(USAGE_DESCRIPTION_SUFFIX)) {
        if (!ALLOWED_USAGE_DESCRIPTIONS.includes(key)) failures.push(`${file.path}: usage description ${key} is not allowed`);
        continue;
      }
      if (key === URL_SCHEME_KEY) {
        const schemes = JSON.stringify(plist[key]).match(/"CFBundleURLSchemes":\[([^\]]*)\]/g) ?? [JSON.stringify(plist[key])];
        for (const s of schemes) {
          const names = [...s.matchAll(/"([^"]+)"/g)].map((m) => m[1]!).filter((n) => n !== "CFBundleURLSchemes");
          for (const n of names) if (!ALLOWED_URL_SCHEMES.includes(n)) failures.push(`${file.path}: URL scheme "${n}" is not allowed`);
        }
        if (schemes.length === 0) failures.push(`${file.path}: ${URL_SCHEME_KEY} present`);
        continue;
      }
      if (key === BACKGROUND_MODE_KEY) {
        const modes = Array.isArray(plist[key]) ? (plist[key] as unknown[]).map(String) : [String(plist[key])];
        for (const m of modes) if (!ALLOWED_BACKGROUND_MODES.includes(m)) failures.push(`${file.path}: background mode "${m}" is not allowed`);
        continue;
      }
      if (LOGIN_ITEM_KEYS.includes(key)) {
        if (!ALLOWED_LOGIN_ITEM_KEYS.includes(key)) failures.push(`${file.path}: login-item key ${key} is not allowed`);
        continue;
      }
      if (key === "LSEnvironment") {
        const env = plist[key];
        if (typeof env !== "object" || env === null || Array.isArray(env)) {
          failures.push(`${file.path}: LSEnvironment is not a dictionary`);
          continue;
        }
        for (const [name, value] of Object.entries(env as Record<string, unknown>)) {
          if (!Object.hasOwn(ALLOWED_LAUNCH_ENV, name)) failures.push(`${file.path}: launch environment variable ${name} is not allowed`);
          else evidence.push(`${file.path}: LSEnvironment ${name}=${String(value)} (${ALLOWED_LAUNCH_ENV[name]})`);
        }
        continue;
      }
      if (!REVIEWED_PLIST_KEYS.includes(key)) failures.push(`${file.path}: key ${key} is not on the reviewed list`);
    }
  }
  return failures.length === 0
    ? pass("info-plist", "every key reviewed; no usage descriptions, URL schemes, background modes or login items", evidence)
    : fail("info-plist", `${failures.length} problem(s)`, failures);
}

function checkManifest(files: readonly BundleFile[], manifestText: string | null): CheckResult {
  if (manifestText === null) return fail("manifest", "no manifest to compare against", []);
  const expected = parseManifest(manifestText.split("\n").filter((l) => !isLinuxLine(l)).join("\n"));
  const failures: string[] = [];
  const seen = new Set<string>();
  for (const file of files) {
    seen.add(file.path);
    const want = expected.get(file.path);
    if (want === undefined) {
      failures.push(`unexpected file: ${file.path}`);
      continue;
    }
    const got = manifestLine(file).split("  ")[0]!;
    if (got !== want) failures.push(`changed: ${file.path} (manifest ${want.slice(0, 16)}, found ${got.slice(0, 16)})`);
  }
  for (const path of expected.keys()) if (!seen.has(path)) failures.push(`missing: ${path}`);
  return failures.length === 0
    ? pass("manifest", `${files.length} files match the manifest`)
    : fail("manifest", `${failures.length} difference(s)`, failures);
}

function checkNetworkLiterals(
  machos: readonly BundleFile[],
  helperData: readonly BundleFile[],
  stringsOf: (f: BundleFile) => string[],
  textBytesOf: (f: BundleFile) => Uint8Array,
  bytesOf: (f: BundleFile) => Uint8Array,
  allowlist: Readonly<Record<string, string>>,
  budget: ExpansionBudget,
): CheckResult {
  // helperOnly: every file the host was found in is part of the C# helper.
  const found = new Map<string, { file: string; context: string; helperOnly: boolean }>();
  // Host names that signature hashes spell, and the last file each was in.
  const byChance = new Map<string, string>();
  const codePieces = new Set<string>();
  const add = (file: BundleFile, label: string, host: string, context: string): void => {
    const seen = found.get(host);
    if (seen === undefined) found.set(host, { file: label, context, helperOnly: inHelper(file) });
    else if (!inHelper(file) && seen.helperOnly) found.set(host, { file: label, context, helperOnly: false });
  };
  let swfs = 0;
  let gzips = 0;
  for (const file of [...machos, ...helperData]) {
    const sources: Array<{ label: string; strings: string[] }> = [];
    const hashes = file.kind === "macho" ? signatureHashRanges(bytesOf(file)) : [];
    const packed = file.kind === "macho" || file.kind === "elf" ? embeddedGzips(bytesOf(file), budget) : [];
    let textBytes = textBytesOf(file);
    if (packed.length > 0) {
      textBytes = textBytes.slice();
      for (const { start, end } of packed) textBytes.fill(0, start, end);
      gzips += packed.length;
      sources.push({ label: `${file.path} (packed data)`, strings: packed.flatMap(({ data }) => printableStrings(data, 4)) });
    }
    if (hashes.length === 0) {
      const strings = file.kind !== "elf" ? (packed.length > 0 ? printableStrings(textBytes, 4, true) : stringsOf(file)) : printableRuns(textBytes, 4, true).flatMap(({ start, text }) => {
        // The Linux box reads this loader cache. Only this absolute path is
        // metadata, so a real URL containing the host ld.so is still checked.
        const { rest, pieces } = cutConstantPieces(text.replaceAll("/etc/ld.so.cache", "/etc/ld_so_cache"), start);
        for (const piece of pieces) codePieces.add(`"${piece}": ${LINUX_CONSTANT_PIECES[piece]}, in the table of constants`);
        return rest;
      });
      const pieces = file.kind === "elf" ? strings.filter((s) => Object.hasOwn(LINUX_CODE_PIECES, s)) : [];
      for (const piece of new Set(pieces)) codePieces.add(`"${piece}": ${LINUX_CODE_PIECES[piece]}`);
      sources.push({ label: file.path, strings: pieces.length ? strings.filter((s) => !Object.hasOwn(LINUX_CODE_PIECES, s)) : strings });
    } else {
      // Text that only touches a hash slot is read as usual.
      const outside: string[] = [];
      const inside: string[] = [];
      for (const { start, text } of printableRuns(textBytes, 4, true)) {
        (hashes.some((h) => start >= h.start && start + text.length <= h.end) ? inside : outside).push(text);
      }
      sources.push({ label: file.path, strings: outside });
      for (const [host, context] of extractNetworkLiterals(inside).hosts) {
        if (isIP(host) !== 0) add(file, file.path, host, context);
        else byChance.set(host, file.path);
      }
    }
    if (file.kind === "macho" || file.kind === "elf") {
      for (const swf of embeddedSwfs(bytesOf(file), budget)) {
        swfs++;
        sources.push({ label: `${file.path} (embedded SWF)`, strings: printableStrings(swf, 3) });
      }
    }
    for (const source of sources) {
      for (const [host, context] of extractNetworkLiterals(source.strings).hosts) add(file, source.label, host, context);
    }
  }
  const failures: string[] = [];
  const evidence: string[] = [];
  for (const file of machos) {
    for (const s of stringsOf(file)) {
      const denied = DENIED_URL_PARTS.find((part) => s.includes(part));
      if (denied !== undefined) failures.push(`${file.path}: names ${denied} (the update check's address): "${s.slice(0, 120)}"`);
    }
  }
  const helperList = { ...allowlist, ...HELPER_HOST_ALLOWLIST };
  if (helperData.some((f) => linuxHelper.has(f.path))) {
    helperList["5.0.0.0"] = "the Linux Roslyn assembly version";
    helperList["9.0.0.0"] = "the System.Runtime version in Roslyn assembly metadata";
  }
  for (const [host, where] of [...found].sort(([a], [b]) => a.localeCompare(b))) {
    const list = where.helperOnly ? helperList : allowlist;
    if (hostAllowed(host, list)) {
      evidence.push(`${host}: ${list[host]}`);
    } else {
      failures.push(`${host} not on the allowlist (in ${where.file}: "${where.context}")`);
    }
  }
  for (const [host, path] of [...byChance].sort(([a], [b]) => a.localeCompare(b))) {
    if (!found.has(host)) evidence.push(`${host}: only in the code signature's hashes of ${path}, not an address`);
  }
  evidence.push(...[...codePieces].sort());
  const scope = `${found.size} distinct hosts/IPs in ${machos.length} binaries, ${helperData.length} helper assemblies and ${swfs} embedded SWF(s)${gzips > 0 ? `, with ${gzips} packed blocks opened` : ""}`;
  return failures.length === 0
    ? pass("network-literals", `all allowlisted (${scope})`, evidence)
    : fail("network-literals", `${failures.length} not allowlisted (${scope})`, failures);
}

/** Every file, also as UTF-16 (.NET strings) and inside compressed movies. */
function checkDiscordSecrets(files: readonly BundleFile[], bytesOf: (f: BundleFile) => Uint8Array, budget: ExpansionBudget): CheckResult {
  const failures: string[] = [];
  let looked = 0;
  for (const file of files) {
    if (file.kind === "symlink") continue;
    looked++;
    const bytes = bytesOf(file);
    const texts = [Buffer.from(bytes).toString("latin1"), utf16Strings(bytes).join("\n")];
    for (const swf of embeddedSwfs(bytes, budget)) texts.push(Buffer.from(swf).toString("latin1"));
    for (const { data } of embeddedGzips(bytes, budget)) texts.push(Buffer.from(data).toString("latin1"));
    for (const text of texts) failures.push(...discordSecrets(text).map((hit) => `${file.path}: ${hit}`));
  }
  return failures.length === 0
    ? pass("discord-secrets", `no webhook address, bot token or server ID (${looked} files)`)
    : fail("discord-secrets", `${failures.length} hit(s) (${looked} files)`, failures);
}

function entitlementsOf(path: string): Record<string, unknown> {
  const r = run(["codesign", "-d", "--entitlements", "-", "--xml", path]);
  if (r.code !== 0 || r.stderr.split(/\r?\n/).some(line => line.trim() && !line.startsWith("Executable="))) {
    throw new AuditError("Could not inspect entitlements");
  }
  if (!r.stdout.length) return {};
  if (!r.stdout.trim() || r.stdout.includes("\ufffd")) throw new AuditError("Invalid entitlement output");
  const dir = mkdtempSync(join(tmpdir(), "bq-entitlements-"));
  try {
    const tmp = join(dir, "entitlements.plist");
    writeAtomic(tmp, r.stdout);
    return readPlist(tmp);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function checkEntitlements(machos: readonly BundleFile[]): CheckResult {
  const evidence: string[] = [];
  const failures: string[] = [];
  for (const file of machos) {
    let ents: Record<string, unknown>;
    try {
      ents = entitlementsOf(file.absolute);
    } catch {
      failures.push(file.path + ": could not inspect entitlements");
      continue;
    }
    const keys = Object.keys(ents);
    evidence.push(`${file.path}: ${keys.length === 0 ? "no entitlements" : keys.map((k) => `${k}=${JSON.stringify(ents[k])}`).join(", ")}`);
    if (file.path === HELPER_PROGRAM) {
      // Exactly the helper's entitlements, each on.
      for (const key of Object.keys(HELPER_ENTITLEMENTS)) {
        if (ents[key] !== true) failures.push(`${file.path}: lacks ${key} (${HELPER_ENTITLEMENTS[key]})`);
      }
      for (const key of keys) {
        if (HELPER_ENTITLEMENTS[key] === undefined) failures.push(`${file.path}: entitlement ${key} is not one the helper may hold`);
      }
      continue;
    }
    // Every other binary holds none at all, whatever the key or its value.
    for (const key of keys) failures.push(`${file.path}: entitlement ${key} is denied`);
  }
  return failures.length === 0
    ? pass("entitlements", "the C# helper program holds exactly HELPER_ENTITLEMENTS; every other binary holds none", evidence)
    : fail("entitlements", `${failures.length} denied entitlement(s)`, [...failures, ...evidence]);
}

function checkSignature(machos: readonly BundleFile[], bundle: string, bytesOf: (f: BundleFile) => Uint8Array): CheckResult {
  const evidence: string[] = [];
  const failures: string[] = [];
  for (const file of machos) {
    const r = run(["codesign", "-dvv", file.absolute]);
    const lines = r.stderr.split("\n");
    const pick = (prefix: string): string | undefined => lines.find((l) => l.startsWith(prefix))?.slice(prefix.length);
    const signature = r.code !== 0 ? "unsigned" : pick("Signature=") === "adhoc" ? "ad hoc" : (pick("Authority=") ?? "signed");
    const flags = lines.find((l) => l.includes("flags="))?.match(/flags=\S+\(([^)]*)\)/)?.[1] ?? "none";
    evidence.push(`${file.path}: sha256 ${sha256(bytesOf(file))}; signature: ${signature}; team: ${pick("TeamIdentifier=") ?? "none"}; flags: ${flags}`);
    if (signature === "unsigned") failures.push(`${file.path}: not signed`);
    else if (!flags.split(",").includes("runtime")) failures.push(`${file.path}: signed without the hardened runtime (--options runtime)`);
  }
  // The report is handed to other people, so the bundle's folder on this Mac is not printed.
  const local = (text: string): string => text.split(bundle).join("<App>").trim().replace(/\n/g, "; ");
  const verify = run(["codesign", "--verify", "--strict", bundle]);
  evidence.push(`codesign --verify --strict: ${verify.code === 0 ? "valid" : local(verify.stderr)}`);
  if (verify.code !== 0) failures.push("the bundle's signature does not verify");
  const gate = run(["spctl", "-a", "-vv", "-t", "exec", bundle]);
  evidence.push(`Gatekeeper (spctl, information only): ${local(gate.stderr || gate.stdout)}`);
  return failures.length === 0
    ? pass("signature", `${machos.length} binaries signed with the hardened runtime; bundle signature valid`, evidence)
    : fail("signature", `${failures.length} problem(s)`, [...failures, ...evidence]);
}

// ---------------------------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------------------------

function isExecutableFile(path: string): boolean {
  return (lstatSync(path).mode & 0o111) !== 0;
}

function startsWithShebang(bytes: Uint8Array): boolean {
  return bytes.length >= 2 && bytes[0] === 0x23 && bytes[1] === 0x21;
}

export function checkPrograms(
  files: readonly BundleFile[],
  bytesOf: (f: BundleFile) => Uint8Array,
  stringsOf: (f: BundleFile) => string[],
): CheckResult {
  const failures: string[] = [];
  const machos = files.filter((f) => f.kind === "macho");
  const helperLibraries: string[] = [];
  for (const f of machos) {
    if (inHelper(f)) {
      const type = machoFileType(f.absolute);
      if (f.path === HELPER_PROGRAM) {
        if (type !== MH_EXECUTE) failures.push(`${f.path}: the helper program is not a program (Mach-O type ${type})`);
      } else if (type === MH_DYLIB && f.path.endsWith(".dylib")) {
        helperLibraries.push(f.path);
      } else {
        failures.push(`${f.path}: a binary in the helper folder that is neither its program nor a library (Mach-O type ${type})`);
      }
      continue;
    }
    if (ALLOWED_PROGRAMS[f.path] === undefined) failures.push(`${f.path}: a program not on ALLOWED_PROGRAMS`);
  }
  for (const path of Object.keys(ALLOWED_PROGRAMS)) {
    if (!machos.some((f) => f.path === path)) failures.push(`${path}: listed program missing`);
  }
  const helperFiles = files.filter(inHelper);
  if (helperFiles.length > 0 && !machos.some((f) => f.path === HELPER_PROGRAM)) failures.push(`${HELPER_PROGRAM}: the helper folder has no program`);
  for (const f of files) {
    if (UNLICENSED_FILE_RE.test(basename(f.path))) failures.push(`${f.path}: an upstream Skua file, which has no licence to pass on`);
    if (inHelper(f) && f.path.slice(HELPER_DIR.length).includes("/")) failures.push(`${f.path}: a folder inside the helper folder`);
    if (f.kind !== "file") continue;
    if (startsWithShebang(bytesOf(f))) failures.push(`${f.path}: a script ("#!")`);
    else if (isExecutableFile(f.absolute)) failures.push(`${f.path}: marked executable`);
    if (inHelper(f)) {
      if (!HELPER_DATA_RE.test(basename(f.path))) failures.push(`${f.path}: not a file the helper folder may hold (.NET assembly, its deps.json or runtimeconfig.json)`);
    } else if (HELPER_FILE_RE.test(f.path)) {
      failures.push(`${f.path}: a script helper or sandbox profile file outside ${HELPER_DIR}`);
    }
  }
  const evidence = machos.filter((f) => !inHelper(f)).map((f) => `${f.path}: ${ALLOWED_PROGRAMS[f.path] ?? "NOT LISTED"}`);
  if (helperFiles.length > 0) {
    evidence.push(
      `${HELPER_PROGRAM}: the C# helper (self-contained .NET program), started only by the app under its sandbox`,
      `${HELPER_DIR}: ${helperLibraries.length} libraries, ${helperFiles.filter((f) => f.kind === "file").length} .NET assemblies and settings files`,
    );
  }
  const scope = `${machos.length} programs, ${files.length} files`;
  return failures.length === 0
    ? pass("programs", `only the listed programs and the C# helper; no script, profile file or unlicensed file (${scope})`, evidence)
    : fail("programs", `${failures.length} problem(s) (${scope})`, [...failures, ...evidence]);
}

export function checkHelperSandbox(machos: readonly BundleFile[], stringsOf: (f: BundleFile) => string[]): CheckResult {
  const failures: string[] = [];
  const evidence: string[] = [];
  const app = machos.find((f) => f.path === "Contents/MacOS/beastquest");
  if (app === undefined) {
    failures.push("Contents/MacOS/beastquest: missing");
  } else {
    const strings = stringsOf(app);
    if (strings.some((s) => s.includes(SANDBOX_EXEC))) {
      evidence.push(`${app.path}: starts helpers only through ${SANDBOX_EXEC}`);
      for (const part of HELPER_PROFILE_REQUIRED) {
        if (strings.some((s) => s.includes(part))) evidence.push(`${app.path}: profile has ${part}`);
        else failures.push(`${app.path}: the helper profile lacks ${part}; the launcher changed, review it`);
      }
    } else {
      evidence.push(`${app.path}: no helper launcher`);
      // A helper in the bundle is fine only with proof of the launcher that confines it.
      if (machos.some(inHelper)) failures.push(`${app.path}: the app holds the C# helper but does not name ${SANDBOX_EXEC}; nothing shows it runs sandboxed`);
    }
  }
  for (const f of machos) {
    for (const s of stringsOf(f)) {
      const hit = HELPER_PROFILE_DENIED.find((re) => re.test(s));
      if (hit !== undefined) failures.push(`${f.path}: a sandbox rule that opens ${hit.source}: "${s.slice(0, 120)}"`);
    }
    if (f.path !== "Contents/MacOS/beastquest" && stringsOf(f).some((s) => s.includes("sandbox-exec"))) {
      failures.push(`${f.path}: names sandbox-exec; only the app launches helpers`);
    }
  }
  return failures.length === 0
    ? pass("helper-sandbox", "the helper runs only under the app's deny-by-default profile; no network or mach rule", evidence)
    : fail("helper-sandbox", `${failures.length} problem(s)`, [...failures, ...evidence]);
}

export function checkControlSocket(
  machos: readonly BundleFile[],
  stringsOf: (f: BundleFile) => string[],
  importsOf: (f: BundleFile) => string[],
  paths = { app: "Contents/MacOS/beastquest", cli: "Contents/MacOS/beastquest-cli" },
  listenSymbols: readonly string[] = LISTEN_SYMBOLS,
): CheckResult {
  const failures: string[] = [];
  const evidence: string[] = [];
  const app = machos.find((f) => f.path === paths.app);
  const cli = machos.find((f) => f.path === paths.cli);
  if (app === undefined) failures.push(`${paths.app}: missing`);
  else {
    const strings = stringsOf(app);
    for (const name of CONTROL_SOCKET_NAMES) {
      if (strings.some((s) => s.includes(name))) evidence.push(`${app.path}: names ${name}`);
      else failures.push(`${app.path}: does not name ${name}; the control server changed, review it`);
    }
  }
  if (cli === undefined) failures.push(`${paths.cli}: missing`);
  else {
    const imports = new Set(importsOf(cli));
    const listening = listenSymbols.filter((s) => imports.has(s));
    if (listening.length > 0) failures.push(`${cli.path}: imports ${listening.join(", ")}; the CLI must only connect`);
    else evidence.push(`${cli.path}: imports no ${listenSymbols.join(", ")} (it only connects)`);
  }
  return failures.length === 0
    ? pass("control-socket", "socket and settings file named; the CLI cannot accept connections", evidence)
    : fail("control-socket", `${failures.length} problem(s)`, [...failures, ...evidence]);
}

/** Reads each file once, however many checks ask for it. */
function fileReader(): {
  bytesOf: (f: BundleFile) => Uint8Array;
  textBytesOf: (f: BundleFile) => Uint8Array;
  stringsOf: (f: BundleFile) => string[];
} {
  const bytesCache = new Map<string, Uint8Array>();
  const bytesOf = (f: BundleFile): Uint8Array => {
    let b = bytesCache.get(f.path);
    if (b === undefined) {
      b = readLimited(f.absolute);
      bytesCache.set(f.path, b);
    }
    return b;
  };
  // Text scans read each file with KNOWN_DATA_BLOCKS left out.
  const maskCache = new Map<string, Uint8Array>();
  const textBytesOf = (f: BundleFile): Uint8Array => {
    let m = maskCache.get(f.path);
    if (m === undefined) {
      m = maskKnownData(bytesOf(f)).bytes;
      maskCache.set(f.path, m);
    }
    return m;
  };
  const stringsCache = new Map<string, string[]>();
  const stringsOf = (f: BundleFile): string[] => {
    let s = stringsCache.get(f.path);
    if (s === undefined) {
      const bytes = textBytesOf(f);
      // .NET assemblies keep their string literals as UTF-16.
      s = inHelper(f) && f.kind === "file" ? [...printableStrings(bytes, 4, true), ...utf16Strings(bytes, 3)] : printableStrings(bytes, 4, true);
      stringsCache.set(f.path, s);
    }
    return s;
  };
  return { bytesOf, textBytesOf, stringsOf };
}

export function auditBundle(bundlePath: string, options: AuditOptions): CheckResult[] {
  const root = resolve(bundlePath);
  if (!existsSync(join(root, "Contents"))) throw new AuditError(`${root} is not an app bundle (no Contents folder)`);
  const files = listBundle(root);
  const guide = checkGuide(root, files.map(f => f.path), options.guidePath);
  // Other diagnostics can quote matches, including private URLs or names.
  if (guide.hits.length) return [fail("guide-pack", guide.summary, guide.hits)];
  const machos = files.filter((f) => f.kind === "macho");
  if (machos.length === 0) throw new AuditError(`${root} holds no binaries`);

  const { bytesOf, textBytesOf, stringsOf } = fileReader();
  const helperData = files.filter((f) => f.kind === "file" && inHelper(f));

  const budget = new ExpansionBudget();
  const discord = checkDiscordSecrets(files, bytesOf, budget);
  // As with the guide pack: the other checks quote what they find, and would print the secret.
  if (discord.status === "FAIL") return [discord];
  const importsOf = (f: BundleFile): string[] => undefinedSymbols(f.absolute);
  return [
    checkForbiddenApis(machos, helperData, stringsOf),
    checkLinkedLibraries(machos, files),
    checkBuilderIdentity(files, bytesOf, options, root, budget),
    checkInfoPlists(files),
    checkManifest(files, options.manifestText),
    checkNetworkLiterals(machos, helperData, stringsOf, textBytesOf, bytesOf, options.hostAllowlist, budget),
    discord,
    checkEntitlements(machos),
    checkPrograms(files, bytesOf, stringsOf),
    checkHelperSandbox(machos, stringsOf),
    checkControlSocket(machos, stringsOf, importsOf),
    checkSignature(machos, root, bytesOf),
    pass("guide-pack", guide.summary),
  ];
}

// ---------------------------------------------------------------------------------------------
// The Linux packages: an AppImage and a .deb, holding the same files under usr/
// ---------------------------------------------------------------------------------------------

export type LinuxPackageKind = "AppImage" | "deb" | "rpm";

/** The part of the manifest each package owns. */
export const LINUX_SECTIONS: Readonly<Record<LinuxPackageKind, string>> = {
  AppImage: "linux-appimage/",
  deb: "linux-deb/",
  rpm: "linux-rpm/",
};

/** The same ground as FORBIDDEN_APIS: other windows' keys, input sent to them, the screen. */
export const LINUX_FORBIDDEN_APIS: readonly string[] = [
  "/dev/uinput",
  "org.freedesktop.portal.RemoteDesktop",
  "org.freedesktop.portal.ScreenCast",
  "org.freedesktop.portal.Screenshot",
  "org.gnome.Shell.Screenshot",
  "zwlr_screencopy",
  "zwp_virtual_keyboard",
  "zwlr_virtual_pointer",
  "libei.so",
];

/** Libraries a program may be linked to. Anything else is a new thing to install, and to review. */
export const LINUX_LIBRARIES: Readonly<Record<string, string>> = {
  "libc.so.6": "the C library",
  "libm.so.6": "the C library's maths",
  "libdl.so.2": "the C library's loader calls",
  "libpthread.so.0": "the C library's threads",
  "librt.so.1": "the C library's clocks",
  "ld-linux-x86-64.so.2": "the program loader",
  "ld-linux-aarch64.so.1": "the program loader",
  "libgcc_s.so.1": "stack unwinding",
  "libstdc++.so.6": "the C++ library",
  "libasound.so.2": "sound",
  "libudev.so.1": "finds gamepads",
  "libssl.so.3": "secure connections, from the system's OpenSSL",
  "libcrypto.so.3": "secure connections, from the system's OpenSSL",
  "libfontconfig.so.1": "finds fonts",
  "libfreetype.so.6": "draws fonts",
};

/** The oldest system the packages promise to start on is Ubuntu 22.04, which carries this one. */
export const NEWEST_GLIBC = "2.35";

/** sha256 of the AppImage runtime, release 20251108. scripts/build-linux.sh downloads the same. */
export const APPIMAGE_RUNTIMES: Readonly<Record<string, string>> = {
  x86_64: "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d",
  aarch64: "00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444",
};

/** ".so" is also a country's domain, so the library names a Linux program holds read as hosts. */
const LIBRARY_NAME = "text: a system library's file name, not an address";

/** Names that only the Linux programs hold, on top of HOST_ALLOWLIST. */
export const LINUX_HOST_ALLOWLIST: Readonly<Record<string, string>> = {
  "ld-linux-x86-64.so": LIBRARY_NAME,
  "libasound.so": LIBRARY_NAME,
  "libc.so": LIBRARY_NAME,
  "libcrypto.so": LIBRARY_NAME,
  "libdbus-1.so": LIBRARY_NAME,
  "libm.so": LIBRARY_NAME,
  "libssl.so": LIBRARY_NAME,
  "libvulkan.so": LIBRARY_NAME,
  "libwayland-client.so": LIBRARY_NAME,
  "libwayland-egl.so": LIBRARY_NAME,
  "libxkbcommon-x11.so": LIBRARY_NAME,
  "libxkbcommon.so": LIBRARY_NAME,
  "disable-avm2-dseruffle-bundle.to": `${ADJACENT}"disable-avm2-dse" + ruffle-bundle.toml (a file name)`,
  "addresseslibxcb.so": `${ADJACENT}"…any addresses" + libxcb.so.1`,
  "loaded.libwayland-client.so": `${ADJACENT}"…could not be loaded." + libwayland-client.so`,
  "loaded.libwayland-egl.so": `${ADJACENT}"…could not be loaded." + libwayland-egl.so`,
  "valuelibfontconfig.so": `${ADJACENT}"…an Err value" + libfontconfig.so.1`,
  "ruffle-bundle.to": "text: the file name ruffle-bundle.toml, cut short",
  "aqwwiki.wikidot.comcheck": `${ADJACENT}aqwwiki.wikidot.com + "Check for new versions"`,
  "fights.aq.com": `${ADJACENT}"…support them in fights." + aq.com`,
  "outlinesair_16_0swfslicemanytillbindigit": `${ADJACENT}"https://" + names from the Flash player`,
  "dbus.freedesktop.org": "text: the D-Bus library's error messages point at its documentation",
  "www.freedesktop.org": "text: the document type D-Bus descriptions start with, never fetched",
  "registry.khronos.org": "text: a Vulkan error message points at its documentation",
  "abattis.org": "text: the designer's page, in the details of a bundled font",
  "scripts.sil.org": "text: the Open Font License's address, in the details of bundled fonts",
};

/**
 * Pieces of addresses that the compiler wrote into instructions: it compares and copies text eight
 * or sixteen bytes at a time, so a piece ends where the next instruction starts. Each is the whole
 * run of text as the program holds it. The same name in any other text is still refused.
 */
export const LINUX_CODE_PIECES: Readonly<Record<string, string>> = {
  "https://fH": "https://, then the next instruction",
  "https://H9": "https://, then the next instruction",
  "ify.org/M": "the end of api.ipify.org/ (the proxy check), then the next instruction",
  "http://www.w3.or": "the first 16 bytes of an XML namespace on www.w3.org",
  "http://ns.adobe.": "the first 16 bytes of an XML namespace on ns.adobe.com",
  "be.com/xap/1.0/": "the last bytes of the XML namespace http://ns.adobe.com/xap/1.0/",
  "kan.so.1H": "the last bytes of the library name libvulkan.so.1, then the next instruction",
};

/**
 * Sixteen-byte pieces the compiler keeps in a table of constants, sorted among other pieces in an
 * order that changes with every build. Unlike in an ordinary run of text, their neighbours are
 * not part of them, so they are cut out and the text on both sides is read on its own.
 */
export const LINUX_CONSTANT_PIECES: Readonly<Record<string, string>> = {
  "https://discord.": "the first 16 bytes of https://discord.com/invite/",
  "cord.com/invite/": "the last 16 bytes of https://discord.com/invite/",
};

/**
 * `text`, which starts at byte `start` of a Linux program, without the constant pieces in it. A
 * piece is cut only on a 16-byte boundary, where the table puts them, and only where it can't be
 * a whole address. After "https://discord." comes one long word without a dot, or the table's own
 * constant "libcoreclr.dylib" (a helper file, 16 bytes too) with anything behind it. What comes
 * before "cord.com/invite/" must not be the start of a web address.
 */
export function cutConstantPieces(text: string, start: number): { rest: string[]; pieces: string[] } {
  const rest: string[] = [];
  const pieces: string[] = [];
  let from = 0;
  for (let at = (16 - (start % 16)) % 16; at + 16 <= text.length; at += 16) {
    const piece = text.slice(at, at + 16);
    if (!Object.hasOwn(LINUX_CONSTANT_PIECES, piece)) continue;
    const whole = piece.endsWith(".")
      ? !/^(?:libcoreclr\.dylib|[a-z\d]{13,}(?:[^a-z\d.:-]|$))/i.test(text.slice(at + 16))
      : /:\/\/[^\s/"]*$/.test(text.slice(from, at));
    if (whole) continue;
    rest.push(text.slice(from, at));
    pieces.push(piece);
    from = at + 16;
  }
  rest.push(text.slice(from));
  return { rest, pieces };
}

const LINUX_APP = "usr/bin/beastquest";
const LINUX_CLI = "usr/bin/beastquest-cli";
const LINUX_LISTEN_SYMBOLS: readonly string[] = ["listen", "accept", "accept4"];
const METAINFO_NAME = "io.github.beastquest_dev.BeastQuest.metainfo.xml";
const METAINFO = `usr/share/metainfo/${METAINFO_NAME}`;
const APPIMAGE_LICENSE = "usr/share/doc/beastquest/licenses/AppImage-runtime-license.txt";
/** Written anew by each build, so checked by what they say and not by their sha256. */
const GENERATED: ReadonlySet<string> = new Set(["DEBIAN/control", "DEBIAN/md5sums", METAINFO]);
const DEB_ARCH: Readonly<Record<string, string>> = { x86_64: "amd64", aarch64: "arm64" };
const DEB_FIELDS: ReadonlyArray<readonly [name: string, value: string | null]> = [
  ["Package", "beastquest"],
  ["Version", null],
  ["Architecture", null],
  ["Maintainer", "BeastQuest contributors <beastquest-dev@users.noreply.github.com>"],
  ["Installed-Size", null],
  ["Depends", null],
  ["Recommends", "mesa-vulkan-drivers | vulkan-driver, xdg-utils, gnome-keyring | kwalletmanager"],
  ["Section", "games"],
  ["Priority", "optional"],
  ["Homepage", "https://github.com/beastquest-dev/BeastQuest"],
  ["Description", null],
];

export function isElf(bytes: Uint8Array): boolean {
  return bytes.length >= 4 && bytes[0] === 0x7f && bytes[1] === 0x45 && bytes[2] === 0x4c && bytes[3] === 0x46;
}

export interface ElfFacts {
  readonly machine: "x86_64" | "aarch64";
  /** Position independent, so its addresses change on every start. */
  readonly pie: boolean;
  readonly interpreter: string | null;
  /** RPATH and RUNPATH: folders searched for libraries before the system's. */
  readonly searchPaths: readonly string[];
  readonly needed: readonly string[];
  readonly imports: readonly string[];
  /** Version names asked of the libraries, such as GLIBC_2.35. */
  readonly versions: readonly string[];
  readonly executableStack: boolean;
  /** Where the section table ends. In an AppImage's runtime that is the end of the runtime. */
  readonly end: number;
}

/** Reads a 64-bit little-endian ELF program. Throws on a table that points outside the file. */
export function readElf(bytes: Uint8Array): ElfFacts {
  if (!isElf(bytes) || bytes.length < 64 || bytes[4] !== 2 || bytes[5] !== 1) throw new AuditError("not a 64-bit little-endian ELF file");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const u16 = (at: number) => view.getUint16(at, true);
  const u32 = (at: number) => view.getUint32(at, true);
  const u64 = (at: number) => Number(view.getBigUint64(at, true));
  const text = (at: number): string => {
    const end = bytes.indexOf(0, at);
    if (at >= bytes.length || end < 0) throw new AuditError("ELF text runs past the end of the file");
    return Buffer.from(bytes.subarray(at, end)).toString("latin1");
  };
  try {
    const machine = ({ 62: "x86_64", 183: "aarch64" } as const)[u16(18) as 62 | 183];
    if (machine === undefined) throw new AuditError(`ELF machine ${u16(18)} is not one BeastQuest is built for`);
    const table = (offset: number, size: number, count: number) => Array.from({ length: count }, (_, i) => offset + i * size);
    const segments = table(u64(32), u16(54), u16(56)).map((at) => ({
      type: u32(at), flags: u32(at + 4), offset: u64(at + 8), addr: u64(at + 16), size: u64(at + 32),
    }));
    const sections = table(u64(40), u16(58), u16(60)).map((at) => ({
      type: u32(at + 4), offset: u64(at + 24), size: u64(at + 32), link: u32(at + 40), entry: u64(at + 56),
    }));
    const fileOffset = (addr: number): number => {
      const load = segments.find((s) => s.type === 1 && addr >= s.addr && addr < s.addr + s.size);
      if (load === undefined) throw new AuditError("ELF address is in no loaded part");
      return load.offset + addr - load.addr;
    };
    const interp = segments.find((s) => s.type === 3);
    const stack = segments.find((s) => s.type === 0x6474e551);

    const dynamic: Array<{ tag: number; value: number }> = [];
    const dyn = segments.find((s) => s.type === 2);
    for (let at = dyn?.offset ?? 0; dyn !== undefined && at < dyn.offset + dyn.size; at += 16) {
      const tag = u64(at);
      if (tag === 0) break;
      dynamic.push({ tag, value: u64(at + 8) });
    }
    const names = dynamic.find((d) => d.tag === 5);
    const named = (...tags: number[]): string[] =>
      dynamic.filter((d) => tags.includes(d.tag)).map((d) => text(fileOffset(names!.value) + d.value));

    const imports: string[] = [];
    const versions = new Set<string>();
    for (const s of sections) {
      const strings = sections[s.link]?.offset ?? 0;
      if (s.type === 11) {
        for (let at = s.offset + s.entry; s.entry > 0 && at < s.offset + s.size; at += s.entry) {
          if (u16(at + 6) === 0) imports.push(text(strings + u32(at)));
        }
      } else if (s.type === 0x6ffffffe) {
        for (let at = s.offset, more = 1; more !== 0; at += more) {
          for (let aux = at + u32(at + 8), left = u16(at + 2); left > 0; left--, aux += u32(aux + 12)) versions.add(text(strings + u32(aux + 8)));
          more = u32(at + 12);
        }
      }
    }
    // A program linked to libraries always has both; without them the checks below would see nothing.
    if (named(1).length > 0 && (imports.length === 0 || versions.size === 0)) {
      throw new AuditError("ELF import table is missing");
    }
    return {
      machine,
      pie: u16(16) === 3,
      interpreter: interp === undefined ? null : text(interp.offset),
      searchPaths: named(15, 29),
      needed: named(1),
      imports,
      versions: [...versions],
      executableStack: stack === undefined || (stack.flags & 1) !== 0,
      end: u64(40) + u16(58) * u16(60),
    };
  } catch (e) {
    if (e instanceof RangeError) throw new AuditError("ELF table points outside the file");
    throw e;
  }
}

/** -1, 0 or 1, for dotted numbers such as 2.35. */
function compareVersions(a: string, b: string): number {
  const [x, y] = [a, b].map((v) => v.split(".").map(Number)) as [number[], number[]];
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0);
    if (d !== 0) return Math.sign(d);
  }
  return 0;
}

/** The C library a program needs, or the version names that can't be promised on Ubuntu 22.04. */
export function glibcNeeded(versions: readonly string[]): { newest: string; refused: string[] } {
  let newest = "0";
  const refused: string[] = [];
  for (const name of versions.filter((v) => v.startsWith("GLIBC_"))) {
    const number = /^GLIBC_(\d+(?:\.\d+)+)$/.exec(name)?.[1];
    if (number === undefined || compareVersions(number, NEWEST_GLIBC) > 0) refused.push(name);
    else if (compareVersions(number, newest) > 0) newest = number;
  }
  return { newest, refused };
}

interface OpenPackage {
  readonly kind: LinuxPackageKind;
  readonly root: string;
  /** What the package's own layout says that its unpacked files no longer show. */
  readonly layout: string[];
  /** The machine the container itself is for, if it says. */
  readonly machine: string | null;
}

export function linuxPackageKind(path: string): LinuxPackageKind | null {
  const name = path.replace(/\.partial$/, "");
  return name.endsWith(".AppImage") ? "AppImage" : name.endsWith(".deb") ? "deb" : name.endsWith(".rpm") ? "rpm" : null;
}

/** Problems in a listing's lines, which start with the mode and then name the owner. */
function listingProblems(lines: readonly string[], owner: string): string[] {
  const out: string[] = [];
  for (const line of lines) {
    const m = /^([-a-z][-rwxsStT]{9})(\S?)\s+(?:\d+\s+)?([^\s/]+)(?:\/|\s+)(\S+)\s/.exec(line);
    if (m === null) {
      out.push(`could not read this line: ${line.slice(0, 160)}`);
      continue;
    }
    const [, mode, extra, user, group] = m as unknown as [string, string, string, string, string];
    if (!"-dl".includes(mode[0]!)) out.push(`not a file, folder or link: ${line.slice(0, 160)}`);
    if (/[sStT]/.test(mode)) out.push(`runs or is kept with special rights: ${line.slice(0, 160)}`);
    if (mode[0] !== "l" && mode[8] === "w") out.push(`anyone may change it: ${line.slice(0, 160)}`);
    if (user !== owner || group !== owner) out.push(`belongs to ${user}/${group}, not ${owner}: ${line.slice(0, 160)}`);
    if (extra !== "" && extra !== ".") out.push(`carries extended attributes: ${line.slice(0, 160)}`);
  }
  return out;
}

function must(cmd: readonly string[], what: string): string {
  const r = run(cmd);
  if (r.code !== 0) throw new AuditError(`${what}: ${r.stderr.trim().slice(0, 400) || `exit code ${r.code}`}`);
  return r.stdout;
}

function outputLines(text: string): string[] {
  return text.split("\n").filter((l) => l.trim().length > 0);
}

function openAppImage(path: string, root: string, runtimes: Readonly<Record<string, string>>): OpenPackage {
  if (Bun.which("unsquashfs") === null) throw new AuditError("unsquashfs is needed to open an AppImage (package squashfs-tools)");
  const bytes = readLimited(path);
  const layout: string[] = [];
  const { machine, end } = readElf(bytes);
  if (sha256(bytes.subarray(0, end)) !== runtimes[machine]) layout.push(`the AppImage runtime is not the reviewed one for ${machine}`);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (end + 96 > bytes.length || view.getUint32(end, true) !== 0x73717368) throw new AuditError("no squashfs image follows the AppImage runtime");
  const used = end + Number(view.getBigUint64(end + 40, true));
  const rest = bytes.subarray(Math.min(used, bytes.length));
  if (used > bytes.length || rest.length >= 4096 || rest.some((b) => b !== 0)) layout.push("there is more in the file than the runtime and its files");
  if (view.getBigUint64(end + 56, true) !== 0xffffffffffffffffn) layout.push("the files carry extended attributes");
  const lines = outputLines(must(["unsquashfs", "-o", String(end), "-lln", path], "unsquashfs could not list the AppImage")).filter((l) => l.includes("squashfs-root"));
  must(["unsquashfs", "-no-progress", "-no-xattrs", "-o", String(end), "-d", root, path], "unsquashfs could not open the AppImage");
  const count = readdirSync(root, { recursive: true }).length + 1;
  if (lines.length !== count) layout.push(`${lines.length} entries listed but ${count} unpacked`);
  layout.push(...listingProblems(lines, "0"));
  return { kind: "AppImage", root, layout, machine };
}

function openDeb(path: string, root: string, scratch: string): OpenPackage {
  const bytes = readLimited(path);
  const ascii = (from: number, to: number) => Buffer.from(bytes.subarray(from, to)).toString("latin1");
  if (ascii(0, 8) !== "!<arch>\n") throw new AuditError("not a .deb file");
  const members: Array<{ name: string; data: Uint8Array }> = [];
  for (let at = 8; at < bytes.length; ) {
    const size = Number(ascii(at + 48, at + 58).trim() || NaN);
    if (!Number.isSafeInteger(size) || ascii(at + 58, at + 60) !== "`\n" || at + 60 + size > bytes.length) throw new AuditError("the .deb's list of parts is damaged");
    members.push({ name: ascii(at, at + 16).trim().replace(/\/$/, ""), data: bytes.subarray(at + 60, at + 60 + size) });
    at += 60 + size + (size % 2);
  }
  const names = members.map((m) => m.name).join(", ");
  if (names !== "debian-binary, control.tar.xz, data.tar.xz") throw new AuditError(`the .deb holds ${names}, not debian-binary, control.tar.xz, data.tar.xz`);
  const layout: string[] = [];
  if (Buffer.from(members[0]!.data).toString("latin1") !== "2.0\n") layout.push("debian-binary does not say 2.0");
  const mac = process.platform === "darwin";
  const tar = mac ? "/usr/bin/bsdtar" : "tar";
  for (const [i, into] of [[1, join(root, "DEBIAN")], [2, root]] as const) {
    const { name, data } = members[i]!;
    const archive = join(scratch, name);
    writeFileSync(archive, data);
    mkdirSync(into, { recursive: true });
    const list = (...more: string[]) => outputLines(must([tar, ...more, "-tvf", archive], `tar could not list ${name}`));
    layout.push(...listingProblems(list("--numeric-owner"), "0"));
    layout.push(...listingProblems(mac ? list() : list("--xattrs", "--xattrs-include=*"), "root"));
    const paths = outputLines(must([tar, "-tf", archive], `tar could not list ${name}`));
    if (new Set(paths).size !== paths.length) layout.push(`${name} names a file twice`);
    for (const p of paths) {
      if (!p.startsWith("./") || p.split("/").includes("..")) throw new AuditError(`${name} would write outside its folder: ${p}`);
      if (i === 2 && p !== "./" && !p.startsWith("./usr/")) layout.push(`installs outside /usr: ${p}`);
    }
    must([tar, "-xf", archive, "-C", into], `tar could not unpack ${name}`);
  }
  const control = readdirSync(join(root, "DEBIAN")).sort().join(", ");
  if (control !== "control, md5sums") layout.push(`the package's own folder holds ${control}, not control, md5sums (an install script would run as root)`);
  return { kind: "deb", root, layout, machine: null };
}

function queryRpm(path: string, fmt: string): string {
  return must(["rpm", "-qp", "--nosignature", "--qf", fmt, path], "rpm could not read package metadata");
}

function openRpm(path: string, root: string, scratch: string): OpenPackage {
  const bytes = readLimited(path);
  if (bytes.length < 96 || bytes[0] !== 0xed || bytes[1] !== 0xab || bytes[2] !== 0xee || bytes[3] !== 0xdb) {
    throw new AuditError("not an .rpm file");
  }
  for (const tool of ["rpm", "rpm2cpio", "cpio"]) {
    if (Bun.which(tool) === null) throw new AuditError(`${tool} is needed to open an .rpm (packages rpm and cpio)`);
  }
  const layout: string[] = [];
  for (const tag of ["PREIN", "POSTIN", "PREUN", "POSTUN", "PRETRANS", "POSTTRANS"]) {
    const body = queryRpm(path, `%{${tag}}`).trim();
    if (body !== "" && body !== "(none)") layout.push(`contains %${tag.toLowerCase()} install script`);
  }
  const dump = outputLines(queryRpm(path, "[%{FILENAMES}\t%{FILEMODES:octal}\t%{FILEUSERNAME}\t%{FILEGROUPNAME}\n]"));
  if (dump.length === 0) throw new AuditError("the .rpm lists no files");
  const seen = new Set<string>();
  for (const line of dump) {
    const [filePath = "", rawMode = "", user = "", group = ""] = line.split("\t");
    if (!filePath.startsWith("/usr/") || filePath.split("/").includes("..")) {
      layout.push(`installs outside /usr: ${filePath}`);
    }
    if (seen.has(filePath)) layout.push(`names a file twice: ${filePath}`);
    seen.add(filePath);
    if (user !== "root" || group !== "root") layout.push(`belongs to ${user}/${group}, not root: ${filePath}`);
    const mode = parseInt(rawMode, 8);
    if (!Number.isNaN(mode)) {
      const kindBits = mode & 0o170000;
      if (kindBits !== 0o100000 && kindBits !== 0o040000 && kindBits !== 0o120000) {
        layout.push(`not a file, folder or link: ${filePath}`);
      }
      if ((mode & 0o7000) !== 0) layout.push(`runs or is kept with special rights: ${filePath}`);
      if (kindBits !== 0o120000 && (mode & 0o002) !== 0) layout.push(`anyone may change it: ${filePath}`);
    }
  }
  const cpioPath = join(scratch, "payload.cpio");
  const conv = run(["bash", "-c", `set -o pipefail; rpm2cpio "$1" > "$2"`, "_", path, cpioPath]);
  if (conv.code !== 0) throw new AuditError(`rpm2cpio failed: ${conv.stderr.trim().slice(0, 400)}`);
  const listed = outputLines(must(["cpio", "-it", "--file", cpioPath], "cpio could not list the .rpm payload"));
  for (const entry of listed) {
    const clean = entry.replace(/^\.\//, "");
    if (entry.startsWith("/") || entry.split("/").includes("..")) {
      throw new AuditError(`.rpm payload would write outside its folder: ${entry}`);
    }
    if (clean !== "." && clean !== "" && clean !== "usr" && !clean.startsWith("usr/")) {
      layout.push(`payload installs outside /usr: ${entry}`);
    }
  }
  mkdirSync(root, { recursive: true });
  const ext = run(["cpio", "-idmu", "--no-absolute-filenames", "--quiet", "--file", cpioPath], root);
  if (ext.code !== 0) throw new AuditError(`cpio could not unpack the .rpm payload: ${ext.stderr.trim().slice(0, 400)}`);
  const arch = queryRpm(path, "%{ARCH}").trim();
  const machine = arch === "x86_64" || arch === "aarch64" ? arch : null;
  return { kind: "rpm", root, layout, machine };
}

function linuxManifestLine(kind: LinuxPackageKind, file: BundleFile): string {
  const [value] = manifestLine(file).split("  ") as [string];
  return `${GENERATED.has(file.path) ? "generated" : value}  ${LINUX_SECTIONS[kind]}${file.path}`;
}

function isLinuxLine(line: string): boolean {
  return Object.values(LINUX_SECTIONS).some((section) => line.includes(`  ${section}`));
}

const LINUX_NOTE = "# The Linux packages (generated: written anew by each build, so checked by what it says).";

/** A manifest with one system's lines replaced and the other lines kept as they were. */
export function mergeManifest(old: string, fresh: { mac?: string; linux?: ReadonlyMap<LinuxPackageKind, readonly BundleFile[]> }): string {
  const oldLines = old.split("\n").filter((l) => l !== "" && l !== LINUX_NOTE);
  const mac = fresh.mac?.trimEnd().split("\n") ?? oldLines.filter((l) => !isLinuxLine(l));
  const linux = (Object.keys(LINUX_SECTIONS) as LinuxPackageKind[]).flatMap((kind) => {
    const files = fresh.linux?.get(kind);
    return files?.map((f) => linuxManifestLine(kind, f)) ?? oldLines.filter((l) => l.includes(`  ${LINUX_SECTIONS[kind]}`));
  });
  return `${[...mac, ...(linux.length ? [LINUX_NOTE, ...linux] : [])].join("\n")}\n`;
}

function checkLinuxManifest(kind: LinuxPackageKind, files: readonly BundleFile[], manifestText: string | null): CheckResult {
  if (manifestText === null) return fail("manifest", "no manifest to compare against", []);
  const section = LINUX_SECTIONS[kind];
  const expected = new Map([...parseManifest(manifestText)].filter(([path]) => path.startsWith(section)));
  const failures: string[] = [];
  for (const file of files) {
    const want = expected.get(section + file.path);
    const got = linuxManifestLine(kind, file).split("  ")[0]!;
    if (want === undefined) failures.push(`unexpected file: ${file.path}`);
    else if (got !== want) failures.push(`changed: ${file.path} (manifest ${want.slice(0, 16)}, found ${got.slice(0, 16)})`);
    expected.delete(section + file.path);
  }
  for (const path of expected.keys()) failures.push(`missing: ${path.slice(section.length)}`);
  return failures.length === 0
    ? pass("manifest", `${files.length} files match the manifest`)
    : fail("manifest", `${failures.length} difference(s)`, failures);
}

function checkLinuxLibraries(programs: readonly BundleFile[], elfOf: (f: BundleFile) => ElfFacts, container: string | null): CheckResult {
  const failures: string[] = [];
  const evidence: string[] = [];
  const machines = new Set(programs.map((f) => elfOf(f).machine as string));
  if (container !== null) machines.add(container);
  if (machines.size !== 1) failures.push(`built for more than one machine: ${[...machines].join(", ")}`);
  for (const file of programs) {
    const elf = elfOf(file);
    const loader = elf.machine === "x86_64" ? "/lib64/ld-linux-x86-64.so.2" : "/lib/ld-linux-aarch64.so.1";
    if (elf.interpreter !== loader) failures.push(`${file.path}: starts through ${elf.interpreter ?? "nothing"}, not ${loader}`);
    if (!elf.pie) failures.push(`${file.path}: always loads at the same address`);
    if (elf.executableStack) failures.push(`${file.path}: its stack can hold code`);
    for (const p of elf.searchPaths) failures.push(`${file.path}: looks for libraries in ${p}`);
    for (const lib of elf.needed) {
      const why = Object.hasOwn(LINUX_LIBRARIES, lib) ? LINUX_LIBRARIES[lib] : undefined;
      if (why === undefined) failures.push(`${file.path}: links ${lib}, which is not on the list`);
      else evidence.push(`${file.path}: ${lib} (${why})`);
    }
    const { newest, refused } = glibcNeeded(elf.versions);
    for (const name of refused) failures.push(`${file.path}: needs ${name}, newer than Ubuntu 22.04's C library (${NEWEST_GLIBC}) or private to it`);
    evidence.push(`${file.path}: needs C library ${newest}`);
  }
  return failures.length === 0
    ? pass("linked-libraries", `${programs.length} programs link only reviewed system libraries and start on Ubuntu 22.04`, evidence)
    : fail("linked-libraries", `${failures.length} problem(s)`, [...failures, ...evidence]);
}

const linuxHelper = new Set([
  "BeastQuest.ScriptApi.dll", "CommunityToolkit.Mvvm.dll", "Microsoft.CodeAnalysis.CSharp.dll",
  "Microsoft.CodeAnalysis.dll", "Newtonsoft.Json.dll", "skua-runner.dll",
  "skua-runner.deps.json", "skua-runner.runtimeconfig.json",
].map((name) => "usr/Resources/skua-runner/" + name));

function checkLinuxPrograms(kind: LinuxPackageKind, files: readonly BundleFile[], bytesOf: (f: BundleFile) => Uint8Array): CheckResult {
  const failures: string[] = [];
  for (const path of linuxHelper) {
    const file = files.find((f) => f.path === path);
    if (!file || file.kind !== "file" || isExecutableFile(file.absolute)) failures.push(path + ": expected a regular helper file without execute permission");
    else if (path.endsWith(".dll")) {
      const bytes = bytesOf(file);
      if (bytes[0] !== 0x4d || bytes[1] !== 0x5a) failures.push(path + ": invalid assembly header");
    } else {
      try { JSON.parse(new TextDecoder().decode(bytesOf(file))); }
      catch { failures.push(path + ": invalid helper metadata"); }
    }
  }
  const programs = [LINUX_APP, LINUX_CLI];
  const runnable = kind === "AppImage" ? [...programs, "AppRun"] : programs;
  for (const path of runnable) {
    const file = files.find((f) => f.path === path);
    if (file === undefined) failures.push(`${path}: missing`);
    else if (file.kind === "symlink" || !isExecutableFile(file.absolute)) failures.push(`${path}: can't be run`);
    else if (programs.includes(path) && file.kind !== "elf") failures.push(`${path}: not a Linux program`);
  }
  for (const file of files) {
    if (linuxHelper.has(file.path)) continue;
    if (HELPER_FILE_RE.test(file.path) || UNLICENSED_FILE_RE.test(basename(file.path)) || file.path.includes("skua-runner")) {
      failures.push(`${file.path}: unexpected helper file`);
    }
    if (file.kind === "symlink" || runnable.includes(file.path)) continue;
    const bytes = bytesOf(file);
    if (file.kind === "elf") failures.push(`${file.path}: a program or library that is not on the list`);
    else if (startsWithShebang(bytes)) failures.push(`${file.path}: a script`);
    else if (isMachO(bytes) || (bytes[0] === 0x4d && bytes[1] === 0x5a)) failures.push(`${file.path}: a program for another system`);
    if (isExecutableFile(file.absolute)) failures.push(`${file.path}: marked as a program`);
  }
  return failures.length === 0
    ? pass("programs", `only ${runnable.join(", ")} can be run with the reviewed C# helper files`)
    : fail("programs", `${failures.length} problem(s)`, failures);
}

/** The metainfo and, in a .deb, the control file and checksums, or in an .rpm, the RPM header. */
function checkLinuxDetails(kind: LinuxPackageKind, files: readonly BundleFile[], elfOf: (f: BundleFile) => ElfFacts, template: string, rpmPath?: string): CheckResult {
  const failures: string[] = [];
  const read = (path: string): string => {
    const file = files.find((f) => f.path === path && f.kind === "file");
    if (file === undefined) failures.push(`${path}: missing`);
    return file === undefined ? "" : readLimited(file.absolute).toString("utf8");
  };
  const meta = read(METAINFO);
  const [, version = "", date = ""] = /<release version="(\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?)" date="(\d{4}-\d\d-\d\d)"\/>/.exec(meta) ?? [];
  if (meta !== template.replace("@VERSION@", version).replace("@DATE@", date)) failures.push(`${METAINFO}: not the reviewed text with a version and a date filled in`);
  if (kind === "deb") {
    const text = read("DEBIAN/control");
    const fields: Array<[string, string]> = [];
    for (const line of text.replace(/\n$/, "").split("\n")) {
      const m = /^([A-Za-z-]+): (.+)$/.exec(line);
      if (m !== null) fields.push([m[1]!, m[2]!]);
      else if (/^ \S/.test(line) && fields.at(-1)?.[0] === "Description") continue;
      else failures.push(`DEBIAN/control: unexpected line: ${line.slice(0, 160)}`);
    }
    const got = fields.map(([name]) => name).join(", ");
    const want = DEB_FIELDS.map(([name]) => name).join(", ");
    if (got !== want) failures.push(`DEBIAN/control: has the fields ${got}, not ${want}`);
    const values = new Map(fields);
    for (const [name, value] of DEB_FIELDS) {
      if (value !== null && values.get(name) !== value) failures.push(`DEBIAN/control: ${name} is ${values.get(name)}, not ${value}`);
    }
    const programs = files.filter((f) => f.kind === "elf").map(elfOf);
    const arch = DEB_ARCH[programs[0]?.machine ?? ""];
    if (values.get("Architecture") !== arch) failures.push(`DEBIAN/control: Architecture is ${values.get("Architecture")}, but the programs are for ${arch}`);
    if (values.get("Version") !== version) failures.push(`DEBIAN/control: Version is ${values.get("Version")}, but the app's page says ${version}`);
    if (!/^\d+$/.test(values.get("Installed-Size") ?? "")) failures.push("DEBIAN/control: Installed-Size is not a number");
    const promised = /(?:^|, )libc6 \(>= (\d+(?:\.\d+)+)\)(?:,|$)/.exec(values.get("Depends") ?? "")?.[1];
    for (const elf of programs) {
      const { newest } = glibcNeeded(elf.versions);
      if (promised === undefined || compareVersions(promised, newest) < 0) failures.push(`DEBIAN/control: asks for C library ${promised ?? "(none)"}, but a program needs ${newest}`);
    }
    const sums = new Map(outputLines(read("DEBIAN/md5sums")).map((l) => [l.slice(34), l.slice(0, 34)] as const));
    for (const file of files.filter((f) => f.path.startsWith("usr/") && f.kind !== "symlink")) {
      const sum = createHash("md5").update(readLimited(file.absolute)).digest("hex");
      if (sums.get(file.path) !== `${sum}  `) failures.push(`DEBIAN/md5sums: wrong or missing for ${file.path}`);
      sums.delete(file.path);
    }
    for (const path of sums.keys()) failures.push(`DEBIAN/md5sums: names ${path}, which is not in the package`);
  } else if (kind === "rpm" && rpmPath !== undefined) {
    const header = queryRpm(rpmPath, "%{NAME}\n%{VERSION}\n%{RELEASE}\n%{ARCH}\n%{LICENSE}\n%{URL}");
    const [name, rpmVersion, release, arch, license, url] = header.split("\n");
    if (name !== "beastquest") failures.push(`RPM Name is ${name}, not beastquest`);
    if (rpmVersion !== version) failures.push(`RPM Version is ${rpmVersion}, but the app's page says ${version}`);
    if (release !== "1") failures.push(`RPM Release is ${release}, not 1`);
    const programs = files.filter((f) => f.kind === "elf").map(elfOf);
    const elfMachine = programs[0]?.machine ?? "";
    if (arch !== elfMachine) failures.push(`RPM Arch is ${arch}, but the programs are for ${elfMachine}`);
    if (license !== "GPL-3.0-or-later") failures.push(`RPM License is ${license}, not GPL-3.0-or-later`);
    if (url !== "https://github.com/beastquest-dev/BeastQuest") failures.push(`RPM URL is ${url}, not https://github.com/beastquest-dev/BeastQuest`);
    const reqs = outputLines(queryRpm(rpmPath, "[%{REQUIRENAME}\n]"));
    const promised = reqs.map((r) => /^libc\.so\.6\(GLIBC_(\d+(?:\.\d+)+)\)\(64bit\)$/.exec(r)?.[1]).find((v) => v !== undefined);
    for (const elf of programs) {
      const { newest } = glibcNeeded(elf.versions);
      if (promised === undefined || compareVersions(promised, newest) < 0) {
        failures.push(`RPM Requires: asks for C library ${promised ?? "(none)"}, but a program needs ${newest}`);
      }
    }
  }
  return failures.length === 0
    ? pass("package-details", `version ${version}, ${date}`)
    : fail("package-details", `${failures.length} problem(s)`, failures);
}

export interface LinuxAuditOptions extends AuditOptions {
  /** Tests build packages around a stand-in for the AppImage runtime. */
  readonly runtimes?: Readonly<Record<string, string>>;
}

const METAINFO_TEMPLATE = join(dirname(import.meta.path), "../app/packages/linux", METAINFO_NAME);

function auditOpenPackage(open: OpenPackage, files: readonly BundleFile[], options: AuditOptions, packagePath?: string): CheckResult[] {
  const guide = checkGuide(open.root, files.map((f) => f.path), options.guidePath);
  if (guide.hits.length) return [fail("guide-pack", guide.summary, guide.hits)];
  const programs = files.filter((f) => f.kind === "elf");
  const helperData = files.filter((f) => f.kind === "file" && linuxHelper.has(f.path));
  if (programs.length === 0) throw new AuditError(`the ${open.kind} holds no programs`);
  const { bytesOf, textBytesOf, stringsOf } = fileReader();
  const budget = new ExpansionBudget();
  const discord = checkDiscordSecrets(files, bytesOf, budget);
  if (discord.status === "FAIL") return [discord];
  const elfs = new Map<string, ElfFacts>();
  const elfOf = (f: BundleFile): ElfFacts => {
    let elf = elfs.get(f.path);
    if (elf === undefined) elfs.set(f.path, (elf = readElf(bytesOf(f))));
    return elf;
  };
  const importsOf = (f: BundleFile): string[] => [...elfOf(f).imports];
  return [
    open.layout.length === 0
      ? pass("package-layout", "only the expected parts; every file belongs to root, with no special rights")
      : fail("package-layout", `${open.layout.length} problem(s)`, open.layout),
    checkLinuxDetails(open.kind, files, elfOf, readLimited(METAINFO_TEMPLATE).toString("utf8"), packagePath),
    checkForbiddenApis(programs, helperData, stringsOf, importsOf, LINUX_FORBIDDEN_APIS),
    checkLinuxLibraries(programs, elfOf, open.machine),
    checkBuilderIdentity(files, bytesOf, options, open.root, budget),
    checkLinuxManifest(open.kind, files, options.manifestText),
    checkNetworkLiterals(programs, helperData, stringsOf, textBytesOf, bytesOf, options.hostAllowlist, budget),
    discord,
    checkLinuxPrograms(open.kind, files, bytesOf),
    checkControlSocket(programs, stringsOf, importsOf, { app: LINUX_APP, cli: LINUX_CLI }, LINUX_LISTEN_SYMBOLS),
    pass("guide-pack", guide.summary),
  ];
}

/** Every provided Linux package must install the same files under usr/. */
function checkSameFiles(files: ReadonlyMap<LinuxPackageKind, readonly BundleFile[]>): CheckResult {
  const lines = (kind: LinuxPackageKind): Set<string> =>
    new Set(
      files.get(kind)!
        .filter((f) => f.path.startsWith("usr/") && f.path !== APPIMAGE_LICENSE)
        .map((f) => `${f.path} ${f.kind === "symlink" ? readlinkSync(f.absolute) : sha256(readLimited(f.absolute))}`),
    );
  const kinds = [...files.keys()];
  const baseKind = kinds[0]!;
  const base = lines(baseKind);
  const differ: string[] = [];
  for (const kind of kinds.slice(1)) {
    const other = lines(kind);
    for (const l of new Set([...base, ...other])) {
      if (!(base.has(l) && other.has(l))) differ.push(`${baseKind} vs ${kind}: ${l.split(" ")[0]!}`);
    }
  }
  return differ.length === 0
    ? pass("same-files", `${kinds.join(", ")} hold the same ${base.size} files under usr`)
    : fail("same-files", `${kinds.join(", ")} differ`, [...new Set(differ)]);
}

function withLinuxPackages<T>(
  paths: readonly string[],
  runtimes: Readonly<Record<string, string>>,
  use: (open: ReadonlyMap<LinuxPackageKind, OpenPackage>, files: ReadonlyMap<LinuxPackageKind, readonly BundleFile[]>, sources: ReadonlyMap<LinuxPackageKind, string>) => T,
): T {
  const scratch = mkdtempSync(join(tmpdir(), "audit-linux-"));
  try {
    const open = new Map<LinuxPackageKind, OpenPackage>();
    const files = new Map<LinuxPackageKind, readonly BundleFile[]>();
    const sources = new Map<LinuxPackageKind, string>();
    for (const path of paths) {
      const kind = linuxPackageKind(path);
      if (kind === null || open.has(kind)) throw new AuditError("give at most one AppImage, one .deb, and one .rpm");
      const work = join(scratch, kind);
      const root = join(work, "root");
      mkdirSync(work);
      const abs = resolve(path);
      const pack = kind === "AppImage"
        ? openAppImage(abs, root, runtimes)
        : kind === "deb"
          ? openDeb(abs, root, work)
          : openRpm(abs, root, work);
      open.set(kind, pack);
      sources.set(kind, abs);
      files.set(kind, listBundle(root, true));
    }
    return use(open, files, sources);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

export function auditLinuxPackages(paths: readonly string[], options: LinuxAuditOptions): CheckResult[] {
  return withLinuxPackages(paths, options.runtimes ?? APPIMAGE_RUNTIMES, (open, files, sources) => {
    const results = [...open.values()].flatMap((o) =>
      auditOpenPackage(o, files.get(o.kind)!, options, sources.get(o.kind)).map((r) => ({ ...r, name: `${o.kind} ${r.name}` })),
    );
    // A leaked secret or guide is reported alone, as on the Mac.
    if (open.size >= 2 && results.every((r) => r.status === "PASS" || !/guide-pack|discord-secrets/.test(r.name))) results.push(checkSameFiles(files));
    return results;
  });
}

export function formatResults(results: readonly CheckResult[]): string {
  const lines: string[] = [];
  for (const r of results) {
    lines.push(`${r.status} ${r.name}: ${r.summary}`);
    for (const e of r.evidence) lines.push(`    ${e}`);
  }
  const failed = results.filter((r) => r.status === "FAIL").length;
  lines.push(failed === 0 ? `AUDIT PASSED (${results.length} checks)` : `AUDIT FAILED (${failed} of ${results.length} checks)`);
  return lines.join("\n");
}

export const DEFAULT_MANIFEST = join(dirname(import.meta.path), "release-manifest.txt");

function main(argv: readonly string[]): number {
  const args = [...argv];
  const write = args.includes("--write-manifest");
  const manifestFlag = args.indexOf("--manifest");
  const manifestPath = manifestFlag >= 0 ? args[manifestFlag + 1] : DEFAULT_MANIFEST;
  const positional = args.filter((a, i) => !a.startsWith("--") && !(manifestFlag >= 0 && i === manifestFlag + 1));
  const linux = positional.length > 0 && positional.every((p) => linuxPackageKind(p) !== null);
  if ((positional.length !== 1 && !linux) || manifestPath === undefined) {
    console.error("usage: bun scripts/audit-release.ts <BeastQuest.app> | <AppImage> <deb> <rpm> [--manifest <file>] [--write-manifest]");
    return 2;
  }
  const bundle = positional[0]!;
  const oldManifest = () => (existsSync(manifestPath) ? readLimited(manifestPath).toString("utf8") : null);
  try {
    if (linux) {
      if (write) {
        return withLinuxPackages(positional, APPIMAGE_RUNTIMES, (open, files) => {
          for (const [kind, { root }] of open) {
            const guide = checkGuide(root, files.get(kind)!.map((f) => f.path));
            if (guide.hits.length) {
              console.error(formatResults([fail("guide-pack", guide.summary, guide.hits)]));
              return 1;
            }
          }
          writeAtomic(manifestPath, mergeManifest(oldManifest() ?? "", { linux: files }));
          console.log(`wrote ${manifestPath}`);
          return 0;
        });
      }
      const results = auditLinuxPackages(positional, {
        manifestText: oldManifest(),
        hostAllowlist: { ...HOST_ALLOWLIST, ...LINUX_HOST_ALLOWLIST },
        identifiers: builderIdentifiers(dirname(import.meta.path)),
      });
      console.log(formatResults(results));
      return results.some((r) => r.status === "FAIL") ? 1 : 0;
    }
    if (write) {
      const root = resolve(bundle);
      // Without this, a mistyped path lists that whole folder as the app.
      if (!existsSync(join(root, "Contents/Info.plist"))) {
        console.error(`audit error: ${root} is not an app, so the manifest was left as it is`);
        return 2;
      }
      const files = listBundle(root);
      const guide = checkGuide(root, files.map(f => f.path));
      if (guide.hits.length) {
        console.error(formatResults([fail("guide-pack", guide.summary, guide.hits)]));
        return 1;
      }
      console.log(guide.summary);
      writeAtomic(manifestPath, mergeManifest(oldManifest() ?? "", { mac: formatManifest(files) }));
      console.log(`wrote ${manifestPath}`);
      return 0;
    }
    const results = auditBundle(bundle, {
      manifestText: oldManifest(),
      hostAllowlist: HOST_ALLOWLIST,
      identifiers: builderIdentifiers(dirname(import.meta.path)),
    });
    console.log(formatResults(results));
    return results.some((r) => r.status === "FAIL") ? 1 : 0;
  } catch (err) {
    console.error(`audit error: ${err instanceof Error ? err.message : String(err)}`);
    return 2;
  }
}

if (import.meta.main) process.exit(main(Bun.argv.slice(2)));
