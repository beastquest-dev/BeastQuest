#!/usr/bin/env bun
// Writes the game's words and abbreviations as one Markdown file, beside the database.
// build.ts calls it after every build; the wiki's text stays out of the repo, with the database.
import { Database } from "bun:sqlite";
import { chmodSync, copyFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

// What the wiki takes for granted, in our own words.
const BASICS: [string, string][] = [
  ["/join name", "the chat command that takes you to a map. Every place has one join name."],
  ["Drop", "an item a monster may leave. \"During a quest\" means it only drops while that quest is taken."],
  ["Merge shop", "a shop paid with items, not only gold. The items are used up."],
  ["Rank", "how far a class or a faction has come, 1 to 10. Shops and quests can ask for a rank."],
  ["Reputation (rep)", "the points that raise a faction's rank. Earned by handing in that faction's quests."],
  ["Member (Legend)", "needs a paid membership."],
  ["Rare", "can no longer be got. Pseudo rare: gone for now, may return. Seasonal: only at its time of year."],
  ["Temporary item", "a quest item that is gone when you log out."],
];

const cut = (s: string, n: number) => {
  s = s.replace(/\s+/g, " ").trim();
  if (s.length <= n) return s;
  const end = s.slice(0, n).lastIndexOf(". ");
  return end > 40 ? s.slice(0, end + 1) : `${s.slice(0, s.lastIndexOf(" ", n))}...`;
};
const plain = (s: string) => s.replace(/\s*\u2014\s*/g, ", ").replace(/[|<>]/g, " ").trim();

export type Word = { term: string; short: string | null; meaning: string | null; section: string | null; read_at: string | null };

export function dictionary(words: Word[]): string {
  const order = (a: string, b: string) => a.localeCompare(b, "en", { sensitivity: "base" });
  const read = words.map((w) => w.read_at?.slice(0, 10)).filter(Boolean).sort()[0] ?? "never";
  const out = [
    "# AQW words and abbreviations", "",
    `Made by scripts/aqw-wiki/dictionary.ts, so don't edit it by hand. Wiki pages read ${read}.`, "",
    "Everything below \"The basics\" comes from the AQW Wiki (aqwwiki.wikidot.com, pages glossary and abbreviations-acronyms), shortened, under CC BY-SA 3.0 (https://creativecommons.org/licenses/by-sa/3.0/). Pass it on under the same licence, with this credit.", "",
    "## The basics", "", ...BASICS.map(([w, m]) => `- **${w}**: ${m}`), "", "## Words", "",
  ];
  const told = new Map<string, { meaning: string; shorts: string[] }>();
  for (const w of words) {
    if (!w.meaning) continue;
    const had = told.get(w.term) ?? { meaning: w.meaning, shorts: [] };
    if (w.short) had.shorts.push(w.short);
    told.set(w.term, had);
  }
  for (const term of [...told.keys()].sort(order)) {
    const { meaning, shorts } = told.get(term)!;
    out.push(`- **${plain(term)}**${shorts.length ? ` (${shorts.join(", ")})` : ""}: ${plain(cut(meaning, 200))}`);
  }
  for (const [name, all] of Map.groupBy(words.filter((w) => w.short && !w.meaning), (w) => w.section ?? "Other")) {
    out.push("", `## Abbreviations: ${name}`, "");
    const shorts = Map.groupBy(all, (w) => w.short!);
    for (const s of [...shorts.keys()].sort(order)) out.push(`- **${plain(s)}**: ${[...new Set(shorts.get(s)!.map((w) => plain(w.term)))].join("; or ")}`);
  }
  return `${out.join("\n")}\n`;
}

/** Puts the dictionary, the notes for AIs and a short `aqw` command beside the database. */
export function writeBeside(path: string) {
  const folder = dirname(path), db = new Database(path, { readonly: true });
  const words = db.query("select w.term, w.short, w.meaning, w.section, p.read_at from word w left join page p on p.slug = w.page order by w.id").all() as Word[];
  db.close();
  writeFileSync(join(folder, "DICTIONARY.md"), dictionary(words));
  copyFileSync(join(import.meta.dir, "AGENTS.md"), join(folder, "AGENTS.md"));
  const quote = (s: string) => `'${s.replace(/'/g, `'\\''`)}'`;
  const lines = [
    "#!/bin/sh",
    "# Written by scripts/aqw-wiki/build.ts. Looks things up in the AQW encyclopedia.",
    `if [ -z "$AQW_DB" ]; then AQW_DB=${quote(join(folder, basename(path)))}; export AQW_DB; fi`,
    `exec bun ${quote(join(import.meta.dir, "aqw.ts"))} "$@"`,
  ];
  writeFileSync(join(folder, "aqw"), `${lines.join("\n")}\n`);
  chmodSync(join(folder, "aqw"), 0o755);
}
