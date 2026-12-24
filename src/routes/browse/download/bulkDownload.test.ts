import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createComponent, render } from "solid-js/web";
import type { BulkDownloadOutcome, BulkDownloadPlan } from "../../../types";

// The dialog and job runner run for real; only the backend and the native folder picker are faked.
const calls: { cmd: string; args: any }[] = [];
let local = { existing: 0, blocked: 0 };
let plan: BulkDownloadPlan;
let finish: (o: BulkDownloadOutcome) => void;
let holdPlan = false;

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class { onmessage: unknown = null; },
  invoke: (cmd: string, args: any) => {
    calls.push({ cmd, args });
    if (cmd === "bulk_download_plan") return holdPlan ? new Promise(() => {}) : Promise.resolve(plan);
    if (cmd === "bulk_download_check") {
      return args.localRoot === "/bad" ? Promise.reject('{"code":"invalid_input","detail":"no such folder"}') : Promise.resolve(local);
    }
    if (cmd === "bulk_download_start") return new Promise((r) => { finish = r; });
    return Promise.resolve(null);
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => "/picked" }));

const { BulkDownloadModal } = await import("./BulkDownloadModal");
const { activeDownloadOps } = await import("../../../state/downloadOps");

const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const settle = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const accept = () => document.querySelector<HTMLButtonElement>(".btn-primary")!;
let dispose = () => {};
let onClose = vi.fn();

async function open() {
  dispose = render(() => createComponent(BulkDownloadModal, {
    accountId: "a", bucket: "b", source: { kind: "folder", prefix: "x/photos/" }, defaultDir: "/home/me", onClose,
  }), document.body);
  await settle();
  await settle();
}

beforeEach(() => {
  calls.length = 0;
  onClose = vi.fn();
  holdPlan = false;
  local = { existing: 0, blocked: 0 };
  plan = { files: 3, bytes: 30, archived: 0, skipped: 1, skipped_by: { unsafe_path: 1 }, skipped_keys: [{ key: "x/photos/../../evil", reason: "unsafe_path" }] };
});
afterEach(() => { dispose(); document.body.innerHTML = ""; });

test("shows what would be saved and starts only after the user accepts", async () => {
  await open();
  expect(document.body.textContent).toContain("photos");
  expect(document.body.textContent).toContain("x/photos/../../evil");
  expect(sent("bulk_download_start")).toHaveLength(0);
  accept().click();
  await settle();
  const [start] = sent("bulk_download_start");
  expect(start.args).toMatchObject({ localRoot: "/home/me", onExisting: "skip" });
  expect(start.args.opId).toBe(sent("bulk_download_plan")[0].args.opId);
  expect(onClose).toHaveBeenCalled();
  expect(activeDownloadOps()).toHaveLength(1);
  finish({ files: 3, done: 3, failed: 0, skipped: 0, bytes: 30, bytes_done: 30, canceled: false, stopped: null, first_error: null });
  await settle();
  expect(activeDownloadOps()).toHaveLength(0);
});

test("existing files need an explicit choice, and a new destination asks again", async () => {
  local = { existing: 2, blocked: 0 };
  await open();
  expect(accept().disabled).toBe(true);
  document.querySelector<HTMLInputElement>('input[value="overwrite"]')!.click();
  expect(accept().disabled).toBe(false);

  [...document.querySelectorAll("button")].find((b) => b.textContent === "Browse")!.click();
  await settle();
  expect(accept().disabled).toBe(true);
  await settle(350);
  expect(sent("bulk_download_check").at(-1)!.args.localRoot).toBe("/picked");
  expect(accept().disabled).toBe(true);
  document.querySelector<HTMLInputElement>('input[value="overwrite"]')!.click();
  accept().click();
  await settle();
  expect(sent("bulk_download_start")[0].args).toMatchObject({ localRoot: "/picked", onExisting: "overwrite" });
});

test("a bad destination or an empty folder cannot be accepted", async () => {
  await open();
  const input = document.querySelector<HTMLInputElement>("#bulk-dl-dest")!;
  input.value = "/bad";
  input.dispatchEvent(new InputEvent("input", { bubbles: true }));
  await settle(350);
  expect(accept().disabled).toBe(true);
  expect(document.querySelector(".status-msg.err")).not.toBeNull();
  dispose(); document.body.innerHTML = "";

  plan = { ...plan, files: 0, bytes: 0 };
  await open();
  expect(accept().disabled).toBe(true);
});

test("closing while the bucket is still being listed cancels the listing", async () => {
  holdPlan = true;
  await open();
  dispose();
  await settle();
  expect(sent("cancel_bulk_op")[0].args.opId).toBe(sent("bulk_download_plan")[0].args.opId);
  expect(sent("bulk_download_start")).toHaveLength(0);
});
