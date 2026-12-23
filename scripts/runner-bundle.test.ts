import { afterAll, describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DROPPED_FILES, installName, linkedLibraries, prepareRunner, rpaths } from "./runner-bundle";

const ROOT = realpathSync(mkdtempSync(join(tmpdir(), "bq-runner-bundle-")));
afterAll(() => rmSync(ROOT, { recursive: true, force: true }));

function cc(args: string[]): void {
  const p = Bun.spawnSync(["cc", ...args], { stdout: "pipe", stderr: "pipe" });
  if (p.exitCode !== 0) throw new Error(`cc ${args.join(" ")}: ${p.stderr.toString()}`);
}

/** A library whose one function is `name`, linking `links`. */
function library(out: string, name: string, installAs: string, links: string[] = [], extra: string[] = []): void {
  const src = `${out}.c`;
  writeFileSync(src, `int ${name}(void) { return 1; }\n`);
  cc(["-dynamiclib", "-o", out, src, "-install_name", installAs, ...links, ...extra]);
  rmSync(src);
}

/**
 * Like a Homebrew .NET: stage/libp links outside/libq by absolute path, and libq links libr
 * through @rpath with the search path @loader_path (as Homebrew's brotli does).
 */
function fixture(tag: string): { stage: string; outside: string } {
  const base = join(ROOT, tag);
  const stage = join(base, "stage");
  const outside = join(base, "outside");
  mkdirSync(stage, { recursive: true });
  mkdirSync(outside, { recursive: true });
  library(join(outside, "libr.dylib"), "r", "@rpath/libr.dylib");
  library(join(outside, "libq.dylib"), "q", join(outside, "libq.dylib"), [join(outside, "libr.dylib")], ["-Wl,-rpath,@loader_path"]);
  library(join(stage, "libp.dylib"), "p", "/build/machine/shared/libp.dylib", [join(outside, "libq.dylib")]);
  return { stage, outside };
}

describe("prepareRunner", () => {
  test("drops unused files and carries every outside library in", () => {
    const { stage, outside } = fixture("carry");
    for (const name of [...DROPPED_FILES, "skua-runner.pdb"]) writeFileSync(join(stage, name), "x");
    writeFileSync(join(stage, "System.Linq.dll"), "managed");

    const prepared = prepareRunner(stage);

    expect([...prepared.removed].sort()).toEqual([...DROPPED_FILES, "skua-runner.pdb"].sort());
    for (const name of prepared.removed) expect(existsSync(join(stage, name))).toBe(false);
    expect(existsSync(join(stage, "System.Linq.dll"))).toBe(true);
    expect(prepared.carried).toEqual([
      { name: "libq.dylib", from: join(outside, "libq.dylib") },
      { name: "libr.dylib", from: join(outside, "libr.dylib") },
    ]);
    // Links point beside each file; install names say nothing about any folder; no search paths.
    expect(linkedLibraries(join(stage, "libp.dylib")).filter((l) => !l.startsWith("/usr/lib/"))).toEqual(["@loader_path/libq.dylib"]);
    expect(linkedLibraries(join(stage, "libq.dylib")).filter((l) => !l.startsWith("/usr/lib/"))).toEqual(["@loader_path/libr.dylib"]);
    for (const name of ["libp.dylib", "libq.dylib", "libr.dylib"]) {
      expect(installName(join(stage, name))).toBe(`@rpath/${name}`);
      expect(rpaths(join(stage, name))).toEqual([]);
    }
  });

  test("an upstream Skua file fails the step", () => {
    const { stage } = fixture("skua");
    writeFileSync(join(stage, "Skua.Contracts.dll"), "MZ");
    expect(() => prepareRunner(stage)).toThrow("Skua.Contracts.dll: upstream Skua files have no licence to pass on");
  });

  test("a second run changes nothing", () => {
    const { stage } = fixture("again");
    prepareRunner(stage);
    const second = prepareRunner(stage);
    expect(second.removed).toEqual([]);
    expect(second.carried).toEqual([]);
  });

  test("a library that cannot be found fails the step", () => {
    const { stage, outside } = fixture("missing");
    rmSync(join(outside, "libq.dylib"));
    expect(() => prepareRunner(stage)).toThrow(/libp\.dylib links .*libq\.dylib, which was not found/);
  });

  test("a folder inside the helper fails the step", () => {
    const { stage } = fixture("folder");
    mkdirSync(join(stage, "de"));
    expect(() => prepareRunner(stage)).toThrow(/de: a folder in the helper/);
  });
});
