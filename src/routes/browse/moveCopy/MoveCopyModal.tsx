import { createSignal, onCleanup, Show } from "solid-js";
import { cancelBulkOp } from "../../../api/bulk";
import { moveCopyPlan } from "../../../api/moveCopy";
import { accounts } from "../../../state/app";
import { errCode, errMsg } from "../../../utils/errors";
import Spinner from "../../../utils/Spinner";
import { language, t, type TKey } from "../../../i18n";
import type { BucketRef, MoveCopyJob, MoveCopyPlan } from "../../../types";
import { folderDestPrefixSchema, parseSchema } from "../../../validation";
import { DestinationPicker } from "./DestinationPicker";
import { PlanSummary, type Policy } from "./PlanSummary";
import { placeProblem, samePlace, selectionName } from "./place";
import { runMoveCopy } from "./runMoveCopy";

// Pick a destination, see what would happen, accept. Nothing changes before that.
export function MoveCopyModal(props: {
  job: MoveCopyJob;
  /** Folder the browser shows; the picker starts there. */
  prefix: string;
  onClose: () => void;
  onStarted?: () => void;
  /** The job ended, well or not. */
  onEnded?: (job: MoveCopyJob) => void;
}) {
  const { job, onEnded } = props;
  const { op, src, source } = job;
  const name = selectionName(source);

  const [at, setAt] = createSignal<BucketRef>(src);
  const [prefix, setPrefix] = createSignal(props.prefix);
  const [step, setStep] = createSignal<"pick" | "listing" | "summary">("pick");
  const [found, setFound] = createSignal(0);
  const [plan, setPlan] = createSignal<MoveCopyPlan | null>(null);
  const [policy, setPolicy] = createSignal<Policy | null>(null);
  const [err, setErr] = createSignal("");
  let opId = "";
  let dstPrefix = "";

  const stopListing = () => { if (step() === "listing") void cancelBulkOp(opId).catch(() => {}); };
  onCleanup(stopListing);

  const checked = () => parseSchema(folderDestPrefixSchema, prefix());
  const problem = () => {
    const c = checked();
    if (!c.success) return c.message;
    const p = samePlace(src, at()) ? placeProblem(source, c.data) : null;
    return p ? t(`moveCopy.${p}` as TKey) : "";
  };

  async function next() {
    const c = checked();
    if (!at().bucket || !c.success || problem()) return;
    const mine = opId = crypto.randomUUID();
    dstPrefix = c.data;
    setErr(""); setFound(0); setPolicy(null); setStep("listing");
    try {
      const p = await moveCopyPlan(mine, op, src, source, at(), dstPrefix, setFound);
      if (mine !== opId) return;
      setPlan(p); setStep("summary");
    } catch (e) {
      if (mine !== opId) return;
      setStep("pick");
      if (errCode(e) !== "canceled") setErr(errMsg(e));
    }
  }

  function back() {
    stopListing();
    opId = "";
    setStep("pick");
  }

  const ready = () => {
    const p = plan();
    return step() === "summary" && !!p && p.files + p.folders > 0 && (p.clashes === 0 || policy() !== null);
  };

  function accept() {
    const p = plan();
    if (!p || !ready()) return;
    // Nothing existed when checked: a file that appears since is kept, never replaced unasked.
    void runMoveCopy({ opId, job, name, plan: p, dst: at(), dstPrefix, onExisting: policy() ?? "skip" }).then(() => onEnded?.(job));
    props.onStarted?.();
    props.onClose();
  }

  const accountName = () => accounts().find((a) => a.id === at().account_id)?.name ?? "";

  return (
    <div class="modal-backdrop" onClick={props.onClose}>
      <div class="modal bulk-dl-modal" role="dialog" aria-modal="true" onClick={(e) => e.stopPropagation()}>
        <div class="modal-title">{name ? t(`moveCopy.title.${op}` as TKey, { name }) : t(`moveCopy.titleItems.${op}` as TKey)}</div>
        <div class="modal-sub">
          <Show when={step() === "pick"} fallback={t("moveCopy.to", { place: `${accountName()} › ${at().bucket}/${dstPrefix}` })}>
            {src.bucket}
          </Show>
        </div>

        <Show when={step() === "pick"}>
          <DestinationPicker at={at()} prefix={prefix()} onPlace={(a, p) => { setAt(a); setPrefix(p); setErr(""); }} />
          <Show when={at().bucket && problem()}><div class="fu-note">{problem()}</div></Show>
        </Show>
        <Show when={err()}><div class="status-msg err">{err()}</div></Show>
        <Show when={step() === "listing"}>
          <div class="loading-row" role="status">
            <Spinner /> {t("moveCopy.listing")}
            <Show when={found() > 0}><span class="faint">{found().toLocaleString(language())}</span></Show>
          </div>
        </Show>
        <Show when={step() === "summary" && plan()}>
          {(p) => <PlanSummary op={op} plan={p()} policy={policy()} onPolicy={setPolicy} />}
        </Show>

        <div class="btn-row mt-3">
          <Show when={step() === "pick"} fallback={
            <>
              <button class="btn-secondary btn-half" onClick={back}>{t("common.back")}</button>
              <button class="btn-primary btn-half" disabled={!ready()} onClick={accept}>
                {t(op === "move" ? "moveCopy.accept.move" : "common.copy")}
              </button>
            </>
          }>
            <button class="btn-secondary btn-half" onClick={props.onClose}>{t("common.cancel")}</button>
            <button class="btn-primary btn-half" disabled={!at().bucket || !!problem()} onClick={next}>{t("common.next")}</button>
          </Show>
        </div>
      </div>
    </div>
  );
}
