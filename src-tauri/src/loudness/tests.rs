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

/// Answers the measuring runs with `before` then `after`, and records every run.
struct FakeTools {
    before: Measured,
    after: Measured,
    write_ok: bool,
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
        let stderr = if !measuring {
            String::new()
        } else if self.runs.borrow().iter().filter(|r| r.contains("ebur128")).count() == 1 {
            summary(self.before)
        } else {
            summary(self.after)
        };
        let code = if measuring || self.write_ok { 0 } else { 1 };
        Ok(child::RunOutput { status: ExitStatus::from_raw(code), stderr })
    }
}

fn fake(before: Measured, after: Measured) -> FakeTools {
    FakeTools { before, after, write_ok: true, written: probed(&["Mix", "Game"]), runs: RefCell::new(Vec::new()) }
}

fn run_transform(tools: &FakeTools, always_write: bool) -> Result<Transformed> {
    let source = MixSource::Tracks { count: 1, mix: vec![1] };
    transform(tools, Path::new("in.mp4"), &probed(&["Mix", "Game"]), Path::new("out.mp4"), &source, always_write, &AtomicBool::new(false))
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
    assert_eq!(runs.len(), 3, "measure, write, measure the result");
    assert!(!runs[1].contains("volume="), "no gain: {}", runs[1]);
}

#[test]
fn a_quiet_clip_is_written_with_its_gain_and_measured_again() {
    let tools = fake(m(-31.0, -12.0), m(-23.1, -4.0));
    let t = run_transform(&tools, false).unwrap();
    assert!(t.written);
    assert_eq!(t.after_lufs, -23.1);
    assert!(tools.runs.borrow()[1].contains("volume=8.00dB[mix]"));
}

#[test]
fn a_result_that_does_not_check_out_is_refused() {
    // Lost a track.
    let mut tools = fake(m(-31.0, -12.0), m(-23.0, -4.0));
    tools.written = probed(&["Mix"]);
    let e = run_transform(&tools, false).unwrap_err();
    assert!(e.message().contains("[normalise-check]"), "{e}");
    // Silent where it should be at the target.
    let tools = fake(m(-31.0, -12.0), m(-70.0, f64::NEG_INFINITY));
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
