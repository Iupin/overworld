// Test doubles for the preview engine: media elements that "play" when told to advance, and a
// frame scheduler that runs frames on demand. jsdom has no media playback.

import type { FrameScheduler, MediaLike } from "./engine";

export class FakeMedia implements MediaLike {
  currentTime = 0;
  playbackRate = 1;
  preservesPitch = false;
  paused = true;
  seeking = false;
  /** Every currentTime assignment, in order (to tell seeks from playback). */
  seeks: number[] = [];
  playCalls = 0;
  /** Set to make play() reject (autoplay refused). */
  refusePlay = false;
  private listeners = new Map<string, Set<() => void>>();

  constructor() {
    // Record assignments to currentTime as seeks while keeping a plain property for reads.
    let time = 0;
    Object.defineProperty(this, "currentTime", {
      get: () => time,
      set: (v: number) => {
        time = v;
        this.seeks.push(v);
      },
    });
  }

  play(): Promise<void> {
    this.playCalls++;
    if (this.refusePlay) return Promise.reject(new Error("NotAllowedError"));
    this.paused = false;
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

  /** Plays on by `seconds` of wall time (at the playback rate) without counting as a seek. */
  advance(seconds: number): void {
    if (this.paused || this.seeking) return;
    const before = this.seeks.length;
    this.currentTime += seconds * this.playbackRate;
    this.seeks.length = before;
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
