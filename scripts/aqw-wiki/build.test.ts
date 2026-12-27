import { afterAll, beforeAll, expect, test } from "bun:test";
import { appendFileSync, readFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Look } from "./look";
import { dictionary } from "./dictionary";

// A made-up wiki of a few pages, built the way the real one is.
const home = mkdtempSync(join(tmpdir(), "aqw-wiki-"));
const db = join(home, "out", "aqw.sqlite");
const raw = join(home, "wiki", "raw", "one.jsonl");
const a = (to: string, text = to) => `<a href="/${to}">${text}</a>`;
const line = (p: string, t: string, b: string[], h: string, more = {}) =>
  JSON.stringify({ p, s: 200, to: p, t, g: [], b: ["AQWorlds Wiki", ...b], h, at: "2026-01-02T00:00:00Z", ...more }) + "\n";
const quest = (needs: string, rules = "") =>
  `${rules && `<p><strong>Requirements:</strong> ${rules}</p>`}<p>Please.</p><p><strong>Items Required:</strong></p><ul>${needs}</ul><p><strong>Rewards:</strong></p><ul><li>100 Gold</li></ul>`;
const tabs = (all: Record<string, string>) =>
  `<div class="yui-navset"><ul class="yui-nav">${Object.keys(all).map((k) => `<li><a href="javascript:;"><em>${k}</em></a></li>`).join("")}</ul><div class="yui-content">${Object.values(all).map((h) => `<div>${h}</div>`).join("")}</div></div>`;
const quests = (count: number) => line("odd-s-quests", "Odd's Quests", ["World", "Quests"],
  `<p><strong>Quest Location:</strong> ${a("bakery", "Bakery")}<br><strong>Quests Begun From:</strong> ${a("odd", "Odd")}</p>`
  + tabs({ "First Pie": quest(`<li>${a("flour", "Flour")} x${count}<ul><li>Dropped by ${a("miller", "Miller")}</li></ul></li>`), "Second Pie": quest(`<li>Sugar x2</li>`, "Must have completed the previous quest.") }), { at: `2026-01-0${count}T00:00:00Z` });
const run = async () => {
  const p = Bun.spawn(["bun", join(import.meta.dir, "build.ts"), join(home, "wiki"), join(home, "own")], { env: { ...process.env, AQW_DB: db }, stdout: "pipe", stderr: "pipe" });
  const out = (await new Response(p.stdout).text()) + (await new Response(p.stderr).text());
  return { out, code: await p.exited };
};
const look = <T>(f: (l: Look) => T) => f(new Look(db));

beforeAll(async () => {
  mkdirSync(join(home, "wiki", "raw"), { recursive: true });
  mkdirSync(join(home, "own"));
  writeFileSync(raw, quests(3)
    + line("bakery", "Bakery", ["World", "Locations"], `<p><strong>Access Points:</strong></p><ul><li>Type /join bakery</li></ul><p><strong>Monsters:</strong></p><ul><li>${a("miller", "Miller")} x4</li></ul>`)
    + line("miller", "Miller", ["World", "Monsters"], `<p><strong>Location:</strong> ${a("bakery", "Bakery")}</p><p><strong>Level:</strong> 5</p><p><strong>Total HP:</strong> 1,200</p><p><strong>Items Dropped:</strong></p><ul><li>${a("flour", "Flour")}</li><li>Sugar (Dropped during the 'Second Pie' quest)</li></ul>`)
    + line("the-miller", "Miller", [], "", { to: "miller" }));
  writeFileSync(join(home, "wiki", "pages.json"), JSON.stringify([["http://x/odd-s-quests", ""], ["http://x/far-away", ""], ["http://x/baker-monster", ""]]));
  writeFileSync(join(home, "own", "quests.csv"), `quest_id,name,member,level,once,slot,value,faction_id,faction_rep,gold,xp,requirements,rewards
"71","First Pie","false","1","false","-1","0","0","0","100","0","Flour x3",""
"72","Second Pies","false","1","false","-1","0","0","0","100","0","Sugar x2",""
`);
  writeFileSync(join(home, "own", "monsters-by-map.csv"), `map,monster\n"bakery","Miller"\n"oven","Baker"\n`);
});
afterAll(() => rmSync(home, { recursive: true }));

test("pages become linked records, and only changed pages are read again", async () => {
  const first = await run();
  expect(first.out).toContain("4 pages looked at, 4 read");
  expect(first.code).toBe(0);
  expect((await run()).out).toContain("4 pages looked at, 0 read");

  // The finished file opens read only, with no other files beside it.
  const rows = look((l) => l.all(`select q.name, n.name need, n.count, m.page monster, f.how, i.id from quest q join quest_need n on n.quest = q.id
    left join need_from f on f.need = n.id left join monster m on m.id = f.monster left join quest_id i on i.quest = q.id and i.sure = 1 order by q.n`));
  expect(rows).toEqual([
    { name: "First Pie", need: "Flour", count: 3, monster: "miller", how: "told", id: 71 },
    { name: "Second Pie", need: "Sugar", count: 2, monster: "miller", how: "listed", id: 72 },
  ]);
  // Our "Second Pies" is one letter off, and asks and pays the same.
  expect(look((l) => l.one("select why from quest_id where id = 72"))).toEqual({ why: "near name, same needs and pay" });
  // A thing without a page of its own is found by its name.
  expect(look((l) => l.ways("sugar", null)).drops).toMatchObject([{ monster: "miller" }]);
  expect(look((l) => l.all("select before, sure from quest_after"))).toEqual([{ before: look((l) => l.one("select id from quest where n = 0"))!.id, sure: 1 }]);
  expect(look((l) => l.one("select note, kind from page where slug = 'far-away'"))).toEqual({ note: "not read yet", kind: null });

  appendFileSync(raw, quests(4));
  expect((await run()).out).toContain("5 pages looked at, 1 read");
  expect(look((l) => l.all("select count from quest_need where name = 'Flour'"))).toEqual([{ count: 4 }]);
});

test("search forgives typos and knows a page's other names", () => {
  const top = (words: string) => look((l) => l.find(words))[0]?.name;
  expect(top("FIRST pie")).toBe("First Pie");
  expect(top("mller")).toBe("Miller");
  expect(top("the-miller")).toBe("Miller");
  expect(top("zzqqxx")).toBeUndefined();
});

test("a page we have not read is said to be unread, never swapped for another", async () => {
  const ask = async (...words: string[]) => new Response(Bun.spawn(["bun", join(import.meta.dir, "aqw.ts"), ...words], { env: { ...process.env, AQW_DB: db }, stdout: "pipe" }).stdout).text();
  const told = await ask("where", "Baker");
  expect(told).toContain("haven't read it yet");
  expect(told).toContain("/join oven");
  expect(await ask("where", "Miller")).toContain("/join bakery");
});

test("a renamed page read under its old name is one more name for the page, not a second page", async () => {
  const before = look((l) => l.facts());
  // The crawler gets the whole new page under the old name.
  const miller = readFileSync(raw, "utf8").split("\n").map((l) => l && JSON.parse(l)).find((r) => r.p === "miller");
  appendFileSync(raw, JSON.stringify({ ...miller, p: "old-grinder" }) + "\n");
  expect((await run()).code).toBe(0);
  const after = look((l) => l.facts());
  expect(after).toMatchObject({ pages: before.pages, pagesRead: before.pagesRead, records: before.records, noRecord: before.noRecord, oldNames: before.oldNames + 1 });
  expect(look((l) => l.all("select page from monster where page in ('miller', 'old-grinder')"))).toEqual([{ page: "miller" }]);
  expect(look((l) => l.all("select slug from alias where key = 'old grinder' or key = 'oldgrinder'"))).toEqual([{ slug: "miller" }]);
});

test("an item's card data links its shops, quests and monsters, and follows moved pages", async () => {
  appendFileSync(raw, line("sugar", "Sugar", ["Items", "Misc. Items"],
    `<p><strong>Location:</strong> ${a("bakery", "Bakery")}<br><strong>Price:</strong> N/A (Dropped by ${a("the-miller", "Miller")})<br><strong>Sellback:</strong> 0 Gold<br><strong>Description:</strong> Sweet.</p>`));
  expect((await run()).code).toBe(0);
  const [sugar] = look((l) => l.item("sugar"));
  expect(sugar).toMatchObject({ about: "Sweet.", costs: [], skills: [] });
  expect(sugar.ways.find((w: { how: string }) => w.how === "drop")).toMatchObject({ slug: "miller", kind: "monster" });
});

test("the reader can't write", () => {
  expect(() => look((l) => l.all("delete from page"))).toThrow();
});

test("the dictionary carries its credit, joins double meanings and cuts long ones", () => {
  const w = (short: string | null, term: string, meaning: string | null = null) => ({ short, term, meaning, section: "Odd", read_at: "2026-01-02T00:00:00Z" });
  const d = dictionary([w("OW", "Odd Wheel"), w("OW", "Odd Wand"), w("OC", "Odd Coins", `Money of the odd, used in every odd shop there is. ${"More words. ".repeat(40)}`)]);
  expect(d).toContain("CC BY-SA 3.0");
  expect(d).toContain("- **OW**: Odd Wheel; or Odd Wand\n");
  const coins = d.split("\n").find((l) => l.startsWith("- **Odd Coins** (OC): Money"))!;
  expect(coins.length).toBeLessThan(240);
  expect(coins.endsWith(".")).toBe(true);
});
