import type { Partial_ } from "../../types.ts";

export default {
  "bulkDownload.section.title": "Descargas",
  "bulkDownload.job.files": "Archivos seleccionados",
  "bulkDownload.job.state.running": "Descargando",
  "bulkDownload.job.state.paused": "En pausa",
  "bulkDownload.job.state.stopped": "Detenida",
  "bulkDownload.job.accountGone": "La cuenta de esta descarga se eliminó. Descarta la descarga, o añade la cuenta y empieza de nuevo.",
  "bulkDownload.job.wrongFolder": "Esa es otra carpeta. Elige la carpeta en la que se guarda esta descarga.",
  "bulkDownload.discard.title": "¿Descartar esta descarga?",
  "bulkDownload.discard.body": "Los archivos ya guardados se conservan. El resto no se descarga.",
  "bulkDownload.discard.confirm": "Descartar descarga",
  "bulkDownload.discard.keep": "Conservarla",
  "bulkDownload.notify.resumed": "Reanudando la descarga: {name}",
  "bulkDownload.notify.resumedBody_one": "Queda {count} archivo. Puedes pausarla desde Transferencias.",
  "bulkDownload.notify.resumedBody_other": "Quedan {count} archivos. Puedes pausarla desde Transferencias.",
  "bulkDownload.resume.banner_one": "Reanudando la descarga {name}: queda {count} archivo",
  "bulkDownload.resume.banner_other": "Reanudando la descarga {name}: quedan {count} archivos",
} satisfies Partial_;
