#!/usr/bin/env bun
/**
 * Builds the item index of the BeastQuest Scripts library: `item-index.json` (version 1) and
 * `item-index.csv` beside `index.json`. The app's search reads it to find scripts by the items
 * they farm, and to warn about quantities above an item's max stack.
 *
 * Two builders write the same file, and neither runs a script:
 * - BeastQuest itself (a lexical pass in Rust, no .NET): when it opens a library that has no item
 *   index, or one older than index.json, and after every library update.
 * - This script, through the C# helper (`skua-runner --index`): it reads every runnable script in
 *   `skua-cs/auqw__Scripts` with Roslyn, inside its own sandbox, and also follows calls one hop
 *   into included helpers. BeastQuest keeps its rows for every file that has not changed.
 * The reference tables in the Data folder (quests.csv, items.csv, shops.csv) name quest rewards,
 * item ids and merge shop stock; without them the index is smaller but still built.
 *
 * `import-script-library.ts` runs this after every import. Run it by hand to rebuild the index
 * for an existing library (after building the helper).
 *
 * An index built with the reference tables is never replaced by one built with fewer: the build
 * stops and says how to give it the Data folder, unless --allow-fewer-tables is passed.
 *
 * Usage:
 *   bun scripts/build-item-index.ts
 *   options: --library <dir>  --data <dir>  --runner <skua-runner.dll>  --allow-fewer-tables
 *
 * Needs .NET and the helper built (cd skua-runner && dotnet build). Writes only the two index
 * files into the library and its own temporary folder, which it removes.
 */

import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { parseCsv } from "./import-reference-data.ts";
import { MAX_INDEX_BYTES, readLimited, readOptional, writeAtomic } from "./safe-file.ts";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";

export const ITEM_INDEX_VERSION = 1;
export const ITEM_INDEX_FILE = "item-index.json";
export const ITEM_INDEX_CSV = "item-index.csv";
/** The C# scripts folder inside the library, as the importer lays it out. */
export const SKUA_SCRIPTS = join("skua-cs", "auqw__Scripts");
const TIMEOUT_MS = 10 * 60 * 1000;

export interface ItemIndexOptions {
  /** The library folder (holds index.json). */
  library: string;
  /** The reference Data folder, or null to build without the tables. */
  data: string | null;
  /** skua-runner.dll, or null for the one built in this repo. */
  runner: string | null;
  /** The dotnet program, or null for the one on PATH. */
  dotnet?: string | null;
  /** Replace an index built with reference tables by one built with fewer. Off by default. */
  allowFewerTables?: boolean;
}

/** Which reference tables an index was built with, as item-index.json records it. */
export interface TablesUsed {
  quests: boolean;
  items: boolean;
  shops: boolean;
}

/** The tables recorded in an item-index.json text; none when it is unreadable or says nothing. */
export function tablesOf(jsonText: string | null): TablesUsed {
  const none = { quests: false, items: false, shops: false };
  if (jsonText === null) return none;
  try {
    const t = (JSON.parse(jsonText) as { tables?: Partial<TablesUsed> }).tables ?? {};
    return { quests: t.quests === true, items: t.items === true, shops: t.shops === true };
  } catch {
    return none;
  }
}

/** The tables `before` had that `after` lacks. */
export function tablesLost(before: TablesUsed, after: TablesUsed): string[] {
  return (["quests", "items", "shops"] as const).filter((k) => before[k] && !after[k]);
}

/**
 * One CSV cell for the library's exports. Names and titles come from community scripts, so a cell
 * a spreadsheet would read as a formula (starting with =, +, -, @, a tab or a carriage return,
 * even after spaces or invisible characters) is written as text with a leading '. Cells with a
 * comma, quote, line break or alternate field separator are protected too.
 */
export function csvCell(v: string, exporting = false): string {
  const lead = v.replace(/^[ \u00AD\u061C\u180E\u200B-\u200F\u202A-\u202E\u2060-\u206F\uFEFF]+/, "");
  const formula = /^[\t\r]/.test(v) || /^[=+\-@\t\r]/.test(lead);
  // A quote may be mid-column when the spreadsheet uses another separator.
  const safe = v.replace(/[;\t](?=[\p{Z}\p{Cf}]*[=+@\-])/gu, (sep, i) =>
    !exporting && i === 0 && sep === "\t" ? sep : sep + "'");
  const text = formula ? "'" + safe : safe;
  return /[",;\r\n]/.test(text) || v.slice(exporting ? 0 : 1).includes("\t") ? '"' + text.split('"').join('""') + '"' : text;
}

/** The helper sends comma-separated rows. Protect alternate separators at publication too. */
function protectItemCsv(csv: string): string {
  if (!/[;\t]/.test(csv)) return csv;
  return parseCsv(csv).map(row => row.map(value => csvCell(value, true)).join(",")).join("\r\n") + "\r\n";
}

export interface ItemIndexResult {
  built: boolean;
  /** Plain words: the indexer's summary, or why nothing was built. */
  message: string;
}

/** The helper built in this repo: Release first, then Debug. */
export function defaultRunner(repoRoot = resolve(import.meta.dir, "..")): string | null {
  for (const config of ["Release", "Debug"]) {
    const dll = join(repoRoot, "skua-runner", "src", "SkuaRunner", "bin", config, "net11.0", "skua-runner.dll");
    if (existsSync(dll)) return dll;
  }
  return null;
}

/** The Data folder beside the library (`~/Documents/BeastQuest/Data`), when it exists. */
export function defaultData(library: string): string | null {
  const data = resolve(library, "..", "Data");
  return existsSync(data) ? data : null;
}

/** The helper's argv for one index build into `out`. */
export function indexCommand(dotnet: string, runner: string, scriptsRoot: string, out: string, data: string | null): string[] {
  return [dotnet, runner, "--index", scriptsRoot, "--out", out, ...(data ? ["--data", data] : [])];
}

/**
 * Builds the index into a temporary folder, checks it, then puts both files into the library.
 * When anything is missing or fails, the library's current index files are left as they were.
 */
export async function buildItemIndex(o: ItemIndexOptions): Promise<ItemIndexResult> {
  const scriptsRoot = join(o.library, SKUA_SCRIPTS);
  if (!existsSync(scriptsRoot)) {
    return { built: false, message: `Item index not built: no C# scripts at ${scriptsRoot}.` };
  }
  const runner = o.runner ?? defaultRunner();
  if (!runner || !existsSync(runner)) {
    return {
      built: false,
      message:
        "Item index not built here: the C# helper is not built (cd skua-runner && dotnet build). BeastQuest builds it itself, without .NET, the next time it opens the library.",
    };
  }
  const dotnet = o.dotnet ?? Bun.which("dotnet");
  if (!dotnet) {
    return {
      built: false,
      message: "Item index not built here: .NET (dotnet) is not installed. BeastQuest builds it itself, without .NET, the next time it opens the library.",
    };
  }
  const staging = mkdtempSync(join(tmpdir(), "beastquest-item-index-"));
  try {
    const proc = Bun.spawn(indexCommand(dotnet, runner, scriptsRoot, staging, o.data), {
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, DOTNET_CLI_TELEMETRY_OPTOUT: "1" },
    });
    const timer = setTimeout(() => proc.kill(), TIMEOUT_MS);
    const [code, out, err] = await Promise.all([proc.exited, new Response(proc.stdout).text(), new Response(proc.stderr).text()]);
    clearTimeout(timer);
    if (code !== 0) {
      const why = err.trim().split("\n").slice(-3).join(" ").slice(0, 400);
      return { built: false, message: `Item index not built: the helper exited with ${code}. ${why}`.trim() };
    }
    const jsonText = readLimited(join(staging, ITEM_INDEX_FILE), MAX_INDEX_BYTES).toString("utf8");
    const parsed = JSON.parse(jsonText) as { version?: unknown; scripts?: unknown };
    if (parsed.version !== ITEM_INDEX_VERSION || !Array.isArray(parsed.scripts)) {
      return { built: false, message: `Item index not built: the helper wrote version ${String(parsed.version)}, not ${ITEM_INDEX_VERSION}.` };
    }
    const csvText = protectItemCsv(readLimited(join(staging, ITEM_INDEX_CSV), MAX_INDEX_BYTES).toString("utf8"));
    const current = join(o.library, ITEM_INDEX_FILE);
    const lost = tablesLost(tablesOf(readOptional(current, MAX_INDEX_BYTES)?.toString("utf8") ?? null), tablesOf(jsonText));
    if (lost.length > 0 && !o.allowFewerTables) {
      return {
        built: false,
        message:
          `Item index not replaced: the current one was built with the ${lost.join(", ")} table${lost.length > 1 ? "s" : ""} and this build had ${o.data ? "fewer" : "no Data folder"}. ` +
          "Pass --data <the Data folder>, or --allow-fewer-tables to replace it anyway.",
      };
    }
    writeAtomic(join(o.library, ITEM_INDEX_FILE), jsonText);
    writeAtomic(join(o.library, ITEM_INDEX_CSV), csvText);
    const summary = out.split("\n").find((l) => l.startsWith("item index:")) ?? "item index built";
    return { built: true, message: summary };
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

function parseArgs(argv: string[]): ItemIndexOptions {
  let library = join(homedir(), "Documents", "BeastQuest", "Scripts");
  let data: string | null | undefined;
  let runner: string | null = null;
  let allowFewerTables = false;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const value = (): string => {
      const v = argv[++i];
      if (v === undefined || v.startsWith("--")) throw new Error(`${arg} needs a value`);
      return v;
    };
    switch (arg) {
      case "--library": library = resolve(value()); break;
      case "--data": data = resolve(value()); break;
      case "--runner": runner = resolve(value()); break;
      case "--allow-fewer-tables": allowFewerTables = true; break;
      case "--help":
      case "-h":
        console.log(readLimited(import.meta.path, MAX_INDEX_BYTES).toString("utf8").split("*/")[0]);
        process.exit(0);
      default:
        throw new Error(`unknown option: ${arg}`);
    }
  }
  return { library, data: data === undefined ? defaultData(library) : data, runner, allowFewerTables };
}

if (import.meta.main) {
  try {
    const result = await buildItemIndex(parseArgs(process.argv.slice(2)));
    console.log(result.message);
    process.exit(result.built ? 0 : 1);
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}
