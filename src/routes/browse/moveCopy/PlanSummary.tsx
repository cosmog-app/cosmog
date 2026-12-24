import { For, Show } from "solid-js";
import { formatBytes } from "../../../utils/fmt";
import { language, t, tp, type TKey } from "../../../i18n";
import type { MoveCopyOp, MoveCopyPlan } from "../../../types";

export type Policy = "skip" | "overwrite";
const POLICIES: Policy[] = ["skip", "overwrite"];

const REASONS: Record<MoveCopyPlan["skipped_keys"][number]["reason"], TKey> = {
  missing: "bulkDownload.reason.missing",
  name_clash: "bulkDownload.reason.name_clash",
  key_too_long: "bulkDownload.reason.name_too_long",
  unsaved_draft: "moveCopy.reason.unsavedDraft",
};

// What the user agrees to: how much, what is left out, what happens to encryption and clashes.
export function PlanSummary(props: { op: MoveCopyOp; plan: MoveCopyPlan; policy: Policy | null; onPolicy: (p: Policy) => void }) {
  const p = () => props.plan;
  const num = (n: number) => n.toLocaleString(language());
  const warn = () => p().encryption === "decrypt";

  return (
    <div class="bulk-dl-body">
      <Show when={p().files + p().folders > 0} fallback={<div class="fu-note">{t("moveCopy.nothing")}</div>}>
        <div class="stats-summary">
          <div class="stats-figure">
            <span class="stats-figure-val">{num(p().files)}</span>
            <span class="stats-figure-lbl">{t("folderUpload.summary.files")}</span>
          </div>
          <div class="stats-figure">
            <span class="stats-figure-val">{formatBytes(p().bytes)}</span>
            <span class="stats-figure-lbl">{t("folderUpload.summary.totalSize")}</span>
          </div>
        </div>
        <Show when={p().files === 0}><div class="fu-note">{t("moveCopy.onlyFolders")}</div></Show>
        <div class="fu-note">{t(p().via_computer ? "moveCopy.route.local" : "moveCopy.route.server")}</div>
        <Show when={props.op === "move"}><div class="fu-note">{t("moveCopy.deleteNote")}</div></Show>
      </Show>

      <Show when={p().encryption !== "none"}>
        <div class="fu-note" classList={{ "fu-warn-text": warn() }} role={warn() ? "alert" : undefined}>
          {t(`moveCopy.enc.${p().encryption}` as TKey)}
        </div>
      </Show>
      <Show when={p().src_key_missing}><div class="fu-note fu-warn-text">{t("moveCopy.enc.srcKeyMissing")}</div></Show>
      <Show when={p().dst_key_missing}><div class="fu-note fu-warn-text">{t("moveCopy.enc.dstKeyMissing")}</div></Show>
      <Show when={p().archived > 0}><div class="fu-note fu-warn-text">{tp("moveCopy.archived", p().archived)}</div></Show>

      <Show when={p().skipped > 0}>
        <details class="fu-card">
          <summary class="fu-card-title">{tp("moveCopy.skipped", p().skipped)}</summary>
          <div class="bulk-dl-skipped">
            <For each={p().skipped_keys}>
              {(s) => (
                <div class="fu-reason-row" title={s.key}>
                  <span class="truncate">{s.key}</span>
                  <span>{t(REASONS[s.reason])}</span>
                </div>
              )}
            </For>
            <Show when={p().skipped > p().skipped_keys.length}>
              <div class="fu-note">{t("browse.delete.andMore", { count: p().skipped - p().skipped_keys.length })}</div>
            </Show>
          </div>
        </details>
      </Show>

      <Show when={p().clashes > 0}>
        <details class="fu-card">
          <summary class="fu-card-title fu-warn-text" id="mc-policy">{tp("bulkDownload.existing", p().clashes)}</summary>
          <div class="bulk-dl-skipped">
            <For each={p().clash_keys}>{(k) => <div class="fu-reason-row" title={k}><span class="truncate">{k}</span></div>}</For>
            <Show when={p().clashes > p().clash_keys.length}>
              <div class="fu-note">{t("browse.delete.andMore", { count: p().clashes - p().clash_keys.length })}</div>
            </Show>
          </div>
        </details>
        <div class="fu-choices" role="radiogroup" aria-labelledby="mc-policy">
          <For each={POLICIES}>
            {(k) => (
              <label class="fu-choice" classList={{ active: props.policy === k }}>
                <input type="radio" name="mc-policy" value={k} checked={props.policy === k} onChange={() => props.onPolicy(k)} />
                <span class="fu-choice-body">
                  <span class="fu-choice-title">{t(`bulkDownload.${k}` as TKey)}</span>
                  <span class="fu-choice-hint">{t(k === "skip" ? "moveCopy.skipHint" : "moveCopy.overwriteHint")}</span>
                </span>
              </label>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}
