// Where things sit on the timeline: each segment as a box (timeline start and length, with the
// source range it shows), the in-between layout while lanes re-flow after an edit, the filmstrip
// tiles of a segment and waveform sampling. Pure, so the lanes, the canvases and the tests
// share one set of numbers.

import type { EditSegment } from "../types";
import { TIME_EPS } from "../model/constants";
import type { TimelineView } from "../model/store";
import { xAtTime } from "./view";

export interface SegBox {
  id: string;
  /** Timeline start and length, seconds. */
  t0: number;
  len: number;
  /** The source range shown, seconds. */
  start: number;
  end: number;
  speed: number;
}

export function layoutSegments(segments: readonly EditSegment[]): SegBox[] {
  const out: SegBox[] = [];
  let t0 = 0;
  for (const s of segments) {
    const len = (s.end - s.start) / s.speed;
    out.push({ id: s.id, t0, len, start: s.start, end: s.end, speed: s.speed });
    t0 += len;
  }
  return out;
}

/** The timeline time of source time `s` inside `box`. */
export const boxTimeOfSource = (box: SegBox, s: number) => box.t0 + (s - box.start) / box.speed;

/** The timeline time of a keyframe at source time `s`; null when it lies in a removed range. */
export function keyframeTimelineTime(boxes: readonly SegBox[], s: number): number | null {
  let found: SegBox | null = null;
  for (const b of boxes) {
    if (b.start - TIME_EPS <= s && s <= b.end + TIME_EPS) found = b; // a cut belongs to the later box
    else if (b.start > s) break;
  }
  return found ? boxTimeOfSource(found, Math.min(Math.max(s, found.start), found.end)) : null;
}

export const easeOut = (f: number) => 1 - Math.pow(1 - f, 3);

/** The layout a fraction `f` of the way from `from` to `to` (by segment id; new ones at their place). */
export function tweenLayout(from: readonly SegBox[], to: SegBox[], f: number): SegBox[] {
  if (f >= 1) return to;
  const before = new Map(from.map((b) => [b.id, b]));
  const mix = (a: number, b: number) => a + (b - a) * f;
  return to.map((b) => {
    const a = before.get(b.id);
    if (!a) return b;
    return { ...b, t0: mix(a.t0, b.t0), len: mix(a.len, b.len), start: mix(a.start, b.start), end: mix(a.end, b.end) };
  });
}

export interface FilmstripInfo {
  intervalS: number;
  count: number;
}

export interface FilmstripSlot {
  /** Left edge in lane pixels (may start before 0: clip to the segment and the lane). */
  x: number;
  /** The filmstrip tile to show. */
  tile: number;
}

/**
 * The thumbnails of one segment: slots `slotW` wide laid from the segment's start (so they do
 * not swim while scrolling), only those visible in [0, width); each shows the tile of the
 * SOURCE time at its centre, so a slowed segment shows each picture over more width.
 */
export function filmstripSlots(
  box: SegBox,
  view: TimelineView,
  width: number,
  slotW: number,
  strip: FilmstripInfo,
): FilmstripSlot[] {
  const pps = view.pxPerSecond;
  const x0 = xAtTime(view, box.t0);
  const x1 = x0 + box.len * pps;
  const left = Math.max(x0, 0);
  const right = Math.min(x1, width);
  if (right <= left || slotW <= 0 || strip.count <= 0 || strip.intervalS <= 0) return [];
  const out: FilmstripSlot[] = [];
  const kTo = Math.ceil((right - x0) / slotW) - 1;
  for (let k = Math.floor((left - x0) / slotW); k <= kTo; k++) {
    const centre = Math.min(((k + 0.5) * slotW) / pps, box.len);
    const source = Math.min(box.start + centre * box.speed, box.end);
    const tile = Math.min(Math.max(Math.floor(source / strip.intervalS), 0), strip.count - 1);
    out.push({ x: x0 + k * slotW, tile });
  }
  return out;
}

/** Peaks are sampled this many times per second of source (design doc). */
export const PEAKS_PER_SECOND = 100;

/** The highest peak in source range [s0, s1] (at least the sample at s0). */
export function peakBetween(peaks: readonly number[], s0: number, s1: number, rate = PEAKS_PER_SECOND): number {
  const n = peaks.length;
  const i0 = Math.max(0, Math.floor(s0 * rate));
  if (i0 >= n) return 0;
  const i1 = Math.min(n, Math.max(i0 + 1, Math.ceil(s1 * rate)));
  let max = 0;
  for (let i = i0; i < i1; i++) if (peaks[i] > max) max = peaks[i];
  return max;
}

/**
 * The peaks with a max pyramid over them (each level the max of pairs of the one below), so the
 * loudest peak of any range takes a few steps however long the range: a waveform column of a
 * long clip at fit, or a fast segment, costs the same as a short one.
 */
export class PeakPyramid {
  private readonly tree: Float32Array[];

  constructor(
    peaks: readonly number[],
    private readonly rate = PEAKS_PER_SECOND,
  ) {
    const tree: Float32Array[] = [Float32Array.from(peaks)];
    while (tree[tree.length - 1].length > 1) {
      const below = tree[tree.length - 1];
      const level = new Float32Array(Math.ceil(below.length / 2));
      for (let j = 0; j < level.length; j++) {
        const a = below[2 * j];
        const b = 2 * j + 1 < below.length ? below[2 * j + 1] : 0;
        level[j] = a > b ? a : b;
      }
      tree.push(level);
    }
    this.tree = tree;
  }

  get levels(): number {
    return this.tree.length;
  }

  /** The highest peak in source range [s0, s1] (at least the sample at s0); as `peakBetween`. */
  max(s0: number, s1: number): number {
    const n = this.tree[0].length;
    let i0 = Math.max(0, Math.floor(s0 * this.rate));
    if (i0 >= n) return 0;
    let i1 = Math.min(n, Math.max(i0 + 1, Math.ceil(s1 * this.rate)));
    let m = 0;
    for (let l = 0; i0 < i1; l++) {
      const level = this.tree[l];
      if (i0 & 1) {
        if (level[i0] > m) m = level[i0];
        i0++;
      }
      if (i1 & 1) {
        i1--;
        if (level[i1] > m) m = level[i1];
      }
      i0 >>= 1;
      i1 >>= 1;
    }
    return m;
  }
}

export const dbToAmplitude = (db: number) => Math.pow(10, db / 20);

/**
 * Where to put the playhead to show a segment's edge while it is trimmed: its first frame for
 * the start, its last frame (one source frame before the end) for the end. Timeline seconds;
 * null for an unknown segment.
 */
export function edgePreviewTime(
  segments: readonly EditSegment[],
  id: string,
  edge: "start" | "end",
  fps: number,
): number | null {
  const box = layoutSegments(segments).find((b) => b.id === id);
  if (!box) return null;
  if (edge === "start") return box.t0;
  const frame = fps > 0 ? 1 / fps : 1 / 30;
  return box.t0 + Math.max(0, box.end - box.start - frame) / box.speed;
}
