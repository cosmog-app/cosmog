import { createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { getObjectTagging, putObjectTagging } from "../../../api/objects";
import { accounts } from "../../../state/app";
import { confirmDialog } from "../../../state/confirm";
import { toast } from "../../../state/toast";
import { detectProvider } from "../../../providers";
import { errCode, errMsg, parseWireError } from "../../../utils/errors";
import { useBackHandler } from "../../../utils/androidBack";
import { basename } from "../../../utils/fmt";
import { IconPlus, IconX } from "../../../utils/icons";
import Spinner from "../../../utils/Spinner";
import { t } from "../../../i18n";
import type { ObjectTag } from "../../../types";
import { filledTags, isSystemTag, MAX_KEY, MAX_TAGS, MAX_VALUE, sameTags, tagProblem } from "./tagRules";

type Phase = "loading" | "ready" | "unsupported" | "failed";

const ACTIONS = { get: "s3:GetObjectTagging", put: "s3:PutObjectTagging", delete: "s3:DeleteObjectTagging" };

// The detail starts with the call that failed, so the message can name the missing permission.
function errorText(e: unknown): string {
  if (errCode(e) !== "access_denied") return errMsg(e);
  const op = /^(get|put|delete)_object_tagging/.exec(parseWireError(e).detail)?.[1] as keyof typeof ACTIONS | undefined;
  return op ? t("bucketconfig.error.denied", { action: ACTIONS[op] }) : errMsg(e);
}

export function TagsModal(props: {
  accountId: string;
  bucket: string;
  objectKey: string;
  encrypted: boolean;
  onClose: () => void;
}) {
  const [phase, setPhase] = createSignal<Phase>("loading");
  const [loaded, setLoaded] = createSignal<ObjectTag[]>([]);
  const [rows, setRows] = createStore<ObjectTag[]>([]);
  // Set when a save found different tags on the server; holds those.
  const [remote, setRemote] = createSignal<ObjectTag[] | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [err, setErr] = createSignal("");

  const provider = () => detectProvider(accounts().find((a) => a.id === props.accountId) ?? { endpoint: "unknown" });
  const tags = createMemo(() => filledTags(rows));
  const userCount = () => tags().filter((x) => !isSystemTag(x.key)).length;
  const dirty = () => phase() === "ready" && !sameTags(tags(), loaded());
  const locked = (row: ObjectTag) => isSystemTag(row.key) && loaded().some((l) => l.key === row.key);
  const problem = (row: ObjectTag) => tagProblem(row, rows, loaded());
  const canSave = () => dirty() && !busy() && userCount() <= MAX_TAGS && rows.every((r) => !problem(r));

  function show(current: ObjectTag[]) {
    setLoaded(current);
    setRows(current.map((x) => ({ ...x })));
    setRemote(null);
    setErr("");
    setPhase("ready");
  }

  async function load() {
    setPhase("loading");
    setErr("");
    try {
      const current = await getObjectTagging(props.accountId, props.bucket, props.objectKey);
      // Backblaze B2 answers every read with an empty set although it stores no tags.
      if (!current.length && provider().caps?.tagging === "no") setPhase("unsupported");
      else show(current);
    } catch (e) {
      // Never fall back to an empty editor: saving it would wipe tags we could not read.
      setErr(errorText(e));
      setPhase(errCode(e) === "unsupported" ? "unsupported" : "failed");
    }
  }

  async function save(expected: ObjectTag[]) {
    const next = tags();
    setBusy(true);
    setErr("");
    try {
      const res = await putObjectTagging(props.accountId, props.bucket, props.objectKey, expected, next);
      if (res.kind === "changed") {
        setRemote(res.current);
        return;
      }
      toast.ok(t("tags.saved"), basename(props.objectKey));
      props.onClose();
    } catch (e) {
      if (errCode(e) === "unsupported") setPhase("unsupported");
      else setErr(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  // The user saw the server's tags and still wants theirs. System tags always follow the server.
  function replaceRemote(current: ObjectTag[]) {
    const mine = tags().filter((x) => !locked(x));
    setLoaded(current);
    setRows([...current.filter((x) => isSystemTag(x.key)).map((x) => ({ ...x })), ...mine]);
    setRemote(null);
    if (rows.every((r) => !problem(r))) void save(current);
  }

  let asking = false;
  async function requestClose() {
    if (busy() || asking) return;
    if (dirty()) {
      asking = true;
      const ok = await confirmDialog({
        title: t("tags.discardTitle"),
        body: t("tags.discardBody"),
        confirmLabel: t("tags.discard"),
        danger: true,
      });
      asking = false;
      if (!ok) return;
    }
    props.onClose();
  }

  useBackHandler(() => true, () => { void requestClose(); return true; });
  let dialogEl: HTMLDivElement | undefined;
  onMount(() => {
    dialogEl?.focus();
    void load();
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") void requestClose(); };
    document.addEventListener("keydown", onKey);
    onCleanup(() => document.removeEventListener("keydown", onKey));
  });

  return (
    <div class="modal-backdrop" onClick={() => void requestClose()}>
      <div class="modal tags-modal" role="dialog" aria-modal="true" aria-labelledby="tags-title" tabIndex={-1}
           ref={dialogEl} onClick={(e) => e.stopPropagation()}>
        <div class="tags-header">
          <div>
            <div class="modal-title" id="tags-title">{t("tags.title")}</div>
            <div class="modal-sub">{props.objectKey}</div>
          </div>
          <button class="icon-btn" title={t("common.close")} disabled={busy()} onClick={() => void requestClose()}>
            <IconX size={16} />
          </button>
        </div>

        <Show when={phase() === "loading"}>
          <div class="loading-row"><Spinner /> {t("tags.loading")}</div>
        </Show>

        <Show when={phase() === "unsupported"}>
          <div class="status-msg warn">{t("tags.unsupported", { provider: provider().label })}</div>
        </Show>

        <Show when={phase() === "failed"}>
          <div class="status-msg err">{err()}</div>
          <div class="modal-sub modal-sub-body">{t("tags.unreadable")}</div>
          <div class="btn-row">
            <button class="btn-secondary" onClick={() => void load()}>{t("common.retry")}</button>
          </div>
        </Show>

        <Show when={phase() === "ready"}>
          <Show when={props.encrypted}>
            <div class="status-msg warn">{t("tags.notEncrypted")}</div>
          </Show>
          <div class="modal-sub modal-sub-body">{t("tags.hint", { tags: MAX_TAGS, key: MAX_KEY, value: MAX_VALUE })}</div>
          <Show when={rows.length > 0} fallback={<div class="tags-empty">{t("tags.empty")}</div>}>
            <div class="tags-list">
              <For each={rows}>
                {(row, i) => (
                  <div class="tags-row">
                    <input class="field" aria-label={t("tags.key")} placeholder={t("tags.key")} value={row.key}
                           classList={{ "field-error": !!problem(row) }} disabled={busy() || !!remote() || locked(row)}
                           onInput={(e) => setRows(i(), "key", e.currentTarget.value)} />
                    <input class="field" aria-label={t("tags.value")} placeholder={t("tags.value")} value={row.value}
                           classList={{ "field-error": !!problem(row) }} disabled={busy() || !!remote() || locked(row)}
                           onInput={(e) => setRows(i(), "value", e.currentTarget.value)} />
                    <button class="icon-btn" title={t("common.remove")} disabled={busy() || !!remote() || locked(row)}
                            onClick={() => setRows(rows.filter((_, n) => n !== i()))}>
                      <IconX size={14} />
                    </button>
                    <Show when={locked(row)}><div class="tags-note">{t("tags.system")}</div></Show>
                    <Show when={problem(row)}>
                      {(k) => <div class="tags-note tags-problem">{t(k(), { key: MAX_KEY, value: MAX_VALUE })}</div>}
                    </Show>
                  </div>
                )}
              </For>
            </div>
          </Show>
          <Show when={userCount() > MAX_TAGS}>
            <div class="status-msg err">{t("tags.rule.tooMany", { tags: MAX_TAGS })}</div>
          </Show>
          <Show when={err()}><div class="status-msg err">{err()}</div></Show>

          <Show when={remote()} fallback={
            <div class="btn-row tags-actions">
              <button class="btn-secondary tags-add" disabled={busy() || rows.filter((r) => !locked(r)).length >= MAX_TAGS}
                      onClick={() => setRows(rows.length, { key: "", value: "" })}>
                <IconPlus size={14} /> {t("tags.add")}
              </button>
              <button class="btn-primary" disabled={!canSave()} onClick={() => void save(loaded())}>
                {busy() ? t("common.saving") : t("common.save")}
              </button>
            </div>
          }>
            {(current) => (
              <>
                <div class="status-msg warn tags-changed">
                  <div>{t("tags.changed")}</div>
                  <ul>
                    <For each={current()} fallback={<li>{t("tags.changedNone")}</li>}>
                      {(x) => <li>{x.key} = {x.value}</li>}
                    </For>
                  </ul>
                </div>
                <div class="btn-row tags-actions">
                  <button class="btn-secondary" onClick={() => show(current())}>{t("tags.useRemote")}</button>
                  <button class="btn-danger" onClick={() => replaceRemote(current())}>{t("tags.replaceRemote")}</button>
                </div>
              </>
            )}
          </Show>
        </Show>
      </div>
    </div>
  );
}
