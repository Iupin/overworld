// The live preview: plays the SOURCE clip and makes it behave like the edited result.
//
// - The playhead is timeline time. Within a segment the video plays at the segment's speed;
//   once the source time reaches the segment's end minus half a frame, playback continues with
//   the next segment: a contiguous one (a split) only changes the rate, otherwise the video
//   jumps to its start. Before a jump the check looks one display frame ahead (scaled by the
//   rate), so at 2-4x removed frames do not flash before the seek. At the end of the last
//   segment, or when the video ends, playback stops (no loop).
// - Each source audio track plays in its own element, at the video's rate with pitch
//   preserved, gain from its dB value (omitted tracks are paused and silent).
//     * Seeks and jumps of the video re-seek the tracks that are off by more than 40 ms of
//       REAL time (source drift divided by the rate).
//     * While playing, a drift up to 0.5 s of real time is corrected by nudging the track's
//       rate a few per cent; only a larger one re-seeks, and after any seek of a track its
//       drift is not looked at until it has started again ("playing"/"seeked") plus 250 ms. A
//       slow-starting element therefore cannot cause a seek loop.
//     * Edits that do not move the picture or change the rate under the playhead (gain,
//       include, zoom) apply live without seeking; a newly included track is seeked alone.
//     * A track whose file fails is marked unavailable (reported once) and left alone; a track
//       shorter than the video is left alone past its end.
//     * Tracks pause while the video stalls or seeks; the audio output is suspended while
//       nothing plays.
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
import type { AudioTrackEdit, EditProject, EditSegment } from "../types";

/** What the engine uses of an HTMLMediaElement. */
export interface MediaLike {
  currentTime: number;
  playbackRate: number;
  preservesPitch: boolean;
  readonly paused: boolean;
  readonly seeking: boolean;
  /** Seconds; NaN until known. */
  readonly duration: number;
  play(): Promise<void> | void;
  pause(): void;
  addEventListener(type: string, listener: () => void): void;
  removeEventListener(type: string, listener: () => void): void;
}

export interface FrameScheduler {
  request(cb: () => void): number;
  cancel(handle: number): void;
}

/** Per-track gain (linear) and the audio context's state (see audioGraph.ts). */
export interface AudioOutput {
  setGain(index: number, gain: number): void;
  resume(): void;
  suspend(): void;
}

export interface EngineCallbacks {
  /** The playhead, timeline seconds: while playing, after seeks and after edits. */
  onTime(t: number): void;
  /** Playback stopped by itself (end of the timeline, refused play). */
  onPlayingChange(playing: boolean): void;
  /** The zoom transform to apply to the video (only when it changes). */
  onZoom(transform: string): void;
  /** A track's file could not be loaded; reported once per track. */
  onTrackUnavailable?(index: number): void;
}

export interface EngineOptions {
  video: MediaLike;
  /** By the clip's 1-based track index. */
  audio: Map<number, MediaLike>;
  output?: AudioOutput;
  scheduler: FrameScheduler;
  callbacks: EngineCallbacks;
  /** Wall clock in ms (default performance.now). */
  now?: () => number;
}

/** A track further off the video than this (real seconds) is corrected. */
export const DRIFT_LIMIT_S = 0.04;
/** Nudging stops once a track is this close again (real seconds). */
const DRIFT_SETTLED_S = 0.01;
/** Beyond this (real seconds) a playing track is re-seeked instead of nudged. */
export const SEEK_DRIFT_S = 0.5;
/** Largest rate nudge, as a fraction of the rate. */
const MAX_NUDGE = 0.08;
/** After a track (re)starts, its drift is left alone this long (ms). */
export const SETTLE_MS = 250;
/** A track that never reports its start is looked at again after this (ms). */
const SETTLE_LIMIT_MS = 2000;
/** One display frame (s), for looking ahead before a cut. */
const DISPLAY_FRAME_S = 1 / 60;

export const dbToGain = (db: number) => Math.pow(10, db / 20);
export const trackGain = (a: AudioTrackEdit) => (a.included ? dbToGain(a.gainDb) : 0);

export const animationFrameScheduler: FrameScheduler = {
  request: (cb) => requestAnimationFrame(() => cb()),
  cancel: (handle) => cancelAnimationFrame(handle),
};

/** Starts `el`; `onRefused` runs when the browser refuses (autoplay rules, no source). */
function start(el: MediaLike, onRefused: () => void): void {
  const started = el.play() as Promise<void> | undefined;
  started?.catch(onRefused);
}

interface Track {
  el: MediaLike;
  included: boolean;
  failed: boolean;
  /** Seeked or started, not yet reported back ("playing"/"seeked"); since (ms). */
  settlingSince: number | null;
  /** No drift checks before this (ms). */
  settledAt: number;
  nudging: boolean;
}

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
  private readonly tracks = new Map<number, Track>();
  private readonly unlisten: (() => void)[] = [];
  private readonly now: () => number;

  constructor(private readonly options: EngineOptions) {
    this.video = options.video;
    this.now = options.now ?? (() => performance.now());
    this.video.preservesPitch = true;
    const listen = (el: MediaLike, type: string, fn: () => void) => {
      el.addEventListener(type, fn);
      this.unlisten.push(() => el.removeEventListener(type, fn));
    };
    for (const [index, el] of options.audio) {
      el.preservesPitch = true;
      const track: Track = { el, included: false, failed: false, settlingSince: null, settledAt: 0, nudging: false };
      this.tracks.set(index, track);
      const settled = () => {
        if (track.settlingSince === null) return;
        track.settlingSince = null;
        track.settledAt = this.now() + SETTLE_MS;
      };
      listen(el, "playing", settled);
      listen(el, "seeked", settled);
      listen(el, "error", () => {
        if (track.failed) return;
        track.failed = true;
        if (!el.paused) el.pause();
        options.callbacks.onTrackUnavailable?.(index);
      });
    }
    listen(this.video, "waiting", () => {
      this.stalled = true;
      this.pauseAudio();
    });
    listen(this.video, "playing", () => {
      this.stalled = false;
      this.syncAudio(this.video.currentTime, "seek");
    });
    listen(this.video, "seeking", () => {
      if (this.wantPlaying) this.pauseAudio();
    });
    listen(this.video, "seeked", () => this.syncAudio(this.video.currentTime, "seek"));
    // A backup for a throttled frame loop.
    listen(this.video, "timeupdate", () => this.wantPlaying && this.check());
    // The file may end before the probed length: that is the end of the timeline.
    listen(this.video, "ended", () => this.wantPlaying && this.finish());
  }

  get playing(): boolean {
    return this.wantPlaying;
  }

  private get segments(): EditSegment[] {
    return this.project?.segments ?? [];
  }

  private get halfFrame() {
    return 0.5 / this.fps;
  }

  /**
   * A new edit. Gains, inclusion and zoom apply at once without seeking. When the picture is
   * still kept, it stays (the playhead moves to it; only the rate follows a speed change);
   * otherwise the preview shows what is now at the playhead's timeline time.
   */
  setProject(project: EditProject, fps: number): void {
    const first = this.project === null;
    this.project = project;
    this.fps = fps > 0 ? fps : 30;
    for (const a of project.audio) this.options.output?.setGain(a.index, trackGain(a));
    if (first) {
      for (const [index, track] of this.tracks) track.included = this.isIncluded(index);
      this.seek(this.t);
      return;
    }
    const s = this.video.currentTime;
    const segs = project.segments;
    const i = segmentIndexAtSource(segs, s);
    if (i >= 0 && s < segs[i].end - this.halfFrame) {
      this.segIndex = i;
      this.t = sourceToTimelineIn(segs, i, s);
      this.applyRate();
      this.updateTracks(s);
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
    this.syncAudio(s, "seek");
    this.updateZoom(s);
    this.options.callbacks.onTime(this.t);
  }

  play(): void {
    if (this.disposed || this.wantPlaying || this.segments.length === 0) return;
    if (this.t >= timelineLength(this.segments) - TIME_EPS) this.seek(0);
    this.wantPlaying = true;
    this.options.output?.resume();
    this.applyRate();
    start(this.video, () => {
      if (!this.wantPlaying) return;
      this.stop();
      this.options.callbacks.onPlayingChange(false);
    });
    this.syncAudio(this.video.currentTime, "seek");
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
    this.options.output?.suspend();
  }

  /** The end of the timeline: stop there and say so. */
  private finish(): void {
    const segs = this.segments;
    this.t = timelineLength(segs);
    this.stop();
    if (segs.length > 0) this.updateZoom(segs[segs.length - 1].end);
    this.options.callbacks.onTime(this.t);
    this.options.callbacks.onPlayingChange(false);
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
    for (;;) {
      const last = this.segIndex >= segs.length - 1;
      const next = last ? null : segs[this.segIndex + 1];
      const contiguous = next !== null && Math.abs(next.start - seg.end) <= TIME_EPS;
      // Before a seek (and at the very end) look one display frame ahead, scaled by the rate.
      const ahead = contiguous ? 0 : seg.speed * DISPLAY_FRAME_S;
      if (s < seg.end - this.halfFrame - ahead) break;
      if (!next) {
        this.finish();
        return;
      }
      this.segIndex++;
      seg = next;
      this.applyRate();
      if (!contiguous) {
        s = next.start;
        this.video.currentTime = s;
        this.syncAudio(s, "seek");
        break;
      }
    }
    this.t = sourceToTimelineIn(segs, this.segIndex, s);
    this.updateZoom(s);
    this.syncAudio(s, "drift");
    this.options.callbacks.onTime(this.t);
  }

  private rate(): number {
    return this.segments[this.segIndex]?.speed ?? 1;
  }

  private applyRate(): void {
    const rate = this.rate();
    if (this.video.playbackRate !== rate) this.video.playbackRate = rate;
  }

  private isIncluded(index: number): boolean {
    return this.project?.audio.find((a) => a.index === index)?.included ?? false;
  }

  /** After an edit: newly included tracks are seeked (alone), the rest only follow the rate. */
  private updateTracks(s: number): void {
    for (const [index, track] of this.tracks) {
      const included = this.isIncluded(index);
      const added = included && !track.included;
      track.included = included;
      this.syncTrack(track, s, added ? "seek" : "drift");
    }
  }

  private syncAudio(s: number, mode: "seek" | "drift"): void {
    for (const [index, track] of this.tracks) {
      track.included = this.isIncluded(index);
      this.syncTrack(track, s, mode);
    }
  }

  /**
   * Brings one track to source time `s` at the video's rate; plays it when the video plays.
   * "seek": after the video moved; re-seeks the track when it is more than 40 ms (real) off.
   * "drift": while playing; nudges small drift, re-seeks only a large one, waits while a
   * track is starting.
   */
  private syncTrack(track: Track, s: number, mode: "seek" | "drift"): void {
    const el = track.el;
    const rate = this.rate();
    const run = this.wantPlaying && !this.stalled && !this.video.seeking;
    const pastEnd = Number.isFinite(el.duration) && el.duration > 0 && s >= el.duration - 0.02;
    if (!track.included || track.failed || pastEnd) {
      if (!el.paused) el.pause();
      return;
    }
    if (!run) {
      if (!el.paused) el.pause();
      if (el.playbackRate !== rate) el.playbackRate = rate;
      if (mode === "seek" && !el.seeking && Math.abs(el.currentTime - s) / rate > DRIFT_LIMIT_S) el.currentTime = s;
      track.nudging = false;
      return;
    }
    const now = this.now();
    const drift = (el.currentTime - s) / rate; // real seconds; > 0: the track is ahead
    let seeked = false;
    if (mode === "seek") {
      if (!el.seeking && Math.abs(drift) > DRIFT_LIMIT_S) {
        el.currentTime = s;
        seeked = true;
      }
    } else {
      const settling = track.settlingSince !== null && now - track.settlingSince < SETTLE_LIMIT_MS;
      if (!settling && now >= track.settledAt && !el.seeking && !el.paused) {
        if (Math.abs(drift) > SEEK_DRIFT_S) {
          el.currentTime = s;
          seeked = true;
        } else if (Math.abs(drift) > DRIFT_LIMIT_S || (track.nudging && Math.abs(drift) > DRIFT_SETTLED_S)) {
          track.nudging = true;
          const nudge = Math.max(-MAX_NUDGE, Math.min(MAX_NUDGE, drift * 2));
          const nudged = rate * (1 - nudge);
          if (el.playbackRate !== nudged) el.playbackRate = nudged;
        } else {
          track.nudging = false;
        }
      }
    }
    if (seeked) {
      track.nudging = false;
      track.settlingSince = now;
    }
    if (!track.nudging && el.playbackRate !== rate) el.playbackRate = rate;
    if (el.paused) {
      if (!seeked) track.settlingSince = now;
      start(el, () => {});
    }
  }

  private pauseAudio(): void {
    for (const t of this.tracks.values()) if (!t.el.paused) t.el.pause();
  }

  private updateZoom(s: number): void {
    const transform = zoomTransform(zoomAt(this.project?.zoom ?? [], s));
    if (transform === this.lastTransform) return;
    this.lastTransform = transform;
    this.options.callbacks.onZoom(transform);
  }
}
