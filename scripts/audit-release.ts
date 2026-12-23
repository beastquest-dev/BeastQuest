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
 * Maintainers: after a deliberate change to the bundle's files, rewrite the manifest with
 *   bun scripts/audit-release.ts <App> --write-manifest
 * and review the diff before committing it.
 */

import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdtempSync,
  readdirSync,
  readlinkSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { isIP, isIPv6 } from "node:net";
import { ExpansionBudget } from "./packed.ts";
import { readLimited, readPrefix, writeAtomic } from "./safe-file.ts";
import { inflateSync } from "node:zlib";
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
  // Seen in the release build of 20261222. A build that packs its strings differently fails here
  // until the new run is read and listed (and the old one removed).
  "www.aq.comaqwwiki.wikidot.com": `${ADJACENT}www.aq.com + aqwwiki.wikidot.com (the Help menu's links)`,
  "aqwwiki.wikidot.combeastquestcheck": `${ADJACENT}aqwwiki.wikidot.com + "BeastQuest", "Check for new versions"`,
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
  readonly kind: "macho" | "file" | "symlink";
}

// ---------------------------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------------------------

class AuditError extends Error {}

function run(cmd: readonly string[]): { code: number; stdout: string; stderr: string } {
  const proc = Bun.spawnSync([...cmd], { stdout: "pipe", stderr: "pipe" });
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

export function listBundle(root: string): BundleFile[] {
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
        out.push({ path: rel, absolute, kind: isMachO(head) ? "macho" : "file" });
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
  return file.path.startsWith(HELPER_DIR);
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
  if (file.kind === "macho") return `macho  ${file.path}`;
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
): CheckResult {
  const evidence: string[] = [];
  let imports = 0;
  for (const file of machos) {
    const symbols = undefinedSymbols(file.absolute);
    imports += symbols.length;
    for (const symbol of symbols) {
      const hit = FORBIDDEN_APIS.find((api) => symbol.includes(api));
      if (hit !== undefined) evidence.push(`${file.path}: imports ${symbol}`);
    }
  }
  for (const file of [...machos, ...helperData]) {
    for (const s of stringsOf(file)) {
      const hit = FORBIDDEN_APIS.find((api) => s.includes(api));
      if (hit !== undefined) evidence.push(`${file.path}: string names ${hit}: "${s.slice(0, 120)}"`);
    }
  }
  const scope = `${machos.length} binaries and ${helperData.length} helper assemblies, ${imports} imported symbols, ${FORBIDDEN_APIS.length} forbidden names`;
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
    if (file.kind === "macho") {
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
      for (const at of lzmaSwfOffsets(bytes)) {
        evidence.push(`${part.label}: holds an LZMA-packed Flash movie at byte ${at}, which can't be opened here, so it was not checked`);
      }
      const meta = pngMetadata(bytes, budget);
      if (meta.length) scan(part.label + " (image metadata)", meta.join("\n"));
    }
  }
  const xattrs = run(["xattr", "-r", "-l", root]);
  if (xattrs.code !== 0 || xattrs.stderr.trim()) return fail("builder-identity", "Could not inspect extended attributes", []);
  scan("extended attributes", xattrs.stdout.split(root).join("<App>"));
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
  const expected = parseManifest(manifestText);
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
  const add = (file: BundleFile, label: string, host: string, context: string): void => {
    const seen = found.get(host);
    if (seen === undefined) found.set(host, { file: label, context, helperOnly: inHelper(file) });
    else if (!inHelper(file) && seen.helperOnly) found.set(host, { file: label, context, helperOnly: false });
  };
  let swfs = 0;
  for (const file of [...machos, ...helperData]) {
    const sources: Array<{ label: string; strings: string[] }> = [];
    const hashes = file.kind === "macho" ? signatureHashRanges(bytesOf(file)) : [];
    if (hashes.length === 0) {
      sources.push({ label: file.path, strings: stringsOf(file) });
    } else {
      // Text that only touches a hash slot is read as usual.
      const outside: string[] = [];
      const inside: string[] = [];
      for (const { start, text } of printableRuns(textBytesOf(file), 4, true)) {
        (hashes.some((h) => start >= h.start && start + text.length <= h.end) ? inside : outside).push(text);
      }
      sources.push({ label: file.path, strings: outside });
      for (const [host, context] of extractNetworkLiterals(inside).hosts) {
        if (isIP(host) !== 0) add(file, file.path, host, context);
        else byChance.set(host, file.path);
      }
    }
    if (file.kind === "macho") {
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
  const scope = `${found.size} distinct hosts/IPs in ${machos.length} binaries, ${helperData.length} helper assemblies and ${swfs} embedded SWF(s)`;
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
): CheckResult {
  const failures: string[] = [];
  const evidence: string[] = [];
  const app = machos.find((f) => f.path === "Contents/MacOS/beastquest");
  const cli = machos.find((f) => f.path === "Contents/MacOS/beastquest-cli");
  if (app === undefined) failures.push("Contents/MacOS/beastquest: missing");
  else {
    const strings = stringsOf(app);
    for (const name of CONTROL_SOCKET_NAMES) {
      if (strings.some((s) => s.includes(name))) evidence.push(`${app.path}: names ${name}`);
      else failures.push(`${app.path}: does not name ${name}; the control server changed, review it`);
    }
  }
  if (cli === undefined) failures.push("Contents/MacOS/beastquest-cli: missing");
  else {
    const imports = new Set(importsOf(cli));
    const listening = LISTEN_SYMBOLS.filter((s) => imports.has(s));
    if (listening.length > 0) failures.push(`${cli.path}: imports ${listening.join(", ")}; the CLI must only connect`);
    else evidence.push(`${cli.path}: imports no ${LISTEN_SYMBOLS.join(", ")} (it only connects)`);
  }
  return failures.length === 0
    ? pass("control-socket", "socket and settings file named; the CLI cannot accept connections", evidence)
    : fail("control-socket", `${failures.length} problem(s)`, [...failures, ...evidence]);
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
  if (positional.length !== 1 || manifestPath === undefined) {
    console.error("usage: bun scripts/audit-release.ts <BeastQuest.app> [--manifest <file>] [--write-manifest]");
    return 2;
  }
  const bundle = positional[0]!;
  try {
    if (write) {
      const root = resolve(bundle);
      const files = listBundle(root);
      const guide = checkGuide(root, files.map(f => f.path));
      if (guide.hits.length) {
        console.error(formatResults([fail("guide-pack", guide.summary, guide.hits)]));
        return 1;
      }
      console.log(guide.summary);
      writeAtomic(manifestPath, formatManifest(files));
      console.log(`wrote ${manifestPath}`);
      return 0;
    }
    const results = auditBundle(bundle, {
      manifestText: existsSync(manifestPath) ? readLimited(manifestPath).toString("utf8") : null,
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
