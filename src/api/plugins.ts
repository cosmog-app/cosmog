import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { InstalledPlugin, PluginDocMeta, PluginDocRef, PluginDraftEntry, PluginDraftMeta, StoreEntry } from "../types";

export const pluginList = (): Promise<InstalledPlugin[]> => invoke("plugin_list");

export const pluginRemove = (id: string): Promise<void> => invoke("plugin_remove", { id });

/** Back to the version kept from the last update. */
export const pluginRollback = (id: string): Promise<InstalledPlugin> => invoke("plugin_rollback", { id });

/** While a plugin document is open, tray Quit asks the window first (`app-quit-requested`). */
export const appSetQuitGuard = (on: boolean): Promise<void> => invoke("app_set_quit_guard", { on });
/** Tells Rust a tray quit request arrived; unacknowledged, it exits on its own after a few seconds. */
export const appQuitAck = (): Promise<void> => invoke("app_quit_ack");


// ── store (phase 3) ──

export const pluginStoreList = (): Promise<StoreEntry[]> => invoke("plugin_store_list");

/** Installs or updates to the version the store lists now; the backend re-reads the catalog.
 *  An update that asks for permissions not in `approvedPermissions` fails with
 *  `plugin_permissions_changed` (detail: the new permissions, comma separated). */
export const pluginInstall = (id: string, approvedPermissions: string[] = []): Promise<InstalledPlugin> =>
  invoke("plugin_install", { id, approvedPermissions });

export interface InstallProgress { id: string; done: number; total: number | null }
export const onInstallProgress = (fn: (p: InstallProgress) => void) =>
  listen<InstallProgress>("plugin-install-progress", (e) => fn(e.payload));

// ── document plugins (phase 2) ──

/** Raw IPC body for write commands; parameters ride in a base64 JSON header (keys may be non-ASCII). */
function metaHeader(meta: object): Record<string, string> {
  const utf8 = new TextEncoder().encode(JSON.stringify(meta));
  let bin = "";
  for (const b of utf8) bin += String.fromCharCode(b);
  return { "x-cosmog-meta": btoa(bin) };
}

/** A raw IPC reply as an ArrayBuffer. Tauri's postMessage fallback (custom-protocol IPC blocked,
 *  or Android) delivers raw bytes as a number array instead. */
export function asArrayBuffer(x: unknown): ArrayBuffer {
  if (x instanceof ArrayBuffer) return x;
  if (ArrayBuffer.isView(x)) return x.buffer.slice(x.byteOffset, x.byteOffset + x.byteLength) as ArrayBuffer;
  if (Array.isArray(x)) return Uint8Array.from(x as number[]).buffer;
  throw new Error("expected bytes from the app");
}

/** Splits a `[u32 LE meta len][meta JSON][bytes]` reply. Empty reply = nothing there. */
function unframe<M>(reply: unknown): { meta: M; bytes: ArrayBuffer } | null {
  const buf = asArrayBuffer(reply);
  if (buf.byteLength === 0) return null;
  const n = new DataView(buf).getUint32(0, true);
  const meta = JSON.parse(new TextDecoder().decode(new Uint8Array(buf, 4, n))) as M;
  return { meta, bytes: buf.slice(4 + n) };
}

export async function pluginDocRead(ref: PluginDocRef): Promise<{ meta: PluginDocMeta; bytes: ArrayBuffer }> {
  const out = unframe<PluginDocMeta>(await invoke<unknown>("plugin_doc_read", { ...ref }));
  if (!out) throw new Error("empty document reply");
  return out;
}

/** Save over the version that was loaded (`ifMatch`) or create a new file (`create`). Rejects with
 *  code `conflict` when someone else changed it. Returns the new etag. */
export const pluginDocWrite = (
  ref: PluginDocRef & { mime: string; ifMatch?: string | null; create?: boolean; overwrite?: boolean },
  bytes: ArrayBuffer | Uint8Array,
): Promise<string | null> => invoke("plugin_doc_write", bytes, { headers: metaHeader(ref) });

export const pluginTemplate = (pluginId: string, ext: string): Promise<ArrayBuffer> =>
  invoke<unknown>("plugin_template", { pluginId, ext }).then(asArrayBuffer);

/** Slot 1 holds edits made while the user hadn't decided on the slot 0 draft. */
export type DraftSlot = 0 | 1;

export async function pluginDraftGet(pluginId: string, ref: PluginDocRef, slot: DraftSlot = 0): Promise<{ meta: PluginDraftMeta; bytes: ArrayBuffer } | null> {
  return unframe<PluginDraftMeta>(await invoke<unknown>("plugin_draft_get", { pluginId, ...ref, slot }));
}

export const pluginDraftList = (accountId: string, bucket: string): Promise<PluginDraftEntry[]> =>
  invoke("plugin_draft_list", { accountId, bucket });

export const pluginDraftCount = (pluginId: string): Promise<number> => invoke("plugin_draft_count", { pluginId });

export const pluginDraftPut = (pluginId: string, ref: PluginDocRef & { baseEtag: string | null; slot?: DraftSlot }, bytes: ArrayBuffer | Uint8Array): Promise<void> =>
  invoke("plugin_draft_put", bytes, { headers: metaHeader({ pluginId, ...ref }) });

export const pluginDraftClear = (pluginId: string, ref: PluginDocRef, slot: DraftSlot = 0): Promise<void> =>
  invoke("plugin_draft_clear", { pluginId, ...ref, slot });

/** Local preview PNG for the stored version `etag`. */
export const pluginThumbPut = (pluginId: string, ref: PluginDocRef & { etag: string }, png: ArrayBuffer): Promise<void> =>
  invoke("plugin_thumb_put", png, { headers: metaHeader({ pluginId, ...ref }) });

/** The preview for exactly this version, or null. */
export const pluginThumbGet = async (pluginId: string, ref: PluginDocRef & { etag: string }): Promise<ArrayBuffer | null> => {
  const buf = asArrayBuffer(await invoke<unknown>("plugin_thumb_get", { pluginId, ...ref }));
  return buf.byteLength > 0 ? buf : null;
};
