import type { Partial_ } from "../../types.ts";

export default {
  "bulkDownload.section.title": "Скачивания",
  "bulkDownload.job.files": "Выбранные файлы",
  "bulkDownload.job.state.running": "Скачивание",
  "bulkDownload.job.state.paused": "Приостановлено",
  "bulkDownload.job.state.stopped": "Остановлено",
  "bulkDownload.job.accountGone": "Аккаунт этого скачивания удалён. Удалите скачивание или добавьте аккаунт и начните заново.",
  "bulkDownload.job.wrongFolder": "Это другая папка. Выберите папку, в которую сохраняется это скачивание.",
  "bulkDownload.discard.title": "Удалить это скачивание?",
  "bulkDownload.discard.body": "Уже сохранённые файлы останутся. Остальные не будут скачаны.",
  "bulkDownload.discard.confirm": "Удалить скачивание",
  "bulkDownload.discard.keep": "Оставить",
  "bulkDownload.notify.resumed": "Возобновление скачивания: {name}",
  "bulkDownload.notify.resumedBody_one": "Остался {count} файл. Приостановить можно на странице «Передачи».",
  "bulkDownload.notify.resumedBody_few": "Осталось {count} файла. Приостановить можно на странице «Передачи».",
  "bulkDownload.notify.resumedBody_many": "Осталось {count} файлов. Приостановить можно на странице «Передачи».",
  "bulkDownload.notify.resumedBody_other": "Осталось {count} файлов. Приостановить можно на странице «Передачи».",
  "bulkDownload.resume.banner_one": "Возобновление скачивания {name}: остался {count} файл",
  "bulkDownload.resume.banner_few": "Возобновление скачивания {name}: осталось {count} файла",
  "bulkDownload.resume.banner_many": "Возобновление скачивания {name}: осталось {count} файлов",
  "bulkDownload.resume.banner_other": "Возобновление скачивания {name}: осталось {count} файлов",
} satisfies Partial_;
