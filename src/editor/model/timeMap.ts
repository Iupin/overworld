// Source time <-> timeline time (design doc rules; identical in Rust).
//
// Timeline time of a source time: the sum over earlier segments of (end - start) / speed, plus
// the offset inside its own segment divided by that segment's speed. Segments are half-open
// [start, end): a source time exactly at a cut belongs to the later segment's start; the end of
// a segment with no segment starting there still belongs to it. A source time in a removed
// range (or before the first segment) maps to the timeline time of the next kept segment's
// start; after the last segment, to the total length.

import type { EditSegment } from "../types";
import { TIME_EPS } from "./constants";

/** What the maths needs of a segment (vectors carry no ids). */
export type SegmentSpan = Pick<EditSegment, "start" | "end" | "speed">;

export const segmentLength = (s: SegmentSpan) => (s.end - s.start) / s.speed;

export function timelineLength(segments: readonly SegmentSpan[]): number {
  let total = 0;
  for (const s of segments) total += segmentLength(s);
  return total;
}

/** Each segment's timeline start, then the total length (n + 1 values). */
export function segmentTimelineStarts(segments: readonly SegmentSpan[]): number[] {
  const starts = [0];
  let at = 0;
  for (const s of segments) {
    at += segmentLength(s);
    starts.push(at);
  }
  return starts;
}

/** The segment a timeline time is in (a boundary belongs to the later one), clamped to the timeline. */
export function segmentIndexAtTimeline(segments: readonly SegmentSpan[], t: number): number {
  const starts = segmentTimelineStarts(segments);
  let index = 0;
  for (let i = 1; i < segments.length; i++) {
    if (starts[i] <= t + TIME_EPS) index = i;
    else break;
  }
  return index;
}

/** The last segment starting at or before `s` (with float tolerance); -1 when none does. */
function lastStartingBy(segments: readonly SegmentSpan[], s: number): number {
  let index = -1;
  for (let i = 0; i < segments.length; i++) {
    if (segments[i].start <= s + TIME_EPS) index = i;
    else break;
  }
  return index;
}

/** The segment a source time is in; -1 in a removed range or outside the kept ranges. */
export function segmentIndexAtSource(segments: readonly SegmentSpan[], s: number): number {
  const i = lastStartingBy(segments, s);
  if (i < 0) return -1;
  return s <= segments[i].end + TIME_EPS ? i : -1;
}

export function sourceToTimeline(segments: readonly SegmentSpan[], s: number): number {
  const starts = segmentTimelineStarts(segments);
  const i = lastStartingBy(segments, s);
  if (i < 0) return 0;
  const seg = segments[i];
  if (s > seg.end + TIME_EPS) return starts[i + 1]; // a removed range: the next kept start
  const offset = Math.min(Math.max(s - seg.start, 0), seg.end - seg.start);
  return starts[i] + offset / seg.speed;
}

export function timelineToSource(segments: readonly SegmentSpan[], t: number): number {
  if (segments.length === 0) return 0;
  const starts = segmentTimelineStarts(segments);
  const i = segmentIndexAtTimeline(segments, t);
  const seg = segments[i];
  const offset = Math.min(Math.max(t - starts[i], 0), segmentLength(seg));
  return seg.start + offset * seg.speed;
}

/** The timeline time of a source time inside segment `i` (no lookup; for the preview engine). */
export function sourceToTimelineIn(segments: readonly SegmentSpan[], i: number, s: number): number {
  const starts = segmentTimelineStarts(segments);
  const seg = segments[i];
  const offset = Math.min(Math.max(s - seg.start, 0), seg.end - seg.start);
  return starts[i] + offset / seg.speed;
}
