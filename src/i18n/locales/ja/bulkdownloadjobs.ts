import type { Partial_ } from "../../types.ts";

export default {
  "bulkDownload.section.title": "ダウンロード",
  "bulkDownload.job.files": "選択したファイル",
  "bulkDownload.job.state.running": "ダウンロード中",
  "bulkDownload.job.state.paused": "一時停止中",
  "bulkDownload.job.state.stopped": "停止",
  "bulkDownload.job.accountGone": "このダウンロードのアカウントは削除されました。ダウンロードを破棄するか、アカウントを追加して最初からやり直してください。",
  "bulkDownload.job.wrongFolder": "別のフォルダです。このダウンロードの保存先フォルダを選んでください。",
  "bulkDownload.discard.title": "このダウンロードを破棄しますか？",
  "bulkDownload.discard.body": "保存済みのファイルは残ります。残りはダウンロードされません。",
  "bulkDownload.discard.confirm": "ダウンロードを破棄",
  "bulkDownload.discard.keep": "残しておく",
  "bulkDownload.notify.resumed": "ダウンロードを再開中：{name}",
  "bulkDownload.notify.resumedBody_other": "残り {count} 個のファイル。転送画面から一時停止できます。",
  "bulkDownload.resume.banner_other": "{name} のダウンロードを再開中：残り {count} 個のファイル",
} satisfies Partial_;
