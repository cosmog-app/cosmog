import { createEffect, createSignal, For, on, onCleanup, Show } from "solid-js";
import { cancelBulkOp } from "../../../api/bulk";
import {
  countStaleUploads, listUnfinishedUploads, removeUnfinishedUpload, unfinishedUploadSizes,
} from "../../../api/unfinishedUploads";
import { confirmDialog } from "../../../state/confirm";
import { toast } from "../../../state/toast";
import { cancelUploadsCleanup, runUploadsCleanup, uploadsCleanup } from "../../../state/uploadsCleanup";
import type { UnfinishedUpload } from "../../../types";
import { errCode, errMsg } from "../../../utils/errors";
import { formatBytes } from "../../../utils/fmt";
import { IconRefresh, IconTrash } from "../../../utils/icons";
import { Select } from "../../../utils/Select";
import Spinner from "../../../utils/Spinner";
import { language, t, tp, type TKey } from "../../../i18n";
import { classifyBucketError } from "../bucketConfig/errors";

// Each row shown costs one request for its size, so only this many are added at a time.
const STEP = 50;
const AGES = [1, 7, 30, 90];
const DEFAULT_AGE = 7;
// Self-hosted servers may be MinIO, which forgets to list older uploads after a restart.
const MAY_BE_MINIO = ["minio", "s3"];

const when = (ts: number) =>
  new Date(ts * 1000).toLocaleString(language(), { dateStyle: "medium", timeStyle: "short" });

export function UnfinishedUploadsTab(props: { accountId: string; bucket: string; providerId: string }) {
  const { accountId, bucket } = props;
  const [items, setItems] = createSignal<UnfinishedUpload[]>([]);
  const [next, setNext] = createSignal<string | null>(null);
  const [shown, setShown] = createSignal(STEP);
  const [sizes, setSizes] = createSignal<Record<string, number | null>>({});
  const [loading, setLoading] = createSignal(false);
  const [loaded, setLoaded] = createSignal(false);
  const [unsupported, setUnsupported] = createSignal(false);
  const [err, setErr] = createSignal("");
  const [note, setNote] = createSignal("");
  const [age, setAge] = createSignal(DEFAULT_AGE);
  const [counting, setCounting] = createSignal("");
  const [removing, setRemoving] = createSignal<string | null>(null);

  // Answers for an older listing, or after closing, are dropped.
  let gen = 0;
  let closed = false;
  onCleanup(() => {
    gen++;
    closed = true;
    if (counting()) void cancelBulkOp(counting()).catch(() => {});
  });

  const visible = () => items().slice(0, shown());
  const hasMore = () => items().length > shown() || next() !== null;
  const running = () => {
    const c = uploadsCleanup();
    return c?.accountId === accountId && c.bucket === bucket ? c : null;
  };

  function failText(e: unknown, action: string): string {
    return classifyBucketError(e) === "denied" ? t("bucketconfig.error.denied", { action }) : errMsg(e);
  }

  async function load(more: boolean) {
    if (more && loading()) return;
    const mine = more ? gen : ++gen;
    setLoading(true);
    setErr("");
    try {
      const page = await listUnfinishedUploads(accountId, bucket, more ? next() : null);
      if (mine !== gen) return;
      if (!more) { setShown(STEP); setSizes({}); }
      setItems((old) => (more ? [...old, ...page.uploads] : page.uploads));
      setNext(page.continuation);
      setUnsupported(false);
      setLoaded(true);
      if (!more) void loadSizes(mine);
    } catch (e) {
      if (mine !== gen) return;
      if (errCode(e) === "unsupported") setUnsupported(true);
      else setErr(failText(e, "s3:ListBucketMultipartUploads"));
    } finally {
      if (mine === gen) setLoading(false);
    }
  }

  async function loadSizes(mine: number) {
    const want = visible().filter((u) => !(u.upload_id in sizes()));
    if (want.length === 0) return;
    const refs = want.map(({ key, upload_id }) => ({ key, upload_id }));
    const got = await unfinishedUploadSizes(accountId, bucket, refs).catch(() => want.map(() => null));
    if (mine === gen) setSizes((s) => ({ ...s, ...Object.fromEntries(want.map((u, i) => [u.upload_id, got[i]])) }));
  }

  async function showMore() {
    if (loading()) return;
    if (items().length <= shown() && next()) {
      const before = gen;
      await load(true);
      if (before !== gen || err()) return;
    }
    setShown((n) => n + STEP);
    void loadSizes(gen);
  }

  // First load, and again when a cleanup ends, even one started before this dialog was opened.
  createEffect(on(() => running() === null, (idle) => { if (idle || !loaded()) void load(false); }));

  async function removeOne(u: UnfinishedUpload) {
    const ok = await confirmDialog({
      title: t("unfinished.removeOneTitle"),
      body: `${u.key}\n${startedText(u)}\n\n${t("unfinished.warnOthers")}`,
      confirmLabel: t("common.remove"),
      danger: true,
    });
    if (!ok) return;
    setErr("");
    setNote("");
    setRemoving(u.upload_id);
    try {
      await removeUnfinishedUpload(accountId, bucket, { key: u.key, upload_id: u.upload_id });
      setItems((l) => l.filter((x) => x.upload_id !== u.upload_id));
      toast.ok(t("unfinished.removedOne"), u.key);
    } catch (e) {
      if (errCode(e) === "conflict") {
        await load(false);
        setErr(t("unfinished.nowInUse"));
      } else {
        setErr(failText(e, "s3:AbortMultipartUpload"));
      }
    } finally {
      setRemoving(null);
    }
  }

  async function removeOld() {
    const opId = crypto.randomUUID();
    setErr("");
    setNote("");
    setCounting(opId);
    try {
      const s = await countStaleUploads(opId, accountId, bucket, age() * 86400);
      if (closed) return;
      setCounting("");
      const kept = s.in_use > 0 ? tp("unfinished.kept", s.in_use) : "";
      if (s.count === 0) {
        setNote([t("unfinished.noneOlder", { date: when(s.cutoff) }), kept].filter(Boolean).join(" "));
        return;
      }
      const ok = await confirmDialog({
        title: tp("unfinished.removeOldTitle", s.count),
        body: [t("unfinished.startedBefore", { date: when(s.cutoff) }), kept, t("unfinished.warnOthers")].filter(Boolean).join("\n\n"),
        confirmLabel: t("common.remove"),
        danger: true,
      });
      if (!ok || uploadsCleanup()) return;
      const r = await runUploadsCleanup(accountId, bucket, s.cutoff);
      const done = tp("unfinished.removed", r.removed);
      if (r.failed > 0) {
        const text = `${done} ${tp("unfinished.failed", r.failed)} ${errMsg(r.error)}`;
        setErr(text);
        toast.warn(text);
      } else {
        const text = r.canceled ? `${done} ${t("unfinished.stopped")}` : done;
        setNote(text);
        toast.ok(text, bucket);
      }
    } catch (e) {
      if (errCode(e) === "canceled") return;
      setErr(failText(e, "s3:ListBucketMultipartUploads"));
      if (closed) toast.err(e);
    } finally {
      setCounting("");
    }
  }

  const startedText = (u: UnfinishedUpload) =>
    u.initiated_at === null ? t("unfinished.startUnknown") : t("unfinished.started", { date: when(u.initiated_at) });
  const sizeText = (id: string) => {
    const s = sizes()[id];
    return s === undefined ? "…" : s === null ? t("unfinished.sizeUnknown") : formatBytes(s);
  };

  return (
    <div class="bcfg-tab">
      <div class="modal-sub bcfg-hint">{t("unfinished.hint")}</div>
      <Show when={!unsupported()} fallback={<div class="status-msg warn">{t("unfinished.unsupported")}</div>}>
        <div class="unf-tools">
          <Select
            value={String(age())}
            options={AGES.map((d) => ({ value: String(d), label: tp("unfinished.olderThan", d) }))}
            onChange={(v) => setAge(Number(v))}
          />
          <button
            type="button" class="btn-danger unf-remove-old"
            disabled={!!counting() || uploadsCleanup() !== null || !loaded() || (items().length === 0 && !next())}
            onClick={removeOld}
          >
            {counting() ? t("unfinished.counting") : t("unfinished.removeOld")}
          </button>
          <button type="button" class="icon-btn unf-refresh" title={t("common.refresh")} disabled={loading()} onClick={() => load(false)}>
            <IconRefresh size={15} />
          </button>
        </div>

        <Show when={running()}>
          {(c) => (
            <div class="unf-progress" role="status">
              <Spinner size={16} />
              <span>{t("unfinished.progress", { done: c().done.toLocaleString(language()), total: c().total?.toLocaleString(language()) ?? "…" })}</span>
              <button type="button" class="btn-secondary unf-cancel" disabled={c().canceling} onClick={cancelUploadsCleanup}>
                {t("common.cancel")}
              </button>
            </div>
          )}
        </Show>
        <Show when={err()}><div class="status-msg err" role="alert">{err()}</div></Show>
        <Show when={note()}><div class="status-msg" role="status">{note()}</div></Show>

        <Show when={loading() && !loaded()}>
          <div class="bcfg-loading"><Spinner size={50} /><span>{t("common.loading")}</span></div>
        </Show>
        <Show when={loaded() && items().length === 0 && !next()}>
          <div class="empty-state unf-empty">
            {t("unfinished.empty")}
            <Show when={MAY_BE_MINIO.includes(props.providerId)}>
              <span class="empty-state-hint">{t("unfinished.minioHint")}</span>
            </Show>
          </div>
        </Show>

        <div class="vh-list unf-list" classList={{ loading: loading() && loaded() }}>
          <For each={visible()}>
            {(u) => (
              <div class="vh-row">
                <div class="vh-row-main">
                  <div class="vh-row-top">
                    <span class="unf-key" title={u.key}>{u.key}</span>
                    <Show when={u.in_use}>
                      {(s) => <span class="vh-badge latest">{t(`unfinished.${s()}` as TKey)}</span>}
                    </Show>
                  </div>
                  <div class="vh-meta">
                    <span>{startedText(u)}</span>
                    <span>{sizeText(u.upload_id)}</span>
                  </div>
                  <Show when={u.in_use}>{(s) => <div class="vh-meta">{t(`unfinished.${s()}Hint` as TKey)}</div>}</Show>
                </div>
                <button
                  type="button" class="icon-btn danger" title={u.in_use ? t(`unfinished.${u.in_use}Hint` as TKey) : t("common.remove")}
                  disabled={u.in_use !== null || removing() !== null || running() !== null}
                  onClick={() => removeOne(u)}
                >
                  <IconTrash size={15} />
                </button>
              </div>
            )}
          </For>
        </div>
        <Show when={loaded() && hasMore()}>
          <button type="button" class="btn-secondary unf-more" disabled={loading()} onClick={showMore}>
            {t("unfinished.showMore")}
          </button>
        </Show>
      </Show>
    </div>
  );
}
