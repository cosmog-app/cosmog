import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createComponent, render } from "solid-js/web";
import { createStore } from "solid-js/store";

// The real browser over an in-memory bucket; only the backend and the native bits are faked.
let bucket: Set<string>;
let deny: string[] = [];
let failFolder = "";
let holdFolder: ((canceled: boolean) => void) | null = null;
let hold = false;
const calls: { cmd: string; args: any }[] = [];
const meta = (key: string) => ({
  account_id: "a", bucket: "b", key, size: 1, etag: null, last_modified: null, storage_class: null,
  content_type: null, extension: null, basename: key.split("/").pop(), version_id: null, synced_at: 0,
});

function list(prefix: string) {
  const objects = [], subs = new Set<string>();
  for (const k of [...bucket].sort()) {
    if (!k.startsWith(prefix) || k === prefix) continue;
    const i = k.indexOf("/", prefix.length);
    if (i < 0) objects.push(meta(k)); else subs.add(k.slice(0, i + 1));
  }
  return { objects, subprefixes: [...subs], mode: "live", continuation: null, truncated: false, last_synced_at: null };
}
function remove(keys: string[]) {
  const deleted = keys.filter((k) => !deny.includes(k));
  deleted.forEach((k) => bucket.delete(k));
  return { deleted, errors: keys.filter((k) => deny.includes(k)).map((key) => ({ key, message: "denied" })) };
}

vi.mock("@tauri-apps/api/core", () => ({
  Channel: class { onmessage: any = null; },
  invoke: async (cmd: string, args: any) => {
    calls.push({ cmd, args });
    if (cmd === "browse_prefix") return list(args.prefix ?? args.args?.prefix ?? "");
    if (cmd === "delete_objects") return remove(args.keys);
    if (cmd === "delete_folder_cmd") {
      const id = `t-${args.prefix}`;
      args.onEvent.onmessage({ kind: "started", transfer_id: id, bytes_total: null });
      const under = [...bucket].filter((k) => k.startsWith(args.prefix));
      if (hold && await new Promise<boolean>((r) => { holdFolder = r; })) {
        return { deleted: 0, failed: 0, found: under.length, errors: [], canceled: true, error: null };
      }
      if (failFolder === args.prefix) {
        return { deleted: 0, failed: 0, found: under.length, errors: [], canceled: false, error: '{"code":"access_denied","detail":"x"}' };
      }
      const r = remove(under);
      return { deleted: r.deleted.length, failed: r.errors.length, found: under.length, errors: r.errors, canceled: false, error: null };
    }
    if (cmd === "cancel_bulk_op") holdFolder?.(true);
    if (cmd === "bulk_download_plan") return new Promise(() => {});
    return null;
  },
}));
vi.mock("../../utils/platform", async (orig) => ({ ...(await orig<object>()), isTauri: true, isAndroid: false, isDesktopShell: false }));
vi.mock("./folderUpload/useDesktopDrop", () => ({ useDesktopDrop: () => {} }));
vi.mock("../../utils/notify", async (orig) => ({ ...(await orig<object>()), notify: vi.fn() }));
const navigated: string[] = [];
vi.mock("../../state/app", async (orig) => ({ ...(await orig<object>()), navigateToPrefix: (p: string) => navigated.push(p) }));
const asked: { title: string; body: string }[] = [];
let answer = true;
vi.mock("../../state/confirm", () => ({ confirmDialog: async (o: any) => { asked.push(o); return answer; } }));

window.matchMedia ??= (() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as any;
// jsdom has no layout; the virtual list needs a height to render rows.
globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as any;
Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get: () => 900 });
Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, get: () => 900 });
Element.prototype.scrollTo ??= (() => {}) as any;

const { ObjectBrowser } = await import("./ObjectBrowser");
const { setPref } = await import("../../state/prefs");
const { deleteOps, cancelDeleteOp } = await import("../../state/deleteOps");

const settle = (ms = 60) => new Promise((r) => setTimeout(r, ms));
const box = (name: string) =>
  [...document.querySelectorAll<HTMLInputElement>(".obj-row .obj-checkbox")].find((b) => b.getAttribute("aria-label") === name && !b.closest(".folder-row"))!;
const folderBox = (name: string) => document.querySelector<HTMLInputElement>(`.folder-row .obj-checkbox[aria-label="${name}"]`)!;
const all = () => document.querySelector<HTMLInputElement>(".col-header .obj-checkbox")!;
const ticked = () => [...document.querySelectorAll<HTMLInputElement>(".obj-row .obj-checkbox")].filter((b) => b.checked).map((b) => b.getAttribute("aria-label"));
const count = () => document.querySelector(".bulk-count")?.textContent ?? "";
const bar = (text: string) => [...document.querySelectorAll<HTMLButtonElement>(".bulk-bar button")].find((b) => b.textContent === text)!;
const refresh = async () => { document.querySelector<HTMLButtonElement>(".refresh-btn")!.click(); await settle(650); };
const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd);

// Ops of earlier tests linger for a moment, so only one started by this test counts.
let lastOp: string | undefined;
const op = () => deleteOps.at(-1)?.id === lastOp ? undefined : deleteOps.at(-1);
const ended = async () => {
  await vi.waitFor(() => expect(["done", "failed", "canceled"]).toContain(op()?.state));
  await settle();
};

let dispose = () => {};
const [props, setProps] = createStore({ accountId: "a", accountName: "a", bucket: "b", prefix: "", defaultDownloadDir: "/home/me" });

beforeEach(async () => {
  bucket = new Set(["photos", "photos/1.jpg", "photos/in/2.jpg", "photos-old/3.jpg", "docs/a.txt", "readme.txt"]);
  deny = []; failFolder = ""; hold = false; holdFolder = null; answer = true;
  calls.length = asked.length = navigated.length = 0;
  setProps("prefix", "");
  setPref("viewMode", "list");
  dispose = render(() => createComponent(ObjectBrowser, props), document.body);
  await vi.waitFor(() => expect(document.querySelectorAll(".obj-row")).toHaveLength(5));
  lastOp = deleteOps.at(-1)?.id;
});
afterEach(() => { dispose(); document.body.innerHTML = ""; });

test("ticking a folder does not open it; its name and the keyboard target do", () => {
  folderBox("photos").click();
  expect(navigated).toEqual([]);
  expect(count()).toBe("1 selected");
  expect(box("photos").checked, "the file of the same name is another row").toBe(false);
  const name = [...document.querySelectorAll<HTMLButtonElement>(".folder-row button.obj-name")].find((b) => b.textContent === "photos")!;
  name.dispatchEvent(new MouseEvent("click", { bubbles: true, ctrlKey: true }));
  expect(document.querySelector(".bulk-bar"), "ctrl-click toggles, like on files").toBeNull();
  name.click();
  expect(navigated).toEqual(["photos/"]);
});

test("select all covers folders and files, shows a partial state and clears again", () => {
  all().click();
  expect(count()).toBe("5 selected");
  expect(all().checked).toBe(true);
  folderBox("docs").click();
  expect([all().checked, all().indeterminate]).toEqual([false, true]);
  all().click();
  all().click();
  expect(document.querySelector(".bulk-bar")).toBeNull();
});

test("one question names the folders, then exactly the picks are deleted", async () => {
  folderBox("photos").click();
  box("readme.txt").click();
  answer = false;
  bar("Delete").click();
  await settle();
  expect(bucket.size).toBe(6);
  expect(count()).toBe("2 selected");

  answer = true;
  bar("Delete").click();
  await ended();
  expect(asked).toHaveLength(2);
  expect(asked[1].title).toBe("Delete 2 selected items?");
  expect(asked[1].body).toBe("Folders, with everything inside them:\nphotos/\n\nFiles:\nreadme.txt\n\nThis action is irreversible.");
  expect([...bucket].sort()).toEqual(["docs/a.txt", "photos", "photos-old/3.jpg"]);
  expect(document.querySelector(".bulk-bar")).toBeNull();
  expect(op()).toMatchObject({ state: "done", deleted: 3, found: 3 });
});

test("only what is left stays ticked after a failure", async () => {
  deny = ["photos/in/2.jpg"];
  for (const f of ["docs", "photos"]) folderBox(f).click();
  box("readme.txt").click();
  bar("Delete").click();
  await ended();
  expect([...bucket].sort()).toEqual(["photos", "photos-old/3.jpg", "photos/in/2.jpg"]);
  expect(ticked()).toEqual(["photos"]);
  expect(folderBox("photos").checked).toBe(true);
  expect(op()).toMatchObject({ state: "failed", deleted: 3, failed: 1 });
});

test("a hard error stops before the next folder", async () => {
  failFolder = "docs/";
  for (const f of ["docs", "photos"]) folderBox(f).click();
  bar("Delete").click();
  await ended();
  expect(sent("delete_folder_cmd").map((c) => c.args.prefix)).toEqual(["docs/"]);
  expect(bucket.size).toBe(6);
  expect(ticked().sort()).toEqual(["docs", "photos"]);
});

test("cancel stops the running folder and skips the rest; rows are busy meanwhile", async () => {
  hold = true;
  for (const f of ["docs", "photos"]) folderBox(f).click();
  box("readme.txt").click();
  bar("Delete").click();
  await vi.waitFor(() => expect(holdFolder).not.toBeNull());
  expect([folderBox("docs").disabled, folderBox("photos").disabled, folderBox("photos-old").disabled]).toEqual([true, true, false]);
  expect(op()!.cancelable).toBe(true);
  cancelDeleteOp(op()!.id);
  await ended();
  expect(sent("cancel_bulk_op")[0].args.opId).toBe("t-docs/");
  expect(sent("delete_folder_cmd")).toHaveLength(1);
  expect(bucket.has("readme.txt")).toBe(false);
  expect(ticked().sort()).toEqual(["docs", "photos"]);
});

test("leftovers are not ticked in a folder the user moved to", async () => {
  hold = true;
  folderBox("docs").click();
  bar("Delete").click();
  await vi.waitFor(() => expect(holdFolder).not.toBeNull());
  setProps("prefix", "photos/");
  await settle();
  cancelDeleteOp(op()!.id);
  await ended();
  expect(document.querySelector(".bulk-bar")).toBeNull();
});

test("a refresh drops rows that are gone, navigation drops everything", async () => {
  folderBox("docs").click();
  folderBox("photos").click();
  box("readme.txt").click();
  bucket.delete("docs/a.txt");
  bucket.delete("readme.txt");
  await refresh();
  await vi.waitFor(() => expect(ticked()).toEqual(["photos"]));
  expect(count()).toBe("1 selected");
  setProps("prefix", "photos/");
  await settle();
  expect(document.querySelector(".bulk-bar")).toBeNull();
});

test("a mixed selection is planned as one download", async () => {
  folderBox("photos").click();
  box("photos").click();
  bar("Download").click();
  await vi.waitFor(() => expect(sent("bulk_download_plan")).toHaveLength(1));
  expect(sent("bulk_download_plan")[0].args.source).toEqual({ kind: "selection", keys: ["photos"], prefixes: ["photos/"] });
  expect(document.querySelector(".modal-title")!.textContent).toBe("Download selected items");
});
