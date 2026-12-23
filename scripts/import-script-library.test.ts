/**
 * Tests for the data-file rule of scripts/import-script-library.ts.
 * Run with: bun test scripts/import-script-library.test.ts
 */

import { describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  type IndexEntry,
  SKILLS_DATA_FILE,
  dataFileRecord,
  isDataFile,
  keptEntry,
  looksLikeHtml,
  previousEntries,
  skuaMeta,
} from "./import-script-library";

describe("the community skill file", () => {
  test("only Skills/AdvancedSkills.json from the Skua repo is a data file", () => {
    expect(isDataFile("auqw__Scripts", SKILLS_DATA_FILE)).toBe(true);
    for (const rel of [
      "Skills/UserAdvancedSkills.json",
      "Skills/advancedskills.json",
      "Skills/Other.json",
      "Farm/Skills/AdvancedSkills.json",
      "config.json",
    ]) {
      expect(isDataFile("auqw__Scripts", rel)).toBe(false);
    }
    expect(isDataFile("someone__gbots", SKILLS_DATA_FILE)).toBe(false);
  });

  test("it lands beside the Skua scripts with its hash, as the app's updater places it", () => {
    const data = new TextEncoder().encode('{"Test Lancer": {"Base": {"skills": []}}}');
    const record = dataFileRecord("auqw__Scripts", data, "1111111111111111111111111111111111111111");
    expect(record).toEqual({
      path: "skua-cs/auqw__Scripts/Skills/AdvancedSkills.json",
      original_path: "Skills/AdvancedSkills.json",
      source_repo: "auqw/Scripts",
      sha256: createHash("sha256").update(data).digest("hex"),
      size: data.byteLength,
      commit: "1111111111111111111111111111111111111111",
    });
    expect(dataFileRecord("auqw__Scripts", data, undefined).commit).toBeUndefined();
  });
});

describe("the Skua header", () => {
  test("a name or description of null counts as missing", () => {
    const empty = skuaMeta("/*\nname: null\ndescription: NULL\ntags: null\n*/\npublic class A {}", "Farm/0ArchMage.cs");
    expect(empty.title).toBe("0ArchMage");
    expect(empty.description).toBe("");
    const full = skuaMeta("/*\nname: Arch Mage\ndescription: Farms the class.\n*/", "Farm/0ArchMage.cs");
    expect([full.title, full.description]).toEqual(["Arch Mage", "Farms the class."]);
  });
});

describe("a saved web page instead of a script", () => {
  const enc = (s: string) => new TextEncoder().encode(s);

  test("is recognized after a BOM and whitespace, in any case", () => {
    for (const body of ["<!DOCTYPE html><html>", "\uFEFF  \n<html lang=en>", "\r\n<!doctype HTML>"]) {
      expect(looksLikeHtml(enc(body))).toBe(true);
    }
    for (const body of ['{"Commands": []}', "//cs_include Scripts/CoreBots.cs", "-- lua", "<Summary>not html</Summary>", ""]) {
      expect(looksLikeHtml(enc(body))).toBe(false);
    }
  });

  test("keeps the previous file's entry only when that file is still a real script in the library", () => {
    const out = mkdtempSync(join(tmpdir(), "bq-import-"));
    try {
      const entry = (id: string, path: string) => ({ id, path, format: "gbot", sha256: "a".repeat(64) }) as IndexEntry;
      mkdirSync(join(out, "gbot/r"), { recursive: true });
      writeFileSync(join(out, "gbot/r/good.gbot"), '{"Commands": []}');
      writeFileSync(join(out, "gbot/r/page.gbot"), "<!DOCTYPE html>");
      writeFileSync(join(out, "index.json"), JSON.stringify({ entries: [entry("gbot:r/good.gbot", "gbot/r/good.gbot")] }));
      const previous = previousEntries(out);
      expect(keptEntry(out, previous.get("gbot:r/good.gbot"))?.path).toBe("gbot/r/good.gbot");
      expect(keptEntry(out, entry("x", "gbot/r/page.gbot"))).toBeUndefined();
      expect(keptEntry(out, entry("x", "gbot/r/gone.gbot"))).toBeUndefined();
      expect(keptEntry(out, entry("x", "../outside.gbot"))).toBeUndefined();
      expect(keptEntry(out, undefined)).toBeUndefined();
      expect(previousEntries(join(out, "nowhere")).size).toBe(0);
    } finally {
      rmSync(out, { recursive: true, force: true });
    }
  });
});
