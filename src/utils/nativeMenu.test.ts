import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { blockNativeMenu, wantsNativeMenu } from "./nativeMenu";

function longPress(el: Element) {
  const e = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
  el.dispatchEvent(e);
  return e.defaultPrevented;
}

function mount(html: string) {
  document.body.innerHTML = html;
  return document.body.firstElementChild!;
}

describe("native context menu", () => {
  beforeAll(() => blockNativeMenu());
  afterEach(() => { document.body.innerHTML = ""; });

  it("keeps the menu on text fields so paste works", () => {
    for (const html of [
      "<input>",
      '<input type="password">',
      '<input type="url">',
      '<input type="search">',
      "<textarea></textarea>",
    ]) {
      expect(longPress(mount(html)), html).toBe(false);
    }
  });

  it("keeps the menu inside contenteditable", () => {
    // jsdom has no isContentEditable, so stub it like a browser would report it
    const host = mount('<div contenteditable="true"><span>x</span></div>');
    const span = host.querySelector("span")!;
    Object.defineProperty(span, "isContentEditable", { value: true });
    expect(longPress(span)).toBe(false);
  });

  it("blocks it everywhere else", () => {
    for (const html of [
      "<div>row</div>",
      "<button>go</button>",
      '<input type="checkbox">',
      '<input type="range">',
    ]) {
      expect(longPress(mount(html)), html).toBe(true);
    }
  });

  it("ignores non-element targets", () => {
    expect(wantsNativeMenu(null)).toBe(false);
    expect(wantsNativeMenu(document)).toBe(false);
  });
});
