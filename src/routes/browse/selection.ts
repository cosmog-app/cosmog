import { createMemo, createSignal, untrack } from "solid-js";
import type { BulkDownloadSource, ObjectSelection } from "../../types";

type Kind = keyof ObjectSelection;
export type SelectionModel = ReturnType<typeof createSelection>;

/** Ticked rows. Files and folders are kept apart: `photos` and `photos/` can both exist. */
export function createSelection() {
  const [get, set] = createSignal<ObjectSelection>({ keys: [], prefixes: [] });
  const sets = createMemo(() => ({ keys: new Set(get().keys), prefixes: new Set(get().prefixes) }));
  const count = () => get().keys.length + get().prefixes.length;

  function keep(pred: (kind: Kind, id: string) => boolean) {
    const cur = untrack(get);
    const next = { keys: cur.keys.filter((k) => pred("keys", k)), prefixes: cur.prefixes.filter((p) => pred("prefixes", p)) };
    if (next.keys.length !== cur.keys.length || next.prefixes.length !== cur.prefixes.length) set(next);
  }

  return {
    get,
    set: (next: ObjectSelection) => { set(next); },
    count,
    has: (kind: Kind, id: string) => sets()[kind].has(id),
    toggle(kind: Kind, id: string) {
      const cur = get();
      const on = sets()[kind].has(id);
      set({ ...cur, [kind]: on ? cur[kind].filter((x) => x !== id) : [...cur[kind], id] });
    },
    clear: () => { set({ keys: [], prefixes: [] }); },
    add(more: ObjectSelection) {
      const cur = get();
      set({
        keys: [...new Set([...cur.keys, ...more.keys])],
        prefixes: [...new Set([...cur.prefixes, ...more.prefixes])],
      });
    },
    /** Drops everything that is not in `rows`. */
    retain(rows: ObjectSelection) {
      const shown = { keys: new Set(rows.keys), prefixes: new Set(rows.prefixes) };
      keep((kind, id) => shown[kind].has(id));
    },
    /** Drops a folder and everything in it. */
    dropUnder: (prefix: string) => keep((_, id) => !id.startsWith(prefix)),
  };
}

export const downloadSource = (sel: ObjectSelection): BulkDownloadSource =>
  sel.prefixes.length ? { kind: "selection", ...sel } : { kind: "files", keys: sel.keys };
