// One document open in its plugin, over the app (like the image editor). See docs/PLUGINS.md.

import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { closeOpenDoc, setDocCloser, type OpenDoc } from "../state/plugins";
import { confirmDialog } from "../state/confirm";
import { toast } from "../state/toast";
import { IconActivity, IconSave, IconX } from "../utils/icons";
import { parseWireError } from "../utils/wireError";
import { VersionHistoryModal } from "../routes/browse/versionHistory/VersionHistoryModal";
import { t } from "../i18n";
import { PluginFrame } from "./PluginFrame";
import { createDocTab } from "./shell/docTab";
import { readClipboard, writeClipboard } from "./clipboard";

export function PluginEditor(props: { doc: OpenDoc }) {
  const tab = createDocTab(props.doc.plugin, props.doc.ref, props.doc.mime);
  const where = () => {
    const { bucket, key } = tab.ref();
    const dir = key.slice(0, key.lastIndexOf("/") + 1);
    return `${bucket}/${dir}`;
  };

  const [history, setHistory] = createSignal(false);

  async function save() {
    try {
      if (await tab.save()) {
        toast.ok(t("plugins.shell.saved", { name: tab.name() }));
        props.doc.onSaved?.();
      }
    } catch (e) {
      // No write access here: the edits stay on this device as a draft instead of being lost.
      if (parseWireError(e).code === "access_denied") {
        const kept = await tab.flushDraft().catch(() => false);
        toast.warn(t(kept ? "plugins.shell.readOnlyBody" : "plugins.shell.readOnlyNoDraft"), t("plugins.shell.readOnly"));
        return;
      }
      toast.err(e);
    }
  }

  // A restored version replaces the stored file: reload it unless there are edits, which then
  // meet the restored version as a conflict on save.
  async function afterRestore() {
    props.doc.onSaved?.();
    // hasChanges compares content; the plugin's dirty flag can lag behind the latest edit.
    if (!(await tab.hasChanges())) void tab.reload();
  }

  /** Asks Save / Don't save / Cancel when there are changes. False when the user cancelled. */
  async function close(): Promise<boolean> {
    if (tab.saving()) return false;
    // A crashed plugin can't save, and one still loading hasn't offered its draft yet: closing
    // keeps the draft so the next open offers to restore it.
    if (tab.status() !== "ready") {
      tab.detach();
      closeOpenDoc();
      return true;
    }
    if (await tab.hasChanges()) {
      const choice = await confirmDialog({
        title: t("plugins.shell.close.title", { name: tab.name() }),
        body: t("plugins.shell.close.body"),
        confirmLabel: t("common.save"),
        cancelLabel: t("plugins.shell.close.discard"),
        cancelDanger: true,
        dismissLabel: t("common.cancel"),
      });
      if (choice === null) return false;
      if (choice) {
        await save();
        if (tab.dirty()) return false;
      } else {
        await tab.discard();
      }
    } else {
      // Undone back to the saved state: a draft from the dirty moments must not come back.
      await tab.discard();
    }
    closeOpenDoc();
    return true;
  }

  // Quitting the app goes through the same Save / Don't save prompt.
  setDocCloser(close);
  onCleanup(() => { tab.detach(); setDocCloser(null); });

  // A hidden window may have its timers slowed; write the draft before that can matter.
  onMount(() => {
    const onHide = () => { if (document.visibilityState === "hidden") void tab.flushDraft(); };
    document.addEventListener("visibilitychange", onHide);
    onCleanup(() => document.removeEventListener("visibilitychange", onHide));
  });

  // Ctrl/Cmd+S while focus is on the host bar (inside the frame the SDK sends shell.save).
  onMount(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.shiftKey || e.altKey || e.key.toLowerCase() !== "s") return;
      e.preventDefault();
      void save();
    };
    window.addEventListener("keydown", onKey);
    onCleanup(() => window.removeEventListener("keydown", onKey));
  });

  return (
    <div class="peditor" role="dialog" aria-label={tab.name()}>
      <div class="peditor-bar">
        <span class="peditor-name" title={`${tab.ref().bucket}/${tab.ref().key}`}>{tab.name()}</span>
        <Show when={tab.dirty()}>
          <span class="peditor-dot" title={t("plugins.shell.unsaved")} />
        </Show>
        <span class="peditor-where">{where()}</span>
        <span class="peditor-plugin">{props.doc.plugin.manifest.name}</span>
        <button class="icon-btn" title={t("plugins.shell.history")} aria-label={t("plugins.shell.history")}
                disabled={tab.status() !== "ready"} onClick={() => setHistory(true)}>
          <IconActivity size={15} />
        </button>
        <button class="btn-primary peditor-save" disabled={!tab.dirty() || tab.saving() || tab.status() !== "ready"}
                onClick={() => void save()}>
          <IconSave size={14} />
          {tab.saving() ? t("common.saving") : t("common.save")}
        </button>
        <button class="icon-btn" title={t("common.close")} aria-label={t("common.close")} onClick={() => void close()}>
          <IconX size={16} />
        </button>
      </div>
      <div class="peditor-stage">
        <PluginFrame
          plugin={props.doc.plugin}
          onBroker={(b) => void tab.attach(b)}
          events={{
            onDirty: (d) => tab.onPluginDirty(d),
            onSave: () => void save(),
            onFault: (r) => tab.fault(r),
            onClipboardRead: readClipboard,
            onClipboardWrite: writeClipboard,
            // Titled with the plugin's name so its text never passes for an app message.
            onToast: (kind, text) => kind === "error"
              ? toast.warn(text, props.doc.plugin.manifest.name)
              : toast.info(props.doc.plugin.manifest.name, text),
          }}
        />
        <Show when={tab.status() !== "ready"}>
          <div class="peditor-cover" classList={{ err: tab.status() === "error" }}>
            {tab.status() === "error" ? t("plugins.shell.tab.failed", { reason: tab.error() ?? "" }) : t("common.loading")}
          </div>
        </Show>
      </div>
      <Show when={history()}>
        <VersionHistoryModal accountId={tab.ref().accountId} bucket={tab.ref().bucket} objectKey={tab.ref().key}
                             onClose={() => setHistory(false)} onChanged={afterRestore} />
      </Show>
    </div>
  );
}
