import { describe, expect, it } from "vitest";
import type { EditProject } from "../types";
import {
  addKeyframe,
  deleteKeyframe,
  deleteSegment,
  moveKeyframe,
  resetProject,
  setSegmentSpeed,
  setTrackGain,
  setTrackIncluded,
  splitAt,
  trimEnd,
  trimStart,
  updateKeyframe,
} from "./operations";
import { isUnchanged } from "./project";
import { timelineLength } from "./timeMap";

const D = 30;
const project = (over: Partial<EditProject> = {}): EditProject => ({
  version: 1,
  clipId: 7,
  segments: [{ id: "a", start: 0, end: 30, speed: 1 }],
  zoom: [],
  audio: [
    { index: 1, included: true, gainDb: 0 },
    { index: 2, included: true, gainDb: 0 },
  ],
  ...over,
});
// a: 0..10 at 1x (10 s), b: 10..20 at 2x (5 s), c: 25..30 at 1x (5 s).
const cut = () =>
  project({
    segments: [
      { id: "a", start: 0, end: 10, speed: 1 },
      { id: "b", start: 10, end: 20, speed: 2 },
      { id: "c", start: 25, end: 30, speed: 1 },
    ],
  });

describe("split", () => {
  it("splits the segment under a timeline time into two with the same speed", () => {
    const p = cut();
    const next = splitAt(p, 12.5, "n"); // b at source 15
    expect(next).not.toBe(p);
    expect(next.segments.map((s) => [s.id, s.start, s.end, s.speed])).toEqual([
      ["a", 0, 10, 1],
      ["b", 10, 15, 2],
      ["n", 15, 20, 2],
      ["c", 25, 30, 1],
    ]);
    expect(timelineLength(next.segments)).toBeCloseTo(timelineLength(p.segments), 12);
    expect(p.segments).toHaveLength(3); // the input is untouched
  });

  it("does nothing within the minimum length of an edge", () => {
    const p = cut();
    expect(splitAt(p, 0.05)).toBe(p);
    expect(splitAt(p, 9.95)).toBe(p);
    expect(splitAt(p, 10.02)).toBe(p); // b's start (source 10.04)
    expect(splitAt(p, 20)).toBe(p); // the very end
  });
});

describe("delete segment", () => {
  it("removes it and the timeline closes the gap", () => {
    const next = deleteSegment(cut(), "b");
    expect(next.segments.map((s) => s.id)).toEqual(["a", "c"]);
    expect(timelineLength(next.segments)).toBe(15);
  });

  it("never removes the last one, nor an unknown id", () => {
    const p = project();
    expect(deleteSegment(p, "a")).toBe(p);
    const c = cut();
    expect(deleteSegment(c, "zz")).toBe(c);
  });
});

describe("trim", () => {
  it("moves a start, clamped to the previous segment, the source start and the minimum length", () => {
    const p = cut();
    expect(trimStart(p, "c", 22).segments[2].start).toBe(22);
    expect(trimStart(p, "c", 15).segments[2].start).toBe(20); // the previous segment ends at 20
    expect(trimStart(p, "a", -4).segments[0].start).toBe(0);
    expect(trimStart(p, "a", 9.99).segments[0].start).toBeCloseTo(9.9, 12);
    expect(trimStart(p, "a", 0)).toBe(p); // unchanged value: same project
  });

  it("moves an end, clamped to the next segment, the source end and the minimum length", () => {
    const p = cut();
    expect(trimEnd(p, "b", 23, D).segments[1].end).toBe(23);
    expect(trimEnd(p, "b", 28, D).segments[1].end).toBe(25);
    expect(trimEnd(p, "c", 40, D).segments[2].end).toBe(30);
    expect(trimEnd(p, "c", 20, D).segments[2].end).toBeCloseTo(25.1, 12);
  });
});

describe("speed", () => {
  it("sets a segment's speed within 0.25..4", () => {
    const p = cut();
    expect(setSegmentSpeed(p, "a", 0.5).segments[0].speed).toBe(0.5);
    expect(setSegmentSpeed(p, "a", 10).segments[0].speed).toBe(4);
    expect(setSegmentSpeed(p, "a", 0).segments[0].speed).toBe(0.25);
    expect(setSegmentSpeed(p, "a", 1)).toBe(p);
  });
});

describe("zoom keyframes", () => {
  it("adds keyframes in time order, by default at the view already shown there", () => {
    let p = addKeyframe(project(), 10, { scale: 2, cx: 0.3, cy: 0.3 }, "k10");
    p = addKeyframe(p, 2, undefined, "k2");
    p = addKeyframe(p, 20, undefined, "k20");
    expect(p.zoom.map((z) => z.id)).toEqual(["k2", "k10", "k20"]);
    expect(p.zoom[0]).toMatchObject({ t: 2, scale: 2, cx: 0.3, cy: 0.3 });
    expect(p.zoom[2]).toMatchObject({ t: 20, scale: 2, cx: 0.3, cy: 0.3 });
  });

  it("does not add a second keyframe at the same time", () => {
    const p = addKeyframe(project(), 5, undefined, "a");
    expect(addKeyframe(p, 5.0004, undefined, "b")).toBe(p);
  });

  it("moves a keyframe in time, clamped between its neighbours and to the clip", () => {
    let p = addKeyframe(project(), 2, undefined, "a");
    p = addKeyframe(p, 6, undefined, "b");
    p = addKeyframe(p, 10, undefined, "c");
    expect(moveKeyframe(p, "b", 7, D).zoom[1].t).toBe(7);
    expect(moveKeyframe(p, "b", 12, D).zoom[1].t).toBeCloseTo(9.999, 9);
    expect(moveKeyframe(p, "b", 0, D).zoom[1].t).toBeCloseTo(2.001, 9);
    expect(moveKeyframe(p, "c", 99, D).zoom[2].t).toBe(30);
    expect(moveKeyframe(p, "a", -1, D).zoom[0].t).toBe(0);
    expect(moveKeyframe(p, "a", 2, D)).toBe(p);
  });

  it("updates scale and position, clamped so the view stays inside the frame", () => {
    const p = addKeyframe(project(), 2, undefined, "a");
    expect(updateKeyframe(p, "a", { scale: 2, cx: 0.9 }).zoom[0]).toMatchObject({ scale: 2, cx: 0.75, cy: 0.5 });
    expect(updateKeyframe(p, "a", { scale: 8 }).zoom[0].scale).toBe(4);
    expect(updateKeyframe(p, "missing", { scale: 2 })).toBe(p);
  });

  it("deletes a keyframe", () => {
    const p = addKeyframe(project(), 2, undefined, "a");
    expect(deleteKeyframe(p, "a").zoom).toEqual([]);
    expect(deleteKeyframe(p, "zz")).toBe(p);
  });
});

describe("audio tracks", () => {
  it("includes or omits a track and sets its gain within -60..12 dB", () => {
    const p = project();
    expect(setTrackIncluded(p, 2, false).audio[1]).toEqual({ index: 2, included: false, gainDb: 0 });
    expect(setTrackIncluded(p, 2, true)).toBe(p);
    expect(setTrackGain(p, 1, -6).audio[0].gainDb).toBe(-6);
    expect(setTrackGain(p, 1, 30).audio[0].gainDb).toBe(12);
    expect(setTrackGain(p, 1, -99).audio[0].gainDb).toBe(-60);
    expect(setTrackGain(p, 9, -6)).toBe(p);
  });
});

describe("reset", () => {
  it("returns to the unchanged project", () => {
    const p = setTrackGain(addKeyframe(cut(), 3, { scale: 2 }, "k"), 1, -6);
    const r = resetProject(p, D);
    expect(isUnchanged(r, D)).toBe(true);
    expect(r.audio.map((a) => a.index)).toEqual([1, 2]);
    const clean = project();
    expect(resetProject(clean, D)).toBe(clean);
  });
});

describe("slider values are rounded", () => {
  it("rounds speed to 0.01, gain to 0.1 dB and zoom to 0.001", () => {
    const p = cut();
    expect(setSegmentSpeed(p, "a", 1.0000000001)).toBe(p);
    expect(setSegmentSpeed(p, "a", 1.23456).segments[0].speed).toBe(1.23);
    const q = project();
    expect(setTrackGain(q, 1, 0.0000001)).toBe(q);
    expect(setTrackGain(q, 1, -3.14159).audio[0].gainDb).toBe(-3.1);
    const k = addKeyframe(project(), 2, { scale: 2.123456, cx: 0.4444444, cy: 0.55555 }, "a");
    expect(k.zoom[0]).toMatchObject({ scale: 2.123, cx: 0.444, cy: 0.556 });
    expect(updateKeyframe(k, "a", { scale: 2.1234 })).toBe(k);
    expect(isUnchanged(setTrackGain(setTrackGain(q, 1, -0.3), 1, 0.00001), D)).toBe(true);
  });
});
