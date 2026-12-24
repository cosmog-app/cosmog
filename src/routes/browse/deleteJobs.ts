import { deleteFolder } from "../../api/bulk";
import { deleteObjects } from "../../api/objects";
import {
  finishDeleteOp, isCancelRequested, setBackendId, startDeleteOp, updateDeleteOp,
} from "../../state/deleteOps";
import type { ObjectSelection } from "../../types";

// S3 DeleteObjects limit per call.
const DELETE_BATCH = 1000;

export interface DeleteError { key: string; message: string }

export interface FolderDeleteOutcome {
  deleted: number;
  failed: number;
  firstError: DeleteError | null;
  canceled: boolean;
  /** Wire error of a hard failure mid-way; `deleted` counts what went before it. */
  error: string | null;
}

/** Backend streaming folder delete, mirrored into the delete ops store. Throws only if it never ran. */
export async function runFolderDelete(accountId: string, bucket: string, prefix: string): Promise<FolderDeleteOutcome> {
  const id = startDeleteOp({ kind: "folder", accountId, bucket, prefix, cancelable: true });
  try {
    const res = await deleteFolder(accountId, bucket, prefix, (e) => {
      if (e.kind === "started") {
        setBackendId(id, e.transfer_id);
        updateDeleteOp(id, { state: "running" });
      } else if (e.kind === "progress") {
        updateDeleteOp(id, { deleted: e.bytes_done, found: e.bytes_total, state: "running" });
      }
    });
    updateDeleteOp(id, { deleted: res.deleted, failed: res.failed, found: res.found });
    finishDeleteOp(id, res.canceled ? "canceled" : res.error || res.failed ? "failed" : "done");
    return {
      deleted: res.deleted, failed: res.failed, canceled: res.canceled, error: res.error,
      firstError: res.errors[0] ?? null,
    };
  } catch (e) {
    finishDeleteOp(id, "failed");
    throw e;
  }
}

export interface SelectionDeleteOutcome {
  deleted: number;
  failed: number;
  firstError: DeleteError | null;
  canceled: boolean;
  /** Set when a call failed as a whole; the rest was not tried. */
  error: unknown;
  /** Picks that are not completely gone. */
  left: ObjectSelection;
}

/** Files first, then folder by folder, as one op. Cancel stops between batches and inside folders. */
export async function runSelectionDelete(
  accountId: string, bucket: string, selection: ObjectSelection,
): Promise<SelectionDeleteOutcome> {
  const { keys, prefixes } = selection;
  const id = startDeleteOp({
    kind: "selection", accountId, bucket, prefix: "", selection,
    cancelable: keys.length > DELETE_BATCH || prefixes.length > 0,
  });
  const out: SelectionDeleteOutcome = {
    deleted: 0, failed: 0, firstError: null, canceled: false, error: null, left: { keys, prefixes },
  };
  const gone = new Set<string>();
  let found = keys.length;
  const show = (deleted = 0, more = 0) =>
    updateDeleteOp(id, { deleted: out.deleted + deleted, failed: out.failed, found: found + more, state: "running" });
  show();
  try {
    for (let i = 0; i < keys.length; i += DELETE_BATCH) {
      if (isCancelRequested(id)) { out.canceled = true; break; }
      const part = await deleteObjects(accountId, bucket, keys.slice(i, i + DELETE_BATCH));
      part.deleted.forEach((k) => gone.add(k));
      out.deleted += part.deleted.length;
      out.failed += part.errors.length;
      out.firstError ??= part.errors[0] ?? null;
      show();
    }
    for (const prefix of prefixes) {
      if (out.canceled || out.error) break;
      if (isCancelRequested(id)) { out.canceled = true; break; }
      let settled = false;
      const res = await deleteFolder(accountId, bucket, prefix, (e) => {
        // An event that arrives late must not count on top of the next folder.
        if (settled) return;
        if (e.kind === "started") setBackendId(id, e.transfer_id);
        else if (e.kind === "progress") show(e.bytes_done, e.bytes_total ?? 0);
      });
      settled = true;
      out.deleted += res.deleted;
      out.failed += res.failed;
      out.firstError ??= res.errors[0] ?? null;
      out.canceled = res.canceled;
      out.error = res.error;
      found += res.found;
      show();
      if (!res.failed && !res.canceled && !res.error) gone.add(prefix);
    }
  } catch (e) {
    out.error = e;
  }
  out.left = { keys: keys.filter((k) => !gone.has(k)), prefixes: prefixes.filter((p) => !gone.has(p)) };
  finishDeleteOp(id, out.canceled ? "canceled" : out.error || out.failed ? "failed" : "done");
  return out;
}
