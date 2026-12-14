// The inspector at the right of the preview: what is selected, and its controls.
//   Segment   speed presets and a slider, source in/out, resulting length, Split, Delete
//   Keyframe  scale slider, position (a mini-map of the frame with the view as a draggable
//             rectangle, and X/Y sliders), Reset, Delete
//   Nothing   the clip's facts: resolution, frame rate, original and edited length, tracks
// Slider drags are one undo step each (gesture, closed on release).

import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useLayoutEffect, useRef, type CSSProperties, type PointerEvent as ReactPointerEvent } from "react";
import { trackDrag } from "./drag";
import { TrashIcon } from "../components/Icons";
import { formatSpeed, formatTime } from "./format";
import { ScissorsIcon } from "./icons";
import { SCALE_MAX, SCALE_MIN, SPEED_MAX, SPEED_MIN, SPEED_PRESETS } from "./model/constants";
import { selectSelection, selectSplitBlock, selectTotal, type EditorClipInfo } from "./model/store";
import { segmentLength, segmentTimelineStarts } from "./model/timeMap";
import { useEditorState, useEditorStore } from "./model/useEditor";
import { clampView } from "./model/zoom";
import type { EditorFilmstrip, ZoomKeyframe } from "./types";

const fillOf = (v: number, min: number, max: number) => ({ "--fill": `${((v - min) / (max - min)) * 100}%` }) as CSSProperties;

export default function Inspector({ media }: { media: EditorClipInfo }) {
  const selection = useEditorState(selectSelection);
  const box = useScrollCue();
  return (
    <aside ref={box} className="ow-editor-inspector" aria-label="Inspector">
      {selection.kind === "segment" ? (
        <SegmentPanel id={selection.id} />
      ) : selection.kind === "keyframe" ? (
        <KeyframePanel id={selection.id} media={media} />
      ) : (
        <ClipPanel media={media} />
      )}
    </aside>
  );
}

/**
 * Marks a scrolling box with `data-more-above` / `data-more-below` while there is more to see
 * that way (the CSS fades that edge), so a short window shows the inspector goes on.
 */
function useScrollCue() {
  const ref = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const update = () => {
      el.toggleAttribute("data-more-above", el.scrollTop > 1);
      el.toggleAttribute("data-more-below", el.scrollTop + el.clientHeight < el.scrollHeight - 1);
    };
    update();
    el.addEventListener("scroll", update, { passive: true });
    const ro = typeof ResizeObserver === "function" ? new ResizeObserver(update) : null;
    ro?.observe(el);
    const mo = typeof MutationObserver === "function" ? new MutationObserver(update) : null;
    mo?.observe(el, { childList: true, subtree: true });
    return () => {
      el.removeEventListener("scroll", update);
      ro?.disconnect();
      mo?.disconnect();
    };
  }, []);
  return ref;
}

function useEndGesture() {
  const store = useEditorStore();
  return () => store.dispatch({ type: "endGesture" });
}

// ---- segment ----

function SegmentPanel({ id }: { id: string }) {
  const store = useEditorStore();
  const segments = useEditorState((s) => s.history.present.segments);
  const splitBlock = useEditorState(selectSplitBlock);
  const endGesture = useEndGesture();
  const index = segments.findIndex((s) => s.id === id);
  const seg = segments[index];
  if (!seg) return null;
  const starts = segmentTimelineStarts(segments);
  const setSpeed = (speed: number, gesture?: string) => store.dispatch({ type: "setSpeed", id, speed, gesture });

  return (
    <section className="ow-panel ow-insp" aria-label="Segment">
      <span className="ow-panel-title" aria-hidden="true">
        Segment {index + 1} of {segments.length}
      </span>

      <div className="ow-insp-field">
        <div className="ow-insp-label">
          <span id="ow-insp-speed">Speed</span>
          <output className="ow-insp-value">{formatSpeed(seg.speed)}</output>
        </div>
        <div className="ow-editor-speeds" role="group" aria-label="Speed presets">
          {SPEED_PRESETS.map((speed) => (
            <button
              key={speed}
              type="button"
              className="ow-button ow-button-small"
              aria-pressed={Math.abs(seg.speed - speed) < 1e-9}
              onClick={() => setSpeed(speed)}
            >
              {formatSpeed(speed)}
            </button>
          ))}
        </div>
        <input
          type="range"
          className="ow-range ow-insp-range"
          min={SPEED_MIN}
          max={SPEED_MAX}
          step={0.05}
          value={seg.speed}
          aria-labelledby="ow-insp-speed"
          aria-valuetext={formatSpeed(seg.speed)}
          style={fillOf(seg.speed, SPEED_MIN, SPEED_MAX)}
          onChange={(e) => setSpeed(Number(e.target.value), `insp-speed-${id}`)}
          onPointerUp={endGesture}
          onKeyUp={endGesture}
          onBlur={endGesture}
        />
      </div>

      <dl className="ow-facts-compact ow-insp-facts">
        <dt>Source in</dt>
        <dd>{formatTime(seg.start)}</dd>
        <dt>Source out</dt>
        <dd>{formatTime(seg.end)}</dd>
        <dt>Source length</dt>
        <dd>{formatTime(seg.end - seg.start)}</dd>
        <dt>On the timeline</dt>
        <dd>
          {formatTime(segmentLength(seg))}
          <span className="ow-editor-was"> at {formatTime(starts[index])}</span>
        </dd>
      </dl>

      <div className="ow-insp-actions">
        <button
          type="button"
          className="ow-button ow-button-small"
          disabled={splitBlock !== null}
          aria-describedby={splitBlock ? "ow-insp-split-why" : undefined}
          onClick={() => store.dispatch({ type: "split" })}
        >
          <ScissorsIcon size={14} />
          Split at playhead
        </button>
        <button
          type="button"
          className="ow-button ow-button-small ow-button-danger"
          disabled={segments.length <= 1}
          title={segments.length <= 1 ? "The last segment can't be deleted" : undefined}
          onClick={() => store.dispatch({ type: "deleteSegment", id })}
        >
          <TrashIcon size={14} />
          Delete
        </button>
      </div>
      {splitBlock && (
        <p id="ow-insp-split-why" className="ow-panel-note">
          {splitBlock}
        </p>
      )}
    </section>
  );
}

// ---- keyframe ----

function KeyframePanel({ id, media }: { id: string; media: EditorClipInfo }) {
  const store = useEditorStore();
  const zoom = useEditorState((s) => s.history.present.zoom);
  const endGesture = useEndGesture();
  const index = zoom.findIndex((k) => k.id === id);
  const k = zoom[index];
  if (!k) return null;
  const update = (values: Partial<Pick<ZoomKeyframe, "scale" | "cx" | "cy">>, gesture?: string) =>
    store.dispatch({ type: "updateKeyframe", id, values, gesture });
  const view = clampView(k);
  const half = 0.5 / view.scale;

  return (
    <section className="ow-panel ow-insp" aria-label="Zoom keyframe">
      <span className="ow-panel-title" aria-hidden="true">
        Zoom keyframe {index + 1} of {zoom.length}
      </span>
      <p className="ow-insp-at">At {formatTime(k.t)} of the clip</p>

      <MiniMap
        keyframe={k}
        media={media}
        onChange={(cx, cy) => update({ cx, cy }, `insp-pos-${id}`)}
        onEnd={endGesture}
        onCancel={() => store.dispatch({ type: "cancelGesture", gesture: `insp-pos-${id}` })}
      />

      <div className="ow-insp-field">
        <div className="ow-insp-label">
          <span id="ow-insp-scale">Scale</span>
          <output className="ow-insp-value">{formatSpeed(view.scale)}</output>
        </div>
        <input
          type="range"
          className="ow-range ow-insp-range"
          min={SCALE_MIN}
          max={SCALE_MAX}
          step={0.05}
          value={view.scale}
          aria-labelledby="ow-insp-scale"
          aria-valuetext={formatSpeed(view.scale)}
          style={fillOf(view.scale, SCALE_MIN, SCALE_MAX)}
          onChange={(e) => update({ scale: Number(e.target.value) }, `insp-scale-${id}`)}
          onPointerUp={endGesture}
          onKeyUp={endGesture}
          onBlur={endGesture}
        />
      </div>
      {(["cx", "cy"] as const).map((axis) => (
        <div className="ow-insp-field ow-insp-field-row" key={axis}>
          <span id={`ow-insp-${axis}`} className="ow-insp-axis">
            {axis === "cx" ? "X" : "Y"}
          </span>
          <input
            type="range"
            className="ow-range ow-insp-range"
            min={0}
            max={100}
            step={0.5}
            value={Math.round(view[axis] * 1000) / 10}
            disabled={view.scale <= 1}
            aria-labelledby={`ow-insp-${axis}`}
            aria-valuetext={`${Math.round(view[axis] * 100)}%`}
            style={fillOf(view[axis], 0, 1)}
            onChange={(e) => {
              const v = Math.min(Math.max(Number(e.target.value) / 100, half), 1 - half);
              update({ [axis]: v }, `insp-${axis}-${id}`);
            }}
            onPointerUp={endGesture}
            onKeyUp={endGesture}
            onBlur={endGesture}
          />
          <output className="ow-insp-value">{Math.round(view[axis] * 100)}%</output>
        </div>
      ))}
      {view.scale <= 1 && <p className="ow-panel-note">Raise the scale to move the view; or drag and use the wheel in the preview.</p>}

      <div className="ow-insp-actions">
        <button type="button" className="ow-button ow-button-small" onClick={() => update({ scale: 1, cx: 0.5, cy: 0.5 })}>
          Reset
        </button>
        <button
          type="button"
          className="ow-button ow-button-small ow-button-danger"
          onClick={() => store.dispatch({ type: "deleteKeyframe", id })}
        >
          <TrashIcon size={14} />
          Delete
        </button>
      </div>
    </section>
  );
}

/** The frame in small, with the keyframe's view as a rectangle to drag. */
function MiniMap({
  keyframe,
  media,
  onChange,
  onEnd,
  onCancel,
}: {
  keyframe: ZoomKeyframe;
  media: EditorClipInfo;
  onChange: (cx: number, cy: number) => void;
  onEnd: () => void;
  /** Escape during a drag: put the view back. */
  onCancel: () => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const grab = useRef<{ dx: number; dy: number } | null>(null);
  const stopTracking = useRef<(() => void) | null>(null);
  const view = clampView(keyframe);
  const size = 1 / view.scale;
  const ratio = media.width > 0 && media.height > 0 ? media.width / media.height : 16 / 9;
  const ends = useRef({ onEnd, onCancel });
  ends.current = { onEnd, onCancel };
  useEffect(
    () => () => {
      // Gone mid-drag: close the gesture rather than leave it open.
      if (stopTracking.current) {
        stopTracking.current();
        ends.current.onEnd();
      }
    },
    [],
  );

  const point = (e: { clientX: number; clientY: number }) => {
    const r = box.current?.getBoundingClientRect();
    if (!r || r.width <= 0 || r.height <= 0) return null;
    return { x: (e.clientX - r.left) / r.width, y: (e.clientY - r.top) / r.height };
  };
  function onDown(e: ReactPointerEvent<HTMLDivElement>) {
    if (e.button !== 0 || view.scale <= 1) return;
    const p = point(e);
    if (!p) return;
    const inside = Math.abs(p.x - view.cx) <= size / 2 && Math.abs(p.y - view.cy) <= size / 2;
    const g = inside ? { dx: p.x - view.cx, dy: p.y - view.cy } : { dx: 0, dy: 0 };
    grab.current = g;
    stopTracking.current?.();
    stopTracking.current = trackDrag(e.currentTarget, e.pointerId, {
      move: (ev) => {
        const q = point(ev);
        if (q) onChange(q.x - g.dx, q.y - g.dy);
      },
      end: (how) => {
        grab.current = null;
        stopTracking.current = null;
        if (how === "cancel") ends.current.onCancel();
        else ends.current.onEnd();
      },
    });
    if (!inside) onChange(p.x, p.y);
  }

  return (
    <div
      ref={box}
      className={view.scale > 1 ? "ow-insp-map" : "ow-insp-map is-full"}
      style={{ aspectRatio: String(ratio), ...thumbnailStyle(media.filmstrip, keyframe.t) }}
      aria-hidden="true"
      onPointerDown={onDown}
    >
      <div
        className="ow-insp-map-view"
        style={{
          left: `${(view.cx - size / 2) * 100}%`,
          top: `${(view.cy - size / 2) * 100}%`,
          width: `${size * 100}%`,
          height: `${size * 100}%`,
        }}
      />
    </div>
  );
}

/** The filmstrip tile at source time `t` as a CSS background, when there is a filmstrip. */
function thumbnailStyle(strip: EditorFilmstrip | null, t: number): CSSProperties {
  if (!strip || strip.count <= 0 || strip.columns <= 0) return {};
  const tile = Math.min(Math.max(Math.floor(t / strip.intervalS), 0), strip.count - 1);
  const col = tile % strip.columns;
  const row = Math.floor(tile / strip.columns);
  return {
    backgroundImage: `url("${convertFileSrc(strip.path)}")`,
    backgroundSize: `${strip.columns * 100}% ${strip.rows * 100}%`,
    backgroundPosition: `${strip.columns > 1 ? (col / (strip.columns - 1)) * 100 : 0}% ${strip.rows > 1 ? (row / (strip.rows - 1)) * 100 : 0}%`,
  };
}

// ---- nothing selected ----

function ClipPanel({ media }: { media: EditorClipInfo }) {
  const total = useEditorState(selectTotal);
  const segments = useEditorState((s) => s.history.present.segments.length);
  const keyframes = useEditorState((s) => s.history.present.zoom.length);
  const audio = useEditorState((s) => s.history.present.audio);
  const included = media.tracks.filter((t) => audio.find((a) => a.index === t.index)?.included ?? true);

  return (
    <section className="ow-panel ow-insp" aria-label="Clip">
      <span className="ow-panel-title" aria-hidden="true">
        Clip
      </span>
      <dl className="ow-facts-compact ow-insp-facts">
        <dt>Resolution</dt>
        <dd>
          {media.width}×{media.height}
        </dd>
        <dt>Frame rate</dt>
        <dd>{Number(media.fps.toFixed(2))} fps</dd>
        <dt>Original length</dt>
        <dd>{formatTime(media.durationS)}</dd>
        <dt>Edited length</dt>
        <dd>{formatTime(total)}</dd>
        <dt>Segments</dt>
        <dd>
          {segments}
          {keyframes > 0 && <span className="ow-editor-was"> · {keyframes} zoom {keyframes === 1 ? "keyframe" : "keyframes"}</span>}
        </dd>
        <dt>Audio</dt>
        <dd>
          {media.tracks.length === 0
            ? "None"
            : included.length === 0
              ? "All tracks left out"
              : `${included.map((t) => t.label).join(", ")}${included.length < media.tracks.length ? ` (${media.tracks.length - included.length} left out)` : ""}`}
        </dd>
      </dl>
      <p className="ow-panel-note">Select a segment or a zoom keyframe in the timeline to change it.</p>
    </section>
  );
}
