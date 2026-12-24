import { createMemo, createRoot, createSignal } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { bulkDownloadListJobs } from "../api/bulkDownload";
import { isTauri } from "../utils/platform";
import { downloadOps, isDownloadOpActive } from "./downloadOps";
import type { BulkDownloadJob } from "../types";

// Saved folder and multi-file downloads. Progress of a running one comes from downloadOps.
const LIVE_POLL_MS = 3000;

const [jobs, setJobs] = createStore<BulkDownloadJob[]>([]);
export { jobs as downloadJobs };

// Jobs cut off by the last quit or crash and resumed in this session; drives the banner.
const [resumed, setResumed] = createSignal<string[]>([]);
export { resumed as resumedDownloads, setResumed as setResumedDownloads };

const opOf = (id: string) => downloadOps.find((o) => o.id === id && isDownloadOpActive(o));

/** Saved jobs with the progress of their running op, if any. */
export const downloadRows = createRoot(() => createMemo(() =>
  jobs.map((job) => ({ job, op: opOf(job.id) }))));
export type DownloadRow = ReturnType<typeof downloadRows>[number];

export const isRowRunning = (r: DownloadRow) => !!r.op || r.job.live;
export const jobFilesLeft = (j: BulkDownloadJob) => Math.max(0, j.files - j.done - j.skipped);

let timer: ReturnType<typeof setTimeout> | undefined;
let reqSeq = 0;
let appliedSeq = 0;
export async function refreshDownloadJobs(): Promise<BulkDownloadJob[]> {
  if (!isTauri) return [];
  const seq = ++reqSeq;
  try {
    const list = (await bulkDownloadListJobs()) ?? [];
    if (seq <= appliedSeq) return list;
    appliedSeq = seq;
    setJobs(reconcile(list, { key: "id" }));
    clearTimeout(timer);
    // Running without an op here: the page was reloaded, so nothing else tells when it ends.
    if (list.some((j) => j.live && !opOf(j.id))) timer = setTimeout(refreshDownloadJobs, LIVE_POLL_MS);
    return list;
  } catch {
    return [];
  }
}
