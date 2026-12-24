import { invoke, Channel } from "@tauri-apps/api/core";
import type { BucketRef, BulkDownloadOutcome, BulkDownloadProgress, ObjectSelection, MoveCopyOp, MoveCopyPlan } from "../types";

function channel<T>(cb: (v: T) => void): Channel<T> {
  const ch = new Channel<T>();
  ch.onmessage = cb;
  return ch;
}

// `opId` is ours, so cancelBulkOp(opId) works from the first moment.
export const moveCopyPlan = (
  opId: string, op: MoveCopyOp, src: BucketRef, source: ObjectSelection, dst: BucketRef, dstPrefix: string,
  onFound: (n: number) => void,
): Promise<MoveCopyPlan> =>
  invoke("move_copy_plan", { opId, op, src, source, dst, dstPrefix, onFound: channel(onFound) });

/** Resolves when every file has ended. */
export const moveCopyStart = (
  opId: string, onExisting: "skip" | "overwrite", onProgress: (p: BulkDownloadProgress) => void,
): Promise<BulkDownloadOutcome> =>
  invoke("move_copy_start", { opId, onExisting, onProgress: channel(onProgress) });
