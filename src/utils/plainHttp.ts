import { accounts } from "../state/app";

// The page CSP blocks http: images and media, so files of such an endpoint
// (self-hosted MinIO and the like) are fetched by the backend instead.
export const isPlainHttp = (accountId: string): boolean =>
  /^http:\/\//i.test(accounts().find((a) => a.id === accountId)?.endpoint ?? "");
