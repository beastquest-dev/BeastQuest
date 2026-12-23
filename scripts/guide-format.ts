/** On-disk contract shared by the converter and both publishing checks. */
export const MARKER = ["BQ", "PRIVATE", "GUIDE", "ae71c945"].join("::");
export const LIMIT = 4 * 1024 * 1024;
export const KINDS = ["item", "quest", "monster", "class", "map", "general", "reputation"] as const;
export type Kind = typeof KINDS[number];

export interface Entry {
  kind: Kind;
  ids?: number[];
  name: string;
  topic: string;
  advice: string;
  source_file: string;
  source_date: string;
  claim: "fact" | "opinion";
}

export interface Pack {
  version: number;
  marker: string;
  private_terms: string[];
  entries: Entry[];
}

function text(value: unknown, cap = 256): value is string {
  return typeof value === "string" && value.isWellFormed() && value.trim() !== "" && Buffer.byteLength(value) <= cap &&
    !/[\x00-\x1f\x7f-\x9f]/.test(value);
}

export function validEntry(e: Entry): boolean {
  return Object.keys(e).every(k => ["kind", "ids", "name", "topic", "advice", "source_file", "source_date", "claim"].includes(k)) &&
    KINDS.includes(e.kind) && text(e.name) && text(e.topic) && text(e.advice, 4096) &&
    text(e.source_file) && !/[\\/]/.test(e.source_file) &&
    typeof e.source_date === "string" && /^\d{4}-\d{2}-\d{2}$/.test(e.source_date) && Number.isFinite(Date.parse(e.source_date)) &&
    new Date(e.source_date).toISOString().startsWith(e.source_date) &&
    (e.claim === "opinion" || e.claim === "fact") &&
    (e.ids === undefined || (Array.isArray(e.ids) && e.ids.length <= 64 &&
      e.ids.every(id => Number.isInteger(id) && id > 0 && id <= 2147483647)));
}

export function validate(pack: Pack): void {
  if (!Object.keys(pack).every(k => ["version", "marker", "private_terms", "entries"].includes(k)) ||
      pack.version !== 1 || pack.marker !== MARKER || !Array.isArray(pack.private_terms) ||
      !pack.private_terms.length || pack.private_terms.length > 64 || !pack.private_terms.every(t => text(t)) ||
      !Array.isArray(pack.entries) || !pack.entries.every(validEntry)) throw new Error("Invalid guide pack");
}
