/**
 * Tests for scripts/skua-api-usage.ts.
 * Run with: bun test scripts/skua-api-usage.test.ts
 *
 * The last test compiles the whole local script library, and is skipped where that library
 * or the .NET SDK is missing.
 */

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  DEFAULT_SCRIPTS,
  type Raw,
  SPEC,
  analyze,
  buildTypes,
  digestOf,
  problems,
  render,
  scriptsDigest,
  splitLine,
} from "./skua-api-usage";

const dotnet = Bun.which("dotnet") !== null;

describe("a declaration line", () => {
  test("splits into signature, behavior and open question", () => {
    expect(splitLine("bool Has(int id); // True when owned. ? Return type unused.")).toEqual({
      signature: "bool Has(int id)",
      behavior: "True when owned.",
      unclear: "Return type unused.",
    });
  });

  test("keeps nullable marks in the signature out of the question", () => {
    expect(splitLine("Item? Find(string? name); // The item, or null.")).toEqual({
      signature: "Item? Find(string? name)",
      behavior: "The item, or null.",
      unclear: "",
    });
  });

  test("a comment can be only a question", () => {
    expect(splitLine("public class Shop // ? Never used.")).toEqual({
      signature: "class Shop",
      behavior: "",
      unclear: "Never used.",
    });
  });
});

const raw: Raw = {
  scripts: 3,
  errors: [{ file: "Broken.cs", line: 4, id: "CS0103", message: "The name 'a|b' does not exist", text: "a|b" }],
  uses: { "M:N.IBot.Rare": { "Core.cs": 1 }, "M:N.IBot.Often": { "A.cs": 1, "B.cs": 5 } },
  includes: { "A.cs": ["Core.cs"], "B.cs": ["Core.cs"], "Core.cs": [] },
  declared: [
    { id: "T:N.IBot", ns: "N", type: null, line: "public interface IBot // The bot." },
    { id: "M:N.IBot.Rare", ns: "N", type: "T:N.IBot", line: "void Rare(); // Seldom. ? Maybe a bool." },
    { id: "M:N.IBot.Often", ns: "N", type: "T:N.IBot", line: "void Often(); // Usual." },
  ],
};

describe("the spec", () => {
  test("orders members by scripts and counts scripts that include a user as reach", () => {
    const [bot] = buildTypes(raw);
    expect(bot.members.map((m) => [m.signature, m.scripts, m.reach, m.uses])).toEqual([
      ["void Often()", 2, 2, 6],
      ["void Rare()", 1, 3, 1],
    ]);
    expect([bot.scripts, bot.reach]).toEqual([3, 3]);
  });

  test("marks unclear entries and lists scripts that do not compile", () => {
    const spec = render(raw, buildTypes(raw), "abc123", "## Notes");
    expect(spec).toContain("| `void Rare()` | 1 | 3 | Seldom. **UNCLEAR:** Maybe a bool. |");
    expect(spec).toContain("| `Broken.cs` | line 4: The name 'a\\|b' does not exist |");
    expect(digestOf(spec)).toBe("abc123");
  });

  test("filenames and diagnostics stay literal in one table row", () => {
    const error = { ...raw.errors[0], file: "A`|\n![image](page).cs", message: "<tag>\r\n[link](page)|`text`" };
    const spec = render({ ...raw, errors: [error] }, buildTypes(raw), "abc", "");
    const row = spec.trimEnd().split("\n").at(-1)!;
    expect(row).toContain("A&#96;\\| &#33;&#91;image](page).cs");
    expect(row).toContain("&#60;tag&#62; &#91;link](page)\\|&#96;text&#96;");
    expect(row).not.toContain("[link]");
  });

  test("reports uses nobody described and members nobody uses", () => {
    const wrong: Raw = {
      ...raw,
      uses: { "M:N.IBot.Often": { "A.cs": 1 }, "M:N.IBot.New": { "A.cs": 1 } },
    };
    expect(problems(raw, buildTypes(raw))).toEqual([]);
    expect(problems(wrong, buildTypes(wrong))).toEqual([
      "used but not described: M:N.IBot.New",
      "described but unused: M:N.IBot.Rare",
    ]);
  });
});

describe.skipIf(!dotnet)("the compiler pass", () => {
  let dir = "";
  beforeAll(() => {
    dir = mkdtempSync(join(tmpdir(), "skua-api-"));
    mkdirSync(join(dir, "s"));
    writeFileSync(
      join(dir, "api.cs"),
      "namespace Fake { public interface IBot // Bot.\n{\n  void Go(int cell); // By number.\n  void Go(string cell); // By name.\n  event System.Action Done; // Raised at the end.\n} }\n",
    );
    writeFileSync(join(dir, "s/Core.cs"), "using Fake;\npublic class Core { public void Move(IBot b) { b.Go(1); b.Go(2); } }\n");
    writeFileSync(
      join(dir, "s/Main.cs"),
      '//cs_include Scripts/Core.cs\nusing Fake;\npublic class Main { public void ScriptMain(IBot b) {\n  // b.Go(9);\n  new Core().Move(b); b.Go("Enter"); b.Done += () => { }; missing();\n} }\n',
    );
  });
  afterAll(() => rmSync(dir, { recursive: true, force: true }));

  test("tells overloads apart, skips comments, credits includes and reports errors", async () => {
    const got = await analyze(join(dir, "s"), join(dir, "api.cs"));
    expect(got.scripts).toBe(2);
    expect(got.uses["M:Fake.IBot.Go(System.Int32)"]).toEqual({ "Core.cs": 2 });
    expect(got.uses["M:Fake.IBot.Go(System.String)"]).toEqual({ "Main.cs": 1 });
    expect(got.uses["E:Fake.IBot.Done"]).toEqual({ "Main.cs": 1 });
    expect(got.includes["Main.cs"]).toEqual(["Core.cs"]);
    expect(got.errors.map((e) => [e.file, e.line, e.id])).toEqual([["Main.cs", 5, "CS0103"]]);
    expect(problems(got, buildTypes(got))).toEqual([]);
  }, 60_000);
});

/** macOS can keep a remote session out of Documents, though the folder is there. */
function readable(folder: string): boolean {
  try {
    readdirSync(folder);
    return true;
  } catch {
    return false;
  }
}

describe("docs/skua-api/SPEC.md", () => {
  test("has no em dashes and no home folder paths", () => {
    const spec = readFileSync(SPEC, "utf8");
    expect(spec).not.toMatch(/[\u2013\u2014]/);
    expect(spec).not.toContain("/Users/");
  });

  // Another copy of the library gives other counts, so only the copy the spec was made from is checked.
  const same = dotnet && readable(DEFAULT_SCRIPTS) && scriptsDigest(DEFAULT_SCRIPTS) === digestOf(readFileSync(SPEC, "utf8"));
  test.skipIf(!same)("matches the counts of the local script library", async () => {
    const run = Bun.spawn(["bun", join(import.meta.dir, "skua-api-usage.ts")], { stdout: "pipe", stderr: "pipe" });
    const [out, err, code] = await Promise.all([new Response(run.stdout).text(), new Response(run.stderr).text(), run.exited]);
    expect(err).toBe("");
    expect(out).toContain("SPEC.md matches");
    expect(code).toBe(0);
  }, 180_000);
});
