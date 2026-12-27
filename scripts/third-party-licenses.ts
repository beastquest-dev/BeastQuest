#!/usr/bin/env bun
/**
 * Writes THIRD-PARTY-LICENSES.txt for the macOS app: every Rust package compiled into the two
 * shipped binaries (beastquest and beastquest-cli, with the release feature set), its licence,
 * authors and source, and the full text of every licence file the package publishes. Files
 * embedded from outside the crate graph (fonts) are listed from EMBEDDED_ASSETS.
 *
 * Usage: bun scripts/third-party-licenses.ts --out <file> [--features a,b,c] [--check]
 *          [--runner <helper folder> --runner-carried <carried.json>]
 *   --runner  also list every file of the bundled C# helper (Contents/Resources/skua-runner),
 *             attributed through its deps.json and the libraries scripts/runner-bundle.ts
 *             carried in (--runner-carried); --check also fails on an unattributed file there.
 *   --check  exit 1 (after writing) if any package publishes no licence file or uses a licence
 *            outside KNOWN_LICENSES; the build calls it this way.
 *
 * Runs `cargo metadata` and `cargo tree` with --offline: it reads what the build already
 * downloaded and never contacts the network. The output holds no local paths, so it is the
 * same on every machine for the same Cargo.lock.
 */

import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, realpathSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve, sep } from "node:path";

const ROOT = resolve(dirname(import.meta.path), "..");

/** The feature set scripts/build-macos-app.sh builds the app with. */
const DEFAULT_APP_FEATURES = "software_video,external_video,lzma,jpegxr,fontconfig-dlopen";

/** SPDX ids reviewed as compatible with distributing the app under GPL-3.0-or-later. */
const KNOWN_LICENSES: ReadonlySet<string> = new Set([
  "MIT", "MIT-0", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause",
  "ISC", "Zlib", "0BSD", "Unlicense", "CC0-1.0", "MPL-2.0", "Unicode-3.0", "Unicode-DFS-2016",
  "BSL-1.0", "GPL-3.0-or-later", "CDLA-Permissive-2.0", "OFL-1.1", "Ubuntu-font-1.0", "bzip2-1.0.6",
  "LGPL-2.1-or-later", "NCSA",
]);

/** The copyright line in the bundled Noto Sans font's own name table. */
const NOTO_COPYRIGHT = "Copyright 2022 The Noto Project Authors (https://github.com/notofonts/latin-greek-cyrillic)";

/** Data compiled into the binaries that does not come with a crate's own licence file. */
const EMBEDDED_ASSETS: ReadonlyArray<{ name: string; license: string; source: string; note: string; text: string }> = [
  {
    name: "Noto Sans (subset), Ruffle's fallback device font",
    license: "OFL-1.1",
    source: "https://github.com/notofonts/notofonts.github.io (see ruffle/core/assets/update-font.sh)",
    note: NOTO_COPYRIGHT + ", from the font's own name table. Embedded by ruffle_core (core/assets/notosans.subset.ttf.gz). The SIL Open Font License 1.1 text is the one listed for epaint_default_fonts (fonts/OFL.txt) below.",
    text: "",
  },
];

/** The licence that goes beside ruffle/core/assets/notosans.subset.ttf.gz wherever the source is given out. */
export const NOTO_LICENSE_TEXT = `${NOTO_COPYRIGHT}

This Font Software is licensed under the SIL Open Font License, Version 1.1.
This license is copied below, and is also available with a FAQ at:
https://openfontlicense.org

${String.raw`-----------------------------------------------------------
SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007
-----------------------------------------------------------

PREAMBLE
The goals of the Open Font License (OFL) are to stimulate worldwide
development of collaborative font projects, to support the font
creation efforts of academic and linguistic communities, and to
provide a free and open framework in which fonts may be shared and
improved in partnership with others.

The OFL allows the licensed fonts to be used, studied, modified and
redistributed freely as long as they are not sold by themselves. The
fonts, including any derivative works, can be bundled, embedded,
redistributed and/or sold with any software provided that any reserved
names are not used by derivative works. The fonts and derivatives,
however, cannot be released under any other type of license. The
requirement for fonts to remain under this license does not apply to
any document created using the fonts or their derivatives.

DEFINITIONS
"Font Software" refers to the set of files released by the Copyright
Holder(s) under this license and clearly marked as such. This may
include source files, build scripts and documentation.

"Reserved Font Name" refers to any names specified as such after the
copyright statement(s).

"Original Version" refers to the collection of Font Software
components as distributed by the Copyright Holder(s).

"Modified Version" refers to any derivative made by adding to,
deleting, or substituting -- in part or in whole -- any of the
components of the Original Version, by changing formats or by porting
the Font Software to a new environment.

"Author" refers to any designer, engineer, programmer, technical
writer or other person who contributed to the Font Software.

PERMISSION & CONDITIONS
Permission is hereby granted, free of charge, to any person obtaining
a copy of the Font Software, to use, study, copy, merge, embed,
modify, redistribute, and sell modified and unmodified copies of the
Font Software, subject to the following conditions:

1) Neither the Font Software nor any of its individual components, in
Original or Modified Versions, may be sold by itself.

2) Original or Modified Versions of the Font Software may be bundled,
redistributed and/or sold with any software, provided that each copy
contains the above copyright notice and this license. These can be
included either as stand-alone text files, human-readable headers or
in the appropriate machine-readable metadata fields within text or
binary files as long as those fields can be easily viewed by the user.

3) No Modified Version of the Font Software may use the Reserved Font
Name(s) unless explicit written permission is granted by the
corresponding Copyright Holder. This restriction only applies to the
primary font name as presented to the users.

4) The name(s) of the Copyright Holder(s) or the Author(s) of the Font
Software shall not be used to promote, endorse or advertise any
Modified Version, except to acknowledge the contribution(s) of the
Copyright Holder(s) and the Author(s) or with their explicit written
permission.

5) The Font Software, modified or unmodified, in part or in whole,
must be distributed entirely under this license, and must not be
distributed under any other license. The requirement for fonts to
remain under this license does not apply to any document created using
the Font Software.

TERMINATION
This license becomes null and void if any of the above conditions are
not met.

DISCLAIMER
THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
INCLUDING ANY GENERAL, SPECIAL, INDIRECT, INCIDENTAL, OR CONSEQUENTIAL
DAMAGES, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM
OTHER DEALINGS IN THE FONT SOFTWARE.`}
`;

/** Native libraries scripts/runner-bundle.ts may carry into the C# helper's folder, reviewed. */
const CARRIED_LIBRARIES: ReadonlyArray<{ prefix: string; name: string; license: string; files: readonly string[]; note: string }> = [
  {
    prefix: "libbrotli",
    name: "Brotli",
    license: "MIT",
    files: ["LICENSE"],
    note: "Google's Brotli compression library, linked by the .NET runtime's compression library (libSystem.IO.Compression.Native).",
  },
  {
    prefix: "libzstd",
    name: "Zstandard",
    license: "BSD-3-Clause",
    files: ["LICENSE"],
    note: "Meta's Zstandard compression library, linked by the .NET runtime's compression library. Zstandard is offered under BSD or GPL-2.0; it is distributed here under its BSD licence.",
  },
];

/** The helper's own projects: part of BeastQuest, under its licence. */
const OWN_RUNNER_PROJECTS: ReadonlySet<string> = new Set(["skua-runner", "BeastQuest.ScriptApi"]);

interface RunnerComponent {
  readonly name: string;
  readonly version: string;
  readonly license: string;
  readonly source: string;
  readonly files: string[];
  /** hash -> where the text came from */
  readonly texts: Map<string, string>;
}

interface CarriedLibrary {
  readonly name: string;
  readonly from: string;
}

/** The .NET install's LICENSE.txt and ThirdPartyNotices.txt: beside the real `dotnet` program
 * or one to four folders up, directly or in share/doc/dotnet (Homebrew). */
function dotnetNoticeFiles(): string[] {
  const which = Bun.spawnSync(["/usr/bin/which", "dotnet"], { stdout: "pipe" }).stdout.toString().trim();
  if (which === "") return [];
  let dir = dirname(realpathSync(which));
  for (let up = 0; up < 5; up++) {
    for (const base of [dir, join(dir, "share", "doc", "dotnet")]) {
      const files = ["LICENSE.txt", "ThirdPartyNotices.txt"].map((n) => join(base, n));
      if (files.every((f) => existsSync(f))) return files;
    }
    dir = dirname(dir);
  }
  return [];
}

/** A licence or notice file as text (Rich Text is converted with macOS's textutil). */
function noticeText(file: string): string {
  if (file.toLowerCase().endsWith(".rtf")) {
    const p = Bun.spawnSync(["textutil", "-convert", "txt", "-stdout", file], { stdout: "pipe", stderr: "pipe" });
    if (p.exitCode !== 0) throw new Error(`textutil could not read ${basename(file)}`);
    return normalize(p.stdout.toString());
  }
  return normalize(readFileSync(file, "utf8"));
}

const NUGET_NOTICE_RE = /^(licen[cs]e|thirdpartynotices|third-party-notices)(\.(md|txt|rtf))?$/i;

/**
 * Every file in the C# helper's folder, attributed through the helper's deps.json (the .NET
 * runtime pack, NuGet packages, BeastQuest's own build) and the libraries runner-bundle.ts
 * carried in. Licence texts are added to `texts`; standard texts needed go in `neededStandard`.
 */
export function runnerComponents(
  dir: string,
  carried: readonly CarriedLibrary[],
  texts: Map<string, string>,
  neededStandard: Set<string>,
  standard: ReadonlyMap<string, string>,
): { components: RunnerComponent[]; problems: string[] } {
  const problems: string[] = [];
  const components: RunnerComponent[] = [];
  const addText = (c: RunnerComponent, file: string, label: string): void => {
    const text = noticeText(file);
    if (text.length === 0) return;
    const h = hashText(text);
    texts.set(h, text);
    c.texts.set(h, label);
  };
  const deps = JSON.parse(readFileSync(join(dir, "skua-runner.deps.json"), "utf8")) as {
    targets: Record<string, Record<string, { runtime?: Record<string, unknown>; native?: Record<string, unknown> }>>;
    libraries: Record<string, { type: string }>;
  };
  const ridTarget = Object.entries(deps.targets).find(([k]) => k.includes("/"));
  if (ridTarget === undefined) throw new Error("the helper's deps.json has no runtime-specific target (not a self-contained build)");
  const owner = new Map<string, RunnerComponent>();
  const nugetRoot = process.env.NUGET_PACKAGES ?? join(process.env.HOME ?? "", ".nuget", "packages");

  const own: RunnerComponent = { name: "skua-runner and BeastQuest.ScriptApi (BeastQuest's C# helper and its script library)", version: "", license: "GPL-3.0-or-later", source: "skua-runner/ in the BeastQuest source", files: [], texts: new Map() };
  components.push(own);
  for (const generated of ["skua-runner.deps.json", "skua-runner.runtimeconfig.json"]) owner.set(generated, own);

  for (const [key, entry] of Object.entries(ridTarget[1])) {
    const type = deps.libraries[key]?.type ?? "unknown";
    const [name, version] = key.split("/") as [string, string];
    const files = [...Object.keys(entry.runtime ?? {}), ...Object.keys(entry.native ?? {})].map((f) => basename(f));
    if (type === "project") {
      if (OWN_RUNNER_PROJECTS.has(name)) {
        for (const f of files) owner.set(f, own);
        continue;
      }
      problems.push(`helper project ${name}: not one of BeastQuest's own, so it has no reviewed licence`);
      const c: RunnerComponent = { name, version, license: "NONE (not reviewed; must not be in the bundle)", source: "unknown", files: [], texts: new Map() };
      for (const f of files) owner.set(f, c);
      components.push(c);
      continue;
    }
    if (type === "runtimepack") {
      const c: RunnerComponent = {
        name: ".NET runtime (Microsoft.NETCore.App) and its app host",
        version,
        license: "MIT",
        source: "https://github.com/dotnet/dotnet (built by the .NET install that published the helper)",
        files: [],
        texts: new Map(),
      };
      for (const f of files) owner.set(f, c);
      // The helper program is the .NET app host, renamed by the publish.
      owner.set("skua-runner", c);
      const notices = dotnetNoticeFiles();
      if (notices.length === 0) problems.push(".NET runtime: LICENSE.txt and ThirdPartyNotices.txt not found beside the dotnet install");
      for (const f of notices) addText(c, f, `.NET ${basename(f)}`);
      components.push(c);
      continue;
    }
    // A NuGet package: its licence from the nuspec, its texts from the package folder.
    const pkgDir = join(nugetRoot, name.toLowerCase(), version);
    const nuspec = existsSync(pkgDir) ? readdirSync(pkgDir).find((f) => f.endsWith(".nuspec")) : undefined;
    const spec = nuspec === undefined ? "" : readFileSync(join(pkgDir, nuspec), "utf8");
    const expr = spec.match(/<license type="expression">([^<]+)<\/license>/)?.[1]?.trim() ?? null;
    const copyright = spec.match(/<copyright>([^<]+)<\/copyright>/)?.[1]?.trim();
    const repo = spec.match(/<repository[^>]*url="([^"]+)"/)?.[1] ?? spec.match(/<projectUrl>([^<]+)<\/projectUrl>/)?.[1] ?? `https://www.nuget.org/packages/${name}/${version}`;
    const c: RunnerComponent = { name, version, license: expr ?? "NOT DECLARED", source: repo, files: [], texts: new Map() };
    for (const f of files) owner.set(f, c);
    components.push(c);
    if (nuspec === undefined) {
      problems.push(`${name} ${version}: not in the NuGet package folder, so its licence cannot be read`);
      continue;
    }
    for (const f of readdirSync(pkgDir).sort()) if (NUGET_NOTICE_RE.test(f)) addText(c, join(pkgDir, f), `${name} ${f}`);
    const alt = expr === null ? null : chosenAlternative(expr);
    if (alt === null) problems.push(`${name} ${version}: licence "${expr ?? "none"}" is not on the reviewed list`);
    else if (![...c.texts.values()].some((l) => /licen[cs]e/i.test(l))) {
      // No licence file in the package: the standard text, with the package's copyright line.
      if (alt.some((id) => !standard.has(id))) problems.push(`${name} ${version}: no licence file and no standard text for ${alt.join(" AND ")}`);
      else {
        alt.forEach((id) => neededStandard.add(id));
        if (copyright !== undefined) c.texts.set(hashText(copyright), `copyright: ${copyright}; licence: ${alt.join(" AND ")} (standard text in Part 3)`);
      }
    }
  }

  for (const lib of carried) {
    const known = CARRIED_LIBRARIES.find((k) => lib.name.startsWith(k.prefix));
    if (known === undefined) {
      problems.push(`${lib.name}: carried into the helper but not on the reviewed list of carried libraries`);
      continue;
    }
    let c = components.find((x) => x.name === known.name);
    if (c === undefined) {
      c = { name: known.name, version: "", license: known.license, source: known.note, files: [], texts: new Map() };
      components.push(c);
      // The licence file is in the package folder the library came from, a few folders up.
      let dir2 = dirname(lib.from);
      let found = false;
      for (let up = 0; up < 4 && !found; up++) {
        for (const f of known.files) {
          if (existsSync(join(dir2, f))) {
            addText(c, join(dir2, f), `${known.name} ${f}`);
            found = true;
          }
        }
        dir2 = dirname(dir2);
      }
      if (!found) problems.push(`${known.name}: its ${known.files.join(", ")} was not found near the library it came from`);
    }
    owner.set(lib.name, c);
  }

  for (const f of readdirSync(dir).sort()) {
    const c = owner.get(f);
    if (c === undefined) {
      problems.push(`helper file ${f}: not attributed to any package`);
      continue;
    }
    c.files.push(f);
  }
  return { components: components.filter((c) => c.files.length > 0), problems };
}

interface MetaPackage {
  readonly id: string;
  readonly name: string;
  readonly version: string;
  readonly license: string | null;
  readonly license_file: string | null;
  readonly authors: readonly string[];
  readonly repository: string | null;
  readonly manifest_path: string;
  readonly source: string | null;
}

type Origin = "beastquest" | "ruffle" | "third-party";

interface Component {
  readonly pkg: MetaPackage;
  readonly origin: Origin;
  /** licence text hash -> relative file name in the package */
  readonly texts: Map<string, string>;
}

function run(cmd: readonly string[]): string {
  const p = Bun.spawnSync([...cmd], { cwd: ROOT, stdout: "pipe", stderr: "pipe" });
  if (p.exitCode !== 0) throw new Error(`${cmd.join(" ")} failed (${p.exitCode}): ${p.stderr.toString().trim()}`);
  return p.stdout.toString();
}

function hostTriple(): string {
  const line = run(["rustc", "-vV"]).split("\n").find((l) => l.startsWith("host: "));
  if (line === undefined) throw new Error("rustc -vV printed no host triple");
  return line.slice("host: ".length).trim();
}

/** name@version of every package compiled into the given binary package. */
function treePackages(pkg: string, features: string | null, target: string): Set<string> {
  const cmd = ["cargo", "tree", "-p", pkg, "--offline", "-e", "normal", "--prefix", "none", "--format", "{p}", "--target", target];
  if (features !== null) cmd.push("--no-default-features", "--features", features);
  const out = new Set<string>();
  for (const line of run(cmd).split("\n")) {
    const m = line.trim().match(/^(\S+) v(\S+)/);
    if (m !== null) out.add(`${m[1]}@${m[2]}`);
  }
  if (out.size === 0) throw new Error(`cargo tree -p ${pkg} listed no packages`);
  return out;
}

const LICENSE_NAME_RE = /^(licen[cs]e|copying|copyright|notice|unlicense|ofl|ufl)([-._].*)?$|licen[cs]e\.(txt|md)$|-licen[cs]e\.(txt|md)$/i;
const SKIP_DIRS: ReadonlySet<string> = new Set(["tests", "test", "benches", "examples", "target", ".git", "fuzz", "testdata", "test-data"]);

/** Licence files a package publishes: at its root, and up to three folders down (vendored C
 * sources and fonts keep theirs there). A font's licence is also the .txt beside it. */
function licenseFiles(dir: string): string[] {
  const out: string[] = [];
  const walk = (d: string, depth: number): void => {
    let names: string[];
    try {
      names = readdirSync(d).sort();
    } catch {
      return;
    }
    for (const name of names) {
      const abs = join(d, name);
      let st;
      try {
        st = statSync(abs);
      } catch {
        continue;
      }
      if (st.isDirectory()) {
        if (depth < 3 && !SKIP_DIRS.has(name.toLowerCase())) walk(abs, depth + 1);
      } else if (st.isFile() && st.size < 512 * 1024) {
        const fontText = name.endsWith(".txt") && (existsSync(join(d, `${name.slice(0, -4)}.ttf`)) || existsSync(join(d, `${name.slice(0, -4)}.otf`)));
        if (LICENSE_NAME_RE.test(name) || fontText) out.push(abs);
      }
    }
  };
  walk(dir, 0);
  return out;
}

function normalize(text: string): string {
  return text.replace(/\r\n/g, "\n").replace(/[ \t]+$/gm, "").trim();
}

function hashText(text: string): string {
  return createHash("sha256").update(text).digest("hex").slice(0, 12);
}

/** Parses an SPDX expression ("MIT OR (Apache-2.0 AND Zlib)", old "MIT/Apache-2.0") into the
 * alternatives a distributor may choose: each alternative is the set of licences it needs. */
export function spdxAlternatives(expr: string): string[][] {
  const tokens = expr.replace(/\//g, " OR ").replace(/\(/g, " ( ").replace(/\)/g, " ) ").split(/\s+/).filter((t) => t.length > 0);
  let i = 0;
  const parseExpr = (): string[][] => {
    let alts = parseTerm();
    while (tokens[i] === "OR") {
      i++;
      alts = [...alts, ...parseTerm()];
    }
    return alts;
  };
  const parseTerm = (): string[][] => {
    let alts = parseFactor();
    while (tokens[i] === "AND") {
      i++;
      const right = parseFactor();
      alts = alts.flatMap((a) => right.map((b) => [...a, ...b]));
    }
    return alts;
  };
  const parseFactor = (): string[][] => {
    const t = tokens[i++];
    if (t === undefined) throw new Error(`incomplete licence expression: ${expr}`);
    if (t === "(") {
      const inner = parseExpr();
      if (tokens[i++] !== ")") throw new Error(`unbalanced licence expression: ${expr}`);
      return inner;
    }
    if (tokens[i] === "WITH") {
      i++;
      return [[`${t} WITH ${tokens[i++]}`]];
    }
    return [[t]];
  };
  const alts = parseExpr();
  if (i !== tokens.length) throw new Error(`unparsed licence expression: ${expr}`);
  return alts;
}

/** The first alternative made only of reviewed licences, or null. */
function chosenAlternative(expr: string): string[] | null {
  return spdxAlternatives(expr).find((alt) => alt.every((id) => KNOWN_LICENSES.has(id))) ?? null;
}

/** Standard licence texts, taken from the "Licenses of Third-Party Libraries" part of
 * ruffle/LICENSE.md ("## <SPDX id>" followed by a fenced block). */
function standardTexts(): Map<string, string> {
  const md = readFileSync(join(ROOT, "ruffle", "LICENSE.md"), "utf8");
  const start = md.indexOf("# Licenses of Third-Party Libraries");
  if (start < 0) throw new Error("ruffle/LICENSE.md has no 'Licenses of Third-Party Libraries' part");
  const out = new Map<string, string>();
  for (const m of md.slice(start).matchAll(/^## (\S+)\s*\n+```[^\n]*\n([\s\S]*?)\n```/gm)) out.set(m[1]!, normalize(m[2]!));
  return out;
}

/** For a git dependency whose crate sits in a sub-folder, the repository root (the folder
 * holding the checkout's Cargo.lock or Cargo.toml workspace), at most three levels up. */
function gitRepositoryRoot(dir: string): string | null {
  let d = dirname(dir);
  for (let n = 0; n < 3; n++) {
    if (existsSync(join(d, "COPYING")) || existsSync(join(d, "LICENSE")) || existsSync(join(d, "Cargo.lock"))) return d;
    const parent = dirname(d);
    if (parent === d) break;
    d = parent;
  }
  return null;
}

function main(argv: readonly string[]): number {
  const outFlag = argv.indexOf("--out");
  const out = outFlag >= 0 ? argv[outFlag + 1] : undefined;
  const featFlag = argv.indexOf("--features");
  const features = featFlag >= 0 ? argv[featFlag + 1]! : DEFAULT_APP_FEATURES;
  const check = argv.includes("--check");
  const runnerFlag = argv.indexOf("--runner");
  const runnerDir = runnerFlag >= 0 ? argv[runnerFlag + 1] : undefined;
  const carriedFlag = argv.indexOf("--runner-carried");
  const carriedFile = carriedFlag >= 0 ? argv[carriedFlag + 1] : undefined;
  if ((runnerDir === undefined) !== (carriedFile === undefined)) {
    console.error("--runner and --runner-carried go together");
    return 2;
  }
  if (out === undefined) {
    console.error("usage: bun scripts/third-party-licenses.ts --out <file> [--features a,b] [--check] [--runner <dir> --runner-carried <json>]");
    return 2;
  }

  const target = hostTriple();
  // The app's own features, so optional packages are listed whichever workspace members are there.
  const meta = JSON.parse(run(["cargo", "metadata", "--format-version", "1", "--offline", "--filter-platform", target,
    "--features", features.split(",").map((f) => "beastquest/" + f).join(",")])) as {
    packages: MetaPackage[];
  };
  const wanted = new Set([...treePackages("beastquest", features, target), ...treePackages("beastquest-cli", null, target)]);

  const ruffleDir = join(ROOT, "ruffle") + sep;
  const patchesDir = join(ROOT, "ruffle", "patches") + sep;
  const components: Component[] = [];
  const texts = new Map<string, string>(); // hash -> text
  const unmatched = new Set(wanted);
  for (const pkg of meta.packages) {
    const key = `${pkg.name}@${pkg.version}`;
    if (!wanted.has(key)) continue;
    unmatched.delete(key);
    const dir = dirname(pkg.manifest_path);
    const inTree = pkg.source === null && pkg.manifest_path.startsWith(ROOT + sep);
    const origin: Origin = !inTree || dir.startsWith(patchesDir)
      ? "third-party"
      : dir.startsWith(ruffleDir) ? "ruffle" : "beastquest";
    const found = new Map<string, string>();
    if (origin === "third-party") {
      let files = licenseFiles(dir);
      if (files.length === 0 && pkg.source !== null && pkg.source.startsWith("git+")) {
        const repoRoot = gitRepositoryRoot(dir);
        if (repoRoot !== null) files = licenseFiles(repoRoot).filter((f) => dirname(f) === repoRoot);
      }
      for (const file of files) {
        const text = normalize(readFileSync(file, "utf8"));
        if (text.length === 0) continue;
        const h = hashText(text);
        texts.set(h, text);
        if (!found.has(h)) found.set(h, file.startsWith(dir + sep) ? relative(dir, file).split(sep).join("/") : `repository ${basename(file)}`);
      }
    }
    components.push({ pkg, origin, texts: found });
  }
  if (unmatched.size > 0) throw new Error(`cargo metadata has no entry for: ${[...unmatched].join(", ")}`);
  components.sort((a, b) => a.pkg.name.localeCompare(b.pkg.name) || a.pkg.version.localeCompare(b.pkg.version));

  const problems: string[] = [];
  const standard = standardTexts();
  const neededStandard = new Set<string>();
  const lines: string[] = [
    "THIRD-PARTY LICENSES FOR BEASTQUEST (macOS app)",
    "",
    "BeastQuest is free software under the GNU General Public License, version 3 or later",
    "(LICENSE in this folder). SOURCE.txt says how to get the source code.",
    "",
    "This file lists every package compiled into Contents/MacOS/beastquest and",
    "Contents/MacOS/beastquest-cli, with its licence, authors and source, followed by the",
    "full text of every licence file those packages publish. It is generated by",
    "scripts/third-party-licenses.ts from Cargo.lock.",
    "",
    `Packages: ${components.length}`,
    "",
    "=".repeat(78),
    "PART 1. PACKAGES",
    "=".repeat(78),
    "",
  ];
  for (const c of components) {
    const { pkg } = c;
    const license = pkg.license ?? (pkg.license_file !== null ? `see ${pkg.license_file}` : "NOT DECLARED");
    lines.push(`${pkg.name} ${pkg.version}`);
    lines.push(`  Licence: ${license}`);
    if (pkg.authors.length > 0) lines.push(`  Authors: ${pkg.authors.join("; ")}`);
    if (pkg.repository !== null) lines.push(`  Source: ${pkg.repository}`);
    if (c.origin === "beastquest") {
      lines.push("  Part of BeastQuest itself; licence text: LICENSE (GPL-3.0-or-later).");
    } else if (c.origin === "ruffle") {
      lines.push("  Part of Ruffle (modified); licence texts: RUFFLE-LICENSE.md (MIT or Apache-2.0).");
    } else if (c.texts.size > 0) {
      lines.push(`  Licence texts: ${[...c.texts].map(([h, f]) => `[${h}] ${f}`).join(", ")}`);
    } else {
      // The package ships no licence file (its repository keeps it at the top level). The
      // standard text of the licence chosen below is in Part 3.
      const alt = pkg.license === null ? null : chosenAlternative(pkg.license);
      const missing = alt?.filter((id) => !standard.has(id)) ?? [];
      if (alt === null || missing.length > 0) {
        problems.push(`${pkg.name} ${pkg.version} (${license}) publishes no licence file and no standard text is available`);
      } else {
        alt.forEach((id) => neededStandard.add(id));
        lines.push(`  Licence texts: none published with the package; distributed under ${alt.join(" AND ")} (standard text in Part 3).`);
      }
    }
    if (c.origin === "third-party") {
      if (pkg.license === null) {
        if (c.texts.size === 0) problems.push(`${pkg.name} ${pkg.version}: no licence declared and no licence file`);
      } else if (chosenAlternative(pkg.license) === null) {
        problems.push(`${pkg.name} ${pkg.version}: no alternative of "${pkg.license}" is on the reviewed list`);
      }
    }
    lines.push("");
  }

  lines.push("=".repeat(78), "EMBEDDED FILES THAT ARE NOT PACKAGES", "=".repeat(78), "");
  for (const a of EMBEDDED_ASSETS) {
    lines.push(a.name, `  Licence: ${a.license}`, `  Source: ${a.source}`, `  ${a.note}`, "");
    if (!KNOWN_LICENSES.has(a.license)) problems.push(`${a.name}: licence ${a.license} is not on the reviewed list`);
  }

  const users = new Map<string, string[]>();
  const used = (h: string, by: string): void => {
    const list = users.get(h) ?? [];
    list.push(by);
    users.set(h, list);
  };
  if (runnerDir !== undefined && carriedFile !== undefined) {
    const carried = JSON.parse(readFileSync(carriedFile, "utf8")) as CarriedLibrary[];
    const runner = runnerComponents(runnerDir, carried, texts, neededStandard, standard);
    problems.push(...runner.problems);
    lines.push("=".repeat(78), "THE C# HELPER (Contents/Resources/skua-runner)", "=".repeat(78), "");
    lines.push(
      "The helper that runs C# scripts, with its own .NET runtime so no .NET install is needed.",
      "Every file in its folder is listed under the package it comes from.",
      "",
    );
    for (const c of runner.components) {
      lines.push(`${c.name}${c.version === "" ? "" : ` ${c.version}`}`, `  Licence: ${c.license}`, `  Source: ${c.source}`);
      lines.push(`  Files (${c.files.length}): ${c.files.join(", ")}`);
      if (c.license === "GPL-3.0-or-later") lines.push("  Part of BeastQuest itself; licence text: LICENSE (GPL-3.0-or-later).");
      else if (c.texts.size > 0) lines.push(`  Licence texts: ${[...c.texts].map(([h, f]) => (texts.has(h) ? `[${h}] ${f}` : f)).join(", ")}`);
      lines.push("");
      for (const h of c.texts.keys()) if (texts.has(h)) used(h, `${c.name}${c.version === "" ? "" : ` ${c.version}`}`);
    }
  }

  lines.push("=".repeat(78), "PART 2. LICENCE TEXTS", "=".repeat(78), "");
  for (const c of components) {
    for (const h of c.texts.keys()) used(h, `${c.pkg.name} ${c.pkg.version}`);
  }
  for (const h of [...texts.keys()].sort()) {
    lines.push("-".repeat(78), `[${h}] used by: ${users.get(h)!.join(", ")}`, "-".repeat(78), "", texts.get(h)!, "");
  }

  lines.push("=".repeat(78), "PART 3. STANDARD LICENCE TEXTS", "=".repeat(78), "");
  lines.push("For packages above that publish no licence file of their own. Copyright holders are", "the authors listed with each package.", "");
  for (const id of [...neededStandard].sort()) {
    lines.push("-".repeat(78), id, "-".repeat(78), "", standard.get(id)!, "");
  }

  const text = `${lines.join("\n")}\n`;
  if (/\/Users\//.test(text)) throw new Error("refusing to write a licence file that contains a /Users/ path");
  writeFileSync(out, text);
  console.log(`wrote ${out}: ${components.length} packages, ${texts.size} distinct licence texts, ${problems.length} problem(s)`);
  for (const p of problems) console.log(`  problem: ${p}`);
  return check && problems.length > 0 ? 1 : 0;
}

if (import.meta.main) process.exit(main(Bun.argv.slice(2)));
