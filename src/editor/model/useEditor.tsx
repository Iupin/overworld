// React access to the editor store: one store per open editor, provided by the Editor view.
//
//   const playhead = useEditorState(selectPlayhead);    // re-renders only when it changes
//   const dispatch = useEditorDispatch();  dispatch({ type: "seek", t });
//
// Selectors must return state fields or primitives (not new objects or arrays per call), or
// the component re-renders on every store change.

import { createContext, useContext, useSyncExternalStore, type ReactNode } from "react";
import type { EditorAction, EditorState, EditorStore } from "./store";

const EditorContext = createContext<EditorStore | null>(null);

export function EditorProvider({ store, children }: { store: EditorStore; children: ReactNode }) {
  return <EditorContext.Provider value={store}>{children}</EditorContext.Provider>;
}

export function useEditorStore(): EditorStore {
  const store = useContext(EditorContext);
  if (!store) throw new Error("useEditorStore needs an <EditorProvider>");
  return store;
}

export function useEditorState<T>(selector: (state: EditorState) => T): T {
  const store = useEditorStore();
  return useSyncExternalStore(store.subscribe, () => selector(store.getState()));
}

export function useEditorDispatch(): (action: EditorAction) => void {
  return useEditorStore().dispatch;
}
