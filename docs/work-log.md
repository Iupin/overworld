# Overworld: work log

A factual record of the work so far, in order. Test counts and checks are given exactly as the
task reports state them. The reasons behind each decision are in `docs/decisions.md`.

Work began on 2026-12-12. All work was done on an NVIDIA RTX 3080 system on Windows 11.

## Current status (2026-12-13, end of day)

**The app is built and runs end to end, but nobody has used it with a real game yet.** All
testing so far is automated: unit tests, live tests against the bundled ffmpeg, and an
end-to-end test with real window capture and real audio capture of a test window of our own.

Done:

- Every module: detection, theming, encoder choice, audio capture, the recorder, the clip
  library, settings, the hotkey, the app shell (tray, autostart, single instance, command
  bodies), the engine that joins them, the log file, and the UI (Tasks 1–16, each reviewed
  clean, several after fix rounds).
- Bundling: the ffmpeg sidecar and its licence, the per-user NSIS installer, the updater with
  its own key pair, and a release workflow (Task 17), plus one review fix commit (`27907e9`).
  Whether that fix's re-review was finished is not recorded in the sources used for this log.
- Documentation: `README.md`, this log, `docs/decisions.md`, `docs/release-checklist.md`
  (Task 18).

Last verified state: after the Task 17 review fix (`27907e9`), `cargo test` 419 passed,
46 ignored, and `npm test` 147 passed. Before that fix, Task 17's implementer also ran clippy
(no warnings), `npm run build` and `npm run tauri build` (both succeeded) and the end-to-end
test (passed), and checked that the installed build started and chose the NVIDIA encoder.

Not verified:

- Recording a real game. Every manual-checklist line that needs a game, a microphone, a second
  monitor, Windows 10 or AMD/Intel hardware is marked "NOT RUN — for the owner"
  (`docs/manual-checklist.md`).
- AMD (AMF) and Intel (QSV) encoding, on any hardware.
- Windows 10.
- Anything that needs eyes on the screen: the window, the tray icon and menu, notifications,
  the folder picker, the About page, the SmartScreen prompt, and whether Windows draws a yellow
  capture border.
- The release workflow on GitHub, and auto-update (no repository yet).

What the owner still has to do (details in `docs/release-checklist.md`):

- Run the manual checklist with a real game. The installed build was left installed on the
  development machine for this (in `%LOCALAPPDATA%\Overworld`, not running, no autostart entry).
- Choose the app's licence and add a LICENSE file.
- Create the GitHub repository, set the updater endpoint, add the `TAURI_SIGNING_PRIVATE_KEY`
  secret, back up the updater private key, and make the first tagged release.
- Have the bundled H.264 and AAC encoders checked legally; optionally mirror the ffmpeg archive.
- Get AMD, Intel and Windows 10 test reports from volunteers.

How the work was organised: Tasks were run by developer agents in four teams, each in its own git
worktree and branch (`team-a` to `team-d`), and merged into `overworld-clipper` at the end of each
team's run. The last four tasks (12, 16, 17, 18) ran on one branch, `shell`. Every task was
reviewed before it was marked complete. Where review found problems, a fix round followed and was
reviewed again.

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

### Task 6: recorder supervisor and clip saving (on `team-a`)

Wrote the recorder: one session thread per recording that owns the video ffmpeg, the audio
ffmpeg and the audio capture; one list file per video run; video-only restarts that keep the
buffer; audio restarts that start a new epoch; crash backoff (1, 2, 4 s, then Failed) and the
window-to-monitor fallback; housekeeping that keeps the clip length plus 5 s; saving through a
temporary file and a locked final rename; re-mixing; a process-wide kill-on-close job object for
every ffmpeg child; and a 60,000 kbit/s bitrate cap. Also folded in the points handed over from
Task 4 (mix indices filtered, repaired segment start clamped to its end, a clear error when there
is no video yet, monitor mode at the monitor's native size). Verified: `cargo test` 288 passed,
35 ignored, clippy clean; the recorder's ignored tests with the bundled ffmpeg (a test pattern and
a tone writer on a real named pipe, no screen or audio capture) 19 passed, run 4 times. They
covered a rolling buffer, a 5.00 s clip with 3 audio tracks and correct titles, a re-mix that
changes only the mix, a short buffer, a missing drive, a Unicode game name, a 411-character path,
overlapping saves, a killed video process, a retarget across a size change, the monitor-mode
pause, audio crashes and layout changes. No ffmpeg was left running after any test. The
supervisor and save code were written together with their tests, not strictly before; the report
says so.

Review found three problems: stopping (or a replacing start) deleted the buffer under a running
save, so quitting right after the hotkey lost the clip; a retarget after a monitor fallback and a
pause left the session stuck paused; and a change of game process cleared the buffer even in
whole-system audio mode. Fix round 1 handed buffer deletion to the last running save, cleared the
pause on retarget, restarted audio for a new process only in per-process mode, added
`set_clip_seconds` so a clip-length change applies at once, made audio changes without running
audio start it in place, attributed join errors more accurately, started children suspended until
they are in the job, and ordered status updates. After round 1: `cargo test` 293 passed,
42 ignored; recorder ignored tests 26 passed, run 3 times.

Re-review found two more: after audio had given up, a layout change could start audio of a
different layout in the same epoch; and housekeeping could do slow deletes while holding the lock
that saves and stop need. Fix round 2 starts a new epoch in that case, caps current-epoch deletes
at 16 per round under the lock, moves the other deletes to a background thread, and holds one
lock across "decide a status change and report it". After round 2: `cargo test` 295 passed,
44 ignored; recorder ignored tests 28 passed. Re-review found that a test-only gate serialised
saves, so the overlapping-saves test no longer proved overlap. Fix round 3 replaced the gate with
one that lets saves meet inside the save path and cannot hang, and moved old-epoch deletion to the
background. After round 3: `cargo test` 295 passed, 44 ignored; recorder ignored tests 28 passed.
Re-review was clean. Team A (Tasks 3–6) was done.

The previous documentation pass (decisions log and this work log) was merged into `team-a`
(`00f531d`). The branch `shell` was created from it for the last four tasks.

### Task 12: hotkey, app shell and command bodies (on `shell`)

Wrote the hotkey parser and registration (new key first, old key released after; a taken key
returns "already in use" and keeps the old one), the app paths and state, the tray (Open, Save
clip, Quit), single instance, hide-on-close, autostart, the save flow with notifications, the
settings flow with serialised writes, first-launch setup, the clips-folder move, the library and
theme commands, the folder picker, the About data, and all 20 command bodies as `async` functions
that do blocking work off the main thread. Set the content security policy, the asset-protocol
scope and the webview permissions. Verified: `cargo test` 313 passed, 35 ignored, clippy clean;
`npm test` 133 passed; `npm run build` succeeded. A smoke run of `npm run tauri dev` started the
app with no errors in its output and chose the NVIDIA encoder; nobody looked at the screen, and
setup was not completed in that run. That run created the app's normal data folder
(`%LOCALAPPDATA%\app.overworld.clipper`), which was left in place; later runs used a separate
folder.

Review found two problems, both in the clips-folder move: a failure part-way could leave files
moved while the library and settings still pointed at the old folder, so the next rescan would
delete those rows and lose names and tags; and removing the old folders afterwards could delete a
clip saved during the move. The move then needed four fix rounds, because each round closed one
hole and re-review found the next:

- Round 1 moved files one at a time with an immediate repoint and full rollback, removed only
  empty folders, filled in a rescanned row's tracks in the save flow, added numpad key names, made
  the settings private with a testable commit path, and refused a second concurrent move. After
  it: `cargo test` 326 passed, 35 ignored; `npm test` 134 passed. Still open: a file whose repoint
  and move-back both failed left a row pointing at no file.
- Round 2 added retries and persisted such cases in a repair file applied before every rescan,
  with truthful messages. After it: `cargo test` 345 passed, 44 ignored (the count now included
  the recorder tests merged from `team-a` in `21e62f5`). Still open: a second move while a repair
  was outstanding, an unreadable repair file treated as empty, a crash mid-move, and files left in
  both places not reported.
- Round 3 refused folder changes while repairs are outstanding, made read errors postpone rather
  than count as empty, added the "move in progress" marker with start-up reconciliation, reported
  files in both places, made postponed rescans visible in the UI, and made deleting a stuck clip
  delete its real file. After it: `cargo test` 355 passed, 44 ignored. Still open: a read-only clip
  moved across drives could leave an undeletable copy that blocked rescans under a misleading
  message.
- Round 4 (a fresh implementer) handled read-only files, made the repair message name the files
  and what is wrong with each, never recycled a file another row holds, made delete wait for a
  running rescan and refuse during a move, and ignored a stale marker. Its read-only tests could
  not fail first on NTFS, because Rust's file delete already ignores the read-only attribute there;
  the helper is kept for other file systems. After it: `cargo test` 360 passed, 44 ignored, clippy
  clean; `npm test` 134 passed. Re-review was clean.

Each round's failure cases were injected through a test seam, and each fix was checked by
disabling it and watching its test fail. The design and its accepted risks are in
`docs/decisions.md` ("Moving the clips folder").

### Task 16: integration, log file and end-to-end test (on `shell`)

Wrote the engine that joins detection, theming and the recorder (ordered status delivery on its
own thread, per-game theme locks, no-ops for events without a game, clip length applied at once,
quality at the next game start, "No working video encoder" instead of a silent CPU fallback), the
log file with rotation, encoder hardening (the app version in the cache key, no cache with an
unknown driver key, logged rejection reasons), and the `OVERWORLD_DATA_DIR` developer switch, which
also moves the WebView2 profile and skips autostart. Hardened the UI: subscription failures are
handled, theme errors stay out of the status line, and Settings keeps separate error channels.
Wrote the manual checklist.

Verified: `cargo test` 393 passed, 0 failed, 46 ignored; clippy no warnings; `npm test` 147 passed
(13 files); `npm run build` and `npx tauri build --no-bundle` succeeded; the encoder tests with
the real probes 25 passed. The content security policy was checked in a release build: zero
console errors, IPC working, thumbnails loading through the asset protocol.

End-to-end test, no game: a small animated window of our own, registered as the only game in a
temporary profile, recorded through the real watcher, engine and recorder with real Windows
Graphics Capture and WASAPI process loopback through the bundled ffmpeg. Only the theme fetch was
faked, so the test exe's name was not sent to Steam. It passed **7 of 7 runs**. Measured: encoder
probe and recorder creation 292–331 ms; window to `Buffering` 2.11 s every run (the 2 s watcher
poll dominates); window to first 1-s video segment 2.42–2.51 s; clips of 9.00 s (4 runs) or
10.00 s (3 runs), with 540 or 600 decoded frames, exactly 60 fps, no dropped frames; streams H.264
video, audio 0 `Mix` (default), audio 1 `Game`; save time 325–426 ms; window closed to `Idle`
1.21–1.36 s; both ffmpeg processes gone within about 1.3 s every run. No consent prompt blocked
capture. Whether Windows drew a yellow border could not be seen.

Smoke runs of the real app, each with `OVERWORLD_DATA_DIR` set to a temporary folder, observed
through the page text read over WebView2's debugging protocol and the log, not on screen: a fresh
profile showed the setup screen with the microphones listed; a profile with setup complete showed
the library, and the then-default hotkey Alt+F10 was refused as already in use (`Ctrl+Alt+Shift+F11`
registered); a release build with no ffmpeg beside it showed "No working video encoder" and logged
each rejected encoder with its reason. No process was left running. Review was clean. The Alt+F10
finding led to a new default hotkey, Ctrl+Shift+F8 (see `docs/decisions.md`).

### Task 17: polish, bundling and release (on `shell`)

Polish: the default hotkey became Ctrl+Shift+F8; the log no longer panics on a broken console and
reopens itself after a failed rotation; the default theme is shown at once when a new game
replaces another; with no working encoder, the next game start runs one background re-probe and
records the current game if it succeeds; one shared "last lines" helper for ffmpeg errors.

Bundling: the ffmpeg sidecar and its LGPL v3 licence text (extracted and hash-checked by the
fetch script, which also gained an optional mirror, tested by pointing the primary URL at a 404)
are bundled; `build.rs` stops with a clear message when either is missing; About shows the
licence. The installer is NSIS only, per user, unsigned. An updater key pair was generated; the
private key is outside the repository, and the public key and an empty endpoint list are in
`tauri.conf.json`. The app checks for updates once, 15 s after start-up, never while recording.
The release workflow builds on a `v*` tag and makes a draft release. Its YAML and PowerShell steps
were checked locally, and the `latest.json` step was run against the real build; **the workflow
has not been run on GitHub**.

Verified: `cargo test` 411 passed, 0 failed, 46 ignored; the end-to-end test passed again after
the changes (14.7 s); clippy no warnings; `npm test` 147 passed (13 files); `npm run build`
succeeded; `npm run tauri build` produced `Overworld_0.1.0_x64-setup.exe` (47.89 MiB) and its
`.sig`. The installer was run silently for the current user: it installed `overworld.exe`,
`ffmpeg.exe` and the licence file (both with their pinned hashes) into `%LOCALAPPDATA%\Overworld`,
with Start-menu and desktop shortcuts and an uninstall entry. The installed app, started with a
temporary data folder, logged its start, found `ffmpeg.exe` in the install folder, chose
`h264_nvenc` 0.7 s after start, and logged `update checks off: no update endpoint is configured`.
The installed ffmpeg reported the pinned version. The About page and the SmartScreen prompt were
not looked at. The app was left installed and not running, with no autostart entry.

A fix commit after review, `27907e9`, changed three things:

- A game that was already running, or that started, before the recorder was ready (the encoder
  probe still running) was not recorded until it restarted. Now it is recorded as soon as the
  recorder is ready. On a first launch that is after the encoder choice, which can take up to
  about 40 s. Also, after the engine has shut down, no late recording start can happen.
- The updater checked the recording state before downloading but not after. A download can take
  a while, and the installer closes the app. Now it checks again after the download. If a game is
  being recorded then, the update is postponed (logged `update postponed: a game is being
  recorded`) and offered again at the next app start.
- The release workflow ran the project's build and tests in the same job that held the write
  token. It is now two jobs: `build`, with a read-only token, runs the tests and the signed build
  and uploads the files as a workflow artifact; `release`, with the write token, only downloads
  that artifact and creates the draft release. It has still not been run on GitHub.

After the fix: `cargo test` 419 passed, 46 ignored; `npm test` 147 passed.

### Task 18: documentation

Wrote `README.md` and `docs/release-checklist.md`, brought `docs/decisions.md` up to date with
the recorder, audio, app shell, clips-folder move, engine, hotkey and release decisions, and
added this log's entries from Task 6 onwards. Commands, paths, setting names and defaults were
checked against the code and configuration by reading them; no build or test was run for this
task.

## 2026-12-13: final whole-branch review and fix wave (on `shell`)

A review of the whole branch found no critical problems, but a list of cross-module issues.
They were fixed in two commits, the first before the owner's first test with a real game:

- **Before the owner's test.** Library rescans added the recorder's own temporary files as clips
  (now one shared name check; leftovers are deleted at start-up). A failed recorder was not
  reported, and the hotkey then saved the stale buffer as "Clip saved" (now one "Recording
  stopped" notification, and a failed session refuses footage older than 10 s; a running session
  still saves a still picture). With no working encoder the hotkey said "No game is being
  recorded" (now "Recording is off: No working video encoder"). Save feedback depended on the
  Windows toast, which Windows hides during full-screen games (now Overworld plays its own save
  and failure sounds, setting `saveSound`, and shows a failed save in the window; toasts are
  silent). Before setup, the tray's Save clip said "the clips folder  is not available" and the
  engine recorded anyway (now "Finish setup first", and recording starts when setup completes).
- **Before public release.** Clips left in an old folder after "Don't move" did not play after a
  restart (every clip folder is now in the asset scope; the player shows an error instead of a
  blank). A hardware encoder failing at recording time had no fallback (now one CPU retry per
  session, kept for the run if it works, never cached). Rescanned Overworld clips lost their
  tracks (now read from the file; probes time out after 10 s). Rename and mix changes ignored a
  running folder move (now refused as busy, like delete). A briefly locked settings file was set
  aside as `.bad` (now retried; a lasting read error leaves it alone). Updates postponed for a game
  and failed installs were silent (now notifications). Ignored executables pasted as full paths
  did not match (now stored as file names). The delete button promised the Recycle Bin
  unconditionally (now "if the drive has one").

Not changed (accepted or documented): "Move clips" moving whole first-level folders, the monitor
index on multi-adapter machines, capture-target stickiness, and the rest of the deferred list.

Verification after the fixes: `cargo test` 446 passed, 48 ignored; `cargo clippy --all-targets`
no warnings; `npm test` 150 passed; `npm run build` succeeded; the end-to-end test with the
animated test window passed 3 runs out of 3 (clips of 9–10 s at 60 fps, idle 1.1–1.3 s after the
window closed); the 30 ignored recorder tests (live ffmpeg) all passed, including the two new CPU-fallback tests. Details are in the fix report
(`.superpowers/sdd/2026-12-12-overworld-clipper/final-fix-report.md` in the main checkout).

## 2026-12-13 — Owner's first real-game test

The owner recorded a real game with the installed build. No yellow capture border was seen. Three
defects were found from the saved clips, the log and the settings file:

- **Allowed-app tracks recorded everything except the app.** An allowed app was captured with
  process loopback `include_tree = false`, which is Windows' exclude mode (all system audio except
  that process tree), not "this process without its children" (no such mode exists). A voice-chat
  track carried an unallowed music player's sound, two app tracks shared content, and the mix
  doubled sounds. Fix: the exclude mode is gone; each allowed app is captured in include mode on
  its root processes only, never inside or above the game's tree, never twice (pure
  `app_roots` with unit tests, and a live two-tone isolation test that fails with the old mode).
- **Ignored executables did nothing.** Entries not ending in `.exe` were dropped silently, so the
  owner's entry for a crosshair overlay utility (detected as a game, window capture of its small
  windows failing) was never stored. Fix: names get `.exe`, paths are shortened, invalid entries
  are rejected with an inline error; a **Don't record this** header action ignores the current
  program; a current game whose target becomes ignored is no longer kept alive by a windowless
  helper, so the stop comes at the next poll.
- **A playing music player was not offered.** The application list showed only sessions in the
  Active state and loaded once when Settings opened. Fix: Active and Inactive sessions on every
  output, windowless children shown as their app, Windows components and Overworld left out, tick
  boxes with a "playing" mark, refreshed every 3 s and on focus.

Checked and left unchanged: the game capture already used the include mode; System mode is
unchanged; a retarget resets the video restart counters, so window-capture failures on a tiny
window do not reach the CPU-encoder fallback once the target moves to a normal window.

## 2026-12-13 — Owner's second real-game test; UI refresh (on `shell`)

**Second real-game test.** The owner tested again with a build containing the audio fixes and
reported that the allowed-app audio fix works: application tracks now carry the chosen
application's sound.

**UI refresh.** The interface was restyled to a modern desktop look, without behaviour changes
(design: `docs/superpowers/specs/2026-12-13-ui-refresh-design.md`; decision: "UI refresh" in
`docs/decisions.md`):

- design tokens derived from the four theme variables, theme cross-fade, the game's artwork as a
  blurred backdrop under a scrim, the app's own title bar (`decorations: false`, `shadow: true`,
  four window permissions added);
- a header with the current game, status and a **Save clip** button (the existing
  `save_clip_now` flow), an icon sidebar with game tiles and clip counts;
- clip cards with a hover preview that scrubs with the pointer;
- the player as a full view with a track mixer; a mix change keeps the video's size and last
  picture and shows "Updating mix…";
- Settings in sections (Recording, Audio, Games, Hotkey, Storage, About);
- in-window toasts for saved and failed clips; animations and the applications refresh pause
  while the window is hidden; reduced motion is respected.

Review leftovers fixed in the same work: the applications list has an in-flight guard, ignores
late answers and keeps its order while it is hovered or focused (it is re-sorted when the section
opens); a rejected ignored-executable or application name stays in its field; a mix error in the
player is labelled as a mix error even while the delete confirmation is open; a right-click
inside an open clip menu no longer moves the menu.

A preview harness (`preview/`, run with `node preview/shoot.mjs <folder>`) renders the real
interface in headless Edge with mocked Tauri calls and generated artwork, and captures the
screenshots used to review the work; `preview/contrast.py` measures text contrast from them.

A smoke run of the release build (temporary `OVERWORLD_DATA_DIR`, page read over WebView2's
DevTools protocol) showed that WebView2 keeps `document.visibilityState` at "visible" while the
window is minimised or hidden to the tray, so nothing paused. Fixed: Rust emits
`main-window-shown` on hide, show, minimise and restore, and the interface uses it. In the
second smoke run the window commands (maximise, restore, minimise, start dragging, close) were
allowed by the capability, close hid the window and left the app running, minimise and close
marked the page hidden, a second launch showed the window again, and the console had no errors.

The first smoke run picked up a game the owner had running and buffered it for about 10 seconds
before the run was stopped by process id; nothing was saved and the temporary folder held the
buffer. The second run put that game's executable on its own ignore list and stopped itself if
any game was picked up (none was).

Verification: `npm test` 205 passed (17 files); `npm run build` succeeded; `cargo test` 465
passed, 50 ignored; `cargo clippy --all-targets` no warnings; `npm run tauri build` produced the
signed-update installer. Not verified on screen: window drag, snap and edge resize of the
undecorated window, the theme cross-fade with a real game, and the hover preview in WebView2
(manual checklist U1–U8).

### UI refresh: fix round 1 (review findings)

- Starting hidden in the tray (`--minimized`, the autostart default) no longer leaves the page
  believing it is shown: it asks the window once at start-up; window focus counts as shown.
  Transitions are off while hidden.
- The header's Save clip honours the hotkey and tray's save-in-progress flag (`SaveInProgress`
  error; the flag is released after success, failure or a panic).
- Player: track switches use `aria-disabled` during a remix, so keyboard focus stays; the last
  frame is held until the remixed file has loaded or failed; a load error keeps the frame's box
  with the message inside; the player takes focus only once when it opens.
- Wording ("switched on"), a fictional name in a comment, a manual-checklist line for the
  maximised frameless window, and the visibility state reset after every test.

The app was not started in this round. Verification: `npm test` 211 passed (17 files); `npx tsc
--noEmit` clean; `cargo test --lib` 470 passed, 50 ignored; `cargo clippy --all-targets` no
warnings; `npm run tauri build` produced the installer.

### Owner test 2 (2026-12-13)

Theme lock while a game runs; own synthesised save sounds; the in-game "Clip saved" card (a
separate topmost window, no focus, click-through, excluded from capture, top left of the
game's monitor, game-themed, setting `ingameNotification`); artwork icons in the sidebar and
on clip cards; the tag filter applies at once; a click on the player's empty background goes
back; developer switch `OVERWORLD_NO_DETECTION`. See decisions, "Owner test 2".

The app was not started: the owner's installed Overworld was running, so a development
instance would have handed over to it (single instance). The card window was checked with
unit tests (geometry, routing, content, theme choice, page behaviour) and harness screenshots
of the real card page; its window behaviour (no activation, click-through, capture exclusion,
transparency, placement, Alt-Tab) is in the manual checklist (N1–N8) for the owner.

## 2026-12-13 — Microphone noise suppression, noise gate and microphone test (on `shell`)

Requested by the owner. See decisions, "Microphone noise suppression, noise gate and
microphone test".

- Settings `audio.micNoiseSuppression` (`off`/`on`) and `audio.micNoiseGate` (`enabled`,
  `thresholdDb` -70..-10, default -45; clamped when read). Defaults when missing.
- Noise suppression with `nnnoiseless` 0.5.2 (RNNoise in pure Rust, BSD-3-Clause, model built
  in); noise gate with RMS detector, 6 dB hysteresis, 5 ms attack, 150 ms hold, 150 ms
  release. Order: volume, suppression, gate; microphone slot only; applied in place during a
  recording. With both off the microphone samples are bit-identical to before (tested).
- Measured cost of suppression: about 6.3 ms of CPU per second of audio (release build).
- Microphone test in Settings → Audio: `start_mic_test` / `stop_mic_test`, events `mic-level`
  and `mic-test-ended`; its own shared-mode capture; plays on the default output after the
  same processing; live dB meter with peak, gate threshold marker and gate state; stops on the
  button, leaving the section or Settings, hiding or minimising the window, exit, device
  failure or after 2 minutes; muted while a recording could capture the playback.
- `THIRD-PARTY-NOTICES.txt` (nnnoiseless and its dependencies) bundled beside the ffmpeg licence.

Not heard and not run in the app: the real microphone and output were opened once by an ignored
test playing silence. The owner's checks are M1–M10 in the manual checklist.

### Microphone work: fix round 1 (review findings)

- Playback cushion for the microphone test (`audio/playout.rs`): silence primes the output at the
  start and after an underrun, at most 25 ms sits in the device, clock drift is absorbed by
  repeating or dropping whole 10 ms blocks with 2 ms splices; simulated with +-0.5 % drift and
  late wake-ups. The test thread runs under MMCSS "Pro Audio" with no per-packet allocation; a
  failed output is reopened once a second at most.
- Muting by guard (`audio/monitor_mute.rs`): a loopback that could record Overworld (System mode,
  or a process tree containing Overworld) mutes the test and empties its output before it opens.
  Replaces the 250 ms status poll and its leak window.
- Click-free suppression switch (aligned cross-fades, 10 ms splices); NaN and infinity treated as
  silence; no subnormal slow-down on digital silence (measured).
- Session: page load stops a test, settings changed while starting apply, stop race closed under
  one lock, live threshold preview while dragging (`preview_mic_threshold`).
- `num-complex` added to the notices; the guard test checks every added crate.
- Debug app run (temporary data folder, detection off, playback forced silent): 25 levels a second
  in the real page; stops on section change, reload, minimise and close to tray; inline error for
  a microphone that is not connected.


### Smaller clips, live video settings, microphone-test registration (2026-12-13)

Requested by the owner after the encode research
(`.superpowers/sdd/2026-12-12-overworld-clipper/encode-research.md`). See decisions, "Hardware
encoders target a quality, capped at the old bitrate" and "Clip length applies at once; a
video-setting change restarts the recording".

- **Quality-targeted H.264.** NVENC records with `-rc vbr -cq 32/28/23 -b:v 0` (Low / Medium /
  High) capped at the old bitrate (`-maxrate B -bufsize 2B`); AMF uses `-rc qvbr
  -qvbr_quality_level` at the same levels and cap (untested on hardware). QSV keeps constant
  bitrate (no capped quality mode is named by the bundled ffmpeg's help); the CPU encoder is
  unchanged. Settings call the preset "Picture quality"; stored values are unchanged.
- **Safety net.** The probe runs the real codec arguments and tries the quality mode, then
  constant bitrate, before the next encoder; the mode is cached with the encoder. While
  recording, an encoder that ends at once in its quality mode is switched to constant bitrate on
  the same encoder before any other fallback; once proven, for the rest of the app run.
- **Measured with the bundled ffmpeg and NVENC** (4 s of synthetic 1080p60 video through the
  real arguments, 1-s segments and the save join, every frame decoded): an easy scene 37 %
  smaller (6.28 MB vs 10.02 MB); full-screen noise, where both modes sit at the cap, 0.8 % larger
  (12.25 MB vs 12.15 MB; 0.7 % over 10 s). The cap holds the average to about constant bitrate's,
  not strictly below it.
- **Video settings apply at once.** Changing frame rate, maximum height or picture quality while
  a game is recorded restarts that recording with the new settings (one restart per save; none
  without a running recording, before setup or after shutdown); a save in progress finishes on
  the old footage. The app shows "Recording restarted with the new settings. The buffer starts
  again from now." (new event `recording-restarted`), and the Recording settings say so.
- **Microphone test:** it joins the mute board only after its devices have opened, so a hung
  device open no longer makes guarded captures wait 250 ms; decisions.md now says that up to
  about 25 ms of the test's sound can reach the System track if the test's thread stalls for
  more than 250 ms.

## 2026-12-14 — Clip editor backend (on `shell`)

See decisions, "Clip editor: backend". Commands `editor_open`, `editor_save_draft`,
`editor_discard_draft`, `editor_export`, `editor_cancel_export`, `editor_close` and the event
`editor-export-progress`, as the design's contract says.

- `src-tauri/src/editor/`: edit model and validation (shared vectors with the frontend), probe,
  preview media (FLAC + peaks per track, filmstrip sprite, cache per clip file), drafts, the
  export's filter graph, ffmpeg runner with progress and cancel, finishing into the library (new
  clip or replace via the Recycle Bin), and `Editor` (one export at a time).
- Helpers: `Library::add_clip_with_tags`, `Library::replace_clip_file`,
  `recorder::child::spawn_piped`, `Recorder::encoder_choice`; `edit` added to the recorder's
  temporary-file kinds.
- Deleting a clip removes its draft and preview media.
- Tests: unit tests for all pure parts; ignored integration tests with the bundled ffmpeg on
  synthetic clips (`cargo test --lib editor::export_tests editor::media_tests -- --ignored`).
- Developer helper: `set OVERWORLD_SAMPLE_CLIPS=<folder>` then
  `cargo test --lib make_sample_clips -- --ignored --nocapture` writes three sample clips (two
  1080p60 with 3 and 2 labelled tracks, one 720p30) laid out exactly as the recorder saves them.
- Measured: preview preparation 0.6 s (60 s clip) and 1.8 s (5 minutes); export of 1080p60 at
  6.7× real time with NVENC, 5.5× on the CPU.

### Clip editor backend: fix round 1 (review findings)

- Replace keeps the edit at every step (staged visible file and tagged clip before the original
  is recycled; `Library::take_over`); tests for each failure point including the final rename.
- Shared "unchanged" rule with an `unchanged` vector section; readable no-op refusal.
- Marked error messages (`[export-cancelled]`, `[export-busy]`, `[export-kept-as-new] [clip N]`,
  `[export-unchanged]`, `[export-in-progress]`), sent without the kind label.
- Drift tests over 100 segments (with and without audio): no drift.
- Smooth zoom (2× upscale before zoompan), CPU-aware stall watchdog, preview preparation at
  below-normal priority on 3 workers, changes to an exporting clip refused, finishing waits for a
  running move, drafts pruned after rescans and dropped when the edit was kept as a new clip,
  stale temps swept in older clips folders, thumbnail made outside the library guard.

## 2026-12-14 — Clip editor integration run (on `shell`)

Debug build with `OVERWORLD_DATA_DIR` set to a temporary folder, `OVERWORLD_NO_DETECTION=1`,
a temporary clips folder and synthetic sample clips (the developer helper now also writes a
5-minute clip with five tracks and a clip without audio), driven over WebView2's DevTools
protocol. Nothing was played aloud above a whisper (the page's audio went through a quiet
gain).

- **Checked:** opening from the player and the clip menu; every track heard through Web Audio
  (an analyser per track); filmstrip and waveforms against the video; preview speeds and A/V
  sync (1×: mean −2 ms, p95 23 ms; 0.25× −20 ms, 0.5× +16 ms, 2× ±23 ms, 4× ±30 ms of real
  time); zoom keyframes; frame stepping across cuts; the end; pausing when minimised;
  timeline editing with real pointer and key input (split, delete, trim with snapping and
  Escape, speeds, keyframes, undo/redo, Ctrl+wheel zoom at the pointer, scrolling, no page
  zoom, focus order); frame times on the 5-minute clip with five tracks (scrub, trim drag and
  zoom: p50 7.4–7.5 ms, p95 8.0 ms, none over 17 ms); exports as new and replacing (length
  within a frame, source resolution and frame rate, Mix plus the kept tracks with names,
  tags, game and date kept, the old file in the Recycle Bin, drafts removed); cancel halfway
  and at once; busy; unchanged; no audio; every track left out; drafts across Back, a restart
  and Discard; library, player and the hotkey field afterwards.
- **Fixed:** the filmstrip's black last picture (backend); the export dialog under StrictMode;
  a cancel pressed right after Export; focusing the playhead's grip when scrolled away; arrow
  keys between segments; the invisible toast after Back or an export; the duplicate Discard;
  double-click on the Zoom lane with a real pointer; stale thumbnails after a replace.
- **Owner rows** E1–E6 and H1 in `docs/manual-checklist.md`.

## 2026-12-14 — Clip editor: final review fixes (on `shell`)

- **Media URLs (I-1):** one helper versions the thumbnail, the Player's video, the card's hover
  preview and the Editor's video with `?v=<size>-<length>`; a remix records the new file size.
- **Cancel by ticket (M-1, M-2):** `editor_export(..., ticket)` / `editor_cancel_export(ticket)`;
  a cancel before the start, during the render or just before finishing stops that export, a
  stale cancel never touches a later one; the dialog sends one cancel, with no timer, and says
  until when Cancel works. Ignored ffmpeg tests drive the editor's export for each case.
- **Watchdog (M-3–M-5):** the input is opened 3 s before the first cut (new ignored test: a late
  first cut between key frames, frame-exact with audio in sync); per-job limits: no output for
  max(10 min, 4 s per source second decoded ahead), CPU floor 100 ms per 5 s, runaway cap at
  expected × 1.5 + 10 s.
- **Folder move (M-6):** `[export-folder-moving]` with its own dialog title.
- **Screen readers (M-7):** polite live regions inside the Player and the editor's dialogs (and
  the Library's); the toast is announced through the innermost.
- **M-9:** no mtime on `Clip`; noted. Owner row E7 added; README notes drives without a Recycle Bin.
- The app was not launched in this round (the owner may be playing); everything was checked by
  unit tests and the bundled ffmpeg on synthetic clips.

## 2026-12-14 — Updates and release 1.0.0 (on `shell`)

- **Update button** at the bottom of the sidebar (`src/components/UpdateButton.tsx`, view model
  `src/lib/updateView.ts`): idle, checking, up to date, available (accent, dot, pulse that stops
  under reduced motion and in a hidden window), downloading (ring and bar), waiting, installing,
  error. The panel shows version, date, size and the notes (safe Markdown subset,
  `src/lib/markdown.tsx`, no raw HTML).
- **Rust** (`src-tauri/src/updater/`): `machine.rs` (states, semver compare), `flow.rs` (check,
  download, gate, install over a `Port` trait, tested with a scripted fake), `schedule.rs`
  (20–30 s after start, every 6 h ± 30 min, on show when overdue; fake-clock tests),
  `whats_new.rs` (record in `whats-new.json`, written atomically; shown once per version; fetched
  from the releases API up to 3 launches when not stored). Automatic checks only discover.
- **Gate:** recording, saving, exporting, moving the clips folder; the update waits and polls
  every 3 s. Before the installer runs the microphone and engine are shut down.
- **What an update downloads:** the whole signed NSIS installer (6,985,278 bytes for 1.0.0;
  50,982,705 before FFmpeg left the installer),
  verified with minisign against the public key, run with `/P /UPDATE /R` (passive, per-user, no
  admin, data kept, relaunch). No delta.
- **Release 1.0.0:** version bumped, endpoint set, `CHANGELOG.md`, `docs/releases/v1.0.0.md`,
  `scripts/make-release.ps1`, workflow manual-only, MIT licence. The signed installer was built
  and collected in `release/v1.0.0/` (git-ignored); the ignored test
  `release_files_verify_with_our_public_key` passed on it. Nothing was installed, published or
  pushed.
- **Local e2e** (debug build, `OVERWORLD_UPDATE_*` debug switches, a 127.0.0.1 server serving
  the real installer): automatic check found 1.0.0, panel and notes, download progress, signature
  verified, dry run stopped before the install; tampered file refused; up-to-date and failed
  checks; What's new once; About's What's new fetched from the local API. Requests carried only
  `accept`, `user-agent` and `host`. Screenshots in the SDD folder `update-shots/`.
- Fixed during the run: the What's new dialog grew past the window on a tall notes text; it now
  scrolls the notes and keeps "Got it" visible.

## 2026-12-14 — FFmpeg downloaded on first start; update review fixes; 1.0.0 rebuilt (on `shell`)

- **FFmpeg is no longer shipped** (`src-tauri/src/ffmpeg/`, `src/lib/ffmpeg.ts`,
  `src/components/Ffmpeg.tsx`). Setup step 1 downloads it from its publisher (FFmpeg-Builds):
  the pinned asset `autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1.zip`
  (178,485,182 bytes, zip SHA-256 `b6542fbb…72536`, `bin/ffmpeg.exe` SHA-256
  `4924d3c5…8f6722`). Fallback only on 404/410: the publisher's `latest` n9.1 LGPL asset,
  checked against its `checksums.sha256`, shown as an untested build. Only GitHub hosts, a
  generic user agent, resume with `Range`, a 45 s stall limit, cancel, a zip-path check, then a
  capability check (encoders, decoders, muxers, demuxers, filters) before the file is used.
  The user may pick their own `ffmpeg.exe` instead (Settings > Recording).
- **Without FFmpeg** games are detected but nothing records; a banner, "Thumbnail needs FFmpeg"
  and "Editing needs FFmpeg" show; when it arrives, thumbnails and durations are backfilled and
  the editor opens by itself. An existing install without FFmpeg is offered the download once.
- **About** lists the FFmpeg version, source, location and the LGPL statement (the fields
  `ffmpegVersion`, `ffmpegLicense` and `ffmpegSourceUrl` were removed).
- **E2E** (debug build, temp data root): two real downloads from GitHub (about 24 s each, cancel
  works); a local server drove the fallback, a wrong hash, a hostile zip, a stall with resumed
  Retry, and cancel; the own-file path accepted the real exe and refused a non-FFmpeg exe.
- **Update review fixes:** What's new ignores backdrop presses; failed automatic checks retry
  after 2, 5, 15, 60 min then 6 h; a late check keeps a downloaded update; the install is
  claimed atomically; the gate also waits for a mix change or a library rescan; "Later" while
  waiting really puts the install off; the panel focuses "Later"; notes link https only and are
  bounded; clearer install-failure and unreadable-manifest messages; a press during an automatic
  check shows checking; no What's new on a fresh install; `whats-new.json` written under its
  lock and flushed; `make-release.ps1` verifies the signature and fails otherwise.
- **1.0.0 rebuilt and collected** (superseded by the final rebuild below): installer 7,011,298 bytes
  (SHA-256 `a951eb2c55bdaeb3f254c4675d3c7e217d73c197d953c7d79897d69cc8c7bc4f`), `.sig`
  `324bfe9e4cc6b8b844d99d812e779b1c49539f8dfca667bc76165701f60964cf`, `latest.json`
  `fa88022ac182ed7182d2abf518dbf469d86fa1c51032e8f13ca576ddb587e718` (that one changes with each
  run: it carries the date). Unpacked: no `ffmpeg.exe`. The signature verified with the public
  key. Nothing was installed, published or pushed.

## 2026-12-14 — Final review fixes; 1.0.0 rebuilt (on `shell`)

- **Switching FFmpeg while the app runs** now chooses the encoders again with the new FFmpeg:
  the recorder refuses to start until that is done ("checking the encoders of the new
  FFmpeg"), then sessions, saves, exports and the quality re-probe use the new FFmpeg and its
  encoder; the old fallbacks are forgotten; a game running meanwhile is recorded. No working
  encoder: recording stays off with a message saying so.
- **Own FFmpeg path:** empty or relative values are dropped on load, ignored at start-up,
  refused when picked; the capability check never runs a non-absolute path.
- **make-release.ps1:** the signature step passes only when exactly
  `release_files_verify_with_our_public_key` ran and passed. The script's tests use a stand-in
  cargo (`-CargoExe`): the earlier refusal test had passed on a nested-build link error. The
  first real run found that a `-Cargo` parameter collided with the script's `$cargo` variable
  (PowerShell names ignore case); renamed, and the run failed closed.
- **Docs:** checklist A4 (no What's new on a fresh install), About/README privacy (the FFmpeg
  download also starts in setup and in the one-time dialog), README uninstaller checkbox,
  decisions (switch behaviour, deferred 1.0.1 items). `.gitattributes` removed.
- **1.0.0 rebuilt** per the checklist: installer 6,985,278 bytes, SHA-256
  `2c50c5f88893ca038eebf5c935455a8b0be923c565f6ac2890cb10f5deff2cb6`; `.sig` 440 bytes,
  `3a08a0f8c227e6fc909ce3adf1640b7c154a72ef1795586d6a8be7738aa90295`; `latest.json` 5,860
  bytes, `851dc450a970e896237295b597f062052fbd0b5f981ebac45efcefd19c360e3e`. Unpacked: no
  `ffmpeg.exe`. Signature verified. Nothing installed, published or pushed.

## 2026-12-14 — Mouse-button save hotkey; release 1.0.1 built (on `shell`)

- **Owner report:** thumb buttons were not detected as the save hotkey. The field only listened
  to keys and the hotkey was only registered with `RegisterHotKey`, which has no mouse buttons.
- **Now:** `Mouse4`, `Mouse5`, `MouseMiddle`, alone or with modifiers. Watched by a `WH_MOUSE_LL`
  hook on its own thread in Overworld's process (`src-tauri/src/mouse_hotkey.rs`), installed only
  while needed, renewed every 15 s, removed on exit and before an update install; the callback
  only decides and posts, and always passes the event on. One path from "hotkey fired" for both
  mechanisms (`hotkey::fired`). Switching key↔mouse starts the new mechanism before stopping the
  old; suspend/resume and the epoch protection cover the hook. A refused hook keeps the setting
  and is reported (`hotkey_status`, Settings alert, notification at start-up/setup).
- **Field:** records thumb/middle buttons with modifiers, refuses left/right with a hint, friendly
  labels and announcements, vendor-software note while recording; thumb buttons never navigate
  the webview anywhere in the window.
- **Tests:** `cargo test --lib` 813 passed (86 ignored); `npm test` 745 passed (1 skipped);
  `npx tsc --noEmit` and `cargo clippy --all-targets` clean. The ignored
  `real_hook_reports_one_synthetic_thumb_button_press` was run once with no game running: the
  real hook reported exactly one synthetic Mouse4 press (sent into the test's own topmost window
  under the pointer) and its thread ended cleanly.
- **Not run:** the debug-app end-to-end (the installed `overworld.exe` was running the whole
  time, so no debug instance was launched and nothing was stopped). Real games, elevated games,
  vendor mouse software: for the owner (manual checklist H2-H5).
- **1.0.1 built** per the checklist (no dependency changes; the notices file only got the new
  lock hashes): installer 7,028,725 bytes, SHA-256
  `817d2ae82c03686c5e7208d48de001502f94167df51b8db9db8d6ff9a9c659e8`; `.sig` 440 bytes,
  `9f5df7fb217f5cda7e40fa601c1bad50243cfe0b20e1121680a6483243711f97`; `latest.json` 2,280
  bytes, `245b51f8f357600f3afd5890c9afec70129b14fd89fe0e9747a66f4786baead7`. "Signature
  verified." Nothing installed, published, tagged or pushed.

## 2026-12-14 — Review fixes: mouse hotkey through Raw Input; 1.0.1 rebuilt (on `shell`)

- **I1:** the low-level mouse hook is gone. Mouse hotkeys are watched through Raw Input: a
  message-only window on its own thread, registered for the mouse with `RIDEV_INPUTSINK` only
  (no `RIDEV_NOLEGACY`), reading `usButtonFlags`; not in the input path, so no program's mouse
  input waits for Overworld. tao's earlier mouse registration is restored on stop; a 10 s check
  re-registers if the class was taken over. Stopping is bounded (private message, 2 s wait);
  nothing logs on the message path.
- **I2:** the hotkey's modifiers must be held, more may be (Shift to sprint no longer blocks
  `Mouse4`). **M2:** a missed release is forgotten after 1 s. **M3:** a mouse button that cannot
  be watched is refused (`hotkeyUnavailable`) and the previous hotkey stays (start-up and setup
  keep it with a status message). **M6-M9:** recorded anywhere in the window while recording,
  case-insensitive labels, no "invalid input:" prefix, help note linked, preview version.
- **Docs:** decisions (why Raw Input; what Microsoft's documentation says and does not say),
  README, release notes and CHANGELOG reworded as intended behaviour, checklist H2/H5 no
  longer claim runs that did not happen.
- **Tests:** `cargo test --lib` 815 passed (86 ignored); `npm test` 749 passed (1 skipped);
  `npx tsc --noEmit` and `cargo clippy --all-targets` clean. The ignored
  `real_watcher_reports_one_synthetic_thumb_button_press` was run once with no game running:
  one `SendInput` XBUTTON1 press, received through raw input while another process was in
  front, reported exactly once; registration flags exactly `RIDEV_INPUTSINK`; gone after stop.
- **Not run:** the debug-app end-to-end (the installed `overworld.exe` was running throughout;
  nothing launched or stopped).
- **1.0.1 rebuilt** per the checklist (supersedes the build above): installer 7,020,746 bytes,
  SHA-256 `5ed0eaaa6dd85aaf359ccc91e6727b2579fb4ca98113b22ef7cb587bfd7a747e`; `.sig` 440 bytes,
  `877a74ab1569eab74c6209e847069f83af89be5ca5652a83fbbf0bf925a7d58f`; `latest.json` 2,444 bytes,
  `ad9628aa2656021e1d880f921432722626440f5360168ab7ad70c7767aecd603` (it carries the date).
  "Signature verified." Nothing installed, published, tagged or pushed.
