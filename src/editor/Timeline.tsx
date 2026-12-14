// The timeline: toolbar, time ruler, and the lanes (Zoom, Video, one per audio track) with a
// fixed header column, a playhead across them and a scrollbar under them.
//
//   Ruler          click or drag to scrub (snaps; Alt inverts snapping)
//   Lanes          click empty space to seek and clear the selection; drag empty space or a
//                  segment to scroll; middle-drag anywhere to scroll; double-click the Zoom
//                  lane to add a keyframe there; right-click a segment or keyframe for its menu
//   Trim handles   drag (ripple: the timeline closes up at once; the preview shows the edge)
//   Keyframes      click to select and show; drag to move in time
//   Wheel          scrolls; Ctrl+wheel zooms around the pointer
// Dragging near an edge scrolls the view; while playing the view keeps the playhead in sight.
//
// Hot path: pointer moves dispatch to the store; the renderer (timeline/renderer.ts) places
// items and draws canvases once per frame, so only the items that really changed re-render.

import { convertFileSrc } from "@tauri-apps/api/core";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent as ReactFocusEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { CheckIcon } from "../components/Icons";
import ContextMenu, { type MenuItem } from "../components/ContextMenu";
import { trackDrag, type DragEnd } from "./drag";
import { formatSpeed, formatTime } from "./format";
import { SPEED_PRESETS } from "./model/constants";
import { snapCandidates, snapTime } from "./model/snap";
import { selectPlayhead, selectTotal, VIEW_MAX_PX_PER_S, type EditorStore } from "./model/store";
import { segmentTimelineStarts, sourceToTimeline, timelineLength, timelineToSource } from "./model/timeMap";
import { useEditorState, useEditorStore } from "./model/useEditor";
import { TimelineContext, type MenuTarget, type TimelineApi } from "./timeline/context";
import { AudioHead, KeyframeItems, previewEdge, VideoHead, VideoItems, ZoomHead } from "./timeline/Lanes";
import { TimelineRenderer, type CanvasKind } from "./timeline/renderer";
import Toolbar from "./timeline/Toolbar";
import {
  clampScroll,
  edgeScrollStep,
  fitView,
  maxScroll,
  minPxPerSecond,
  ppsFromSlider,
  revealRange,
  scrollbarGeometry,
  timeAtX,
  xAtTime,
  zoomAround,
} from "./timeline/view";

/** What a drag changed, to put back on Escape. */
interface DragStart {
  playhead: number;
  scrollS: number;
}

type Drag = (
  | { kind: "scrub" }
  | {
      kind: "trim";
      id: string;
      edge: "start" | "end";
      /** Pointer time at the press. */
      t0: number;
      from: number;
      speed: number;
      /** Source times to snap the edge to (keyframes, the playhead where it was). */
      candidates: number[];
    }
  | { kind: "keyframe"; id: string; grab: number; candidates: number[] }
  | { kind: "press"; x0: number; scroll0: number; moved: boolean; onSegment: boolean }
  | { kind: "thumb"; x0: number; scroll0: number; secondsPerPx: number }
) & { start?: DragStart };

/** The history gesture a drag's edits carry (closed when it ends, dropped on Escape). */
function dragGesture(d: Drag): string | null {
  if (d.kind === "trim") return `trim-${d.id}-${d.edge}`;
  if (d.kind === "keyframe") return `kf-${d.id}`;
  return null;
}

const MOVE_SLOP_PX = 3;
const WHEEL_ZOOM = 0.0022;

export default function Timeline() {
  const store = useEditorStore();
  const tracks = useEditorState((s) => s.media.tracks);
  const renderer = useMemo(() => new TimelineRenderer(store, convertFileSrc), [store]);
  const rootRef = useRef<HTMLElement>(null);
  const viewRef = useRef<HTMLDivElement>(null);
  const mainRef = useRef<HTMLDivElement>(null);
  /** What the last press on the lanes was on (the double-click arrives at the view). */
  const pressedOn = useRef<HTMLElement | null>(null);
  const [width, setWidth] = useState(0);
  const [snapping, setSnapping] = useState(true);
  const snappingRef = useRef(snapping);
  snappingRef.current = snapping;
  const [menu, setMenu] = useState<{ target: MenuTarget; x: number; y: number } | null>(null);

  useEffect(() => {
    renderer.start();
    return () => renderer.stop();
  }, [renderer]);
  useLayoutEffect(() => {
    renderer.setRoot(rootRef.current);
    return () => renderer.setRoot(null);
  }, [renderer]);

  // ---- size: fit on the first measure; keep the view sensible on resizes ----
  useLayoutEffect(() => {
    const el = viewRef.current;
    if (!el || typeof ResizeObserver !== "function") return;
    let first = true;
    const measure = () => {
      const w = el.clientWidth;
      if (w <= 0) return;
      renderer.setWidth(w);
      setWidth(w);
      const s = store.getState();
      const total = selectTotal(s);
      if (first || s.view.pxPerSecond < minPxPerSecond(total, w) - 1e-9) {
        store.dispatch({ type: "setView", view: first ? fitView(total, w) : { pxPerSecond: minPxPerSecond(total, w) } });
      } else {
        store.dispatch({ type: "setView", view: { scrollS: clampScroll(s.view.scrollS, total, w, s.view.pxPerSecond) } });
      }
      first = false;
      renderer.flush();
    };
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    measure();
    return () => ro.disconnect();
  }, [renderer, store]);

  // ---- view helpers ----
  const widthNow = () => renderer.getWidth() || viewRef.current?.clientWidth || 0;
  const setScroll = useCallback(
    (scrollS: number) => {
      const s = store.getState();
      const w = widthNow();
      store.dispatch({ type: "setView", view: { scrollS: clampScroll(scrollS, selectTotal(s), w, s.view.pxPerSecond) } });
    },
    [store, renderer],
  );
  const zoomTo = useCallback(
    (pps: number, anchorX?: number) => {
      const s = store.getState();
      const w = widthNow();
      const playX = xAtTime(s.view, s.playhead);
      const anchor = anchorX ?? (playX >= 0 && playX <= w ? playX : w / 2);
      store.dispatch({ type: "setView", view: zoomAround(s.view, pps, anchor, selectTotal(s), w) });
    },
    [store, renderer],
  );

  // ---- wheel: scroll, Ctrl zooms around the pointer (a native listener: it must not be passive) ----
  useEffect(() => {
    const el = mainRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? widthNow() : 1;
      const s = store.getState();
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        const rect = viewRef.current?.getBoundingClientRect();
        const x = rect ? e.clientX - rect.left : 0;
        zoomTo(s.view.pxPerSecond * Math.exp(-e.deltaY * unit * WHEEL_ZOOM), x);
        return;
      }
      const delta = (Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY) * unit;
      if (delta === 0) return;
      e.preventDefault();
      setScroll(s.view.scrollS + delta / s.view.pxPerSecond);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [store, zoomTo, setScroll]);

  // ---- pointer drags ----
  const drag = useRef<Drag | null>(null);
  const last = useRef({ clientX: 0, alt: false });
  const autoScroll = useRef<number | null>(null);

  const xOf = (clientX: number) => clientX - (viewRef.current?.getBoundingClientRect().left ?? 0);

  const apply = useCallback(
    (clientX: number, alt: boolean) => {
      const d = drag.current;
      if (!d) return;
      const s = store.getState();
      const p = s.history.present;
      const view = s.view;
      const pps = view.pxPerSecond;
      const x = xOf(clientX);
      const t = timeAtX(view, x);
      const snap = snappingRef.current !== alt;
      switch (d.kind) {
        case "scrub": {
          const r = snap ? snapTime(t, snapCandidates(p, 0, { includePlayhead: false }), pps) : { t, snapped: null };
          store.dispatch({ type: "seek", t: r.t });
          renderer.setSnap(r.snapped);
          return;
        }
        case "trim": {
          let v = d.from + (t - d.t0) * d.speed;
          const r = snap ? snapTime(v, d.candidates, pps / d.speed) : { t: v, snapped: null };
          v = r.t;
          const gesture = dragGesture(d)!;
          if (d.edge === "start") store.dispatch({ type: "trimStart", id: d.id, start: v, gesture });
          else store.dispatch({ type: "trimEnd", id: d.id, end: v, gesture });
          previewEdge(store, d.id, d.edge);
          if (r.snapped === null) renderer.setSnap(null);
          else {
            const segs = store.getState().history.present.segments;
            renderer.setSnap(sourceToTimeline(segs, Math.min(r.snapped, segs.find((g) => g.id === d.id)?.end ?? r.snapped)));
          }
          return;
        }
        case "keyframe": {
          const r = snap ? snapTime(t - d.grab, d.candidates, pps) : { t: t - d.grab, snapped: null };
          const tl = Math.min(Math.max(r.t, 0), timelineLength(p.segments));
          store.dispatch({ type: "moveKeyframe", id: d.id, t: timelineToSource(p.segments, tl), gesture: dragGesture(d)! });
          store.dispatch({ type: "seek", t: tl });
          renderer.setSnap(r.snapped);
          return;
        }
        case "press": {
          if (!d.moved && Math.abs(clientX - d.x0) < MOVE_SLOP_PX) return;
          d.moved = true;
          setScroll(d.scroll0 - (clientX - d.x0) / pps);
          return;
        }
        case "thumb":
          setScroll(d.scroll0 + (clientX - d.x0) * d.secondsPerPx);
          return;
      }
    },
    [store, renderer, setScroll],
  );

  /** While a drag sits near an edge, the view scrolls and the drag follows. */
  const runAutoScroll = useCallback(() => {
    autoScroll.current = null;
    const d = drag.current;
    if (!d || d.kind === "press" || d.kind === "thumb") return;
    const w = widthNow();
    const step = edgeScrollStep(xOf(last.current.clientX), w);
    if (step === 0) return;
    const s = store.getState();
    const pps = s.view.pxPerSecond;
    // A trim may lengthen the edit: let the view run a little past the current end.
    const limit = maxScroll(selectTotal(s), w, pps) + (d.kind === "trim" ? 2 : 0);
    const scrollS = Math.min(Math.max(0, s.view.scrollS + step / pps), Math.max(limit, s.view.scrollS));
    store.dispatch({ type: "setView", view: { scrollS } });
    apply(last.current.clientX, last.current.alt);
    autoScroll.current = requestAnimationFrame(runAutoScroll);
  }, [store, apply]);

  const stopTracking = useRef<(() => void) | null>(null);
  useEffect(() => () => stopTracking.current?.(), []);

  function begin(e: ReactPointerEvent<HTMLElement>, d: Drag) {
    stopTracking.current?.();
    const s = store.getState();
    d.start = { playhead: s.playhead, scrollS: s.view.scrollS };
    drag.current = d;
    renderer.dragging = d.kind !== "press";
    last.current = { clientX: e.clientX, alt: e.altKey };
    stopTracking.current = trackDrag(e.currentTarget, e.pointerId, { move: onMove, end: onEnd });
  }

  function onMove(e: PointerEvent) {
    if (!drag.current) return;
    last.current = { clientX: e.clientX, alt: e.altKey };
    apply(e.clientX, e.altKey);
    if (autoScroll.current === null && typeof requestAnimationFrame === "function") {
      if (edgeScrollStep(xOf(e.clientX), widthNow()) !== 0) autoScroll.current = requestAnimationFrame(runAutoScroll);
    }
  }

  /** Released, lost (capture gone, window blurred, a missed release) or cancelled (Escape). */
  function onEnd(how: DragEnd, e: PointerEvent | null) {
    const d = drag.current;
    stopTracking.current = null;
    if (!d) return;
    drag.current = null;
    renderer.dragging = false;
    renderer.setSnap(null);
    if (autoScroll.current !== null) cancelAnimationFrame(autoScroll.current);
    autoScroll.current = null;
    const gesture = dragGesture(d);
    if (how === "cancel") {
      if (gesture) store.dispatch({ type: "cancelGesture", gesture });
      if (d.start) {
        store.dispatch({ type: "seek", t: d.start.playhead });
        if (d.kind === "press" || d.kind === "thumb") setScroll(d.start.scrollS);
      }
      return;
    }
    if (gesture) store.dispatch({ type: "endGesture" });
    if (how === "up" && e && d.kind === "press" && !d.moved && !d.onSegment) {
      const s = store.getState();
      store.dispatch({ type: "seek", t: timeAtX(s.view, xOf(e.clientX)) });
      store.dispatch({ type: "select", selection: { kind: "none" } });
    }
  }

  function onRulerDown(e: ReactPointerEvent<HTMLElement>) {
    if (e.button !== 0) return;
    e.preventDefault();
    begin(e, { kind: "scrub" });
    apply(e.clientX, e.altKey);
  }

  function onLanesDown(e: ReactPointerEvent<HTMLElement>) {
    pressedOn.current = e.target as HTMLElement;
    const s = store.getState();
    const p = s.history.present;
    const target = e.target as HTMLElement;
    if (e.button === 1) {
      e.preventDefault();
      begin(e, { kind: "press", x0: e.clientX, scroll0: s.view.scrollS, moved: true, onSegment: true });
      return;
    }
    if (e.button !== 0) return;
    const t = timeAtX(s.view, xOf(e.clientX));

    const handle = target.closest<HTMLElement>("[data-tl-handle]");
    if (handle) {
      const id = handle.dataset.tlFor ?? "";
      const edge = handle.dataset.tlEdge === "start" ? "start" : "end";
      const seg = p.segments.find((g) => g.id === id);
      if (!seg) return;
      store.dispatch({ type: "select", selection: { kind: "segment", id } });
      const playheadSource = timelineToSource(p.segments, s.playhead);
      begin(e, {
        kind: "trim",
        id,
        edge,
        t0: t,
        from: edge === "start" ? seg.start : seg.end,
        speed: seg.speed,
        // The playhead's spot, keyframes, and the other segments' source edges (closing a cut).
        candidates: [
          playheadSource,
          ...p.zoom.map((k) => k.t),
          ...p.segments.filter((g) => g.id !== id).flatMap((g) => [g.start, g.end]),
        ],
      });
      previewEdge(store, id, edge);
      return;
    }

    const kf = target.closest<HTMLElement>("[data-tl-kf]");
    if (kf) {
      const id = kf.dataset.tlKf ?? "";
      const k = p.zoom.find((z) => z.id === id);
      if (!k) return;
      const kt = sourceToTimeline(p.segments, k.t);
      store.dispatch({ type: "select", selection: { kind: "keyframe", id } });
      store.dispatch({ type: "seek", t: kt });
      begin(e, {
        kind: "keyframe",
        id,
        grab: t - kt,
        candidates: snapCandidates(p, s.playhead, { excludeKeyframe: id }),
      });
      return;
    }

    const seg = target.closest<HTMLElement>("[data-tl-seg]");
    if (seg) store.dispatch({ type: "select", selection: { kind: "segment", id: seg.dataset.tlSeg ?? "" } });
    begin(e, { kind: "press", x0: e.clientX, scroll0: s.view.scrollS, moved: false, onSegment: !!seg });
  }

  // On the view: a press captures the pointer there, so the browser sends the double-click to
  // the view; what was pressed tells whether it was on the Zoom lane (and not on a keyframe).
  function onLanesDoubleClick(e: ReactMouseEvent<HTMLElement>) {
    const at = pressedOn.current ?? (e.target as HTMLElement);
    if (!at.closest(".ow-tl-lane-zoom") || at.closest("[data-tl-kf]")) return;
    const s = store.getState();
    if (s.playing) return;
    const p = s.history.present;
    const t = Math.min(Math.max(timeAtX(s.view, xOf(e.clientX)), 0), timelineLength(p.segments));
    store.dispatch({ type: "seek", t });
    store.dispatch({ type: "addKeyframe", t: timelineToSource(p.segments, t) });
  }

  function onContextMenu(e: ReactMouseEvent<HTMLElement>) {
    const target = e.target as HTMLElement;
    const kf = target.closest<HTMLElement>("[data-tl-kf]");
    const seg = target.closest<HTMLElement>("[data-tl-seg], [data-tl-handle]");
    if (!kf && !seg) return;
    e.preventDefault();
    if (kf) {
      const id = kf.dataset.tlKf ?? "";
      store.dispatch({ type: "select", selection: { kind: "keyframe", id } });
      setMenu({ target: { kind: "keyframe", id }, x: e.clientX, y: e.clientY });
      return;
    }
    const id = seg!.dataset.tlSeg ?? seg!.dataset.tlFor ?? "";
    store.dispatch({ type: "select", selection: { kind: "segment", id } });
    const s = store.getState();
    setMenu({ target: { kind: "segment", id, t: timeAtX(s.view, xOf(e.clientX)) }, x: e.clientX, y: e.clientY });
  }

  // ---- keyboard focus: show the focused item (or the playhead's grip) through the view's own scroll ----
  // (The lanes are `overflow: clip`, so focus can't scroll them natively out of line with the
  // ruler; and should anything scroll them, they go straight back.)
  function onLanesFocus(e: ReactFocusEvent<HTMLElement>) {
    const el = e.target as HTMLElement;
    const s = store.getState();
    const p = s.history.present;
    const starts = segmentTimelineStarts(p.segments);
    let range: [number, number] | null = null;
    const seg = el.closest<HTMLElement>("[data-tl-seg]");
    const handle = el.closest<HTMLElement>("[data-tl-handle]");
    const kf = el.closest<HTMLElement>("[data-tl-kf]");
    if (el.matches(".ow-tl-playhead-head")) {
      range = [s.playhead, s.playhead];
    } else if (handle) {
      const i = p.segments.findIndex((g) => g.id === handle.dataset.tlFor);
      if (i >= 0) {
        const t = handle.dataset.tlEdge === "start" ? starts[i] : starts[i + 1];
        range = [t, t];
      }
    } else if (seg) {
      const i = p.segments.findIndex((g) => g.id === seg.dataset.tlSeg);
      if (i >= 0) range = [starts[i], starts[i + 1]];
    } else if (kf) {
      const k = p.zoom.find((z) => z.id === kf.dataset.tlKf);
      if (k) {
        const t = sourceToTimeline(p.segments, k.t);
        range = [t, t];
      }
    }
    if (!range) return;
    const next = revealRange(s.view, range[0], range[1], widthNow(), selectTotal(s));
    if (next !== null) {
      store.dispatch({ type: "setView", view: { scrollS: next } });
      renderer.flush();
    }
  }

  // ---- scrollbar ----
  function onTrackDown(e: ReactPointerEvent<HTMLDivElement>) {
    if (e.button !== 0) return;
    const s = store.getState();
    const track = e.currentTarget;
    const g = scrollbarGeometry(s.view, selectTotal(s), widthNow(), track.clientWidth || 1);
    const thumb = (e.target as HTMLElement).closest("[data-tl-thumb]");
    if (!thumb) {
      // A click beside the thumb pages towards it.
      const dir = e.clientX - track.getBoundingClientRect().left < g.left ? -1 : 1;
      setScroll(s.view.scrollS + dir * g.visible * 0.9);
      return;
    }
    e.preventDefault();
    begin(e, { kind: "thumb", x0: e.clientX, scroll0: s.view.scrollS, secondsPerPx: g.secondsPerPx });
  }

  // ---- context menu ----
  const api: TimelineApi = useMemo(
    () => ({ renderer, openMenu: (target, x, y) => setMenu({ target, x, y }) }),
    [renderer],
  );
  const closeMenu = useCallback(() => setMenu(null), []);

  const canvas = (key: string, spec: CanvasKind) => (el: HTMLCanvasElement | null) => renderer.registerCanvas(key, el, spec);

  return (
    <TimelineContext.Provider value={api}>
      <section ref={rootRef} className="ow-editor-timeline" aria-label="Timeline">
        <Toolbar
          snapping={snapping}
          onSnapping={setSnapping}
          width={width}
          onZoomBy={(f) => zoomTo(store.getState().view.pxPerSecond * f)}
          onFit={() => {
            const s = store.getState();
            store.dispatch({ type: "setView", view: fitView(selectTotal(s), widthNow()) });
          }}
          onSlider={(v) => {
            const s = store.getState();
            const min = Math.min(minPxPerSecond(selectTotal(s), widthNow() || 800), s.view.pxPerSecond);
            zoomTo(ppsFromSlider(v, min, VIEW_MAX_PX_PER_S));
          }}
        />
        <div className="ow-tl" style={{ "--ow-tl-tracks": tracks.length } as CSSProperties}>
          <div className="ow-tl-heads">
            <div className="ow-tl-corner" aria-hidden="true" />
            <ZoomHead />
            <VideoHead />
            {tracks.map((t) => (
              <AudioHead key={t.index} track={t} />
            ))}
          </div>
          <div ref={mainRef} className="ow-tl-main" onContextMenu={onContextMenu}>
            <div className="ow-tl-ruler" onPointerDown={onRulerDown} onFocus={onLanesFocus}>
              <canvas ref={canvas("ruler", { kind: "ruler" })} className="ow-tl-canvas" aria-hidden="true" />
              <PlayheadHead />
            </div>
            <div
              ref={viewRef}
              className="ow-tl-view"
              onPointerDown={onLanesDown}
              onDoubleClick={onLanesDoubleClick}
              onFocus={onLanesFocus}
              onScroll={(e) => {
                e.currentTarget.scrollLeft = 0;
                e.currentTarget.scrollTop = 0;
              }}
            >
              <div className="ow-tl-lane ow-tl-lane-zoom" title="Double-click to add a zoom keyframe">
                <canvas ref={canvas("zoom", { kind: "zoom" })} className="ow-tl-canvas" aria-hidden="true" />
                <div role="group" aria-label="Zoom keyframes" className="ow-tl-items">
                  <KeyframeItems />
                </div>
              </div>
              <div className="ow-tl-lane ow-tl-lane-video">
                <canvas ref={canvas("video", { kind: "video" })} className="ow-tl-canvas" aria-hidden="true" />
                <div role="group" aria-label="Video segments" className="ow-tl-items">
                  <VideoItems />
                </div>
              </div>
              {tracks.map((t) => (
                <AudioLane key={t.index} index={t.index} label={t.label} canvasRef={canvas(`audio-${t.index}`, { kind: "audio", index: t.index })} />
              ))}
              <div className="ow-tl-playhead" data-tl-playhead="" aria-hidden="true" />
              <div className="ow-tl-snap" data-tl-snap="" hidden aria-hidden="true" />
            </div>
            <div className="ow-tl-scrollbar" onPointerDown={onTrackDown}>
              <div className="ow-tl-thumb" data-tl-thumb="" />
            </div>
          </div>
        </div>
        {menu && <TimelineMenu store={store} menu={menu} onClose={closeMenu} />}
      </section>
    </TimelineContext.Provider>
  );
}

function AudioLane({ index, label, canvasRef }: { index: number; label: string; canvasRef: (el: HTMLCanvasElement | null) => void }) {
  const included = useEditorState((s) => s.history.present.audio.find((a) => a.index === index)?.included ?? true);
  return (
    <div className={included ? "ow-tl-lane ow-tl-lane-audio" : "ow-tl-lane ow-tl-lane-audio is-off"} aria-label={`${label} waveform`} role="img">
      <canvas ref={canvasRef} className="ow-tl-canvas" aria-hidden="true" />
    </div>
  );
}

/** The playhead's grip in the ruler; a slider for assistive technology (keys work everywhere). */
function PlayheadHead() {
  const playhead = useEditorState(selectPlayhead);
  const total = useEditorState(selectTotal);
  return (
    <div
      className="ow-tl-playhead-head"
      data-tl-playhead=""
      role="slider"
      tabIndex={0}
      aria-label="Playhead"
      aria-valuemin={0}
      aria-valuemax={Number(total.toFixed(2))}
      aria-valuenow={Number(playhead.toFixed(2))}
      aria-valuetext={`${formatTime(playhead)} of ${formatTime(total)}`}
    />
  );
}

function TimelineMenu({
  store,
  menu,
  onClose,
}: {
  store: EditorStore;
  menu: { target: MenuTarget; x: number; y: number };
  onClose: () => void;
}) {
  const s = store.getState();
  const p = s.history.present;
  const dispatch = store.dispatch;
  const items: MenuItem[] = [];
  const target = menu.target;
  if (target.kind === "segment") {
    const i = p.segments.findIndex((g) => g.id === target.id);
    const seg = p.segments[i];
    if (!seg) return null;
    const starts = segmentTimelineStarts(p.segments);
    const within = (t: number) => t > starts[i] + 1e-6 && t < starts[i + 1] - 1e-6;
    // From the pointer: split where it was clicked. From the keyboard: at the playhead, and only
    // when the playhead is in this segment (the item says which).
    if (target.t !== null && within(target.t)) {
      const at = target.t;
      items.push({ label: "Split here", onSelect: () => dispatch({ type: "splitAt", t: at }) });
    } else if (target.t === null && within(s.playhead)) {
      items.push({ label: "Split at playhead", onSelect: () => dispatch({ type: "splitAt", t: s.playhead }) });
    }
    for (const speed of SPEED_PRESETS) {
      items.push({
        label: `Speed ${formatSpeed(speed)}`,
        icon: <span className="ow-tl-menu-check">{seg.speed === speed ? <CheckIcon size={14} /> : null}</span>,
        onSelect: () => dispatch({ type: "setSpeed", id: seg.id, speed }),
      });
    }
    if (seg.speed !== 1) items.push({ label: "Reset speed", onSelect: () => dispatch({ type: "setSpeed", id: seg.id, speed: 1 }) });
    if (p.segments.length > 1)
      items.push({ label: "Delete segment", danger: true, onSelect: () => dispatch({ type: "deleteSegment", id: seg.id }) });
  } else {
    const k = p.zoom.find((z) => z.id === target.id);
    if (!k) return null;
    items.push({
      label: "Reset zoom",
      onSelect: () => dispatch({ type: "updateKeyframe", id: k.id, values: { scale: 1, cx: 0.5, cy: 0.5 } }),
    });
    items.push({ label: "Delete keyframe", danger: true, onSelect: () => dispatch({ type: "deleteKeyframe", id: k.id }) });
  }
  // Every item gets the check column, so the labels line up.
  const aligned = items.map((item) => (item.icon ? item : { ...item, icon: <span className="ow-tl-menu-check" /> }));
  return <ContextMenu label={target.kind === "segment" ? "Segment" : "Zoom keyframe"} items={aligned} x={menu.x} y={menu.y} onClose={onClose} />;
}

