// The editor's keyboard shortcuts (design doc, "Editing"), on the document while the editor is
// open. None fires while typing in a field, or when another handler already took the key.
//
//   Space play/pause · ←/→ one source frame · Shift+←/→ one second · Home/End
//   S split at the playhead · Delete/Backspace delete the selection · K zoom keyframe here
//   Ctrl+Z undo · Ctrl+Y / Ctrl+Shift+Z redo · Esc clear the selection

import { useEffect } from "react";
import { selectTotal, type EditorAction, type EditorStore } from "./model/store";

/** True when the key belongs to a text field, select or editable element (or a slider/switch). */
export function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  return target.matches("input, textarea, select, [role=textbox], [role=combobox]");
}

/** The action for a key press, or null when it is not a shortcut. */
export function shortcutAction(e: KeyboardEvent, store: EditorStore): EditorAction | null {
  const ctrl = e.ctrlKey || e.metaKey;
  const key = e.key;
  if (ctrl && !e.altKey) {
    const k = key.toLowerCase();
    if (k === "z") return e.shiftKey ? { type: "redo" } : { type: "undo" };
    if (k === "y" && !e.shiftKey) return { type: "redo" };
    return null;
  }
  if (e.altKey || ctrl) return null;
  switch (key) {
    case " ":
      return { type: "togglePlay" };
    case "ArrowLeft":
      return e.shiftKey ? { type: "stepSeconds", seconds: -1 } : { type: "step", frames: -1 };
    case "ArrowRight":
      return e.shiftKey ? { type: "stepSeconds", seconds: 1 } : { type: "step", frames: 1 };
    case "Home":
      return { type: "seek", t: 0 };
    case "End":
      return { type: "seek", t: selectTotal(store.getState()) };
  }
  if (e.shiftKey) return null;
  switch (key.toLowerCase()) {
    case "s":
      return { type: "split" };
    case "k":
      return { type: "addKeyframe" };
    case "delete":
    case "backspace":
      return { type: "deleteSelection" };
    case "escape":
      return store.getState().selection.kind === "none" ? null : { type: "select", selection: { kind: "none" } };
  }
  return null;
}

export function useEditorShortcuts(store: EditorStore | null): void {
  useEffect(() => {
    if (!store) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || isTypingTarget(e.target)) return;
      const action = shortcutAction(e, store);
      if (!action) return;
      e.preventDefault();
      store.dispatch(action);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [store]);
}
