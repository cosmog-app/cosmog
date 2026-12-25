// @vitest-environment jsdom
import { expect, test } from "vitest";
import { setAccounts } from "../state/app";
import type { Account } from "../types";
import { isPlainHttp } from "./plainHttp";

test("only accounts with an http endpoint need the backend for media", () => {
  const acc = (id: string, endpoint: string | null) => ({ id, endpoint }) as Account;
  setAccounts([acc("minio", "http://nas.local:9000"), acc("caps", "HTTP://nas:9000"), acc("r2", "https://x.example"), acc("aws", null)]);
  expect(["minio", "caps", "r2", "aws", "gone"].filter(isPlainHttp)).toEqual(["minio", "caps"]);
});
