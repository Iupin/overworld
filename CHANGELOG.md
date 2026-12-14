# Changelog

All notable changes to Overworld. The release notes shown in the app and on GitHub for each
version are in `docs/releases/v<version>.md`.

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
