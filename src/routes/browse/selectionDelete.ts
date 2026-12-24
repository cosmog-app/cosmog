import { t, tp } from "../../i18n";
import { confirmDestructive } from "../../state/settings";
import { errMsg, toast } from "../../state/toast";
import { notify } from "../../utils/notify";
import type { ObjectSelection } from "../../types";
import type { SelectionDeleteOutcome } from "./deleteJobs";

const SHOWN = 5;
const names = (ids: string[]) =>
  ids.slice(0, SHOWN).join("\n") + (ids.length > SHOWN ? `\n${t("browse.delete.andMore", { count: ids.length - SHOWN })}` : "");

/** One question for everything ticked; folders come first and are named as such. */
export function confirmSelectionDelete({ keys, prefixes }: ObjectSelection): Promise<boolean | null> {
  const parts = prefixes.length
    ? [`${t("browse.selection.deleteFolders")}\n${names(prefixes)}`, ...(keys.length ? [`${t("browse.selection.deleteFiles")}\n${names(keys)}`] : [])]
    : [names(keys)];
  return confirmDestructive({
    title: prefixes.length ? tp("browse.selection.deleteTitle", keys.length + prefixes.length) : tp("browse.delete.bulkTitle", keys.length),
    body: [...parts, t("browse.delete.irreversible")].join("\n\n"),
    confirmLabel: t("common.delete"),
    danger: true,
  });
}

export function reportSelectionDelete(bucket: string, r: SelectionDeleteOutcome) {
  const { deleted, failed, firstError } = r;
  if (r.error) {
    toast.warn(t("browse.delete.failedAfter", { deleted, name: bucket, message: errMsg(r.error) }), t("browse.delete.failedTitle"));
  } else if (r.canceled) {
    toast.info(t("browse.delete.canceledTitle"), t("browse.delete.canceledBody", { deleted, name: bucket }));
  } else if (firstError) {
    toast.warn(
      t("browse.delete.partialBucket", { deleted, failed, bucket, key: firstError.key, message: firstError.message }),
      t("browse.delete.partialTitle"),
    );
  } else {
    notify(tp("browse.delete.bulkDone", deleted), bucket, { largeBody: tp("browse.delete.bulkDoneLarge", deleted, { bucket }) });
  }
}
