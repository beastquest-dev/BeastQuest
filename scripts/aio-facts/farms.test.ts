import { Database } from "bun:sqlite";
import { expect, test } from "bun:test";
import { rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { create } from "../aqw-wiki/store";
import { finish } from "../aqw-wiki/join";
import { json } from "./build";
import { farms, type Giver, type Lists } from "./farms";
import { hitPoints, wikiDrops, wikiFacts, type Source, type WikiFacts } from "./wiki-facts";
import { parseGiver, parseMonster, parsePlace } from "./parse";

const quest = (quest_id: string, name: string, more = {}) =>
  ({ quest_id, name, member: "false", level: "0", once: "false", faction_id: "7", faction_rep: "0", requirements: "", ...more });
const lists: Lists = {
  quests: [
    quest("1", "Knead", { requirements: "Dough x3" }),
    quest("2", "Bake", { requirements: "Loaf x2", faction_rep: "3600", level: "10" }),
    quest("3", "First Day", { requirements: "Dough x1", once: "true" }),
    quest("4", "Knead", { faction_id: "9", requirements: "Clay x9" }),
    quest("5", "Sweep", { requirements: "Dust x1" }),
  ],
  items: ["Dough", "Loaf", "Dust"].map((name) => ({ name, temp: "1" })),
  drops: [{ map: "mill", monster: "Miller", item_or_objective: "Dough" }],
  monsters: [{ map: "oven", monster: "Bun" }, { map: "cave", monster: "Bun" }, { map: "mill", monster: "Miller" }],
};
const wiki = (name: string, more = {}) => ({ name, from: "Cook", rep: 100, daily: false, memberOnly: false, rare: false, seasonal: false, ...more });
const bakers = { name: "Bakers Faction", url: "https://w/bakers", read: "2026-01-01", quests: [wiki("Knead"), wiki("Bake", { rep: 300 }), wiki("First Day"), wiki("Sweep"), wiki("Gone", { rare: true })] };

const page = `<div><p><strong>Quest Location:</strong> <a href="/oven">Hot Oven</a></p>
<div><ul><li><a href="javascript:;"><em>Bake</em></a></li><li><a href="javascript:;"><em>Sweep</em></a></li></ul>
<div><div><p><strong>Requirements:</strong> Rank 3 Bakers.</p><p><strong>Items Required:</strong></p><ul><li>Loaf x2<ul><li>Dropped by:<ul><li><a href="/bun">Bun (3)</a></li></ul></li></ul></li></ul>
<p><strong>Rewards:</strong></p><ul><li>300 Rep : <a href="/bakers">Bakers</a></li></ul></div>
<div><p><strong>Items Required:</strong></p><ul><li>Dust<ul><li>Click on the floor</li></ul></li></ul><p><strong>Rewards:</strong></p><ul><li>100 Rep : Bakers</li></ul></div></div></div></div>`;
const saved = { url: "https://w/cook", name: "Cook", read: "2026-02-02", html: page };
const givers: Giver[] = [{ url: saved.url, read: saved.read, asks: parseGiver(saved) }];
const places = [{ name: "Hot Oven", ...parsePlace({ ...saved, html: "<p>Type <em>/join oven</em></p>" }) }];
const named = (table: ReturnType<typeof farms>, name: string) => table[0].farms.find((f) => f.name === name)!;

test("a giver's page gives each quest its items and who drops them", () => {
  expect(givers[0].asks.map((a) => [a.name, a.where, a.items])).toEqual([
    ["Bake", ["Hot Oven"], [{ name: "Loaf", count: 2, droppedBy: ["Bun (3)"], other: null }]],
    ["Sweep", ["Hot Oven"], [{ name: "Dust", count: 1, droppedBy: [], other: "Click on the floor" }]],
  ]);
});

test("our lists alone give a whole farm, with the quest of this reputation and not its namesake", () => {
  const table = farms([bakers], lists);
  expect(table[0]).toMatchObject({ name: "Bakers", id: 7, missing: [] });
  expect(named(table, "Knead")).toMatchObject({ quest: 1, rank: 1, points: 100, missing: [], steps: [{ map: "mill", monsters: ["Miller"], item: "Dough", count: 3, temp: true }] });
});

test("the giver's place decides which of two monsters of one name is meant", () => {
  expect(named(farms([bakers], lists, givers, places), "Bake")).toMatchObject({
    quest: 2, rank: 3, level: 10, page: "https://w/cook", read: "2026-02-02", missing: [], steps: [{ map: "oven", monsters: ["Bun"] }],
  });
  expect(named(farms([bakers], lists, givers), "Bake").missing).toEqual(["the map where Bun (3) drops Loaf"]);
});

test("a monster our lists don't settle is placed by its own page, or by the page of a place", () => {
  const own = { name: "Bun (3)", places: parseMonster({ ...saved, html: '<p><strong>Location:</strong> <a href="/pit">Pit</a><br><strong>Level:</strong> 3</p>' }) };
  expect(own.places).toEqual(["Pit"]);
  const pit = { name: "Pit", ...parsePlace({ ...saved, html: '<p><strong>Monsters:</strong></p><ul><li><a href="/bun">Bun (3)</a> x5</li></ul><p><strong>Notes:</strong> <em>/join flourpit</em></p>' }) };
  expect(pit).toEqual({ name: "Pit", joins: ["flourpit"], monsters: ["Bun (3)"] });
  const whole = { missing: [], steps: [{ map: "flourpit", monsters: ["Bun"] }] };
  expect(named(farms([bakers], lists, givers, [pit]), "Bake")).toMatchObject(whole);
  expect(named(farms([bakers], lists, givers, [{ ...pit, monsters: [] }], [own]), "Bake")).toMatchObject(whole);
  expect(named(farms([bakers], lists, givers, [], [own]), "Bake").missing).toHaveLength(1);
});

test("the wiki's level and version marks are not part of a monster's name, nor stray spaces of a quest's", () => {
  const page = { ...saved, html: saved.html.replace("Bun (3)", "Miller (Level 15 (3))") };
  const marked = [{ url: page.url, read: page.read, asks: parseGiver(page) }];
  const spaced = { ...lists, quests: lists.quests.map((q) => ({ ...q, name: q.name + " " })) };
  expect(named(farms([bakers], spaced, marked), "Bake")).toMatchObject({ missing: [], steps: [{ map: "mill", monsters: ["Miller"] }] });
});

test("a colon after a quest's name, a stack note and a coded & are not part of the names", () => {
  const colon = { ...bakers, quests: [wiki("Knead:"), wiki("Bake:", { rep: 300 })] };
  const page = { ...saved, html: saved.html.replace("Loaf x2", "Loaf x2 (Stacks up to 12)") };
  expect(page.html).not.toBe(saved.html);
  const table = farms([colon], lists, [{ url: page.url, read: page.read, asks: parseGiver(page) }], places);
  expect(named(table, "Knead")).toMatchObject({ quest: 1, missing: [] });
  expect(named(table, "Bake")).toMatchObject({ quest: 2, missing: [], steps: [{ item: "Loaf", count: 2 }] });
  const coded = { ...lists, quests: [quest("1", "Knead", { requirements: "Salt &amp; Dough x3" })] };
  expect(named(farms([colon], coded), "Knead").steps).toMatchObject([{ item: "Salt & Dough", count: 3 }]);
});
test("an item with a comma in its name is not a whole farm", () => {
  const comma = { ...lists, quests: [quest("1", "Knead", { requirements: "Dough, Salt x3" })] };
  expect(named(farms([bakers], comma), "Knead").missing).toContain("a chain line can't hold Dough, Salt: its name has a comma");
});
test("a quest done once or gone is left out, and one without a monster says so", () => {
  const table = farms([bakers], lists, givers, places);
  expect(table[0].farms.map((f) => f.name)).toEqual(["Knead", "Bake", "Sweep"]);
  expect(named(table, "Sweep").missing).toEqual(["Dust is not dropped by a monster"]);
});

test("a reputation with no whole farm stays and says why", () => {
  const [only] = farms([{ ...bakers, quests: [wiki("Sweep")] }], lists);
  expect(only.farms).toHaveLength(1);
  expect(only.missing).toHaveLength(1);
});

test("the same pages give the same file", () => {
  const make = () => json("reputations", farms([bakers], lists, givers, places));
  expect(make()).toBe(make());
});

test("a farm whose item shares its name with another quest's takes its own page's monster", () => {
  const two: Lists = {
    ...lists,
    quests: [...lists.quests, quest("8", "Bread Line", { faction_id: "9", requirements: "Loaf x5" })],
    items: [{ item_id: "10", name: "Loaf", temp: "1" }, { item_id: "20", name: "Loaf", temp: "1" }],
    drops: [{ map: "mill", monster: "Miller", item_or_objective: "Loaf" }],
    monsters: [{ map: "oven", monster: "Bun" }, { map: "mill", monster: "Miller" }],
  };
  const from = (all: Lists) => named(farms([bakers], all, givers), "Bake").steps[0];
  expect(from(two)).toMatchObject({ map: "oven", monsters: ["Bun"] });
  expect(from({ ...two, items: two.items.slice(1) })).toMatchObject({ map: "mill", monsters: ["Miller"] });
});

const facts = (more: Partial<WikiFacts> = {}, dust: Partial<Source>[] = []) => new Map<number, WikiFacts>([[5, {
  gone: null, once: false, every: null, member: false,
  from: new Map([["dust", dust.map((s) => ({ map: "cave", monster: "Bun", hp: 900, stars: 1, many: 1, guess: false, ...s }))]]), ...more,
}]]);
const sweep = (wiki: Map<number, WikiFacts>, all = lists) => named(farms([bakers], all, [], [], [], [], wiki), "Sweep");

test("the wiki places an item nothing else places, on the map with the weakest monster", () => {
  expect(sweep(facts({}, [{ map: "cave", hp: 900 }, { map: "oven", hp: 100 }]))).toMatchObject({ missing: [], steps: [{ map: "oven", monsters: ["Bun"], temp: true }] });
  expect(sweep(facts({}, [{ map: "cave", many: 2 }, { map: "oven", many: 9 }])).steps[0].map).toBe("oven");
  // Our lists don't meet the monster there, so the map name may be wrong.
  expect(sweep(facts({}, [{ map: "nowhere" }])).missing).toEqual(["where Dust comes from"]);
});

test("where many monsters share a name, the very one the wiki names decides the map", () => {
  const loaf = (s: Partial<Source>) => new Map([[2, { gone: null, once: false, every: null, member: false, from: new Map([["loaf", [{ map: "mill", monster: "Bun", hp: 900, stars: 1, many: 1, guess: false, ...s }]]]) }]]) as Map<number, WikiFacts>;
  const one = { ...lists, monsters: lists.monsters.filter((m) => m.map !== "cave") };
  const from = (wiki: Map<number, WikiFacts>, all = one) => named(farms([bakers], all, givers, [], [], [], wiki), "Bake");
  // The page's link says only "Bun", which our lists meet in the oven only.
  expect(from(new Map()).steps[0].map).toBe("oven");
  // Our monster list may lack the right one on a map it knows.
  expect(from(loaf({}))).toMatchObject({ steps: [{ map: "mill", monsters: ["Bun"] }] });
  expect(from(loaf({ guess: true })).steps[0].map).not.toBe("mill");
  expect(from(loaf({ map: "nowhere" })).steps[0].map).not.toBe("nowhere");
  // Our own drop list stays right about its own map.
  const own = { ...one, drops: [...lists.drops, { map: "oven", monster: "Bun", item_or_objective: "Loaf" }] };
  expect(from(loaf({}), own).steps[0].map).toBe("oven");
});

test("a place that is only a guess is kept as one, and the farm is not whole", () => {
  expect(sweep(facts({}, [{ guess: true }]))).toMatchObject({ missing: ["whether Bun drops Dust"], steps: [{ map: "cave", guess: "whether Bun drops Dust" }] });
  const boss = "whether Bun can be beaten without a group";
  expect(sweep(facts({}, [{ hp: 60000, stars: 4 }]))).toMatchObject({ missing: [boss], steps: [{ guess: boss }] });
  expect(sweep(facts({}, [{ hp: 60000, stars: 4 }, { hp: 50000, stars: 5 }, { map: "oven" }])).missing).toEqual([boss]);
  expect(sweep(facts({}, [{ hp: 60000, stars: 2 }])).missing).toEqual([]);
});

test("an Ultra is a boss for a group, unless the plain monster drops it too", () => {
  const drop = (monster: string) => ({ map: "cave", monster, item_or_objective: "Dust" });
  const from = (...names: string[]) => sweep(new Map(), { ...lists, drops: names.map(drop) });
  expect(from("Ultra Bun").missing).toEqual(["whether Ultra Bun can be beaten without a group"]);
  expect(from("Ultra Bun", "Bun")).toMatchObject({ missing: [], steps: [{ monsters: ["Bun"] }] });
  // So is any monster with 200,000 hit points or more, on the map where it has them.
  const huge = (hp: Record<string, number>, ...names: string[]) => named(farms([bakers], { ...lists, drops: names.map(drop) }, [], [], [], [], new Map(), new Map(Object.entries(hp))), "Sweep");
  expect(huge({ "cave|bun": 200_000 }, "Bun").missing).toEqual(["whether Bun (200,000 HP) can be beaten without a group"]);
  expect(huge({ "cave|bun": 199_999 }, "Bun").missing).toEqual([]);
  expect(huge({ "oven|bun": 600_000 }, "Bun").missing).toEqual([]);
  expect(huge({ "cave|loaf king": 600_000 }, "Bun", "Loaf King")).toMatchObject({ missing: [], steps: [{ monsters: ["Bun"] }] });
});

test("the wiki takes out quests that are gone, and says what it is not sure of", () => {
  const dust = [{}];
  for (const gone of ["rare", "pseudo"] as const) expect(sweep(facts({ gone }, dust))).toBeUndefined();
  expect(sweep(facts({ gone: "unclear" }, dust)).missing).toEqual(["whether the quest is still there: its wiki pages disagree"]);
  expect(sweep(facts({ once: true }, dust)).missing).toEqual(["whether it can be done again: the wiki says only once"]);
  expect(sweep(facts({ gone: "seasonal", every: "day" }, dust))).toMatchObject({ seasonal: true, daily: true, missing: [] });
  for (const every of ["week", "month"] as const) expect(sweep(facts({ every }, dust)).daily).toBe(true);
  expect(sweep(facts({}, dust)).daily).toBe(false);
  expect(sweep(facts({ member: true }, dust)).member).toBeNull();
});

test("the wiki database gives a quest its drops, without what is gone or closed", () => {
  const file = join(tmpdir(), `wiki-facts-${process.pid}.sqlite`);
  const db = create(file);
  finish(db, { quests: [], items: [], shops: [], monsters: [] } as never);
  db.exec(`
    insert into page(slug, kind, title, tags) values ('sweeping', 'quests', 'Sweeping', '[]'), ('bun-1', 'monster', 'Bun (Monster) (1)', '[]'),
      ('cave', 'place', 'Cave', '[]'), ('fair', 'place', 'Fair', '["seasonal"]'), ('den', 'place', 'Den', '[]');
    insert into quest(id, page, n, name, once, member, gone, every) values (1, 'sweeping', 0, 'Sweep', 0, 1, null, 'day'), (2, 'sweeping', 1, 'Sweep', 1, 0, 'rare', 'day'), (3, 'sweeping', 2, 'Mop', 0, 0, null, null);
    insert into quest_id(quest, id, sure, why) values (1, 5, 1, ''), (2, 5, 1, ''), (3, 6, 0, '');
    insert into quest_need(id, quest, n, name, count) values (1, 1, 0, 'Dust', 1), (2, 1, 1, 'Ash', 1);
    insert into monster(id, page, version, hp, difficulty) values (1, 'bun-1', '', 700, '2 stars');
    insert into monster_drop(id, monster, name, gone) values (1, 1, 'Dust', null), (2, 1, 'Ash', 'rare');
    insert into place(page, join_name) values ('cave', 'Cave'), ('fair', 'fair'), ('den', 'den');
    insert into monster_place(monster, slug, name) values (1, 'cave', 'Cave'), (1, 'den', 'Den');
    insert into place_access(page, text, need) values ('den', 'Must be a Baker', 1);
    insert into place_has(page, what, name, slug, count) values ('cave', 'monster', 'Bun', 'bun-1', 6);
    insert into need_from(need, monster, slug, place, how) values (1, 1, 'bun-1', 'cave', 'told'), (1, 1, 'bun-1', 'fair', 'told'), (1, 1, 'bun-1', 'den', 'told'), (2, 1, 'bun-1', 'cave', 'told');`);
  db.exec("update page set read_at = '2026-01-02T03:04:05Z'");
  db.close();
  const drop = { quest: 5, item: "Dust", map: "cave", monster: "Bun", hp: 700, url: "https://aqwwiki.wikidot.com/sweeping", read: "2026-01-02" };
  expect(wikiDrops(file)).toEqual([drop]);
  const known = wikiFacts(file), hp = hitPoints(file);
  const strong = new Database(file);
  strong.exec("update monster set hp = 200000");
  strong.close();
  expect(wikiDrops(file)).toEqual([]);
  rmSync(file);
  expect(hp.get("cave|bun")).toBe(700);
  expect([...known.keys()]).toEqual([5]); // 6 is only a guess
  expect(known.get(5)).toEqual({ gone: "unclear", once: false, every: "day", member: false,
    from: new Map([["dust", [{ map: "cave", monster: "Bun", hp: 700, stars: 2, many: 6, guess: false }]]]) });
});
