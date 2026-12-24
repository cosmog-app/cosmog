import { createStore, produce } from "solid-js/store";
import { cancelBulkOp } from "../api/bulk";
import type { BulkDownloadProgress, MoveCopyOp } from "../types";

// Folder and multi-file downloads, moves and copies shown in the bottom bar.
export type DownloadOpState = "running" | "canceling" | "done" | "failed" | "canceled";

export interface DownloadOp {
  id: string;
  /** Folder name; empty for selected files. */
  name: string;
  /** Destination bucket for a move or copy. */
  bucket: string;
  /** Unset for a download. */
  kind?: MoveCopyOp;
  state: DownloadOpState;
  progress: BulkDownloadProgress;
}

const REMOVE_AFTER_MS = 2500;

const [ops, setOps] = createStore<DownloadOp[]>([]);
export { ops as downloadOps };

const patch = (id: string, fn: (op: DownloadOp) => void) =>
  setOps(produce((list) => { const op = list.find((o) => o.id === id); if (op) fn(op); }));

export const isDownloadOpActive = (op: DownloadOp) => op.state === "running" || op.state === "canceling";
export const activeDownloadOps = () => ops.filter((o) => !o.kind && isDownloadOpActive(o));
export const activeMoveCopyOps = () => ops.filter((o) => o.kind && isDownloadOpActive(o));

export function startDownloadOp(op: Pick<DownloadOp, "id" | "name" | "bucket" | "kind"> & { files: number; bytes: number }) {
  const { files, bytes, ...rest } = op;
  // A row of the same download may still be fading out.
  dropDownloadOp(rest.id);
  setOps(ops.length, { ...rest, state: "running", progress: { files, bytes, done: 0, failed: 0, skipped: 0, bytes_done: 0 } });
}

export const updateDownloadOp = (id: string, progress: BulkDownloadProgress) =>
  patch(id, (op) => { op.progress = progress; });

/** Marks the op finished and drops its row after a short moment. */
export function finishDownloadOp(id: string, state: "done" | "failed" | "canceled") {
  patch(id, (op) => { op.state = state; });
  setTimeout(() => setOps((list) => list.filter((o) => o.id !== id || isDownloadOpActive(o))), REMOVE_AFTER_MS);
}

/** Paused: its saved job is shown in Transfers instead. */
export const dropDownloadOp = (id: string) => setOps((list) => list.filter((o) => o.id !== id));

export function cancelDownloadOp(id: string) {
  patch(id, (op) => { op.state = "canceling"; });
  void cancelBulkOp(id).catch(() => {});
}
