import type { Partial_ } from "../../types.ts";

export default {
  "bulkDownload.section.title": "Downloads",
  "bulkDownload.job.files": "Arquivos selecionados",
  "bulkDownload.job.state.running": "Baixando",
  "bulkDownload.job.state.paused": "Pausado",
  "bulkDownload.job.state.stopped": "Interrompido",
  "bulkDownload.job.accountGone": "A conta deste download foi removida. Descarte o download, ou adicione a conta e comece de novo.",
  "bulkDownload.job.wrongFolder": "Essa é outra pasta. Escolha a pasta em que este download é salvo.",
  "bulkDownload.discard.title": "Descartar este download?",
  "bulkDownload.discard.body": "Os arquivos já salvos permanecem. O restante não será baixado.",
  "bulkDownload.discard.confirm": "Descartar download",
  "bulkDownload.discard.keep": "Manter",
  "bulkDownload.notify.resumed": "Retomando o download: {name}",
  "bulkDownload.notify.resumedBody_one": "Falta {count} arquivo. Você pode pausar em Transferências.",
  "bulkDownload.notify.resumedBody_other": "Faltam {count} arquivos. Você pode pausar em Transferências.",
  "bulkDownload.resume.banner_one": "Retomando o download {name}: falta {count} arquivo",
  "bulkDownload.resume.banner_other": "Retomando o download {name}: faltam {count} arquivos",
} satisfies Partial_;
