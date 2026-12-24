import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { cancelBulkOp } from "../../../api/bulk";
import { bulkDownloadCheck, bulkDownloadPickTree, bulkDownloadPlan } from "../../../api/bulkDownload";
import { folderUploadReleasePick } from "../../../api/folderUpload";
import { errCode, errMsg } from "../../../utils/errors";
import { isAndroid } from "../../../utils/platform";
import { isContentUri } from "../../../utils/sourceName";
import { formatBytes } from "../../../utils/fmt";
import Spinner from "../../../utils/Spinner";
import { language, t, tp, type TKey } from "../../../i18n";
import type { BulkDownloadPlan, BulkDownloadSource } from "../../../types";
import { pickTree } from "../folderUpload/pickFolder";
import { runBulkDownload } from "./runBulkDownload";

type Policy = "skip" | "overwrite";
const POLICIES: Policy[] = ["skip", "overwrite"];
const CHECK_DELAY_MS = 300;

// Lists what would be saved and asks first; nothing is downloaded until the user accepts.
export function BulkDownloadModal(props: {
  accountId: string;
  bucket: string;
  source: BulkDownloadSource;
  defaultDir: string;
  onClose: () => void;
  onStarted?: () => void;
}) {
  const opId = crypto.randomUUID();
  const { source, bucket } = props;
  const name = source.kind === "folder" ? source.prefix.replace(/\/$/, "").split("/").pop() ?? "" : "";
  const num = (n: number) => n.toLocaleString(language());

  const [found, setFound] = createSignal(0);
  const [plan, setPlan] = createSignal<BulkDownloadPlan | null>(null);
  const [err, setErr] = createSignal("");
  const [dest, setDest] = createSignal(isAndroid ? "" : props.defaultDir);
  const [destName, setDestName] = createSignal("");
  const [local, setLocal] = createSignal<{ existing: number; blocked: number } | null>(null);
  const [destErr, setDestErr] = createSignal("");
  const [policy, setPolicy] = createSignal<Policy | null>(null);

  // Android keeps access to a picked folder until told that it is not needed.
  const releasePick = () => { if (isContentUri(dest())) void folderUploadReleasePick(dest()).catch(() => {}); };

  let closed = false;
  let accepted = false;
  onCleanup(() => {
    closed = true;
    clearTimeout(timer);
    if (!plan()) void cancelBulkOp(opId).catch(() => {});
    if (!accepted) releasePick();
  });

  onMount(async () => {
    try {
      const p = await bulkDownloadPlan(opId, props.accountId, bucket, source, setFound);
      if (closed) return;
      setPlan(p);
      void check();
    } catch (e) {
      if (!closed && errCode(e) !== "canceled") setErr(errMsg(e));
    }
  });

  let timer: ReturnType<typeof setTimeout> | undefined;
  let seq = 0;
  async function check() {
    const mine = ++seq;
    const path = dest().trim();
    setDestErr("");
    if (!path) return;
    try {
      const r = await bulkDownloadCheck(opId, path);
      if (mine === seq && !closed) setLocal(r);
    } catch (e) {
      if (mine === seq && !closed) setDestErr(errMsg(e));
    }
  }
  // A new destination makes the last check, and the choice based on it, stale.
  function changeDest(path: string) {
    seq++;
    setDest(path);
    setLocal(null);
    setPolicy(null);
    clearTimeout(timer);
    if (plan()) timer = setTimeout(check, CHECK_DELAY_MS);
  }

  async function browseTree() {
    try {
      const picked = await pickTree(bulkDownloadPickTree);
      if (!picked) return;
      if (closed) { void folderUploadReleasePick(picked.root).catch(() => {}); return; }
      if (picked.root !== dest()) releasePick();
      setDestName(picked.name);
      changeDest(picked.root);
    } catch (e) {
      setDestErr(errMsg(e));
    }
  }

  async function browse() {
    if (isAndroid) return browseTree();
    const sel = await openDialog({ directory: true, multiple: false, title: t("bulkDownload.pickTitle") });
    if (typeof sel === "string" && sel) changeDest(sel);
  }

  const ready = () => {
    const l = local();
    return !!plan()?.files && !!l && (l.existing === 0 || policy() !== null);
  };

  function accept() {
    const p = plan();
    if (!p || !ready()) return;
    accepted = true;
    // Nothing existed when checked: a file that appears since is kept, never replaced unasked.
    void runBulkDownload({ opId, name, bucket, plan: p, dest: dest().trim(), destName: destName() || dest().trim(), onExisting: policy() ?? "skip" });
    props.onStarted?.();
    props.onClose();
  }

  return (
    <div class="modal-backdrop" onClick={props.onClose}>
      <div class="modal bulk-dl-modal" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div class="modal-title">{name ? t("bulkDownload.folderTitle", { name }) : t(source.kind === "selection" ? "browse.selection.downloadTitle" : "bulkDownload.filesTitle")}</div>
        <div class="modal-sub">{source.kind === "folder" ? `${bucket}/${source.prefix}` : bucket}</div>

        <Show when={err()}><div class="status-msg err">{err()}</div></Show>
        <Show when={!plan() && !err()}>
          <div class="loading-row" role="status">
            <Spinner /> {t("bulkDownload.listing")}
            <Show when={found() > 0}><span class="faint">{num(found())}</span></Show>
          </div>
        </Show>

        <Show when={plan()}>
          {(p) => (
            <div class="bulk-dl-body">
              <Show when={p().files > 0} fallback={<div class="fu-note">{t("bulkDownload.nothing")}</div>}>
                <div class="stats-summary">
                  <div class="stats-figure">
                    <span class="stats-figure-val">{num(p().files)}</span>
                    <span class="stats-figure-lbl">{t("folderUpload.summary.files")}</span>
                  </div>
                  <div class="stats-figure">
                    <span class="stats-figure-val">{formatBytes(p().bytes)}</span>
                    <span class="stats-figure-lbl">{t("folderUpload.summary.totalSize")}</span>
                  </div>
                </div>
                <div class="fu-note">{t("bulkDownload.separate")}</div>
              </Show>
              <Show when={p().archived > 0}>
                <div class="fu-note fu-warn-text">{tp("bulkDownload.archived", p().archived)}</div>
              </Show>

              <Show when={p().skipped > 0}>
                <details class="fu-card">
                  <summary class="fu-card-title">{tp("bulkDownload.skipped", p().skipped)}</summary>
                  <div class="bulk-dl-skipped">
                    <For each={p().skipped_keys}>
                      {(s) => (
                        <div class="fu-reason-row" title={s.key}>
                          <span class="truncate">{s.key}</span>
                          <span>{t(`bulkDownload.reason.${s.reason}` as TKey)}</span>
                        </div>
                      )}
                    </For>
                    <Show when={p().skipped > p().skipped_keys.length}>
                      <div class="fu-note">{t("browse.delete.andMore", { count: p().skipped - p().skipped_keys.length })}</div>
                    </Show>
                  </div>
                </details>
              </Show>

              <Show when={p().files > 0}>
                <label class="modal-label" for="bulk-dl-dest">{t("browse.download.saveTo")}</label>
                <div class="file-picker-row">
                  <Show when={!isAndroid} fallback={<input id="bulk-dl-dest" class="field" value={destName()} readOnly onClick={browse} />}>
                    <input id="bulk-dl-dest" class="field" value={dest()} onInput={(e) => changeDest(e.currentTarget.value)} />
                  </Show>
                  <button type="button" class="btn-secondary" onClick={browse}>{t("browse.download.browse")}</button>
                </div>
                <Show when={destErr()}><div class="status-msg err">{destErr()}</div></Show>
                <Show when={!local() && !destErr() && dest().trim()}>
                  <div class="loading-row"><Spinner /> {t("bulkDownload.checking")}</div>
                </Show>
                <Show when={(local()?.blocked ?? 0) > 0}>
                  <div class="fu-note fu-warn-text">{tp("bulkDownload.blocked", local()!.blocked)}</div>
                </Show>
                <Show when={(local()?.existing ?? 0) > 0}>
                  <div class="fu-note fu-warn-text" id="bulk-dl-policy">{tp("bulkDownload.existing", local()!.existing)}</div>
                  <div class="fu-choices" role="radiogroup" aria-labelledby="bulk-dl-policy">
                    <For each={POLICIES}>
                      {(k) => (
                        <label class="fu-choice" classList={{ active: policy() === k }}>
                          <input type="radio" name="bulk-dl-policy" value={k} checked={policy() === k} onChange={() => setPolicy(k)} />
                          <span class="fu-choice-body">
                            <span class="fu-choice-title">{t(`bulkDownload.${k}` as TKey)}</span>
                            <span class="fu-choice-hint">{t(`bulkDownload.${k}Hint` as TKey)}</span>
                          </span>
                        </label>
                      )}
                    </For>
                  </div>
                </Show>
              </Show>
            </div>
          )}
        </Show>

        <div class="btn-row mt-3">
          <button class="btn-secondary btn-half" onClick={props.onClose}>{t("common.cancel")}</button>
          <button class="btn-primary btn-half" disabled={!ready()} onClick={accept}>{t("common.download")}</button>
        </div>
      </div>
    </div>
  );
}
