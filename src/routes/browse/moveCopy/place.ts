import type { BucketRef, ObjectSelection } from "../../../types";

/** Folder part of a file key or folder prefix, with its trailing "/". */
export const parentOf = (key: string) => key.replace(/\/$/, "").replace(/[^/]*$/, "");

export const baseOf = (key: string) => key.replace(/\/$/, "").split("/").pop() ?? "";

export const samePlace = (a: BucketRef, b: BucketRef) => a.account_id === b.account_id && a.bucket === b.bucket;

/** Why the selection cannot go to `prefix` of the same bucket; the backend checks again. */
export function placeProblem(source: ObjectSelection, prefix: string): "intoItself" | "sameFolder" | null {
  if (source.prefixes.some((p) => prefix.startsWith(p))) return "intoItself";
  if ([...source.keys, ...source.prefixes].some((k) => parentOf(k) === prefix)) return "sameFolder";
  return null;
}

/** The one selected item's name; empty when there are several. */
export function selectionName(source: ObjectSelection): string {
  const all = [...source.prefixes, ...source.keys];
  return all.length === 1 ? baseOf(all[0]) : "";
}
