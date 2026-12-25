import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createComponent, render } from "solid-js/web";
import ExcelJS from "exceljs";
import type { CachedObjectMeta } from "../../types";

// Only the IPC boundary, the confirm prompt and CodeMirror are faked; the components are real.
const api = vi.hoisted(() => ({
  previewObject: vi.fn(),
  putObjectText: vi.fn(),
  putObjectBytes: vi.fn(),
  presignGet: vi.fn(),
}));
const editor = vi.hoisted(() => ({ props: null as any }));
vi.mock("../../api/objects", () => api);
vi.mock("../../state/confirm", () => ({ confirmDialog: async () => true }));
vi.mock("../../utils/notify", async (orig) => ({ ...(await orig<object>()), notify: vi.fn() }));
vi.mock("../../utils/CodeEditor", () => ({
  CodeEditor: () => null,
  EditorModal: (p: any) => { editor.props = p; return null; },
}));

import { PreviewPane } from "./PreviewPane";
import { SheetPreview } from "./preview/SheetModal";

const obj = (key: string, content_type: string, size: number) => ({
  account_id: "a", bucket: "b", key, basename: key, size, content_type,
  etag: '"v1"', last_modified: 0, storage_class: null,
}) as unknown as CachedObjectMeta;

const serve = (bytes: number[]) => {
  api.previewObject.mockResolvedValue({ bytes, content_type: null, total_size: bytes.length, truncated: false, etag: '"v1"' });
};

let host: HTMLDivElement;
let dispose: () => void = () => {};
beforeEach(() => {
  vi.clearAllMocks();
  editor.props = null;
  host = document.createElement("div");
  document.body.append(host);
});
afterEach(() => { dispose(); host.remove(); });

const settle = () => new Promise((r) => setTimeout(r, 50));

async function openTextEditor(bytes: number[]) {
  serve(bytes);
  dispose = render(() => createComponent(PreviewPane, {
    obj: obj("notes.txt", "text/plain", bytes.length), encrypted: false,
    onClose() {}, onDownload() {}, onCopyLink() {},
  }), host);
  await settle();
  // Shown when auto preview is off; loads the same 256 KiB preview.
  host.querySelector<HTMLButtonElement>(".preview-btn-inline")?.click();
  await vi.waitFor(() => expect(api.previewObject).toHaveBeenCalled());
  await settle();
  const edit = [...host.querySelectorAll<HTMLButtonElement>(".preview-header .icon-btn")][0];
  edit.click();
  await settle();
}

/** Bytes that a save of the untouched text would upload, or null when editing was refused. */
async function textRoundTrip(bytes: number[]): Promise<number[] | null> {
  await openTextEditor(bytes);
  if (!editor.props) return null;
  await editor.props.onSave(editor.props.value);
  return [...new TextEncoder().encode(api.putObjectText.mock.calls[0][3])];
}

async function editSheet(name: string, bytes: number[], find: string, value: string): Promise<number[] | null> {
  serve(bytes);
  dispose = render(() => createComponent(SheetPreview, { obj: obj(name, "", bytes.length) }), host);
  host.querySelector<HTMLButtonElement>(".preview-btn-inline")!.click();
  const button = () => host.querySelector<HTMLButtonElement>(".sheet-modal-actions .btn-secondary");
  // Parsing takes longer on a busy machine; still disabled after this means editing was refused.
  await vi.waitFor(() => expect(button()?.disabled).toBe(false), { timeout: 3000 }).catch(() => {});
  const editBtn = button();
  if (!editBtn || editBtn.disabled) return null;
  editBtn.click();
  const cell = [...host.querySelectorAll("td")].find((c) => c.textContent === find)!;
  cell.textContent = value;
  cell.dispatchEvent(new Event("blur"));
  host.querySelector<HTMLButtonElement>(".sheet-modal-actions .btn-primary")!.click();
  await vi.waitFor(() => expect(api.putObjectBytes).toHaveBeenCalled());
  return api.putObjectBytes.mock.calls[0][3];
}

describe("text editor save", () => {
  it("control: UTF-8 text survives", async () => {
    const bytes = [...new TextEncoder().encode("caf\u00e9\n")];
    expect(await textRoundTrip(bytes)).toEqual(bytes);
  });

  it("saves against the version it opened", async () => {
    await textRoundTrip([0x61]);
    expect(api.putObjectText.mock.calls[0][5]).toBe('"v1"');
  });

  it("never rewrites a Latin-1 file", async () => {
    const latin1 = [0x63, 0x61, 0x66, 0xe9, 0x0a];
    const saved = await textRoundTrip(latin1);
    expect(saved === null || saved.join() === latin1.join(), `uploaded ${saved}`).toBe(true);
  });

  it("keeps a UTF-8 BOM", async () => {
    const bom = [0xef, 0xbb, 0xbf, 0x61, 0x0a];
    expect(await textRoundTrip(bom)).toEqual(bom);
  });
});

describe("sheet editor save", () => {
  it("never rewrites non-UTF-8 text in a CSV", async () => {
    // "h,n\ncafé,1\n" in Latin-1; only the number is edited.
    const csv = [0x68, 0x2c, 0x6e, 0x0a, 0x63, 0x61, 0x66, 0xe9, 0x2c, 0x31, 0x0a];
    const saved = await editSheet("a.csv", csv, "1", "2");
    expect(saved === null || saved.includes(0xe9), `uploaded ${saved}`).toBe(true);
  });

  it("keeps an edited xlsx number numeric", async () => {
    const wb = new ExcelJS.Workbook();
    const ws = wb.addWorksheet("S");
    ws.addRow(["item", "qty"]);
    ws.addRow(["x", 5]);
    const saved = await editSheet("a.xlsx", [...new Uint8Array((await wb.xlsx.writeBuffer()) as ArrayBuffer)], "5", "7");
    expect(saved, "editing was refused").not.toBeNull();
    const out = new ExcelJS.Workbook();
    await out.xlsx.load(new Uint8Array(saved!).buffer as ExcelJS.Buffer);
    expect(out.getWorksheet("S")!.getCell("B2").value).toBe(7);
  });
});
