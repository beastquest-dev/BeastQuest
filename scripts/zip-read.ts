/**
 * A strict reader for the release zip, so scanners see what the zip holds and never its
 * compressed bytes. It reads every entry's name and uncompressed content (stored or deflated,
 * checked against the sizes and CRC-32 the zip records) and returns, separately, every byte of
 * the zip that is not compressed data: local headers, data descriptors, the central directory
 * (names, extra fields, comments), the end record with the zip comment, and any byte outside
 * all of those.
 *
 * It refuses, with a plain reason, anything it cannot read completely: no end record, more than
 * one disk, ZIP64, encryption, a method other than stored or deflate, a local header that
 * disagrees with the central directory, sizes or CRC that don't match, or records that run past
 * the end. A caller treats a refusal as a failure; nothing is ever skipped.
 */

import { crc32, inflateRawSync } from "node:zlib";

import { ExpansionBudget } from "./packed.ts";

export interface ZipEntry {
  readonly name: string;
  readonly data: Uint8Array;
}

export interface ZipContents {
  readonly entries: readonly ZipEntry[];
  /** Every byte of the zip that is not compressed entry data, as latin1 text. */
  readonly metadata: string;
  readonly ranges: readonly Uint8Array[];
}

export class ZipReadError extends Error {}

const LOCAL_SIG = 0x04034b50;
const CENTRAL_SIG = 0x02014b50;
const END_SIG = 0x06054b50;
const ZIP64_LOCATOR_SIG = 0x07064b50;
const DESCRIPTOR_SIG = 0x08074b50;
const END_SIZE = 22;
const CENTRAL_SIZE = 46;
const LOCAL_SIZE = 30;
const MAX_COMMENT = 0xffff;

const STORED = 0;
const DEFLATE = 8;
const FLAG_ENCRYPTED = 0x0001;
const FLAG_DESCRIPTOR = 0x0008;
const FLAG_STRONG_ENCRYPTION = 0x0040;

const latin1 = (b: Uint8Array): string => Buffer.from(b).toString("latin1");

/** True when `bytes` starts like a zip (a local header or an empty zip's end record). */
export function looksLikeZip(bytes: Uint8Array): boolean {
  if (bytes.length < 4) return false;
  const sig = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
  return sig === LOCAL_SIG || sig === END_SIG;
}

export function readZip(bytes: Uint8Array, budget = new ExpansionBudget()): ZipContents {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const u16 = (at: number): number => view.getUint16(at, true);
  const u32 = (at: number): number => view.getUint32(at, true);
  const need = (at: number, length: number, what: string): void => {
    if (at < 0 || at + length > bytes.length) throw new ZipReadError(`${what} runs past the end of the file (truncated?)`);
  };
  const covered: Array<[number, number]> = [];
  const ranges: Uint8Array[] = [];
  const meta = (from: number, to: number): void => {
    covered.push([from, to]);
    ranges.push(bytes.subarray(from, to));
  };

  // The end record: the last END_SIG whose comment ends exactly at the end of the file.
  let end = -1;
  for (let at = bytes.length - END_SIZE; at >= Math.max(0, bytes.length - END_SIZE - MAX_COMMENT); at--) {
    if (u32(at) === END_SIG && at + END_SIZE + u16(at + 20) === bytes.length) {
      end = at;
      break;
    }
  }
  if (end < 0) throw new ZipReadError("no end-of-central-directory record (not a zip, or truncated)");
  if (end >= 20 && u32(end - 20) === ZIP64_LOCATOR_SIG) throw new ZipReadError("ZIP64 zips are not supported");
  if (u16(end + 4) !== 0 || u16(end + 6) !== 0) throw new ZipReadError("multi-disk zips are not supported");
  const count = u16(end + 10);
  if (u16(end + 8) !== count) throw new ZipReadError("the end record's two entry counts disagree");
  const cdSize = u32(end + 12);
  const cdOffset = u32(end + 16);
  if (count === 0xffff || cdSize === 0xffffffff || cdOffset === 0xffffffff) throw new ZipReadError("ZIP64 zips are not supported");
  if (cdOffset + cdSize !== end) throw new ZipReadError("the central directory does not end where the end record starts");
  meta(end, bytes.length);
  meta(cdOffset, end);

  const entries: ZipEntry[] = [];
  const records: Array<{ name: string; method: number; crc: number; usize: number; compressed: Uint8Array }> = [];
  let at = cdOffset;
  for (let i = 0; i < count; i++) {
    need(at, CENTRAL_SIZE, `central directory entry ${i + 1}`);
    if (u32(at) !== CENTRAL_SIG) throw new ZipReadError(`central directory entry ${i + 1} has a bad signature`);
    const flags = u16(at + 8);
    const method = u16(at + 10);
    const crc = u32(at + 16);
    const csize = u32(at + 20);
    const usize = u32(at + 24);
    const nameLen = u16(at + 28);
    const extraLen = u16(at + 30);
    const commentLen = u16(at + 32);
    const disk = u16(at + 34);
    const localAt = u32(at + 42);
    need(at, CENTRAL_SIZE + nameLen + extraLen + commentLen, `central directory entry ${i + 1}`);
    const nameBytes = bytes.subarray(at + CENTRAL_SIZE, at + CENTRAL_SIZE + nameLen);
    const name = latin1(nameBytes);
    at += CENTRAL_SIZE + nameLen + extraLen + commentLen;
    if (at > end) throw new ZipReadError(`central directory entry ${i + 1} runs into the end record`);

    if ((flags & (FLAG_ENCRYPTED | FLAG_STRONG_ENCRYPTION)) !== 0) throw new ZipReadError(`${name}: encrypted entries cannot be checked`);
    if (method !== STORED && method !== DEFLATE) throw new ZipReadError(`${name}: compression method ${method} is not supported`);
    if (csize === 0xffffffff || usize === 0xffffffff || localAt === 0xffffffff) throw new ZipReadError(`${name}: ZIP64 sizes are not supported`);
    if (disk !== 0) throw new ZipReadError(`${name}: multi-disk zips are not supported`);

    need(localAt, LOCAL_SIZE, `${name}: local header`);
    if (u32(localAt) !== LOCAL_SIG) throw new ZipReadError(`${name}: local header has a bad signature`);
    const localNameLen = u16(localAt + 26);
    const localExtraLen = u16(localAt + 28);
    const dataAt = localAt + LOCAL_SIZE + localNameLen + localExtraLen;
    need(localAt, LOCAL_SIZE + localNameLen + localExtraLen, `${name}: local header`);
    const localName = bytes.subarray(localAt + LOCAL_SIZE, localAt + LOCAL_SIZE + localNameLen);
    if (!Buffer.from(localName).equals(Buffer.from(nameBytes))) throw new ZipReadError(`${name}: the local header names a different file`);
    if ((u16(localAt + 6) & (FLAG_ENCRYPTED | FLAG_STRONG_ENCRYPTION)) !== 0) throw new ZipReadError(`${name}: encrypted entries cannot be checked`);
    if (u16(localAt + 8) !== method) throw new ZipReadError(`${name}: the local header gives a different compression method`);
    meta(localAt, dataAt);
    need(dataAt, csize, `${name}: data`);
    if (dataAt + csize > cdOffset) throw new ZipReadError(`${name}: data runs into the central directory`);
    covered.push([dataAt, dataAt + csize]);

    let dataEnd = dataAt + csize;
    if ((flags & FLAG_DESCRIPTOR) !== 0) {
      const withSig = dataEnd + 16 <= cdOffset && u32(dataEnd) === DESCRIPTOR_SIG;
      const length = withSig ? 16 : 12;
      need(dataEnd, length, `${name}: data descriptor`);
      meta(dataEnd, dataEnd + length);
      dataEnd += length;
    }

    const compressed = bytes.subarray(dataAt, dataAt + csize);
    records.push({ name, method, crc, usize, compressed });
  }
  if (at !== end) throw new ZipReadError("the central directory holds more than its entry count says");

  // Bytes outside every record (data before the first entry, gaps): metadata, read as text.
  covered.sort((a, b) => a[0] - b[0]);
  let pos = 0;
  for (const [from, to] of covered) {
    if (from < pos) throw new ZipReadError("two records in the zip overlap");
    if (from > pos) ranges.push(bytes.subarray(pos, from));
    pos = to;
  }
  if (pos < bytes.length) ranges.push(bytes.subarray(pos));
  // No record is expanded until every range has passed the overlap check.
  for (const { name, method, crc, usize, compressed } of records) {
    let data: Uint8Array;
    try {
      if (method === STORED) {
        if (compressed.length !== usize) throw new ZipReadError(`${name}: a stored entry with two different sizes`);
        budget.reserve(usize);
        data = compressed;
      } else {
        const part = budget.inflate(inflateRawSync, compressed, usize);
        if (part.used !== compressed.length) throw new ZipReadError(`${name}: unused deflate bytes`);
        data = part.data;
      }
    } catch (e) {
      if (e instanceof ZipReadError) throw e;
      throw new ZipReadError(`${name}: data does not unpack (${e instanceof Error ? e.message : String(e)})`);
    }
    if (data.length !== usize) throw new ZipReadError(`${name}: unpacks to ${data.length} bytes, the zip says ${usize}`);
    if ((crc32(data) >>> 0) !== crc) throw new ZipReadError(`${name}: CRC-32 does not match its contents`);
    entries.push({ name, data });
  }
  return { entries, metadata: ranges.map(latin1).join("\n"), ranges };
}
