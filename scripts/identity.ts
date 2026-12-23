/**
 * What identifies the person or machine that builds a release, and a scanner that finds it.
 *
 * Used by scripts/audit-release.ts (on the built app) and scripts/export-source.ts (on the
 * exported source tree). Both fail when a hit remains; neither edits a file to hide one.
 *
 * Looked for, case-insensitively:
 *   - any "/Users/<name>/" or "/home/<name>/" path, whoever <name> is
 *   - the account name ($USER) and home folder ($HOME)
 *   - the macOS full name of the account (whole, and each word of 4 or more letters)
 *   - git user.name and user.email (repository and global), and the email's local part
 *   - the host name, ComputerName, LocalHostName and HostName, and the host name's first label
 *   - anything in BQ_EXTRA_IDENTIFIERS (comma separated), for names only the builder knows
 *     (a home server, a tailnet) that no command can discover
 * Values shorter than 4 characters would match ordinary words, so only their path forms
 * ("/<value>/") are looked for.
 */

import { createHash } from "node:crypto";
import { readLimited } from "./safe-file.ts";
import { ExpansionBudget, tarSize } from "./packed.ts";
import { homedir, hostname, userInfo } from "node:os";
import { basename, dirname } from "node:path";
import { crc32, inflateRawSync, inflateSync } from "node:zlib";
import { ZipReadError, looksLikeZip, readZip } from "./zip-read.ts";

export interface Identifier {
  /** Where the value came from ("$USER", "git user.email", ...); printed as evidence. */
  readonly source: string;
  readonly value: string;
}

export interface IdentityHit {
  readonly label: string;
  readonly what: string;
  readonly count: number;
  readonly context: string;
}

/** Any home-folder path, whoever it belongs to. */
export const HOME_PATH_RE = /\/(?:Users|home)\/([A-Za-z0-9._-]+)\//g;

/**
 * Folder names that third-party code uses as stand-ins in examples and tests
 * ("file:///home/user/game.swf"). They name nobody, so they are not hits, unless the builder's
 * own account really has one of these names.
 */
export const PLACEHOLDER_HOME_NAMES: readonly string[] = ["user", "username", "name", "dir", "example", "me"];

/** Shorter values would match ordinary words; only their path form is looked for. */
const MIN_WORD = 4;

function capture(cmd: readonly string[], cwd?: string): string | null {
  try {
    const p = Bun.spawnSync([...cmd], { cwd, stdout: "pipe", stderr: "pipe" });
    if (p.exitCode !== 0) return null;
    const out = p.stdout.toString().trim();
    return out.length > 0 ? out : null;
  } catch {
    return null;
  }
}

/** The identifiers of the machine and account running this process. */
export function builderIdentifiers(repoDir: string, env: Record<string, string | undefined> = process.env): Identifier[] {
  const found: Identifier[] = [];
  const add = (source: string, value: string | null | undefined): void => {
    if (value === null || value === undefined) return;
    const v = value.trim();
    if (v.length === 0) return;
    if (!found.some((f) => f.value.toLowerCase() === v.toLowerCase())) found.push({ source, value: v });
  };

  let account: string | undefined;
  try {
    account = userInfo().username;
  } catch {
    account = undefined;
  }
  add("$USER", env.USER ?? account);
  if (account !== undefined) add("account name", account);
  add("$HOME", env.HOME ?? homedir());

  const fullName = capture(["id", "-F"]);
  add("account full name", fullName);
  if (fullName !== null) {
    for (const word of fullName.split(/\s+/)) if (word.length >= MIN_WORD) add("account full name (word)", word);
  }

  for (const scope of [[], ["--global"]] as const) {
    const where = scope.length === 0 ? "git" : "git --global";
    add(`${where} user.name`, capture(["git", "config", ...scope, "--get", "user.name"], repoDir));
    const email = capture(["git", "config", ...scope, "--get", "user.email"], repoDir);
    add(`${where} user.email`, email);
    if (email !== null && email.includes("@")) add(`${where} user.email (local part)`, email.split("@")[0]);
  }

  const host = hostname();
  add("host name", host);
  add("host name (first label)", host.split(".")[0]);
  for (const key of ["ComputerName", "LocalHostName", "HostName"]) add(`scutil ${key}`, capture(["scutil", "--get", key]));

  for (const extra of (env.BQ_EXTRA_IDENTIFIERS ?? "").split(",")) add("BQ_EXTRA_IDENTIFIERS", extra);
  return found;
}

/** The literal strings to look for, lower case, with the reason for each. */
export function needlesFor(identifiers: readonly Identifier[]): Array<{ needle: string; what: string }> {
  const out: Array<{ needle: string; what: string }> = [];
  for (const id of identifiers) {
    const v = id.value.toLowerCase();
    const needle = v.length >= MIN_WORD || v.includes("/") ? v : `/${v}/`;
    if (!out.some((o) => o.needle === needle)) out.push({ needle, what: `${id.source} "${id.value}"` });
  }
  return out;
}

function contextAt(text: string, at: number): string {
  return text.slice(Math.max(0, at - 20), at + 60).replace(/[^\x20-\x7e]/g, ".");
}

/**
 * Every identity hit in one blob of text (bytes read as latin1). The text of a hit is not
 * repeated beyond a short context, so a report never spreads what it found further.
 */
export function scanForIdentity(label: string, text: string, identifiers: readonly Identifier[]): IdentityHit[] {
  const hits: IdentityHit[] = [];
  const lower = text.toLowerCase();
  const normalized = identifiers.some(i => /[^\x00-\x7f]/.test(i.value)) ? lower.normalize("NFC") : lower;
  for (const { needle, what } of needlesFor(identifiers)) {
    let count = 0;
    let first = -1;
    if (/\s/.test(needle)) {
      // A name of several words is also found run together or with other separators: "ann_drell".
      const words = needle.split(/\s+/).map((w) => w.replace(/[^\p{L}\p{N}]/gu, "\\$&"));
      for (const m of lower.matchAll(new RegExp(words.join("[^a-z0-9]{0,3}"), "g"))) {
        if (first < 0) first = m.index;
        count++;
      }
    } else for (let at = lower.indexOf(needle); at >= 0; at = lower.indexOf(needle, at + 1)) {
      if (first < 0) first = at;
      count++;
    }
    if (!count && /[^\x00-\x7f]/.test(needle)) {
      first = normalized.indexOf(needle.normalize("NFC"));
      if (first >= 0) count++;
    }
    if (count > 0) hits.push({ label, what, count, context: contextAt(text, first) });
  }
  const own = new Set(identifiers.map((i) => i.value.toLowerCase()));
  const placeholder = (name: string): boolean =>
    PLACEHOLDER_HOME_NAMES.includes(name.toLowerCase()) && !own.has(name.toLowerCase());
  HOME_PATH_RE.lastIndex = 0;
  let count = 0;
  let first = -1;
  for (let m = HOME_PATH_RE.exec(text); m !== null; m = HOME_PATH_RE.exec(text)) {
    if (placeholder(m[1]!)) continue;
    if (first < 0) first = m.index;
    count++;
  }
  if (count > 0) hits.push({ label, what: "a /Users/<name>/ or /home/<name>/ path", count, context: contextAt(text, first) });
  return hits;
}

export function formatHit(hit: IdentityHit): string {
  return `${hit.label}: ${hit.what} x${hit.count}, first: "${hit.context}"`;
}

/** Text chunks (tEXt, zTXt, iTXt) and EXIF of every PNG inside a file, such as the .icns icon. */
export function pngMetadata(bytes: Uint8Array, budget = new ExpansionBudget()): string[] {
  const out: string[] = [];
  const expand = (body: Uint8Array) => {
    const part = budget.inflate(inflateSync, body);
    if (part.used !== body.length) throw new PackedFileError("Unused PNG text bytes");
    return part.data;
  };
  const sig = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const latin1 = (b: Uint8Array): string => Buffer.from(b).toString("latin1");
  for (let start = 0; start + 8 <= bytes.length; start++) {
    if (!sig.every((v, i) => bytes[start + i] === v)) continue;
    let at = start + 8;
    while (at + 12 <= bytes.length) {
      const length = view.getUint32(at);
      const type = latin1(bytes.subarray(at + 4, at + 8));
      const data = bytes.subarray(at + 8, Math.min(bytes.length, at + 8 + length));
      if (type === "tEXt" || type === "eXIf") out.push(latin1(data));
      if (type === "zTXt" || type === "iTXt") {
        const nul = data.indexOf(0);
        if (nul < 0 || at + 12 + length > bytes.length) throw new PackedFileError("Invalid PNG text chunk");
        let body: Uint8Array;
        if (type === "zTXt") {
          if (data[nul + 1] !== 0) throw new PackedFileError("Unknown PNG compression");
          body = expand(data.subarray(nul + 2));
        } else {
          const flag = data[nul + 1];
          const lang = data.indexOf(0, nul + 3);
          const kw = lang >= 0 ? data.indexOf(0, lang + 1) : -1;
          if ((flag !== 0 && flag !== 1) || data[nul + 2] !== 0 || kw < 0) throw new PackedFileError("Invalid PNG international text");
          body = data.subarray(kw + 1);
          if (flag) body = expand(body);
        }
        out.push(latin1(data.subarray(0, nul)) + " " + latin1(body));
        const utf8 = Buffer.from(body).toString("utf8");
        if (/[^\x00-\x7f]/.test(utf8)) out.push(utf8);
      }
      if (type === "IEND" || length > bytes.length) break;
      at += 12 + length;
    }
    start = at;
  }
  return out;
}

/**
 * The runs of UTF-16 text (either byte order) in a file, one per line, as plain text. Between its
 * letters such text has zero bytes, so a plain search never finds a name in it.
 */
export function wideText(bytes: Uint8Array): string {
  if (!bytes.includes(0)) return "";
  // The last optional letter keeps big-endian text whole when a stray letter stands before it.
  const runs = Buffer.from(bytes).toString("latin1").match(/(?:[\x20-\x7e]\0){3,}[\x20-\x7e]?|(?:\0[\x20-\x7e]){4,}/g) ?? [];
  return runs.map((r) => r.replaceAll("\0", "")).join("\n");
}

/** Keep the byte search and the original ASCII runs. Decode Unicode at either alignment too. */
export function* decodedText(bytes: Uint8Array, identifiers: readonly Identifier[]): Generator<[string, string]> {
  yield ["UTF-16 text", wideText(bytes)];
  if (identifiers.some(id => /[^\x00-\x7f]/.test(id.value))) yield* unicodeText(bytes);
}

export function* unicodeText(bytes: Uint8Array): Generator<[string, string]> {
  yield ["UTF-8", Buffer.from(bytes.buffer, bytes.byteOffset, bytes.length).toString("utf8")];
  for (const encoding of ["utf-16le", "utf-16be"]) {
    const decoder = new TextDecoder(encoding);
    for (const start of [0, 1]) yield ["UTF-16 text", decoder.decode(bytes.subarray(start))];
  }
}

/** A packed file that can't be opened here, so nobody can say what is in it. */
export class PackedFileError extends Error {}

export interface Content {
  /** The file's own label, or "file:entry" for something inside it. */
  readonly label: string;
  readonly bytes: Uint8Array;
  /** What can be read as text (latin1). For a packed file, only its own records. */
  readonly text: string;
}

const MAX_NESTING = 8;
const latin1 = (b: Uint8Array): string => Buffer.from(b).toString("latin1");

/** Packed formats this code can't open, by their first bytes. */
const UNREADABLE: ReadonlyArray<readonly [string, string]> = [
  ["ZWS", "an LZMA-packed Flash file"],
  ["\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", "an old Office or Flash document"],
  ["7z\xbc\xaf\x27\x1c", "a 7z archive"],
  ["\xfd7zXZ\0", "an xz file"],
  ["\x28\xb5\x2f\xfd", "a zstd file"],
  ["\x04\x22\x4d\x18", "an lz4 file"],
  ["Rar!\x1a\x07", "a rar archive"],
];

/** How many bytes the header of the gzip member at the start of `bytes` takes, with any extra field, file name and comment. */
function gzipHeaderLength(bytes: Uint8Array): number {
  const flags = bytes[3] ?? 0;
  let at = 10;
  if ((flags & 4) !== 0) at += 2 + (bytes[at] ?? 0) + 256 * (bytes[at + 1] ?? 0);
  for (const flag of [8, 16]) if ((flags & flag) !== 0) at = bytes.indexOf(0, at) + 1 || bytes.length;
  if ((flags & 2) !== 0) at += 2;
  return Math.min(at, bytes.length);
}

const isGzip = (bytes: Uint8Array): boolean => bytes[0] === 0x1f && bytes[1] === 0x8b && bytes[2] === 8;

/** A gzip file holds one or more members, each with its own header; all headers, all data, and what follows the last one. */
function readGzip(bytes: Uint8Array, budget: ExpansionBudget): { headers: Uint8Array; data: Uint8Array; rest: Uint8Array } {
  const headers: Uint8Array[] = [];
  const data: Uint8Array[] = [];
  let rest = bytes;
  while (isGzip(rest)) {
    const start = gzipHeaderLength(rest);
    headers.push(rest.subarray(0, start));
    const part = budget.inflate(inflateRawSync, rest.subarray(start));
    const end = start + part.used;
    if (end + 8 > rest.length) throw new Error("a member is cut short");
    const trailer = new DataView(rest.buffer, rest.byteOffset + end, 8);
    if (trailer.getUint32(0, true) !== crc32(part.data) >>> 0 || trailer.getUint32(4, true) !== part.data.length >>> 0) throw new Error("a member does not match its checksum");
    data.push(part.data);
    rest = rest.subarray(end + 8);
  }
  return { headers: Buffer.concat(headers), data: Buffer.concat(data), rest };
}

/**
 * Everything a file holds: the file itself, and, however deeply nested, what is packed inside it
 * (zip, gzip, tar, raw deflate named .gz, and zlib-packed Flash). Throws PackedFileError or
 * ZipReadError for a packed file it can't open completely; the caller fails on that.
 */
export function contentsOf(label: string, bytes: Uint8Array, depth = 0, budget = new ExpansionBudget()): Content[] {
  if (depth > MAX_NESTING) throw new PackedFileError(`${label}: packed more than ${MAX_NESTING} times over`);
  const head = latin1(bytes.subarray(0, 16));
  const unpack = <T>(how: () => T): T => {
    try {
      return how();
    } catch (e) {
      throw new PackedFileError(`${label}: does not unpack (${e instanceof Error ? e.message : String(e)})`);
    }
  };
  const inside = (name: string, data: Uint8Array): Content[] => (data.length === 0 ? [] : contentsOf(`${label}:${name}`, data, depth + 1, budget));
  /** One packed stream after `from` bytes of header, and anything hidden behind its end. */
  const stream = (inflate: typeof inflateRawSync, from: number): Content[] => {
    const { data, used } = unpack(() => budget.inflate(inflate, bytes.subarray(from)));
    return [...inside("unpacked", data), ...inside("after the end", bytes.subarray(from + used))];
  };

  // An empty zip is its end record alone.
  if (bytes.length === 22 && head.startsWith("PK\x05\x06") && bytes.subarray(4).every((b) => b === 0)) return [{ label, bytes, text: "" }];
  if (looksLikeZip(bytes) || /\.(zip|jar)$/i.test(label)) {
    const zip = readZip(bytes, budget);
    // Keep the combined record search as well as the bytes at each original boundary.
    const records = zip.ranges.map((range, i) => ({ label, bytes: range, text: i === 0 ? zip.metadata : "" }));
    return [...records, ...zip.entries.flatMap((z) => inside(z.name, z.data))];
  }
  if (isGzip(bytes)) {
    const { headers, data, rest } = unpack(() => readGzip(bytes, budget));
    return [{ label, bytes: headers, text: latin1(headers) }, ...inside("unpacked", data), ...inside("after the end", rest)];
  }
  if (/\.gz$/i.test(label)) return stream(inflateRawSync, 0);
  if (head.startsWith("CWS")) return stream(inflateSync, 8);
  const what = UNREADABLE.find(([magic]) => head.startsWith(magic))?.[1] ?? (/^BZh[1-9]1AY&SY/.test(head) ? "a bzip2 file" : undefined);
  if (what !== undefined) throw new PackedFileError(`${label}: ${what}, which can't be opened here`);

  const whole: Content = { label, bytes, text: latin1(bytes) };
  if (latin1(bytes.subarray(257, 262)) !== "ustar") return [whole];
  // A tar holds its files as they are, so the text above covers them, except the packed ones.
  const members: Content[] = [];
  for (let at = 0; at + 512 <= bytes.length && bytes[at] !== 0; ) {
    const name = latin1(bytes.subarray(at, at + 100)).split("\0")[0]!;
    const size = unpack(() => tarSize(bytes.subarray(at, at + 512)));
    const next = at + 512 + Math.ceil(size / 512) * 512;
    if (next <= at || next > bytes.length) throw new PackedFileError(`${label}: a tar entry runs past its end`);
    unpack(() => budget.reserve(size));
    if (size > 0) members.push(...inside(name, bytes.subarray(at + 512, at + 512 + size)));
    at = next;
  }
  return [whole, ...members];
}

/**
 * Fixed public data inside a file, left out of the text scans (names here and in
 * personal-details.ts; names, hosts and API names in audit-release.ts) only where its bytes match
 * the sha256 exactly; anything around it is still scanned.
 */
export const KNOWN_DATA_BLOCKS: ReadonlyArray<{ name: string; prefix: string; length: number; sha256: string }> = [
  {
    // English words and web text (its words include common first and last names). The same
    // bytes are in every Brotli build; this hash was checked against two separate builds.
    name: "Brotli's built-in dictionary (RFC 7932, Appendix A)",
    prefix: "timedownlifeleftback",
    length: 122784,
    sha256: "20e42eb1b511c21806d4d227d07e5dd06877d8ce7b3a817f378f313653f35c70",
  },
];

/** The bytes with every KNOWN_DATA_BLOCKS match zeroed, and the names of what was matched. */
export function maskKnownData(bytes: Uint8Array): { bytes: Uint8Array; masked: string[] } {
  let out = bytes;
  const masked: string[] = [];
  for (const block of KNOWN_DATA_BLOCKS) {
    const needle = Buffer.from(block.prefix, "latin1");
    let from = 0;
    for (;;) {
      const at = Buffer.from(out.buffer, out.byteOffset, out.byteLength).indexOf(needle, from);
      if (at < 0 || at + block.length > out.length) break;
      const region = out.subarray(at, at + block.length);
      if (createHash("sha256").update(region).digest("hex") === block.sha256) {
        if (out === bytes) out = new Uint8Array(bytes);
        out.fill(0, at, at + block.length);
        masked.push(`${block.name} at byte ${at}`);
      }
      from = at + 1;
    }
  }
  return { bytes: out, masked };
}

/**
 * One blob's hits, KNOWN_DATA_BLOCKS left out: its contents read as latin1 and as UTF-16, then the
 * text and EXIF of any PNG inside.
 */
function scanContent(label: string, whole: Uint8Array, identifiers: readonly Identifier[], budget: ExpansionBudget): IdentityHit[] {
  const { bytes } = maskKnownData(whole);
  const hits = scanForIdentity(label, Buffer.from(bytes).toString("latin1"), identifiers);
  for (const [encoding, text] of decodedText(bytes, identifiers)) hits.push(...scanForIdentity(`${label} (${encoding})`, text, identifiers));
  const meta = pngMetadata(bytes, budget);
  if (meta.length > 0) hits.push(...scanForIdentity(`${label} (image metadata)`, meta.join("\n"), identifiers));
  return hits;
}

/**
 * Every hit in one file named `label`. A zip (by its first bytes, or a name ending in .zip) is
 * scanned as what it holds: each entry's name and uncompressed content, and the zip's own
 * uncompressed records (headers, central directory, extra fields, comments). Its compressed
 * bytes are never read as text, since by chance they can spell anything. A zip that can't be
 * read completely throws ZipReadError; the caller fails on it. Any other file is scanned whole.
 */
export function scanFileBytes(label: string, bytes: Uint8Array, identifiers: readonly Identifier[], budget = new ExpansionBudget()): IdentityHit[] {
  const hits = scanForIdentity(`${label} (name)`, label, identifiers);
  if (!looksLikeZip(bytes) && !label.toLowerCase().endsWith(".zip")) return [...hits, ...scanContent(label, bytes, identifiers, budget)];
  const zip = readZip(bytes, budget);
  hits.push(...scanForIdentity(`${label} (zip records)`, zip.metadata, identifiers));
  for (const range of zip.ranges) {
    for (const [encoding, text] of decodedText(range, identifiers)) {
      hits.push(...scanForIdentity(`${label} (zip records, ${encoding})`, text, identifiers));
    }
  }
  for (const entry of zip.entries) {
    const at = `${label}:${entry.name}`;
    hits.push(...scanForIdentity(`${at} (name)`, entry.name, identifiers));
    hits.push(...scanContent(at, entry.data, identifiers, budget));
  }
  return hits;
}

/**
 * `bun scripts/identity.ts <file>...` scans the named files (contents, names and PNG text; a zip
 * by what it holds) and exits 1 on any hit or any zip it cannot read completely. The release
 * build runs it on what it writes next to the app.
 */
function main(argv: readonly string[]): number {
  if (argv.length === 0) {
    console.error("usage: bun scripts/identity.ts <file>...");
    return 2;
  }
  const identifiers = builderIdentifiers(dirname(import.meta.path));
  const hits: string[] = [];
  const unreadable: string[] = [];
  const budget = new ExpansionBudget();
  for (const file of argv) {
    const label = basename(file);
    try {
      for (const h of scanFileBytes(label, readLimited(file), identifiers, budget)) hits.push(formatHit(h));
    } catch (e) {
      if (!(e instanceof ZipReadError)) throw e;
      unreadable.push(`${label}: cannot be read completely as a zip, so it was not checked: ${e.message}`);
    }
  }
  if (hits.length > 0 || unreadable.length > 0) {
    console.error(`builder-identity: ${hits.length} hit(s), ${unreadable.length} unreadable file(s)`);
    for (const h of [...unreadable, ...hits]) console.error(`    ${h}`);
    return 1;
  }
  console.log(`builder-identity: none found in ${argv.length} file(s)`);
  return 0;
}

if (import.meta.main) process.exit(main(Bun.argv.slice(2)));
