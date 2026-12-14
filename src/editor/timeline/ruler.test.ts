import { describe, expect, it } from "vitest";
import { formatRulerLabel, MIN_MAJOR_PX, MIN_MINOR_PX, placeRulerLabels, rulerTicks, tickSteps } from "./ruler";

describe("tickSteps", () => {
  it("picks the smallest nice major step at least MIN_MAJOR_PX wide", () => {
    expect(tickSteps(40).major).toBe(2); // 1 s = 40 px is too tight; 2 s = 80 px
    expect(tickSteps(100).major).toBe(1);
    expect(tickSteps(1000).major).toBe(0.1);
    expect(tickSteps(3.3).major).toBe(30); // a 5-minute clip fitted into ~1000 px
    for (const pps of [2, 3.3, 7, 13, 40, 77, 160, 333, 1000]) {
      const { major, minor } = tickSteps(pps);
      expect(major * pps).toBeGreaterThanOrEqual(MIN_MAJOR_PX);
      expect(minor * pps).toBeGreaterThanOrEqual(MIN_MINOR_PX);
      // minor divides major exactly
      const n = major / minor;
      expect(Math.abs(n - Math.round(n))).toBeLessThan(1e-9);
    }
  });

  it("zooming in never makes the step larger", () => {
    let last = Infinity;
    for (let pps = 2; pps <= 1000; pps *= 1.1) {
      const { major } = tickSteps(pps);
      expect(major).toBeLessThanOrEqual(last);
      last = major;
    }
  });
});

describe("rulerTicks", () => {
  it("lists majors and minors covering the visible range, without drift", () => {
    const { major, minor, step } = rulerTicks(100, 0.95, 3.05);
    expect(step).toBe(1);
    expect(major).toEqual([0, 1, 2, 3]); // the one before the range too: its label may still show
    expect(minor).not.toContain(1);
    expect(minor).not.toContain(2);
    expect(minor[0]).toBeCloseTo(0.9, 9); // one minor before the range, so an edge tick is drawn
    expect(minor.length).toBeGreaterThan(0);
    // exact multiples (no float drift like 0.30000000000000004)
    const fine = rulerTicks(1000, 0, 1);
    expect(fine.major).toContain(0.3);
    expect(fine.major).toContain(0.7);
  });

  it("starts at zero, never negative", () => {
    const { major, minor } = rulerTicks(40, 0, 10);
    expect(major[0]).toBe(0);
    expect(Math.min(...minor)).toBeGreaterThan(0);
  });
});

describe("formatRulerLabel", () => {
  it("shows whole seconds for steps of a second and more", () => {
    expect(formatRulerLabel(0, 1)).toBe("0:00");
    expect(formatRulerLabel(75, 5)).toBe("1:15");
    expect(formatRulerLabel(3600 + 62, 60)).toBe("1:01:02");
  });
  it("shows the fraction the step needs", () => {
    expect(formatRulerLabel(1.5, 0.5)).toBe("0:01.5");
    expect(formatRulerLabel(2.3, 0.1)).toBe("0:02.3");
    expect(formatRulerLabel(2.25, 0.25)).toBe("0:02.25");
    expect(formatRulerLabel(0.05, 0.05)).toBe("0:00.05");
  });
});

describe("placeRulerLabels", () => {
  it("keeps labels inside the lane: the first one sticks to the left edge, none is cut at the right", () => {
    // ticks at x -20, 80, 180, 280 in a 300 px lane
    const at = placeRulerLabels([-20, 80, 180, 280], [30, 30, 30, 30], 300);
    expect(at).toEqual([2, 84, 184, null]);
  });
  it("drops a stuck label that would run into the next one", () => {
    expect(placeRulerLabels([-60, 20], [30, 30], 300)).toEqual([null, 24]);
  });
});
