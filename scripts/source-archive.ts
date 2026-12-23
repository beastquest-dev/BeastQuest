#!/usr/bin/env bun
/**
 * Makes the source archive that goes to everyone who is given a copy of the app (GPL-3.0,
 * section 6): the clean source tree from scripts/export-source.ts, which is also what the public
 * repository holds, as one .tar.gz named after the version. The commit it was made from is printed
 * but never written into the archive or its name: it would tie the public source to a private
 * repository. Nothing is uploaded.
 *
 * It runs from this repository, where Ruffle is a submodule, and from the public one, where
 * Ruffle is part of the tree; export-source.ts handles both.
 *
 * The export is scanned for the builder's identity and against the personal-details list
 * (scripts/personal-details.ts: the owner's name, account, home path, host names, test character
 * and private mirror account, kept outside the repo as salted hashes). Any hit, or a missing or empty list, and no archive is written.
 *
 * Usage: bun scripts/source-archive.ts --out <folder> [--allow-dirty] [--without-personal-list]
 *   --allow-dirty            archive even when the work tree has uncommitted changes (the
 *                            archive holds only what is committed, so it will not match them).
 *   --without-personal-list  for someone rebuilding the archive who has no list of their own.
 */

import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { type ExportOptions, exportSource, personalListFor } from "./export-source.ts";

const ROOT = resolve(dirname(import.meta.path), "..");

function run(cmd: readonly string[], cwd: string): string {
  const p = Bun.spawnSync([...cmd], { cwd, stdout: "pipe", stderr: "pipe" });
  if (p.exitCode !== 0) throw new Error(`${cmd.join(" ")} failed (${p.exitCode}): ${p.stderr.toString().trim()}`);
  return p.stdout.toString().trim();
}

function workspaceVersion(tree: string): string {
  const toml = readFileSync(join(tree, "Cargo.toml"), "utf8");
  const section = toml.slice(toml.indexOf("[workspace.package]"));
  const m = section.match(/^version\s*=\s*"([^"]+)"/m);
  if (m === null) throw new Error("no version in [workspace.package] of Cargo.toml");
  return m[1]!;
}

export interface ArchiveResult {
  /** The archive's path, or "" when a scan failed and none was written. */
  readonly path: string;
  readonly sha256: string;
  readonly commit: string;
  /** "" when Ruffle is part of the tree and has no commit of its own. */
  readonly ruffleCommit: string;
  readonly guideSummary: string;
  readonly hits: readonly string[];
}

/** Writes the source archive of `options.repo`'s HEAD into `outDir`. */
export function makeArchive(outDir: string, options: ExportOptions): ArchiveResult {
  const staging = mkdtempSync(join(tmpdir(), "bq-source-"));
  try {
    const tree = join(staging, "tree");
    const exported = exportSource(tree, options);
    const { ruffleCommit, guideSummary } = exported;
    const commit = exported.commit.slice(0, 12);
    if (!exported.ok) return { path: "", sha256: "", commit, ruffleCommit, guideSummary, hits: exported.hits };

    const name = `beastquest-source-${workspaceVersion(tree)}`;
    const out = resolve(outDir, `${name}.tar.gz`);
    if (existsSync(out)) throw new Error(`${out} already exists; remove it or choose another folder`);
    renameSync(tree, join(staging, name));
    mkdirSync(outDir, { recursive: true });
    // No owner names, extended attributes or AppleDouble files from this Mac in the archive.
    run(["tar", "--numeric-owner", "--uid", "0", "--gid", "0", "--no-xattrs", "--no-acls", "--no-mac-metadata", "-czf", out, name], staging);
    const sha256 = run(["shasum", "-a", "256", out], staging).split(/\s+/)[0]!;
    return { path: out, sha256, commit, ruffleCommit, guideSummary, hits: [] };
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

function main(argv: readonly string[]): number {
  const outFlag = argv.indexOf("--out");
  const outDir = outFlag >= 0 ? argv[outFlag + 1] : undefined;
  if (outDir === undefined) {
    console.error("usage: bun scripts/source-archive.ts --out <folder> [--allow-dirty] [--without-personal-list]");
    return 2;
  }
  const known = ["--allow-dirty", "--without-personal-list"];
  const unknown = argv.find((a, i) => i !== outFlag && i !== outFlag + 1 && !known.includes(a));
  if (unknown !== undefined) {
    console.error(`unknown option: ${unknown}; no archive written.`);
    return 2;
  }
  let result: ArchiveResult;
  try {
    const personal = personalListFor(argv, ROOT);
    result = makeArchive(outDir, { repo: ROOT, allowDirty: argv.includes("--allow-dirty"), personal });
  } catch (e) {
    console.error(`${e instanceof Error ? e.message : String(e)}; no archive written.`);
    return 1;
  }
  console.log("guide-pack: " + result.guideSummary);
  if (result.path === "") {
    console.error(`source scan failed (${result.hits.length} hit(s)); no archive written:`);
    for (const h of result.hits) console.error(`    ${h}`);
    return 1;
  }
  console.log(`wrote ${result.path}`);
  console.log(`sha256 ${result.sha256}`);
  const ruffle = result.ruffleCommit === "" ? "" : `, ruffle ${result.ruffleCommit.slice(0, 12)}`;
  console.log(`BeastQuest ${result.commit}${ruffle}`);
  return 0;
}

if (import.meta.main) process.exit(main(Bun.argv.slice(2)));
