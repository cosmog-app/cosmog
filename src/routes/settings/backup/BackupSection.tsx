import { createSignal, Show } from "solid-js";
import { t } from "../../../i18n";
import { ExportModal } from "./ExportModal";
import { ImportButton } from "./ImportButton";

export function BackupSection() {
  const [exporting, setExporting] = createSignal(false);
  return (
    <div class="settings-section">
      <div class="settings-section-title">{t("backup.title")}</div>
      <div class="settings-danger-row">
        <span class="settings-danger-desc">{t("backup.desc")}</span>
        <div class="backup-actions">
          <button class="btn-secondary" onClick={() => setExporting(true)}>{t("backup.export")}</button>
          <ImportButton class="btn-secondary" label={t("backup.import")} />
        </div>
      </div>
      <Show when={exporting()}><ExportModal onClose={() => setExporting(false)} /></Show>
    </div>
  );
}
