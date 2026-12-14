// One pointer drag, tracked until it really ends. A drag ends:
//   "up"      the pointer was released (anywhere: the listeners are on the window);
//   "lost"    the pointer was cancelled, the element lost its capture, the window lost focus
//             (Alt+Tab, a system dialog), or a move arrived with no button held (a missed
//             release): handle it like a release, minus anything a click would do;
//   "cancel"  Escape: put back what the drag changed. The key goes no further.
// Shared by the timeline, the inspector's mini-map and zoom editing in the preview.

export type DragEnd = "up" | "lost" | "cancel";

export interface DragCallbacks {
  move: (e: PointerEvent) => void;
  end: (how: DragEnd, e: PointerEvent | null) => void;
}

/** Starts tracking pointer `pointerId` (captured to `el` when possible). Returns a stop. */
export function trackDrag(el: Element, pointerId: number, cb: DragCallbacks): () => void {
  let done = false;
  try {
    el.setPointerCapture(pointerId);
  } catch {
    // not capturable (a synthetic event): the window listeners still see the pointer
  }

  const ours = (e: PointerEvent) => e.pointerId === pointerId;
  const onMove = (e: PointerEvent) => {
    if (!ours(e)) return;
    if (e.buttons === 0) finish("lost", e);
    else cb.move(e);
  };
  const onUp = (e: PointerEvent) => ours(e) && finish("up", e);
  const onLost = (e: PointerEvent) => ours(e) && finish("lost", e);
  const onBlur = () => finish("lost", null);
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    finish("cancel", null);
  };

  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onLost);
  el.addEventListener("lostpointercapture", onLost as EventListener);
  window.addEventListener("blur", onBlur);
  window.addEventListener("keydown", onKey, true);

  function stop() {
    done = true;
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onLost);
    el.removeEventListener("lostpointercapture", onLost as EventListener);
    window.removeEventListener("blur", onBlur);
    window.removeEventListener("keydown", onKey, true);
  }
  function finish(how: DragEnd, e: PointerEvent | null) {
    if (done) return;
    stop();
    try {
      if (el.hasPointerCapture?.(pointerId)) el.releasePointerCapture(pointerId);
    } catch {
      // already released
    }
    cb.end(how, e);
  }
  return () => {
    if (!done) stop();
  };
}
