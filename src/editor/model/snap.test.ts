import { describe, expect, it } from "vitest";
import type { EditProject } from "../types";
import { snapCandidates, snapTime } from "./snap";

describe("snapping", () => {
  it("snaps to the nearest candidate within the pixel threshold at the current zoom", () => {
    // 100 px per second, 8 px: anything within 0.08 s.
    expect(snapTime(4.05, [1, 4, 6], 100)).toEqual({ t: 4, snapped: 4 });
    expect(snapTime(4.1, [1, 4, 6], 100)).toEqual({ t: 4.1, snapped: null });
    // Zoomed out (10 px per second) half a second is only 5 px.
    expect(snapTime(4.5, [4, 6], 10)).toEqual({ t: 4, snapped: 4 });
    expect(snapTime(4.07, [4, 4.1], 100, 8)).toEqual({ t: 4.1, snapped: 4.1 });
    expect(snapTime(3, [], 100)).toEqual({ t: 3, snapped: null });
    expect(snapTime(3, [3.2], 100, 30)).toEqual({ t: 3.2, snapped: 3.2 });
  });

  it("offers the playhead, segment edges and visible keyframes, in timeline time", () => {
    const p: EditProject = {
      version: 1,
      clipId: 1,
      segments: [
        { id: "a", start: 0, end: 4, speed: 1 },
        { id: "b", start: 10, end: 14, speed: 2 },
      ],
      zoom: [
        { id: "k1", t: 2, scale: 1, cx: 0.5, cy: 0.5 },
        { id: "hidden", t: 6, scale: 1, cx: 0.5, cy: 0.5 },
        { id: "k2", t: 12, scale: 1, cx: 0.5, cy: 0.5 },
      ],
      audio: [],
    };
    expect(snapCandidates(p, 1.5)).toEqual([0, 1.5, 2, 4, 5, 6]);
    expect(snapCandidates(p, 1.5, { excludeKeyframe: "k1", includePlayhead: false })).toEqual([0, 4, 5, 6]);
    expect(snapCandidates(p, 1.5, { excludeSegment: "b" })).toEqual([0, 1.5, 2, 4, 5]);
  });
});
