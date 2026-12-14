// PLACEHOLDER for the timeline (part 2 replaces this file with the lanes UI: ruler, zoom/scroll,
// filmstrip, waveforms, trim handles, keyframe diamonds, snapping).
//
// For now: one scrub bar over the edited length with the segment boundaries, the playhead,
// click/drag to seek, click a segment to select it. Enough to exercise the preview.

import { useRef, type PointerEvent as ReactPointerEvent } from "react";
import { formatSpeed, formatTime } from "./format";
import { selectPlayhead, selectProject, selectSelection, selectTotal } from "./model/store";
import { segmentLength } from "./model/timeMap";
import { useEditorDispatch, useEditorState } from "./model/useEditor";

export default function Timeline() {
  const dispatch = useEditorDispatch();
  const project = useEditorState(selectProject);
  const playhead = useEditorState(selectPlayhead);
  const total = useEditorState(selectTotal);
  const selection = useEditorState(selectSelection);
  const barRef = useRef<HTMLDivElement>(null);
  const dragging = useRef(false);

  const timeAt = (clientX: number) => {
    const r = barRef.current?.getBoundingClientRect();
    if (!r || r.width <= 0) return 0;
    return Math.min(Math.max((clientX - r.left) / r.width, 0), 1) * total;
  };

  function onPointerDown(e: ReactPointerEvent<HTMLDivElement>) {
    if (e.button !== 0) return;
    dragging.current = true;
    e.currentTarget.setPointerCapture?.(e.pointerId);
    const segment = (e.target as HTMLElement).closest<HTMLElement>("[data-segment]")?.dataset.segment;
    dispatch({ type: "select", selection: segment ? { kind: "segment", id: segment } : { kind: "none" } });
    dispatch({ type: "seek", t: timeAt(e.clientX) });
  }
  function onPointerMove(e: ReactPointerEvent<HTMLDivElement>) {
    if (dragging.current) dispatch({ type: "seek", t: timeAt(e.clientX) });
  }
  function onPointerUp() {
    dragging.current = false;
  }

  const fraction = total > 0 ? playhead / total : 0;

  return (
    <section className="ow-editor-timeline ow-timeline-placeholder" aria-label="Timeline">
      <div
        ref={barRef}
        className="ow-tl-scrub"
        role="slider"
        tabIndex={0}
        aria-label="Playhead"
        aria-valuemin={0}
        aria-valuemax={Number(total.toFixed(2))}
        aria-valuenow={Number(playhead.toFixed(2))}
        aria-valuetext={`${formatTime(playhead)} of ${formatTime(total)}`}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerUp}
      >
        {project.segments.map((s) => {
          const selected = selection.kind === "segment" && selection.id === s.id;
          return (
            <div
              key={s.id}
              data-segment={s.id}
              className={selected ? "ow-tl-scrub-segment is-selected" : "ow-tl-scrub-segment"}
              style={{ flexGrow: segmentLength(s) }}
            >
              {s.speed !== 1 && <span className="ow-tl-scrub-speed">{formatSpeed(s.speed)}</span>}
            </div>
          );
        })}
        <div className="ow-tl-scrub-playhead" style={{ left: `${fraction * 100}%` }} aria-hidden="true" />
      </div>
    </section>
  );
}
