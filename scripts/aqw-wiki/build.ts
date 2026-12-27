// Builds the encyclopedia from the saved wiki pages: bun scripts/aqw-wiki/build.ts [raw folder] [own data folder] [--fresh]
// Run it again when there are new pages: only pages that changed are read again. A change to the readers starts it over.
import { Database } from "bun:sqlite";
import { existsSync, mkdirSync, readdirSync, renameSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { finish, ownData } from "./join";
import type { Raw } from "./read";
import { create, store } from "./store";
import { writeBeside } from "./dictionary";

const args = process.argv.slice(2).filter((a) => !a.startsWith("--"));
const from = args[0] ?? join(homedir(), "Projects/aqw-wiki");
const own = args[1] ?? join(homedir(), "Documents/BeastQuest/Data");
const path = process.env.AQW_DB ?? join(homedir(), "Projects/aqw-encyclopedia/aqw.sqlite");
const sum = (s: string) => Bun.hash(s).toString(36);

async function* lines(file: string) {
  let rest = "";
  const decoder = new TextDecoder();
  for await (const part of Bun.file(file).stream()) {
    const all = (rest + decoder.decode(part, { stream: true })).split("\n");
    rest = all.pop()!;
    yield* all;
  }
  // The last line may still be on its way in; it is read on the next run.
  if (rest) yield rest;
}

const here = import.meta.dir;
const code = sum((await Promise.all(["page.ts", "read.ts", "store.ts", "../aio-facts/parse.ts"].map((f) => Bun.file(join(here, f)).text()))).join("\n"));
mkdirSync(dirname(path), { recursive: true });
let db: Database | null = null;
if (existsSync(path) && !process.argv.includes("--fresh")) {
  const old = new Database(path);
  const same = (old.query("select value from meta where name = 'code'").get() as { value: string } | null)?.value === code;
  if (same) { db = old; db.exec("pragma foreign_keys = on;"); } else old.close();
}
const fresh = !db;
const work = fresh ? `${path}.new` : path;
if (fresh) {
  for (const end of ["", "-wal", "-shm"]) rmSync(work + end, { force: true });
  db = create(work);
  db.query("insert into meta values('code', ?)").run(code);
}

const t0 = performance.now();
const known = new Map((db!.query("select slug, hash, read_at from page").all() as { slug: string; hash: string; read_at: string }[]).map((r) => [r.slug, r]));
const seen = { pages: 0, changed: 0, broken: 0, failed: [] as string[] };
db!.exec("begin");
for (const file of readdirSync(join(from, "raw")).filter((f) => f.endsWith(".jsonl")).sort()) {
  for await (const line of lines(join(from, "raw", file))) {
    if (!line.trim()) continue;
    let r: Raw;
    try { r = JSON.parse(line); } catch { seen.broken++; continue; }
    seen.pages++;
    const hash = sum([r.s, r.to, r.t, r.g, r.b, r.h].join("\u0001"));
    const had = known.get(r.p);
    if (had && (had.hash === hash || (had.read_at ?? "") > r.at)) continue;
    db!.exec("savepoint one");
    try { store(db!, r, hash); known.set(r.p, { slug: r.p, hash, read_at: r.at }); seen.changed++; db!.exec("release one"); }
    catch (e) { db!.exec("rollback to one; release one"); seen.failed.push(`${r.p}: ${e}`); }
  }
}
// Pages the wiki has that we haven't read yet, so that "not read" and "not there" stay apart.
const list = join(from, "pages.json");
if (existsSync(list)) {
  const add = db!.query("insert or ignore into page(slug, title, note) values(?, ?, 'not read yet')");
  for (const [url] of (await Bun.file(list).json()) as [string][]) { const slug = url.split("/").pop()!; if (!known.has(slug)) add.run(slug, slug.replace(/-/g, " ")); }
}
const read = performance.now();
finish(db!, await ownData(own));
db!.query("insert or replace into meta values('built', ?)").run(new Date().toISOString());
db!.exec("commit");
db!.exec("analyze");
db!.close();
if (fresh) { for (const end of ["-wal", "-shm"]) { rmSync(path + end, { force: true }); rmSync(work + end, { force: true }); } renameSync(work, path); }
writeBeside(path);
console.log(`${seen.pages} pages looked at, ${seen.changed} read (${((read - t0) / 1000).toFixed(1)} s), joined in ${((performance.now() - read) / 1000).toFixed(1)} s${seen.broken ? `, ${seen.broken} broken lines` : ""}`);
for (const f of seen.failed.slice(0, 20)) console.log("failed:", f);
if (seen.failed.length) process.exit(1);
