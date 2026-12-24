import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createComponent, render } from "solid-js/web";
import type { UnfinishedUpload, UploadsCleanupResult } from "../../../types";

// The tab, its cleanup state and the confirm dialog run for real; only the backend is faked.
const calls: { cmd: string; args: any }[] = [];
let answer: Record<string, (args: any) => unknown>;

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class { onmessage: unknown = null; },
  invoke: async (cmd: string, args: any) => {
    calls.push({ cmd, args });
    return answer[cmd]?.(args) ?? null;
  },
}));

const { UnfinishedUploadsTab } = await import("./UnfinishedUploadsTab");
const { ConfirmHost } = await import("../../../state/confirm");

const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const settle = async () => { for (let i = 0; i < 4; i++) await new Promise((r) => setTimeout(r, 0)); };
const text = () => document.body.textContent ?? "";
const button = (label: string) =>
  [...document.querySelectorAll("button")].find((b) => b.textContent?.trim() === label || b.title === label)! as HTMLButtonElement;
const confirmBtn = () => document.querySelector<HTMLButtonElement>(".modal-confirm .btn-danger");
const reject = (code: string) => () => Promise.reject(JSON.stringify({ code, detail: "x" }));
const up = (n: number, in_use: UnfinishedUpload["in_use"] = null): UnfinishedUpload =>
  ({ key: `key-${n}.bin`, upload_id: `u${n}`, initiated_at: 1_700_000_000, in_use });

let dispose: () => void = () => {};
async function open(providerId = "aws") {
  const offTab = render(() => createComponent(UnfinishedUploadsTab, { accountId: "a", bucket: "b", providerId }), document.body);
  const offHost = render(() => createComponent(ConfirmHost, {}), document.body);
  dispose = () => { offTab(); offHost(); };
  await settle();
}

beforeEach(() => {
  calls.length = 0;
  answer = {
    list_multipart_uploads: () => ({ uploads: [up(1), up(2, "paused")], continuation: null }),
    multipart_upload_sizes: (a) => a.uploads.map((_: unknown, i: number) => (i === 0 ? 5 * 1024 * 1024 : null)),
    count_stale_multiparts: () => ({ cutoff: 1_600_000_000, count: 3, in_use: 1 }),
  };
});
afterEach(() => { dispose(); document.body.innerHTML = ""; });

test("lists key, size and use; one that Cosmog needs cannot be removed", async () => {
  await open();
  expect(text()).toContain("key-1.bin");
  expect(text()).toContain("5.0 MB");
  expect(text()).toContain("Size unknown");
  expect(text()).toContain("In use, paused");
  const trash = [...document.querySelectorAll<HTMLButtonElement>(".vh-row .danger")];
  expect(trash.map((b) => b.disabled)).toEqual([false, true]);
});

test("removes one only after a confirmation that warns about other programs", async () => {
  await open();
  button("Remove").click();
  await settle();
  expect(document.querySelector(".modal-confirm")!.textContent).toContain("Another program or device may still be uploading");
  document.querySelector<HTMLButtonElement>(".modal-confirm .btn-secondary")!.click();
  await settle();
  expect(sent("abort_multipart_upload")).toHaveLength(0);

  button("Remove").click();
  await settle();
  confirmBtn()!.click();
  await settle();
  expect(sent("abort_multipart_upload")[0].args).toEqual({ accountId: "a", bucket: "b", upload: { key: "key-1.bin", upload_id: "u1" } });
  expect(text()).not.toContain("key-1.bin");
  expect(text()).toContain("key-2.bin");
});

test("an upload that became needed stays and says so", async () => {
  answer.abort_multipart_upload = reject("conflict");
  await open();
  button("Remove").click();
  await settle();
  confirmBtn()!.click();
  await settle();
  expect(text()).toContain("Cosmog is using this upload now");
  expect(text()).toContain("key-1.bin");
});

test("bulk removal counts first, defaults to a week, and removes with the counted cutoff", async () => {
  let finish!: (r: UploadsCleanupResult) => void;
  answer.cleanup_stale_multiparts = () => new Promise((r) => { finish = r; });
  await open();
  button("Remove old uploads").click();
  await settle();
  expect(sent("count_stale_multiparts")[0].args.olderThanSecs).toBe(7 * 86400);
  expect(sent("cleanup_stale_multiparts")).toHaveLength(0);
  const dialog = document.querySelector(".modal-confirm")!.textContent!;
  expect(dialog).toContain("Remove 3 unfinished uploads?");
  expect(dialog).toContain("1 upload that Cosmog still needs is kept");
  expect(dialog).toContain("Another program or device may still be uploading");
  confirmBtn()!.click();
  await settle();
  const run = sent("cleanup_stale_multiparts")[0].args;
  expect(run.cutoff).toBe(1_600_000_000);
  run.onProgress.onmessage([1, 3]);
  expect(text()).toContain("Removing 1 of 3");

  // Closing and reopening finds the same run, and cancel reaches it.
  dispose();
  await open();
  expect(text()).toContain("Removing 1 of 3");
  button("Cancel").click();
  expect(sent("cancel_bulk_op")[0].args.opId).toBe(run.opId);
  const lists = sent("list_multipart_uploads").length;
  finish({ removed: 1, in_use: 0, failed: 0, error: null, canceled: true });
  await settle();
  expect(text()).not.toContain("Removing");
  expect(sent("list_multipart_uploads").length).toBe(lists + 1);
});

test("failures of a bulk removal are shown with the reason", async () => {
  answer.cleanup_stale_multiparts = () => ({ removed: 2, in_use: 0, failed: 1, error: '{"code":"access_denied","detail":"x"}', canceled: false });
  await open();
  button("Remove old uploads").click();
  await settle();
  confirmBtn()!.click();
  await settle();
  const err = document.querySelector(".status-msg.err")!.textContent!;
  expect(err).toContain("2 unfinished uploads removed.");
  expect(err).toContain("1 could not be removed.");
  expect(err).toContain("access_denied");
});

test("nothing old enough: no dialog", async () => {
  answer.count_stale_multiparts = () => ({ cutoff: 1_600_000_000, count: 0, in_use: 0 });
  await open();
  button("Remove old uploads").click();
  await settle();
  expect(document.querySelector(".modal-confirm")).toBeNull();
  expect(text()).toContain("No removable upload was started before");
});

test("shows 50 at a time, asks for sizes only of those, then follows the next page", async () => {
  const all = Array.from({ length: 70 }, (_, i) => up(i));
  answer.list_multipart_uploads = (a) =>
    a.continuation === "p2" ? { uploads: [up(70)], continuation: null } : { uploads: all, continuation: "p2" };
  await open();
  expect(document.querySelectorAll(".vh-row")).toHaveLength(50);
  expect(sent("multipart_upload_sizes").map((c) => c.args.uploads.length)).toEqual([50]);
  button("Show more").click();
  await settle();
  expect(document.querySelectorAll(".vh-row")).toHaveLength(70);
  button("Show more").click();
  await settle();
  expect(document.querySelectorAll(".vh-row")).toHaveLength(71);
  expect(sent("multipart_upload_sizes").map((c) => c.args.uploads.length)).toEqual([50, 20, 1]);
  expect(button("Show more")).toBeUndefined();
});

test("empty, unsupported and denied each say what is going on", async () => {
  answer.list_multipart_uploads = () => ({ uploads: [], continuation: null });
  await open("minio");
  expect(text()).toContain("No unfinished uploads");
  expect(text()).toContain("MinIO stops listing");
  expect(button("Remove old uploads").disabled).toBe(true);
  dispose();

  answer.list_multipart_uploads = reject("unsupported");
  await open();
  expect(text()).toContain("cannot list unfinished uploads");
  expect(button("Remove old uploads")).toBeUndefined();
  dispose();

  answer.list_multipart_uploads = reject("access_denied");
  await open();
  expect(text()).toContain("s3:ListBucketMultipartUploads");
  expect(text()).not.toContain("No unfinished uploads");
});
