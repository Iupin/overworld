// Canvas drawing for the timeline: the ruler, the video lane's filmstrip, the audio lanes'
// waveforms and the zoom lane's scale curve. Each draws only what is visible in [0, width),
// in CSS pixels on a context already scaled to the device pixel ratio. Positions go through
// `snapPx` so canvas edges and the DOM blocks over them land on the same device pixel.

import type { EditorFilmstrip, ZoomKeyframe } from "../types";
import type { TimelineView } from "../model/store";
import { zoomAt } from "../model/zoom";
import { dbToAmplitude, filmstripSlots, peakBetween, type SegBox } from "./layout";
import { formatRulerLabel, rulerTicks } from "./ruler";

export interface Palette {
  accent: string;
  text: string;
  muted: string;
  faint: string;
  hairline: string;
  surface: string;
  warn: string;
  font: string;
}

export const FALLBACK_PALETTE: Palette = {
  accent: "#7aa2f7",
  text: "#f2f2f2",
  muted: "#c4c5c8",
  faint: "#949599",
  hairline: "rgba(242,242,242,0.1)",
  surface: "#111318",
  warn: "#ffb4a2",
  font: "system-ui, sans-serif",
};

/** Rounds a CSS pixel position to the device pixel grid. */
export const snapPx = (x: number, dpr: number) => Math.round(x * dpr) / dpr;

/** Segment blocks are inset this much from the lane's top and bottom, and rounded this much. */
export const BLOCK_INSET = 3;
export const BLOCK_RADIUS = 6;

export interface DrawFrame {
  ctx: CanvasRenderingContext2D;
  width: number;
  height: number;
  dpr: number;
  view: TimelineView;
  palette: Palette;
}

/** The visible span of a box in lane pixels, device-snapped; null when off screen. */
export function boxSpan(box: SegBox, view: TimelineView, width: number, dpr: number): { x0: number; x1: number } | null {
  const x0 = snapPx((box.t0 - view.scrollS) * view.pxPerSecond, dpr);
  const x1 = snapPx((box.t0 + box.len - view.scrollS) * view.pxPerSecond, dpr);
  if (x1 <= 0 || x0 >= width) return null;
  return { x0, x1 };
}

function roundedBox(ctx: CanvasRenderingContext2D, x0: number, x1: number, y0: number, y1: number, r: number) {
  ctx.beginPath();
  const w = x1 - x0;
  const radius = Math.max(0, Math.min(r, w / 2, (y1 - y0) / 2));
  if (typeof ctx.roundRect === "function") ctx.roundRect(x0, y0, w, y1 - y0, radius);
  else ctx.rect(x0, y0, w, y1 - y0);
}

// ---- ruler ----

export function drawRuler(f: DrawFrame, total: number): void {
  const { ctx, width, height, view, palette, dpr } = f;
  ctx.clearRect(0, 0, width, height);
  const pps = view.pxPerSecond;
  const to = view.scrollS + width / pps;
  const ticks = rulerTicks(pps, view.scrollS, to);

  // Past the end of the edit: shaded, so the end is plain to see.
  const xEnd = snapPx((total - view.scrollS) * pps, dpr);
  if (xEnd < width) {
    ctx.fillStyle = palette.text;
    ctx.globalAlpha = 0.04;
    ctx.fillRect(Math.max(0, xEnd), 0, width - Math.max(0, xEnd), height);
    ctx.globalAlpha = 1;
  }

  const line = 1 / dpr;
  ctx.fillStyle = palette.faint;
  for (const t of ticks.minor) {
    const x = snapPx((t - view.scrollS) * pps, dpr);
    if (x < -1 || x > width + 1) continue;
    ctx.fillRect(x, height - 5, line, 5);
  }
  ctx.fillStyle = palette.muted;
  ctx.font = `600 10.5px ${palette.font}`;
  ctx.textBaseline = "top";
  for (const t of ticks.major) {
    const x = snapPx((t - view.scrollS) * pps, dpr);
    if (x < -80 || x > width + 1) continue;
    ctx.fillRect(x, height - 10, line, 10);
    ctx.fillText(formatRulerLabel(t, ticks.step), x + 4, 4);
  }
}

// ---- video lane ----

export interface FilmstripSource {
  image: CanvasImageSource | null;
  strip: EditorFilmstrip | null;
}

export function drawVideoLane(f: DrawFrame, boxes: readonly SegBox[], film: FilmstripSource): void {
  const { ctx, width, height, view, palette, dpr } = f;
  ctx.clearRect(0, 0, width, height);
  const y0 = BLOCK_INSET;
  const y1 = height - BLOCK_INSET;
  const h = y1 - y0;
  const strip = film.strip;
  const slotW = strip && strip.tileHeight > 0 ? Math.max(8, (h * strip.tileWidth) / strip.tileHeight) : 0;
  for (const box of boxes) {
    const span = boxSpan(box, view, width, dpr);
    if (!span) continue;
    ctx.save();
    roundedBox(ctx, span.x0, span.x1, y0, y1, BLOCK_RADIUS);
    ctx.clip();
    ctx.fillStyle = palette.accent;
    ctx.globalAlpha = 0.16;
    ctx.fillRect(span.x0, y0, span.x1 - span.x0, h);
    ctx.globalAlpha = 1;
    if (film.image && strip && slotW > 0) {
      for (const slot of filmstripSlots(box, view, width, slotW, strip)) {
        const col = slot.tile % strip.columns;
        const row = Math.floor(slot.tile / strip.columns);
        ctx.drawImage(
          film.image,
          col * strip.tileWidth,
          row * strip.tileHeight,
          strip.tileWidth,
          strip.tileHeight,
          snapPx(span.x0 + (slot.x - (box.t0 - view.scrollS) * view.pxPerSecond), dpr),
          y0,
          slotW,
          h,
        );
      }
      // A light veil keeps the block's badge and outline readable over any picture.
      ctx.fillStyle = palette.surface;
      ctx.globalAlpha = 0.18;
      ctx.fillRect(span.x0, y0, span.x1 - span.x0, h);
      ctx.globalAlpha = 1;
    }
    ctx.restore();
  }
}

// ---- audio lanes ----

export interface WaveformInput {
  peaks: readonly number[];
  gainDb: number;
  included: boolean;
  selectedId: string | null;
}

export function drawWaveformLane(f: DrawFrame, boxes: readonly SegBox[], wave: WaveformInput): void {
  const { ctx, width, height, view, palette, dpr } = f;
  ctx.clearRect(0, 0, width, height);
  const y0 = BLOCK_INSET;
  const y1 = height - BLOCK_INSET;
  const mid = (y0 + y1) / 2;
  const half = (y1 - y0) / 2 - 2;
  const gain = dbToAmplitude(wave.gainDb);
  const step = 1 / dpr;
  const pps = view.pxPerSecond;
  const colour = wave.included ? palette.accent : palette.faint;

  for (const box of boxes) {
    const span = boxSpan(box, view, width, dpr);
    if (!span) continue;
    ctx.save();
    roundedBox(ctx, span.x0, span.x1, y0, y1, BLOCK_RADIUS);
    ctx.clip();
    ctx.fillStyle = colour;
    ctx.globalAlpha = (wave.included ? 0.1 : 0.05) + (box.id === wave.selectedId ? 0.06 : 0);
    ctx.fillRect(span.x0, y0, span.x1 - span.x0, y1 - y0);

    // One column per device pixel: the loudest peak of the source it covers, stretched by speed.
    const from = Math.max(span.x0, 0);
    const to = Math.min(span.x1, width);
    const xBox = (box.t0 - view.scrollS) * pps;
    const heights: number[] = [];
    for (let x = from; x < to; x += step) {
      const sA = box.start + ((x - xBox) / pps) * box.speed;
      const sB = box.start + ((x + step - xBox) / pps) * box.speed;
      heights.push(Math.min(1, peakBetween(wave.peaks, sA, Math.min(sB, box.end)) * gain) * half);
    }
    ctx.globalAlpha = wave.included ? 0.85 : 0.4;
    ctx.beginPath();
    ctx.moveTo(from, mid);
    heights.forEach((hh, i) => ctx.lineTo(from + i * step, mid - Math.max(hh, step / 2)));
    ctx.lineTo(to, mid);
    for (let i = heights.length - 1; i >= 0; i--) ctx.lineTo(from + i * step, mid + Math.max(heights[i], step / 2));
    ctx.closePath();
    ctx.fill();
    ctx.restore();
  }
  ctx.globalAlpha = 1;
}

// ---- zoom lane ----

/** The scale over time as a thin curve (1× at the bottom, 4× at the top), where keyframes exist. */
export function drawZoomLane(f: DrawFrame, boxes: readonly SegBox[], keyframes: readonly ZoomKeyframe[]): void {
  const { ctx, width, height, view, palette, dpr } = f;
  ctx.clearRect(0, 0, width, height);
  ctx.fillStyle = palette.hairline;
  ctx.fillRect(0, Math.round(height / 2), width, 1 / dpr);
  if (keyframes.length === 0) return;
  const top = 4;
  const bottom = height - 4;
  const yOf = (scale: number) => bottom - ((scale - 1) / 3) * (bottom - top);
  const pps = view.pxPerSecond;
  ctx.strokeStyle = palette.accent;
  ctx.globalAlpha = 0.55;
  ctx.lineWidth = 1.5;
  for (const box of boxes) {
    const span = boxSpan(box, view, width, dpr);
    if (!span) continue;
    const from = Math.max(span.x0, 0);
    const to = Math.min(span.x1, width);
    const xBox = (box.t0 - view.scrollS) * pps;
    ctx.beginPath();
    for (let x = from; x <= to; x += 2) {
      const s = Math.min(box.start + ((x - xBox) / pps) * box.speed, box.end);
      const y = yOf(zoomAt(keyframes, s).scale);
      if (x === from) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.stroke();
  }
  ctx.globalAlpha = 1;
}
