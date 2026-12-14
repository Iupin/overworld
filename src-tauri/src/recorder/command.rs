//! Building ffmpeg command lines.

use std::path::{Path, PathBuf};

use super::buffer::{concat_input, Segment};
use crate::encoder::{ffmpeg_name, has_quality_mode, InputPath, RateControl};
use crate::types::{BitratePreset, CaptureMode, CaptureTarget, VideoEncoder};

/// One video process (research Decisions (a)/(b)). `epoch` is E in whole Unix seconds.
pub struct VideoSpec {
    pub mode: CaptureMode,
    pub target: CaptureTarget,
    pub encoder: VideoEncoder,
    pub fps: u32,
    pub max_height: u32,
    pub bitrate: BitratePreset,
    /// Capped constant quality, or constant bitrate (see [`codec_args`]).
    pub rate_control: RateControl,
    /// How the capture's frames reach the encoder (see [`video_filters`]).
    pub path: InputPath,
    pub epoch: u64,
    pub buffer_dir: PathBuf,
    pub start_number: u64,
    /// Draw the mouse pointer (desktop capture, Monitor mode only); a game's window and a
    /// game's monitor are recorded without it.
    pub pointer: bool,
}

/// One audio process (research Decisions (c)).
pub struct AudioSpec {
    /// Full pipe path, e.g. `\\.\pipe\overworld-audio`.
    pub pipe: String,
    /// K stereo slots (1..=8); the pipe carries 2K channels.
    pub slots: u32,
    pub epoch: u64,
    pub buffer_dir: PathBuf,
    pub start_number: u64,
}

/// Keeps the aspect ratio, rounds to even numbers and never upscales. A `max_height`
/// below 2 means no cap.
pub fn output_size(w: u32, h: u32, max_height: u32) -> (u32, u32) {
    let even = |x: u32| x & !1;
    if h <= max_height || max_height < 2 {
        return (even(w), even(h));
    }
    let nh = even(max_height);
    // Nearest even width: round(w * nh / h / 2) * 2.
    let nw = (u64::from(w) * u64::from(nh) + u64::from(h)) / (2 * u64::from(h)) * 2;
    // nh < h, so nw <= w and the cast cannot truncate.
    (nw as u32, nh)
}

/// The highest video bitrate ever requested (kbit/s): a 4K monitor capture at Medium
/// would otherwise ask for 80 Mbit/s.
pub const MAX_BITRATE_KBPS: u32 = 60_000;

/// Base 12000/20000/35000 kbit/s at 1920x1080@60, linear in pixels, x0.6 when
/// `fps <= 30`, rounded. Not capped; [`video_args`] caps it at [`MAX_BITRATE_KBPS`].
/// In the quality mode this is the cap (`-maxrate`); in constant bitrate the bitrate.
pub fn bitrate_kbps(p: BitratePreset, w: u32, h: u32, fps: u32) -> u32 {
    let base = match p {
        BitratePreset::Low => 12000.0,
        BitratePreset::Medium => 20000.0,
        BitratePreset::High => 35000.0,
    };
    let pixels = f64::from(w) * f64::from(h) / (1920.0 * 1080.0);
    let rate = if fps <= 30 { 0.6 } else { 1.0 };
    (base * pixels * rate).round() as u32
}

/// The constant-quality level of `p` (NVENC `-cq`, AMF `-qvbr_quality_level`): 32 / 28 /
/// 23 for Low / Medium / High (docs/research encode report, recommendation (c)). Quality
/// does not depend on the size or frame rate; only the cap does.
pub fn quality_level(p: BitratePreset) -> u32 {
    match p {
        BitratePreset::Low => 32,
        BitratePreset::Medium => 28,
        BitratePreset::High => 23,
    }
}

/// Arguments for the video process: research Decisions (a) (window) or (b) (monitor),
/// then the segment arguments of (d). The rates and GOP that the research shows as `60`
/// follow `spec.fps`. The bitrate is computed for the recorded size (the capped window
/// size, or the target's size for a monitor, which is recorded at native size), capped at
/// [`MAX_BITRATE_KBPS`].
pub fn video_args(spec: &VideoSpec) -> Vec<String> {
    let fps = spec.fps;
    let (w, h) = (spec.target.width, spec.target.height);
    let (input, (out_w, out_h)) = match spec.mode {
        CaptureMode::Window => {
            let size = output_size(w, h, spec.max_height);
            let mut input = format!(
                "gfxcapture=hwnd={}:max_framerate={fps}:capture_cursor=0",
                spec.target.hwnd
            );
            if size != (w, h) {
                input.push_str(&format!(
                    ":width={}:height={}:resize_mode=scale_aspect",
                    size.0, size.1
                ));
            }
            (input, size)
        }
        CaptureMode::Monitor => (
            format!(
                "ddagrab=output_idx={}:framerate={fps}:draw_mouse={}",
                spec.target.monitor_index,
                u8::from(spec.pointer)
            ),
            (w, h),
        ),
    };
    let b = bitrate_kbps(spec.bitrate.clone(), out_w, out_h, fps).min(MAX_BITRATE_KBPS);

    let mut args = strings(&["-hide_banner", "-nostats", "-loglevel", "info"]);
    args.extend(epoch_args(spec.epoch));
    args.extend(strings(&["-f", "lavfi", "-i"]));
    args.push(input);
    args.extend(strings(&["-map", "0:v:0", "-fps_mode", "passthrough"]));
    args.extend(encoder_args(
        &spec.encoder,
        spec.path,
        fps,
        b,
        quality_level(spec.bitrate.clone()),
        spec.rate_control,
    ));
    args.extend(strings(&[
        "-force_key_frames",
        "expr:gte(t,n_forced*1)",
        "-copyts",
    ]));
    args.extend(segment_args(
        &spec.buffer_dir,
        "video.csv",
        "v_%06d.ts",
        spec.start_number,
    ));
    args
}

/// `-vf <filters>` ([`video_filters`]) and the [`codec_args`] of research Decisions (a).
fn encoder_args(
    encoder: &VideoEncoder,
    path: InputPath,
    fps: u32,
    b: u32,
    q: u32,
    mode: RateControl,
) -> Vec<String> {
    let mut args = vec!["-vf".to_string(), video_filters(encoder, path, fps)];
    args.extend(codec_args(encoder, fps, b, q, mode));
    args
}

/// The CPU encoder's chain: the capture's D3D11 BGRA frames downloaded to memory and
/// converted to NV12, BT.709 limited range.
const DOWNLOAD_CHAIN: &str =
    ",hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=nv12";

/// The video filters after the capture: `fps=<fps>`, then what brings the capture's D3D11
/// BGRA frames to `encoder` on `path`. Also run by the encoder probe.
///
/// - [`InputPath::Direct`]: NVENC and AMF take the D3D11 frames as they are; QSV maps them
///   to its own device and converts them to NV12 there (research Decisions (a)).
/// - [`InputPath::GpuConvert`] (AMF): `vpp_amf` converts them to NV12 on the GPU, BT.709
///   limited range like the CPU chain (unverified on AMD hardware).
/// - [`InputPath::Download`]: the CPU encoder's chain, then the hardware encoder.
///
/// The CPU encoder always downloads; a path an encoder does not have (GPU conversion for
/// NVENC or QSV) means Direct.
pub fn video_filters(encoder: &VideoEncoder, path: InputPath, fps: u32) -> String {
    let chain = match (encoder, path) {
        (VideoEncoder::Cpu, _) | (_, InputPath::Download) => DOWNLOAD_CHAIN,
        (VideoEncoder::Amf, InputPath::GpuConvert) => {
            ",vpp_amf=format=nv12:color_profile=bt709:out_color_range=studio"
        }
        (VideoEncoder::Qsv, _) => ",hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12",
        (VideoEncoder::Nvenc | VideoEncoder::Amf, _) => "",
    };
    format!("fps={fps}{chain}")
}

/// ENCODER ARGS of research Decisions (a) from `-c:v` on, with `60` = `fps`, `<B>` = `b`
/// kbit/s and quality level `q` (see [`quality_level`]). Also run by the encoder probe.
///
/// - [`RateControl::Quality`] (docs/decisions.md, "Recorded format"): NVENC
///   `-rc vbr -cq q -b:v 0` and AMF `-rc qvbr -qvbr_quality_level q`, both capped at
///   `-maxrate B` with a `2B` buffer: calm scenes take less, and at the cap a clip is about
///   the size of constant bitrate (measured within 1 %, see docs/decisions.md). AMF is
///   untested on hardware.
/// - [`RateControl::Constant`]: constant bitrate `B` (`-b:v B -maxrate B -bufsize 2B`), the
///   arguments of earlier versions.
///
/// QSV and the CPU encoder have no capped quality mode here and always use their
/// constant-bitrate arguments (QSV and AMF as the research table gives them, unverified
/// on hardware).
pub(crate) fn codec_args(
    encoder: &VideoEncoder,
    fps: u32,
    b: u32,
    q: u32,
    mode: RateControl,
) -> Vec<String> {
    let name = ffmpeg_name(encoder.clone());
    let (rate, buf, gop, q) = (
        format!("{b}k"),
        format!("{}k", 2 * u64::from(b)),
        fps.to_string(),
        q.to_string(),
    );
    let quality = mode == RateControl::Quality && has_quality_mode(encoder);
    let mut args: Vec<String> = Vec::new();
    let mut push = |items: &[&str]| args.extend(strings(items));
    match encoder {
        VideoEncoder::Nvenc => {
            push(&["-c:v", name, "-preset", "p4", "-tune", "hq"]);
            if quality {
                push(&["-rc", "vbr", "-cq", &q, "-b:v", "0"]);
            } else {
                push(&["-rc", "cbr", "-b:v", &rate]);
            }
            push(&[
                "-maxrate",
                &rate,
                "-bufsize",
                &buf,
                "-g",
                &gop,
                "-forced-idr",
                "1",
            ]);
        }
        VideoEncoder::Amf => {
            push(&["-c:v", name, "-usage", "transcoding", "-quality", "balanced"]);
            if quality {
                push(&["-rc", "qvbr", "-qvbr_quality_level", &q]);
            } else {
                push(&["-rc", "cbr"]);
            }
            push(&[
                "-b:v",
                &rate,
                "-maxrate",
                &rate,
                "-bufsize",
                &buf,
                "-g",
                &gop,
                "-bf",
                "0",
                "-header_spacing",
                &gop,
            ]);
        }
        VideoEncoder::Qsv => push(&[
            "-c:v",
            name,
            "-preset",
            "medium",
            "-b:v",
            &rate,
            "-maxrate",
            &rate,
            "-bufsize",
            &buf,
            "-g",
            &gop,
            "-forced_idr",
            "1",
            "-look_ahead",
            "0",
        ]),
        VideoEncoder::Cpu => push(&["-c:v", name, "-hw_encoding", "0", "-b:v", &rate, "-g", &gop]),
    }
    args
}

/// Arguments for the audio process: research Decisions (c), then (d). `slots` is
/// clamped to 1..=8; the pipe carries `2 * slots` channels.
pub fn audio_args(spec: &AudioSpec) -> Vec<String> {
    let k = spec.slots.clamp(1, 8);
    let filter = if k == 1 {
        "[0:a]aresample=async=1[a0]".to_string()
    } else {
        let splits: String = (0..k).map(|i| format!("[s{i}]")).collect();
        let mut parts = vec![format!("[0:a]aresample=async=1,asplit={k}{splits}")];
        parts.extend(
            (0..k).map(|i| format!("[s{i}]pan=stereo|c0=c{}|c1=c{}[a{i}]", 2 * i, 2 * i + 1)),
        );
        parts.join(";")
    };

    let mut args = strings(&["-hide_banner", "-nostats", "-loglevel", "info"]);
    args.extend(epoch_args(spec.epoch));
    args.extend(strings(&["-f", "f32le", "-ar", "48000", "-ac"]));
    args.push((2 * k).to_string());
    args.push("-i".into());
    args.push(spec.pipe.clone());
    args.push("-filter_complex".into());
    args.push(filter);
    for i in 0..k {
        args.push("-map".into());
        args.push(format!("[a{i}]"));
    }
    args.extend(strings(&["-c:a", "aac", "-b:a", "160k", "-copyts"]));
    args.extend(segment_args(
        &spec.buffer_dir,
        "audio.csv",
        "a_%06d.ts",
        spec.start_number,
    ));
    args
}

/// `-use_wallclock_as_timestamps 1 -itsoffset -<E>` (research section 3.1).
fn epoch_args(epoch: u64) -> Vec<String> {
    vec![
        "-use_wallclock_as_timestamps".into(),
        "1".into(),
        "-itsoffset".into(),
        format!("-{epoch}"),
    ]
}

/// SEGMENT ARGS of research Decisions (d).
fn segment_args(buffer_dir: &Path, list: &str, pattern: &str, start_number: u64) -> Vec<String> {
    let mut args = strings(&[
        "-f",
        "segment",
        "-segment_time",
        "1",
        "-segment_format",
        "mpegts",
        "-segment_format_options",
        "mpegts_copyts=1",
        "-segment_list_type",
        "csv",
        "-segment_list",
    ]);
    args.push(path_arg(&buffer_dir.join(list)));
    args.push("-segment_start_number".into());
    args.push(start_number.to_string());
    args.extend(strings(&["-reset_timestamps", "0"]));
    args.push(path_arg(&buffer_dir.join(pattern)));
    args
}

/// Save: research Decisions (e). Run with the buffer folder as working directory (the
/// inputs are bare file names). `labels` are the K source titles in slot order; `mix`
/// holds 1-based track numbers; entries outside `1..=labels.len()` and repeats are ignored.
/// With no audio segments the clip is video-only. The caller must pass at least one video
/// segment (an empty `concat:` input fails).
pub fn join_args(
    video: &[Segment],
    audio: &[Segment],
    out: &Path,
    labels: &[String],
    mix: &[u32],
) -> Vec<String> {
    let v0 = video.first().map_or(0.0, |s| s.start);
    let v1 = video.last().map_or(0.0, |s| s.end);

    let mut args = strings(&["-hide_banner", "-v", "error", "-y", "-copyts", "-i"]);
    args.push(concat_input(video));
    if audio.is_empty() {
        args.extend(strings(&["-map", "0:v:0", "-c:v", "copy"]));
    } else {
        args.push("-i".into());
        args.push(concat_input(audio));
        args.push("-filter_complex".into());
        args.push(mix_filter(1, 0, &valid_mix(mix, labels.len())));
        args.extend(strings(&["-map", "0:v:0", "-map", "[mix]"]));
        for k in 0..labels.len() {
            args.push("-map".into());
            args.push(format!("1:a:{k}"));
        }
        args.extend(mix_codec_args());
        for (k, label) in labels.iter().enumerate() {
            args.push(format!("-metadata:s:a:{}", k + 1));
            args.push(format!("handler_name={label}"));
            args.push(format!("-disposition:a:{}", k + 1));
            args.push("0".into());
        }
    }
    args.push("-output_ts_offset".into());
    args.push(format!("-{v0:.6}"));
    args.push("-to".into());
    args.push(format!("{v1:.6}"));
    args.extend(strings(&["-movflags", "+faststart"]));
    args.push(path_arg(out));
    args
}

/// Re-mix a saved clip (`a:0` = old mix, `a:1..a:K` = sources): research Decisions (k).
/// The copied source tracks keep their own `handler_name`; `labels` gives K. Entries of
/// `mix` outside `1..=K` and repeats are ignored, so the old mix is never mixed in.
pub fn remix_args(clip: &Path, out: &Path, labels: &[String], mix: &[u32]) -> Vec<String> {
    remix_args_with(clip, out, labels.len(), mix, "")
}

/// [`remix_args`] for `k` source tracks, with `post` (filters starting with a comma, e.g. the
/// loudness normalisation's gain) applied to the mix after the recipe.
pub(crate) fn remix_args_with(clip: &Path, out: &Path, k: usize, mix: &[u32], post: &str) -> Vec<String> {
    let mut args = strings(&["-hide_banner", "-v", "error", "-y", "-i"]);
    args.push(path_arg(clip));
    args.push("-filter_complex".into());
    args.push(format!("{}{post}[mix]", mix_chain(0, 1, &valid_mix(mix, k))));
    args.extend(strings(&["-map", "0:v:0", "-map", "[mix]"]));
    for t in 1..=k {
        args.push("-map".into());
        args.push(format!("0:a:{t}"));
    }
    args.extend(mix_codec_args());
    for t in 1..=k {
        args.push(format!("-disposition:a:{t}"));
        args.push("0".into());
    }
    args.extend(strings(&["-movflags", "+faststart"]));
    args.push(path_arg(out));
    args
}

/// The entries of `mix` in `1..=tracks`, first occurrence of each, in order.
fn valid_mix(mix: &[u32], tracks: usize) -> Vec<u32> {
    let mut valid: Vec<u32> = Vec::new();
    for &t in mix {
        let in_range = t >= 1 && usize::try_from(t).is_ok_and(|t| t <= tracks);
        if in_range && !valid.contains(&t) {
            valid.push(t);
        }
    }
    valid
}

/// The `[mix]` filter over the 1-based tracks in `mix` (all in range, see [`valid_mix`]). Track `t` is `[<input>:a:<t-1+base>]`:
/// base 0 for the segments (slot k = `1:a:k`), base 1 for a saved clip (slot k = `0:a:k+1`).
fn mix_filter(input: u32, base: u32, mix: &[u32]) -> String {
    format!("{}[mix]", mix_chain(input, base, mix))
}

/// [`mix_filter`] without its output label, so filters can follow it (the loudness
/// measurement and gain).
pub(crate) fn mix_chain(input: u32, base: u32, mix: &[u32]) -> String {
    let pad = |t: u32| format!("[{input}:a:{}]", (t + base).saturating_sub(1));
    match mix {
        [] => format!("[{input}:a:{base}]volume=0"),
        [t] => format!("{}anull", pad(*t)),
        _ => {
            let pads: String = mix.iter().map(|&t| pad(t)).collect();
            format!(
                "{pads}amix=inputs={}:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1",
                mix.len()
            )
        }
    }
}

/// Codec, title and disposition of the mix track (research (e) and (k)).
fn mix_codec_args() -> Vec<String> {
    strings(&[
        "-c:v",
        "copy",
        "-c:a",
        "copy",
        "-c:a:0",
        "aac",
        "-b:a:0",
        "192k",
        "-metadata:s:a:0",
        "handler_name=Mix",
        "-disposition:a:0",
        "default",
    ])
}

/// `-hide_banner -i <clip>`: research Decisions (l). Exit code 1 is expected; read stderr.
pub fn probe_titles_args(clip: &Path) -> Vec<String> {
    vec!["-hide_banner".into(), "-i".into(), path_arg(clip)]
}

/// The `handler_name` titles of the audio streams after the first (the mix), in order,
/// from `ffmpeg -i` stderr (research section 6.6). A stream without a title gives `""`.
pub fn parse_track_titles(ffmpeg_stderr: &str) -> Vec<String> {
    audio_titles(ffmpeg_stderr).into_iter().skip(1).collect()
}

/// The source track titles of a clip Overworld wrote, for a clip re-found by a rescan:
/// [`parse_track_titles`] when the first audio track is Overworld's mix (titled `Mix`, see
/// `mix_codec_args`) and at least one source track has a title; otherwise none, so a file
/// from elsewhere never gets mix choices (re-mixing it would rebuild its first track).
pub fn clip_track_titles(ffmpeg_stderr: &str) -> Vec<String> {
    let titles = audio_titles(ffmpeg_stderr);
    match titles.split_first() {
        Some((mix, sources)) if mix == "Mix" && sources.iter().any(|t| !t.is_empty()) => {
            sources.to_vec()
        }
        _ => Vec::new(),
    }
}

/// The `handler_name` titles of all audio streams, in order (`""` for one without), from
/// `ffmpeg -i` stderr. Also read by the editor, which needs the mix's title too.
pub fn audio_titles(ffmpeg_stderr: &str) -> Vec<String> {
    let mut titles: Vec<Option<String>> = Vec::new();
    // Whether the latest `Stream` line was an audio stream.
    let mut in_audio = false;
    for line in ffmpeg_stderr.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Stream #") {
            in_audio = rest
                .split_once(": ")
                .is_some_and(|(_, kind)| kind.starts_with("Audio:"));
            if in_audio {
                titles.push(None);
            }
        } else if let Some(rest) = line.strip_prefix("handler_name") {
            let Some(value) = rest.trim_start().strip_prefix(':') else {
                continue;
            };
            match titles.last_mut() {
                Some(title) if in_audio && title.is_none() => {
                    *title = Some(value.trim().to_string())
                }
                _ => {}
            }
        }
    }
    titles.into_iter().map(Option::unwrap_or_default).collect()
}

/// Thumbnail: research Decisions (f); the frame at 1 s, or at 0 for clips under 1 s.
pub fn thumbnail_args(clip: &Path, out_jpg: &Path, clip_ms: i64) -> Vec<String> {
    let ss = if clip_ms < 1000 { "0" } else { "1" };
    let mut args = strings(&["-hide_banner", "-v", "error", "-y", "-ss", ss, "-i"]);
    args.push(path_arg(clip));
    args.extend(strings(&[
        "-frames:v",
        "1",
        "-vf",
        "scale=480:-2",
        "-q:v",
        "3",
    ]));
    args.push(path_arg(out_jpg));
    args
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// A path as one argument. `Vec<String>` cannot carry unpaired UTF-16 surrogates, which
/// are replaced; every real path (spaces, non-ASCII) passes unchanged.
fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoder::{InputPath, RateControl};
    use crate::types::BitratePreset::{High, Low, Medium};
    use crate::types::VideoEncoder::{Amf, Cpu, Nvenc, Qsv};

    const EPOCH: u64 = 1_797_000_000;

    fn target(width: u32, height: u32) -> CaptureTarget {
        CaptureTarget {
            pid: 4242,
            hwnd: 0x0003_04F2,
            monitor_index: 1,
            exe: PathBuf::from(r"C:\Games\Hades\Hades.exe"),
            width,
            height,
        }
    }

    fn video_spec(mode: CaptureMode, encoder: VideoEncoder, w: u32, h: u32) -> VideoSpec {
        VideoSpec {
            mode,
            target: target(w, h),
            encoder,
            fps: 60,
            max_height: 1440,
            bitrate: Medium,
            rate_control: RateControl::Quality,
            path: InputPath::Direct,
            epoch: EPOCH,
            buffer_dir: PathBuf::from(r"C:\Users\Ünï Name\AppData\Local\Overworld\buffer"),
            start_number: 1000,
            pointer: false,
        }
    }

    fn audio_spec(slots: u32) -> AudioSpec {
        AudioSpec {
            pipe: r"\\.\pipe\overworld-audio-1".into(),
            slots,
            epoch: EPOCH,
            buffer_dir: PathBuf::from(r"C:\buf dir"),
            start_number: 7,
        }
    }

    /// The value following `flag` (first occurrence).
    fn after<'a>(args: &'a [String], flag: &str) -> &'a str {
        let i = args
            .iter()
            .position(|a| a == flag)
            .unwrap_or_else(|| panic!("{flag} missing in {args:?}"));
        &args[i + 1]
    }

    /// Every value following `flag`.
    fn all_after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2)
            .filter(|w| w[0] == flag)
            .map(|w| w[1].as_str())
            .collect()
    }

    fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
        args.windows(2).any(|w| w[0] == flag && w[1] == value)
    }

    fn labels(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn segs(prefix: &str, first: u32, starts: &[(f64, f64)]) -> Vec<Segment> {
        starts
            .iter()
            .enumerate()
            .map(|(i, &(start, end))| Segment {
                file: PathBuf::from(format!(r"C:\buf\{prefix}_{:06}.ts", first + i as u32)),
                start,
                end,
            })
            .collect()
    }

    // ---- output_size / bitrate_kbps ----

    #[test]
    fn output_size_caps_height_keeps_aspect_and_evens() {
        assert_eq!(output_size(2560, 1440, 1440), (2560, 1440));
        assert_eq!(output_size(3840, 2160, 1440), (2560, 1440));
        assert_eq!(output_size(1921, 1081, 1440), (1920, 1080));
        assert_eq!(output_size(1280, 720, 1440), (1280, 720));
        assert_eq!(output_size(3440, 1440, 1080), (2580, 1080));
        assert_eq!(output_size(0, 0, 1440), (0, 0));
    }

    #[test]
    fn bitrate_scales_with_pixels_and_low_frame_rates() {
        assert_eq!(bitrate_kbps(Medium, 1920, 1080, 60), 20000);
        assert_eq!(bitrate_kbps(Medium, 2560, 1440, 60), 35556);
        assert_eq!(bitrate_kbps(Medium, 1920, 1080, 30), 12000);
        assert_eq!(bitrate_kbps(High, 1920, 1080, 60), 35000);
        assert_eq!(bitrate_kbps(Low, 1920, 1080, 60), 12000);
    }

    // ---- video_args ----

    #[test]
    fn video_args_name_each_encoder() {
        for (enc, name) in [
            (Nvenc, "h264_nvenc"),
            (Amf, "h264_amf"),
            (Qsv, "h264_qsv"),
            (Cpu, "h264_mf"),
        ] {
            let args = video_args(&video_spec(CaptureMode::Window, enc.clone(), 1920, 1080));
            assert_eq!(after(&args, "-c:v"), name);
            assert_eq!(has_pair(&args, "-hw_encoding", "0"), enc == Cpu, "{name}");
        }
    }

    #[test]
    fn video_args_reproduce_the_nvenc_window_command() {
        let spec = video_spec(CaptureMode::Window, Nvenc, 1920, 1080);
        let buf = &spec.buffer_dir;
        let expected: Vec<String> = [
            "-hide_banner",
            "-nostats",
            "-loglevel",
            "info",
            "-use_wallclock_as_timestamps",
            "1",
            "-itsoffset",
            "-1797000000",
            "-f",
            "lavfi",
            "-i",
            "gfxcapture=hwnd=197874:max_framerate=60:capture_cursor=0",
            "-map",
            "0:v:0",
            "-fps_mode",
            "passthrough",
            "-vf",
            "fps=60",
            "-c:v",
            "h264_nvenc",
            "-preset",
            "p4",
            "-tune",
            "hq",
            "-rc",
            "vbr",
            "-cq",
            "28",
            "-b:v",
            "0",
            "-maxrate",
            "20000k",
            "-bufsize",
            "40000k",
            "-g",
            "60",
            "-forced-idr",
            "1",
            "-force_key_frames",
            "expr:gte(t,n_forced*1)",
            "-copyts",
            "-f",
            "segment",
            "-segment_time",
            "1",
            "-segment_format",
            "mpegts",
            "-segment_format_options",
            "mpegts_copyts=1",
            "-segment_list_type",
            "csv",
            "-segment_list",
            buf.join("video.csv").to_str().unwrap(),
            "-segment_start_number",
            "1000",
            "-reset_timestamps",
            "0",
            buf.join("v_%06d.ts").to_str().unwrap(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(video_args(&spec), expected);
    }

    /// The encoder arguments of `video_args` (after `-vf <filters>`, before the keyframes).
    fn codec_part(args: &[String]) -> Vec<String> {
        let from = args.iter().position(|a| a == "-c:v").unwrap();
        let to = args.iter().position(|a| a == "-force_key_frames").unwrap();
        args[from..to].to_vec()
    }

    fn spec_with(encoder: VideoEncoder, bitrate: BitratePreset, rate: RateControl) -> VideoSpec {
        let mut spec = video_spec(CaptureMode::Window, encoder, 1920, 1080);
        spec.bitrate = bitrate;
        spec.rate_control = rate;
        spec
    }

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn quality_levels_follow_the_research_presets() {
        assert_eq!(quality_level(High), 23);
        assert_eq!(quality_level(Medium), 28);
        assert_eq!(quality_level(Low), 32);
    }

    #[test]
    fn nvenc_quality_mode_is_constant_quality_capped_at_the_preset_bitrate() {
        for (preset, q, cap) in [(High, 23, 35000), (Medium, 28, 20000), (Low, 32, 12000)] {
            let args = video_args(&spec_with(Nvenc, preset.clone(), RateControl::Quality));
            assert_eq!(after(&args, "-vf"), "fps=60");
            assert_eq!(
                codec_part(&args),
                words(&format!(
                    "-c:v h264_nvenc -preset p4 -tune hq -rc vbr -cq {q} -b:v 0 \
                     -maxrate {cap}k -bufsize {}k -g 60 -forced-idr 1",
                    2 * cap
                )),
                "{preset:?}"
            );
        }
    }

    #[test]
    fn amf_quality_mode_is_qvbr_capped_at_the_preset_bitrate() {
        for (preset, q, cap) in [(High, 23, 35000), (Medium, 28, 20000), (Low, 32, 12000)] {
            let args = video_args(&spec_with(Amf, preset.clone(), RateControl::Quality));
            assert_eq!(after(&args, "-vf"), "fps=60");
            assert_eq!(
                codec_part(&args),
                words(&format!(
                    "-c:v h264_amf -usage transcoding -quality balanced -rc qvbr \
                     -qvbr_quality_level {q} -b:v {cap}k -maxrate {cap}k -bufsize {}k -g 60 \
                     -bf 0 -header_spacing 60",
                    2 * cap
                )),
                "{preset:?}"
            );
        }
    }

    #[test]
    fn constant_mode_is_the_previous_constant_bitrate_command() {
        for (preset, b) in [(High, 35000), (Medium, 20000), (Low, 12000)] {
            let nvenc = video_args(&spec_with(Nvenc, preset.clone(), RateControl::Constant));
            assert_eq!(
                codec_part(&nvenc),
                words(&format!(
                    "-c:v h264_nvenc -preset p4 -tune hq -rc cbr -b:v {b}k -maxrate {b}k \
                     -bufsize {}k -g 60 -forced-idr 1",
                    2 * b
                ))
            );
            let amf = video_args(&spec_with(Amf, preset.clone(), RateControl::Constant));
            assert_eq!(
                codec_part(&amf),
                words(&format!(
                    "-c:v h264_amf -usage transcoding -quality balanced -rc cbr -b:v {b}k \
                     -maxrate {b}k -bufsize {}k -g 60 -bf 0 -header_spacing 60",
                    2 * b
                ))
            );
        }
    }

    #[test]
    fn qsv_and_cpu_keep_their_constant_bitrate_arguments_in_either_mode() {
        for preset in [High, Medium, Low] {
            for enc in [Qsv, Cpu] {
                let quality = video_args(&spec_with(enc.clone(), preset.clone(), RateControl::Quality));
                let constant = video_args(&spec_with(enc.clone(), preset.clone(), RateControl::Constant));
                assert_eq!(quality, constant, "{enc:?} {preset:?}");
            }
        }
        let qsv = video_args(&spec_with(Qsv, Medium, RateControl::Quality));
        assert_eq!(
            after(&qsv, "-vf"),
            "fps=60,hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12"
        );
        assert_eq!(
            codec_part(&qsv),
            words(
                "-c:v h264_qsv -preset medium -b:v 20000k -maxrate 20000k -bufsize 40000k \
                 -g 60 -forced_idr 1 -look_ahead 0"
            )
        );
        let cpu = video_args(&spec_with(Cpu, Medium, RateControl::Quality));
        assert_eq!(
            after(&cpu, "-vf"),
            "fps=60,hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=nv12"
        );
        assert_eq!(
            codec_part(&cpu),
            words("-c:v h264_mf -hw_encoding 0 -b:v 20000k -g 60")
        );
    }

    const CPU_CHAIN: &str =
        "hwdownload,format=bgra,scale=out_color_matrix=bt709:out_range=tv,format=nv12";

    #[test]
    fn each_input_path_has_its_filter_chain_and_keeps_the_codec_arguments() {
        let gpu_convert = "fps=60,vpp_amf=format=nv12:color_profile=bt709:out_color_range=studio";
        let qsv = "fps=60,hwmap=derive_device=qsv,format=qsv,vpp_qsv=format=nv12";
        for (encoder, path, filters) in [
            (Nvenc, InputPath::Direct, "fps=60".to_string()),
            (Nvenc, InputPath::Download, format!("fps=60,{CPU_CHAIN}")),
            (Amf, InputPath::Direct, "fps=60".to_string()),
            (Amf, InputPath::GpuConvert, gpu_convert.to_string()),
            (Amf, InputPath::Download, format!("fps=60,{CPU_CHAIN}")),
            (Qsv, InputPath::Direct, qsv.to_string()),
            (Qsv, InputPath::Download, format!("fps=60,{CPU_CHAIN}")),
            (Cpu, InputPath::Download, format!("fps=60,{CPU_CHAIN}")),
            // The CPU encoder always downloads, whatever path it is given.
            (Cpu, InputPath::Direct, format!("fps=60,{CPU_CHAIN}")),
        ] {
            let mut spec = spec_with(encoder.clone(), Medium, RateControl::Quality);
            spec.path = path;
            let args = video_args(&spec);
            assert_eq!(after(&args, "-vf"), filters, "{encoder:?} {path:?}");
            let mut direct = spec_with(encoder.clone(), Medium, RateControl::Quality);
            direct.path = InputPath::Direct;
            assert_eq!(codec_part(&args), codec_part(&video_args(&direct)), "{encoder:?} {path:?}");
            assert_eq!(video_filters(&encoder, path, 60), filters);
        }
    }

    #[test]
    fn the_amf_window_command_on_the_download_path() {
        let mut spec = video_spec(CaptureMode::Window, Amf, 1920, 1080);
        spec.path = InputPath::Download;
        let args = video_args(&spec).join(" ");
        assert!(
            args.contains(&format!(
                "-i gfxcapture=hwnd=197874:max_framerate=60:capture_cursor=0 -map 0:v:0 -fps_mode passthrough \
                 -vf fps=60,{CPU_CHAIN} -c:v h264_amf -usage transcoding -quality balanced -rc qvbr \
                 -qvbr_quality_level 28 -b:v 20000k -maxrate 20000k -bufsize 40000k -g 60 -bf 0 \
                 -header_spacing 60 -force_key_frames"
            )),
            "{args}"
        );
    }

    #[test]
    fn the_quality_cap_is_the_constant_bitrate_for_every_size_and_rate() {
        // A quality-mode clip may average at most what the constant-bitrate one did.
        for (w, h, fps) in [(1920, 1080, 60), (2560, 1440, 30), (3840, 2160, 60), (1280, 720, 60)] {
            for preset in [High, Medium, Low] {
                for enc in [Nvenc, Amf] {
                    let mut q = spec_with(enc.clone(), preset.clone(), RateControl::Quality);
                    let mut c = spec_with(enc.clone(), preset.clone(), RateControl::Constant);
                    for spec in [&mut q, &mut c] {
                        spec.mode = CaptureMode::Monitor;
                        spec.target = target(w, h);
                        spec.fps = fps;
                    }
                    let (q, c) = (video_args(&q), video_args(&c));
                    assert_eq!(after(&q, "-maxrate"), after(&c, "-b:v"), "{enc:?} {preset:?} {w}x{h}@{fps}");
                    assert_eq!(after(&q, "-bufsize"), after(&c, "-bufsize"));
                }
            }
        }
    }

    #[test]
    fn video_args_common_parts_for_every_mode_and_encoder() {
        for mode in [CaptureMode::Window, CaptureMode::Monitor] {
            for enc in [Nvenc, Amf, Qsv, Cpu] {
                let args = video_args(&video_spec(mode.clone(), enc, 1920, 1080));
                assert_eq!(after(&args, "-itsoffset"), "-1797000000");
                assert!(args.iter().any(|a| a == "-copyts"));
                assert_eq!(after(&args, "-segment_time"), "1");
                assert_eq!(after(&args, "-segment_start_number"), "1000");
                assert_eq!(after(&args, "-g"), "60");
                assert_eq!(all_after(&args, "-i").len(), 1, "exactly one input");
                assert!(!args
                    .iter()
                    .any(|a| a.contains("pipe") || a.starts_with("-c:a") || a == "-ac"));
                assert_eq!(after(&args, "-map"), "0:v:0");
            }
        }
    }

    #[test]
    fn video_args_gop_and_rates_follow_fps() {
        let mut spec = video_spec(CaptureMode::Window, Nvenc, 1920, 1080);
        spec.fps = 30;
        let args = video_args(&spec);
        assert_eq!(after(&args, "-g"), "30");
        assert_eq!(after(&args, "-vf"), "fps=30");
        assert_eq!(
            after(&args, "-i"),
            "gfxcapture=hwnd=197874:max_framerate=30:capture_cursor=0"
        );
        assert_eq!(after(&args, "-maxrate"), "12000k");
        spec.mode = CaptureMode::Monitor;
        assert_eq!(
            after(&video_args(&spec), "-i"),
            "ddagrab=output_idx=1:framerate=30:draw_mouse=0"
        );
    }

    #[test]
    fn window_size_is_added_only_when_capping() {
        let big = video_args(&video_spec(CaptureMode::Window, Nvenc, 3840, 2160));
        assert_eq!(
            after(&big, "-i"),
            "gfxcapture=hwnd=197874:max_framerate=60:capture_cursor=0:width=2560:height=1440:resize_mode=scale_aspect"
        );
        assert_eq!(after(&big, "-maxrate"), "35556k");
        let fhd = video_args(&video_spec(CaptureMode::Window, Nvenc, 1920, 1080));
        assert!(!after(&fhd, "-i").contains("width="));
    }

    #[test]
    fn monitor_mode_uses_ddagrab_at_native_size() {
        let args = video_args(&video_spec(CaptureMode::Monitor, Nvenc, 3840, 2160));
        assert_eq!(
            after(&args, "-i"),
            "ddagrab=output_idx=1:framerate=60:draw_mouse=0"
        );
        assert!(!args
            .iter()
            .any(|a| a.contains("gfxcapture") || a.contains("width=")));
        // 3840x2160 would ask for 80000 kbit/s; the bitrate is capped.
        assert_eq!(after(&args, "-b:v"), "0");
        assert_eq!(after(&args, "-maxrate"), "60000k");
        assert_eq!(after(&args, "-bufsize"), "120000k");
    }

    #[test]
    fn desktop_capture_draws_the_pointer_at_native_size() {
        let mut spec = video_spec(CaptureMode::Monitor, Nvenc, 2560, 1440);
        spec.pointer = true;
        spec.max_height = 720;
        let args = video_args(&spec);
        assert_eq!(after(&args, "-i"), "ddagrab=output_idx=1:framerate=60:draw_mouse=1");
        // Native size: the maximum height does not apply; the bitrate follows the screen.
        assert_eq!(after(&args, "-maxrate"), "35556k");
        // A game's window never shows the pointer.
        spec.mode = CaptureMode::Window;
        assert!(after(&video_args(&spec), "-i").contains("capture_cursor=0"));
    }

    #[test]
    fn mix_entries_outside_the_tracks_are_ignored() {
        let video = segs("v", 1, &[(1.0, 2.0)]);
        let audio = segs("a", 1, &[(0.9, 2.1)]);
        let l = labels(&["Game", "Microphone"]);
        let join = |mix: &[u32]| {
            let args = join_args(&video, &audio, Path::new("o.mp4"), &l, mix);
            after(&args, "-filter_complex").to_string()
        };
        assert_eq!(join(&[0, 2, 5]), "[1:a:1]anull[mix]");
        assert_eq!(join(&[0]), "[1:a:0]volume=0[mix]");
        assert_eq!(join(&[3, 9]), "[1:a:0]volume=0[mix]");
        assert!(join(&[1, 1, 2]).starts_with("[1:a:0][1:a:1]amix=inputs=2:"));

        let clip = Path::new("c.mp4");
        let remix = |mix: &[u32]| {
            let args = remix_args(clip, Path::new("o.mp4"), &l, mix);
            after(&args, "-filter_complex").to_string()
        };
        // Track 0 would be the old mix (`0:a:0`): never referenced.
        assert_eq!(remix(&[0]), "[0:a:1]volume=0[mix]");
        assert_eq!(remix(&[0, 2]), "[0:a:2]anull[mix]");
        assert_eq!(remix(&[3]), "[0:a:1]volume=0[mix]");
        for mix in [&[0][..], &[0, 1][..], &[0, 3][..], &[7][..]] {
            assert!(!remix(mix).contains("[0:a:0]"), "{mix:?}");
        }
    }

    // ---- audio_args ----

    #[test]
    fn audio_args_three_slots() {
        let spec = audio_spec(3);
        let args = audio_args(&spec);
        let expected: Vec<String> = [
            "-hide_banner",
            "-nostats",
            "-loglevel",
            "info",
            "-use_wallclock_as_timestamps",
            "1",
            "-itsoffset",
            "-1797000000",
            "-f",
            "f32le",
            "-ar",
            "48000",
            "-ac",
            "6",
            "-i",
            r"\\.\pipe\overworld-audio-1",
            "-filter_complex",
            "[0:a]aresample=async=1,asplit=3[s0][s1][s2];\
             [s0]pan=stereo|c0=c0|c1=c1[a0];\
             [s1]pan=stereo|c0=c2|c1=c3[a1];\
             [s2]pan=stereo|c0=c4|c1=c5[a2]",
            "-map",
            "[a0]",
            "-map",
            "[a1]",
            "-map",
            "[a2]",
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            "-copyts",
            "-f",
            "segment",
            "-segment_time",
            "1",
            "-segment_format",
            "mpegts",
            "-segment_format_options",
            "mpegts_copyts=1",
            "-segment_list_type",
            "csv",
            r"-segment_list",
            r"C:\buf dir\audio.csv",
            "-segment_start_number",
            "7",
            "-reset_timestamps",
            "0",
            r"C:\buf dir\a_%06d.ts",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(args, expected);
    }

    #[test]
    fn audio_args_one_slot_uses_aresample_only() {
        let args = audio_args(&audio_spec(1));
        assert_eq!(after(&args, "-ac"), "2");
        assert_eq!(
            after(&args, "-filter_complex"),
            "[0:a]aresample=async=1[a0]"
        );
        assert_eq!(all_after(&args, "-map"), ["[a0]"]);
    }

    #[test]
    fn audio_args_eight_slots_address_sixteen_channels() {
        let args = audio_args(&audio_spec(8));
        assert_eq!(after(&args, "-ac"), "16");
        assert!(after(&args, "-filter_complex").ends_with("[s7]pan=stereo|c0=c14|c1=c15[a7]"));
        assert_eq!(all_after(&args, "-map").len(), 8);
    }

    // ---- join_args ----

    #[test]
    fn join_two_tracks_full_command() {
        let video = segs("v", 101, &[(10.383333, 11.383333), (11.383333, 12.383333)]);
        let audio = segs(
            "a",
            100,
            &[(9.9, 10.903), (10.903, 11.906), (11.906, 12.909)],
        );
        let out = Path::new(r"D:\Clips\东方 Ori\ELDEN RING™ 2026-12-13 10-00-00.mp4.tmp");
        let args = join_args(
            &video,
            &audio,
            out,
            &labels(&["Game", "Microphone"]),
            &[1, 2],
        );
        let expected: Vec<String> = [
            "-hide_banner", "-v", "error", "-y", "-copyts",
            "-i", "concat:v_000101.ts|v_000102.ts",
            "-i", "concat:a_000100.ts|a_000101.ts|a_000102.ts",
            "-filter_complex",
            "[1:a:0][1:a:1]amix=inputs=2:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]",
            "-map", "0:v:0", "-map", "[mix]", "-map", "1:a:0", "-map", "1:a:1",
            "-c:v", "copy", "-c:a", "copy", "-c:a:0", "aac", "-b:a:0", "192k",
            "-metadata:s:a:0", "handler_name=Mix", "-disposition:a:0", "default",
            "-metadata:s:a:1", "handler_name=Game", "-disposition:a:1", "0",
            "-metadata:s:a:2", "handler_name=Microphone", "-disposition:a:2", "0",
            "-output_ts_offset", "-10.383333", "-to", "12.383333",
            "-movflags", "+faststart",
            r"D:\Clips\东方 Ori\ELDEN RING™ 2026-12-13 10-00-00.mp4.tmp",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(args, expected);
    }

    #[test]
    fn join_mix_of_one_uses_anull_and_none_uses_volume_zero() {
        let video = segs("v", 1, &[(1.0, 2.0)]);
        let audio = segs("a", 1, &[(0.9, 2.1)]);
        let l = labels(&["Game", "Microphone", "discord.exe"]);
        let one = join_args(&video, &audio, Path::new("o.mp4"), &l, &[3]);
        assert_eq!(after(&one, "-filter_complex"), "[1:a:2]anull[mix]");
        assert_eq!(
            all_after(&one, "-map"),
            ["0:v:0", "[mix]", "1:a:0", "1:a:1", "1:a:2"]
        );
        assert!(has_pair(
            &one,
            "-metadata:s:a:3",
            "handler_name=discord.exe"
        ));
        let none = join_args(&video, &audio, Path::new("o.mp4"), &l, &[]);
        assert_eq!(after(&none, "-filter_complex"), "[1:a:0]volume=0[mix]");
        let three = join_args(&video, &audio, Path::new("o.mp4"), &l, &[1, 3, 2]);
        assert!(after(&three, "-filter_complex").starts_with("[1:a:0][1:a:2][1:a:1]amix=inputs=3:"));
    }

    #[test]
    fn join_without_audio_is_video_only() {
        let video = segs("v", 5, &[(4.0, 5.0), (5.0, 6.0)]);
        let args = join_args(&video, &[], Path::new("o.mp4"), &labels(&["Game"]), &[1]);
        assert_eq!(all_after(&args, "-i"), ["concat:v_000005.ts|v_000006.ts"]);
        assert_eq!(all_after(&args, "-map"), ["0:v:0"]);
        assert!(!args
            .iter()
            .any(|a| a.contains(":a") || a == "-filter_complex" || a.contains("handler_name")));
        assert!(has_pair(&args, "-c:v", "copy"));
        assert!(has_pair(&args, "-output_ts_offset", "-4.000000"));
        assert!(has_pair(&args, "-to", "6.000000"));
    }

    // ---- remix_args ----

    #[test]
    fn remix_skips_the_old_mix() {
        let clip = Path::new(r"D:\Clips\Hades\Hades 2026-12-13 10-00-00.mp4");
        let out = Path::new(r"D:\Clips\Hades\Hades 2026-12-13 10-00-00.remix.tmp.mp4");
        let l = labels(&["Game", "Microphone", "discord.exe"]);
        let args = remix_args(clip, out, &l, &[1, 3]);
        let expected: Vec<String> = [
            "-hide_banner", "-v", "error", "-y", "-i", clip.to_str().unwrap(),
            "-filter_complex",
            "[0:a:1][0:a:3]amix=inputs=2:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]",
            "-map", "0:v:0", "-map", "[mix]", "-map", "0:a:1", "-map", "0:a:2", "-map", "0:a:3",
            "-c:v", "copy", "-c:a", "copy", "-c:a:0", "aac", "-b:a:0", "192k",
            "-metadata:s:a:0", "handler_name=Mix", "-disposition:a:0", "default",
            "-disposition:a:1", "0", "-disposition:a:2", "0", "-disposition:a:3", "0",
            "-movflags", "+faststart", out.to_str().unwrap(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(args, expected);
        for mix in [&[][..], &[1][..], &[2, 3][..], &[1, 2, 3][..]] {
            let args = remix_args(clip, out, &l, mix);
            assert!(!all_after(&args, "-map").contains(&"0:a:0"));
            assert!(!after(&args, "-filter_complex").contains("[0:a:0]"));
        }
        assert_eq!(
            after(&remix_args(clip, out, &l, &[]), "-filter_complex"),
            "[0:a:1]volume=0[mix]"
        );
        assert_eq!(
            after(&remix_args(clip, out, &l, &[2]), "-filter_complex"),
            "[0:a:2]anull[mix]"
        );
    }

    // ---- titles ----

    #[test]
    fn probe_titles_args_read_the_header() {
        let clip = Path::new(r"D:\Clips\东方\东方 2026-12-13 10-00-00.mp4");
        assert_eq!(
            probe_titles_args(clip),
            ["-hide_banner", "-i", clip.to_str().unwrap()]
        );
    }

    /// `ffmpeg -hide_banner -i <clip>` output in the format of research section 6.6, with the
    /// header and video stream around it and a second source track.
    const SAMPLE: &str = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'D:\\Clips\\Hades\\Hades 2026-12-13 10-00-00.mp4':\r
  Metadata:\r
    major_brand     : isom\r
    minor_version   : 512\r
    compatible_brands: isomiso2avc1mp41\r
    encoder         : Lavf62.3.100\r
  Duration: 00:00:10.00, start: 0.000000, bitrate: 20456 kb/s\r
  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt470bg/bt709/iec61966-2-1, progressive), 1920x1080, 20000 kb/s, 60 fps, 60 tbr, 90k tbn (default)\r
    Metadata:\r
      handler_name    : VideoHandler\r
      vendor_id       : [0][0][0][0]\r
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 90 kb/s (default)\r
    Metadata:\r
      handler_name    : Mix\r
      vendor_id       : [0][0][0][0]\r
  Stream #0:2[0x3](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 77 kb/s\r
    Metadata:\r
      handler_name    : Game\r
      vendor_id       : [0][0][0][0]\r
  Stream #0:3[0x4](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 64 kb/s\r
    Metadata:\r
      handler_name    : Microphone\r
      vendor_id       : [0][0][0][0]\r
At least one output file must be specified\r
";

    #[test]
    fn parse_track_titles_of_the_research_sample() {
        assert_eq!(parse_track_titles(SAMPLE), ["Game", "Microphone"]);
    }

    #[test]
    fn parse_track_titles_keeps_positions_and_unicode() {
        let text = "  Stream #0:0[0x1]: Video: h264\n    Metadata:\n      handler_name    : VideoHandler\n\
                    \x20 Stream #0:1[0x2](und): Audio: aac (default)\n    Metadata:\n      handler_name    : Mix\n\
                    \x20 Stream #0:2[0x3](und): Audio: aac\n\
                    \x20 Stream #0:3[0x4](und): Audio: aac\n    Metadata:\n      handler_name    : 东方 Ünïcødé\n";
        assert_eq!(parse_track_titles(text), ["", "东方 Ünïcødé"]);
        assert!(parse_track_titles("No such file or directory").is_empty());
    }

    #[test]
    fn clip_track_titles_only_come_from_an_overworld_clip() {
        assert_eq!(clip_track_titles(SAMPLE), ["Game", "Microphone"]);
        // A video-only clip, or a file from elsewhere (first audio track not the mix).
        assert!(clip_track_titles("  Stream #0:0[0x1]: Video: h264\n").is_empty());
        let foreign = SAMPLE.replace("handler_name    : Mix", "handler_name    : SoundHandler");
        assert!(clip_track_titles(&foreign).is_empty());
        // An Overworld mix whose source tracks carry no titles: none, as before.
        let untitled = "  Stream #0:1[0x2](und): Audio: aac (default)\n    Metadata:\n      handler_name    : Mix\n\
                        \x20 Stream #0:2[0x3](und): Audio: aac\n";
        assert!(clip_track_titles(untitled).is_empty());
        assert!(clip_track_titles("No such file or directory").is_empty());
    }

    // ---- thumbnail ----

    #[test]
    fn thumbnail_at_one_second_or_zero_for_short_clips() {
        let clip = Path::new(r"D:\Clips\a b.mp4");
        let jpg = Path::new(r"C:\thumbs\1.jpg");
        let expected = |ss: &str| -> Vec<String> {
            [
                "-hide_banner",
                "-v",
                "error",
                "-y",
                "-ss",
                ss,
                "-i",
                r"D:\Clips\a b.mp4",
                "-frames:v",
                "1",
                "-vf",
                "scale=480:-2",
                "-q:v",
                "3",
                r"C:\thumbs\1.jpg",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect()
        };
        assert_eq!(thumbnail_args(clip, jpg, 10_000), expected("1"));
        assert_eq!(thumbnail_args(clip, jpg, 1_000), expected("1"));
        assert_eq!(thumbnail_args(clip, jpg, 999), expected("0"));
    }

    // ---- optional: the bundled ffmpeg accepts the built arguments ----

    fn run_ffmpeg(args: &[String], cwd: &Path) -> std::process::Output {
        let exe = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe");
        std::process::Command::new(exe)
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap()
    }

    fn generate(dir: &Path, input: &[&str], codec: &[&str], list: &str, pattern: &str) {
        let mut args = strings(&["-hide_banner", "-v", "error"]);
        args.extend(strings(input));
        args.extend(strings(&["-t", "3"]));
        args.extend(strings(codec));
        args.push("-copyts".into());
        args.extend(segment_args(dir, list, pattern, 1));
        let out = run_ffmpeg(&args, dir);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg"]
    fn bundled_ffmpeg_joins_remixes_and_thumbnails() {
        use crate::recorder::buffer::parse_segment_list;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("buffer dir Ünï");
        std::fs::create_dir(&dir).unwrap();
        generate(
            &dir,
            &["-f", "lavfi", "-i", "testsrc=size=320x240:rate=30"],
            &[
                "-map",
                "0:v:0",
                "-c:v",
                "mpeg2video",
                "-g",
                "30",
                "-force_key_frames",
                "expr:gte(t,n_forced*1)",
            ],
            "video.csv",
            "v_%06d.ts",
        );
        generate(
            &dir,
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:sample_rate=48000",
                "-f",
                "lavfi",
                "-i",
                "sine=f=880:sample_rate=48000",
            ],
            &["-map", "0:a", "-map", "1:a", "-c:a", "aac", "-b:a", "160k"],
            "audio.csv",
            "a_%06d.ts",
        );
        let video = parse_segment_list(&std::fs::read_to_string(dir.join("video.csv")).unwrap());
        let audio = parse_segment_list(&std::fs::read_to_string(dir.join("audio.csv")).unwrap());
        assert!(video.len() >= 2 && !audio.is_empty(), "{video:?} {audio:?}");

        let l = labels(&["Game", "东方 Mic"]);
        let clip = tmp.path().join("东方 clip.mp4");
        let out = run_ffmpeg(&join_args(&video, &audio, &clip, &l, &[1, 2]), &dir);
        assert!(
            out.status.success(),
            "join: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let probe = run_ffmpeg(&probe_titles_args(&clip), &dir);
        assert_eq!(
            parse_track_titles(&String::from_utf8_lossy(&probe.stderr)),
            l
        );

        let remixed = tmp.path().join("remix.mp4");
        let out = run_ffmpeg(&remix_args(&clip, &remixed, &l, &[2]), &dir);
        assert!(
            out.status.success(),
            "remix: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let probe = run_ffmpeg(&probe_titles_args(&remixed), &dir);
        assert_eq!(
            parse_track_titles(&String::from_utf8_lossy(&probe.stderr)),
            l
        );

        let video_only = tmp.path().join("video only.mp4");
        let out = run_ffmpeg(&join_args(&video, &[], &video_only, &l, &[1]), &dir);
        assert!(
            out.status.success(),
            "video-only: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let jpg = tmp.path().join("thumb.jpg");
        let out = run_ffmpeg(&thumbnail_args(&clip, &jpg, 2000), &dir);
        assert!(
            out.status.success() && jpg.exists(),
            "thumb: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Encodes `secs` s of `source` (1920x1080 at 60 fps) with NVENC in `mode` through the
    /// real codec arguments, 1 s segments and the save join, checks that the clip decodes
    /// with every frame, and returns its size in bytes.
    fn nvenc_clip_size(dir: &Path, source: &str, mode: RateControl, secs: u32) -> u64 {
        use crate::recorder::buffer::parse_segment_list;
        std::fs::create_dir_all(dir).unwrap();
        let cap = bitrate_kbps(Medium, 1920, 1080, 60);
        let mut args = strings(&["-hide_banner", "-v", "error", "-f", "lavfi", "-i"]);
        args.push(source.to_string());
        args.extend(strings(&["-t", &secs.to_string(), "-map", "0:v:0", "-pix_fmt", "nv12"]));
        args.extend(codec_args(&Nvenc, 60, cap, quality_level(Medium), mode));
        args.extend(strings(&["-force_key_frames", "expr:gte(t,n_forced*1)", "-copyts"]));
        args.extend(segment_args(dir, "video.csv", "v_%06d.ts", 1));
        let out = run_ffmpeg(&args, dir);
        assert!(out.status.success(), "{mode:?}: {}", String::from_utf8_lossy(&out.stderr));
        let video = parse_segment_list(&std::fs::read_to_string(dir.join("video.csv")).unwrap());
        assert_eq!(video.len(), secs as usize, "{video:?}");
        let clip = dir.join("clip.mp4");
        let out = run_ffmpeg(&join_args(&video, &[], &clip, &[], &[]), dir);
        assert!(out.status.success(), "join: {}", String::from_utf8_lossy(&out.stderr));
        // Plays back: every frame decodes.
        let out = run_ffmpeg(
            &strings(&["-hide_banner", "-v", "error", "-i", clip.to_str().unwrap(), "-map", "0:v:0", "-f", "framecrc", "-"]),
            dir,
        );
        assert!(out.status.success(), "decode: {}", String::from_utf8_lossy(&out.stderr));
        let frames = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.starts_with('#'))
            .count();
        assert_eq!(frames, 60 * secs as usize, "{mode:?}");
        std::fs::metadata(&clip).unwrap().len()
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg with NVENC (about 1 s of GPU encoding)"]
    fn bundled_nvenc_quality_mode_joins_plays_and_is_no_larger_than_constant_bitrate() {
        let tmp = tempfile::tempdir().unwrap();
        let calm = "testsrc2=size=1920x1080:rate=60";
        let busy = "testsrc2=size=1920x1080:rate=60,noise=alls=30:allf=t";
        const SECS: u32 = 4;
        let size = |name: &str, source: &str| {
            let quality = nvenc_clip_size(&tmp.path().join(name).join("q"), source, RateControl::Quality, SECS);
            let constant = nvenc_clip_size(&tmp.path().join(name).join("c"), source, RateControl::Constant, SECS);
            println!(
                "{name}: quality {quality} bytes, constant {constant} bytes ({:+.1} %)",
                (quality as f64 / constant as f64 - 1.0) * 100.0
            );
            (quality as f64, constant as f64)
        };
        // Easy content: much smaller (measured -37 %).
        let (quality, constant) = size("calm", calm);
        assert!(quality < constant * 0.9, "calm: {quality} vs {constant}");
        // Noise saturates both at the cap: about the same size (measured +0.7 to +0.8 %;
        // NVENC overshoots its target by the same amount in both modes on this content).
        let (quality, constant) = size("busy", busy);
        assert!(quality <= constant * 1.02, "busy: {quality} vs {constant}");
    }
}
