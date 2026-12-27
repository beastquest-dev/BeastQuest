// Builds story-reasons.json: why our own chain cannot do a step of a story quest, in words a player
// can read, for the steps no map and monster are known for. A reason never makes a step count as known.
//   bun story-reasons.ts <lists folder> <the wiki database>
import { join } from "node:path";
import { json } from "./build";
import { type Lists, lists } from "./farms";
import { key } from "./places";
import { storySteps } from "./story-drops";
import { type TalkStep, talkSteps } from "./wiki-facts";

export type StoryReason = { quest: number; item: string; reason: string; url: string; read: string };

// Steps with a reason of their own: a rule of ours keeps the chain out, not a gap in what we know.
const OWN = new Map([
  // A chain must never hand in a weapon the character is wearing, and the story data can't say so.
  ["2441|default sword", "the quest takes a Default Sword: buy one first (100 gold)"],
]);

const names = (text: string) => text.split(";").map((s) => s.trim().replace(/ x[\d,]+$/, "")).filter(Boolean);

export function talkReason(maps: string[]): string {
  return maps.length
    ? `a talk or click step in ${maps.join(" or ")} whose number we don't know`
    : "a talk or click step whose place and number we don't know";
}

export function storyReasons(all: Lists, steps: TalkStep[]): StoryReason[] {
  const told = Map.groupBy(steps, (s) => `${s.quest}|${key(s.item)}`);
  const placed = new Set(all.drops.map((d) => key(d.item_or_objective)));
  const out: StoryReason[] = [];
  for (const q of storySteps(all.quests)) {
    for (const item of names(q.requirements)) {
      const pages = told.get(`${q.quest_id}|${key(item)}`);
      if (!pages || placed.has(key(item))) continue;
      const own = OWN.get(`${q.quest_id}|${item.toLowerCase()}`);
      // An item the page names without a word on how to get it has only a reason of our own.
      if (!own && !pages.every((p) => p.talk)) continue;
      const maps = [...new Set(pages.flatMap((p) => p.maps))].sort();
      out.push({ quest: Number(q.quest_id), item, reason: own ?? talkReason(maps), url: pages[0].url, read: pages[0].read });
    }
  }
  return out.sort((a, b) => a.quest - b.quest || (a.item < b.item ? -1 : 1));
}

if (import.meta.main) {
  const [folder, wikiFile] = process.argv.slice(2);
  const rows = storyReasons(await lists(folder), talkSteps(wikiFile));
  if (!rows.length) throw new Error("No reason was found; the file was not written.");
  await Bun.write(join(import.meta.dir, "../../bot/data/aio/story-reasons.json"), json("reasons", rows));
  console.log(`reasons ${rows.length}, quests ${new Set(rows.map((r) => r.quest)).size}, without a map ${rows.filter((r) => r.reason === talkReason([])).length}`);
}
