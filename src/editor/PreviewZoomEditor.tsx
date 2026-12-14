// Zoom editing in the preview: while a zoom keyframe is selected (and nothing plays), dragging
// in the picture pans that keyframe's view and the wheel changes its scale around the pointer,
// live; each drag, and each run of wheel turns, is one undo step. A subtle frame and a hint
// show that the preview is in this mode. Attaches to the preview's frame element (rendered by
// EditorPreview) found inside `stage`.

import { useEffect, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import { formatSpeed } from "./format";
import { SCALE_MAX, SCALE_MIN } from "./model/constants";
import { selectPlaying, selectSelection } from "./model/store";
import { useEditorState, useEditorStore } from "./model/useEditor";
import { clampView } from "./model/zoom";

const WHEEL_SCALE = 0.0018;
/** A run of wheel turns ends (one undo step) after this pause. */
const WHEEL_END_MS = 350;

export default function PreviewZoomEditor({ stage }: { stage: RefObject<HTMLElement | null> }) {
  const store = useEditorStore();
  const selection = useEditorState(selectSelection);
  const playing = useEditorState(selectPlaying);
  const id = selection.kind === "keyframe" ? selection.id : null;
  const keyframe = useEditorState((s) => (id ? s.history.present.zoom.find((k) => k.id === id) : undefined));
  const index = useEditorState((s) => (id ? s.history.present.zoom.findIndex((k) => k.id === id) : -1));
  const [frame, setFrame] = useState<HTMLElement | null>(null);
  const active = !!id && !!keyframe && !playing;

  useEffect(() => {
    setFrame(stage.current?.querySelector<HTMLElement>(".ow-editor-frame") ?? null);
  }, [stage]);

  useEffect(() => {
    if (!active || !frame || !id) return;
    let drag: { pointerId: number; x: number; y: number; cx: number; cy: number; scale: number } | null = null;
    let wheelTimer: ReturnType<typeof setTimeout> | null = null;
    const current = () => store.getState().history.present.zoom.find((k) => k.id === id);
    const update = (values: { scale?: number; cx?: number; cy?: number }, gesture: string) =>
      store.dispatch({ type: "updateKeyframe", id, values, gesture });

    const onDown = (e: PointerEvent) => {
      const k = current();
      if (e.button !== 0 || !k) return;
      e.preventDefault();
      const v = clampView(k);
      drag = { pointerId: e.pointerId, x: e.clientX, y: e.clientY, cx: v.cx, cy: v.cy, scale: v.scale };
      try {
        frame.setPointerCapture(e.pointerId);
      } catch {
        // synthetic event
      }
      frame.classList.add("is-panning");
    };
    const onMove = (e: PointerEvent) => {
      if (!drag || e.pointerId !== drag.pointerId) return;
      const r = frame.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) return;
      // Like moving a map: the picture follows the pointer, so the view's centre goes the other way.
      update(
        {
          cx: drag.cx - (e.clientX - drag.x) / (r.width * drag.scale),
          cy: drag.cy - (e.clientY - drag.y) / (r.height * drag.scale),
        },
        `preview-pan-${id}`,
      );
    };
    const onUp = (e: PointerEvent) => {
      if (!drag || e.pointerId !== drag.pointerId) return;
      drag = null;
      frame.classList.remove("is-panning");
      store.dispatch({ type: "endGesture" });
    };
    const onWheel = (e: WheelEvent) => {
      const k = current();
      if (!k) return;
      e.preventDefault();
      const r = frame.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) return;
      const v = clampView(k);
      const unit = e.deltaMode === 1 ? 16 : 1;
      const scale = Math.min(SCALE_MAX, Math.max(SCALE_MIN, v.scale * Math.exp(-e.deltaY * unit * WHEEL_SCALE)));
      // Keep the frame point under the pointer where it is.
      const fx = (e.clientX - r.left) / r.width - 0.5;
      const fy = (e.clientY - r.top) / r.height - 0.5;
      const px = v.cx + fx / v.scale;
      const py = v.cy + fy / v.scale;
      update({ scale, cx: px - fx / scale, cy: py - fy / scale }, `preview-wheel-${id}`);
      if (wheelTimer !== null) clearTimeout(wheelTimer);
      wheelTimer = setTimeout(() => {
        wheelTimer = null;
        store.dispatch({ type: "endGesture" });
      }, WHEEL_END_MS);
    };

    frame.classList.add("is-zoom-editing");
    frame.addEventListener("pointerdown", onDown);
    frame.addEventListener("pointermove", onMove);
    frame.addEventListener("pointerup", onUp);
    frame.addEventListener("pointercancel", onUp);
    frame.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      frame.classList.remove("is-zoom-editing", "is-panning");
      frame.removeEventListener("pointerdown", onDown);
      frame.removeEventListener("pointermove", onMove);
      frame.removeEventListener("pointerup", onUp);
      frame.removeEventListener("pointercancel", onUp);
      frame.removeEventListener("wheel", onWheel);
      if (wheelTimer !== null) {
        clearTimeout(wheelTimer);
        store.dispatch({ type: "endGesture" });
      }
      if (drag) store.dispatch({ type: "endGesture" });
    };
  }, [active, frame, id, store]);

  if (!active || !frame || !keyframe) return null;
  return createPortal(
    <div className="ow-zoom-hint" aria-hidden="true">
      <span className="ow-zoom-hint-chip">
        Keyframe {index + 1} · {formatSpeed(clampView(keyframe).scale)} · drag to move, wheel to zoom
      </span>
    </div>,
    frame,
  );
}
