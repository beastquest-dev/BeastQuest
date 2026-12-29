#!/usr/bin/env bun
/**
 * Writes the public BeastQuest source to a new folder: everything needed to build the Mac app
 * and the headless app, and nothing for other systems. Nothing is uploaded or published; the
 * folder is only written locally, without git history.
 *
 * Usage: bun scripts/export-source.ts <new-folder> [--allow-dirty] [--without-personal-list]
 *
 * What goes in: the committed tree at HEAD (git archive) and Ruffle, from the submodule at the
 * commit it is pinned to, or from the tree itself where Ruffle is part of it (the exported copy
 * can be exported again). Untracked and ignored files (target/, .env, local settings) never do.
 *
 * What is left out:
 *   - EXCLUDED_PATHS: other systems' code, packages and scripts, the website, and working notes
 *     (research, plans, handoffs, design reviews). Nothing is deleted from this repository.
 *   - EXCLUDED_RUFFLE_PATHS: Ruffle's browser and desktop players, its picture exporter, and its
 *     test movies, one of which is a Flash exploit sample virus scanners flag, with the Flash
 *     editor files (.fla) they were made from.
 *   - every picture not on KEPT_IMAGES. No text scan can read a name in a picture, so a picture
 *     ships only after someone has looked at it and listed it there with its SHA-256. A listed
 *     picture that has changed since fails the export, and so does a picture inside another file.
 *
 * What is written: Cargo.toml without the workspace members that were left out (and Cargo.lock
 * without what only they used), and `ORIGINS.md`, which credits where the code came from,
 * and the licence of the font Ruffle bundles, beside the font.
 *
 * Then every exported file, file name and PNG text chunk, and everything packed inside a file, is
 * scanned with the same builder-identity checks as the release audit (scripts/identity.ts), and
 * with the owner's personal-details list (scripts/personal-details.ts). A missing or empty list,
 * a symbolic link, and a packed file that can't be opened fail too. Any hit fails the export: the hits are
 * printed, the partial folder is removed, and the target folder is not created. Fix the source
 * file (or, if it should not ship at all, add it to EXCLUDED_PATHS) and rerun.
 */

import { createHash } from "node:crypto";
import { existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, rmdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { checkGuide } from "./guide-audit.ts";
import { type Content, type Identifier, PackedFileError, builderIdentifiers, contentsOf, formatHit, pngMetadata, scanForIdentity, decodedText } from "./identity.ts";
import { type PersonalList, defaultListPath, formatHit as formatPersonalHit, loadList, reminderLines, requireEntries, scanPath } from "./personal-details.ts";
import { NOTO_LICENSE_TEXT } from "./third-party-licenses.ts";
import { ExpansionBudget } from "./packed.ts";
import { readLimited } from "./safe-file.ts";
import { ZipReadError } from "./zip-read.ts";

export const ROOT = resolve(dirname(import.meta.path), "..");

/** Left out of the main repository's export, as git pathspecs. */
export const EXCLUDED_PATHS: readonly string[] = [
  // Other systems, and how this repository itself is run.
  ":(exclude).github",
  ":(exclude).gitmodules",
  ":(exclude)android",
  ":(exclude)website",
  ":(exclude)app/packages/windows",
  ":(exclude)scripts/build-android-apk.sh",
  ":(exclude)scripts/build-windows-exe.ps1",
  // Ruffle's own icon set, which the BeastQuest bundle does not use.
  ":(exclude)app/assets/Assets.xcassets",
  // Other players' bot files: the app downloads them from their own repositories.
  ":(exclude)bots",
  // The Discord server's vote bot, which is not part of the app.
  ":(exclude)community/vote-bot",
  // Working notes.
  ":(exclude)docs/research",
  ":(exclude)docs/plans",
  ":(exclude)docs/design",
  ":(exclude)docs/skua-behavior",
  ":(exclude)docs/screenshots",
  ":(exclude)docs/DESIGN-BRIEF.md",
  ":(exclude,glob)**/HANDOFF*.md",
];

/** Left out of Ruffle, as paths inside it. */
export const EXCLUDED_RUFFLE_PATHS: readonly string[] = [
  ".github",
  "desktop",
  "exporter",
  "render/canvas",
  "render/webgl",
  "swf/tests/swfs",
  "tests/tests/swfs",
  "web",
];

/** Flash editor files and bot files, left out wherever they are: nothing is built from them. */
const EXCLUDED_NAMES: readonly string[] = [":(exclude,glob,icase)**/*.fla", ":(exclude,glob,icase)**/*.gbot"];

/** The pictures that ship, each looked at by hand (none shows a name, an account or a place), with its SHA-256. */
export const KEPT_IMAGES: ReadonlyMap<string, string> = new Map([
  ["app/assets/BeastQuest.icns", "37acc777cda89f4cf8c0c59d77059a3b13d12ea93bb21228f5552804f5909b06"],
  ["app/assets/about_logo.png", "9b4970ca76b75ac58717e550835697baf3b313d41df3495fec1dccb811ee8c8c"],
  // The drawing the icon is made from.
  ["app/assets/beastquest-icon.svg", "35a6ccee2f42fb2a34a2d89e2af0949dfd097d0e745df9e52498762baf5f8ae0"],
  // The same drawing in the sizes a Linux desktop asks for.
  ["app/packages/linux/icons/16.png", "76a46df62d3f334e6f112c7894ee0ad8e415a9ab39588f4ef43b91438539dd35"],
  ["app/packages/linux/icons/32.png", "9cc1f220c7e4716be2976c8437c4aafe6a59f453e70aa51f3c86ab0bc93af9b8"],
  ["app/packages/linux/icons/64.png", "df5b6ccd9ee0c680fdb63aeebce99b53953cc262870a8c03b62e7e8349976889"],
  ["app/packages/linux/icons/128.png", "c562a597d0b995aa481f4d7d0eddd55411b0fb94243d065ab08fa27eec0c222d"],
  ["app/packages/linux/icons/256.png", "bed585b650be143e4e2c0036e77b099a6277fe0d5850b9b3fe5c5435a4e1bbdd"],
  ["app/packages/linux/icons/512.png", "512d5c240bc9f8038e517cbfc0e687977f0d535393aeaf3b1a78db9364e43ae2"],
  // Raw pixels: the window icons.
  ["app/assets/grimlite-icon-64.rgba", "6f14c68afac1b0dc92ab73f99fdac9b10069b7d0c3aa9c91e0d6cd2e0331bbc3"],
  ["egui_ui/assets/grimlite-icon-64.rgba", "6f14c68afac1b0dc92ab73f99fdac9b10069b7d0c3aa9c91e0d6cd2e0331bbc3"],
]);

/** A made-up account in a test or an example, written in pieces so this file has no such path. */
const madeUpHome = (path: string, root: "home" | "Users", name: string): { path: string; text: string; reason: string } => ({
  path,
  text: ["", root, name, ""].join("/"),
  reason: "a made-up account name in a test or an example",
});

/**
 * Text that matches a builder check by coincidence, each reviewed by hand. Only that exact text
 * in that one file is skipped by the scan; any other match there still fails.
 */
export const REVIEWED_COINCIDENCES: ReadonlyArray<{ readonly path: string; readonly text: string; readonly reason: string }> = [
  madeUpHome("bot/src/engine/run_record_tests.rs", "home", "kio"),
  madeUpHome("bot/src/engine/run_record_tests.rs", "home", "zeph"),
  madeUpHome("bot/src/engine/run_record_tests.rs", "Users", "other"),
  madeUpHome("bot/src/home_path.rs", "Users", "anna"),
  madeUpHome("bot/src/home_path.rs", "Users", "meg"),
  madeUpHome("bot/src/home_path.rs", "Users", "me.old"),
  madeUpHome("egui_ui/src/shell/snapshots.rs", "Users", "alex"),
  madeUpHome("app/src/folders.rs", "home", "p"),
  madeUpHome("egui_ui/src/tools/report.rs", "home", "player"),
  madeUpHome("ruffle/core/src/shared_object.rs", "home", "p"),
  madeUpHome("ruffle/core/src/shared_object.rs", "Users", "u"),
];

/** The one font in the tree. */
const NOTO_FONT = "ruffle/core/assets/notosans.subset.ttf.gz";

/** A machine's name on a private Tailscale network. */
const TAILNET_NAME_RE = /[a-z0-9-]+\.ts\.net\b/i;

export interface ExportOptions {
  readonly repo?: string;
  readonly allowDirty?: boolean;
  readonly identifiers?: readonly Identifier[];
  readonly guidePath?: string;
  /** The owner's list. "not checked" has to be said; leaving it out, or an empty list, is an error. */
  readonly personal: PersonalList | "not checked";
  /** Reviewed pictures (path to SHA-256); KEPT_IMAGES unless a test says otherwise. */
  readonly keptImages?: ReadonlyMap<string, string>;
}

export interface ExportResult {
  readonly guideSummary: string;
  readonly ok: boolean;
  readonly out: string;
  readonly files: number;
  readonly commit: string;
  readonly ruffleCommit: string;
  /** Tracked pictures left out because they are not on KEPT_IMAGES. */
  readonly imagesLeftOut: number;
  readonly hits: readonly string[];
}

function run(cmd: readonly string[], cwd: string): string {
  const p = Bun.spawnSync([...cmd], { cwd, stdout: "pipe", stderr: "pipe" });
  if (p.exitCode !== 0) throw new Error(`${cmd.join(" ")} failed (${p.exitCode}): ${p.stderr.toString().trim()}`);
  return p.stdout.toString().trim();
}

/** Every file (and symlink) under `dir`, relative, with "/" separators. */
export function listTree(dir: string): string[] {
  const out: string[] = [];
  const walk = (abs: string): void => {
    for (const name of readdirSync(abs)) {
      const child = join(abs, name);
      const st = lstatSync(child);
      if (st.isDirectory()) walk(child);
      else out.push(relative(dir, child).split(sep).join("/"));
    }
  };
  walk(dir);
  return out.sort();
}

/** Removes every folder below `dir` that holds no file; an archive would keep its name. */
function removeEmptyFolders(dir: string): void {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const child = join(dir, entry.name);
    removeEmptyFolders(child);
    if (readdirSync(child).length === 0) rmdirSync(child);
  }
}

/** Every folder below `dir`, empty ones included, relative to it. */
function listFolders(dir: string): string[] {
  return readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => relative(dir, join(entry.parentPath, entry.name)).split(sep).join("/"));
}

/**
 * The start of a PNG, WebP or GIF, or a picture written out as a data: address, wherever it is in
 * a file. Source code that only names "GIF89a" is not one: a real GIF goes on with its size and
 * flags, seven bytes of which at least one is never plain text.
 */
const PICTURE_INSIDE_RE = /\x89PNG\r\n\x1a\n|RIFF[^]{4}WEBP|GIF8[79]a(?=[^]{7})(?![\t\n\r\x20-\x7e]{7})|data:image\/[a-z0-9.+-]+[;,]/i;

/** Whether a picture starts anywhere in `text`, a file read as latin1. */
function holdsPicture(text: string): boolean {
  if (PICTURE_INSIDE_RE.test(text)) return true;
  // A JPEG's first segment says how long it is, and another one follows it. Tables in a font can
  // hold the same first four bytes by chance, but not that.
  for (const m of text.matchAll(/\xff\xd8\xff[\xc0-\xfe]/g)) {
    const length = text.charCodeAt(m.index + 4) * 256 + text.charCodeAt(m.index + 5);
    if (length >= 2 && text.charCodeAt(m.index + 4 + length) === 0xff) return true;
  }
  return false;
}

/**
 * Hits in a tree: identity in file contents, file names, PNG text chunks and whatever is packed
 * inside a file; private network names; symbolic links; packed files that can't be opened; and
 * pictures nobody reviewed.
 */
export function scanTree(
  dir: string,
  identifiers: readonly Identifier[],
  options: {
    readonly coincidences?: typeof REVIEWED_COINCIDENCES;
    readonly keptImages?: ReadonlyMap<string, string>;
  } = {},
): string[] {
  const { coincidences = REVIEWED_COINCIDENCES, keptImages = KEPT_IMAGES } = options;
  const hits: string[] = [];
  const files = listTree(dir);
  const budget = new ExpansionBudget();
  const scan = (label: string, text: string): void => {
    for (const hit of scanForIdentity(label, text, identifiers)) hits.push(formatHit(hit));
    if (TAILNET_NAME_RE.test(text)) hits.push(`${label}: a machine name on a private network (.ts.net)`);
  };
  scan("file names", files.join("\n"));
  const named = new Set(files.flatMap((f) => f.split("/").map((_, i, parts) => parts.slice(0, i).join("/"))));
  scan("empty folder names", listFolders(dir).filter((d) => !named.has(d)).join("\n"));
  for (const rel of files) {
    const abs = join(dir, rel);
    if (lstatSync(abs).isSymbolicLink()) {
      hits.push(`${rel}: a symbolic link, which the export refuses`);
      continue;
    }
    const bytes = readLimited(abs);
    let contents: Content[];
    try {
      contents = contentsOf(rel, bytes, 0, budget);
    } catch (e) {
      if (!(e instanceof PackedFileError || e instanceof ZipReadError)) throw e;
      hits.push(`${rel}: could not be opened, so it was not checked (${e.message})`);
      continue;
    }
    const reviewed = keptImages.has(rel);
    for (const c of contents) {
      const known = coincidences.filter((k) => k.path === c.label);
      const unreviewed = (text: string): string => known.reduce((t, k) => t.split(k.text).join(""), text);
      scan(c.label, unreviewed(c.text));
      for (const [encoding, decoded] of decodedText(c.bytes, identifiers)) scan(`${c.label} (${encoding})`, unreviewed(decoded));
      scan(`${c.label} (image metadata)`, pngMetadata(c.bytes, budget).join("\n"));
      if (!reviewed && (isImage(c.label, c.bytes) || holdsPicture(c.text))) hits.push(`${c.label}: holds a picture that is not on KEPT_IMAGES`);
    }
  }
  return hits;
}

const IMAGE_NAME_RE = /\.(png|jpe?g|gif|webp|bmp|tiff?|heic|avif|ico|icns|svg|psd|pdf|rgba?)$/i;

/** Whether a file is a picture, by its name or, whatever it is called, by its first bytes. */
export function isImage(path: string, bytes: Uint8Array): boolean {
  if (IMAGE_NAME_RE.test(path)) return true;
  const head = Buffer.from(bytes.subarray(0, 12)).toString("latin1");
  return head.startsWith("\x89PNG") || head.startsWith("\xff\xd8\xff") || head.startsWith("GIF8") || head.startsWith("icns")
    || (head.startsWith("RIFF") && head.endsWith("WEBP"));
}

/** Removes every picture in `dir` that is not in `kept`; returns how many, and the kept ones that have changed. */
function dropImages(dir: string, kept: ReadonlyMap<string, string>): { dropped: number; changed: string[] } {
  let dropped = 0;
  const changed: string[] = [];
  for (const rel of listTree(dir)) {
    const abs = join(dir, rel);
    const bytes = readLimited(abs);
    const sha256 = kept.get(rel);
    if (sha256 !== undefined) {
      if (createHash("sha256").update(bytes).digest("hex") !== sha256) changed.push(`${rel}: a picture that has changed since it was reviewed for KEPT_IMAGES`);
    } else if (isImage(rel, bytes)) {
      rmSync(abs);
      dropped++;
    }
  }
  return { dropped, changed };
}

/** `name version` of every package in a Cargo.lock. */
function lockedPackages(lock: string): string[] {
  return [...lock.matchAll(/^name = "([^"]+)"\nversion = "([^"]+)"/gm)].map((m) => `${m[1]} ${m[2]}`);
}

/**
 * Takes the members that did not ship out of the workspace in `dir`, and what only they used out
 * of its Cargo.lock, so a `--locked` build works. Every version that stays is the one pinned.
 */
export function trimWorkspace(dir: string): void {
  const manifest = join(dir, "Cargo.toml");
  if (!existsSync(manifest)) return;
  const before = readFileSync(manifest, "utf8");
  const trimmed = before.replace(/^(members|default-members)(\s*=\s*\[)([^\]]*)\]/gm, (_, key: string, open: string, list: string) =>
    `${key}${open}${list.replace(/[ \t]*"([^"]+)",?[ \t]*\n?/g, (item, member: string) => (existsSync(join(dir, member, "Cargo.toml")) ? item : ""))
      .replace(/,\s*$/, (end) => (list.trimEnd().endsWith(",") ? end : ""))}]`);
  const after = trimmed.replace(/^default-members\s*=\s*\[\s*\]\n/m, "");
  if (after === before) return;
  writeFileSync(manifest, after);
  const lockPath = join(dir, "Cargo.lock");
  if (!existsSync(lockPath)) return;
  const pinned = new Set(lockedPackages(readFileSync(lockPath, "utf8")));
  run(["cargo", "update", "--workspace", "--offline", "--quiet"], dir);
  const added = lockedPackages(readFileSync(lockPath, "utf8")).filter((p) => !pinned.has(p));
  if (added.length > 0) throw new Error(`trimming Cargo.lock changed versions: ${added.join(", ")}`);
}

/** ORIGINS.md: whose work this is and what was changed. */
export function originsText(): string {
  return `# Where this source comes from

BeastQuest is a modified version of two projects. It is not made or endorsed by their authors.

- Grimlite Ri: Copyright © 2026 Grimlite Ri contributors.
- Ruffle: Copyright © 2018-2026 Ruffle LLC and Ruffle contributors.
- Changes: Copyright © 2026 BeastQuest contributors.

| Part | Taken from | At commit | Licence |
|---|---|---|---|
| Everything outside \`ruffle/\` | [Froztt13/Grimlite-Ri](https://github.com/Froztt13/Grimlite-Ri) | \`a61f3480167d\` (2026-12-20) | GPL-3.0-or-later, see \`LICENSE\` |
| \`ruffle/\` | [Froztt13/ruffle-aqw](https://github.com/Froztt13/ruffle-aqw), a fork of [ruffle-rs/ruffle](https://github.com/ruffle-rs/ruffle) | \`dc07e019b884\` (2026-12-20) | MIT or Apache-2.0, see \`ruffle/LICENSE.md\` |

Both were changed for BeastQuest from 20 December 2026 on. This copy leaves out what the Mac
app is not built from: code and packages for other systems, Ruffle's browser and desktop
players, picture exporter and test movies, and pictures the build does not use. Other parts and
their notices are in \`THIRD-PARTY-NOTICES.md\`.

## Bot files

This copy and the app built from it contain no bot files. The app's Get scripts window downloads
them from their own repositories when you ask, and shows each one's link and licence first.
\`docs/BUNDLED-BOTS.md\` says more.
`;
}

/**
 * Exports HEAD of `repo` (and its ruffle submodule) into the new folder `out`. The folder
 * appears only if the scan finds nothing; otherwise nothing is left behind.
 */
export function exportSource(
  out: string,
  options: ExportOptions,
): ExportResult {
  const { personal } = options;
  if (personal === undefined || personal === null) throw new Error("no personal-details list was given, so the export can't be checked");
  if (personal !== "not checked") requireEntries(personal);
  const keptImages = options.keptImages ?? KEPT_IMAGES;
  const repo = options.repo ?? ROOT;
  const target = resolve(out);
  if (existsSync(target)) throw new Error(`${target} already exists; name a new folder`);
  const dirty = run(["git", "status", "--porcelain", "--ignore-submodules=none"], repo);
  if (dirty.length > 0 && options.allowDirty !== true) {
    throw new Error("the work tree has uncommitted changes (only HEAD is exported); commit them or pass --allow-dirty");
  }
  const commit = run(["git", "rev-parse", "HEAD"], repo);
  const ruffleDir = join(repo, "ruffle");
  const hasRuffle = existsSync(join(ruffleDir, ".git"));
  const ruffleCommit = hasRuffle ? run(["git", "rev-parse", "HEAD"], ruffleDir) : "";
  if (hasRuffle) {
    const pinned = run(["git", "ls-tree", "HEAD", "ruffle"], repo).split(/\s+/)[2];
    if (pinned !== ruffleCommit) throw new Error(`ruffle/ is at ${ruffleCommit} but HEAD pins ${pinned}; run git submodule update`);
  }

  mkdirSync(dirname(target), { recursive: true });
  const staging = `${target}.partial-${process.pid}`;
  if (existsSync(staging)) throw new Error(`${staging} already exists; remove it first`);
  mkdirSync(staging);
  let keep = false;
  try {
    const mainTar = join(staging, ".main.tar");
    run(["git", "archive", "--format=tar", "-o", mainTar, "HEAD", "--", ".", ...EXCLUDED_PATHS, ...EXCLUDED_NAMES, ...EXCLUDED_RUFFLE_PATHS.map((p) => `:(exclude)ruffle/${p}`)], repo);
    run(["tar", "-xf", mainTar, "-C", staging], repo);
    rmSync(mainTar);
    if (hasRuffle) {
      const ruffleTar = join(staging, ".ruffle.tar");
      run(["git", "archive", "--format=tar", "--prefix=ruffle/", "-o", ruffleTar, "HEAD", "--", ".", ...EXCLUDED_NAMES, ...EXCLUDED_RUFFLE_PATHS.map((p) => `:(exclude)${p}`)], ruffleDir);
      run(["tar", "-xf", ruffleTar, "-C", staging], repo);
      rmSync(ruffleTar);
    }
    // Before anything below reads or writes a path in the tree: a link could lead out of it.
    const links = listTree(staging).filter((f) => lstatSync(join(staging, f)).isSymbolicLink());
    if (links.length > 0) {
      const hits = links.map((f) => `${f}: a symbolic link, which the export refuses`);
      return { ok: false, out: target, files: 0, commit, ruffleCommit, imagesLeftOut: 0, guideSummary: "not checked", hits };
    }
    const { dropped: imagesLeftOut, changed } = dropImages(staging, keptImages);
    removeEmptyFolders(staging);
    trimWorkspace(staging);
    trimWorkspace(join(staging, "ruffle"));
    if (existsSync(join(staging, NOTO_FONT))) writeFileSync(join(staging, dirname(NOTO_FONT), "notosans.subset.LICENSE.txt"), NOTO_LICENSE_TEXT);
    writeFileSync(join(staging, "ORIGINS.md"), originsText());
    const paths = listTree(staging);
    const guide = checkGuide(staging, paths, options.guidePath);
    const result = { out: target, files: paths.length, commit, ruffleCommit, imagesLeftOut, guideSummary: guide.summary };
    // Identity diagnostics include context. Never quote a file that leaked guide data.
    if (guide.hits.length) return { ...result, ok: false, hits: guide.hits.map(h => "guide-pack: " + h) };
    const identifiers = options.identifiers ?? builderIdentifiers(repo);
    // The staging folder's own path names the person exporting; scan relative paths only.
    const hits = [...changed, ...scanTree(staging, identifiers, { keptImages })];
    if (personal !== "not checked") hits.push(...scanPath(personal, staging).hits.map(formatPersonalHit));
    if (hits.length > 0) return { ...result, ok: false, hits };
    renameSync(staging, target);
    keep = true;
    return { ...result, ok: true, hits: [] };
  } finally {
    if (!keep) rmSync(staging, { recursive: true, force: true });
  }
}

/**
 * The owner's personal-details list, or "not checked" when `--without-personal-list` says there
 * is none (someone exporting their own copy). Throws when it is missing, empty or unreadable.
 */
export function personalListFor(argv: readonly string[], repo: string = ROOT): PersonalList | "not checked" {
  if (argv.includes("--without-personal-list")) return "not checked";
  const path = defaultListPath();
  if (!existsSync(path)) {
    throw new Error(`no personal-details list at ${path}; create it with: bun scripts/personal-details.ts init, then add <category> for each entry`);
  }
  const list = loadList(path, repo);
  requireEntries(list);
  for (const line of reminderLines(list, path)) console.error(line);
  return list;
}

function main(argv: readonly string[]): number {
  const positional = argv.filter((a) => !a.startsWith("--"));
  if (positional.length !== 1) {
    console.error("usage: bun scripts/export-source.ts <new-folder> [--allow-dirty] [--without-personal-list]");
    return 2;
  }
  try {
    const result = exportSource(positional[0]!, { allowDirty: argv.includes("--allow-dirty"), personal: personalListFor(argv) });
    console.log("guide-pack: " + result.guideSummary);
    if (!result.ok) {
      console.error(`EXPORT FAILED: ${result.hits.length} hit(s); nothing was written`);
      for (const h of result.hits) console.error(`    ${h}`);
      return 1;
    }
    console.log(`wrote ${result.files} files to ${basename(result.out)}/ (BeastQuest ${result.commit.slice(0, 12)}${result.ruffleCommit ? `, ruffle ${result.ruffleCommit.slice(0, 12)}` : ""})`);
    console.log(`left out ${result.imagesLeftOut} picture(s) not on KEPT_IMAGES`);
    console.log(`builder-identity scan: none found; personal-details list: ${argv.includes("--without-personal-list") ? "not checked" : "none found"}`);
    return 0;
  } catch (err) {
    console.error(`export error: ${err instanceof Error ? err.message : String(err)}`);
    return 2;
  }
}

if (import.meta.main) process.exit(main(Bun.argv.slice(2)));
