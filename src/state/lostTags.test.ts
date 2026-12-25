import { afterEach, beforeEach, expect, test, vi } from "vitest";

let fire: (p: { bucket: string; key: string }) => void = () => {};
const listen = vi.fn(async (_: string, cb: (e: { payload: any }) => void) => { fire = (payload) => cb({ payload }); return () => {}; });
vi.mock("@tauri-apps/api/event", () => ({ listen }));
const warn = vi.fn();
vi.mock("./toast", () => ({ toast: { warn } }));

beforeEach(async () => {
  vi.useFakeTimers();
  vi.resetModules();
  warn.mockClear();
  listen.mockClear();
  const m = await import("./lostTags");
  m.watchLostTags();
  m.watchLostTags();
});
afterEach(() => vi.useRealTimers());

test("a saved file is named once, however often it is saved again", () => {
  expect(listen).toHaveBeenCalledTimes(1);
  fire({ bucket: "b", key: "dir/a.txt" });
  vi.advanceTimersByTime(2000);
  expect(warn).toHaveBeenCalledTimes(1);
  expect(warn.mock.calls[0][0]).toContain("a.txt was saved without the tags it may have had.");
  expect(warn.mock.calls[0][1]).toBe("Tags may be lost");
  fire({ bucket: "b", key: "dir/a.txt" });
  vi.advanceTimersByTime(60_000);
  expect(warn).toHaveBeenCalledTimes(1);
});

test("a job with many files gives few warnings that add up to all of them", () => {
  for (let i = 0; i < 40; i++) {
    fire({ bucket: "b", key: `f${i}` });
    vi.advanceTimersByTime(2000);
  }
  vi.advanceTimersByTime(60_000);
  const n = warn.mock.calls.map(([m]) => Number(m.match(/^(\d+) files/)?.[1] ?? 1));
  expect(n.length).toBeLessThanOrEqual(5);
  expect(n.reduce((a, b) => a + b, 0)).toBe(40);
});
