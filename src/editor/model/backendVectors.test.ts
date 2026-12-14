// Checks the TypeScript maths against the backend's published vectors
// (src-tauri/src/editor/testdata/edit-vectors.json), so preview and export agree. The file asks
// for a tolerance of 1e-9.

import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { isUnchanged } from "./project";
import { sourceToTimeline, timelineLength, timelineToSource } from "./timeMap";
import type { EditVectors } from "./vectors";
import { zoomAt } from "./zoom";

// Vitest runs from the project root (jsdom gives no file URL for the module).
const file = resolve(process.cwd(), "src-tauri/src/editor/testdata/edit-vectors.json");
const present = existsSync(file);
const vectors: EditVectors | null = present ? (JSON.parse(readFileSync(file, "utf8")) as EditVectors) : null;

const TOLERANCE = 1e-9;
const near = (actual: number, expected: number) => expect(Math.abs(actual - expected)).toBeLessThanOrEqual(TOLERANCE);
const cases = <T,>(list: T[] | undefined) => (list ?? []).map((v, i) => [i, v] as const);

describe.skipIf(!present)("backend edit vectors", () => {
  it.each(cases(vectors?.mapping))("mapping %i, both ways", (_i, v) => {
    near(sourceToTimeline(v.segments, v.sourceT), v.timelineT);
    near(timelineToSource(v.segments, v.timelineT), v.sourceT);
  });
  it.each(cases(vectors?.sourceToTimeline))("source to timeline %i", (_i, v) => {
    near(sourceToTimeline(v.segments, v.sourceT), v.timelineT);
  });
  it.each(cases(vectors?.timelineToSource))("timeline to source %i", (_i, v) => {
    near(timelineToSource(v.segments, v.timelineT), v.sourceT);
  });
  it.each(cases(vectors?.zoom))("zoom %i", (_i, v) => {
    const z = zoomAt(v.keyframes, v.t);
    near(z.scale, v.scale);
    near(z.cx, v.cx);
    near(z.cy, v.cy);
  });
  it.each(cases(vectors?.length))("length %i", (_i, v) => {
    near(timelineLength(v.segments), v.total);
  });
  it.each((vectors?.unchanged ?? []).map((v) => [v.name, v] as const))("unchanged: %s", (_name, v) => {
    const project = { version: 1 as const, clipId: 1, segments: v.segments, zoom: v.zoom, audio: v.audio };
    expect(isUnchanged(project, v.durationS)).toBe(v.unchanged);
  });
});

describe.runIf(!present)("backend edit vectors (absent)", () => {
  it.skip(`NOTE: ${file} does not exist yet; the backend's vectors were not checked`, () => {});
});
