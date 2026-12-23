#!/usr/bin/env bun
/**
 * Personal-details check for anything that leaves this Mac as source (scripts/export-source.ts
 * and scripts/source-archive.ts refuse to write anything this check fails). The words looked for (the owner's name, account, home
 * path, host and private network names, the test character's and guild's names, the private
 * mirror account and the like) live in
 * a list OUTSIDE the repo, and only as salted SHA-256 hashes, so neither the repo nor the list
 * shows them in plain text.
 *
 *   bun scripts/personal-details.ts init                create the list (mode 600, new salt)
 *   bun scripts/personal-details.ts add <category>      add words read from stdin, one per line
 *                                                       (typed without echo at a terminal)
 *   bun scripts/personal-details.ts allow <path>        a word read from stdin may appear in that
 *                                                       one file (a reviewed coincidence)
 *   bun scripts/personal-details.ts check <path>...     scan files or folders; exit 1 on a hit
 *   bun scripts/personal-details.ts summary             categories and counts, nothing else
 *   bun scripts/personal-details.ts reminders           one plain line per kind of entry the list
 *                                                       still lacks (see EXPECTED_CATEGORIES);
 *                                                       always exits 0, so a build never fails on it
 *
 * The list is $BQ_PERSONAL_LIST, or ~/.local/share/beastquest-release/personal-details.txt.
 * Matching is by words: text is split into runs of letters and digits, lowercased, and every
 * run of up to as many words as the longest entry is hashed and looked up. "Zorbl-EX",
 * "zorbl ex" and "ZORBL_EX" all match an entry "zorbl-ex", and so does "zorblex" (each entry
 * is also stored with its words run together). An entry is also found inside longer
 * runs of letters and digits: "myquorvexbox" matches "quorvex", and "xpat quorvexbox" matches
 * "pat quorvex". Only an entry of 3 letters or fewer needs a visible edge there, a change of case
 * or between letters and digits ("myPim2" matches "pim", "pimple" does not): anywhere else it
 * would match ordinary words by chance. UTF-16 text, and
 * files packed in a zip, gzip, tar or Flash file, are read too; a packed file that can't be
 * opened counts as a hit. Brotli's dictionary of common words is left out where its bytes match a
 * pinned sha256 (identity.ts KNOWN_DATA_BLOCKS). An empty list checks nothing, so `check` refuses it.
 *
 * The hashes keep a leaked copy of the list from showing the words; they do not stop someone
 * who guesses a word from checking the guess. That is why the list also stays off the repo.
 */

import { createHash, hash as hashOnce, randomBytes } from "node:crypto";
import { closeSync, existsSync, lstatSync, mkdirSync, openSync, readdirSync, readlinkSync, statSync, writeSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { type Content, PackedFileError, contentsOf, maskKnownData, unicodeText, wideText } from "./identity.ts";
import { ExpansionBudget } from "./packed.ts";
import { readLimited } from "./safe-file.ts";
import { ZipReadError } from "./zip-read.ts";

export const LIST_ENV = "BQ_PERSONAL_LIST";
export const CATEGORIES: readonly string[] = ["name", "account", "home", "host", "tailnet", "character", "guild", "mirror", "email", "other"];
/** Kinds of entry every owner's list should hold; the release step reminds while one is missing. */
export const EXPECTED_CATEGORIES: readonly { readonly category: string; readonly what: string }[] = [
  { category: "character", what: "the test character's name" },
  { category: "guild", what: "the guild's name" },
  { category: "account", what: "the game account's name" },
  { category: "tailnet", what: "the private network's name" },
];
const HEADER = "# BeastQuest personal-details list: salted SHA-256 only, never the words. Keep it out of every repo.";

export function defaultListPath(): string {
  const env = process.env[LIST_ENV];
  if (env !== undefined && env.length > 0) return resolve(env);
  return join(homedir(), ".local", "share", "beastquest-release", "personal-details.txt");
}

interface Term {
  readonly unicode?: boolean;
  readonly hash: string;
  readonly words: number;
  readonly length: number;
  readonly category: string;
}

export interface PersonalList {
  readonly path: string;
  readonly salt: string;
  readonly terms: readonly Term[];
  /** Reviewed coincidences: `${hash} ${relative path}`. */
  readonly allowed: ReadonlySet<string>;
}

export interface PersonalHit {
  readonly file: string;
  readonly line: number;
  readonly category: string;
}

/** Lowercased runs of ASCII letters and digits. */
export function wordsOf(text: string): string[] {
  return text.toLowerCase().match(/[a-z0-9]+/g) ?? [];
}

function hashKey(salt: string, key: string): string {
  return createHash("sha256").update(salt).update("\0").update(key).digest("hex");
}

/** Inside a longer word, an entry with fewer letters than this is only found at a visible edge. */
const MIN_EMBEDDED = 4;

/** Whether a reader sees an edge in `word` before index `at`: its ends, a change of case, or between letters and digits. */
function isEdge(word: string, at: number): boolean {
  if (at <= 0 || at >= word.length) return true;
  const kind = (c: string): string => (/[0-9]/.test(c) ? "digit" : /[A-Z]/.test(c) ? "upper" : "lower");
  const [before, after] = [kind(word[at - 1]!), kind(word[at]!)];
  return before !== after || (after === "upper" && at + 1 < word.length && kind(word[at + 1]!) === "lower");
}

/** Throws when the list holds no entry: such a list finds nothing, which must not read as "clean". */
export function requireEntries(list: PersonalList): void {
  if (list.terms.length === 0) {
    throw new Error(`the personal-details list at ${list.path} is empty, so it can't check anything; add to it with: bun scripts/personal-details.ts add <category>`);
  }
}

/** The keys stored for one entry: its words joined by spaces, and run together. */
export function keysFor(entry: string): string[] {
  const keys = new Set<string>();
  const add = (words: string[]) => {
    if (!words.length) return;
    keys.add(words.join(" "));
    keys.add(words.join(""));
  };
  add(wordsOf(entry));
  const normalized = entry.normalize("NFC").toLowerCase();
  if (/[^\x00-\x7f]/.test(normalized)) add(normalized.match(/[\p{L}\p{N}\p{M}]+/gu) ?? []);
  return [...keys];
}

function assertOutsideRepo(path: string, repo: string): void {
  const rel = relative(resolve(repo), resolve(path));
  if (!rel.startsWith("..") && !isAbsolute(rel)) {
    throw new Error(`the personal-details list must live outside the repo, not at ${path}`);
  }
}

/** Creates an empty list (mode 600, fresh salt). Refuses to overwrite one or to write in `repo`. */
export function createList(path: string, repo: string): void {
  assertOutsideRepo(path, repo);
  if (existsSync(path)) throw new Error(`${path} already exists`);
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  const fd = openSync(path, "wx", 0o600);
  try {
    writeSync(fd, `${HEADER}\nsalt ${randomBytes(32).toString("hex")}\n`);
  } finally {
    closeSync(fd);
  }
}

/** Reads the list; refuses one other accounts can read or one inside `repo`. */
export function loadList(path: string, repo: string): PersonalList {
  assertOutsideRepo(path, repo);
  const mode = statSync(path).mode & 0o777;
  if ((mode & 0o077) !== 0) {
    throw new Error(`${path} is readable by others (mode ${mode.toString(8)}); run chmod 600 on it`);
  }
  let salt = "";
  const terms: Term[] = [];
  const allowed = new Set<string>();
  for (const [i, raw] of readLimited(path).toString("utf8").split("\n").entries()) {
    const line = raw.trim();
    if (line === "" || line.startsWith("#")) continue;
    const parts = line.split(" ");
    if (parts[0] === "salt" && parts.length === 2 && /^[0-9a-f]{64}$/.test(parts[1]!)) {
      salt = parts[1]!;
    } else if ((parts[0] === "term" || parts[0] === "unicode") && parts.length === 5 && /^[0-9a-f]{64}$/.test(parts[1]!)) {
      terms.push({ unicode: parts[0] === "unicode", hash: parts[1]!, words: Number(parts[2]), length: Number(parts[3]), category: parts[4]! });
    } else if (parts[0] === "allow" && parts.length >= 3 && /^[0-9a-f]{64}$/.test(parts[1]!)) {
      allowed.add(`${parts[1]} ${parts.slice(2).join(" ")}`);
    } else {
      throw new Error(`${path}:${i + 1}: not a salt, term or allow line`);
    }
  }
  if (salt === "") throw new Error(`${path} has no salt line`);
  return { path, salt, terms, allowed };
}

function appendLines(path: string, lines: readonly string[]): void {
  const fd = openSync(path, "a", 0o600);
  try {
    writeSync(fd, lines.map((l) => `${l}\n`).join(""));
  } finally {
    closeSync(fd);
  }
}

/** Adds entries under `category`; returns how many keys were new. */
export function addTerms(list: PersonalList, category: string, entries: readonly string[]): number {
  if (!CATEGORIES.includes(category)) throw new Error(`category must be one of ${CATEGORIES.join(", ")}`);
  const have = new Set(list.terms.map((t) => t.hash));
  const lines: string[] = [];
  for (const entry of entries) {
    for (const key of keysFor(entry)) {
      const hash = hashKey(list.salt, key);
      if (have.has(hash)) continue;
      have.add(hash);
      const kind = /[^\x00-\x7f]/.test(key) ? "unicode" : "term";
      lines.push(`${kind} ${hash} ${key.split(" ").length} ${key.length} ${category}`);
    }
  }
  if (lines.length > 0) appendLines(list.path, lines);
  return lines.length;
}

/** Lets `entry` appear in the one file at `relPath` (relative to the folder being checked). */
export function allowTerm(list: PersonalList, entry: string, relPath: string): void {
  const keys = keysFor(entry);
  if (keys.length === 0) throw new Error("empty entry");
  appendLines(list.path, keys.map((k) => `allow ${hashKey(list.salt, k)} ${relPath}`));
}

/** What a scan has already worked out about single words, so each different word is hashed once. */
type WordMemo = Map<string, readonly Term[]>;

/** Every hit in `text`, labelled with `file` (the path used for allow lines). */
export function scanText(list: PersonalList, file: string, text: string, memo: WordMemo = new Map()): PersonalHit[] {
  requireEntries(list);
  const hits = scanWords(list, file, text, memo, false);
  if (list.terms.some(t => t.unicode)) hits.push(...scanWords(list, file, text, memo, true));
  return hits;
}

function scanWords(list: PersonalList, file: string, text: string, memo: WordMemo, unicode: boolean): PersonalHit[] {
  const terms = list.terms.filter(t => !!t.unicode === unicode);
  if (!terms.length) return [];
  if (unicode) text = text.normalize("NFC");
  const byHash = new Map(terms.map((t) => [t.hash, t]));
  /** Entries of several words: how many, and the lengths such entries have. */
  const phrases = new Map<number, Set<number>>();
  for (const t of terms) if (t.words > 1) phrases.set(t.words, (phrases.get(t.words) ?? new Set()).add(t.length));
  const lengths = [...new Set(terms.filter((t) => t.words === 1).map((t) => t.length))];
  const find = (key: string): Term | undefined => byHash.get(hashOnce("sha256", `${list.salt}\0${key}`, "hex"));
  /** The entries a single word is, or holds. Its case only matters for the edges of short ones. */
  const inWord = (word: string): readonly Term[] => {
    const key = unicode ? "\0" + word : word;
    let found = memo.get(key);
    if (found === undefined) {
      const terms = new Set<Term>();
      const lower = word.toLowerCase();
      for (const length of lengths) {
        for (let at = 0; at + length <= word.length; at++) {
          if (length < MIN_EMBEDDED && !(isEdge(word, at) && isEdge(word, at + length))) continue;
          const term = find(lower.slice(at, at + length));
          if (term !== undefined) terms.add(term);
        }
      }
      found = [...terms];
      memo.set(key, found);
    }
    return found;
  };

  const hits: PersonalHit[] = [];
  const report = (term: Term, line: number): void => {
    if (!list.allowed.has(`${term.hash} ${file}`)) hits.push({ file, line, category: term.category });
  };
  const re = unicode ? /[\p{L}\p{N}\p{M}]+/gu : /[A-Za-z0-9]+/g;
  const words: { word: string; lower: string; line: number }[] = [];
  let line = 1;
  let last = 0;
  for (let m = re.exec(text); m !== null; m = re.exec(text)) {
    for (let i = last; i < m.index; i++) if (text.charCodeAt(i) === 10) line++;
    last = m.index;
    words.push({ word: m[0], lower: m[0].toLowerCase(), line });
  }
  for (let i = 0; i < words.length; i++) {
    const first = words[i]!;
    for (const term of inWord(first.word)) report(term, first.line);
    for (const [n, phraseLengths] of phrases) {
      if (i + n > words.length) continue;
      // The words between must match whole; the first may start with more, and the last end with more.
      const final = words[i + n - 1]!.lower;
      const middle = words.slice(i + 1, i + n - 1).map((w) => `${w.lower} `).join("");
      for (const length of phraseLengths) {
        const ends = length - 1 - middle.length;
        for (let a = Math.max(1, ends - final.length); a <= Math.min(first.lower.length, ends - 1); a++) {
          const whole = a === first.lower.length && ends - a === final.length;
          if (!whole && length - (n - 1) < MIN_EMBEDDED) continue;
          const term = find(`${first.lower.slice(first.lower.length - a)} ${middle}${final.slice(0, ends - a)}`);
          if (term !== undefined && term.words === n) report(term, first.line);
        }
      }
    }
  }
  return hits;
}

function listFiles(root: string): string[] {
  const out: string[] = [];
  const walk = (dir: string): void => {
    for (const name of readdirSync(dir).sort()) {
      const abs = join(dir, name);
      const st = lstatSync(abs);
      // A folder with nothing in it is listed itself, for its name.
      if (st.isDirectory() && readdirSync(abs).length === 0) out.push(abs);
      else if (st.isDirectory()) walk(abs);
      else if (st.isFile() || st.isSymbolicLink()) out.push(abs);
    }
  };
  if (lstatSync(root).isDirectory()) walk(root);
  else out.push(root);
  return out;
}

/** Scans every file under `root`: names, link targets, contents, and what packed files hold. */
export function scanPath(list: PersonalList, root: string): { files: number; hits: PersonalHit[] } {
  requireEntries(list);
  const memo: WordMemo = new Map();
  const base = lstatSync(root).isDirectory() ? root : dirname(root);
  const listed = listFiles(root);
  const budget = new ExpansionBudget();
  let files = 0;
  const hits: PersonalHit[] = [];
  for (const abs of listed) {
    const rel = relative(base, abs).split(sep).join("/");
    hits.push(...scanText(list, rel, rel, memo).map((h) => ({ ...h, line: 0 })));
    const st = lstatSync(abs);
    if (st.isDirectory()) continue;
    files++;
    // A link is scanned for where it points, never followed out of the tree.
    if (st.isSymbolicLink()) {
      hits.push(...scanText(list, rel, readlinkSync(abs), memo));
      continue;
    }
    let contents: Content[];
    try {
      contents = contentsOf(rel, readLimited(abs), 0, budget);
    } catch (e) {
      if (!(e instanceof PackedFileError || e instanceof ZipReadError)) throw e;
      hits.push({ file: rel, line: 0, category: UNREADABLE_CATEGORY });
      continue;
    }
    for (const c of contents) {
      // Fixed public data (Brotli's dictionary of common words, by its exact bytes) is left out.
      const { bytes, masked } = maskKnownData(c.bytes);
      const text = masked.length === 0 ? c.text : Buffer.from(bytes).toString("latin1");
      hits.push(...scanText(list, c.label, text, memo));
      hits.push(...scanText(list, c.label, wideText(bytes), memo).map((h) => ({ ...h, line: UTF16_LINE })));
      if (list.terms.some(t => t.unicode)) {
        for (const [encoding, decoded] of unicodeText(bytes)) {
          for (const hit of scanWords(list, c.label, decoded, memo, true)) {
            hits.push(encoding === "UTF-8" ? hit : { ...hit, line: UTF16_LINE });
          }
        }
      }
    }
  }
  return { files, hits };
}

/** The category of a hit that means "packed, and could not be opened to look". */
const UNREADABLE_CATEGORY = "unreadable";
/** The line of a hit in UTF-16 text, whose lines are not counted. A hit in a file's name has line 0. */
const UTF16_LINE = -1;

export function formatHit(h: PersonalHit): string {
  if (h.category === UNREADABLE_CATEGORY) return `${h.file}: a packed file that can't be opened, so it was not checked`;
  return `${h.file}${h.line > 0 ? `:${h.line}` : h.line === UTF16_LINE ? " (UTF-16 text)" : " (file name)"}: a ${h.category} entry from the personal-details list`;
}

async function readEntries(): Promise<string[]> {
  const tty = process.stdin.isTTY === true;
  if (tty) {
    process.stderr.write("Type one entry per line (not shown), then Ctrl-D:\n");
    Bun.spawnSync(["stty", "-echo"], { stdin: "inherit" });
  }
  try {
    const text = await new Response(Bun.stdin.stream()).text();
    return text.split("\n").map((l) => l.trim()).filter((l) => l.length > 0);
  } finally {
    if (tty) Bun.spawnSync(["stty", "echo"], { stdin: "inherit" });
  }
}

/**
 * Plain reminders for kinds of entry the list lacks. `list` is null when there is no list at
 * `path`. Never throws: a reminder must not stop a build.
 */
export function reminderLines(list: PersonalList | null, path: string): string[] {
  const add = (what: string, category: string): string =>
    `Reminder: the personal-details list does not hold ${what} yet; the owner adds it with: bun scripts/personal-details.ts add ${category}`;
  if (list === null) {
    return [`Reminder: there is no personal-details list at ${path}; the owner creates it with: bun scripts/personal-details.ts init`];
  }
  const present = new Set(list.terms.map((t) => t.category));
  return EXPECTED_CATEGORIES.filter((e) => !present.has(e.category)).map((e) => add(e.what, e.category));
}

async function main(argv: readonly string[]): Promise<number> {
  const repo = resolve(dirname(import.meta.path), "..");
  const path = defaultListPath();
  const [cmd, ...rest] = argv;
  try {
    switch (cmd) {
      case "init":
        createList(path, repo);
        console.log(`created ${path} (mode 600)`);
        return 0;
      case "add": {
        const category = rest[0] ?? "";
        const n = addTerms(loadList(path, repo), category, await readEntries());
        console.log(`added ${n} key(s) under ${category}`);
        return 0;
      }
      case "allow": {
        if (rest[0] === undefined) throw new Error("usage: allow <path relative to the checked folder>");
        const entries = await readEntries();
        const list = loadList(path, repo);
        for (const e of entries) allowTerm(list, e, rest[0]);
        console.log(`allowed ${entries.length} entr(y/ies) in ${rest[0]}`);
        return 0;
      }
      case "check": {
        if (rest.length === 0) throw new Error("usage: check <path>...");
        const list = loadList(path, repo);
        let failed = false;
        for (const target of rest) {
          const { files, hits } = scanPath(list, target);
          for (const h of hits) console.log(`HIT  ${formatHit(h)}`);
          console.log(`${hits.length === 0 ? "PASS" : "FAIL"} personal-details: ${hits.length} hit(s) in ${files} files (${list.terms.length} keys)`);
          failed ||= hits.length > 0;
        }
        return failed ? 1 : 0;
      }
      case "summary": {
        const list = loadList(path, repo);
        const counts = new Map<string, number>();
        for (const t of list.terms) counts.set(t.category, (counts.get(t.category) ?? 0) + 1);
        console.log(`${path}: ${list.terms.length} keys, ${list.allowed.size} allowed coincidence(s)`);
        for (const [c, n] of counts) console.log(`  ${c}: ${n}`);
        return 0;
      }
      case "reminders": {
        let list: PersonalList | null = null;
        try {
          list = existsSync(path) ? loadList(path, repo) : null;
        } catch (e) {
          console.log(`Reminder: the personal-details list at ${path} could not be read (${e instanceof Error ? e.message : String(e)})`);
          return 0;
        }
        for (const line of reminderLines(list, path)) console.log(line);
        return 0;
      }
      default:
        console.error("usage: bun scripts/personal-details.ts init | add <category> | allow <path> | check <path>... | summary | reminders");
        return 2;
    }
  } catch (e) {
    console.error(`personal-details: ${e instanceof Error ? e.message : String(e)}`);
    return 1;
  }
}

if (import.meta.main) process.exit(await main(Bun.argv.slice(2)));
