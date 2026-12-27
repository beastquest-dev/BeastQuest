import { expect, test } from "bun:test";
import { compare } from "./compare";

test("a disagreement names both values; agreement and mixed rows say nothing", () => {
  const found = compare(
    [{ name: "Pie (Class)", memberOnly: false, sources: [{ kind: "shop" }] }, { name: "Cake", memberOnly: false, sources: [] }],
    [{ name: "Bakers", quests: [{ name: "Knead", memberOnly: false, rep: 100 }, { name: "Fold", memberOnly: false, rep: 5 }] }],
    {
      items: [{ name: "Pie", type: "Class", member: "1" }],
      shops: [{ items_seen: "Tart; Bun" }],
      quests: [
        { name: "Knead", member: "false", faction_rep: "250" },
        { name: "Fold", member: "true", faction_rep: "5" },
        { name: "Fold", member: "false", faction_rep: "5" },
      ],
    },
  );
  expect(found).toEqual([
    "class Pie (Class) member-only: wiki false, items.csv true",
    "class Pie (Class): sold in a shop on the wiki, in no shops.csv row",
    "class Cake: not in items.csv",
  ]);
});
