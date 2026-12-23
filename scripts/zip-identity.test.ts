/**
 * Tests for the zip-aware identity scan (scripts/identity.ts scanFileBytes, scripts/zip-read.ts).
 * Every identifier here is made up. Run with: bun test scripts/zip-identity.test.ts
 */

import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { crc32, deflateRawSync, deflateSync, gzipSync } from "node:zlib";
import { brotliDictionary } from "./brotli-dictionary.fixture.ts";
import { contentsOf, type Identifier, pngMetadata, scanFileBytes, wideText, scanForIdentity } from "./identity.ts";
import { ExpansionBudget } from "./packed.ts";
import { ZipReadError, readZip } from "./zip-read.ts";

const FAKE: readonly Identifier[] = [{ source: "test name", value: "Quorvexian" }];

interface Spec {
  readonly name: string;
  readonly data: Uint8Array | string;
  readonly method?: 0 | 8;
  readonly flags?: number;
}

/** A minimal zip writer, so each test controls every byte the reader sees. */
function makeZip(specs: readonly Spec[], comment = ""): Uint8Array {
  const locals: Buffer[] = [];
  const centrals: Buffer[] = [];
  let offset = 0;
  for (const s of specs) {
    const data = Buffer.from(typeof s.data === "string" ? Buffer.from(s.data, "latin1") : s.data);
    const method = s.method ?? 8;
    const body = method === 8 ? deflateRawSync(data) : data;
    const name = Buffer.from(s.name, "latin1");
    const crc = crc32(data) >>> 0;
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(s.flags ?? 0, 6);
    local.writeUInt16LE(method, 8);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(name.length, 26);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(s.flags ?? 0, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(name.length, 28);
    central.writeUInt32LE(offset, 42);
    locals.push(local, name, body);
    centrals.push(central, name);
    offset += local.length + name.length + body.length;
  }
  const cd = Buffer.concat(centrals);
  const c = Buffer.from(comment, "latin1");
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(specs.length, 8);
  end.writeUInt16LE(specs.length, 10);
  end.writeUInt32LE(cd.length, 12);
  end.writeUInt32LE(offset, 16);
  end.writeUInt16LE(c.length, 20);
  return new Uint8Array(Buffer.concat([...locals, cd, end, c]));
}

/** A tiny PNG with a tEXt chunk. */
function pngWithText(text: string): Uint8Array {
  const chunk = (type: string, data: Buffer): Buffer => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const td = Buffer.concat([Buffer.from(type, "latin1"), data]);
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(td) >>> 0);
    return Buffer.concat([len, td, crc]);
  };
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  return new Uint8Array(Buffer.concat([sig, chunk("tEXt", Buffer.from(`Author\0${text}`, "latin1")), chunk("IEND", Buffer.alloc(0))]));
}

const clean = "an ordinary file with nothing personal in it\n".repeat(50);
const hitsIn = (bytes: Uint8Array, label = "Test.zip"): string[] => scanFileBytes(label, bytes, FAKE).map((h) => h.label);
const refusal = (bytes: Uint8Array): string => {
  try {
    readZip(bytes);
  } catch (e) {
    if (e instanceof ZipReadError) return e.message;
    throw e;
  }
  return "";
};

describe("zip-aware identity scan", () => {
  test("a clean zip passes", () => {
    expect(hitsIn(makeZip([{ name: "app/readme.txt", data: clean }], "release zip"))).toEqual([]);
  });

  test("an identifier in a stored entry fails", () => {
    expect(hitsIn(makeZip([{ name: "a.txt", data: clean }, { name: "b.txt", data: `${clean}built by quorvexian`, method: 0 }]))).toEqual([
      "Test.zip:b.txt",
    ]);
  });

  test("an identifier in a deflated entry fails, though the zip's bytes don't show it", () => {
    const zip = makeZip([{ name: "b.txt", data: `${clean}notes from quorvexian`, method: 8 }]);
    expect(Buffer.from(zip).toString("latin1").toLowerCase()).not.toContain("quorvexian");
    const labels = hitsIn(zip);
    expect(labels).toContain("Test.zip:b.txt");
  });

  test("an identifier in an entry name fails, stored or deflated", () => {
    for (const method of [0, 8] as const) {
      expect(hitsIn(makeZip([{ name: "Quorvexian-notes/x.txt", data: clean, method }]))).toContain("Test.zip:Quorvexian-notes/x.txt (name)");
    }
  });

  test("an identifier in the zip comment fails", () => {
    expect(hitsIn(makeZip([{ name: "a.txt", data: clean }], "packed by Quorvexian"))).toEqual(["Test.zip (zip records)"]);
  });

  test("PNG text inside a deflated entry is checked", () => {
    expect(hitsIn(makeZip([{ name: "icon.png", data: pngWithText("Quorvexian"), method: 8 }]))).toContain("Test.zip:icon.png (image metadata)");
  });

  test("compressed bytes that happen to spell an identifier pass when the contents don't", () => {
    // Pick the identifier from the compressed bytes themselves, as chance did in a release zip.
    let seed = 7;
    const random = (): number => (seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
    const words = ["alpha", "bravo", "delta", "kilo", "lima", "oscar", "tango", "zulu"];
    const content = Array.from({ length: 4000 }, () => words[Math.floor(random() * words.length)]).join(" ");
    const compressed = Buffer.from(deflateRawSync(Buffer.from(content))).toString("latin1");
    let chance = "";
    for (let at = 0; at + 5 <= compressed.length && chance === ""; at++) {
      const piece = compressed.slice(at, at + 5);
      if (/^[a-z]{5}$/i.test(piece) && !content.toLowerCase().includes(piece.toLowerCase())) chance = piece;
    }
    expect(chance).not.toBe("");
    const ids: Identifier[] = [{ source: "chance", value: chance }];
    const zip = makeZip([{ name: "MacOS/beastquest", data: content, method: 8 }]);
    // The old scan (the whole zip read as text) fails on it ...
    expect(scanForIdentity("Test.zip", Buffer.from(zip).toString("latin1"), ids).length).toBeGreaterThan(0);
    // ... the zip-aware scan does not.
    expect(scanFileBytes("Test.zip", zip, ids)).toEqual([]);
  });

  test("a zip made by the zip tool is read entry by entry", () => {
    const dir = mkdtempSync(join(tmpdir(), "bq-zip-test-"));
    try {
      mkdirSync(join(dir, "App.app", "Contents"), { recursive: true });
      writeFileSync(join(dir, "App.app", "Contents", "clean.txt"), clean);
      writeFileSync(join(dir, "App.app", "Contents", "build.txt"), `${clean}signed quorvexian`);
      const p = Bun.spawnSync(["zip", "-q", "-r", "-X", "-y", "out.zip", "App.app"], { cwd: dir });
      expect(p.exitCode).toBe(0);
      const zip = new Uint8Array(readFileSync(join(dir, "out.zip")));
      expect(readZip(zip).entries.map((e) => e.name).sort()).toEqual(["App.app/", "App.app/Contents/", "App.app/Contents/build.txt", "App.app/Contents/clean.txt"]);
      expect(hitsIn(zip, "out.zip")).toContain("out.zip:App.app/Contents/build.txt");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("a name inside Brotli's dictionary passes, but one beside it or in a changed copy fails", () => {
    const block = brotliDictionary();
    // "leftback" stands for a common name the dictionary's words happen to hold.
    const ids: Identifier[] = [...FAKE, { source: "common word", value: "leftback" }];
    const at = "Test.zip:libbrotlicommon.1.dylib";
    const labels = (...parts: (Buffer | string)[]): string[] =>
      scanFileBytes("Test.zip", makeZip([{ name: "libbrotlicommon.1.dylib", data: Buffer.concat(parts.map((p) => Buffer.from(p as string))) }]), ids).map((h) => h.label);
    expect(labels("code ", block, " more code")).toEqual([]);
    expect(labels("Quorvexian", block, "code")).toEqual([at]);
    expect(labels("code", block, "Quorvexian")).toEqual([at]);
    expect(labels("code", block, "leftback")).toEqual([at]);
    expect(labels("code", block, Buffer.from("leftback", "utf16le"))).toEqual([`${at} (UTF-16 text)`]);
    const changed = Buffer.from(block);
    changed[60000] = changed[60000]! ^ 1;
    expect(labels("code", changed, "code")).toEqual([at]);
  });

  test("a file named .zip that isn't one is refused, not scanned as text", () => {
    expect(() => scanFileBytes("Test.zip", new Uint8Array(Buffer.from(clean)), FAKE)).toThrow(ZipReadError);
  });
});

describe("archive scan limits", () => {
  test("zip metadata keeps its own wide text bytes", () => {
    const comment = Buffer.from("Quorvexian", "utf16le").swap16().toString("latin1");
    const zip = makeZip([{ name: "clean", data: "ok" }], comment);
    expect(hitsIn(zip).join(" ")).toContain("zip records");
    expect(contentsOf("note.zip", zip).some(c => wideText(c.bytes).includes("Quorvexian"))).toBe(true);
  });

  test("builder identifiers match normalized UTF-8 and both UTF-16 orders", () => {
    const value = "Quörvéxian";
    const nfd = value.normalize("NFD");
    const le = Buffer.from(nfd, "utf16le");
    for (const body of [Buffer.from(nfd), le, Buffer.from(le).swap16()]) {
      const bytes = Buffer.concat([Buffer.from([1]), body]);
      expect(scanFileBytes("code", bytes, [{ source: "name", value }]).length).toBeGreaterThan(0);
    }
  });

  test("tar sizes must be complete unsigned octal fields", () => {
    for (const size of ["-1", "+1", "08", "1x", "1\0" + "2", "77777777777"]) {
      const tar = Buffer.alloc(1024);
      tar.write("entry");
      tar.write(size, 124);
      tar.write("ustar", 257);
      expect(() => contentsOf("a.tar", tar)).toThrow();
    }
  });

  test("gzip members and PNG text share byte and member limits", () => {
    const gzip = gzipSync("some data");
    const both = Buffer.concat([gzip, gzip]);
    expect(() => contentsOf("a.gz", both, 0, new ExpansionBudget(12))).toThrow();
    expect(() => contentsOf("a.gz", both, 0, new ExpansionBudget(128, 1))).toThrow();
    const chunk = Buffer.concat([Buffer.from("name\0\0"), deflateSync("some data")]);
    const header = Buffer.from("89504e470d0a1a0a000000007a545874", "hex");
    header.writeUInt32BE(chunk.length, 8);
    const png = Buffer.concat([header, chunk, Buffer.alloc(4)]);
    expect(() => pngMetadata(png, new ExpansionBudget(8))).toThrow();
    expect(pngMetadata(png)).toContain("name some data");
  });

  test("zip entries spend one allowance across nesting levels", () => {
    const inner = makeZip([{ name: "a", data: "12345" }, { name: "b", data: "67890" }]);
    const outer = makeZip([{ name: "inside.zip", data: inner }]);
    expect(() => readZip(inner, new ExpansionBudget(9))).toThrow(ZipReadError);
    expect(() => contentsOf("a.zip", outer, 0, new ExpansionBudget(inner.length + 9))).toThrow();
    expect(() => contentsOf("a.zip", outer, 0, new ExpansionBudget(inner.length + 10))).not.toThrow();
    const forged = Buffer.from(inner);
    forged.writeUInt32LE(0xfffffffe, forged.indexOf(Buffer.from("504b0102", "hex")) + 24);
    expect(refusal(forged)).toContain("limit");
  });

  test("overlapping zip records fail before any entry expands", () => {
    const entry = { name: "file", data: "data" };
    const bytes = Buffer.from(makeZip([entry, entry]));
    const marker = Buffer.from("504b0102", "hex");
    const second = bytes.indexOf(marker, bytes.indexOf(marker) + 4);
    bytes.writeUInt32LE(0, second + 42);
    expect(() => readZip(bytes, new ExpansionBudget(0))).toThrow("overlap");
  });

  test("zip deflate must consume the entire recorded range", () => {
    const bytes = Buffer.from(makeZip([{ name: "a", data: clean }]));
    const cd = bytes.indexOf(Buffer.from("504b0102", "hex"));
    const size = bytes.readUInt32LE(18) + 1;
    bytes.writeUInt32LE(size, 18);
    bytes.writeUInt32LE(size, cd + 20);
    bytes.writeUInt32LE(cd + 1, bytes.length - 6);
    const padded = Buffer.concat([bytes.subarray(0, cd), Buffer.alloc(1), bytes.subarray(cd)]);
    expect(refusal(padded)).toContain("unused deflate bytes");
  });
});

describe("zip reader fails closed", () => {
  const good = (): Uint8Array => makeZip([{ name: "a.txt", data: clean }, { name: "b.txt", data: clean, method: 0 }]);

  test("a truncated zip", () => {
    const z = good();
    expect(refusal(z.subarray(0, z.length - 30))).toContain("no end-of-central-directory record");
  });

  test("an encrypted entry", () => {
    expect(refusal(makeZip([{ name: "secret.txt", data: clean, flags: 1 }]))).toContain("encrypted entries cannot be checked");
  });

  test("an unknown compression method", () => {
    const z = good();
    const v = new DataView(z.buffer, z.byteOffset, z.byteLength);
    v.setUint16(8, 12, true); // local header of a.txt
    const cd = v.getUint32(z.length - 22 + 16, true);
    v.setUint16(cd + 10, 12, true); // its central entry
    expect(refusal(z)).toContain("compression method 12 is not supported");
  });

  test("contents that don't match the recorded CRC", () => {
    const z = good();
    const at = Buffer.from(z).indexOf(Buffer.from(clean.slice(0, 20)), 30); // b.txt is stored
    z[at] = z[at]! ^ 0x20;
    expect(refusal(z)).toContain("CRC-32 does not match");
  });

  test("a local header that names a different file", () => {
    const z = good();
    z[30] = "z".charCodeAt(0); // first byte of a.txt's local name
    expect(refusal(z)).toContain("the local header names a different file");
  });

  test("a ZIP64 zip", () => {
    const z = good();
    const v = new DataView(z.buffer, z.byteOffset, z.byteLength);
    v.setUint32(z.length - 22 + 16, 0xffffffff, true);
    expect(refusal(z)).toContain("ZIP64");
  });

  test("the identity scan reports an unreadable zip instead of passing it", () => {
    const z = good();
    expect(() => scanFileBytes("Test.zip", z.subarray(0, z.length - 30), FAKE)).toThrow(ZipReadError);
    const dir = mkdtempSync(join(tmpdir(), "bq-zip-cli-"));
    try {
      writeFileSync(join(dir, "Broken.zip"), z.subarray(0, z.length - 30));
      const p = Bun.spawnSync(["bun", join(import.meta.dir, "identity.ts"), join(dir, "Broken.zip")]);
      expect(p.exitCode).toBe(1);
      expect(p.stderr.toString()).toContain("Broken.zip: cannot be read completely as a zip, so it was not checked: no end-of-central-directory record");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

