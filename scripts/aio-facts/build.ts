// Writes bot/data/aio/{classes,reputations}.json from saved wiki pages.
// usage: bun scripts/aio-facts/build.ts <saved dir> <classes list> <factions list> [quests.csv]
import { existsSync } from "node:fs";
import { join } from "node:path";
import { parseClass, parseListing, parseReputation, type Saved } from "./parse";

// The file name a page address is saved under.
export const fileFor = (url: string) => `${url.split("/").pop()!.replace(/[^a-z0-9-]+/gi, "_")}.json`;

export function csvRows(text: string): Record<string, string>[] {
  const rows: string[][] = [[""]];
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    const row = rows[rows.length - 1];
    if (quoted) {
      if (c !== '"') row[row.length - 1] += c;
      else if (text[i + 1] === '"') row[row.length - 1] += text[++i];
      else quoted = false;
    } else if (c === '"') quoted = true;
    else if (c === ",") row.push("");
    else if (c === "\n") rows.push([""]);
    else if (c !== "\r") row[row.length - 1] += c;
  }
  const [head, ...body] = rows;
  return body.filter((r) => r.length === head.length).map((r) => Object.fromEntries(head.map((h, i) => [h, r[i]])));
}

// The member flag our quest data has for a quest name; null when unknown or when same-named quests differ.
export function csvMember(rows: Record<string, string>[]) {
  const by = new Map<string, Set<string>>();
  for (const r of rows) {
    const key = r.name.toLowerCase();
    by.set(key, (by.get(key) ?? new Set()).add(r.member));
  }
  return (name: string) => {
    const flags = by.get(name.toLowerCase());
    return flags?.size === 1 ? { value: flags.has("true"), source: "quests.csv" } : null;
  };
}

export async function build(dir: string, classes: string[], factions: string[], questsCsv = "") {
  const read = async (slug: string): Promise<Saved | null> => {
    const path = join(dir, fileFor(slug));
    return existsSync(path) ? await Bun.file(path).json() : null;
  };
  const saved = async (slugs: string[]) =>
    (await Promise.all(slugs.map(read))).filter((p): p is Saved => p !== null).sort((a, b) => (a.url < b.url ? -1 : 1));

  const classRecords = [];
  for (const page of await saved(classes)) {
    const record = parseClass(page);
    const sources = [];
    for (const source of record.sources) {
      const shop = source.page ? await read(source.page) : null;
      sources.push({ ...source, listing: shop ? parseListing(shop, record) : null });
    }
    classRecords.push({ ...record, sources });
  }
  const member = csvMember(questsCsv ? csvRows(questsCsv) : []);
  const reputations = (await saved(factions)).map((page) => {
    const record = parseReputation(page);
    return { ...record, quests: record.quests.map((q) => ({ ...q, csvMember: member(q.name) })) };
  });
  return { classes: classRecords, reputations };
}

export const LICENCE = "CC BY-SA 3.0, from the AQW Wiki; see CREDITS.md";
export const json = (key: string, records: unknown[]) => `${JSON.stringify({ licence: LICENCE, [key]: records }, null, 1)}\n`;

if (import.meta.main) {
  const [dir, classList, factionList, csv] = process.argv.slice(2);
  const lines = async (f: string) => (await Bun.file(f).text()).split("\n").map((l) => l.trim()).filter(Boolean);
  const out = await build(dir, await lines(classList), await lines(factionList), csv ? await Bun.file(csv).text() : "");
  const to = join(import.meta.dir, "../../bot/data/aio");
  await Bun.write(join(to, "classes.json"), json("classes", out.classes));
  await Bun.write(join(to, "reputations.json"), json("reputations", out.reputations));
  console.log(`classes ${out.classes.length}, reputations ${out.reputations.length}`);
}
