#!/usr/bin/env bun
/**
 * Copies the reference data the activity templates read (quests, items, monsters by map, drops
 * seen in community scripts, shops seen in them) into ~/Documents/BeastQuest/Data/.
 *
 * The data comes from the reference collection on the home server, never from the game server.
 * Safe to run again: each file is checked (header, quoting, row count) and replaced by rename
 * only when it passes; a file that fails leaves the old copy in place.
 *
 * Usage:
 *   bun scripts/import-reference-data.ts                    # fetch over ssh from BQ_REFERENCE_HOST
 *   bun scripts/import-reference-data.ts --source <dir>     # copy from a local folder
 *   options: --out <dir>  --host <ssh host>  --remote <path>  --dry-run
 */

import { captureLimited, checkDirectory, readLimited, writeAtomic } from "./safe-file.ts";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const FETCH_TIMEOUT_MS = 2 * 60 * 1000;
const MAX_BYTES = 32 * 1024 * 1024;

/** Each file the app reads, with the columns it needs and a floor on rows. */
const FILES: { name: string; columns: string[]; minRows: number }[] = [
  { name: "quests.csv", columns: ["quest_id", "name", "member", "level", "once", "requirements", "rewards"], minRows: 100 },
  { name: "items.csv", columns: ["item_id", "name", "type", "member", "ac", "temp"], minRows: 100 },
  { name: "monsters-by-map.csv", columns: ["map", "monster"], minRows: 50 },
  { name: "drops-from-scripts.csv", columns: ["map", "monster", "item_or_objective"], minRows: 50 },
  { name: "shops.csv", columns: ["shop_id", "maps", "items_seen", "example_source"], minRows: 10 },
];

interface Options {
  out: string;
  host: string;
  remote: string;
  source: string | null;
  dryRun: boolean;
}

function invariant(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

function parseArgs(argv: string[]): Options {
  const opts: Options = {
    out: join(homedir(), "Documents", "BeastQuest", "Data"),
    // No host is built in, so the source can be shared. Set BQ_REFERENCE_HOST (an ssh host)
    // or pass --host or --source.
    host: process.env.BQ_REFERENCE_HOST ?? "",
    remote: "/srv/workspace/aqw-reference/data",
    source: null,
    dryRun: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const next = () => {
      const v = argv[++i];
      invariant(v !== undefined && !v.startsWith("--"), `${a} needs a value`);
      return v;
    };
    switch (a) {
      case "--out": opts.out = resolve(next()); break;
      case "--host": opts.host = next(); break;
      case "--remote": opts.remote = next(); break;
      case "--source": opts.source = resolve(next()); break;
      case "--dry-run": opts.dryRun = true; break;
      default: throw new Error(`unknown option ${a}`);
    }
  }
  if (opts.source === null && opts.host === "") {
    throw new Error("no source: pass --source <dir>, or --host <ssh host> (or set BQ_REFERENCE_HOST)");
  }
  if (opts.source === null) {
    invariant(/^[A-Za-z0-9._@-]+$/.test(opts.host), `unsafe ssh host: ${opts.host}`);
  }
  invariant(/^[A-Za-z0-9._/-]+$/.test(opts.remote), `unsafe remote path: ${opts.remote}`);
  return opts;
}

/** Reads one remote file over ssh with a time limit. */
async function fetchRemote(opts: Options, name: string): Promise<Uint8Array> {
  return captureLimited(
    ["ssh", "-o", "ConnectTimeout=15", "-o", "BatchMode=yes", opts.host, `cat -- '${opts.remote}/${name}'`],
    MAX_BYTES, FETCH_TIMEOUT_MS,
  );
}

/** Splits CSV text into rows: commas, double-quoted fields, "" escapes. */
export function parseCsv(text: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quoted) {
      if (c === '"' && text[i + 1] === '"') { field += '"'; i++; }
      else if (c === '"') quoted = false;
      else field += c;
      continue;
    }
    if (c === '"' && field === "") quoted = true;
    else if (c === ",") { row.push(field); field = ""; }
    else if (c === "\r" && text[i + 1] === "\n") continue;
    else if (c === "\n") { row.push(field); rows.push(row); row = []; field = ""; }
    else field += c;
  }
  invariant(!quoted, "a quoted field never ends");
  if (field !== "" || row.length) { row.push(field); rows.push(row); }
  return rows;
}

/** Checks a file before it may replace the old copy. Returns its row count. */
function check(spec: (typeof FILES)[number], data: Uint8Array): number {
  invariant(data.byteLength > 0, `${spec.name} is empty`);
  invariant(data.byteLength <= MAX_BYTES, `${spec.name} is larger than ${MAX_BYTES} bytes`);
  const text = new TextDecoder("utf-8", { fatal: true }).decode(data);
  const rows = parseCsv(text);
  invariant(rows.length > 0, `${spec.name} has no header`);
  const header = rows[0].map((h) => h.trim().replace(/^\uFEFF/, ""));
  for (const col of spec.columns) invariant(header.includes(col), `${spec.name} has no "${col}" column`);
  const width = header.length;
  const bad = rows.slice(1).findIndex((r) => r.length !== width);
  invariant(bad < 0, `${spec.name} row ${bad + 2} has the wrong number of fields`);
  const count = rows.length - 1;
  invariant(count >= spec.minRows, `${spec.name} has only ${count} rows (expected at least ${spec.minRows})`);
  return count;
}

export async function importReferenceData(args: string[]): Promise<void> {
  const opts = parseArgs(args);
  const fetched: { name: string; data: Uint8Array; rows: number }[] = [];
  for (const spec of FILES) {
    const data = opts.source
      ? readLimited(join(opts.source, spec.name), MAX_BYTES)
      : await fetchRemote(opts, spec.name);
    fetched.push({ name: spec.name, data, rows: check(spec, data) });
  }
  for (const f of fetched) console.log(`${f.name}: ${f.rows} rows`);
  if (opts.dryRun) {
    console.log("Dry run: nothing written.");
    return;
  }
  checkDirectory(opts.out, true);
  for (const f of fetched) writeAtomic(join(opts.out, f.name), f.data);
  console.log(`Wrote ${fetched.length} files to ${opts.out}`);
}

if (import.meta.main) {
  importReferenceData(Bun.argv.slice(2)).catch((e) => {
    console.error(`import-reference-data: ${e instanceof Error ? e.message : String(e)}`);
    process.exit(1);
  });
}
