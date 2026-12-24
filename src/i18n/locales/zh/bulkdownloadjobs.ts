import type { Partial_ } from "../../types.ts";

export default {
  "bulkDownload.section.title": "下载",
  "bulkDownload.job.files": "所选文件",
  "bulkDownload.job.state.running": "下载中",
  "bulkDownload.job.state.paused": "已暂停",
  "bulkDownload.job.state.stopped": "已停止",
  "bulkDownload.job.accountGone": "此下载所属的账户已被移除。请放弃此下载，或添加账户后重新开始。",
  "bulkDownload.job.wrongFolder": "这是另一个文件夹。请选择此下载保存到的文件夹。",
  "bulkDownload.discard.title": "放弃此下载？",
  "bulkDownload.discard.body": "已保存的文件会保留，其余文件不会下载。",
  "bulkDownload.discard.confirm": "放弃下载",
  "bulkDownload.discard.keep": "保留",
  "bulkDownload.notify.resumed": "正在继续下载：{name}",
  "bulkDownload.notify.resumedBody_other": "还剩 {count} 个文件。可在“传输”中暂停。",
  "bulkDownload.resume.banner_other": "正在继续下载 {name}：还剩 {count} 个文件",
} satisfies Partial_;
