import { createEffect, createResource, createSignal, For, on, onCleanup, Show } from "solid-js";
import { browsePrefix } from "../../../api/browse";
import { listBuckets } from "../../../api/buckets";
import { accounts } from "../../../state/app";
import { errMsg } from "../../../utils/errors";
import { IconChevronR, IconFolder, IconUp } from "../../../utils/icons";
import { Select } from "../../../utils/Select";
import Spinner from "../../../utils/Spinner";
import { t } from "../../../i18n";
import type { BucketRef } from "../../../types";
import { baseOf, parentOf } from "./place";

const TYPING_MS = 400;

// Account, bucket and folder. The folder can be browsed or typed; a new one needs no creating.
export function DestinationPicker(props: {
  at: BucketRef;
  prefix: string;
  onPlace: (at: BucketRef, prefix: string) => void;
}) {
  const [buckets] = createResource(() => props.at.account_id, listBuckets);

  // Typing changes the prefix on every key; list only when it settles.
  const target = () => ({ a: props.at.account_id, b: props.at.bucket, p: props.prefix });
  const [shown, setShown] = createSignal(target());
  let timer: ReturnType<typeof setTimeout> | undefined;
  let typed = false;
  createEffect(on(target, (now) => {
    clearTimeout(timer);
    if (typed) timer = setTimeout(() => setShown(now), TYPING_MS);
    else setShown(now);
    typed = false;
  }, { defer: true }));
  onCleanup(() => clearTimeout(timer));

  const [folders] = createResource(
    () => (shown().b ? shown() : null),
    ({ a, b, p }) => browsePrefix(a, b, p),
  );
  const listed = () => (folders.state === "ready" ? folders() : undefined);
  const go = (prefix: string) => props.onPlace(props.at, prefix);

  return (
    <div class="mc-picker">
      <div class="mc-row">
        <div class="mc-col">
          <span class="modal-label">{t("moveCopy.account")}</span>
          <Select value={props.at.account_id} options={accounts().map((a) => ({ value: a.id, label: a.name }))}
                  onChange={(id) => { if (id !== props.at.account_id) props.onPlace({ account_id: id, bucket: "" }, ""); }} />
        </div>
        <div class="mc-col">
          <span class="modal-label">{t("moveCopy.bucket")}</span>
          <Select value={props.at.bucket} disabled={buckets.state !== "ready"}
                  options={(buckets.state === "ready" ? buckets() ?? [] : []).map((b) => ({ value: b.name, label: b.name }))}
                  onChange={(bucket) => { if (bucket !== props.at.bucket) props.onPlace({ ...props.at, bucket }, ""); }} />
        </div>
      </div>
      <Show when={buckets.error}><div class="status-msg err">{errMsg(buckets.error)}</div></Show>

      <Show when={props.at.bucket}>
        <label class="modal-label" for="mc-folder">{t("moveCopy.folder")}</label>
        <input id="mc-folder" class="field" value={props.prefix} placeholder={t("moveCopy.topLevel")}
               onInput={(e) => { typed = true; go(e.currentTarget.value); }} />
        <div class="mc-folders">
          <Show when={props.prefix}>
            <button type="button" class="mc-folder" onClick={() => go(parentOf(props.prefix))}>
              <IconUp size={13} /> {t("moveCopy.up")}
            </button>
          </Show>
          <Show when={folders.loading}><div class="loading-row"><Spinner /></div></Show>
          <Show when={folders.error}><div class="status-msg err">{errMsg(folders.error)}</div></Show>
          <For each={listed()?.subprefixes}>
            {(sub) => (
              <button type="button" class="mc-folder" title={sub} onClick={() => go(sub)}>
                <IconFolder size={13} /> <span class="truncate">{baseOf(sub)}</span> <IconChevronR size={12} />
              </button>
            )}
          </For>
          <Show when={listed() && !listed()!.subprefixes.length}><div class="fu-note">{t("moveCopy.noFolders")}</div></Show>
          <Show when={listed()?.mode === "live" && listed()?.truncated}><div class="fu-note">{t("moveCopy.moreFolders")}</div></Show>
        </div>
      </Show>
    </div>
  );
}
