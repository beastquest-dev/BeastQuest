import { chmodSync, lstatSync, readdirSync } from "node:fs";
import { checkDirectory, writeAtomic } from "./safe-file.ts";
import { dirname, join } from "node:path";

/** The destination must have its own directory. Never expose the temporary file. */
export function replacePrivateFile(path: string, bytes: string) {
  const dir = dirname(path);
  checkDirectory(dir);
  if (!lstatSync(dir).isDirectory() || lstatSync(path, { throwIfNoEntry: false })?.isSymbolicLink()) {
    throw new Error("Refusing symlink");
  }
  if ((lstatSync(dir).mode & 0o777) !== 0o700) {
    if (readdirSync(dir).some(name => join(dir, name) !== path)) throw new Error("Use a dedicated directory");
    chmodSync(dir, 0o700);
  }
  writeAtomic(path, bytes, true);
}
