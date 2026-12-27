import { expect, test } from "bun:test";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { type Release, releasePost } from "../src/post.ts";
import { Watch } from "../src/watch.ts";

const url = (v: string) => `https://github.com/o/r/releases/tag/${v}`;
const rel = (v: string, body: string, over: Partial<Release> = {}): Release => ({
  tag_name: v, name: v, body, draft: false, prerelease: false, html_url: url(v),
  assets: [{ name: `App-${v}.dmg`, state: "uploaded", browser_download_url: `https://github.com/o/r/releases/download/${v}/a.dmg` }], ...over,
});
const words = (r: Release) => releasePost(r, "https://s.example").components[0]!.components.flatMap((c) => ("content" in c ? [c.content as string] : []));

test("sorts notes into added, changed and fixed, and leaves out the install steps", () => {
  const w = words(rel("v1.0.1", "Short intro.\r\n\r\n## Bug fixes\r\n* One\r\n## ✨ New\n- Two ![x](y.png)\n## Changed\n- [Docs](docs/a.md)\n## Install\n1. Open it"));
  expect(w[0]).toBe("# BeastQuest 1.0.1 is here\nShort intro.");
  expect(w.slice(1, 4)).toEqual(["### ✨ Added\n- Two", "### 🔧 Changed\n- Docs", "### 🛠️ Fixed\n- One"]);
  expect(w.join()).not.toContain("Open it");
});
test("notes without those headings keep their own", () => {
  expect(words(rel("v2", "## Playing\n- A\n## Install\n- B"))[1]).toBe("### Playing\n- A");
});
test("long notes and empty notes still fit and point to the full notes", () => {
  const w = words(rel("v2", `## Added\n${"- something new and useful\n".repeat(400)}## Fixed\n- z`));
  expect(w.join("").length).toBeLessThan(4000);
  expect(w.join()).toContain("more in the full notes");
  expect(words(rel("v2", ""))[1]).toContain("full notes");
});
test("nothing in a post can ping anyone", () => {
  expect(releasePost(rel("v2", "## Added\n- @everyone"), "https://s.example").allowed_mentions).toEqual({ parse: [] });
});

function world() {
  const w = { releases: [rel("v1", "")] as Release[], posts: [] as { id: string; body: any }[], edits: 0, loseAnswer: false, refuse: false };
  const server = Bun.serve({
    port: 0,
    async fetch(q) {
      const p = new URL(q.url).pathname;
      if (p.includes("/repos/")) {
        const etag = `"${Bun.hash(JSON.stringify(w.releases))}"`;
        return q.headers.get("if-none-match") === etag ? new Response(null, { status: 304 }) : Response.json(w.releases, { headers: { etag } });
      }
      if (p === "/users/@me") return Response.json({ id: "me" });
      if (q.method === "GET") return Response.json(w.posts.map((x) => ({ id: x.id, author: { id: "me" }, components: x.body.components })));
      if (w.refuse) return Response.json({ code: 50013 }, { status: 403 });
      const f = await q.formData();
      expect((f.get("files[0]") as File).size).toBe(3);
      const body = JSON.parse(f.get("payload_json") as string);
      if (q.method === "PATCH") {
        w.edits++;
        const x = w.posts.find((y) => p.endsWith(`/${y.id}`))!;
        x.body = body;
        return Response.json({ id: x.id });
      }
      w.posts.push({ id: `m${w.posts.length}`, body });
      if (w.loseAnswer) return ((w.loseAnswer = false), new Response("", { status: 502 }));
      return Response.json({ id: w.posts.at(-1)!.id });
    },
  });
  const base = `http://localhost:${server.port}`;
  const stateFile = `${mkdtempSync(`${tmpdir()}/rel-`)}/s.json`;
  const make = () => new Watch({ repo: "o/r", channelId: "1", site: "https://s.example", token: "t", stateFile, banner: new Uint8Array(3), log: () => {}, github: base, discord: base });
  return { w, make, stateFile, stop: () => server.stop(true) };
}

test("earlier releases stay quiet, a new one is posted once, even after a restart", async () => {
  const { w, make, stop } = world();
  await make().look();
  expect(w.posts.length).toBe(0);
  w.releases.unshift(rel("v2", "## Added\n- X"));
  const a = make();
  await a.look(); await a.look(); await make().look();
  expect(w.posts.length).toBe(1);
  expect(JSON.stringify(w.posts[0]!.body)).toContain("BeastQuest 2 is here");
  stop();
});
test("drafts, test versions and releases without a download wait", async () => {
  const { w, make, stop } = world();
  const a = make();
  await a.look();
  w.releases.unshift(rel("v2", "", { draft: true }), rel("v3", "", { prerelease: true }), rel("v4", "", { assets: [] }));
  await a.look();
  expect(w.posts.length).toBe(0);
  w.releases[2] = rel("v4", "");
  await a.look();
  expect(w.posts.length).toBe(1);
  stop();
});
test("a lost answer does not post twice, a refusal is tried again, and edited notes update the post", async () => {
  const { w, make, stop } = world();
  const a = make();
  await a.look();
  w.releases.unshift(rel("v2", "## Added\n- X"));
  w.refuse = true;
  await expect(a.look()).rejects.toThrow("403");
  w.refuse = false;
  w.loseAnswer = true;
  await expect(a.look()).rejects.toThrow("502");
  await a.look();
  expect(w.posts.length).toBe(1);
  w.releases[0] = rel("v2", "## Added\n- Y");
  await a.look();
  expect(w.posts.length).toBe(1);
  expect(JSON.stringify(w.posts[0]!.body)).toContain("- Y");
  stop();
});
test("a damaged state file stops the look and posts nothing", async () => {
  const { w, make, stateFile, stop } = world();
  writeFileSync(stateFile, "{");
  w.releases.unshift(rel("v2", ""));
  await expect(make().look()).rejects.toThrow();
  expect(w.posts.length).toBe(0);
  stop();
});
