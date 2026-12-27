// Turns one saved wiki page into typed records. What a page does not say stays empty; nothing is filled in.
import { allLinks, blocks, get, plain, sections, tidy, type Block, type Field, type Item, type Link, type Run, type Section } from "./page";

export type Raw = { p: string; s: number; to: string; t: string; g: string[]; b: string[]; h: string; at: string };
export type Kind = "quests" | "monster" | "place" | "shop" | "npc" | "item" | "class" | "faction" | "event" | "guide" | "badge" | "words" | "names" | "list";

// Pages that hold nothing of their own, with the reason.
export function skipped(p: string, b: string[] = []): string | null {
  if (/^(template|nav|system|admin|forum|search|sandbox|archive):/.test(p)) return "a page the wiki uses for itself";
  if (/^deleted[_:-]/.test(p)) return "deleted on the wiki";
  if (/^sort-by-/.test(p)) return "a sorted list of other pages";
  if (b.some((x) => /^(character pages?|players?)$/i.test(x))) return "a player's page";
  if (b.includes("Cutscene Scripts")) return "a cutscene script";
  return null;
}

export type Source = { how: "drop" | "do"; text: string; links: Link[] };
export type Need = { name: string; to: string | null; count: number; stack: number | null; sources: Source[] };
export type Gain = { name: string; to: string | null; count: number; how: "fixed" | "random" | "choice" };
export type Quest = {
  name: string; places: Link[]; givers: Link[]; begun: string[]; text: string; done: string; needs: Need[];
  gold: number | null; exp: number | null; reps: { faction: string; to: string | null; amount: number }[]; gains: Gain[];
  rules: string[]; notes: string[]; after: string[]; afterPrevious: boolean;
  gone: Gone; once: boolean; every: "day" | "week" | "month" | null; member: boolean; level: number | null; ranks: { rank: number; name: string }[];
};
// "rare" can no longer be got; "pseudo" is gone but may come back; "seasonal" only comes back at its time of year.
export type Gone = "rare" | "pseudo" | "seasonal" | null;
export type Drop = { name: string; to: string | null; temp: boolean; gone: Gone; count: number; during: { quest: string; to: string | null; gone: Gone }[]; notes: string[] };
export type Monster = { version: string; places: Link[]; level: string | null; hp: number | null; difficulty: string | null; attacks: string[]; drops: Drop[]; notes: string[]; icons: string[] };
export type Place = {
  join: string | null; limit: number | null; kind: string | null; levels: string | null; about: string;
  monsters: { name: string; to: string | null; count: number | null }[]; npcs: Link[]; quests: Link[]; shops: Link[]; access: string[]; needs: string[]; notes: string[];
};
export type Ware = { name: string; to: string | null; tab: string; price: string; costs: { name: string; to: string | null; count: number }[]; extra: string; icons: string[] };
export type Way = { how: "shop" | "quest" | "drop" | "merge" | "place" | "other"; text: string; links: Link[] };
export type Thing = {
  version: string; type: string | null; price: string | null; costs: Ware["costs"]; ways: Way[]; sellback: string | null; rarity: string | null; about: string;
  damage: string | null; level: string | null; needs: string[]; notes: string[]; icons: string[]; stats: string | null; effects: string[]; skills: Skill[];
};
export type Skill = { name: string; rank: number | null; mana: string | null; cooldown: string | null; type: string | null; range: string | null; about: string };
export type Shop = { places: Link[]; where: string[]; notes: string[]; wares: Ware[] };

const num = (s: string) => Number(s.replace(/,/g, ""));
const uniq = <T>(xs: T[], key: (x: T) => string) => [...new Map(xs.map((x) => [key(x), x])).values()];
const linkKey = (l: Link) => l.to;
// "None" and "N/A" mean the list is empty.
const nothing = (s: string) => /^(n\/?a|none|-)?\.?$/i.test(s);

export function kindOf(r: Pick<Raw, "p" | "b" | "g" | "t"> & { h?: string }): Kind | null {
  if (skipped(r.p, r.b)) return null;
  // "Void Highlord usually refers to:" and then the pages that share the name.
  if (r.g.includes("disambiguation")) return "names";
  const b = r.b.join(">");
  if (/^(glossary|abbreviations-acronyms)$/.test(r.p)) return "words";
  if (/^(bolbadge|charpage):/.test(r.p)) return "badge";
  if (/(^|-)boosted-items-/.test(r.p) || />(Mini-?Games|Wars)\b/i.test(b)) return "guide";
  if (/>Classes\b/.test(b) || /\(class\)|\bclass$/i.test(r.t) && />Items/.test(b)) return "class";
  if (/>Items\b/.test(b)) return "item";
  if (/>Quests\b/.test(b)) return "quests";
  if (/>Monsters\b/.test(b)) return "monster";
  if (/>Locations\b/.test(b)) return "place";
  if (/>Shops\b/.test(b)) return "shop";
  if (/>NPCs?\b/.test(b)) return "npc";
  if (/>Factions\b/.test(b)) return "faction";
  // Some places are filed under the event they belong to.
  if (/>Events\b/.test(b)) return /Map Name|Access Points/.test(r.h ?? "") ? "place" : "event";
  if (r.p.startsWith("story:")) return "quests";
  // Pages without a trail say what they are in their tags or their name.
  const g = new Set(r.g);
  if (g.has("monster")) return "monster";
  if (g.has("npc")) return "npc";
  if (g.has("quest")) return "quests";
  if (g.has("shop") || g.has("merge")) return "shop";
  if (g.has("location")) return "place";
  if (g.has("class")) return "class";
  if (g.has("shopitem") && /Sellback:/i.test(r.h ?? "")) return "item";
  if (r.b.includes("Weapon Damage Chart")) return "list";
  if (g.has("faction")) return "faction";
  if (/-quests?$/.test(r.p)) return "quests";
  if (/-(shop|merge)(-\d+)?$/.test(r.p)) return "shop";
  if (/^(list-of|how-to|guide)/.test(r.p)) return "guide";
  if (/>(Other Info|Guides?|Game Info|Game Mechanics)\b/.test(b)) return "guide";
  return b === "AQWorlds Wiki>World" || b === "AQWorlds Wiki" ? "list" : null;
}

const lines = (f: Field | null): Run[] => (f ? [...f.runs, ...f.items] : []);
const linksOf = (f: Field | null): Link[] => uniq([...(f?.runs ?? []).flatMap((r) => r.links), ...allLinks(f?.items ?? [])], linkKey);
const saidIn = (f: Field | null): string[] => lines(f).map((l) => ("kids" in l && (l as Item).kids.length ? `${l.text} ${(l as Item).kids.map((k) => k.text).join("; ")}` : l.text)).filter((s) => !nothing(s));

// "Crocus Poison x4 (Stacks up to 40)"
export function counted(text: string): { name: string; count: number; stack: number | null } {
  let s = tidy(text), stack: number | null = null;
  s = tidy(s.replace(/\(\s*stacks?(?: up)? to ([\d,]+)\s*\)/i, (_, n) => { stack = num(n); return ""; }));
  const m = /^(.*?)\s*\bx\s*([\d,]+)\s*$/i.exec(s) ?? /^(.*?)\s*\bx\s*([\d,]+)(?=\s*\(|-\d)/i.exec(s);
  return m && m[1] ? { name: tidy(m[1]), count: num(m[2]) || 1, stack } : { name: s, count: 1, stack };
}
const linked = (i: Run): Link | null => i.links[0] ?? null;

function sourcesOf(i: Item): Source[] {
  const out: Source[] = [];
  const add = (k: Item, dropping: boolean) => {
    const head = /^dropped (by|from|during)\b/i.test(k.text);
    const drop = dropping || head;
    if (k.kids.length && (!k.links.length || /:$/.test(k.text))) return k.kids.forEach((x) => add(x, drop));
    if (k.text) out.push({ how: drop ? "drop" : "do", text: k.text, links: k.links });
    k.kids.forEach((x) => add(x, drop));
  };
  i.kids.forEach((k) => add(k, false));
  return out;
}

const NEED = /^(items? required|required items?)$/i;
const GAINS: [RegExp, Gain["how"]][] = [
  [/^items?$/i, "fixed"],
  [/(at random|one of the following items?|one of the following)$/i, "random"],
  [/you may (also )?choose/i, "choice"],
];
const goneOf = (icons: string[]): Gone => (icons.some((x) => /^rare/i.test(x)) ? "rare" : icons.some((x) => /^pseudo/i.test(x)) ? "pseudo" : icons.some((x) => /^seasonal/i.test(x)) ? "seasonal" : null);
const LEAD = /^(quest|item) locations?$/i;

// What a line says in brackets, apart from the line. Brackets inside brackets stay with the outer pair.
// Only brackets that explain something count; "(Rare)" or "(Armor)" are part of a name.
export function asides(text: string): { bare: string; said: string[] } {
  const said: string[] = [];
  let bare = "", depth = 0, from = 0;
  const cut = (to: number) => {
    const t = tidy(text.slice(from + 1, to));
    if (/^(only |dr\w*p\w* |during |used |must |\w+ .* only$)/i.test(t)) said.push(t); else bare += text.slice(from, to + 1);
  };
  for (let i = 0; i < text.length; i++) {
    if (text[i] === "(" && depth++ === 0) { from = i; continue; }
    if (text[i] === ")" && depth > 0) { if (--depth === 0) cut(i); continue; }
    if (depth === 0) bare += text[i];
  }
  // A bracket never closed runs to the end of the line.
  if (depth > 0) cut(text.length);
  return { bare: tidy(bare), said };
}

const quoted = (s: string): string[] => {
  // One name in quotes and nothing else: its own quotes stay ("Odd's 'n' Ends").
  const whole = /^['"“](.+)['"”]\.?$/.exec(s.trim());
  if (whole && !/['"”]\s*(,|or|and|&)\s*['"“]/.test(whole[1])) return [tidy(whole[1])];
  // Quest names carry apostrophes of their own, so a quote closes only before a space, a mark or the end.
  const out: string[] = [];
  for (const m of s.matchAll(/(?:^|[\s(,])['"“](.+?)['"”](?=[\s).,;:]|$)/g)) out.push(tidy(m[1]));
  return out;
};

// What the quest giver says. Talk between several people puts each name in bold, like a label.
const KNOWN = /^(items?\b.*|required items?|requ?ie?rements?|rewards?|notes?|you (may|will).*|quests? (begun|locations?).*|item locations?|removed quests?)$/i;
// A page ends by thanking the players who sent it in; that is no part of the talk.
const CREDIT = /(^|\n)Thanks to (?!you\b|your\b|our\b|the\b|my\b|this\b|that\b)[^\n]{1,200}$/;
const spoken = (s: Section): string =>
  [...s.intro.map((x) => x.text), ...[...s.fields].filter(([k, f]) => !KNOWN.test(k) && f.text).map(([k, f]) => `${k}: ${f.text}`)].filter(Boolean).join("\n").replace(CREDIT, "").trim();

export function readQuests(r: Raw): Quest[] {
  const all = sections(blocks(r.h), LEAD);
  const quests = all.filter((s) => get(s, NEED) || get(s, /^rewards?$/i));
  return quests.map((s) => {
    const needs = (get(s, NEED)?.items ?? []).filter((i) => i.text && !nothing(i.text)).map((i): Need => ({ ...counted(i.text), to: linked(i)?.to ?? null, sources: sourcesOf(i) }));
    const q: Quest = {
      name: s.path.at(-1) || r.t, places: linksOf(get(s, LEAD, true)), givers: linksOf(get(s, /^quests? begun from$/i, true)),
      begun: saidIn(get(s, /^quests? begun from$/i, true)), text: spoken(s),
      done: s.folds.filter((f) => /when completed/i.test(f.title)).map((f) => plain(f.blocks)).join("\n"),
      needs, gold: null, exp: null, reps: [], gains: [], rules: [], notes: [], after: [], afterPrevious: false,
      gone: null, once: false, every: null, member: false, level: null, ranks: [],
    };
    for (const i of lines(get(s, /^rewards?$/i))) {
      let m;
      if ((m = /^([\d,]+)\s*gold/i.exec(i.text))) q.gold = num(m[1]);
      else if ((m = /^([\d,]+)\s*e?xp/i.exec(i.text))) q.exp = num(m[1]);
      else if ((m = /^\+?([\d,]+)\s*rep\s*:?\s*(.*)$/i.exec(i.text))) q.reps.push({ faction: tidy(m[2]), to: linked(i)?.to ?? null, amount: num(m[1]) });
      else if (i.links.length) { const c = counted(i.text); q.gains.push({ name: c.name, count: c.count, to: linked(i)!.to, how: "fixed" }); }
    }
    for (const [k, f] of s.fields) {
      const how = GAINS.find(([re]) => re.test(k))?.[1];
      if (!how || NEED.test(k)) continue;
      for (const i of f.items) {
        if (!i.text || nothing(i.text)) continue;
        // A heading line such as "Weapons" holds the items under it.
        for (const x of i.kids.length && !i.links.length ? i.kids : [i]) { const c = counted(x.text); q.gains.push({ name: c.name, count: c.count, to: linked(x)?.to ?? null, how }); }
      }
    }
    // Rules and notes above the tabs hold for every quest under them.
    for (let at: Section | null = s; at; at = at.up) {
      q.rules.push(...saidIn(get(at, /^requ?ie?rements?$/i)));
      q.notes.push(...saidIn(get(at, /^notes?$/i)));
    }
    const beside = quests.filter((o) => o.up === s.up);
    gates(q, s, beside.indexOf(s), beside.length);
    return q;
  });
}

// "All quests other than 'X' can only be completed once": the limit a note sets is not for the quests it leaves out.
const NUMBERS = ["", "", "two", "three", "four", "five"];
function leftOut(t: string, name: string, at: number, of: number): boolean {
  const but = /\b(?:other than|aside from|apart from|with the exception of|except(?:ing)?(?: for)?)\b(.*)/i.exec(t)?.[1].split(/\bcan\b|\)/)[0];
  if (!but) return false;
  if (but.toLowerCase().includes(name.toLowerCase())) return true;
  const m = /\bthe (first|last)(?: (two|three|four|five))?\b/i.exec(but);
  if (!m) return false;
  const n = m[2] ? NUMBERS.indexOf(m[2].toLowerCase()) : 1;
  return m[1].toLowerCase() === "first" ? at < n : at >= of - n;
}

function gates(q: Quest, s: Section, at: number, of: number) {
  const icons = [...s.intro, ...(s.up?.intro ?? [])].flatMap((x) => x.icons);
  q.gone = goneOf(icons);
  q.member = icons.some((i) => /^legend/i.test(i)) || /\(legend\)$/i.test(q.name);
  for (const t of [...q.rules, ...q.notes]) {
    if (leftOut(t, q.name, at, of)) continue;
    const every = /\b(?:once|one of these quests\b.*) (?:per|a|every|each) (day|week|month)\b/i.exec(t)?.[1].toLowerCase() as Quest["every"];
    if (every || /\bdaily quest\b/i.test(t)) q.every ??= every ?? "day";
    else if (/\bonly be (completed|done|turned in) (only )?once\b|\bcompleted only once\b|\bbe only (completed|done) once\b/i.test(t)) q.once = true;
    if (/\bmust be (a )?(legend|member)\b|\blegends? only\b(?!.*previous)/i.test(t) && !/previously|former/i.test(t)) q.member = true;
  }
  for (const t of q.rules) {
    let m;
    if ((m = /\blevel (\d+)/i.exec(t)) && !/below|or lower|under/i.test(t)) q.level = Math.max(q.level ?? 0, num(m[1]));
    const held = inventoryRank(t);
    if (held) q.ranks.push(held);
    else for (const k of t.matchAll(/\brank (\d+)\s+(?:in\s+|with\s+)?([A-Z][^.,;]*?)(?=\s+(?:in your inventory|to access|or higher|and)\b|[.,;]|$)/gi)) q.ranks.push({ rank: num(k[1]), name: tidy(k[2]) });
    if (/\bcomplete/i.test(t)) {
      if (/\bprevious\b/i.test(t)) q.afterPrevious = true;
      q.after.push(...quoted(t));
    }
  }
  q.after = [...new Set(q.after)].filter((n) => n !== q.name);
}

export function readMonster(r: Raw): Monster[] {
  const all = sections(blocks(r.h), /^locations?$/i).filter((s) => get(s, /^(total hp|level|attacks?|items? dropped|temporary items? dropped|locations?)$/i));
  return all.map((s) => {
    const drops: Drop[] = [];
    const take = (items: Item[], temp: boolean, rare: boolean) => {
      for (const i of items) {
        if (!i.text || nothing(i.text)) continue;
        const during: Drop["during"] = [];
        const add = (text: string, links: Link[], gone: Gone) => {
          const names = quoted(text);
          for (const n of names.length ? names : [tidy(text)]) if (n && !during.some((d) => d.quest === n)) during.push({ quest: n, to: links.find((l) => n.includes(l.text) || l.text.includes(n))?.to ?? null, gone });
        };
        const walk = (k: Item): void => (k.kids.length ? k.kids.forEach(walk) : /quest/i.test(k.text) || k.links.length ? add(k.text.replace(/\s+quests?\.?$/i, ""), k.links, goneOf(k.icons)) : undefined);
        i.kids.forEach(walk);
        let name = i.text, links = i.links;
        const notes: string[] = [];
        const { bare, said } = asides(name);
        if (said.length) {
          let inside: Link[] = [];
          for (const t of said) {
            // Typos on the pages: "Droppred", "Droppd".
            const m = /^(?:only )?(?:dr\w*p\w* )?(?:only )?(?:upon .*?)?(?:during|while on|when on)(?: the)?(?: quests?)?[\s:]+(.*?)(?: quests?)?$/i.exec(t);
            const here = links.filter((l) => l.text && t.includes(l.text));
            inside = [...inside, ...here];
            if (m) add(m[1], here, goneOf(i.icons));
            if (!m || /^dr\w* upon/i.test(t)) notes.push(t);
          }
          // A quest can have the item's own name, so the item keeps a link only when there are two of them.
          const own = links.length > inside.length || inside.filter((l) => l.text === counted(bare).name).length > 1 ? links.slice(0, 1) : [];
          name = bare; links = own;
        }
        const c = counted(name), own = links[0];
        const past = during.length > 0 && during.every((d) => d.gone === "rare" || d.gone === "pseudo");
        drops.push({ name: c.name, count: c.count, to: own && c.name.includes(own.text) ? own.to : null, temp, gone: rare || past ? "rare" : goneOf(i.icons), during, notes });
      }
    };
    for (const [k, f] of s.fields) if (/dropped$/i.test(k)) take(f.items, /^temp/i.test(k), /rare/i.test(k));
    const fold = (bs: Block[], rare: boolean) => bs.forEach((b) => { if (b.t === "list") take(b.items, false, rare); });
    for (const f of s.folds) if (/items? dropped/i.test(f.title)) fold(f.blocks, /rare/i.test(f.title));
    const text = (re: RegExp) => { const t = lines(get(s, re)).map((l) => l.text).filter(Boolean)[0]; return t && !nothing(t) ? t : null; };
    const hp = /[\d,]+/.exec(text(/^total hp$/i) ?? "")?.[0];
    return {
      version: s.path.join(" / "), places: linksOf(get(s, /^locations?$/i, true)), level: text(/^level$/i) ?? /\blevel (\d+)/i.exec(s.path.join(" "))?.[1] ?? null,
      hp: hp ? num(hp) : null, difficulty: text(/^difficulty$/i), attacks: saidIn(get(s, /^attacks?$/i)), drops,
      notes: saidIn(get(s, /^notes?$/i)), icons: [...new Set([...s.intro, ...(s.up?.intro ?? [])].flatMap((x) => x.icons))],
    };
  });
}

export function readPlace(r: Raw): Place | null {
  const all = sections(blocks(r.h), /^map name$/i);
  const every = (re: RegExp) => all.map((s) => get(s, re)).filter((f): f is Field => !!f);
  const names = every(/^map name$/i), monsters = every(/^monsters?$/i), access = every(/^access points?$/i);
  if (!names.length && !monsters.length && !access.length) return null;
  const head = all.flatMap((s) => [...s.headings, ...s.intro.map((x) => x.text)]).map((t) => /^(dungeon|town|boss|war|arena|house|challenge|[a-z ]{3,20})\s*[-–]\s*(?:levels?\s+(.+)|(all) levels?)$/i.exec(t)).find(Boolean);
  const ways = access.flatMap((f) => [f.text, ...f.items.flatMap((i) => [i.text, ...i.kids.map((k) => `${i.text} ${k.text}`)].slice(i.kids.length ? 1 : 0))]).filter((t) => !nothing(t));
  const join = tidy(names[0]?.text ?? "") || names[0]?.items[0]?.text || ways.map((w) => /\/join (\S+)/i.exec(w)?.[1]).find(Boolean) || "";
  const limit = every(/^room limit$/i).map((f) => /\d+/.exec(f.text || f.items[0]?.text || "")?.[0]).find(Boolean);
  const links = (re: RegExp) => uniq(every(re).flatMap((f) => linksOf(f)), linkKey);
  return {
    join: nothing(join) ? null : join.toLowerCase().replace(/^\/?join\s+/, ""), limit: limit ? num(limit) : null, kind: head?.[1] ?? null, levels: head ? head[2] ?? "all" : null,
    about: all[0].intro.map((x) => x.text).filter((t) => t && !head?.[0].includes(t) && !/^(thanks to|explore this area)/i.test(t))[0] ?? "",
    monsters: uniq(monsters.flatMap((f) => f.items.flatMap((i) => [i, ...i.kids])).filter((i) => i.text && !nothing(i.text)).map((i) => {
      const c = counted(i.text); return { name: c.name, to: linked(i)?.to ?? null, count: /x\s*\d/i.test(i.text) ? c.count : null };
    }), (m) => m.to ?? m.name),
    npcs: links(/^npcs?$/i), quests: links(/^quests?$/i), shops: links(/^shops?$/i), access: [...new Set(ways)],
    needs: [...new Set(every(/^(access )?requirements?$/i).flatMap(saidIn))], notes: [...new Set(every(/^notes?$/i).flatMap(saidIn))],
  };
}

export function readShop(r: Raw): Shop | null {
  const all = sections(blocks(r.h), /^locations?$/i);
  const wares: Ware[] = [];
  for (const s of all) for (const t of s.tables) {
    const at = (re: RegExp) => t.head.findIndex((h) => re.test(h));
    const name = at(/^(name|items?)$/i), price = at(/^(price|cost)$/i);
    if (name < 0 || price < 0) continue;
    for (const row of t.rows) {
      const n = row[name], p = row[price];
      if (!n?.text) continue;
      wares.push({
        name: n.text, to: linked(n)?.to ?? null, tab: s.path.join(" / "), price: p?.text ?? "", costs: costsOf(p),
        extra: row.map((c, i) => (i === name || i === price || !t.head[i] || !c.text ? "" : `${t.head[i]}: ${c.text}`)).filter(Boolean).join("; "),
        icons: [...new Set(row.flatMap((c) => c.icons))],
      });
    }
  }
  const spots = all.map((s) => get(s, /^locations?$/i)).filter((f): f is Field => !!f);
  if (!wares.length && !spots.length) return null;
  return { places: uniq(spots.flatMap((f) => linksOf(f)), linkKey), where: [...new Set(spots.flatMap(saidIn))], notes: [...new Set(all.flatMap((s) => saidIn(get(s, /^notes?$/i))))], wares };
}

// "Shadow Fragment x65, Void Aura x3 and 5,000 Gold": every linked thing with its count, then gold and AC.
export function costsOf(p: Run | undefined): Ware["costs"] {
  if (!p) return [];
  const out: Ware["costs"] = [];
  let from = 0;
  for (const l of p.links) {
    const i = l.text ? p.text.indexOf(l.text, from) : -1;
    if (i < 0) continue;
    from = i + l.text.length;
    const m = /^\s*x\s*([\d,]+)/i.exec(p.text.slice(from));
    out.push({ name: l.text, to: l.to, count: m ? num(m[1]) : 1 });
  }
  let rest = p.text;
  for (const l of p.links) rest = rest.replace(l.text, "");
  const gold = /([\d,]+)\s*gold/i.exec(rest), ac = /([\d,]+)\s*(?:acs?|adventure ?coins?)\b/i.exec(rest);
  if (gold) out.push({ name: "Gold", to: null, count: num(gold[1]) });
  if (ac) out.push({ name: "AC", to: null, count: num(ac[1]) });
  return out;
}

const WAY: [RegExp, Way["how"]][] = [[/\breward|\bquests?\b/i, "quest"], [/\bdrop(s|ped)?\b/i, "drop"], [/\bmerge\b/i, "merge"], [/\bshops?\b/i, "shop"]];
const wayOf = (t: string): Way["how"] => WAY.find(([re]) => re.test(t))?.[1] ?? "other";

/** An item or class page: one record for every version of it on the page. */
export function readThing(r: Raw): Thing[] {
  return sections(blocks(r.h), /^(locations?|price)$/i).map((s) => {
    const text = (re: RegExp) => { const t = saidIn(get(s, re)).join("; "); return t && !nothing(t) ? t : null; };
    const costs: Thing["costs"] = [], ways: Way[] = [], price: string[] = [];
    for (const l of lines(get(s, /^prices?$/i))) {
      const kids = "kids" in l ? (l as Item).kids : [], how = wayOf(l.text);
      if (kids.length && (how === "merge" || /following/i.test(l.text) && how === "other")) { costs.push(...kids.flatMap(costsOf)); price.push(kids.map((k) => k.text).join(", ")); continue; }
      if (kids.length && how !== "other") { for (const k of kids) ways.push({ how, text: k.text, links: k.links }); continue; }
      if (!l.text) continue;
      if (/^n\/?a\b/i.test(l.text)) { if (/\(/.test(l.text) || l.links.length) ways.push({ how, text: l.text.replace(/^n\/?a\s*/i, "").replace(/^\((.*)\)$/, "$1"), links: l.links }); }
      else { costs.push(...costsOf(l)); price.push(l.text); }
    }
    // "Shop - Place": the shop comes first. A line with one link can be either, so its page's kind tells.
    for (const l of lines(get(s, /^locations?$/i))) for (const x of "kids" in l && (l as Item).kids.length ? (l as Item).kids : [l]) {
      if (!x.text || nothing(x.text)) continue;
      ways.push({ how: x.links.length > 1 || /\b(shop|merge)\b/i.test(x.text) ? "shop" : "place", text: x.text, links: x.links });
    }
    // Long lists sit in a fold of their own: "List of Locations", "List of Monsters".
    for (const f of s.folds) {
      const how = /^list of (locations|monsters|quests|shops)$/i.exec(f.title.replace(/^[+-]\s*/, "").trim())?.[1].toLowerCase();
      if (how) for (const l of allLinks(f.blocks.flatMap((b) => (b.t === "list" ? b.items : [])))) ways.push({ how: how === "locations" ? "place" : how === "monsters" ? "drop" : how === "quests" ? "quest" : "shop", text: l.text, links: [l] });
    }
    const skills = s.folds.flatMap((f) => sections(f.blocks, /^rank needed$/i).filter((k) => get(k, /^(rank needed|cooldown)$/i)).map((k): Skill => {
      const t = (re: RegExp) => { const v = saidIn(get(k, re)).join(" "); return v && !nothing(v) ? v : null; }, rank = /\d+/.exec(t(/^rank needed$/i) ?? "")?.[0];
      return { name: [f.title, ...k.path].join(" / "), rank: rank ? +rank : null, mana: t(/^mana cost$/i), cooldown: t(/^cooldown$/i), type: t(/^type$/i), range: t(/^range$/i), about: t(/^description$/i) ?? "" };
    }));
    const icons = [...new Set([...s.intro, ...(s.up?.intro ?? [])].flatMap((x) => x.icons))];
    return {
      version: s.path.join(" / "), type: text(/^type$/i), price: price.join("; ") || null, costs, ways: uniq(ways, (w) => w.how + w.text), sellback: text(/^sell ?back$/i),
      rarity: text(/^rarity$/i)?.replace(/ rarity$/i, "") ?? null, about: text(/^description$/i) ?? "", damage: text(/^(base|weapon) damage$/i), level: text(/^(base )?level$/i),
      needs: saidIn(get(s, /^requirements?$/i)), notes: saidIn(get(s, /^notes?$/i)), icons, stats: text(/^stat model$/i), effects: saidIn(get(s, /^special effects?$/i)), skills,
    };
  }).filter((x) => x.price || x.ways.length || x.sellback || x.rarity || x.skills.length);
}

type Said = { label: string; year: string | null; tab: string | null; b: Block };
// Every block with the label, tab and year it stands under, however deep it is folded away.
function* walk(bs: Block[], year: string | null = null, tab: string | null = null): Generator<Said> {
  let label = "";
  for (const b of bs) {
    if (b.t === "label") label = b.name;
    else if (b.t === "tabs") { for (const t of b.tabs) yield* walk(t.blocks, year, t.name); label = ""; }
    else if (b.t === "fold") yield* walk(b.blocks, /^((?:19|20)\d\d)\b/.exec(b.title)?.[1] ?? year, tab);
    else yield { label, year, tab, b };
  }
}
const itemsOf = (b: Block): Item[] => (b.t === "list" ? b.items : b.t === "text" && b.text ? [{ ...b, kids: [] }] : []);
const flat = (is: Item[]): Item[] => is.flatMap((i) => [i, ...flat(i.kids)]);
const thanks = (s: string) => /^\W*thanks to\b/i.test(s);

export type Faction = { leaders: Link[]; places: Link[]; shops: Link[]; notes: string[]; quests: { giver: string | null; giverTo: string | null; name: string; amount: number; every: "day" | null }[]; items: { name: string; to: string | null; rank: number }[] };
export function readFaction(r: Pick<Raw, "h">): Faction {
  const f: Faction = { leaders: [], places: [], shops: [], notes: [], quests: [], items: [] };
  const quest = (i: Item, giver: Item | null) => {
    const m = /^(.*?):?\s*\+?\s*([\d,]+)\s*rep/i.exec(i.text);
    if (m?.[1]) f.quests.push({ giver: giver ? tidy(giver.text) : null, giverTo: giver?.links[0]?.to ?? null, name: tidy(m[1]), amount: num(m[2]), every: i.italic ? "day" : null });
    for (const k of i.kids) quest(k, m ? giver : i);
  };
  for (const { label, b } of walk(blocks(r.h))) {
    const all = itemsOf(b), links = () => allLinks(all).filter((l) => l.text);
    if (/^leaders?$/i.test(label)) f.leaders.push(...links());
    else if (/^locations?$/i.test(label)) f.places.push(...links());
    else if (/^faction shops?(\(s\))?$/i.test(label)) f.shops.push(...links());
    else if (/^notes?$/i.test(label)) f.notes.push(...flat(all).map((i) => i.text).filter((s) => s && !thanks(s)));
    else if (/^faction quests?$/i.test(label)) all.forEach((i) => quest(i, null));
    else if (/^faction items?$/i.test(label)) for (const i of flat(all)) { const m = /^(.*?)\s*[-–(:]\s*rank\s*(\d+)/i.exec(i.text); if (m?.[1]) f.items.push({ name: tidy(m[1]), to: i.links[0]?.to ?? null, rank: Number(m[2]) }); }
  }
  for (const k of ["leaders", "places", "shops"] as const) f[k] = uniq(f[k], linkKey);
  return f;
}

export type Npc = { places: { name: string; to: string | null }[]; offers: Link[]; notes: string[] };
export function readNpc(r: Pick<Raw, "h">): Npc {
  const n: Npc = { places: [], offers: [], notes: [] };
  for (const { label, tab, b } of walk(blocks(r.h))) {
    const at = /^(?:at|in)\s+(.+)$/i.exec(tab ?? "")?.[1];
    if (at) n.places.push({ name: at, to: null });
    const all = flat(itemsOf(b));
    if (/^locations?$/i.test(label)) n.places.push(...allLinks(itemsOf(b)).filter((l) => l.text).map((l) => ({ name: l.text, to: l.to })));
    else if (/^notes?$/i.test(label)) n.notes.push(...all.map((i) => i.text).filter((s) => s && !thanks(s)));
    // What the NPC offers stands on rows of their own: "- Beleen's Quests".
    else for (const i of all) if (i.links.length && (/^[-–]\s/.test(i.text) || tidy(i.text) === tidy(i.links[0].text))) n.offers.push(...i.links.filter((l) => l.text));
  }
  return { places: uniq(n.places, (p) => p.name.toLowerCase()), offers: uniq(n.offers, linkKey), notes: [...new Set(n.notes)] };
}

export type Event = { occasion: string | null; dates: string | null; tag: string | null; has: { year: string | null; what: string | null; name: string; to: string }[] };
export function readEvent(r: Pick<Raw, "h">): Event {
  const e: Event = { occasion: null, dates: null, tag: null, has: [] };
  let what: string | null = null, last = "";
  for (const { label, year, tab, b } of walk(blocks(r.h))) {
    const place = `${year}|${tab}`;
    if (place !== last) { what = null; last = place; }
    if (b.t === "heading") { what = b.text; continue; }
    const all = flat(itemsOf(b)), text = all.map((i) => i.text).filter(Boolean).join("; ");
    if (!year && text) {
      if (/^occasion$/i.test(label)) { e.occasion ??= text; continue; }
      if (/^dates?$/i.test(label)) { e.dates = e.dates ? `${e.dates}; ${text}` : text; continue; }
      if (/^event tags?$/i.test(label)) { e.tag ??= text; continue; }
    }
    if (b.t === "text" && b.bold && b.text && !b.links.length) { what = b.text.replace(/:$/, ""); continue; }
    for (const i of all) for (const l of i.links) if (l.text) e.has.push({ year, what: what ?? (label || null), name: l.text, to: l.to });
  }
  e.has = uniq(e.has, (h) => `${h.year}|${h.what}|${h.to}`);
  return e;
}

export type Word = { term: string; short: string | null; meaning: string | null; section: string | null; to: string | null };
export function readWords(r: Pick<Raw, "h" | "p">): Word[] {
  const out: Word[] = [], glossary = r.p === "glossary";
  let section: string | null = null;
  for (const { b } of walk(blocks(r.h))) {
    if (b.t === "heading") { section = b.text; continue; }
    for (const i of flat(itemsOf(b))) {
      const m = /^[-•\s]*(.+?)\s+[-–]\s+(.+)$/.exec(i.text);
      if (!m) continue;
      const [, left, right] = m;
      if (glossary) {
        const s = /^(.*?)\s*\(([^()]+)\)$/.exec(left);
        const link = i.links.find((l) => l.text && l.text.toLowerCase() === (s?.[1] ?? left).toLowerCase());
        const shorts = s ? s[2].split(/\s*[\/,]\s*/) : [null];
        for (const short of shorts) out.push({ term: s ? s[1] : left, short, meaning: right, section, to: link?.to ?? null });
        continue;
      }
      const shorts = left.split(/\s*\/\s*/).flatMap((s) => { const o = /^\((\w+)\)\s*(\w+)$/.exec(s); return o ? [o[1] + o[2], o[2]] : [s]; });
      const terms = right.split(/\s+\/\s+/).map(tidy).filter(Boolean);
      for (const term of terms) {
        const link = i.links.find((l) => l.text && (term.toLowerCase().includes(l.text.toLowerCase()) || l.text.toLowerCase().includes(term.toLowerCase()))) ?? (terms.length === 1 && i.links.length === 1 ? i.links[0] : null);
        for (const short of shorts) out.push({ term, short, meaning: null, section, to: link?.to ?? null });
      }
    }
  }
  return uniq(out, (w) => `${w.short}|${w.term}`);
}

/** A page as headed pieces of plain text, for guides and lists that have no fixed layout. */
export function readParts(r: Pick<Raw, "h">): { head: string; text: string }[] {
  const out: { head: string; text: string }[] = [];
  const go = (bs: Block[], path: string[]) => {
    let head = "", held: Block[] = [];
    const flush = () => {
      const text = plain(held).split("\n").filter((l) => l.trim() && !thanks(l) && !/^\W*(foldunfold|table of contents|back to top)\W*$/i.test(l)).join("\n");
      if (text) out.push({ head: [...path, head].filter(Boolean).join(" > "), text });
      held = [];
    };
    for (const b of bs) {
      if (b.t === "label" || b.t === "heading") { flush(); head = b.t === "label" ? b.name : b.text; }
      else if (b.t === "tabs") { flush(); for (const t of b.tabs) go(t.blocks, [...path, head, t.name].filter(Boolean)); }
      else if (b.t === "fold") { flush(); go(b.blocks, [...path, head, b.title].filter(Boolean)); }
      else held.push(b);
    }
    flush();
  };
  go(blocks(r.h), []);
  return out;
}

export function inventoryRank(text: string) {
  const m = /^Must have ([\w '-]+) Rank (\d+) in your inventory\.?$/i.exec(text);
  return m ? { name: tidy(m[1]), rank: num(m[2]) } : null;
}
