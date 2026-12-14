import { describe, expect, it } from "vitest";
import {
  boxTimeOfSource,
  dbToAmplitude,
  edgePreviewTime,
  easeOut,
  filmstripSlots,
  keyframeTimelineTime,
  layoutSegments,
  peakBetween,
  PeakPyramid,
  tweenLayout,
} from "./layout";

const segs = [
  { id: "a", start: 0, end: 4, speed: 1 },
  { id: "b", start: 6, end: 8, speed: 0.5 },
  { id: "c", start: 8, end: 12, speed: 2 },
];

describe("layoutSegments", () => {
  it("places each segment at its timeline start with its timeline length", () => {
    const boxes = layoutSegments(segs);
    expect(boxes.map((b) => [b.id, b.t0, b.len])).toEqual([
      ["a", 0, 4],
      ["b", 4, 4],
      ["c", 8, 2],
    ]);
  });

  it("maps a source time inside a box", () => {
    const [, b] = layoutSegments(segs);
    expect(boxTimeOfSource(b, 7)).toBe(6);
  });

  it("finds a keyframe's timeline time, or null when it is in a removed range", () => {
    const boxes = layoutSegments(segs);
    expect(keyframeTimelineTime(boxes, 10)).toBe(9);
    expect(keyframeTimelineTime(boxes, 5)).toBeNull();
    expect(keyframeTimelineTime(boxes, 4)).toBe(4); // the end of a segment with a gap after it
  });
});

describe("tweenLayout", () => {
  it("moves kept segments from where they were to where they go", () => {
    const from = layoutSegments(segs);
    const to = layoutSegments([segs[0], segs[2]]); // b deleted: c ripples left
    const mid = tweenLayout(from, to, 0.5);
    expect(mid.map((b) => b.id)).toEqual(["a", "c"]);
    expect(mid[1].t0).toBeCloseTo(6, 9); // halfway from 8 to 4
    expect(tweenLayout(from, to, 1)).toEqual(to);
  });
  it("shows a new segment at its final place", () => {
    const from = layoutSegments([segs[0]]);
    const to = layoutSegments(segs);
    expect(tweenLayout(from, to, 0.2)[2]).toEqual(to[2]);
  });
  it("eases out", () => {
    expect(easeOut(0)).toBe(0);
    expect(easeOut(1)).toBe(1);
    expect(easeOut(0.5)).toBeGreaterThan(0.5);
  });
});

describe("filmstripSlots", () => {
  const strip = { intervalS: 0.5, count: 24 };

  it("tiles a segment from its start, only where visible, by source time", () => {
    const [a] = layoutSegments(segs);
    // 100 px/s; a spans x 0..400; view 0..250; tiles 90 px wide
    const slots = filmstripSlots(a, { pxPerSecond: 100, scrollS: 0 }, 250, 90, strip);
    expect(slots.map((s) => s.x)).toEqual([0, 90, 180]);
    expect(slots[0].tile).toBe(0); // centre 0.45 s -> tile 0
    expect(slots[1].tile).toBe(2); // centre 1.35 s -> tile 2
  });

  it("stretches by speed: a slow segment shows each tile over more width", () => {
    const [, b] = layoutSegments(segs); // source 6..8 at 0.5x: 4 s on the timeline
    const slots = filmstripSlots(b, { pxPerSecond: 100, scrollS: 4 }, 400, 100, strip);
    // centres at timeline offsets 0.5, 1.5, 2.5, 3.5 -> source 6.25, 6.75, 7.25, 7.75
    expect(slots.map((s) => s.tile)).toEqual([12, 13, 14, 15]);
  });

  it("anchors the slots to the segment, not the view (no swimming while scrolling)", () => {
    const [a] = layoutSegments(segs);
    const slots = filmstripSlots(a, { pxPerSecond: 100, scrollS: 1.3 }, 200, 90, strip);
    expect(slots[0].x).toBeCloseTo(90 - 130, 9);
    expect(slots.every((s) => s.x + 90 > 0 && s.x < 200)).toBe(true);
  });

  it("keeps the last tile at the clip's end", () => {
    const [, , c] = layoutSegments(segs);
    const slots = filmstripSlots(c, { pxPerSecond: 1000, scrollS: 9.9 }, 200, 50, strip);
    expect(Math.max(...slots.map((s) => s.tile))).toBe(23);
  });
});

describe("waveform helpers", () => {
  const peaks = Array.from({ length: 300 }, (_, i) => (i === 150 ? 0.9 : 0.1));
  it("takes the highest peak in a source range", () => {
    expect(peakBetween(peaks, 1.4, 1.6)).toBe(0.9);
    expect(peakBetween(peaks, 0, 1)).toBe(0.1);
  });
  it("still answers for a range narrower than one sample", () => {
    expect(peakBetween(peaks, 1.5, 1.5001)).toBe(0.9);
    expect(peakBetween(peaks, 99, 100)).toBe(0);
    expect(peakBetween([], 0, 1)).toBe(0);
  });
  it("turns dB into amplitude", () => {
    expect(dbToAmplitude(0)).toBe(1);
    expect(dbToAmplitude(-6)).toBeCloseTo(0.501, 3);
    expect(dbToAmplitude(12)).toBeCloseTo(3.981, 3);
  });
});

describe("edgePreviewTime", () => {
  it("shows the first frame of a start and the last frame of an end", () => {
    expect(edgePreviewTime(segs, "b", "start", 30)).toBe(4);
    // b: source 6..8 at 0.5x; the last frame is at source 8 - 1/30, timeline 4 + (2 - 1/30) / 0.5
    expect(edgePreviewTime(segs, "b", "end", 30)).toBeCloseTo(4 + (2 - 1 / 30) / 0.5, 9);
    expect(edgePreviewTime(segs, "zz", "end", 30)).toBeNull();
  });
});

describe("PeakPyramid", () => {
  it("gives the same maximum as a scan, for any range, in a few steps", () => {
    let seed = 7;
    const rnd = () => ((seed = (seed * 16807) % 2147483647) / 2147483647);
    const peaks = Array.from({ length: 1237 }, () => rnd());
    const pyr = new PeakPyramid(peaks);
    for (let n = 0; n < 400; n++) {
      const a = rnd() * 13;
      const b = a + rnd() * (n % 2 ? 0.05 : 9);
      expect(pyr.max(a, b)).toBe(Math.fround(peakBetween(peaks, a, b)));
    }
    expect(pyr.max(99, 100)).toBe(0);
    expect(new PeakPyramid([]).max(0, 1)).toBe(0);
    expect(pyr.levels).toBeLessThanOrEqual(12);
  });
});
