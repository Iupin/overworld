# Overworld Clipper Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Windows tray app that detects a running game, themes itself from the game's artwork, keeps a rolling recording through a bundled ffmpeg, saves the last N seconds on a global hotkey, and lets clips be renamed, tagged, filtered and sorted.

**Architecture:** Tauri v2. Rust owns settings, detection, theming, recording, audio, the clip database and the hotkey; each is a module with a narrow interface joined by the shared types in `types.rs`. A React UI talks to Rust only through the typed wrappers in `src/api.ts`. ffmpeg runs as a sidecar process writing 1-second segments that are joined without re-encoding on save.

**Tech Stack:** Rust (stable, 1.99), Tauri 2 + plugins (global-shortcut, dialog, autostart, single-instance, notification, updater, shell), rusqlite (bundled), sysinfo, windows crate, wasapi, image, reqwest, serde, thiserror, tokio; React 18 + TypeScript + Vite + Vitest; ffmpeg 9.x sidecar.

**Spec:** `docs/superpowers/specs/2026-12-12-overworld-clipper-design.md`

## Global Constraints

- Windows only. Windows 11 full experience; Windows 10 2004+ uses monitor capture and whole-system audio.
- Never inject into or open a handle with write access to a game process.
- The app only ever runs its own bundled `ffmpeg.exe` (Tauri sidecar), never one from PATH.
- Encoder order is exactly `h264_nvenc`, `h264_amf`, `h264_qsv`, CPU; chosen by a working test encode, never by card name.
- Defaults: hotkey `Alt+F10`, clip length 30 s (allowed 15–300 s), 60 fps, height cap 1440, Medium bitrate (20 Mbit/s at 1080p60), autostart on.
- Segment length 1 s, one keyframe per second. Clip path: `<clips folder>\<Game>\<Game> YYYY-MM-DD HH-mm-ss.mp4` (local time).
- Audio: the game's audio is always recorded and cannot be removed; the selected microphone and each allowed application (at most 6) are separate sources, each with a fixed slot (slot 0 game, then microphone if selected, then allowed apps in settings order). All K slots travel sample-aligned through one named pipe as a single 2K-channel 48 000 Hz f32le stream; ffmpeg encodes each slot as its own stereo AAC track in the segments. A saved clip has: video, audio stream 0 = the mix (default track), then the K source tracks with titles. New clips mix every track; the per-clip selection is changed afterwards with `set_clip_mix`, which rebuilds only the mix track. On Windows 10 (legacy) the slots are whole-system loopback (label `System sound`) plus the microphone.
- Network use is limited to Steam artwork/store-search requests and update checks. No telemetry.
- Every module's pure logic is test-first. Rust tests: `cargo test --manifest-path src-tauri/Cargo.toml`. UI tests: `npm test`.
- All Rust errors go through `crate::error::AppError`; no `unwrap`/`expect` outside tests and startup invariants.
- Commit after every task with the message given. (The owner's approval of this plan is the instruction to initialise git and commit.)
- UI components use only the CSS variables `--ow-dominant`, `--ow-accent`, `--ow-surface`, `--ow-text` for colour.

## Review Focus

1. Game names with characters Windows forbids or non-ASCII (`Ori: Will of the Wisps`, `ELDEN RING™`, `东方`): the clip folder and file are created and the clip saves. → Task 10, Task 6.
2. Clips folder on a drive that is unplugged or full at save time: the user gets a notification, the app keeps recording, the next save works once fixed. → Task 6.
3. The game window is resized or changes resolution mid-recording: recording continues (restart ffmpeg on size change) and a clip saved across the change plays. → Task 6.
4. Steam library spread over several drives, or a malformed/half-written `.vdf`/`.acf`/`.item` file: valid entries still load; bad files are skipped, never a crash. → Task 7.
5. Silence and sources that come and go: the game plays no sound for part of the clip, the microphone is unplugged, or an allowed app (voice chat) starts or quits mid-game: audio and video stay in sync, the remaining sources keep recording, and the newcomer is picked up. → Task 5.

## File Structure

```
package.json, vite.config.ts, tsconfig.json, index.html
src/                          React UI
  api.ts                      typed wrappers for every command and event
  types.ts                    TS mirrors of Rust types
  theme.ts                    apply Theme to CSS variables
  App.tsx                     routing: Setup | Library | Settings; header
  views/Setup.tsx  views/Library.tsx  views/Settings.tsx  views/About.tsx
  components/ClipCard.tsx  TagEditor.tsx  Player.tsx  GameRail.tsx  HotkeyInput.tsx
  lib/filter.ts               pure filter/sort of clips
  styles.css
src-tauri/
  Cargo.toml, tauri.conf.json, capabilities/default.json, build.rs
  binaries/ffmpeg-x86_64-pc-windows-msvc.exe   (fetched by scripts/fetch-ffmpeg.ps1, git-ignored)
  src/main.rs                 calls overworld_lib::run()
  src/lib.rs                  module list, run()
  src/error.rs                AppError
  src/types.rs                shared types (below)
  src/platform.rs             Windows build number -> CaptureMode/AudioMode; foreground window; window size
  src/settings.rs
  src/detect/{mod.rs,steam.rs,epic.rs,catalogue.rs,matcher.rs,watcher.rs}
  src/theme/{mod.rs,palette.rs,artwork.rs}
  src/encoder.rs
  src/recorder/{mod.rs,command.rs,buffer.rs,save.rs,supervisor.rs}
  src/audio.rs
  src/library/{mod.rs,db.rs,names.rs,rescan.rs}
  src/hotkey.rs
  src/commands.rs             #[tauri::command] functions only; no logic
  src/app.rs                  tray, autostart, single instance, wiring of events
scripts/fetch-ffmpeg.ps1
docs/decisions.md, docs/research/, docs/manual-checklist.md, README.md
```

## Team and phases

- **Phase 0 (sequential):** Task 1 (lead dev), then Task 2 (spike) — Task 2 can overlap Phase 1 for teams B, C, D.
- **Phase 1 (parallel, one dev agent per team):** Team A = Tasks 3–6 (needs Task 2 findings for 4–6); Team B = Tasks 7–9; Team C = Tasks 10–12; Team D = Tasks 13–15.
- **Phase 2 (sequential):** Tasks 16–18.
- Each team touches only its own files plus what its tasks list. `types.rs`, `api.ts`, `types.ts` and `commands.rs` signatures are frozen after Task 1; a change needs the architect.
- The documentation agent runs after each phase: appends to `docs/decisions.md` every decision made during the phase (what, why, alternatives), files research under `docs/research/`, and keeps `README.md` current.
- The architect reviews every task before it is marked done.

---

### Task 1: Scaffold, shared types, frozen interfaces

**Files:** everything in File Structure as empty-but-compiling modules; full content for `types.rs`, `error.rs`, `src/types.ts`, `src/api.ts`, `commands.rs` (bodies `todo!()`-free: return `Err(AppError::NotImplemented)`).

**Produces (frozen):**

```rust
// types.rs — all derive Debug, Clone, Serialize, Deserialize, PartialEq; serde rename_all = "camelCase"
pub enum GameSource { Steam, Epic, Manual }
pub struct Game { pub id: String,            // "steam:1145360" | "epic:<AppName>" | "manual:<lowercased exe path>"
                  pub name: String, pub install_dir: PathBuf,
                  pub source: GameSource, pub steam_app_id: Option<u32> }
pub struct CaptureTarget { pub pid: u32, pub hwnd: isize, pub monitor_index: u32,
                           pub exe: PathBuf, pub width: u32, pub height: u32 }
pub enum DetectEvent { GameStarted { game: Game, target: CaptureTarget },
                       TargetChanged { target: CaptureTarget }, GameStopped }
pub struct Theme { pub game_id: Option<String>, pub dominant: String, pub accent: String,
                   pub surface: String, pub text: String,          // "#rrggbb"
                   pub hero_path: Option<PathBuf>, pub cover_path: Option<PathBuf>, pub logo_path: Option<PathBuf> }
pub enum BitratePreset { Low, Medium, High }
pub struct Settings { pub setup_complete: bool, pub clips_dir: Option<PathBuf>, pub hotkey: String,
                      pub clip_seconds: u32, pub max_height: u32, pub fps: u32, pub bitrate: BitratePreset,
                      pub autostart: bool, pub manual_games: Vec<PathBuf>, pub ignored_exes: Vec<String>,
                      pub force_legacy_capture: bool, pub audio: AudioSettings }
pub struct AudioSettings { pub microphone: Option<String>,   // WASAPI device id; None = no microphone
                           pub mic_volume: u8,                // 0..=100, default 100
                           pub allowed_apps: Vec<String> }    // exe file names, lowercase, e.g. "discord.exe"
pub struct AudioDevice { pub id: String, pub name: String, pub is_default: bool }
pub struct AudioApp { pub exe: String, pub name: String }     // an application currently playing sound
pub struct Clip { pub id: i64, pub path: PathBuf, pub game_id: String, pub game_name: String, pub name: String,
                  pub created_at: i64 /* unix s */, pub duration_ms: i64, pub size_bytes: i64,
                  pub thumbnail_path: Option<PathBuf>, pub tags: Vec<String>, pub tracks: Vec<ClipTrack> }
pub struct ClipTrack { pub index: u32 /* 1-based among source tracks */, pub label: String, pub in_mix: bool }
pub struct GameCount { pub game_id: String, pub game_name: String, pub clips: u32 }
pub enum VideoEncoder { Nvenc, Amf, Qsv, Cpu }
pub enum CaptureMode { Window, Monitor }
pub enum AudioMode { Process, System }
pub enum RecorderStatus { Idle, Buffering { game: Game, encoder: VideoEncoder, audio: bool, mic_live: bool, missing_audio: Vec<String> /* display names of sources that failed */ }, Paused { game: Game }, Failed { message: String } }
```

```rust
// error.rs
#[derive(thiserror::Error, Debug)] pub enum AppError { Io, Db, Ffmpeg(String), Network(String), InvalidInput(String),
  NotRecording, ClipsDirUnavailable(PathBuf), HotkeyTaken(String), NotImplemented }   // Serialize as { kind, message }
pub type Result<T> = std::result::Result<T, AppError>;
```

Tauri commands (names are the contract; `api.ts` exports a camelCase wrapper for each):
`get_settings() -> Settings`, `complete_setup(clips_dir, hotkey, clip_seconds, microphone: Option<String>) -> Settings`, `list_microphones() -> Vec<AudioDevice>`, `list_audio_apps() -> Vec<AudioApp>`, `update_settings(settings) -> Settings`, `move_clips_dir(new_dir, move_files: bool) -> Settings`, `pick_folder() -> Option<PathBuf>`, `get_status() -> RecorderStatus`, `get_theme(game_id: Option<String>) -> Theme`, `save_clip_now() -> Clip`, `list_clips() -> Vec<Clip>`, `list_games() -> Vec<GameCount>`, `list_tags() -> Vec<String>`, `rename_clip(id, name) -> Clip`, `set_clip_tags(id, tags) -> Clip`, `set_clip_mix(id, tracks: Vec<u32>) -> Clip`, `delete_clip(id)`, `reveal_clip(id)`, `rescan_library() -> Vec<Clip>`, `get_about() -> About { app_version, ffmpeg_version, ffmpeg_license, ffmpeg_source_url, legacy_capture: bool }` (`legacy_capture` is true when the modes are `Monitor`/`System`).

Events (payload types as above): `status-changed: RecorderStatus`, `theme-changed: Theme`, `clip-saved: Clip`, `clip-save-failed: { message }`, `library-changed: ()`.

- [ ] Step 1: `git init`; add `.gitignore` (`node_modules`, `dist`, `src-tauri/target`, `src-tauri/binaries/*.exe`).
- [ ] Step 2: Create the Tauri 2 + React + TS + Vite project in place (`npm create tauri-app@latest` into a temp dir and move, or by hand); app identifier `app.overworld.clipper`, product name `Overworld`.
- [ ] Step 3: Write `types.rs`, `error.rs`, module stubs, `commands.rs` stubs registered in `lib.rs`.
- [ ] Step 4: Write `src/types.ts` mirroring every type and `src/api.ts` with one wrapper per command and `on<Event>` subscribe helpers.
- [ ] Step 5: Test `types::tests::game_serializes_camel_case`: `serde_json::to_value(Game{..})` has keys `installDir`, `steamAppId`. Run `cargo test` → PASS. Run `npm run build` → succeeds.
- [ ] Step 6: Commit `scaffold tauri app, shared types and frozen command interface`.

### Task 2: ffmpeg experiment (throwaway code, kept findings)

**Files:** Create `scripts/fetch-ffmpeg.ps1`, `docs/research/2026-12-ffmpeg-capture.md`. Scratch scripts are not committed.

Answer, with the exact command lines that worked on this machine (RTX 3080, Windows 11), each verified by playing the output:
1. `gfxcapture` window capture by HWND at 60 fps into `h264_nvenc` with frames kept on the GPU; the options for hiding the border and cursor; behaviour when the window resizes or minimises.
2. The equivalent filter chain feeding `h264_amf` and `h264_qsv` (constructed from ffmpeg docs; marked unverified) and `libx264`/CPU fallback (verified).
3. `ddagrab` monitor capture by output index into the same encoders.
4. Raw audio in from a Windows named pipe (`-f f32le -ar 48000 -ac 2 -i \\.\pipe\...`) muxed with the video, and how sync behaves when the pipe starts late.
5. Segment muxer flags giving 1 s `.ts` segments, 1 s GOP, a `segments.csv` list updated as each segment closes, and `-segment_start_number`.
6. Joining segments with the concat demuxer and `-c copy -movflags +faststart` into MP4; that a join across an ffmpeg restart (timestamp gap, or a resolution change) plays in the WebView2 `<video>` element — if a resolution change does not play, record that and Task 6 re-encodes only in that case.
7. HDR: whether a cheap GPU tone-map exists in this build; if not, say so.
8. Which Windows build numbers support hiding the capture border and per-process audio loopback (Microsoft docs).
9. Whether an LGPL Windows build (e.g. BtbN `win64-lgpl`) contains nvenc, amf, qsv, gfxcapture, ddagrab, aac and a CPU H.264 encoder. Pick the build; record URL, version, SHA-256, licence.

- [ ] Step 1: Run the experiments; write the findings document with one section per question and a final "Decisions for Tasks 4–6, 17" list.
- [ ] Step 2: Write `scripts/fetch-ffmpeg.ps1`: downloads the chosen pinned build, verifies SHA-256, extracts `ffmpeg.exe` to `src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe`. Run it; `& src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe -version` prints the pinned version.
- [ ] Step 3: Commit `research: ffmpeg capture, segmenting and bundling findings`.

---

## Team A — recording

### Task 3: Encoder selection

**Files:** `src-tauri/src/encoder.rs`

**Produces:**
```rust
pub const CANDIDATES: [VideoEncoder; 4] = [Nvenc, Amf, Qsv, Cpu];
pub fn ffmpeg_name(e: VideoEncoder) -> &'static str;   // h264_nvenc, h264_amf, h264_qsv, h264_mf (Cpu; always run with `-hw_encoding 0`)
pub fn select(probe: impl Fn(VideoEncoder) -> bool) -> Option<VideoEncoder>;
pub fn probe_args(e: VideoEncoder) -> Vec<String>;   // exactly the probe in docs/research/2026-12-ffmpeg-capture.md Decisions (g); Cpu adds `-hw_encoding 0`
pub fn probe_with_ffmpeg(ffmpeg: &Path, e: VideoEncoder) -> bool;  // runs probe_args with no console window, exit code 0, 10 s timeout (kill on timeout)
pub fn cached_or_select(cache_file: &Path, driver_version: &str, probe: impl Fn(VideoEncoder) -> bool) -> Option<VideoEncoder>;
pub fn gpu_driver_version() -> String;   // from DXGI adapter / registry; "" if unknown
```

- [ ] Tests first: `select_picks_first_working` (probe true only for Amf, Qsv → `Some(Amf)`); `select_none_when_all_fail` → `None`; `select_order_is_nvenc_amf_qsv_cpu` (record probe call order); `cache_reused_for_same_driver` (probe not called second time); `cache_invalidated_on_driver_change` (probe called again); `cache_ignored_when_corrupt`. Run → FAIL.
- [ ] Implement. Run → PASS.
- [ ] Integration test (`#[ignore]`, run with `-- --ignored`): `probe_with_ffmpeg` on the bundled binary returns true for `Nvenc` and `Cpu` on this machine.
- [ ] Commit `encoder selection by working probe with driver-keyed cache`.

### Task 4: ffmpeg command construction and buffer bookkeeping

**Files:** `src-tauri/src/recorder/command.rs`, `src-tauri/src/recorder/buffer.rs`

**Consumes:** `docs/research/2026-12-ffmpeg-capture.md`, section "Decisions for Tasks 4–6, 17" items (a)–(g), (k), (l) — **the argument lists there are binding and are to be reproduced exactly**; `types.rs`.

Design fixed by the research: a recording is **two ffmpeg processes** — one video, one audio — that share an epoch `E` (whole Unix seconds, chosen once per recording session). Each writes 1 s MPEG-TS segments and its own csv list (`video.csv` / `audio.csv`, files `v_%06d.ts` / `a_%06d.ts`) into the buffer folder. Saving joins them with the **concat protocol** (not the concat demuxer), run with the buffer folder as working directory. Track titles are stored in `handler_name`. Monitor capture always records at native size (no height cap). The CPU encoder is `h264_mf -hw_encoding 0`.

**Produces:**
```rust
// command.rs
pub struct VideoSpec { pub mode: CaptureMode, pub target: CaptureTarget, pub encoder: VideoEncoder,
                       pub fps: u32, pub max_height: u32, pub bitrate: BitratePreset,
                       pub epoch: u64, pub buffer_dir: PathBuf, pub start_number: u64 }
pub struct AudioSpec { pub pipe: String, pub slots: u32,                  // slots = K (1..=8); the pipe carries 2K channels
                       pub epoch: u64, pub buffer_dir: PathBuf, pub start_number: u64 }
pub fn output_size(w: u32, h: u32, max_height: u32) -> (u32, u32);        // keep aspect, even numbers, never upscale
pub fn bitrate_kbps(p: BitratePreset, w: u32, h: u32, fps: u32) -> u32;   // base 12000/20000/35000 at 1920x1080@60; linear in pixels; x0.6 when fps <= 30; rounded
pub fn video_args(spec: &VideoSpec) -> Vec<String>;                       // research (a)/(b) + (d); Window mode adds width/height/resize_mode only when output_size differs from the window size
pub fn audio_args(spec: &AudioSpec) -> Vec<String>;                       // research (c) + (d)
pub fn join_args(video: &[Segment], audio: &[Segment], out: &Path, labels: &[String], mix: &[u32]) -> Vec<String>;
    // research (e): segment file NAMES only (cwd = buffer dir); V0 = start of first video segment, V1 = end of last;
    // a:0 = new mix of the 1-based tracks in `mix` (silence if empty; amix + alimiter when 2 or more), default; then every source track copied with its title;
    // `audio` empty => video-only clip: one input, no audio maps
pub fn remix_args(clip: &Path, out: &Path, labels: &[String], mix: &[u32]) -> Vec<String>;   // research (k)
pub fn probe_titles_args(clip: &Path) -> Vec<String>;                                         // research (l)
pub fn parse_track_titles(ffmpeg_stderr: &str) -> Vec<String>;            // titles of audio streams after the first (the mix), research (l)
pub fn thumbnail_args(clip: &Path, out_jpg: &Path, clip_ms: i64) -> Vec<String>;   // research (f): frame at 1 s (at 0 for clips under 1 s), 480 px wide
// buffer.rs
pub struct Segment { pub file: PathBuf, pub start: f64, pub end: f64 }    // seconds since the epoch E
pub fn parse_segment_list(csv: &str) -> Vec<Segment>;                     // skips malformed lines; a line whose start is not after the previous end minus 2 s and is 0 (first line of a run) gets start = end - 1.0 clamped at >= previous end
pub fn select_tail(segments: &[Segment], seconds: u32) -> &[Segment];     // fewest trailing segments whose durations sum >= seconds; all if not enough
pub fn overlapping(segments: &[Segment], v0: f64, v1: f64) -> &[Segment]; // audio segments with end > v0 and start < v1
pub fn expired(segments: &[Segment], keep_seconds: u32) -> &[Segment];    // leading segments not needed to cover keep_seconds
pub fn concat_input(segments: &[Segment]) -> String;                      // "concat:v_000001.ts|v_000002.ts" (file names only)
pub fn next_start_number(segments: &[Segment]) -> u64;                    // one above the highest number in the file names; 0 when empty
```

- [ ] Tests first: `output_size(2560,1440,1440)==(2560,1440)`; `output_size(3840,2160,1440)==(2560,1440)`; `output_size(1921,1081,1440)==(1920,1080)`; `output_size(1280,720,1440)==(1280,720)`; `bitrate_kbps(Medium,1920,1080,60)==20000`; `bitrate_kbps(Medium,2560,1440,60)==35556`; `bitrate_kbps(Medium,1920,1080,30)==12000`; `bitrate_kbps(High,1920,1080,60)==35000`; `video_args` contains the encoder name for each of the four encoders (`h264_mf` with `-hw_encoding 0` for Cpu), `gfxcapture=hwnd=` for `Window` and `ddagrab=output_idx=` for `Monitor`, `-itsoffset -<epoch>`, `-copyts`, `-segment_time 1`, the start number, a GOP equal to `fps`, never any audio input; a 3840x2160 window with max_height 1440 adds `width=2560:height=1440:resize_mode=scale_aspect`, a 1920x1080 window adds none, and Monitor mode never adds a size; `audio_args` with 3 slots has the pipe path, `-ac 6`, `asplit=3`, three mapped outputs and the same `-itsoffset`; with 1 slot uses the `aresample`-only filter; `join_args` with labels `[Game, Microphone]` and mix `[1,2]` has two `concat:` inputs, maps one mix (containing `amix=inputs=2` and `alimiter`) plus two copies titled through `handler_name`, copies the video, and carries `-output_ts_offset -<V0>` and `-to <V1>`; with mix `[1]` uses `anull`; with mix `[]` uses `volume=0`; with no audio segments has one input and no audio maps; `remix_args` never maps `0:a:0`; `parse_track_titles` on the `ffmpeg -i` sample in research section 6.6 returns `["Game","Microphone"]`; `parse_segment_list` on three good lines and one garbage line → 3 segments; on a run whose first line has start 0 after earlier lines → that segment's start is repaired; `select_tail` of 40 one-second segments, 30 → last 30; of 10 segments, 30 → all 10; with a 0.4 s short segment in the tail still sums ≥ 30; `overlapping` keeps a segment that straddles `v0` and drops one that ends at `v0`; `expired` with keep 35 of 40 → first 5; `concat_input` of two segments in `C:\buf` → `concat:v_000001.ts|v_000002.ts`; `next_start_number` of `v_000007.ts` → 8.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Commit `ffmpeg argument builders and rolling-buffer bookkeeping`.

### Task 5: Audio sources, mixer and named pipe

**Files:** `src-tauri/src/audio.rs` (split into `src-tauri/src/audio/{mod.rs,mixer.rs,sources.rs,devices.rs}` — replace the stub file), `src-tauri/src/platform.rs` (capability part)

**Produces:**
```rust
// platform.rs
pub fn windows_build() -> u32;
pub fn modes_for_build(build: u32, force_legacy: bool) -> (CaptureMode, AudioMode); // thresholds from Task 2 finding 8
// audio/mod.rs
pub struct SourceReport { pub any_audio: bool, pub mic_live: bool, pub missing: Vec<String> }
pub struct AudioCapture { /* writer thread, source threads, stop flag */ }
pub fn slot_labels(mode: AudioMode, settings: &AudioSettings) -> Vec<String>;   // Process: ["Game", "Microphone"?, each allowed app exe (max 6)...]; System: ["System sound", "Microphone"?]
pub fn pipe_name(session: u64) -> String;                 // r"\\.\pipe\overworld-audio-<session>"
pub fn start(mode: AudioMode, game_pid: u32, settings: AudioSettings, pipe: &str,
             on_report: impl Fn(SourceReport) + Send + 'static) -> Result<AudioCapture>;  // creates the pipe server, waits for ffmpeg to connect, then streams
impl AudioCapture { pub fn update(&self, settings: AudioSettings) -> bool;   // true = applied in place (volume); false = slot layout changed, caller must restart
                    pub fn stop(self); }
// audio/devices.rs
pub fn list_microphones() -> Result<Vec<AudioDevice>>;    // active capture endpoints
pub fn list_audio_apps() -> Vec<AudioApp>;                // processes with an active render session, de-duplicated by exe, excluding this app
// audio/mixer.rs (pure) — combines the processes of one slot, and interleaves slots
pub const RATE: u32 = 48_000;  pub const TICK_FRAMES: usize = 480;        // 10 ms
pub fn frames_due(elapsed: Duration, frames_written: u64) -> u64;         // whole ticks only
pub fn mix(inputs: &[(&[f32], f32)], out: &mut [f32]);                    // sum of sample*gain, clamped to [-1.0, 1.0]; a short input counts as silence for its missing tail
pub fn gain(volume: u8) -> f32;                                           // 0 -> 0.0, 100 -> 1.0, linear
pub fn interleave_slots(slots: &[&[f32]], out: &mut Vec<f32>);            // each slot is TICK stereo frames; out frame = [s0L,s0R,s1L,s1R,...]
// audio/sources.rs (pure part)
pub fn pids_for_apps(allowed: &[String], procs: &[(u32, String /*exe file name*/)], game_pids: &[u32]) -> Vec<(String, u32)>;
```
Design: every source is a thread capturing into its own ring buffer, always as 48 000 Hz stereo f32 (ask WASAPI to convert with the auto-convert stream flags; the microphone is captured the same way). Sources: the game (`Process` mode: process loopback of `game_pid` including its process tree; `System` mode: default render endpoint loopback, and `allowed_apps` is ignored); one per running process of each allowed app (`Process` mode only), re-scanned every 2 s so apps that start or exit mid-game are attached and detached; the microphone when `settings.microphone` is `Some`. Each source belongs to a slot from `slot_labels` (several processes of one allowed app share that app's slot and are combined with `mix`). The writer thread wakes every 10 ms, uses `frames_due` against a monotonic clock, takes that many frames from each ring (zeros where a ring is short or the slot has no running source — this is what keeps sync through silence), applies `gain(mic_volume)` to the microphone slot, `interleave_slots`, and writes the 2K-channel frames to the pipe. The slot layout is fixed for the life of an `AudioCapture`; `update` applies a volume change in place and returns `false` when the new settings change `slot_labels` (the caller then restarts recording). A source that fails to start or dies is dropped, named in `SourceReport.missing` (`Microphone`, or the app's exe name), and retried on the 2 s scan; the others continue (Review Focus 5). The game can never be removed from the mix. `on_report` is called whenever the report changes. An allowed app that is the game itself, or shares a pid with the game's tree, is not captured twice.

Task 2 findings that bind this task (`docs/research/2026-12-ffmpeg-capture.md` sections 4 and 8): the pipe server must exist before ffmpeg starts (ffmpeg exits at once otherwise); ffmpeg blocks until the first data arrives, so begin writing silence-filled frames the moment it connects; the writer never stops or stalls while the capture lives, whatever the video side does; `modes_for_build` gives `(Window, Process)` from build 22000 and `(Monitor, System)` below it.

- [ ] Tests first: `modes_for_build(22631,false)==(Window,Process)`; `modes_for_build(19045,false)==(Monitor,System)`; `modes_for_build(22631,true)==(Monitor,System)`; `frames_due(1 s, 0)==48000`; `frames_due(1 s, 48000)==0`; `frames_due(15 ms, 0)==480`; `mix` of `[0.25,0.25]` and `[0.5,-0.5]` at gain 1 → `[0.75,-0.25]`; `mix` clamps `0.8+0.8` to `1.0`; `mix` with a short second input treats the tail as silence; `mix` with gain 0.5 halves that input; `gain(0)==0.0`, `gain(100)==1.0`, `gain(50)==0.5`; `interleave_slots([[1,2,3,4],[5,6,7,8]])` → `[1,2,5,6,3,4,7,8]`; `slot_labels(Process, {mic: Some, apps:["discord.exe"]})==["Game","Microphone","discord.exe"]`; without a mic → `["Game","discord.exe"]`; `slot_labels(System, same)==["System sound","Microphone"]`; 8 allowed apps → only the first 6 get slots; `pids_for_apps(["discord.exe"], [(1,"Discord.exe"),(2,"Discord.exe"),(3,"game.exe")], [3])` → both Discord pids; an allowed exe whose pid is in `game_pids` is excluded; `pipe_name(7)` ends with `overworld-audio-7`.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Integration tests (`#[ignore]`): start `System` capture with no microphone (1 slot, 2 channels), have bundled ffmpeg read the pipe for 3 s into a `.wav` with no sound playing → duration 3.0 s ± 0.1; start with `microphone: Some("no-such-device")` (2 slots, 4 channels) → still 3.0 s ± 0.1 and the report lists `Microphone` as missing; `list_microphones()` returns without error.
- [ ] Commit `audio: selectable sources as separate slots on a named pipe with silence filling`.

### Task 6: Recorder supervisor and clip saving

**Files:** `src-tauri/src/recorder/supervisor.rs`, `src-tauri/src/recorder/save.rs`, `src-tauri/src/recorder/mod.rs`

**Consumes:** Tasks 3–5; `library::names::{sanitize_file_name, unique_path, clip_file_stem}` (Task 10; until merged, code against the signatures there).

**Produces:**
```rust
pub struct Recorder { /* shared state behind a mutex */ }
pub struct RecorderDeps { pub ffmpeg: PathBuf, pub buffer_root: PathBuf, pub encoder: VideoEncoder,
                          pub modes: (CaptureMode, AudioMode) }
pub struct SavedClip { pub path: PathBuf, pub thumbnail: Option<PathBuf>, pub duration_ms: i64, pub size_bytes: i64, pub created_at: i64,
                       pub tracks: Vec<ClipTrack> }   // from slot_labels; every track in_mix on save
pub fn remix_clip(ffmpeg: &Path, clip: &Path, labels: &[String], mix: &[u32]) -> Result<()>;   // remix_args into a temp file beside the clip, then replace the clip
impl Recorder {
  pub fn new(deps: RecorderDeps, on_status: impl Fn(RecorderStatus) + Send + Sync + 'static) -> Self;
  pub fn start(&self, game: Game, target: CaptureTarget, settings: &Settings) -> Result<()>;   // audio sources from settings.audio
  pub fn update_audio(&self, audio: AudioSettings);                 // AudioCapture::update; if it returns false, restart ffmpeg + audio with the new slots and clear the buffer
  pub fn retarget(&self, target: CaptureTarget) -> Result<()>;      // restart the video ffmpeg only; buffer kept
  pub fn set_foreground(&self, game_is_foreground: bool);           // Monitor mode only: stop/resume ffmpeg, numbering continues
  pub fn stop(&self);                                               // kill ffmpeg, stop audio, delete buffer dir
  pub fn save_clip(&self, settings: &Settings, thumbs_dir: &Path) -> Result<SavedClip>;
  pub fn status(&self) -> RecorderStatus;
}
// save.rs (pure parts)
pub fn next_backoff(attempt: u32) -> Option<Duration>;   // 1 s, 2 s, 4 s, then None
```
Behaviour: one buffer dir per session under `buffer_root`; a housekeeping tick every second deletes `buffer::expired(.., clip_seconds + 5)`. If the window falls back (window capture exits within 3 s of start twice), switch that session to `Monitor`. A change in target window size → `retarget` semantics but **keeping** the buffer (Review Focus 3; if Task 2 finding 6 says mixed-resolution joins do not play, the join re-encodes when segment sizes differ). ffmpeg exit → restart with `next_backoff`; after `None`, status `Failed`. If audio start fails, record video-only with `audio: false`. `SourceReport` from the audio module is copied into `Buffering { audio, mic_live, missing_audio }` and re-emitted through `on_status`. `save_clip`: `NotRecording` if idle; wait for the segment list to grow (timeout 2500 ms; on timeout use what exists); `select_tail`; write concat list; create `<clips_dir>\<sanitized game>\`; run join; on any failure creating the folder or writing → `ClipsDirUnavailable` and recording continues (Review Focus 2); thumbnail failure is not an error. Recording is never paused by a save.

Task 2 findings that bind this task and **supersede anything above that conflicts** (`docs/research/2026-12-ffmpeg-capture.md`, "Decisions for Tasks 4–6, 17"):
- A recording is two ffmpeg child processes, video (`video_args`) and audio (`audio_args`), sharing one epoch per recording session. ffmpeg is stopped by writing `q` to its stdin (kill after 2 s). Children are started with no console window and are tied to a job object so they die with the app.
- Only the video process is restarted for a window size change, a retarget to another window, a foreground pause/resume in Monitor mode, or a video crash; it keeps the epoch, continues numbering with `next_start_number`, and the buffer is kept. The audio process is never restarted because of video.
- If the audio process exits or the slot layout changes, stop both, clear the buffer, choose a new epoch and start both again (stream-copied audio cannot carry a gap). If audio cannot start at all, record video-only.
- Window capture delivers no frames while the window content is static or minimised; that is normal, not a crash — do not treat a quiet video.csv as a failure while the video process is alive. A save uses the video segments that exist: V0/V1 from `select_tail` of the video list, audio from `overlapping`.
- `save_clip` runs `join_args` with the buffer folder as working directory, writes to a temporary name inside the clip folder and renames; there is no re-encode for mixed resolutions. Housekeeping deletes expired segments of both lists.
- The sanitized game folder comes from `sanitize_file_name`; a target whose window is temporarily gone (detector keeps the game alive) must not stop the recording.

- [ ] Tests first (unit): `next_backoff(0..=3)` = 1 s, 2 s, 4 s, None.
- [ ] Tests first (integration, `#[ignore]`, bundled ffmpeg; the recorder accepts a test-only `RecordSource::Lavfi` in place of a window): `buffer_rolls` — run 12 s with clip_seconds 5, at most 11 segment files remain; `save_produces_playable_clip` — after 8 s, save with clip_seconds 5 → MP4 exists, ffprobe-style duration (parse `ffmpeg -i` stderr) 5.0 ± 1.0 s, has a video stream and (with a 2-slot test audio source fed through a real named pipe) three audio streams: the mix plus tracks titled `Game` and `Microphone`; `remix_clip_changes_only_mix` — after `remix_clip(.., mix=[1])` the file still has the same video duration and three audio streams, and `parse_track_titles` still returns both titles; `save_short_buffer` — after 3 s with clip_seconds 30 → clip of 2–4 s; `save_to_missing_drive_fails_cleanly` — clips_dir `Q:\nope` → `Err(ClipsDirUnavailable)`, status still `Buffering`, a following save to a temp dir succeeds; `save_with_unicode_game_name` — game name `ELDEN RING™: 東方` → file exists under a sanitized folder (Review Focus 1); `restart_after_ffmpeg_killed` — kill the child, status returns to `Buffering` within 3 s; `stop_deletes_buffer`.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Commit `recorder: supervised ffmpeg, rolling buffer, clip save`.

---

## Team B — detection and theming

### Task 7: Installed-games catalogue

**Files:** `src-tauri/src/detect/steam.rs`, `epic.rs`, `catalogue.rs`; fixtures under `src-tauri/tests/fixtures/{steam,epic}/`

**Produces:**
```rust
// steam.rs
pub fn parse_library_folders(vdf: &str) -> Vec<PathBuf>;
pub fn parse_app_manifest(acf: &str, library: &Path) -> Option<Game>;   // install_dir = <library>\steamapps\common\<installdir>
pub fn steam_root() -> Option<PathBuf>;                                  // registry HKCU\Software\Valve\Steam\SteamPath
pub fn scan(root: &Path) -> Vec<Game>;
// epic.rs
pub fn parse_item(json: &str) -> Option<Game>;                           // DisplayName, InstallLocation, AppName
pub fn scan(manifests_dir: &Path) -> Vec<Game>;                          // %ProgramData%\Epic\EpicGamesLauncher\Data\Manifests
// catalogue.rs
pub fn manual_game(exe: &Path) -> Game;                                  // name = file stem, install_dir = the exe path itself
pub fn build(steam_root: Option<&Path>, epic_dir: Option<&Path>, manual: &[PathBuf]) -> Vec<Game>;
```
Skip Steam app ids that are not games: `228980` (Steamworks Common Redistributables) and any manifest whose name starts with `Proton` or `Steam Linux Runtime`.

- [ ] Tests first: `parse_library_folders` on a two-drive fixture → `[C:\Program Files (x86)\Steam, D:\SteamLibrary]` (unescapes `\\`); `parse_app_manifest` fixture for Hades → id `steam:1145360`, name `Hades`, `steam_app_id Some(1145360)`, install_dir ends `steamapps\common\Hades`; truncated `.acf` → `None`; redistributables manifest → `None`; `parse_item` fixture → id `epic:<AppName>`, name from `DisplayName`; malformed JSON → `None`; `scan` over a fixture tree containing one good and one garbage file per launcher → exactly the good ones, no panic (Review Focus 4); `manual_game("C:\\Games\\Foo\\foo.exe")` → id `manual:c:\games\foo\foo.exe`, name `foo`.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Commit `installed-games catalogue for steam, epic and manual entries`.

### Task 8: Process matching and the watcher

**Files:** `src-tauri/src/detect/matcher.rs`, `watcher.rs`, `mod.rs`; `platform.rs` (window enumeration part)

**Produces:**
```rust
// matcher.rs
pub struct WindowInfo { pub hwnd: isize, pub width: u32, pub height: u32, pub monitor_index: u32 }
pub struct ProcInfo { pub pid: u32, pub exe: PathBuf, pub window: Option<WindowInfo> }   // largest visible top-level window
pub fn find_game(catalogue: &[Game], procs: &[ProcInfo], ignored_exes: &[String], foreground_pid: Option<u32>)
    -> Option<(Game, CaptureTarget)>;
pub fn next_event(current: Option<&(Game, CaptureTarget)>, found: Option<(Game, CaptureTarget)>) -> Option<DetectEvent>;
// watcher.rs
pub fn spawn(get_settings: impl Fn() -> Settings + Send + 'static, on_event: impl Fn(DetectEvent) + Send + 'static,
             on_foreground: impl Fn(bool) + Send + 'static) -> WatcherHandle;   // 2 s poll; catalogue rebuilt at start and every 600 s
// platform.rs
pub fn list_processes_with_windows() -> Vec<ProcInfo>;   pub fn foreground_pid() -> Option<u32>;
```
Rules: path comparison is case-insensitive; a process matches a game when its exe is inside `install_dir` (or equals it for manual games); processes with no visible window never match; exe file names in `ignored_exes` (case-insensitive) never match, and the built-in ignore list is `UnityCrashHandler64.exe`, `UnityCrashHandler32.exe`, `CrashReportClient.exe`, `EasyAntiCheat.exe`, `EasyAntiCheat_EOS.exe`, `BEService.exe`, `QtWebEngineProcess.exe`, `vc_redist.x64.exe`. Within a game: foreground process wins, else largest window area. Across games: if `current` is still running it stays, regardless of foreground. `next_event`: None→Some = `GameStarted`; Some→None = `GameStopped`; same game, different pid or hwnd = `TargetChanged`; same game, same hwnd, different size = `TargetChanged`; otherwise `None`.

- [ ] Tests first, one per rule above, named after the rule (e.g. `process_without_window_never_matches`, `foreground_process_wins_within_game`, `largest_window_wins_without_foreground`, `current_game_sticks_when_second_game_starts`, `paths_compare_case_insensitively`, `builtin_ignored_exe_skipped`, `launcher_handoff_emits_target_changed`, `resize_emits_target_changed`, `no_change_emits_nothing`).
- [ ] Run → FAIL. Implement matcher, then watcher and platform enumeration. Run → PASS.
- [ ] Manual check: run a debug binary that prints events; start and quit an installed Steam game; see `GameStarted` then `GameStopped`.
- [ ] Commit `game detection: process matching and watcher`.

### Task 9: Theming

**Files:** `src-tauri/src/theme/palette.rs`, `artwork.rs`, `mod.rs`

**Produces:**
```rust
// palette.rs
pub struct Rgb(pub u8, pub u8, pub u8);
pub fn to_hex(c: Rgb) -> String;  pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64;      // WCAG 2
pub fn extract(img: &image::RgbImage) -> (Rgb /*dominant*/, Rgb /*accent*/);          // downscale to 64 px wide, quantize, dominant = most common non-grey bucket, accent = most saturated bucket far from dominant
pub fn build_theme_colors(dominant: Rgb, accent: Rgb) -> (Rgb, Rgb, Rgb, Rgb);        // (dominant, accent, surface, text): surface = dominant darkened to lightness <= 0.12; text #f2f2f2; accent lightened until contrast(accent, surface) >= 4.5
// artwork.rs
pub fn steam_urls(app_id: u32) -> [String; 3];   // hero, cover (library_600x900), logo on Steam's public CDN
pub fn store_search_url(name: &str) -> String;   pub fn parse_store_search(json: &str, name: &str) -> Option<u32>; // exact case-insensitive name match first, else first result
pub async fn fetch_to(url: &str, dest: &Path) -> Result<()>;                          // 10 s timeout; generic User-Agent "Overworld"
// mod.rs
pub fn default_theme() -> Theme;                 // dominant #1b1d23, accent #7aa2f7, surface #111318, text #f2f2f2
pub async fn theme_for(game: &Game, cache_dir: &Path) -> Theme;                       // never errors: falls back to exe icon colours, then default_theme with game_id set
pub fn cached(game_id: &str, cache_dir: &Path) -> Option<Theme>;                      // <cache_dir>\<sanitized id>\theme.json + images
```
A failed network fetch is not cached, so it is retried the next time the game is seen.

- [ ] Tests first: `contrast_ratio(white, black)` = 21.0 ± 0.01; `to_hex(Rgb(255,0,128))=="#ff0080"`; `extract` on a solid `(200,30,30)` image → dominant within 16 per channel of it; on an image 70 % dark blue / 30 % orange → dominant bluish, accent orangish; `build_theme_colors` for any of 5 fixed inputs (including pure white, pure black, mid grey) → `contrast_ratio(text, surface) >= 4.5` and `contrast_ratio(accent, surface) >= 4.5`; `steam_urls(1145360)` each contain `1145360`; `parse_store_search` fixture picks the exact-name match over the first result, empty results → `None`; `cached` round-trips a theme written by `theme_for` (use a local `file://`-free test by injecting a fetch closure); fetch failure → theme equals default colours with `game_id` set and nothing written to cache.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Commit `game theming from artwork with contrast-safe palette and cache`.

---

## Team C — settings, library, shell

### Task 10: Settings and file names

**Files:** `src-tauri/src/settings.rs`, `src-tauri/src/library/names.rs`

**Produces:**
```rust
// settings.rs
impl Default for Settings;                                 // values from Global Constraints; setup_complete false; clips_dir None; audio = { microphone: None, mic_volume: 100, allowed_apps: [] }
pub fn load(file: &Path) -> Settings;                      // missing or corrupt file -> Default (corrupt file renamed to settings.json.bad)
pub fn save(file: &Path, s: &Settings) -> Result<()>;      // write temp file then rename
pub fn validate(s: &Settings) -> Result<()>;               // clip_seconds 15..=300; fps 30|60; max_height in {720,1080,1440,2160}; hotkey parses; mic_volume <= 100
pub fn normalize_app(exe: &str) -> Option<String>;         // trim, file name only, lowercase, must end with .exe; else None
pub fn is_writable_dir(p: &Path) -> bool;
// names.rs
pub fn sanitize_file_name(raw: &str) -> String;
pub fn unique_path(dir: &Path, stem: &str, ext: &str, exists: impl Fn(&Path) -> bool) -> PathBuf;
pub fn clip_file_stem(game_name: &str, local: chrono::NaiveDateTime) -> String;   // "<sanitized game> YYYY-MM-DD HH-mm-ss"
```
`sanitize_file_name`: replace each of `< > : " / \ | ? *` and control characters with a space; collapse runs of whitespace; trim spaces and dots from both ends; if the result (case-insensitive, ignoring extension) is a reserved device name (`CON PRN AUX NUL COM1–9 LPT1–9`) append `_`; truncate to 120 characters on a char boundary; empty → `Clip`. Non-ASCII letters and `™` are kept.

- [ ] Tests first: defaults equal Global Constraints; `load` of missing file → default; corrupt file → default and `.bad` exists; save→load round-trip; `validate` rejects 14 and 301, accepts 15 and 300; rejects `mic_volume` 101; `normalize_app(" C:\\Apps\\Discord.EXE ")==Some("discord.exe")`, `normalize_app("notes.txt")==None`; a settings file written before the `audio` field existed loads with default audio (`#[serde(default)]`); `sanitize_file_name("Ori: Will of the Wisps")=="Ori Will of the Wisps"`; `("ELDEN RING™")` unchanged; `("東方")` unchanged; `("a/b\\c?")=="a b c"`; `("  ..name.. ")=="name"`; `("CON")=="CON_"`; `("")=="Clip"`; 300-char input → 120 chars; `unique_path` with none existing → `dir\stem.mp4`; with `stem.mp4` and `stem (2).mp4` existing → `stem (3).mp4`; `clip_file_stem("Hades", 2026-12-12 09:05:03)=="Hades 2026-12-12 09-05-03"`.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Commit `settings persistence and safe clip file names`.

### Task 11: Clip library

**Files:** `src-tauri/src/library/db.rs`, `rescan.rs`, `mod.rs`

**Consumes:** Task 10 names.

**Produces:**
```rust
pub struct Library { /* rusqlite Connection in a Mutex */ }
pub struct NewClip { pub path: PathBuf, pub game_id: String, pub game_name: String, pub name: String,
                     pub created_at: i64, pub duration_ms: i64, pub size_bytes: i64, pub thumbnail_path: Option<PathBuf>, pub tracks: Vec<ClipTrack> }
impl Library {
  pub fn open(db_file: &Path) -> Result<Self>;   pub fn open_in_memory() -> Result<Self>;   // runs migrations (user_version)
  pub fn add_clip(&self, c: NewClip) -> Result<Clip>;
  pub fn get(&self, id: i64) -> Result<Clip>;
  pub fn list_clips(&self) -> Result<Vec<Clip>>;          // newest first, tags sorted
  pub fn list_games(&self) -> Result<Vec<GameCount>>;     // only games with clips, by name
  pub fn list_tags(&self) -> Result<Vec<String>>;         // only tags in use, sorted
  pub fn rename_clip(&self, id: i64, new_name: &str) -> Result<Clip>;   // renames file on disk (sanitize + unique_path) and row, in that order; DB unchanged if the file rename fails
  pub fn set_tags(&self, id: i64, tags: &[String]) -> Result<Clip>;
  pub fn set_mix(&self, id: i64, tracks: &[u32], remix: impl Fn(&Path, &[String] /*labels*/, &[u32]) -> Result<()>) -> Result<Clip>;  // unknown indices -> InvalidInput; calls remix first; rows updated only if it succeeds
  pub fn delete_clip(&self, id: i64) -> Result<()>;       // file to Recycle Bin (trash crate), thumbnail deleted, row removed
  pub fn rescan(&self, clips_dir: &Path, probe: impl Fn(&Path) -> Option<i64 /*duration_ms*/>) -> Result<bool>; // true if anything changed
  pub fn repoint(&self, old_dir: &Path, new_dir: &Path) -> Result<()>;
}
pub fn normalize_tag(raw: &str) -> Option<String>;        // trim, collapse inner whitespace, strip leading '#', lowercase; empty -> None; max 32 chars
```
Schema: `games(id TEXT PK, name)`, `clips(id INTEGER PK, path TEXT UNIQUE, game_id, name, created_at, duration_ms, size_bytes, thumbnail_path)`, `tags(id INTEGER PK, name TEXT UNIQUE)`, `clip_tags(clip_id, tag_id, PRIMARY KEY(clip_id, tag_id))` and `clip_tracks(clip_id, idx, label, in_mix, PRIMARY KEY(clip_id, idx))`, both with `ON DELETE CASCADE`; unused tags are deleted after `set_tags`/`delete_clip`. Rescan: rows whose file is gone are removed; `.mp4` files in a first-level subfolder of `clips_dir` not in the DB are added with game name = folder name, game id = existing game with that name or `folder:<lowercased name>`, name = file stem, created_at = file modified time.

- [ ] Tests first (in-memory DB + temp dir): add→list returns the clip with empty tags; `normalize_tag("  #Boss  Fight ")==Some("boss fight")`, `("  ")==None`; `set_tags(["Boss","boss ","funny"])` → `["boss","funny"]`; tag removed from its last clip disappears from `list_tags`; `rename_clip(id,"Best: run?")` → file on disk is `Best run.mp4`, `clip.name=="Best run"`, old file gone; rename to an existing name → ` (2)`; rename when the file is missing → `Err`, row unchanged; `delete_clip` removes row, tags and tracks; add with two tracks → `get` returns them in index order; `set_mix(id,[1])` calls the remix closure with labels `[Game, Microphone]` and `[1]` and then track 2 has `in_mix == false`; `set_mix(id,[9])` → `InvalidInput` and remix not called; remix closure failing → `Err` and rows unchanged; `set_mix(id,[])` allowed; `list_games` counts; rescan drops a deleted file's row, adds a dropped-in `Hades\foo.mp4` as game `Hades`, ignores `.txt` and top-level files, returns `false` on a second run; `repoint` rewrites paths.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Commit `clip library: sqlite storage, rename, tags, rescan`.

### Task 12: Hotkey, app shell and command bodies

**Files:** `src-tauri/src/hotkey.rs`, `app.rs`, `commands.rs`, `lib.rs`, `tauri.conf.json`, `capabilities/default.json`

**Consumes:** `Recorder` (Task 6 signatures), `Library`, `settings`, `theme`, `detect::watcher` — coded against signatures; real wiring is verified in Task 16.

**Produces:**
```rust
// hotkey.rs
pub fn parse(s: &str) -> Result<tauri_plugin_global_shortcut::Shortcut>;     // "Alt+F10", "Ctrl+Shift+S"; needs a non-modifier key
pub fn register(app: &AppHandle, s: &str) -> Result<()>;                      // unregisters the previous one; Err(HotkeyTaken) leaves the previous registered
// app.rs
pub struct AppState { pub settings: Mutex<Settings>, pub library: Library, pub recorder: Recorder,
                      pub current_game: Mutex<Option<Game>>, pub paths: AppPaths }
pub struct AppPaths { pub settings_file, db_file, thumbs_dir, theme_cache_dir, buffer_root, encoder_cache: PathBuf }  // under app data / temp
pub fn save_clip_flow(app: &AppHandle) -> Result<Clip>;   // recorder.save_clip -> library.add_clip -> emit clip-saved + notification + sound; on Err emit clip-save-failed + notification
```
Shell behaviour: single instance (second launch focuses the window); tray icon with tooltip `Overworld` / `Overworld — buffering <game>`, menu `Open`, `Save clip`, `Quit`; closing the window hides it; started with `--minimized` (autostart argument) the window stays hidden; autostart plugin follows `settings.autostart`. Hotkey press with no game → notification `No game is being recorded`. Success notification text: `Clip saved — <game>`. `complete_setup` requires `is_writable_dir` and stores the chosen microphone. `update_settings` normalizes `allowed_apps` with `normalize_app` (dropping invalid and duplicate entries) and, when `audio` changed, calls `recorder.update_audio`. `list_microphones`/`list_audio_apps` call the audio module. `set_clip_mix` calls `library.set_mix` with `recorder::remix_clip` on the bundled ffmpeg (run off the UI thread) and emits `library-changed`. `save_clip_flow` passes `SavedClip.tracks` into `NewClip`. `move_clips_dir(move_files=true)` moves game subfolders then `library.repoint`; `false` just switches and rescans.

- [ ] Tests first: `parse("Alt+F10")` ok; `parse("Ctrl+Shift+S")` ok; `parse("Alt")` → `InvalidInput`; `parse("")` → `InvalidInput`; `parse("Alt+NotAKey")` → `InvalidInput`.
- [ ] Run → FAIL. Implement hotkey, app shell, and every command body in `commands.rs` as a thin call into the modules. Run → PASS; `cargo build` succeeds.
- [ ] Commit `app shell: tray, autostart, single instance, hotkey, command bodies`.

---

## Team D — UI

All UI tasks mock `src/api.ts` in tests (`vi.mock`). Layout follows the sketch in spec section 7.

### Task 13: UI shell, theme application, first-launch setup

**Files:** `src/App.tsx`, `src/theme.ts`, `src/views/Setup.tsx`, `src/components/HotkeyInput.tsx`, `src/styles.css`, tests beside each as `*.test.tsx`

**Produces:** `applyTheme(t: Theme): void` (sets the four `--ow-*` variables and `--ow-hero` to `url(convertFileSrc(heroPath))` or `none` on `document.documentElement`); `formatHotkey(e: KeyboardEvent): string | null` (e.g. `Alt+F10`; `null` for modifier-only); `<App>` shows `Setup` when `!settings.setupComplete`, else header + rail + routed view; header shows status text `Buffering: <game>` / `Paused: <game>` / `Idle` / the failure message, a warning chip `No game audio` when `audio` is false, a chip `Missing: <names>` when `missingAudio` is non-empty, and a microphone indicator (title `Microphone is being recorded`) when `micLive`; subscribes to `status-changed` and `theme-changed`.

- [ ] Tests first: `applyTheme` sets `--ow-accent` to the theme's accent; `formatHotkey({altKey, key:"F10"})=="Alt+F10"`; `formatHotkey({ctrlKey, shiftKey, key:"s"})=="Ctrl+Shift+S"`; `formatHotkey({key:"Alt"})===null`; Setup: Finish is disabled until a folder is chosen; clicking Browse calls `pickFolder`; the microphone list comes from `listMicrophones()` plus `No microphone`, with the `isDefault` device pre-selected; Finish calls `completeSetup(dir, "Alt+F10", 30, <default device id>)` with defaults, and with `null` when `No microphone` is chosen; an error from `completeSetup` is shown; App renders Setup when `setupComplete` is false and Library when true; a `theme-changed` event calls `applyTheme`.
- [ ] Run `npm test` → FAIL. Implement. Run → PASS.
- [ ] Commit `ui shell, live theming, first-launch setup`.

### Task 14: Library view

**Files:** `src/lib/filter.ts`, `src/views/Library.tsx`, `src/components/{ClipCard,TagEditor,Player,GameRail}.tsx`, tests

**Produces:**
```ts
export type SortKey = "date" | "name" | "duration";
export interface Query { gameId: string | null; tags: string[]; text: string; sort: SortKey; ascending: boolean }
export function applyQuery(clips: Clip[], q: Query): Clip[];   // all selected tags required; text matches name, case-insensitive; name sort uses localeCompare with numeric
export function formatDuration(ms: number): string;            // 30000 -> "0:30", 65000 -> "1:05", 3600000 -> "60:00"
```
Behaviour: grid of `ClipCard` (thumbnail via `convertFileSrc`, name, duration, date, tags); click opens `Player` (a `<video controls autoplay>` in a modal; Escape closes) with an `Audio in this clip` list: one tick box per `clip.tracks` entry showing its label, ticked when `inMix`; changing a tick calls `setClipMix(id, <indices still ticked>)`, disables the boxes and shows `Updating audio…` until it resolves, then reloads the video source (cache-busting query) at the same playback position; a clip with no tracks shows no list; name is click-to-edit, Enter commits via `renameClip`, Escape cancels; `TagEditor` adds on Enter or comma with autocomplete from `listTags`, removes on ×, commits via `setClipTags`; delete asks for confirmation then `deleteClip`; "Show in folder" → `revealClip`; `GameRail` lists `All clips` and `listGames()` with counts; selecting a game sets `gameId` and calls `getTheme(gameId)` → `applyTheme` (restored to the live theme on `All clips`); reloads on `clip-saved` and `library-changed`; calls `rescanLibrary` on window focus; empty state text `No clips yet. Press <hotkey> in a game to save one.`

- [ ] Tests first: `applyQuery` — game filter; two tags both required; text filter case-insensitive; each sort key both directions; `"clip 10"` after `"clip 2"` by name; `formatDuration` values above; Library renders a card per clip; rename commits on Enter and cancels on Escape; adding tag `Boss` calls `setClipTags(id, [...existing, "Boss"])`; delete only after confirm; the player shows a tick box per track; unticking `Microphone` (track 2 of 2) calls `setClipMix(id, [1])`; boxes are disabled while it is pending; an error from `setClipMix` is shown and the tick reverts; empty state shown with the hotkey from settings; a `clip-saved` event adds the card.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Commit `library view: browse, play, rename, tag, filter, sort`.

### Task 15: Settings and About views

**Files:** `src/views/Settings.tsx`, `src/views/About.tsx`, tests

Behaviour: fields for clips folder (Browse → confirm dialog `Move existing clips to the new folder?` → `moveClipsDir(dir, answer)`), hotkey (`HotkeyInput`; `HotkeyTaken` error shown inline and the old value kept), clip length (15–300 s slider + number), max height (720/1080/1440/2160), fps (30/60), bitrate (Low/Medium/High), audio (a row `Game audio — always included` with no remove control; microphone select from `listMicrophones()` plus `No microphone`; microphone volume 0–100; allowed applications: add from `listAudioApps()` or by typing an exe name, remove), start with Windows, manually added games (add via file picker filtered to `.exe`, remove), ignored executables (add by name, remove). Each change calls `updateSettings` and shows the returned value. When `getAbout().legacyCapture` is true, show the note `On this version of Windows, clips include all system sound.` About shows app version, ffmpeg version, licence text and source link, and the privacy note from spec 8.7.

- [ ] Tests first: changing clip length to 60 calls `updateSettings` with `clipSeconds: 60`; the game-audio row has no remove button; picking a microphone calls `updateSettings` with `audio.microphone` set to its id; adding `Discord.exe` from the app list calls `updateSettings` with `audio.allowedApps` containing it; removing it removes it; when `legacyCapture` the allowed-applications control is disabled; values outside 15–300 are clamped; hotkey error keeps the old value and shows the message; moving the folder passes the dialog answer; legacy note shown only when `legacyCapture`; About renders the ffmpeg licence and link.
- [ ] Run → FAIL. Implement. Run → PASS.
- [ ] Commit `settings and about views`.

---

## Phase 2 — integration and release

### Task 16: Wire everything and prove it end to end

**Files:** `src-tauri/src/app.rs`, `lib.rs`; `docs/manual-checklist.md`

Wiring in `run()`: load settings → resolve the sidecar ffmpeg path → `encoder::cached_or_select` (if `None`, status `Failed { "No working video encoder" }`) → `platform::modes_for_build` → build `Recorder` (on_status emits `status-changed` and updates the tray tooltip) → open `Library`, rescan → register hotkey (only when `setup_complete`) → `watcher::spawn`: `GameStarted` → set `current_game`, `recorder.start`, spawn `theme_for` then emit `theme-changed`; `TargetChanged` → `recorder.retarget` (or size-change path); `GameStopped` → `recorder.stop`, emit default theme; `on_foreground` → `recorder.set_foreground`. Settings changes that affect recording (fps, height, bitrate, clip length) take effect at the next game start, except clip length which applies immediately.

- [ ] Step 1: Implement the wiring. `cargo test` and `npm test` → all PASS. `npm run tauri dev` starts with no errors in the console.
- [ ] Step 2: Write `docs/manual-checklist.md` covering: first launch setup; relaunch does not show setup; start a Steam game → header shows buffering and theme changes within ~5 s; hotkey in game → notification, clip appears, plays with sound; clip length change respected; rename, tag, filter by tag, sort; delete goes to Recycle Bin; quit game → idle + default theme; second app launch focuses the first; tray Quit exits and leaves no `ffmpeg.exe` running; alt-tab during recording does not put other windows in a clip; resize the game window mid-recording and save (Review Focus 3); with a microphone selected, speech is audible in the clip and the header shows the microphone indicator; with a voice-chat or music app allowed, its sound is in the clip, and an app not allowed (e.g. a browser playing video) is not; allowing a new app mid-game restarts the buffer and the next clip includes it; the saved file has a mix track plus one labelled track per source (check in another player such as VLC); untick `Microphone` in the clip's player → the clip now plays without the voice, tick it again → the voice is back; unplug the microphone mid-game → `Missing: Microphone` chip and clips still save; `force_legacy_capture` on → monitor capture pauses when the game is not in front and audio is system-wide; unplugged/missing clips folder → failure notification then success after fixing (Review Focus 2).
- [ ] Step 3: Run the checklist on this machine with a real installed game; record each result in the checklist file. Fix what fails (use superpowers:systematic-debugging) and re-run those lines.
- [ ] Step 4: Commit `integrate detection, theming, recording, library and ui`.

### Task 17: Bundling and release

**Files:** `src-tauri/tauri.conf.json`, `src-tauri/build.rs`, `src-tauri/capabilities/default.json`, `.github/workflows/release.yml`, `src-tauri/resources/FFMPEG-LICENSE.txt`, `scripts/fetch-ffmpeg.ps1`

- `bundle.externalBin: ["binaries/ffmpeg"]`; `build.rs` fails with a clear message telling the developer to run `scripts/fetch-ffmpeg.ps1` if the sidecar is missing.
- NSIS target, `installMode: currentUser`; the ffmpeg licence text is bundled as a resource and shown by `get_about`, which also returns the pinned version and the source URL recorded in Task 2.
- Updater plugin: endpoint `https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json` and public key read from `tauri.conf.json` placeholders `OVERWORLD_UPDATE_ENDPOINT` / `OVERWORLD_UPDATE_PUBKEY` documented in the README; with placeholders unset, update checks are skipped silently. Check on startup; prompt before installing; skip while `RecorderStatus` is `Buffering` or `Paused`.
- Signing: the workflow signs when `WINDOWS_CERTIFICATE` and `WINDOWS_CERTIFICATE_PASSWORD` secrets exist, otherwise builds unsigned; updater artifacts are signed with `TAURI_SIGNING_PRIVATE_KEY`.
- Workflow: on tag `v*` — checkout, Node + Rust, `scripts/fetch-ffmpeg.ps1`, tests, `tauri build`, upload installer + `latest.json` to a draft GitHub Release.

- [ ] Step 1: Test first: `updater_skips_while_recording` — the pure gate `should_check_updates(status: &RecorderStatus, endpoint: Option<&str>) -> bool` is false for `Buffering`/`Paused`, false for `None` endpoint, true for `Idle` with an endpoint. Run → FAIL. Implement. PASS.
- [ ] Step 2: Configure bundling, updater and workflow as above.
- [ ] Step 3: `npm run tauri build` → an installer exists under `src-tauri/target/release/bundle/nsis/`. Install it on this machine; the installed app launches, About shows the ffmpeg version, and a clip saves in a real game using the bundled ffmpeg (confirm via Task Manager that the running `ffmpeg.exe` path is inside the install folder).
- [ ] Step 4: Commit `bundle ffmpeg sidecar, installer, updater and release workflow`.

### Task 18: Documentation (documentation agent)

**Files:** `README.md`, `docs/decisions.md`, `docs/research/*`

- [ ] README: what it does; install; first launch; hotkey; supported launchers and manual add; Windows 10 differences; known limits (hotkey swallowed by some exclusive-fullscreen/anti-cheat games, HDR result per Task 2, SmartScreen warning while unsigned, **AMD and Intel encoder paths not yet verified on real hardware**, Windows 10 path verified only via the forced setting); privacy note; building from source (including `fetch-ffmpeg.ps1`); release setup (certificate, updater keys, endpoint); ffmpeg licence notice; "owed before first public release" list from spec 8.7.
- [ ] `docs/decisions.md`: every decision from the spec marked (call), every Task 2 decision, and any made during the build, each as date / decision / why / alternatives.
- [ ] Verify every command in the README by running it. Commit `docs: readme, decisions log, research notes`.
