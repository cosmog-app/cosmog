import { Show } from "solid-js";
import { language, t, type TKey } from "../../i18n";
import { formatBytes } from "../../utils/fmt";
import { IconArrowDownLine, IconChevronR, IconCopy, IconPause, IconX } from "../../utils/icons";
import { bulkDownloadPause } from "../../api/bulkDownload";
import { toast } from "../../state/toast";
import { cancelDownloadOp, type DownloadOp } from "../../state/downloadOps";

// One folder or multi-file download, move or copy in the bottom bar.
export function DownloadOpBarItem(props: { op: DownloadOp }) {
  const op = () => props.op;
  const p = () => op().progress;
  const num = (n: number) => n.toLocaleString(language());
  const ended = () => p().done + p().failed + p().skipped;
  // By files, not bytes: skipped and failed files never add bytes.
  const pct = () => (p().files ? (ended() / p().files) * 100 : 0);

  const label = () => {
    const { kind, name } = op();
    if (kind) return name ? t(`moveCopy.bar.${kind}` as TKey, { name }) : t(`moveCopy.barItems.${kind}` as TKey);
    return name ? t("bulkDownload.bar.folder", { name }) : t("bulkDownload.bar.files");
  };

  function cancel(e: MouseEvent) {
    e.stopPropagation();
    cancelDownloadOp(op().id);
  }

  async function pause(e: MouseEvent) {
    e.stopPropagation();
    try { await bulkDownloadPause(op().id); } catch (err) { toast.err(err); }
  }

  return (
    <div class="active-xfer-item">
      <span class="active-xfer-dir download">
        {op().kind === "move" ? <IconChevronR size={12} /> : op().kind === "copy" ? <IconCopy size={12} /> : <IconArrowDownLine size={12} />}
      </span>
      <div class="active-xfer-item-body">
        <div class="active-xfer-item-line-1">
          <span class="active-xfer-name truncate">
            {label()}
          </span>
          <span class="del-bar-bucket truncate">{op().bucket}</span>
          <Show when={op().state !== "running"}>
            <span class="del-bar-state">{t(`browse.deleting.state.${op().state}` as TKey)}</span>
          </Show>
          <Show when={op().state === "running"}>
            {/* A move or copy is not saved, so there is nothing to go on from. */}
            <Show when={!op().kind}>
              <button class="icon-btn del-bar-btn" title={t("folderUpload.job.actions.pause")} aria-label={t("folderUpload.job.actions.pause")} onClick={pause}>
                <IconPause size={12} />
              </button>
            </Show>
            <button class="icon-btn del-bar-btn" title={t("common.cancel")} aria-label={t("common.cancel")} onClick={cancel}>
              <IconX size={12} />
            </button>
          </Show>
        </div>
        <div class="progress-track active-xfer-progress">
          <div class="progress-fill" classList={{ done: op().state === "done", failed: op().state === "failed" || op().state === "canceled" }}
               style={{ width: `${pct()}%` }} />
        </div>
        <div class="active-xfer-item-line-2">
          <span>{t("bulkDownload.bar.count", { done: num(ended()), total: num(p().files) })}</span>
          <span class="del-bar-sep">·</span>
          <span>{formatBytes(p().bytes_done)} / {formatBytes(p().bytes)}</span>
          <Show when={p().failed > 0}>
            <span class="del-bar-sep">·</span>
            <span class="del-bar-failed">{t("browse.deleting.failedCount", { failed: num(p().failed) })}</span>
          </Show>
        </div>
      </div>
    </div>
  );
}
