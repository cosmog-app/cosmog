import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createComponent, render } from "solid-js/web";
import { For } from "solid-js";
import type { BulkDownloadJob, BulkDownloadOutcome } from "../../types";

// State, resume logic and rows run for real; only the backend and the confirm dialog are faked.
const calls: { cmd: string; args: any }[] = [];
let jobs: BulkDownloadJob[] = [];
let ends: Record<string, { ok: (o: BulkDownloadOutcome) => void; fail: (e: string) => void }> = {};
let confirmed = true;

vi.mock("../../utils/platform", () => ({ isAndroid: false, isTauri: true, isDesktopShell: false, IS_MOBILE_OS: false }));
vi.mock("../../state/confirm", () => ({ confirmDialog: async () => confirmed }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class { onmessage: unknown = null; },
  invoke: async (cmd: string, args: any) => {
    calls.push({ cmd, args });
    if (cmd === "bulk_download_list_jobs") return jobs.map((j) => ({ ...j }));
    if (cmd === "bulk_download_resume") return new Promise((ok, fail) => { ends[args.opId] = { ok, fail }; });
    if (cmd === "bulk_download_discard") jobs = jobs.filter((j) => j.id !== args.opId);
    return null;
  },
}));

const { resumeSavedDownloads } = await import("../mainapp/downloadResume");
const { DownloadResumeBanner } = await import("../mainapp/DownloadResumeBanner");
const { DownloadJobRow } = await import("./DownloadJobRow");
const { downloadRows, refreshDownloadJobs } = await import("../../state/downloadJobs");
const { activeDownloadOps, dropDownloadOp } = await import("../../state/downloadOps");
const { downloadMatches } = await import("./downloadJobHelpers");
const { setAccounts } = await import("../../state/app");

const job = (id: string, over: Partial<BulkDownloadJob> = {}): BulkDownloadJob => ({
  id, account_id: "a", bucket: "b", name: id, root: "/home/me/dl", on_existing: "skip", state: "paused", live: false,
  files: 10, bytes: 100, done: 4, skipped: 1, failed: 0, bytes_done: 40, error: null, created_at: 1, ...over,
});
const outcome = (over: Partial<BulkDownloadOutcome>): BulkDownloadOutcome => ({
  files: 10, bytes: 100, done: 10, skipped: 0, failed: 0, bytes_done: 100, canceled: false, stopped: null, first_error: null, ...over,
});
const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd).map((c) => c.args.opId);
const settle = () => new Promise((r) => setTimeout(r, 10));
const button = (label: string) => document.querySelector<HTMLButtonElement>(`[aria-label="${label}"]`)!;
let dispose = () => {};
const show = () => {
  dispose = render(() => [
    createComponent(DownloadResumeBanner, {}),
    createComponent(For, { get each() { return downloadRows(); }, children: (row: any) => createComponent(DownloadJobRow, { row }) } as any),
  ] as any, document.body);
};

beforeEach(async () => {
  calls.length = 0;
  ends = {};
  confirmed = true;
  setAccounts([{ id: "a", name: "acc" } as any]);
});
afterEach(() => {
  dispose();
  document.body.innerHTML = "";
  for (const o of activeDownloadOps()) dropDownloadOp(o.id);
});

test("a cut-off download goes on at startup from where it was; paused and live ones are left alone", async () => {
  jobs = [job("cut", { state: "running" }), job("waiting"), job("live", { state: "running", live: true })];
  await resumeSavedDownloads();
  await resumeSavedDownloads();
  await settle();
  expect(sent("bulk_download_resume")).toEqual(["cut"]);
  expect(activeDownloadOps().map((o) => [o.id, o.progress.done, o.progress.files])).toEqual([["cut", 4, 10]]);
  show();
  expect(document.querySelector(".fu-resume-banner")!.textContent).toContain("5 files left");

  document.querySelector<HTMLButtonElement>(".fu-resume-banner .btn-secondary")!.click();
  await settle();
  expect(sent("bulk_download_pause")).toEqual(["cut"]);
  jobs[0] = job("cut");
  ends.cut.ok(outcome({ done: 5, canceled: true, paused: true }));
  await settle();
  expect(activeDownloadOps()).toHaveLength(0);
  expect(document.querySelector(".fu-resume-banner")).toBeNull();
  expect(downloadRows().map((r) => r.job.id)).toContain("cut");
});

test("a stopped download says why and can be resumed", async () => {
  jobs = [job("x", { failed: 2, error: '{"code":"folder_source_unavailable","detail":"/home/me/dl"}' })];
  await refreshDownloadJobs();
  show();
  expect(document.body.textContent).toContain("reconnect it");
  expect(downloadMatches(downloadRows()[0], "failed")).toBe(true);
  button("Resume").click();
  await settle();
  expect(sent("bulk_download_resume")).toEqual(["x"]);
  expect(downloadMatches(downloadRows()[0], "active")).toBe(true);
  ends.x.fail('{"code":"folder_source_unavailable","detail":""}');
  await settle();
  expect(downloadRows(), "a refused resume keeps the job").toHaveLength(1);
});

test("a removed account is named, and discarding asks first", async () => {
  jobs = [job("x")];
  setAccounts([]);
  await refreshDownloadJobs();
  show();
  expect(document.body.textContent).toContain("account of this download was removed");
  confirmed = false;
  button("Discard download").click();
  await settle();
  expect(sent("bulk_download_discard")).toEqual([]);
  confirmed = true;
  button("Discard download").click();
  await settle();
  expect(sent("bulk_download_discard")).toEqual(["x"]);
  expect(downloadRows()).toHaveLength(0);
});
