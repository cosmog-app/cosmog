import { createMemo, createSignal, createEffect, Show, Index, onMount, onCleanup } from "solid-js";
import { createVirtualizer } from "@tanstack/solid-virtual";
import { errMsg } from "../../state/toast";
import { goUpPrefix, navigateToPrefix } from "../../state/app";
import { isShownKey } from "../../state/settings";
import { formatBytes, formatDate, basename } from "../../utils/fmt";
import {
  FileIcon, fileTypeLabel,
  IconBack, IconDownload, IconLink, IconTrash, IconBucket, IconMore, IconPlus, IconUpload, IconFolder,
} from "../../utils/icons";
import type { CachedObjectMeta, ObjectSelection } from "../../types";
import type { PagedBrowseState } from "../../utils/usePagedBrowse";
import Spinner from "../../utils/Spinner";
import { t, tp } from "../../i18n";
import { DeletingBadge } from "./DeletingBadge";
import { DraftBadge } from "./DraftBadge";
import { RowCheck } from "./RowCheck";
import type { SelectionModel } from "./selection";

export type ListItem =
  | { kind: "folder"; sub: string }
  | { kind: "file"; obj: CachedObjectMeta };

const rowsOf = (items: ListItem[]): ObjectSelection => ({
  keys: items.flatMap((i) => i.kind === "file" ? [i.obj.key] : []),
  prefixes: items.flatMap((i) => i.kind === "folder" ? [i.sub] : []),
});

// Row height must match rendered rows exactly or the virtualizer's slot spacing
// drifts and rows overlap. Compact 30px everywhere, matching the column pane.
const LIST_ROW_H = 30;

export function ListView(props: {
  prefix: string;
  browseData: PagedBrowseState;
  onLoadMore: () => void;
  selection: SelectionModel;
  visible: boolean;
  onPreview: (obj: CachedObjectMeta) => void;
  onDownload: (obj: CachedObjectMeta) => void;
  onCopyLink: (obj: CachedObjectMeta) => void;
  onDelete: (obj: CachedObjectMeta) => void;
  onCtxFile: (e: MouseEvent, obj: CachedObjectMeta) => void;
  onCtxFolder: (e: MouseEvent, sub: string) => void;
  onNewFolder: () => void;
  onUpload: () => void;
  /** Desktop only. */
  onUploadFolder?: () => void;
  pendingFolders?: string[];
  isDeleting?: (key: string) => boolean;
  /** File holds an unsaved plugin draft. */
  hasDraft?: (key: string) => boolean;
}) {
  const listItems = createMemo<ListItem[]>(() => {
    const d = props.browseData;
    if (!d.initialLoaded) return [];
    const realSubs = new Set(d.subprefixes);
    const optimistic = (props.pendingFolders ?? []).filter((f) => !realSubs.has(f));
    return [
      ...[...d.subprefixes, ...optimistic].filter(isShownKey).map((sub: string) => ({ kind: "folder" as const, sub })),
      ...d.objects.filter((o) => isShownKey(o.key)).map((obj: CachedObjectMeta) => ({ kind: "file" as const, obj })),
    ];
  });

  // Bulk actions must never hit rows that are gone or hidden.
  createEffect(() => props.selection.retain(rowsOf(listItems())));

  const selectable = createMemo(() =>
    rowsOf(listItems().filter((i) => !props.isDeleting?.(i.kind === "folder" ? i.sub : i.obj.key))));
  const selectableCount = () => selectable().keys.length + selectable().prefixes.length;
  const allSelected = () => selectableCount() > 0 && props.selection.count() >= selectableCount();
  const hasSel = () => props.selection.count() > 0;

  // The virtualizer reads the scroll element's viewport height only when the
  // element ref changes; measure() alone never re-reads it. On mount/first-show
  // the cached rect is 0 and no rows render, so toggle the ref (null -> el) to
  // force a fresh read after layout settles.
  let scrollDiv: HTMLDivElement | undefined;
  const [virtScrollEl, setVirtScrollEl] = createSignal<HTMLDivElement | null>(null);
  const listVirtualizer = createVirtualizer({
    get count() { return listItems().length; },
    getScrollElement: () => virtScrollEl(),
    estimateSize: () => LIST_ROW_H,
    overscan: 15,
  });

  const refreshViewport = () => {
    if (!scrollDiv) return;
    // Rows already render (or nothing to show): cheap re-measure, no blink.
    if (listVirtualizer.getVirtualItems().length > 0 || listItems().length === 0) {
      listVirtualizer.measure();
      return;
    }
    // Items exist but none render: viewport rect is stale (0) — toggle the
    // element ref to force virtual-core to re-observe the height.
    setVirtScrollEl(null);
    requestAnimationFrame(() => { if (scrollDiv) setVirtScrollEl(scrollDiv); });
  };

  // Re-read viewport when shown (display:none = 0 height) or when data arrives.
  createEffect(() => {
    listItems().length;
    if (props.visible) requestAnimationFrame(refreshViewport);
  });

  // Re-read when the scroll container resizes (e.g. preview pane opens/closes).
  onMount(() => {
    if (!scrollDiv) return;
    const ro = new ResizeObserver(() => requestAnimationFrame(refreshViewport));
    ro.observe(scrollDiv);
    onCleanup(() => ro.disconnect());
  });

  return (
    <>
      <div class="col-header">
        <div class="obj-name-cell">
          <RowCheck label={t("browse.selection.selectAll")} checked={allSelected()} partial={hasSel() && !allSelected()}
                    disabled={selectableCount() === 0}
                    onToggle={() => allSelected() ? props.selection.clear() : props.selection.set(selectable())} />
          {t("common.name")}
        </div>
        <div>{t("common.type")}</div>
        <div class="col-num">{t("common.size")}</div>
        <div>{t("common.modified")}</div>
        <div />
      </div>

      <div class="list-view-scroll-wrap">
        <div
          ref={(el) => { scrollDiv = el; setVirtScrollEl(el); }}
          class={`object-list object-list-scroll ${hasSel() ? "has-selection" : ""}`}
          classList={{ loading: props.browseData.loading && listItems().length > 0 }}
        >
          <Show when={props.browseData.error}>
            <div class="status-msg err list-status-msg">{errMsg(props.browseData.error)}</div>
          </Show>

          <Show when={props.browseData.loading && listItems().length === 0}>
            <div class="loading-row"><Spinner /> {t("common.loading")}</div>
          </Show>

          {/* ".." back row — outside virtual list so it's always at top */}
          <Show when={props.prefix !== "" && props.browseData.initialLoaded}>
            <button class="obj-row folder-row" onClick={goUpPrefix} style={`height:${LIST_ROW_H}px`}>
              <div class="obj-name-cell">
                <span class="obj-checkbox-spacer" />
                <IconBack size={16} class="muted" />
                <span class="obj-name">..</span>
              </div>
              <div class="obj-type">{t("browse.list.folder")}</div>
              <div class="obj-size" />
              <div class="obj-date" />
              <div />
            </button>
          </Show>

          <Show when={props.browseData.initialLoaded && !props.browseData.loading && !props.browseData.error && listItems().length === 0}>
            <div class="empty-state">
              <span class="empty-icon"><IconBucket size={36} /></span>
              {props.prefix ? t("browse.list.emptyFolder") : t("browse.list.emptyBucket")}
              <div class="empty-state-actions">
                <button class="btn-secondary" onClick={props.onNewFolder}>
                  <IconPlus size={14} /> {t("browse.toolbar.newFolder")}
                </button>
                <button class="btn-primary" onClick={props.onUpload}>
                  <IconUpload size={14} /> {t("common.upload")}
                </button>
                <Show when={props.onUploadFolder}>
                  {(fn) => (
                    <button class="btn-secondary" onClick={fn()}>
                      <IconFolder size={14} /> {t("folderUpload.entry.uploadFolder")}
                    </button>
                  )}
                </Show>
              </div>
            </div>
          </Show>

          <Show when={props.browseData.continuation}>
            <button
              class="loadmore-row"
              disabled={props.browseData.loading}
              onClick={props.onLoadMore}
            >
              {props.browseData.loading ? t("browse.list.loadingMore") : tp("browse.list.loadMore", props.browseData.objects.length)}
            </button>
          </Show>

          <Show when={listItems().length > 0}>
            <div style={{ height: `${listVirtualizer.getTotalSize()}px`, position: "relative" }}>
              <Index each={listVirtualizer.getVirtualItems()}>
                {(vrow) => {
                  const item = () => listItems()[vrow().index];
                  return (
                    <Show when={item()}>
                      <div class="virtual-row" style={{
                        height: `${LIST_ROW_H}px`,
                        transform: `translateY(${vrow().start}px)`,
                      }}>
                        <Show when={item().kind === "folder"}>
                          {(() => {
                            const sub = () => (item() as { kind: "folder"; sub: string }).sub;
                            const name = () => basename(sub().replace(/\/$/, ""));
                            const busy = () => !!props.isDeleting?.(sub());
                            return (
                              <div
                                class="obj-row folder-row"
                                classList={{ selected: props.selection.has("prefixes", sub()), "is-deleting": busy() }}
                                style={`height:${LIST_ROW_H}px`}
                                onClick={(e) => {
                                  if (e.metaKey || e.ctrlKey) props.selection.toggle("prefixes", sub());
                                  else navigateToPrefix(sub());
                                }}
                                onContextMenu={(e) => props.onCtxFolder(e, sub())}
                              >
                                <div class="obj-name-cell">
                                  <RowCheck label={name()} checked={props.selection.has("prefixes", sub())} disabled={busy()}
                                            onToggle={() => props.selection.toggle("prefixes", sub())} />
                                  <FileIcon name={sub()} folder />
                                  {/* A button for the keyboard; its click is handled by the row. */}
                                  <button type="button" class="obj-name obj-name-btn" disabled={busy()}>{name()}</button>
                                  <Show when={busy()}><DeletingBadge /></Show>
                                </div>
                                <div class="obj-type">{t("browse.list.folder")}</div>
                                <div class="obj-size" />
                                <div class="obj-date" />
                                <div class="obj-actions" />
                              </div>
                            );
                          })()}
                        </Show>
                        <Show when={item().kind === "file"}>
                          {(() => {
                            const obj = () => (item() as { kind: "file"; obj: CachedObjectMeta }).obj;
                            return (
                              <div
                                class="obj-row"
                                classList={{ selected: props.selection.has("keys", obj().key), "is-deleting": !!props.isDeleting?.(obj().key) }}
                                style={`height:${LIST_ROW_H}px`}
                                onClick={(e) => {
                                  if (e.metaKey || e.ctrlKey) props.selection.toggle("keys", obj().key);
                                  else props.onPreview(obj());
                                }}
                              >
                                <div class="obj-name-cell">
                                  <RowCheck label={obj().basename} checked={props.selection.has("keys", obj().key)}
                                            disabled={!!props.isDeleting?.(obj().key)}
                                            onToggle={() => props.selection.toggle("keys", obj().key)} />
                                  <FileIcon name={obj().basename} contentType={obj().content_type} />
                                  <span class="obj-name">{obj().basename}</span>
                                  <Show when={props.hasDraft?.(obj().key)}><DraftBadge /></Show>
                                  <Show when={props.isDeleting?.(obj().key)}><DeletingBadge /></Show>
                                </div>
                                <div class="obj-type">{obj().key.endsWith("/") ? t("browse.list.folder") : fileTypeLabel(obj().basename)}</div>
                                <div class="obj-size">{formatBytes(obj().size)}</div>
                                <div class="obj-date">{obj().last_modified ? formatDate(obj().last_modified) : "-"}</div>
                                <div class="obj-actions" onClick={(e) => e.stopPropagation()}>
                                  <button class="icon-btn" onClick={() => props.onDownload(obj())}><IconDownload size={15} /></button>
                                  <button class="icon-btn" onClick={() => props.onCopyLink(obj())}><IconLink size={15} /></button>
                                  <button class="icon-btn danger" onClick={() => props.onDelete(obj())}><IconTrash size={15} /></button>
                                </div>
                                <button
                                  class="obj-kebab icon-btn"
                                  title={t("browse.col.actions")}
                                  onClick={(e) => { e.stopPropagation(); props.onCtxFile(e, obj()); }}
                                >
                                  <IconMore size={16} />
                                </button>
                              </div>
                            );
                          })()}
                        </Show>
                      </div>
                    </Show>
                  );
                }}
              </Index>
            </div>
          </Show>
        </div>
      </div>
    </>
  );
}
