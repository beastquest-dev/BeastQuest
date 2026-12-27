// The last step of a build: what follows from all pages together. Redirects, the order of quests,
// where each needed thing comes from, our own IDs, and the names to search by. Made anew every time.
import type { Database } from "bun:sqlite";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { csvRows } from "../aio-facts/build";
import { like } from "./look";
import { key } from "./store";

const TABLES = `
drop table if exists quest_same; drop table if exists alias; drop table if exists quest_after; drop table if exists need_from; drop table if exists quest_id;
drop table if exists item_id; drop table if exists shop_id; drop table if exists place_seen; drop table if exists thing; drop table if exists words; drop table if exists grams;
drop table if exists own_quest; drop table if exists own_item; drop table if exists own_shop; drop table if exists own_monster;
-- Other names of a page. source: redirect, title or short (a common abbreviation).
create table alias(key text not null, slug text not null, source text, primary key(key, slug)) without rowid;
-- The wiki shows many quests twice, on the giver's page and on the story's. main is the one that stands for them all.
create table quest_same(quest integer primary key, main int not null);
-- The quest that must be done before this one; before is null when it could not be found.
create table quest_after(quest int not null, before int, name text, sure int);
-- The monster that drops a needed thing and the place it stands in. how: told (the quest page says so),
-- listed (the monster's page lists the drop for this quest or this item), guess (only the name agrees).
create table need_from(need int not null, monster int, slug text, place text, how text, here int);
-- Our own IDs. sure is 1 when the name is one of a kind or what the quest asks for agrees, 0 when it is a guess.
create table own_quest(id int primary key, name text, key text, member int, level int, once int, slot int, value int, faction_id int, faction_rep int, gold int, exp int, asks text, gives text);
create table own_item(id int primary key, name text, key text, type text, member int, ac int, temp int, max_stack int);
create table own_shop(id int primary key, maps text, items text);
create table own_monster(map text, monster text, key text);
create table quest_id(quest int not null, id int not null, sure int, why text);
create table item_id(slug text not null, id int not null, sure int);
-- The map a place's /join name opens, when we have seen it. agree is how many of its monsters we saw there.
create table place_seen(page text not null, map text not null, agree int);
create table shop_id(page text not null, id int not null, sure int, agree int);
-- Everything that can be asked for by name. ref is the row in its own table (quest, monster); null for a page.
create table thing(id integer primary key, kind text, name text, key text, slug text, ref int, weight int);
create index thing_slug on thing(slug);
`;

const readCsv = async (folder: string, f: string) => (existsSync(join(folder, f)) ? csvRows(await Bun.file(join(folder, f)).text()) : []);
export type Own = Record<"quests" | "items" | "shops" | "monsters", Record<string, string>[]>;
export async function ownData(folder: string): Promise<Own> {
  const [quests, items, shops, monsters] = await Promise.all(["quests.csv", "items.csv", "shops.csv", "monsters-by-map.csv"].map((f) => readCsv(folder, f)));
  return { quests, items, shops, monsters };
}

const yes = (s: string) => Number(s === "true" || s === "1");
/** "Pie x2; Hat" as the sorted names, without their counts. */
const names = (s: string) => s.split(";").map((x) => key(x.replace(/ x[\d,]+\s*$/, ""))).filter(Boolean).sort();
const page = (s: string | null) => (s ?? "").replace(/\s*\((AC|Legend|Rare|Temp|Misc|Item|Monster|NPC|Location|Class|Armor|Sword|Cape|Helm|Pet|Non-AC|\d+|[^()]*(?:Shop|Merge))\)/gi, "");

export function finish(db: Database, own: Own) {
  db.exec(TABLES);
  // Links that go to a redirect go to where it leads.
  const moves = db.query("select slug, same from page where same is not null").all() as { slug: string; same: string }[];
  const to = new Map(moves.map((m) => [m.slug, m.same]));
  const end = (s: string) => { let at = s; for (let i = 0; i < 5 && to.has(at) && to.get(at) !== at; i++) at = to.get(at)!; return at; };
  for (const t of ["quest_place", "quest_giver", "quest_need", "need_told", "quest_rep", "quest_reward", "monster_place", "monster_drop", "drop_quest", "place_has", "shop_place", "ware", "ware_cost", "shared_name", "item_way", "item_cost", "npc_has", "faction_has", "faction_item", "event_has", "word"]) {
    for (const { slug } of db.query(`select distinct slug from ${t} where slug in (select slug from page where same is not null)`).all() as { slug: string }[]) db.query(`update ${t} set slug = ? where slug = ?`).run(end(slug), slug);
  }
  const alias = db.query("insert or ignore into alias values(?, ?, ?)");
  for (const m of moves) alias.run(key(m.slug), end(m.slug), "redirect");
  for (const p of db.query("select slug, title from page where kind is not null").all() as { slug: string; title: string }[]) {
    const short = key(page(p.title));
    if (short && short !== key(p.title)) alias.run(short, p.slug, "title");
  }
  for (const s of db.query("select p.title, s.slug from shared_name s join page p on p.slug = s.page").all() as { title: string; slug: string }[]) alias.run(key(page(s.title)), s.slug, "shared");

  twins(db);
  order(db);
  sources(db);
  ids(db, own);
  things(db);
}

function twins(db: Database) {
  const all = db.query("select id, page, name, gold, exp, (select group_concat(name, '\u0001') from quest_need where quest = q.id) asks from quest q").all() as { id: number; page: string; name: string; gold: number | null; exp: number | null; asks: string | null }[];
  // Same name and the same things asked for. A quest that asks for nothing we know must pay the same, too.
  const mark = (q: (typeof all)[number]) => [key(q.name), ...(q.asks ? [...new Set(q.asks.split("\u0001").map(key))].sort() : ["", q.gold, q.exp])].join("\u0001");
  const add = db.query("insert into quest_same values(?, ?)");
  for (const same of Map.groupBy(all, mark).values()) {
    const main = same.find((q) => !q.page.includes(":")) ?? same[0];
    for (const q of same) add.run(q.id, main.id);
  }
  db.exec("create index quest_same_m on quest_same(main)");
}
const mains = (db: Database) => new Map((db.query("select quest, main from quest_same").all() as { quest: number; main: number }[]).map((r) => [r.quest, r.main]));

function order(db: Database) {
  const main = mains(db);
  type Q = { id: number; page: string; n: number; name: string; after_previous: number };
  const all = db.query("select id, page, n, name, after_previous from quest order by page, n").all() as Q[];
  const byName = Map.groupBy(all, (q) => key(q.name));
  const at = new Map(all.map((q) => [`${q.page}\u0001${q.n}`, q]));
  const rules = Map.groupBy(db.query("select quest, text from quest_rule where kind = 'after'").all() as { quest: number; text: string }[], (r) => r.quest);
  const add = db.query("insert into quest_after values(?, ?, ?, ?)");
  for (const q of all) {
    if (q.after_previous) { const b = at.get(`${q.page}\u0001${q.n - 1}`); add.run(q.id, b?.id ?? null, b?.name ?? null, b ? 1 : 0); }
    for (const r of rules.get(q.id) ?? []) {
      const found = (byName.get(key(r.text)) ?? []).filter((x) => x.id !== q.id);
      const near = found.filter((x) => x.page === q.page);
      const pick = near.length === 1 ? near : found;
      const one = new Set(pick.map((x) => main.get(x.id))).size === 1;
      add.run(q.id, one ? pick[0].id : null, r.text, Number(one));
    }
  }
  db.exec("create index quest_after_q on quest_after(quest); create index quest_after_b on quest_after(before)");
}

function sources(db: Database) {
  type N = { id: number; quest: number; name: string; slug: string | null; qname: string; qpage: string };
  const needs = db.query("select n.id, n.quest, n.name, n.slug, q.name qname, q.page qpage from quest_need n join quest q on q.id = n.quest").all() as N[];
  const told = Map.groupBy(db.query("select need, how, slug from need_told where slug is not null").all() as { need: number; how: string; slug: string }[], (t) => t.need);
  const kinds = new Map((db.query("select slug, kind from page").all() as { slug: string; kind: string | null }[]).map((p) => [p.slug, p.kind]));
  const monsters = db.query("select id, page from monster").all() as { id: number; page: string }[];
  const onPage = Map.groupBy(monsters, (m) => m.page);
  const stands = Map.groupBy(db.query("select monster, slug from monster_place where slug is not null").all() as { monster: number; slug: string }[], (s) => s.monster);
  const lists = Map.groupBy(db.query("select page, slug from place_has where what = 'monster' and slug is not null").all() as { page: string; slug: string }[], (s) => s.slug);
  const quests = Map.groupBy(db.query("select quest, slug from quest_place where slug is not null").all() as { quest: number; slug: string }[], (s) => s.quest);
  type D = { id: number; monster: number; page: string; name: string; slug: string | null; temp: number };
  const drops = db.query("select d.id, d.monster, m.page, d.name, d.slug, d.temp from monster_drop d join monster m on m.id = d.monster").all() as D[];
  const byName = Map.groupBy(drops, (d) => key(d.name));
  const bySlug = Map.groupBy(drops.filter((d) => d.slug), (d) => d.slug!);
  const during = Map.groupBy(db.query("select drop_id, quest, slug from drop_quest").all() as { drop_id: number; quest: string; slug: string | null }[], (d) => d.drop_id);
  const add = db.query("insert into need_from values(?, ?, ?, ?, ?, ?)");
  for (const n of needs) {
    const here = new Set((quests.get(n.quest) ?? []).map((p) => p.slug));
    const put = (monster: { id: number; page: string } | null, slug: string | null, how: string) => {
      const places = monster ? [...new Set([...(stands.get(monster.id) ?? []).map((s) => s.slug), ...(lists.get(monster.page) ?? []).map((s) => s.page)])] : [];
      if (!places.length) add.run(n.id, monster?.id ?? null, slug, null, how, 0);
      for (const p of places) add.run(n.id, monster!.id, slug, p, how, Number(here.has(p)));
    };
    const said = told.get(n.id) ?? [];
    // The drops that fit: the item's own page, or the name with this quest named beside it.
    const same = byName.get(key(n.name)) ?? [];
    const forThis = same.filter((d) => (during.get(d.id) ?? []).some((q) => key(q.quest) === key(n.qname) && (!q.slug || q.slug === n.qpage || kinds.get(q.slug) !== "quests")));
    const fits = [...new Map([...(n.slug ? bySlug.get(n.slug) ?? [] : []), ...forThis].map((d) => [d.monster, d])).values()];
    let any = false;
    for (const s of said) {
      const kind = kinds.get(s.slug);
      if (kind === "monster") {
        const all = onPage.get(s.slug) ?? [];
        // Of a monster's versions, the ones that list the drop; else the ones that stand where the quest is.
        const listing = all.filter((m) => fits.some((d) => d.monster === m.id) || same.some((d) => d.monster === m.id));
        const near = all.filter((m) => (stands.get(m.id) ?? []).some((p) => here.has(p.slug)));
        for (const m of listing.length ? listing : near.length ? near : all) put(m, s.slug, "told");
        any = true;
      } else if (kind === "place") { add.run(n.id, null, s.slug, s.slug, "told", Number(here.has(s.slug))); any = true; }
    }
    if (any) continue;
    for (const d of fits) put({ id: d.monster, page: d.page }, d.page, "listed");
    // A name alone: only when one monster drops it, and nothing says it is for another quest.
    if (!fits.length && !n.slug && new Set(same.map((d) => d.page)).size === 1) for (const d of same) put({ id: d.monster, page: d.page }, d.page, "guess");
  }
  db.exec("create index need_from_n on need_from(need)");
}

function ids(db: Database, own: Own) {
  const q = db.query("insert or ignore into own_quest values(?,?,?,?,?,?,?,?,?,?,?,?,?,?)");
  for (const r of own.quests) q.run(+r.quest_id, r.name, key(r.name), yes(r.member), +r.level, yes(r.once), +r.slot, +r.value, +r.faction_id, +r.faction_rep, +r.gold, +r.xp, r.requirements, r.rewards);
  const i = db.query("insert or ignore into own_item values(?,?,?,?,?,?,?,?)");
  for (const r of own.items) i.run(+r.item_id, r.name, key(r.name), r.type, yes(r.member), yes(r.ac), yes(r.temp), +r.max_stack);
  const s = db.query("insert or ignore into own_shop values(?,?,?)");
  for (const r of own.shops) s.run(+r.shop_id, r.maps, r.items_seen);
  const m = db.query("insert into own_monster values(?,?,?)");
  for (const r of own.monsters) m.run(r.map, r.monster, key(r.monster));
  db.exec("create index own_quest_key on own_quest(key); create index own_item_key on own_item(key); create index own_monster_key on own_monster(key); create index own_monster_map on own_monster(map)");

  const main = mains(db);
  type W = { id: number; name: string; gold: number | null; exp: number | null; gone: string | null };
  const wiki = db.query("select id, name, gold, exp, gone from quest").all() as W[];
  const asks = Map.groupBy(db.query("select quest, name from quest_need").all() as { quest: number; name: string }[], (n) => n.quest);
  const mine = Map.groupBy(own.quests, (r) => key(r.name));
  const add = db.query("insert into quest_id values(?, ?, ?, ?)");
  for (const [k, same] of Map.groupBy(wiki, (w) => key(w.name))) {
    const ours = mine.get(k);
    if (!k || !ours) continue;
    // How well a pair agrees: what it asks for first, then what it pays.
    const score = (w: W, o: Record<string, string>) => {
      const a = [...new Set((asks.get(w.id) ?? []).map((x) => key(x.name)))].sort(), b = [...new Set(names(o.requirements))];
      const need = a.length && a.length === b.length && a.every((x, j) => x === b[j]) ? 4 : a.some((x) => b.includes(x)) ? 2 : 0;
      const against = a.length > 0 && b.length > 0 && need === 0;
      return { need, against, pay: Number(!!w.gold && w.gold === +o.gold) + Number(!!w.exp && w.exp === +o.xp) };
    };
    const pairs = same.flatMap((w) => ours.map((o) => ({ w, o, s: score(w, o) }))).filter((p) => !p.s.against);
    const total = (p: (typeof pairs)[number]) => p.s.need * 2 + p.s.pay;
    for (const w of same) {
      const all = pairs.filter((p) => p.w === w).sort((a, b) => total(b) - total(a));
      if (!all.length) continue;
      const top = all.filter((p) => total(p) === total(all[0]));
      const rivals = pairs.filter((p) => main.get(p.w.id) !== main.get(w.id) && p.o === top[0].o && total(p) >= total(top[0]));
      const alone = new Set(same.map((x) => main.get(x.id))).size === 1 && ours.length === 1;
      const sure = top.length === 1 && !rivals.length && (alone || top[0].s.need > 0);
      for (const p of top) add.run(w.id, +p.o.quest_id, Number(sure), sure ? (p.s.need === 4 ? "name and needs" : alone ? "only one of its name" : "name and a need") : "name only");
    }
  }
  // A name one letter off ("Tesseract Gems in Cornelis" for our "Tesseract Gem in Cornelis") counts
  // when the quest also asks for the same things and pays the same, and nothing else comes as close.
  const taken = new Set((db.query("select quest q from quest_id").all() as { q: number }[]).map((x) => x.q)), used = new Set((db.query("select id from quest_id where sure = 1").all() as { id: number }[]).map((x) => x.id));
  const list = (all: string[]) => [...new Set(all)].sort().join("|");
  const byNeeds = Map.groupBy(own.quests.filter((o) => !used.has(+o.quest_id)), (o) => list(names(o.requirements)));
  const close = wiki.filter((q) => !taken.has(q.id)).flatMap((q) => {
    const needs = list((asks.get(q.id) ?? []).map((x) => key(x.name)));
    const all = (needs && byNeeds.get(needs) || []).filter((o) => (q.gold || q.exp) && (q.gold ?? 0) === +o.gold && (q.exp ?? 0) === +o.xp && like(key(q.name), key(o.name)) >= 0.85);
    return all.length === 1 ? [{ q, id: +all[0].quest_id }] : [];
  });
  for (const [id, same] of Map.groupBy(close, (c) => c.id)) if (new Set(same.map((c) => main.get(c.q.id))).size === 1) for (const c of same) add.run(c.q.id, id, 1, "near name, same needs and pay");
  db.exec("create index quest_id_q on quest_id(quest); create index quest_id_i on quest_id(id)");

  // An item page: sure when one item of ours and one page have that name, once "(AC)" and the like are off.
  const pages = db.query("select distinct slug, name from (select slug, name from quest_need union select slug, name from monster_drop union select slug, name from ware union select slug, name from ware_cost union select slug, name from quest_reward union select slug, title name from page where kind in ('item', 'class') and same is null) where slug is not null and slug not in (select slug from page where kind in ('monster', 'place', 'npc', 'quests', 'shop'))").all() as { slug: string; name: string }[];
  const items = Map.groupBy(own.items, (r) => key(r.name));
  const addItem = db.query("insert into item_id values(?, ?, ?)");
  for (const [k, same] of Map.groupBy(pages, (p) => key(page(p.name)))) {
    const ours = items.get(k) ?? [], slugs = new Set(same.map((p) => p.slug));
    for (const slug of slugs) for (const o of ours) addItem.run(slug, +o.item_id, Number(slugs.size === 1 && ours.length === 1));
  }
  db.exec("create index item_id_s on item_id(slug)");
  db.exec(`insert into place_seen select p.page, lower(p.join_name), (select count(distinct o.key) from own_monster o where o.map = lower(p.join_name) and o.key in (select t from (select lower(name) t from place_has where page = p.page and what = 'monster')))
    from place p where lower(p.join_name) in (select map from own_monster)`);

  // A shop is known by what it sells: most of the things we saw in it are on the page, and it is the best such page.
  const wares = Map.groupBy(db.query("select page, name from ware").all() as { page: string; name: string }[], (w) => w.page);
  const pagesOf = new Map<string, Set<string>>();
  for (const [p, ws] of wares) for (const w of ws) { const k = key(page(w.name)); pagesOf.set(k, (pagesOf.get(k) ?? new Set()).add(p)); }
  const joins = Map.groupBy(db.query("select s.page, p.join_name from shop_place s join place p on p.page = s.slug where p.join_name is not null").all() as { page: string; join_name: string }[], (x) => x.page);
  const addShop = db.query("insert into shop_id values(?, ?, ?, ?)");
  for (const r of own.shops) {
    const seen = [...new Set(names(r.items_seen))], maps = new Set(r.maps.split(/[;,]\s*/).map((x) => x.trim().toLowerCase()));
    const n = new Map<string, number>();
    for (const x of seen) for (const p of pagesOf.get(key(page(x))) ?? []) n.set(p, (n.get(p) ?? 0) + 1);
    const inMap = (p: string) => (joins.get(p) ?? []).some((j) => maps.has(j.join_name.toLowerCase()));
    const best = [...n].map(([p, c]) => ({ p, c, map: inMap(p) })).sort((a, b) => Number(b.map) - Number(a.map) || b.c - a.c);
    if (!best.length || (!best[0].map && best[0].c < 2)) continue;
    const tie = best.filter((b) => b.map === best[0].map && b.c === best[0].c);
    for (const b of tie) addShop.run(b.p, +r.shop_id, Number(tie.length === 1 && b.map && b.c * 2 >= seen.length), b.c);
  }
}

const SHORT: Record<string, string> = {};
function things(db: Database) {
  const add = db.query("insert into thing(kind, name, key, slug, ref, weight) values(?, ?, ?, ?, ?, ?)");
  for (const p of db.query("select slug, title, kind from page where same is null and (kind is not null or note = 'not read yet')").all() as { slug: string; title: string; kind: string | null }[]) add.run(p.kind ?? "unread", p.title, key(p.title), p.slug, null, !p.kind ? 0 : p.kind === "event" || p.kind === "faction" ? 4 : p.kind === "words" || p.kind === "list" ? 1 : 3);
  for (const q of db.query("select id, name, page from quest join quest_same s on s.quest = id and s.main = id").all() as { id: number; name: string; page: string }[]) add.run("quest", q.name, key(q.name), q.page, q.id, 3);
  // Things without a page: what quests ask for and monsters drop while a quest is on.
  const paged = new Set((db.query("select key from thing").all() as { key: string }[]).map((t) => t.key));
  for (const n of db.query("select name, count(*) c from (select name from quest_need where slug is null union all select name from monster_drop where slug is null union all select name from quest_reward where slug is null) group by name").all() as { name: string; c: number }[]) {
    const k = key(n.name);
    if (k && !paged.has(k)) { paged.add(k); add.run("objective", n.name, k, null, null, 1); }
  }
  // Names of things that have a page we have not read yet, as other pages write them.
  const better = db.query("update thing set name = ?, key = ? where slug = ? and kind = 'unread'");
  for (const n of db.query("select slug, name, max(c) from (select slug, name, count(*) c from (select slug, name from quest_need union all select slug, name from monster_drop union all select slug, name from ware union all select slug, name from quest_reward union all select slug, name from quest_giver union all select slug, name from quest_place union all select slug, name from place_has) where slug is not null group by slug, name) group by slug").all() as { slug: string; name: string }[]) if (key(n.name)) better.run(n.name, key(n.name), n.slug);
  const plain = db.query("insert or ignore into alias values(?, ?, 'title')");
  for (const t of db.query("select name, key, slug from thing where kind = 'unread'").all() as { name: string; key: string; slug: string }[]) {
    const short = key(page(t.name));
    if (short && short !== t.key) plain.run(short, t.slug);
  }
  const put = db.query("insert or ignore into alias values(?, ?, 'short')");
  for (const [k, slug] of Object.entries(SHORT)) put.run(k, slug);
  // A short name for one page we have leads straight to it. The others answer with their meaning.
  const said = new Map<string, { id: number; name: string; slug: string | null; kind: string | null }[]>();
  for (const w of db.query("select w.id, w.term, w.short, w.slug, p.kind from word w left join page p on p.slug = w.slug order by w.id").all() as { id: number; term: string; short: string | null; slug: string | null; kind: string | null }[]) {
    if (w.short && w.slug) put.run(key(w.short), w.slug);
    for (const name of new Set([w.short, w.term])) if (name && key(name)) said.set(key(name), [...(said.get(key(name)) ?? []), { id: w.id, name, slug: w.slug, kind: w.kind }]);
  }
  for (const [k, all] of said) if (!SHORT[k] && !(new Set(all.map((w) => w.slug)).size === 1 && all[0].kind)) add.run("word", all[0].name, k, null, all[0].id, 2);
  // "At Battleon" on an NPC's page names a place without a link.
  db.exec("update npc_has set slug = (select min(slug) from page where title = npc_has.name collate nocase and kind = 'place' having count(*) = 1) where what = 'place' and slug is null");
  db.exec(`
    create index thing_key on thing(key); create index thing_ref on thing(ref) where ref is not null;
    create virtual table words using fts5(name, body, content='', tokenize='porter unicode61');
    create virtual table grams using fts5(key, content='', tokenize='trigram', detail=none);
    insert into grams(rowid, key) select id, key from thing;`);
  const body = new Map<number, string>();
  for (const q of db.query("select t.id, coalesce(q.text, '') || ' ' || coalesce(q.done_text, '') || ' ' || coalesce((select group_concat(name, ' ') from quest_need where quest = q.id), '') || ' ' || coalesce((select group_concat(name, ' ') from quest_reward where quest = q.id), '') || ' ' || coalesce((select group_concat(name, ' ') from quest_giver where quest = q.id), '') body from thing t join quest q on q.id = t.ref where t.kind = 'quest'").all() as { id: number; body: string }[]) body.set(q.id, q.body);
  for (const p of db.query("select t.id, coalesce(p.join_name, '') || ' ' || coalesce(p.about, '') || ' ' || coalesce((select group_concat(name, ' ') from place_has where page = p.page), '') body from thing t join place p on p.page = t.slug where t.kind = 'place' union all select t.id, coalesce((select group_concat(d.name, ' ') from monster_drop d join monster m on m.id = d.monster where m.page = t.slug), '') || ' ' || coalesce((select group_concat(l.name, ' ') from monster_place l join monster m on m.id = l.monster where m.page = t.slug), '') from thing t where t.kind = 'monster' union all select t.id, coalesce((select group_concat(name, ' ') from ware where page = t.slug), '') from thing t where t.kind = 'shop'").all() as { id: number; body: string }[]) body.set(p.id, p.body);
  const also = Map.groupBy(db.query("select slug, key from alias").all() as { slug: string; key: string }[], (a) => a.slug);
  for (const p of db.query(`select t.id, coalesce((select group_concat(name, ' ') from npc_has where page = t.slug), '') || ' ' || coalesce((select group_concat(name, ' ') from faction_has where page = t.slug), '') || ' ' || coalesce((select group_concat(name, ' ') from faction_item where page = t.slug), '') || ' ' || coalesce((select group_concat(name, ' ') from faction_quest where page = t.slug), '') || ' ' || coalesce((select occasion || ' ' || dates from event where page = t.slug), '') || ' ' || coalesce((select group_concat(distinct name) from event_has where page = t.slug), '') || ' ' || coalesce((select group_concat(coalesce(head, '') || ' ' || text, ' ') from part where page = t.slug), '') body
    from thing t where t.ref is null and t.kind in ('npc', 'faction', 'event', 'guide', 'badge', 'list') union all select t.id, w.term || ' ' || coalesce(w.meaning, '') from thing t join word w on w.id = t.ref where t.kind = 'word'`).all() as { id: number; body: string }[]) if (p.body.trim()) body.set(p.id, `${body.get(p.id) ?? ""} ${p.body}`);
  const word = db.query("insert into words(rowid, name, body) values(?, ?, ?)");
  for (const t of db.query("select id, key, slug, ref from thing").all() as { id: number; key: string; slug: string | null; ref: number | null }[]) word.run(t.id, [t.key, ...(t.slug && t.ref === null ? also.get(t.slug) ?? [] : []).map((a) => a.key)].join(" "), key(body.get(t.id) ?? ""));
}
