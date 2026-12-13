# ffmpeg capture, segmenting and bundling: findings (Task 2)

Date: 2026-12-12/13. Machine: Windows 11 Pro build 26300, NVIDIA GeForce RTX 3080 (driver 621.47),
one 3440x1440 monitor. No AMD or Intel GPU, no Windows 10 machine, and no HDR display were available.

ffmpeg builds used:

- **System build** (experiments): ffmpeg 9.1 gyan.dev "full" (GPL), on PATH.
- **Pinned build** (chosen for bundling, section 9): BtbN/FFmpeg-Builds `n9.1-7-gb19b76de55-20261130`
  win64-lgpl-9.1. All key commands were run again with this build (section 9.3).

Status labels used below:

- **VERIFIED**: run on this machine, output checked (ffprobe, frame/burst analysis, and where stated, played
  in Microsoft Edge 159).
- **VERIFIED (pinned)**: also re-run with the pinned LGPL build.
- **UNVERIFIED**: built from the ffmpeg help text or Microsoft docs, not run successfully here.

## 0. How things were tested

Throwaway tools (in the scratch folder, not committed):

- **`owtest.exe window`**: a 1280x720 WinForms window, black, that turns white at every whole second of wall-clock
  time. The flash lasts `0.1 + 0.1*(second mod 8)` s, so every flash can be told apart from its neighbours.
  A small grey bar moves all the time so the window always repaints. The window can also be minimised,
  restored or resized on a timer.
- **`owtest.exe pipe`**: a named-pipe **server** (`\\.\pipe\<name>`, outbound, byte mode, 64 KiB buffer).
  It waits for ffmpeg to connect, optionally waits longer, then writes K stereo slots interleaved as
  2K-channel f32le at 48 kHz, in 10 ms chunks paced in real time. Slot k plays `440*(1+k/2)` Hz
  (440, 660, 880, 1100, …, 1980). Each slot is silent except for a tone burst that uses the same
  wall-clock length code as the window flash.
- **`sync.ps1`**: finds flash onsets (luma rising edges, `signalstats`) and burst onsets plus their
  frequencies (zero crossings) in a clip. It pairs flashes with bursts by their length code and reports
  `audio − video` offsets.
- **Headless Microsoft Edge 159** (Chromium; WebView2 runtime 159 is also installed) loads a page from a
  local node server that supports byte ranges. For each clip the page records: errors, duration, whether
  it played to the end, decoded/dropped frames, `videoWidth/Height` changes, `audioTracks` (enabled
  through `--enable-blink-features=AudioVideoTracks`), and the dominant frequencies of what actually
  plays (WebAudio `AnalyserNode`).

All capture targets were my own windows. No game was launched.

---

## 1. `gfxcapture` window capture → `h264_nvenc`, frames kept on the GPU

### 1.1 What the filter gives you (from `-h filter=gfxcapture`, behaviour checked)

| Item | Finding |
| --- | --- |
| Target | `hwnd=<decimal HWND>`. Other options: `window_title`/`window_class`/`window_exe` (regex), `monitor_idx`/`hmonitor`. |
| Border | `display_border` (default **false**) controls the yellow border. `capture_border` (default **false**) controls whether the window frame is captured: false means client area only. With `capture_border=0` the 1280x720 client area came out as exactly 1280x720. |
| Cursor | `capture_cursor=0` hides it (default true). |
| Output | D3D11 frames (`d3d11`, BGRA, `bgra(pc, gbr/bt709/iec61966-2-1)`) by default. `output_fmt=10bit\|16bit` give X2BGR10 / RGBAF16. |
| Rate | `max_framerate` (default 60) is a **ceiling**. Frames arrive only when the window content changes, so timing is variable. The test window repainted at about 50–55 fps, with timestamps on an 18.18 ms grid. |
| Scaling | `width`/`height` plus `resize_mode=crop\|scale\|scale_aspect` scale on the GPU inside the capture. VERIFIED: `width=960:height=540:resize_mode=scale_aspect` gave 960x540 frames. |

### 1.2 Frames on the GPU into NVENC: VERIFIED (pinned)

`h264_nvenc` accepts the `d3d11` BGRA frames directly, so there is no download and no `hwupload`. NVENC
converts to 4:2:0 itself. The bitstream VUI says: limited range, matrix BT.470BG (BT.601), primaries
BT.709, transfer IEC 61966-2-1. The output is High profile `yuv420p`.

Caveat: a direct `-f mp4` output from this chain writes the colour tags from the BGRA input into the
container (`pc` / `gbr`). Our pipeline never does that, because it writes `.ts` segments and joins them.
The joined MP4 reports `yuv420p(tv, bt470bg/bt709/iec61966-2-1)`, taken from the VUI, and Edge plays it.

Ways to convert BGRA→NV12 on the GPU first all **failed** in this build on this machine:

- `scale_d3d11=format=nv12`: `Could not create the texture (80070057)`. The same happens with
  `format=bgra` or a size, and on `ddagrab` input it fails with `Unsupported pixel format: (null)`.
- `hwmap=derive_device=cuda`: `-40` (not implemented).
- `hwmap=derive_device=d3d12va,scale_d3d12=format=nv12`: its `d3d12` output cannot reach NVENC.

So the encoder does the conversion, which is fine.

### 1.3 Window behaviour: VERIFIED

| Event | What happens |
| --- | --- |
| **Static window** (still image in ffplay) | gfxcapture delivers **one** frame and then nothing. `-t 3` never ended; it was killed after 8 s. Segments stop closing while the content is static. Games normally present every frame, but a paused or loading game that stops presenting behaves the same way. |
| **Minimised** | **No frames** while minimised: 0 frames over about 7 s, then normal again after restore. With the `fps=60` filter (section 3.1) the gap is filled with the last frame, held frozen, as soon as the next real frame arrives. One test showed an 8.1 s frozen frame and the clip played. While the window stays minimised, **no video segments are written at all**. |
| **Resized** | The output size stays the size at start. With the default `resize_mode=crop` the content is cropped or padded with black (after shrinking to 960x540 the segments stayed 1280x720). The recorder should restart the video ffmpeg on a size change, as planned. Joining across that restart works (section 6). |
| **Window closed** | The log says `Capture item closed`, then EOF. ffmpeg flushes and exits by itself about 0.3 s later. |

A frozen video source also causes an important problem for audio. See section 4.2.

---

## 2. Other encoders on the same chain

The video chain is the same for every encoder: `-f lavfi -i gfxcapture=…`, `-vf fps=60`, then:

| Encoder | Arguments after the source | Status |
| --- | --- | --- |
| `h264_nvenc` | `-vf fps=60 -c:v h264_nvenc -preset p4 -tune hq -rc cbr -b:v 20M -maxrate 20M -bufsize 40M -g 60 -forced-idr 1` | VERIFIED (pinned). 1 keyframe per segment, High profile. |
| `h264_amf` | `-vf fps=60 -c:v h264_amf -usage transcoding -quality balanced -rc cbr -b:v 20M -maxrate 20M -bufsize 40M -g 60 -bf 0 -header_spacing 60` | **UNVERIFIED**. `h264_amf` lists `d3d11`/`bgra` as input formats, so the frames should go straight in. The option names parse in the pinned build (an invalid option is rejected at parse time; these are not). Encoding here fails at device creation: `DLL amfrt64.dll failed to open`. |
| `h264_qsv` | `-vf fps=60,hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12 -c:v h264_qsv -preset medium -b:v 20M -maxrate 20M -bufsize 40M -g 60 -forced_idr 1 -look_ahead 0` | **UNVERIFIED**. `h264_qsv` only accepts `nv12`/`qsv`, so the frames must be mapped and converted first. The filter chain comes from the docs and was not run. The encoder options parse; encoding fails with `Error creating a MFX session: -9`. If the chain fails on Intel, the CPU route `fps=60,hwdownload,format=bgra,format=nv12` before `h264_qsv` is the fallback (also unverified). |
| `h264_mf` (CPU, LGPL build) | `-vf fps=60,hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=nv12 -c:v h264_mf -hw_encoding 0 -b:v 20M -g 60` | VERIFIED (pinned) at 1280x720: 60 fps real time, 1 keyframe per segment, **Constrained Baseline**, colour tags unspecified. Plays in Edge. |
| `libopenh264` (CPU, LGPL build) | `-vf fps=60,hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p -c:v libopenh264 -b:v 20M -g 60` | VERIFIED (pinned) at 1280x720: real time, Constrained Baseline, BT.709. It adds extra scene-change keyframes (2 per segment in the flash test), and the wrapper has no option to turn that off. It took about 4 s longer to start. Plays in Edge. |
| `libx264` (CPU, **GPL only**) | `-vf fps=60,hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p -c:v libx264 -preset veryfast -b:v 20M -maxrate 20M -bufsize 40M -g 60 -sc_threshold 0` | VERIFIED with the system build only. Without `-sc_threshold 0` it made 3 keyframes per segment. **Not in the LGPL build.** |

CPU paths download BGRA frames to system memory. That is fine at 720p. At 1440p and above it was not
measured; expect it to be heavy.

### Encoder probe command (`encoder.rs`): VERIFIED (pinned)

```
ffmpeg -hide_banner -v error -f lavfi -i color=c=black:s=1280x720:r=60 -frames:v 30 -pix_fmt nv12 -c:v <ENCODER> -f null -
```

Exit code 0 means the encoder works. Results on this machine with the pinned build:

| Encoder | Exit | Time | stderr |
| --- | --- | --- | --- |
| `h264_nvenc` | 0 | 412 ms | – |
| `h264_amf` | non-zero | 75 ms | `DLL amfrt64.dll failed to open` / `Failed to create hardware device context (AMF)` |
| `h264_qsv` | non-zero | 194 ms | `Error creating a MFX session: -9.` |
| `h264_mf` | 0 | 240 ms | – |
| `libopenh264` | 0 | 117 ms | – |

The test uses a CPU-side test pattern, not D3D11 frames. That is good enough to tell whether an encoder
exists, but a probe through `gfxcapture` would be stricter. The build also has `h264_d3d12va` and
`h264_vulkan`, which are vendor-neutral hardware encoders. `h264_d3d12va` failed on this input with a
format negotiation error and was not pursued.

---

## 3. `ddagrab` monitor capture: VERIFIED (pinned) with NVENC

```
-use_wallclock_as_timestamps 1 -itsoffset -<E> -f lavfi -i ddagrab=output_idx=<N>:framerate=60:draw_mouse=0
-map 0:v:0 -fps_mode passthrough -vf fps=60 <nvenc args as section 2> …
```

- The output is D3D11 BGRA at the monitor's native size (3440x1440 here). NVENC took it directly and
  produced High profile, level 5.2. Edge played it with 0 dropped frames.
- `ddagrab` duplicates frames itself (`dup_frames` default true), so a static desktop still gives
  constant frames, unlike `gfxcapture`.
- **No way to cap the height at 1440 on the GPU was found.** `scale_d3d11` fails, as in section 1.2.
  The CPU route (`hwdownload,format=bgra,scale=2560:-2,…`) ran at **0.94x** at 3440x1440, which is not
  real time. Recommendation: record `ddagrab` at native size. H.264 level 5.2 and NVENC handle up to
  4096 wide. Treat the 1440 cap as window-capture only, where `gfxcapture width/height` does it.
- AMF/QSV/CPU: use the same per-encoder arguments as section 2. UNVERIFIED for AMF/QSV. CPU at native
  resolution is likely too slow.

### 3.1 One timeline for everything (applies to sections 1, 3 and 4)

Every capture process gets `-use_wallclock_as_timestamps 1 -itsoffset -<E>` on its input and `-copyts` on
its output. `<E>` is a whole-second Unix epoch that the recorder picks **once per recording session**.
All processes and all restarts in that session share it. A segment's timestamps are then "seconds since E
by wall clock", so video and audio from separate processes, and from different runs, line up when joined.

- Use **`-vf fps=60` with `-fps_mode passthrough`**, not `-fps_mode cfr -r 60`. With `-copyts`, the cfr
  mode tries to fill from timestamp 0 to the first frame. Measured: about 1.3 s of duplicated pre-roll on
  a fresh epoch, and a `frame duplication too large, skipping` failure that dropped every frame when E
  was far back. The `fps` filter starts at the first real frame and fills gaps (minimise/static) with
  the previous frame.
- `-force_key_frames expr:gte(t,n_forced*1)` together with `-g 60` gave exactly one keyframe at the start
  of every 1 s segment.
- Segment timestamps grow from E. MPEG-TS timestamps wrap after 2^33/90000 s (about 26.5 h), so pick a
  new E before a session reaches about 24 h. This was not tested.

---

## 4. Audio: one named pipe, K stereo slots, split into K AAC tracks

### 4.1 Command: VERIFIED (pinned) for K = 1, 3 and 8

```
ffmpeg -hide_banner -nostats -use_wallclock_as_timestamps 1 -itsoffset -<E>
  -f f32le -ar 48000 -ac <2K> -i \\.\pipe\<name>
  -filter_complex "[0:a]aresample=async=1,asplit=<K>[s0][s1]…;[s0]pan=stereo|c0=c0|c1=c1[a0];[s1]pan=stereo|c0=c2|c1=c3[a1];…"
  -map [a0] -map [a1] … -c:a aac -b:a 160k -copyts
  -f segment -segment_time 1 -segment_format mpegts -segment_format_options mpegts_copyts=1
  -segment_list_type csv -segment_list <buf>\audio.csv -reset_timestamps 0 -segment_start_number <N> <buf>\a_%06d.ts
```

- For K = 1 use `[0:a]aresample=async=1[a0]`.
- `-ac 16` works without a channel layout. `pan` addresses `c0…c15` directly.
- `channelsplit` needs a named layout, so `asplit`+`pan` is used. Its cost was not measurable next to the
  AAC encoders.
- Slot mapping VERIFIED: extracting each track gave 440, 660, 880 (K=3) and 440…1980 Hz in order (K=8).
  All tracks had identical timing, so the slots stay sample-aligned.

### 4.2 Audio and video must be **separate ffmpeg processes**: VERIFIED

Both earlier layouts failed:

- **One process with audio and video in the same output**: when video stalls (window minimised), ffmpeg's
  scheduler stops reading the audio input. The pipe writer blocked: **9.66 s written in 17.42 s**. When
  reading resumed, wall-clock timestamps and `aresample` produced broken audio: bursts at irregular times.
- **One process with two separate outputs** (one video, one audio): the same thing happened (10.42 s in
  17.98 s).
- **Two processes** (video process and audio process, same E): the writer was never blocked (18.52 s in
  18.51 s). Audio stayed continuous through an 8 s minimise, and video showed the frozen frame.

The two-process layout also lets the recorder restart video (resize, crash) without touching audio. That
matters, because an MP4 audio track cannot hold a gap. See section 6.4.

### 4.3 Start-up, late data, missing pipe: VERIFIED (pinned)

- **The pipe server must exist before ffmpeg starts.** If it does not, ffmpeg exits at once (0.04 s,
  `Error opening input: No such file or directory`, non-zero exit).
- **ffmpeg blocks at start-up until the first bytes arrive.** With data starting 3 s after connect, a 1 s
  job took 4.24 s. The app should create the server, start ffmpeg, accept the connection, and start
  writing (silence if nothing else) straight away and continuously in real time.
- **Late data with wall-clock timestamps**: with data starting 2 s late, audio still lined up with video
  (+40 ms). The first segments simply had no audio packets. A join then needs a large probe
  (`-probesize 100M -analyzeduration 30M`), otherwise `Could not find codec parameters for stream 1`.
  With the continuous writer described above this does not happen.
- **Without wall-clock timestamps** (plain sample counting), the start offset depends on start-up timing:
  −104 ms in one run. With a 2 s late start in a single process the video fell apart
  (`dup` jumped by about 100 per second).
- `-thread_queue_size` is **no longer an input option** in ffmpeg 9.1. It fails with
  `cannot be applied to input url`; it is now a muxer option.
- `-isync 0` does not work for the pipe: `Unable to identify start times for Inputs #1 and 0 both`
  (the raw PCM input has no start time).

### 4.4 Measured A/V sync (audio minus video; positive means audio late)

| Run | Median | Range |
| --- | --- | --- |
| Two processes, minimise test (system build) | −0.002 s | −0.10…0.00 |
| Two processes, K=3 (system) | +0.030 s | +0.030…+0.047 |
| Pinned build, NVENC, K=3 | +0.048 s | 0.000…+0.048 |
| Pinned, h264_mf | +0.047 s | – |
| Pinned, openh264 | +0.030 s | – |
| Pinned, video restart mid-clip | +0.038…+0.043 s | – |
| One process, K=8 | +0.049 s | +0.032…+0.065 |

These numbers include up to 17 ms of video frame quantisation and the window's own repaint and compose
latency. Audio typically lands 30–50 ms late, which is inside normal lip-sync tolerance. A fixed
compensation (for example `-itsoffset -<E+0.04>` on audio) was **not** tested.

---

## 5. Segmenting: VERIFIED (pinned)

The flags are shown in sections 1, 3 and 4.1:
`-f segment -segment_time 1 -segment_format mpegts -segment_format_options mpegts_copyts=1 -segment_list_type csv -segment_list <file> -segment_start_number <N> -reset_timestamps 0`.

- Video segments are 1.000 s and 60 frames each, with exactly one keyframe (IDR) at the start. Audio
  segments are about 1.003 s.
- **The segment list updates live.** Polling every 0.5 s during a K=8 run showed one new line per second.
  Lines look like `v_000002.ts,2.383333,3.383333`, meaning `filename,start,end` in **seconds since E**.
  With `mpegts_copyts=1` these equal the TS timestamps exactly. Without it, the TS muxer adds 1.4 s.
- Quirks:
  - The **first** entry's start is always written as `0.000000`.
  - When stopped with `q`, the last entry is a short partial segment (for example `7.783333,7.916667`).
  - Each run's csv starts its own list.
- `-segment_start_number 1000` VERIFIED: names continued as `v_001000.ts` and so on. This means the
  recorder can keep file names unique across restarts.
- Stop ffmpeg gracefully by writing `q` to its stdin. The last segment and the list are then flushed.

---

## 6. Joining into an MP4

### 6.1 The concat **demuxer** is wrong for this; use the concat **protocol**: VERIFIED

With segments holding audio and video, the concat demuxer offset each file by its duration. That duration
ran from audio start to video end, about 1.035 s, so the timeline stretched by about 35 ms per segment:
flashes 1.04–1.06 s apart, and 600 frames over 10.35 s.

The concat **protocol** (`-i "concat:a.ts|b.ts|…"`, a byte-level join that keeps the timestamps) gave
exactly 60 fps and 10.000 s, with flashes 1.000 s apart.

- The protocol reports `Packet corrupt (stream = 0, dts = …)` at every file boundary. This is harmless:
  976 of 976 packets were kept.
- Across restarts it also works, because all runs share E and timestamps only ever increase (section 6.3).
- The concat demuxer was not retested with video-only segments.

### 6.2 Save command (mix + titled source tracks): VERIFIED (pinned)

Parameters:

- `Vfirst..Vlast`: the video segments to keep.
- `V0` = csv start of `Vfirst`. Never use entry 0 of a run; use the previous line's end instead.
- `V1` = csv end of `Vlast`.
- Audio segments: every audio csv line with `end > V0` and `start < V1`.
- `S` = the slots in the mix. `T[k]` = the title of slot k.

```
ffmpeg -hide_banner -v error -y -copyts
  -i "concat:v_000101.ts|v_000102.ts|…"            (input 0: video)
  -i "concat:a_000100.ts|a_000101.ts|…"            (input 1: K audio tracks)
  -filter_complex "[1:a:<s1>][1:a:<s2>]…amix=inputs=<|S|>:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]"
  -map 0:v:0 -map [mix] -map 1:a:0 -map 1:a:1 … -map 1:a:<K-1>
  -c:v copy -c:a copy -c:a:0 aac -b:a:0 192k
  -metadata:s:a:0 handler_name=Mix -disposition:a:0 default
  -metadata:s:a:1 handler_name=<T0> -disposition:a:1 0
  … up to a:<K> …
  -output_ts_offset -<V0> -to <V1> -movflags +faststart <clip.mp4>
```

Special cases:

- `|S| = 1`: `[1:a:<s>]anull[mix]` (still re-encoded).
- `|S| = 0`: `[1:a:0]volume=0[mix]`. This gives silence of exactly the clip's length (peak `-inf`). It is
  simpler than `anullsrc` with `-shortest`, and slot 0 (the game) always exists.

Notes:

- `-to <V1>` must be the **absolute** end. With `-copyts`, `-t` counts from timestamp 0: a 10 s request
  came out as 7.67 s.
- `-output_ts_offset -V0` shifts the clip so it starts at 0. Audio packets before `V0` are dropped.
- Result for a 10 s, K=3 clip: video 600 frames, 10.000 s, stream-copied (bit-identical). The mix is
  fresh AAC and is the default track; tracks 1–3 are copied. It took 150–350 ms.
- The **first** run of a freshly downloaded exe took up to 2.7 s, probably an antivirus scan.
- Windows command-line limit (32,767 characters): for long clips run ffmpeg with the buffer folder as the
  working directory and pass bare names (`v_000123.ts`). This was verified with relative names; 300-segment
  clips were not tested.
- Unicode output paths (`东方 Ori Will of the Wisps\ELDEN RING™ … .mp4`) VERIFIED.

**Mix levels** (two 0.8-amplitude tones at −1.4 dBFS each):

| Mix | Decoded peak |
| --- | --- |
| `amix normalize=0`, 2 sources | **+3.35 dBFS** |
| `amix normalize=0`, 3 sources | **+6.89 dBFS** |
| with `alimiter=limit=0.97:level=0` | **−0.24 dBFS** |

AAC keeps the float overs, but they clip on playback, so use the limiter. `alimiter` delays audio by
about 5 ms unless `latency=1` is set (measured +35 ms against +30 ms), so keep `latency=1`.

### 6.3 Restart and resolution change in one clip: VERIFIED (pinned), plays in Edge

The audio process ran without interruption. The video process captured a 1280x720 window for 6 s, was
stopped, and was restarted on a 960x540 window with the same E and `-segment_start_number 1000`.

The save command above joined `v_000001…v_000004 + v_001000…v_001004`. Result:

- One MP4: 10.08 s, 558 frames. The video gap during the restart shows as a held frame.
- Sync stayed +38–43 ms on both sides of the restart.
- **Edge played it to the end with 0 dropped frames.** `videoWidth/Height` changed from 1280x720 to
  960x540 at 4.42 s, with no error.
- An earlier copy of the same test with the system build (two runs, size change) also played: 720
  frames, size change at 9.2 s.

**So Task 6 does not need to re-encode for a resolution change**, at least in Chromium/Edge. The MP4
header shows the first size (1280x720). Other players were not tested.

### 6.4 Audio gaps cannot be stream-copied: VERIFIED (the failure)

When the **audio** process was also restarted, the gap in audio timestamps was **collapsed** by the MP4
muxer: an AAC track is just consecutive samples. Audio after the restart came out about 3.3 s early.
Hence the rule in section 4.2: do not restart the audio process together with video.

If the audio process does restart (crash), the clip must re-encode every audio track through
`aresample=async=1` to insert silence. That path is **UNVERIFIED**.

### 6.5 Re-mix an existing clip: VERIFIED (pinned)

Input is a saved clip laid out as: `a:0` = old mix, `a:1..a:K` = sources. Slot k is input `0:a:<k+1>`.

```
ffmpeg -hide_banner -v error -y -i <clip.mp4>
  -filter_complex "[0:a:<s1+1>][0:a:<s2+1>]amix=inputs=<n>:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]"
  -map 0:v:0 -map [mix] -map 0:a:1 … -map 0:a:<K>
  -c:v copy -c:a copy -c:a:0 aac -b:a:0 192k
  -metadata:s:a:0 handler_name=Mix -disposition:a:0 default -disposition:a:1 0 … -disposition:a:<K> 0
  -movflags +faststart <new.mp4>
```

- Empty subset: `[0:a:1]volume=0[mix]`.
- Copied tracks keep their `handler_name` by themselves. The video and all source tracks were
  **bit-identical** to the input (same per-stream MD5).
- 113–147 ms for 10 s.
- Write to a temp name, then replace the original.

### 6.6 Track titles, and reading them back with ffmpeg only: VERIFIED (pinned)

- **Use `handler_name`.** Chromium uses it as the `audioTracks[i].label` (Edge showed
  `Mix, Game, Microphone, Discord`). Unicode works (`东方 Ünïcødé`).
- `title=` is also stored (as a `name` atom) and read back as `name : …`. However, ffmpeg then logs
  `UDTA parsing failed retrying raw`, and a later stream copy drops it. Prefer `handler_name` alone.
- Read back with `ffmpeg -hide_banner -i <clip.mp4>`. The exit code is **1**
  (`At least one output file must be specified`); this is expected. stderr is UTF-8. Format:

```
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 90 kb/s (default)
    Metadata:
      handler_name    : Mix
  Stream #0:2[0x3](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 77 kb/s
    Metadata:
      handler_name    : Game
```

Parsing rule: each line matching `^\s*Stream #0:(\d+)\[0x[0-9a-f]+\](\(\w+\))?: Audio:` starts an audio
track; `(default)` at the end marks the default. The first following `^\s+handler_name\s+: (.*)$` before
the next `Stream` line is its title. Audio track index = order of appearance (0 = mix).

### 6.7 Playback in Chromium (headless Edge 159): VERIFIED

| Clip | Encoder / build | Result |
| --- | --- | --- |
| Single run, 1 track | nvenc / system | 600/600 frames, 22 dropped (headless timing), 440 Hz heard |
| Restart + size change, 2 tracks | nvenc / system | 720 frames, size change at 9.2 s, track 0 only enabled |
| Saved, mix {0,2} + 3 sources | nvenc / system and pinned | ended, 0 dropped, tracks `Mix:on, Game/Microphone/Discord:off`, 440+880 Hz heard |
| Saved, mix {0,2} | h264_mf / pinned | as above (Constrained Baseline) |
| Saved, mix {0,2} | openh264 / pinned | as above |
| Monitor capture 3440x1440 | nvenc (High@5.2) / pinned | ended, 0 dropped |
| Re-mix {1,2} | – | 660+880 Hz heard: the **new** mix plays |
| Re-mix with empty subset | – | silent |
| Restart + size change, mix + 2 sources | nvenc / pinned | ended, 0 dropped, 1280x720→960x540 at 4.42 s |

Chromium plays only the first, enabled audio track: the mix. Everything is H.264 High or Constrained
Baseline, `yuv420p`, AAC-LC, MP4 with faststart.

Not tested: the app's actual WebView2 control. The runtime version matches Edge, but it was not loaded
through WebView2 itself.

### 6.8 Thumbnail: VERIFIED (pinned)

```
ffmpeg -hide_banner -v error -y -ss 1 -i <clip.mp4> -frames:v 1 -vf scale=480:-2 -q:v 3 <thumb.jpg>
```

Produces a 480x270 MJPEG; the image was checked by eye. It took 1.05 s on a first run. For clips under
1 s use `-ss 0`.

---

## 7. HDR

**No cheap GPU tone-mapping path exists in this build on this machine. VERIFIED (negative).**

- `tonemap_opencl`: OpenCL cannot be derived from D3D11 on NVIDIA (`No matching devices found`), so
  frames would have to be downloaded.
- `libplacebo` (Vulkan): Vulkan cannot be derived from D3D11 (`Function not implemented`).
- `tonemap`/`zscale` are CPU-only, and downloading 1440p RGBAF16 at 60 fps is not viable.
- `scale_d3d11` (which could have done a colour-space change) does not work here (section 1.2).

Recommendation, as in the spec fallback: capture the default 8-bit BGRA (`output_fmt` default). What
Windows does to an HDR game in an 8-bit `gfxcapture`/`ddagrab` capture (clip, convert, or wash out) is
**UNVERIFIED**, because no HDR display was available. The README should say colours may look wrong for
HDR games.

---

## 8. Windows build thresholds (Microsoft docs)

| Feature | Minimum | Source |
| --- | --- | --- |
| Hide the capture border (`GraphicsCaptureSession.IsBorderRequired`) | Windows 10 version 2104, **build 20348** (UniversalApiContract v12) | https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.isborderrequired |
| Per-process audio loopback (`AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS` with `ActivateAudioInterfaceAsync`) | **Windows 10 build 20348** | https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ns-audioclientactivationparams-audioclient_process_loopback_params |
| Hide the cursor (`IsCursorCaptureEnabled`) | Windows 10 version 2004, build 19041 | https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.iscursorcaptureenabled |

Build 20348 itself is Windows Server 2022. The first consumer client at or above it is Windows 11
(build 22000). The spec's threshold "builds before 20348 → legacy path" is consistent with the docs.

Docs caveat: Microsoft says the border is only removed after the user agrees through
`GraphicsCaptureAccess.RequestAccessAsync(Borderless)`, which needs the packaged-app capability
`graphicsCaptureWithoutBorder`. How that applies to an unpackaged Win32 app such as ours (`gfxcapture`
with `display_border=0`) was **not verified visually**. My desktop screenshot attempt was not usable,
because the test window was covered by other windows, and I deleted it since it showed personal content.
Check this in the manual checklist.

---

## 9. The ffmpeg build to bundle

### 9.1 Choice: BtbN/FFmpeg-Builds LGPL (now published under the `FFmpeg-Builds` GitHub org)

| | |
| --- | --- |
| Version | `ffmpeg version n9.1-7-gb19b76de55-20261130`: release/9.1 branch, 7 commits after n9.1 |
| Asset URL (pinned) | https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1.zip |
| Zip SHA-256 | `B6542FBB6D391BAB3C52F77210E2403B3804B90241C3099F8497D8F4CA772536` (matches the GitHub asset digest) |
| `bin/ffmpeg.exe` SHA-256 | `4924D3C588793824472614CAA2F081BDF59C76BCEC7FD9F2943B5A70858F6722` (138,398,208 bytes) |
| Licence | **LGPL v3** (`--enable-version3`, no `--enable-gpl`/`nonfree`). `LICENSE.txt` in the zip is the LGPL-3.0 text. |
| Source | FFmpeg commit https://github.com/FFmpeg/FFmpeg/tree/b19b76de5528db185d0887a931957afbb16d3194 (2026-11-27). Build scripts: https://github.com/FFmpeg-Builds/FFmpeg-Builds (release page https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/tag/autobuild-2026-11-30-12-45) |

**Why the month-end build.** BtbN keeps daily autobuilds only for about 2 weeks, but keeps every month-end
build: the release list goes back to `autobuild-2025-01-31`. The 2026-12-12 daily asset I tried first
(`ffmpeg-n9.1-34-g0cad0744d7-win64-lgpl-9.1.zip`) would disappear soon, so the 2026-11-30 asset is pinned.
Mirroring the zip somewhere we control is still advisable.

### 9.2 What it contains (checked with `-encoders`, `-filters`, `-formats`, `-protocols`)

`h264_nvenc`, `h264_amf`, `h264_qsv`, `gfxcapture`, `ddagrab`, `aac`, the segment muxer, the concat
demuxer and concat protocol, mpegts, mp4, f32le, and lavfi are all present. It also has `amix`,
`alimiter`, `aresample`, `asplit`, `pan`, `volume`, `fps`, `vpp_qsv` and `vpp_amf`.

CPU H.264: **`h264_mf`** (Windows Media Foundation encoder) and **`libopenh264`**. `libx264` is absent
(it is GPL). So an LGPL build has everything needed, and there is no need for a GPL build.

Consequences:

- **The spec's CPU fallback `libx264` must change.** Recommended order: `h264_nvenc`, `h264_amf`,
  `h264_qsv`, then `h264_mf -hw_encoding 0`, then `libopenh264`. This touches the frozen encoder order in
  the Global Constraints, so it needs the architect.
- `libopenh264` here is compiled from source, so Cisco's free H.264 patent licence (which only covers
  Cisco's own binaries) does not apply. `h264_mf` uses the Windows encoder. Prefer `h264_mf`, and get
  legal advice before relying on openh264.

### 9.3 Same behaviour as the system build: VERIFIED

These were re-run with the pinned build:

- encoder probes;
- window capture through nvenc, h264_mf and libopenh264, each with K=3 pipe audio and segments;
- monitor capture through nvenc;
- the save with mix and titles;
- the restart with a resolution change;
- the thumbnail;
- `ffmpeg -i` title read-back;
- the Unicode output path.

Everything played in Edge (section 6.7). Sync matched (+30 to +48 ms). Save times were 0.2–0.85 s,
against 0.15–0.36 s with the system build.

`scripts/fetch-ffmpeg.ps1` downloads, verifies and installs this build. It was tested for:

- fresh install: 16.9 s;
- second run: skipped in 1.6 s;
- wrong expected zip hash: exit 1 and no file written;
- existing wrong binary: replaced.

---

## Decisions for Tasks 4–6, 17

The recorder runs **two ffmpeg processes per recording**: one for video and one for audio. They share an
epoch `E` (whole Unix seconds, chosen once per recording session). Both write 1 s MPEG-TS segments plus a
csv list into the buffer folder. ffmpeg is stopped by writing `q` to stdin.

### (a) Window capture, per encoder (video process)

Common part:

```
-hide_banner -nostats -loglevel info
-use_wallclock_as_timestamps 1 -itsoffset -<E>
-f lavfi -i gfxcapture=hwnd=<HWND>:max_framerate=60:capture_cursor=0[:width=<W>:height=<H>:resize_mode=scale_aspect]
-map 0:v:0 -fps_mode passthrough
<ENCODER ARGS>
-force_key_frames expr:gte(t,n_forced*1) -copyts
<SEGMENT ARGS video>   (see d)
```

Add `width/height/resize_mode` only when capping the height at 1440 (verified that it scales on the GPU).
`display_border` and `capture_border` keep their defaults (false).

| Encoder | ENCODER ARGS | Status |
| --- | --- | --- |
| nvenc | `-vf fps=60 -c:v h264_nvenc -preset p4 -tune hq -rc cbr -b:v <B> -maxrate <B> -bufsize <2B> -g 60 -forced-idr 1` | VERIFIED (pinned) |
| amf | `-vf fps=60 -c:v h264_amf -usage transcoding -quality balanced -rc cbr -b:v <B> -maxrate <B> -bufsize <2B> -g 60 -bf 0 -header_spacing 60` | UNVERIFIED (options parse; no AMD GPU) |
| qsv | `-vf fps=60,hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12 -c:v h264_qsv -preset medium -b:v <B> -maxrate <B> -bufsize <2B> -g 60 -forced_idr 1 -look_ahead 0` | UNVERIFIED (options parse; no Intel GPU) |
| CPU 1 (`h264_mf`) | `-vf fps=60,hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=nv12 -c:v h264_mf -hw_encoding 0 -b:v <B> -g 60` | VERIFIED (pinned), 720p |
| CPU 2 (`libopenh264`) | `-vf fps=60,hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p -c:v libopenh264 -b:v <B> -g 60` | VERIFIED (pinned), 720p |

`<B>` is the bitrate, for example 20M at 1080p60. Restart the video process (not the audio process) when
the window size changes.

### (b) Monitor capture, per encoder

Same as (a), with the input replaced by
`-f lavfi -i ddagrab=output_idx=<N>:framerate=60:draw_mouse=0` and the same ENCODER ARGS.

- nvenc: VERIFIED (pinned) at 3440x1440.
- amf/qsv: UNVERIFIED.
- CPU: VERIFIED that it runs only at small sizes; the CPU downscale at 3440x1440 was 0.94x.
- Record at native size, because no GPU scaler works here.

### (c) Audio pipe input and per-slot split (audio process): VERIFIED (pinned), K = 1, 3, 8

```
-hide_banner -nostats -loglevel info
-use_wallclock_as_timestamps 1 -itsoffset -<E>
-f f32le -ar 48000 -ac <2K> -i \\.\pipe\<name>
-filter_complex [0:a]aresample=async=1,asplit=<K>[s0]…[s<K-1>];[s0]pan=stereo|c0=c0|c1=c1[a0];…;[s<k>]pan=stereo|c0=c<2k>|c1=c<2k+1>[a<k>]
-map [a0] … -map [a<K-1>] -c:a aac -b:a 160k -copyts
<SEGMENT ARGS audio>
```

For K = 1 the filter is `[0:a]aresample=async=1[a0]`.

Rules for the Rust side:

- Create the pipe server before starting ffmpeg; otherwise ffmpeg exits at once.
- Start writing as soon as ffmpeg connects, and keep writing in real time with silence as filler. ffmpeg
  blocks at start-up until data arrives.
- Never restart the audio process because of a video restart.
- Slot 0 = game, 1 = microphone, then one slot per application.

### (d) Segmenting: VERIFIED (pinned)

```
-f segment -segment_time 1 -segment_format mpegts -segment_format_options mpegts_copyts=1
-segment_list_type csv -segment_list <buf>\video.csv|audio.csv
-segment_start_number <N> -reset_timestamps 0 <buf>\v_%06d.ts | <buf>\a_%06d.ts
```

- csv lines are `name,start,end` in seconds since E, one per closed segment.
- Ignore the start of each run's first line (it is always 0).
- Give each run a fresh `<N>` above the last number used, so names stay unique.

### (e) Joining (save): VERIFIED (pinned)

Use the **concat protocol**, not the concat demuxer; the reason is in section 6.1. Run with the working
directory set to the buffer folder:

```
-hide_banner -v error -y -copyts
-i concat:<v…|v…> -i concat:<a…|a…>
-filter_complex <mix>
-map 0:v:0 -map [mix] -map 1:a:0 … -map 1:a:<K-1>
-c:v copy -c:a copy -c:a:0 aac -b:a:0 192k
-metadata:s:a:0 handler_name=Mix -disposition:a:0 default
-metadata:s:a:<k+1> handler_name=<title k> -disposition:a:<k+1> 0   (for each k)
-output_ts_offset -<V0> -to <V1> -movflags +faststart <out.mp4>
```

`<mix>`:

- `|S| ≥ 2`: `[1:a:<s>]…amix=inputs=<|S|>:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]`
- `|S| = 1`: `[1:a:<s>]anull[mix]`
- `|S| = 0`: `[1:a:0]volume=0[mix]`

Choosing segments and bounds:

- Video segments: from the video csv for the last N seconds.
- `V0` = start of the first chosen segment; `V1` = end of the last.
- Audio segments: every audio csv line with `end > V0` and `start < V1`.
- Joins across video restarts and resolution changes play in Edge, so there is **no re-encode** for a
  resolution change.
- Write to a temp name in the clip folder, then rename.

### (f) Thumbnail: VERIFIED (pinned)

```
-hide_banner -v error -y -ss 1 -i <clip> -frames:v 1 -vf scale=480:-2 -q:v 3 <thumb.jpg>
```

Use `-ss 0` for clips shorter than 1 s.

### (g) Encoder probe: VERIFIED (pinned)

```
-hide_banner -v error -f lavfi -i color=c=black:s=1280x720:r=60 -frames:v 30 -pix_fmt nv12 -c:v <encoder> -f null -
```

Exit 0 means the encoder works; non-zero means not available.

Proposed order (needs architect approval, because the CPU encoder changes): `h264_nvenc`, `h264_amf`,
`h264_qsv`, `h264_mf`, `libopenh264`.

### (h) HDR: VERIFIED (negative)

No cheap GPU tone-map: OpenCL and Vulkan interop from D3D11 are both unavailable, and `scale_d3d11` is
broken. Record 8-bit SDR (default `output_fmt`). What HDR games look like is UNVERIFIED (no HDR display).

### (i) Windows build thresholds: from Microsoft docs, not verifiable here

| Feature | Minimum build |
| --- | --- |
| Hide capture border (`IsBorderRequired`) | ≥ 20348 |
| Per-process loopback | ≥ 20348 |
| Cursor hiding | ≥ 19041 |

Links are in section 8. Whether the border actually disappears for our unpackaged app is UNVERIFIED.

### (j) Chosen ffmpeg build

BtbN/FFmpeg-Builds LGPL v3 `n9.1-7-gb19b76de55-20261130`, from
https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-n9.1-7-gb19b76de55-win64-lgpl-9.1.zip

| | |
| --- | --- |
| Zip SHA-256 | `B6542FBB6D391BAB3C52F77210E2403B3804B90241C3099F8497D8F4CA772536` |
| exe SHA-256 | `4924D3C588793824472614CAA2F081BDF59C76BCEC7FD9F2943B5A70858F6722` |
| Source | https://github.com/FFmpeg/FFmpeg/tree/b19b76de5528db185d0887a931957afbb16d3194 |

VERIFIED (pinned): installed by `scripts/fetch-ffmpeg.ps1` and passed all of section 9.3. Ship its
`LICENSE.txt` with the installer and the About screen (the fetch script does not extract it yet).

### (k) Re-mix an existing clip: VERIFIED (pinned)

```
-hide_banner -v error -y -i <clip>
-filter_complex <mix built from [0:a:<s+1>]>
-map 0:v:0 -map [mix] -map 0:a:1 … -map 0:a:<K>
-c:v copy -c:a copy -c:a:0 aac -b:a:0 192k
-metadata:s:a:0 handler_name=Mix -disposition:a:0 default -disposition:a:1 0 … -disposition:a:<K> 0
-movflags +faststart <tmp.mp4>
```

- The input map skips the old mix (`0:a:0`).
- The empty subset uses `[0:a:1]volume=0[mix]`.
- Video and source tracks come out bit-identical to the input.
- Write to a temp name, then replace the original.

### (l) Read track titles and count: VERIFIED (pinned)

Run `-hide_banner -i <clip>`; exit 1 is expected. Parse UTF-8 stderr:

- each `Stream #0:n[0x..](und): Audio: …` line is an audio track, with `(default)` marking the mix;
- its title is the next `handler_name    : <title>` line;
- the count is the number of audio stream lines, and track 0 is the mix.

Details are in section 6.6.
