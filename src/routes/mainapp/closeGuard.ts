import { createEffect, onCleanup } from "solid-js";
import { appCloseQuits } from "../../api/folderUpload";
import { appQuitAck, appSetQuitGuard } from "../../api/plugins";
import { nwQuitBackground } from "../../api/nightWatcher";
import { movingFolderJobs } from "../../state/folderJobs";
import { activeDownloadOps, activeMoveCopyOps } from "../../state/downloadOps";
import { closeDocForQuit, openDoc } from "../../state/plugins";
import { confirmDialog } from "../../state/confirm";
import { isDesktopShell } from "../../utils/platform";
import { t } from "../../i18n";

type Win = Awaited<ReturnType<typeof getWin>>;
const getWin = async () => (await import("@tauri-apps/api/window")).getCurrentWindow();
// Tauri's unlisten returns a promise despite its `() => void` type.
const release = (fn: () => unknown) => { void Promise.resolve().then(fn).catch(() => {}); };

// While a folder job moves, a bulk download, move or copy runs or a plugin document is open, a close that really quits asks first.
// The listener always preventDefaults (Tauri's JS default would destroy the window, even in tray
// mode); to close it unlistens and re-issues close(), so Rust's own CloseRequested handling decides.
// An open document is checked at close time, since its dirty flag may lag the content.
const needed = () => movingFolderJobs().length > 0 || activeDownloadOps().length > 0 || activeMoveCopyOps().length > 0 || openDoc() !== null;

export function useCloseGuard() {
  if (!isDesktopShell) return;
  let unlisten: (() => void) | null = null;
  let pending = false;
  let asking = false;
  // A tray Quit that arrived while another prompt was open; run once that prompt ends.
  let quitQueued = false;
  // A quit prompt is up: a repeat Quit is the same request, answered by that prompt.
  let quitting = false;

  async function shouldClose(): Promise<boolean> {
    const quits = await appCloseQuits().catch(() => null);
    // Keep-alive: Rust already hid the window.
    if (quits === false) return false;
    if (!needed()) return true;
    // Unknown state: behave as without the guard, except that unsaved edits still get asked about.
    if (quits === null && !openDoc()) return true;
    if (movingFolderJobs().length > 0) {
      const ok = await confirmDialog({
        title: t("folderUpload.close.title"),
        body: t("folderUpload.close.body"),
        confirmLabel: t("folderUpload.close.confirm"),
        cancelLabel: t("folderUpload.close.keep"),
        danger: true,
      }).catch(() => false);
      if (ok !== true) return false;
    }
    if (activeDownloadOps().length > 0) {
      const ok = await confirmDialog({
        title: t("bulkDownload.close.title"),
        body: t("bulkDownload.close.body"),
        confirmLabel: t("folderUpload.close.confirm"),
        cancelLabel: t("folderUpload.close.keep"),
        danger: true,
      }).catch(() => false);
      if (ok !== true) return false;
    }
    if (activeMoveCopyOps().length > 0) {
      const ok = await confirmDialog({
        title: t("moveCopy.close.title"),
        body: t("moveCopy.close.body"),
        confirmLabel: t("folderUpload.close.confirm"),
        cancelLabel: t("folderUpload.close.keep"),
        danger: true,
      }).catch(() => false);
      if (ok !== true) return false;
    }
    // Last, because Save / Don't save closes the document.
    return !openDoc() || (await closeDocForQuit().catch(() => false));
  }

  async function closeUnguarded(win: Win) {
    const fn = unlisten;
    unlisten = null;
    // Tauri's unlisten is async; Rust must see no JS listener before close() or it would block it again.
    try { await fn?.(); await win.close(); } catch { /* window stays open */ }
    // Still alive (hidden to tray or close refused): re-arm if still needed.
    setTimeout(sync, 1000);
  }

  async function register() {
    pending = true;
    try {
      const win = await getWin();
      const fn = await win.onCloseRequested(async (evt) => {
        evt.preventDefault();
        if (asking) return;
        asking = true;
        try {
          if (await shouldClose()) await closeUnguarded(win);
        } finally { asking = false; sync(); void runQueuedQuit(); }
      });
      if (!needed()) release(fn); else unlisten = fn;
    } catch { /* no window API: close behaves as before */ }
    pending = false;
  }

  function sync() {
    const need = needed();
    if (need && !unlisten && !pending) void register();
    // Not mid-prompt: Save / Don't save closes the document, and dropping the listener then would
    // race closeUnguarded, which must await the unlisten itself before close().
    if (!need && unlisten && !asking) { release(unlisten); unlisten = null; }
  }

  async function runQueuedQuit() {
    if (!quitQueued || asking) return;
    quitQueued = false;
    asking = true;
    quitting = true;
    try {
      if (await closeDocForQuit().catch(() => false)) await nwQuitBackground();
    } finally { asking = false; quitting = false; }
  }

  createEffect(sync);
  onCleanup(() => { if (unlisten) release(unlisten); unlisten = null; });

  // Tray Quit skips the window's close, so Rust asks here first while a document is open.
  createEffect(() => { void appSetQuitGuard(openDoc() !== null).catch(() => {}); });
  let unlistenQuit: (() => void) | null = null;
  void import("@tauri-apps/api/event")
    .then(({ listen }) => listen("app-quit-requested", () => {
      void appQuitAck().catch(() => {});
      if (quitting) return;
      quitQueued = true;
      void runQueuedQuit();
    }))
    .then((fn) => { unlistenQuit = fn; })
    .catch(() => {});
  onCleanup(() => { if (unlistenQuit) release(unlistenQuit); });
}
