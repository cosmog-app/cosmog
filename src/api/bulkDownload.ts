import { invoke, Channel } from "@tauri-apps/api/core";
import type { BulkDownloadOutcome, BulkDownloadPlan, BulkDownloadProgress, BulkDownloadSource } from "../types";

function channel<T>(cb: (v: T) => void): Channel<T> {
  const ch = new Channel<T>();
  ch.onmessage = cb;
  return ch;
}

// `opId` is ours, so cancelBulkOp(opId) works from the first moment.
export const bulkDownloadPlan = (
  opId: string, accountId: string, bucket: string, source: BulkDownloadSource, onFound: (n: number) => void,
): Promise<BulkDownloadPlan> =>
  invoke("bulk_download_plan", { opId, accountId, bucket, source, onFound: channel(onFound) });

export const bulkDownloadCheck = (opId: string, localRoot: string): Promise<{ existing: number; blocked: number }> =>
  invoke("bulk_download_check", { opId, localRoot });

/** Resolves when every file has ended. */
export const bulkDownloadStart = (
  opId: string, localRoot: string, onExisting: "skip" | "overwrite", onProgress: (p: BulkDownloadProgress) => void,
): Promise<BulkDownloadOutcome> =>
  invoke("bulk_download_start", { opId, localRoot, onExisting, onProgress: channel(onProgress) });

/** Android only: pick where to save; rejects with code "canceled" when dismissed. */
export const bulkDownloadPickTree = (): Promise<{ uri: string; display_name: string }> =>
  invoke("bulk_download_pick_tree");
