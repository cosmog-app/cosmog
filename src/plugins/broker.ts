// Host side of the plugin protocol (docs/PLUGINS.md). One broker per iframe. The sender is the
// iframe we created (`event.source`), never an id inside the message.

import type {
  InstalledPlugin, PluginClipboard, PluginDocLoad, PluginDocSerialized, PluginReply, PluginToastKind,
} from "../types";
import { isAndroid, realOs } from "../utils/platform";

export const PLUGIN_API_VERSIONS = [1];
/** Per-message payload cap, both directions. */
export const MAX_PLUGIN_BYTES = 128 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 30_000;
// A plugin that never says ready (script error, missing asset) must fail visibly, not load forever.
const BOOT_TIMEOUT_MS = 20_000;
const TOAST_MIN_GAP_MS = 2_000;
const TOAST_MAX_CHARS = 200;
// A save is a full upload; a looping plugin must not turn into back-to-back PUTs.
const SAVE_MIN_GAP_MS = 1_000;
const CLIPBOARD_MIN_GAP_MS = 250;
export const MAX_CLIPBOARD_TEXT = 10 * 1024 * 1024;
export const MAX_CLIPBOARD_PNG = 32 * 1024 * 1024;
const MAX_PREVIEW_BYTES = 1024 * 1024;

// Windows (WebView2) and Android serve custom schemes as http://<scheme>.localhost.
const ORIGIN = realOs === "windows" || isAndroid ? "http://cosmog-plugin.localhost" : "cosmog-plugin://localhost";

export function pluginEntryUrl(p: InstalledPlugin): string {
  const parts = [p.id, p.version, ...p.manifest.entry.split("/")].map(encodeURIComponent);
  return `${ORIGIN}/${parts.join("/")}`;
}

export interface BrokerEvents {
  onReady?: (apiVersion: number) => void;
  onDirty?: (dirty: boolean) => void;
  onSave?: () => void;
  onToast?: (kind: PluginToastKind, text: string) => void;
  /** Protocol violation or unsupported plugin; the frame should be torn down. */
  onFault?: (reason: string) => void;
  /** Host clipboard, asked for only while the frame has focus. Absent: the plugin gets `unsupported`. */
  onClipboardRead?: () => Promise<PluginClipboard>;
  onClipboardWrite?: (data: { text: string | null; png: ArrayBuffer | null }) => Promise<void>;
}

export interface Broker {
  ready: Promise<number>;
  load(doc: PluginDocLoad): Promise<void>;
  serialize(): Promise<ArrayBuffer>;
  setTheme(mode: "light" | "dark"): void;
  /** The last serialize() result was stored; the plugin moves its dirty baseline there. */
  saved(): void;
  /** Pinch caught by the host (Linux), in frame coordinates; the plugin replays it as Ctrl+wheel. */
  pinch(x: number, y: number, deltaY: number): void;
  /** Small PNG of the document, or null when the plugin has none. */
  exportPreview(): Promise<ArrayBuffer | null>;
  dispose(): void;
}

type Pending = { resolve: (v: unknown) => void; reject: (e: Error) => void; timer: number };

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

// Lets host-wide input (pinch) find the plugin under the pointer.
const byFrame = new WeakMap<HTMLIFrameElement, Broker>();
export const brokerForFrame = (f: HTMLIFrameElement) => byFrame.get(f) ?? null;

export function createBroker(frame: HTMLIFrameElement, ev: BrokerEvents): Broker {
  let seq = 0;
  let disposed = false;
  let lastToast = 0;
  let lastSave = 0;
  let lastClipboard = 0;
  const pending = new Map<string, Pending>();
  let markReady!: (v: number) => void;
  let failReady!: (e: Error) => void;
  const ready = new Promise<number>((res, rej) => { markReady = res; failReady = rej; });
  // Avoid an unhandled rejection when nobody awaits `ready` before a fault.
  ready.catch(() => {});
  const boot = window.setTimeout(() => fault("plugin did not start"), BOOT_TIMEOUT_MS);

  let started = false;
  const fault = (reason: string) => {
    window.clearTimeout(boot);
    failReady(new Error(reason));
    ev.onFault?.(reason);
  };

  // Opaque-origin frames can only be addressed with "*". The app CSP frame-src keeps the frame
  // on the plugin scheme, so the receiver is still our plugin document.
  const post = (msg: object, transfer: Transferable[] = []) => {
    frame.contentWindow?.postMessage({ cosmog: 1, ...msg }, "*", transfer);
  };

  const onMessage = (e: MessageEvent) => {
    if (disposed || e.source !== frame.contentWindow) return;
    const m = e.data;
    if (!isObj(m) || m.cosmog !== 1) return;

    if (typeof m.id === "string" && ("result" in m || "error" in m)) {
      const p = pending.get(m.id);
      if (!p) return;
      pending.delete(m.id);
      window.clearTimeout(p.timer);
      const reply = m as unknown as PluginReply;
      if (reply.error) p.reject(new Error(`${reply.error.code}: ${reply.error.message}`));
      else p.resolve(reply.result);
      return;
    }

    const params = isObj(m.params) ? m.params : {};
    switch (m.method) {
      case "ready": {
        // A second ready means the page reloaded and lost the document; saving now would write a blank one.
        if (started) {
          fault("plugin reloaded");
          return;
        }
        const v = params.apiVersion;
        if (typeof v !== "number" || !PLUGIN_API_VERSIONS.includes(v)) {
          fault(`unsupported apiVersion ${String(v)}`);
          return;
        }
        started = true;
        window.clearTimeout(boot);
        markReady(v);
        ev.onReady?.(v);
        return;
      }
      case "doc.dirty":
        ev.onDirty?.(params.dirty === true);
        return;
      case "shell.save": {
        const now = Date.now();
        if (now - lastSave < SAVE_MIN_GAP_MS) return;
        lastSave = now;
        ev.onSave?.();
        return;
      }
      case "clipboard.read":
      case "clipboard.write":
        if (typeof m.id === "string") void answerClipboard(m.id, m.method, params);
        return;
      case "ui.toast": {
        const now = Date.now();
        if (now - lastToast < TOAST_MIN_GAP_MS || typeof params.text !== "string") return;
        lastToast = now;
        const kind: PluginToastKind = params.kind === "error" || params.kind === "success" ? params.kind : "info";
        ev.onToast?.(kind, params.text.slice(0, TOAST_MAX_CHARS));
        return;
      }
      default:
        // v1 plugins send events only; a request (it has an id) gets an error so it never hangs.
        if (typeof m.id === "string") {
          post({ id: m.id, error: { code: "unknown_method", message: `unknown method ${String(m.method)}` } });
        }
        return;
    }
  };
  window.addEventListener("message", onMessage);

  const replyError = (id: string, code: string, message: string) => post({ id, error: { code, message } });

  // The plugin can't prove a user pressed a key, so the host only answers while its frame has
  // focus (the user is working in it), and no faster than a person pastes.
  async function answerClipboard(id: string, method: string, params: Record<string, unknown>) {
    const read = method === "clipboard.read";
    const handler = read ? ev.onClipboardRead : ev.onClipboardWrite;
    if (!started || !handler) return replyError(id, "unsupported", "clipboard is not available");
    if (!document.hasFocus() || document.activeElement !== frame) {
      return replyError(id, "not_focused", "the plugin is not focused");
    }
    const now = Date.now();
    if (now - lastClipboard < CLIPBOARD_MIN_GAP_MS) return replyError(id, "rate_limited", "too many clipboard calls");
    lastClipboard = now;
    try {
      if (read) {
        const out = await ev.onClipboardRead!();
        if (disposed) return;
        const text = out.text !== null && out.text.length <= MAX_CLIPBOARD_TEXT ? out.text : null;
        const png = out.png && out.png.byteLength <= MAX_CLIPBOARD_PNG ? out.png : null;
        post({ id, result: { text, png } }, png ? [png] : []);
      } else {
        const text = typeof params.text === "string" ? params.text : null;
        const png = params.png instanceof ArrayBuffer ? params.png : null;
        if (text === null && png === null) return replyError(id, "bad_request", "nothing to write");
        if ((text?.length ?? 0) > MAX_CLIPBOARD_TEXT || (png?.byteLength ?? 0) > MAX_CLIPBOARD_PNG) {
          return replyError(id, "too_large", "clipboard data too large");
        }
        await ev.onClipboardWrite!({ text, png });
        if (!disposed) post({ id, result: null });
      }
    } catch (e) {
      if (!disposed) replyError(id, "clipboard_failed", String((e as Error)?.message ?? e));
    }
  }

  const request = async <T>(method: string, params: unknown, transfer: Transferable[] = [], timeoutMs = DEFAULT_TIMEOUT_MS): Promise<T> => {
    await ready;
    if (disposed) throw new Error("plugin closed");
    const id = String(++seq);
    return new Promise<T>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        pending.delete(id);
        reject(new Error(`${method} timed out`));
      }, timeoutMs);
      pending.set(id, { resolve: resolve as (v: unknown) => void, reject, timer });
      post({ id, method, params }, transfer);
    });
  };

  const broker: Broker = {
    ready,
    async load(doc) {
      if (doc.bytes.byteLength > MAX_PLUGIN_BYTES) throw new Error("document too large for plugin");
      await request<null>("doc.load", doc, [doc.bytes]);
    },
    async serialize() {
      const r = await request<PluginDocSerialized>("doc.serialize", {});
      if (!isObj(r) || !(r.bytes instanceof ArrayBuffer)) throw new Error("plugin returned no bytes");
      if (r.bytes.byteLength > MAX_PLUGIN_BYTES) throw new Error("plugin returned too much data");
      return r.bytes;
    },
    setTheme(mode) {
      void ready.then(() => post({ method: "ui.theme", params: { mode } }), () => {});
    },
    saved() {
      if (!disposed) post({ method: "doc.saved" });
    },
    pinch(x, y, deltaY) {
      if (!disposed) post({ method: "ui.pinch", params: { x, y, deltaY } });
    },
    async exportPreview() {
      const r = await request<{ png?: unknown }>("doc.exportPreview", {}).catch(() => null);
      if (!isObj(r) || !(r.png instanceof ArrayBuffer) || r.png.byteLength > MAX_PREVIEW_BYTES) return null;
      return r.png;
    },
    dispose() {
      disposed = true;
      window.clearTimeout(boot);
      window.removeEventListener("message", onMessage);
      for (const p of pending.values()) {
        window.clearTimeout(p.timer);
        p.reject(new Error("plugin closed"));
      }
      pending.clear();
      failReady(new Error("plugin closed"));
      byFrame.delete(frame);
    },
  };
  byFrame.set(frame, broker);
  return broker;
}
