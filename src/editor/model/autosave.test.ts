import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { EditProject } from "../types";
import { createDraftAutosave } from "./autosave";

const p = (end: number): EditProject => ({
  version: 1,
  clipId: 7,
  segments: [{ id: "a", start: 0, end, speed: 1 }],
  zoom: [],
  audio: [],
});

describe("draft autosave", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("saves once, a while after the last change", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const discard = vi.fn().mockResolvedValue(undefined);
    const initial = p(30);
    const a = createDraftAutosave({ initial, hasDraft: false, save, discard, delayMs: 500 });
    a.update(initial, true);
    a.update(p(20), false);
    await vi.advanceTimersByTimeAsync(300);
    a.update(p(10), false);
    await vi.advanceTimersByTimeAsync(300);
    expect(save).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(300);
    expect(save).toHaveBeenCalledTimes(1);
    expect(save).toHaveBeenCalledWith(p(10));
    expect(discard).not.toHaveBeenCalled();
    a.dispose();
  });

  it("saves nothing while the project is unchanged", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const discard = vi.fn().mockResolvedValue(undefined);
    const initial = p(30);
    const a = createDraftAutosave({ initial, hasDraft: false, save, discard, delayMs: 500 });
    a.update(initial, true);
    a.update(p(30), true);
    await vi.advanceTimersByTimeAsync(2000);
    expect(save).not.toHaveBeenCalled();
    expect(discard).not.toHaveBeenCalled();
    a.dispose();
  });

  it("does not save the draft it was opened with again", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const initial = p(12);
    const a = createDraftAutosave({ initial, hasDraft: true, save, discard: vi.fn(), delayMs: 500 });
    a.update(initial, false);
    await vi.advanceTimersByTimeAsync(2000);
    expect(save).not.toHaveBeenCalled();
    a.dispose();
  });

  it("removes a saved draft when the edit goes back to unchanged, and cancels a pending save", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const discard = vi.fn().mockResolvedValue(undefined);
    const a = createDraftAutosave({ initial: p(12), hasDraft: true, save, discard, delayMs: 500 });
    a.update(p(11), false);
    a.update(p(30), true);
    await vi.advanceTimersByTimeAsync(2000);
    expect(save).not.toHaveBeenCalled();
    expect(discard).toHaveBeenCalledWith(7);
    expect(a.hasDraft()).toBe(false);
    a.dispose();
  });

  it("flushes a pending save at once", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save, discard: vi.fn(), delayMs: 500 });
    a.update(p(20), false);
    await a.flush();
    expect(save).toHaveBeenCalledWith(p(20));
    expect(a.hasDraft()).toBe(true);
    await vi.advanceTimersByTimeAsync(2000);
    expect(save).toHaveBeenCalledTimes(1);
    await a.flush();
    expect(save).toHaveBeenCalledTimes(1);
    a.dispose();
  });

  it("reports a failed save and tries again on the next change", async () => {
    const save = vi.fn().mockRejectedValueOnce({ kind: "io", message: "disk full" }).mockResolvedValue(undefined);
    const onError = vi.fn();
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save, discard: vi.fn(), delayMs: 100, onError });
    a.update(p(20), false);
    await vi.advanceTimersByTimeAsync(200);
    expect(onError).toHaveBeenCalledWith({ kind: "io", message: "disk full" });
    expect(a.hasDraft()).toBe(false);
    a.update(p(19), false);
    await vi.advanceTimersByTimeAsync(200);
    expect(save).toHaveBeenCalledTimes(2);
    expect(a.hasDraft()).toBe(true);
    a.dispose();
  });

  it("saves nothing after dispose", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save, discard: vi.fn(), delayMs: 100 });
    a.update(p(20), false);
    a.dispose();
    await vi.advanceTimersByTimeAsync(500);
    expect(save).not.toHaveBeenCalled();
  });

  it("keeps a failed save pending, retries with backoff, and flush retries too", async () => {
    const save = vi
      .fn()
      .mockRejectedValueOnce({ kind: "io", message: "disk full" })
      .mockRejectedValueOnce({ kind: "io", message: "disk full" })
      .mockResolvedValue(undefined);
    const onError = vi.fn();
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save, discard: vi.fn(), delayMs: 100, retryDelaysMs: [1000, 4000], onError });
    a.update(p(20), false);
    await vi.advanceTimersByTimeAsync(100);
    expect(save).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(999);
    expect(save).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(save).toHaveBeenCalledTimes(2); // the retry, with the same project
    expect(save).toHaveBeenLastCalledWith(p(20));
    expect(await a.flush()).toEqual({ ok: true });
    expect(save).toHaveBeenCalledTimes(3);
    expect(a.hasDraft()).toBe(true);
    a.dispose();
  });

  it("reports a final flush that fails, keeping the edit pending", async () => {
    const save = vi.fn().mockRejectedValue({ kind: "io", message: "disk full" });
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save, discard: vi.fn(), delayMs: 100 });
    a.update(p(20), false);
    expect(await a.flush()).toEqual({ ok: false, error: { kind: "io", message: "disk full" } });
    expect(await a.flush()).toEqual({ ok: false, error: { kind: "io", message: "disk full" } });
    expect(save).toHaveBeenCalledTimes(2);
    expect(save).toHaveBeenLastCalledWith(p(20));
    a.dispose();
  });

  it("tells when a save succeeds", async () => {
    const onSaved = vi.fn();
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save: vi.fn().mockResolvedValue(undefined), discard: vi.fn(), delayMs: 100, onSaved });
    a.update(p(20), false);
    await a.flush();
    expect(onSaved).toHaveBeenCalledTimes(1);
    a.dispose();
  });

  it("runs a discard after a save in flight, so the discard wins", async () => {
    const order: string[] = [];
    let finishSave!: () => void;
    const save = vi.fn(() => new Promise<void>((r) => (finishSave = () => { order.push("save"); r(); })));
    const discard = vi.fn(async () => { order.push("discard"); });
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save, discard, delayMs: 100 });
    a.update(p(20), false);
    await vi.advanceTimersByTimeAsync(100);
    expect(save).toHaveBeenCalledTimes(1);
    a.update(p(30), true); // back to unchanged while the save runs
    await vi.advanceTimersByTimeAsync(10);
    expect(discard).not.toHaveBeenCalled();
    finishSave();
    await vi.advanceTimersByTimeAsync(0);
    expect(order).toEqual(["save", "discard"]);
    expect(a.hasDraft()).toBe(false);
    a.dispose();
  });

  it("makes flush wait for the save in flight", async () => {
    let finishSave!: () => void;
    const save = vi.fn(() => new Promise<void>((r) => (finishSave = r)));
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save, discard: vi.fn(), delayMs: 100 });
    a.update(p(20), false);
    await vi.advanceTimersByTimeAsync(100);
    let flushed = false;
    const done = a.flush().then((r) => {
      flushed = true;
      return r;
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(flushed).toBe(false);
    finishSave();
    expect(await done).toEqual({ ok: true });
    expect(a.hasDraft()).toBe(true);
    expect(save).toHaveBeenCalledTimes(1);
    a.dispose();
  });

  it("still finishes a flush asked for before dispose (leaving)", async () => {
    const save = vi.fn().mockResolvedValue(undefined);
    const a = createDraftAutosave({ initial: p(30), hasDraft: false, save, discard: vi.fn(), delayMs: 100 });
    a.update(p(20), false);
    const done = a.flush();
    a.dispose();
    expect(await done).toEqual({ ok: true });
    expect(save).toHaveBeenCalledTimes(1);
  });
});
