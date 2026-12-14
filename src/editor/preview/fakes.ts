// Test doubles for the preview engine: media elements that "play" when told to advance, and a
// frame scheduler that runs frames on demand. jsdom has no media playback.
//
// A FakeMedia can model start-up latency (`startDelay`, wall seconds): after play() or a seek
// while playing, its clock stands still that long, then it fires "playing" and moves on, like
// a real <audio> prerolling.

import type { FrameScheduler, MediaLike } from "./engine";

export class FakeMedia implements MediaLike {
  playbackRate = 1;
  preservesPitch = false;
  paused = true;
  seeking = false;
  duration = Number.NaN;
  /** Wall seconds of preroll after each start or seek while playing. */
  startDelay = 0;
  /** Every currentTime assignment, in order (to tell seeks from playback). */
  seeks: number[] = [];
  playCalls = 0;
  /** Set to make play() reject (autoplay refused, no source). */
  refusePlay = false;
  private time = 0;
  private stallLeft = 0;
  private listeners = new Map<string, Set<() => void>>();

  get currentTime(): number {
    return this.time;
  }

  set currentTime(v: number) {
    this.time = v;
    this.seeks.push(v);
    if (!this.paused) this.preroll();
  }

  play(): Promise<void> {
    this.playCalls++;
    if (this.refusePlay) return Promise.reject(new Error("NotAllowedError"));
    if (this.paused) {
      this.paused = false;
      this.preroll();
    }
    return Promise.resolve();
  }

  pause(): void {
    this.paused = true;
  }

  addEventListener(type: string, listener: () => void): void {
    const set = this.listeners.get(type) ?? new Set();
    set.add(listener);
    this.listeners.set(type, set);
  }

  removeEventListener(type: string, listener: () => void): void {
    this.listeners.get(type)?.delete(listener);
  }

  emit(type: string): void {
    for (const l of [...(this.listeners.get(type) ?? [])]) l();
  }

  listenerCount(): number {
    let n = 0;
    for (const set of this.listeners.values()) n += set.size;
    return n;
  }

  private preroll(): void {
    this.stallLeft = this.startDelay;
    if (this.stallLeft <= 0) this.emit("playing");
  }

  /** Plays on by `seconds` of wall time (at the playback rate) without counting as a seek. */
  advance(seconds: number): void {
    if (this.paused || this.seeking) return;
    let left = seconds;
    if (this.stallLeft > 0) {
      const used = Math.min(this.stallLeft, left);
      this.stallLeft -= used;
      left -= used;
      if (this.stallLeft > 0) return;
      this.emit("playing");
    }
    this.time += left * this.playbackRate;
  }
}

export class FakeScheduler implements FrameScheduler {
  private next = 1;
  private queue = new Map<number, () => void>();

  request(cb: () => void): number {
    const id = this.next++;
    this.queue.set(id, cb);
    return id;
  }

  cancel(handle: number): void {
    this.queue.delete(handle);
  }

  get pending(): number {
    return this.queue.size;
  }

  /** Runs the frame callbacks queued so far. */
  runFrame(): void {
    const due = [...this.queue.values()];
    this.queue.clear();
    for (const cb of due) cb();
  }
}

/** A wall clock in milliseconds that only moves when told. */
export class FakeClock {
  ms = 0;
  now = () => this.ms;
}
