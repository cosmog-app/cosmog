import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createComponent, render } from "solid-js/web";
import type { ObjectTag, TagSave } from "../../../types";

// The dialog runs for real; only the backend is faked.
const calls: { cmd: string; args: any }[] = [];
let read: () => Promise<ObjectTag[]>;
let write: () => Promise<TagSave>;
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (cmd: string, args: any) => {
    calls.push({ cmd, args });
    if (cmd === "get_object_tagging") return read();
    if (cmd === "put_object_tagging") return write();
    return Promise.resolve(null);
  },
}));

const { TagsModal } = await import("./TagsModal");
const { ConfirmHost } = await import("../../../state/confirm");
const { setAccounts } = await import("../../../state/app");
const { tagProblem, isSystemTag } = await import("./tagRules");

const settle = () => new Promise((r) => setTimeout(r, 0));
const text = () => document.body.textContent ?? "";
const button = (label: string) => [...document.querySelectorAll("button")].find((b) => b.textContent?.trim() === label) as HTMLButtonElement;
const fields = () => [...document.querySelectorAll<HTMLInputElement>("input.field")];
const type = (el: HTMLInputElement, v: string) => { el.value = v; el.dispatchEvent(new InputEvent("input", { bubbles: true })); };
const writes = () => calls.filter((c) => c.cmd === "put_object_tagging");
const wire = (code: string, detail: string) => Promise.reject(JSON.stringify({ code, detail }));

let disposers: (() => void)[] = [];
let onClose = vi.fn();
async function open(encrypted = false) {
  disposers = [
    render(() => createComponent(ConfirmHost, {}), document.body),
    render(() => createComponent(TagsModal, { accountId: "a", bucket: "b", objectKey: "x/f.txt", encrypted, onClose }), document.body),
  ];
  await settle();
}

beforeEach(() => {
  calls.length = 0;
  onClose = vi.fn();
  setAccounts([]);
  read = async () => [{ key: "env", value: "prod" }, { key: "aws:sys", value: "1" }];
  write = async () => ({ kind: "saved" });
});
afterEach(() => { disposers.forEach((d) => d()); document.body.innerHTML = ""; });

test("adds, edits and removes tags, then saves the whole set against what was loaded", async () => {
  await open();
  expect(button("Save").disabled).toBe(true);
  type(fields()[1], "dev");
  button("Add tag").click();
  button("Add tag").click();
  type(fields()[4], "team");
  type(fields()[5], "core");
  type(fields()[6], "temp");
  document.querySelectorAll<HTMLButtonElement>('button[title="Remove"]')[3].click();
  expect(fields()).toHaveLength(6);
  button("Save").click();
  await settle();
  expect(writes()[0].args).toEqual({
    accountId: "a", bucket: "b", key: "x/f.txt",
    expected: [{ key: "env", value: "prod" }, { key: "aws:sys", value: "1" }],
    tags: [{ key: "env", value: "dev" }, { key: "aws:sys", value: "1" }, { key: "team", value: "core" }],
  });
  expect(onClose).toHaveBeenCalled();
});

test("typing keeps the same input element, and system tags are locked", async () => {
  await open();
  const el = fields()[0];
  type(el, "e2");
  expect(fields()[0]).toBe(el);
  expect(fields()[2].disabled && fields()[3].disabled).toBe(true);
});

test("a denied read shows no editor and cannot save", async () => {
  read = () => wire("access_denied", "get_object_tagging: AccessDenied no (HTTP 403)");
  await open();
  expect(text()).toContain("s3:GetObjectTagging");
  expect(text()).not.toContain("This file has no tags.");
  expect(button("Save")).toBeUndefined();
  read = async () => [];
  button("Retry").click();
  await settle();
  expect(text()).toContain("This file has no tags.");
});

test("tags changed elsewhere are shown and replaced only when asked", async () => {
  await open();
  type(fields()[1], "dev");
  const theirs = [{ key: "env", value: "stage" }, { key: "aws:sys", value: "2" }];
  write = async () => ({ kind: "changed", current: theirs });
  button("Save").click();
  await settle();
  expect(text()).toContain("env = stage");
  expect(onClose).not.toHaveBeenCalled();
  expect(writes()).toHaveLength(1);

  write = async () => ({ kind: "saved" });
  button("Replace them with mine").click();
  await settle();
  expect(writes()[1].args.expected).toEqual(theirs);
  expect(writes()[1].args.tags).toEqual([{ key: "aws:sys", value: "2" }, { key: "env", value: "dev" }]);
});

test("the remote tags can be taken over instead", async () => {
  await open();
  type(fields()[1], "dev");
  write = async () => ({ kind: "changed", current: [{ key: "new", value: "1" }] });
  button("Save").click();
  await settle();
  button("Discard mine and use these").click();
  expect(fields().map((f) => f.value)).toEqual(["new", "1"]);
  expect(button("Save").disabled).toBe(true);
  expect(writes()).toHaveLength(1);
});

test("a failed save keeps the edits and names the missing permission", async () => {
  await open();
  type(fields()[1], "dev");
  write = () => wire("access_denied", "put_object_tagging: AccessDenied no (HTTP 403)");
  button("Save").click();
  await settle();
  expect(text()).toContain("s3:PutObjectTagging");
  expect(fields()[1].value).toBe("dev");
  expect(button("Save").disabled).toBe(false);
});

test("providers without tagging are named, also when they answer with an empty set", async () => {
  read = () => wire("unsupported", "get_object_tagging: NotImplemented");
  await open();
  expect(text()).toContain("not supported by");
  disposers.forEach((d) => d());
  document.body.innerHTML = "";

  setAccounts([{ id: "a", endpoint: "https://s3.us-west-004.backblazeb2.com" } as any]);
  read = async () => [];
  await open();
  expect(text()).toContain("not supported by Backblaze B2");
  expect(button("Add tag")).toBeUndefined();
});

test("only encrypted buckets warn that tags are readable", async () => {
  await open(true);
  expect(text()).toContain("encrypted, but tags are not");
  disposers.forEach((d) => d());
  document.body.innerHTML = "";
  await open(false);
  expect(text()).not.toContain("encrypted, but tags are not");
});

test("closing with unsaved edits asks first", async () => {
  await open();
  document.querySelector<HTMLElement>(".modal-backdrop")!.click();
  expect(onClose).toHaveBeenCalledTimes(1);
  type(fields()[1], "dev");
  document.querySelector<HTMLElement>(".modal-backdrop")!.click();
  await settle();
  expect(onClose).toHaveBeenCalledTimes(1);
  button("Discard").click();
  await settle();
  expect(onClose).toHaveBeenCalledTimes(2);
});

test("invalid rows block saving with a reason", async () => {
  await open();
  button("Add tag").click();
  type(fields()[4], "env");
  expect(text()).toContain("used more than once");
  expect(button("Save").disabled).toBe(true);
  const p = (key: string, value = "") => tagProblem({ key, value }, [{ key, value }], []);
  expect(p("a".repeat(128), "v".repeat(256))).toBeNull();
  expect(p("Größe 名前", "a+b-c=d._:/@ 1")).toBeNull();
  expect(p("a".repeat(129))).toBe("tags.rule.keyTooLong");
  expect(p("a", "v".repeat(257))).toBe("tags.rule.valueTooLong");
  expect(p("", "v")).toBe("tags.rule.keyRequired");
  expect(p("AWS:x")).toBe("tags.rule.reserved");
  expect(p("a&b")).toBe("tags.rule.characters");
  expect(p("a", "x\ty")).toBe("tags.rule.characters");
  expect(isSystemTag("awsome")).toBe(false);
});

test("at most ten tags, system tags not counted", async () => {
  await open();
  for (let i = 0; i < 9; i++) {
    button("Add tag").click();
    const f = fields();
    type(f[f.length - 2], `k${i}`);
  }
  expect(fields()).toHaveLength(22);
  expect(button("Add tag").disabled).toBe(true);
  expect(button("Save").disabled).toBe(false);
});
