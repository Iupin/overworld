// The live preview: plays the SOURCE clip and makes it behave like the edited result.
//
// - The playhead is timeline time. Within a segment the video plays at the segment's speed;
//   once the source time reaches the segment's end minus half a frame, playback continues with
//   the next segment: a contiguous one (a split) only changes the rate, otherwise the video
//   jumps to its start. At the end of the last segment playback stops (no loop).
// - Each source audio track plays in its own element, at the video's rate with pitch
//   preserved, gain from its dB value (omitted tracks are paused and silent). Tracks re-seek on
//   seeks and jumps, are corrected when more than 40 ms off, and pause while the video stalls
//   or seeks.
// - Zoom: the interpolated view at the current SOURCE time, as a CSS transform string.
// - Frames run (FrameScheduler) only while playing; seeks while paused update at once.
//
// Media elements are abstract (MediaLike), so this is tested with fakes.

import { TIME_EPS } from "../model/constants";
import {
  segmentIndexAtSource,
  segmentIndexAtTimeline,
  sourceToTimelineIn,
  timelineLength,
  timelineToSource,
} from "../model/timeMap";
import { zoomAt, zoomTransform } from "../model/zoom";
import type { AudioTrackEdit, EditProject } from "../types";

/** What the engine uses of an HTMLMediaElement. */
export interface MediaLike {
  currentTime: number;
  playbackRate: number;
  preservesPitch: boolean;
  readonly paused: boolean;
  readonly seeking: boolean;
  play(): Promise<void> | void;
  pause(): void;
  addEventListener(type: string, listener: () => void): void;
  removeEventListener(type: string, listener: () => void): void;
}

export interface FrameScheduler {
  request(cb: () => void): number;
  cancel(handle: number): void;
}

/** Per-track gain (linear) and the audio context's resume (see audioGraph.ts). */
export interface AudioOutput {
  setGain(index: number, gain: number): void;
  resume(): void;
}

export interface EngineCallbacks {
  /** The playhead, timeline seconds: while playing, after seeks and after edits. */
  onTime(t: number): void;
  /** Playback stopped by itself (end of the timeline, refused play) — or started. */
  onPlayingChange(playing: boolean): void;
  /** The zoom transform to apply to the video (only when it changes). */
  onZoom(transform: string): void;
}

export interface EngineOptions {
  video: MediaLike;
  /** By the clip's 1-based track index. */
  audio: Map<number, MediaLike>;
  output?: AudioOutput;
  scheduler: FrameScheduler;
  callbacks: EngineCallbacks;
}

/** A track further off the video than this is re-seeked. */
export const DRIFT_LIMIT_S = 0.04;

export const dbToGain = (db: number) => Math.pow(10, db / 20);
export const trackGain = (a: AudioTrackEdit) => (a.included ? dbToGain(a.gainDb) : 0);

/** Starts `el`; `onRefused` runs when the browser refuses (autoplay rules, no source). */
function playing(el: MediaLike, onRefused: () => void): void {
  const started = el.play() as Promise<void> | undefined;
  started?.catch(onRefused);
}

export const animationFrameScheduler: FrameScheduler = {
  request: (cb) => requestAnimationFrame(() => cb()),
  cancel: (handle) => cancelAnimationFrame(handle),
};

export class PreviewEngine {
  private project: EditProject | null = null;
  private fps = 30;
  private segIndex = 0;
  /** Timeline seconds. */
  private t = 0;
  private wantPlaying = false;
  private stalled = false;
  private frame: number | null = null;
  private lastTransform = "";
  private disposed = false;
  private readonly video: MediaLike;
  private readonly audio: Map<number, MediaLike>;
  private readonly unlisten: (() => void)[] = [];

  constructor(private readonly options: EngineOptions) {
    this.video = options.video;
    this.audio = options.audio;
    for (const el of [this.video, ...this.audio.values()]) el.preservesPitch = true;
    const on = (type: string, fn: () => void) => {
      this.video.addEventListener(type, fn);
      this.unlisten.push(() => this.video.removeEventListener(type, fn));
    };
    on("waiting", () => {
      this.stalled = true;
      this.pauseAudio();
    });
    on("playing", () => {
      this.stalled = false;
      this.syncAudio(this.video.currentTime, true);
    });
    on("seeking", () => {
      if (this.wantPlaying) this.pauseAudio();
    });
    on("seeked", () => this.syncAudio(this.video.currentTime, true));
    // Backups for a throttled frame loop.
    on("timeupdate", () => this.wantPlaying && this.check());
    on("ended", () => this.wantPlaying && this.check());
  }

  get playing(): boolean {
    return this.wantPlaying;
  }

  private get segments() {
    return this.project?.segments ?? [];
  }

  private get halfFrame() {
    return 0.5 / this.fps;
  }

  /** A new edit. Keeps the picture where it is still kept (the playhead moves to it); otherwise
   *  shows what is now at the playhead's timeline time. */
  setProject(project: EditProject, fps: number): void {
    const first = this.project === null;
    this.project = project;
    this.fps = fps > 0 ? fps : 30;
    for (const a of project.audio) this.options.output?.setGain(a.index, trackGain(a));
    if (first) {
      this.seek(this.t);
      return;
    }
    const s = this.video.currentTime;
    const i = segmentIndexAtSource(project.segments, s);
    const segs = project.segments;
    if (i >= 0 && s < segs[i].end - this.halfFrame) {
      this.segIndex = i;
      this.t = sourceToTimelineIn(segs, i, s);
      this.applyRate();
      this.syncAudio(s, true);
      this.updateZoom(s);
      this.options.callbacks.onTime(this.t);
    } else {
      this.seek(Math.min(this.t, timelineLength(segs)));
    }
  }

  /** Moves to timeline time `t` (clamped). */
  seek(t: number): void {
    const segs = this.segments;
    if (segs.length === 0) return;
    const total = timelineLength(segs);
    this.t = Math.min(Math.max(Number.isFinite(t) ? t : 0, 0), total);
    this.segIndex = segmentIndexAtTimeline(segs, this.t);
    const s = timelineToSource(segs, this.t);
    this.applyRate();
    this.video.currentTime = s;
    this.syncAudio(s, true);
    this.updateZoom(s);
    this.options.callbacks.onTime(this.t);
  }

  play(): void {
    if (this.disposed || this.wantPlaying || this.segments.length === 0) return;
    if (this.t >= timelineLength(this.segments) - TIME_EPS) this.seek(0);
    this.wantPlaying = true;
    this.options.output?.resume();
    this.applyRate();
    playing(this.video, () => {
      if (!this.wantPlaying) return;
      this.stop();
      this.options.callbacks.onPlayingChange(false);
    });
    this.syncAudio(this.video.currentTime, true);
    this.schedule();
  }

  pause(): void {
    if (!this.wantPlaying) return;
    this.stop();
    this.options.callbacks.onTime(this.t);
  }

  dispose(): void {
    this.stop();
    this.disposed = true;
    for (const off of this.unlisten.splice(0)) off();
  }

  private stop(): void {
    this.wantPlaying = false;
    if (this.frame !== null) this.options.scheduler.cancel(this.frame);
    this.frame = null;
    this.video.pause();
    this.pauseAudio();
  }

  private schedule(): void {
    if (this.frame !== null || !this.wantPlaying) return;
    this.frame = this.options.scheduler.request(() => {
      this.frame = null;
      if (!this.wantPlaying) return;
      this.check();
      this.schedule();
    });
  }

  /** One step of playback: segment changes, the end, the playhead, zoom and audio drift. */
  private check(): void {
    const segs = this.segments;
    if (segs.length === 0) return;
    let s = this.video.currentTime;
    let seg = segs[this.segIndex];
    while (s >= seg.end - this.halfFrame) {
      if (this.segIndex >= segs.length - 1) {
        this.t = timelineLength(segs);
        this.stop();
        this.updateZoom(seg.end);
        this.options.callbacks.onTime(this.t);
        this.options.callbacks.onPlayingChange(false);
        return;
      }
      const next = segs[this.segIndex + 1];
      this.segIndex++;
      const contiguous = Math.abs(next.start - seg.end) <= TIME_EPS;
      seg = next;
      this.applyRate();
      if (!contiguous) {
        s = next.start;
        this.video.currentTime = s;
        this.syncAudio(s, true);
        break;
      }
    }
    this.t = sourceToTimelineIn(segs, this.segIndex, s);
    this.updateZoom(s);
    this.syncAudio(s, false);
    this.options.callbacks.onTime(this.t);
  }

  private rate(): number {
    return this.segments[this.segIndex]?.speed ?? 1;
  }

  private applyRate(): void {
    const rate = this.rate();
    if (this.video.playbackRate !== rate) this.video.playbackRate = rate;
  }

  private included(index: number): boolean {
    return this.project?.audio.find((a) => a.index === index)?.included ?? false;
  }

  /** Brings the included tracks to source time `s` (always when `force`, else only past the
   *  drift limit) at the video's rate; plays them when the video is playing, else pauses. */
  private syncAudio(s: number, force: boolean): void {
    const rate = this.rate();
    const run = this.wantPlaying && !this.stalled && !this.video.seeking;
    for (const [index, el] of this.audio) {
      if (!this.included(index)) {
        if (!el.paused) el.pause();
        continue;
      }
      if (el.playbackRate !== rate) el.playbackRate = rate;
      if (!el.seeking && Math.abs(el.currentTime - s) > (force ? 1e-3 : DRIFT_LIMIT_S)) el.currentTime = s;
      if (run && el.paused) {
        playing(el, () => {});
      } else if (!run && !el.paused) {
        el.pause();
      }
    }
  }

  private pauseAudio(): void {
    for (const el of this.audio.values()) if (!el.paused) el.pause();
  }

  private updateZoom(s: number): void {
    const transform = zoomTransform(zoomAt(this.project?.zoom ?? [], s));
    if (transform === this.lastTransform) return;
    this.lastTransform = transform;
    this.options.callbacks.onZoom(transform);
  }
}
