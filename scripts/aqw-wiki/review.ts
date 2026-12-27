// Recheck the snapshot's unclassified pages, including the raw HP fields of the version regression.
import { Database } from "bun:sqlite";
import { savedPages } from "./raw";
import { kindOf, readThing } from "./read";

const file = process.env.AQW_DB!;
const db = new Database(file, { readonly: true });
const slugs = db.query("select slug from page where note='a kind of page we have no reader for'").values().flat() as string[];
db.close();
const lion = "chaos-lord-lionfang-monster";
const pages = await savedPages(file, new Set([...slugs, lion]));
const counts = new Map<string, number>();
for (const slug of slugs) {
  const page = pages.get(slug);
  if (!page) throw Error("Missing raw page " + slug);
  const kind = kindOf(page) ?? (page.g.includes("_test") ? "test" : "other");
  counts.set(kind, (counts.get(kind) ?? 0) + 1);
  if (kind === "item") console.log(slug, JSON.stringify(readThing(page).map(i => i.costs)));
  if (process.argv.includes("--all")) console.log(kind, slug, page.b.join(" / "), page.g.join(" "), page.h.length);
}
console.log(slugs.length, "reviewed", JSON.stringify(Object.fromEntries(counts)));
const text = pages.get(lion)!.h.replace(/<[^>]*>/g, " ").replace(/\s+/g, " ");
console.log(lion, text.match(/Level: [\d]+|Total HP: [\d,]+/g)?.join(", "));
