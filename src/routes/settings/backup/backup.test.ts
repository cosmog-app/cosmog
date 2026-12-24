import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createComponent, render } from "solid-js/web";
import type { ImportPreview } from "../../../types";

// The dialogs run for real; only the backend and the native file dialogs are faked.
const calls: { cmd: string; args: any }[] = [];
const reply: Record<string, (args: any) => unknown> = {};
let picked: string | null = "/tmp/in.json";

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {},
  invoke: async (cmd: string, args: any) => {
    calls.push({ cmd, args });
    return reply[cmd]?.(args) ?? null;
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => picked, save: async () => picked }));

const { BackupSection } = await import("./BackupSection");
const { setAccounts } = await import("../../../state/app");
const { themePref } = await import("../../../state/theme");
const { appSettings } = await import("../../../state/settings");

const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const settle = async () => { for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0)); };
const text = () => document.querySelector(".backup-modal")?.textContent ?? "";
const button = (label: string, root: ParentNode = document) =>
  [...root.querySelectorAll("button")].find((b) => b.textContent!.trim() === label)!;
const modalButton = (label: string) => button(label, document.querySelector(".backup-modal")!);

const acct = { protocol: "s3", region: "r", addressing_style: "path", created_at: 0, updated_at: 0 };
const ready = (over: Partial<Extract<ImportPreview, { status: "ready" }>> = {}): ImportPreview => ({
  status: "ready",
  fingerprint: "fp1",
  summary: {
    accounts: [
      { id: "n", name: "fresh", endpoint: "https://new.example.com", access_key_id: "AKN", action: "add", reason: null, changes: [] },
      { id: "c", name: "other", endpoint: "https://evil.example.com", access_key_id: "AKC", action: "skip", reason: "connection_differs", changes: [] },
    ],
    settings: [
      { key: "theme", from: "system", to: "dark", action: "change", reason: null },
      { key: "default_download_dir", from: null, to: "/gone", action: "skip", reason: "missing_folder" },
    ],
  },
  ...over,
});

let dispose = () => {};
beforeEach(() => {
  calls.length = 0;
  for (const k of Object.keys(reply)) delete reply[k];
  picked = "/tmp/in.json";
  dispose = render(() => createComponent(BackupSection, {}), document.body);
});
afterEach(() => { dispose(); document.body.innerHTML = ""; setAccounts([]); });

async function openImport() {
  button("Import").click();
  await settle();
}

test("export warns about both kinds of keys and names the encrypted buckets first", async () => {
  setAccounts([{ ...acct, id: "a", name: "work", endpoint: null, access_key_id: "AK" }]);
  reply.list_encrypted_buckets = () => ["vault"];
  button("Export").click();
  await settle();
  expect(text()).toContain("Secret keys are not included");
  expect(text()).toContain("Bucket encryption keys are not included");
  expect(text()).toContain("work / vault");
  expect(sent("export_config")).toHaveLength(0);

  picked = null;
  modalButton("Choose file and export").click();
  await settle();
  expect(sent("export_config")).toHaveLength(0);

  picked = "file:///tmp/my%20file.json";
  modalButton("Choose file and export").click();
  await settle();
  expect(sent("export_config")[0].args).toEqual({ destPath: "/tmp/my file.json" });
  expect(text()).toContain("Saved to /tmp/my file.json");
});

test("a failed export is not reported as saved", async () => {
  reply.export_config = () => { throw '{"code":"io","detail":"disk full"}'; };
  button("Export").click();
  await settle();
  modalButton("Choose file and export").click();
  await settle();
  expect(text()).toContain("disk full");
  expect(text()).not.toContain("Saved to");
});

test("import applies only after the user accepts the summary, then asks for missing secrets", async () => {
  let secret = false;
  reply.preview_import = () => ready();
  reply.get_settings = () => ({ theme: "dark" });
  reply.list_accounts = () => [
    { ...acct, id: "n", name: "fresh", endpoint: "https://new.example.com", access_key_id: "AKN", needs_reauth: !secret },
    { ...acct, id: "zz", name: "unrelated", endpoint: null, access_key_id: "AKZ", needs_reauth: true },
  ];
  reply.update_account = () => { secret = true; };
  await openImport();
  expect(text()).toContain("https://new.example.com");
  expect(text()).toContain("different endpoint or access key");
  expect(text()).toContain("Theme: System → Dark");
  expect(text()).toContain("/gone");
  expect(text()).toContain("1 new account needs its secret key");
  expect(sent("import_config")).toHaveLength(0);

  modalButton("Import").click();
  await settle();
  expect(sent("import_config")[0].args).toEqual({ srcPath: "/tmp/in.json", fingerprint: "fp1" });
  expect(themePref()).toBe("dark");
  expect(appSettings()?.theme).toBe("dark");
  expect(text()).toContain("fresh");
  expect(text()).not.toContain("unrelated");

  modalButton("Enter secret key").click();
  const input = document.querySelector<HTMLInputElement>(".reauth-panel input")!;
  input.value = "s3cret";
  input.dispatchEvent(new InputEvent("input", { bubbles: true }));
  modalButton("Reconnect").click();
  await settle();
  expect(sent("update_account")[0].args).toEqual({ id: "n", input: { secret_access_key: "s3cret" } });
  expect(text()).toContain("are on this device");
});

test("canceling the summary changes nothing", async () => {
  reply.preview_import = () => ready();
  await openImport();
  modalButton("Cancel").click();
  await settle();
  expect(document.querySelector(".backup-modal")).toBeNull();
  expect(sent("import_config")).toHaveLength(0);
});

test("a refused file or one with nothing new cannot be accepted", async () => {
  reply.preview_import = () => ({ status: "rejected", reason: "newer_version" });
  await openImport();
  expect(text()).toContain("newer version of Cosmog");
  expect(modalButton("Import").disabled).toBe(true);
  modalButton("Cancel").click();

  reply.preview_import = () => ready({ summary: { accounts: [], settings: [] } });
  await openImport();
  expect(text()).toContain("nothing to import");
  expect(modalButton("Import").disabled).toBe(true);
});

test("when something changed since the summary, a new one is shown for a new ok", async () => {
  let n = 0;
  reply.preview_import = () => ready({ fingerprint: `fp${++n}` });
  reply.import_config = (a) => { if (a.fingerprint === "fp1") throw '{"code":"conflict","detail":"x"}'; };
  await openImport();
  modalButton("Import").click();
  await settle();
  expect(text()).toContain("changed since this summary");
  expect(sent("import_config")).toHaveLength(1);
  modalButton("Import").click();
  await settle();
  expect(sent("import_config")[1].args.fingerprint).toBe("fp2");
  expect(text()).toContain("Import finished");
});
