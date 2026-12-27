// What the wiki database (scripts/aqw-wiki) knows about a quest, by the game's own quest number.
// Only numbers the join is sure of count, and a quest told on several pages counts only for what
// all of them agree on.
import { Database } from "bun:sqlite";
import { key } from "./places";

// A monster with this many hit points may need a group: that one player beats it is a guess.
export const HUGE = 200_000;

// Only places open all year to everyone, and only drops that are still there.
export type Source = { map: string; monster: string; hp: number | null; stars: number | null; many: number; guess: boolean };
export type WikiFacts = {
  // rare: never again. pseudo: away, may come back. seasonal: its time of year. unclear: the pages disagree.
  gone: "rare" | "pseudo" | "seasonal" | "unclear" | null;
  once: boolean;
  every: "day" | "week" | "month" | null;
  member: boolean;
  from: Map<string, Source[]>; // by the key of the item
};

type Told = { id: number; gone: WikiFacts["gone"]; once: number; every: WikiFacts["every"]; member: number };
type Drop = { id: number; page: string; read: string; item: string; map: string; monster: string; hp: number | null; difficulty: string | null; many: number | null; how: string };

// "Kitsune (Monster) (1)" is the wiki's page name; the game says "Kitsune".
const inGame = (title: string) => title.replace(/(\s*\([^)]*\))+$/, "").trim();

/** The hit points of a monster on a map ("map|monster key"), the weakest one where it has several. */
export function hitPoints(file: string): Map<string, number> {
  const db = new Database(file, { readonly: true }), out = new Map<string, number>();
  for (const m of db.query("select lower(p.join_name) map, g.title monster, m.hp from monster m join page g on g.slug = m.page join monster_place l on l.monster = m.id join place p on p.page = l.slug where m.hp is not null and p.join_name is not null").all() as { map: string; monster: string; hp: number }[]) {
    const at = `${m.map}|${key(inGame(m.monster))}`;
    out.set(at, Math.min(out.get(at) ?? Infinity, m.hp));
  }
  db.close();
  return out;
}

const drops = (db: Database) => db.query(`select distinct i.id, q.page, w.read_at read, n.name item, lower(trim(p.join_name)) map, g.title monster, m.hp, m.difficulty, f.how,
        (select max(h.count) from place_has h where h.page = p.page and h.what = 'monster' and h.slug = m.page) many
      from quest_id i join quest q on q.id = i.quest join page w on w.slug = q.page join quest_need n on n.quest = i.quest join need_from f on f.need = n.id join monster m on m.id = f.monster
      join page g on g.slug = m.page join place p on p.page = f.place
      where i.sure = 1 and p.join_name is not null
        and exists (select 1 from monster_place l where l.monster=m.id and l.slug=p.page)
        and not exists (select 1 from monster_drop d where d.monster = m.id and d.name = n.name and d.gone is not null)
        and not exists (select 1 from place_access a where a.page = p.page and a.need = 1)
        and not exists (select 1 from page s, json_each(s.tags) t where s.slug = p.page and t.value in ('rare', 'seasonal', 'pseudorare'))
      order by i.id, n.n, map, monster, m.hp`).all() as Drop[];

/** Where the wiki says a quest's items drop, with the page that says it. Guesses are left out, and so are the
 *  monsters one player may not beat. */
export type WikiDrop = { quest: number; item: string; map: string; monster: string; hp: number | null; url: string; read: string };

export function wikiDrops(file: string): WikiDrop[] {
  const db = new Database(file, { readonly: true });
  const rows = drops(db).filter((d) => d.how !== "guess" && (d.hp ?? 0) < HUGE).map((d) => ({
    quest: d.id, item: d.item, map: d.map, monster: inGame(d.monster), hp: d.hp, url: `https://aqwwiki.wikidot.com/${d.page}`, read: d.read.slice(0, 10),
  }));
  db.close();
  return rows;
}

export function wikiFacts(file: string): Map<number, WikiFacts> {
  const db = new Database(file, { readonly: true });
  const out = new Map<number, WikiFacts>();
  const same = <T>(a: T, b: T, otherwise: T) => (a === b ? a : otherwise);
  for (const q of db.query(`select i.id, q.gone, q.once, q.every, q.member from quest_id i join quest q on q.id = i.quest where i.sure = 1 order by i.id, q.id`).all() as Told[]) {
    const had = out.get(q.id);
    out.set(q.id, had
      ? { ...had, gone: same<WikiFacts["gone"]>(had.gone, q.gone, "unclear"), once: had.once && !!q.once, every: had.every === q.every || !had.every || !q.every ? same<WikiFacts["every"]>(had.every, q.every, null) : "day", member: had.member && !!q.member }
      : { gone: q.gone, once: !!q.once, every: q.every, member: !!q.member, from: new Map() });
  }
  for (const d of drops(db)) {
    const from = out.get(d.id)!.from, stars = /^\d+/.exec(d.difficulty ?? "");
    const had = from.get(key(d.item)) ?? [];
    const one = { map: d.map, monster: inGame(d.monster), hp: d.hp, stars: stars ? Number(stars[0]) : null, many: d.many ?? 1, guess: d.how === "guess" };
    // A quest told on two pages names the same monster twice.
    if (!had.some((h) => JSON.stringify(h) === JSON.stringify(one))) from.set(key(d.item), [...had, one]);
  }
  db.close();
  return out;
}

/** A step of a quest no monster drops: `talk` when the page says to do something for it. `maps`: where the
 *  page puts the step, or else the quest. */
export type TalkStep = { quest: number; item: string; talk: boolean; maps: string[]; url: string; read: string };

export function talkSteps(file: string): TalkStep[] {
  const db = new Database(file, { readonly: true });
  const at = (where: string) => db.query(`select distinct lower(p.join_name) map from ${where} and p.join_name is not null order by map`);
  const step = at("need_told t join place p on p.page = t.slug where t.need = ?"), quest = at("quest_place x join place p on p.page = x.slug where x.quest = ?");
  const maps = (found: unknown[]) => (found as { map: string }[]).map((f) => f.map);
  const rows = db.query(`select i.id, q.id quest, q.page, w.read_at read, n.id need, n.name item, exists (select 1 from need_told t where t.need = n.id and t.how = 'do') talk
      from quest_id i join quest q on q.id = i.quest join page w on w.slug = q.page join quest_need n on n.quest = q.id
      where i.sure = 1 and not exists (select 1 from need_from f where f.need = n.id)
        and not exists (select 1 from need_told t where t.need = n.id and t.how = 'drop')
      order by i.id, n.n, q.page`).all() as { id: number; quest: number; page: string; read: string; need: number; item: string; talk: number }[];
  const out = rows.map((r) => {
    const own = maps(step.all(r.need));
    return { quest: r.id, item: r.item, talk: !!r.talk, maps: own.length ? own : maps(quest.all(r.quest)), url: `https://aqwwiki.wikidot.com/${r.page}`, read: r.read.slice(0, 10) };
  });
  db.close();
  return out;
}
