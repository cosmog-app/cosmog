import type { TKey } from "../../../i18n";
import type { ObjectTag } from "../../../types";

// Mirrors src-tauri/src/object_tags.rs.
export const MAX_TAGS = 10;
export const MAX_KEY = 128;
export const MAX_VALUE = 256;
const ALLOWED = /^[\p{L}\p{N}\p{Z}+\-=._:/@]*$/u;

/** Tags S3 itself manages: shown, never editable. */
export const isSystemTag = (key: string) => key.slice(0, 4).toLowerCase() === "aws:";

const sameTag = (a: ObjectTag, b: ObjectTag) => a.key === b.key && a.value === b.value;
export const sameTags = (a: ObjectTag[], b: ObjectTag[]) =>
  a.length === b.length && a.every((x) => b.some((y) => sameTag(x, y)));

/** Rows left completely blank are ignored. */
export const filledTags = (rows: ObjectTag[]): ObjectTag[] =>
  rows.filter((r) => r.key !== "" || r.value !== "").map(({ key, value }) => ({ key, value }));

/** First problem of one row, or null. Tags unchanged since loading are only checked for duplicates. */
export function tagProblem(row: ObjectTag, rows: ObjectTag[], loaded: ObjectTag[]): TKey | null {
  if (row.key === "" && row.value === "") return null;
  if (row.key !== "" && rows.filter((r) => r.key === row.key).length > 1) return "tags.rule.duplicate";
  if (loaded.some((l) => sameTag(l, row))) return null;
  if (!row.key.trim()) return "tags.rule.keyRequired";
  if (isSystemTag(row.key)) return "tags.rule.reserved";
  // .length counts UTF-16 units, as S3 does.
  if (row.key.length > MAX_KEY) return "tags.rule.keyTooLong";
  if (row.value.length > MAX_VALUE) return "tags.rule.valueTooLong";
  if (!ALLOWED.test(row.key) || !ALLOWED.test(row.value)) return "tags.rule.characters";
  return null;
}
