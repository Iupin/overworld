import { describe, expect, it, vi } from "vitest";
import type { EditProject } from "../types";
import { dbToGain, PreviewEngine, trackGain, type AudioOutput } from "./engine";
import { FakeClock, FakeMedia, FakeScheduler } from "./fakes";

const FPS = 30;
// a: 0..2 at 1x (2 s), b: 2..4 at 2x (1 s, contiguous with a), c: 6..8 at 0.5x (4 s). 7 s in all.
const project = (over: Partial<EditProject> = {}): EditProject => ({
  version: 1,
  clipId: 1,
  segments: [
    { id: "a", start: 0, end: 2, speed: 1 },
    { id: "b", start: 2, end: 4, speed: 2 },
    { id: "c", start: 6, end: 8, speed: 0.5 },
  ],
  zoom: [],
  audio: [
    { index: 1, included: true, gainDb: 0 },
    { index: 2, included: false, gainDb: 0 },
  ],
  ...over,
});

function setup(p: EditProject = project(), audioDelay = 0) {
  const video = new FakeMedia();
  const a1 = new FakeMedia();
  const a2 = new FakeMedia();
  a1.startDelay = audioDelay;
  a2.startDelay = audioDelay;
  const scheduler = new FakeScheduler();
  const clock = new FakeClock();
  const gains = new Map<number, number>();
  const output: AudioOutput = { setGain: (i, g) => gains.set(i, g), resume: vi.fn(), suspend: vi.fn() };
  const onTime = vi.fn();
  const onPlayingChange = vi.fn();
  const onZoom = vi.fn();
  const onTrackUnavailable = vi.fn();
  const engine = new PreviewEngine({
    video,
    audio: new Map([
      [1, a1],
      [2, a2],
    ]),
    output,
    scheduler,
    now: clock.now,
    callbacks: { onTime, onPlayingChange, onZoom, onTrackUnavailable },
  });
  engine.setProject(p, FPS);
  const lastTime = () => onTime.mock.calls[onTime.mock.calls.length - 1]?.[0] as number;
  /** Plays on by `seconds` of wall time and runs a frame. */
  const play = (seconds: number) => {
    clock.ms += seconds * 1000;
    video.advance(seconds);
    a1.advance(seconds);
    a2.advance(seconds);
    scheduler.runFrame();
  };
  /** Plays on for `seconds` in frames of 1/60 s. */
  const run = (seconds: number) => {
    for (let i = 0; i < Math.round(seconds * 60); i++) play(1 / 60);
  };
  return { engine, video, a1, a2, scheduler, clock, gains, output, onTime, onPlayingChange, onZoom, onTrackUnavailable, lastTime, play, run };
}

describe("seeking by timeline time", () => {
  it("maps the timeline time to the source and sets that segment's rate", () => {
    const { engine, video, a1, lastTime } = setup();
    engine.seek(3.5); // c at source 6 + 0.5 * 0.5
    expect(video.currentTime).toBeCloseTo(6.25, 9);
    expect(video.playbackRate).toBe(0.5);
    expect(a1.currentTime).toBeCloseTo(6.25, 9);
    expect(lastTime()).toBeCloseTo(3.5, 9);
    engine.seek(99);
    expect(video.currentTime).toBe(8);
    expect(lastTime()).toBe(7);
  });

  it("preserves pitch on every element", () => {
    const { video, a1, a2 } = setup();
    expect([video.preservesPitch, a1.preservesPitch, a2.preservesPitch]).toEqual([true, true, true]);
  });
});

describe("playback", () => {
  it("plays the video and the included tracks only, and runs frames only while playing", () => {
    const { engine, video, a1, a2, scheduler, output } = setup();
    engine.play();
    expect(output.resume).toHaveBeenCalled();
    expect(video.paused).toBe(false);
    expect(a1.paused).toBe(false);
    expect(a2.paused).toBe(true);
    expect(scheduler.pending).toBe(1);
    engine.pause();
    expect(video.paused).toBe(true);
    expect(a1.paused).toBe(true);
    expect(scheduler.pending).toBe(0);
  });

  it("reports timeline time as the source plays", () => {
    const { engine, play, lastTime } = setup();
    engine.play();
    play(1);
    expect(lastTime()).toBeCloseTo(1, 9);
  });

  it("changes rate without seeking across a contiguous cut", () => {
    const { engine, video, a1, play, lastTime } = setup();
    engine.seek(1.9);
    video.seeks = [];
    engine.play();
    play(0.1); // source 2.0: a's end, b's start
    expect(video.playbackRate).toBe(2);
    expect(a1.playbackRate).toBe(2);
    expect(video.seeks).toEqual([]);
    play(0.25); // 0.5 s of source at 2x
    expect(lastTime()).toBeCloseTo(2.25, 9);
  });

  it("jumps to the next segment's start half a frame before the end of a segment", () => {
    const { engine, video, a1, play, lastTime } = setup();
    engine.seek(2.9); // b at source 3.8
    engine.play();
    play(0.095); // source 3.99: within half a frame (1/60 s) of b's end
    expect(video.currentTime).toBe(6);
    expect(video.playbackRate).toBe(0.5);
    expect(a1.currentTime).toBe(6);
    expect(lastTime()).toBeCloseTo(3, 9);
  });

  it("stops at the end of the timeline", () => {
    const { engine, video, a1, play, onPlayingChange, lastTime, scheduler } = setup();
    engine.seek(6.9); // c at source 7.95
    engine.play();
    play(0.2); // source 8.05
    expect(video.paused).toBe(true);
    expect(a1.paused).toBe(true);
    expect(lastTime()).toBe(7);
    expect(onPlayingChange).toHaveBeenLastCalledWith(false);
    expect(scheduler.pending).toBe(0);
    expect(engine.playing).toBe(false);
  });

  it("starts over when played at the end", () => {
    const { engine, video } = setup();
    engine.seek(7);
    engine.play();
    expect(video.currentTime).toBe(0);
    expect(video.paused).toBe(false);
  });

  it("reports a refused play as stopped", async () => {
    const { engine, video, onPlayingChange } = setup();
    video.refusePlay = true;
    engine.play();
    await Promise.resolve();
    await Promise.resolve();
    expect(onPlayingChange).toHaveBeenLastCalledWith(false);
    expect(engine.playing).toBe(false);
  });
});

describe("audio sync", () => {
  const whole = () => project({ segments: [{ id: "a", start: 0, end: 30, speed: 1 }] });

  it("corrects a small drift by nudging the rate, not by seeking", () => {
    const { engine, video, a1, run } = setup(whole());
    engine.play();
    run(0.5);
    a1.currentTime = video.currentTime + 0.1; // 100 ms ahead
    a1.seeks = [];
    run(0.1);
    expect(a1.seeks).toEqual([]);
    expect(a1.playbackRate).toBeLessThan(1);
    run(3);
    expect(Math.abs(a1.currentTime - video.currentTime)).toBeLessThan(0.04);
    expect(a1.playbackRate).toBe(1);
    expect(a1.seeks).toEqual([]);
  });

  it("re-seeks a track that is far off (in real time) once, then lets it settle", () => {
    const { engine, video, a1, run } = setup(whole(), 0.1);
    engine.play();
    run(1);
    a1.currentTime = video.currentTime - 2;
    a1.seeks = [];
    run(2);
    expect(a1.seeks).toHaveLength(1);
    expect(Math.abs(a1.currentTime - video.currentTime) / video.playbackRate).toBeLessThan(0.04);
  });

  it.each([1, 2, 4])("does not fall into a seek loop with a slow-starting track at %sx", (speed) => {
    const p = project({ segments: [{ id: "a", start: 0, end: 30, speed }] });
    const { engine, video, a1, run } = setup(p, 0.15);
    engine.play();
    a1.seeks = [];
    run(6);
    expect(a1.seeks.length).toBeLessThanOrEqual(1);
    expect(Math.abs(a1.currentTime - video.currentTime) / speed).toBeLessThan(0.04);
  });

  it("pauses the tracks while the video stalls or seeks, and resyncs when it plays again", () => {
    const { engine, video, a1 } = setup();
    engine.play();
    video.emit("waiting");
    expect(a1.paused).toBe(true);
    video.currentTime = 1.5;
    video.emit("playing");
    expect(a1.paused).toBe(false);
    expect(a1.currentTime).toBe(1.5);
    video.seeking = true;
    video.emit("seeking");
    expect(a1.paused).toBe(true);
    video.seeking = false;
    video.emit("seeked");
    expect(a1.paused).toBe(false);
  });

  it("sets gains from dB, omitted tracks silent, and starts a track that is included while playing", () => {
    const { engine, gains, a2 } = setup();
    expect(gains.get(1)).toBe(1);
    expect(gains.get(2)).toBe(0);
    engine.play();
    engine.setProject(
      project({
        audio: [
          { index: 1, included: true, gainDb: -6 },
          { index: 2, included: true, gainDb: 12 },
        ],
      }),
      FPS,
    );
    expect(gains.get(1)).toBeCloseTo(0.501187, 5);
    expect(gains.get(2)).toBeCloseTo(3.981072, 5);
    expect(a2.paused).toBe(false);
  });
});

describe("edits while open", () => {
  it("keeps the picture when it is still kept and moves the playhead to it", () => {
    const { engine, video, lastTime } = setup();
    engine.seek(3.5); // source 6.25
    video.seeks = [];
    // Delete a: the same picture is now 2 s earlier on the timeline.
    const p = project();
    engine.setProject({ ...p, segments: p.segments.slice(1) }, FPS);
    expect(video.seeks).toEqual([]);
    expect(lastTime()).toBeCloseTo(1.5, 9);
  });

  it("shows what is now at the playhead when its picture was removed", () => {
    const { engine, video, lastTime } = setup();
    engine.seek(1); // source 1 in a
    const p = project();
    engine.setProject({ ...p, segments: p.segments.slice(1) }, FPS);
    expect(lastTime()).toBeCloseTo(1, 9);
    expect(video.currentTime).toBe(6); // timeline 1 is now c's start
    expect(video.playbackRate).toBe(0.5);
  });

  it("follows a speed change of the segment under the playhead", () => {
    const { engine, video } = setup();
    engine.seek(4); // c
    engine.setProject(project({ segments: [...project().segments.slice(0, 2), { id: "c", start: 6, end: 8, speed: 4 }] }), FPS);
    expect(video.playbackRate).toBe(4);
  });
});

describe("zoom", () => {
  it("applies the zoom for the current source time, only when it changes", () => {
    const zoom = [
      { id: "k1", t: 0, scale: 1, cx: 0.5, cy: 0.5 },
      { id: "k2", t: 2, scale: 2, cx: 0.5, cy: 0.5 },
    ];
    const { engine, onZoom, play } = setup(project({ zoom }));
    expect(onZoom).toHaveBeenLastCalledWith("translate(0%, 0%) scale(1)");
    engine.seek(1);
    expect(onZoom).toHaveBeenLastCalledWith("translate(-25%, -25%) scale(1.5)");
    engine.play();
    play(1.5); // source 2.5, past a's end into b (contiguous): after the last keyframe
    expect(onZoom).toHaveBeenLastCalledWith("translate(-50%, -50%) scale(2)");
    const calls = onZoom.mock.calls.length;
    play(0.1);
    expect(onZoom.mock.calls.length).toBe(calls);
  });
});

describe("dispose", () => {
  it("stops everything and lets go of the listeners", () => {
    const { engine, video, a1, scheduler } = setup();
    engine.play();
    engine.dispose();
    expect(video.paused).toBe(true);
    expect(a1.paused).toBe(true);
    expect(scheduler.pending).toBe(0);
    expect(video.listenerCount()).toBe(0);
  });
});

describe("gain mapping", () => {
  it("converts dB to a linear gain; omitted tracks are 0", () => {
    expect(dbToGain(0)).toBe(1);
    expect(dbToGain(-20)).toBeCloseTo(0.1, 12);
    expect(dbToGain(-60)).toBeCloseTo(0.001, 12);
    expect(trackGain({ index: 1, included: false, gainDb: 6 })).toBe(0);
    expect(trackGain({ index: 1, included: true, gainDb: 6 })).toBeCloseTo(1.995262, 5);
  });
});

describe("edits during playback", () => {
  const withAudio = (gain1: number, included2: boolean) =>
    project({
      audio: [
        { index: 1, included: true, gainDb: gain1 },
        { index: 2, included: included2, gainDb: 0 },
      ],
    });

  it("applies gain and zoom changes live, without seeking anything", () => {
    const { engine, video, a1, run, gains } = setup();
    engine.play();
    run(0.5);
    a1.currentTime = video.currentTime - 0.01; // real elements are never exactly together
    video.seeks = [];
    a1.seeks = [];
    for (const g of [-1, -2, -3, -4]) {
      engine.setProject(withAudio(g, false), FPS);
      run(0.05);
    }
    engine.setProject({ ...withAudio(-4, false), zoom: [{ id: "k", t: 0, scale: 2, cx: 0.5, cy: 0.5 }] }, FPS);
    run(0.05);
    expect(video.seeks).toEqual([]);
    expect(a1.seeks).toEqual([]);
    expect(gains.get(1)).toBeCloseTo(dbToGain(-4), 9);
  });

  it("seeks only a newly included track", () => {
    const { engine, video, a1, a2, run } = setup();
    engine.play();
    run(0.5);
    a1.currentTime = video.currentTime - 0.01;
    a1.seeks = [];
    engine.setProject(withAudio(0, true), FPS);
    expect(a1.seeks).toEqual([]);
    expect(a2.seeks).toHaveLength(1);
    expect(a2.paused).toBe(false);
  });

  it("follows a speed change under the playhead with the rate only", () => {
    const { engine, video, a1, run } = setup();
    engine.play();
    run(0.5);
    a1.currentTime = video.currentTime - 0.01;
    video.seeks = [];
    a1.seeks = [];
    const p = project();
    engine.setProject({ ...p, segments: [{ ...p.segments[0], speed: 2 }, ...p.segments.slice(1)] }, FPS);
    expect(video.playbackRate).toBe(2);
    expect(a1.playbackRate).toBe(2);
    expect(video.seeks).toEqual([]);
    expect(a1.seeks).toEqual([]);
  });
});

describe("unavailable or short tracks", () => {
  it("marks a track whose file fails as unavailable and stops trying it", () => {
    const { engine, a1, run, onTrackUnavailable } = setup();
    a1.refusePlay = true;
    a1.emit("error");
    expect(onTrackUnavailable).toHaveBeenCalledWith(1);
    engine.play();
    run(1);
    expect(a1.playCalls).toBe(0);
    expect(a1.seeks).toEqual([]);
  });

  it("leaves a track alone past its end", () => {
    const { engine, a1, run } = setup();
    a1.duration = 1;
    engine.play();
    run(1.5); // the video is at 1.5 s, past the track's end
    const plays = a1.playCalls;
    a1.seeks = [];
    a1.pause(); // the element ended
    run(0.5);
    expect(a1.playCalls).toBe(plays);
    expect(a1.seeks).toEqual([]);
  });
});

describe("ends and cuts", () => {
  it("stops at the end when the video ends before the probed length", () => {
    const { engine, video, onPlayingChange, lastTime, scheduler } = setup();
    engine.seek(6); // c, source 7.5
    engine.play();
    video.pause();
    video.emit("ended");
    expect(engine.playing).toBe(false);
    expect(onPlayingChange).toHaveBeenLastCalledWith(false);
    expect(lastTime()).toBe(7);
    expect(scheduler.pending).toBe(0);
  });

  it("jumps a frame early at speed, so removed frames do not flash before a cut", () => {
    const p = project({
      segments: [
        { id: "a", start: 0, end: 2, speed: 4 },
        { id: "c", start: 6, end: 8, speed: 1 },
      ],
    });
    const { engine, video, play } = setup(p);
    engine.seek(0.4); // source 1.6
    engine.play();
    play(0.085); // source 1.94: within one 60 Hz frame at 4x of the cut
    expect(video.currentTime).toBe(6);
  });

  it("suspends the audio output while paused and resumes it on play", () => {
    const { engine, output } = setup();
    engine.play();
    expect(output.resume).toHaveBeenCalledTimes(1);
    engine.pause();
    expect(output.suspend).toHaveBeenCalled();
  });
});
