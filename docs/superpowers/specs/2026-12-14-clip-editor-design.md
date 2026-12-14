# Built-in clip editor — design

Date: 2026-12-14. Requested by the owner; decided by the architect while the owner was away
(every choice below marked "call" is the architect's and can be changed).

## Intent

A clip is often longer or louder than the moment worth sharing. The owner wants a
sophisticated editor inside Overworld: a reactive timeline with one editable video track
(cut, delete segments, slow motion / speed up, zoom with keyframes) and one audio lane per
recorded audio track (leave tracks out, set each track's volume), exported back into
Overworld's clips. On export the user names the result and chooses whether it replaces the
original; either way the result keeps every tag of the original.

## Goals

- Open any clip in an Editor view (from the Player and from the clip's menu).
- Video track: split at the playhead, delete segments (the timeline closes the gap), trim
  segment edges, set a speed per segment (0.25×–4×), zoom/pan with keyframes.
- Audio lanes: one per recorded track, with waveform; include/omit switch and a volume
  control (−60 dB…+12 dB, default 0 dB) per track. Audio follows the video's cuts and speeds.
- Live preview of exactly what will be exported (cuts, speed, zoom, track selection, volumes).
- Timeline: time ruler, zoom and scroll, scrubbing playhead, snapping, selection, keyboard
  shortcuts, undo/redo. Every change is reflected at once (durations, lanes, waveforms).
- Export with a name and a "replace the original clip" choice, with progress and cancel.
  Tags are inherited in both cases.

## Non-goals (this version)

- Combining several clips, reordering segments, transitions, text/overlays, colour tools,
  volume keyframes (per-track volume is one value), new codecs (export stays H.264 + AAC).
- Editing while exporting the same clip.

## Anti-goals

- Never modify or delete the original file until a replacing export has fully succeeded.
- No change to recording, saving or detection. The editor must not disturb a running
  recording beyond using one extra encoder session during an export.
- No frozen or janky timeline on a 5-minute clip.

## Approaches considered

1. **Preview in the webview from the source file + render with ffmpeg on export (chosen).**
   The edit is a small description (an edit decision list); the `<video>` element plays the
   source and the preview engine jumps between kept ranges, sets playback rate and applies
   zoom as a CSS transform; audio tracks are played from extracted per-track files through
   Web Audio gain nodes. Export builds an ffmpeg filter graph from the same description.
   Cheap, instant feedback, one source of truth. Risk: preview and export can differ subtly
   (mitigated by shared time-mapping maths, tested on both sides against the same vectors).
2. Render a proxy with ffmpeg after every change. Exact, but every edit waits seconds — not
   "reactive".
3. A WebCodecs/canvas compositor. Most exact preview, far too much work and risk.

## The edit description (single source of truth)

All times are seconds (floating point) in the SOURCE clip unless stated. JSON, camelCase.

```ts
interface EditProject {
  version: 1;
  clipId: number;
  /** Kept ranges of the source, in playback order (always ascending, never overlapping). */
  segments: EditSegment[];
  /** Zoom keyframes in SOURCE time, ascending by `t`. Empty = no zoom. */
  zoom: ZoomKeyframe[];
  /** One entry per source audio track, by the clip's 1-based track index. */
  audio: AudioTrackEdit[];
}
interface EditSegment { id: string; start: number; end: number; speed: number } // 0.25..4, end-start >= 0.1
interface ZoomKeyframe { id: string; t: number; scale: number; cx: number; cy: number } // scale 1..4; cx,cy 0..1 = centre of view in the frame
interface AudioTrackEdit { index: number; included: boolean; gainDb: number } // -60..12
```

Rules (identical in TypeScript and Rust; both validate):

- Timeline time of a source time: sum over earlier segments of (end−start)/speed, plus the
  offset inside its own segment divided by that segment's speed. Total length is the sum.
- Zoom between two keyframes is linear interpolation of scale, cx, cy in SOURCE time
  (call: keyframes live in source time so a framed moment stays framed when cuts move it);
  before the first keyframe the first applies, after the last the last applies. The view
  is clamped so it never shows outside the frame (cx,cy clamped for the scale). Keyframes
  inside removed ranges are kept in the project but have no effect except as interpolation
  ends (documented; the UI hides them).
- Speed changes audio tempo with pitch preserved (preview: `preservesPitch`; export:
  `atempo`, chained for factors outside 0.5–2).
- A project with one full-length segment at 1×, no zoom, all tracks included at 0 dB is
  "unchanged": Export is disabled until something changes.

## Backend contract (Tauri commands and events; names are binding)

```
editor_open(id: i64) -> EditorMedia
  // Prepares preview media in the app cache (not the clips folder): per-track audio files,
  // waveform peaks, filmstrip. Idempotent and cached per clip (keyed by path+size+mtime).
interface EditorMedia {
  clipId: number; durationS: number; width: number; height: number; fps: number;
  videoPath: string;                 // the clip itself (already in asset scope)
  tracks: { index: number; label: string; audioPath: string; peaks: number[] }[];
      // audioPath: an audio-only file for that track, playable by <audio>; peaks: 0..1,
      // 100 values per second of source
  filmstrip: { path: string; tileWidth: number; tileHeight: number; columns: number;
               rows: number; count: number; intervalS: number } | null;
  project: EditProject | null;       // the saved draft for this clip, if any
}
editor_save_draft(project: EditProject) -> ()      // autosave; one draft per clip
editor_discard_draft(clipId: i64) -> ()
editor_export(project: EditProject, name: String, replaceOriginal: bool, ticket: u64) -> Clip
  // `ticket` names this export for editor_cancel_export; the UI makes a fresh one per export
  //   (a counter seeded from the clock).
  // Validates, renders to a temporary file, then adds it to the library.
  // Not replacing: a new clip in the same game, same createdAt as the original (call: the
  //   edit sits beside its source when sorted by date), name = `name`, tags = original's.
  // Replacing: only after the render succeeded and was verified, the original file is
  //   moved to the Recycle Bin (call) and the new file takes its place; the clip keeps its
  //   id and tags, takes `name`, its duration/size/thumbnail/tracks are refreshed.
  // The draft is removed on success. Errors leave the original untouched.
editor_cancel_export(ticket: u64) -> ()
  // Cancels the export with that ticket: at once if it runs, or from the outset if it starts
  //   later (a cancel can arrive before its export). A cancel for another ticket never touches
  //   the running export; the UI sends one cancel, no repeats. Checked one last time just
  //   before finishing changes the library or the original; from then on it is too late and
  //   the export completes (a replaced original is in the Recycle Bin).
editor_close(clipId: i64) -> ()                    // frees cached preview media for that clip
event "editor-export-progress" { clipId: number; fraction: number /* 0..1 */; etaS: number | null }
```

Exported file layout matches recorded clips so the Player and the Editor can open it again:
video (H.264, the app's current encoder and quality setting, source resolution and fps),
then a "Mix" audio track of the included tracks with gains applied, then each included
track separately with its gain applied and its original label. Omitted tracks are not in
the file. Clips with no audio tracks export video only.

Export uses the hardware encoder the recorder uses, with the CPU encoder as fallback, runs
at below-normal process priority, reports progress from ffmpeg's `-progress` output, can be
cancelled (temporary file removed), and one export runs at a time. Cache files live under
the app's data directory (respecting `OVERWORLD_DATA_DIR`), are removed on `editor_close`
and swept at startup.

## Interface

- **Entry:** an "Edit" button in the Player's details panel and an "Edit" item in the clip
  menu. The Editor replaces the Player view; Back returns to the Player. Leaving with
  unsaved changes keeps the draft (autosaved) and says so; "Discard changes" resets.
- **Layout:** preview on top (left) with transport (play/pause, time / total, frame step,
  loop off), an inspector on the right (selected segment: speed presets 0.25/0.5/1/2/4 and a
  slider; zoom keyframe: scale and position; nothing selected: clip facts), the timeline
  across the bottom, Export top-right.
- **Timeline:** ruler with adaptive ticks; zoom with Ctrl+wheel and a slider, horizontal
  scroll with wheel/drag; playhead draggable, click to seek; lanes: Zoom (diamonds), Video
  (segments with filmstrip thumbnails, speed badge, trim handles), one lane per audio track
  (waveform drawn per segment and stretched by speed; header with label, include switch,
  volume slider with dB readout). Omitted tracks are dimmed. Snapping to playhead, segment
  edges and keyframes (hold Alt to disable).
- **Editing:** Split at playhead (S), Delete selected segment (Delete; never the last one),
  drag trim handles, Add zoom keyframe at playhead (K), drag keyframes in time, delete
  keyframe, drag in the preview / wheel to set a selected keyframe's position and scale,
  Undo/Redo (Ctrl+Z / Ctrl+Y, Ctrl+Shift+Z), Space play/pause, ←/→ one frame, Shift+←/→ one
  second, Home/End.
- **Export dialog:** name field (default: original name + " (edited)"; when replacing, the
  original name), a "Replace the original clip" switch with a plain warning that the
  original goes to the Recycle Bin, summary (new length, tracks included), Export / Cancel;
  then a progress bar with cancel. On success: toast, and the Player opens the result.
- Styling from the existing design tokens and theme; keyboard accessible; honours the
  hidden-window pause rule (no playback, timers or animation while hidden).

## Risks

- Preview vs export mismatch (frame-accurate cuts, zoom interpolation) — shared test
  vectors; export cuts are frame-accurate because export re-encodes.
- Audio/video sync in preview with several `<audio>` elements — resync on seek, segment
  jumps and rate changes; drift correction when > 40 ms.
- Long clips: filmstrip and peaks are generated once and cached; timeline drawing is canvas
  based and only draws what is visible.
- Encoder session limits while a game records — falls back to the CPU encoder.

## Left to the builders

File layout, component split, canvas vs DOM for lanes, the exact ffmpeg filter expressions
(verified with the bundled ffmpeg), cache naming, visual details within the design tokens.
