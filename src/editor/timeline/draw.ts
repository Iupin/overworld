// Canvas drawing for the timeline: the ruler, the video lane's filmstrip, the audio lanes'
// waveforms and the zoom lane's scale curve. Each draws only what is visible in [0, width),
// in CSS pixels on a context already scaled to the device pixel ratio. Positions come from the
// view's one time-to-pixel mapping (`pxAt`, view.ts), so canvas edges and the DOM blocks over
// them land on the same device pixel. Nothing is allocated per redraw.

import type { EditorFilmstrip, ZoomKeyframe } from "../types";
import type { TimelineView } from "../model/store";
import { zoomAt } from "../model/zoom";
import { dbToAmplitude, filmstripSlots, type PeakPyramid, type SegBox } from "./layout";
import { formatRulerLabel, placeRulerLabels, rulerTicks } from "./ruler";
import { pxAt, snapPx, xAtTime } from "./view";

export { snapPx };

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
  const x0 = pxAt(view, box.t0, dpr);
  const x1 = pxAt(view, box.t0 + box.len, dpr);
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
  const xEnd = pxAt(view, total, dpr);
  if (xEnd < width) {
    ctx.fillStyle = palette.text;
    ctx.globalAlpha = 0.04;
    ctx.fillRect(Math.max(0, xEnd), 0, width - Math.max(0, xEnd), height);
    ctx.globalAlpha = 1;
  }

  const line = 1 / dpr;
  ctx.fillStyle = palette.faint;
  for (const t of ticks.minor) {
    const x = pxAt(view, t, dpr);
    if (x < -1 || x > width + 1) continue;
    ctx.fillRect(x, height - 5, line, 5);
  }
  ctx.fillStyle = palette.muted;
  ctx.font = `600 10.5px ${palette.font}`;
  ctx.textBaseline = "top";
  const xs = ticks.major.map((t) => pxAt(view, t, dpr));
  const labels = ticks.major.map((t) => formatRulerLabel(t, ticks.step));
  const at = placeRulerLabels(
    xs,
    labels.map((l) => ctx.measureText(l).width),
    width,
  );
  for (let i = 0; i < xs.length; i++) {
    const x = xs[i];
    if (x >= -1 && x <= width + 1) ctx.fillRect(x, height - 10, line, 10);
    const lx = at[i];
    if (lx !== null) ctx.fillText(labels[i], snapPx(lx, dpr), 2);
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
      const xBox = xAtTime(view, box.t0);
      for (const slot of filmstripSlots(box, view, width, slotW, strip)) {
        const col = slot.tile % strip.columns;
        const row = Math.floor(slot.tile / strip.columns);
        // Both edges on the device grid: neighbouring tiles meet on a pixel, no seam.
        const dx0 = snapPx(span.x0 + (slot.x - xBox), dpr);
        const dx1 = snapPx(span.x0 + (slot.x - xBox) + slotW, dpr);
        ctx.drawImage(film.image, col * strip.tileWidth, row * strip.tileHeight, strip.tileWidth, strip.tileHeight, dx0, y0, dx1 - dx0, h);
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
  peaks: PeakPyramid;
  gainDb: number;
  included: boolean;
  selectedId: string | null;
}

/** Column heights, reused across redraws (grown when a wider lane needs more). */
let columns = new Float32Array(2048);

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

    // One column per device pixel: the loudest peak of the source it covers (from the pyramid,
    // a few steps whatever the range), stretched by speed.
    const from = Math.max(span.x0, 0);
    const to = Math.min(span.x1, width);
    const xBox = xAtTime(view, box.t0);
    const n = Math.max(0, Math.ceil((to - from) / step));
    if (columns.length < n) columns = new Float32Array(Math.max(n, columns.length * 2));
    for (let i = 0; i < n; i++) {
      const x = from + i * step;
      const sA = box.start + ((x - xBox) / pps) * box.speed;
      const sB = box.start + ((x + step - xBox) / pps) * box.speed;
      columns[i] = Math.min(1, wave.peaks.max(sA, Math.min(sB, box.end)) * gain) * half;
    }
    ctx.globalAlpha = wave.included ? 0.85 : 0.4;
    ctx.beginPath();
    ctx.moveTo(from, mid);
    for (let i = 0; i < n; i++) ctx.lineTo(from + i * step, mid - Math.max(columns[i], step / 2));
    ctx.lineTo(to, mid);
    for (let i = n - 1; i >= 0; i--) ctx.lineTo(from + i * step, mid + Math.max(columns[i], step / 2));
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
    const xBox = xAtTime(view, box.t0);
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
