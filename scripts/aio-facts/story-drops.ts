// Builds story-drops.json: which monster on which map drops what a story quest asks for, where our
// own lists don't say. From saved wiki pages of quest givers, places and monsters. The placing rule
// is the one in farms.ts. Nothing is guessed: a monster no source puts on one place is left out.
// Also builds story-quests.json: the story quests our own list gives no items for, where the page
// names every item, its amount and its monsters, and all of them stand on one map.
//   bun story-drops.ts <lists folder> <saved giver pages, comma separated> [saved place and monster pages, comma separated] [the wiki database]
import { existsSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { json } from "./build";
import { type Giver, type Home, type Lists, type Note, lists, type Place } from "./farms";
import { parseGiver, parseNotes, parsePlace, type Saved } from "./parse";
import { homesOf, key, placer, sharedNames } from "./places";
import { type WikiDrop, wikiDrops } from "./wiki-facts";

// `quests`: the story quests whose page says so. Another quest's item of the same name can drop elsewhere.
export type StoryDrop = { item: string; map: string; monster: string; quests: number[]; url: string; read: string };
export type StoryQuest = {
  id: number; name: string; map: string; monsters: string[]; items: { name: string; count: number }[]; url: string; read: string;
};

const names = (text: string) => text.split(";").map((s) => s.trim().replace(/ x[\d,]+$/, "")).filter(Boolean);

// The steps of every story: its one-time quests, and the repeatable quests up to the last of them,
// because the game also gates those by slot and value. The same rule as bot/src/aio/facts.rs.
export function storySteps(quests: Lists["quests"]): Lists["quests"] {
  const last = new Map<string, number>();
  for (const q of quests) {
    if (q.once === "true" && Number(q.slot) >= 0) last.set(q.slot, Math.max(last.get(q.slot) ?? 0, Number(q.value)));
  }
  return quests.filter((q) => q.once === "true"
    ? Number(q.slot) >= 0
    : Number(q.slot) > 0 && Number(q.value) > 0 && Number(q.value) <= (last.get(q.slot) ?? 0));
}

export function storyDrops(all: Lists, givers: Giver[], places: Place[] = [], stands: Home[] = [], notes: Note[] = [], wiki: WikiDrop[] = []): StoryDrop[] {
  // Our own row settles an item, unless another quest wants an item of the same name.
  const shared = sharedNames(all);
  const known = new Set(all.drops.map((d) => key(d.item_or_objective)).filter((name) => !shared.has(name)));
  const { joinsOf, told, spots } = placer(all, places, stands);

  // The items each story quest asks for, by quest name.
  const wanted = new Map<string, { id: number; items: Set<string> }[]>();
  for (const q of storySteps(all.quests)) {
    const items = new Set(names(q.requirements).map(key));
    if (items.size) wanted.set(key(q.name), [...(wanted.get(key(q.name)) ?? []), { id: Number(q.quest_id), items }]);
  }

  const out = new Map<string, StoryDrop>();
  const add = (item: string, spot: { map: string; monster: string }, quests: number[], page: { url: string; read: string }) => {
    const id = [key(item), spot.map, key(spot.monster)].join("|");
    const row = out.get(id) ?? { item, ...spot, quests: [], url: page.url, read: page.read };
    row.quests = [...new Set([...row.quests, ...quests])].sort((a, b) => a - b);
    out.set(id, row);
  };
  for (const giver of givers) {
    for (const ask of giver.asks) {
      // The page's quest is ours only when it lists every item ours asks for.
      const listed = new Set(ask.items.map((i) => key(i.name)));
      const ours = (wanted.get(key(ask.name)) ?? []).filter((w) => [...w.items].every((i) => listed.has(i)));
      const near = new Set(ask.where.flatMap(joinsOf));
      const words = told(ask);
      for (const item of ask.items) {
        const quests = ours.filter((w) => w.items.has(key(item.name))).map((w) => w.id);
        if (known.has(key(item.name)) || !quests.length) continue;
        for (const spot of item.droppedBy.flatMap((m) => spots(m, near, words))) add(item.name, spot, quests, giver);
      }
    }
  }
  // What no giver page places, a monster page may: "Dropped during the ... quest".
  const placed = new Set([...out.values()].flatMap((row) => row.quests.map((id) => `${id}|${key(row.item)}`)));
  for (const note of notes) {
    if (known.has(key(note.item))) continue;
    const quests = note.quests.flatMap((name) => wanted.get(key(name)) ?? [])
      .filter((w) => w.items.has(key(note.item)) && !placed.has(`${w.id}|${key(note.item)}`)).map((w) => w.id);
    if (quests.length) for (const spot of spots(note.monster, new Set())) add(note.item, spot, quests, note);
  }
  // What is still without a place, the wiki database may know, by the quest's number.
  const asked = new Map([...wanted.values()].flat().map((w) => [w.id, w.items]));
  for (const row of out.values()) for (const id of row.quests) placed.add(`${id}|${key(row.item)}`);
  for (const w of wiki) {
    const item = key(w.item);
    if (known.has(item) || !asked.get(w.quest)?.has(item) || placed.has(`${w.quest}|${item}`)) continue;
    add(w.item, { map: w.map, monster: w.monster }, [w.quest], w);
  }
  return [...out].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, row]) => row);
}

export function storyQuests(all: Lists, givers: Giver[], places: Place[] = [], stands: Home[] = []): StoryQuest[] {
  const { joinsOf, told, spots } = placer(all, places, stands);
  const named = Map.groupBy(all.quests, (q) => key(q.name));
  const asks = Map.groupBy(givers.flatMap((g) => g.asks.map((ask) => ({ ...ask, url: g.url, read: g.read }))), (a) => key(a.name));
  const out: StoryQuest[] = [];
  for (const q of storySteps(all.quests)) {
    if (names(q.requirements).length) continue;
    const pages = asks.get(key(q.name)) ?? [];
    // A name two quests share, or two pages tell differently, does not say which quest is meant.
    if (named.get(key(q.name))?.length !== 1 || !pages.length) continue;
    if (new Set(pages.map((p) => JSON.stringify(p.items))).size !== 1) continue;
    const [page] = pages;
    // An item with another way beside its monsters is a click or a talk, which no hunt settles.
    if (!page.items.length || page.items.some((i) => !i.droppedBy.length || i.other || !(i.count > 0))) continue;
    const near = new Set(page.where.flatMap(joinsOf));
    const met = page.items.map((i) => i.droppedBy.flatMap((m) => spots(m, near, told(page))));
    const on = [...new Set(met[0].map((s) => s.map))].filter((map) => met.every((at) => at.some((s) => s.map === map)));
    if (on.length !== 1) continue;
    out.push({
      id: Number(q.quest_id), name: q.name, map: on[0],
      monsters: [...new Set(met.flat().filter((s) => s.map === on[0]).map((s) => s.monster))],
      items: page.items.map(({ name, count }) => ({ name, count })), url: page.url, read: page.read,
    });
  }
  return out.sort((a, b) => a.id - b.id);
}

if (import.meta.main) {
  const [folder, giverDirs = "", placeDirs = "", wikiFile = ""] = process.argv.slice(2);
  const saved = async (dirs: string): Promise<Saved[]> => {
    const dirsThere = dirs.split(",").filter((d) => d && existsSync(d));
    const files = dirsThere.flatMap((d) => readdirSync(d).filter((f) => f.endsWith(".json")).sort().map((f) => join(d, f)));
    return Promise.all(files.map((f) => Bun.file(f).json()));
  };
  const givers = (await saved(giverDirs)).map((s) => ({ url: s.url, read: s.read, asks: parseGiver(s) }));
  const pages = await saved(placeDirs);
  const places = pages.map((s) => ({ name: s.name ?? "", ...parsePlace(s) }));
  const stands = pages.flatMap(homesOf);
  const notes = pages.flatMap((s) => parseNotes(s).map((n) => ({ ...n, monster: s.name ?? "", url: s.url, read: s.read })));
  const ours = await lists(folder);
  const rows = storyDrops(ours, givers, places, stands, notes, wikiFile ? wikiDrops(wikiFile) : []);
  const quests = storyQuests(ours, givers, places, stands);
  if (!rows.length) throw new Error("No drop was found; the file was not written.");
  await Bun.write(join(import.meta.dir, "../../bot/data/aio/story-drops.json"), json("drops", rows));
  await Bun.write(join(import.meta.dir, "../../bot/data/aio/story-quests.json"), json("quests", quests));
  console.log(`givers ${givers.length}, rows ${rows.length}, items ${new Set(rows.map((r) => key(r.item))).size}, quests ${quests.length}`);
}
