import { describe, expect, it } from "vitest";
import type { EditSegment } from "../types";
import { stepFrames, stepSeconds } from "./transport";

const seg = (id: string, start: number, end: number, speed = 1): EditSegment => ({ id, start, end, speed });
// a: 0..1 at 1x, b: 3..4 at 0.5x (2 s on the timeline). 3 s in all. 10 fps for round numbers.
const SEGS = [seg("a", 0, 1), seg("b", 3, 4, 0.5)];

describe("frame step (one SOURCE frame)", () => {
  it("moves one source frame, which is longer on the timeline in slow motion", () => {
    expect(stepFrames(SEGS, 0.5, 1, 10)).toBeCloseTo(0.6, 9);
    expect(stepFrames(SEGS, 1.5, 1, 10)).toBeCloseTo(1.7, 9); // 0.1 s of source at 0.5x
    expect(stepFrames(SEGS, 0.5, -1, 10)).toBeCloseTo(0.4, 9);
  });

  it("crosses into the next segment at its start and back into the previous one's last frame", () => {
    expect(stepFrames(SEGS, 0.95, 1, 10)).toBeCloseTo(1, 9);
    expect(stepFrames(SEGS, 1, -1, 10)).toBeCloseTo(0.9, 9);
    expect(stepFrames(SEGS, 1.1, -1, 10)).toBeCloseTo(1, 9); // part-way into b's first frame
  });

  it("stops at both ends", () => {
    expect(stepFrames(SEGS, 2.95, 1, 10)).toBeCloseTo(3, 9);
    expect(stepFrames(SEGS, 3, 1, 10)).toBeCloseTo(3, 9);
    expect(stepFrames(SEGS, 0.05, -1, 10)).toBe(0);
    expect(stepFrames(SEGS, 0, -1, 10)).toBe(0);
  });

  it("steps several frames", () => {
    expect(stepFrames(SEGS, 0, 12, 10)).toBeCloseTo(1.4, 9);
  });
});

describe("second step (timeline seconds)", () => {
  it("moves by timeline seconds, clamped to the timeline", () => {
    expect(stepSeconds(SEGS, 0.5, 1)).toBeCloseTo(1.5, 12);
    expect(stepSeconds(SEGS, 2.5, 1)).toBe(3);
    expect(stepSeconds(SEGS, 0.5, -1)).toBe(0);
  });
});
