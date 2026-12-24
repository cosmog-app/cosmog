import { createSignal } from "solid-js";
import { cancelBulkOp } from "../api/bulk";
import { removeStaleUploads } from "../api/unfinishedUploads";
import type { UploadsCleanupResult } from "../types";

interface Cleanup { opId: string; accountId: string; bucket: string; done: number; total: number | null; canceling: boolean }

// Outlives the dialog, so closing it neither stops nor hides a running cleanup. One at a time.
const [cleanup, setCleanup] = createSignal<Cleanup | null>(null);
export { cleanup as uploadsCleanup };

export async function runUploadsCleanup(accountId: string, bucket: string, cutoff: number): Promise<UploadsCleanupResult> {
  const opId = crypto.randomUUID();
  setCleanup({ opId, accountId, bucket, done: 0, total: null, canceling: false });
  try {
    return await removeStaleUploads(opId, accountId, bucket, cutoff, ([done, total]) =>
      setCleanup((c) => (c?.opId === opId ? { ...c, done, total } : c)));
  } finally {
    setCleanup(null);
  }
}

export function cancelUploadsCleanup() {
  const c = cleanup();
  if (!c) return;
  setCleanup({ ...c, canceling: true });
  void cancelBulkOp(c.opId).catch(() => {});
}
