// Undo/redo over immutable values, with continuous gestures (a drag) coalesced into one step.
//
// A commit tagged with a gesture key replaces the present instead of adding a step while the
// previous commit carried the same key; `endGesture` (pointer up) closes it, so the next drag
// is a new step. Depth is capped: the oldest steps fall off.

export interface History<T> {
  past: T[];
  present: T;
  future: T[];
  /** The gesture the last commit belonged to, while it is open. */
  gesture: string | null;
  /** The redo steps the open gesture cleared, given back if it ends where it began. */
  gestureFuture?: T[];
}

export const HISTORY_LIMIT = 200;

export function createHistory<T>(present: T): History<T> {
  return { past: [], present, future: [], gesture: null };
}

export function commit<T>(h: History<T>, next: T, gesture?: string, limit = HISTORY_LIMIT): History<T> {
  if (next === h.present) return h;
  if (gesture !== undefined && gesture === h.gesture) {
    return { ...h, present: next, future: [] };
  }
  const past = [...h.past, h.present];
  if (past.length > limit) past.splice(0, past.length - limit);
  if (gesture === undefined) return { past, present: next, future: [], gesture: null };
  return { past, present: next, future: [], gesture, gestureFuture: h.future };
}

/** Closes the open gesture. A gesture that ended where it began leaves no step. */
export function endGesture<T>(h: History<T>): History<T> {
  if (h.gesture === null) return h;
  const before = h.past[h.past.length - 1];
  if (before !== undefined && JSON.stringify(before) === JSON.stringify(h.present)) {
    return { past: h.past.slice(0, -1), present: before, future: h.gestureFuture ?? h.future, gesture: null };
  }
  return { past: h.past, present: h.present, future: h.future, gesture: null };
}

/**
 * Drops the open gesture `gesture` as if it never happened (a drag cancelled with Escape): the
 * step it added goes and the redo steps it cleared come back. Any other state is left alone.
 */
export function cancelGesture<T>(h: History<T>, gesture: string): History<T> {
  if (h.gesture === null || h.gesture !== gesture || h.past.length === 0) return h;
  return { past: h.past.slice(0, -1), present: h.past[h.past.length - 1], future: h.gestureFuture ?? h.future, gesture: null };
}

export function undo<T>(h: History<T>): History<T> {
  if (h.past.length === 0) return h;
  const present = h.past[h.past.length - 1];
  return { past: h.past.slice(0, -1), present, future: [h.present, ...h.future], gesture: null };
}

export function redo<T>(h: History<T>): History<T> {
  if (h.future.length === 0) return h;
  const [present, ...future] = h.future;
  return { past: [...h.past, h.present], present, future, gesture: null };
}

export const canUndo = <T>(h: History<T>) => h.past.length > 0;
export const canRedo = <T>(h: History<T>) => h.future.length > 0;
