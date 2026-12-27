import { expect, test } from "bun:test";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { build, csvMember, csvRows, fileFor, json } from "./build";

const dir = mkdtempSync(join(tmpdir(), "aio-"));
const save = (slug: string, html: string) =>
  Bun.write(join(dir, fileFor(slug)), JSON.stringify({ url: `https://aqwwiki.wikidot.com/${slug}`, name: slug, read: "2026-01-01", html: `<div>${html}</div>` }));

await save("pie", `<p><strong>Location:</strong> <a href="/pie-merge">Pie Merge</a> - <a href="/x">Town</a></p>`);
await save("cake", `<p><strong>Location:</strong> <a href="/gone">Cake Shop</a></p>`);
await save("pie-merge", `<p><strong>Note:</strong> Must have completed the 'Bake It' quest to access this shop.</p>
<table class="wiki-content-table"><tbody><tr><th></th><th>Name</th><th>Rank</th><th>Price</th></tr>
<tr><td></td><td><a href="/pie">Pie</a> <img alt="membersmall.png"></td><td>Rank 4 Bakers</td><td><a href="/egg">Egg</a> x2,<br><a href="/flour">Flour</a> x1,<br>1,500 Gold</td></tr></tbody></table>`);
await save("bakers", `<p><strong>Faction Quests:</strong></p><ul><li>Cook<ul><li><strong>Knead</strong> + 100 Rep</li></ul></li></ul>`);

test("a source takes its price and rank from the shop's row, with that page's address", async () => {
  const [cake, pie] = (await build(dir, ["pie", "cake", "missing"], [])).classes;
  expect(cake.sources[0].listing).toBeNull();
  expect(pie.sources[0].listing).toEqual({
    url: "https://aqwwiki.wikidot.com/pie-merge", read: "2026-01-01", level: null,
    reputation: { name: "Bakers", rank: 4 }, story: "Bake It",
    items: [{ name: "Egg", qty: 2 }, { name: "Flour", qty: 1 }], gold: 1500, ac: null, memberOnly: true,
  });
});

test("records come out in the same order whatever order the list has", async () => {
  const a = await build(dir, ["pie", "cake"], []);
  const b = await build(dir, ["cake", "pie"], []);
  expect(json("classes", a.classes)).toBe(json("classes", b.classes));
});

test("the CSV member flag is kept apart, names its source, and is null when rows disagree", async () => {
  const rows = csvRows(`name,member\n"Knead","true"\n"Fold, twice","true"\n"Fold, twice","false"\n`);
  expect(csvMember(rows)("Fold, twice")).toBeNull();
  const [bakers] = (await build(dir, [], ["bakers"], `name,member\n"Knead","true"\n`)).reputations;
  expect(bakers.memberOnly).toBeNull();
  expect(bakers.quests[0].csvMember).toEqual({ value: true, source: "quests.csv" });
});
