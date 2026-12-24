import { bulkDownloadStart } from "../../../api/bulkDownload";
import { finishDownloadOp, startDownloadOp, updateDownloadOp } from "../../../state/downloadOps";
import { toast, errMsg } from "../../../state/toast";
import { notify } from "../../../utils/notify";
import { t, tp } from "../../../i18n";
import type { BulkDownloadPlan } from "../../../types";

/** Runs an accepted plan to its end and reports the result once, not per file. */
export async function runBulkDownload(a: {
  opId: string; name: string; bucket: string; plan: BulkDownloadPlan; dest: string; destName: string; onExisting: "skip" | "overwrite";
}): Promise<void> {
  startDownloadOp({ id: a.opId, name: a.name, bucket: a.bucket, files: a.plan.files, bytes: a.plan.bytes });
  try {
    const r = await bulkDownloadStart(a.opId, a.dest, a.onExisting, (p) => updateDownloadOp(a.opId, p));
    updateDownloadOp(a.opId, r);
    finishDownloadOp(a.opId, r.canceled ? "canceled" : r.stopped || r.failed ? "failed" : "done");
    const saved = t("bulkDownload.end.saved", { done: r.done, total: r.files });
    if (r.canceled) {
      toast.info(t("bulkDownload.end.canceled"), saved);
    } else if (r.stopped) {
      toast.warn(`${saved}. ${errMsg(r.stopped)}`, t("bulkDownload.end.stopped"));
    } else if (r.failed) {
      const why = r.first_error ? ` ${r.first_error.key}: ${errMsg(r.first_error.error)}` : "";
      toast.warn(`${tp("bulkDownload.end.failed", r.failed)}${why}`, saved);
    } else {
      notify(tp("bulkDownload.end.done", r.done), r.skipped ? tp("bulkDownload.end.kept", r.skipped) : a.destName);
    }
  } catch (e) {
    finishDownloadOp(a.opId, "failed");
    toast.err(e);
  }
}
