// One open document: its frame's broker, the etag it was loaded at, drafts and saving.
// Saves are conditional (If-Match); a conflict asks the user, never overwrites silently.

import { createSignal } from "solid-js";
import type { Broker } from "../broker";
import type { InstalledPlugin, PluginDocRef } from "../../types";
import {
  pluginDocRead, pluginDocWrite, pluginDraftClear, pluginDraftGet, pluginDraftPut, pluginThumbPut,
  type DraftSlot,
} from "../../api/plugins";
import { headObject } from "../../api/objects";
import { confirmDialog } from "../../state/confirm";
import { noteDraft } from "../../state/pluginDrafts";
import { toast } from "../../state/toast";
import { isNotFound, parseWireError } from "../../utils/wireError";
import { basename } from "../../utils/fmt";
import { t } from "../../i18n";

const DRAFT_EVERY_MS = 5_000;

export type TabStatus = "loading" | "ready" | "error";

/** "a/b/plan.excalidraw" -> "a/b/plan (conflict 2026-11-20 14-05).excalidraw" */
export function conflictCopyKey(key: string, now = new Date()): string {
  const slash = key.lastIndexOf("/") + 1;
  const dot = key.lastIndexOf(".");
  const cut = dot > slash ? dot : key.length;
  const stamp = now.toISOString().slice(0, 16).replace("T", " ").replace(":", "-");
  return `${key.slice(0, cut)} (conflict ${stamp})${key.slice(cut)}`;
}

async function digest(b: ArrayBuffer): Promise<string> {
  const h = new Uint8Array(await crypto.subtle.digest("SHA-256", b));
  return Array.from(h, (x) => x.toString(16).padStart(2, "0")).join("");
}

export type DocTab = ReturnType<typeof createDocTab>;

export function createDocTab(plugin: InstalledPlugin, initial: PluginDocRef, mime: string) {
  const id = crypto.randomUUID();
  const [ref, setRef] = createSignal(initial);
  const [status, setStatus] = createSignal<TabStatus>("loading");
  const [error, setError] = createSignal<string | null>(null);
  const [pluginDirty, setPluginDirty] = createSignal(false);
  // A restored draft differs from the stored file even though the plugin just loaded it.
  const [restored, setRestored] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  let etag: string | null = null;
  let broker: Broker | null = null;
  let timer: number | undefined;
  // Hash of the last draft written, so an idle dirty tab doesn't rewrite it every tick.
  let lastDraft = "";
  // The draft write in flight: never two at once, and save/discard wait for it.
  let drafting: Promise<void> | null = null;
  // Hash of what the editor showed when loaded or last saved; backs up the plugin's dirty flag.
  let savedHash: string | null = null;
  // Where this session backs up edits. A draft the user hasn't decided on (dialog dismissed) or
  // can't open right now (keychain locked) is never overwritten, so edits go to the other slot;
  // null when both slots hold such drafts and there is nowhere left to write.
  let writeSlot: DraftSlot | null = 0;
  // Slot 0 holds an undecided draft that outlives this session.
  let slot0Held = false;

  const dirty = () => pluginDirty() || restored();
  const name = () => basename(ref().key);

  const fail = (e: unknown) => {
    setError(parseWireError(e).detail || String(e));
    setStatus("error");
  };

  async function askRestore(savedAt: number, stale: boolean): Promise<boolean | null> {
    const when = new Date(savedAt * 1000).toLocaleString();
    return confirmDialog({
      title: t("plugins.shell.restore.title", { name: name() }),
      body: t(stale ? "plugins.shell.restore.bodyStale" : "plugins.shell.restore.body", { when }),
      confirmLabel: t("plugins.shell.restore.confirm"),
      cancelLabel: t("plugins.shell.restore.discard"),
      cancelDanger: true,
    });
  }

  /** Called once per frame mount, after the plugin said ready. */
  async function attach(b: Broker) {
    broker = b;
    setStatus("loading");
    setError(null);
    try {
      await b.ready;
      const doc = await pluginDocRead(ref());
      let bytes = doc.bytes;
      etag = doc.meta.etag;
      let fromDraft = false;
      // A draft that can't be read (keychain locked, key rotated, corrupt file) must not block
      // the document, and must not be lost either: it stays for a later open.
      const read = (slot: DraftSlot) => pluginDraftGet(plugin.id, ref(), slot).catch((e) => {
        console.warn("plugin draft unreadable", e);
        toast.warn(t("plugins.draft.unreadable", { name: name() }));
        return "unreadable" as const;
      });
      type Draft = Awaited<ReturnType<typeof pluginDraftGet>>;
      const offer = async (slot: DraftSlot, d: Draft | "unreadable"): Promise<"none" | "restored" | "kept"> => {
        if (!d) return "none";
        if (d === "unreadable") return "kept";
        const choice = await askRestore(d.meta.savedAt, d.meta.baseEtag !== etag);
        if (choice === true) {
          bytes = d.bytes;
          // Saving a draft made on an older version must hit the conflict path.
          etag = d.meta.baseEtag;
          fromDraft = true;
          return "restored";
        }
        if (choice === false) {
          await pluginDraftClear(plugin.id, ref(), slot);
          return "none";
        }
        return "kept";
      };
      // Slot 1 was written after slot 0 was set aside, so it is the newer one: offer it first.
      const s1 = await offer(1, await read(1));
      if (s1 === "none") {
        const s0 = await offer(0, await read(0));
        slot0Held = s0 === "kept";
        writeSlot = slot0Held ? 1 : 0;
      } else {
        // Slot 0 is not offered beside a newer draft; it waits for a later open.
        slot0Held = (await read(0)) !== null;
        writeSlot = s1 === "restored" ? 1 : slot0Held ? null : 0;
      }
      noteDraft(ref(), s1 !== "none" || slot0Held || fromDraft);
      if (writeSlot === null) toast.warn(t("plugins.draft.blocked", { name: name() }));
      if (broker !== b) return;
      await b.load({ name: name(), mime, bytes, readOnly: false });
      // Best effort: without it the close check relies on the plugin's flag alone.
      const hash = await b.serialize().then(digest).catch(() => null);
      // Closed while loading: starting drafts now would leak a timer on a dead tab.
      if (broker !== b) return;
      savedHash = hash;
      setPluginDirty(false);
      setRestored(fromDraft);
      setStatus("ready");
      startDrafts();
    } catch (e) {
      if (broker === b) fail(e);
    }
  }

  function detach() {
    window.clearInterval(timer);
    timer = undefined;
    broker = null;
  }

  function startDrafts() {
    window.clearInterval(timer);
    timer = window.setInterval(writeDraft, DRAFT_EVERY_MS);
  }

  function writeDraft() {
    // Never serialize mid-save: the plugin's saved baseline is the last serialize it answered.
    if (writeSlot === null || drafting || !broker || !dirty() || saving() || status() !== "ready") return;
    const b = broker;
    const slot = writeSlot;
    drafting = (async () => {
      try {
        const bytes = await b.serialize();
        if (broker !== b || saving()) return;
        const h = await digest(bytes);
        if (h === lastDraft) return;
        await pluginDraftPut(plugin.id, { ...ref(), baseEtag: etag, slot }, bytes);
        lastDraft = h;
        noteDraft(ref(), true);
      } catch {
        // A missed draft is retried next tick; the document itself is untouched.
      } finally {
        drafting = null;
      }
    })();
  }

  async function write(bytes: ArrayBuffer, target: PluginDocRef, ifMatch: string | null) {
    return pluginDocWrite({ ...target, mime, ifMatch, create: ifMatch === null }, bytes);
  }

  /** Clears only this session's slot; an undecided slot 0 stays, and so does the file's mark. */
  async function clearDraft(target: PluginDocRef) {
    if (writeSlot === null) return;
    await pluginDraftClear(plugin.id, target, writeSlot).catch(() => {});
    noteDraft(target, slot0Held && writeSlot === 1);
  }

  /** Returns true when the content is stored (also after a conflict resolution). */
  async function save(): Promise<boolean> {
    const b = broker;
    if (!b || saving() || status() !== "ready") return false;
    setSaving(true);
    try {
      // A draft landing after this save's clear would resurrect old content.
      await drafting;
      const bytes = await b.serialize();
      // Nothing changed: a re-upload would only add a version (Ctrl+S out of habit).
      if (!dirty() && savedHash !== null && (await digest(bytes)) === savedHash) return false;
      let target = ref();
      try {
        etag = await write(bytes.slice(0), target, etag);
      } catch (e) {
        if (parseWireError(e).code !== "conflict") throw e;
        const choice = await confirmDialog({
          title: t("plugins.shell.conflict.title", { name: name() }),
          body: t("plugins.shell.conflict.body"),
          confirmLabel: t("plugins.shell.conflict.overwrite"),
          danger: true,
          cancelLabel: t("plugins.shell.conflict.copy"),
          dismissLabel: t("common.cancel"),
        });
        if (choice === null) return false;
        if (choice) {
          // Overwrite what is there now, still conditionally: a third writer conflicts again.
          // Only "gone" means create; any other HEAD failure is the real error to show.
          const head = await headObject(target.accountId, target.bucket, target.key).catch((err) => {
            if (isNotFound(parseWireError(err).code)) return null;
            throw err;
          });
          if (head && !head.etag) {
            // The provider sends no etag, so there is nothing to match: the user chose to replace it.
            etag = await pluginDocWrite({ ...target, mime, overwrite: true }, bytes);
          } else {
            etag = await write(bytes, target, head?.etag ?? null);
          }
        } else {
          target = { ...target, key: conflictCopyKey(target.key) };
          etag = await write(bytes, target, null);
          // The tab follows the copy before anything else can fail: its etag is the copy's now.
          const original = ref();
          setRef(target);
          await clearDraft(original);
        }
      }
      b.saved();
      void storeThumb(b, target, etag);
      savedHash = await digest(bytes);
      setRestored(false);
      lastDraft = "";
      await clearDraft(target);
      // Edits typed during the upload are not in what was stored: stay dirty for them.
      const now = await b.serialize().then(digest).catch(() => null);
      setPluginDirty(now !== null && now !== savedHash);
      return true;
    } finally {
      setSaving(false);
    }
  }

  // Best effort, off the save path: the browser shows it for this exact version.
  async function storeThumb(b: Broker, target: PluginDocRef, version: string | null) {
    if (!version) return;
    const png = await b.exportPreview();
    if (png) await pluginThumbPut(plugin.id, { ...target, etag: version }, png).catch(() => {});
  }

  /** Writes a draft now (window hidden, save refused), instead of on the next tick.
   *  True when the current content is in a draft. */
  async function flushDraft(): Promise<boolean> {
    if (writeSlot === null) return false;
    lastDraft = "";
    writeDraft();
    await drafting;
    return lastDraft !== "";
  }

  /** Close-time check: the plugin's flag, or the content differs from the loaded/saved version. */
  async function hasChanges(): Promise<boolean> {
    if (dirty()) return true;
    if (!broker || saving() || status() !== "ready" || savedHash === null) return false;
    try {
      const now = await digest(await broker.serialize());
      if (now === savedHash) return false;
      setPluginDirty(true);
      return true;
    } catch {
      // Can't tell: asking is safer than closing over edits we never saw.
      return true;
    }
  }

  /** Close without saving: the draft goes too, unless it is one the user hasn't decided on. */
  async function discard() {
    detach();
    await drafting;
    await clearDraft(ref());
  }

  return {
    id,
    ref,
    name,
    mime,
    status,
    error,
    dirty,
    saving,
    hasChanges,
    attach,
    detach,
    flushDraft,
    /** Re-reads the stored file (after a version restore); callers check it has no edits first. */
    reload: () => (broker ? attach(broker) : Promise.resolve()),
    save,
    discard,
    onPluginDirty: setPluginDirty,
    fault: (reason: string) => { detach(); fail(new Error(reason)); },
  };
}
