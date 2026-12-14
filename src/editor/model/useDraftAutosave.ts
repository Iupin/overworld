// Wires draft autosave to an editor store: every project change is reported; the returned
// handle flushes on leaving.

import { useEffect, useRef, type RefObject } from "react";
import { discardEditorDraft, saveEditorDraft } from "../api";
import { createDraftAutosave, type DraftAutosave } from "./autosave";
import { selectProject, selectUnchanged, type EditorStore } from "./store";

export function useDraftAutosave(
  store: EditorStore | null,
  openedWithDraft: boolean,
  onError?: (error: unknown) => void,
): RefObject<DraftAutosave | null> {
  const autosave = useRef<DraftAutosave | null>(null);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  useEffect(() => {
    if (!store) return;
    const a = createDraftAutosave({
      initial: selectProject(store.getState()),
      hasDraft: openedWithDraft,
      save: saveEditorDraft,
      discard: discardEditorDraft,
      onError: (e) => onErrorRef.current?.(e),
    });
    autosave.current = a;
    const off = store.subscribe(() => {
      const s = store.getState();
      a.update(selectProject(s), selectUnchanged(s));
    });
    return () => {
      off();
      // Leaving: a pending change is saved now rather than lost.
      void a.flush().finally(() => a.dispose());
      if (autosave.current === a) autosave.current = null;
    };
  }, [store, openedWithDraft]);

  return autosave;
}
