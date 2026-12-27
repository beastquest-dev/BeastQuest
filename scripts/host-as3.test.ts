import { expect, test } from "bun:test";
import { Glob } from "bun";
import { join } from "node:path";

const root = join(import.meta.dir, "../host/as3");

// Function(x) is not a cast: it makes a new function and throws error 1066 when given anything.
// The bridge once called game functions through it, so every such call answered "null".
test("the game bridge never writes Function(x)", async () => {
  const found: string[] = [];
  for await (const file of new Glob("**/*.as").scan(root)) {
    const text = (await Bun.file(join(root, file)).text()).replace(/\/\*[\s\S]*?\*\/|\/\/.*/g, "");
    if (/(?<![\w.])Function\s*\(/.test(text)) found.push(file);
  }
  expect(found).toEqual([]);
});
