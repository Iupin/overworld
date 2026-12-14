// Zoom editing in the preview: while a zoom keyframe is selected, the playhead is on it (so the
// picture shows that keyframe's view) and nothing plays, dragging in the picture pans its view and the wheel changes its scale around the pointer,
// live; each drag, and each run of wheel turns, is one undo step. A subtle frame and a hint
// show that the preview is in this mode. Attaches to the preview's frame element (rendered by
// EditorPreview) found inside `stage`. Escape during a drag puts the view back.

import { useEffect, useState, type RefObject } from "react";
import { createPortal } from "react-dom";
import { trackDrag } from "./drag";
import { formatSpeed } from "./format";
import { SCALE_MAX, SCALE_MIN } from "./model/constants";
import { selectPlaying, selectSelection, type EditorState } from "./model/store";
import { sourceToTimeline } from "./model/timeMap";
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
  const shown = useEditorState((s) => (id ? playheadOnKeyframe(s, id) : false));
  const [frame, setFrame] = useState<HTMLElement | null>(null);
  const active = !!id && !!keyframe && !playing && shown;

  useEffect(() => {
    setFrame(stage.current?.querySelector<HTMLElement>(".ow-editor-frame") ?? null);
  }, [stage]);

  useEffect(() => {
    if (!active || !frame || !id) return;
    let stopDrag: (() => void) | null = null;
    let wheelTimer: ReturnType<typeof setTimeout> | null = null;
    const current = () => store.getState().history.present.zoom.find((k) => k.id === id);
    const update = (values: { scale?: number; cx?: number; cy?: number }, gesture: string) =>
      store.dispatch({ type: "updateKeyframe", id, values, gesture });
    const panGesture = `preview-pan-${id}`;

    const onDown = (e: PointerEvent) => {
      const k = current();
      if (e.button !== 0 || !k) return;
      e.preventDefault();
      const v = clampView(k);
      const from = { x: e.clientX, y: e.clientY, cx: v.cx, cy: v.cy, scale: v.scale };
      frame.classList.add("is-panning");
      stopDrag?.();
      stopDrag = trackDrag(frame, e.pointerId, {
        move: (ev) => {
          const r = frame.getBoundingClientRect();
          if (r.width <= 0 || r.height <= 0) return;
          // Like moving a map: the picture follows the pointer, so the view's centre goes the other way.
          update(
            {
              cx: from.cx - (ev.clientX - from.x) / (r.width * from.scale),
              cy: from.cy - (ev.clientY - from.y) / (r.height * from.scale),
            },
            panGesture,
          );
        },
        end: (how) => {
          stopDrag = null;
          frame.classList.remove("is-panning");
          store.dispatch(how === "cancel" ? { type: "cancelGesture", gesture: panGesture } : { type: "endGesture" });
        },
      });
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
    frame.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      frame.classList.remove("is-zoom-editing", "is-panning");
      frame.removeEventListener("pointerdown", onDown);
      frame.removeEventListener("wheel", onWheel);
      if (wheelTimer !== null) {
        clearTimeout(wheelTimer);
        store.dispatch({ type: "endGesture" });
      }
      if (stopDrag) {
        stopDrag();
        store.dispatch({ type: "endGesture" });
      }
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

/**
 * The playhead is on keyframe `id` (within half a frame), so the picture shows its view. A
 * keyframe in a removed range is never shown.
 */
export function playheadOnKeyframe(s: EditorState, id: string): boolean {
  const p = s.history.present;
  const k = p.zoom.find((z) => z.id === id);
  if (!k) return false;
  if (!p.segments.some((g) => k.t >= g.start - 1e-6 && k.t <= g.end + 1e-6)) return false;
  const half = 0.5 / (s.media.fps > 0 ? s.media.fps : 30);
  return Math.abs(sourceToTimeline(p.segments, k.t) - s.playhead) <= half;
}
