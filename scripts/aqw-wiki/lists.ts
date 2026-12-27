// The quest and item lists that ship inside the app, for people who have none of their own.
//   AQW_DB=<aqw.sqlite> bun scripts/aqw-wiki/lists.ts [--out <file>] [--folder <dir>]
// What a quest asks for and gives, what a monster drops, and what a shop sells come from the AQW
// Wiki (CC BY-SA 3.0). The game's own numbers (IDs, story steps, ranks, stack sizes, amounts) and
// the game's spelling of a name come from our reference lists. A quest the wiki does not have is
// kept only when a story or a reputation needs it, as the game records it. The game also wins where
// the two disagree on what a quest asks for: a name one letter off is an item no bot ever finds.
// No script is named anywhere in these lists.
import { Database } from "bun:sqlite";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { key } from "./store";

type Row = Record<string, any>;
type Lists = Record<"quests.csv" | "items.csv" | "monsters-by-map.csv" | "drops-from-scripts.csv" | "shops.csv", string[][]>;

const NO_FACTION = 1;
const flag = (v: unknown) => (v ? "true" : "false");
/** "Pie x2; Hat x1" as names and counts. */
const counts = (s: string | null) => (s ?? "").split("; ").filter(Boolean).map((p) => {
  const m = p.match(/^(.*) x(\d+)$/);
  return m ? { name: m[1], count: Number(m[2]) } : { name: p, count: 1 };
});
/** The wiki's page title without what the wiki adds to tell pages apart. */
export const plain = (name: string) => name.replace(/\s*\((?:\d+|Temp|Misc|Item|Monster|NPC|Location|Class|Armor|AC|Non-AC|Legend|Non-Legend|Rare|Quest Item|Sword|Mace|Dagger|Staff|Axe|Bow|Gun|Polearm|Gauntlet|Wand|Cape|Helm|Pet|House Item)\)\s*$/i, "").trim();

export function lists(db: Database): { lists: Lists; report: Record<string, number> } {
  const all = (sql: string) => db.query(sql).all() as Row[];
  const report = { quests: 0, fromWiki: 0, notOnWiki: 0, corrected: 0, leftOut: 0, items: 0, drops: 0, monsters: 0, shops: 0 };

  // How the game spells a name, by the name without case and marks. Two spellings: keep the wiki's.
  const spelled = new Map<string, Set<string>>();
  const learn = (name: string) => { const k = key(name); if (k) spelled.set(k, (spelled.get(k) ?? new Set()).add(name)); };
  const ownItems = all("select * from own_item order by id"), ownQuests = all("select * from own_quest order by id");
  for (const i of ownItems) learn(i.name);
  const game = (name: string) => { const s = spelled.get(key(plain(name))) ?? spelled.get(key(name)); return s?.size === 1 ? [...s][0] : plain(name); };

  const needs = Map.groupBy(all("select quest, name, count from quest_need order by quest, n"), (r) => r.quest);
  const rewards = Map.groupBy(all("select quest, name, count from quest_reward"), (r) => r.quest);
  const wiki = new Map<number, Row>();
  for (const r of all("select i.id own, q.id, q.name, q.member, q.level from quest_id i join quest q on q.id = i.quest where i.sure = 1 order by i.id, q.id")) {
    // Of a quest shown on two pages, the one that says more.
    const old = wiki.get(r.own), says = (x: Row) => (needs.get(x.id)?.length ?? 0) + (rewards.get(x.id)?.length ?? 0);
    if (!old || says(r) > says(old)) wiki.set(r.own, r);
  }

  const known = new Set<string>(), quests: string[][] = [];
  for (const o of ownQuests) {
    const w = wiki.get(o.id);
    if (!w && o.slot < 0 && o.faction_id <= NO_FACTION) { report.leftOut++; continue; }
    // The wiki says which things; the game's number wins where both know the thing.
    const part = (told: Row[] | undefined, own: string | null, strict: boolean) => {
      const mine = new Map(counts(own).map((c) => [key(c.name), c.count]));
      const seen = new Set<string>();
      const agree = told?.length && told.every((t) => mine.has(key(game(t.name)))) && mine.size === new Set(told.map((t) => key(game(t.name)))).size;
      if (!told || (strict && !agree && mine.size)) {
        if (told && strict) report.corrected++;
        for (const k of mine.keys()) known.add(k);
        return own ?? "";
      }
      return (told ?? []).flatMap((t) => {
        const name = game(t.name), k = key(name);
        if (!k || name.includes("; ") || seen.has(k)) return [];
        seen.add(k); known.add(k);
        return [`${name} x${mine.get(k) ?? t.count ?? 1}`];
      }).join("; ");
    };
    quests.push([String(o.id), key(w?.name ?? "") === key(o.name) || !w ? o.name : w.name, flag(o.member || w?.member), String(Math.max(o.level ?? 0, w?.level ?? 0)), flag(o.once),
      String(o.slot), String(o.value), String(o.faction_id), String(o.faction_rep), part(w ? needs.get(w.id) ?? [] : undefined, o.asks, true), part(w ? rewards.get(w.id) ?? [] : undefined, o.gives, false)]);
    if (w) report.fromWiki++; else report.notOnWiki++;
  }
  report.quests = quests.length;

  // What a monster leaves, on each map its version stands on. Nothing that is gone for good.
  const joined = "join place pl on pl.page = l.slug and pl.join_name is not null";
  const drops = new Map<string, string[]>(), monsters = new Map<string, string[]>();
  for (const r of all(`select distinct lower(pl.join_name) map, p.title monster, d.name item, d.temp from monster_drop d join monster m on m.id = d.monster
    join page p on p.slug = m.page join monster_place l on l.monster = m.id ${joined} where d.gone is null order by 1, 2, 3`)) {
    const row = [r.map, plain(r.monster), game(r.item)];
    // A quest item the game record lacks would be looked for in the wrong bag. "(Click here" is page text.
    const half = row[2].split("(").length !== row[2].split(")").length;
    if (row.every(Boolean) && !half && !/\n|\((?:Click|Dropped|Used|Excluding)/i.test(row[2]) && !(r.temp && !spelled.has(key(row[2])))) { drops.set(row.map((x) => key(x)).join("\u0001"), row); known.add(key(row[2])); }
  }
  for (const r of all(`select distinct lower(pl.join_name) map, p.title monster from monster m join page p on p.slug = m.page join monster_place l on l.monster = m.id ${joined}
    union select distinct lower(pl.join_name), h.name from place_has h join place pl on pl.page = h.page and pl.join_name is not null where h.what = 'monster' order by 1, 2`)) {
    const row = [r.map, plain(r.monster)];
    if (row.every(Boolean)) monsters.set(row.map((x) => key(x)).join("\u0001"), row);
  }

  const shops = all(`select s.id, p.slug, p.title from shop_id s join page p on p.slug = s.page where s.sure = 1 order by s.id`).map((s) => {
    const maps = all(`select distinct lower(pl.join_name) map from shop_place l ${joined} where l.page = '${s.slug.replaceAll("'", "''")}' order by 1`).map((m) => m.map);
    const sold = [...new Set(all(`select name from ware where page = '${s.slug.replaceAll("'", "''")}' order by id`).map((w) => game(w.name)).filter((n) => n && !n.includes(";")))];
    for (const n of sold) known.add(key(n));
    return [String(s.id), maps.join("; "), sold.join("; "), ""];
  });

  // The items any of the above names, plus every class.
  const items = ownItems.filter((i) => known.has(key(i.name)) || i.type === "Class")
    .map((i) => [String(i.id), i.name, i.type, i.member ? "1" : "0", i.ac ? "1" : "0", i.temp ? "1" : "0", i.max_stack ? String(i.max_stack) : ""]);
  Object.assign(report, { items: items.length, drops: drops.size, monsters: monsters.size, shops: shops.length });

  return {
    report,
    lists: {
      "quests.csv": [["quest_id", "name", "member", "level", "once", "slot", "value", "faction_id", "faction_rep", "requirements", "rewards"], ...quests],
      "items.csv": [["item_id", "name", "type", "member", "ac", "temp", "max_stack"], ...items],
      "monsters-by-map.csv": [["map", "monster"], ...monsters.values()],
      "drops-from-scripts.csv": [["map", "monster", "item_or_objective"], ...drops.values()],
      "shops.csv": [["shop_id", "maps", "items_seen", "example_source"], ...shops],
    },
  };
}

export const csv = (rows: string[][]) => rows.map((r) => r.map((f) => (/[",\r\n]/.test(f) ? `"${f.replaceAll('"', '""')}"` : f)).join(",")).join("\n") + "\n";
/** One gzip stream: "=name" lines, each followed by that list. No field starts a line with "=". */
export const pack = (all: Lists) => gzipSync(Object.entries(all).map(([name, rows]) => {
  const text = csv(rows);
  if (/^=/m.test(text)) throw new Error(`${name} has a line that starts with "="`);
  return `=${name}\n${text}`;
}).join(""), { level: 9 });

if (import.meta.main) {
  const path = process.env.AQW_DB;
  if (!path) throw new Error("set AQW_DB to the encyclopedia database");
  const arg = (n: string) => { const i = process.argv.indexOf(n); return i < 0 ? undefined : process.argv[i + 1]; };
  const db = new Database(path, { readonly: true });
  const made = lists(db);
  db.close();
  const folder = arg("--folder");
  if (folder) { mkdirSync(folder, { recursive: true }); for (const [n, rows] of Object.entries(made.lists)) writeFileSync(join(folder, n), csv(rows)); }
  const bytes = pack(made.lists);
  writeFileSync(arg("--out") ?? join(import.meta.dir, "../../bot/data/lists.gz"), bytes);
  console.log(JSON.stringify({ ...made.report, bytes: bytes.length }));
}
