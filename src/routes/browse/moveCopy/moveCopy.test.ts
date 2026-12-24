import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createComponent, render } from "solid-js/web";
import type { BulkDownloadOutcome, ObjectSelection, MoveCopyOp, MoveCopyPlan } from "../../../types";

// The dialog and job runner run for real; only the backend is faked.
const calls: { cmd: string; args: any }[] = [];
let plan: MoveCopyPlan;
let planned: () => Promise<MoveCopyPlan>;
let finish: (o: BulkDownloadOutcome) => void;

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class { onmessage: unknown = null; },
  invoke: (cmd: string, args: any) => {
    calls.push({ cmd, args });
    if (cmd === "move_copy_plan") return planned();
    if (cmd === "move_copy_start") return new Promise((r) => { finish = r; });
    if (cmd === "list_buckets") return Promise.resolve([{ name: "b" }, { name: "other" }]);
    if (cmd === "browse_prefix") return Promise.resolve({ objects: [], subprefixes: [`${args.prefix}sub/`], mode: "live", continuation: null, truncated: false });
    return Promise.resolve(null);
  },
}));

const { MoveCopyModal } = await import("./MoveCopyModal");
const { placeProblem } = await import("./place");
const { activeDownloadOps, activeMoveCopyOps } = await import("../../../state/downloadOps");
const { uploadsLanded } = await import("../../../state/landed");
const { toast } = await import("../../../state/toast");

const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd);
const settle = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const primary = () => document.querySelector<HTMLButtonElement>(".btn-primary")!;
const text = () => document.body.textContent ?? "";
const src = { account_id: "a", bucket: "b" };
let dispose = () => {};
let onClose = vi.fn();
let onEnded = vi.fn();

async function open(op: MoveCopyOp, source: ObjectSelection) {
  dispose = render(() => createComponent(MoveCopyModal, { job: { op, src, source }, prefix: "x/", onClose, onEnded }), document.body);
  await settle();
}

async function typeFolder(path: string) {
  const el = document.querySelector<HTMLInputElement>("#mc-folder")!;
  el.value = path;
  el.dispatchEvent(new InputEvent("input", { bubbles: true }));
  await settle();
}

async function toSummary() {
  await typeFolder("to");
  primary().click();
  await settle();
}

const outcome = (o: Partial<BulkDownloadOutcome> = {}): BulkDownloadOutcome =>
  ({ files: 2, bytes: 9, done: 2, skipped: 0, failed: 0, bytes_done: 9, canceled: false, stopped: null, first_error: null, ...o }) as BulkDownloadOutcome;

beforeEach(() => {
  calls.length = 0;
  onClose = vi.fn();
  onEnded = vi.fn();
  plan = {
    files: 2, folders: 0, bytes: 9, archived: 0, clashes: 0, clash_keys: [], skipped: 0, skipped_keys: [],
    via_computer: false, encryption: "none", src_key_missing: false, dst_key_missing: false,
  };
  planned = () => Promise.resolve(plan);
});
afterEach(() => { dispose(); document.body.innerHTML = ""; });

test("the starting folder and a folder's own inside cannot be picked", async () => {
  await open("move", { keys: ["x/f"], prefixes: ["x/photos/"] });
  expect(primary().disabled).toBe(true);
  await typeFolder("x/photos/2024");
  expect(primary().disabled).toBe(true);
  await typeFolder("x/photos-old");
  expect(primary().disabled).toBe(false);
  expect(placeProblem({ keys: ["f"], prefixes: [] }, "")).toBe("sameFolder");
  expect(placeProblem({ keys: [], prefixes: ["p/"] }, "")).toBe("sameFolder");
  expect(placeProblem({ keys: [], prefixes: ["p/"] }, "p/")).toBe("intoItself");
});

test("folders can be browsed and are sent as the destination", async () => {
  await open("copy", { keys: ["x/f"], prefixes: ["x/photos/"] });
  const sub = [...document.querySelectorAll<HTMLButtonElement>(".mc-folder")].find((b) => b.title === "x/sub/")!;
  sub.click();
  await settle();
  expect(sent("browse_prefix").at(-1)!.args.prefix).toBe("x/sub/");
  primary().click();
  await settle();
  expect(sent("move_copy_plan")[0].args).toMatchObject({
    op: "copy", src, source: { keys: ["x/f"], prefixes: ["x/photos/"] }, dst: src, dstPrefix: "x/sub/",
  });
});

test("nothing runs before the user accepts, and both folders refresh at the end", async () => {
  await open("move", { keys: ["x/f"], prefixes: [] });
  await toSummary();
  expect(text()).toContain("deleted only after its copy is confirmed");
  expect(sent("move_copy_start")).toHaveLength(0);
  const landed: string[] = [];
  const { createRoot, createEffect } = await import("solid-js");
  const stop = createRoot((d) => { createEffect(() => { const l = uploadsLanded(); if (l) landed.push(l.prefix); }); return d; });
  landed.length = 0;
  primary().click();
  await settle();
  const [start] = sent("move_copy_start");
  expect(start.args).toMatchObject({ opId: sent("move_copy_plan")[0].args.opId, onExisting: "skip" });
  expect(onClose).toHaveBeenCalledOnce();
  expect(onEnded).not.toHaveBeenCalled();
  expect([activeMoveCopyOps().length, activeDownloadOps().length]).toEqual([1, 0]);
  finish(outcome());
  await settle();
  expect(activeMoveCopyOps()).toHaveLength(0);
  expect(onEnded).toHaveBeenCalledOnce();
  expect(landed).toEqual(["to/", "x/"]);
  stop();
});

test("clashes need a choice, and going back forgets it", async () => {
  plan = { ...plan, clashes: 1, clash_keys: ["to/f"] };
  await open("move", { keys: ["x/f"], prefixes: [] });
  await toSummary();
  expect(text()).toContain("to/f");
  expect(primary().disabled).toBe(true);
  document.querySelector<HTMLInputElement>('input[value="overwrite"]')!.click();
  expect(primary().disabled).toBe(false);
  document.querySelector<HTMLButtonElement>(".btn-row .btn-secondary")!.click();
  await settle();
  primary().click();
  await settle();
  expect(primary().disabled).toBe(true);
  document.querySelector<HTMLInputElement>('input[value="overwrite"]')!.click();
  primary().click();
  await settle();
  expect(sent("move_copy_start")[0].args.onExisting).toBe("overwrite");
  finish(outcome());
});

test("the summary says when encryption is lost, a key is missing or items stay", async () => {
  plan = {
    ...plan, via_computer: true, encryption: "decrypt", src_key_missing: true, skipped: 1,
    skipped_keys: [{ key: "x/draft.md", reason: "unsaved_draft" }],
  };
  await open("move", { keys: ["x/f", "x/draft.md"], prefixes: [] });
  await toSummary();
  expect(document.querySelector('[role="alert"]')!.textContent).toContain("NOT be encrypted");
  expect(text()).toContain("encryption key of the source bucket is not on this device");
  expect(text()).toContain("x/draft.md");
  expect(text()).toContain("Files pass through this device");
});

test("an empty plan cannot be accepted and a failed check returns to the picker", async () => {
  plan = { ...plan, files: 0, bytes: 0 };
  await open("copy", { keys: ["x/f"], prefixes: [] });
  await toSummary();
  expect(primary().disabled).toBe(true);
  dispose(); document.body.innerHTML = "";

  planned = () => Promise.reject('{"code":"access_denied","detail":"no"}');
  await open("copy", { keys: ["x/f"], prefixes: [] });
  await toSummary();
  expect(document.querySelector(".status-msg.err")).toBeTruthy();
  expect(document.querySelector("#mc-folder")).toBeTruthy();
});

test("closing while checking cancels the check and a late answer starts nothing", async () => {
  let answer = (_: MoveCopyPlan) => {};
  planned = () => new Promise((r) => { answer = r; });
  await open("move", { keys: ["x/f"], prefixes: [] });
  await toSummary();
  dispose();
  expect(sent("cancel_bulk_op")[0].args.opId).toBe(sent("move_copy_plan")[0].args.opId);
  answer(plan);
  await settle();
  expect(sent("move_copy_start")).toHaveLength(0);
});

test("a partial move says how many files stayed", async () => {
  const warn = vi.spyOn(toast, "warn");
  await open("move", { keys: ["x/f", "x/g"], prefixes: [] });
  await toSummary();
  primary().click();
  await settle();
  finish(outcome({ done: 1, failed: 1, first_error: { key: "x/g", error: '{"code":"conflict","detail":"changed"}' } }));
  await settle();
  const last = JSON.stringify(warn.mock.calls[0]);
  expect(last).toContain("1 of 2 files moved");
  expect(last).toContain("still at the source");
  expect(last).toContain("x/g");
});
