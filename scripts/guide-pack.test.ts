import { afterAll, expect, test } from "bun:test";
import {
  existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkGuide, guideScanner } from "./guide-audit.ts";
import { KINDS, MARKER, type Pack, validate } from "./guide-format.ts";
import { convert, writePack } from "./guide-pack.ts";
import { replacePrivateFile } from "./private-file.ts";

const root = mkdtempSync(join(tmpdir(), "bq-guide-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

const term = "ÁmberGrove";
const tip = "Bring a copper lamp to the orchard entrance.";
function note(suffix: string, text: string) {
  writeFileSync(join(root, "20250923_aqw-" + suffix), text);
}

note("boosts.json", JSON.stringify([
  { name: "Cloud Brooch", type: "Pin", availability: "Open", item_ids: [8, 12], stat: { shine: 9 }, damage: {} },
  { name: "Malformed" },
]));
note("damage-amplifiers.md", "## Stacking rules\n- " + tip + "\n## Unknown\n- skip");
note("game-and-tips.md", "## 1. Town\n### Factions and Reputations\n- `Sprouts` (Rank 6 for Seeds, Roots), `Canopy` (Rank 2 for Rain)\n" +
  "## 3. Routes\n| Lamps | \x60/cedar\x60 | Look near the shed | 2024-08-09 |\n" +
  "## 5. Finds\n### Notable Quest Rewards\n- \x60Twig\x60 (\x60Return Home\x60, \x60/cedar\x60) (2025-01-10)");
note("classes-combat.md", "## 1. Builds\n### Garden\n#### Arborist / Planter\n- **Tools:** Clippers (2025-01-01)\n" +
  "## 6. Encounters\n- **Pine Cone** (\x602025-03-09\x60): Roll away.");
note("cosmetics.md", "## 1. Clothes\n### Hats\n| Felt Cap | Hat | 7 | Soft to touch | 2024-11-10 |");
const { bytes, counts, skipped } = convert(root, [term]);
const pack: Pack = JSON.parse(bytes);

test("five notes produce deterministic, dated, conservative entries for every kind", () => {
  expect(convert(root, [term]).bytes).toBe(bytes);
  validate(pack);
  expect(pack.private_terms).toEqual([term]);
  expect(pack.entries.every(e => e.claim === "opinion")).toBe(true);
  for (const kind of KINDS) expect(counts[kind]).toBeGreaterThan(0);
  expect(pack.entries[0]).toMatchObject({ ids: [8, 12], source_file: "20250923_aqw-boosts.json", source_date: "2025-09-23" });
  expect(pack.entries.find(e => e.name === "Planter")?.source_date).toBe("2025-01-01");
  expect(pack.entries.find(e => e.kind === "quest")?.name).toBe("Return Home");
  expect(skipped).toEqual({ invalid: 1, unsupportedLines: 1, missingFiles: 0 });
  expect(() => convert(root, [])).toThrow();
});

test("the audit rejects malformed data and extra fields just like the reader", () => {
  for (const change of [{ action: "walk" }, { name: "\ud800" }, { source_date: ["2025-03-04"] }]) {
    const bad = JSON.parse(bytes);
    Object.assign(bad.entries[0], change);
    expect(() => validate(bad)).toThrow();
  }
  expect(() => validate(Object.assign({}, pack, { packet: "none" }))).toThrow();
});

test("factions stay separate and the shared ranking route keeps its order", () => {
  const reps = pack.entries.filter(e => e.kind === "reputation");
  expect(reps.map(e => [e.name, e.advice])).toEqual([
    ["Sprouts", "Rank 6 for Seeds, Roots"], ["Canopy", "Rank 2 for Rain"],
  ]);
  const dir = mkdtempSync(join(root, "extra-"));
  const write = (suffix: string, s: string) => writeFileSync(join(dir, "20250401_aqw-" + suffix + ".md"), s);
  write("game-and-tips", "## 1. Town\n### Factions and Reputations\n- `Unclear` and a shrub\n" +
    "- `Garden (East)` (Rank 2 for Flowers), `Garden (West)` (Rank 4 for Fruit)\n" +
    "### Currencies\n- **Pebbles:** Found outdoors.\n## 2. Big Goals\n### Bridge\n  1. Buy a plank.\n" +
    "## 3. Routes\n| Reputation (9 main) | `/wood` -> `/lake` | Carry a stone | 2024-03-02 |");
  write("cosmetics", "## 2. Sets\n1. **Rainy day** (log.txt, 2023-02-01)\n  - Hat: Blue Hood\n" +
    "## 3. Events\n### Rain fair\n- Round 1: Boots\n- **Winning look**: Puddles\n" +
    "## 4. Style\n- **Shine**: Polish silver.\n## 5. Colors\n### Swatches\n- **Sky**: Cloud white.");
  write("classes-combat", "## 2. Enhancements\n### Stones\n- **Ruby:** " + "Use a lens. ".repeat(40) +
    "\n| Enhancement | A | B | C | D | E | F |\n| Fog | | 0.3 | | | | |\n" +
    "## 7. Party\n### Group\n| Class | Line | Gifts | Losses | A | B | C | D |\n| Scout | 3 | Shine | Dim | - | - | - | - |");
  const result = convert(dir, [term]);
  const entries: Pack["entries"] = JSON.parse(result.bytes).entries;
  expect(result.skipped.unsupportedLines).toBeGreaterThan(0);
  expect(entries.some(e => e.name === "Unclear")).toBe(false);
  expect(entries.filter(e => e.kind === "reputation").map(e => e.name)).toEqual(["Garden (East)", "Garden (West)"]);
  expect(entries.find(e => e.topic.startsWith("Reputations:"))).toMatchObject({
    advice: "/wood -> /lake: Carry a stone", source_date: "2024-03-02",
  });
  expect(entries.find(e => e.name === "Rainy day")?.source_date).toBe("2023-02-01");
  for (const s of ["outdoors", "plank", "Blue Hood", "Boots", "Puddles", "Polish", "Cloud", "B: 0.3", "Gifts: Shine", "Losses: Dim"]) {
    expect(entries.some(e => e.advice.includes(s))).toBe(true);
  }
  const parts = entries.filter(e => e.name === "Ruby");
  expect(parts.length).toBeGreaterThan(1);
  expect(parts.map(e => e.advice.replace(/^\(\d+\/\d+\) /, "")).join(" ")).toBe("Use a lens. ".repeat(40).trim());
  expect(entries.every(e => e.advice.length < 260)).toBe(true);
});

test("both encodings at odd offsets, across chunk boundaries and around non-printing bytes", () => {
  const scan = guideScanner(pack);
  expect(scan(Buffer.from("Soft to touch"))).toBe("advice");
  for (const enc of ["utf8", "utf16le"] as const) {
    for (const [value, hit] of [[MARKER, "marker"], [term.toUpperCase(), "private term"], [tip, "advice"]] as const) {
      const raw = Buffer.concat([Buffer.alloc(1024 * 1024 - 3, 255), Buffer.from(value, enc), Buffer.of(0, 253)]);
      expect(scan(raw)).toBe(hit);
    }
  }
});

test("a part of a split tip is found without its number", () => {
  const part = "Marble thimbles sell best beside the made-up well.";
  const scan = guideScanner({ ...pack, entries: [{ ...pack.entries[0]!, advice: "(2/3) " + part }] });
  expect(scan(Buffer.from(part))).toBe("advice");
  const name = "Gilded Walnut Helm";
  const listed = guideScanner({ ...pack, entries: [{ ...pack.entries[0]!, advice: "(1/2) " + name }] }, new Set([name]));
  expect(listed(Buffer.from(name))).toBeUndefined();
});

test("a phrase that is only a public item name passes, copied text around it does not", () => {
  const dir = mkdtempSync(join(root, "names-"));
  const itemName = "Gilded Walnut Helm";
  const longer = itemName + " drops faster beside the well.";
  const probe: Pack = { ...pack, entries: [itemName, longer, "Marble Thimble Hood", tip].map(advice => ({ ...pack.entries[0]!, advice })) };
  const packPath = join(dir, "pack.json");
  writeFileSync(packPath, JSON.stringify(probe), { mode: 0o600 });
  const items = join(dir, "items.csv");
  writeFileSync(items, `"item_id","name","type"\n"7","${itemName}","Helm"\n"8","${term} Cape","Cape"\n`);
  const put = (name: string, s: string) => writeFileSync(join(dir, name), s);
  put("bot.txt", `get ${itemName} x1`);
  put("copied.txt", longer);
  put("unlisted.txt", "Marble Thimble Hood");
  put("tip.txt", tip);
  put("term.txt", `wear the ${term} Cape`);
  put("marker.txt", MARKER);
  const files = ["bot.txt", "copied.txt", "unlisted.txt", "tip.txt", "term.txt", "marker.txt"];
  const leaks = ["copied.txt: advice", "unlisted.txt: advice", "tip.txt: advice", "term.txt: private term", "marker.txt: marker"];
  expect(checkGuide(dir, files, packPath, items).hits).toEqual(leaks);
  // No table: nothing is excused.
  expect(checkGuide(dir, files, packPath, join(dir, "absent.csv")).hits).toEqual(["bot.txt: advice", ...leaks]);
  // A table without names, or a broken pack, fails the check instead of passing it.
  writeFileSync(items, `"item_id","type"\n"7","Helm"\n`);
  expect(checkGuide(dir, ["bot.txt"], packPath, items).summary).toBe("private guide check failed");
  writeFileSync(packPath, "{", { mode: 0o600 });
  expect(checkGuide(dir, [], packPath, items).hits).toHaveLength(1);
});

test("the release scripts and reader do not trip the marker check themselves", () => {
  const repo = join(import.meta.dir, "..");
  const files = ["scripts/guide-pack.ts", "scripts/guide-format.ts", "scripts/guide-audit.ts", "scripts/guide-pack.test.ts",
    "scripts/audit-release.ts", "scripts/audit-release.test.ts", "scripts/export-source.ts", "scripts/export-source.test.ts",
    "bot/src/guide/mod.rs", "bot/src/guide/tests.rs", "egui_ui/src/tools/tips.rs", "egui_ui/src/tools/tips/tests.rs",
    "egui_ui/src/tools/mod.rs", "egui_ui/src/shell/mod.rs", "egui_ui/src/shell/help.rs",
    "egui_ui/src/shell/icons.rs", "egui_ui/src/shell/onboarding.rs"];
  expect(checkGuide(repo, files, join(root, "absent")).hits).toEqual([]);
  const sample = join(root, "synthetic.json");
  const probe = JSON.parse(bytes);
  probe.private_terms = [crypto.randomUUID()];
  probe.entries = [{ ...probe.entries[0], advice: crypto.randomUUID() }];
  writeFileSync(sample, JSON.stringify(probe), { mode: 0o600 });
  expect(checkGuide(repo, files, sample).hits).toEqual([]);
  expect(guideScanner(probe)(Buffer.from(probe.entries[0].advice))).toBe("advice");
});

test("a broken installed pack fails closed without logging it", () => {
  const path = join(root, "bad.json");
  writeFileSync(path, "{" + term, { mode: 0o600 });
  const result = checkGuide(root, [], path);
  expect(result.hits.length).toBe(1);
  expect(JSON.stringify(result)).not.toContain(term);
});

test("refuses repositories, linked worktrees, bare repos and symlinked parents before mkdir", () => {
  for (const kind of ["repo", "worktree", "bare"]) {
    const dir = join(root, kind);
    mkdirSync(dir);
    if (kind === "repo") mkdirSync(join(dir, ".git"));
    if (kind === "worktree") writeFileSync(join(dir, ".git"), "gitdir: elsewhere");
    if (kind === "bare") {
      writeFileSync(join(dir, "HEAD"), "ref: refs/heads/main");
      for (const name of ["objects", "refs"]) mkdirSync(join(dir, name));
    }
    symlinkSync(dir, dir + "-link");
    for (const parent of [dir, dir + "-link"]) {
      expect(() => writePack(join(parent, "new", "pack.json"), bytes)).toThrow("Git");
      expect(existsSync(join(parent, "new"))).toBe(false);
    }
  }
});

test("private file writes tighten permissions and replace the old inode atomically", () => {
  const dir = join(root, "private");
  mkdirSync(dir, { mode: 0o755 });
  const path = join(dir, "plain.txt");
  writeFileSync(path, "first");
  const original = statSync(path).ino;
  replacePrivateFile(path, "second");
  expect(statSync(path).ino).not.toBe(original);
  expect(statSync(dir).mode & 0o777).toBe(0o700);
  expect(statSync(path).mode & 0o777).toBe(0o600);
  expect(readFileSync(path, "utf8")).toBe("second");
  expect(readdirSync(dir)).toEqual(["plain.txt"]);
});

const inGit = Bun.spawnSync(["git", "rev-parse", "--git-dir"], { cwd: root, stderr: "pipe" }).exitCode === 0;
test.skipIf(inGit)("atomic replacement leaves one owner-only file in a private folder outside Git", () => {
  const dir = join(root, "guide-pack");
  const output = join(dir, "pack.json");
  writePack(output, bytes);
  const ino = statSync(output).ino;
  writePack(output, bytes);
  expect(statSync(output).ino).not.toBe(ino);
  expect(statSync(dir).mode & 0o777).toBe(0o700);
  expect(statSync(output).mode & 0o777).toBe(0o600);
  expect(readFileSync(output, "utf8")).toBe(bytes);
  expect(readdirSync(dir)).toEqual(["pack.json"]);
  expect(checkGuide(dir, ["pack.json"], output).hits).toEqual(["pack.json: marker"]);
});
