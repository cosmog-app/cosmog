import type { Messages } from "../../types.ts";

export default {
  "bulkDownload.section.title": "Downloads",
  "bulkDownload.job.files": "Selected files",
  "bulkDownload.job.state.running": "Downloading",
  "bulkDownload.job.state.paused": "Paused",
  "bulkDownload.job.state.stopped": "Stopped",
  "bulkDownload.job.accountGone": "The account of this download was removed. Discard the download, or add the account and start over.",
  "bulkDownload.job.wrongFolder": "That is a different folder. Pick the folder this download saves to.",
  "bulkDownload.discard.title": "Discard this download?",
  "bulkDownload.discard.body": "Files already saved stay. The rest are not downloaded.",
  "bulkDownload.discard.confirm": "Discard download",
  "bulkDownload.discard.keep": "Keep it",
  "bulkDownload.notify.resumed": "Resuming download: {name}",
  "bulkDownload.notify.resumedBody_one": "{count} file left. Pause it from Transfers.",
  "bulkDownload.notify.resumedBody_other": "{count} files left. Pause it from Transfers.",
  "bulkDownload.resume.banner_one": "Resuming download {name}: {count} file left",
  "bulkDownload.resume.banner_other": "Resuming download {name}: {count} files left",
} satisfies Messages;
