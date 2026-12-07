// Background plugin updates, on by default. Store installs only (signed, newer); a plugin with a
// document open is skipped so its files never change under the editor, and tried again next round.

import { createSignal } from "solid-js";
import { pluginInstall, pluginStoreList } from "../api/plugins";
import { cmpVersion, storeStatus } from "../routes/plugins/storeStatus";
import { isDesktopShell } from "../utils/platform";
import { t } from "../i18n";
import { getPref, setPref } from "./prefs";
import { openDoc, pluginsInstalled, refreshPlugins, setUpdatingPlugin } from "./plugins";
import { writeStoreCache } from "./pluginStoreCache";
import { toast } from "./toast";

const PREF = "plugins.autoUpdate";
// id -> version rolled back from. Auto-update leaves that version alone; a newer one still installs.
const SKIP_PREF = "plugins.skipUpdate";
const FIRST_CHECK_MS = 30_000;
const EVERY_MS = 6 * 60 * 60_000;

// Read in startPluginAutoUpdate: prefs load after this module is imported.
const [autoUpdate, setAutoUpdate] = createSignal(true);
export const pluginAutoUpdate = autoUpdate;

export function setPluginAutoUpdate(on: boolean) {
  setAutoUpdate(on);
  setPref(PREF, on);
  if (on) void updatePlugins();
}

const appVersion = () => import("@tauri-apps/api/app").then((m) => m.getVersion()).catch(() => null);

const skipped = () => getPref<Record<string, string>>(SKIP_PREF, {});

/** After a rollback: don't auto-update back to the version the user just left. */
export function skipUpdate(id: string, version: string) {
  setPref(SKIP_PREF, { ...skipped(), [id]: version });
}

/** A manual install or update ends the skip. */
export function clearSkippedUpdate(id: string) {
  const { [id]: _, ...rest } = skipped();
  setPref(SKIP_PREF, rest);
}

let running = false;

async function updatePlugins() {
  if (!autoUpdate() || running) return;
  running = true;
  try {
    await refreshPlugins();
    const installed = pluginsInstalled().filter((p) => p.source === "registry");
    if (installed.length === 0) return;
    const entries = await pluginStoreList();
    writeStoreCache(entries);
    const version = await appVersion();
    for (const e of entries) {
      const p = installed.find((i) => i.id === e.id);
      if (!p || storeStatus(e, p, version).kind !== "update" || openDoc()?.plugin.id === e.id) continue;
      const skip = skipped()[e.id];
      if (skip && cmpVersion(e.version, skip) <= 0) continue;
      setUpdatingPlugin(e.id);
      try {
        // Never widens access on its own: such an update waits for the user on the Plugins page.
        const m = await pluginInstall(e.id, false);
        // Before the flag clears: an open must never see the old version once its files are gone.
        await refreshPlugins();
        toast.ok(t("plugins.update.done", { name: m.manifest.name, version: m.version }));
      } catch (err) {
        console.warn(`plugin auto-update ${e.id} failed`, err);
      } finally {
        setUpdatingPlugin(null);
      }
    }
  } catch (err) {
    // Offline or the store is down: the next round retries.
    console.warn("plugin auto-update check failed", err);
  } finally {
    running = false;
  }
}

let started = false;

/** Once per app run; MainApp can remount (error reset, last account removed and re-added). */
export function startPluginAutoUpdate() {
  if (!isDesktopShell || started) return;
  started = true;
  setAutoUpdate(getPref(PREF, true));
  window.setTimeout(() => void updatePlugins(), FIRST_CHECK_MS);
  window.setInterval(() => void updatePlugins(), EVERY_MS);
}
