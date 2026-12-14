// Moving the playhead by frames and seconds. Frame steps are SOURCE frames (1 / fps of the
// clip): every press shows the next or previous picture of the clip, also in slow motion,
// where one source frame lasts longer than one timeline frame. Crossing a cut lands on the next
// segment's first frame, or the previous segment's last frame.

import type { EditSegment } from "../types";
import { TIME_EPS } from "./constants";
import { segmentIndexAtTimeline, segmentTimelineStarts, timelineLength, timelineToSource } from "./timeMap";

type Segs = readonly Pick<EditSegment, "start" | "end" | "speed">[];

function stepOne(segs: Segs, t: number, dir: 1 | -1, frame: number): number {
  const starts = segmentTimelineStarts(segs);
  const total = starts[starts.length - 1];
  const i = segmentIndexAtTimeline(segs, t);
  const seg = segs[i];
  const s = timelineToSource(segs, t);
  const next = s + dir * frame;
  if (dir > 0) {
    if (next >= seg.end - TIME_EPS) return i < segs.length - 1 ? starts[i + 1] : total;
    return starts[i] + (next - seg.start) / seg.speed;
  }
  if (next >= seg.start - TIME_EPS) return Math.max(0, starts[i] + (next - seg.start) / seg.speed);
  // Part-way into the first frame: back to the segment's start first.
  if (s - seg.start > TIME_EPS) return starts[i];
  if (i === 0) return 0;
  const prev = segs[i - 1];
  return Math.max(starts[i - 1], starts[i] - frame / prev.speed);
}

/** The timeline time `frames` source frames away from `t` (negative: back), within the timeline. */
export function stepFrames(segs: Segs, t: number, frames: number, fps: number): number {
  if (segs.length === 0 || !(fps > 0)) return t;
  const frame = 1 / fps;
  const dir = frames < 0 ? -1 : 1;
  let at = t;
  for (let n = 0; n < Math.abs(Math.trunc(frames)); n++) at = stepOne(segs, at, dir, frame);
  return at;
}

/** `t` moved by timeline seconds, within the timeline. */
export function stepSeconds(segs: Segs, t: number, seconds: number): number {
  return Math.min(Math.max(t + seconds, 0), timelineLength(segs));
}
