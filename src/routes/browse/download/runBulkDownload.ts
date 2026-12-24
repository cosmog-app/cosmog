import { bulkDownloadResume, bulkDownloadStart } from "../../../api/bulkDownload";
import { refreshDownloadJobs } from "../../../state/downloadJobs";
import { dropDownloadOp, finishDownloadOp, startDownloadOp, updateDownloadOp } from "../../../state/downloadOps";
import { toast, errMsg } from "../../../state/toast";
import { notify } from "../../../utils/notify";
import { sourceDisplayName } from "../../../utils/sourceName";
import { t, tp } from "../../../i18n";
import type { BulkDownloadJob, BulkDownloadOutcome, BulkDownloadPlan, BulkDownloadProgress } from "../../../types";

/** Follows a download to its end and reports the result once, not per file. */
async function follow(opId: string, destName: string, run: (onProgress: (p: BulkDownloadProgress) => void) => Promise<BulkDownloadOutcome>) {
  let first = true;
  try {
    const r = await run((p) => {
      updateDownloadOp(opId, p);
      // Saved by now, so Transfers can list it.
      if (first) { first = false; void refreshDownloadJobs(); }
    });
    if (r.paused) { dropDownloadOp(opId); return; }
    updateDownloadOp(opId, r);
    finishDownloadOp(opId, r.canceled ? "canceled" : r.stopped || r.failed ? "failed" : "done");
    const saved = t("bulkDownload.end.saved", { done: r.done, total: r.files });
    if (r.canceled) {
      toast.info(t("bulkDownload.end.canceled"), saved);
    } else if (r.stopped) {
      toast.warn(`${saved}. ${errMsg(r.stopped)}`, t("bulkDownload.end.stopped"));
    } else if (r.failed) {
      const why = r.first_error ? ` ${r.first_error.key}: ${errMsg(r.first_error.error)}` : "";
      toast.warn(`${tp("bulkDownload.end.failed", r.failed)}${why}`, saved);
    } else {
      notify(tp("bulkDownload.end.done", r.done), r.skipped ? tp("bulkDownload.end.kept", r.skipped) : destName);
    }
  } catch (e) {
    finishDownloadOp(opId, "failed");
    toast.err(e);
  } finally {
    void refreshDownloadJobs();
  }
}

/** Runs an accepted plan. */
export async function runBulkDownload(a: {
  opId: string; name: string; bucket: string; plan: BulkDownloadPlan; dest: string; destName: string; onExisting: "skip" | "overwrite";
}): Promise<void> {
  startDownloadOp({ id: a.opId, name: a.name, bucket: a.bucket, files: a.plan.files, bytes: a.plan.bytes });
  await follow(a.opId, a.destName, (cb) => bulkDownloadStart(a.opId, a.name, a.dest, a.onExisting, cb));
}

/** Goes on with a saved download. */
export async function resumeBulkDownload(j: BulkDownloadJob): Promise<void> {
  startDownloadOp({ id: j.id, name: j.name, bucket: j.bucket, files: j.files, bytes: j.bytes });
  updateDownloadOp(j.id, { files: j.files, bytes: j.bytes, done: j.done, skipped: j.skipped, failed: 0, bytes_done: j.bytes_done });
  await follow(j.id, sourceDisplayName(j.root), (cb) => bulkDownloadResume(j.id, cb));
}
