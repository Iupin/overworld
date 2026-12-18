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

All modules described here are built. No decision has yet been checked with a real game; for
what was verified and how, see `docs/work-log.md`.

---

## Recording and ffmpeg

### FFmpeg is the recording engine (no longer shipped: see "FFmpeg is downloaded on first start")

**Decision.** Overworld records with FFmpeg, run as separate processes, never one found on PATH.
Until 2026-12-14 it shipped its own `ffmpeg.exe` as a Tauri sidecar beside `overworld.exe`. That
part is superseded: the installer contains no FFmpeg, and the app runs the copy it downloaded into
its data folder (or a file the user chose). The path is logged at start-up.

**Why.** One code path covers NVIDIA, AMD and Intel; the vendor difference is one encoder name and
its options. The vendor-specific code is ffmpeg's, which is widely used. That gives the most
confidence in AMD support without AMD hardware to test on. Two alternatives were rejected:
Windows Media Foundation directly (fewer quality controls, and the rolling buffer and file writing
would have to be hand-built), and the NVIDIA and AMD SDKs directly (two engines, one untestable
here). Running only our own copy means behaviour does not depend on whatever ffmpeg the user has.

**Cost.** FFmpeg runs as separate processes that the app must supervise. (When it was in the installer, the
pinned `ffmpeg.exe`, 138,398,208 bytes, made the installer about 48 MiB.)

### The pinned FFmpeg build is an LGPL build from FFmpeg-Builds

**Decision.** (Written when FFmpeg was in the installer; the build is unchanged, but it is now downloaded by
the app, see "FFmpeg is downloaded on first start", and the licence file is no longer committed.)
The pinned binary is the FFmpeg-Builds (formerly BtbN/FFmpeg-Builds) build
`n9.1-7-gb19b76de55-20261130`, win64-lgpl-9.1 (LGPL v3). `scripts/fetch-ffmpeg.ps1` downloads
it, checks the SHA-256 of the zip, and extracts two files, each checked against its own SHA-256:
`ffmpeg.exe` to `src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe` (git-ignored) and the
build's `LICENSE.txt` to `src-tauri/resources/FFMPEG-LICENSE.txt` (committed). The URL, version
and hashes live in that script. The matching FFmpeg source is commit
`b19b76de5528db185d0887a931957afbb16d3194`.

**Why.** The app is for public release, so an LGPL build is preferred if it has everything needed.
This one has `h264_nvenc`, `h264_amf`, `h264_qsv`, `gfxcapture`, `ddagrab`, `aac`, the segment
muxer, the concat protocol and every filter the recorder uses (ffmpeg research 9.2). So no GPL
build is needed. The month-end build was chosen because daily builds are deleted after about two
weeks but month-end builds are kept (ffmpeg research 9.1). Every key command was re-run with this
build and behaved the same as the system build used for the experiments (ffmpeg research 9.3).

**Cost / revisit.** The archive is hosted by a third party. The script has an empty `$MirrorUrl`
for a copy the project controls, tried with the same hash check when the primary URL fails; the
mirror itself does not exist yet. Updating ffmpeg means changing the URL and hashes in the script
and re-running the checks in ffmpeg research 9.3.

### Encoder is chosen by a working probe: NVIDIA, then AMD, then Intel, then CPU

**Decision.** The app runs a short test encode with each candidate in a fixed order: `h264_nvenc`,
`h264_amf`, `h264_qsv`, then the CPU encoder. It uses the first that exits with code 0. The probe
encodes 30 frames of a black 1280x720 test pattern to a null output, with a 10 s timeout. The
result is cached in `encoder.json`, keyed by the graphics drivers present (one
`vendor:device=version` entry per hardware adapter) plus the app version. It is probed again when
that key changes. If the driver key cannot be read, the cache is neither read nor written. Each
rejected encoder is logged with its reason: the exit code and the last 6 lines of ffmpeg's error
output, or "could not start ffmpeg", or a timeout. If nothing works, nothing is cached, the status
becomes "No working video encoder", and the probe runs again when the next game starts and at the
next app start.

**Why.** Choosing by what works, rather than by the card's name, copes with machines that have
several GPUs, old drivers, or a card whose encoder is disabled. On the development machine the
probe took 412 ms for NVENC; AMF and QSV failed in 75 ms and 194 ms (no such hardware) (ffmpeg
research 2). Caching avoids up to four probes on every start. The app version is in the key
because an update can ship a new ffmpeg. The logged reasons are what will make AMD and Intel
field reports diagnosable, since those paths could not be tested here.

**Cost / revisit.** The probe used a CPU-side test pattern until 1.1.2: it proved the encoder
exists, not that the capture chain works with it. The first AMD field report showed exactly that
gap (see "Hardware encoders are probed with capture-like frames, on input paths, and step down
while recording"): since then a hardware encoder's probe is fed D3D11 frames through the
recorder's own filters. Probing is bounded (see "Probe worst case" below): under 100 s in all,
and at most 70 s when probes hang; it runs on a background thread at start-up. Each probe runs
in the app's kill-on-close job and is killed at its timeout.

### The CPU encoder is Windows' `h264_mf` in software mode

**Decision.** The CPU fallback is `h264_mf -hw_encoding 0` (the Windows Media Foundation H.264
encoder, forced to software). `libopenh264` is not used, even though the build contains it. If
`h264_mf` is missing (for example Windows "N" editions without the Media Feature Pack) and no GPU
encoder works, the app reports that no encoder is available.

**Why.** The design originally named `libx264`, but `libx264` is GPL and absent from the LGPL
build. `h264_mf` ran in real time at 1280x720 and played in Edge (ffmpeg research 2). The
`libopenh264` in the FFmpeg build is compiled from source, so Cisco's free H.264 patent licence, which covers only
Cisco's own binaries, does not apply to it. Leaving it out keeps that legal question out of the
code.

**Cost.** `h264_mf` produces Constrained Baseline H.264, which is less efficient than High
profile. CPU encoding at 1440p and above was not measured and is expected to be heavy. The
FFmpeg build still contains `libopenh264` and an AAC encoder whether or not they are used; since
2026-12-14 Overworld no longer distributes it (see "FFmpeg is downloaded on first start").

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

**Rules that follow (built in the recorder).** Only the video process is restarted for a window
size change, a change of target window, a foreground pause in monitor mode, or a video crash. It
keeps `E` and continues segment numbering. The audio process is never restarted because of video.
If the audio process exits, or the audio slot layout changes, both processes stop, the buffer is
cleared, and a new epoch starts. This is because an MP4 audio track cannot hold a gap: when audio
was restarted in a test, audio after the restart came out about 3.3 s early (ffmpeg research 6.4).
One more case clears the buffer: in per-process audio mode, a change of the game's process id,
because audio capture follows that process's tree. In whole-system audio mode a new game process
keeps audio and the buffer.

**Cost.** More process management in the supervisor. Audio lands about 40 ms late; a fixed
compensation was not tested. MPEG-TS timestamps wrap after about 26.5 hours, so a session must pick
a new epoch before about 24 hours; this was not tested.

### 1-second MPEG-TS segments, joined with the concat protocol

**Decision.** Both processes write 1-second MPEG-TS segments (`v_%06d.ts`, `a_%06d.ts`) and live
CSV segment lists into a buffer folder. Each video run writes its own list (`video-<first
number>.csv`), because ffmpeg rewrites its list from scratch on every run; saves read all run lists
in order as one list. Video has one keyframe at the start of each segment. A save joins the chosen
segments with the concat **protocol** (`-i "concat:a.ts|b.ts|..."`), not the concat demuxer, with
the buffer folder as the working directory and bare file names. Video and source audio tracks are
stream-copied.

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

### Segment list start repair: end minus 1 s, clamped both ways

**Decision.** When parsing a segment list, a line whose start is `0` and is not after the
previous line's end minus 2 s (or is the first line in the file) is treated as the first segment
of a new ffmpeg run. Its start is set to `end - 1.0`, but never earlier than the previous line's
end (or 0), and never later than the segment's own end (for a clock that steps back).

**Why.** ffmpeg always writes the first entry of each run with start `0.000000`, whatever the real
timestamp (ffmpeg research 5). Segments are 1 s long, so `end - 1` is the best estimate. The lower
clamp stops a repaired segment from overlapping the one before it; the upper clamp stops a
negative duration.

**Cost.** The repaired start is an estimate. The research suggested using the previous line's end
instead; the end-minus-1 rule was chosen and implemented.

### Monitor capture records at native size; window capture is capped at 1440p

**Decision.** In window mode the capture is scaled on the GPU by `gfxcapture` itself when the
window is taller than the height cap (default 1440). In monitor mode (`ddagrab`) the monitor's
native size is recorded with no cap; the recorder asks DXGI for that size, because detection
reports the window's size. Bitrate is capped at 60,000 kbit/s in every mode.

**Why.** No GPU scaler works for `ddagrab` output in this build (`scale_d3d11` fails). Scaling on
the CPU at 3440x1440 ran at 0.94x, which is not real time (ffmpeg research 3). The bitrate formula
scales with pixels and would give about 80 Mbit/s at 4K Medium; the cap keeps files reasonable.

**Cost.** Monitor capture on a 4K screen records at 4K, at no more than 60 Mbit/s.

### Recorded format: SDR, H.264, 60 fps, at most about 20 Mbit/s at 1080p60

**Decision.** Defaults are H.264, 60 fps, height cap 1440, Medium quality (bitrate cap 12,000 /
20,000 / 35,000 kbps for Low / Medium / High at 1920x1080 and 60 fps, scaled linearly by pixel
count and by 0.6 at 30 fps; see the next decision for how the hardware encoders use it),
30-second clips. Capture is 8-bit; HDR games are recorded as standard dynamic
range.

**Why.** These are the design's defaults. On HDR: no cheap GPU tone-mapping path exists in this
build on this machine. OpenCL and Vulkan cannot be derived from D3D11 here, and the CPU tone-mappers
are too slow at 1440p60 (ffmpeg research 7).

**Cost.** What an HDR game looks like in an 8-bit capture is untested.

### Hardware encoders target a quality, capped at the old bitrate

**Decision.** The Low / Medium / High setting (stored as `bitrate`, values unchanged) now picks a
constant-quality level with the old bitrate as a cap, following the encode research
(`.superpowers/sdd/2026-12-12-overworld-clipper/encode-research.md`, recommendation (a)). B is the
formula above (now the cap, still at most 60,000 kbit/s); Q is 32 / 28 / 23 for Low / Medium /
High (`command::quality_level`).

| Encoder | Arguments | State |
|---|---|---|
| NVENC | `-preset p4 -tune hq -rc vbr -cq Q -b:v 0 -maxrate {B}k -bufsize {2B}k -g {fps} -forced-idr 1` | measured (research; checked again below) |
| AMF | `-usage transcoding -quality balanced -rc qvbr -qvbr_quality_level Q -b:v {B}k -maxrate {B}k -bufsize {2B}k -g {fps} -bf 0 -header_spacing {fps}` | **untested on hardware** |
| QSV | unchanged constant bitrate (`-b:v B -maxrate B -bufsize 2B`) | unchanged |
| CPU (`h264_mf`) | unchanged | unchanged |

Everything else stays: 1-second keyframes and segments, the preset's B-frames on NVENC, `-bf 0`
on AMF, the join. QSV keeps constant bitrate because the pinned FFmpeg build's `-h encoder=h264_qsv`
names no capped quality mode (only `look_ahead`, `vcm`, AVBR options); its ICQ mode has no cap and
its QVBR mode is selected by an undocumented combination of options, which would need an Intel
machine to confirm.

**Safety net.** Each mode is an `encoder::RateControl`: `Quality` or `Constant` (the arguments of earlier
versions). The encoder probe runs the real codec arguments (without the capture filters) and tries
an encoder's quality mode first, then its constant-bitrate arguments, before the next encoder; the
chosen mode is cached with the encoder (a cache from an earlier version, without a mode, means
constant bitrate, but the app version in the cache key makes an update probe again anyway).
Constant bitrate is cached only when the quality probe was *rejected* (`encoder::is_encoder_rejection`:
ffmpeg's "Error while opening encoder", NVENC's `InitializeEncoder failed`, AMF's `Init() failed`;
not "Could not open encoder before EOF", which means the input ended before a frame reached the
encoder; not `OpenEncodeSessionEx`, which is the session limit or no device; and not a timeout).
After any other quality-probe failure the session records in constant bitrate, nothing is cached,
and the quality mode is probed again in the background, but only while nothing records: after
each game stop, one probe at a time, until it works; then it is cached and used from the next
recording. A probe never runs next to a live encoder, because the failure that arms it is most
likely the encoder session limit and the probe could take the live encoder's slot. A start
(game start, settings restart, re-probe start) first cancels a running probe: its ffmpeg is
killed within one 50 ms poll and its result is ignored, then the live encoder starts. Waiting
for the probe instead could delay the start by up to its 10 s timeout and lose that much of the
recording; killing it only defers the probe to the next stop.

*Repeated full probes (accepted).* Because nothing is cached after a transient quality failure,
each app start runs the whole probe sequence again (that encoder's quality probe, then its
constant-bitrate probe: up to 20 s on a busy GPU) in addition to the probes after game stops. It
runs in the background and stops once the quality mode works or is rejected.

While recording, a quality-mode video run of NVENC or AMF counts as a rejection only if it ends
within 3 s **and** its stderr shows one of those encoder-open errors **and** no quality-mode run
has yet lasted 3 s in this app run. A splash or launcher window closing at once, or a driver reset
after the quality mode has worked, is therefore never taken for a rejection; those go through the
ordinary retries and fallbacks. A recognised rejection switches the session to constant bitrate on
the same encoder at once, before the retries, the monitor-capture fallback and the CPU fallback
(logged as "… rejected its quality mode (…); retrying with constant bitrate"). If that run lasts
3 s in the same capture mode, later sessions of this app run also start with constant bitrate
(after a fall-back to monitor capture, or a new capture target, the cause is unclear, so only that
session keeps constant bitrate); the cache on disk is not changed, so the next app run tries the
quality mode once more.

**AMF level direction (unverified).** The pinned FFmpeg build's help (`-h encoder=h264_amf`) says only
"`-qvbr_quality_level` Sets the QVBR quality level (from -1 to 51) (default -1)" and does not say
which way the scale runs; no local AMF documentation states it either. We assume it runs like
`-cq` / QP (lower number = higher quality, larger file), hence 23 / 28 / 32 for High / Medium /
Low. Checklist row Q6 asks the AMD tester to confirm that High > Medium > Low in both file size
and detail; if the order is inverted, `command::quality_level` must be reversed for AMF.

**Why.** Constant bitrate spends the same bits on a menu as on a firefight. The research measured
19 % smaller Medium clips (14 % Low, 21 % High) at equal VMAF, with no encoder cost and no change
for playback or sharing. A quick check with the pinned FFmpeg build and NVENC (RTX 3080, 4 s of
1080p60 synthetic video through the real arguments, segments and join, every frame decoded):
an easy scene was 37 % smaller (6.28 MB vs 10.02 MB); a full-screen noise scene, where both modes
sit at the cap, was 0.8 % larger (12.25 MB vs 12.15 MB).

**Cost.** At the cap the quality mode is about the same size as constant bitrate, not strictly
smaller: on the noise scene NVENC overshot its 20 Mbit/s target in both modes (21.8 Mbit/s over
10 s) and the quality run ended 0.7–0.8 % larger (4 s and 10 s runs; `-bufsize {B}k` produced
byte-identical output, so a smaller buffer does not help).
Expect roughly 10–35 % smaller clips on real games, near 0 % on grain- or foliage-heavy ones. AMF
QVBR's level scale is not the same as NVENC's `-cq`, so an AMD tester should calibrate Q: record
the same few seconds at QVBR 23 / 28 / 32 and in constant bitrate 20 Mbit/s and compare size and
picture; `-rc hqvbr` is the alternative if `qvbr` is rejected. A GPU that rejects the quality mode
only while recording costs one failed start per app run.

**Left as they are (review of 2026-12-13).**
- *Mixed-mode epoch*: a session that falls back to constant bitrate mid-buffer keeps its earlier
  quality-mode segments; a clip spanning the switch joins segments of both modes. Same codec,
  size and keyframe cadence, so the join is valid; the bitrate simply steps.
- *Double toast*: a video-setting change at the same moment a game starts can show "Recording
  restarted" next to the game-start notice. Harmless and rare.
- *Module cycle*: `encoder` uses `recorder::command::codec_args` (so the probe runs the real
  arguments) while the recorder uses `encoder` types. Rust allows it; splitting the argument
  builder into its own module is a refactor for later.
- *Lost game stop and the foreground (Monitor capture)*: the engine forgets the remembered
  foreground when another game starts, but the watcher forgets its own copy only on its own
  `GameStopped`. If a stop were lost between them, the engine would treat the new game as in
  front while the watcher, still holding "in the background", would not report again, so a
  Monitor capture could start unpaused in the background until the next focus change. This
  needs a lost event and Monitor mode; having the watcher re-report the foreground after every
  `GameStarted` would close it, and is left for later.
- *Probe worst case*: thirteen probes since the input paths (NVENC two paths, AMF three, each in
  two modes; QSV two paths; CPU), each killed at 10 s, would be 130 s unbounded. Two rules bound
  it (`encoder::select`, `ENCODER_PROBE_BUDGET`): an encoder's *second* probe that times out ends
  its probes (one cold, slow first probe at Windows login must not cost the encoder for the whole
  app run: its next path or mode is still probed), and an encoder's next probe starts only while
  its earlier probes, not counting its first timeout, took under 10 s in all. So a hardware
  encoder takes under 30 s (its first timeout, 10 s, plus probes that start while under 10 s are
  used, the last up to 10 s) and the CPU encoder (one probe) at most 10 s: **under 100 s in all,
  and at most 70 s when every probe hangs** (two timeouts per hardware encoder, one for the
  CPU). A selection made after any timeout or a cut-short encoder is not cached, so the next
  start probes again. Missing encoders fail in well under a second, so a real machine takes
  a few seconds. It runs in the background, once per driver and app version. The start-up probe
  cannot be cancelled (as before); the quality re-probe, which runs while recording is idle, is
  cancelled by a start as before.

---

## The recorder

### One session thread owns the processes; public calls only send it commands

**Decision.** Each recording has one session thread that owns the video ffmpeg, the audio ffmpeg
and the audio capture. The recorder's public methods send it commands or read a snapshot. Locks
are held only for quick reads and writes, never while waiting on a process, the pipe, a thread
or a callback. Calls that arrive in an odd order are harmless: retarget, foreground changes,
audio changes and stop with no session do nothing; a second start replaces the session; a
retarget to the same target does nothing.

**Why.** Detection events can arrive in any order (a callback that panics is caught and the
watcher carries on), and the app must never hang on a stuck child process.

**Cost.** The supervisor is the largest file in the recorder (about 730 lines without tests).

### Saves survive a stop; the last save deletes the buffer

**Decision.** A save copies what it needs from a small shared view and registers itself. When a
session ends (stop, or a replacing start) while saves are running, the buffer folder is handed to
the last running save, which deletes it when it finishes, on a short-lived background thread.
Once a session has ended, no new save can begin; it gets "not recording". With no save running,
stop deletes the folder itself.

**Why.** Review found that quitting right after pressing the hotkey deleted the buffer under the
running save, so the clip was lost. Stop still returns promptly (0.96 s measured with a save
running).

**Cost.** A stopped session's buffer stays on disk until its last save ends (at most the save's
2.5 s wait plus the join). Stale `session-*` folders from a crash are removed when the recorder is
next created.

### A failed recording does not save old footage as a new clip

**Decision.** A save from a session whose status is Failed is refused ("Recording has stopped —
nothing new to save: <reason>") when its newest video segment was last written more than 10 s
ago (or there is none). Within 10 s the footage is still saved. A session that is running is
never refused, however old its newest segment. With no session at all the save is "No game is
being recorded", as before. The refusal is decided in the save path (`save::check_fresh`).

**Why.** After a failure the buffer stays on disk, and the hotkey used to save it as a fresh
"Clip saved". Segments are 1 s long and a save waits up to 2.5 s for the next one, so 10 s is far
beyond normal lag. Age alone cannot be the rule: in window-capture mode a static or minimised
window writes no new segments for as long as the picture does not change, and that is a working
recording whose save must succeed.

**Cost.** A failed session's last 10 s can still be saved after the failure, which is intended.
The rule uses the segment file's modification time, so a wrong system clock change during a game
could misjudge it.

### Housekeeping is capped and never deletes during a save

**Decision.** Housekeeping keeps the last clip length plus 5 seconds of both lists. It chooses what
to delete without the lock, then deletes current-epoch segments under the lock, after checking
again that no save is running and the clip length has not changed, at most 16 files per round.
Old epoch folders and finished run lists are deleted on a background thread.

**Why.** Deleting a large backlog in one go under the lock would block saves and stop. A save
must never find its segments gone.

**Cost.** A large backlog takes several one-second rounds to clear (100 files: 7 rounds).

### Status changes are delivered in order

**Decision.** Recorder status changes carry the session id, so a stale session cannot overwrite a
newer status. Deciding a change and calling the listener happen under one lock, so changes reach
the listener in the order they were decided. The listener must return quickly and must not call
back into the recorder. In the app, the listener only sends on a channel; a dedicated status thread
passes changes to the window and the tray in order.

**Why.** Review found that an older "starting" status could overwrite a newer one.

**Cost.** The ordering is argued in a comment; there is no deterministic interleaving test.

### Children are started suspended and put in a kill-on-close job

**Decision.** Every ffmpeg child is created with no console window and suspended, assigned to one
process-wide Windows job object that kills its processes when the app's handle closes, and only
then resumed. A child is stopped by writing `q`, killed after 2 s, and always reaped; dropping its
handle stops it, which also covers panics. Short runs (join, re-mix, thumbnail, probe) are killed
after 120 s.

**Why.** If the app crashes or is killed, no ffmpeg must be left running. Starting suspended means a
child cannot run any code before it is in the job.

**Cost.** If the app crashed between creating a child and assigning it, a suspended ffmpeg could
remain, but it would never run. Closing that gap fully needs a hand-written process launch, judged
too fragile.

### Clip length applies at once; a video-setting change restarts the recording

**Decision.** A clip-length change in Settings is passed to the running recorder at once, which
changes what housekeeping keeps. A change of frame rate, maximum height or picture quality
(`bitrate`) while a game is recorded (buffering, or paused in the background) restarts that
game's recording with the new settings at once: `Engine::settings_changed` takes the lifecycle
lock and goes through the usual start path, which replaces the session. Several changes saved
together cause one restart (one `update_settings` call is one `settings_changed`); the new session
also takes the clip length and audio sources from the new settings, so no separate update follows.
Nothing restarts when no relevant field changed, when no game is recorded (no game, a failed
start, a session that failed by itself), before setup is complete, or after shutdown. After a
restart the backend emits `recording-restarted` and the app shows the toast "Recording restarted
with the new settings. The buffer starts again from now."; the Recording settings say that
changing these while a game is recorded restarts the buffer. The header shows the new session's
status as soon as it starts. If the restart fails, the status shows "Recording could not start: …"
and the "Recording stopped" notification follows, as for any failed start; the settings stay
saved. Adding or removing a source type restarts the recording; changing the microphone device
or its volume does not.

**Why.** The owner expects video settings to apply while playing. A running ffmpeg cannot change
its frame rate, size or rate control, and segments of different settings cannot be byte-joined
into one clip, so the buffer must start again; the user is told because a save right after the
change holds only what was recorded since.

**Cost.** The rolling buffer is cleared by every such change. A save already in progress finishes
on the old footage: the replacing start ends the old session, whose buffer is handed to the save
and deleted when it is done ("Saves survive a stop" above); tested end to end with the pinned
FFmpeg build (`a_save_in_progress_finishes_on_the_old_footage_when_video_settings_restart_the_recording`).
A height change also restarts a monitor-capture recording, where the height cap does not apply
(the engine does not know the capture mode). The header shows the encoder, not the frame rate or
size, so it looks the same after a restart.

### Video crashes back off, then fall back

**Decision.** Video crashes are restarted after 1 s, 2 s and 4 s, then the status becomes
Failed; the backoff resets after 30 s of stable running. Two window-capture runs in a row that
each exit within 3 s switch the session to monitor capture. A retarget gives window capture
another chance. If audio cannot start, or its restarts run out, recording continues video-only.

**Why.** The design asks for a bounded number of restarts and a monitor fallback when window
capture fails for a game.

**Cost.** The window-to-monitor fallback is tested only as a pure decision, not with real capture,
because running it for real would record the real desktop.

### A hardware encoder that fails while recording falls back to the CPU encoder once

**Decision.** When a session's video restarts run out (the step that used to end in Failed) and
the session uses a hardware encoder, the session tries once more with the CPU encoder (`h264_mf`),
with fresh restarts and capture back in its configured mode. If the CPU run lasts 3 s, the
recorder uses the CPU encoder for every later session of this app run. If the CPU encoder also
gives up, the status becomes Failed as before. The fallback is logged and never written to the
encoder cache, so the next app start uses the cached (or newly probed) hardware encoder again.
This lives in the session supervisor (`Session::fall_back_to_cpu`).

Since the input paths (next section) this applies only to failures that are *not* zero-frame
encoder failures: runs that encoded frames and then ended, and capture errors. Those can be
passing (a driver reset after minutes of healthy recording, a game that closed its window), so
"the choice on disk is unchanged" still holds for them. A run that encodes nothing at all within
seconds takes the faster, remembered step-down instead.

**Why.** The start-up probe encodes CPU frames, but recording feeds the encoder GPU frames.
On some hybrid-GPU laptops a hardware encoder may pass the probe and still fail at recording time;
the user would then get no recording at all.

**Cost.** CPU encoding uses more processor time. A failure that is not the encoder's fault costs
about 7 s more before Failed (and the CPU encoder is not remembered, because its run does not
last). Tested with a test source whose "hardware" codec does not exist, not with a real failing
GPU encoder.

### Hardware encoders are probed with capture-like frames, on input paths, and step down while recording

**Field report (first AMD machine, 1.1.2).** Two AMD adapters (an integrated one with an older
driver and a discrete one). The probe chose `h264_amf` with Quality rate control; every recording
ffmpeg with `h264_amf` then died after about 0.8 s with zero frames, in window and monitor capture
alike (`Task finished with error: Unknown error occurred … Output file is empty, nothing was
encoded`). The supervisor reached the CPU encoder only after about 43 s and nine failed starts
(window twice, monitor, pause, …), and since that fallback is per run, every start repeated it.
The only difference between probe and recording: the probe fed system-memory NV12, the recorder
hands the encoder the capture's D3D11 BGRA frames (`-vf fps=N` only). The encoder's own error line
was lost because the log kept only the last 6 lines.

**Decision.**
1. *Input paths* (`encoder::InputPath`), per hardware encoder, fastest first
   (`encoder::paths_for`, filters in `command::video_filters`):
   - `Direct`: D3D11 frames straight in (`fps=N`; QSV keeps its own
     `hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12`). NVENC, AMF, QSV.
   - `GpuConvert` (AMF only): `fps=N,vpp_amf=format=nv12:color_profile=bt709:out_color_range=studio`,
     NV12 BT.709 limited range on the GPU, matching the CPU chain. Option names checked with the
     pinned build's `-h filter=vpp_amf`.
   - `Download`: `fps=N,hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=nv12`,
     the CPU encoder's chain, then the hardware encoder: the frames the 1.1.2 probe proved on the
     AMD machine. NVENC, AMF, QSV; the CPU encoder always takes this path.
   - *Addition beyond the brief, accepted by the lead: QSV's `Download` path.* The brief kept QSV
     on its existing chain only. With the faithful probe, QSV `Direct` may fail *because of the
     probe*: `hwupload` frames need not have the capture's bind flags or texture pool, which
     `hwmap=derive_device=qsv` may need. Without a second path Intel would then fall to the CPU
     encoder; with it, Intel records through `Download`. Trade-off: the download and the CPU-side
     NV12 conversion cost CPU time compared with 1.1.2's `Direct` on such a machine (never run
     here: no Intel graphics).
2. *Faithful probe* (`encoder::probe_args`): a hardware encoder gets
   `-init_hw_device d3d11va=probe -filter_hw_device probe -f lavfi -i color=c=black:s=1280x720:r=60
   -frames:v 30 -vf format=bgra,hwupload,<the path's recorder filters at 60 fps> <the recorder's codec
   arguments> -f null -`. No screen is captured. The CPU probe is unchanged. Order: each encoder in
   the existing order, each of its paths, each rate-control mode; the first that works wins, so a
   hardware encoder on a slower path beats the CPU encoder. Rejection/failure and cancellation
   are as before, per encoder and path. Not cached (probed again next start): a transient quality
   failure of the chosen path; a faster path of the chosen encoder that failed for a reason that
   may pass (`encoder::is_transient_failure`: the encoder session could not be opened
   (`OpenEncodeSessionEx`, the session limit), NVENC's "encoder busy" / "lock busy", out of
   memory, the device removed, hung, reset or lost; or the probe was cancelled, or ffmpeg could
   not start); any timeout (see "Probe worst case"). Wording: the NVENC texts and QSV's "device
   lost" are in the pinned build's error tables; the HRESULT codes (887a0005-7, 8007000e) are
   matched if they appear but their wording is not confirmed. AMF prints its results as numbers
   (`… failed with error %d`), so an AMF out-of-memory is not recognised as passing; the test
   fixtures no longer use an invented `AMF_OUT_OF_MEMORY` text.
3. *Cache* (`encoder.json`) gains `path`. A cache without it (1.1.2 and earlier) is not trusted
   and the encoders are probed again (the app version in the key already forces that after an
   update; the rule also covers a hand-copied file).
4. *Runtime step-down* (`supervisor::pipeline_failed`, `Session::step_down`): a hardware-encoder
   run that ends within 5 s having encoded nothing (final `frame=` count 0, or ffmpeg's "nothing
   was encoded" / "Could not open encoder" / "Error selecting an encoder" messages), **with an
   error line from the encoder or its filter chain** (`supervisor::pipeline_error`: lines of
   `[vost#…]`, `[enc:…]`, `[h264_amf|nvenc|qsv @ …]`, `[AMF @ …]`, `[vf#…]`, `vpp_amf`,
   `vpp_qsv`, `hwmap`, `hwdownload`, `hwupload`, "Impossible to convert", "Error reinitializing
   filters" that say error/fail/invalid/impossible/not implemented/unknown encoder; never "Could
   not open encoder before EOF", which means the input ended, nor the encoder task's
   "Task finished / Terminating thread with error" lines when that is present), and shows no
   capture error (an error line of `gfxcapture`, `ddagrab` or `in#0`, or "Error during demuxing")
   and no failure that may pass (`encoder::is_transient_failure`, as in 2) is an encoder/path
   failure. **Wording the code does not recognise is no pipeline failure.** A pipeline failure
   does not count towards the window-to-monitor fallback or the backoff: the same path is retried
   after 1 s, and after two in a row the session switches to the next path (`encoder::next_step`),
   then to the CPU encoder, with fresh retries. A run that produced output (closed a segment, or
   lasted 5 s) ends a series of such failures, whether it exits or is stopped (a background pause,
   a restart after an audio failure). Everything else (failures after frames, capture errors,
   failures that may pass, a capture that ended before the encoder opened, unknown wording, a
   window that closed) keeps 1.1.2's route: retries after 1, 2 and 4 s, the window-to-monitor
   fallback, then the CPU encoder for this app run only, never written to disk
   (`supervisor::on_exit`). A quality-mode rejection still switches to constant bitrate on the
   same path first, but not while a path step is being tried: until the stepped path has
   recorded, an encoder-open error (AMF's `Init() failed`) counts as that path's failure (once it
   has recorded, a rejection there gets constant bitrate again). Each step records in the
   rate-control mode the session began with (constant bitrate only once proven in this app run;
   the CPU encoder always constant bitrate), so the mode written to disk is the mode in use
   (`supervisor::step_mode`). Timing with the field report's 0.8 s failures: about 2.6 s per
   path, so the download path records after about 5 s (CPU after about 8 s if that fails too),
   instead of 43 s.
5. *Remembered* (`supervisor::persist_step`): a step counts as proven only when its run has
   lasted 3 s **and closed at least one video segment** (a run that stays alive without output,
   such as a filter stalled on its first frame or a minimised window, proves nothing). Then later
   sessions of the app run start with it, and a step to another path of the hardware encoder is
   written to the encoder cache for the same driver key and app version (encoder, path,
   rate-control mode), so the next start does not repeat the failures. A step to the CPU encoder
   is written only if the hardware encoder's own `Download` probe (capture-independent, about
   0.5 s, on a thread of its own, killed at its timeout) gives a **definite failure** at that
   moment (`ProbeResult::Failed`). Any other outcome (it works; session limit or session could
   not be opened; out of memory; device lost; a timeout; cancelled; a rejection of only the
   quality mode; ffmpeg could not start) keeps the CPU encoder for this app run only. Nothing is
   written either when the user switched FFmpeg since the step began (`RememberChoice::retired`)
   or the graphics-driver key changed meanwhile (`encoder::cache_choice_if_current`). A driver
   change re-probes as before, and deleting `encoder.json` makes
   the next start probe again (README, Troubleshooting); there is no UI for it. The quality
   re-probe is not run after a step (it would write the old path back).
6. *Diagnostics*: a capture's stderr keeps, besides its last 20 lines, its first 6 error lines and
   first 6 lines naming an encoder (whole names: `h264_amf`, `h264_nvenc`, `h264_qsv`, `[AMF @`,
   `nvEncodeAPI`, `vpp_amf`, `vpp_qsv`), each line cut at 400 bytes; the exit log line shows those
   first lines (when not among the last 6) and the last 6, at most 2000 bytes; paths are left as
   before. The exit is judged by all kept lines; a "Recording stopped" message shows a plain
   sentence (the lines are in the log, with the capture target's state: window
   still there, game process alive, screen output found, and the retry counts). Probe failure reasons use the same summary (the AMF runtime's missing DLL
   line, for instance, is far from the end). Start-up logs `encoder chosen: h264_amf (direct
   path, Quality rate control)`; each step-down and what was remembered are logged.

**Why.** The probe must test what recording does, or it chooses an encoder that cannot record; and
a choice that fails at once while recording must not cost every start 40 s or end on the CPU
encoder when a slower hardware path works.

**Verified here (NVIDIA RTX 3080, pinned build).** The faithful probe passes for NVENC on `Direct`
and `Download` in both modes; a deliberately broken chain (GPU frames into a software `format`)
fails the probe; the AMF probes on all three paths fail cleanly with the DLL line kept. A recorder
test with a test source whose "hardware encoder" works only on the download path steps from
direct to GPU conversion to download in about 4 s, keeps the hardware encoder, remembers the
download path, and the next session starts on it. A test source whose "hardware encoder" records
1 s of frames and then ends takes the ordinary retries and reaches the CPU encoder after about
12 s, for this run only, with nothing written or probed.

**Unverified (no AMD hardware here).** Whether `vpp_amf` accepts the capture's D3D11 frames and
derives its AMF device from them; whether its `color_profile`/`out_color_range` give BT.709
limited range as intended; whether the probe's D3D11 device (the default adapter) matches the
capture's adapter on a two-adapter machine like the reporter's: if it does not, the probe can pass
on one adapter and recording fail on the other, which the runtime step-down then covers. The
probe's uploaded frames also need not have the same D3D11 bind flags as the capture's. The
zero-frame classification depends on ffmpeg's message wording. Unknown wording takes 1.1.2's
route; the remaining risk is a capture error that also produces an error line from the encoder
or its filters and is worded without "error"/"fail"/"closed"/"lost"/"invalid"/"denied" (cost: a
slower path remembered until the next driver or app update, or until `encoder.json` is
deleted).

---

## Audio

### Each audio source is its own track; the clip carries a rebuildable mix

**Decision.** A saved clip contains the video, then audio track 0, the mix (the default track),
then one track per source in slot order (Game, Microphone, then each allowed application). New
clips mix every source. In the library the user can tick which sources are in the mix; that
rebuilds only the mix track. Video and source tracks are copied unchanged, so the choice can always
be changed back. Mix entries outside the clip's source tracks are ignored, so a re-mix can never
touch the mix track itself.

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
running, failed), its slot gets zeros. The pipe is created before the audio ffmpeg starts.

**Why.** Sending all slots in one stream keeps them sample-aligned; the split was verified for 1,
3 and 8 slots, each slot landing on the right track (ffmpeg research 4.1). ffmpeg blocks at start
until the first bytes arrive, and exits at once if the pipe does not exist (ffmpeg research 4.3).
So the pipe is created first, and the writer starts writing as soon as ffmpeg connects and never
stops. Writing silence where a source is quiet is what keeps audio and video in sync through
silence. Measured with the pinned FFmpeg build, 3 s of wall-clock capture gave 2.987 to 3.009 s of
audio across runs.

**Cost.** The slot layout is fixed for the life of a capture. Adding or removing a source type
(choosing a microphone where there was none, or changing the allowed apps) restarts the recording
and clears the buffer. A different microphone in the same slot is swapped in place within about
2 s, without a restart.

### Drift trim on each source's buffer, with a 3-tick margin

**Decision.** Each source writes into its own small buffer. A buffer gives nothing until it holds
30 ms, then keeps about 30 ms of latency. Once per writer wake, before taking frames, the buffer is
trimmed back if it holds more than 30 ms plus a 30 ms margin (3 ticks of 10 ms) plus what the
writer owes for this wake.

**Why.** Without a trim, a source whose clock runs slightly fast drifted up to the 200 ms cap and
never recovered. The first trim fired on audio the writer owed after waking late, which dropped
samples. Counting owed audio fixed that. The writer actually wakes about every 15.6 ms (measured:
mean 15.60 ms, p99 16.24 ms), the default Windows timer, so it writes one or two 10 ms ticks per
wake. The margin covers the part-tick not yet due (up to 1 tick) and a packet arriving early
(about 1 tick); 2 ticks would leave 10 ms of headroom, 3 ticks leave 20 ms.

**Cost.** One slot can lead the others by at most about 60 ms. The margin has not yet been checked
against real process-loopback packet sizes with a real game, voice-chat app and Bluetooth
microphone.

### Allowed apps are captured by their root processes, with their trees

**Decision.** The game is captured with Windows process loopback including its whole process
tree. An allowed app is captured the same way, in include mode, on each of its *root* processes:
among the running processes whose exe file name matches the app (ignoring case), a root is one
with no ancestor (followed through processes of any name, guarding against reused parent ids
by creation time, and against cycles) that is itself a capturable process of the same app. A
multi-process app is one capture; two separately started instances are two captures mixed into
the app's one slot; children of a root are captured whatever their exe name. No sound is
captured twice: a process inside the game's tree is never an app root; an ancestor of the game
(a launcher that started it) is never an app root; a root of one allowed app inside the tree of
another allowed app's root is dropped, so its sound lands in the outer app's slot only. The
choice is a pure function (`sources::app_roots`) over a Toolhelp process list, re-run every 2 s,
so roots that appear are attached and children of an existing root need nothing. The exclude
mode of process loopback is never used.

**Why.** Windows process loopback has exactly two modes: a process with its whole tree, or all
system audio *except* that tree. There is no "this process without its children". The previous
decision ("each process of an allowed app on its own, without its children") was implemented
with `include_tree = false`, which selects the exclude mode: each allowed-app track recorded
every other program on the machine instead of the app. The owner's first real-game test found
it: the voice-chat track carried an unallowed music player's sound, two app tracks shared
content, and the mix doubled sounds. The aim of the earlier decision (never record a sound
twice, never pull the game into a launcher's track) is kept by the root rule. A live test
(`audio::isolation_tests`, ignored) plays two tones from two helper processes and checks that
capturing one hears its tone and not the other, through the app path and the game path; with
the exclude mode it fails.

**Cost.** Sound an allowed app plays through a process it did not start (for example a separate
service) is not captured. Sound played by an allowed launcher's own process that started the game
is not captured. A ticked app started by another ticked app is recorded in the other app's
track. The list of apps in Settings leaves out Overworld's own process tree, the current game and
programs in the Windows folder (the shell's tree holds nearly every program).

### The application list shows every app with an audio session

**Decision.** Settings lists the apps behind audio sessions in the Active or Inactive state (not
Expired) on every active render endpoint, de-duplicated by exe, playing apps (peak meter above
zero, or Active where no meter can be read) first. A session of a windowless child process is
shown as its nearest windowed ancestor outside the Windows folder (ticking that app captures the
child through its root's tree). The list refreshes every 3 s while Settings is open and when the
window gains focus. Allowed apps without a session stay listed and ticked. Typing a name remains.

**Why.** The first list showed only sessions in the Active state and was loaded once when Settings
opened, so a paused player, or one started after Settings opened, was missing and had to be typed.

**Cost.** One session enumeration and one process list every 3 s while Settings is open.

### The audio pipe is restricted to the current user

**Decision.** The named pipe is created with a protected access list that grants access only to
SYSTEM and the current user, and it rejects remote clients.

**Why.** The default access list allowed Everyone and Anonymous to read the pipe. That stream
contains the microphone.

**Cost.** None found.

### One source failing does not stop the others; stopping is bounded

**Decision.** If a source fails to start or dies (microphone unplugged, capture refused), it is
dropped and named in a "missing" list, and retried on the next 2 s scan. The others continue. An
allowed app that is simply not running counts as absent, not missing. Stopping a capture asks every
source to stop, then waits at most a shared 500 ms budget for all of them; a thread stuck in
Windows audio activation is detached and finishes on its own without streaming. A capture stop
that arrives while sources are being removed ends that wait at once.

**Why.** A clip should still save when one source goes away. The stop budget exists because the
audio library's activation call has no timeout. Measured: stop with every source stuck for 3 s
returned in under 1 s.

**Cost.** A stuck activation leaves a thread running briefly after stop (it does not stream).

---

## Platform: Windows 11 and Windows 10

### Windows 11 gets the full experience; Windows 10 gets monitor capture and whole-system audio

**Decision.** The app reads the Windows build number at startup. Build 22000 or later gets window
capture (`gfxcapture`) and per-process audio. Earlier builds (Windows 10, version 2004 or later)
get monitor capture (`ddagrab`) and whole-system loopback audio plus the microphone. On those
machines the allowed-apps setting is disabled and Settings says clips include all system sound. A
settings-file field (`forceLegacyCapture`) forces the Windows 10 path; it takes effect at the next
app start, because the capture mode is fixed when the recorder is created. If the build cannot be
read, the Windows 10 path is used.

**Why.** Hiding the yellow capture border and per-process audio loopback both need build 20348
(Microsoft documentation, ffmpeg research 8). Build 20348 is Windows Server 2022; the first
consumer release at or above it is Windows 11 (build 22000). In monitor mode, recording pauses
while the game is not the foreground window, so other windows on that monitor are never recorded.

**Cost.** Windows 10 behaviour is untested. Windows Server 2022 (build 20348) gets the Windows 10
path even though it supports the features. Whether the yellow border actually disappears for an
unpackaged app like this one is unverified; ffmpeg's `display_border` option is off by default and
the app does not set it, but Microsoft documents a consent step that needs a packaged-app
capability. No consent prompt blocked capture in the end-to-end test.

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
alive. When the current target's exe becomes ignored, the game stays current only if another
non-ignored process of it has a window; a windowless helper does not keep it, so ignoring the
program takes effect at the next poll.

**Why.** The design says recording stays with a game until it exits. Earlier code ended the game
on any poll where its window was missing, which would end recording during loading screens or
window re-creation. Windows reports some invisible system windows as visible but cloaked; without
the cloak check they were listed as candidate windows.

**Cost.** The recorder must cope with a target whose window is temporarily gone. Consumers of
detection events must also tolerate a stop or target change without a prior start, because a
callback that panics is caught and the watcher carries on. When a game window closes, the video
ffmpeg exits by itself about 0.8 s before the next poll reports the stop, which logs one harmless
warning per game exit.

### Ignored executables accept names, and the current program can be ignored in one click

**Decision.** Ignored executables and allowed apps are stored as lowercase file names: a full path is
reduced to its file name, `.exe` is appended when missing, duplicates are removed and blank entries
skipped. An entry that cannot be a file name is rejected with an error the Settings view shows next
to the field. The header offers **Don't record this** (with a confirmation) while a game is
detected; it calls `ignore_current_game`, which adds the current capture target's exe file name.

**Why.** Entries not ending in `.exe` were silently dropped, so typing a program's name did nothing.
In the owner's first real-game test a crosshair overlay utility installed through Steam was detected
as a game and could not be ignored.

**Cost.** A name with another extension gets `.exe` appended too (`notes.txt` becomes
`notes.txt.exe`, which matches nothing).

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

**Cost.** The exe file name of a manually added game is sent to Steam's store search; the README's
privacy section says so. Steam's older image paths may return 404 for newer games that use hashed
asset paths; this needs checking on a few recent games.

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
again. A cached theme is used before going to the network.

**Why.** Caching a degraded theme after a brief network problem would make it permanent. Files are
checked by content, not extension, because a captive portal can return HTML with a `.jpg` name.

**Cost.** A game whose artwork server is persistently failing is retried every time it is seen.

---

## Library and settings

### Settings survive damage and upgrades

**Decision.** Settings are stored as JSON and written to a temporary file then renamed into place.
On load, a missing file gives defaults silently. A read that fails (locked by another program,
access denied) is tried 5 times, 200 ms apart; if it still fails, the file is left untouched, the
error is logged and shown in a notification, and that run uses the defaults. A file that was read
but does not parse (including invalid UTF-8) is moved to `settings.json.bad` (or copied there if
it cannot be moved) before defaults are used. Every settings structure has a container-level serde default, so
a file missing fields (for example one written by an older version) loads with those fields at
their defaults. Every read-modify-write of the settings is serialised in the app shell.

**Why.** An auto-updating public app must not reset users' settings when a field is added. Keeping
the bad file means a later save cannot destroy the user's only copy. The temporary file has a fixed
name, so two saves at once could collide; serialising them prevents that.

**Cost.** If the file stays locked for the whole second, that run shows setup again with the
defaults, and finishing setup or changing a setting then would save over the file. The
notification asks the user to restart instead. Values in a file that parses are not range-checked
on load.

### Clip file names are sanitised; clashes get " (2)"

**Decision.** Game folder and clip names have characters Windows forbids and control characters
replaced with spaces, whitespace collapsed, leading and trailing spaces and dots removed, a `_`
added after reserved device names (`CON`, `NUL.txt` becomes `NUL_.txt`), and are cut to 120
characters. Non-ASCII letters and symbols such as `™` are kept. A name clash appends " (2)",
" (3)" and so on. The clip path is `<clips folder>\<Game>\<Game> YYYY-MM-DD HH-mm-ss.mp4`. A save
writes to a uniquely named temporary file in the game folder, then picks the final name under a
process-wide lock and renames.

**Why.** Game names often contain `:` or `™`, and saving must never fail on a name. Unicode output
paths were verified with the pinned FFmpeg build. Two overlapping saves must not land on the same name.

**Cost.** None found. Paths over 260 characters work: a 411-character clip path saved, played and
probed correctly with the pinned FFmpeg build.

### Library rescan matching rules

**Decision.** The clips folder is rescanned at startup and when the window gains focus. If the
folder cannot be read, the rescan fails and changes nothing. A row is dropped only if its file is
under the clips folder, was not in the listing, and the file system confirms it does not exist; an
error counts as present. Deletes are conditional on the row's path not having changed since the
rescan began. New `.mp4` files directly inside a first-level game folder are added without tags. A
folder is matched to a known game when the folder name equals the game's name, or equals the
sanitised game name, ignoring case; an exact match wins. Otherwise the game id is
`folder:<lowercased name>`. If a rescan adds a just-saved clip before the save flow does, the save
flow fills in that row's game, tracks, duration and thumbnail instead of failing. The recorder's
temporary files (`.overworld-clip-<pid>-<n>.tmp.mp4`, `.overworld-remix-<pid>-<n>.tmp.mp4`) are
never added, and ones left in the clips folder's game folders by an earlier run are deleted at
start-up, before the first rescan. A new file whose first audio track is titled `Mix` (an Overworld
clip) gets its source track titles as tracks, all in the mix; other files get none. Each `ffmpeg
-i` of a new file is killed after 10 s and the file then counts as unreadable.

**Why.** An unplugged drive must not empty the library. Game folders are created from sanitised
names, so a folder named `Game Subtitle` must match the game `Game: Subtitle`. A row added by a
rescan has no track list, which the per-clip mix needs.

**Cost.** Thumbnails of rows removed by a rescan are left behind. Paths are stored as text, so a
path with unpaired UTF-16 surrogates (very rare) would be stored lossily.

### Delete goes to the Recycle Bin; renames move the file first

**Decision.** Delete sends the file to the Recycle Bin, then removes the row (the UI says the file
goes to the Recycle Bin "if the drive has one": network shares and some removable drives have
none). Delete, rename and mix changes are refused as busy while the clips folder is being moved.
The thumbnail is removed only after the database change commits. If the file's existence cannot be determined,
nothing changes. Rename renames the file first, then the row; if the file rename fails the row is
unchanged. Changing the mix calls ffmpeg first and updates the rows only if it succeeds.

**Why.** The database must never point at a file that is not there, and a failure must never lose
a clip.

**Cost.** None found.

### Moving the clips folder: file by file, with repair records

**Decision.** When the user changes the clips folder and chooses to move the clips, the move works
like this:

1. **Checks first.** Only first-level folders that contain an `.mp4` are moved; other folders are
   left alone. Nothing moves if any destination file already exists, or if one folder is inside
   the other. The recorder's temporary files are not moved.
2. **A marker.** Before the first file moves, a small "move in progress" file
   (`move-in-progress.json`, naming the old and new folders) is written to the app data folder.
3. **One file at a time.** Each file is renamed (or copied then deleted, across drives), and its
   library row is pointed at the new path straight away. A failed repoint is retried 3 times,
   100 ms apart.
4. **Rollback.** If anything fails, the files already moved are moved back, newest first, and
   their rows are pointed back. If everything goes back, nothing has changed. If some file cannot
   go back, it stays where it is with its row pointing at it, the clips folder becomes the new
   folder, and the message says that some clips are in each folder.
5. **Repair records.** If a row cannot be pointed at its file even after retries (the database
   and the file system failed together), or a copied file cannot be removed from either place,
   that file is written to `pending-repoints.json` in the app data folder. These records are
   applied at start-up and before every rescan and every folder change. While any record is still
   outstanding, rescans and folder changes are refused with a message that names up to five of the
   files and says what is wrong with each. That way a rescan can never delete the row (losing its
   name and tags) or add the file again as a new clip.
6. **Crash repair.** If the app stops mid-move, the marker is still there at the next start. The
   repair then points each row whose file is missing at the same relative path in the other
   folder, if a file is there and no other row holds it, and removes the marker. A marker that
   names neither the current folder nor the folder being moved is ignored and removed.
7. **Emptied folders** are removed only if they are empty, so a clip saved into the old folder
   during the move survives.
8. **Saves during a move.** A journal records where each moved file went. A save that finishes
   during a move looks up where its file is now and adds its row there, under the same lock the
   move uses for each repoint. Rescans do not run during a move.
9. **Deleting a stuck clip** sends the file named in its repair record to the Recycle Bin, never
   a file that another row holds.
10. **Read-only files.** Deleting the source after a cross-drive copy clears the read-only
    attribute if that is what blocks it (a fallback for file systems where Rust's delete does not
    ignore it; on NTFS it already does).

A move is refused while another is running, and the settings lock is held only for the final
settings change, so a hotkey save or a settings change is never blocked by a long copy.

**Why.** The first version moved whole folders and repointed the library afterwards; review found
that a failure part-way could leave files moved but rows pointing at the old folder, and the next
rescan would delete those rows, losing names and tags. Each fix round closed one hole and review
found the next: a row stuck on the wrong path, a second move while a repair was outstanding, an
unreadable repair file treated as empty, a crash mid-move, a file left in both places, and a
read-only file left behind. It took four fix rounds.

**Cost / accepted risks.**
- One stuck record that keeps failing postpones every rescan until it succeeds or its file
  disappears. The message names the files, and the user can delete a stray copy by hand.
- Crash repair matches by relative path only. After a crash, a file with the same relative path
  in the other folder could be taken for the missing clip.
- A crash after a copy finished but before the source was deleted leaves an untracked copy in the
  new folder; the next move then reports that a file already exists.
- A crash after the repoints but before the settings change leaves the setting on the old folder;
  nothing is lost.
- A damaged marker file is set aside and treated as absent, so crash repair is lost in that case.
  Writes are atomic, so this should be rare.
- The old clips folder stays readable by the app's webview until restart (see "Capabilities and
  asset scope").

---

## The engine: detection, theming and recording together

### Event ordering rules

**Decision.** The engine joins detection, theming and the recorder, and has no Tauri dependency
(the window and tray are behind a small interface, so the wiring is unit-tested with fakes).

- `GameStarted` sets the current game, reads the settings now, starts the recorder, then asks for
  the theme. A start while another game is current replaces it, with a warning in the log.
- `TargetChanged` retargets the recorder; without a current game it does nothing.
- `GameStopped` stops the recorder, clears the game and shows the default theme; without a current
  game it does nothing.
- A failed start shows as `Failed { "Recording could not start: …" }` until the next start or
  stop.
- Start and stop decisions are serialised by one lock, so a stop that races the end of a
  background encoder re-probe cannot leave a recording running with no game.
- A game that is already running (or starts) before the recorder is ready is remembered, and is
  recorded as soon as the recorder becomes ready, without the game having to restart. On a first
  launch the encoder has to be chosen first, which can take up to about 100 s; later launches use
  the cached choice.
- After the engine has shut down, no late recording start can happen.

**Why.** Detection events can come in any order, and a status must never claim a recording that
is not happening. A user who starts the app while a game is already running expects that game to
be recorded.

**Cost.** None found.

### Themes are serialised per game and never overwrite a newer one

**Decision.** Each theme fetch runs on its own thread, under one lock per game, and a second
sighting of the same game does not queue another fetch. A result is shown only if its game is
still current; the check and the emit happen under the same lock that `GameStopped` uses to show
the default theme. When a new game replaces a different current game, the default theme is shown at
once, before the new game's theme arrives. The library's request for the current game's theme goes
through the same per-game lock.

**Why.** A slow fetch for a game that has already exited must not repaint the window with that
game's colours. Two fetches of the same game at once would share temporary file names.

**Cost.** The per-game locks are never pruned (a few bytes per game seen).

### No encoder: a re-probe at the next game start

**Decision.** If no encoder works at start-up, the status is "No working video encoder" (there is
no silent CPU fallback at start-up; for a hardware encoder that passes the probe but fails while
recording, see "A hardware encoder that fails while recording falls back to the CPU encoder
once"). Each later game start then runs at most one new probe, on its own thread.
If it finds an encoder, the recorder is created and the game that is current at that moment is
recorded, at its latest target.

**Why.** A driver update or a fixed install should not need an app restart, and the watcher thread
must not wait up to 100 s for a probe.

**Cost.** None found. (A game seen while the first probe at start-up is still running is covered
by the "already running" rule above.)

### Nothing is recorded before setup is complete

**Decision.** The engine starts no recording while first-run setup is incomplete. A game seen
before then is remembered, and its recording starts when setup completes. A save before setup
says "Finish setup first". With a game running but recording off, a save says why
("Recording is off: No working video encoder", or the failed start's message) instead of "No game
is being recorded". When the status turns Failed, one "Recording stopped" notification gives the
reason; it is not repeated while the status stays Failed.

**Why.** Before setup there is no clips folder, so a recording could not be saved, and a save used
to fail with "the clips folder  is not available" (an empty path). Users should learn that
recording stopped when it happens, not when a save fails.

**Cost.** None found.

### The log file

**Decision.** The app writes `overworld.log` in its data folder
(`%LOCALAPPDATA%\app.overworld.clipper` normally). At 1 MiB it is renamed to `overworld.log.1`
(replacing an older one), so it never takes much more than 2 MiB. Each line has a time and a level.
It records start-up (version, Windows build, data folder), the FFmpeg in use (version, standard or own, path), the encoder
chosen and each rejected encoder with its reason, game starts, stops and target changes, recorder
status changes and failures, ffmpeg exits with their last 6 error lines, audio failures, the
window-to-monitor fallback, hotkey registration, and library and folder-move problems. It never
records file contents; the only paths are app-owned or user-chosen ones. A failed write never
breaks the app, and logging resumes when the file can be opened again.

**Why.** No game was available during development, and AMD and Intel paths are untested. The log
is how field reports will be diagnosed.

**Cost.** The log contains folder paths (which may include the Windows user name) and game names.
The README asks users to look through it before sharing.

---

## UI and app shell

### Commands never run on the main thread

**Decision.** All Tauri commands are `async`. Anything that can block (file work, ffmpeg, the
folder picker) runs on a blocking worker thread. The folder picker uses the dialog plugin's
callback form, parented to the main window. The encoder probe and the first library rescan run on
a start-up thread, so the window appears at once.

**Why.** A synchronous command that opened a dialog could deadlock the main thread, and the probe
can take up to about 100 s.

**Cost.** None found.

### Hotkey rule, numpad names and the "already in use" guarantee

**Decision.** A save hotkey must include Ctrl, Alt, Shift or the Windows key, unless the key is a
function key F1–F24. The backend parser accepts exactly what the UI's hotkey field produces: the
`Super+` prefix for the Windows key, browser key names such as `ArrowUp` and `PageDown`, letters
and digits by physical key, US punctuation, and numpad keys by their own names (`Numpad0`–`Numpad9`,
`NumpadAdd`, `NumpadSubtract`, `NumpadMultiply`, `NumpadDivide`, `NumpadDecimal`), so
Ctrl+Numpad1 is not Ctrl+1. When the hotkey changes, the new one is registered first and the old
one released only after that. If the new one is taken, nothing is saved and the old one stays
registered and stays in the settings file. If saving fails after registering, the old one is
registered again. A hotkey or tray press while a save is running is ignored.

**Why.** A bare letter or Space registered as a global hotkey would hijack typing in every
application. The user must never end up with no working hotkey, or with a file that names a
hotkey that is not registered.

**Cost.** `NumpadEnter` and `NumpadEqual` fall back to the main Enter and = keys.

### Default hotkey: Ctrl+Shift+F8

**Decision.** The default save hotkey is Ctrl+Shift+F8. It was Alt+F10.

**Why.** In a smoke run on the development machine, Alt+F10 failed to register because it was
already in use. Alt+F10 is the save key of NVIDIA's overlay (instant replay), and Alt+F9 its record
key; AMD's software uses Ctrl+Shift+S and Ctrl+Shift+E. A default that fails on most NVIDIA systems
would be a bad first run.

**Cost.** Any default can clash with some other program. If it does, the user sees an "already in
use" message in setup or Settings and chooses another.

### `library-changed` event contract

**Decision.** The backend emits `library-changed` after every library change: rename, tags,
delete, mix change, a rescan that changed something, and a clips-folder move. The UI also refreshes
itself after its own successful changes and does not depend solely on the event.

**Why.** Review found the UI relying on events the plan had not promised. Making the backend
contract explicit, and the UI self-sufficient, avoids stale views either way.

**Cost.** Some changes cause two reloads.

### Capabilities and asset scope

**Decision.** The webview gets only three permissions: `core:default`, `dialog:allow-open` (the
"Add game" exe picker) and `shell:allow-open` (the ffmpeg source link on the About page). Shell
open is limited to `https://` links. Notifications, the global shortcut, autostart, the folder
picker and the updater are used from Rust only. The asset protocol (how the webview reads
thumbnails, artwork and clips) allows the app's `thumbs` and `theme-cache` folders statically, and
the clips folder at run time, at start-up and whenever it changes. The content security policy
allows scripts and styles from the app only (inline styles allowed), images and media from the app
and the asset protocol, and connections only to the app's own IPC.

**Why.** Least privilege: the webview cannot reach the network or files outside these folders.

**Cost.** Tauri's scope has no "un-allow", so after a clips-folder move the old folder stays
readable by the webview until the app restarts (and longer if clips are still there, see below). A file the user picks in the exe dialog is also
added to the scope by the dialog plugin; that only happens through an explicit choice.

### Clips in earlier clips folders stay playable

**Decision.** At start-up, and after every rescan and clips-folder move, each distinct folder that
holds library clips is added to the asset scope: the parent of each clip's game folder, if it
exists. The player shows "This clip could not be played" with the file's path when a video fails
to load.

**Why.** After "Don't move" the old clips stay in the library, but after a restart only the
current clips folder was in the scope, so they showed a blank player.

**Cost.** The webview can read those whole folders, not only the clip files in them. A clip saved
directly in a drive root adds nothing (no drive is allowed whole that way), but a clips folder that
is itself a drive root is allowed whole, as before.

### Save feedback is a sound Overworld plays itself

**Decision.** A save plays a sound directly with `PlaySound` (asynchronous, system-sounds volume,
nothing if the sound scheme has none): the Windows "Notification" sound for a saved clip (also
when only adding it to the library failed: the file exists), "Critical Stop" for a failed save.
The setting `saveSound` (default on) turns both off. Toasts carry no sound of their own. The UI
also shows the `clip-save-failed` message at the top of the window until dismissed or the next
save.

**Why.** By default Windows suppresses toasts and their sounds while a full-screen game runs, which
is exactly when the hotkey is pressed. A sound of the toast's plus our own would play twice.

**Cost.** The sounds follow the user's Windows sound scheme, so they may differ between machines
or be absent. Whether they are audible over a game was not checked (owner check).

### `OVERWORLD_DATA_DIR` is a developer switch

**Decision.** If the environment variable `OVERWORLD_DATA_DIR` is set, the app keeps its settings,
library, caches, log, recording buffer and WebView2 profile in that folder, and does not change the
autostart entry. Start-up logs that it is set.

**Why.** Development and test runs, including runs of the installed build, must not touch the
installed app's profile or its autostart entry.

**Cost.** None for users; it is not a setting and is documented as developer-only.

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
  position and paused state. Tauri's asset handler ignores the query when finding the file, so it
  only defeats WebView2's cache.
- **Errors.** Commands can reject with a structured `AppError` or a plain string; the UI normalises
  both into one message. Event subscriptions that fail are handled at once. A failed theme fetch
  never appears as a recording error. Settings keeps load errors for microphones, applications and
  About separate from update errors.

### UI refresh: themed backdrop, own title bar, tokens on top of the theme (2026-12-13)

**Decision.** The interface was restyled without changing what it does:

- **Tokens on top of the theme.** The four theme variables (`--ow-dominant`, `--ow-accent`,
  `--ow-surface`, `--ow-text`) and `--ow-hero` stay the only inputs from Rust. Everything else
  (muted and faint text, hairlines, glass panels, focus ring, shadows, radii, spacing, type
  scale, motion durations) is derived from them in `src/styles/tokens.css`. The four colours are
  registered with `@property`, so a theme change cross-fades (700 ms) instead of jumping.
- **Exceptions to the colour rule.** Status colours that must mean the same thing on every
  theme are fixed: danger red (the close button, delete confirmation), a "playing" green and a
  warning salmon. Game monograms (games without artwork) get a hue from a hash of the game id,
  at a lightness low enough for white initials to meet 4.5:1.
- **Backdrop.** The hero artwork, blurred once, fills the window behind everything, under a
  scrim of the surface colour (74 % at the top to 86 % at the bottom). Two layers swap so the
  artwork also cross-fades. Panels are translucent fills, not `backdrop-filter`, so nothing
  re-blurs while scrolling. Legibility was measured, not assumed: a harness script hides all
  text, captures the background, and compares each text run with the brightest background
  pixels under it, on a very bright and a very dark artwork. Every enabled text run meets WCAG AA.
- **Own title bar.** `decorations: false` with `shadow: true` (which keeps the Windows 11 border,
  rounded corners and edge resize on an undecorated window). The bar is a drag region
  (`data-tauri-drag-region`, double-click maximises) with minimise, maximise/restore and close
  buttons. Close calls the window's `close()`, which raises the same `CloseRequested` event as
  before, so the window still hides to the tray. Only the four window permissions this needs
  were added to the capability.
- **Header, sidebar, views.** A header shows the current game, its status and a **Save clip**
  button that calls the existing `save_clip_now` command (the tray's flow, behind the same
  save-in-progress guard as the hotkey and the tray, so two saves never run at once); an icon sidebar
  replaces the game list; Settings is split into sections with a keyboard-operable tab list; the
  player is a full view with a track mixer; save results appear as in-window toasts.
- **Mix changes keep the player's shape.** The video frame takes its aspect ratio from the
  clip's video metadata (16:9 until it is known; the library does not store dimensions), and
  the last frame is drawn into a canvas before the file is released, so the frame neither
  collapses nor goes black while the mix is rebuilt.
- **Hover preview.** After 450 ms the thumbnail is replaced by a muted video that follows the
  pointer. The video is loaded only then, released when the pointer leaves, and only one exists
  at a time. None with reduced motion, a hidden window, or after a load error.
- **Nothing runs while hidden.** Animations pause, previews stop and the applications list stops
  refreshing while the window is hidden to the tray or minimised; reduced motion turns
  transitions off. WebView2 keeps `document.visibilityState` at "visible" in both cases (seen in
  a smoke run), so Rust emits `main-window-shown` (false on close-to-tray and minimise, true on
  show and restore) and the interface treats it like a hidden document. No event says that the
  app started hidden in the tray (autostart), so the page also asks the window once at start-up
  (`isVisible`, `isMinimized`); a report arriving meanwhile wins, and window focus always counts
  as shown, so a missed event cannot leave the page paused. Transitions, including the theme
  cross-fade, are off while hidden.
- **No dependencies.** No UI library, CSS framework, web font or icon font: system fonts
  (Segoe UI Variable) and inline SVG icons.

**Why.** The owner asked for a modern desktop look. Keeping the theme variables as the only
input keeps the Rust contract and the contrast guarantees of the palette code unchanged; the
title bar makes the themed backdrop reach the top edge.

**Cost.** About 2,500 lines of CSS in seven files and new components. With `decorations: false`
the window loses the native caption, so Windows 11's snap-layout flyout on the maximise button
is not offered (snapping by dragging to the screen edges and Win+arrow keys still works). The
blurred backdrop costs one blurred layer drawn once per theme change. A preview harness
(`preview/`, `vite.preview.config.ts`) renders the real interface with mocked Tauri calls for
screenshots; it is not part of the production bundle.

---

## Licensing and release

### Release shape

**Decision.** An NSIS installer built by Tauri (`bundle.targets: ["nsis"]`, no MSI), installed per
user without administrator rights (`installMode: currentUser`, into `%LOCALAPPDATA%\Overworld`,
with a Start-menu and a desktop shortcut). The only network traffic is artwork lookups and update
checks; no accounts, no telemetry.

**Why.** No administrator rights keeps installation simple.

**Cost.** The installer is about 48 MiB, mostly ffmpeg.

### Unsigned release

**Decision.** The installer is not code-signed. The owner decided not to buy a code-signing
certificate, so the build and the release workflow have no certificate steps or secrets.

**Why.** Owner's decision. A certificate is not needed for the app or for auto-update to work;
update files are verified with the project's own updater key (below).

**Cost.** Windows SmartScreen shows an "unknown publisher" warning on install. Users have to choose
"More info", then "Run anyway". The README explains this. The design's original plan to read a
certificate from the environment when present was dropped.

### Auto-update with the project's own updater key

**Decision.** Auto-update uses Tauri's updater plugin with files hosted as GitHub Releases.

- **Signing key.** Update files are verified with a minisign key pair made with
  `tauri signer generate` (no password). This is separate from code signing. The public key is
  `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`. The private key is kept by the
  maintainer outside the repository, in the user profile's `.tauri` folder as
  `overworld-updater.key`, and is never committed. For releases it goes into the repository
  secret `TAURI_SIGNING_PRIVATE_KEY`. `requireSignedVersion` is on, so a replayed manifest cannot
  pair a new version number with an older signed installer.
- **When.** *Superseded on 2026-12-14 by "Updates: the update button, no silent installs" at the
  end of this file; kept for the record.* One check, 15 s after start-up, in the background. It is skipped while a game is being
  recorded (`Buffering` or `Paused`; the gate is `updater::should_check_updates`). A failed recorder
  does not block it, since an update may be the fix. It asks "Install / Later" before installing,
  checks the recording state again after the answer, downloads the update, and checks once more
  right before installing, because a download can take a while and the installer closes the app.
  If a game is being recorded at either later check, the update is postponed (logged as
  `update postponed: a game is being recorded`), the download is dropped, and the update is
  offered again at the next app start. Otherwise the watcher and recorder are stopped, the
  installer runs in passive mode, and the app restarts.
- **Release workflow.** `.github/workflows/release.yml` has two jobs. *Since 2026-12-14 it runs
  only by hand (`workflow_dispatch`), see the end of this file.*
  - `build` (Windows, read-only repository token): checks the tag matches the version in
    `tauri.conf.json`, fetches the pinned ffmpeg, runs `cargo test` and `npm test`, runs
    `tauri build` with the `TAURI_SIGNING_PRIVATE_KEY` secret (which signs the update file),
    writes `latest.json`, and uploads the installer, its `.sig` and `latest.json` as a workflow
    artifact.
  - `release` (write token): runs no project code. It only downloads that artifact and creates
    a draft release with the three files, to be published by hand.

  Actions are pinned by commit.

**Why.** Not updating mid-recording avoids losing a buffer. A draft release gives the maintainer a
last look before users get it. Splitting the jobs keeps the write token away from the job that
runs the project's code and its tests, and keeps the signing secret away from the job that holds
the write token.

**Cost / revisit.** Losing the private key means installed copies can no longer be updated, so it
must be backed up. The workflow has not been run on GitHub. `tauri build` fails without the key,
because updater artifacts are switched on; local builds without the key use `--no-bundle`. The
`latest.json` download URL works only once the draft is published.

### The update endpoint is an empty list until the repository exists

*Superseded on 2026-12-14: the endpoint is now set to the repository's latest release (see
"Updates: the update button, no silent installs" at the end of this file).*

**Decision.** `plugins.updater.endpoints` in `src-tauri/tauri.conf.json` is `[]`. An empty list
means "no update source": no check runs and nothing is reported as an error (one informational log
line, `update checks off: no update endpoint is configured`). To turn updates on, put
`https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json` in that list. That is the
only place to change.

**Why.** The release repository does not exist yet. A literal placeholder string would not work:
the updater plugin parses endpoints as URLs when it reads its configuration, so a non-URL value
would stop the app from starting.

**Cost.** Until the endpoint is set, installed copies never learn about new versions.

### FFmpeg stays a separate executable (licence no longer shipped: superseded 2026-12-14)

**Superseded** by "FFmpeg is downloaded on first start": Overworld no longer distributes FFmpeg, so
it ships neither the binary nor its licence file; About states FFmpeg's licence and links to the
FFmpeg project and the publisher. The original entry follows.

**Decision.** ffmpeg is never linked into the app; it runs as a separate process. The LGPL v3
licence text from the pinned archive is committed as `src-tauri/resources/FFMPEG-LICENSE.txt` (kept
byte-for-byte by `.gitattributes`, since its SHA-256 is pinned), installed as `<install
folder>\resources\FFMPEG-LICENSE.txt`, and shown on the About page with the version reported by the
shipped ffmpeg and a link to the matching source. If the file cannot be read, About still names the
licence and the source. `build.rs` stops the build with a pointer to the fetch script when the
sidecar or the licence file is missing.

**Why.** This keeps the LGPL obligations simple and separate from the app's own licence, which is
not chosen yet.

**Open point.** The LGPL v3 text incorporates the GPL v3 by reference, and the archive ships only
the LGPL text; whether to also ship the GPL v3 text is for the legal check below.

---

## Known limitations and unverified areas

These are stated plainly so that users and contributors are not surprised.

- **Nothing has been tested with a real game.** All testing so far is automated: unit tests, live
  tests against the pinned FFmpeg build, and an end-to-end test with real window and audio capture of a
  test window. The manual checklist with a real game is still to be run.
- **AMD (AMF) and Intel (QSV) encoding is untested on hardware.** Their ffmpeg arguments are built
  from documentation. The option names parse in the pinned FFmpeg build, but encoding could not be tried
  because the development machine has only an NVIDIA card. The QSV filter chain was never run. An
  AMD test by a volunteer is planned after release; the log records the reasons for any rejection.
- **Windows 10 behaviour is untested.** The Windows 10 path (monitor capture, whole-system audio)
  has no test on a real Windows 10 machine. It can be forced on with `forceLegacyCapture`.
- **HDR games' appearance is untested.** Capture is 8-bit SDR. No HDR display was available.
- **A static or minimised game window stops the video.** Window capture delivers no frames while the
  window content is static or the window is minimised. A clip saved during such a stall ends where
  the picture stopped. When frames resume, the gap is filled with the last frame held.
- **Some allowed-app sound is not captured.** Sound an allowed app plays through a process it did
  not start is not captured, nor sound played by an allowed launcher's own process that started
  the game. A ticked app started by another ticked app lands in the other app's track.
- **Monitor capture records at native size and pauses in the background.** There is no height cap
  in monitor mode (Windows 10, or the window-capture fallback), so a 4K monitor records at 4K. It
  pauses while the game is not in front, and its audio is whole-system.
- **Exclusive fullscreen and anti-cheat.** Some games in exclusive fullscreen or with aggressive
  anti-cheat may not be detectable or capturable, or may swallow the save hotkey.
- **Legacy capture needs a restart.** `forceLegacyCapture` takes effect at the next app start.
- **Microphone effects.** With noise suppression on, the microphone track is 10 ms late against
  the others and a stereo microphone becomes dual mono. Switching suppression during a recording
  repeats or skips 10 ms of the microphone, spliced without a jump.
- **Not checked yet:** whether Windows draws its yellow capture border for this unpackaged app;
  multi-monitor and DPI-scaled displays; real allowed apps through process loopback; whether
  capture of an exited process errors or goes silent; Steam artwork for recent games with hashed
  asset paths.

### Owed before public release

- A run of `docs/manual-checklist.md` with a real game.
- A choice of licence for the app itself.
- A repository for releases; then the updater endpoint in `tauri.conf.json` and the
  `TAURI_SIGNING_PRIVATE_KEY` secret (the key pair exists).
- ~~A legal check on the H.264 and AAC encoders in the FFmpeg binary the installer contained.~~
  Settled differently: FFmpeg is no longer distributed (see "FFmpeg is downloaded on first
  start"); README "Codecs and patents" states which encoders are driven and who provides them.
- Test reports from an AMD card, an Intel GPU and Windows 10.
- A complete third-party notices file: `THIRD-PARTY-NOTICES.txt` lists only the noise
  suppression crates (nnnoiseless and its dependencies); the app's other Rust and npm
  dependencies are not listed yet.

The step-by-step list is `docs/release-checklist.md`.

---

## Points settled after review of the sources

These were places where the design, the plan and the code disagreed. The project lead settled them
as follows; the design and plan text were corrected to match where noted.

- **Buffer on a change of target window.** The buffer is kept whenever only the video process
  restarts: a size change, a move to another window of the same game, a pause and resume in monitor
  mode, or a video crash. Clips that span such a restart play correctly, so there is no reason to
  throw the buffer away. The buffer is cleared only when the audio process restarts, when the game's
  process changes in per-process audio mode, or when the game exits.
- **Changing the microphone device mid-game.** The new device is swapped into the existing
  Microphone slot within two seconds, with no restart and no loss of buffer. Only a change to the
  slot layout (adding or removing the microphone, or changing the list of applications) restarts
  the buffer. The Settings hint text says so.
- **Windows 10 threshold.** Builds below 22000 take the Windows 10 path. Windows Server 2022
  (build 20348) therefore also takes that path; servers are not a target.
- **Height cap.** The 1440-line cap applies to window capture only. Monitor capture records at the
  monitor's native size.
- **Store search fallback.** There is no "first result" fallback; only an exact name match is used.
- **Default hotkey.** Ctrl+Shift+F8, not the plan's Alt+F10 (see "Default hotkey").
- **No encoder.** The status is "No working video encoder"; there is no silent CPU fallback when
  every probe failed.
- **Code signing.** None. The design's "read a certificate when present" was dropped by the owner's
  decision to ship unsigned.
- **Update endpoint placeholder.** An empty `endpoints` list, not a placeholder string.

---

## Owner test 2 (2026-12-13): theme lock, own sounds, in-game card, artwork icons

Requested by the owner after testing the refreshed UI, plus three later requests in the same
round (tag filter, player background click).

- **Theme lock.** "A game is running" means the recorder reports a game (buffering or paused)
  or the engine's live theme is a game's (the engine emits a game's theme only while that game
  is current, so this also covers a detected game that is not recorded: setup unfinished, no
  encoder, a failed start). While so, the window shows that game's theme: the live theme when
  it is that game's, else `getTheme(game)` (cache, else the engine's fetch); if that takes
  longer than 400 ms the default theme stands in, so another game's theme never stays on. The
  rail keeps filtering the library. With no game running the rail's game sets the theme, else
  the live (default) theme. Done in the UI only; no command or event changed.
- **Own save sounds.** Synthesised in `chime.rs` (no recorded or third-party audio):
  saved = E6 then B6 85 ms later (1318.5 and 1975.5 Hz), a sine with quiet 2nd and 3rd
  partials, 6 ms raised-cosine attack, exponential decay (τ 140 ms), 60 ms fade to zero,
  0.55 s, peak −9 dBFS; failed = A4 then E4, 0.42 s, peak −10 dBFS. 48 kHz 16-bit mono WAVs
  are committed (`src-tauri/sounds/`), embedded with `include_bytes!` and played with
  `PlaySound(SND_MEMORY | SND_ASYNC | SND_NODEFAULT | SND_SYSTEM)`, which returns at once
  (the save path never waits) and uses the system-sounds volume as before. Both Windows sound
  events (Notification, Critical Stop) were replaced, since both were Windows defaults.
- **In-game card.** A second Tauri window (`notice`, page `notice.html`, plain TypeScript
  without React: about 6 kB of script and 6 kB of CSS), created hidden at startup and reused.
  Built transparent, undecorated, shadowless, always on top, skip-taskbar, not focusable
  (`WS_EX_NOACTIVATE`), content-protected (`WDA_EXCLUDEFROMCAPTURE`, so it is never in a clip,
  also with monitor capture) and click-through (`set_ignore_cursor_events`); we add
  `WS_EX_TOOLWINDOW` (not in Alt-Tab) and show it with `SetWindowPos(HWND_TOPMOST, …,
  SWP_NOACTIVATE | SWP_SHOWWINDOW)` on the main thread, never `show()` (which activates).
  Position: top left of the work area of the monitor holding the game's window (from
  `MonitorFromWindow` on the capture target's handle; primary monitor as fallback) plus a
  20 px margin, all scaled by that monitor's DPI; set twice so a DPI change on the move does not
  leave it resized. The game is never touched: its window handle is only used to ask which
  monitor it is on. Hidden 4.3 s after the last notice (3.6 s shown + exit animation); a newer
  notice re-times it (generation counter). While hidden the page has no card, no animation and
  no timer. Theme: the live theme when it is the clipped game's (what the main window shows),
  else its cached theme, else the default; never a fetch on the save path. The window's
  capability (`capabilities/notice.json`) grants only `core:event:allow-listen`/`unlisten`/
  `allow-emit` (for its two confirmations below).
  New setting `ingameNotification` (default on; absent in older files = on). Route: card when
  the setting is on, a game is current, the card is usable and no exclusive full-screen app
  runs; then no Windows toast for that save. Otherwise the toast as before. A save whose file
  was written but not added to the library shows "Clip saved" with a short note on the card.
- **In-game card, fix round 1 (after review).**
  - *The toast is left out only when the card really shows.* The page emits `notice-ready`
    once its listener is registered (reset on every page load, e.g. after a renderer crash),
    and `notice-shown` with the notice id once the card is in place. `notice::show` waits up
    to 700 ms for that confirmation (on the save thread; never on the main thread, where the
    confirmation arrives) and only then shows the window; otherwise the save gets the toast.
    On every failure after a notice has started (emit failed, no confirmation in time, show
    not posted) the window is hidden if that notice is still the latest (an earlier card's
    hide timer skips once a newer notice exists, so it would otherwise stay up), and the
    notice is abandoned: a late confirmation finds nobody waiting and shows nothing
    (fix round 2).
  - *Exclusive full screen:* `SHQueryUserNotificationState() == QUNS_RUNNING_D3D_FULL_SCREEN`
    routes to the toast (Windows queues it), so no window of ours is put over such a game.
    *(Reversed on 2026-12-14: see "The in-game card over full-screen games".)*
  - *Capture exclusion is required:* after creation the window's display affinity is read
    back; unless it is `WDA_EXCLUDEFROMCAPTURE` (Windows 10 before 2004) the card is never
    used, so it cannot end up in a clip.
  - *Layered window:* click-through makes tao add `WS_EX_LAYERED` without layered attributes.
    On the real desktop (Windows 11 build 26300) the card rendered with transparent corners
    even so; we now also call `SetLayeredWindowAttributes(255, LWA_ALPHA)` as the Win32 docs
    require, and re-checked: still rendered, corners still transparent, clicks still pass.
  - The hide timer checks "still the latest notice" again inside the main-thread closure; a
    failed timer thread is logged. `WS_EX_TOPMOST` is no longer set through
    `SetWindowLongPtrW` (no effect there; `SetWindowPos(HWND_TOPMOST)` does it). The tool-window
    styles are re-applied before each show, and the module documents that no tao setter that
    changes styles may be called on the window after creation.
  - A save that fails because the detected game was not being recorded says "This game is not
    being recorded yet." on the card (not "No game is being recorded").
  - Memory: the hidden window costs no processor time, but its WebView2 process stays
    resident (tens of MB) from startup.
- **Theme hand-over between games.** When one game hands straight over to another, the
  default theme stands in after 400 ms if the new game's theme has not arrived (previously the
  first game's theme could stay until it did).
- **`OVERWORLD_NO_DETECTION` in release builds.** Kept (it is how a test run is made safe),
  but no longer quiet: logged as a warning, and the header shows "Detection off (developer
  switch)" instead of "Idle" No "Recording stopped" notification is raised for it
  (nothing stopped).
- **Left as is, for the owner to know (review M6).** In the Library's tag filter a comma is
  now typed like any other character (it used to add a tag; tags are picked or entered with
  Enter there). Users with the Windows "No Sounds" scheme used to get a silent save (the old
  sounds were Windows sound events); our own chime is not a sound event, so they now hear it,
  at the system-sounds volume (the setting "Play a sound…" turns it off).
- **Artwork icons.** The sidebar tiles and the clip card badge show the game's cover from its
  cached theme (else its hero), `object-fit: cover`; the monogram stays as fallback (no
  artwork, or the image fails to load). Read through the existing `getTheme(gameId)`, which for
  a game that is not running only reads the theme cache (no network); one request per game,
  shared by all its icons, asked again on rail reloads while still missing. The images live in
  `theme-cache`, already in the asset scope (`allow_asset_dir` at startup and in
  `assetProtocol.scope`) and allowed by the CSP (`img-src asset: http://asset.localhost`).
- **Tag filter acts at once.** In the Library's filter field a picked suggestion (an input
  event that is not typing, pasting or deleting and whose value equals a known tag; Chromium
  reports a datalist pick as `insertReplacementText`) is added at once; typed text filters live
  (clips with a tag containing it); Enter adds the known tag the text names exactly, or the
  only one containing it, and otherwise does nothing. Clip tag editing is unchanged.
- **Player background click.** A plain primary click whose press and release are both on the
  player's empty background (the dialog, its body grid or the video stage, not the video, the
  frame, the side panels or the heading) closes it. A press starting or ending elsewhere does
  not count; an open delete confirmation is dismissed instead; with a menu open nothing closes.
- **Developer switch `OVERWORLD_NO_DETECTION`.** Skips the encoder choice and the game watcher
  for a test run (logged). Debug builds add `OVERWORLD_DEBUG_NOTICE` to show sample cards.

## Microphone noise suppression, noise gate and microphone test (2026-12-13)

Requested by the owner: noise suppression and a noise gate for the microphone, and a way to
hear oneself in Settings.

### Settings

`audio.micNoiseSuppression`: `"off"` (default) or `"on"`. `audio.micNoiseGate`:
`{ enabled: false, thresholdDb: -45 }` by default; the threshold is clamped to -70..-10 dB when
read (from the file and from the interface), so an older or hand-edited file never fails to load.
Both are missing from older files and take these defaults. Neither changes the slot layout, so
both apply in place during a recording (no restart, no buffer reset).

### Noise suppression: nnnoiseless (RNNoise in pure Rust)

**Decision.** [`nnnoiseless`](https://crates.io/crates/nnnoiseless) 0.5.2, licence
BSD-3-Clause, with default features off (they only add its command-line tool). It is a Rust
port of Xiph's RNNoise with the model compiled in: no C toolchain, no model download, no
network. Its additional dependencies (rustfft, realfft, easyfft, transpose, strength_reduce,
primal-check, array-init, generic_singleton, num-complex, anymap3) are MIT or MIT/Apache-2.0
(a guard test checks that each is listed). The BSD
notice and the MIT notices are in `src-tauri/resources/THIRD-PARTY-NOTICES.txt`, installed
beside `FFMPEG-LICENSE.txt`.

API used: `DenoiseState::new()` and `process_frame(out, in)` on 480 mono samples at 48 kHz,
scaled like 16-bit integers.

**How it is fed.** The microphone is already captured at the pipeline's internal format, 48 kHz
stereo f32, by WASAPI's own conversion (`autoconvert`), whatever the device's own rate and
channels. The writer's tick is 480 frames (10 ms), exactly one RNNoise frame, so the recorder
needs no extra buffering; the microphone test re-cuts its capture packets into 480-frame blocks
(`dsp::Blocks`). The two channels are averaged to mono, denoised, and written to both channels:
with suppression on, a stereo microphone becomes dual mono (a microphone is one voice; a mono
microphone already arrives as two equal channels).

**Costs.** Measured on the development machine (release build, 20 s each,
`suppression_cpu_cost`): 3.8–6.3 ms of CPU per second of noise (0.4–0.6 % of one core; it varies
between runs), 2.1 ms per second of exact digital silence and 2.3 ms for silence after sound, so
a muted microphone does not slow it down through subnormal numbers and no flush-to-zero is
needed. It runs on the audio writer thread. RNNoise delays the microphone by one frame (10 ms,
checked by a test) relative to the other tracks while suppression is on; this is not
compensated (review note M16: fixed, not accumulating, below lip-sync perception; delaying the
other slots by one tick would remove it if ever wanted). Its first frame after a (re)start has
fade-in artefacts.

**Allocation and a small leak (review notes M5, M14).** Switching suppression on (and each
microphone source reset) allocates a denoiser on the writer thread, a one-off well under a
millisecond. nnnoiseless's FFT library keeps its plan and scratch buffers in thread-local storage
that it leaks on purpose (`Box::leak`), so every thread that ever runs RNNoise (each recording
session's writer, each microphone test) leaves probably tens of KB behind. Accepted for now: a
long-lived worker thread for suppression would avoid it.

**What the tests show, honestly.** With synthetic signals only: white noise at -31 dB drops
about 14 dB, low-frequency rumble about 43 dB, pink noise only about 8 dB (RNNoise takes much of
it for voice); a crude voiced signal (a 140 Hz harmonic series with vibrato in 250 ms
"syllables") keeps its level within 0.1 dB, and in a voice-plus-noise mix the pauses drop about
20 dB. These check that the wrapper feeds RNNoise correctly (scale, mono, block size, state),
not how well it works on real rooms and real voices. That is for the owner's ears.

### Noise gate

A gate on interleaved stereo (`audio/dsp.rs`): one RMS level detector for both channels
(exponential, 10 ms time constant), open at the threshold, closed 6 dB below it (hysteresis)
after a 150 ms hold, with a 5 ms linear attack ramp and a 150 ms linear release ramp of the
gain. The gain changes by at most 1/240 per sample, so opening and closing never click. Closed
means silent. A new gate starts open, so switching it on never cuts a word already spoken.
Thresholds are dBFS of the RMS value with a full-scale square wave at 0 dB (a full-scale sine
reads -3 dB); the meter in Settings uses the same measure, so the marker means what it says.

### Order and where it runs

Volume, then suppression, then gate, on the microphone slot only. In the recorder this happens in
the writer: the slot is mixed with its volume exactly as before (`mixer::mix`), then
`MicChain` processes it. With both effects off (and nothing fading out) the chain only notes the
block's last 2 ms (for a later switch) and the samples are bit-identical to before (test
`tick_mixer_with_effects_off_is_bit_identical_to_the_plain_mix`); the game and app slots are
never touched. While an effect is active, input that is not a finite number is treated as silence,
so it cannot poison the gate's detector or RNNoise's state.

Switching suppression changes the microphone's delay by RNNoise's one block, so it takes two
blocks and never jumps (test `toggling_suppression_keeps_the_level_and_makes_no_jumps`). On:
the block's last 2 ms cross-fade back to where the previous block ended, so the dry signal
continues 10 ms late (8 ms are heard twice); the next block cross-fades from that delayed dry
signal to the denoised one, which lines up with it. Off: a block cross-fades from denoised to the
dry signal 10 ms late (lined up); the next block skips 10 ms with a 2 ms cross-fade into the
current signal. Switching the gate off ramps its gain back to 1 before it is removed. When the microphone slot's source
changes (another device, a restarted source) the effects start afresh (a new denoiser, an open
gate). Timing and the track layout are unchanged.

### Microphone test

- Commands `start_mic_test` (resolves with a test id once the microphone and the default output
  are open, or rejects with a message for the user: kind `micTest`) and `stop_mic_test`.
  Events, to the main window only: `mic-level` `{ id, db, peakDb, gateOpen, playback }` every
  40 ms (25 a second), and `mic-test-ended` `{ id, reason: "stopped" | "timeout" | "error",
  message }` once. The ids let the interface ignore a previous test's late events.
- The test opens its own shared-mode capture of the selected microphone (48 kHz stereo f32 with
  Windows' conversion, as the recorder), so a recording's own microphone stream is never
  touched or restarted. It runs the same `MicChain` after the same volume arithmetic, so the
  user hears what is recorded.
- The meter shows the level after volume and suppression and before the gate (what the gate
  compares with its threshold), so the level stays visible while the gate is closed; playback is
  after the gate. Peak: the highest sample peak, held 1 s, then falling 20 dB/s.
- Playback: the default render device, shared mode, polled after each capture wait, on a thread
  registered with MMCSS as "Pro Audio", with no allocation or contended lock per packet. A
  playout cushion (`audio/playout.rs`) sits between the microphone's clock and the output's:
  - at the start and after an underrun it writes at least 10 ms of silence (enough to hold about
    25 ms in all) and fades the audio in over 2 ms;
  - at most 25 ms is kept in the output device; the rest waits in a queue;
  - clock drift moves what is buffered slowly; when its smoothed value (about 200 ms) leaves
    20–40 ms, one whole 10 ms block is repeated or dropped with a 2 ms splice, and a queue above
    40 ms is cut back the same way at once.

  A simulation (microphone clock 0.5 % fast or slow, wake-ups up to 9 ms late, 20 s) shows no
  underrun, no sample step larger than the signal's own (+10 %), and buffering held within
  20–45 ms. A stall longer than the cushion (40 ms in the test) gives one gap and a fresh
  cushion. Latency by design (not measured): about 10 ms capture packet + up to 10 ms
  re-cutting + 10 ms RNNoise (when on) + about 25 ms cushion (20–40 ms) + the output engine and
  device: typically 50–80 ms, under 100 ms.
- Output device: the output is opened through the default render device's interface, so Windows
  moves the stream to a new default device by itself (plugging in a headset that becomes the
  default). If the output still fails, it is opened again (at most once a second); if that fails
  too, the test ends with "The output device was disconnected." (review note M13).
- While the threshold slider is dragged during a test, the interface sends each value with
  `preview_mic_threshold` (not saved; the slider saves on release as before), so "Gate open" or
  "Gate closed" matches the marker (review note M10).
- Debug builds only: `OVERWORLD_MIC_TEST_SILENT=1` makes the test play silence (reported as
  muted), for development runs where the microphone must not be heard from the speakers.
- Settings changes apply live: volume and effects on the next block, another microphone is
  opened on the next round (the processing restarts); "No microphone" stops the test. A change
  made while the test is still opening its devices is applied once it has started, and a stop
  asked for meanwhile drops it (both checked under the session's one lock).
- It stops: on the button; when the Audio section or Settings is left (the component unmounts);
  when the window is hidden or minimised (the interface, and independently the backend's window
  hooks: close to tray, minimise, hide, destroy); on exit; when the microphone or the output
  fails (shown inline); after 2 minutes (said inline); when the main window's page loads (a
  reload or a crashed and restarted page knows of no running test). A start that completes after
  a stop was asked for is stopped at once. Nothing restarts it by itself.
- Not a stop condition (review note M11): a main window that stays visible behind a full-screen
  game. The test keeps running until its 2-minute limit; the owner hears it, but in Process mode
  it is not recorded.
- Errors are shown inline in the Audio section: no microphone chosen, a device in exclusive use
  by another program, a microphone that is not connected, no output device, a device that
  disappears during the test.

### Can the played-back sound land in a clip?

Every capture source that could record Overworld's sound takes a guard
(`audio/monitor_mute.rs`) before its loopback opens and holds it until the loopback has closed.
Taking the guard waits until a running test has seen it, emptied its output device's buffer
(stop, reset, start) and switched to silence; only then does the loopback open. A stuck test
delays the capture by at most 250 ms. A test registers with the board only after its devices
have opened (before that it has written nothing), so a device open that hangs never makes a
capture wait. While any guard is held the test plays silence, keeps
metering, and says so ("Playback is muted while a recording could capture it …"). The decision
comes from the sources actually opened, not from the settings, so it always matches the mode the
recorder was built with.

- **Game track (Process mode):** the process-loopback capture of the game's process tree. It
  takes the guard only if that tree contains Overworld, which does not normally happen.
- **System-sound track (System mode, Windows 10 or `forceLegacyCapture`):** the default output's
  loopback always takes the guard, so the test's sound normally does not reach it. The guard
  waits at most 250 ms for the test to acknowledge: if the test's thread stalls for longer than
  that, the loopback opens anyway and up to about 25 ms of the test's sound (what was already
  queued in the output buffer) can reach the System track before the test mutes.
- **Allowed-app tracks:** a process tree contains Overworld when its root is Overworld itself or
  one of its ancestors: the shell that started it from the Start menu or autostart, or a
  launcher it was started from. Such an app (if switched on) takes the guard while it is
  captured. Overworld's ancestors are looked up once per run.
- **Microphone track:** played through loudspeakers, the sound reaches the microphone
  acoustically and is recorded like any room sound (and can feed back). The interface says "Use
  headphones to avoid feedback." while testing.

### Unverified

Nothing here has been heard: suppression quality, gate feel, the test's latency, crackle and the
absence of clicks were checked with synthetic signals, simulations and arithmetic only. The real
microphone and output were opened by an ignored test that plays silence
(`real_devices_open_and_stop_with_silent_playback`). In fix round 1 a debug build was run with a
temporary data folder, detection off and `OVERWORLD_MIC_TEST_SILENT=1` (so nothing was played
aloud), driven over WebView2's DevTools protocol: `mic-level` arrived at 25 a second in the real
page, the meter and the muted note showed, the test stopped on leaving the section, on a page
reload, on minimising and on closing to the tray (each confirmed by the log), and a microphone
that is not connected showed "The microphone is not connected." inline. MMCSS registration did not
log a failure. The owner's checks are in `docs/manual-checklist.md` (M1–M10).

## Clip editor: backend (2026-12-14)

The design is `docs/superpowers/specs/2026-12-14-clip-editor-design.md`; its contract (commands,
payloads, event) is implemented unchanged. Code: `src-tauri/src/editor/` (`model`, `probe`,
`media`, `draft`, `graph`, `run`, `progress`, `export`, and `Editor` in `mod.rs`); the app wiring
is in `app.rs` (`editor_*` functions) and `commands.rs`.

### Edit model

- Validation **clamps** speed (0.25–4), zoom scale (1–4) and gain (-60..+12 dB) into range,
  clamps keyframe centres so the view stays in the frame, sorts keyframes and completes missing
  audio entries (included, 0 dB). It **rejects** what cannot be meant: segments shorter than
  0.1 s, overlapping or unsorted segments, times past the clip's end by more than 0.05 s,
  non-finite numbers, unknown or duplicate tracks, more than 1000 segments or keyframes, a wrong
  version or clip id.
- **Two keyframes at the same time:** the later one in the array applies from that time (the
  earlier one only ends the interpolation into it). The design is silent; this matches the cut
  rule (a boundary belongs to the later segment). Stated in the shared vectors
  (`editor/testdata/edit-vectors.json`, "about"); vector `zoom` #7 tests it, and the frontend
  must follow it.

### Preview media (`editor_open`)

- **Per track a FLAC file, not a stream copy to `.m4a`** (a deliberate deviation from the first
  plan): both the FLAC and the peaks go through `aresample=async=1:first_pts=0`, so the preview
  audio starts at clip time 0 exactly like the export's tracks, whatever edit list or start
  offset the MP4 has and whether or not the browser honours it. FLAC at compression level 0 is
  as quick to write as a copy for these lengths and WebView2 plays it in `<audio>`.
- One decode per track writes the FLAC and 8 kHz mono samples on stdout for the peaks (largest
  magnitude per 1/100 s, rounded to 0.001, exactly `round(durationS × 100)` values); tracks and
  the filmstrip run in parallel.
- Filmstrip: key frames only (`-skip_frame nokey`; the recorder writes one a second), tiles 160 px
  wide, interval the smallest of 1, 2, 3, 5, 10, 15, 20, 30, 60, 120, 300, 600 s that gives at
  most 120 tiles, 10 per row, one JPEG. A filmstrip failure is not fatal (`filmstrip: null`).
- Cache: `<data>/editor-cache/<clip id>-<FNV-1a of lowercased path, size, mtime>/`, with
  `media.json` written last (atomically) as the proof of completeness; a folder without it is
  rebuilt. Opening removes the clip's other (stale) folders; `editor_close` and deleting the clip
  remove all of them; the whole cache is cleared at startup. Per clip id one lock, so concurrent
  opens prepare once and close never races a preparation. Only `editor-cache` is added to the
  webview's asset scope (at runtime, like the thumbnails, so `OVERWORLD_DATA_DIR` works);
  `editor-drafts` is not.
- Measured (pinned FFmpeg build, synthetic 1080p60 clips, 2 tracks): 60 s clip 0.60 s, 5-minute clip
  1.77 s; a cached open returns in milliseconds.

### Drafts

`<data>/editor-drafts/<clip id>.json`, temp file then rename. Shape-checked on save (and only for
clips in the library); on open validated against the clip, and removed if it no longer fits (or
cannot be read). Removed after a successful export and when the clip is deleted; kept when an
export fails or is cancelled.

### Export

- **Graph:** one input, one filter graph (in a file, passed with `-/filter_complex`), everything
  re-encoded. Video: `fps=F`; per segment `trim` by frame number, timestamps reset, the zoom
  (only where it zooms in), `settb=1/(1000·F)`, `setpts=PTS/speed`; `concat`; the same time base
  again; `fps=F:round=up`; `format=nv12`. Audio per included track:
  `aresample=async=1:first_pts=0`, per segment `atrim` on the same frame-snapped bounds, an
  `atempo` chain (pitch kept), then `apad`+`atrim` to the segment's exact video length; `concat`;
  `volume`; the Mix with the recorder's recipe (`amix normalize=0`, `alimiter`).
- **Cuts snap to the source's frame grid** (start `round(start·F)`, end `round(end·F)`, at least
  one frame). The result's length is the sum of whole frames divided by the speed.
- **Timing details found by measurement:** with `AV_TIME_BASE` (microseconds) after `setpts`
  speed changes jittered which source frame was shown (e.g. 2× showed frames 1, 2, 5, 7, …);
  `concat` with audio hands video on in microseconds, so a frame 1 µs late landed one slot late
  and a cut lost its second frame; zoompan numbers its output from 0 but passes its input's end
  time on, so without resetting timestamps before it a zoomed segment came out longer (2.5 s
  became 3.0 s). Hence the fine exact time base, its restoration after `concat`, and
  `fps=…:round=up`, which makes output frame k show source frame floor(k·speed) of its segment
  (checked exactly for 0.25, 0.3, 0.5, 1.5, 2, 3.7 and 4).
- **Zoom** is `zoompan` (one output frame per input frame) before the speed change, so its input
  time is source time minus the segment's start; keyframe expressions are piecewise linear in
  that time. A keyframed zoom across a 2× speed change matches the model's view at the source
  time (PSNR 51 dB against a static zoom of the same source frame; the timeline-time mistake
  scores 9 dB).
- **Encoder:** the recorder's choice (`Recorder::encoder_choice`: its encoder or the CPU after a
  proven hardware failure, and its rate-control mode) at the user's quality setting; the CPU at
  constant bitrate if no encoder has been chosen yet. Same codec arguments as recording (1-s
  keyframes), AAC 192k Mix / 160k tracks. If the hardware encoder fails before the first frame,
  the export retries once on the CPU. ffmpeg runs at below-normal priority in the app's
  kill-on-close job.
- **Measured** (58 s of 1080p60 output from a 60 s clip with cuts, 2 tracks): NVENC 6.7× real
  time (5.7× with a keyframed zoom); CPU (`h264_mf`) 5.5× (5.1× with zoom). Decoding and filtering
  dominate, so the two are close.
- **Progress:** `-progress` parsed into fraction (output time / expected length) and ETA (after
  1 s and 2 %); at most one event per 200 ms; never backwards (also across the CPU retry); 1
  only after the result is verified.
- **One export at a time:** a second is refused with `InvalidInput` "another export is still
  running". Cancel kills ffmpeg; the export returns `InvalidInput` "the export was cancelled"
  and its temporary file is removed. Temporary output: `.overworld-edit-<pid>-<n>.tmp.mp4` in
  the clip's folder, ignored by rescans and swept as stale like the recorder's.
- **Verification before the library:** video present, audio streams = included tracks + Mix (or
  none), duration within 0.1 s + 2 frames of the expected length. Results under 0.1 s are refused
  before rendering, and so is an edit that changes nothing.
- **Finishing** runs under the same guard as delete and rename (refused as busy during a
  clips-folder move; the render is then lost). New clip: same game, creation time and tags, name
  sanitised and numbered if taken, thumbnail, tracks recorded (all in the mix). Replace: the
  original goes to the Recycle Bin (undo possible); if that fails the export is kept as a new
  clip and the command returns an error saying so (`library-changed` is still emitted). The
  clip keeps its id and tags; duration, size, thumbnail and tracks are refreshed. A clip deleted
  during the export is finished as a new clip. Moves never overwrite (`MoveFileExW` without
  `REPLACE_EXISTING`).

### Not verified

No export or preview ran inside the app or on a recorded game clip (the app was not launched in
this work); everything was measured with the pinned FFmpeg build on synthetic clips laid out like the
recorder's. AMD and Intel hardware encoders were not tried (the CPU fallback was, by asking for
QSV on a machine without it).

### Fix round 1 (review of the editor backend)

- **"Unchanged" (binding for both sides; vectors' `unchanged` section).** A validated project
  changes nothing iff: exactly one segment, with |start| ≤ 0.001 s, |end − durationS| ≤ 0.001 s
  and speed 1 (within 1e-9); no keyframe zooms in (scale ≤ 1 + 1e-9; keyframes at scale 1 have
  no visible effect wherever their centre is, so they do not count); every track included at
  gain 0 dB (within 1e-9). Export of such a project is refused with
  "[export-unchanged] Nothing has changed yet — there is nothing to export."
- **Replacing the original, in an order that never loses the edit:** (1) the render moves to a
  visible free name beside the original (never the original's own path, so "<name> (2)" when
  the name is kept); (2) it is added to the library as a clip of its own with the original's
  game, time and tags; (3) the original goes to the Recycle Bin — if it cannot, step 2's clip is
  the result and the error says it was kept as a new clip; (4) in one transaction the original's
  row takes over the new file and step 2's row goes, so the id and tags stay; (5) if the
  original's name was wanted, the file is renamed to it (best effort; a failure keeps the free
  name). A crash after any step leaves the original or the edit as a playable file a rescan
  knows (after 2 as a tagged clip). If the library update in step 4 fails, the edit stays as the
  tagged clip from step 2 and the error says so.
- **Error messages the UI can match** (kinds unchanged): `[export-cancelled]`, `[export-busy]`,
  `[export-kept-as-new] [clip <id>]`, `[export-unchanged]`, `[export-in-progress]`. A message
  starting with `[export-` is sent without the kind's label ("invalid input: ", "I/O error: ").
- **While an export runs:** renaming, deleting or changing the mix of the clip being exported is
  refused ("This clip is being exported…"), and so is a clips-folder move; finishing waits (up to
  30 minutes) for a move that was already running instead of discarding the render.
- **Drafts:** removed when the edit was kept as a new clip too (it was saved), and drafts of
  clips a rescan dropped are removed after each rescan and at startup.
- **Startup sweep** of stale temporary files now covers every folder that still holds clips
  (an export writes beside the clip it edits, which may be in an older clips folder).
- **Zoom smoothness:** zoompan crops on whole input pixels aligned to the chroma grid, so a slow
  zoom stepped (on a still picture, 1 → 1.1× over 3 s: 38 of 179 frame pairs identical, step
  variation 0.58). The frame is now scaled up 2× (bicubic) before zoompan: no identical pairs,
  variation 0.31. Cost: a zoomed export of 1080p60 runs at about 3× real time instead of 5.7×
  (NVENC; CPU 2.7×); unzoomed segments are unaffected.
- **No drift over many segments:** 100 segments alternating 0.25× and 4× (106.25 s) come out at
  6375–6376 frames for 6375 expected, every flash within one frame of where the model puts it,
  audio length within 30 ms and beeps in sync in the last segments; also without audio. No
  graph change was needed (concat advances by each segment's exact length in the fine time
  base, and the final `fps` re-grids).
- **Watchdog:** an export is killed only when for 120 s its output time has not advanced and
  ffmpeg has used no CPU, so decoding up to a late first cut is not mistaken for a hang. The
  input is not seeked to the first cut (a possible speed-up, not done).
- **Preview preparation** runs at below-normal priority on at most 3 ffmpeg processes at once
  (filmstrip first). Measured: 60 s clip 0.67 s, 5-minute clip 1.94 s.
- **Names:** like a rename, the library name of an exported clip is its sanitised file name
  ("Best: run?" becomes "Best run"); the library has no separate display name.
- **All tracks omitted:** the result has no audio stream at all (as the recorder writes a clip
  with no audio sources); the library row has no tracks, and the Player hides its audio panel
  for such a clip. A silent Mix is written by the recorder only when source tracks exist but
  none is in the mix, which cannot happen in an export (omitted tracks are not written).
- **Temp-file errors:** only a missing folder is reported as the clips folder being
  unavailable; other errors creating the export's file are reported as they are.

## Clip editor: integration run (2026-12-14)

The whole editor was run end to end in the debug app with a temporary profile and synthetic
sample clips, driven over WebView2's DevTools protocol. Decisions taken while fixing what the
run found:

- **Filmstrip's last picture:** the `fps` filter dropped the key frame of the last slot at the
  end of the input (the last tile was black). It now runs with `round=down:eof_action=pass`.
- **Cancel just after Export:** the backend's cancel only reaches an export that has started,
  so a cancel pressed before that was lost and the export completed. The dialog keeps asking
  (every 100 ms) until the export call returns. The backend contract is unchanged.
- **Export dialog under StrictMode:** a mount flag set only once stayed false after React's
  development remount, so the dialog never exported in `tauri dev`. It is set on every mount.
- **Editor messages after Back or an export** are drawn on the page itself (a portal), since
  the library they belonged to is hidden under the player.
- **One "Discard changes":** the header button; the draft notice no longer repeats it.
- **Double-click on the Zoom lane:** a press captures the pointer on the lanes' view, so the
  browser sends the double-click to the view. The view handles it and checks what the press
  was on.
- **Thumbnails carry a version** (`?v=<size>-<length>`): the webview reuses an image it has
  shown for the same URL without asking again (checked: a changed file under the same URL
  still showed the old picture), and a clip replaced twice gets its first thumbnail's name
  again. The video already had `?v=`; the asset protocol sends no cache headers.
- **Left as found:** a "ResizeObserver loop completed with undelivered notifications" error
  event fires when the player opens or closes. No page code runs in that loop (checked with
  a wrapper around every ResizeObserver), it is not written to the console, and nothing
  visible goes wrong; it comes from the webview's own video controls layout. In exports, the
  sound in slowed (0.5×) segments is about 20 ms early and in 2× segments 5–8 ms early, from
  `atempo`'s frame alignment (1× is exact), below what is noticeable. The backend resets its
  cancel flag when an export starts (a cancel in that instant would be lost); the dialog's
  repeated cancel covers it.

## Clip editor: final review fixes (2026-12-14)

- **Cancel by ticket** (replaces the dialog's repeated cancel). `editor_export` takes a
  `ticket: u64` and `editor_cancel_export(ticket)` names it; the dialog makes a fresh ticket per
  export (a counter seeded from `Date.now()`, so a page reload cannot reuse one) and sends one
  cancel, with no timer. The backend keeps the ticket a cancel was last asked for (`asked`) and
  the running export's (`running`), locked in that order: an export starts with `running = its
  ticket` and is cancelled from the outset if `asked` is its ticket (a cancel that came first);
  a cancel sets `asked` and raises the flag only if that ticket is running. A cancel for any
  other ticket, also a stale one arriving during a later export, never touches it.
- **The last moment a cancel counts:** `export::finish` checks the flag immediately before its
  first irreversible step (moving the render into the library), so a cancel that arrives after
  the render was verified, while the thumbnail is made or a folder move is waited for, still
  stops a replace with nothing changed. After that it is too late: the dialog says "Cancel works
  until the new clip is being saved", and for a replace that the original is then in the
  Recycle Bin.
- **Input seek to the first cut.** The export opens its input `SEEK_MARGIN_S` = 3 s before the
  first kept frame (`-ss` before `-i`, a whole number of frames, so the graph's frame numbers and
  audio times only shift by it; the zoom stays in source time because its `it` counts from each
  segment's own first frame). ffmpeg decodes from the key frame before that point and drops the
  frames up to it exactly, so the cuts, 3 s on, are untouched by where it landed. Measured with
  a first cut at 9.25 s (seek 6.25 s, between key frames) and a second at 11.5 s: frame-exact
  flashes, beeps within 10 ms of them, and the one-frame-earlier/later checks as at the start.
- **Watchdog limits per job.** No output for `max(10 min, 4 s per second of source decoded
  before the output can advance)` (from the seek point to the first cut, and the largest gap
  between cuts); the CPU floor that counts as work is 100 ms per 5 s (a below-normal job starved
  by a game still gets more, a hung ffmpeg a few ms); output time beyond `expected × 1.5 + 10 s`
  is a runaway ("ffmpeg wrote more than expected").
- **A clips-folder move has its own marker:** an export refused because the clips folder is
  being moved now starts with `[export-folder-moving]` (it carried `[export-busy]`, so the dialog
  titled it "Another export is running"); the dialog titles it "The clips folder is being
  moved". `[export-busy]` stays for a second export.
- **The editor's toast is announced inside the open modal.** Chromium leaves content outside an
  open `aria-modal` dialog (the Player) out of the accessibility tree, and a status node inserted
  already holding its text is often not read. Every modal (the Player, the editor's dialogs) and
  the Library keep an empty polite live region (`LiveRegion`); `announce()` writes to the
  innermost one mounted, 150 ms after the toast appears, and a region that becomes innermost
  later does not repeat an old message. The visible toast is no longer a status itself (it would
  be heard twice where there is no modal).
- **Every clip media URL carries the file's version** (`src/lib/clipUrls.ts`): the thumbnail,
  the Player's video (`?v=<size>-<length>-<remix counter>`), the card's hover preview and the
  Editor's video (versioned on the frontend from the library's clip; `EditorMedia` is
  unchanged). A replacing export leaves new bytes at the original's path, and the webview's
  media cache may serve data it holds for an unchanged URL. A mix change now also records the
  rewritten file's size in the library, so the version changes across Player openings after a
  remix too (a remix back to an earlier selection can give the earlier size again; its bytes
  are then the same mix).
- **No modification time in the version:** `Clip` carries none (the shared types are frozen),
  so a rewrite that keeps both the size and the length would keep its URL. Left as noted.

## Updates: the update button, no silent installs (2026-12-14)

### Discover automatically, install only when asked

**Decision (lead).** Automatic checks only discover a new version and light up the sidebar's
update button. Nothing is downloaded or installed until the user presses **Update now** in the
button's panel. The earlier flow asked with a native "Install / Later" dialog 15 s after start
and then downloaded and installed; that dialog is gone.

- **When.** The first automatic check runs 20–30 s after start-up on the async runtime (start-up
  never waits for it), then every 6 hours ± 30 minutes while the app runs, and also when the
  window is shown if the last check (automatic or manual) is 6 hours old or older
  (`updater/schedule.rs`, tested with a fake clock). Checks run also while a game is recorded:
  they are one small GET and change nothing.
- **Failures.** A failed automatic check is only logged; the button keeps its state. A check
  the user asked for shows "checking", then "You're up to date — version X" for 4 s or the error
  in plain words with a retry.
- **The gate.** The install never starts while a game is being recorded (`Buffering` or
  `Paused`), a clip is being saved, an editor export runs, or (added) the clips folder is being
  moved; the button then says e.g. "Will install when recording stops". (1.1.0: a desktop
  recording counts only while a game is detected; see "Desktop capture".) The flow re-checks every
  3 s and installs at the first safe moment; pressing the button tries at once. The gate is
  checked right before the installer starts; the plugin's `on_before_exit` then stops the
  microphone test, the watcher and any recording.
- **Endpoint.** `https://github.com/Iupin/overworld/releases/latest/download/latest.json`
  (`plugins.updater.endpoints`). `releases/latest` resolves to the newest release that is
  published and neither a draft nor a pre-release. The repository is public, so the manifest and
  the installer download anonymously.
- **What is sent.** A plain GET. The plugin sends `User-Agent: tauri-plugin-updater/2.14.1` and
  `Accept: application/json` (manifest) or `application/octet-stream` (installer); no headers of
  our own, no version or machine data in the address (the endpoint has no `{{…}}` variables).
  The release-notes fetch sends `User-Agent: Overworld-Updater` (GitHub's API refuses requests
  without one) and `Accept: application/vnd.github+json`. No credentials.
- **Size.** `latest.json` carries the installer's size in an extra `size` field of the
  `windows-x86_64` entry, written by `scripts/make-release.ps1`; the plugin ignores unknown
  fields, the panel shows it.
- **Debug-only switches** (`#[cfg(debug_assertions)]`, absent from release builds):
  `OVERWORLD_UPDATE_ENDPOINT` (another manifest address, e.g. a local server),
  `OVERWORLD_UPDATE_DRY_RUN` (download and verify, never install),
  `OVERWORLD_UPDATE_PRETEND_VERSION` (compare against another running version, so this
  version's own signed installer can be offered; the signed version must match the manifest's,
  since `requireSignedVersion` is on) and `OVERWORLD_RELEASES_API` (another GitHub API address
  for release notes).

**Why.** An unexpected restart costs the user whatever they were doing; a lit button costs
nothing. The owner asked for incremental, in-app updates without surprises.

### What an update actually downloads and runs

Checked in the plugin's source (`tauri-plugin-updater` 2.14.1, `src/updater.rs` and
`src/config.rs`) and the NSIS template inside the Tauri CLI 2.13.0 used here:

- **It is the full installer, not a patch.** With `bundle.createUpdaterArtifacts: true` (not
  `"v1Compatible"`), the build signs the NSIS installer itself and writes
  `Overworld_<version>_x64-setup.exe.sig` beside it; there is no `.nsis.zip` and no delta format.
  The plugin downloads that whole file (6,985,278 bytes, about 6.7 MiB, for 1.0.0, now that FFmpeg is not shipped), keeps it in
  memory, and verifies it with minisign against `plugins.updater.pubkey`, including the version
  in the signature's trusted comment (`requireSignedVersion`). The plugin offers no smaller
  artifact for Windows; a hand-made patch system was ruled out by the lead.
- **Install.** It writes the installer to a temporary folder and starts it with
  `/P /UPDATE /R /ARGS <the app's own arguments>` (install mode `passive`), then exits the app.
  `/P` shows only a progress window, no wizard pages or questions, and closes the running app
  without asking. `/UPDATE` installs over the existing version without uninstalling it first and
  never runs the "delete app data" step, so `%LOCALAPPDATA%\app.overworld.clipper` (settings,
  library, drafts) and the clips are untouched. `installMode: currentUser` means
  `RequestExecutionLevel user`: no administrator prompt. `/R` starts the new version when the
  install ends. The installer is not downloaded through a browser, so it carries no
  "downloaded from the internet" mark; SmartScreen is not expected to prompt during an update
  (not seen on a real machine yet).
- **Back in the window.** The restart reuses the old arguments, so an app that was started
  minimised by autostart would come back hidden in the tray; when "What's new" notes for the
  new version are waiting, the window is shown anyway.

### "What's new" once per version

**Decision.** Right before the installer starts, the target version and its notes (the
manifest's `notes`, i.e. `docs/releases/v<version>.md`) are stored in `whats-new.json` in the data
folder, so the new version shows them after the restart even offline. If the install does not
start, the previous record is put back. At start-up, once setup is complete and the shell shows:
stored notes for the running version that is newer than the acknowledged one show in a dialog;
without stored notes (a manual install or a first install) the body of the GitHub release
`v<version>` is fetched from `https://api.github.com/repos/Iupin/overworld/releases/tags/v<version>`
(anonymous, 8 s timeout); a failure shows nothing and is retried at the next start, three
starts at most. Closing the dialog records the version as acknowledged (temporary file, then
rename; it never moves back). Nothing shows before setup is complete. About shows the running
version's notes on demand (stored, else fetched).

**Markdown.** Notes are rendered by a small subset parser (`src/lib/markdown.tsx`): headings,
bullet and numbered lists, paragraphs, fenced code, bold, italic, inline code, and links. It
builds React elements from text; there is no HTML path at all, so raw HTML shows as text. Links
must be absolute http(s) and open in the default browser through the shell plugin.

**Cost.** A first install shows "What's new in 1.0.0" right after setup (the release body),
once.

### Release 1.0.0 and the release workflow

- Version 1.0.0 in `tauri.conf.json`, `Cargo.toml`/`Cargo.lock` and `package.json`/lockfile.
- `scripts/make-release.ps1` collects the installer, its `.sig` and a generated `latest.json`
  into `release/v<version>/` (git-ignored), checks the signature's trusted comment names this
  file and version, validates the JSON, and prints the files with their SHA-256. It never touches
  the private key. The installer name `Overworld_<version>_x64-setup.exe` has only characters
  GitHub keeps in asset names, so the `url` in `latest.json` is the uploaded asset's name.
- `.github/workflows/release.yml` now runs only by hand (`workflow_dispatch` with a `tag` input).
  The owner creates releases in the web UI, which creates the tag; with a tag trigger that would
  start a second build (and, without the signing secret, a failing one).
- The app's code is MIT-licensed (owner's decision); `LICENSE` is installed as
  `resources\LICENSE.txt` and shown in About.


## Third-party notices for the app's own dependencies (2026-12-14)

- `scripts/make-third-party-notices.ps1` generates `src-tauri/resources/THIRD-PARTY-NOTICES.txt`.
  This replaces the hand-written file, which covered only nnnoiseless; it settles the "complete
  third-party notices file" item under "Owed before public release". About shows the file
  (Show notices; compiled in, rendered only when opened), and the installer ships it as before.
- What is listed:
  - The Rust crates in the program: `cargo metadata --locked --offline` for
    x86_64-pc-windows-msvc, following normal dependencies from `overworld`. Build and dev
    dependencies and proc-macro crates run only at compile time, so they are left out (300
    crates as of this entry).
  - The npm packages reachable from `package.json` `dependencies` (12).
  - For each: version, licence, crates.io/npm link, repository, and its licence files (LICENSE*,
    COPYING*, NOTICE*, ... from the local cargo registry or `node_modules`, Apache NOTICE files
    included). Identical texts are printed once and numbered. The MPL-2.0 crates (cssparser,
    dtoa-short, option-ext, selectors) are listed with their source links; they are used unmodified.
- Packages without a licence file stop the script, unless they are in its reviewed table. There
  are five such crates, down from six when the table was written:
  - webview2-com, webview2-com-sys, alloc-stdlib and profiling: the licence files from their
    repositories, at the commit each crate's `.cargo_vcs_info.json` records. Fetched anonymously
    and cached in the git-ignored `release/cache/licences/`.
  - selectors: states MPL-2.0 only in its file headers, so the standard MPL-2.0 text is
    reproduced (cssparser's copy).
  - zune-inflate, the sixth, was under Zlib from its repository. It left the graph with the
    `image` change below, and its entry was removed.
- Stale check: the file records SHA-256 hashes of `Cargo.lock` and `package-lock.json` with LF
  line endings. `src/thirdPartyNotices.test.ts` fails when either lock file changes and the
  script has not been re-run.
- `image` is built with `default-features = false, features = ["jpeg", "png"]`. The theme code
  decodes only Steam's JPEG artwork and PNG logos, and encodes PNG in tests. The default features
  also compiled in an AVIF/AV1 encoder (rav1e) and other unused codecs. 63 packages left
  `Cargo.lock`. Cost: artwork in any other format (for example WebP) now fails to decode, and
  for files that need a palette it counts as no image.

## FFmpeg is downloaded on first start (2026-12-14)

### The decision

- **Overworld does not ship FFmpeg any more** (owner's decision). The installer contains no
  `ffmpeg.exe` and no FFmpeg licence file; `tauri.conf.json` has no `externalBin`, and the unit
  test `bundle_config_matches_the_paths_the_app_uses_and_ships_no_ffmpeg` fails if either comes
  back. The app downloads FFmpeg from its publisher onto the user's PC, so the project does not
  redistribute FFmpeg or the codecs in it.
- **Where:** `<data folder>\ffmpeg\ffmpeg.exe` (`OVERWORLD_DATA_DIR` honoured), with
  `ffmpeg.json` (kind managed/custom, source URL, version, SHA-256, date, tested). Never the
  install folder: an update or uninstall does not touch it, and per-user installs have no
  writable shared place anyway.
- `scripts/fetch-ffmpeg.ps1` stays, for tests and development only. Debug builds use its copy
  only with `OVERWORLD_FFMPEG_DEV=1`; the lookup and the URL overrides
  (`OVERWORLD_FFMPEG_URL`, `_SHA256`, `_FALLBACK_URL`, `_CHECKSUMS_URL`, `_PICK`) are compiled out
  of release builds. `build.rs` no longer requires any fetched file.

### Pinned first, then the publisher's newest build of the same series

- **Pinned:** `https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1.zip`
  (178,485,182 bytes), zip SHA-256 `b6542fbb6d391bab3c52f77210e2403b3804b90241c3099f8497d8f4ca772536`,
  `ffmpeg.exe` SHA-256 `4924d3c588793824472614caa2f081bdf59c76bcec7fd9f2943b5a70858f6722`. The same
  build the app was tested with (it is the one `fetch-ffmpeg.ps1` pinned); month-end builds are kept
  by the publisher.
- **Fallback, only when the pinned asset answers 404 or 410:** `releases/download/latest/ffmpeg-n9.1-latest-win64-lgpl-9.1.zip`,
  verified against the line for that exact file name in the publisher's
  `releases/download/latest/checksums.sha256`. No line, no install. The build is marked untested
  (`tested: false`), the UI and About say so, and the log warns. Any other failure (network,
  5xx, stall) is not a reason to fall back: the user retries.
- **Why not always the newest:** the capability check catches missing parts, but not changed
  behaviour; the pinned build is the one every live test ran against.
- **Transport:** reqwest (already a dependency), HTTPS only, at most 10 redirects and only to
  `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com` and
  `github-releases.githubusercontent.com` (loopback only with the debug override); no referer, a
  generic user agent (`Overworld-FFmpeg-download`), no cookies or credentials; 20 s connect, 45 s
  without a byte counts as a stall; 400 MiB cap; Content-Length checked; free space checked first
  (zip + 150 MiB for the exe + 64 MiB margin) with a plain message. A stalled or broken download
  keeps its `.part` and Retry resumes it with a Range request (a server that ignores the range
  starts over); any other failure, a cancel or a restart deletes it.
- **Verify, extract, check, install:** the zip's SHA-256 is checked first. Only
  `<root>/bin/ffmpeg.exe` is extracted; an entry with `..`, an absolute path or a backslash makes
  the whole archive refused, as do zero or two `ffmpeg.exe` entries and a declared or actual size
  over 300 MiB. For the pinned build the exe's own SHA-256 is checked too. Then the capability
  check, then `rename` into place (same folder, so atomic), then the sidecar. Temp files
  (`download.zip.part`, `ffmpeg.exe.new`, `*.tmp`) are deleted on every path and at start-up.
- New dependencies: `sha2` 0.11 (MIT OR Apache-2.0) and `zip` 9 with only `deflate-flate2`
  (MIT). The notices file gained 7 crates (sha2, digest, block-buffer, crypto-common, const-oid,
  hybrid-array, typenum; all MIT OR Apache-2.0); no other new crates.

### The capability check

`-version` must say "ffmpeg version"; then `-encoders`, `-decoders`, `-muxers`, `-demuxers` and
`-filters` are listed (60 s timeout each) and must contain:

- encoders `aac`, `flac`, `mjpeg`, `pcm_s16le`, and at least one of `h264_nvenc`, `h264_amf`,
  `h264_qsv`, `h264_mf` (which one works is still the encoder probe's job);
- decoders `h264`, `aac`, `pcm_f32le`;
- muxers `segment`, `mpegts`, `mp4`, `image2`, `flac`, `s16le`, `null`;
- demuxers `lavfi`, `f32le`, `mov`, `mpegts`;
- filters `gfxcapture`, `ddagrab`, `color`, `fps`, `format`, `hwdownload`, `scale`, `crop`,
  `split`, `trim`, `setpts`, `settb`, `concat`, `zoompan`, `tile`, `aresample`, `asplit`, `pan`,
  `amix`, `alimiter`, `anull`, `volume`, `atrim`, `asetpts`, `atempo`, `apad`.

What is missing is reported item by item ("encoder aac, filter zoompan") in the UI and the log.
The same check applies to the user's own file.

### The user's own file

"Use my own ffmpeg.exe" (setup, the FFmpeg dialog, Settings → Recording) checks the file,
stores its path in settings (`ffmpegCustomPath`, changed only through the FFmpeg commands) and
runs it in place. "Download the standard build" clears it and uses the managed copy, downloading
it if needed. At start-up a vanished or failing own file is not silently replaced: FFmpeg is
missing, with a notice saying why (even when a downloaded copy exists; there is no automatic
fall-back to it). Only a full path is used: an empty or relative `ffmpegCustomPath` (a
hand-edited settings file) is dropped when the settings load and refused when picked, and the
capability check never runs a path that is not absolute (a bare name would come from PATH).

### Without FFmpeg, and when it arrives

- Detection still runs; the engine's status is "FFmpeg is needed to record" (header, tray
  tooltip), a save is refused with a plain reason (failure sound and notice), no encoder probe
  runs and nothing is cached as a failure. Remix, editor and export are refused with the
  `ffmpegMissing` error kind, which the UI shows as "needs FFmpeg" with a button; clip cards
  without a thumbnail say "Thumbnail needs FFmpeg". A rescan or folder move still lists clips,
  without durations.
- When FFmpeg arrives (download or own file), the encoder probe runs on its own thread and
  recording starts, also for a game already running; the clips that lack a thumbnail, duration
  or track list get them; the editor that was refused reopens by itself. No restart.
- First run: setup's step 1 starts the download at once; "Finish later" continues in the
  background. An existing install (setup complete, no FFmpeg: an update from a version whose installer contained it,
  or a deleted folder) gets the same panel as a dialog once (marker file `ffmpeg\offered`), and
  the download starts with it, never silently without the dialog.

### Replacing FFmpeg while it is in use: wait (like the updater)

The install of a finished download waits ("FFmpeg is recording a game. It is replaced when the
game closes.") while a game is recorded, a clip saves, an export runs, the clips folder moves,
or any lease is held (encoder probe, remix, editor open, rescan, thumbnail backfill), polling
every 0.5 s; Cancel still works. Switching to the user's own file is refused at such times with
the reason. **Why not stop and restart recording:** Windows cannot replace a running exe, and
stopping would throw away the rolling buffer the user may be about to save; a download that
finishes mid-game is rare (first start, or after an update from an older version) and waiting
costs nothing.

**A switch while the app runs** (own file, standard build, a new download) chooses the
encoders again with the new FFmpeg (cached per FFmpeg version, else probed) on a thread of its
own that holds a lease. Until it is done the recorder refuses to start ("checking the encoders
of the new FFmpeg"), so the encoder chosen with the old FFmpeg never runs against the new one;
then sessions, saves, exports and the quality re-probe use the new FFmpeg and its choice, the
old CPU and constant-bitrate fallbacks are forgotten, and a game running meanwhile is recorded.
If no encoder works with the new FFmpeg, recording stays off with a message saying so (exports
use the CPU encoder). Chosen over "restart to apply": the switch is already gated, so nothing
records while it happens, and the encoder choice is the same code the start-up runs.

### Deferred to 1.0.1

Found in the final review; none blocks 1.0.0.

- **Ask before using the fallback build.** The fallback (the publisher's newest n9.1 build,
  checked only against the publisher's own checksum file) downloads and is run by the
  capability check without asking. Ask once ("The tested build is no longer published.
  Download the newest build of the same series (untested)?") before the download or at least
  before the first run.
- **Keep a verified download when the final rename fails.** An antivirus lock (or an unleased
  FFmpeg run) on the rename throws the verified 178 MB away and Retry downloads it again. Retry
  the rename a few times and keep the verified file until the install succeeds.
- **An overall download time limit.** Only the per-chunk stall timeout (45 s) applies; a
  server dripping a byte every 40 s never ends (Cancel works; the hash bounds any harm). Add a
  generous overall cap or a minimum rate.
- **Thumbnail backfill after an interrupted backfill.** The backfill of thumbnails and
  durations runs only when FFmpeg arrives during the run; if the app exits or crashes during it,
  clips stay without them. Also run it at start-up when FFmpeg is found.
- **An update install while an FFmpeg download runs.** `update_busy` ignores the FFmpeg job, so
  "Update now" during a first-start download closes the app and loses the download (the next
  start shows the banner). Hold the install while the FFmpeg job runs.
- **Start-up blocking on a hanging own exe.** The start-up capability check (6 runs, 60 s
  timeout each) of an own exe on a slow share or behind an antivirus prompt can delay the
  watcher by minutes. Use a shorter start-up timeout or check off the start-up path.

### Open owner decisions

- **AAC through Windows instead of FFmpeg's encoder.** Windows Media Foundation has an AAC
  encoder (`aac_mf`); using it would leave FFmpeg's own AAC encoder unused. Not done: untested,
  and it changes every clip's audio.
- **The publisher dropping n9.1.** If FFmpeg-Builds stops publishing the n9.1 series, neither
  the pinned nor the fallback URL works; users then need an Overworld update with a new pin (or
  their own file). A mirror the project controls was considered and not made: it would be
  redistribution again.

## Mouse-button save hotkeys (2026-12-14, 1.0.1)

The owner's report: thumb buttons were not detected as the save hotkey. Root cause: the
hotkey field listened only for keys, and the hotkey was registered with Windows'
`RegisterHotKey` (through the global-shortcut plugin), which can only express keys.

### The setting

The last part of the hotkey string may be `Mouse4` (back thumb button, `XBUTTON1`), `Mouse5`
(forward thumb button, `XBUTTON2`) or `MouseMiddle`, alone or after the usual modifiers
(`Ctrl+Mouse5`). No key name the UI produces can be one of these, so a string is either a key
or a mouse hotkey; every keyboard string of an existing settings file parses as before.
`MouseLeft`, `MouseRight`, `Mouse1` and `Mouse2` are refused with their own message; the left
and right buttons are needed for everything else. A mouse button needs no modifier (a thumb
button alone is the common choice), unlike keys other than F1-F24.

### Detection: Raw Input in our own process (not a low-level hook)

`src-tauri/src/mouse_hotkey.rs` watches the mouse through Raw Input. On a thread of its own
it creates a message-only window (`HWND_MESSAGE`) and registers it for the mouse (usage page
0x01, usage 0x02) with `RIDEV_INPUTSINK`. Windows then posts that window a copy of every
mouse report (`WM_INPUT`), also while a game is in front. The window reads the report
(`GetRawInputData`), checks the middle and thumb transitions in `usButtonFlags`
(`RI_MOUSE_MIDDLE_BUTTON_*`, `RI_MOUSE_BUTTON_4_*`, `RI_MOUSE_BUTTON_5_*`), reads the
modifier keys (`GetAsyncKeyState`), posts a hit to a channel, and always passes the message
to `DefWindowProc` (Windows' cleanup for `WM_INPUT`). A separate thread receives the channel
and calls `hotkey::fired`, the same function the keyboard shortcut handler calls, so from
"hotkey fired" onward there is one path: `app::trigger_save`, with its save-in-progress
guard. Nothing on the message path logs or waits (notes for the log go through the channel).

The watcher runs only while the hotkey is a mouse button and not suspended. It is stopped
when the hotkey becomes a key, while the hotkey field records, on app exit and right before
an update install. Stopping clears the target at once, posts a private message to the
window, and waits at most 2 s for the thread; it unregisters (or restores the previous
registration, below) and destroys the window.

**Why not a low-level mouse hook (the first implementation, replaced after review).** A
`WH_MOUSE_LL` hook sits in the input path: every mouse event of every program, including
every move of a 1,000-8,000 Hz gaming mouse, waits until the hook thread has run. Under a game
that saturates the processor that could make the pointer and camera stutter everywhere, and it
could not be checked without a game. Raw input is a copy delivered to our queue: nothing waits
for us, so it cannot delay, drop or change anyone's input. It also needs no periodic
re-install (Windows removes slow low-level hooks silently; raw input has no such timeout).

**Our own process only.** The registration names our own window; the data arrives in our own
message queue. Nothing is injected into, attached to or read from another process, and the game
is not touched. Since raw input is read below the window level, it also sees the buttons over
borderless and exclusive fullscreen games and games that read raw input themselves (intended;
the owner's real-game rows H2-H4 check it).

**What Microsoft's documentation says, and what it does not** (checked 2026-12-14 on
learn.microsoft.com: `RAWINPUTDEVICE`, `RegisterRawInputDevices`, `WM_INPUT`, `RAWINPUTHEADER`,
"Raw Input Overview"):
- *Effect on other programs:* registration only adds delivery to the registering application
  ("By default, no application receives raw input. To receive raw input from a device, an
  application must register the device"). `RIDEV_INPUTSINK` "enables the caller to receive the
  input even when the caller is not in the foreground". The only flags that change legacy
  delivery are `RIDEV_NOLEGACY` (and `RIDEV_CAPTUREMOUSE`, which requires it), and they act "for
  the application" that registers. Overworld registers with `RIDEV_INPUTSINK` only (the ignored
  test asserts the registered flags are exactly that), so no program, Overworld's own windows
  included, loses any mouse message.
- *One registration per process:* "Only one window per raw input device class may be registered
  to receive raw input within a process (the window passed in the last call to
  RegisterRawInputDevices)." Tauri's windowing layer (tao) registers the mouse and keyboard for
  its own hidden window when the app is built (foreground only, for device events Overworld does
  not use), before our setup. Our registration therefore takes over the mouse class while the
  watcher runs; the registration that was there is remembered and restored when it stops. The
  registration can be lost only to another call in this process (nothing in Overworld makes one
  after start-up); to detect it anyway, the watcher checks every 10 s with
  `GetRegisteredRawInputDevices` that the mouse class still points at its window with
  `RIDEV_INPUTSINK`, registers again if not, and notes it in the log.
- *Injected input (`SendInput`):* the documentation does not say whether injected input produces
  raw input. Tested here: the ignored test injects one XBUTTON1 press with `SendInput` while
  another process is in front, and the watcher received it as `WM_INPUT` and reported exactly one
  press. Mouse vendors' remapping tools that inject button events therefore work; injected and
  real presses are not told apart (a stray injected press only saves a clip).
- *Elevated foreground window:* the documentation says nothing about raw input and integrity
  levels or User Interface Privilege Isolation. Not tested (it would need an elevated game).
  README "Known limitations" says a mouse-button hotkey may not work while a game that runs as
  administrator is in front, and that keyboard hotkeys (`RegisterHotKey`) are not affected.

**Decision rules** (`fires`, unit-tested):
- *Once per press:* it fires on the button's press; the press is remembered until its release,
  so the release fires nothing. A release that never arrives (the secure desktop, a lost report)
  is forgotten after 1 s, so it cannot swallow the next press.
- *Modifiers:* the hotkey's modifiers must be held; more may be. `Mouse4` still saves while Shift
  (sprint) or Ctrl (crouch) is held; `Ctrl+Mouse4` needs Ctrl. There is only one save hotkey,
  so a superset creates no ambiguity. (The first implementation required an exact match; the
  review showed that would look like the original bug in most shooters.)
- *Sleep, resume, session lock:* the registration belongs to the window and survives them; while
  the session is locked, input goes to the secure desktop and nothing fires, as for keyboard
  hotkeys. The 10 s check also covers a registration that went missing for any reason.
- *If the watcher cannot start* (no window, or Windows refuses the registration) while a hotkey
  is working (or suspended for recording), the change is refused with that message
  (`hotkeyUnavailable`) and the previous hotkey stays, like a key another program holds. Only
  without a previous hotkey (start-up, first-run setup) is the setting kept with the reason in
  the hotkey status (`hotkey_status` command, `hotkey-status` event): Settings shows it under
  the field, start-up and setup show it as a notification. Opening the field and pressing Escape
  (a suspend and resume) tries again, as does a restart.

### Switching mechanisms and suspension

`hotkey::Held` keeps one hotkey and drives both mechanisms through one `System` (the plugin and
the mouse watcher; fakes in tests). The new hotkey becomes active first, then the previous one
is released: key to mouse starts the watcher, then unregisters the key; mouse to key registers
the key, then stops the watcher; mouse to mouse only changes what the running watcher watches.
They overlap for microseconds, never leave a gap. A key that another program holds, or a mouse
button the watcher cannot watch, is refused and leaves the previous hotkey running. Suspending a
mouse hotkey stops its watcher (so the button reaches the field and saves nothing), with the
same epoch protection against stale suspends; resuming starts it again.

### The hotkey field and the webview

While recording, a thumb or middle button pressed anywhere in the window is recorded with the
modifiers held; the left or right button on the field shows "The left and right mouse buttons can't be the save
hotkey" (and the right click opens no menu); a left click elsewhere still cancels. The field
shows friendly labels ("Mouse 4 (back thumb button)"), and announces them like keys. The
middle button on the field never starts autoscroll. Everywhere in the window, the thumb
buttons' default action (back/forward navigation) is cancelled on `mousedown`, `mouseup` and
`auxclick` (`lib/mouseNavigation.ts`); pointer events are left alone, since cancelling
`pointerdown` would also cancel the `mousedown` the field records.

Mouse software that maps a thumb button to a key or macro makes Windows see only the key:
nothing can detect it as a mouse button, and the field records the key. The field says so
while it records, and README troubleshooting explains it.

## Desktop capture (2026-12-14, 1.1.0)

Design: `docs/superpowers/specs/2026-12-14-desktop-trim-screenshot-design.md`, section 1.

### How it is built

- **The existing monitor path, run without a game.** `Recorder::start_desktop` starts the usual
  session with Monitor capture (`ddagrab=output_idx=N:…:draw_mouse=1`) and System audio,
  whatever this Windows build's modes are, never paused for a game in the background. The
  native-size and bitrate rules of monitor capture are unchanged.
- **The "Desktop" entry is a game.** A desktop session's game is `desktop::desktop_game()`
  (id `desktop`, name and folder `Desktop`, source manual, no artwork). The library needs no
  change: clips are added with that game like any other, and a rescan finds the `Desktop`
  folder by the existing name match (or `folder:desktop` without a row, which the UI also shows
  as Desktop).
- **Attribution at save time.** `RecorderStatus::Buffering` gained `desktop: { monitorMissing }`
  (absent/null for a game's window). The engine presents a desktop status with the current game
  in place of Desktop (also on the status thread, so the tray tooltip and banner follow), and a
  save files the clip under the game current at that moment (`Recorder::save_clip_as` names
  the folder and file). Game start/stop/retarget/foreground events never touch a desktop
  session; a failed one is started again at the next game start.
- **Switching** (on, off, another screen) goes through `Engine::switch_desktop`, under the same
  lifecycle lock as game events; the "Recording restarted" toast shows only when a running
  recording was replaced. Off with a game running records the game's window at once; off
  without one stops and idles, as after a game's stop.
- **Screen identity** is the DXGI output's device name (`\\.\DISPLAYn`). "Display N" numbers
  the screens in DXGI output order, which may differ from Windows Settings' numbers; the size
  and "(primary)" in the label tell them apart.
- **Unplugged screens.** Every 5 s the engine compares the screen it records with what the
  stored choice resolves to now; a difference (unplugged, plugged back, renumbered) restarts
  on the right screen. An empty list is ignored (DXGI can report none for a moment while
  displays change). With no screen at the start the status says "No screen to record" until one
  appears.
- **`OVERWORLD_NO_DETECTION`** no longer skips the encoder choice: the watcher is still not
  started (no game detection), but desktop capture records under it, and the "Detection off"
  status gives way to the desktop recording while the setting is on.
- **The theme** while the whole desktop is recorded without a game is chosen as with no game
  (the sidebar's game, else the default): the UI's theme lock ignores the Desktop entry.
- **Update now and an FFmpeg switch (fix round, lead's ruling).** With Whole desktop on, the
  recording never ends, so "wait until recording stops" would wait forever. A desktop
  recording without a detected game is therefore not busy for the updater's gate or the
  FFmpeg replace gate (`Engine::records_a_game`); a detected game while the desktop is
  recorded still blocks both, as does game-window recording, a save, an export, a trim, a
  remix, a move, a rescan or an import. The desktop session is stopped cleanly right before
  the exe is replaced (`Host::release_for_replace` → `Engine::hold_desktop`, which also keeps
  the screen check, a game stop and a reviving from starting it meanwhile) and started again
  afterwards (`Engine::encoder_changed` after the new encoder probe; `release_desktop` when
  the replace fails, the spawn of the probe fails, or the download fails or is cancelled
  before the replace). An update install stops it through `on_before_exit` → `shutdown`.
- **A desktop recording that fails at runtime comes back.** The recorder's supervisor gives
  up after its own retries (`Failed`); the 5 s screen check (and a game stopping) then starts
  it again with a backoff (`engine/revive.rs`): three quick tries at consecutive checks, then
  waits that double from 6 checks to at most 60 (5 minutes). After 12 checks (1 minute) of
  running the count resets. The header shows the failed state meanwhile; only the first
  failure of a series is reported as "recording stopped" (a toast), later ones are logged.
  Nothing is started while the switch is off or before setup is complete.

### Deferred / known limits

- **Screens on a second graphics adapter.** `ddagrab` opens the default D3D11 device (the
  first adapter) and enumerates only its outputs, so `platform::list_screens` lists only the
  first adapter's outputs. Reaching the others would need `-init_hw_device d3d11va:<n>` and
  `-filter_hw_device` per adapter, with the encoder on the same device; not done in this round.
- **HDR screens** record 8-bit SDR (ddagrab's default `bgra`); not checked by eye.
- **Protected content** is black (Desktop Duplication cannot read it).
- **The FFmpeg re-probe after a driver change while recording (review M10)** is not added:
  the probe needs the encoder free and the desktop is recorded all the time with the switch
  on; a stale encoder choice still falls back as before. Left for a later round.
- **Applications chosen under Audio** get no separate tracks in desktop mode (system sound
  includes them); the banner says so. A per-app track alongside the desktop sound is possible
  later (Windows 11 process loopback) but would record those apps twice in the mix.
- Region or single-window capture, several screens at once: non-goals of the design.
- **A save in the moment before an FFmpeg replace (review N-m1).** The gate is checked a moment
  before the desktop recording is stopped for the replace; a clip saved in that window (under a
  second, only while a game Overworld did not detect is played) can fail. Left for a later round.
- **A spurious "recording restarted" notice (review N-m6)** can appear when desktop capture is
  switched on at the very moment of the 5 s screen check; it is cosmetic. Left for a later round.

## Quick trim (2026-12-14)

Design: `docs/superpowers/specs/2026-12-14-desktop-trim-screenshot-design.md`, section 2.

### How it is built

- **Cut from the key frame, not with an edit list.** `trim_clip` first finds the key frame at
  or before the start (`-copyts -start_at_zero -ss <start> -i clip -map 0:v:0 -c copy
  -frames:v 1 -f framecrc`, the first packet's absolute time), then cuts with
  `-ss <key frame> -to <end> -i clip -map 0 -c copy -map_metadata 0 -movflags +faststart`.
  A plain `-ss <start>` stream copy writes an MP4 edit list that hides the frames before the
  start; players differ in honouring it (Chromium did; the length then looks exact but the
  file still holds the hidden second). Starting at the key frame gives a file that plays the
  same everywhere and whose real length the UI then shows. The start can be up to one key
  frame interval (1 s for Overworld's recordings) early; the end is where chosen. Without
  `-copyts` the probed time was rounded and the cut began one key frame too early (caught by
  the FFmpeg test).
- **Checked before it replaces anything.** The temporary file (`.overworld-trim-<pid>-<n>.tmp.mp4`
  in the clip's folder, swept at startup and ignored by rescans) must probe, have video, be
  longer than 0 and within 2 s of the selected span, and keep the audio track titles. Then
  the temporary file is written to disk (`FlushFileBuffers` through `sync_all`, after its
  creation time is set to the original's, so the date on disk does not jump; the modified time
  changes), and only then replaces the clip with `MoveFileExW(MOVEFILE_REPLACE_EXISTING |
  MOVEFILE_WRITE_THROUGH)` (atomic on the same volume; returns once the rename is on disk),
  retried for up to 2 s while another program holds the file. A flush that fails leaves the
  clip untouched. After a power loss the clip is therefore either the old file or the whole
  trimmed one, never a renamed file whose data was still in the cache (as far as NTFS
  guarantees; not tested with a real power cut).
- **Trimmed, but the library row not updated.** If the file was replaced but the row update
  fails, the error says so (`[trim-library] The clip was trimmed, but …`), and the player shows
  the clip as trimmed (reloads the file, handles at the ends) instead of "Could not trim". A
  rescan corrects the length and size.
- **The same busy rules as a mix change.** The trim takes the library's rescan/move lock
  (waiting up to 2 s, then "The library is busy…"), so the update install waits for it too;
  it is refused while the clip is exported or clips are moved.
- **The library row is updated in place** (`replace_clip_file`: same id, name, path, game,
  date, tags and tracks; new length, size, thumbnail). The Editor draft is discarded once the
  file is replaced (the UI asks first when there is one).
- **The player's own controls.** The browser's controls could not show trim handles or stop at
  an end, so the bar is ours: timeline (playhead and handle sliders with keyboard steps and
  labels), play, time, volume and mute, full screen of the video and bar together. Play stops
  at the end handle using `requestVideoFrameCallback` when available (`timeupdate` only fires
  about 4 times a second).

### Deferred / known limits

- **Frame-exact trim** needs a re-encode around the start; left to the editor.
- **The volume** is not remembered between clips (as before).
- **A rescan or a mix change that starts during a trim** waits for the lock; a trim that finds
  them running waits 2 s and then is refused rather than queued.
- **The export of the same clip** is refused by the backend (`refuse_if_exporting`) only when
  the export started first; the Editor cannot be opened during a trim, so the reverse order
  cannot happen through the UI.
- **A clip another program keeps open for long (review N-m2).** The replace uses `MoveFileExW`
  (for its write-through), which cannot replace a file another program holds open even with
  delete sharing; after 2 s of retries such a trim says the clip is in use. Accepted for 1.1.0.

## Screenshot hotkey (2026-12-14)

Design: `docs/superpowers/specs/2026-12-14-desktop-trim-screenshot-design.md`, section 3.

### How it is built

- **Two named hotkeys on one path.** `hotkey.rs` holds a slot per `HotkeyId` (`Clip`,
  `Screenshot`) with the same parsing, registration, suspension (recording a new hotkey in
  Settings suspends both) and status (`problem`, `screenshotProblem`). One Raw Input watcher
  serves both mouse hotkeys. The same combination is refused in both directions
  (`hotkeyClash`, the previous value kept). On a shared mouse button with different
  modifiers (`Mouse4` and `Ctrl+Mouse4`) only the one whose modifiers are held, the one with
  more of them, fires.
- **What is captured** is decided on the hotkey's path from the engine's state
  (`Engine::screenshot_target`): the recorded screen during desktop capture (filed under the
  game a clip would be filed under), the game's window while a game is recorded (also while
  paused in the background), else nothing. Nothing else runs on that path: the press is queued
  with its time.
- **Windows Graphics Capture in our process, one frame.** A free-threaded frame pool of one
  buffer, the session without the capture border (`IsBorderRequired(false)`, refused silently
  on Windows 10) and with the pointer only for a screen; the first frame is copied to memory
  and the session closed. A window's frame is cropped to its client area (the game's picture,
  as the recorder records it). The Direct3D device is made when the worker starts, so the
  first press does not pay for it (measured on a test window: about 0.2 s once, then 17–19 ms
  from the call to the frame in memory; a 3440x1440 screen 25–30 ms).
- **Fallback:** when WGC is not available for the target (not supported, the item or session
  cannot be made), FFmpeg takes one frame of the recorder's source (`gfxcapture` of the window
  on Windows 11, `ddagrab` of the screen otherwise) as PNG into a temporary file. FFmpeg does
  not exit by itself after a window's frame when the window does not change, so the file is
  watched and FFmpeg stopped once it holds a whole picture (0.5–0.7 s). A capture that ran
  but failed (window minimised or gone, no frame within 1.5 s) is reported, not retried with
  FFmpeg.
- **Off the hotkey's path, in order.** A capture thread and a writing thread with queues of 2
  each; a press or frame that does not fit is dropped with a log line. Panics in either are
  caught. Writing converts, encodes PNG (fast compression) and creates the file with
  `create_new` (" (2)" … on a taken name), so nothing is overwritten.
- **HDR.** On a screen in HDR mode the frame is taken as 16-bit float scRGB and mapped as
  Windows shows SDR content there: the SDR white level (from `DisplayConfigGetDeviceInfo`,
  200 nits if unknown) becomes white, everything below keeps its exact tone, the sRGB curve is
  applied. Brighter highlights are scaled down on their brightest channel, so they become
  white without changing hue.
- **Not library items.** Rescans only look at `.mp4` files directly in game folders, so
  `Screenshots` folders are ignored (tested). Moving the clips folder takes folders that hold
  clips or a `Screenshots` folder with pictures, so screenshots of games without clips move
  too. A screenshot is refused (with a message) while the clips folder is being moved.

### Deferred / known limits

- **HDR highlights are clipped to white** rather than tone-mapped; an HDR picture format (JXR,
  or PNG with HDR metadata) is not offered. Not checked on a real HDR screen by the agent.
- **The FFmpeg fallback's picture** is whatever FFmpeg's `hwdownload,format=bgra` gives; on an
  HDR screen it is not converted with the SDR white level.
- **A window that changes its client area while captured** (a resize at that moment) may be
  cropped to the old size; the whole frame is kept when the rectangles do not fit.
- **Dropped presses** (a burst during a slow write) show "Screenshot not saved: the
  screenshots before it are still being saved…" in the app (no sound or card); each press that
  is served gets its own sound and card.
- **A key that is no current hotkey (review M8).** Before 1.1.0 any registered key saved a
  clip, so an old clip key that Windows would not release still saved. Now a key is matched
  against the current hotkeys and an unknown one is only logged. Kept on purpose: with two
  hotkeys an unknown key cannot be told apart (it may be the old screenshot key), and a key the
  user replaced should not act any more; the failed release is logged when it happens.
- **A move and a screenshot.** A screenshot reads the clips folder and whether a move runs
  inside `MoveFence`; a move waits at that fence after marking itself as running, so a
  screenshot being written into the old folder is copied by the move and later ones are
  refused until it ends.
- **The Direct3D device** is made again only when it was lost (`GetDeviceRemovedReason`); a
  failed capture of a minimised window keeps it.
- **Real game names** in older test fixtures (detection, Steam manifests, library, game rail,
  Settings tests) are not replaced in this round; the 1.1.0 tests (screenshot, clips-folder
  move, Player, Toasts, App) use invented names.
- **The busy message during an audio change (review M11)** is not changed: it already names
  the audio change, and the Player can no longer overlap a trim with one.
- **Screenshots are not shown in the app** (no gallery); Show in folder opens Explorer.

## Import from Medal (2026-12-14)

Design: `docs/superpowers/specs/2026-12-14-desktop-trim-screenshot-design.md`, section 4
(the simple version). Research: `.superpowers/sdd/2026-12-12-overworld-clipper/medal-import-research.md`
(local); where it proposed more, the design won.

### How it is built

- **Where it is.** The design says "Settings → Library"; Settings has no Library section, so the
  entry is in **Storage**, under the clips folder (the import writes there).
- **Read-only on Medal's side, by construction.** Medal's files are opened only through
  `medal_import::copy::open_read_only` (read access, sharing read/write/delete, sequential
  scan; no create or truncate flags), so Medal can keep writing, renaming or deleting its own
  files during an import. Only `store\settings.json`, `clips.json` and `game.json` are read
  under `%APPDATA%\Medal` (never `user.json`, cookies, Local Storage or the databases). A test
  snapshots a synthetic Medal tree (names, sizes, created and modified times, read-only
  attributes, SHA-256 of every file) before and after a full, a cancelled and a failed import.
- **Copy, check, rename.** Each clip is copied to `.overworld-import-<pid>-<n>.tmp.mp4` in its
  game folder (a name the start-up sweep removes and rescans skip), refused if the source's
  size or time changes during the copy, synced, given the source's modified time, then
  probed with FFmpeg (a video stream and a duration; the copy, not Medal's file, is read).
  Under the library lock and the saver's name lock it is renamed into place with
  `MoveFileExW` without replace (collisions get " (2)" as for any clip) and added to the
  library with its import record in one transaction. A cancel or failure deletes the
  temporary file; nothing is left in the library.
- **The library records origin and imports** (schema v2): `clips.origin` (`medal` or null)
  and an `imports` table (source kind, source key = Medal's clip uuid or name/size/time,
  name, size, time, destination path, clip id `ON DELETE SET NULL`). A trigger keeps the
  destination path with the clip's path through renames and folder moves; a rescan that
  finds an imported file again (after the library was rebuilt) gives it back its origin. A
  re-run skips any source with a record, also when the clip was deleted in Overworld.
- **Which clips.** From Medal's list (tolerant parsing: unknown fields ignored, any field may
  be missing, deleted entries, projects, renders and screenshots left out), joined to the
  `.mp4` files directly in `<folder>\Clips\<Game>\` by full path, else by a unique file
  name. Without a readable list (three tries), the folders alone: folder name = game, time
  from Medal's file name (`MedalTV<Game><yyyyMMddHHmmssfff>`, local time), else the file's.
  A file modified in the last minute, or larger than the list says, is "still being written"
  and skipped; an empty file and one FFmpeg cannot read are skipped with reasons.
- **Cloud-only and gone.** A listed clip without a file counts as cloud-only unless Medal
  marks it as only on this PC (`Status: local`): those were deleted from disk and are counted
  separately ("… have no file any more and are not in Medal's cloud"), not listed one by one
  as skipped. Entries whose path is in another folder are not counted for this folder;
  entries without any path count for the folder Medal's settings name.
- **Names and dates.** Medal's title unless empty or "Untitled" (the default), else the
  library's usual `<game> <date> <time>`; the date is Medal's `TimeCreated`.
- **Games without a confirmation screen.** Installed games (Steam/Epic catalogue) by
  normalised name (also Medal's alternative name), then games in the library, then the Steam
  store search: at least 1 s between requests, 2/5/10 s back-off on HTTP 429 then no match,
  other failures no match, exact normalised name only; a match keeps the library's name for
  a known app id. Else `folder:<name>` under Medal's name, no artwork. Medal's desktop
  category goes to the Desktop entry. Each game is chosen once per run; artwork is fetched
  once per matched game through the theme pipeline (also for games not installed).
- **Gates.** One import at a time; refused while the clips folder moves (and a move is
  refused during an import); waits up to 5 s for a running rescan; counts as busy for the
  update install and FFmpeg changes. FFmpeg is required (every clip is probed). While the
  recorder is buffering, the copying thread runs in Windows' background mode (low I/O and
  CPU priority) and returns to normal afterwards.
- **Hidden features are refused in the backend too.** `editor_open`, `editor_export` and
  `set_clip_mix` refuse an imported clip ("[import-unsupported] …"); the UI does not offer
  them (no Edit button or menu item, no track switches).
- **Thumbnails for clips a rescan adds.** A rescan that changed the library now starts the
  thumbnail/duration fill in the background when FFmpeg is present (before, only start-up
  and FFmpeg's arrival did). Each clip is tried once per run of the app, so a file FFmpeg
  cannot read is not read again on every window focus.

### Deferred / known limits

- **Cloud-only clips** are counted, not downloaded (no Medal account or API is used).
- **Medal's screenshots, edits/projects, renders, audio conversion, other recorders, a
  match-confirmation screen and checksums** are out of scope (design non-goals).
- **No per-clip retry list**: a skipped or failed clip is retried by running the import again.
- **The store search runs during the import**, not in the preview, so the preview's game
  count is Medal's games, not Overworld's matches.
- **Free space** is checked before the start (new clips + 2 GiB) and before each file
  (file + 512 MiB); a drive filled by something else between those checks fails that copy
  cleanly.
- **Edits** were added later (section 5 of the design; see "Medal import: the Edits folder"
  below); screenshots, editor projects and renders stay out.
- **The FFmpeg test's HEVC clip** needs a working HEVC encoder in the bundled build; the
  software one (`libkvazaar`) crashed on the agent's PC and `hevc_mf` failed, so the test
  falls back to the hardware encoders, else a second H.264 clip.
- **Only the folder the user picked is checked for overlap (review N-m8)**, not Medal's own
  capture folder around it, so a clips folder beside the picked folder inside Medal's capture
  folder is allowed. Left for a later round.
- **A crash after a clip was added counts it as failed (review N-m9)** (for example while its
  thumbnail is made); it is in the library, and the next import lists it as already imported.
  Left for a later round.

### Review fixes (2026-12-14, review 110-b)

- **Folder overlap is checked on the resolved folders.** Both folders are resolved
  (`fs::canonicalize`: links, junctions and drive aliases; `\\?\` removed; `..` and `/`
  handled) and compared component by component ignoring case; as a backstop each folder's
  volume serial number and file id is looked for among the other's ancestors. Same folder,
  inside or around: refused, at the preview and again at the import. Tested with slashes, a
  trailing separator, upper case, `\\?\`, `..`, an 8.3 short name and a junction; `subst` and
  mapped drives are not created in tests (they change the machine's drive letters) and rely on
  the same resolution and the identity backstop.
- **No byte slicing of names; a crash inside one clip's import does not hang anything.** The
  clip is reported failed ("An error inside Overworld stopped the import here"), the rest is
  counted, background priority is switched off by a guard, and `flow::start` catches anything
  else as a refusal.
- **The summary always adds up**: imported + already imported + skipped + failed + not started
  = clips found, for a full run, a cancel between files or mid-file, the drive filling, and a
  crash; after a stop the rest is sorted into those categories.
- **Medal's id decides "already imported"** (owner ruling on M2): a clip Medal changed in place
  keeps counting as imported. Two files never share one list entry: a file at the entry's own
  path takes it; a file elsewhere takes it by name only when it is the only such file.
- **"In use"** now means modified within a minute either way (clock skew); an older file is
  imported whatever size Medal's list gives (the copy still refuses a file that changes).
- **Source errors keep their reason**: a sharing violation or a change during the copy is
  "Medal may still be writing it"; anything else says "It could not be read (...)".
- **Names are fitted before copying** (shortened at a character boundary so the path stays
  within 250 characters, collision suffix included); a game folder too deep for any name is
  skipped before anything is copied. A name is taken only if no file *and no library row* has it.
- **A copy left by a crash between the rename and the database** (a file with the source's
  size and modified time at the clip's name, with no record) is taken over by the next import
  instead of copied again.
- **Background mode is checked every chunk**, so a recording that starts during a long copy
  lowers it at once. FFmpeg's probe and thumbnail children are not lowered; the dialog says
  only "While a game is being recorded, copying runs at low priority."
- **Artwork lookups are paced** with the store search (one request a second) when the game has
  no Steam app id (the theme pipeline then searches by name). That pipeline has no 429 back-off
  of its own; a 429 there only means no artwork for that game.
- **The import refuses to go on without Medal's list** when the preview had read it
  ("[import-list] … try again in a moment"); the preview and the summary say when titles and
  dates come from the files.
- **The dialog can be left and reopened**: the running import and its outcome live in the
  dialog's module, so reopening shows the progress (and Cancel), or the summary that arrived
  meanwhile until it is closed. A progress subscription that fails no longer leaves the dialog
  stuck. (A window reload loses this; the import itself still finishes.)
- **Thumbnail fill**: a request while it runs makes it go round once more; a file modified in
  the last minute is left (not marked as tried) and the fill comes back after a minute. A file
  dated more than a minute in the future (clock skew) counts as finished, so the fill does not
  wait for it forever.
- **Limits on what is read**: `settings.json` 1 MiB, `clips.json`/`game.json` 64 MiB, a store
  reply 1 MiB; clip times outside 2010–2100 are ignored (the file name's or file's time is used).
- **Origin on rescan**: a re-found file gets the Medal origin only if its size matches the
  record; a clip the user deleted no longer names a place in its record. An orphan record's
  path is not moved by a later clips-folder move (the size check keeps a wrong match unlikely).

### Last fixes before 1.1.0 (review 110 fix rounds)

- **The import summary** has a line for clips never tried after an internal stop ("N were not
  tried. Run the import again…"), so its lines add up to the total.
- **A failing library during the import's name search** fails that clip ("could not be added to
  the library") at the first failed check, instead of searching for a free name forever while
  holding the library's locks.
- **A file id of 0 or "none"** (some network shares) is not used as a folder's identity, so
  only the resolved paths decide whether Medal's folder and the clips folder overlap.
- **A Trim press during an audio change** (the change started while the Editor draft was
  checked) shows "Could not trim the clip: an audio change started first…" instead of doing
  nothing.

## Medal import: the Edits folder (2026-12-14)

Design: `docs/superpowers/specs/2026-12-14-desktop-trim-screenshot-design.md`, section 5.
Review fixes (review of 50d8924) folded in below.

### How it is built

- **Which files.** The video files directly in `<Medal folder>\Edits`. When the chosen folder
  is a `Clips` folder with `Edits` beside it, its parent is used as Medal's folder (so edits
  are not left out); a `Clips` folder without `Edits` beside it is used as chosen. MP4s are
  imported like clips (same read-only copy, skip rules, idempotence, mark and hidden
  features); other video containers (`mkv`, `mov`, `webm`, `avi`, `m4v`, `wmv`, `flv`, `ts`,
  `mts`, `m2ts`) are listed as skipped ("Overworld imports MP4 video files only."); other
  files, subfolders and hidden files (leading dot, or Windows' hidden or system attribute)
  are left out. Medal's own folders (`Edits`, `Screenshots`, `Temp`, `editor`,
  `Video-Editor`, `.Thumbnails`, `projects`, `Imported`) are never game folders, also when the
  chosen folder has no `Clips` folder.
- **Joining Medal's list.** By full path, else by a unique file name **within the same kind**:
  a file in `Edits` only to an entry whose path is in an `Edits` folder, a clip only to an
  entry outside one. So an edit named like a cloud-only clip never takes that clip's entry
  (which would make the clip, once downloaded, count as already imported). An `Edits` entry in
  Medal's list is an ordinary clip entry, not a render.
- **Counts.** `ImportPreview.edits` / `new_edits` and `ImportSummary.edits` /
  `imported_edits` count edits inside the clip totals, which still add up on every way an
  import ends (tests cover a full run, a re-run, cancels before, during and after the clips,
  a filling drive and a crash, each with edits).
- **The game, in four steps** (`medal_import::edits`): (1) Medal's list when its entry names
  a game; (2) the squashed name from the file name (lower case, letters and digits only)
  looked up among the squashed names and other names of Medal's game list, the `Clips`
  folders, the library's games and the installed games (squashed once per run). Names are
  compared whole, so every match has the same length. Each entry of Medal's game list is a
  game of its own: two list entries matching is a tie, which is no match (step 3), also when
  one's other name is the other's name. Folders, library and installed games carry no identity
  beyond their name: when exactly one list entry matches they are that game (the list entry
  is taken, with both names, so an edit gets the same game as that game's clips; on the
  owner's PC Medal lists a game under one name and names its folder after the other); with no
  list entry the first match is taken. (3) The squashed name split into words and matched as
  a Medal game name (installed, library, store search); (4) the "Medal edits" entry
  (`folder:medal edits`), without artwork. Lookups through `games::choose` are cached per
  name pair, so a split name equal to a Medal game's name asks the store once.
- **Trailing digits.** The timestamp's length is known per pattern: 17 for plain names
  (Medal's `yyyyMMddHHmmssfff`, as its clips are named), 14 for trim edits. A run at least that
  long loses exactly that many from its end, the rest belongs to the game name; a shorter run
  is removed whole. Removed digits are never given back (so "X 4 Y" is never taken for
  "X 4 Y 2"). **Addition:** trim edits are named `MedalTV<Game><yyyyMMddHHmmss>-<unix
  seconds>-tr-edit.mp4` (seen in Medal's list on the owner's PC; the design's description
  does not have the suffix); only that suffix at the end of the name is recognised.
- **Dates and titles.** Medal's list when it has the edit, else the file's modified time (an
  edit's name holds the time of the clip it was cut from), and Overworld's usual name.
- **No byte slicing.** Names are handled by characters (`str::get`, ASCII-only digit runs);
  a test runs over 100 000+ generated names with multi-byte letters, combining marks and
  other-script digits.

### Deferred / known limits

- **The preview's game count** for edits uses Medal's games, its folders and the library, not
  installed games or the store (those are looked at during the import); edits only those
  could place are counted with "Medal edits" as one game.
- **Splitting follows the stated rules only**, so a name like `Moss3DLantern` splits as
  "Moss3 D Lantern" and will usually not be found in the store; it then goes under
  "Medal edits" unless the game is already known (step 2 needs no splitting).
- **A shorter digit run is removed whole**, so a plain edit name whose timestamp has fewer
  than 17 digits loses a game name's own final digits ("X 2" is then looked up as "X").
- **Not seen on real edits**: the owner's `Edits` folder was empty; the rules were checked
  on the real clip names (same naming) and on Medal's one list entry for an edit (counts in
  the implementer report).

## Clip loudness normalisation (2026-12-14)

**Decision (the owner's, design `docs/superpowers/specs/2026-12-14-audio-loudness-design.md`
sections B and C; target −23 LUFS by the owner, not the −16 of the research).** Each saved
clip's mix is brought to −23 LUFS integrated with one gain, in the background after the save.

### How it is built

- **Rule (`loudness::plan`).** `ebur128=peak=true` over the mix as it is (a:0) gives the
  integrated loudness I and the true peak TP. Gain g = min(−23 − I, +15). Nothing is written
  when I < −45 LUFS (near silence) or |g| ≤ 0.5 LU. A boost is capped so that TP + g ≤ +5 dBTP
  (at most 6 dB of limiting); if TP + g > −1 dBTP a limiter is added after the gain
  (`alimiter=limit=0.841395:level=0:attack=5:release=50:latency=1`, i.e. −1.5 dBFS sample
  peak, leaving room for AAC's overshoot; measured on the clipping-prone clip: −1.5 dBTP
  after encoding). `latency=1` keeps
  the mix in time with the video (measured: beep onsets identical to the source track).
- **Writing.** The mix is rebuilt from the clip's own source tracks with the recorder's mix
  recipe (`mix_chain`: `amix … normalize=0`, safety `alimiter` 0.97) plus `volume=G dB` and the
  limiter, then AAC 192k as recorded; `-c:v copy` and `-c:a copy` for the source tracks,
  `-map_metadata 0`, titles and default disposition as written by the recorder,
  `+faststart`. Rebuilding from the sources (rather than re-encoding the old mix) avoids a
  second AAC generation; it is the same graph the remix uses, so the result equals "the mix
  as recorded, times g". Imported (single-track) clips have that track re-encoded with
  `anull` + gain instead, with their own title and file metadata kept.
- **Checks before the replace.** The result is probed (video present, the same audio titles in
  the same order, length within 0.25 s) and measured again; if it is more than 6 LU from what
  the rule expected, it is thrown away (`[normalise-check] …`, the clip unchanged). Video
  and source tracks are identical by construction (stream copy; the FFmpeg tests compare the
  packets' MD5). Since the final round also: the file's box layout and index, and both ends
  of the copied streams packet for packet (see "Final fix round", N1).
- **Replace.** `trim::replace_file` (flush, creation time kept, `MoveFileExW` with
  write-through, retries on a sharing violation). Before it, under the library gate: the row
  must still point at the same file with the same tracks, the file must have the same length
  and modified time as when the job started, and the clip must not have become busy;
  otherwise the result is dropped and the job retried later.
- **Queue (`loudness::queue`).** One worker thread, one job at a time. Saves only push an
  entry under a short mutex; the worker holds no lock while FFmpeg runs and takes the
  library gate only for the final check-and-replace (milliseconds). Proven by a test with a
  real `job::run` whose FFmpeg takes 1.5 s: `add_clip` + `enqueue` take as long while it runs
  as with an idle queue. FFmpeg for the job runs at below-normal CPU priority, very low I/O
  priority (`NtSetInformationProcess(ProcessIoPriority)`, tested by reading it back) and low
  memory priority.
- **Who waits for whom.** Trim, the track switches, rename, delete and an Editor export
  `hold_clip` (stops a running job on that clip at once, keeps it from starting, the job
  runs again after); a clips-folder move `pause`s the whole queue; the clip open in the player
  or the Editor (`set_open_clip`) waits unless the player let go of its file for the
  "Normalise" button; a clip open in another program (sharing violation) is `Deferred` and
  retried after 2 s, 4 s, … up to 5 minutes, never failed. The update install's library gate
  counts a running job as busy; quitting (and the update install) cancel it and wait at most
  3 s. A leftover `.overworld-loudness-<pid>-<n>.tmp.mp4` from a crash is removed by the
  start-up sweep of recorder temporaries; rescans and moves skip such names.
- **Library.** Schema 3: `loudness_normalised`, `loudness_before`, `loudness_after`. Old
  databases migrate in place (columns default to "not normalised"). Rescans, renames, moves
  and trims keep the state (a trim copies the stream, so a normalised clip stays normalised; its
  loudness may drift a little, accepted by the design). A clip without sound is recorded as
  normalised with no values ("No sound"), so it is not offered again.

### Choices made here

- **Remix normalises in its own run, not via the queue.** When the setting is on, the
  track switches measure the new mix (from the sources, before writing) and write it with the
  gain in one FFmpeg run: one measuring pass more (about a second for a short clip). Through the queue the player, which lets
  go of the file only for the remix, would hold it again right after, and the job would wait
  until the player closes: the user would hear the un-normalised mix first and the clip would
  change again later.
- **The Editor export normalises in its own run.** After the render and before it is put into
  the library, the render's mix is normalised (`Rendered::normalise_mix`, cancellable with the
  export). The edit's tracks all feed its mix with their gains, so rebuilding the mix from them
  is the Editor's mix times g. The result then arrives normalised (also when replacing the
  original); a failure of only this step keeps the edit as rendered and logs it.
- **Imported clips are offered "Normalise".** It fell out of the same path cleanly (one track,
  `anull` instead of the mix chain); only the mix chain differs. They are not queued at import
  (the owner asked for the action, not a batch).
- **Re-found files are "not normalised".** A clip whose row was lost and is found again by a
  rescan has no marker in the file, so it shows "Not normalised"; normalising it again only
  measures it (already on target: nothing written).
- **Failures of background jobs are logged, not shown.** A toast appears only for a
  normalisation the user asked for from the clip menu (the player shows its own message).

### Measured (synthetic clips, bundled FFmpeg n9.1, this PC)

| Clip | Before | After | Time |
|---|---|---|---|
| quiet 3 tracks (one not mixed), 12 s 320×180 | −33.4 LUFS, −22.8 dBTP | −23.0 LUFS, −12.5 dBTP | 1.6 s |
| loud 2 tracks, 10 s | −2.7 LUFS, −0.2 dBTP | −23.0 LUFS, −20.5 dBTP | 1.5 s |
| clipping-prone (noise + clicks) | −28.1 LUFS, −4.2 dBTP | −25.0 LUFS, −1.5 dBTP (limited) | 1.5 s |
| imported single track, 10 s | −34.7 LUFS | −23.0 LUFS | 1.2 s |
| nearly silent / on target | −66.7 / −23.0 LUFS | unchanged, byte for byte | 0.4 s |
| 120 s 1080p60, 3 tracks, 304 MB | −28.0 LUFS | −23.0 LUFS | 35 s |

### Deferred / known limits

- No batch "normalise all"; no user-selectable target; separate tracks are not normalised.
- The 2-minute case is dominated by reading and writing the whole file; a clip saved right
  after another waits its turn (seconds), which is invisible except in the Player's state.
- With real games: NOT RUN — owner rows L1–L9 in the manual checklist.

### Review fixes (2026-12-14, review-audio I4–I7, M4, M5, M9, M10)

- **I4, a clip held open.** Before writing (since N6: after measuring), the job opens the clip for deletion,
  sharing everything (`job::replaceable`): Windows refuses exactly when another program has it
  open without allowing a rename or delete, which is what makes the replace fail. It waits up
  to 2 s for a player that was just told to let go. Refused: the job waits without work. A
  verified, flushed result whose replace was refused (opened meanwhile) is kept (`job::Kept`)
  and the next try only replaces it, if the clip's path, mix and size/modified time are
  unchanged; it is removed when the job is dropped, at shutdown, or by the start-up sweep.
- **Bounded retries.** Waits for something in the app (a move, its export, the player) cost
  nothing, end with a nudge and are not counted. Every other wait (in use, no room, changed
  meanwhile, library busy, FFmpeg missing) counts: at most **6 tries**, 30 s, 2, 5, 15 and
  40 minutes apart (62.5 minutes), then the job is dropped with one log line; the clip stays
  "Not normalised" and the action stays offered. A nudge does not hurry a counted wait (that
  is what bounds it in time); asking again from the action does.
- **I5, disk space.** Free space on the clip's drive must be at least the clip's size plus
  **2 GiB** (`job::SPACE_MARGIN`), fixed and generous so the recorder's buffer and further
  saves on the same drive keep their room (2 GiB is several minutes of the buffer at the
  highest bitrate). Checked before measuring, so a full drive does no work at all (a clip
  already on target is then also left "Not normalised" until there is room: accepted). *Changed
  in the final round (N6): checked after measuring, only when a write is needed.* The
  Editor export checks the same before its normalising step and keeps the edit as rendered
  when there is no room.
- **I6, the Editor export.** Done the minimum way: the normalising step runs at normal
  priority and is the export's last, labelled phase (the bar's last 15 %, "Normalising the
  loudness… x %"). Putting the gain into the render itself was not done: it needs the edit's
  audio graph measured before the render (a second graph builder over trims, gains and
  fades), a larger change than this fix; with the cheaper job below the phase takes seconds.
- **I7, the Player.** The `queued` event after a wait and a `dropped` after giving up carry the
  user's message (`ClipLoudnessEvent.message`, its shape unchanged). The Player's wait ends on
  them, plays the clip again, unlocks trim and the mix, and shows the reason; it also ends
  after 5 minutes without an answer. A wait takes back the Player's release, so the job then
  waits until the Player closes. A request from the clip menu shows the reason as a toast.
- **Job cost (M10).** Measured on the 120 s 1080p60 3-track clip (304 MB), just written (as
  after a save; the test copies it first), on this PC, which was also running another
  engineer's tests (numbers vary a lot):
  - before, the job's own steps: probe 1.7 s, measure 2.6 s, write with `+faststart` at very
    low I/O priority 22.9 s, probe 0.3 s, measure the result 1.6 s, replace 0.1 s: 29.1 s
    (another run 44.7 s);
  - the cause: very low I/O priority while Windows writes back the just-written clip (and,
    in the app, the buffer); the same steps at normal priority take 1–4 s each. Repeated
    writes at low priority: `+faststart` 7.0–110.8 s, index in reserved room 2.5–30.9 s; at
    normal priority all three variants 3.6–5.0 s (the second rewrite is cheap from the cache);
  - after, low priority: probe 0.3, measure 1.7, write 2.7, probe 0.2, two 6-second windows
    0.4 + 0.4, flush 0.0, replace 0.1: **5.8 s**; normal priority: **8.3 s** in the same run
    (noise). The changes: low priority only while recording; one write, with the index in
    room reserved at the front (`-moov_size`, the original's index plus a quarter, at least
    64 KiB; if FFmpeg says it is too small, written again with `+faststart`), so the moov is
    still before the media for the player, the hover preview and the Editor; the second full
    measuring pass replaced by a 6-second window of the original and of the result when the
    result is predictable (one gain, no limiter, a clip of 12 s or more, a window that is not
    near silence): the difference must be the gain ±1 LU, and the stored "after" is the
    measured loudness plus the gain. With the limiter, short clips or a quiet middle the whole
    result is measured as before. The clip is still replaced only in the final swap.
- **M4.** The result is flushed before the library gate is taken; under the gate only the
  checks and the rename.
- **M5.** A save's job is skipped (dropped) when it starts after the setting was turned off;
  jobs the user asked for run regardless.
- **M9.** The real game name in `library/loudness_tests.rs` is gone (paths derive from the
  helper's own folder).
- **Skipped:** M6 (remix cost under the gate; it now also gets the cheaper write and check,
  not measured separately); M7 (an imported file's data, timecode or cover-art streams: Medal
  clips carry only video and one audio track; mapping unknown streams can make the write fail
  where it works today, and refusing would withhold the action; left as it is); M8 (no new
  tests for `host.rs`'s busy logic or the `app.rs` hold/pause wiring: they need a Tauri app);
  M1–M3 belong to part A (live capture), fixed separately.

### Final fix round (2026-12-14, re-review N1–N11 and the live check)

- **N1, a reserved index room that was too small never replaces anything.** Three independent
  guards, for the job, the track switches and the Editor export alike (all go through
  `loudness::write_checked`):
  - *FFmpeg's message.* `reserved_moov_size is too small` in the write's error output voids the
    result whatever the exit status (older FFmpeg versions exit 0), and the write is done
    again with `+faststart`; that write printing it too is a failure. The bundled n9.1 exits
    **−22** (`Error writing trailer: Invalid argument`) after
    `reserved_moov_size is too small, needed 27873 additional`, and its file has an intact
    `moov` followed by media bytes read as a box of 2 GB (`the_bundled_ffmpeg_fails_…`).
    `-xerror` is not added: it does not change n9.1's answer here, and it would turn one
    damaged audio frame in a clip (which FFmpeg skips) into a failed normalisation.
  - *The file's own layout (`loudness::layout`).* Before anything else looks at the result, its
    top-level boxes are walked: exactly `ftyp`, `moov`, any `free`/`wide`, then one `mdat`
    ending at the last byte (32- and 64-bit sizes; a box without a size, stray bytes or a box
    running past the end are refused), and every chunk offset of every track (`stco`/`co64`)
    must lie inside that `mdat`'s data. An index that ran over its room cannot pass: the walk
    finds the next box where the index ends, past the first chunk the index points at, or no
    valid box at all. Cost: 2 ms (120 s clip), 8 ms (10 min, 1 MB index).
  - *The media's ends.* The first 300 packets (5 s of 60 fps video, 6.4 s of AAC; counted, not
    timed, so no timestamp decides the cut) and the last 5 s (`-ss`, relative to each file's
    own start; see "Final fix round 2", F2) of every stream the write copies — the video and the
    separate tracks — are hashed by stream copy (`-f streamhash`, MD5, nothing decoded) in the
    original and in the result and must be equal. An index written over the start of the
    media changes the first packets (the video's first key frame comes first in the file);
    the layout check already proves no chunk of any stream, the re-encoded mix included,
    lies under the index. Chosen over decoding the first and last seconds with
    `-err_detect explode`: decoding is slower and does not provably catch damage (garbage AAC
    often decodes). Cost: **0.4–0.5 s** for four runs (120 s 1080p60 304 MB, either priority;
    10-minute clip 0.47 s).
  - The room's sizing holds for long clips: a 10-minute 3-track clip had a 1,049,437-byte
    index, a 1,311,796-byte room and a rewrite index of the same 1,049,437 bytes (one write).
- **The `clip-loudness` events arrive in order.** The queue hands every event to the app under
  its lock (the app only posts it), so a clip's `running` can no longer overtake its
  `queued` (the live check saw that once in about 20 jobs). Test with a slow event delivery.
- **One log line per finished normalisation**, with the clip's id only (no file or game name):
  `clip 12: loudness normalised from -31.2 to -23.0 LUFS (gain +8.2 dB, limiter off) in
  2.31 s`, or `… on target, left as it is` / `… nearly silent, left as it is` / `no sound`.
  The export logs `export of clip <id>: …`; the track switches `a clip's new mix (audio track
  switches): …` (that function only has the file's path, which names the game).
- **N3.** When the Player's 5-minute wait ends without an answer, it tells the backend again
  that the clip is open (`set_open_clip`, unchanged): `Queue::set_open` with a clip takes back
  any release given for it, also of a running job (the app's busy check reads
  `Queue::is_released`). The job then waits until the Player closes.
- **N4.** A clip-menu request's "Not normalised yet" toast shows once per request: not again
  for the retries' `queued`, nor for the give-up `dropped` if a wait was already told.
- **N5, free space that cannot be read counts as too little.** The job waits (counted, "The
  free space on the clip's drive could not be checked…") and the export keeps the edit as
  rendered. Reason: a full drive would stop the recorder's buffer, which costs a recording;
  a deferred normalisation costs nothing. `GetDiskFreeSpaceExW` works on local, mapped and
  UNC folders and fails only where the folder cannot be reached, where the write would fail
  too.
- **N6.** The replace and space checks now run after the measurement and only when a write
  is needed: a clip on target, nearly silent or without sound is recorded as it is even while
  another program has it open or the drive is full. Cost: a clip in use is measured (≈0.5 s
  for 2 minutes) on each of its tries before it waits.
- **N9.** The export's space message names the clip's drive (the render is beside the clip, so
  it is that drive). When the normalising phase ran but the result came back not normalised,
  the "Edited clip saved" toast says so and that **Normalise loudness** is in its menu.
- **N10.** A clips-folder move (`Queue::pause`) removes every kept result first: they sit
  beside the clips it moves, would keep an old game folder from being removed as empty, and
  are stale once the clips moved. A crash otherwise leaves a kept result only beside its clip,
  where the start-up sweep (every game folder of every folder holding clips) finds it.
- **N11.** See "Recording at full level": the front-only channel result is a once-per-capture
  note, worded neutrally.
- **N2 (fixed).** The level thread skips a device whose sessions cannot be listed; the read
  fails only when every device fails (`volumes::merge_devices`).
- **N8 (partly).** Low priority also while the recorder is paused with the game still
  running. The priority is still chosen once per job: a recording that starts during a job
  of a few seconds does not lower it (changing a running FFmpeg's priority is not worth the
  risk for that window).
- **N7 (skipped).** The normalising phase's bar keeps three steps (measured, written, done):
  the phase takes about 2–3 s for a 2-minute edit; parsing FFmpeg's `-progress` would add a
  second output channel to every run for a bar that moves for seconds.

### Final fix round 2 (2026-12-14, re-review F1–F4)

- **F1, the ends check reads both known `streamhash` line shapes, and `streamhash` is
  required.** Kept `streamhash` (one run per region and file for all copied streams) rather
  than `-f hash`/`-f md5` per stream (one run per stream: up to four times the runs) or
  `framecrc` (CRC-32 per packet, weaker, and its line shape changed too). Each line is keyed on
  the stream index and the MD5: `<index>, <size>, <hex>` (n9.1, `#version: 2`) and
  `<index>,<type>,MD5=<hex>` (earlier releases); the size is not compared (the MD5 covers the
  bytes). `streamhash` is now in the FFmpeg capability check's required muxers, so a user's own
  FFmpeg without it is refused up front, with the other missing components, instead of failing
  every normalisation later. Only n9.1's shape was run here; the older shape is from FFmpeg's
  documentation and is pinned by a unit test.
- **F2.** The end window is sought with a plain `-ss` (relative to each file's start). The write
  (no `-copyts`) moves the copied streams by minus the original's start time, so an absolute
  time named other key frames in the two files when the original did not start at 0 (an import
  from another muxer). Real-FFmpeg test with clips starting at 2.48 s, recorder-shaped and
  single-track: the good result passes, a damaged end still fails (the absolute seek failed the
  good result).
- **F3.** The Player's wait acts only while that Player is still open and showing that clip
  (`mountedRef` and the shown clip's id): a wait that ends after the Player was closed, or
  replaced by another clip's, does nothing, so the backend's open clip stays what the Library
  set (none, or the other clip).
- **F4.** A refused or impossible comparison carries the last three lines FFmpeg printed besides
  the hashes (with the exit status when the run failed), in the `[normalise-check]` reason the
  job logs with the clip's id. The paths of the original and the result are replaced by
  `<original>` and `<result>`.
- **Not done: the Player's "Not normalised" for about 110 ms after a done event.** The
  `clip-loudness` event carries no loudness, so the line has nothing to show until the library
  reloads the clip; fixing it needs either a shared type change (frozen) or holding the
  "Normalising…" state until the new clip arrives (an effect plus a fallback, not a one-line
  ordering change).

## The in-game card over full-screen games (2026-12-14)

**Decision (the owner's; reverses "no window of ours over exclusive full screen", see the
in-game card's fix round 1 above).** When `SHQueryUserNotificationState()` reports
`QUNS_RUNNING_D3D_FULL_SCREEN`, a save or screenshot now gets the in-game card like any other
game; `notice::route` no longer looks at that state. The Windows notification is sent only
when the card could not be shown at all (setting off, no game, window not usable, the page did
not confirm the card in time), never in addition to it. The rule "card only while a game is
detected" is unchanged.

**Why.** Windows suppresses its own notifications in exactly that state, so the old fallback
showed nothing while the game ran. And Windows reports that state also for games whose "full
screen" is composited (full-screen optimisations, flip model), where a topmost window is
visible over the game; routing them to the notification hid feedback that would have shown.

**How the game is kept safe.** Nothing touches the game: its window handle is only used to
ask which monitor it is on. Our window never activates: created with `focused(false)` and
`focusable(false)` (tao adds `WS_EX_NOACTIVATE` and shows with `SW_SHOWNOACTIVATE`), we add
`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` again before each show, and show it only with
`SetWindowPos(HWND_TOPMOST, …, SWP_NOACTIVATE | SWP_SHOWWINDOW)`; it is hidden with `SW_HIDE`
(a window that never was active hands no activation on). It is click-through, and its page
has no window permissions. So the game keeps the focus and is not minimised by an activation
change.

**Log.** The per-save and per-screenshot info line now ends with where the feedback went and
the state Windows reported, e.g. `notice: in-game card (Windows state: d3d-fullscreen)` (names:
`not-present`, `busy`, `d3d-fullscreen`, `presentation`, `accepts`, `quiet-time`, `app`,
`unknown`).

**Cost if wrong.** In true exclusive full screen the card is drawn under the game and not
seen; the sound is then the only immediate feedback (the notification would have been held
back by Windows anyway). An unusual game might react to a topmost window appearing over it
(e.g. drop out of exclusive mode). Either way the Settings switch "Show a notification over
the game when a clip is saved" turns the card off, and saves get the Windows notification as
before. Not yet checked with a real full-screen game (owner rows N6, N6b, N6c in the manual
checklist).

## Recording at full level (2026-12-14)

**Decision (the owner's, design `docs/superpowers/specs/2026-12-14-audio-loudness-design.md`
section A).** Overworld undoes, while it records, the losses Windows adds before its capture
taps the sound, so the game, system and application tracks are the sound at full level:

- **Volume mixer slider.** Each loopback source reads the sessions of what it captures
  (`IAudioSessionManager2` on every active output device; sessions whose process is in the
  captured tree) every 250 ms and multiplies the capture by the inverse of the volume. Only
  playing sessions count when any plays; among them the highest volume is undone (never
  over-boost); cap +30 dB; a slider at zero or a mute is reported (status `mutedAudio`, the
  banner chip) and not boosted. In System mode with a game window (Windows 10, legacy capture)
  the game's tree is used, and the whole endpoint mix is boosted by it (the other programs in it
  with it: the slider exists to make the game quieter than the rest, so they come out relatively
  louder than heard; accepted, since the game at full level is the point). Whole-desktop
  recordings have no game process (target pid 0), so there no slider is undone.
- **Master volume.** System mode only (measured: process loopback ignores it), from
  `GetMasterVolumeLevel` in dB (the scalar is audio-tapered), cap +40 dB; skipped on endpoints
  reporting `ENDPOINT_HARDWARE_SUPPORT_VOLUME` (their loopback may be tapped before the volume;
  not measured). Master mute needs nothing: the loopback ignores it (measured).
- **Ramp.** Linear over 50 ms from wherever the gain is; the first reading applies from the
  first sample.
- **Surround.** The default output device's mix format is read when a loopback starts; with more
  than two channels the capture is opened with that channel count and mask and mixed down in
  Overworld: L = FL + 0.707·FC + 0.707·(BL, SL) (+ the top/centre positions likewise), LFE
  dropped, no normalisation (research §6). Windows' own mix-down is normalised and costs
  10.6–16.5 dB on front/centre content (research §2). If opening with that many channels fails,
  the capture falls back to stereo and the log says so. Stereo devices take the old path
  unchanged.
- **Safety limiter.** Every non-microphone slot is summed without the old ±1 clamp and goes
  through a zero-latency peak limiter (ceiling 0.97 = −0.26 dBFS as the save-time limiter;
  instant attack on the louder channel, both channels alike; 100 ms release). Below the ceiling
  it leaves samples bit-identical. The microphone slot keeps its clamp and chain.
- **Log.** Each source logs `audio level <slot> (…)` when it starts and whenever its line
  changes, at most every 5 s.

**Why the surround path is believed to work, and what is unverified.** Microsoft's documentation
of process loopback (`AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS`, the ApplicationLoopback sample) says
nothing about the channel layout of the tap; the sample uses a fixed stereo format with
`AUTOCONVERTPCM` and notes that `GetMixFormat` "can also" be used. Measured on the stereo
development device (research §2): requesting 6 or 8 channels from process loopback gave the
stereo mix plus empty channels, i.e. the tap carries the device's mix format and Windows
converts from it. On a 7.1 device the device format is 8 channels, so the 8-channel request
should get the game's channels before any mix-down; this is inferred, not observed. Not covered:
a virtual-surround headset that presents itself as a **stereo** device with Windows spatial
sound (Windows Sonic, Dolby Atmos, DTS): there the endpoint is stereo and the spatial renderer
does the work; the log line shows `spatial sound on` so such a report can be recognised. The
fallback if the real device disproves the inference: a measured make-up gain for surround
devices.

**Cost if wrong.** A wrong surround guess makes surround users' clips no better (or, with a
device whose mask is unusual, a channel dropped); the log line shows the layout found. The
compensations are bounded by their caps and the limiter, and a user who wants the game quieter in
clips has no switch for it (the design's choice: always full level; the per-source volumes of
the Editor apply on top).

### Review fixes (2026-12-14, review-audio I1–I3, M1–M3, M8)

The lead's rulings on the review of part A change four points above; where they differ, these
win.

- **Surround is opt-in (I1).** Default, on every device: the stereo request of 1.1.3 for
  process and endpoint loopback, Windows mixing down. Settings, Audio, "Record surround devices
  channel by channel (experimental)" (`audio.surroundCapture`, default off; files without it
  load with it off) asks for the device's layout and mixes down in Overworld. It applies when
  the sources start: `AudioCapture::update` returns false when it changes, so the running
  recording restarts like adding a source (no toast exists for that either; the Settings note
  says so). With it on:
  - the matrix is scaled so that the larger of its left/right sums of weights is 1: fully
    correlated full-scale content in every channel gives exactly 0 dBFS before the limiter
    (worst case before: 7.1 left = 1 + 3·0.707 = 3.121, +9.89 dB; 5.1: 2.414, +7.66 dB). Cost:
    a lone front channel is 9.9 dB (7.1) / 7.7 dB (5.1) down, so the mix-down is only about 3 dB
    louder than Windows' (research §2), not 10–16 dB; normalisation (part B) restores the level
    of the mix, not of the Game track. The limiter is left for the rare overs of the gains;
  - each capture's per-channel peak and RMS are logged (`audio channels <slot>`) for each 2 s
    window of the first 10 s, then once a minute; a window where the front pair is silent
    while others are not, with NaN/infinite samples or a peak above +12 dBFS is logged as a
    warning. A window where only the front pair carries sound is logged once per capture as a
    neutral note (N11, final fix round): a stereo game on a surround device without a virtual
    upmix does exactly that, and so does a stereo mix delivered in the surround layout; the
    levels cannot tell the two apart, and for a lone front channel the mix-down is louder than
    Windows' own (−9.9 against −13.5 dB), not quieter. The meter runs on the capture thread (a few additions per sample, no
    allocation except per reported window) and hands its window over with `try_lock`; the
    supervisor writes the log.
  - In both modes the level line states the device's channels/mask/rate, spatial sound, and
    `capture requested …, granted …` with who mixes down and the setting's state.
- **System mode compensates sliders only as far as everything playing is turned down (I2).**
  The endpoint loopback reads every session on the *default* output device (not every device)
  and applies the `session_gain` rule to all of them: the highest volume among the playing ones
  is undone. The game's slider alone never boosts another program. Because that is safe without
  knowing the game, it now also applies to whole-desktop recordings (game pid 0), which closes
  the spec deviation M3. The chip in System mode follows the game's own sessions only (none on
  the desktop).
- **No Windows reads on the capture thread (I3).** Each loopback source starts a level thread
  (`volumes::spawn`, its own COM apartment) that polls every 250 ms and re-lists devices,
  default device and the process tree every 2 s; it publishes the gain as f32 bits in an
  `AtomicU32` (NaN until the first reading) and the levels through the existing mutex. The
  capture thread only loads the atomic and ramps. A failed read keeps the last gains (neutral
  1 before any) and is logged at most once a minute, with a line when it works again; a panic
  on the level thread is caught and logged, leaving the gain where it was. The thread ends when
  the capture ends (a guard sets its stop flag) and is never joined, so a stuck COM call cannot
  hold up stopping. The only extra COM work left on the capture thread is the device-format
  read before the stream starts, and only with the surround setting on.
- **Level-neutral ordinary path (M1).** The capture thread marks samples it changed (a gain not
  exactly 1, or a mix-down) when it pushes them; the ring keeps the mark (conservatively: every
  sample up to the last marked one). A loopback slot whose tick took no marked sample is mixed
  exactly as in 1.1.3 (`mix`: sum, clamp at ±1) and is bit-identical to it (tested, including
  0.97–1.0 samples and two sources summing over full scale). Marked ticks go through `sum` and the
  limiter. After them a limiter still below 1 only releases (`Limiter::release_only`: fades back
  to 1 over the plain mix, catches no new peaks), so near-full-scale game sound is not held down
  once the boost ends. Found while testing: the limiter's release snapped to 1 only above
  0.99999, which an f32 release step never reaches (it stalls near 0.99986), so after any over
  the old limiter never returned to exactly 1; it now snaps at 0.9995 (a 0.004 dB step).
- **Muted chip (M2).** Shown only when no considered session of the tree is audible; a tree
  still heard from another session gets no chip.
- **Tests (M8).** The level thread's arithmetic (`volumes::next_levels`, failure handling, the
  gain link), the surround request rule and the ring's marks are now pinned by ordinary tests;
  the Windows calls themselves are covered only by the ignored real-device tests.

## Library QoL review fixes (2026-12-15, review-qol I1–I5, M1–M14)

- **Delete all keeps favourites in the backend (I2).** A game's "Delete all clips" calls
  `delete_game_clips(game_id, ids)`: the backend deletes only clips still of that game and
  skips every favourite as it finds it (`DeleteSkipReason::Favourite`, shown as "kept"), so a
  star set after the dialog counted is respected. The lead preferred the backend computing the
  game's clips itself; the counted ids are still sent, but only as an upper bound, because the
  reviewed behaviour "a clip saved while the dialog is open is not deleted" depends on them.
  They can only narrow what is deleted, never decide a favourite.
- **The batch rules are one testable function (I2, M10, M14).** `batch_delete::delete_batch`
  takes the clips' users (loudness queue, Editor) through a trait, the scan/move gate and the
  delete as closures; the app passes the real ones, the tests a stand-in remover (never the
  Recycle Bin). While the app is starting (no loudness queue yet) a batch is refused whole: the
  clip open in the player cannot be known then.
- **One summary, one dialog, one toast (I4, I5, M4).** `lib/deleteResult.deleteSummary` is the
  only wording ("Deleted 3 clips" / "Deleted 1 clip"; "Deleted 2 of 3 clips" when something was
  skipped; reasons always favourite, open, normalising, exporting, not removed, already gone).
  `ConfirmDialog` holds the focus trap for both delete dialogs (WhatsNew, the FFmpeg and Medal
  dialogs keep their own: out of this round's scope). `ToastHost`/`showToast`: the Library and
  the game rail each mount a host, only the first mounted shows the toast, a new one replaces it.
- **The star's name (M5).** "Add <clip> to favourites" / "Remove <clip> from favourites"; since
  the name now says the state, the button no longer also carries `aria-pressed`.
- **A selection checkbox is not a text field.** Escape and Ctrl+A act on the selection while the
  focus is on a card's box (found while testing the "N selected" announcement).
- **Month labels (M14, second point).** The label is made from the month's key (its middle day),
  so a time-zone change after start-up cannot label a section with the neighbouring month.
- **Skipped: M12.** Neither README nor checklist G5 claims "its old place" for a game hidden
  during the first reorder; `order.rs` documents the exception. Nothing to change.

### Re-review fixes (2026-12-15, review-qol N2, N4; N5 left)

- **No older game order in between (N2).** While the rail's own order writes are queued, its
  reloads on game-order-changed, library-changed and clip-saved are ignored (an earlier write's
  event would show the order before the later move); the stored order is read back when the last
  write is stored or fails. A failed earlier write shows its toast but puts nothing back while a
  later one is on its way. With nothing queued, an order changed elsewhere reloads as before.
- **The dialog holds the focus while busy (N4).** `ConfirmDialog` focuses its own box while
  `busy` (its buttons are disabled, and a disabled focused button drops the focus to the page),
  and gives it back to the `data-autofocus` choice when busy ends, so after a refused or failed
  batch Escape and the Tab trap work without a click.
- **Left: N5.** A clip that moved to another game before a game's "Delete all clips" reached it
  is still reported as `NotFound` ("already gone"). A truthful reason needs a new
  `DeleteSkipReason` variant in `types.rs` and `types.ts`, the frozen shared interface, so it
  is reported to the lead instead of changed here. It is rare (a game id changes only through a
  rescan or an import repoint).

### Microphone volume up to 200 % (2026-12-15)

- **Range and meaning.** `audio.micVolume` is 0–200 (still a `u8`; default 100). The gain stays
  linear, `volume / 100`: 100 is the microphone as captured, 200 twice its amplitude (+6 dB).
  Validation rejects values above 200 when settings are saved; a hand-edited larger value that
  loads is treated as 200 by the audio paths (`mixer::gain`, the recorder's and the test's
  atomics), as values above 100 were treated as 100 before. Settings files load unchanged.
- **Where the boost sits.** Where the volume always was: volume, then suppression, then gate,
  in the recorder's writer (microphone slot, so both the Microphone track and the mix get it)
  and in the microphone test (one shared function, `micfx::apply_volume`). Above 100 the slot is
  summed without the ±1 clamp and goes through the safety limiter of the full-level work
  (`level::Limiter`: per-slot state, no allocation or lock, ceiling −0.26 dBFS, transparent below
  it), so the suppressor and the gate never get a clipped signal. The suppressor clamps its own
  output at ±1 and the gate only lowers the level, so the recorded microphone stays at or below
  full scale with every effect combination.
- **The gate's threshold.** The gate compares the level after the volume, as it did for volumes
  below 100; the test's meter shows that same level with the threshold marker, so the threshold
  keeps its meaning against what is shown. A boost raises background noise and voice alike, so
  the user may need a higher threshold — README says so. The limiter acts only near full scale,
  far above the highest threshold (−10 dB), so it never decides whether the gate opens.
  Applying the boost after the gate instead was rejected: the meter (and so the threshold the
  user sets) would not show the boosted level the user wants to judge.
- **Up to 100 nothing changes.** At ≤ 100 the path is `mixer::mix` exactly as in 1.3.0 (pinned
  bit for bit in `micfx` and `TickMixer` tests, also with sources above full scale). After a
  boost is turned down, the limiter fades back to unity over the plain mix
  (`Limiter::release_only`, about 100 ms) instead of jumping; from then on the samples are
  identical again.
- **Live, as before.** A volume change is stored in the recorder's and the test's atomics by
  `AudioCapture::update` / `MicTestControl::update`; no recording restart.
- **UI.** The slider runs 0–200 in steps of 1 (arrow keys as before), shows the value as
  "N %", has a labelled mark "100 % — as recorded" under the middle, and above 100 shows the
  hint "Louder than your microphone delivers; a limiter prevents clipping" (also linked with
  `aria-describedby`).
