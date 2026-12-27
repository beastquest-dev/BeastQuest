// Turns the HTML of a wiki page into plain blocks: labels, text, lists, tables, tabs and folds.
// Nothing here knows about quests or monsters; read.ts does.
import { tree, type Node } from "../aio-facts/parse";

export type Link = { to: string; text: string };
export type Run = { text: string; links: Link[]; icons: string[]; bold?: boolean; italic?: boolean };
export type Item = Run & { kids: Item[] };
export type Block =
  | { t: "label"; name: string }
  | ({ t: "text"; fresh?: true } & Run)
  | { t: "heading"; text: string }
  | { t: "list"; items: Item[] }
  | { t: "table"; head: string[]; rows: Run[][] }
  | { t: "tabs"; tabs: { name: string; blocks: Block[] }[] }
  | { t: "fold"; title: string; blocks: Block[] }
  | { t: "rule" };

// Labels some pages write without a colon.
const BARE = /^(Room Limit|Map Name|Access Points?|Location|Price|Notes?|Rarity|Level|Difficulty|Total HP|Rewards|Requirements|Items Required)$/;
const HOST = /^(?:https?:\/\/(?:www\.)?aqwwiki\.wikidot\.com)?\/([\w:.-]+)\/?(?:#.*)?$/;

const isNode = (n: Node | string): n is Node => typeof n !== "string";
const nodes = (n: Node) => n.kids.filter(isNode);
const has = (n: Node, c: string) => ` ${n.attrs.class ?? ""} `.includes(` ${c} `);
export const tidy = (s: string) => s.replace(/[\s\u200b\ufeff]+/g, " ").trim();
export const slugOf = (href: string | undefined) => HOST.exec(href ?? "")?.[1].toLowerCase() ?? null;
const iconName = (n: Node) => (n.attrs.alt || (n.attrs.src ?? "").split("/").pop() || "").replace(/\.(png|gif|jpe?g)$/i, "");

const empty = (): Run => ({ text: "", links: [], icons: [] });

// Everything said in these nodes on one line. Lists inside are left to the caller.
function run(kids: (Node | string)[]): Run {
  const out = empty();
  const walk = (n: Node | string) => {
    if (!isNode(n)) return void (out.text += n);
    if (n.tag === "ul" || n.tag === "ol" || n.tag === "script" || n.tag === "style") return;
    if (n.tag === "br") return void (out.text += " ");
    if (n.tag === "img") return void out.icons.push(iconName(n));
    if (n.tag === "strong" || n.tag === "b") out.bold = true;
    if (n.tag === "em" || n.tag === "i") out.italic = true;
    if (n.tag === "a") {
      const to = slugOf(n.attrs.href);
      const before = out.text.length;
      n.kids.forEach(walk);
      if (to) out.links.push({ to, text: tidy(out.text.slice(before)) });
      return;
    }
    n.kids.forEach(walk);
  };
  kids.forEach(walk);
  out.text = tidy(out.text);
  return out;
}

const listOf = (ul: Node): Item[] =>
  nodes(ul).flatMap((li): Item[] => {
    // Some pages put a list straight inside a list: it belongs to the line above, handled by the caller.
    if (li.tag === "ul" || li.tag === "ol") return listOf(li);
    const kids: Item[] = [];
    const walk = (n: Node) => nodes(n).forEach((k) => (k.tag === "ul" || k.tag === "ol" ? kids.push(...listOf(k)) : walk(k)));
    walk(li);
    return [{ ...run(li.kids), kids }];
  });

const tableOf = (table: Node): Block | null => {
  const rows: Node[] = [];
  const walk = (n: Node) => nodes(n).forEach((k) => (k.tag === "tr" ? rows.push(k) : walk(k)));
  walk(table);
  if (!rows.length) return null;
  const headed = nodes(rows[0]).some((c) => c.tag === "th");
  return {
    t: "table",
    head: headed ? nodes(rows[0]).map((c) => run(c.kids).text) : [],
    // A list inside a cell is part of what the cell says.
    rows: rows.slice(headed ? 1 : 0).map((r) => nodes(r).map((c) => {
      const own = run(c.kids);
      const lists: Item[] = [];
      const find = (n: Node) => nodes(n).forEach((k) => (k.tag === "ul" || k.tag === "ol" ? lists.push(...listOf(k)) : find(k)));
      find(c);
      const add = (i: Item) => { own.text = tidy(`${own.text} ${i.text}`); own.links.push(...i.links); own.icons.push(...i.icons); i.kids.forEach(add); };
      lists.forEach(add);
      return own;
    })),
  };
};

export function blocks(html: string): Block[] {
  return blocksOf(tree(html).kids);
}

function blocksOf(kids: (Node | string)[]): Block[] {
  const out: Block[] = [];
  let pending: (Node | string)[] = [];
  let fresh = false; // At the start of a paragraph.
  const flush = () => {
    const r = run(pending);
    pending = [];
    if (!r.text && !r.icons.length) return;
    out.push({ t: "text", ...(fresh ? { fresh: true as const } : {}), ...r });
    fresh = false;
  };
  const walk = (n: Node | string, i: number, all: (Node | string)[]) => {
    if (!isNode(n)) return void pending.push(n);
    if (n.tag === "script" || n.tag === "style") return;
    if (n.tag === "br") return flush();
    if (n.tag === "hr") { flush(); out.push({ t: "rule" }); return; }
    if (/^h[1-6]$/.test(n.tag)) { flush(); const text = run(n.kids).text; if (text) out.push({ t: "heading", text }); return; }
    if (n.tag === "ul" || n.tag === "ol") { flush(); const items = listOf(n); if (items.length) out.push({ t: "list", items }); return; }
    if (n.tag === "table") {
      flush();
      const table = has(n, "wiki-content-table") || nodes(n).length ? tableOf(n) : null;
      // A layout table holds real blocks; only the wiki's own tables are data.
      if (has(n, "wiki-content-table")) { if (table) out.push(table); return; }
      n.kids.forEach(walk);
      return;
    }
    if (has(n, "yui-navset")) {
      flush();
      const nav = nodes(n).find((k) => has(k, "yui-nav"));
      const content = nodes(n).find((k) => has(k, "yui-content"));
      const names = nav ? nodes(nav).map((k) => run(k.kids).text) : [];
      out.push({ t: "tabs", tabs: (content ? nodes(content) : []).map((k, j) => ({ name: names[j] ?? "", blocks: blocksOf(k.kids) })) });
      return;
    }
    if (has(n, "collapsible-block")) {
      flush();
      const find = (m: Node, c: string): Node | null => {
        for (const k of nodes(m)) { const hit = has(k, c) ? k : find(k, c); if (hit) return hit; }
        return null;
      };
      const title = find(n, "collapsible-block-folded");
      const inside = find(n, "collapsible-block-content");
      if (inside) out.push({ t: "fold", title: title ? run(title.kids).text.replace(/^[+\-–\s]+/, "") : "", blocks: blocksOf(inside.kids) });
      return;
    }
    if (n.tag === "strong" || n.tag === "b") {
      const said = run([n]);
      const next = all[i + 1];
      const after = typeof next === "string" ? next : "";
      // Two labels in one bold stretch happen when a line break sits inside it: the last line is the label.
      const colon = /:$/.test(said.text) || /^\s*:/.test(after);
      if (said.text && !said.links.length && said.text.length < 60 && (colon || BARE.test(said.text))) {
        flush();
        out.push({ t: "label", name: said.text.replace(/\s*:$/, "") });
        fresh = false;
        if (/^\s*:/.test(after)) all[i + 1] = after.replace(/^\s*:/, "");
        // The label's own icons still count.
        if (said.icons.length) pending.push(...nodes(n).filter((k) => k.tag === "img"));
        return;
      }
      return void pending.push(n);
    }
    if (n.tag === "p" || n.tag === "div" || n.tag === "blockquote" || n.tag === "center" || n.tag === "tbody" || n.tag === "tr" || n.tag === "td") {
      flush();
      if (n.tag === "p") fresh = true;
      n.kids.forEach(walk);
      flush();
      return;
    }
    // A span or link that holds a block, such as a coloured list, is opened up; plain ones stay in the line.
    const blocky = (m: Node): boolean => nodes(m).some((k) => /^(ul|ol|div|table|p|br|strong)$/.test(k.tag) || blocky(k));
    if (n.tag !== "a" && blocky(n)) return n.kids.forEach(walk);
    pending.push(n);
  };
  kids.forEach(walk);
  flush();
  return out;
}

// A stretch of blocks filed under its labels. Tabs become sections of their own that know the one around them.
export type Field = { text: string; runs: Run[]; items: Item[] };
export type Section = {
  path: string[];
  up: Section | null;
  intro: Run[];
  headings: string[];
  fields: Map<string, Field>;
  tables: { head: string[]; rows: Run[][] }[];
  folds: { title: string; blocks: Block[] }[];
};

const section = (path: string[], up: Section | null): Section =>
  ({ path, up, intro: [], headings: [], fields: new Map(), tables: [], folds: [] });

// Where each new record starts. A mark or note between the last tabs (or dividing line) and the label that opens
// the next record is about the next one: a "rare" icon there says nothing of the quests above it.
function starts(bs: Block[], lead: RegExp): Set<number> {
  const at = new Set<number>();
  let edge = -1, open: string[] = [];
  bs.forEach((b, i) => {
    if (b.t === "tabs" || b.t === "rule") edge = i + 1;
    if (b.t !== "label" || !lead.test(b.name)) return;
    if (open.some((k) => same(k, b.name))) { at.add(edge < 0 ? i : edge); open = []; }
    open.push(b.name);
    edge = -1;
  });
  return at;
}

// `lead` names the labels that open a new record when they come round again, such as a second Quest Location.
export function sections(bs: Block[], lead: RegExp, path: string[] = [], up: Section | null = null): Section[] {
  let now = section(path, up);
  const out = [now];
  let into: Field | null = null;
  const from = starts(bs, lead);
  for (const [i, b] of bs.entries()) {
    if (from.has(i)) { out.push((now = section(path, up))); into = null; }
    if (b.t === "label") {
      // A label used twice in one record keeps both parts.
      into = now.fields.get(b.name) ?? { text: "", runs: [], items: [] };
      now.fields.set(b.name, into);
    } else if (b.t === "text") {
      const { t: _, fresh: anew, ...said } = b;
      // A new paragraph after what a label said, or anything after its list, is no longer about that label.
      if (into && (into.items.length || (anew && into.text))) into = null;
      if (!into) now.intro.push(said);
      else { into.runs.push(said); into.text = tidy(`${into.text} ${said.text}`); }
    } else if (b.t === "list") {
      if (into) into.items.push(...b.items);
      else now.intro.push(...b.items.map(({ kids: _, ...r }) => r));
    } else if (b.t === "rule") into = null;
    else if (b.t === "heading") { now.headings.push(b.text); into = null; }
    else if (b.t === "table") { now.tables.push(b); into = null; }
    else if (b.t === "fold") { now.folds.push({ title: b.title, blocks: b.blocks }); into = null; }
    else { for (const tab of b.tabs) out.push(...sections(tab.blocks, lead, [...path, tab.name], now)); into = null; }
  }
  return out;
}
const same = (a: string, b: string) => a.replace(/s$/i, "").toLowerCase() === b.replace(/s$/i, "").toLowerCase();

// The first field whose label matches, looked for here and then in the sections around this one.
export function get(s: Section | null, label: RegExp, outward = false): Field | null {
  for (let at = s; at; at = outward ? at.up : null) {
    for (const [k, f] of at.fields) if (label.test(k)) return f;
  }
  return null;
}
export const allLinks = (is: Item[]): Link[] => is.flatMap((i) => [...i.links, ...allLinks(i.kids)]);

// A plain-text view of blocks, for guide pages and search.
export function plain(bs: Block[], depth = 0): string {
  const pad = "  ".repeat(depth);
  const items = (is: Item[], d: number): string[] => is.flatMap((i) => [`${"  ".repeat(d)}- ${i.text}`, ...items(i.kids, d + 1)]);
  return bs.map((b) => {
    switch (b.t) {
      case "label": return `${pad}${b.name}:`;
      case "text": return b.text && pad + b.text;
      case "heading": return `${pad}## ${b.text}`;
      case "list": return items(b.items, depth).join("\n");
      case "table": return [b.head, ...b.rows.map((r) => r.map((c) => c.text))].filter((r) => r.length).map((r) => pad + r.join(" | ")).join("\n");
      case "tabs": return b.tabs.map((t) => `${pad}[${t.name}]\n${plain(t.blocks, depth)}`).join("\n");
      case "fold": return `${pad}${b.title}\n${plain(b.blocks, depth)}`;
      case "rule": return "";
    }
  }).filter(Boolean).join("\n");
}
