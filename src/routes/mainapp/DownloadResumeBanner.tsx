import { createMemo, Show } from "solid-js";
import { bulkDownloadPause } from "../../api/bulkDownload";
import { downloadRows, jobFilesLeft, resumedDownloads, setResumedDownloads } from "../../state/downloadJobs";
import { toast } from "../../state/toast";
import { IconPause, IconX } from "../../utils/icons";
import { t, tp } from "../../i18n";
import { downloadName } from "../transfers/downloadJobHelpers";

// "Resuming download" notice with Pause, the twin of FolderResumeBanner.
export function DownloadResumeBanner() {
  const rows = createMemo(() => downloadRows().filter((r) => r.op && resumedDownloads().includes(r.job.id)));
  const dismiss = () => setResumedDownloads([]);
  async function pause() {
    for (const r of rows()) await bulkDownloadPause(r.job.id).catch((e) => toast.err(e));
    dismiss();
  }
  return (
    <Show when={rows()[0]?.job}>
      {(j) => (
        <div class="fu-resume-banner" role="status">
          <span class="fu-resume-text truncate">{tp("bulkDownload.resume.banner", jobFilesLeft(j()), { name: downloadName(j()) })}</span>
          <button class="btn-secondary fu-small-btn" onClick={pause}>
            <IconPause size={12} /> {t("folderUpload.job.actions.pause")}
          </button>
          <button class="icon-btn" title={t("common.close")} aria-label={t("common.close")} onClick={dismiss}><IconX size={13} /></button>
        </div>
      )}
    </Show>
  );
}
