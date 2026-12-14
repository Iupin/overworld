// The edit description's limits (design doc, "The edit description"). Same values in Rust.

/** Shortest kept segment, seconds of source. */
export const MIN_SEGMENT_S = 0.1;
export const SPEED_MIN = 0.25;
export const SPEED_MAX = 4;
export const SPEED_PRESETS = [0.25, 0.5, 1, 2, 4] as const;
export const SCALE_MIN = 1;
export const SCALE_MAX = 4;
export const GAIN_MIN_DB = -60;
export const GAIN_MAX_DB = 12;
/** Float noise allowed when comparing times (a boundary hit by a sum still counts as the boundary). */
export const TIME_EPS = 1e-9;
/** Two keyframes closer than this are the same moment. */
export const KEYFRAME_MIN_GAP_S = 1e-3;

/** Slider-driven values are kept to these steps, so float noise never counts as a change. */
export const SPEED_STEP = 0.01;
export const GAIN_STEP_DB = 0.1;
export const ZOOM_STEP = 0.001;
/** `v` rounded to a multiple of `step` (without float tails like 0.30000000000000004). */
export const roundTo = (v: number, step: number) => {
  const r = Number((Math.round(v / step) * step).toFixed(6));
  return r === 0 ? 0 : r;
};

export const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
/** `v` when finite, else `fallback`. */
export const finite = (v: number, fallback: number) => (Number.isFinite(v) ? v : fallback);
