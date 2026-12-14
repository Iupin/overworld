// Clip loudness normalisation as the UI sees it: which clips are queued or being normalised
// (from `clip-loudness` events and, once, the backend's queue), a wait for one clip's outcome
// (the Player's "Normalise" button), and the words for a clip's loudness.

import { useSyncExternalStore } from "react";
import { normaliseQueue, onClipLoudness } from "../api";
import { keepListening } from "./listeners";
import type { Clip, ClipLoudnessEvent } from "../types";

/** The clips queued or being normalised after `event`. */
export function nextBusy(busy: ReadonlySet<number>, event: ClipLoudnessEvent): ReadonlySet<number> {
  const queued = event.phase === "queued" || event.phase === "running";
  if (queued === busy.has(event.clipId)) return busy;
  const next = new Set(busy);
  if (queued) next.add(event.clipId);
  else next.delete(event.clipId);
  return next;
}

/** Whether `event` ends the clip's normalisation (it is no longer queued). */
export const isFinal = (event: ClipLoudnessEvent) =>
  event.phase === "done" || event.phase === "failed" || event.phase === "dropped";

/** Whether `event` ends a wait for the clip's normalisation: it ended, or it has to wait (the
 *  clip is in use elsewhere, the drive is full…; the message says why) and is done later. */
export const endsWait = (event: ClipLoudnessEvent) => isFinal(event) || (event.phase === "queued" && event.message !== null);

/** Whether `event` should tell the user why the clip's normalisation waits (a `queued` or
 *  `dropped` event with a reason): only the first time for the clip, not at every retry, until
 *  its normalisation ends. `told` holds the clips told about (updated here). */
export function waitNoticeDue(told: Set<number>, event: ClipLoudnessEvent): boolean {
  const waits = (event.phase === "queued" || event.phase === "dropped") && event.message !== null;
  const due = waits && !told.has(event.clipId);
  if (isFinal(event)) told.delete(event.clipId);
  else if (due) told.add(event.clipId);
  return due;
}

const lufs = (v: number) => `${v.toFixed(1).replace("-", "−")} LUFS`;

/** The Player's "Loudness" line for a clip. */
export function loudnessText(clip: Clip): string {
  const l = clip.loudness;
  if (!l) return "Not normalised";
  if (l.beforeLufs === null || l.afterLufs === null) return "No sound";
  if (l.beforeLufs === l.afterLufs) {
    return l.afterLufs < -45 ? `Nearly silent (${lufs(l.afterLufs)}), left as it is` : `${lufs(l.afterLufs)}, no change needed`;
  }
  return `${lufs(l.beforeLufs)} → ${lufs(l.afterLufs)}`;
}

/** Whether the "Normalise" action is offered for a clip: not yet normalised and with sound
 *  (recorded tracks, or an imported clip, whose one track is normalised). */
export const canNormalise = (clip: Clip) => !clip.loudness && (clip.tracks.length > 0 || clip.origin === "medal");

// ---- the store ----

let busy: ReadonlySet<number> = new Set();
const subscribers = new Set<() => void>();
const waiters = new Map<number, Set<(event: ClipLoudnessEvent) => void>>();
let users = 0;
let stop: (() => void) | null = null;

function publish(next: ReadonlySet<number>) {
  if (next === busy) return;
  busy = next;
  for (const s of subscribers) s();
}

function receive(event: ClipLoudnessEvent) {
  publish(nextBusy(busy, event));
  if (!endsWait(event)) return;
  const waiting = waiters.get(event.clipId);
  waiters.delete(event.clipId);
  waiting?.forEach((w) => w(event));
}

/** Follows the backend's queue while at least one caller wants it; returns the stop. */
export function trackLoudness(): () => void {
  users++;
  if (users === 1) {
    stop = keepListening([onClipLoudness(receive)]);
    normaliseQueue()
      .then((ids) => publish(new Set([...busy, ...ids])))
      .catch(() => {});
  }
  let stopped = false;
  return () => {
    if (stopped) return;
    stopped = true;
    users--;
    if (users === 0) {
      stop?.();
      stop = null;
      publish(new Set());
    }
  };
}

/** The clips queued or being normalised (re-renders as that changes). */
export function useNormalising(): ReadonlySet<number> {
  return useSyncExternalStore(
    (s) => {
      subscribers.add(s);
      return () => subscribers.delete(s);
    },
    () => busy,
  );
}

/** Resolves with the event that ends the wait for clip `id`'s normalisation (see
 *  [`endsWait`]), or with `null` when none came within `timeoutMs`. Call before asking for it,
 *  so the ending cannot be missed. */
export function waitForLoudness(id: number, timeoutMs?: number): Promise<ClipLoudnessEvent | null> {
  return new Promise((resolve) => {
    const set = waiters.get(id) ?? new Set();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const done = (event: ClipLoudnessEvent | null) => {
      clearTimeout(timer);
      set.delete(done);
      if (set.size === 0 && waiters.get(id) === set) waiters.delete(id);
      resolve(event);
    };
    set.add(done);
    waiters.set(id, set);
    if (timeoutMs !== undefined) timer = setTimeout(() => done(null), timeoutMs);
  });
}

/** For tests: feeds an event as if the backend had sent it. */
export const receiveLoudnessEvent = receive;
