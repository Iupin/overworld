# Desktop capture, quick trim, screenshot hotkey — design (1.1.0)

Approved by the owner on 2026-12-14 ("Thats right, proceed"). Three features, one release.

## Why

- **Desktop capture:** the owner wants to clip things that are not a detected game, or
  more than one window, by recording a whole screen instead of the game's window.
- **Quick trim:** cutting the ends off a clip should not need the Editor. It is the most
  common edit and should take two drags and one click.
- **Screenshot hotkey:** a still of the same thing that is being recorded, from a second
  hotkey.

## Approaches considered

- Desktop capture: (a) reuse the existing monitor capture path (`ddagrab`, system audio)
  and let it run without a game — chosen, the path exists and is tested on older Windows;
  (b) a second, parallel recorder for the desktop — rejected, two encoders.
- Quick trim: (a) lossless stream copy, start lands on the keyframe at or before the left
  handle (keyframes are 1 s apart) — chosen: instant, no quality loss, keeps every audio
  track; (b) re-encode for a frame-exact cut — rejected here, that is what the Editor is
  for.
- Screenshot: (a) capture one frame in our own process with Windows Graphics Capture —
  chosen, the picture is taken at the moment of the press; (b) start a one-shot FFmpeg
  capture — slower by the process start, acceptable only as a fallback; (c) pull a frame
  out of the recording buffer — rejected, encoded quality and up to seconds late.

## 1. Desktop capture

**What the owner sees**
- In the hero banner: a switch labelled "Whole desktop". It is a setting and survives
  restarts. Off by default.
- With more than one monitor and the switch on, a screen picker beside it: each entry
  "Display N — 2560 × 1440" with "(primary)" on the primary. With one monitor, no picker.
- While on, Overworld records the chosen screen whenever it runs and can record
  (FFmpeg present, encoder chosen), game or no game.
- Banner while on: overline "Now recording" as today; title is the detected game (logo as
  today) or "Desktop" when no game is detected; the status pill gains a "Desktop" detail.
  The theme follows the detected game as today, default theme otherwise.
- Sound is everything the PC plays (the existing system-audio mode), microphone on its own
  track as today. Per-application audio sources that need a game's process are not
  offered in this mode; show what is missing the way the banner already does.
- The mouse pointer is recorded in desktop mode (it is not in game-window mode).
- Clips saved while a game is detected are filed under that game exactly as today. Clips
  saved with no game are filed under a "Desktop" entry (its own folder `Desktop`, its own
  rail entry with a monitor icon/monogram, no artwork fetch).
- "Don't record this" is not shown in desktop mode.

**Rules**
- Settings: `desktopCapture: bool` (default false), `desktopMonitor: string | null`
  (a stable identifier of the monitor, e.g. its device name; null = primary).
- Flipping the switch or changing the screen applies live the way video settings do
  today: recording restarts, the buffer is cleared, the same toast tells the user.
- A game starting or stopping while desktop mode is on must NOT restart the recording or
  clear the buffer; only the attribution (game, theme) changes. A clip is attributed to
  the game current at the moment of the save.
- If the chosen monitor is gone (unplugged), record the primary and say so with a chip;
  the stored choice is kept so it comes back.
- Monitor capture is at native size as today (max-height does not apply); bitrate rule as
  today for monitor mode.
- Turning the switch off returns to today's behaviour exactly (game window, game audio,
  only while a game is detected).
- `OVERWORLD_NO_DETECTION=1` keeps its meaning (no game detection); desktop mode still
  works under it when the setting is on.
- The update-install gate, tray "Save clip", hotkey and in-game card behave as for any
  recording.
- Known limits to document (README + manual checklist): protected video shows black;
  on a PC with screens on two graphics adapters only the first adapter's screens are
  offered if the existing output mapping cannot reach the others (say which in the
  report); exclusive-fullscreen games may interrupt desktop duplication — the recorder's
  existing restart handling applies.

## 2. Quick trim

**What the owner sees**
- The clip preview no longer uses the browser's built-in controls. Under the video there
  is always our own bar: play/pause, current time / length, volume + mute, fullscreen, and
  a timeline with a playhead and two handles (start, end), handles at the ends by default.
- Dragging a handle seeks the video to it so the user sees the frame. With handles moved,
  play starts at the start handle and stops at the end handle. Clicking the timeline
  seeks. Handles are keyboard-operable (arrow keys = 0.1 s, Shift+arrow = 1 s) with
  proper slider roles and labels. Minimum span 1 s.
- When either handle is off its end, a "Trim" button appears with the new length
  ("Trim to 0:12") and a small "Reset" beside it. No confirmation dialog.
- Pressing Trim: brief busy state, then the same clip, shorter, handles back at the ends.
  Name, tags, game, creation date and position in the library are unchanged; duration,
  size, thumbnail and hover preview are refreshed.

**Rules**
- Backend command `trim_clip(clipId, startMs, endMs) -> Clip`. Lossless: stream copy of
  every stream (all audio tracks, their titles/metadata kept), start at the keyframe at or
  before `startMs`, end at `endMs`, `+faststart`. The result's real start may be up to one
  keyframe interval before the handle; the UI says nothing misleading (the button shows
  the selected span; after the trim the real duration is shown).
- Safety: write to a temporary file in the same folder; verify it (probes, has video,
  duration > 0 and within 2 s of the requested span); only then replace the original
  (atomic replace; the original must survive any failure, including a crash mid-way, and
  no temp file may be left behind after a normal failure). The user's clip is never lost.
- Refused with a clear message while that clip is being remixed, exported, moved, or the
  library is rescanning; trims take part in the update-install gate.
- A saved Editor draft for the clip no longer matches after a trim: if one exists, the
  Trim button asks once ("This clip has unfinished edits in the Editor. Trimming discards
  them.") and deletes the draft on confirm. No draft, no question.
- The audio-track switches, Edit, Show in folder and Delete keep working as today; they
  are disabled during a trim.
- The file's modified time changes; the library's "created" time must not.

## 3. Screenshot hotkey

**What the owner sees**
- Settings → a second hotkey field "Screenshot hotkey" under the clip hotkey, same
  control (keyboard combos and mouse buttons), empty by default, with a clear button.
  It cannot equal the clip hotkey (either field refuses the clash with a message).
- Pressing it while something is being recorded saves a PNG of that thing: the game's
  window in normal mode, the chosen screen in desktop mode. Full native resolution.
- Saved to `<clips folder>\<game folder>\Screenshots\<name>.png`, named by the same rule
  as clips (game + date + time; never overwrites).
- Feedback: the same chime and in-game card as a clip save, worded "Screenshot saved";
  in the app a toast with "Show in folder". Failures use the existing failure
  notice/toast wording style.
- When nothing is being recorded the press does nothing but a quiet in-app toast
  ("Nothing is being recorded").

**Rules**
- Setting `screenshotHotkey: string | null` (default null). Same parsing, registration,
  suspension while a hotkey field is focused, refusal handling (`hotkeyUnavailable`,
  previous value kept) and status reporting as the clip hotkey, including mouse buttons
  via the existing Raw Input watcher (one watcher serves both hotkeys).
- Capture in our own process with Windows Graphics Capture, one frame, no capture border
  where Windows allows turning it off, pointer excluded in window mode and included in
  desktop mode. The picture should be taken within about 150 ms of the press. If WGC is
  not available for the target, fall back to a one-shot FFmpeg capture of the same
  source. Never touches the game process.
- Encoding and writing happen off the hotkey path; presses while a screenshot is still
  being written are served in order or dropped with a log line, never crash.
- Screenshots are not library items in this release: the rescan ignores them, and moving
  the clips folder carries the `Screenshots` folders along.
- HDR screens: an SDR picture that is not washed out is the goal; if that is not
  achievable in this round, document the limit.

## Release

Version 1.1.0: version bump, `CHANGELOG.md`, `docs/releases/v1.1.0.md`, README sections,
manual checklist rows for the owner (real game, two monitors, HDR, exclusive fullscreen),
`docs/decisions.md` for anything deferred. Signed installer via the release script.
Publishing and installing are the lead's steps, on the owner's word.

## Non-goals

Frame-exact trim outside the Editor; screenshots in the library; region or single-window
capture in desktop mode; recording several screens at once; a screenshot button in the
banner or tray.

## Left to the builders

Component and module layout, how the "Desktop" entry is represented internally, the exact
replace-file mechanism, the WGC plumbing, visual styling within the existing design
tokens (controls must match the app's glass look and work with every game theme).
