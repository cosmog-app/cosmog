// Draft and save rules of the document controller, with the IPC, dialogs and plugin faked.

import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Broker } from "../broker";
import type { InstalledPlugin, PluginDocRef } from "../../types";

const api = vi.hoisted(() => ({
  pluginDocRead: vi.fn(),
  pluginDocWrite: vi.fn(),
  pluginDraftGet: vi.fn(),
  pluginDraftPut: vi.fn(),
  pluginDraftClear: vi.fn(),
  pluginThumbPut: vi.fn(),
  headObject: vi.fn(),
  confirmDialog: vi.fn(),
  noteDraft: vi.fn(),
  warn: vi.fn(),
}));

vi.mock("../../api/plugins", () => ({
  pluginDocRead: api.pluginDocRead,
  pluginDocWrite: api.pluginDocWrite,
  pluginDraftGet: api.pluginDraftGet,
  pluginDraftPut: api.pluginDraftPut,
  pluginDraftClear: api.pluginDraftClear,
  pluginThumbPut: api.pluginThumbPut,
}));
vi.mock("../../api/objects", () => ({ headObject: api.headObject }));
vi.mock("../../state/confirm", () => ({ confirmDialog: api.confirmDialog }));
vi.mock("../../state/pluginDrafts", () => ({ noteDraft: api.noteDraft }));
vi.mock("../../state/toast", () => ({ toast: { warn: api.warn } }));
vi.mock("../../i18n", () => ({ t: (k: string) => k }));

const { createDocTab } = await import("./docTab");

const enc = (s: string) => new TextEncoder().encode(s).buffer as ArrayBuffer;
const dec = (b: ArrayBuffer) => new TextDecoder().decode(b);
const wire = (code: string) => new Error(JSON.stringify({ code, detail: code }));

const plugin = { id: "excalidraw", manifest: { name: "Excalidraw" } } as unknown as InstalledPlugin;
const ref: PluginDocRef = { accountId: "a", bucket: "b", key: "d/plan.excalidraw" };

/** A plugin that shows whatever it was given and serializes its current content. */
function fakeBroker() {
  let content = "";
  let broken = false;
  const b = {
    ready: Promise.resolve(1),
    load: vi.fn(async (doc: { bytes: ArrayBuffer }) => { content = dec(doc.bytes); }),
    serialize: vi.fn(async () => {
      if (broken) throw new Error("doc.serialize timed out");
      return enc(content);
    }),
    saved: vi.fn(),
    exportPreview: vi.fn(async () => null),
    setTheme: vi.fn(),
    pinch: vi.fn(),
    dispose: vi.fn(),
  };
  return {
    broker: b as unknown as Broker, b,
    edit: (s: string) => { content = s; },
    breakSerialize: () => { broken = true; },
  };
}

const draft = (text: string, baseEtag = "e1") =>
  ({ meta: { baseEtag, savedAt: 1, encrypted: false }, bytes: enc(text) });

beforeEach(() => {
  vi.clearAllMocks();
  api.pluginDocRead.mockResolvedValue({ meta: { etag: "e1", contentType: null, lastModified: null }, bytes: enc("stored") });
  api.pluginDraftGet.mockResolvedValue(null);
  api.pluginDraftPut.mockResolvedValue(undefined);
  api.pluginDraftClear.mockResolvedValue(undefined);
  api.pluginDocWrite.mockResolvedValue("e2");
});

async function open() {
  const tab = createDocTab(plugin, ref, "application/json");
  const f = fakeBroker();
  await tab.attach(f.broker);
  return { tab, ...f };
}

describe("restore prompt", () => {
  it("restoring loads the draft and marks the tab dirty", async () => {
    api.pluginDraftGet.mockResolvedValue(draft("unsaved"));
    api.confirmDialog.mockResolvedValue(true);
    const { tab, b } = await open();
    expect(dec(b.load.mock.calls[0][0].bytes)).toBe("unsaved");
    expect(tab.dirty()).toBe(true);
  });

  it("dismissing keeps the draft through a clean close", async () => {
    api.pluginDraftGet.mockResolvedValue(draft("unsaved"));
    api.confirmDialog.mockResolvedValue(null);
    const { tab, b } = await open();
    expect(dec(b.load.mock.calls[0][0].bytes)).toBe("stored");
    expect(await tab.hasChanges()).toBe(false);
    await tab.discard();
    expect(api.pluginDraftClear).not.toHaveBeenCalled();
  });

  it("dismissing never overwrites the old draft with new edits", async () => {
    vi.useFakeTimers();
    try {
      api.pluginDraftGet.mockResolvedValue(draft("unsaved"));
      api.confirmDialog.mockResolvedValue(null);
      const { tab, edit } = await open();
      edit("new edits");
      tab.onPluginDirty(true);
      await vi.advanceTimersByTimeAsync(6_000);
      await tab.flushDraft();
      expect(api.pluginDraftPut).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("discarding in the prompt clears the draft", async () => {
    api.pluginDraftGet.mockResolvedValue(draft("unsaved"));
    api.confirmDialog.mockResolvedValue(false);
    await open();
    expect(api.pluginDraftClear).toHaveBeenCalledWith("excalidraw", ref);
  });

  it("an unreadable draft is kept and the user is told", async () => {
    api.pluginDraftGet.mockRejectedValue(wire("keyring"));
    const { tab } = await open();
    expect(tab.status()).toBe("ready");
    expect(api.warn).toHaveBeenCalled();
    await tab.discard();
    expect(api.pluginDraftClear).not.toHaveBeenCalled();
  });
});

describe("drafts", () => {
  it("a dirty tab writes its draft with the location and marks the file", async () => {
    const { tab, edit } = await open();
    edit("typed");
    tab.onPluginDirty(true);
    await tab.flushDraft();
    expect(api.pluginDraftPut).toHaveBeenCalledWith("excalidraw", { ...ref, baseEtag: "e1" }, expect.anything());
    expect(api.noteDraft).toHaveBeenCalledWith(ref, true);
  });

  it("a clean tab writes no draft", async () => {
    const { tab } = await open();
    await tab.flushDraft();
    expect(api.pluginDraftPut).not.toHaveBeenCalled();
  });
});

describe("close check", () => {
  it("asks when the content can't be read back", async () => {
    const { tab, breakSerialize } = await open();
    breakSerialize();
    expect(await tab.hasChanges()).toBe(true);
  });

  it("sees changes the plugin never reported", async () => {
    const { tab, edit } = await open();
    edit("silently changed");
    expect(await tab.hasChanges()).toBe(true);
  });
});

describe("save", () => {
  it("does not upload an unchanged document", async () => {
    const { tab } = await open();
    expect(await tab.save()).toBe(false);
    expect(api.pluginDocWrite).not.toHaveBeenCalled();
  });

  it("saves conditionally on the loaded etag and clears the draft", async () => {
    const { tab, b, edit } = await open();
    edit("v2");
    tab.onPluginDirty(true);
    expect(await tab.save()).toBe(true);
    expect(api.pluginDocWrite.mock.calls[0][0]).toMatchObject({ ...ref, ifMatch: "e1", create: false });
    expect(b.saved).toHaveBeenCalled();
    expect(api.pluginDraftClear).toHaveBeenCalledWith("excalidraw", ref);
  });

  it("overwrite after a conflict uses the current etag", async () => {
    const { tab, edit } = await open();
    edit("mine");
    tab.onPluginDirty(true);
    api.pluginDocWrite.mockRejectedValueOnce(wire("conflict")).mockResolvedValueOnce("e3");
    api.confirmDialog.mockResolvedValue(true);
    api.headObject.mockResolvedValue({ etag: "theirs" });
    expect(await tab.save()).toBe(true);
    expect(api.pluginDocWrite.mock.calls[1][0]).toMatchObject({ ifMatch: "theirs", create: false });
  });

  it("overwrite on a provider without etags replaces the file on purpose", async () => {
    api.pluginDocRead.mockResolvedValue({ meta: { etag: null, contentType: null, lastModified: null }, bytes: enc("stored") });
    const { tab, edit } = await open();
    edit("mine");
    tab.onPluginDirty(true);
    api.pluginDocWrite.mockRejectedValueOnce(wire("conflict")).mockResolvedValueOnce(null);
    api.confirmDialog.mockResolvedValue(true);
    api.headObject.mockResolvedValue({ etag: null });
    expect(await tab.save()).toBe(true);
    expect(api.pluginDocWrite.mock.calls[1][0]).toMatchObject({ overwrite: true });
    expect(api.pluginDocWrite.mock.calls[1][0].ifMatch).toBeUndefined();
  });

  it("overwrite shows a failed HEAD instead of turning it into a conflict", async () => {
    const { tab, edit } = await open();
    edit("mine");
    tab.onPluginDirty(true);
    api.pluginDocWrite.mockRejectedValueOnce(wire("conflict"));
    api.confirmDialog.mockResolvedValue(true);
    api.headObject.mockRejectedValue(wire("access_denied"));
    await expect(tab.save()).rejects.toThrow("access_denied");
    expect(api.pluginDocWrite).toHaveBeenCalledTimes(1);
  });

  it("overwrite of a file deleted elsewhere creates it again", async () => {
    const { tab, edit } = await open();
    edit("mine");
    tab.onPluginDirty(true);
    api.pluginDocWrite.mockRejectedValueOnce(wire("conflict")).mockResolvedValueOnce("e9");
    api.confirmDialog.mockResolvedValue(true);
    api.headObject.mockRejectedValue(wire("object_not_found"));
    expect(await tab.save()).toBe(true);
    expect(api.pluginDocWrite.mock.calls[1][0]).toMatchObject({ create: true });
  });
});
