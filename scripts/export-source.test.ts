/**
 * Tests for scripts/export-source.ts on a small throwaway git repository.
 * Run with: bun test scripts/export-source.test.ts
 */

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createHash } from "node:crypto";
import { crc32, deflateRawSync, deflateSync, gzipSync } from "node:zlib";
import { addTerms, createList, loadList } from "./personal-details.ts";
import { exportSource, isImage, KEPT_IMAGES, listTree, scanTree, trimWorkspace } from "./export-source.ts";
import type { Identifier } from "./identity.ts";
import { MARKER } from "./guide-format.ts";

const IDS: readonly Identifier[] = [
  { source: "$USER", value: "fakebuilder" },
  { source: "git user.email", value: "fake.builder@example.net" },
];

let work = "";

function git(repo: string, ...args: string[]): void {
  const p = Bun.spawnSync(["git", "-c", "user.name=Test", "-c", "user.email=test@test.invalid", ...args], {
    cwd: repo,
    stdout: "pipe",
    stderr: "pipe",
  });
  if (p.exitCode !== 0) throw new Error(`git ${args.join(" ")}: ${p.stderr.toString()}`);
}

function makeRepo(name: string, files: Readonly<Record<string, string | Uint8Array>>): string {
  const repo = join(work, name);
  for (const [path, body] of Object.entries(files)) {
    mkdirSync(dirname(join(repo, path)), { recursive: true });
    writeFileSync(join(repo, path), body);
  }
  git(repo, "init", "-q");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "test");
  return repo;
}

/** A zip with one stored entry. */
function zipOf(name: string, data: Uint8Array): Uint8Array {
  const n = Buffer.from(name);
  const sizes = Buffer.alloc(16);
  sizes.writeUInt32LE(crc32(data) >>> 0, 0);
  sizes.writeUInt32LE(data.length, 4);
  sizes.writeUInt32LE(data.length, 8);
  sizes.writeUInt16LE(n.length, 12);
  const local = Buffer.concat([Buffer.from("PK\x03\x04"), Buffer.alloc(10), sizes, n, data]);
  const central = Buffer.concat([Buffer.from("PK\x01\x02"), Buffer.alloc(12), sizes, Buffer.alloc(14), n]);
  const end = Buffer.alloc(22);
  end.write("PK\x05\x06", 0, "latin1");
  end.writeUInt16LE(1, 8);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(central.length, 12);
  end.writeUInt32LE(local.length, 16);
  return new Uint8Array(Buffer.concat([local, central, end]));
}

const CLEAN: Readonly<Record<string, string>> = {
  "Cargo.toml": "[workspace]\n",
  "src/main.rs": 'fn main() { println!("hello"); }\n',
  "docs/SECURITY.md": "plain words\n",
  "docs/research/notes.md": "private research\n",
  "docs/DESIGN-BRIEF.md": "private brief\n",
  "HANDOFF.md": "private handoff\n",
  "android/HANDOFF-ANDROID.md": "private handoff\n",
  "examples/paths.rs": '// "file:///home/user/game.swf" is a stand-in path\n',
};

beforeAll(() => {
  work = mkdtempSync(join(tmpdir(), "bq-export-test-"));
});
afterAll(() => {
  if (work !== "") rmSync(work, { recursive: true, force: true });
});

describe("export-source", () => {
  test("an installed private term blocks publication without printing any context", () => {
    const term = "VioletLanterns";
    const guidePath = join(work, "private.json");
    writeFileSync(guidePath, JSON.stringify({ marker: MARKER, version: 1, private_terms: [term], entries: [] }), { mode: 0o600 });
    const repo = makeRepo("term", { ...CLEAN, "src/lib.rs": "fakebuilder " + term.toLowerCase() });
    const out = join(work, "out-term");
    const result = exportSource(out, { repo, identifiers: IDS, personal: "not checked", guidePath });
    expect(result.ok).toBe(false);
    expect(result.hits).toEqual(["guide-pack: src/lib.rs: private term"]);
    expect(existsSync(out)).toBe(false);
  });

  test("a marker in a staged source file rejects the whole export", () => {
    const repo = makeRepo("guide", { ...CLEAN, "src/resource.dat": "prefix" + MARKER });
    const out = join(work, "out-guide");
    const result = exportSource(out, { repo, identifiers: IDS, personal: "not checked", guidePath: join(work, "missing.json") });
    expect(result.ok).toBe(false);
    expect(result.hits).toEqual(["guide-pack: src/resource.dat: marker"]);
    expect(result.guideSummary).toContain("private terms were not checked");
    expect(existsSync(out)).toBe(false);
  });

  test("a clean repository exports without history, research, handoffs or the design brief", () => {
    const repo = makeRepo("clean", CLEAN);
    const out = join(work, "out-clean");
    const result = exportSource(out, { repo, identifiers: IDS, personal: "not checked" });
    expect(result.hits).toEqual([]);
    expect(result.ok).toBe(true);
    expect(listTree(out)).toEqual(["Cargo.toml", "ORIGINS.md", "docs/SECURITY.md", "examples/paths.rs", "src/main.rs"]);
    expect(existsSync(join(out, ".git"))).toBe(false);
  });

  test("the Discord vote bot stays behind, and nothing beside it does", () => {
    const repo = makeRepo("vote-bot", {
      ...CLEAN,
      "community/vote-bot/src/main.ts": "x\n",
      "community/vote-bot/config.example.json": "{}\n",
      "community/README.md": "x\n",
    });
    const out = join(work, "out-vote-bot");
    expect(exportSource(out, { repo, identifiers: IDS, personal: "not checked" }).hits).toEqual([]);
    expect(listTree(out).filter((f) => f.startsWith("community"))).toEqual(["community/README.md"]);
  });

  test("other systems, working notes and Ruffle's unused parts stay behind; Ruffle's own docs do not", () => {
    const repo = makeRepo("mac-only", {
      ...CLEAN,
      ".github/workflows/release.yml": "x\n",
      ".gitmodules": "x\n",
      "android/src/lib.rs": "x\n",
      "website/index.html": "x\n",
      "app/packages/linux/app.desktop": "x\n",
      "app/packages/windows/app.wxs": "x\n",
      "app/packages/macOS/Info.plist": "x\n",
      "scripts/build-android-apk.sh": "x\n",
      "scripts/build-linux.sh": "x\n",
      "scripts/build-windows-exe.ps1": "x\n",
      "scripts/build-macos-app.sh": "x\n",
      "docs/plans/next.md": "x\n",
      "docs/design/look.md": "x\n",
      "ruffle/LICENSE.md": "x\n",
      "ruffle/desktop/src/main.rs": "x\n",
      "ruffle/web/package.json": "x\n",
      "ruffle/core/src/lib.rs": "x\n",
      "docs/skua-behavior/SPEC.md": "x\n",
      "ruffle/render/helper/Helper.FLA": "x\n",
      "ruffle/swf/tests/swfs/a.swf": "x\n",
    });
    const out = join(work, "out-mac-only");
    expect(exportSource(out, { repo, identifiers: IDS, personal: "not checked" }).hits).toEqual([]);
    expect(listTree(out)).toEqual([
      "Cargo.toml", "ORIGINS.md", "app/packages/linux/app.desktop", "app/packages/macOS/Info.plist", "docs/SECURITY.md", "examples/paths.rs",
      "ruffle/LICENSE.md", "ruffle/core/src/lib.rs", "scripts/build-linux.sh", "scripts/build-macos-app.sh", "src/main.rs",
    ]);
  });

  test("a picture nobody reviewed is left out, whatever its name", () => {
    const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0]);
    const repo = makeRepo("pictures", { ...CLEAN, "docs/shot.png": png, "docs/shot.dat": png, "art/kept.png": png });
    const out = join(work, "out-pictures");
    const kept = (bytes: Uint8Array) => new Map([["art/kept.png", createHash("sha256").update(bytes).digest("hex")]]);
    const result = exportSource(out, { repo, identifiers: IDS, personal: "not checked", keptImages: kept(png) });
    expect(result.hits).toEqual([]);
    expect(result.imagesLeftOut).toBe(2);
    expect(listTree(out).filter((f) => f.includes("shot"))).toEqual([]);
    expect(existsSync(join(out, "art/kept.png"))).toBe(true);
    const later = exportSource(join(work, "out-pictures-later"), { repo, identifiers: IDS, personal: "not checked", keptImages: kept(new Uint8Array(3)) });
    expect(later.hits).toEqual(["art/kept.png: a picture that has changed since it was reviewed for KEPT_IMAGES"]);
    expect(isImage("notes.txt", new TextEncoder().encode("plain"))).toBe(false);
  });

  test("a name inside a packed Flash file and a private network name both fail", () => {
    const swf = Buffer.concat([Buffer.from("CWS+\0\0\0\0", "latin1"), deflateSync(Buffer.from("by fakebuilder"))]);
    const host = ["somebox", "tail0drubb", "ts", "net"].join(".");
    const repo = makeRepo("packed", { ...CLEAN, "assets/a.swf": new Uint8Array(swf), "docs/host.md": `see ${host}\n` });
    const hits = exportSource(join(work, "out-packed"), { repo, identifiers: IDS, personal: "not checked" }).hits.join("\n");
    expect(hits).toContain('assets/a.swf:unpacked: $USER "fakebuilder"');
    expect(hits).toContain("docs/host.md: a machine name on a private network");
  });

  test("names and pictures inside packed files fail, and so does a file that can't be opened", () => {
    const jpeg = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 1, 0xff, 0xdb]);
    const repo = makeRepo("nested", {
      ...CLEAN,
      "a.txt.gz": new Uint8Array(gzipSync(Buffer.from("by fakebuilder"))),
      "font.ttf.gz": new Uint8Array(deflateRawSync(Buffer.from("by FakeBuilder"))),
      "outer.dat": zipOf("inner.zip", zipOf("note.txt", Buffer.from("by fakebuilder"))),
      "movie.swf": new Uint8Array(Buffer.concat([Buffer.from("CWS+\0\0\0\0", "latin1"), deflateSync(Buffer.concat([Buffer.from("tag "), jpeg]))])),
      "packed.swf": new Uint8Array(Buffer.from("ZWS+\0\0\0\0", "latin1")),
      "broken.zip": "not a zip",
    });
    const hits = exportSource(join(work, "out-nested"), { repo, identifiers: IDS, personal: "not checked" }).hits.join("\n");
    expect(hits).toContain('a.txt.gz:unpacked: $USER "fakebuilder"');
    expect(hits).toContain('font.ttf.gz:unpacked: $USER "fakebuilder"');
    expect(hits).toContain('outer.dat:inner.zip:note.txt: $USER "fakebuilder"');
    expect(hits).toContain("movie.swf:unpacked: holds a picture that is not on KEPT_IMAGES");
    expect(hits).toContain("packed.swf: could not be opened, so it was not checked");
    expect(hits).toContain("broken.zip: could not be opened, so it was not checked");
  });

  test("every gzip member's file name is read, and so is what follows a packed stream", () => {
    const member = (name: string, body: string): Buffer => {
      const plain = gzipSync(Buffer.from(body));
      const header = Buffer.from(plain.subarray(0, 10));
      header[3] = 8;
      return Buffer.concat([header, Buffer.from(`${name}\0`), plain.subarray(10)]);
    };
    const repo = makeRepo("members", {
      ...CLEAN,
      "ok.gz": new Uint8Array(Buffer.concat([member("a.txt", "one"), member("b.txt", "two")])),
      "second.gz": new Uint8Array(Buffer.concat([member("a.txt", "one"), member("fakebuilder.txt", "two")])),
      "split.gz": new Uint8Array(Buffer.concat([member("a.txt", "fakebu"), member("b.txt", "ilder")])),
      "tail.gz": new Uint8Array(Buffer.concat([member("a.txt", "one"), Buffer.from("by fakebuilder")])),
      "raw.gz": new Uint8Array(Buffer.concat([deflateRawSync(Buffer.from("one")), Buffer.from("by fakebuilder")])),
      "tail.swf": new Uint8Array(Buffer.concat([Buffer.from("CWS+\0\0\0\0", "latin1"), deflateSync(Buffer.from("one")), Buffer.from("by fakebuilder")])),
    });
    const hits = exportSource(join(work, "out-members"), { repo, identifiers: IDS, personal: "not checked" }).hits;
    expect(hits.map((h) => h.split(": $USER")[0])).toEqual([
      "raw.gz:after the end", "second.gz", "split.gz:unpacked", "tail.gz:after the end", "tail.swf:after the end",
    ]);
  });

  test("a GIF, JPEG, WebP or data: picture inside another file fails; source that names GIF89a does not", () => {
    const gif = Buffer.from("GIF89a\x01\0\x01\0\0\0\0;", "latin1");
    const after = (bytes: Buffer): Uint8Array => new Uint8Array(Buffer.concat([Buffer.from("text before "), bytes]));
    const repo = makeRepo("embedded", {
      ...CLEAN,
      "a.bin": after(gif),
      "b.gz": new Uint8Array(gzipSync(after(gif))),
      "c.bin": after(Buffer.from("RIFF\x10\0\0\0WEBPVP8 ", "latin1")),
      "d.bin": after(Buffer.from([0xff, 0xd8, 0xff, 0xee, 0, 4, 1, 1, 0xff, 0xdb])),
      "table.bin": after(Buffer.from([0xff, 0xd8, 0xff, 0xf6, 0, 0, 0xff, 0xc4, 0, 0])),
      "e.css": `a { background: url(${["data:image", "png;base64,AAAA"].join("/")}) }\n`,
      "src/sniff.rs": 'if bytes.starts_with(b"GIF89a") { return Kind::Gif; }\n',
    });
    const hits = exportSource(join(work, "out-embedded"), { repo, identifiers: IDS, personal: "not checked" }).hits;
    expect(hits.map((h) => h.replace(": holds a picture that is not on KEPT_IMAGES", ""))).toEqual(["a.bin", "b.gz:unpacked", "c.bin", "d.bin", "e.css"]);
  });

  test("a full name is found run together or with other separators", () => {
    const ids = [{ source: "git user.name", value: "Al B. Dre" }];
    const repo = makeRepo("full-name", { ...CLEAN, "a.txt": "xal_b._drex\n", "b.txt": "al, b. dre\n", "c.txt": "al bdr\n" });
    const hits = exportSource(join(work, "out-full-name"), { repo, identifiers: ids, personal: "not checked" }).hits;
    expect(hits.map((h) => h.split(":")[0])).toEqual(["a.txt", "b.txt"]);
  });

  test("a folder left empty by a removed picture does not ship, and an empty folder's name is scanned", () => {
    const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    const repo = makeRepo("folders", { ...CLEAN, "art/fakebuilder/old/shot.png": png });
    const out = join(work, "out-folders");
    expect(exportSource(out, { repo, identifiers: IDS, personal: "not checked" }).hits).toEqual([]);
    expect(existsSync(join(out, "art"))).toBe(false);
    mkdirSync(join(out, "docs", "fakebuilder"));
    expect(scanTree(out, IDS).join("\n")).toContain('empty folder names: $USER "fakebuilder"');
  });

  test("a reviewed coincidence is skipped in every reading of its file, and only there", () => {
    const text = ["", "Users", "quorvex", ""].join("/");
    const dir = join(work, "reviewed");
    mkdirSync(dir);
    writeFileSync(join(dir, "seen.rs"), text);
    const coincidences = [{ path: "seen.rs", text, reason: "made up" }];
    // A name with a special letter has every file read a second time, as Unicode.
    const ids = [...IDS, { source: "computer name", value: "Zoë’s Mac" }];
    expect(scanTree(dir, ids, { coincidences })).toEqual([]);
    writeFileSync(join(dir, "other.rs"), text);
    const hits = scanTree(dir, ids, { coincidences });
    expect(hits.length).toBeGreaterThan(0);
    expect(hits.every((h) => h.startsWith("other.rs"))).toBe(true);
  });

  test("UTF-16 text in either byte order is read", () => {
    const le = Buffer.from("\ufeffby FakeBuilder\n", "utf16le");
    const repo = makeRepo("wide", { ...CLEAN, "le.txt": new Uint8Array(le), "be.txt": new Uint8Array(Buffer.from(le).swap16()) });
    const hits = exportSource(join(work, "out-wide"), { repo, identifiers: IDS, personal: "not checked" }).hits.join("\n");
    expect(hits).toContain('le.txt (UTF-16 text): $USER "fakebuilder"');
    expect(hits).toContain('be.txt (UTF-16 text): $USER "fakebuilder"');
  });

  test("a symbolic link is refused before anything is written through it", () => {
    const repo = makeRepo("linked", CLEAN);
    const outside = join(work, "outside.md");
    writeFileSync(outside, "untouched");
    symlinkSync(outside, join(repo, "ORIGINS.md"));
    git(repo, "add", "-A");
    git(repo, "commit", "-q", "-m", "link");
    const result = exportSource(join(work, "out-linked"), { repo, identifiers: IDS, personal: "not checked" });
    expect(result.hits).toEqual(["ORIGINS.md: a symbolic link, which the export refuses"]);
    expect(readFileSync(outside, "utf8")).toBe("untouched");
  });

  test("a personal-details list that is left out or empty is an error, never a clean result", () => {
    const repo = makeRepo("no-list", CLEAN);
    const out = join(work, "out-no-list");
    expect(() => exportSource(out, { repo, identifiers: IDS } as unknown as Parameters<typeof exportSource>[1])).toThrow("no personal-details list");
    const listPath = join(work, "list", "list.txt");
    createList(listPath, repo);
    expect(() => exportSource(out, { repo, identifiers: IDS, personal: loadList(listPath, repo) })).toThrow("is empty");
    addTerms(loadList(listPath, repo), "name", ["Quorvex"]);
    expect(exportSource(out, { repo, identifiers: IDS, personal: loadList(listPath, repo) }).ok).toBe(true);
  });

  test("the bundled font ships with its licence, and the upstream copyright notice is kept", () => {
    const font = "ruffle/core/assets/notosans.subset.ttf.gz";
    const repo = makeRepo("font", { ...CLEAN, [font]: new Uint8Array(deflateRawSync(Buffer.from("font"))) });
    const out = join(work, "out-font");
    expect(exportSource(out, { repo, identifiers: IDS, personal: "not checked" }).hits).toEqual([]);
    const licence = readFileSync(join(out, "ruffle/core/assets/notosans.subset.LICENSE.txt"), "utf8");
    expect(licence).toContain("Copyright 2022 The Noto Project Authors");
    expect(licence).toContain("SIL OPEN FONT LICENSE Version 1.1");
    expect(licence).toContain("PERMISSION & CONDITIONS");
    expect(readFileSync(join(out, "ORIGINS.md"), "utf8")).toContain("Copyright © 2026 Grimlite Ri contributors.");
  });

  test("no bot file ships", () => {
    const repo = makeRepo("bots", { ...CLEAN, "bots/A.gbot": "{}", "bots/Maid/D.json": "{}", "docs/Stray.GBOT": "{}" });
    const out = join(work, "out-bots");
    expect(exportSource(out, { repo, identifiers: IDS, personal: "not checked" }).ok).toBe(true);
    expect(existsSync(join(out, "bots"))).toBe(false);
    expect(existsSync(join(out, "docs/Stray.GBOT"))).toBe(false);
    expect(readFileSync(join(out, "ORIGINS.md"), "utf8")).toContain("contain no bot files");
  });

  test("the workspace drops members that did not ship and still builds with --locked", () => {
    const pkg = (name: string): string => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n`;
    const dir = join(work, "workspace");
    const put = (path: string, body: string): void => {
      mkdirSync(dirname(join(dir, path)), { recursive: true });
      writeFileSync(join(dir, path), body);
    };
    put("Cargo.toml", '[workspace]\nmembers = [\n    "kept",\n    "gone",\n]\ndefault-members = ["gone"]\nresolver = "2"\n');
    for (const name of ["kept", "gone"]) {
      put(`${name}/Cargo.toml`, pkg(name));
      put(`${name}/src/lib.rs`, "");
    }
    const cargo = (...args: string[]) => Bun.spawnSync(["cargo", ...args], { cwd: dir, stdout: "pipe", stderr: "pipe" });
    expect(cargo("generate-lockfile", "--offline").exitCode).toBe(0);
    rmSync(join(dir, "gone"), { recursive: true });
    expect(cargo("metadata", "--offline", "--locked", "--format-version", "1").exitCode).not.toBe(0);
    trimWorkspace(dir);
    expect(readFileSync(join(dir, "Cargo.toml"), "utf8")).toBe('[workspace]\nmembers = [\n    "kept",\n]\nresolver = "2"\n');
    expect(readFileSync(join(dir, "Cargo.lock"), "utf8")).not.toContain('"gone"');
    expect(cargo("metadata", "--offline", "--locked", "--format-version", "1").exitCode).toBe(0);
  });

  test("a builder name left in a file fails, and no folder is left behind", () => {
    const repo = makeRepo("leaky", { ...CLEAN, "src/lib.rs": "// written by FakeBuilder on his Mac\n" });
    const out = join(work, "out-leaky");
    const result = exportSource(out, { repo, identifiers: IDS, personal: "not checked" });
    expect(result.ok).toBe(false);
    expect(result.hits.join("\n")).toContain('src/lib.rs: $USER "fakebuilder"');
    expect(existsSync(out)).toBe(false);
    expect(readdirSync(work).filter((n) => n.startsWith("out-leaky"))).toEqual([]);
  });

  test("a home path of anyone, an email and a file name all fail", () => {
    const home = ["", "Users", "someone"].join("/");
    const repo = makeRepo("paths", {
      ...CLEAN,
      "build.log": `${home}/src/main.rs\n`,
      "AUTHORS": "fake.builder@example.net\n",
      "notes/fakebuilder-todo.txt": "x\n",
    });
    const result = exportSource(join(work, "out-paths"), { repo, identifiers: IDS, personal: "not checked" });
    const hits = result.hits.join("\n");
    expect(result.ok).toBe(false);
    expect(hits).toContain("build.log: a /Users/<name>/ or /home/<name>/ path");
    expect(hits).toContain('AUTHORS: git user.email "fake.builder@example.net"');
    expect(hits).toContain("file names:");
  });

  test("only committed content is exported, and an existing folder is refused", () => {
    const repo = makeRepo("dirty", CLEAN);
    writeFileSync(join(repo, "untracked.txt"), "fakebuilder\n");
    expect(() => exportSource(join(work, "out-dirty"), { repo, identifiers: IDS, personal: "not checked" })).toThrow("uncommitted changes");
    const result = exportSource(join(work, "out-dirty"), { repo, identifiers: IDS, personal: "not checked", allowDirty: true });
    expect(result.ok).toBe(true);
    expect(existsSync(join(work, "out-dirty", "untracked.txt"))).toBe(false);
    expect(() => exportSource(join(work, "out-dirty"), { repo, identifiers: IDS, personal: "not checked" })).toThrow("already exists");
  });

  test("the menu pictures with no settled permission are not on the kept list", () => {
    expect([...KEPT_IMAGES.keys()].filter((path) => path.startsWith("egui_ui/") && path.endsWith(".png"))).toEqual([]);
  });
});
