// Which clips have an Editor open. The cached preview media of a clip (editor_open) is freed
// (editor_close) only when its last session ends, so a quick reopen, or React's development
// double mount, never has its media freed under it; and an open whose answer arrives after
// leaving is closed again.

import { closeEditor } from "../api";

export interface EditorSession {
  /** Ends now. */
  end(): void;
  /** Ends once `step` (the unmount save) has settled, so the close is sent after it. */
  endAfter(step: Promise<unknown>): void;
}

export interface EditorSessions {
  begin(clipId: number): EditorSession;
  /** Frees the clip's media if no session holds it (an open that resolved after leaving). */
  closeIfUnused(clipId: number): void;
}

export function createEditorSessions(close: (clipId: number) => void): EditorSessions {
  const open = new Map<number, number>();
  const closeIfUnused = (clipId: number) => {
    if (!open.get(clipId)) close(clipId);
  };
  return {
    begin(clipId) {
      open.set(clipId, (open.get(clipId) ?? 0) + 1);
      let ended = false;
      const end = () => {
        if (ended) return;
        ended = true;
        const left = (open.get(clipId) ?? 1) - 1;
        if (left > 0) open.set(clipId, left);
        else open.delete(clipId);
        closeIfUnused(clipId);
      };
      return { end, endAfter: (step) => void step.then(end, end) };
    },
    closeIfUnused,
  };
}

/** The app's sessions: closing sends editor_close (its failure only leaves cache files for the
 *  startup sweep). */
export const editorSessions = createEditorSessions((clipId) => void closeEditor(clipId).catch(() => {}));
