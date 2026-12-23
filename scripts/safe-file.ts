import {
  closeSync, constants, fchmodSync, fstatSync, fsyncSync, lstatSync, mkdirSync,
  openSync, readSync, renameSync, unlinkSync, writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";

export const MAX_SCAN_BYTES = 1024 * 1024 * 1024;
export const MAX_INDEX_BYTES = 256 * 1024 * 1024;
const MAX_DIAGNOSTIC_BYTES = 1024 * 1024;
export class FileTooLarge extends Error {}

// macOS exposes its temporary folders through these two system aliases.
function absolute(path: string): string {
  const full = resolve(path);
  return process.platform === "darwin" ? full.replace(/^\/(tmp|var)(?=\/|$)/, "/private/$1") : full;
}

export function checkDirectory(path: string, create = false): void {
  const dir = absolute(path);
  if (dirname(dir) === dir) return;
  checkDirectory(dirname(dir), create);
  if (create && !lstatSync(dir, { throwIfNoEntry: false })) mkdirSync(dir, { mode: 0o700 });
  if (!lstatSync(dir).isDirectory()) throw new Error("Expected a directory without links: " + dir);
}

/** Read only the regular file we checked. Reject growth, truncation and replacement. */
export function readLimited(path: string, limit = MAX_SCAN_BYTES): Buffer {
  return readFileBytes(path, limit);
}

/** Read a fixed length header, padding short files with zeros. */
export function readPrefix(path: string, length: number): Buffer {
  return readFileBytes(path, MAX_SCAN_BYTES, length);
}

function readFileBytes(path: string, limit: number, prefix?: number): Buffer {
  const file = absolute(path);
  checkDirectory(dirname(file));
  const before = lstatSync(file);
  if (!before.isFile()) throw new Error("Expected a regular file without links: " + path);
  const fd = openSync(file, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.dev !== before.dev || stat.ino !== before.ino) throw new Error("File changed: " + path);
    if (stat.size > limit) throw new FileTooLarge(path + " exceeds " + limit + " bytes");
    const length = Math.min(stat.size, prefix ?? stat.size);
    const data = prefix === undefined ? Buffer.allocUnsafe(length) : Buffer.alloc(prefix);
    let at = 0;
    while (at < length) {
      const n = readSync(fd, data, at, length - at, null);
      if (!n) throw new Error("Short read: " + path);
      at += n;
    }
    if (prefix === undefined && readSync(fd, Buffer.alloc(1), 0, 1, null)) throw new Error("File grew: " + path);
    return data;
  } finally {
    closeSync(fd);
  }
}

export function readOptional(path: string, limit: number): Buffer | undefined {
  try {
    return readLimited(path, limit);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    throw error;
  }
}

/** Publish a complete private file. Only clean up a temporary file we created. */
export function writeAtomic(path: string, data: string | Uint8Array, durable = false): void {
  const file = absolute(path);
  const dir = dirname(file);
  checkDirectory(dir);
  const target = lstatSync(file, { throwIfNoEntry: false });
  if (target && !target.isFile()) throw new Error("Refusing non-file destination: " + path);
  const temp = join(dir, ".write-" + crypto.randomUUID());
  const fd = openSync(temp, "wx", 0o600);
  try {
    try {
      fchmodSync(fd, 0o600);
      writeFileSync(fd, data);
      if (durable) fsyncSync(fd);
      const opened = fstatSync(fd);
      const named = lstatSync(temp);
      if (opened.dev !== named.dev || opened.ino !== named.ino) throw new Error("Temporary file changed");
      renameSync(temp, file);
    } finally {
      closeSync(fd);
    }
  } catch (error) {
    try { unlinkSync(temp); } catch { /* The temporary name may already be gone. */ }
    throw error;
  }
}

async function* limited(stream: ReadableStream<Uint8Array>, limit: number): AsyncGenerator<Uint8Array> {
  let total = 0;
  const reader = stream.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return;
    total += value.byteLength;
    if (total > limit) throw new FileTooLarge("Process output exceeds " + limit + " bytes");
    yield value;
  }
}

async function collect(chunks: AsyncIterable<Uint8Array>): Promise<Buffer> {
  const data: Uint8Array[] = [];
  for await (const chunk of chunks) data.push(chunk);
  return Buffer.concat(data);
}

export function captureLimited(command: string[], limit: number, timeout: number): Promise<Buffer> {
  return consumeLimited(command, limit, timeout, collect);
}

/** Drain both pipes together and stop the producer on either limit. */
export async function consumeLimited<T>(
  command: string[], limit: number, timeout: number, consume: (chunks: AsyncIterable<Uint8Array>) => Promise<T>,
): Promise<T> {
  const proc = Bun.spawn(command, { stdout: "pipe", stderr: "pipe" });
  const timer = setTimeout(() => proc.kill("SIGKILL"), timeout);
  try {
    const [data, err, code] = await Promise.all([
      consume(limited(proc.stdout, limit)), collect(limited(proc.stderr, MAX_DIAGNOSTIC_BYTES)), proc.exited,
    ]);
    if (code !== 0) throw new Error(command[0] + " failed (exit " + code + "): " + err.toString().trim());
    return data;
  } catch (error) {
    proc.kill("SIGKILL");
    await proc.exited;
    throw error;
  } finally {
    clearTimeout(timer);
  }
}
