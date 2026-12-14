// The mouse's thumb buttons mean Back and Forward to the webview. Overworld has no pages to
// go back to, and a thumb button may be the save hotkey, so their default actions are
// cancelled everywhere in the window (their events still reach the page, e.g. the hotkey
// field). Pointer events are left alone: cancelling `pointerdown` would also cancel the
// `mousedown` the hotkey field records.

const THUMB_BUTTONS = new Set([3, 4]);
const EVENTS = ["mousedown", "mouseup", "auxclick"] as const;

/** Cancels back/forward navigation by the thumb buttons in `target`; returns the undo. */
export function preventThumbButtonNavigation(target: Window = window): () => void {
  const onButton = (e: MouseEvent) => {
    if (THUMB_BUTTONS.has(e.button)) e.preventDefault();
  };
  for (const type of EVENTS) target.addEventListener(type, onButton, { capture: true });
  return () => {
    for (const type of EVENTS) target.removeEventListener(type, onButton, { capture: true });
  };
}
