import { describe, expect, it, vi } from "vitest";
import type { EditorMedia } from "../types";
import { createProject } from "./project";
import {
  createEditorStore,
  selectCanRedo,
  selectCanUndo,
  selectProject,
  selectTotal,
  selectUnchanged,
  type EditorState,
} from "./store";

const media: EditorMedia = {
  clipId: 7,
  durationS: 30,
  width: 1920,
  height: 1080,
  fps: 30,
  videoPath: "C:\\clips\\a.mp4",
  tracks: [
    { index: 1, label: "Game", audioPath: "a1.m4a", peaks: [] },
    { index: 2, label: "Microphone", audioPath: "a2.m4a", peaks: [] },
  ],
  filmstrip: null,
  project: null,
};

const store = () => createEditorStore(media, createProject(media));
const ids = (s: EditorState) => selectProject(s).segments.map((x) => x.id);

describe("editor store", () => {
  it("starts unchanged, at 0, paused, nothing selected", () => {
    const st = store().getState();
    expect(selectUnchanged(st)).toBe(true);
    expect(selectTotal(st)).toBe(30);
    expect(st.playhead).toBe(0);
    expect(st.playing).toBe(false);
    expect(st.selection).toEqual({ kind: "none" });
    expect(selectCanUndo(st)).toBe(false);
  });

  it("splits at the playhead and selects nothing new; undo and redo restore", () => {
    const s = store();
    s.dispatch({ type: "seek", t: 10 });
    s.dispatch({ type: "split" });
    expect(ids(s.getState())).toHaveLength(2);
    expect(selectUnchanged(s.getState())).toBe(false);
    s.dispatch({ type: "undo" });
    expect(ids(s.getState())).toHaveLength(1);
    expect(selectCanRedo(s.getState())).toBe(true);
    s.dispatch({ type: "redo" });
    expect(ids(s.getState())).toHaveLength(2);
  });

  it("deletes the selection: a segment (never the last) or a keyframe", () => {
    const s = store();
    s.dispatch({ type: "seek", t: 10 });
    s.dispatch({ type: "split" });
    const [first, second] = ids(s.getState());
    s.dispatch({ type: "select", selection: { kind: "segment", id: first } });
    s.dispatch({ type: "deleteSelection" });
    expect(ids(s.getState())).toEqual([second]);
    expect(s.getState().selection).toEqual({ kind: "none" });
    expect(selectTotal(s.getState())).toBe(20);
    // The playhead stays at its timeline time (now inside what was the second segment).
    expect(s.getState().playhead).toBe(10);
    s.dispatch({ type: "select", selection: { kind: "segment", id: second } });
    s.dispatch({ type: "deleteSelection" });
    expect(ids(s.getState())).toEqual([second]);
  });

  it("clamps the playhead into a shorter timeline", () => {
    const s = store();
    s.dispatch({ type: "seek", t: 29 });
    const id = ids(s.getState())[0];
    s.dispatch({ type: "trimEnd", id, end: 15 });
    expect(s.getState().playhead).toBe(15);
  });

  it("adds a keyframe at the playhead's source time and selects it", () => {
    const s = store();
    s.dispatch({ type: "seek", t: 5 });
    s.dispatch({ type: "setSpeed", id: ids(s.getState())[0], speed: 2 }); // timeline 5 = source 10
    s.dispatch({ type: "addKeyframe" });
    const st = s.getState();
    expect(selectProject(st).zoom).toHaveLength(1);
    expect(selectProject(st).zoom[0].t).toBeCloseTo(10, 9);
    expect(st.selection).toEqual({ kind: "keyframe", id: selectProject(st).zoom[0].id });
    // Again at the same place: the existing one is selected, none is added.
    s.dispatch({ type: "select", selection: { kind: "none" } });
    s.dispatch({ type: "addKeyframe" });
    expect(selectProject(s.getState()).zoom).toHaveLength(1);
    expect(s.getState().selection.kind).toBe("keyframe");
    s.dispatch({ type: "deleteSelection" });
    expect(selectProject(s.getState()).zoom).toHaveLength(0);
  });

  it("drops a selection whose item an undo removed", () => {
    const s = store();
    s.dispatch({ type: "addKeyframe" });
    expect(s.getState().selection.kind).toBe("keyframe");
    s.dispatch({ type: "undo" });
    expect(s.getState().selection).toEqual({ kind: "none" });
  });

  it("coalesces a drag into one undo step", () => {
    const s = store();
    const id = ids(s.getState())[0];
    for (const end of [29, 28, 27, 26]) s.dispatch({ type: "trimEnd", id, end, gesture: "trim" });
    s.dispatch({ type: "endGesture" });
    expect(selectProject(s.getState()).segments[0].end).toBe(26);
    s.dispatch({ type: "undo" });
    expect(selectProject(s.getState()).segments[0].end).toBe(30);
    expect(selectCanUndo(s.getState())).toBe(false);
  });

  it("separates user seeks from playback ticks", () => {
    const s = store();
    const seq = s.getState().seekSeq;
    s.dispatch({ type: "tick", t: 3 });
    expect(s.getState().playhead).toBe(3);
    expect(s.getState().seekSeq).toBe(seq);
    s.dispatch({ type: "seek", t: 50 });
    expect(s.getState().playhead).toBe(30);
    expect(s.getState().seekSeq).toBe(seq + 1);
    s.dispatch({ type: "stepSeconds", seconds: -1 });
    expect(s.getState().playhead).toBe(29);
    s.dispatch({ type: "step", frames: -3 });
    expect(s.getState().playhead).toBeCloseTo(28.9, 9);
    expect(s.getState().seekSeq).toBe(seq + 3);
  });

  it("restarts from the beginning when play is pressed at the end", () => {
    const s = store();
    s.dispatch({ type: "seek", t: 30 });
    s.dispatch({ type: "togglePlay" });
    expect(s.getState().playing).toBe(true);
    expect(s.getState().playhead).toBe(0);
    s.dispatch({ type: "togglePlay" });
    expect(s.getState().playing).toBe(false);
  });

  it("frame steps pause playback", () => {
    const s = store();
    s.dispatch({ type: "setPlaying", playing: true });
    s.dispatch({ type: "step", frames: 1 });
    expect(s.getState().playing).toBe(false);
  });

  it("changes tracks and resets everything in one undoable step", () => {
    const s = store();
    s.dispatch({ type: "setTrackIncluded", index: 2, included: false });
    s.dispatch({ type: "setTrackGain", index: 1, gainDb: -6 });
    expect(selectUnchanged(s.getState())).toBe(false);
    s.dispatch({ type: "reset" });
    expect(selectUnchanged(s.getState())).toBe(true);
    s.dispatch({ type: "undo" });
    expect(selectProject(s.getState()).audio[0].gainDb).toBe(-6);
  });

  it("keeps the timeline view within bounds", () => {
    const s = store();
    s.dispatch({ type: "setView", view: { pxPerSecond: 100000, scrollS: -4 } });
    expect(s.getState().view.pxPerSecond).toBeLessThanOrEqual(1000);
    expect(s.getState().view.scrollS).toBe(0);
  });

  it("notifies subscribers on change only", () => {
    const s = store();
    const listener = vi.fn();
    const off = s.subscribe(listener);
    s.dispatch({ type: "undo" }); // nothing to undo
    expect(listener).not.toHaveBeenCalled();
    s.dispatch({ type: "seek", t: 2 });
    expect(listener).toHaveBeenCalledTimes(1);
    off();
    s.dispatch({ type: "seek", t: 3 });
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("counts shortcut suspensions (nested dialogs)", () => {
    const s = store();
    expect(s.getState().shortcutsSuspended).toBe(0);
    s.dispatch({ type: "suspendShortcuts" });
    s.dispatch({ type: "suspendShortcuts" });
    s.dispatch({ type: "resumeShortcuts" });
    expect(s.getState().shortcutsSuspended).toBe(1);
    s.dispatch({ type: "resumeShortcuts" });
    s.dispatch({ type: "resumeShortcuts" });
    expect(s.getState().shortcutsSuspended).toBe(0);
  });

  it("releases the source (pausing) and takes it back", () => {
    const s = store();
    s.dispatch({ type: "setPlaying", playing: true });
    s.dispatch({ type: "setSourceReleased", released: true });
    expect(s.getState().sourceReleased).toBe(true);
    expect(s.getState().playing).toBe(false);
    s.dispatch({ type: "togglePlay" });
    expect(s.getState().playing).toBe(false); // nothing to play while released
    s.dispatch({ type: "setSourceReleased", released: false });
    expect(s.getState().sourceReleased).toBe(false);
  });

  it("lists tracks the preview could not play, once each", () => {
    const s = store();
    s.dispatch({ type: "setTrackUnavailable", index: 2 });
    s.dispatch({ type: "setTrackUnavailable", index: 2 });
    expect(s.getState().unavailableTracks).toEqual([2]);
    // The edit is unaffected: the track stays included for export.
    expect(selectProject(s.getState()).audio[1].included).toBe(true);
  });
});
