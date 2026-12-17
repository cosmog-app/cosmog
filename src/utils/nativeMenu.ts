// Text fields keep the native menu: on Android a long-press fires contextmenu, and blocking it
// also hides the system Cut/Copy/Paste toolbar (issue #16).

const NON_TEXT_INPUTS = new Set([
  "button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit",
]);

export function wantsNativeMenu(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (target instanceof HTMLTextAreaElement) return true;
  if (target instanceof HTMLInputElement) return !NON_TEXT_INPUTS.has(target.type);
  return target instanceof HTMLElement && target.isContentEditable;
}

export function blockNativeMenu() {
  document.addEventListener("contextmenu", (e) => {
    if (!wantsNativeMenu(e.target)) e.preventDefault();
  });
}
