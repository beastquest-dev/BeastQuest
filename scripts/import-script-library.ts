#!/usr/bin/env bun
/**
 * Builds the BeastQuest Scripts library from the reference collection.
 *
 * Copies every `.gbot` (bot scripts), every Skua `.cs` script from `auqw__Scripts` and every
 * `.lua` plugin into ~/Documents/BeastQuest/Scripts/, de-duplicated by SHA-256, then writes
 * `index.json` (version 1) and `index.csv` beside them. One data file comes too: Skua's
 * community class rotations (`Skills/AdvancedSkills.json` from `auqw__Scripts`), recorded under
 * `data_files` in the index and never as a script, the same rule the app's updater follows.
 *
 * Safe to run again: files are rewritten only when their content changed, the "My scripts"
 * folder is never touched, and nothing is deleted. Files are only read as text; nothing
 * downloaded is ever executed.
 *
 * Usage:
 *   bun scripts/import-script-library.ts                      # fetch over ssh from BQ_LIBRARY_HOST
 *   bun scripts/import-script-library.ts --source <repos dir> # use a local copy of the repos
 *   options: --out <dir>  --staging <empty dir>  --host <ssh host>  --remote <path>  --dry-run
 *
 * After the files and index.json are written, the item index is built (scripts/build-item-index.ts):
 * the C# helper reads the C# scripts, never running one. --no-item-index skips it. Without .NET,
 * BeastQuest builds it with its own lexical pass the next time it opens the library.
 */

import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdtempSync,
  opendirSync,
  readdirSync,
  rmSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, relative, resolve, sep } from "node:path";
import { captureLimited, consumeLimited, checkDirectory, FileTooLarge, MAX_INDEX_BYTES, readLimited, readOptional, writeAtomic } from "./safe-file.ts";
import { tarSize } from "./packed.ts";
import { buildItemIndex, csvCell, defaultData } from "./build-item-index.ts";

const INDEX_VERSION = 1;
const SKUA_REPO = "auqw__Scripts";
const SKUA_EXCLUDED_DIRS = ["SkuaScriptsGenerator"];
const MAX_FILE_BYTES = 5 * 1024 * 1024;
const MAX_COLLECTION_BYTES = 512 * 1024 * 1024;
const MAX_ARCHIVE_BYTES = MAX_COLLECTION_BYTES + 128 * 1024 * 1024;
const MAX_FILES = 100_000;
const MAX_REPO_LIST_BYTES = 16 * 1024 * 1024;
const MAX_PATH_BYTES = 4096;
const FETCH_TIMEOUT_MS = 10 * 60 * 1000;
const MY_SCRIPTS_DIR = "My scripts";
/** The one data file kept, by its path inside `auqw__Scripts`; every other `.json` is left out. */
export const SKILLS_DATA_FILE = "Skills/AdvancedSkills.json";
const FORMAT_DIRS: Record<ScriptFormat, string> = { gbot: "gbot", "skua-cs": "skua-cs", lua: "lua" };
const GENERIC_FOLDERS = new Set([
  "bots", "gbots", "resources", "website", "downloads", "grim", "shared", "fixtures",
  "plugins", "examples", "codexbank",
]);

type ScriptFormat = "gbot" | "skua-cs" | "lua";

interface Options {
  source: string | null;
  out: string;
  staging: string | null;
  host: string;
  remote: string;
  dryRun: boolean;
  itemIndex: boolean;
}

interface SourceRepo {
  repo: string;
  commit: string;
}

interface Location {
  repo: string;
  path: string;
}

export interface IndexEntry {
  id: string;
  title: string;
  format: ScriptFormat;
  category: string;
  tags: string[];
  keywords: string[];
  source_repo: string;
  author: string;
  description: string;
  path: string;
  original_path: string;
  sha256: string;
  size: number;
  runnable: boolean;
  also_in: Location[];
  // Commit of the source this copy came from; the app pins updates to it.
  commit?: string;
}

interface DataFile {
  path: string;
  original_path: string;
  source_repo: string;
  sha256: string;
  size: number;
  commit?: string;
}

interface CategoryRules {
  version: number;
  fallback: string;
  rules: { category: string; words: string[] }[];
}

interface Found {
  repo: string;
  relPath: string;
  absPath: string;
  format: ScriptFormat;
}

class InvariantError extends Error {}
function invariant(condition: unknown, message: string): asserts condition {
  if (!condition) throw new InvariantError(message);
}

function parseArgs(argv: string[]): Options {
  const opts: Options = {
    source: null,
    out: join(homedir(), "Documents", "BeastQuest", "Scripts"),
    staging: null,
    // The machine that holds the reference repos is the builder's own; it is not named here so
    // the source can be shared. Set BQ_LIBRARY_HOST (an ssh host) or pass --host or --source.
    host: process.env.BQ_LIBRARY_HOST ?? "",
    remote: "/srv/workspace/aqw-reference/repos",
    dryRun: false,
    itemIndex: true,
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const value = (): string => {
      const v = argv[++i];
      if (v === undefined || v.startsWith("--")) throw new Error(`${arg} needs a value`);
      return v;
    };
    switch (arg) {
      case "--source": opts.source = resolve(value()); break;
      case "--out": opts.out = resolve(value()); break;
      case "--staging": opts.staging = resolve(value()); break;
      case "--host": opts.host = value(); break;
      case "--remote": opts.remote = value(); break;
      case "--dry-run": opts.dryRun = true; break;
      case "--no-item-index": opts.itemIndex = false; break;
      case "--help":
      case "-h":
        console.log(readLimited(import.meta.path).toString("utf8").split("*/")[0]);
        process.exit(0);
      default:
        throw new Error(`unknown option: ${arg}`);
    }
  }
  if (opts.source === null && opts.host === "") {
    throw new Error("no source: pass --source <repos dir>, or --host <ssh host> (or set BQ_LIBRARY_HOST)");
  }
  if (opts.source === null && !/^[A-Za-z0-9._@-]+$/.test(opts.host)) throw new Error(`bad --host: ${opts.host}`);
  if (!/^[A-Za-z0-9._/ -]+$/.test(opts.remote)) throw new Error(`bad --remote: ${opts.remote}`);
  return opts;
}

// ---------- Category rules (shared with bot/src/script_library/category.rs) ----------

/** Splits text into lowercase ASCII word tokens. Must match `tokenize` in category.rs. */
export function tokenize(text: string): string[] {
  const tokens: string[] = [];
  let current = "";
  let prev = "";
  const isLower = (c: string) => c >= "a" && c <= "z";
  const isUpper = (c: string) => c >= "A" && c <= "Z";
  const isDigit = (c: string) => c >= "0" && c <= "9";
  const isLetter = (c: string) => isLower(c) || isUpper(c);
  const flush = () => {
    if (current) tokens.push(current.toLowerCase());
    current = "";
  };
  for (const c of text) {
    if (!isLetter(c) && !isDigit(c)) {
      flush();
      prev = "";
      continue;
    }
    if (current) {
      const boundary =
        (isLower(prev) && isUpper(c)) ||
        (isLetter(prev) && isDigit(c)) ||
        (isDigit(prev) && isLetter(c));
      if (boundary) flush();
    }
    current += c;
    prev = c;
  }
  flush();
  return tokens;
}

export function deriveCategory(rules: CategoryRules, originalPath: string, title: string, keywords: string[]): string {
  const tokens = new Set(tokenize([originalPath, title, ...keywords].join(" ")));
  for (const rule of rules.rules) {
    if (rule.words.some((w) => tokens.has(w))) return rule.category;
  }
  return rules.fallback;
}

function loadCategoryRules(): CategoryRules {
  const path = join(dirname(import.meta.path), "..", "bot", "assets", "script-categories.json");
  const parsed = JSON.parse(readLimited(path, MAX_FILE_BYTES).toString("utf8")) as CategoryRules;
  invariant(parsed.version === 1, `script-categories.json version ${parsed.version} is not 1`);
  invariant(typeof parsed.fallback === "string" && parsed.fallback, "category fallback missing");
  invariant(Array.isArray(parsed.rules) && parsed.rules.length > 0, "category rules missing");
  for (const rule of parsed.rules) {
    invariant(typeof rule.category === "string" && Array.isArray(rule.words), "malformed category rule");
  }
  return parsed;
}

// ---------- Fetch ----------

/** Only regular files and GNU long file names are expected from the remote find command. */
export async function stageArchive(chunks: AsyncIterable<Uint8Array>, staging: string, maxFiles = MAX_FILES): Promise<void> {
  const input = chunks[Symbol.asyncIterator]();
  let pending: Uint8Array = new Uint8Array();
  // Keep at most one file plus the current pipe chunk. Discard padding and oversized files.
  async function take(length: number, keep = true): Promise<Buffer> {
    const result = Buffer.allocUnsafe(keep ? length : 0);
    for (let at = 0; at < length; ) {
      if (!pending.length) {
        const part = await input.next();
        invariant(!part.done, "truncated archive");
        pending = part.value;
      }
      const n = Math.min(pending.length, length - at);
      if (keep) result.set(pending.subarray(0, n), at);
      pending = pending.subarray(n);
      at += n;
    }
    return result;
  }
  const nameOf = (field: Buffer) => new TextDecoder("utf8", { fatal: true }).decode(field).split("\0")[0]!;
  let longName: string | undefined;
  let total = 0;
  for (;;) {
    const header = await take(512);
    if (header.every(b => b === 0)) {
      invariant(longName === undefined, "missing tar file after long name");
      for (;;) {
        invariant(pending.every(b => b === 0), "unexpected data after tar");
        const part = await input.next();
        if (part.done) return;
        pending = part.value;
      }
    }
    invariant(--maxFiles >= 0, "too many archive entries");
    const checksum = header.reduce((n, b, i) => n + (i >= 148 && i < 156 ? 32 : b), 0);
    invariant(checksum === Number.parseInt(nameOf(header.subarray(148, 156)), 8), "invalid tar header");
    const size = tarSize(header);
    const padding = Math.ceil(size / 512) * 512 - size;
    if (header[156] === 76) {
      invariant(longName === undefined && size <= MAX_PATH_BYTES, "invalid long name");
      longName = nameOf(await take(size));
      await take(padding, false);
      continue;
    }
    invariant(header[156] === 48 || header[156] === 0, "expected regular file");
    const name = (longName ?? nameOf(header.subarray(0, 100))).replace(/^\.\//, "");
    longName = undefined;
    invariant(name.split("/").every(p => p && p !== "." && p !== ".."), "invalid archive path");
    total += size;
    invariant(total <= MAX_COLLECTION_BYTES, "archive exceeds collection limit");
    const body = await take(size, size <= MAX_FILE_BYTES);
    await take(padding, false);
    if (size > MAX_FILE_BYTES) {
      console.warn("skipped oversized file: " + name);
      continue;
    }
    const dest = join(staging, name);
    checkDirectory(dirname(dest), true);
    invariant(!lstatSync(dest, { throwIfNoEntry: false }), "duplicate archive path");
    writeAtomic(dest, body);
  }
}

/** Streams the script files from the ssh host into `staging` as a tar archive. */
async function fetchFromHost(opts: Options, staging: string): Promise<void> {
  const remoteCmd = [
    `cd '${opts.remote}'`,
    `find . -type f \\( -iname '*.gbot' -o -iname '*.lua' -o -path './${SKUA_REPO}/*.cs' -o -path './${SKUA_REPO}/${SKILLS_DATA_FILE}' \\)` +
      ` -not -path '*/.git/*'` +
      SKUA_EXCLUDED_DIRS.map((d) => ` -not -path './${SKUA_REPO}/${d}/*'`).join("") +
      ` -print0 | tar --format=gnu --hard-dereference --null -T - -cf -`,
  ].join(" && ");
  await consumeLimited(
    ["ssh", "-o", "ConnectTimeout=15", "-o", "BatchMode=yes", opts.host, remoteCmd],
    MAX_ARCHIVE_BYTES, FETCH_TIMEOUT_MS, chunks => stageArchive(chunks, staging),
  );
}

function sourceRepo(repo: string, commit = ""): SourceRepo {
  return { repo, commit: /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(commit) ? commit : "" };
}

async function fetchSourceReposFromHost(opts: Options): Promise<SourceRepo[]> {
  const remoteCmd =
    `cd '${opts.remote}' && for r in */; do r=\${r%/}; ` +
    `printf '%s\\t%s\\n' "$r" "$(git -C "$r" rev-parse HEAD 2>/dev/null)"; done`;
  const bytes = await captureLimited(
    ["ssh", "-o", "ConnectTimeout=15", "-o", "BatchMode=yes", opts.host, remoteCmd],
    MAX_REPO_LIST_BYTES, FETCH_TIMEOUT_MS,
  );
  const lines = bytes.toString().trimEnd().split("\n");
  invariant(lines.length <= MAX_FILES, "too many repositories");
  return lines.map(line => {
    const [name, commit] = line.split("\t");
    return sourceRepo(name, commit);
  });
}

function sourceReposFromLocal(dir: string, names: string[]): SourceRepo[] {
  return names.sort().map(name => {
    const result = Bun.spawnSync(["git", "-C", join(dir, name), "rev-parse", "HEAD"], { stdout: "pipe", stderr: "ignore" });
    return sourceRepo(name, result.exitCode === 0 ? result.stdout.toString().trim() : "");
  });
}

// ---------- Scan ----------

function formatFor(repo: string, relPath: string): ScriptFormat | null {
  const lower = relPath.toLowerCase();
  if (lower.endsWith(".gbot")) return "gbot";
  if (lower.endsWith(".lua")) return "lua";
  if (lower.endsWith(".cs") && repo === SKUA_REPO) {
    const top = relPath.split("/")[0];
    return SKUA_EXCLUDED_DIRS.includes(top) ? null : "skua-cs";
  }
  return null;
}

/** True only for the community skill file of the Skua source. */
export function isDataFile(repo: string, relPath: string): boolean {
  return repo === SKUA_REPO && relPath === SKILLS_DATA_FILE;
}

/** Where the data file lands in the library and its index record. */
export function dataFileRecord(repo: string, data: Uint8Array, commit: string | undefined): DataFile {
  return {
    path: [FORMAT_DIRS["skua-cs"], repo, SKILLS_DATA_FILE].join("/"),
    original_path: SKILLS_DATA_FILE,
    source_repo: repoDisplay(repo),
    sha256: sha256(data),
    size: data.byteLength,
    ...(commit ? { commit } : {}),
  };
}

function scan(root: string) {
  checkDirectory(root);
  const found: Found[] = [];
  let dataAbs: string | undefined;
  let count = 0;
  const walk = (dir: string) => {
    const handle = opendirSync(dir);
    try {
      for (let entry; (entry = handle.readSync()); ) {
        invariant(++count <= MAX_FILES, "too many source files");
        const name = entry.name;
        if (name === ".git") continue;
        const abs = join(dir, name);
        const st = lstatSync(abs);
        if (st.isSymbolicLink()) continue;
        if (st.isDirectory()) {
          walk(abs);
          continue;
        }
        if (!st.isFile()) continue;
        const rel = relative(root, abs).split(sep).join("/");
        const slash = rel.indexOf("/");
        if (slash < 0) continue;
        const repo = rel.slice(0, slash);
        const relPath = rel.slice(slash + 1);
        if (isDataFile(repo, relPath)) dataAbs = abs;
        const format = formatFor(repo, relPath);
        if (format) found.push({ repo, relPath, absPath: abs, format });
      }
    } finally {
      handle.closeSync();
    }
  };
  walk(root);
  return { found, dataAbs };
}

/** Primary copy order: the community site first, then repos by name, then path. */
function compareFound(a: Found, b: Found): number {
  const rank = (r: string) => (r === "auqw__auqw.github.io" ? 0 : 1);
  return rank(a.repo) - rank(b.repo) || a.repo.localeCompare(b.repo) || a.relPath.localeCompare(b.relPath);
}

// ---------- Metadata ----------

function repoDisplay(repo: string): string {
  const i = repo.indexOf("__");
  return i > 0 ? `${repo.slice(0, i)}/${repo.slice(i + 2)}` : repo;
}

function stem(relPath: string): string {
  const base = relPath.split("/").pop() ?? relPath;
  return base.replace(/\.[^.]+$/, "");
}

function cleanTitle(s: string): string {
  return s.replace(/_/g, " ").replace(/\s+/g, " ").trim();
}

interface Meta {
  title: string;
  author: string;
  description: string;
  keywords: string[];
  jsonOk: boolean;
}

function metadataText(text: string, limit: number): string {
  let result = "";
  for (const scalar of text) {
    if (limit-- === 0) break;
    result += scalar.toWellFormed();
  }
  return result;
}

function gbotMeta(text: string, relPath: string): Meta {
  const meta: Meta = { title: cleanTitle(stem(relPath)), author: "", description: "", keywords: [], jsonOk: false };
  try {
    const parsed = JSON.parse(text.replace(/^\uFEFF/, "")) as Record<string, unknown>;
    meta.jsonOk = parsed !== null && typeof parsed === "object";
    if (typeof parsed.Author === "string") meta.author = metadataText(parsed.Author.trim(), 80);
    if (typeof parsed.Description === "string") meta.description = metadataText(parsed.Description.trim(), 500);
  } catch {
    // Not valid JSON. Kept in the library; the app reports it as unreadable at preview.
  }
  return meta;
}

// Reads the Skua header block comment at the top of a script: lines `name:`, `description:`,
// `tags:` (comma separated) and, rarely, `author:`.
export function skuaMeta(text: string, relPath: string): Meta {
  const meta: Meta = { title: cleanTitle(stem(relPath)), author: "", description: "", keywords: [], jsonOk: true };
  const body = text.replace(/^\uFEFF/, "").trimStart();
  if (!body.startsWith("/*")) return meta;
  const end = body.indexOf("*/");
  if (end < 0) return meta;
  for (const line of body.slice(2, end).split(/\r?\n/)) {
    const m = /^\s*(name|description|tags|author)\s*:\s*(.*)$/i.exec(line);
    if (!m) continue;
    const key = m[1].toLowerCase();
    const value = m[2].trim();
    // Skua's header template writes "null" for a field left empty.
    if ((key === "name" || key === "description") && value.toLowerCase() === "null") continue;
    if (key === "name" && value) meta.title = metadataText(value, 120);
    else if (key === "description") meta.description = metadataText(value, 500);
    else if (key === "author") meta.author = metadataText(value, 80);
    else if (key === "tags")
      meta.keywords = value.split(",").map((t) => t.trim().toWellFormed().toLowerCase()).filter((t) => t && t.length <= 40 && t !== "null" && t !== "none");
  }
  return meta;
}

function luaMeta(relPath: string): Meta {
  return { title: cleanTitle(stem(relPath)), author: "", description: "Lua plugin. Load it from Advanced > Plugins.", keywords: [], jsonOk: true };
}

function folderTags(relPath: string): string[] {
  const dirs = relPath.split("/").slice(0, -1);
  const out: string[] = [];
  for (const d of [dirs[0], dirs[dirs.length - 1]]) {
    if (d && !GENERIC_FOLDERS.has(d.toLowerCase()) && !out.includes(d)) out.push(d);
  }
  return out;
}

function uniqueCaseless(values: string[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const v of values) {
    const k = v.toLowerCase();
    if (!v || seen.has(k)) continue;
    seen.add(k);
    out.push(v);
  }
  return out;
}

// ---------- Output ----------

function toCsv(entries: IndexEntry[]): string {
  const head = ["id", "title", "format", "category", "tags", "source_repo", "author", "path", "sha256", "runnable"];
  const rows = entries.map((e) =>
    [e.id, e.title, e.format, e.category, e.tags.join("; "), e.source_repo, e.author, e.path, e.sha256, String(e.runnable)]
      .map(value => csvCell(value, true))
      .join(","),
  );
  return [head.join(","), ...rows].join("\r\n") + "\r\n";
}

function sha256(data: Uint8Array): string {
  return createHash("sha256").update(data).digest("hex");
}

async function main(): Promise<void> {
  const opts = parseArgs(process.argv.slice(2));
  const rules = loadCategoryRules();

  let root: string;
  let createdStaging: string | null = null;
  if (opts.source) {
    invariant(existsSync(opts.source), `--source ${opts.source} does not exist`);
    root = opts.source;
  } else {
    if (opts.staging) {
      checkDirectory(opts.staging, true);
      invariant(readdirSync(opts.staging).length === 0, `--staging ${opts.staging} must be empty`);
      root = opts.staging;
    } else {
      root = mkdtempSync(join(tmpdir(), "beastquest-script-import-"));
      createdStaging = root;
    }
  }

  try {
    if (!opts.source) {
      console.log(`Fetching from ${opts.host}:${opts.remote} ...`);
      await fetchFromHost(opts, root);
    }
    const { found, dataAbs } = scan(root);
    found.sort(compareFound);
    invariant(found.length > 0, `no script files found under ${root}`);

    const usedRepos = new Set(found.map(f => f.repo));
    const sources = opts.source ? sourceReposFromLocal(root, [...usedRepos]) : await fetchSourceReposFromHost(opts);
    const commitOf = new Map(sources.map(s => [repoDisplay(s.repo).toLowerCase(), s.commit]));
    const byHash = new Map<string, IndexEntry>();
    const pendingWrites: { dest: string; source: string; hash: string; path: string }[] = [];
    let remaining = MAX_COLLECTION_BYTES;
    const readSource = (path: string) => {
      try {
        const data = readLimited(path, Math.min(remaining, MAX_FILE_BYTES));
        remaining -= data.length;
        return data;
      } catch (e) {
        if (!(e instanceof FileTooLarge)) throw e;
        if (remaining < MAX_FILE_BYTES) throw new Error("Collection exceeds byte limit");
        return undefined;
      }
    };
    let skippedLarge = 0;
    let gbotJsonInvalid = 0;
    let refusedHtml = 0;
    const old = previousIndex(opts.out);
    const previous = new Map(old.entries.map(e => [e.id, e]));
    // Only a file whose bytes this importer (or an app update) put there may be replaced.
    const history = readHistory(opts.out);
    const indexed = new Map([...old.entries, ...old.data_files].map(e => [e.path, [e.sha256]]));
    const ours = (path: string) => [...(history.get(path) ?? []), ...(indexed.get(path) ?? [])];
    const leftAlone = new Map<string, string>();
    /** Why the file at this place must stay as it is, or undefined when it may be written. */
    const ownersFile = (w: { dest: string; hash: string; path: string }): string | undefined => {
      try {
        const current = readOptional(w.dest, MAX_FILE_BYTES);
        if (!current) return undefined;
        const hash = sha256(current);
        return hash === w.hash || ours(w.path).includes(hash) ? undefined : "edited or added by you";
      } catch (error) {
        return error instanceof Error ? error.message : String(error);
      }
    };

    for (const f of found) {
      const data = readSource(f.absPath);
      if (!data) {
        skippedLarge++;
        console.warn(`skipped (over ${MAX_FILE_BYTES} bytes): ${f.repo}/${f.relPath}`);
        continue;
      }
      if (looksLikeHtml(data)) {
        refusedHtml++;
        const id = `${f.format}:${f.repo}/${f.relPath}`;
        const kept = keptEntry(opts.out, previous.get(id));
        if (kept && !byHash.has(`${kept.format}:${kept.sha256}`)) byHash.set(`${kept.format}:${kept.sha256}`, kept);
        console.warn(`refused (a web page, not a script)${kept ? ", kept the previous file" : ""}: ${f.repo}/${f.relPath}`);
        continue;
      }
      const hash = sha256(data);
      const existing = byHash.get(`${f.format}:${hash}`);
      if (existing) {
        existing.also_in.push({ repo: repoDisplay(f.repo), path: f.relPath });
        const repoTag = repoDisplay(f.repo);
        if (!existing.tags.some((t) => t.toLowerCase() === repoTag.toLowerCase())) existing.tags.push(repoTag);
        continue;
      }
      const text = new TextDecoder("utf-8", { fatal: false }).decode(data);
      const meta = f.format === "gbot" ? gbotMeta(text, f.relPath) : f.format === "skua-cs" ? skuaMeta(text, f.relPath) : luaMeta(f.relPath);
      if (f.format === "gbot" && !meta.jsonOk) gbotJsonInvalid++;

      const relOut = [FORMAT_DIRS[f.format], f.repo, f.relPath].join("/");
      const dest = resolve(opts.out, relOut);
      invariant(dest.startsWith(resolve(opts.out) + sep), `refusing to write outside the library: ${relOut}`);
      invariant(!relOut.startsWith(MY_SCRIPTS_DIR + "/"), `refusing to write into ${MY_SCRIPTS_DIR}`);

      const owners = ownersFile({ dest, hash, path: relOut });
      if (owners !== undefined) {
        // The same script from another place can still come in under its own path.
        leftAlone.set(relOut, owners);
        const kept = previous.get(`${f.format}:${f.repo}/${f.relPath}`);
        if (kept) byHash.set("left alone:" + relOut, kept);
        continue;
      }

      const repo = repoDisplay(f.repo);
      const entry: IndexEntry = {
        id: `${f.format}:${f.repo}/${f.relPath}`,
        title: meta.title,
        format: f.format,
        category: deriveCategory(rules, f.relPath, meta.title, meta.keywords),
        tags: uniqueCaseless([...meta.keywords, ...folderTags(f.relPath), repo, meta.author]),
        keywords: meta.keywords,
        source_repo: repo,
        author: meta.author,
        description: meta.description,
        path: relOut,
        original_path: f.relPath,
        sha256: hash,
        size: data.byteLength,
        runnable: f.format === "gbot",
        also_in: [],
        ...(commitOf.get(repo.toLowerCase()) ? { commit: commitOf.get(repo.toLowerCase()) } : {}),
      };
      byHash.set(`${f.format}:${hash}`, entry);
      pendingWrites.push({ dest, source: f.absPath, hash, path: relOut });
    }

    const dataFiles: DataFile[] = [];
    if (dataAbs) {
      const data = readSource(dataAbs);
      if (!data) {
        skippedLarge++;
        console.warn(`skipped (over ${MAX_FILE_BYTES} bytes): ${SKUA_REPO}/${SKILLS_DATA_FILE}`);
      } else {
        const record = dataFileRecord(SKUA_REPO, data, commitOf.get(repoDisplay(SKUA_REPO).toLowerCase()));
        const dest = resolve(opts.out, record.path);
        invariant(dest.startsWith(resolve(opts.out) + sep), `refusing to write outside the library: ${record.path}`);
        const write = { dest, source: dataAbs, hash: record.sha256, path: record.path };
        const owners = ownersFile(write);
        if (owners !== undefined) {
          leftAlone.set(record.path, owners);
          dataFiles.push(...old.data_files.filter(d => d.path === record.path));
        } else {
          dataFiles.push(record);
          pendingWrites.push(write);
        }
      }
    }

    const describe = () => {
      const entries = [...byHash.values()].sort(
        (a, b) => a.format.localeCompare(b.format) || a.title.localeCompare(b.title) || a.id.localeCompare(b.id),
      );
      const ids = new Set(entries.map((e) => e.id));
      invariant(ids.size === entries.length, "duplicate entry ids");

      const countBy = (key: (e: IndexEntry) => string) =>
        entries.reduce<Record<string, number>>((acc, e) => ((acc[key(e)] = (acc[key(e)] ?? 0) + 1), acc), {});
      const foundByFormat = found.reduce<Record<string, number>>((acc, f) => ((acc[f.format] = (acc[f.format] ?? 0) + 1), acc), {});
      const counts = {
        found: found.length,
        found_by_format: foundByFormat,
        unique: entries.length,
        by_format: countBy((e) => e.format),
        by_category: countBy((e) => e.category),
        skipped_too_large: skippedLarge,
        gbot_not_json: gbotJsonInvalid,
        refused_html: refusedHtml,
        left_alone: leftAlone.size,
      };

      const index = {
        version: INDEX_VERSION,
        generated: new Date().toISOString(),
        generator: "scripts/import-script-library.ts",
        sources: sources.filter((s) => usedRepos.has(s.repo)).map((s) => ({ ...s, repo: repoDisplay(s.repo) })),
        counts,
        entries,
        ...(dataFiles.length > 0 ? { data_files: dataFiles } : {}),
      };
      const json = JSON.stringify(index, (_, value) => typeof value === "string" ? value.toWellFormed() : value, 2) + "\n";
      invariant(Buffer.byteLength(json) <= MAX_INDEX_BYTES, "Library index exceeds byte limit");
      return { counts, entries, json };
    };
    const reportLeftAlone = () => {
      if (leftAlone.size === 0) return;
      console.warn(`Left alone, because they are not this importer's own files (${leftAlone.size}):`);
      for (const [path, why] of [...leftAlone].sort()) console.warn(`  ${path} (${why})`);
    };

    const planned = describe();
    if (opts.dryRun) {
      console.log(JSON.stringify(planned.counts, null, 2));
      console.log("Dry run: nothing written.");
      reportLeftAlone();
      return;
    }

    checkDirectory(opts.out, true);
    checkDirectory(join(opts.out, MY_SCRIPTS_DIR), true);
    // Written first, so files from a run that is cut short still count as the importer's own.
    const paths = new Set([...history.keys(), ...indexed.keys(), ...pendingWrites.map(w => w.path)]);
    const planOf = new Map(pendingWrites.map(w => [w.path, w.hash]));
    writeHistory(opts.out, [...paths].map(p => [p, [...ours(p), ...(planOf.has(p) ? [planOf.get(p)!] : [])]]));
    let written = 0;
    for (const w of pendingWrites) {
      let why = ownersFile(w);
      if (why === undefined) {
        const current = readOptional(w.dest, MAX_FILE_BYTES);
        if (current && sha256(current) === w.hash) continue;
        const data = readLimited(w.source, MAX_FILE_BYTES);
        invariant(sha256(data) === w.hash, "Source changed during import: " + w.path);
        try {
          checkDirectory(dirname(w.dest), true);
        } catch (error) {
          why = error instanceof Error ? error.message : String(error);
        }
        if (why === undefined) {
          writeAtomic(w.dest, data);
          written++;
          continue;
        }
      }
      // It changed after the plan was made: its new entry goes, and the old one stays.
      leftAlone.set(w.path, why);
      for (const [key, e] of byHash) if (e.path === w.path) byHash.delete(key);
      const kept = old.entries.find(e => e.path === w.path);
      if (kept) byHash.set("left alone:" + w.path, kept);
      const at = dataFiles.findIndex(d => d.path === w.path);
      if (at >= 0) dataFiles.splice(at, 1, ...old.data_files.filter(d => d.path === w.path));
    }
    const { counts, entries, json } = describe();
    writeAtomic(join(opts.out, "index.json"), json);
    writeAtomic(join(opts.out, "index.csv"), toCsv(entries));
    writeHistory(opts.out, [...paths].map(p => [p, planOf.has(p) && !leftAlone.has(p) ? [planOf.get(p)!] : ours(p)]));
    console.log(JSON.stringify(counts, null, 2));
    console.log(`Library: ${opts.out}`);
    console.log(`Files written or updated: ${written} of ${pendingWrites.length}`);
    reportLeftAlone();
    if (opts.itemIndex) {
      const result = await buildItemIndex({ library: opts.out, data: defaultData(opts.out), runner: null });
      (result.built ? console.log : console.warn)(result.message);
    }
  } finally {
    if (createdStaging) rmSync(createdStaging, { recursive: true, force: true });
  }
}

/** True when a fetched script body is a saved web page (a Cloudflare challenge, an error page)
 * instead of a script: a leading BOM and whitespace are ignored, case is not. */
export function looksLikeHtml(data: Uint8Array): boolean {
  const head = new TextDecoder("utf-8", { fatal: false }).decode(data.subarray(0, 512));
  const text = head.replace(/^\uFEFF/, "").trimStart().toLowerCase();
  return text.startsWith("<!doctype") || text.startsWith("<html");
}

function previousIndex(out: string): { entries: IndexEntry[]; data_files: DataFile[] } {
  const bytes = readOptional(join(out, "index.json"), MAX_INDEX_BYTES);
  if (bytes) {
    try {
      const index = JSON.parse(bytes.toString("utf8"));
      if (Array.isArray(index.entries)) return { entries: index.entries, data_files: index.data_files ?? [] };
    } catch {
      // A broken index gives no permission to overwrite existing files.
    }
  }
  return { entries: [], data_files: [] };
}

/**
 * What this importer wrote at each path, kept after a script leaves the index, so a file it wrote
 * itself is not taken for the owner's when that script comes back changed.
 */
const HISTORY_FILE = "import-history.json";

function readHistory(out: string): Map<string, string[]> {
  const bytes = readOptional(join(out, HISTORY_FILE), MAX_INDEX_BYTES);
  try {
    const files: unknown = bytes && JSON.parse(bytes.toString("utf8")).files;
    if (files && typeof files === "object") {
      return new Map(Object.entries(files).filter((e): e is [string, string[]] => Array.isArray(e[1]) && e[1].every(h => typeof h === "string")));
    }
  } catch {
    // As with a broken index: no permission to overwrite existing files.
  }
  return new Map();
}

function writeHistory(out: string, files: Array<[string, string[]]>): void {
  const sorted = files.map(([path, hashes]) => [path, [...new Set(hashes)]] as const).sort(([a], [b]) => (a < b ? -1 : 1));
  writeAtomic(join(out, HISTORY_FILE), JSON.stringify({ version: 1, files: Object.fromEntries(sorted) }, null, 1) + "\n");
}

export function previousEntries(out: string): Map<string, IndexEntry> {
  return new Map(previousIndex(out).entries.map(e => [e.id, e]));
}

/** The previous entry worth keeping for a refused download: its file is still on disk, inside the
 * library, and is not itself a saved web page. */
export function keptEntry(out: string, previous: IndexEntry | undefined): IndexEntry | undefined {
  if (!previous) return undefined;
  const abs = resolve(out, previous.path);
  if (!abs.startsWith(resolve(out) + sep) || !existsSync(abs)) return undefined;
  try {
    return looksLikeHtml(readLimited(abs, MAX_FILE_BYTES)) ? undefined : previous;
  } catch {
    return undefined; // a link, or too large: not a file this importer wrote
  }
}

if (import.meta.main) {
  main().catch((err) => {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  });
}
