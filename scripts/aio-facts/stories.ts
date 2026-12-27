// Writes bot/data/aio/stories.json: a name, wiki page and date for each story slot.
// usage: bun scripts/aio-facts/stories.ts <pages.json> <quests.csv> <date YYYYMMDD>
// pages.json maps a wiki path to {title, tags, links: [[text, href]], text}: the Book of Lore pages,
// the pages they link to, and the quest pages those link to.
import { join } from "node:path";
import { csvRows } from "./build";

export type Page = { title?: string; tags: string[]; links: [string, string][]; text: string };
export type Note = { name: string; page: string; checked: string; season: string; months: number[]; closed: string };

const SITE = "http://aqwwiki.wikidot.com";
// The months a holiday's quests are open in. A holiday not listed here stays unknown, which skips nothing.
const HOLIDAYS: [RegExp, number[]][] = [
  [/mogloween/i, [10, 11]],
  [/frostval/i, [12, 1]],
  [/new ?year/i, [12, 1]],
  [/cornycopia|harvest/i, [11]],
  [/^love$/i, [2]],
  [/^pollution$/i, [4]],
];

const norm = (s: string) => s.toLowerCase().replace(/[’‘]/g, "'").replace(/\s+/g, " ").trim();
const bare = (href: string) => href.split("#")[0];
const isQuestPage = (href: string) => /quest/.test(href) && !/^\/(system:|quests$|search)/.test(href);

// The storylines the Book of Lore lists, in its order, each with the quest pages behind it.
export function storylines(pages: Record<string, Page>) {
  const out: { name: string; pages: string[] }[] = [];
  const seen = new Set<string>();
  const lore = Object.keys(pages).filter((p) => p.startsWith("/book-of-lore")).sort();
  for (const [name, href] of lore.flatMap((p) => pages[p].links)) {
    const path = bare(href);
    const story = path.startsWith("/story:");
    if (!name || seen.has(path) || !(story || isQuestPage(path))) continue;
    seen.add(path);
    const behind = story ? (pages[path]?.links ?? []).map(([, h]) => bare(h)).filter(isQuestPage) : [path];
    out.push({ name, pages: [...new Set(behind)].filter((p) => pages[p]) });
  }
  return out;
}

// `slots` maps a slot to the names of its quests, in order. A storyline names a slot when one of its
// pages has most of those quests.
export function notes(pages: Record<string, Page>, slots: Map<number, string[]>, checked: string) {
  // Quest tab names run together in a page's text, so a name is looked for anywhere in it.
  const texts = new Map(Object.entries(pages).map(([p, v]) => [p, norm(v.text)]));
  const found = new Map<number, { name: string; page: string }>();
  const lore = storylines(pages);
  // Storylines linked to different parts of one quest page cannot be told apart by the page.
  const shared = new Map<string, Set<string>>();
  for (const [name, href] of Object.entries(pages).filter(([p]) => p.startsWith("/book-of-lore")).flatMap(([, v]) => v.links)) {
    shared.set(bare(href), (shared.get(bare(href)) ?? new Set()).add(name));
  }
  for (const [slot, quests] of slots) {
    let best = 0.6;
    for (const s of lore) {
      for (const page of s.pages) {
        const hits = quests.filter((q) => texts.get(page)!.includes(norm(q)));
        // One short name turns up in unrelated prose, so it is not enough on its own.
        if (hits.length < 2 && !(quests.length === 1 && hits[0]?.length >= 12)) continue;
        const share = hits.length / quests.length;
        if (share > best || (share === best && !found.has(slot))) {
          best = share;
          const title = pages[page].title?.replace(/ - AQW$/, "");
          found.set(slot, { name: shared.get(page)?.size! > 1 && title ? title : s.name, page });
        }
      }
    }
  }
  const uses = new Map<string, number>();
  for (const f of found.values()) uses.set(f.name, (uses.get(f.name) ?? 0) + 1);
  const out: Record<number, Note> = {};
  for (const slot of [...found.keys()].sort((a, b) => a - b)) {
    const { name, page } = found.get(slot)!;
    const tags = pages[page].tags;
    // Only a page the wiki tags seasonal is skipped outside its months.
    const seasonal = tags.includes("seasonal");
    const holiday = seasonal ? HOLIDAYS.find(([re]) => re.test(name)) : undefined;
    out[slot] = {
      name: uses.get(name)! > 1 ? `${name}: ${slots.get(slot)![0]}` : name,
      page: SITE + page,
      checked,
      season: seasonal ? name : "",
      months: holiday?.[1] ?? [],
      closed: tags.includes("rare") ? "the wiki lists its quests as rare, no longer offered" : "",
    };
  }
  return out;
}

// The one-time quests of each story slot.
export function slotQuests(csv: string) {
  const slots = new Map<number, string[]>();
  for (const q of csvRows(csv)) {
    const slot = Number(q.slot);
    if (slot >= 0 && q.once === "true") slots.set(slot, [...(slots.get(slot) ?? []), q.name]);
  }
  return slots;
}

if (import.meta.main) {
  const [saved, quests, checked] = process.argv.slice(2);
  if (!checked) throw new Error("usage: bun scripts/aio-facts/stories.ts <pages.json> <quests.csv> <date YYYYMMDD>");
  const slots = slotQuests(await Bun.file(quests).text());
  const out = notes(await Bun.file(saved).json(), slots, checked);
  await Bun.write(join(import.meta.dir, "../../bot/data/aio/stories.json"), JSON.stringify({ slots: out }, null, 1) + "\n");
  console.log(`named ${Object.keys(out).length} of ${slots.size} story slots`);
}
