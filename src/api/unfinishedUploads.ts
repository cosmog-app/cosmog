import { invoke, Channel } from "@tauri-apps/api/core";
import type { StaleUploads, UnfinishedUploadsPage, UploadsCleanupResult } from "../types";

interface UploadRef { key: string; upload_id: string }

export const listUnfinishedUploads = (
  accountId: string, bucket: string, continuation?: string | null,
): Promise<UnfinishedUploadsPage> =>
  invoke("list_multipart_uploads", { accountId, bucket, continuation: continuation ?? null });

/** One provider request per upload, at most 100 at once; null where the size is not known. */
export const unfinishedUploadSizes = (
  accountId: string, bucket: string, uploads: UploadRef[],
): Promise<Array<number | null>> =>
  invoke("multipart_upload_sizes", { accountId, bucket, uploads });

/** Rejects with `conflict` when Cosmog still needs the upload. */
export const removeUnfinishedUpload = (accountId: string, bucket: string, upload: UploadRef): Promise<void> =>
  invoke("abort_multipart_upload", { accountId, bucket, upload });

// `opId` is ours, so cancelBulkOp(opId) works from the first moment.
export const countStaleUploads = (
  opId: string, accountId: string, bucket: string, olderThanSecs: number,
): Promise<StaleUploads> =>
  invoke("count_stale_multiparts", { opId, accountId, bucket, olderThanSecs });

export function removeStaleUploads(
  opId: string, accountId: string, bucket: string, cutoff: number, onProgress: (p: [number, number]) => void,
): Promise<UploadsCleanupResult> {
  const ch = new Channel<[number, number]>();
  ch.onmessage = onProgress;
  return invoke("cleanup_stale_multiparts", { opId, accountId, bucket, cutoff, onProgress: ch });
}
