// Edit operations: pure functions returning a new project. When an operation changes nothing
// (an unknown id, a value already set, a rule that forbids it) the SAME project is returned, so
// callers can tell with `===` and no undo step is recorded.

import type { AudioTrackEdit, EditProject, EditSegment, ZoomKeyframe } from "../types";
import {
  clamp,
  GAIN_MAX_DB,
  GAIN_MIN_DB,
  KEYFRAME_MIN_GAP_S,
  MIN_SEGMENT_S,
  SCALE_MAX,
  SCALE_MIN,
  GAIN_STEP_DB,
  roundTo,
  SPEED_MAX,
  SPEED_MIN,
  SPEED_STEP,
  ZOOM_STEP,
} from "./constants";
import { isUnchanged, newId } from "./project";
import { segmentIndexAtTimeline, timelineToSource } from "./timeMap";
import { clampView, zoomAt, type ZoomView } from "./zoom";

const roundView = (v: ZoomView): ZoomView => ({
  scale: roundTo(v.scale, ZOOM_STEP),
  cx: roundTo(v.cx, ZOOM_STEP),
  cy: roundTo(v.cy, ZOOM_STEP),
});

function replaceSegment(p: EditProject, i: number, next: EditSegment): EditProject {
  const old = p.segments[i];
  if (old.start === next.start && old.end === next.end && old.speed === next.speed) return p;
  const segments = p.segments.slice();
  segments[i] = next;
  return { ...p, segments };
}

const segmentIndex = (p: EditProject, id: string) => p.segments.findIndex((s) => s.id === id);

/**
 * Splits the segment under timeline time `t` in two at that point (same speed; the left part
 * keeps the id). Nothing happens within the minimum length of either edge.
 */
export function splitAt(p: EditProject, t: number, id: string = newId("s")): EditProject {
  if (p.segments.length === 0) return p;
  const i = segmentIndexAtTimeline(p.segments, t);
  const seg = p.segments[i];
  const at = timelineToSource(p.segments, t);
  if (at - seg.start < MIN_SEGMENT_S || seg.end - at < MIN_SEGMENT_S) return p;
  const segments = p.segments.slice();
  segments.splice(i, 1, { ...seg, end: at }, { id, start: at, end: seg.end, speed: seg.speed });
  return { ...p, segments };
}

/** Removes a segment; the timeline closes the gap. Never the last one. */
export function deleteSegment(p: EditProject, id: string): EditProject {
  const i = segmentIndex(p, id);
  if (i < 0 || p.segments.length <= 1) return p;
  return { ...p, segments: p.segments.filter((s) => s.id !== id) };
}

/** Moves a segment's start (source time), clamped to the previous segment, 0 and the minimum length. */
export function trimStart(p: EditProject, id: string, start: number): EditProject {
  const i = segmentIndex(p, id);
  if (i < 0) return p;
  const seg = p.segments[i];
  const lo = i > 0 ? p.segments[i - 1].end : 0;
  const hi = seg.end - MIN_SEGMENT_S;
  return replaceSegment(p, i, { ...seg, start: clamp(start, lo, Math.max(lo, hi)) });
}

/** Moves a segment's end (source time), clamped to the next segment, the clip's end and the minimum length. */
export function trimEnd(p: EditProject, id: string, end: number, durationS: number): EditProject {
  const i = segmentIndex(p, id);
  if (i < 0) return p;
  const seg = p.segments[i];
  const hi = i < p.segments.length - 1 ? p.segments[i + 1].start : durationS;
  const lo = seg.start + MIN_SEGMENT_S;
  return replaceSegment(p, i, { ...seg, end: clamp(end, Math.min(lo, hi), hi) });
}

/** Sets a segment's speed, clamped to 0.25..4. */
export function setSegmentSpeed(p: EditProject, id: string, speed: number): EditProject {
  const i = segmentIndex(p, id);
  if (i < 0 || !Number.isFinite(speed)) return p;
  return replaceSegment(p, i, { ...p.segments[i], speed: clamp(roundTo(speed, SPEED_STEP), SPEED_MIN, SPEED_MAX) });
}

const keyframeIndex = (p: EditProject, id: string) => p.zoom.findIndex((k) => k.id === id);

/** The keyframe at (about) source time `t`, if any. */
export function keyframeNear(p: EditProject, t: number): ZoomKeyframe | undefined {
  return p.zoom.find((k) => Math.abs(k.t - t) < KEYFRAME_MIN_GAP_S);
}

/**
 * Adds a zoom keyframe at source time `t`, by default holding the view already shown there (so
 * adding one changes nothing on screen). Kept in time order. Nothing happens when a keyframe
 * already sits at that moment.
 */
export function addKeyframe(
  p: EditProject,
  t: number,
  values: Partial<ZoomView> | undefined,
  id: string = newId("k"),
): EditProject {
  if (!Number.isFinite(t) || keyframeNear(p, t)) return p;
  const view = roundView(clampView({ ...zoomAt(p.zoom, t), ...values }));
  const zoom = [...p.zoom, { id, t, ...view }].sort((a, b) => a.t - b.t);
  return { ...p, zoom };
}

/** Moves a keyframe in source time, clamped between its neighbours (so the order holds) and to the clip. */
export function moveKeyframe(p: EditProject, id: string, t: number, durationS: number): EditProject {
  const i = keyframeIndex(p, id);
  if (i < 0 || !Number.isFinite(t)) return p;
  const lo = i > 0 ? p.zoom[i - 1].t + KEYFRAME_MIN_GAP_S : 0;
  const hi = i < p.zoom.length - 1 ? p.zoom[i + 1].t - KEYFRAME_MIN_GAP_S : durationS;
  const next = clamp(t, lo, Math.max(lo, hi));
  if (next === p.zoom[i].t) return p;
  const zoom = p.zoom.slice();
  zoom[i] = { ...zoom[i], t: next };
  return { ...p, zoom };
}

/** Sets a keyframe's scale and/or centre, clamped so its view stays inside the frame. */
export function updateKeyframe(p: EditProject, id: string, values: Partial<ZoomView>): EditProject {
  const i = keyframeIndex(p, id);
  if (i < 0) return p;
  const old = p.zoom[i];
  const view = roundView(
    clampView({
      scale: clamp(values.scale ?? old.scale, SCALE_MIN, SCALE_MAX),
      cx: values.cx ?? old.cx,
      cy: values.cy ?? old.cy,
    }),
  );
  if (view.scale === old.scale && view.cx === old.cx && view.cy === old.cy) return p;
  const zoom = p.zoom.slice();
  zoom[i] = { ...old, ...view };
  return { ...p, zoom };
}

export function deleteKeyframe(p: EditProject, id: string): EditProject {
  if (keyframeIndex(p, id) < 0) return p;
  return { ...p, zoom: p.zoom.filter((k) => k.id !== id) };
}

function replaceTrack(p: EditProject, index: number, change: Partial<AudioTrackEdit>): EditProject {
  const i = p.audio.findIndex((a) => a.index === index);
  if (i < 0) return p;
  const next = { ...p.audio[i], ...change };
  if (next.included === p.audio[i].included && next.gainDb === p.audio[i].gainDb) return p;
  const audio = p.audio.slice();
  audio[i] = next;
  return { ...p, audio };
}

export function setTrackIncluded(p: EditProject, index: number, included: boolean): EditProject {
  return replaceTrack(p, index, { included });
}

/** Sets a track's gain, clamped to -60..12 dB. */
export function setTrackGain(p: EditProject, index: number, gainDb: number): EditProject {
  if (!Number.isFinite(gainDb)) return p;
  return replaceTrack(p, index, { gainDb: clamp(roundTo(gainDb, GAIN_STEP_DB), GAIN_MIN_DB, GAIN_MAX_DB) });
}

/** Back to the unchanged project (the same tracks). */
export function resetProject(p: EditProject, durationS: number): EditProject {
  if (isUnchanged(p, durationS)) return p;
  return {
    version: 1,
    clipId: p.clipId,
    segments: [{ id: newId("s"), start: 0, end: durationS, speed: 1 }],
    zoom: [],
    audio: p.audio.map((a) => ({ index: a.index, included: true, gainDb: 0 })),
  };
}
