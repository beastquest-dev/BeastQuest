// The encyclopedia's tables, and how one wiki page becomes rows in them.
import { Database } from "bun:sqlite";
import { allLinks, blocks, tidy, type Item, type Link } from "./page";
import { kindOf, readEvent, readFaction, readMonster, readNpc, readParts, readPlace, readQuests, readShop, readThing, readWords, skipped, type Raw } from "./read";

const SCHEMA = `
create table meta(name text primary key, value text);
-- One row for every page we know of. kind is null when it gave no record; note says why. same = where a redirect goes.
create table page(slug text primary key, kind text, title text not null, tags text, trail text, read_at text, hash text, same text, note text);
create table link(src text not null references page on delete cascade, dst text not null, primary key(src, dst)) without rowid;

create table quest(id integer primary key, page text not null references page on delete cascade, n int not null, name text not null, text text, done_text text,
  gold int, exp int, gone text, once int, every text, member int, level int, after_previous int);
create table quest_place(quest int not null references quest on delete cascade, slug text, name text);
create table quest_giver(quest int not null references quest on delete cascade, slug text, name text);
create table quest_need(id integer primary key, quest int not null references quest on delete cascade, n int, name text not null, slug text, count int, stack int);
-- What the quest page itself says about getting a needed thing. how: drop or do.
create table need_told(need int not null references quest_need on delete cascade, how text, text text, slug text);
create table quest_rep(quest int not null references quest on delete cascade, faction text, slug text, amount int);
create table quest_reward(quest int not null references quest on delete cascade, name text, slug text, count int, how text);
-- kind: after (a quest that must be done first), rank, rule, note.
create table quest_rule(quest int not null references quest on delete cascade, kind text, text text, rank int);

-- One row per version of a monster (level, place or event form).
create table monster(id integer primary key, page text not null references page on delete cascade, version text, level text, hp int, difficulty text, attacks text, notes text);
create table monster_place(monster int not null references monster on delete cascade, slug text, name text);
create table monster_drop(id integer primary key, monster int not null references monster on delete cascade, name text not null, slug text, count int, temp int, gone text, notes text);
create table drop_quest(drop_id int not null references monster_drop on delete cascade, quest text, slug text, gone text);

create table place(page text primary key references page on delete cascade, join_name text, room_limit int, kind text, levels text, about text, notes text);
create table place_has(page text not null references page on delete cascade, what text, name text, slug text, count int);
-- need is 1 for something you must have or have done to get in.
create table place_access(page text not null references page on delete cascade, text text, need int);

create table shop(page text primary key references page on delete cascade, found text, notes text);
create table shop_place(page text not null references page on delete cascade, slug text, name text);
create table ware(id integer primary key, page text not null references page on delete cascade, name text, slug text, tab text, price text, extra text, icons text);
create table ware_cost(ware int not null references ware on delete cascade, name text, slug text, count int);

-- One row for each version of an item or class. The price in words is as the page has it; item_cost holds what a merge takes.
create table item(id integer primary key, page text not null references page on delete cascade, version text, type text, price text, sellback text, rarity text, about text,
  damage text, level text, needs text, notes text, icons text, stats text, effects text);
create table item_cost(item int not null references item on delete cascade, name text, slug text, count int);
-- What the item's own page says of where it comes from. slug is the shop, quest page, monster or place; at is the place when the line names two.
create table item_way(item int not null references item on delete cascade, how text, text text, slug text, name text, at text, at_name text);
create table skill(item int not null references item on delete cascade, n int, name text, rank int, mana text, cooldown text, type text, range text, about text);
-- Pages that list the things sharing one name.
create table shared_name(page text not null references page on delete cascade, slug text);
-- what: 'place', 'quests' or 'link' (a shop, a merge, an event).
create table npc(page text primary key references page on delete cascade, notes text);
create table npc_has(page text not null references page on delete cascade, what text, name text, slug text);
create table faction(page text primary key references page on delete cascade, notes text);
-- what: 'leader', 'place' or 'shop'.
create table faction_has(page text not null references page on delete cascade, what text, name text, slug text);
create table faction_item(page text not null references page on delete cascade, name text, slug text, rank int);
-- every = 'day' for daily quests, else they can be repeated.
create table faction_quest(page text not null references page on delete cascade, giver text, giver_slug text, name text, amount int, every text);
create table event(page text primary key references page on delete cascade, occasion text, dates text, tag text);
create table event_has(page text not null references page on delete cascade, year text, what text, name text, slug text);
-- The players' words and abbreviations.
create table word(id integer primary key, page text not null references page on delete cascade, term text, short text, meaning text, section text, slug text);
-- Guides, mini-games, badges and lists, as headed pieces of text.
create table part(page text not null references page on delete cascade, n int, head text, text text);
`;
const INDEXES: Record<string, string> = {
  quest: "page", quest_place: "quest", quest_giver: "quest", quest_need: "quest", need_told: "need", quest_rep: "quest", quest_reward: "quest", quest_rule: "quest",
  monster: "page", monster_place: "monster", monster_drop: "monster", drop_quest: "drop_id", place_has: "page", place_access: "page", shop_place: "page",
  ware: "page", ware_cost: "ware", shared_name: "page", npc_has: "page", faction_has: "page", faction_item: "page", faction_quest: "page", event_has: "page", word: "page", part: "page",
  item: "page", item_cost: "item", item_way: "item", skill: "item",
};

export function create(path: string): Database {
  const db = new Database(path, { create: true });
  db.exec("pragma foreign_keys = on; pragma synchronous = normal;");
  db.exec(SCHEMA);
  for (const [table, by] of Object.entries(INDEXES)) db.exec(`create index ${table}_by on ${table}(${by})`);
  for (const t of ["quest_giver", "quest_place", "quest_need", "need_told", "monster_place", "monster_drop", "place_has", "shop_place", "ware", "item_way", "item_cost", "quest_reward", "ware_cost", "npc_has", "faction_has", "faction_item", "event_has"]) db.exec(`create index ${t}_slug on ${t}(slug)`);
  db.exec("create index link_dst on link(dst); create index page_same on page(same) where same is not null;");
  return db;
}

type Value = string | number | null | boolean | undefined | string[];
const put = (db: Database, table: string, row: Record<string, Value>): number => {
  const names = Object.keys(row);
  const values = names.map((n) => { const v = row[n]; return Array.isArray(v) ? (v.length ? JSON.stringify(v) : null) : typeof v === "boolean" ? Number(v) : v ?? null; });
  return Number(db.query(`insert into ${table}(${names.join(",")}) values(${names.map(() => "?").join(",")})`).run(...values).lastInsertRowid);
};

/** Puts one page's records in, in place of what it had. */
export function store(db: Database, r: Raw, hash: string) {
  db.query("delete from page where slug = ?").run(r.p);
  const moved = r.to && r.to !== r.p;
  const kind = moved || r.s !== 200 ? null : kindOf(r);
  const note = moved ? "sends you to another page" : r.s !== 200 ? "no such page" : skipped(r.p, r.b) ?? (kind ? null : "a kind of page we have no reader for");
  put(db, "page", { slug: r.p, kind, title: tidy(r.t || r.p), tags: r.g, trail: r.b.join(" > "), read_at: r.at, hash, same: moved ? r.to : null, note });
  if (moved || !kind) return;
  const page = r.p;
  const parts = () => readParts(r).forEach((p, n) => put(db, "part", { page, n, ...p }));
  const empty = (why: string) => { db.query("update page set kind = 'list', note = ? where slug = ?").run(why, page); parts(); };
  const linked = new Set<string>();
  for (const m of r.h.matchAll(/href="(?:https?:\/\/(?:www\.)?aqwwiki\.wikidot\.com)?\/([\w:.-]+)\/?(?:#[^"]*)?"/g)) if (m[1].toLowerCase() !== page) linked.add(m[1].toLowerCase());
  for (const dst of linked) db.query("insert or ignore into link values(?, ?)").run(page, dst);

  if (kind === "quests") {
    const quests = readQuests(r);
    quests.forEach((q, n) => {
      const quest = put(db, "quest", { page, n, name: q.name, text: q.text, done_text: q.done, gold: q.gold, exp: q.exp, gone: q.gone, once: q.once, every: q.every, member: q.member, level: q.level, after_previous: q.afterPrevious });
      for (const l of q.places) put(db, "quest_place", { quest, slug: l.to, name: l.text });
      for (const l of q.givers) put(db, "quest_giver", { quest, slug: l.to, name: l.text });
      const known = new Set(q.givers.map((l) => key(l.text)));
      for (const name of q.begun) if (!known.has(key(name))) put(db, "quest_giver", { quest, slug: null, name });
      q.needs.forEach((x, i) => {
        const need = put(db, "quest_need", { quest, n: i, name: x.name, slug: x.to, count: x.count, stack: x.stack });
        for (const s of x.sources) {
          if (!s.links.length) put(db, "need_told", { need, how: s.how, text: s.text, slug: null });
          for (const l of s.links) put(db, "need_told", { need, how: s.how, text: s.text, slug: l.to });
        }
      });
      for (const x of q.reps) put(db, "quest_rep", { quest, faction: x.faction, slug: x.to, amount: x.amount });
      for (const x of q.gains) put(db, "quest_reward", { quest, name: x.name, slug: x.to, count: x.count, how: x.how });
      for (const text of q.after) put(db, "quest_rule", { quest, kind: "after", text });
      for (const x of q.ranks) put(db, "quest_rule", { quest, kind: "rank", text: x.name, rank: x.rank });
      for (const text of q.rules) put(db, "quest_rule", { quest, kind: "rule", text });
      for (const text of q.notes) put(db, "quest_rule", { quest, kind: "note", text });
    });
    if (!quests.length) empty("no quest on it");
  } else if (kind === "monster") {
    const all = readMonster(r);
    for (const m of all) {
      const monster = put(db, "monster", { page, version: m.version, level: m.level, hp: m.hp, difficulty: m.difficulty, attacks: m.attacks, notes: m.notes });
      for (const l of m.places) put(db, "monster_place", { monster, slug: l.to, name: l.text });
      for (const d of m.drops) {
        const drop_id = put(db, "monster_drop", { monster, name: d.name, slug: d.to, count: d.count, temp: d.temp, gone: d.gone, notes: d.notes });
        for (const q of d.during) put(db, "drop_quest", { drop_id, quest: q.quest, slug: q.to, gone: q.gone });
      }
    }
    if (!all.length) empty("no monster on it");
  } else if (kind === "place") {
    const p = readPlace(r);
    if (!p) return void empty("no place on it");
    put(db, "place", { page, join_name: p.join, room_limit: p.limit, kind: p.kind, levels: p.levels, about: p.about, notes: p.notes });
    for (const m of p.monsters) put(db, "place_has", { page, what: "monster", name: m.name, slug: m.to, count: m.count });
    const has = (what: string, ls: Link[]) => ls.forEach((l) => put(db, "place_has", { page, what, name: l.text, slug: l.to }));
    has("npc", p.npcs); has("quests", p.quests); has("shop", p.shops);
    for (const text of p.access) put(db, "place_access", { page, text, need: 0 });
    for (const text of p.needs) put(db, "place_access", { page, text, need: 1 });
  } else if (kind === "shop") {
    const s = readShop(r);
    if (!s) return void empty("no shop on it");
    put(db, "shop", { page, found: s.where, notes: s.notes });
    for (const l of s.places) put(db, "shop_place", { page, slug: l.to, name: l.text });
    for (const w of s.wares) {
      const ware = put(db, "ware", { page, name: w.name, slug: w.to, tab: w.tab, price: w.price, extra: w.extra, icons: w.icons });
      for (const c of w.costs) put(db, "ware_cost", { ware, name: c.name, slug: c.to, count: c.count });
    }
  } else if (kind === "item" || kind === "class") {
    const all = readThing(r);
    for (const t of all) {
      const item = put(db, "item", { page, version: t.version, type: t.type ?? r.b.at(-1), price: t.price, sellback: t.sellback, rarity: t.rarity, about: t.about, damage: t.damage, level: t.level, needs: t.needs, notes: t.notes, icons: t.icons, stats: t.stats, effects: t.effects });
      for (const c of t.costs) put(db, "item_cost", { item, name: c.name, slug: c.to, count: c.count });
      for (const w of t.ways) put(db, "item_way", { item, how: w.how, text: w.text, slug: w.links[0]?.to, name: w.links[0]?.text, at: w.links[1]?.to, at_name: w.links[1]?.text });
      t.skills.forEach((k, n) => put(db, "skill", { item, n, name: k.name, rank: k.rank, mana: k.mana, cooldown: k.cooldown, type: k.type, range: k.range, about: k.about }));
    }
    if (!all.length) empty("no item on it");
  } else if (kind === "names") {
    const links = new Set<string>();
    for (const b of blocks(r.h)) (b.t === "list" ? allLinks(b.items as Item[]) : b.t === "text" ? b.links : []).forEach((l) => links.add(l.to));
    for (const slug of links) put(db, "shared_name", { page, slug });
  } else if (kind === "npc") {
    const n = readNpc(r);
    put(db, "npc", { page, notes: n.notes });
    for (const p of n.places) put(db, "npc_has", { page, what: "place", name: p.name, slug: p.to });
    for (const l of n.offers) put(db, "npc_has", { page, what: /-quests?(-\d+)?$/.test(l.to) ? "quests" : "link", name: l.text, slug: l.to });
  } else if (kind === "faction") {
    const f = readFaction(r);
    put(db, "faction", { page, notes: f.notes });
    for (const [what, ls] of [["leader", f.leaders], ["place", f.places], ["shop", f.shops]] as const) for (const l of ls) put(db, "faction_has", { page, what, name: l.text, slug: l.to });
    for (const i of f.items) put(db, "faction_item", { page, name: i.name, slug: i.to, rank: i.rank });
    for (const q of f.quests) put(db, "faction_quest", { page, giver: q.giver, giver_slug: q.giverTo, name: q.name, amount: q.amount, every: q.every });
  } else if (kind === "event") {
    const e = readEvent(r);
    put(db, "event", { page, occasion: e.occasion, dates: e.dates, tag: e.tag });
    for (const h of e.has) put(db, "event_has", { page, year: h.year, what: h.what, name: h.name, slug: h.to });
    if (!e.has.length) parts();
  } else if (kind === "words") {
    for (const w of readWords(r)) put(db, "word", { page, term: w.term, short: w.short, meaning: w.meaning, section: w.section, slug: w.to });
  } else if (kind === "guide" || kind === "badge" || kind === "list") parts();
}

/** A name with case, accents, apostrophes and other marks taken off, for comparing. */
export const key = (s: string) =>
  s.normalize("NFKD").toLowerCase().replace(/[\u0300-\u036f'‘’`´"“”]/g, "").replace(/&/g, " and ").replace(/[^a-z0-9]+/g, " ").trim();
