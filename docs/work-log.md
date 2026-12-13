# Overworld: work log

A factual record of the work so far, in order. Test counts and checks are given exactly as the
task reports state them. The reasons behind each decision are in `docs/decisions.md`.

Work began on 2026-12-12. All work was done on an NVIDIA RTX 3080 system on Windows 11.

## Current status (2026-12-13)

**The app does not yet run end to end.** The Tauri commands are still stubs that return "not
implemented", so the UI cannot reach the backend modules, and nothing records a game yet.

Complete and reviewed:

- Scaffold, shared types and the frozen command interface (Task 1).
- ffmpeg research and the pinned-build fetch script (Task 2).
- Encoder selection (Task 3), ffmpeg argument builders and buffer bookkeeping (Task 4), audio
  capture and the named pipe (Task 5). These three are on the `team-a` branch and are not yet
  merged into `overworld-clipper`.
- Games catalogue (Task 7 and follow-up 7b), process watcher (Task 8), theming (Task 9).
- Settings and file names (Task 10), clip library (Task 11).
- UI: shell and setup (Task 13), library view (Task 14), settings and about views (Task 15).

Not done:

- The recorder supervisor and clip saving (Task 6): in progress.
- Hotkey, app shell (tray, autostart, single instance) and the command bodies (Task 12): not
  started. Until this lands, every Tauri command returns "not implemented".
- End-to-end integration and the manual checklist on a real game (Task 16): not started.
- Bundling, installer, updater and release workflow (Task 17): not started.
- Final documentation, including the README (Task 18): not started.

How the work was organised: Tasks were run by developer agents in four teams, each in its own git
worktree and branch (`team-a` to `team-d`), and merged into `overworld-clipper` at the end of each
team's run. Every task was reviewed before it was marked complete. Where review found problems,
a fix round followed and was reviewed again.

---

## 2026-12-12

### Design and plan

The design spec and implementation plan were written and approved (commit `4fc06d9`). After
approval the owner added two requirements, and the spec and plan were updated for each:

- selectable audio sources: the game always, a chosen microphone, and allowed applications
  (`f851af0`);
- each source recorded as its own track, with a mix whose sources the user can choose per clip
  (`2192b46`). This replaced an earlier plan to mix everything into one track.

### Task 1: scaffold, shared types, frozen interfaces

Built the Tauri 2 + React 18 + TypeScript + Vite project by hand, with every module from the plan
as a compiling stub. Wrote the shared Rust types (`types.rs`), the error type (`error.rs`), their
TypeScript mirrors (`src/types.ts`), and typed wrappers for all 20 commands and 5 events
(`src/api.ts`). All commands return `NotImplemented`. JSON shapes were fixed: unit enums are
camelCase strings, `DetectEvent` is tagged by `kind`, `RecorderStatus` by `state`, and errors
serialise as `{ kind, message }`. The `windows` crate is pinned to 0.62 to match the `wasapi`
crate. Verified with `cargo test`: 7 passed, no warnings, clippy clean; `npm test`: 3 passed;
`npm run build` succeeded. Review was clean. Deferred: commands are synchronous and will need to
move blocking work off the main thread; only 3 of 20 API wrappers are tested.

### Task 10: settings and file names

Wrote settings load/save/validate and safe file names (`sanitize_file_name`, `unique_path`,
`clip_file_stem`). Verified: 28 tests passed, clippy clean. Review found that `load` treated every
read error other than "file not found" as a missing file, so an unreadable file (for example
invalid UTF-8) would be silently replaced on the next save. The fix moves any unreadable or
unparseable file to `settings.json.bad` (copying if it cannot be moved). At the same time a
container-level serde default was added to the settings types, so a file missing fields loads
with defaults instead of being treated as corrupt. After the fix: 33 tests passed, no warnings,
clippy clean. Re-review was clean.

### Task 7: installed-games catalogue

Wrote a parser for Steam's VDF/ACF format, a Steam library scan, an Epic manifest parser, manual
entries, and the combined catalogue. Malformed or half-written files are skipped. Hand-written
fixtures cover two drives, truncated files and garbage files. Verified: 20 new tests; full suite
27 passed, no warnings, clippy clean. Review was clean. Three minor findings were judged real for
a public release and became follow-up Task 7b (see 2026-12-13).

### Task 13: UI shell, theme application, first-launch setup

Wrote `applyTheme`, the hotkey recorder (`formatHotkey`, `HotkeyInput`), the first-launch setup
screen, the app shell with header status, missing-source and microphone indicators, and the dark
base style. Verified: `npm test` 42 passed, no warnings; `npm run build` succeeded. Not checked
visually in a running window, because the backend is still stubbed. Review was clean. Review led
to two rulings: `transparent` is allowed inside `color-mix()`, and a hotkey must include a modifier
unless it is F1–F24.

### Task 11: clip library

Wrote the SQLite clip library: games, clips, tags and per-clip audio tracks; rename (file first,
then row), tags, mix changes, delete to the Recycle Bin, folder rescan and repoint. Verified: 26
new tests; full suite 53 passed, no warnings, clippy clean. Review found three problems: rescan
could drop rows when a file check errored or the row was outside the clips folder; rescan could
delete a row that had been renamed in the meantime; and a folder with a sanitised game name did
not match its game. The fix drops a row only when its file is confirmed missing under the clips
folder, deletes conditionally on the path, matches folders by exact or sanitised name ignoring
case, makes repoint ignore case, and makes delete safer. After the fix: full suite 59 passed, no
warnings, clippy clean. Re-review was clean. Merged into `overworld-clipper` (`9d0d479`).

### Task 8: process matching and the watcher

Wrote the matcher (which process is a game, which window is the target), the event logic, the
2-second watcher thread, and Windows process and window enumeration using query-only access. A
cloaked-window check was added after the manual enumeration listed hidden system windows.
Verified: full suite 53 passed, 2 ignored, no warnings, clippy clean. A manual enumeration run
listed real processes and windows with plausible sizes; a real Steam game start was left for
integration. The watcher tests were written together with the code, not before it; the report
states this. Review found two problems: the current game "exited" on any poll where its window was
missing, and a panic in an event callback killed the watcher silently. The fix keeps a game
current while any of its processes lives, lets a cloaked window keep but not start a game, catches
panics per poll, reports a monitor change as a target change, and caches monitor indices. After
the fix: `cargo test` 90 passed, 2 ignored, no warnings. A real start event was seen for a game
that was already running on the development machine; a real stop event is left for integration.
Re-review (on 2026-12-13) was clean.

### Task 14: library view

Wrote the clip filter and sort, the clip grid and cards, inline rename, the tag editor, the player
with per-track mix tick boxes, and the game rail. Verified: `npm test` 90 passed, no warnings;
`npm run build` succeeded. Review found that the game rail was not refreshed after a delete. The
fix refreshes the rail and tags after a delete (returning to "All clips" when a game's last clip is
deleted), releases the video file before a mix change and restores position and paused state
afterwards, and clears a rename error on blur. After the fix: `npm test` 100 passed, build
succeeded (checked in a clean temporary worktree, because another task's uncommitted work was in
the shared one). Re-review was clean.

### Task 15: settings and about views

Wrote the Settings view (clips folder with move prompt, hotkey, clip length, quality, audio
sources, start with Windows, manual games, ignored executables) and the About view (versions,
ffmpeg licence and source link, privacy note). Applied the hotkey modifier rule to `formatHotkey`.
Verified: full `npm test` 132 passed, no warnings; `npm run build` succeeded. Review was clean on
2026-12-13. Integration notes carried forward: the dialog permission must be granted for the
exe picker, and the About link needs an opener.

Work was paused at the end of the day and resumed on 2026-12-13.

---

## 2026-12-13

### Team D merged

The UI branch (Tasks 13–15) was merged into `overworld-clipper` (`8095df1`).

### Task 2: ffmpeg research and the pinned build

Ran about 30 capture experiments with throwaway tools (a window that flashes on each wall-clock
second, a multi-slot pipe writer with a different tone per slot, a sync analyser, and a headless
Edge playback check). Each finding is marked verified or unverified in
`docs/research/2026-12-ffmpeg-capture.md`. Main results: audio and video must be separate ffmpeg
processes; the concat protocol, not the concat demuxer, gives exact timing; a join across a
resolution change plays in Edge; window capture gives no frames while the window is static or
minimised; no cheap GPU tone-mapping exists for HDR; an LGPL build has everything needed except
`libx264`. Chose and pinned BtbN/FFmpeg-Builds `n9.1-7-gb19b76de55-20261130` (LGPL v3). Wrote
`scripts/fetch-ffmpeg.ps1`, which was tested for a fresh install (16.9 s), a second run (skipped,
1.6 s), a wrong zip hash (exit 1, no file written) and an existing wrong binary (replaced). The
spec and plan were updated to the findings (commit `13f89ac`). As a result, recording became two
ffmpeg processes on a shared epoch and the CPU encoder became `h264_mf`.

### Task 9: theming

Wrote palette extraction and contrast adjustment, Steam artwork and store-search URLs, download
with a 10 s timeout, exe-icon colours as a fallback, and the per-game theme cache. A manual
network check (outside the test suite) fetched real artwork and confirmed 404 handling. Verified:
`theme::` 24 passed; full suite 90 passed, 2 ignored, no warnings, clippy clean. Review found that
a partial network failure was cached as a degraded theme, and that an undecodable image or an
unparseable search reply counted as a definitive "missing" and was cached; neither case was
tested. The fix caches only when nothing failed transiently, checks downloaded files by content,
treats an unparseable search reply as transient, drops the "first result" store-search fallback in
favour of an exact normalised match, and removes leftover temporary files. After the fix:
`theme::` 32 passed; full suite 98 passed, 2 ignored, no warnings, clippy clean. Re-review was
clean.

### Task 7b: detection follow-up

Skipped Epic DLC and non-game manifests, stripped a UTF-8 byte-order mark, normalised Steam and
Epic install paths, made the monitor-index cache rebuild for a handle with no index and after
30 seconds, and added a store-search pass that ignores punctuation. Added fixtures for each case,
including a text-truncated Epic manifest. Verified: targeted run 86 passed, 2 ignored; full suite
`lib 112 passed; 0 failed; 2 ignored`, no warnings, clippy clean. Review was clean.

### Team B merged

The detection and theming branch (Tasks 7, 8, 9, 7b) was merged into `overworld-clipper`
(`dafb1ee`). On the merged branch: `cargo test --lib` 169 passed, 2 ignored; `npm test` 132
passed.

### Task 3: encoder selection (on `team-a`)

Wrote the probe order (NVENC, AMF, QSV, `h264_mf`), the probe command from the research, a probe
runner with no console window and a 10 s kill timeout, and a driver-keyed cache. Verified: 12 unit
tests passed; full suite 76 passed, 3 ignored, clippy clean. The ignored tests passed on the
development machine: the bundled ffmpeg probes NVENC and CPU successfully, a stuck encode is killed
at the timeout, and the driver key is non-empty. AMF and QSV could not be checked on hardware.
Review was clean. Deferred: probe failure reasons are not logged, the cache key should include the
app or ffmpeg version, and probing can block for up to about 40 s.

### Task 4: ffmpeg argument builders and buffer bookkeeping (on `team-a`)

Wrote the builders for video, audio, save (join), re-mix, title read-back and thumbnail commands,
and the segment-list parser and selection helpers, following the research's argument lists.
Verified: 34 tests passed; full suite 110 passed, 4 ignored, clippy clean. An ignored test with the
bundled ffmpeg passed: it wrote test-pattern segments into a folder with spaces and non-ASCII
characters, joined them with two titled tracks into a Unicode path, read the titles back,
re-mixed, joined video-only and made a thumbnail. It did not use real capture or the real
encoders. Review was clean. Points handed to Task 6: filter mix indices outside the source range,
clamp the repaired segment start to its end, return a clear error for an empty video list, clamp
bitrate at 60,000 kbps, and make sure monitor mode passes the monitor's native size.

`overworld-clipper` was merged into `team-a` (`041d1b7`) before Task 5.

### Task 5: audio sources, mixer and named pipe (on `team-a`)

Wrote Windows build detection and the capture-mode choice (22000 and above for window capture and
per-process audio), the pure mixer, per-source capture threads with jitter buffers, microphone and
audio-app listing, the named-pipe server, the real-time writer, and the supervisor that attaches
and detaches sources every 2 s. Verified: `cargo test` 250 passed, 11 ignored, clippy clean; the 5
ignored integration tests with the bundled ffmpeg passed (system capture 2.999 s for 3 s;
missing microphone 3.009 s with the microphone reported missing; process capture 3.000 s).

Review found two problems: allowed apps were captured with their process trees, so multi-process
apps were captured twice and a launcher that started the game could carry the game's audio; and
each source's buffer latency drifted up to its 200 ms cap and never recovered. Fix round 1
captured each allowed-app process on its own, added a drift trim, bounded stop time when a source
is stuck, excluded the app's own process tree from the audio-app list, de-duplicated apps ignoring
case, and restricted the pipe to the current user and SYSTEM (the default had let Everyone read
it). After round 1: `cargo test` 265 passed, 11 ignored; ignored tests 5 passed.

Re-review found that the new trim fired on audio the writer owed after waking late, causing drops
or gaps. Fix round 2 moved the trim to once per writer wake and counted owed audio, set a 30 ms
margin based on a measured writer wake interval (mean 15.60 ms, p99 16.24 ms), shared one stop
budget, and moved tight timing checks into ignored tests. After round 2: `cargo test` 268 passed,
16 ignored, clippy clean; ignored tests 10 passed (system capture 2.996 s, missing microphone
2.992 s, process capture 2.992 s). Re-review was clean.

No real allowed app was captured in a test. Still to check with a real game: whether capture of an
exited process errors or goes silent, and whether the margin holds with real packet sizes.

### Task 6: recorder supervisor and clip saving

In progress. Not yet built: the supervisor that runs and restarts the two ffmpeg processes, the
rolling-buffer housekeeping, saving a clip, and the monitor-mode foreground pause.
