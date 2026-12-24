import type { Partial_ } from "../../types.ts";

export default {
  "bulkDownload.section.title": "다운로드",
  "bulkDownload.job.files": "선택한 파일",
  "bulkDownload.job.state.running": "다운로드 중",
  "bulkDownload.job.state.paused": "일시 중지됨",
  "bulkDownload.job.state.stopped": "중단됨",
  "bulkDownload.job.accountGone": "이 다운로드의 계정이 삭제되었어요. 다운로드를 삭제하거나, 계정을 추가하고 처음부터 다시 시작하세요.",
  "bulkDownload.job.wrongFolder": "다른 폴더입니다. 이 다운로드를 저장하는 폴더를 선택하세요.",
  "bulkDownload.discard.title": "이 다운로드를 삭제할까요?",
  "bulkDownload.discard.body": "이미 저장된 파일은 남아 있어요. 나머지는 다운로드되지 않아요.",
  "bulkDownload.discard.confirm": "다운로드 삭제",
  "bulkDownload.discard.keep": "유지",
  "bulkDownload.notify.resumed": "다운로드 재개 중: {name}",
  "bulkDownload.notify.resumedBody_other": "파일 {count}개 남음. 전송 화면에서 일시 중지할 수 있어요.",
  "bulkDownload.resume.banner_other": "{name} 다운로드 재개 중: 파일 {count}개 남음",
} satisfies Partial_;
