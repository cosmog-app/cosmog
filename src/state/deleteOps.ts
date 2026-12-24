import { createStore, produce } from "solid-js/store";
import { cancelBulkOp } from "../api/bulk";
import type { ObjectSelection } from "../types";

// Live delete ops shown in the bottom bar and used to dim rows being deleted.
export type DeleteOpState = "starting" | "running" | "canceling" | "done" | "failed" | "canceled";

export interface DeleteOp {
  id: string;
  kind: "folder" | "selection";
  accountId: string;
  bucket: string;
  /** Folder prefix for folder ops; empty for selection ops. */
  prefix: string;
  deleted: number;
  failed: number;
  total: number | null;
  /** Ops with folders: keys found so far. */
  found: number | null;
  /** Files in a single batch have nothing to stop between. */
  cancelable: boolean;
  state: DeleteOpState;
}

const REMOVE_AFTER_MS = 2500;
const ACTIVE: DeleteOpState[] = ["starting", "running", "canceling"];

const [ops, setOps] = createStore<DeleteOp[]>([]);
export { ops as deleteOps };

// Non-reactive side data: what selection ops cover, backend op ids of folder deletes.
const covered = new Map<string, { keys: Set<string>; prefixes: string[] }>();
const backendIds = new Map<string, string>();
const cancelFlags = new Set<string>();

let seq = 0;
export function startDeleteOp(init: Pick<DeleteOp, "kind" | "accountId" | "bucket" | "prefix" | "cancelable"> & { selection?: ObjectSelection }): string {
  const id = `del-${++seq}`;
  const sel = init.selection;
  if (sel) covered.set(id, { keys: new Set(sel.keys), prefixes: sel.prefixes });
  setOps(ops.length, {
    id, kind: init.kind, accountId: init.accountId, bucket: init.bucket, prefix: init.prefix,
    cancelable: init.cancelable, deleted: 0, failed: 0, found: null, total: sel && !sel.prefixes.length ? sel.keys.length : null, state: "starting",
  });
  return id;
}

export function updateDeleteOp(id: string, patch: Partial<Pick<DeleteOp, "deleted" | "failed" | "found" | "state">>) {
  setOps(produce((list) => {
    const op = list.find((o) => o.id === id);
    // Keep "canceling" until the op actually ends.
    if (op && ACTIVE.includes(op.state)) {
      const state = op.state === "canceling" && patch.state === "running" ? "canceling" : patch.state;
      Object.assign(op, patch, state ? { state } : {});
    }
  }));
}

/** Marks the op finished and drops its row after a short moment. */
export function finishDeleteOp(id: string, state: "done" | "failed" | "canceled") {
  updateDeleteOp(id, { state });
  setTimeout(() => {
    setOps((list) => list.filter((o) => o.id !== id));
    covered.delete(id);
    backendIds.delete(id);
    cancelFlags.delete(id);
  }, REMOVE_AFTER_MS);
}

/** Folder deletes learn the backend id from Started; a cancel requested earlier fires then. */
export function setBackendId(id: string, backendId: string) {
  backendIds.set(id, backendId);
  if (cancelFlags.has(id)) void cancelBulkOp(backendId).catch(() => {});
}

export const isCancelRequested = (id: string) => cancelFlags.has(id);

export function cancelDeleteOp(id: string) {
  cancelFlags.add(id);
  updateDeleteOp(id, { state: "canceling" });
  const backendId = backendIds.get(id);
  if (backendId) void cancelBulkOp(backendId).catch(() => {});
}

export const isDeleteOpActive = (op: DeleteOp) => ACTIVE.includes(op.state);

function covers(id: string, key: string): boolean {
  const c = covered.get(id);
  return !!c && (c.keys.has(key) || c.prefixes.some((p) => key.startsWith(p)));
}

/** True while a running op covers `key` (a file key or a folder prefix). */
export function isKeyDeleting(accountId: string, bucket: string, key: string): boolean {
  for (const op of ops) {
    if (!isDeleteOpActive(op) || op.accountId !== accountId || op.bucket !== bucket) continue;
    if (op.kind === "folder" ? key.startsWith(op.prefix) : covers(op.id, key)) return true;
  }
  return false;
}
