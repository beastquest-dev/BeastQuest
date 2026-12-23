#!/usr/bin/env bun
/**
 * Prepares the C# helper for the app bundle (Contents/Resources/skua-runner/): a self-contained
 * `dotnet publish` of skua-runner (the program plus its own .NET runtime) made into a folder
 * that needs nothing outside itself and the system.
 *
 * Usage: bun scripts/runner-bundle.ts <publish folder> --carried-out <file.json>
 *
 * In the publish folder, in place:
 *   1. Removes what a run never uses (the crash dump program, the debugger and alternate garbage
 *      collector libraries, debug symbols). A Skua.* file stops the build: upstream Skua is
 *      published with no licence to pass on, and the helper uses BeastQuest's own library.
 *   2. Copies in every native library a file links outside the system (a Homebrew .NET links
 *      Homebrew's brotli and zstd by absolute path) and points the link at @loader_path.
 *   3. Gives every library the install name @rpath/<name> and removes every LC_RPATH, so no
 *      file names a folder of the build machine or loads from anywhere but its own folder.
 *   4. Fails unless every link of every file is a system library or a file in the folder.
 * Signing is left to scripts/build-macos-app.sh. The carried libraries and where each came from
 * are written to --carried-out for scripts/third-party-licenses.ts (outside the app).
 */

import { chmodSync, copyFileSync, existsSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";

/** Files a run never uses. */
export const DROPPED_FILES: readonly string[] = [
  "createdump",
  "libmscordbi.dylib",
  "libmscordaccore.dylib",
  "libclrgc.dylib",
  "libclrgcexp.dylib",
];
/** Upstream Skua's own files, which have no licence to pass on. Never in a release. */
export const UNLICENSED_FILE_RE = /^skua\./i;
const DEBUG_FILE_RE = /\.(?:pdb|dbg|dwarf)$/i;
const SYSTEM_PREFIXES: readonly string[] = ["/usr/lib/", "/System/Library/"];

export interface Carried {
  /** File name in the helper folder. */
  readonly name: string;
  /** The real file it was copied from. */
  readonly from: string;
}

export interface Prepared {
  readonly removed: readonly string[];
  readonly carried: readonly Carried[];
}

export class RunnerBundleError extends Error {}

function run(cmd: readonly string[]): string {
  const p = Bun.spawnSync([...cmd], { stdout: "pipe", stderr: "pipe" });
  if (p.exitCode !== 0) throw new RunnerBundleError(`${cmd.join(" ")} failed: ${p.stderr.toString().trim()}`);
  return p.stdout.toString();
}

const MACHO_MAGICS: ReadonlySet<number> = new Set([0xfeedfacf, 0xcffaedfe, 0xfeedface, 0xcefaedfe, 0xcafebabf, 0xbfbafeca, 0xcafebabe, 0xbebafeca]);

export function isMachOFile(path: string): boolean {
  const head = readFileSync(path).subarray(0, 4);
  return head.length === 4 && MACHO_MAGICS.has(new DataView(head.buffer, head.byteOffset, 4).getUint32(0, false));
}

/** The install name of a library, or null for a program. */
export function installName(path: string): string | null {
  const lines = run(["otool", "-D", path]).split("\n").slice(1).map((l) => l.trim()).filter((l) => l.length > 0);
  return lines[0] ?? null;
}

/** The libraries a file links, without its own install name. */
export function linkedLibraries(path: string): string[] {
  const id = installName(path);
  const libs = run(["otool", "-L", path])
    .split("\n")
    .slice(1)
    .map((l) => l.trim().replace(/\s+\(compatibility.*$/, ""))
    .filter((l) => l.length > 0 && !l.endsWith(":"));
  // otool -L prints a library's own install name first.
  if (id !== null && libs[0] === id) libs.shift();
  return libs;
}

/** The LC_RPATH entries of a file. */
export function rpaths(path: string): string[] {
  const out: string[] = [];
  const lines = run(["otool", "-l", path]).split("\n");
  for (let i = 0; i < lines.length; i++) {
    if (lines[i]!.trim() !== "cmd LC_RPATH") continue;
    for (let j = i + 1; j < Math.min(i + 4, lines.length); j++) {
      const m = lines[j]!.trim().match(/^path (.+) \(offset \d+\)$/);
      if (m) {
        out.push(m[1]!);
        break;
      }
    }
  }
  return out;
}

function isSystem(lib: string): boolean {
  return SYSTEM_PREFIXES.some((p) => lib.startsWith(p));
}

/** Where a link of `original` (the file as it was before it was copied) points, or null. */
function resolveLink(lib: string, original: string): string | null {
  const here = dirname(original);
  if (lib.startsWith("@loader_path/")) return resolve(here, lib.slice("@loader_path/".length));
  if (lib.startsWith("@rpath/")) {
    const rest = lib.slice("@rpath/".length);
    for (const rp of rpaths(original)) {
      const base = rp.startsWith("@loader_path") ? resolve(here, `.${rp.slice("@loader_path".length)}`) : rp;
      const candidate = resolve(base, rest);
      if (existsSync(candidate)) return candidate;
    }
    return null;
  }
  if (lib.startsWith("@")) return null;
  return lib;
}

/** Steps 1 to 4 on `dir` (see the file comment). */
export function prepareRunner(dir: string): Prepared {
  const unlicensed = readdirSync(dir).filter((n) => UNLICENSED_FILE_RE.test(n));
  if (unlicensed.length > 0) throw new RunnerBundleError(`${unlicensed.join(", ")}: upstream Skua files have no licence to pass on`);
  const removed: string[] = [];
  for (const name of readdirSync(dir).sort()) {
    if (DROPPED_FILES.includes(name) || DEBUG_FILE_RE.test(name)) {
      rmSync(join(dir, name), { recursive: true, force: true });
      removed.push(name);
    }
  }
  for (const name of readdirSync(dir)) {
    if (statSync(join(dir, name)).isDirectory()) throw new RunnerBundleError(`${name}: a folder in the helper (satellite or runtime folders are not expected)`);
  }

  const carried: Carried[] = [];
  // Each Mach-O in the folder, with the file it came from (for @rpath and @loader_path links).
  const queue: Array<{ name: string; original: string }> = readdirSync(dir)
    .sort()
    .filter((n) => isMachOFile(join(dir, n)))
    .map((n) => ({ name: n, original: join(dir, n) }));
  const inFolder = (name: string): boolean => existsSync(join(dir, name));
  for (let i = 0; i < queue.length; i++) {
    const { name, original } = queue[i]!;
    const path = join(dir, name);
    const changes: string[] = [];
    for (const lib of linkedLibraries(path)) {
      if (isSystem(lib)) continue;
      const libName = basename(lib);
      // A library of that name is already in the folder (the runtime's own, or one carried in
      // for another file): link to it there.
      if (inFolder(libName)) {
        if (lib !== `@loader_path/${libName}`) changes.push("-change", lib, `@loader_path/${libName}`);
        continue;
      }
      const target = resolveLink(lib, original);
      if (target === null || !existsSync(target)) throw new RunnerBundleError(`${name} links ${lib}, which was not found`);
      const from = realpathSync(target);
      copyFileSync(from, join(dir, libName));
      chmodSync(join(dir, libName), 0o644);
      carried.push({ name: libName, from });
      queue.push({ name: libName, original: from });
      changes.push("-change", lib, `@loader_path/${libName}`);
    }
    if (installName(path) !== null) changes.push("-id", `@rpath/${name}`);
    for (const rp of rpaths(path)) changes.push("-delete_rpath", rp);
    if (changes.length > 0) run(["install_name_tool", ...changes, path]);
  }

  // Step 4: every link is the system or a file beside it, and nothing names a search path.
  const problems: string[] = [];
  for (const name of readdirSync(dir).sort()) {
    const path = join(dir, name);
    if (!isMachOFile(path)) continue;
    for (const lib of linkedLibraries(path)) {
      if (isSystem(lib)) continue;
      if (lib.startsWith("@loader_path/") && !lib.slice("@loader_path/".length).includes("/") && inFolder(lib.slice("@loader_path/".length))) continue;
      problems.push(`${name} links ${lib}`);
    }
    const id = installName(path);
    if (id !== null && id !== `@rpath/${name}`) problems.push(`${name} has the install name ${id}`);
    for (const rp of rpaths(path)) problems.push(`${name} has the search path ${rp}`);
  }
  if (problems.length > 0) throw new RunnerBundleError(`the helper folder is not self-contained:\n  ${problems.join("\n  ")}`);
  return { removed, carried };
}

function main(argv: readonly string[]): number {
  const dir = argv[0];
  const flag = argv.indexOf("--carried-out");
  const out = flag >= 0 ? argv[flag + 1] : undefined;
  if (dir === undefined || dir.startsWith("--") || out === undefined) {
    console.error("usage: bun scripts/runner-bundle.ts <publish folder> --carried-out <file.json>");
    return 2;
  }
  try {
    const prepared = prepareRunner(resolve(dir));
    writeFileSync(out, `${JSON.stringify(prepared.carried, null, 2)}\n`);
    console.log(`runner-bundle: removed ${prepared.removed.length} file(s) (${prepared.removed.join(", ") || "none"})`);
    console.log(`runner-bundle: carried ${prepared.carried.length} librar${prepared.carried.length === 1 ? "y" : "ies"}: ${prepared.carried.map((c) => c.name).join(", ") || "none"}`);
    return 0;
  } catch (e) {
    console.error(`runner-bundle: ${e instanceof Error ? e.message : String(e)}`);
    return 1;
  }
}

if (import.meta.main) process.exit(main(Bun.argv.slice(2)));
