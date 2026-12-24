import { jobFilesLeft, refreshDownloadJobs, setResumedDownloads } from "../../state/downloadJobs";
import { downloadName } from "../transfers/downloadJobHelpers";
import { resumeBulkDownload } from "../browse/download/runBulkDownload";
import { notify, notifId, CHANNEL_PROGRESS } from "../../utils/notify";
import { t, tp } from "../../i18n";

let started = false;
/** Once per app start: downloads the last quit or crash cut off go on, like folder uploads do. Paused ones wait. */
export async function resumeSavedDownloads(): Promise<void> {
  if (started) return;
  started = true;
  const cutOff = (await refreshDownloadJobs()).filter((j) => j.state === "running" && !j.live);
  setResumedDownloads(cutOff.map((j) => j.id));
  for (const j of cutOff) {
    notify(t("bulkDownload.notify.resumed", { name: downloadName(j) }), tp("bulkDownload.notify.resumedBody", jobFilesLeft(j)),
      { id: notifId(`download:${j.id}`), channelId: CHANNEL_PROGRESS, autoCancel: true });
    void resumeBulkDownload(j);
  }
}
