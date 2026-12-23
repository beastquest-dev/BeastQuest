import { inflateRawSync } from "node:zlib";

const MAX_MEMBER_BYTES = 256 * 1024 * 1024;
const MAX_EXPANDED_BYTES = 1024 * 1024 * 1024;
const MAX_MEMBERS = 100_000;

/** One allowance for the entire scan, including every level of nested archives. */
export class ExpansionBudget {
  constructor(private remaining = MAX_EXPANDED_BYTES, private members = MAX_MEMBERS) {}

  reserve(size: number): void {
    if (--this.members < 0) throw new Error("Too many packed members");
    if (!Number.isSafeInteger(size) || size < 0 || size > MAX_MEMBER_BYTES || size > this.remaining) {
      throw new Error("Expanded byte limit exceeded");
    }
    this.remaining -= size;
  }

  inflate(inflate: typeof inflateRawSync, bytes: Uint8Array, expected?: number) {
    const limit = expected ?? Math.min(this.remaining, MAX_MEMBER_BYTES);
    this.reserve(limit);
    const result = inflate(bytes, { info: true, maxOutputLength: Math.max(1, limit) }) as unknown as {
      buffer: Buffer; engine: { bytesWritten: number };
    };
    const data = result.buffer;
    const used = result.engine.bytesWritten;
    if (!Number.isInteger(used) || used <= 0 || used > bytes.length) throw new Error("Unknown packed length");
    if (data.length > limit || (expected !== undefined && data.length !== expected)) {
      throw new Error("Unexpected expanded size");
    }
    this.remaining += limit - data.length;
    return { data, used };
  }
}

/** A tar size is unsigned octal padded with spaces and terminated by spaces or zero bytes. */
export function tarSize(header: Uint8Array): number {
  const field = Buffer.from(header.subarray(124, 136)).toString("latin1");
  if (!/^ *[0-7]+[ \0]*$/.test(field)) throw new Error("Invalid tar size");
  const size = Number.parseInt(field, 8);
  if (!Number.isSafeInteger(size) || size < 0) throw new Error("Invalid tar size");
  return size;
}
