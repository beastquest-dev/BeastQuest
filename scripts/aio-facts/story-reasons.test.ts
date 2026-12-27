import { expect, test } from "bun:test";
import type { Lists } from "./farms";
import { storyReasons } from "./story-reasons";
import type { TalkStep } from "./wiki-facts";

const quest = (quest_id: string, requirements: string, value = "1", once = "true") => ({ quest_id, name: `Q${quest_id}`, once, slot: "4", value, requirements });
const all = (quests: ReturnType<typeof quest>[], drops: Lists["drops"] = []) => ({ quests, drops, items: [], monsters: [] }) as Lists;
const step = (more: Partial<TalkStep> = {}): TalkStep => ({ quest: 1, item: "Ask the Baker", talk: true, maps: ["town"], url: "https://w/q", read: "2026-01-01", ...more });
const said = (a: Lists, s: TalkStep[]) => storyReasons(a, s).map((r) => r.reason);

test("a talk step says its map, or that the place is not known either", () => {
  const one = all([quest("1", "Ask the Baker x2")]);
  expect(storyReasons(one, [step()])).toEqual([
    { quest: 1, item: "Ask the Baker", reason: "a talk or click step in town whose number we don't know", url: "https://w/q", read: "2026-01-01" },
  ]);
  expect(said(one, [step(), step({ maps: ["dock"] })])).toEqual(["a talk or click step in dock or town whose number we don't know"]);
  expect(said(one, [step({ maps: [] })])).toEqual(["a talk or click step whose place and number we don't know"]);
});

test("no reason for a step the page says nothing of, one our lists place, or no story quest", () => {
  const one = all([quest("1", "Ask the Baker x2")]);
  expect(said(one, [step({ talk: false })])).toEqual([]);
  expect(said(one, [step(), step({ talk: false })])).toEqual([]);
  expect(said(one, [step({ item: "Bread" })])).toEqual([]);
  expect(said(all([quest("1", "Ask the Baker x2")], [{ map: "town", monster: "Rat", item_or_objective: "Ask the Baker" }]), [step()])).toEqual([]);
  expect(said(all([quest("1", "Ask the Baker x2", "1", "false")]), [step()])).toEqual([]);
});

test("the sword quest has a reason of its own, and only that quest", () => {
  const sword = (n: number) => step({ quest: n, item: "Default Sword", talk: false });
  expect(said(all([quest("2441", "Default Sword x1"), quest("7", "Default Sword x1", "2")]), [sword(2441), sword(7)])).toEqual([
    "the quest takes a Default Sword: buy one first (100 gold)",
  ]);
});
