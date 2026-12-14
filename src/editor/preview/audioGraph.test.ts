import { describe, expect, it, vi } from "vitest";
import { createAudioGraph, type AudioContextLike } from "./audioGraph";

function fakeContext(state = "suspended") {
  const gains: { gain: { value: number }; connect: ReturnType<typeof vi.fn>; disconnect: ReturnType<typeof vi.fn> }[] = [];
  const ctx = {
    state,
    destination: {},
    createMediaElementSource: vi.fn(() => ({ connect: vi.fn(), disconnect: vi.fn() })),
    createGain: vi.fn(() => {
      const g = { gain: { value: 1 }, connect: vi.fn(), disconnect: vi.fn() };
      gains.push(g);
      return g;
    }),
    resume: vi.fn(() => {
      ctx.state = "running";
      return Promise.resolve();
    }),
    suspend: vi.fn(() => {
      ctx.state = "suspended";
      return Promise.resolve();
    }),
    close: vi.fn(() => Promise.resolve()),
  };
  return { ctx, gains };
}

const elements = () =>
  new Map<number, HTMLMediaElement>([
    [1, document.createElement("audio")],
    [2, document.createElement("audio")],
  ]);

describe("audio graph", () => {
  it("routes each track through its own gain node", () => {
    const { ctx, gains } = fakeContext();
    const graph = createAudioGraph(elements(), () => ctx as unknown as AudioContextLike);
    expect(ctx.createMediaElementSource).toHaveBeenCalledTimes(2);
    graph.setGain(2, 3.98);
    expect(gains[1].gain.value).toBe(3.98);
    expect(gains[0].gain.value).toBe(1);
    graph.dispose();
    expect(ctx.close).toHaveBeenCalled();
    expect(gains[0].disconnect).toHaveBeenCalled();
  });

  it("runs the context only while playing: resume on play, suspend on pause", () => {
    const { ctx } = fakeContext();
    const graph = createAudioGraph(elements(), () => ctx as unknown as AudioContextLike);
    graph.resume();
    expect(ctx.state).toBe("running");
    graph.suspend();
    expect(ctx.suspend).toHaveBeenCalledTimes(1);
    expect(ctx.state).toBe("suspended");
    graph.dispose();
  });

  it("resumes on the first user gesture only when play is wanted", () => {
    const { ctx } = fakeContext();
    const graph = createAudioGraph(elements(), () => ctx as unknown as AudioContextLike);
    document.dispatchEvent(new Event("pointerdown"));
    expect(ctx.resume).not.toHaveBeenCalled(); // paused: stays suspended
    graph.dispose();

    const second = fakeContext();
    const g2 = createAudioGraph(elements(), () => second.ctx as unknown as AudioContextLike);
    second.ctx.resume.mockImplementationOnce(() => Promise.reject(new Error("no gesture yet")));
    g2.resume(); // refused before any gesture
    document.dispatchEvent(new Event("keydown"));
    expect(second.ctx.resume).toHaveBeenCalledTimes(2);
    g2.dispose();
  });

  it("falls back to the element volume (no boost) without Web Audio", () => {
    const els = elements();
    const graph = createAudioGraph(els, () => null);
    graph.setGain(1, 0.25);
    graph.setGain(2, 4);
    expect(els.get(1)?.volume).toBe(0.25);
    expect(els.get(2)?.volume).toBe(1);
    graph.dispose();
  });
});
