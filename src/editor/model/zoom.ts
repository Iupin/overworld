// Zoom between keyframes (design doc rules; identical in Rust): linear interpolation of scale,
// cx, cy in SOURCE time; before the first keyframe the first applies, after the last the last.
// The interpolated view is then clamped so it never shows outside the frame: scale to 1..4,
// and the centre to [0.5 / scale, 1 - 0.5 / scale] on each axis. (Clamping happens after
// interpolation, not on the keyframes, so an interpolation end outside the frame still pulls.)
// Several keyframes at the same time: the later one applies from that time on.

import type { ZoomKeyframe } from "../types";
import { clamp, finite, SCALE_MAX, SCALE_MIN } from "./constants";

export interface ZoomView {
  scale: number;
  cx: number;
  cy: number;
}

/** What the maths needs of a keyframe (vectors carry no ids). */
export type KeyframeValues = Pick<ZoomKeyframe, "t" | "scale" | "cx" | "cy">;

export const NO_ZOOM: ZoomView = Object.freeze({ scale: 1, cx: 0.5, cy: 0.5 });

/** The view clamped so that it stays inside the frame. */
export function clampView(v: ZoomView): ZoomView {
  const scale = clamp(finite(v.scale, 1), SCALE_MIN, SCALE_MAX);
  const half = 0.5 / scale;
  return {
    scale,
    cx: clamp(finite(v.cx, 0.5), half, 1 - half),
    cy: clamp(finite(v.cy, 0.5), half, 1 - half),
  };
}

const view = (k: KeyframeValues): ZoomView => ({ scale: k.scale, cx: k.cx, cy: k.cy });

/** The view at source time `t`. `keyframes` ascending by `t`. */
export function zoomAt(keyframes: readonly KeyframeValues[], t: number): ZoomView {
  const n = keyframes.length;
  if (n === 0) return { ...NO_ZOOM };
  if (t < keyframes[0].t) return clampView(view(keyframes[0]));
  // The last keyframe at or before t: of several at the same time, the later one applies there.
  let i = 0;
  while (i < n - 1 && keyframes[i + 1].t <= t) i++;
  if (i === n - 1) return clampView(view(keyframes[n - 1]));
  const a = keyframes[i];
  const b = keyframes[i + 1];
  const f = b.t > a.t ? (t - a.t) / (b.t - a.t) : 1;
  const mix = (x: number, y: number) => x + (y - x) * f;
  return clampView({ scale: mix(a.scale, b.scale), cx: mix(a.cx, b.cx), cy: mix(a.cy, b.cy) });
}

const percent = (fraction: number) => {
  const v = Math.round(fraction * 1e6) / 1e4;
  return `${v === 0 ? 0 : v}%`;
};

/**
 * The CSS transform that shows `v` for a video filling its box, with `transform-origin: 0 0`:
 * scaled by `scale`, then moved so the frame point (cx, cy) sits at the box's centre.
 */
export function zoomTransform(v: ZoomView): string {
  const tx = 0.5 - v.cx * v.scale;
  const ty = 0.5 - v.cy * v.scale;
  return `translate(${percent(tx)}, ${percent(ty)}) scale(${Math.round(v.scale * 1e4) / 1e4})`;
}
