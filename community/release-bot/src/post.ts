/** Turns one GitHub release into the Discord post. Pure: the same release always gives the same post. */

export interface Release {
  readonly tag_name: string;
  readonly name: string | null;
  readonly body: string | null;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly html_url: string;
  readonly assets: readonly { readonly name: string; readonly state: string; readonly browser_download_url: string }[];
}

/** Discord allows 4000 characters across the whole post. */
const LIMIT = 3_800;
const KINDS: readonly (readonly [RegExp, string])[] = [
  [/^(added|new|features?|what'?s new)\b/i, "✨ Added"],
  [/^(changed|changes|improved|improvements?|better|faster)\b/i, "🔧 Changed"],
  [/^(fixed|fixes|bug ?fixes)\b/i, "🛠️ Fixed"],
  [/^removed\b/i, "🗑️ Removed"],
  [/^(known (issues|problems)|still broken|heads up)\b/i, "⚠️ Known issues"],
];
const SKIP = /^(install|download|something broke|how to|requirements|what you need|credits?|checksums?|full changelog|new contributors|before you)/i;

interface Section {
  readonly title: string;
  readonly lines: string[];
}

function clean(body: string): string {
  return body
    .replace(/\r\n?/g, "\n")
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, "")
    .replace(/<\/?[a-z][^>\n]*>/gi, "")
    .replace(/\[([^\]]+)\]\((?!https:\/\/)[^)]*\)/g, "$1")
    .replace(/^> ?(\[![A-Z]+\])?/gm, "");
}

/** The text before the first heading, then one section per heading. */
export function sections(body: string): { intro: string; found: Section[] } {
  const intro: string[] = [];
  const found: Section[] = [];
  let into = intro;
  for (const raw of clean(body).split("\n")) {
    const heading = /^#{1,6}\s+(.*?)\s*#*$/.exec(raw);
    if (heading !== null) {
      const title = heading[1]!.replace(/[*_`]/g, "").replace(/^[^\p{L}\p{N}]+/u, "");
      found.push({ title, lines: (into = []) });
    } else into.push(raw.replace(/^(\s*)[*+] /, "$1- ").trimEnd());
  }
  const tidy = (x: string[]) => x.join("\n").replace(/\n{3,}/g, "\n\n").trim();
  return { intro: tidy(intro).split("\n\n")[0] ?? "", found: found.map((s) => ({ title: s.title, lines: tidy(s.lines).split("\n").filter((l) => l !== "") })) };
}

/** Known kinds in a fixed order with their items joined; with none, the notes' own headings. */
function blocks(found: readonly Section[]): { title: string; lines: string[] }[] {
  const known = KINDS.map(([is, title]) => ({ title, lines: found.filter((s) => is.test(s.title)).flatMap((s) => s.lines) })).filter((b) => b.lines.length > 0);
  return known.length > 0 ? known : found.filter((s) => !SKIP.test(s.title) && s.lines.length > 0).map((s) => ({ title: s.title, lines: s.lines }));
}

const text = (content: string) => ({ type: 10, content });
const line = { type: 14, divider: true, spacing: 2 };
const link = (label: string, url: string) => ({ type: 2, style: 5, label, url });

export const dmg = (r: Release) => r.assets.find((a) => a.state === "uploaded" && /\.dmg$/i.test(a.name));

export function releasePost(r: Release, site: string) {
  const version = r.tag_name.replace(/^v/, "");
  const { intro, found } = sections(r.body ?? "");
  const head = `# BeastQuest ${version} is here${intro === "" ? "" : `\n${intro.slice(0, 500)}`}`;
  const foot = `-# Already have BeastQuest? Quit it, then drag the new one onto Applications. With Homebrew: \`brew upgrade --cask beastquest\``;
  const more = "-# There's more in the full notes.";
  let room = LIMIT - head.length - foot.length - more.length;
  let cut = false;
  const parts = [];
  for (const b of blocks(found)) {
    const kept: string[] = [];
    room -= b.title.length + 5;
    for (const l of b.lines) {
      if (cut || l.length + 1 > room) {
        cut = true;
        break;
      }
      room -= l.length + 1;
      kept.push(l);
    }
    if (kept.length > 0) parts.push(text(`### ${b.title}\n${kept.join("\n")}`));
  }
  if (cut || parts.length === 0) parts.push(text(more));
  return {
    flags: 1 << 15,
    allowed_mentions: { parse: [] },
    components: [
      {
        type: 17,
        accent_color: 0xffe08a,
        components: [
          { type: 12, items: [{ media: { url: "attachment://banner.png" }, description: "The BeastQuest castle at night in front of a huge amber eye." }] },
          text(head),
          line,
          ...parts,
          line,
          { type: 1, components: [link("Download for Mac", dmg(r)?.browser_download_url ?? r.html_url), link("Full notes", r.html_url), link("See the features", site)] },
          text(foot),
        ],
      },
    ],
  };
}
