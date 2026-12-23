/**
 * Tests for scripts/source-archive.ts on small throwaway git repositories.
 * Run with: bun test scripts/source-archive.test.ts
 */

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import type { Identifier } from "./identity.ts";
import { addTerms, createList, loadList } from "./personal-details.ts";
import { makeArchive } from "./source-archive.ts";

const IDS: readonly Identifier[] = [{ source: "$USER", value: "fakebuilder" }];

let work = "";

function sh(cwd: string, ...cmd: string[]): string {
  const p = Bun.spawnSync(cmd, { cwd, stdout: "pipe", stderr: "pipe" });
  if (p.exitCode !== 0) throw new Error(`${cmd.join(" ")}: ${p.stderr.toString()}`);
  return p.stdout.toString().trim();
}

function commitAll(repo: string): void {
  sh(repo, "git", "add", "-A");
  sh(repo, "git", "-c", "user.name=Test", "-c", "user.email=test@test.invalid", "commit", "-q", "-m", "test");
}

function makeRepo(name: string, files: Readonly<Record<string, string>>): string {
  const repo = join(work, name);
  mkdirSync(repo, { recursive: true });
  sh(repo, "git", "init", "-q");
  for (const [path, body] of Object.entries(files)) {
    mkdirSync(dirname(join(repo, path)), { recursive: true });
    writeFileSync(join(repo, path), body);
  }
  commitAll(repo);
  return repo;
}

const MAIN: Readonly<Record<string, string>> = {
  "Cargo.toml": '[workspace]\n\n[workspace.package]\nversion = "4.5.6"\n',
  "src/main.rs": "fn main() {}\n",
  "HANDOFF.md": "private handoff\n",
};

beforeAll(() => {
  work = mkdtempSync(join(tmpdir(), "bq-archive-test-"));
});
afterAll(() => {
  if (work !== "") rmSync(work, { recursive: true, force: true });
});

describe("source-archive", () => {
  test("Ruffle ships the same way as a submodule and as part of the tree", () => {
    const options = { identifiers: IDS, guidePath: join(work, "missing.json"), personal: "not checked" as const };
    const contents = (path: string): string[] =>
      sh(work, "tar", "-tzf", path).split("\n").filter((l) => !l.endsWith("/")).map((l) => l.slice(l.indexOf("/") + 1)).sort();

    const plain = makeRepo("plain", { ...MAIN, "ruffle/core/lib.rs": "// core\n", "ruffle/web/player.ts": "// web\n" });
    const fromPlain = makeArchive(join(work, "out-plain"), { repo: plain, ...options });
    expect(fromPlain.hits).toEqual([]);
    expect(fromPlain.ruffleCommit).toBe("");
    // The private commit is in neither the archive's name nor its folder's.
    expect(fromPlain.path.endsWith("/beastquest-source-4.5.6.tar.gz")).toBe(true);
    expect(sh(work, "tar", "-tzf", fromPlain.path)).not.toContain(fromPlain.commit);
    expect(contents(fromPlain.path)).toEqual(["Cargo.toml", "ORIGINS.md", "ruffle/core/lib.rs", "src/main.rs"]);

    const split = makeRepo("split", MAIN);
    makeRepo("split/ruffle", { "core/lib.rs": "// core\n", "web/player.ts": "// web\n" });
    commitAll(split);
    const fromSplit = makeArchive(join(work, "out-split"), { repo: split, ...options });
    expect(fromSplit.ruffleCommit).toMatch(/^[0-9a-f]{40}$/);
    expect(contents(fromSplit.path)).toEqual(contents(fromPlain.path));
  });

  test("a personal detail writes no archive", () => {
    const repo = makeRepo("leaky", { ...MAIN, "src/lib.rs": "// for Quorvex\n" });
    const listPath = join(work, "list", "list.txt");
    createList(listPath, repo);
    addTerms(loadList(listPath, repo), "name", ["Quorvex"]);
    const result = makeArchive(join(work, "out-leaky"), {
      repo, identifiers: IDS, guidePath: join(work, "missing.json"), personal: loadList(listPath, repo),
    });
    expect(result.path).toBe("");
    expect(result.hits).toEqual(["src/lib.rs:1: a name entry from the personal-details list"]);
    expect(existsSync(join(work, "out-leaky")) ? readdirSync(join(work, "out-leaky")) : []).toEqual([]);
  });

  test("an option it does not know is refused, not ignored", () => {
    const p = Bun.spawnSync(["bun", join(import.meta.dir, "source-archive.ts"), "--out", join(work, "out-unknown"), "--with-dependencies"]);
    expect(p.exitCode).toBe(2);
    expect(p.stderr.toString()).toContain("unknown option: --with-dependencies");
  });
});
