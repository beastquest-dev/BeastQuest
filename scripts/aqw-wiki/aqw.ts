#!/usr/bin/env bun
// aqw: looks things up in the AQW encyclopedia. Run it without words for help.
import { CREDIT, Look, type Hit } from "./look";
import { key } from "./store";

const HELP = `aqw <name>             one card about anything: quest, monster, place, shop, item
aqw how <item>         how to get it, nearest way first
aqw where <name>       where a monster, NPC, shop or map is
aqw drops <monster>    what it drops, and for which quest
aqw quest <name|id>    a quest: what it asks for, where that is, what comes before
aqw search <words>     everything that fits, by name and by text
aqw sql "<select>"     read the tables directly (aqw sql ".tables" lists them)
aqw facts              what is in here, and how old it is
Add --json for data.`;

const args = process.argv.slice(2);
const json = args.includes("--json");
const words = args.filter((a) => a !== "--json");
const LINES = 40;
const cut = (s: string | null | undefined, n = 200) => { const t = (s ?? "").replace(/\s+/g, " ").trim(); return t.length > n ? `${t.slice(0, n - 3).trimEnd()}...` : t; };
const some = <T>(xs: T[], n: number, say: (x: T) => string) => xs.slice(0, n).map(say).join(", ") + (xs.length > n ? ` and ${xs.length - n} more` : "");
const uniq = (xs: string[]) => [...new Set(xs.filter(Boolean))];
const GONE: Record<string, string> = { rare: "RARE, no longer available", pseudo: "gone for now, may return", seasonal: "only at its time of year" };
const joinName = (p: any) => (p.join_name ? `/join ${p.join_name}` : p.name);

const out: string[] = [];
const say = (label: string, text: string | null | undefined | false) => { if (text) out.push(label ? `${label}: ${text}` : text); };
const show = (data: unknown, slug?: string | null, read?: string | null) => {
  if (json) return console.log(JSON.stringify(data, null, 1));
  const end = slug ? `Source: ${slug}${read ? `, read ${read.slice(0, 10)}` : ""}. ${CREDIT}` : CREDIT;
  console.log([...(out.length > LINES - 1 ? [...out.slice(0, LINES - 2), `(${out.length - LINES + 2} more lines: add --json)`] : out), end].join("\n"));
};
const fail = (text: string, near: Hit[] = []): never => {
  if (json) console.log(JSON.stringify({ error: text, near }));
  else console.log([text, ...(near.length ? [`Did you mean: ${some(near, 6, (h) => `${h.name} (${h.kind})`)}`] : [])].join("\n"));
  process.exit(1);
};

let look: Look;
try { look = new Look(); } catch (e) { fail((e as Error).message); }

function pick(name: string, kinds?: string[], known: (h: Hit) => boolean = (h) => h.kind !== "unread"): Hit {
  const hits = look.find(name, kinds, 12);
  // Better to say that the page is still to be read than to answer about something else.
  if (kinds && !hits[0]?.exact) {
    const k = key(name), kind = new RegExp(`^${k.replace(/[^a-z0-9 ]/g, "")}(${kinds.includes("monster") ? " monster" : ""}${kinds.includes("npc") ? "| npc" : ""}${kinds.includes("place") ? "| location" : ""})?( \\d+)?$`);
    const later = look.find(name, ["unread"], 40).filter((h) => kind.test(key(h.name)));
    if (later.length) {
      const maps = look.all("select distinct map from own_monster where key = ?", k).map((r) => r.map);
      fail(`${later[0].name}: the wiki has this page, but we haven't read it yet.${maps.length ? ` Our own data has it in /join ${maps.join(", /join ")}.` : ""}`, hits);
    }
  }
  if (!hits.length) fail(`Nothing here is called "${name}".`, look.find(name, undefined, 6));
  const best = hits.find((h) => h.exact && h.kind === "class") || hits.find((h) => h.exact && known(h) && h.kind !== "word") || hits.find((h) => h.exact && known(h)) || hits[0], also = hits.filter((h) => h !== best && h.exact);
  if (!best.exact) say("", `No exact match for "${name}"; closest is ${best.name}.${hits.length > 1 ? ` Others: ${some(hits.slice(1), 4, (h) => `${h.name} (${h.kind})`)}` : ""}`);
  else if (also.length) say("", `Shared name. Also: ${some(also, 6, (h) => `${h.name} (${h.kind}${h.slug ? `, ${h.slug}` : ""})`)}`);
  return best;
}

function questCard(id: number) {
  const q = look.quest(id)!;
  const sure = q.ids.filter((i) => i.sure);
  say("", `${q.name} (quest${sure.length ? ` ${sure.map((i) => i.id).join(", ")}` : q.ids.length ? `, maybe ${some(q.ids, 4, (i) => String(i.id))}` : ", ID not known"})`);
  say("Status", uniq([q.gone ? GONE[q.gone] : "", q.member ? "members only" : "", q.level ? `level ${q.level}` : "", q.once ? "once only" : "", q.every ? `once a ${q.every}` : ""]).join(", "));
  say("Given by", uniq([some(q.givers, 3, (g) => g.name), q.places.length ? `in ${some(q.places, 3, (p) => { const j = look.place(p.slug)?.join; return j ? `${p.name} (/join ${j})` : p.name; })}` : ""]).join(" "));
  const first = q.before.map((b) => b.name ?? "a quest we could not find"), rules = q.rules.filter((r) => r.kind === "rank" || (r.kind === "rule" && !/completed the previous/i.test(r.text)));
  say("First do", first.join(", "));
  say("Must have", rules.map((r) => (r.kind === "rank" ? `rank ${r.rank} ${r.text}` : r.text.replace(/^must have /i, ""))).join("; "));
  if (q.needs.length) out.push("Needs:");
  for (const n of q.needs) {
    const at = uniq(n.from.filter((f: any) => f.how !== "guess").map((f: any) => `${f.monster ?? "found"}${f.level ? ` (level ${f.level}${f.hp ? `, ${f.hp.toLocaleString("en-US")} HP` : ""})` : ""}${f.place ? ` in ${f.join_name ? `/join ${f.join_name}` : f.place_name ?? f.place}` : ""}`));
    const guess = uniq(n.from.filter((f: any) => f.how === "guess").map((f: any) => `${f.monster}${f.place ? ` in ${f.join_name ? `/join ${f.join_name}` : f.place_name}` : ""}`));
    const told = uniq(n.told.map((t: any) => t.text));
    const text = at.length ? some(at, 3, (x) => x) : told.length ? some(told, 2, (x) => x) : guess.length ? `maybe ${some(guess, 2, (x) => x)}` : "the wiki doesn't say where";
    out.push(`  ${n.count ? `${n.count}x ` : ""}${n.name}: ${text}`);
  }
  if (!q.needs.length) say("Needs", "nothing listed on the wiki");
  const list = (how: string) => some(q.rewards.filter((r) => r.how === how), 8, (r) => `${r.count > 1 ? `${r.count}x ` : ""}${r.name}`);
  say("Pays", uniq([q.gold ? `${q.gold.toLocaleString("en-US")} gold` : "", q.exp ? `${q.exp.toLocaleString("en-US")} XP` : "", ...q.reps.map((r) => `${r.amount} ${r.faction} rep`), list("fixed")]).join(", "));
  say("Pick one", list("choice")); say("By chance", list("random"));
  say("Opens", some(q.after, 5, (a) => a.name));
  say("Note", cut(q.rules.filter((r) => r.kind === "note").map((r) => r.text).join(" "), 300));
  say("Text", cut(q.text, 220));
  return { data: q, slug: q.page, read: q.read };
}

function monsterCard(slug: string, drops = false) {
  const m = look.monster(slug), page = look.page(slug);
  say("", `${m.name} (monster${m.versions.length > 1 ? `, ${m.versions.length} versions` : ""})`);
  for (const v of m.versions) {
    const at = v.places.length ? v.places : m.versions.length === 1 ? m.listed : [];
    say("", `${m.versions.length > 1 ? `${v.version || "Version"}: ` : ""}${uniq([v.level ? `level ${v.level}` : "", v.hp ? `${v.hp.toLocaleString("en-US")} HP` : "", v.difficulty ?? "", at.length ? `in ${some(at, 5, joinName)}` : "place not known"]).join(", ")}`);
    const items = v.drops.filter((d) => !d.temp), quest = v.drops.filter((d) => d.temp);
    const text = (d: any) => `${d.count > 1 ? `${d.count}x ` : ""}${d.name}${d.during.length ? ` [${some(d.during, 2, (q: any) => q.quest)}]` : ""}${d.gone ? ` (${d.gone})` : ""}`;
    if (drops) { for (const d of items) out.push(`  ${text(d)}`); for (const d of quest) out.push(`  quest item: ${text(d)}`); if (!v.drops.length) out.push("  no drops listed"); }
    else { say("  Drops", some(items, 8, text)); say("  Quest items", some(quest, 8, text)); }
    if (!drops) say("  Note", cut(v.notes.join(" "), 200));
  }
  return { data: m, slug, read: page?.read_at };
}

function placeCard(slug: string) {
  const p = look.place(slug)!, page = look.page(slug);
  say("", `${p.name} (place${p.join ? `, /join ${p.join}` : ", no /join name on its page"})`);
  say("Room", uniq([p.limit ? `up to ${p.limit} players` : "", p.levels ? `levels ${p.levels}` : "", p.kind ?? ""]).join(", "));
  say("To get in", p.access.filter((a) => a.need).map((a) => a.text).join("; "));
  say("Way in", some(p.access.filter((a) => !a.need), 4, (a) => a.text));
  say("Monsters", some(p.monsters, 15, (m) => `${m.name}${m.count > 1 ? ` x${m.count}` : ""}`));
  if (!p.monsters.length) say("Monsters seen in game", some(p.seen, 15, (x) => x));
  say("NPCs", some(p.npcs, 12, (n) => n.name)); say("Quests", some(p.quests, 12, (n) => n.name)); say("Shops", some(p.shops, 12, (n) => n.name));
  say("Note", cut(p.notes.join(" "), 300)); say("About", cut(p.about, 220));
  return { data: p, slug, read: page?.read_at };
}

const cost = (c: any) => (/^(gold|acs?)$/i.test(c.name) ? `${c.count.toLocaleString("en-US")} ${c.name}` : `${c.count > 1 ? `${c.count.toLocaleString("en-US")}x ` : ""}${c.name}`);
const price = (w: any) => (w.costs?.length ? some(w.costs, 6, cost) : cut(w.price, 90) || "price not known");
function shopCard(slug: string) {
  const s = look.shop(slug)!, page = look.page(slug);
  say("", `${s.name} (shop${s.ids.length ? ` ${s.ids.map((i) => `${i.id}${i.sure ? "" : "?"}`).join(", ")}` : ""}, ${s.wares.length} things)`);
  say("Where", uniq(s.places.map(joinName)).join(", ") || s.found.join(" "));
  say("Note", cut(s.notes.join(" "), 250));
  for (const w of s.wares.slice(0, 30)) out.push(`  ${w.name}: ${price(w)}${w.icons.length ? ` [${flags(w.icons).join(", ")}]` : ""}`);
  if (s.wares.length > 30) out.push(`  and ${s.wares.length - 30} more: add --json`);
  return { data: s, slug, read: page?.read_at };
}

const FLAGS: Record<string, string> = { ac: "AC", legend: "members only", member: "members only", rare: "RARE, no longer available", pseudo: "gone for now, may return", seasonal: "only at its time of year", special: "special offer",
  staffbirthday: "staff birthday", aqwbirthday: "AQW birthday", frostval: "Frostval", tlapd: "Talk Like a Pirate Day", blackfriday: "Black Friday", fridaythe13th: "Friday the 13th", mogloween: "Mogloween", harvestday: "Harvest Day" };
const flags = (icons: string[]) => uniq(icons.map((i) => i.replace(/(small|large|_table)$/i, "")).map((i) => FLAGS[i] ?? i));
/** What the item's own page says of a way to it, as a step. */
const WAY: Record<string, (x: any) => string> = {
  shop: (x) => `Buy it in ${x.name}${x.join_name ? ` (/join ${x.join_name})` : x.at_name ? ` (${x.at_name})` : ""}`,
  drop: (x) => `Defeat ${x.name}${x.at_name ? `, in ${x.join_name ? `/join ${x.join_name}` : x.at_name}` : ""}`,
  quest: (x) => (/^reward/i.test(x.text) ? cut(x.text, 150) : `Reward from the quest ${cut(x.text, 130)}`),
  merge: (x) => `Merge it: ${cut(x.text, 150)}`,
  npc: (x) => `Ask ${x.name}`,
  place: (x) => `Look in ${x.name ?? x.text}${x.join_name ? ` (/join ${x.join_name})` : ""}`,
};
function itemLines(all: any[]) {
  for (const t of all.slice(0, 6)) {
    const about = [t.type === "Classes" ? "Class" : t.type, ...flags(t.icons), t.rarity && `${t.rarity} rarity`, t.level && `level ${t.level}`, t.damage && `damage ${t.damage}`].filter(Boolean).join(", ");
    out.push(`${t.version ? `${t.version}: ` : ""}${about}`);
    const paid = t.costs.length ? some(t.costs, 8, cost) : t.price;
    say(t.version ? "  Price" : "Price", [paid, t.sellback && `sells back for ${t.sellback}`].filter(Boolean).join("; "));
  }
  if (all.length > 6) out.push(`and ${all.length - 6} more versions`);
  const needs = uniq(all.flatMap((t) => t.needs)), notes = uniq(all.flatMap((t) => t.notes));
  say("Needs", cut(needs.join(" "), 250));
  return () => {
    const t = all.find((x) => x.skills.length) ?? all[0];
    if (t?.stats) say("Stat model", t.stats);
    for (const k of (t?.skills ?? []).slice(0, 8)) out.push(`  ${k.name}${k.rank === null ? "" : ` (rank ${k.rank})`}: ${[k.mana && `${k.mana.replace(/ mana$/i, "")} mana`, k.cooldown, cut(k.about, 170)].filter(Boolean).join(", ")}`);
    if (!t?.skills.length) say("Says", cut(t?.about, 200));
    say("Notes", cut(notes.join(" "), 300));
  };
}

function howCard(hit: Hit, whole = false) {
  const own = hit.slug ? look.item(hit.slug) : [];
  const w = look.ways(hit.name, hit.slug), page = hit.slug ? look.page(hit.slug) : null;
  say("", `${whole && own.length ? "" : "How to get "}${w.name}${w.ids.length ? ` (item ${w.ids.map((i) => `${i.id}${i.sure ? "" : "?"}`).join(", ")})` : ""}`);
  const more = own.length ? itemLines(own) : null, closed = own.length > 0 && own.every((t) => t.icons.some((i: string) => /^rare/.test(i)));
  if (closed && !whole) out.push("It can't be had any more. How it was got:");
  let n = 0;
  const said = new Set<string>();
  const step = (text: string) => { if (n < 14 && !said.has(text)) { said.add(text); out.push(`${++n}. ${text}`); } };
  const open = w.drops.filter((d) => !d.gone).sort((a, b) => +!a.places - +!b.places), gone = w.drops.length - open.length;
  for (const d of open) step(`Defeat ${d.title}${d.version ? ` (${d.version})` : ""}${d.level && !d.version?.includes(`Level ${d.level}`) ? `, level ${d.level}` : ""}${d.hp ? `, ${d.hp.toLocaleString("en-US")} HP` : ""}, in ${d.places ? cut(d.places.split(",").map((p: string) => (/^[a-z0-9]+$/.test(p) ? `/join ${p}` : p)).join(" or "), 90) : "a place we don't know"}${d.during.length ? `, with the quest ${some(d.during, 2, (q: any) => q.quest)} taken` : ""}`);
  for (const s of w.sold) step(`Buy it in ${s.title}${s.places.length ? ` (${some(uniq(s.places.map(joinName)), 2, (x) => x)})` : ""} for ${price(s)}${/rare/.test(s.icons ?? "") ? " (marked rare)" : ""}`);
  for (const q of w.quests.filter((x) => !x.gone)) step(`Do the quest ${q.name}${q.member ? " (members only)" : ""}${q.how === "random" ? ", where it comes by chance" : q.how === "choice" ? " and choose it" : ""}${q.every ? `, once a ${q.every}` : ""}`);
  // The item's own page, for what the pages of shops, monsters and quests did not say already.
  const known = new Set([...w.sold.map((s) => s.shop), ...w.drops.map((d) => d.monster), ...w.quests.map((q) => q.page)]);
  const told = own.flatMap((t) => t.ways.map((x: any) => ({ ...x, how: ({ monster: "drop", quests: "quest", shop: x.how === "merge" ? "merge" : "shop", place: x.how === "shop" ? "shop" : "place", npc: "npc" } as Record<string, string>)[x.kind] ?? x.how })));
  for (const x of told) if (!known.has(x.slug)) step((WAY[x.how] ?? ((y: any) => cut(y.text, 150)))(x));
  const old = gone + w.quests.filter((q) => q.gone).length;
  if (!n) out.push(old ? "No way that is open now." : hit.kind === "unread" ? "Its own page has not been read yet, and no page we have read says how." : "No page we have read says how.");
  if (old) out.push(`${old} way${old > 1 ? "s" : ""} no longer open or only open at times: ${some(uniq([...w.drops.filter((d) => d.gone).map((d) => `${d.title} (${d.gone})`), ...w.quests.filter((q) => q.gone).map((q) => `${q.name} (${q.gone})`)]), 4, (x) => x)}`);
  if (whole) more?.();
  say("Asked for by", some(w.asked, 6, (q) => `${q.name}${q.count ? ` x${q.count}` : ""}`));
  say("Used to buy", some(w.costs, 6, (c) => c.name));
  return { data: { ...w, versions: own }, slug: hit.slug, read: page?.read_at };
}

function whereCard(hit: Hit) {
  if (hit.kind === "place") return placeCard(hit.slug!);
  const at = look.where(hit.slug!);
  say("", `${hit.name} (${hit.kind}): ${at.length ? some(at, 20, (p) => `${p.name}${p.join_name ? ` (/join ${p.join_name})` : ""}`) : "no page we have read says where"}`);
  return { data: { ...hit, places: at }, slug: hit.slug, read: look.page(hit.slug!)?.read_at };
}

function card(hit: Hit) {
  if (hit.kind === "names") {
    const all = look.all("select t.kind, t.name, t.slug from shared_name s join thing t on t.slug = s.slug and t.ref is null where s.page = ? order by t.weight desc", hit.slug);
    // A disambiguation page may link only one readable subject and a skipped cutscene.
    if (all.length === 1 && all[0].kind === "monster") return monsterCard(all[0].slug);
    out.length = 0;
    say("", `${hit.name}: several things share this name. Ask for one by its full name.`);
    for (const t of all) out.push(`  ${t.name} (${t.kind === "unread" ? "page not read yet" : t.kind})`);
    return { data: { ...hit, choices: all }, slug: hit.slug, read: look.page(hit.slug!)?.read_at };
  }
  if (hit.kind === "quest") return questCard(hit.ref!);
  if (hit.kind === "monster") return monsterCard(hit.slug!);
  if (hit.kind === "place") return placeCard(hit.slug!);
  if (hit.kind === "shop") return shopCard(hit.slug!);
  if (["npc", "quests"].includes(hit.kind)) {
    const done = whereCard(hit), qs = look.all("select distinct q.id, q.name, q.page, q.gone from quest_giver g join quest q on q.id = g.quest where g.slug = ?1 or q.page = ?1 order by q.page, q.n", hit.slug);
    const npc = look.npc(hit.slug!), given = new Set(qs.map((q) => q.page));
    say("Quests", some(qs, 40, (q) => q.name));
    say("Also", some(npc.has.filter((h) => h.what !== "place" && !given.has(h.slug)), 12, (h) => h.name));
    say("Note", cut(npc.notes.join(" "), 300));
    return { ...done, data: { ...done.data, quests: qs, offers: npc.has, notes: npc.notes } };
  }
  if (hit.kind === "faction") return factionCard(hit);
  if (hit.kind === "event") return eventCard(hit);
  if (hit.kind === "word") return wordCard(hit);
  if (["guide", "badge", "list", "words"].includes(hit.kind)) return partsCard(hit);
  return howCard(hit, true);
}

const spot = (p: { name: string; join_name?: string | null }) => `${p.name}${p.join_name ? ` (/join ${p.join_name})` : ""}`;
const base = (hit: Hit, data: object) => ({ data: { ...hit, ...data }, slug: hit.slug, read: look.page(hit.slug!)?.read_at });

function factionCard(hit: Hit) {
  const f = look.faction(hit.slug!), of = (what: string) => f.has.filter((h) => h.what === what);
  say("", `${hit.name} (reputation)`);
  say("Leader", some(of("leader"), 5, spot));
  say("Places", some(of("place"), 12, spot));
  say("Shops", some(of("shop"), 8, spot));
  if (f.quests.length) out.push("Quests that give reputation:");
  for (const q of f.quests.slice(0, 16)) out.push(`  ${q.name}: +${q.amount.toLocaleString("en-US")}${q.every ? " (daily)" : ""}${q.giver ? `, ${q.giver}` : ""}`);
  if (f.quests.length > 16) out.push(`  and ${f.quests.length - 16} more`);
  const ranks = Map.groupBy(f.items, (i) => i.rank);
  if (ranks.size) out.push("Items by rank:");
  for (const [rank, is] of ranks) out.push(`  ${rank}: ${cut(some(is, 8, (i) => i.name), 220)}`);
  say("Note", cut(f.notes.join(" "), 300));
  return base(hit, f);
}

function eventCard(hit: Hit) {
  const e = look.event(hit.slug!), years = [...new Set(e.has.map((h) => h.year).filter(Boolean))].sort().reverse();
  say("", `${hit.name} (event)${e.occasion ? `: ${e.occasion}` : ""}`);
  say("When", e.dates);
  say("Tag", e.tag);
  say("Years on the page", years.length > 1 ? `${years.at(-1)} to ${years[0]}` : years[0]);
  const last = e.has.filter((h) => h.year === (years[0] ?? null));
  if (years[0]) out.push(`In ${years[0]}:`);
  for (const [what, hs] of [...Map.groupBy(last, (h) => h.what ?? "Links")].slice(0, 22)) out.push(`  ${what}: ${cut(some(hs, 10, spot), 260)}`);
  for (const p of e.has.length ? [] : look.parts(hit.slug!).slice(0, 12)) out.push(`  ${p.head ? `${p.head}: ` : ""}${cut(p.text, 300)}`);
  return base(hit, e);
}

function wordCard(hit: Hit) {
  const all = look.words(hit.name);
  for (const w of all) say("", `${w.short ? `${w.short} = ` : ""}${w.term}${w.meaning ? `: ${cut(w.meaning, 500)}` : ""}${w.slug ? `  [${w.slug}]` : ""}`);
  const pages = uniq(all.map((w) => w.term as string)).flatMap((n) => look.find(n, undefined, 8).filter((h) => h.exact && h.kind !== "word" && h.kind !== "unread"));
  say("Pages", some(pages, 6, (h) => `${h.name} (${h.kind})`));
  return { data: { ...hit, meanings: all, pages }, slug: all.length ? (all[0].short && !all[0].meaning ? "abbreviations-acronyms" : "glossary") : null, read: null };
}

function partsCard(hit: Hit) {
  const parts = look.parts(hit.slug!);
  say("", `${hit.name} (${hit.kind})`);
  for (const p of parts.slice(0, 30)) out.push(`${p.head ? `${p.head}: ` : ""}${cut(p.text, 400)}`);
  if (parts.length > 30) out.push(`and ${parts.length - 30} more pieces; --json gives them all`);
  return base(hit, { parts });
}

const verb = words[0], rest = words.slice(1).join(" ").trim();
const ITEMS = ["item", "class", "objective", "unread"];
if (!words.length || ["help", "--help", "-h"].includes(verb)) console.log(HELP);
else if (verb === "sql" && rest) {
  const q = rest === ".tables" ? "select name, sql from sqlite_master where type = 'table' and name not like 'words_%' and name not like 'grams_%' and name not like 'sqlite_%'" : rest;
  try { const rows = look!.all(q); console.log(json ? JSON.stringify(rows, null, 1) : rest === ".tables" ? rows.map((r) => r.sql).join("\n") : rows.slice(0, 200).map((r) => Object.values(r).join(" | ")).join("\n")); } catch (e) { fail(`The question didn't work: ${(e as Error).message}`); }
} else if (verb === "facts") { const f = look!.facts(); if (!json) out.push(JSON.stringify(f, null, 1)); show(f); }
else if (verb === "search" && rest) {
  const hits = look!.find(rest, undefined, 25);
  if (!hits.length) fail(`Nothing fits "${rest}".`);
  for (const h of hits) out.push(`${h.name} (${h.kind === "unread" ? "page not read yet" : h.kind})${h.slug ? `  ${h.slug}` : ""}`);
  show(hits);
} else {
  let done: { data: unknown; slug: string | null; read?: string | null };
  if (verb === "quest" && rest) {
    const id = /^\d+$/.test(rest) ? look!.one("select s.main id, i.sure from quest_id i join quest_same s on s.quest = i.quest where i.id = ? order by i.sure desc", +rest) : null;
    if (/^\d+$/.test(rest) && !id) { const own = look!.one("select name, asks from own_quest where id = ?", +rest); fail(own ? `Quest ${rest} is ${own.name}${own.asks ? ` (asks for ${own.asks})` : ""}; no wiki page we have read matches it.` : `We don't know a quest ${rest}.`); }
    if (id && !id.sure) say("", `Quest ${rest} is probably this one; only the name matches.`);
    done = questCard(id ? id.id : pick(rest, ["quest"]).ref!);
  } else if (verb === "drops" && rest) done = monsterCard(pick(rest, ["monster"]).slug!, true);
  else if (verb === "where" && rest) done = whereCard(pick(rest, ["monster", "npc", "place", "shop", "quests"]));
  else if (verb === "how" && rest) done = howCard(pick(rest, ITEMS, (h) => { const w = look!.ways(h.name, h.slug); return w.drops.length + w.sold.length + w.quests.length > 0 || !!h.slug && look!.item(h.slug).some((t) => t.ways.length); }));
  else done = card(pick(words.join(" ")));
  show(done.data, done.slug, done.read);
}
