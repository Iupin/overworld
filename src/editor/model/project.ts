// Creating, checking and repairing edit projects (design doc rules; Rust validates the same).

import type { AudioTrackEdit, EditorMedia, EditProject, EditSegment, ZoomKeyframe } from "../types";
import {
  clamp,
  finite,
  GAIN_MAX_DB,
  GAIN_MIN_DB,
  MIN_SEGMENT_S,
  SCALE_MAX,
  SCALE_MIN,
  SPEED_MAX,
  SPEED_MIN,
} from "./constants";

/** What a project is built against: the clip, its length and its source tracks. */
export type ProjectMedia = Pick<EditorMedia, "clipId" | "durationS"> & { tracks: readonly { index: number }[] };

let idCounter = 0;
/** A new id, unique within this session. */
export function newId(prefix: "s" | "k"): string {
  idCounter++;
  const random = Math.random().toString(36).slice(2, 8);
  return `${prefix}${idCounter.toString(36)}${random}`;
}

/**
 * The backend's "nothing to export" rule (shared vectors, `unchanged`): one segment starting
 * within 1 ms of 0 and ending within 1 ms of the clip's end (durations come from containers),
 * speed 1, every keyframe at scale 1 (they zoom nothing), every track included at 0 dB.
 */
const END_TOLERANCE_S = 0.001;
const VALUE_EPS = 1e-9;

/** The unchanged project: the whole clip at 1x, no zoom, every track included at 0 dB. */
export function createProject(media: ProjectMedia): EditProject {
  return {
    version: 1,
    clipId: media.clipId,
    segments: [{ id: newId("s"), start: 0, end: media.durationS, speed: 1 }],
    zoom: [],
    audio: media.tracks.map((t) => ({ index: t.index, included: true, gainDb: 0 })),
  };
}

/**
 * One full-length segment at 1x, no zoom, all tracks included at 0 dB: Export stays disabled.
 */
export function isUnchanged(project: EditProject, durationS: number): boolean {
  if (project.segments.length !== 1) return false;
  if (project.zoom.some((k) => k.scale > 1 + VALUE_EPS)) return false;
  const s = project.segments[0];
  if (Math.abs(s.speed - 1) > VALUE_EPS || Math.abs(s.start) > END_TOLERANCE_S || Math.abs(s.end - durationS) > END_TOLERANCE_S) {
    return false;
  }
  return project.audio.every((a) => a.included && Math.abs(a.gainDb) <= VALUE_EPS);
}

/**
 * A valid project for `media` from whatever `raw` holds (a draft from disk, or null): segments
 * sorted, clamped into the clip, overlaps cut to start where the previous one ends, shorter
 * than the minimum dropped, speeds clamped; keyframes sorted and clamped; one audio entry per
 * source track (missing ones included at 0 dB, unknown ones dropped), gains clamped; duplicate
 * ids replaced. With no segment left, the whole clip.
 */
export function normalizeProject(raw: EditProject | null, media: ProjectMedia): EditProject {
  if (!raw) return createProject(media);
  const duration = media.durationS;
  const seen = new Set<string>();
  const uniqueId = (id: unknown, prefix: "s" | "k") => {
    let next = typeof id === "string" && id.length > 0 ? id : newId(prefix);
    while (seen.has(next)) next = newId(prefix);
    seen.add(next);
    return next;
  };

  const segments: EditSegment[] = [];
  const sorted = [...(raw.segments ?? [])]
    .map((s) => ({ ...s, start: finite(s.start, 0), end: finite(s.end, 0) }))
    .sort((a, b) => a.start - b.start);
  for (const s of sorted) {
    const previousEnd = segments.length > 0 ? segments[segments.length - 1].end : 0;
    const start = clamp(Math.max(s.start, previousEnd), 0, duration);
    const end = clamp(s.end, 0, duration);
    if (end - start < MIN_SEGMENT_S - 1e-12) continue;
    segments.push({ id: uniqueId(s.id, "s"), start, end, speed: clamp(finite(s.speed, 1), SPEED_MIN, SPEED_MAX) });
  }
  if (segments.length === 0) segments.push({ id: uniqueId(null, "s"), start: 0, end: duration, speed: 1 });

  const zoom: ZoomKeyframe[] = [...(raw.zoom ?? [])]
    .map((k) => ({
      id: k.id,
      t: clamp(finite(k.t, 0), 0, duration),
      scale: clamp(finite(k.scale, 1), SCALE_MIN, SCALE_MAX),
      cx: clamp(finite(k.cx, 0.5), 0, 1),
      cy: clamp(finite(k.cy, 0.5), 0, 1),
    }))
    .sort((a, b) => a.t - b.t)
    .map((k) => ({ ...k, id: uniqueId(k.id, "k") }));

  const byIndex = new Map((raw.audio ?? []).map((a) => [a.index, a]));
  const audio: AudioTrackEdit[] = media.tracks.map((t) => {
    const a = byIndex.get(t.index);
    return {
      index: t.index,
      included: a ? a.included !== false : true,
      // A missing or NaN gain is read as 0 dB (a corrupt draft must not silence a track);
      // +/-Infinity clamps to the range's ends.
      gainDb: a && typeof a.gainDb === "number" && !Number.isNaN(a.gainDb) ? clamp(a.gainDb, GAIN_MIN_DB, GAIN_MAX_DB) : 0,
    };
  });

  return { version: 1, clipId: media.clipId, segments, zoom, audio };
}

/** Every rule the project breaks, for people; empty when valid. */
export function validateProject(project: EditProject, durationS: number): string[] {
  const errors: string[] = [];
  const segs = project.segments;
  if (project.version !== 1) errors.push(`Unknown project version ${String(project.version)}.`);
  if (segs.length === 0) errors.push("The edit keeps no segment of the clip.");
  segs.forEach((s, i) => {
    const name = `Segment ${i + 1}`;
    if (![s.start, s.end, s.speed].every(Number.isFinite)) errors.push(`${name} has a time or speed that is not a number.`);
    if (s.end - s.start < MIN_SEGMENT_S - 1e-9) errors.push(`${name} is shorter than ${MIN_SEGMENT_S} s.`);
    if (s.start < -1e-9 || s.end > durationS + END_TOLERANCE_S) errors.push(`${name} reaches beyond the clip.`);
    if (s.speed < SPEED_MIN || s.speed > SPEED_MAX) errors.push(`${name} has a speed outside ${SPEED_MIN}x..${SPEED_MAX}x.`);
    if (i > 0 && s.start < segs[i - 1].end - 1e-9) errors.push(`${name} overlaps or comes before the previous one.`);
  });
  project.zoom.forEach((k, i) => {
    const name = `Zoom keyframe ${i + 1}`;
    if (i > 0 && k.t < project.zoom[i - 1].t) errors.push(`${name} is out of order.`);
    if (!(k.scale >= SCALE_MIN && k.scale <= SCALE_MAX)) errors.push(`${name} has a scale outside ${SCALE_MIN}..${SCALE_MAX}.`);
    if (!(k.cx >= 0 && k.cx <= 1 && k.cy >= 0 && k.cy <= 1)) errors.push(`${name} has a position outside the frame.`);
    if (!(k.t >= 0 && k.t <= durationS + END_TOLERANCE_S)) errors.push(`${name} lies beyond the clip.`);
  });
  project.audio.forEach((a) => {
    if (!(a.gainDb >= GAIN_MIN_DB && a.gainDb <= GAIN_MAX_DB)) {
      errors.push(`Track ${a.index} has a gain outside ${GAIN_MIN_DB}..${GAIN_MAX_DB} dB.`);
    }
  });
  const ids = [...segs.map((s) => s.id), ...project.zoom.map((k) => k.id)];
  if (new Set(ids).size !== ids.length) errors.push("Two items share an id.");
  return errors;
}
