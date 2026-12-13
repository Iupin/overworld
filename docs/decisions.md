# Overworld: decision log

This file records the decisions behind Overworld and the reasons for them. It is written for
maintainers and contributors who were not present when the decisions were made.

Each entry gives the decision, why it was made, and what it costs or what should be revisited.
Where a decision rests on a measurement, the number and its source are given. Most measurements
come from `docs/research/2026-12-ffmpeg-capture.md` (called "the ffmpeg research" below). They
were taken on an NVIDIA RTX 3080 system on Windows 11.

Work began on 2026-12-12. The design is in `docs/superpowers/specs/2026-12-12-overworld-clipper-design.md`
and the task plan in `docs/superpowers/plans/2026-12-12-overworld-clipper.md`. Where this file and
those documents disagree, see "Points settled after review of the sources" at the end.

Some decisions below describe code that is not written yet (mainly the recorder supervisor and
the app shell). Those entries say so. For what is built and what is not, see `docs/work-log.md`.

---

## Recording and ffmpeg

### ffmpeg is the recording engine, bundled as a sidecar

**Decision.** Overworld records with ffmpeg. It ships its own `ffmpeg.exe` as a Tauri sidecar
binary and only ever runs that copy, never one found on PATH.

**Why.** One code path covers NVIDIA, AMD and Intel; the vendor difference is one encoder name and
its options. The vendor-specific code is ffmpeg's, which is widely used. That gives the most
confidence in AMD support without AMD hardware to test on. Two alternatives were rejected:
Windows Media Foundation directly (fewer quality controls, and the rolling buffer and file writing
would have to be hand-built), and the NVIDIA and AMD SDKs directly (two engines, one untestable
here). Running only our own copy means behaviour does not depend on whatever ffmpeg the user has.

**Cost.** The installer grows. The pinned `ffmpeg.exe` is 138,398,208 bytes. ffmpeg runs as
separate processes that the app must supervise.

### The pinned ffmpeg build is an LGPL build from BtbN/FFmpeg-Builds

**Decision.** The bundled binary is BtbN/FFmpeg-Builds `n9.1-7-gb19b76de55-20261130`,
win64-lgpl-9.1 (LGPL v3). `scripts/fetch-ffmpeg.ps1` downloads it, checks the SHA-256 of both the
zip and the extracted `ffmpeg.exe`, and installs it as
`src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe` (git-ignored). The URL, version and both
hashes live in that script. The matching FFmpeg source is commit
`b19b76de5528db185d0887a931957afbb16d3194`.

**Why.** The app is for public release, so an LGPL build is preferred if it has everything needed.
This one has `h264_nvenc`, `h264_amf`, `h264_qsv`, `gfxcapture`, `ddagrab`, `aac`, the segment
muxer, the concat protocol and every filter the recorder uses (ffmpeg research 9.2). So no GPL
build is needed. The month-end build was chosen because BtbN deletes daily builds after about two
weeks but keeps month-end builds (ffmpeg research 9.1). Every key command was re-run with this
build and behaved the same as the system build used for the experiments (ffmpeg research 9.3).

**Cost / revisit.** The archive is hosted by a third party; it should be mirrored somewhere the
project controls before release. The fetch script installs only `ffmpeg.exe`; the build's
`LICENSE.txt` still has to be shipped with the installer and shown on the About screen (planned for
the bundling task). Updating ffmpeg means changing the URL and both hashes in the script and
re-running the checks in ffmpeg research 9.3.

### Encoder is chosen by a working probe: NVIDIA, then AMD, then Intel, then CPU

**Decision.** At startup the app runs a short test encode with each candidate in a fixed order:
`h264_nvenc`, `h264_amf`, `h264_qsv`, then the CPU encoder. It uses the first that exits with
code 0. The probe encodes 30 frames of a black 1280x720 test pattern to a null output, with a 10 s
timeout. The result is cached, keyed by the graphics drivers present (one `vendor:device=version`
entry per hardware adapter). It is probed again when that key changes. If nothing works, nothing
is cached, so the next start probes again.

**Why.** Choosing by what works, rather than by the card's name, copes with machines that have
several GPUs, old drivers, or a card whose encoder is disabled. On the development machine the
probe took 412 ms for NVENC; AMF and QSV failed in 75 ms and 194 ms (no such hardware)
(ffmpeg research 2). Caching avoids up to four probes on every start.

**Cost / revisit.** The probe uses a CPU-side test pattern. It proves the encoder exists, not that
the full window-capture chain works with it; for AMF and QSV that chain is unverified. In the worst
case probing blocks for about 40 s (four timeouts), so it must run off the UI thread. The probe's
error output is not yet logged, which will make AMD or Intel field reports harder to diagnose. The
cache key does not include the app or ffmpeg version, so an update that ships a new ffmpeg does not
re-probe; this should be added before auto-update ships.

### The CPU encoder is Windows' `h264_mf` in software mode

**Decision.** The CPU fallback is `h264_mf -hw_encoding 0` (the Windows Media Foundation H.264
encoder, forced to software). `libopenh264` is not used, even though the build contains it. If
`h264_mf` is missing (for example Windows "N" editions without the Media Feature Pack) and no GPU
encoder works, the app reports that no encoder is available.

**Why.** The design originally named `libx264`, but `libx264` is GPL and absent from the LGPL
build. `h264_mf` ran in real time at 1280x720 and played in Edge (ffmpeg research 2). The bundled
`libopenh264` is compiled from source, so Cisco's free H.264 patent licence, which covers only
Cisco's own binaries, does not apply to it. Leaving it out keeps that legal question out of the
code.

**Cost.** `h264_mf` produces Constrained Baseline H.264, which is less efficient than High
profile. CPU encoding at 1440p and above was not measured and is expected to be heavy. The
bundled binary still contains `libopenh264` and an AAC encoder whether or not they are used; see
"Known limitations".

### A recording is two ffmpeg processes sharing one epoch

**Decision.** Each recording session runs one ffmpeg process for video and one for audio. Both
stamp frames with wall-clock time (`-use_wallclock_as_timestamps 1`) shifted by the same epoch
`E` (`-itsoffset -<E>`, then `-copyts`). `E` is a whole Unix second chosen once per session and
shared by every process and restart in that session. ffmpeg is stopped by writing `q` to its
stdin.

**Why.** With audio and video in one process, a video source that stops delivering frames (a
minimised window) makes ffmpeg stop reading the audio pipe. The pipe writer blocked: 9.66 s written
in 17.42 s, and the audio came out broken. Two outputs in one process failed the same way (10.42 s
in 17.98 s). With two processes the writer never blocked (18.52 s in 18.51 s) and audio stayed
continuous through an 8 s minimise (ffmpeg research 4.2). The shared epoch puts segments from both
processes, and from restarts, on one timeline. Measured audio-minus-video offset was typically
+30 to +50 ms, within normal lip-sync tolerance (ffmpeg research 4.4).

**Rules that follow (to be implemented in the recorder supervisor, not built yet).** Only the
video process is restarted for a window size change, a change of target window, a foreground
pause in monitor mode, or a video crash. It keeps `E` and continues segment numbering. The audio
process is never restarted because of video. If the audio process exits, or the audio slot layout
changes, both processes stop, the buffer is cleared, and a new epoch starts. This is because an
MP4 audio track cannot hold a gap: when audio was restarted in a test, audio after the restart
came out about 3.3 s early (ffmpeg research 6.4).

**Cost.** More process management in the supervisor. Audio lands about 40 ms late; a fixed
compensation was not tested. MPEG-TS timestamps wrap after about 26.5 hours, so a session must pick
a new epoch before about 24 hours; this was not tested.

### 1-second MPEG-TS segments, joined with the concat protocol

**Decision.** Both processes write 1-second MPEG-TS segments (`v_%06d.ts`, `a_%06d.ts`) and a live
CSV segment list (`video.csv`, `audio.csv`) into a buffer folder. Video has one keyframe at the
start of each segment. A save joins the chosen segments with the concat **protocol**
(`-i "concat:a.ts|b.ts|..."`), not the concat demuxer, with the buffer folder as the working
directory and bare file names. Video and source audio tracks are stream-copied.

**Why.** 1-second segments with one keyframe each let a save cut on any second and wait at most
about a second for the current segment to close. The CSV list updates once per second while
recording (ffmpeg research 5). The concat demuxer offset each file by its own duration (audio
start to video end, about 1.035 s), so the timeline stretched by about 35 ms per segment: 600
frames over 10.35 s. The concat protocol gave exactly 60 fps and 10.000 s (ffmpeg research 6.1).
Bare names keep long clips under the Windows 32,767-character command-line limit. A join across a
video restart with a resolution change played in Edge with 0 dropped frames, so no re-encode is
needed for that case (ffmpeg research 6.3).

**Cost.** The concat protocol logs a harmless "Packet corrupt" message at each file boundary (976 of
976 packets were kept). Mixed-resolution joins were checked only in Chromium/Edge, not in other
players. 300-segment clips were not tested.

### Segment list start repair: end minus 1 s, clamped

**Decision.** When parsing a segment list, a line whose start is `0` and is not after the
previous line's end minus 2 s (or is the first line in the file) is treated as the first segment
of a new ffmpeg run. Its start is set to `end - 1.0`, but never earlier than the previous line's
end (or 0). The planned supervisor work adds a second clamp so the repaired start is never later
than the segment's own end (for a clock that steps back).

**Why.** ffmpeg always writes the first entry of each run with start `0.000000`, whatever the real
timestamp (ffmpeg research 5). Segments are 1 s long, so `end - 1` is the best estimate. The clamp
stops a repaired segment from overlapping the one before it.

**Cost.** The repaired start is an estimate. The research suggested using the previous line's end
instead; the end-minus-1 rule was chosen and implemented.

### Monitor capture records at native size; window capture is capped at 1440p

**Decision.** In window mode the capture is scaled on the GPU by `gfxcapture` itself when the
window is taller than the height cap (default 1440). In monitor mode (`ddagrab`) the monitor's
native size is recorded with no cap.

**Why.** No GPU scaler works for `ddagrab` output in this build (`scale_d3d11` fails). Scaling on
the CPU at 3440x1440 ran at 0.94x, which is not real time (ffmpeg research 3).

**Cost.** Monitor capture on a 4K screen records at 4K. The bitrate formula scales with pixels,
which gives about 80 Mbit/s at 4K Medium; the supervisor task is to clamp bitrate at 60,000 kbps.

### Recorded format: SDR, H.264, 60 fps, about 20 Mbit/s at 1080p60

**Decision.** Defaults are H.264, 60 fps, height cap 1440, Medium bitrate (12,000 / 20,000 /
35,000 kbps for Low / Medium / High at 1920x1080 and 60 fps, scaled linearly by pixel count and by
0.6 at 30 fps), 30-second clips. Capture is 8-bit; HDR games are recorded as standard dynamic
range.

**Why.** These are the design's defaults. On HDR: no cheap GPU tone-mapping path exists in this
build on this machine. OpenCL and Vulkan cannot be derived from D3D11 here, and the CPU tone-mappers
are too slow at 1440p60 (ffmpeg research 7).

**Cost.** What an HDR game looks like in an 8-bit capture is untested.

---

## Audio

### Each audio source is its own track; the clip carries a rebuildable mix

**Decision.** A saved clip contains the video, then audio track 0, the mix (the default track),
then one track per source in slot order (Game, Microphone, then each allowed application). New
clips mix every source. In the library the user can tick which sources are in the mix; that
rebuilds only the mix track. Video and source tracks are copied unchanged, so the choice can always
be changed back.

**Why.** The owner asked for separate tracks with a selectable mix. Browsers and most players play
only the first enabled audio track, so the mix must be track 0. Re-mixing a 10 s clip took
113–147 ms, and video and source tracks came out bit-identical (ffmpeg research 6.5).

**Cost.** Files are larger than with a single track. Re-mixing rewrites the file (to a temporary
name, then replaced), so the player must release the file first.

### Track titles are stored in `handler_name`

**Decision.** Each audio track's title is written to the MP4 `handler_name` field. Titles are read
back by parsing the stderr of `ffmpeg -i <clip>`, so no separate probe tool is needed.

**Why.** Chromium uses `handler_name` as the audio track label (Edge showed `Mix, Game, Microphone,
Discord`), and Unicode works. The `title` tag caused a parse warning in ffmpeg and was dropped by a
later stream copy (ffmpeg research 6.6).

**Cost.** Parsing ffmpeg's human-readable output depends on its format, which could change between
ffmpeg versions.

### The mix uses `amix normalize=0` followed by a limiter

**Decision.** Two or more sources are mixed with
`amix=normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1`. One source uses `anull`;
an empty selection gives silence the length of the clip.

**Why.** `normalize=0` keeps each source at its recorded level instead of dividing by the number of
inputs. But summing loud sources clips: two 0.8-amplitude tones peaked at +3.35 dBFS, and three at
+6.89 dBFS. With the limiter the peak was −0.24 dBFS. `latency=1` stops the limiter delaying audio
by about 5 ms (ffmpeg research 6.2).

**Cost.** Very loud mixes are compressed by the limiter.

### Fixed audio slots on one named pipe, with silence filling

**Decision.** The Rust side captures every source itself and sends them all to the audio ffmpeg
process through one named pipe. Each source has a fixed slot: slot 0 is the game, then the
microphone if one is selected, then each allowed application in settings order (at most 6 apps,
so at most 8 slots). The pipe carries one 48,000 Hz f32 stream with 2 channels per slot. ffmpeg
splits it into one stereo AAC track per slot. A writer thread wakes about every 10 ms and writes
exactly the number of frames due by a monotonic clock. Where a source has nothing (silent, not
running, failed), its slot gets zeros.

**Why.** Sending all slots in one stream keeps them sample-aligned; the split was verified for 1,
3 and 8 slots, each slot landing on the right track (ffmpeg research 4.1). ffmpeg blocks at start
until the first bytes arrive, and exits at once if the pipe does not exist (ffmpeg research 4.3).
So the pipe is created before ffmpeg starts, and the writer starts writing as soon as ffmpeg
connects and never stops. Writing silence where a source is quiet is what keeps audio and video in
sync through silence. Measured with the bundled ffmpeg, 3 s of wall-clock capture gave 2.987 to
3.009 s of audio across runs.

**Cost.** The slot layout is fixed for the life of a capture. Adding or removing a source type
(choosing a microphone where there was none, or changing the allowed apps) restarts the recording
and clears the buffer.

### Drift trim on each source's buffer

**Decision.** Each source writes into its own small buffer. A buffer gives nothing until it holds
30 ms, then keeps about 30 ms of latency. Once per writer wake, before taking frames, the buffer is
trimmed back if it holds more than 30 ms plus a 30 ms margin plus what the writer owes for this
wake.

**Why.** Without a trim, a source whose clock runs slightly fast drifted up to the 200 ms cap and
never recovered. The first trim fired on audio the writer owed after waking late, which dropped
samples. Counting owed audio fixed that. The writer actually wakes about every 15.6 ms (measured:
mean 15.60 ms, p99 16.24 ms), the default Windows timer, so it writes one or two 10 ms ticks per
wake. The 30 ms margin covers the part-tick not yet due and a packet arriving early, with 20 ms to
spare.

**Cost.** One slot can lead the others by at most about 60 ms. The margin has not yet been checked
against real process-loopback packet sizes with a real game, voice-chat app and Bluetooth
microphone.

### Allowed apps are captured per process, without their child processes

**Decision.** The game is captured with Windows process loopback including its whole process
tree. Each running process of an allowed app is captured on its own, without its children.
Processes inside the game's tree are not captured again as allowed apps. Allowed apps are matched
by exe file name, ignoring case; duplicate spellings share one slot. The app list is rescanned
every 2 s, so an allowed app that starts or quits mid-game is attached or detached.

**Why.** Capturing an allowed app with its tree captured multi-process apps twice. Worse, an
allowed launcher that is the game's parent would have pulled the game's audio into the launcher's
slot.

**Cost.** An allowed app whose sound comes from a child process with a different exe name is not
captured. See "Known limitations".

### The audio pipe is restricted to the current user

**Decision.** The named pipe is created with a protected access list that grants access only to
SYSTEM and the current user, and it rejects remote clients.

**Why.** The default access list allowed Everyone and Anonymous to read the pipe. That stream
contains the microphone.

**Cost.** None found.

### One source failing does not stop the others

**Decision.** If a source fails to start or dies (microphone unplugged, capture refused), it is
dropped and named in a "missing" list, and retried on the next 2 s scan. The others continue. An
allowed app that is simply not running counts as absent, not missing. Stopping a capture waits at
most a shared 500 ms budget for source threads; a thread stuck in Windows audio activation is
left to finish on its own.

**Why.** A clip should still save when one source goes away. The stop budget exists because the
audio library's activation call has no timeout.

**Cost.** A stuck activation leaves a thread running briefly after stop (it does not stream).

---

## Platform: Windows 11 and Windows 10

### Windows 11 gets the full experience; Windows 10 gets monitor capture and whole-system audio

**Decision.** The app reads the Windows build number at startup. Build 22000 or later gets window
capture (`gfxcapture`) and per-process audio. Earlier builds (Windows 10, version 2004 or later)
get monitor capture (`ddagrab`) and whole-system loopback audio plus the microphone. On those
machines the allowed-apps setting is disabled and Settings says clips include all system sound. A
debug setting forces the Windows 10 path. If the build cannot be read, the Windows 10 path is used.

**Why.** Hiding the yellow capture border and per-process audio loopback both need build 20348
(Microsoft documentation, ffmpeg research 8). Build 20348 is Windows Server 2022; the first
consumer release at or above it is Windows 11 (build 22000). In monitor mode, recording pauses
while the game is not the foreground window, so other windows on that monitor are never recorded
(supervisor work, not built yet).

**Cost.** Windows 10 behaviour is untested. Windows Server 2022 (build 20348) gets the Windows 10
path even though it supports the features. Whether the yellow border actually disappears for an
unpackaged app like this one is unverified; Microsoft documents a consent step that needs a
packaged-app capability.

---

## Game detection

### Installed games come from Steam, Epic and manual entries

**Decision.** The catalogue is built from Steam (`libraryfolders.vdf` and `appmanifest_*.acf`),
Epic launcher manifests (`.item` files), and executables the user adds by hand. It is rebuilt at
start, every 10 minutes, and whenever the manual list changes. Other launchers are covered by
manual add in the first version. Steam redistributables, Proton and Steam Linux Runtime are
skipped. A malformed or half-written file is skipped; valid entries still load. Steam's own folder
is always scanned as a library, even if `libraryfolders.vdf` is missing or corrupt.

**Why.** Every installed game is known by its install folder, so detection needs no action from
the user. Skipping bad files rather than failing keeps one broken manifest from hiding every game.

**Cost.** GOG, Xbox app and other launchers need manual add.

### Epic manifest filtering and path normalisation

**Decision.** An Epic manifest is skipped when `MainGameAppName` is set and differs from `AppName`
(a DLC or add-on), or when `AppCategories` is present and does not contain `games` (for example the
Unreal Engine). A leading UTF-8 byte-order mark is stripped. Install paths from Steam and Epic are
normalised: `/` becomes `\`, repeated separators collapse (keeping a leading `\\` network prefix),
and the trailing separator is removed, except that a drive root stays `X:\`.

**Why.** Without filtering, DLC and engine installs were catalogued as games. Launcher files use
forward slashes and trailing slashes in practice, and the matcher depends on clean install paths.

**Cost.** A manifest with `AppCategories` present but not a list is skipped; real manifests always
use a list.

### A process is a game when its exe is inside a catalogued install folder

**Decision.** Every 2 seconds the watcher lists processes. A process can start a game when its exe
is inside a catalogued install folder (or equals a manual exe), it is not on the built-in or the
user's ignore list, and it owns a visible, uncloaked top-level window. Paths compare ignoring case.
Within a game, the process owning the foreground window is the target, else the one with the
largest window. Only one game is recorded at a time; if a second game starts, recording stays with
the first. Exe paths are read with query-only access (`PROCESS_QUERY_LIMITED_INFORMATION`); nothing
is injected and no process is opened with write or read-memory access.

**Why.** A game is an install folder, not one process, which handles launchers that start the real
exe from the same folder. Query-only access gives anti-cheat systems nothing to object to. A real
start event was seen for a game that was already running on the development machine.

**Cost.** A protected process whose exe path cannot be read is invisible to detection. Multi-monitor
and DPI scaling are untested.

### A game exits only when none of its processes is alive

**Decision.** Once a game is current, it stays current while any non-ignored process of it is
alive, with or without a window. If none of its processes has a window, the previous target is kept
and no event is sent. A cloaked window (hidden by the desktop window manager) may keep a game
going but cannot start one. Ignored helper processes, such as crash handlers, do not keep a game
alive.

**Why.** The design says recording stays with a game until it exits. Earlier code ended the game
on any poll where its window was missing, which would end recording during loading screens or
window re-creation. Windows reports some invisible system windows as visible but cloaked; without
the cloak check they were listed as candidate windows.

**Cost.** The recorder must cope with a target whose window is temporarily gone. Consumers of
detection events must also tolerate a stop or target change without a prior start, because a
callback that panics is caught and the watcher carries on.

### Detection events and monitor index

**Decision.** The watcher emits `GameStarted`, `TargetChanged` and `GameStopped`. A change of
process, window, window size or monitor index within the same game is a `TargetChanged`. A switch
to a different game is `GameStopped` then `GameStarted` in the same poll. The monitor index is the
DXGI output index on the window's adapter, which is what `ddagrab` expects. It is cached, and
rebuilt when a monitor handle with no index appears or after 30 seconds.

**Why.** The recorder needs to know when to restart video. Enumerating DXGI outputs on every poll
was avoided; the 30-second refresh covers displays being re-ordered.

**Cost.** On hybrid-GPU laptops the per-adapter index may not match the recorder's device. A
display that DXGI never lists causes an enumeration on every poll.

---

## Theming

### Theme from game artwork with a contrast-safe palette

**Decision.** For a Steam game, the hero banner, cover and logo are fetched from Steam's public
image servers by app id. For other games the name is looked up in Steam's public store search.
From the hero (or the cover) a dominant colour and an accent are extracted. The surface colour is
the dominant colour darkened to HSL lightness 0.12 or less; text is `#f2f2f2`; the accent is
lightened until its contrast with the surface is at least 4.5:1 (WCAG AA). If there is no artwork,
the colours come from the executable's icon; failing that, a neutral dark default theme is used.
The UI uses only four CSS variables (`--ow-dominant`, `--ow-accent`, `--ow-surface`, `--ow-text`)
for colour.

**Why.** The owner wanted the app to restyle itself around the running game. Enforcing contrast in
code means unreadable text cannot come from any artwork. Only the game's name or store id is sent;
no account or key is needed.

**Cost.** The exe file name of a manually added game is sent to Steam's store search; the privacy
note must say so. Steam's older image paths may return 404 for newer games that use hashed asset
paths; this needs checking on a few recent games.

### Store search accepts only an exact name match

**Decision.** A store search result is used only when its name equals the game's name after
normalisation: lower case, punctuation and trademark symbols treated as spaces, whitespace
collapsed. A second pass also compares with punctuation removed entirely, so names such as
"Assassin's" and "Assassins" match. There is no "first result" fallback.

**Why.** A search for one game often returns a sequel or another title first. Showing the wrong
game's artwork in a public app is worse than falling back to the icon or the default theme.

**Cost.** A few games whose store name differs from their install name get the icon theme.

### Themes are cached only on definitive answers

**Decision.** A theme is written to the cache only if no request failed for a transient reason.
HTTP 404 or 410, and a well-formed search reply with no match, are definitive. Network errors,
timeouts, other HTTP errors, a downloaded file that is not a valid image, and a search reply that
does not parse (such as a captive-portal page) are transient. On a transient failure the theme is
still shown with whatever downloaded, but it is not cached, so the next sighting of the game tries
again.

**Why.** Caching a degraded theme after a brief network problem would make it permanent. Files are
checked by content, not extension, because a captive portal can return HTML with a `.jpg` name.

**Cost.** A game whose artwork server is persistently failing is retried every time it is seen.

---

## Library and settings

### Settings survive damage and upgrades

**Decision.** Settings are stored as JSON and written to a temporary file then renamed into place.
On load, a missing file gives defaults silently. Any other read error, and any file that does not
parse (including invalid UTF-8), is moved to `settings.json.bad` (or copied there if it cannot be
moved) before defaults are used. Every settings structure has a container-level serde default, so
a file missing fields (for example one written by an older version) loads with those fields at
their defaults.

**Why.** An auto-updating public app must not reset users' settings when a field is added. Keeping
the bad file means a later save cannot destroy the user's only copy.

**Cost.** A file that is briefly locked by another program at startup is treated as unreadable,
moved to `.bad`, and the user sees defaults for that run. Retrying before giving up is worth
considering. Values in a file that parses are not range-checked on load.

### Clip file names are sanitised; clashes get " (2)"

**Decision.** Game folder and clip names have characters Windows forbids and control characters
replaced with spaces, whitespace collapsed, leading and trailing spaces and dots removed, a `_`
added after reserved device names (`CON`, `NUL.txt` becomes `NUL_.txt`), and are cut to 120
characters. Non-ASCII letters and symbols such as `™` are kept. A name clash appends " (2)",
" (3)" and so on. The clip path is `<clips folder>\<Game>\<Game> YYYY-MM-DD HH-mm-ss.mp4`.

**Why.** Game names often contain `:` or `™`, and saving must never fail on a name. Unicode output
paths were verified with the bundled ffmpeg.

**Cost.** Very long game names with a deep clips folder may exceed 260 characters in total; this is
to be checked with the ffmpeg sidecar.

### Library rescan matching rules

**Decision.** The clips folder is rescanned at startup and when the window gains focus. If the
folder cannot be read, the rescan fails and changes nothing. A row is dropped only if its file is
under the clips folder, was not in the listing, and the file system confirms it does not exist; an
error counts as present. Deletes are conditional on the row's path not having changed since the
rescan began. New `.mp4` files directly inside a first-level game folder are added without tags. A
folder is matched to a known game when the folder name equals the game's name, or equals the
sanitised game name, ignoring case; an exact match wins. Otherwise the game id is
`folder:<lowercased name>`.

**Why.** An unplugged drive must not empty the library. Game folders are created from sanitised
names, so a folder named `Game Subtitle` must match the game `Game: Subtitle`.

**Cost.** Thumbnails of rows removed by a rescan are left behind. Paths are stored as text, so a
path with unpaired UTF-16 surrogates (very rare) would be stored lossily.

### Delete goes to the Recycle Bin; renames move the file first

**Decision.** Delete sends the file to the Recycle Bin, then removes the row; the thumbnail is
removed only after the database change commits. If the file's existence cannot be determined,
nothing changes. Rename renames the file first, then the row; if the file rename fails the row is
unchanged. Changing the mix calls ffmpeg first and updates the rows only if it succeeds.

**Why.** The database must never point at a file that is not there, and a failure must never lose
a clip.

**Cost.** None found.

---

## UI and app shell

### Hotkey must include a modifier unless it is F1–F24

**Decision.** A save hotkey must include Ctrl, Alt, Shift or the Windows key, unless the key is a
function key F1–F24. The default is Ctrl+Shift+F8 (changed from Alt+F10 in Task 17: NVIDIA's
overlay holds Alt+F10 on most NVIDIA systems, so it failed to register there). The UI's hotkey field already ignores a bare letter,
digit or Space. The backend hotkey parser (not built yet) must apply the same rule and accept what
the UI produces: the `Super+` prefix for the Windows key, browser key names such as `ArrowUp` and
`PageDown`, and letters and digits by physical key.

**Why.** A bare letter or Space registered as a global hotkey would hijack typing in every
application.

**Cost.** Until the backend parser exists, settings validation only checks that the hotkey is
well formed, not that it has a modifier.

### `library-changed` event contract

**Decision.** The backend will emit `library-changed` after every library change: rename, tags,
delete, mix change, a rescan that changed something, and a clips-folder move. The UI also refreshes
itself after its own successful changes and does not depend solely on the event.

**Why.** Review found the UI relying on events the plan had not promised. Making the backend
contract explicit, and the UI self-sufficient, avoids stale views either way.

**Cost.** Some changes cause two reloads. The backend side is not built yet (app shell task).

### Other UI decisions

- **Theme in the library.** Selecting a game in the left rail applies that game's theme. It stays
  applied on the Settings and About pages until "All clips" is chosen. This was accepted as
  cosmetic.
- **Colour rule.** All colour comes from the four theme variables or `color-mix()` of them.
  `transparent` is allowed as a `color-mix()` operand because it adds no hue.
- **Delete confirmation** is an inline "Move to Recycle Bin / Cancel" row rather than a native
  dialog, to avoid depending on native dialog behaviour in the webview.
- **Re-mixing in the player.** Before calling the mix change, the player pauses, saves the position
  and releases the video file, then reloads it with a cache-busting query and restores the
  position and paused state.
- **Errors.** Commands can reject with a structured `AppError` or a plain string; the UI normalises
  both into one message.

---

## Licensing and release

### Release shape

**Decision (built in Task 17).** An NSIS installer built by Tauri (`bundle.targets: ["nsis"]`, no
MSI), installed per user without administrator rights (`installMode: currentUser`, into
`%LOCALAPPDATA%\Overworld`, with a Start-menu and a desktop shortcut). The installer is **not
code-signed**: the owner decided against buying a certificate, so the release workflow has no
certificate steps or secrets. The only network traffic is artwork lookups and update checks; no
accounts, no telemetry.

Auto-update uses Tauri's updater with files hosted as GitHub Releases:

- **Endpoint: one place, empty for now.** `plugins.updater.endpoints` in `src-tauri/tauri.conf.json`
  is `[]` because the project has no repository yet. While it is empty no check runs and nothing is
  logged as an error (one informational line). To turn updates on, put
  `https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json` in that array.
- **Signing key.** Update files are verified with a minisign key pair made by
  `tauri signer generate` (no password). The public key is `plugins.updater.pubkey`; the private
  key is kept outside the repository (`%USERPROFILE%\.tauri\overworld-updater.key` on the
  development machine) and goes into the repository secret `TAURI_SIGNING_PRIVATE_KEY`.
  `requireSignedVersion` is on, so a replayed manifest cannot pair a new version number with an
  older signed installer. Losing the private key means installed copies can no longer be updated.
- **When.** One check, 15 s after start-up, in the background. It is skipped while a game is being
  recorded (`Buffering` or `Paused`; the gate `updater::should_check_updates`), asks
  "Install / Later" before installing, checks the recording state again after the answer, and the
  installer runs in passive mode, then the app restarts.
- **Release workflow.** `.github/workflows/release.yml`, on a `v*` tag: fetch the pinned ffmpeg,
  `cargo test`, `npm test`, `tauri build`, write `latest.json`, and attach the installer, its
  `.sig` and `latest.json` to a draft release (published by hand). Actions are pinned by commit;
  the workflow token is read-only except `contents: write` for the release job. Untested on GitHub.

**Why.** No administrator rights keeps installation simple. Not updating mid-recording avoids
losing a buffer.

**Cost.** Windows SmartScreen shows an "unknown publisher" warning on install (accepted by the
owner); users have to choose "More info", then "Run anyway".

### ffmpeg stays a separate executable with its licence shipped

**Decision.** ffmpeg is never linked into the app; it runs as a separate process. The installer and
About screen will carry the ffmpeg licence text, exact version and a link to the matching source.

**Why.** This keeps the LGPL obligations simple and separate from the app's own licence, which is
not chosen yet.

**Done in Task 17.** `scripts/fetch-ffmpeg.ps1` extracts `LICENSE.txt` (the LGPL v3 text) from
the same hash-checked archive as `ffmpeg.exe` into `src-tauri/resources/FFMPEG-LICENSE.txt`, which
is committed (kept byte-for-byte by `.gitattributes`, since its SHA-256 is pinned) and installed as
`<install folder>\resources\FFMPEG-LICENSE.txt`. About shows that text, the version reported by
the bundled ffmpeg and the source link. `build.rs` stops the build with a pointer to the script
when the sidecar or the licence file is missing. The script has an empty `$MirrorUrl` for a copy
of the archive the project controls, tried with the same hash check when the primary URL fails.

**Open point.** The LGPL v3 text incorporates the GPL v3 by reference, and the archive ships only
the LGPL text; whether to also ship the GPL v3 text is for the legal check below.

---

## Known limitations and unverified areas

These are stated plainly so that users and contributors are not surprised.

- **AMD (AMF) and Intel (QSV) encoding is untested on hardware.** Their ffmpeg arguments are built
  from documentation. The option names parse in the bundled ffmpeg, but encoding could not be tried
  because the development machine has only an NVIDIA card. The QSV filter chain was never run.
- **Windows 10 behaviour is untested.** The Windows 10 path (monitor capture, whole-system audio)
  has no test on a real Windows 10 machine. It can be forced on with a debug setting.
- **HDR games' appearance is untested.** Capture is 8-bit SDR. No HDR display was available.
- **A static or minimised game window stops the video.** Window capture delivers no frames while the
  window content is static or the window is minimised. A clip saved during such a stall ends where
  the picture stopped. When frames resume, the gap is filled with the last frame held.
- **Some allowed apps are not captured.** An allowed app whose sound comes from a child process with
  a different exe name is not captured.
- **Monitor capture records at native size.** There is no height cap in monitor mode (Windows 10,
  or the window-capture fallback), so a 4K monitor records at 4K.
- **Not checked yet:** whether the yellow capture border disappears for this unpackaged app;
  playback inside the app's own WebView2 control (headless Edge 159 was tested, same runtime
  version); multi-monitor and DPI-scaled displays; real allowed apps through process loopback;
  re-encoding audio if the audio process ever restarts mid-clip.
- **Some games swallow global hotkeys.** A few games in exclusive fullscreen or with aggressive
  anti-cheat may block the save hotkey.

### Owed before public release

- A repository for releases; then the updater endpoint in `tauri.conf.json` and the
  `TAURI_SIGNING_PRIVATE_KEY` secret (the key pair exists; see "Release shape").
- No code-signing certificate will be bought (owner's decision): SmartScreen warns on install.
- A choice of licence for the app itself.
- A legal check on the H.264 and AAC encoders contained in the bundled ffmpeg binary. The binary
  contains `libopenh264` and an AAC encoder whether or not the app uses them.
- A mirror of the pinned ffmpeg archive in a location the project controls.
- A test run on an AMD card, and on Windows 10.

---

## Points settled after review of the sources

These were places where the design, the plan and the code disagreed. The project lead settled them
as follows; the design and plan text were corrected to match.

- **Buffer on a change of target window.** The buffer is kept whenever only the video process
  restarts: a size change, a move to another window of the same game, a pause and resume in monitor
  mode, or a video crash. Clips that span such a restart play correctly, so there is no reason to
  throw the buffer away. The buffer is cleared only when the audio process restarts or the game exits.
- **Changing the microphone device mid-game.** The new device is swapped into the existing
  Microphone slot within two seconds, with no restart and no loss of buffer. Only a change to the
  slot layout (adding or removing the microphone, or changing the list of applications) restarts
  the buffer. The Settings hint text is to be corrected during integration.
- **Windows 10 threshold.** Builds below 22000 take the Windows 10 path. Windows Server 2022
  (build 20348) therefore also takes that path; servers are not a target.
- **Height cap.** The 1440-line cap applies to window capture only. Monitor capture records at the
  monitor's native size.
- **Store search fallback.** There is no "first result" fallback; only an exact name match is used.
- **Hotkey rule in the backend.** The modifier rule is enforced in the UI today; the backend parser
  that enforces the same rule is part of the app-shell work that is not yet built.
