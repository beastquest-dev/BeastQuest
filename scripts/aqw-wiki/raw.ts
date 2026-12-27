import { readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import type { Raw } from "./read";

// Only parse requested pages. The snapshot writes the slug first on each line.
export async function savedPages(db: string, wanted: Set<string>) {
  const dir = join(dirname(db), "raw"), pages = new Map<string, Raw>();
  for (const file of readdirSync(dir).filter(f => f.endsWith(".jsonl")).sort()) {
    let rest = "";
    for await (const chunk of Bun.file(join(dir, file)).stream().pipeThrough(new TextDecoderStream())) {
      const lines = (rest + chunk).split("\n");
      rest = lines.pop()!;
      for (const line of lines) {
        const slug = /^\{"p":"([^"]+)"/.exec(line)?.[1];
        if (!slug || !wanted.has(slug)) continue;
        const r: Raw = JSON.parse(line);
        if (r.s === 200 && r.to === slug) pages.set(slug, r);
      }
    }
  }
  return pages;
}
