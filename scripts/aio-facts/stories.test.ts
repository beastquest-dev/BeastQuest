import { expect, test } from "bun:test";
import { notes, slotQuests } from "./stories";

const page = (text: string, links: [string, string][] = [], tags: string[] = []) => ({ text, links, tags });

test("a slot takes the storyline whose page has its quests", () => {
  const pages = {
    "/book-of-lore": page("", [["Skyguard", "/stratos-s-quests#1"], ["Mogloween", "/story:mogloween"]]),
    "/stratos-s-quests": page("Quests\nFlight Plan\nSky’s the Limit\n"),
    "/story:mogloween": page("", [["Jack", "/jack-s-quests"]]),
    "/book-of-lore/p/2": page("", [["Harvest", "/oishii-s-quests#3"], ["Feast", "/oishii-s-quests#1"]]),
    "/oishii-s-quests": { ...page("Gather the Turkeys\n"), title: "Oishii's Quests - AQW" },
    "/jack-s-quests": page("Carve the PumpkinsEven More Pumpkins\n", [], ["rare", "seasonal"]),
  };
  const slots = new Map([[3, ["Flight Plan", "Sky's the Limit"]], [5, ["Carve the Pumpkins"]], [6, ["Even More Pumpkins"]], [7, ["Gather the Turkeys"]], [9, ["Nobody's"]]]);
  const out = notes(pages, slots, "20261223");
  expect(out[3]).toMatchObject({ name: "Skyguard", page: "http://aqwwiki.wikidot.com/stratos-s-quests", months: [], closed: "" });
  expect(out[5]).toMatchObject({ name: "Mogloween: Carve the Pumpkins", season: "Mogloween", months: [10, 11] });
  expect(out[5].closed).not.toBe("");
  expect(out[6].name).toBe("Mogloween: Even More Pumpkins");
  expect(out[7]).toMatchObject({ name: "Oishii's Quests", season: "", months: [] });
  expect(out[9]).toBeUndefined();
});

test("only one-time quests in a story slot count", () => {
  const csv = '"name","once","slot"\n"A","true","4"\n"B","false","4"\n"C","true","-1"\n';
  expect([...slotQuests(csv)]).toEqual([[4, ["A"]]]);
});
