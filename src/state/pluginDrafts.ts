// Which files hold an unsaved plugin draft, per bucket, so the browser can mark them.
// The editor updates it as it writes and clears drafts; a bucket is re-read when browsed.

import { createSignal } from "solid-js";
import { pluginDraftList } from "../api/plugins";
import type { PluginDocRef } from "../types";
import { isDesktopShell } from "../utils/platform";

const [drafts, setDrafts] = createSignal<ReadonlyMap<string, ReadonlySet<string>>>(new Map());

const bucketKey = (accountId: string, bucket: string) => `${accountId}\0${bucket}`;

function update(accountId: string, bucket: string, fn: (keys: Set<string>) => void) {
  setDrafts((m) => {
    const next = new Map(m);
    const keys = new Set(next.get(bucketKey(accountId, bucket)) ?? []);
    fn(keys);
    next.set(bucketKey(accountId, bucket), keys);
    return next;
  });
}

export async function refreshDrafts(accountId: string, bucket: string) {
  if (!isDesktopShell) return;
  const list = await pluginDraftList(accountId, bucket).catch(() => null);
  if (list) update(accountId, bucket, (keys) => { keys.clear(); for (const d of list) keys.add(d.key); });
}

export const hasDraft = (accountId: string, bucket: string, key: string) =>
  drafts().get(bucketKey(accountId, bucket))?.has(key) ?? false;

export function noteDraft(ref: PluginDocRef, present: boolean) {
  update(ref.accountId, ref.bucket, (keys) => { if (present) keys.add(ref.key); else keys.delete(ref.key); });
}
