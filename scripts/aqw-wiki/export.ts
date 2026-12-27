// AQW_DB must point to the read-only encyclopedia beside raw/. No descriptions or free-text notes.
import { Database } from "bun:sqlite";
import { gzipSync } from "node:zlib";
import { savedPages } from "./raw";
import { inventoryRank, kindOf, readThing } from "./read";

const path = process.env.AQW_DB!;
const db = new Database(path, { readonly: true });
type Card = { name: string; kind: string; page: string; [key: string]: any };
const pages = new Map<string, Card>(), quests = new Map<number, Card>();
const key = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");
const rows = (sql: string) => db.query(sql).iterate() as Iterable<any>;
function add(c: Card | undefined, field: string, fact: string) {
  if (!c || !fact || (fact.length > 100 && field !== "questCosts" && field !== "sells") || /\b(?:will only|must have|click on|you can|this item|only available)\b/i.test(fact)) return;
  const list = c[field] ??= [];
  if (!list.includes(fact)) list.push(fact);
}
const marks = (tags: string[]) => tags.filter(t => ["rare", "seasonal", "legend", "ac", "pseudo-rare"].includes(t)).map(t => t === "legend" ? "member" : t);
for (const p of rows("select slug,title,kind,tags from page where kind in ('item','class','monster','shop','place') order by slug")) {
  pages.set(p.slug, { name: p.title, kind: p.kind === "place" ? "map" : p.kind, page: p.slug, marks: marks(JSON.parse(p.tags || "[]")) });
}
// Also works against the snapshot before the reader learned about trail-less shop items and damage lists.
const extra = await savedPages(path, new Set([...rows("select slug from page where note like 'a kind%' or trail='Weapon Damage Chart'")].map(p => p.slug)));
for (const p of extra.values()) {
  if (kindOf(p) === "item") {
    const c = { name: p.t, kind: "item", page: p.p, marks: marks(p.g) };
    pages.set(p.p, c);
    for (const i of readThing(p)) {
      for (const w of i.ways) for (const l of w.links) add(c, "sources", l.text);
      for (const x of i.costs) add(c, "needs", x.name + " x" + x.count);
    }
  }
  if (p.b.includes("Weapon Damage Chart")) for (const m of p.h.matchAll(/href="\/([\w-]+)"/g)) add(pages.get(m[1]), "damage", p.t);
}
for (const r of rows("select page,join_name from place where join_name is not null")) pages.get(r.page)!.join = r.join_name;
const mapName = (slug: string) => pages.get(slug)?.kind === "map" ? (pages.get(slug)!.join || pages.get(slug)!.name) : undefined;
const at = (slug: string, name: string) => pages.get(slug)?.join || name;
const qty = (r: any) => r.name + (r.count != null ? " x" + r.count : "");
for (const q of rows("select id,name,page,gone,once,every,member,level from quest")) {
  quests.set(q.id, {
    name: q.name, page: q.page, kind: "quest", marks: [q.gone, q.member && "member"].filter(Boolean),
    level: q.level || undefined, repeat: q.once ? "once" : q.every || undefined
  });
}
for (const r of rows("select quest,id from quest_id where sure=1")) add(quests.get(r.quest), "ids", String(r.id));
for (const r of rows("select quest,name from quest_after where sure=1")) add(quests.get(r.quest), "after", r.name);
for (const r of rows("select quest,text,rank from quest_rule where kind='rank' and text!='your inventory'")) add(quests.get(r.quest), "ranks", r.text + " " + r.rank);
// Older snapshots read the words after the rank as the name in this reversed form.
for (const r of rows("select quest,text from quest_rule where kind='rule' and text like '% Rank % in your inventory%'")) {
  const rank = inventoryRank(r.text);
  if (rank) add(quests.get(r.quest), "ranks", rank.name + " " + rank.rank);
}
for (const r of rows("select * from quest_place")) add(quests.get(r.quest), "maps", at(r.slug, r.name));
for (const r of rows("select * from quest_giver where slug is not null")) add(quests.get(r.quest), "giver", r.name);
// Some temporary items only have a quest page. Keep each quest's drops separate.
const objectives = new Map<number, Card>();
const unpaged = new Set([...rows("select name from thing where kind='objective'")].map(r => r.name));
for (const r of rows("select * from quest_need order by id")) {
  const q = quests.get(r.quest)!;
  add(q, "needs", qty(r));
  if (unpaged.has(r.name)) objectives.set(r.id, {
    name: r.name, kind: "item", type: "Quest objective", page: q.page, during: q.name
  });
}
for (const r of rows(`select n.id,n.quest,n.name,p.title,f.place from quest_need n join need_from f on n.id=f.need
  join monster m on m.id=f.monster join page p on p.slug=m.page where f.how!='guess' and (f.place is null or exists (select 1 from monster_place l where l.monster=m.id and l.slug=f.place))`)) {
  const objective = objectives.get(r.id);
  add(objective, "dropsFrom", r.title);
  if (r.place) add(objective, "maps", at(r.place, r.place));
  add(quests.get(r.quest), "dropsFrom", r.name + " / " + r.title + (r.place ? " / " + at(r.place, r.place) : ""));
}
for (const r of rows("select * from quest_reward where slug is not null")) {
  const q = quests.get(r.quest)!;
  if (pages.has(r.slug)) add(q, "rewards", qty({ ...r, name: pages.get(r.slug)!.name }));
  const reward = pages.get(r.slug);
  if (reward?.kind === "class" && q.needs) add(reward, "questCosts", q.name + " / " + q.needs.join(", "));
  add(pages.get(r.slug), "quests", q.name);
}
for (const r of rows("select page,type,level from item")) {
  const c = pages.get(r.page)!;
  if (r.type) c.type = r.type;
  if (c.kind === "class" && r.type && r.type !== "Classes") c.kind = "item";
  if (/^\d+$/.test(r.level)) add(c, "levels", r.level);
}
for (const r of rows("select i.page,c.name,c.count from item_cost c join item i on i.id=c.item")) add(pages.get(r.page), "needs", qty(r));
for (const r of rows("select i.page,w.* from item_way w join item i on i.id=w.item where w.name is not null")) {
  const c = pages.get(r.page), source = pages.get(r.slug);
  const field = ({ monster: "dropsFrom", shop: "shops", map: "maps" } as Record<string, string>)[source?.kind ?? ""]
    ?? ({ quest: "quests", drop: "dropsFrom", shop: "shops", place: "maps" } as Record<string, string>)[r.how] ?? "sources";
  add(c, field === "maps" && !mapName(r.slug) ? "locations" : field, at(r.slug, r.name));
  if (r.at_name) add(c, mapName(r.at) ? "maps" : "locations", at(r.at, r.at_name));
}
for (const r of rows("select page,id from shop_id where sure=1")) add(pages.get(r.page), "ids", String(r.id));
for (const r of rows("select slug,id from item_id where sure=1")) add(pages.get(r.slug), "ids", String(r.id));
for (const r of rows("select * from shop_place")) add(pages.get(r.page), mapName(r.slug) ? "maps" : "locations", at(r.slug, r.name));
const costs = new Map<number, string[]>();
for (const r of rows("select * from ware_cost")) {
  if (!costs.has(r.ware)) costs.set(r.ware, []);
  costs.get(r.ware)!.push(qty(r));
}
for (const r of rows("select id,page,name,slug from ware")) {
  const shop = pages.get(r.page)!, item = pages.get(r.slug);
  const cost = costs.get(r.id)?.join(", ");
  add(shop, "sells", r.name + (cost ? " / " + cost : ""));
  add(item, "shops", shop.name);
  for (const map of shop.maps ?? []) add(item, "maps", map);
}
for (const r of rows("select page,level,hp from monster")) {
  if (r.hp || r.level) add(pages.get(r.page), "stats", ("level " + (/^\d+$/.test(r.level) ? r.level : "?") + " / " + (r.hp ?? "?") + " HP"));
}
for (const r of rows("select m.page,l.slug,l.name from monster m join monster_place l on l.monster=m.id")) add(pages.get(r.page), "maps", at(r.slug, r.name));
for (const r of rows("select * from place_has where what in ('monster','shop','npc')")) {
  add(pages.get(r.page), r.what + "s", r.name);
  add(pages.get(r.slug), "maps", at(r.page, pages.get(r.page)?.name!));
}
// One monster page can hold several versions, each on its own maps with its own drops. An item that
// only some versions drop lists the maps of those ("dropsAt"): the others never give it.
const versions = new Map<string, number>(), mapsOf = new Map<number, string[]>(), givers = new Map<string, Set<number>>();
for (const r of rows("select page,count(*) n from monster group by page")) versions.set(r.page, r.n);
for (const r of rows("select monster,slug,name from monster_place")) mapsOf.set(r.monster, [...(mapsOf.get(r.monster) ?? []), at(r.slug, r.name)]);
for (const r of rows("select m.id,m.page,d.slug from monster m join monster_drop d on d.monster=m.id where d.slug is not null")) {
  const k = r.page + "/" + r.slug;
  givers.set(k, (givers.get(k) ?? new Set()).add(r.id));
}
for (const r of rows("select m.id,m.page,d.name,d.slug,d.gone from monster m join monster_drop d on d.monster=m.id")) {
  const mon = pages.get(r.page)!, item = pages.get(r.slug);
  const mark = r.gone ? " (" + r.gone + ")" : "";
  const drop = item?.name ?? r.name.replace(/ (?:\((?:Click here|Dropped|Used in)|during the ).*/i, "");
  if (!/^dropped during/i.test(drop)) add(mon, "drops", drop + mark);
  add(item, "dropsFrom", mon.name + mark);
  const ids = [...givers.get(r.page + "/" + r.slug) ?? []];
  const some = ids.length > 0 && ids.length < versions.get(r.page)! && ids.every(id => mapsOf.has(id));
  if (some) for (const map of mapsOf.get(r.id)!) add(item, "dropsAt", mon.name + mark + " / " + map);
  for (const map of (some ? mapsOf.get(r.id) : mon.maps) ?? []) add(item, "maps", map);
}
const cards = [...pages.values(), ...quests.values(), ...objectives.values()].sort((a, b) => a.kind.localeCompare(b.kind, "en") || (!!a.during === !!b.during ? 0 : a.during ? 1 : -1) || a.name.localeCompare(b.name, "en"));
const aliases = new Map<string, Set<Card>>();
function index(name: string, c?: Card) {
  const k = key(name);
  if (!k || !c) return;
  if (!aliases.has(k)) aliases.set(k, new Set());
  aliases.get(k)!.add(c);
}
for (const c of cards) {
  index(c.name, c);
  if (c.join) index(c.join, c);
  if (c.kind === "quest") for (const id of c.ids ?? []) index("quest" + id, c);
}
for (const r of rows(`select a.key,coalesce(s.slug,a.slug) slug from alias a left join shared_name s on a.slug=s.page
 union select p.title,s.slug from shared_name s join page p on p.slug=s.page`)) index(r.key, pages.get(r.slug));
db.close();
// A gzip index followed by independently compressed blocks of newline-delimited cards.
// Offsets are relative to the end of the index so the index can be regenerated independently.
const blocks: Buffer[] = [], refs = new Map<Card, number>();
const positions = Buffer.alloc(4 * (1 + Math.ceil(cards.length / 128)));
positions.writeUInt32LE(positions.length);
let offset = 0;
for (let i = 0; i < cards.length; i += 128) {
  const group = cards.slice(i, i + 128);
  positions.writeUInt32LE(offset + positions.length, 4 + i / 128 * 4);
  const block = gzipSync(group.map(c => {
    const slug = c.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
    return JSON.stringify(slug === c.page ? { ...c, page: undefined } : c);
  }).join("\n"), { level: 9 });
  group.forEach((c, n) => refs.set(c, i + n));
  blocks.push(block);
  offset += block.length;
}
// A single edit changes length by at most one. Only inflate those partitions on a miss.
const groups = Map.groupBy([...aliases.keys()].sort(), k => k.length);
const partitions: Buffer[] = [], ends = [0];
for (let i = 0; i <= Math.max(...groups.keys()); i++) {
  const keys = groups.get(i) ?? [];
  const names = Buffer.alloc(keys.reduce((n, k) => n + aliases.get(k)!.size, 0) * (i + 3));
  let pos = 0;
  for (const k of keys) for (const c of aliases.get(k)!) {
    names.write(k, pos);
    names.writeUIntLE(refs.get(c)!, pos + i, 3);
    pos += i + 3;
  }
  const part = names.length ? gzipSync(names, { level: 9 }) : Buffer.alloc(0);
  partitions.push(part);
  ends.push(ends.at(-1)! + part.length);
}
const size = Buffer.alloc(4 * ends.length);
ends.forEach((end, i) => size.writeUInt32LE(size.length + end, 4 * i));
const bytes = await Bun.write(import.meta.dir + "/../../bot/data/wiki.gzpack", Buffer.concat([size, ...partitions, positions, ...blocks]));
console.log(cards.length, "cards,", aliases.size, "keys,", bytes, "bytes,", ends.at(-1), "index bytes");
