// Builds bot/data/aio/reputation-farms.json: every repeatable quest that raises a reputation, and
// what it takes. Points and quest givers come from reputations.json (the wiki), items and
// monsters from the saved quest giver pages (the wiki) and our lists. Nothing is guessed: a farm
// that misses a fact keeps its place and says what is missing.
// The wiki database (scripts/aqw-wiki) adds what is gone, done once or in season, and where an item
// drops when nothing else says so. A place that is only a guess is written down as one (`guess`),
// and its farm is never run.
//   bun scripts/aio-facts/farms.ts <lists folder> [saved giver pages] [saved place and monster pages] [wiki database]
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { csvRows, json } from "./build";
import { type Asks, parseGiver, parseNotes, parsePlace, type Saved } from "./parse";
import { bare, homesOf, key, placer, sharedNames } from "./places";
import { type Source, type WikiFacts, hitPoints, wikiFacts , HUGE } from "./wiki-facts";

type Row = Record<string, string>;
export type Lists = { quests: Row[]; items: Row[]; drops: Row[]; monsters: Row[] };
export type Giver = { url: string; read: string; asks: Asks[] };
export type Place = { name: string; joins: string[]; monsters: string[] };
export type Home = { name: string; places: string[] };
// An item a monster's page says drops only during some quests.
export type Note = { monster: string; item: string; quests: string[]; url: string; read: string };
type WikiQuest = { name: string; from: string; rep: number | null; daily: boolean; memberOnly: boolean; rare: boolean; seasonal: boolean };
type WikiReputation = { name: string; url: string; read: string; quests: WikiQuest[] };
type Step = { map: string | null; monsters: string[]; item: string; count: number; temp: boolean; guess?: string };

// A monster this strong may need a group, so a place known only from the wiki stays a guess.
const ultra = (monster: string) => /\bultra\b/i.test(monster);
// This many hit points is a boss for a group, whatever its name.
const strong = (s: Source) => ultra(s.monster) || ((s.hp ?? 30000) >= 30000 && (s.stars ?? 5) >= 4);

const RANKS = [0, 900, 3600, 10000, 22500, 44100, 78400, 129600, 202500, 302500];
const rankFor = (points: number) => Math.max(1, RANKS.findIndex((_, i) => points <= RANKS[i]) + 1 || 10);
// A reputation page may end a quest's name with a colon.
const questKey = (s: string) => key(s).replace(/\s*:$/, "");
const faction = (name: string) => bare(name.replace(/ Faction$/i, ""));

function group<T>(rows: T[], by: (r: T) => string): Map<string, T[]> {
  const out = new Map<string, T[]>();
  for (const r of rows) out.set(by(r), [...(out.get(by(r)) ?? []), r]);
  return out;
}

// "Snow Globe x3; Shard x1" as names and counts.
const asked = (text: string) =>
  text.replace(/&amp;?/g, "&").split(";").map((s) => s.trim()).filter(Boolean).map((s) => {
    const m = /^(.*?) x([\d,]+)$/.exec(s);
    return { item: m ? m[1] : s, count: m ? Number(m[2].replace(/,/g, "")) : 1 };
  });

export function farms(reputations: WikiReputation[], lists: Lists, givers: Giver[] = [], places: Place[] = [], stands: Home[] = [], notes: Note[] = [], wiki: Map<number, WikiFacts> = new Map(), hp: Map<string, number> = new Map()) {
  const known = new Set(lists.monsters.map((m) => `${m.map}|${key(m.monster)}`));
  const maps = new Set(lists.monsters.map((m) => m.map));
  const quests = group(lists.quests, (q) => questKey(q.name));
  const items = group(lists.items, (i) => key(i.name));
  const drops = group(lists.drops, (d) => key(d.item_or_objective));
  const shared = sharedNames(lists);
  const { joinsOf, told, spots: met } = placer(lists, places, stands);
  const pages = group(givers.flatMap((g) => g.asks.map((a) => ({ ...a, url: g.url, read: g.read }))), (a) => questKey(a.name));

  // Where the monsters of one item are met, best place first.
  const spots = (item: string, quest: string, page: Asks | undefined, droppedBy: string[] = []) => {
    const found = new Map<string, Set<string>>();
    const add = (map: string, monster: string) => found.set(map, (found.get(map) ?? new Set()).add(monster));
    const near = new Set((page?.where ?? []).flatMap(joinsOf));
    const words = page ? told(page) : new Set<string>();
    const wiki = droppedBy.flatMap((monster) => met(monster, near, words));
    // A row under a name that several quests' items share may be about another quest. The page of
    // this quest comes first; without it the row stays, unless its monster's page names another quest.
    const other = (d: Row) => {
      const said = notes.filter((n) => key(n.item) === key(item) && key(n.monster) === key(d.monster)).flatMap((n) => n.quests);
      return said.length > 0 && !said.some((q) => questKey(q) === questKey(quest));
    };
    const ours = (drops.get(key(item)) ?? []).filter((d) => !shared.has(key(item)) || (wiki.length ? wiki.some((w) => w.map === d.map) : !other(d)));
    for (const d of ours) add(d.map, d.monster);
    for (const w of wiki) add(w.map, w.monster);
    return { found, near, sure: new Set(ours.map((d) => d.map)) };
  };

  const idOf = (r: WikiReputation) => {
    const votes = new Map<number, number>();
    for (const w of r.quests) {
      const ids = new Set((quests.get(questKey(w.name)) ?? []).map((q) => Number(q.faction_id)).filter((id) => id > 1));
      for (const id of ids) votes.set(id, (votes.get(id) ?? 0) + 1);
    }
    const best = [...votes].sort((a, b) => b[1] - a[1] || a[0] - b[0]);
    return best.length && best[0][1] !== best[1]?.[1] ? best[0][0] : null;
  };

  return reputations.map((r) => {
    const id = idOf(r);
    const table = r.quests.flatMap((w) => {
      const named = (quests.get(questKey(w.name)) ?? []).filter((q) => id !== null && Number(q.faction_id) === id);
      const page = (pages.get(questKey(w.name)) ?? []).find((a) => a.rep.some((p) => faction(p.faction) === faction(r.name) && (w.rep === null || p.points === w.rep)));
      // Several quests of one name: the one that asks for what the page asks for.
      const asks = (q: Row) => asked(q.requirements).map((a) => key(a.item)).sort().join(";");
      const pageAsks = page?.items.map((i) => key(i.name)).sort().join(";");
      const quest = named.length === 1 ? named[0] : named.find((q) => asks(q) === pageAsks);
      if (w.rare || quest?.once === "true") return []; // gone, or done once: not a farm
      const facts = quest && wiki.get(Number(quest.quest_id));
      if (facts?.gone === "rare" || facts?.gone === "pseudo") return [];
      const missing: string[] = [];
      if (facts?.gone === "unclear") missing.push("whether the quest is still there: its wiki pages disagree");
      if (facts?.once) missing.push("whether it can be done again: the wiki says only once");
      if (!quest) missing.push(named.length ? "which of the quests of this name it is" : "the quest's number");
      if (w.rep === null) missing.push("points per turn-in");
      const wanted = quest?.requirements ? asked(quest.requirements) : (page?.items ?? []).map((i) => ({ item: i.name, count: i.count }));
      if (!wanted.length) missing.push("what the quest asks for");
      const looked = wanted.map((want, at) => {
        const onPage = page?.items.find((i) => key(i.name) === key(want.item))
          ?? (page?.items.length === wanted.length && page.items[at].count === want.count ? page.items[at] : undefined);
        return { ...want, onPage, ...spots(want.item, w.name, page, onPage?.droppedBy) };
      }).map((l) => {
        // Many monsters share a name. Where the wiki names the very one, only its maps count, unless
        // our own drop list has the item there.
        const all = (facts?.from.get(key(l.item)) ?? []).filter((s) => maps.has(s.map));
        const exact = all.filter((s) => !s.guess), right = new Set(exact.map((s) => s.map));
        const kept = new Map([...l.found].filter(([map]) => !right.size || right.has(map) || l.sure.has(map)));
        if (kept.size) return { ...l, found: kept };
        // Nothing else says where it drops: the wiki's own monsters, on maps our lists meet them on.
        const met = all.filter((s) => known.has(`${s.map}|${key(s.monster)}`));
        const from = met.length || !l.found.size ? met : exact;
        // Mostly group bosses: the one weak monster among them is no safe way in.
        const bosses = from.filter(strong).length * 2 > from.length;
        const good = bosses ? [] : from.filter((s) => !s.guess && !strong(s));
        const found = new Map<string, Set<string>>();
        for (const s of good.length ? good : from) found.set(s.map, (found.get(s.map) ?? new Set()).add(s.monster));
        const first = bosses ? from.find(strong) : from[0];
        const guess = good.length || !first ? undefined
          : bosses || from.every(strong) ? `whether ${first.monster} can be beaten without a group` : `whether ${first.monster} drops ${l.item}`;
        // The weakest monster first, then the place with the most of them.
        const ease = new Map([...from].sort((a, b) => (a.hp ?? Infinity) - (b.hp ?? Infinity) || b.many - a.many).map((s, at) => [s.map, at] as const).reverse());
        return { ...l, found, guess, ease };
      });
      // One trip if it can be: the giver's own place, then the map with most of the items.
      const uses = (map: string) => looked.filter((l) => l.found.has(map)).length;
      const steps: Step[] = looked.map((l) => {
        const easy = (map: string) => ("ease" in l ? l.ease.get(map) : undefined) ?? 0;
        const best = [...l.found.keys()].sort((a, b) => Number(l.near.has(b)) - Number(l.near.has(a)) || uses(b) - uses(a) || Number(l.sure.has(b)) - Number(l.sure.has(a)) || easy(a) - easy(b) || a.localeCompare(b))[0];
        const kinds = new Set((items.get(key(l.item)) ?? []).map((i) => i.temp === "1"));
        if (!best) {
          const from = l.onPage?.droppedBy ?? [];
          missing.push(from.length ? `the map where ${from[0]} drops ${l.item}` : l.onPage?.other ? `${l.item} is not dropped by a monster` : `where ${l.item} comes from`);
        } else if (kinds.size !== 1) missing.push(`whether ${l.item} is gone after the turn-in`);
        // The plain monster where there is one; an Ultra or a huge one alone is a boss for a group.
        const huge = (m: string) => { const n = hp.get(`${best}|${key(m)}`) ?? 0; return n >= HUGE ? n : 0; };
        const all = best ? [...l.found.get(best)!].sort() : [], plain = all.filter((m) => !ultra(m) && !huge(m));
        const boss = plain.length || !all.length ? undefined : huge(all[0]) ? `${all[0]} (${huge(all[0]).toLocaleString("en-US")} HP)` : all[0];
        const guess = (boss?.endsWith("HP)") || !("guess" in l) ? undefined : l.guess) ?? (boss ? `whether ${boss} can be beaten without a group` : undefined);
        if (guess) missing.push(guess);
        // A chain line reads a comma as a second item (docs/QUEST-CHAINS.md).
        if (l.item.includes(",")) missing.push(`a chain line can't hold ${l.item}: its name has a comma`);
        return { map: best ?? null, monsters: best ? (plain.length ? plain : all) : l.onPage?.droppedBy ?? [], item: l.item, count: l.count, temp: kinds.size === 1 && kinds.has(true), ...(guess ? { guess } : {}) };
      });
      const says = quest ? quest.member === "true" || w.memberOnly : w.memberOnly || null;
      const flags = facts && facts.member !== says ? null : says; // the sources disagree: not known
      return [{
        quest: quest ? Number(quest.quest_id) : null,
        name: (quest?.name ?? w.name.replace(/\s*:$/, "")).trim(),
        giver: w.from,
        page: page?.url ?? r.url,
        read: page?.read ?? r.read,
        points: w.rep,
        daily: w.daily || !!facts?.every,
        seasonal: w.seasonal || facts?.gone === "seasonal",
        member: flags,
        level: quest ? Number(quest.level) : null,
        rank: rankFor(Number(quest?.faction_rep ?? 0)),
        steps,
        missing,
      }];
    });
    // The same quest can be listed under two givers.
    const seen = new Set<number>();
    const once = table.filter((f) => f.quest === null || (!seen.has(f.quest) && seen.add(f.quest)));
    const missing = once.some((f) => !f.missing.length) ? []
      : [once.length ? "no repeatable quest whose items, monsters and maps are all known" : "no repeatable quest on its page"];
    return { name: r.name.replace(/ Faction$/, ""), id, page: r.url, read: r.read, farms: once, missing };
  });
}

export async function lists(folder: string): Promise<Lists> {
  const read = async (f: string) => csvRows(await Bun.file(join(folder, f)).text());
  // Some monster names in our lists end in a space.
  const met = async (f: string) => (await read(f)).map((r) => ({ ...r, monster: r.monster.trim() }));
  return { quests: await read("quests.csv"), items: await read("items.csv"), drops: await met("drops-from-scripts.csv"), monsters: await met("monsters-by-map.csv") };
}

const saved = async (dir?: string): Promise<Saved[]> =>
  dir && existsSync(dir) ? Promise.all(readdirSync(dir).filter((f) => f.endsWith(".json")).sort().map((f) => Bun.file(join(dir, f)).json())) : [];

if (import.meta.main) {
  const [folder, giverPages, placePages, database] = process.argv.slice(2);
  const to = join(import.meta.dir, "../../bot/data/aio");
  const { reputations } = await Bun.file(join(to, "reputations.json")).json();
  const givers = (await saved(giverPages)).map((s) => ({ url: s.url, read: s.read, asks: parseGiver(s) }));
  const pages = await saved(placePages);
  const places = pages.map((s) => ({ name: s.name ?? "", ...parsePlace(s) }));
  const stands = pages.flatMap(homesOf);
  const notes = pages.flatMap((s) => parseNotes(s).map((n) => ({ ...n, monster: s.name ?? "", url: s.url, read: s.read })));
  const table = farms(reputations, await lists(folder), givers, places, stands, notes, database ? wikiFacts(database) : undefined, database ? hitPoints(database) : undefined);
  await Bun.write(join(to, "reputation-farms.json"), json("reputations", table));
  const whole = table.filter((r) => !r.missing.length).length;
  console.log(`reputations ${table.length}, with a whole farm ${whole}, farms ${table.flatMap((r) => r.farms).length}, whole ${table.flatMap((r) => r.farms).filter((f) => !f.missing.length).length}`);
}
