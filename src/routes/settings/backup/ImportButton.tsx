import { createSignal, Show } from "solid-js";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { t } from "../../../i18n";
import { toast } from "../../../state/toast";
import { isAndroid } from "../../../utils/platform";
import { pathFromDialog } from "../../browse/helpers";
import { ImportModal } from "./ImportModal";

/** `onClosed` runs after the dialog is closed, and only if something was imported. */
export function ImportButton(props: { class: string; label: string; onClosed?: () => void }) {
  const [src, setSrc] = createSignal("");

  async function pick() {
    try {
      // Android maps extensions to MIME types; files saved under another type would be greyed out.
      const sel = await openDialog({
        multiple: false,
        title: t("backup.import.title"),
        filters: isAndroid ? [] : [{ name: "JSON", extensions: ["json"] }],
      });
      setSrc(pathFromDialog(sel));
    } catch (e) { toast.err(e); }
  }

  return (
    <>
      <button type="button" class={props.class} onClick={pick}>{props.label}</button>
      <Show when={src()}>
        <ImportModal src={src()} onClose={(imported) => { setSrc(""); if (imported) props.onClosed?.(); }} />
      </Show>
    </>
  );
}
