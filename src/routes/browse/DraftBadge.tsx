import { t } from "../../i18n";

// Inline marker on a file with unsaved plugin edits; opening it offers to restore them.
export function DraftBadge() {
  return (
    <span class="draft-badge" title={t("plugins.draft.badgeTitle")}>
      <span class="draft-badge-dot" />
      <span class="draft-badge-text">{t("plugins.draft.badge")}</span>
    </span>
  );
}
