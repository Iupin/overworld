# Changelog

All notable changes to Overworld. The release notes shown in the app and on GitHub for each
version are in `docs/releases/v<version>.md`.

## 1.4.0 — 2026-12-19

### Added

- **Screenshots in the library.** Screenshots are listed under their games (library schema 5,
  a `screenshots` table; existing PNGs in `<game>\Screenshots` are imported at the first start
  and followed by rescans), with thumbnails, a full-size viewer, rename, favourite, delete,
  "Show in folder" and "Copy image". Previous/next steps across clips and screenshots.
- **Videos / All / Screenshots switch** at the top of the library: three stops, a click goes to
  the nearest one; drag and keyboard work. It starts on All.
- Sidebar counts for both kinds; "Delete all…" covers screenshots too (favourites kept).
- "Screenshot saved" has an **Open** action.
- Full screen in the screenshot viewer.

### Changed

- **Typed text is kept on blur.** A clip's or screenshot's name and a typed tag are saved when
  the focus goes elsewhere (click, Tab, another window); Escape cancels; a refused rename keeps
  the old name and shows the reason.
- **Full screen lasts across previous / next**, between clips and screenshots alike (a host
  element that stays mounted goes full screen).
- Clearer wording for "Delete all…", counts under a tag filter and empty states.

### Fixed

- A tag's × pressed while another tag change was saving did nothing.
- In full screen the trim "leave" question and errors show over the video.

## 1.3.2 — 2026-12-18

### Changed

- **Save feedback at the press.** The save sound and, in a game, a "Saving clip…" card come at
  the hotkey press; the card is completed in place by the outcome. The failure sound plays only
  on failure. The thumbnail is made after the outcome (under the library gate); the save log
  line gives the time of each step.

### Fixed

- **A capture that ends is not an encoder failure.** A clean end of the capture input (exit 0)
  or a capture error (`ddagrab`, `gfxcapture`) has its own retries (1, 2, 4 s, then every 5 s)
  for as long as the session lives; it no longer uses the encoder's retries, switches to the
  CPU encoder or fails the session. Field report: whole-desktop recording stopped with
  "video capture keeps failing" after the screen was unavailable for about 15 s.
- **Capture interrupted** state: after 10 s without video the buffer bar says so and a save is
  refused instead of saving stale footage.
- **A failed game recording starts again by itself** from the engine's periodic check, with the
  current settings, encoder and FFmpeg; only the first failure is reported.
- The "Recording stopped" message no longer contains raw ffmpeg output.

## 1.3.1 — 2026-12-15

### Added

- **Microphone volume 0–200 %.** Above 100 the microphone is boosted linearly (200 = +6 dB)
  before suppression and gate and kept below full scale by the safety limiter; at 100 and
  below the path is identical to 1.3.0. Slider with a 100 % mark; the microphone test shows
  the boosted level.

## 1.3.0 — 2026-12-15

### Added

- **Month sections** in the library for the date sorts (local-time months, counts).
- **Favourites**: `clips.favourite` (schema 4), a star on the thumbnail (hover) and on the playing
  video, a Favourites filter, context-menu items.
- **Multi-select and batch delete** (`delete_clips`): checkbox, Ctrl/Shift+click, Ctrl+A, Delete;
  per-clip outcomes, Recycle Bin, clips in use skipped and reported; a highlighted warning when
  favourites are selected.
- **Delete all clips of a game** from the sidebar (`delete_game_clips`): favourites kept by the
  backend, screenshots untouched.
- **Game order** in the sidebar (`games.position`): drag, Move up/down, Alt+Up/Down.
- **Previous / next clip** in the player: edge arrows and the Left/Right keys, in the shown order.

### Fixed

- Quick trim checks the result's length from the key frame it really starts at.
- Missing thumbnails are retried at the next start or rescan (three tries per run).
- Recycle Bin refusals are reported in plain words.

## 1.2.0 — 2026-12-14

### Added

- **Recorded at full level.** The capture of a process tree is multiplied by the inverse of its
  audio session volume (at most +30 dB, ramped, tracked on its own thread); endpoint loopback
  undoes the master volume (at most +40 dB) and the session volumes only when every playing
  session is turned down. With no gain active the path is identical to 1.1.3. A chip shows a
  muted program. The recording-start log line states device layout, volumes and gains.
- **Clip loudness.** After a save, a background job brings the mixed track to -23 LUFS with one
  constant gain (boost at most +15 dB, floor -45 LUFS, true peak at most -1 dBTP); video and
  separate tracks are copied. The result is checked (box layout, start and end packets, tracks,
  duration) before it replaces the clip. Remix and Editor export follow the same rule. A
  `Normalise` action for clips not yet normalised; setting `Normalise clip loudness` (on).
- **Surround capture (experimental, off).** Process loopback in the device's channel layout
  with Overworld's own mix-down. Untested on real surround hardware.

### Changed

- A user's own FFmpeg must provide the `streamhash` muxer.

## 1.1.3 — 2026-12-14

### Fixed

- **AMD hardware encoding.** The start-up probe now feeds each hardware encoder D3D11 frames like
  the recorder does, and each hardware encoder has input paths (direct, GPU conversion for AMF,
  download) tried in order. A zero-frame encoder failure while recording steps down to the next
  path within seconds, then to the CPU encoder; what worked is remembered in `encoder.json`.
  Transient failures are retried as before and never remembered. Failure log lines keep the
  encoder's own error.
- **In-game card over full screen.** The card is shown when Windows reports a Direct3D
  full-screen app too (Windows hides its notifications then); it never activates.

### Added

- A log line per save and screenshot: outcome, sound, where the notice went, Windows' state.

## 1.1.2 — 2026-12-14

### Added

- **Import from Medal: edits.** The import also copies the videos in Medal's `Edits` folder. The
  game is taken from Medal's list, else from the file name (`MedalTV<Game><digits>`) compared
  with the games already known, else from the name split into words; otherwise the edit goes
  under "Medal edits". Choosing Medal's `Clips` folder includes the `Edits` folder beside it.

## 1.1.1 — 2026-12-14

1.1.0 was built and tested locally but not published; 1.1.1 is the same with the Whole
desktop switch moved beside the status in the header.

### Added

- **Whole desktop capture:** a **Whole desktop** switch beside the status in the header records a whole screen,
  game or no game, with the pointer and all system sound on one track (the microphone on its
  own). A screen picker chooses the screen when there is more than one; an unplugged screen
  falls back to the primary until it returns. Games starting and stopping do not interrupt the
  recording; a clip is filed under the game detected at the save, else under **Desktop**. A
  failed desktop recording starts again by itself with a backoff. An update or FFmpeg switch
  does not wait for a desktop recording unless a game is detected.
- **Quick trim in the clip player:** handles on the player's own timeline and **Trim to …**.
  Lossless (stream copy, every track kept); the trimmed file replaces the original after it is
  checked and written to disk; the start may land up to about a second early (the key frame
  before it). Asks first when the clip has an Editor draft, which trimming discards.
- **Screenshot hotkey:** a second hotkey (a key, or a mouse thumb or middle button) saves a
  full-resolution PNG of what is recorded (the game's window, or the recorded screen) to
  `<clips folder>\<game>\Screenshots\`, through Windows Graphics Capture with an FFmpeg
  fallback. Same sound and in-game card as clips.
- **Import from Medal:** Settings → Storage → Import from Medal… copies the clips Medal saved on
  this PC into the library (copy only; Medal's folder is never changed), with Medal's titles,
  dates and games, a preview, progress, cancel and a summary. Clips only in Medal's cloud are
  counted, not imported (download them in Medal first). Imported clips carry an "Imported from
  Medal" mark and have no Edit or audio switches.

### Fixed

- Clips found by a rescan (for example copied into the clips folder by hand) now get their
  thumbnails, durations and track lists.

### Known limits

- On an HDR screen, screenshot highlights brighter than the SDR white level become white.
- Whole desktop capture offers only the screens of the first graphics adapter.
- A mouse-button hotkey may not fire while a game running as administrator is in front.

## 1.0.1 — 2026-12-14

### Added

- **Mouse buttons as the save hotkey:** the two thumb buttons (Mouse 4 and Mouse 5) and the
  middle button, alone or with Ctrl, Alt, Shift or Win (other held keys, such as Shift to
  sprint, do not stop it). Watched through Raw Input in Overworld's own process, which is not
  in the input path, so no program's mouse input is delayed or changed; meant to work over
  windowed, borderless and exclusive fullscreen games. The button still does its normal job. If
  Windows refuses, the previous hotkey stays and Settings says why.
- The mouse's thumb buttons are meant to do nothing (no Back/Forward) inside the Overworld
  window.

## 1.0.0 — 2026-12-14

The first public release.

### Added

- **Recording and clipping:** automatic detection of Steam and Epic Games Launcher games and of
  games added by hand; a rolling recording of the last 15 to 300 seconds saved as MP4 with one
  hotkey (also from the tray and the header); save sounds; NVIDIA, AMD and Intel encoders with
  a processor fallback; "Don't record this" for programs that are not games.
- **Audio tracks:** a mix plus one track per source (game, microphone, chosen applications);
  the mix of a saved clip can be changed later.
- **Library and player:** filters by game, search, tags, sorting, renaming, deleting to the
  Recycle Bin, hover previews with scrubbing, a built-in player, "Show in folder".
- **Clip editor:** cuts and trims, speed changes (0.25× to 4×), zoom keyframes, per-track
  volume and mute, drafts that survive a restart, export as a new clip or in place of the
  original.
- **Microphone tools:** noise suppression (RNNoise), a noise gate, and a microphone test.
- **In-game notification:** a "Clip saved" card over windowed and borderless games, excluded
  from capture.
- **Themes:** the window's colours and background follow the current game's artwork.
- **Updates:** an update button at the bottom of the sidebar; automatic checks shortly after
  start-up and every 6 hours that only mark the button; in-app download with progress,
  signature check, silent per-user install and restart; installs wait while a game is being
  recorded, a clip is saved or an export runs; "What's new" after an update and from About.
- **FFmpeg on first start:** the installer contains no FFmpeg. Setup downloads it (about
  178 MB, once) from the FFmpeg-Builds project on GitHub, checks it against a built-in
  SHA-256 and checks that it has everything Overworld uses; "Use my own ffmpeg.exe" instead;
  "Finish later" keeps the app usable for browsing. Recording, editing and thumbnails start
  as soon as FFmpeg is there, without a restart. About names the FFmpeg in use and its
  licence.
- **Licence:** Overworld's code is MIT-licensed (`LICENSE`). FFmpeg is not part of Overworld;
  it stays under the LGPL by its authors.

### Known limitations

- The installer is not code-signed; Windows SmartScreen warns on install.
- AMD and Intel encoders are untested on hardware; Windows 10 is untested.
- No in-game card over exclusive full screen.
- An internet connection is needed once, for the FFmpeg download (or choose your own
  `ffmpeg.exe`).
