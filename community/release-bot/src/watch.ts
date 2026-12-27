/** Reads GitHub's release list and keeps #releases in step with it. Each release is posted once. */

import { existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { type Release, dmg, releasePost } from "./post.ts";

export interface Options {
  readonly repo: string;
  readonly channelId: string;
  readonly site: string;
  readonly token: string;
  readonly stateFile: string;
  readonly banner: Uint8Array<ArrayBuffer>;
  readonly log: (line: string) => void;
  readonly github?: string;
  readonly discord?: string;
}
/** `message` is null for a release that was out before the watcher first ran, or that was posted by hand. */
type State = Record<string, { message: string | null; hash: string }>;

export class Watch {
  #etag = "";
  #me = "";
  constructor(private readonly o: Options) {}

  /** One look. Throws when something failed; the next look picks up where this one stopped. */
  async look(): Promise<void> {
    const r = await fetch(`${this.o.github ?? "https://api.github.com"}/repos/${this.o.repo}/releases?per_page=20`, {
      headers: { accept: "application/vnd.github+json", "user-agent": "beastquest-release-bot", ...(this.#etag === "" ? {} : { "if-none-match": this.#etag }) },
      signal: AbortSignal.timeout(20_000),
    });
    if (r.status === 304) return;
    if (!r.ok) throw new Error(`GitHub answered ${r.status}.`);
    const all = (await r.json()) as Release[];
    // Oldest first. A release waits until its download is really there, so nobody gets a dead button.
    const out = all.filter((x) => !x.draft && !x.prerelease).reverse();
    if (!existsSync(this.o.stateFile)) {
      this.#save(Object.fromEntries(out.map((x) => [x.tag_name, { message: null, hash: "" }])));
      this.o.log(`First run: ${out.length} earlier release(s) noted and not posted.`);
    }
    for (const x of out) if (dmg(x) !== undefined) await this.#one(x);
    this.#etag = r.headers.get("etag") ?? "";
  }

  async #one(x: Release): Promise<void> {
    const post = releasePost(x, this.o.site);
    const hash = Bun.hash(JSON.stringify(post)).toString(36);
    const known = this.#state()[x.tag_name];
    if (known !== undefined && (known.message === null || known.hash === hash)) return;
    // A lost answer may have posted after all, so look in the channel before saying it twice.
    const message = known?.message ?? (await this.#find(x.html_url));
    const path = `/channels/${this.o.channelId}/messages`;
    const done = message === null ? await this.#send("POST", path, post) : await this.#send("PATCH", `${path}/${message}`, post);
    this.#save({ ...this.#state(), [x.tag_name]: { message: done.id, hash } });
    this.o.log(`${x.tag_name}: ${message === null ? "posted" : "post updated"}.`);
  }

  async #find(url: string): Promise<string | null> {
    if (this.#me === "") this.#me = ((await this.#call("GET", "/users/@me")) as { id: string }).id;
    const seen = (await this.#call("GET", `/channels/${this.o.channelId}/messages?limit=50`)) as { id: string; author: { id: string }; components: unknown }[];
    return seen.find((m) => m.author.id === this.#me && JSON.stringify(m.components).includes(`"${url}"`))?.id ?? null;
  }

  #send(method: string, path: string, post: object): Promise<{ id: string }> {
    const form = new FormData();
    form.set("payload_json", JSON.stringify({ ...post, attachments: [{ id: 0, filename: "banner.png" }] }));
    form.set("files[0]", new Blob([this.o.banner], { type: "image/png" }), "banner.png");
    return this.#call(method, path, form) as Promise<{ id: string }>;
  }

  async #call(method: string, path: string, body?: FormData): Promise<unknown> {
    const r = await fetch((this.o.discord ?? "https://discord.com/api/v10") + path, {
      method,
      headers: { authorization: `Bot ${this.o.token}`, "user-agent": "DiscordBot (https://discord.com, 1.0)" },
      ...(body === undefined ? {} : { body }),
      redirect: "error",
      signal: AbortSignal.timeout(30_000),
    });
    if (r.ok) return r.json();
    const why = (await r.json().catch(() => ({}))) as { code?: number } | null;
    throw new Error(`Discord answered ${r.status} (code ${why?.code ?? 0}) to a ${method}.`);
  }

  #state(): State {
    return JSON.parse(readFileSync(this.o.stateFile, "utf8")) as State;
  }

  #save(s: State): void {
    writeFileSync(`${this.o.stateFile}.new`, JSON.stringify(s, null, 1));
    renameSync(`${this.o.stateFile}.new`, this.o.stateFile);
  }
}
