import { expect, test } from "bun:test";
import type { Giver, Lists } from "./farms";
import { homesOf, sharedNames } from "./places";
import { storyDrops, storyQuests, storySteps } from "./story-drops";

const quest = (name: string, requirements: string, more = {}) => ({ quest_id: "1", name, once: "true", slot: "4", value: "2", requirements, ...more });
const lists: Lists = {
  quests: [
    quest("Lost Flour", "Flour x3; Known Bun x1"),
    quest("Two Names", "Salt x1; Pepper x1"),
    quest("Every Day", "Sugar x2", { once: "false", value: "3" }),
    quest("No Story", "Honey x2", { slot: "-1" }),
  ],
  items: [],
  drops: [{ map: "mill", monster: "Miller", item_or_objective: "Known Bun" }],
  monsters: [
    { map: "oven", monster: "Bun Beast" }, { map: "cave", monster: "Bun Beast" },
    { map: "mill", monster: "Miller" },
    { map: "hill", monster: "Rat" }, { map: "dock", monster: "Rat" },
  ],
};
const asked = (name: string, ...droppedBy: string[]) => ({ name, count: 1, droppedBy, other: null });
const ask = (name: string, where: string[], ...items: ReturnType<typeof asked>[]) => ({ name, where, requirements: "", items, rep: [] });
const giver = (...asks: ReturnType<typeof ask>[]): Giver[] => [{ url: "https://w/cook", read: "2026-02-02", asks }];
const flour = (...from: string[]) => [asked("Flour", ...from), asked("Known Bun", "Bun Beast")];
const at = (rows: { item: string; map: string; monster: string }[]) => rows.map((r) => `${r.item}: ${r.monster} on ${r.map}`);

test("a missing drop is placed on the quest giver's own map, with its page and date", () => {
  expect(storyDrops(lists, giver(ask("Lost Flour", ["Oven"], ...flour("Bun Beast"))))).toEqual([
    { item: "Flour", map: "oven", monster: "Bun Beast", quests: [1], url: "https://w/cook", read: "2026-02-02" },
  ]);
});

test("quests that share an item name each keep their own drop", () => {
  const two = { ...lists, quests: [quest("Lost Flour", "Flour x3"), quest("More Flour", "Flour x9", { quest_id: "7" })] };
  const rows = storyDrops(two, giver(ask("Lost Flour", ["Oven"], asked("Flour", "Bun Beast")), ask("More Flour", ["Mill"], asked("Flour", "Miller"))));
  expect(rows.map((r) => [r.map, r.quests])).toEqual([["mill", [7]], ["oven", [1]]]);
});

test("an item our own lists already place is left to them", () => {
  const rows = storyDrops(lists, giver(ask("Lost Flour", ["Oven"], ...flour("Bun Beast"))));
  expect(rows.some((r) => r.item === "Known Bun")).toBe(false);
});

test("a monster with one map needs no help, one with several stays unknown", () => {
  expect(at(storyDrops(lists, giver(ask("Lost Flour", ["Nowhere"], ...flour("Miller")))))).toEqual(["Flour: Miller on mill"]);
  expect(storyDrops(lists, giver(ask("Lost Flour", ["Nowhere"], ...flour("Rat"))))).toEqual([]);
});

test("a place page or a monster page settles which map it is", () => {
  const page = giver(ask("Lost Flour", ["Nowhere"], ...flour("Rat")));
  const docks = { name: "The Docks", joins: ["dock"], monsters: ["Rat"] };
  expect(at(storyDrops(lists, page, [docks]))).toEqual(["Flour: Rat on dock"]);
  expect(at(storyDrops(lists, page, [{ ...docks, monsters: [] }], [{ name: "Rat", places: ["The Docks"] }]))).toEqual(["Flour: Rat on dock"]);
});

test("a quest whose items differ from ours is not the same quest", () => {
  expect(storyDrops(lists, giver(ask("Two Names", ["Oven"], asked("Salt", "Bun Beast"))))).toEqual([]);
});

test("only story quests count, and an item nobody drops stays out", () => {
  const rows = storyDrops(lists, giver(
    ask("Every Day", ["Oven"], asked("Sugar", "Bun Beast")),
    ask("No Story", ["Oven"], asked("Honey", "Bun Beast")),
    ask("Two Names", ["Oven"], asked("Salt"), asked("Pepper")),
  ));
  expect(rows).toEqual([]);
});

test("a repeatable quest is a step up to the story's last one-time quest", () => {
  const step = (name: string, slot: string, value: string, once = "false") => quest(name, "", { slot, value, once });
  const steps = storySteps([
    step("Before", "4", "1"), step("Last", "4", "2", "true"), step("Same", "4", "2"), step("After", "4", "3"),
    step("No value", "4", "0"), step("No slot", "0", "1"), step("Only daily", "5", "1"),
  ]);
  expect(steps.map((q) => q.name)).toEqual(["Before", "Last", "Same"]);
  const daily = { ...lists, quests: [quest("Last", ""), quest("Every Day", "Sugar x2", { once: "false", value: "1" })] };
  expect(at(storyDrops(daily, giver(ask("Every Day", ["Oven"], asked("Sugar", "Bun Beast")))))).toEqual(["Sugar: Bun Beast on oven"]);
});

test("a monster page with a tab per version gives each version its own places", () => {
  const tab = (n: number, place: string) => `<div id="wiki-tab-0-${n}"><p><strong>Location:</strong> <a href="/x">${place}</a></p></div>`;
  const html = `<div id="page-content"><div class="yui-navset"><ul class="yui-nav"><li><a><em>Level 4 (Version 1)</em></a></li><li><a><em>Level 4 (Version 2)</em></a></li><li><a><em>Level 10</em></a></li></ul><div class="yui-content">${tab(0, "Cellar")}${tab(1, "Marsh")}${tab(2, "Grams")}</div></div></div>`;
  const homes = homesOf({ url: "u", name: "Spider", read: "2026-12-23", html });
  const at = (name: string) => homes.filter((h) => h.name === name).flatMap((h) => h.places);
  expect(at("Spider (Level 4)")).toEqual(["Cellar", "Marsh"]);
  expect(at("Spider (Level 10)")).toEqual(["Grams"]);
  expect(at("Spider (Level 5)")).toEqual([]);
});

test("the wiki's boss tag stays out of the monster name the game uses", () => {
  const page = giver(ask("Lost Flour", ["Nowhere"], ...flour("Rat (Normal Boss)")));
  const docks = { name: "The Docks", joins: ["dock"], monsters: ["Rat (Normal Boss)"] };
  expect(at(storyDrops(lists, page, [docks]))).toEqual(["Flour: Rat on dock"]);
});

const bare = (...more: ReturnType<typeof quest>[]): Lists => ({ ...lists, quests: [quest("Bare", ""), ...more] });
const bareAsk = (...items: ReturnType<typeof asked>[]) => ask("Bare", ["Oven"], ...items);

test("a quest our list has no items for takes them from the wiki", () => {
  expect(storyQuests(bare(), giver(bareAsk(asked("Crumb", "Bun Beast"))))).toEqual([
    { id: 1, name: "Bare", map: "oven", monsters: ["Bun Beast"], items: [{ name: "Crumb", count: 1 }], url: "https://w/cook", read: "2026-02-02" },
  ]);
});

test("our own items win, and a name two quests share is left out", () => {
  const page = giver(bareAsk(asked("Crumb", "Bun Beast")));
  expect(storyQuests({ ...lists, quests: [quest("Bare", "Crumb x9")] }, page)).toEqual([]);
  expect(storyQuests(bare(quest("Bare", "Crumb x9", { quest_id: "2", slot: "5" })), page)).toEqual([]);
});

test("a click item, a monster on no one map or two maps for one quest keeps it out", () => {
  expect(storyQuests(bare(), giver(bareAsk(asked("Crumb", "Bun Beast"), asked("Lever"))))).toEqual([]);
  expect(storyQuests(bare(), giver(bareAsk(asked("Tail", "Rat"))))).toEqual([]);
  expect(storyQuests(bare(), giver(bareAsk(asked("Crumb", "Bun Beast"), asked("Known Bun", "Miller"))))).toEqual([]);
});

test("two pages that disagree on the items keep the quest out", () => {
  const one = bareAsk(asked("Crumb", "Bun Beast"));
  expect(storyQuests(bare(), giver(one, bareAsk({ ...asked("Crumb", "Bun Beast"), count: 5 })))).toEqual([]);
});

// Two different items called Meat, one per quest, as Frogzard Meat is in quests 2631 and 4159.
const meats: Lists = {
  quests: [quest("Find Food", "Meat x3"), quest("Companions", "Meat x5", { quest_id: "7", slot: "-1" })],
  items: [{ item_id: "10", name: "Meat", temp: "1" }, { item_id: "20", name: "Meat", temp: "1" }],
  drops: [{ map: "dock", monster: "Rat", item_or_objective: "Meat" }],
  monsters: lists.monsters,
};
const says = (text: string, from = "Rat") => giver({ ...ask("Find Food", ["Nowhere"], asked("Meat", from)), text } as ReturnType<typeof ask>);

test("a name two items share is one two quests ask for, with an ID each", () => {
  expect([...sharedNames(meats)]).toEqual(["meat"]);
  expect([...sharedNames({ ...meats, items: meats.items.slice(1) })]).toEqual([]);
  expect([...sharedNames({ ...meats, quests: meats.quests.slice(1) })]).toEqual([]);
});

test("a place recorded for another quest's item does not hide this quest's own", () => {
  expect(storyDrops(meats, says("Bring back 3 chunks of meat from Hill."))).toEqual([
    { item: "Meat", map: "hill", monster: "Rat", quests: [1], url: "https://w/cook", read: "2026-02-02" },
  ]);
  const one = { ...meats, items: meats.items.slice(1) };
  expect(storyDrops(one, says("Bring back 3 chunks of meat from Hill."))).toEqual([]);
});

test("the quest's own words choose between maps with the same monster", () => {
  for (const text of ["The rats in the /hill have it.", "Go to Hill for me.", "I'm traveling to Hill today.", "To Hill with you!", "Look near the Hill, friend."])
    expect([text, at(storyDrops(meats, says(text)))]).toEqual([text, ["Meat: Rat on hill"]]);
  expect(at(storyDrops(meats, says("Rats live in Hill or Dock.")))).toEqual(["Meat: Rat on dock", "Meat: Rat on hill"]);
});

test("a story, another quest's place or a bare word is not a place to go", () => {
  for (const text of ["They made their way to Hill long ago.", "Finish the quests in Hill first.", "Run up that hill.", "Old Hill sent me."])
    expect([text, storyDrops(meats, says(text))]).toEqual([text, []]);
});

test("a monster page's note names the quest an item drops for", () => {
  const note = { monster: "Bun Beast", item: "Meat", quests: ["Find Food"], url: "https://w/bun-beast", read: "2026-03-03" };
  const cave = { ...meats, monsters: [{ map: "cave", monster: "Bun Beast" }] };
  expect(storyDrops(cave, [], [], [], [note])).toEqual([
    { item: "Meat", map: "cave", monster: "Bun Beast", quests: [1], url: "https://w/bun-beast", read: "2026-03-03" },
  ]);
  expect(storyDrops(cave, [], [], [], [{ ...note, quests: ["Another Tale"] }])).toEqual([]);
});

test("the wiki database fills what no saved page places, by the quest's number", () => {
  const known = { quest: 1, item: "Meat", map: "cave", monster: "Bun Beast", hp: 700, url: "https://w/cook", read: "2026-04-04" };
  const from = (more = {}) => storyDrops(meats, [], [], [], [], [{ ...known, ...more }]);
  expect(from()).toEqual([{ item: "Meat", map: "cave", monster: "Bun Beast", quests: [1], url: "https://w/cook", read: "2026-04-04" }]);
  // Not a story quest, or not an item it asks for.
  expect(from({ quest: 7 })).toEqual([]);
  expect(from({ item: "Bone" })).toEqual([]);
  // A saved page that places it goes first.
  expect(at(storyDrops(meats, says("Bring back 3 chunks of meat from Hill."), [], [], [], [known]))).toEqual(["Meat: Rat on hill"]);
});
