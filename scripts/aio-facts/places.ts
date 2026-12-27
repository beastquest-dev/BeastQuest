// Where a quest's monster is met, for farms.ts and story-drops.ts. A place belongs to a quest, not
// to an item name: two quests can want different items of one name (Frogzard Meat, Coffee Beans).
import type { Home, Lists, Place } from "./farms";
import { type Asks, parseMonster, type Saved } from "./parse";

export const key = (s: string) => s.toLowerCase().replace(/[‘’`]/g, "'").replace(/…/g, "...").replace(/\s+/g, " ").trim();
export const bare = (s: string) => key(s).replace(/\s*\((location|npc|monster|\d+)\)/g, "").replace(/[^a-z0-9]/g, "");
// The wiki tells pages of one name apart: "Slime (Level 15 (3))", "Goat (Monster)".
const tag = /\s*\((monster|npc|level|version|normal boss|\d+\)).*$/i;
const monsterKey = (s: string) => key(s).replace(tag, "");
// Quest pages and version tabs put the brackets differently: "(Level 2) (Version 1)", "(Level 2 (Version 1))".
const pageKey = (s: string) => key(s.replace(/[()]/g, " "));
const itemsOf = (text: string) => text.split(";").map((s) => key(s).replace(/ x[\d,]+$/, "")).filter(Boolean);

// The names that two or more items carry and two or more quests ask for. What is recorded under such
// a name alone doesn't say which quest it is about.
export function sharedNames(all: Lists): Set<string> {
  const ids = Map.groupBy(all.items, (i) => key(i.name));
  const quests = new Map<string, number>();
  for (const q of all.quests) for (const item of new Set(itemsOf(q.requirements))) quests.set(item, (quests.get(item) ?? 0) + 1);
  return new Set([...quests].filter(([name, n]) => n > 1 && new Set(ids.get(name)?.map((i) => i.item_id)).size > 1).map(([name]) => name));
}

// Where a monster stands, by its page. A page with a tab per version also says it for each version,
// under the name quests use: "Spider (Level 4)" takes the tabs "Level 4" and "Level 4 (Version 2)".
export function homesOf(saved: Saved): Home[] {
  const name = saved.name ?? "";
  const labels = [...(saved.html.match(/<ul class="yui-nav">[\s\S]*?<\/ul>/)?.[0] ?? "").matchAll(/<em>([^<]+)<\/em>/g)].map((m) => m[1].trim());
  const starts = [...saved.html.matchAll(/<div id="wiki-tab-0-\d+"/g)].map((m) => m.index);
  const all = [{ name, places: parseMonster(saved) }];
  if (labels.length !== starts.length) return all;
  return all.concat(labels.flatMap((label, i) => {
    const places = parseMonster({ ...saved, html: saved.html.slice(starts[i], starts[i + 1]) });
    const short = label.replace(/\s*\(version \d+\)$/i, "");
    return [...new Set([label, short])].map((l) => ({ name: `${name} (${l})`, places }));
  }));
}

// Finds the maps a place name stands for, and where a monster of a quest is met.
export function placer(all: Lists, places: Place[], stands: Home[]) {
  const maps = new Set(all.monsters.map((m) => m.map));
  const homes = Map.groupBy(all.monsters, (m) => monsterKey(m.monster));
  const joins = new Map(places.filter((p) => p.joins.length).map((p) => [bare(p.name), p.joins]));
  // The /join names of a place the wiki names: its own page first, else a map of the same name.
  const joinsOf = (place: string) => joins.get(bare(place)) ?? [bare(place)].filter((m) => maps.has(m));

  // The maps the wiki itself puts one monster page in: that page's places, and the places listing it.
  const pagePlaces = new Map<string, Set<string>>();
  const puts = (monster: string, place: string) => {
    const at = pagePlaces.get(pageKey(monster)) ?? new Set();
    pagePlaces.set(pageKey(monster), at.add(place));
  };
  for (const s of stands) for (const place of s.places) puts(s.name, place);
  for (const p of places) for (const monster of p.monsters) puts(monster, p.name);
  const wikiMaps = (monster: string) => [...new Set([...(pagePlaces.get(pageKey(monster)) ?? [])].flatMap(joinsOf))];

  // The maps a quest's own words send the player to: "meat from Greenguardwest", "the scarecrows in
  // the /farm", "in Willowcreek or Nexus". A bare word is no place: "Dage" and "void" are map names
  // too. So it takes a slash, or a name with a capital after a word like "from" or "go to". "They made
  // their way to Dwarfhold" is a story, and "complete quests in Frostdeep" is about another quest.
  const told = (ask: Asks) => {
    const words = (ask.text ?? "").split(/\s+/).filter(Boolean);
    const found = new Set<string>();
    let end = -1; // the word after the last place named
    const sends = /^(go|going|back|travel|travell?ing|head|heading|return|returning)$/i;
    const leads = (link: number) => {
      const word = words[link] ?? "";
      if (/^(from|in|into|at|near|inside)$/i.test(word) || word === "To") return true;
      return word === "to" ? sends.test(words[link - 1] ?? "") : /^(or|and)$/i.test(word) && link === end;
    };
    for (let i = 0; i < words.length; i++) {
      const link = words[i - 1]?.toLowerCase() === "the" ? i - 2 : i - 1;
      if (/quests?$/i.test(words[link - 1] ?? "")) continue;
      const slash = /^\W*\/[a-z0-9]+/i.test(words[i]);
      const named = /^[A-Z0-9]/.test(words[i]) && leads(link);
      if (!slash && !named) continue;
      for (const n of slash ? [1] : [3, 2, 1]) {
        const maps = i + n <= words.length ? joinsOf(words.slice(i, i + n).join(" ")) : [];
        if (!maps.length) continue;
        for (const map of maps) found.add(map);
        end = i + n;
        break;
      }
    }
    return found;
  };

  // Where one monster of a quest is met, by the name our lists give it on that map. The quest's own
  // words only choose between maps where the monster stands; then the version the page names; then
  // the giver's place; then the monster's only home; then where the wiki puts its page.
  const spots = (monster: string, near: Set<string>, words = new Set<string>()) => {
    const known = homes.get(monsterKey(monster)) ?? [];
    const at = [...new Set(known.map((h) => h.map))];
    const page = wikiMaps(monster);
    const version = /\((level|version)/i.test(monster) ? page : [];
    const said = [...new Set([...at, ...page])].filter((m) => words.has(m));
    const choices = [
      said.filter((m) => version.includes(m)), said,
      version.filter((m) => near.has(m)), version,
      at.filter((m) => near.has(m)), at.length === 1 ? at : [], page,
    ];
    return (choices.find((c) => c.length) ?? []).map((map) => ({
      map, monster: (known.find((h) => h.map === map)?.monster ?? monster.replace(tag, "")).trim(),
    }));
  };
  return { joinsOf, told, spots };
}
