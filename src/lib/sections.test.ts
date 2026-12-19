import { afterEach, describe, expect, it } from "vitest";
import type { Clip } from "../types";
import { monthKey, monthSections } from "./sections";

/** Unix seconds of a local time. */
const at = (y: number, m: number, d: number, h = 12, min = 0, s = 0) => new Date(y, m - 1, d, h, min, s).getTime() / 1000;

const clip = (id: number, createdAt: number): Clip => ({
  id,
  path: `D:\\Clips\\Game\\${id}.mp4`,
  gameId: "steam:1",
  gameName: "Game",
  name: `clip ${id}`,
  createdAt,
  durationMs: 1000,
  sizeBytes: 1,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [],
});

const shape = (clips: Clip[]) => monthSections(clips).map((s) => [s.label, s.clips.map((c) => c.id)]);

describe("monthSections", () => {
  const originalTz = process.env.TZ;
  afterEach(() => {
    process.env.TZ = originalTz;
  });

  it("cuts newest-first clips into months, in that order, with labels", () => {
    const clips = [clip(1, at(2026, 12, 14)), clip(2, at(2026, 12, 1)), clip(3, at(2026, 11, 30)), clip(4, at(2026, 9, 3))];
    expect(shape(clips)).toEqual([
      ["December 2026", [1, 2]],
      ["November 2026", [3]],
      ["September 2026", [4]],
    ]);
  });

  it("keeps the oldest-first order too", () => {
    const clips = [clip(4, at(2026, 9, 3)), clip(3, at(2026, 11, 30)), clip(2, at(2026, 12, 1)), clip(1, at(2026, 12, 14))];
    expect(shape(clips)).toEqual([
      ["September 2026", [4]],
      ["November 2026", [3]],
      ["December 2026", [2, 1]],
    ]);
  });

  it("puts the last second of a month and the first of the next one in different months (local time)", () => {
    const last = clip(1, at(2026, 11, 30, 23, 59, 59));
    const first = clip(2, at(2026, 12, 1, 0, 0, 0));
    expect(shape([first, last])).toEqual([
      ["December 2026", [2]],
      ["November 2026", [1]],
    ]);
  });

  it("tells the same month of different years apart, across New Year's midnight", () => {
    const clips = [clip(1, at(2027, 1, 1, 0, 0, 0)), clip(2, at(2026, 12, 31, 23, 59, 59)), clip(3, at(2025, 12, 31))];
    expect(shape(clips)).toEqual([
      ["January 2027", [1]],
      ["December 2026", [2]],
      ["December 2025", [3]],
    ]);
  });

  it("uses the local month, not UTC's", () => {
    // 2026-11-30 12:00 UTC is already 1 December in New Zealand and still 30 November in Hawaii.
    const utcNoon = Date.UTC(2026, 10, 30, 12) / 1000;
    process.env.TZ = "Pacific/Auckland";
    expect(monthKey(utcNoon)).toBe("2026-12");
    process.env.TZ = "Pacific/Honolulu";
    expect(monthKey(utcNoon)).toBe("2026-11");
  });

  it("labels a section by its own month, also when the time zone changed after start-up", () => {
    // The label's formatter is made once, when the app starts; the zone may change later.
    const utcNoon = Date.UTC(2026, 10, 30, 12) / 1000;
    process.env.TZ = "Pacific/Auckland";
    expect(shape([clip(1, utcNoon)])).toEqual([["December 2026", [1]]]);
    process.env.TZ = "Pacific/Honolulu";
    expect(shape([clip(1, utcNoon)])).toEqual([["November 2026", [1]]]);
  });

  it("has no sections without clips", () => {
    expect(monthSections([])).toEqual([]);
  });
});

describe("monthSections of library items", () => {
  it("reads each item's time through the given function and keeps the items", () => {
    const items = [
      { key: "screenshot:1", data: { createdAt: at(2026, 12, 20) } },
      { key: "clip:1", data: { createdAt: at(2026, 12, 3) } },
      { key: "clip:2", data: { createdAt: at(2026, 11, 30) } },
    ];
    const sections = monthSections(items, (i) => i.data.createdAt);
    expect(sections.map((s) => [s.key, s.clips.map((i) => i.key)])).toEqual([
      ["2026-12", ["screenshot:1", "clip:1"]],
      ["2026-11", ["clip:2"]],
    ]);
  });
});
