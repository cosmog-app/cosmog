// Preview of a plugin document from the local thumbnail cache, made when it was last saved here.
// Shown only for that exact version; a file saved elsewhere has none until it is saved here.

import { createResource, onCleanup, Show } from "solid-js";
import { pluginThumbGet } from "../../../api/plugins";
import type { PluginDocRef } from "../../../types";

export function PluginThumb(props: { pluginId: string; docRef: PluginDocRef; etag: string | null }) {
  const [url] = createResource(
    () => (props.etag ? { id: props.pluginId, ref: props.docRef, etag: props.etag } : null),
    async ({ id, ref, etag }) => {
      const png = await pluginThumbGet(id, { ...ref, etag }).catch(() => null);
      return png ? URL.createObjectURL(new Blob([png], { type: "image/png" })) : null;
    },
  );
  let last: string | null = null;
  const src = () => {
    const u = url() ?? null;
    if (last && last !== u) URL.revokeObjectURL(last);
    last = u;
    return u;
  };
  onCleanup(() => { if (last) URL.revokeObjectURL(last); });
  return (
    <Show when={src()}>
      {(u) => <img class="preview-thumb plugin-thumb" src={u()} alt="" />}
    </Show>
  );
}
