import { describe, expect, it } from "vitest";
import type { EditSegment } from "../types";
import {
  segmentIndexAtSource,
  segmentIndexAtTimeline,
  segmentTimelineStarts,
  sourceToTimeline,
  timelineLength,
  timelineToSource,
} from "./timeMap";
import { OWN_VECTORS } from "./vectors";

const seg = (id: string, start: number, end: number, speed = 1): EditSegment => ({ id, start, end, speed });

// 0..4 at 1x (4 s), 4..6 at 2x (1 s), gap 6..10, 10..12 at 0.5x (4 s): 9 s in all.
const CUT = [seg("a", 0, 4), seg("b", 4, 6, 2), seg("c", 10, 12, 0.5)];

describe("timeline length", () => {
  it("is the sum of each segment's length divided by its speed", () => {
    expect(timelineLength(CUT)).toBeCloseTo(9, 12);
    expect(timelineLength([seg("a", 0, 30)])).toBe(30);
    expect(timelineLength([])).toBe(0);
  });

  it("gives every segment's timeline start, ending with the total", () => {
    const starts = segmentTimelineStarts(CUT);
    expect(starts).toHaveLength(4);
    expect(starts[0]).toBe(0);
    expect(starts[1]).toBeCloseTo(4, 12);
    expect(starts[2]).toBeCloseTo(5, 12);
    expect(starts[3]).toBeCloseTo(9, 12);
  });
});

describe("source to timeline", () => {
  it("adds earlier segments and divides the offset by the segment's speed", () => {
    expect(sourceToTimeline(CUT, 0)).toBe(0);
    expect(sourceToTimeline(CUT, 2)).toBeCloseTo(2, 12);
    expect(sourceToTimeline(CUT, 5)).toBeCloseTo(4.5, 12);
    expect(sourceToTimeline(CUT, 11)).toBeCloseTo(7, 12);
    expect(sourceToTimeline(CUT, 12)).toBeCloseTo(9, 12);
  });

  it("puts a source time exactly at a cut at the later segment's start", () => {
    expect(sourceToTimeline(CUT, 4)).toBeCloseTo(4, 12);
    expect(segmentIndexAtSource(CUT, 4)).toBe(1);
  });

  it("maps a removed range to the start of the next kept segment", () => {
    expect(sourceToTimeline(CUT, 6)).toBeCloseTo(5, 12);
    expect(sourceToTimeline(CUT, 8)).toBeCloseTo(5, 12);
    expect(segmentIndexAtSource(CUT, 8)).toBe(-1);
    expect(sourceToTimeline([seg("a", 3, 5)], 1)).toBe(0);
    expect(sourceToTimeline(CUT, 20)).toBeCloseTo(9, 12);
  });

  it("counts the end of a segment with no follower as that segment's", () => {
    expect(segmentIndexAtSource(CUT, 6)).toBe(1);
    expect(segmentIndexAtSource(CUT, 12)).toBe(2);
    expect(segmentIndexAtSource(CUT, 13)).toBe(-1);
  });
});

describe("timeline to source", () => {
  it("is the inverse inside segments", () => {
    for (const s of [0, 1.5, 3.99, 4, 5.5, 10, 11.25, 12]) {
      expect(timelineToSource(CUT, sourceToTimeline(CUT, s))).toBeCloseTo(s, 9);
    }
  });

  it("puts a timeline time at a boundary in the later segment", () => {
    expect(segmentIndexAtTimeline(CUT, 4)).toBe(1);
    expect(segmentIndexAtTimeline(CUT, 5)).toBe(2);
    expect(timelineToSource(CUT, 5)).toBeCloseTo(10, 12);
    // Float sums: 0.1 + 0.2 lands a hair under 0.3 but still counts as the boundary.
    const fine = [seg("a", 0, 0.1), seg("b", 0.1, 0.3), seg("c", 0.3, 1)];
    expect(segmentIndexAtTimeline(fine, 0.3)).toBe(2);
  });

  it("clamps outside the timeline", () => {
    expect(timelineToSource(CUT, -1)).toBe(0);
    expect(timelineToSource(CUT, 100)).toBe(12);
    expect(segmentIndexAtTimeline(CUT, 100)).toBe(2);
    expect(segmentIndexAtTimeline(CUT, -3)).toBe(0);
  });
});

describe("own vectors (shared shape with the backend's)", () => {
  it.each(OWN_VECTORS.mapping.map((v, i) => [i, v] as const))("mapping vector %i", (_i, v) => {
    expect(sourceToTimeline(v.segments, v.sourceT)).toBeCloseTo(v.timelineT, 9);
  });
  it.each(OWN_VECTORS.length.map((v, i) => [i, v] as const))("length vector %i", (_i, v) => {
    expect(timelineLength(v.segments)).toBeCloseTo(v.total, 9);
  });
});
