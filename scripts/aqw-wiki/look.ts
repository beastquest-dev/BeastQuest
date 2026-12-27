// Asks the encyclopedia. Every question gives plain data; card() turns data into short text.
// The app, a Discord bot or an MCP tool can use the same functions as the aqw command does.
import { Database } from "bun:sqlite";
import { existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { key } from "./store";

const list = (s: unknown): string[] => JSON.parse((s as string) ?? "[]");

export const FILE = process.env.AQW_DB ?? join(homedir(), "Projects/aqw-encyclopedia/aqw.sqlite");
export const CREDIT = "AQW Wiki (aqwwiki.wikidot.com), CC BY-SA 3.0";
export type Hit = { kind: string; name: string; slug: string | null; ref: number | null; score: number; exact: boolean };
export type Link = { name: string; slug: string | null };
type Row = Record<string, any>;

export class Look {
  db: Database;
  constructor(file = FILE) {
    if (!existsSync(file)) throw new Error(`There is no encyclopedia at ${file}. Build it with: bun scripts/aqw-wiki/build.ts`);
    this.db = new Database(file, { readonly: true }); this.db.exec("pragma busy_timeout = 3000");
  }
  all = (q: string, ...v: any[]) => this.db.query(q).all(...v) as Row[];
  one = (q: string, ...v: any[]) => this.db.query(q).get(...v) as Row | null;

  /** Finds things by name, best first. Forgives case, marks, plurals and typos. */
  find(words: string, kinds?: string[], most = 10): Hit[] {
    const k = key(words);
    if (!k) return [];
    const found = new Map<number, Hit>();
    const take = (rows: Row[], score: (r: Row) => number, exact = false) => {
      for (const r of rows) if (!found.has(r.id) && (!kinds || kinds.includes(r.kind))) found.set(r.id, { kind: r.kind, name: r.name, slug: r.slug, ref: r.ref, score: score(r) + r.weight, exact });
    };
    take(this.all("select * from thing where key = ?", k), () => 100, true);
    take(this.all("select t.* from alias a join thing t on t.slug = a.slug and t.ref is null where a.key = ?", k), () => 90, true);
    const single = k.split(" ").map((w) => (w.length > 3 ? w.replace(/(?<=[^s])s$/, "") : w)).join(" ");
    if (single !== k) take(this.all("select * from thing where key = ?", single), () => 85, true);
    take(this.all("select * from thing where key = ?", `${k}s`), () => 85, true);
    if (found.size < most) {
      const terms = k.split(" ").map((w) => `"${w}"*`);
      const rows = (match: string) => { try { return this.all("select t.*, bm25(words, 10, 1) rank from words join thing t on t.id = words.rowid where words match ? order by rank limit 60", match); } catch { return []; } };
      const near = (r: Row) => 40 * like(k, r.key) + Math.min(20, -r.rank);
      take(rows(`name : (${terms.join(" ")})`), (r) => 20 + near(r));
      if (found.size < most) take(rows(terms.join(" ")), near);
    }
    // Typos: names that share most three-letter pieces with what was asked.
    if (![...found.values()].some((h) => h.score >= 60) && k.length > 3) {
      const grams = [...new Set(Array.from({ length: k.length - 2 }, (_, i) => k.slice(i, i + 3)))];
      // This index can't rank, so count the shared pieces ourselves. The rarest twelve say enough.
      const each = grams.map((g) => this.all("select rowid id from grams where grams match ?", `"${g}"`) as { id: number }[]).filter((r) => r.length).sort((a, b) => a.length - b.length).slice(0, 12);
      const shared = new Map<number, number>();
      for (const list of each) for (const { id } of list) shared.set(id, (shared.get(id) ?? 0) + 1);
      const ids = [...shared].sort((a, b) => b[1] - a[1]).slice(0, 400).map(([id]) => id);
      const rows = this.all(`select * from thing where id in (${ids.join(",")})`);
      take(rows.filter((r) => like(k, r.key) > 0.62), (r) => 70 * like(k, r.key));
    }
    return [...found.values()].sort((a, b) => b.score - a.score || a.name.length - b.name.length).slice(0, most);
  }

  page = (slug: string) => this.one("select slug, kind, title, tags, trail, read_at, note from page where slug = ?", slug);
  name = (slug: string | null) => (slug && this.one("select name from thing where slug = ? and ref is null", slug)?.name) || slug;

  quest(id: number) {
    const q = this.one("select q.*, s.main, p.read_at from quest q join quest_same s on s.quest = q.id join page p on p.slug = q.page where q.id = ?", id);
    if (!q) return null;
    const same = this.all("select q.id, q.page from quest_same s join quest q on q.id = s.quest where s.main = ?", q.main);
    const ids = this.all("select distinct i.id, i.sure, i.why, o.asks from quest_id i join own_quest o on o.id = i.id where i.quest = ? order by i.sure desc, i.id", id);
    // The story's page often knows the giver or the drop place that the other page leaves out.
    const any = (q2: string) => { for (const s of [{ id }, ...same.filter((x) => x.id !== id)]) { const rows = this.all(q2, s.id); if (rows.length) return rows; } return []; };
    return {
      id: q.id, name: q.name, page: q.page, read: q.read_at, also: same.filter((s) => s.id !== id).map((s) => s.page), ids,
      givers: any("select distinct name, slug from quest_giver where quest = ?"), places: any("select distinct name, slug from quest_place where quest = ?"),
      text: q.text, done: q.done_text, gold: q.gold, exp: q.exp, gone: q.gone, once: !!q.once, every: q.every, member: !!q.member, level: q.level,
      needs: this.all("select id, name, slug, count, stack from quest_need where quest = ? order by n", id).map((n, i) => ({ ...n, from: this.from(n.id), told: this.told(n.id) }) as Row),
      reps: this.all("select faction, slug, amount from quest_rep where quest = ?", id), rewards: this.all("select name, slug, count, how from quest_reward where quest = ?", id),
      rules: this.all("select kind, text, rank from quest_rule where quest = ?", id),
      before: any("select a.before id, a.name, a.sure from quest_after a where a.quest = ?"),
      after: this.all("select distinct q.id, q.name from quest_after a join quest_same s on s.quest = a.before join quest_same t on t.quest = a.quest join quest q on q.id = t.main where s.main = ? limit 8", q.main),
    };
  }
  // A bare place says less than a monster met there.
  from = (need: number) => this.all(`select f.slug, f.place, f.how, f.here, m.version, m.level, m.hp, p.join_name join_name, pg.title place_name, mp.title monster
    from need_from f left join monster m on m.id = f.monster left join place p on p.page = f.place left join page pg on pg.slug = f.place left join page mp on mp.slug = f.slug and f.monster is not null
    where f.need = ?1 and (f.monster is not null or not exists (select 1 from need_from x where x.need = ?1 and x.place = f.place and x.monster is not null))
    order by f.here desc, f.how = 'told' desc, m.hp`, need);
  told = (need: number) => this.all("select how, text, slug from need_told where need = ?", need);

  monster(slug: string) {
    const versions = this.all("select * from monster where page = ? order by id", slug).map((m) => ({
      version: m.version, level: m.level, hp: m.hp, difficulty: m.difficulty, notes: JSON.parse(m.notes ?? "[]"),
      places: this.all("select l.name, l.slug, p.join_name from monster_place l left join place p on p.page = l.slug where monster = ?", m.id),
      drops: this.all("select id, name, slug, count, temp, gone, notes from monster_drop where monster = ?", m.id).map((d) => ({ ...d, notes: JSON.parse(d.notes ?? "[]"), during: this.all("select quest, slug, gone from drop_quest where drop_id = ?", d.id) }) as Row),
    }));
    // Places that list it, when its own page leaves them out.
    const listed = this.all("select distinct g.title name, h.page slug, p.join_name from place_has h join place p on p.page = h.page join page g on g.slug = h.page where h.what = 'monster' and h.slug = ?", slug);
    return { slug, name: this.name(slug), versions, listed };
  }
  place(slug: string) {
    const p = this.one("select * from place where page = ?", slug);
    if (!p) return null;
    const has = (what: string) => this.all("select name, slug, count from place_has where page = ? and what = ?", slug, what);
    return { slug, name: this.name(slug), join: p.join_name, limit: p.room_limit, kind: p.kind, levels: p.levels, about: p.about, notes: JSON.parse(p.notes ?? "[]"),
      access: this.all("select text, need from place_access where page = ?", slug), monsters: has("monster"), npcs: has("npc"), quests: has("quests"), shops: has("shop"),
      seen: p.join_name ? this.all("select distinct monster from own_monster where map = ?", p.join_name).map((m) => m.monster) : [] };
  }
  shop(slug: string) {
    const s = this.one("select * from shop where page = ?", slug);
    if (!s) return null;
    return { slug, name: this.name(slug), found: JSON.parse(s.found ?? "[]"), notes: JSON.parse(s.notes ?? "[]"), ids: this.all("select id, sure from shop_id where page = ?", slug),
      places: this.all("select l.name, l.slug, p.join_name from shop_place l left join place p on p.page = l.slug where l.page = ?", slug),
      wares: this.all("select id, name, slug, tab, price, extra, icons from ware where page = ?", slug).map((w) => ({ ...w, icons: JSON.parse(w.icons ?? "[]"), costs: this.all("select name, slug, count from ware_cost where ware = ?", w.id) }) as Row) };
  }

  /** Every known way to get a thing: bought, dropped, or from a quest. */
  ways(name: string, slug: string | null) {
    const by = (t: string) => slug ? `${t}.slug = ?` : `${t}.slug is null and ${t}.name = ? collate nocase`, v = slug ?? name;
    return {
      name, slug,
      sold: this.all(`select w.page shop, g.title, w.price, w.extra, w.icons, w.id from ware w join page g on g.slug = w.page where ${by("w")}`, v).map((w) => ({ ...w, costs: this.all("select name, slug, count from ware_cost where ware = ?", w.id), places: this.all("select l.name, l.slug, p.join_name from shop_place l left join place p on p.page = l.slug where l.page = ?", w.shop) }) as Row),
      drops: this.all(`select d.id, m.page monster, g.title, m.version, m.level, m.hp, d.temp, d.gone, d.notes, (select group_concat(distinct coalesce(p.join_name, l.name)) from monster_place l left join place p on p.page = l.slug where l.monster = m.id) places from monster_drop d join monster m on m.id = d.monster join page g on g.slug = m.page where ${by("d")} order by d.gone is not null, m.hp`, v).map((d) => ({ ...d, during: this.all("select quest, slug, gone from drop_quest where drop_id = ?", d.id) }) as Row),
      quests: this.all(`select distinct q.id, q.name, q.page, q.gone, q.member, q.once, q.every, r.how, r.count from quest_reward r join quest_same s on s.quest = r.quest join quest q on q.id = s.main where ${by("r")} order by q.gone is not null, q.member`, v),
      asked: this.all(`select distinct q.id, q.name, n.count from quest_need n join quest_same s on s.quest = n.quest join quest q on q.id = s.main where ${by("n")} limit 12`, v),
      costs: this.all(`select distinct w.name, w.page shop, c.count from ware_cost c join ware w on w.id = c.ware where ${by("c")} limit 12`, v),
      ids: slug ? this.all("select i.id, o.type, i.sure from item_id i join own_item o on o.id = i.id where i.slug = ? order by i.id limit 6", slug) : this.all("select id, type, 0 sure from own_item where key = ? limit 6", key(name)),
    };
  }
  /** What an item's or class's own page says: one row for each version. */
  item(slug: string) {
    const list = ["needs", "notes", "icons", "effects"];
    return this.all("select * from item where page = ? order by id", slug).map((t) => ({ ...t, ...Object.fromEntries(list.map((k) => [k, JSON.parse(t[k] ?? "[]")])),
      costs: this.all("select name, slug, count from item_cost where item = ?", t.id),
      ways: this.all("select w.how, w.text, w.slug, w.name, w.at, w.at_name, g.kind, coalesce(p.join_name, a.join_name) join_name from item_way w left join page g on g.slug = w.slug left join place p on p.page = w.slug left join place a on a.page = w.at where w.item = ?", t.id),
      skills: this.all("select name, rank, mana, cooldown, type, range, about from skill where item = ? order by n", t.id) }) as Row);
  }
  /** Where a page stands: the places of an NPC, monster or shop. */
  where(slug: string) {
    return this.all(`select distinct g.title name, g.slug, p.join_name from (select page slug from place_has where slug = ?1 union select l.slug from monster_place l join monster m on m.id = l.monster where m.page = ?1 union select slug from shop_place where page = ?1 union select slug from npc_has where page = ?1 and what = 'place' union select slug from faction_has where page = ?1 and what = 'place') x join place p on p.page = x.slug join page g on g.slug = x.slug`, slug);
  }
  npc(slug: string) {
    return { notes: list(this.one("select notes from npc where page = ?", slug)?.notes), has: this.all("select what, name, slug from npc_has where page = ?", slug) };
  }
  faction(slug: string) {
    return { notes: list(this.one("select notes from faction where page = ?", slug)?.notes), has: this.all("select h.what, h.name, h.slug, p.join_name from faction_has h left join place p on p.page = h.slug where h.page = ?", slug),
      quests: this.all("select giver, giver_slug, name, amount, every from faction_quest where page = ? order by amount desc", slug), items: this.all("select name, slug, rank from faction_item where page = ? order by rank, name", slug) };
  }
  event(slug: string) {
    return { ...this.one("select occasion, dates, tag from event where page = ?", slug), has: this.all("select h.year, h.what, h.name, h.slug, p.join_name from event_has h left join place p on p.page = h.slug where h.page = ?", slug) };
  }
  /** What a word or abbreviation means; more than one answer when players use it for several things. */
  words(name: string) {
    const bare = (w: any) => `${w.short}|${w.term}`.toLowerCase().replace(/[^a-z0-9|]/g, "");
    const k = key(name);
    return this.all("select term, short, meaning, section, slug from word")
      .filter((w) => key(w.short ?? "") === k || key(w.term) === k)
      .filter((w, i, all) => all.findIndex((x) => bare(x) === bare(w)) === i);
  }
  parts(slug: string) { return this.all("select head, text from part where page = ? order by n", slug); }
  facts() {
    const n = (q: string) => this.one(q)!.n as number;
    return { built: this.one("select value from meta where name = 'built'")?.value, read: this.one("select min(read_at) a, max(read_at) b from page where hash is not null"),
      // An old name that leads to another page is one more name, not one more page.
      pages: n("select count(*) n from page where same is null"), pagesRead: n("select count(*) n from page where hash is not null and same is null"),
      oldNames: n("select count(*) n from page where same is not null"),
      records: Object.fromEntries(this.all("select kind, count(*) n from page where kind is not null group by kind order by n desc").map((r) => [r.kind, r.n])),
      noRecord: Object.fromEntries(this.all("select coalesce(note, 'a list of other pages') note, count(*) n from page where hash is not null and same is null and (kind is null or kind = 'list') group by 1 order by n desc").map((r) => [r.note, r.n])),
      quests: n("select count(*) n from quest_same where quest = main"), questsWithId: n("select count(distinct s.main) n from quest_id i join quest_same s on s.quest = i.quest where i.sure = 1"),
      questsPlaced: n("select count(*) n from quest_same s where quest = main and exists (select 1 from quest_need where quest = s.main) and not exists (select 1 from quest_need x where x.quest = s.main and not exists (select 1 from need_from f where f.need = x.id and f.place is not null))"),
      monsters: n("select count(*) n from monster"), drops: n("select count(*) n from monster_drop"), wares: n("select count(*) n from ware") };
  }
}

/** How alike two names are, 0 to 1: one minus the share of letters to add, drop, change or swap. */
export function like(a: string, b: string): number {
  if (!a.length || !b.length) return 0;
  let old: number[] = [], last = Array.from({ length: b.length + 1 }, (_, j) => j);
  for (let i = 1; i <= a.length; i++) {
    const row = [i];
    for (let j = 1; j <= b.length; j++) {
      row[j] = Math.min(last[j] + 1, row[j - 1] + 1, last[j - 1] + Number(a[i - 1] !== b[j - 1]));
      if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) row[j] = Math.min(row[j], old[j - 2] + 1);
    }
    old = last; last = row;
  }
  return 1 - last[b.length] / Math.max(a.length, b.length);
}
