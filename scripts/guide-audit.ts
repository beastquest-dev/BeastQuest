/** Shared preflight for the app bundle and the staged source export. */
import { readLimited } from "./safe-file.ts";
import { lstatSync, readlinkSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { LIMIT, MARKER, type Entry, type Pack, validate } from "./guide-format.ts";
import { parseCsv } from "./import-reference-data.ts";

const INSTALLED = join(homedir(), "Library", "Application Support", "BeastQuest", "guide-pack", "pack.json");
/** The game's own item table (import-reference-data.ts). It is reference data, never guide text. */
const ITEMS = join(homedir(), "Documents", "BeastQuest", "Data", "items.csv");

/** The player's item table goes with the installed pack. Any other pack brings its own, or excuses nothing. */
function itemsFor(packPath: string): string {
  return packPath === INSTALLED ? ITEMS : join(dirname(packPath), "items.csv");
}

function installed(path: string): Pack | undefined {
  const dir = lstatSync(dirname(path), { throwIfNoEntry: false });
  if (dir && !dir.isDirectory()) throw new Error("Invalid guide folder");
  const file = lstatSync(path, { throwIfNoEntry: false });
  if (!file) return;
  if (!file.isFile() || file.size > LIMIT || (file.mode & 0o077)) throw new Error("Invalid guide file");
  const pack = JSON.parse(readLimited(path, LIMIT).toString("utf8"));
  validate(pack);
  return pack;
}

/** The game's item names. Without the table nothing is excused, so the check is only stricter. */
function itemNames(path: string): Set<string> {
  if (!lstatSync(path, { throwIfNoEntry: false })) return new Set();
  const [header = [], ...rows] = parseCsv(readLimited(path).toString("utf8"));
  const column = header.map(h => h.replace(/^\uFEFF/, "").trim()).indexOf("name");
  if (column < 0) throw new Error("Invalid item table");
  return new Set(rows.map(r => r[column] ?? ""));
}

/** Short phrases are too common to search for, and a public item name on its own gives nothing away. */
function searchable(advice: string, publicNames: ReadonlySet<string>): boolean {
  return advice.length >= 10 && !publicNames.has(advice);
}

/** The pack numbers the parts of a long tip. Copied text does not carry that number. */
function unnumbered(e: Entry): string {
  return e.advice.replace(/^\(\d+\/\d+\) /, "");
}

type Leak = "marker" | "private term" | "advice";

export function guideScanner(pack?: Pack, publicNames: ReadonlySet<string> = new Set()) {
  const markers = [Buffer.from(MARKER), Buffer.from(MARKER, "utf16le")];
  const names = pack && new RegExp(pack.private_terms.map(t => RegExp.escape(t)).join("|"), "iu");
  // A prefix catches a copied passage even if the
  // citation was removed. Keep the scan independent of the number of items.
  const phrases = new Set(pack?.entries.map(unnumbered).filter(a => searchable(a, publicNames))
    .map(a => Array.from(a).slice(0, 64).join("")));
  const advice = phrases.size ? new RegExp([...phrases].map(s => RegExp.escape(s)).join("|"), "u") : undefined;

  return (bytes: Buffer): Leak | undefined => {
    // Raw bytes, including NULs, non-printing runs and odd offsets. Compressed
    // data inside a binary is out of scope. Overlap covers the longest term.
    if (markers.some(m => bytes.includes(m))) return "marker";
    if (!names) return;
    const step = 1024 * 1024;
    for (let i = 0; i < bytes.length; i += step) {
      const chunk = bytes.subarray(i, i + step + 1024);
      for (const text of [chunk.toString("utf8"), chunk.toString("utf16le"), chunk.subarray(1).toString("utf16le")]) {
        if (names.test(text)) return "private term";
        if (advice?.test(text)) return "advice";
      }
    }
  };
}

export interface GuideCheck {
  summary: string;
  hits: string[];
}

export function checkGuide(root: string, files: readonly string[], packPath = INSTALLED, itemsPath = itemsFor(packPath)): GuideCheck {
  const hits: string[] = [];
  try {
    const pack = installed(packPath);
    const scan = guideScanner(pack, pack ? itemNames(itemsPath) : undefined);
    const summary = pack ? "checked marker, private terms and advice" : "checked marker only, no pack, private terms were not checked";
    for (const rel of files) {
      const file = join(root, rel);
      const nameHit = scan(Buffer.from(rel));
      if (nameHit) {
        hits.push("[redacted path]: " + nameHit);
        continue;
      }
      const hit = scan(lstatSync(file).isSymbolicLink() ? readlinkSync(file, { encoding: "buffer" }) : readLimited(file));
      if (hit) hits.push(rel + ": " + hit);
    }
    return { summary, hits };
  } catch {
    // Never forward a parser or filesystem error that might contain private text.
    return { summary: "private guide check failed", hits: ["could not validate pack or scan files"] };
  }
}
