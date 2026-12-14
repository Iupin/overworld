// Test vectors for the shared edit maths, in the same shape as the backend's
// src-tauri/src/editor/testdata/edit-vectors.json, so both sides can check one another.

import type { SegmentSpan } from "./timeMap";
import type { KeyframeValues } from "./zoom";

type MappingVector = { segments: SegmentSpan[]; sourceT: number; timelineT: number };

export interface EditVectors {
  /** Hold both ways: source -> timeline and timeline -> source. */
  mapping: MappingVector[];
  /** One way only (gaps, outside the result): backend file only. */
  sourceToTimeline?: MappingVector[];
  timelineToSource?: MappingVector[];
  zoom: { keyframes: KeyframeValues[]; t: number; scale: number; cx: number; cy: number }[];
  length: { segments: SegmentSpan[]; total: number }[];
  /** The backend's "nothing to export" rule: backend file only. */
  unchanged?: {
    name: string;
    segments: (SegmentSpan & { id: string })[];
    zoom: (KeyframeValues & { id: string })[];
    audio: { index: number; included: boolean; gainDb: number }[];
    durationS: number;
    unchanged: boolean;
  }[];
}

const s = (start: number, end: number, speed = 1): SegmentSpan => ({ start, end, speed });
const k = (t: number, scale: number, cx: number, cy: number): KeyframeValues => ({ t, scale, cx, cy });

const CUT = [s(0, 4), s(4, 6, 2), s(10, 12, 0.5)];

export const OWN_VECTORS: EditVectors = {
  mapping: [
    { segments: [s(0, 30)], sourceT: 12.5, timelineT: 12.5 },
    { segments: CUT, sourceT: 0, timelineT: 0 },
    { segments: CUT, sourceT: 4, timelineT: 4 }, // at a cut: the later segment's start
    { segments: CUT, sourceT: 5, timelineT: 4.5 },
    { segments: CUT, sourceT: 6, timelineT: 5 },
    { segments: CUT, sourceT: 8, timelineT: 5 }, // removed range: the next kept segment's start
    { segments: CUT, sourceT: 11, timelineT: 7 },
    { segments: CUT, sourceT: 12, timelineT: 9 },
    { segments: [s(2, 3, 4), s(5, 9, 0.25)], sourceT: 6, timelineT: 4.25 },
  ],
  zoom: [
    { keyframes: [], t: 3, scale: 1, cx: 0.5, cy: 0.5 },
    { keyframes: [k(2, 2, 0.5, 0.5)], t: 0, scale: 2, cx: 0.5, cy: 0.5 }, // before the first
    { keyframes: [k(2, 1, 0.5, 0.5), k(4, 3, 0.5, 0.5)], t: 3, scale: 2, cx: 0.5, cy: 0.5 },
    { keyframes: [k(2, 1, 0.5, 0.5), k(4, 3, 0.7, 0.3)], t: 9, scale: 3, cx: 0.7, cy: 0.3 }, // after the last
    // Clamped after interpolation: scale 2 shows half the frame, so the centre stays in 0.25..0.75.
    { keyframes: [k(0, 2, 0.1, 0.9), k(10, 2, 0.1, 0.9)], t: 5, scale: 2, cx: 0.25, cy: 0.75 },
    { keyframes: [k(0, 1, 0, 0), k(10, 4, 1, 1)], t: 5, scale: 2.5, cx: 0.5, cy: 0.5 },
    // Two keyframes at one time: the later applies from that time on (the earlier only before).
    { keyframes: [k(2, 1, 0.5, 0.5), k(2, 3, 0.5, 0.5), k(6, 1, 0.5, 0.5)], t: 2, scale: 3, cx: 0.5, cy: 0.5 },
    { keyframes: [k(2, 1, 0.5, 0.5), k(2, 3, 0.5, 0.5), k(6, 1, 0.5, 0.5)], t: 4, scale: 2, cx: 0.5, cy: 0.5 },
  ],
  length: [
    { segments: [s(0, 30)], total: 30 },
    { segments: CUT, total: 9 },
    { segments: [s(0, 1, 4), s(1, 2, 0.25)], total: 4.25 },
  ],
};
