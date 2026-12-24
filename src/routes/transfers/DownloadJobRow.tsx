import { Show } from "solid-js";
import { bulkDownloadDiscard, bulkDownloadPause, bulkDownloadPickTree } from "../../api/bulkDownload";
import { folderUploadReleasePick } from "../../api/folderUpload";
import { isRowRunning, refreshDownloadJobs, type DownloadRow } from "../../state/downloadJobs";
import { cancelDownloadOp } from "../../state/downloadOps";
import { confirmDialog } from "../../state/confirm";
import { toast } from "../../state/toast";
import { formatBytes } from "../../utils/fmt";
import { IconFolder, IconPause, IconPlay, IconX } from "../../utils/icons";
import { isContentUri, sourceDisplayName } from "../../utils/sourceName";
import { language, t } from "../../i18n";
import { pickTree } from "../browse/folderUpload/pickFolder";
import { resumeBulkDownload } from "../browse/download/runBulkDownload";
import { downloadName, downloadReason, needsDestRepick } from "./downloadJobHelpers";

// One saved download: progress while it runs, resume or discard while it waits.
export function DownloadJobRow(props: { row: DownloadRow }) {
  const j = () => props.row.job;
  const p = () => props.row.op?.progress ?? j();
  const running = () => isRowRunning(props.row);
  const ended = () => p().done + p().failed + p().skipped;
  const pct = () => (p().files ? Math.min(100, (ended() / p().files) * 100) : 0);
  const num = (n: number) => n.toLocaleString(language());
  const state = () => (running() ? "running" : j().error ? "stopped" : "paused");
  const badge = () => ({ running: "active", stopped: "failed", paused: "paused" })[state()];

  async function resume() {
    try {
      if (needsDestRepick(j())) {
        const picked = await pickTree(bulkDownloadPickTree);
        if (!picked) return;
        if (picked.root !== j().root) {
          void folderUploadReleasePick(picked.root).catch(() => {});
          toast.warn(t("bulkDownload.job.wrongFolder"));
          return;
        }
      }
      void resumeBulkDownload({ ...j() });
    } catch (e) { toast.err(e); }
  }
  async function pause() {
    try { await bulkDownloadPause(j().id); } catch (e) { toast.err(e); }
  }
  async function discard() {
    const id = j().id;
    const ok = await confirmDialog({
      title: t("bulkDownload.discard.title"),
      body: t("bulkDownload.discard.body"),
      confirmLabel: t("bulkDownload.discard.confirm"),
      cancelLabel: t("bulkDownload.discard.keep"),
      danger: true,
    });
    if (!ok) return;
    // Running ones end as canceled, which forgets the job too.
    if (running()) { cancelDownloadOp(id); return; }
    try { await bulkDownloadDiscard(id); } catch (e) { toast.err(e); }
    void refreshDownloadJobs();
  }

  return (
    <div class="transfer-row fu-job">
      <span class="transfer-dir download"><IconFolder size={16} /></span>
      <div class="transfer-info">
        <div class="transfer-line-1">
          <span class="transfer-filename" title={isContentUri(j().root) ? sourceDisplayName(j().root) : j().root}>{downloadName(j())}</span>
          <span class={`transfer-action-badge ${badge()}`}>{t(`bulkDownload.job.state.${state()}`)}</span>
          <div class="transfer-btns">
            <Show when={running()} fallback={
              <button class="icon-btn" title={t("folderUpload.job.actions.resume")} aria-label={t("folderUpload.job.actions.resume")}
                      onClick={resume}><IconPlay size={13} /></button>
            }>
              <button class="icon-btn" title={t("folderUpload.job.actions.pause")} aria-label={t("folderUpload.job.actions.pause")}
                      onClick={pause}><IconPause size={13} /></button>
            </Show>
            <button class="icon-btn danger" title={t("bulkDownload.discard.confirm")} aria-label={t("bulkDownload.discard.confirm")}
                    onClick={discard}><IconX size={13} /></button>
          </div>
        </div>
        <div class="transfer-line-2">{j().bucket} › {sourceDisplayName(j().root)}</div>
        <div class="progress-track"><div class="progress-fill" style={{ width: `${pct()}%` }} /></div>
        <div class="transfer-stats-row">
          <span class="transfer-pct">{Math.floor(pct())}%</span>
          <span>{t("bulkDownload.bar.count", { done: num(p().done + p().skipped), total: num(p().files) })}</span>
          <Show when={p().failed > 0}><span>{t("browse.deleting.failedCount", { failed: num(p().failed) })}</span></Show>
          <span class="flex-1" />
          <span class="transfer-stat-size">{formatBytes(p().bytes_done)} / {formatBytes(p().bytes)}</span>
        </div>
        <Show when={!running() && downloadReason(j())}>
          {(why) => <div class="fu-job-reason">{why()}</div>}
        </Show>
      </div>
    </div>
  );
}
