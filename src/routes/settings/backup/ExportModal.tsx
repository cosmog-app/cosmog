import { createSignal, For, onMount, Show } from "solid-js";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import { downloadDir, join } from "@tauri-apps/api/path";
import { exportConfig } from "../../../api/portable";
import { listEncryptedBuckets } from "../../../api/encryption";
import { accounts } from "../../../state/app";
import { errMsg } from "../../../utils/errors";
import { isAndroid } from "../../../utils/platform";
import { displayNameFromUri, humanTimestamp, pathFromDialog } from "../../browse/helpers";
import { t } from "../../../i18n";

export function ExportModal(props: { onClose: () => void }) {
  const [busy, setBusy] = createSignal(false);
  const [err, setErr] = createSignal("");
  const [saved, setSaved] = createSignal("");

  const [encrypted, setEncrypted] = createSignal<string[]>([]);
  onMount(async () => {
    const lists = await Promise.all(accounts().map(async (a) =>
      (await listEncryptedBuckets(a.id).catch(() => [])).map((b) => `${a.name} / ${b}`)));
    setEncrypted(lists.flat());
  });

  async function run() {
    setBusy(true);
    setErr("");
    try {
      const name = `cosmog-settings-${humanTimestamp().slice(0, 10)}.json`;
      let defaultPath = name;
      try { defaultPath = await join(await downloadDir(), name); } catch { /* the bare name will do */ }
      const dest = pathFromDialog(await saveDialog({
        defaultPath,
        filters: isAndroid ? [] : [{ name: "JSON", extensions: ["json"] }],
      }));
      if (!dest) return;
      await exportConfig(dest);
      setSaved(dest.startsWith("content://") ? displayNameFromUri(dest, name) : dest);
    } catch (e) { setErr(errMsg(e)); } finally { setBusy(false); }
  }

  return (
    <div class="modal-backdrop" onClick={() => !busy() && props.onClose()}>
      <div class="modal backup-modal" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div class="modal-title">{t("backup.export.title")}</div>
        <div class="fu-note">{t("backup.export.includes")}</div>

        <div class="enc-notice">
          <strong class="block">{t("backup.export.secretsTitle")}</strong>
          {t("backup.export.secrets")}
        </div>
        <div class="enc-notice danger">
          <strong class="block">{t("backup.export.encTitle")}</strong>
          {t("backup.export.enc", { action: t("bucketconfig.encryption.saveKey") })}
          <Show when={encrypted().length > 0}>
            <ul class="backup-buckets"><For each={encrypted()}>{(b) => <li>{b}</li>}</For></ul>
          </Show>
        </div>
        <div class="fu-note">{t("backup.export.notIncluded")}</div>

        <Show when={err()}><div class="status-msg err">{err()}</div></Show>
        <Show when={saved()}><div class="status-msg ok" role="status">{t("backup.export.saved", { path: saved() })}</div></Show>

        <div class="btn-row">
          <button class="btn-secondary btn-half" disabled={busy()} onClick={props.onClose}>
            {saved() ? t("common.done") : t("common.cancel")}
          </button>
          <Show when={!saved()}>
            <button class="btn-primary btn-half" disabled={busy()} onClick={run}>
              {busy() ? t("common.saving") : t("backup.export.action")}
            </button>
          </Show>
        </div>
      </div>
    </div>
  );
}
