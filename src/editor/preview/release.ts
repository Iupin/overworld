// Letting go of the clip's files, for a replacing export: the backend moves the original to the
// Recycle Bin once the render succeeded, and Windows refuses that while the preview's <video>
// (or a track's <audio>) still has the file open. The preview pauses, drops its sources and
// takes them back on restore (at the same playhead).
//
//   releasePreviewSource(store);   ...editor_export(project, name, true, ticket)...
//   restorePreviewSource(store);   // on failure or cancel (on success the editor closes)

import type { EditorStore } from "../model/store";

export function releasePreviewSource(store: EditorStore): void {
  store.dispatch({ type: "setSourceReleased", released: true });
}

export function restorePreviewSource(store: EditorStore): void {
  store.dispatch({ type: "setSourceReleased", released: false });
}
