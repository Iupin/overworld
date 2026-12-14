// The editor's state: the project with its undo history, the selection, the playhead and
// transport, and the timeline's view. A plain reducer plus a tiny external store (no state
// library); React reads it through useEditorState (see useEditor.tsx).
//
// The playhead is TIMELINE seconds. Two ways it moves:
//   - "seek" / "step" / "stepSeconds": the user moved it; `seekSeq` goes up and the preview
//     follows (seeks the media).
//   - "tick": the preview reports playback; `seekSeq` stays.
// `playing` is the wanted transport state; the preview plays or pauses to match and reports
// the end of the timeline (or a pause it had to make) with "setPlaying".

import type { EditorMedia, EditProject } from "../types";
import { clamp, TIME_EPS } from "./constants";
import { cancelGesture, canRedo, canUndo, commit, createHistory, endGesture, redo, undo, type History } from "./history";
import {
  addKeyframe,
  deleteKeyframe,
  deleteSegment,
  keyframeNear,
  moveKeyframe,
  resetProject,
  setSegmentSpeed,
  setTrackGain,
  setTrackIncluded,
  splitAt,
  trimEnd,
  trimStart,
  updateKeyframe,
} from "./operations";
import { isUnchanged, newId } from "./project";
import { segmentTimelineStarts, sourceToTimeline, timelineLength, timelineToSource } from "./timeMap";
import { stepFrames, stepSeconds } from "./transport";
import type { ZoomView } from "./zoom";

export type Selection = { kind: "none" } | { kind: "segment"; id: string } | { kind: "keyframe"; id: string };

export interface TimelineView {
  /** Horizontal zoom of the timeline. */
  pxPerSecond: number;
  /** Timeline time at the left edge of the visible lanes. */
  scrollS: number;
}

export const VIEW_MIN_PX_PER_S = 2;
export const VIEW_MAX_PX_PER_S = 1000;

/** What the editor knows of the clip, fixed while it is open. */
export type EditorClipInfo = Omit<EditorMedia, "project">;

export interface EditorState {
  media: EditorClipInfo;
  history: History<EditProject>;
  selection: Selection;
  /** Timeline seconds. */
  playhead: number;
  playing: boolean;
  /** Goes up on every user seek; the preview seeks the media when it changes. */
  seekSeq: number;
  view: TimelineView;
  /** Shortcuts are off while > 0 (a modal dialog is open; see useSuspendEditorShortcuts). */
  shortcutsSuspended: number;
  /** The preview has let go of the source files (before a replacing export); see
   *  preview/release.ts. Nothing plays meanwhile. */
  sourceReleased: boolean;
  /** Source tracks the preview could not load (shown as unavailable; export is unaffected). */
  unavailableTracks: number[];
}

type Gesture = { gesture?: string };

export type EditorAction =
  // ---- edits (undoable) ----
  | { type: "split" } // at the playhead
  | { type: "splitAt"; t: number } // timeline seconds
  | { type: "deleteSegment"; id: string }
  | { type: "deleteSelection" }
  | ({ type: "trimStart"; id: string; start: number } & Gesture) // source seconds
  | ({ type: "trimEnd"; id: string; end: number } & Gesture) // source seconds
  | ({ type: "setSpeed"; id: string; speed: number } & Gesture)
  /** Source time `t` (default: the playhead's); selects the new (or existing) keyframe. */
  | { type: "addKeyframe"; t?: number; values?: Partial<ZoomView> }
  | ({ type: "moveKeyframe"; id: string; t: number } & Gesture) // source seconds
  | ({ type: "updateKeyframe"; id: string; values: Partial<ZoomView> } & Gesture)
  | { type: "deleteKeyframe"; id: string }
  | { type: "setTrackIncluded"; index: number; included: boolean }
  | ({ type: "setTrackGain"; index: number; gainDb: number } & Gesture)
  | { type: "reset" }
  /** Ends a coalesced drag (pointer up). */
  | { type: "endGesture" }
  /** Drops the open gesture with this key (a drag cancelled with Escape). */
  | { type: "cancelGesture"; gesture: string }
  | { type: "undo" }
  | { type: "redo" }
  // ---- selection, transport, view ----
  | { type: "select"; selection: Selection }
  | { type: "seek"; t: number } // timeline seconds
  | { type: "step"; frames: number } // source frames; pauses
  | { type: "stepSeconds"; seconds: number }
  | { type: "tick"; t: number } // the preview's report
  | { type: "setPlaying"; playing: boolean }
  | { type: "togglePlay" }
  | { type: "setView"; view: Partial<TimelineView> }
  | { type: "suspendShortcuts" }
  | { type: "resumeShortcuts" }
  | { type: "setSourceReleased"; released: boolean }
  /** The preview's report: a track's file failed to load. */
  | { type: "setTrackUnavailable"; index: number };

export const selectProject = (s: EditorState) => s.history.present;

export const SPLIT_OUTSIDE_SELECTION = "Move the playhead into the selected segment to split it";

/**
 * Split always cuts at the playhead. With a segment selected, the playhead must be inside it
 * (cutting another one would surprise): the reason it can't, or null when it can.
 */
export function selectSplitBlock(s: EditorState): string | null {
  if (s.selection.kind !== "segment") return null;
  const sel = s.selection;
  const segs = s.history.present.segments;
  const i = segs.findIndex((g) => g.id === sel.id);
  if (i < 0) return null;
  const starts = segmentTimelineStarts(segs);
  return s.playhead > starts[i] + TIME_EPS && s.playhead < starts[i + 1] - TIME_EPS ? null : SPLIT_OUTSIDE_SELECTION;
}
export const selectTotal = (s: EditorState) => timelineLength(s.history.present.segments);
export const selectUnchanged = (s: EditorState) => isUnchanged(s.history.present, s.media.durationS);
export const selectCanUndo = (s: EditorState) => canUndo(s.history);
export const selectCanRedo = (s: EditorState) => canRedo(s.history);
export const selectSelection = (s: EditorState) => s.selection;
export const selectPlayhead = (s: EditorState) => s.playhead;
export const selectPlaying = (s: EditorState) => s.playing;
export const selectView = (s: EditorState) => s.view;
export const selectSourceReleased = (s: EditorState) => s.sourceReleased;
export const selectUnavailableTracks = (s: EditorState) => s.unavailableTracks;

export function createEditorState(media: EditorMedia | EditorClipInfo, project: EditProject): EditorState {
  const { project: _draft, ...info } = media as EditorMedia;
  return {
    media: info,
    history: createHistory(project),
    selection: { kind: "none" },
    playhead: 0,
    playing: false,
    seekSeq: 0,
    view: { pxPerSecond: 40, scrollS: 0 },
    shortcutsSuspended: 0,
    sourceReleased: false,
    unavailableTracks: [],
  };
}

function selectionExists(p: EditProject, sel: Selection): boolean {
  if (sel.kind === "segment") return p.segments.some((s) => s.id === sel.id);
  if (sel.kind === "keyframe") return p.zoom.some((k) => k.id === sel.id);
  return true;
}

/** Applies a new history: the playhead stays within the timeline, a vanished selection clears. */
function withHistory(state: EditorState, history: History<EditProject>): EditorState {
  if (history === state.history) return state;
  const p = history.present;
  const total = timelineLength(p.segments);
  const playhead = Math.min(state.playhead, total);
  const selection = selectionExists(p, state.selection) ? state.selection : ({ kind: "none" } as const);
  return { ...state, history, playhead, selection };
}

function edit(state: EditorState, next: EditProject, gesture?: string): EditorState {
  return withHistory(state, commit(state.history, next, gesture));
}

function seekTo(state: EditorState, t: number, pause = false): EditorState {
  const total = selectTotal(state);
  const playhead = clamp(Number.isFinite(t) ? t : 0, 0, total);
  return { ...state, playhead, seekSeq: state.seekSeq + 1, playing: pause ? false : state.playing };
}

export function editorReducer(state: EditorState, action: EditorAction): EditorState {
  const p = state.history.present;
  const duration = state.media.durationS;
  switch (action.type) {
    case "split":
      return selectSplitBlock(state) ? state : edit(state, splitAt(p, state.playhead));
    case "splitAt":
      return edit(state, splitAt(p, action.t));
    case "deleteSegment":
      return edit(state, deleteSegment(p, action.id));
    case "deleteSelection": {
      const sel = state.selection;
      if (sel.kind === "segment") return edit(state, deleteSegment(p, sel.id));
      if (sel.kind === "keyframe") return edit(state, deleteKeyframe(p, sel.id));
      return state;
    }
    case "trimStart":
      return edit(state, trimStart(p, action.id, action.start), action.gesture);
    case "trimEnd":
      return edit(state, trimEnd(p, action.id, action.end, duration), action.gesture);
    case "setSpeed":
      return edit(state, setSegmentSpeed(p, action.id, action.speed), action.gesture);
    case "addKeyframe": {
      const t = action.t ?? timelineToSource(p.segments, state.playhead);
      const existing = keyframeNear(p, t);
      if (existing) return { ...state, selection: { kind: "keyframe", id: existing.id } };
      const id = newId("k");
      const next = edit(state, addKeyframe(p, t, action.values, id));
      return next === state ? state : { ...next, selection: { kind: "keyframe", id } };
    }
    case "moveKeyframe":
      return edit(state, moveKeyframe(p, action.id, action.t, duration), action.gesture);
    case "updateKeyframe":
      return edit(state, updateKeyframe(p, action.id, action.values), action.gesture);
    case "deleteKeyframe":
      return edit(state, deleteKeyframe(p, action.id));
    case "setTrackIncluded":
      return edit(state, setTrackIncluded(p, action.index, action.included));
    case "setTrackGain":
      return edit(state, setTrackGain(p, action.index, action.gainDb), action.gesture);
    case "reset":
      return edit(state, resetProject(p, duration));
    case "endGesture":
      return withHistory(state, endGesture(state.history));
    case "cancelGesture":
      return withHistory(state, cancelGesture(state.history, action.gesture));
    case "undo":
      return withHistory(state, undo(state.history));
    case "redo":
      return withHistory(state, redo(state.history));
    case "select": {
      if (!selectionExists(p, action.selection)) return state;
      if (JSON.stringify(action.selection) === JSON.stringify(state.selection)) return state;
      const selected = { ...state, selection: action.selection };
      // A keyframe is shown when selected: the playhead goes to it (unless it is in a removed range).
      const sel = action.selection;
      const k = sel.kind === "keyframe" ? p.zoom.find((z) => z.id === sel.id) : undefined;
      if (!k || !p.segments.some((g) => k.t >= g.start - 1e-6 && k.t <= g.end + 1e-6)) return selected;
      return seekTo(selected, sourceToTimeline(p.segments, k.t));
    }
    case "seek":
      return seekTo(state, action.t);
    case "step":
      return seekTo(state, stepFrames(p.segments, state.playhead, action.frames, state.media.fps), true);
    case "stepSeconds":
      return seekTo(state, stepSeconds(p.segments, state.playhead, action.seconds));
    case "tick": {
      const playhead = clamp(action.t, 0, selectTotal(state));
      return playhead === state.playhead ? state : { ...state, playhead };
    }
    case "setPlaying":
      if (action.playing && state.sourceReleased) return state;
      return action.playing === state.playing ? state : { ...state, playing: action.playing };
    case "togglePlay": {
      if (state.playing) return { ...state, playing: false };
      if (state.sourceReleased) return state;
      // At the end, play starts over.
      if (state.playhead >= selectTotal(state) - TIME_EPS) return { ...seekTo(state, 0), playing: true };
      return { ...state, playing: true };
    }
    case "setView": {
      const pxPerSecond = clamp(action.view.pxPerSecond ?? state.view.pxPerSecond, VIEW_MIN_PX_PER_S, VIEW_MAX_PX_PER_S);
      const scrollS = Math.max(0, action.view.scrollS ?? state.view.scrollS);
      if (pxPerSecond === state.view.pxPerSecond && scrollS === state.view.scrollS) return state;
      return { ...state, view: { pxPerSecond, scrollS } };
    }
    case "suspendShortcuts":
      return { ...state, shortcutsSuspended: state.shortcutsSuspended + 1 };
    case "resumeShortcuts":
      return state.shortcutsSuspended === 0 ? state : { ...state, shortcutsSuspended: state.shortcutsSuspended - 1 };
    case "setSourceReleased":
      if (action.released === state.sourceReleased) return state;
      return { ...state, sourceReleased: action.released, playing: action.released ? false : state.playing };
    case "setTrackUnavailable":
      if (state.unavailableTracks.includes(action.index)) return state;
      return { ...state, unavailableTracks: [...state.unavailableTracks, action.index].sort((a, b) => a - b) };
  }
}

export interface EditorStore {
  getState(): EditorState;
  dispatch(action: EditorAction): void;
  /** Called after every change; returns the unsubscribe. */
  subscribe(listener: () => void): () => void;
}

export function createEditorStore(media: EditorMedia | EditorClipInfo, project: EditProject): EditorStore {
  let state = createEditorState(media, project);
  const listeners = new Set<() => void>();
  return {
    getState: () => state,
    dispatch(action) {
      const next = editorReducer(state, action);
      if (next === state) return;
      state = next;
      for (const l of [...listeners]) l();
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}
