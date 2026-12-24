import { Show } from "solid-js";
import {
  IconCopy, IconDownload, IconLink, IconTrash, IconEdit, IconEye,
  IconPlus, IconDoc, IconUpload, IconChevronR, IconActivity, IconFolder, IconTag,
} from "../../utils/icons";
import { navigateToPrefix } from "../../state/app";
import type { CachedObjectMeta, ObjectSelection, MoveCopyOp } from "../../types";
import { t } from "../../i18n";

export type CtxMenu =
  | { kind: "file"; x: number; y: number; obj: CachedObjectMeta }
  | { kind: "folder"; x: number; y: number; sub: string }
  | { kind: "pane"; x: number; y: number; prefix: string };

export function ContextMenu(props: {
  menu: CtxMenu;
  onClose: () => void;
  onNewFolder: (prefix: string) => void;
  onNewFile: (prefix: string) => void;
  onUploadHere: (prefix: string) => void;
  /** Desktop only. */
  onUploadFolderHere?: (prefix: string) => void;
  onDownloadFolder?: (sub: string) => void;
  onMoveCopy?: (op: MoveCopyOp, source: ObjectSelection) => void;
  onDeleteFolder: (sub: string) => void;
  onPreview: (obj: CachedObjectMeta) => void;
  onDownload: (obj: CachedObjectMeta) => void;
  onCopyLink: (obj: CachedObjectMeta) => void;
  onRename: (obj: CachedObjectMeta) => void;
  onVersionHistory: (obj: CachedObjectMeta) => void;
  onTags: (obj: CachedObjectMeta) => void;
  onDelete: (obj: CachedObjectMeta) => void;
  /** A document plugin that edits this file, if any. */
  openWith?: (obj: CachedObjectMeta) => { label: string; run: () => void } | null;
}) {
  const m = () => props.menu;
  const pane = () => m().kind === "pane" ? m() as { kind: "pane"; x: number; y: number; prefix: string } : null;
  const folder = () => m().kind === "folder" ? m() as { kind: "folder"; x: number; y: number; sub: string } : null;
  const file = () => m().kind === "file" ? m() as { kind: "file"; x: number; y: number; obj: CachedObjectMeta } : null;

  const moveCopyItems = (source: () => ObjectSelection) => (
    <Show when={props.onMoveCopy}>
      {(fn) => (<>
        <button class="context-item" onClick={() => { fn()("move", source()); props.onClose(); }}>
          <span class="context-item-icon"><IconChevronR size={14} /></span> {t("moveCopy.entry.move")}
        </button>
        <button class="context-item" onClick={() => { fn()("copy", source()); props.onClose(); }}>
          <span class="context-item-icon"><IconCopy size={14} /></span> {t("moveCopy.entry.copy")}
        </button>
      </>)}
    </Show>
  );

  return (
    <div class="context-menu" style={{ left: `${m().x}px`, top: `${m().y}px` }}
         onClick={(e) => e.stopPropagation()}>
      <Show when={pane()}>
        {(p) => (
          <>
            <button class="context-item" onClick={() => { props.onNewFolder(p().prefix); props.onClose(); }}>
              <span class="context-item-icon"><IconPlus size={14} /></span> {t("browse.ctx.newFolderHere")}
            </button>
            <button class="context-item" onClick={() => { props.onNewFile(p().prefix); props.onClose(); }}>
              <span class="context-item-icon"><IconDoc size={14} /></span> {t("browse.ctx.newFileHere")}
            </button>
          </>
        )}
      </Show>
      <Show when={folder()}>
        {(f) => (<>
          <button class="context-item" onClick={() => { navigateToPrefix(f().sub); props.onClose(); }}>
            <span class="context-item-icon"><IconChevronR size={14} /></span> {t("common.open")}
          </button>
          <button class="context-item" onClick={() => { props.onUploadHere(f().sub); props.onClose(); }}>
            <span class="context-item-icon"><IconUpload size={14} /></span> {t("browse.ctx.uploadHere")}
          </button>
          <Show when={props.onUploadFolderHere}>
            {(fn) => (
              <button class="context-item" onClick={() => { fn()(f().sub); props.onClose(); }}>
                <span class="context-item-icon"><IconFolder size={14} /></span> {t("folderUpload.entry.uploadFolderHere")}
              </button>
            )}
          </Show>
          <Show when={props.onDownloadFolder}>
            {(fn) => (
              <button class="context-item" onClick={() => { fn()(f().sub); props.onClose(); }}>
                <span class="context-item-icon"><IconDownload size={14} /></span> {t("bulkDownload.entry")}
              </button>
            )}
          </Show>
          {moveCopyItems(() => ({ keys: [], prefixes: [f().sub] }))}
          <div class="context-sep" />
          <button class="context-item danger" onClick={() => { props.onDeleteFolder(f().sub); props.onClose(); }}>
            <span class="context-item-icon"><IconTrash size={14} /></span> {t("browse.ctx.deleteFolder")}
          </button>
        </>)}
      </Show>
      <Show when={file()}>
        {(f) => (<>
          <Show when={props.openWith?.(f().obj)}>
            {(w) => (
              <button class="context-item" onClick={() => { w().run(); props.onClose(); }}>
                <span class="context-item-icon"><IconDoc size={14} /></span> {w().label}
              </button>
            )}
          </Show>
          <button class="context-item" onClick={() => { props.onPreview(f().obj); props.onClose(); }}>
            <span class="context-item-icon"><IconEye size={14} /></span> {t("browse.ctx.preview")}
          </button>
          <button class="context-item" onClick={() => { props.onDownload(f().obj); props.onClose(); }}>
            <span class="context-item-icon"><IconDownload size={14} /></span> {t("common.download")}
          </button>
          <button class="context-item" onClick={() => { props.onCopyLink(f().obj); props.onClose(); }}>
            <span class="context-item-icon"><IconLink size={14} /></span> {t("browse.ctx.copyLink")}
          </button>
          <button class="context-item" onClick={() => { props.onRename(f().obj); props.onClose(); }}>
            <span class="context-item-icon"><IconEdit size={14} /></span> {t("browse.ctx.renameMove")}
          </button>
          {moveCopyItems(() => ({ keys: [f().obj.key], prefixes: [] }))}
          <button class="context-item" onClick={() => { props.onVersionHistory(f().obj); props.onClose(); }}>
            <span class="context-item-icon"><IconActivity size={14} /></span> {t("browse.ctx.versionHistory")}
          </button>
          <button class="context-item" onClick={() => { props.onTags(f().obj); props.onClose(); }}>
            <span class="context-item-icon"><IconTag size={14} /></span> {t("tags.menu")}
          </button>
          <div class="context-sep" />
          <button class="context-item danger" onClick={() => { props.onDelete(f().obj); props.onClose(); }}>
            <span class="context-item-icon"><IconTrash size={14} /></span> {t("common.delete")}
          </button>
        </>)}
      </Show>
    </div>
  );
}
