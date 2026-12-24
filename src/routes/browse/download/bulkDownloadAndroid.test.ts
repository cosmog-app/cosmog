import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createComponent, render } from "solid-js/web";

// Android: the destination comes from the system folder picker, and its access must be given back.
const TREE = (n: string) => `content://com.android.externalstorage.documents/tree/primary%3A${n}`;
const calls: { cmd: string; args: any }[] = [];
let picks: string[] = [];

vi.mock("../../../utils/platform", () => ({ isAndroid: true, isTauri: true, isDesktopShell: false }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class { onmessage: unknown = null; },
  invoke: async (cmd: string, args: any) => {
    calls.push({ cmd, args });
    if (cmd === "bulk_download_plan") return { files: 1, bytes: 1, archived: 0, skipped: 0, skipped_by: {}, skipped_keys: [] };
    if (cmd === "bulk_download_check") return { existing: 0, blocked: 0 };
    if (cmd === "bulk_download_start") return new Promise(() => {});
    if (cmd === "bulk_download_pick_tree") {
      const n = picks.shift();
      if (!n) throw '{"code":"canceled","detail":"tree pick canceled"}';
      return { uri: TREE(n), display_name: n };
    }
    return null;
  },
}));

const { BulkDownloadModal } = await import("./BulkDownloadModal");
const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const settle = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const accept = () => document.querySelector<HTMLButtonElement>(".btn-primary")!;
const field = () => document.querySelector<HTMLInputElement>("#bulk-dl-dest")!;
let dispose = () => {};

async function pick(...names: string[]) {
  picks = [...names];
  for (let i = 0; i < Math.max(names.length, 1); i++) { field().click(); await settle(350); }
}

beforeEach(async () => {
  calls.length = 0;
  dispose = render(() => createComponent(BulkDownloadModal, {
    accountId: "a", bucket: "b", source: { kind: "folder", prefix: "photos/" }, defaultDir: "/ignored", onClose: () => {},
  }), document.body);
  await settle();
});
afterEach(() => { dispose(); document.body.innerHTML = ""; });

test("needs a picked folder, shows its name and downloads into its tree", async () => {
  expect(accept().disabled).toBe(true);
  expect(sent("bulk_download_check")).toHaveLength(0);
  await pick("Pics");
  expect(field().value).toBe("Pics");
  accept().click();
  dispose();
  expect(sent("bulk_download_start")[0].args.localRoot).toBe(TREE("Pics"));
  expect(sent("fu_release_pick"), "the running download still needs it").toHaveLength(0);
});

test("gives back a folder that was replaced or never used", async () => {
  await pick("One", "Two");
  expect(sent("fu_release_pick").map((c) => c.args.uri)).toEqual([TREE("One")]);
  dispose();
  expect(sent("fu_release_pick").map((c) => c.args.uri)).toEqual([TREE("One"), TREE("Two")]);
});

test("dismissing the picker changes nothing", async () => {
  await pick();
  expect(accept().disabled).toBe(true);
  expect(document.querySelector(".status-msg.err")).toBeNull();
});
