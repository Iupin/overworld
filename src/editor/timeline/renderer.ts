// The timeline's hot path, outside React: positions the lanes' DOM items (segment blocks, trim
// handles, keyframe diamonds, the playhead, the scrollbar thumb) and draws the canvases (ruler,
// filmstrip, waveforms, zoom curve) from the store, at most once per animation frame, only what
// is visible and crisp at the device pixel ratio. Nothing runs while the window is hidden.
//
// React renders the items (which exist, their labels and selected state); this places them.
// After a discrete edit (a delete, a speed preset, undo) the lanes re-flow with a short tween;
// during a drag (an open gesture) they follow at once. Reduced motion: no tween.
//
// While playing, the view turns the page to keep the playhead in sight; after a user seek it
// reveals the playhead if it went out of view (not during a drag: the drag scrolls itself).

import { isDocumentHidden, onVisibilityChange, prefersReducedMotion } from "../../lib/visibility";
import type { EditorState, EditorStore } from "../model/store";
import { timelineLength } from "../model/timeMap";
import {
  drawRuler,
  drawVideoLane,
  drawWaveformLane,
  drawZoomLane,
  FALLBACK_PALETTE,
  type DrawFrame,
  type Palette,
} from "./draw";
import { easeOut, keyframeTimelineTime, layoutSegments, PeakPyramid, tweenLayout, type SegBox } from "./layout";
import { followPlayhead, pxAt, revealTime, scrollbarGeometry } from "./view";

/** How long the lanes take to re-flow after an edit. */
export const RIPPLE_MS = 170;

export type CanvasKind = { kind: "ruler" } | { kind: "video" } | { kind: "zoom" } | { kind: "audio"; index: number };

interface CanvasEntry {
  el: HTMLCanvasElement;
  spec: CanvasKind;
  cssH: number;
}

type Frames = { request(cb: () => void): number; cancel(id: number): void };
const rafFrames: Frames = {
  request: (cb) => (typeof requestAnimationFrame === "function" ? requestAnimationFrame(cb) : (setTimeout(cb, 16) as unknown as number)),
  cancel: (id) => (typeof cancelAnimationFrame === "function" ? cancelAnimationFrame(id) : clearTimeout(id)),
};

const PALETTE_VARS: [keyof Palette, string][] = [
  ["accent", "--ow-accent"],
  ["text", "--ow-text"],
  ["muted", "--ow-text-muted"],
  ["faint", "--ow-text-faint"],
  ["hairline", "--ow-hairline-strong"],
  ["surface", "--ow-surface"],
  ["warn", "--ow-warn"],
];

export class TimelineRenderer {
  private root: HTMLElement | null = null;
  private canvases = new Map<string, CanvasEntry>();
  private width = 0;
  private frame: number | null = null;
  private dirty = true;
  private last: EditorState;
  private target: SegBox[];
  private shown: SegBox[];
  private tween: { from: SegBox[]; startedAt: number } | null = null;
  private revealPending = false;
  private palette: Palette = FALLBACK_PALETTE;
  private paletteStale = true;
  private image: HTMLImageElement | null = null;
  private imageReady = false;
  private snapT: number | null = null;
  private stops: (() => void)[] = [];
  /** Per track, built once: the waveform's max pyramid. */
  private pyramids = new Map<number, PeakPyramid>();
  /** The device pixel ratio the canvases were last sized for. */
  private dpr = 0;
  private canvasSizes: ResizeObserver | null = null;
  /** A pointer drag is in progress (the drag scrolls the view itself). */
  dragging = false;

  constructor(
    private readonly store: EditorStore,
    /** Turns a file path (the filmstrip's) into a URL the page can load. */
    private readonly toUrl: (path: string) => string = (p) => p,
    private readonly frames: Frames = rafFrames,
  ) {
    this.last = store.getState();
    this.target = layoutSegments(this.last.history.present.segments);
    this.shown = this.target;
  }

  start(): void {
    this.stops.push(this.store.subscribe(() => this.onState()));
    // Changes made before subscribing (the first fit happens in a layout effect) count too.
    this.onState();
    this.stops.push(
      onVisibilityChange((visible) => {
        if (visible) this.invalidate();
      }),
    );
    // A theme change restyles the canvases too (once now and once after the cross-fade): one
    // timer, re-armed on each change.
    if (typeof MutationObserver === "function") {
      let timer: ReturnType<typeof setTimeout> | null = null;
      const mo = new MutationObserver(() => {
        this.paletteStale = true;
        this.invalidate();
        if (timer !== null) clearTimeout(timer);
        timer = setTimeout(() => {
          timer = null;
          this.paletteStale = true;
          this.invalidate();
        }, 760);
      });
      mo.observe(document.documentElement, { attributes: true, attributeFilter: ["style", "class", "data-theme"] });
      this.stops.push(() => {
        mo.disconnect();
        if (timer !== null) clearTimeout(timer);
      });
    }
    // A canvas whose height changes (lanes get lower with more tracks) is redrawn at its size.
    if (typeof ResizeObserver === "function") {
      const ro = new ResizeObserver((entries) => {
        for (const entry of entries) {
          for (const c of this.canvases.values()) if (c.el === entry.target) c.cssH = entry.contentRect.height;
        }
        this.invalidate();
      });
      for (const c of this.canvases.values()) ro.observe(c.el);
      this.canvasSizes = ro;
      this.stops.push(() => {
        ro.disconnect();
        this.canvasSizes = null;
      });
    }
    // Moved to a screen with another pixel ratio: redraw crisp at the new one.
    const onResize = () => {
      if ((window.devicePixelRatio || 1) !== this.dpr) this.invalidate();
    };
    window.addEventListener("resize", onResize);
    this.stops.push(() => window.removeEventListener("resize", onResize));
    this.watchDpr();
    const strip = this.last.media.filmstrip;
    if (strip && typeof Image === "function") {
      const img = new Image();
      img.decoding = "async";
      img.onload = () => {
        this.imageReady = true;
        this.invalidate();
      };
      img.src = this.toUrl(strip.path);
      this.image = img;
    }
  }

  /** A media query for the current ratio fires when it changes (no resize event on some moves). */
  private watchDpr(): void {
    if (typeof window.matchMedia !== "function") return;
    const mq = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
    if (!mq || typeof mq.addEventListener !== "function") return;
    const onChange = () => {
      mq.removeEventListener("change", onChange);
      this.invalidate();
      this.watchDpr();
    };
    mq.addEventListener("change", onChange);
    this.stops.push(() => mq.removeEventListener("change", onChange));
  }

  stop(): void {
    for (const s of this.stops.splice(0)) s();
    if (this.frame !== null) this.frames.cancel(this.frame);
    this.frame = null;
    if (this.image) this.image.onload = null;
  }

  setRoot(el: HTMLElement | null): void {
    this.root = el;
    this.invalidate();
  }

  registerCanvas(key: string, el: HTMLCanvasElement | null, spec: CanvasKind): void {
    if (!el) {
      const old = this.canvases.get(key);
      if (old) this.canvasSizes?.unobserve(old.el);
      this.canvases.delete(key);
      return;
    }
    this.canvases.set(key, { el, spec, cssH: el.clientHeight });
    this.canvasSizes?.observe(el);
    this.invalidate();
  }

  setWidth(width: number): void {
    if (width === this.width) return;
    this.width = width;
    for (const c of this.canvases.values()) c.cssH = c.el.clientHeight;
    this.invalidate();
  }

  getWidth(): number {
    return this.width;
  }

  /** The layout as drawn now (mid re-flow included). */
  getShown(): readonly SegBox[] {
    return this.shown;
  }

  /** Shows (or hides with null) the snap guide at a timeline time. */
  setSnap(t: number | null): void {
    if (t === this.snapT) return;
    this.snapT = t;
    this.positionSnap();
  }

  /** Marks everything for redrawing at the next frame. */
  invalidate(): void {
    this.dirty = true;
    this.schedule();
  }

  /** Draws now (after React rendered new items, so they are placed before paint). */
  flush(): void {
    this.onState(); // never paint from an older snapshot than the store's
    if (isDocumentHidden()) return;
    this.paint(performance.now());
  }

  private onState(): void {
    const s = this.store.getState();
    const prev = this.last;
    if (s === prev) return;
    this.last = s;
    const p = s.history.present;
    if (p.segments !== prev.history.present.segments) {
      const next = layoutSegments(p.segments);
      const animate = s.history.gesture === null && !this.dragging && this.width > 0 && !prefersReducedMotion();
      this.tween = animate ? { from: this.shown, startedAt: performance.now() } : null;
      this.target = next;
      if (!animate) this.shown = next;
      this.dirty = true;
    }
    if (
      p !== prev.history.present ||
      s.view !== prev.view ||
      s.selection !== prev.selection
    )
      this.dirty = true;
    if (s.seekSeq !== prev.seekSeq) this.revealPending = true;
    if (s.playhead !== prev.playhead || this.dirty || s.playing) this.schedule();
  }

  private schedule(): void {
    if (this.frame !== null || isDocumentHidden()) return;
    this.frame = this.frames.request(() => {
      this.frame = null;
      this.onFrame();
    });
  }

  private onFrame(): void {
    if (isDocumentHidden()) return;
    const s = this.store.getState();
    // Keep the playhead in sight: page-turn while playing, reveal after a jump.
    if (!this.dragging && this.width > 0) {
      const total = timelineLength(s.history.present.segments);
      let scroll: number | null = null;
      if (s.playing) scroll = followPlayhead(s.view, s.playhead, this.width, total);
      else if (this.revealPending) scroll = revealTime(s.view, s.playhead, this.width, total);
      this.revealPending = false;
      if (scroll !== null) {
        this.store.dispatch({ type: "setView", view: { scrollS: scroll } });
        return; // the change scheduled another frame
      }
    }
    this.revealPending = false;
    this.paint(performance.now());
    if (this.tween) this.schedule();
  }

  private paint(now: number): void {
    this.dpr = window.devicePixelRatio || 1;
    if (this.tween) {
      const f = Math.min(1, (now - this.tween.startedAt) / RIPPLE_MS);
      this.shown = tweenLayout(this.tween.from, this.target, easeOut(f));
      if (f >= 1) this.tween = null;
      this.dirty = true;
    }
    if (this.dirty) {
      this.dirty = false;
      this.positionItems();
      this.drawCanvases();
      this.positionScrollbar();
      this.positionSnap();
    }
    this.positionPlayhead();
  }

  private x(t: number): number {
    return pxAt(this.last.view, t, window.devicePixelRatio || 1);
  }

  private positionItems(): void {
    const root = this.root;
    if (!root) return;
    const byId = new Map(this.shown.map((b) => [b.id, b]));
    root.querySelectorAll<HTMLElement>("[data-tl-seg]").forEach((el) => {
      const b = byId.get(el.dataset.tlSeg ?? "");
      if (!b) return;
      const x0 = this.x(b.t0);
      const x1 = this.x(b.t0 + b.len);
      el.style.transform = `translateX(${x0}px)`;
      el.style.width = `${Math.max(0, x1 - x0)}px`;
      // Too narrow for the badge: it hides rather than spilling over the neighbour.
      el.classList.toggle("is-narrow", x1 - x0 < 34);
    });
    root.querySelectorAll<HTMLElement>("[data-tl-edge]").forEach((el) => {
      const b = byId.get(el.dataset.tlFor ?? "");
      if (!b) return;
      const x = el.dataset.tlEdge === "start" ? this.x(b.t0) : this.x(b.t0 + b.len);
      el.style.transform = `translateX(${x}px)`;
    });
    const zoom = this.last.history.present.zoom;
    const tOf = new Map(zoom.map((k) => [k.id, k.t]));
    root.querySelectorAll<HTMLElement>("[data-tl-kf]").forEach((el) => {
      const s = tOf.get(el.dataset.tlKf ?? "");
      const t = s === undefined ? null : keyframeTimelineTime(this.shown, s);
      el.hidden = t === null; // in a removed range: kept in the project, hidden here
      if (t !== null) el.style.transform = `translateX(${this.x(t)}px)`;
    });
  }

  private positionPlayhead(): void {
    if (!this.root) return;
    const x = this.x(this.last.playhead);
    this.root.querySelectorAll<HTMLElement>("[data-tl-playhead]").forEach((el) => {
      el.style.transform = `translateX(${x}px)`;
    });
  }

  private positionSnap(): void {
    const el = this.root?.querySelector<HTMLElement>("[data-tl-snap]");
    if (!el) return;
    el.hidden = this.snapT === null;
    if (this.snapT !== null) el.style.transform = `translateX(${this.x(this.snapT)}px)`;
  }

  private positionScrollbar(): void {
    const thumb = this.root?.querySelector<HTMLElement>("[data-tl-thumb]");
    const track = thumb?.parentElement;
    if (!thumb || !track || this.width <= 0) return;
    const total = timelineLength(this.last.history.present.segments);
    const g = scrollbarGeometry(this.last.view, total, this.width, track.clientWidth);
    thumb.style.width = `${g.thumbW}px`;
    thumb.style.transform = `translateX(${g.left}px)`;
    track.classList.toggle("is-full", g.full);
  }

  private readPalette(): void {
    if (!this.paletteStale || !this.root) return;
    this.paletteStale = false;
    const probe = document.createElement("span");
    probe.style.cssText = "position:absolute;visibility:hidden;pointer-events:none";
    this.root.append(probe);
    const next = { ...FALLBACK_PALETTE };
    for (const [key, v] of PALETTE_VARS) {
      probe.style.color = `var(${v})`;
      const c = getComputedStyle(probe).color;
      if (c) next[key] = c;
    }
    next.font = getComputedStyle(this.root).fontFamily || FALLBACK_PALETTE.font;
    probe.remove();
    this.palette = next;
  }

  private drawCanvases(): void {
    if (this.width <= 0 || this.canvases.size === 0) return;
    this.readPalette();
    const dpr = window.devicePixelRatio || 1;
    const s = this.last;
    const p = s.history.present;
    const total = timelineLength(p.segments);
    const selectedId = s.selection.kind === "segment" ? s.selection.id : null;
    for (const c of this.canvases.values()) {
      const ctx = c.el.getContext("2d");
      if (!ctx) continue;
      const w = this.width;
      const h = c.cssH || c.el.clientHeight;
      if (h <= 0) continue;
      const bw = Math.round(w * dpr);
      const bh = Math.round(h * dpr);
      if (c.el.width !== bw) c.el.width = bw;
      if (c.el.height !== bh) c.el.height = bh;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      const f: DrawFrame = { ctx, width: w, height: h, dpr, view: s.view, palette: this.palette };
      switch (c.spec.kind) {
        case "ruler":
          drawRuler(f, total);
          break;
        case "video":
          drawVideoLane(f, this.shown, {
            image: this.imageReady ? this.image : null,
            strip: s.media.filmstrip,
          });
          break;
        case "zoom":
          drawZoomLane(f, this.shown, p.zoom);
          break;
        case "audio": {
          const index = c.spec.index;
          const track = s.media.tracks.find((t) => t.index === index);
          const edit = p.audio.find((a) => a.index === index);
          let peaks = this.pyramids.get(index);
          if (!peaks) {
            peaks = new PeakPyramid(track?.peaks ?? []);
            this.pyramids.set(index, peaks);
          }
          drawWaveformLane(f, this.shown, {
            peaks,
            gainDb: edit?.gainDb ?? 0,
            included: edit?.included ?? true,
            selectedId,
          });
          break;
        }
      }
    }
  }
}
