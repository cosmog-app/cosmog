import { For, Show } from "solid-js";
import { t, type TKey } from "../../../i18n";
import type { ImportAccountRow, ImportAction, ImportSettingRow, ImportSkipReason, ImportSummary } from "../../../types";

const SETTING_LABELS: Record<string, TKey> = {
  theme: "settings.form.theme",
  default_download_dir: "settings.form.downloadDir",
  transfer_concurrency: "settings.form.concurrency",
  multipart_parallelism: "settings.form.parallelism",
  multipart_threshold_bytes: "settings.form.multipartThreshold",
  part_size_bytes: "settings.form.partSize",
  presign_default_expires_secs: "settings.form.presignExpires",
  prefix_sync_ttl_secs: "backup.setting.listingTtl",
  request_log_ttl_days: "settings.form.logRetention",
  show_hidden: "settings.form.showHidden",
  confirm_destructive: "settings.form.confirmDestructive",
  auto_preview: "settings.form.autoPreview",
  http_proxy: "settings.form.proxy",
  custom_ca_path: "settings.form.caPath",
  unknown: "backup.setting.unknown",
};

const FIELD_LABELS: Record<ImportAccountRow["changes"][number]["field"], TKey> = {
  name: "common.name",
  region: "settings.account.region",
  addressing_style: "backup.field.addressing",
};

function settingLabel(key: string): string {
  const k = SETTING_LABELS[key];
  return k ? t(k) : key.startsWith("mcp_") ? `MCP (${key.slice(4)})` : key;
}

function settingValue(key: string, v: unknown): string {
  if (v === null || v === "") return t("common.none");
  if (typeof v === "boolean") return v ? t("common.yes") : t("common.no");
  if (key === "theme") return t(`settings.theme.${v}` as TKey);
  // Their labels say MB.
  if (key.endsWith("_bytes")) return String(Math.round((Number(v) / 1048576) * 100) / 100);
  return String(v);
}

function Tag(props: { action: ImportAction }) {
  return <span class={`backup-tag ${props.action}`}>{t(`backup.action.${props.action}` as TKey)}</span>;
}

const Reason = (props: { reason: ImportSkipReason | null }) => (
  <Show when={props.reason}>{(r) => <span>{t(`backup.reason.${r()}` as TKey)}</span>}</Show>
);

function AccountLine(props: { row: ImportAccountRow }) {
  return (
    <div class="backup-row">
      <div class="backup-row-main">
        <span class="backup-row-name">{props.row.name}</span>
        <span>{props.row.endpoint ?? "AWS"} · {props.row.access_key_id}</span>
        <For each={props.row.changes}>
          {(c) => <span>{t("backup.change", { field: t(FIELD_LABELS[c.field]), from: c.from, to: c.to })}</span>}
        </For>
        <Reason reason={props.row.reason} />
      </div>
      <Tag action={props.row.action} />
    </div>
  );
}

function SettingLine(props: { row: ImportSettingRow }) {
  const show = (v: unknown) => settingValue(props.row.key, v);
  return (
    <div class="backup-row">
      <div class="backup-row-main">
        <Show when={props.row.action === "change"} fallback={<span class="backup-row-name">{settingLabel(props.row.key)}</span>}>
          <span>{t("backup.change", { field: settingLabel(props.row.key), from: show(props.row.from), to: show(props.row.to) })}</span>
        </Show>
        <Show when={props.row.reason === "missing_folder"}><span>{String(props.row.to)}</span></Show>
        <Reason reason={props.row.reason} />
      </div>
      <Tag action={props.row.action} />
    </div>
  );
}

export function ImportSummaryView(props: { summary: ImportSummary }) {
  return (
    <>
      <Show when={props.summary.accounts.length > 0}>
        <div class="fu-card">
          <div class="fu-card-title">{t("settings.accounts.title")}</div>
          <div class="backup-list"><For each={props.summary.accounts}>{(a) => <AccountLine row={a} />}</For></div>
        </div>
      </Show>
      <Show when={props.summary.settings.length > 0}>
        <div class="fu-card">
          <div class="fu-card-title">{t("settings.title")}</div>
          <div class="backup-list"><For each={props.summary.settings}>{(s) => <SettingLine row={s} />}</For></div>
        </div>
      </Show>
    </>
  );
}
