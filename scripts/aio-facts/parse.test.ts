import { expect, test } from "bun:test";
import { parseClass, parseNotes, parseReputation, type Saved } from "./parse.ts";

const icon = (n: string) => `<img src="x/${n}.png" alt="${n}.png">`;
const page = (body: string): Saved => ({
  url: "https://example.test/made-up",
  name: "Made Up",
  read: "2026-01-02",
  html: `<div id="page-content">${body}</div>`,
});

test("a merge class keeps its ingredients and the season it belongs to", () => {
  const r = parseClass(page(
    `<a href="http://aqwwiki.wikidot.com/pie-week">${icon("pieweek")}</a>${icon("seasonallarge")}${icon("pseudolarge")}
     <p><strong>Location:</strong> <a href="/a">Pie Merge</a> - <a href="/b">Oven</a><br><strong>Price:</strong> N/A</p>
     <ul><li>Merge the following:<ul><li><a href="/c">Crust</a> x1,500</li><li>Filling x2</li></ul></li></ul>`,
  ));
  expect(r.sources).toEqual([{ kind: "merge", from: "Pie Merge", page: "https://aqwwiki.wikidot.com/a", maps: ["Oven"], memberOnly: false, rare: false, seasonal: false }]);
  expect(r.needs.items).toEqual([{ name: "Crust", qty: 1500 }, { name: "Filling", qty: 2 }]);
  expect([r.seasonal, r.season, r.pseudoRare, r.rare]).toEqual([true, "pie week", true, false]);
});

test("a shop class keeps each shop's own flags, and its price", () => {
  const r = parseClass(page(
    `${icon("legendlarge")}<p><strong>Locations:</strong></p>
     <ul><li>Hat Shop<ul><li>Town</li></ul></li><li>Old Hat Shop ${icon("raresmall")}</li></ul>
     <p><strong>Price:</strong> 2,000 AC</p>`,
  ));
  expect(r.memberOnly).toBe(true);
  expect(r.needs.ac).toBe(2000);
  expect(r.sources.map((s) => [s.from, s.maps, s.rare])).toEqual([["Hat Shop", ["Town"], false], ["Old Hat Shop", [], true]]);
});

test("a page with missing parts gives nulls and empty lists, never guesses", () => {
  const r = parseClass(page(`<p>This page says nothing useful.</p>`));
  expect(r.needs).toEqual({ level: null, reputation: null, story: null, items: [], gold: null, ac: null });
  expect([r.sources, r.season, r.dailyLockDays]).toEqual([[], null, null]);
});

test("a reputation keeps only repeatable quests, and leaves unsaid things null", () => {
  const r = parseReputation(page(
    `<p><strong>Leader:</strong> Bo</p><p><strong>Faction Quests:</strong></p>
     <ul><li>Bo's Quests<ul><li>Once Only: +50 Rep</li><li><strong>Again</strong>: +1,000 Rep ${icon("legendsmall")}</li>
     <li><strong><em>Each Day</em></strong>: +5 Rep</li></ul></li></ul>`,
  ));
  expect(r.quests.map((q) => [q.name, q.rep, q.daily, q.memberOnly])).toEqual([["Again", 1000, false, true], ["Each Day", 5, true, false]]);
  expect([r.leaders, r.where, r.storyNeeded, r.memberOnly]).toEqual([["Bo"], [], null, null]);
});

test("a tabbed page gives its first version, and N/A is not a source", () => {
  const tab = (price: string) => `<div><p><strong>Location:</strong> Cap Shop<br><strong>Price:</strong> ${price}</p></div>`;
  expect(parseClass(page(`<div class="yui-navset">${tab("10 AC")}${tab("99 AC")}</div>`)).needs.ac).toBe(10);
  expect(parseClass(page(`<p><strong>Location:</strong> N/A</p>`)).sources).toEqual([]);
});

test("a monster page's note gives the item and the quest it drops for", () => {
  const li = (s: string) => page(`<ul><li>${s}</li></ul>`);
  expect(parseNotes(li(`Coffee Beans x3 (Dropped during the '<a href="/q">Coffee for the Mind</a>' quest)`))).toEqual([
    { item: "Coffee Beans", quests: ["Coffee for the Mind"] },
  ]);
  expect(parseNotes(li("Coffee Beans"))).toEqual([]);
  expect(parseNotes(li("Coffee Beans (Dropped during a full moon)"))).toEqual([]);
});
