// Snapping on the timeline: to the playhead, segment edges and (visible) zoom keyframes, within
// a pixel distance at the current zoom. Times are timeline seconds. Hold Alt to skip snapping
// (the caller decides; this only computes).

import type { EditProject } from "../types";
import { segmentIndexAtSource, segmentTimelineStarts, sourceToTimeline } from "./timeMap";

export const SNAP_THRESHOLD_PX = 8;

export interface SnapResult {
  /** The time to use: the candidate snapped to, or the input. */
  t: number;
  /** The candidate snapped to; null when none was close enough. */
  snapped: number | null;
}

/** The nearest candidate within `thresholdPx` (at `pxPerSecond`), else `t` itself. */
export function snapTime(
  t: number,
  candidates: readonly number[],
  pxPerSecond: number,
  thresholdPx: number = SNAP_THRESHOLD_PX,
): SnapResult {
  const limit = pxPerSecond > 0 ? thresholdPx / pxPerSecond : 0;
  let best: number | null = null;
  let bestDistance = Infinity;
  for (const c of candidates) {
    const d = Math.abs(c - t);
    if (d <= limit && d < bestDistance) {
      best = c;
      bestDistance = d;
    }
  }
  return best === null ? { t, snapped: null } : { t: best, snapped: best };
}

export interface SnapOptions {
  /** Leave out the edges of this segment (the one being trimmed). */
  excludeSegment?: string;
  /** Leave out this keyframe (the one being dragged). */
  excludeKeyframe?: string;
  /** Offer the playhead (default true; off while dragging the playhead itself). */
  includePlayhead?: boolean;
}

/** Snap points in timeline time, ascending and without duplicates. */
export function snapCandidates(p: EditProject, playhead: number, options: SnapOptions = {}): number[] {
  const out: number[] = [];
  if (options.includePlayhead !== false) out.push(playhead);
  const starts = segmentTimelineStarts(p.segments);
  p.segments.forEach((s, i) => {
    if (s.id === options.excludeSegment) return;
    out.push(starts[i], starts[i + 1]);
  });
  for (const k of p.zoom) {
    if (k.id === options.excludeKeyframe || segmentIndexAtSource(p.segments, k.t) < 0) continue;
    out.push(sourceToTimeline(p.segments, k.t));
  }
  out.sort((a, b) => a - b);
  return out.filter((v, i) => i === 0 || Math.abs(v - out[i - 1]) > 1e-9);
}
