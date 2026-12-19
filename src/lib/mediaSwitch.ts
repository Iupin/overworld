// The library's videos / all / screenshots switch: which stop a pointer position or a key
// goes to. Pure. The switch is always drawn left to right (videos on the left), whatever the
// page's text direction, so only the position within the track's box counts.

import type { MediaFilter } from "./items";

/** The stops, left to right. The middle one is the default. */
export const MEDIA_STOPS: readonly MediaFilter[] = ["videos", "all", "screenshots"];

export type StopIndex = 0 | 1 | 2;

/** The track's box on screen: its left edge and width, and how far inside its edges the end
 *  stops' centres sit (the knob's radius plus padding). */
export interface TrackBox {
  left: number;
  width: number;
  inset: number;
}

/** Where `x` is between the end stops' centres: 0 (left stop) .. 1 (right stop), clamped;
 *  0.5 for a track without room. */
export function trackFraction(x: number, box: TrackBox): number {
  const span = box.width - 2 * box.inset;
  if (!(span > 0) || !Number.isFinite(x)) return 0.5;
  return Math.min(1, Math.max(0, (x - box.left - box.inset) / span));
}

/** The stop nearest to `x`: a click goes there, never cycles. A point exactly between two
 *  stops goes to the middle stop; beyond an end, to that end. */
export function stopAt(x: number, box: TrackBox): StopIndex {
  const t = trackFraction(x, box);
  if (t < 0.25) return 0;
  if (t > 0.75) return 2;
  return 1;
}

/** The stop a key moves to from `from`: Left / Up one to the left, Right / Down one to the
 *  right (no wrapping, like a real switch), Home / End to the ends; null for other keys. */
export function stepStop(from: StopIndex, key: string): StopIndex | null {
  switch (key) {
    case "ArrowLeft":
    case "ArrowUp":
      return Math.max(0, from - 1) as StopIndex;
    case "ArrowRight":
    case "ArrowDown":
      return Math.min(2, from + 1) as StopIndex;
    case "Home":
      return 0;
    case "End":
      return 2;
    default:
      return null;
  }
}
