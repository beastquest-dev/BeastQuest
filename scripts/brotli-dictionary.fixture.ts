/** Brotli's built-in dictionary, for the tests: read from bun itself, which links Brotli. */
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

const LENGTH = 122784;
const SHA256 = "20e42eb1b511c21806d4d227d07e5dd06877d8ce7b3a817f378f313653f35c70";

export function brotliDictionary(): Buffer {
  const bun = readFileSync(process.execPath);
  for (let at = bun.indexOf("timedownlifeleftback"); at >= 0; at = bun.indexOf("timedownlifeleftback", at + 1)) {
    const block = bun.subarray(at, at + LENGTH);
    if (createHash("sha256").update(block).digest("hex") === SHA256) return Buffer.from(block);
  }
  throw new Error("bun does not hold Brotli's dictionary");
}
