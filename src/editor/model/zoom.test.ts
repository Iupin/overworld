import { describe, expect, it } from "vitest";
import { OWN_VECTORS } from "./vectors";
import { clampView, NO_ZOOM, zoomAt, zoomTransform } from "./zoom";

const k = (t: number, scale: number, cx = 0.5, cy = 0.5) => ({ id: `k${t}`, t, scale, cx, cy });

describe("zoom interpolation", () => {
  it("is no zoom without keyframes", () => {
    expect(zoomAt([], 4)).toEqual(NO_ZOOM);
  });

  it("holds the first before it and the last after it", () => {
    const kfs = [k(2, 2, 0.4, 0.6), k(6, 3, 0.6, 0.4)];
    expect(zoomAt(kfs, 0)).toEqual({ scale: 2, cx: 0.4, cy: 0.6 });
    expect(zoomAt(kfs, 2)).toEqual({ scale: 2, cx: 0.4, cy: 0.6 });
    expect(zoomAt(kfs, 6)).toEqual({ scale: 3, cx: 0.6, cy: 0.4 });
    expect(zoomAt(kfs, 60)).toEqual({ scale: 3, cx: 0.6, cy: 0.4 });
  });

  it("interpolates scale and centre linearly in source time", () => {
    const z = zoomAt([k(0, 1), k(4, 3, 0.5, 0.5), k(8, 3, 0.7, 0.5)], 6);
    expect(z.scale).toBeCloseTo(3, 12);
    expect(z.cx).toBeCloseTo(0.6, 12);
    expect(zoomAt([k(0, 1), k(4, 3)], 1).scale).toBeCloseTo(1.5, 12);
  });

  it("clamps the view so it never shows outside the frame", () => {
    expect(clampView({ scale: 2, cx: 0, cy: 1 })).toEqual({ scale: 2, cx: 0.25, cy: 0.75 });
    expect(clampView({ scale: 9, cx: 0.5, cy: 0.5 })).toEqual({ scale: 4, cx: 0.5, cy: 0.5 });
    expect(clampView({ scale: 0.2, cx: 0.1, cy: 0.9 })).toEqual({ scale: 1, cx: 0.5, cy: 0.5 });
    expect(zoomAt([k(0, 4, 0, 0)], 0)).toEqual({ scale: 4, cx: 0.125, cy: 0.125 });
  });

  it.each(OWN_VECTORS.zoom.map((v, i) => [i, v] as const))("own zoom vector %i", (_i, v) => {
    const z = zoomAt(v.keyframes, v.t);
    expect(z.scale).toBeCloseTo(v.scale, 9);
    expect(z.cx).toBeCloseTo(v.cx, 9);
    expect(z.cy).toBeCloseTo(v.cy, 9);
  });
});

describe("zoom transform", () => {
  it("is the identity without zoom", () => {
    expect(zoomTransform(NO_ZOOM)).toBe("translate(0%, 0%) scale(1)");
  });

  it("scales from the top left and moves the view's centre to the box's centre", () => {
    // Scale 2 centred on (0.75, 0.25): the frame point 0.75 * 2 = 1.5 boxes in must sit at 0.5.
    expect(zoomTransform({ scale: 2, cx: 0.75, cy: 0.25 })).toBe("translate(-100%, 0%) scale(2)");
    expect(zoomTransform({ scale: 4, cx: 0.5, cy: 0.5 })).toBe("translate(-150%, -150%) scale(4)");
  });
});
