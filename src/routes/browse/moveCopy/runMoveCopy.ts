import { moveCopyStart } from "../../../api/moveCopy";
import { finishDownloadOp, startDownloadOp, updateDownloadOp } from "../../../state/downloadOps";
import { notifyLanded } from "../../../state/landed";
import { toast, errMsg } from "../../../state/toast";
import { notify } from "../../../utils/notify";
import { t, tp, type PluralKey, type TKey } from "../../../i18n";
import type { BucketRef, MoveCopyJob, MoveCopyPlan } from "../../../types";
import { parentOf } from "./place";

/** Runs an accepted plan to its end and reports the result once. Never throws. */
export async function runMoveCopy(a: {
  opId: string; job: MoveCopyJob; name: string; plan: MoveCopyPlan; dst: BucketRef; dstPrefix: string; onExisting: "skip" | "overwrite";
}): Promise<void> {
  const { op, src, source } = a.job;
  startDownloadOp({ id: a.opId, name: a.name, bucket: a.dst.bucket, kind: op, files: a.plan.files, bytes: a.plan.bytes });
  try {
    const r = await moveCopyStart(a.opId, a.onExisting, (p) => updateDownloadOp(a.opId, p));
    updateDownloadOp(a.opId, r);
    finishDownloadOp(a.opId, r.canceled ? "canceled" : r.stopped || r.failed ? "failed" : "done");
    const partial = t(`moveCopy.end.partial.${op}` as TKey, { done: r.done, total: r.files });
    if (r.canceled) {
      toast.info(t(`moveCopy.end.canceled.${op}` as TKey), partial);
    } else if (r.stopped) {
      toast.warn(`${partial}. ${errMsg(r.stopped)}`, t(`moveCopy.end.stopped.${op}` as TKey));
    } else if (r.failed) {
      const why = r.first_error ? ` ${r.first_error.key}: ${errMsg(r.first_error.error)}` : "";
      toast.warn(`${tp(`moveCopy.end.failed.${op}` as PluralKey, r.failed)}${why}`, partial);
    } else {
      notify(
        tp(`moveCopy.end.done.${op}` as PluralKey, r.done),
        r.skipped ? tp("bulkDownload.end.kept", r.skipped) : `${a.dst.bucket}/${a.dstPrefix}`,
      );
    }
  } catch (e) {
    finishDownloadOp(a.opId, "failed");
    toast.err(e);
  }
  // Also after a failure: some files may have gone through.
  notifyLanded(a.dst.account_id, a.dst.bucket, a.dstPrefix, "end");
  if (op === "move") notifyLanded(src.account_id, src.bucket, parentOf(source.keys[0] ?? source.prefixes[0]), "end");
}
