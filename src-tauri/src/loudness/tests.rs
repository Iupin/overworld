//! The rule, the measurement parser and the arguments (no FFmpeg; see `ffmpeg_tests`).

use super::*;
use crate::editor::probe::{Fps, Probed};
use crate::types::ClipTrack;

fn m(i: f64, tp: f64) -> Measured {
    Measured { integrated_lufs: i, true_peak_dbtp: tp }
}

fn gain(p: Plan) -> (f64, bool) {
    match p {
        Plan::Apply { gain_db, limiter } => ((gain_db * 100.0).round() / 100.0, limiter),
        Plan::Keep(why) => panic!("kept: {why:?}"),
    }
}

#[test]
fn a_quiet_clip_is_lifted_to_the_target_without_a_limiter() {
    assert_eq!(gain(plan(m(-31.0, -12.0))), (8.0, false));
}

#[test]
fn a_loud_clip_is_turned_down_by_as_much_as_needed() {
    assert_eq!(gain(plan(m(-8.0, 0.5))), (-15.0, false));
    assert_eq!(gain(plan(m(-2.0, 3.0))), (-21.0, false));
}

#[test]
fn the_boost_stops_at_fifteen_db() {
    assert_eq!(gain(plan(m(-44.0, -40.0))), (15.0, false));
}

#[test]
fn near_silence_and_clips_on_target_are_left_alone() {
    assert_eq!(plan(m(-45.1, -30.0)), Plan::Keep(KeepReason::NearSilence));
    assert_eq!(plan(m(-70.0, f64::NEG_INFINITY)), Plan::Keep(KeepReason::NearSilence));
    assert_eq!(plan(m(f64::NAN, -3.0)), Plan::Keep(KeepReason::NearSilence));
    assert_eq!(plan(m(-23.5, -0.5)), Plan::Keep(KeepReason::OnTarget));
    assert_eq!(plan(m(-22.5, 0.0)), Plan::Keep(KeepReason::OnTarget));
    // Just outside the tolerance: changed.
    assert_eq!(gain(plan(m(-23.6, -10.0))), (0.6, false));
    // −45 itself is not near silence.
    assert_eq!(gain(plan(m(-45.0, -30.0))), (15.0, false));
}

#[test]
fn the_limiter_is_on_only_when_the_peaks_would_pass_the_ceiling() {
    // −8 dBTP + 7 dB = −1: exactly at the ceiling, no limiter.
    assert_eq!(gain(plan(m(-30.0, -8.0))), (7.0, false));
    assert_eq!(gain(plan(m(-30.0, -7.9))), (7.0, true));
    // A cut never needs it unless the peaks stay over the ceiling.
    assert_eq!(gain(plan(m(-20.0, 1.0))), (-3.0, false));
    assert_eq!(gain(plan(m(-20.0, 3.0))), (-3.0, true));
}

#[test]
fn a_boost_that_would_need_heavy_limiting_is_reduced() {
    // Wanted +12, but peaks at −2 dBTP would end at +10: the boost stops at +7 (−1 + 6 − (−2)).
    assert_eq!(gain(plan(m(-35.0, -2.0))), (7.0, true));
    // Nothing worth doing is left: kept.
    assert_eq!(plan(m(-24.0, 4.8)), Plan::Keep(KeepReason::OnTarget));
}

#[test]
fn filters_are_volume_then_limiter_with_compensated_latency() {
    assert_eq!(Plan::Keep(KeepReason::OnTarget).filter(), "");
    assert_eq!(Plan::Apply { gain_db: 8.0, limiter: false }.filter(), ",volume=8.00dB");
    assert_eq!(
        Plan::Apply { gain_db: -3.456, limiter: true }.filter(),
        ",volume=-3.46dB,alimiter=limit=0.841395:level=0:attack=5:release=50:latency=1"
    );
}

const SUMMARY: &str = "[out#0/null @ 1] video:0KiB\n\
[Parsed_ebur128_2 @ 0000028449f02e40] Summary:\n\
\n\
  Integrated loudness:\n\
    I:         -29.7 LUFS\n\
    Threshold: -41.9 LUFS\n\
\n\
  Loudness range:\n\
    LRA:         0.0 LU\n\
    Threshold: -51.8 LUFS\n\
    LRA low:   -31.9 LUFS\n\
    LRA high:  -31.8 LUFS\n\
\n\
  True peak:\n\
    Peak:      -24.5 dBFS\n\
[out#0/null @ 2] video:0KiB audio:3750KiB\n";

#[test]
fn the_summary_gives_integrated_loudness_and_true_peak() {
    assert_eq!(parse_summary(SUMMARY), Some(m(-29.7, -24.5)));
    let silent = SUMMARY.replace("-29.7 LUFS", "-70.0 LUFS").replace("-24.5 dBFS", "-inf dBFS");
    let parsed = parse_summary(&silent).unwrap();
    assert_eq!(parsed.integrated_lufs, -70.0);
    assert_eq!(parsed.true_peak_dbtp, f64::NEG_INFINITY);
    assert_eq!(parse_summary("Error opening input"), None);
    assert_eq!(parse_summary(&SUMMARY.replace("Peak:      -24.5 dBFS", "")), None);
}

fn probed(titles: &[&str]) -> Probed {
    Probed {
        duration_s: 30.0,
        video: Some((1920, 1080, Fps { num: 60, den: 1 })),
        audio_titles: titles.iter().map(|t| t.to_string()).collect(),
    }
}

fn track(index: u32, label: &str, in_mix: bool) -> ClipTrack {
    ClipTrack { index, label: label.into(), in_mix }
}

#[test]
fn an_overworld_clip_is_rebuilt_from_its_tracks_and_anything_else_from_its_first_track() {
    let tracks = [track(1, "Game", true), track(2, "Microphone", false), track(3, "discord.exe", true)];
    assert_eq!(
        MixSource::of(&tracks, &probed(&["Mix", "Game", "Microphone", "discord.exe"])),
        Some(MixSource::Tracks { count: 3, mix: vec![1, 3] })
    );
    // The file does not have the layout the library expects: its first track only.
    assert_eq!(
        MixSource::of(&tracks, &probed(&["Mix", "Game"])),
        Some(MixSource::Single { streams: 2, title: "Mix".into() })
    );
    // An imported clip (no tracks in the library).
    assert_eq!(
        MixSource::of(&[], &probed(&["All Audio"])),
        Some(MixSource::Single { streams: 1, title: "All Audio".into() })
    );
    assert_eq!(MixSource::of(&[], &probed(&[])), None);
}

#[test]
fn measuring_runs_the_mix_through_ebur128_and_writes_nothing() {
    let source = MixSource::Tracks { count: 2, mix: vec![1, 2] };
    assert_eq!(
        source.measure_args(Path::new(r"C:\c\a.mp4")).join(" "),
        "-hide_banner -nostdin -nostats -i C:\\c\\a.mp4 -filter_complex \
         [0:a:1][0:a:2]amix=inputs=2:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1,\
         ebur128=peak=true:framelog=quiet[m] -map [m] -f null -"
    );
    let single = MixSource::Single { streams: 1, title: String::new() };
    assert!(single.measure_args(Path::new("a.mp4")).join(" ").contains("[0:a:0]anull,ebur128=peak=true"));
    assert!(output_measure_args(Path::new("o.mp4")).join(" ").contains("-i o.mp4 -filter_complex [0:a:0]anull,ebur128"));
    // A track outside the clip's range is never mixed in; an empty mix is silence.
    let odd = MixSource::Tracks { count: 2, mix: vec![2, 9, 2] };
    assert!(odd.measure_args(Path::new("a.mp4")).join(" ").contains("[0:a:2]anull,ebur128"));
    let none = MixSource::Tracks { count: 2, mix: vec![] };
    assert!(none.measure_args(Path::new("a.mp4")).join(" ").contains("[0:a:1]volume=0,ebur128"));
}

#[test]
fn writing_an_overworld_clip_rebuilds_only_the_mix_and_copies_the_rest() {
    let source = MixSource::Tracks { count: 2, mix: vec![1, 2] };
    let args = source
        .write_args(Path::new("in.mp4"), Path::new("out.mp4"), ",volume=8.00dB")
        .join(" ");
    assert_eq!(
        args,
        "-hide_banner -v error -y -i in.mp4 -filter_complex \
         [0:a:1][0:a:2]amix=inputs=2:normalize=0:duration=longest,alimiter=limit=0.97:level=0:latency=1,volume=8.00dB[mix] \
         -map 0:v:0 -map [mix] -map 0:a:1 -map 0:a:2 -c:v copy -c:a copy -c:a:0 aac -b:a:0 192k \
         -metadata:s:a:0 handler_name=Mix -disposition:a:0 default -disposition:a:1 0 -disposition:a:2 0 \
         -movflags +faststart out.mp4"
    );
}

#[test]
fn writing_another_file_re_encodes_its_first_track_and_keeps_its_title() {
    let source = MixSource::Single { streams: 2, title: "All Audio".into() };
    let args = source
        .write_args(Path::new("in.mp4"), Path::new("out.mp4"), ",volume=-3.00dB")
        .join(" ");
    assert_eq!(
        args,
        "-hide_banner -nostdin -v error -y -i in.mp4 -filter_complex [0:a:0]anull,volume=-3.00dB[mix] \
         -map 0:v:0 -map [mix] -map 0:a:1 -c:v copy -c:a copy -c:a:0 aac -b:a:0 192k \
         -metadata:s:a:0 handler_name=All Audio -disposition:a:0 default -map_metadata 0 -movflags +faststart out.mp4"
    );
}

#[test]
fn loudness_is_stored_to_a_tenth() {
    let t = Transformed {
        before: m(-31.24, -12.0),
        plan: Plan::Apply { gain_db: 8.24, limiter: false },
        after_lufs: -23.04,
        written: true,
    };
    assert_eq!(t.loudness(), ClipLoudness { before_lufs: Some(-31.2), after_lufs: Some(-23.0) });
}

// ---- transform with fake tools ----

use std::cell::RefCell;
use std::os::windows::process::ExitStatusExt;
use std::process::ExitStatus;

/// Answers measuring runs over the input (`in.mp4`) with `before` (a window of it with
/// `window_before` when set) and over the result with `after`, and records every run.
struct FakeTools {
    before: Measured,
    window_before: Option<Measured>,
    after: Measured,
    write_ok: bool,
    /// Fails a write into reserved index room as FFmpeg does when the room is too small.
    room_too_small: bool,
    /// The exit status of that failed write (FFmpeg n9.1: −22; some older versions: 0).
    room_too_small_exit: u32,
    /// What a write puts in its output file (the last argument).
    written_bytes: Vec<u8>,
    /// The region ("start" or "end") of the copied streams that differs in the result.
    damaged: Option<&'static str>,
    /// Hash runs print the older `<index>,<type>,MD5=<hex>` line shape.
    old_hash_shape: bool,
    /// The hash runs over the original fail with this error output (after a line naming it).
    hash_failure: Option<&'static str>,
    written: Probed,
    runs: RefCell<Vec<String>>,
}

fn summary(x: Measured) -> String {
    format!("Summary:\n  Integrated loudness:\n    I: {:.1} LUFS\n  True peak:\n    Peak: {:.1} dBFS\n", x.integrated_lufs, x.true_peak_dbtp)
}

impl Tools for FakeTools {
    fn probe(&self, _file: &Path) -> Result<Probed> {
        Ok(self.written.clone())
    }
    fn run(&self, args: &[String], _cancel: &AtomicBool) -> Result<child::RunOutput> {
        let joined = args.join(" ");
        self.runs.borrow_mut().push(joined.clone());
        let measuring = joined.contains("ebur128");
        let input = args.iter().position(|a| a == "-i").map(|i| args[i + 1].clone()).unwrap_or_default();
        let (code, stderr) = if measuring {
            let m = if !input.ends_with("in.mp4") {
                self.after
            } else if joined.contains("-ss ") {
                self.window_before.unwrap_or(self.before)
            } else {
                self.before
            };
            (0, summary(m))
        } else if joined.contains("streamhash") {
            let region = if joined.contains("-ss ") { "end" } else { "start" };
            if let (Some(failure), true) = (self.hash_failure, input.ends_with("in.mp4")) {
                return Ok(child::RunOutput {
                    status: ExitStatus::from_raw(1),
                    stderr: format!("{input}: Invalid data found when processing input\n{failure}\n"),
                });
            }
            let damaged = !input.ends_with("in.mp4") && self.damaged == Some(region);
            let hash = if damaged { "f00d" } else { "0123" };
            let maps = args.iter().filter(|a| *a == "-map").count();
            let lines: String = (0..maps)
                .map(|s| {
                    let hex = format!("{hash}{}", "0".repeat(28));
                    if self.old_hash_shape { format!("{s},v,MD5={hex}\n") } else { format!("{s},      1000, {hex}\n") }
                })
                .collect();
            let warning = if damaged { format!("[h264 @ 0] {input}: Invalid NAL unit size (1 > 2).\n") } else { String::new() };
            (0, format!("#format: stream checksums\n{warning}{lines}"))
        } else {
            // A write: its output is the last argument.
            std::fs::write(args.last().unwrap(), &self.written_bytes).unwrap();
            if joined.contains("-moov_size") && self.room_too_small {
                (self.room_too_small_exit, "[mp4 @ 1] reserved_moov_size is too small, needed 120 additional\n".to_string())
            } else if self.write_ok {
                (0, String::new())
            } else {
                (1, String::new())
            }
        };
        Ok(child::RunOutput { status: ExitStatus::from_raw(code), stderr })
    }
}

fn fake(before: Measured, after: Measured) -> FakeTools {
    FakeTools {
        before,
        window_before: None,
        after,
        write_ok: true,
        room_too_small: false,
        room_too_small_exit: (-22i32) as u32,
        written_bytes: super::layout::sample::file(2000, 5000),
        damaged: None,
        old_hash_shape: false,
        hash_failure: None,
        written: probed(&["Mix", "Game"]),
        runs: RefCell::new(Vec::new()),
    }
}

fn transform_file(tools: &FakeTools, file: &Path, always_write: bool) -> Result<Transformed> {
    let source = MixSource::Tracks { count: 1, mix: vec![1] };
    let mut steps = Vec::new();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.mp4");
    let done = transform(tools, file, &probed(&["Mix", "Game"]), &out, &source, always_write, &AtomicBool::new(false), &mut |f| steps.push(f));
    if done.as_ref().is_ok_and(|t| t.written) {
        assert_eq!(steps, [MEASURED, WRITTEN], "the progress of a written result");
    }
    done
}

fn run_transform(tools: &FakeTools, always_write: bool) -> Result<Transformed> {
    transform_file(tools, Path::new("in.mp4"), always_write)
}

#[test]
fn a_clip_on_target_is_measured_once_and_not_written() {
    let tools = fake(m(-23.2, -5.0), m(0.0, 0.0));
    let t = run_transform(&tools, false).unwrap();
    assert!(!t.written);
    assert_eq!(t.after_lufs, -23.2);
    assert_eq!(tools.runs.borrow().len(), 1);
}

#[test]
fn a_remix_is_written_even_when_its_level_is_right() {
    let tools = fake(m(-23.2, -5.0), m(-23.2, -5.0));
    let t = run_transform(&tools, true).unwrap();
    assert!(t.written);
    let runs = tools.runs.borrow();
    assert_eq!(runs.len(), 8, "measure, write, compare both ends (4), check a window of each: {runs:#?}");
    assert!(!runs[1].contains("volume="), "no gain: {}", runs[1]);
}

#[test]
fn a_quiet_clip_is_written_with_its_gain_and_checked_over_a_window() {
    let tools = fake(m(-31.0, -12.0), m(-23.1, -4.0));
    let t = run_transform(&tools, false).unwrap();
    assert!(t.written);
    // The gain is exact: the result is the measured loudness plus the gain.
    assert_eq!(t.after_lufs, -23.0);
    let runs = tools.runs.borrow();
    assert!(runs[1].contains("volume=8.00dB[mix]"));
    // The start and the end of the copied streams, of the original and of the result.
    assert_eq!(runs.len(), 8, "{runs:#?}");
    assert!(runs[2..6].iter().all(|r| r.contains("streamhash")), "{runs:#?}");
    // 6 s in the middle of the 30 s clip, of the original's rebuilt mix and of the result's.
    assert!(runs[6].starts_with("-hide_banner -nostdin -nostats -ss 12.000 -t 6.000 -i in.mp4 -filter_complex [0:a:1]anull,ebur128"), "{}", runs[2]);
    assert!(runs[7].starts_with("-hide_banner -nostdin -nostats -ss 12.000 -t 6.000 -i "), "{}", runs[7]);
    assert!(runs[7].contains("out.mp4 -filter_complex [0:a:0]anull,ebur128"), "{}", runs[7]);
}

#[test]
fn a_limited_short_or_near_silent_result_is_measured_again_in_full() {
    // The limiter: the result is not exactly predictable.
    let tools = fake(m(-30.0, -5.0), m(-23.6, -1.2));
    let t = run_transform(&tools, false).unwrap();
    assert_eq!(t.after_lufs, -23.6);
    assert_eq!(tools.runs.borrow().len(), 7);
    assert!(!tools.runs.borrow()[6].contains("-ss "));
    // A short clip.
    let mut tools = fake(m(-31.0, -12.0), m(-23.1, -4.0));
    tools.written.duration_s = 10.0;
    let source = MixSource::Tracks { count: 1, mix: vec![1] };
    let mut short = probed(&["Mix", "Game"]);
    short.duration_s = 10.0;
    let dir = tempfile::tempdir().unwrap();
    let t = transform(&tools, Path::new("in.mp4"), &short, &dir.path().join("out.mp4"), &source, false, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((t.after_lufs, tools.runs.borrow().len()), (-23.1, 7));
    // A quiet stretch in the middle.
    let mut tools = fake(m(-31.0, -12.0), m(-23.1, -4.0));
    tools.window_before = Some(m(-60.0, -40.0));
    let t = run_transform(&tools, false).unwrap();
    assert_eq!((t.after_lufs, tools.runs.borrow().len()), (-23.1, 8));
}

#[test]
fn a_result_that_does_not_check_out_is_refused() {
    // Lost a track.
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.written = probed(&["Mix"]);
    let e = run_transform(&tools, false).unwrap_err();
    assert!(e.message().contains("[normalise-check]"), "{e}");
    // Silent where it should be at the target (the window check).
    let tools = fake(m(-31.0, -12.0), m(-70.0, f64::NEG_INFINITY));
    let e = run_transform(&tools, false).unwrap_err();
    assert!(e.message().contains("[normalise-check]") && e.message().contains("changed by"), "{e}");
    // Off by more than a decibel or so in the window.
    let tools = fake(m(-31.0, -12.0), m(-25.0, -4.0));
    assert!(run_transform(&tools, false).unwrap_err().message().contains("[normalise-check]"));
    // Silent, measured in full (the limiter).
    let tools = fake(m(-30.0, -5.0), m(-70.0, f64::NEG_INFINITY));
    assert!(run_transform(&tools, false).unwrap_err().message().contains("[normalise-check]"));
    // Much shorter.
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.written.duration_s = 29.0;
    assert!(run_transform(&tools, false).unwrap_err().message().contains("lasts"));
    // FFmpeg failed to write.
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.write_ok = false;
    assert!(run_transform(&tools, false).unwrap_err().message().contains("writing the normalised mix failed"));
}

/// An MP4-like file: `ftyp` (16 bytes), `moov` of `index` bytes, then `mdat` with a 64-bit size.
fn boxes(path: &Path, index: u32) {
    let mut b = Vec::new();
    b.extend(16u32.to_be_bytes());
    b.extend(b"ftypisom\0\0\0\0");
    b.extend(index.to_be_bytes());
    b.extend(b"moov");
    b.extend(vec![0u8; index as usize - 8]);
    b.extend(1u32.to_be_bytes());
    b.extend(b"mdat");
    b.extend(116u64.to_be_bytes());
    b.extend(vec![0u8; 100]);
    std::fs::write(path, b).unwrap();
}

#[test]
fn the_index_room_is_the_originals_index_and_a_quarter_at_least_64_kib() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("in.mp4");
    boxes(&file, 1000);
    assert_eq!(index_size(&file), Some(1000));
    assert_eq!(index_room(&file), Some(1000 + 64 * 1024));
    boxes(&file, 400_008);
    assert_eq!(index_room(&file), Some(400_008 + 100_002));
    // Index at the end (after a 64-bit mdat) is found too; no index, or garbage: none.
    let mut b = Vec::new();
    b.extend(1u32.to_be_bytes());
    b.extend(b"mdat");
    b.extend(24u64.to_be_bytes());
    b.extend([0u8; 8]);
    b.extend(16u32.to_be_bytes());
    b.extend(b"moov");
    b.extend([0u8; 8]);
    std::fs::write(&file, &b).unwrap();
    assert_eq!(index_size(&file), Some(16));
    std::fs::write(&file, b"video").unwrap();
    assert_eq!(index_size(&file), None);
    assert_eq!(index_size(&dir.path().join("missing.mp4")), None);
}

#[test]
fn with_index_room_replaces_faststart_only() {
    let args: Vec<String> = ["-c", "copy", "-movflags", "+faststart", "out.mp4"].map(String::from).to_vec();
    assert_eq!(with_index_room(args, 70_000).join(" "), "-c copy -moov_size 70000 out.mp4");
    let other: Vec<String> = ["-movflags", "+frag_keyframe", "o.mp4"].map(String::from).to_vec();
    assert_eq!(with_index_room(other.clone(), 1), other);
}

#[test]
fn the_result_is_written_in_one_pass_with_its_index_in_reserved_room() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("in.mp4");
    boxes(&file, 1000);
    let tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    transform_file(&tools, &file, false).unwrap();
    let runs = tools.runs.borrow();
    assert!(runs[1].contains(&format!("-moov_size {}", 1000 + 64 * 1024)) && !runs[1].contains("faststart"), "{}", runs[1]);
    assert_eq!(runs.len(), 8);
    drop(runs);
    // Too small after all: written again with +faststart.
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.room_too_small = true;
    transform_file(&tools, &file, false).unwrap();
    let runs = tools.runs.borrow();
    assert!(runs[1].contains("-moov_size") && runs[2].contains("-movflags +faststart"), "{runs:#?}");
    assert_eq!(runs.len(), 9);
}

#[test]
fn a_too_small_room_is_written_again_even_when_ffmpeg_exits_with_success() {
    // Older FFmpeg versions log the failure but exit 0: the message alone voids the result.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("in.mp4");
    boxes(&file, 1000);
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.room_too_small = true;
    tools.room_too_small_exit = 0;
    transform_file(&tools, &file, false).unwrap();
    let runs = tools.runs.borrow();
    assert!(runs[1].contains("-moov_size") && runs[2].contains("-movflags +faststart") && !runs[2].contains("-moov_size"), "{runs:#?}");
    assert_eq!(runs.len(), 9);
}

#[test]
fn a_written_file_whose_layout_is_wrong_is_refused_before_anything_else() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("in.mp4");
    boxes(&file, 1000);
    // FFmpeg said nothing, but the index ran over the start of the media (as after a room
    // that was too small), or the file is no finished MP4 at all.
    let good = super::layout::sample::file(200, 5000);
    let mut overrun = good.clone();
    let index = super::layout::sample::grown_moov(&[vec![0], vec![0]], 32 + 200 + 8 + 300);
    overrun[32..32 + index.len()].copy_from_slice(&index);
    for bytes in [overrun, b"normalised".to_vec(), good[..good.len() - 10].to_vec()] {
        let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
        tools.written_bytes = bytes;
        let e = transform_file(&tools, &file, false).unwrap_err();
        assert!(e.message().starts_with("[normalise-check]"), "{e}");
        assert_eq!(tools.runs.borrow().len(), 2, "checked further: {:#?}", tools.runs.borrow());
    }
}

#[test]
fn a_result_whose_start_or_end_differs_from_the_original_is_refused() {
    for region in ["start", "end"] {
        let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
        tools.damaged = Some(region);
        let e = run_transform(&tools, false).unwrap_err();
        assert!(e.message().starts_with("[normalise-check]") && e.message().contains(&format!("the {region} of its video or tracks")), "{e}");
    }
}

#[test]
fn the_ends_are_compared_by_stream_copy_of_the_copied_streams() {
    let tracks = MixSource::Tracks { count: 2, mix: vec![1] };
    assert_eq!(tracks.copied_streams(), ["0:v:0", "0:a:1", "0:a:2"]);
    assert_eq!(MixSource::Single { streams: 1, title: String::new() }.copied_streams(), ["0:v:0"]);
    assert_eq!(MixSource::Single { streams: 3, title: String::new() }.copied_streams(), ["0:v:0", "0:a:1", "0:a:2"]);
    let maps = tracks.copied_streams();
    assert_eq!(
        ends_args(Path::new("o.mp4"), &maps, None).join(" "),
        "-hide_banner -nostdin -v error -i o.mp4 -map 0:v:0 -map 0:a:1 -map 0:a:2 -c copy -frames:v 300 -frames:a 300 \
         -f streamhash -hash md5 pipe:2"
    );
    // Sought relative to each file's own start: a write shifts the copied streams by minus the
    // original's start time, so an absolute timestamp would name other packets in the two.
    assert_eq!(
        ends_args(Path::new("o.mp4"), &maps, Some(25.0)).join(" "),
        "-hide_banner -nostdin -v error -ss 25.000 -i o.mp4 -map 0:v:0 -map 0:a:1 -map 0:a:2 -c copy \
         -f streamhash -hash md5 pipe:2"
    );
}

#[test]
fn stream_hashes_are_read_in_both_known_line_shapes() {
    // FFmpeg n9.1 (`#version: 2`): `<index>, <size>, <hex>`, with `#` header lines.
    let v2 = "#format: stream checksums\n#version: 2\n#hash: MD5\n#extradata 0,  40, 1dd28d1e97fe1871b1b863125bc9cf8a\n\
              [h264 @ 0] Invalid NAL unit size (1 > 2).\n#stream#, size, hash\n0,      117184, 7b4feb3010aa069a8c22e6a6154cecbe\n\
              1,       29404, 17448B5B339B670E6B3E2BC3E0207435\n";
    // Earlier releases: `<index>,<type>,<ALGO>=<hex>`.
    let v1 = "[aac @ 0] a warning\n0,v,MD5=7b4feb3010aa069a8c22e6a6154cecbe\n1,a,MD5=17448b5b339b670e6b3e2bc3e0207435\n";
    let keyed = ["0,7b4feb3010aa069a8c22e6a6154cecbe", "1,17448b5b339b670e6b3e2bc3e0207435"];
    assert_eq!(hash_lines(v2), keyed);
    assert_eq!(hash_lines(v1), keyed);
    // Neither shape: nothing (the comparison then cannot be made).
    assert!(hash_lines("0,v,SHA256=abc\nx, 1, 7b4feb3010aa069a8c22e6a6154cecbe\n0, 1, 7b4f\n").is_empty());
}

#[test]
fn an_ffmpeg_printing_the_older_hash_shape_still_normalises_and_still_catches_damage() {
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.old_hash_shape = true;
    assert!(run_transform(&tools, false).unwrap().written);
    for region in ["start", "end"] {
        tools.damaged = Some(region);
        let e = run_transform(&tools, false).unwrap_err();
        assert!(e.message().contains(&format!("the {region} of its video or tracks differs")), "{e}");
    }
}

#[test]
fn a_comparison_that_cannot_be_made_says_what_ffmpeg_said_without_the_paths() {
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.hash_failure = Some("[out#0 @ 1] Unknown output format: 'streamhash'\nError opening output file pipe:2.");
    let e = run_transform(&tools, false).unwrap_err();
    let msg = e.message();
    assert!(msg.starts_with("[normalise-check]") && msg.contains("the start of its streams could not be compared"), "{msg}");
    assert!(msg.contains("Unknown output format: 'streamhash'") && msg.contains("Error opening output file pipe:2."), "{msg}");
    // FFmpeg names the files it read; the reason names neither (the log names the clip by id).
    assert!(msg.contains("<original>: Invalid data found") && !msg.contains("in.mp4"), "{msg}");
    assert!(!msg.contains("out.mp4"), "{msg}");
}

#[test]
fn a_difference_says_what_ffmpeg_said_about_the_result() {
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.damaged = Some("end");
    let e = run_transform(&tools, false).unwrap_err();
    assert!(e.message().contains("the end of its video or tracks differs from the original's"), "{e}");
    assert!(e.message().contains("<result>: Invalid NAL unit size"), "{e}");
    assert!(!e.message().contains("out.mp4") && !e.message().contains("#format"), "{e}");
}

#[test]
fn a_finished_normalisation_is_logged_with_its_numbers_and_no_names() {
    let t = Transformed { before: m(-31.24, -12.0), plan: Plan::Apply { gain_db: 8.24, limiter: false }, after_lufs: -23.0, written: true };
    assert_eq!(
        finished_line("clip 12", &t, std::time::Duration::from_millis(2310)),
        "clip 12: loudness normalised from -31.2 to -23.0 LUFS (gain +8.2 dB, limiter off) in 2.31 s"
    );
    let limited = Transformed { plan: Plan::Apply { gain_db: -3.0, limiter: true }, ..t };
    assert!(finished_line("clip 3", &limited, std::time::Duration::ZERO).contains("(gain -3.0 dB, limiter on)"));
    let kept = Transformed { plan: Plan::Keep(KeepReason::OnTarget), written: false, ..t };
    assert_eq!(finished_line("clip 4", &kept, std::time::Duration::from_millis(300)), "clip 4: loudness -31.2 LUFS, on target, left as it is (0.30 s)");
}
