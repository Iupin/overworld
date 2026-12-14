// The clip editor's contract with the backend (docs/superpowers/specs/2026-12-14-clip-editor-design.md).
// Mirrors src-tauri/src/editor. All times are seconds in the SOURCE clip unless stated.

/** The edit description: the single source of truth for preview and export. */
export interface EditProject {
  version: 1;
  clipId: number;
  /** Kept ranges of the source, in playback order (always ascending, never overlapping). */
  segments: EditSegment[];
  /** Zoom keyframes in SOURCE time, ascending by `t`. Empty = no zoom. */
  zoom: ZoomKeyframe[];
  /** One entry per source audio track, by the clip's 1-based track index. */
  audio: AudioTrackEdit[];
}

/** A kept range of the source. `speed` 0.25..4; `end - start` >= 0.1. */
export interface EditSegment {
  id: string;
  start: number;
  end: number;
  speed: number;
}

/** scale 1..4; cx, cy 0..1 = the centre of the view in the frame. `t` in SOURCE time. */
export interface ZoomKeyframe {
  id: string;
  t: number;
  scale: number;
  cx: number;
  cy: number;
}

/** gainDb -60..12. */
export interface AudioTrackEdit {
  index: number;
  included: boolean;
  gainDb: number;
}

export interface EditorTrack {
  /** The clip's 1-based source track index. */
  index: number;
  label: string;
  /** An audio-only file for that track, playable by <audio>. */
  audioPath: string;
  /** 0..1, 100 values per second of source. */
  peaks: number[];
}

export interface EditorFilmstrip {
  path: string;
  tileWidth: number;
  tileHeight: number;
  columns: number;
  rows: number;
  count: number;
  intervalS: number;
}

/** What `editor_open` returns: preview media prepared in the app cache. */
export interface EditorMedia {
  clipId: number;
  durationS: number;
  width: number;
  height: number;
  fps: number;
  /** The clip itself (already in asset scope). */
  videoPath: string;
  tracks: EditorTrack[];
  filmstrip: EditorFilmstrip | null;
  /** The saved draft for this clip, if any. */
  project: EditProject | null;
}

/** Payload of the `editor-export-progress` event. */
export interface EditorExportProgress {
  clipId: number;
  /** 0..1 */
  fraction: number;
  etaS: number | null;
  /** The last phase runs: the mix is brought to the clip loudness target (absent: false). */
  normalising?: boolean;
}
