import { listen } from "@tauri-apps/api/event";
import { t, tp } from "../i18n";
import type { LostTags } from "../types";
import { baseOf } from "../routes/browse/moveCopy/place";
import { toast } from "./toast";

// A move job reports many files: wait for a pause, and never warn more often than this.
const QUIET_MS = 1500;
const GAP_MS = 30_000;

// One warning per file is enough: after the first save the tags are gone anyway.
const told = new Set<string>();
let waiting: LostTags[] = [];
let timer: ReturnType<typeof setTimeout> | undefined;
let nextAt = 0;

function warn() {
  const files = waiting;
  waiting = [];
  nextAt = Date.now() + GAP_MS;
  const text = files.length === 1 ? t("tags.lostOne", { name: baseOf(files[0].key) }) : tp("tags.lost", files.length);
  toast.warn(`${text} ${t("tags.lostWhy")}`, t("tags.lostTitle"));
}

function add(file: LostTags) {
  const id = `${file.bucket}/${file.key}`;
  if (told.has(id)) return;
  told.add(id);
  waiting.push(file);
  clearTimeout(timer);
  timer = setTimeout(warn, Math.max(QUIET_MS, nextAt - Date.now()));
}

let started = false;
/** Idempotent; called once by MainApp. */
export function watchLostTags() {
  if (started) return;
  started = true;
  listen<LostTags>("tags-lost", (e) => add(e.payload)).catch(() => {});
}
