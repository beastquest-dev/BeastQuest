import { afterEach, beforeEach, expect, test } from "bun:test";
import {
  existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync,
  rmSync, symlinkSync, truncateSync, writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { buildItemIndex, csvCell, SKUA_SCRIPTS } from "./build-item-index.ts";
import { importReferenceData } from "./import-reference-data.ts";
import { skuaMeta, stageArchive } from "./import-script-library.ts";
import { captureLimited, FileTooLarge, readLimited, writeAtomic } from "./safe-file.ts";

let root: string, source: string, out: string, repo: string;
beforeEach(() => {
  root = mkdtempSync(join(import.meta.dir, ".import-"));
  source = join(root, "source");
  out = join(root, "library");
  repo = join(source, "auqw__Scripts");
  mkdirSync(repo, { recursive: true });
  mkdirSync(out);
});
afterEach(() => rmSync(root, { recursive: true, force: true }));

function run(ok = true) {
  const proc = Bun.spawnSync([process.execPath, join(import.meta.dir, "import-script-library.ts"),
    "--source", source, "--out", out, "--no-item-index"], {
    env: { ...process.env, HOME: root }, stdout: "pipe", stderr: "pipe",
  });
  if (ok && proc.exitCode !== 0) throw new Error(proc.stderr.toString());
  expect(proc.exitCode === 0).toBe(ok);
  return proc.stderr.toString();
}

const json = (file: string) => JSON.parse(readFileSync(file, "utf8"));
const index = () => json(join(out, "index.json"));

test("reads reject links and oversized files before allocation", () => {
  const file = join(repo, "plain");
  writeFileSync(file, "ok");
  expect(readLimited(file, 2).toString()).toBe("ok");
  symlinkSync(file, join(repo, "alias"));
  expect(() => readLimited(join(repo, "alias"))).toThrow();
  symlinkSync(repo, join(root, "link"));
  expect(() => readLimited(join(root, "link", "plain"))).toThrow();
  expect(() => writeAtomic(join(root, "link", "plain"), "new")).toThrow();
  truncateSync(file, 40 * 1024 * 1024);
  expect(() => readLimited(file, 32 * 1024 * 1024)).toThrow(FileTooLarge);
});

test("process output stops at the data or diagnostic limit", async () => {
  const emit = (code: string) => captureLimited([process.execPath, "-e", code], 2, 5000);
  expect((await emit('process.stdout.write("ok")')).toString()).toBe("ok");
  await expect(emit('process.stdout.write("big")')).rejects.toThrow(FileTooLarge);
  await expect(emit('process.stderr.write("x".repeat(2 ** 21))')).rejects.toThrow(FileTooLarge);
});

test("item publication ignores old temporary names", async () => {
  mkdirSync(join(out, SKUA_SCRIPTS), { recursive: true });
  const runner = join(root, "helper.ts");
  writeFileSync(runner, `const out = process.argv.at(-1);
    await Bun.write(out + "/item-index.json", JSON.stringify({ version: 1, scripts: [] }));
    await Bun.write(out + "/item-index.csv", "file,sha256,item,via,helper\\r\\n");`);
  const sentinel = join(root, "sentinel");
  writeFileSync(sentinel, "untouched");
  for (const ext of ["json", "csv"]) symlinkSync(sentinel, join(out, "item-index." + ext + ".tmp-" + process.pid));
  const result = await buildItemIndex({ library: out, runner, data: null, dotnet: process.execPath });
  expect(result.built).toBe(true);
  expect(readFileSync(sentinel, "utf8")).toBe("untouched");
  expect(lstatSync(join(out, "item-index.json")).mode & 0o777).toBe(0o600);
});

test("reference publication ignores old temporary names", async () => {
  for (const [file, header] of Object.entries({
    quests: "quest_id,name,member,level,once,requirements,rewards",
    items: "item_id,name,type,member,ac,temp",
    "monsters-by-map": "map,monster",
    "drops-from-scripts": "map,monster,item_or_objective",
    shops: "shop_id,maps,items_seen,example_source",
  })) writeFileSync(join(source, file + ".csv"), (header + "\n").repeat(101));
  const sentinel = join(root, "sentinel");
  writeFileSync(sentinel, "untouched");
  symlinkSync(sentinel, join(out, "items.csv.tmp-" + process.pid));
  await importReferenceData(["--source", source, "--out", out]);
  expect(readFileSync(sentinel, "utf8")).toBe("untouched");
  expect(lstatSync(join(out, "items.csv")).mode & 0o777).toBe(0o600);
  expect(readdirSync(out)).toHaveLength(6);
});

test("library sources keep repository names without origin URLs", () => {
  const git = join(repo, ".git");
  mkdirSync(join(git, "objects"), { recursive: true });
  mkdirSync(join(git, "refs"));
  const commit = "a".repeat(40);
  writeFileSync(join(git, "HEAD"), commit + "\n");
  writeFileSync(join(git, "config"), '[remote "origin"]\n  url = https://example.invalid/repo.git?private=omit\n');
  writeFileSync(join(repo, "one.lua"), "return");
  run();
  expect(index().sources[0].commit).toBe(commit);
  expect(JSON.stringify(index())).not.toContain("private=omit");
  expect(index().sources[0].repo).toBe("auqw/Scripts");
  expect(index().sources[0]).not.toHaveProperty("url");
});

test("community data never comes through a linked directory", () => {
  writeFileSync(join(repo, "one.lua"), "return");
  writeFileSync(join(root, "AdvancedSkills.json"), "{}");
  symlinkSync(root, join(repo, "Skills"));
  run();
  expect(index().data_files).toBeUndefined();
  expect(existsSync(join(out, SKUA_SCRIPTS, "Skills/AdvancedSkills.json"))).toBe(false);
});

test("metadata repairs isolated surrogates and keeps whole characters", () => {
  const title = "a".repeat(119) + "🎮";
  expect(skuaMeta("/* name: " + title + "x */", "x.cs").title).toBe(title);
  writeFileSync(join(repo, "one.gbot"), JSON.stringify({ Author: "a\ud800", Description: "\udfff" }));
  run();
  expect(index().entries[0]).toMatchObject({ author: "a�", description: "�" });
});

test("reimport leaves the owner's files alone, names them and imports the rest", () => {
  const file = join(repo, "one.lua");
  writeFileSync(file, "first");
  run();
  const { path, sha256 } = index().entries[0];
  const dest = join(out, path);
  const extra = join(out, "lua/auqw__Scripts/two.lua");
  writeFileSync(file, "second");
  writeFileSync(dest, "local");
  writeFileSync(join(repo, "two.lua"), "new");
  writeFileSync(extra, "mine");
  writeFileSync(join(repo, "three.lua"), "other");
  const said = run();
  expect(said).toContain("Left alone");
  expect(said).toContain(path);
  expect(said).toContain("lua/auqw__Scripts/two.lua");
  expect(said).not.toContain("three.lua");
  expect(readFileSync(dest, "utf8")).toBe("local");
  expect(readFileSync(extra, "utf8")).toBe("mine");
  expect(readFileSync(join(out, "lua/auqw__Scripts/three.lua"), "utf8")).toBe("other");
  const hashes = Object.fromEntries(index().entries.map((e: any) => [e.path, e.sha256]));
  expect(hashes[path]).toBe(sha256);
  expect(hashes["lua/auqw__Scripts/two.lua"]).toBeUndefined();
  expect(hashes["lua/auqw__Scripts/three.lua"]).toBeDefined();
  expect(index().counts.left_alone).toBe(2);
});

test("a script removed upstream that returns changed is updated, unless the owner edited it", () => {
  const file = join(repo, "one.lua");
  writeFileSync(join(repo, "keep.lua"), "keep");
  writeFileSync(file, "first");
  run();
  const dest = join(out, "lua/auqw__Scripts/one.lua");
  rmSync(file);
  run();
  expect(index().entries).toHaveLength(1);
  expect(readFileSync(dest, "utf8")).toBe("first");
  writeFileSync(file, "second");
  expect(run()).not.toContain("Left alone");
  expect(readFileSync(dest, "utf8")).toBe("second");
  rmSync(file);
  run();
  writeFileSync(dest, "local");
  writeFileSync(file, "third");
  writeFileSync(join(repo, "keep.lua"), "kept and changed");
  expect(run()).toContain("lua/auqw__Scripts/one.lua");
  expect(readFileSync(dest, "utf8")).toBe("local");
  expect(readFileSync(join(out, "lua/auqw__Scripts/keep.lua"), "utf8")).toBe("kept and changed");
  expect(index().entries.map((e: any) => e.path)).toEqual(["lua/auqw__Scripts/keep.lua"]);
});

test("archive staging enforces the file count before writing another file", async () => {
  const member = (name: string) => {
    const block = Buffer.alloc(1024);
    block.write(name);
    block.write("00000000001", 124);
    block.fill(32, 148, 156);
    block.write("0", 156);
    block.write("ustar ", 257);
    const sum = block.reduce((n, b) => n + b, 0);
    block.write(sum.toString(8).padStart(6, "0") + "\0 ", 148);
    block.write("a", 512);
    return block;
  };
  const archive = Buffer.concat([member("./scripts/a.lua"), member("./scripts/b.lua"), Buffer.alloc(1024)]);
  async function* split() {
    for (let at = 0; at < archive.length; at += 71) yield archive.subarray(at, at + 71);
  }
  await expect(stageArchive(split(), out, 1)).rejects.toThrow("too many");
  await stageArchive(split(), source);
  expect(readFileSync(join(source, "scripts/b.lua"), "utf8")).toBe("a");
  expect(readFileSync(join(out, "scripts/a.lua"), "utf8")).toBe("a");
  expect(existsSync(join(out, "scripts/b.lua"))).toBe(false);
});

test("alternate spreadsheet separators cannot start a formula", () => {
  expect(csvCell("\t=x", true)).toBe("\"'\t'=x\"");
  for (const sep of [";", "\t"]) {
    expect(csvCell("name" + sep + " =2")).toBe('"name' + sep + "' =2\"");
  }
});
