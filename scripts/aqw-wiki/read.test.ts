import { expect, test } from "bun:test";
import { inventoryRank, asides, costsOf, counted, kindOf, readEvent, readFaction, readMonster, readNpc, readParts, readPlace, readQuests, readShop, readThing, readWords, skipped, type Raw } from "./read";

const icon = (n: string) => `<img src="x/${n}.png" alt="${n}.png">`;
const a = (to: string, text = to) => `<a href="/${to}">${text}</a>`;
const page = (h: string, more: Partial<Raw> = {}): Raw => ({ p: "made-up", s: 200, to: "made-up", t: "Made Up", g: [], b: [], h, at: "2026-01-02T00:00:00Z", ...more });

test("a page's kind comes from its trail, then its tags, then its name", () => {
  const k = (p: string, b: string[], g: string[] = [], t = p) => kindOf({ p, b, g, t });
  expect(k("odd-quest", ["AQWorlds Wiki", "Items", "Pets"])).toBe("item");
  expect(k("odd-quest", ["AQWorlds Wiki", "World", "Locations"])).toBe("place");
  expect(k("odd-s-quests", [])).toBe("quests");
  expect(k("odd", ["AQWorlds Wiki"], ["disambiguation"])).toBe("names");
  expect(k("template:monster", ["AQWorlds Wiki", "World", "Monsters"])).toBeNull();
  expect(skipped("deleted_odd")).toBe("deleted on the wiki");
});

test("counts, stacks and ranges are read off the end of a name", () => {
  expect(counted("Pie x1,500 (Stacks up to 3,000)")).toEqual({ name: "Pie", count: 1500, stack: 3000 });
  expect(counted("Pie x1-3")).toEqual({ name: "Pie", count: 1, stack: null });
  expect(counted("Box x Lid")).toEqual({ name: "Box x Lid", count: 1, stack: null });
});

test("only brackets that explain something leave a name", () => {
  expect(asides("Pie (Armor) x2 (Dropped during the 'Bake (Daily)' quest)")).toEqual({ bare: "Pie (Armor) x2", said: ["Dropped during the 'Bake (Daily)' quest"] });
  expect(asides("Pie (Dropped during the 'Bake' quest")).toEqual({ bare: "Pie", said: ["Dropped during the 'Bake' quest"] });
});

test("a quest keeps its giver, needs with their sources, rewards and gates", () => {
  const [q] = readQuests(page(
    `<p><strong>Quest Location:</strong> ${a("bakery", "Bakery")}<br><strong>Quests Begun From:</strong> ${a("odd-npc", "Odd")}</p><h1>First Pie</h1>
     <p><strong>Requirements:</strong> Must be Level 20. Must have completed the 'Zero Pie' quest.<br><strong>Note:</strong> Can only be completed once per day.</p><p>Bake me a pie.</p>
     <p><strong>Items Required:</strong></p><ul><li>${a("flour", "Flour")} x5<ul><li>Dropped by ${a("miller", "Miller")}</li></ul></li><li>Oven Lit<ul><li>Click on the oven</li></ul></li></ul>
     <p><strong>Rewards:</strong></p><ul><li>1,000 Gold</li><li>200 Exp</li><li>300 Rep : ${a("bakers", "Bakers")}</li></ul>`,
  ));
  expect(q.givers).toEqual([{ to: "odd-npc", text: "Odd" }]);
  expect(q.places.map((p) => p.to)).toEqual(["bakery"]);
  expect(q.needs.map((n) => [n.name, n.count, n.to, n.sources.map((s) => [s.how, s.links[0]?.to])])).toEqual([["Flour", 5, "flour", [["drop", "miller"]]], ["Oven Lit", 1, null, [["do", undefined]]]]);
  expect([q.gold, q.exp, q.reps]).toEqual([1000, 200, [{ faction: "Bakers", to: "bakers", amount: 300 }]]);
  expect([q.level, q.every, q.once, q.after, q.text]).toEqual([20, "day", false, ["Zero Pie"], "Bake me a pie."]);
});

test("a monster's drop names the quests it needs and what is gone", () => {
  const [m] = readMonster(page(
    `<p><strong>Location:</strong> ${a("bakery", "Bakery")}</p><p><strong>Level:</strong> 12<br><strong>Total HP:</strong> 1,234</p>
     <p><strong>Items Dropped:</strong></p><ul><li>${a("hat", "Baker Hat")}</li></ul>
     <p><strong>Temporary Items Dropped:</strong></p><ul><li>Flour x3 (Droppd during the '${a("odd-s-quests", "Bake (Daily)")}' and '${a("ann-s-quests", "Bake (Ann)")}' quests)</li><li>Crumb (Used in the 'Sweep' quest)</li></ul>`,
  ));
  expect([m.level, m.hp, m.places[0].to]).toEqual(["12", 1234, "bakery"]);
  expect(m.drops.map((d) => [d.name, d.count, d.to, d.temp, d.during.map((q) => [q.quest, q.to]), d.notes])).toEqual([
    ["Baker Hat", 1, "hat", false, [], []],
    ["Flour", 3, null, true, [["Bake (Daily)", "odd-s-quests"], ["Bake (Ann)", "ann-s-quests"]], []],
    ["Crumb", 1, null, true, [], ["Used in the 'Sweep' quest"]],
  ]);
});

test("a place keeps its join name, limit and what stands in it; a page without them is no place", () => {
  const p = readPlace(page(
    `<p>Dungeon-Level 4 to 15</p><p><strong>Map Name:</strong> bakery<br><strong>Room Limit:</strong> 6 Players</p><p><strong>Monsters:</strong></p><ul><li>${a("miller", "Miller")} x3</li></ul>
     <p><strong>Access Points:</strong></p><ul><li>Type /join bakery</li></ul>`,
  ))!;
  expect([p.join, p.limit, p.kind, p.levels, p.monsters]).toEqual(["bakery", 6, "Dungeon", "4 to 15", [{ name: "Miller", to: "miller", count: 3 }]]);
  expect(readPlace(page("<p>Nothing here.</p>"))).toBeNull();
});

test("a shop's prices split into linked things, gold and AC", () => {
  const s = readShop(page(
    `<p><strong>Location:</strong> ${a("bakery", "Bakery")}</p><table class="wiki-content-table"><tr><th></th><th>Name</th><th>Price</th></tr>
     <tr><td>${icon("legendsmall")}</td><td>${a("hat", "Baker Hat")}</td><td>${a("flour", "Flour")} x65,${a("salt", "Salt")} and 5,000 Gold</td></tr></table>`,
  ))!;
  expect(s.wares[0].icons.join()).toContain("legend");
  expect(s.wares[0].costs).toEqual([{ name: "Flour", to: "flour", count: 65 }, { name: "Salt", to: "salt", count: 1 }, { name: "Gold", to: null, count: 5000 }]);
  expect(costsOf(undefined)).toEqual([]);
});

test("a rule for all quests but some leaves those out", () => {
  const names = ["Knead", "Bake", "Sweep"];
  const read = (note: string) => readQuests(page(
    `<p><strong>Quest Location:</strong> ${a("bakery", "Bakery")}<br><strong>Note:</strong> ${note}</p>
     <div class="yui-navset"><ul class="yui-nav">${names.map((n) => `<li><a href="javascript:;"><em>${n}</em></a></li>`).join("")}</ul>
     <div class="yui-content">${names.map((n) => `<div><p>Please ${n}.</p><p><strong>Items Required:</strong></p><ul><li>Crumb x1</li></ul><p><strong>Rewards:</strong></p><ul><li>5 Gold</li></ul></div>`).join("")}</div></div>`));
  const once = (note: string) => read(note).filter((q) => q.once).map((q) => q.name);
  const daily = (note: string) => read(note).filter((q) => q.every === "day").map((q) => q.name);
  expect(once("These quests can only be completed once.")).toEqual(["Knead", "Bake", "Sweep"]);
  expect(once("These quests (except for the last two quests) can only be completed once.")).toEqual(["Knead"]);
  expect(once("All quests other than 'Bake' can only be completed once.")).toEqual(["Knead", "Sweep"]);
  expect(once('These quests can only be completed once except for "Sweep and Bake".')).toEqual(["Knead"]);
  expect(daily("These quests (aside from the first) can only be completed once a day.")).toEqual(["Bake", "Sweep"]);
  expect(daily("You can only complete either this or the 'Bake' quest once per day.")).toEqual(["Knead", "Bake", "Sweep"]);
  for (const t of ["Only one of these quests can be completed per day.", "Can only complete one of these quests per day."]) expect(daily(t)).toEqual(["Knead", "Bake", "Sweep"]);
  expect(read("These quests can only be completed once per week.").map((q) => q.every)).toEqual(["week", "week", "week"]);
});

test("a mark above a group's label belongs to that group, and not to the quests before it", () => {
  const group = (place: string, name: string, foot = "") => `<p><strong>Quest Location:</strong> ${a(place, place)}<br><strong>Quests Begun From:</strong> ${a("baker", "Baker")}</p>
     <div class="yui-navset"><ul class="yui-nav"><li><a href="javascript:;"><em>${name}</em></a></li></ul>
     <div class="yui-content"><div><p>Please.</p><p><strong>Items Required:</strong></p><ul><li>Crumb x1</li></ul><p><strong>Rewards:</strong></p><ul><li>5 Gold</li></ul></div></div></div>${foot}`;
  const got = readQuests(page([
    `<p>${icon("rarelarge")}</p>` + group("old-mill", "Knead", "<p>Back to Top</p>"),
    group("bakery", "Bake"),
    `<p>${icon("seasonallarge")}</p>` + group("snow-shop", "Sweep"),
    `<p>${icon("legendlarge")}</p>` + group("bakery", "Mop"),
  ].join("<hr>")));
  expect(got.map((q) => [q.name, q.gone, q.member, q.places[0].to])).toEqual([
    ["Knead", "rare", false, "old-mill"], ["Bake", null, false, "bakery"], ["Sweep", "seasonal", false, "snow-shop"], ["Mop", null, true, "bakery"],
  ]);
});

test("the thanks to the page's senders is no part of what the giver says", () => {
  const talk = (end: string) => readQuests(page(`<div class="yui-navset"><ul class="yui-nav"><li><a><em>Moss</em></a></li></ul><div class="yui-content"><div><p>Bring me moss.</p><p>${end}</p><p><strong>Items Required:</strong></p><ul><li>Moss x2</li></ul><p><strong>Rewards:</strong></p><ul><li>10 Gold</li></ul></div></div></div>`))[0].text;
  expect(talk("<em>Thanks to Ada and Bo.</em>")).toBe("Bring me moss.");
  expect(talk("Thanks to you we are safe.")).toContain("we are safe");
});

const fold = (name: string, h: string) => `<div class="collapsible-block"><div class="collapsible-block-folded"><a class="collapsible-block-link" href="javascript:;">+&nbsp;${name}</a></div>
  <div class="collapsible-block-unfolded"><div class="collapsible-block-unfolded-link"><a class="collapsible-block-link" href="javascript:;">-&nbsp;${name}</a></div><div class="collapsible-block-content">${h}</div></div></div>`;

test("an item keeps each version apart, with its price, rarity and every way to it", () => {
  const version = (h: string) => `<p>${h}<br><strong>Sellback:</strong> 0 AC<br><strong>Description:</strong> Warm.</p>`;
  const [shop, gone] = readThing(page(`<div class="yui-navset"><ul class="yui-nav"><li><a><em>Merge</em></a></li><li><a><em>Reward</em></a></li></ul><div class="yui-content">
    <div>${version(`<strong>Location:</strong> ${a("pie-merge", "Pie Merge")} - ${a("bakery", "Bakery")}<br><strong>Price:</strong> ${a("flour", "Flour")} x12, 1,000 Gold`)}</div>
    <div><p>${icon("rarelarge")}</p>${version(`<strong>Location:</strong> ${a("bakery", "Bakery")}<br><strong>Price:</strong> N/A (Reward from the '${a("odd-s-quests", "First Pie")}' quest)`)}</div></div></div>`,
    { b: ["AQWorlds Wiki", "Items", "Capes & Back Items"] }));
  expect(shop).toMatchObject({ version: "Merge", about: "Warm.", rarity: null });
  expect(shop.costs.map((c) => [c.name, c.count])).toEqual([["Flour", 12], ["Gold", 1000]]);
  expect(shop.ways[0].links.map((l) => l.to)).toEqual(["pie-merge", "bakery"]);
  expect(gone.version).toBe("Reward");
  expect([shop.icons, gone.icons]).toEqual([[], ["rarelarge"]]);
  expect(gone.ways.find((w) => w.how === "quest")?.links[0].to).toBe("odd-s-quests");
});

test("a folded list of monsters is a way to an item too", () => {
  const [thing] = readThing(page(`<p><strong>Location:</strong></p>${fold("List of Monsters", `<ul><li>Dropped by ${a("miller", "Miller")}</li><li>Dropped by ${a("moth", "Moth")}</li></ul>`)}
    <p><strong>Price:</strong> N/A<br><strong>Sellback:</strong> 0 Gold</p>`, { b: ["AQWorlds Wiki", "Items", "Misc. Items"] }));
  expect(thing.ways.flatMap((w) => w.links.map((l) => l.to))).toEqual(expect.arrayContaining(["miller", "moth"]));
});

test("a class keeps its skills with their ranks", () => {
  const skill = (name: string, rank: number) => fold(name, `<p><strong>${name}</strong><br><strong>Rank Needed:</strong> ${rank}<br><strong>Mana Cost:</strong> 10 Mana<br><strong>Cooldown:</strong> 2 Seconds<br>
    <strong>Type:</strong> Physical<br><strong>Description:</strong> Rolls dough.</p><hr>`);
  const [thing] = readThing(page(`<p><strong>Location:</strong> ${a("bakery", "Bakery")}<br><strong>Price:</strong> 0 Gold<br><strong>Stat Model:</strong> Tank Melee<br><strong>Skills:</strong></p>
    ${skill("Knead", 1)}${skill("Bake", 5)}`, { b: ["AQWorlds Wiki", "Items", "Classes"] }));
  expect(thing.stats).toBe("Tank Melee");
  expect(thing.skills.map((s) => [s.name, s.rank, s.about])).toEqual([["Knead", 1, "Rolls dough."], ["Bake", 5, "Rolls dough."]]);
});

test("a faction lists its leader, places, reputation quests and the rank each item needs", () => {
  const f = readFaction(page(`<p><strong>Leader:</strong> ${a("odo")}</p><p><strong>Locations:</strong></p><ul><li>${a("grove", "Odd Grove")}</li><li>${a("grove", "Odd Grove")}</li></ul>
    <p><strong>Faction Quests:</strong></p><ul><li>${a("odo-s-quests", "Odo's Quests")}<ul><li><em>Odd Jobs: +3,000 Rep</em></li><li>Odd Ends: +100 Rep</li></ul></li></ul>
    <p><strong>Faction Items:</strong></p><ul><li>${a("odd-wand", "Odd Wand")} - Rank 3</li></ul>`));
  expect(f.leaders.map((l) => l.to)).toEqual(["odo"]);
  expect(f.places.map((l) => l.text)).toEqual(["Odd Grove"]);
  expect(f.quests).toEqual([
    { giver: "Odo's Quests", giverTo: "odo-s-quests", name: "Odd Jobs", amount: 3000, every: "day" },
    { giver: "Odo's Quests", giverTo: "odo-s-quests", name: "Odd Ends", amount: 100, every: null }]);
  expect(f.items).toEqual([{ name: "Odd Wand", to: "odd-wand", rank: 3 }]);
});

test("an NPC with a tab for each place stands in all of them", () => {
  const n = readNpc(page(`<div class="yui-navset"><ul class="yui-nav"><li><a href="#"><em>At Odd Grove</em></a></li><li><a href="#"><em>At Odd Cave</em></a></li></ul><div class="yui-content">
    <div><p>- ${a("odo-s-quests", "Odo's Quests")}</p></div><div><p>- ${a("odo-s-shop", "Odo's Shop")}</p></div></div></div>`));
  expect(n.places.map((p) => p.name)).toEqual(["Odd Grove", "Odd Cave"]);
  expect(n.offers.map((o) => o.to)).toEqual(["odo-s-quests", "odo-s-shop"]);
});

test("an event keeps its dates, and its lists stay with their year", () => {
  const list = (what: string, to: string) => `<h3><span>${what}</span></h3><ul><li>${a(to)}</li></ul>`;
  const e = readEvent(page(`<p><strong>Occasion:</strong> Odd Day<br><strong>Date:</strong> October</p>
    ${fold("2023", list("Locations", "odd-town"))}${fold("2024", list("Shops", "odd-shop"))}`));
  expect([e.occasion, e.dates]).toEqual(["Odd Day", "October"]);
  expect(e.has.map((h) => [String(h.year), h.what, h.to])).toEqual([["2023", "Locations", "odd-town"], ["2024", "Shops", "odd-shop"]]);
});

test("one abbreviation can have two meanings, and one meaning two abbreviations", () => {
  const w = (p: string, text: string) => readWords({ p, h: `<ul><li>${text}</li></ul>` }).map((x) => [x.short, x.term, x.meaning]);
  expect(w("abbreviations", "OWD - Odd Wheel of Dawn / Odd Wheel of Dusk")).toEqual([["OWD", "Odd Wheel of Dawn", null], ["OWD", "Odd Wheel of Dusk", null]]);
  expect(w("abbreviations", "(G)PK - Odd Knight")).toEqual([["GPK", "Odd Knight", null], ["PK", "Odd Knight", null]]);
  expect(w("abbreviations", "OLD/ODD - Odd Little Day").map((x) => x[0])).toEqual(["OLD", "ODD"]);
  expect(w("glossary", "Odd Coins (OC) - Money of the odd.")).toEqual([["OC", "Odd Coins", "Money of the odd."]]);
  expect(w("glossary", "Oddity - A thing.")).toEqual([[null, "Oddity", "A thing."]]);
});

test("a guide is kept in pieces under its own heads", () => {
  const parts = readParts(page("<p><strong>Controls:</strong> Press A</p><h2><span>Rules</span></h2><p>Be odd.</p><p>Thanks to Odo.</p>"));
  expect(parts).toEqual([{ head: "Controls", text: "Press A" }, { head: "Rules", text: "Be odd." }]);
});

test("shop items without a trail still carry their price and shop", () => {
  const r = page(`<p><strong>Location:</strong> ${a("winter-shop")} - ${a("town")}<br>
    <strong>Price:</strong> 0 AC<br><strong>Sellback:</strong> 0 AC</p>`, {g:["shopitem"]});
  expect(kindOf(r)).toBe("item");
  const [item] = readThing(r);
  expect(item.costs[0]).toMatchObject({ name:"AC", count:0 });
  expect(item.ways[0].links.map(l => l.to)).toEqual(["winter-shop","town"]);
  expect(kindOf(page("", {b:["Weapon Damage Chart"]}))).toBe("list");
});

test("a rank before the inventory condition belongs to the named class", () => {
  expect(inventoryRank("Must have Rogue Rank 10 in your inventory.")).toEqual({ name: "Rogue", rank: 10 });
  expect(inventoryRank("Must have Rank 7 Blacksmithing.")).toBeNull();
});
