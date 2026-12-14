// The timeline's horizontal view: pixels per second and the time at the left edge, and the
// maths of zooming, scrolling and keeping the playhead in sight. `width` is the lanes' visible
// width in CSS pixels; times are timeline seconds.

import { clamp } from "../model/constants";
import { VIEW_MAX_PX_PER_S, VIEW_MIN_PX_PER_S, type TimelineView } from "../model/store";

/** Room left after the end of the timeline when scrolled or fitted to the end. */
export const END_PAD_PX = 24;
/** The playhead turns the page when it comes this close to the right edge. */
const FOLLOW_MARGIN_PX = 24;
/** While dragging, the view scrolls when the pointer is within this of an edge... */
const EDGE_ZONE_PX = 40;
/** ...by up to this many pixels per frame. */
const EDGE_MAX_STEP_PX = 22;

// The one mapping between timeline time and lane pixels. The ruler, the lanes' items and
// canvases, the playhead, hit-testing, snapping and the scrollbar all go through these.
export const xAtTime = (view: TimelineView, t: number) => (t - view.scrollS) * view.pxPerSecond;
export const timeAtX = (view: TimelineView, x: number) => view.scrollS + x / view.pxPerSecond;

/** Rounds a CSS pixel position to the device pixel grid. */
export const snapPx = (x: number, dpr: number) => Math.round(x * dpr) / dpr;

/** `xAtTime` on the device pixel grid: where things are drawn and placed. */
export const pxAt = (view: TimelineView, t: number, dpr: number) => snapPx(xAtTime(view, t), dpr);

export interface ScrollbarGeometry {
  /** Seconds in view, and the scrollable extent (the timeline, or further when scrolled past). */
  visible: number;
  extent: number;
  thumbW: number;
  /** The thumb's left edge in the track. */
  left: number;
  /** Seconds of scroll per pixel of thumb travel. */
  secondsPerPx: number;
  /** Everything is in view (no thumb needed). */
  full: boolean;
}

export const SCROLLBAR_MIN_THUMB_PX = 24;

/** The scrollbar for a view of `width` lane pixels over `total` seconds, in a `trackW` track. */
export function scrollbarGeometry(view: TimelineView, total: number, width: number, trackW: number): ScrollbarGeometry {
  const visible = Math.max(0, width - END_PAD_PX) / view.pxPerSecond;
  const extent = Math.max(total, view.scrollS + visible);
  const thumbW = extent > 0 ? Math.max(SCROLLBAR_MIN_THUMB_PX, (Math.min(visible, extent) / extent) * trackW) : trackW;
  const room = Math.max(0, trackW - thumbW);
  const travel = Math.max(0, extent - visible);
  const left = travel > 0 ? Math.max(0, Math.min((view.scrollS / travel) * room, room)) : 0;
  return { visible, extent, thumbW, left, secondsPerPx: room > 0 ? travel / room : 0, full: extent <= visible + 1e-6 };
}

/** The zoom that shows the whole timeline: also the furthest one can zoom out. */
export function minPxPerSecond(total: number, width: number): number {
  return clamp((width - END_PAD_PX) / Math.max(total, 0.1), VIEW_MIN_PX_PER_S, VIEW_MAX_PX_PER_S);
}

export const fitView = (total: number, width: number): TimelineView => ({
  pxPerSecond: minPxPerSecond(total, width),
  scrollS: 0,
});

export function maxScroll(total: number, width: number, pxPerSecond: number): number {
  return Math.max(0, total - (width - END_PAD_PX) / pxPerSecond);
}

export function clampScroll(scrollS: number, total: number, width: number, pxPerSecond: number): number {
  return clamp(scrollS, 0, maxScroll(total, width, pxPerSecond));
}

/** A new zoom keeping the time under `anchorX` where it is; bounded by the fit and the maximum. */
export function zoomAround(
  view: TimelineView,
  pxPerSecond: number,
  anchorX: number,
  total: number,
  width: number,
): TimelineView {
  const pps = clamp(pxPerSecond, minPxPerSecond(total, width), VIEW_MAX_PX_PER_S);
  const anchor = timeAtX(view, anchorX);
  return { pxPerSecond: pps, scrollS: clampScroll(anchor - anchorX / pps, total, width, pps) };
}

/**
 * While playing: when the playhead nears the right edge (or is behind the view), the scroll
 * that turns the page so it sits near the left; null when it is in view.
 */
export function followPlayhead(view: TimelineView, t: number, width: number, total: number): number | null {
  const x = xAtTime(view, t);
  if (x >= 0 && x <= width - FOLLOW_MARGIN_PX) return null;
  const next = clampScroll(t - (width * 0.1) / view.pxPerSecond, total, width, view.pxPerSecond);
  return next === view.scrollS ? null : next;
}

/** After a jump (Home, End, a step): the scroll that centres `t` when it is out of view, else null. */
export function revealTime(view: TimelineView, t: number, width: number, total: number): number | null {
  const x = xAtTime(view, t);
  if (x >= 0 && x <= width - END_PAD_PX) return null;
  const next = clampScroll(t - width / 2 / view.pxPerSecond, total, width, view.pxPerSecond);
  return next === view.scrollS ? null : next;
}

/**
 * The scroll that brings `t0..t1` into view with the least movement (its start when it is wider
 * than the view); null when it is already in view. For an item that got keyboard focus.
 */
export function revealRange(view: TimelineView, t0: number, t1: number, width: number, total: number): number | null {
  const usable = Math.max(1, width - END_PAD_PX) / view.pxPerSecond;
  const left = view.scrollS;
  if (t0 >= left - 1e-9 && t1 <= left + usable + 1e-9) return null;
  const want = t1 - t0 > usable || t0 < left ? t0 : t1 - usable;
  const next = clampScroll(want, Math.max(total, t1), width, view.pxPerSecond);
  return Math.abs(next - view.scrollS) < 1e-9 ? null : next;
}

/** Pixels to scroll this frame while dragging at `x`: negative near the left edge, positive near the right. */
export function edgeScrollStep(x: number, width: number): number {
  if (x < EDGE_ZONE_PX) return (-EDGE_MAX_STEP_PX * (EDGE_ZONE_PX - Math.max(x, 0))) / EDGE_ZONE_PX;
  if (x > width - EDGE_ZONE_PX) return (EDGE_MAX_STEP_PX * (Math.min(x, width) - (width - EDGE_ZONE_PX))) / EDGE_ZONE_PX;
  return 0;
}

/** The zoom slider runs 0..1 on a log scale between `min` and `max` px/s. */
export function sliderFromPps(pps: number, min: number, max: number): number {
  if (max <= min) return 0;
  return clamp(Math.log(pps / min) / Math.log(max / min), 0, 1);
}

export function ppsFromSlider(v: number, min: number, max: number): number {
  if (max <= min) return min;
  return min * Math.pow(max / min, clamp(v, 0, 1));
}
