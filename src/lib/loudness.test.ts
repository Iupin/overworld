import { afterEach, describe, expect, it, vi } from "vitest";
import type { Clip, ClipLoudnessEvent } from "../types";

let handler: ((e: ClipLoudnessEvent) => void) | null = null;
const unlisten = vi.fn();
vi.mock("../api", () => ({
  normaliseQueue: vi.fn(async () => [4, 5]),
  onClipLoudness: vi.fn(async (h: (e: ClipLoudnessEvent) => void) => {
    handler = h;
    return unlisten;
  }),
}));

import { normaliseQueue } from "../api";
import {
  canNormalise,
  endsWait,
  isFinal,
  loudnessText,
  nextBusy,
  trackLoudness,
  waitForLoudness,
  waitNoticeDue,
} from "./loudness";

const event = (clipId: number, phase: ClipLoudnessEvent["phase"], message: string | null = null): ClipLoudnessEvent => ({
  clipId,
  phase,
  message,
  asked: false,
});

const clip = (over: Partial<Clip> = {}): Clip => ({
  id: 1,
  path: "D:\\Clips\\Ember Run\\a.mp4",
  gameId: "steam:1",
  gameName: "Ember Run",
  name: "a",
  createdAt: 0,
  durationMs: 1000,
  sizeBytes: 1,
  thumbnailPath: null,
  favourite: false,
  tags: [],
  tracks: [{ index: 1, label: "Game", inMix: true }],
  ...over,
});

describe("loudness", () => {
  afterEach(() => {
    handler = null;
    unlisten.mockReset();
  });

  it("counts a clip as busy from queued until it is done, failed or dropped", () => {
    let busy = nextBusy(new Set(), event(1, "queued"));
    expect([...busy]).toEqual([1]);
    expect(nextBusy(busy, event(1, "running"))).toBe(busy);
    busy = nextBusy(busy, event(2, "queued"));
    for (const phase of ["done", "failed", "dropped"] as const) {
      expect([...nextBusy(busy, event(1, phase))]).toEqual([2]);
      expect(isFinal(event(1, phase))).toBe(true);
    }
    expect(isFinal(event(1, "queued"))).toBe(false);
  });

  it("words a clip's loudness for the player", () => {
    expect(loudnessText(clip())).toBe("Not normalised");
    expect(loudnessText(clip({ loudness: { beforeLufs: -31.24, afterLufs: -23 } }))).toBe("−31.2 LUFS → −23.0 LUFS");
    expect(loudnessText(clip({ loudness: { beforeLufs: null, afterLufs: null } }))).toBe("No sound");
    expect(loudnessText(clip({ loudness: { beforeLufs: -23.3, afterLufs: -23.3 } }))).toBe("−23.3 LUFS, no change needed");
    expect(loudnessText(clip({ loudness: { beforeLufs: -60, afterLufs: -60 } }))).toBe(
      "Nearly silent (−60.0 LUFS), left as it is",
    );
  });

  it("offers normalising for clips with sound not yet normalised, imported ones included", () => {
    expect(canNormalise(clip())).toBe(true);
    expect(canNormalise(clip({ loudness: { beforeLufs: -30, afterLufs: -23 } }))).toBe(false);
    expect(canNormalise(clip({ tracks: [] }))).toBe(false);
    expect(canNormalise(clip({ tracks: [], origin: "medal" }))).toBe(true);
  });

  it("follows the backend's queue while tracked and tells a waiter how its clip ended", async () => {
    const stop = trackLoudness();
    const again = trackLoudness();
    await vi.waitFor(() => expect(handler).not.toBeNull());
    expect(normaliseQueue).toHaveBeenCalledTimes(1);
    const ended = waitForLoudness(9);
    handler!(event(9, "queued"));
    handler!(event(9, "running"));
    handler!(event(9, "failed", "[normalise-check] The result was off"));
    await expect(ended).resolves.toMatchObject({ phase: "failed", message: "[normalise-check] The result was off" });
    again();
    expect(unlisten).not.toHaveBeenCalled();
    stop();
    stop();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("ends a wait when the job waits with a reason, and after a timeout when nothing comes", async () => {
    expect(endsWait(event(1, "queued"))).toBe(false);
    expect(endsWait(event(1, "running"))).toBe(false);
    expect(endsWait(event(1, "queued", "This clip is in use; it will be normalised later."))).toBe(true);
    expect(endsWait(event(1, "dropped"))).toBe(true);
    const stop = trackLoudness();
    await vi.waitFor(() => expect(handler).not.toBeNull());
    const waiting = waitForLoudness(3);
    handler!(event(3, "queued"));
    handler!(event(3, "queued", "This clip is in use; it will be normalised later."));
    await expect(waiting).resolves.toMatchObject({ phase: "queued", message: "This clip is in use; it will be normalised later." });
    vi.useFakeTimers();
    try {
      const silent = waitForLoudness(4, 1000);
      vi.advanceTimersByTime(1000);
      await expect(silent).resolves.toBeNull();
      // A late answer finds no waiter (and does no harm).
      handler!(event(4, "done"));
    } finally {
      vi.useRealTimers();
    }
    stop();
  });

  it("tells about a clip's wait once, not at every retry, until the clip's normalisation ends", () => {
    const told = new Set<number>();
    const inUse = "This clip is in use; it will be normalised later.";
    expect(waitNoticeDue(told, event(1, "queued"))).toBe(false);
    expect(waitNoticeDue(told, event(1, "queued", inUse))).toBe(true);
    expect(waitNoticeDue(told, event(1, "running"))).toBe(false);
    for (let retry = 0; retry < 4; retry++) expect(waitNoticeDue(told, event(1, "queued", inUse))).toBe(false);
    // Given up after the last try: already told, so nothing more.
    expect(waitNoticeDue(told, event(1, "dropped", inUse))).toBe(false);
    // A later request for the same clip is told again; another clip has its own.
    expect(waitNoticeDue(told, event(1, "queued", inUse))).toBe(true);
    expect(waitNoticeDue(told, event(2, "queued", inUse))).toBe(true);
    expect(waitNoticeDue(told, event(1, "done"))).toBe(false);
    expect(waitNoticeDue(told, event(1, "queued", inUse))).toBe(true);
    // Given up without an earlier wait notice (e.g. it waited before the app started): told.
    expect(waitNoticeDue(told, event(3, "dropped", inUse))).toBe(true);
  });
});
