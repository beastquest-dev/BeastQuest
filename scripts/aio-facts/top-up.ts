// Supplement the checked-in lists when the original CSVs and saved extracts are absent.
// Run from the repo root with AQW_DB set. Each addition retains its source and read date.
import { Database } from "bun:sqlite";
import { json } from "./build";
import { key } from "./places";
import { storySteps, type StoryDrop } from "./story-drops";
import { wikiDrops } from "./wiki-facts";

const file = process.env.AQW_DB!;
const db = new Database(file, { readonly: true });
const rows = (sql: string) => db.query(sql).all() as any[];
const dir = "bot/data/aio/";
const load = async (name: string) => Bun.file(dir + name + ".json").json();
const { classes } = await load("classes");
const { reputations } = await load("reputation-farms");
const drops: StoryDrop[] = (await load("story-drops")).drops;
const url = (page: string) => "https://aqwwiki.wikidot.com/" + page;
const own = rows("select *,cast(id as text) quest_id,asks requirements,case once when 1 then 'true' else 'false' end one_time from own_quest");
const story = new Map(storySteps(own.map(q => ({ ...q, once: q.one_time }))).map(q => [Number(q.quest_id), q.requirements.split(";").map(s => key(s.replace(/ x[\d,]+$/, "")))]));
function counts() {
  const complete = classes.filter((c: any) => c.sources.some((s: any) => {
    const cost = s.listing ?? c.needs;
    const story = cost.story ?? c.needs.story, rank = cost.reputation ?? c.needs.reputation;
    if (story && own.filter(q => q.once && q.slot > 0 && key(q.name) === key(story)).length !== 1) return false;
    if (rank && !reputations.some((r: any) => key(r.name) === key(rank.name))) return false;
    if (cost.items.some((i: any) => !i.qty)) return false;
    return s.from && (s.listing || s.kind === "drop" || Object.values(c.needs).some(v => Array.isArray(v) ? v.length : v != null));
  })).length;
  const farms = reputations.flatMap((r: any) => r.farms).filter((f: any) => !f.missing.length);
  const known = new Set(drops.flatMap(d => d.quests.map(q => q + "|" + key(d.item))));
  const full = [...story].filter(([id, items]) => items.every(item => known.has(id + "|" + item))).length;
  console.log("classes", complete, "of", classes.length, "reputations", reputations.filter((r: any) => !r.missing.length).length,
    "farms", farms.length, "story quests", new Set(drops.flatMap(d => d.quests)).size, "all named needs", full, "drop rows", drops.length);
}
counts();
// A newly covered merge must agree on both the class and shop pages.
for (const r of rows(`select p.slug,p.title,p.tags,p.read_at,s.slug shop,s.title seller,s.read_at checked,c.name,c.count qty
  from page p join item i on p.slug=i.page join item_cost c on c.item=i.id
  join ware w on w.slug=p.slug join ware_cost wc on wc.ware=w.id and wc.slug=c.slug and wc.count=c.count
  join page s on s.slug=w.page where p.kind='class' and i.type='Classes' and p.tags like '%"mergereward"%'
  and p.tags not like '%"impossible2own"%' and coalesce(w.extra,'')='' and c.count>0
  and (select count(*) from item_cost where item=i.id)=1 and (select count(*) from ware_cost where ware=w.id)=1`)) {
  if (classes.some((c: any) => c.url === url(r.slug))) continue;
  const tags = JSON.parse(r.tags);
  if (!tags.includes("freeplayer") || tags.includes("lv-locked")) continue;
  const flags = { memberOnly: false, rare: tags.includes("rare"), seasonal: tags.includes("seasonal") };
  const needs = { level: null, reputation: null, story: null, items: [{ name: r.name, qty: r.qty }], gold: null, ac: null };
  const maps = db.query("select name from item_way where how='place' and item in (select id from item where page=?)").all(r.slug).map((m: any) => m.name);
  classes.push({
    name: r.title, url: url(r.slug), read: r.read_at.slice(0, 10), ...flags, season: null, pseudoRare: tags.includes("pseudo-rare"),
    needsACItem: tags.includes("ac"), dailyLockDays: null, needs, sources: [{
      kind: "merge", from: r.seller, page: url(r.shop), maps,
      ...flags, listing: { url: url(r.shop), read: r.checked.slice(0, 10), ...needs, memberOnly: false }
    }]
  });
  console.log(r.title, url(r.slug), url(r.shop));
}
// Use an explicit reward link and exact quest name on its linked page.
// Leave existing ways in place, including any alternate shop and seasonal variants.
const needs = Map.groupBy(rows("select quest,name,count qty from quest_need order by quest,n"), r => r.quest);
const byUrl = new Map<string, any>(classes.map((c: any) => [c.url, c]));
for (const q of rows(`select distinct i.page class,q.id,q.page,q.name,q.level,q.member,q.gone,p.read_at
  from item i join page g on g.slug=i.page and g.kind='class' join item_way w on w.item=i.id and w.how='quest'
  join quest q on q.page=w.slug and q.name=w.name collate nocase
  join page p on p.slug=q.page where (w.text like 'Reward from%' or exists(select 1 from quest_reward r where r.quest=q.id and r.slug=i.page)) order by i.page,q.id`)) {
  const c = byUrl.get(url(q.class)), items = needs.get(q.id);
  if (!c || !items?.length || items.some(n => !n.name || !(n.qty > 0)) || c.sources.some((s: any) => s.from === q.name && s.page === url(q.page))) continue;
  // A listing cannot express alternative unlocks or inventory-only gates.
  const rules = rows("select * from quest_rule where quest=" + q.id);
  if (rules.some(r => r.kind === "rule" && /inventory|either/i.test(r.text))) continue;
  const rank = rules.find(r => r.kind === "rank");
  const after = rows("select name from quest_after where sure=1 and quest=" + q.id);
  if (after.length > 1 || (!after.length && rules.some(r => r.kind === "rule" && /completed/i.test(r.text)))) continue;
  const page = url(q.page), read = q.read_at.slice(0, 10);
  c.sources.push({
    kind: "quest", from: q.name, page, maps: rows("select distinct name from quest_place where quest=" + q.id).map(r => r.name),
    memberOnly: !!q.member, rare: q.gone === "rare", seasonal: q.gone === "seasonal",
    listing: { url: page, read, level: q.level, reputation: rank ? { name: rank.text, rank: rank.rank } : null, story: after[0]?.name ?? null, items: items.map(({ name, qty }) => ({ name, qty })), gold: null, ac: null, memberOnly: !!q.member }
  });
  console.log(c.name, q.name, page);
}
const sources = wikiDrops(file);
const placed = Map.groupBy(sources, d => d.quest + "|" + key(d.item));
const verified = rows(`select q.page,q.name,q.gone,q.member,q.once,q.every,i.id,o.level,o.faction_id,o.faction_rep,o.asks,p.read_at
 from quest_id i join quest q on q.id=i.quest join own_quest o on o.id=i.id join page p on p.slug=q.page
 where i.sure=1 and o.once=0 and q.once=0 and (q.gone is null or q.gone='seasonal')`);
const kinds = Map.groupBy(rows("select name,temp from own_item"), r => key(r.name));
for (const r of reputations) {
  for (const f of r.farms) {
    if (!f.missing.length || !f.steps.length) continue;
    const candidates = verified.filter(q => url(q.page) === f.page && q.faction_id === r.id && q.name === f.name && (!f.quest || q.id === f.quest));
    if (candidates.length !== 1) continue;
    const [q] = candidates;
    if (!f.quest && !q.faction_rep && f.missing.includes("the quest's number") &&
      q.asks.split("; ").sort().join("; ") === f.steps.map((s: any) => s.item + " x" + s.count).sort().join("; ")) {
      f.quest = q.id; f.level = q.level; f.member = !!q.member; f.seasonal ||= q.gone === "seasonal"; f.daily ||= !!q.every;
      f.missing = f.missing.filter((m: string) => m !== "the quest's number");
    }
    for (const s of f.steps) {
      // A trailing space in a previously incomplete step makes the whole chain invalid.
      if (s.map && s.map !== s.map.trim() && placed.get(q.id + "|" + key(s.item))?.some(
        d => d.url === f.page && d.map === s.map.trim() && s.monsters.includes(d.monster))) s.map = s.map.trim();
      if (s.map || s.guess || !s.monsters.length) continue;
      const reason = "the map where " + s.monsters[0] + " drops " + s.item;
      if (!f.missing.includes(reason)) continue;
      const options = (placed.get(q.id + "|" + key(s.item)) ?? []).filter(d => d.url === f.page && d.hp && d.hp < 30000 && !/ultra/i.test(d.monster));
      const types = new Set(kinds.get(key(s.item))?.map(i => !!i.temp));
      if (types.size !== 1 || !types.has(s.temp) || new Set(options.map(o => o.map)).size !== 1) continue;
      s.map = options[0].map; s.monsters = [...new Set(options.map(o => o.monster))];
      f.missing = f.missing.filter((m: string) => m !== reason);
    }
    if (!f.missing.length) {
      f.read = q.read_at.slice(0, 10);
      r.missing = [];
      console.log(r.name, q.id, f.page);
    }
  }
}
// Match the game's own requested item, never transfer an identically named drop between quests.
const had = new Set(drops.flatMap(d => d.quests.map(q => q + "|" + key(d.item))));
const seen = new Set<string>();
for (const d of sources) {
  const k = d.quest + "|" + key(d.item);
  if (!story.get(d.quest)?.includes(key(d.item)) || had.has(k) || !d.map || !d.monster || !d.hp) continue;
  const pair = k + "|" + d.map + "|" + d.monster;
  if (seen.has(pair)) continue;
  seen.add(pair);
  drops.push({ item: d.item, map: d.map, monster: d.monster, quests: [d.quest], url: d.url, read: d.read });
}
counts();
db.close();
for (const [name, field, data] of [["classes", "classes", classes], ["reputation-farms", "reputations", reputations], ["story-drops", "drops", drops]] as const)
  await Bun.write(dir + name + ".json", json(field, data));
