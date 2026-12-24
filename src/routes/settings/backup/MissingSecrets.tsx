import { createSignal, For, onMount, Show } from "solid-js";
import { listAccounts, type Account } from "../../../api/accounts";
import { errMsg } from "../../../utils/errors";
import Spinner from "../../../utils/Spinner";
import { t } from "../../../i18n";
import { ReauthPanel } from "../../browse/ReauthPanel";

/** Imported accounts without a secret on this device. Asks the backend itself: onboarding runs
 *  before anything keeps the shared account list fresh. */
export function MissingSecrets(props: { ids: string[] }) {
  const [open, setOpen] = createSignal<string | null>(null);
  const [missing, setMissing] = createSignal<Account[] | null>(null);
  const [err, setErr] = createSignal("");

  async function load() {
    try {
      setMissing((await listAccounts()).filter((a) => a.needs_reauth && props.ids.includes(a.id)));
    } catch (e) { setErr(errMsg(e)); }
  }
  onMount(load);

  return (
    <Show when={!err()} fallback={<div class="status-msg err">{err()}</div>}>
      <Show when={missing()} fallback={<div class="loading-row"><Spinner /></div>}>
        {(list) => (
          <Show when={list().length > 0} fallback={<div class="fu-note">{t("backup.import.allSet")}</div>}>
            <div class="fu-note">{t("backup.import.enterSecrets")}</div>
            <div class="backup-list">
              <For each={list()}>
                {(a) => (
                  <div class="fu-card">
                    <div class="backup-row">
                      <div class="backup-row-main">
                        <span class="backup-row-name">{a.name}</span>
                        <span>{a.endpoint ?? "AWS"} · {a.access_key_id}</span>
                      </div>
                      <Show when={open() !== a.id}>
                        <button class="btn-secondary btn-xs" onClick={() => setOpen(a.id)}>{t("backup.import.enterSecret")}</button>
                      </Show>
                    </div>
                    <Show when={open() === a.id}>
                      <ReauthPanel accountId={a.id} accountName={a.name} onDone={() => { setOpen(null); void load(); }} />
                    </Show>
                  </div>
                )}
              </For>
            </div>
          </Show>
        )}
      </Show>
    </Show>
  );
}
