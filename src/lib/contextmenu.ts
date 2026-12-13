// The webview's own right-click menu (Back, Reload, Inspect...) is not part of the app. It is
// suppressed everywhere except in text fields, which keep the system's edit menu (copy,
// paste). Overworld's own menus call preventDefault themselves.

/** Whether the default menu may show for a right-click on `target`. */
export function allowsNativeMenu(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  const field = target.closest("input, textarea, [contenteditable=''], [contenteditable='true']");
  if (!field) return false;
  if (field instanceof HTMLInputElement) {
    return ["text", "search", "url", "email", "tel", "password", "number"].includes(field.type);
  }
  return true;
}

/** Suppresses the default context menu on `target` (the document); returns the undo. */
export function suppressDefaultContextMenu(target: Document = document): () => void {
  const onContextMenu = (e: Event) => {
    if (!allowsNativeMenu(e.target)) e.preventDefault();
  };
  target.addEventListener("contextmenu", onContextMenu);
  return () => target.removeEventListener("contextmenu", onContextMenu);
}
