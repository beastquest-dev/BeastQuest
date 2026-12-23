import { describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  ITEM_INDEX_CSV,
  ITEM_INDEX_FILE,
  SKUA_SCRIPTS,
  buildItemIndex,
  csvCell,
  defaultRunner,
  indexCommand,
  tablesLost,
  tablesOf,
} from "./build-item-index.ts";

/** A library with one C# script and a small helper file, written for this test. */
function library(): string {
  const lib = mkdtempSync(join(tmpdir(), "bq-item-index-test-"));
  const scripts = join(lib, SKUA_SCRIPTS);
  mkdirSync(scripts, { recursive: true });
  writeFileSync(
    join(scripts, "CoreBots.cs"),
    `public class CoreBots
{
    public void HuntMonster(string map, string monster, string? item = null, int quant = 1) { }
}
`,
  );
  writeFileSync(
    join(scripts, "Farm.cs"),
    `//cs_include Scripts/CoreBots.cs
using Skua.Core.Interfaces;
public class Farm
{
    private readonly CoreBots Core = new();
    public void ScriptMain(IScriptInterface bot) => Core.HuntMonster("testmap", "Test Beast", "Test Pelt", 12);
}
`,
  );
  writeFileSync(join(lib, "index.json"), JSON.stringify({ version: 1, entries: [] }));
  return lib;
}

describe("build-item-index", () => {
  test("the helper is asked for an index, with the tables only when there are some", () => {
    expect(indexCommand("/bin/dotnet", "/r.dll", "/lib/s", "/tmp/o", null)).toEqual(["/bin/dotnet", "/r.dll", "--index", "/lib/s", "--out", "/tmp/o"]);
    expect(indexCommand("/bin/dotnet", "/r.dll", "/lib/s", "/tmp/o", "/d")).toEqual(["/bin/dotnet", "/r.dll", "--index", "/lib/s", "--out", "/tmp/o", "--data", "/d"]);
  });

  test("with no helper the library's index is left as it was", async () => {
    const lib = library();
    try {
      writeFileSync(join(lib, ITEM_INDEX_FILE), "old");
      const r = await buildItemIndex({ library: lib, data: null, runner: join(lib, "missing.dll") });
      expect(r.built).toBe(false);
      expect(r.message).toContain("not built");
      expect(readFileSync(join(lib, ITEM_INDEX_FILE), "utf8")).toBe("old");
    } finally {
      rmSync(lib, { recursive: true, force: true });
    }
  });

  const runner = defaultRunner();
  test.skipIf(!runner || !Bun.which("dotnet"))("builds item-index.json and .csv beside index.json", async () => {
    const lib = library();
    try {
      const r = await buildItemIndex({ library: lib, data: null, runner });
      expect(r.built).toBe(true);
      expect(r.message).toContain("1 runnable scripts of 2 files");
      const index = JSON.parse(readFileSync(join(lib, ITEM_INDEX_FILE), "utf8"));
      expect(index.version).toBe(1);
      const farm = index.scripts.find((s: { file: string }) => s.file === "Farm.cs");
      expect(farm.items).toEqual([{ name: "Test Pelt", via: ["hunt"], helper: null }]);
      expect(farm.quantities[0]).toMatchObject({ item: "Test Pelt", qty: 12, from: "literal" });
      expect(readFileSync(join(lib, ITEM_INDEX_CSV), "utf8").split("\r\n")[0]).toBe("file,sha256,item,via,helper");
      // Only the two index files are added; no temporary file is left in the library.
      expect(readdirSync(lib).sort()).toEqual(["index.json", ITEM_INDEX_CSV, ITEM_INDEX_FILE, "skua-cs"].sort());
      expect(existsSync(join(lib, SKUA_SCRIPTS, "Farm.cs"))).toBe(true);
    } finally {
      rmSync(lib, { recursive: true, force: true });
    }
  }, 120_000);
  test("a CSV cell never reads as a formula", () => {
    expect(csvCell("Void Aura")).toBe("Void Aura");
    expect(csvCell("=HYPERLINK(\"http://x\")")).toBe("\"'=HYPERLINK(\"\"http://x\"\")\"");
    expect(csvCell("+1")).toBe("'+1");
    expect(csvCell("-2")).toBe("'-2");
    expect(csvCell("@SUM(A1)")).toBe("'@SUM(A1)");
    expect(csvCell("\t=x")).toBe("'\t=x");
    expect(csvCell("\u200B=x")).toBe("'\u200B=x");
    expect(csvCell("  =x")).toBe("'  =x");
    expect(csvCell("a, b")).toBe("\"a, b\"");
    expect(csvCell("Essence of Void")).toBe("Essence of Void");
  });

  test("an index built with the tables is never replaced by one built with fewer", async () => {
    expect(tablesOf(null)).toEqual({ quests: false, items: false, shops: false });
    expect(tablesOf("not json")).toEqual({ quests: false, items: false, shops: false });
    expect(tablesLost({ quests: true, items: true, shops: false }, { quests: false, items: true, shops: false })).toEqual(["quests"]);

    // A stand-in helper (run by bun in place of dotnet) that writes an index without tables.
    const lib = library();
    const fake = join(lib, "..", `${lib.split("/").pop()}-fake-helper.ts`);
    writeFileSync(
      fake,
      `const [, , , root, , out] = process.argv;
await Bun.write(out + "/item-index.json", JSON.stringify({ version: 1, tables: { quests: false, items: false, shops: false }, scripts: [] }));
await Bun.write(out + "/item-index.csv", "file,sha256,item,via,helper\\r\\n");
console.log("item index: 0 runnable scripts of 0 files");
`,
    );
    try {
      const fuller = JSON.stringify({ version: 1, tables: { quests: true, items: true, shops: true }, scripts: [] });
      writeFileSync(join(lib, ITEM_INDEX_FILE), fuller);
      const r = await buildItemIndex({ library: lib, data: null, runner: fake, dotnet: process.execPath });
      expect(r.built).toBe(false);
      expect(r.message).toContain("not replaced");
      expect(r.message).toContain("--data");
      expect(readFileSync(join(lib, ITEM_INDEX_FILE), "utf8")).toBe(fuller);
      expect(existsSync(join(lib, ITEM_INDEX_CSV))).toBe(false);

      const forced = await buildItemIndex({ library: lib, data: null, runner: fake, dotnet: process.execPath, allowFewerTables: true });
      expect(forced.built).toBe(true);
      expect(tablesOf(readFileSync(join(lib, ITEM_INDEX_FILE), "utf8")).quests).toBe(false);
      // With nothing better to lose, a build without tables goes through.
      expect((await buildItemIndex({ library: lib, data: null, runner: fake, dotnet: process.execPath })).built).toBe(true);
    } finally {
      rmSync(lib, { recursive: true, force: true });
      rmSync(fake, { force: true });
    }
  });

  test("no build script puts the item index into the app", () => {
    const dir = join(import.meta.dir);
    for (const name of readdirSync(dir).filter((n) => /^build-.*\.(sh|ps1)$/.test(n))) {
      const text = readFileSync(join(dir, name), "utf8");
      expect({ name, mentions: /item-index|item_index/.test(text) }).toEqual({ name, mentions: false });
    }
  });
});
