/**
 * Tests for scripts/audit-release.ts. Each test builds a small fake app bundle around a tiny C
 * program (compiled with the system clang) that carries one violation, and asserts the audit
 * fails that check and only that check. Run with: bun test scripts/audit-release.test.ts
 */

import { afterAll, beforeAll, describe, expect, spyOn, test } from "bun:test";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  type AuditOptions,
  type CheckResult,
  HELPER_HOST_ALLOWLIST,
  HOST_ALLOWLIST,
  auditBundle,
  discordSecrets,
  embeddedSwfs,
  extractNetworkLiterals,
  formatManifest,
  formatResults,
  hostAllowed,
  listBundle,
  lzmaSwfOffsets,
  printableStrings,
  embeddedGzips,
  signatureHashRanges,
  utf16Strings,
} from "./audit-release.ts";
import { APPIMAGE_RUNTIMES, auditLinuxPackages, cutConstantPieces, glibcNeeded, isElf, linuxPackageKind, mergeManifest, readElf } from "./audit-release.ts";
import { ExpansionBudget } from "./packed.ts";
import { createHash } from "node:crypto";
import { deflateSync, gzipSync } from "node:zlib";
import { MARKER } from "./guide-format.ts";
import { type Identifier, needlesFor, scanForIdentity } from "./identity.ts";

// Home paths are assembled at run time so this file itself holds none (the source export
// scans every file with the same checks).
const FAKE_HOME_PATH = ["", "Users", "fakebuilder"].join("/");
const OTHER_HOME_PATH = ["", "home", "someoneelse"].join("/");

const FAKE_IDENTIFIERS: readonly Identifier[] = [
  { source: "$USER", value: "fakebuilder" },
  { source: "$HOME", value: FAKE_HOME_PATH },
  { source: "account full name", value: "Pat Q Quorvex" },
  { source: "account full name (word)", value: "Quorvex" },
  { source: "git user.name", value: "FakeGitName" },
  { source: "git user.email", value: "fake.builder@example.net" },
  { source: "host name", value: "fake-host-77" },
  { source: "scutil ComputerName", value: "Fake Host 77" },
  { source: "short value", value: "zq" },
];
const TEST_ALLOWLIST: Readonly<Record<string, string>> = {
  "game.aq.com": "contacted: test entry",
  "127.0.0.1": "loopback: test entry",
  // codesign embeds the entitlements plist, with its DTD URL, in the binary.
  "www.apple.com": "text: plist document type",
};

const CLEAN_PLIST = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>beastquest</string>
<key>CFBundleIdentifier</key><string>app.beastquest.test</string>
<key>CFBundlePackageType</key><string>APPL</string>
EXTRA
</dict></plist>
`;

const CLEAN_C = `#include <stdio.h>
int main(void) { puts("hello from https://game.aq.com/game/"); return 0; }
`;

const CLEAN_CLI_C = `int main(void) { return 0; }
`;

/** Appended to the app's source: the names the control-socket and helper-sandbox checks look for. */
const CONTROL_NAMES_C = `
__attribute__((used)) static const char bq_control_names[] = "control.sock beastquest-control.txt";
`;

const LAUNCHER_C = `
__attribute__((used)) static const char bq_helper_exec[] = "/usr/bin/sandbox-exec";
__attribute__((used)) static const char bq_profile_head[] = "(version 1)\\n(deny default)\\n";
__attribute__((used)) static const char bq_profile_pg[] = "(deny syscall-unix (syscall-number SYS_setpgid SYS_setsid))";
__attribute__((used)) static const char bq_profile_map[] = "(deny file-map-executable)";
`;

let workdir = "";

beforeAll(() => {
  workdir = mkdtempSync(join(tmpdir(), "bq-audit-test-"));
});
afterAll(() => {
  if (workdir !== "") rmSync(workdir, { recursive: true, force: true });
});

interface FakeBundleSpec {
  readonly name: string;
  readonly cSource?: string;
  readonly linkFlags?: readonly string[];
  readonly plistExtra?: string;
  /** Files written into Contents/Resources before signing. */
  readonly extraFiles?: Readonly<Record<string, string | Uint8Array>>;
  readonly entitlements?: string;
  /** Source of Contents/MacOS/beastquest-cli (a clean program by default). */
  readonly cliSource?: string;
  /** Leave the control socket's names out of the app binary. */
  readonly noControlNames?: boolean;
  /** Leave the helper launcher and its sandbox profile out of the app binary. */
  readonly noLauncher?: boolean;
  /** Entitlements for the CLI, as plist keys and values. */
  readonly cliEntitlements?: string;
  /** Bundle paths that get a copy of the CLI binary (an extra program). */
  readonly extraPrograms?: readonly string[];
  /** Sign the app binary or the CLI without the hardened runtime. */
  readonly unhardened?: "app" | "cli";
  /** Add a fake C# helper folder (Contents/Resources/skua-runner) as the build script does. */
  readonly helper?: FakeHelperSpec;
}

interface FakeHelperSpec {
  /** Extra files in the helper folder (a path with "/" makes a sub-folder). */
  readonly files?: Readonly<Record<string, string | Uint8Array>>;
  /** Entitlement keys for the helper program (the two the helper needs by default). */
  readonly entitlements?: readonly string[];
  /** Appended to the helper library's source (a different value is different code). */
  readonly libSource?: string;
  /** Give the helper program a library search path. */
  readonly rpath?: string;
}

const HELPER_KEYS = ["com.apple.security.cs.allow-jit", "com.apple.security.cs.disable-library-validation"];

function entitlementsPlist(keys: readonly string[]): string {
  const body = keys.map((k) => `<key>${k}</key><true/>`).join("");
  return `<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict>${body}</dict></plist>\n`;
}

/** The helper folder: a program linking a library beside it by @loader_path, and .NET-style data. */
function makeHelper(app: string, name: string, h: FakeHelperSpec): void {
  const dir = join(app, "Contents", "Resources", "skua-runner");
  mkdirSync(dir, { recursive: true });
  const libSrc = join(workdir, `${name}-lib.c`);
  writeFileSync(libSrc, `int fake_lib(void) { return 7; }\n${h.libSource ?? ""}`);
  sh(["clang", "-O0", "-dynamiclib", "-install_name", "@rpath/libfake.dylib", "-o", join(dir, "libfake.dylib"), libSrc]);
  const progSrc = join(workdir, `${name}-runner.c`);
  writeFileSync(progSrc, "int fake_lib(void);\nint main(void) { return fake_lib() == 7 ? 0 : 1; }\n");
  sh(["clang", "-O0", "-o", join(dir, "skua-runner"), progSrc, join(dir, "libfake.dylib"), ...(h.rpath === undefined ? [] : [`-Wl,-rpath,${h.rpath}`])]);
  sh(["install_name_tool", "-change", "@rpath/libfake.dylib", "@loader_path/libfake.dylib", join(dir, "skua-runner")]);
  const data: Record<string, string | Uint8Array> = {
    "skua-runner.dll": "MZ fake assembly",
    "skua-runner.deps.json": "{}\n",
    "skua-runner.runtimeconfig.json": "{}\n",
    ...(h.files ?? {}),
  };
  for (const [file, content] of Object.entries(data)) {
    mkdirSync(join(dir, file, ".."), { recursive: true });
    writeFileSync(join(dir, file), content);
    chmodSync(join(dir, file), 0o644);
  }
  sh(["codesign", "--force", "--sign", "-", "--options", "runtime", join(dir, "libfake.dylib")]);
  const ents = join(workdir, `${name}-runner.entitlements`);
  writeFileSync(ents, entitlementsPlist(h.entitlements ?? HELPER_KEYS));
  sh(["codesign", "--force", "--sign", "-", "--options", "runtime", "--entitlements", ents, join(dir, "skua-runner")]);
}

function sh(cmd: readonly string[]): void {
  const p = Bun.spawnSync([...cmd], { stdout: "pipe", stderr: "pipe" });
  if (p.exitCode !== 0) throw new Error(`${cmd.join(" ")} failed: ${p.stderr.toString()}`);
}

/** Builds Fake.app with one binary and an Info.plist, signs it ad hoc, returns its path. */
function makeBundle(spec: FakeBundleSpec): string {
  const app = join(workdir, `${spec.name}.app`);
  const macos = join(app, "Contents", "MacOS");
  mkdirSync(macos, { recursive: true });
  mkdirSync(join(app, "Contents", "Resources"), { recursive: true });
  writeFileSync(join(app, "Contents", "Info.plist"), CLEAN_PLIST.replace("EXTRA", spec.plistExtra ?? ""));
  writeFileSync(join(app, "Contents", "Resources", "readme.txt"), "fake resource\n");
  for (const [name, content] of Object.entries(spec.extraFiles ?? {})) {
    writeFileSync(join(app, "Contents", "Resources", name), content);
  }
  const src = join(workdir, `${spec.name}.c`);
  writeFileSync(src, (spec.cSource ?? CLEAN_C) + (spec.noControlNames === true ? "" : CONTROL_NAMES_C + (spec.noLauncher === true ? "" : LAUNCHER_C)));
  sh(["clang", "-O0", "-o", join(macos, "beastquest"), src, ...(spec.linkFlags ?? [])]);
  const cliSrc = join(workdir, `${spec.name}-cli.c`);
  writeFileSync(cliSrc, spec.cliSource ?? CLEAN_CLI_C);
  sh(["clang", "-O0", "-o", join(macos, "beastquest-cli"), cliSrc]);
  for (const extra of spec.extraPrograms ?? []) {
    sh(["cp", join(macos, "beastquest-cli"), join(app, extra)]);
  }
  if (spec.helper !== undefined) makeHelper(app, spec.name, spec.helper);
  // Nested programs are signed before the bundle, as the build script does.
  for (const nested of [join(macos, "beastquest-cli"), ...(spec.extraPrograms ?? []).map((p) => join(app, p))]) {
    const runtime = spec.unhardened === "cli" && nested.endsWith("/beastquest-cli") ? [] : ["--options", "runtime"];
    const ents: string[] = [];
    if (spec.cliEntitlements !== undefined && nested.endsWith("/beastquest-cli")) {
      ents.push("--entitlements", join(workdir, `${spec.name}-cli.entitlements`));
      writeFileSync(ents[1]!, entitlementsPlist([]).replace("<dict>", `<dict>${spec.cliEntitlements}`));
    }
    sh(["codesign", "--force", "--sign", "-", ...runtime, ...ents, nested]);
  }
  const signArgs = ["codesign", "--force", "--sign", "-", ...(spec.unhardened === "app" ? [] : ["--options", "runtime"])];
  if (spec.entitlements !== undefined) {
    const ents = join(workdir, `${spec.name}.entitlements`);
    writeFileSync(
      ents,
      `<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict>${spec.entitlements}</dict></plist>\n`,
    );
    signArgs.push("--entitlements", ents);
  }
  sh([...signArgs, app]);
  return app;
}

/** A one-pixel PNG with a zTXt chunk (compressed text, as image editors write an author). */
function pngWithCompressedText(keyword: string, text: string): Uint8Array {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (b: Buffer): number => {
    let c = 0xffffffff;
    for (const x of b) c = crcTable[(c ^ x) & 0xff]! ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type: string, data: Buffer): Buffer => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
    const sum = Buffer.alloc(4);
    sum.writeUInt32BE(crc(body));
    return Buffer.concat([len, body, sum]);
  };
  const ihdr = Buffer.from([0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
  const ztxt = Buffer.concat([Buffer.from(`${keyword}\0\0`, "latin1"), deflateSync(Buffer.from(text, "latin1"))]);
  const idat = deflateSync(Buffer.from([0, 0, 0, 0, 0]));
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("zTXt", ztxt),
    chunk("IDAT", idat),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** Manifest of the bundle as it is now (what a maintainer would have checked in). */
function manifestOf(app: string): string {
  return formatManifest(listBundle(app));
}

/** A C program that embeds a zlib-compressed ("CWS") SWF whose body holds `text`. */
function swfProgram(text: string): string {
  const body = Buffer.concat([Buffer.alloc(13), Buffer.from(`${text}\0`)]);
  const header = Buffer.alloc(8);
  header.write("CWS", 0, "latin1");
  header[3] = 10;
  header.writeUInt32LE(body.length + 8, 4);
  const bytes = Array.from(Buffer.concat([header, deflateSync(body)])).join(",");
  return `static const unsigned char movie[] = {${bytes}};
int main(void) { return movie[0] == 0; }
`;
}

function bytesProgram(bytes: Uint8Array): string {
  return `static const unsigned char packed[] = {${Array.from(bytes).join(",")}};
int main(int argc, char **argv) { (void)argv; return packed[argc] == 0; }
`;
}

function options(manifestText: string | null): AuditOptions {
  return { manifestText, hostAllowlist: TEST_ALLOWLIST, identifiers: FAKE_IDENTIFIERS, guidePath: join(workdir, "missing.json") };
}

function byName(results: readonly CheckResult[]): Record<string, CheckResult> {
  return Object.fromEntries(results.map((r) => [r.name, r]));
}

function failedChecks(results: readonly CheckResult[]): string[] {
  return results.filter((r) => r.status === "FAIL").map((r) => r.name);
}

describe("network literal extraction", () => {
  test("URLs packed back to back are each found", () => {
    const hosts = [
      ...extractNetworkLiterals([
        "socks4ahttps://api.ipify.orghttps://api6.ipify.orghttps://ipv4.icanhazip.comhttps://ipv6.icanhazip.comRetry",
        "see one.example.comhttps://two.example.net/x",
      ]).hosts.keys(),
    ].sort();
    expect(hosts).toEqual([
      "api.ipify.org",
      "api6.ipify.org",
      "ipv4.icanhazip.com",
      "ipv6.icanhazip.comretry",
      "one.example.com",
      "two.example.net",
    ]);
  });
});

describe("audit-release on fake bundles", () => {
  test("the update-check address fails network-literals even on an allowed host", () => {
    const app = makeBundle({
      name: "UpdateCheck",
      cSource: `#include <stdio.h>
int main(void) { puts("https://game.aq.com/repos/Froztt13/BeastQuest/releases/latest"); puts("https://game.aq.com/x/y/releases/latest"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["network-literals"]);
    expect(byName(results)["network-literals"]!.evidence.join("\n")).toContain("names repos/Froztt13/BeastQuest/releases");
    expect(byName(results)["network-literals"]!.evidence).toHaveLength(1);
  });

  test("a third program fails programs", () => {
    const app = makeBundle({ name: "ThirdProgram", extraPrograms: ["Contents/MacOS/skua-helper"] });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["programs"]);
    expect(byName(results)["programs"]!.evidence.join("\n")).toContain("Contents/MacOS/skua-helper: a program not on ALLOWED_PROGRAMS");
  });

  test("a shell launcher fails programs", () => {
    const app = makeBundle({ name: "Launcher", extraFiles: { "run-helper": "#!/bin/sh\nexec true\n" } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["programs"]);
    expect(byName(results)["programs"]!.evidence.join("\n")).toContain('Contents/Resources/run-helper: a script ("#!")');
  });

  test("a sandbox profile fails programs", () => {
    const app = makeBundle({ name: "Profile", extraFiles: { "helper.sb": "(version 1)\n(deny default)\n" } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["programs"]);
    expect(byName(results)["programs"]!.evidence.join("\n")).toContain("helper.sb: a script helper or sandbox profile file");
  });

  test("a bundled helper with no launcher in the app fails helper-sandbox", () => {
    const app = makeBundle({ name: "NoLauncher", helper: {}, noLauncher: true });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["helper-sandbox"]);
    expect(byName(results)["helper-sandbox"]!.evidence.join("\n")).toContain("the app holds the C# helper but does not name /usr/bin/sandbox-exec");
  });

  test("an app with neither a helper nor a launcher passes helper-sandbox", () => {
    const app = makeBundle({ name: "NoHelper", noLauncher: true });
    expect(failedChecks(auditBundle(app, options(manifestOf(app))))).toEqual([]);
  });

  test("any entitlement on the app or the CLI fails entitlements, even one nobody thought to deny", () => {
    const key = "<key>com.apple.security.network.server</key><true/>";
    const off = "<key>com.apple.security.cs.allow-jit</key><false/>";
    for (const [name, spec, path] of [
      ["AppExtra", { entitlements: key }, "beastquest"],
      ["CliExtra", { cliEntitlements: key }, "beastquest-cli"],
      ["CliOff", { cliEntitlements: off }, "beastquest-cli"],
    ] as const) {
      const app = makeBundle({ name, ...spec });
      const results = auditBundle(app, options(manifestOf(app)));
      expect(failedChecks(results)).toEqual(["entitlements"]);
      expect(byName(results)["entitlements"]!.evidence[0]).toStartWith(`Contents/MacOS/${path}: entitlement com.apple.security.`);
    }
  });

  test("a different domain that starts with an approved name fails network-literals", () => {
    const app = makeBundle({
      name: "LongerDomain",
      cSource: `#include <stdio.h>
int main(void) { puts("https://game.aq.community/x"); puts("https://game.aq.company:443/x"); puts("https://user@game.aq.computer/"); puts("https://game.aq.com:443/ok"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["network-literals"]);
    expect(byName(results)["network-literals"]!.evidence.map((e) => e.split(" ")[0]).sort()).toEqual(["game.aq.community", "game.aq.company", "game.aq.computer"]);
  });

  test("a helper profile that allows the network fails helper-sandbox", () => {
    const app = makeBundle({
      name: "NetProfile",
      cSource: `#include <stdio.h>
int main(void) { puts("(allow network-outbound (remote ip))"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["helper-sandbox"]);
    expect(byName(results)["helper-sandbox"]!.evidence.join("\n")).toContain("a sandbox rule that opens");
  });

  test("a launcher without the deny-by-default profile fails helper-sandbox", () => {
    const app = makeBundle({
      name: "OpenProfile",
      noControlNames: true,
      cSource: `#include <stdio.h>
__attribute__((used)) static const char n[] = "control.sock beastquest-control.txt";
int main(void) { puts("/usr/bin/sandbox-exec"); puts("(version 1)"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["helper-sandbox"]);
    expect(byName(results)["helper-sandbox"]!.evidence.join("\n")).toContain("lacks (deny default)");
  });

  test("a CLI that names sandbox-exec fails helper-sandbox", () => {
    const app = makeBundle({
      name: "CliLauncher",
      cliSource: `#include <stdio.h>
int main(void) { puts("/usr/bin/sandbox-exec"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["helper-sandbox"]);
    expect(byName(results)["helper-sandbox"]!.evidence.join("\n")).toContain("only the app launches helpers");
  });

  test("a CLI that can accept connections fails control-socket", () => {
    const app = makeBundle({
      name: "ListeningCli",
      cliSource: `#include <sys/socket.h>
int main(void) { return listen(3, 1) + accept(3, 0, 0); }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["control-socket"]);
    expect(byName(results)["control-socket"]!.evidence.join("\n")).toContain("the CLI must only connect");
  });

  test("an app that no longer names its control socket fails control-socket", () => {
    const app = makeBundle({ name: "NoControl", noControlNames: true });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["control-socket"]);
    expect(byName(results)["control-socket"]!.evidence.join("\n")).toContain("does not name control.sock");
  });

  test("a clean bundle passes every check", () => {
    const app = makeBundle({ name: "Clean" });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual([]);
    expect(byName(results)["guide-pack"]!.summary).toContain("private terms were not checked");
  });

  test("a marker compiled into a signed program fails even without a local guide", () => {
    const app = makeBundle({ name: "GuideBinary", cSource: CLEAN_C + '\nconst char hidden[] = "' + MARKER + '";\n' });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["guide-pack"]);
    expect(results[0]!.evidence).toContain("Contents/MacOS/beastquest: marker");
    expect(JSON.stringify(results)).not.toContain(MARKER);
  });

  test("private text is caught before any other check can print its context", () => {
    const term = "CopperOrchard";
    const advice = "Watch for striped umbrellas by the north gate.";
    const guidePath = join(workdir, "local.json");
    writeFileSync(guidePath, JSON.stringify({
      version: 1, marker: MARKER, private_terms: [term],
      entries: [{ kind: "general", name: "Gate", topic: "Travel", advice,
        source_file: "notes.md", source_date: "2025-05-04", claim: "opinion" }],
    }), { mode: 0o600 });
    const app = makeBundle({ name: "GuideResources", extraFiles: {
      "hints.dat": Buffer.concat([Buffer.from([255]), Buffer.from(term.toUpperCase(), "utf16le")]),
      "tips.dat": "fakebuilder " + advice,
    } });
    const results = auditBundle(app, { ...options(manifestOf(app)), guidePath });
    expect(failedChecks(results)).toEqual(["guide-pack"]);
    expect(results[0]!.evidence).toEqual(["Contents/Resources/hints.dat: private term", "Contents/Resources/tips.dat: advice"]);
    expect(JSON.stringify(results).toLowerCase()).not.toContain(term.toLowerCase());
    expect(JSON.stringify(results)).not.toContain(advice);
  });

  test("an IOHIDManager import fails forbidden-apis", () => {
    const app = makeBundle({
      name: "Hid",
      cSource: `#include <IOKit/hid/IOHIDManager.h>
int main(void) { IOHIDManagerRef m = IOHIDManagerCreate(0, 0); return m == 0; }
`,
      linkFlags: ["-framework", "IOKit", "-framework", "CoreFoundation"],
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["forbidden-apis"]);
    expect(byName(results)["forbidden-apis"]!.evidence.join("\n")).toContain("imports _IOHIDManagerCreate");
  });

  test("a CGEventTap import fails forbidden-apis", () => {
    const app = makeBundle({
      name: "Tap",
      cSource: `#include <ApplicationServices/ApplicationServices.h>
int main(void) { CFMachPortRef p = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, 0, 0, 0, 0); return p == 0; }
`,
      linkFlags: ["-framework", "ApplicationServices"],
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["forbidden-apis"]);
    expect(byName(results)["forbidden-apis"]!.evidence.join("\n")).toContain("CGEventTapCreate");
  });

  test("a forbidden API looked up by name at run time (dlsym) fails forbidden-apis", () => {
    const app = makeBundle({
      name: "Dlsym",
      cSource: `#include <dlfcn.h>
int main(void) { void *f = dlsym(RTLD_DEFAULT, "CGWindowListCreateImage"); return f == 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["forbidden-apis"]);
    expect(byName(results)["forbidden-apis"]!.evidence.join("\n")).toContain("string names CGWindowListCreateImage");
  });

  for (const tool of ["xattr", "codesign"]) {
    test(tool + " inspection failures prevent a clean audit", () => {
      const app = makeBundle({ name: "Inspection" + tool });
      const opts = options(manifestOf(app));
      const run = Bun.spawnSync;
      const mock = spyOn(Bun, "spawnSync").mockImplementation(((cmd: string[], settings: object) => {
        if (cmd[0] === tool && (tool === "xattr" || cmd.includes("--entitlements"))) {
          return { exitCode: 1, stdout: Buffer.alloc(0), stderr: Buffer.from("private diagnostic") };
        }
        return run(cmd, settings);
      }) as typeof Bun.spawnSync);
      try {
        const results = auditBundle(app, opts);
        expect(failedChecks(results)).toContain(tool === "xattr" ? "builder-identity" : "entitlements");
        expect(formatResults(results)).not.toContain("private diagnostic");
      } finally {
        mock.mockRestore();
      }
    });
  }

  test("wide builder names fail the bundle check in resources and movies", () => {
    const name = Buffer.from("fakebuilder", "utf16le");
    const header = Buffer.from("CWS\n0000");
    header.writeUInt32LE(name.length + 8, 4);
    const app = makeBundle({ name: "Wide" });
    writeFileSync(join(app, "Contents", "Resources", "readme.txt"), Buffer.concat([name, header, deflateSync(name)]));
    const result = byName(auditBundle(app, options(manifestOf(app))))["builder-identity"]!;
    expect(result.status).toBe("FAIL");
    const evidence = result.evidence.join("\n");
    expect(evidence).toContain("readme.txt (UTF-16 text)");
    expect(evidence).toContain("(embedded SWF) (UTF-16 text)");
  });

  test("a /Users/ path inside the binary fails builder-identity", () => {
    const app = makeBundle({
      name: "Paths",
      cSource: `#include <stdio.h>
int main(void) { puts("${FAKE_HOME_PATH}/.cargo/registry/src/lib.rs"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    const evidence = byName(results)["builder-identity"]!.evidence.join("\n");
    expect(evidence).toContain("/Users/<name>/");
    expect(evidence).toContain('$USER "fakebuilder"');
  });

  test("a build path inside a compressed SWF in the binary fails builder-identity", () => {
    const app = makeBundle({ name: "SwfPath", cSource: swfProgram(`${FAKE_HOME_PATH}/host/Main.as`) });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    expect(byName(results)["builder-identity"]!.evidence.join("\n")).toContain("(embedded SWF)");
  });

  test("the builder's account name alone fails builder-identity", () => {
    const app = makeBundle({
      name: "Username",
      cSource: `#include <stdio.h>
int main(void) { puts("built by fakebuilder"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
  });

  test("another person's home path fails builder-identity, whoever they are", () => {
    const app = makeBundle({
      name: "OtherHome",
      cSource: `#include <stdio.h>
int main(void) { puts("${OTHER_HOME_PATH}/src/main.rs"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    expect(byName(results)["builder-identity"]!.evidence.join("\n")).toContain("/home/<name>/");
  });

  for (const [what, text] of [
    ["git user.name, in another case", "signed off by fakegitname"],
    ["git user.email", "contact fake.builder@example.net"],
    ["the host name", "built on FAKE-HOST-77"],
    ["the ComputerName with its space", "Fake Host 77 build"],
    ["the full name", "Copyright Pat Q Quorvex"],
  ] as const) {
    test(`${what} in a resource file fails builder-identity`, () => {
      const app = makeBundle({ name: `Id${what.replace(/[^A-Za-z]/g, "")}`, extraFiles: { "notes.txt": `${text}\n` } });
      const results = auditBundle(app, options(manifestOf(app)));
      expect(failedChecks(results)).toEqual(["builder-identity"]);
    });
  }

  test("a builder name in a file name fails builder-identity", () => {
    const app = makeBundle({ name: "FileName", extraFiles: { "fakebuilder-settings.json": "{}\n" } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    expect(byName(results)["builder-identity"]!.evidence.join("\n")).toContain("file names");
  });

  test("an author name compressed in a PNG text chunk fails builder-identity", () => {
    const app = makeBundle({ name: "PngMeta", extraFiles: { "Icon.icns": pngWithCompressedText("Author", "Pat Q Quorvex") } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    expect(byName(results)["builder-identity"]!.evidence.join("\n")).toContain("(image metadata)");
  });

  test("a builder name inside a packed file fails builder-identity", () => {
    const app = makeBundle({ name: "GzName", extraFiles: { "notes.gz": gzipSync("made by fakebuilder\n") } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    expect(byName(results)["builder-identity"]!.evidence.join("\n")).toContain("notes.gz");
  });

  test("a clean packed file passes builder-identity", () => {
    const app = makeBundle({ name: "GzClean", extraFiles: { "notes.gz": gzipSync("nothing to see\n") } });
    expect(failedChecks(auditBundle(app, options(manifestOf(app))))).toEqual([]);
  });

  test("a packed file that can't be opened fails builder-identity", () => {
    const damaged = new Uint8Array([0x50, 0x4b, 3, 4, 20, 0, 0, 0, 8, 0, 1, 2, 3, 4, 5, 6]);
    const app = makeBundle({ name: "BadZip", extraFiles: { "data.zip": damaged } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    expect(byName(results)["builder-identity"]!.evidence.join("\n")).toContain("data.zip: could not be opened");
  });

  test("an LZMA-packed movie in a program is reported, not skipped", () => {
    const movie = [0x5a, 0x57, 0x53, 13, 0, 1, 0, 0, 40, 0, 0, 0, 0x5d, 0, 0, 0x20, 0, 0, 1, 2, 3, 4, 5, 6];
    const app = makeBundle({
      name: "LzmaMovie",
      cSource: `#include <stdio.h>
__attribute__((used)) static const unsigned char movie[] = {${movie.join(",")}};
int main(void) { printf("%d", movie[3]); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    expect(byName(results)["builder-identity"]!.evidence.join("\n")).toContain("LZMA-packed Flash movie");
    expect(lzmaSwfOffsets(new Uint8Array(movie))).toEqual([0]);
    expect(lzmaSwfOffsets(new TextEncoder().encode("the ZWS form is a Flash movie packed with LZMA"))).toEqual([]);
  });

  test("a builder name in an extended attribute fails builder-identity", () => {
    const app = makeBundle({ name: "Xattr" });
    sh(["xattr", "-w", "com.example.note", "made by fakebuilder", join(app, "Contents", "Resources", "readme.txt")]);
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
    expect(byName(results)["builder-identity"]!.evidence.join("\n")).toContain("extended attributes");
  });

  test("a file not on the manifest fails manifest", () => {
    const app = makeBundle({ name: "Extra" });
    const manifest = manifestOf(app);
    writeFileSync(join(app, "Contents", "Resources", "surprise.sh"), "#!/bin/sh\necho hi\n");
    const results = auditBundle(app, options(manifest));
    expect(failedChecks(results)).toContain("manifest");
    expect(byName(results)["manifest"]!.evidence).toContain("unexpected file: Contents/Resources/surprise.sh");
  });

  test("a changed resource fails manifest", () => {
    const app = makeBundle({ name: "Changed" });
    const manifest = manifestOf(app);
    writeFileSync(join(app, "Contents", "Resources", "readme.txt"), "tampered\n");
    const results = auditBundle(app, options(manifest));
    expect(failedChecks(results)).toContain("manifest");
    expect(byName(results)["manifest"]!.evidence.join("\n")).toContain("changed: Contents/Resources/readme.txt");
  });

  test("a missing manifest fails manifest", () => {
    const app = makeBundle({ name: "NoManifest" });
    expect(failedChecks(auditBundle(app, options(null)))).toEqual(["manifest"]);
  });

  test("an unlisted host in a URL fails network-literals", () => {
    const app = makeBundle({
      name: "Host",
      cSource: `#include <stdio.h>
int main(void) { puts("https://collector.example.net/upload"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["network-literals"]);
    expect(byName(results)["network-literals"]!.evidence.join("\n")).toContain("collector.example.net not on the allowlist");
  });

  // Made-up values in Discord's shapes. Put together here, so no whole one stands in this file.
  const FAKE_ID = "1".repeat(18);
  const FAKE_HOOK = `https://discord.com/api/webhooks/${FAKE_ID}/${"FAKEfake".repeat(8)}`;
  const FAKE_BOT = ["M" + "FAKE".repeat(6), "FAKEid", "FAKEfake-".repeat(4)].join(".");

  test("a webhook address, bot token or server ID fails discord-secrets and is not repeated", () => {
    for (const secret of [FAKE_HOOK, FAKE_BOT, `https://discord.com/channels/${FAKE_ID}/${FAKE_ID}`]) {
      const app = makeBundle({
        name: "Leak",
        cSource: `#include <stdio.h>\nint main(void) { puts("${secret}"); return 0; }\n`,
      });
      const results = auditBundle(app, options(manifestOf(app)));
      expect(failedChecks(results)).toEqual(["discord-secrets"]);
      const said = byName(results)["discord-secrets"]!.evidence.join("\n");
      expect(said).toContain("Discord");
      expect(formatResults(results)).not.toContain(secret);
    }
  });

  test("the two Discord invites pass, as links the app only opens on a click", () => {
    const invites = ["https://discord.gg/N6TGezgRjZ", "https://discord.gg/g3WsvmfFfF"];
    const app = makeBundle({
      name: "Invites",
      cSource: `#include <stdio.h>\nint main(void) { ${invites.map((url) => `puts("${url}");`).join(" ")} return 0; }\n`,
    });
    const results = auditBundle(app, { ...options(manifestOf(app)), hostAllowlist: HOST_ALLOWLIST });
    expect(failedChecks(results)).toEqual([]);
    const why = HOST_ALLOWLIST["discord.gg"]!;
    expect(why).toContain("opens in your browser only when you click it");
    expect(why).toContain("never contacts it");
    // The words cover that one name. A name beside it is still refused.
    expect(HOST_ALLOWLIST["www.discord.gg"]).toBeUndefined();
  });

  test("discord secrets are told by their shape", () => {
    expect(discordSecrets(FAKE_HOOK.replace("discord.com", "ptb.discord.com"))).toHaveLength(1);
    expect(discordSecrets(`x ${FAKE_BOT} y`)).toHaveLength(1);
    for (const plain of [
      "https://discord.com/api/webhooks/",
      "https://discord.gg/madeup1",
      "https://discord.com/invite/madeup1",
      "discord.comdiscordapp.com/api/webhooks/",
      FAKE_ID,
      "Mozilla.Framework.SomeLongDotNetNamespaceNameHere",
    ]) expect(discordSecrets(plain)).toEqual([]);
  });

  test("an unlisted IP literal fails network-literals", () => {
    const app = makeBundle({
      name: "Ip",
      cSource: `#include <stdio.h>
int main(void) { puts("connect 203.0.113.9"); return 0; }
`,
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["network-literals"]);
    expect(byName(results)["network-literals"]!.evidence.join("\n")).toContain("203.0.113.9");
  });

  test("a host hidden in a compressed SWF inside the binary fails network-literals", () => {
    const app = makeBundle({ name: "Swf", cSource: swfProgram("https://hidden.example.net/x") });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["network-literals"]);
    expect(byName(results)["network-literals"]!.summary).toContain("1 embedded SWF");
    expect(byName(results)["network-literals"]!.evidence.join("\n")).toContain("hidden.example.net");
  });

  test("a host hidden in packed data inside the binary fails network-literals", () => {
    const app = makeBundle({ name: "Gzip", cSource: bytesProgram(gzipSync("see https://hidden.example.net/x")) });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["network-literals"]);
    expect(byName(results)["network-literals"]!.evidence.join("\n")).toContain("hidden.example.net");
    expect(byName(results)["network-literals"]!.summary).toContain("1 packed blocks opened");
  });

  test("packed data counts as opened only when its checksum matches", () => {
    // Stored, not squeezed, so the text can be read in the member's own bytes.
    const good = gzipSync("see hidden.example.net", { level: 0 });
    const lead = Buffer.from("lead");
    const [member, ...others] = embeddedGzips(Buffer.concat([lead, good, Buffer.from("tail"), good]));
    expect([member!.start, member!.end]).toEqual([lead.length, lead.length + good.length]);
    expect(Buffer.from(member!.data).toString()).toBe("see hidden.example.net");
    expect(others).toHaveLength(1);
    for (const at of [good.length - 1, good.length - 8, 20]) {
      const bad = Buffer.from(good);
      bad[at]! ^= 1;
      expect(embeddedGzips(bad)).toEqual([]);
    }
    expect(embeddedGzips(good.subarray(0, -1))).toEqual([]);
    const broken = Buffer.from(good);
    broken[broken.length - 1]! ^= 1;
    const app = makeBundle({ name: "GzipBroken", cSource: bytesProgram(broken) });
    expect(failedChecks(auditBundle(app, options(manifestOf(app))))).toEqual(["network-literals"]);
  });

  test("a usage description key fails info-plist", () => {
    const app = makeBundle({
      name: "Usage",
      plistExtra: "<key>NSCameraUsageDescription</key><string>to see you</string>",
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["info-plist"]);
    expect(byName(results)["info-plist"]!.evidence.join("\n")).toContain("NSCameraUsageDescription");
  });

  test("a URL scheme fails info-plist", () => {
    const app = makeBundle({
      name: "Scheme",
      plistExtra:
        "<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLSchemes</key><array><string>fakeapp</string></array></dict></array>",
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["info-plist"]);
    expect(byName(results)["info-plist"]!.evidence.join("\n")).toContain('URL scheme "fakeapp"');
  });

  test("a background-only (login agent style) key fails info-plist", () => {
    const app = makeBundle({ name: "Agent", plistExtra: "<key>LSUIElement</key><true/>" });
    expect(failedChecks(auditBundle(app, options(manifestOf(app))))).toEqual(["info-plist"]);
  });

  test("an unreviewed launch environment variable fails info-plist", () => {
    const app = makeBundle({
      name: "Env",
      plistExtra: "<key>LSEnvironment</key><dict><key>DYLD_INSERT_LIBRARIES</key><string>/tmp/x.dylib</string></dict>",
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["info-plist"]);
    expect(byName(results)["info-plist"]!.evidence.join("\n")).toContain("DYLD_INSERT_LIBRARIES");
  });

  test("an unknown Info.plist key fails info-plist", () => {
    const app = makeBundle({ name: "Unknown", plistExtra: "<key>NSServices</key><array/>" });
    expect(failedChecks(auditBundle(app, options(manifestOf(app))))).toEqual(["info-plist"]);
  });

  test("a denied entitlement fails entitlements", () => {
    const app = makeBundle({
      name: "Ents",
      entitlements: "<key>com.apple.security.get-task-allow</key><true/><key>com.apple.security.device.camera</key><true/>",
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["entitlements"]);
    const evidence = byName(results)["entitlements"]!.evidence.join("\n");
    expect(evidence).toContain("get-task-allow is denied");
    expect(evidence).toContain("device.camera is denied");
  });

  test("the signature check prints each binary's sha256 and needs the hardened runtime", () => {
    const app = makeBundle({ name: "Sig" });
    const sig = byName(auditBundle(app, options(manifestOf(app))))["signature"]!;
    expect(sig.status).toBe("PASS");
    expect(sig.evidence.join("\n")).toMatch(/Contents\/MacOS\/beastquest: sha256 [0-9a-f]{64}; signature: ad hoc; team: not set; flags: adhoc,runtime/);
    expect(sig.evidence.join("\n")).toMatch(/Contents\/MacOS\/beastquest-cli: .*flags: adhoc,runtime/);
  });

  test("an app binary without the hardened runtime fails signature", () => {
    const app = makeBundle({ name: "NoRuntimeApp", unhardened: "app" });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["signature"]);
    expect(byName(results)["signature"]!.evidence.join("\n")).toContain(
      "Contents/MacOS/beastquest: signed without the hardened runtime",
    );
  });

  test("a CLI without the hardened runtime fails signature", () => {
    const app = makeBundle({ name: "NoRuntimeCli", unhardened: "cli" });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["signature"]);
    expect(byName(results)["signature"]!.evidence.join("\n")).toContain(
      "Contents/MacOS/beastquest-cli: signed without the hardened runtime",
    );
  });

  test("entitlements that loosen the hardened runtime fail entitlements", () => {
    const app = makeBundle({
      name: "LooseRuntime",
      entitlements: [
        "com.apple.security.cs.allow-jit",
        "com.apple.security.cs.allow-unsigned-executable-memory",
        "com.apple.security.cs.allow-dyld-environment-variables",
        "com.apple.security.cs.disable-library-validation",
      ]
        .map((k) => `<key>${k}</key><true/>`)
        .join(""),
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["entitlements"]);
    const evidence = byName(results)["entitlements"]!.evidence.join("\n");
    for (const k of ["allow-jit", "allow-unsigned-executable-memory", "allow-dyld-environment-variables", "disable-library-validation"]) {
      expect(evidence).toContain(`${k} is denied`);
    }
  });
});

describe("host names in a code signature", () => {
  const HOST = "q7.me";
  const binaryOf = (app: string): string => join(app, "Contents", "MacOS", "beastquest");
  const literals = (app: string): CheckResult => byName(auditBundle(app, options(manifestOf(app))))["network-literals"]!;

  /** Writes `text` between two zero bytes in the middle of one hash slot of each slice. */
  function writeInHashes(app: string, text: string): void {
    const bytes = readFileSync(binaryOf(app));
    const ranges = signatureHashRanges(bytes);
    expect(ranges.length).toBeGreaterThan(0);
    for (const range of ranges) bytes.write(`\0${text}\0`, range.end - 32, "latin1");
    writeFileSync(binaryOf(app), bytes);
  }

  function edit(app: string, change: (bytes: Buffer) => void): void {
    const bytes = readFileSync(binaryOf(app));
    change(bytes);
    writeFileSync(binaryOf(app), bytes);
  }

  function expectReported(result: CheckResult, host: string): void {
    expect(result.status).toBe("FAIL");
    expect(result.evidence.join("\n")).toContain(`${host} not on the allowlist`);
  }

  test("the slots found hold the SHA-256 of each page", () => {
    const bytes = readFileSync(binaryOf(makeBundle({ name: "SigPages" })));
    const [range, ...others] = signatureHashRanges(bytes);
    expect(others).toEqual([]);
    const directory = bytes.indexOf(Buffer.from([0xfa, 0xde, 0x0c, 0x02]));
    const codeSize = bytes.readUInt32BE(directory + 32);
    const page = 2 ** bytes[directory + 39]!;
    const hashes: Buffer[] = [];
    for (let at = 0; at < codeSize; at += page) {
      hashes.push(createHash("sha256").update(bytes.subarray(at, Math.min(at + page, codeSize))).digest());
    }
    expect(bytes.subarray(range!.end - hashes.length * 32, range!.end).equals(Buffer.concat(hashes))).toBe(true);
    // The special slots (Info.plist, requirements and so on) come first.
    expect(range!.end - range!.start).toBe((hashes.length + bytes.readUInt32BE(directory + 24)) * 32);
  });

  test("a host only in the hash slots is listed but not reported", () => {
    const app = makeBundle({ name: "SigOnly" });
    writeInHashes(app, HOST);
    const result = literals(app);
    expect(result.status).toBe("PASS");
    expect(result.evidence.join("\n")).toContain(`${HOST}: only in the code signature's hashes`);
  });

  test("an IP address in the hash slots is still reported", () => {
    const app = makeBundle({ name: "SigIp" });
    writeInHashes(app, "203.0.113.9");
    expectReported(literals(app), "203.0.113.9");
  });

  test("the same host also in a data section is reported", () => {
    const app = makeBundle({ name: "SigData", cSource: `char where[] = "${HOST}";\nint main(void) { return where[0] == 0; }\n` });
    writeInHashes(app, HOST);
    expectReported(literals(app), HOST);
  });

  test("a real short host in __cstring is reported", () => {
    const app = makeBundle({ name: "SigShort", cSource: `#include <stdio.h>\nint main(void) { puts("z.me"); return 0; }\n` });
    expectReported(literals(app), "z.me");
  });

  test("a host in the entitlements part is reported", () => {
    const app = makeBundle({ name: "SigEnts", entitlements: `<key>${HOST}</key><true/>` });
    expect(signatureHashRanges(readFileSync(binaryOf(app)))).toHaveLength(1);
    expectReported(literals(app), HOST);
  });

  test("a host in the signature's identifier is reported", () => {
    const app = makeBundle({ name: "SigIdent" });
    sh(["codesign", "--force", "--sign", "-", "--options", "runtime", "--identifier", HOST, app]);
    expect(signatureHashRanges(readFileSync(binaryOf(app)))).toHaveLength(1);
    expectReported(literals(app), HOST);
  });

  test("text that runs out of the hash slots is reported", () => {
    const app = makeBundle({ name: "SigEdge" });
    edit(app, (bytes) => {
      const { end } = signatureHashRanges(bytes)[0]!;
      // The last letter lands on the header of the next part, whose size stays as it was.
      bytes.write(`\0${HOST}\0`, end - HOST.length, "latin1");
    });
    expect(signatureHashRanges(readFileSync(binaryOf(app)))).toHaveLength(1);
    expectReported(literals(app), HOST);
  });

  test("both slices of a universal file are read", () => {
    const universal = { linkFlags: ["-arch", "arm64", "-arch", "x86_64"] };
    const app = makeBundle({ name: "SigFat", ...universal });
    expect(signatureHashRanges(readFileSync(binaryOf(app)))).toHaveLength(2);
    writeInHashes(app, HOST);
    expect(literals(app).status).toBe("PASS");

    const both = makeBundle({ name: "SigFatData", ...universal, cSource: `#ifdef __x86_64__
char where[] = "${HOST}";
#else
char where[] = "none";
#endif
int main(void) { return where[0] == 0; }
` });
    writeInHashes(both, HOST);
    expectReported(literals(both), HOST);
  });

  test("a damaged header means the whole file is read", () => {
    const app = makeBundle({ name: "SigDamaged" });
    writeInHashes(app, HOST);
    const good = readFileSync(binaryOf(app));
    const signature = good.indexOf(Buffer.from([0xfa, 0xde, 0x0c, 0xc0]));
    const directory = good.indexOf(Buffer.from([0xfa, 0xde, 0x0c, 0x02]));
    const damage: Record<string, [number, number]> = {
      "load commands size": [20, 0xffffffff],
      "signature magic": [signature, 0],
      "signature length": [signature + 4, 0x7fffffff],
      "number of parts": [signature + 8, 0x7fffffff],
      "place of the first part": [signature + 16, 0x7fffffff],
      "place of the hashes": [directory + 16, 0x7fffffff],
      "place of the name": [directory + 20, 0x7fffffff],
      "number of special hashes": [directory + 24, 1000],
      "number of page hashes": [directory + 28, 1],
      "signed size": [directory + 32, 1],
      "hash size and type": [directory + 36, 0],
      "gaps in the page list": [directory + 44, 1],
    };
    for (const [what, [at, value]] of Object.entries(damage)) {
      const bytes = Buffer.from(good);
      bytes.writeUInt32BE(value, at);
      expect([what, signatureHashRanges(bytes)]).toEqual([what, []]);
    }
    for (const length of [0, 3, 40, signature + 6, directory + 30, good.length - 1]) {
      expect([length, signatureHashRanges(good.subarray(0, length))]).toEqual([length, []]);
    }
    edit(app, (bytes) => void bytes.writeUInt32BE(1, directory + 28));
    expectReported(literals(app), HOST);
  });
});

describe("audit-release on a bundle with the C# helper", () => {
  test("a bundle with the helper passes every check", () => {
    const app = makeBundle({ name: "Helper", helper: {} });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual([]);
    const programs = byName(results)["programs"]!.evidence.join("\n");
    expect(programs).toContain("Contents/Resources/skua-runner/skua-runner: the C# helper");
    expect(programs).toContain("1 libraries, 3 .NET assemblies and settings files");
    expect(manifestOf(app)).toMatch(/^code:[0-9a-f]{64}  Contents\/Resources\/skua-runner\/libfake\.dylib$/m);
  });

  test("the helper re-signed with the same code still matches the manifest", () => {
    const app = makeBundle({ name: "Resign", helper: {} });
    const manifest = manifestOf(app);
    const lib = join(app, "Contents", "Resources", "skua-runner", "libfake.dylib");
    sh(["codesign", "--force", "--sign", "-", "--options", "runtime", "--identifier", "another.id", lib]);
    sh(["codesign", "--force", "--sign", "-", "--options", "runtime", app]);
    expect(failedChecks(auditBundle(app, options(manifest)))).toEqual([]);
  });

  test("changed helper code fails manifest", () => {
    const before = makeBundle({ name: "CodeA", helper: {} });
    const after = makeBundle({ name: "CodeB", helper: { libSource: "int other(void) { return 1; }\n" } });
    const results = auditBundle(after, options(manifestOf(before)));
    expect(failedChecks(results)).toEqual(["manifest"]);
    expect(byName(results)["manifest"]!.evidence.join("\n")).toContain("libfake.dylib");
  });

  test("a helper with another entitlement, or without one it needs, fails entitlements", () => {
    const extra = makeBundle({ name: "HelperExtra", helper: { entitlements: [...HELPER_KEYS, "com.apple.security.get-task-allow"] } });
    const r1 = auditBundle(extra, options(manifestOf(extra)));
    expect(failedChecks(r1)).toEqual(["entitlements"]);
    expect(byName(r1)["entitlements"]!.evidence.join("\n")).toContain("get-task-allow is not one the helper may hold");
    const short = makeBundle({ name: "HelperShort", helper: { entitlements: ["com.apple.security.cs.allow-jit"] } });
    const r2 = auditBundle(short, options(manifestOf(short)));
    expect(failedChecks(r2)).toEqual(["entitlements"]);
    expect(byName(r2)["entitlements"]!.evidence.join("\n")).toContain("lacks com.apple.security.cs.disable-library-validation");
  });

  test("the helper's entitlements on the app fail entitlements", () => {
    const app = makeBundle({ name: "AppJit", helper: {}, entitlements: "<key>com.apple.security.cs.disable-library-validation</key><true/>" });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["entitlements"]);
    expect(byName(results)["entitlements"]!.evidence.join("\n")).toContain("Contents/MacOS/beastquest: entitlement com.apple.security.cs.disable-library-validation is denied");
  });

  test("the unlicensed Skua contracts fail programs, in the helper or anywhere", () => {
    const app = makeBundle({ name: "Contracts", helper: { files: { "Skua.Contracts.dll": "MZ" } } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["programs"]);
    expect(byName(results)["programs"]!.evidence.join("\n")).toContain("Skua.Contracts.dll: an upstream Skua file, which has no licence to pass on");
  });

  test("a .NET assembly outside the helper folder fails programs", () => {
    const app = makeBundle({ name: "StrayDll", helper: {}, extraFiles: { "stray.dll": "MZ" } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["programs"]);
    expect(byName(results)["programs"]!.evidence.join("\n")).toContain("Contents/Resources/stray.dll: a script helper or sandbox profile file outside");
  });

  test("a script, a profile or a sub-folder in the helper folder fails programs", () => {
    const app = makeBundle({
      name: "HelperJunk",
      helper: { files: { "run.cs": "class X {}", "helper.sb": "(version 1)", "extra/Other.dll": "MZ" } },
    });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["programs"]);
    const evidence = byName(results)["programs"]!.evidence.join("\n");
    expect(evidence).toContain("skua-runner/run.cs: not a file the helper folder may hold");
    expect(evidence).toContain("skua-runner/helper.sb: not a file the helper folder may hold");
    expect(evidence).toContain("skua-runner/extra/Other.dll: a folder inside the helper folder");
  });

  test("a helper library search path fails linked-libraries", () => {
    const app = makeBundle({ name: "HelperRpath", helper: { rpath: "/opt/homebrew/lib" } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["linked-libraries"]);
    expect(byName(results)["linked-libraries"]!.evidence.join("\n")).toContain("skua-runner/skua-runner: has 1 library search path(s) (LC_RPATH)");
  });

  test("a forbidden API named in UTF-16 inside a helper assembly fails forbidden-apis", () => {
    const app = makeBundle({ name: "HelperApi", helper: { files: { "Evil.dll": Buffer.from("MZ\0\0CGWindowListCreateImage\0", "utf16le") } } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["forbidden-apis"]);
    expect(byName(results)["forbidden-apis"]!.evidence.join("\n")).toContain("skua-runner/Evil.dll: string names CGWindowListCreateImage");
  });

  test("a host in UTF-16 inside a helper assembly fails network-literals", () => {
    const app = makeBundle({ name: "HelperHost", helper: { files: { "Phone.dll": Buffer.from("x https://collect.example.com/up x", "utf16le") } } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["network-literals"]);
    expect(byName(results)["network-literals"]!.evidence.join("\n")).toContain("collect.example.com");
  });

  test("a builder name in a helper assembly fails builder-identity", () => {
    const app = makeBundle({ name: "HelperWho", helper: { files: { "Who.dll": `MZ ${FAKE_IDENTIFIERS[0]!.value} MZ` } } });
    const results = auditBundle(app, options(manifestOf(app)));
    expect(failedChecks(results)).toEqual(["builder-identity"]);
  });
});

describe("UTF-16 strings", () => {
  test("ASCII stored as UTF-16LE is found at either byte alignment", () => {
    const text = Buffer.from("hello.dll", "utf16le");
    expect(utf16Strings(text)).toContain("hello.dll");
    expect(utf16Strings(Buffer.concat([Buffer.from([0x41]), text]))).toContain("hello.dll");
    expect(utf16Strings(Buffer.from("abc", "utf16le"))).toEqual([]);
  });
});

describe("identity scanning", () => {
  test("values under 4 characters are only looked for as path parts", () => {
    expect(needlesFor([{ source: "short value", value: "zq" }])).toEqual([{ needle: "/zq/", what: 'short value "zq"' }]);
    expect(scanForIdentity("t", "lazquick", FAKE_IDENTIFIERS)).toEqual([]);
    expect(scanForIdentity("t", "/opt/zq/bin", FAKE_IDENTIFIERS).length).toBe(1);
  });

  test("ordinary text and system paths do not match", () => {
    expect(scanForIdentity("t", "/usr/lib/libSystem.B.dylib /System/Library ~/.cargo", FAKE_IDENTIFIERS)).toEqual([]);
  });
});

describe("network literal parsing", () => {
  test("only the exact glued names a real build holds are allowed", () => {
    for (const run of ["www.aq.comaqwwiki.wikidot.com", "ipv6.icanhazip.comstruct", "aqwwiki.wikidot.combeastquestcheck"]) expect(hostAllowed(run, HOST_ALLOWLIST)).toBe(true);
    for (const other of ["www.aq.comevil.net", "www.aq.community", "www.aq.comgame.aq.com", "ipv6.icanhazip.computer", "game.aq.com.evil.net", "evil.comstruct"]) {
      expect(hostAllowed(other, HOST_ALLOWLIST)).toBe(false);
    }
  });

  test("a scheme glued to the previous host is not part of it", () => {
    const hosts = extractNetworkLiterals(["https://api.ipify.orghttps://game.aq.com/x"]).hosts;
    expect([...hosts.keys()].sort()).toEqual(["api.ipify.org", "game.aq.com"]);
  });

  test("ports, credentials and placeholders are handled", () => {
    const hosts = extractNetworkLiterals(["socks5h://user:pw@proxy.example.net:1080", "https://{}/path", "http://%s/"]).hosts;
    expect([...hosts.keys()]).toEqual(["proxy.example.net"]);
  });

  test("octets over 255 are not IP addresses", () => {
    expect(extractNetworkLiterals(["version 1.2.300.4"]).hosts.size).toBe(0);
  });

  test("movies must fit both their declared and shared lengths", () => {
    const header = Buffer.from("CWS\n0000");
    const body = Buffer.alloc(24);
    const movie = () => Buffer.concat([header, deflateSync(body)]);
    for (const declared of [20, 40]) {
      header.writeUInt32LE(declared, 4);
      expect(() => embeddedSwfs(movie())).toThrow();
    }
    header.writeUInt32LE(body.length + 8, 4);
    expect(embeddedSwfs(movie())).toHaveLength(1);
    expect(() => embeddedSwfs(Buffer.concat([movie(), movie()]), new ExpansionBudget(40))).toThrow();
  });

  test("IPv6 hosts are canonical in URLs and standalone text", () => {
    const { hosts } = extractNetworkLiterals(["https://[2001:0DB8::1]:443/x", "2001:db8:0:0:0:0:0:1", "tcp ::1", "std::fmt"]);
    expect([...hosts.keys()]).toEqual(["2001:db8::1", "::1"]);
    expect(hostAllowed("2001:db8::1", { "[2001:0db8::1]": "reviewed" })).toBe(true);
    expect(hostAllowed("2001:db8::2", { "2001:db8::1": "reviewed" })).toBe(false);
  });

  test("short IPv6 look-alikes in plain text are not addresses", () => {
    const noise = ["::", " :: ", "::d", "b::", "23::32", "e::f", "%::1", "::1%", "a::1", "::12", "x ::d y"];
    expect([...extractNetworkLiterals(noise).hosts.keys()]).toEqual([]);
  });

  test("IPv6 addresses are found in URLs, brackets, plain text and UTF-16", () => {
    const found = (strings: string[]) => [...extractNetworkLiterals(strings).hosts.keys()];
    expect(found(["https://[e::f]/x"])).toEqual(["e::f"]);
    expect(found(["tcp://b::d"])).toEqual(["b::d"]);
    expect(found(["bind [::]:80"])).toEqual(["::"]);
    expect(found(["peer [fe80::d]"])).toEqual(["fe80::d"]);
    expect(found(["dns 2606:4700::1111 up"])).toEqual(["2606:4700::1111"]);
    expect(found(["x 2001:db8::1"])).toEqual(["2001:db8::1"]);
    expect(found(["x 1:2:3:4:5:6:7:8"])).toEqual(["1:2:3:4:5:6:7:8"]);
    expect(found(["x ::ffff:1.2.3.4"])).toContain("::ffff:102:304");
    for (const loopback of ["::1", "connect to ::1", "::1/128", "(::1)", "host=::1"]) expect(found([loopback])).toEqual(["::1"]);
    const wide = (text: string) => found(utf16Strings(Buffer.from(text, "utf16le"), 3));
    expect(wide("2606:4700::1111")).toEqual(["2606:4700::1111"]);
    expect(wide("::1")).toEqual(["::1"]);
    expect(found(printableStrings(Buffer.from("\x01\0::1\0\x02"), 4, true))).toEqual(["::1"]);
    expect(found(printableStrings(Buffer.from("\x01::1\x02"), 4, true))).toEqual([]);
  });

  test("random bytes hold no IPv6 address", () => {
    const words = new Uint32Array(2 * 1024 * 1024);
    let x = 0x2545f491;
    for (let i = 0; i < words.length; i++) {
      x ^= x << 13;
      x ^= x >>> 17;
      x ^= x << 5;
      words[i] = x;
    }
    const bytes = new Uint8Array(words.buffer);
    const strings = [...printableStrings(bytes, 4, true), ...utf16Strings(bytes, 3)];
    expect(strings.length).toBeGreaterThan(10_000);
    expect([...extractNetworkLiterals(strings).hosts.keys()].filter((host) => host.includes(":"))).toEqual([]);
  });

  test("::1 is accepted in the C# helper only", () => {
    expect(hostAllowed("::1", HELPER_HOST_ALLOWLIST)).toBe(true);
    expect(hostAllowed("::1", HOST_ALLOWLIST)).toBe(false);
  });

  test("random CWS bytes are skipped", () => {
    expect(embeddedSwfs(new TextEncoder().encode("xxCWS\x0a\x20\x00\x00\x00\x78notzlib"))).toEqual([]);
  });
});

describe("Linux constant pieces", () => {
  const hosts = (text: string, start: number) => [...extractNetworkLiterals(cutConstantPieces(text, start).rest).hosts.keys()];

  test("a piece between two other constants is no address", () => {
    expect(hosts("https://discord.StopFailedGotoLik", 32)).toEqual([]);
    expect(hosts("https://discord.libcoreclr.dylibStopFailedGotoLikPriority", 32)).toEqual([]);
    expect(hosts("https://discord.libcoreclr.dylibolder .gbot bots", 32)).toEqual([]);
    expect(hosts("https://discord.libcoreclr.dylibolder .gbot bots", 33)).not.toEqual([]);
    expect(hosts("supported yet:  cord.com/invite/Verus DoomKnight", 32)).toEqual([]);
    expect(hosts("xxbeastquest-aio-gcord.com/invite/", 46)).toEqual([]);
  });

  test("real addresses are still read", () => {
    expect(hosts("https://discord.gg/abc", 32)).toEqual(["discord.gg"]);
    expect(hosts("https://discord.example.net/x", 32)).toEqual(["discord.example.net"]);
    expect(hosts("https://notcord.com/invite/abc", 21)).toEqual(["notcord.com"]);
    expect(hosts("https://discord.StopFailedGotoLik.evil.net/", 32)).toEqual(["discord.stopfailedgotolik.evil.net"]);
    expect(hosts("https://discord.averyveryverylongname.com/", 32)).toEqual(["discord.averyveryverylongname.com"]);
    expect(hosts("cord.com/invite/collector.example.net", 32)).toEqual(["collector.example.net"]);
  });

  test("off the 16-byte boundary nothing is cut", () => {
    expect(cutConstantPieces("https://discord.StopFailedGotoLik", 33).pieces).toEqual([]);
  });
});

describe("Linux packages", () => {
  const work = mkdtempSync(join(tmpdir(), "bq-linux-audit-"));
  afterAll(() => rmSync(work, { recursive: true, force: true }));
  const root = join(import.meta.dir, "..");
  let n = 0;

  /** The smallest Linux program the reader accepts: a header and nothing else. */
  const PROGRAM = Buffer.alloc(64);
  PROGRAM.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
  PROGRAM.writeUInt16LE(3, 16);
  PROGRAM.writeUInt16LE(62, 18);

  /** A .deb put together by hand, so each test can spoil one part. */
  function deb(o: { files?: Record<string, string>; control?: Record<string, string>; owner?: string; mode?: number; extraMember?: boolean } = {}): string {
    const dir = join(work, String(n++));
    const files: Record<string, string> = { "usr/bin/beastquest": PROGRAM.toString("latin1"), "usr/share/doc/beastquest/README": "hello\n", ...o.files };
    const sums = Object.entries(files).map(([p, t]) => `${createHash("md5").update(t).digest("hex")}  ${p}\n`).join("");
    const control = { control: "Package: beastquest\nVersion: 1.0.0\n", md5sums: sums, ...o.control };
    const pack = (name: string, entries: Record<string, string>, mode: number) => {
      const folder = join(dir, name);
      for (const [p, t] of Object.entries(entries)) {
        mkdirSync(dirname(join(folder, p)), { recursive: true });
        writeFileSync(join(folder, p), t);
        chmodSync(join(folder, p), mode);
      }
      const out = join(dir, `${name}.tar.xz`);
      const owner = o.owner ?? "0";
      const mac = process.platform === "darwin";
      const who = mac ? ["--uid", owner, "--gid", owner, "--uname", owner === "0" ? "root" : "someone", "--gname", owner === "0" ? "root" : "someone", "--no-xattrs", "--no-mac-metadata"] : [`--owner=${owner === "0" ? "root" : "someone"}:${owner}`, `--group=${owner === "0" ? "root" : "someone"}:${owner}`];
      const r = Bun.spawnSync([mac ? "/usr/bin/bsdtar" : "tar", ...who, "-cJf", out, "-C", folder, "."]);
      if (r.exitCode !== 0) throw new Error(r.stderr.toString());
      return readFileSync(out);
    };
    const members: Array<[string, Uint8Array]> = [["debian-binary", Buffer.from("2.0\n")], ["control.tar.xz", pack("control", control, 0o644)], ["data.tar.xz", pack("data", files, o.mode ?? 0o644)]];
    if (o.extraMember) members.push(["_extra", Buffer.from("x\n")]);
    const parts: Uint8Array[] = [Buffer.from("!<arch>\n")];
    for (const [name, data] of members) {
      parts.push(Buffer.from(`${name.padEnd(16)}${"0".padEnd(12)}${"0".padEnd(6)}${"0".padEnd(6)}${"100644".padEnd(8)}${String(data.length).padEnd(10)}\`\n`), data);
      if (data.length % 2) parts.push(Buffer.from("\n"));
    }
    const path = join(dir, "beastquest_1.0.0_amd64.deb");
    writeFileSync(path, Buffer.concat(parts));
    return path;
  }
  /** Everything the audit said about one package, as text. */
  function said(path: string): string {
    try {
      return JSON.stringify(auditLinuxPackages([path], { manifestText: "", hostAllowlist: {}, identifiers: [{ source: "$USER", value: "fakebuilder" }], guidePath: join(work, "missing.json") }));
    } catch (e) {
      return String(e);
    }
  }

  test("a layout problem in a .deb is named, and a tidy one has none", () => {
    const tidy = said(deb());
    expect(tidy).toContain('"name":"deb package-layout","status":"PASS"');
    expect(said(deb({ files: { "etc/cron.d/x": "x\n" } }))).toContain("installs outside /usr: ./etc/");
    expect(said(deb({ control: { postinst: "#!/bin/sh\n" } }))).toContain("an install script would run as root");
    expect(said(deb({ owner: "501" }))).toContain("belongs to 501/501");
    expect(said(deb({ mode: 0o4755 }))).toContain("special rights");
    expect(said(deb({ extraMember: true }))).toContain("the .deb holds debian-binary, control.tar.xz, data.tar.xz, _extra");
  });
  test("a checksum that doesn't fit its file is named", () => {
    expect(said(deb({ control: { md5sums: `${"0".repeat(32)}  usr/share/doc/beastquest/README\n` } }))).toMatch(/md5sums/);
  });
  test("file names say which package it is, half-written ones too", () => {
    expect([linuxPackageKind("a.AppImage"), linuxPackageKind("a.deb.partial"), linuxPackageKind("a.rpm.partial"), linuxPackageKind("a.app")]).toEqual(["AppImage", "deb", "rpm", null]);
  });
  test("newer or private C library names are refused", () => {
    expect(glibcNeeded(["GLIBC_2.2.5", "GLIBC_2.35", "GCC_3.0"])).toEqual({ newest: "2.35", refused: [] });
    expect(glibcNeeded(["GLIBC_2.36", "GLIBC_PRIVATE", "GLIBC_2.9"])).toEqual({ newest: "2.9", refused: ["GLIBC_2.36", "GLIBC_PRIVATE"] });
  });
  test("a damaged program is refused, never skipped", () => {
    const head = Buffer.from(PROGRAM);
    head.writeBigUInt64LE(1n << 40n, 40); head.writeUInt16LE(64, 58); head.writeUInt16LE(3, 60);
    expect(isElf(head)).toBe(true);
    expect(isElf(Buffer.from("#!/bin/sh"))).toBe(false);
    expect(() => readElf(head)).toThrow();
  });
  test("writing one system's manifest keeps the other's lines", () => {
    const old = readFileSync(join(root, "scripts/release-manifest.txt"), "utf8");
    expect(mergeManifest(old, {})).toBe(old);
    const next = mergeManifest(old, { mac: "# new\nabc  Contents/x\n" });
    expect(next).toStartWith("# new\nabc  Contents/x\n");
    const linux = (t: string) => t.split("\n").filter((l) => /  linux-(appimage|deb|rpm)\//.test(l));
    expect(linux(old).length).toBeGreaterThan(0);
    expect(linux(next)).toEqual(linux(old));
  });
  test("the build script fetches the runtimes the audit knows", () => {
    const script = readFileSync(join(root, "scripts/build-linux.sh"), "utf8");
    for (const sum of Object.values(APPIMAGE_RUNTIMES)) expect(script).toContain(sum);
  });
  test("a damaged or non-rpm file is refused cleanly", () => {
    const tmp = mkdtempSync(join(tmpdir(), "bq-bad-rpm-"));
    try {
      const bad = join(tmp, "bad.rpm");
      writeFileSync(bad, "not an rpm file\n");
      expect(said(bad)).toContain("not an .rpm file");
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  });
});
