import { createSignal, onMount, Show } from "solid-js";
import { importConfig, previewImport } from "../../../api/portable";
import { bumpAccountsRefresh, bumpBucketsRefresh } from "../../../state/app";
import { loadSettings } from "../../../state/settings";
import { setTheme } from "../../../state/theme";
import { errCode, errMsg } from "../../../utils/errors";
import Spinner from "../../../utils/Spinner";
import { t, tp, type TKey } from "../../../i18n";
import type { ImportPreview } from "../../../types";
import { ImportSummaryView } from "./ImportSummaryView";
import { MissingSecrets } from "./MissingSecrets";

type Ready = Extract<ImportPreview, { status: "ready" }>;

// Shows what the file would do; nothing changes until the user accepts.
export function ImportModal(props: { src: string; onClose: (imported: boolean) => void }) {
  const src = props.src;
  const [ready, setReady] = createSignal<Ready | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [busy, setBusy] = createSignal(false);
  const [done, setDone] = createSignal(false);
  const [err, setErr] = createSignal("");

  async function load() {
    setLoading(true);
    setReady(null);
    try {
      const p = await previewImport(src);
      if (p.status === "ready") setReady(p);
      else setErr(t(`backup.reject.${p.reason}` as TKey));
    } catch (e) { setErr(errMsg(e)); } finally { setLoading(false); }
  }
  onMount(load);

  const rows = () => [...(ready()?.summary.accounts ?? []), ...(ready()?.summary.settings ?? [])];
  const hasWork = () => rows().some((r) => r.action !== "skip");
  const added = () => ready()?.summary.accounts.filter((a) => a.action === "add").length ?? 0;

  async function accept() {
    const r = ready();
    if (!r || busy()) return;
    setBusy(true);
    setErr("");
    try {
      await importConfig(src, r.fingerprint);
    } catch (e) {
      if (errCode(e) === "conflict") {
        await load();
        if (ready()) setErr(t("backup.import.changed"));
      } else setErr(errMsg(e));
      setBusy(false);
      return;
    }
    setDone(true);
    setBusy(false);
    bumpAccountsRefresh();
    bumpBucketsRefresh();
    const s = await loadSettings();
    if (s) setTheme(s.theme);
  }

  const close = () => { if (!busy()) props.onClose(done()); };

  return (
    <div class="modal-backdrop" onClick={close}>
      <div class="modal backup-modal" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div class="modal-title">{done() ? t("backup.import.done") : t("backup.import.title")}</div>
        <Show when={err()}><div class="status-msg err">{err()}</div></Show>
        <Show when={loading()}>
          <div class="loading-row" role="status"><Spinner /> {t("backup.import.reading")}</div>
        </Show>

        <Show when={!done() && ready()}>
          {(r) => (
            <>
              <Show when={hasWork()} fallback={<div class="fu-note">{t("backup.import.nothing")}</div>}>
                <div class="fu-note">{t("backup.import.trust")}</div>
              </Show>
              <ImportSummaryView summary={r().summary} />
              <Show when={added() > 0}>
                <div class="fu-note fu-warn-text">{tp("backup.import.needsSecret", added())}</div>
              </Show>
            </>
          )}
        </Show>

        <Show when={done()}>
          <MissingSecrets ids={ready()!.summary.accounts.map((a) => a.id)} />
          <div class="enc-notice">
            {t("backup.import.encReminder", { action: t("bucketconfig.encryption.loadFromFile") })}
          </div>
        </Show>

        <div class="btn-row">
          <Show when={!done()} fallback={<button class="btn-primary btn-half" onClick={close}>{t("common.done")}</button>}>
            <button class="btn-secondary btn-half" disabled={busy()} onClick={close}>{t("common.cancel")}</button>
            <button class="btn-primary btn-half" disabled={!hasWork() || busy()} onClick={accept}>
              {busy() ? t("backup.import.working") : t("backup.import")}
            </button>
          </Show>
        </div>
      </div>
    </div>
  );
}
