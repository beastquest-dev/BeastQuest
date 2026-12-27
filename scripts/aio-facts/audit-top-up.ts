// Compare a supplement with the lead's base revision and verify each new fact against its cited page.
// AQW_DB=... bun scripts/aio-facts/audit-top-up.ts [base revision] [--pages]
import { strict as assert } from "node:assert";
import { Database } from "bun:sqlite";
import { key } from "./places";
import { wikiDrops } from "./wiki-facts";

const db = new Database(process.env.AQW_DB!, { readonly: true });
const base = process.argv.slice(2).find(s => !s.startsWith("--")) ?? "HEAD";
async function pair(name: string, field: string) {
  const file = "bot/data/aio/" + name + ".json";
  const git = Bun.spawnSync(["git", "show", base + ":" + file], { maxBuffer: 32 * 1024 * 1024 });
  assert.equal(git.exitCode, 0);
  const old = JSON.parse(git.stdout.toString())[field], now = (await Bun.file(file).json())[field];
  assert(now.length >= old.length);
  return [old, now];
}
const slug = (url: string) => url.split("/").pop()!;
function cite(id: string, page: string) {
  assert(db.query("select 1 from page where slug=? and kind is not null").get(slug(page)), page);
  if (process.argv.includes("--pages")) console.log(id, page);
}
const [before, classes] = await pair("classes", "classes");
let ways = 0;
for (const [i, c] of classes.entries()) {
  const old = before[i];
  if (old) assert.deepEqual({ ...c, sources: c.sources.slice(0, old.sources.length) }, old);
  for (const s of c.sources.slice(old?.sources.length ?? 0)) {
    cite(c.name, c.url);
    cite(s.from, s.page);
    const costs = s.kind === "merge"
      ? db.query(`select n.name,n.count qty from ware w join ware_cost n on n.ware=w.id
          where w.page=? and w.slug=?`).all(slug(s.page), slug(c.url))
      : db.query(`select n.name,n.count qty from quest q join quest_need n on n.quest=q.id
          where q.page=? and q.name=? order by n.n`).all(slug(s.page), s.from);
    assert.deepEqual(s.listing.items, costs);
    ways++;
  }
}
const drops = new Set(wikiDrops(process.env.AQW_DB!).map(d => [d.quest, key(d.item), d.map, d.monster, d.url].join("|")));
const [prior, now] = await pair("story-drops", "drops");
assert.deepEqual(now.slice(0, prior.length), prior);
for (const d of now.slice(prior.length)) {
  for (const q of d.quests) {
    cite([q, d.item, d.map, d.monster].join(" / "), d.url);
    assert(drops.has([q, key(d.item), d.map, d.monster, d.url].join("|")));
  }
}
const [original, reps] = await pair("reputation-farms", "reputations");
let changed = 0;
assert.equal(original.length, reps.length);
for (const [i, r] of reps.entries()) {
  const old = original[i];
  assert.equal(old.id, r.id);
  assert.equal(old.farms.length, r.farms.length);
  for (const [j, f] of r.farms.entries()) {
    const prev = old.farms[j];
    if (JSON.stringify(f) === JSON.stringify(prev)) continue;
    changed++;
    cite(r.name + " / " + f.name, f.page);
    assert.equal(prev.name, f.name);
    assert.equal(prev.page, f.page);
    assert.equal(prev.points, f.points);
    assert.equal(prev.steps.length, f.steps.length);
    if (prev.quest) assert.equal(prev.quest, f.quest);
    assert(db.query(`select 1 from quest q join quest_id i on i.quest=q.id
      where q.page=? and q.name=? and i.id=? and i.sure=1`).get(slug(f.page), f.name, f.quest));
    for (const [k, s] of f.steps.entries()) {
      const was = prev.steps[k];
      if (was.map && s.map !== was.map) {
        assert.deepEqual(s, { ...was, map: was.map.trim() });
        for (const m of s.monsters) assert(drops.has([f.quest, key(s.item), s.map, m, f.page].join("|")));
      } else if (was.map || !s.map) assert.deepEqual(s, was);
      else {
        assert.deepEqual({ ...s, map: null, monsters: was.monsters }, was);
        for (const m of s.monsters) assert(drops.has([f.quest, key(s.item), s.map, m, f.page].join("|")));
      }
    }
  }
}
console.log("Verified", ways, "ways,", changed, "changed farms,", now.length - prior.length, "added drops, no removals");
db.close();
