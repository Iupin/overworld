import { describe, expect, it } from "vitest";
import {
  clampScroll,
  edgeScrollStep,
  END_PAD_PX,
  fitView,
  followPlayhead,
  maxScroll,
  minPxPerSecond,
  ppsFromSlider,
  pxAt,
  revealRange,
  scrollbarGeometry,
  revealTime,
  sliderFromPps,
  timeAtX,
  xAtTime,
  zoomAround,
} from "./view";

describe("view maths", () => {
  it("maps time and x both ways", () => {
    const view = { pxPerSecond: 50, scrollS: 4 };
    expect(xAtTime(view, 6)).toBe(100);
    expect(timeAtX(view, 100)).toBe(6);
  });

  it("fits the whole timeline in the width", () => {
    const v = fitView(300, 1000 + END_PAD_PX);
    expect(v.scrollS).toBe(0);
    expect(v.pxPerSecond * 300).toBeCloseTo(1000, 6);
    expect(minPxPerSecond(300, 1000 + END_PAD_PX)).toBeCloseTo(v.pxPerSecond, 9);
  });

  it("never scrolls past the end (plus a little room) or before 0", () => {
    expect(maxScroll(10, 500 + END_PAD_PX, 100)).toBeCloseTo(5, 9);
    expect(clampScroll(-3, 10, 500, 100)).toBe(0);
    expect(clampScroll(99, 10, 500 + END_PAD_PX, 100)).toBeCloseTo(5, 9);
    expect(maxScroll(10, 2000, 100)).toBe(0); // all visible
  });

  it("zooms around an anchor: the time under it stays under it", () => {
    const view = { pxPerSecond: 40, scrollS: 10 };
    const anchorX = 300;
    const before = timeAtX(view, anchorX);
    const next = zoomAround(view, 160, anchorX, 300, 1200);
    expect(next.pxPerSecond).toBe(160);
    expect(timeAtX(next, anchorX)).toBeCloseTo(before, 9);
  });

  it("zooming out is bounded by the fit and clamps the scroll", () => {
    const next = zoomAround({ pxPerSecond: 40, scrollS: 10 }, 0.001, 300, 60, 1000);
    expect(next.pxPerSecond).toBeCloseTo(minPxPerSecond(60, 1000), 9);
    expect(next.scrollS).toBe(0);
  });

  it("follows the playhead a page at a time while playing", () => {
    const view = { pxPerSecond: 100, scrollS: 0 };
    expect(followPlayhead(view, 5, 1000, 30)).toBeNull(); // x = 500: in view
    const s = followPlayhead(view, 9.9, 1000, 30); // x = 990: near the right edge
    expect(s).not.toBeNull();
    expect(xAtTime({ ...view, scrollS: s! }, 9.9)).toBeLessThan(200);
    // behind the view (a loop back to the start)
    expect(followPlayhead({ pxPerSecond: 100, scrollS: 8 }, 1, 1000, 30)).toBe(0);
  });

  it("reveals a time outside the view by centring it", () => {
    const view = { pxPerSecond: 100, scrollS: 0 };
    expect(revealTime(view, 4, 1000, 30)).toBeNull();
    expect(revealTime(view, 25, 1000, 30)).toBeCloseTo(20, 9);
    expect(revealTime(view, 25, 1000, 22)).toBeCloseTo(22 - 1000 / 100 + END_PAD_PX / 100, 9);
  });

  it("scrolls faster the closer the pointer is to an edge", () => {
    expect(edgeScrollStep(500, 1000)).toBe(0);
    expect(edgeScrollStep(2, 1000)).toBeLessThan(edgeScrollStep(20, 1000));
    expect(edgeScrollStep(20, 1000)).toBeLessThan(0);
    expect(edgeScrollStep(998, 1000)).toBeGreaterThan(edgeScrollStep(980, 1000));
    expect(edgeScrollStep(-50, 1000)).toBe(edgeScrollStep(0, 1000)); // capped outside
  });

  it("maps the zoom slider logarithmically and back", () => {
    expect(ppsFromSlider(0, 5, 1000)).toBeCloseTo(5, 9);
    expect(ppsFromSlider(1, 5, 1000)).toBeCloseTo(1000, 9);
    expect(ppsFromSlider(0.5, 10, 1000)).toBeCloseTo(100, 6);
    expect(sliderFromPps(100, 10, 1000)).toBeCloseTo(0.5, 9);
    expect(sliderFromPps(1, 10, 1000)).toBe(0);
    expect(sliderFromPps(10, 10, 10)).toBe(0);
  });
});

describe("revealRange", () => {
  const view = { pxPerSecond: 10, scrollS: 0 };
  // width 224: 200 px usable (END_PAD 24) = 20 s
  it("leaves a range that is in view", () => {
    expect(revealRange(view, 2, 8, 224, 100)).toBeNull();
  });
  it("scrolls just enough to show a range to the right, or to the left", () => {
    expect(revealRange(view, 25, 30, 224, 100)).toBeCloseTo(10);
    expect(revealRange({ pxPerSecond: 10, scrollS: 50 }, 40, 45, 224, 100)).toBeCloseTo(40);
  });
  it("shows the start of a range wider than the view", () => {
    expect(revealRange(view, 30, 80, 224, 100)).toBeCloseTo(30);
  });
});

describe("one time-to-pixel mapping", () => {
  it("pxAt is xAtTime snapped to the device pixel grid", () => {
    const view = { pxPerSecond: 33.3, scrollS: 1.1 };
    expect(pxAt(view, 5, 1)).toBe(Math.round(xAtTime(view, 5)));
    expect(pxAt(view, 5, 1.5)).toBe(Math.round(xAtTime(view, 5) * 1.5) / 1.5);
  });
  it("scrollbarGeometry: thumb size and place, and seconds per pixel of thumb travel", () => {
    // 100 s at 10 px/s in a 224 px view: 20 s visible
    const g = scrollbarGeometry({ pxPerSecond: 10, scrollS: 40 }, 100, 224, 500);
    expect(g.visible).toBeCloseTo(20);
    expect(g.extent).toBe(100);
    expect(g.thumbW).toBeCloseTo(100);
    expect(g.left).toBeCloseTo(200); // 40 / 80 of 400
    expect(g.secondsPerPx).toBeCloseTo(0.2);
    expect(g.full).toBe(false);
    expect(scrollbarGeometry({ pxPerSecond: 10, scrollS: 0 }, 10, 224, 500).full).toBe(true);
  });
});
