// Turns saved AQW Wiki pages into short facts. A thing a page does not say stays null.

export type Saved = { url: string; name: string | null; read: string; html: string };

export type Node = { tag: string; attrs: Record<string, string>; kids: (Node | string)[] };

const VOID = new Set(["br", "img", "hr", "input", "meta", "link"]);
const ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', nbsp: " ", "#39": "'", rsquo: "'" };
const decode = (s: string) => s.replace(/&(#?\w+);/g, (m, e) => ENTITIES[e] ?? m).replace(/’/g, "'");

export function tree(html: string): Node {
  const root: Node = { tag: "", attrs: {}, kids: [] };
  const open = [root];
  for (const [token] of html.matchAll(/<!--[\s\S]*?-->|<[^>]*>|[^<]+/g)) {
    const top = open[open.length - 1];
    if (token.startsWith("<!--")) continue;
    if (!token.startsWith("<")) top.kids.push(decode(token));
    else if (token.startsWith("</")) {
      const tag = token.slice(2, -1).trim().toLowerCase();
      const at = open.findLastIndex((n) => n.tag === tag);
      if (at > 0) open.length = at;
    } else {
      const tag = /^<(\w+)/.exec(token)?.[1].toLowerCase();
      if (!tag) continue;
      const attrs = Object.fromEntries([...token.matchAll(/([\w-]+)="([^"]*)"/g)].map((m) => [m[1], decode(m[2])]));
      const node: Node = { tag, attrs, kids: [] };
      top.kids.push(node);
      if (!VOID.has(tag) && !token.endsWith("/>")) open.push(node);
    }
  }
  return root;
}

const elements = (n: Node) => n.kids.filter((k): k is Node => typeof k !== "string");
const find = (n: Node, ok: (n: Node) => boolean): Node[] =>
  elements(n).flatMap((k) => [...(ok(k) ? [k] : []), ...find(k, ok)]);
// Text of a node, leaving out nested lists.
const text = (n: Node | string): string =>
  typeof n === "string" ? n : n.tag === "ul" ? "" : n.tag === "br" ? "\n" : n.kids.map(text).join("");
const line = (n: Node | string) => text(n).replace(/\s+/g, " ").trim();
// The wiki's flag icons, such as legendlarge.png and raresmall.png.
const icons = (n: Node): string[] => [
  ...(n.tag === "img" ? [(n.attrs.alt ?? "").replace(/(large|small)?\.png$/, "")] : []),
  ...elements(n).filter((k) => k.tag !== "ul").flatMap(icons),
];

// Splits a page into labelled parts: a bold "Label:" and whatever follows it until the next one.
function parts(page: Node): Map<string, (Node | string)[]> {
  const out = new Map<string, (Node | string)[]>();
  let current: (Node | string)[] | null = null;
  const walk = (n: Node | string) => {
    if (typeof n !== "string" && n.tag === "strong") {
      const label = /^([A-Z][A-Za-z ]+):$/.exec(line(n))?.[1];
      if (label) {
        // A tabbed page repeats its labels, newest version first: keep the first.
        current = out.has(label) ? null : [];
        if (current) out.set(label, current);
        return;
      }
    }
    if (typeof n !== "string" && n.attrs.class === "skills") current = null;
    else if (typeof n !== "string" && (n.tag === "p" || n.tag === "div")) n.kids.forEach(walk);
    else current?.push(n);
  };
  page.kids.forEach(walk);
  return out;
}

const said = (part: (Node | string)[] | undefined) => (part ?? []).map(line).join(" ").trim();
const listItems = (part: (Node | string)[] | undefined): Node[] =>
  (part ?? []).flatMap((n) => (typeof n !== "string" && n.tag === "ul" ? elements(n).filter((k) => k.tag === "li") : []));
const subItems = (li: Node) => elements(li).filter((k) => k.tag === "ul").flatMap((u) => elements(u));
// The wiki page the first link in these nodes leads to.
function linked(nodes: (Node | string)[]): string | null {
  for (const n of nodes) {
    if (typeof n === "string" || n.tag === "ul") continue;
    const to = n.tag === "a" ? /^(?:https?:\/\/aqwwiki\.wikidot\.com)?\/([\w:-]+)$/.exec(n.attrs.href ?? "")?.[1] : null;
    const found = to ? `https://aqwwiki.wikidot.com/${to}` : linked(n.kids);
    if (found) return found;
  }
  return null;
}
const number = (s: string | undefined) => (s === undefined ? null : Number(s.replace(/,/g, "")));
const flags = (names: string[]) => ({
  memberOnly: names.includes("legend") || names.includes("member"),
  rare: names.includes("rare"),
  seasonal: names.includes("seasonal"),
});

const storyIn = (s: string) => /(?:Must have completed|Requires completion of) (?:the )?' ?(.+?) ?' quest/i.exec(s)?.[1] ?? null;

// The row for one item on a merge or quest shop page: what that shop asks for it. Null when it is not listed.
export function parseListing(saved: Saved, item: { url: string; name: string | null }) {
  const page = tree(saved.html);
  const slug = (u: string) => u.split("/").pop()!.toLowerCase();
  for (const table of find(page, (n) => n.attrs.class === "wiki-content-table")) {
    const rows = find(table, (n) => n.tag === "tr").map((tr) => elements(tr));
    const head = (rows[0] ?? []).map(line);
    for (const cells of rows.slice(1)) {
      const nameCell = cells[head.indexOf("Name")];
      const priceCell = cells[head.indexOf("Price")];
      if (!nameCell || !priceCell) continue;
      const listed = find(nameCell, (n) => n.tag === "a").some(
        (a) => slug(a.attrs.href ?? "") === slug(item.url) || line(a) === item.name,
      );
      if (!listed) continue;
      const needCell = cells[head.findIndex((h) => h === "Rank" || h === "Requirements")];
      const need = needCell ? line(needCell) : "";
      const price = line(priceCell);
      const rank = /^Rank (\d+) (.+)$/.exec(need);
      const items = priceCell.kids.flatMap((k, i) => {
        const after = priceCell.kids[i + 1];
        const qty = typeof after === "string" ? /^\s*x\s*([\d,]+)/.exec(after)?.[1] : undefined;
        return typeof k !== "string" && k.tag === "a" && qty ? [{ name: line(k), qty: number(qty) }] : [];
      });
      // A note above the tables locks the whole shop.
      const note = line(page).split(/\bName (?:Rank |Requirements )?Price\b/)[0];
      return {
        url: saved.url,
        read: saved.read,
        level: number(/Level (\d+)/i.exec(need)?.[1]),
        reputation: rank ? { name: rank[2], rank: Number(rank[1]) } : null,
        story: storyIn(need) ?? storyIn(note),
        items,
        gold: number(/([\d,]+) Gold\b/.exec(price)?.[1]),
        ac: number(/([\d,]+) AC\b/.exec(price)?.[1]),
        memberOnly: icons(nameCell).some((n) => n === "member" || n === "legend"),
      };
    }
  }
  return null;
}

export function parseClass(saved: Saved) {
  const page = tree(saved.html).kids.find((k): k is Node => typeof k !== "string")!;
  const got = parts(page);
  // Header icons come before the first labelled part.
  const first = saved.html.search(/<strong>(Locations?|Price):/);
  const header = first < 0 ? [] : icons(tree(saved.html.slice(0, first)));
  const places = got.get("Locations") ?? got.get("Location");
  const price = [said(got.get("Price")), ...listItems(got.get("Price")).map(line)].join(" ").trim();
  const priceItems = listItems(got.get("Price")).filter((li) => /^Merge/i.test(line(li))).flatMap(subItems);

  const kindOf = (where: string) =>
    priceItems.length || /\bmerge\b/i.test(where) ? "merge"
    : /dropped by|\bdrop/i.test(`${price} ${where}`) ? "drop"
    : /quest|reward/i.test(`${price} ${where}`) ? "quest"
    : /\bshop\b|\bAC\b|gold/i.test(`${where} ${price}`) ? "shop"
    : null;

  const source = (from: string, maps: string[], names: string[], page: string | null) => ({
    kind: kindOf(from),
    from,
    page,
    maps,
    ...flags(names),
  });
  const listed = listItems(places).map((li) => source(line(li), subItems(li).map(line), icons(li), linked([li])));
  const inline = said(places);
  const [shop, ...map] = inline.split(" - ");
  const sources = listed.length ? listed : inline && inline !== "N/A" ? [source(shop, map.length ? [map.join(" - ")] : [], [], linked(places ?? []))] : [];

  const rank = /Rank (\d+) (?:in )?(?:the )?([A-Z][\w' ]*?) (?:Reputation|Faction|Rep\b)/.exec(said([page]));
  const days = /once every (\d+) days|(\d+)[- ]day lock/i.exec(price);
  return {
    name: saved.name,
    url: saved.url,
    read: saved.read,
    ...flags(header),
    // The header's season icon links to the event's own page.
    season: header.includes("seasonal")
      ? (/<a href="https?:\/\/aqwwiki\.wikidot\.com\/([\w-]+)"><img/.exec(saved.html.slice(0, first))?.[1].replace(/-/g, " ") ?? null)
      : null,
    pseudoRare: header.includes("pseudo"),
    needsACItem: header.includes("ac"),
    dailyLockDays: days ? number(days[1] ?? days[2]) : null,
    needs: {
      level: number(/Level (\d+) (?:is )?required|Requires Level (\d+)/i.exec(price)?.slice(1).find(Boolean)),
      reputation: rank ? { name: rank[2], rank: Number(rank[1]) } : null,
      story: storyIn(price),
      items: priceItems.map((li) => {
        const m = /^(.*?)\s*x\s*([\d,]+)$/.exec(line(li));
        return { name: m?.[1] ?? line(li), qty: number(m?.[2]) };
      }),
      gold: number(/([\d,]+) Gold/i.exec(price)?.[1]),
      ac: number(/([\d,]+) AC\b/.exec(price)?.[1]),
    },
    sources,
  };
}

export function parseReputation(saved: Saved) {
  const page = tree(saved.html).kids.find((k): k is Node => typeof k !== "string")!;
  const got = parts(page);
  const names = (label: string) => listItems(got.get(label)).map(line);
  const quests = listItems(got.get("Faction Quests")).flatMap((group) =>
    subItems(group).flatMap((li) => {
      const strong = find(li, (n) => n.tag === "strong")[0];
      const reward = /\+\s*([\d,]+) Rep/i.exec(line(li));
      if (!strong) return []; // not bold: the quest is not repeatable
      return [{
        name: line(strong),
        from: line(group),
        rep: number(reward?.[1]),
        daily: find(li, (n) => n.tag === "em").length > 0,
        ...flags(icons(li)),
      }];
    }),
  );
  const leader = said(got.get("Leader"));
  return {
    name: saved.name,
    url: saved.url,
    read: saved.read,
    leaders: leader ? [leader] : names("Leaders"),
    where: names("Locations"),
    storyNeeded: null,
    memberOnly: null,
    quests,
  };
}

export type Asked = { name: string; count: number; droppedBy: string[]; other: string | null };
export type Asks = { name: string; where: string[]; requirements: string; items: Asked[]; rep: { faction: string; points: number | null }[]; text?: string };

const count = (s: string) => /^(.*?)\s+x\s?([\d,]+)$/.exec(s.replace(/\s*\(Stacks up to [\d,]+\)$/i, ""));

// One "Items Required" line: the item, how many, and the monsters the page says drop it.
function parseAsked(li: Node): Asked {
  const said = count(line(li));
  const droppedBy: string[] = [];
  const other: string[] = [];
  for (const sub of subItems(li)) {
    const how = line(sub);
    if (!/^Dropped by/i.test(how)) {
      other.push(how);
      continue;
    }
    const lines = subItems(sub).length ? subItems(sub) : [sub];
    for (const l of lines) {
      const links = find(l, (n) => n.tag === "a").map(line).filter(Boolean);
      droppedBy.push(...links);
    }
  }
  return {
    name: (said?.[1] ?? line(li)).trim(),
    count: number(said?.[2]) ?? 1,
    droppedBy: [...new Set(droppedBy)],
    other: droppedBy.length ? null : other[0] ?? null,
  };
}

// A quest giver's page: groups of tabs, one quest to a tab, under the place the giver stands.
export function parseGiver(saved: Saved): Asks[] {
  const page = tree(saved.html);
  const out: Asks[] = [];
  let where: string[] = [];
  const quest = (name: string, box: Node) => {
    const got = parts(box);
    out.push({
      name,
      where,
      // What the giver says. The words under a fold come after the quest and may name the next map.
      text: elements(box).filter((k) => k.tag === "p" && !find(k, (n) => n.tag === "strong").length).map(whole).join(" ").replace(/\s+/g, " ").trim(),
      requirements: said(got.get("Requirements") ?? got.get("Requirement")),
      items: listItems(got.get("Items Required") ?? got.get("Item Required")).map(parseAsked),
      rep: listItems(got.get("Rewards")).flatMap((li) => {
        const m = /([\d,]+) Rep\s*:?\s*(.*)$/i.exec(line(li));
        return m ? [{ faction: m[2].trim(), points: number(m[1]) }] : [];
      }),
    });
  };
  const walk = (n: Node) => {
    const kids = elements(n);
    const list = kids.find((k) => k.tag === "ul" && find(k, (a) => (a.attrs.href ?? "").startsWith("javascript")).length > 0);
    const body = list && kids.slice(kids.indexOf(list) + 1).find((k) => k.tag === "div");
    if (list && body) {
      const names = elements(list).filter((k) => k.tag === "li").map(line);
      const boxes = elements(body).filter((k) => k.tag === "div");
      if (names.length === boxes.length) names.forEach((name, i) => quest(name, boxes[i]));
      return;
    }
    const label = kids.find((k) => k.tag === "strong" && /^Quest Locations?(\(s\))?:$|^Quest Location\(s\):$/.test(line(k)));
    if (label) {
      const at = n.kids.indexOf(label);
      const end = n.kids.findIndex((k, i) => i > at && typeof k !== "string" && k.tag === "strong");
      const inline = n.kids.slice(at + 1, end < 0 ? undefined : end).flatMap((k) => (typeof k !== "string" && k.tag === "a" ? [line(k)] : []));
      where = inline;
    } else if (n.tag === "ul" && where.length === 0) {
      where = kids.flatMap((li) => find(li, (a) => a.tag === "a").slice(0, 1).map(line)).filter(Boolean);
    }
    kids.forEach(walk);
  };
  walk(page);
  return out;
}

// The links under a label, in the order the page has them.
const linksUnder = (saved: Saved, ...labels: string[]) => {
  const got = parts(tree(saved.html));
  const nodes = labels.flatMap((l) => got.get(l) ?? []).filter((n): n is Node => typeof n !== "string");
  return [...new Set(nodes.flatMap((n) => (n.tag === "a" ? [n] : find(n, (a) => a.tag === "a"))).map(line).filter(Boolean))];
};

// The places a monster's own page says it stands in.
export const parseMonster = (saved: Saved): string[] => linksUnder(saved, "Location", "Locations");

// The items a monster's page ties to quests: "Coffee Beans (Dropped during the 'Coffee for the Mind' quest)".
export const parseNotes = (saved: Saved): { item: string; quests: string[] }[] =>
  find(tree(saved.html), (n) => n.tag === "li" && !find(n, (k) => k.tag === "li" && k !== n).length).flatMap((li) => {
    const said = /^(.*?)(?: x[\d,]+)?\s*\(Dropped during (.*)\)/i.exec(whole(li).replace(/\s+/g, " ").trim());
    if (!said) return [];
    const quests = find(li, (n) => n.tag === "a").map(line).filter((name) => said[2].includes(name) && name !== said[1]);
    return quests.length ? [{ item: said[1], quests }] : [];
  });

// A place: the names /join takes, as its page gives them ("/join airstorm"), and its monsters.
export const parsePlace = (saved: Saved) => ({ joins: joinNames(saved), monsters: linksUnder(saved, "Monsters", "Monster") });
const joinNames = (saved: Saved): string[] =>
  [...new Set([...tree(saved.html).kids.map(whole).join(" ").matchAll(/\/join\s+([a-z0-9]+)/gi)].map((m) => m[1].toLowerCase()))];
const whole = (n: Node | string): string => (typeof n === "string" ? n : n.kids.map(whole).join(""));
