// Lists where the wiki facts and our Data CSVs disagree. Picks no winner.
// quests.csv faction_rep is what a quest asks for before it can be taken, not its reward, so it is not compared.
// usage: bun scripts/aio-facts/compare.ts <Data dir>
import { join } from "node:path";
import { csvRows } from "./build";

type Row = Record<string, string>;

// The one value every row of a name holds; undefined when none or mixed.
function only(rows: Row[], field: string): string | undefined {
  const values = new Set(rows.map((r) => r[field]));
  return values.size === 1 ? [...values][0] : undefined;
}

function byName(rows: Row[]) {
  const out = new Map<string, Row[]>();
  for (const r of rows) out.set(r.name.toLowerCase(), [...(out.get(r.name.toLowerCase()) ?? []), r]);
  return out;
}

export function compare(classes: any[], reputations: any[], data: { items: Row[]; quests: Row[]; shops: Row[] }) {
  const items = byName(data.items.filter((r) => r.type === "Class"));
  const quests = byName(data.quests);
  const seen = new Set(data.shops.flatMap((r) => r.items_seen.split(";").map((s) => s.trim().toLowerCase())));
  const out: string[] = [];
  const differ = (what: string, wiki: unknown, file: string, ours: unknown) =>
    out.push(`${what}: wiki ${wiki}, ${file} ${ours}`);

  for (const c of classes) {
    const name = c.name.replace(/\s*\([^)]*\)\s*$/, "");
    const rows = items.get(c.name.toLowerCase()) ?? items.get(name.toLowerCase());
    if (!rows) {
      out.push(`class ${c.name}: not in items.csv`);
      continue;
    }
    const member = only(rows, "member");
    if (member !== undefined && (member === "1") !== c.memberOnly) differ(`class ${c.name} member-only`, c.memberOnly, "items.csv", member === "1");
    if (c.sources.some((s: any) => s.kind === "shop" || s.kind === "merge") && !seen.has(name.toLowerCase()) && !seen.has(c.name.toLowerCase()))
      out.push(`class ${c.name}: sold in a shop on the wiki, in no shops.csv row`);
  }
  for (const r of reputations)
    for (const q of r.quests) {
      const rows = quests.get(q.name.toLowerCase());
      if (!rows) {
        out.push(`quest ${q.name} (${r.name}): not in quests.csv`);
        continue;
      }
      const member = only(rows, "member");
      if (member !== undefined && (member === "true") !== q.memberOnly) differ(`quest ${q.name} member-only`, q.memberOnly, "quests.csv", member);
    }
  return out;
}

if (import.meta.main) {
  const dir = process.argv[2];
  const aio = join(import.meta.dir, "../../bot/data/aio");
  const csv = async (f: string) => csvRows(await Bun.file(join(dir, f)).text());
  const found = compare(
    (await Bun.file(join(aio, "classes.json")).json()).classes,
    (await Bun.file(join(aio, "reputations.json")).json()).reputations,
    { items: await csv("items.csv"), quests: await csv("quests.csv"), shops: await csv("shops.csv") },
  );
  console.log(found.join("\n"));
}
