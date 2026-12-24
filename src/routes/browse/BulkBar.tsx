import { Show } from "solid-js";
import { t, tp } from "../../i18n";
import type { MoveCopyOp } from "../../types";

export function BulkBar(props: {
  count: number;
  onClear: () => void;
  onDownload?: () => void;
  onMoveCopy?: (op: MoveCopyOp) => void;
  onDelete: () => void;
}) {
  return (
    <div class="bulk-bar">
      <span class="bulk-count">{tp("browse.bulk.selected", props.count)}</span>
      <button class="btn-ghost" onClick={props.onClear}>{t("browse.bulk.clear")}</button>
      <div class="bulk-actions">
        <Show when={props.onDownload}>
          <button class="btn-ghost" onClick={() => props.onDownload?.()}>{t("common.download")}</button>
        </Show>
        <Show when={props.onMoveCopy}>
          <button class="btn-ghost" onClick={() => props.onMoveCopy?.("move")}>{t("moveCopy.entry.move")}</button>
          <button class="btn-ghost" onClick={() => props.onMoveCopy?.("copy")}>{t("moveCopy.entry.copy")}</button>
        </Show>
        <button class="btn-ghost btn-danger-text" onClick={props.onDelete}>{t("common.delete")}</button>
      </div>
    </div>
  );
}
