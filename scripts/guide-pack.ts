#!/usr/bin/env bun
/**
 * bun scripts/guide-pack.ts NOTES DIR/pack.json PRIVATE_TERM [PRIVATE_TERM ...]
 * Use a dedicated guide-pack directory. Never put the arguments in a build script.
 */
import { lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { replacePrivateFile } from "./private-file.ts";
import { type Entry, type Kind, type Pack, KINDS, LIMIT, MARKER, validEntry, validate } from "./guide-format.ts";

function clean(s: string): string {
  return s.replace(/[*\x60]/g, "").replace(/\s+/g, " ").trim();
}

function dateIn(s: string): string | undefined {
  return s.match(/\b\d{4}-\d\d-\d\d\b/g)?.sort().at(-1);
}

function aliases(s: string): string[] {
  const names = clean(s).replace(/^\d{4}: /, "").replace(/ \([^()]*\)$/, "").split(" / ");
  return [...new Map(names.map(name => [name.toLowerCase(), name])).values()];
}

// Only split at top-level boundaries, never inside a qualifier, a number or a quoted name.
function fragments(s: string, factions = false): string[] {
  const result: string[] = [];
  let start = 0, depth = 0, quoted = false;
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === "\x60") quoted = !quoted;
    if (quoted) continue;
    if (c === "(") depth++;
    if (c === ")") depth--;
    if (depth !== 0 || s[i + 1] !== " ") continue;
    if (factions) {
      if (c !== ",") continue;
    } else {
      if (!/[.;,]/.test(c!) || i - start < 95 || s.length - start <= 195) continue;
      if (c === "." && /(?:e\.g|i\.e)\.$/i.test(s.slice(start, i + 1))) continue;
    }
    result.push(s.slice(start, factions ? i : i + 1));
    start = i + 2;
  }
  result.push(s.slice(start));
  return result;
}

// The heading and date travel with each piece. Preserve order within a source row.
function tips(text: string, date: string): string[] {
  const prose = text.replace(/\s*\([^()]*?\.txt\b[^()]*\)/g, citation => {
    const dates = citation.match(/\b\d{4}-\d\d-\d\d\b/g) ?? [];
    return dates.some(d => d !== date) ? " (" + dates.join(", ") + ")" : "";
  }).replace(/\s+/g, " ").trim();
  const parts = fragments(prose).flatMap(fragment => {
    // A single qualifier can itself be a long list. Keep it as numbered
    // continuations of the same tip, cutting only between words.
    const chunks: string[] = [];
    while (fragment.length > 225) {
      const end = fragment.lastIndexOf(" ", 215);
      if (end < 1) break;
      chunks.push(fragment.slice(0, end));
      fragment = fragment.slice(end + 1);
    }
    return [...chunks, fragment];
  });
  return parts.map((part, i) => parts.length === 1 ? part : "(" + (i + 1) + "/" + parts.length + ") " + part);
}

function boost(row: any): string | undefined {
  if (!row || typeof row.name !== "string" || typeof row.type !== "string" ||
      typeof row.availability !== "string" || !Array.isArray(row.item_ids)) return;
  const parts: string[] = [];
  for (const field of ["stat", "damage"]) {
    const values = row[field];
    if (!values || typeof values !== "object" || Array.isArray(values)) return;
    for (const [key, value] of Object.entries(values)) {
      if (!Number.isFinite(value)) return;
      parts.push(key + (field === "damage" ? " damage " : " ") + value + "%");
    }
  }
  return row.name + " (" + row.type + "), listed boosts: " + (parts.join(", ") || "none listed") + ". Availability: " + row.availability;
}

export function convert(notes: string, terms: string[]) {
  const pack: Pack = { version: 1, marker: MARKER, private_terms: terms.map(s => s.trim()), entries: [] };
  validate(pack);
  const counts = Object.fromEntries(KINDS.map(k => [k, 0]));
  const skipped = { invalid: 0, unsupportedLines: 0, missingFiles: 0 };
  const sources = ["boosts.json", "damage-amplifiers.md", "game-and-tips.md", "classes-combat.md", "cosmetics.md"];
  const files = readdirSync(notes).sort();
  for (const suffix of sources) {
    const matches = files.filter(f => /^\d{8}_aqw-/.test(f) && f.slice(13) === suffix);
    if (!matches.length) skipped.missingFiles++;
    for (const source_file of matches) {
      const path = join(notes, source_file);
      if (!lstatSync(path).isFile()) throw new Error("Expected regular note file");
      const raw = readFileSync(path, "utf8");
      const snapshot = source_file.slice(0, 8).replace(/(....)(..)(..)/, "$1-$2-$3");
      function add(kind: Kind, name: string, topic: string, advice: string, date = snapshot, ids?: number[]) {
        for (const part of ids ? [advice] : tips(advice, date)) {
          const e: Entry = { kind, name, topic, advice: part, source_file, source_date: date, claim: "opinion", ids };
          if (!validEntry(e)) { skipped.invalid++; return; }
          pack.entries.push(e);
          counts[kind]++;
        }
      }

      if (suffix === "boosts.json") {
        const rows = JSON.parse(raw);
        if (!Array.isArray(rows)) throw new Error("Expected boost rows");
        for (const row of rows) {
          const line = boost(row);
          if (line) add("item", row.name, "Boosts", line, snapshot, row.item_ids);
          else skipped.invalid++;
        }
        continue;
      }

      // Accept only recognizable sections. Keep citations in the prose when several
      // posts are summarized together. The newest cited date sorts the entry.
      let section = "", topic = "", subject = "", contextDate: string | undefined;
      let columns: string[] = [];
      const rulesDate = raw.match(/stacking rules[^\n]*?\b(\d{8})\b/i)?.[1]?.replace(/(....)(..)(..)/, "$1-$2-$3");
      for (const line of raw.split(/\r?\n/)) {
        const heading = line.match(/^(#{2,4}) (.+)/);
        if (heading) {
          const title = clean(heading[2]!);
          if (heading[1] === "##") { section = title; topic = title; }
          if (heading[1] === "###") topic = title;
          subject = heading[1] === "####" ? title : "";
          contextDate = undefined;
          columns = [];
          continue;
        }
        if (!line.trim() || line.startsWith("#") || line === "---") continue;
        if (line.startsWith("(")) contextDate = dateIn(line);
        const date = dateIn(line) ?? contextDate;
        const bullet = line.match(/^\s*- (.+)/)?.[1];
        const advice = clean(bullet ?? line);
        const cells = line.startsWith("|") ? line.split("|").slice(1, -1).map(clean) : [];
        const before = pack.entries.length + skipped.invalid;
        const numbered = line.match(/^\s*\d+\. (.+)/)?.[1];
        const label = advice.match(/^(.{1,150}?): (.+)$/);
        if (suffix === "damage-amplifiers.md" && section === "Stacking rules" && bullet) {
          add("general", section, section, advice, rulesDate);
        } else if (suffix === "cosmetics.md" && section.startsWith("1.") && cells.length === 5 && /^\d+/.test(cells[2]!)) {
          for (const name of aliases(cells[0]!)) add("item", name, "Cosmetics: " + topic, cells[3]!, date);
        } else if (suffix === "cosmetics.md") {
          if (section.startsWith("2.")) {
            if (numbered) {
              subject = clean(numbered.match(/^\*\*(.+?)\*\*/)?.[1] ?? "");
              contextDate = dateIn(line);
              if (subject) continue;
            } else if (bullet && subject && label) {
              add("general", subject, "Cosmetics: Sets", advice, date);
            }
          } else if (section.startsWith("3.")) {
            if (bullet && /^(Round \d|Semi-Finals|Finals|Winning looks?|Finalist looks?|Champion|2nd Place)/i.test(advice) && !advice.endsWith(":")) {
              add("general", topic, "Cosmetics: Contests", advice, date);
            } else if (numbered && numbered.startsWith("**") && !/omitted/i.test(numbered)) {
              add("general", "Contest themes", "Cosmetics: Contests", clean(numbered), date);
            }
          } else if (/^[45]\./.test(section) && bullet) {
            if (advice.endsWith(":")) { subject = advice.slice(0, -1); continue; }
            const nested = /^\s/.test(line);
            if (!nested) subject = "";
            const group = section.startsWith("4.") ? "Styling" : topic;
            if (nested && subject) add("general", subject, "Cosmetics: " + group, advice, date);
            else if (label) add("general", label[1]!, "Cosmetics: " + group, label[2]!, date);
          }
        } else if (suffix === "classes-combat.md") {
          if (section.startsWith("1.") && subject && bullet && !advice.endsWith(":")) {
            for (const name of aliases(subject)) add("class", name, topic, advice, date);
          } else if (/^[27]\./.test(section)) {
            const buffs = section.startsWith("7.");
            const group = buffs ? "Party buffs" : "Enhancements";
            if (cells.length) {
              if (cells[0] === (buffs ? "Class" : "Enhancement")) { columns = cells; continue; }
              const first = buffs ? 2 : 1;
              if (columns.length === cells.length && cells.length === (buffs ? 8 : 7) &&
                  (buffs ? /^\d+$/.test(cells[1]!) : cells.slice(1).every(v => !v || /^-?\d+(\.\d+)?$/.test(v)))) {
                const fields = cells.flatMap((v, i) => i >= first && v && v !== "-" ? [columns[i] + ": " + v] : []);
                if (buffs) {
                  for (const name of aliases(cells[0]!)) for (const field of fields) add("class", name, group, field, date);
                } else if (fields.length) add("general", cells[0]!, "Classes: " + group, fields.join(", "), date);
              }
            } else if (bullet && label && !advice.endsWith(":") && !/might be wrong/i.test(advice)) {
              add("general", label[1]!, "Classes: " + group, label[2]!, date);
            } else if (!buffs && /^(Base enhancements|Gear Type|If rounded|Forge and Awe)/.test(advice)) {
              add("general", group, "Classes: " + group, advice, date);
            }
          } else if (section.startsWith("6.") && line.startsWith("- **")) {
            const boss = line.match(/^- \*\*(.+?)\*\* \(\x60\d{4}-\d\d-\d\d\x60\):/);
            if (boss) for (const name of aliases(boss[1]!)) add("monster", name, topic, advice, date);
            const map = line.match(/^\- \*\*.+?\*\* \(\x60\/([\w-]+)\x60/);
            if (map) add("map", map[1]!, topic, advice, date);
          } else if (bullet && /^(3|5)\./.test(section)) {
            add("general", topic, section, advice, date);
          }
        } else if (suffix === "game-and-tips.md") {
          if (topic.startsWith("Factions and Reputations") && bullet) {
            if (advice.startsWith("Note:")) {
              add("general", "Ranking up", "Reputations: Overview", advice, date);
            } else {
              const parts = fragments(bullet.replace(/\s*\(\x60[^()]*\.txt[^()]*\)\.?$/, ""), true);
              const parsed = parts.map(p => p.trim().match(/^(\x60[^\x60]+\x60(?: \/ \x60[^\x60]+\x60)*) \(([^()]+)\)\.?$/));
              if (parsed.every(Boolean)) {
                for (const row of parsed) {
                  const names = [...row![1]!.matchAll(/\x60([^\x60]+)\x60/g)].map(m => clean(m[1]!));
                  const detail = clean(row![2]!);
                  for (const name of names) add("reputation", name, "Requirements and rewards",
                    names.length > 1 ? clean(row![1]!) + ": " + detail : detail, date);
                }
              }
            }
          } else if (topic === "Currencies" && bullet?.startsWith("**")) {
            const currency = bullet.match(/^\*\*(.+?):?\*\*/)?.[1];
            if (currency) {
              const name = clean(currency);
              add("general", name, topic, label?.[1] === name ? label[2]! : advice, date);
            }
          } else if (section.startsWith("2. Big Goals") && topic !== section && (bullet || numbered) && !advice.endsWith(":")) {
            add("general", topic, "Farming: Goals", advice, date);
          } else if (section.startsWith("3.") && cells.length === 4 && /^Reputation\b/i.test(cells[0]!)) {
            add("general", cells[0]!, "Reputations: Ranking up", cells[1] + ": " + cells[2], date);
          } else if (section.startsWith("3.") && cells.length === 4) {
            for (const match of cells[1]!.matchAll(/\/([\w-]+)/g)) add("map", match[1]!, cells[0]!, cells[2]!, date);
          } else if (topic.includes("by Month") && section.startsWith("4.") && bullet && date) {
            const month = advice.split(/[ (:]/)[0]!;
            for (const match of line.matchAll(/\x60\/([\w-]+)\x60/g)) add("map", match[1]!, month + " AC", advice, date);
          } else if (topic === "Notable Quest Rewards" && bullet) {
            for (const match of line.matchAll(/\x60([^\x60]+)\x60 \(\x60([^\x60/]+)\x60, \x60\/([\w-]+)\x60\)/g)) {
              add("quest", match[2]!, topic, advice, date);
              add("item", match[1]!, topic, advice, date);
            }
          } else if (bullet && (topic === "Daily and Weekly Routines" || /^(6|7)\./.test(section)) && !advice.endsWith(":")) {
            add("general", topic, section, advice, date);
          }
        }
        if (before === pack.entries.length + skipped.invalid) skipped.unsupportedLines++;
      }
    }
  }
  if (!pack.entries.length) throw new Error("No usable entries");
  const bytes = JSON.stringify(pack) + "\n";
  if (Buffer.byteLength(bytes) > LIMIT) throw new Error("Pack exceeds size cap");
  return { bytes, counts, skipped };
}

function stat(path: string) {
  return lstatSync(path, { throwIfNoEntry: false });
}

// Check before mkdir or chmod. A worktree can have a .git file, and a symlink
// several ancestors up can point into a checkout. Bare repositories count too.
function outsideGit(dir: string) {
  for (let p = dir; ; p = dirname(p)) {
    if (stat(join(p, ".git")) || (stat(join(p, "HEAD")) && stat(join(p, "objects")) && stat(join(p, "refs")))) {
      throw new Error("Refusing guide output in Git");
    }
    if (p === dirname(p)) break;
  }
}

export function writePack(output: string, bytes: string) {
  const path = resolve(output);
  const dir = dirname(path);
  let ancestor = dir;
  while (!stat(ancestor)) ancestor = dirname(ancestor);
  outsideGit(dir);
  outsideGit(realpathSync(ancestor));
  if (stat(dir)?.isSymbolicLink() || stat(path)?.isSymbolicLink()) throw new Error("Refusing symlink");
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  outsideGit(realpathSync(dir));
  replacePrivateFile(path, bytes);
}

if (import.meta.main) {
  const [notes, output, ...terms] = Bun.argv.slice(2);
  if (!notes || !output || !terms.length) {
    console.error("usage: bun scripts/guide-pack.ts NOTES DIR/pack.json PRIVATE_TERM [...]");
    process.exit(2);
  }
  try {
    const { bytes, counts, skipped } = convert(notes, terms);
    writePack(output, bytes);
    console.log(JSON.stringify({ counts, skipped }));
  } catch {
    console.error("Guide conversion failed. Check notes, terms and a dedicated destination outside Git.");
    process.exit(1);
  }
}
