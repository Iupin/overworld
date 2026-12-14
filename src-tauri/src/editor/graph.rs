//! The export command: a pure function from a validated edit, the clip's facts and the
//! encoder choice to the complete ffmpeg argument list and filter graph.
//!
//! Pipeline (one input, one filter graph, re-encoded so every cut is frame-accurate). The
//! input is opened 3 s before the first kept frame when that is past the start (`-ss` before
//! `-i`, on the frame grid: ffmpeg decodes from the key frame before it and drops the frames
//! up to it exactly), and the graph's frame numbers and audio times count from there:
//! - video: `fps=F` (a constant frame grid, so a cut picks whole frames and the zoom's
//!   input time is exact), then per segment `trim` by frame number (`start_pts`/`end_pts`
//!   in the 1/F time base), the zoom (only where it zooms in), `settb=1/(1000F)` and
//!   `setpts=PTS/speed` (fine enough that the speed's timestamps are exact); `concat`; the
//!   same time base again; `fps=F:round=up` (speed changes thin out or repeat frames:
//!   output frame k shows source frame floor(k*speed)), `format=nv12`;
//! - audio: per included track `aresample=async=1:first_pts=0` (the track starts at clip
//!   time 0, gaps filled), per segment `atrim` on the same frame-snapped bounds,
//!   `asetpts=PTS-STARTPTS`, an `atempo` chain (pitch kept) and `apad`+`atrim` to the
//!   segment's exact video length; `concat`; the track's gain; the Mix from the included
//!   tracks with the recorder's recipe (`amix normalize=0` and `alimiter`, a single track
//!   copied with `anull`).
//!
//! The zoom is `zoompan` with one output frame per input frame, in SOURCE time: after
//! `trim` the segment's timestamps are reset (`setpts=PTS-STARTPTS`, see below), so
//! zoompan's input time `it` is source time minus the segment's first frame time `s0`, on
//! the source frame grid whatever the speed; the keyframes (source time) become
//! piecewise-linear expressions of `it` with their times shifted by `s0`. The speed is
//! applied after it. The reset matters: zoompan numbers its output
//! frames from 0 but passes its input's end time on, and the two must agree for `concat`
//! to see the right segment length (measured: without it a zoomed segment came out longer).

use std::path::Path;

use super::model::{zoom_at, EditProject, EditSegment, ZoomKeyframe, MIN_SCALE};
use super::probe::{Fps, MediaFacts};
use crate::encoder::RateControl;
use crate::recorder::command::{bitrate_kbps, codec_args, quality_level, MAX_BITRATE_KBPS};
use crate::types::{BitratePreset, VideoEncoder};

/// The encoder the export uses: the recorder's, in its rate-control mode, at the user's
/// quality setting.
#[derive(Debug, Clone, PartialEq)]
pub struct EncoderChoice {
    pub encoder: VideoEncoder,
    pub rate_control: RateControl,
    pub bitrate: BitratePreset,
}

/// One included track of the result, in output order (after the Mix).
#[derive(Debug, Clone, PartialEq)]
pub struct OutputTrack {
    /// The source track's index in the original clip.
    pub source_index: u32,
    pub label: String,
}

/// A complete export command.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportCommand {
    /// The filter graph, written to the file the arguments name.
    pub graph: String,
    /// ffmpeg arguments, without the program.
    pub args: Vec<String>,
    /// Length of the result in seconds, after snapping cuts to whole source frames.
    pub expected_s: f64,
    /// Where the input is opened (source seconds; 0 when it is read from the start).
    pub seek_s: f64,
    /// The longest stretch of source (seconds) decoded while the output cannot advance: up
    /// to the first cut from where the input is opened, or a gap between cuts.
    pub decode_ahead_s: f64,
    /// Width and height of the result (the source's, rounded down to even numbers).
    pub size: (u32, u32),
    pub tracks: Vec<OutputTrack>,
}

/// A segment's cut on the source's frame grid: frames `first..end` (end exclusive).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cut {
    first: i64,
    end: i64,
    speed: f64,
}

/// How far before the first kept frame the input is opened (when that is past the start):
/// the decoder starts at the key frame before it and the input seek drops the frames up to
/// it exactly, so the cuts, a few seconds on, are far from both.
const SEEK_MARGIN_S: f64 = 3.0;

/// The frame where the input is opened: [`SEEK_MARGIN_S`] before the first kept frame, or
/// 0. On the frame grid, so the graph's frame numbers only shift by it.
fn seek_frame(cuts: &[Cut], fps: Fps) -> i64 {
    let first = cuts.iter().map(|c| c.first).min().unwrap_or(0);
    (first - (SEEK_MARGIN_S * fps.as_f64()).round() as i64).max(0)
}

/// The longest source stretch (seconds) decoded with no output: from `seek` to the first
/// segment's start, then each segment's start beyond everything kept before it.
fn decode_ahead(cuts: &[Cut], seek: i64, fps: Fps) -> f64 {
    let mut reached = seek;
    let mut longest = 0;
    for c in cuts {
        longest = longest.max(c.first - reached);
        reached = reached.max(c.end);
    }
    longest as f64 / fps.as_f64()
}

/// Snaps a segment to whole frames: the frames whose start lies in `start..end`, at least
/// one.
fn cut(s: &EditSegment, fps: Fps) -> Cut {
    let f = fps.as_f64();
    let first = (s.start * f).round() as i64;
    let end = ((s.end * f).round() as i64).max(first + 1);
    Cut {
        first,
        end,
        speed: s.speed,
    }
}

/// Length of the result of `segments` after snapping to whole frames of `fps`.
pub fn snapped_length(segments: &[EditSegment], fps: Fps) -> f64 {
    let f = fps.as_f64();
    segments
        .iter()
        .map(|s| {
            let c = cut(s, fps);
            (c.end - c.first) as f64 / f / c.speed
        })
        .sum()
}

/// Builds the export of the validated `project` of `clip` into `out`; the arguments read
/// the graph from `graph_file` (written by the caller), which keeps long graphs off the
/// command line.
pub fn build(
    project: &EditProject,
    facts: &MediaFacts,
    encoder: &EncoderChoice,
    clip: &Path,
    graph_file: &Path,
    out: &Path,
) -> ExportCommand {
    let fps = facts.fps;
    let f = fps.as_f64();
    let (w, h) = (facts.width & !1, facts.height & !1);
    let cuts: Vec<Cut> = project.segments.iter().map(|s| cut(s, fps)).collect();
    let n = cuts.len();
    // The input is opened at frame `seek` (an input seek: timestamps then start there), so
    // the graph counts frames and audio time from it. The zoom stays in source time: its
    // `it` counts from each segment's own first frame.
    let seek = seek_frame(&cuts, fps);
    let tracks: Vec<(usize, OutputTrack, f64)> = project
        .audio
        .iter()
        .filter(|a| a.included)
        .filter_map(|a| {
            let t = facts.tracks.iter().find(|t| t.index == a.index)?;
            Some((
                t.stream,
                OutputTrack {
                    source_index: a.index,
                    label: t.label.clone(),
                },
                a.gain_db,
            ))
        })
        .collect();

    let mut chains: Vec<String> = Vec::new();

    // Video source: a constant frame grid (and even size), split per segment.
    let tb = format!("{}/{}", fps.den, u64::from(fps.num) * 1000);
    let mut base = format!("[0:v:0]fps={}", fps.arg());
    if (w, h) != (facts.width, facts.height) {
        base.push_str(&format!(",crop={w}:{h}:0:0"));
    }
    chains.push(split(&base, "split", "v", n));
    for (i, c) in cuts.iter().enumerate() {
        // After `fps`, timestamps count frames exactly (time base 1/F): cut by frame number.
        let mut chain = format!("[v{i}]trim=");
        if c.first - seek > 0 {
            chain.push_str(&format!("start_pts={}:", c.first - seek));
        }
        chain.push_str(&format!("end_pts={}", c.end - seek));
        let (s0, s1) = (c.first as f64 / f, c.end as f64 / f);
        // Timestamps from 0 (zoompan numbers its output frames from 0 but passes its
        // input's end time on: the two must agree for `concat` to see the right length),
        // then a time base 1000x finer than a frame, where `PTS/speed` is exact or nearly.
        chain.push_str(",setpts=PTS-STARTPTS");
        if let Some(zoom) = zoompan(&project.zoom, s0, s1, w, h, fps) {
            chain.push(',');
            chain.push_str(&zoom);
        }
        chain.push_str(&format!(",settb={tb},setpts=PTS/{}[sv{i}]", num(c.speed)));
        chains.push(chain);
    }

    // Audio: each included track, cut like the video.
    for (k, (stream, _, _)) in tracks.iter().enumerate() {
        let base = format!("[0:a:{stream}]aresample=async=1:first_pts=0");
        chains.push(split(&base, "asplit", &format!("a{k}_"), n));
        for (i, c) in cuts.iter().enumerate() {
            let mut chain = format!(
                "[a{k}_{i}]atrim=start={}:end={},asetpts=PTS-STARTPTS",
                num((c.first - seek) as f64 / f),
                num((c.end - seek) as f64 / f)
            );
            for factor in atempo_chain(c.speed) {
                chain.push_str(&format!(",atempo={}", num(factor)));
            }
            // Exactly as long as the segment's video (atempo can end a little short).
            let len = num((c.end - c.first) as f64 / f / c.speed);
            chain.push_str(&format!(",apad=whole_dur={len},atrim=end={len}[sa{i}_{k}]"));
            chains.push(chain);
        }
    }

    // Concatenation, constant frame rate again, encoder pixel format.
    let mut concat = String::new();
    for i in 0..n {
        concat.push_str(&format!("[sv{i}]"));
        for k in 0..tracks.len() {
            concat.push_str(&format!("[sa{i}_{k}]"));
        }
    }
    concat.push_str(&format!("concat=n={n}:v=1:a={}[vc]", tracks.len()));
    for k in 0..tracks.len() {
        concat.push_str(&format!("[c{k}]"));
    }
    chains.push(concat);
    // `round=up`: output frame k shows the segment's source frame floor(k * speed), the
    // frame on screen at that moment (measured exact for 0.25..4, also 1.5, 0.3, 3.7).
    // concat with audio hands video on in microseconds: back to the exact time base first,
    // or a frame 1 us late lands a slot late (measured: a cut's second frame went missing).
    chains.push(format!("[vc]settb={tb},fps={}:round=up,format=nv12[vout]", fps.arg()));

    // Gains, the separate tracks and the Mix.
    if !tracks.is_empty() {
        for (k, (_, _, gain)) in tracks.iter().enumerate() {
            let volume = if *gain == 0.0 {
                String::new()
            } else {
                format!("volume={}dB,", num(*gain))
            };
            chains.push(format!("[c{k}]{volume}asplit=2[m{k}][t{k}]"));
        }
        let pads: String = (0..tracks.len()).map(|k| format!("[m{k}]")).collect();
        chains.push(if tracks.len() == 1 {
            format!("{pads}anull[mix]")
        } else {
            format!(
                "{pads}amix=inputs={}:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]",
                tracks.len()
            )
        });
    }
    let graph = chains.join(";\n");

    let mut args = strings(&[
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-y",
        "-progress",
        "pipe:1",
        "-nostats",
        "-stats_period",
        "0.2",
    ]);
    let seek_s = seek as f64 / f;
    if seek > 0 {
        args.push("-ss".into());
        args.push(num(seek_s));
    }
    args.push("-i".into());
    args.push(path_arg(clip));
    args.push("-/filter_complex".into());
    args.push(path_arg(graph_file));
    args.extend(strings(&["-map", "[vout]"]));
    let gop_fps = fps.rounded();
    let cap = bitrate_kbps(encoder.bitrate.clone(), w, h, gop_fps).min(MAX_BITRATE_KBPS);
    args.extend(codec_args(
        &encoder.encoder,
        gop_fps,
        cap,
        quality_level(encoder.bitrate.clone()),
        encoder.rate_control,
    ));
    if !tracks.is_empty() {
        args.extend(strings(&["-map", "[mix]"]));
        for k in 0..tracks.len() {
            args.push("-map".into());
            args.push(format!("[t{k}]"));
        }
        args.extend(strings(&[
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            "-b:a:0",
            "192k",
            "-metadata:s:a:0",
            "handler_name=Mix",
            "-disposition:a:0",
            "default",
        ]));
        for (k, (_, track, _)) in tracks.iter().enumerate() {
            args.push(format!("-metadata:s:a:{}", k + 1));
            args.push(format!("handler_name={}", track.label));
            args.push(format!("-disposition:a:{}", k + 1));
            args.push("0".into());
        }
    }
    args.extend(strings(&[
        "-max_muxing_queue_size",
        "4096",
        "-movflags",
        "+faststart",
    ]));
    args.push(path_arg(out));

    ExportCommand {
        graph,
        args,
        expected_s: snapped_length(&project.segments, fps),
        seek_s,
        decode_ahead_s: decode_ahead(&cuts, seek, fps),
        size: (w, h),
        tracks: tracks.into_iter().map(|(_, t, _)| t).collect(),
    }
}

/// `<base>,split=n[<p>0][<p>1]...`, or `<base>[<p>0]` for one output.
fn split(base: &str, filter: &str, prefix: &str, n: usize) -> String {
    let outs: String = (0..n).map(|i| format!("[{prefix}{i}]")).collect();
    if n == 1 {
        format!("{base}{outs}")
    } else {
        format!("{base},{filter}={n}{outs}")
    }
}

/// `atempo` factors whose product is `speed`, each within 0.5..=2 (none for 1x).
pub fn atempo_chain(speed: f64) -> Vec<f64> {
    let mut rest = speed;
    let mut factors = Vec::new();
    while rest > 2.0 + 1e-9 {
        factors.push(2.0);
        rest /= 2.0;
    }
    while rest < 0.5 - 1e-9 {
        factors.push(0.5);
        rest /= 0.5;
    }
    if (rest - 1.0).abs() > 1e-9 {
        factors.push(rest);
    }
    factors
}

/// The zoom of the source range `s0..s1` as a `zoompan` filter (on the frame scaled up 2x
/// first: zoompan crops on whole pixels of its input, aligned to the chroma grid, so a slow
/// zoom or pan would step and wobble; on twice the resolution the steps are half
/// as large in output pixels: measured smooth, no repeated frames and an even step size),
/// or `None` when it does not zoom in anywhere in that range (no cost for unzoomed
/// segments).
fn zoompan(keys: &[ZoomKeyframe], s0: f64, s1: f64, w: u32, h: u32, fps: Fps) -> Option<String> {
    if keys.is_empty() {
        return None;
    }
    // The keyframes that shape s0..s1: from the last at or before s0 to the first at or
    // after s1. The scale's maximum over the range is at one of them or at an end.
    let lo = keys.iter().rposition(|k| k.t <= s0).unwrap_or(0);
    let hi = keys
        .iter()
        .position(|k| k.t >= s1)
        .unwrap_or(keys.len() - 1)
        .max(lo);
    let used = &keys[lo..=hi];
    let zooms = used
        .iter()
        .filter(|k| k.t > s0 && k.t < s1)
        .map(|k| k.scale)
        .chain([zoom_at(keys, s0).scale, zoom_at(keys, s1).scale]);
    if zooms.fold(MIN_SCALE, f64::max) <= MIN_SCALE + 1e-9 {
        return None;
    }
    // zoompan's `it` counts from the segment's first frame, at source time `s0`.
    let curve = |value: fn(&ZoomKeyframe) -> f64| {
        piecewise(&used.iter().map(|k| (k.t - s0, value(k))).collect::<Vec<_>>())
    };
    let z = curve(|k| k.scale);
    let x = format!("max(0,min(iw-iw/zoom,({})*iw-iw/zoom/2))", curve(|k| k.cx));
    let y = format!("max(0,min(ih-ih/zoom,({})*ih-ih/zoom/2))", curve(|k| k.cy));
    Some(format!(
        "scale=iw*2:ih*2:flags=bicubic,zoompan=z='{z}':x='{x}':y='{y}':d=1:s={w}x{h}:fps={}",
        fps.arg()
    ))
}

/// A piecewise-linear function of `it` through `points` (sorted by time): the first value
/// before the first point, the last after the last, linear in between; of two points at the
/// same time the later applies from that time (as `model::zoom_at`).
fn piecewise(points: &[(f64, f64)]) -> String {
    let Some(&(_, v_last)) = points.last() else {
        return "1".into();
    };
    let mut expr = num(v_last);
    for pair in points.windows(2).rev() {
        let ((t0, v0), (t1, v1)) = (pair[0], pair[1]);
        if t1 - t0 < 1e-9 {
            continue;
        }
        let piece = if (v1 - v0).abs() < 1e-12 {
            num(v0)
        } else {
            let since = if t0 < 0.0 {
                format!("it+{}", num(-t0))
            } else {
                format!("it-{}", num(t0))
            };
            format!("{}+({})*({since})/{}", num(v0), num(v1 - v0), num(t1 - t0))
        };
        expr = format!("if(lt(it,{}),{piece},{expr})", num(t1));
    }
    let (t0, v0) = points[0];
    if points.len() > 1 {
        expr = format!("if(lt(it,{}),{},{expr})", num(t0), num(v0));
    }
    expr
}

/// A number with up to 6 decimals and no trailing zeros.
fn num(x: f64) -> String {
    let s = format!("{x:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".into()
    } else {
        s.to_string()
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::model::tests::{key, project, seg, track};
    use crate::editor::probe::SourceTrack;

    fn facts(w: u32, h: u32) -> MediaFacts {
        MediaFacts {
            duration_s: 30.0,
            width: w,
            height: h,
            fps: Fps { num: 60, den: 1 },
            tracks: vec![
                SourceTrack { index: 1, stream: 1, label: "Game".into() },
                SourceTrack { index: 2, stream: 2, label: "Microphone".into() },
                SourceTrack { index: 3, stream: 3, label: "Voice chat".into() },
            ],
        }
    }

    fn nvenc() -> EncoderChoice {
        EncoderChoice {
            encoder: VideoEncoder::Nvenc,
            rate_control: RateControl::Quality,
            bitrate: BitratePreset::Medium,
        }
    }

    fn build_for(p: &EditProject, f: &MediaFacts) -> ExportCommand {
        build(
            p,
            f,
            &nvenc(),
            Path::new(r"C:\Clips\Game\a.mp4"),
            Path::new(r"C:\Data\editor-cache\export.txt"),
            Path::new(r"C:\Clips\Game\.overworld-edit-1-0.tmp.mp4"),
        )
    }

    fn representative() -> EditProject {
        let mut p = project(vec![seg(0.0, 2.0, 1.0), seg(3.0, 5.0, 2.0)]);
        p.audio = vec![track(1, true, 0.0), track(2, true, -6.0), track(3, false, 0.0)];
        p
    }

    #[test]
    fn representative_graph_is_exactly_this() {
        let cmd = build_for(&representative(), &facts(1920, 1080));
        let expected = [
            "[0:v:0]fps=60,split=2[v0][v1]",
            "[v0]trim=end_pts=120,setpts=PTS-STARTPTS,settb=1/60000,setpts=PTS/1[sv0]",
            "[v1]trim=start_pts=180:end_pts=300,setpts=PTS-STARTPTS,settb=1/60000,setpts=PTS/2[sv1]",
            "[0:a:1]aresample=async=1:first_pts=0,asplit=2[a0_0][a0_1]",
            "[a0_0]atrim=start=0:end=2,asetpts=PTS-STARTPTS,apad=whole_dur=2,atrim=end=2[sa0_0]",
            "[a0_1]atrim=start=3:end=5,asetpts=PTS-STARTPTS,atempo=2,apad=whole_dur=1,atrim=end=1[sa1_0]",
            "[0:a:2]aresample=async=1:first_pts=0,asplit=2[a1_0][a1_1]",
            "[a1_0]atrim=start=0:end=2,asetpts=PTS-STARTPTS,apad=whole_dur=2,atrim=end=2[sa0_1]",
            "[a1_1]atrim=start=3:end=5,asetpts=PTS-STARTPTS,atempo=2,apad=whole_dur=1,atrim=end=1[sa1_1]",
            "[sv0][sa0_0][sa0_1][sv1][sa1_0][sa1_1]concat=n=2:v=1:a=2[vc][c0][c1]",
            "[vc]settb=1/60000,fps=60:round=up,format=nv12[vout]",
            "[c0]asplit=2[m0][t0]",
            "[c1]volume=-6dB,asplit=2[m1][t1]",
            "[m0][m1]amix=inputs=2:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1[mix]",
        ]
        .join(";\n");
        assert_eq!(cmd.graph, expected);
        assert_eq!(cmd.expected_s, 3.0);
        assert_eq!(cmd.size, (1920, 1080));
        assert_eq!(
            cmd.tracks,
            vec![
                OutputTrack { source_index: 1, label: "Game".into() },
                OutputTrack { source_index: 2, label: "Microphone".into() },
            ]
        );
    }

    #[test]
    fn arguments_map_video_mix_then_tracks_with_titles() {
        let cmd = build_for(&representative(), &facts(1920, 1080));
        let a = cmd.args.join(" ");
        assert!(a.starts_with(
            "-hide_banner -nostdin -loglevel error -y -progress pipe:1 -nostats -stats_period 0.2 \
             -i C:\\Clips\\Game\\a.mp4 -/filter_complex C:\\Data\\editor-cache\\export.txt -map [vout] \
             -c:v h264_nvenc -preset p4 -tune hq -rc vbr -cq 28 -b:v 0 -maxrate 20000k -bufsize 40000k \
             -g 60 -forced-idr 1 -map [mix] -map [t0] -map [t1] -c:a aac -b:a 160k -b:a:0 192k \
             -metadata:s:a:0 handler_name=Mix -disposition:a:0 default"
        ), "{a}");
        assert!(a.contains(
            "-metadata:s:a:1 handler_name=Game -disposition:a:1 0 \
             -metadata:s:a:2 handler_name=Microphone -disposition:a:2 0"
        ));
        assert!(a.ends_with("-movflags +faststart C:\\Clips\\Game\\.overworld-edit-1-0.tmp.mp4"));
        // The omitted track is nowhere.
        assert!(!cmd.graph.contains("0:a:3") && !a.contains("Voice chat"));
    }

    #[test]
    fn the_cpu_encoder_and_quality_presets_follow_the_choice() {
        let enc = EncoderChoice {
            encoder: VideoEncoder::Cpu,
            rate_control: RateControl::Constant,
            bitrate: BitratePreset::High,
        };
        let cmd = build(
            &representative(),
            &facts(1280, 720),
            &enc,
            Path::new("a.mp4"),
            Path::new("g.txt"),
            Path::new("o.mp4"),
        );
        let a = cmd.args.join(" ");
        // High at 1280x720@60: 35000 * 0.444 = 15556k.
        assert!(a.contains("-c:v h264_mf -hw_encoding 0 -b:v 15556k -g 60"), "{a}");
    }

    #[test]
    fn one_track_mix_is_a_copy_and_no_tracks_is_video_only() {
        let mut p = representative();
        p.audio = vec![track(1, false, 0.0), track(2, true, 6.0), track(3, false, 0.0)];
        let cmd = build_for(&p, &facts(1920, 1080));
        assert!(cmd.graph.ends_with("[c0]volume=6dB,asplit=2[m0][t0];\n[m0]anull[mix]"));
        assert!(cmd.graph.contains("[0:a:2]aresample"));
        assert!(cmd.args.join(" ").contains("handler_name=Microphone"));

        p.audio = vec![track(1, false, 0.0), track(2, false, 0.0), track(3, false, 0.0)];
        let cmd = build_for(&p, &facts(1920, 1080));
        assert!(cmd.graph.contains("concat=n=2:v=1:a=0[vc]"));
        assert!(!cmd.graph.contains("0:a:"));
        assert!(!cmd.args.iter().any(|a| a == "[mix]" || a == "-c:a"));
        assert!(cmd.tracks.is_empty());
    }

    #[test]
    fn a_single_segment_needs_no_split() {
        let mut p = project(vec![seg(1.0, 4.0, 0.25)]);
        p.audio = vec![track(1, true, 0.0)];
        let mut f = facts(1920, 1080);
        f.tracks.truncate(1);
        let cmd = build_for(&p, &f);
        assert!(cmd.graph.starts_with(
            "[0:v:0]fps=60[v0];\n[v0]trim=start_pts=60:end_pts=240,setpts=PTS-STARTPTS,settb=1/60000,setpts=PTS/0.25[sv0]"
        ), "{}", cmd.graph);
        assert!(cmd.graph.contains(
            "[0:a:1]aresample=async=1:first_pts=0[a0_0];\n[a0_0]atrim=start=1:end=4,asetpts=PTS-STARTPTS,atempo=0.5,atempo=0.5,apad=whole_dur=12,atrim=end=12[sa0_0]"
        ));
        assert_eq!(cmd.expected_s, 12.0);
    }

    #[test]
    fn a_late_first_cut_seeks_the_input_and_shifts_the_cut_times() {
        // First kept frame 1200 (20 s): the input starts 3 s (180 frames) before it, and the
        // graph's frame numbers and audio times count from there.
        let mut p = project(vec![seg(20.0, 25.0, 1.0), seg(100.0, 110.0, 2.0)]);
        p.audio = vec![track(1, true, 0.0)];
        let mut f = facts(1920, 1080);
        f.duration_s = 300.0;
        f.tracks.truncate(1);
        let cmd = build_for(&p, &f);
        let a = cmd.args.join(" ");
        assert!(a.contains("-stats_period 0.2 -ss 17 -i C:\\Clips\\Game\\a.mp4 "), "{a}");
        assert!(cmd.graph.contains("[v0]trim=start_pts=180:end_pts=480,setpts=PTS-STARTPTS"), "{}", cmd.graph);
        assert!(cmd.graph.contains("[v1]trim=start_pts=4980:end_pts=5580,"));
        assert!(cmd.graph.contains("[a0_0]atrim=start=3:end=8,"));
        assert!(cmd.graph.contains("[a0_1]atrim=start=83:end=93,"));
        assert_eq!(cmd.seek_s, 17.0);
        // The length is the cuts', not changed by the seek.
        assert_eq!(cmd.expected_s, 10.0);
        // Before output can advance: 3 s up to the first cut, then the 75 s gap.
        assert_eq!(cmd.decode_ahead_s, 75.0);
    }

    #[test]
    fn a_seek_keeps_the_zoom_in_source_time() {
        let mut p = project(vec![seg(20.0, 22.0, 1.0)]);
        p.audio = vec![];
        p.zoom = vec![key(21.0, 2.0, 0.5, 0.5), key(23.0, 1.0, 0.5, 0.5)];
        let mut f = facts(1920, 1080);
        f.duration_s = 60.0;
        f.tracks.clear();
        let cmd = build_for(&p, &f);
        assert_eq!(cmd.seek_s, 17.0);
        // `it` counts from the segment's first frame (source 20 s), as without a seek.
        assert!(cmd.graph.contains("zoompan=z='if(lt(it,1),2,if(lt(it,3),2+(-1)*(it-1)/2,1))'"), "{}", cmd.graph);
    }

    #[test]
    fn an_early_first_cut_needs_no_seek() {
        // Within 3 s of the start: decoded from the start as before.
        let cmd = build_for(&project(vec![seg(2.5, 4.0, 1.0)]), &facts(1920, 1080));
        assert!(!cmd.args.iter().any(|a| a == "-ss"));
        assert!(cmd.graph.contains("trim=start_pts=150:end_pts=240"));
        assert_eq!(cmd.seek_s, 0.0);
        assert_eq!(cmd.decode_ahead_s, 2.5);
        // An NTSC rate: the seek lands exactly on a frame (in microseconds).
        let mut f = facts(1920, 1080);
        f.fps = Fps { num: 30000, den: 1001 };
        f.duration_s = 60.0;
        let cmd = build_for(&project(vec![seg(10.01, 12.0, 1.0)]), &f);
        // First frame round(10.01 * 29.97) = 300, seek 300 - 90 = 210 frames = 7.007 s.
        assert!(cmd.args.join(" ").contains("-ss 7.007 -i"), "{:?}", cmd.args);
        assert!(cmd.graph.contains("trim=start_pts=90:"), "{}", cmd.graph);
    }

    #[test]
    fn atempo_chains_stay_within_half_and_double() {
        assert_eq!(atempo_chain(1.0), Vec::<f64>::new());
        assert_eq!(atempo_chain(0.25), vec![0.5, 0.5]);
        assert_eq!(atempo_chain(0.5), vec![0.5]);
        assert_eq!(atempo_chain(0.3), vec![0.5, 0.6]);
        assert_eq!(atempo_chain(2.0), vec![2.0]);
        assert_eq!(atempo_chain(3.0), vec![2.0, 1.5]);
        assert_eq!(atempo_chain(4.0), vec![2.0, 2.0]);
        for s in [0.25, 0.3, 0.7, 1.3, 2.5, 3.9, 4.0] {
            let c = atempo_chain(s);
            assert!(c.iter().all(|f| (0.5..=2.0).contains(f)), "{s}: {c:?}");
            assert!((c.iter().product::<f64>() - s).abs() < 1e-12, "{s}");
        }
    }

    #[test]
    fn cuts_snap_to_whole_frames() {
        // 1.004 s and 2.009 s at 60 fps: frames 60..121 (1.0 s to 2.0167 s).
        let p = project(vec![seg(1.004, 2.009, 1.0)]);
        let cmd = build_for(&p, &facts(1920, 1080));
        assert!(cmd.graph.contains("trim=start_pts=60:end_pts=121"));
        assert!(cmd.graph.contains("atrim=start=1:end=2.016667"));
        assert!((cmd.expected_s - 61.0 / 60.0).abs() < 1e-12);
        // NTSC rate.
        let mut f = facts(1920, 1080);
        f.fps = Fps { num: 30000, den: 1001 };
        let cmd = build_for(&project(vec![seg(0.0, 1.001, 1.0)]), &f);
        assert!(cmd.graph.starts_with("[0:v:0]fps=30000/1001"));
        assert!((cmd.expected_s - 1.001).abs() < 1e-9);
    }

    #[test]
    fn odd_sizes_are_cropped_to_even() {
        let cmd = build_for(&representative(), &facts(1281, 721));
        assert!(cmd.graph.starts_with("[0:v:0]fps=60,crop=1280:720:0:0,split=2"));
        assert_eq!(cmd.size, (1280, 720));
    }

    #[test]
    fn no_zoom_costs_nothing() {
        let mut p = representative();
        assert!(!build_for(&p, &facts(1920, 1080)).graph.contains("zoompan"));
        p.zoom = vec![key(1.0, 1.0, 0.3, 0.3), key(4.0, 1.0, 0.6, 0.6)];
        assert!(!build_for(&p, &facts(1920, 1080)).graph.contains("zoompan"));
    }

    #[test]
    fn a_static_zoom_is_constant_expressions() {
        let mut p = project(vec![seg(0.0, 2.0, 1.0)]);
        p.audio = vec![];
        p.zoom = vec![key(0.0, 2.0, 0.5, 0.5)];
        let mut f = facts(1920, 1080);
        f.tracks.clear();
        let g = build_for(&p, &f).graph;
        assert!(g.contains(
            "[v0]trim=end_pts=120,setpts=PTS-STARTPTS,scale=iw*2:ih*2:flags=bicubic,zoompan=z='2':x='max(0,min(iw-iw/zoom,(0.5)*iw-iw/zoom/2))':\
             y='max(0,min(ih-ih/zoom,(0.5)*ih-ih/zoom/2))':d=1:s=1920x1080:fps=60,settb=1/60000,\
             setpts=PTS/1[sv0]"
        ), "{g}");
    }

    #[test]
    fn keyframed_zoom_is_piecewise_linear_in_source_time_per_segment() {
        let mut p = project(vec![seg(0.0, 2.0, 1.0), seg(6.0, 10.0, 2.0)]);
        p.audio = vec![];
        p.zoom = vec![
            key(1.0, 1.0, 0.5, 0.5),
            key(3.0, 2.0, 0.25, 0.75),
            key(7.0, 3.0, 0.5, 0.5),
            key(20.0, 1.0, 0.5, 0.5),
        ];
        let mut f = facts(1920, 1080);
        f.tracks.clear();
        let g = build_for(&p, &f).graph;
        // Segment 0 (0..2 s) uses keyframes 1 s and 3 s only.
        assert!(g.contains(
            "zoompan=z='if(lt(it,1),1,if(lt(it,3),1+(1)*(it-1)/2,2))'"
        ), "{g}");
        assert!(g.contains("(if(lt(it,1),0.5,if(lt(it,3),0.5+(-0.25)*(it-1)/2,0.25)))*iw"));
        // Segment 1 (6..10 s at 2x) uses 3 s, 7 s and 20 s, in source time relative to 6 s.
        assert!(g.contains(
            "zoompan=z='if(lt(it,-3),2,if(lt(it,1),2+(1)*(it+3)/4,if(lt(it,14),3+(-2)*(it-1)/13,1)))'"
        ), "{g}");
        assert!(g.contains("[v1]trim=start_pts=360:end_pts=600,setpts=PTS-STARTPTS,scale=iw*2:ih*2:flags=bicubic,zoompan="));
        assert!(g.contains("setpts=PTS/2[sv1]"));
    }

    #[test]
    fn piecewise_matches_the_model_at_duplicate_times() {
        // Two keyframes at 1 s: the later applies from 1 s.
        assert_eq!(
            piecewise(&[(1.0, 1.0), (1.0, 2.0), (3.0, 2.0)]),
            "if(lt(it,1),1,if(lt(it,3),2,2))"
        );
        assert_eq!(piecewise(&[(5.0, 2.5)]), "2.5");
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(num(2.0), "2");
        assert_eq!(num(-6.0), "-6");
        assert_eq!(num(1.0 / 60.0), "0.016667");
        assert_eq!(num(-0.0000001), "0");
        assert_eq!(num(0.25), "0.25");
    }
}
