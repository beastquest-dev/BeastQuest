#!/usr/bin/env bun
/**
 * Counts which script API types and members the community C# scripts use, and writes docs/skua-api/SPEC.md.
 *
 * The API is described in docs/skua-api/Declarations.cs, our own file, inferred from call sites. Usage.cs
 * compiles every script against it with Roslyn, so the counts are what the compiler resolved, not text matches.
 * No Skua file is read or referenced. Scripts are only read, never run.
 *
 * Usage:
 *   bun scripts/skua-api-usage.ts                  # check that SPEC.md matches the scripts
 *   bun scripts/skua-api-usage.ts --write          # write SPEC.md again
 *   bun scripts/skua-api-usage.ts --json           # print the counts
 *   options: --scripts <dir>  (default ~/Documents/BeastQuest/Scripts/skua-cs/auqw__Scripts)
 *
 * Needs the .NET 11 SDK. A full run takes about 20 seconds.
 */

import { createHash } from "node:crypto";
import { readLimited, writeAtomic } from "./safe-file.ts";
import { existsSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { join, relative, resolve } from "node:path";

export const API_DIR = resolve(import.meta.dir, "../docs/skua-api");
export const SPEC = join(API_DIR, "SPEC.md");
export const DEFAULT_SCRIPTS = join(homedir(), "Documents/BeastQuest/Scripts/skua-cs/auqw__Scripts");

export interface Raw {
  scripts: number;
  errors: { file: string; line: number; id: string; message: string; text: string }[];
  /** Symbol id to script to number of uses. */
  uses: Record<string, Record<string, number>>;
  /** Script to every file it includes, directly or not. */
  includes: Record<string, string[]>;
  declared: { id: string; ns: string; type: string | null; line: string }[];
}

export interface Entry {
  id: string;
  signature: string;
  behavior: string;
  /** What the call sites leave open; empty when nothing. */
  unclear: string;
  /** Scripts that use it in their own text. */
  scripts: number;
  /** The same plus scripts that include one of those. */
  reach: number;
  uses: number;
}

export interface ApiType extends Entry {
  ns: string;
  members: Entry[];
}

/** Compiles the scripts and returns what the compiler resolved. */
export async function analyze(scripts: string, declarations = join(API_DIR, "Declarations.cs")): Promise<Raw> {
  const run = Bun.spawn(["dotnet", "run", join(API_DIR, "Usage.cs"), "--", resolve(scripts), resolve(declarations)], {
    cwd: API_DIR,
    stdout: "pipe",
    stderr: "pipe",
  });
  const [out, err, code] = await Promise.all([new Response(run.stdout).text(), new Response(run.stderr).text(), run.exited]);
  if (code !== 0) throw new Error(`the analyzer failed (${code}):\n${err || out}`);
  return JSON.parse(out) as Raw;
}

/** Splits "signature; // behavior ? open question" the way Declarations.cs is written. */
export function splitLine(line: string): { signature: string; behavior: string; unclear: string } {
  const at = line.indexOf(" // ");
  const comment = at < 0 ? "" : line.slice(at + 4).trim();
  const mark = comment.startsWith("? ") ? 0 : comment.indexOf(" ? ");
  const signature = (at < 0 ? line : line.slice(0, at))
    .replace(/^public (?!static (?:class|T|string|bool|void|DialogResult))/, "")
    .replace(/^public /, "")
    .replace(/ (?:=> [^;]+;|\{ \})$/, "")
    .replace(/[;,]$/, "")
    .trim();
  return {
    signature,
    behavior: (mark < 0 ? comment : comment.slice(0, mark)).trim(),
    unclear: mark < 0 ? "" : comment.slice(mark).replace(/^ ?\? /, "").trim(),
  };
}

export function buildTypes(raw: Raw): ApiType[] {
  const includedBy = new Map<string, string[]>();
  for (const [script, files] of Object.entries(raw.includes))
    for (const file of files) includedBy.set(file, [...(includedBy.get(file) ?? []), script]);

  const entry = (id: string, line: string, ids: string[]): Entry => {
    const files = new Set<string>();
    let uses = 0;
    for (const one of ids)
      for (const [file, n] of Object.entries(raw.uses[one] ?? {})) {
        files.add(file);
        uses += n;
      }
    const reach = new Set(files);
    for (const file of files) for (const script of includedBy.get(file) ?? []) reach.add(script);
    return { id, ...splitLine(line), scripts: files.size, reach: reach.size, uses };
  };
  const order = (a: Entry, b: Entry) =>
    b.scripts - a.scripts || b.reach - a.reach || b.uses - a.uses || (a.id < b.id ? -1 : 1);

  return raw.declared
    .filter((d) => d.id.startsWith("T:"))
    .map((type) => {
      const members = raw.declared.filter((d) => d.type === type.id);
      return {
        ...entry(type.id, type.line, [type.id, ...members.map((m) => m.id)]),
        ns: type.ns,
        members: members.map((m) => entry(m.id, m.line, [m.id])).sort(order),
      };
    })
    .sort(order);
}

/** Problems that make the spec wrong, whatever its text says. */
export function problems(raw: Raw, types: ApiType[]): string[] {
  const found: string[] = [];
  const known = new Set(raw.declared.map((d) => d.id));
  for (const id of Object.keys(raw.uses)) if (!known.has(id)) found.push(`used but not described: ${id}`);
  for (const type of types) {
    if (!type.behavior && !type.unclear) found.push(`no description: ${type.id}`);
    if (type.scripts === 0 && !type.unclear) found.push(`described but unused, and not marked unclear: ${type.id}`);
    for (const m of type.members) {
      if (!m.behavior && !m.unclear) found.push(`no description: ${m.id}`);
      if (m.scripts === 0 && !m.behavior.startsWith("Implements ")) found.push(`described but unused: ${m.id}`);
    }
  }
  return found;
}

/** One hash over every script's path and bytes, so a changed library is told apart from a changed spec. */
export function scriptsDigest(scripts: string): string {
  const files = readdirSync(scripts, { recursive: true, withFileTypes: true })
    .filter((e) => e.isFile() && /\.cs$/i.test(e.name))
    .map((e) => join(e.parentPath, e.name))
    .sort();
  const hash = createHash("sha256");
  for (const file of files) hash.update(`${relative(scripts, file)}\0`).update(readLimited(file)).update("\0");
  return hash.digest("hex").slice(0, 16);
}

export const digestOf = (spec: string): string | undefined => spec.match(/Library digest: `([0-9a-f]+)`/)?.[1];

const cell = (s: string) => s.replaceAll("|", "\\|");
/** Keep table cells on one line and encode markup before Markdown can interpret it. */
function literal(value: string, filename = false): string {
  const text = value.replace(/[\r\n\u2028\u2029]+/g, " ");
  if (filename && !/[`|\\]/.test(text)) return "`" + text + "`";
  return cell(text.replace(/[`\\<>!&*_~@#]|\[(?!\](?![\[(]))|:(?=\/\/)|(?<=www)\./gi,
    c => "&#" + c.charCodeAt(0) + ";"));
}

const anchor = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
const typeName = (t: ApiType) => t.signature.match(/(?:interface|class|enum|void) (\w+(?:<\w+>)?)/)?.[1] ?? t.signature;
const describe = (e: Entry) => [e.behavior, e.unclear && `**UNCLEAR:** ${e.unclear}`].filter(Boolean).join(" ");

export function render(raw: Raw, types: ApiType[], digest: string, notes: string): string {
  const members = types.flatMap((t) => t.members);
  const unclear = [...types, ...members].filter((e) => e.unclear).length;
  const heading = (t: ApiType) => `${typeName(t)} (${t.ns})`;
  const out = [
    "# C# script API: what community scripts use",
    "",
    "Generated by `bun scripts/skua-api-usage.ts --write`. Edit [Declarations.cs](Declarations.cs) or [notes.md](notes.md), not this file.",
    "",
    "**Clean room.** Everything here is inferred from the community scripts' own call sites, from compiler errors, and from our runner and its tests. No Skua source, binary or documentation was opened. Whoever writes the library from this spec must not open any either.",
    "",
    `- ${raw.scripts} scripts were compiled. Library digest: \`${digest}\``,
    `- ${types.length} types and ${members.length} members. ${unclear} entries carry an **UNCLEAR** mark for what the scripts do not settle.`,
    "- **Scripts** counts the files that use an entry in their own text, and is the sort order. **Reach** adds the scripts that include such a file: a member with 1 script and a high reach is used by a shared file such as `CoreBots.cs`, so it has to work for almost everything.",
    "- A type's count covers the type name and all of its members.",
    "- [Declarations.cs](Declarations.cs) holds the same API as one C# file that compiles. Apart from the scripts listed under [Scripts that do not compile](#scripts-that-do-not-compile), every script compiles against it.",
    "",
    notes.trim(),
    "",
    "## Types by use",
    "",
    "| Type | Scripts | Reach | Members |",
    "|---|---:|---:|---:|",
    ...types.map((t) => `| [${typeName(t)}](#${anchor(heading(t))}) | ${t.scripts} | ${t.reach} | ${t.members.length} |`),
    "",
  ];
  for (const t of types) {
    out.push(`<a id="${anchor(heading(t))}"></a>`, "", `## ${heading(t)}`, "", `\`${t.signature}\`: ${t.scripts} scripts, reach ${t.reach}.`, "", describe(t), "");
    if (t.members.length === 0) continue;
    out.push("| Member | Scripts | Reach | Behavior |", "|---|---:|---:|---|");
    for (const m of t.members) out.push(`| \`${cell(m.signature)}\` | ${m.scripts} | ${m.reach} | ${cell(describe(m))} |`);
    out.push("");
  }
  const byFile = Map.groupBy(raw.errors, (e) => e.file);
  out.push(
    "## Scripts that do not compile",
    "",
    "These fail for reasons in the script itself, such as a missing include or a placeholder name in a template. No API would fix them.",
    "",
    "| Script | First error |",
    "|---|---|",
    ...[...byFile].map(([file, errors]) => `| ${literal(file, true)} | line ${errors[0].line}: ${literal(errors[0].message)} |`),
    "",
  );
  return out.join("\n");
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const at = args.indexOf("--scripts");
  const scripts = at >= 0 ? args[at + 1] : DEFAULT_SCRIPTS;
  const unknown = args.filter((a, i) => !["--write", "--json", "--scripts"].includes(a) && !(at >= 0 && i === at + 1));
  if (unknown.length > 0 || !scripts || !existsSync(scripts)) {
    console.error(unknown.length > 0 ? `unknown option: ${unknown.join(" ")}` : `no scripts folder: ${scripts}`);
    process.exit(2);
  }
  const raw = await analyze(scripts);
  const types = buildTypes(raw);
  const wrong = problems(raw, types);
  for (const p of wrong) console.error(p);
  if (args.includes("--json")) {
    console.log(JSON.stringify(types, null, 2));
  } else {
    const digest = scriptsDigest(scripts);
    const spec = render(raw, types, digest, readLimited(join(API_DIR, "notes.md")).toString("utf8"));
    const broken = new Set(raw.errors.map((e) => e.file)).size;
    const summary = `${raw.scripts} scripts, ${types.length} types, ${types.flatMap((t) => t.members).length} members, ${broken} scripts do not compile`;
    if (args.includes("--write")) {
      writeAtomic(SPEC, spec);
      console.log(`wrote docs/skua-api/SPEC.md: ${summary}`);
    } else {
      const current = existsSync(SPEC) ? readLimited(SPEC).toString("utf8") : "";
      if (current !== spec) {
        console.error(
          digestOf(current) === digest
            ? "SPEC.md does not match the declarations; run with --write"
            : "the script library changed since SPEC.md was written; run with --write and review the difference",
        );
        process.exit(1);
      }
      console.log(`SPEC.md matches: ${summary}`);
    }
  }
  if (wrong.length > 0) process.exit(1);
}
