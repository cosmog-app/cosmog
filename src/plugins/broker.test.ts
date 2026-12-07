// Host side of the plugin protocol: who may talk, how often, and what the clipboard bridge allows.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../utils/platform", () => ({ isAndroid: false, realOs: "linux" }));

const { createBroker } = await import("./broker");

let frame: HTMLIFrameElement;
let sent: unknown[];

beforeEach(() => {
  frame = document.createElement("iframe");
  document.body.appendChild(frame);
  sent = [];
  vi.spyOn(frame.contentWindow!, "postMessage").mockImplementation((m: unknown) => { sent.push(m); });
});

afterEach(() => {
  frame.remove();
  vi.restoreAllMocks();
});

/** A message as if posted by the plugin page in `frame` (or by `source`). */
function fromPlugin(data: object, source: Window | null = frame.contentWindow) {
  window.dispatchEvent(new MessageEvent("message", { data: { cosmog: 1, ...data }, source }));
}

const flush = () => new Promise((r) => setTimeout(r, 0));
const replyTo = (id: string) => sent.find((m) => (m as { id?: string }).id === id) as
  { result?: unknown; error?: { code: string } } | undefined;

function focusFrame(on: boolean) {
  vi.spyOn(document, "hasFocus").mockReturnValue(on);
  vi.spyOn(document, "activeElement", "get").mockReturnValue(on ? frame : document.body);
}

describe("broker", () => {
  it("ignores messages from any other window", async () => {
    const onSave = vi.fn();
    const b = createBroker(frame, { onSave });
    fromPlugin({ method: "ready", params: { apiVersion: 1 } });
    fromPlugin({ method: "shell.save" }, window);
    expect(onSave).not.toHaveBeenCalled();
    b.dispose();
  });

  it("throttles shell.save", () => {
    const onSave = vi.fn();
    const b = createBroker(frame, { onSave });
    fromPlugin({ method: "ready", params: { apiVersion: 1 } });
    for (let i = 0; i < 20; i++) fromPlugin({ method: "shell.save" });
    expect(onSave).toHaveBeenCalledTimes(1);
    b.dispose();
  });

  it("answers clipboard requests only while its frame has focus", async () => {
    const onClipboardRead = vi.fn(async () => ({ text: "hello", png: null }));
    const b = createBroker(frame, { onClipboardRead });
    fromPlugin({ method: "ready", params: { apiVersion: 1 } });

    focusFrame(false);
    fromPlugin({ id: "1", method: "clipboard.read" });
    await flush();
    expect(replyTo("1")?.error?.code).toBe("not_focused");
    expect(onClipboardRead).not.toHaveBeenCalled();

    focusFrame(true);
    fromPlugin({ id: "2", method: "clipboard.read" });
    await flush();
    expect(replyTo("2")?.result).toEqual({ text: "hello", png: null });

    // Faster than a person pastes: refused.
    fromPlugin({ id: "3", method: "clipboard.read" });
    await flush();
    expect(replyTo("3")?.error?.code).toBe("rate_limited");
    b.dispose();
  });

  it("reports the clipboard as unsupported without a host handler", async () => {
    const b = createBroker(frame, {});
    fromPlugin({ method: "ready", params: { apiVersion: 1 } });
    focusFrame(true);
    fromPlugin({ id: "1", method: "clipboard.write", params: { text: "x" } });
    await flush();
    expect(replyTo("1")?.error?.code).toBe("unsupported");
    b.dispose();
  });

  it("refuses an empty or oversized clipboard write", async () => {
    const onClipboardWrite = vi.fn(async () => {});
    const b = createBroker(frame, { onClipboardWrite });
    fromPlugin({ method: "ready", params: { apiVersion: 1 } });
    focusFrame(true);
    fromPlugin({ id: "1", method: "clipboard.write", params: {} });
    await flush();
    expect(replyTo("1")?.error?.code).toBe("bad_request");
    await new Promise((r) => setTimeout(r, 300));
    fromPlugin({ id: "2", method: "clipboard.write", params: { text: "x".repeat(10 * 1024 * 1024 + 1) } });
    await flush();
    expect(replyTo("2")?.error?.code).toBe("too_large");
    expect(onClipboardWrite).not.toHaveBeenCalled();
    b.dispose();
  });

  it("does not answer the clipboard before the plugin said ready", async () => {
    const onClipboardRead = vi.fn(async () => ({ text: "secret", png: null }));
    const b = createBroker(frame, { onClipboardRead });
    focusFrame(true);
    fromPlugin({ id: "1", method: "clipboard.read" });
    await flush();
    expect(replyTo("1")?.error?.code).toBe("unsupported");
    expect(onClipboardRead).not.toHaveBeenCalled();
    b.dispose();
  });
});
