// The lanes' items and headers. React decides which items exist, their labels and their
// selected state; the renderer places them (see renderer.ts), so a zoom, a scroll or the
// playhead moving never re-renders them. Every item is reachable by keyboard:
//   segment   Tab to it (selects), ←/→ previous/next segment, menu key for its menu
//   handle    ←/→ trims by one source frame, Shift by a second (one undo step per key run)
//   keyframe  Tab to it (selects and shows it), ←/→ moves it a frame / a second, Delete removes

import { useLayoutEffect, useRef, type CSSProperties, type KeyboardEvent } from "react";
import { formatDb, formatSpeed, formatTime } from "../format";
import { FilmIcon, ZoomFrameIcon } from "../icons";
import { GAIN_MAX_DB, GAIN_MIN_DB } from "../model/constants";
import { selectSelection, type EditorStore } from "../model/store";
import { sourceToTimeline } from "../model/timeMap";
import { useEditorState, useEditorStore } from "../model/useEditor";
import type { EditorTrack } from "../types";
import { isMenuKey, useTimeline } from "./context";
import { edgePreviewTime } from "./layout";

/** After React placed new items: let the renderer position them before paint. */
function useFlushAfterRender() {
  const { renderer } = useTimeline();
  useLayoutEffect(() => renderer.flush());
}

/** Shows a trimmed edge in the preview (the playhead goes there). */
export function previewEdge(store: EditorStore, id: string, edge: "start" | "end") {
  const s = store.getState();
  const t = edgePreviewTime(s.history.present.segments, id, edge, s.media.fps);
  if (t !== null) store.dispatch({ type: "seek", t });
}

function menuAt(el: HTMLElement): [number, number] {
  const r = el.getBoundingClientRect();
  return [r.left + Math.min(24, r.width / 2), r.bottom - 4];
}

/** Arrow step in source seconds: one frame, or a second with Shift. */
const nudge = (e: KeyboardEvent, fps: number) => (e.shiftKey ? 1 : 1 / (fps > 0 ? fps : 30)) * (e.key === "ArrowLeft" ? -1 : 1);

// ---- video lane ----

export function VideoItems() {
  const store = useEditorStore();
  const { openMenu } = useTimeline();
  const segments = useEditorState((s) => s.history.present.segments);
  const selection = useEditorState(selectSelection);
  const fps = useEditorState((s) => s.media.fps);
  const duration = useEditorState((s) => s.media.durationS);
  useFlushAfterRender();

  const select = (id: string) => store.dispatch({ type: "select", selection: { kind: "segment", id } });

  function onSegmentKey(e: KeyboardEvent<HTMLDivElement>, i: number) {
    const id = segments[i].id;
    if (isMenuKey(e)) {
      e.preventDefault();
      select(id);
      const [x, y] = menuAt(e.currentTarget);
      openMenu({ kind: "segment", id, t: null }, x, y);
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      select(id);
      return;
    }
    if ((e.key === "ArrowLeft" || e.key === "ArrowRight") && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      e.preventDefault();
      const next = segments[i + (e.key === "ArrowLeft" ? -1 : 1)];
      if (!next) return;
      // Each segment sits in its own group: look in the whole lane.
      e.currentTarget.closest(".ow-tl-items")?.querySelector<HTMLElement>(`[data-tl-seg="${CSS.escape(next.id)}"]`)?.focus();
    }
  }

  function onHandleKey(e: KeyboardEvent<HTMLDivElement>, id: string, edge: "start" | "end") {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    if (e.ctrlKey || e.altKey) return;
    e.preventDefault();
    const seg = store.getState().history.present.segments.find((s) => s.id === id);
    if (!seg) return;
    const d = nudge(e, fps);
    const gesture = `key-trim-${id}-${edge}`;
    if (edge === "start") store.dispatch({ type: "trimStart", id, start: seg.start + d, gesture });
    else store.dispatch({ type: "trimEnd", id, end: seg.end + d, gesture });
    previewEdge(store, id, edge);
  }
  const endGesture = () => store.dispatch({ type: "endGesture" });

  return (
    <>
      {segments.map((s, i) => {
        const selected = selection.kind === "segment" && selection.id === s.id;
        const n = i + 1;
        return (
          <div key={s.id} className="ow-tl-seg-group">
            <div
              data-tl-seg={s.id}
              data-segment={s.id}
              className={selected ? "ow-tl-seg is-selected" : "ow-tl-seg"}
              role="button"
              tabIndex={0}
              aria-pressed={selected}
              aria-label={`Segment ${n}: ${formatTime(s.start)} to ${formatTime(s.end)} of the clip${s.speed !== 1 ? `, ${formatSpeed(s.speed)}` : ""}`}
              onFocus={() => select(s.id)}
              onKeyDown={(e) => onSegmentKey(e, i)}
            >
              {s.speed !== 1 && (
                <span className="ow-tl-badge" aria-hidden="true">
                  {formatSpeed(s.speed)}
                </span>
              )}
            </div>
            {(["start", "end"] as const).map((edge) => (
              <div
                key={edge}
                data-tl-edge={edge}
                data-tl-for={s.id}
                data-tl-handle=""
                className={`ow-tl-handle is-${edge}${selected ? " is-selected" : ""}`}
                role="slider"
                tabIndex={0}
                aria-label={`${edge === "start" ? "Start" : "End"} of segment ${n}`}
                aria-valuemin={0}
                aria-valuemax={Number(duration.toFixed(2))}
                aria-valuenow={Number((edge === "start" ? s.start : s.end).toFixed(2))}
                aria-valuetext={`${formatTime(edge === "start" ? s.start : s.end)} of the clip`}
                onFocus={() => select(s.id)}
                onKeyDown={(e) => onHandleKey(e, s.id, edge)}
                onKeyUp={endGesture}
                onBlur={endGesture}
              />
            ))}
          </div>
        );
      })}
    </>
  );
}

// ---- zoom lane ----

export function KeyframeItems() {
  const store = useEditorStore();
  const { openMenu } = useTimeline();
  const zoom = useEditorState((s) => s.history.present.zoom);
  const selection = useEditorState(selectSelection);
  const fps = useEditorState((s) => s.media.fps);
  useFlushAfterRender();

  const duration = useEditorState((s) => s.media.durationS);
  /** Selects a keyframe and shows it in the preview. */
  const show = (id: string) => {
    const s = store.getState();
    const k = s.history.present.zoom.find((z) => z.id === id);
    if (!k) return;
    store.dispatch({ type: "select", selection: { kind: "keyframe", id } });
    store.dispatch({ type: "seek", t: sourceToTimeline(s.history.present.segments, k.t) });
  };

  function onKey(e: KeyboardEvent<HTMLDivElement>, id: string) {
    if (isMenuKey(e)) {
      e.preventDefault();
      const [x, y] = menuAt(e.currentTarget);
      openMenu({ kind: "keyframe", id }, x, y);
      return;
    }
    if ((e.key !== "ArrowLeft" && e.key !== "ArrowRight") || e.ctrlKey || e.altKey) return;
    e.preventDefault();
    const k = store.getState().history.present.zoom.find((z) => z.id === id);
    if (!k) return;
    store.dispatch({ type: "moveKeyframe", id, t: k.t + nudge(e, fps), gesture: `key-kf-${id}` });
    show(id);
  }
  const endGesture = () => store.dispatch({ type: "endGesture" });

  return (
    <>
      {zoom.map((k, i) => {
        const selected = selection.kind === "keyframe" && selection.id === k.id;
        return (
          <div
            key={k.id}
            data-tl-kf={k.id}
            className={selected ? "ow-tl-kf is-selected" : "ow-tl-kf"}
            role="slider"
            tabIndex={0}
            aria-label={`Zoom keyframe ${i + 1}, ${scaleWords(k.scale)}`}
            aria-valuemin={0}
            aria-valuemax={Number(duration.toFixed(2))}
            aria-valuenow={Number(k.t.toFixed(2))}
            aria-valuetext={`${formatTime(k.t)} of the clip, ${scaleWords(k.scale)}`}
            onFocus={() => show(k.id)}
            onKeyDown={(e) => onKey(e, k.id)}
            onKeyUp={endGesture}
            onBlur={endGesture}
          />
        );
      })}
    </>
  );
}

// ---- headers ----

export function ZoomHead() {
  const count = useEditorState((s) => s.history.present.zoom.length);
  return (
    <div className="ow-tl-head ow-tl-head-zoom">
      <ZoomFrameIcon size={15} />
      <span className="ow-tl-head-label">Zoom</span>
      {count > 0 && <span className="ow-tl-head-meta">{count}</span>}
    </div>
  );
}

export function VideoHead() {
  const count = useEditorState((s) => s.history.present.segments.length);
  return (
    <div className="ow-tl-head ow-tl-head-video">
      <FilmIcon size={15} />
      <span className="ow-tl-head-label">Video</span>
      <span className="ow-tl-head-meta">
        {count} {count === 1 ? "segment" : "segments"}
      </span>
    </div>
  );
}

/** "zoom 2.5×" written so a screen reader says it well: "zoom 2.5 times" ("no zoom" at 1). */
export function scaleWords(scale: number): string {
  if (scale <= 1 + 1e-6) return "no zoom";
  return `zoom ${Number(scale.toFixed(2))} times`;
}

export function AudioHead({ track }: { track: EditorTrack }) {
  const store = useEditorStore();
  const edit = useEditorState((s) => s.history.present.audio.find((a) => a.index === track.index));
  const unavailable = useEditorState((s) => s.unavailableTracks.includes(track.index));
  const included = edit?.included ?? true;
  const gain = edit?.gainDb ?? 0;
  const fill = ((gain - GAIN_MIN_DB) / (GAIN_MAX_DB - GAIN_MIN_DB)) * 100;
  const endGesture = () => store.dispatch({ type: "endGesture" });
  const setGain = (gainDb: number, gesture?: string) =>
    store.dispatch({ type: "setTrackGain", index: track.index, gainDb, gesture });
  // A double-click's first click already moved the thumb (a step of its own): the reset takes
  // that step back first, so the reset is one undo step from where the gain was.
  const press = useRef<{ steps: number; at: number } | null>(null);
  const resetGain = () => {
    const p = press.current;
    press.current = null;
    if (p) {
      const extra = store.getState().history.past.length - p.steps;
      for (let i = 0; i < extra; i++) store.dispatch({ type: "undo" });
    }
    setGain(0);
  };

  return (
    <div className={included ? "ow-tl-head ow-tl-head-audio" : "ow-tl-head ow-tl-head-audio is-off"}>
      <div className="ow-tl-head-row">
        <input
          type="checkbox"
          role="switch"
          className="ow-switch ow-tl-switch"
          checked={included}
          aria-label={`Include ${track.label}`}
          onChange={(e) => store.dispatch({ type: "setTrackIncluded", index: track.index, included: e.target.checked })}
        />
        <span className="ow-tl-head-label" title={track.label}>
          {track.label}
        </span>
        {unavailable && (
          <span className="ow-tl-unavailable" title="This track could not be loaded for the preview. The export still uses it.">
            unavailable in preview
          </span>
        )}
        <output className="ow-tl-db" aria-hidden="true">
          {formatDb(gain)}
        </output>
      </div>
      <input
        type="range"
        className="ow-range ow-tl-gain"
        min={GAIN_MIN_DB}
        max={GAIN_MAX_DB}
        step={0.5}
        value={gain}
        aria-label={`${track.label} volume`}
        aria-valuetext={formatDb(gain)}
        title="Double-click or Home for 0 dB"
        style={{ "--fill": `${fill}%` } as CSSProperties}
        onChange={(e) => setGain(Number(e.target.value), `gain-${track.index}`)}
        onPointerUp={endGesture}
        onKeyUp={endGesture}
        onBlur={endGesture}
        onPointerDown={() => {
          const now = performance.now();
          // The second press of a double-click keeps the first's mark.
          if (!press.current || now - press.current.at > 600) press.current = { steps: store.getState().history.past.length, at: now };
        }}
        onDoubleClick={resetGain}
        onKeyDown={(e) => {
          if (e.key !== "Home") return;
          e.preventDefault(); // not the range's own Home (−60 dB)
          setGain(0);
        }}
      />
    </div>
  );
}
