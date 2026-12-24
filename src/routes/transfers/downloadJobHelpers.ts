import { accounts } from "../../state/app";
import { isRowRunning, type DownloadRow } from "../../state/downloadJobs";
import { errCode, errMsg } from "../../utils/errors";
import { isAndroid } from "../../utils/platform";
import { isContentUri } from "../../utils/sourceName";
import { t } from "../../i18n";
import type { BulkDownloadJob } from "../../types";
import type { TransferFilter } from "./folderJobHelpers";

export const downloadName = (j: BulkDownloadJob) => j.name || t("bulkDownload.job.files");

/** Android: access to the folder is gone; picking the same one again restores it. */
export const needsDestRepick = (j: BulkDownloadJob) =>
  isAndroid && isContentUri(j.root) && errCode(j.error) === "folder_source_unavailable";

/** Why a job waits; null when the user paused it. */
export function downloadReason(j: BulkDownloadJob): string | null {
  if (!accounts().some((a) => a.id === j.account_id)) return t("bulkDownload.job.accountGone");
  if (needsDestRepick(j)) return t("folderUpload.android.pickAgain");
  return j.error ? errMsg(j.error) : null;
}

export function downloadMatches(r: DownloadRow, f: TransferFilter): boolean {
  if (f === "all") return true;
  const failed = !isRowRunning(r) && !!r.job.error;
  return f === (failed ? "failed" : "active");
}
