// Wires draft autosave to an editor store: every project change is reported; the returned
// handle flushes on leaving (Back). On unmount a pending change is saved, and `onUnmount`
// receives that save so the caller can send editor_close after it.

import { useEffect, useRef, type RefObject } from "react";
import { discardEditorDraft, saveEditorDraft } from "../api";
import { createDraftAutosave, type DraftAutosave, type FlushResult } from "./autosave";
import { selectProject, selectUnchanged, type EditorStore } from "./store";

export interface DraftAutosaveHooks {
  onError?: (error: unknown) => void;
  /** A save succeeded (clear an error shown earlier). */
  onSaved?: () => void;
  /** The editor goes: the final save, for ordering editor_close after it. */
  onUnmount?: (finalSave: Promise<FlushResult>) => void;
}

export function useDraftAutosave(
  store: EditorStore | null,
  openedWithDraft: boolean,
  /** The hooks, or (older form) only `onError`. */
  hooks: DraftAutosaveHooks | ((error: unknown) => void) = {},
): RefObject<DraftAutosave | null> {
  const autosave = useRef<DraftAutosave | null>(null);
  const hooksRef = useRef<DraftAutosaveHooks>({});
  hooksRef.current = typeof hooks === "function" ? { onError: hooks } : hooks;

  useEffect(() => {
    if (!store) return;
    const a = createDraftAutosave({
      initial: selectProject(store.getState()),
      hasDraft: openedWithDraft,
      save: saveEditorDraft,
      discard: discardEditorDraft,
      onError: (e) => hooksRef.current.onError?.(e),
      onSaved: () => hooksRef.current.onSaved?.(),
    });
    autosave.current = a;
    const off = store.subscribe(() => {
      const s = store.getState();
      a.update(selectProject(s), selectUnchanged(s));
    });
    return () => {
      off();
      // Leaving: a pending change is saved now rather than lost.
      const finalSave = a.flush();
      a.dispose();
      hooksRef.current.onUnmount?.(finalSave);
      if (autosave.current === a) autosave.current = null;
    };
  }, [store, openedWithDraft]);

  return autosave;
}
