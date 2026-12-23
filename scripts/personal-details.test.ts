/**
 * Tests for scripts/personal-details.ts on a throwaway list and folder (the words are made up).
 * Run with: bun test scripts/personal-details.test.ts
 */

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { brotliDictionary } from "./brotli-dictionary.fixture.ts";
import { addTerms, allowTerm, createList, formatHit, keysFor, loadList, reminderLines, scanPath, wordsOf } from "./personal-details.ts";

let work = "";
let repo = "";
let listPath = "";

beforeAll(() => {
  work = mkdtempSync(join(tmpdir(), "bq-personal-test-"));
  repo = join(work, "repo");
  mkdirSync(repo);
  listPath = join(work, "outside", "list.txt");
  createList(listPath, repo);
  const list = loadList(listPath, repo);
  addTerms(list, "name", ["Pat Q Quorvex", "Quorvex"]);
  addTerms(list, "host", ["Zorbl-EX"]);
  addTerms(list, "character", ["Mxyzptl"]);
  addTerms(list, "guild", ["Vrintle"]);
  addTerms(list, "account", ["plomqua"]);
  addTerms(list, "tailnet", ["tail0drubb"]);
});
afterAll(() => {
  if (work !== "") rmSync(work, { recursive: true, force: true });
});

function tree(files: Record<string, string>): string {
  const dir = mkdtempSync(join(work, "tree-"));
  for (const [name, body] of Object.entries(files)) {
    mkdirSync(join(dir, name, ".."), { recursive: true });
    writeFileSync(join(dir, name), body);
  }
  return dir;
}

describe("personal-details", () => {
  test("words and keys ignore case and separators", () => {
    expect(wordsOf("Zorbl-EX_box")).toEqual(["zorbl", "ex", "box"]);
    expect(keysFor("Zorbl-EX")).toEqual(["zorbl ex", "zorblex"]);
  });

  test("Unicode terms survive normalization and both wide byte orders", () => {
    const path = join(work, "outside", "unicode.txt");
    createList(path, repo);
    const name = "Ångström試験";
    addTerms(loadList(path, repo), "name", [name]);
    const dir = tree({ "a.txt": name.normalize("NFD") });
    const le = Buffer.from(name, "utf16le");
    writeFileSync(join(dir, "b.bin"), le);
    writeFileSync(join(dir, "c.bin"), Buffer.from(le).swap16());
    const files = new Set(scanPath(loadList(path, repo), dir).hits.map(h => h.file));
    expect(files).toEqual(new Set(["a.txt", "b.bin", "c.bin"]));
  });

  test("the list holds no entry in plain text and is mode 600", () => {
    const text = readFileSync(listPath, "utf8").toLowerCase();
    for (const w of ["quorvex", "zorbl", "mxyzptl", "pat q"]) expect(text).not.toContain(w);
    expect(loadList(listPath, repo).terms.length).toBe(9);
  });

  test("a list inside the repo or readable by others is refused", () => {
    expect(() => createList(join(repo, "list.txt"), repo)).toThrow("outside the repo");
    chmodSync(listPath, 0o644);
    expect(() => loadList(listPath, repo)).toThrow("readable by others");
    chmodSync(listPath, 0o600);
  });

  test("entries are found in any case and with any separator, joined or not", () => {
    const dir = tree({
      "a.md": "Built on ZORBL_ex today\n",
      "b.rs": "// by pat  q. quorvex\n",
      "c.txt": "zorblex\n",
      "nested/d.json": '{"char": "mXyZpTl"}\n',
    });
    const { files, hits } = scanPath(loadList(listPath, repo), dir);
    expect(files).toBe(4);
    const found = hits.map(formatHit).join("\n");
    expect(found).toContain("a.md:1: a host entry");
    expect(found).toContain("b.rs:1: a name entry");
    expect(found).toContain("c.txt:1: a host entry");
    expect(found).toContain("nested/d.json:1: a character entry");
    expect(found.toLowerCase()).not.toContain("quorvex");
  });

  test("an entry inside longer text is found, one word or several", () => {
    const other = join(work, "outside", "inside.txt");
    createList(other, repo);
    addTerms(loadList(other, repo), "name", ["Quorvex", "Zilp", "Ann B Drellow"]);
    const lines = (body: string): number[] => scanPath(loadList(other, repo), tree({ "a.txt": body })).hits.map((h) => h.line);
    expect(lines("xquorvex99\nquorve\nxzilpx\nzil\n")).toEqual([1, 3]);
    // Several words: any separators, run together, and with more letters before or after.
    expect(lines("xann-b_drellowbox\nmyAnnBDrellow2\nann b drello\nann bb drellow\n")).toEqual([1, 2]);
  });

  test("an entry of three letters needs a visible edge inside a word", () => {
    const short = join(work, "outside", "short.txt");
    createList(short, repo);
    addTerms(loadList(short, repo), "name", ["Pim"]);
    const found = scanPath(loadList(short, repo), tree({ "a.txt": "pim\npimple\nmyPimBox\npim99\nmy_pim\nPIMbox\nshrimpimage\n" })).hits;
    expect(found.map((h) => h.line)).toEqual([1, 3, 4, 5, 6]);
  });

  test("an empty folder's name is checked", () => {
    const dir = tree({ "a.txt": "x\n" });
    mkdirSync(join(dir, "sub", "Quorvex"), { recursive: true });
    const { files, hits } = scanPath(loadList(listPath, repo), dir);
    expect(files).toBe(1);
    expect(hits.map(formatHit)).toEqual(["sub/Quorvex (file name): a name entry from the personal-details list"]);
  });

  test("UTF-16 text and packed files are read, and one that can't be opened is a hit", () => {
    const dir = tree({});
    writeFileSync(join(dir, "wide.txt"), Buffer.from("by Quorvex", "utf16le"));
    writeFileSync(join(dir, "packed.gz"), gzipSync(Buffer.from("one\nby Quorvex")));
    writeFileSync(join(dir, "closed.7z"), Buffer.from("7z\xbc\xaf\x27\x1c", "latin1"));
    expect(scanPath(loadList(listPath, repo), dir).hits.map(formatHit)).toEqual([
      "closed.7z: a packed file that can't be opened, so it was not checked",
      "packed.gz:unpacked:2: a name entry from the personal-details list",
      "wide.txt (UTF-16 text): a name entry from the personal-details list",
    ]);
  });

  test("an entry inside Brotli's dictionary passes, but one beside it or in a changed copy is a hit", () => {
    const other = join(work, "outside", "brotli.txt");
    createList(other, repo);
    // "leftback" stands for a common name the dictionary's words happen to hold.
    addTerms(loadList(other, repo), "name", ["Quorvex", "leftback"]);
    const block = brotliDictionary();
    const changed = Buffer.from(block);
    changed[60000] = changed[60000]! ^ 1;
    const hitFiles = (parts: Record<string, Buffer[]>): string[] => {
      const dir = tree({});
      for (const [name, body] of Object.entries(parts)) writeFileSync(join(dir, name), Buffer.concat(body));
      return [...new Set(scanPath(loadList(other, repo), dir).hits.map((h) => h.file))].sort();
    };
    expect(hitFiles({
      "a-whole.dylib": [Buffer.from("code "), block, Buffer.from(" code")],
      "b-before.dylib": [Buffer.from("Quorvex"), block],
      "c-after.dylib": [block, Buffer.from("leftback")],
      "d-changed.dylib": [changed],
    })).toEqual(["b-before.dylib", "c-after.dylib", "d-changed.dylib"]);
  });

  test("an empty list is refused, not read as clean", () => {
    const empty = join(work, "outside", "empty.txt");
    createList(empty, repo);
    const dir = tree({ "a.txt": "x\n" });
    expect(() => scanPath(loadList(empty, repo), dir)).toThrow("is empty");
    const p = Bun.spawnSync(["bun", join(import.meta.dir, "personal-details.ts"), "check", dir], { env: { ...process.env, BQ_PERSONAL_LIST: empty } });
    expect(p.exitCode).toBe(1);
    expect(p.stderr.toString()).toContain("is empty");
  });

  test("file names and link targets are checked; links are not followed", () => {
    const dir = tree({ "quorvex-notes.txt": "nothing here\n" });
    symlinkSync("/nowhere/mxyzptl", join(dir, "link"));
    const found = scanPath(loadList(listPath, repo), dir).hits.map(formatHit).join("\n");
    expect(found).toContain("quorvex-notes.txt (file name): a name entry");
    expect(found).toContain("link:1: a character entry");
  });

  test("a reviewed coincidence is allowed in that one file only", () => {
    const dir = tree({ "third_party/LICENSE": "Copyright Quorvex\n", "mine.txt": "Quorvex\n" });
    allowTerm(loadList(listPath, repo), "Quorvex", "third_party/LICENSE");
    const found = scanPath(loadList(listPath, repo), dir).hits.map(formatHit);
    expect(found).toEqual(["mine.txt:1: a name entry from the personal-details list"]);
  });

  test("each expected kind of entry a list lacks gets one plain reminder, and the command never fails", () => {
    expect(reminderLines(loadList(listPath, repo), listPath)).toEqual([]);
    const bare = join(work, "outside", "bare.txt");
    createList(bare, repo);
    addTerms(loadList(bare, repo), "name", ["Quorvex"]);
    const lines = reminderLines(loadList(bare, repo), bare);
    expect(lines[0]).toBe(
      "Reminder: the personal-details list does not hold the test character's name yet; the owner adds it with: bun scripts/personal-details.ts add character",
    );
    expect(lines.map((l) => l.split(" ").at(-1))).toEqual(["character", "guild", "account", "tailnet"]);
    expect(reminderLines(null, join(work, "none.txt"))[0]).toContain("there is no personal-details list");
    const script = join(import.meta.dir, "personal-details.ts");
    for (const [list, expected, count] of [
      [bare, "add character", 4],
      [join(work, "missing.txt"), "personal-details.ts init", 1],
      [listPath, "", 0],
    ] as const) {
      const p = Bun.spawnSync(["bun", script, "reminders"], { env: { ...process.env, BQ_PERSONAL_LIST: list } });
      expect(p.exitCode).toBe(0);
      const out = p.stdout.toString().trim();
      if (expected === "") expect(out).toBe("");
      else {
        expect(out.split("\n").length).toBe(count);
        expect(out).toContain(expected);
      }
    }
  });
});
