// Served by Cosmog ahead of every plugin page's own scripts. The plugin CSP blocks fetch, sockets
// and frames but not WebRTC, whose ICE step can reach a STUN/TURN server, so the RTC constructors
// are removed from this window and from every same-origin child frame, at any depth.
// srcdoc is refused outright: its document loads without a request, so neither frame-src nor
// this script's own injection (done by the scheme handler) ever reaches it.
(() => {
  const top = window;
  // A navigating frame keeps its WindowProxy but gets a new document (and often a new realm),
  // so documents and realms are tracked separately: each new one is stripped and hooked.
  const lockedDocs = new WeakSet();
  const lockedRealms = new WeakSet();

  const strip = (w) => {
    for (const k of Object.getOwnPropertyNames(w)) {
      if (!/^(webkit)?RTC/.test(k)) continue;
      try { delete w[k]; } catch { /* non-configurable: shadowed below */ }
      if (k in w) try { Object.defineProperty(w, k, { value: undefined }); } catch { /* leave */ }
    }
  };

  // A frame's window exists as soon as it is inserted and is reachable as window[n], which no
  // getter can intercept, so every DOM call that can insert one locks all frames right after.
  const lockFrames = (w) => {
    // Parser-inserted srcdoc frames: removing them before the task that commits their document
    // cancels the load, so no script ever runs in it.
    try {
      for (const f of w.document.querySelectorAll("iframe[srcdoc]")) f.remove();
    } catch { /* no document yet */ }
    for (let i = 0; i < w.length; i++) {
      try { lock(w[i]); lockFrames(w[i]); } catch { /* cross-origin: no RTC reachable from here */ }
    }
  };

  const after = (obj, name) => {
    const d = obj && Object.getOwnPropertyDescriptor(obj, name);
    if (!d?.configurable) return;
    if (typeof d.value === "function") {
      const f = d.value;
      Object.defineProperty(obj, name, {
        ...d, value: function (...a) { try { return f.apply(this, a); } finally { lockFrames(top); } },
      });
    } else if (d.set) {
      const set = d.set;
      Object.defineProperty(obj, name, { ...d, set(v) { try { set.call(this, v); } finally { lockFrames(top); } } });
    }
  };

  // Frames the parser inserts (markup in the page itself) pass no hooked call. The parser runs a
  // microtask checkpoint before each script it executes, so this observer locks them first.
  const watch = (w) => {
    try {
      new w.MutationObserver(() => lockFrames(top)).observe(w.document, { childList: true, subtree: true });
      // Backstop for a frame that navigated: its load fires on the element here (capture, as load
      // doesn't bubble), and the new document gets locked before the page can touch it again.
      w.document.addEventListener("load", () => lockFrames(top), true);
    } catch { /* no document yet: the hooks still cover script insertions */ }
  };

  const isSrcdoc = (name) => String(name).toLowerCase() === "srcdoc";
  // Drops a srcdoc write instead of performing it; every other call passes through untouched.
  const refuseSrcdoc = (obj, name, nameArg) => {
    const d = obj && Object.getOwnPropertyDescriptor(obj, name);
    if (!d?.configurable || typeof d.value !== "function") return;
    const f = d.value;
    Object.defineProperty(obj, name, {
      ...d,
      value: function (...a) {
        const attr = nameArg(a);
        if (attr !== undefined && isSrcdoc(attr)) return undefined;
        return f.apply(this, a);
      },
    });
  };

  // Each frame is its own realm with its own DOM prototypes, so the hooks go into every one.
  function lock(w) {
    const doc = w.document;
    if (!lockedDocs.has(doc)) {
      lockedDocs.add(doc);
      strip(w);
      watch(w);
    }
    // Same-origin navigation from the initial about:blank keeps the realm: don't wrap twice.
    const realm = w.Object;
    if (lockedRealms.has(realm)) return;
    lockedRealms.add(realm);
    const P = (n) => w[n]?.prototype;
    const frame = P("HTMLIFrameElement");
    const src = frame && Object.getOwnPropertyDescriptor(frame, "srcdoc");
    if (src?.configurable) Object.defineProperty(frame, "srcdoc", { ...src, set() {} });
    refuseSrcdoc(P("Element"), "setAttribute", (a) => a[0]);
    refuseSrcdoc(P("Element"), "setAttributeNS", (a) => a[1]);
    refuseSrcdoc(P("Element"), "toggleAttribute", (a) => a[0]);
    refuseSrcdoc(P("Element"), "setAttributeNode", (a) => a[0]?.name);
    refuseSrcdoc(P("Element"), "setAttributeNodeNS", (a) => a[0]?.name);
    refuseSrcdoc(P("NamedNodeMap"), "setNamedItem", (a) => a[0]?.name);
    refuseSrcdoc(P("NamedNodeMap"), "setNamedItemNS", (a) => a[0]?.name);
    for (const [o, names] of [
      [P("Node"), ["appendChild", "insertBefore", "replaceChild"]],
      [P("Element"), ["moveBefore"]],
      [P("Element"), ["append", "prepend", "before", "after", "replaceWith", "replaceChildren",
        "insertAdjacentElement", "insertAdjacentHTML", "innerHTML", "outerHTML", "setHTMLUnsafe", "setHTML"]],
      [P("CharacterData"), ["before", "after", "replaceWith"]],
      [P("DocumentType"), ["before", "after", "replaceWith"]],
      // execCommand("insertHTML") in designMode and the body setter insert without a Node call.
      [P("Document"), ["write", "writeln", "append", "prepend", "replaceChildren", "execCommand", "body"]],
      [P("DocumentFragment"), ["append", "prepend", "replaceChildren"]],
      [P("Range"), ["insertNode", "surroundContents"]],
      [P("ShadowRoot"), ["innerHTML", "setHTMLUnsafe", "setHTML"]],
    ]) for (const n of names) after(o, n);
    for (const name of ["HTMLIFrameElement", "HTMLObjectElement"]) {
      const proto = P(name);
      for (const prop of ["contentWindow", "contentDocument"]) {
        const d = proto && Object.getOwnPropertyDescriptor(proto, prop);
        if (!d?.get) continue;
        Object.defineProperty(proto, prop, {
          configurable: false,
          get() {
            const v = d.get.call(this);
            try { lockFrames(top); } catch { /* keep the getter working */ }
            return v;
          },
        });
      }
    }
  }

  lock(top);
})();
