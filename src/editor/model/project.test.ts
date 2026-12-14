import { describe, expect, it } from "vitest";
import type { EditProject } from "../types";
import { createProject, isUnchanged, normalizeProject, validateProject } from "./project";

const media = { clipId: 7, durationS: 30, tracks: [{ index: 1 }, { index: 2 }] };

describe("the initial project", () => {
  it("keeps the whole clip at 1x, no zoom, every track included at 0 dB", () => {
    const p = createProject(media);
    expect(p.version).toBe(1);
    expect(p.clipId).toBe(7);
    expect(p.segments).toHaveLength(1);
    expect(p.segments[0]).toMatchObject({ start: 0, end: 30, speed: 1 });
    expect(p.segments[0].id).toBeTruthy();
    expect(p.zoom).toEqual([]);
    expect(p.audio).toEqual([
      { index: 1, included: true, gainDb: 0 },
      { index: 2, included: true, gainDb: 0 },
    ]);
    expect(isUnchanged(p, 30)).toBe(true);
  });
});

describe("unchanged detection", () => {
  const base = createProject(media);
  it.each([
    ["a cut", { ...base, segments: [{ ...base.segments[0], end: 20 }] }],
    ["a later start", { ...base, segments: [{ ...base.segments[0], start: 1 }] }],
    ["two segments", { ...base, segments: [{ id: "a", start: 0, end: 10, speed: 1 }, { id: "b", start: 10, end: 30, speed: 1 }] }],
    ["a speed", { ...base, segments: [{ ...base.segments[0], speed: 2 }] }],
    ["a zoom keyframe that zooms", { ...base, zoom: [{ id: "k", t: 1, scale: 1.5, cx: 0.5, cy: 0.5 }] }],
    ["an omitted track", { ...base, audio: [{ index: 1, included: false, gainDb: 0 }, base.audio[1]] }],
    ["a gain", { ...base, audio: [base.audio[0], { index: 2, included: true, gainDb: -3 }] }],
  ])("is changed with %s", (_label, p) => {
    expect(isUnchanged(p as EditProject, 30)).toBe(false);
  });

  it("a keyframe at scale 1 is not a change (it zooms nothing; the backend's rule)", () => {
    expect(isUnchanged({ ...base, zoom: [{ id: "k", t: 1, scale: 1, cx: 0.3, cy: 0.5 }] }, 30)).toBe(true);
  });

  it("tolerates float noise at the clip's end", () => {
    expect(isUnchanged({ ...base, segments: [{ ...base.segments[0], end: 30 + 1e-9 }] }, 30)).toBe(true);
  });
});

describe("normalisation", () => {
  it("starts fresh without a draft", () => {
    expect(isUnchanged(normalizeProject(null, media), 30)).toBe(true);
  });

  it("sorts, clamps and drops what the rules do not allow", () => {
    const raw: EditProject = {
      version: 1,
      clipId: 99,
      segments: [
        { id: "b", start: 20, end: 40, speed: 9 },
        { id: "a", start: -5, end: 10, speed: 0.1 },
        { id: "c", start: 8, end: 15, speed: 1 }, // overlaps a: starts at 10
        { id: "d", start: 15, end: 15.05, speed: 1 }, // shorter than the minimum
      ],
      zoom: [
        { id: "k2", t: 50, scale: 7, cx: 2, cy: -1 },
        { id: "k1", t: 3, scale: 2, cx: 0.4, cy: 0.6 },
      ],
      audio: [
        { index: 2, included: false, gainDb: 40 },
        { index: 5, included: true, gainDb: 0 },
      ],
    };
    const p = normalizeProject(raw, media);
    expect(p.clipId).toBe(7);
    expect(p.segments.map((s) => [s.id, s.start, s.end, s.speed])).toEqual([
      ["a", 0, 10, 0.25],
      ["c", 10, 15, 1],
      ["b", 20, 30, 4],
    ]);
    expect(p.zoom.map((z) => [z.id, z.t, z.scale, z.cx, z.cy])).toEqual([
      ["k1", 3, 2, 0.4, 0.6],
      ["k2", 30, 4, 1, 0],
    ]);
    expect(p.audio).toEqual([
      { index: 1, included: true, gainDb: 0 },
      { index: 2, included: false, gainDb: 12 },
    ]);
    expect(validateProject(p, 30)).toEqual([]);
  });

  it("gives duplicate ids fresh ones and falls back to the whole clip when nothing is left", () => {
    const p = normalizeProject(
      {
        version: 1,
        clipId: 7,
        segments: [
          { id: "x", start: 0, end: 5, speed: 1 },
          { id: "x", start: 5, end: 9, speed: 1 },
        ],
        zoom: [],
        audio: [],
      },
      media,
    );
    expect(new Set(p.segments.map((s) => s.id)).size).toBe(2);
    const empty = normalizeProject({ version: 1, clipId: 7, segments: [], zoom: [], audio: [] }, media);
    expect(empty.segments).toHaveLength(1);
    expect(empty.segments[0]).toMatchObject({ start: 0, end: 30 });
  });

  it("replaces non-finite numbers", () => {
    const p = normalizeProject(
      {
        version: 1,
        clipId: 7,
        segments: [{ id: "a", start: 0, end: 10, speed: Number.NaN }],
        zoom: [{ id: "k", t: Number.NaN, scale: Number.NaN, cx: Number.NaN, cy: 0.5 }],
        audio: [{ index: 1, included: true, gainDb: Number.NEGATIVE_INFINITY }],
      },
      media,
    );
    expect(p.segments[0].speed).toBe(1);
    expect(p.zoom[0]).toMatchObject({ t: 0, scale: 1, cx: 0.5 });
    expect(p.audio[0].gainDb).toBe(-60);
  });

  it("reads a missing or NaN gain as 0 dB, not as silence", () => {
    const p = normalizeProject(
      {
        version: 1,
        clipId: 7,
        segments: [{ id: "a", start: 0, end: 10, speed: 1 }],
        zoom: [],
        audio: [
          { index: 1, included: true, gainDb: Number.NaN },
          { index: 2, included: true } as unknown as { index: number; included: boolean; gainDb: number },
        ],
      },
      media,
    );
    expect(p.audio.map((a) => a.gainDb)).toEqual([0, 0]);
  });
});

describe("validation", () => {
  it("names each broken rule", () => {
    const bad: EditProject = {
      version: 1,
      clipId: 7,
      segments: [
        { id: "a", start: 0, end: 0.05, speed: 1 },
        { id: "b", start: 0.02, end: 31, speed: 5 },
      ],
      zoom: [
        { id: "k1", t: 5, scale: 1, cx: 0.5, cy: 0.5 },
        { id: "k2", t: 4, scale: 0.5, cx: 0.5, cy: 1.5 },
      ],
      audio: [{ index: 1, included: true, gainDb: 20 }],
    };
    const errors = validateProject(bad, 30);
    expect(errors.length).toBeGreaterThanOrEqual(6);
    expect(errors.join("\n")).toMatch(/shorter than/);
    expect(errors.join("\n")).toMatch(/overlaps/);
    expect(errors.join("\n")).toMatch(/speed/);
    expect(errors.join("\n")).toMatch(/beyond the clip/);
    expect(errors.join("\n")).toMatch(/order/);
    expect(errors.join("\n")).toMatch(/gain/);
    expect(validateProject({ ...bad, segments: [] }, 30).join("\n")).toMatch(/no segment/);
  });
});
